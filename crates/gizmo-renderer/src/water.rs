//! The water surface: what `MaterialType::Water` draws, and the sea it draws it from.
//!
//! Until 2026-12-24 the water shader carried its own four waves and a constant for the sky: a game
//! could change neither, a hull floated on a sea that was not the one drawn, and the surface
//! reflected a fixed blue whatever was over it (`karayel`'s first frame: a pale, plastic sheet
//! under a sunset). A [`Water`] is the frame's water, set with
//! [`Renderer::set_water`](crate::Renderer::set_water):
//!
//! - its **waves** are a [`Sea`] — the same value anything on the CPU asks for the surface's
//!   height, so what floats sits on what is drawn;
//! - it **reflects the scene's sky** (`scene_environment`, the one function the lit shaders light
//!   by) with Fresnel's weight, and the sun as a glitter path (GGX, rougher with distance, where
//!   the waves under a pixel are averaged);
//! - it has a **body**: the colour that scatters back out of deep water, light through the crests
//!   toward the sun, and — while it is drawn blended, `albedo.a < 1` — the scene **behind** it
//!   bent by the surface and absorbed over [`clarity`](Water::clarity) metres, so a hull's
//!   underwater lines and a shore's shallows show and fade;
//! - **foam** where a crest is pulled sharp, where the water meets what stands in it, and where a
//!   game lays a **wake** ([`WakePoint`], [`Renderer::set_wake`](crate::Renderer::set_wake)): the
//!   white water a hull leaves astern and throws from its bow;
//! - it takes the **sun's shadow** (on the desktop): what stands over it darkens its glitter, the
//!   light in its body and its foam.
//!
//! The mesh is the game's: any flat grid in the XZ plane. The waves are placed in **world** space,
//! so a grid that follows the camera ([`ocean_grid`]) shows a sea that stays where it is.

use gizmo_math::{Sea, Vec3, Wave};

use crate::gpu_types::Vertex;

/// The frame's water — see the [module](self).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Water {
    /// The waves, and the still water's height.
    pub sea: Sea,
    /// The colour deep water scatters back, linear: what the sea is where nothing shows through.
    pub deep: Vec3,
    /// The colour of lit water — through a crest toward the sun, over a shallow bottom.
    pub shallow: Vec3,
    /// How far into the water one sees, metres: what is behind the surface fades to
    /// [`deep`](Self::deep) over about this distance (red first).
    pub clarity: f32,
    /// The surface's roughness at the camera, `0..1`: how tight the sun's glitter is. It grows
    /// with distance on its own.
    pub roughness: f32,
    /// How readily crests whiten, `0` (never) to `1`.
    pub foam: f32,
    /// The foam's colour, linear.
    pub foam_colour: Vec3,
    /// The strength of the ripples drawn under the waves' own detail (in the normal only), `0..`.
    pub ripples: f32,
    /// How far the scene behind the surface is bent, `0` (not at all) to about `2`.
    pub refraction: f32,
    /// Surf: the depth of water, metres, from which a bottom coming up under the surface whitens it
    /// — whole at the water's edge, where a wave runs out over the sand, thinning into lace out to
    /// this depth, in bands that wash in. `0` (the default) leaves a shore the hand's width of foam
    /// anything standing in the water has. A blended surface's only, as what is under it is.
    pub surf: f32,
}

/// The most [`WakePoint`]s the water draws ([`Renderer::set_wake`](crate::Renderer::set_wake)).
pub const MAX_WAKE_POINTS: usize = 64;

/// A patch of white water: where a hull has just been, where its bow breaks the sea.
///
/// A wake is a run of these — a game drops one every few metres a ship travels, lets each
/// widen and fade as it ages, and hands the lot to
/// [`Renderer::set_wake`](crate::Renderer::set_wake) every frame. A patch [joined](Self::joined)
/// to the one before it is the end of a band that runs between the two, its width and whiteness
/// going from the one's to the other's: a trail astern and the two arms off a bow are three such
/// bands, with no scallops between their patches however far apart those are. The water breaks them up with the same drifting noise as its
/// crests' foam, lights them as it lights that, and they ride the waves: a patch is a place on
/// the sea, not a decal over it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WakePoint {
    /// Where, in the world's XZ plane.
    pub position: gizmo_math::Vec2,
    /// How far from there the white water reaches, metres.
    pub radius: f32,
    /// How white, `0` (gone) to `1`.
    pub strength: f32,
    /// Whether it is joined to the patch before it in the list: the two are the ends of one band.
    pub joined: bool,
}

