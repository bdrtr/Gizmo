//! **A drawn character that falls as it stands.** [`fall`] takes a skinned model in whatever pose it
//! is in, gives it a body of eleven jointed capsules in that pose, and from then on the model is drawn
//! where they are: hit in the middle of a step, it goes down from the middle of that step.
//! [`stand_up`] takes the bodies away and the animation has the model again.
//!
//! `gizmo_physics_dynamics::spawn_ragdoll` builds a figure of its own, standing upright, that no
//! model follows: a game wanting a character to drop had to hide the model and show capsules.
//!
//! ```no_run
//! use gizmo::prelude::*;
//! use gizmo::systems::ragdoll::{fall, push, stand_up, RagdollFit};
//! use gizmo::physics::ragdoll::RagdollBoneType;
//!
//! fn shot(world: &mut World, victim: Entity, from: Vec3) {
//!     if fall(world, victim, &RagdollFit::default()).is_ok() {
//!         push(world, victim, RagdollBoneType::Torso, from * 60.0);
//!     }
//! }
//!
//! fn revived(world: &mut World, victim: Entity) {
//!     stand_up(world, victim);
//! }
//! ```
//!
//! # How the bodies are fitted
//!
//! The limbs are found among the skeleton's joints by name, in the spellings of the usual rigs
//! (Mixamo, Blender's `.L`/`.R`, Unreal, KayKit), or as [`RagdollFit::joints`] says. Where each joint
//! may bend is laid out in the model's **bind** pose — elbows forwards, knees backwards — so it holds
//! whatever pose the fall starts in. What no capsule stands for, fingers and a middle vertebra, keeps
//! the pose it had.
//!
//! The capsules of one figure, and of any two, do not collide with each other: a heap of bodies lies
//! flatter than it would, and costs a tenth as much.

use crate::core::component::Parent;
use crate::core::{Entity, World};
use crate::math::{Mat3, Mat4, Quat, Vec3};
use crate::renderer::components::{Skeleton, SkeletonHierarchy};
use gizmo_physics_core::components::{CharacterController, CollisionLayer, GlobalTransform};
use gizmo_physics_core::{BodyHandle, Collider, Transform};
use gizmo_physics_dynamics::ragdoll::RagdollBoneType as Bone;
use gizmo_physics_rigid::components::{RigidBody, Velocity};
use gizmo_physics_rigid::joints::{Joint, JointData};
use gizmo_physics_rigid::world::PhysicsWorld;

/// How [`fall`] fits a body to a model.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct RagdollFit {
    /// The figure's weight in kilograms (75), shared out among its parts as a person's is.
    pub mass: f32,
    /// How fast it is moving as it falls, on top of the entity's own `Velocity`, in m/s.
    pub velocity: Vec3,
    /// The collision layer its parts are on; what they collide with is every layer but this one.
    pub layer: u32,
    /// The model's joint for a part, where its name says too little to be found: part, joint name. The
    /// joint a part turns about — the shoulder for [`LeftUpperArm`](Bone::LeftUpperArm).
    pub joints: Vec<(Bone, String)>,
}

impl Default for RagdollFit {
    fn default() -> Self {
        Self {
            mass: 75.0,
            velocity: Vec3::ZERO,
            layer: 30,
            joints: Vec::new(),
        }
    }
}

impl RagdollFit {
    /// Moving at `velocity` as it falls — see [`velocity`](Self::velocity).
    #[must_use]
    pub fn with_velocity(mut self, velocity: Vec3) -> Self {
        self.velocity = velocity;
        self
    }

    /// `bone` turns about the joint called `name` — see [`joints`](Self::joints).
    #[must_use]
    pub fn with_joint(mut self, bone: Bone, name: &str) -> Self {
        self.joints.push((bone, name.to_owned()));
        self
    }
}

/// Why a model did not [`fall`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum RagdollError {
    /// The entity has no `Skeleton` or no `Transform`. A model's is on its root.
    NoSkeleton,
    /// The skeleton has no joint for this part that could be found by name
    /// ([`RagdollFit::with_joint`] names it).
    NoJoint(Bone),
    /// It is down already.
    Fallen,
}

impl std::fmt::Display for RagdollError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSkeleton => write!(f, "the entity has no skeleton to fall with"),
            Self::NoJoint(bone) => write!(f, "no joint of the skeleton is known for {bone:?}"),
            Self::Fallen => write!(f, "it has fallen already"),
        }
    }
}

impl std::error::Error for RagdollError {}

/// One part of a fitted figure, in the space the model is posed in unless it says otherwise.
#[derive(Debug, Clone)]
struct Part {
    bone: Bone,
    parent: Option<usize>,
    /// The skeleton's joint that goes where this part goes.
    joint: usize,
    /// The capsule in the world: where, how thick, how long between its caps' centres.
    place: Transform,
    radius: f32,
    half: f32,
    mass: f32,
    /// Where it hangs from its parent, in the world.
    pivot: Vec3,
    /// How far it bends there.
    bend: Bend,
    /// The joint's own pose in the capsule's frame, with the model's scale.
    attached: Mat4,
}

#[derive(Debug, Clone, Copy)]
enum Bend {
    /// About the frame's X, between two angles from straight.
    Hinge(f32, f32),
    /// Within a cone of this half angle round `rest` (relative rotation), turning by up to the other
    /// about `axis` (in the parent's frame).
    Cone {
        half: f32,
        twist: f32,
        rest: Quat,
        axis: Vec3,
    },
}

