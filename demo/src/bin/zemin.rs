//! # Zemin — tepelere yapı kondurmak, toprağı boyamak
//!
//! 160 m × 160 m'lik, kodla üretilmiş tepeler. Yedi yapı yamaçlara konuyor: her birinin tabanı
//! düzleniyor (`HeightField::flatten`), çevresinde altı metrelik bir bantla eski zemine yumuşakça
//! iniyor. Üçü yan yana bir sıra: birinin bandı komşusunun tabanını eğmiyor. Zemin boyalı
//! (`GroundPaint`): dik yamaçlar kaya, çukurlar kum, yapıların avlusu ve aralarındaki yollar toprak,
//! kalanı çim; tepelerin karı yüzeyde, yükseklikten (`HeightCover`). Hepsi motorun katmanlı zemini
//! (`gizmo::terrain`): yükseklik alanı ve boya bellekte, GPU'suz; ağı ve çarpıştırıcısı ondan.
//!
//! | girdi | iş |
//! |---|---|
//! | **B** | sıradaki yeri düzle, bir yapı daha koy (ağ ve çarpıştırıcı yeniden kuruluyor) |
//! | **R** | baştan |
//!
//! `zemin --test` pencere açmaz. Bütün yapıları kondurur ve ölçer: her tabanın her noktası seviyesinde
//! mi (milimetresine), çizilen üçgenlerle fiziğin ışınla bulduğu zemin aynı mı, bandın dışında kalan
//! her örnek bit bit aynı mı, boyanın ağırlıkları her örnekte bire mi tamamlanıyor, kameradan eğik
//! bakan bir ışın (imlecin zemini) çizilen yere mi düşüyor; ve 160 m'lik bir
//! alanı 2 m ve 1 m aralıkla yeniden kurmanın (ağ, çarpıştırıcı, düzleme) ne sürdüğünü yazar.
//!
//! Dokular ambientCG'den (CC0), `dunya`nınkiler: `games/assets/ambientcg/`.
//!
//! ## Motorda bulunan eksikler (bu oyunu yazarken)
//!
//! - **Zemin oyunun elinde değildi.** `Terrain` bir yükseklik haritası dosyasının tarifiydi; bellekte
//!   tutulan, düzenlenen bir yükseklik alanı, bir yapının tabanını düzlemek, zemini boyamak yoktu, ve
//!   `dunya`nın dokulu arazisi oyunun kendi gölgelendiricisiydi. **Düzeltildi:** `gizmo-terrain`
//!   (`HeightField`, `Flatten`, `GroundPaint`), `gizmo_renderer::ground` (`GroundSurface`,
//!   `Renderer::add_ground_surface`, `ground_vertices`); `dunya` artık bunu kullanıyor.
//! - **Bir yüzey köşe renginin alfasını göremiyordu** (`SurfaceInput` yalnız RGB taşıyordu), boyanın
//!   beşinci katmanı oradan gidiyor. **Düzeltildi:** `SurfaceInput::vertex_alpha`.

use std::time::Instant;

use gizmo::core::input::Input;
use gizmo::physics::world::PhysicsWorld;
use gizmo::physics::{BodyHandle, RigidBody, Velocity};
use gizmo::prelude::*;
use gizmo::renderer::asset::AssetManager;
use gizmo::renderer::components::{MeshData, Text, TextAnchor};
use gizmo::renderer::custom_material::SurfaceId;
use gizmo::simple::{set_text, SimpleAppExt, SimpleSceneState};
use gizmo::terrain::{
    ground_material, ground_mesh, ground_mesh_changing, ground_vertices, Brush, Flatten, Flattened,
    GroundLayer, GroundNormals, GroundPaint, GroundSurface, HeightCover, HeightField, TerrainGrid,
    Variation,
};

