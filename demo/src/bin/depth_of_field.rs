//! # Alan derinliği
//!
//! Alan derinliği: odaktaki mesafenin keskin, ötesinin ve berisinin bulanık olması.
//!
//! ## Envanter: fotoğraf makinesi değil, üç sayı
//!
//! | yetenek | Gizmo |
//! |---------|-------|
//! | bulanıklık kipi seçimi (gauss / bokeh) | **var (2026-11-14)** — `DofBlur::{Bokeh { blades, rotation }, Gaussian}`, `PostProcess::dof_blur` / `Renderer::dof_blur`; `B` tuşu dolaştırıyor |
//! | odak uzaklığı | [`Renderer::dof_focus_dist`] |
//! | diyafram (f-değeri) | `PostProcess::with_lens(odak, f, azami)` (2026-11-07) |
//! | sensör yüksekliği | `PostProcess::dof_sensor_height` |
//! | karışıklık çemberinin en büyük çapı | [`Renderer::dof_blur_size`] (piksel yarıçapı) |
//! | efektin uygulandığı en büyük derinlik | `PostProcess::dof_max_depth` |
//! | karışıklık çemberinin doyduğu mesafe | [`Renderer::dof_focus_range`] |
//! | efekti tümden açıp kapatmak | [`Renderer::dof_enabled`] |
//!
//! Bu demo odak bandını gösteriyor, mercek modeli `with_lens`'tedir. Bandın shader'da yaptığı şey şu:
//!
//! ```text
//! coc = clamp(|görüş_mesafesi − odak| / odak_menzili, 0, 1)
//! sonuç = mix(keskin, bulanık, coc)      // yalnız coc > 0,01 ve bulanıklık > 0 ise
//! ```
//!
//! ## İki kaynak var ve kamerannınki kazanıyor
//!
//! Post-işlem ayarları iki yerden gelebiliyor: kameranın taşıdığı `PostProcess` bileşeni (yazılmış
//! "görünüm", sahne dosyasının taşıyabildiği tek biçim) ya da `Renderer`'ın alanları. Motorun
//! kendi yorumu kuralı yazıyor: **kameranın kendi derecelendirmesi, varsa, kazanır**; `Renderer`
//! alanları o bileşeni taşımayan kameralar için yedek.
//!
//! Bir de küçük ama önemli fark: `Renderer` yolunda bulanıklık `dof_enabled`'a bağlı, bileşen
//! yolunda **değil** — çünkü orada 0 bulanıklık zaten "kapalı" demek. Demo `Renderer` yolunu
//! kullanıyor.
//!
//! ## Ölçülen: karışıklık çemberinin eğrisi
//!
//! Sahne, kameradan bilinen uzaklıklara (4 · 8 · 12 · 16 · 20 · 24 m) dizilmiş, dama tahtası
//! dokulu altı küp. Odak uzaklığı süpürülüp her küpün **keskinliği** ölçülüyor — keskinlik,
//! kübün üzerindeki yüksek frekanslı sapma (yerel kutu tabanına göre), yani dokusunun ne kadar
//! çözünür kaldığı.
//!
//! Ölçüldü (2026-08-23, kare 240, `GIZMO_DOF_FOCUS=<metre>`). Sayılar DOF kapalıyken ölçülen
//! keskinliğe oranlanmış — 1,00 "hiç bulanmamış" demek:
//!
//! | küp | kapalı | odak 4 | odak 10 | odak 16 | odak 24 |
//! |-----|--------|--------|---------|---------|---------|
//! | 4 m | 7,34 | 0,73 | **0,83** | 0,48 | 0,48 |
//! | 8 m | 9,20 | 0,52 | **0,97** | 0,55 | 0,52 |
//! | 12 m | 6,48 | 0,49 | 0,47 | **0,99** | 0,49 |
//! | 16 m | 7,12 | 0,57 | 0,57 | **0,75** | 0,58 |
//! | 20 m | 9,12 | 0,51 | 0,51 | 0,51 | **0,99** |
//!
//! Köşegen açık: her küp, odağı kendi derinliğine en yakın olan ayarda en keskin, ve odaktan
//! uzaklaştıkça ~0,50'ye oturuyor — `coc` 1'e doyduğu yer orası.
//!
//! ## Odak sayısı gerçekten metre — ve bunu doğrulamak iki deneme aldı
//!
//! Yukarıdaki sahnede küpler eksen dışında (en yakını x = −4,75) ve ilk ince tarama tepeyi
//! küpün derinliğinde bulmadı: 4 m'lik küp odak 7'de en keskin çıktı. Bu, "odak sayısı görüş
//! derinliğinin metresi değil" gibi okunuyordu.
//!
//! Kesin sınav tek küple, **tam eksende** yapıldı — kamera orijinde, küp `z = −8`'de, yani
//! öklidyen uzaklık ile dik derinlik eşit (`GIZMO_DOF_AXIS=8`):
//!
//! | odak | 4 | 5 | 6 | **7** | 8 | 9 | 10 | 12 |
//! |------|---|---|---|-------|---|---|----|----|
//! | oran | 0,74 | 0,87 | 0,96 | **1,00** | 0,99 | 0,93 | 0,82 | 0,55 |
//!
//! Tepe 7–8 arasında, ve küpün **ön yüzü** tam olarak orada: 2 birimlik küp 0,7 ölçekle
//! yerleştiği için ön yüzü `8 − 0,7 = 7,3` m'de. Derinlik tamponu ön yüzü kaydeder. Yani
//! `dof_focus_dist` metre cinsinden ve doğru kalibre.
//!
//! İlk taramadaki sapma sahnenin eksen dışı yerleşiminden geliyordu; o veri kalibrasyon iddiası
//! için kullanılamaz. Buraya ders olarak yazılıyor: **bir kalibrasyonu eksen dışı bir nesneyle
//! sınamayın.**
//!
//! ## Kontroller
//!   * **1/2/3/4** — odak 4 / 10 / 16 / 24 m · **0** — DOF kapalı
//!   * **Sağ-tık + fare / WASDQE** — kamera (ölçüm için dokunmayın)

