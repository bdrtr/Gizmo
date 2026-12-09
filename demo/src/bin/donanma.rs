//! # Donanma — elli gemi dalgada, biri batınca suyun fiziğine
//!
//! Elli gemi açık denizde kendi çemberlerinde dolanır; hiçbiri katı cisim değildir: oyun onları
//! kendisi yürütür (bir strateji oyununun gezinme ajanı gibi), `Afloat` her karede dalganın baş,
//! kıç ve iki yandaki yüksekliğinden gövdenin yüksekliğini, baş-kıç ve yan yatışını koyar. Bir gemi
//! batırılınca `begin_sinking` onu suyun (`FluidZone`) dinamik bir kutusuna çevirir; `Sinking`
//! başa doğru su aldırır, gemi başından yatarak iner ve dipte durur.
//!
//! | girdi | iş |
//! |---|---|
//! | **K** | merkeze en yakın gemiyi batır |
//! | **R** | baştan |
//!
//! `donanma --test` pencere açmaz: 20 saniye elli gemi dalgada (rota korunuyor mu, gemiler inip
//! kalkıyor mu, yatış sınırda mı), sonra onu batırılır ve 40 saniye izlenir (hepsi suyun altına
//! iniyor mu, başından mı gidiyor, yerinden ne kadar kayıyor), en sonda kalan kırkı da batırılır
//! ve 50 batan gövdeyle fizik adımı ölçülür. Aynı koşu iki kez yapılır, sonuç bit bit aynı olmalı.
//! Süreler yazılır (kararı etkilemez): kare başına 50 gövdenin dalgası ve 50 batan gövdenin adımı.
//!
//! ## Motorda bulunan eksikler (bu oyunu yazarken)
//!
//! - **Yüzmenin tek yolu tam fizikti.** Bir gövdeyi suda tutmak için onu `FluidZone`'da bir katı
//!   cisim yapmak gerekiyordu; elli gemiyi kendi yürüten bir oyunun gemileri suyun üstünde düz
//!   kayıyordu ya da her biri ayrı bir cisim olup oyunun yürüttüğü yerden kopuyordu. **Düzeltildi:**
//!   `Afloat` (dalgaya göre yükseklik ve yatış, durumsuz) ve `Swell`.
//! - **Batmanın yolu yoktu.** Yüzen bir cismi batırmak için oyunun kütlesini kendisi değiştirmesi
//!   gerekiyordu; bir anda ağırlaşan gövde düz iniyordu. **Düzeltildi:** `begin_sinking` ve `Sinking`
//!   — su bir süre içinde, başa doğru bir noktadan girer (`sinking_system`, her fizik adımında,
//!   `FixedPhysics` ve `GameplayPhysicsPlugin` içinde).

use gizmo::core::hierarchy::HierarchyExt;
use gizmo::core::input::Input;
use gizmo::physics::world::{FluidZone, PhysicsWorld, ZoneShape};
use gizmo::physics::{
    afloat_system, begin_sinking, Afloat, Collider, RigidBody, SinkSpec, Sinking, Swell,
};
use gizmo::prelude::*;
use gizmo::renderer::components::{Text, TextAnchor};
use gizmo::renderer::text::FontId;
use gizmo::simple::{sync_transforms, FixedPhysics, SimpleAppExt, SimpleSceneState};

const SHIPS: usize = 50;
/// Gövdenin yarı ölçüleri: 3 m en, 2 m boy, 10 m uzunluk.
const HULL: Vec3 = Vec3::new(1.5, 1.0, 5.0);
/// Denizin dibi.
const FLOOR: f32 = -25.0;
const SEA: f32 = 90.0;
const SPEED: f32 = 3.0;
const HZ: u32 = 60;

/// Bir gemi: dolandığı çember.
#[derive(Clone, Copy)]
struct Ship {
    centre: Vec3,
    radius: f32,
    angle: f32,
}
impl gizmo::core::component::Component for Ship {}

fn hull() -> Afloat {
    // Gövde kendi suyunun 0,45'i ağırlığında (`SinkSpec`'in varsayılanı): 2 m'lik boyunun 0,9 m'si
    // suda, merkezi su çizgisinin 0,1 m üstünde — batmaya başladığı an da orada yüzer.
    let submerged = 0.45 * 2.0 * HULL.y;
    Afloat::new(0.0, 2.0 * HULL.z, 2.0 * HULL.x)
        .with_draft(submerged - HULL.y)
        .with_swell(Swell::new(0.3, 16.0, 5.0).with_heading(0.4))
}

