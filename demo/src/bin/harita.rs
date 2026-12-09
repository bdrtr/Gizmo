//! # Harita — a strategy map's minimap
//!
//! A 160 m map in four by four regions: the south-west four are yours (blue), the north-east four
//! the enemy's (red), the rest nobody's. Your hall stands in the south-west with six soldiers round
//! it; a scout walks a square loop round the middle, and the ground it leaves behind stays explored.
//! Enemy soldiers patrol the middle and the north-east, seen only in sight.
//!
//! The minimap in the bottom-left corner shows all of it a few times a second: the ground's colours
//! (grass, a lake and its shore), who holds each region, the fog (never seen: black; seen before:
//! dimmed), your units and buildings and whatever enemy is in sight as squares — and, every frame the
//! camera moves, the ground the camera sees as a white outline.
//!
//! | input | does |
//! |---|---|
//! | **left click / drag on the minimap** | look there |
//! | **right click on the minimap** | send the selected soldiers there |
//! | **left click / box** in the world | select soldiers |
//! | **right click** in the world | send them |
//! | **WASD** | pan the camera |
//!
//! The minimap is `gizmo_rts::minimap` (`MinimapArea`, `MinimapCanvas`: pure, painted in layers) put
//! on the screen by `gizmo::rts`'s widget: `minimap_spawn` (a UI node whose image is the canvas),
//! `minimap_paint` (the game's layers, five times a second here), `minimap_input` (a click on it as a
//! world point) and `minimap_show` (the camera's view outlined, sent when it moved).
//!
//! `harita --test` opens no window. It plays fifty seconds and checks, at each repaint: your hall's
//! icon, a never-seen corner black, a seen point in your region its grass tinted blue, a point the
//! scout has left behind dimmed, and each enemy soldier drawn exactly when in sight. Then a click on
//! the minimap moves the camera to the world point under it and starts no box (the selection stays),
//! the view outline moves with the camera, a right click on the minimap sends the selected soldiers
//! there, and a click in the world still selects. Then it measures a repaint.
//!
//! ## What the engine lacked (found writing this)
//!
//! - **No minimap.** A screen sprite could show pixels a game wrote at runtime, and the sight grid
//!   gave a byte a cell; nothing mapped the ground to a canvas, painted it in layers or turned a click
//!   on it into a world point. **Fixed:** `gizmo_rts::minimap` and `gizmo::rts::{minimap_spawn,
//!   minimap_paint, minimap_input, minimap_show, camera_footprint}`.

use std::time::Instant;

use gizmo::core::component::IsHidden;
use gizmo::core::input::Input;
use gizmo::core::window::WindowInfo;
use gizmo::prelude::*;
use gizmo::renderer::components::{Text, TextAnchor};
use gizmo::renderer::fog_of_war::FogOfWar;
use gizmo::renderer::sprite::SpriteImageId;
use gizmo::rts::{
    camera_footprint, minimap_image, minimap_input, minimap_paint, minimap_place, minimap_show,
    minimap_spawn, rts_frame, rts_overlays, sight_to_fog_of_war, CellLayout, Minimap, MinimapArea,
    MinimapCanvas, OrderTarget, SelectMode, Selectable, Selection, SightGrid, SightSource,
};
use gizmo::simple::{set_text, HeadlessFrames, SimpleAppExt, SimpleSceneState};
use gizmo::ui::{BorderColor, Style, UiPlugin, UiRect, Val};

/// The map: 160 m square, centred on the origin.
const MAP: f32 = 160.0;
/// Sight cells: 80 × 2 m.
const CELLS: u32 = 80;
const CELL: f32 = 2.0;
/// Regions: 4 × 4 of 40 m.
const REGIONS: u32 = 4;
const ME: usize = 0;
/// The canvas, and the minimap's box on the screen (inside a 3 px border).
const CANVAS: u32 = 256;
const MINIMAP_PX: f32 = 240.0;
const BORDER_PX: f32 = 3.0;
const MARGIN_PX: f32 = 16.0;
const SIGHT_EVERY: f32 = 0.2;
const SHADES: [u8; 3] = [0, 110, 255];