/// A model that is down: the bodies it is drawn by. [`fall`] puts it on, [`stand_up`] takes it off.
#[derive(Clone)]
pub struct FallenModel {
    /// Each part's body, joint, and the joint's pose in the body's frame.
    parts: Vec<(Bone, Entity, usize, Mat4)>,
    /// The pose it fell in, for the joints no part moves.
    pose: Vec<Mat4>,
    /// The first part's place from the entity's origin, in the world, as it fell.
    hips: Vec3,
    /// What moved the entity until it fell.
    was: Mover,
}

type Mover = (
    Option<CharacterController>,
    Option<RigidBody>,
    Option<Collider>,
    Option<Velocity>,
);

gizmo_core::impl_component!(FallenModel);

impl FallenModel {
    /// The body of `bone`: what a ray hit, what a hand drags.
    #[must_use]
    pub fn body(&self, bone: Bone) -> Option<Entity> {
        let part = self.parts.iter().find(|(b, ..)| *b == bone)?;
        Some(part.1)
    }

    /// Every body, the hips' first.
    pub fn bodies(&self) -> impl Iterator<Item = Entity> + '_ {
        self.parts.iter().map(|p| p.1)
    }
}

/// `name` without what exporters put round a joint's name: `mixamorig:LeftArm` and `left_arm` alike
/// are `leftarm`.
fn plain(name: &str) -> String {
    let name = name.rsplit([':', '/']).next().unwrap_or(name);
    let name = name.to_ascii_lowercase();
    let name = name.strip_prefix("mixamorig").unwrap_or(&name);
    name.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/// What the joint a part turns about is called, `side` for a limb; and, with `end`, the joint it ends at.
fn called(bone: Bone, end: bool) -> (Option<char>, &'static [&'static str]) {
    let of = |upper: &'static [&'static str], lower: &'static [&'static str]| match end {
        false => upper,
        true => lower,
    };
    const FOREARM: &[&str] = &["forearm", "lowerarm", "elbow"];
    const SHIN: &[&str] = &["lowerleg", "calf", "shin", "knee", "leg"];
    const HAND: &[&str] = &["hand", "wrist"];
    const FOOT: &[&str] = &["foot", "ankle"];
    const UPPER_ARM: &[&str] = &["upperarm", "uparm", "arm"];
    const THIGH: &[&str] = &["upleg", "upperleg", "thigh"];
    match bone {
        Bone::Pelvis => (None, &["hips", "pelvis", "hip"]),
        Bone::Head => (None, &["head"]),
        Bone::LeftUpperArm => (Some('l'), of(UPPER_ARM, FOREARM)),
        Bone::RightUpperArm => (Some('r'), of(UPPER_ARM, FOREARM)),
        Bone::LeftLowerArm => (Some('l'), of(FOREARM, HAND)),
        Bone::RightLowerArm => (Some('r'), of(FOREARM, HAND)),
        Bone::LeftUpperLeg => (Some('l'), of(THIGH, SHIN)),
        Bone::RightUpperLeg => (Some('r'), of(THIGH, SHIN)),
        Bone::LeftLowerLeg => (Some('l'), of(SHIN, FOOT)),
        Bone::RightLowerLeg => (Some('r'), of(SHIN, FOOT)),
        // The torso is found between the hips and the head, not by name.
        _ => (None, &[]),
    }
}

fn find(skeleton: &SkeletonHierarchy, bone: Bone, end: bool) -> Option<usize> {
    let (side, names) = called(bone, end);
    let joints: Vec<String> = skeleton.joints.iter().map(|j| plain(&j.name)).collect();
    let at = |name: &str| joints.iter().position(|j| j == name);
    names.iter().find_map(|name| match side {
        None => at(name),
        Some(side) => {
            let long = if side == 'l' { "left" } else { "right" };
            [
                format!("{long}{name}"),
                format!("{name}{long}"),
                format!("{name}{side}"),
                format!("{side}{name}"),
            ]
            .iter()
            .find_map(|n| at(n))
        }
    })
}

/// The rotation whose Y runs along `along` and whose X is what turning about swings `along` towards
/// `towards`.
fn frame(along: Vec3, towards: Vec3) -> Quat {
    let y = along.normalize_or(Vec3::Y);
    let x = y
        .cross(towards)
        .try_normalize()
        .unwrap_or_else(|| y.any_orthonormal_vector());
    Quat::from_mat3(&Mat3::from_cols(x, y, x.cross(y)))
}

fn turn_of(m: &Mat4) -> Quat {
    m.to_scale_rotation_translation().1
}

