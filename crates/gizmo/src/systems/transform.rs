use gizmo_core::Entity;

/// Propagates the transform hierarchy: every entity's `GlobalTransform` is rebuilt from its
/// local `Transform` and its parents', so a child follows what it is attached to.
pub struct TransformSyncSystem;

impl gizmo_core::system::System for TransformSyncSystem {
    fn access_info(&self) -> gizmo_core::system::AccessInfo {
        let mut info = gizmo_core::system::AccessInfo::new();
        // Since we borrow components, we can mark it as exclusive to be safe, or specify component access.
        // For simplicity and safety during hierarchy traversal, we'll make it exclusive.
        info.is_exclusive = true;
        info
    }

    #[tracing::instrument(skip_all, level = "trace", name = "transform_sync")]
    fn run(&mut self, world: &gizmo_core::world::World, _dt: f32) {
        // SAFETY: scheduled system; the scheduler guarantees no other system mutably
        // aliases Transform while this runs (see `World::query_unchecked`).
        {
            // SAFETY: see the note above — scheduled system, no other system aliases Transform.
            let mut transforms =
                unsafe { world.query_unchecked::<&mut gizmo_physics_core::Transform>() };
            // Rebuilt only where it moved, and written WITHOUT a change mark: `local_matrix` is a
            // cache derived from the fields, not a change of its own. Writing it through the
            // change-tracked path marked every `Transform` in the world changed every frame,
            // moving or not — the same mistake `set_global_matrix` below was written to undo for
            // `GlobalTransform` — and on a static scene of 60 000 entities it was most of this
            // pass's cost (measured 2026-11-03).
            // By every core: a row is its own.
            transforms.par_for_each_mut(|mut trans| {
                let next = crate::math::Mat4::from_scale_rotation_translation(
                    trans.scale,
                    trans.rotation,
                    trans.position,
                );
                if trans.local_matrix != next {
                    trans.bypass_change_detection().local_matrix = next;
                }
            });
        }
    }
}

/// Write a world matrix into a `GlobalTransform` **without** stamping the change tick when
/// the value is bit-identical to what is already there.
///
/// `Mut::deref_mut` sets `ticks.changed = current_tick` on every single use, so propagation —
/// which runs every frame over every hierarchy node — used to mark the whole scene changed
/// whether or not anything moved. That made `Changed<GlobalTransform>` a filter that matched
/// everything, i.e. no filter at all, and any consumer built on it (the renderer's visibility
/// index above all) paid full price for a scene that was standing still.
///
/// The comparison is exact `Mat4` equality, deliberately: a stale box is a mesh that silently
/// stops being drawn, so the only safe suppression is "the bytes did not move". No epsilon.
#[inline]
fn set_global_matrix(
    global: &mut gizmo_core::query::Mut<'_, gizmo_physics_core::components::GlobalTransform>,
    next: crate::math::Mat4,
) -> bool {
    if global.matrix == next {
        // Already correct — touch the value, not the tick.
        global.bypass_change_detection().matrix = next;
        false
    } else {
        global.matrix = next;
        true
    }
}

/// Walks the hierarchy root-down and writes each entity's `GlobalTransform`, so a parent's
/// movement reaches its children in the same frame it happened.
pub struct TransformPropagateSystem;

/// Entity ids already placed this pass — a bitset indexed by id (ids are dense slot indices).
#[derive(Default)]
struct VisitedIds {
    bits: Vec<u64>,
    count: usize,
}

impl VisitedIds {
    /// Marks `id`; `true` if it was not marked yet — `HashSet::insert`'s answer.
    fn insert(&mut self, id: u32) -> bool {
        let (word, bit) = ((id / 64) as usize, 1u64 << (id % 64));
        if word >= self.bits.len() {
            self.bits.resize(word + 1, 0);
        }
        let fresh = self.bits[word] & bit == 0;
        self.bits[word] |= bit;
        self.count += usize::from(fresh);
        fresh
    }

    fn contains(&self, id: u32) -> bool {
        self.bits
            .get((id / 64) as usize)
            .is_some_and(|w| w & (1u64 << (id % 64)) != 0)
    }
}

/// Where propagation left off, kept in the world so that it walks only the trees something changed in.
///
/// Without it every run walked the whole hierarchy, every child of every tree one look-up each, and twice
/// a frame (the update's run and the render stage's): a sixth of a phone's main thread on Aevum's 192 map,
/// thousands of trees standing still (2026-12-01). With it a run walks a root's children only when the
/// root's world matrix moved or something in its tree changed since the last run: a `Transform`, a
/// `Parent`, a `Children` list, a `GlobalTransform` or a body added. Roots are still all visited, in one
/// pass over their table, which is what catches an entity that lost its `Parent` and became one. A body
/// lost (fewer bodies than last time plus those added) cannot be told by a tick, and makes it a full run.
///
/// Installed by [`propagate_transforms`] and [`crate::plugins::TransformPlugin`]; a world without it
/// propagates in full every time, as before.
#[derive(Default)]
pub struct PropagationState {
    /// The world it was made in ([`World::id`](gizmo_core::world::World::id)): resources move into a fresh
    /// world with the editor's ▶, and ticks of two worlds say nothing about each other.
    world: u64,
    /// Changes stamped after this tick are news; `None` until a run has propagated everything once.
    since: Option<u32>,
    /// How many bodies there were after the last run.
    bodies: usize,
    /// The memory a level of the hierarchy is listed in.
    level: Vec<(crate::math::Mat4, Entity)>,
}

/// [`TransformPropagateSystem`]'s run, keeping where it left off ([`PropagationState`]) so that the next
/// run walks only the trees something changed in. For a caller holding the world: the render stage,
/// [`crate::simple::sync_transforms`].
pub fn propagate_transforms(world: &mut gizmo_core::world::World) {
    use gizmo_core::system::System;
    if world.get_resource::<PropagationState>().is_none() {
        world.insert_resource(PropagationState::default());
    }
    TransformPropagateSystem.run(world, 0.0);
}

/// After a [`propagate_transforms`], with nothing written since: moves `world` on by a tick, so that the next
/// one need not take all that this one saw for news. (A tick's later writes look like its earlier ones.)
// (The render stage's, which a build without one has not.)
#[cfg(any(feature = "render", test))]
pub(crate) fn close_tick(world: &mut gizmo_core::world::World) {
    let closed = world.tick;
    world.advance_change_tick();
    let id = world.id();
    if let Some(mut state) = world.get_resource_mut::<PropagationState>() {
        if state.world == id && state.since == Some(closed.wrapping_sub(1)) {
            state.since = Some(closed);
        }
    }
}

/// Longest `Parent` chain [`dirty_roots`] climbs: past it the chain is a cycle, which no root reaches.
const MAX_DEPTH: usize = 4096;

/// The roots of the trees something changed in since tick `since` (see [`PropagationState`]), or `None`
/// for a full run: a body was lost.
fn dirty_roots(
    world: &gizmo_core::world::World,
    since: u32,
    bodies_then: usize,
    bodies_now: usize,
) -> Option<VisitedIds> {
    use gizmo_core::component::{Children, Parent};
    use gizmo_core::query::{Added, Changed};
    use gizmo_physics_core::components::GlobalTransform;
    use gizmo_physics_core::Transform;
    let added_bodies = world
        .query_since::<Entity, Added<Body>>(since)
        .iter()
        .count();
    if bodies_now < bodies_then + added_bodies {
        return None;
    }
    let mut roots = VisitedIds::default();
    let mut mark = |entity: Entity| {
        let mut at = entity;
        for _ in 0..MAX_DEPTH {
            match world.get::<Parent>(at) {
                Some(parent) => at = parent.0,
                None => {
                    roots.insert(at.id());
                    return;
                }
            }
        }
    };
    world
        .query_since::<Entity, Changed<Transform>>(since)
        .iter()
        .for_each(&mut mark);
    world
        .query_since::<Entity, Added<GlobalTransform>>(since)
        .iter()
        .for_each(&mut mark);
    world
        .query_since::<Entity, Changed<Parent>>(since)
        .iter()
        .for_each(&mut mark);
    world
        .query_since::<Entity, Changed<Children>>(since)
        .iter()
        .for_each(&mut mark);
    world
        .query_since::<Entity, Added<Body>>(since)
        .iter()
        .for_each(&mut mark);
    Some(roots)
}

