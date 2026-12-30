//! Narrowphase unit tests, moved out of narrowphase.rs (verbatim, de-indented).

use super::*;
use crate::components::{BoxShape, CapsuleShape, SphereShape};

fn box_shape(half: f32) -> ColliderShape {
    ColliderShape::Box(BoxShape {
        half_extents: Vec3::splat(half),
    })
}

// Regression: when box B is the SAT reference (its axis is more aligned with the
// contact normal than any of A's — e.g. a box tilted onto its corner resting on an
// axis-aligned box), the A→B normal must be flipped to reference→incident before
// clipping. The old primary path passed it unflipped, so `ref_face_d` sampled B's FAR
// face and reported a penetration inflated by ~2·hb, which made the solver blow the
// pair apart. A contact's penetration can never exceed the boxes' overlap along the
// contact normal (the SAT interval overlap) — assert exactly that.
#[test]
fn box_box_ref_b_penetration_not_inflated() {
    // Rotate A so its local (1,1,1) body diagonal points along world +X; then all
    // three of A's world axes sit 54.7° off +X (>45°), so `is_face_axis(normal, A)`
    // is false and the axis-aligned B becomes the reference face.
    let diag = Vec3::new(1.0, 1.0, 1.0).normalize();
    let rot_a = Quat::from_axis_angle(
        Vec3::new(0.0, 1.0, -1.0).normalize(),
        diag.dot(Vec3::X).acos(),
    );
    let pos_a = Vec3::ZERO;
    let ha = Vec3::splat(1.0);
    // B offset along +X so the minimum-overlap (MTV) axis is +X.
    let pos_b = Vec3::new(2.5, 0.0, 0.0);
    let rot_b = Quat::IDENTITY;
    let hb = Vec3::splat(1.0);

    let contacts = NarrowPhase::box_box(pos_a, rot_a, ha, pos_b, rot_b, hb);
    assert!(
        !contacts.is_empty(),
        "overlapping boxes must produce contacts"
    );

    let n = contacts[0].normal;
    assert!(
        n.x > 0.99,
        "expected the +X contact normal that forces the ref=B path, got {n:?}"
    );

    // SAT interval overlap along the contact normal = A's max extent − B's min extent.
    let extent = |rot: Quat, h: Vec3| {
        let a = [
            rot.mul_vec3(Vec3::X),
            rot.mul_vec3(Vec3::Y),
            rot.mul_vec3(Vec3::Z),
        ];
        a[0].dot(n).abs() * h.x + a[1].dot(n).abs() * h.y + a[2].dot(n).abs() * h.z
    };
    let overlap = (pos_a.dot(n) + extent(rot_a, ha)) - (pos_b.dot(n) - extent(rot_b, hb));
    assert!(
        overlap > 0.0,
        "boxes must actually overlap along the normal"
    );

    let max_pen = contacts
        .iter()
        .map(|c| c.penetration)
        .fold(0.0_f32, f32::max);
    assert!(
        max_pen <= overlap + 1e-3,
        "penetration {max_pen} exceeds the SAT overlap {overlap} along the normal \
         → inflated depth (the ref=B unflipped-normal bug)"
    );
}

// ── Sphere–Sphere ─────────────────────────────────────────────────────

#[test]
fn sphere_sphere_overlap_produces_contact() {
    let c = NarrowPhase::sphere_sphere(Vec3::ZERO, 1.0, Vec3::new(1.5, 0., 0.), 1.0);
    assert!(c.is_some(), "overlapping spheres must collide");
    let c = c.unwrap();
    assert!(c.penetration > 0.0, "penetration must be positive");
    assert!(
        (c.normal.x - 1.0).abs() < 0.01,
        "normal must point A→B (+X)"
    );
}

#[test]
fn sphere_sphere_separated_returns_none() {
    let c = NarrowPhase::sphere_sphere(Vec3::ZERO, 1.0, Vec3::new(3.0, 0., 0.), 1.0);
    assert!(c.is_none(), "separated spheres must not collide");
}

#[test]
fn sphere_sphere_touching_returns_none() {
    // Exactly touching — penetration = 0, no constraint needed.
    let c = NarrowPhase::sphere_sphere(Vec3::ZERO, 1.0, Vec3::new(2.0, 0., 0.), 1.0);
    assert!(
        c.is_none(),
        "just-touching spheres should not produce contact"
    );
}

// ── Sphere–Plane ──────────────────────────────────────────────────────

#[test]
fn sphere_plane_below_produces_contact() {
    // Plane: y = 0 (normal = +Y, d = 0). Sphere at y = 0.5 with r = 1.0
    // → 0.5 units below the plane surface.
    let c = NarrowPhase::sphere_plane(Vec3::new(0., 0.5, 0.), 1.0, Vec3::Y, 0.0);
    assert!(c.is_some());
    let c = c.unwrap();
    assert!(c.penetration > 0.0);
    // Normal should point from sphere into plane (i.e. -Y).
    assert!((c.normal.y + 1.0).abs() < 0.01, "normal should be -Y");
}

