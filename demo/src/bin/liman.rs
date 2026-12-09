//! # Liman — kıyı, ırmak, sığlık ve derin su
//!
//! Batıda kara, doğuda deniz; aralarında bir şerit sığlık. Karadan denize bir ırmak akar, ortasında
//! yürüyerek geçilen bir sığ geçit var. Sekiz kayık (sığ su teknesi) ırmak ağzından yukarı, geçidin
//! içinden geçerek ırmağın başına çıkar; aynı anda yirmi asker ırmağı geçitten geçer. Açık denizde
//! dört kalyon (derin su gemisi) iki çift hâlinde birbirine doğru gider ve çarpışmadan geçişir;
//! beşincisine ırmağın başı gösterilir: oraya yolu yoktur, sığlığa girmez, denizde bekler.
//!
//! Hepsi `NavGrid`'in yüzeyleriyle: `set_surface_world` (kara, geçit, sığ, derin) ve ajanın
//! `Travel`'ı (`NavAgent::with_travel`) — kim neyin üstünden geçer.
//!
//! | girdi | iş |
//! |---|---|
//! | **sağ tık** | kayıklar oraya gitsin (suda), askerler oraya yürüsün (karada) |
//! | **R** | baştan |
//!
//! `liman --test` pencere açmaz: 60 saniye oynar; karaya oturan tekne, sığlığa giren kalyon,
//! suya giren asker sayılır; kalyonların birbirine en çok ne kadar yaklaştığı, varanlar ve kıyıdaki
//! çıkarma yeri yazılır. Bir de aynı kıyıya bina konur: liman (`Footing::Shore`) yalnız yarısı suda
//! durabildiği yere, ev (`Footing::Land`) yalnız kuru yere, köprü (`Footing::Across`,
//! `PlacementGrid::span`) yalnız ırmağın bir kıyısından öbürüne.
//!
//! ## Motorda bulunan eksikler (bu oyunu yazarken)
//!
//! - **Izgara yalnız "duvar" ve "açık" biliyordu.** Su, ya herkese kapalı bir engel ya da herkese
//!   açık bir zemindi: gemi karaya, asker denize gidebilirdi. **Düzeltildi:** hücrenin yüzeyi
//!   (`Surface`: kara, geçit, sığ, derin) ve ajanın gidişi (`Travel`: kara, sığ su teknesi, derin su
//!   gemisi); `Mover` hem bunu hem kapı anahtarını taşır, A*, akış alanları, yol düzeltme ve hedefin
//!   açık hücreye kaydırılması onunla yapılır.
//! - **Kıyı diye bir şey yoktu.** **Düzeltildi:** `is_shore`, `nearest_shore` ve `landing_near` —
//!   bir teknenin yolcularını indireceği su hücresi ve karşısındaki kıyı.
//! - **Gemi kıyıdaki askeri itiyordu.** Ayrılma ve kaçınma herkesi herkesten ayırıyordu: kıyıya
//!   yanaşan 3 m'lik bir gövde kumsaldaki askerleri itip yürüyeni 1,4 m saptırıyordu. **Düzeltildi:**
//!   yüzenler yalnız yüzenlerle, karadakiler yalnız karadakilerle karşılaşır.
//! - **Bina yerleştirme suyu bilmiyordu.** `PlacementGrid` yalnız "boş" ve "dolu" biliyordu: su ya
//!   her binaya kapalıydı (liman da kurulamazdı) ya da hepsine açıktı (ev denize kurulurdu).
//!   **Düzeltildi:** hücre ayrıca kuru ya da sudur (`set_water`); bina bir zemin ister (`Footing`:
//!   kara ya da kıyı — en az yarısı suda, en az dörtte biri karada); `fits`, hayalet ve tık ona
//!   bakar, yollar suyun çevresinden dolaşır.
//! - **Köprü kurulamıyordu.** Ne bir zemin (iki ucu kuruda, arası suda) ne de kıyıdan kıyıya
//!   sürüklenen tek bir bina vardı. **Düzeltildi:** `Footing::Across` (her şeridi kuru, en çok
//!   `longest` hücre tek parça su, kuru) ve `Placing::span` / `PlacementGrid::span`: sürükleme en
//!   uzun gittiği eksene oturur ve ilk suya göre kırpılır, iki ucunda birer kuru hücre.

use gizmo::ai::{FlowFields, Mover, NavAgent, NavGrid, Surface, Travel};
use gizmo::core::input::Input;
use gizmo::physics::Velocity;
use gizmo::prelude::*;
use gizmo::renderer::components::{Text, TextAnchor};
use gizmo::renderer::text::FontId;
use gizmo::rts::{CellRect, Footing, PlacementGrid};
use gizmo::simple::{sync_transforms, SimpleAppExt, SimpleSceneState};

