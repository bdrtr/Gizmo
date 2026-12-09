//! A ribbon laid along a curve and onto the ground: a road, a track, a rail bed, a bridge deck.
//!
//! A strategy game's roads are drawn by the player as a handful of points; what goes on screen is a
//! strip of a fixed width that runs smoothly through them and lies on the terrain, its texture
//! repeating along it — one machine for the dirt track, the stone road, the rail bed and, given a
//! flat "ground", the bridge deck. [`ribbon_data`] is that machine:
//!
//! 1. the points are joined by a uniform **Catmull–Rom** curve, which passes
//!    through every point and has no corners where two legs meet;
//! 2. the curve is **resampled** every [`Ribbon::step`] metres of its length, so a long straight leg
//!    and a short curved one are as finely cut as each other;
//! 3. at each sample a cross-section **perpendicular** to the curve on the ground plane is set down:
//!    its two edges (and its middle) take their height from the `ground` function, lifted by
//!    [`Ribbon::lift`] so the strip does not flicker into the terrain;
//! 4. each edge gets a **skirt**: a strip down to [`Ribbon::skirt`] below the edge, so a ribbon on a
//!    slope shows no gap between itself and the ground under it;
//! 5. texture coordinates run 0 → 1 across the strip and `distance / Ribbon::repeat` along it, so the
//!    texture tiles at its own scale however long the road.
//!
//! The ground is the caller's — a heightfield sampler, a constant for a flat map, a straight ramp
//! for a bridge — so the machine knows nothing about terrain.

use gizmo_math::{Vec2, Vec3};

use crate::renderer::Vertex;

/// How a ribbon is cut and laid. `Ribbon::new(width)` gives the defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ribbon {
    /// Across, metres.
    pub width: f32,
    /// Length between two cross-sections, metres.
    pub step: f32,
    /// Raised above the ground, metres: against z-fighting.
    pub lift: f32,
    /// How far each edge's skirt reaches below the edge, metres (0: no skirt).
    pub skirt: f32,
    /// The texture's length along the ribbon, metres: it repeats every this much.
    pub repeat: f32,
}

impl Ribbon {
    /// A ribbon `width` metres across: cut every metre, lifted 4 cm, a 30 cm skirt, the texture
    /// square (repeating every `width`).
    pub fn new(width: f32) -> Self {
        Self {
            width,
            step: 1.0,
            lift: 0.04,
            skirt: 0.3,
            repeat: width.max(0.01),
        }
    }
}