impl WakePoint {
    /// A patch at `position` reaching `radius` metres, `strength` white.
    #[must_use]
    pub fn new(position: gizmo_math::Vec2, radius: f32, strength: f32) -> Self {
        Self {
            position,
            radius,
            strength,
            joined: false,
        }
    }

    /// The same patch, joined to the one before it in the list: the ends of one band.
    #[must_use]
    pub fn joined(mut self) -> Self {
        self.joined = true;
        self
    }
}

/// The wake as the shader reads it: a row a patch (`x`, `z`, radius, strength), and the circle
/// that holds them all with their count — outside it a pixel does not look at any.
fn wake_rows(points: &[WakePoint]) -> ([[f32; 4]; MAX_WAKE_POINTS], [f32; 4]) {
    let mut rows = [[0.0; 4]; MAX_WAKE_POINTS];
    // A patch that is gone is left out, unless a band runs from it to the next; and a patch whose
    // band's other end was left out stands alone. A joined patch is told by a negative radius.
    let sound = |p: &WakePoint| p.radius > 0.0 && p.strength >= 0.0 && p.position.is_finite();
    let mut live: Vec<(WakePoint, bool)> = Vec::new();
    let mut before_kept = false;
    for (i, p) in points.iter().enumerate() {
        let ends_a_band = points.get(i + 1).is_some_and(|n| n.joined && sound(n));
        let kept = sound(p) && (p.strength > 0.0 || ends_a_band || (p.joined && before_kept));
        if kept && live.len() < MAX_WAKE_POINTS {
            live.push((*p, p.joined && before_kept));
        }
        before_kept = kept;
    }
    if !live.iter().any(|(p, _)| p.strength > 0.0) {
        return (rows, [0.0; 4]);
    }
    let (mut lo, mut hi) = (live[0].0.position, live[0].0.position);
    for (row, (p, joined)) in rows.iter_mut().zip(&live) {
        let radius = if *joined { -p.radius } else { p.radius };
        *row = [p.position.x, p.position.y, radius, p.strength.min(1.0)];
        lo = lo.min(p.position - gizmo_math::Vec2::splat(p.radius));
        hi = hi.max(p.position + gizmo_math::Vec2::splat(p.radius));
    }
    let centre = (lo + hi) * 0.5;
    (
        rows,
        [
            centre.x,
            centre.y,
            (hi - lo).length() * 0.5,
            live.len() as f32,
        ],
    )
}

impl Default for Water {
    /// The sea the water shader used to carry — four waves, the longest 12 m and 0.4 m high — in
    /// a temperate ocean's colours.
    fn default() -> Self {
        let wave = |x: f32, z: f32, length: f32, amplitude: f32, steepness: f32, speed: f32| Wave {
            direction: gizmo_math::Vec2::new(x, z).normalize(),
            length,
            amplitude,
            steepness: steepness * amplitude * std::f32::consts::TAU / length,
            speed,
        };
        Self::new(
            Sea::still(0.0)
                .with_wave(wave(-1.0, -0.3, 12.0, 0.40, 0.50, 1.2))
                .with_wave(wave(0.7, -1.0, 7.0, 0.22, 0.55, 1.6))
                .with_wave(wave(-0.4, 0.9, 3.5, 0.11, 0.60, 2.1))
                .with_wave(wave(-1.0, 0.2, 1.8, 0.05, 0.70, 2.8)),
        )
    }
}

