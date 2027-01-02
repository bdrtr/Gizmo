//! **A shadow pass draws the casters in its own frustum**, not every caster of the frame.
//!
//! The cascades and every local light's layers each draw the casters; instanced batches are too
//! large to cull whole — a field of a thousand rocks is one batch whose box is the field — so a
//! batch's instances are put in spatial order
//! ([`spatial_order`](crate::shadow_culling::spatial_order)) and cut into runs of at most
//! [`SHADOW_CHUNK`](crate::shadow_culling::SHADOW_CHUNK) neighbours, each with the box around it
//! ([`chunk`](crate::shadow_culling::chunk)). A pass draws the runs its frustum meets
//! ([`visible_ranges`](crate::shadow_culling::visible_ranges)), neighbouring ones as one draw.
//!
//! Until 2026-11-11 every pass drew every caster: a spot lighting three metres of floor drew the
//! whole level into its layer. Measured on 2 500 objects (3.8 million triangles) under 16 shadowed
//! spots: 26 096 shadow instances and 15.3 ms a frame then, 5 698 and 10.7 ms with this (9.1 ms with
//! no shadows); with the sun's cascades as well, 50 020 and 23.0 ms then, 13 607 and 14.1 ms now —
//! every frame byte for byte the one drawn without culling.
//!
//! Both render paths build their chunks and draw their passes through these functions, so the
//! editor's viewport culls exactly as the game does.

use gizmo_math::{Aabb, Frustum, Mat4, Vec3, Vec3A};
use std::ops::Range;

/// The most instances a chunk holds. Small enough that a lamp lighting a corner of a level draws
/// a few of them; large enough that a frame of a hundred thousand casters has a few thousand boxes
/// to test a pass against, not a hundred thousand.
pub const SHADOW_CHUNK: usize = 64;

/// The triangles a chunk is worth drawing for: a chunk of a heavier mesh holds fewer instances.
const CHUNK_TRIANGLES: usize = 8_192;

/// The fewest instances a chunk holds, however heavy their mesh. One: a box to test, per pass, is
/// nothing beside eight thousand triangles, and neighbours that are both drawn are still one draw.
/// It was 4 until 2026-12-28: the trees and houses of an island, each mesh a batch of the few places it
/// stands in, were drawn into every cascade that held one of them (`karayel`: 0.91 ms of shadow maps, 0.74).
const SMALLEST_CHUNK: usize = 1;

/// How many instances of a mesh of `triangles` a chunk holds: [`SHADOW_CHUNK`] of a light one, down
/// to one of a heavy one.
///
/// A chunk's box is what a pass tests, so all of a chunk is drawn for one instance of it. Of 12-triangle
/// crates that is nothing; of characters it was most of the shadow maps. Until 2026-12-27 every chunk
/// held 64: a hall of 240 people under three shadowed lamps drew nearly all of them into every face.
#[must_use]
pub fn chunk_size(triangles: usize) -> usize {
    (CHUNK_TRIANGLES / triangles.max(1)).clamp(SMALLEST_CHUNK, SHADOW_CHUNK)
}

/// A run of a batch's instances, contiguous in the instance buffer, and the box around them.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ShadowChunk {
    /// The instances, as indices into the frame's instance buffer.
    pub range: Range<u32>,
    /// Every one of their world boxes, merged.
    pub bounds: Aabb,
}

/// The order to put instances in so that each run of [`SHADOW_CHUNK`] of them is compact: by the
/// Morton code of each box's centre within the union of them all, 10 bits an axis. Stable — equal
/// codes keep their order — so it is a function of the boxes alone.
#[must_use]
pub fn spatial_order(bounds: &[Aabb]) -> Vec<u32> {
    spatial_order_for(bounds, SHADOW_CHUNK)
}

/// [`spatial_order`] for chunks of `size` instances ([`chunk_size`]): a list no longer than one keeps
/// its order.
#[must_use]
pub fn spatial_order_for(bounds: &[Aabb], size: usize) -> Vec<u32> {
    let mut order: Vec<u32> = (0..bounds.len() as u32).collect();
    if bounds.len() <= size {
        return order;
    }
    let all = bounds.iter().fold(Aabb::empty(), |a, b| a.merge(*b));
    let size = (all.max - all.min).max(gizmo_math::Vec3A::splat(1e-6));
    let key = |b: &Aabb| -> u32 {
        let t = ((b.center() - all.min) / size)
            .clamp(gizmo_math::Vec3A::ZERO, gizmo_math::Vec3A::ONE)
            * 1023.0;
        // A non-finite centre sorts first rather than poisoning the order.
        let q = |v: f32| if v.is_finite() { v as u32 } else { 0 };
        spread(q(t.x)) | (spread(q(t.y)) << 1) | (spread(q(t.z)) << 2)
    };
    // (each with its place in the list, so that equal ones keep their order)
    let mut keys: Vec<u64> = (bounds.iter().enumerate())
        .map(|(i, b)| u64::from(key(b)) << 32 | i as u64)
        .collect();
    keys.sort_unstable();
    for (at, key) in order.iter_mut().zip(keys) {
        *at = key as u32;
    }
    order
}

