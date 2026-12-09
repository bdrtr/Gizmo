//! Quickhull: the convex hull of a point cloud, as vertices plus triangles.
//!
//! [`compute_convex_hull`] is the entry point and [`HullFace`] is the working face
//! record it builds hulls out of. Degenerate input never panics and never errors —
//! it comes back with an empty face list, which callers must test for.
//!
//! Where the algorithm has a free choice (which horizon edge first, which vertex
//! gets which output index) it resolves it through ordered containers rather than
//! hash iteration. That is deliberate: hull geometry becomes collider geometry, so
//! a run-to-run change in the output would break same-platform replay and rollback.

use gizmo_math::Vec3;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const EPSILON: f32 = 1e-4;

/// A candidate hull face during a Quickhull build: one triangle, plus the input
/// points still known to lie outside it.
///
/// The build ends when no face has anything left in its
/// [`outside_set`](Self::outside_set).
#[derive(Clone, Debug)]
pub struct HullFace {
    /// The triangle's three corners, as indices into the `points` slice passed to
    /// [`new`](Self::new) and [`distance`](Self::distance) — **not** into
    /// [`ConvexHull::vertices`], which is renumbered only once the build is over.
    ///
    /// The order is the winding that [`normal`](Self::normal) was derived from, so
    /// permuting it invalidates the stored normal.
    pub v: [usize; 3],
    /// Unit normal from the right-hand rule on `v[0] → v[1] → v[2]`.
    ///
    /// A degenerate triangle — repeated or collinear corners, i.e. a cross product
    /// shorter than 1e-8 — is given `Vec3::Y` instead. That keeps the value finite
    /// rather than NaN, at the cost of it being unrelated to the triangle, so
    /// [`distance`](Self::distance) against such a face means nothing.
    ///
    /// Nothing in [`new`](Self::new) orients this outward — it only follows the
    /// winding it was given. [`compute_convex_hull`] orients its four starting faces
    /// itself, by testing the remaining tetrahedron point and rebuilding the face
    /// with a reversed winding when that point turned out to be in front.
    pub normal: Vec3,
    /// Indices — into the same `points` slice as [`v`](Self::v) — of points still
    /// in front of this face's plane.
    ///
    /// Left empty by [`new`](Self::new); the build fills it, assigning each point
    /// to the single face it is farthest in front of, and only counts a point as
    /// outside beyond a tolerance of 1e-4. An empty set does not mean the face
    /// survives: a processed point deletes *every* face it is more than that
    /// tolerance in front of, while it was only ever assigned to one of them.
    pub outside_set: Vec<usize>,
}

impl HullFace {
    /// Build a face from three indices into `points`, taking its plane normal from
    /// the winding `a → b → c`.
    ///
    /// [`outside_set`](Self::outside_set) starts empty — assigning points to it is
    /// the caller's job. A degenerate triangle yields the `Vec3::Y` fallback normal
    /// described on [`normal`](Self::normal) rather than NaN.
    ///
    /// # Panics
    ///
    /// If `a`, `b` or `c` is out of bounds of `points`.
    pub fn new(a: usize, b: usize, c: usize, points: &[Vec3]) -> Self {
        let pa = points[a];
        let pb = points[b];
        let pc = points[c];

        let mut normal = (pb - pa).cross(pc - pa);
        let len = normal.length();
        if len > 1e-8 {
            normal /= len;
        } else {
            normal = Vec3::Y;
        }

        Self {
            v: [a, b, c],
            normal,
            outside_set: Vec::new(),
        }
    }

    /// Signed distance from this face's plane to `p`, positive on the
    /// [`normal`](Self::normal) side (outside the hull under construction).
    ///
    /// The plane is taken through `points[v[0]]`, so `points` must be the same
    /// slice the face was built from — pass a different one and the answer is
    /// silently about a different plane. `normal` is unit length, so this is a true
    /// perpendicular distance in the point cloud's own units, not a scaled one.
    ///
    /// # Panics
    ///
    /// If `v[0]` is out of bounds of `points`.
    pub fn distance(&self, p: Vec3, points: &[Vec3]) -> f32 {
        (p - points[self.v[0]]).dot(self.normal)
    }
}

