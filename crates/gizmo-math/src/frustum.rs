use crate::aabb::Aabb;
use glam::{DVec4, Mat4, Vec3A, Vec4};

// ---------------------------------------------------------------------------
// Intersection result
// ---------------------------------------------------------------------------

/// Result of classifying a volume against a frustum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intersection {
    /// Completely outside the frustum — safe to cull.
    Outside,
    /// Partially overlapping — cannot cull, must recurse or draw.
    Partial,
    /// Completely inside the frustum — children can skip plane tests.
    Inside,
}

// ---------------------------------------------------------------------------
// Plane
// ---------------------------------------------------------------------------

/// A normalized half-space plane: `normal · X + distance = 0`.
/// Points where `normal · X + distance > 0` are on the "positive" side.
///
/// One plane is not normalized: [`Plane::UNBOUNDED`], which bounds nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plane {
    /// Unit-length plane normal — zero for [`Plane::UNBOUNDED`].
    pub normal: Vec3A,
    /// Signed distance from the origin along the normal.
    pub distance: f32,
}

impl Plane {
    /// A plane that bounds nothing: every point is on its positive side (zero normal, distance
    /// `+∞`). What a plane comes out as when its coefficients do not say where it is — see
    /// [`from_coefficients`](Self::from_coefficients) and [`Frustum::from_matrix`].
    ///
    /// A culling test must never invent a boundary. The fallback used to be `+Z, d = 0` — a real
    /// plane through the origin — so a frustum whose far plane came out degenerate culled every
    /// object with `z < 0`, which is half of any world.
    pub const UNBOUNDED: Self = Self {
        normal: Vec3A::ZERO,
        distance: f32::INFINITY,
    };

    /// Constructs a plane from raw (possibly unnormalized) coefficients `(x, y, z, w)`.
    /// Normalizes so that `normal` is always unit-length.
    ///
    /// A zero (or non-finite) normal names no plane, and gives [`Plane::UNBOUNDED`]. Only that:
    /// a *short* normal is still a direction, and normalizing it in `f64` loses nothing. (This
    /// used to treat any `|normal|² < 1e-10` as degenerate — an absolute threshold on a quantity
    /// whose scale is the caller's. A view-projection's far plane has `|normal| = n / (f − n)`,
    /// which for a 0.1 m near and a 20 km far is 5·10⁻⁶: under the threshold, so that frustum
    /// lost its far plane to the fallback.)
    #[inline]
    pub fn from_coefficients(x: f32, y: f32, z: f32, w: f32) -> Self {
        Self::from_dvec4(Vec4::new(x, y, z, w).as_dvec4())
    }

    fn from_dvec4(c: DVec4) -> Self {
        let len = c.truncate().length();
        if !len.is_finite() || len == 0.0 || !c.w.is_finite() {
            return Self::UNBOUNDED;
        }
        Self {
            normal: Vec3A::new((c.x / len) as f32, (c.y / len) as f32, (c.z / len) as f32),
            distance: (c.w / len) as f32,
        }
    }

    /// The plane `a + sign·b` of two rows of an `f32` view-projection, or [`Plane::UNBOUNDED`]
    /// when the rows do not determine it.
    ///
    /// The rows' entries carry `f32` rounding, up to `2⁻²⁴` of each. When `a` and `b` nearly
    /// cancel, what is left of the normal can be mostly that rounding: a perspective's far plane
    /// is `row3 − row2`, two rows equal to within `n / (f − n)`. So the normal is kept only when it
    /// is [`RESOLVED`](Self::RESOLVED) times longer than the rounding it could hold — direction
    /// known to 0.1 % — and otherwise the plane culls nothing. That is conservative by
    /// construction (the GPU clips at that plane anyway); a plane known to a few percent is not:
    /// tilted by a degree over a 20 km far plane, it cuts hundreds of metres into the frustum.
    fn between(a: DVec4, b: DVec4, sign: f64) -> Self {
        /// Unit roundoff of `f32`.
        const ROUNDING: f64 = 1.0 / 16_777_216.0;
        let c = a + b * sign;
        let doubt = ROUNDING * (a.truncate().length() + b.truncate().length());
        if c.truncate().length() <= Self::RESOLVED * doubt {
            return Self::UNBOUNDED;
        }
        Self::from_dvec4(c)
    }

    /// How many times longer than its possible rounding a plane's normal must be for
    /// [`Frustum::from_matrix`] to use it. See [`between`](Self::between).
    const RESOLVED: f64 = 1000.0;

    /// Signed distance from the plane to `pt`.
    /// Positive = in front of (positive side of) the plane.
    #[inline]
    pub fn signed_distance(self, pt: Vec3A) -> f32 {
        self.normal.dot(pt) + self.distance
    }