use gizmo::core::input::Input;
use gizmo::core::system::{IntoSystemConfig, Phase, Res, ResMut};
use gizmo::prelude::*;
use gizmo::simple::{SimpleAppExt, SimpleSceneState};

/// Odak ayarları.
#[derive(Clone, Copy)]
struct Dof {
    enabled: bool,
    focus: f32,
    range: f32,
    blur: f32,
    /// Bulanıklığın biçimi: yuvarlak bokeh, altı kanatlı diyafram, gauss.
    shape: usize,
}

/// `B`'nin dolaştırdığı biçimler.
const SHAPES: [(&str, fn() -> gizmo::renderer::components::DofBlur); 3] = [
    (
        "bokeh, yuvarlak",
        gizmo::renderer::components::DofBlur::round,
    ),
    ("bokeh, altı kanat", || {
        gizmo::renderer::components::DofBlur::blades(6, 0.0)
    }),
    ("gauss", || gizmo::renderer::components::DofBlur::Gaussian),
];

impl Default for Dof {
    fn default() -> Self {
        let focus = std::env::var("GIZMO_DOF_FOCUS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(10.0f32);
        Self {
            enabled: focus > 0.0,
            focus: focus.max(0.1),
            // Motorun kendi varsayılanları: menzil 2,0 ve bulanıklık 4,0.
            range: std::env::var("GIZMO_DOF_RANGE")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(6.0f32),
            blur: 6.0,
            shape: 0,
        }
    }
}
gizmo::core::impl_component!(Dof);

/// Küplerin kameradan uzaklıkları.
const DEPTHS: [f32; 6] = [4.0, 8.0, 12.0, 16.0, 20.0, 24.0];

fn main() {
    App::<SimpleSceneState>::new("Gizmo Engine - Depth of Field", 1280, 720)
        .with_simple_scene(|scene, state| {
            // Bloom kapalı: ölçülen şey keskinlik, keskinlik + hale değil. Eksen üstü sınamanın
            // erken dönüşünden önce, ki iki sahnede de kapalı olsun.
            scene.renderer.bloom_intensity = 0.0;

            let device = &scene.renderer.device;
            // Dama tahtası: bulanıklık ancak yüksek frekanslı bir doku üzerinde ölçülebilir.
            let checker = scene.asset_manager.create_checkerboard_texture(
                device,
                &scene.renderer.queue,
                &scene.renderer.scene.texture_bind_group_layout,
            );
            let white = scene.asset_manager.create_white_texture(
                device,
                &scene.renderer.queue,
                &scene.renderer.scene.texture_bind_group_layout,
            );

            let cube = AssetManager::create_cube(device);
            // Eksen üstü sınama: tek küp, x=0, kamera tam arkasında. Burada öklidyen uzaklık
            // ile dik derinlik eşit, yani odak sayısının hangisini ölçtüğü ayırt edilebiliyor.
            if let Ok(d) = std::env::var("GIZMO_DOF_AXIS") {
                let depth: f32 = d.parse().unwrap_or(8.0);
                scene.world.spawn_bundle((
                    Transform::new(Vec3::new(0.0, 0.0, -depth)).with_scale(Vec3::splat(0.7)),
                    GlobalTransform::default(),
                    cube.clone(),
                    Material::new(checker.clone()).with_pbr(Vec4::ONE, 0.7, 0.0),
                    MeshRenderer::new(),
                ));
                scene.world.insert_resource(Dof::default());
                scene.spawn_camera(state, Vec3::ZERO, Vec3::new(0.0, 0.0, -1.0));
                return;
            }
            for (i, depth) in DEPTHS.into_iter().enumerate() {
                // Küpler hem uzaklaşıyor hem yana kayıyor: hiçbiri öbürünü kapatmasın.
                let x = (i as f32 - 2.5) * 1.9;
                scene.world.spawn_bundle((
                    Transform::new(Vec3::new(x, 0.0, -depth)).with_scale(Vec3::splat(0.7)),
                    GlobalTransform::default(),
                    cube.clone(),
                    Material::new(checker.clone()).with_pbr(Vec4::ONE, 0.7, 0.0),
                    MeshRenderer::new(),
                ));
            }

            scene.world.spawn_bundle((
                Transform::new(Vec3::new(0.0, -1.6, -14.0)),
                GlobalTransform::default(),
                AssetManager::create_plane(device, 60.0),
                Material::new(white).with_pbr(Vec4::new(0.12, 0.13, 0.15, 1.0), 1.0, 0.0),
                MeshRenderer::new(),
            ));
            scene.world.spawn_bundle(DirectionalLightBundle {
                rotation: Quat::from_rotation_y(0.4) * Quat::from_rotation_x(-0.7),
                intensity: 3.0,
                ..Default::default()
            });

            scene.world.insert_resource(Dof::default());
            // Kamera orijinde: küplerin uzaklığı doğrudan −Z'deki yerleri.
            scene.spawn_camera(state, Vec3::new(0.0, 0.4, 0.0), Vec3::new(0.0, 0.0, -14.0));
        })
        .add_update_system(dof_input.in_phase(Phase::Update))
        // Dört düğme de `Renderer`'ın alanı: senkron noktasında oyunun kaynağından yazılıyor.
        .set_render_stage(RenderWorld::new().with_settings(|game, renderer| {
            if let Some(dof) = game.get_resource::<Dof>() {
                renderer.dof_enabled = dof.enabled;
                renderer.dof_focus_dist = dof.focus;
                renderer.dof_focus_range = dof.range;
                renderer.dof_blur_size = dof.blur;
                renderer.dof_blur = (SHAPES[dof.shape].1)();
            }
        }))
        .set_ui(|world, _state, ctx| {
            let Some(dof) = world.get_resource::<Dof>().map(|d| *d) else {
                return;
            };
            gizmo::egui::Area::new("dof".into())
                .anchor(gizmo::egui::Align2::LEFT_TOP, [12.0, 12.0])
                .show(ctx, |ui| {
                    gizmo::egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_min_width(440.0);
                        ui.heading("Alan derinliği");
                        ui.label(if dof.enabled {
                            format!(
                                "odak {:.1} m · menzil {:.1} m · bulanıklık {:.1} px",
                                dof.focus, dof.range, dof.blur
                            )
                        } else {
                            "DOF kapalı".to_string()
                        });
                        ui.label("küpler: 4 · 8 · 12 · 16 · 20 · 24 m");
                        ui.separator();
                        ui.label("coc = clamp(|mesafe − odak| / menzil, 0, 1)");
                        ui.label("sonuç = mix(keskin, bulanık, coc)");
                        ui.separator();
                        ui.label(format!("biçim: {}", SHAPES[dof.shape].0));
                        ui.label("odak bandı: üç sayı; mercek için with_lens");
                        ui.separator();
                        ui.label("1/2/3/4 — odak 4/10/16/24 m · 0 — kapalı · B — biçim");
                    });
                });
        })
        .run()
        .expect("uygulama çalıştırılamadı");
}

/// Odak tuşları. Rakamlar bilerek: WASDQE kameranın.
fn dof_input(mut dof: ResMut<Dof>, input: Res<Input>) {
    use gizmo::winit::keyboard::KeyCode;
    if input.is_key_just_pressed(KeyCode::Digit0 as u32) {
        dof.enabled = false;
    }
    if input.is_key_just_pressed(KeyCode::KeyB as u32) {
        dof.shape = (dof.shape + 1) % SHAPES.len();
    }
    for (key, focus) in [
        (KeyCode::Digit1, 4.0),
        (KeyCode::Digit2, 10.0),
        (KeyCode::Digit3, 16.0),
        (KeyCode::Digit4, 24.0),
    ] {
        if input.is_key_just_pressed(key as u32) {
            dof.enabled = true;
            dof.focus = focus;
        }
    }
}
