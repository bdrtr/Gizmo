//! [`MeshInstances`] sets in the draw collection — see the component for what a set is and what it
//! gives up.
//!
//! A set's instances are worked out and written to a buffer of their own when the set is first
//! walked, and again only when the set, its entity's mesh, transform, material or `MeshRenderer`
//! changed since the last collection ([`SetStore::begin`], the same test `kept` makes of an object).
//! In the instances' spatial order, so that the runs the shadow maps draw are compact, as an object
//! batch's are (`gizmo_renderer::shadow_culling`); in their own while no frame draws a shadow map of
//! the set, which spares a set that changes every frame the sorting.
//!
//! Each collection then makes of a set what it makes of an object — whether the view sees it, its
//! batch key, its draw item, through the same [`Walk::seen`], [`Walk::batch_key`] and
//! [`draw_item`] — with its box the box around all of its instances. Its item is its own (two sets
//! of one mesh and material are two draws: their instances are in two buffers), and says so
//! ([`DrawItem::set`]); the passes bind its buffer in the view's place for its draw
//! (`PassPlan::bind_set`).

use super::*;
use crate::math::Aabb;
use crate::renderer::components::{MeshInstance, MeshInstances};
use crate::renderer::gpu_types::InstanceRaw;
use gizmo_physics_core::components::GlobalTransform;
use gizmo_renderer::shadow_culling::{chunk, spatial_order, ShadowChunk};
use std::borrow::Cow;
use wgpu::util::DeviceExt;

#[cfg(not(gizmo_forward_only))]
pub(in crate::systems::render) use gizmo_renderer::impostor_cull::SetCull as Cull;
/// Nothing: the forward-only path draws no impostor.
#[cfg(gizmo_forward_only)]
#[derive(Debug)]
pub(in crate::systems::render) enum Cull {}
/// What culls impostors, as `Renderer::impostor_culling` gives it.
#[cfg(not(gizmo_forward_only))]
type Culling = gizmo_renderer::impostor_cull::ImpostorCulling;
#[cfg(gizmo_forward_only)]
type Culling = ();

/// A set's instances on the GPU, and what is worked out of them apart from the view.
struct Uploaded {
    /// Its instances, in the view's instance layout.
    group: std::sync::Arc<wgpu::BindGroup>,
    count: u32,
    /// The box around every instance, in the world: what the set is culled by.
    aabb: Aabb,
    /// Its instances' runs for the shadow maps, numbered in its own buffer: none while nothing drew
    /// one of it, and its instances are in their own order.
    chunks: Option<Vec<ShadowChunk>>,
    /// What culling its impostors takes, where they are culled (`gizmo_renderer::impostor_cull`).
    cull: Option<std::sync::Arc<Cull>>,
}

/// One hand of an entity's set: the copies its transform and their own leave as the mesh was made,
/// or the ones they mirror between them (a negative determinant). The two are drawn apart, each
/// from the winding of the mesh's triangles that reaches the screen counter-clockwise
/// (`kept::ranges`); nearly every set is all of one hand, and its other half is `None`.
struct Half {
    /// Whose: an id is taken again by a later entity, with another generation.
    entity: Entity,
    /// What was uploaded of it: `None` for a hand none of the copies is of.
    set: Option<Uploaded>,
    /// The collection that last found its entity: one not found is let go ([`SetStore::end`]).
    found: u64,
}

/// Every set's [`Uploaded`] of one world, by entity id. In the render cache, beside `kept`.
#[derive(Default)]
pub(super) struct SetStore {
    /// The world they were made from (`World::id`): a thread's cache serves any world it draws.
    world: Option<u64>,
    /// The tick the last collection ran at, less one: what changed since is news.
    since: u32,
    /// Collections so far, for [`Uploaded::found`].
    collection: u64,
    /// By the entity's id and the hand (mirrored or not).
    sets: rustc_hash::FxHashMap<(u32, bool), Half>,
}

