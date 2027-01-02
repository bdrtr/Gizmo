//! Draw-item batching + the per-frame render cache — extracted from `default_render_pass`.
//!
//! `collect_draw_items` walks the world's meshes (both the direct component form and the
//! asset-handle form), frustum-culls against the camera and the shadow cascades, groups the
//! survivors into instanced batches keyed by (mesh, material, skeleton, routing flags),
//! uploads the instance buffer, and returns the `DrawItem` list plus how many instances
//! actually fit the GPU buffer. Pure move out of mod.rs — no behaviour change.

use super::*;
use gizmo_core::Entity;

mod instance_sets;
#[cfg(not(gizmo_forward_only))]
pub(super) use instance_sets::Cull;

#[derive(Default)]
/// The per-frame batching scratch: what was grouped, the instance data for it, and the draw
/// items the passes record from.
///
/// Held in a thread-local and cleared each frame rather than rebuilt, so a steady scene stops
/// reallocating after its first frame.
pub struct RenderCache {
    /// The walk's entities, and what each thread made of its share (`Walk::kept_walk`): scratch, its
    /// allocations kept.
    found: Vec<Found>,
    parts: Vec<Part>,
    /// FxHash, not SipHash: this map is hashed once per drawn object, and its keys are pointers
    /// and flags the engine made — nothing an attacker chooses, so SipHash's resistance to flooding
    /// buys nothing and costs a long hash of a fifteen-field key, every object, every frame.
    ///
    /// The batches themselves live in a vector, in the order they were first seen, and the map only
    /// says which slot holds a key; `hints` remembers, per entity id, the slot it went to last
    /// collection, tried before the map and checked against the key. A static scene walks its
    /// entities in the same order every frame, so the slots it touches are touched in order.
    slots: rustc_hash::FxHashMap<BatchKey, u32>,
    /// Every batch, by slot.
    pub(crate) batches: Vec<BatchData>,
    /// Per entity id, the slot it was batched into last time (`u32::MAX`: none yet).
    hints: Vec<u32>,
    /// This collection's objects, in walk order — written one after another, then dealt out into
    /// the flat per-batch runs below. Until 2026-11-17 each object was pushed straight into its
    /// batch's own six vectors: in a scene where every object is its own batch (merged, unique
    /// meshes), that was a handful of scattered heap buffers touched per object, every frame.
    records: Vec<Record>,
    /// The instances of those that are not a crowd's ([`Record::from`]).
    made: Vec<crate::renderer::gpu_types::InstanceRaw>,
    /// What a crowd's meshes share — see [`kinds`](super::kinds).
    kinds: super::kinds::Kinds,
    /// Which record each instance is, index for index (`lay_out_instances`), in the order the draw items index
    /// them and the GPU buffer holds them: region A — every batch's camera-visible instances, batch after batch
    /// (`BatchData::camera` is a batch's run) — then region B, every batch's off-screen shadow casters
    /// (`BatchData::shadow`, counted from the end of region A). The instances themselves are made straight into
    /// the memory they are uploaded from ([`RenderCache::instance`]).
    order: Vec<u32>,
    /// Scratch: per slot, the two counts, then the two write cursors.
    cursors: Vec<[u32; 2]>,
    /// The world box of each instance, index for index: what the shadow passes' runs are cut by.
    bounds: Vec<crate::math::Aabb>,
    /// What each instance draws of its batch's buffers, index for index — see [`MeshRange`].
    ranges: Vec<MeshRange>,
    /// What the sun's cascades draw in their place, of this collection's records ([`Record::casts`]).
    casts: Vec<CascadeRanges>,
    /// One entry per batch: the geometry to bind and how many instances of it to draw.
    pub draw_items: Vec<DrawItem>,
    /// The first-seen numbers `opaque_order` orders batches by.
    ranks: Ranks,
    /// The last batch's serial (`BatchData::serial`).
    next_serial: u64,
    /// What is kept of each object between collections — see [`kept`](super::kept).
    kept: super::kept::KeptScene,
    /// Every `MeshInstances` set's instances, uploaded — see [`instance_sets`].
    sets: instance_sets::SetStore,
    /// The memory a crowd is listed in ([`emptied`]): it is megabytes, and new ones are slow to come by.
    crowd: Vec<Walked<'static>>,
    /// Where each record goes ([`lay_out_instances`]).
    placing: Vec<u32>,
}

thread_local! {
    static RENDER_CACHE: std::cell::RefCell<RenderCache> = std::cell::RefCell::new(RenderCache::default());
}

/// The culling of every set whose impostors the calling thread draws culled
/// (`MeshInstances::with_occlusion_culling`): for the tests.
#[cfg(all(test, not(gizmo_forward_only)))]
pub(super) fn impostor_culls() -> Vec<std::sync::Arc<Cull>> {
    RENDER_CACHE.with(|rc| rc.borrow().sets.culls())
}

/// Empties the render cache of the calling thread — for a test that wants a clean frame, or a host
/// that has torn its renderer down. The cache belongs to the thread that draws: with a render
/// thread, that is the render thread (call it from a stage's `draw`), and a call from anywhere
/// else empties a cache nothing uses. A batch nothing has drawn for a few collections leaves it on
/// its own (`IDLE_COLLECTIONS`), so this is not needed to keep it from growing.
pub fn clear_render_cache() {
    // (Nothing to do on a thread that is ending, its cache gone already, or in a frame being unwound.)
    let _ = RENDER_CACHE.try_with(|rc| {
        if let Ok(mut cache) = rc.try_borrow_mut() {
            *cache = RenderCache::default();
        }
    });
}

/// How many batches the calling thread has kept: for the tests.
#[cfg(test)]
pub(crate) fn kept_batches() -> usize {
    RENDER_CACHE.with(|rc| rc.borrow().batches.len())
}

/// One object of a collection, before it is dealt into its batch's run.
#[derive(Clone, Copy)]
struct Record {
    slot: u32,
    camera: bool,
    /// Its instance's model, pose (`InstanceRaw::skin`) and model last frame: what of a crowd's instance is its
    /// own. The rest is made where it goes (`lay_out_instances`): whole instances were megabytes written here,
    /// read back and written again.
    model: [[f32; 4]; 4],
    skin: [f32; 4],
    previous: [[f32; 4]; 4],
    /// Which of [`RenderCache::made`] its instance is, or, with [`OF_CROWD`], which of the crowd it is made for.
    from: u32,
    bounds: crate::math::Aabb,
    range: MeshRange,
    /// Where in [`RenderCache::casts`] what the cascades draw it by is, one past; 0 for what they draw by
    /// its `range`.
    casts: u32,
}

/// In [`Record::from`].
const OF_CROWD: u32 = 1 << 31;

/// Each of the sun's cascades' `first` and `count` of the indices ([`MeshRange`]) for one instance.
type CascadeRanges = [(u32, u32); crate::renderer::csm::CASCADES_DRAWN];

/// What a collection's instances are drawn by into the cascades, where that is not their `MeshRange`.
#[derive(Debug)]
pub(super) struct Casts {
    /// Of each instance, as [`Record::casts`].
    of: Vec<u32>,
    ranges: Vec<CascadeRanges>,
}

/// How far off, in pixels, a coarser list of a mesh's triangles may be where it is drawn.
pub(super) const UNSEEN: f32 = 0.5;

/// How far off it may be in a shadow map, in texels: as far as a lookup is pushed off the surface before it
/// is compared (`SHADOW_BIAS_METRES`'s neighbours in `common.wgsl`), so that what is drawn finer does not fall
/// into its own shadow.
const UNSEEN_IN_SHADOW: f32 = 2.0;

/// The coarsest of a mesh's `levels` (`Mesh::coarser`) that is nowhere off by more than `off` pixels, for
/// an instance whose box's radius is `pixels` on screen, or texels of both in a shadow map; `None` where the
/// mesh itself is to be drawn.
fn coarsest_unseen(
    levels: &[crate::renderer::components::CoarserLevel],
    pixels: f32,
    off: f32,
) -> Option<crate::renderer::components::CoarserLevel> {
    let fine = levels.partition_point(|level| level.error * pixels <= off);
    fine.checked_sub(1).map(|at| levels[at])
}

/// In place of a [`Record`]'s slot, what has no place among the instances: left out of this view, off every
/// screen, hidden behind an occluder, and drawn but by a record of its own, its batch not known yet.
const MISSING: u32 = u32::MAX;
const CULLED: u32 = u32::MAX - 1;
const UNPLACED: u32 = u32::MAX - 2;

impl Record {
    /// One that is no instance, and why ([`MISSING`] and on).
    fn nothing(why: u32) -> Self {
        Self {
            slot: why,
            camera: false,
            model: [[0.0; 4]; 4],
            skin: [0.0; 4],
            previous: [[0.0; 4]; 4],
            from: 0,
            bounds: crate::math::Aabb::empty(),
            range: MeshRange::default(),
            casts: 0,
        }
    }

    /// Whether it is an instance of a batch.
    fn placed(&self) -> bool {
        self.slot < UNPLACED
    }
}

/// Which part of its batch's buffers one instance draws: `first..first + count` of the index buffer
/// (with `base_vertex`) when the batch is indexed, of the vertex buffer when it is not.
///
/// Per instance, not per batch: a batch is the buffers, the material and the routing, and the meshes
/// in it may differ — every mesh made in a `MeshArena` shares a buffer with the others, so a merged
/// city's pieces of one texture are one batch, not one batch each. Instances of one mesh carry the
/// same range, and a run of them is drawn as one instanced draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub(super) struct MeshRange {
    pub(super) first: u32,
    pub(super) count: u32,
    pub(super) base_vertex: i32,
    /// Where a shadow map draws it from, where nothing but the vertices' places decides its shadow:
    /// `Mesh::shadow_first_index`, or `first` for a mesh without one or an instance not drawn by it.
    pub(super) shadow_first: u32,
}

/// `range` of a flat per-batch array: a batch's `(start, len)` run.
fn run((start, len): (u32, u32)) -> std::ops::Range<usize> {
    start as usize..(start + len) as usize
}

/// How many of a batch's instances, which draw `ranges`, a shadow pass takes or leaves together: by the
/// triangles of the average one (`gizmo_renderer::shadow_culling::chunk_size`).
fn shadow_chunk_size(ranges: &[MeshRange]) -> usize {
    let corners: usize = ranges.iter().map(|r| r.count as usize).sum();
    gizmo_renderer::shadow_culling::chunk_size(corners / 3 / ranges.len().max(1))
}

/// Compresses anisotropy/clear_coat/subsurface into a single f32 with decimal-digit packing
/// (no separate field in InstanceRaw). It MUST MATCH the unpack in gbuffer.wgsl fs_main:
///   subsurface = floor(w/1e6)/100 · clear_coat = floor((w mod 1e6)/1e3)/1e3
///   anisotropy = (w mod 1e3)/1e3
/// anisotropy and clear_coat are 3-digit fields (0..999). `floor(1.0*1000)=1000` is one digit
/// too many and OVERFLOWS into the neighboring field (for the legal clamped `1.0` endpoints) →
/// bound the field with .min(999.0); `1.0` is now read as `0.999` (unnoticeable) instead of
/// corrupting the neighbor. (Long-term robust fix: separate InstanceRaw fields — this scheme
/// also loses integer precision above 2^24 in f32.)
/// Representative camera distance of an instanced batch: distance from `cam_pos` to the
/// centroid of the batch's instance world positions (the translation column of each
/// `InstanceRaw::model`). Used to order transparent batches back-to-front. Per-batch (not
/// per-instance) granularity — coarse for a batch spread across depth, but far better than
/// the arbitrary HashMap order it replaces, and exact for the common single-instance case.
/// Where a batch sits in the frame's paint order. Lower draws first; the `Ord` derive IS the
/// ordering, so the variants must stay in this sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum DrawLayer {
    /// A painted backdrop — the scene's own sky/panorama geometry. First, before anything
    /// else in the frame.
    ///
    /// This is one of the three properties `MaterialType::Backdrop` has to hold (see
    /// `gizmo_renderer::backdrop`), and it is the only one the shader and the pipeline state
    /// cannot express, because neither of them knows what else is in the frame. It is not
    /// redundant with the far-plane depth pin: the pin keeps a backdrop from occluding OPAQUE
    /// geometry, which is depth-tested, but a transparent object writes no depth and blends
    /// with whatever is already in the target — so a backdrop drawn after it paints straight
    /// over it. Drawn first, the backdrop is underneath by construction.
    Backdrop,
    /// The solid world. Relative order is irrelevant — the depth buffer resolves it.
    Opaque,
    /// Water that blends (`gizmo_renderer::water`): a surface that writes depth, over the world it
    /// shows the bottom of and ahead of the glass a sea is seen through. The frame is copied for it
    /// between `Opaque` and this. It was `Transparent` until 2026-12-26, drawn after the glass, which
    /// writes depth too: through a wheelhouse window there was no sea.
    Water,
    /// Glass ([`Material::is_transmissive`](crate::renderer::components::Material::is_transmissive)):
    /// after the world it looks through, ahead of what blends over everything. The frame is
    /// copied ahead of this.
    Transmissive,
    /// Blended geometry, sorted back-to-front among itself.
    Transparent,
    /// Drawn over all of it ([`Material::on_top`](crate::renderer::components::Material::on_top)):
    /// no depth test, so nothing drawn after it may cover it. Back to front among itself.
    Overlay,
}

/// Whether a material's draw goes into the blended bucket rather than the opaque one.
///
/// Two ways in: the material says so, or its albedo alpha is under 1 — the inference that lets
/// `Material::with_pbr(colour_with_alpha, …)` do the obvious thing without a second call.
///
/// **A cut-out is the exception, and it used not to be.** [`Material::alpha_cutoff`]'s own
/// contract is that discarding *keeps the draw in the opaque pass*, "where depth is written and
/// order does not matter" — that is the whole reason a pierced fence is a cut-out and not a
/// transparent surface. But the inference above fired on alpha alone, so a material with a cutoff
/// stopped being a cut-out at exactly the moment its alpha fell below the threshold it was meant
/// to be tested against: it moved to the sorted, depth-write-free bucket and blended smoothly
/// instead of cutting. Found 2026-08-22 while building `demo/src/bin/transparency_3d.rs`, whose masked
/// spheres are supposed to blink and instead faded like everything else.
///
/// Materials that carry a cutoff and a full alpha — every glTF `AlphaMode::Mask` import, which is
/// what the field was added for — are unaffected either way.
/// `pub` since 2026-08-24, and for the reason `gizmo-renderer::routing` is: this is a *decision*,
/// and two draw loops answering it separately is how a capability dies. `gizmo-studio` used
/// `mat.is_transparent` alone, so a cut-out material blended in the viewport and cut in the game —
/// measured at **11 654 of 16 384** pixels that should have been discarded.
#[must_use]
pub fn draws_blended(is_transparent: bool, alpha: f32, alpha_cutoff: f32) -> bool {
    if alpha_cutoff > 0.0 {
        // A cut-out decides per texel, in the opaque pass. Only an explicit request moves it.
        return is_transparent;
    }
    is_transparent || alpha < 0.99
}

/// Which layer a batch belongs to, from its routing flags.
///
/// `Backdrop` wins over `Transparent` deliberately. A backdrop material may well carry a
/// sub-1.0 albedo alpha (a haze pass over the skyline), and `is_transparent` is inferred from
/// that alpha — but a backdrop that sorted into the transparent bucket would be painted over
/// the world it is behind, which is the exact failure the layer exists to prevent.
pub(crate) fn draw_layer(
    is_backdrop: bool,
    is_water: bool,
    is_transmissive: bool,
    is_transparent: bool,
    on_top: bool,
) -> DrawLayer {
    if on_top {
        DrawLayer::Overlay
    } else if is_backdrop {
        DrawLayer::Backdrop
    } else if is_water && is_transparent {
        DrawLayer::Water
    } else if is_transmissive {
        DrawLayer::Transmissive
    } else if is_transparent {
        DrawLayer::Transparent
    } else {
        DrawLayer::Opaque
    }
}

/// Where a view draws its opaque baked-lit surfaces, decided once a view by what reads them there
/// (`systems::render`, beside `velocity_read`), so that every pass takes the same decision. Pay for
/// what is used: the G-buffer costs a baked-lit city twice the forward draw (`nfsu2-gizmo`, a Radeon
/// 780M, 2026-11-19), and the reflections need only three of its targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BakedRoute {
    /// Forward, the colour alone: nothing reads them anywhere else.
    Forward,
    /// Forward, with what screen-space reflections read of them written beside the colour (RT1, RT2,
    /// RT5's `w` — `DeferredState::baked_reflective_pipelines`): the reflections are on and nothing
    /// else reads them.
    Reflective,
    /// Into the G-buffer (`gbuffer.wgsl`'s `fs_baked`), finished by the lighting pass: a decal, which is
    /// projected onto the G-buffer, reads them there.
    GBuffer,
}

/// Draw-order comparator for correct compositing. Backdrops come first, then the opaque world
/// (whose relative order is irrelevant — the depth buffer resolves it), then transparent
/// batches back-to-front (farthest first) because the transparent pipeline disables
/// depth-write, so ONLY draw order determines the blended result.
///
/// Backdrops are ALSO sorted back-to-front among themselves, for the same reason and one
/// more: every backdrop vertex is pinned to the same NDC depth, so the depth buffer cannot
/// separate two overlapping panels even in principle. Each arg is `(layer, sort_depth)`.
pub(crate) fn cmp_draw_order(a: (DrawLayer, f32), b: (DrawLayer, f32)) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match a.0.cmp(&b.0) {
        // Same layer: the opaque world needs no order, the two depth-write-disabled layers
        // are composited by paint order alone → farther one first (descending depth).
        Ordering::Equal => match a.0 {
            DrawLayer::Opaque => Ordering::Equal,
            DrawLayer::Backdrop
            | DrawLayer::Water
            | DrawLayer::Transmissive
            | DrawLayer::Transparent
            | DrawLayer::Overlay => b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal),
        },
        different => different,
    }
}

/// Within a blended layer, the lower `MeshRenderer::render_order` first (three.js's `renderOrder`); the
/// distance sort only orders draws of one order. Opaque and glass draws are not ordered by it.
pub(crate) fn cmp_render_order(layer: DrawLayer, a: i32, b: i32) -> std::cmp::Ordering {
    match layer {
        DrawLayer::Transparent | DrawLayer::Overlay => a.cmp(&b),
        _ => std::cmp::Ordering::Equal,
    }
}

/// Puts `items` in the order `order` names: `order` lists, position by position, the index of the
/// item that goes there. Each item moves once along the permutation's cycles, rather than once per
/// comparison as in a sort.
fn permute_into_order<T>(items: &mut [T], order: impl Iterator<Item = usize>) {
    // `from[i]`: where the item that belongs at `i` is now.
    let mut from: Vec<usize> = order.collect();
    debug_assert_eq!(from.len(), items.len());
    for start in 0..from.len() {
        // Follow the cycle through `start`, swapping each place's item in.
        let mut at = start;
        while from[at] != start {
            let next = from[at];
            items.swap(at, next);
            from[at] = at;
            at = next;
        }
        from[at] = at;
    }
}

/// First-seen numbers for the handles a batch is drawn with — its mesh buffer, its material's bind
/// group, its skeleton's — so that the opaque world can be ordered by them (`BatchData::order`).
///
/// wgpu's handles order by their ids, and that comparison goes through wgpu's dispatch: sorting
/// 11 685 draws by it every frame cost 3 ms, more than it saved. A number taken when the batch is
/// made sorts for nothing, and first-seen numbers come in the order the scene was built, the same
/// run to run, as the order of two coplanar opaque draws has to be. A handle's number is let go
/// with the last batch that holds it.
#[derive(Default)]
struct Ranks {
    of: rustc_hash::FxHashMap<usize, (u32, u32)>,
    next: u32,
}

impl Ranks {
    fn take(&mut self, handle: usize) -> u32 {
        let next = &mut self.next;
        let entry = self.of.entry(handle).or_insert_with(|| {
            let rank = *next;
            *next = next.wrapping_add(1);
            (rank, 0)
        });
        entry.1 += 1;
        entry.0
    }

    fn release(&mut self, handle: usize) {
        if let Some(entry) = self.of.get_mut(&handle) {
            entry.1 -= 1;
            if entry.1 == 0 {
                self.of.remove(&handle);
            }
        }
    }
}