    /// Returns the "positive vertex" of the AABB — the corner furthest along
    /// the plane normal. Used in conservative AABB–frustum tests.
    #[inline]
    fn positive_vertex(self, aabb: Aabb) -> Vec3A {
        Vec3A::select(self.normal.cmpgt(Vec3A::ZERO), aabb.max, aabb.min)
    }

    /// Returns the "negative vertex" of the AABB — the corner furthest
    /// against the plane normal.
    #[inline]
    fn negative_vertex(self, aabb: Aabb) -> Vec3A {
        Vec3A::select(self.normal.cmpgt(Vec3A::ZERO), aabb.min, aabb.max)
    }
}

// ---------------------------------------------------------------------------
// Frustum
// ---------------------------------------------------------------------------

/// Six-plane view frustum extracted from a combined Projection × View matrix.
///
/// Plane extraction follows Gribb & Hartmann (2001) and works for both
/// right-handed and left-handed projection conventions.
///
/// NDC convention: WGPU / Vulkan / DX12 (Z ∈ [0, 1]).
/// For OpenGL (Z ∈ [−1, 1]) swap the near-plane extraction (see comments).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frustum {
    /// `[left, right, bottom, top, near, far]` — normals point into the frustum, so a
    /// point inside is on the positive side of all six.
    pub planes: [Plane; 6],
}

impl Frustum {
    /// Extracts the frustum planes from a Projection × View (VP) matrix.
    ///
    /// Uses the Gribb–Hartmann method: each plane is a linear combination of
    /// the matrix rows, requiring no trigonometry and working with any
    /// well-formed projection.
    ///
    /// **NDC assumed:** Z ∈ [0, 1] (WGPU, Vulkan, DirectX).  
    /// For OpenGL Z ∈ [−1, 1], change the near plane to `r3 + r2`.
    #[inline]
    pub fn from_matrix(vp: &Mat4) -> Self {
        let r0 = vp.row(0); // X column in clip space
        let r1 = vp.row(1); // Y column
        let r2 = vp.row(2); // Z column
        let r3 = vp.row(3); // W column (homogeneous)

        // In `f64`, each from the rows it is a sum of: the far plane is a difference of two rows
        // that can agree to within a few millionths, and `Plane::between` decides whether what
        // is left of them is a plane at all.
        let [r0, r1, r2, r3] = [r0, r1, r2, r3].map(Vec4::as_dvec4);
        Self {
            planes: [
                Plane::between(r3, r0, 1.0),          // Left:   w + x ≥ 0
                Plane::between(r3, r0, -1.0),         // Right:  w - x ≥ 0
                Plane::between(r3, r1, 1.0),          // Bottom: w + y ≥ 0
                Plane::between(r3, r1, -1.0),         // Top:    w - y ≥ 0
                Plane::between(DVec4::ZERO, r2, 1.0), // Near: z ≥ 0 (Z∈[0,1])
                Plane::between(r3, r2, -1.0),         // Far:    w - z ≥ 0
            ],
        }
    }

    /// Returns the six frustum planes as a slice.
    #[inline]
    pub fn planes(&self) -> &[Plane; 6] {
        &self.planes
    }

    // -----------------------------------------------------------------------
    // Sphere test
    // -----------------------------------------------------------------------

    /// Tests whether a sphere (center + radius) is visible.
    ///
    /// Culls if the sphere center is more than `radius` behind any plane.
    /// This is a conservative test — no false negatives, some false positives
    /// near corners.
    #[inline]
    pub fn intersects_sphere(&self, center: impl Into<Vec3A>, radius: f32) -> bool {
        let c = center.into();
        self.planes.iter().all(|p| p.signed_distance(c) >= -radius)
    }

    // -----------------------------------------------------------------------
    // OBB tests
    // -----------------------------------------------------------------------

    /// Returns `true` if an Oriented Bounding Box (OBB) intersects the frustum.
    ///
    /// The OBB is defined by its center, half-extents (from center to faces),
    /// and its rotation quaternion. This is a fast conservative test based on
    /// projecting the OBB extents onto each frustum plane normal.
    #[inline]
    pub fn intersects_obb(
        &self,
        center: impl Into<Vec3A>,
        half_extents: impl Into<Vec3A>,
        rotation: glam::Quat,
    ) -> bool {
        self.test_obb(center, half_extents, rotation) != Intersection::Outside
    }

