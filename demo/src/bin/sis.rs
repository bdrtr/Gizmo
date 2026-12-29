//! # Sis — a fog of war over a strategy map
//!
//! A 128 m map in 2 m cells. Your hall in the south-west corner sees 18 m around it; a scout walks
//! a loop round the map seeing 14 m, and the ground it leaves behind stays explored — darker, but
//! known. The enemy's soldiers patrol the middle and the north-east: you see them only while one
//! of your sight circles reaches them (`IsHidden` otherwise). The enemy's tower in the north-east
//! rises a course every few seconds; out of sight you see its **ghost** — the tower as you last saw
//! it, a little translucent — and the real one again when the scout passes.
//!
//! The sight is `gizmo::rts::SightGrid`, updated five times a second from the eyes the game lists,
//! and drawn by `gizmo::rts::sight_to_fog_of_war` into the renderer's `FogOfWar`. Hiding units and
//! keeping ghosts is the game's own (here, `update`): what a player last saw is the player's memory.
//!
//! | input | does |
//! |---|---|
//! | **Space** | pause the scout |
//! | **R** | start again |
//!
//! `sis --test` opens no window. It walks the scout round the loop and checks, after every sight
//! update: each cell's state against the definition (within a radius now — visible; once, not now —
//! explored; never — unexplored), that nothing explored ever goes back, that the fog's texels are
//! the states' shades and its version moves exactly when a state did, that each enemy soldier is
//! hidden exactly when its cell is not in sight, and that the ghost stands while the tower is out
//! of sight, at the height last seen. Then it measures an update for 400 sources.
//!
//! ## What the engine lacked (found writing this)
//!
//! - **No sight to feed the fog of war.** The renderer drew a `FogOfWar` a game filled itself; the
//!   grid of unexplored / explored / visible cells a server can run was missing. **Fixed:**
//!   `gizmo_rts::sight` (`SightGrid`, `SightSource`, `SightState`) and
//!   `gizmo::rts::sight_to_fog_of_war`.
//! - **A hidden unit could still be clicked, boxed, ringed and given a health bar** — an enemy in the
//!   fog given away by its overlay. **Fixed:** `rts_frame` and `rts_overlays` leave out what
//!   `IsHidden` hides, on the entity or an ancestor.

use std::time::Instant;

use gizmo::core::component::IsHidden;
use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::components::{Text, TextAnchor};
use gizmo::renderer::fog_of_war::FogOfWar;
use gizmo::rts::{sight_to_fog_of_war, SightGrid, SightSource, SightState};
use gizmo::simple::{set_text, HeadlessFrames, SimpleAppExt, SimpleSceneState};

/// Cells across the map, and their edge: 64 × 2 m = 128 m.
const CELLS: u32 = 64;
const CELL: f32 = 2.0;
/// You, and the enemy.
const ME: usize = 0;
const THEM: usize = 1;
/// The fog's byte for unexplored, explored and visible.
const SHADES: [u8; 3] = [0, 110, 255];
/// Sight updates five times a second.
const SIGHT_EVERY: f32 = 0.2;
const HALL: Vec2 = Vec2::new(-46.0, -46.0);
const HALL_SIGHT: f32 = 18.0;
const SCOUT_SIGHT: f32 = 14.0;
const SCOUT_SPEED: f32 = 7.0;
/// The scout's loop, walked round and round.
const ROUTE: [Vec2; 6] = [
    Vec2::new(-40.0, -40.0),
    Vec2::new(40.0, -44.0),
    Vec2::new(46.0, 10.0),
    Vec2::new(20.0, 44.0),
    Vec2::new(-30.0, 40.0),
    Vec2::new(-8.0, -4.0),
];
/// The enemy's soldiers: the middle of their patrol, its half-length along x, and its speed.
const PATROLS: [(Vec2, f32, f32); 5] = [
    (Vec2::new(0.0, 0.0), 10.0, 2.0),
    (Vec2::new(10.0, 20.0), 14.0, 3.0),
    (Vec2::new(36.0, 36.0), 6.0, 1.5),
    (Vec2::new(-20.0, 20.0), 12.0, 2.5),
    (Vec2::new(30.0, -10.0), 8.0, 1.0),
];
const TOWER: Vec2 = Vec2::new(34.0, 30.0);
const TOWER_HALF: f32 = 3.0;
/// The tower rises a course of this many metres every `TOWER_EVERY` seconds, to `TOWER_TOP`.
const TOWER_COURSE: f32 = 1.5;
const TOWER_EVERY: f32 = 5.0;
const TOWER_TOP: f32 = 15.0;

