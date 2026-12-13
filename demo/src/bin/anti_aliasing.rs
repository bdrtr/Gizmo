//! # Kenar yumuşatma
//!
//! Kenar tırtıklarını yumuşatmak. Sahne bilerek en kötü durumu kuruyor: sığ açıyla uzayan bir
//! dama tahtası ve ince direklerden bir çit — ikisi de tırtıklanmanın klasik konuları.
//!
//! ## Envanter: beş tekniğin ikisi var
//!
//! | yetenek | Gizmo |
//! |---------|-------|
//! | MSAA (kapalı / ×2 / ×4 / ×8) | **yok** — motorun her render hedefi `sample_count: 1`, ve ertelenmiş hat zaten MSAA'ya uygun değil |
//! | FXAA (4 duyarlılık kademesi) | **var** — `fxaa.set_quality(queue, FxaaQuality::{Low, Medium, High, Ultra})`, varsayılan High (2026-11-01) |
//! | SMAA (4 hazır ayar) | **yok** |
//! | TAA | **var** (Halton titreşimi + geçmiş tamponu) |
//! | CAS keskinleştirme | **var** (2026-11-01) — `renderer.cas`, varsayılan kapalı, `set_sharpness(0..1)` |
//!
//! MSAA **bilerek yok**: ertelenmiş hatta MSAA, G-buffer'ın her hedefini çok örnekli yapmak ve
//! aydınlatmayı örnek başına koşturmak demek — ×4'te G-buffer belleği dört kat. TAA + FXAA en sert
//! basamağı zaten 191'den 126'ya indiriyor (aşağıdaki tablo); TAA'nın bedeli olan yumuşaklığı da
//! CAS geri veriyor.
//!
//! İkisi de `Renderer`'ın `Option` alanı ve ikisinin de `enabled` bayrağı var; demo dördünü de
//! (kapalı / FXAA / TAA / ikisi) tuşla geziyor.
//!
//! ## Ölçülen: tırtık bir sayıdır
//!
//! "Daha yumuşak görünüyor" bir ölçüm değil. Bu demo kenarı **komşu piksel farkıyla** ölçüyor:
//! tırtıklı bir kenar az sayıda ama çok sert basamaktır, yumuşatılmış kenar ise daha çok ama
//! daha yumuşak basamağa yayılır. İki sayı bunu birlikte yakalıyor — kaç piksel kenara katılıyor,
//! ve en sert basamak ne kadar.
//!
//! Ölçüldü (2026-08-23, kare 240, aynı sabit kamera, `GIZMO_AA=<kip>`, HUD'un satırları hariç).
//! Ölçüt yatay komşu farkı: **kenar pikseli** = farkı 12'yi aşan piksel, **maks basamak** = en
//! sert geçiş.
//!
//! | kip | kenar pikseli | ortalama \|grad\| | maks basamak |
//! |-----|---------------|-------------------|--------------|
//! | kapalı | %4,73 | 3,23 | **191** |
//! | FXAA | %6,04 | 3,17 | 148 |
//! | TAA | %6,45 | 2,89 | 145 |
//! | ikisi | %6,72 | 2,87 | **126** |
//!
//! Tablo tek bir şeyi söylüyor ve tam da kenar yumuşatmanın tanımı bu: kenar **daha çok piksele
//! yayılıyor** (%4,73 → %6,72) ve buna karşılık **en sert basamak kırpılıyor** (191 → 126).
//! İkisi birden en iyisi, ve iki teknik birbirini bozmuyor — FXAA uzamsal, TAA zamansal.
//!
//! "Daha yumuşak görünüyor" bir ölçüm değildir; bu tablo ölçümdür.
//!
//! ### CAS eklenince (2026-11-01)
//!
//! Aynı ölçüt, aynı kare (240), bu kez HUD'un panelinin dikdörtgeni (sol üst 460×260) hariç —
//! pencere boyutu ve hariç tutulan alan değiştiği için eski satırlarla değil, kendi aralarında
//! karşılaştırın:
//!
//! | kip | kenar pikseli | ortalama \|grad\| | maks basamak |
//! |-----|---------------|-------------------|--------------|
//! | kapalı | %4,24 | 2,90 | 191 |
//! | TAA | %5,78 | 2,60 | 145 |
//! | **TAA + CAS** (keskinlik 0,5) | %6,46 | **3,24** | 184 |
//! | FXAA + TAA | %6,02 | 2,59 | **126** |
//!
//! CAS'ın yaptığı tam olarak bu: TAA'nın düşürdüğü ortalama gradyanı (detayı) geri getiriyor —
//! kapalıdan bile fazla — ve bunun bedeli, TAA'nın kırptığı en sert basamağın büyük kısmını geri
//! vermesi (145 → 184). Keskinlik ile tırtık aynı eksenin iki ucu; `set_sharpness` o eksende bir
//! nokta seçmek. Detay isteyen sahne (doku, yazı, uzak geometri) için TAA + CAS, en temiz kenar
//! için FXAA + TAA.
//!
//! ### TAA'nın çözümlemesi yenilendi (2026-12-13)
//!
//! Bu karenin her pikseli titreşimli komşularından yeniden kuruluyor, geçmiş Catmull-Rom ile
//! okunuyor, kırpma da renk dağılımına göre (ayrıntı: `docs/CAPABILITY_GAPS.md`). Aynı ölçüt, kare
//! 240, pencere 948×492 — yine yalnız kendi aralarında karşılaştırın:
//!
//! | kip | kenar pikseli | ortalama \|grad\| | maks basamak |
//! |-----|---------------|-------------------|--------------|
//! | kapalı | %13,48 | 6,28 | 175 |
//! | TAA, eski çözümleme | %14,10 | 5,62 | 137 |
//! | **TAA, yeni** | %14,22 | 5,53 | **131** |
//!
//! Asıl kazanç kamera kayarken: `taa_keeps_a_panning_scene_sharp`'ta TAA'nın koruduğu ayrıntı
//! 0,674'ten 0,761'e çıktı.
//!
//! ### Zamansal büyütme — TAAU (2026-12-13)
//!
//! **6** sahneyi pencerenin yarı boyutunda çiziyor ve TAA onu gösterilen boyutta topluyor
//! (`Renderer::set_temporal_upscaling`, varsayılan açık); **7** aynı yarım boyutlu kareyi geriyor.
//! Aynı ölçüt, kare 240, 948×492:
//!
//! | kip | kenar pikseli | ortalama \|grad\| | maks basamak |
//! |-----|---------------|-------------------|--------------|
//! | TAA, tam boyut | %14,27 | 5,54 | 131 |
//! | **yarım boyut, TAAU** | %11,24 | **4,72** | 151 |
//! | yarım boyut, gerilmiş | %10,10 | 3,93 | 64 |
//!
//! Gerilmiş karenin "maks basamak"ı küçük çünkü her şey bulanık; TAAU ayrıntının çoğunu geri
//! getiriyor. Testte (`taau_puts_a_scaled_scene_together_at_the_size_it_is_shown`) tam boyutlu
//! kareden ortalama uzaklık 41,5'ten 16,4'e iniyor.
//!
//! ## TAA'nın bir şartı var
//!
//! TAA geçmiş kareyi karıştırıyor, yani **duran bir sahnede** yakınsıyor; kamera her kare
//! oynarsa geçmiş her kare geçersizleşir. Demo bu yüzden kamerayı sabit tutuyor, ve ölçüm de
//! 240. karede — geçmişin oturması için yeterince geç.
//!
//! ## Kontroller
//!   * **1** kapalı · **2** FXAA · **3** TAA · **4** ikisi · **5** TAA + CAS
//!   * **6** sahne yarım boyutta, TAAU ile toplanmış · **7** yarım boyutta, gerilmiş
//!   * **Sağ-tık + fare / WASDQE** — kamera (ölçüm için dokunmayın)