/// Kara `x < 36`, sığlık `36 ≤ x < 40`, deniz `x ≥ 40`.
const SHALLOWS_FROM: i32 = 36;
const SEA_FROM: i32 = 40;
/// Irmak `z` bu aralıkta, `x = -70`'ten kıyıya akar; geçit bu `x` aralığında.
const RIVER_Z: (i32, i32) = (-3, 3);
const RIVER_FROM: i32 = -70;
const FORD_X: (i32, i32) = (-12, -8);
const BOATS: usize = 8;
const SOLDIERS: usize = 20;
/// Kayıkların ırmağın başında durduğu yerler: ırmak boyunca bir sıra.
const UPRIVER: f32 = -40.0;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Boat,
    Galleon,
    Soldier,
}

#[derive(Clone, Copy)]
struct Unit {
    kind: Kind,
    target: Vec3,
}
gizmo::core::impl_component!(Unit);

fn surface(x: i32, z: i32) -> Surface {
    if x >= SEA_FROM {
        Surface::Deep
    } else if x >= SHALLOWS_FROM {
        Surface::Shallow
    } else if (RIVER_Z.0..RIVER_Z.1).contains(&z) && x >= RIVER_FROM {
        if (FORD_X.0..FORD_X.1).contains(&x) {
            Surface::Ford
        } else {
            Surface::Shallow
        }
    } else {
        Surface::Land
    }
}

fn grid() -> NavGrid {
    let mut g = NavGrid::centred_on(1.0, 200, 120, Vec3::ZERO);
    for x in -100..100 {
        for z in -60..60 {
            let s = surface(x, z);
            if s != Surface::Land {
                g.set_surface_world(Vec3::new(x as f32 + 0.5, 0.0, z as f32 + 0.5), s);
            }
        }
    }
    g.needs_rebuild = false;
    g
}

/// Bina yerleştirme ızgarası: yol bulmanınkiyle aynı hücreler, su hücreleri ıslak.
fn placement() -> PlacementGrid {
    let mut g = PlacementGrid::centred(1.0, 200, 120);
    for x in -100..100 {
        for z in -60..60 {
            if surface(x, z) != Surface::Land {
                let (cx, cz) = g.cell_at(Vec3::new(x as f32 + 0.5, 0.0, z as f32 + 0.5));
                g.set_water(
                    CellRect {
                        x: cx,
                        z: cz,
                        width: 1,
                        depth: 1,
                    },
                    true,
                );
            }
        }
    }
    g
}

/// 6 × 6 m'lik bir liman ve 4 × 4 m'lik bir ev nereye konabilir: kıyıda liman, karada liman,
/// denizde liman, kıyıda ev, karada ev, ırmağa ev; 3 m enindeki köprü: ırmağın bir kıyısından
/// öbürüne (en çok 12 m su), aynısı en çok 4 m suyu geçebilseydi, karadan denize. Doğrusu
/// [`FOOTINGS`].
fn footings() -> [bool; 9] {
    let g = placement();
    let at = |x: f32, z: f32, size: u32| g.footprint_at(Vec3::new(x, 0.0, z), (size, size));
    let harbour = |x: f32, z: f32| g.fits(at(x, z, 6), Footing::Shore);
    let house = |x: f32, z: f32| g.fits(at(x, z, 4), Footing::Land);
    let cell = |x: f32, z: f32| g.cell_at(Vec3::new(x, 0.0, z));
    let bridge = |from: (f32, f32), to: (f32, f32), longest: u32| {
        g.fits(
            g.span(cell(from.0, from.1), cell(to.0, to.1), 3, longest),
            Footing::Across { longest },
        )
    };
    [
        harbour(SHALLOWS_FROM as f32, 30.0),
        harbour(0.0, 30.0),
        harbour(60.0, 30.0),
        house(SHALLOWS_FROM as f32, 30.0),
        house(0.0, 30.0),
        house(-30.0, 0.0),
        bridge((-30.0, -8.0), (-30.0, 9.0), 12),
        bridge((-30.0, -8.0), (-30.0, 9.0), 4),
        bridge((20.0, 30.0), (60.0, 30.0), 12),
    ]
}

/// [`footings`]'in doğrusu.
const FOOTINGS: [bool; 9] = [true, false, false, false, true, false, true, false, false];