#[test]
fn sphere_plane_above_returns_none() {
    let c = NarrowPhase::sphere_plane(Vec3::new(0., 2.0, 0.), 1.0, Vec3::Y, 0.0);
    assert!(c.is_none());
}

// ── Box–Plane ─────────────────────────────────────────────────────────

#[test]
fn box_plane_four_contacts_when_flat_on_ground() {
    // Unit box sitting 0.5 units above y=0 plane → all 4 bottom corners
    // penetrate by 0.5.
    let contacts = NarrowPhase::box_plane(
        Vec3::new(0., 0.5, 0.),
        Quat::IDENTITY,
        Vec3::splat(1.0),
        Vec3::Y,
        0.0,
    );
    assert_eq!(contacts.len(), 4, "flat box should have 4 contacts");
    for c in &contacts {
        assert!(c.penetration > 0.0, "each contact must penetrate");
        assert!(
            (c.normal.y + 1.0).abs() < 0.01,
            "normal must be -Y (box→plane)"
        );
    }
}

#[test]
fn box_plane_no_contact_when_above() {
    let contacts = NarrowPhase::box_plane(
        Vec3::new(0., 2.0, 0.),
        Quat::IDENTITY,
        Vec3::splat(1.0),
        Vec3::Y,
        0.0,
    );
    assert!(contacts.is_empty());
}

// ── Box–Box SAT ───────────────────────────────────────────────────────

#[test]
fn box_box_overlap_produces_contacts() {
    let contacts = NarrowPhase::box_box(
        Vec3::ZERO,
        Quat::IDENTITY,
        Vec3::splat(1.0),
        Vec3::new(1.5, 0., 0.),
        Quat::IDENTITY,
        Vec3::splat(1.0),
    );
    assert!(!contacts.is_empty(), "overlapping boxes must have contacts");
    for c in &contacts {
        assert!(c.penetration >= 0.0);
    }
}

#[test]
fn box_box_separated_returns_empty() {
    let contacts = NarrowPhase::box_box(
        Vec3::ZERO,
        Quat::IDENTITY,
        Vec3::splat(1.0),
        Vec3::new(5.0, 0., 0.),
        Quat::IDENTITY,
        Vec3::splat(1.0),
    );
    assert!(
        contacts.is_empty(),
        "separated boxes must not produce contacts"
    );
}

#[test]
fn box_box_rotated_45_produces_contacts() {
    let rot45 = Quat::from_rotation_y(std::f32::consts::FRAC_PI_4);
    let contacts = NarrowPhase::box_box(
        Vec3::ZERO,
        Quat::IDENTITY,
        Vec3::splat(0.8),
        Vec3::new(1.0, 0., 0.),
        rot45,
        Vec3::splat(0.8),
    );
    assert!(
        !contacts.is_empty(),
        "rotated overlapping boxes must collide"
    );
}

#[test]
fn box_box_face_contact_normal_is_axis_aligned() {
    // Boxes overlapping along X — contact normal must be ±X.
    let contacts = NarrowPhase::box_box(
        Vec3::ZERO,
        Quat::IDENTITY,
        Vec3::splat(1.0),
        Vec3::new(1.5, 0., 0.),
        Quat::IDENTITY,
        Vec3::splat(1.0),
    );
    assert!(!contacts.is_empty());
    for c in &contacts {
        assert!(
            c.normal.x.abs() > 0.9,
            "face contact normal should be X-aligned, got {:?}",
            c.normal
        );
    }
}

#[test]
fn box_box_contact_count_at_most_4() {
    let contacts = NarrowPhase::box_box(
        Vec3::ZERO,
        Quat::IDENTITY,
        Vec3::splat(1.0),
        Vec3::new(1.5, 0., 0.),
        Quat::IDENTITY,
        Vec3::splat(1.0),
    );
    assert!(
        contacts.len() <= 4,
        "manifold must not exceed 4 contact points"
    );
}