use gizmo::core::input::Input;
use gizmo::core::system::{IntoSystemConfig, Phase, Res, ResMut};
use gizmo::prelude::*;
use gizmo::simple::{SimpleAppExt, SimpleSceneState};

/// Hangi kenar yumuşatmanın açık olduğu, ve sahnenin hangi ölçekte çizildiği.
#[derive(Clone, Copy)]
struct AaMode {
    fxaa: bool,
    taa: bool,
    cas: bool,
    /// Sahnenin pencereye oranı (`set_render_scale`); 1 tam boyut.
    scale: f32,
    /// Ölçek 1'in altındayken TAA sahneyi gösterilen boyutta mı topluyor (TAAU), yoksa küçük kare
    /// geriliyor mu (`set_temporal_upscaling`).
    upscale: bool,
}

impl AaMode {
    const fn at_full_size(fxaa: bool, taa: bool, cas: bool) -> Self {
        Self {
            fxaa,
            taa,
            cas,
            scale: 1.0,
            upscale: true,
        }
    }

    /// Sahne yarım boyutta, TAA açık: `upscale` ile TAAU, onsuz gerilmiş.
    const fn at_half_size(upscale: bool) -> Self {
        Self {
            fxaa: false,
            taa: true,
            cas: false,
            scale: 0.5,
            upscale,
        }
    }
}