/// A point on the uniform Catmull–Rom segment between `p1` and `p2` at `t` in 0..=1.
fn catmull_rom(p0: Vec2, p1: Vec2, p2: Vec2, p3: Vec2, t: f32) -> Vec2 {
    let (t2, t3) = (t * t, t * t * t);
    0.5 * ((2.0 * p1)
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

/// The centre line through `points` (on the ground plane, XZ), smooth, resampled every `step`
/// metres of its length: the first and last points included.
pub fn centre_line(points: &[Vec2], step: f32) -> Vec<Vec2> {
    // Drop repeated points: a zero-length leg has no direction.
    let mut pts: Vec<Vec2> = Vec::with_capacity(points.len());
    for &p in points {
        if pts.last().is_none_or(|q: &Vec2| q.distance(p) > 1e-4) {
            pts.push(p);
        }
    }
    if pts.len() < 2 {
        return pts;
    }
    // A dense polyline along the curve, then walked at even steps.
    let mut dense = Vec::new();
    for i in 0..pts.len() - 1 {
        let p0 = if i == 0 {
            pts[0] * 2.0 - pts[1]
        } else {
            pts[i - 1]
        };
        let p3 = if i + 2 < pts.len() {
            pts[i + 2]
        } else {
            pts[i + 1] * 2.0 - pts[i]
        };
        let n = ((pts[i].distance(pts[i + 1]) / step.max(0.01)) * 4.0)
            .ceil()
            .max(1.0) as usize;
        for k in 0..n {
            dense.push(catmull_rom(p0, pts[i], pts[i + 1], p3, k as f32 / n as f32));
        }
    }
    dense.push(*pts.last().expect("two or more"));
    let total: f32 = dense.windows(2).map(|w| w[0].distance(w[1])).sum();
    let count = (total / step.max(0.01)).ceil().max(1.0) as usize;
    let mut out = Vec::with_capacity(count + 1);
    let (mut seg, mut walked) = (0usize, 0.0f32);
    for k in 0..=count {
        let want = total * k as f32 / count as f32;
        while seg + 1 < dense.len() - 1 && walked + dense[seg].distance(dense[seg + 1]) < want {
            walked += dense[seg].distance(dense[seg + 1]);
            seg += 1;
        }
        let len = dense[seg].distance(dense[seg + 1]).max(1e-6);
        out.push(dense[seg].lerp(dense[seg + 1], ((want - walked) / len).clamp(0.0, 1.0)));
    }
    out
}

/// The ribbon through `points` (XZ), laid on `ground(x, z)`: a flat, counter-clockwise triangle
/// list. Empty when there are fewer than two distinct points.
pub fn ribbon_data(
    points: &[Vec2],
    ribbon: &Ribbon,
    ground: &dyn Fn(f32, f32) -> f32,
) -> Vec<Vertex> {
    let line = centre_line(points, ribbon.step);
    if line.len() < 2 {
        return Vec::new();
    }
    let half = ribbon.width * 0.5;
    // Cross-sections: left edge, middle, right edge, each with its height; and the length so far.
    let mut sections: Vec<([Vec3; 3], f32)> = Vec::with_capacity(line.len());
    let mut along = 0.0;
    for (i, &p) in line.iter().enumerate() {
        let dir = if i + 1 < line.len() {
            line[i + 1] - line[i]
        } else {
            line[i] - line[i - 1]
        };
        let prev_dir = if i > 0 { line[i] - line[i - 1] } else { dir };
        let tangent =
            (dir.normalize_or_zero() + prev_dir.normalize_or_zero()).normalize_or(Vec2::X);
        // To the left of the way it runs, on the ground plane (x right, z toward the viewer).
        let side = Vec2::new(tangent.y, -tangent.x);
        if i > 0 {
            along += line[i].distance(line[i - 1]);
        }
        let at = |q: Vec2| Vec3::new(q.x, ground(q.x, q.y) + ribbon.lift, q.y);
        sections.push(([at(p + side * half), at(p), at(p - side * half)], along));
    }
    let mut out = Vec::with_capacity((sections.len() - 1) * 24);
    for w in sections.windows(2) {
        let ((a, va), (b, vb)) = (w[0], w[1]);
        let (va, vb) = (va / ribbon.repeat, vb / ribbon.repeat);
        // Two quads across: left–middle, middle–right; u 0, 0.5, 1.
        for (k, (u0, u1)) in [(0.0, 0.5), (0.5, 1.0)].into_iter().enumerate() {
            let (a0, a1, b0, b1) = (a[k], a[k + 1], b[k], b[k + 1]);
            quad(
                &mut out,
                [a0, a1, b1, b0],
                [
                    Vec2::new(u0, va),
                    Vec2::new(u1, va),
                    Vec2::new(u1, vb),
                    Vec2::new(u0, vb),
                ],
            );
        }
        if ribbon.skirt > 0.0 {
            let down = Vec3::Y * ribbon.skirt;
            // The left edge's skirt faces out to the left; the right one's out to the right.
            quad(
                &mut out,
                [a[0] - down, a[0], b[0], b[0] - down],
                [Vec2::new(0.0, va); 4],
            );
            quad(
                &mut out,
                [a[2], a[2] - down, b[2] - down, b[2]],
                [Vec2::new(1.0, va); 4],
            );
        }
    }
    out
}

/// Two triangles over the quad `p`, given counter-clockwise seen from the side it faces (the top
/// up, a skirt outward), with `uv`; its flat normal from that winding.
fn quad(out: &mut Vec<Vertex>, p: [Vec3; 4], uv: [Vec2; 4]) {
    let normal = (p[1] - p[0]).cross(p[3] - p[0]).normalize_or(Vec3::Y);
    for i in [0, 1, 2, 0, 2, 3] {
        out.push(Vertex {
            position: p[i].to_array(),
            normal: normal.to_array(),
            tex_coords: uv[i].to_array(),
            ..Default::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_centre_line_passes_through_the_points_at_even_steps() {
        let line = centre_line(
            &[
                Vec2::new(0.0, 0.0),
                Vec2::new(10.0, 0.0),
                Vec2::new(10.0, 10.0),
            ],
            1.0,
        );
        assert_eq!(line.first(), Some(&Vec2::new(0.0, 0.0)));
        assert!(line.last().unwrap().distance(Vec2::new(10.0, 10.0)) < 1e-4);
        assert!(
            line.iter().any(|p| p.distance(Vec2::new(10.0, 0.0)) < 0.6),
            "through the corner point"
        );
        let steps: Vec<f32> = line.windows(2).map(|w| w[0].distance(w[1])).collect();
        let (lo, hi) = steps
            .iter()
            .fold((f32::MAX, 0.0f32), |(lo, hi), s| (lo.min(*s), hi.max(*s)));
        assert!(
            hi - lo < 0.05 && hi <= 1.0 + 1e-3,
            "even steps of up to a metre: {lo}..{hi}"
        );
    }

    #[test]
    fn a_ribbon_lies_on_the_ground_and_faces_up() {
        let slope = |x: f32, _z: f32| x * 0.2;
        let r = Ribbon::new(4.0);
        let verts = ribbon_data(&[Vec2::new(0.0, 0.0), Vec2::new(20.0, 5.0)], &r, &slope);
        assert_eq!(verts.len() % 3, 0);
        let top: Vec<&Vertex> = verts.iter().filter(|v| v.normal[1] > 0.5).collect();
        assert!(!top.is_empty());
        for v in &top {
            let [x, y, z] = v.position;
            assert!(
                (y - slope(x, z) - r.lift).abs() < 1e-3,
                "on the ground at ({x}, {z}): {y}"
            );
        }
        // Every top triangle wound counter-clockwise seen from above.
        for t in verts.chunks(3).filter(|t| t[0].normal[1] > 0.5) {
            let (a, b, c) = (
                Vec3::from(t[0].position),
                Vec3::from(t[1].position),
                Vec3::from(t[2].position),
            );
            assert!((b - a).cross(c - a).y > 0.0, "faces up");
        }
        // As wide as asked, across the way it runs.
        let xs_at_start: Vec<f32> = top
            .iter()
            .filter(|v| v.tex_coords[1] == 0.0)
            .map(|v| v.position[2])
            .collect();
        let spread = xs_at_start.iter().cloned().fold(f32::MIN, f32::max)
            - xs_at_start.iter().cloned().fold(f32::MAX, f32::min);
        assert!(
            (spread - 4.0 * (20.0f32).atan2(5.0).sin()).abs() < 0.3,
            "{spread}"
        );
    }

    #[test]
    fn the_texture_repeats_along_at_its_own_length() {
        let r = Ribbon {
            repeat: 2.0,
            ..Ribbon::new(3.0)
        };
        let verts = ribbon_data(&[Vec2::ZERO, Vec2::new(10.0, 0.0)], &r, &|_, _| 0.0);
        let v_max = verts.iter().map(|v| v.tex_coords[1]).fold(0.0, f32::max);
        assert!(
            (v_max - 5.0).abs() < 1e-3,
            "10 m over a 2 m texture: {v_max}"
        );
        assert!(ribbon_data(&[Vec2::ZERO], &r, &|_, _| 0.0).is_empty());
    }
}