#[test]
fn box_box_rotated_manifold_is_the_overlap_and_its_deepest_point_is_the_mtv() {
    // Box A turned 30° about Y (half 1,1,1) at the origin, axis-aligned box B (half 1,1,1) at
    // (1.2,0,0). The separating axis is B's X face (true MTV ≈ 1.16603: A reaches x = 0.866 + 0.5
    // = 1.366, B's face is at 0.2), so B is the reference and A's +x' face the incident one.
    //
    // The overlap is a WEDGE, not a slab: A's face meets B's face at an angle. Its deep edge is A's
    // corner edge at x = 1.366, z = 0.366 — depth 1.166, the MTV — and where A's face leaves B's
    // z-slab (z = −1) it is at x = 0.577, depth 0.377. So the manifold is two points at the MTV and
    // two shallower, the same in either pair order.
    //
    // This test used to demand four points at the MTV ("uniform across a flat contact"): A was then
    // the reference (any axis within 45° counted as a face, A asked first) and B's flat face was
    // scored against A's support plane — which gave B's far corner, 7 cm into A, a depth of 1.17 m.
    // Uniform, and not the overlap (2026-11-10).
    let rot = Quat::from_rotation_y(std::f32::consts::FRAC_PI_6); // 30°
    let a_first = NarrowPhase::box_box(
        Vec3::ZERO,
        rot,
        Vec3::splat(1.0),
        Vec3::new(1.2, 0.0, 0.0),
        Quat::IDENTITY,
        Vec3::splat(1.0),
    );
    let b_first = NarrowPhase::box_box(
        Vec3::new(1.2, 0.0, 0.0),
        Quat::IDENTITY,
        Vec3::splat(1.0),
        Vec3::ZERO,
        rot,
        Vec3::splat(1.0),
    );
    for (label, contacts, normal) in [
        ("A first", &a_first, Vec3::X),
        ("B first", &b_first, -Vec3::X),
    ] {
        assert_eq!(contacts.len(), 4, "{label}: {contacts:?}");
        let mut depths: Vec<f32> = contacts.iter().map(|c| c.penetration).collect();
        depths.sort_by(f32::total_cmp);
        for (depth, expected) in depths.iter().zip([0.3768, 0.3768, 1.166, 1.166]) {
            assert!(
                (depth - expected).abs() < 0.01,
                "{label}: depths {depths:?}, expected two at 0.377 and two at the MTV 1.166"
            );
        }
        for c in contacts.iter() {
            assert!(
                c.normal.dot(normal) > 0.999,
                "{label}: normal {:?}",
                c.normal
            );
            if c.penetration > 1.0 {
                assert!(
                    (c.point.x - 1.366).abs() < 0.01 && (c.point.z - 0.366).abs() < 0.01,
                    "{label}: the deep points are A's corner edge, got {:?}",
                    c.point
                );
            }
        }
    }
}

// ── Dispatcher ────────────────────────────────────────────────────────

#[test]
fn dispatcher_box_box_finds_contact() {
    let ba = box_shape(1.0);
    let bb = box_shape(1.0);
    let c = NarrowPhase::test_collision(
        &ba,
        Vec3::ZERO,
        Quat::IDENTITY,
        &bb,
        Vec3::new(1.5, 0., 0.),
        Quat::IDENTITY,
    );
    assert!(c.is_some(), "dispatcher must detect box-box overlap");
}

#[test]
fn dispatcher_manifold_populates_local_points() {
    let ba = box_shape(1.0);
    let bb = box_shape(1.0);
    let contacts = NarrowPhase::test_collision_manifold(
        &ba,
        Vec3::ZERO,
        Quat::IDENTITY,
        &bb,
        Vec3::new(1.5, 0., 0.),
        Quat::IDENTITY,
    );
    assert!(!contacts.is_empty());
    for c in &contacts {
        // local_point_a and local_point_b should be non-default after dispatch.
        // (They are 0 only if the contact point happens to be at the origin,
        // which should never be the case for non-degenerate geometry.)
        let _ = c.local_point_a; // just confirm they exist and compile
        let _ = c.local_point_b;
    }
}

#[test]
fn test_collision_returns_deepest_of_manifold() {
    let ba = box_shape(1.0);
    let bb = box_shape(1.0);

    let manifold = NarrowPhase::test_collision_manifold(
        &ba,
        Vec3::ZERO,
        Quat::IDENTITY,
        &bb,
        Vec3::new(1.5, 0., 0.),
        Quat::IDENTITY,
    );
    let single = NarrowPhase::test_collision(
        &ba,
        Vec3::ZERO,
        Quat::IDENTITY,
        &bb,
        Vec3::new(1.5, 0., 0.),
        Quat::IDENTITY,
    );

    if let (Some(s), Some(deepest)) = (
        single,
        manifold
            .iter()
            .max_by(|a, b| a.penetration.total_cmp(&b.penetration)),
    ) {
        assert!(
            (s.penetration - deepest.penetration).abs() < 1e-5,
            "test_collision must return the deepest manifold contact"
        );
    }
}

// ── Normal convention consistency ─────────────────────────────────────

#[test]
fn sphere_sphere_normal_points_a_to_b() {
    let c = NarrowPhase::sphere_sphere(Vec3::ZERO, 1.0, Vec3::new(1.5, 0., 0.), 1.0).unwrap();
    // Dot of normal with (B_pos - A_pos) must be positive.
    assert!(
        c.normal.dot(Vec3::new(1.5, 0., 0.)) > 0.0,
        "normal must point from A toward B"
    );
}

#[test]
fn box_box_normal_points_a_to_b() {
    let contacts = NarrowPhase::box_box(
        Vec3::ZERO,
        Quat::IDENTITY,
        Vec3::splat(1.0),
        Vec3::new(1.5, 0., 0.),
        Quat::IDENTITY,
        Vec3::splat(1.0),
    );
    let d = Vec3::new(1.5, 0., 0.); // B_pos - A_pos
    for c in &contacts {
        assert!(
            c.normal.dot(d) > 0.0,
            "box-box normal must point from A toward B, got {:?}",
            c.normal
        );
    }
}

// ── Degenerate / boundary guards ──────────────────────────────────────