/// Where the scout is after walking `d` metres round the loop.
fn on_route(d: f32) -> Vec2 {
    let legs: Vec<(Vec2, Vec2)> = (0..ROUTE.len())
        .map(|i| (ROUTE[i], ROUTE[(i + 1) % ROUTE.len()]))
        .collect();
    let total: f32 = legs.iter().map(|(a, b)| a.distance(*b)).sum();
    let mut d = d.rem_euclid(total);
    for (a, b) in legs {
        let len = a.distance(b);
        if d <= len {
            return a + (b - a) * (d / len);
        }
        d -= len;
    }
    ROUTE[0]
}

/// Where patrol `i` stands at time `t`.
fn patrol(i: usize, t: f32) -> Vec2 {
    let (centre, half, speed) = PATROLS[i];
    centre + Vec2::new(half * (t * speed / half).sin(), 0.0)
}

fn tower_height(t: f32) -> f32 {
    (TOWER_COURSE * (2.0 + (t / TOWER_EVERY).floor())).min(TOWER_TOP)
}

/// The game: the sight, and the entities it shows or hides.
struct Game {
    sight: SightGrid,
    t: f32,
    since_sight: f32,
    walked: f32,
    paused: bool,
    scout: Entity,
    soldiers: Vec<Entity>,
    tower: Entity,
    ghost: Entity,
    /// The tower's height as you last saw it: your memory, which the ghost shows.
    seen_tower: Option<f32>,
    hud: Option<Entity>,
    /// The last sight update's cost, microseconds.
    cost_us: f64,
}

fn spawn_block(world: &mut World, at: Vec3, scale: Vec3, colour: Vec4, mesh: &str) -> Entity {
    world.spawn_bundle((
        Transform::new(at).with_scale(scale),
        GlobalTransform::default(),
        MeshSource(mesh.into()),
        MaterialDesc::new().with_pbr(colour, 0.8, 0.0),
        MeshRenderer::new(),
    ))
}

fn setup(world: &mut World, font: Option<gizmo::renderer::text::FontId>) -> Game {
    let half = CELLS as f32 * CELL * 0.5;
    spawn_block(
        world,
        Vec3::new(0.0, -0.5, 0.0),
        Vec3::new(half, 0.5, half),
        Color::srgb_hex("#6E8B4A").to_vec4(),
        "standard_cube",
    );
    // Scenery, darkened by the fog with the ground: rocks in a fixed scatter.
    for i in 0..70u32 {
        let x = ((i * 7919) % 1000) as f32 / 1000.0 * 2.0 * half - half;
        let z = ((i * 104_729 + 17) % 1000) as f32 / 1000.0 * 2.0 * half - half;
        let s = 0.6 + (i % 5) as f32 * 0.3;
        spawn_block(
            world,
            Vec3::new(x, s * 0.5, z),
            Vec3::new(s, s * 0.5, s * 0.8),
            Color::srgb_hex("#8A8174").to_vec4(),
            "standard_cube",
        );
    }
    spawn_block(
        world,
        Vec3::new(HALL.x, 2.5, HALL.y),
        Vec3::new(4.0, 2.5, 4.0),
        Color::srgb_hex("#3D6FB0").to_vec4(),
        "standard_cube",
    );
    let scout = spawn_block(
        world,
        Vec3::ZERO,
        Vec3::new(0.6, 1.0, 0.6),
        Color::srgb_hex("#4A90E2").to_vec4(),
        "cylinder",
    );
    let soldiers = (0..PATROLS.len())
        .map(|_| {
            spawn_block(
                world,
                Vec3::ZERO,
                Vec3::new(0.6, 1.0, 0.6),
                Color::srgb_hex("#D0402B").to_vec4(),
                "cylinder",
            )
        })
        .collect();
    let tower = spawn_block(
        world,
        Vec3::ZERO,
        Vec3::ONE,
        Color::srgb_hex("#B04A3A").to_vec4(),
        "standard_cube",
    );
    let ghost = world.spawn_bundle((
        Transform::new(Vec3::ZERO),
        GlobalTransform::default(),
        MeshSource("standard_cube".into()),
        MaterialDesc::new()
            .with_pbr(Vec4::new(0.75, 0.62, 0.58, 0.55), 0.9, 0.0)
            .with_transparent(true),
        MeshRenderer::new(),
        IsHidden,
    ));
    let mut fog = FogOfWar::new([0.0; 2], [1.0; 2], 1, 1);
    fog.floor = 0.06;
    fog.smooth = true;
    world.insert_resource(fog);
    let hud = font.map(|font| {
        world.spawn_bundle((Text::pinned(
            "",
            font,
            20.0,
            TextAnchor::TopLeft,
            Vec2::new(16.0, 16.0),
        ),))
    });
    let sight = SightGrid::centred(CELL, CELLS, CELLS, 2).expect("a grid of cells");
    let mut game = Game {
        sight,
        t: 0.0,
        since_sight: SIGHT_EVERY,
        walked: 0.0,
        paused: false,
        scout,
        soldiers,
        tower,
        ghost,
        seen_tower: None,
        hud,
        cost_us: 0.0,
    };
    place(world, &mut game);
    game
}

