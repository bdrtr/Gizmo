//! # Yılan — bütünüyle Rhai'de yazılmış bir oyun
//!
//! 16 × 16 bir tahta, bir yılan, bir yem; yedikçe uzar, kendine ya da kenara çarparsa biter.
//! Motorun yirmi beşinci oyunu ve baştan sona bir betik olan ilki: kuralları, tahtası, ışığı,
//! kamerası ve ekrandaki yazılar `games/assets/scripts/yilan.rhai`'de (ikiliye `include_str!` ile
//! gömülü; önce Lua'daydı, ve tahtayla HUD'u Rust kuruyordu). Rust tarafı yalnız betiği yüklüyor ve
//! her kare facade'in oyun döngüsünü (`PlayLoop::step`, editörün ▶'u ve dışa aktarılan oyunun da
//! çalıştırdığı adım) çağırıyor.
//!
//! Masaüstünde `demo/src/bin/yilan.rs`, tarayıcıda `demo-web` (`?oyun=yilan`) çalıştırıyor — ikisi
//! de [`app`]'i.
//!
//! | girdi | iş |
//! |---|---|
//! | **oklar · WASD** | dön |
//! | **Y** | yapay zekâ oynasın; yine Y ya da bir yön tuşu: sen oyna |
//! | **R · boşluk** | bitince yeniden |
//! | **dokunmatik**: kaydır | o yana dön |
//! | **dokunmatik**: dokun | yapay zekâ oynasın, yine dokun: bıraksın; bitince yeniden başlatır |
//!
//! ## Yapay zekâ
//!
//! Betiğin son bölümü. Tahtanın her hücresinden bir kez geçen kapalı bir turu bilir, yeme
//! kestirmeden gider, ve bir kestirmeye ancak ardından tura dönebilecekse girer: kendini
//! kapatmaz, sonunda tahta dolar (253 yem, on bin adım kadar). Oyunu ortasında da devralır;
//! oyuncunun çok sıkışık bıraktığı bir yılanı her zaman kurtaramaz.
//!
//! `yilan --test` pencere açmaz: yapay zekâ tahtayı doldurana dek oynar (`OTO = true`; hata ayıklama
//! yapısında 100 yeme dek). Ardından duvara çarpan bir yılanla skor, durum, parça sayısı ve betiğin
//! kurduğu sahne — kamera, güneş, tahta, yazılar; yapay zekânın devralması ve bırakması; parmakla
//! dönüş, dokunuş ve yeniden başlatma; dikey bir telefonda tahtanın bütünüyle görünmesi; sağ üstteki
//! kare hızının doğru yazılması. (`YILAN_OTO=1` pencereli oyunu yapay zekâyla başlatır.)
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
//! - **Betik parmağı göremiyor, pencerenin biçimini bilmiyordu (2026-12-10):** tarayıcıya çıkınca
//!   telefonda oynanamazdı, dikey ekranda da tahtanın yanları kesilirdi. **Düzeltildi:**
//!   `input::touches`, `ui::window_size`.

use gizmo::core::input::touch::TouchPhase;
use gizmo::core::input::{code_from_name, Input};
use gizmo::core::window::WindowInfo;
use gizmo::prelude::*;
use gizmo::renderer::components::{active_camera, Text};
use gizmo::renderer::smaa::SmaaQuality;
use gizmo::renderer::Renderer;
use gizmo::scripting::{ScriptEngine, ScriptValue};
use gizmo::simple::{SceneBuilder, SimpleAppExt, SimpleSceneState};
use gizmo::systems::{PlayLoop, PlayReport};

const SCRIPT: &str = include_str!("../assets/scripts/yilan.rhai");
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

/// `--test`: yapay zekâ tahtayı doldurana dek oynar; sonra duvar, devralma, parmak, dikey ekran ve
/// kare hızı denenir.
pub fn self_test() -> bool {
    [
        ai_test(),
        wall_test(),
        handover_test(),
        touch_test(),
        portrait_test(),
        counter_test(),
    ]
    .iter()
    .all(|ok| *ok)
}

/// Seconds the snake takes for a cell: the script's `ADIM`.
const STEP: f32 = 0.14;