const GRASS: [u8; 4] = [86, 124, 62, 255];
const SAND: [u8; 4] = [196, 180, 124, 255];
const WATER: [u8; 4] = [52, 92, 150, 255];
/// Who holds a region: nobody, you, the enemy.
const REGION_TINTS: [[u8; 4]; 3] = [[0, 0, 0, 0], [60, 110, 235, 80], [220, 50, 40, 80]];
const MY_ICON: [u8; 4] = [130, 200, 255, 255];
const HALL_ICON: [u8; 4] = [40, 90, 255, 255];
const ENEMY_ICON: [u8; 4] = [255, 60, 40, 255];
const ENEMY_HALL_ICON: [u8; 4] = [190, 30, 20, 255];

const LAKE: Vec2 = Vec2::new(-20.0, 10.0);
const LAKE_R: f32 = 12.0;
const SHORE: f32 = 2.5;
const HALL: Vec2 = Vec2::new(-52.0, 52.0);
const HALL_SIGHT: f32 = 20.0;
const ENEMY_HALL: Vec2 = Vec2::new(54.0, -54.0);
const SOLDIER_SIGHT: f32 = 9.0;
const SOLDIER_SPEED: f32 = 6.0;
const SCOUT_SIGHT: f32 = 14.0;
const SCOUT_SPEED: f32 = 7.0;
const ROUTE: [Vec2; 4] = [
    Vec2::new(-40.0, 40.0),
    Vec2::new(40.0, 40.0),
    Vec2::new(40.0, -40.0),
    Vec2::new(-40.0, -40.0),
];
/// Enemy patrols: the middle, the half-length along x, the speed.
const PATROLS: [(Vec2, f32, f32); 5] = [
    (Vec2::new(0.0, 0.0), 15.0, 2.0),
    (Vec2::new(30.0, -45.0), 10.0, 2.5),
    (Vec2::new(55.0, -20.0), 8.0, 1.5),
    (Vec2::new(-10.0, -52.0), 12.0, 2.0),
    (Vec2::new(45.0, 30.0), 6.0, 1.0),
];
/// The camera: its height over the focus and its tilt below the horizon.
const CAMERA_HEIGHT: f32 = 40.0;
const TILT: f32 = 0.96;
const PAN_SPEED: f32 = 40.0;

/// Who holds region `(x, z)`: 1 you (the south-west four), 2 the enemy (the north-east four).
fn owner(x: u32, z: u32) -> u8 {
    match (x < 2, z < 2) {
        (true, false) => 1,
        (false, true) => 2,
        _ => 0,
    }
}

/// The ground's colour at a point: the lake, its shore, grass.
fn ground(p: Vec2) -> [u8; 4] {
    let d = p.distance(LAKE);
    if d < LAKE_R {
        WATER
    } else if d < LAKE_R + SHORE {
        SAND
    } else {
        GRASS
    }
}

fn on_route(d: f32) -> Vec2 {
    let total: f32 = (0..ROUTE.len())
        .map(|i| ROUTE[i].distance(ROUTE[(i + 1) % ROUTE.len()]))
        .sum();
    let mut d = d.rem_euclid(total);
    for i in 0..ROUTE.len() {
        let (a, b) = (ROUTE[i], ROUTE[(i + 1) % ROUTE.len()]);
        if d <= a.distance(b) {
            return a + (b - a).normalize() * d;
        }
        d -= a.distance(b);
    }
    ROUTE[0]
}

fn patrol(i: usize, t: f32) -> Vec2 {
    let (centre, half, speed) = PATROLS[i];
    centre + Vec2::new(half * (t * speed / half).sin(), 0.0)
}

/// The game.
struct Game {
    sight: SightGrid,
    owners: Vec<u8>,
    t: f32,
    since_sight: f32,
    walked: f32,
    scout: Entity,
    soldiers: Vec<Entity>,
    /// Where each soldier was sent, if anywhere.
    targets: Vec<Option<Vec2>>,
    enemies: Vec<Entity>,
    enemy_hall: Entity,
    camera: Entity,
    /// The ground point the camera looks at.
    focus: Vec2,
    hud: Option<Entity>,
    /// Repaints so far, and the last one's cost, microseconds.
    repaints: u32,
    paint_us: f64,
}

