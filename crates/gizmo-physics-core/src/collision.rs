//! Contact data produced by the narrowphase, and the per-step events built from it.
//!
//! Two layers live here. [`ContactPoint`] and [`ContactManifold`] are what the
//! constraint solver consumes: geometry plus the accumulated impulses that survive
//! from one step to the next (warm-starting), capped at four points per pair.
//! [`CollisionEvent`], [`TriggerEvent`] and [`FractureEvent`] are the read-only
//! notifications a game reads afterwards; they carry [`BodyHandle`]s and copies of
//! the solved contacts, never borrows into the solver's state.
//!
//! Lengths in this module are metric (metres). Unless an individual item says
//! otherwise, a position is world-space and a `normal` points from body A toward
//! body B.

use crate::BodyHandle;
use gizmo_math::Vec3;

// ============================================================================
//  ContactPoint
// ============================================================================

/// A single contact point between two colliding bodies.
///
/// `normal` always points **from body A toward body B** (the separating
/// direction for body A).  Both `local_point_*` fields are populated by the
/// dispatcher for warm-starting the constraint solver across frames.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize, Default)]
pub struct ContactPoint {
    /// World-space contact position (midpoint on the contact surface).
    pub point: Vec3,
    /// Contact normal, pointing from A to B (unit vector).
    pub normal: Vec3,
    /// Penetration depth. Positive for a real overlap (discrete contact); a
    /// **negative** value marks a *speculative* CCD contact and encodes the
    /// separation gap the solver may close this step (see `Gjk::speculative_contact`).
    pub penetration: f32,
    /// `point` expressed in body A's local space (set by the dispatcher).
    pub local_point_a: Vec3,
    /// `point` expressed in body B's local space (set by the dispatcher).
    pub local_point_b: Vec3,
    /// Accumulated normal impulse — reused for warm-starting.
    pub normal_impulse: f32,
    /// Accumulated tangential impulse — reused for warm-starting.
    pub tangent_impulse: Vec3,
    /// Whether the contact was sliding when the last step that solved it ended: its tangential speed
    /// then above the solver's static-friction threshold. It decides static or dynamic friction for
    /// the next step's sweeps, and travels with the warm-start impulses. `false` for a new contact.
    #[serde(default)]
    pub sliding: bool,
}

// ============================================================================
//  ContactPoints
// ============================================================================

/// An opaque, fixed-capacity collection of the solved contact points carried by
/// a [`CollisionEvent`] (at most [`CAPACITY`](Self::CAPACITY)).
///
/// The backing storage is a stack-allocated inline array (no heap allocation).
/// The concrete container type is an **implementation detail** and is
/// deliberately *not* part of the public API, so it can change without a
/// breaking release. Interact with it through the inherent methods,
/// `IntoIterator` (by value or by reference), `FromIterator`, or indexing.
///
/// That promise covers the iterators too, which is the part that is easy to leak:
/// iterating by reference yields [`std::slice::Iter`] (std's own type, so nothing
/// third-party escapes), and iterating by value yields the equally opaque
/// [`ContactPointsIter`]. Neither names the backing container.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContactPoints(arrayvec::ArrayVec<ContactPoint, 4>);

impl ContactPoints {
    /// Maximum number of contact points an event can hold.
    pub const CAPACITY: usize = 4;

    /// Create an empty set.
    #[inline]
    pub fn new() -> Self {
        Self(arrayvec::ArrayVec::new())
    }

    /// Number of contact points currently stored.
    #[inline]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` if there are no contact points.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Append a contact point. Silently ignored when already at
    /// [`CAPACITY`](Self::CAPACITY) points.
    #[inline]
    pub fn push(&mut self, contact: ContactPoint) {
        // Dropping the overflow point is intentional (a manifold caps at 4), but a trace
        // makes the loss visible when investigating a "missing" contact.
        if self.0.try_push(contact).is_err() {
            tracing::trace!(
                capacity = Self::CAPACITY,
                "ContactPoints already at capacity; dropping extra contact point"
            );
        }
    }

    /// The first contact point, if any.
    #[inline]
    pub fn first(&self) -> Option<&ContactPoint> {
        self.0.first()
    }