/// Alanın boyu ve örnek aralığı, metre.
const SIZE: f32 = 160.0;
const SPACING: f32 = 1.0;
/// Bir yapının çevresindeki bant: zemin bu kadar mesafede eski yüksekliğine dönüyor.
const FALLOFF: f32 = 6.0;
/// Yapılar: tabanın ortası ve boyu (x, z). Son üçü yan yana bir sıra.
const BUILDINGS: [((f32, f32), (f32, f32)); 7] = [
    ((-40.0, -30.0), (10.0, 8.0)),
    ((25.0, -45.0), (8.0, 8.0)),
    ((50.0, 20.0), (12.0, 6.0)),
    ((10.0, -5.0), (14.0, 10.0)),
    ((-20.0, 35.0), (8.0, 6.0)),
    ((-11.0, 35.0), (8.0, 6.0)),
    ((-2.0, 35.0), (8.0, 6.0)),
];
/// **B** ile konan yapılar.
const MORE: [((f32, f32), (f32, f32)); 5] = [
    ((55.0, -15.0), (8.0, 10.0)),
    ((-55.0, 10.0), (10.0, 10.0)),
    ((30.0, 50.0), (6.0, 12.0)),
    ((-30.0, -60.0), (12.0, 8.0)),
    ((0.0, 60.0), (16.0, 6.0)),
];
/// Katmanlar: çim, toprak, kaya, kum, kar — dokuların sırası.
const GRASS: u32 = 0;
const DIRT: u32 = 1;
const ROCK: u32 = 2;
const SAND: u32 = 3;
const TEXTURES: [(&str, &[u8]); 5] = [
    (
        "zemin/grass.jpg",
        include_bytes!("../../../games/assets/ambientcg/grass.jpg"),
    ),
    (
        "zemin/dirt.jpg",
        include_bytes!("../../../games/assets/ambientcg/dirt.jpg"),
    ),
    (
        "zemin/rock.jpg",
        include_bytes!("../../../games/assets/ambientcg/rock.jpg"),
    ),
    (
        "zemin/sand.jpg",
        include_bytes!("../../../games/assets/ambientcg/sand.jpg"),
    ),
    (
        "zemin/snow.jpg",
        include_bytes!("../../../games/assets/ambientcg/snow.jpg"),
    ),
];

/// Tepeler, kodla: birkaç dalga üst üste, 0 ile ~24 m arası.
fn hills(spacing: f32) -> HeightField {
    let grid = TerrainGrid::spanning(SIZE, SIZE, spacing).expect("a field of cells");
    HeightField::from_fn(grid, |p| {
        11.0 + 5.0 * (p.x * 0.045).sin()
            + 4.0 * (p.y * 0.06 + 1.0).cos()
            + 3.0 * ((p.x + p.y) * 0.025).sin()
            + 2.0 * (p.x * 0.13).sin() * (p.y * 0.11).cos()
    })
    .expect("finite heights")
}

/// Zeminin görünüşü: kaya üç düzlemli, çim topraktan geniş lekeli, kar tepelerde yükseklikten.
fn look() -> GroundSurface {
    GroundSurface::new([
        GroundLayer::new(0.95).with_variation(Variation::from_layer(DIRT)),
        GroundLayer::new(0.95),
        GroundLayer::new(0.8).triplanar(),
        GroundLayer::new(0.9),
        GroundLayer::new(0.55),
    ])
    .with_cover(HeightCover {
        layer: 4,
        full_at: 22.0,
        none_at: 20.0,
        replaces: vec![GRASS, DIRT],
    })
}

fn footprint(((x, z), (w, d)): ((f32, f32), (f32, f32))) -> Flatten {
    Flatten::footprint(Vec2::new(x, z), Vec2::new(w, d)).falloff(FALLOFF)
}

