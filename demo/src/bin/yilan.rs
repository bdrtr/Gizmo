//! # Yılan — bütünüyle Rhai'de yazılmış bir oyun
//!
//! 16 × 16 bir tahta, bir yılan, bir yem; yedikçe uzar, kendine ya da kenara çarparsa biter.
//! Motorun yirmi beşinci oyunu ve baştan sona bir betik olan ilki: kuralları, tahtası, ışığı,
//! kamerası ve ekrandaki yazılar `demo/assets/scripts/yilan.rhai`'de (ikiliye `include_str!` ile
//! gömülü; önce Lua'daydı, ve tahtayla HUD'u Rust kuruyordu). Rust tarafı yalnız betiği yüklüyor ve
//! her kare facade'in oyun döngüsünü (`PlayLoop::step`, editörün ▶'u ve dışa aktarılan oyunun da
//! çalıştırdığı adım) çağırıyor.
//!
//! | girdi | iş |
//! |---|---|
//! | **oklar · WASD** | dön |
//! | **R · boşluk** | bitince yeniden |
//!
//! `yilan --test` pencere açmaz: betik kendi kendine oynar (`OTO = true`), sonra skor, durum,
//! tahtadaki parça sayısı ve betiğin kurduğu sahne — kamera, güneş, tahta, yazılar — denetlenir.
//!
//! ## Motorda bulunan eksikler (bu oyunu yazarken)
//!
//! - **`entity::create` (o zamanki adıyla `entity.spawn`) hiçbir şey döndürmüyordu.** Bir betik
//!   yarattığı şeyi sonra adıyla bile anamıyordu — yılanın parçalarını taşıyamaz, kuyruğunu
//!   silemezdi. **Düzeltildi:** `create` ve `create_prefab` yeni varlığın kimliğini hemen
//!   döndürüyor; aynı karede o kimliğe verilen komutlar ona ulaşıyor.
//! - **Betikten görünen bir şey yaratılamıyordu.** `create` yalnız bir `Transform` veriyordu, mesh
//!   ya da renk verecek bir çağrı yoktu. **Düzeltildi:** `entity::set_mesh`, `entity::set_color`.
//! - **Oyun betiğin değerini okuyamıyordu, ona değer veremiyordu** — skor HUD'a yazılamazdı.
//!   **Düzeltildi:** `ScriptEngine::get_global` / `set_global`.
//! - **Betik yalnız bir dosyadan yüklenebiliyordu.** **Düzeltildi:** `load_script_source`.
//! - **Betik sahnesini kuramıyordu (2026-12-10):** kamera, ışık ve ekrana yazı için bir çağrı
//!   yoktu, bir varlığı bir noktaya çevirmenin yolu da. **Düzeltildi:** `camera::add`,
//!   `light::sun`, `ui::text` / `ui::set_text`, `entity::look_at`.

use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::components::{active_camera, Text};
use gizmo::scripting::{ScriptEngine, ScriptValue};
use gizmo::simple::{SimpleAppExt, SimpleSceneState};
use gizmo::systems::{PlayLoop, PlayReport};

const SCRIPT: &str = include_str!("../../assets/scripts/yilan.rhai");
const NAME: &str = "yilan.rhai";

fn engine(auto: bool) -> ScriptEngine {
    let mut engine = ScriptEngine::new();
    engine
        .load_script_source(NAME, SCRIPT.to_string())
        .expect("yilan.rhai yüklenemedi");
    if auto {
        engine
            .set_global(NAME, "OTO", ScriptValue::Bool(true))
            .expect("betik yüklü");
    }
    engine
}

fn report(r: PlayReport<'_>) {
    match r {
        PlayReport::ScriptError { error } => eprintln!("yilan: betik hatası: {error}"),
        PlayReport::ScriptLog { level, message } if level != "info" => {
            eprintln!("yilan: {message}")
        }
        _ => {}
    }
}

fn global(world: &mut World, name: &str) -> Option<ScriptValue> {
    world
        .get_resource::<ScriptEngine>()
        .and_then(|e| e.get_global(NAME, name))
}

/// Tahtadaki yılan parçaları: adı `yilan` olan varlıklar, ve bunların çizilebilenleri — mesh'i,
/// rengi ve çizimin okuduğu `MeshRenderer`'ı olanlar.
fn segments(world: &World) -> (usize, usize) {
    let meshes = world.query::<&gizmo::core::component::MeshSource>();
    let colours = world.query::<&MaterialDesc>();
    let renderers = world.query::<&MeshRenderer>();
    let ids: Vec<Entity> = world
        .query::<(Entity, &gizmo::core::EntityName)>()
        .iter()
        .filter(|(_, n)| n.0 == "yilan")
        .map(|(entity, _)| entity)
        .collect();
    let drawn = ids
        .iter()
        .filter(|id| {
            meshes.get(**id).is_some()
                && colours.get(**id).is_some()
                && renderers.get(**id).is_some()
        })
        .count();
    (ids.len(), drawn)
}