impl SetStore {
    /// Readies the store for a collection of `world`: lets go of every set whose entity changed
    /// since the last collection, or of all of them for another world.
    pub(super) fn begin(&mut self, world: &World) {
        use gizmo_core::query::{Changed, Or};
        if self.world != Some(world.id()) {
            self.sets.clear();
            self.world = Some(world.id());
            self.since = 0;
        } else if !self.sets.is_empty() {
            let changed = world.query_since::<Entity, Or<
                Changed<MeshInstances>,
                Or<
                    Changed<Mesh>,
                    Or<Changed<GlobalTransform>, Or<Changed<Material>, Changed<MeshRenderer>>>,
                >,
            >>(self.since);
            for entity in changed.iter() {
                self.sets.remove(&(entity.id(), false));
                self.sets.remove(&(entity.id(), true));
            }
        }
        self.since = world.tick.wrapping_sub(1);
        self.collection += 1;
    }

    /// Lets go of the sets whose entity this collection did not find: despawned, or no longer a set.
    pub(super) fn end(&mut self) {
        let collection = self.collection;
        self.sets.retain(|_, set| set.found == collection);
    }

    /// `entity`'s set as it is uploaded, uploading it if it is not; or if it is `cast`, drawn into a
    /// shadow map, and has no runs for one. `base`: the entity's own instance, and whether its shaders
    /// read a compact set's copies.
    fn get_or_upload(
        &mut self,
        (renderer, culling): (&Renderer, Option<&Culling>),
        (entity, mirrored): (Entity, bool),
        of: (&Mesh, &GlobalTransform, &Material, &MeshInstances),
        base: (&InstanceRaw, bool),
        cast: bool,
    ) -> Option<&Uploaded> {
        let collection = self.collection;
        let made = || Half {
            entity,
            set: upload((renderer, culling), mirrored, of, base, cast),
            found: collection,
        };
        let half = match self.sets.entry((entity.id(), mirrored)) {
            std::collections::hash_map::Entry::Occupied(slot)
                if slot.get().entity == entity
                    && (!cast || slot.get().set.as_ref().is_none_or(|s| s.chunks.is_some())) =>
            {
                slot.into_mut()
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => {
                slot.insert(made());
                slot.into_mut()
            }
            std::collections::hash_map::Entry::Vacant(slot) => slot.insert(made()),
        };
        half.found = collection;
        half.set.as_ref()
    }

    /// The culling of every set whose impostors are culled: for the tests.
    #[cfg(all(test, not(gizmo_forward_only)))]
    pub(super) fn culls(&self) -> Vec<std::sync::Arc<Cull>> {
        self.sets
            .values()
            .filter_map(|half| half.set.as_ref()?.cull.clone())
            .collect()
    }

    /// Notes that this collection found `entity`, drawn or not, so that its set is kept.
    fn found(&mut self, entity: Entity) {
        let collection = self.collection;
        for mirrored in [false, true] {
            if let Some(half) = self.sets.get_mut(&(entity.id(), mirrored)) {
                if half.entity == entity {
                    half.found = collection;
                }
            }
        }
    }
}

/// How many copies a thread takes at a time.
const SOME: usize = 4096;

/// `make` of each of `0..count`, in order, shared among the threads where there are some, each taking a
/// `few` or more: a set of a few thousand copies is worked out by one.
pub(super) fn each<T: Send>(
    count: usize,
    few: usize,
    make: impl Fn(usize) -> T + Sync + Send,
) -> Vec<T> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use rayon::prelude::*;
        let each = (0..count).into_par_iter().with_min_len(few);
        each.map(make).collect()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = few;
        (0..count).map(make).collect()
    }
}

/// Whether the shaders that draw what is `routed` so read a compact set's copies (`gizmo::compact`);
/// for the others they are written out in full.
fn reads_compact(routed: &crate::renderer::routing::Routing) -> bool {
    let is_engines = routed.custom.is_none() && !routed.is_water && !routed.is_grid;
    crate::renderer::pipeline::READS_COMPACT && is_engines
}

/// The order copies are written in for the shadow maps, and the runs of it they draw.
type Runs = (Vec<u32>, Vec<ShadowChunk>);