/// A computed 3D convex hull: a set of vertices and the triangular faces
/// (indices into `vertices`) that bound the hull.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ConvexHull {
    /// The hull's corner points, in the input's own coordinate frame — no transform
    /// is applied and no point is invented, every entry is a point from the input.
    ///
    /// Points strictly inside the hull are dropped, so this is usually shorter than
    /// the input. Its order is deterministic for a given input but is not the
    /// input's order and should be treated as an implementation detail; use
    /// [`faces`](Self::faces) to say anything about which vertex is which.
    ///
    /// In every degenerate case (see [`compute_convex_hull`]) this instead holds the
    /// collapsed remains of the input — one point, two, or a planar set — and
    /// `faces` is empty.
    pub vertices: Vec<Vec3>,
    /// The bounding triangles, as index triples into [`vertices`](Self::vertices).
    ///
    /// **Empty whenever the input could not form a solid** — fewer than four points,
    /// or points that are all coincident, collinear or coplanar. An empty face list
    /// with a non-empty vertex list is therefore the normal degenerate result, not a
    /// bug, and consumers have to handle it:
    /// [`Raycast::ray_shape`](crate::Raycast::ray_shape) falls back to the hull's
    /// AABB in that case, which is a strictly looser shape.
    pub faces: Vec<[u32; 3]>,
}

/// Computes an exact 3D Convex Hull using the Quickhull algorithm.
///
/// The result's vertices are input points, unchanged and in the input's coordinate
/// frame; points strictly inside the hull are discarded, except in the degenerate
/// cases below, where the input is passed through instead.
///
/// # Degenerate input
///
/// This never panics and never returns an error. Every input that cannot bound a
/// volume comes back with **empty [`faces`](ConvexHull::faces)** and a reduced
/// vertex list, so callers must test `faces.is_empty()` instead of assuming a
/// surface exists:
///
/// - fewer than 4 points → the input verbatim;
/// - all points coincident (within roughly 1e-4) → a single vertex;
/// - collinear → the two endpoints of the segment;
/// - coplanar → the roughly deduplicated planar points.
///
/// # Determinism
///
/// The same input yields the same output on the same platform: the build resolves
/// its free choices through ordered containers rather than hash iteration, which is
/// what keeps a hull-derived collider identical across a replay or a rollback.
#[tracing::instrument(skip_all, name = "convex_hull", fields(point_count = points.len()))]
pub fn compute_convex_hull(points: &[Vec3]) -> ConvexHull {
    if points.len() < 4 {
        // Fallback for very small point sets
        tracing::debug!(
            point_count = points.len(),
            "convex hull input has fewer than 4 points; returning raw points without faces"
        );
        return ConvexHull {
            vertices: points.to_vec(),
            faces: vec![],
        };
    }

    let pts = points;

    let [p0, p1, p2, p3] = match initial_simplex(pts) {
        Ok(corners) => corners,
        Err(flat) => return flat,
    };
    let mut faces = tetrahedron(pts, [p0, p1, p2, p3]);
    assign_outside_points(pts, &mut faces, [p0, p1, p2, p3]);

    // Main Quickhull Loop: while a face has points outside it, the furthest of them joins the hull.
    while let Some(active_face_idx) = faces.iter().position(|f| !f.outside_set.is_empty()) {
        faces = add_point(pts, faces, active_face_idx);
    }

    hull_from_faces(pts, &faces)
}