/// Where an opaque batch goes in the frame: by what the passes bind for it — the pipeline its flags
/// route it to, a registered material or surface, its material's bind group, its skeleton's, its
/// mesh's buffer — so that draws sharing them follow one another.
///
/// The depth buffer decides what an opaque draw shows, so this order used to be left as the batches
/// were built: ECS order, in a city one cell after another and a different texture every draw. wgpu
/// validates and tracks every bind group set on a pass (`flush_bindings`, each group's texture init
/// actions) and skips one set again unchanged, so a run sharing a material binds it once: in the
/// static city measurement, `CommandEncoder::finish` 7.6 → 4.3 ms. It is also what lets a run sharing
/// a buffer become one draw.
fn opaque_order(key: &BatchKey, ranks: &mut Ranks) -> u128 {
    let id = |i: Option<u32>| u128::from(i.map_or(0, |i| i.saturating_add(1)) & 0xFFFF);
    let material = u128::from(ranks.take(key.mat_id));
    let skeleton = u128::from(
        key.skeleton_id
            .map_or(0, |s| ranks.take(s).saturating_add(1))
            & 0xF_FFFF,
    );
    let mesh = u128::from(ranks.take(key.vbuf_id));
    route_order(key)
        | id(key.custom.map(|m| m.0)) << 100
        | id(key.surface.map(|m| m.0)) << 84
        | material << 52
        | skeleton << 32
        | mesh
}

/// The part of [`opaque_order`] that is the pipeline a key routes to: its top bits.
fn route_order(key: &BatchKey) -> u128 {
    let route = [
        key.is_skybox,
        key.is_water,
        key.is_grid,
        key.mirror.is_some(),
        key.baked_lit,
        key.unlit,
        key.discards,
        key.is_double_sided,
        key.lobes,
        key.details,
        key.wire.is_some(),
    ]
    .iter()
    .fold(0u128, |bits, &flag| bits << 1 | u128::from(flag));
    route << 116
}

/// Lets go of the numbers [`opaque_order`] took for `key`.
fn release_order(key: &BatchKey, ranks: &mut Ranks) {
    ranks.release(key.mat_id);
    if let Some(skeleton) = key.skeleton_id {
        ranks.release(skeleton);
    }
    ranks.release(key.vbuf_id);
}

#[derive(Debug, Clone)]
/// One batched draw: the buffers to bind, and the instance range to draw them with.
pub struct DrawItem {
    // Fields are `pub(super)` (= visible across the whole `render` module tree) so the sibling
    // `passes/` recorders can still read them now that DrawItem lives here, not in mod.rs.
    pub(super) vbuf: std::sync::Arc<wgpu::Buffer>,
    /// Whether `vbuf` holds compact vertices (`Mesh::compact`).
    pub(super) compact: bool,
    /// If `Some`, this batch is drawn with `draw_indexed`; if `None`, with a plain `draw`.
    /// Always `None` while a LOD level is active — see `collect_draw_items`.
    pub(super) ibuf: Option<std::sync::Arc<wgpu::Buffer>>,
    /// What every instance of the frame draws of its batch's buffers, by instance index — shared by
    /// all of the frame's items. See [`MeshRange`].
    pub(super) ranges: std::sync::Arc<[MeshRange]>,
    /// What the sun's cascades draw instead, where any instance has a coarser list of its own for them.
    pub(super) casts: Option<std::sync::Arc<Casts>>,
    /// The element width of `ibuf` — carried over from the mesh as-is, not derived.
    pub(super) index_format: wgpu::IndexFormat,
    pub(super) bind_group: std::sync::Arc<wgpu::BindGroup>,
    pub(super) unlit: bool,
    /// Baked lighting + the sun's cascade term: casts shadows and skips the G-buffer.
    pub(super) baked_lit: bool,
    pub(super) is_skybox: bool,
    /// A painted backdrop: `backdrop.wgsl` + the backdrop pipeline, drawn first
    /// (`DrawLayer::Backdrop`). See `gizmo_renderer::backdrop`.
    pub(super) is_backdrop: bool,
    /// A material the game registered. `Some(id)` sends this batch to
    /// `MaterialRegistry`'s pipeline instead of any of the engine's.
    pub(super) custom: Option<gizmo_renderer::custom_material::MaterialId>,
    /// A surface the game registered (`MaterialType::CustomSurface`): lit and routed as PBR, drawn
    /// with that surface's pipelines wherever the engine's material would use its own.
    pub(super) surface: Option<gizmo_renderer::custom_material::SurfaceId>,
    /// The mesh closes over a volume (`Mesh::closed`): the sun's cascades cast it from its front
    /// faces, and an open one from both (`pipelines::build_shadow_pipelines`). Read by `passes::shadow`.
    pub(super) closed: bool,
    /// The Gerstner water surface: `water.wgsl` and the water pipeline, chosen in
    /// `passes::forward`. Rides `unlit` out of the deferred and shadow passes like every other
    /// forward type, and this flag is what says *which* forward pipeline.
    pub(super) is_water: bool,
    /// The `PlanarReflection` this batch is: its own batch, because each mirror has its own capture.
    pub(super) mirror: Option<Entity>,
    /// The reference grid (`MaterialType::Grid`): drawn forward through `grid.wgsl`.
    pub(super) is_grid: bool,
    /// The material asked for both faces (`Material::with_double_sided`). Selects the cull-off
    /// variant of whichever pipeline this item lands in; see `passes::geometry`.
    pub(super) is_double_sided: bool,
    /// The material uses anisotropy, clear coat or subsurface, and needs the pipelines with them
    /// (`SceneState::lit_pipeline`). Always false where every lit pipeline has them.
    pub(super) lobes: bool,
    /// The forward-only path's middle tier: see `routing::needs_details`.
    pub(super) details: bool,
    /// Per-object shadow casting (`MeshRenderer::shadows`). Two objects sharing a mesh and a
    /// material can answer differently, so it belongs in the key. Read by `passes::shadow`, on every
    /// path (the forward-only one draws the sun's cascade and the local lights' layers since
    /// 2026-11-12).
    pub(super) casts_shadows: bool,
    /// Per-object visibility (`ShadowCasting::Only` casts without being drawn).
    pub(super) visible_in_camera: bool,
    pub(super) skeleton_bind_group: Option<std::sync::Arc<wgpu::BindGroup>>,
    /// The wireframe overlay's group 5, if this item's lines are drawn.
    pub(super) wire: Option<std::sync::Arc<wgpu::BindGroup>>,
    /// A cut-out or a LOD crossfade: its depth prepass has to discard too, or it writes depth over its
    /// own holes.
    pub(super) discards: bool,
    pub(super) is_transparent: bool,
    /// Glass: drawn in the forward pass after the frame was copied, by its own pipeline. Also
    /// `is_transparent`, which keeps it out of the G-buffer and the shadow maps.
    pub(super) is_transmissive: bool,
    /// How a transparent item blends (`Material::blend_mode`); `Alpha` for every opaque one.
    /// Picks the forward pipeline — see `passes::forward`.
    pub(super) blend_mode: crate::renderer::components::BlendMode,
    /// This batch's slot in the frame's paint order — see [`draw_layer`].
    pub(super) layer: DrawLayer,
    /// Drawn without a depth test, last (`Material::on_top`); an unlit draw's alone.
    pub(super) on_top: bool,
    /// Blended where it is nearest alone, its depth drawn first (`Material::single_layer`).
    pub(super) single_layer: bool,
    /// Into the G-buffer with its own depth, and not into the prepass (`Material::drawn_once`).
    pub(super) drawn_once: bool,
    /// `MeshRenderer::render_order`, a blended draw's; 0 for every opaque one.
    pub(super) render_order: i32,
    /// Darkened by the fog of war (`MeshRenderer::fog_of_war`): a forward draw's blend constant
    /// (`PassPlan::set_fog_weight`); the G-buffer reads it from the instance.
    pub(super) fog_of_war: bool,
    /// Start of this batch's CAMERA-visible instances in region A of the instance buffer.
    pub(super) first_instance: u32,
    /// Number of camera-visible instances (== the old camera-culled set). Main/geometry
    /// passes draw `first_instance .. first_instance + camera_count`.
    pub(super) camera_count: u32,
    /// Both regions' instances — the camera-visible ones (region A) and this batch's shadow-only
    /// casters, after every camera instance in region B (see `collect_draw_items`) — cut into
    /// spatial runs with a box each, for the shadow passes to draw the ones their frustum meets
    /// (`gizmo_renderer::shadow_culling`). Empty for a batch that casts nothing, and on a frame that
    /// draws no shadow map. Only the shadow passes read it.
    pub(super) shadow_chunks: Vec<gizmo_renderer::shadow_culling::ShadowChunk>,
    /// Representative distance used to sort BACKDROP and TRANSPARENT batches back-to-front
    /// (see `cmp_draw_order` / `batch_sort_depth`). 0.0 for opaque batches (unused —
    /// the depth buffer resolves opaque draw order).
    ///
    /// For a backdrop it is measured from the ORIGIN, not from the camera: a camera-locked
    /// instance's translation is already an offset from the viewer, so its length is the
    /// distance. Measuring it from `cam_pos` would sort the sky by how far the player has
    /// driven from the middle of the map.
    pub(super) sort_depth: f32,
    /// Where an opaque item goes among the others — [`opaque_order`].
    pub(super) order: u128,
    /// Every one of its camera-visible instances' world boxes, merged: what the forward-only path's
    /// decals ask of a draw before drawing it again under one (`passes::forward`'s decal redraw).
    /// Empty with none. That path's alone: the desktop's decals paint the G-buffer.
    #[cfg(gizmo_forward_only)]
    pub(super) bounds: crate::math::Aabb,
    /// A `MeshInstances` set's draw: its instances are in a buffer of its own, not the view's —
    /// `first_instance`, `camera_count` and `shadow_chunks` count that buffer. `None` for every
    /// batch of objects.
    pub(super) set: Option<SetDraw>,
}

/// Which of a culled set's impostors a G-buffer pass draws (`gizmo_renderer::impostor_cull`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CullStep {
    /// Those that showed the last time, with everything else the pass draws.
    First,
    /// Those that show and the first did not draw, in a pass of their own.
    Second,
}

/// The group a culled set's draw of `step` binds in the set's place, and its arguments.
#[cfg(not(gizmo_forward_only))]
fn culled_draw(
    cull: &instance_sets::Cull,
    step: CullStep,
) -> (&wgpu::BindGroup, (&wgpu::Buffer, u64)) {
    let draw = match step {
        CullStep::First => cull.first_draw(),
        CullStep::Second => cull.second_draw(),
    };
    (&cull.group, draw)
}

#[cfg(gizmo_forward_only)]
fn culled_draw(
    cull: &instance_sets::Cull,
    _: CullStep,
) -> (&wgpu::BindGroup, (&wgpu::Buffer, u64)) {
    match *cull {}
}

/// What a [`DrawItem`] of a `MeshInstances` set draws with in place of the view's instances
/// ([`instance_sets`]).
#[derive(Debug, Clone)]
pub(super) struct SetDraw {
    /// The set's instance group, bound where the view's is (`PassPlan::bind_set`).
    pub(super) group: std::sync::Arc<wgpu::BindGroup>,
    /// How many instances it holds: what its draws are clamped to, in place of the view's upload.
    pub(super) count: u32,
    /// What each instance draws of the buffers: they are all the entity's one mesh.
    pub(super) range: MeshRange,
    /// What its copies are drawn as into the G-buffer, if not as its mesh
    /// (`MeshInstances::with_impostor`): `None` too where its `MeshRenderer` cuts it.
    pub(super) impostor: Option<crate::renderer::components::Impostor>,
    /// What culling them takes, where its impostors are culled before they are drawn
    /// (`gizmo_renderer::impostor_cull`).
    pub(super) cull: Option<std::sync::Arc<instance_sets::Cull>>,
}

impl DrawItem {
    /// Whether the item is drawn into the G-buffer on a path that has one: what the deferred path
    /// lights (everything not `unlit`), and — on [`BakedRoute::GBuffer`] — an opaque baked-lit
    /// surface, which the lighting pass finishes as `baked_lit.wgsl` would (`gbuffer.wgsl`'s
    /// `fs_baked`). A blended baked-lit layer stays forward, where it composites in order; on the
    /// forward-only path there is no G-buffer and every one of them is drawn forward.
    pub(super) fn in_gbuffer(&self, baked: BakedRoute) -> bool {
        !self.unlit || (baked == BakedRoute::GBuffer && self.opaque_baked())
    }

    /// Whether the item is drawn by the forward pass's reflective baked-lit draw
    /// (`passes::record_baked_reflective`) rather than with the rest of the forward world: an opaque
    /// baked-lit surface on [`BakedRoute::Reflective`].
    pub(super) fn drawn_reflective(&self, baked: BakedRoute) -> bool {
        baked == BakedRoute::Reflective && self.opaque_baked()
    }

    fn opaque_baked(&self) -> bool {
        self.baked_lit && !self.is_transparent
    }