impl Water {
    /// Water over `sea`, in a temperate ocean's colours.
    #[must_use]
    pub fn new(sea: Sea) -> Self {
        Self {
            sea,
            deep: Vec3::new(0.004, 0.030, 0.052),
            shallow: Vec3::new(0.02, 0.26, 0.24),
            clarity: 9.0,
            roughness: 0.07,
            foam: 0.5,
            foam_colour: Vec3::splat(0.86),
            ripples: 1.0,
            refraction: 1.0,
            surf: 0.0,
        }
    }

    /// The same water with other body colours: deep, and lit or shallow.
    #[must_use]
    pub fn with_colours(mut self, deep: Vec3, shallow: Vec3) -> Self {
        self.deep = deep;
        self.shallow = shallow;
        self
    }

    /// The same water seen `metres` into.
    #[must_use]
    pub fn with_clarity(mut self, metres: f32) -> Self {
        self.clarity = metres.max(0.05);
        self
    }

    /// The same water, its surface `roughness` rough at the camera.
    #[must_use]
    pub fn with_roughness(mut self, roughness: f32) -> Self {
        self.roughness = roughness.clamp(0.02, 1.0);
        self
    }

    /// The same water, its crests whitening as readily as `foam` says (`0..=1`).
    #[must_use]
    pub fn with_foam(mut self, foam: f32) -> Self {
        self.foam = foam.clamp(0.0, 1.0);
        self
    }

    /// The same water with [`surf`](Self::surf) over a bottom nearer than `depth` metres.
    #[must_use]
    pub fn with_surf(mut self, depth: f32) -> Self {
        self.surf = depth.max(0.0);
        self
    }

    /// The same water with ripples `strength` strong.
    #[must_use]
    pub fn with_ripples(mut self, strength: f32) -> Self {
        self.ripples = strength.max(0.0);
        self
    }

    /// What the shader reads — see `water.wgsl`'s `WaterUniforms`.
    #[must_use]
    pub(crate) fn uniform(&self) -> WaterUniform {
        // Beer–Lambert over `clarity`: red goes first, blue last, as in sea water.
        let absorb = Vec3::new(1.0, 0.42, 0.30) * (3.0 / self.clarity.max(0.05));
        WaterUniform {
            waves: self.sea.packed(),
            shape: [
                self.sea.len() as f32,
                self.sea.level,
                self.ripples,
                self.foam,
            ],
            deep: [self.deep.x, self.deep.y, self.deep.z, self.refraction],
            shallow: [
                self.shallow.x,
                self.shallow.y,
                self.shallow.z,
                self.roughness,
            ],
            foam: [
                self.foam_colour.x,
                self.foam_colour.y,
                self.foam_colour.z,
                self.sea.max_height(),
            ],
            absorb: [absorb.x, absorb.y, absorb.z, self.surf],
            wake_bounds: [0.0; 4],
            wakes: [[0.0; 4]; MAX_WAKE_POINTS],
            lees: self.sea.packed_lees(),
        }
    }
}

/// [`Water`] as the shader's uniform. Rows of four floats throughout, so the layout is the same
/// under every packing rule.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct WaterUniform {
    /// [`Sea::packed`]: two rows a wave.
    waves: [[f32; 4]; gizmo_math::sea::MAX_WAVES * 2],
    /// Wave count, still-water level, ripple strength, foam amount.
    shape: [f32; 4],
    /// Deep colour; refraction strength.
    deep: [f32; 4],
    /// Shallow colour; roughness.
    shallow: [f32; 4],
    /// Foam colour; the sea's greatest height.
    foam: [f32; 4],
    /// Absorption per metre, by channel.
    absorb: [f32; 4],
    /// The circle that holds the wake (`x`, `z`, radius) and how many patches it has.
    wake_bounds: [f32; 4],
    /// The wake's patches: `x`, `z`, radius, strength.
    wakes: [[f32; 4]; MAX_WAKE_POINTS],
    /// The sea's lees and, in the last row, their swells ([`Sea::packed_lees`]).
    lees: [[f32; 4]; gizmo_math::sea::MAX_LEES + 1],
}