/// The box around all of `count` copies, each in what `bounds` makes its own; and if they are `cast`,
/// their runs for the shadow maps.
fn around(
    count: usize,
    bounds: impl Fn(usize) -> Aabb + Sync + Send,
    cast: bool,
) -> (Aabb, Option<Runs>) {
    let all = |all: Aabb, one: &Aabb| all.merge(*one);
    if cast {
        let bounds = each(count, SOME, bounds);
        let order = spatial_order(&bounds);
        let ordered: Vec<Aabb> = order.iter().map(|&i| bounds[i as usize]).collect();
        let mut chunks = Vec::new();
        chunk(&ordered, 0, &mut chunks);
        let around = bounds.iter().fold(Aabb::empty(), all);
        return (around, Some((order, chunks)));
    }
    // (a few thousand at a time, so that no list of them is kept)
    let some = |part: usize| {
        let copies = part * SOME..((part + 1) * SOME).min(count);
        copies.fold(Aabb::empty(), |all, i| all.merge(bounds(i)))
    };
    let parts = each(count.div_ceil(SOME), 1, some);
    (parts.iter().fold(Aabb::empty(), all), None)
}

/// The copies of `all` whose own transform mirrors (`wanted`) or does not: all of them, borrowed,
/// where every one is of that hand, as nearly every set's are.
fn of_hand<T: Clone>(all: &[T], wanted: bool, mirrors: impl Fn(&T) -> bool) -> Cow<'_, [T]> {
    if all.iter().all(|copy| mirrors(copy) == wanted) {
        return Cow::Borrowed(all);
    }
    let some = all.iter().filter(|copy| mirrors(copy) == wanted);
    Cow::Owned(some.cloned().collect())
}

/// Works out the instances of one hand of an entity's set (`mirrored`: the copies the entity's
/// transform and their own mirror between them, or the others; `None` where there are none) — each
/// the entity's own (`base`, its material's values) at its
/// place and in its colour — and writes them to a buffer of their own; if the set is `cast`, in runs
/// for the shadow maps. A compact set's copies are written as they are, and beside them the one
/// instance that is the entity's own; and where its impostors are culled (`culling`), what culling
/// them takes.
fn upload(
    (renderer, culling): (&Renderer, Option<&Culling>),
    mirrored: bool,
    (mesh, trans, mat, set): (&Mesh, &GlobalTransform, &Material, &MeshInstances),
    (base, compact): (&InstanceRaw, bool),
    cast: bool,
) -> Option<Uploaded> {
    // A copy is of this hand when its own transform mirrors and the entity's does not, or the
    // other way round.
    let wanted = mirrored != (trans.matrix.determinant() < 0.0);
    // As `kept::prepare` places a mesh: the entity's matrix, then the mesh's centre offset.
    let centre = Mat4::from_translation(mesh.center_offset);
    let model = |transform: Mat4| trans.matrix * transform * centre;
    let written = |contents: &[u8]| {
        let label = Some("mesh_instances");
        let usage = wgpu::BufferUsages::STORAGE;
        renderer
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label,
                contents,
                usage,
            })
    };
    let group = |instances: &[InstanceRaw], copies: Option<&wgpu::Buffer>| {
        let instances = written(bytemuck::cast_slice(instances));
        let scene = &renderer.scene;
        scene.instance_group(&renderer.device, &instances, copies, "mesh_instances_group")
    };
    let (count, group, aabb, runs, cull) = match set.compact_instances().filter(|_| compact) {
        Some(copies) => {
            let copies = of_hand(copies, wanted, |copy| {
                let scale = copy.scale();
                scale.x * scale.y * scale.z < 0.0
            });
            if copies.is_empty() {
                return None;
            }
            let bounds = |i: usize| mesh.bounds.transform(&model(copies[i].transform()));
            let (aabb, runs) = around(copies.len(), bounds, cast);
            let order = runs.as_ref().map(|(order, _)| order);
            let is_centred = mesh.center_offset == Vec3::ZERO;
            let buffer = if is_centred && order.is_none() && copies.len() > 1 {
                written(bytemuck::cast_slice(&copies))
            } else {
                let mut all = each(copies.len(), SOME, |slot| {
                    let copy = copies[order.map_or(slot, |order| order[slot] as usize)];
                    match is_centred {
                        true => copy,
                        false => copy.at(copy.transform().transform_point3(mesh.center_offset)),
                    }
                });
                // One that is not drawn: where there are two, the shaders know them for a set's.
                all.push(bytemuck::Zeroable::zeroed());
                written(bytemuck::cast_slice(&all))
            };
            let own = InstanceRaw {
                model: trans.matrix.to_cols_array_2d(),
                ..*base
            };
            let own = written(bytemuck::cast_slice(&[own]));
            let scene = &renderer.scene;
            let group = scene.instance_group(
                &renderer.device,
                &own,
                Some(&buffer),
                "mesh_instances_group",
            );
            let culled = set.impostor().filter(|_| set.occlusion_culling());
            let cull = cull(culling, renderer, (&own, &buffer), copies.len(), culled);
            (copies.len(), group, aabb, runs, cull)
        }
        None => {
            let copies = set.instances();
            let copies = of_hand(&copies, wanted, |copy| copy.transform.determinant() < 0.0);
            if copies.is_empty() {
                return None;
            }
            let bounds = |i: usize| mesh.bounds.transform(&model(copies[i].transform));
            let (aabb, runs) = around(copies.len(), bounds, cast);
            let order = runs.as_ref().map(|(order, _)| order);
            let instances = each(copies.len(), SOME, |slot| {
                let copy: &MeshInstance = &copies[order.map_or(slot, |order| order[slot] as usize)];
                InstanceRaw {
                    model: model(copy.transform).to_cols_array_2d(),
                    albedo_color: (mat.albedo * copy.color).to_array(),
                    ..*base
                }
            });
            (copies.len(), group(&instances, None), aabb, runs, None)
        }
    };
    Some(Uploaded {
        group: std::sync::Arc::new(group),
        count: count as u32,
        aabb,
        chunks: runs.map(|(_, chunks)| chunks),
        cull,
    })
}