fn set_transform(world: &mut World, e: Entity, t: Transform) {
    if let Some(mut tr) = world.query_mut::<&mut Transform>().get_mut(e) {
        *tr = t;
    }
}

fn show(world: &mut World, e: Entity, shown: bool) {
    let hidden = world.query::<&IsHidden>().get(e).is_some();
    if shown && hidden {
        world.remove_component::<IsHidden>(e);
    } else if !shown && !hidden {
        world.add_component(e, IsHidden);
    }
}

/// Moves everything to where time `game.t` puts it.
fn place(world: &mut World, game: &mut Game) {
    let s = on_route(game.walked);
    set_transform(
        world,
        game.scout,
        Transform::new(Vec3::new(s.x, 1.0, s.y)).with_scale(Vec3::new(0.6, 1.0, 0.6)),
    );
    for (i, &e) in game.soldiers.iter().enumerate() {
        let p = patrol(i, game.t);
        set_transform(
            world,
            e,
            Transform::new(Vec3::new(p.x, 1.0, p.y)).with_scale(Vec3::new(0.6, 1.0, 0.6)),
        );
    }
    let h = tower_height(game.t);
    set_transform(
        world,
        game.tower,
        Transform::new(Vec3::new(TOWER.x, h * 0.5, TOWER.y)).with_scale(Vec3::new(
            TOWER_HALF,
            h * 0.5,
            TOWER_HALF,
        )),
    );
}

/// What a sight update did, for the test.
struct SightReport {
    changed: bool,
    fog_bumped: bool,
}

/// One sight update: your eyes this moment, the fog redrawn from them.
fn sight_update(world: &mut World, game: &mut Game) -> SightReport {
    let eyes = [
        SightSource::new(HALL, HALL_SIGHT),
        SightSource::new(on_route(game.walked), SCOUT_SIGHT),
    ];
    let t = Instant::now();
    let changed = game.sight.update(ME, eyes);
    // The enemy keeps its own sight too, as a server would; nothing draws it here.
    game.sight.update(
        THEM,
        (0..PATROLS.len()).map(|i| SightSource::new(patrol(i, game.t), 10.0)),
    );
    game.cost_us = t.elapsed().as_secs_f64() * 1e6;
    let mut fog = world
        .get_resource_mut::<FogOfWar>()
        .expect("setup inserts it");
    let before = fog.version;
    sight_to_fog_of_war(&game.sight, ME, SHADES, &mut fog);
    SightReport {
        changed,
        fog_bumped: fog.version != before,
    }
}

