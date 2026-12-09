//! Property-based tests for the narrow-phase collision detection.
//!
//! Faz 1.2 — bunlar tekil örnek (`#[test]`) yerine RASTGELE girdi uzayını
//! tarayan değişmez (invariant) testleridir. Amaç: GJK/SAT yollarının
//! matematiksel kontratlarını (simetri, birim-normal, penetrasyon işareti,
//! NaN üretmeme) binlerce kombinasyonda doğrulamak. Bir invariant kırılırsa
//! proptest girdiyi otomatik küçültüp (shrink) minimal karşı-örneği verir.

use gizmo_math::{Quat, Vec3};
use gizmo_physics_core::components::{BoxShape, CapsuleShape, ColliderShape, SphereShape};
use gizmo_physics_core::NarrowPhase;
use proptest::prelude::*;

/// Sınırlı bir küp içinde rastgele konum.
fn arb_pos(extent: f32) -> impl Strategy<Value = Vec3> {
    (-extent..extent, -extent..extent, -extent..extent).prop_map(|(x, y, z)| Vec3::new(x, y, z))
}

/// Birim quaternion (rastgele eksen + açı). Dejenere ekseni Y'ye sabitler.
fn arb_quat() -> impl Strategy<Value = Quat> {
    (
        -1.0f32..1.0,
        -1.0f32..1.0,
        -1.0f32..1.0,
        0.0f32..std::f32::consts::TAU,
    )
        .prop_map(|(x, y, z, angle)| {
            let axis = Vec3::new(x, y, z);
            let axis = if axis.length_squared() < 1e-6 {
                Vec3::Y
            } else {
                axis.normalize()
            };
            Quat::from_axis_angle(axis, angle)
        })
}

fn arb_half_extents() -> impl Strategy<Value = Vec3> {
    (0.2f32..3.0, 0.2f32..3.0, 0.2f32..3.0).prop_map(|(x, y, z)| Vec3::new(x, y, z))
}