/// The figure for `skeleton` posed at `pose` (one matrix a joint, from its parent), standing at `model`.
fn figure(
    skeleton: &SkeletonHierarchy,
    pose: &[Mat4],
    model: Mat4,
    fit: &RagdollFit,
) -> Result<Vec<Part>, RagdollError> {
    let bind_pose: Vec<Mat4> = skeleton
        .joints
        .iter()
        .map(|j| j.local_bind_transform)
        .collect();
    let bind = skeleton.calculate_global_matrices(&bind_pose);
    let now: Vec<Mat4> = skeleton
        .calculate_global_matrices(pose)
        .iter()
        .map(|m| model * *m)
        .collect();
    let named = |bone: Bone, end: bool| {
        let given = fit.joints.iter().find(|(b, _)| !end && *b == bone);
        match given {
            Some((_, name)) => skeleton.joints.iter().position(|j| j.name == *name),
            None => find(skeleton, bone, end),
        }
        .ok_or(RagdollError::NoJoint(bone))
    };
    let at = |j: usize| bind[j].w_axis.truncate();
    let here = |j: usize| now[j].w_axis.truncate();

    let (hips, head) = (named(Bone::Pelvis, false)?, named(Bone::Head, false)?);
    // The spine: the joints from the head down to the hips, the lowest of them the torso's.
    let spine = match fit.joints.iter().any(|(b, _)| *b == Bone::Torso) {
        true => named(Bone::Torso, false)?,
        false => {
            let mut j = head;
            for _ in 0..skeleton.joints.len() {
                match skeleton.joints[j].parent_index {
                    Some(p) if p != hips => j = p,
                    _ => break,
                }
            }
            if j == head || skeleton.joints[j].parent_index != Some(hips) {
                return Err(RagdollError::NoJoint(Bone::Torso));
            }
            j
        }
    };
    // The model's own directions: up, its left, and so the way it faces.
    let thighs = [
        named(Bone::LeftUpperLeg, false)?,
        named(Bone::RightUpperLeg, false)?,
    ];
    let up = (at(head) - at(hips)).normalize_or(Vec3::Y);
    let left = at(thighs[0]) - at(thighs[1]);
    let left = (left - up * left.dot(up)).normalize_or(Vec3::X);
    let ahead = left.cross(up);
    let ankle = at(named(Bone::LeftLowerLeg, true)?);
    // As tall as somebody whose head joint is this far over the ankle; in the model's units, and
    // the world's.
    let tall = (at(head) - ankle).dot(up).abs() * 1.17;
    let scale = {
        let s = model.to_scale_rotation_translation().0.abs();
        (s.x + s.y + s.z) / 3.0
    };
    let size = tall * scale / 1.8;

    struct Limb {
        bone: Bone,
        parent: Option<usize>,
        joint: usize,
        /// In the bind pose, and now in the world.
        ends: [(Vec3, Vec3); 2],
        towards: Vec3,
        radius: f32,
        /// Further than its end by this much: a hand, a foot.
        past: f32,
        mass: f32,
    }
    let follow = |j: usize, p: Vec3| (p, (now[j] * bind[j].inverse()).transform_point3(p));
    let of = |j: usize| (at(j), here(j));
    let crown = follow(head, at(head) + up * tall * 0.12);
    let mut limbs = vec![
        Limb {
            bone: Bone::Pelvis,
            parent: None,
            joint: hips,
            ends: [
                follow(
                    hips,
                    (at(thighs[0]) + at(thighs[1])) * 0.5 - up * tall * 0.02,
                ),
                of(spine),
            ],
            towards: ahead,
            radius: 0.13,
            past: 0.0,
            mass: 0.2,
        },
        Limb {
            bone: Bone::Torso,
            parent: Some(0),
            joint: spine,
            ends: [of(spine), of(head)],
            towards: ahead,
            radius: 0.14,
            past: -0.08,
            mass: 0.333,
        },
        Limb {
            bone: Bone::Head,
            parent: Some(1),
            joint: head,
            ends: [of(head), crown],
            towards: ahead,
            radius: 0.1,
            past: 0.0,
            mass: 0.067,
        },
    ];
    for (upper, lower, arm) in [
        (Bone::LeftUpperArm, Bone::LeftLowerArm, true),
        (Bone::RightUpperArm, Bone::RightLowerArm, true),
        (Bone::LeftUpperLeg, Bone::LeftLowerLeg, false),
        (Bone::RightUpperLeg, Bone::RightLowerLeg, false),
    ] {
        let (top, middle) = (named(upper, false)?, named(lower, false)?);
        let end = named(lower, true)?;
        let towards = if arm { ahead } else { -ahead };
        let place = limbs.len();
        limbs.push(Limb {
            bone: upper,
            parent: Some(if arm { 1 } else { 0 }),
            joint: top,
            ends: [of(top), of(middle)],
            towards,
            radius: if arm { 0.05 } else { 0.075 },
            past: 0.0,
            mass: if arm { 0.04 } else { 0.08 },
        });
        limbs.push(Limb {
            bone: lower,
            parent: Some(place),
            joint: middle,
            ends: [of(middle), of(end)],
            towards,
            radius: if arm { 0.045 } else { 0.06 },
            past: 0.08,
            mass: if arm { 0.0267 } else { 0.0533 },
        });
    }

    // Each part's frame in the bind pose, and now.
    let mut parts: Vec<Part> = Vec::new();
    let mut frames: Vec<Quat> = Vec::new();
    for limb in &limbs {
        let [(a, from), (b, to)] = limb.ends;
        let along = (b - a).normalize_or(up);
        let in_bind = frame(along, limb.towards);
        let turned = turn_of(&now[limb.joint]) * turn_of(&bind[limb.joint]).inverse();
        let mut turned = (turned * in_bind).normalize();
        let hinge = matches!(
            limb.bone,
            Bone::LeftLowerArm | Bone::RightLowerArm | Bone::LeftLowerLeg | Bone::RightLowerLeg
        );
        let mut bend = Bend::Hinge(-0.05, 2.4);
        if let Some(p) = limb.parent {
            if hinge {
                // Only what bends about the hinge: a forearm rolled by its clip stays rolled, in how
                // the joint sits in the capsule, instead of being wrung straight.
                let relative = parts[p].place.rotation.inverse() * turned;
                let about = Quat::from_xyzw(relative.x, 0.0, 0.0, relative.w);
                let about = if about.length_squared() > 1e-6 {
                    about.normalize()
                } else {
                    Quat::IDENTITY
                };
                turned = (parts[p].place.rotation * about).normalize();
            } else {
                // The middle of the cone, in the bind pose's directions: an arm half forwards and
                // down whether the model was bound with its arms out or hanging, a thigh forwards.
                let side = if (a - at(hips)).dot(left) >= 0.0 {
                    left
                } else {
                    -left
                };
                let (middle, half, twist) = match limb.bone {
                    Bone::Torso => (along, 0.5, 0.5),
                    Bone::Head => (along, 0.7, 0.9),
                    Bone::LeftUpperArm | Bone::RightUpperArm => {
                        (side * 0.8 - up * 0.5 + ahead * 0.6, 1.6, 1.3)
                    }
                    _ => (ahead * 0.65 - up + side * 0.15, 1.15, 0.6),
                };
                let rest =
                    (Quat::from_rotation_arc(along, middle.normalize()) * in_bind).normalize();
                bend = Bend::Cone {
                    half,
                    twist,
                    rest: (frames[p].inverse() * rest).normalize(),
                    axis: frames[p].inverse() * middle.normalize(),
                };
            }
        }
        frames.push(in_bind);
        let length = from.distance(to) + limb.past * size * 1.8;
        let radius = (limb.radius * size).min(length * 0.45).max(0.005);
        let direction = (to - from).normalize_or(turned * Vec3::Y);
        let place = Transform::new(from + direction * length * 0.5).with_rotation(turned);
        let frame_now = Mat4::from_rotation_translation(turned, place.position);
        parts.push(Part {
            bone: limb.bone,
            parent: limb.parent,
            joint: limb.joint,
            place,
            radius,
            half: (length * 0.5 - radius).max(0.01),
            mass: (limb.mass * fit.mass).max(0.05),
            pivot: from,
            bend,
            attached: frame_now.inverse() * now[limb.joint],
        });
    }
    Ok(parts)
}