fn spawn_block(world: &mut World, at: Vec3, scale: Vec3, colour: Vec4, mesh: &str) -> Entity {
    world.spawn_bundle((
        Transform::new(at).with_scale(scale),
        GlobalTransform::default(),
        MeshSource(mesh.into()),
        MaterialDesc::new().with_pbr(colour, 0.85, 0.0),
        MeshRenderer::new(),
    ))
}

fn srgb(c: [u8; 4]) -> Vec4 {
    Color::srgb_hex(&format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])).to_vec4()
}

/// The minimap's box: its top-left and size with the border, window pixels.
fn minimap_rect(window: Vec2) -> (Vec2, Vec2) {
    let size = MINIMAP_PX + 2.0 * BORDER_PX;
    (
        Vec2::new(MARGIN_PX, window.y - MARGIN_PX - size),
        Vec2::splat(size),
    )
}

fn window(world: &World) -> Vec2 {
    world
        .get_resource::<WindowInfo>()
        .map_or(Vec2::new(1280.0, 720.0), |w| Vec2::new(w.width, w.height))
}

fn setup(
    world: &mut World,
    font: Option<gizmo::renderer::text::FontId>,
    image: SpriteImageId,
) -> Game {
    let half = MAP * 0.5;
    spawn_block(
        world,
        Vec3::new(0.0, -0.5, 0.0),
        Vec3::new(half, 0.5, half),
        srgb(GRASS),
        "standard_cube",
    );
    spawn_block(
        world,
        Vec3::new(LAKE.x, 0.01, LAKE.y),
        Vec3::new(LAKE_R + SHORE, 0.01, LAKE_R + SHORE),
        srgb(SAND),
        "cylinder",
    );
    spawn_block(
        world,
        Vec3::new(LAKE.x, 0.03, LAKE.y),
        Vec3::new(LAKE_R, 0.01, LAKE_R),
        srgb(WATER),
        "cylinder",
    );
    // The regions' borders, as low walls of stones.
    for i in 1..REGIONS {
        let at = -half + i as f32 * MAP / REGIONS as f32;
        spawn_block(
            world,
            Vec3::new(at, 0.15, 0.0),
            Vec3::new(0.15, 0.15, half),
            Vec4::new(0.45, 0.42, 0.38, 1.0),
            "standard_cube",
        );
        spawn_block(
            world,
            Vec3::new(0.0, 0.15, at),
            Vec3::new(half, 0.15, 0.15),
            Vec4::new(0.45, 0.42, 0.38, 1.0),
            "standard_cube",
        );
    }
    spawn_block(
        world,
        Vec3::new(HALL.x, 2.5, HALL.y),
        Vec3::new(4.0, 2.5, 4.0),
        srgb(HALL_ICON),
        "standard_cube",
    );
    let enemy_hall = spawn_block(
        world,
        Vec3::new(ENEMY_HALL.x, 2.5, ENEMY_HALL.y),
        Vec3::new(4.0, 2.5, 4.0),
        srgb(ENEMY_HALL_ICON),
        "standard_cube",
    );
    let unit = |world: &mut World, colour: [u8; 4]| {
        spawn_block(
            world,
            Vec3::ZERO,
            Vec3::new(0.6, 1.0, 0.6),
            srgb(colour),
            "cylinder",
        )
    };
    let soldiers: Vec<Entity> = (0..6)
        .map(|i| {
            let e = unit(world, MY_ICON);
            let a = i as f32 * std::f32::consts::TAU / 6.0;
            set_at(world, e, HALL + Vec2::new(a.cos(), a.sin()) * 8.0);
            world.add_component(e, Selectable::unit(1, 0.6, 1.0));
            e
        })
        .collect();
    let scout = unit(world, MY_ICON);
    let enemies = (0..PATROLS.len())
        .map(|_| unit(world, ENEMY_ICON))
        .collect();
    let mut fog = FogOfWar::new([0.0; 2], [1.0; 2], 1, 1);
    fog.floor = 0.08;
    world.insert_resource(fog);
    let hud = font.map(|font| {
        world.spawn_bundle((Text::pinned(
            "",
            font,
            18.0,
            TextAnchor::TopLeft,
            Vec2::new(16.0, 16.0),
        ),))
    });
    let camera = world.spawn_bundle(CameraBundle {
        position: Vec3::ZERO,
        yaw: -std::f32::consts::FRAC_PI_2,
        pitch: -TILT,
        primary: true,
        far: 800.0,
        ..Default::default()
    });

    // The minimap: the canvas over the whole map, the ground's colours as its base, a border.
    let area = MinimapArea::centred(Vec2::splat(MAP), CANVAS, CANVAS).expect("a map");
    let (at, size) = minimap_rect(window(world));
    let node = minimap_spawn(world, image, area, at, size);
    if let Some(mut style) = world.query_mut::<&mut Style>().get_mut(node) {
        style.border = UiRect::all(Val::Px(BORDER_PX));
    }
    world.add_component(node, BorderColor(Vec4::new(0.85, 0.75, 0.5, 1.0)));
    world
        .get_resource_mut::<Minimap>()
        .expect("spawned")
        .canvas_mut()
        .set_base(ground);

    let owners = (0..REGIONS * REGIONS)
        .map(|i| owner(i % REGIONS, i / REGIONS))
        .collect();
    let sight = SightGrid::centred(CELL, CELLS, CELLS, 1).expect("a grid of cells");
    let mut game = Game {
        sight,
        owners,
        t: 0.0,
        since_sight: SIGHT_EVERY,
        walked: 0.0,
        scout,
        targets: vec![None; soldiers.len()],
        soldiers,
        enemies,
        enemy_hall,
        camera,
        focus: HALL + Vec2::new(10.0, -10.0),
        hud,
        repaints: 0,
        paint_us: 0.0,
    };
    place_camera(world, &game);
    move_units(world, &mut game, 0.0);
    game
}

