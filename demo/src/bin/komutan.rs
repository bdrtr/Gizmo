//! # Komutan — küçük bir gerçek zamanlı strateji çatışması
//!
//! Mavi bölüğün on iki askeri sende: fareyle kutu çizip seç, sağ tıkla yürüt; menzile giren
//! kırmızılara kendileri ateş ediyorlar. Haritanın öbür ucundaki kırmızı karargâhı koruyan on dört
//! askeri yok et. Motorun on beşinci oyunu ve ilk **birlik yöneten**i: ekrandaki bir dikdörtgenle
//! dünyadaki birimleri seçmek, birçok birimi aynı anda bir noktaya yürütmek, her birimin üstünde
//! bir can çubuğu.
//!
//! | girdi | iş |
//! |---|---|
//! | **sol tık / sürükle** | birim seç / kutuyla seç |
//! | **sağ tık** | seçilenleri oraya yürüt |
//! | **WASD · sol çubuk** | kamerayı kaydır |
//! | **tekerlek** | yakınlaş / uzaklaş |
//! | **R** | yeniden başla |
//!
//! ## Motorda bulunan eksikler (bu oyunu yazarken)
//!
//! - **Dünyadaki bir noktanın ekranda nerede olduğu sorulamıyordu.** İmleçten dünyaya ışın vardı
//!   (`cursor_ray`, `cursor_on_plane`), tersi yoktu; kutu seçimi birimleri ekrana izdüşürmek, can
//!   çubuğu birimin üstündeki pikseli bilmek zorunda. **Kapatıldı:**
//!   `gizmo::pointer::world_to_screen(world, nokta)` — kameranın arkasındaysa `None`, bölünmüş
//!   ekranda kameranın kendi dikdörtgeninde.
//! - **…ve imleç ışını bayat bir kamera konumundan çıkıyordu.** `cursor_ray` kameranın
//!   `GlobalTransform`'unu okuyordu; oyun kodunda o bir kare geride, bu karede doğan bir kamera
//!   için başlangıç noktası. `world_to_screen`'in örneği hiçbir şey izdüşüremeyince bulundu.
//!   **Düzeltildi:** kameranın bu karedeki yeri (`world_position`).
//! - **Ajanların birbirini itme mesafesi sabitti.** Ayrışma yarıçapı 1,5 m ve ağırlığı 1,5 koda
//!   gömülüydü; 1,2 m aralıklı bir düzene varan birimler birbirini 1,5 m'ye itip dağıtırdı.
//!   **Kapatıldı:** `NavAgent::with_separation(yarıçap, ağırlık)` (alanlar `separation_radius`,
//!   `separation_weight`; eski sahne dosyaları varsayılanla yükleniyor; inspector'da da var).
//!
//! Gerisi ilk denemede çalıştı: `NavGrid` + `NavAgent` ile yirmi altı birimin yol bulması.
//!
//! - **Seçim kodu her strateji oyununda yeniden yazılacaktı.** Kutu, tıklama, can çubukları,
//!   seçim halkaları ve sağ tıkla emir bu dosyada ~200 satırdı. **Kapatıldı (2026-11-29):**
//!   `gizmo-rts` (kurallar, penceresiz test edilir) ve `gizmo::rts` (`rts_frame` girdiden emirleri
//!   döner, `rts_overlays` halka/çubuk/kutu çizer). Bu oyun artık onunla oynanıyor: Shift ile ekle,
//!   çift tıkla aynı türü seç, Ctrl+1–9 ile grup.
//!
//! ## Ortam değişkenleri
//!   * `KOMUTAN_OTO=1` — kendi kendine oynar (ekran görüntüsü için; `komutan --test` pencere açmadan
//!     böyle bir çatışmayı ve emirsiz bir dakikayı oynar)
//!   * `GIZMO_FONT=<yol>` — HUD fontu