    /// Full OBB–frustum classification: `Outside`, `Partial`, or `Inside`.
    #[inline]
    pub fn test_obb(
        &self,
        center: impl Into<Vec3A>,
        half_extents: impl Into<Vec3A>,
        rotation: glam::Quat,
    ) -> Intersection {
        let center = center.into();
        let extents = half_extents.into();

        // Extract local axes of the OBB from the rotation quaternion
        let rot_mat = glam::Mat3A::from_quat(rotation);
        let axis_x = rot_mat.x_axis;
        let axis_y = rot_mat.y_axis;
        let axis_z = rot_mat.z_axis;

        let mut all_inside = true;

        for plane in &self.planes {
            // Compute the projected "radius" of the OBB along the plane's normal
            let r = extents.x * plane.normal.dot(axis_x).abs()
                + extents.y * plane.normal.dot(axis_y).abs()
                + extents.z * plane.normal.dot(axis_z).abs();

            let d = plane.signed_distance(center);

            // If the OBB's center is further behind the plane than its projected radius,
            // the OBB is completely outside the frustum.
            if d < -r {
                return Intersection::Outside;
            }
            // If the center is within the radius distance of the plane, it crosses the boundary.
            if d < r {
                all_inside = false;
            }
        }

        if all_inside {
            Intersection::Inside
        } else {
            Intersection::Partial
        }
    }

    // -----------------------------------------------------------------------
    // AABB tests
    // -----------------------------------------------------------------------

    /// Full AABB–frustum classification: `Outside`, `Partial`, or `Inside`.
    ///
    /// Uses the positive/negative vertex (p/n-vertex) method — 2 dot products
    /// per plane instead of 8 corner transforms.
    ///
    /// - **Outside**: positive vertex is behind any plane → fully culled.
    /// - **Inside**: negative vertex is in front of every plane → fully contained.
    /// - **Partial**: otherwise.
    #[inline]
    pub fn test_aabb(&self, aabb: Aabb) -> Intersection {
        if aabb.is_empty() {
            return Intersection::Outside;
        }

        let mut all_inside = true;

        for plane in &self.planes {
            // p-vertex: the corner most along the normal.
            // If even this corner is behind the plane → completely outside.
            if plane.signed_distance(plane.positive_vertex(aabb)) < 0.0 {
                return Intersection::Outside;
            }
            // n-vertex: the corner most against the normal.
            // If it is behind the plane → not fully inside.
            if plane.signed_distance(plane.negative_vertex(aabb)) < 0.0 {
                all_inside = false;
            }
        }

        if all_inside {
            Intersection::Inside
        } else {
            Intersection::Partial
        }
    }

    /// Returns `true` if the AABB is at least partially visible (not culled).
    ///
    /// Only the p-vertex test — the one that can say "outside". It used to go through
    /// [`test_aabb`](Self::test_aabb), which also tests every plane's n-vertex to tell `Inside`
    /// from `Partial`, an answer this question throws away: twice the plane work for the same
    /// bool, for the camera and each of four shadow cascades, per mesh, per frame. Same decision
    /// bit for bit (NaN included): the p-vertex comparison is unchanged, only the discarded half is
    /// gone. Not a measured frame-time win on its own — the draw path's cost was elsewhere (see
    /// `MotionHistory`) — just less work for the same answer.
    #[inline]
    pub fn intersects_aabb(&self, aabb: Aabb) -> bool {
        if aabb.is_empty() {
            return false;
        }
        // `!any(< 0)`, not `all(>= 0)`: the same predicate `test_aabb` uses, so a NaN distance
        // decides the same way it did.
        !self
            .planes
            .iter()
            .any(|plane| plane.signed_distance(plane.positive_vertex(aabb)) < 0.0)
    }

    // -----------------------------------------------------------------------
    // BVH / hierarchical culling helpers
    // -----------------------------------------------------------------------

    /// Faster AABB visibility test that skips planes that the parent already
    /// passed (used in BVH traversal with plane masking).
    ///
    /// `plane_mask` is a bitmask of the 6 planes to test (bit `i` = plane `i`).
    /// Planes already known to fully contain the parent can be masked out.
    ///
    /// Returns `(Intersection, out_mask)` where `out_mask` can be passed to
    /// child nodes — planes where the child is fully inside are cleared.
    #[inline]
    pub fn test_aabb_masked(&self, aabb: Aabb, plane_mask: u8) -> (Intersection, u8) {
        if aabb.is_empty() {
            return (Intersection::Outside, 0);
        }

        let mut all_inside = true;
        let mut out_mask = 0u8;

        for (i, plane) in self.planes.iter().enumerate() {
            let bit = 1u8 << i;
            if plane_mask & bit == 0 {
                // Parent was already fully inside this plane; skip.
                continue;
            }
            if plane.signed_distance(plane.positive_vertex(aabb)) < 0.0 {
                return (Intersection::Outside, 0);
            }
            if plane.signed_distance(plane.negative_vertex(aabb)) < 0.0 {
                all_inside = false;
                out_mask |= bit; // Still need to test children against this plane.
            }
            // else: fully inside this plane — don't propagate to children.
        }

        let result = if all_inside {
            Intersection::Inside
        } else {
            Intersection::Partial
        };
        (result, out_mask)
    }