fn set_at(world: &mut World, e: Entity, at: Vec2) {
    if let Some(mut t) = world.query_mut::<&mut Transform>().get_mut(e) {
        t.position = Vec3::new(at.x, 1.0, at.y);
    }
}

fn at_of(world: &World, e: Entity) -> Vec2 {
    world
        .query::<&Transform>()
        .get(e)
        .map_or(Vec2::ZERO, |t| Vec2::new(t.position.x, t.position.z))
}

fn show(world: &mut World, e: Entity, shown: bool) {
    let hidden = world.query::<&IsHidden>().get(e).is_some();
    if shown && hidden {
        world.remove_component::<IsHidden>(e);
    } else if !shown && !hidden {
        world.add_component(e, IsHidden);
    }
}

/// The camera over its focus, looking north (−Z), tilted down.
fn place_camera(world: &mut World, game: &Game) {
    let back = CAMERA_HEIGHT / TILT.tan();
    if let Some(mut t) = world.query_mut::<&mut Transform>().get_mut(game.camera) {
        t.position = Vec3::new(game.focus.x, CAMERA_HEIGHT, game.focus.y + back);
    }
}

fn look_at(game: &mut Game, at: Vec2) {
    game.focus = at.clamp(Vec2::splat(-MAP * 0.5), Vec2::splat(MAP * 0.5));
}

/// Sends the selected soldiers to `at`, a little apart.
fn send(world: &World, game: &mut Game, at: Vec2) {
    let Some(selection) = world.get_resource::<Selection>() else {
        return;
    };
    for (k, e) in selection.entities().iter().enumerate() {
        if let Some(i) = game.soldiers.iter().position(|s| s == e) {
            let a = k as f32 * 2.4;
            game.targets[i] = Some(at + Vec2::new(a.cos(), a.sin()) * (k as f32).sqrt() * 1.6);
        }
    }
}

