//! CCD (Sürekli Çarpışma Tespiti) ANALİTİK MERDİVENİ — tünellemeyi en basitten
//! en karmaşığa kapalı-form oracle'larla sınar, tamamı ECS yolundan
//! (`physics_step_system`). Mevcut CCD testleri (`tests/ccd.rs`, `world/tests.rs`)
//! HAM `PhysicsWorld` API'sini sürer; bu merdiven ise ECS gather→sync(*rb)→step
//! zincirinin uçtan uca çalıştığının yürütülebilir kanıtıdır.
//!
//! What holds a fast dynamic body here is its speculative contact. Until 2026-11-25 a backstop also
//! swept every CCD body's centre against each collider's bounding box, kept for when GJK's distance
//! degenerated against a thin wall; that distance is exact now, every rung below holds without the
//! backstop, and the box stopped balls in mid-air over tilted ramps (`tests/ccd_landings.rs`). Only
//! a kinematic body is still held, at static surfaces (Rung 6).
//!
//! Aritmetik: dahili sabit alt-adım 240 Hz (FIXED_DT=1/240). DT=1/240'ta bir
//! `physics_step_system` çağrısı = tam bir alt-adım. Alt-adım başına yol = v/240.
//! Bir cisim, "yakalama bandı" 2·(duvar_yarı_kalınlık + mermi_yarıçap)'tan hızlı
//! giderse ayrık tespit ONU KAÇIRIR (hiçbir örnek banda düşmez) → tüneller.
//!
//! Rung 1-7 GEÇER (koruma). `ccd_hole_*` rungları BİLİNEN AÇIKLARI belgeler ve
//! `#[ignore]`'dur (CI'yi kırmadan sınırı kilitler; `--ignored` ile çalıştırılır).

use gizmo_core::world::World;
use gizmo_core::Entity;
use gizmo_math::Vec3;
use gizmo_physics_core::components::{CombineMode, PhysicsMaterial};
use gizmo_physics_core::{Collider, Transform};
use gizmo_physics_rigid::components::{RigidBody, Velocity};
use gizmo_physics_rigid::system::physics_step_system;
use gizmo_physics_rigid::world::PhysicsWorld;

const DT: f32 = 1.0 / 240.0;

// ── yardımcılar ──────────────────────────────────────────────────────────────

/// Yerçekimsiz sahne → temiz 1-B tünelleme aritmetiği.
fn scene() -> World {
    let mut w = World::new();
    w.insert_resource(PhysicsWorld::new().with_gravity(Vec3::ZERO));
    w
}

/// e=0: yakalanan mermi zıplamadan yerinde park etsin (sekme testi değil).
fn sticky() -> PhysicsMaterial {
    PhysicsMaterial {
        restitution: 0.0,
        static_friction: 0.0,
        dynamic_friction: 0.0,
        restitution_combine: CombineMode::Min,
        ..Default::default()
    }
}

/// x=cx merkezli, yarı-kalınlığı half_thick olan statik duvar (ön yüz x=cx-half_thick).
///
/// Yapışkan (`sticky`), mermiler gibi: bu dosya cismin NEREDE DURDUĞUNU soruyor. Varsayılan
/// malzemenin sekme kipi `Max` ve `Min`'e üstün geliyor, yani yapışkan bir mermi varsayılan bir
/// duvardan 0,3 ile seker — 2026-11-15'ten beri CCD'li bir cisim de (öncesinde CCD sekmeyi
/// siliyordu ve bu testler o hatanın üstünde duruyordu).
fn wall(world: &mut World, cx: f32, half_thick: f32) -> u32 {
    let e = world.spawn();
    world.add_component(e, Transform::new(Vec3::new(cx, 0.0, 0.0)));
    world.add_component(e, RigidBody::new_static());
    world.add_component(e, Velocity::default());
    world.add_component(
        e,
        Collider::box_collider(Vec3::new(half_thick, 5.0, 5.0)).with_material(sticky()),
    );
    e.id()
}

/// +x yönünde `speed` ile giden dinamik küre mermi. `ccd` bayrağı doğrudan set edilir.
fn bullet(world: &mut World, x0: f32, speed: f32, r: f32, ccd: bool) -> Entity {
    let mut rb = RigidBody::new(1.0, false); // yerçekimi yok
    rb.linear_damping = 0.0;
    rb.ccd_enabled = ccd;
    rb.wake_up();
    let e = world.spawn();
    world.add_component(e, Transform::new(Vec3::new(x0, 0.0, 0.0)));
    world.add_component(e, rb);
    world.add_component(e, Velocity::new(Vec3::new(speed, 0.0, 0.0)));
    world.add_component(e, Collider::sphere(r).with_material(sticky()));
    e
}

