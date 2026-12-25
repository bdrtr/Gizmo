//! Which entities are hidden this frame — including the ones hidden by an ancestor.
//!
//! # What was already true, and what the docs said
//!
//! [`IsHidden`](gizmo_core::component::IsHidden) has been honoured by **both** draw loops since
//! 2026-08-19, and it is a *full* hide: the entity is dropped before it becomes a draw item, so it
//! is not drawn and casts nothing. `docs/CAPABILITY_GAPS.md` claimed the opposite until 2026-08-24
//! — *"hiding means `ShadowCasting::Only`, which still casts a shadow"* — and `infinite_grid` said
//! the same, four days after the marker had been wired. Both were measured and corrected:
//! `hiding_an_object_removes_its_shadow_and_shadow_casting_only_keeps_it` renders the two side by
//! side, and an `IsHidden` cube gives a frame **0 pixels** different from having no cube at all
//! while `ShadowCasting::Only` leaves its shadow behind.
//!
//! # What was actually missing
//!
//! Inheritance. Both loops asked `hidden.contains(entity)` per entity, so hiding a parent left its
//! children drawn — measured at **1 886 of 2 946** pixels of a parent/child pair surviving the
//! parent being hidden. Hiding a composite object (a vehicle whose wheels are children) meant
//! walking the tree by hand and getting it wrong once.
//!
//! [`collect_hidden`] is the answer, computed once per frame and shared, because two answers to
//! "is this drawn" is exactly what the 2026-08-19 fix was about.
//!
//! # Lights
//!
//! A hidden light lights nothing (`collect_scene_lights` asks the same set). Until 2026-11-22 the
//! lights were not asked at all: a hidden lamp went on lighting the room from nothing, and so did
//! a deleted one, since the editor's delete hides what it deletes until the entity is collected.
//!
//! # Cost
//!
//! `O(hidden subtree)`, not `O(entities)`: it starts from the entities that carry the marker, so a
//! frame with nothing hidden allocates an empty set and visits nothing. The alternative — asking
//! each entity to walk its ancestors — is `O(entities × depth)` and pays on every frame whether
//! anything is hidden or not.

use gizmo_core::Entity;
use std::collections::HashSet;

use gizmo_core::component::{Children, IsHidden};
use gizmo_core::world::World;
use gizmo_core::Query;
use gizmo_renderer::components::{DrawDistance, OutOfDrawDistance};

/// Marks every entity with a [`DrawDistance`] that `camera` is out of the range of
/// (`OutOfDrawDistance`), and unmarks those it is back in range of: the distance is from the camera
/// to the entity's origin as its `GlobalTransform` has it, its own `Transform` failing that. Called
/// by the frame's preparation, after the transforms are settled; [`collect_hidden`] then hides the
/// marked ones with all below them.
pub fn keep_draw_distances(world: &mut World, camera: gizmo_math::Vec3) {
    let changes: Vec<(Entity, bool)> = judge_draw_distances(world, camera, 1.0)
        .into_iter()
        .filter(|(_, shown, shows)| shown != shows)
        .map(|(entity, _, shows)| (entity, shows))
        .collect();
    for (entity, shows) in changes {
        if shows {
            world.remove_component::<OutOfDrawDistance>(entity);
        } else {
            world.add_component(entity, OutOfDrawDistance);
        }
    }
}

/// Every entity with a [`DrawDistance`]: whether the frame's marks have it shown, and whether it shows
/// from `eye` with everything `times` as far off as it is.
fn judge_draw_distances(
    world: &World,
    eye: gizmo_math::Vec3,
    times: f32,
) -> Vec<(Entity, bool, bool)> {
    let placed = world.query::<&gizmo_physics_core::components::GlobalTransform>();
    let local = world.query::<&gizmo_physics_core::components::Transform>();
    let out = world.query::<&OutOfDrawDistance>();
    world
        .query::<(gizmo_core::Entity, &DrawDistance)>()
        .iter()
        .filter_map(|(entity, range)| {
            let at = placed
                .get(entity)
                .map(|g| g.matrix.w_axis.truncate())
                .or_else(|| local.get(entity).map(|t| t.position))?;
            let shown = out.get(entity).is_none();
            Some((
                entity,
                shown,
                range.shows((at - eye).length() * times, shown),
            ))
        })
        .collect()
}

/// Every entity that must not be drawn: those carrying `IsHidden`, those the frame's camera is out
/// of their `DrawDistance` of (`OutOfDrawDistance`, kept by [`keep_draw_distances`]), and
/// everything below them.
///
/// The two views are passed rather than a `&World` so the call site keeps naming `IsHidden` — the
/// gate `gizmo-studio/tests/render_parity.rs` asserts is in the *code* of both draw paths, on the
/// grounds that a path which deleted the check and kept the comment would otherwise pass.
///
/// A child that is no longer alive is skipped. Its id may belong to someone else by now, and that
/// stranger is not under the hidden entity.
#[must_use]
pub fn collect_hidden(world: &World, children: &Query<'_, &Children>) -> HashSet<Entity> {
    collect_hidden_seen(world, children, None)
}