    /// Iterate over the contact points by reference.
    #[inline]
    pub fn iter(&self) -> std::slice::Iter<'_, ContactPoint> {
        self.0.iter()
    }

    /// View the contact points as a slice.
    #[inline]
    pub fn as_slice(&self) -> &[ContactPoint] {
        &self.0
    }
}

impl std::ops::Index<usize> for ContactPoints {
    type Output = ContactPoint;
    #[inline]
    fn index(&self, index: usize) -> &ContactPoint {
        &self.0[index]
    }
}

impl<'a> IntoIterator for &'a ContactPoints {
    type Item = &'a ContactPoint;
    type IntoIter = std::slice::Iter<'a, ContactPoint>;
    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl IntoIterator for ContactPoints {
    type Item = ContactPoint;
    type IntoIter = ContactPointsIter;
    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        ContactPointsIter(self.0.into_iter())
    }
}

/// By-value iterator over a [`ContactPoints`] set, yielding the points in insertion
/// order. Created by `ContactPoints`' [`IntoIterator`] impl.
///
/// Opaque for the same reason [`ContactPoints`] is: naming the backing container's
/// own by-value iterator here would put a third-party type back on this crate's
/// public surface, and an associated type cannot be changed after 1.0 without a 2.0.
///
/// Implements [`DoubleEndedIterator`], [`ExactSizeIterator`] and
/// [`FusedIterator`](std::iter::FusedIterator).
#[derive(Debug, Clone)]
pub struct ContactPointsIter(arrayvec::IntoIter<ContactPoint, 4>);