fn spawn_sea(world: &mut World) {
    let mut physics = PhysicsWorld::new().with_gravity(Vec3::new(0.0, -9.81, 0.0));
    physics.fluid_zones.push(FluidZone {
        shape: ZoneShape::Box {
            min: Vec3::new(-SEA, FLOOR, -SEA),
            max: Vec3::new(SEA, 0.0, SEA),
        },
        density: 1000.0,
        linear_drag: 2000.0,
        quadratic_drag: 2000.0,
        ..Default::default()
    });
    world.insert_resource(physics);
    // Dip: batan gövdenin durduğu yer.
    world.spawn_bundle((
        Transform::new(Vec3::new(0.0, FLOOR - 1.0, 0.0)),
        RigidBody::new_static(),
        Collider::box_collider(Vec3::new(SEA, 1.0, SEA)),
    ));
}

/// Gemiler on sütun beş sıra, her biri kendi 6–10 m'lik çemberinde.
fn spawn_fleet(world: &mut World, visual: bool) -> Vec<Entity> {
    (0..SHIPS)
        .map(|i| {
            let centre = Vec3::new(
                (i % 10) as f32 * 16.0 - 72.0,
                0.0,
                (i / 10) as f32 * 30.0 - 60.0,
            );
            let ship = Ship {
                centre,
                radius: 6.0 + (i % 5) as f32,
                angle: i as f32 * 0.7,
            };
            let e = world.spawn_bundle((Transform::new(centre), ship, hull()));
            if visual {
                world.add_component(e, GlobalTransform::default());
                for (offset, half, colour) in [
                    (Vec3::ZERO, HULL, "#6E4B2A"),
                    (
                        Vec3::new(0.0, 1.2, 0.0),
                        Vec3::new(1.3, 0.2, 4.6),
                        "#B08B5A",
                    ),
                    (
                        Vec3::new(0.0, 4.5, -0.5),
                        Vec3::new(0.15, 3.5, 0.15),
                        "#3B2A1A",
                    ),
                    (
                        Vec3::new(0.0, 5.0, -0.3),
                        Vec3::new(1.6, 2.0, 0.05),
                        "#E8E0CC",
                    ),
                ] {
                    let part = world.spawn_bundle((
                        Transform::new(offset).with_scale(half),
                        GlobalTransform::default(),
                        MeshSource("standard_cube".into()),
                        MaterialDesc::new().with_pbr(Color::srgb_hex(colour).to_vec4(), 0.8, 0.0),
                        MeshRenderer::new(),
                    ));
                    world.add_child(e, part);
                }
            }
            e
        })
        .collect()
}

/// Gemiler bir kare boyu çemberlerinde ilerler: yer ve rota oyunun, yükseklik ve yatış dalganın.
fn sail(world: &mut World, dt: f32) {
    let mut ships = world.query_mut::<(&mut Transform, &mut Ship, &Afloat)>();
    for (mut t, mut ship, _) in ships.iter_mut() {
        ship.angle += SPEED / ship.radius * dt;
        let (s, c) = ship.angle.sin_cos();
        t.position = ship.centre + Vec3::new(c, 0.0, s) * ship.radius;
        // Teğet yön: açının arttığı yön (−sin, cos); gövdenin önü −Z.
        let ahead = Vec3::new(-s, 0.0, c);
        t.rotation = Quat::from_rotation_y((-ahead.x).atan2(-ahead.z));
    }
}

fn sink(world: &mut World, ship: Entity) -> bool {
    begin_sinking(world, ship, HULL, SinkSpec::default())
}

/// Bir koşunun sonucu.
#[derive(Default)]
struct Run {
    heading_error: f32,
    heights: (f32, f32),
    worst_tilt: f32,
    finals: Vec<Vec3>,
    under: usize,
    by_the_head: usize,
    drift: f32,
    swell_us: f64,
    step_ms: f64,
}