/// [`collect_hidden`] for a view that keeps its own draw distances: with `seen`, an eye and a share of
/// the detail, a `DrawDistance` is asked about everything as if it stood `1 / detail` times as far from
/// that eye (`PlanarReflection::detail`), instead of the frame's marks being read. In an edge's band an
/// entity is as the frame has it, so a model and its stand-in still never show together.
pub(super) fn collect_hidden_seen(
    world: &World,
    children: &Query<'_, &Children>,
    seen: Option<(gizmo_math::Vec3, f32)>,
) -> HashSet<Entity> {
    let mut out: HashSet<Entity> = HashSet::new();
    let mut stack: Vec<Entity> = world
        .query::<(gizmo_core::Entity, &IsHidden)>()
        .iter()
        .map(|(entity, _)| entity)
        .collect();
    if let Some((eye, detail)) = seen {
        stack.extend(
            judge_draw_distances(world, eye, 1.0 / detail)
                .into_iter()
                .filter(|(_, _, shows)| !shows)
                .map(|(entity, ..)| entity),
        );
    } else {
        stack.extend(
            world
                .query::<(gizmo_core::Entity, &OutOfDrawDistance)>()
                .iter()
                .map(|(entity, _)| entity),
        );
    }
    // The set doubles as the visited set. A `Parent`/`Children` cycle should be impossible, but
    // "should be" is what makes an infinite loop in a render pass; descending only into ids the
    // set did not already have makes the walk terminate whatever the hierarchy looks like.
    while let Some(id) = stack.pop() {
        if !out.insert(id) {
            continue;
        }
        if let Some(kids) = children.get(id) {
            stack.extend(kids.0.iter().filter(|k| world.is_alive(**k)).copied());
        }
    }
    out
}

#[cfg(test)]
mod draw_distance_tests {
    use super::*;
    use gizmo_core::hierarchy::HierarchyExt;
    use gizmo_math::Vec3;
    use gizmo_physics_core::components::Transform;

    /// **A model within a distance and its stand-in beyond it are drawn one at a time**, with all
    /// below them: near, the stand-in and its child are hidden; far, the model and its child are;
    /// and in the band about the edge each stays as it was, whichever way the camera came.
    #[test]
    fn a_model_and_its_stand_in_change_places_at_the_edge() {
        let mut world = World::new();
        let near = world.spawn_bundle((Transform::new(Vec3::ZERO), DrawDistance::within(100.0)));
        let far = world.spawn_bundle((Transform::new(Vec3::ZERO), DrawDistance::beyond(100.0)));
        let (leaf, light) = (world.spawn(), world.spawn());
        world.add_child(near, leaf);
        world.add_child(far, light);
        let free = world.spawn_bundle((Transform::new(Vec3::ZERO),));
        let hidden_at = |world: &mut World, distance: f32| {
            keep_draw_distances(world, Vec3::new(distance, 0.0, 0.0));
            collect_hidden(world, &world.query::<&Children>())
        };
        let close = hidden_at(&mut world, 40.0);
        assert!(close.contains(&far) && close.contains(&light));
        assert!(!close.contains(&near) && !close.contains(&leaf) && !close.contains(&free));
        // Going out: unchanged in the band, changed past it.
        let leaving = hidden_at(&mut world, 102.0);
        assert!(
            leaving.contains(&far) && !leaving.contains(&near),
            "in the band, as it was"
        );
        let away = hidden_at(&mut world, 104.0);
        assert!(away.contains(&near) && away.contains(&leaf));
        assert!(!away.contains(&far) && !away.contains(&light) && !away.contains(&free));
        // Coming back: unchanged in the band again, changed past its near side.
        let returning = hidden_at(&mut world, 98.0);
        assert!(
            returning.contains(&near) && !returning.contains(&far),
            "in the band, as it was"
        );
        let back = hidden_at(&mut world, 96.0);
        assert!(back.contains(&far) && !back.contains(&near));
        // The rule itself.
        let ring = DrawDistance::between(10.0, 50.0);
        assert!(ring.shows(30.0, false) && !ring.shows(5.0, true) && !ring.shows(80.0, true));
        assert!(DrawDistance::beyond(10.0).shows(1.0e9, false));
        assert!(DrawDistance::within(10.0).shows(0.0, false));
    }

