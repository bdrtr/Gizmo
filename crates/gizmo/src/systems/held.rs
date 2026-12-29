//! **Two characters that move as one.** [`hold`] fixes one character to another — grappled, arm in
//! arm, carried on a back — at a place from the holder, or from one of the holder's bones; from then
//! on it is where the holder is drawn, frame by frame, and its clip keeps the holder's time.
//! [`let_go`] sets it down on its own feet.
//!
//! Two character controllers walked side by side slide against each other, a step apart at every
//! turn, and a clip made for two came apart in a second: each played on its own clock, from its own
//! frame.
//!
//! ```no_run
//! use gizmo::prelude::*;
//! use gizmo::systems::held::{hold, let_go, Hold};
//!
//! fn lift(world: &mut World, bearer: Entity, hurt: Entity) {
//!     // On the bearer's back, going with the chest as it sways.
//!     let back = Hold::at(Vec3::new(0.0, 0.25, -0.3)).with_bone("mixamorig:Spine2");
//!     hold(world, hurt, bearer, &back);
//! }
//!
//! fn set_down(world: &mut World, hurt: Entity) {
//!     let_go(world, hurt);
//! }
//! ```
//!
//! What each of them plays is the game's to say: a clip made for two is started on both, with the
//! [`Hold`] at the place the second had from the first when it was made (nothing, when both were made
//! round one origin). A hand that must lie on a shoulder is an
//! [`IkChains`](crate::renderer::ik::IkChains) on top, as any reach is.

use crate::core::component::Parent;
use crate::core::{Entity, World};
use crate::math::{Mat4, Quat, Vec3};
use gizmo_physics_core::components::CharacterController;
use gizmo_physics_core::{Collider, Transform};
use gizmo_physics_rigid::components::{RigidBody, Velocity};

/// Where and how one character is held — see the [module](self).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Hold {
    /// Where the held one's origin is, in the holder's own space.
    pub position: Vec3,
    /// How it is turned there.
    pub rotation: Quat,
    /// The holder's bone it goes with, by the joint's name. `position` is then still where it is from
    /// the holder **in its bind pose**, and what the clip has moved the bone since moves it too.
    pub bone: Option<String>,
    /// Seconds it takes from where it stands to where it is held (0.2).
    pub ease: f32,
    /// Its clip is at the time the holder's is, every frame. For a clip made for two; off
    /// ([`on_its_own_time`](Self::on_its_own_time)), it plays by its own clock.
    pub in_time: bool,
}

impl Hold {
    /// Held at `position` in the holder's space, turned as it is, in 0.2 s, in time with it.
    #[must_use]
    pub fn at(position: Vec3) -> Self {
        Self {
            position,
            rotation: Quat::IDENTITY,
            bone: None,
            ease: 0.2,
            in_time: true,
        }
    }

    /// Turned by `rotation` from the holder: half round, to face it.
    #[must_use]
    pub fn turned(mut self, rotation: Quat) -> Self {
        self.rotation = rotation;
        self
    }

    /// Going with a bone — see [`bone`](Self::bone).
    #[must_use]
    pub fn with_bone(mut self, joint: &str) -> Self {
        self.bone = Some(joint.to_owned());
        self
    }

    /// There after `seconds`; 0, at once.
    #[must_use]
    pub fn eased(mut self, seconds: f32) -> Self {
        self.ease = seconds;
        self
    }

    /// Playing by its own clock — see [`in_time`](Self::in_time).
    #[must_use]
    pub fn on_its_own_time(mut self) -> Self {
        self.in_time = false;
        self
    }
}

/// A character another one holds. [`hold`] puts it on, [`let_go`] takes it off.
#[derive(Clone)]
pub struct Held {
    /// Who holds it.
    pub by: Entity,
    /// Where and how; may be changed while held (it is there at once).
    pub hold: Hold,
    /// Where it stood from the holder when it was taken, and how long ago.
    from: (Vec3, Quat),
    since: f32,
    was: Mover,
}

gizmo_core::impl_component!(Held);