struct Harbour {
    /// Yanlış zemine çıkan adımlar: karaya oturan kayık, sığlığa giren kalyon, suya giren asker.
    aground: usize,
    /// Onlardan suya giren asker adımları.
    waded: usize,
    /// Birbirine doğru giden kalyon çiftlerinin en yakın arası.
    closest: f32,
    /// Çarpışma rotasındaki kalyon çiftleri.
    pairs: Vec<(Entity, Entity)>,
    /// Irmağın başına yolu olmayan kalyon.
    stranded: Option<Entity>,
}

fn spawn(world: &mut World, kind: Kind, at: Vec3, target: Vec3, visual: bool) -> Entity {
    let agent = match kind {
        Kind::Boat => NavAgent::new(3.5, 8.0, 0.8)
            .with_travel(Travel::ShallowDraught)
            .with_avoidance(0.9, 2.0)
            .with_separation(2.0, 1.2),
        Kind::Galleon => NavAgent::new(4.0, 5.0, 1.5)
            .with_travel(Travel::DeepDraught)
            .with_avoidance(3.0, 4.0)
            .with_separation(6.0, 1.5),
        Kind::Soldier => NavAgent::new(3.0, 12.0, 0.4)
            .with_separation(0.8, 1.2)
            .yielding(),
    };
    let mut agent = agent;
    agent.set_target(target);
    let e = world.spawn();
    let size = match kind {
        Kind::Boat => Vec3::new(0.8, 0.6, 1.8),
        Kind::Galleon => Vec3::new(2.4, 2.0, 5.0),
        Kind::Soldier => Vec3::new(0.5, 1.0, 0.5),
    };
    world.add_component(e, Transform::new(at).with_scale(size * 0.5));
    world.add_component(e, Velocity::default());
    world.add_component(e, agent);
    world.add_component(e, Unit { kind, target });
    if visual {
        let colour = match kind {
            Kind::Boat => "#8D6E63",
            Kind::Galleon => "#4E342E",
            Kind::Soldier => "#B71C1C",
        };
        world.add_component(e, GlobalTransform::default());
        world.add_component(e, MeshSource("standard_cube".into()));
        world.add_component(
            e,
            MaterialDesc::new().with_pbr(Color::srgb_hex(colour).to_vec4(), 0.8, 0.0),
        );
        world.add_component(e, MeshRenderer::new());
    }
    e
}

fn spawn_harbour(world: &mut World, visual: bool) -> Harbour {
    world.insert_resource(grid());
    world.insert_resource(FlowFields::default());
    // Kayıklar ırmak ağzının önünde, sığlıkta; her biri ırmağın başında kendi yerine.
    for i in 0..BOATS {
        let at = Vec3::new(
            38.5 + (i % 2) as f32 * 4.0,
            0.0,
            -7.0 + (i / 2) as f32 * 4.0,
        );
        let target = Vec3::new(UPRIVER - 3.0 * i as f32, 0.0, 0.0);
        spawn(world, Kind::Boat, at, target, visual);
    }
    // Askerler ırmağın kuzeyinde; geçitten güneye.
    for i in 0..SOLDIERS {
        let at = Vec3::new(
            -14.0 + (i % 5) as f32 * 1.5,
            0.0,
            14.0 + (i / 5) as f32 * 1.5,
        );
        let target = Vec3::new(
            -14.0 + (i % 5) as f32 * 1.5,
            0.0,
            -14.0 - (i / 5) as f32 * 1.5,
        );
        spawn(world, Kind::Soldier, at, target, visual);
    }
    // İki kalyon çifti, karşılıklı.
    let mut pairs = Vec::new();
    for z in [-30.0, 30.0] {
        let (west, east) = (Vec3::new(52.0, 0.0, z), Vec3::new(88.0, 0.0, z + 1.0));
        let a = spawn(world, Kind::Galleon, west, east, visual);
        let b = spawn(world, Kind::Galleon, east, west, visual);
        pairs.push((a, b));
    }
    // Irmağın başına gönderilen kalyon: yolu yok.
    let stranded = spawn(
        world,
        Kind::Galleon,
        Vec3::new(60.0, 0.0, 0.0),
        Vec3::new(UPRIVER, 0.0, 0.0),
        visual,
    );
    Harbour {
        aground: 0,
        waded: 0,
        closest: f32::MAX,
        pairs,
        stranded: Some(stranded),
    }
}

