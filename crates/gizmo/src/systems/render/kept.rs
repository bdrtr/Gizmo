//! What the draw collection keeps of each object from one collection to the next.
//!
//! `collect_draw_items` used to work everything out about every object, every collection: its
//! world matrix and box, its instance data, its batch key and the batch that key names. In a city
//! that does not move it is the same answer for every object, every frame, and getting it meant
//! reading the object's `Mesh`, `Material`, `GlobalTransform` and `MeshRenderer` — a few hundred
//! bytes each, apart from one another. Sampled in `nfsu2-gizmo`'s city (14 600 objects, 11 495 of
//! them drawn), those reads, the box transform, the visibility test and the key comparison were
//! nearly all of the collection's 11.4 ms on the integrated GPU, whose CPU shares its memory with
//! the GPU drawing the last frame; the same code took 3.5 ms beside a discrete one (2026-11-18).
//!
//! What does not depend on the view is now [`Prepared`] once and [`Kept`] per entity, and worked out
//! again only when something it was made from changed: the entity's `Mesh`, `GlobalTransform`,
//! `Material`, `MeshRenderer` or `PlanarReflection`, written since the last collection
//! (`World::query_since`). [`KeptScene::begin`] drops those entities' entries before the walk, so an
//! entry the walk finds was made from what the entity holds now, and an entity without one goes
//! the whole way, as every entity did before, and leaves one behind. What depends on the view —
//! culling, the detail level, the views that skip mirrors or the sky, `IsHidden` — is still
//! decided every collection, from the kept box and flags. Not kept: a skinned object (its skeleton
//! is posed for its drawn size), an object in a `LodGroup`'s crossfade (outside one its level is kept,
//! with the distances it holds for: [`Span`]), a
//! backdrop (its box follows the camera), and nothing at all on a frame that draws wireframes, whose
//! line colour is part of a batch's key and is worked out per object.

use super::batching::MeshRange;
use crate::math::{Mat4, Vec3};
use crate::renderer::components::{
    CoarserLevel, Material, MaterialType, Mesh, MeshRenderer, ShadowCasting,
};
use gizmo_core::Entity;
use gizmo_physics_core::components::GlobalTransform;
use std::sync::Arc;

/// Everything about one drawn (entity, mesh) that does not depend on the view.
#[derive(Clone, Copy)]
pub(super) struct Prepared {
    /// Which passes and pipelines the material goes to (`gizmo_renderer::routing`).
    pub(super) routing: crate::renderer::routing::Routing,
    /// The box it is drawn in, in the world.
    pub(super) aabb: crate::math::Aabb,
    /// The centre of its mesh's box in the world, and the box's radius scaled by the largest axis:
    /// what the detail level and a skeleton's drawn size are measured with.
    pub(super) centre: Vec3,
    pub(super) radius: f32,
    /// The detail level's distance bias (`MeshRenderer::lod_bias`).
    pub(super) lod_bias: f32,
    /// Whether the mesh has a second detail level (`Mesh::lod_vbufs`).
    pub(super) has_lod1: bool,
    /// What `classify_visibility_world` asks of the material.
    pub(super) material_type: MaterialType,
    pub(super) material_transparent: bool,
    pub(super) alpha: f32,
    /// `MeshRenderer::shadows.casts()`.
    pub(super) casts: bool,
    /// What each detail level draws of the batch's buffers: the mesh, then its second level.
    pub(super) ranges: [MeshRange; 2],
    /// Whether the transform mirrors the mesh (a negative determinant): its triangles reach the
    /// screen wound the other way, so each level is drawn from the same triangles wound back —
    /// `ranges` are those — and a level with no indices of its own through the arena's
    /// (`reversed`).
    pub(super) mirrored: bool,
    /// The instance as uploaded.
    pub(super) instance: crate::renderer::gpu_types::InstanceRaw,
}

/// What a mesh, its material and its `MeshRenderer` say of a thing, wherever it stands: what `collect_draw_items`'
/// walk reads of those components.
#[derive(Clone, Copy)]
pub(super) struct Shape {
    pub(super) routing: crate::renderer::routing::Routing,
    /// The mesh's box, its centre and its radius, and the mesh's own offset (`Mesh::center_offset`).
    bounds: crate::math::Aabb,
    centre: Vec3,
    radius: f32,
    offset: Vec3,
    /// How far the wind can carry it.
    reach: f32,
    /// The material's type, and what it is taken as.
    authored: MaterialType,
    material_type: MaterialType,
    material_transparent: bool,
    alpha: f32,
    casts: bool,
    lod_bias: f32,
    has_lod1: bool,
    /// [`Prepared::ranges`] where the transform does not mirror it.
    pub(super) ranges: [MeshRange; 2],
    /// The instance, but for where it stands.
    pub(super) instance: crate::renderer::gpu_types::InstanceRaw,
}