/// Shows what you see and hides what you do not: soldiers by the cell they stand in, the tower by
/// its footprint, and the ghost of the tower where you remember one.
fn apply_sight(world: &mut World, game: &mut Game) {
    for (i, &e) in game.soldiers.iter().enumerate() {
        show(world, e, game.sight.visible(ME, patrol(i, game.t)));
    }
    let footprint = game.sight.state_over(
        ME,
        TOWER - Vec2::splat(TOWER_HALF),
        TOWER + Vec2::splat(TOWER_HALF),
    );
    if footprint == SightState::Visible {
        game.seen_tower = Some(tower_height(game.t));
    }
    show(world, game.tower, footprint == SightState::Visible);
    let ghost = (footprint == SightState::Explored)
        .then_some(game.seen_tower)
        .flatten();
    if let Some(h) = ghost {
        set_transform(
            world,
            game.ghost,
            Transform::new(Vec3::new(TOWER.x, h * 0.5, TOWER.y)).with_scale(Vec3::new(
                TOWER_HALF,
                h * 0.5,
                TOWER_HALF,
            )),
        );
    }
    show(world, game.ghost, ghost.is_some());
}

/// One frame: time moves on, five times a second the sight is updated.
fn step(world: &mut World, game: &mut Game, dt: f32) -> Option<SightReport> {
    game.t += dt;
    if !game.paused {
        game.walked += SCOUT_SPEED * dt;
    }
    place(world, game);
    game.since_sight += dt;
    let report = (game.since_sight >= SIGHT_EVERY).then(|| {
        game.since_sight -= SIGHT_EVERY;
        sight_update(world, game)
    });
    apply_sight(world, game);
    report
}

fn update(world: &mut World, _state: &mut SimpleSceneState, dt: f32, input: &Input) {
    let Some(mut game) = world.remove_resource::<Game>() else {
        return;
    };
    if input.is_key_just_pressed(KeyCode::Space as u32) {
        game.paused = !game.paused;
    }
    if input.is_key_just_pressed(KeyCode::KeyR as u32) {
        game.sight = SightGrid::centred(CELL, CELLS, CELLS, 2).expect("a grid of cells");
        (game.t, game.walked, game.since_sight, game.seen_tower) = (0.0, 0.0, SIGHT_EVERY, None);
    }
    step(world, &mut game, dt.min(0.1));
    if let Some(hud) = game.hud {
        let explored = game
            .sight
            .states(ME)
            .filter(|&s| s != SightState::Unexplored)
            .count();
        let text = format!(
            "visible {} cells, explored {:.0}% of the map; sight update {:.0} us\nSpace: pause the scout   R: start again",
            game.sight.visible_cells(ME),
            explored as f32 * 100.0 / (CELLS * CELLS) as f32,
            game.cost_us
        );
        set_text(world, hud, &text);
    }
    world.insert_resource(game);
}

/// The cells the definition says, for one moment: `Some(true)` within a radius of an eye,
/// `Some(false)` beyond all of them, `None` within 2 cm of an edge (where fixed point decides).
fn definitely(c: Vec2, eyes: &[(Vec2, f32)]) -> Option<bool> {
    if eyes.iter().any(|&(at, r)| c.distance(at) <= r - 0.02) {
        Some(true)
    } else if eyes.iter().all(|&(at, r)| c.distance(at) > r + 0.02) {
        Some(false)
    } else {
        None
    }
}