use gizmo::ai::{NavAgent, NavGrid};
use gizmo::audio::synth::{Blip, Wave};
use gizmo::audio::AudioManager;
use gizmo::core::input::Input;
use gizmo::math::Rng;
use gizmo::physics::{Collider, RigidBody, Velocity};
use gizmo::prelude::*;
use gizmo::renderer::components::{Text, TextAlign, TextAnchor};
use gizmo::renderer::text::FontId;
use gizmo::rts::{
    rts_frame, rts_overlays, rts_setup, HealthBar, OrderKind, OrderTarget, SelectMode, Selectable,
    Selection,
};
use gizmo::simple::{
    sync_transforms, FixedPhysics, HeadlessFrames, SimpleAppExt, SimpleSceneState,
};
use gizmo::ui::UiPlugin;

const HALF_W: f32 = 22.0;
const HALF_D: f32 = 16.0;
const RANGE: f32 = 4.5;
const RELOAD: f32 = 0.8;
const DAMAGE: f32 = 1.0;
const HP: f32 = 6.0;
const ENEMY_BASE: Vec3 = Vec3::new(15.0, 0.0, -9.0);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Side {
    Blue,
    Red,
}

#[derive(Clone, Copy)]
struct Unit {
    side: Side,
    hp: f32,
    reload: f32,
}
gizmo::core::impl_component!(Unit);

#[derive(Clone, Copy)]
struct Tracer {
    life: f32,
}
gizmo::core::impl_component!(Tracer);

struct Game {
    physics: FixedPhysics,
    hud: Entity,
    banner: Entity,
    rng: Rng,
    auto: bool,
    auto_clock: f32,
    over: Option<Side>,
}

/// Sahneyi ve oyun durumunu kurar (pencere de GPU da gerekmez; `--test` aynısını kullanır).
/// `sound` kapalıyken ses aygıtı açılmaz.
fn setup(world: &mut World, font: FontId, sound: bool) -> Game {
    world.spawn_bundle((
        Transform::new(Vec3::new(0.0, -0.1, 0.0)).with_scale(Vec3::new(HALF_W, 0.1, HALF_D)),
        GlobalTransform::default(),
        MeshSource("standard_cube".into()),
        MaterialDesc::new().with_pbr(Vec4::new(0.36, 0.42, 0.27, 1.0), 0.95, 0.0),
        MeshRenderer::new(),
    ));
    world.spawn_bundle((
        Transform::new(Vec3::ZERO)
            .with_rotation(Quat::from_rotation_y(0.6) * Quat::from_rotation_x(-0.95)),
        GlobalTransform::default(),
        DirectionalLight::new(Vec3::new(1.0, 0.95, 0.88), 3.0, LightRole::Sun),
    ));
    world.spawn_bundle(CameraBundle {
        position: Vec3::new(-8.0, 18.0, 12.0),
        yaw: -std::f32::consts::FRAC_PI_2,
        pitch: -1.0,
        primary: true,
        ..Default::default()
    });
    let hud = world.spawn_bundle((Text::pinned(
        "",
        font,
        22.0,
        TextAnchor::TopLeft,
        Vec2::new(16.0, 16.0),
    ),));
    let banner =
        world.spawn_bundle((
            Text::pinned_at("", font, 40.0, Vec2::new(0.5, 0.35), Vec2::ZERO)
                .with_anchor(TextAnchor::Center)
                .with_align(TextAlign::Center),
        ));
    // Seçim, kontrol grupları, emirler ve halkalar/can çubukları/seçim kutusu: gizmo::rts.
    rts_setup(world);
    if let Some(mut audio) = sound.then(AudioManager::new).and_then(Result::ok) {
        audio.load_sound_bytes(
            "ates",
            Blip::new(Wave::Noise, 900.0, 0.05).with_volume(0.08).wav(),
        );
        audio.load_sound_bytes(
            "emir",
            Blip::new(Wave::Square, 660.0, 0.06)
                .with_slide(880.0)
                .with_volume(0.12)
                .wav(),
        );
        audio.load_sound_bytes(
            "dus",
            Blip::new(Wave::Sine, 300.0, 0.25)
                .with_slide(90.0)
                .with_volume(0.2)
                .wav(),
        );
        world.insert_resource(audio);
    }
    let mut game = Game {
        physics: FixedPhysics::new(60),
        hud,
        banner,
        rng: Rng::new(0xC0FFEE),
        auto: std::env::var_os("KOMUTAN_OTO").is_some(),
        auto_clock: 0.0,
        over: None,
    };
    restart(world, &mut game);
    game
}