impl Shape {
    pub(super) fn of(mesh: &Mesh, mat: &Material, mesh_renderer: &MeshRenderer) -> Self {
        // An unlit object casts nothing by its material's say. One that is there for its shadow alone
        // (`ShadowCasting::Only`) is never drawn, so what its material would look like is no matter: it
        // goes with the lit ones, which cast.
        let material_type = match (mat.material_type, mesh_renderer.shadows) {
            (MaterialType::Unlit, ShadowCasting::Only) => MaterialType::Pbr,
            (of, _) => of,
        };
        let routing = crate::renderer::routing::route(material_type);
        let local_cx = (mesh.bounds.min.x + mesh.bounds.max.x) * 0.5;
        let local_cy = (mesh.bounds.min.y + mesh.bounds.max.y) * 0.5;
        let local_cz = (mesh.bounds.min.z + mesh.bounds.max.z) * 0.5;
        let hx = (mesh.bounds.max.x - mesh.bounds.min.x) * 0.5;
        let hy = (mesh.bounds.max.y - mesh.bounds.min.y) * 0.5;
        let hz = (mesh.bounds.max.z - mesh.bounds.min.z) * 0.5;
        let instance = crate::renderer::gpu_types::InstanceRaw::new(
            [[0.0; 4]; 4],
            [mat.albedo.x, mat.albedo.y, mat.albedo.z, mat.albedo.w],
            mat.roughness,
            mat.metallic,
            routing.instance_flag,
            mat.anisotropy,
            mat.clear_coat,
            mat.subsurface,
            // The two `Material` lighting knobs. Zero unless the material sets them, and the shader's
            // `(lit + ambient) * base + emissive` then collapses to exactly the multiply chain it was
            // before they existed.
            mat.ambient.to_array(),
            mat.emissive.to_array(),
        )
        // The cut-out threshold rides in `ambient.w`, which was padding. Zero unless the material
        // asks, and zero is what every shader already reads there.
        .with_alpha_cutoff(mat.alpha_cutoff)
        .with_reflectance(mat.reflectance)
        .with_lit_extras_of(mat)
        .with_texture_of(mat)
        .with_shadow_receiving(mesh_renderer.receives_shadows)
        .with_clip(mesh_renderer.clip_above)
        .with_sway(mesh_renderer.sway)
        .with_fog_of_war(mesh_renderer.fog_of_war);
        Self {
            routing,
            bounds: mesh.bounds,
            centre: Vec3::new(local_cx, local_cy, local_cz),
            radius: (hx * hx + hy * hy + hz * hz).sqrt(),
            offset: mesh.center_offset,
            reach: match mesh_renderer.sway > 0.0 {
                true => crate::renderer::Wind::reach(mesh_renderer.sway),
                false => 0.0,
            },
            authored: mat.material_type,
            material_type,
            material_transparent: mat.is_transparent,
            alpha: mat.albedo.w,
            casts: mesh_renderer.shadows.casts(),
            lod_bias: mesh_renderer.lod_bias,
            has_lod1: !mesh.lod_vbufs.is_empty(),
            ranges: ranges(mesh, false, mesh_renderer.sway > 0.0),
            instance,
        }
    }

    /// The matrix uploaded, which is not always what was authored: a PLACED backdrop rides the same
    /// pipeline as a locked one, and that pipeline adds the camera position in the vertex shader.
    /// `instance_model` takes it back out so the two cancel and the geometry lands where the level put
    /// it. Identity for everything else. See `renderer::backdrop`.
    fn upload_model(&self, model: &Mat4, cam_pos: Vec3) -> Mat4 {
        crate::renderer::backdrop::instance_model(self.authored, model, cam_pos)
    }

    fn model(&self, trans: &GlobalTransform) -> Mat4 {
        trans.matrix * Mat4::from_translation(self.offset)
    }