    /// Draws `instances` of this item into a [`PassPlan`](super::passes::plan::PassPlan): its
    /// buffers, bound when they change, and a draw per run of instances that draw the same range
    /// of them — one instanced draw for the copies of one mesh, one draw each for different meshes
    /// sharing the buffers, which the plan merges with the draws around them into one multi-draw.
    ///
    /// This is the ONE place where the indexed/plain decision is made. The engine has eight
    /// mesh draw sites (z-pass, G-buffer, two shadow passes, two branches in forward), and
    /// drawing an item indexed at one and plain at another produces an inconsistent frame — its
    /// most visible form is a shadow that does not match its object. If the branching is spread
    /// out, skipping one site becomes a silent bug.
    pub(super) fn plan_draw<'a>(
        &'a self,
        plan: &mut super::passes::plan::PassPlan<'a>,
        instances: std::ops::Range<u32>,
    ) {
        self.plan_draw_of(plan, instances, |_, range| range);
    }

    /// [`plan_draw`](Self::plan_draw) into a shadow map: by the mesh's shadow indices, where it has them
    /// and no fragment stage reads what they leave out; into the sun's `cascade`, if it is one, by as coarse
    /// a list as its texels allow, where nothing is cut out of it by its texture.
    pub(super) fn plan_shadow_draw<'a>(
        &'a self,
        plan: &mut super::passes::plan::PassPlan<'a>,
        instances: std::ops::Range<u32>,
        cascade: Option<usize>,
    ) {
        let cuts = self.discards || self.surface.is_some();
        let casts = cascade.zip(self.casts.as_deref().filter(|_| !cuts));
        self.plan_draw_of(plan, instances, |at, range| {
            let coarser = casts.and_then(|(cascade, casts)| {
                let of = casts.of[at as usize].checked_sub(1)?;
                Some(casts.ranges[of as usize][cascade])
            });
            let (first, count) = coarser.unwrap_or((
                if cuts {
                    range.first
                } else {
                    range.shadow_first
                },
                range.count,
            ));
            MeshRange {
                first,
                count,
                ..range
            }
        });
    }

    fn plan_draw_of<'a>(
        &'a self,
        plan: &mut super::passes::plan::PassPlan<'a>,
        instances: std::ops::Range<u32>,
        of: impl Fn(u32, MeshRange) -> MeshRange,
    ) {
        if instances.is_empty() {
            return;
        }
        plan.set_vertex_buffer(&self.vbuf, self.compact);
        if let Some(ibuf) = &self.ibuf {
            // Format mesh'ten geliyor: `Mesh::new_indexed` 65536 tekil vertex'e kadar `Uint16`
            // yazıyor. Türetmek değil TAŞIMAK önemli — tamponu yazıldığından farklı bir formatta
            // bağlamak çökmez, sessizce yanlış üçgen çizer.
            plan.set_index_buffer(ibuf, self.index_format);
        }
        // A set's instances are one mesh, in its own buffer: one draw, between its group and the
        // view's.
        if let Some(set) = &self.set {
            if plan.bind_set(&set.group) {
                self.plan_range(plan, of(0, set.range), instances);
                plan.unbind_set();
            }
            return;
        }
        let mut at = instances.start;
        while at < instances.end {
            let range = of(at, self.ranges[at as usize]);
            let mut end = at + 1;
            while end < instances.end && of(end, self.ranges[end as usize]) == range {
                end += 1;
            }
            self.plan_range(plan, range, at..end);
            at = end;
        }
    }

    /// What the G-buffer pass draws this item's copies as, if not as its mesh: a set's impostor
    /// (`MeshInstances::with_impostor`), where its material is the engine's own, lit and opaque.
    pub(super) fn impostor(&self) -> Option<crate::renderer::components::Impostor> {
        let engines = self.surface.is_none() && self.custom.is_none();
        let lit = !self.unlit && !self.baked_lit && !self.is_transparent;
        self.set.as_ref()?.impostor.filter(|_| engines && lit)
    }

    /// What culling this item's impostors takes, where the G-buffer pass culls them
    /// (`gizmo_renderer::impostor_cull`): a set the camera sees all of, drawn there as its
    /// [impostor](Self::impostor), with what culling it takes.
    pub(super) fn culled(&self, baked: BakedRoute, uploaded: u32) -> Option<&instance_sets::Cull> {
        let set = self.set.as_ref()?;
        let drawn = self.visible_in_camera && self.in_gbuffer(baked) && !self.is_transparent;
        let whole = self.camera_instance_range(uploaded) == (0..set.count);
        let cull = set.cull.as_deref()?;
        (drawn && whole && self.impostor().is_some()).then_some(cull)
    }

    /// Draws `instances` of this set as its [impostor](Self::impostor) into a [`PassPlan`]: four
    /// vertices a copy, from no vertex buffer, between the set's group and the view's. Where they are
    /// culled, `step` says which of them: those [`CullStep::First`] draws, of copies that showed the
    /// last time, or those [`CullStep::Second`] does, that show now and were not drawn.
    ///
    /// [`PassPlan`]: super::passes::plan::PassPlan
    pub(super) fn plan_impostor<'a>(
        &'a self,
        plan: &mut super::passes::plan::PassPlan<'a>,
        instances: std::ops::Range<u32>,
        culled: Option<(&'a instance_sets::Cull, CullStep)>,
    ) {
        let Some(set) = &self.set else {
            return;
        };
        if let Some((cull, step)) = culled {
            let (group, (buffer, offset)) = culled_draw(cull, step);
            if plan.bind_set(group) {
                plan.draw_unbuffered_indirect(buffer, offset);
                plan.unbind_set();
            }
        } else if !instances.is_empty() && plan.bind_set(&set.group) {
            plan.draw_unbuffered(0..4, instances);
            plan.unbind_set();
        }
    }

    /// One draw of `range` of the buffers, for `instances`: indexed when the item is.
    fn plan_range<'a>(
        &'a self,
        plan: &mut super::passes::plan::PassPlan<'a>,
        range: MeshRange,
        instances: std::ops::Range<u32>,
    ) {
        if self.ibuf.is_some() {
            plan.draw_indexed(
                range.first..range.first + range.count,
                range.base_vertex,
                instances,
            );
        } else {
            plan.draw(range.first..range.first + range.count, instances);
        }
    }

    /// How many instances the item's buffer holds for this frame: the view's upload, `uploaded`, or a
    /// set's own count. What every range of it is clamped to.
    pub(super) fn instance_limit(&self, uploaded: u32) -> u32 {
        self.set.as_ref().map_or(uploaded, |set| set.count)
    }

    /// Triangles its camera-visible instances draw, for `RenderStats`; a quad a copy of a set drawn as
    /// its impostor where the view draws `impostors` (the deferred path).
    pub(super) fn camera_triangles(&self, impostors: bool) -> u32 {
        match &self.set {
            Some(_) if impostors && self.impostor().is_some() => 2 * self.camera_count,
            Some(set) => set.range.count / 3 * self.camera_count,
            None => {
                let range = self.first_instance as usize
                    ..(self.first_instance + self.camera_count) as usize;
                self.ranges
                    .get(range)
                    .map_or(0, |r| r.iter().map(|r| r.count / 3).sum())
            }
        }
    }

    /// Camera-visible instance range (region A), clamped to what actually fit the GPU
    /// instance buffer (`uploaded`). `.max(start)` keeps the range non-reversed when this
    /// batch's region was entirely truncated (an empty range = a 0-instance no-op draw).
    ///
    /// **Not gated on the target**, unlike its shadow sibling below: the z-pass and the
    /// G-buffer pass call it too, and those compile on wasm. It used to be shadow-only —
    /// the geometry passes inlined the same expression — so the gate went unnoticed until
    /// they were switched to this helper and only the wasm build failed.
    pub(super) fn camera_instance_range(&self, uploaded: u32) -> std::ops::Range<u32> {
        self.first_instance
            ..(self.first_instance + self.camera_count)
                .min(self.instance_limit(uploaded))
                .max(self.first_instance)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct BatchKey {
    vbuf_id: usize,
    /// The index buffer, if the draw is indexed. Not where the mesh lies in either buffer: that is
    /// each instance's own (`MeshRange`), so meshes sharing a `MeshArena` buffer share a batch.
    ibuf_id: Option<usize>,
    /// Where it lies in them, for a blended draw: batches are what is put in order by distance among
    /// everything blended, so different meshes sharing a buffer are different batches there. And for one of
    /// a mesh's coarser levels (`Mesh::coarser`): a crowd's near and far ones, in one batch, would be a
    /// draw each where their ranges alternate.
    piece: Option<(u32, i32)>,
    mat_id: usize,
    skeleton_id: Option<usize>,
    // Pass-routing flags MUST be part of the key. `mat_id` is the material's
    // *texture* bind-group pointer, which the asset manager caches and shares
    // across distinct materials (e.g. the default white texture, or the same
    // file). Two materials that differ only in transparency / material type would
    // otherwise collide into one batch, and the batch would inherit whichever
    // entity the (unordered) ECS iteration hit first — so a transparent object
    // could render opaque, or a PBR object route through the unlit path, and
    // *which* one corrupts flips between frames. Keying on the routing flags keeps
    // same-routing instances batched while separating ones that render differently.
    is_transparent: bool,
    /// A different pipeline and a different layer, like every flag here.
    is_transmissive: bool,
    /// Which line colour's bind group, if its wireframe is drawn at all: another draw.
    wire: Option<usize>,
    /// Its prepass is another pipeline.
    discards: bool,
    /// The blend is baked into the pipeline, so — like every flag here — two materials that
    /// differ only in it must not share a batch.
    blend_mode: crate::renderer::components::BlendMode,
    /// Another pipeline and another layer.
    on_top: bool,
    /// Another pipeline, after another draw.
    single_layer: bool,
    /// Another pipeline, and no prepass.
    drawn_once: bool,
    /// Another place in the blended draws' order (`MeshRenderer::render_order`; 0 when opaque, so it splits
    /// no opaque batch).
    render_order: i32,
    /// Another blend constant for a forward draw (`MeshRenderer::fog_of_war`).
    fog_of_war: bool,
    unlit: bool,
    baked_lit: bool,
    is_skybox: bool,
    is_backdrop: bool,
    /// In the key for the same reason as the routing flags: the cull mode is baked into the
    /// pipeline, so two materials that differ only in this must not share a batch — the batch
    /// would inherit whichever entity the ECS iteration reached first, and a double-sided cloth
    /// would lose its back faces (or a solid wall gain interior ones) depending on the frame.
    is_double_sided: bool,
    /// Which lit pipeline: a material with anisotropy, clear coat or subsurface next to one without
    /// them can share a mesh and a texture bind group, and only one of the pipelines shades the first.
    lobes: bool,
    /// The same question for the tier below: a cut-out next to a plain surface can share them too.
    details: bool,
    /// Per-object shadow casting (`MeshRenderer::shadows`) — in the key for exactly the reason
    /// above: two objects sharing a mesh and a material can answer differently.
    casts_shadows: bool,
    /// Per-object visibility; `ShadowCasting::Only` casts without being drawn.
    visible_in_camera: bool,
    /// Which registered material, if any — in the key for the same reason as every flag above,
    /// and more sharply: two custom materials sharing a mesh and a texture bind group differ *only*
    /// here, so without this they would merge and one of the two pipelines would draw both.
    custom: Option<gizmo_renderer::custom_material::MaterialId>,
    /// Which registered surface, if any, for the same reason: two surfaces sharing a mesh and a
    /// texture bind group differ only here, and a surface and a `Pbr` material only here.
    surface: Option<gizmo_renderer::custom_material::SurfaceId>,
    /// Whether the mesh closes: the same buffer is the same mesh, but `Mesh::closed` is a field a
    /// game may set, and a batch casts by one answer.
    closed: bool,
    /// Water, for the same sharp reason. Water and unlit both set `unlit` (= `skips_deferred`),
    /// so a water material and an unlit one sharing a mesh and a cached texture bind group have
    /// an otherwise **identical** key — and the batch would inherit whichever the ECS iteration
    /// reached first, drawing one of the two with the other's pipeline.
    is_water: bool,
    mirror: Option<Entity>,
    /// The grid has its own pipeline, so it must not share a batch with anything that has not.
    is_grid: bool,
}

pub(crate) struct BatchData {
    vbuf: std::sync::Arc<wgpu::Buffer>,
    compact: bool,
    ibuf: Option<std::sync::Arc<wgpu::Buffer>>,
    index_format: wgpu::IndexFormat,
    bind_group: std::sync::Arc<wgpu::BindGroup>,
    skeleton_bind_group: Option<std::sync::Arc<wgpu::BindGroup>>,
    wire: Option<std::sync::Arc<wgpu::BindGroup>>,
    /// The key this batch was made for — what a slot hint is checked against — and so what it
    /// is: its routing flags are read from here.
    key: BatchKey,
    /// Where it goes among the opaque world — [`opaque_order`].
    order: u128,
    /// Which batch this is, of every batch the cache has made: an entry that noted its slot
    /// (`kept::Kept::slots`) checks it, since a batch let go gives its slot to another.
    pub(super) serial: u64,
    /// This collection's camera-visible instances: a `(start, len)` run of the cache's
    /// `camera_*` arrays.
    camera: (u32, u32),
    /// Casters outside the camera frustum but inside a shadow map's light frustum — drawn into the
    /// shadow maps so off-screen objects still cast visible shadows: a run of `shadow_*`.
    shadow: (u32, u32),
    /// How many collections in a row gave this batch nothing to draw — see `IDLE_COLLECTIONS`.
    idle: u32,
}

/// Collections a batch may go without an instance before the cache lets it go.
///
/// A batch holds its mesh's buffers and its material's bind group, and its key is the mesh's
/// buffer: a mesh that is rebuilt every frame (a cloth, a vision cone) makes a new batch every
/// frame. The map used to be emptied of instances each frame and never of entries, so each of
/// those batches kept its buffers for the rest of the run — the GPU half of a leak whose CPU half
/// was the asset loader's (`AssetManager::retain_data_meshes`). Not one collection, because a
/// frame can collect several times — a reflection probe's faces, a mirror, split-screen views —
/// and a batch one of them skips is drawn by the next.
impl RenderCache {
    /// What the instance at `at` of the buffer holds; `crowd` is what `Walk::crowd` was given, if it was.
    fn instance(&self, crowd: &[Walked<'_>], at: usize) -> crate::renderer::gpu_types::InstanceRaw {
        let record = &self.records[self.order[at] as usize];
        if record.from & OF_CROWD == 0 {
            return self.made[record.from as usize];
        }
        let &(e, mesh, _, mat, mesh_renderer, ..) = &crowd[(record.from & !OF_CROWD) as usize];
        let mut instance = match self.kinds.get(e) {
            Some(kind) => kind.shape.instance,
            None => kept::Shape::of(mesh, mat, mesh_renderer).instance,
        };
        instance.model = record.model;
        instance.skin = record.skin;
        instance
    }

    /// Its model last frame — the object half of its velocity.
    fn previous(&self, at: usize) -> [[f32; 4]; 4] {
        let record = &self.records[self.order[at] as usize];
        let key = &self.batches[record.slot as usize].key;
        // A blended layer is not drawn into the G-buffer: its velocity is never read.
        match key.is_transparent || key.is_backdrop {
            true => record.model,
            false => record.previous,
        }
    }

    /// The slot this object goes to: the one entity `id` went to last time, if it still holds
    /// `key`; else the map's; else a new batch, which `make` builds from the key, its place among
    /// the opaque world ([`opaque_order`]) and its serial.
    fn slot_for(
        &mut self,
        id: usize,
        key: BatchKey,
        make: impl FnOnce(BatchKey, u128, u64) -> BatchData,
    ) -> u32 {
        let hinted = self.hints.get(id).copied().filter(|&slot| {
            self.batches
                .get(slot as usize)
                .is_some_and(|b| b.key == key)
        });
        if let Some(slot) = hinted {
            return slot;
        }
        let slot = match self.slots.get(&key) {
            Some(&slot) => slot,
            None => {
                let slot = self.batches.len() as u32;
                self.next_serial += 1;
                let order = opaque_order(&key, &mut self.ranks);
                self.batches
                    .push(make(key.clone(), order, self.next_serial));
                self.slots.insert(key, slot);
                slot
            }
        };
        if self.hints.len() <= id {
            self.hints.resize(id + 1, u32::MAX);
        }
        self.hints[id] = slot;
        slot
    }
}

const IDLE_COLLECTIONS: u32 = 8;

/// Fewer of a crowd's meshes than this are walked one by one with the rest ([`Walk::crowd`]).
const A_CROWD: usize = 256;

/// This view's occlusion buffer: every solid [`Occluder`](crate::renderer::components::Occluder)'s
/// box, rasterised. `None` when none draws, which is every scene that never asked for this.
fn build_occlusion(
    world: &World,
    view_proj: &Mat4,
    size: winit::dpi::PhysicalSize<u32>,
    // What is not there to hide anything: not drawn, or drawn with holes.
    unseen: impl Fn(Entity) -> bool,
) -> Option<crate::renderer::occlusion::OcclusionBuffer> {
    let occluders = world.query::<&crate::renderer::components::Occluder>();
    occluders.iter().next()?;
    let renderers = world.query::<&MeshRenderer>();
    let transforms = world.query::<&gizmo_physics_core::components::GlobalTransform>();
    let pooled = world.query::<&gizmo_core::pool::Pooled>();
    let editor_only = world.query::<&crate::core::component::EditorOnly>();
    let meshes = world.query::<&Mesh>();
    let materials = world.query::<&Material>();
    let mesh_handles = world.query::<&gizmo_core::asset::Handle<Mesh>>();
    let material_handles = world.query::<&gizmo_core::asset::Handle<Material>>();
    let mesh_assets = world
        .try_get_resource::<gizmo_core::asset::Assets<Mesh>>()
        .ok();
    let material_assets = world
        .try_get_resource::<gizmo_core::asset::Assets<Material>>()
        .ok();

    let aspect = size.width as f32 / size.height.max(1) as f32;
    let mut buffer = crate::renderer::occlusion::OcclusionBuffer::new(*view_proj, aspect);
    for (e, occluder) in world
        .query::<(Entity, &crate::renderer::components::Occluder)>()
        .iter()
    {
        let Some(shown) = renderers.get(e) else {
            continue;
        };
        if !shown.shadows.visible()
            || unseen(e)
            || pooled.get(e).is_some()
            || editor_only.get(e).is_some()
        {
            continue;
        }
        let Some(trans) = transforms.get(e) else {
            continue;
        };
        let mesh = meshes.get(e).or_else(|| {
            mesh_handles
                .get(e)
                .and_then(|h| mesh_assets.as_ref().and_then(|a| a.get(h)))
        });
        let material = materials.get(e).or_else(|| {
            material_handles
                .get(e)
                .and_then(|h| material_assets.as_ref().and_then(|a| a.get(h)))
        });
        let (Some(mesh), Some(material)) = (mesh, material) else {
            continue;
        };
        // Solid means solid: what shows through or has holes cut in it hides nothing.
        if material.is_transparent || material.albedo.w < 0.99 || material.alpha_cutoff > 0.0 {
            continue;
        }
        let model = trans.matrix * Mat4::from_translation(mesh.center_offset);
        buffer.add_box(&model, occluder.box_for(mesh.bounds));
    }
    (!buffer.is_empty()).then_some(buffer)
}

#[cfg(test)]
/// Collect visible + shadow-casting meshes into instanced draw batches for one frame.
///
/// The caller passes the UNJITTERED view-proj and every shadow map's view-proj — the cascades',
/// then each local light's layer — so culling uses clean (non-TAA-jittered) frusta: camera-visible
/// instances feed the main passes, off-screen casters inside any shadow map's frustum feed the
/// shadow passes only. Until 2026-11-11 only the cascades were passed, so an object just off screen
/// beside a lamp cast no shadow into the frame from it. Returns the draw list and the number of
/// instances that actually reached the GPU buffer (draw ranges clamp to it).
///
/// Takes the renderer mutably to GROW the instance buffer for what the frame needs. It did not
/// until 2026-08-15: `Renderer::ensure_instance_capacity` has existed, and been unit-tested, with
/// `gizmo-studio` as its only caller — so the editor drew a 20 000-instance scene whole while the
/// game silently stopped at 8 192 and the region split below decided which geometry survived.
pub(super) fn collect_draw_items(
    world: &World,
    renderer: &mut Renderer,
    unjittered_view_proj: Mat4,
    shadow_vp: &[Mat4],
    // The first `n` of `shadow_vp` are the sun's cascades, and what an off-screen caster can shadow in the view
    // seen down the sun: such a caster goes into them only if it can shadow something in view. `None` leaves
    // every caster inside a map's frustum in it.
    sun: Option<(usize, &crate::math::frustum::ShadowReach)>,
    cam_pos: Vec3,
    // Whether anything reads the G-buffer's velocity this frame (TAA, motion blur, SSR). Without a
    // reader there is no last-frame model to look up, keep or upload for any instance.
    velocity_read: bool,
) -> (Vec<DrawItem>, u32) {
    let seen = (unjittered_view_proj, cam_pos, (UNSEEN, 0.0));
    collect_draw_items_to(world, renderer, seen, shadow_vp, sun, velocity_read)
}

/// [`collect_draw_items`] for a view whose coarser lists of triangles may be `unseen.0` pixels off, as if nothing
/// were nearer than `unseen.1` metres.
pub(super) fn collect_draw_items_to(
    world: &World,
    renderer: &mut Renderer,
    (unjittered_view_proj, cam_pos, unseen): (Mat4, Vec3, (f32, f32)),
    shadow_vp: &[Mat4],
    sun: Option<(usize, &crate::math::frustum::ShadowReach)>,
    velocity_read: bool,
) -> (Vec<DrawItem>, u32) {
    let renderers = world.query::<&MeshRenderer>();
    // **`IsHidden` is honoured here, not only in `gizmo-studio`** — the same shape as `LodGroup`
    // below. The marker's own doc says "do not display this entity" and the editor's 👁 button and
    // H shortcut are built on it, but the only draw loop that ever asked was studio's own; this
    // pass borrowed `Mesh`, `GlobalTransform` and `Material` and drew a hidden object anyway. So
    // an object hidden in the editor came back in the Game panel and in the exported game, and a
    // game calling `world.add_component(e, IsHidden)` — the single use the doc describes — got
    // nothing. The engine's own frame already reads the marker elsewhere (`systems::streaming`
    // will not stream textures for a hidden object), which is what made the gap invisible.
    //
    // Skipped whole, casting nothing, exactly as studio does it: two answers to "is this drawn"
    // is worse than either. Measured, because the capability list claimed the opposite until
    // 2026-08-24: an `IsHidden` cube gives a frame 0 pixels different from having no cube at all,
    // while `ShadowCasting::Only` leaves its shadow behind.
    //
    // INHERITED since 2026-08-24 — `collect_hidden` walks `Children` down from every marked
    // entity, so hiding a vehicle hides its wheels. Before it, a hidden parent left 1 886 of a
    // pair's 2 946 pixels on screen. The set is built from the same two borrows both paths hold,
    // and it costs nothing on a frame with nothing hidden.
    // Per view: its camera's layers and, where it is not the frame's, its own draw distances. With it,
    // what is in a `DrawDistance`'s crossfade, drawn with its share of the pixels.
    let (hidden, dissolving) = super::hidden::of_view(
        world,
        renderer.view_camera,
        renderer.capture_detail,
        cam_pos,
    );
    // **Editor furniture only in an editor's view** (`Renderer::draws_editor_furniture`, which
    // `draw_camera_into` sets for the editor's Scene panel). A game has none, so for a game this is a
    // no-op. Every other view leaves it out: since 2026-11-01 the studio captures reflection probes
    // through this path (`capture_reflection_probes`), and the grid, light icons and gizmo handles
    // would otherwise be baked into every probe the editor captured.
    let editor_only = world.query::<&crate::core::component::EditorOnly>();

    // What this view's occluders hide. Built before the walk, from this frame's transforms; `None`
    // for a scene with no `Occluder`, which then tests nothing.
    let occlusion = build_occlusion(world, &unjittered_view_proj, renderer.size, |e| {
        hidden.contains(&e) || dissolving.contains_key(&e)
    });
    let occluders = world.query::<&crate::renderer::components::Occluder>();
    // Who has lines. Asked per entity only when some entity or the frame's flag wants them.
    let wire_on = world.query::<&crate::renderer::components::Wireframe>();
    let wire_off = world.query::<&crate::renderer::components::NoWireframe>();
    let wire_colors = world.query::<&crate::renderer::components::WireframeColor>();
    // A view drawn as lines only (`Renderer::wire_only`) has every object's lines.
    let wire_global = renderer.wire_only
        || world
            .get_resource::<super::WireframeConfig>()
            .is_some_and(|c| c.global);
    let wire_any = wire_global || wire_on.iter().next().is_some();
    let reflections = world.query::<&crate::renderer::components::PlanarReflection>();

    let frustum = crate::math::Frustum::from_matrix(&unjittered_view_proj);
    // The projection's vertical scale (its row 1: the view's up axis times it, perspective or
    // orthographic alike), for how tall a skeleton is drawn.
    let vertical_scale = unjittered_view_proj.row(1).truncate().length();
    let cascade_texels = sun.map(|_| {
        let half = renderer.scene.shadow_depth_texture.width() as f32 * 0.5;
        std::array::from_fn(|i| {
            shadow_vp
                .get(i)
                .map_or(f32::MAX, |m| m.row(0).truncate().length() * half)
        })
    });
    // Every shadow map's LIGHT frustum — shadow casters are culled against these, NOT the camera
    // frustum, so objects outside the view that cast shadows INTO it aren't dropped.
    let shadow_frusta: Vec<crate::math::Frustum> = shadow_vp
        .iter()
        .map(crate::math::Frustum::from_matrix)
        .collect();

    RENDER_CACHE.with(|rc| {
        let mut cache = rc.borrow_mut();
        let cache = &mut *cache;
        age_batches(cache);

        let pooled_storage = world.query::<&gizmo_core::pool::Pooled>();
        // What is kept of each object between collections (`kept`). Not on a frame that draws
        // wireframes: an object's line colour is part of its batch's key, and is worked out per object.
        let keeping = cache.kept.begin(world, renderer.shading_mode, !wire_any);
        test_hooks::begin();
        let hidden_any = !hidden.is_empty();

        let mut walk = Walk {
            hidden: &hidden,
            hidden_any,
            crowd_frames: world
                .get_resource::<crate::renderer::crowd::CrowdFrames>()
                .map(|frames| frames.clone()),
            dissolving: &dissolving,
            frustum,
            shadow_frusta: &shadow_frusta,
            sun,
            occlusion: occlusion.as_ref(),
            unjittered_view_proj,
            vertical_scale,
            unseen,
            cascade_texels,
            cam_pos,
            velocity_read,
            skip_mirrors: renderer.skip_mirrors,
            skip_sky: renderer.skip_sky,
            furniture: renderer.draws_editor_furniture,
            hides_grid: renderer.hides_grid,
            wire_any,
            wire_global,
            wire_on: &wire_on,
            wire_off: &wire_off,
            wire_colors: &wire_colors,
            keeping,
            occluded_objects: 0,
            drawn_extent: crate::renderer::SceneExtent::default(),
        };

        let skeletons = world.query::<&crate::renderer::components::Skeleton>();

        // **`LodGroup` is honoured here, not only in `gizmo-studio`.** The components and
        // `LodGroup::select_mesh` have always existed, but the only thing that looked at them was
        // studio's own render pipeline — this pass borrowed `Mesh`, `GlobalTransform` and
        // `Material` and never asked. For anyone using the engine's out-of-the-box pass the
        // feature was therefore inert: a scene carrying three detail levels for a building drew
        // all three of them, at every distance, for ever.
        //
        // Same semantics as studio's, deliberately, because two answers to "which mesh is this
        // entity" is worse than either: a `LodGroup` **overrides** the entity's own `Mesh`, and a
        // distance past the last level means cull rather than draw the coarsest.
        //
        // Distance is to the entity's world translation — the same point studio measures to,
        // reached from a `GlobalTransform` here and from the assembled model matrix there. The
        // three-case answer itself is `LodGroup::pick`, so only that route is ours.
        let lod_groups = world.query::<&crate::renderer::components::LodGroup>();

        // The spatial index, if the scene put one in. Queried once for the union of the camera
        // frustum and the cascades — the same set `classify_visibility_world` decides between
        // below, so the index narrows the walk without deciding anything the walk would not.
        //
        // Empty index → walk everything. An index that is present but empty is far more likely to
        // be one nobody filled than a scene with nothing in it, and drawing nothing is the worse
        // failure. See `visibility_index` for why this is opt-in at all: measured, it wins by
        // three orders of magnitude when the cull rate is high and loses when it is not.
        let index_candidates: Option<Vec<u32>> = {
            let idx = world
                .try_get_resource::<super::visibility_index::VisibilityIndex>()
                .ok();
            idx.filter(|i| !i.is_empty()).map(|i| {
                let mut frusta = Vec::with_capacity(1 + shadow_frusta.len());
                frusta.push(frustum);
                frusta.extend_from_slice(&shadow_frusta);
                let mut out = Vec::new();
                i.tree.query_frusta(&frusta, &mut out);
                out
            })
        };

        // What of them has a skeleton, and a crowd of it, listed (`Walk::crowd`): read again when the instances
        // are laid out.
        let skinned = world.query_filtered::<(
            Entity,
            &Mesh,
            &gizmo_physics_core::components::GlobalTransform,
            &Material,
            &MeshRenderer,
            &crate::renderer::components::Skeleton,
            Option<&crate::renderer::components::LodGroup>,
            Option<&crate::renderer::components::PlanarReflection>,
            Option<&gizmo_core::pool::Pooled>,
            Option<&crate::core::component::EditorOnly>,
            Option<&crate::renderer::components::Occluder>,
        ), gizmo_core::query::Without<crate::renderer::components::MeshInstances>>(
        );
        let mut crowd: Vec<Walked<'_>> = emptied(std::mem::take(&mut cache.crowd));
        {
            // A `MeshInstances` set is walked as one thing, by `Walk::sets` below.
            let q = world.query_filtered::<(
                Entity,
                &Mesh,
                &gizmo_physics_core::components::GlobalTransform,
                &Material,
                &MeshRenderer,
                Option<&crate::renderer::components::Skeleton>,
                Option<&crate::renderer::components::LodGroup>,
                Option<&crate::renderer::components::PlanarReflection>,
                Option<&gizmo_core::pool::Pooled>,
                Option<&crate::core::component::EditorOnly>,
                Option<&crate::renderer::components::Occluder>,
            ), gizmo_core::query::Without<crate::renderer::components::MeshInstances>>(
            );
            if let Some(candidates) = index_candidates.as_ref() {
                for &candidate in candidates {
                    let Some(e) = q.entity(candidate) else {
                        continue;
                    };
                    let Some(walked) = q.get(e) else { continue };
                    walk.component_entity(cache, renderer, walked);
                }
            } else {
                // A crowd's meshes are worked out together, by every core (`Walk::crowd`).
                // (Of what has a skeleton: a city's walls are not gone over for it.)
                use crate::renderer::components::{MeshInstances, Skeleton};
                use gizmo_core::query::Without;
                // What else has a skeleton.
                let mut others: Vec<Walked<'_>> = Vec::new();
                if skinned.entity_count() >= A_CROWD {
                    skinned.par_extend_into(
                        &mut crowd,
                        |(e, mesh, at, mat, shown, skeleton, a, b, c, d, f)| {
                            (e, mesh, at, mat, shown, Some(skeleton), a, b, c, d, f)
                        },
                    );
                    walk.part_strangers(&mut crowd, &mut others);
                }
                if crowd.len() < A_CROWD {
                    crowd.clear();
                }
                let mut found = std::mem::take(&mut cache.found);
                found.clear();
                let find = |walk: &Walk<'_>, found: &mut Vec<Found>, walked: Walked<'_>| {
                    let (e, .., skeleton, group, mirror, pooled, editor_only, occluder) = walked;
                    if pooled.is_some() || (editor_only.is_some() && !walk.furniture) {
                        return;
                    }
                    found.push(Found {
                        e,
                        mirror: mirror.is_some(),
                        group: group.is_some(),
                        is_occluder: occluder.is_some(),
                        keepable: walk.keepable(e, skeleton.is_some()),
                    });
                };
                if crowd.is_empty() {
                    for walked in q.iter() {
                        find(&walk, &mut found, walked);
                    }
                } else {
                    walk.crowd(world, cache, renderer, &crowd);
                    for walked in others {
                        walk.component_entity(cache, renderer, walked);
                    }
                    let unskinned = world.query_filtered::<(
                        Entity,
                        &Mesh,
                        &gizmo_physics_core::components::GlobalTransform,
                        &Material,
                        &MeshRenderer,
                        Option<&Skeleton>,
                        Option<&crate::renderer::components::LodGroup>,
                        Option<&crate::renderer::components::PlanarReflection>,
                        Option<&gizmo_core::pool::Pooled>,
                        Option<&crate::core::component::EditorOnly>,
                        Option<&crate::renderer::components::Occluder>,
                    ), (Without<MeshInstances>, Without<Skeleton>)>(
                    );
                    for walked in unskinned.iter() {
                        find(&walk, &mut found, walked);
                    }
                }
                walk.kept_walk(cache, renderer, &found, |walk, cache, renderer, e| {
                    if let Some(walked) = q.get(e) {
                        walk.component_entity(cache, renderer, walked);
                    }
                });
                cache.found = found;
            }
        }

        let meshes = world
            .try_get_resource::<gizmo_core::asset::Assets<Mesh>>()
            .ok();
        let materials = world
            .try_get_resource::<gizmo_core::asset::Assets<Material>>()
            .ok();

        if let (Some(meshes), Some(materials)) = (meshes, materials) {
            {
                let mut q = world.query::<(
                    Entity,
                    &gizmo_core::asset::Handle<Mesh>,
                    &gizmo_physics_core::components::GlobalTransform,
                    &gizmo_core::asset::Handle<Material>,
                )>();
                for (e, h_mesh, trans, h_mat) in q.iter_mut() {
                    if let (Some(mesh), Some(mat)) = (meshes.get(h_mesh), materials.get(h_mat)) {
                        // Read once: it answers several questions below, and each `get` is a lookup.
                        let Some(mesh_renderer) = renderers.get(e) else {
                            continue;
                        };
                        if pooled_storage.get(e).is_some()
                            || (editor_only.get(e).is_some() && !walk.furniture)
                        {
                            continue;
                        }
                        let picks = walk.picks(e, lod_groups.get(e), mesh, trans, mat);
                        for (mesh, fade) in picks.into_iter().flatten() {
                            let obj = Object {
                                e,
                                mesh,
                                trans,
                                mat,
                                mesh_renderer,
                                reflection: reflections.get(e),
                                is_occluder: occluders.get(e).is_some(),
                                skeleton: skeletons.get(e),
                                fade,
                                span: None,
                            };
                            walk.process_mesh(cache, renderer, obj, false);
                        }
                    }
                }
            }
        }

        cache.sets.begin(world);
        let sets = walk.sets(world, cache, renderer, !shadow_vp.is_empty());
        cache.sets.end();

        renderer.occluded_objects = walk.occluded_objects;

        let shadows = !shadow_vp.is_empty();
        let region_b = lay_out_instances(cache, cam_pos, shadows);
        test_hooks::records(cache, &crowd, velocity_read);
        renderer.scene_extent.absorb(walk.drawn_extent);
        cache.draw_items = build_draw_items(
            cache,
            &crowd,
            region_b,
            cam_pos,
            !shadow_vp.is_empty(),
            sets,
        );
        // Over the textures as they are held now (`Renderer::set_texture_levels`).
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(levels) = renderer.texture_levels() {
            let height = renderer.size.height as f32;
            super::texture_levels::note(world, levels, unjittered_view_proj, cam_pos, height);
            for item in &mut cache.draw_items {
                item.bind_group = levels.current(&item.bind_group);
            }
        }
        let up = upload_instances(renderer, cache, &crowd, velocity_read);
        cache.crowd = emptied(crowd);
        up
    })
}

/// What one collection decides each object with — the view, the shadow maps, what is hidden and
/// who draws lines — and what the walk tallies as it goes. Built once per collection.
struct Walk<'a> {
    hidden: &'a std::collections::HashSet<Entity>,
    hidden_any: bool,
    /// What every crowd model shows this frame.
    crowd_frames: Option<crate::renderer::crowd::CrowdFrames>,
    /// What is in a `DrawDistance`'s crossfade (`hidden::collect_dissolving`).
    dissolving: &'a std::collections::HashMap<Entity, crate::renderer::components::LodFade>,
    frustum: crate::math::Frustum,
    shadow_frusta: &'a [crate::math::Frustum],
    /// `collect_draw_items`'s `sun`.
    sun: Option<(usize, &'a crate::math::frustum::ShadowReach)>,
    occlusion: Option<&'a crate::renderer::occlusion::OcclusionBuffer>,
    unjittered_view_proj: Mat4,
    vertical_scale: f32,
    /// How far off a coarser list of triangles may be in this view, in pixels, and what is the nearest a thing
    /// counts as, in metres.
    unseen: (f32, f32),
    /// How many texels of each of the sun's cascades a metre is, on a frame that draws them.
    cascade_texels: Option<[f32; crate::renderer::csm::CASCADES_DRAWN]>,
    cam_pos: Vec3,
    velocity_read: bool,
    skip_mirrors: bool,
    skip_sky: bool,
    /// `Renderer::draws_editor_furniture`: this view draws `EditorOnly` objects too.
    furniture: bool,
    /// `Renderer::hides_grid`: this view leaves the `Grid` material out.
    hides_grid: bool,
    wire_any: bool,
    wire_global: bool,
    wire_on: &'a gizmo_core::query::Query<'a, &'a crate::renderer::components::Wireframe>,
    wire_off: &'a gizmo_core::query::Query<'a, &'a crate::renderer::components::NoWireframe>,
    wire_colors: &'a gizmo_core::query::Query<'a, &'a crate::renderer::components::WireframeColor>,
    /// Whether what is kept of each object between collections may be used (`kept`).
    keeping: bool,
    /// Objects in view that an occluder hid, for `Renderer::occluded_objects`.
    occluded_objects: u32,
    /// The box around what this walk placed in the world, for the next frame's cascades
    /// (`ShadowSettings::fit_to_scene`).
    drawn_extent: crate::renderer::SceneExtent,
}

/// What a view makes of one object ([`Walk::seen`]).
enum Seen {
    /// Not drawn: outside every frustum it could draw into, or out of view and casting nothing.
    Culled,
    /// Not drawn: in view, hidden by an occluder, and casting into no shadow map. Counted in
    /// `Renderer::occluded_objects`.
    Occluded,
    /// Drawn: into the main passes as well when `camera`, into the shadow maps only when not.
    /// `occluded`: an occluder took it out of the main passes (counted as `Occluded` is).
    Drawn { camera: bool, occluded: bool },
}

/// One (entity, mesh) the walk decides: the entity's components, with the mesh its `LodGroup`
/// picked and that level's crossfade.
struct Object<'o> {
    e: Entity,
    mesh: &'o Mesh,
    trans: &'o gizmo_physics_core::components::GlobalTransform,
    mat: &'o Material,
    mesh_renderer: &'o MeshRenderer,
    reflection: Option<&'o crate::renderer::components::PlanarReflection>,
    is_occluder: bool,
    skeleton: Option<&'o crate::renderer::components::Skeleton>,
    fade: Option<crate::renderer::components::LodFade>,
    /// The distances `mesh` is its `LodGroup`'s pick for.
    span: Option<kept::Span>,
}

impl Object<'_> {
    /// The coarser lists of its triangles it may be drawn by ([`kept::levels`]).
    fn levels(&self) -> &[crate::renderer::components::CoarserLevel] {
        kept::levels(self.mesh, self.mat, self.mesh_renderer).map_or(&[], |levels| levels)
    }
}