/// `--test`: pencere açmadan iki çatışma. Otomatik komutan bütün bölüğü karargâha yürütür: birimler
/// yol bulup yürümeli, menzile giren düşmanı vurmalı, çatışma bir sonuca varmalı ve kırmızı kayıp
/// vermeli. (On iki maviyle on dört eşit kırmızıya topyekûn saldırı kaybediyor — oyun taktik
/// istiyor; burada sınanan çatışmanın işlediği.) Hiç emir vermeyen komutanın bölüğü bir dakika
/// boyunca kimseyle çatışmamalı.
fn battle(auto: bool, limit: f32) -> (Option<Side>, usize, usize, f32) {
    let mut world = World::new();
    let mut game = setup(&mut world, HeadlessFrames::font(), false);
    game.auto = auto;
    world.insert_resource(game);
    let mut run = HeadlessFrames::new(world).add_plugin(UiPlugin);
    while run.elapsed < limit
        && run
            .world
            .get_resource::<Game>()
            .is_some_and(|g| g.over.is_none())
    {
        run.frame(1.0 / 60.0, update);
    }
    let alive = |side: Side| {
        run.world
            .query::<&Unit>()
            .iter()
            .filter(|u| u.side == side && u.hp > 0.0)
            .count()
    };
    (
        run.world.get_resource::<Game>().and_then(|g| g.over),
        alive(Side::Blue),
        alive(Side::Red),
        run.elapsed,
    )
}

/// Gerçek girdiyle, `gizmo::rts`'in baştan sona yolu: fare mavi bölüğün üstünde bir kutu çizer —
/// on ikisi de seçilmeli —, sonra boş zemine sağ tıklar; sekiz saniyede bölük oraya yaklaşmış
/// olmalı. Döner: seçilen sayısı ve hedefe ortalama uzaklığın ne kadar azaldığı (m).
fn mouse_check() -> (usize, f32) {
    use gizmo::core::input::mouse;
    let mut world = World::new();
    world.insert_resource(WindowInfo {
        width: 1280.0,
        height: 720.0,
    });
    let game = setup(&mut world, HeadlessFrames::font(), false);
    world.insert_resource(game);
    let mut run = HeadlessFrames::new(world).add_plugin(UiPlugin);
    run.frame(1.0 / 60.0, update);

    let blues: Vec<Vec3> = blue_units(&run.world)
        .into_iter()
        .map(|(_, at)| at)
        .collect();
    let screen: Vec<Vec2> = blues
        .iter()
        .filter_map(|&at| gizmo::pointer::world_to_screen(&run.world, at))
        .collect();
    let lo = screen
        .iter()
        .fold(Vec2::splat(f32::INFINITY), |a, &p| a.min(p))
        - Vec2::splat(20.0);
    let hi = screen
        .iter()
        .fold(Vec2::splat(f32::NEG_INFINITY), |a, &p| a.max(p))
        + Vec2::splat(20.0);
    run.input.set_mouse_position(lo.x, lo.y);
    run.input.on_mouse_button_pressed(mouse::LEFT);
    run.frame(1.0 / 60.0, update);
    run.input.set_mouse_position(hi.x, hi.y);
    run.frame(1.0 / 60.0, update);
    run.input.on_mouse_button_released(mouse::LEFT);
    run.frame(1.0 / 60.0, update);
    let selected = run.world.get_resource::<Selection>().map_or(0, |s| s.len());

    // Boş zeminde, iki üssün arasında bir nokta.
    let target = Vec3::new(0.0, 0.0, 2.0);
    let mean = |world: &World| {
        let at: Vec<Vec3> = blue_units(world).into_iter().map(|(_, p)| p).collect();
        at.iter()
            .map(|p| Vec3::new(p.x, 0.0, p.z).distance(target))
            .sum::<f32>()
            / at.len().max(1) as f32
    };
    let before = mean(&run.world);
    let Some(aim) = gizmo::pointer::world_to_screen(&run.world, target) else {
        return (selected, 0.0);
    };
    run.input.set_mouse_position(aim.x, aim.y);
    run.input.on_mouse_button_pressed(mouse::RIGHT);
    run.frame(1.0 / 60.0, update);
    run.input.on_mouse_button_released(mouse::RIGHT);
    for _ in 0..(8 * 60) {
        run.frame(1.0 / 60.0, update);
    }
    (selected, before - mean(&run.world))
}

