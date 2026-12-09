//! GJK and EPA: convex overlap tests, contact generation and swept queries.
//!
//! Everything here reaches a shape only through its support function
//! ([`Gjk::support_point`]), which is what makes one implementation serve spheres,
//! boxes, capsules and hulls alike — and also what makes it strictly a **convex**
//! algorithm. A triangle mesh answers support queries with its convex hull, so a
//! concave mesh must not be collided through this module; the narrowphase splits it
//! into individual triangles first, each of which is convex.
//!
//! The routines are split across submodules but all hang off the one [`Gjk`] type:
//! overlap and contact here, the simplex machinery and the swept queries in
//! `simplex`, expansion in `epa`, per-shape support in `support`.

use crate::collision::ContactPoint;
use crate::components::{
    BoxShape, CapsuleShape, ColliderShape, ConeShape, CylinderShape, SphereShape,
};
use gizmo_math::Vec3;

const EPA_TOLERANCE: f32 = 0.001;
const EPA_MAX_ITERATIONS: usize = 32;

/// A single vertex in the GJK/EPA simplex: the Minkowski-difference point and the support
/// (witness) points on both shapes that produced it. The witnesses are carried so that the
/// correct contact point can be reconstructed barycentrically at the end of EPA — otherwise
/// the contact point could land on the wrong feature (e.g. the wheel centre).
#[derive(Clone, Copy)]
pub(crate) struct SupportPoint {
    /// Minkowski difference: support_a(d) - support_b(-d)
    v: Vec3,
    /// The support point on shape A (witness)
    a: Vec3,
    /// The support point on shape B (witness)
    b: Vec3,
}

/// Stateless namespace for the GJK/EPA routines. Shapes are positioned by explicit
/// world-space `pos`/`rot` arguments and no scale is involved.
///
/// **[`ColliderShape::Plane`] is not supported.** A plane is unbounded and has no
/// support point in the direction of its own normal, so handing one to
/// [`support_point`](Self::support_point) is a contract violation: it logs an error,
/// trips a `debug_assert!`, and in release returns `Vec3::ZERO`, which quietly
/// corrupts the result. Planes have dedicated analytic paths in the narrowphase.
pub struct Gjk;

impl Gjk {
    /// Test if two shapes are colliding using GJK
    ///
    /// Overlap only — no contact data, and cheaper for it, since EPA never runs.
    /// The search is bounded at 32 iterations and a run that exhausts them is
    /// reported as "no collision", so a pathologically ill-conditioned pair fails
    /// toward `false` rather than looping.
    pub fn test_collision(
        shape_a: &ColliderShape,
        pos_a: Vec3,
        rot_a: gizmo_math::Quat,
        shape_b: &ColliderShape,
        pos_b: Vec3,
        rot_b: gizmo_math::Quat,
    ) -> bool {
        let support = |dir: Vec3| {
            let sa = Self::support_point(shape_a, pos_a, rot_a, dir);
            let sb = Self::support_point(shape_b, pos_b, rot_b, -dir);
            SupportPoint {
                v: sa - sb,
                a: sa,
                b: sb,
            }
        };

        Self::gjk_with_simplex(support).is_some()
    }

    /// Get contact information using GJK + EPA
    ///
    /// `None` when the shapes do not overlap. Otherwise a single deepest contact:
    /// world-space point, unit normal pointing from A toward B, and a positive
    /// penetration in metres.
    ///
    /// There is a failure mode worth knowing about. When GJK finds an overlap but
    /// EPA cannot expand the simplex — a degenerate or near-degenerate configuration
    /// — this does not return `None`, because the shapes demonstrably do intersect.
    /// It returns a **fabricated** contact instead: the midpoint of the two
    /// positions, a normal along `pos_b - pos_a`, and a fixed token penetration of
    /// 0.01 m. That keeps triggers firing and the solver fed, but the geometry is a
    /// placeholder rather than a measurement.
    pub fn get_contact(
        shape_a: &ColliderShape,
        pos_a: Vec3,
        rot_a: gizmo_math::Quat,
        shape_b: &ColliderShape,
        pos_b: Vec3,
        rot_b: gizmo_math::Quat,
    ) -> Option<ContactPoint> {
        let support = |dir: Vec3| {
            let sa = Self::support_point(shape_a, pos_a, rot_a, dir);
            let sb = Self::support_point(shape_b, pos_b, rot_b, -dir);
            SupportPoint {
                v: sa - sb,
                a: sa,
                b: sb,
            }
        };

        if let Some(simplex) = Self::gjk_with_simplex(support) {
            if let Some(contact) = Self::epa(simplex, shape_a, pos_a, rot_a, shape_b, pos_b, rot_b)
            {
                Some(contact)
            } else {
                // EPA failed (likely degenerate simplex), but we KNOW they intersect.
                // Return a basic contact point for triggers and solver fallback.
                tracing::debug!(
                    fallback_penetration = 0.01,
                    "GJK reported an intersection but EPA degenerated; using midpoint fallback contact"
                );
                Some(ContactPoint {
                    point: (pos_a + pos_b) * 0.5,
                    normal: (pos_b - pos_a).try_normalize().unwrap_or(Vec3::Y),
                    penetration: 0.01,
                    ..Default::default()
                })
            }
        } else {
            None
        }
    }
}

