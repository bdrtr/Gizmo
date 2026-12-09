//! # Canlı veri — oyun açıkken değişen ayar dosyası
//!
//! Ortadaki küpün rengi, boyu ve dönüş hızı bir RON dosyasından geliyor (`demo/assets/canli_veri.ron`).
//! Dosyayı bir editörde değiştirip kaydet: küp oyun kapanmadan değişir. Bozuk bir dosya kaydedersen
//! oyun çökmez, küp son geçerli haliyle kalır ve hata ekranın üstünde yazar; düzeltip kaydedince gider.
//!
//! Bir strateji oyununun denge dosyaları için yazıldı (Sovereignty'nin `data/*.ron`'u): tasarımcı bir
//! birliğin canını değiştirip oyunu yeniden başlatmadan dener.
//!
//! ## Motorda bulunan eksikler (bu demoyu yazarken)
//!
//! - **Oyun verisini çalışırken yeniden yüklemenin yolu yoktu.** `AssetWatcher` vardı ama dokular ve
//!   gölgelendiriciler içindi; bir oyunun kendi dosyaları için hiçbir şey yoktu. **Kapatıldı:**
//!   `gizmo::app::hot_data::HotData<T>` — dosyaları ve oyunun kendi yükleyicisini tutar, dosyalar
//!   değişince yükleyiciyi yeniden çalıştırır; yükleyici reddederse eski değer kalır ve hata
//!   saklanır; yarım yazılmış dosyayı okumaz (değişiklik iki yoklamada aynı kalınca yüklenir).
//!   `poll_resource` bunu kaynak olarak yoklar, kaydeder ve `DataReloaded<T>` olayı gönderir.
//!
//! ## Ortam değişkenleri
//!   * `CANLI_VERI=<yol>` — başka bir dosyayı izle
//!   * `GIZMO_FONT=<yol>` — HUD fontu

use std::path::{Path, PathBuf};

use gizmo::app::hot_data::{poll_resource, HotData, Reload};
use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::components::{Text, TextAnchor};
use gizmo::renderer::text::FontId;
use gizmo::simple::{sync_transforms, HeadlessFrames, SimpleAppExt, SimpleSceneState};

/// Dosyanın şekli.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Kup {
    /// sRGB değil, doğrusal renk: `(kırmızı, yeşil, mavi)`, 0..1.
    renk: (f32, f32, f32),
    /// Kenar, metre.
    boy: f32,
    /// Dönüş hızı, derece/saniye.
    donus: f32,
}

/// Dosyayı okur ve denetler; hata, dosyanın adı ve RON'un yeriyle döner.
fn yukle(paths: &[PathBuf]) -> Result<Kup, String> {
    let path = &paths[0];
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let kup: Kup = ron::from_str(&text).map_err(|e| format!("{}:{}", path.display(), e))?;
    if !(0.1..=10.0).contains(&kup.boy) {
        return Err(format!(
            "{}: boy 0.1–10 m olmalı, {} değil",
            path.display(),
            kup.boy
        ));
    }
    Ok(kup)
}

#[derive(Clone, Copy)]
struct Sahne {
    kup: Entity,
    hata: Entity,
    aci: f32,
}

fn setup(world: &mut World, font: FontId, path: &Path) -> Result<(), String> {
    let data = HotData::load([path], yukle)?;
    let kup = data.get().clone();
    world.insert_resource(data);
    world.spawn_bundle(CameraBundle {
        position: Vec3::new(0.0, 2.0, 6.0),
        pitch: -0.3,
        yaw: -std::f32::consts::FRAC_PI_2,
        primary: true,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::new(Vec3::ZERO)
            .with_rotation(Quat::from_rotation_x(-0.9) * Quat::from_rotation_y(0.5)),
        GlobalTransform::default(),
        DirectionalLight::new(Vec3::ONE, 3.0, LightRole::Sun),
    ));
    let kup_e = world.spawn_bundle((
        Transform::new(Vec3::ZERO).with_scale(Vec3::splat(kup.boy / 2.0)),
        GlobalTransform::default(),
        MeshSource("standard_cube".into()),
        MaterialDesc::new().with_pbr(Vec4::new(kup.renk.0, kup.renk.1, kup.renk.2, 1.0), 0.5, 0.0),
        MeshRenderer::new(),
    ));
    let hata = world.spawn_bundle((Text::pinned(
        "",
        font,
        20.0,
        TextAnchor::TopLeft,
        Vec2::new(16.0, 16.0),
    ),));
    world.insert_resource(Sahne {
        kup: kup_e,
        hata,
        aci: 0.0,
    });
    Ok(())
}

fn update(world: &mut World, _state: &mut SimpleSceneState, dt: f32, _input: &Input) {
    if poll_resource::<Kup>(world, dt) == Some(Reload::Reloaded) {
        // Renk malzemede: yeni değer, yeni malzeme tanımı (bir sonraki karede çizilir).
        let renk = world.get_resource::<HotData<Kup>>().map(|d| d.get().renk);
        let kup = world.get_resource::<Sahne>().map(|s| s.kup);
        if let (Some(r), Some(kup)) = (renk, kup.and_then(|k| world.live(k))) {
            world.add_component(
                kup,
                MaterialDesc::new().with_pbr(Vec4::new(r.0, r.1, r.2, 1.0), 0.5, 0.0),
            );
        }
    }
    let Some((boy, donus, hata)) = world
        .get_resource::<HotData<Kup>>()
        .map(|d| (d.get().boy, d.get().donus, d.error().map(str::to_owned)))
    else {
        return;
    };
    let Some(mut sahne) = world.get_resource::<Sahne>().map(|s| *s) else {
        return;
    };
    sahne.aci += donus.to_radians() * dt;
    if let Some(mut t) = world.query_mut::<&mut Transform>().get_mut(sahne.kup) {
        t.scale = Vec3::splat(boy / 2.0);
        t.rotation = Quat::from_rotation_y(sahne.aci);
    }
    let mesaj = hata.map_or_else(
        || "Dosyayı değiştirip kaydet: küp hemen değişir.".to_string(),
        |h| format!("Dosya reddedildi, eski değerler duruyor:\n{h}"),
    );
    if let Some(mut text) = world.query_mut::<&mut Text>().get_mut(sahne.hata) {
        if text.content != mesaj {
            text.content = mesaj;
        }
    }
    world.insert_resource(sahne);
    sync_transforms(world);
}