/// Bir adım: yapay zekâ, hızın konuma işlenmesi, zeminin denetimi.
fn step(world: &mut World, harbour: &mut Harbour, dt: f32) {
    gizmo::ai::system::ai_frame(world, dt);
    let moves: Vec<(Entity, Vec3)> = world
        .query::<(Entity, &Velocity)>()
        .iter()
        .map(|(e, v)| (e, v.linear))
        .collect();
    {
        let mut ts = world.query_mut::<&mut Transform>();
        for (e, v) in moves {
            if let Some(mut t) = ts.get_mut(e) {
                t.position += Vec3::new(v.x, 0.0, v.z) * dt;
            }
        }
    }
    let grid = world.get_resource::<NavGrid>().unwrap();
    let ts = world.query::<&Transform>();
    let agents = world.query::<(Entity, &NavAgent)>();
    for (e, a) in agents.iter() {
        let Some(t) = ts.get(e) else { continue };
        if a.travel.crosses(grid.surface_at_world(t.position)) {
            continue;
        }
        harbour.aground += 1;
        if !a.travel.is_afloat() {
            harbour.waded += 1;
        }
    }
    for &(a, b) in &harbour.pairs {
        if let (Some(ta), Some(tb)) = (ts.get(a), ts.get(b)) {
            harbour.closest = harbour.closest.min(ta.position.distance(tb.position));
        }
    }
}

/// Yerine varanlar (2 m içinde), türüne göre: kayık, kalyon çiftleri, asker.
fn arrived(world: &World, harbour: &Harbour) -> (usize, usize, usize) {
    let ts = world.query::<&Transform>();
    let mut n = (0, 0, 0);
    for (e, u) in world.query::<(Entity, &Unit)>().iter() {
        if Some(e) == harbour.stranded {
            continue;
        }
        let there = ts
            .get(e)
            .is_some_and(|t| t.position.distance(u.target) < 2.0);
        match (u.kind, there) {
            (Kind::Boat, true) => n.0 += 1,
            (Kind::Galleon, true) => n.1 += 1,
            (Kind::Soldier, true) => n.2 += 1,
            _ => {}
        }
    }
    n
}

/// `--test`: 60 saniye.
fn self_test() -> bool {
    let mut world = World::new();
    let mut harbour = spawn_harbour(&mut world, false);
    let dt = 1.0 / 60.0;
    for _ in 0..60 * 60 {
        step(&mut world, &mut harbour, dt);
    }
    let (boats, galleons, soldiers) = arrived(&world, &harbour);
    let stranded = harbour.stranded.and_then(|e| {
        let ts = world.query::<&Transform>();
        let ag = world.query::<&NavAgent>();
        Some((ts.get(e)?.position, ag.get(e)?.route_failed()))
    });
    let grid = world.get_resource::<NavGrid>().unwrap();
    // Irmağın başına kayıkla asker indirilecek kıyı.
    let landing = grid.landing_near(Vec3::new(UPRIVER, 0.0, 10.0), Travel::ShallowDraught, 12);
    let landing_ok = landing.is_some_and(|(water, shore)| {
        grid.walkable_as(water, Mover::new(Travel::ShallowDraught, None)) && grid.is_shore(shore)
    });
    let no_landing_for_a_galleon = grid
        .landing_near(Vec3::new(UPRIVER, 0.0, 10.0), Travel::DeepDraught, 12)
        .is_none();
    let stranded_ok =
        stranded.is_some_and(|(p, failed)| failed && grid.surface_at_world(p) == Surface::Deep);
    let finite = world
        .query::<&Transform>()
        .iter()
        .all(|t| t.position.is_finite());
    let footings = footings();
    let footings_ok = footings == FOOTINGS;
    let ok = harbour.aground == 0
        && footings_ok
        && harbour.closest > 5.4
        && boats == BOATS
        && galleons == 4
        && soldiers * 100 >= SOLDIERS * 95
        && stranded_ok
        && landing_ok
        && no_landing_for_a_galleon
        && finite;
    println!(
        "liman --test: yanlış zemine adım {} (suya giren asker {}); kalyonlar en çok {:.1} m yaklaştı (gövdeler 6 m); yerinde {boats}/{BOATS} kayık, {galleons}/4 kalyon, {soldiers}/{SOLDIERS} asker; ırmağa gönderilen kalyon {}; çıkarma yeri {:?}, kalyona {}; bina yerleri {} → {}",
        harbour.aground,
        harbour.waded,
        harbour.closest,
        if stranded_ok { "denizde bekliyor, yolu yok" } else { "YANLIŞ" },
        landing,
        if no_landing_for_a_galleon { "yok" } else { "VAR (yanlış)" },
        if footings_ok { "doğru (liman kıyıda, ev karada, köprü ırmağın üstünde)".to_string() } else { format!("YANLIŞ {footings:?}") },
        if ok { "tamam" } else { "BAŞARISIZ" }
    );
    ok
}