// god-file Tier 3 round-2 bölmesi: GJK/EPA metodları alt-modüllerde
// ayrı `impl Gjk` blokları olarak tutulur (hepsi aynı tip üzerinde).
mod epa;
mod simplex;
mod support;

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_math::{Quat, Vec3};

    /// Seeded boxes from 5 cm to 40 m, turned every way, and a gap of 0.5 mm to 2 m off a random
    /// face, edge or corner: what the property tests below place a shape against.
    struct BoxCase {
        half: Vec3,
        turn: Quat,
        at: Vec3,
    }

    fn seeded(seed: &mut u32) -> f32 {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (*seed >> 8) as f32 / (1u32 << 24) as f32
    }

    impl BoxCase {
        fn new(seed: &mut u32) -> Self {
            let mut u = || seeded(seed);
            let half = Vec3::new(
                0.025 + 20.0 * u() * u(),
                0.025 + 20.0 * u() * u(),
                0.025 + 20.0 * u() * u(),
            );
            let turn = Quat::from_euler(gizmo_math::EulerRot::XYZ, 6.3 * u(), 6.3 * u(), 6.3 * u());
            let at = Vec3::new(10.0 * u() - 5.0, 10.0 * u() - 5.0, 10.0 * u() - 5.0);
            Self { half, turn, at }
        }

        /// A point `gap` outside the box, in the box's frame, off the point of its surface along
        /// a random direction.
        fn outside(&self, seed: &mut u32, gap: f32) -> Vec3 {
            let mut u = || seeded(seed);
            let dir = Vec3::new(u() - 0.5, u() - 0.5, u() - 0.5).normalize_or(Vec3::Y);
            let on_box = dir * (self.half / dir.abs().max(Vec3::splat(1e-6))).min_element();
            on_box + dir * gap
        }

        /// The distance from a point in the box's frame to the box.
        fn distance_local(&self, p: Vec3) -> f32 {
            (p - p.clamp(-self.half, self.half)).length()
        }

        fn gjk_against(
            &self,
            shape: &crate::components::ColliderShape,
            pos: Vec3,
            rot: Quat,
        ) -> f32 {
            let bx = crate::components::Collider::box_collider(self.half).shape;
            Gjk::shape_distance(shape, pos, rot, &bx, self.at, self.turn)
                .unwrap()
                .0
        }
    }

    /// [`Gjk::shape_distance`] between a sphere and a box is the exact one — the distance from the
    /// sphere's centre to the box, less the radius — to within the search's stopping tolerance.
    ///
    /// For a 0.1 m ball 3.6 cm over a 1 m box it was 5.8 cm: the tetrahedron step took the first
    /// face whose winding pointed at the origin. Once that was fixed, a ball by a 17 m box came
    /// out 1.5 mm far: the face step's barycentrics cancelled on a 16 m sliver of the Minkowski
    /// difference and tipped the search direction.
    #[test]
    fn the_distance_from_a_sphere_to_a_box_is_exact() {
        use crate::components::Collider;
        let mut seed = 7u32;
        for _ in 0..2000 {
            let case = BoxCase::new(&mut seed);
            let r = 0.02 + 0.5 * seeded(&mut seed);
            let gap = 0.0005 + 2.0 * seeded(&mut seed) * seeded(&mut seed);
            let centre_local = case.outside(&mut seed, gap + r);
            let exact = case.distance_local(centre_local) - r;
            if exact <= 1e-4 {
                continue;
            }
            let d = case.gjk_against(
                &Collider::sphere(r).shape,
                case.at + case.turn * centre_local,
                Quat::IDENTITY,
            );
            assert!(
                (d - exact).abs() <= 2e-4,
                "a {r} m ball against a box of half extents {:?}: GJK {d}, exact {exact}",
                case.half
            );
        }
    }

    /// The same for a box turned with the big one — the one pair of boxes whose distance is exact by
    /// hand, axis by axis — whose Minkowski difference has slivers of the big box's size, which
    /// [`Gjk::distance`] must carry without a radius to split off. And for a ball given to
    /// `distance` whole, rounded support and all, as a caller with a support function of its own
    /// does: within a millimetre, not the 1.5 mm the face step's barycentrics cost on a 17 m box.
    #[test]
    fn the_distance_from_a_box_to_a_box_is_exact() {
        use crate::components::Collider;
        let mut seed = 13u32;
        for _ in 0..2000 {
            let case = BoxCase::new(&mut seed);
            let small = Vec3::new(
                0.02 + 0.6 * seeded(&mut seed),
                0.02 + 0.6 * seeded(&mut seed),
                0.02 + 0.6 * seeded(&mut seed),
            );
            let gap = 0.0005 + 2.0 * seeded(&mut seed) * seeded(&mut seed);
            let centre_local = case.outside(&mut seed, gap);
            // Pushed out by its own half extents along the side it is on, so it clears the box.
            let centre_local = centre_local + centre_local.signum() * small;
            let per_axis = (centre_local.abs() - case.half - small).max(Vec3::ZERO);
            let exact = per_axis.length();
            if exact <= 1e-4 {
                continue;
            }
            let d = case.gjk_against(
                &Collider::box_collider(small).shape,
                case.at + case.turn * centre_local,
                case.turn,
            );
            assert!(
                (d - exact).abs() <= 2e-4,
                "a box of half extents {small:?} against one of {:?}: GJK {d}, exact {exact}",
                case.half
            );
        }
        let mut seed = 17u32;
        for _ in 0..2000 {
            let case = BoxCase::new(&mut seed);
            let r = 0.02 + 0.5 * seeded(&mut seed);
            let gap = 0.0005 + 2.0 * seeded(&mut seed) * seeded(&mut seed);
            let centre_local = case.outside(&mut seed, gap + r);
            let exact = case.distance_local(centre_local) - r;
            if exact <= 1e-4 {
                continue;
            }
            let (ball, bx) = (
                Collider::sphere(r).shape,
                Collider::box_collider(case.half).shape,
            );
            let centre = case.at + case.turn * centre_local;
            let (d, _) = Gjk::distance(|v: Vec3| {
                Gjk::support_point(&ball, centre, Quat::IDENTITY, v)
                    - Gjk::support_point(&bx, case.at, case.turn, -v)
            })
            .unwrap();
            assert!(
                (d - exact).abs() <= 1e-3,
                "a {r} m ball, whole, against a box of half extents {:?}: GJK {d}, exact {exact}",
                case.half
            );
        }
    }

    /// The same for a capsule turned every way — a support with a flat side, which meets a box's
    /// face as a sliver of the Minkowski difference does. The exact distance is the segment's to
    /// the box (a convex function along it, so a ternary search finds it) less the radius.
    #[test]
    fn the_distance_from_a_capsule_to_a_box_is_exact() {
        use crate::components::Collider;
        let mut seed = 11u32;
        for _ in 0..2000 {
            let case = BoxCase::new(&mut seed);
            let (r, half_height) = (
                0.02 + 0.4 * seeded(&mut seed),
                0.05 + 3.0 * seeded(&mut seed),
            );
            let rot = Quat::from_euler(
                gizmo_math::EulerRot::XYZ,
                6.3 * seeded(&mut seed),
                6.3 * seeded(&mut seed),
                0.0,
            );
            let gap = 0.0005 + 2.0 * seeded(&mut seed) * seeded(&mut seed);
            // The capsule's nearest end placed `gap + r` off the box, the rest of it leaning away
            // or across: the exact distance is measured, not assumed.
            let end_local = case.outside(&mut seed, gap + r);
            let axis_world = rot * Vec3::Y;
            let axis_local = case.turn.inverse() * axis_world;
            let outward = end_local - end_local.clamp(-case.half, case.half);
            let away = if axis_local.dot(outward) >= 0.0 {
                1.0
            } else {
                -1.0
            };
            let centre_local = end_local + axis_local * (away * half_height);
            let along = |t: f32| case.distance_local(centre_local + axis_local * t);
            let (mut lo, mut hi) = (-half_height, half_height);
            for _ in 0..200 {
                let (m1, m2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
                if along(m1) < along(m2) {
                    hi = m2
                } else {
                    lo = m1
                }
            }
            let exact = along(0.5 * (lo + hi)) - r;
            if exact <= 1e-4 {
                continue;
            }
            let shape = Collider::capsule(r, half_height).shape;
            let d = case.gjk_against(&shape, case.at + case.turn * centre_local, rot);
            assert!((d - exact).abs() <= 2e-4, "a capsule r {r} half height {half_height} against a box of half extents {:?}: GJK {d}, exact {exact}", case.half);
        }
    }

    #[test]
    fn test_sphere_vs_sphere_collision() {
        let shape = ColliderShape::Sphere(SphereShape { radius: 1.0 });

        assert!(Gjk::test_collision(
            &shape,
            Vec3::ZERO,
            Quat::IDENTITY,
            &shape,
            Vec3::new(1.5, 0.0, 0.0),
            Quat::IDENTITY
        ));
        assert!(!Gjk::test_collision(
            &shape,
            Vec3::ZERO,
            Quat::IDENTITY,
            &shape,
            Vec3::new(2.5, 0.0, 0.0),
            Quat::IDENTITY
        ));
    }

    #[test]
    fn test_box_vs_box_collision() {
        let shape = ColliderShape::Box(BoxShape {
            half_extents: Vec3::new(1.0, 1.0, 1.0),
        });

        assert!(Gjk::test_collision(
            &shape,
            Vec3::ZERO,
            Quat::IDENTITY,
            &shape,
            Vec3::new(1.5, 0.0, 0.0),
            Quat::IDENTITY
        ));
        assert!(!Gjk::test_collision(
            &shape,
            Vec3::ZERO,
            Quat::IDENTITY,
            &shape,
            Vec3::new(2.5, 0.0, 0.0),
            Quat::IDENTITY
        ));
    }

    #[test]
    fn test_epa_contact_generation() {
        let shape_a = ColliderShape::Box(BoxShape {
            half_extents: Vec3::new(1.0, 1.0, 1.0),
        });
        let shape_b = ColliderShape::Box(BoxShape {
            half_extents: Vec3::new(1.0, 1.0, 1.0),
        });

        let contact = Gjk::get_contact(
            &shape_a,
            Vec3::ZERO,
            Quat::IDENTITY,
            &shape_b,
            Vec3::new(1.5, 0.0, 0.0),
            Quat::IDENTITY,
        );

        assert!(contact.is_some(), "EPA failed to generate contact");
        let contact = contact.unwrap();

        assert!(
            (contact.penetration - 0.5).abs() < 0.001,
            "Penetration depth is wrong: {}",
            contact.penetration
        );
        assert!(
            (contact.normal.x.abs() - 1.0).abs() < 0.001,
            "Normal is wrong: {:?}",
            contact.normal
        );
    }

    /// A step of a ball falling at `speed` towards whatever is below it, `gap` above it, in both pair
    /// orders: the contact (ball first) and the contact (surface first).
    fn falling_ball(
        surface: &ColliderShape,
        surface_at: Vec3,
        ball_at: Vec3,
        velocity: Vec3,
    ) -> (Option<ContactPoint>, Option<ContactPoint>) {
        let ball = ColliderShape::Sphere(SphereShape { radius: 0.3 });
        let dt = 1.0 / 60.0;
        let ball_first = Gjk::speculative_contact(
            &ball,
            ball_at,
            Quat::IDENTITY,
            velocity,
            1.0,
            surface,
            surface_at,
            Quat::IDENTITY,
            Vec3::ZERO,
            0.0,
            dt,
        );
        let surface_first = Gjk::speculative_contact(
            surface,
            surface_at,
            Quat::IDENTITY,
            Vec3::ZERO,
            0.0,
            &ball,
            ball_at,
            Quat::IDENTITY,
            velocity,
            1.0,
            dt,
        );
        (ball_first, surface_first)
    }

    /// **A heightfield's speculative contact comes from its triangles.** A CCD body a step above
    /// the ground and not yet touching it used to hand the whole field to `support_point`, which a
    /// heightfield does not have — an error logged and a zero support returned every such step in
    /// release (a golf ball rolling on its course: about once a physics step), a panic in debug.
    #[test]
    fn a_heightfield_gives_a_speculative_contact_from_its_triangles() {
        let field = crate::components::Collider::heightfield(vec![0.0; 25], 5, 5, Vec3::ONE).shape;
        // 5 cm above the flat field, falling 10 cm this step.
        let (ball_first, surface_first) = falling_ball(
            &field,
            Vec3::ZERO,
            Vec3::new(0.3, 0.35, 0.2),
            Vec3::new(0.0, -6.0, 0.0),
        );
        let c = ball_first.expect("the ball reaches the ground this step");
        assert!(
            c.normal.dot(-Vec3::Y) > 0.99,
            "ball → ground points down: {:?}",
            c.normal
        );
        assert!(
            (c.penetration + 0.04).abs() < 2e-3,
            "it may close the 5 cm gap less the 1 cm skin: {}",
            c.penetration
        );
        let c = surface_first.expect("the same contact, the other way round");
        assert!(
            c.normal.dot(Vec3::Y) > 0.99,
            "ground → ball points up: {:?}",
            c.normal
        );
        // Moving along the ground, not onto it: nothing to stop.
        let (sideways, _) = falling_ball(
            &field,
            Vec3::ZERO,
            Vec3::new(0.3, 0.35, 0.2),
            Vec3::new(6.0, 0.0, 0.0),
        );
        assert!(
            sideways.is_none(),
            "a ball moving along the ground got a contact: {sideways:?}"
        );
    }

    /// **A triangle mesh's speculative contact comes from its triangles, not from its hull.** A
    /// trough — a floor between two walls — is concave: a ball in the middle of it is inside the
    /// hull and near no surface. Taken whole, the mesh's support function is the hull's, so the
    /// ball overlapped it and got a contact against a surface that is not there.
    #[test]
    fn a_concave_mesh_gives_speculative_contacts_from_its_triangles_only() {
        // Floor at y = 0 (x, z in ±2), walls at x = ±2 up to y = 3.
        let v = vec![
            Vec3::new(-2.0, 0.0, -2.0),
            Vec3::new(2.0, 0.0, -2.0),
            Vec3::new(2.0, 0.0, 2.0),
            Vec3::new(-2.0, 0.0, 2.0),
            Vec3::new(-2.0, 3.0, -2.0),
            Vec3::new(-2.0, 3.0, 2.0),
            Vec3::new(2.0, 3.0, -2.0),
            Vec3::new(2.0, 3.0, 2.0),
        ];
        let i = vec![0, 2, 1, 0, 3, 2, 0, 4, 5, 0, 5, 3, 1, 2, 7, 1, 7, 6];
        let trough = crate::components::Collider::trimesh(v, i).shape;
        // In the middle, 1.5 m above the floor, moving across: nothing within reach.
        let (middle, _) = falling_ball(
            &trough,
            Vec3::ZERO,
            Vec3::new(0.0, 1.5, 0.0),
            Vec3::new(6.0, 0.0, 0.0),
        );
        assert!(
            middle.is_none(),
            "a contact in the middle of the trough, against its hull: {middle:?}"
        );
        // 5 cm above the floor, falling onto it.
        let (ball_first, surface_first) = falling_ball(
            &trough,
            Vec3::ZERO,
            Vec3::new(0.0, 0.35, 0.0),
            Vec3::new(0.0, -6.0, 0.0),
        );
        let c = ball_first.expect("the ball reaches the floor this step");
        assert!(
            c.normal.dot(-Vec3::Y) > 0.99,
            "ball → floor points down: {:?}",
            c.normal
        );
        assert!(
            surface_first.is_some_and(|c| c.normal.dot(Vec3::Y) > 0.99),
            "the other way round: {surface_first:?}"
        );
    }

    /// **A plane's speculative contact is measured, not taken from a support function** — a plane
    /// has none.
    #[test]
    fn a_plane_gives_a_speculative_contact() {
        let plane = crate::components::Collider::plane(Vec3::Y, 0.0).shape;
        let (ball_first, surface_first) = falling_ball(
            &plane,
            Vec3::ZERO,
            Vec3::new(4.0, 0.35, -3.0),
            Vec3::new(0.0, -6.0, 0.0),
        );
        let c = ball_first.expect("the ball reaches the plane this step");
        assert!(
            c.normal.dot(-Vec3::Y) > 0.99 && (c.penetration + 0.04).abs() < 2e-3,
            "{c:?}"
        );
        assert!(
            surface_first.is_some_and(|c| c.normal.dot(Vec3::Y) > 0.99),
            "the other way round: {surface_first:?}"
        );
        let (away, _) = falling_ball(
            &plane,
            Vec3::ZERO,
            Vec3::new(4.0, 0.35, -3.0),
            Vec3::new(0.0, 6.0, 0.0),
        );
        assert!(
            away.is_none(),
            "a ball leaving the plane got a contact: {away:?}"
        );
    }

    #[test]
    fn test_speculative_contact_approaching() {
        // Two spheres approaching each other — should produce a contact
        let shape = ColliderShape::Sphere(SphereShape { radius: 0.5 });

        let contact = Gjk::speculative_contact(
            &shape,
            Vec3::new(-5.0, 0.0, 0.0),
            Quat::IDENTITY,
            Vec3::new(10.0, 0.0, 0.0),
            1.0,
            &shape,
            Vec3::new(5.0, 0.0, 0.0),
            Quat::IDENTITY,
            Vec3::new(-10.0, 0.0, 0.0),
            1.0,
            1.0,
        );

        assert!(
            contact.is_some(),
            "Speculative contact missed approaching spheres"
        );
    }

    /// A body within the skin closes the rest of the gap — so that it touches, and the touching
    /// path's contacts (which carry friction) take it from there — and its contact still reads as
    /// speculative: `-0.0 < 0.0` is false, so a zero gap written as `-0.0` was taken by the solver
    /// for a resting contact — with friction at the body's centre, which stopped a ball landing
    /// on a slope dead instead of letting the next step roll it.
    #[test]
    fn a_speculative_contact_inside_the_skin_closes_the_rest_and_is_still_negative() {
        let ball = ColliderShape::Sphere(SphereShape { radius: 0.3 });
        let floor = ColliderShape::Box(BoxShape {
            half_extents: Vec3::new(5.0, 0.1, 5.0),
        });
        let c = Gjk::speculative_contact(
            &floor,
            Vec3::new(0.0, -0.1, 0.0),
            Quat::IDENTITY,
            Vec3::ZERO,
            0.0,
            &ball,
            Vec3::new(0.0, 0.305, 0.0),
            Quat::IDENTITY,
            Vec3::new(0.0, -1.0, 0.0),
            5.0,
            1.0 / 60.0,
        )
        .expect("5 mm away at 1 m/s: it arrives this step");
        assert!(
            c.penetration < 0.0,
            "a 5 mm gap read as touching: {}",
            c.penetration
        );
        assert!(
            (c.penetration + 0.005).abs() < 5e-4,
            "inside the skin it closes the 5 mm: {}",
            c.penetration
        );
    }

    /// The repro that motivated rewriting CA: a swept box with a LATERAL OFFSET.
    ///
    /// CA used to work only for a head-on approach. Two unit boxes with B at x=5 and A
    /// swept along +X reported no hit at all for any offset ≥ 0.05, because `distance()`
    /// over-reports the gap at the exact touching iterate, the step then carried A into
    /// overlap, and the separation certificate rejected the sweep from there.
    ///
    /// The analytic TOI is the same for every offset with |z| < 1.0, because contact is
    /// face-to-face at x = 4.5: (4.5 - 0.5) / 20 = 0.2.
    #[test]
    fn ca_box_sweep_with_lateral_offset_finds_the_toi() {
        let shape = ColliderShape::Box(BoxShape {
            half_extents: Vec3::splat(0.5),
        });
        for z in [0.0f32, 0.05, 0.2, 0.4, 0.6, 0.9] {
            let hit = Gjk::conservative_advancement(
                &shape,
                Vec3::new(0.0, 0.0, z),
                Quat::IDENTITY,
                Vec3::new(20.0, 0.0, 0.0),
                &shape,
                Vec3::new(5.0, 0.0, 0.0),
                Quat::IDENTITY,
                Vec3::ZERO,
                1.0,
            );
            let (toi, normal) = hit.unwrap_or_else(|| {
                panic!("offset z={z} sweeps straight into the box and must report a TOI")
            });
            assert!(
                (toi - 0.2).abs() < 5e-3,
                "z={z}: TOI {toi} should be 0.2 (face contact at x=4.5)"
            );
            assert!(
                normal.x < -0.99,
                "z={z}: impact normal should be -x, got {normal:?}"
            );
        }

        // Beyond the combined half-extents there is no z-overlap: a genuine miss.
        let miss = Gjk::conservative_advancement(
            &shape,
            Vec3::new(0.0, 0.0, 1.05),
            Quat::IDENTITY,
            Vec3::new(20.0, 0.0, 0.0),
            &shape,
            Vec3::new(5.0, 0.0, 0.0),
            Quat::IDENTITY,
            Vec3::ZERO,
            1.0,
        );
        assert!(
            miss.is_none(),
            "a sweep that passes beside the box must report no hit"
        );
    }

    /// Analytic oracle. Sphere-sphere TOI has a closed form, so this pins the numeric
    /// answer rather than a plausibility band: centres touch at separation r+r = 1, so
    /// with A starting 10 apart in x at 10 u/s and offset z, toi = (10 - sqrt(1 - z²)) / 10.
    #[test]
    fn ca_sphere_sweep_matches_the_closed_form() {
        let shape = ColliderShape::Sphere(SphereShape { radius: 0.5 });
        for z in [0.0f32, 0.3, 0.6, 0.8] {
            let expected = (10.0 - (1.0f32 - z * z).sqrt()) / 10.0;
            let (toi, _) = Gjk::conservative_advancement(
                &shape,
                Vec3::new(-5.0, 0.0, z),
                Quat::IDENTITY,
                Vec3::new(10.0, 0.0, 0.0),
                &shape,
                Vec3::new(5.0, 0.0, 0.0),
                Quat::IDENTITY,
                Vec3::ZERO,
                2.0,
            )
            .unwrap_or_else(|| panic!("z={z} must produce an impact"));
            assert!(
                (toi - expected).abs() < 5e-3,
                "z={z}: TOI {toi} should match the closed form {expected}"
            );
        }
    }

    /// The invariant CA exists to provide, stated directly: the reported TOI is *before*
    /// contact, never past it. A late TOI is how a CCD routine lets a body tunnel.
    #[test]
    fn ca_toi_is_conservative_never_late() {
        let shape = ColliderShape::Box(BoxShape {
            half_extents: Vec3::splat(0.5),
        });
        for z in [0.0f32, 0.3, 0.7] {
            let vel = Vec3::new(20.0, 0.0, 0.0);
            let start = Vec3::new(0.0, 0.0, z);
            let (toi, _) = Gjk::conservative_advancement(
                &shape,
                start,
                Quat::IDENTITY,
                vel,
                &shape,
                Vec3::new(5.0, 0.0, 0.0),
                Quat::IDENTITY,
                Vec3::ZERO,
                1.0,
            )
            .expect("impact");

            let just_before = start + vel * (toi - 1e-3).max(0.0);
            assert!(
                !Gjk::test_collision(
                    &shape,
                    just_before,
                    Quat::IDENTITY,
                    &shape,
                    Vec3::new(5.0, 0.0, 0.0),
                    Quat::IDENTITY
                ),
                "z={z}: the shapes must still be apart just before the reported TOI"
            );
        }
    }

    /// A pair already overlapping at t=0 has a TOI of 0 — including when both are
    /// stationary, which the old velocity early-out reported as a miss.
    #[test]
    fn ca_initial_overlap_reports_zero_toi() {
        let shape = ColliderShape::Box(BoxShape {
            half_extents: Vec3::splat(0.5),
        });
        for vel in [Vec3::ZERO, Vec3::new(10.0, 0.0, 0.0)] {
            let (toi, _) = Gjk::conservative_advancement(
                &shape,
                Vec3::ZERO,
                Quat::IDENTITY,
                vel,
                &shape,
                Vec3::new(0.3, 0.0, 0.0),
                Quat::IDENTITY,
                Vec3::ZERO,
                1.0,
            )
            .unwrap_or_else(|| panic!("overlapping at t=0 with vel={vel:?} is a hit, not a miss"));
            assert_eq!(toi, 0.0);
        }
    }

    /// A contact landing exactly on the horizon must be reported. The old code incremented
    /// `t` and then rejected `t > max_t`, dropping it.
    #[test]
    fn ca_reports_a_contact_that_lands_exactly_at_max_t() {
        let shape = ColliderShape::Sphere(SphereShape { radius: 0.5 });
        // A at x=-5 closing at 10 u/s touches at t = 0.9 exactly.
        let hit = Gjk::conservative_advancement(
            &shape,
            Vec3::new(-5.0, 0.0, 0.0),
            Quat::IDENTITY,
            Vec3::new(10.0, 0.0, 0.0),
            &shape,
            Vec3::new(5.0, 0.0, 0.0),
            Quat::IDENTITY,
            Vec3::ZERO,
            0.9,
        );
        assert!(
            hit.is_some(),
            "a contact exactly at max_t must not be dropped"
        );
    }

    #[test]
    fn test_conservative_advancement_sphere_sphere_toi() {
        // First-ever coverage for the exact-TOI primitive (previously dead + untested).
        // A(r=0.5) at x=-5 moving +10; B(r=0.5) at x=+5 at rest. Surfaces touch when
        // the centres are r+r=1.0 apart, i.e. after A travels 10-1=9 units at 10 u/s
        // ⇒ TOI = 0.9 s. Closed-form so a future decision to WIRE this into the CCD
        // narrowphase rests on a validated primitive, not an assumption.
        let shape = ColliderShape::Sphere(SphereShape { radius: 0.5 });
        let hit = Gjk::conservative_advancement(
            &shape,
            Vec3::new(-5.0, 0.0, 0.0),
            Quat::IDENTITY,
            Vec3::new(10.0, 0.0, 0.0),
            &shape,
            Vec3::new(5.0, 0.0, 0.0),
            Quat::IDENTITY,
            Vec3::ZERO,
            2.0,
        );
        let (toi, normal) = hit.expect("CA must find the sphere-sphere impact within max_t");
        assert!(
            (toi - 0.9).abs() < 0.02,
            "TOI wrong: {toi} (expected ≈ 0.9)"
        );
        // Was `normal.x.abs() > 0.99`, which the `Vec3::X` fallback `distance()` emits for a
        // near-zero gap satisfies just as well — a vacuous assertion. The true B→A axis is
        // -X, so pin the sign: this is what proves the `reliable_n` carry-back works.
        assert!(
            normal.x < -0.99,
            "impact normal must be -x (B→A), got {normal:?}"
        );

        // Separating (moving apart) ⇒ no impact.
        let miss = Gjk::conservative_advancement(
            &shape,
            Vec3::new(-5.0, 0.0, 0.0),
            Quat::IDENTITY,
            Vec3::new(-10.0, 0.0, 0.0),
            &shape,
            Vec3::new(5.0, 0.0, 0.0),
            Quat::IDENTITY,
            Vec3::ZERO,
            2.0,
        );
        assert!(
            miss.is_none(),
            "separating spheres must not report an impact"
        );
    }

    #[test]
    fn test_compute_face_normal_follows_winding_not_origin() {
        // Regression (EPA face orientation): the face normal must come from the
        // stored winding order a→b→c (right-hand rule), NOT from a "point away
        // from the origin" heuristic. Here the triangle is wound so the
        // right-hand-rule normal is +Z, yet the whole face sits just BELOW the
        // origin (z < 0) — the situation a shallow/grazing contact creates, with
        // the origin on the OUTER side of the closest face. The old code computed
        // normal·v_a = -0.01 < 0 and flipped the normal to -Z (inward), which is
        // what corrupted shallow contacts (normal pointing the wrong way / wrong
        // faces marked visible during expansion). The winding normal must stay +Z.
        let mk = |x: f32, y: f32, z: f32| SupportPoint {
            v: Vec3::new(x, y, z),
            a: Vec3::ZERO,
            b: Vec3::ZERO,
        };
        let simplex = [
            mk(0.0, 0.0, -0.01),
            mk(1.0, 0.0, -0.01),
            mk(0.0, 1.0, -0.01),
        ];
        let n = Gjk::compute_face_normal(&simplex, 0, 1, 2);
        assert!(
            n.z > 0.9,
            "face normal must follow winding a→b→c (expected ≈ +Z), got {:?}",
            n
        );
        // Reversing the winding must flip the normal (proves it is winding-driven,
        // not origin-driven — both windings sit on the same side of the origin).
        let n_rev = Gjk::compute_face_normal(&simplex, 0, 2, 1);
        assert!(
            n_rev.z < -0.9,
            "reversed winding must flip the normal, got {:?}",
            n_rev
        );
    }

    #[test]
    fn test_epa_shallow_contact_normal_outward() {
        // Behaviour guard for the EPA fix: a very shallow box/box overlap must
        // still yield a positive penetration and a normal along the separating
        // axis (±X), pointing consistently — never inward and never NaN.
        let shape = ColliderShape::Box(BoxShape {
            half_extents: Vec3::new(1.0, 1.0, 1.0),
        });
        // Overlap of only 0.02 along X (origin sits very close to the closest
        // Minkowski face — the regime that tripped the origin heuristic).
        let contact = Gjk::get_contact(
            &shape,
            Vec3::ZERO,
            Quat::IDENTITY,
            &shape,
            Vec3::new(1.98, 0.0, 0.0),
            Quat::IDENTITY,
        )
        .expect("EPA must produce a contact for a shallow overlap");

        assert!(
            contact.penetration > 0.0 && contact.penetration < 0.1,
            "shallow penetration should be small and positive, got {}",
            contact.penetration
        );
        assert!(contact.normal.is_finite(), "normal must be finite");
        assert!(
            (contact.normal.length() - 1.0).abs() < 1e-3,
            "normal must be unit length, got {}",
            contact.normal.length()
        );
        assert!(
            contact.normal.x.abs() > 0.99,
            "separating axis should be X, got normal {:?}",
            contact.normal
        );
    }

    #[test]
    fn test_speculative_contact_separating() {
        // Two spheres moving apart — should NOT produce a contact
        let shape = ColliderShape::Sphere(SphereShape { radius: 0.5 });

        let contact = Gjk::speculative_contact(
            &shape,
            Vec3::new(-5.0, 0.0, 0.0),
            Quat::IDENTITY,
            Vec3::new(-10.0, 0.0, 0.0),
            1.0,
            &shape,
            Vec3::new(5.0, 0.0, 0.0),
            Quat::IDENTITY,
            Vec3::new(10.0, 0.0, 0.0),
            1.0,
            1.0,
        );

        assert!(
            contact.is_none(),
            "Speculative contact incorrectly fired for separating shapes"
        );
    }
}