/// Yapay zekâ bütün tahtayı doldurmalı: 3 parçayla başlar, 253 yem yer. Yem de tahtaya yayılmalı:
/// ilk 100'ü rastgele düşse 83 kadar ayrı hücreyi bulur (üreteç bozukken yalnız 8'i). Hata ayıklama yapısında betik on kat yavaş: orada 100 yem yeter.
fn ai_test() -> bool {
    let whole = !cfg!(debug_assertions);
    let goal = if whole { 253 } else { 100 };
    let mut run = Run::new(WindowInfo::default());
    run.give_to_ai();
    let mut steps = 0;
    let mut food = std::collections::BTreeSet::new();
    while run.state().as_deref() == Some("oynuyor") && run.score() < goal && steps < 20_000 {
        if run.score() < 100 {
            food.extend(run.food());
        }
        run.play.step(&mut run.world, STEP, &run.input, &mut report);
        steps += 1;
    }
    let (state, score) = (run.state().unwrap_or_default(), run.score());
    let (count, drawn) = segments(&run.world);
    let banner = run.words("afis").unwrap_or_default();
    let ended = if whole {
        state == "kazandi" && banner == "Tahta doldu!\nR ya da boşluk: yeniden"
    } else {
        state == "oynuyor" && banner.is_empty()
    };
    let spread = food.len() >= 65;
    let ok = ended && spread && score == goal && count == 3 + goal as usize && drawn == count;
    println!(
        "yilan --test: yapay zekâ {steps} adımda skor {score} ({state}), tahtada {count} parça, {drawn} tanesi çizilebilir; ilk 100 yem {} ayrı hücrede → {}",
        food.len(),
        if ok { "tamam" } else { "BAŞARISIZ" }
    );
    ok
}

/// Dokunulmayan yılan dümdüz gidip duvara çarpar; tahtada skora göre kaç parça olmalıysa o kadar
/// parça, ve betiğin kurduğu sahne yerinde olmalı.
fn wall_test() -> bool {
    let mut run = Run::new(WindowInfo::default());
    run.frames(4 * 60);
    let (state, score) = (run.state().unwrap_or_default(), run.score());
    let (count, drawn) = segments(&run.world);
    let expected = 3 + score as usize;
    let scene = scene_problems(&run.world, score);
    let ok = state == "bitti" && count == expected && drawn == count && scene.is_empty();
    println!(
        "    duvar: skor {score} ({state}), tahtada {count} parça (beklenen {expected}), {drawn} tanesi çizilebilir; sahne: {} → {}",
        if scene.is_empty() {
            "kamera, güneş, tahta ve iki yazı betikten".to_string()
        } else {
            scene.join("; ")
        },
        if ok { "tamam" } else { "BAŞARISIZ" }
    );
    ok
}

/// Y yılanı yapay zekâya verir: duvara çarpacağı yerde döner ve yem yer. Yön tuşu geri alır: yılan o
/// yöne gider ve duvara çarpar. Bitince Y, yapay zekâyla yeniden başlatır.
fn handover_test() -> bool {
    let mut run = Run::new(WindowInfo::default());
    run.frames(30);
    run.press("y");
    run.frames(20 * 60);
    let plays = run.state().as_deref() == Some("oynuyor")
        && run.score() >= 5
        && run.says("yapay zekâ oynuyor\nyön tuşu: sen oyna");
    // Two of the four turn the snake whichever way it is going; the last one it runs into a wall by.
    run.press("up");
    run.frames(10);
    run.press("left");
    run.frames(1);
    let taken = run.says("oklar / WASD: dön\nY: yapay zekâ");
    run.frames(4 * 60);
    let over = run.state().as_deref() == Some("bitti");
    run.press("y");
    run.frames(20 * 60);
    let again = run.state().as_deref() == Some("oynuyor") && run.score() >= 5;
    let ok = plays && taken && over && again;
    println!(
        "    devralma: Y ile yapay zekâ oynuyor {plays}, yön tuşuyla oyuncunun {taken}, sonra duvarda biter {over}, Y ile yeniden {again} → {}",
        if ok { "tamam" } else { "BAŞARISIZ" }
    );
    ok
}

/// One game as the window plays it, without the window.
struct Run {
    world: World,
    play: PlayLoop,
    input: Input,
}

impl Run {
    fn new(window: WindowInfo) -> Self {
        let mut world = World::new();
        world.insert_resource(engine(false));
        world.insert_resource(window);
        Self {
            world,
            play: PlayLoop::new(),
            input: Input::new(),
        }
    }

    fn frames(&mut self, n: u32) {
        for _ in 0..n {
            self.play
                .step(&mut self.world, 1.0 / 60.0, &self.input, &mut report);
            self.input.begin_frame();
        }
    }

    fn state(&mut self) -> Option<String> {
        match global(&mut self.world, "durum") {
            Some(ScriptValue::Text(t)) => Some(t),
            _ => None,
        }
    }

    /// The AI from the start, as `YILAN_OTO=1` has it.
    fn give_to_ai(&mut self) {
        self.world.insert_resource(engine(true));
        self.play = PlayLoop::new();
        self.frames(1);
    }