/// What moves an entity by itself, taken off one that something else moves for a while.
#[derive(Clone, Default)]
pub(super) struct Mover {
    character: Option<CharacterController>,
    body: Option<RigidBody>,
    collider: Option<Collider>,
    velocity: Option<Velocity>,
}

impl Mover {
    /// Takes it off `entity`.
    pub(super) fn take(world: &mut World, entity: Entity) -> Self {
        let was = Self {
            character: world.get::<CharacterController>(entity).cloned(),
            body: world.get::<RigidBody>(entity).copied(),
            collider: world.get::<Collider>(entity).cloned(),
            velocity: world.get::<Velocity>(entity).copied(),
        };
        world.remove_component::<CharacterController>(entity);
        world.remove_component::<RigidBody>(entity);
        world.remove_component::<Collider>(entity);
        world.remove_component::<Velocity>(entity);
        was
    }

    /// How fast it was moving.
    #[cfg(feature = "render")]
    pub(super) fn speed(&self) -> Vec3 {
        self.velocity.as_ref().map_or(Vec3::ZERO, |v| v.linear)
    }

    /// Gives it back to `entity`, moving at `velocity`.
    pub(super) fn give_back(self, world: &mut World, entity: Entity, velocity: Vec3) {
        if let Some(mut c) = self.character {
            c.target_velocity = Vec3::ZERO;
            world.add_component(entity, c);
        }
        if let Some(mut c) = self.body {
            c.wake_up();
            world.add_component(entity, c);
        }
        if let Some(c) = self.collider {
            world.add_component(entity, c);
        }
        if self.velocity.is_some() {
            world.add_component(entity, Velocity::new(velocity));
        }
    }
}

/// `entity`'s world matrix as it is drawn: a body between two physics steps, between.
fn drawn(world: &World, entity: Entity) -> Option<Mat4> {
    let now = super::transform::world_matrix(world, entity)?;
    let local =
        |t: &Transform| Mat4::from_scale_rotation_translation(t.scale, t.rotation, t.position);
    let t = *world.get::<Transform>(entity)?;
    let between = super::interpolation::drawn_transform(world, entity)?;
    if between == t {
        return Some(now);
    }
    Some(now * local(&t).inverse() * local(&between))
}

/// How far the bone `hold` names is from where the model was bound, in `holder`'s own space.
#[cfg(feature = "render")]
fn moved_bone(world: &World, holder: Entity, hold: &Hold) -> Option<Mat4> {
    let bone = hold.bone.as_ref()?;
    let skeleton = world.get::<crate::renderer::components::Skeleton>(holder)?;
    let joints = &skeleton.hierarchy.joints;
    let j = joints.iter().position(|j| j.name == *bone)?;
    let bind: Vec<Mat4> = joints.iter().map(|j| j.local_bind_transform).collect();
    let bind = skeleton.hierarchy.calculate_global_matrices(&bind);
    let now = skeleton.global_poses.get(j)?;
    Some(*now * bind[j].inverse())
}

/// Where what `holder` holds by `hold` hangs from: its place and turn, its size left out.
fn grip(world: &World, holder: Entity, hold: &Hold) -> Option<Mat4> {
    let place = drawn(world, holder)?;
    #[cfg(feature = "render")]
    let place = place * moved_bone(world, holder, hold).unwrap_or(Mat4::IDENTITY);
    #[cfg(not(feature = "render"))]
    let _ = hold;
    let (_, rotation, position) = place.to_scale_rotation_translation();
    Some(Mat4::from_rotation_translation(
        rotation.normalize(),
        position,
    ))
}