impl Iterator for ContactPointsIter {
    type Item = ContactPoint;
    #[inline]
    fn next(&mut self) -> Option<ContactPoint> {
        self.0.next()
    }
    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl DoubleEndedIterator for ContactPointsIter {
    #[inline]
    fn next_back(&mut self) -> Option<ContactPoint> {
        self.0.next_back()
    }
}

// `size_hint` above is forwarded from the backing iterator, which reports an exact
// (len, Some(len)) — so the default `len()` is correct and needs no override.
impl ExactSizeIterator for ContactPointsIter {}

// The backing iterator does not *declare* `FusedIterator` (arrayvec 0.7 omits the impl),
// but it behaves that way: its cursor only advances and its length only shrinks, so once
// it has returned `None` it returns `None` forever. This impl is therefore ours to assert
// rather than to forward, and `contact_points_iter_is_fused` pins the behaviour down.
impl std::iter::FusedIterator for ContactPointsIter {}

// ── Seal assertions (compile-time) ──────────────────────────────────────────
//
// Each coerces the trait's own function item to a fn pointer with the return type spelled
// out, so it type-checks only while the associated `IntoIter` is exactly the named type.
// Checked on every build of the crate, not only under `cfg(test)`.
//
// By value: the iterator must be OURS. This is the seal — the line used to read
// `arrayvec::IntoIter<ContactPoint, 4>`, a 0.x type on the default public surface.
const _: fn(ContactPoints) -> ContactPointsIter = <ContactPoints as IntoIterator>::into_iter;
// By reference: already std's `slice::Iter`, so no newtype is needed — verified, not assumed.
const _: fn(&'static ContactPoints) -> std::slice::Iter<'static, ContactPoint> =
    <&'static ContactPoints as IntoIterator>::into_iter;

impl FromIterator<ContactPoint> for ContactPoints {
    #[inline]
    fn from_iter<I: IntoIterator<Item = ContactPoint>>(iter: I) -> Self {
        let mut out = arrayvec::ArrayVec::new();
        for contact in iter.into_iter().take(Self::CAPACITY) {
            out.push(contact);
        }
        Self(out)
    }
}

// ============================================================================
//  ContactManifold
// ============================================================================

/// Up to four contact points between a pair of bodies, along with the
/// combined material properties needed by the constraint solver.
///
/// # Contact limit & point selection
///
/// Physics engines conventionally cap manifolds at **4 points** because that
/// is the minimum required to fully constrain a convex face-face contact.
/// When a 5th point would be added we keep the configuration that maximises
/// the contact area while retaining the deepest point:
///
/// 1. Always keep the deepest point (most important for penetration resolution).
/// 2. Fill the remaining 3 slots by greedily maximising the minimum distance
///    to any already-selected point (farthest-point heuristic — O(n) per slot).
///
/// This gives a good approximation of the convex hull of the contact patch
/// without an expensive full hull computation.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ContactManifold {
    /// The lower-id body of the pair: [`ContactManifold::new`] swaps its two
    /// arguments when necessary so that `entity_a.id() <= entity_b.id()`, which is
    /// what lets a cache keyed with either ordering find the same manifold.
    ///
    /// `new` normalises the *handles* only. It never inspects or re-orients
    /// `contacts` (there are none yet at that point), so a producer whose
    /// narrowphase A/B order differs from the id order has to flip its own
    /// normals to keep the A→B convention pointing from `entity_a` to `entity_b`.
    pub entity_a: BodyHandle,
    /// The higher-id body of the pair; see [`entity_a`](Self::entity_a) for the
    /// ordering rule. Nothing rejects a self-pair: hand `new` the same handle
    /// twice and both fields hold it.
    pub entity_b: BodyHandle,
    /// The contact points, conventionally at most 4.
    ///
    /// Four is what [`add_contact`](Self::add_contact) enforces and what the solver is
    /// tuned for — but it is a convention here, not an invariant. `gizmo-physics-rigid`'s
    /// pipeline assigns the narrowphase's buffer to this field directly rather than going
    /// through `add_contact`, and that buffer is uncapped: box–plane emits one point per
    /// penetrating corner (up to 8) and a compound collider concatenates its sub-pairs.
    /// The solver handles the surplus — it chunks by contact count rather than assuming 4 —
    /// so read this field's length, never assume it.
    pub contacts: Vec<ContactPoint>,
    /// Combined dynamic friction coefficient (geometric mean of both materials).
    pub friction: f32,
    /// Combined static friction coefficient.
    pub static_friction: f32,
    /// Combined coefficient of restitution (max of both materials).
    pub restitution: f32,
    /// Combined resistance to rolling for the pair. Zero unless a material asks for it, and
    /// zero is exactly the behaviour that existed before it.
    pub rolling_friction: f32,
    /// Number of consecutive physics frames this manifold has been alive.
    /// Incremented by the pipeline each frame; reset when the collision ends.
    pub lifetime: u32,
    /// How deep a point of this pair may rest in the other without being pushed out, metres: the
    /// solver uses the smaller of this and its own slop. `gizmo-physics-rigid`'s pipeline sets the
    /// pair's own, which is less for a thin body — the solver's 5 mm let a 2 mm coin rest wholly
    /// inside the floor. Infinite by default: the solver's slop, as before the field existed.
    pub slop: f32,
}

impl ContactManifold {
    /// Create a new manifold.  Entity order is normalised (lower id → entity_a)
    /// so that cache lookups with either ordering always hit.
    pub fn new(entity_a: BodyHandle, entity_b: BodyHandle) -> Self {
        let (entity_a, entity_b) = if entity_a.id() <= entity_b.id() {
            (entity_a, entity_b)
        } else {
            (entity_b, entity_a)
        };
        Self {
            entity_a,
            entity_b,
            // Deliberately NOT `with_capacity(4)`. The one production caller
            // (`gizmo-physics-rigid`'s pipeline) hands the narrowphase's own contact buffer
            // straight into `contacts` by move, so a pre-allocation here would be malloc'd and
            // then dropped unread on every colliding pair, every substep. The remaining callers
            // push afterwards, and the first push on an empty `Vec<ContactPoint>` lands on
            // capacity 4 anyway (`RawVec::MIN_NON_ZERO_CAP` is 4 for element sizes above one
            // byte), so they are unaffected. `Vec::new()` itself does not allocate.
            contacts: Vec::new(),
            // Sensible defaults; overwritten by the pipeline using
            // PhysicsMaterial::combine before the solver runs.
            friction: 0.5,
            static_friction: 0.5,
            restitution: 0.3,
            // Zero, unlike its neighbours: those defaults stand in for a real material and
            // this one has no old behaviour to stand in for. A manifold that never reaches
            // `PhysicsMaterial::combine` must roll exactly as it did before the field existed.
            rolling_friction: 0.0,
            lifetime: 0,
            slop: f32::INFINITY,
        }
    }