    /// Full plane mask — test all 6 planes (use as the root mask for BVH traversal).
    pub const FULL_MASK: u8 = 0b0011_1111;
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// The ground a shadow can reach in a view, seen down the light: what the view's volume covers when every
/// point of it is slid along the light without end, which is the view's eight corners projected onto a plane
/// across the light. A shadow caster can darken something in the view only if it lies over that ground too —
/// [`may_shadow`](Self::may_shadow). An exact test of the projections, conservative as a cull must be: the
/// light is taken to run both ways without end, and nothing in between to stop it.
///
/// A shadow map fitted round a view takes in far more than this: the cascades are fitted to a sphere round the
/// view's corners so their texels do not crawl as it turns (`gizmo-renderer`'s `csm`), and a strategy game's
/// view, looking down at a slant, is a wide wedge that such a sphere covers twice over. Every caster in the
/// map's box was drawn into it — 1 203 against the 638 objects in view, in Aevum on a phone.
#[derive(Clone, Debug, PartialEq)]
pub struct ShadowReach {
    /// Across the light: the plane's two axes.
    u: Vec3A,
    v: Vec3A,
    /// The view's corners in that plane, a convex polygon counter-clockwise.
    hull: Vec<glam::Vec2>,
}

impl ShadowReach {
    /// The view whose eight `corners` are given (any order), lit along `light` (the way the light travels).
    pub fn new(corners: [Vec3A; 8], light: Vec3A) -> Self {
        let l = light.normalize_or(Vec3A::NEG_Y);
        let u = l.any_orthonormal_vector();
        let v = l.cross(u);
        let hull = convex_hull(
            corners
                .iter()
                .map(|c| glam::Vec2::new(c.dot(u), c.dot(v)))
                .collect(),
        );
        Self { u, v, hull }
    }

    /// Whether a caster in `aabb` can shadow anything in the view: its own projection meets the view's.
    pub fn may_shadow(&self, aabb: Aabb) -> bool {
        if aabb.is_empty() || self.hull.len() < 3 {
            return !aabb.is_empty();
        }
        let corners: Vec<glam::Vec2> = (0..8)
            .map(|i| {
                let c = Vec3A::new(
                    if i & 1 == 0 { aabb.min.x } else { aabb.max.x },
                    if i & 2 == 0 { aabb.min.y } else { aabb.max.y },
                    if i & 4 == 0 { aabb.min.z } else { aabb.max.z },
                );
                glam::Vec2::new(c.dot(self.u), c.dot(self.v))
            })
            .collect();
        let shape = convex_hull(corners);
        // Two convex polygons meet unless an edge of one has the other wholly on its outer side.
        !(separates(&self.hull, &shape) || separates(&shape, &self.hull))
    }
}

/// Where a caster must be to shadow a part of a view: that part, and everything between it and the light.
///
/// [`ShadowReach`] takes the light to run both ways without end, which a whole view's casters hardly tell:
/// what is past the view lies under the ground. A cascade's part is a slice across the view, and most of a
/// scene is past it: a shoal nine metres off was drawn into the three cascades before it.
#[derive(Clone, Debug, PartialEq)]
pub struct CasterSpace {
    planes: Vec<Plane>,
}

impl CasterSpace {
    /// Of the part of a view whose `corners` are given — its near side's four (two by two: left and right of
    /// the bottom, then of the top), then its far side's — lit along `light`, the way the light travels, and
    /// `slack` metres wider every way.
    ///
    /// What the corners do not determine bounds nothing: a near side that is the eye itself, a light with no
    /// direction.
    #[must_use]
    pub fn new(corners: [Vec3A; 8], light: Vec3A, slack: f32) -> Self {
        let mut planes = Vec::with_capacity(12);
        let light = light.normalize_or_zero();
        let finite = corners.iter().all(|c| c.is_finite()) && slack.is_finite();
        if light == Vec3A::ZERO || !finite {
            return Self { planes };
        }
        let middle = corners.iter().fold(Vec3A::ZERO, |a, c| a + *c) / 8.0;
        let size = (corners.iter()).fold(0.0f32, |m, c| m.max((*c - middle).length()));
        let mut bound = |normal: Vec3A| {
            // As far out as the farthest corner, so that all of them are inside whatever was rounded.
            let least = (corners.iter()).fold(f32::INFINITY, |m, c| m.min(normal.dot(*c)));
            planes.push(Plane {
                normal,
                distance: slack - least,
            });
        };
        // The part's own sides, but for those the way to the light leads out through.
        for [a, b, c, d] in [
            [0, 1, 2, 3],
            [4, 5, 6, 7],
            [0, 2, 4, 6],
            [1, 3, 5, 7],
            [0, 1, 4, 5],
            [2, 3, 6, 7],
        ] {
            let [a, b, c, d] = [a, b, c, d].map(|i: usize| corners[i]);
            // (By its diagonals, which the eye's own corner leaves whole.)
            let across = (d - a).cross(c - b);
            if across.length() <= size * size * 1e-6 {
                continue;
            }
            let mut normal = across.normalize();
            if normal.dot(middle - (a + b + c + d) * 0.25) < 0.0 {
                normal = -normal;
            }
            if normal.dot(light) <= 0.0 {
                bound(normal);
            }
        }
        // And its outline, seen down the light.
        let (u, v) = {
            let u = light.any_orthonormal_vector();
            (u, light.cross(u))
        };
        let hull = convex_hull(
            (corners.iter())
                .map(|c| glam::Vec2::new(c.dot(u), c.dot(v)))
                .collect(),
        );
        if hull.len() >= 3 {
            for (i, p) in hull.iter().enumerate() {
                let along = hull[(i + 1) % hull.len()] - *p;
                let inward = (v * along.x - u * along.y).normalize_or_zero();
                if inward != Vec3A::ZERO {
                    bound(inward);
                }
            }
        }
        Self { planes }
    }