/// Has `holder` hold `held` as `how` says, from where it stands now. Held already, by it or another,
/// it is taken over from there.
///
/// What moved `held` — its `CharacterController`, `RigidBody`, `Collider` and `Velocity` — is taken off
/// until [`let_go`], so the two do not push each other: the holder's collider stands for both.
///
/// Whether it does: not when either has no `Transform`, and not when `holder` is itself held by `held`,
/// however many hold each other between them.
pub fn hold(world: &mut World, held: Entity, holder: Entity, how: &Hold) -> bool {
    let mut above = Some(holder);
    while let Some(e) = above {
        if e == held {
            return false;
        }
        above = world.get::<Held>(e).map(|h| h.by);
    }
    let (Some(grip), Some(at)) = (grip(world, holder, how), drawn(world, held)) else {
        return false;
    };
    let from = grip.inverse() * at;
    let (_, rotation, position) = from.to_scale_rotation_translation();
    let before = world.get::<Held>(held).map(|h| h.was.clone());
    let was = match before {
        Some(was) => was,
        None => Mover::take(world, held),
    };
    world.add_component(
        held,
        Held {
            by: holder,
            hold: how.clone(),
            from: (position, rotation.normalize()),
            since: 0.0,
            was,
        },
    );
    true
}

/// Sets `held` down where it is, upright, moving as its holder does, with what moved it before. Does
/// nothing to one nobody holds. One whose holder is gone is let go of by itself.
pub fn let_go(world: &mut World, held: Entity) {
    let Some(was) = world.get::<Held>(held).cloned() else {
        return;
    };
    world.remove_component::<Held>(held);
    if let Some(at) = super::transform::world_matrix(world, held) {
        let (_, rotation, position) = at.to_scale_rotation_translation();
        let ahead = rotation * Vec3::Z;
        let upright = Quat::from_rotation_y(ahead.x.atan2(ahead.z));
        place(world, held, position, upright);
    }
    let velocity = world
        .get::<Velocity>(was.by)
        .map_or(Vec3::ZERO, |v| v.linear);
    was.was.give_back(world, held, velocity);
}

/// Puts `entity` at a place in the world, its size kept, and its world matrix and those under it.
fn place(world: &mut World, entity: Entity, position: Vec3, rotation: Quat) {
    let above = world
        .get::<Parent>(entity)
        .map(|p| p.0)
        .and_then(|p| super::transform::world_matrix(world, p))
        .unwrap_or(Mat4::IDENTITY);
    let (_, turned, _) = above.to_scale_rotation_translation();
    if let Some(mut t) = world.query_mut::<&mut Transform>().get_mut(entity) {
        t.position = above.inverse().transform_point3(position);
        t.rotation = (turned.inverse() * rotation).normalize();
        t.update_local_matrix();
    }
    if let Some(matrix) = super::transform::world_matrix(world, entity) {
        super::transform::refresh_world_matrices(world, vec![(entity, matrix)]);
    }
}