    /// A key pressed and let go, a frame long.
    fn press(&mut self, key: &str) {
        let key = code_from_name(key).expect("a known key");
        self.input.on_key_pressed(key);
        self.frames(1);
        self.input.on_key_released(key);
    }

    fn score(&mut self) -> u32 {
        match global(&mut self.world, "skor") {
            Some(ScriptValue::Num(s)) => s as u32,
            _ => 0,
        }
    }

    /// The cell the food lies in.
    fn food(&self) -> Option<(i32, i32)> {
        self.world
            .query::<(&Transform, &gizmo::core::EntityName)>()
            .iter()
            .find(|(_, name)| name.0 == "yem")
            .map(|(t, _)| (t.position.x.floor() as i32, t.position.z.floor() as i32))
    }

    /// Whether the top-left words end with `hint`.
    fn says(&self, hint: &str) -> bool {
        self.words("hud").is_some_and(|t| t.ends_with(hint))
    }

    /// The snake's reach over the board: the smallest and largest of its segments' positions.
    fn reach(&self) -> (Vec3, Vec3) {
        self.world
            .query::<(&Transform, &gizmo::core::EntityName)>()
            .iter()
            .filter(|(_, name)| name.0 == "yilan")
            .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), (t, _)| {
                (lo.min(t.position), hi.max(t.position))
            })
    }

    fn words(&self, name: &str) -> Option<String> {
        self.world
            .query::<(&Text, &gizmo::core::EntityName)>()
            .iter()
            .find(|(_, n)| n.0 == name)
            .map(|(t, _)| t.content.clone())
    }
}

/// Parmakla: yukarı kaydırınca yılan — parmak kalkmadan — yukarı gider, aynı parmakla sola dönülür,
/// duvara çarpınca bitiş dokunmaya göre yazılır, ve bir dokunuş baştan başlatır.
fn touch_test() -> bool {
    let mut run = Run::new(WindowInfo::new(1080.0, 2400.0));
    run.frames(2);
    let row = run.reach().0.z;

    run.input.on_touch(1, TouchPhase::Started, 500.0, 1800.0);
    run.frames(1);
    run.input.on_touch(1, TouchPhase::Moved, 510.0, 1700.0);
    run.frames(20);
    let up = run.reach().0.z < row - 1.5;

    let column = run.reach().0.x;
    run.input.on_touch(1, TouchPhase::Moved, 400.0, 1690.0);
    run.frames(20);
    let left = run.reach().0.x < column - 1.5;
    run.input.on_touch(1, TouchPhase::Ended, 400.0, 1690.0);

    run.frames(4 * 60);
    let over = run.state().as_deref() == Some("bitti")
        && run.words("afis").as_deref() == Some("Bitti!\ndokun: yeniden");
    run.input.on_touch(2, TouchPhase::Started, 500.0, 1200.0);
    run.frames(1);
    let again = run.state().as_deref() == Some("oynuyor");

    // The finger that started the game again is not a tap in it; the next one is, and a swipe is the
    // player's again.
    let (swipe, keys) = (
        "kaydır: dön\ndokun: yapay zekâ",
        "oklar / WASD: dön\nY: yapay zekâ",
    );
    run.input.on_touch(2, TouchPhase::Ended, 500.0, 1200.0);
    run.frames(2);
    let touched = run.says(swipe);
    run.input.on_touch(3, TouchPhase::Started, 500.0, 1200.0);
    run.frames(5);
    run.input.on_touch(3, TouchPhase::Ended, 505.0, 1204.0);
    run.frames(2);
    let given = run.says("yapay zekâ oynuyor\nkaydır: sen oyna");
    run.input.on_touch(4, TouchPhase::Started, 500.0, 1200.0);
    run.frames(1);
    run.input.on_touch(4, TouchPhase::Moved, 500.0, 1400.0);
    run.frames(1);
    run.input.on_touch(4, TouchPhase::Ended, 500.0, 1400.0);
    run.frames(2);
    let tap = touched && given && run.says(swipe);

    // The hint follows what is in the player's hand: a key on a phone's screen, and a tall window
    // on a desktop, which is no phone.
    run.press("w");
    let mut tall = Run::new(WindowInfo::new(948.0, 1028.0));
    tall.frames(2);
    let hint = run.says(keys) && tall.says(keys);

    let ok = up && left && over && again && tap && hint;
    println!(
        "    dokunmatik: kaydırınca yukarı {up}, aynı parmakla sola {left}, bitişte ipucu {over}, dokununca yeniden {again}, dokununca yapay zekâ ve kaydırınca oyuncu {tap}, yazı eldeki girdiye göre {hint} → {}",
        if ok { "tamam" } else { "BAŞARISIZ" }
    );
    ok
}