/// What the walk fetches of each entity of the component form, in one query.
/// What a draw's batch key is made from ([`Walk::batch_key`]).
struct KeyOf<'o> {
    e: Entity,
    vbuf: &'o std::sync::Arc<wgpu::Buffer>,
    ibuf: Option<&'o std::sync::Arc<wgpu::Buffer>>,
    /// Which part of them it draws.
    range: MeshRange,
    /// Whether that is one of `Mesh::coarser`.
    coarser: bool,
    /// `Mesh::closed`.
    closed: bool,
    mat: &'o Material,
    mesh_renderer: &'o MeshRenderer,
    routing: crate::renderer::routing::Routing,
    skeleton: Option<&'o std::sync::Arc<wgpu::BindGroup>>,
    /// A crossfading detail level: it cuts, so its prepass discards.
    fades: bool,
    mirror: Option<Entity>,
}

impl<'o> KeyOf<'o> {
    /// The draw of `obj`'s own triangles, or of a coarser list of them, as it was `looked` at.
    fn whole(obj: &Object<'o>, looked: &Looked) -> Self {
        Self {
            e: obj.e,
            vbuf: &obj.mesh.vbuf,
            ibuf: obj.mesh.ibuf.as_ref(),
            range: looked.range,
            coarser: looked.coarser.is_some(),
            closed: obj.mesh.closed,
            mat: obj.mat,
            mesh_renderer: obj.mesh_renderer,
            routing: looked.prepared.routing,
            skeleton: obj.skeleton.map(|s| &s.bind_group),
            fades: obj.fade.is_some(),
            mirror: obj.reflection.map(|_| obj.e),
        }
    }
}

/// What one core made of its part of a crowd ([`Walk::crowd`]).
#[derive(Default)]
struct CrowdPart<'o> {
    extent: crate::renderer::SceneExtent,
    occluded: u32,
    /// Each bake's skeleton, and how tall the tallest drawn from it is.
    tallest: Vec<(&'o crate::renderer::components::Skeleton, f32)>,
    /// Who has no batch yet.
    unplaced: Vec<usize>,
    /// And whose kind is not known.
    unsettled: Vec<usize>,
}

impl<'o> CrowdPart<'o> {
    fn drawn(&mut self, skeleton: &'o crate::renderer::components::Skeleton, tall: f32) {
        let same = |s: &&mut (&crate::renderer::components::Skeleton, f32)| {
            std::sync::Arc::ptr_eq(&s.0.bind_group, &skeleton.bind_group)
        };
        match self.tallest.iter_mut().rev().find(same) {
            Some(known) => known.1 = known.1.max(tall),
            None => self.tallest.push((skeleton, tall)),
        }
    }
}

/// What an object is, and what the view makes of it ([`Walk::look`]).
struct Looked {
    prepared: kept::Prepared,
    seen: Seen,
    /// How tall its skeleton is drawn, in pixels.
    tall: f32,
    /// The detail level, and what it draws of the mesh's buffers.
    lod: usize,
    range: MeshRange,
    /// Which of `Mesh::coarser` that is, by its first index, if one.
    coarser: Option<u32>,
}

type Walked<'q> = (
    Entity,
    &'q Mesh,
    &'q gizmo_physics_core::components::GlobalTransform,
    &'q Material,
    &'q MeshRenderer,
    Option<&'q crate::renderer::components::Skeleton>,
    Option<&'q crate::renderer::components::LodGroup>,
    Option<&'q crate::renderer::components::PlanarReflection>,
    Option<&'q gizmo_core::pool::Pooled>,
    Option<&'q crate::core::component::EditorOnly>,
    Option<&'q crate::renderer::components::Occluder>,
);

/// The memory of `list`, for another.
fn emptied<'b>(mut list: Vec<Walked<'_>>) -> Vec<Walked<'b>> {
    list.clear();
    // (Collected in place: no element is there to be made, and none is.)
    list.into_iter().map(|_| unreachable!()).collect()
}