/// Puts everyone [held](hold) where they are held, `dt` seconds after the last time — holders before
/// whom they hold. The renderer runs it once a frame, after the clips. A server that draws nothing
/// calls it after its step; there is no pose there, and a [bone](Hold::bone) is where it was bound.
pub fn place_held(world: &mut World, dt: f32) {
    let mut waiting: Vec<(Entity, Held)> = world
        .query::<(Entity, &Held)>()
        .iter()
        .map(|(e, h)| (e, h.clone()))
        .collect();
    while !waiting.is_empty() {
        let ids: Vec<Entity> = waiting.iter().map(|(e, _)| *e).collect();
        let (later, now): (Vec<_>, Vec<_>) = waiting
            .into_iter()
            .partition(|(_, held)| ids.contains(&held.by));
        if now.is_empty() {
            break; // (`hold` lets nobody hold in a ring.)
        }
        for (entity, held) in now {
            let grip = match world.is_alive(held.by) {
                true => grip(world, held.by, &held.hold),
                false => None,
            };
            let Some(grip) = grip else {
                let_go(world, entity);
                continue;
            };
            let since = held.since + dt;
            let part = if held.hold.ease > 0.0 {
                (since / held.hold.ease).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let part = part * part * (3.0 - 2.0 * part);
            let position = held.from.0.lerp(held.hold.position, part);
            let rotation = held.from.1.slerp(held.hold.rotation, part);
            let (_, turned, _) = grip.to_scale_rotation_translation();
            place(
                world,
                entity,
                grip.transform_point3(position),
                (turned * rotation).normalize(),
            );
            if let Some(mut h) = world.query_mut::<&mut Held>().get_mut(entity) {
                h.since = since;
            }
        }
        waiting = later;
    }
}

/// Sets the clip of everyone [held in time](Hold::in_time) to where its holder's is, before both are
/// advanced: a state machine's by a state machine's — the state coming in, while one fades — a
/// player's by a player's.
#[cfg(feature = "render")]
pub fn keep_held_in_time(world: &mut World) {
    use crate::renderer::components::{AnimationPlayer, AnimationStateMachine};
    let pairs: Vec<(Entity, Entity)> = world
        .query::<(Entity, &Held)>()
        .iter()
        .filter(|(_, h)| h.hold.in_time)
        .map(|(e, h)| (e, h.by))
        .collect();
    for (held, holder) in pairs {
        let time = world.get::<AnimationStateMachine>(holder).map(|m| {
            m.active_blend
                .as_ref()
                .map_or(m.current_time, |blend| blend.to_time)
        });
        let machine = world.query_mut::<&mut AnimationStateMachine>();
        let mut machine = machine;
        if let (Some(time), Some(mut m)) = (time, machine.get_mut(held)) {
            match &mut m.active_blend {
                Some(blend) => blend.to_time = time,
                None => m.current_time = time,
            }
        }
        drop(machine);
        let time = world.get::<AnimationPlayer>(holder).map(|p| p.current_time);
        let mut players = world.query_mut::<&mut AnimationPlayer>();
        if let (Some(time), Some(mut p)) = (time, players.get_mut(held)) {
            p.current_time = time;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::hierarchy::HierarchyExt;
    use gizmo_physics_core::components::GlobalTransform;
    use gizmo_physics_rigid::world::PhysicsWorld;

    fn character(world: &mut World, at: Vec3) -> Entity {
        let e = world.spawn();
        world.add_component(e, Transform::new(at));
        world.add_component(e, GlobalTransform::default());
        world.add_component(e, Velocity::default());
        world.add_component(e, Collider::capsule(0.3, 0.6));
        world.add_component(e, CharacterController::default());
        e
    }

    fn put(world: &mut World, e: Entity, at: Vec3, turn: f32) {
        let mut transforms = world.query_mut::<&mut Transform>();
        let mut t = transforms.get_mut(e).unwrap();
        t.position = at;
        t.rotation = Quat::from_rotation_y(turn);
    }

    /// **The two do not drift.** Carried through a walk that turns, the held one is at its place from
    /// the holder on every frame once it is there — what hangs on it too — and gets there without a
    /// jump; set down it stands upright with its controller, and it is let go of when the holder is gone.
    #[test]
    fn the_held_one_goes_where_the_holder_goes() {
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        let bearer = character(&mut world, Vec3::ZERO);
        let hurt = character(&mut world, Vec3::new(0.0, 0.0, 1.0));
        let hat = world.spawn();
        world.add_component(hat, Transform::new(Vec3::Y * 1.8));
        world.add_component(hat, GlobalTransform::default());
        world.add_child(hurt, hat);
        let how = Hold::at(Vec3::new(0.4, 0.5, -0.3)).turned(Quat::from_rotation_x(0.5));

        assert!(hold(&mut world, hurt, bearer, &how));
        assert!(
            !hold(&mut world, bearer, hurt, &how),
            "they hold each other"
        );
        assert!(world.get::<CharacterController>(hurt).is_none());
        assert!(world.get::<Collider>(hurt).is_none());
        let mut before = Vec3::new(0.0, 0.0, 1.0);
        for frame in 1..=120 {
            let turn = frame as f32 * 0.03;
            let at = Vec3::new(turn.sin(), 0.0, turn.cos() - 1.0) * 2.0;
            put(&mut world, bearer, at, turn);
            place_held(&mut world, 1.0 / 60.0);
            let now = *world.get::<Transform>(hurt).unwrap();
            assert!(now.position.distance(before) < 0.25, "{frame}: it jumped");
            before = now.position;
            if frame >= 13 {
                let turned = Quat::from_rotation_y(turn);
                let wanted = at + turned * how.position;
                assert!(now.position.distance(wanted) < 1e-4, "{frame}");
                assert!(now.rotation.angle_between(turned * how.rotation) < 2e-3);
                let hat = world.get::<GlobalTransform>(hat).unwrap().matrix.w_axis;
                let wanted = wanted + turned * how.rotation * (Vec3::Y * 1.8);
                assert!(hat.truncate().distance(wanted) < 1e-3, "{frame}: the hat");
            }
        }

        let_go(&mut world, hurt);
        let set_down = *world.get::<Transform>(hurt).unwrap();
        assert!((set_down.rotation * Vec3::Y).distance(Vec3::Y) < 1e-4);
        assert!(set_down.position.distance(before) < 1e-4);
        assert!(world.get::<CharacterController>(hurt).is_some());
        assert!(world.get::<Collider>(hurt).is_some());

        assert!(hold(&mut world, hurt, bearer, &how));
        world.despawn(bearer);
        place_held(&mut world, 1.0 / 60.0);
        assert!(world.get::<Held>(hurt).is_none(), "held by nobody");
        assert!(world.get::<CharacterController>(hurt).is_some());
    }

    /// Whoever holds one that holds another is placed first, whatever the order they were taken in.
    #[test]
    fn a_chain_is_placed_from_its_head() {
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        let [last, middle, head] = [0.0, 1.0, 2.0].map(|x| character(&mut world, Vec3::X * x));
        let how = Hold::at(Vec3::Z).eased(0.0);
        assert!(hold(&mut world, last, middle, &how));
        assert!(hold(&mut world, middle, head, &how));
        for step in 0..5 {
            put(&mut world, head, Vec3::X * step as f32, 0.0);
            place_held(&mut world, 1.0 / 60.0);
            let at = |e: Entity| world.get::<Transform>(e).unwrap().position;
            assert_eq!(at(last), at(head) + Vec3::Z * 2.0);
        }
    }

    /// **A walking holder drawn between two steps has the held one drawn there with it**, not at the
    /// step's end.
    #[test]
    fn it_is_held_where_the_holder_is_drawn() {
        use super::super::interpolation::InterpolationHistory;
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        let holder = character(&mut world, Vec3::ZERO);
        let held = character(&mut world, Vec3::Z);
        assert!(hold(
            &mut world,
            held,
            holder,
            &Hold::at(Vec3::Z).eased(0.0)
        ));
        let mut history = InterpolationHistory::default();
        history.begin_step(&world);
        put(&mut world, holder, Vec3::X, 0.0);
        history.end_step(&world);
        history.set_alpha(0.25);
        world.insert_resource(history);
        place_held(&mut world, 1.0 / 144.0);
        let at = world.get::<GlobalTransform>(held).unwrap().matrix.w_axis;
        assert!(
            at.truncate().distance(Vec3::new(0.25, 0.0, 1.0)) < 1e-5,
            "{at}"
        );
    }

    /// **A clip for two is one clip**: begun a third of a second apart, the held one's is at the
    /// holder's frame, through a fade too — and by its own clock when told.
    #[cfg(feature = "render")]
    #[test]
    fn their_clips_keep_one_time() {
        use crate::renderer::components::AnimationStateMachine;
        use crate::renderer::{AnimationClip, AnimationState, AnimationTransition};
        let clip = |name: &str| AnimationClip {
            name: name.into(),
            duration: 2.0,
            translations: Vec::new(),
            rotations: Vec::new(),
            scales: Vec::new(),
            markers: Vec::new(),
        };
        let machine = || {
            AnimationStateMachine::new(
                "stand",
                std::sync::Arc::from(vec![clip("stand"), clip("grapple")]),
                vec![
                    AnimationState::clip("stand", 0),
                    AnimationState::clip("grapple", 1),
                ],
                vec![AnimationTransition {
                    from: "stand".into(),
                    to: "grapple".into(),
                    blend_duration: 0.25,
                    trigger: Some("grapple".into()),
                    has_exit_time: false,
                }],
            )
        };
        for in_time in [true, false] {
            let mut world = World::new();
            world.insert_resource(PhysicsWorld::new());
            let holder = character(&mut world, Vec3::ZERO);
            let held = character(&mut world, Vec3::Z);
            world.add_component(holder, machine());
            world.add_component(held, machine());
            let mut how = Hold::at(Vec3::Z);
            how.in_time = in_time;
            hold(&mut world, held, holder, &how);
            let time = |world: &World, e: Entity| {
                let m = world.get::<AnimationStateMachine>(e).unwrap();
                m.active_blend
                    .as_ref()
                    .map_or(m.current_time, |b| b.to_time)
            };
            for frame in 0..90 {
                for (e, begins) in [(holder, 5), (held, 25)] {
                    if frame == begins {
                        let mut machines = world.query_mut::<&mut AnimationStateMachine>();
                        machines.get_mut(e).unwrap().trigger("grapple");
                    }
                }
                keep_held_in_time(&mut world);
                for mut m in world.query_mut::<&mut AnimationStateMachine>().iter_mut() {
                    let _ = m.advance(1.0 / 60.0);
                }
                if frame > 27 {
                    let apart = (time(&world, holder) - time(&world, held)).abs();
                    assert_eq!(apart < 1e-4, in_time, "{frame}: {apart} s");
                }
            }
        }
    }

    /// Held by a bone, it goes as the bone does, whatever the model's own scale.
    #[cfg(feature = "render")]
    #[test]
    fn held_by_a_bone_it_goes_with_the_bone() {
        use crate::renderer::{SkeletonHierarchy, SkeletonJoint};
        let _gpu = crate::test_gpu::gpu_lock();
        if !pollster::block_on(crate::renderer::Renderer::headless_adapter_available()) {
            eprintln!("skipping: no usable GPU adapter");
            return;
        }
        let renderer = pollster::block_on(crate::test_gpu::headless_renderer(64, 64));
        let joint = |name: &str, i, parent_index, at: Vec3| SkeletonJoint {
            name: name.into(),
            node_index: i,
            inverse_bind_matrix: Mat4::IDENTITY,
            parent_index,
            local_bind_transform: Mat4::from_translation(at),
            bind_translation: at,
            bind_rotation: Quat::IDENTITY,
            bind_scale: Vec3::ONE,
        };
        // A chest a metre up, in centimetres.
        let hierarchy = std::sync::Arc::new(SkeletonHierarchy {
            joints: vec![
                joint("hips", 0, None, Vec3::ZERO),
                joint("chest", 1, Some(0), Vec3::Y * 100.0),
            ],
            root_transform: Mat4::from_scale(Vec3::splat(0.01)),
        });
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        let bearer = character(&mut world, Vec3::X * 5.0);
        let hurt = character(&mut world, Vec3::ZERO);
        let mut skeleton = renderer.create_skeleton(hierarchy.clone());
        // The chest leans a quarter round, forwards.
        let lean = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
        let pose = [
            Mat4::IDENTITY,
            Mat4::from_rotation_translation(lean, Vec3::Y * 100.0),
        ];
        skeleton.global_poses = hierarchy.calculate_global_matrices(&pose);
        world.add_component(bearer, skeleton);
        // Half a metre over the chest: half a metre in front of it, once it leans.
        let how = Hold::at(Vec3::Y * 1.5).with_bone("chest").eased(0.0);
        assert!(hold(&mut world, hurt, bearer, &how));
        place_held(&mut world, 1.0 / 60.0);
        let t = *world.get::<Transform>(hurt).unwrap();
        assert!(
            t.position.distance(Vec3::new(5.0, 1.0, 0.5)) < 1e-4,
            "{t:?}"
        );
        assert!(t.rotation.angle_between(lean) < 1e-3);
        assert!(t.scale.distance(Vec3::ONE) < 1e-5);
    }
}