/// The ten low bits of `v` with two zero bits between each: one axis of a 30-bit Morton code.
fn spread(v: u32) -> u32 {
    let mut x = v & 0x3ff;
    x = (x | (x << 16)) & 0x0300_00ff;
    x = (x | (x << 8)) & 0x0300_f00f;
    x = (x | (x << 4)) & 0x030c_30c3;
    (x | (x << 2)) & 0x0924_9249
}

/// `bounds` — already in [`spatial_order`], their instances at `first..` in the buffer — cut into
/// runs of [`SHADOW_CHUNK`], appended to `out`.
pub fn chunk(bounds: &[Aabb], first: u32, out: &mut Vec<ShadowChunk>) {
    chunk_by(bounds, SHADOW_CHUNK, first, out);
}

/// [`chunk`] in runs of `size` ([`chunk_size`]), the size `bounds` were put in order for
/// ([`spatial_order_for`]).
pub fn chunk_by(bounds: &[Aabb], size: usize, first: u32, out: &mut Vec<ShadowChunk>) {
    let size = size.max(1);
    for (i, run) in bounds.chunks(size).enumerate() {
        let start = first + (i * size) as u32;
        out.push(ShadowChunk {
            range: start..start + run.len() as u32,
            bounds: run.iter().fold(Aabb::empty(), |a, b| a.merge(*b)),
        });
    }
}

/// The instance ranges of `chunks` a pass through `frustum` draws: the chunks it meets, a run of
/// neighbours as one range, each clamped to the `uploaded` instances that reached the buffer.
pub fn visible_ranges<'a>(
    chunks: &'a [ShadowChunk],
    frustum: &'a Frustum,
    uploaded: u32,
) -> impl Iterator<Item = Range<u32>> + 'a {
    visible_runs(chunks, |b| frustum.intersects_aabb(*b), uploaded, |_| 0.0).map(|(_, range)| range)
}

/// [`visible_ranges`] of the chunks whose box `meets` says the pass draws, each with how near the light its
/// nearest chunk is, as `depth` says of a chunk's box ([`depth_from`]).
pub fn visible_runs<'a>(
    chunks: &'a [ShadowChunk],
    meets: impl Fn(&Aabb) -> bool + 'a,
    uploaded: u32,
    depth: impl Fn(&Aabb) -> f32 + 'a,
) -> impl Iterator<Item = (f32, Range<u32>)> + 'a {
    let mut seen = chunks
        .iter()
        .filter(move |c| meets(&c.bounds))
        .map(move |c| (depth(&c.bounds), c.range.clone()))
        .peekable();
    std::iter::from_fn(move || {
        let (mut near, mut range) = seen.next()?;
        while let Some((also, next)) = seen.peek() {
            if next.start != range.end {
                break;
            }
            near = near.min(*also);
            range.end = next.end;
            seen.next();
        }
        Some((near, range.start.min(uploaded)..range.end.min(uploaded)))
    })
    .filter(|(_, r)| !r.is_empty())
}

/// How far into the view of `view_proj` a box begins: a light's direction in a cascade, the distance
/// before a spot or a cube's face. In units of its own for each, to put casters in order by.
pub fn depth_from(view_proj: &Mat4) -> impl Fn(&Aabb) -> f32 {
    // A perspective's `w` is the distance before it; an orthographic one's is 1 everywhere, its `z` runs
    // with it.
    let across = view_proj.row(3);
    let row = if across.truncate() == Vec3::ZERO {
        view_proj.row(2)
    } else {
        across
    };
    let (along, start) = (Vec3A::from(row.truncate()), row.w);
    move |b| along.dot(b.center()) - along.abs().dot((b.max - b.min) * 0.5) + start
}

/// How many steps of depth [`nearest_first`] tells apart.
const DEPTH_STEPS: f32 = 32.0;