    /// **A view that keeps less of the detail has the stand-in sooner, and never both.** The camera
    /// near enough for the model, a view of two fifths of the detail shows the stand-in from the same
    /// place; at every distance exactly one of the two is hidden, in either's band too; and the
    /// frame's own marks are left as they were.
    #[test]
    fn a_view_of_less_detail_has_the_stand_in_sooner() {
        let mut world = World::new();
        let near = world.spawn_bundle((Transform::new(Vec3::ZERO), DrawDistance::within(100.0)));
        let far = world.spawn_bundle((Transform::new(Vec3::ZERO), DrawDistance::beyond(100.0)));
        for step in 0..150 {
            let eye = Vec3::new(step as f32, 0.0, 0.0);
            keep_draw_distances(&mut world, eye);
            let children = world.query::<&Children>();
            let frame = collect_hidden(&world, &children);
            let mirror = collect_hidden_seen(&world, &children, Some((eye, 0.4)));
            assert_eq!(
                mirror.contains(&near) as u8 + mirror.contains(&far) as u8,
                1,
                "one of the two at {step} m"
            );
            assert!(
                !(frame.contains(&near) && mirror.contains(&far)),
                "the mirror has more detail than the frame at {step} m"
            );
            if step == 60 {
                assert!(frame.contains(&far) && mirror.contains(&near));
            }
            if step == 30 {
                assert!(frame.contains(&far) && mirror.contains(&far));
            }
            assert_eq!(frame, collect_hidden(&world, &children));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_core::hierarchy::HierarchyExt;
    use gizmo_core::world::World;
    use gizmo_core::Entity;

    /// Builds `a -> b -> c` plus an unrelated `d`, and returns their ids in that order.
    fn chain(world: &mut World) -> [Entity; 4] {
        let a = world.spawn();
        let b = world.spawn();
        let c = world.spawn();
        let d = world.spawn();
        world.add_child(a, b);
        world.add_child(b, c);
        [a, b, c, d]
    }

    fn hidden_set(world: &World) -> HashSet<Entity> {
        collect_hidden(world, &world.query::<&Children>())
    }

    #[test]
    fn nothing_hidden_is_an_empty_set() {
        let mut world = World::new();
        chain(&mut world);
        assert!(hidden_set(&world).is_empty());
    }

    /// Hiding a parent hides everything under it, at any depth, and nothing else.
    ///
    /// The grandchild is the half that matters: a one-level implementation passes a
    /// parent-and-child test and leaves a wheel's bolt on screen.
    #[test]
    fn hiding_a_parent_hides_its_whole_subtree_and_no_sibling() {
        let mut world = World::new();
        let [a, b, c, d] = chain(&mut world);
        world.add_component(gizmo_core::entity::Entity::new(a.id(), 0), IsHidden);

        let set = hidden_set(&world);
        assert!(set.contains(&a), "the hidden entity itself");
        assert!(set.contains(&b), "its child");
        assert!(
            set.contains(&c),
            "its grandchild — a one-level walk stops here"
        );
        assert!(!set.contains(&d), "an unrelated entity was swept up");
    }

    /// Hiding a child does not hide its parent — inheritance runs one way.
    #[test]
    fn hiding_a_child_leaves_its_parent_alone() {
        let mut world = World::new();
        let [a, b, c, _] = chain(&mut world);
        world.add_component(gizmo_core::entity::Entity::new(b.id(), 0), IsHidden);

        let set = hidden_set(&world);
        assert!(!set.contains(&a));
        assert!(set.contains(&b) && set.contains(&c));
    }

    /// A cycle in the hierarchy terminates instead of hanging the render pass.
    ///
    /// `add_child` should make one impossible; this builds it by writing `Children` directly,
    /// because the guard is worth having precisely for the state nothing is supposed to produce.
    #[test]
    fn a_cycle_terminates() {
        let mut world = World::new();
        let a = world.spawn();
        let b = world.spawn();
        world.add_component(a, Children(vec![b]));
        world.add_component(b, Children(vec![a]));
        world.add_component(a, IsHidden);

        let set = hidden_set(&world);
        assert_eq!(
            set.len(),
            2,
            "both entities of the cycle, visited once each"
        );
    }

    /// **A dead child's id going to someone else does not hide them.** The list was raw ids, so the
    /// new entity read as a child of the hidden one and vanished from the frame.
    #[test]
    fn a_recycled_id_in_a_hidden_list_does_not_hide_a_stranger() {
        let mut world = World::new();
        let parent = world.spawn();
        let dead = world.spawn();
        world.despawn(dead);
        let stranger = world.spawn();
        assert_eq!(
            stranger.id(),
            dead.id(),
            "the id is recycled, which is the case being tested"
        );
        world.add_component(parent, Children(vec![dead]));
        world.add_component(parent, IsHidden);
        let hidden = hidden_set(&world);
        assert!(hidden.contains(&parent));
        assert!(
            !hidden.contains(&stranger),
            "the stranger was hidden through a dead child's id"
        );
    }
}