    /// Add `contact` to the manifold, warm-starting from any existing point
    /// that is within `MERGE_RADIUS` in world space.
    ///
    /// If the manifold is already at capacity (4 points) and no merge occurs,
    /// the 5-point set is reduced back to 4 using the area-maximisation
    /// heuristic described in the type-level docs.
    pub fn add_contact(&mut self, contact: ContactPoint) {
        const MERGE_RADIUS_SQ: f32 = 0.02 * 0.02;

        // ── Warm-start merge ─────────────────────────────────────────────
        for existing in &mut self.contacts {
            if (existing.point - contact.point).length_squared() < MERGE_RADIUS_SQ {
                // Update geometry but preserve accumulated impulses.
                let saved_normal = existing.normal_impulse;
                let saved_tangent = existing.tangent_impulse;
                *existing = contact;
                existing.normal_impulse = saved_normal;
                existing.tangent_impulse = saved_tangent;
                return;
            }
        }

        // ── Fast path: still room ────────────────────────────────────────
        if self.contacts.len() < 4 {
            self.contacts.push(contact);
            return;
        }

        // ── Reduce 5 → 4 with area-maximisation heuristic ────────────────
        // Build a temporary 5-element array on the stack.
        let mut pool = [ContactPoint::default(); 5];
        pool[..4].copy_from_slice(&self.contacts);
        pool[4] = contact;

        self.contacts.clear();
        self.contacts.extend_from_slice(&select_4_contacts(&pool));
    }

    /// Remove all contact points (does **not** reset `lifetime`).
    pub fn clear(&mut self) {
        self.contacts.clear();
    }

    /// Returns `true` if the manifold has not been refreshed within
    /// `max_lifetime` frames — i.e. the collision pair has separated.
    pub fn is_stale(&self, max_lifetime: u32) -> bool {
        self.lifetime > max_lifetime
    }
}

// ============================================================================
//  4-point selection
// ============================================================================

/// Reduce `pool` (exactly 5 elements) to the 4 points that maximise the
/// contact area:
///
/// 1. Pick the deepest point (index of maximum `penetration`).
/// 2. Pick the point farthest from #1.
/// 3. Pick the point farthest from the line #1–#2.
/// 4. Pick the point that maximises the triangle area of the remaining set.
///
/// This is equivalent to a greedy farthest-point sampling and runs in O(1)
/// (fixed pool size of 5).
fn select_4_contacts(pool: &[ContactPoint; 5]) -> [ContactPoint; 4] {
    // Step 1 — deepest point.
    let i0 = (0..5)
        .max_by(|&a, &b| pool[a].penetration.total_cmp(&pool[b].penetration))
        .unwrap();

    // Step 2 — farthest from i0.
    let p0 = pool[i0].point;
    let i1 = (0..5)
        .filter(|&i| i != i0)
        .max_by(|&a, &b| {
            (pool[a].point - p0)
                .length_squared()
                .total_cmp(&(pool[b].point - p0).length_squared())
        })
        .unwrap();

    // Step 3 — farthest from the line p0–p1.
    let p1 = pool[i1].point;
    let seg = (p1 - p0).normalize_or_zero();
    let i2 = (0..5)
        .filter(|&i| i != i0 && i != i1)
        .max_by(|&a, &b| {
            dist_sq_to_line(pool[a].point, p0, seg).total_cmp(&dist_sq_to_line(
                pool[b].point,
                p0,
                seg,
            ))
        })
        .unwrap();

    // Step 4 — the remaining point that maximises the area of the
    // quadrilateral formed by the 4 selected points.
    //
    // When the contact patch is coplanar (common case: face-on-face) the
    // volume-based heuristic degenerates to zero.  Instead, compute the
    // sum of triangle areas from the candidate to every pair of
    // already-selected points.  This always picks the point that keeps
    // the contact patch as spread-out as possible.
    let p2 = pool[i2].point;
    let i3 = (0..5)
        .filter(|&i| i != i0 && i != i1 && i != i2)
        .max_by(|&a, &b| {
            let score = |idx: usize| -> f32 {
                let q = pool[idx].point;
                // Sum of cross-product magnitudes gives a good proxy for
                // how much area the candidate adds to the patch.
                (q - p0).cross(q - p1).length_squared()
                    + (q - p1).cross(q - p2).length_squared()
                    + (q - p2).cross(q - p0).length_squared()
            };
            score(a).total_cmp(&score(b))
        })
        .unwrap();

    [pool[i0], pool[i1], pool[i2], pool[i3]]
}

/// Squared distance from `point` to the infinite line through `origin` along
/// unit direction `dir`.
#[inline]
fn dist_sq_to_line(point: Vec3, origin: Vec3, dir: Vec3) -> f32 {
    let d = point - origin;
    let along = dir * d.dot(dir);
    (d - along).length_squared()
}

// ============================================================================
//  Event types
// ============================================================================

/// Whether a collision pair has just begun, is ongoing, or has ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CollisionEventType {
    /// First frame the pair is in contact: a solid pair's contact reaches zero depth, or the solve
    /// holds the two at one that was speculative; a trigger is overlapped, or entered within the
    /// substep. A pair found only by a speculative contact — near, closing, but not yet met — sends
    /// nothing until it meets, and nothing at all if it never does.
    Started,
    /// Pair was already in contact last frame.
    Persisting,
    /// Pair is no longer in contact — sent only for a pair that sent `Started`.
    Ended,
}