/// The hull's first four corners — the two extreme points furthest apart, the point furthest from
/// their line, the point furthest from those three's plane — or, for input with no volume, the
/// hull it has instead (`Err`): one vertex, a segment, or the deduplicated planar points.
fn initial_simplex(pts: &[Vec3]) -> Result<[usize; 4], ConvexHull> {
    // 1. Find 6 extreme points
    let mut min_x = 0;
    let mut max_x = 0;
    let mut min_y = 0;
    let mut max_y = 0;
    let mut min_z = 0;
    let mut max_z = 0;

    for i in 1..pts.len() {
        let p = pts[i];
        if p.x < pts[min_x].x {
            min_x = i;
        }
        if p.x > pts[max_x].x {
            max_x = i;
        }
        if p.y < pts[min_y].y {
            min_y = i;
        }
        if p.y > pts[max_y].y {
            max_y = i;
        }
        if p.z < pts[min_z].z {
            min_z = i;
        }
        if p.z > pts[max_z].z {
            max_z = i;
        }
    }

    let extremes = [min_x, max_x, min_y, max_y, min_z, max_z];

    // Find the pair furthest apart
    let mut max_dist_sq = -1.0;
    let mut p0 = 0;
    let mut p1 = 0;
    for &e1 in &extremes {
        for &e2 in &extremes {
            let dist_sq = (pts[e1] - pts[e2]).length_squared();
            if dist_sq > max_dist_sq {
                max_dist_sq = dist_sq;
                p0 = e1;
                p1 = e2;
            }
        }
    }

    if max_dist_sq < 1e-8 {
        tracing::debug!(
            "convex hull input is a single point (all coincident); returning one vertex, no faces"
        );
        return Err(ConvexHull {
            vertices: vec![pts[0]],
            faces: vec![],
        });
    }

    // Find p2 furthest from line p0-p1
    let mut max_dist_line = -1.0;
    let mut p2 = 0;
    // try_normalize: p0==p1 dejenere durumunda normalize() NaN üretirdi; sıfır yön
    // dönerek aşağıdaki mesafe taraması (dist_sq) bozulmadan en uzak noktayı bulur.
    let line_dir = (pts[p1] - pts[p0]).try_normalize().unwrap_or(Vec3::ZERO);
    for i in 0..pts.len() {
        let p = pts[i];
        let v = p - pts[p0];
        let proj = v.dot(line_dir);
        let dist_sq = (v - line_dir * proj).length_squared();
        if dist_sq > max_dist_line {
            max_dist_line = dist_sq;
            p2 = i;
        }
    }

    if max_dist_line < 1e-8 {
        tracing::debug!(
            "convex hull input is collinear; collapsed to a segment (two vertices, no faces)"
        );
        return Err(ConvexHull {
            vertices: vec![pts[p0], pts[p1]],
            faces: vec![],
        });
    }

    // Find p3 furthest from plane p0-p1-p2
    // try_normalize: eşdoğrusal/dejenere üçlüde cross sıfır olur ve normalize() NaN
    // üretirdi; sıfır normal dönerek aşağıdaki `max_dist_plane < 1e-8` kontrolü
    // dejenere durumu güvenle yakalar.
    let plane_normal = (pts[p1] - pts[p0])
        .cross(pts[p2] - pts[p0])
        .try_normalize()
        .unwrap_or(Vec3::ZERO);
    let mut max_dist_plane = -1.0;
    let mut p3 = 0;
    for i in 0..pts.len() {
        let dist = (pts[i] - pts[p0]).dot(plane_normal).abs();
        if dist > max_dist_plane {
            max_dist_plane = dist;
            p3 = i;
        }
    }

    if max_dist_plane < 1e-8 {
        // Points are coplanar, return planar points
        let mut dedup = pts.to_vec();
        dedup.dedup_by(|a, b| {
            (a.x - b.x).abs() < 1e-4 && (a.y - b.y).abs() < 1e-4 && (a.z - b.z).abs() < 1e-4
        });
        tracing::debug!(
            vertex_count = dedup.len(),
            "convex hull input is coplanar; returning a planar polygon without faces"
        );
        return Err(ConvexHull {
            vertices: dedup,
            faces: vec![],
        });
    }

    Ok([p0, p1, p2, p3])
}

/// The tetrahedron on `corners`, each face wound so its normal points away from the fourth corner.
fn tetrahedron(pts: &[Vec3], [p0, p1, p2, p3]: [usize; 4]) -> Vec<HullFace> {
    let mut faces = Vec::new();

    // Ensure normal points OUTWARD.
    // Face 0,1,2: if p3 is in front, flip it to 0,2,1
    let mut f0 = HullFace::new(p0, p1, p2, pts);
    if f0.distance(pts[p3], pts) > 0.0 {
        f0 = HullFace::new(p0, p2, p1, pts);
    }

    let mut f1 = HullFace::new(p0, p3, p1, pts);
    if f1.distance(pts[p2], pts) > 0.0 {
        f1 = HullFace::new(p0, p1, p3, pts);
    }

    let mut f2 = HullFace::new(p1, p3, p2, pts);
    if f2.distance(pts[p0], pts) > 0.0 {
        f2 = HullFace::new(p1, p2, p3, pts);
    }

    let mut f3 = HullFace::new(p2, p3, p0, pts);
    if f3.distance(pts[p1], pts) > 0.0 {
        f3 = HullFace::new(p2, p0, p3, pts);
    }

    faces.push(f0);
    faces.push(f1);
    faces.push(f2);
    faces.push(f3);
    faces
}