/// What makes an entity a rigid body to the propagation (`is_body`): the physics' `RigidBody`, and without the
/// `physics` feature a component nothing carries — there are no bodies then.
#[cfg(feature = "physics")]
type Body = crate::physics::RigidBody;
#[cfg(not(feature = "physics"))]
type Body = NoBody;
/// [`Body`] without the `physics` feature: never added to anything.
#[cfg(not(feature = "physics"))]
#[derive(Clone, Copy)]
struct NoBody;
#[cfg(not(feature = "physics"))]
gizmo_core::impl_component!(NoBody);

/// Whether `entity` is a rigid body, whose `Transform` is its **world** pose whatever its `Parent`:
/// the physics simulates it in world space, so propagation takes it as a root and its parent
/// organises the hierarchy without carrying it. What is under a body — its compound's parts, its
/// mesh — is local to it, as anywhere else. Since 2026-11-23 (docs/ENGINE.md §3 item 7): the render
/// composed a body with its parent while the physics did not, and a box parented under a moving
/// truck was simulated in one place and drawn in another.
fn is_body(world: &gizmo_core::world::World, entity: Entity) -> bool {
    #[cfg(feature = "physics")]
    {
        world.get::<crate::physics::RigidBody>(entity).is_some()
    }
    #[cfg(not(feature = "physics"))]
    {
        let _ = (world, entity);
        false
    }
}

/// The nodes of one level a thread takes at a time: about 40 µs of them, well over what handing them
/// to it costs.
const NODES_PER_TASK: usize = 256;

/// Puts each of `nodes` where its parent's world matrix, given with it, leaves it, and returns their
/// children, each with its own parent's. Each is read in one look-up: its transforms, its children, and
/// whether it is a rigid body (`is_body`: a root wherever it hangs).
///
/// # Safety
///
/// Nothing else may be reading or writing the `GlobalTransform` of any of `nodes`, nor writing a
/// `Transform`, `Children` or body, until it returns.
unsafe fn place_nodes(
    world: &gizmo_core::world::World,
    nodes: &[(crate::math::Mat4, Entity)],
) -> Vec<(crate::math::Mat4, Entity)> {
    use gizmo_core::component::Children;
    use gizmo_physics_core::components::GlobalTransform;
    use gizmo_physics_core::Transform;
    // SAFETY: the caller's contract; only the rows of `nodes` are fetched.
    let mut query = unsafe {
        world.query_unchecked::<(
            &Transform,
            &mut GlobalTransform,
            Option<&Children>,
            Option<&Body>,
        )>()
    };
    let mut query = query.lookup();
    let mut below = Vec::new();
    for &(parent_matrix, node) in nodes {
        let Some((local, mut global, children, body)) = query.get_mut(node) else {
            continue;
        };
        // Same compare-then-write as the root loop. Note the compare is on the
        // COMPOSED world matrix, not the local one: a child whose own `Transform`
        // never moves still lands somewhere new when its parent does, and must be
        // stamped for it (T18). A rigid body is a root wherever it hangs (`is_body`).
        let matrix = if body.is_some() {
            local.local_matrix
        } else {
            parent_matrix * local.local_matrix
        };
        set_global_matrix(&mut global, matrix);
        for &child in children.map_or(&[][..], |c| &c.0[..]) {
            if world.is_alive(child) {
                below.push((matrix, child));
            }
        }
    }
    below
}

impl gizmo_core::system::System for TransformPropagateSystem {
    fn access_info(&self) -> gizmo_core::system::AccessInfo {
        let mut info = gizmo_core::system::AccessInfo::new();
        info.is_exclusive = true; // Safe fallback for complex queries
        info
    }

    #[tracing::instrument(skip_all, level = "trace", name = "transform_propagate")]
    fn run(&mut self, world: &gizmo_core::world::World, _dt: f32) {
        use gizmo_core::component::{Children, Parent};
        use gizmo_physics_core::components::GlobalTransform;
        use gizmo_physics_core::Transform;
        // Where the last run left off (`PropagationState`): the trees to walk, or all of them.
        let tick = world.tick;
        let bodies_now = world.query::<&Body>().iter().count();
        let prior = world.get_resource::<PropagationState>().and_then(|s| {
            if s.world == world.id() {
                s.since.map(|since| (since, s.bodies))
            } else {
                None
            }
        });
        let dirty = prior
            .and_then(|(since, bodies_then)| dirty_roots(world, since, bodies_then, bodies_now));
        // The roots (no `Parent`), each with its children in the same walk. They were looked up one root at a
        // time (`Query::get`: the entity's location, its archetype's columns), and the children likewise four
        // look-ups each — its `Transform`, its `GlobalTransform`, its `Children`, whether it is a body — every
        // frame for every node of the hierarchy: a fifth of a phone's main thread on a 192 map (Aevum,
        // 2026-12-01). A root's children now come with it, and a child is one look-up.
        // SAFETY: scheduled system; scheduler guarantees disjoint mutable access.
        let mut roots = unsafe {
            world.query_filtered_unchecked::<(Entity, &Transform, &mut GlobalTransform, Option<&Children>), gizmo_core::query::Without<Parent>>()
        };

        let mut queue = (world.get_resource_mut::<PropagationState>())
            .map(|mut state| std::mem::take(&mut state.level))
            .unwrap_or_default();
        queue.clear();
        // A `Children` cycle (reachable if the editor reparents an entity onto its own
        // descendant) would otherwise grow `queue` forever — this system runs EVERY
        // frame, so a single cyclic edit hangs the whole app. Track visited ids and
        // never enqueue one twice. For a valid tree this is a no-op (each node has one
        // parent → is enqueued once).
        // A bit per entity id, not a `HashSet`: every root goes in here every frame (the guard
        // against a `Children` list naming a root), and a SipHash insert per entity was most of
        // this pass on a big flat scene.
        let mut visited = VisitedIds::default();

        for (entity, local, mut global, children) in roots.iter_mut() {
            // Compare-then-write. `Mut::deref_mut` stamps `ticks.changed` on EVERY use,
            // so writing unconditionally marked every node of the hierarchy as changed
            // every single frame — `Changed<GlobalTransform>` then matched 100% of the
            // scene and was worth exactly nothing as a filter. Writing the identical
            // value through `bypass_change_detection` keeps the field correct and
            // leaves the tick alone. See T16–T18.
            let moved = set_global_matrix(&mut global, local.local_matrix);
            visited.insert(entity.id());
            if !moved && dirty.as_ref().is_some_and(|d| !d.contains(entity.id())) {
                // Nothing in this tree changed and the root stands where it did: its children are as they were.
                continue;
            }
            for &child in children.map_or(&[][..], |c| &c.0[..]) {
                if world.is_alive(child) && visited.insert(child.id()) {
                    queue.push((global.matrix, child));
                }
            }
        }
        drop(roots);

        // The children, a level at a time. No entity is in a level twice, nor in two (`visited`), so the
        // nodes of one are written on as many threads as there are; which of their children come next is
        // decided here, in the order of the level, whatever the threads did.
        let mut level = vec![queue];
        let mut kept = Vec::new();
        loop {
            let nodes: usize = level.iter().map(Vec::len).sum();
            if nodes == 0 {
                break;
            }
            let parts: Vec<&[(crate::math::Mat4, Entity)]> = (level.iter())
                .flat_map(|nodes| nodes.chunks(NODES_PER_TASK))
                .collect();
            // SAFETY: exclusive system, the roots' query is dropped, and the parts of a level share no
            // entity (above), so no two threads reach the same row.
            let place = |part: &&[(crate::math::Mat4, Entity)]| unsafe { place_nodes(world, part) };
            #[cfg(not(target_arch = "wasm32"))]
            let mut below: Vec<Vec<_>> = if nodes >= 2 * NODES_PER_TASK {
                use rayon::prelude::*;
                parts.par_iter().map(place).collect()
            } else {
                parts.iter().map(place).collect()
            };
            #[cfg(target_arch = "wasm32")]
            let mut below: Vec<Vec<_>> = parts.iter().map(place).collect();
            for nodes in &mut below {
                nodes.retain(|(_, child)| visited.insert(child.id()));
            }
            if let Some(first) = level
                .pop()
                .filter(|first| first.capacity() > kept.capacity())
            {
                kept = first;
            }
            level = below;
        }

        if let Some(mut state) = world.get_resource_mut::<PropagationState>() {
            // (one short of the tick: what is written later in this same tick is news next time)
            *state = PropagationState {
                world: world.id(),
                since: Some(tick.wrapping_sub(1)),
                bodies: bodies_now,
                level: kept,
            };
        }
        // Aggregate: bu frame'de dünya-matrisi güncellenen düğüm sayısı (kök + çocuklar).
        tracing::trace!(
            nodes = visited.count,
            "transform_propagate: hiyerarşi dünya-matrisleri güncellendi"
        );
    }
}