struct Game {
    harbour: Harbour,
    hud: Entity,
}

fn main() {
    if std::env::args().any(|a| a == "--test") {
        gizmo::simple::run_self_test(self_test);
    }
    App::<SimpleSceneState>::new("Gizmo Engine - Liman", 1280, 720)
        .with_simple_scene(|scene, _state| {
            let font = load_font(scene.renderer);
            scene.world.spawn_bundle((
                Transform::new(Vec3::ZERO)
                    .with_rotation(Quat::from_rotation_y(0.5) * Quat::from_rotation_x(-1.1)),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::new(1.0, 0.95, 0.88), 1.8, LightRole::Sun),
            ));
            scene.world.spawn_bundle(CameraBundle {
                position: Vec3::new(10.0, 110.0, 80.0),
                yaw: -std::f32::consts::FRAC_PI_2,
                pitch: -0.95,
                primary: true,
                ..Default::default()
            });
            // Zemin: her yüzey kendi rengiyle, sıra sıra şeritler.
            let tile =
                |world: &mut World, x0: f32, x1: f32, z0: f32, z1: f32, colour: &str, y: f32| {
                    world.spawn_bundle((
                        Transform::new(Vec3::new((x0 + x1) * 0.5, y, (z0 + z1) * 0.5))
                            .with_scale(Vec3::new((x1 - x0) * 0.5, 0.05, (z1 - z0) * 0.5)),
                        GlobalTransform::default(),
                        MeshSource("standard_cube".into()),
                        MaterialDesc::new().with_pbr(Color::srgb_hex(colour).to_vec4(), 0.9, 0.0),
                        MeshRenderer::new(),
                    ));
                };
            tile(
                scene.world,
                -100.0,
                SHALLOWS_FROM as f32,
                -60.0,
                60.0,
                "#6B8E3D",
                -0.06,
            );
            tile(
                scene.world,
                SHALLOWS_FROM as f32,
                SEA_FROM as f32,
                -60.0,
                60.0,
                "#4FA3C7",
                -0.06,
            );
            tile(
                scene.world,
                SEA_FROM as f32,
                100.0,
                -60.0,
                60.0,
                "#1E4F7A",
                -0.06,
            );
            tile(
                scene.world,
                RIVER_FROM as f32,
                SHALLOWS_FROM as f32,
                RIVER_Z.0 as f32,
                RIVER_Z.1 as f32,
                "#4FA3C7",
                -0.02,
            );
            tile(
                scene.world,
                FORD_X.0 as f32,
                FORD_X.1 as f32,
                RIVER_Z.0 as f32,
                RIVER_Z.1 as f32,
                "#B8A77A",
                -0.01,
            );
            let harbour = spawn_harbour(scene.world, true);
            let hud = scene.world.spawn_bundle((Text::pinned(
                "",
                font,
                22.0,
                TextAnchor::TopLeft,
                Vec2::new(16.0, 16.0),
            ),));
            scene.world.insert_resource(Game { harbour, hud });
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
            let p = Vec3::new(p.x, 0.0, p.z);
            let wet = world
                .get_resource::<NavGrid>()
                .is_some_and(|g| g.surface_at_world(p).is_water());
            let ordered: Vec<Entity> = world
                .query::<(Entity, &Unit)>()
                .iter()
                .filter(|(_, u)| (u.kind == Kind::Boat) == wet && u.kind != Kind::Galleon)
                .map(|(e, _)| e)
                .collect();
            for e in ordered {
                if let Some(mut a) = world.query_mut::<&mut NavAgent>().get_mut(e) {
                    a.set_target(p);
                }
            }
        }
    }
    if input.is_key_just_pressed(KeyCode::KeyR as u32) {
        let gone: Vec<Entity> = world
            .query::<(Entity, &Unit)>()
            .iter()
            .map(|(e, _)| e)
            .collect();
        for id in gone {
            if let Some(e) = world.live(id) {
                world.despawn(e);
            }
        }
        game.harbour = spawn_harbour(world, true);
    }
    step(world, &mut game.harbour, dt.min(0.05));
    sync_transforms(world);
    let (boats, galleons, soldiers) = arrived(world, &game.harbour);
    let text = format!(
        "yerinde: {boats}/{BOATS} kayık  {galleons}/4 kalyon  {soldiers}/{SOLDIERS} asker\nyanlış zemine adım {}   kalyonların en yakın arası {:.1} m\nsağ tık: suya kayıklar, karaya askerler   R: baştan",
        game.harbour.aground, game.harbour.closest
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