/// Boya: dik yamaç kaya, çukur kum, yapıların avlusu ve aralarındaki yol toprak; kalanı çim.
fn paint(field: &HeightField, sites: &[Flatten]) -> GroundPaint {
    let mut paint = GroundPaint::new(*field.grid(), 5).expect("five layers");
    paint.paint_with(ROCK, |p| (1.0 - field.normal_at(p.x, p.y).y - 0.06) / 0.08);
    paint.paint_with(SAND, |p| (3.5 - field.height_at(p.x, p.y)) / 1.0);
    let mut route: Vec<Vec2> = sites.iter().map(|s| s.centre).collect();
    route.sort_by(|a, b| a.y.atan2(a.x).total_cmp(&b.y.atan2(b.x)));
    route.push(route[0]);
    paint.brush(DIRT, &Brush::path(route, 2.2).hardness(0.4));
    for s in sites {
        paint.brush(
            DIRT,
            &Brush::circle(s.centre, s.size.max_element() * 0.5 + 2.5)
                .hardness(0.6)
                .strength(0.8),
        );
    }
    paint
}

/// Zemin: düzlenmiş alan, boyası, ve her yapının ne olduğu.
struct Ground {
    field: HeightField,
    sites: Vec<Flatten>,
    placed: Vec<Flattened>,
}

fn build(sites: &[Flatten]) -> Ground {
    let mut field = hills(SPACING);
    let placed = sites
        .iter()
        .map(|s| field.flatten(s).expect("every site is on the field"))
        .collect();
    Ground {
        field,
        sites: sites.to_vec(),
        placed,
    }
}

/// Bir tabanın her noktasında (21 × 21) zeminin seviyeden en çok ne kadar ayrıldığı, metre.
fn tilt(field: &HeightField, site: &Flatten, level: f32) -> f32 {
    let mut worst = 0.0f32;
    for i in 0..=20 {
        for j in 0..=20 {
            let p =
                site.centre - site.size * 0.5 + site.size * Vec2::new(i as f32, j as f32) / 20.0;
            worst = worst.max((field.height_at(p.x, p.y) - level).abs());
        }
    }
    worst
}