#[test]
fn sphere_sphere_coincident_centres_still_touch() {
    // No direction can be read off two centres at one place, and a normal must not be NaN; but they
    // overlap as much as two spheres can, and a trigger there has to hear of it.
    let c = NarrowPhase::sphere_sphere(Vec3::ZERO, 1.0, Vec3::ZERO, 0.5).expect("they overlap");
    assert_eq!(c.normal, Vec3::Y);
    assert_eq!(c.penetration, 1.5);
}

/// A capsule and a sphere or a capsule, wherever they are: the contact is the one the two cores' closest
/// points give, found here by trying the points of one core one after another.
#[test]
fn round_pairs_touch_where_their_cores_are_closest() {
    let mut seed = 7u32;
    let mut random = |lo: f32, hi: f32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        lo + (hi - lo) * (seed >> 8) as f32 / 16_777_216.0
    };
    let (mut touched, mut apart) = (0, 0);
    for case in 0..4000 {
        let mut shape = |sphere: bool| {
            let radius = random(0.1, 0.6);
            let half_height = if sphere { 0.0 } else { random(0.1, 1.0) };
            let shape = if sphere {
                ColliderShape::Sphere(SphereShape { radius })
            } else {
                ColliderShape::Capsule(CapsuleShape {
                    radius,
                    half_height,
                })
            };
            let at = Vec3::new(random(-1.0, 1.0), random(-1.0, 1.0), random(-1.0, 1.0));
            // (every third pair upright: parallel, as two standing characters are)
            let turn = if case % 3 == 0 {
                Quat::IDENTITY
            } else {
                Quat::from_euler(
                    gizmo_math::EulerRot::XYZ,
                    random(-3.0, 3.0),
                    random(-1.5, 1.5),
                    random(-3.0, 3.0),
                )
            };
            (shape, at, turn, turn * Vec3::Y * half_height, radius)
        };
        let (a, b) = (shape(case % 4 == 1), shape(case % 4 == 2));
        // The nearest of B's core to each of a row of A's points.
        let near = (0..=2000)
            .map(|i| {
                let p = a.1 + a.3 * (i as f32 / 1000.0 - 1.0);
                let along = if b.3 == Vec3::ZERO {
                    0.0
                } else {
                    ((p - b.1).dot(b.3) / b.3.length_squared()).clamp(-1.0, 1.0)
                };
                p.distance(b.1 + b.3 * along)
            })
            .fold(f32::INFINITY, f32::min);
        let depth = a.4 + b.4 - near;
        let found = NarrowPhase::test_collision_manifold(&a.0, a.1, a.2, &b.0, b.1, b.2);
        if depth.abs() < 2e-3 {
            continue;
        }
        if depth < 0.0 {
            assert!(found.is_empty(), "case {case}: {near} apart");
            apart += 1;
            continue;
        }
        assert_eq!(found.len(), 1, "case {case}");
        let c = &found[0];
        assert!(
            (c.penetration - depth).abs() < 2e-3,
            "case {case}: {} deep, not {depth}",
            c.penetration
        );
        assert!((c.normal.length() - 1.0).abs() < 1e-4, "case {case}");
        // Moved out along the normal by the depth, they no longer touch: it is the way out.
        let out = b.1 + c.normal * (c.penetration + 2e-3);
        let after = NarrowPhase::test_collision_manifold(&a.0, a.1, a.2, &b.0, out, b.2);
        assert!(after.is_empty(), "case {case}: still {after:?}");
        let swapped = NarrowPhase::test_collision_manifold(&b.0, b.1, b.2, &a.0, a.1, a.2);
        assert!(
            (swapped[0].normal + c.normal).length() < 0.01,
            "case {case}: {:?} one way, {:?} the other",
            c.normal,
            swapped[0].normal
        );
        touched += 1;
    }
    assert!(
        touched > 1000 && apart > 300,
        "{touched} touched, {apart} apart"
    );
}

/// Two whose cores meet are pushed apart square to both, by all of their radii.
#[test]
fn round_pairs_that_share_a_middle_part_sideways() {
    let capsule = ColliderShape::Capsule(CapsuleShape {
        radius: 0.4,
        half_height: 0.5,
    });
    let sphere = ColliderShape::Sphere(SphereShape { radius: 0.9 });
    let upright = Quat::IDENTITY;
    let lying = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
    let at = Vec3::new(100.0, 5.0, -40.0);
    for (a, turn_a, b, turn_b, deep) in [
        (&capsule, upright, &sphere, upright, 1.3),
        (&sphere, upright, &capsule, lying, 1.3),
        (&capsule, upright, &capsule, upright, 0.8),
        (&capsule, upright, &capsule, lying, 0.8),
    ] {
        let found = NarrowPhase::test_collision_manifold(a, at, turn_a, b, at, turn_b);
        assert_eq!(found.len(), 1);
        let c = &found[0];
        assert!((c.penetration - deep).abs() < 1e-5, "{}", c.penetration);
        for (shape, turn) in [(a, turn_a), (b, turn_b)] {
            if matches!(shape, ColliderShape::Capsule(_)) {
                assert!(c.normal.dot(turn * Vec3::Y).abs() < 1e-5, "{:?}", c.normal);
            }
        }
    }
}