impl Walk<'_> {
    /// Whether `e`, which no pattern can dissolve, is left out: past the middle of its
    /// `DrawDistance`'s crossfade.
    fn switched_off(&self, e: Entity) -> bool {
        self.dissolving.get(&e).is_some_and(|fade| {
            // The pair's far one at the very middle, so that one of them is there.
            fade.share() < 0.5 || (fade.below && fade.share() == 0.5)
        })
    }

    /// The meshes `e` draws and the share of the pixels each does: `LodGroup::pick_faded`, unless it
    /// is in a `DrawDistance`'s crossfade. Its group then switches between its levels: the pattern
    /// is one, and cannot split a share again.
    #[allow(clippy::type_complexity)]
    fn picks<'m>(
        &self,
        e: Entity,
        group: Option<&'m crate::renderer::components::LodGroup>,
        mesh: &'m Mesh,
        trans: &gizmo_physics_core::components::GlobalTransform,
        mat: &Material,
    ) -> [Option<(&'m Mesh, Option<crate::renderer::components::LodFade>)>; 2] {
        use crate::renderer::components::LodGroup;
        let distance = self.cam_pos.distance(trans.matrix.w_axis.truncate());
        let Some(&fade) = self.dissolving.get(&e) else {
            return LodGroup::pick_faded(group, mesh, distance);
        };
        let of = crate::renderer::routing::route(mat.material_type);
        let patterned =
            !(of.is_water || of.is_skybox || of.is_backdrop || of.is_grid || of.custom.is_some());
        if patterned {
            let level = LodGroup::pick(group, mesh, distance);
            return [level.map(|mesh| (mesh, Some(fade))), None];
        }
        if self.switched_off(e) {
            return [None, None];
        }
        LodGroup::pick_faded(group, mesh, distance)
    }

    /// One entity of the component form, with what decides how it is walked fetched in the same
    /// query rather than looked up — the lookups, one per component per object, were a good part
    /// of the walk in a large scene.
    fn component_entity(
        &mut self,
        cache: &mut RenderCache,
        renderer: &mut Renderer,
        walked: Walked<'_>,
    ) {
        let (
            e,
            mesh,
            trans,
            mat,
            mesh_renderer,
            skeleton,
            lod_group,
            reflection,
            pooled,
            editor_only,
            occluder,
        ) = walked;
        // Pooled (havuzda pasif) nesneleri render etme. Editor furniture only in an editor's view.
        if pooled.is_some() || (editor_only.is_some() && !self.furniture) {
            return;
        }
        // Kept only while nothing about it is decided per frame: a skeleton is posed for its
        // drawn size.
        let keepable = self.keepable(e, skeleton.is_some());
        let whose = Found {
            e,
            mirror: reflection.is_some(),
            group: lod_group.is_some(),
            is_occluder: occluder.is_some(),
            keepable,
        };
        if keepable && self.kept_draw(cache, renderer, whose) {
            return;
        }
        let picks = self.picks(e, lod_group, mesh, trans, mat);
        // What a `LodGroup` draws is kept for the distances it draws it at; in a crossfade, not at all.
        let span = lod_group.and_then(|group| {
            let at = trans.matrix.w_axis.truncate();
            let (from, to) = group.steady_span(self.cam_pos.distance(at))?;
            Some(kept::Span { at, from, to })
        });
        let keepable = keepable && span.is_some() == lod_group.is_some();
        for (mesh, fade) in picks.into_iter().flatten() {
            let obj = Object {
                e,
                mesh,
                trans,
                mat,
                mesh_renderer,
                reflection,
                is_occluder: occluder.is_some(),
                skeleton,
                fade,
                span,
            };
            self.process_mesh(cache, renderer, obj, keepable);
        }
    }

    /// Whether an entity is one of a crowd's meshes, with nothing about it that only the walk of one
    /// entity decides: several meshes (`LodGroup`), a crossfade, lines.
    fn of_crowd(&self, walked: &Walked<'_>) -> bool {
        let &(.., skeleton, lod_group, reflection, pooled, editor_only, _) = walked;
        skeleton.is_some_and(|s| s.crowd_frame != [0.0; 4])
            && lod_group.is_none()
            && reflection.is_none()
            && pooled.is_none()
            && editor_only.is_none()
            && self.dissolving.is_empty()
            && !self.wire_any
    }

    /// Takes who is not [`of_crowd`](Self::of_crowd) out of `crowd`, into `others`: asked by every core, each
    /// skeleton a line of memory nobody has read yet.
    fn part_strangers<'o>(&self, crowd: &mut Vec<Walked<'o>>, others: &mut Vec<Walked<'o>>) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            use rayon::prelude::*;
            let asked = crowd.par_iter().with_min_len(1024);
            if asked.all(|walked| self.of_crowd(walked)) {
                return;
            }
        }
        others.extend(crowd.extract_if(.., |walked| !self.of_crowd(walked)));
    }

    /// Every one of a `crowd`'s meshes ([`of_crowd`](Self::of_crowd)), as
    /// [`component_entity`](Self::component_entity) would do them one by one: what each is, what the view
    /// makes of it and its record are worked out by all the cores, each record where it stays. Ten
    /// thousand fish of five pieces each were 14 ms of one core. Called with no record made yet.
    fn crowd<'o>(
        &mut self,
        world: &World,
        cache: &mut RenderCache,
        renderer: &mut Renderer,
        crowd: &[Walked<'o>],
    ) {
        fn object<'w>(walked: &Walked<'w>) -> Object<'w> {
            let &(e, mesh, trans, mat, mesh_renderer, skeleton, .., occluder) = walked;
            Object {
                e,
                mesh,
                trans,
                mat,
                mesh_renderer,
                reflection: None,
                is_occluder: occluder.is_some(),
                skeleton,
                fade: None,
                span: None,
            }
        }
        debug_assert!(cache.records.is_empty());
        let (height, shading_mode) = (renderer.size.height as f32, renderer.shading_mode);
        cache.kinds.begin(world, shading_mode);
        // (Whoever has a batch has a hint, so its id is less than there are of them.)
        let history = (renderer.motion_history).shared(if self.velocity_read {
            cache.hints.len()
        } else {
            0
        });
        let (walk, hints, batches, kinds) = (&*self, &cache.hints, &cache.batches, &cache.kinds);
        // Its record, and what is told of it to its part of the crowd. In no slot, if it is not drawn or has no
        // batch yet.
        let record_of = |i: usize, part: &mut CrowdPart<'o>| -> Record {
            let obj = object(&crowd[i]);
            // Known, and standing the way its mesh is wound: nothing more is read of its components.
            let skeleton = obj
                .skeleton
                .map(|s| std::sync::Arc::as_ptr(&s.bind_group) as usize);
            let known = (kinds.get(obj.e))
                .filter(|kind| kind.key.skeleton_id == skeleton)
                .map(|kind| (kind, kind.shape.at(obj.trans, walk.cam_pos)))
                .filter(|(_, prepared)| !prepared.mirrored);
            let (kind, looked) = match known {
                Some((kind, prepared)) => {
                    let looked = walk.look_at(&obj, prepared, &kind.levels, height);
                    (Some(kind), looked)
                }
                None => (None, walk.look(&obj, height)),
            };
            let Some(looked) = looked else {
                return Record::nothing(MISSING);
            };
            if kind.is_none() {
                part.unsettled.push(i);
            }
            // (the scene's box takes in what this view does not see)
            let bounds = looked.prepared.aabb;
            let include = crate::renderer::SceneExtent::takes(looked.prepared.material_type);
            let (camera, occluded) = match looked.seen {
                Seen::Drawn { camera, occluded } => (camera, occluded),
                unseen => {
                    part.occluded += u32::from(matches!(unseen, Seen::Occluded));
                    if include {
                        part.extent.include(bounds);
                    }
                    return Record::nothing(CULLED);
                }
            };
            // The batch it went to last time, if it goes there again: nearly every one does.
            let plain = looked.lod == 0 && !looked.prepared.mirrored && !occluded;
            let slot = match kind {
                Some(kind) => (kind.slot(looked.coarser, batches)).filter(|_| plain),
                None => hints.get(obj.e.id() as usize).copied().filter(|&slot| {
                    let batch = batches.get(slot as usize).filter(|_| plain);
                    batch.is_some_and(|batch| {
                        batch.key == Self::key_of(shading_mode, &KeyOf::whole(&obj, &looked), None)
                    })
                }),
            };
            let Some(slot) = slot else {
                part.unplaced.push(i);
                return Record::nothing(UNPLACED);
            };
            if include {
                part.extent.include(bounds);
            }
            if let Some(skeleton) = obj.skeleton {
                part.drawn(skeleton, looked.tall);
            }
            let model = looked.prepared.instance.model;
            let previous = match walk.velocity_read {
                // SAFETY: the crowd is a query's rows, so no entity is in it twice.
                true => unsafe { history.previous(obj.e.id(), obj.e.generation(), model) },
                false => [[0.0; 4]; 4],
            };
            Record {
                slot,
                camera,
                model,
                skin: (obj.skeleton).map_or([0.0; 4], |s| s.crowd_lane(walk.crowd_frames.as_ref())),
                previous,
                from: OF_CROWD | i as u32,
                bounds,
                range: looked.range,
                casts: 0,
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        let parts: Vec<CrowdPart<'o>> = {
            use rayon::prelude::*;
            const SOME: usize = 1024;
            cache.records.reserve(crowd.len());
            let room = &mut cache.records.spare_capacity_mut()[..crowd.len()];
            let parts = (room.par_chunks_mut(SOME).enumerate()).map(|(n, room)| {
                let mut part = CrowdPart::default();
                for (i, record) in room.iter_mut().enumerate() {
                    record.write(record_of(n * SOME + i, &mut part));
                }
                part
            });
            let parts = parts.collect();
            // SAFETY: there was none, and the loop above wrote as many as there are in the crowd.
            unsafe { cache.records.set_len(crowd.len()) };
            parts
        };
        #[cfg(target_arch = "wasm32")]
        let parts = {
            let mut part = CrowdPart::default();
            for i in 0..crowd.len() {
                cache.records.push(record_of(i, &mut part));
            }
            vec![part]
        };
        let mut tallest = CrowdPart::default();
        for part in parts {
            self.drawn_extent.absorb(part.extent);
            self.occluded_objects += part.occluded;
            for (skeleton, tall) in part.tallest {
                tallest.drawn(skeleton, tall);
            }
            for i in part.unplaced {
                let obj = object(&crowd[i]);
                if let Some(looked) = self.look(&obj, height) {
                    let (e, level) = (obj.e, looked.coarser);
                    let plain = looked.lod == 0 && !looked.prepared.mirrored;
                    self.place(cache, renderer, obj, looked, false);
                    if let Some(record) = cache.records.last().filter(|r| plain && r.placed()) {
                        let serial = cache.batches[record.slot as usize].serial;
                        cache.kinds.note_slot(e, level, record.slot, serial);
                    }
                }
            }
            for i in part.unsettled {
                let obj = object(&crowd[i]);
                let kind = || {
                    let shape = kept::Shape::of(obj.mesh, obj.mat, obj.mesh_renderer);
                    let of = KeyOf {
                        e: obj.e,
                        vbuf: &obj.mesh.vbuf,
                        ibuf: obj.mesh.ibuf.as_ref(),
                        range: shape.ranges[0],
                        coarser: false,
                        closed: obj.mesh.closed,
                        mat: obj.mat,
                        mesh_renderer: obj.mesh_renderer,
                        routing: shape.routing,
                        skeleton: obj.skeleton.map(|s| &s.bind_group),
                        fades: false,
                        mirror: None,
                    };
                    let levels = kept::levels(obj.mesh, obj.mat, obj.mesh_renderer);
                    let key = Self::key_of(shading_mode, &of, None);
                    super::kinds::Kind::new(key, shape, levels.cloned().unwrap_or_default())
                };
                cache.kinds.settle(obj.e, kind);
            }
        }
        for (skeleton, tall) in tallest.tallest {
            renderer.skeletons_seen.record(skeleton, tall);
        }
    }

    /// The coarser list of its mesh's triangles (`levels`: `Mesh::coarser`) that `prepared` is drawn by in
    /// this view, `height` pixels tall, for looking the same: by its nearest point, and none where the
    /// camera is among it. `MeshRenderer::lod_bias` says how much nearer it counts as.
    fn coarser_of(
        &self,
        prepared: &kept::Prepared,
        levels: &[crate::renderer::components::CoarserLevel],
        height: f32,
    ) -> Option<crate::renderer::components::CoarserLevel> {
        if levels.is_empty() {
            return None;
        }
        // (`|w|`: a shadow caster behind the camera is as far as one before it. An orthographic view's `w`
        // is 1 wherever a thing is.)
        let depth = self.unjittered_view_proj.row(3);
        let from = match depth.truncate() == Vec3::ZERO {
            true => 1.0,
            false => {
                (depth.dot(prepared.centre.extend(1.0)).abs() - prepared.radius).max(self.unseen.1)
            }
        };
        let from = crate::renderer::components::effective_lod_distance(from, prepared.lod_bias);
        let pixels = prepared.radius * self.vertical_scale * height * 0.5 / from;
        (from > 0.0)
            .then(|| coarsest_unseen(levels, pixels, self.unseen.0))
            .flatten()
    }

    /// What the cascades draw `prepared` by, put in `into`: of its mesh's `levels`, for each the coarsest
    /// that is not off by more than [`UNSEEN_IN_SHADOW`] of its texels, and no finer than the view's own,
    /// `level` by its first index. Answers as [`Record::casts`]; 0 where no cascade's is another.
    fn casts_of(
        &self,
        into: &mut Vec<CascadeRanges>,
        prepared: &kept::Prepared,
        levels: &[crate::renderer::components::CoarserLevel],
        level: Option<u32>,
    ) -> u32 {
        if levels.is_empty() || !prepared.casts {
            return 0;
        }
        let Some(per_metre) = self.cascade_texels else {
            return 0;
        };
        let view = level.and_then(|first| levels.iter().find(|l| l.first_index == first));
        let own = match view {
            Some(level) => prepared.range_of(level),
            None => prepared.ranges[0],
        };
        let mut other = false;
        let ranges = per_metre.map(|texels| {
            let coarse = coarsest_unseen(levels, prepared.radius * texels, UNSEEN_IN_SHADOW);
            match coarse.filter(|c| c.index_count < own.count) {
                Some(level) => {
                    other = true;
                    let range = prepared.range_of(&level);
                    (range.shadow_first, range.count)
                }
                None => (own.shadow_first, own.count),
            }
        });
        if !other {
            return 0;
        }
        // (A mesh's instances, one after another, are often drawn alike.)
        if into.last() != Some(&ranges) {
            into.push(ranges);
        }
        into.len() as u32
    }

    fn keepable(&self, e: Entity, decided_per_frame: bool) -> bool {
        self.keeping
            && !decided_per_frame
            && (self.dissolving.is_empty() || !self.dissolving.contains_key(&e))
    }

    /// The kept way for one entity ([`kept_one`](Self::kept_one)), its record written. Returns whether the
    /// entity is done with; `false` leaves it to the whole way.
    fn kept_draw(
        &mut self,
        cache: &mut RenderCache,
        renderer: &mut Renderer,
        whose: Found,
    ) -> bool {
        let mut tally = Tally::default();
        let drawn = self.kept_one(
            &cache.kept,
            &cache.batches,
            &renderer.motion_history,
            renderer.size.height as f32,
            whose,
            &mut cache.casts,
            &mut tally,
        );
        self.take(tally);
        match drawn {
            KeptDraw::Whole => return false,
            KeptDraw::Done => {}
            KeptDraw::Drawn {
                mut record,
                instance,
                moved,
            } => {
                record.from = cache.made.len() as u32;
                cache.made.push(instance);
                cache.records.push(record);
                if let Some((id, generation)) = moved {
                    last_moved(cache, renderer, id, generation);
                }
                test_hooks::kept_draws(1);
            }
        }
        true
    }

    fn take(&mut self, tally: Tally) {
        self.occluded_objects += tally.occluded;
        self.drawn_extent.absorb(tally.extent);
    }

    /// Every entity of `found`, in its order: the kept ones decided on as many threads as there are,
    /// and `whole` asked, in its turn, to take each of the others the whole way. Leaves the records the
    /// walk one entity at a time leaves, in the same order.
    fn kept_walk(
        &mut self,
        cache: &mut RenderCache,
        renderer: &mut Renderer,
        found: &[Found],
        mut whole: impl FnMut(&mut Self, &mut RenderCache, &mut Renderer, Entity),
    ) {
        let mut parts = std::mem::take(&mut cache.parts);
        let wanted = found.len().div_ceil(KEPT_PART);
        if parts.len() < wanted {
            parts.resize_with(wanted, Part::default);
        }
        {
            let walk = &*self;
            let (kept, batches) = (&cache.kept, &cache.batches[..]);
            let motion = &renderer.motion_history;
            let height = renderer.size.height as f32;
            let decide = |(part, found): (&mut Part, &[Found])| {
                part.records.clear();
                part.made.clear();
                part.casts.clear();
                part.stops.clear();
                part.tally = Tally::default();
                for &whose in found {
                    let drawn = match whose.keepable {
                        true => walk.kept_one(
                            kept,
                            batches,
                            motion,
                            height,
                            whose,
                            &mut part.casts,
                            &mut part.tally,
                        ),
                        false => KeptDraw::Whole,
                    };
                    match drawn {
                        KeptDraw::Done => {}
                        KeptDraw::Whole => {
                            part.stops.push((part.records.len(), Stop::Whole(whose.e)))
                        }
                        KeptDraw::Drawn {
                            record,
                            instance,
                            moved,
                        } => {
                            part.records.push(record);
                            part.made.push(instance);
                            if let Some((id, generation)) = moved {
                                let stop = Stop::Moved(id, generation);
                                part.stops.push((part.records.len(), stop));
                            }
                        }
                    }
                }
            };
            #[cfg(not(target_arch = "wasm32"))]
            {
                use rayon::prelude::*;
                parts
                    .par_iter_mut()
                    .zip(found.par_chunks(KEPT_PART))
                    .for_each(decide);
            }
            #[cfg(target_arch = "wasm32")]
            parts
                .iter_mut()
                .zip(found.chunks(KEPT_PART))
                .for_each(decide);
        }
        let drawn = parts[..wanted].iter().map(|p| p.records.len()).sum();
        cache.records.reserve(drawn);
        for part in &mut parts[..wanted] {
            self.take(std::mem::take(&mut part.tally));
            test_hooks::kept_draws(part.records.len());
            let mut from = 0;
            let mut stops = std::mem::take(&mut part.stops);
            for (to, stop) in stops.drain(..) {
                take_records(cache, part, from..to);
                from = to;
                match stop {
                    Stop::Moved(id, generation) => last_moved(cache, renderer, id, generation),
                    Stop::Whole(e) => whole(self, cache, renderer, e),
                }
            }
            part.stops = stops;
            take_records(cache, part, from..part.records.len());
        }
        cache.parts = parts;
    }

    /// The kept way for one entity: its entry (`kept`), decided for this view, with nothing read
    /// from its components. `height`: of the view, in pixels. What the cascades draw it by goes into
    /// `casts` ([`casts_of`](Self::casts_of)).
    #[allow(clippy::too_many_arguments)] // (each a part of what is shared, lent apart)
    fn kept_one(
        &self,
        kept: &kept::KeptScene,
        batches: &[BatchData],
        motion: &crate::renderer::motion::MotionHistory,
        height: f32,
        whose: Found,
        casts: &mut Vec<CascadeRanges>,
        tally: &mut Tally,
    ) -> KeptDraw {
        let Found {
            e,
            mirror,
            group,
            is_occluder,
            ..
        } = whose;
        let Some(kept) = kept.get(e, mirror, group, self.cam_pos) else {
            return KeptDraw::Whole;
        };
        let p = &kept.prepared;
        if (mirror && self.skip_mirrors)
            || (self.skip_sky && (p.routing.is_skybox || p.routing.is_backdrop))
            || (self.hides_grid && p.routing.is_grid)
            || (self.hidden_any && self.hidden.contains(&e))
        {
            return KeptDraw::Done;
        }
        // In the scene's box whether or not this view sees it: the next frame's view may.
        if crate::renderer::SceneExtent::takes(p.material_type) {
            tally.extent.include(p.aabb);
        }
        let (camera, occluded) = match self.seen(p, is_occluder) {
            Seen::Culled => return KeptDraw::Done,
            Seen::Occluded => {
                tally.occluded += 1;
                return KeptDraw::Done;
            }
            Seen::Drawn { camera, occluded } => (camera, occluded),
        };
        let level = self.coarser_of(p, &kept.coarser, height);
        let lod = match level {
            Some(_) => 0,
            None => p.lod_for(self.cam_pos),
        };
        let range = level.map_or(p.ranges[lod], |level| p.range_of(&level));
        // (each of its mesh's coarser lists is a batch of its own)
        let same = lod != 0 || kept.level == level.map(|level| level.first_index);
        let live = kept.slots[lod].filter(|&(slot, serial)| {
            same && batches
                .get(slot as usize)
                .is_some_and(|b| b.serial == serial)
        });
        // Drawn from here on, so into a batch: the whole way finds it one if none is live. Counted
        // as occluded only then, since the whole way counts it otherwise.
        let Some((slot, _)) = live else {
            return KeptDraw::Whole;
        };
        let level = level.map(|level| level.first_index);
        let casts = self.casts_of(casts, p, &kept.coarser, level);
        tally.occluded += u32::from(occluded);
        let still = match self.velocity_read {
            true => motion.still(e.id(), e.generation(), &p.instance.model),
            false => Some([[0.0; 4]; 4]),
        };
        KeptDraw::Drawn {
            record: Record {
                slot,
                camera,
                model: p.instance.model,
                skin: p.instance.skin,
                // (`take_records` says)
                from: 0,
                previous: still.unwrap_or([[0.0; 4]; 4]),
                bounds: p.aabb,
                range,
                casts,
            },
            instance: p.instance,
            moved: still.is_none().then(|| (e.id(), e.generation())),
        }
    }

    /// The whole way for one (entity, mesh): what its components say, worked out from them, then
    /// decided for this view. `keep`: whether the part that does not depend on the view may be
    /// kept for the next collections (`kept`).
    fn process_mesh(
        &mut self,
        cache: &mut RenderCache,
        renderer: &mut Renderer,
        obj: Object<'_>,
        keep: bool,
    ) {
        if let Some(looked) = self.look(&obj, renderer.size.height as f32) {
            self.place(cache, renderer, obj, looked, keep);
        }
    }

    /// The half of [`process_mesh`](Self::process_mesh) that writes nothing, and so runs for many
    /// objects at once ([`Walk::crowd`]): what `obj` is and what this view, `height` pixels tall, makes
    /// of it. `None` for what this view leaves out whatever it is.
    fn look(&self, obj: &Object<'_>, height: f32) -> Option<Looked> {
        // Gizlenmiş nesneleri render etme — editörün 👁 düğmesi ve H kısayolu bu.
        if self.hidden_any && self.hidden.contains(&obj.e) {
            return None;
        }
        // A mirror is not in a capture, its own or another's.
        if obj.reflection.is_some() && self.skip_mirrors {
            return None;
        }
        let prepared = kept::prepare(
            obj.mesh,
            obj.trans,
            obj.mat,
            obj.mesh_renderer,
            obj.reflection,
            self.cam_pos,
        );
        self.look_at(obj, prepared, obj.levels(), height)
    }

    /// [`look`](Self::look), from what `obj` was worked out to be and its [`levels`](Object::levels).
    #[inline]
    fn look_at(
        &self,
        obj: &Object<'_>,
        prepared: kept::Prepared,
        levels: &[crate::renderer::components::CoarserLevel],
        height: f32,
    ) -> Option<Looked> {
        if self.hidden_any && self.hidden.contains(&obj.e) {
            return None;
        }
        let routing = prepared.routing;
        // An irradiance volume's capture is the light bounced off the scene, not the sky's.
        if self.skip_sky && (routing.is_skybox || routing.is_backdrop) {
            return None;
        }
        // An editor whose grid preference is off (`Renderer::hides_grid`).
        if self.hides_grid && routing.is_grid {
            return None;
        }
        let seen = self.seen(&prepared, obj.is_occluder);

        // How tall a skeleton was drawn, for how often it is posed (`gizmo_renderer::animation_lod`):
        // its box's radius over the clip-space `w` (the depth, or 1 for an orthographic view)
        // times the projection's vertical scale and the view's height in pixels. `|w|`: a
        // shadow caster behind the camera has a negative one, and is as far as it is.
        let (mut tall, mut coarser) = (0.0, None);
        if matches!(seen, Seen::Drawn { .. }) {
            coarser = self.coarser_of(&prepared, levels, height);
        }
        if obj.skeleton.is_some() && matches!(seen, Seen::Drawn { .. }) {
            let radius = prepared.radius;
            let w = (self.unjittered_view_proj * prepared.centre.extend(1.0))
                .w
                .abs();
            tall = radius * self.vertical_scale * height / w.max(1.0e-3);
        }
        // Auto-LOD (Level of Detail) Seçimi. The per-object bias means the same thing
        // here as in the editor even though the mechanism differs (flattened `lod_vbufs`
        // rather than a `LodGroup`) — that is what the shared helper is for.
        let lod = match coarser {
            Some(_) => 0,
            None => prepared.lod_for(self.cam_pos),
        };
        let range = match coarser {
            Some(level) => prepared.range_of(&level),
            None => prepared.ranges[lod],
        };
        Some(Looked {
            prepared,
            seen,
            tall,
            lod,
            range,
            coarser: coarser.map(|level| level.first_index),
        })
    }

    /// The other half: writes down what was [looked](Self::look) at — what is kept of it, and its record
    /// in its batch.
    fn place(
        &mut self,
        cache: &mut RenderCache,
        renderer: &mut Renderer,
        obj: Object<'_>,
        looked: Looked,
        keep: bool,
    ) {
        let velocity_read = self.velocity_read;
        let mesh_renderer: &MeshRenderer = obj.mesh_renderer;
        let mirror = obj.reflection.map(|_| obj.e);
        let Looked {
            mut prepared,
            seen,
            tall,
            lod,
            range,
            coarser,
        } = looked;
        let routing = prepared.routing;
        // Kept unless part of it follows the camera or the frame: a backdrop's box and model,
        // a crossfading level's fade.
        let keep = keep && obj.fade.is_none() && !routing.is_backdrop;
        if keep {
            let levels = kept::levels(obj.mesh, obj.mat, obj.mesh_renderer);
            let levels = levels.cloned().unwrap_or_default();
            cache
                .kept
                .store(obj.e, mirror.is_some(), obj.span, &prepared, levels);
        }
        self.include(&prepared);
        let camera_visible = match seen {
            Seen::Culled => return,
            Seen::Occluded => {
                self.occluded_objects += 1;
                return;
            }
            Seen::Drawn { camera, occluded } => {
                if occluded {
                    self.occluded_objects += 1;
                }
                camera
            }
        };
        // A crossfading level's share of the pixels, in the cut-out's slot (never kept).
        prepared.instance = prepared.instance.with_lod_fade(obj.fade);
        // A crowd model's mesh: which of its model's baked poses it shows (`gizmo_renderer::crowd`).
        // Skinned objects are never kept, so this is this frame's.
        if let Some(skeleton) = obj.skeleton {
            prepared.instance.skin = skeleton.crowd_lane(self.crowd_frames.as_ref());
            renderer.skeletons_seen.record(skeleton, tall);
        }
        let drawn_world_aabb = prepared.aabb;
        // Where this entity was drawn last frame — the object half of its velocity.
        let previous_model = if velocity_read {
            renderer.motion_history.previous(
                obj.e.id(),
                obj.e.generation(),
                prepared.instance.model,
            )
        } else {
            [[0.0; 4]; 4]
        };
        let use_lod1 = lod == 1;

        // Borrowed, not cloned: an `Arc` clone is an atomic increment and decrement per
        // drawn object, and only a NEW batch needs its own handle (`or_insert_with` below).
        let active_vbuf = if use_lod1 {
            &obj.mesh.lod_vbufs[0]
        } else {
            &obj.mesh.vbuf
        };
        // LOD tamponları DÜZLEŞTİRİLMİŞ (`Mesh::new` meshopt çıktısını geri açıyor),
        // yani mesh'in indeksleri tam çözünürlüklü vertex dizisine göre ve LOD1
        // aktifken GEÇERSİZ. Onları burada düşürmek, karışık bir mesh'i indeksli
        // sanıp yanlış üçgenler çizmenin tek engeli.
        let (active_ibuf, active_index_format) = if use_lod1 {
            (None, wgpu::IndexFormat::Uint32)
        } else {
            (obj.mesh.ibuf.as_ref(), obj.mesh.index_format)
        };
        // A level without indices that the transform mirrors is drawn through the arena's reversed
        // ones (`Prepared::mirrored`): another index buffer, so a batch of its own.
        let reversed = prepared.reversed(renderer, lod, active_ibuf.is_some());
        let (active_ibuf, active_index_format) = match &reversed {
            Some(reversed) => (Some(reversed), wgpu::IndexFormat::Uint32),
            None => (active_ibuf, active_index_format),
        };

        let skel_bg = obj
            .skeleton
            .map(|s: &crate::renderer::components::Skeleton| &s.bind_group);

        let (key, wire) = self.batch_key(
            renderer,
            KeyOf {
                e: obj.e,
                vbuf: active_vbuf,
                ibuf: active_ibuf,
                range,
                coarser: coarser.is_some(),
                closed: obj.mesh.closed,
                mat: obj.mat,
                mesh_renderer,
                routing,
                skeleton: skel_bg,
                fades: obj.fade.is_some(),
                mirror,
            },
        );

        let slot = cache.slot_for(obj.e.id() as usize, key, |key, order, serial| BatchData {
            vbuf: active_vbuf.clone(),
            compact: obj.mesh.compact,
            ibuf: active_ibuf.cloned(),
            index_format: active_index_format,
            bind_group: obj.mat.bind_group.clone(),
            skeleton_bind_group: skel_bg.cloned(),
            wire,
            order,
            key,
            serial,
            camera: (0, 0),
            shadow: (0, 0),
            idle: 0,
        });
        if keep {
            let serial = cache.batches[slot as usize].serial;
            cache.kept.note_slot(obj.e, lod, coarser, slot, serial);
        }
        // (Skinned, a crowd: one by one what it is together, by its own level.)
        let casts = match obj.skeleton {
            Some(_) => 0,
            None => self.casts_of(&mut cache.casts, &prepared, obj.levels(), coarser),
        };
        cache.made.push(prepared.instance);
        cache.records.push(Record {
            slot,
            camera: camera_visible,
            model: prepared.instance.model,
            skin: prepared.instance.skin,
            previous: previous_model,
            from: cache.made.len() as u32 - 1,
            bounds: drawn_world_aabb,
            range,
            casts,
        });
    }

    /// The batch a draw goes to: what its buffers, its material, its `MeshRenderer` and this
    /// collection's wireframes make of it — and the lines' colour group, when it draws lines. An
    /// object's, and a `MeshInstances` set's ([`instance_sets`]), are made
    /// here, so the two cannot be routed two ways.
    fn batch_key(
        &self,
        renderer: &mut Renderer,
        of: KeyOf<'_>,
    ) -> (BatchKey, Option<std::sync::Arc<wgpu::BindGroup>>) {
        let Walk {
            wire_any,
            wire_global,
            wire_on,
            wire_off,
            wire_colors,
            ..
        } = *self;
        let wire = (wire_any
            && crate::renderer::components::draws_wireframe(
                wire_global,
                wire_on.get(of.e).is_some(),
                wire_off.get(of.e).is_some(),
            ))
        .then(|| {
            let color = wire_colors.get(of.e).map(|c| c.0);
            renderer.scene.wire_color_group(&renderer.device, color)
        });

        let id = wire.as_ref().map(|w| std::sync::Arc::as_ptr(w) as usize);
        (Self::key_of(renderer.shading_mode, &of, id), wire)
    }

    /// [`batch_key`](Self::batch_key), its wireframe's colour group (`wire`, by address) decided: nothing
    /// but what it is handed.
    fn key_of(shading_mode: u32, of: &KeyOf<'_>, wire: Option<usize>) -> BatchKey {
        // Compute the pass-routing flags up front so they can be part of the
        // batch key (see BatchKey docs) — not just read from the first material.
        //
        // What each material type *means* is decided once, in `gizmo-renderer::routing`,
        // because this loop and `gizmo-studio`'s each used to decide it with a wildcard
        // match and the wildcards disagreed: `BakedLit` was routed here and defaulted
        // there, `Grid` the other way round. `MaterialType` is `#[non_exhaustive]`, so a
        // wildcard is obligatory *here* and a tenth variant could never be a compile error
        // in this file — which is why the decision moved to the crate that defines it.
        let is_skybox = of.routing.is_skybox;
        let baked_lit = of.routing.baked_lit;
        let is_backdrop = of.routing.is_backdrop;
        // "Not in the deferred path", which baked-lit also is not. The two part company in
        // the shadow pass, where baked-lit casts and unlit does not. A backdrop rides the
        // same flag, and that is what keeps it out of the z-prepass, the G-buffer and both
        // shadow passes without any further edit to them.
        let unlit = of.routing.skips_deferred;
        // Which forward pipeline, once `unlit` has said "not the deferred one".
        let is_water = of.routing.is_water;
        let is_grid = of.routing.is_grid;
        // Over everything (`Material::on_top`): an unlit draw's, and blended whatever its alpha says.
        let on_top = of.mat.on_top && of.routing.unlit_material && of.routing.custom.is_none();
        let is_transparent =
            draws_blended(of.mat.is_transparent, of.mat.albedo.w, of.mat.alpha_cutoff) || on_top;
        // Only a blended draw blends; an opaque one's mode is moot and must not split it
        // from its opaque neighbours.
        let is_transmissive = of.mat.is_transmissive();
        let blend_mode = if is_transparent && !is_transmissive {
            of.mat.blend_mode
        } else {
            Default::default()
        };
        // Honoured by this path since 2026-08-15. `Material::with_double_sided` has been
        // public all along and only the editor acted on it, so a cloth or a leaf authored
        // double-sided showed both faces in the viewport and lost its back faces in the
        // game.
        // A clipped object (`MeshRenderer::clip_above`) shows the inside of its walls through the cut.
        let clipped = of.mesh_renderer.clip_above.is_some();
        let is_double_sided = of.mat.is_double_sided || clipped;
        let lobes = cfg!(gizmo_forward_only)
            && (of.mat.anisotropy > 0.0 || of.mat.clear_coat > 0.0 || of.mat.subsurface > 0.0);
        // Honoured by BOTH paths from the start, unlike `is_double_sided` above — a flag
        // the editor obeys and the game ignores makes the viewport lie about the build.
        let shadows = of.mesh_renderer.shadows;
        let casts_shadows = shadows.casts();
        let visible_in_camera = shadows.visible();

        let discards = of.mat.alpha_cutoff > 0.0 || of.fades || clipped;
        let details = cfg!(gizmo_forward_only)
            && crate::renderer::routing::needs_details(
                of.mat.alpha_cutoff,
                of.fades,
                of.mat.reflectance,
                of.mat.specular_tint.to_array(),
                shading_mode,
            );

        // The nearest layer alone (`Material::single_layer`): a lit draw's that blends by alpha. Not one
        // that discards, whose depth would be drawn over its own holes.
        let single_layer = of.mat.single_layer
            && is_transparent
            && !is_transmissive
            && blend_mode == crate::renderer::components::BlendMode::Alpha
            && !of.routing.skips_deferred
            && of.routing.surface.is_none()
            && of.mirror.is_none()
            && !discards;
        // Drawn once (`Material::drawn_once`): a lit draw's into the G-buffer. A baked-lit one is already.
        let drawn_once =
            of.mat.drawn_once && !is_transparent && !unlit && !baked_lit && of.mirror.is_none();

        BatchKey {
            vbuf_id: std::sync::Arc::as_ptr(of.vbuf) as usize,
            ibuf_id: of.ibuf.map(|b| std::sync::Arc::as_ptr(b) as usize),
            piece: (is_transparent || is_backdrop || of.coarser)
                .then_some((of.range.first, of.range.base_vertex)),
            mat_id: std::sync::Arc::as_ptr(&of.mat.bind_group) as usize,
            skeleton_id: of.skeleton.map(|bg| std::sync::Arc::as_ptr(bg) as usize),
            is_transparent,
            is_transmissive,
            wire,
            discards,
            blend_mode,
            on_top,
            single_layer,
            drawn_once,
            render_order: if is_transparent {
                of.mesh_renderer.render_order
            } else {
                0
            },
            fog_of_war: of.mesh_renderer.fog_of_war,
            unlit,
            baked_lit,
            is_skybox,
            is_backdrop,
            is_double_sided,
            lobes,
            details,
            casts_shadows,
            visible_in_camera,
            custom: of.routing.custom,
            surface: of.routing.surface,
            closed: of.closed,
            is_water,
            mirror: of.mirror,
            is_grid,
        }
    }

    /// Takes an object into the scene's box, whether or not this view sees it: the next frame's view may.
    fn include(&mut self, p: &kept::Prepared) {
        if crate::renderer::SceneExtent::takes(p.material_type) {
            self.drawn_extent.include(p.aabb);
        }
    }

    /// What this view makes of an object, from what is worked out of it apart from the view
    /// ([`kept::Prepared`]). Both ways an object is walked, the kept one and the whole one, decide
    /// here; they were two copies of it until 2026-11-22.
    ///
    /// Camera-visible → main passes; an off-screen shadow caster inside a cascade's light frustum
    /// → shadow maps only (main passes use `camera_count`, shadow passes the full range); otherwise
    /// skip. Shared with the studio path (`classify_visibility_world`) so the cull test + caster
    /// predicate can't drift — now the tighter AABB test (was a bounding sphere here).
    fn seen(&self, p: &kept::Prepared, is_occluder: bool) -> Seen {
        let camera = match crate::renderer::classify_visibility_world(
            &self.frustum,
            self.shadow_frusta,
            p.aabb,
            p.material_type,
            p.material_transparent,
            p.alpha,
        ) {
            crate::renderer::Visibility::Culled => return Seen::Culled,
            crate::renderer::Visibility::Camera => true,
            crate::renderer::Visibility::ShadowOnly => false,
        };
        // Unseen and casting nothing: this object has no use for this frame. It used to go on
        // to the shadow-only list anyway, because `classify_visibility_world` asks the
        // material whether it can cast and only this entity knows it does not — an instance
        // built and uploaded for a shadow pass that skips it. Measured with 19 882 such cubes
        // and the camera turned away: all of them still uploaded.
        if !camera && !p.casts {
            return Seen::Culled;
        }
        // Off screen, in a cascade's box but nowhere its shadow could land in the view: the cascades are fitted to
        // a sphere round the view, which takes in far more than the view can show a shadow on.
        if let Some((maps, reach)) = self.sun.filter(|_| !camera) {
            let other = self
                .shadow_frusta
                .iter()
                .skip(maps)
                .any(|f| f.intersects_aabb(p.aabb));
            if !other && !reach.may_shadow(p.aabb) {
                return Seen::Culled;
            }
        }
        // In view, and behind an occluder: the same as off screen. An occluder is not
        // tested, and neither is what is pinned to the far plane rather than placed in
        // the world (its box says nothing about where it draws).
        let occluded = camera
            && self.occlusion.is_some_and(|o| o.is_occluded(p.aabb))
            && !is_occluder
            && !matches!(
                p.material_type,
                crate::renderer::components::MaterialType::Skybox
                    | crate::renderer::components::MaterialType::Backdrop
                    | crate::renderer::components::MaterialType::BackdropPlaced
                    | crate::renderer::components::MaterialType::Grid
            );
        if !occluded {
            return Seen::Drawn {
                camera,
                occluded: false,
            };
        }
        match crate::renderer::unseen_visibility(
            self.shadow_frusta,
            p.aabb,
            p.material_type,
            p.material_transparent,
            p.alpha,
        ) {
            crate::renderer::Visibility::ShadowOnly if p.casts => Seen::Drawn {
                camera: false,
                occluded: true,
            },
            _ => Seen::Occluded,
        }
    }
}

