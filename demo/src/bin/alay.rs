//! # Alay — üç yüz asker, tek emir
//!
//! Bir ırmağın batı yakasında üç yüz asker: kılıçlılar, mızraklılar, okçular, karışık duruyor. Tek
//! emirle karşı yakaya yürürler: iki sığlıktan geçip, önde yakın dövüşçüler, arkada okçular, en
//! yavaşın hızıyla, varınca saf saf dizilerek. Yolları tek bir **akış alanından** okunur — üç yüz
//! A* araması değil, bir arama (`NavAgent::set_target_in_group`); yerleri ve hızları
//! `gizmo::rts::formation`'dan (`slots`, `pace`).
//!
//! | girdi | iş |
//! |---|---|
//! | **sağ tık** | alay oraya yürüsün |
//! | **R** | baştan |
//!
//! `alay --test` pencere açmaz: alay karşı yakaya yürür; kurulan akış alanı sayısı, en hızlı
//! askerin hızı, yerine varanlar, ön safla arka safın arası ve en uzun yapay zekâ karesi yazılır.
//!
//! ## Motorda bulunan eksikler (bu oyunu yazarken)
//!
//! - **Aynı yere giden her ajan kendi A* aramasını yapıyordu.** Üç yüz asker tek emirle üç yüz arama,
//!   her yeniden planlamada yine üç yüz. **Düzeltildi:** aynı karede aynı hücreye yol isteyen sekiz ya
//!   da daha çok ajan için bir `FlowField` kuruluyor ve saklanıyor (`FlowFields`, ızgara değişene
//!   dek); bir grup, herkes kendi yerine gitse de, grubun hedefiyle tek alanı paylaşıyor.
//! - **Grup diye bir şey yoktu.** Asker kendi hızıyla koşuyor, atlı öne fırlıyor, varınca yığın
//!   oluyordu. **Düzeltildi:** `formation::slots` herkese safında bir yer veriyor (önce yakın
//!   dövüşçü; safın içinde öndeki öne, yan yana duranlar yan yana — kimse kimsenin yolunu kesmiyor),
//!   `formation::pace` en yavaşın hızını, `NavAgent::speed_cap` onu tutturuyor.

use gizmo::ai::{FlowFields, NavAgent, NavGrid};
use gizmo::core::input::Input;
use gizmo::physics::Velocity;
use gizmo::prelude::*;
use gizmo::renderer::components::{Text, TextAnchor};
use gizmo::renderer::text::FontId;
use gizmo::rts::formation::{self, Member};
use gizmo::simple::{sync_transforms, SimpleAppExt, SimpleSceneState};

const SOLDIERS: usize = 300;
const SPACING: f32 = 1.6;
/// Irmak `x = 0` boyunca akar; sığlıklar bu `z` aralıklarında.
const FORDS: [(i32, i32); 2] = [(-30, -22), (18, 26)];
const START: Vec3 = Vec3::new(-40.0, 0.0, 0.0);
const ACROSS: Vec3 = Vec3::new(40.0, 0.0, 0.0);

/// Üç tür: safı (0 önde), en yüksek hızı, rengi.
const KINDS: [(u8, f32, &str); 3] = [
    (0, 3.2, "#B71C1C"),
    (0, 2.6, "#E65100"),
    (1, 3.0, "#1565C0"),
];

#[derive(Clone, Copy)]
struct Soldier {
    kind: usize,
}
gizmo::core::impl_component!(Soldier);

struct Regiment {
    worst_ai_ms: f32,
    recent_ai_ms: f32,
    fastest: f32,
    goal: Vec3,
    slots: Vec<(Entity, Vec3)>,
}

fn rng(s: &mut u64) -> u64 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    *s
}