/// The pose — one matrix a joint, from its parent — that puts each joint of `moved` where it is in the
/// world and leaves the others as they are in `pose`, for a model standing at `model`.
fn posed(
    skeleton: &SkeletonHierarchy,
    pose: &[Mat4],
    model: Mat4,
    moved: &[(usize, Mat4)],
) -> Vec<Mat4> {
    let to_model = model.inverse();
    let mut locals = pose.to_vec();
    // From the hips outwards: a part's parent has its place before the part is put from it.
    for &(joint, world) in moved {
        let wanted = to_model * world;
        let mut above = skeleton.root_transform;
        let mut chain = Vec::new();
        let mut j = skeleton.joints[joint].parent_index;
        while let Some(p) = j.filter(|&p| p < locals.len() && chain.len() < locals.len()) {
            chain.push(p);
            j = skeleton.joints[p].parent_index;
        }
        for p in chain.into_iter().rev() {
            above *= locals[p];
        }
        locals[joint] = above.inverse() * wanted;
    }
    locals
}

fn joint_to(part: &Part, parent: &Part, a: BodyHandle, b: BodyHandle) -> Joint {
    let local = |t: &Transform| t.rotation.inverse() * (part.pivot - t.position);
    let (at_a, at_b) = (local(&parent.place), local(&part.place));
    match part.bend {
        Bend::Hinge(low, high) => {
            let mut joint = Joint::hinge(a, b, at_a, at_b, Vec3::X);
            if let JointData::Hinge(data) = &mut joint.data {
                data.use_limits = true;
                (data.lower_limit, data.upper_limit) = (low, high);
            }
            joint
        }
        Bend::Cone {
            half,
            twist,
            rest,
            axis,
        } => {
            let mut joint = Joint::ball_socket(a, b, at_a, at_b);
            if let JointData::BallSocket(data) = &mut joint.data {
                data.use_cone_limit = true;
                data.cone_limit_angle = half;
                data.use_twist_limit = true;
                data.twist_axis = axis;
                (data.twist_lower, data.twist_upper) = (-twist, twist);
                data.compliance = 0.002;
                data.initial_relative_rotation = Some(rest);
            }
            joint
        }
    }
}

/// Gives `fallen`'s parts their bodies and joints in `world`, moving at `velocity`.
fn embody(world: &mut World, parts: &[Part], layer: u32, velocity: Vec3) -> Vec<Entity> {
    let bodies: Vec<Entity> = parts
        .iter()
        .map(|part| {
            let mut collider = Collider::capsule(part.radius, part.half);
            collider.collision_layer =
                CollisionLayer::new(layer).with_mask(!(1u32 << (layer & 31)));
            let mut body = RigidBody::new(part.mass, true);
            body.update_inertia_from_collider(&collider);
            // Muscle and cloth: it comes to rest, where bare hinges would swing on.
            body.angular_damping = 0.8;
            body.wake_up();
            let entity = world.spawn();
            world.add_component(entity, part.place);
            world.add_component(entity, GlobalTransform::default());
            world.add_component(entity, Velocity::new(velocity));
            world.add_component(entity, body);
            world.add_component(entity, collider);
            entity
        })
        .collect();
    if let Some(mut physics) = world.get_resource_mut::<PhysicsWorld>() {
        for (i, part) in parts.iter().enumerate() {
            if let Some(p) = part.parent {
                let handle = |i: usize| BodyHandle::from_id(bodies[i].id());
                physics
                    .joints
                    .push(joint_to(part, &parts[p], handle(p), handle(i)));
            }
        }
    }
    bodies
}