/// Emitted every physics step for each solid collision pair.
#[derive(Debug, Clone)]
pub struct CollisionEvent {
    /// One of the two bodies in contact. Unlike [`ContactManifold`], this type has
    /// no constructor and performs no id normalisation — the pair is stored in
    /// whatever order the producer used, so do not assume `entity_a.id()` is the
    /// smaller one.
    pub entity_a: BodyHandle,
    /// The other body of the pair; see [`entity_a`](Self::entity_a) regarding order.
    pub entity_b: BodyHandle,
    /// Which phase of the pair's life this event reports.
    ///
    /// [`CollisionEventType::Ended`] is emitted for the step in which the pair
    /// stopped overlapping, so there is nothing left to solve: the engine's own
    /// pipeline emits those events with an **empty** `contact_points`.
    pub event_type: CollisionEventType,
    /// Solved contact points (populated after constraint resolution).
    pub contact_points: ContactPoints,
}

/// Emitted for trigger (non-solid) collider overlaps.
#[derive(Debug, Clone)]
pub struct TriggerEvent {
    /// The entity whose collider has `is_trigger = true`.
    pub trigger_entity: BodyHandle,
    /// The other collider in the overlap. Nothing here says it is *not* itself a
    /// trigger — when two trigger colliders overlap, which one lands in which
    /// field is the producer's choice, not a property of this type.
    pub other_entity: BodyHandle,
    /// Whether the overlap began this step, is continuing, or has just ended.
    /// A trigger overlap is never solved, so no contact data accompanies it.
    pub event_type: CollisionEventType,
}

/// Emitted when a rigid body's fracture threshold is exceeded.
#[derive(Debug, Clone, Copy)]
pub struct FractureEvent {
    /// The body that exceeded its own fracture threshold. Both sides of one impact
    /// can exceed theirs, in which case the engine emits two events for the same
    /// collision — one per body — rather than a single paired event.
    pub entity: BodyHandle,
    /// World-space position of the impact, in metres. The engine's producers use
    /// the position of the pair's strongest contact, not the body's centre.
    pub impact_point: Vec3,
    /// Strength of the impact, to be compared against the body's fracture threshold.
    ///
    /// Despite the name this is an **impulse, not a force**: both producers in
    /// `gizmo-physics-rigid` (`destruction.rs`, and the pipeline's island loop) fill
    /// it from [`ContactPoint::normal_impulse`] — newton-seconds accumulated over
    /// the step — and compare it against `RigidBody::fracture_threshold` in those
    /// same units. Any threshold you compare it against must be in impulse units too.
    pub impact_force: f32,
}