impl Default for AaMode {
    fn default() -> Self {
        // Başsız bir karede tuşa basacak kimse yok.
        match std::env::var("GIZMO_AA").as_deref() {
            Ok("fxaa") => Self::at_full_size(true, false, false),
            Ok("taa") => Self::at_full_size(false, true, false),
            Ok("both") => Self::at_full_size(true, true, false),
            Ok("taa_cas") => Self::at_full_size(false, true, true),
            Ok("taau") => Self::at_half_size(true),
            Ok("half") => Self::at_half_size(false),
            _ => Self::at_full_size(false, false, false),
        }
    }
}
gizmo::core::impl_component!(AaMode);

/// Çitin direk sayısı ve aralığı — ince ve sık, yani tırtıklanmanın en sevdiği geometri.
const POSTS: i32 = 60;
const POST_GAP: f32 = 0.55;

fn main() {
    App::<SimpleSceneState>::new("Gizmo Engine - Anti-Aliasing", 1280, 720)
        .with_simple_scene(|scene, state| {
            let device = &scene.renderer.device;
            // Dama tahtası motorun kendi dokusu — sığ açıdan bakıldığında en kötü durumu üretir.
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

            scene.world.spawn_bundle((
                Transform::new(Vec3::new(0.0, 0.0, -30.0)),
                GlobalTransform::default(),
                AssetManager::create_plane(device, 120.0),
                Material::new(checker).with_pbr(Vec4::ONE, 0.9, 0.0),
                MeshRenderer::new(),
            ));

            // İnce direklerden bir çit: her biri bir piksel genişliğine kadar incelen dikey kenar.
            let cube = AssetManager::create_cube(device);
            for i in -POSTS / 2..POSTS / 2 {
                let x = i as f32 * POST_GAP;
                scene.world.spawn_bundle((
                    Transform::new(Vec3::new(x, 1.0, -6.0)).with_scale(Vec3::new(0.03, 1.0, 0.03)),
                    GlobalTransform::default(),
                    cube.clone(),
                    Material::new(white.clone()).with_pbr(Vec4::new(0.9, 0.9, 0.9, 1.0), 0.4, 0.0),
                    MeshRenderer::new(),
                ));
            }

            scene.world.spawn_bundle(DirectionalLightBundle {
                rotation: Quat::from_rotation_y(0.4) * Quat::from_rotation_x(-0.7),
                intensity: 3.0,
                ..Default::default()
            });

            scene.world.insert_resource(AaMode::default());
            // Sığ açı: kamera zemine yakın ve uzağa bakıyor.
            scene.spawn_camera(state, Vec3::new(0.0, 0.9, 4.0), Vec3::new(0.0, 0.7, -40.0));
        })
        .add_update_system(aa_input.in_phase(Phase::Update))
        // Üç pas da `Renderer`'ın alanı; sistemler oraya erişemiyor: senkron noktasında oyunun
        // kaynağından yazılıyor.
        .set_render_stage(RenderWorld::new().with_settings(|game, renderer| {
            if let Some(mode) = game.get_resource::<AaMode>() {
                if let Some(taa) = renderer.taa.as_mut() {
                    taa.enabled = mode.taa;
                }
                // FXAA'nın bayrağı hem Rust'ta hem uniform'da: `set_enabled` ikisini birden
                // yazıyor, ve kuyruğu istemesinin sebebi bu.
                let queue = renderer.queue.clone();
                if let Some(fxaa) = renderer.fxaa.as_mut() {
                    fxaa.set_enabled(&queue, mode.fxaa);
                }
                if let Some(cas) = renderer.cas.as_mut() {
                    cas.enabled = mode.cas;
                }
                renderer.set_render_scale(mode.scale);
                renderer.set_temporal_upscaling(mode.upscale);
            }
        }))
        .set_ui(|world, _state, ctx| {
            let Some(mode) = world.get_resource::<AaMode>().map(|m| *m) else {
                return;
            };
            gizmo::egui::Area::new("aa".into())
                .anchor(gizmo::egui::Align2::LEFT_TOP, [12.0, 12.0])
                .show(ctx, |ui| {
                    gizmo::egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_min_width(400.0);
                        ui.heading("Kenar yumuşatma");
                        ui.label(format!(
                            "FXAA: {} · TAA: {} · CAS: {} · ölçek {}{}",
                            if mode.fxaa { "açık" } else { "kapalı" },
                            if mode.taa { "açık" } else { "kapalı" },
                            if mode.cas { "açık" } else { "kapalı" },
                            mode.scale,
                            match (mode.scale < 1.0, mode.upscale) {
                                (false, _) => "",
                                (true, true) => " (TAAU)",
                                (true, false) => " (gerilmiş)",
                            }
                        ));
                        ui.separator();
                        ui.label("MSAA bilerek yok — ertelenmiş hat; TAA + FXAA + CAS");
                        ui.label("SMAA yok");
                        ui.label("FXAA kademeleri: Low / Medium / High / Ultra (set_quality)");
                        ui.separator();
                        ui.label("TAA duran sahnede yakınsar: kamerayı oynatmayın");
                        ui.separator();
                        ui.label("1 kapalı · 2 FXAA · 3 TAA · 4 ikisi · 5 TAA + CAS");
                        ui.label("6 yarım boyut, TAAU · 7 yarım boyut, gerilmiş");
                    });
                });
        })
        .run()
        .expect("uygulama çalıştırılamadı");
}

/// Yedi kipi gezen tuşlar. Rakamlar bilerek: WASDQE kameranın.
fn aa_input(mut mode: ResMut<AaMode>, input: Res<Input>) {
    use gizmo::winit::keyboard::KeyCode;
    for (key, chosen) in [
        (KeyCode::Digit1, AaMode::at_full_size(false, false, false)),
        (KeyCode::Digit2, AaMode::at_full_size(true, false, false)),
        (KeyCode::Digit3, AaMode::at_full_size(false, true, false)),
        (KeyCode::Digit4, AaMode::at_full_size(true, true, false)),
        (KeyCode::Digit5, AaMode::at_full_size(false, true, true)),
        (KeyCode::Digit6, AaMode::at_half_size(true)),
        (KeyCode::Digit7, AaMode::at_half_size(false)),
    ] {
        if input.is_key_just_pressed(key as u32) {
            *mode = chosen;
        }
    }
}