fn self_test() -> bool {
    let (won, blue, red, time) = battle(true, 240.0);
    let (idle, _, idle_red, _) = battle(false, 60.0);
    let (selected, closer) = mouse_check();
    let ok = won.is_some()
        && red < 14
        && idle.is_none()
        && idle_red == 14
        && selected == 12
        && closer > 5.0;
    println!(
        "komutan --test: otomatik {:?} ({time:.0} s, mavi {blue} sağ, kırmızı {red}); emirsiz bir dakikada {:?}, kırmızı {idle_red} sağ; \
         fareyle kutu {selected} seçti, sağ tıkla bölük {closer:.1} m yaklaştı → {}",
        won,
        idle,
        if ok { "tamam" } else { "BAŞARISIZ" }
    );
    ok
}

fn main() {
    if std::env::args().any(|a| a == "--test") {
        gizmo::simple::run_self_test(self_test);
    }
    App::<SimpleSceneState>::new("Gizmo Engine - Komutan", 1280, 720)
        .add_plugin(UiPlugin)
        .with_simple_scene(|scene, _state| {
            let font = load_font(scene.renderer);
            let game = setup(scene.world, font, true);
            scene.world.insert_resource(game);
        })
        .replace_update(update)
        .run()
        .expect("uygulama çalıştırılamadı");
}