// ============================================================================
//  Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn make_entity(id: u32) -> BodyHandle {
        BodyHandle::from_id(id)
    }

    fn pt(x: f32, y: f32, pen: f32) -> ContactPoint {
        ContactPoint {
            point: Vec3::new(x, y, 0.0),
            normal: Vec3::Y,
            penetration: pen,
            ..Default::default()
        }
    }

    // ── ContactPoints iterators (public-surface seal) ─────────────────────

    /// Static proof that the by-value `IntoIter` is a type this crate owns.
    ///
    /// Not a behavioural test: the assertion is the *signature*. `collect()` picks its
    /// output type from the annotation, so this only compiles while
    /// `<ContactPoints as IntoIterator>::IntoIter` is exactly `ContactPointsIter` —
    /// before the seal it was `arrayvec::IntoIter<ContactPoint, 4>` and this body would
    /// not have compiled at all. The two `const _` assertions next to the impl itself
    /// are the always-on version of the same check.
    #[test]
    fn contact_points_into_iter_type_is_ours() {
        let points: ContactPoints = [pt(0.0, 0.0, 1.0)].into_iter().collect();
        let it: ContactPointsIter = points.into_iter();
        // Same claim from the other direction: the trait's associated type, spelled out.
        let _: <ContactPoints as IntoIterator>::IntoIter = it;
    }

    /// Guard (not a proof of the seal): the forwarded iterator still yields every point
    /// in insertion order, and reports its length exactly.
    #[test]
    fn contact_points_into_iter_yields_all_in_order() {
        let src = [
            pt(0.0, 0.0, 1.0),
            pt(1.0, 0.0, 2.0),
            pt(2.0, 0.0, 3.0),
            pt(3.0, 0.0, 4.0),
        ];
        let points: ContactPoints = src.into_iter().collect();

        let it = points.clone().into_iter();
        assert_eq!(it.len(), 4, "ExactSizeIterator::len must be exact");
        assert_eq!(it.size_hint(), (4, Some(4)));

        let collected: Vec<ContactPoint> = points.clone().into_iter().collect();
        assert_eq!(collected, src, "by-value iteration must preserve order");

        // DoubleEndedIterator forwards too.
        let reversed: Vec<ContactPoint> = points.into_iter().rev().collect();
        let mut expected = src;
        expected.reverse();
        assert_eq!(reversed, expected, "rev() must walk the points backwards");
    }

    /// Guard for the hand-written `FusedIterator` impl: arrayvec does not declare that
    /// trait, so `ContactPointsIter` asserts it on the backing iterator's behalf. If the
    /// backing iterator ever stopped returning `None` forever after exhaustion, that impl
    /// would be a lie — this catches it.
    #[test]
    fn contact_points_iter_is_fused() {
        let points: ContactPoints = [pt(0.0, 0.0, 1.0)].into_iter().collect();
        let mut it = points.into_iter();
        assert!(it.next().is_some());
        for _ in 0..3 {
            assert!(
                it.next().is_none(),
                "exhausted iterator must stay exhausted"
            );
            assert_eq!(it.len(), 0);
        }
    }

    /// The by-ref impl needed no change; this pins that down the same way — the
    /// annotation is the assertion.
    #[test]
    fn contact_points_by_ref_iter_is_std_slice_iter() {
        let points: ContactPoints = [pt(0.0, 0.0, 1.0)].into_iter().collect();
        // UFCS on purpose: this must go through the `&ContactPoints` impl, not `iter()`.
        let by_ref: std::slice::Iter<'_, ContactPoint> =
            <&ContactPoints as IntoIterator>::into_iter(&points);
        assert_eq!(by_ref.len(), 1);
        let inherent: std::slice::Iter<'_, ContactPoint> = points.iter();
        assert_eq!(inherent.len(), 1);
    }

    // ── Entity ordering ───────────────────────────────────────────────────

    #[test]
    fn manifold_normalises_entity_order() {
        let e_high = make_entity(10);
        let e_low = make_entity(5);
        let m = ContactManifold::new(e_high, e_low);
        assert_eq!(m.entity_a.id(), 5);
        assert_eq!(m.entity_b.id(), 10);
    }

    #[test]
    fn manifold_same_order_when_already_sorted() {
        let e1 = make_entity(1);
        let e2 = make_entity(2);
        let m = ContactManifold::new(e1, e2);
        assert_eq!(m.entity_a.id(), 1);
        assert_eq!(m.entity_b.id(), 2);
    }

    // ── Warm-start merge ──────────────────────────────────────────────────

    #[test]
    fn warm_start_preserves_impulses_on_merge() {
        let mut m = ContactManifold::new(make_entity(1), make_entity(2));

        let mut first = pt(1.0, 0.0, 0.1);
        first.normal_impulse = 5.0;
        first.tangent_impulse = Vec3::new(1.0, 0.0, 0.0);
        m.add_contact(first);

        // New contact is within the merge radius with updated geometry.
        let updated = pt(1.001, 0.0, 0.2);
        m.add_contact(updated);

        assert_eq!(m.contacts.len(), 1, "near-duplicate should merge, not add");
        assert_eq!(
            m.contacts[0].normal_impulse, 5.0,
            "accumulated normal impulse must be preserved"
        );
        assert_eq!(
            m.contacts[0].tangent_impulse,
            Vec3::new(1.0, 0.0, 0.0),
            "accumulated tangent impulse must be preserved"
        );
        assert!(
            (m.contacts[0].penetration - 0.2).abs() < 1e-6,
            "geometry (penetration) must be updated"
        );
    }

    // ── Contact capacity & area maximisation ──────────────────────────────

    #[test]
    fn contact_limit_enforced_at_4() {
        let mut m = ContactManifold::new(make_entity(1), make_entity(2));
        // 4 well-separated, equal-depth contacts.
        m.add_contact(pt(0.0, 0.0, 1.0));
        m.add_contact(pt(10.0, 0.0, 1.0));
        m.add_contact(pt(0.0, 10.0, 1.0));
        m.add_contact(pt(10.0, 10.0, 1.0));
        assert_eq!(m.contacts.len(), 4);

        // 5th point — shallow, near point #0; should be the one dropped.
        m.add_contact(pt(0.5, 0.5, 0.1));
        assert_eq!(m.contacts.len(), 4, "must stay at 4 contacts");

        // The shallow interloper should not survive.
        assert!(
            !m.contacts
                .iter()
                .any(|c| (c.penetration - 0.1).abs() < 1e-6),
            "shallowest near-duplicate contact should be dropped"
        );
    }

    #[test]
    fn deepest_contact_always_retained() {
        let mut m = ContactManifold::new(make_entity(1), make_entity(2));
        m.add_contact(pt(0.0, 0.0, 0.5));
        m.add_contact(pt(1.0, 0.0, 0.5));
        m.add_contact(pt(0.0, 1.0, 0.5));
        m.add_contact(pt(1.0, 1.0, 0.5));

        // Add a new point with extreme penetration.
        m.add_contact(pt(0.5, 0.5, 99.0));

        assert!(
            m.contacts
                .iter()
                .any(|c| (c.penetration - 99.0).abs() < 1e-6),
            "deepest contact must always be retained"
        );
    }

    // ── Staleness ─────────────────────────────────────────────────────────

    #[test]
    fn is_stale_respects_lifetime() {
        let mut m = ContactManifold::new(make_entity(1), make_entity(2));
        assert!(!m.is_stale(3));
        m.lifetime = 4;
        assert!(m.is_stale(3));
        m.lifetime = 3;
        assert!(!m.is_stale(3));
    }

    // ── Clear ─────────────────────────────────────────────────────────────

    #[test]
    fn clear_removes_contacts_but_not_lifetime() {
        let mut m = ContactManifold::new(make_entity(1), make_entity(2));
        m.add_contact(pt(0.0, 0.0, 1.0));
        m.lifetime = 7;
        m.clear();
        assert!(m.contacts.is_empty(), "contacts should be cleared");
        assert_eq!(m.lifetime, 7, "lifetime must not be touched by clear()");
    }

    // ── select_4_contacts ─────────────────────────────────────────────────

    #[test]
    fn select_4_keeps_deepest_and_maximises_spread() {
        // Arrange 5 points: 4 at corners of a 10×10 square (depth 1.0)
        // and one very deep point at the centre.
        let pool = [
            pt(0.0, 0.0, 1.0),
            pt(10.0, 0.0, 1.0),
            pt(0.0, 10.0, 1.0),
            pt(10.0, 10.0, 1.0),
            pt(5.0, 5.0, 5.0), // deepest, at centre
        ];
        let result = select_4_contacts(&pool);

        // The deepest point (centre, pen=5.0) must be in the result.
        assert!(
            result.iter().any(|c| (c.penetration - 5.0).abs() < 1e-6),
            "deepest point must be selected"
        );
        // All 4 must be distinct (no duplicates).
        for i in 0..4 {
            for j in (i + 1)..4 {
                assert_ne!(
                    result[i].point, result[j].point,
                    "selected contacts must be distinct"
                );
            }
        }
    }
}