/// `--test`: kendi kendine 60 saniye oynar.
fn self_test() -> bool {
    let mut world = World::new();
    world.insert_resource(engine(true));
    let mut play = PlayLoop::new();
    let input = Input::default();
    let mut most = 0.0f64;
    for _ in 0..60 * 60 {
        play.step(&mut world, 1.0 / 60.0, &input, &mut report);
        if let Some(ScriptValue::Num(s)) = global(&mut world, "skor") {
            most = most.max(s);
        }
        if let Some(ScriptValue::Text(t)) = global(&mut world, "durum") {
            if t == "bitti" {
                break;
            }
        }
    }
    let score = match global(&mut world, "skor") {
        Some(ScriptValue::Num(s)) => s,
        _ => -1.0,
    };
    let state = match global(&mut world, "durum") {
        Some(ScriptValue::Text(t)) => t,
        other => format!("{other:?}"),
    };
    let (count, drawn) = segments(&world);
    // Yılan üç parçayla başlar, her yemde bir uzar: tahtada tam o kadar parça olmalı.
    let expected = 3 + score as usize;
    let scene = scene_problems(&world, score as u32);
    let ok = score >= 10.0 && count == expected && drawn == count && scene.is_empty();
    println!(
        "yilan --test: skor {score} ({state}), tahtada {count} parça (beklenen {expected}), {drawn} tanesi çizilebilir; sahne: {} → {}",
        if scene.is_empty() {
            "kamera, güneş, tahta ve iki yazı betikten".to_string()
        } else {
            scene.join("; ")
        },
        if ok { "tamam" } else { "BAŞARISIZ" }
    );
    ok
}

/// The scene the script was to build, and what of it is not there: one entry per problem.
fn scene_problems(world: &World, score: u32) -> Vec<String> {
    let mut problems = Vec::new();
    let named = |name: &str| {
        world
            .query::<(Entity, &gizmo::core::EntityName)>()
            .iter()
            .find(|(_, n)| n.0 == name)
            .map(|(e, _)| e)
    };

    // The camera the frame is drawn from, at (0, 17, 7), looking at the board's middle.
    match (named("kamera"), active_camera(world)) {
        (Some(eye), Some(active)) if eye == active => {
            let t = world.query::<&Transform>().get(eye).copied();
            let front = t.map(|t| t.rotation * Vec3::NEG_Z);
            let want = (Vec3::ZERO - Vec3::new(0.0, 17.0, 7.0)).normalize();
            if !front.is_some_and(|f| (f - want).length() < 1e-4) {
                problems.push(format!("kamera ortaya bakmıyor ({front:?})"));
            }
        }
        (eye, active) => problems.push(format!("kamera {eye:?}, çizilen {active:?}")),
    }

    let lights = world.query::<&DirectionalLight>();
    if !named("gunes").is_some_and(|e| lights.get(e).is_some_and(|l| l.role == LightRole::Sun)) {
        problems.push("güneş yok".into());
    }

    let meshes = world.query::<&gizmo::core::component::MeshSource>();
    let renderers = world.query::<&MeshRenderer>();
    if !named("tahta").is_some_and(|e| meshes.get(e).is_some() && renderers.get(e).is_some()) {
        problems.push("tahta yok".into());
    }

    let texts = world.query::<&Text>();
    let words = |name: &str| named(name).and_then(|e| texts.get(e).map(|t| t.content.clone()));
    let hud = format!("skor {score}\noklar / WASD: dön");
    if words("hud").as_deref() != Some(hud.as_str()) {
        problems.push(format!("HUD {:?}", words("hud")));
    }
    if words("afis").as_deref() != Some("Bitti!\nR ya da boşluk: yeniden") {
        problems.push(format!("afiş {:?}", words("afis")));
    }
    problems
}

fn main() {
    if std::env::args().any(|a| a == "--test") {
        gizmo::simple::run_self_test(self_test);
    }
    App::<SimpleSceneState>::new("Gizmo Engine - Yılan", 1280, 720)
        .with_simple_scene(|scene, _state| {
            // The whole scene is the script's: it builds it on its first frame.
            scene
                .world
                .insert_resource(engine(std::env::var_os("YILAN_OTO").is_some()));
            scene.world.insert_resource(Game(PlayLoop::new()));
        })
        .replace_update(update)
        .run()
        .expect("uygulama çalıştırılamadı");
}

/// The play loop, kept between frames.
struct Game(PlayLoop);

fn update(world: &mut World, _state: &mut SimpleSceneState, dt: f32, input: &Input) {
    let Some(mut game) = world.remove_resource::<Game>() else {
        return;
    };
    game.0.step(world, dt.min(0.05), input, &mut report);
    world.insert_resource(game);
}