/// Lets the model whose root is `model` go down, from the pose it is drawn in and as fast as it is
/// moving (its `Velocity`, and [`RagdollFit::velocity`]).
///
/// What moved it until now — its `CharacterController`, `RigidBody`, `Collider` and `Velocity` — is
/// taken off, or the character's own capsule would stand among its limbs; [`stand_up`] gives it back.
/// Its clips go on playing unseen. The entity itself follows its hips about, so what is near it still
/// is, and it is culled where it lies.
///
/// # Errors
///
/// [`RagdollError`]; nothing is changed then.
pub fn fall(world: &mut World, model: Entity, fit: &RagdollFit) -> Result<(), RagdollError> {
    if world.get::<FallenModel>(model).is_some() {
        return Err(RagdollError::Fallen);
    }
    let matrix = super::transform::world_matrix(world, model).ok_or(RagdollError::NoSkeleton)?;
    let (parts, pose) = {
        let skeleton = world
            .get::<Skeleton>(model)
            .ok_or(RagdollError::NoSkeleton)?;
        let parts = figure(&skeleton.hierarchy, &skeleton.local_poses, matrix, fit)?;
        (parts, skeleton.local_poses.clone())
    };
    let was: Mover = (
        world.get::<CharacterController>(model).map(|c| c.clone()),
        world.get::<RigidBody>(model).map(|c| c.clone()),
        world.get::<Collider>(model).map(|c| c.clone()),
        world.get::<Velocity>(model).map(|c| c.clone()),
    );
    world.remove_component::<CharacterController>(model);
    world.remove_component::<RigidBody>(model);
    world.remove_component::<Collider>(model);
    world.remove_component::<Velocity>(model);
    let velocity = fit.velocity + was.3.as_ref().map_or(Vec3::ZERO, |v| v.linear);
    let bodies = embody(world, &parts, fit.layer, velocity);
    let hips = parts[0].place.position - matrix.w_axis.truncate();
    let parts = parts
        .iter()
        .zip(bodies)
        .map(|(p, body)| (p.bone, body, p.joint, p.attached))
        .collect();
    world.add_component(
        model,
        FallenModel {
            parts,
            pose,
            hips,
            was,
        },
    );
    Ok(())
}

/// Pushes one part of a [fallen](fall) model with `impulse`, in N·s: the blow it falls from. A fist is
/// some 20, a car several hundred. Does nothing to one that stands.
pub fn push(world: &mut World, model: Entity, bone: Bone, impulse: Vec3) {
    let body = world.get::<FallenModel>(model).and_then(|f| f.body(bone));
    let Some(body) = body else { return };
    let mass = world.get::<RigidBody>(body).map_or(1.0, |b| b.mass);
    if let Some(mut velocity) = world.query_mut::<&mut Velocity>().get_mut(body) {
        velocity.linear += impulse / mass;
    }
    if let Some(mut rigid) = world.query_mut::<&mut RigidBody>().get_mut(body) {
        rigid.wake_up();
    }
}

/// Takes a [fallen](fall) model's bodies away: it is drawn by its clips again, where its hips lay, and
/// moved by what moved it before. Fade into a clip that gets up. Does nothing to one that stands.
pub fn stand_up(world: &mut World, model: Entity) {
    let Some(fallen) = world.get::<FallenModel>(model).map(|f| f.clone()) else {
        return;
    };
    world.remove_component::<FallenModel>(model);
    forget(world, &fallen);
    let (character, body, collider, velocity) = fallen.was;
    if let Some(c) = character {
        world.add_component(model, c);
    }
    if let Some(c) = body {
        world.add_component(model, c);
    }
    if let Some(c) = collider {
        world.add_component(model, c);
    }
    if velocity.is_some() {
        world.add_component(model, Velocity::default());
    }
}

/// Despawns the bodies and their joints.
fn forget(world: &mut World, fallen: &FallenModel) {
    let ids: Vec<u32> = fallen.bodies().map(|e| e.id()).collect();
    if let Some(mut physics) = world.get_resource_mut::<PhysicsWorld>() {
        let ours = |h: BodyHandle| ids.contains(&h.id());
        physics
            .joints
            .retain(|j| !ours(j.entity_a) && !ours(j.entity_b));
    }
    for body in fallen.bodies() {
        world.despawn(body);
    }
}

/// The bodies of models that are gone, for [`pose_fallen_models`] to take away with them.
#[derive(Default)]
struct Fallen(Vec<(Entity, FallenModel)>);