/// Küre yerine kutu mermi (GJK'nın ince-en-boy oranında bozulduğu hâli sınamak için).
fn box_bullet(world: &mut World, x0: f32, speed: f32, r: f32, ccd: bool) -> Entity {
    let mut rb = RigidBody::new(1.0, false);
    rb.linear_damping = 0.0;
    rb.ccd_enabled = ccd;
    rb.wake_up();
    let e = world.spawn();
    world.add_component(e, Transform::new(Vec3::new(x0, 0.0, 0.0)));
    world.add_component(e, rb);
    world.add_component(e, Velocity::new(Vec3::new(speed, 0.0, 0.0)));
    world.add_component(
        e,
        Collider::box_collider(Vec3::splat(r)).with_material(sticky()),
    );
    e
}

/// `steps` alt-adım sür; (tepe_x, son_x, son_vx) döndür. Tepe, the position `physics_step_system`
/// leaves the body at — after the kinematic hold, not mid-integration.
fn run(world: &World, id: Entity, steps: usize) -> (f32, f32, f32) {
    let mut peak = f32::MIN;
    for _ in 0..steps {
        physics_step_system(world, DT);
        let x = world.query::<&Transform>().get(id).unwrap().position.x;
        peak = peak.max(x);
    }
    let fx = world.query::<&Transform>().get(id).unwrap().position.x;
    let fv = world
        .query::<&Velocity>()
        .get(id)
        .map(|v| v.linear.x)
        .unwrap_or(0.0);
    (peak, fx, fv)
}