/// `--test`: yapıları kondur, ölç.
fn self_test() -> bool {
    let sites: Vec<Flatten> = BUILDINGS.iter().map(|&b| footprint(b)).collect();
    let before = hills(SPACING);
    let ground = build(&sites);
    let field = &ground.field;

    // Tabanlar, en son yapı konduktan sonra: sıradaki üçünün bantları birbirini eğmemiş olmalı.
    let worst_tilt = ground
        .sites
        .iter()
        .zip(&ground.placed)
        .map(|(s, p)| tilt(field, s, p.level))
        .fold(0.0f32, f32::max);
    let moved_pinned: usize = ground.placed.iter().map(|p| p.moved_pinned).sum();

    // Çizilen ile çarpışılan: fizik dünyasına konan çarpıştırıcıya, çizilen üçgenlerin içinden aşağı ışın.
    let mut world = World::new();
    world.insert_resource(PhysicsWorld::new());
    world.spawn_bundle((
        Transform::new(Vec3::ZERO),
        RigidBody::new_static(),
        Velocity::default(),
        field.collider(),
    ));
    gizmo::physics::physics_step_system(&world, 1.0 / 60.0);
    let mesh = ground_vertices(field, None, GroundNormals::Smooth);
    let (mut drawn_vs_hit, mut drawn_vs_height_at, mut rays) = (0.0f32, 0.0f32, 0);
    if let Some(physics) = world.get_resource::<PhysicsWorld>() {
        for tri in mesh.chunks(3).step_by(37) {
            let p = tri
                .iter()
                .map(|v| Vec3::from_array(v.position))
                .fold(Vec3::ZERO, |a, b| a + b)
                / 3.0;
            let ray = gizmo::physics::Ray::new(Vec3::new(p.x, 100.0, p.z), Vec3::NEG_Y);
            match physics.raycast_excluding(&ray, 200.0, BodyHandle::from_id(u32::MAX)) {
                Some(hit) => drawn_vs_hit = drawn_vs_hit.max((100.0 - hit.distance - p.y).abs()),
                None => drawn_vs_hit = f32::INFINITY,
            }
            drawn_vs_height_at = drawn_vs_height_at.max((field.height_at(p.x, p.z) - p.y).abs());
            rays += 1;
        }
    }

    // İmlecin zemini (`gizmo::pointer::ray_on_heights`, bir RTS'in sağ tıkı): kameradan bakar gibi
    // eğik ışınlar, çizilen üçgenlerin ortasına. Önünde tepe olmayan her ışın tam o noktaya düşmeli;
    // düşen her nokta zeminin üstünde olmalı.
    let (mut picked, mut aimed, mut off_surface) = (0, 0, 0.0f32);
    for tri in mesh.chunks(3).step_by(53) {
        let p = tri
            .iter()
            .map(|v| Vec3::from_array(v.position))
            .fold(Vec3::ZERO, |a, b| a + b)
            / 3.0;
        let eye = p + Vec3::new(0.0, 40.0, 30.0);
        let ray = gizmo::math::Ray::new(eye, (p - eye).normalize());
        aimed += 1;
        if let Some(hit) = gizmo::pointer::ray_on_heights(&ray, field) {
            off_surface = off_surface.max((hit.y - field.height_at(hit.x, hit.z)).abs());
            picked += usize::from(hit.distance(p) < 0.01);
        }
    }

    // Bandın dışı: hiçbir tabanın `FALLOFF` yakınında olmayan örnek bit bit aynı.
    let grid = field.grid();
    let (mut untouched, mut moved_outside, mut changed) = (0, 0, 0);
    for (c, r) in grid.all().samples() {
        let p = grid.sample_xz(c, r);
        let near = ground.placed.iter().any(|f| {
            let (lo, hi) = (
                grid.sample_xz(f.footprint.first_col, f.footprint.first_row),
                grid.sample_xz(f.footprint.last_col, f.footprint.last_row),
            );
            (p - p.clamp(lo, hi)).length() < FALLOFF
        });
        let same = field.height(c, r).to_bits() == before.height(c, r).to_bits();
        if !near {
            untouched += 1;
            moved_outside += usize::from(!same);
        }
        changed += usize::from(!same);
    }

    // Boya.
    let paint = paint(field, &sites);
    let worst_sum = grid
        .all()
        .samples()
        .map(|(c, r)| (paint.weights(c, r).iter().sum::<f32>() - 1.0).abs())
        .fold(0.0f32, f32::max);

    // Yeniden kurmak ne sürüyor: 160 m'lik alan, 2 m ve 1 m aralıkla; ağ (yumuşak normaller,
    // boyalı), çarpıştırıcı, bir yapının düzlenmesi.
    let cost = [2.0, 1.0].map(|spacing| rebuild_cost(spacing, &sites));

    let ok = worst_tilt < 1e-3
        && moved_pinned == 0
        && rays > 1000
        && drawn_vs_hit < 1e-3
        && drawn_vs_height_at < 1e-4
        && moved_outside == 0
        && untouched > grid.sample_count() / 2
        && changed > 0
        && worst_sum < 1e-5
        && aimed > 500
        && picked * 100 >= aimed * 95
        && off_surface < 1e-4;
    println!(
        "zemin --test: {} yapı, tabanlar seviyeden en çok {:.3} mm; çizilen ile çarpışılan en çok {:.3} mm ({rays} ışın), height_at {:.4} mm; \
         bandın dışında {untouched} örnek, oynayan {moved_outside} (değişen {changed}); boya toplamı 1 ± {:.1e}; \
         imlecin zemini {picked}/{aimed} eğik ışın yerinde, zeminden en çok {:.4} mm; \
         160 m'yi yeniden kurmak — 2 m: ağ {:.2} ms + çarpıştırıcı {:.2} ms + düzleme {:.3} ms, 1 m: ağ {:.2} ms + çarpıştırıcı {:.2} ms + düzleme {:.3} ms → {}",
        sites.len(),
        worst_tilt * 1000.0,
        drawn_vs_hit * 1000.0,
        drawn_vs_height_at * 1000.0,
        worst_sum,
        off_surface * 1000.0,
        cost[0].0,
        cost[0].1,
        cost[0].2,
        cost[1].0,
        cost[1].1,
        cost[1].2,
        if ok { "tamam" } else { "BAŞARISIZ" }
    );
    ok
}