fn spawn_regiment(world: &mut World, visual: bool) -> Regiment {
    let mut grid = NavGrid::centred_on(1.0, 120, 90, Vec3::ZERO);
    for z in -45..45 {
        if FORDS.iter().any(|&(a, b)| (a..b).contains(&z)) {
            continue;
        }
        for x in -2..2 {
            grid.add_obstacle_world(Vec3::new(x as f32 + 0.5, 0.0, z as f32 + 0.5));
        }
    }
    grid.needs_rebuild = false;
    world.insert_resource(grid);
    world.insert_resource(FlowFields::default());
    let mut s = 0x9E37_79B9_7F4A_7C15u64;
    for i in 0..SOLDIERS {
        // Karışık bir kalabalık: türler rastgele yerde.
        let at = START
            + Vec3::new(
                (i % 20) as f32 * 1.4 - 14.0,
                0.0,
                (i / 20) as f32 * 1.4 - 10.5,
            );
        let kind = (rng(&mut s) % 3) as usize;
        let e = world.spawn();
        world.add_component(e, Transform::new(at).with_scale(Vec3::new(0.5, 1.0, 0.5)));
        world.add_component(e, Velocity::default());
        world.add_component(
            e,
            NavAgent::new(KINDS[kind].1, 12.0, 0.4)
                .with_separation(0.6, 1.2)
                .yielding(),
        );
        world.add_component(e, Soldier { kind });
        if visual {
            world.add_component(e, GlobalTransform::default());
            world.add_component(e, MeshSource("standard_cube".into()));
            world.add_component(
                e,
                MaterialDesc::new().with_pbr(Color::srgb_hex(KINDS[kind].2).to_vec4(), 0.8, 0.0),
            );
            world.add_component(e, MeshRenderer::new());
        }
    }
    let mut regiment = Regiment {
        worst_ai_ms: 0.0,
        recent_ai_ms: 0.0,
        fastest: 0.0,
        goal: ACROSS,
        slots: Vec::new(),
    };
    order(world, &mut regiment, ACROSS);
    regiment
}

/// Tek emir: herkese safında bir yer, hepsine en yavaşın hızı, hepsine aynı grup hedefi.
fn order(world: &mut World, regiment: &mut Regiment, goal: Vec3) {
    let members: Vec<Member<Entity>> = {
        let ts = world.query::<&Transform>();
        world
            .query::<(Entity, &Soldier)>()
            .iter()
            .filter_map(|(e, s)| {
                Some(Member {
                    key: e,
                    at: ts.get(e)?.position,
                    rank: KINDS[s.kind].0,
                    speed: KINDS[s.kind].1,
                })
            })
            .collect()
    };
    let centre =
        members.iter().map(|m| m.at).fold(Vec3::ZERO, |a, p| a + p) / members.len().max(1) as f32;
    let facing = Vec2::new(goal.x - centre.x, goal.z - centre.z);
    let pace = formation::pace(&members);
    regiment.slots = formation::slots(&members, goal, facing, SPACING);
    regiment.goal = goal;
    for &(e, slot) in &regiment.slots {
        if let Some(mut a) = world.query_mut::<&mut NavAgent>().get_mut(e) {
            a.set_target_in_group(slot, goal, Some(pace));
        }
    }
}

/// Bir adım: yapay zekâ, hızın konuma işlenmesi. Yapay zekâ karesinin süresi ölçülür.
fn step(world: &mut World, regiment: &mut Regiment, dt: f32) {
    let t0 = std::time::Instant::now();
    gizmo::ai::system::ai_frame(world, dt);
    let ms = t0.elapsed().as_secs_f32() * 1000.0;
    regiment.worst_ai_ms = regiment.worst_ai_ms.max(ms);
    regiment.recent_ai_ms = regiment.recent_ai_ms * 0.95 + ms * 0.05;
    let moves: Vec<(Entity, Vec3)> = world
        .query::<(Entity, &Velocity)>()
        .iter()
        .map(|(e, v)| (e, v.linear))
        .collect();
    let steps: Vec<(Entity, Vec3)> = {
        let grid = world.get_resource::<NavGrid>();
        let ts = world.query::<&Transform>();
        moves
            .into_iter()
            .filter_map(|(id, v)| {
                regiment.fastest = regiment.fastest.max(Vec2::new(v.x, v.z).length());
                let next = ts.get(id)?.position + Vec3::new(v.x, 0.0, v.z) * dt;
                // Irmağa yürümesin: bir sonraki hücre kapalıysa durur, yol bulucu çevirir.
                grid.as_ref()
                    .is_none_or(|g| g.is_walkable(g.world_to_grid(next)))
                    .then_some((id, next))
            })
            .collect()
    };
    for (id, next) in steps {
        if let Some(mut t) = world.query_mut::<&mut Transform>().get_mut(id) {
            t.position = next;
        }
    }
}