fn play() -> Run {
    let mut world = World::new();
    spawn_sea(&mut world);
    let fleet = spawn_fleet(&mut world, false);
    let mut physics = FixedPhysics::new(HZ);
    let dt = 1.0 / HZ as f32;
    let mut run = Run {
        heights: (f32::MAX, f32::MIN),
        ..Default::default()
    };
    let mut time = 0.0f32;
    let mut swell_time = std::time::Duration::ZERO;
    let mut frame = |world: &mut World, time: &mut f32, timed: &mut std::time::Duration| {
        sail(world, dt);
        let started = std::time::Instant::now();
        afloat_system(world, *time);
        *timed += started.elapsed();
        physics.advance(world, dt);
        world.apply_commands();
        *time += dt;
    };
    // 20 s elli gemi dalgada.
    for _ in 0..20 * HZ {
        frame(&mut world, &mut time, &mut swell_time);
        for (t, ship) in world.query::<(&Transform, &Ship)>().iter() {
            let ahead = t.rotation * Vec3::NEG_Z;
            let want = Vec3::new(-ship.angle.sin(), 0.0, ship.angle.cos());
            run.heading_error = run
                .heading_error
                .max(Vec3::new(ahead.x, 0.0, ahead.z).normalize().distance(want));
            run.heights = (
                run.heights.0.min(t.position.y),
                run.heights.1.max(t.position.y),
            );
            run.worst_tilt = run
                .worst_tilt
                .max((t.rotation * Vec3::Y).angle_between(Vec3::Y).to_degrees());
        }
    }
    run.swell_us = swell_time.as_secs_f64() * 1e6 / (20 * HZ) as f64;
    // Onu batar; kalanlar seyre devam eder.
    let sunk: Vec<Entity> = fleet.iter().copied().step_by(5).collect();
    let start: Vec<Vec3> = sunk
        .iter()
        .map(|&e| world.get::<Transform>(e).map_or(Vec3::ZERO, |t| t.position))
        .collect();
    for &e in &sunk {
        assert!(sink(&mut world, e), "gemi suda");
    }
    let mut lowest_pitch = vec![0.0f32; sunk.len()];
    for _ in 0..40 * HZ {
        frame(&mut world, &mut time, &mut swell_time);
        for (k, &e) in sunk.iter().enumerate() {
            let Some(t) = world.get::<Transform>(e).copied() else {
                continue;
            };
            let ahead = t.rotation * Vec3::NEG_Z;
            lowest_pitch[k] = lowest_pitch[k].min(ahead.y.asin().to_degrees());
        }
    }
    for (k, &e) in sunk.iter().enumerate() {
        let p = world
            .get::<Transform>(e)
            .map_or(Vec3::splat(f32::NAN), |t| t.position);
        if p.is_finite() && p.y + HULL.length() < 0.0 {
            run.under += 1;
        }
        if lowest_pitch[k] < -10.0 {
            run.by_the_head += 1;
        }
        run.drift = run
            .drift
            .max(Vec2::new(p.x - start[k].x, p.z - start[k].z).length());
    }
    // Kalan kırk da batar: 50 batan gövdeyle fizik adımı.
    for &e in &fleet {
        if world.get::<Sinking>(e).is_none() {
            sink(&mut world, e);
        }
    }
    let started = std::time::Instant::now();
    let steps = 10 * HZ;
    for _ in 0..steps {
        frame(&mut world, &mut time, &mut swell_time);
    }
    run.step_ms = started.elapsed().as_secs_f64() * 1e3 / steps as f64;
    run.finals = fleet
        .iter()
        .map(|&e| {
            world
                .get::<Transform>(e)
                .map_or(Vec3::splat(f32::NAN), |t| t.position)
        })
        .collect();
    run
}

/// `--test`.
fn self_test() -> bool {
    let a = play();
    let b = play();
    let same = a.finals.len() == b.finals.len()
        && a.finals
            .iter()
            .zip(&b.finals)
            .all(|(x, y)| x.to_array().map(f32::to_bits) == y.to_array().map(f32::to_bits));
    let rides = a.heights.1 - a.heights.0 > 0.2 && a.heights.0 > -1.5 && a.heights.1 < 1.5;
    let ok = a.heading_error < 1e-3
        && rides
        && a.worst_tilt <= 18.0
        && a.under == 10
        && a.by_the_head == 10
        && a.drift < 15.0
        && same;
    println!(
        "donanma --test: 50 gemi dalgada — rotadan en çok {:.5}, yükseklik {:.2}..{:.2} m, en çok {:.1}° yattı; batırılan 10 gemiden suyun altında {}, başından giden {}, en çok {:.1} m kaydı; iki koşu {}; kare başına 50 gövdenin dalgası {:.1} µs, 50 batan gövdeyle kare {:.2} ms → {}",
        a.heading_error,
        a.heights.0,
        a.heights.1,
        a.worst_tilt,
        a.under,
        a.by_the_head,
        a.drift,
        if same { "aynı" } else { "FARKLI" },
        a.swell_us,
        a.step_ms,
        if ok { "tamam" } else { "BAŞARISIZ" }
    );
    ok
}

