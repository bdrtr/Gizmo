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
use crate::renderer::components::{MeshInstance, MeshInstances};
use crate::renderer::gpu_types::InstanceRaw;
use gizmo_physics_core::components::GlobalTransform;
use gizmo_renderer::shadow_culling::{chunk, spatial_order, ShadowChunk};
use wgpu::util::DeviceExt;

/// A set's instances on the GPU, and what is worked out of them apart from the view.
struct Uploaded {
    /// Whose: an id is taken again by a later entity, with another generation.
    entity: Entity,
    /// Its instances, in the view's instance layout.
    group: std::sync::Arc<wgpu::BindGroup>,
    count: u32,
    /// The box around every instance, in the world: what the set is culled by.
    aabb: crate::math::Aabb,
    /// Its instances' runs for the shadow maps, numbered in its own buffer: none while nothing drew
    /// one of it, and its instances are in their own order.
    chunks: Option<Vec<ShadowChunk>>,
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
    sets: rustc_hash::FxHashMap<u32, Uploaded>,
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
                self.sets.remove(&entity.id());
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
    /// shadow map, and has no runs for one.
    fn get_or_upload(
        &mut self,
        renderer: &Renderer,
        entity: Entity,
        of: (&Mesh, &GlobalTransform, &Material, &MeshInstances),
        base: &InstanceRaw,
        cast: bool,
    ) -> &mut Uploaded {
        let collection = self.collection;
        let set = match self.sets.entry(entity.id()) {
            std::collections::hash_map::Entry::Occupied(slot)
                if slot.get().entity == entity && (!cast || slot.get().chunks.is_some()) =>
            {
                slot.into_mut()
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => {
                slot.insert(upload(renderer, entity, of, base, cast));
                slot.into_mut()
            }
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(upload(renderer, entity, of, base, cast))
            }
        };
        set.found = collection;
        set
    }

    /// Notes that this collection found `entity`, drawn or not, so that its set is kept.
    fn found(&mut self, entity: Entity) {
        let collection = self.collection;
        if let Some(set) = self.sets.get_mut(&entity.id()) {
            if set.entity == entity {
                set.found = collection;
            }
        }
    }
}

/// `make` of each of `0..count`, in order, shared among the threads where there are some: a set of a
/// few thousand copies is worked out by one.
fn each<T: Send>(count: usize, make: impl Fn(usize) -> T + Sync + Send) -> Vec<T> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use rayon::prelude::*;
        let each = (0..count).into_par_iter().with_min_len(4096);
        each.map(make).collect()
    }
    #[cfg(target_arch = "wasm32")]
    (0..count).map(make).collect()
}

/// Works out `entity`'s instances — each the entity's own (`base`, its material's values) at its
/// place and in its colour — and writes them to a buffer of their own; if the set is `cast`, in runs
/// for the shadow maps.
fn upload(
    renderer: &Renderer,
    entity: Entity,
    (mesh, trans, mat, set): (&Mesh, &GlobalTransform, &Material, &MeshInstances),
    base: &InstanceRaw,
    cast: bool,
) -> Uploaded {
    // As `kept::prepare` places a mesh: the entity's matrix, then the mesh's centre offset.
    let centre = Mat4::from_translation(mesh.center_offset);
    let copies = set.instances();
    let model = |copy: &MeshInstance| trans.matrix * copy.transform * centre;

    let bounds = each(copies.len(), |i| mesh.bounds.transform(&model(&copies[i])));
    let aabb = bounds
        .iter()
        .fold(crate::math::Aabb::empty(), |all, b| all.merge(*b));
    let order = cast.then(|| spatial_order(&bounds));
    let chunks = order.as_ref().map(|order| {
        let bounds: Vec<_> = order.iter().map(|&i| bounds[i as usize]).collect();
        let mut chunks = Vec::new();
        chunk(&bounds, 0, &mut chunks);
        chunks
    });

    let instances = each(copies.len(), |slot| {
        let copy = &copies[order.as_ref().map_or(slot, |order| order[slot] as usize)];
        InstanceRaw {
            model: model(copy).to_cols_array_2d(),
            albedo_color: (mat.albedo * copy.color).to_array(),
            ..*base
        }
    });
    let buffer = renderer
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mesh_instances"),
            contents: bytemuck::cast_slice(&instances),
            usage: wgpu::BufferUsages::STORAGE,
        });
    let group = renderer
        .device
        .create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mesh_instances_group"),
            layout: &renderer.scene.instance_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
    Uploaded {
        entity,
        group: std::sync::Arc::new(group),
        count: copies.len() as u32,
        aabb,
        chunks,
        found: 0,
    }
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
            let uploaded = cache
                .sets
                .get_or_upload(renderer, e, of, &prepared.instance, cast);
            let (group, count) = (uploaded.group.clone(), uploaded.count);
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
            let (key, wire) = self.batch_key(
                renderer,
                KeyOf {
                    e,
                    vbuf: &mesh.vbuf,
                    ibuf: mesh.ibuf.as_ref(),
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
                ibuf: mesh.ibuf.clone(),
                index_format: mesh.index_format,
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
            });
            items.push(item);
        }
        items
    }
}