/// Every point but the corners goes to the outside set of the face it is furthest in front of, if
/// any is by more than `EPSILON`.
fn assign_outside_points(pts: &[Vec3], faces: &mut [HullFace], [p0, p1, p2, p3]: [usize; 4]) {
    for i in 0..pts.len() {
        if i == p0 || i == p1 || i == p2 || i == p3 {
            continue;
        }
        let p = pts[i];

        let mut best_face = usize::MAX;
        let mut max_d = EPSILON;

        for (f_idx, f) in faces.iter().enumerate() {
            let d = f.distance(p, pts);
            if d > max_d {
                max_d = d;
                best_face = f_idx;
            }
        }

        if best_face != usize::MAX {
            faces[best_face].outside_set.push(i);
        }
    }
}

/// One step of the hull: the point of `faces[active_face_idx]`'s outside set furthest from it joins
/// the hull. Every face it can see is replaced by a fan from it to their horizon, and their outside
/// points are handed to the new faces.
fn add_point(pts: &[Vec3], mut faces: Vec<HullFace>, active_face_idx: usize) -> Vec<HullFace> {
    // Pick the furthest point in the outside set
    let mut best_pt = 0;
    let mut max_d = -1.0;
    let active_face = &faces[active_face_idx];

    for &idx in &active_face.outside_set {
        let d = active_face.distance(pts[idx], pts);
        if d > max_d {
            max_d = d;
            best_pt = idx;
        }
    }

    let p = pts[best_pt];

    // Find all visible faces
    let mut visible_faces = Vec::new();
    for (i, f) in faces.iter().enumerate() {
        if f.distance(p, pts) > EPSILON {
            visible_faces.push(i);
        }
    }

    // Extract horizon edges
    // A directed edge (u, v) is added. If a neighboring visible face adds (v, u), they cancel out.
    // BTreeMap: deterministik iterasyon sırası (HashMap rastgele seed'liydi →
    // horizon kenar sırası, dolayısıyla hull çıktısı çalıştırmadan çalıştırmaya
    // değişiyordu; bu rollback/replay determinizmini bozuyordu).
    let mut edge_counts = BTreeMap::new();
    for &f_idx in &visible_faces {
        let f = &faces[f_idx];
        let edges = [(f.v[0], f.v[1]), (f.v[1], f.v[2]), (f.v[2], f.v[0])];
        for &(u, v) in &edges {
            *edge_counts.entry((u, v)).or_insert(0) += 1;
        }
    }

    let mut horizon_edges = Vec::new();
    for (&(u, v), &count) in &edge_counts {
        if count == 1 && !edge_counts.contains_key(&(v, u)) {
            horizon_edges.push((u, v));
        }
    }

    // Collect all points from the outside sets of visible faces
    let mut orphaned_points = Vec::new();
    for &f_idx in &visible_faces {
        for &idx in &faces[f_idx].outside_set {
            if idx != best_pt {
                orphaned_points.push(idx);
            }
        }
    }

    // Delete visible faces (mark by removing them later, for now we will build a new face list)
    let mut new_faces = Vec::new();
    for (i, f) in faces.into_iter().enumerate() {
        if !visible_faces.contains(&i) {
            new_faces.push(f);
        }
    }
    faces = new_faces;

    // Create new faces from horizon edges to P
    let mut new_face_indices = Vec::new();
    for &(u, v) in &horizon_edges {
        let new_face = HullFace::new(u, v, best_pt, pts);
        faces.push(new_face);
        new_face_indices.push(faces.len() - 1);
    }

    // Reassign orphaned points
    for idx in orphaned_points {
        let pt = pts[idx];
        let mut best_face = usize::MAX;
        let mut best_d = EPSILON;

        for &f_idx in &new_face_indices {
            let d = faces[f_idx].distance(pt, pts);
            if d > best_d {
                best_d = d;
                best_face = f_idx;
            }
        }

        if best_face != usize::MAX {
            faces[best_face].outside_set.push(idx);
        }
    }
    faces
}