fn move_units(world: &mut World, game: &mut Game, dt: f32) {
    set_at(world, game.scout, on_route(game.walked));
    for i in 0..game.enemies.len() {
        set_at(world, game.enemies[i], patrol(i, game.t));
    }
    for i in 0..game.soldiers.len() {
        let Some(target) = game.targets[i] else {
            continue;
        };
        let at = at_of(world, game.soldiers[i]);
        let step = SOLDIER_SPEED * dt;
        let next = if at.distance(target) <= step {
            game.targets[i] = None;
            target
        } else {
            at + (target - at).normalize() * step
        };
        set_at(world, game.soldiers[i], next);
    }
}

/// One sight update, the fog redrawn, enemies shown or hidden, the minimap repainted.
fn sight_update(world: &mut World, game: &mut Game) {
    let mut eyes = vec![
        SightSource::new(HALL, HALL_SIGHT),
        SightSource::new(on_route(game.walked), SCOUT_SIGHT),
    ];
    eyes.extend(
        game.soldiers
            .iter()
            .map(|&s| SightSource::new(at_of(world, s), SOLDIER_SIGHT)),
    );
    game.sight.update(ME, eyes);
    if let Some(mut fog) = world.get_resource_mut::<FogOfWar>() {
        sight_to_fog_of_war(&game.sight, ME, SHADES, &mut fog);
    }
    for i in 0..game.enemies.len() {
        let seen = game.sight.visible(ME, patrol(i, game.t));
        show(world, game.enemies[i], seen);
    }
    let hall_seen = game.sight.visible(ME, ENEMY_HALL);
    show(world, game.enemy_hall, hall_seen);
    let t = Instant::now();
    minimap_paint(world, |canvas, world| paint(canvas, world, game));
    game.paint_us = t.elapsed().as_secs_f64() * 1e6;
    game.repaints += 1;
}

/// The game's layers: who holds what, the fog, icons.
fn paint(canvas: &mut MinimapCanvas, world: &World, game: &Game) {
    let regions = CellLayout::new(
        Vec2::splat(-MAP * 0.5),
        MAP / REGIONS as f32,
        REGIONS,
        REGIONS,
    )
    .expect("regions");
    canvas.tint_cells(regions, &game.owners, &REGION_TINTS);
    canvas.shade_sight(&game.sight, ME, SHADES);
    canvas.icon(HALL, 7, HALL_ICON);
    if world.query::<&IsHidden>().get(game.enemy_hall).is_none() {
        canvas.icon(ENEMY_HALL, 7, ENEMY_HALL_ICON);
    }
    for &e in game.soldiers.iter().chain([&game.scout]) {
        canvas.icon(at_of(world, e), 3, MY_ICON);
    }
    let hidden = world.query::<&IsHidden>();
    for &e in &game.enemies {
        if hidden.get(e).is_none() {
            canvas.icon(at_of(world, e), 3, ENEMY_ICON);
        }
    }
}

/// One frame: the minimap's and the rules' input, the camera, the units, the sight five times a
/// second, then the view outline.
fn update(world: &mut World, _state: &mut SimpleSceneState, dt: f32, input: &Input) {
    let (at, size) = minimap_rect(window(world));
    minimap_place(world, at, size);
    let pointer = minimap_input(world);
    let frame = rts_frame(world, dt);
    let Some(mut game) = world.remove_resource::<Game>() else {
        return;
    };
    if let Some(at) = pointer.look {
        look_at(&mut game, Vec2::new(at.x, at.z));
    }
    if let Some(at) = pointer.order {
        send(world, &mut game, Vec2::new(at.x, at.z));
    }
    for order in &frame.orders {
        if let Some(OrderTarget::Ground(at)) = order.target {
            send(world, &mut game, Vec2::new(at.x, at.z));
        }
    }
    // `move_axis`: WASD and the left stick, the diagonal no faster. Forward (W) is up the map, -z.
    let (mx, my) = input.move_axis();
    let pan = Vec2::new(mx, -my);
    let focus = game.focus + pan * PAN_SPEED * dt;
    look_at(&mut game, focus);
    place_camera(world, &game);

    game.t += dt;
    game.walked += SCOUT_SPEED * dt;
    move_units(world, &mut game, dt);
    game.since_sight += dt;
    if game.since_sight >= SIGHT_EVERY {
        game.since_sight -= SIGHT_EVERY;
        sight_update(world, &mut game);
    }
    if let Some(hud) = game.hud {
        let text = format!(
            "Minimap: left click or drag to look, right click to send the selected soldiers.\nWASD: pan. Box or click to select, right click to send.\nminimap repaint {:.0} us",
            game.paint_us
        );
        set_text(world, hud, &text);
    }
    world.insert_resource(game);
    minimap_show(world);
    rts_overlays(world);
}