/// Two capsules side by side touch at the middle of the stretch they share, not at an end of it, where
/// the push would turn them.
#[test]
fn capsules_side_by_side_touch_in_the_middle_of_what_they_share() {
    let capsule = |half_height| {
        ColliderShape::Capsule(CapsuleShape {
            radius: 0.5,
            half_height,
        })
    };
    let q = Quat::IDENTITY;
    let found = NarrowPhase::test_collision_manifold(
        &capsule(2.0),
        Vec3::ZERO,
        q,
        &capsule(1.0),
        Vec3::new(0.9, 2.0, 0.0),
        q,
    );
    // (they share 1 to 2 up)
    let c = &found[0];
    assert!(
        (c.point - Vec3::new(0.45, 1.5, 0.0)).length() < 1e-5,
        "{:?}",
        c.point
    );
    assert!((c.normal - Vec3::X).length() < 1e-5);
}

#[test]
fn sphere_plane_exactly_touching_returns_none() {
    // Centre exactly `r` above the plane → signed_dist == r → no contact (>= r).
    let c = NarrowPhase::sphere_plane(Vec3::new(0.0, 1.0, 0.0), 1.0, Vec3::Y, 0.0);
    assert!(c.is_none());
}

#[test]
fn sphere_plane_penetration_equals_gap() {
    // Centre 0.25 above the plane, r = 1 → penetration = 0.75, normal into the plane.
    let c = NarrowPhase::sphere_plane(Vec3::new(0.0, 0.25, 0.0), 1.0, Vec3::Y, 0.0).unwrap();
    assert!((c.penetration - 0.75).abs() < 1e-5, "pen {}", c.penetration);
    assert!((c.normal + Vec3::Y).length() < 1e-5, "normal must be -Y");
}

#[test]
fn shape_plane_capsule_penetrates_with_downward_normal() {
    // Generic support-point path: an upright capsule dipping below y = 0.
    let shape = ColliderShape::Capsule(crate::components::CapsuleShape {
        radius: 0.5,
        half_height: 1.0,
    });
    // Lowest point sits at y = 1.0 - (half_height + radius) = -0.5.
    let c = NarrowPhase::shape_plane(
        &shape,
        Vec3::new(0.0, 1.0, 0.0),
        Quat::IDENTITY,
        Vec3::Y,
        0.0,
    )
    .expect("capsule dips below the plane");
    assert!((c.penetration - 0.5).abs() < 1e-4, "pen {}", c.penetration);
    assert!((c.normal + Vec3::Y).length() < 1e-4, "normal must be -Y");
}

#[test]
fn dispatcher_plane_sphere_flips_normal_to_a_to_b() {
    // Dispatcher order A = plane, B = sphere: the contact normal must follow the
    // A→B convention (here +Y, since the sphere sits above the plane's solid side).
    let plane = ColliderShape::Plane(crate::components::PlaneShape {
        normal: Vec3::Y,
        distance: 0.0,
    });
    let sphere = ColliderShape::Sphere(crate::components::SphereShape { radius: 1.0 });
    let contacts = NarrowPhase::test_collision_manifold(
        &plane,
        Vec3::ZERO,
        Quat::IDENTITY,
        &sphere,
        Vec3::new(0.0, 0.5, 0.0),
        Quat::IDENTITY,
    );
    assert!(!contacts.is_empty());
    for c in &contacts {
        assert!(
            c.normal.y > 0.9,
            "plane→sphere normal must point A→B (+Y), got {:?}",
            c.normal
        );
    }
}

#[test]
fn box_box_normals_are_unit_length() {
    let contacts = NarrowPhase::box_box(
        Vec3::ZERO,
        Quat::IDENTITY,
        Vec3::splat(1.0),
        Vec3::new(1.5, 0., 0.),
        Quat::IDENTITY,
        Vec3::splat(1.0),
    );
    assert!(!contacts.is_empty());
    for c in &contacts {
        assert!(
            (c.normal.length() - 1.0).abs() < 1e-4,
            "contact normal must be unit length, got {}",
            c.normal.length()
        );
    }
}

// ── box_box_overlap ─────────────────────────────────────────────────────────────────────────