/// How many entities a thread decides at a time.
const KEPT_PART: usize = if cfg!(test) { 3 } else { 512 }; // (a test's few, by many threads too)

/// One entity of the walk, and what of its components says whether what is kept of it may be used.
#[derive(Clone, Copy)]
struct Found {
    e: Entity,
    /// It has a `PlanarReflection`.
    mirror: bool,
    /// It has a `LodGroup`.
    group: bool,
    /// It is an `Occluder`.
    is_occluder: bool,
    /// `Walk::keepable`.
    keepable: bool,
}

/// What a thread made of [`KEPT_PART`] entities.
#[derive(Default)]
struct Part {
    records: Vec<Record>,
    /// The instance of each.
    made: Vec<crate::renderer::gpu_types::InstanceRaw>,
    /// What its records' `casts` say, as `RenderCache::casts`.
    casts: Vec<CascadeRanges>,
    /// What has to be done in turn, after this many of `records`.
    stops: Vec<(usize, Stop)>,
    tally: Tally,
}

enum Stop {
    /// This entity has to go the whole way.
    Whole(Entity),
    /// The record before this, of the entity on this id and generation, has its last model to ask for.
    Moved(u32, u32),
}

/// What the walk counts of the objects it decides.
#[derive(Default)]
struct Tally {
    /// `Walk::occluded_objects`.
    occluded: u32,
    /// `Walk::drawn_extent`.
    extent: crate::renderer::SceneExtent,
}

/// Puts `which` of `part`'s records after the cache's own, with their instances and what the cascades draw them
/// by: in the cache's lists, as one walk would have left them.
fn take_records(cache: &mut RenderCache, part: &Part, which: std::ops::Range<usize>) {
    let (from, made) = (cache.records.len(), cache.made.len() as u32);
    cache
        .records
        .extend_from_slice(&part.records[which.clone()]);
    cache.made.extend_from_slice(&part.made[which]);
    for (at, record) in (made..).zip(&mut cache.records[from..]) {
        record.from = at;
    }
    let casts = &part.casts;
    if casts.is_empty() {
        return;
    }
    for record in &mut cache.records[from..] {
        let Some(at) = (record.casts as usize).checked_sub(1) else {
            continue;
        };
        if cache.casts.last() != Some(&casts[at]) {
            cache.casts.push(casts[at]);
        }
        record.casts = cache.casts.len() as u32;
    }
}

/// The last record's last-frame model, from the history.
fn last_moved(cache: &mut RenderCache, renderer: &mut Renderer, id: u32, generation: u32) {
    if let Some(record) = cache.records.last_mut() {
        record.previous = (renderer.motion_history).previous(id, generation, record.model);
    }
}

/// What the kept way makes of one entity ([`Walk::kept_one`]).
#[allow(clippy::large_enum_variant)] // (made and taken apart at once, a few thousand times a frame)
enum KeptDraw {
    /// It has to go the whole way: no entry, or drawn at a detail level whose batch it has not been to
    /// yet or that has been let go.
    Whole,
    /// Not drawn.
    Done,
    /// Drawn. `moved`: the id and generation to ask the motion history for, where it has to be written.
    Drawn {
        record: Record,
        instance: crate::renderer::gpu_types::InstanceRaw,
        moved: Option<(u32, u32)>,
    },
}

/// Starts a collection. Batches the last collection gave nothing count another idle collection,
/// and go once they have had `IDLE_COLLECTIONS` of them; the rest are emptied for this one, and
/// every per-instance array is cleared, its allocation kept.
///
/// Every per-instance array MUST start empty each collection: an earlier layout appended
/// the off-screen shadow casters to a per-batch list that persisted across frames, and
/// leaving it uncleared made it grow without bound. Once the total
/// instance count crossed `instance_capacity` (8192) the buffer upload truncated
/// the tail, so batches past the cap silently stopped drawing — meshes vanished
/// one by one as more frames accumulated ("araç giderek kayboluyor"). Which mesh
/// dropped first depended on nondeterministic HashMap batch order.
fn age_batches(cache: &mut RenderCache) {
    let mut i = 0;
    while i < cache.batches.len() {
        let batch = &mut cache.batches[i];
        let drew = batch.camera.1 + batch.shadow.1 > 0;
        batch.idle = if drew { 0 } else { batch.idle + 1 };
        if batch.idle > IDLE_COLLECTIONS {
            // The last batch takes this slot: its key now points here (hints to either fail
            // their key check and fall back to the map).
            let gone = cache.batches.swap_remove(i);
            release_order(&gone.key, &mut cache.ranks);
            cache.slots.remove(&gone.key);
            if let Some(moved) = cache.batches.get(i) {
                cache.slots.insert(moved.key.clone(), i as u32);
            }
            continue;
        }
        batch.camera = (0, 0);
        batch.shadow = (0, 0);
        i += 1;
    }
    cache.records.clear();
    cache.made.clear();
    cache.casts.clear();
    cache.draw_items.clear();
}