// --- the test ------------------------------------------------------------------------------------

/// `c` scaled by `t / 255`, rounded — what the fog does to a channel.
fn scaled(c: [u8; 4], t: u8) -> [u8; 4] {
    let s = |v: u8| ((u32::from(v) * u32::from(t) + 127) / 255) as u8;
    [s(c[0]), s(c[1]), s(c[2]), c[3]]
}

/// `src` over `dst` by `src`'s alpha, rounded — what a tint does.
fn over(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    let a = u32::from(src[3]);
    let m = |s: u8, d: u8| ((u32::from(s) * a + u32::from(d) * (255 - a) + 127) / 255) as u8;
    [m(src[0], dst[0]), m(src[1], dst[1]), m(src[2], dst[2]), 255]
}

fn canvas_at(world: &World, at: Vec2) -> [u8; 4] {
    world
        .get_resource::<Minimap>()
        .and_then(|m| m.canvas().pixel_at_world(at))
        .unwrap_or([1, 2, 3, 4])
}

/// Whether any pixel of the shown picture within one pixel of world point `at` is white.
fn outlined_near(world: &World, at: Vec2) -> bool {
    let map = world.get_resource::<Minimap>().expect("the minimap");
    let p = map.canvas().area().world_to_pixel(at).floor();
    let shown = map.shown();
    (-1..=1).any(|dy| {
        (-1..=1).any(|dx| {
            let (x, y) = (p.x as i32 + dx, p.y as i32 + dy);
            (0..CANVAS as i32).contains(&x)
                && (0..CANVAS as i32).contains(&y)
                && shown[((y * CANVAS as i32 + x) * 4) as usize..][..4] == [255; 4]
        })
    })
}

/// A point on the camera footprint's near edge, a quarter of the way from its bottom-left corner
/// (the middle is off the map with the camera over the east edge).
fn near_edge(world: &World) -> Vec2 {
    let f = camera_footprint(world, MAP * 2.0).expect("a footprint");
    let m = f[3] * 0.75 + f[2] * 0.25;
    Vec2::new(m.x, m.z)
}