    /// One on `trans`. Of one the transform mirrors, `ranges` are still the mesh's own.
    #[inline]
    pub(super) fn at(&self, trans: &GlobalTransform, cam_pos: Vec3) -> Prepared {
        let model = self.model(trans);
        // Where this mesh is actually DRAWN. The same matrix for everything except a camera-locked
        // backdrop, whose vertex shader adds the camera position itself (`backdrop.wgsl`) — so its
        // authored transform is not where the triangles end up, and culling or LOD-ing against it
        // reasons about the wrong place. The INSTANCE keeps the authored matrix: hand the shader
        // this one and it adds the camera position twice.
        let drawn_model =
            crate::renderer::backdrop::camera_locked_model(self.authored, &model, cam_pos);
        let sx = drawn_model.x_axis.truncate().length();
        let sy = drawn_model.y_axis.truncate().length();
        let sz = drawn_model.z_axis.truncate().length();
        // ONE `Aabb::transform` for every decision about this object: culling, the shadow maps, the
        // scene's extent. Widened by as far as the wind can carry it, if it sways.
        let aabb = self.bounds.transform(&drawn_model);
        let aabb = match self.reach > 0.0 {
            true => aabb.expand(self.reach),
            false => aabb,
        };
        let upload_model = self.upload_model(&model, cam_pos);
        let mut instance = self.instance;
        instance.model = upload_model.to_cols_array_2d();
        Prepared {
            routing: self.routing,
            aabb,
            centre: drawn_model.transform_point3(self.centre),
            radius: self.radius * sx.max(sy).max(sz),
            lod_bias: self.lod_bias,
            has_lod1: self.has_lod1,
            material_type: self.material_type,
            material_transparent: self.material_transparent,
            alpha: self.alpha,
            casts: self.casts,
            ranges: self.ranges,
            // Whether the transform mirrors the mesh, and so which winding of its triangles is drawn.
            mirrored: upload_model.determinant() < 0.0,
            instance,
        }
    }

    /// Whether nothing tells the two apart.
    pub(super) fn same(&self, other: &Self) -> bool {
        let of = |s: &Self| {
            (
                (s.routing, s.bounds, s.centre, s.radius, s.offset, s.reach),
                (s.authored, s.material_type, s.material_transparent, s.alpha),
                (s.casts, s.lod_bias, s.has_lod1, s.ranges),
            )
        };
        of(self) == of(other)
            && bytemuck::bytes_of(&self.instance) == bytemuck::bytes_of(&other.instance)
    }

    /// What is likeliest to, for a hash.
    pub(super) fn digest(&self, into: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        into.write(bytemuck::bytes_of(&self.instance));
        self.ranges.hash(into);
        self.radius.to_bits().hash(into);
    }
}

/// Works out what `mesh` on `trans` with `mat` draws, apart from the view: the part of
/// `collect_draw_items`' walk that reads the components. `cam_pos` is its one input that changes
/// without the components changing — a backdrop's box and model follow the camera — which is why a
/// backdrop is never kept. A crossfading `LodGroup` level's fade is not in it either: the walk adds
/// it to the instance (`InstanceRaw::with_lod_fade`, which writes only the cut-out's slot, after
/// everything here), and such a level is never kept.
pub(super) fn prepare(
    mesh: &Mesh,
    trans: &GlobalTransform,
    mat: &Material,
    mesh_renderer: &MeshRenderer,
    reflection: Option<&crate::renderer::components::PlanarReflection>,
    cam_pos: Vec3,
) -> Prepared {
    let mut prepared = Shape::of(mesh, mat, mesh_renderer).at(trans, cam_pos);
    if prepared.mirrored {
        prepared.ranges = ranges(mesh, true, mesh_renderer.sway > 0.0);
    }
    // How much a mirror reflects, for its shader alone: no other pipeline draws this batch while it
    // has a capture, and the plain one ignores `ambient`.
    if let Some(reflection) = reflection {
        prepared.instance.ambient[0] = reflection.reflectance;
    }
    prepared
}

/// The coarser lists of its triangles (`Mesh::coarser`) a thing may be drawn by: none where its vertices are
/// moved as they are drawn — waves over a flat grid, the wind, a game's own vertex stage. What was left out
/// for lying on the plane of its neighbours would have been the crest of a wave.
pub(super) fn levels<'m>(
    mesh: &'m Mesh,
    material: &Material,
    mesh_renderer: &MeshRenderer,
) -> Option<&'m Arc<[CoarserLevel]>> {
    let moved = mesh_renderer.sway > 0.0
        || matches!(
            material.material_type,
            MaterialType::Water | MaterialType::Custom(_)
        );
    (!moved).then_some(&mesh.coarser)
}