/// Deal the records out into each batch's runs: count, place the runs batch after batch, then say
/// which record goes to each place — walk order within a batch, but for the batches whose order matters
/// ([`order_blended`], and [`order_casters`] on a frame that draws shadow maps (`shadows`)) — and only
/// then move them there, once, by as many threads as there are. Until 2027-01-01 they were moved into
/// walk order first and again into each other order: for the 50 000 pieces of a school of ten thousand
/// fish that was 7 ms of a frame.
/// Returns `region_b`: where the off-screen casters start, after every camera-visible instance.
fn lay_out_instances(cache: &mut RenderCache, cam_pos: Vec3, shadows: bool) -> usize {
    let n = cache.batches.len();
    cache.cursors.clear();
    cache.cursors.resize(n, [0, 0]);
    // Each one's batch and region, apart from the megabytes the rest of the records are.
    let place = |record: &Record| match record.placed() {
        true => record.slot << 1 | u32::from(!record.camera),
        false => MISSING,
    };
    cache.placing.clear();
    #[cfg(not(target_arch = "wasm32"))]
    if cache.records.len() > 2 * SOME {
        use rayon::prelude::*;
        let each = cache.records.par_iter().with_min_len(SOME);
        each.map(place).collect_into_vec(&mut cache.placing);
    }
    if cache.placing.is_empty() {
        cache.placing.extend(cache.records.iter().map(place));
    }
    for &to in cache.placing.iter().filter(|&&to| to != MISSING) {
        cache.cursors[(to >> 1) as usize][(to & 1) as usize] += 1;
    }
    let (mut camera_at, mut shadow_at) = (0u32, 0u32);
    for (batch, cursor) in cache.batches.iter_mut().zip(cache.cursors.iter_mut()) {
        batch.camera = (camera_at, cursor[0]);
        batch.shadow = (shadow_at, cursor[1]);
        *cursor = [camera_at, shadow_at];
        camera_at += batch.camera.1;
        shadow_at += batch.shadow.1;
    }
    // Region A, then region B after it.
    let (camera_n, total) = (camera_at as usize, (camera_at + shadow_at) as usize);
    cache.order.clear();
    cache.order.resize(total, 0);
    for (i, &to) in cache.placing.iter().enumerate() {
        if to == MISSING {
            continue;
        }
        let cursor = &mut cache.cursors[(to >> 1) as usize][(to & 1) as usize];
        let at = *cursor as usize + camera_n * (to & 1) as usize;
        *cursor += 1;
        cache.order[at] = i as u32;
    }
    order_blended(cache, cam_pos);
    if shadows {
        order_casters(cache, camera_n);
    }

    let records = &cache.records;
    gather(&mut cache.bounds, &cache.order, |i| records[i].bounds);
    gather(&mut cache.ranges, &cache.order, |i| records[i].range);
    camera_n
}

/// How many instances a thread takes at a time, and how many are not worth handing out.
#[cfg(not(target_arch = "wasm32"))]
const SOME: usize = 2048;

/// Fills `out` with `of` each of `order`, in its order: by every thread where there are many.
fn gather<T: Send>(out: &mut Vec<T>, order: &[u32], of: impl Fn(usize) -> T + Sync + Send) {
    #[cfg(not(target_arch = "wasm32"))]
    if order.len() > 2 * SOME {
        use rayon::prelude::*;
        let each = order.par_iter().with_min_len(SOME);
        each.map(|&i| of(i as usize)).collect_into_vec(out);
        return;
    }
    out.clear();
    out.extend(order.iter().map(|&i| of(i as usize)));
}

/// Where a batch's off-screen casters are: its run in region B, which starts at `region_b`.
fn shadow_run(region_b: usize, (start, len): (u32, u32)) -> std::ops::Range<usize> {
    region_b + start as usize..region_b + (start + len) as usize
}

/// Blending is paint order — the transparent pipeline writes no depth — so a transparent
/// batch's instances have to be far-to-near too, not just the batches relative to each
/// other. Only the editor did this; the engine appended them in collection order, so two
/// overlapping panes of the SAME material composited by ECS iteration order.
fn order_blended(cache: &mut RenderCache, cam_pos: Vec3) {
    let records = &cache.records;
    let depth = |i: u32| {
        cam_pos.distance_squared({
            let [x, y, z, _] = records[i as usize].model[3];
            Vec3::new(x, y, z)
        })
    };
    for batch in &cache.batches {
        if batch.key.is_transparent || batch.key.is_backdrop {
            // Far to near, as `sort_back_to_front` orders them (stably).
            cache.order[run(batch.camera)].sort_by(|&a, &b| {
                depth(b)
                    .partial_cmp(&depth(a))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }
    }
}

/// The spatial order of every casting batch's runs, on a frame that draws a shadow map: its runs of
/// neighbours are then compact, and a shadow pass can draw the runs its frustum meets
/// (`gizmo_renderer::shadow_culling`). Opaque only: a transparent or backdrop batch casts nothing, and
/// its order is its paint order.
fn order_casters(cache: &mut RenderCache, region_b: usize) {
    /// A run this short is one chunk whatever its mesh, and keeps its order (one batch per object in a
    /// scene of merged, unique meshes).
    const ONE: usize = 4;
    /// A run this long is worth a thread; a city's thousands of short ones are not.
    const LONG: usize = 512;
    let (long, short): (Vec<_>, Vec<_>) = cache
        .batches
        .iter()
        .filter(|b| b.key.casts_shadows && !b.key.is_transparent && !b.key.is_backdrop)
        .flat_map(|b| [run(b.camera), shadow_run(region_b, b.shadow)])
        .filter(|run| run.len() > ONE)
        .partition(|run| run.len() > LONG);
    let (records, order) = (&cache.records, &cache.order);
    let ordered = |run: &std::ops::Range<usize>| -> Vec<u32> {
        let of_run = &order[run.clone()];
        let ranges: Vec<MeshRange> = of_run.iter().map(|&i| records[i as usize].range).collect();
        let bounds: Vec<_> = of_run.iter().map(|&i| records[i as usize].bounds).collect();
        let by =
            gizmo_renderer::shadow_culling::spatial_order_for(&bounds, shadow_chunk_size(&ranges));
        by.iter().map(|&i| of_run[i as usize]).collect()
    };
    let orders = instance_sets::each(long.len(), 1, |i| ordered(&long[i]));
    let orders: Vec<_> = orders
        .into_iter()
        .chain(short.iter().map(ordered))
        .collect();
    for (run, ordered) in long.into_iter().chain(short).zip(orders) {
        cache.order[run].copy_from_slice(&ordered);
    }
}

/// One draw item per batch that drew, in compositing order.
fn build_draw_items(
    cache: &RenderCache,
    crowd: &[Walked<'_>],
    region_b: usize,
    cam_pos: Vec3,
    shadows_drawn: bool,
    // The `MeshInstances` sets' items (`Walk::sets`), ordered with the rest.
    sets: Vec<DrawItem>,
) -> Vec<DrawItem> {
    // Sized once: grown push by push it was a chain of reallocations of ~200-byte items every
    // frame — the list is handed to the caller, so it starts empty each time.
    let mut local_draw_items: Vec<DrawItem> = Vec::with_capacity(
        cache
            .batches
            .iter()
            .filter(|b| b.camera.1 + b.shadow.1 > 0)
            .count(),
    );

    // Two-region instance layout. Region A = EVERY batch's camera-visible instances;
    // region B (after A) = EVERY batch's shadow-only casters. The old layout
    // packed each batch as [camera][shadow] contiguously, so when the total exceeded
    // `instance_capacity` (8192) the tail truncation could drop a LATER batch's
    // camera-visible geometry because an EARLIER batch's shadow-only casters had already
    // eaten slots (and which mesh vanished flipped with nondeterministic HashMap order).
    // Splitting the regions means truncation drops off-screen shadow casters first and
    // never starves on-screen geometry. The two ranges are non-contiguous, so DrawItem
    // carries its camera range (first_instance/camera_count) and chunks over both regions,
    // which the shadow passes draw.

    let batches: Vec<&BatchData> = cache
        .batches
        .iter()
        .filter(|b| b.camera.1 + b.shadow.1 > 0)
        .collect();

    // Every instance's range, shared by the frame's items.
    let ranges: std::sync::Arc<[MeshRange]> = std::sync::Arc::from(&cache.ranges[..]);
    let casts = (!cache.casts.is_empty()).then(|| {
        let of = cache.order.iter().map(|&i| cache.records[i as usize].casts);
        std::sync::Arc::new(Casts {
            of: of.collect(),
            ranges: cache.casts.clone(),
        })
    });

    // Region A — all camera-visible instances. One DrawItem per batch (shadow fields
    // filled in the region-B pass below; the batch list order is stable between passes).
    for batch in &batches {
        let first_instance = batch.camera.0;
        let camera_count = batch.camera.1;
        let camera_instances = || -> Vec<_> {
            let run = run(batch.camera);
            run.map(|at| cache.instance(crowd, at)).collect()
        };
        // Depth key matters for the two layers the depth buffer cannot sort: transparent
        // (no depth write) and backdrop (no depth write AND every vertex pinned to the
        // same depth). A backdrop's instances are camera-RELATIVE offsets, so their
        // distance is measured from the origin — see `DrawItem::sort_depth`.
        let sort_depth = if batch.key.is_backdrop {
            crate::renderer::batch_depth(&camera_instances(), Vec3::ZERO)
        } else if batch.key.is_transparent {
            crate::renderer::batch_depth(&camera_instances(), cam_pos)
        } else {
            0.0
        };
        let shadow_chunks = {
            let mut chunks = Vec::new();
            if shadows_drawn && batch.key.casts_shadows {
                gizmo_renderer::shadow_culling::chunk_by(
                    &cache.bounds[run(batch.camera)],
                    shadow_chunk_size(&cache.ranges[run(batch.camera)]),
                    first_instance,
                    &mut chunks,
                );
            }
            chunks
        };
        local_draw_items.push(draw_item(
            batch,
            ranges.clone(),
            (first_instance, camera_count),
            shadow_chunks,
            sort_depth,
            #[cfg(gizmo_forward_only)]
            cache.bounds[run(batch.camera)]
                .iter()
                .fold(crate::math::Aabb::empty(), |all, b| all.merge(*b)),
        ));
    }

    // Region B — all shadow-only casters, after every camera instance. Backfill each
    // DrawItem's shadow range (draw items were pushed in the same batch order above).
    let draw_item_base = local_draw_items.len() - batches.len();
    for (i, batch) in batches.iter().enumerate() {
        let shadow_first_instance = (region_b + batch.shadow.0 as usize) as u32;
        let item = &mut local_draw_items[draw_item_base + i];
        if shadows_drawn && batch.key.casts_shadows {
            gizmo_renderer::shadow_culling::chunk_by(
                &cache.bounds[shadow_run(region_b, batch.shadow)],
                shadow_chunk_size(&cache.ranges[shadow_run(region_b, batch.shadow)]),
                shadow_first_instance,
                &mut item.shadow_chunks,
            );
        }
    }

    for item in &mut local_draw_items {
        item.casts = casts.clone();
    }

    local_draw_items.extend(sets);

    // Order draw items for correct compositing: backdrops first, then the opaque world,
    // then transparent back-to-front. MUST run after region B backfill (which indexes draw
    // items by batch order); reordering here is safe because the instance ranges are
    // baked-in indices, independent of draw-item order, and every pass filters by its own
    // flags. The forward pass draws these in order, and the backdrop and transparent
    // pipelines both disable depth-write, so this order is the only thing that composites
    // them correctly (previously they were drawn in arbitrary HashMap order). Stable sort
    // keeps opaque batches in their build order.
    //
    // Within the opaque world the depth buffer decides what shows, so the order is free to serve
    // the recording instead: see `opaque_order`.
    //
    // The keys are sorted, not the items: a `DrawItem` is some 200 bytes, and a sort moves what it
    // sorts O(n log n) times — in the static city measurement the sort was a sixth of the
    // collection, most of it `memmove`. The items then move once, into their places.
    let mut keys: Vec<(DrawLayer, f32, u128, u32, i32)> = local_draw_items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            (
                item.layer,
                item.sort_depth,
                item.order,
                i as u32,
                item.render_order,
            )
        })
        .collect();
    keys.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| cmp_render_order(a.0, a.4, b.4))
            .then_with(|| cmp_draw_order((a.0, a.1), (b.0, b.1)))
            .then_with(|| {
                if a.0 == DrawLayer::Opaque {
                    a.2.cmp(&b.2)
                } else {
                    std::cmp::Ordering::Equal
                }
            })
    });
    permute_into_order(&mut local_draw_items, keys.iter().map(|k| k.3 as usize));
    local_draw_items
}

/// The draw item of `batch`: its buffers and routing, and where its instances are — `camera` the
/// run of its camera-visible ones, `shadow_chunks` its casters' runs. Every item is made here, a
/// `MeshInstances` set's too ([`instance_sets`]), which then says its instances
/// are its own ([`DrawItem::set`]).
fn draw_item(
    batch: &BatchData,
    ranges: std::sync::Arc<[MeshRange]>,
    (first_instance, camera_count): (u32, u32),
    shadow_chunks: Vec<gizmo_renderer::shadow_culling::ShadowChunk>,
    sort_depth: f32,
    #[cfg(gizmo_forward_only)] bounds: crate::math::Aabb,
) -> DrawItem {
    DrawItem {
        vbuf: batch.vbuf.clone(),
        compact: batch.compact,
        ibuf: batch.ibuf.clone(),
        ranges,
        casts: None,
        index_format: batch.index_format,
        bind_group: batch.bind_group.clone(),
        unlit: batch.key.unlit,
        baked_lit: batch.key.baked_lit,
        is_skybox: batch.key.is_skybox,
        is_backdrop: batch.key.is_backdrop,
        custom: batch.key.custom,
        surface: batch.key.surface,
        closed: batch.key.closed,
        is_water: batch.key.is_water,
        mirror: batch.key.mirror,
        is_grid: batch.key.is_grid,
        is_double_sided: batch.key.is_double_sided,
        lobes: batch.key.lobes,
        details: batch.key.details,
        casts_shadows: batch.key.casts_shadows,
        visible_in_camera: batch.key.visible_in_camera,
        skeleton_bind_group: batch.skeleton_bind_group.clone(),
        wire: batch.wire.clone(),
        discards: batch.key.discards,
        is_transparent: batch.key.is_transparent,
        is_transmissive: batch.key.is_transmissive,
        blend_mode: batch.key.blend_mode,
        layer: draw_layer(
            batch.key.is_backdrop,
            batch.key.is_water,
            batch.key.is_transmissive,
            batch.key.is_transparent,
            batch.key.on_top,
        ),
        on_top: batch.key.on_top,
        single_layer: batch.key.single_layer,
        drawn_once: batch.key.drawn_once,
        render_order: batch.key.render_order,
        fog_of_war: batch.key.fog_of_war,
        first_instance,
        camera_count,
        shadow_chunks,
        sort_depth,
        order: batch.order,
        #[cfg(gizmo_forward_only)]
        bounds,
        set: None,
    }
}