/// An entity's world matrix **now**, from its own `Transform` and its parents' — what its
/// `GlobalTransform` will hold once this frame's propagation has run.
///
/// `GlobalTransform` is written by [`TransformPropagateSystem`], which runs after the update, so
/// in game code it is a frame behind: an entity spawned this frame still holds the default (the
/// origin), and a child of something that moved this frame is where it was. A collision test
/// against freshly spawned obstacles reads them all at the origin. This walks up the [`Parent`]
/// links and composes the local transforms from their fields, so it sees this frame's writes. The
/// walk ends at a rigid body, whose `Transform` is already its world pose (`is_body`).
///
/// `None` when the entity is dead or has no `Transform`, or when the chain up from it cannot be
/// followed the way propagation would: an ancestor with no `Transform`, a `Parent` naming a dead
/// id, or a cycle. Cost: one lookup per ancestor; for many entities a frame, read
/// `GlobalTransform` instead and accept the frame.
///
/// [`Parent`]: gizmo_core::component::Parent
///
/// ```
/// # use gizmo::prelude::*;
/// # use gizmo::core::hierarchy::HierarchyExt;
/// let mut world = World::new();
/// let board = world.spawn_bundle((Transform::new(Vec3::new(10.0, 0.0, 0.0)), GlobalTransform::default()));
/// let peg = world.spawn_bundle((Transform::new(Vec3::new(0.0, 1.0, 0.0)), GlobalTransform::default()));
/// world.add_child(board, peg);
/// // Spawned this frame: no propagation has run, but its place is known.
/// assert_eq!(gizmo::systems::world_position(&world, peg), Some(Vec3::new(10.0, 1.0, 0.0)));
/// ```
pub fn world_matrix(
    world: &gizmo_core::world::World,
    entity: gizmo_core::entity::Entity,
) -> Option<crate::math::Mat4> {
    use gizmo_core::component::Parent;
    use gizmo_physics_core::Transform;
    /// Deeper than any real hierarchy; past it the chain is taken for a cycle (which is how a
    /// cycle ends: no visited set, since a real chain is a handful of links).
    const MAX_DEPTH: usize = 1024;
    let local = |t: &Transform| {
        crate::math::Mat4::from_scale_rotation_translation(t.scale, t.rotation, t.position)
    };
    let mut matrix = local(world.get::<Transform>(entity)?);
    let mut current = entity;
    for _ in 0..MAX_DEPTH {
        // A rigid body's `Transform` is already its world pose (`is_body`): the chain ends there.
        if is_body(world, current) {
            return Some(matrix);
        }
        let Some(parent) = world.get::<Parent>(current) else {
            return Some(matrix);
        };
        let parent = Some(parent.0).filter(|p| world.is_alive(*p))?;
        matrix = local(world.get::<Transform>(parent)?) * matrix;
        current = parent;
    }
    None
}

/// The translation of [`world_matrix`]: where the entity is in the world now.
pub fn world_position(
    world: &gizmo_core::world::World,
    entity: gizmo_core::entity::Entity,
) -> Option<crate::math::Vec3> {
    world_matrix(world, entity).map(|m| m.w_axis.truncate())
}

/// Makes `child` a child of `parent` — a root when `None` — **where it is now**: its `Transform` is
/// rewritten local to its new parent, so its world pose does not change. What a parenting drag in
/// an editor is expected to do (Unity's `SetParent(parent, worldPositionStays: true)`).
///
/// [`HierarchyExt::add_child`] and `remove_child` link and unlink and leave the `Transform` as it
/// is — right when it was written local to the new parent — and a `Transform` is read local to its
/// parent, so an entity linked that way moves by its new parent's pose. The studio's hierarchy drag
/// went through them: an object dropped onto a parent at (10, 0, 0) jumped ten metres, and taken
/// back out to the root, it jumped again.
///
/// The world pose is kept exactly under uniform scales. A non-uniform scale with a rotation above
/// the child makes a shear no `Transform` can hold, and the nearest scale, rotation and translation
/// is kept. A child with no `Transform` has no pose to keep and is linked as it is, and so is a
/// rigid body, whose `Transform` is its world pose under any parent (`is_body`). Returns `false`
/// and changes nothing when the link would make a cycle, or when a child with a `Transform` cannot
/// keep its pose: it or its new parent has no world pose ([`world_matrix`]), or the new parent's is
/// singular (a zero scale).
///
/// [`HierarchyExt::add_child`]: gizmo_core::hierarchy::HierarchyExt::add_child
pub fn set_parent_keeping_world_pose(
    world: &mut gizmo_core::world::World,
    child: gizmo_core::entity::Entity,
    parent: Option<gizmo_core::entity::Entity>,
) -> bool {
    use gizmo_core::hierarchy::HierarchyExt;
    if parent.is_some_and(|p| p == child || world.is_ancestor(child, p)) {
        return false;
    }
    let link = |world: &mut gizmo_core::world::World| match parent {
        Some(p) => world.add_child(p, child),
        None => {
            if let Some(old) = world
                .get::<gizmo_core::component::Parent>(child)
                .map(|p| p.0)
            {
                world.remove_child(old, child);
            }
        }
    };
    // No pose to keep, or a rigid body's, which is world wherever it hangs (`is_body`).
    if world.get::<gizmo_physics_core::Transform>(child).is_none() || is_body(world, child) {
        link(world);
        return true;
    }
    let Some(child_world) = world_matrix(world, child) else {
        return false;
    };
    let parent_world = match parent {
        Some(p) => match world_matrix(world, p) {
            Some(m) => m,
            None => return false,
        },
        None => crate::math::Mat4::IDENTITY,
    };
    if parent_world.determinant().abs() < 1e-12 {
        return false;
    }
    let (scale, rotation, position) =
        (parent_world.inverse() * child_world).to_scale_rotation_translation();
    if !(scale.is_finite() && rotation.is_finite() && position.is_finite()) {
        return false;
    }
    link(world);
    if let Some(mut t) = world
        .query_mut::<&mut gizmo_physics_core::Transform>()
        .get_mut(child)
    {
        t.set_position(position);
        t.set_rotation(rotation.normalize());
        t.set_scale(scale);
    }
    true
}

/// Drives entities that follow a skeleton bone.
///
/// Gated on `render`: `BoneAttachment`/`Skeleton` are renderer components (skinning lives on
/// the GPU side), so this system has nothing to read without the renderer. Transform sync and
/// hierarchy propagation above are renderer-independent and stay available headless.
#[cfg(feature = "render")]
pub struct BoneAttachmentSystem;

#[cfg(feature = "render")]
impl gizmo_core::system::System for BoneAttachmentSystem {
    fn access_info(&self) -> gizmo_core::system::AccessInfo {
        let mut info = gizmo_core::system::AccessInfo::new();
        info.is_exclusive = true;
        info
    }