fn self_test() -> bool {
    let mut world = World::new();
    world.insert_resource(WindowInfo {
        width: 1280.0,
        height: 720.0,
    });
    let game = setup(&mut world, None, SpriteImageId::placeholder(0));
    world.insert_resource(game);
    let mut run = HeadlessFrames::new(world).add_plugin(UiPlugin);

    // Fifty seconds of play, the minimap checked at each repaint.
    let (
        mut repaints,
        mut hall_wrong,
        mut dark_wrong,
        mut mine_wrong,
        mut dimmed_wrong,
        mut dimmed_seen,
    ) = (0, 0, 0, 0, 0, 0);
    let (mut enemy_wrong, mut enemy_drawn, mut enemy_hidden) = (0, 0, 0);
    let mine_seen = over(GRASS, REGION_TINTS[1]);
    // A point on the scout's loop, in nobody's region, out of every eye once the scout has passed.
    let trail = Vec2::new(0.0, 40.0);
    while run.elapsed < 50.0 {
        let before = run.world.get_resource::<Game>().map_or(0, |g| g.repaints);
        run.frame(1.0 / 60.0, update);
        let world = &run.world;
        let game = world.get_resource::<Game>().expect("the game");
        if game.repaints == before {
            continue;
        }
        repaints += 1;
        hall_wrong += usize::from(canvas_at(world, HALL) != HALL_ICON);
        // The enemy's corner, never seen in fifty seconds.
        dark_wrong += usize::from(canvas_at(world, Vec2::new(70.0, -74.0)) != [0, 0, 0, 255]);
        // Your region, in your hall's sight, no unit on it.
        mine_wrong += usize::from(canvas_at(world, Vec2::new(-40.0, 64.0)) != mine_seen);
        if game.sight.state(ME, trail) == gizmo::rts::SightState::Explored {
            dimmed_seen += 1;
            dimmed_wrong += usize::from(canvas_at(world, trail) != scaled(GRASS, SHADES[1]));
        }
        for (i, &e) in game.enemies.iter().enumerate() {
            let at = patrol(i, game.t);
            let seen = game.sight.visible(ME, at);
            let drawn = canvas_at(world, at_of(world, e)) == ENEMY_ICON;
            enemy_wrong += usize::from(seen != drawn);
            enemy_drawn += usize::from(drawn);
            enemy_hidden += usize::from(!seen);
        }
    }

    // A click on the minimap: the camera goes to the point under it, and no box starts.
    let rect = minimap_rect(Vec2::new(1280.0, 720.0));
    let content = rect.0 + Vec2::splat(BORDER_PX);
    let on_minimap = |fx: f32, fz: f32| content + Vec2::new(fx, fz) * MINIMAP_PX;
    let before_near = near_edge(&run.world);
    let two: Vec<Entity> = run.world.get_resource::<Game>().unwrap().soldiers[..2].to_vec();
    run.world
        .get_resource_mut::<Selection>()
        .unwrap()
        .apply(&two, SelectMode::Replace);
    let click = on_minimap(0.75, 0.25);
    run.input.set_mouse_position(click.x, click.y);
    run.input
        .on_mouse_button_pressed(gizmo::core::input::mouse::LEFT);
    run.frame(1.0 / 60.0, update);
    let focus = run.world.get_resource::<Game>().unwrap().focus;
    let focus_ok = focus.distance(Vec2::new(40.0, -40.0)) < 1e-3;
    // Dragged out over the world and let go: had a box started, it would select what is under it.
    run.input.set_mouse_position(640.0, 300.0);
    run.frame(1.0 / 60.0, update);
    run.input
        .on_mouse_button_released(gizmo::core::input::mouse::LEFT);
    run.frame(1.0 / 60.0, update);
    let kept = run.world.get_resource::<Selection>().unwrap().entities() == two.as_slice();
    let dragged_focus = run.world.get_resource::<Game>().unwrap().focus;
    // The view outline followed the camera: at its new near edge, gone from the old.
    let after_near = near_edge(&run.world);
    let outline_moved = outlined_near(&run.world, after_near)
        && !outlined_near(&run.world, before_near)
        && after_near.distance(before_near) > 20.0;

    // A right click on the minimap sends the two selected soldiers there.
    let target = Vec2::new(-20.0, -40.0);
    let order = on_minimap((target.x + 80.0) / MAP, (target.y + 80.0) / MAP);
    let distance = |w: &World| {
        two.iter()
            .map(|&e| at_of(w, e).distance(target))
            .sum::<f32>()
    };
    let far_before = distance(&run.world);
    run.input.set_mouse_position(order.x, order.y);
    run.input
        .on_mouse_button_pressed(gizmo::core::input::mouse::RIGHT);
    run.frame(1.0 / 60.0, update);
    run.input
        .on_mouse_button_released(gizmo::core::input::mouse::RIGHT);
    for _ in 0..180 {
        run.frame(1.0 / 60.0, update);
    }
    let walked = far_before - distance(&run.world);
    let others_still = run.world.get_resource::<Game>().unwrap().targets[2..]
        .iter()
        .all(Option::is_none);

    // A click in the world still selects: the camera back over the hall, a click on a soldier.
    let third = run.world.get_resource::<Game>().unwrap().soldiers[3];
    run.world.get_resource_mut::<Game>().unwrap().focus = HALL + Vec2::new(10.0, -10.0);
    run.frame(1.0 / 60.0, update);
    let world_click = gizmo::pointer::world_to_screen(
        &run.world,
        run.world
            .query::<&Transform>()
            .get(third)
            .expect("a soldier")
            .position,
    )
    .expect("in view");
    run.input.set_mouse_position(world_click.x, world_click.y);
    run.input
        .on_mouse_button_pressed(gizmo::core::input::mouse::LEFT);
    run.frame(1.0 / 60.0, update);
    run.input
        .on_mouse_button_released(gizmo::core::input::mouse::LEFT);
    run.frame(1.0 / 60.0, update);
    let selects = run.world.get_resource::<Selection>().unwrap().entities() == [third];

    let (paint_us, show_us) = repaint_cost(&mut run.world);
    let ok = repaints >= 240
        && hall_wrong == 0
        && dark_wrong == 0
        && mine_wrong == 0
        && dimmed_seen > 0
        && dimmed_wrong == 0
        && enemy_wrong == 0
        && enemy_drawn > 0
        && enemy_hidden > 0
        && focus_ok
        && dragged_focus.x > 70.0
        && kept
        && outline_moved
        && walked > 25.0
        && others_still
        && selects;
    println!(
        "harita --test: {repaints} repaints; hall icon wrong {hall_wrong}, unseen corner not black {dark_wrong}, your region seen not tinted {mine_wrong}, \
         the scout's trail not dimmed {dimmed_wrong} of {dimmed_seen}; enemies drawn wrong {enemy_wrong} (drawn {enemy_drawn}, out of sight {enemy_hidden} \
         enemy-repaints); a click on the minimap looks at {focus:?} (want (40, -40)), the drag after it at {dragged_focus:?}, the selection kept {kept}; \
         the view outline moved {outline_moved}; a right click on it sent two soldiers {walked:.1} m nearer, the rest stayed {others_still}; a click in \
         the world selects {selects}; a 256 × 256 repaint {paint_us:.0} us, an outline sent {show_us:.0} us → {}",
        if ok { "ok" } else { "FAILED" }
    );
    ok
}

