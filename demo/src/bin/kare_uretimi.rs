//! # Kare üretimi
//!
//! GPU'nun çizmediği bir kare: çizilen her kare için iki kare gösteriliyor, arayüz ikisinin de
//! üstüne keskin çiziliyor (`Renderer::set_frame_generation`, ayrıntı
//! `gizmo_renderer::frame_generation`). Dikey eşitlemeli (vsync) bir ekranda saniyede 30 kare
//! çizebilen oyun 60 kare gösteriyor. İki yol:
//!
//! * **İleri** (`Mode::Ahead`): çizilen kare hemen, ardından o karedeki hareketin yarısı kadar ileri
//!   kaydırılmış kopyası. Gecikme eklemiyor.
//! * **Ara** (`Mode::Between`): önce bir önceki kareyle çizilen karenin arası, sonra çizilen kare.
//!   Hareket eden şeyin arkasında açılan yeri o yeri gösteren kareden alıyor, daha doğru; ama her
//!   kare ekrana bir yenileme geç çıkıyor.
//!
//! Sahne kamerası kendi kendine ileri geri kayıyor, üstünden kırmızı bir küp karşı yöne geçiyor:
//! üretilen karenin ikisini de doğru yere götürüp götürmediği görülsün diye.
//!
//! ## Ölçülen
//!
//! `a_generated_frame_is_the_scene_half_a_frame_on` (2026-12-13): kamera karede 10 cm kayarken,
//! küp karşı yöne giderken, yarım kare sonraki gerçek sahneye uzaklık — son kareyi yeniden göstermek
//! 29,8, üretilen kare **6,85**. Ara kare: önceki ile çizilen karenin tam ortasındaki gerçek sahneye
//! uzaklık, önceki kare 30,0, ara kare **5,81**; ardından gösterilen kare çizilenin aynısı. Hareket
//! çok küçükken (yarım karede 0,3 piksel) ileri kare ile son kare başa baş: kayan resmin çift doğrusal
//! okuması piksel genişliğindeki deseni biraz yumuşatıyor.
//!
//! ## Bilinen sınırlar
//!
//! * İleri kare son karenin bilemeyeceğini (dönen bir şey, hareket eden bir şeyin arkası) yarım kare
//!   boyunca yanlış gösteriyor — küpün kenarında ince bir iz. Ara kare bunu düzeltiyor, gecikme
//!   pahasına.
//! * Gölge, yansıma ve parçacıklar G-buffer'ın hareketiyle kaymıyor: üretilen karede yüzeyle gidiyor.
//! * Ekran dikey eşitlemeyle sunmuyorsa üretilen kare hemen ardından gelir ve görülmez: o zaman hiç
//!   üretilmiyor (oyun `FrameLimit::vsync`'i kapatırsa kare üretimi de durur).
//! * Dikey eşitlemede çizilen kareler en fazla ekranın yarı hızında geliyor: tam hızda çizebilen bir oyun
//!   kazanmıyor, bekleyişi uzuyor. Yavaş GPU'lar için.
//! * Tarayıcı ve telefon yolu (G-buffer yok) üretmiyor; bölünmüş ekran da.
//!
//! ## Kontroller
//!   * **G** kare üretimi: kapalı → ileri → ara (başlangıçta ileri; `GIZMO_FG=0` kapalı, `ara` ara
//!     başlatır)
//!   * **Boşluk** kamerayı durdur / sürdür

use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::frame_generation::Mode;
use gizmo::simple::{SimpleAppExt, SimpleSceneState};

/// Kare üretimi açık mı, kamera kayıyor mu, ve çizilen kareleri sayan saat.
#[derive(Clone)]
struct Demo {
    generation: Option<Mode>,
    moving: bool,
    clock: f32,
    /// Son saniyede çizilen kare sayısı ve sayılmakta olan saniye.
    drawn_per_second: u32,
    counting: (f32, u32),
}
gizmo::core::impl_component!(Demo);

/// Kırmızı küpü işaretler.
#[derive(Clone)]
struct Crosser;
gizmo::core::impl_component!(Crosser);