/// `--test`: geçici bir dosyayla, pencere açmadan: dosyayı değiştir — küp büyüsün; bozuk yaz — eski
/// boy kalsın, hata yazsın; düzelt — hata gitsin.
fn self_test() -> bool {
    let path = std::env::temp_dir().join(format!("canli_veri_test_{}.ron", std::process::id()));
    let yaz = |text: &str, tick: u64| {
        std::fs::write(&path, text).expect("geçici dosya yazılır");
        // Kaba saat çözünürlüklü dosya sistemlerinde de değişiklik görünsün diye zamanı ileri al.
        let file = std::fs::File::options()
            .write(true)
            .open(&path)
            .expect("açılır");
        file.set_modified(
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(2_000_000 + tick),
        )
        .expect("zaman yazılır");
    };
    yaz("(renk: (0.8, 0.3, 0.2), boy: 1.0, donus: 45)", 0);
    let mut world = World::new();
    if let Err(e) = setup(&mut world, HeadlessFrames::font(), &path) {
        println!("canli_veri --test: ilk yükleme başarısız: {e}");
        return false;
    }
    let mut run = HeadlessFrames::new(world);
    let kosu = |run: &mut HeadlessFrames, saniye: f32| {
        for _ in 0..(saniye * 60.0) as u32 {
            run.frame(1.0 / 60.0, update);
        }
    };
    let boy = |run: &HeadlessFrames| {
        let kup = run
            .world
            .get_resource::<Sahne>()
            .map(|s| s.kup)
            .expect("sahne");
        run.world
            .query::<&Transform>()
            .get(kup)
            .map_or(0.0, |t| t.scale.x * 2.0)
    };
    let hata = |run: &HeadlessFrames| {
        run.world
            .get_resource::<HotData<Kup>>()
            .and_then(|d| d.error().map(str::to_owned))
    };
    let renk = |run: &HeadlessFrames| {
        let kup = run
            .world
            .get_resource::<Sahne>()
            .map(|s| s.kup)
            .expect("sahne");
        run.world
            .query::<&MaterialDesc>()
            .get(kup)
            .map_or(Vec4::ZERO, |m| m.albedo)
    };

    kosu(&mut run, 1.0);
    let ilk = boy(&run);
    yaz("(renk: (0.2, 0.6, 0.9), boy: 2.5, donus: 90)", 1);
    kosu(&mut run, 1.0);
    let buyudu = boy(&run);
    let maviye = renk(&run).distance(Vec4::new(0.2, 0.6, 0.9, 1.0)) < 1e-4;
    yaz("(renk: (0.2, 0.6, 0.9), boy: 2.5, donus: 90", 2); // kapanmayan parantez
    kosu(&mut run, 1.0);
    let bozukta = (boy(&run), hata(&run));
    yaz("(renk: (0.2, 0.6, 0.9), boy: 3.0, donus: 90)", 3);
    kosu(&mut run, 1.0);
    let duzeldi = (boy(&run), hata(&run));
    std::fs::remove_file(&path).ok();

    let ok = (ilk - 1.0).abs() < 1e-4
        && (buyudu - 2.5).abs() < 1e-4
        && maviye
        && (bozukta.0 - 2.5).abs() < 1e-4
        && bozukta.1.is_some()
        && (duzeldi.0 - 3.0).abs() < 1e-4
        && duzeldi.1.is_none();
    println!(
        "canli_veri --test: boy {ilk} → {buyudu}, renk maviye döndü: {maviye}; bozuk dosyada {} (hata: {}); düzelince {} (hata: {}) → {}",
        bozukta.0,
        bozukta.1.is_some(),
        duzeldi.0,
        duzeldi.1.is_some(),
        if ok { "tamam" } else { "BAŞARISIZ" }
    );
    ok
}

fn main() {
    if std::env::args().any(|a| a == "--test") {
        gizmo::simple::run_self_test(self_test);
    }
    let path = std::env::var_os("CANLI_VERI")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/canli_veri.ron"));
    App::<SimpleSceneState>::new("Gizmo Engine - Canlı veri", 1280, 720)
        .with_simple_scene(move |scene, _state| {
            let font = load_font(scene.renderer);
            if let Err(e) = setup(scene.world, font, &path) {
                tracing::error!("{e}");
            }
        })
        .replace_update(update)
        .run()
        .expect("uygulama çalıştırılamadı");
}

fn load_font(renderer: &mut gizmo::renderer::Renderer) -> FontId {
    renderer.load_system_font().unwrap_or_else(|_| {
        renderer
            .load_font(gizmo::renderer::text::synthetic::synthetic_face())
            .expect("sentetik yüz her zaman ayrıştırılır")
    })
}