/// `spacing` aralıklı 160 m'lik alanın ağını, çarpıştırıcısını yeniden kurmanın ve bir yapı yerini
/// düzlemenin ortalama süresi, milisaniye.
fn rebuild_cost(spacing: f32, sites: &[Flatten]) -> (f64, f64, f64) {
    const RUNS: u32 = 12;
    let mut field = hills(spacing);
    let paint = paint(&field, sites);
    let (mut mesh, mut collider, mut flatten) = (0.0, 0.0, 0.0);
    for k in 0..RUNS {
        let t = Instant::now();
        let _ = field.flatten(&sites[k as usize % sites.len()]);
        flatten += t.elapsed().as_secs_f64();
        let t = Instant::now();
        let vertices = std::hint::black_box(ground_mesh_changing(
            &field,
            Some(&paint),
            GroundNormals::Smooth,
        ));
        mesh += t.elapsed().as_secs_f64();
        let t = Instant::now();
        let c = std::hint::black_box(field.collider());
        collider += t.elapsed().as_secs_f64();
        drop((vertices, c));
    }
    let ms = |s: f64| s * 1000.0 / f64::from(RUNS);
    (ms(mesh), ms(collider), ms(flatten))
}

struct Game {
    ground: Ground,
    entity: Entity,
    surface: SurfaceId,
    houses: Vec<Entity>,
    next: usize,
    hud: Entity,
    last: String,
}

/// Zeminin ağını ve çarpıştırıcısını yeniden kurar, yapıları tabanlarına kondurur; ne sürdüğünü döner.
fn show(world: &mut World, game: &mut Game) -> String {
    let t = Instant::now();
    let paint = paint(&game.ground.field, &game.ground.sites);
    let painted = t.elapsed();
    let t = Instant::now();
    let mesh = ground_mesh_changing(&game.ground.field, Some(&paint), GroundNormals::Smooth);
    let built = t.elapsed();
    let t = Instant::now();
    let collider = game.ground.field.collider();
    let collided = t.elapsed();
    if let Some(e) = world.live(game.entity) {
        world.add_component(e, mesh);
        world.add_component(e, collider);
        world.add_component(
            e,
            ground_material(game.surface, TEXTURES.map(|(path, _)| path)),
        );
    }
    for e in game.houses.drain(..) {
        if let Some(e) = world.live(e) {
            world.despawn(e);
        }
    }
    for (site, placed) in game.ground.sites.iter().zip(&game.ground.placed) {
        let height = 3.0 + site.size.min_element() * 0.3;
        game.houses.push(
            world.spawn_bundle((
                Transform::new(Vec3::new(
                    site.centre.x,
                    placed.level + height * 0.5,
                    site.centre.y,
                ))
                .with_scale(Vec3::new(
                    site.size.x * 0.45,
                    height * 0.5,
                    site.size.y * 0.45,
                )),
                GlobalTransform::default(),
                MeshSource("standard_cube".into()),
                MaterialDesc::new().with_pbr(Color::srgb_hex("#B9A27E").to_vec4(), 0.8, 0.0),
                MeshRenderer::new(),
            )),
        );
    }
    format!(
        "{} yapı; boya {:.1} ms, ağ {:.1} ms, çarpıştırıcı {:.2} ms",
        game.ground.sites.len(),
        painted.as_secs_f64() * 1000.0,
        built.as_secs_f64() * 1000.0,
        collided.as_secs_f64() * 1000.0
    )
}

