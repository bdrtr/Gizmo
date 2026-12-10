//! Gizmo Engine — tarayıcı (WebGPU/WASM) demosu.
//!
//! `demo/src/bin/3d_scene.rs`'in web karşılığı: aynı yüksek seviye
//! `SimpleAppExt` API'si, aynı motor çekirdeği — hedef `wasm32-unknown-unknown`.
//! Sahneye havadan bırakılan bir küp yığını eklendi ki canlı fizik döngüsü
//! tarayıcıda gözle görülür olsun (küpler düşer, çarpışır, yerleşir).
//!
//! Derleme + paketleme (repo kökünden):
//! ```sh
//! cargo build -p demo-web --target wasm32-unknown-unknown --release
//! wasm-bindgen --target web --no-typescript \
//!     --out-dir demo-web/pkg \
//!     target/wasm32-unknown-unknown/release/demo_web.wasm
//! # sonra demo-web/ altında herhangi bir statik dosya sunucusu:
//! python3 -m http.server -d demo-web 8080   # → http://localhost:8080
//! ```
//!
//! Kontroller: sağ tık basılı + fare = bakış; WASD = hareket; Shift = hız.
//!
//! `?oyun=pinbol` ile sayfa demo sahnesi yerine pinbol'ü açar (`games::pinbol`, masaüstündeki
//! oyunun aynısı; telefonda ekranın sol ve sağ yarısı paletler).
//! `?oyun=nisanci` ikiz çubuklu arena nişancısını açar (`games::nisanci`; telefonda sol alt köşe
//! yürür, sağ alt köşe nişan alıp ateş eder).
//! `?oyun=yilan` yılanı açar (`games::yilan`): baştan sona bir Rhai betiği, tarayıcıda da aynı betik;
//! telefonda kaydırarak dönülür.

#[cfg(target_arch = "wasm32")]
mod web {
    use gizmo::math::Vec3;
    use gizmo::prelude::*;
    use gizmo::simple::{SimpleAppExt, SimpleSceneState};
    use wasm_bindgen::prelude::*;

    /// The page's `?oyun=` picks what runs: `pinbol` is the pinball game (`games::pinbol`, the same
    /// one the desktop binary runs, with touch flippers), `nisanci` the twin-stick arena shooter
    /// (`games::nisanci`, a touch stick in each bottom corner), `yilan` the snake that is a Rhai
    /// script from end to end (`games::yilan`, a swipe turns it); anything else, or nothing, is the
    /// demo scene below.
    #[wasm_bindgen(start)]
    pub fn start() {
        let query = web_sys::window()
            .and_then(|w| w.location().search().ok())
            .unwrap_or_default();
        let wants = |name: &str| {
            query
                .trim_start_matches('?')
                .split('&')
                .any(|kv| kv == format!("oyun={name}"))
        };
        if wants("pinbol") {
            games::pinbol::app().run().expect("pinbol başlatılamadı");
            return;
        }
        if wants("nisanci") {
            games::nisanci::app().run().expect("nisanci başlatılamadı");
            return;
        }
        if wants("yilan") {
            games::yilan::app().run().expect("yilan başlatılamadı");
            return;
        }
        demo_scene();
    }

    fn demo_scene() {
        // App::new panic hook'u + console_log/tracing-wasm'ı kurar; run() web'de
        // canvas'ı body'ye ekleyip event loop'u `spawn_app` ile başlatır ve
        // hemen döner (kareler requestAnimationFrame zincirinden akar).
        gizmo::app::App::<SimpleSceneState>::new("Gizmo Engine — Web Demo", 1280, 720)
            .with_simple_scene(|scene, state| {
                scene.spawn_ground(6.0);

                // Zemindeki referans küpü (3d_scene ile aynı).
                scene.spawn_cube(Vec3::new(0.0, 0.5, 0.0), 1.0, Vec3::new(0.20, 0.28, 1.0));

                // Havadan bırakılan yığın: canlı fizik kanıtı.
                let colors = [
                    Vec3::new(0.90, 0.30, 0.25),
                    Vec3::new(0.95, 0.75, 0.20),
                    Vec3::new(0.30, 0.80, 0.40),
                    Vec3::new(0.70, 0.40, 0.90),
                    Vec3::new(0.25, 0.75, 0.85),
                ];
                for (i, color) in colors.iter().enumerate() {
                    let f = i as f32;
                    scene.spawn_cube(
                        Vec3::new(-1.5 + f * 0.8, 3.0 + f * 1.2, -0.5 + (f % 2.0) * 0.6),
                        0.8,
                        *color,
                    );
                }
                scene.spawn_sphere(Vec3::new(1.8, 6.0, 0.8), 0.5, Vec3::new(0.95, 0.95, 0.95));

                let light_ent = scene.world.spawn();
                let bundle = DirectionalLightBundle {
                    rotation: Quat::from_rotation_x(-std::f32::consts::FRAC_PI_4)
                        * Quat::from_rotation_y(std::f32::consts::FRAC_PI_4),
                    intensity: 1.8,
                    ..Default::default()
                };
                bundle.apply(scene.world, light_ent);

                scene.spawn_camera(state, Vec3::new(-2.5, 4.5, 9.0), Vec3::ZERO);
            })
            // Web audio: tarayıcı autoplay politikası AudioContext'in bir
            // KULLANICI JESTİ içinde kurulmasını ister — AudioManager bu yüzden
            // setup'ta değil, ilk sol tıkta (jest handler'ı) yaratılır; sonraki
            // tıklar aynı manager'dan beep çalar (WebAudio kanıtı).
            .set_input(|world, _state, event| {
                use gizmo::winit::event::{ElementState, Event, MouseButton, WindowEvent};
                if let Event::WindowEvent {
                    event:
                        WindowEvent::MouseInput {
                            state: ElementState::Pressed,
                            button: MouseButton::Left,
                            ..
                        },
                    ..
                } = event
                {
                    if world.get_resource::<gizmo::audio::AudioManager>().is_none() {
                        match gizmo::audio::AudioManager::new() {
                            Ok(mut am) => {
                                am.load_sound_bytes(
                                    "beep",
                                    &include_bytes!("../assets/beep.wav")[..],
                                );
                                match am.play("beep") {
                                    Ok(_) => log::info!(
                                        "[demo-web] audio: beep çalıyor (WebAudio aktif)"
                                    ),
                                    Err(e) => log::warn!("[demo-web] audio: play başarısız: {e}"),
                                }
                                world.insert_resource(am);
                            }
                            Err(e) => log::warn!("[demo-web] audio: AudioManager kurulamadı: {e}"),
                        }
                    } else if let Some(mut am) =
                        world.get_resource_mut::<gizmo::audio::AudioManager>()
                    {
                        let _ = am.play("beep");
                    }
                }
                false
            })
            .run()
            .expect("gizmo web demo başlatılamadı");
    }
}