/// Yerine varanlar (1,5 m içinde) ve ön safla arka safın, yürüyüş yönünde, ortalama arası.
fn standing(world: &World, regiment: &Regiment) -> (usize, f32) {
    let ts = world.query::<&Transform>();
    let ss = world.query::<&Soldier>();
    let arrived = regiment
        .slots
        .iter()
        .filter(|&&(e, slot)| ts.get(e).is_some_and(|t| t.position.distance(slot) < 1.5))
        .count();
    let forward = (regiment.goal - START).normalize_or_zero();
    let mean = |rank: u8| {
        let along: Vec<f32> = regiment
            .slots
            .iter()
            .filter(|&&(e, _)| ss.get(e).is_some_and(|s| KINDS[s.kind].0 == rank))
            .filter_map(|&(e, _)| ts.get(e).map(|t| t.position.dot(forward)))
            .collect();
        along.iter().sum::<f32>() / along.len().max(1) as f32
    };
    (arrived, mean(0) - mean(1))
}

/// `--test`: alay karşı yakaya yürür, 90 saniye.
fn self_test() -> bool {
    let mut world = World::new();
    let mut regiment = spawn_regiment(&mut world, false);
    let dt = 1.0 / 60.0;
    for frame in 0..60 * 90 {
        step(&mut world, &mut regiment, dt);
        if std::env::var_os("ALAY_DEBUG").is_some() && frame % 600 == 599 {
            let (arrived, lead) = standing(&world, &regiment);
            let (idle, failed, west) = {
                let ag = world.query::<&NavAgent>();
                let ts = world.query::<&Transform>();
                (
                    ag.iter().filter(|a| a.target.is_none()).count(),
                    ag.iter().filter(|a| a.route_failed()).count(),
                    ts.iter().filter(|t| t.position.x < 0.0).count(),
                )
            };
            println!("  {:3} s: yerinde {arrived:3}, hedefsiz {idle:3}, yolsuz {failed:3}, batıda {west:3}, ön saf önde {lead:.1} m", (frame + 1) / 60);
        }
    }
    let fields = world.get_resource::<FlowFields>().map_or(0, |f| f.built());
    let pace = KINDS.iter().map(|k| k.1).fold(f32::MAX, f32::min);
    let (arrived, lead) = standing(&world, &regiment);
    let finite = world
        .query::<&Transform>()
        .iter()
        .all(|t| t.position.is_finite());
    let ok = fields == 1
        && regiment.fastest <= pace + 0.05
        && arrived * 100 >= SOLDIERS * 97
        && lead > 3.0
        && finite;
    println!(
        "alay --test: {SOLDIERS} asker, {fields} akış alanı; en hızlısı {:.2} m/s (en yavaşın hızı {pace:.2}); {arrived} asker yerinde; ön saf arka saftan {lead:.1} m önde; en uzun yapay zekâ karesi {:.1} ms → {}",
        regiment.fastest,
        regiment.worst_ai_ms,
        if ok { "tamam" } else { "BAŞARISIZ" }
    );
    ok
}

struct Game {
    regiment: Regiment,
    hud: Entity,
}