/// The mean cost of a repaint (clear, tints, fog, icons) and of sending the view outline with it,
/// microseconds.
fn repaint_cost(world: &mut World) -> (f64, f64) {
    const RUNS: u32 = 200;
    let game = world.remove_resource::<Game>().expect("the game");
    let (mut paint_s, mut show_s) = (0.0, 0.0);
    for _ in 0..RUNS {
        let t = Instant::now();
        minimap_paint(world, |canvas, world| paint(canvas, world, &game));
        paint_s += t.elapsed().as_secs_f64();
        let t = Instant::now();
        minimap_show(world);
        show_s += t.elapsed().as_secs_f64();
    }
    world.insert_resource(game);
    (
        paint_s * 1e6 / f64::from(RUNS),
        show_s * 1e6 / f64::from(RUNS),
    )
}

fn main() {
    if std::env::args().any(|a| a == "--test") {
        gizmo::simple::run_self_test(self_test);
    }
    App::<SimpleSceneState>::new("Gizmo Engine - Harita", 1280, 720)
        .add_plugin(UiPlugin)
        .with_simple_scene(|scene, _state| {
            let font = scene.renderer.default_font();
            let area = MinimapArea::centred(Vec2::splat(MAP), CANVAS, CANVAS).expect("a map");
            let image = minimap_image(scene.renderer, &area).expect("the minimap's image");
            scene.world.spawn_bundle((
                Transform::new(Vec3::ZERO)
                    .with_rotation(Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.8)),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::new(1.0, 0.95, 0.85), 2.4, LightRole::Sun),
            ));
            let game = setup(scene.world, Some(font), image);
            scene.world.insert_resource(game);
        })
        .replace_update(update)
        .run()
        .expect("the app could not run");
}