/// Dikey bir telefonda (9 : 20) tahtanın dört köşesi de karede olmalı; geniş pencerede kamera
/// yerinde kalmalı.
fn portrait_test() -> bool {
    let eye = |window: WindowInfo| {
        let mut run = Run::new(window);
        run.frames(3);
        let camera = active_camera(&run.world);
        camera.and_then(|e| run.world.query::<&Transform>().get(e).copied())
    };
    let phone = WindowInfo::new(1080.0, 2400.0);
    let half_height = (std::f32::consts::FRAC_PI_3 * 0.5).tan();
    let seen = eye(phone).is_some_and(|t| {
        [(-8.0, -8.0), (8.0, -8.0), (-8.0, 8.0), (8.0, 8.0)]
            .iter()
            .all(|&(x, z)| {
                let p = t.rotation.inverse() * (Vec3::new(x, 0.0, z) - t.position);
                p.x.abs() < -p.z * half_height * phone.aspect_ratio()
                    && p.y.abs() < -p.z * half_height
            })
    });
    let still = eye(WindowInfo::default())
        .is_some_and(|t| t.position.distance(Vec3::new(0.0, 17.0, 7.0)) < 1e-3);
    let ok = seen && still;
    println!(
        "    dikey ekran: tahtanın dört köşesi görünüyor mu {seen}, geniş pencerede kamera yerinde mi {still} → {}",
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
    let hud = format!("skor {score}\noklar / WASD: dön\nY: yapay zekâ");
    if words("hud").as_deref() != Some(hud.as_str()) {
        problems.push(format!("HUD {:?}", words("hud")));
    }
    if words("afis").as_deref() != Some("Bitti!\nR ya da boşluk: yeniden") {
        problems.push(format!("afiş {:?}", words("afis")));
    }
    problems
}

/// Kare hızı sayacı gerçek hızı yazmalı, oyunun adımının kesildiği 20'nin altında da: pencereli
/// döngünün yaptığı gibi, oyuna en çok 50 ms verilir ve karenin gerçek süresi saate söylenir.
fn counter_test() -> bool {
    let shown = |fps: f32| {
        let mut run = Run::new(WindowInfo::default());
        for _ in 0..(fps as u32 * 2).max(8) {
            let took = 1.0 / fps;
            let mut clock = Time::new();
            clock.update(took.min(0.05));
            clock.set_measured_dt(took);
            run.world.insert_resource(clock);
            run.play
                .step(&mut run.world, took.min(0.05), &run.input, &mut report);
        }
        run.words("fps").unwrap_or_default()
    };
    let read: Vec<String> = [144.0, 60.0, 10.0].map(shown).into();
    let ok = read == ["144 fps", "60 fps", "10 fps"];
    println!(
        "    kare hızı: 144, 60 ve 10'da yazan {read:?} → {}",
        if ok { "tamam" } else { "BAŞARISIZ" }
    );
    ok
}

/// Bütün oyun: betik ve onu çalıştıran döngü. Masaüstü ikilisi ve tarayıcı yapısı bunu çalıştırıyor.
pub fn app() -> App<SimpleSceneState> {
    App::<SimpleSceneState>::new("Gizmo Engine - Yılan", 1280, 720)
        .with_simple_scene(setup)
        .replace_update(update)
}

fn setup(scene: &mut SceneBuilder, _state: &mut SimpleSceneState) {
    // The whole scene is the script's: it builds it on its first frame.
    scene
        .world
        .insert_resource(engine(std::env::var_os("YILAN_OTO").is_some()));
    scene.world.insert_resource(Game(PlayLoop::new()));
    plain_look(scene.renderer);
}

/// Motorun açık getirdiği ama bu sahnede karşılığını vermeyen efektler kapalı: kart 1080p'de kareyi
/// 4,5 yerine 1,3 ms'de çiziyor. Hacimsel ışığın (1,4 ms) süzüleceği hava, bloom'un taşıracağı parlak
/// bir yer yok; SSAO'dan giden, blokların dibindeki soluk koyuluk. TAA'nın düzgün kenarlarını çok daha
/// ucuza SMAA tutuyor; TAA'sı zaten olmayan bir hedefte (tarayıcı, telefon) kenarlar eskisi gibi
/// FXAA'nın.
fn plain_look(renderer: &mut Renderer) {
    renderer.volumetric = None;
    renderer.ssao = None;
    renderer.bloom_intensity = 0.0;
    if renderer.taa.take().is_some() {
        renderer.set_smaa(Some(SmaaQuality::High));
    }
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