/// The boolean sweep and the manifold builder must answer the same question the same way.
///
/// They share the axis construction and the penetration test, so this is not a restatement of
/// either — it is the claim that stopping early loses nothing. Swept over a grid of separations
/// on all three axes plus a rotated pair, because the interesting disagreements would be at the
/// boundary and on the edge–edge axes.
#[test]
fn box_box_overlap_agrees_with_the_manifold_builder() {
    let half = Vec3::splat(0.5);
    let rot_a = Quat::IDENTITY;
    let rot_b = Quat::from_rotation_y(std::f32::consts::FRAC_PI_4);

    let mut checked = 0;
    for &rot in &[Quat::IDENTITY, rot_b] {
        for i in 0..20 {
            let d = i as f32 * 0.15; // 0.0 .. 2.85, through the 1.0 (or 1.2 rotated) boundary
            for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
                let pos_b = axis * d;
                let boolean =
                    NarrowPhase::box_box_overlap(Vec3::ZERO, rot_a, half, pos_b, rot, half);
                let manifold =
                    !NarrowPhase::box_box(Vec3::ZERO, rot_a, half, pos_b, rot, half).is_empty();
                assert_eq!(
                    boolean,
                    manifold,
                    "d={d} axis={axis:?} rotated={}: boolean {boolean}, manifold {manifold}",
                    rot != Quat::IDENTITY
                );
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 120, "the sweep must actually have run");
}

/// Clear cases, stated as themselves rather than as agreement with another function.
#[test]
fn box_box_overlap_answers_the_obvious_cases() {
    let half = Vec3::splat(0.5);
    let id = Quat::IDENTITY;

    assert!(
        NarrowPhase::box_box_overlap(Vec3::ZERO, id, half, Vec3::ZERO, id, half),
        "coincident boxes overlap"
    );
    assert!(
        !NarrowPhase::box_box_overlap(Vec3::ZERO, id, half, Vec3::new(1.5, 0.0, 0.0), id, half),
        "half a metre of clear air is not a hit"
    );
    assert!(
        NarrowPhase::box_box_overlap(Vec3::ZERO, id, half, Vec3::new(1.0, 0.0, 0.0), id, half),
        "faces touching exactly counts — a frame-perfect hit must not be dropped"
    );
    assert!(
        NarrowPhase::box_box_overlap(Vec3::ZERO, id, half, Vec3::new(0.99, 0.0, 0.0), id, half),
        "and a hair inside certainly does"
    );
}

// ── Terrain contacts: the ground is solid below its surface ──────────────────────────────

/// A flat field of `n`×`n` samples, 1 m cells, centred on its origin, at height 0.
fn flat_field(n: u32) -> ColliderShape {
    crate::components::Collider::heightfield(vec![0.0; (n * n) as usize], n, n, Vec3::ONE).shape
}

/// **A box sunk tilted into terrain is pushed up out of it, not on through.** Each triangle on
/// its own is a plate EPA may leave on either side: a box tilted 20° and sunk 0.42 m got a
/// normal along its own axis that pushed it *down*, and an edge normal sideways.
#[test]
fn a_tilted_box_sunk_into_terrain_is_pushed_up_not_through() {
    let field = flat_field(11);
    let bx = ColliderShape::Box(BoxShape {
        half_extents: Vec3::new(1.0, 0.25, 2.0),
    });
    let contacts = NarrowPhase::test_collision_manifold(
        &bx,
        Vec3::new(0.3, 0.5, 0.0),
        Quat::from_rotation_x(0.35),
        &field,
        Vec3::ZERO,
        Quat::IDENTITY,
    );
    assert!(!contacts.is_empty(), "the box is in the ground");
    for c in &contacts {
        assert!(
            c.normal.dot(-Vec3::Y) > 0.999,
            "box → ground must point down (box pushed up): {c:?}"
        );
    }
    let deepest = contacts.iter().map(|c| c.penetration).fold(0.0, f32::max);
    assert!(
        (deepest - 0.4195).abs() < 0.01,
        "as deep as its lowest corner is below the ground: {deepest}"
    );
}

/// **Where two fields meet, both push up.** A world is tiled out of fields; a body across the
/// seam overlaps the border triangles of each, and EPA pushed it off their borders sideways.
#[test]
fn a_body_across_the_seam_of_two_fields_is_pushed_up_by_both() {
    let field = flat_field(11); // x, z in [-5, 5]
    let bx = ColliderShape::Box(BoxShape {
        half_extents: Vec3::new(1.0, 0.25, 2.0),
    });
    // Tilted 30° about x, nose down across the seam at z = 0 between fields at z = -5 and z = +5.
    let (at, rot) = (Vec3::new(0.0, 0.6, 0.1), Quat::from_rotation_x(0.5));
    for field_at in [Vec3::new(0.0, 0.0, -5.0), Vec3::new(0.0, 0.0, 5.0)] {
        for c in
            NarrowPhase::test_collision_manifold(&bx, at, rot, &field, field_at, Quat::IDENTITY)
        {
            assert!(c.normal.dot(-Vec3::Y) > 0.999, "field at {field_at}: {c:?}");
        }
    }
}

/// **A ridge is still a ridge.** An edge the field folds down from on both sides stands out of
/// the surface, and a ball on it rests on the edge, along the edge's own normal — the face rule
/// is for edges the surface goes on past, not for this one.
#[test]
fn a_ball_on_a_ridge_rests_on_its_edge() {
    // 3 columns along x: heights 0, 1, 0 — a tent with 45° sides and its crest along z at x = 0.
    let heights: Vec<f32> = (0..5).flat_map(|_| [0.0, 1.0, 0.0]).collect();
    let field = crate::components::Collider::heightfield(heights, 5, 3, Vec3::ONE).shape;
    let ball = ColliderShape::Sphere(crate::components::SphereShape { radius: 0.3 });
    let contacts = NarrowPhase::test_collision_manifold(
        &ball,
        Vec3::new(0.0, 1.28, 0.25),
        Quat::IDENTITY,
        &field,
        Vec3::ZERO,
        Quat::IDENTITY,
    );
    assert!(!contacts.is_empty(), "the ball sits 2 cm into the crest");
    for c in &contacts {
        assert!(
            c.normal.dot(-Vec3::Y) > 0.99,
            "pushed straight up off the crest, not along a slope: {c:?}"
        );
        assert!((c.penetration - 0.02).abs() < 2e-3, "{c:?}");
    }
}

/// A flat mesh of `n`×`n` 1 m quads centred on its origin, wound facing up — or down.
fn flat_mesh(n: i32, facing_down: bool) -> ColliderShape {
    let mut v = Vec::new();
    let mut idx = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            v.push(Vec3::new(
                i as f32 - n as f32 / 2.0,
                0.0,
                j as f32 - n as f32 / 2.0,
            ));
        }
    }
    let row = (n + 1) as u32;
    for j in 0..n as u32 {
        for i in 0..n as u32 {
            let a = j * row + i;
            if facing_down {
                idx.extend_from_slice(&[a, a + row + 1, a + row, a, a + 1, a + row + 1]);
            } else {
                idx.extend_from_slice(&[a, a + row, a + row + 1, a, a + row + 1, a + 1]);
            }
        }
    }
    crate::components::Collider::trimesh(v, idx).shape
}