/// Draws every [fallen](fall) model where its bodies are — between two physics steps, between — and
/// takes away the bodies of those despawned. The renderer runs it once a frame, after the clips and
/// before what reaches ([`IkChains`](crate::renderer::ik::IkChains)) or hangs on a bone.
pub fn pose_fallen_models(world: &mut World, queue: &wgpu::Queue) {
    let fallen: Vec<(Entity, FallenModel)> = world
        .query::<(Entity, &FallenModel)>()
        .iter()
        .map(|(e, f)| (e, f.clone()))
        .collect();
    let before = world.get_resource::<Fallen>().is_some();
    if fallen.is_empty() && !before {
        return;
    }
    let gone: Vec<FallenModel> = {
        let mut kept = world.get_resource_mut_or_default::<Fallen>();
        let was = std::mem::replace(&mut kept.0, fallen.clone());
        let is = |e: Entity| fallen.iter().any(|(f, _)| *f == e);
        was.into_iter()
            .filter(|(e, _)| !is(*e))
            .map(|(_, f)| f)
            .collect()
    };
    for f in gone {
        // (One that stood up has none left; these came to nothing with their model.)
        if f.bodies().any(|b| world.is_alive(b)) {
            forget(world, &f);
        }
    }
    for (model, fallen) in fallen {
        let Some(matrix) = world
            .get::<GlobalTransform>(model)
            .map(|g| g.matrix)
            .or_else(|| super::transform::world_matrix(world, model))
        else {
            continue;
        };
        let moved: Vec<(usize, Mat4)> = fallen
            .parts
            .iter()
            .filter_map(|(_, body, joint, attached)| {
                let t = super::interpolation::drawn_transform(world, *body)?;
                let place = Mat4::from_rotation_translation(t.rotation, t.position);
                Some((*joint, place * *attached))
            })
            .collect();
        if let Some(mut skeleton) = world.query_mut::<&mut Skeleton>().get_mut(model) {
            let locals = posed(&skeleton.hierarchy, &fallen.pose, matrix, &moved);
            skeleton.global_poses = skeleton.hierarchy.calculate_global_matrices(&locals);
            skeleton.local_poses = locals;
            crate::renderer::upload_skin_poses(&skeleton, queue);
        }
        follow_hips(world, model, &fallen);
    }
}