fn main() {
    if std::env::args().any(|a| a == "--test") {
        gizmo::simple::run_self_test(self_test);
    }
    let mut app = App::<SimpleSceneState>::new("Gizmo Engine - Zemin", 1280, 720);
    for (path, bytes) in TEXTURES {
        app = app.add_embedded_asset(path, std::borrow::Cow::Borrowed(bytes));
    }
    app.with_simple_scene(|scene, _state| {
        let font = scene.renderer.default_font();
        let surface = scene
            .renderer
            .add_ground_surface("zemin", &look())
            .unwrap_or_else(|e| panic!("{e}"));
        let sites: Vec<Flatten> = BUILDINGS.iter().map(|&b| footprint(b)).collect();
        let ground = build(&sites);
        // Bir kerelik ölçü: ağın GPU'ya yüklenmesi, 2 m ve 1 m aralıkla: altı kez yazılmış köşeler
        // kaynaştırılarak, duran arazi (`ground_mesh`) ve oyunda değişen (`ground_mesh_changing`).
        for spacing in [2.0, 1.0] {
            let field = hills(spacing);
            let smooth = GroundNormals::Smooth;
            for (how, data) in [
                (
                    "kaynaşan",
                    MeshData::new(ground_vertices(&field, None, smooth)),
                ),
                ("duran", ground_mesh(&field, None, smooth)),
                ("değişen", ground_mesh_changing(&field, None, smooth)),
            ] {
                let t = Instant::now();
                let uploaded = AssetManager::new().mesh_from_data(&scene.renderer.device, &data);
                println!(
                    "zemin: {spacing} m, {} köşe, {how} yükleme {:.1} ms ({} köşe tamponda)",
                    data.vertices().len(),
                    t.elapsed().as_secs_f64() * 1000.0,
                    uploaded.map_or(0, |m| m.vertex_count)
                );
            }
        }
        let entity = scene.world.spawn_bundle((
            Transform::new(Vec3::ZERO),
            GlobalTransform::default(),
            RigidBody::new_static(),
            Velocity::default(),
            MeshRenderer::new(),
        ));
        scene.world.spawn_bundle((
            Transform::new(Vec3::ZERO)
                .with_rotation(Quat::from_rotation_y(0.9) * Quat::from_rotation_x(-0.75)),
            GlobalTransform::default(),
            DirectionalLight::new(Vec3::new(1.0, 0.95, 0.85), 2.2, LightRole::Sun),
        ));
        scene.world.spawn_bundle(CameraBundle {
            position: Vec3::new(0.0, 72.0, 92.0),
            yaw: -std::f32::consts::FRAC_PI_2,
            pitch: -0.68,
            primary: true,
            far: 600.0,
            ..Default::default()
        });
        let hud = scene.world.spawn_bundle((Text::pinned(
            "",
            font,
            20.0,
            TextAnchor::TopLeft,
            Vec2::new(16.0, 16.0),
        ),));
        let mut game = Game {
            ground,
            entity,
            surface,
            houses: Vec::new(),
            next: 0,
            hud,
            last: String::new(),
        };
        game.last = show(scene.world, &mut game);
        scene.world.insert_resource(game);
    })
    .replace_update(update)
    .run()
    .expect("uygulama çalıştırılamadı");
}

fn update(world: &mut World, _state: &mut SimpleSceneState, _dt: f32, input: &Input) {
    let Some(mut game) = world.remove_resource::<Game>() else {
        return;
    };
    if input.is_key_just_pressed(KeyCode::KeyR as u32) {
        game.ground = build(&BUILDINGS.map(footprint));
        game.next = 0;
        game.last = show(world, &mut game);
    }
    if input.is_key_just_pressed(KeyCode::KeyB as u32) && game.next < MORE.len() {
        let site = footprint(MORE[game.next]);
        let t = Instant::now();
        if let Some(placed) = game.ground.field.flatten(&site) {
            let flattened = t.elapsed();
            game.ground.sites.push(site);
            game.ground.placed.push(placed);
            game.last = format!(
                "düzleme {:.2} ms; {}",
                flattened.as_secs_f64() * 1000.0,
                show(world, &mut game)
            );
        }
        game.next += 1;
    }
    set_text(
        world,
        game.hud,
        &format!(
            "{}\nB: bir yapı daha ({} kaldı)   R: baştan",
            game.last,
            MORE.len() - game.next
        ),
    );
    world.insert_resource(game);
}