// ═══════════════════════════════════════════════════════════════════════════
// Rung 1 — NEGATİF KONTROL: yavaş cisim, kalın duvar, CCD YOK → ayrık durdurur.
// ═══════════════════════════════════════════════════════════════════════════
#[test]
fn ccd_r1_slow_body_stops_at_thick_wall_without_ccd() {
    let mut w = scene();
    wall(&mut w, 0.0, 0.5); // ön yüz x=-0.5
    let b = bullet(&mut w, -3.0, 3.0, 0.1, false); // yavaş (0.0125 m/alt-adım), ccd yok
    let (peak, fx, fv) = run(&w, b, 480);
    // Ayrık tespit yavaş cismi yakalar: geçmez, duvara girmez, durur. (Kesin dinlenme
    // konumu YERÇEKİMSİZ yatay çarpışmada belirsizdir — e=0 hız sıfırlanınca soft-step
    // geri-kazanımı küçük bir geri hızla cismi yüzeyden uzaklaştırır, geri çeken kuvvet
    // yok → birkaç dm geride uyur. Bu ayrık davranış; merdivenin konusu değil.)
    assert!(
        peak < 0.0,
        "yavaş cisim duvar merkezini geçmemeli, tepe_x={peak}"
    );
    assert!(fx < -0.5, "duvar ön yüzüne (x=-0.5) girmemeli, fx={fx}");
    // Geri-kayma sınırı: tam warm-start (warm_start_factor=1.0, dinlenen-istif blow-up'ını
    // çözen prensipli fix) bu YERÇEKİMSİZ/SÜRTÜNMESİZ senaryodaki soft-step geri-kazanım
    // artefaktını hafifçe büyüttü (~-1.5 → -1.68). Bağlanmış ve sönmeyen bir artefakt (gerçek
    // sahneler yerçekimi/sürtünmeyle sönümler); merdivenin konusu tünelleme, dinlenme kalitesi
    // değil. Sınır -2.0'a genişletildi (hâlâ başlangıca -3.0 savrulmayı yakalar).
    assert!(
        fx > -2.0,
        "duvarın makul yakınında durmalı (savrulmamalı), fx={fx}"
    );
    // İleri hareketi kesilmeli — Rung 2'deki tünelleyen +2400 ile keskin karşıtlık.
    // (Küçük geri kayma ~0.3 m/s soft-step geri-kazanım artefaktıdır; yerçekimi/sürtünme
    //  olmadığı için sönmez. Merdivenin konusu tünelleme, dinlenme kalitesi değil.)
    assert!(
        fv < 0.5,
        "duvar merminin ileri hareketini durdurmalı, vx={fv}"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// Rung 2 — hızlı cisim, ince duvar, CCD YOK → artık TÜNELLEMEZ.
// Bu basamak 2026-11-24'e kadar tünellemeyi KANITLIYORDU (tepe_x > 1). Bir alt adımda iki
// cismin en küçük yarı boylarının toplamının yarısından fazla yaklaşan çift artık CCD'li gibi
// spekülatif temas alıyor (`pipeline::closes_fast`), yani aynı geometri duvarın önünde duruyor.
// ═══════════════════════════════════════════════════════════════════════════
#[test]
fn ccd_r2_a_fast_body_without_ccd_does_not_tunnel_a_thin_wall() {
    let mut w = scene();
    wall(&mut w, 0.0, 0.02); // ince: yakalama bandı 2·(0.02+0.05)=0.14 m
    let b = bullet(&mut w, -5.0, 2400.0, 0.05, false); // 10 m/alt-adım ≫ 0.14
    let (peak, _, _) = run(&w, b, 30);
    assert!(
        peak < 0.0,
        "CCD'siz mach cisim de duvar merkezinden önce durmalı, tepe_x={peak}"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// Rung 3 — ASIL ÖNLEME: aynı geometri, CCD AÇIK → geçmez (ECS yolu kanıtı).
// ═══════════════════════════════════════════════════════════════════════════
#[test]
fn ccd_r3_ccd_prevents_thin_wall_tunnel() {
    let mut w = scene();
    wall(&mut w, 0.0, 0.02);
    let b = bullet(&mut w, -5.0, 2400.0, 0.05, true); // CCD AÇIK
    let (peak, fx, fv) = run(&w, b, 240);
    assert!(
        peak < 0.0,
        "CCD cismi duvar merkezinden önce durdurmalı, tepe_x={peak}"
    );
    assert!(
        fx < 0.0 && fx > -0.6,
        "ön yüzün hemen kısasında dinlenmeli, fx={fx}"
    );
    assert!(fv.abs() < 2.0, "~dinlenmeye yavaşlamalı, vx={fv}");
}

// ═══════════════════════════════════════════════════════════════════════════
// Rung 4 — HIZ TARAMASI: ayrığın çuvalladığı yerde CCD tutar.
// ═══════════════════════════════════════════════════════════════════════════
#[test]
fn ccd_r4_speed_sweep_ccd_holds_where_discrete_fails() {
    let r = 0.05;
    let half = 0.02;
    let band = 2.0 * (half + r); // 0.14
    for &speed in &[300.0_f32, 1200.0, 3000.0] {
        let d = speed / 240.0;
        assert!(
            d > band,
            "test öncülü: {speed} m/s ayrığı aşmalı (d={d} > bant={band})"
        );

        // CCD KAPALI → artık o da tutar (hızlı yaklaşan çift kendiliğinden temas alıyor, `closes_fast`)
        let mut w = scene();
        wall(&mut w, 0.0, half);
        let off = bullet(&mut w, -5.0, speed, r, false);
        let (peak_off, _, _) = run(&w, off, 20);
        assert!(
            peak_off < half,
            "CCD'siz {speed} m/s de tutmalı, tepe={peak_off}"
        );

        // CCD AÇIK → tutar
        let mut w2 = scene();
        wall(&mut w2, 0.0, half);
        let on = bullet(&mut w2, -5.0, speed, r, true);
        let (peak_on, _, _) = run(&w2, on, 240);
        assert!(peak_on < half, "CCD {speed} m/s'te tutmalı, tepe={peak_on}");
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// Rung 5 — ŞEKİL/KALINLIK MATRİSİ: küre & kutu × ince & kalın, CCD açık.
// ═══════════════════════════════════════════════════════════════════════════
#[test]
fn ccd_r5_shape_thickness_matrix_ccd_holds() {
    for &half in &[0.02_f32, 0.5] {
        // küre mermi
        let mut w = scene();
        wall(&mut w, 0.0, half);
        let s = bullet(&mut w, -5.0, 1500.0, 0.05, true);
        let (peak, fx, _) = run(&w, s, 240);
        assert!(peak < half, "küre CCD tutmalı (half={half}), tepe={peak}");
        assert!(
            fx < 0.0,
            "küre yakın tarafta dinlenmeli (half={half}), fx={fx}"
        );

        // A box bullet: on a thin wall GJK's distance once degenerated and only the backstop held
        // it; the speculative contact does, now that the distance is exact.
        let mut w2 = scene();
        wall(&mut w2, 0.0, half);
        let bx = box_bullet(&mut w2, -5.0, 1500.0, 0.05, true);
        let (peak2, _, _) = run(&w2, bx, 240);
        assert!(
            peak2 < 0.0,
            "kutu CCD merkezi geçmemeli (half={half}), tepe={peak2}"
        );
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// Rung 6 — A KINEMATIC CCD body (new_kinematic turns CCD on), which no impulse stops, is held at
// a static wall by its speculative contact (`PhysicsWorld::kinematic_ccd_step`). It went through
// the wall before kinematic bodies were held at all.
// ═══════════════════════════════════════════════════════════════════════════
#[test]
fn ccd_r6_kinematic_fast_body_does_not_tunnel() {
    let mut w = scene();
    wall(&mut w, 0.0, 0.02);
    let mut rb = RigidBody::new_kinematic(); // ccd_enabled = true
    rb.wake_up();
    let e = w.spawn();
    w.add_component(e, Transform::new(Vec3::new(-5.0, 0.0, 0.0)));
    w.add_component(e, rb);
    w.add_component(e, Velocity::new(Vec3::new(1200.0, 0.0, 0.0)));
    w.add_component(e, Collider::sphere(0.05).with_material(sticky()));
    let (peak, _, _) = run(&w, e, 240);
    assert!(
        peak < 0.0,
        "kinematik CCD cismi tünellememeli, tepe_x={peak}"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// Rung 7 — A SLEEPING TARGET. The bullet stops on the near side, by its speculative contact,
// which also gives the plate its momentum (the backstop that used to hold it did not).
// ═══════════════════════════════════════════════════════════════════════════
#[test]
fn ccd_r7_fast_body_vs_sleeping_target_does_not_tunnel() {
    let mut w = scene();
    let mut orb = RigidBody::new(1.0e6, false);
    orb.is_sleeping = true;
    let o = w.spawn();
    w.add_component(o, Transform::new(Vec3::ZERO));
    w.add_component(o, orb);
    w.add_component(o, Velocity::default());
    w.add_component(o, Collider::box_collider(Vec3::new(0.02, 5.0, 5.0)));

    let b = bullet(&mut w, -5.0, 2400.0, 0.05, true);
    let (peak, _, _) = run(&w, b, 120);
    assert!(
        peak < 0.0,
        "mermi uyuyan engelle yakalanmalı, tepe_x={peak}"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// BİLİNEN AÇIKLAR — yürütülebilir belgeler. #[ignore]: CI'yi kırmaz,
// `cargo test -- --ignored` ile sınır doğrulanır. Assert'ler İSTENEN sözleşmedir.
// ═══════════════════════════════════════════════════════════════════════════

// ═══════════════════════════════════════════════════════════════════════════
// Rung 8 — UYANIK DİNAMİK HEDEF. Rung 7'nin birebir aynısı, plaka UYANIK.
//
// Once an #[ignore]d "hole": the backstop that then held fast bodies skipped awake dynamic
// targets, and the bullet tunnelled. The speculative contact holds it, as for any target.
// ═══════════════════════════════════════════════════════════════════════════
#[test]
fn ccd_r8_fast_body_vs_dynamic_awake_thin_plate_does_not_tunnel() {
    let mut w = scene();
    let mut orb = RigidBody::new(1.0e6, false);
    orb.wake_up();
    let o = w.spawn();
    w.add_component(o, Transform::new(Vec3::ZERO));
    w.add_component(o, orb);
    w.add_component(o, Velocity::default());
    w.add_component(o, Collider::box_collider(Vec3::new(0.05, 5.0, 5.0)));

    let b = bullet(&mut w, -8.0, 2336.0, 0.0995, true);
    let (peak, _, _) = run(&w, b, 120);
    assert!(
        peak < 0.05,
        "uyanık dinamik plakadan geçmemeli, tepe_x={peak}"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// Rung 9 — DÖNEN İNCE CİSİM temas üretir.
//
// Bu, eski `ccd_hole_fast_spinning_thin_body` #[ignore]'unun yerine geçiyor.
// O açık ÖLÇÜMLE DOĞRULANMADI; hem senaryosu hem iddiası hatalıydı:
//
//  1) SENARYO BOZUKTU. Yassı kutu merkezi x=-1.0, x-yarı-uzanımı 1.0 → köşesi
//     t=0'da duvara (x=0) ZATEN değiyordu. İlk karede temas impulsu yiyip
//     savruluyor (ω 200→194), sonra 60 kare boyunca duvara BİR DAHA değmiyordu
//     (ölçüm: 0/60 örtüşme, AABB duvardan uzaklaşıyor). "Dönen kenar duvarı
//     süpürür ama temas üretilmez" diyordu; kenar duvarı hiç süpürmüyordu.
//     Assertion'ı da yoktu → #[ignore] kalksa hata dururken YEŞİL geçerdi.
//
//  2) İDDİA DA TUTMADI. Temiz başlayan senaryolarda ayrık narrowphase temasları
//     yakalıyor:
//       * plaka y=0.9,   ω=200 rad/s (47.7°/substep), pencere 118° → ω 200→117
//       * plaka y=0.985, ω=600 rad/s (143°/substep),  pencere  65° → ω 600→544
//     Uzun bir çubukta penetrasyon penceresi substep yayından dar olmuyor: süpüren
//     uç değil, gövdenin tamamı.
//
// KENDİ ARA BULGUM DA YANLIŞTI, kayda geçiyor: bir ara "ECS yolu hiç temas
// üretmiyor" ölçtüm. Artefakttı — o denemede `sticky()` (sürtünme = 0) ve yarı
// süre kullanmıştım. Dönen bir cismi yavaşlatan TEĞETSEL impulstur. Sürtünmeli
// malzeme ve 2 saniyeyle ECS yolu ω'yı 117.487'ye düşürüyor: doğrudan
// `PhysicsWorld::step` ölçümüyle BİREBİR aynı. İki yol ayrışmıyor.
//
// DİKKAT — bu dönme CCD'si VAR demek DEĞİL. `speculative_contact` hâlâ yalnız
// öteleme (gjk/simplex.rs). Yeterince uç bir konfigürasyon muhtemelen hâlâ
// tünelller; kurulamadı, o kadar. Belgelenen açık ise yanlıştı.
// ═══════════════════════════════════════════════════════════════════════════
#[test]
fn ccd_r9_spinning_thin_body_generates_contacts() {
    const PLATE_Y: f32 = 0.9;

    let mut w = World::new();
    w.insert_resource(PhysicsWorld::new().with_gravity(Vec3::ZERO));

    // Geniş ince yatay plaka. Çubuk t=0'da x boyunca yattığı için DEĞMİYOR —
    // eski senaryonun aksine temas hâlinde başlamıyoruz.
    let plate = w.spawn();
    let mut pr = RigidBody::new_static();
    pr.wake_up();
    w.add_component(plate, Transform::new(Vec3::new(0.0, PLATE_Y, 0.0)));
    w.add_component(plate, pr);
    w.add_component(plate, Velocity::default());
    w.add_component(plate, Collider::box_collider(Vec3::new(5.0, 0.02, 5.0)));

    let rod = w.spawn();
    let mut rb = RigidBody::new(1.0, false);
    rb.linear_damping = 0.0;
    rb.angular_damping = 0.0; // temas hiç olmazsa ω tam 200'de kalır → ayırt edici oracle
    rb.ccd_enabled = true;
    rb.use_gravity = false; // düşüş temasla karışmasın
    rb.calculate_box_inertia(2.0, 0.04, 0.04);
    rb.wake_up();
    w.add_component(rod, Transform::new(Vec3::ZERO));
    w.add_component(rod, rb);
    let mut v = Velocity::new(Vec3::ZERO);
    v.angular = Vec3::new(0.0, 0.0, 200.0);
    w.add_component(rod, v);
    // Varsayılan (sürtünmeli) malzeme — `sticky()` sürtünmesizdir ve dönen bir cisme
    // teğetsel impuls uygulamaz, yani hiçbir şey ölçmez.
    w.add_component(rod, Collider::box_collider(Vec3::new(1.0, 0.02, 0.02)));

    for _ in 0..480 {
        physics_step_system(&w, DT); // DT = 1/240 → 2 saniye
    }

    let omega = w
        .query::<&Velocity>()
        .get(rod)
        .expect("rod keeps its Velocity")
        .angular
        .z;

    assert!(
        omega.abs() < 190.0,
        "dönen çubuk plakayla temas edip açısal momentum kaybetmeli; ω={omega} \
         (başlangıç 200, angular_damping=0 → hiç temas üretilmemiş demektir)"
    );
    // Ve temas çözücüsü açısal enerji POMPALAMAMALI.
    assert!(
        omega.abs() <= 200.0 + 1e-3,
        "temas çözücüsü açısal enerji pompaladı: ω={omega} > 200"
    );
}