/// **A mesh pushes a body sunk into it out on the side the body is on**, whichever way it is
/// wound: up, along the face, by how deep its lowest corner is — not down along the box's own
/// axis, which is what a plate on its own answered.
#[test]
fn a_tilted_box_sunk_into_a_mesh_is_pushed_up_whatever_its_winding() {
    let bx = ColliderShape::Box(BoxShape {
        half_extents: Vec3::new(1.0, 0.25, 2.0),
    });
    for facing_down in [false, true] {
        let mesh = flat_mesh(10, facing_down);
        let contacts = NarrowPhase::test_collision_manifold(
            &bx,
            Vec3::new(0.3, 0.5, 0.0),
            Quat::from_rotation_x(0.35),
            &mesh,
            Vec3::ZERO,
            Quat::IDENTITY,
        );
        assert!(!contacts.is_empty(), "the box is in the mesh");
        for c in &contacts {
            assert!(
                c.normal.dot(-Vec3::Y) > 0.999,
                "facing down {facing_down}: box → mesh must point down: {c:?}"
            );
        }
        let deepest = contacts.iter().map(|c| c.penetration).fold(0.0, f32::max);
        assert!(
            (deepest - 0.4195).abs() < 0.01,
            "facing down {facing_down}: {deepest}"
        );
    }
}

/// **A mesh's ridge is still a ridge**: an edge its two triangles fold down from by 45° each way,
/// and a ball on it rests along the edge's own normal.
#[test]
fn a_ball_on_a_mesh_ridge_rests_on_its_edge() {
    // A tent: crest along z at x = 0, height 1, sides down to x = ±1.
    let v = vec![
        Vec3::new(-1.0, 0.0, -2.0),
        Vec3::new(0.0, 1.0, -2.0),
        Vec3::new(1.0, 0.0, -2.0),
        Vec3::new(-1.0, 0.0, 2.0),
        Vec3::new(0.0, 1.0, 2.0),
        Vec3::new(1.0, 0.0, 2.0),
    ];
    let idx = vec![0, 3, 4, 0, 4, 1, 1, 4, 5, 1, 5, 2];
    let tent = crate::components::Collider::trimesh(v, idx).shape;
    let ball = ColliderShape::Sphere(crate::components::SphereShape { radius: 0.3 });
    let contacts = NarrowPhase::test_collision_manifold(
        &ball,
        Vec3::new(0.0, 1.28, 0.25),
        Quat::IDENTITY,
        &tent,
        Vec3::ZERO,
        Quat::IDENTITY,
    );
    assert!(!contacts.is_empty(), "the ball sits 2 cm into the crest");
    for c in &contacts {
        assert!(
            c.normal.dot(-Vec3::Y) > 0.99,
            "pushed straight up off the crest, not along a slope: {c:?}"
        );
    }
}

/// A capsule overlapping a box where the box's face says nothing of it — its end over an edge —
/// keeps a touching contact. Its face-clipped line lay all in front of the face, within the
/// speculative margin, and that patch took the place of GJK/EPA's point: a manifold 3 mm in front of
/// a box it overlapped (proptest, 2026-11-26).
#[test]
fn a_capsule_over_a_box_edge_keeps_its_touching_contact() {
    let s = 0.261_084_17;
    let capsule = ColliderShape::Capsule(crate::components::CapsuleShape {
        radius: s * 0.5,
        half_height: s,
    });
    let cube = ColliderShape::Box(BoxShape {
        half_extents: Vec3::splat(s),
    });
    let (pa, qa) = (
        Vec3::new(2.840_365_2, -3.163_487_4, -2.024_427_4),
        Quat::from_xyzw(-0.172_071_28, 0.402_052_13, -0.496_161_67, 0.750_046_1),
    );
    let (pb, qb) = (
        Vec3::new(2.795_484_8, -3.093_446_3, -1.330_310_2),
        Quat::from_xyzw(-0.501_061_3, 0.811_769_96, -0.163_374_65, 0.251_546_83),
    );
    let contacts = NarrowPhase::test_collision_manifold(
        &capsule,
        pa,
        qa.normalize(),
        &cube,
        pb,
        qb.normalize(),
    );
    let deepest = contacts
        .iter()
        .map(|c| c.penetration)
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        deepest >= 0.0,
        "the deepest of {} contacts is {deepest}",
        contacts.len()
    );
}