/// Moves the model's entity with its hips, for the next frame.
fn follow_hips(world: &mut World, model: Entity, fallen: &FallenModel) {
    let hips = fallen
        .body(Bone::Pelvis)
        .and_then(|b| world.get::<Transform>(b).map(|t| t.position));
    let Some(hips) = hips else { return };
    let above = world
        .get::<Parent>(model)
        .map(|p| p.0)
        .and_then(|e| super::transform::world_matrix(world, e))
        .unwrap_or(Mat4::IDENTITY);
    let place = above.inverse().transform_point3(hips - fallen.hips);
    if let Some(mut t) = world.query_mut::<&mut Transform>().get_mut(model) {
        t.position = place;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_animation::skeletal::SkeletonJoint;

    /// A person 1.8 m tall as Mixamo names them, arms out, facing +Z, in centimetres under an armature
    /// a hundredth the size.
    fn person() -> SkeletonHierarchy {
        let joints: [(&str, Option<usize>, [f32; 3]); 17] = [
            ("mixamorig:Hips", None, [0.0, 95.0, 0.0]),
            ("mixamorig:Spine", Some(0), [0.0, 12.0, 0.0]),
            ("mixamorig:Spine1", Some(1), [0.0, 15.0, 0.0]),
            ("mixamorig:Neck", Some(2), [0.0, 28.0, 0.0]),
            ("mixamorig:Head", Some(3), [0.0, 10.0, 0.0]),
            ("mixamorig:LeftArm", Some(2), [18.0, 22.0, 0.0]),
            ("mixamorig:LeftForeArm", Some(5), [28.0, 0.0, 0.0]),
            ("mixamorig:LeftHand", Some(6), [26.0, 0.0, 0.0]),
            ("mixamorig:RightArm", Some(2), [-18.0, 22.0, 0.0]),
            ("mixamorig:RightForeArm", Some(8), [-28.0, 0.0, 0.0]),
            ("mixamorig:RightHand", Some(9), [-26.0, 0.0, 0.0]),
            ("mixamorig:LeftUpLeg", Some(0), [9.0, -5.0, 0.0]),
            ("mixamorig:LeftLeg", Some(11), [0.0, -42.0, 1.0]),
            ("mixamorig:LeftFoot", Some(12), [0.0, -40.0, -1.0]),
            ("mixamorig:RightUpLeg", Some(0), [-9.0, -5.0, 0.0]),
            ("mixamorig:RightLeg", Some(14), [0.0, -42.0, 1.0]),
            ("mixamorig:RightFoot", Some(15), [0.0, -40.0, -1.0]),
        ];
        let joints = joints
            .iter()
            .enumerate()
            .map(|(i, (name, parent, at))| SkeletonJoint {
                name: (*name).to_owned(),
                node_index: i,
                inverse_bind_matrix: Mat4::IDENTITY,
                parent_index: *parent,
                local_bind_transform: Mat4::from_translation(Vec3::from_array(*at)),
                bind_translation: Vec3::from_array(*at),
                bind_rotation: Quat::IDENTITY,
                bind_scale: Vec3::ONE,
            })
            .collect();
        SkeletonHierarchy {
            joints,
            root_transform: Mat4::from_scale(Vec3::splat(0.01)),
        }
    }

    /// Mid-stride: a thigh forwards with its knee bent, the other back, the arms down and swinging, a
    /// forearm rolled.
    fn striding(skeleton: &SkeletonHierarchy) -> Vec<Mat4> {
        let mut pose: Vec<Mat4> = skeleton
            .joints
            .iter()
            .map(|j| j.local_bind_transform)
            .collect();
        let mut turn = |name: &str, by: Quat| {
            let j = skeleton.joints.iter().position(|j| j.name.ends_with(name));
            pose[j.unwrap()] *= Mat4::from_quat(by);
        };
        turn(":LeftUpLeg", Quat::from_rotation_x(-0.7));
        turn(":LeftLeg", Quat::from_rotation_x(0.8));
        turn(":RightUpLeg", Quat::from_rotation_x(0.35));
        turn(":LeftArm", Quat::from_rotation_z(-1.2));
        turn(":RightArm", Quat::from_rotation_z(1.2));
        turn(
            ":LeftForeArm",
            Quat::from_rotation_y(-0.6) * Quat::from_rotation_x(1.0),
        );
        turn(":Spine", Quat::from_rotation_x(0.1));
        pose
    }

    fn joint_places(skeleton: &SkeletonHierarchy, pose: &[Mat4], model: Mat4) -> Vec<Vec3> {
        let globals = skeleton.calculate_global_matrices(pose);
        globals
            .iter()
            .map(|g| (model * *g).w_axis.truncate())
            .collect()
    }

    /// **It falls from the pose it was in, in one piece, and the model lies where its bodies lie.** The
    /// first frame is the stride itself; then it is down on the floor, no limb longer than it was, no
    /// knee bent the wrong way, at rest.
    #[test]
    fn a_stride_goes_down_from_the_stride() {
        let skeleton = person();
        let pose = striding(&skeleton);
        let model =
            Mat4::from_rotation_translation(Quat::from_rotation_y(2.0), Vec3::new(3.0, 0.05, -2.0));
        let parts = figure(&skeleton, &pose, model, &RagdollFit::default()).unwrap();
        assert_eq!(parts.len(), 11);
        let mass: f32 = parts.iter().map(|p| p.mass).sum();
        assert!((mass - 75.0).abs() < 0.5, "{mass}");

        let mut world = World::new();
        let mut physics = PhysicsWorld::new();
        let floor = world.spawn();
        physics.add_body(
            BodyHandle::from_id(floor.id()),
            RigidBody::new_static(),
            Transform::new(Vec3::new(0.0, -0.5, 0.0)),
            Velocity::default(),
            Collider::box_collider(Vec3::new(20.0, 0.5, 20.0)),
        );
        world.insert_resource(physics);
        world.add_component(floor, Transform::new(Vec3::new(0.0, -0.5, 0.0)));
        world.add_component(floor, Velocity::default());
        world.add_component(floor, RigidBody::new_static());
        world.add_component(floor, Collider::box_collider(Vec3::new(20.0, 0.5, 20.0)));
        let bodies = embody(&mut world, &parts, 30, Vec3::new(1.5, 0.0, 0.0));
        let drawn = |world: &World| {
            let moved: Vec<(usize, Mat4)> = parts
                .iter()
                .zip(&bodies)
                .map(|(p, b)| {
                    let t = *world.get::<Transform>(*b).unwrap();
                    let place = Mat4::from_rotation_translation(t.rotation, t.position);
                    (p.joint, place * p.attached)
                })
                .collect();
            joint_places(&skeleton, &posed(&skeleton, &pose, model, &moved), model)
        };
        let start = joint_places(&skeleton, &pose, model);
        for (i, (a, b)) in start.iter().zip(drawn(&world)).enumerate() {
            assert!(
                a.distance(b) < 1e-3,
                "{}: {a:?} {b:?}",
                skeleton.joints[i].name
            );
        }
        let mut before = start.clone();
        for step in 0..360 {
            super::super::cpu_physics_step_system(&world, 1.0 / 60.0);
            let now = drawn(&world);
            for (i, joint) in skeleton.joints.iter().enumerate() {
                let Some(p) = joint.parent_index else {
                    continue;
                };
                let (was, is) = (start[i].distance(start[p]), now[i].distance(now[p]));
                assert!(
                    (was - is).abs() < 0.04,
                    "{step}, {}: {was} m, {is} m",
                    joint.name
                );
                // No kick: nothing it did not get from falling.
                let speed = now[i].distance(before[i]) * 60.0;
                assert!(speed < 9.0, "{step}, {}: {speed} m/s", joint.name);
            }
            for (part, body) in parts.iter().zip(&bodies) {
                if let (Bend::Hinge(low, high), Some(p)) = (part.bend, part.parent) {
                    let turn = |e: Entity| world.get::<Transform>(e).unwrap().rotation;
                    let q = turn(bodies[p]).inverse() * turn(*body);
                    let mut angle = 2.0 * q.x.atan2(q.w);
                    if angle > std::f32::consts::PI {
                        angle -= std::f32::consts::TAU;
                    } else if angle < -std::f32::consts::PI {
                        angle += std::f32::consts::TAU;
                    }
                    let range = low - 0.25..high + 0.25;
                    assert!(range.contains(&angle), "{step}, {:?}: {angle}", part.bone);
                }
            }
            before = now;
        }
        let end = drawn(&world);
        for (joint, at) in skeleton.joints.iter().zip(&end) {
            assert!(at.y > -0.02 && at.y < 0.6, "{}: {at:?}", joint.name);
        }
        assert!(end[4].y < 0.4, "the head is still up: {:?}", end[4]);
        for body in &bodies {
            let v = world.get::<Velocity>(*body).unwrap().linear.length();
            assert!(v < 0.3, "still moving at {v} m/s");
        }
    }

    /// The names of the usual rigs, and one that has none of them.
    #[test]
    fn limbs_are_found_by_the_usual_names() {
        let rename = |names: [&str; 17]| {
            let mut s = person();
            for (joint, name) in s.joints.iter_mut().zip(names) {
                joint.name = name.to_owned();
            }
            s
        };
        let blender = rename([
            "hips",
            "spine",
            "chest",
            "neck",
            "head",
            "upperarm.l",
            "lowerarm.l",
            "hand.l",
            "upperarm.r",
            "lowerarm.r",
            "hand.r",
            "upperleg.l",
            "lowerleg.l",
            "foot.l",
            "upperleg.r",
            "lowerleg.r",
            "foot.r",
        ]);
        let unreal = rename([
            "pelvis",
            "spine_01",
            "spine_02",
            "neck_01",
            "head",
            "upperarm_l",
            "lowerarm_l",
            "hand_l",
            "upperarm_r",
            "lowerarm_r",
            "hand_r",
            "thigh_l",
            "calf_l",
            "foot_l",
            "thigh_r",
            "calf_r",
            "foot_r",
        ]);
        let fit = RagdollFit::default();
        let joints = |s: &SkeletonHierarchy, fit: &RagdollFit| {
            let pose: Vec<Mat4> = s.joints.iter().map(|j| j.local_bind_transform).collect();
            figure(s, &pose, Mat4::IDENTITY, fit)
                .map(|parts| parts.iter().map(|p| p.joint).collect::<Vec<_>>())
        };
        let mixamo = joints(&person(), &fit).unwrap();
        assert_eq!(mixamo, [0, 1, 4, 5, 6, 8, 9, 11, 12, 14, 15]);
        assert_eq!(joints(&blender, &fit).unwrap(), mixamo);
        assert_eq!(joints(&unreal, &fit).unwrap(), mixamo);
        let mut odd = person();
        odd.joints[11].name = "Bacak sol üst".to_owned();
        assert_eq!(
            joints(&odd, &fit),
            Err(RagdollError::NoJoint(Bone::LeftUpperLeg))
        );
        let told = fit.with_joint(Bone::LeftUpperLeg, "Bacak sol üst");
        assert_eq!(joints(&odd, &told).unwrap(), mixamo);
    }

    /// **The model is drawn where its bodies are, and gets up as it was.** Through the world and a real
    /// skeleton: its hips' joint is at its hips' body frame by frame, its entity goes along; standing up
    /// gives the entity its controller back and leaves no body or joint behind, and so does despawning a
    /// model that lies there.
    #[test]
    fn a_fallen_model_follows_its_bodies_and_gets_up() {
        let _gpu = crate::test_gpu::gpu_lock();
        if !pollster::block_on(crate::renderer::Renderer::headless_adapter_available()) {
            eprintln!("skipping: no usable GPU adapter");
            return;
        }
        let renderer = pollster::block_on(crate::test_gpu::headless_renderer(64, 64));
        let hierarchy = std::sync::Arc::new(person());
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        let model = world.spawn();
        let mut skeleton = renderer.create_skeleton(hierarchy.clone());
        skeleton.local_poses = striding(&hierarchy);
        let at = Transform::new(Vec3::new(4.0, 20.0, 1.0));
        world.add_component(model, at);
        world.add_component(
            model,
            GlobalTransform {
                matrix: Mat4::from_translation(at.position),
            },
        );
        world.add_component(model, skeleton);
        world.add_component(model, CharacterController::default());
        world.add_component(model, Velocity::new(Vec3::X * 2.0));
        let bodies = |w: &World| w.query::<&RigidBody>().iter().count();
        let joints = |w: &World| w.get_resource::<PhysicsWorld>().unwrap().joints.len();

        fall(&mut world, model, &RagdollFit::default()).unwrap();
        assert_eq!(
            fall(&mut world, model, &RagdollFit::default()),
            Err(RagdollError::Fallen)
        );
        push(&mut world, model, Bone::Torso, Vec3::Z * 60.0);
        assert!(world.get::<CharacterController>(model).is_none());
        assert_eq!((bodies(&world), joints(&world)), (11, 10));
        for _ in 0..30 {
            super::super::cpu_physics_step_system(&world, 1.0 / 60.0);
            let matrix = Mat4::from_translation(world.get::<Transform>(model).unwrap().position);
            if let Some(mut g) = world.query_mut::<&mut GlobalTransform>().get_mut(model) {
                g.matrix = matrix;
            }
            pose_fallen_models(&mut world, &renderer.queue);
            let fallen = world.get::<FallenModel>(model).unwrap().clone();
            let (_, body, joint, attached) = fallen.parts[0];
            let t = *world.get::<Transform>(body).unwrap();
            let wanted = Mat4::from_rotation_translation(t.rotation, t.position) * attached;
            let drawn = matrix * world.get::<Skeleton>(model).unwrap().global_poses[joint];
            let apart = wanted.w_axis.truncate().distance(drawn.w_axis.truncate());
            assert!(apart < 1e-3, "{apart} m from its hips");
        }
        let now = world.get::<Transform>(model).unwrap().position;
        assert!(now.x > 4.5 && now.y < 19.5, "the entity stayed: {now:?}");

        stand_up(&mut world, model);
        pose_fallen_models(&mut world, &renderer.queue);
        assert_eq!((bodies(&world), joints(&world)), (0, 0));
        assert!(world.get::<CharacterController>(model).is_some());
        assert_eq!(world.get::<Velocity>(model).unwrap().linear, Vec3::ZERO);

        fall(&mut world, model, &RagdollFit::default()).unwrap();
        pose_fallen_models(&mut world, &renderer.queue);
        world.despawn(model);
        pose_fallen_models(&mut world, &renderer.queue);
        assert_eq!((bodies(&world), joints(&world)), (0, 0), "left behind");
    }
}