fn self_test() -> bool {
    let mut world = World::new();
    let game = setup(&mut world, None);
    world.insert_resource(game);
    let mut run = HeadlessFrames::new(world);
    let cells = (CELLS * CELLS) as usize;
    let centre = |i: usize| {
        Vec2::new(
            -64.0 + ((i % CELLS as usize) as f32 + 0.5) * CELL,
            -64.0 + ((i / CELLS as usize) as f32 + 0.5) * CELL,
        )
    };
    let mut ever = vec![false; cells];
    let mut last: Vec<SightState> = vec![SightState::Unexplored; cells];
    let (mut updates, mut wrong, mut ambiguous, mut went_back, mut texel_wrong, mut version_wrong) =
        (0, 0, 0, 0, 0, 0);
    let (mut soldier_wrong, mut soldier_seen, mut soldier_hidden) = (0, 0, 0);
    let (mut ghost_stale, mut ghost_wrong, mut tower_seen) = (0, 0, 0);
    let mut lap_explored = 0;
    // One lap and a half at 60 frames a second.
    while run.elapsed < 75.0 {
        let mut report = None;
        run.frame(1.0 / 60.0, |world, _state, dt, _input| {
            let Some(mut game) = world.remove_resource::<Game>() else {
                return;
            };
            report = step(world, &mut game, dt);
            world.insert_resource(game);
        });
        let world = &run.world;
        let game = world.get_resource::<Game>().expect("the game");
        let hidden = world.query::<&IsHidden>();
        // Each soldier hidden exactly when its cell is not in sight, every frame.
        for (i, &e) in game.soldiers.iter().enumerate() {
            let seen = game.sight.visible(ME, patrol(i, game.t));
            soldier_wrong += usize::from(seen == hidden.get(e).is_some());
            soldier_seen += usize::from(seen);
            soldier_hidden += usize::from(!seen);
        }
        // The tower or its ghost: the real one while its footprint is in sight, the ghost at the
        // height last seen while it is only explored.
        let footprint = game.sight.state_over(
            ME,
            TOWER - Vec2::splat(TOWER_HALF),
            TOWER + Vec2::splat(TOWER_HALF),
        );
        let ghost_height = world
            .query::<&Transform>()
            .get(game.ghost)
            .map(|t| t.scale.y * 2.0);
        match footprint {
            SightState::Visible => {
                tower_seen += 1;
                ghost_wrong += usize::from(
                    hidden.get(game.tower).is_some() || hidden.get(game.ghost).is_none(),
                );
            }
            SightState::Explored => {
                ghost_wrong += usize::from(
                    hidden.get(game.tower).is_none()
                        || hidden.get(game.ghost).is_some()
                        || ghost_height != game.seen_tower,
                );
                ghost_stale +=
                    usize::from(game.seen_tower.is_some_and(|h| h < tower_height(game.t)));
            }
            SightState::Unexplored => {
                ghost_wrong += usize::from(
                    hidden.get(game.tower).is_none() || hidden.get(game.ghost).is_none(),
                )
            }
        }
        let Some(report) = report else { continue };
        updates += 1;
        // Every cell against the definition.
        let eyes = [(HALL, HALL_SIGHT), (on_route(game.walked), SCOUT_SIGHT)];
        let states: Vec<SightState> = game.sight.states(ME).collect();
        for i in 0..cells {
            match definitely(centre(i), &eyes) {
                Some(true) => {
                    ever[i] = true;
                    wrong += usize::from(states[i] != SightState::Visible);
                }
                Some(false) => {
                    let want = if ever[i] {
                        SightState::Explored
                    } else {
                        SightState::Unexplored
                    };
                    wrong += usize::from(states[i] != want);
                }
                None => ambiguous += 1,
            }
            // A cell on an edge that fixed point put in sight was seen all the same.
            ever[i] |= states[i] == SightState::Visible;
            went_back += usize::from(
                last[i] != SightState::Unexplored && states[i] == SightState::Unexplored,
            );
        }
        let changed = states != last;
        last = states;
        version_wrong +=
            usize::from(changed != report.changed || report.changed != report.fog_bumped);
        let fog = world.get_resource::<FogOfWar>().expect("the fog");
        texel_wrong += fog
            .texels
            .iter()
            .zip(&last)
            .filter(|&(&t, &s)| t != SHADES[s as usize])
            .count();
        texel_wrong += usize::from(
            fog.texels.len() != cells
                || fog.width != CELLS
                || fog.height != CELLS
                || fog.origin != [-64.0, -64.0],
        );
        if lap_explored == 0 && game.walked >= route_length() {
            lap_explored = last
                .iter()
                .filter(|&&s| s != SightState::Unexplored)
                .count();
        }
    }
    let explored = last
        .iter()
        .filter(|&&s| s != SightState::Unexplored)
        .count();
    let cost = [(80, 400, false), (80, 400, true), (256, 400, false)]
        .map(|(n, sources, clustered)| sight_cost(n, sources, clustered));

    let ok = updates >= 370
        && wrong == 0
        && went_back == 0
        && texel_wrong == 0
        && version_wrong == 0
        && soldier_wrong == 0
        && soldier_seen > 0
        && soldier_hidden > 0
        && ghost_wrong == 0
        && ghost_stale > 0
        && tower_seen > 0
        && explored >= lap_explored
        && explored > cells / 3;
    println!(
        "sis --test: {updates} sight updates; cells against the definition wrong {wrong} (on an edge {ambiguous}), went back to unexplored {went_back}; \
         texels wrong {texel_wrong}, version off {version_wrong}; soldiers wrong {soldier_wrong} (seen {soldier_seen}, hidden {soldier_hidden} soldier-frames); \
         tower seen {tower_seen} frames, ghost wrong {ghost_wrong}, ghost older than the tower {ghost_stale} frames; explored {explored} of {cells} cells; \
         an update for 400 sources — 160 m map spread {:.0} us, clustered {:.0} us, 512 m map {:.0} us (+ texels {:.0}/{:.0}/{:.0} us) → {}",
        cost[0].0,
        cost[1].0,
        cost[2].0,
        cost[0].1,
        cost[1].1,
        cost[2].1,
        if ok { "ok" } else { "FAILED" }
    );
    ok
}