    #[tracing::instrument(skip_all, level = "trace", name = "bone_attachment")]
    fn run(&mut self, world: &gizmo_core::world::World, _dt: f32) {
        let mut attached = 0usize;
        {
            let query = world.query::<(Entity, &gizmo_renderer::components::BoneAttachment)>();
            let mut skeletons = world.query::<&gizmo_renderer::components::Skeleton>();
            // SAFETY: scheduled system; scheduler guarantees disjoint mutable access.
            let mut transforms =
                unsafe { world.query_unchecked::<&mut gizmo_physics_core::Transform>() };

            for (entity, attachment) in query.iter() {
                {
                    let sq = &mut skeletons;
                    let Some(owner) = bone_attachment_skeleton(world, entity) else {
                        continue;
                    };
                    if let Some(skeleton) = sq.get(owner) {
                        if let Some(global_matrix) =
                            skeleton.global_poses.get(attachment.bone_index)
                        {
                            {
                                let tq = &mut transforms;
                                if let Some(mut trans) = tq.get_mut(entity) {
                                    let final_mat = *global_matrix * attachment.offset;
                                    let (t, r, s) = gizmo_renderer::decompose_mat4(final_mat);
                                    trans.position = t;
                                    trans.rotation = r;
                                    trans.scale = s;
                                    trans.update_local_matrix();
                                    attached += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        if attached > 0 {
            refresh_attached_world_matrices(world);
            tracing::trace!(
                attached,
                "bone_attachment: kemiğe bağlı varlıklar güncellendi"
            );
        }
    }
}

/// The entity whose `Skeleton` a [`BoneAttachment`](gizmo_renderer::components::BoneAttachment) on
/// `entity` follows: the nearest ancestor carrying one, starting at its parent. `None` when no
/// ancestor does, or the chain is broken or loops.
#[cfg(feature = "render")]
pub fn bone_attachment_skeleton(
    world: &gizmo_core::world::World,
    entity: Entity,
) -> Option<Entity> {
    use gizmo_core::component::Parent;
    let parents = world.query::<&Parent>();
    let skeletons = world.query::<&gizmo_renderer::components::Skeleton>();
    let mut at = entity;
    for _ in 0..256 {
        at = world.live(parents.get(at)?.0)?;
        if skeletons.get(at).is_some() {
            return Some(at);
        }
    }
    None
}

/// The world matrices of every bone-attached entity and of everything under it, from the pose
/// [`BoneAttachmentSystem`] has just written. That system runs after the animation, which is after
/// the frame's transform propagation, so without this an attachment was drawn where the bone had
/// been the frame before — a sword a frame behind its hand, and a model's helmet left at its bind
/// pose on the frame the model appeared (until 2026-11-15).
#[cfg(feature = "render")]
fn refresh_attached_world_matrices(world: &gizmo_core::world::World) {
    let attached = world
        .query::<(Entity, &gizmo_renderer::components::BoneAttachment)>()
        .iter()
        .filter_map(|(e, _)| world_matrix(world, e).map(|m| (e, m)))
        .collect();
    refresh_world_matrices(world, attached);
}

/// Writes each entity's world matrix, given, and works out those of everything under it. Nothing else
/// may hold a view of `GlobalTransform` meanwhile.
#[cfg(any(feature = "render", feature = "physics"))]
pub(crate) fn refresh_world_matrices(
    world: &gizmo_core::world::World,
    mut stack: Vec<(Entity, crate::math::Mat4)>,
) {
    use gizmo_core::component::Children;
    use gizmo_physics_core::components::GlobalTransform;
    use gizmo_physics_core::Transform;
    let local = |t: &Transform| {
        crate::math::Mat4::from_scale_rotation_translation(t.scale, t.rotation, t.position)
    };
    let children = world.query::<&Children>();
    let transforms = world.query::<&Transform>();
    // SAFETY: called from an exclusive system's `run`; nothing else holds a view of
    // `GlobalTransform`, and the read views above are of other components.
    let mut globals = unsafe { world.query_unchecked::<&mut GlobalTransform>() };
    // A hierarchy is a tree, but a bad `Parent`/`Children` pair should not loop forever.
    let mut budget = 1 << 20;
    while let Some((e, m)) = stack.pop() {
        budget -= 1;
        if budget == 0 {
            break;
        }
        if let Some(mut g) = globals.get_mut(e) {
            g.matrix = m;
        }
        if let Some(c) = children.get(e) {
            for &child in &c.0 {
                if let Some(t) = transforms.get(child) {
                    stack.push((child, m * local(t)));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// Levels wide enough to be shared out among threads leave every node where its chain of parents
    /// puts it, and mark exactly those that moved — bodies are roots there too, and a `Children` list
    /// that loops back ends.
    #[test]
    fn a_wide_hierarchy_is_placed_as_its_chains_say() {
        use gizmo_core::component::Children;
        use gizmo_core::hierarchy::HierarchyExt;
        use gizmo_core::query::Changed;
        use gizmo_physics_core::components::GlobalTransform;
        use gizmo_physics_core::Transform;
        let mut world = gizmo_core::world::World::new();
        let at = |i: usize| {
            let i = i as f32;
            (
                Transform::new(crate::math::Vec3::new(i * 0.01, 1.0, -i * 0.02))
                    .with_rotation(crate::math::Quat::from_rotation_y(i * 0.1)),
                GlobalTransform::default(),
            )
        };
        let mut nodes = Vec::new();
        let mut roots = Vec::new();
        for r in 0..200 {
            let root = world.spawn_bundle(at(r));
            roots.push(root);
            nodes.push(root);
            for c in 0..6 {
                let child = world.spawn_bundle(at(r + c * 7));
                world.add_child(root, child);
                nodes.push(child);
                for g in 0..3 {
                    let grandchild = world.spawn_bundle(at(r * 3 + g));
                    world.add_child(child, grandchild);
                    nodes.push(grandchild);
                    #[cfg(feature = "physics")]
                    if g == 2 && c == 0 {
                        world.add_component(grandchild, crate::physics::RigidBody::default());
                    }
                }
            }
        }
        // One tree loops: a grandchild names its root as its child.
        let child = world.get::<Children>(roots[7]).unwrap().0[1];
        let leaf = world.get::<Children>(child).unwrap().0[0];
        world.add_component(leaf, Children(vec![roots[7], child]));
        let place = |world: &mut gizmo_core::world::World| {
            use gizmo_core::system::System;
            TransformSyncSystem.run(world, 0.0);
            propagate_transforms(world);
        };
        let check = |world: &gizmo_core::world::World| {
            for &node in &nodes {
                let (is, says) = (
                    world.get::<GlobalTransform>(node).unwrap().matrix,
                    world_matrix(world, node).unwrap(),
                );
                assert!(is.abs_diff_eq(says, 1e-4), "{node:?}: {is} against {says}");
            }
        };
        place(&mut world);
        check(&world);
        // Half the trees move: their nodes are news, and no others.
        world.increment_tick();
        let since = world.tick.wrapping_sub(1);
        for &root in roots.iter().step_by(2) {
            let mut transforms = world.query_mut::<&mut Transform>();
            transforms.get_mut(root).unwrap().position.x += 3.0;
        }
        place(&mut world);
        check(&world);
        let news = world
            .query_since::<Entity, Changed<GlobalTransform>>(since)
            .iter()
            .count();
        let bodies = if cfg!(feature = "physics") { 1 } else { 0 };
        assert_eq!(news, 100 * (25 - bodies));
    }

    use super::*;
    use gizmo_core::component::Children;
    use gizmo_core::system::System;
    use gizmo_core::world::World;
    use gizmo_core::Entity;
    use gizmo_physics_core::components::GlobalTransform;
    use gizmo_physics_core::Transform;

    /// Parenting keeps the world pose: dropped under a turned, scaled parent ten metres away, a child
    /// stays where it was, and taken back out to the root it stays there too.
    #[test]
    fn a_child_parented_and_unparented_stays_where_it_was() {
        use crate::math::{Quat, Vec3};
        let mut world = World::new();
        let parent = world.spawn();
        world.add_component(
            parent,
            Transform::new(Vec3::new(10.0, 0.0, 0.0))
                .with_rotation(Quat::from_rotation_y(0.7))
                .with_scale(Vec3::splat(2.0)),
        );
        let child = world.spawn();
        let at = Vec3::new(3.0, 1.0, -2.0);
        world.add_component(
            child,
            Transform::new(at).with_rotation(Quat::from_rotation_x(0.3)),
        );
        let before = world_matrix(&world, child).unwrap();

        assert!(set_parent_keeping_world_pose(
            &mut world,
            child,
            Some(parent)
        ));
        assert_eq!(
            world
                .get::<gizmo_core::component::Parent>(child)
                .map(|p| p.0),
            Some(parent)
        );
        let under = world_matrix(&world, child).unwrap();
        assert!(
            under.abs_diff_eq(before, 1e-4),
            "parented, the child moved:\n{before}\n→ {under}"
        );

        assert!(set_parent_keeping_world_pose(&mut world, child, None));
        assert!(world.get::<gizmo_core::component::Parent>(child).is_none());
        let t = *world.get::<Transform>(child).unwrap();
        assert!(
            t.position.abs_diff_eq(at, 1e-4) && t.scale.abs_diff_eq(Vec3::ONE, 1e-4),
            "back at the root: {t:?}"
        );
    }

    /// A rigid body is drawn where the physics has it, whatever its parent: its `Transform` is its
    /// world pose, and what hangs under it is local to it. Until 2026-11-23 the render composed a
    /// body with its parent while the physics stepped it in world space — this box, under a parent
    /// turned and set ten metres off, was drawn ten metres from where it fell (docs/ENGINE.md §3
    /// item 7).
    #[cfg(feature = "physics")]
    #[test]
    fn a_body_is_drawn_where_the_physics_has_it_whatever_its_parent() {
        use crate::math::{Quat, Vec3};
        use crate::physics::world::PhysicsWorld;
        use crate::physics::{Collider, RigidBody, Velocity};
        use gizmo_core::hierarchy::HierarchyExt;
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new().with_gravity(Vec3::new(0.0, -9.81, 0.0)));
        let group = world.spawn();
        world.add_component(
            group,
            Transform::new(Vec3::new(10.0, 0.0, 0.0)).with_rotation(Quat::from_rotation_y(0.7)),
        );
        world.add_component(group, GlobalTransform::default());
        let floor = world.spawn();
        world.add_component(floor, Transform::new(Vec3::new(0.0, -0.5, 0.0)));
        world.add_component(floor, Collider::box_collider(Vec3::new(20.0, 0.5, 20.0)));
        let crate_ = world.spawn();
        world.add_component(crate_, Transform::new(Vec3::new(0.0, 3.0, 0.0)));
        world.add_component(crate_, GlobalTransform::default());
        world.add_component(crate_, RigidBody::new(1.0, true));
        world.add_component(crate_, Velocity::default());
        world.add_component(crate_, Collider::box_collider(Vec3::splat(0.5)));
        world.add_child(group, crate_);
        let mesh = world.spawn();
        world.add_component(mesh, Transform::new(Vec3::new(0.0, 0.5, 0.0)));
        world.add_component(mesh, GlobalTransform::default());
        world.add_child(crate_, mesh);

        for _ in 0..180 {
            world.tick += 1;
            gizmo_physics_rigid::system::physics_step_system(&world, 1.0 / 60.0);
            world.apply_commands();
        }
        TransformSyncSystem.run(&world, 0.0);
        TransformPropagateSystem.run(&world, 0.0);

        let simulated = {
            let physics = world.get_resource::<PhysicsWorld>().unwrap();
            let row = *physics
                .entity_index_map
                .get(&crate_.id())
                .expect("the crate's row");
            physics.transforms[row].position
        };
        assert!(
            (simulated.y - 0.5).abs() < 0.05 && simulated.x.abs() < 1e-3,
            "the crate fell onto the floor under it: {simulated}"
        );
        let drawn = world
            .get::<GlobalTransform>(crate_)
            .unwrap()
            .matrix
            .w_axis
            .truncate();
        assert!(
            drawn.abs_diff_eq(simulated, 1e-4),
            "drawn at {drawn}, simulated at {simulated}"
        );
        assert!(
            world_matrix(&world, crate_)
                .unwrap()
                .w_axis
                .truncate()
                .abs_diff_eq(simulated, 1e-4),
            "world_matrix agrees"
        );
        let mesh_at = world
            .get::<GlobalTransform>(mesh)
            .unwrap()
            .matrix
            .w_axis
            .truncate();
        assert!(
            mesh_at.abs_diff_eq(simulated + Vec3::new(0.0, 0.5, 0.0), 1e-3),
            "the mesh hangs under the crate: {mesh_at}"
        );

        // Reparented, a body keeps its `Transform`: it is the world pose already.
        let before = *world.get::<Transform>(crate_).unwrap();
        assert!(set_parent_keeping_world_pose(&mut world, crate_, None));
        assert_eq!(*world.get::<Transform>(crate_).unwrap(), before);
    }

    /// What is written after the pass ahead of the sync point is there after the sync point's own, which has
    /// nothing else to look for.
    #[test]
    fn what_moves_after_the_pass_ahead_is_placed_by_the_next() {
        use crate::math::Vec3;
        use gizmo_core::hierarchy::HierarchyExt;
        let mut world = World::new();
        let place = |world: &mut World, x: f32| {
            let e = world.spawn();
            world.add_component(e, Transform::new(Vec3::X * x));
            world.add_component(e, GlobalTransform::default());
            e
        };
        let (root, leaf, other) = (
            place(&mut world, 1.0),
            place(&mut world, 10.0),
            place(&mut world, 100.0),
        );
        world.add_child(root, leaf);
        let run = |world: &mut World| {
            TransformSyncSystem.run(world, 0.0);
            propagate_transforms(world);
        };
        let move_on = |world: &mut World, e| {
            let mut all = world.query_mut::<&mut Transform>();
            all.get_mut(e).unwrap().position.x += 1.0;
        };
        let at = |world: &World, e| world.get::<GlobalTransform>(e).unwrap().matrix.w_axis.x;
        for turn in 0..3 {
            move_on(&mut world, root);
            run(&mut world);
            close_tick(&mut world);
            let seen = world.get_resource::<PropagationState>().unwrap().since;
            assert_eq!(seen, Some(world.tick - 1), "the pass's own tick is closed");
            let moved = 2.0 + turn as f32;
            assert_eq!(at(&world, leaf), 10.0 + moved + turn as f32);
            move_on(&mut world, leaf);
            move_on(&mut world, other);
            run(&mut world);
            assert_eq!(at(&world, leaf), 11.0 + moved + turn as f32);
            assert_eq!(at(&world, other), 101.0 + turn as f32);
        }
    }

    /// A link that would make a cycle, or a parent with a zero scale, changes nothing.
    #[test]
    fn a_parenting_that_cannot_keep_the_pose_changes_nothing() {
        use crate::math::Vec3;
        let mut world = World::new();
        let a = world.spawn();
        world.add_component(a, Transform::new(Vec3::X));
        let b = world.spawn();
        world.add_component(b, Transform::new(Vec3::Y));
        assert!(set_parent_keeping_world_pose(&mut world, b, Some(a)));
        assert!(
            !set_parent_keeping_world_pose(&mut world, a, Some(b)),
            "a under its own child"
        );
        let flat = world.spawn();
        world.add_component(flat, Transform::new(Vec3::Z).with_scale(Vec3::ZERO));
        let t_before = *world.get::<Transform>(b).unwrap();
        assert!(
            !set_parent_keeping_world_pose(&mut world, b, Some(flat)),
            "under a zero scale"
        );
        assert_eq!(*world.get::<Transform>(b).unwrap(), t_before);
        assert_eq!(
            world.get::<gizmo_core::component::Parent>(b).map(|p| p.0),
            Some(a)
        );
    }

    /// A one-joint skeleton ("Hand") posed at `pose`, on wgpu's no-op backend: a `Skeleton` needs a
    /// bind group and a buffer, and nothing here draws.
    #[cfg(feature = "render")]
    fn one_bone_skeleton(pose: crate::math::Mat4) -> gizmo_renderer::components::Skeleton {
        use crate::math::{Mat4, Quat, Vec3};
        use gizmo_renderer::components::Skeleton;
        use gizmo_renderer::{SkeletonHierarchy, SkeletonJoint};
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::NOOP,
            backend_options: wgpu::BackendOptions {
                noop: wgpu::NoopBackendOptions {
                    enable: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("the noop adapter");
        let (device, _queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("a noop device");
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[],
        });
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[],
        });
        let hierarchy = SkeletonHierarchy {
            joints: vec![SkeletonJoint {
                name: "Hand".into(),
                node_index: 0,
                inverse_bind_matrix: Mat4::IDENTITY,
                parent_index: None,
                local_bind_transform: Mat4::IDENTITY,
                bind_translation: Vec3::ZERO,
                bind_rotation: Quat::IDENTITY,
                bind_scale: Vec3::ONE,
            }],
            root_transform: Mat4::IDENTITY,
        };
        let mut skeleton = Skeleton::new(
            std::sync::Arc::new(bind_group),
            std::sync::Arc::new(buffer),
            std::sync::Arc::new(hierarchy),
            vec![Mat4::IDENTITY],
        );
        skeleton.global_poses = vec![pose];
        skeleton
    }

    /// **An attachment follows its model through a scene round trip** — the editor's ▶ and every
    /// loaded scene spawn the entities again under new ids. It followed a stored `target_entity`,
    /// which after the trip named the model's old id: measured, a sword saved on a model with
    /// three entities before it pointed at `Entity(3)` in a world where the model was `Entity(0)`,
    /// and was never placed. The skeleton is the hierarchy's answer now.
    #[cfg(all(feature = "render", feature = "scene"))]
    #[test]
    fn an_attachment_follows_its_model_through_a_scene_round_trip() {
        use crate::math::{Mat4, Quat, Vec3};
        use gizmo_core::component::{Children, EntityName, Parent};
        use gizmo_renderer::components::BoneAttachment;
        let pose =
            Mat4::from_rotation_translation(Quat::from_rotation_z(0.4), Vec3::new(0.2, 1.1, 0.0));
        let offset = Mat4::from_translation(Vec3::new(0.0, 0.3, 0.0));
        let mut edited = World::new();
        for _ in 0..3 {
            edited.spawn_bundle((Transform::new(Vec3::ZERO), EntityName::new("Editor Grid")));
        }
        let model = edited.spawn_bundle((
            Transform::new(Vec3::new(4.0, 0.0, 0.0)),
            GlobalTransform::default(),
            EntityName::new("model"),
        ));
        let sword = edited.spawn_bundle((
            Transform::new(Vec3::ZERO),
            GlobalTransform::default(),
            Parent(model),
            BoneAttachment {
                bone_index: 0,
                offset,
            },
        ));
        edited.add_component(model, Children(vec![sword]));
        let registry = crate::scene_registry_for(&edited);
        let scene = gizmo_scene::SceneData::of_entities(&edited, vec![model, sword], &registry);
        let mut play = World::new();
        let ids = scene.instantiate(&mut play, &registry);
        let (model, sword) = (ids[&model.id()], ids[&sword.id()]);
        assert_ne!(
            model.id(),
            3,
            "the trip gave the model a new id, which is the point"
        );
        // The model's skeleton is rebuilt at run time — a GPU resource no file holds.
        play.add_component(model, one_bone_skeleton(pose));
        play.add_component(
            model,
            GlobalTransform {
                matrix: Mat4::from_translation(Vec3::new(4.0, 0.0, 0.0)),
            },
        );
        // World matrices are run-time too; the frame gives every placed entity one.
        play.add_component(sword, GlobalTransform::default());
        assert_eq!(bone_attachment_skeleton(&play, sword), Some(model));
        BoneAttachmentSystem.run(&play, 1.0 / 60.0);
        let want = Mat4::from_translation(Vec3::new(4.0, 0.0, 0.0)) * pose * offset;
        let drawn = play.get::<GlobalTransform>(sword).unwrap().matrix;
        assert!(
            drawn.abs_diff_eq(want, 1e-5),
            "the sword is drawn at {:?}, its hand at {:?}",
            drawn.w_axis,
            want.w_axis
        );
    }

    /// **An attachment is drawn where its bone is this frame.** The attachment system runs after
    /// the animation, which is after the frame's propagation; it now writes the attached entity's
    /// world matrix, and its children's, itself. Until 2026-11-15 a sword was drawn a frame behind
    /// its hand. No propagation runs here: what the system leaves is what the frame draws.
    #[cfg(feature = "render")]
    #[test]
    fn an_attachment_is_drawn_where_its_bone_is_this_frame() {
        use crate::math::{Mat4, Quat, Vec3};
        use gizmo_core::component::Parent;
        use gizmo_renderer::components::BoneAttachment;
        // The pose the animation wrote this frame: the hand raised and turned.
        let pose =
            Mat4::from_rotation_translation(Quat::from_rotation_z(0.7), Vec3::new(0.5, 1.4, 0.0));
        let skeleton = one_bone_skeleton(pose);

        let mut world = World::new();
        let model = world.spawn_bundle((
            Transform::new(Vec3::new(10.0, 0.0, 0.0)),
            GlobalTransform::default(),
            skeleton,
        ));
        let offset = Mat4::from_translation(Vec3::new(0.0, 0.3, 0.0));
        let sword = world.spawn_bundle((
            Transform::new(Vec3::ZERO),
            GlobalTransform::default(),
            Parent(model),
            BoneAttachment {
                bone_index: 0,
                offset,
            },
        ));
        let gem = world.spawn_bundle((
            Transform::new(Vec3::new(0.0, 0.8, 0.0)),
            GlobalTransform::default(),
            Parent(sword),
        ));
        world.add_component(model, Children(vec![sword]));
        world.add_component(sword, Children(vec![gem]));
        // Last frame's propagation: the model where it is, the sword and the gem not yet anywhere.
        world.add_component(
            model,
            GlobalTransform {
                matrix: Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0)),
            },
        );

        BoneAttachmentSystem.run(&world, 1.0 / 60.0);

        let want = Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0)) * pose * offset;
        let drawn = world.get::<GlobalTransform>(sword).unwrap().matrix;
        assert!(
            drawn.abs_diff_eq(want, 1e-5),
            "the sword is drawn at {:?}, its hand at {:?}",
            drawn.w_axis,
            want.w_axis
        );
        let gem_want = want * Mat4::from_translation(Vec3::new(0.0, 0.8, 0.0));
        let gem_drawn = world.get::<GlobalTransform>(gem).unwrap().matrix;
        assert!(
            gem_drawn.abs_diff_eq(gem_want, 1e-5),
            "the gem on the sword is drawn at {:?}, not {:?}",
            gem_drawn.w_axis,
            gem_want.w_axis
        );
    }

    /// The world matrix through the parents, before any propagation has run: a child spawned
    /// this frame under a moved, turned, scaled parent is where propagation will put it — and
    /// after propagation `GlobalTransform` agrees exactly.
    #[test]
    fn world_matrix_is_this_frames_place_through_the_parents() {
        use gizmo_core::hierarchy::HierarchyExt;
        use gizmo_math::{Quat, Vec3};
        let mut world = World::new();
        let root = world.spawn();
        let arm = world.spawn();
        let hand = world.spawn();
        let at = |p: Vec3| Transform::new(p);
        world.add_component(
            root,
            at(Vec3::new(10.0, 0.0, 0.0))
                .with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2))
                .with_scale(Vec3::splat(2.0)),
        );
        world.add_component(arm, at(Vec3::new(1.0, 0.0, 0.0)));
        world.add_component(hand, at(Vec3::new(0.0, 0.5, 0.0)));
        for e in [root, arm, hand] {
            world.add_component(e, GlobalTransform::default());
        }
        world.add_child(root, arm);
        world.add_child(arm, hand);

        // Not propagated yet: GlobalTransform is the default, world_position already knows.
        let hand_now = world_position(&world, hand).expect("a live chain");
        // root turns +x into -z and doubles: arm at (10, 0, -2), hand 1 m above it.
        assert!(
            (hand_now - Vec3::new(10.0, 1.0, -2.0)).length() < 1e-5,
            "{hand_now:?}"
        );
        assert_eq!(
            world.get::<GlobalTransform>(hand).map(|g| g.matrix),
            Some(gizmo_math::Mat4::IDENTITY)
        );

        TransformSyncSystem.run(&world, 0.0);
        TransformPropagateSystem.run(&world, 0.0);
        for e in [root, arm, hand] {
            let g = world.get::<GlobalTransform>(e).expect("global").matrix;
            let m = world_matrix(&world, e).expect("matrix");
            assert!(
                g.abs_diff_eq(m, 1e-5),
                "propagation and the walk disagree on {e:?}: {g:?} vs {m:?}"
            );
        }

        // A parent moved this frame: the walk sees it, GlobalTransform is a frame behind.
        {
            let mut q = world.query_mut::<&mut Transform>();
            if let Some(mut t) = q.get_mut(root) {
                t.position.y = 5.0;
            }
        }
        assert!((world_position(&world, hand).unwrap().y - 6.0).abs() < 1e-5);
        assert!((world.get::<GlobalTransform>(hand).unwrap().matrix.w_axis.y - 1.0).abs() < 1e-5);
    }

    /// No answer where propagation would give none: no `Transform`, an ancestor without one, a
    /// `Parent` naming a dead id, a cycle, a dead entity.
    #[test]
    fn world_matrix_is_none_where_the_chain_breaks() {
        use gizmo_core::component::Parent;
        let mut world = World::new();
        let bare = world.spawn();
        assert_eq!(world_matrix(&world, bare), None, "no Transform");

        let (a, b) = (world.spawn(), world.spawn());
        world.add_component(a, Transform::default());
        world.add_component(b, Transform::default());
        world.add_component(a, Parent(bare));
        assert_eq!(
            world_matrix(&world, a),
            None,
            "an ancestor without a Transform"
        );

        world.add_component(a, Parent(b));
        world.add_component(b, Parent(a));
        assert_eq!(world_matrix(&world, a), None, "a cycle through the entity");
        let c = world.spawn();
        world.add_component(c, Transform::default());
        world.add_component(c, Parent(a));
        assert_eq!(world_matrix(&world, c), None, "a cycle above the entity");

        // `d` first: spawned after the despawn it would recycle the dead id and name itself.
        let d = world.spawn();
        let gone = world.spawn();
        world.despawn(gone);
        world.add_component(d, Transform::default());
        world.add_component(d, Parent(gone));
        assert_eq!(world_matrix(&world, d), None, "a Parent naming a dead id");

        world.despawn(d);
        assert_eq!(world_matrix(&world, d), None, "a dead entity");
    }

    #[test]
    fn transform_propagate_terminates_on_children_cycle() {
        let mut world = World::new();
        let a = world.spawn();
        let b = world.spawn();
        world.add_component(a, Transform::default());
        world.add_component(a, GlobalTransform::default());
        world.add_component(b, Transform::default());
        world.add_component(b, GlobalTransform::default());
        // A `Children` cycle with neither node parented (both are propagation roots).
        // The old BFS had no visited set → its queue grew forever and this per-frame
        // system hung the whole app. Completing at all is the assertion.
        world.add_component(a, Children(vec![b]));
        world.add_component(b, Children(vec![a]));

        let mut sys = TransformPropagateSystem;
        sys.run(&world, 0.0);
    }

    // ── Change detection (T16–T18) ───────────────────────────────────────────
    //
    // `Mut::deref_mut` stamps `ticks.changed` on EVERY write, so an unconditional
    // `global.matrix = …` here made `Changed<GlobalTransform>` match 100% of the scene
    // every frame — the filter matched everything instead of matching the movers, which
    // makes every `Changed`-driven consumer (the render visibility index above all) pay
    // full price. These three pin the compare-then-write that fixes it, from both sides:
    // T16 that it suppresses, T17/T18 that it does not over-suppress. A missed stamp is
    // geometry that never refreshes its indexed box, i.e. an object that silently
    // disappears — so the two directions are not equally cheap to get wrong.

    /// A hierarchy of `roots` roots, each with one child and one grandchild.
    fn spawn_chain(world: &mut World, roots: usize) -> Vec<[Entity; 3]> {
        let mut out = Vec::with_capacity(roots);
        for i in 0..roots {
            let r = world.spawn();
            let c = world.spawn();
            let g = world.spawn();
            for e in [r, c, g] {
                world.add_component(e, Transform::default());
                world.add_component(e, GlobalTransform::default());
            }
            // Offset each root so the chain is not all-identity (identity would make the
            // "unchanged" compare trivially true for the wrong reason).
            {
                let mut q = world.query_mut::<&mut Transform>();
                if let Some(mut t) = q.get_mut(r) {
                    t.position = gizmo_math::Vec3::new(i as f32, 1.0, 2.0);
                    t.update_local_matrix();
                }
                if let Some(mut t) = q.get_mut(c) {
                    t.position = gizmo_math::Vec3::new(0.0, 3.0, 0.0);
                    t.update_local_matrix();
                }
                if let Some(mut t) = q.get_mut(g) {
                    t.position = gizmo_math::Vec3::new(0.0, 0.0, 4.0);
                    t.update_local_matrix();
                }
            }
            world.add_component(r, Children(vec![c]));
            world.add_component(c, Children(vec![g]));
            // `Parent` is what keeps the child off the ROOT query — without it the child is
            // both a root and a child and gets written twice per frame.
            world.add_component(c, gizmo_core::component::Parent(r));
            world.add_component(g, gizmo_core::component::Parent(c));
            out.push([r, c, g]);
        }
        out
    }

    fn changed_globals(world: &World) -> Vec<Entity> {
        let mut ids: Vec<Entity> = world
            .query_filtered::<Entity, gizmo_core::query::Changed<GlobalTransform>>()
            .iter()
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Advance to a fresh change frame, then run propagation inside it.
    fn propagate_in_new_frame(world: &mut World) {
        let prev = world.tick;
        world.begin_change_frame(prev);
        let mut sys = TransformPropagateSystem;
        sys.run(world, 0.0);
    }

    /// T16 — the prerequisite the whole visibility index rests on: a scene that did not move
    /// must produce ZERO `Changed<GlobalTransform>` rows on the next frame.
    ///
    /// Before the compare-then-write this returned every node, every frame.
    #[test]
    fn propagate_does_not_stamp_an_unmoved_global_transform() {
        let mut world = World::new();
        let chains = spawn_chain(&mut world, 40);
        let total = chains.len() * 3;

        // Frame 1 — first propagation genuinely writes every node.
        propagate_in_new_frame(&mut world);
        assert_eq!(
            changed_globals(&world).len(),
            total,
            "premise: the first propagation must stamp everything (the matrices really do change)"
        );

        // Frame 2 — nothing moved.
        propagate_in_new_frame(&mut world);
        assert_eq!(
            changed_globals(&world),
            Vec::<Entity>::new(),
            "an unmoved hierarchy must not stamp GlobalTransform: `Changed` matching 100% of \
             the scene is what makes a change-driven refresh cost the same as no filter at all"
        );
    }

    /// The same compare-then-write, for the sync: a `Transform` nobody touched is not stamped
    /// changed by the pass that rebuilds its cached matrix (it was, every frame, for every
    /// entity) — and one whose fields moved still gets its matrix rebuilt.
    #[test]
    fn sync_rebuilds_a_moved_matrix_and_does_not_stamp_an_unmoved_transform() {
        let mut world = World::new();
        let still = world.spawn();
        let moving = world.spawn();
        world.add_component(still, Transform::new(gizmo_math::Vec3::new(1.0, 2.0, 3.0)));
        world.add_component(moving, Transform::new(gizmo_math::Vec3::ZERO));
        let changed = |w: &World| -> Vec<u32> {
            let mut v: Vec<u32> = w
                .query_filtered::<Entity, gizmo_core::query::Changed<Transform>>()
                .iter()
                .map(|entity| entity.id())
                .collect();
            v.sort_unstable();
            v
        };
        let prev = world.tick;
        world.begin_change_frame(prev);
        TransformSyncSystem.run(&world, 0.0);
        // Frame 2: move one by its fields only — the matrix is stale until the sync.
        let prev = world.tick;
        world.begin_change_frame(prev);
        {
            let mut q = world.query_mut::<&mut Transform>();
            q.get_mut(moving).unwrap().position = gizmo_math::Vec3::new(5.0, 0.0, 0.0);
        }
        TransformSyncSystem.run(&world, 0.0);
        assert_eq!(
            changed(&world),
            vec![moving.id()],
            "the sync stamped a transform nobody moved"
        );
        let m = world
            .query::<&Transform>()
            .get(moving)
            .unwrap()
            .local_matrix;
        assert_eq!(
            m.w_axis.truncate(),
            gizmo_math::Vec3::new(5.0, 0.0, 0.0),
            "the moved matrix was not rebuilt"
        );
    }

    /// The visited bitset answers like `HashSet::insert`: fresh once, then not; ids in different
    /// words and far apart do not disturb each other; the count is of distinct ids.
    #[test]
    fn the_visited_bitset_answers_like_a_set() {
        let mut v = VisitedIds::default();
        assert!(v.insert(3));
        assert!(!v.insert(3));
        assert!(v.insert(64));
        assert!(v.insert(100_000));
        assert!(!v.insert(64));
        assert!(v.insert(63));
        assert_eq!(v.count, 4);
    }

    /// T17 — the other direction: a node that DID move must still be stamped, and its
    /// siblings must not be. Over-eager suppression here is the invisible-geometry bug.
    #[test]
    fn propagate_stamps_a_moved_global_transform() {
        let mut world = World::new();
        let chains = spawn_chain(&mut world, 5);
        propagate_in_new_frame(&mut world);
        propagate_in_new_frame(&mut world);
        assert!(changed_globals(&world).is_empty(), "premise: settled");

        // Move ONE leaf (a grandchild — no children of its own, so exactly one node moves).
        let moved = chains[2][2];
        {
            let mut q = world.query_mut::<&mut Transform>();
            if let Some(mut t) = q.get_mut(moved) {
                t.position.x += 10.0;
                t.update_local_matrix();
            }
        }

        propagate_in_new_frame(&mut world);
        assert_eq!(
            changed_globals(&world),
            vec![moved],
            "exactly the entity that moved must be stamped — no more, and above all no fewer"
        );
    }

    /// T18 — the compare is on the COMPUTED WORLD matrix, not the local one: a child whose
    /// own `Transform` is untouched still lands somewhere new when its parent moves.
    ///
    /// Comparing locals instead would leave every descendant of a moving object stale.
    #[test]
    fn a_moved_parent_restamps_its_unmoved_children() {
        let mut world = World::new();
        let chains = spawn_chain(&mut world, 3);
        propagate_in_new_frame(&mut world);
        propagate_in_new_frame(&mut world);
        assert!(changed_globals(&world).is_empty(), "premise: settled");

        let [root, child, grand] = chains[1];
        {
            let mut q = world.query_mut::<&mut Transform>();
            if let Some(mut t) = q.get_mut(root) {
                t.position.z -= 25.0;
                t.update_local_matrix();
            }
        }

        propagate_in_new_frame(&mut world);
        let mut expect = vec![root, child, grand];
        expect.sort_unstable();
        assert_eq!(
            changed_globals(&world),
            expect,
            "a moving root must restamp its whole subtree: the child's LOCAL matrix is \
             unchanged, its WORLD matrix is not"
        );
    }

    /// Incremental propagation (`PropagationState`) leaves every `GlobalTransform` where a full run puts it:
    /// a few hundred random steps on a small forest — spawning, parenting, unparenting, moving, a
    /// `GlobalTransform` added late, bodies given and taken, despawns — each followed by an incremental run
    /// and then a full one, which must change nothing. And it does skip: a frame that touched nothing finds
    /// no tree to walk.
    #[test]
    fn an_incremental_run_leaves_every_global_where_a_full_run_does() {
        use crate::math::{Quat, Vec3};
        use gizmo_core::hierarchy::HierarchyExt;
        let mut rng = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move |n: usize| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng % n as u64) as usize
        };
        let globals = |world: &World| -> Vec<(Entity, crate::math::Mat4)> {
            let mut all: Vec<_> = world
                .query::<(Entity, &GlobalTransform)>()
                .iter()
                .map(|(e, g)| (e, g.matrix))
                .collect();
            all.sort_unstable_by_key(|(e, _)| *e);
            all
        };
        let mut world = World::new();
        let mut alive: Vec<Entity> = Vec::new();
        let mut skipped = 0;
        for step in 0..600 {
            world.tick += 1;
            let pick =
                |next: &mut dyn FnMut(usize) -> usize, alive: &[Entity]| alive[next(alive.len())];
            match if alive.len() < 4 { 0 } else { next(9) } {
                0 | 1 => {
                    let e = world.spawn();
                    let at = Vec3::new(next(20) as f32, next(5) as f32, next(20) as f32);
                    world.add_component(
                        e,
                        Transform::new(at).with_rotation(Quat::from_rotation_y(next(7) as f32)),
                    );
                    if next(4) != 0 {
                        world.add_component(e, GlobalTransform::default());
                    }
                    if !alive.is_empty() && next(2) == 0 {
                        let parent = pick(&mut next, &alive);
                        world.add_child(parent, e);
                    }
                    alive.push(e);
                }
                2 | 3 => {
                    let e = pick(&mut next, &alive);
                    if let Some(mut t) = world.query_mut::<&mut Transform>().get_mut(e) {
                        t.set_position(Vec3::new(next(30) as f32, 0.0, next(30) as f32));
                    }
                }
                4 => {
                    let (parent, child) = (pick(&mut next, &alive), pick(&mut next, &alive));
                    world.add_child(parent, child);
                }
                5 => {
                    let child = pick(&mut next, &alive);
                    if let Some(parent) = world
                        .get::<gizmo_core::component::Parent>(child)
                        .map(|p| p.0)
                    {
                        world.remove_child(parent, child);
                    }
                }
                6 => {
                    let e = pick(&mut next, &alive);
                    if world.get::<GlobalTransform>(e).is_none() {
                        world.add_component(e, GlobalTransform::default());
                    }
                }
                7 => {
                    #[cfg(feature = "physics")]
                    {
                        let e = pick(&mut next, &alive);
                        if world.get::<crate::physics::RigidBody>(e).is_some() {
                            world.remove_component::<crate::physics::RigidBody>(e);
                        } else {
                            world.add_component(e, crate::physics::RigidBody::new(1.0, true));
                        }
                    }
                }
                _ => {
                    let i = next(alive.len());
                    let e = alive.swap_remove(i);
                    world.despawn_recursive(e);
                    alive.retain(|&a| world.is_alive(a));
                }
            }
            TransformSyncSystem.run(&world, 0.0);
            propagate_transforms(&mut world);
            let incremental = globals(&world);
            world.get_resource_mut::<PropagationState>().unwrap().since = None;
            TransformPropagateSystem.run(&world, 0.0);
            assert_eq!(
                incremental,
                globals(&world),
                "step {step}: a full run moved what the incremental one left"
            );

            // Two more frames with nothing touched: the first still sees this step's writes (they share the
            // tick it kept one short of), the second finds no tree to walk.
            world.tick += 1;
            propagate_transforms(&mut world);
            world.tick += 1;
            if let Some(roots) = {
                let s = world.get_resource::<PropagationState>().unwrap();
                dirty_roots(
                    &world,
                    s.since.unwrap(),
                    s.bodies,
                    world.query::<&Body>().iter().count(),
                )
            } {
                skipped += usize::from(roots.count == 0);
            }
        }
        assert_eq!(
            skipped, 600,
            "a frame that touched nothing still found trees to walk"
        );
    }
}