fn is_finite_vec(v: Vec3) -> bool {
    v.x.is_finite() && v.y.is_finite() && v.z.is_finite()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// `sphere_sphere` analitik gerçeğe uymalı: net ayrık ise temas yok,
    /// net örtüşük ise temas + doğru penetrasyon + A→B birim normal.
    #[test]
    fn sphere_sphere_matches_analytic(
        pos_a in arb_pos(5.0),
        pos_b in arb_pos(5.0),
        r_a in 0.1f32..3.0,
        r_b in 0.1f32..3.0,
    ) {
        let dist = (pos_b - pos_a).length();
        let rsum = r_a + r_b;
        let contact = NarrowPhase::sphere_sphere(pos_a, r_a, pos_b, r_b);

        // Sınır bandını (±0.01) hariç tutarak boundary jitter'dan kaçın.
        if dist > rsum + 0.01 {
            prop_assert!(contact.is_none(), "ayrık küreler temas üretti (dist={dist}, rsum={rsum})");
        } else if dist < rsum - 0.01 && dist > 0.05 {
            let c = contact.expect("örtüşen küreler temas üretmeli");
            prop_assert!(c.penetration.is_finite() && c.penetration > 0.0);
            prop_assert!((c.penetration - (rsum - dist)).abs() < 1e-3,
                "penetrasyon yanlış: {} beklenen {}", c.penetration, rsum - dist);
            // Normal birim ve A→B yönünde.
            prop_assert!((c.normal.length() - 1.0).abs() < 1e-4, "normal birim değil: {}", c.normal.length());
            let expected_n = (pos_b - pos_a).normalize();
            prop_assert!(c.normal.dot(expected_n) > 0.999, "normal A→B yönünde değil");
        }
    }

    /// Çarpışma VARLIĞI ve temas NORMALİ argüman sırasından bağımsız olmalı:
    /// A,B çarpışıyorsa B,A da çarpışır ve normal ters yöne döner.
    ///
    /// NOT: per-contact penetrasyon büyüklüğü kasıtlı olarak iddia EDİLMEZ.
    /// SAT'ın `min_pen`'i (MTV) simetriktir, ama `test_collision` face-clipping
    /// manifold'undan en derin contact NOKTASINI döndürür; o noktanın derinliği
    /// referans-yüz seçimine (= argüman sırasına) bağlı olduğundan simetrik
    /// değildir. Bu bir bug değil, yüz-clip kontak üretiminin doğasıdır.
    #[test]
    fn box_box_collision_is_symmetric(
        pos_a in arb_pos(3.0),
        rot_a in arb_quat(),
        half_a in arb_half_extents(),
        pos_b in arb_pos(3.0),
        rot_b in arb_quat(),
        half_b in arb_half_extents(),
    ) {
        let shape_a = ColliderShape::Box(BoxShape { half_extents: half_a });
        let shape_b = ColliderShape::Box(BoxShape { half_extents: half_b });

        let ab = NarrowPhase::test_collision(&shape_a, pos_a, rot_a, &shape_b, pos_b, rot_b);
        let ba = NarrowPhase::test_collision(&shape_b, pos_b, rot_b, &shape_a, pos_a, rot_a);

        prop_assert_eq!(ab.is_some(), ba.is_some(),
            "çarpışma varlığı simetrik değil: ab={} ba={}", ab.is_some(), ba.is_some());

        if let (Some(ca), Some(cb)) = (ab, ba) {
            // Her iki yön de geçerli (sonlu, pozitif) temas vermeli.
            prop_assert!(ca.penetration.is_finite() && ca.penetration > 0.0);
            prop_assert!(cb.penetration.is_finite() && cb.penetration > 0.0);
            // Normaller kabaca zıt yönlü (aynı yöne BAKMAMALI).
            prop_assert!(ca.normal.dot(cb.normal) < 0.5,
                "normaller zıt değil: dot={}", ca.normal.dot(cb.normal));
        }
    }

    /// Whatever the pair of shapes, their poses and turns, a manifold's fields are finite, its
    /// normals unit, its deepest point touching, and no point of it further in front of the other
    /// shape than the speculative margin a patch carries a point about to touch out to (1 cm).
    /// Catches the degenerate paths that make NaN or Inf.
    #[test]
    fn contacts_never_nan(
        kind_a in 0u8..3,
        kind_b in 0u8..3,
        pos_a in arb_pos(4.0),
        rot_a in arb_quat(),
        pos_b in arb_pos(4.0),
        rot_b in arb_quat(),
        s in 0.2f32..2.5,
    ) {
        let mk = |k: u8| -> ColliderShape {
            match k {
                0 => ColliderShape::Sphere(SphereShape { radius: s }),
                1 => ColliderShape::Box(BoxShape { half_extents: Vec3::splat(s) }),
                _ => ColliderShape::Capsule(CapsuleShape { radius: s * 0.5, half_height: s }),
            }
        };
        let shape_a = mk(kind_a);
        let shape_b = mk(kind_b);

        let manifold = NarrowPhase::test_collision_manifold(&shape_a, pos_a, rot_a, &shape_b, pos_b, rot_b);
        if let Some(deepest) = manifold.iter().map(|c| c.penetration).reduce(f32::max) {
            prop_assert!(deepest >= -1e-3, "a manifold with nothing touching: deepest {deepest}");
        }
        for c in manifold {
            prop_assert!(is_finite_vec(c.normal), "normal NaN/Inf: {:?}", c.normal);
            prop_assert!(is_finite_vec(c.point), "temas noktası NaN/Inf: {:?}", c.point);
            prop_assert!(c.penetration.is_finite(), "penetrasyon NaN/Inf: {}", c.penetration);
            prop_assert!(c.penetration >= -0.01 - 1e-4, "a point further out than the speculative margin: {}", c.penetration);
            let nlen = c.normal.length();
            prop_assert!((nlen - 1.0).abs() < 0.05, "normal birim değil: {nlen}");
        }
    }

    /// Aynı konum + rotasyonda iki özdeş kutu derin örtüşür → temas + pozitif
    /// penetrasyon dönmeli (self-intersection sağlık kontrolü).
    #[test]
    fn coincident_boxes_overlap(
        pos in arb_pos(3.0),
        rot in arb_quat(),
        half in arb_half_extents(),
    ) {
        let shape = ColliderShape::Box(BoxShape { half_extents: half });
        let contact = NarrowPhase::test_collision(&shape, pos, rot, &shape, pos, rot);
        let c = contact.expect("çakışık özdeş kutular temas üretmeli");
        prop_assert!(c.penetration > 0.0, "penetrasyon pozitif değil: {}", c.penetration);
        prop_assert!(is_finite_vec(c.normal) && (c.normal.length() - 1.0).abs() < 0.05);
    }
}

/// The counterexample CI's proptest run found on 2026-11-10 (`box_box_collision_is_symmetric`): two
/// boxes overlapping deeply, whose contact one way round came back without a positive penetration.
/// Kept as a plain test so it runs on every machine, whatever seeds proptest draws.
#[test]
fn box_box_deep_overlap_found_by_proptest() {
    let pos_a = Vec3::new(0.19378246, 2.8377733, 1.0837457);
    let rot_a = Quat::from_xyzw(0.07685717, 0.4427529, 0.38805622, -0.8046585);
    let half_a = Vec3::new(1.7033052, 1.9996243, 2.5774977);
    let pos_b = Vec3::new(1.0388844, 1.7975655, 0.59607244);
    let rot_b = Quat::from_xyzw(0.27560723, 0.4572, 0.2550628, 0.8061959);
    let half_b = Vec3::new(2.675617, 1.6040545, 0.73713976);
    let shape_a = ColliderShape::Box(BoxShape {
        half_extents: half_a,
    });
    let shape_b = ColliderShape::Box(BoxShape {
        half_extents: half_b,
    });
    let ab = NarrowPhase::test_collision(&shape_a, pos_a, rot_a, &shape_b, pos_b, rot_b);
    let ba = NarrowPhase::test_collision(&shape_b, pos_b, rot_b, &shape_a, pos_a, rot_a);
    let (ca, cb) = (
        ab.expect("A against B touches"),
        ba.expect("B against A touches"),
    );
    assert!(
        ca.penetration.is_finite() && ca.penetration > 0.0,
        "A against B: penetration {}",
        ca.penetration
    );
    assert!(
        cb.penetration.is_finite() && cb.penetration > 0.0,
        "B against A: penetration {}",
        cb.penetration
    );
    assert!(
        ca.normal.dot(cb.normal) < 0.5,
        "the normals do not oppose: {}",
        ca.normal.dot(cb.normal)
    );
}