/// What culling a compact set's `count` copies takes, `own` its instance and `copies` theirs: where
/// they are drawn as an `impostor` culled where it is hidden (`MeshInstances::with_occlusion_culling`),
/// there are two or more, and impostors are culled.
#[cfg(not(gizmo_forward_only))]
fn cull(
    culling: Option<&Culling>,
    renderer: &Renderer,
    buffers: (&wgpu::Buffer, &wgpu::Buffer),
    count: usize,
    impostor: Option<crate::renderer::components::Impostor>,
) -> Option<std::sync::Arc<Cull>> {
    let (culling, impostor) = (culling?, impostor?);
    let count = u32::try_from(count).ok().filter(|&count| count >= 2)?;
    let cylinder = impostor == crate::renderer::components::Impostor::Cylinder;
    let cull = culling.set(&renderer.device, &renderer.scene, buffers, count, cylinder);
    Some(std::sync::Arc::new(cull))
}

#[cfg(gizmo_forward_only)]
fn cull(
    _: Option<&Culling>,
    _: &Renderer,
    _: (&wgpu::Buffer, &wgpu::Buffer),
    _: usize,
    _: Option<crate::renderer::components::Impostor>,
) -> Option<std::sync::Arc<Cull>> {
    None
}

impl Walk<'_> {
    /// Every set in `world`: uploaded when it is not, and the draw items of the ones this view
    /// draws. `shadows_drawn`: whether the frame draws a shadow map, which a caster's runs are for.
    pub(super) fn sets(
        &mut self,
        world: &World,
        cache: &mut RenderCache,
        renderer: &mut Renderer,
        shadows_drawn: bool,
    ) -> Vec<DrawItem> {
        let mut items = Vec::new();
        #[cfg(not(gizmo_forward_only))]
        let culls = renderer.impostor_culling().is_some();
        let q = world.query::<(
            Entity,
            &Mesh,
            &GlobalTransform,
            &Material,
            &MeshRenderer,
            &MeshInstances,
            Option<&gizmo_core::pool::Pooled>,
            Option<&crate::core::component::EditorOnly>,
        )>();
        for (e, mesh, trans, mat, mesh_renderer, set, pooled, editor_only) in q.iter() {
            cache.sets.found(e);
            if set.is_empty()
                || pooled.is_some()
                || (editor_only.is_some() && !self.furniture)
                || (self.hidden_any && self.hidden.contains(&e))
                || self.switched_off(e)
            {
                continue;
            }
            let mut prepared = kept::prepare(mesh, trans, mat, mesh_renderer, None, self.cam_pos);
            let routing = prepared.routing;
            // A backdrop's and a sky's instances follow the camera, which instances written once
            // cannot.
            if routing.is_backdrop || routing.is_skybox || (self.hides_grid && routing.is_grid) {
                continue;
            }
            let cast = shadows_drawn && mesh_renderer.shadows.casts();
            let of = (mesh, trans, mat, set);
            let own = prepared.instance;
            let base = (&own, reads_compact(&routing));
            // Its two hands (`Half`), each a draw of its own: nearly always one.
            for mirrored in [false, true] {
                #[cfg(not(gizmo_forward_only))]
                let culling = renderer.impostor_cull.as_ref().filter(|_| culls);
                #[cfg(gizmo_forward_only)]
                let culling: Option<&Culling> = None;
                let Some(uploaded) =
                    cache
                        .sets
                        .get_or_upload((renderer, culling), (e, mirrored), of, base, cast)
                else {
                    continue;
                };
                let (group, count, cull) = (
                    uploaded.group.clone(),
                    uploaded.count,
                    uploaded.cull.clone(),
                );
                let chunks = uploaded.chunks.clone().filter(|_| cast).unwrap_or_default();
                // Seen as one thing, the box around all of its instances.
                prepared.aabb = uploaded.aabb;
                prepared.centre = Vec3::from(uploaded.aabb.center());
                prepared.radius = uploaded.aabb.half_extents().length();
                let camera = match self.seen(&prepared, false) {
                    Seen::Culled => continue,
                    Seen::Occluded => {
                        self.occluded_objects += 1;
                        continue;
                    }
                    Seen::Drawn { camera, occluded } => {
                        if occluded {
                            self.occluded_objects += 1;
                        }
                        camera
                    }
                };
                // The mirrored hand is drawn from the mesh's triangles wound back, as `process_mesh`
                // draws a mirrored instance.
                prepared.mirrored = mirrored;
                prepared.ranges = kept::ranges(mesh, mirrored, mesh_renderer.sway > 0.0);
                let reversed = prepared.reversed(renderer, 0, mesh.ibuf.is_some());
                let (ibuf, index_format) = match &reversed {
                    Some(reversed) => (Some(reversed), wgpu::IndexFormat::Uint32),
                    None => (mesh.ibuf.as_ref(), mesh.index_format),
                };
                let (key, wire) = self.batch_key(
                    renderer,
                    KeyOf {
                        e,
                        vbuf: &mesh.vbuf,
                        ibuf,
                        range: prepared.ranges[0],
                        coarser: false,
                        closed: mesh.closed,
                        mat,
                        mesh_renderer,
                        routing,
                        skeleton: None,
                        fades: false,
                        mirror: None,
                    },
                );
                let sort_depth = if key.is_transparent {
                    prepared.centre.distance(self.cam_pos)
                } else {
                    0.0
                };
                let batch = BatchData {
                    vbuf: mesh.vbuf.clone(),
                    compact: mesh.compact,
                    ibuf: ibuf.cloned(),
                    index_format,
                    bind_group: mat.bind_group.clone(),
                    skeleton_bind_group: None,
                    wire,
                    // After the batches of objects routed as it is: it shares nothing else with them.
                    order: route_order(&key) | (u128::MAX >> 12),
                    key,
                    serial: 0,
                    camera: (0, 0),
                    shadow: (0, 0),
                    idle: 0,
                };
                let mut item = draw_item(
                    &batch,
                    std::sync::Arc::from(Vec::new()),
                    (0, if camera { count } else { 0 }),
                    chunks,
                    sort_depth,
                    #[cfg(gizmo_forward_only)]
                    prepared.aabb,
                );
                item.set = Some(SetDraw {
                    group,
                    count,
                    range: prepared.ranges[0],
                    // Cut, it is its mesh, which the cut's cap is drawn on.
                    impostor: set
                        .impostor()
                        .filter(|_| mesh_renderer.clip_above.is_none()),
                    cull,
                });
                items.push(item);
            }
        }
        items
    }
}