/// What each detail level of `mesh` draws of the buffers it is in — the mesh, then its second level
/// — for an instance whose transform mirrors it (`mirrored`: a negative determinant) or does not:
/// 0 onwards for a mesh with buffers of its own, its place in a shared one for a mesh made in a
/// `MeshArena`. The second level is a flattened triangle list (`Mesh::new` unpacks meshopt's
/// output), drawn without the mesh's indices.
///
/// A transform that mirrors the mesh hands the rasteriser every triangle wound the other way: its
/// front faces would be the ones culled, and `front_facing` the wrong way round for a double-sided
/// surface's normal. Such an instance is drawn from the same triangles wound back: an indexed
/// mesh's second copy of its indices (`Mesh::mirrored_indices`), and a triangle list through the
/// arena's reversed indices (`Prepared::reversed`), from its first vertex.
///
/// `sways`: the wind moves a vertex along its normal, which the shadow maps' indices do not keep
/// (`Mesh::shadow_first_index`), so such an instance casts by the mesh's own.
pub(super) fn ranges(mesh: &Mesh, mirrored: bool, sways: bool) -> [MeshRange; 2] {
    let flat = |first: u32, count: u32| match mirrored {
        false => MeshRange {
            first,
            count,
            base_vertex: 0,
            shadow_first: first,
        },
        true => MeshRange {
            first: 0,
            count,
            base_vertex: first as i32,
            shadow_first: 0,
        },
    };
    let full = match mesh.ibuf {
        Some(_) => {
            let first = match mirrored {
                false => mesh.first_index,
                true => mesh.mirrored_indices(),
            };
            MeshRange {
                first,
                count: mesh.index_count,
                base_vertex: mesh.first_vertex as i32,
                shadow_first: mesh
                    .shadow_first_index
                    .filter(|_| !mirrored && !sways)
                    .unwrap_or(first),
            }
        }
        None => flat(mesh.first_vertex, mesh.vertex_count),
    };
    let lod1 = if mesh.lod_vbufs.is_empty() {
        MeshRange::default()
    } else {
        flat(
            mesh.lod_first_vertices.first().copied().unwrap_or(0),
            mesh.lod_vertex_counts[0],
        )
    };
    [full, lod1]
}

impl Prepared {
    /// What `level` of its mesh's coarser lists draws, wound as the transform needs it.
    pub(super) fn range_of(&self, level: &CoarserLevel) -> MeshRange {
        let first = match self.mirrored {
            false => level.first_index,
            true => level.mirrored_index,
        };
        MeshRange {
            first,
            count: level.index_count,
            base_vertex: self.ranges[0].base_vertex,
            shadow_first: first,
        }
    }

    /// The index buffer a level with no indices of its own is drawn through when the transform
    /// mirrors the mesh (`MeshArena::reversed_triangles`): `indexed` says whether the level has
    /// its own. `None` for an instance that is not mirrored, and for a level that is indexed.
    pub(super) fn reversed(
        &self,
        renderer: &crate::renderer::Renderer,
        lod: usize,
        indexed: bool,
    ) -> Option<std::sync::Arc<wgpu::Buffer>> {
        (self.mirrored && !indexed).then(|| {
            renderer
                .mesh_arena
                .reversed_triangles(self.ranges[lod].count)
        })
    }

    /// Which detail level the view draws: the second, when the mesh has one and its box is more
    /// than fifteen of its radii away (scaled by the object's bias) — a 2 m object switches at 30 m.
    pub(super) fn lod_for(&self, cam_pos: Vec3) -> usize {
        let distance = crate::renderer::components::effective_lod_distance(
            (self.centre - cam_pos).length(),
            self.lod_bias,
        );
        usize::from(self.has_lod1 && distance > self.radius * 15.0)
    }
}

/// One entity's [`Prepared`], with the batch each of its detail levels went to.
#[derive(Clone)]
pub(super) struct Kept {
    /// Whose: an id is taken again by a later entity, with another generation.
    pub(super) entity: Entity,
    /// Whether it had a `PlanarReflection` when it was prepared. Taking the component off writes
    /// nothing `Changed` can see, so it is compared instead.
    pub(super) mirror: bool,
    /// Of an object with a `LodGroup`: the distances over which the level this was prepared from is the
    /// one drawn, whole.
    pub(super) span: Option<Span>,
    /// Per detail level, the batch slot it went to and that batch's serial: a batch let go and its
    /// slot given to another fails the check, and the object goes the whole way again.
    pub(super) slots: [Option<(u32, u64)>; 2],
    /// Its mesh's coarser index lists (`Mesh::coarser`), and which of them the first slot is the batch of
    /// ([`CoarserLevel::first_index`]; `None`, the mesh's own): each is a batch of its own, so an instance
    /// that moves on to another goes the whole way once.
    pub(super) coarser: Arc<[CoarserLevel]>,
    pub(super) level: Option<u32>,
    pub(super) prepared: Prepared,
}