/// Uploads the frame's instances (and their last-frame models) and hands the draw list over.
fn upload_instances(
    renderer: &mut Renderer,
    cache: &mut RenderCache,
    crowd: &[Walked<'_>],
    velocity_read: bool,
) -> (Vec<DrawItem>, u32) {
    // Grow the buffer to what this frame actually needs — the same call the editor has always
    // made. The clamp below stays as the guard it was: capacity is now always sufficient, so
    // it truncates nothing, but a slice bound is cheaper than trusting that to stay true.
    //
    // Growth is unbounded, deliberately and in step with the editor: a frame that wants
    // 200 000 instances gets 25 MB of instance buffer rather than a picture missing whichever
    // meshes the HashMap ordered last. A scene pathological enough for that to matter has a
    // budget problem the renderer should not be papering over by dropping geometry.
    renderer.ensure_instance_capacity(cache.order.len());
    if cache.draw_items.iter().any(|item| {
        (item.is_transmissive || (item.is_water && item.is_transparent)) && item.camera_count > 0
    }) {
        renderer.ensure_behind_surface();
    }

    // Instance limiti kontrolü (Taşmaları önlemek için capaciteyi zorla)
    let max_instances = renderer.scene.view_instance_capacity();
    let n = cache.order.len().min(max_instances);
    if n > 0 {
        // The active view's own buffer: its instances are what its camera sees.
        renderer.upload_each_instance(n, |at| cache.instance(crowd, at));
        // Last frame's models, in the same order and cut at the same length as the instances — when
        // anything reads the velocity they make.
        if let Some(def) = renderer.deferred.as_mut().filter(|_| velocity_read) {
            let (device, queue) = (&renderer.device, &renderer.queue);
            (def.motion).upload_each_previous(device, queue, n, |at| cache.previous(at));
        }
    }

    // The draw list is handed over, not copied: nothing reads the cache's copy after this, and
    // cloning it cost every item's `Arc`s and shadow chunks a second time each frame — a
    // tenth of the collection in a scene of 14 620 one-object batches, where the previous
    // frame's copy was then dropped item by item as well. Also returned: how many instances
    // actually made it into the GPU buffer, so draw ranges can be clamped.
    let uploaded = n as u32;
    (std::mem::take(&mut cache.draw_items), uploaded)
}

/// What the tests watch of a collection (the test build's `test_hooks`, at the end of this
/// file): nothing, outside them.
#[cfg(not(test))]
mod test_hooks {
    #[inline(always)]
    pub(super) fn begin() {}
    #[inline(always)]
    pub(super) fn kept_draws(_: usize) {}
    #[inline(always)]
    pub(super) fn records(_: &super::RenderCache, _: &[super::Walked<'_>], _: bool) {}
}

#[cfg(test)]
mod batch_key_tests {
    use super::BatchKey;

    // Regression: two materials that share a cached texture bind group (same
    // `mat_id`) and mesh (same `vbuf_id`) but route differently must NOT collide
    // into one batch — otherwise the batch inherits the first-iterated material's
    // transparency / lighting classification (a transparent object rendering
    // opaque, or a PBR object routed through the unlit path). The routing flags
    // are part of the key precisely to keep these apart while still batching
    // identical materials together.
    /// Per-object shadow casting is part of the key, so two objects with the same mesh and material
    /// but different `MeshRenderer::shadows` do not merge.
    ///
    /// Without this the batch inherits whichever entity the ECS reached first, and the answer flips
    /// between frames — the same failure the routing flags above are keyed for.
    #[test]
    fn shadow_casting_distinguishes_batches_sharing_a_material() {
        let base = BatchKey {
            vbuf_id: 1,
            ibuf_id: None,
            piece: None,
            mat_id: 42,
            skeleton_id: None,
            is_transparent: false,
            is_transmissive: false,
            wire: None,
            discards: false,
            blend_mode: Default::default(),
            on_top: false,
            single_layer: false,
            drawn_once: false,
            render_order: 0,
            fog_of_war: true,
            unlit: false,
            baked_lit: false,
            is_skybox: false,
            is_backdrop: false,
            is_double_sided: false,
            lobes: false,
            details: false,
            casts_shadows: true,
            visible_in_camera: true,
            custom: None,
            surface: None,
            closed: true,
            is_water: false,
            mirror: None,
            is_grid: false,
        };
        let no_cast = BatchKey {
            casts_shadows: false,
            ..base.clone()
        };
        let shadow_only = BatchKey {
            visible_in_camera: false,
            ..base.clone()
        };
        assert_ne!(base, no_cast, "ShadowCasting::Off must not batch with On");
        assert_ne!(
            base, shadow_only,
            "ShadowCasting::Only must not batch with On"
        );
        assert_ne!(no_cast, shadow_only, "Off and Only are different batches");
    }

    #[test]
    fn routing_flags_distinguish_batches_sharing_a_texture() {
        let base = BatchKey {
            vbuf_id: 1,
            ibuf_id: None,
            piece: None,
            mat_id: 42, // same cached texture bind group as the variants below
            skeleton_id: None,
            is_transparent: false,
            is_transmissive: false,
            wire: None,
            discards: false,
            blend_mode: Default::default(),
            on_top: false,
            single_layer: false,
            drawn_once: false,
            render_order: 0,
            fog_of_war: true,
            unlit: false,
            baked_lit: false,
            is_skybox: false,
            is_backdrop: false,
            is_double_sided: false,
            lobes: false,
            details: false,
            casts_shadows: true,
            visible_in_camera: true,
            custom: None,
            surface: None,
            closed: true,
            is_water: false,
            mirror: None,
            is_grid: false,
        };
        let transparent = BatchKey {
            is_transparent: true,
            blend_mode: Default::default(),
            on_top: false,
            render_order: 0,
            ..base.clone()
        };
        let unlit = BatchKey {
            unlit: true,
            baked_lit: false,
            ..base.clone()
        };
        let skybox = BatchKey {
            is_skybox: true,
            ..base.clone()
        };
        // A backdrop shares the `unlit` routing flag with a plain unlit material (both skip
        // the deferred path) and, if it is untextured, the cached white-texture bind group as
        // well — so without `is_backdrop` in the key the two collide, and whichever the ECS
        // iterated first decides whether a wall is camera-locked.
        let backdrop = BatchKey {
            unlit: true,
            is_backdrop: true,
            ..base.clone()
        };

        // The cull mode is a pipeline, not a per-draw state, so a cloth batched with a wall
        // takes the wall's culling — or the wall takes the cloth's, depending on iteration order.
        let two_sided = BatchKey {
            is_double_sided: true,
            ..base.clone()
        };
        assert_ne!(
            base, two_sided,
            "one-sided and double-sided must be separate batches"
        );

        assert_ne!(
            base, transparent,
            "opaque and transparent must be separate batches"
        );
        assert_ne!(
            base,
            BatchKey {
                lobes: true,
                ..base.clone()
            },
            "the two lit pipelines cannot draw one batch"
        );
        assert_ne!(
            base,
            BatchKey {
                details: true,
                ..base.clone()
            },
            "nor can the plain tier and the one above it"
        );
        assert_ne!(base, unlit, "PBR and unlit must be separate batches");
        assert_ne!(base, skybox, "PBR and skybox must be separate batches");
        assert_ne!(
            unlit, backdrop,
            "unlit and backdrop must be separate batches"
        );

        // Water shares `unlit` with a plain unlit material for the same reason a backdrop does —
        // both mean "not the deferred path" — so these two keys differ in exactly one bool. An
        // untextured water plane and an untextured unlit one also share the cached white-texture
        // bind group, which is the shape this whole test is about.
        let water = BatchKey {
            unlit: true,
            is_water: true,
            ..base.clone()
        };
        assert_ne!(unlit, water, "unlit and water must be separate batches");
        assert_ne!(
            backdrop, water,
            "backdrop and water must be separate batches"
        );

        // A game's surface routes exactly as `Pbr` does, so against a `Pbr` material on the same mesh
        // and texture its key differs in nothing else, and neither do two surfaces' keys.
        let surface = |i| BatchKey {
            surface: Some(gizmo_renderer::custom_material::SurfaceId(i)),
            ..base.clone()
        };
        assert_ne!(
            base,
            surface(0),
            "PBR and a game's surface must be separate batches"
        );
        assert_ne!(
            surface(0),
            surface(1),
            "two surfaces must be separate batches"
        );

        // Identical routing + shared texture/mesh → same batch (instancing preserved).
        assert_eq!(
            base,
            base.clone(),
            "identical materials must still batch together"
        );
    }
}

#[cfg(test)]
mod transparent_order_tests {
    use super::{cmp_draw_order, draw_layer, DrawLayer, Vec3};

    /// Every permutation of a few items, and some long ones, put in place exactly as gathering
    /// `items[order[i]]` into a new vector would.
    #[test]
    fn permute_into_order_matches_a_gather() {
        let mut seed = 0x2545_F491u32;
        let mut orders: Vec<Vec<usize>> =
            vec![vec![], vec![0], vec![1, 0], vec![2, 0, 1], vec![0, 1, 2, 3]];
        for n in [5usize, 17, 64, 1000] {
            let mut order: Vec<usize> = (0..n).collect();
            for i in (1..n).rev() {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                order.swap(i, seed as usize % (i + 1));
            }
            orders.push(order);
        }
        for order in orders {
            let items: Vec<String> = (0..order.len()).map(|i| format!("item {i}")).collect();
            let gathered: Vec<String> = order.iter().map(|&i| items[i].clone()).collect();
            let mut permuted = items.clone();
            super::permute_into_order(&mut permuted, order.iter().copied());
            assert_eq!(permuted, gathered, "order {order:?}");
        }
    }
    use crate::renderer::batch_depth as batch_sort_depth;
    use crate::renderer::gpu_types::InstanceRaw;
    use bytemuck::Zeroable;

    use DrawLayer::{Backdrop, Opaque, Overlay, Transmissive, Transparent};

    fn inst_at(x: f32, y: f32, z: f32) -> InstanceRaw {
        let mut i = InstanceRaw::zeroed();
        // Column-major identity rotation/scale; translation in column 3.
        i.model = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [x, y, z, 1.0],
        ];
        i
    }

    #[test]
    fn batch_depth_is_centroid_distance_to_camera() {
        let cam = Vec3::new(0.0, 0.0, 0.0);
        // Single instance 10 units down -Z → distance 10.
        assert!((batch_sort_depth(&[inst_at(0.0, 0.0, -10.0)], cam) - 10.0).abs() < 1e-3);
        // Two instances at x=±3, z=-4 → centroid (0,0,-4), distance 4 (not 5).
        let d = batch_sort_depth(&[inst_at(3.0, 0.0, -4.0), inst_at(-3.0, 0.0, -4.0)], cam);
        assert!((d - 4.0).abs() < 1e-3, "centroid distance wrong: {d}");
        // Empty batch → 0.
        assert_eq!(batch_sort_depth(&[], cam), 0.0);
    }

    // Opaque batches sort ahead of transparent ones; transparent sort back-to-front
    // (farthest first) so the depth-write-disabled alpha pass composites correctly.
    #[test]
    fn opaque_first_then_transparent_back_to_front() {
        let mut items = vec![
            (Transparent, 5.0), // near transparent
            (Opaque, 0.0),
            (Transparent, 20.0), // far transparent
            (Opaque, 0.0),
            (Transparent, 12.0), // mid transparent
        ];
        items.sort_by(|a, b| cmp_draw_order(*a, *b));
        assert_eq!(
            items,
            vec![
                (Opaque, 0.0),
                (Opaque, 0.0),
                (Transparent, 20.0),
                (Transparent, 12.0),
                (Transparent, 5.0)
            ]
        );
    }

    // The whole point: the resulting transparent order depends on DEPTH, not on the
    // (nondeterministic HashMap) insertion order.
    #[test]
    fn transparent_order_independent_of_input_order() {
        let mut a = vec![(Transparent, 3.0), (Transparent, 9.0), (Transparent, 1.0)];
        let mut b = vec![(Transparent, 1.0), (Transparent, 3.0), (Transparent, 9.0)];
        a.sort_by(|x, y| cmp_draw_order(*x, *y));
        b.sort_by(|x, y| cmp_draw_order(*x, *y));
        assert_eq!(a, b);
        assert_eq!(
            a,
            vec![(Transparent, 9.0), (Transparent, 3.0), (Transparent, 1.0)]
        );
    }

    // ── ITEM 7, property (1): "drawn before the world" ─────────────────────────────────────

    // The backdrop layer is the whole of that property. It has to beat BOTH other layers,
    // whatever their depths say: the near-far ordering inside a layer must never promote an
    // opaque or transparent batch ahead of a backdrop.
    #[test]
    fn backdrops_are_drawn_before_everything_else() {
        let mut items = vec![
            (Transparent, 900.0), // a distant blended object — the farthest thing in the frame
            (Opaque, 0.0),
            (Backdrop, 300.0),
            (Opaque, 0.0),
            (Backdrop, 1200.0),
            (Transparent, 4.0),
        ];
        items.sort_by(|a, b| cmp_draw_order(*a, *b));
        assert_eq!(
            items,
            vec![
                // Backdrops first, farthest of them first…
                (Backdrop, 1200.0),
                (Backdrop, 300.0),
                // …then the world…
                (Opaque, 0.0),
                (Opaque, 0.0),
                // …then the blended layer, back-to-front.
                (Transparent, 900.0),
                (Transparent, 4.0),
            ],
            "a backdrop drawn after a transparent object paints over it — the transparent \
             pipeline writes no depth, so nothing else can put the backdrop underneath"
        );
    }

    // Two overlapping backdrop panels are the one case the depth buffer provably cannot
    // resolve: both are pinned to the same NDC depth AND neither writes depth. Their order
    // must therefore come from the comparator and be independent of how the batch HashMap
    // happened to drain this frame.
    #[test]
    fn overlapping_backdrops_composite_in_a_deterministic_order() {
        let mut a = vec![(Backdrop, 80.0), (Backdrop, 500.0), (Backdrop, 200.0)];
        let mut b = vec![(Backdrop, 200.0), (Backdrop, 80.0), (Backdrop, 500.0)];
        a.sort_by(|x, y| cmp_draw_order(*x, *y));
        b.sort_by(|x, y| cmp_draw_order(*x, *y));
        assert_eq!(a, b, "backdrop order must not depend on insertion order");
        assert_eq!(
            a,
            vec![(Backdrop, 500.0), (Backdrop, 200.0), (Backdrop, 80.0)]
        );
    }

    // A backdrop material with a sub-1.0 alpha is still a backdrop. `is_transparent` is
    // inferred from that alpha, so if it took precedence a hazy skyline would sort into the
    // transparent bucket and be painted over the world instead of behind it.
    #[test]
    fn a_transparent_backdrop_is_still_a_backdrop() {
        assert_eq!(draw_layer(true, false, false, true, false), Backdrop);
        assert_eq!(draw_layer(true, false, false, false, false), Backdrop);
        assert_eq!(draw_layer(false, false, false, true, false), Transparent);
        assert_eq!(draw_layer(false, false, false, false, false), Opaque);
        // Water that blends goes ahead of the glass it is seen through; water that does not is opaque.
        assert_eq!(
            draw_layer(false, true, false, true, false),
            DrawLayer::Water
        );
        assert_eq!(draw_layer(false, true, false, false, false), Opaque);
        assert!(Opaque < DrawLayer::Water && DrawLayer::Water < Transmissive);
        assert_eq!(
            draw_layer(false, false, true, true, false),
            Transmissive,
            "glass is is_transparent too, and is not blended"
        );
        assert!(
            Opaque < Transmissive && Transmissive < Transparent,
            "the frame is copied after the world"
        );
    }

    /// A blended draw with a higher render order is painted after a lower one however near the lower one
    /// is (a water plane after the ripples on it); one order is sorted back to front; opaque ignores it.
    #[test]
    fn a_higher_render_order_paints_later() {
        use super::cmp_render_order;
        use std::cmp::Ordering;
        assert_eq!(cmp_render_order(Transparent, 1, 0), Ordering::Greater);
        assert_eq!(cmp_render_order(Overlay, -1, 0), Ordering::Less);
        assert_eq!(cmp_render_order(Opaque, 5, 0), Ordering::Equal);
        assert_eq!(cmp_render_order(Transmissive, 5, 0), Ordering::Equal);
        // (layer, order, depth): the far water plane (order 1) after the near ripple (order 0).
        let mut a = [
            (Transparent, 1, 500.0f32),
            (Transparent, 0, 10.0),
            (Transparent, 0, 40.0),
        ];
        a.sort_by(|x, y| {
            x.0.cmp(&y.0)
                .then_with(|| cmp_render_order(x.0, x.1, y.1))
                .then_with(|| cmp_draw_order((x.0, x.2), (y.0, y.2)))
        });
        assert_eq!(
            a,
            [
                (Transparent, 0, 40.0),
                (Transparent, 0, 10.0),
                (Transparent, 1, 500.0)
            ]
        );
    }

    /// An on-top draw is last, after everything blended: nothing drawn later may cover it, since it
    /// tests no depth. Back to front among itself.
    #[test]
    fn an_on_top_draw_is_last() {
        assert_eq!(draw_layer(false, false, false, true, true), Overlay);
        assert!(Transparent < Overlay);
        let mut a = [
            (Overlay, 5.0),
            (Transparent, 1.0),
            (Overlay, 50.0),
            (Opaque, 9.0),
        ];
        a.sort_by(|x, y| cmp_draw_order(*x, *y));
        assert_eq!(
            a,
            [
                (Opaque, 9.0),
                (Transparent, 1.0),
                (Overlay, 50.0),
                (Overlay, 5.0)
            ]
        );
    }

    // A camera-locked batch's instance translations are offsets FROM THE VIEWER, so the
    // distance that orders them is measured from the origin. Measured from `cam_pos` instead,
    // the sky's paint order would depend on where in the map the player is standing — the
    // panels would swap over as the camera drove past the origin.
    #[test]
    fn backdrop_sort_depth_is_measured_from_the_camera_locked_origin() {
        let near_panel = [inst_at(0.0, 0.0, -100.0)];
        let far_panel = [inst_at(0.0, 0.0, -400.0)];

        for cam in [
            Vec3::ZERO,
            Vec3::new(0.0, 0.0, -900.0),
            Vec3::new(650.0, 20.0, 480.0),
        ] {
            // The measure the batcher uses for a backdrop ignores `cam` entirely…
            let near = batch_sort_depth(&near_panel, Vec3::ZERO);
            let far = batch_sort_depth(&far_panel, Vec3::ZERO);
            assert!((near - 100.0).abs() < 1e-3 && (far - 400.0).abs() < 1e-3);
            assert_eq!(
                cmp_draw_order((Backdrop, far), (Backdrop, near)),
                std::cmp::Ordering::Less,
                "the far panel must paint first"
            );

            // …whereas the camera-relative measure does not, and at cam.z = -900 it even
            // reverses: that is the ordering flip this avoids.
            let _ = batch_sort_depth(&near_panel, cam);
        }
        let flipped_near = batch_sort_depth(&near_panel, Vec3::new(0.0, 0.0, -900.0));
        let flipped_far = batch_sort_depth(&far_panel, Vec3::new(0.0, 0.0, -900.0));
        assert!(
            flipped_near > flipped_far,
            "premise: from a camera at z=-900 the 'near' panel is the farther one ({flipped_near} \
             vs {flipped_far}) — which is why a backdrop must not be sorted from the camera"
        );
    }
}

#[cfg(test)]
mod cutout_routing_tests {
    //! [`draws_blended`]'s contract, which is [`Material::alpha_cutoff`]'s contract seen from the
    //! batch list: a cut-out stays opaque even as its alpha falls, because falling alpha is what
    //! the cutoff is *for*.

    use super::draws_blended;

    /// The plain inference, unchanged: alpha under 1 means blend.
    #[test]
    fn a_translucent_material_without_a_cutoff_blends() {
        assert!(draws_blended(false, 0.5, 0.0));
        assert!(!draws_blended(false, 1.0, 0.0));
        assert!(
            draws_blended(true, 1.0, 0.0),
            "an explicit request always wins"
        );
    }

    /// The defect this closes: the cutoff material used to change buckets the moment its alpha
    /// moved, so it blended instead of cutting — including *below* its own threshold, where it
    /// should have vanished outright.
    #[test]
    fn a_cutout_stays_opaque_at_every_alpha() {
        for alpha in [0.0f32, 0.25, 0.49, 0.51, 0.9, 1.0] {
            assert!(
                !draws_blended(false, alpha, 0.5),
                "alfa {alpha} ile kesme malzemesi saydam kovaya kaydı"
            );
        }
    }

    /// A cut-out can still be asked to blend, which is the one thing the early return must not
    /// take away: `with_transparent(true)` is an explicit statement, not an inference.
    #[test]
    fn an_explicit_request_still_moves_a_cutout() {
        assert!(draws_blended(true, 1.0, 0.5));
    }
}

/// How many batches the calling thread's render cache holds — for tests of what it keeps. At the
/// tail with the file's other test code: `render_parity` reads this file up to its first
/// `#[cfg(test)]` as the game path.
#[cfg(test)]
pub(crate) fn render_cache_batch_count() -> usize {
    RENDER_CACHE.with(|rc| rc.borrow().batches.len())
}

/// What the tests watch of a collection: its records, with each batch's key in place of its slot,
/// and how many objects it drew from their kept entries.
#[cfg(test)]
mod test_hooks {
    use super::{BatchKey, CascadeRanges, MeshRange, Record, RenderCache, RENDER_CACHE};

    /// One record of the last collection, with its batch's key in place of the slot (slot numbers
    /// are the cache's history): what `kept_objects_draw_what_a_collection_from_nothing_draws`
    /// compares between a cache that keeps entries and a fresh one.
    #[derive(Debug, Clone, PartialEq)]
    pub(crate) struct RecordSnapshot {
        pub(crate) key: BatchKey,
        pub(crate) camera: bool,
        pub(crate) instance: Vec<u8>,
        pub(crate) previous: [[f32; 4]; 4],
        pub(crate) bounds: ([f32; 3], [f32; 3]),
        pub(crate) range: MeshRange,
        /// What the cascades draw it by, where not by `range`.
        pub(crate) casts: Option<CascadeRanges>,
    }

    thread_local! {
        static LAST_RECORDS: std::cell::RefCell<Vec<RecordSnapshot>> = const { std::cell::RefCell::new(Vec::new()) };
        /// How many objects the last collection drew from their kept entries.
        static KEPT_DRAWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    pub(super) fn begin() {
        KEPT_DRAWS.with(|n| n.set(0));
    }

    pub(super) fn kept_draws(count: usize) {
        KEPT_DRAWS.with(|n| n.set(n.get() + count));
    }

    pub(super) fn records(cache: &RenderCache, crowd: &[super::Walked<'_>], velocity_read: bool) {
        let snapshot = |(at, &i): (usize, &u32)| {
            let record: &Record = &cache.records[i as usize];
            let casts = (record.casts as usize).checked_sub(1);
            let of = RecordSnapshot {
                key: cache.batches[record.slot as usize].key.clone(),
                camera: record.camera,
                instance: bytemuck::bytes_of(&cache.instance(crowd, at)).to_vec(),
                previous: match velocity_read {
                    true => cache.previous(at),
                    false => Default::default(),
                },
                bounds: (record.bounds.min.to_array(), record.bounds.max.to_array()),
                range: record.range,
                casts: casts.map(|at| cache.casts[at]),
            };
            (i, of)
        };
        let mut drawn: Vec<_> = cache.order.iter().enumerate().map(snapshot).collect();
        drawn.sort_by_key(|(i, _)| *i);
        LAST_RECORDS.with(|r| *r.borrow_mut() = drawn.into_iter().map(|(_, of)| of).collect());
    }

    /// The last collection's records on this thread, in walk order.
    pub(crate) fn last_records() -> Vec<RecordSnapshot> {
        LAST_RECORDS.with(|r| r.borrow().clone())
    }

    /// How many kinds of thing the crowds of this thread are, and how many entities are known to be of one.
    pub(crate) fn known_kinds() -> (usize, usize) {
        RENDER_CACHE.with(|rc| rc.borrow().kinds.known())
    }

    /// How many objects the last collection on this thread drew from their kept entries.
    pub(crate) fn last_kept_draws() -> usize {
        KEPT_DRAWS.with(std::cell::Cell::get)
    }

    /// Runs `f` with an empty render cache in place of this thread's, and puts it back after: a
    /// collection with nothing kept, beside one that keeps.
    pub(crate) fn with_fresh_cache<R>(f: impl FnOnce() -> R) -> R {
        let saved = RENDER_CACHE.with(|rc| rc.replace(RenderCache::default()));
        let out = f();
        RENDER_CACHE.with(|rc| rc.replace(saved));
        out
    }
}

#[cfg(test)]
pub(super) use test_hooks::{known_kinds, last_kept_draws, last_records, with_fresh_cache};