    /// Whether what is in `aabb` can shadow anything in the part: true of all that can, and of a box past
    /// one of its edges.
    #[inline]
    #[must_use]
    pub fn may_shadow(&self, aabb: Aabb) -> bool {
        (self.planes.iter()).all(|p| p.signed_distance(p.positive_vertex(aabb)) >= 0.0)
    }
}

/// Whether an edge of the counter-clockwise polygon `a` has all of `b` on its outer side.
fn separates(a: &[glam::Vec2], b: &[glam::Vec2]) -> bool {
    if a.len() < 3 {
        return false;
    }
    (0..a.len()).any(|i| {
        let (p, q) = (a[i], a[(i + 1) % a.len()]);
        let outward = glam::Vec2::new(q.y - p.y, p.x - q.x);
        b.iter().all(|&x| (x - p).dot(outward) > 0.0)
    })
}

/// The convex hull of `points`, counter-clockwise (Andrew's monotone chain). Fewer than three distinct points
/// give what there is.
fn convex_hull(mut points: Vec<glam::Vec2>) -> Vec<glam::Vec2> {
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    if points.len() < 3 {
        return points;
    }
    let cross = |o: glam::Vec2, a: glam::Vec2, b: glam::Vec2| (a - o).perp_dot(b - o);
    let mut hull: Vec<glam::Vec2> = Vec::with_capacity(points.len() * 2);
    for pass in 0..2 {
        let start = hull.len();
        let ordered: Box<dyn Iterator<Item = &glam::Vec2>> = if pass == 0 {
            Box::new(points.iter())
        } else {
            Box::new(points.iter().rev())
        };
        for &p in ordered {
            while hull.len() >= start + 2
                && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0
            {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    hull
}

#[cfg(test)]
mod shadow_reach_tests {
    use super::*;
    use glam::{Mat4, Vec3};

    /// A camera at (0, 10, 10) looking down at the origin, seeing 40 m deep.
    fn view() -> (Mat4, Frustum) {
        let vp = Mat4::perspective_rh(0.8, 1.6, 0.5, 40.0)
            * Mat4::look_at_rh(Vec3::new(0.0, 10.0, 10.0), Vec3::ZERO, Vec3::Y);
        (vp, Frustum::from_matrix(&vp))
    }

    fn corners(vp: Mat4) -> [Vec3A; 8] {
        let inv = vp.inverse();
        std::array::from_fn(|i| {
            let ndc = Vec3::new(
                if i & 1 == 0 { -1.0 } else { 1.0 },
                if i & 2 == 0 { -1.0 } else { 1.0 },
                if i & 4 == 0 { 0.0 } else { 1.0 },
            );
            Vec3A::from(inv.project_point3(ndc))
        })
    }

    fn cube(at: Vec3) -> Aabb {
        Aabb::from_center_half_extents(Vec3A::from(at), Vec3A::splat(0.5))
    }

    /// All that shadows a point of a slice is kept, wherever on the way to the light it stands; and what lies
    /// past the slice, or between the slice and a light that comes from behind it, is not.
    #[test]
    fn what_can_shadow_a_slice_is_between_it_and_the_light() {
        let (vp, _) = view();
        let all = corners(vp);
        let eye = Vec3A::new(0.0, 10.0, 10.0);
        // The view from the eye to a quarter of its depth, and from there to a half.
        let slice = |from: f32, to: f32| -> [Vec3A; 8] {
            std::array::from_fn(|i| {
                let far = all[(i & 3) + 4];
                eye + (far - eye) * if i < 4 { from } else { to }
            })
        };
        for (from, to) in [(0.0, 0.25), (0.25, 0.5)] {
            let part = slice(from, to);
            for light in [
                Vec3A::NEG_Y,
                Vec3A::new(0.3, -0.8, -0.4).normalize(),
                Vec3A::new(-0.9, -0.1, 0.6).normalize(),
                Vec3A::new(0.0, -10.0, -10.0).normalize(),
            ] {
                let space = CasterSpace::new(part, light, 0.01);
                // (Everything inside is a mix of the corners.)
                for n in 0..500u32 {
                    let share = |k: u32| ((n * (k + 3) * 7919) % 101) as f32 / 100.0;
                    let (x, y, z) = (share(0), share(1), share(2));
                    let side = |o: usize| {
                        let low = part[o].lerp(part[o + 1], x);
                        low.lerp(part[o + 2].lerp(part[o + 3], x), y)
                    };
                    let seen = side(0).lerp(side(4), z);
                    for up in [0.0, 0.5, 7.0, 300.0] {
                        let at = seen - light * up;
                        let tiny = Aabb::from_center_half_extents(at, Vec3A::splat(1e-3));
                        assert!(space.may_shadow(tiny), "{light:?}: {up} m up from {seen:?}");
                    }
                    let past = seen + light * 80.0;
                    let tiny = Aabb::from_center_half_extents(past, Vec3A::splat(1e-3));
                    assert!(!space.may_shadow(tiny), "{light:?}: past {seen:?}");
                }
            }
        }
        // A light from over the shoulder: what is farther than the slice shadows nothing in it.
        let ahead = Vec3A::new(0.0, -10.0, -10.0).normalize();
        let near = CasterSpace::new(slice(0.0, 0.25), ahead, 0.01);
        let farther = cube(Vec3::from(eye + ahead * 20.0));
        assert!(!near.may_shadow(farther));
        assert!(ShadowReach::new(slice(0.0, 0.25), ahead).may_shadow(farther));
        // Nothing to go by: everything may.
        let none = CasterSpace::new([Vec3A::NAN; 8], ahead, 0.0);
        assert!(none.may_shadow(farther));
        assert!(CasterSpace::new(all, Vec3A::ZERO, 0.0).may_shadow(farther));
    }

    /// In view: yes. Above the view, out of it: yes when the light falls onto what is in view. Beside the view
    /// with the light straight down: no — its shadow lands beside it. Slanted toward the view: yes.
    #[test]
    fn a_caster_reaches_the_view_only_where_its_shadow_can_land() {
        let (vp, f) = view();
        let down = ShadowReach::new(corners(vp), Vec3A::NEG_Y);
        assert!(down.may_shadow(cube(Vec3::ZERO)));
        let above = cube(Vec3::new(0.0, 60.0, 0.0));
        assert!(
            !f.intersects_aabb(above) && down.may_shadow(above),
            "out of view, its shadow falls into it"
        );
        let beside = cube(Vec3::new(60.0, 0.0, 0.0));
        assert!(
            !f.intersects_aabb(beside) && !down.may_shadow(beside),
            "its shadow lands beside the view"
        );
        let slant = ShadowReach::new(corners(vp), Vec3A::new(-1.0, -0.2, 0.0));
        assert!(
            slant.may_shadow(beside),
            "slanted toward the view, it reaches it"
        );
    }

    /// Never "no" where the line through the box's centre along the light enters the view: sampled.
    #[test]
    fn it_never_culls_a_caster_whose_shadow_can_enter_the_view() {
        let (vp, f) = view();
        let mut rng = 0x2545_f491_u32;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            (rng as f32 / u32::MAX as f32) * 2.0 - 1.0
        };
        let (mut kept, mut culled) = (0, 0);
        for _ in 0..3000 {
            let dir = Vec3::new(next(), next() - 0.6, next()).normalize_or(Vec3::NEG_Y);
            let reach = ShadowReach::new(corners(vp), Vec3A::from(dir));
            let at = Vec3::new(next() * 70.0, next() * 40.0, next() * 70.0);
            // (the box's centre along the line, against every plane: a box test can say "in" for a box that is
            // only beside a corner)
            let inside = |p: Vec3| {
                f.planes
                    .iter()
                    .all(|pl| pl.signed_distance(Vec3A::from(p)) >= 0.0)
            };
            let enters = (-3000..3000).any(|i| inside(at + dir * i as f32 * 0.05));
            if reach.may_shadow(cube(at)) {
                kept += 1;
            } else {
                culled += 1;
                assert!(
                    !enters,
                    "culled a caster at {at} whose line along {dir} enters the view"
                );
            }
        }
        assert!(
            culled > 300 && kept > 300,
            "it decides both ways: {kept} kept, {culled} culled"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{Frustum, Intersection, Plane};
    use crate::aabb::Aabb;
    use glam::{Mat4, Vec3, Vec3A};

    // Shared camera setup: eye at Z=8, looking towards -Z.
    fn make_frustum() -> Frustum {
        let view = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 8.0), Vec3::ZERO, Vec3::Y);
        let proj = Mat4::perspective_rh(std::f32::consts::FRAC_PI_4, 1.0, 0.1, 100.0);
        Frustum::from_matrix(&(proj * view))
    }

    // --- Plane tests ---

    #[test]
    fn plane_signed_distance() {
        // XY plane (normal +Z, d = 0)
        let p = Plane::from_coefficients(0.0, 0.0, 1.0, 0.0);
        assert!((p.signed_distance(Vec3A::new(0.0, 0.0, 5.0)) - 5.0).abs() < 1e-5);
        assert!((p.signed_distance(Vec3A::new(0.0, 0.0, -3.0)) + 3.0).abs() < 1e-5);
    }

    #[test]
    fn plane_degenerate_normal() {
        // A zero normal names no plane: it bounds nothing rather than falling back to a real one.
        let p = Plane::from_coefficients(0.0, 0.0, 0.0, 1.0);
        assert_eq!(p, Plane::UNBOUNDED);
        for at in [
            Vec3A::new(0.0, 0.0, -1.0e6),
            Vec3A::new(3.0, -2.0, 1.0e6),
            Vec3A::ZERO,
        ] {
            assert!(p.signed_distance(at) >= 0.0);
        }
    }

    #[test]
    fn a_short_normal_is_still_a_plane() {
        // The far plane of a 0.1 m / 20 km perspective has |normal| ≈ 5e-6. It used to be taken
        // for degenerate (|n|² < 1e-10) and replaced by `+Z, d = 0`.
        let p = Plane::from_coefficients(0.0, 0.0, -5.0e-6, 0.1);
        assert!((p.normal - Vec3A::NEG_Z).length() < 1e-6, "{p:?}");
        assert!((p.distance - 20_000.0).abs() < 1.0, "{p:?}");
    }

    /// A camera with a 0.1 m near plane and a 20 km far plane sees what is in front of it.
    ///
    /// Its far plane is `row3 − row2` of the view-projection, two rows equal to within
    /// `n / (f − n) = 5·10⁻⁶`. That fell under the old absolute degeneracy threshold and became
    /// `+Z, d = 0`, so the frustum culled every box with `z < 0`: in `gizmo`'s own frame, 14 611 of
    /// a static city's 14 620 objects, all in plain view. Found measuring that city's frame cost
    /// (`a_static_city_frame_full_cpu_cost`, 2026-11-18).
    #[test]
    fn a_wide_depth_range_keeps_what_is_in_front() {
        let cam = Vec3::new(0.0, 60.0, 80.0);
        let forward = Vec3::new(0.0, -0.12, -1.0).normalize();
        for (near, far) in [
            (0.1, 20_000.0),
            (0.01, 100_000.0),
            (0.5, 20_000.0),
            (0.1, 2_000.0),
        ] {
            let vp = Mat4::perspective_rh(1.2, 16.0 / 9.0, near, far)
                * Mat4::look_to_rh(cam, forward, Vec3::Y);
            let f = Frustum::from_matrix(&vp);
            for ahead in [10.0f32, 100.0, 1_000.0, 0.9 * far] {
                let at = cam + forward * ahead;
                let b = Aabb::new(at - Vec3::splat(1.0), at + Vec3::splat(1.0));
                assert!(
                    f.intersects_aabb(b),
                    "near {near}, far {far}: a box {ahead} m ahead was culled"
                );
            }
            // And behind, beside and above it, still out.
            for off in [
                cam - forward * 50.0,
                cam + Vec3::new(5_000.0, 0.0, -10.0),
                cam + Vec3::new(0.0, 5_000.0, -10.0),
            ] {
                let b = Aabb::new(off - Vec3::splat(1.0), off + Vec3::splat(1.0));
                assert!(
                    !f.intersects_aabb(b),
                    "near {near}, far {far}: a box at {off} was kept"
                );
            }
        }
    }

    /// Where the depth range is narrow enough for the far plane to be known, it still culls.
    #[test]
    fn a_narrow_depth_range_still_culls_past_the_far_plane() {
        let vp = Mat4::perspective_rh(1.0, 1.0, 0.1, 100.0)
            * Mat4::look_to_rh(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y);
        let f = Frustum::from_matrix(&vp);
        assert_ne!(f.planes()[5], Plane::UNBOUNDED);
        assert!(f.intersects_aabb(Aabb::new(
            Vec3::new(-1.0, -1.0, -91.0),
            Vec3::new(1.0, 1.0, -89.0)
        )));
        assert!(!f.intersects_aabb(Aabb::new(
            Vec3::new(-1.0, -1.0, -151.0),
            Vec3::new(1.0, 1.0, -149.0)
        )));
    }

    // --- Visibility ---

    #[test]
    fn aabb_fully_inside() {
        let frustum = make_frustum();
        let cube = Aabb::new(Vec3::splat(-0.5), Vec3::splat(0.5));
        assert_eq!(frustum.test_aabb(cube), Intersection::Inside);
    }

    #[test]
    fn aabb_behind_camera_outside() {
        let frustum = make_frustum();
        // Camera at Z=8 looking toward -Z; Z > 8 is behind near plane.
        let behind = Aabb::new(Vec3::new(-1.0, -1.0, 10.0), Vec3::new(1.0, 1.0, 12.0));
        assert_eq!(frustum.test_aabb(behind), Intersection::Outside);
    }

    #[test]
    fn aabb_beyond_far_plane_outside() {
        let frustum = make_frustum();
        // Far plane at depth 100 from camera (Z = 8 − 100 = −92).
        let far = Aabb::new(Vec3::new(-1.0, -1.0, -105.0), Vec3::new(1.0, 1.0, -95.0));
        assert_eq!(frustum.test_aabb(far), Intersection::Outside);
    }

    #[test]
    fn aabb_enclosing_frustum_is_partial() {
        let frustum = make_frustum();
        let huge = Aabb::new(Vec3::splat(-1000.0), Vec3::splat(1000.0));
        assert_eq!(frustum.test_aabb(huge), Intersection::Partial);
    }

    #[test]
    fn aabb_degenerate_point_inside() {
        let frustum = make_frustum();
        // A point (min == max) has zero volume (is_degenerate() == true) but is
        // not strictly empty (is_empty() == false). Thus, the intersection test
        // proceeds and correctly identifies it as inside the frustum.
        let pt = Aabb::new(Vec3::ZERO, Vec3::ZERO);
        assert_eq!(frustum.test_aabb(pt), Intersection::Inside);
    }

    #[test]
    fn aabb_degenerate_point_outside() {
        let frustum = make_frustum();
        let pt = Aabb::new(Vec3::splat(1000.0), Vec3::splat(1000.0));
        assert_eq!(frustum.test_aabb(pt), Intersection::Outside);
    }

    #[test]
    fn aabb_empty_is_outside() {
        let frustum = make_frustum();
        assert_eq!(frustum.test_aabb(Aabb::empty()), Intersection::Outside);
    }

    #[test]
    fn intersects_aabb_convenience() {
        let frustum = make_frustum();
        let inside = Aabb::new(Vec3::splat(-0.5), Vec3::splat(0.5));
        let outside = Aabb::new(Vec3::new(-1.0, -1.0, 10.0), Vec3::new(1.0, 1.0, 12.0));
        assert!(frustum.intersects_aabb(inside));
        assert!(!frustum.intersects_aabb(outside));
    }

    // --- Sphere tests ---

    #[test]
    fn sphere_inside_frustum() {
        let frustum = make_frustum();
        assert!(frustum.intersects_sphere(Vec3::ZERO, 0.5));
    }

    #[test]
    fn sphere_outside_frustum() {
        let frustum = make_frustum();
        // Center well behind near plane, radius too small to reach
        assert!(!frustum.intersects_sphere(Vec3::new(0.0, 0.0, 50.0), 0.1));
    }

    #[test]
    fn sphere_straddles_plane() {
        let frustum = make_frustum();
        // Large sphere centered behind camera but radius large enough to overlap
        assert!(frustum.intersects_sphere(Vec3::new(0.0, 0.0, 9.0), 5.0));
    }

    // --- Masked test ---

    #[test]
    fn masked_test_skip_all_planes() {
        let frustum = make_frustum();
        // mask = 0: skip all planes → result is always Inside
        let outside = Aabb::new(Vec3::splat(1000.0), Vec3::splat(2000.0));
        let (result, _) = frustum.test_aabb_masked(outside, 0);
        assert_eq!(result, Intersection::Inside, "zero mask skips all tests");
    }

    #[test]
    fn masked_test_full_mask_matches_unmasked() {
        let frustum = make_frustum();
        let cube = Aabb::new(Vec3::splat(-0.5), Vec3::splat(0.5));
        let unmasked = frustum.test_aabb(cube);
        let (masked, _) = frustum.test_aabb_masked(cube, Frustum::FULL_MASK);
        assert_eq!(unmasked, masked);
    }
}