/// The distances of the camera from `at`, beyond `from` and up to `to`, where a `LodGroup` draws one
/// level and no crossfade.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Span {
    pub(super) at: Vec3,
    pub(super) from: f32,
    pub(super) to: f32,
}

impl Span {
    fn holds(&self, cam_pos: Vec3) -> bool {
        let distance = cam_pos.distance(self.at);
        distance > self.from && distance <= self.to
    }
}

/// Every kept entry of one world, by entity id.
#[derive(Default)]
pub(super) struct KeptScene {
    /// The world they were made from (`World::id`): a thread's cache serves any world it draws.
    world: Option<u64>,
    /// The tick the last collection ran at, less one: what changed since is news.
    since: u32,
    /// `Renderer::shading_mode` when they were made: it picks the forward-only path's pipelines,
    /// and with them batch keys.
    shading_mode: u32,
    entries: Vec<Option<Kept>>,
}

impl KeptScene {
    /// Readies the entries for a collection of `world`: drops every one whose entity's components
    /// changed since the last collection, or all of them when the world or the shading mode is not
    /// the one they were made for. `usable` false — a frame drawing wireframes — drops them all and
    /// keeps none; the answer is whether the walk may use and leave entries.
    pub(super) fn begin(
        &mut self,
        world: &gizmo_core::World,
        shading_mode: u32,
        usable: bool,
    ) -> bool {
        use gizmo_core::query::{Changed, Or};
        if !usable || self.world != Some(world.id()) || self.shading_mode != shading_mode {
            self.entries.clear();
            self.since = 0;
            self.world = usable.then(|| world.id());
            self.shading_mode = shading_mode;
            if !usable {
                return false;
            }
        }
        if !self.entries.is_empty() {
            let changed = world.query_since::<Entity, Or<
                Changed<Mesh>,
                Or<
                    Changed<GlobalTransform>,
                    Or<
                        Changed<Material>,
                        Or<
                            Changed<MeshRenderer>,
                            Or<
                                Changed<crate::renderer::components::PlanarReflection>,
                                Changed<crate::renderer::components::LodGroup>,
                            >,
                        >,
                    >,
                >,
            >>(self.since);
            for entity in changed.iter() {
                if let Some(entry) = self.entries.get_mut(entity.id() as usize) {
                    *entry = None;
                }
            }
        }
        self.since = world.tick.wrapping_sub(1);
        true
    }

    /// `entity`'s entry, if it has one made from what it holds now — `mirror`: whether it has a
    /// `PlanarReflection` now; `group`: whether it has a `LodGroup`, whose level from `cam_pos` has to be
    /// the one the entry was made from.
    #[inline]
    pub(super) fn get(
        &self,
        entity: Entity,
        mirror: bool,
        group: bool,
        cam_pos: Vec3,
    ) -> Option<&Kept> {
        self.entries
            .get(entity.id() as usize)
            .and_then(Option::as_ref)
            .filter(|kept| kept.entity == entity && kept.mirror == mirror)
            .filter(|kept| kept.span.is_some() == group)
            .filter(|kept| kept.span.is_none_or(|span| span.holds(cam_pos)))
    }

    /// Leaves `prepared` as `entity`'s entry, keeping the batches its levels went to if the entry it
    /// replaces is this entity's and was made from the same components.
    pub(super) fn store(
        &mut self,
        entity: Entity,
        mirror: bool,
        span: Option<Span>,
        prepared: &Prepared,
        coarser: Arc<[CoarserLevel]>,
    ) {
        let id = entity.id() as usize;
        if self.entries.len() <= id {
            self.entries.resize(id + 1, None);
        }
        let (slots, level) = self.entries[id]
            .as_ref()
            .filter(|kept| kept.entity == entity && kept.mirror == mirror && kept.span == span)
            .map_or(([None; 2], None), |kept| (kept.slots, kept.level));
        self.entries[id] = Some(Kept {
            entity,
            mirror,
            span,
            slots,
            coarser,
            level,
            prepared: *prepared,
        });
    }

    /// Notes that `entity`'s detail level `lod` went to the batch in `slot`, of `serial`: the first one,
    /// drawn by the coarser list `level`.
    pub(super) fn note_slot(
        &mut self,
        entity: Entity,
        lod: usize,
        level: Option<u32>,
        slot: u32,
        serial: u64,
    ) {
        if let Some(Some(kept)) = self.entries.get_mut(entity.id() as usize) {
            if kept.entity == entity {
                kept.slots[lod] = Some((slot, serial));
                if lod == 0 {
                    kept.level = level;
                }
            }
        }
    }
}