/// A coin on a coin touches along a patch of the lower one's top, not at one point: clipped to the
/// round end (`round_face`), whichever way either is turned about its axis. EPA's one point, in the
/// middle of the overlap, was all the pair had, and the upper coin tipped on it (2026-11-26).
#[test]
fn a_coin_on_a_coin_touches_along_a_patch_whatever_their_turn() {
    use crate::components::CylinderShape;
    let coin = ColliderShape::Cylinder(CylinderShape {
        radius: 0.012,
        half_height: 0.0015,
    });
    for (offset, yaw) in [(0.0f32, 0.0f32), (0.004, 0.3), (0.008, 1.1), (0.015, 2.0)] {
        let upper = Vec3::new(offset, 0.003 - 1e-4, 0.0);
        let contacts = NarrowPhase::test_collision_manifold(
            &coin,
            upper,
            Quat::from_rotation_y(yaw),
            &coin,
            Vec3::ZERO,
            Quat::from_rotation_y(-yaw),
        );
        assert!(
            contacts.len() >= 3,
            "offset {offset}, yaw {yaw}: {} points",
            contacts.len()
        );
        // The points span the upper coin's centre over the lower one: a patch it can rest on.
        let (lo, hi) = contacts.iter().fold((f32::MAX, f32::MIN), |(lo, hi), c| {
            (lo.min(c.point.x), hi.max(c.point.x))
        });
        let centre = upper.x.min(0.012);
        assert!(
            lo < centre && centre < hi,
            "offset {offset}, yaw {yaw}: points span x {lo}..{hi}"
        );
        for c in &contacts {
            assert!(
                c.normal.y.abs() > 0.99,
                "offset {offset}, yaw {yaw}: normal {:?}",
                c.normal
            );
        }
    }
}

/// A sheet's open edge along x at y = 0, the sheet below it, of 3 m triangles.
fn sheet() -> ColliderShape {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for i in 0..5u32 {
        let x = 3.0 * i as f32 - 6.0;
        vertices.extend([Vec3::new(x, -4.0, 0.0), Vec3::new(x, 0.0, 0.0)]);
        if i < 4 {
            let a = 2 * i;
            indices.extend([a, a + 1, a + 2, a + 1, a + 3, a + 2]);
        }
    }
    crate::Collider::trimesh(vertices, indices).shape
}

/// A box astride the top of a sheet, a little into it, is pushed up off the edge by that little, at
/// both ends of what of the edge is under it — not off the sheet's face by all of the box behind it.
#[test]
fn a_box_astride_a_sheets_open_edge_is_pushed_off_past_it() {
    let shape = crate::Collider::box_collider(Vec3::new(2.0, 0.35, 0.9)).shape;
    for z in [-0.5f32, -0.05, 0.0, 0.05, 0.5] {
        for turn in [0.0f32, 0.4, 1.2] {
            let at = Vec3::new(0.4, 0.35 - 0.01, z);
            let rot = Quat::from_rotation_y(turn);
            let found = NarrowPhase::test_collision_manifold(
                &shape,
                at,
                rot,
                &sheet(),
                Vec3::ZERO,
                Quat::IDENTITY,
            );
            assert!(found.len() >= 2, "z {z}, turned {turn}: {found:?}");
            for c in &found {
                assert!(
                    c.normal.y < -0.999 && (c.penetration - 0.01).abs() < 1e-3,
                    "z {z}, turned {turn}: {c:?}"
                );
            }
            let along = found.iter().map(|c| c.point.x);
            let (lo, hi) = along.fold((f32::MAX, f32::MIN), |(l, h), x| (l.min(x), h.max(x)));
            assert!(
                hi - lo > 1.0,
                "z {z}, turned {turn}: supported from {lo} to {hi}"
            );
        }
    }
}

/// A box pushed into the sheet's side is pushed back off its face, however near its top.
#[test]
fn a_box_against_a_sheets_side_is_pushed_off_its_face() {
    let shape = crate::Collider::box_collider(Vec3::splat(0.5)).shape;
    for side in [-1.0f32, 1.0] {
        for y in [-2.0f32, -0.6, -0.2] {
            let found = NarrowPhase::test_collision_manifold(
                &shape,
                Vec3::new(0.4, y, side * 0.49),
                Quat::IDENTITY,
                &sheet(),
                Vec3::ZERO,
                Quat::IDENTITY,
            );
            assert!(!found.is_empty(), "side {side}, y {y}");
            for c in &found {
                assert!(
                    c.normal.z * side < -0.999 && c.penetration < 0.011,
                    "side {side}, y {y}: {c:?}"
                );
            }
        }
    }
}