/// Puts `draws`, each with its depth ([`visible_runs`]), in the order of their distance from the light,
/// so that what is nearest is in the map before what it hides and those texels are not drawn twice. The map is
/// the same in any order. In steps, a thirty-second of what the draws span: those of a step keep the order they
/// came in, which is by what is bound, so that they are still drawn as one.
pub fn nearest_first<T>(draws: &mut [(f32, T)]) {
    let finite = draws.iter().map(|d| d.0).filter(|d| d.is_finite());
    let (near, far) = finite.fold((f32::MAX, f32::MIN), |(a, b), d| (a.min(d), b.max(d)));
    let step = (far - near) / DEPTH_STEPS;
    if step > 0.0 {
        // (What has no depth goes with the nearest.)
        draws.sort_by_key(|d| ((d.0 - near) / step) as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cascade's depth and a spot's both grow away from the light, and a box begins at its nearest corner.
    #[test]
    fn depth_grows_away_from_the_light() {
        let eye = Vec3::new(3.0, 40.0, 5.0);
        let look = Mat4::look_at_rh(eye, Vec3::new(3.0, 0.0, 5.0), Vec3::X);
        let high = Aabb::new(Vec3::new(2.0, 18.0, 4.0), Vec3::new(4.0, 20.0, 6.0));
        let low = Aabb::new(Vec3::new(2.0, 0.0, 4.0), Vec3::new(4.0, 2.0, 6.0));
        let tall = Aabb::new(Vec3::new(2.0, 0.0, 4.0), Vec3::new(4.0, 20.0, 6.0));
        let spot = depth_from(&(Mat4::perspective_rh(1.0, 1.0, 0.1, 100.0) * look));
        assert!((spot(&high) - 20.0).abs() < 1e-3 && (spot(&low) - 38.0).abs() < 1e-3);
        let sun = depth_from(&(Mat4::orthographic_rh(-9.0, 9.0, -9.0, 9.0, 0.0, 100.0) * look));
        assert!(sun(&high) < sun(&low));
        for depth in [&spot as &dyn Fn(&Aabb) -> f32, &sun] {
            assert!((depth(&tall) - depth(&high)).abs() < 1e-5);
        }
    }

    /// The nearest first, those about as near in the order they came, and one with no depth not in the way.
    #[test]
    fn draws_go_nearest_first_in_steps() {
        let mut draws = vec![
            (64.0, 'a'),
            (0.5, 'b'),
            (0.0, 'c'),
            (f32::NAN, 'd'),
            (33.0, 'e'),
            (32.1, 'f'),
        ];
        nearest_first(&mut draws);
        let order: String = draws.iter().map(|d| d.1).collect();
        assert_eq!(order, "bcdefa");
        let mut alike = vec![(2.0, 'x'), (2.0, 'y')];
        nearest_first(&mut alike);
        assert_eq!(alike[0].1, 'x');
    }

    fn cube_at(x: f32, z: f32) -> Aabb {
        Aabb::new(
            Vec3::new(x - 0.5, 0.0, z - 0.5),
            Vec3::new(x + 0.5, 1.0, z + 0.5),
        )
    }

    /// A 64 × 64 grid of boxes, spawned row by row.
    fn grid() -> Vec<Aabb> {
        (0..64 * 64)
            .map(|i| cube_at((i % 64) as f32 * 2.0, (i / 64) as f32 * 2.0))
            .collect()
    }

    /// In spatial order, a chunk is a patch of the grid, not a strip across it: no chunk's box is
    /// wider than 16 m on any side (an 8 × 8 patch is 15 m), where in spawn order every chunk is a
    /// whole row, 127 m long.
    #[test]
    fn spatial_order_makes_compact_chunks() {
        let bounds = grid();
        let order = spatial_order(&bounds);
        let mut sorted: Vec<u32> = order.clone();
        sorted.sort_unstable();
        assert_eq!(
            sorted,
            (0..bounds.len() as u32).collect::<Vec<_>>(),
            "a permutation"
        );
        let ordered: Vec<Aabb> = order.iter().map(|&i| bounds[i as usize]).collect();
        let mut chunks = Vec::new();
        chunk(&ordered, 100, &mut chunks);
        assert_eq!(chunks.len(), 64);
        assert_eq!(chunks[0].range, 100..164);
        assert_eq!(chunks.last().unwrap().range.end, 100 + 64 * 64);
        for c in &chunks {
            let size = c.bounds.max - c.bounds.min;
            assert!(size.x <= 16.0 && size.z <= 16.0, "a chunk {size:?} across");
        }
        let mut unsorted = Vec::new();
        chunk(&bounds, 0, &mut unsorted);
        assert!(
            (unsorted[0].bounds.max.x - unsorted[0].bounds.min.x) > 100.0,
            "spawn order: a row"
        );
    }

    /// A heavy mesh's chunks are small, and a lamp's pass draws few of its instances past the ones it
    /// meets: a third of what chunks of 64 drew it, at most.
    #[test]
    fn a_heavy_mesh_is_cut_finer() {
        assert_eq!(chunk_size(12), SHADOW_CHUNK, "a crate");
        assert_eq!(chunk_size(0), SHADOW_CHUNK);
        assert_eq!(chunk_size(1_000), 8);
        assert_eq!(chunk_size(100_000), 1);
        let bounds: Vec<Aabb> = (0..16 * 16)
            .map(|i| cube_at((i % 16) as f32 * 1.3, (i / 16) as f32 * 1.3))
            .collect();
        let view_proj = Mat4::perspective_rh(80f32.to_radians(), 1.0, 0.05, 6.0)
            * Mat4::look_to_rh(Vec3::new(10.0, 4.0, 10.0), Vec3::NEG_Y, Vec3::Z);
        let frustum = Frustum::from_matrix(&view_proj);
        let drawn = |size: usize| -> u32 {
            let order = spatial_order_for(&bounds, size);
            let ordered: Vec<Aabb> = order.iter().map(|&i| bounds[i as usize]).collect();
            let mut chunks = Vec::new();
            chunk_by(&ordered, size, 0, &mut chunks);
            let ranges: Vec<Range<u32>> = visible_ranges(&chunks, &frustum, u32::MAX).collect();
            for (slot, b) in ordered.iter().enumerate() {
                assert!(
                    !frustum.intersects_aabb(*b)
                        || ranges.iter().any(|r| r.contains(&(slot as u32))),
                    "box {slot} meets the frustum and is not drawn"
                );
            }
            ranges.iter().map(|r| r.end - r.start).sum()
        };
        let (fine, coarse) = (drawn(chunk_size(1_000)), drawn(SHADOW_CHUNK));
        assert!(fine > 0 && fine * 3 <= coarse, "{fine} against {coarse}");
    }

    /// A batch no larger than a chunk keeps its order: there is nothing to cull inside it.
    #[test]
    fn a_small_batch_keeps_its_order() {
        let bounds: Vec<Aabb> = (0..10).rev().map(|i| cube_at(i as f32, 0.0)).collect();
        assert_eq!(spatial_order(&bounds), (0..10).collect::<Vec<u32>>());
    }

    /// A frustum looking at one corner of the grid draws the chunks there and no others, and
    /// neighbouring chunks come out as one range, clamped to what reached the buffer.
    #[test]
    fn a_pass_draws_the_chunks_its_frustum_meets() {
        let bounds = grid();
        let order = spatial_order(&bounds);
        let ordered: Vec<Aabb> = order.iter().map(|&i| bounds[i as usize]).collect();
        let mut chunks = Vec::new();
        chunk(&ordered, 0, &mut chunks);
        // A spot 4 m over the grid's first corner, looking down, 40° half-angle, 12 m reach.
        let view_proj = Mat4::perspective_rh(80f32.to_radians(), 1.0, 0.05, 12.0)
            * Mat4::look_to_rh(Vec3::new(3.0, 4.0, 3.0), Vec3::NEG_Y, Vec3::Z);
        let frustum = Frustum::from_matrix(&view_proj);
        let ranges: Vec<Range<u32>> = visible_ranges(&chunks, &frustum, u32::MAX).collect();
        let drawn: u32 = ranges.iter().map(|r| r.end - r.start).sum();
        assert!(
            drawn > 0 && drawn <= 4 * SHADOW_CHUNK as u32,
            "{drawn} of 4096 instances drawn"
        );
        for pair in ranges.windows(2) {
            assert!(pair[0].end < pair[1].start, "neighbours merged: {ranges:?}");
        }
        // Every box the frustum meets is in a drawn range.
        for (slot, b) in ordered.iter().enumerate() {
            if frustum.intersects_aabb(*b) {
                assert!(
                    ranges.iter().any(|r| r.contains(&(slot as u32))),
                    "box {slot} meets the frustum and is not drawn"
                );
            }
        }
        // Clamped to the buffer.
        let clamped: Vec<Range<u32>> = visible_ranges(&chunks, &frustum, 10).collect();
        assert!(clamped.iter().all(|r| r.end <= 10));
    }

    /// A frustum that takes in everything draws everything, as one range.
    #[test]
    fn a_pass_over_everything_draws_one_range() {
        let bounds = grid();
        let mut chunks = Vec::new();
        chunk(&bounds, 7, &mut chunks);
        let frustum = Frustum::from_matrix(
            &(Mat4::orthographic_rh(-1000.0, 1000.0, -1000.0, 1000.0, -1000.0, 1000.0)),
        );
        let ranges: Vec<Range<u32>> = visible_ranges(&chunks, &frustum, u32::MAX).collect();
        assert_eq!(ranges, vec![7..7 + 64 * 64]);
    }
}