/// The hull's output: the vertices the faces use, in index order, and the faces renumbered to them.
fn hull_from_faces(pts: &[Vec3], faces: &[HullFace]) -> ConvexHull {
    // Extract unique vertices and mapped indices.
    // BTreeSet: çıktı köşe sırasının deterministik olması için (HashSet iterasyonu
    // rastgeleydi → out_vertices/faces remap sırası değişiyordu).
    let mut vertex_set = BTreeSet::new();
    for f in faces {
        vertex_set.insert(f.v[0]);
        vertex_set.insert(f.v[1]);
        vertex_set.insert(f.v[2]);
    }

    let mut out_vertices = Vec::new();
    let mut old_to_new = HashMap::new();

    for old_idx in vertex_set {
        out_vertices.push(pts[old_idx]);
        old_to_new.insert(old_idx, (out_vertices.len() - 1) as u32);
    }

    let mut out_faces = Vec::new();
    for f in faces {
        out_faces.push([
            old_to_new[&f.v[0]],
            old_to_new[&f.v[1]],
            old_to_new[&f.v[2]],
        ]);
    }

    tracing::debug!(
        vertex_count = out_vertices.len(),
        face_count = out_faces.len(),
        "convex hull built"
    );
    ConvexHull {
        vertices: out_vertices,
        faces: out_faces,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube_corners() -> Vec<Vec3> {
        let mut v = Vec::new();
        for &x in &[-1.0f32, 1.0] {
            for &y in &[-1.0f32, 1.0] {
                for &z in &[-1.0f32, 1.0] {
                    v.push(Vec3::new(x, y, z));
                }
            }
        }
        v
    }

    #[test]
    fn cube_hull_has_all_eight_corners() {
        let hull = compute_convex_hull(&cube_corners());
        assert_eq!(hull.vertices.len(), 8, "every cube corner is a hull vertex");
        assert!(!hull.faces.is_empty(), "a solid cube must have faces");
        for c in cube_corners() {
            assert!(
                hull.vertices.iter().any(|v| (*v - c).length() < 1e-4),
                "corner {c:?} missing from hull output"
            );
        }
    }

    #[test]
    fn all_face_indices_are_valid_and_non_degenerate() {
        let hull = compute_convex_hull(&cube_corners());
        let n = hull.vertices.len() as u32;
        for f in &hull.faces {
            for &i in f {
                assert!(i < n, "face index {i} out of range ({n} vertices)");
            }
            assert!(
                f[0] != f[1] && f[1] != f[2] && f[0] != f[2],
                "degenerate face {f:?}"
            );
        }
    }

    #[test]
    fn hull_output_is_deterministic() {
        // BTreeMap/BTreeSet are used specifically so hull output is stable run-to-run
        // (rollback/replay determinism). Two builds of the same input must be identical.
        let pts = cube_corners();
        let a = compute_convex_hull(&pts);
        let b = compute_convex_hull(&pts);
        assert_eq!(a.vertices, b.vertices);
        assert_eq!(a.faces, b.faces);
    }

    #[test]
    fn interior_points_are_excluded() {
        let mut pts = cube_corners();
        pts.push(Vec3::ZERO); // strictly inside
        pts.push(Vec3::new(0.5, 0.25, -0.1)); // strictly inside
        let hull = compute_convex_hull(&pts);
        assert_eq!(
            hull.vertices.len(),
            8,
            "interior points must not become hull vertices"
        );
    }

    #[test]
    fn fewer_than_four_points_returns_input_without_faces() {
        let hull = compute_convex_hull(&[Vec3::ZERO, Vec3::X, Vec3::Y]);
        assert_eq!(hull.vertices.len(), 3);
        assert!(hull.faces.is_empty());
    }

    #[test]
    fn coplanar_points_have_no_faces() {
        // All z = 0: the farthest-from-plane distance is ~0 ⇒ planar fallback, no 3D hull.
        let hull = compute_convex_hull(&[
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
        ]);
        assert!(hull.faces.is_empty(), "coplanar input cannot form a solid");
    }

    #[test]
    fn collinear_points_collapse_to_a_segment() {
        let hull = compute_convex_hull(&[
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(2.0, 0.0, 0.0),
            Vec3::new(3.0, 0.0, 0.0),
        ]);
        assert_eq!(
            hull.vertices.len(),
            2,
            "a line reduces to its two endpoints"
        );
        assert!(hull.faces.is_empty());
    }

    #[test]
    fn coincident_points_collapse_to_one() {
        let hull = compute_convex_hull(&[Vec3::splat(2.0); 5]);
        assert_eq!(hull.vertices.len(), 1);
        assert!(hull.faces.is_empty());
    }

    #[test]
    fn tetrahedron_has_four_faces() {
        // The minimal solid: 4 non-coplanar points ⇒ 4 triangular faces, 4 vertices.
        let hull = compute_convex_hull(&[Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z]);
        assert_eq!(hull.vertices.len(), 4);
        assert_eq!(hull.faces.len(), 4, "a tetrahedron has exactly 4 faces");
    }
}