/// The water's uniform buffer on group 0 (binding 18), and what is in it.
pub(crate) struct WaterState {
    pub(crate) buffer: wgpu::Buffer,
    pub(crate) water: Water,
    /// The wake as last written (`wake_rows`).
    wake: ([[f32; 4]; MAX_WAKE_POINTS], [f32; 4]),
}

impl WaterState {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let water = Water::default();
        let buffer = wgpu::util::DeviceExt::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("water"),
                contents: bytemuck::bytes_of(&water.uniform()),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            },
        );
        Self {
            buffer,
            water,
            wake: ([[0.0; 4]; MAX_WAKE_POINTS], [0.0; 4]),
        }
    }

    fn write(&self, queue: &wgpu::Queue) {
        let mut uniform = self.water.uniform();
        (uniform.wakes, uniform.wake_bounds) = self.wake;
        queue.write_buffer(&self.buffer, 0, bytemuck::bytes_of(&uniform));
    }

    pub(crate) fn set(&mut self, queue: &wgpu::Queue, water: Water) {
        if water != self.water {
            self.water = water;
            self.write(queue);
        }
    }

    pub(crate) fn set_wake(&mut self, queue: &wgpu::Queue, points: &[WakePoint]) {
        let wake = wake_rows(points);
        if wake != self.wake {
            self.wake = wake;
            self.write(queue);
        }
    }
}

/// A flat grid for a sea that reaches the horizon: fine round its centre and coarser ring by ring,
/// a flat triangle list in the XZ plane at `y = 0`, facing up.
///
/// The middle is a square of `2·inner` cells a side, `cell` metres each; each of `rings` rings
/// round it doubles the cell and the reach, so `rings` rings cover `±inner·cell·2^rings` metres
/// with `4·inner²·(1 + 3·rings)` cells — eight rings round a 64-cell middle of half-metre cells
/// reach four kilometres in 100 000 triangles, where an even grid that fine would need
/// 130 million. A ring's inner edge has twice the points its own cells do: the cells along it are
/// cut into three triangles that take the extra point, so the grid has no cracks for a wave to
/// open.
///
/// Put it on an entity that follows the camera in **steps** ([`ocean_grid_step`]): the water shader
/// places its waves in world space, so the sea stays where it is while the grid moves under it,
/// and stepping by whole cells keeps a vertex from sliding along a wave (which shows as swimming).
///
/// Each vertex carries its ring's cell size (in its colour: red the size in metres, green and
/// blue zero — no painted colour is that), and the water shader leaves out of a vertex's
/// displacement the waves too short for cells that size to carry: a ring of 32 m cells cannot
/// hold a 20 m wave, and moved by one it shows a sea that flickers as the grid steps. Those waves
/// are still in the surface's normal, pixel by pixel, for as long as a pixel resolves them.
///
/// **What it costs.** The grid is one mesh, drawn whole every frame — the three quarters of it
/// behind the camera too — and every vertex works out the sea's waves. Measured in Karayel
/// (2026-12-25, 1920 × 1080, RTX 3050 laptop): `ocean_grid(1.0, 128, 7)`, 2.9 M triangles, cost
/// 1.0 ms before a pixel was shaded; `ocean_grid(1.0, 64, 8)`, the same sixteen kilometres in
/// 0.8 M, cost 0.8 ms less and no picture taken of the two could be told apart. A middle wider
/// than the waves it carries are seen to move is spent on nothing.
#[must_use]
pub fn ocean_grid(cell: f32, inner: u32, rings: u32) -> Vec<Vertex> {
    // Even, so a ring's hole falls on its own cells' edges.
    let inner = (inner.max(1) + inner.max(1) % 2) as i32;
    let mut out = Vec::new();
    let vertex = |x: f32, z: f32, size: f32| Vertex {
        position: [x, 0.0, z],
        normal: [0.0, 1.0, 0.0],
        tex_coords: [x, z],
        color: [size, 0.0, 0.0, 1.0],
        ..Vertex::default()
    };
    // Counter-clockwise seen from above (+Y): (x, z), (x, z + s), (x + s, z).
    let mut tri = |a: (f32, f32), b: (f32, f32), c: (f32, f32), s: f32| {
        out.extend([
            vertex(a.0, a.1, s),
            vertex(b.0, b.1, s),
            vertex(c.0, c.1, s),
        ]);
    };
    let mut quad = |x: f32, z: f32, s: f32, split: [bool; 4]| {
        // Corners: (x, z) a, (x + s, z) b, (x + s, z + s) c, (x, z + s) d; `split` marks the edges
        // that carry a midpoint — the one toward −z, +x, +z, −x.
        let (a, b, c, d) = ((x, z), (x + s, z), (x + s, z + s), (x, z + s));
        let m = (x + s * 0.5, z + s * 0.5);
        let mids = [
            (x + s * 0.5, z),
            (x + s, z + s * 0.5),
            (x + s * 0.5, z + s),
            (x, z + s * 0.5),
        ];
        if split.iter().any(|s| *s) {
            // A fan round the middle, an edge's midpoint taken where it has one.
            let corners = [a, b, c, d];
            for e in 0..4 {
                let (p, q) = (corners[e], corners[(e + 1) % 4]);
                if split[e] {
                    tri(m, mids[e], p, s);
                    tri(m, q, mids[e], s);
                } else {
                    tri(m, q, p, s);
                }
            }
        } else {
            tri(a, d, b, s);
            tri(b, d, c, s);
        }
    };
    for i in -inner..inner {
        for j in -inner..inner {
            quad(i as f32 * cell, j as f32 * cell, cell, [false; 4]);
        }
    }
    let mut size = cell;
    for _ in 0..rings {
        // The ring: cells twice the size, from `inner` out to `2·inner` of the old cells.
        size *= 2.0;
        let hole = inner / 2; // the finer rings, in this ring's cells
        for i in -inner..inner {
            for j in -inner..inner {
                let inside = i >= -hole && i < hole && j >= -hole && j < hole;
                if inside {
                    continue;
                }
                // An edge on the hole carries the finer ring's midpoint.
                let on = |ii: i32, jj: i32| ii >= -hole && ii < hole && jj >= -hole && jj < hole;
                let split = [on(i, j - 1), on(i + 1, j), on(i, j + 1), on(i - 1, j)];
                quad(i as f32 * size, j as f32 * size, size, split);
            }
        }
    }
    out
}