fn restart(world: &mut World, game: &mut Game) {
    let units: Vec<Entity> = world
        .query::<(Entity, &Unit)>()
        .iter()
        .map(|(entity, _)| entity)
        .collect();
    for id in units {
        despawn_unit(world, id);
    }
    world.despawn_all_with::<Tracer>();
    world.despawn_all_with::<Rock>();
    if let Some(mut selection) = world.get_resource_mut::<Selection>() {
        selection.clear();
    }
    game.over = None;
    game.auto_clock = 0.0;
    game.physics.reset();

    // Kayalar: ızgarada engel, sahnede gri kutular. İki üs çevresi boş.
    let mut grid = NavGrid::centred_on(
        1.0,
        (HALF_W * 2.0) as i32,
        (HALF_D * 2.0) as i32,
        Vec3::ZERO,
    );
    grid.needs_rebuild = false;
    for _ in 0..40 {
        let at = Vec3::new(
            game.rng.range(-HALF_W + 2.0..HALF_W - 2.0).floor() + 0.5,
            0.0,
            game.rng.range(-HALF_D + 2.0..HALF_D - 2.0).floor() + 0.5,
        );
        if at.distance(Vec3::new(-15.0, 0.0, 9.0)) < 6.0 || at.distance(ENEMY_BASE) < 6.0 {
            continue;
        }
        grid.add_obstacle_world(at);
        world.spawn_bundle((
            Transform::new(at + Vec3::Y * 0.5).with_scale(Vec3::new(0.5, 0.5, 0.5)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            MaterialDesc::new().with_pbr(Vec4::new(0.45, 0.44, 0.42, 1.0), 0.9, 0.0),
            MeshRenderer::new(),
            Rock,
        ));
    }
    world.insert_resource(grid);

    for i in 0..12 {
        let at = Vec3::new(
            -17.0 + (i % 4) as f32 * 1.4,
            0.0,
            7.0 + (i / 4) as f32 * 1.4,
        );
        spawn_unit(world, Side::Blue, at);
    }
    for i in 0..14 {
        let at =
            ENEMY_BASE + Vec3::new((i % 5) as f32 * 1.4 - 2.8, 0.0, (i / 5) as f32 * 1.4 - 1.4);
        spawn_unit(world, Side::Red, at);
    }
}

#[derive(Clone, Copy)]
struct Rock;
gizmo::core::impl_component!(Rock);

fn spawn_unit(world: &mut World, side: Side, at: Vec3) {
    let colour = match side {
        Side::Blue => Vec4::new(0.2, 0.4, 0.9, 1.0),
        Side::Red => Vec4::new(0.85, 0.2, 0.18, 1.0),
    };
    // Mavileri kutu da seçer; kırmızılar yalnız tıklanınca seçilir (bilgi için), emir almaz.
    let selectable = match side {
        Side::Blue => Selectable::unit(0, 0.55, 0.35),
        Side::Red => Selectable::click_only(1, 0.55, 0.35),
    };
    world.spawn_bundle((
        Transform::new(at + Vec3::Y * 0.35).with_scale(Vec3::new(0.3, 0.35, 0.3)),
        GlobalTransform::default(),
        MeshSource("standard_cube".into()),
        MaterialDesc::new().with_pbr(colour, 0.5, 0.0),
        MeshRenderer::new(),
        RigidBody::new_kinematic(),
        Velocity::default(),
        Collider::sphere(0.3),
        // Düzen 1,2 m aralıklı: ayrışma ondan kısa, yoksa yerine varan bölük kendini dağıtır.
        NavAgent::new(3.0, 12.0, 0.6).with_separation(1.0, 1.5),
        Unit {
            side,
            hp: HP,
            reload: 0.0,
        },
        selectable,
        HealthBar { fraction: 1.0 },
    ));
}

fn despawn_unit(world: &mut World, id: Entity) {
    if let Some(e) = world.live(id) {
        world.despawn(e);
    }
}

fn update(world: &mut World, _state: &mut SimpleSceneState, dt: f32, input: &Input) {
    let Some(mut game) = world.remove_resource::<Game>() else {
        return;
    };
    let dt = dt.min(0.05);
    if input.is_key_just_pressed(KeyCode::KeyR as u32) {
        restart(world, &mut game);
    }
    camera_controls(world, input, dt);
    // Seçim ve emirler: sol tık / kutu / çift tık seçer, sağ tık emir verir, Ctrl+1–9 grup.
    let frame = rts_frame(world, dt);
    if game.auto {
        autoplay(world, &mut game, dt);
    } else if game.over.is_none() {
        for request in frame.orders {
            if let (OrderKind::Smart, Some(target)) = (request.kind, request.target) {
                let to = match target {
                    OrderTarget::Ground(at) => Some(at),
                    // Bir birlime sağ tık: oraya yürü (menzile girince kendiliğinden ateş eder).
                    OrderTarget::Entity(e) => {
                        world.query::<&Transform>().get(e).map(|t| t.position)
                    }
                    _ => None,
                };
                if let Some(to) = to {
                    order(world, &request.units, to);
                }
            }
        }
    }
    combat(world, dt);
    game.physics.advance(world, dt);
    gizmo::ai::system::ai_frame(world, dt);
    sync_transforms(world);
    rts_overlays(world);

    let (blue, red) = count(world);
    if game.over.is_none() {
        if red == 0 {
            game.over = Some(Side::Blue);
        } else if blue == 0 {
            game.over = Some(Side::Red);
        }
    }
    let selected = world.get_resource::<Selection>().map_or(0, |s| s.len());
    let hud = format!(
        "Mavi {blue}   Kırmızı {red}   Seçili {selected}\nSol: seç / kutu / çift tık   Sağ: yürüt   Ctrl+1–9: grup   WASD: kamera   R: baştan"
    );
    set_text(world, game.hud, &hud);
    let banner = match game.over {
        Some(Side::Blue) => "Zafer!\nR ile yeniden",
        Some(Side::Red) => "Bölük düştü.\nR ile yeniden",
        None => "",
    };
    set_text(world, game.banner, banner);
    world.insert_resource(game);
}

fn count(world: &World) -> (usize, usize) {
    let units = world.query::<&Unit>();
    let blue = units.iter().filter(|u| u.side == Side::Blue).count();
    (blue, units.iter().count() - blue)
}

fn blue_units(world: &World) -> Vec<(Entity, Vec3)> {
    let transforms = world.query::<&Transform>();
    world
        .query::<(Entity, &Unit)>()
        .iter()
        .filter(|(_, u)| u.side == Side::Blue)
        .filter_map(|(entity, _)| transforms.get(entity).map(|t| (entity, t.position)))
        .collect()
}

/// Mavi `units`'i `to` çevresinde bir kare düzene yürütür — hepsi aynı noktaya koşup itişmesin.
/// Seçimde kırmızı varsa (tıklanıp seçilmiş) emir ona gitmez.
fn order(world: &mut World, units: &[Entity], to: Vec3) {
    let units: Vec<Entity> = units
        .iter()
        .copied()
        .filter(|&id| {
            world
                .query::<&Unit>()
                .get(id)
                .is_some_and(|u| u.side == Side::Blue)
        })
        .collect();
    let n = units.len();
    if n == 0 {
        return;
    }
    let side = (n as f32).sqrt().ceil() as usize;
    for (i, &id) in units.iter().enumerate() {
        let offset = Vec3::new(
            (i % side) as f32 - (side - 1) as f32 / 2.0,
            0.0,
            (i / side) as f32 - (side - 1) as f32 / 2.0,
        ) * 1.2;
        if let Some(mut agent) = world.query_mut::<&mut NavAgent>().get_mut(id) {
            agent.set_target(to + offset);
        }
    }
    play(world, "emir");
}

/// Menzildeki en yakın düşmana ateş; kırmızılar da birimleri menzile girince karşılık veriyor.
fn combat(world: &mut World, dt: f32) {
    let all: Vec<(Entity, Side, Vec3)> = {
        let transforms = world.query::<&Transform>();
        world
            .query::<(Entity, &Unit)>()
            .iter()
            .filter_map(|(entity, u)| transforms.get(entity).map(|t| (entity, u.side, t.position)))
            .collect()
    };
    let mut hits: Vec<(Entity, Vec3, Vec3)> = Vec::new();
    {
        let mut units = world.query_mut::<&mut Unit>();
        for &(id, side, at) in &all {
            let Some(mut unit) = units.get_mut(id) else {
                continue;
            };
            unit.reload = (unit.reload - dt).max(0.0);
            if unit.reload > 0.0 {
                continue;
            }
            let target = all
                .iter()
                .filter(|(_, s, _)| *s != side)
                .map(|&(t, _, p)| (t, p, p.distance(at)))
                .filter(|&(_, _, d)| d <= RANGE)
                .min_by(|a, b| a.2.total_cmp(&b.2));
            if let Some((t, p, _)) = target {
                unit.reload = RELOAD;
                hits.push((t, at, p));
            }
        }
    }
    let mut dead = Vec::new();
    for &(target, from, to) in &hits {
        let hp = world.query_mut::<&mut Unit>().get_mut(target).map(|mut u| {
            u.hp -= DAMAGE;
            u.hp
        });
        if let Some(hp) = hp {
            if let Some(mut bar) = world.query_mut::<&mut HealthBar>().get_mut(target) {
                bar.fraction = (hp / HP).clamp(0.0, 1.0);
            }
            if hp <= 0.0 && !dead.contains(&target) {
                dead.push(target);
            }
        }
        let mid = (from + to) * 0.5 + Vec3::Y * 0.4;
        let len = from.distance(to);
        let yaw = (to.x - from.x).atan2(to.z - from.z);
        world.spawn_bundle((
            Transform::new(mid)
                .with_rotation(Quat::from_rotation_y(yaw))
                .with_scale(Vec3::new(0.03, 0.03, len * 0.5)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            MaterialDesc::new().with_unlit(Vec4::new(1.0, 0.9, 0.5, 1.0)),
            MeshRenderer::new(),
            Tracer { life: 0.08 },
        ));
    }
    if !hits.is_empty() {
        play(world, "ates");
    }
    // Ölen birim seçimden ve gruplardan bir sonraki rts_frame'de kendiliğinden düşer.
    for id in dead {
        despawn_unit(world, id);
        play(world, "dus");
    }
    let mut gone = Vec::new();
    for (entity, mut t) in world.query_mut::<(Entity, &mut Tracer)>().iter_mut() {
        t.life -= dt;
        if t.life <= 0.0 {
            gone.push(entity);
        }
    }
    for entity in gone {
        world.despawn(entity);
    }
}

fn camera_controls(world: &mut World, input: &Input, dt: f32) {
    let (mx, my) = input.move_axis();
    let wheel = input.mouse_scroll();
    let Some(id) = world
        .query::<(Entity, &Camera)>()
        .iter()
        .next()
        .map(|(entity, _)| entity)
    else {
        return;
    };
    if let Some(mut t) = world.query_mut::<&mut Transform>().get_mut(id) {
        t.position += Vec3::new(mx, 0.0, -my) * 14.0 * dt;
        t.position.y = (t.position.y - wheel * 1.5).clamp(8.0, 30.0);
        t.position.x = t.position.x.clamp(-HALF_W, HALF_W);
        t.position.z = t.position.z.clamp(-HALF_D + 6.0, HALF_D + 12.0);
    }
}

/// Kendi kendine: bütün maviyi seçer, sonra en yakın kırmızıya yürütür — emirler oyuncununkiyle
/// aynı yoldan (`Selection` ve `order`) geçer.
fn autoplay(world: &mut World, game: &mut Game, dt: f32) {
    game.auto_clock += dt;
    if game.over.is_some() {
        if game.auto_clock > 4.0 {
            restart(world, game);
        }
        return;
    }
    let empty = world
        .get_resource::<Selection>()
        .is_none_or(|s| s.is_empty());
    if empty || game.auto_clock > 3.0 {
        let blues: Vec<Entity> = blue_units(world).into_iter().map(|(id, _)| id).collect();
        if let Some(mut selection) = world.get_resource_mut::<Selection>() {
            selection.apply(&blues, SelectMode::Replace);
        }
        let reds: Vec<Vec3> = {
            let transforms = world.query::<&Transform>();
            world
                .query::<(Entity, &Unit)>()
                .iter()
                .filter(|(_, u)| u.side == Side::Red)
                .filter_map(|(entity, _)| transforms.get(entity).map(|t| t.position))
                .collect()
        };
        let target = reds.first().copied().unwrap_or(ENEMY_BASE);
        order(world, &blues, target);
        game.auto_clock = 0.0;
    }
}

fn play(world: &mut World, name: &str) {
    if let Some(mut audio) = world.get_resource_mut::<AudioManager>() {
        let _ = audio.play(name);
    }
}

fn set_text(world: &mut World, id: Entity, s: &str) {
    if let Some(mut t) = world.query_mut::<&mut Text>().get_mut(id) {
        if t.content != s {
            t.content = s.to_string();
        }
    }
}

fn load_font(renderer: &mut gizmo::renderer::Renderer) -> FontId {
    // A font the machine has (`GIZMO_FONT`, or the platform's usual faces); without one, the
    // synthetic test face, so the game still runs.
    renderer.load_system_font().unwrap_or_else(|_| {
        renderer
            .load_font(gizmo::renderer::text::synthetic::synthetic_face())
            .expect("sentetik yüz her zaman ayrıştırılır")
    })
}