fn main() {
    App::<SimpleSceneState>::new("Gizmo Engine - Kare üretimi", 1280, 720)
        .with_simple_scene(|scene, state| {
            let device = &scene.renderer.device;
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
                Transform::new(Vec3::new(0.0, 0.0, -20.0)),
                GlobalTransform::default(),
                AssetManager::create_plane(device, 80.0),
                Material::new(checker).with_pbr(Vec4::ONE, 0.9, 0.0),
                MeshRenderer::new(),
            ));
            // Sıra sıra direkler: kayan kamerada kenarı keskin, ince şeyler.
            let cube = AssetManager::create_cube(device);
            for i in -20..20 {
                for row in 0..3 {
                    scene.world.spawn_bundle((
                        Transform::new(Vec3::new(i as f32 * 1.5, 1.0, -6.0 - row as f32 * 6.0))
                            .with_scale(Vec3::new(0.1, 1.0, 0.1)),
                        GlobalTransform::default(),
                        cube.clone(),
                        Material::new(white.clone()).with_pbr(
                            Vec4::new(0.9, 0.9, 0.9, 1.0),
                            0.4,
                            0.0,
                        ),
                        MeshRenderer::new(),
                    ));
                }
            }
            scene.world.spawn_bundle((
                Transform::new(Vec3::new(0.0, 0.6, -4.0)).with_scale(Vec3::splat(0.6)),
                GlobalTransform::default(),
                cube,
                Material::new(white).with_pbr(Vec4::new(0.9, 0.1, 0.05, 1.0), 0.6, 0.0),
                MeshRenderer::new(),
                Crosser,
            ));
            scene.world.spawn_bundle(DirectionalLightBundle {
                rotation: Quat::from_rotation_y(0.4) * Quat::from_rotation_x(-0.7),
                intensity: 3.0,
                ..Default::default()
            });
            scene.spawn_camera(state, Vec3::new(0.0, 3.0, 4.0), Vec3::new(0.0, 0.5, -10.0));
            scene.world.insert_resource(Demo {
                generation: match std::env::var("GIZMO_FG").as_deref() {
                    Ok("0") => None,
                    Ok("ara") => Some(Mode::Between),
                    _ => Some(Mode::Ahead),
                },
                moving: true,
                clock: 0.0,
                drawn_per_second: 0,
                counting: (0.0, 0),
            });
        })
        // The simple scene writes its own camera pose onto the camera every frame: the pan is set on that
        // pose, before it is written.
        .replace_update(|world, state, dt, input| {
            update(world, state, dt, input);
            gizmo::simple::simple_scene_update(world, state, dt, input);
        })
        .set_render_stage(RenderWorld::new().with_settings(|game, renderer| {
            if let Some(demo) = game.get_resource::<Demo>() {
                renderer.set_frame_generation(demo.generation);
            }
        }))
        .set_ui(|world, _state, ctx| {
            let Some(demo) = world.get_resource::<Demo>() else {
                return;
            };
            gizmo::egui::Area::new("kare".into())
                .anchor(gizmo::egui::Align2::LEFT_TOP, [12.0, 12.0])
                .show(ctx, |ui| {
                    gizmo::egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.heading("Kare üretimi");
                        ui.label(format!(
                            "{} · çizilen {} kare/s{}",
                            match demo.generation {
                                None => "kapalı",
                                Some(Mode::Ahead) => "ileri",
                                Some(Mode::Between) => "ara",
                            },
                            demo.drawn_per_second,
                            if demo.generation.is_some() {
                                format!(", gösterilen ~{}", demo.drawn_per_second * 2)
                            } else {
                                String::new()
                            }
                        ));
                        ui.separator();
                        ui.label("G kapalı / ileri / ara · Boşluk kamerayı durdur");
                    });
                });
        })
        .run()
        .expect("uygulama çalıştırılamadı");
}

/// Tuşlar, kameranın ve küpün kayışı, çizilen karelerin sayısı.
fn update(world: &mut World, state: &mut SimpleSceneState, dt: f32, input: &Input) {
    use gizmo::winit::keyboard::KeyCode;
    let x = {
        let Some(mut demo) = world.get_resource_mut::<Demo>() else {
            return;
        };
        if input.is_key_just_pressed(KeyCode::KeyG as u32) {
            demo.generation = match demo.generation {
                None => Some(Mode::Ahead),
                Some(Mode::Ahead) => Some(Mode::Between),
                Some(Mode::Between) => None,
            };
        }
        if input.is_key_just_pressed(KeyCode::Space as u32) {
            demo.moving = !demo.moving;
        }
        demo.counting.0 += dt;
        demo.counting.1 += 1;
        if demo.counting.0 >= 1.0 {
            demo.drawn_per_second = demo.counting.1;
            demo.counting = (0.0, 0);
        }
        if demo.moving {
            demo.clock += dt;
        }
        // Saniyede 4 m'ye varan, ileri geri bir kayış.
        10.0 * (demo.clock * 0.4).sin()
    };
    state.camera_pos.x = x;
    for (mut transform, _) in world.query_mut::<(&mut Transform, &Crosser)>().iter_mut() {
        transform.position.x = -1.5 * x;
    }
}