fn main() {
    if std::env::args().any(|a| a == "--test") {
        gizmo::simple::run_self_test(self_test);
    }
    App::<SimpleSceneState>::new("Gizmo Engine - Alay", 1280, 720)
        .with_simple_scene(|scene, _state| {
            let font = load_font(scene.renderer);
            scene.world.spawn_bundle((
                Transform::new(Vec3::ZERO)
                    .with_rotation(Quat::from_rotation_y(0.5) * Quat::from_rotation_x(-1.1)),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::new(1.0, 0.95, 0.88), 1.8, LightRole::Sun),
            ));
            scene.world.spawn_bundle(CameraBundle {
                position: Vec3::new(0.0, 70.0, 55.0),
                yaw: -std::f32::consts::FRAC_PI_2,
                pitch: -0.95,
                primary: true,
                ..Default::default()
            });
            scene.world.spawn_bundle((
                Transform::new(Vec3::new(0.0, -0.05, 0.0)).with_scale(Vec3::new(60.0, 0.05, 45.0)),
                GlobalTransform::default(),
                MeshSource("standard_cube".into()),
                MaterialDesc::new().with_pbr(Color::srgb_hex("#6B8E3D").to_vec4(), 0.95, 0.0),
                MeshRenderer::new(),
            ));
            // Irmak, sığlıklar arasında.
            let mut from = -45;
            for &(a, b) in FORDS.iter().chain([(45, 45)].iter()) {
                let (z0, z1) = (from as f32, a as f32);
                scene.world.spawn_bundle((
                    Transform::new(Vec3::new(0.0, 0.0, (z0 + z1) * 0.5)).with_scale(Vec3::new(
                        2.0,
                        0.05,
                        (z1 - z0) * 0.5,
                    )),
                    GlobalTransform::default(),
                    MeshSource("standard_cube".into()),
                    MaterialDesc::new().with_pbr(Color::srgb_hex("#1E5A8C").to_vec4(), 0.3, 0.0),
                    MeshRenderer::new(),
                ));
                from = b;
            }
            let regiment = spawn_regiment(scene.world, true);
            let hud = scene.world.spawn_bundle((Text::pinned(
                "",
                font,
                22.0,
                TextAnchor::TopLeft,
                Vec2::new(16.0, 16.0),
            ),));
            scene.world.insert_resource(Game { regiment, hud });
        })
        .replace_update(update)
        .run()
        .expect("uygulama çalıştırılamadı");
}

fn update(world: &mut World, _state: &mut SimpleSceneState, dt: f32, input: &Input) {
    let Some(mut game) = world.remove_resource::<Game>() else {
        return;
    };
    if input.is_mouse_button_just_pressed(1) {
        if let Some(p) = gizmo::pointer::cursor_on_plane(world, Vec3::ZERO, Vec3::Y) {
            let walkable = world
                .get_resource::<NavGrid>()
                .is_some_and(|g| g.is_walkable(g.world_to_grid(p)));
            if walkable {
                order(world, &mut game.regiment, Vec3::new(p.x, 0.0, p.z));
            }
        }
    }
    if input.is_key_just_pressed(KeyCode::KeyR as u32) {
        let gone: Vec<Entity> = world
            .query::<(Entity, &Soldier)>()
            .iter()
            .map(|(e, _)| e)
            .collect();
        for id in gone {
            if let Some(e) = world.live(id) {
                world.despawn(e);
            }
        }
        game.regiment = spawn_regiment(world, true);
    }
    step(world, &mut game.regiment, dt.min(0.05));
    sync_transforms(world);
    let (arrived, _) = standing(world, &game.regiment);
    let fields = world.get_resource::<FlowFields>().map_or(0, |f| f.built());
    let text = format!(
        "{SOLDIERS} asker   yerinde {arrived}   akış alanı {fields}\nyapay zekâ {:.1} ms (en uzun {:.1})\nsağ tık: oraya yürü   R: baştan\nkırmızı kılıçlı · turuncu mızraklı (en yavaş) · mavi okçu",
        game.regiment.recent_ai_ms, game.regiment.worst_ai_ms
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