fn route_length() -> f32 {
    (0..ROUTE.len())
        .map(|i| ROUTE[i].distance(ROUTE[(i + 1) % ROUTE.len()]))
        .sum()
}

/// The mean cost of one player's sight update with `sources` eyes of 8–18 m on a map of `n × n`
/// cells of 2 m, and of writing its texels, microseconds. The eyes move a little each update, as
/// units walking do; `clustered` puts them all in one army a quarter of the map across.
fn sight_cost(n: u32, sources: usize, clustered: bool) -> (f64, f64) {
    const RUNS: usize = 60;
    let mut sight = SightGrid::centred(CELL, n, n, 1).expect("cells");
    let span = if clustered {
        n as f32 * CELL * 0.25
    } else {
        n as f32 * CELL * 0.95
    };
    let eyes = |k: usize| -> Vec<SightSource> {
        (0..sources)
            .map(|i| {
                let (a, b) = (
                    (i * 7919 % 1009) as f32 / 1009.0,
                    (i * 104_729 % 1013) as f32 / 1013.0,
                );
                let walk = k as f32 * 0.3;
                SightSource::new(
                    Vec2::new((a - 0.5) * span + walk, (b - 0.5) * span),
                    8.0 + (i % 6) as f32 * 2.0,
                )
            })
            .collect()
    };
    let all: Vec<Vec<SightSource>> = (0..RUNS).map(eyes).collect();
    let mut texels = Vec::new();
    let (mut update, mut write) = (0.0, 0.0);
    for e in &all {
        let t = Instant::now();
        std::hint::black_box(sight.update(0, e.iter().copied()));
        update += t.elapsed().as_secs_f64();
        let t = Instant::now();
        std::hint::black_box(sight.write_texels(0, SHADES, &mut texels));
        write += t.elapsed().as_secs_f64();
    }
    (update * 1e6 / RUNS as f64, write * 1e6 / RUNS as f64)
}

fn main() {
    if std::env::args().any(|a| a == "--test") {
        gizmo::simple::run_self_test(self_test);
    }
    App::<SimpleSceneState>::new("Gizmo Engine - Sis", 1280, 720)
        .with_simple_scene(|scene, _state| {
            let font = scene.renderer.default_font();
            scene.world.spawn_bundle((
                Transform::new(Vec3::ZERO)
                    .with_rotation(Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.8)),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::new(1.0, 0.95, 0.85), 2.4, LightRole::Sun),
            ));
            scene.world.spawn_bundle(CameraBundle {
                // From the south, your hall in the near corner, the enemy's tower across the map.
                position: Vec3::new(0.0, 95.0, -92.0),
                yaw: std::f32::consts::FRAC_PI_2,
                pitch: -0.82,
                primary: true,
                far: 600.0,
                ..Default::default()
            });
            let game = setup(scene.world, Some(font));
            scene.world.insert_resource(game);
        })
        .replace_update(update)
        .run()
        .expect("the app could not run");
}