/// The step an [`ocean_grid`] of this shape should follow its camera by: the cell of its fourth
/// ring (sixteen of the middle's), or of its last if it has fewer. The rings up to that one keep
/// their vertices on the same points of the sea as the grid moves; the ones beyond it are far
/// enough, and carry only waves long enough, that a step does not show — and a step no larger
/// than this keeps the camera inside the middle square, which should be at least as wide.
#[must_use]
pub fn ocean_grid_step(cell: f32, rings: u32) -> f32 {
    cell * 2f32.powi(rings.min(4) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// **A sea's grid has no cracks and no gaps**: every edge inside it is shared by exactly two
    /// triangles (a T-junction, where a ring meets a finer one, would leave an edge with one), it
    /// covers the square it says it does, and every triangle faces up.
    #[test]
    fn an_ocean_grid_is_watertight_and_faces_up() {
        for (cell, inner, rings) in [
            (0.5, 8, 3),
            (1.0, 6, 5),
            (2.0, 2, 1),
            (1.0, 4, 0),
            (1.0, 3, 2),
        ] {
            let grid = ocean_grid(cell, inner, rings);
            let reach = cell * (inner + inner % 2) as f32 * 2f32.powi(rings as i32);
            let key = |v: &Vertex| {
                (
                    (v.position[0] * 64.0).round() as i64,
                    (v.position[2] * 64.0).round() as i64,
                )
            };
            let mut edges: HashMap<((i64, i64), (i64, i64)), i32> = HashMap::new();
            let mut area = 0.0f64;
            for t in grid.as_chunks::<3>().0 {
                let p = |i: usize| (f64::from(t[i].position[0]), f64::from(t[i].position[2]));
                let (a, b, c) = (p(0), p(1), p(2));
                // Up-facing in a right-handed frame: turning from +Z toward +X.
                let double = (b.1 - a.1) * (c.0 - a.0) - (b.0 - a.0) * (c.1 - a.1);
                assert!(double > 0.0, "a triangle faces down: {a:?} {b:?} {c:?}");
                area += double * 0.5;
                for (i, j) in [(0, 1), (1, 2), (2, 0)] {
                    let (u, v) = (key(&t[i]), key(&t[j]));
                    *edges.entry((u.min(v), u.max(v))).or_default() += 1;
                }
                assert!(t
                    .iter()
                    .all(|v| v.position[1] == 0.0 && v.normal == [0.0, 1.0, 0.0]));
            }
            let side = f64::from(reach) * 2.0;
            assert!(
                (area - side * side).abs() < side * side * 1e-6,
                "{cell} × {inner} × {rings}: covers {area} m² of {}",
                side * side
            );
            let lim = (reach * 64.0).round() as i64;
            let on_rim = |p: (i64, i64)| p.0.abs() == lim || p.1.abs() == lim;
            for ((u, v), n) in &edges {
                let rim = on_rim(*u) && on_rim(*v) && (u.0 == v.0 || u.1 == v.1);
                assert_eq!(
                    *n,
                    if rim { 1 } else { 2 },
                    "{cell} × {inner} × {rings}: the edge {u:?}–{v:?} is shared by {n} triangles"
                );
            }
            assert_eq!(
                ocean_grid_step(cell, rings),
                cell * 2f32.powi(rings.min(4) as i32)
            );
            // Each vertex says how big its ring's cells are: the middle's `cell`, the outermost
            // ring's `cell·2^rings`.
            let sizes = |pick: fn(f32, f32) -> f32| {
                grid.iter().map(|v| v.color[0]).fold(grid[0].color[0], pick)
            };
            assert_eq!(sizes(f32::min), cell);
            assert_eq!(sizes(f32::max), cell * 2f32.powi(rings as i32));
            assert!(grid.iter().all(|v| v.color[1] == 0.0 && v.color[2] == 0.0));
        }
    }

    /// A wake is packed with the circle that holds it: a pixel outside that circle looks at none of
    /// its patches. Patches that are gone are left out, and the sixty-fifth is not drawn.
    #[test]
    fn a_wake_is_packed_with_the_circle_that_holds_it() {
        use gizmo_math::Vec2;
        let (rows, bounds) = wake_rows(&[]);
        assert_eq!((rows[0], bounds), ([0.0; 4], [0.0; 4]));
        let wake = [
            WakePoint::new(Vec2::new(10.0, 0.0), 2.0, 1.0),
            WakePoint::new(Vec2::new(0.0, 0.0), 3.0, 0.0),
            WakePoint::new(Vec2::new(20.0, 0.0), 4.0, 1.5),
        ];
        let (rows, bounds) = wake_rows(&wake);
        assert_eq!(rows[0], [10.0, 0.0, 2.0, 1.0]);
        assert_eq!(
            rows[1],
            [20.0, 0.0, 4.0, 1.0],
            "the faded patch is left out"
        );
        assert_eq!(bounds[3], 2.0);
        // From x = 8 to x = 24, z = −4 to 4: every patch is inside the circle.
        assert_eq!((bounds[0], bounds[1]), (16.0, 0.0));
        for p in [&wake[0], &wake[2]] {
            assert!(
                p.position.distance(Vec2::new(bounds[0], bounds[1])) + p.radius <= bounds[2] + 1e-4
            );
        }
        let many: Vec<WakePoint> = (0..80)
            .map(|i| WakePoint::new(Vec2::new(i as f32, 0.0), 1.0, 1.0))
            .collect();
        assert_eq!(wake_rows(&many).1[3], MAX_WAKE_POINTS as f32);
    }

    /// A joined patch is packed with a negative radius; a faded patch that a band runs from is
    /// kept, as the band's end; and a patch joined to one that was left out stands alone.
    #[test]
    fn a_band_s_patches_are_packed_joined() {
        use gizmo_math::Vec2;
        let at = |x: f32, strength: f32| WakePoint::new(Vec2::new(x, 0.0), 2.0, strength);
        let band = [at(0.0, 0.0), at(5.0, 0.6).joined(), at(10.0, 1.0).joined()];
        let (rows, bounds) = wake_rows(&band);
        assert_eq!(rows[0], [0.0, 0.0, 2.0, 0.0], "the faded end of the band");
        assert_eq!(rows[1], [5.0, 0.0, -2.0, 0.6]);
        assert_eq!(rows[2], [10.0, 0.0, -2.0, 1.0]);
        assert_eq!(bounds[3], 3.0);
        // The band's first patch is not sound: the second stands alone, the third is joined to it.
        let broken = [
            WakePoint::new(Vec2::new(f32::NAN, 0.0), 2.0, 1.0),
            at(5.0, 0.6).joined(),
            at(10.0, 1.0).joined(),
        ];
        let (rows, bounds) = wake_rows(&broken);
        assert_eq!(rows[0], [5.0, 0.0, 2.0, 0.6]);
        assert_eq!(rows[1], [10.0, 0.0, -2.0, 1.0]);
        assert_eq!(bounds[3], 2.0);
        // A band wholly faded is no wake.
        assert_eq!(
            wake_rows(&[at(0.0, 0.0), at(5.0, 0.0).joined()]).1,
            [0.0; 4]
        );
    }

    /// Surf and the sea's lees reach the shader: the depth surf reaches to beside the absorption,
    /// the lees as the sea packs them. A sea saved before it had lees loads with none.
    #[test]
    fn surf_and_lees_reach_the_shader() {
        use gizmo_math::{Lee, Vec2};
        let plain = Water::new(Sea::from_wind(0.3, 8.0, 0.0));
        assert_eq!(plain.uniform().absorb[3], 0.0);
        assert_eq!(plain.uniform().lees, [[0.0; 4]; 5]);
        let lee = Lee::new(Vec2::new(5.0, -7.0), 90.0)
            .with_edge(30.0)
            .with_swell(0.25);
        let shore = Water::new(plain.sea.with_lee(lee)).with_surf(1.5);
        let u = shore.uniform();
        assert_eq!(u.absorb[3], 1.5);
        assert_eq!(u.lees[0], [5.0, -7.0, 90.0, 30.0]);
        assert_eq!(u.lees[4], [0.25, 0.0, 0.0, 0.0]);
        assert_eq!(Water::new(Sea::still(0.0)).with_surf(-2.0).surf, 0.0);
        let mut saved = serde_json::to_value(shore.sea).expect("a sea serialises");
        saved.as_object_mut().expect("as a map").remove("lees");
        let old: Sea = serde_json::from_value(saved).expect("a sea saved before lees loads");
        assert_eq!(old, plain.sea);
    }

    /// The uniform is rows of four floats — the size `water.wgsl` declares — and says
    /// what the water is: its waves as the sea packs them, its level, its colours.
    #[test]
    fn the_water_uniform_is_what_the_shader_declares() {
        assert_eq!(
            std::mem::size_of::<WaterUniform>(),
            (32 + 5 + 1 + 64 + 5) * 16
        );
        let sea = Sea::from_wind(0.3, 9.0, 1.5);
        let water = Water::new(sea).with_clarity(6.0).with_foam(0.25);
        let u = water.uniform();
        assert_eq!(u.waves, sea.packed());
        assert_eq!(u.shape, [12.0, 1.5, 1.0, 0.25]);
        assert_eq!(&u.deep[..3], &water.deep.to_array());
        assert!(
            (u.absorb[0] - 0.5).abs() < 1e-6,
            "red is gone in about clarity / 3"
        );
        assert!(u.absorb[0] > u.absorb[1] && u.absorb[1] > u.absorb[2]);
        // The default is the four waves the shader used to carry.
        let old = Water::default();
        assert_eq!(old.sea.len(), 4);
        assert!((old.sea.waves()[0].length - 12.0).abs() < 1e-6);
        assert!((old.sea.max_height() - 0.78).abs() < 1e-6);
    }
}