struct Game {
    physics: FixedPhysics,
    fleet: Vec<Entity>,
    time: f32,
    hud: Entity,
}

fn main() {
    if std::env::args().any(|a| a == "--test") {
        gizmo::simple::run_self_test(self_test);
    }
    App::<SimpleSceneState>::new("Gizmo Engine - Donanma", 1280, 720)
        .with_simple_scene(|scene, _state| {
            let font = load_font(scene.renderer);
            spawn_sea(scene.world);
            scene.world.spawn_bundle((
                Transform::new(Vec3::new(0.0, -0.3, 0.0)).with_scale(Vec3::new(SEA, 0.01, SEA)),
                GlobalTransform::default(),
                MeshSource("standard_cube".into()),
                MaterialDesc::new().with_pbr(Color::srgb_hex("#1E4F7A").to_vec4(), 0.2, 0.0),
                MeshRenderer::new(),
            ));
            scene.world.spawn_bundle((
                Transform::new(Vec3::ZERO)
                    .with_rotation(Quat::from_rotation_y(0.5) * Quat::from_rotation_x(-0.9)),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::new(1.0, 0.95, 0.88), 2.0, LightRole::Sun),
            ));
            scene.world.spawn_bundle(CameraBundle {
                position: Vec3::new(0.0, 45.0, 95.0),
                yaw: -std::f32::consts::FRAC_PI_2,
                pitch: -0.45,
                primary: true,
                ..Default::default()
            });
            let fleet = spawn_fleet(scene.world, true);
            let hud = scene.world.spawn_bundle((Text::pinned(
                "",
                font,
                22.0,
                TextAnchor::TopLeft,
                Vec2::new(16.0, 16.0),
            ),));
            scene.world.insert_resource(Game {
                physics: FixedPhysics::new(HZ),
                fleet,
                time: 0.0,
                hud,
            });
        })
        .replace_update(update)
        .run()
        .expect("uygulama çalıştırılamadı");
}

fn update(world: &mut World, _state: &mut SimpleSceneState, dt: f32, input: &Input) {
    let Some(mut game) = world.remove_resource::<Game>() else {
        return;
    };
    let dt = dt.min(0.05);
    if input.is_key_just_pressed(KeyCode::KeyK as u32) {
        let afloat = game
            .fleet
            .iter()
            .copied()
            .filter(|&e| world.get::<Afloat>(e).is_some());
        let nearest = afloat.min_by(|&a, &b| {
            let d = |e: Entity| {
                world
                    .get::<Transform>(e)
                    .map_or(f32::MAX, |t| t.position.length())
            };
            d(a).total_cmp(&d(b))
        });
        if let Some(e) = nearest {
            sink(world, e);
        }
    }
    if input.is_key_just_pressed(KeyCode::KeyR as u32) {
        for id in game.fleet.drain(..) {
            if let Some(e) = world.live(id) {
                world.despawn_recursive(e);
            }
        }
        game.fleet = spawn_fleet(world, true);
    }
    sail(world, dt);
    afloat_system(world, game.time);
    game.physics.advance(world, dt);
    sync_transforms(world);
    game.time += dt;
    let down = game
        .fleet
        .iter()
        .filter(|&&e| world.get::<Sinking>(e).is_some())
        .count();
    let text = format!(
        "{} gemi dalgada, {down} batıyor ya da battı\nK: merkeze en yakın gemiyi batır   R: baştan",
        game.fleet.len() - down
    );
    if let Some(mut t) = world.query_mut::<&mut Text>().get_mut(game.hud) {
        if t.content != text {
            t.content = text;
        }
    }
    world.insert_resource(game);
}

fn load_font(renderer: &mut gizmo::renderer::Renderer) -> FontId {
    renderer.load_system_font().unwrap_or_else(|_| {
        renderer
            .load_font(gizmo::renderer::text::synthetic::synthetic_face())
            .expect("sentetik yüz her zaman ayrıştırılır")
    })
}
