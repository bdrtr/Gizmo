//! **Crowd animation**: many characters of one model, posed from their clips baked once instead of
//! each skeleton being posed every frame.
//!
//! A skeleton posed live costs its clip's sampling, the composition of its joints and the upload of
//! its skin every frame it is drawn big enough, and it is drawn with a bind group of its own, so a
//! hundred soldiers are a hundred draws. A strategy game's army is hundreds of characters of a few
//! kinds, each playing one of a few clips: Sovereignty's 600 units spent 2.4 ms of every frame posing
//! skeletons (measured 2026-12-01).
//!
//! A model whose root carries [`CrowdAnimation`] instead has its clips baked, once per model file,
//! into the skinning matrices of every joint at [`BAKE_FPS`] poses a second ([`bake`]), uploaded to a
//! storage buffer all its instances share. Each instance then only says which two baked poses it
//! shows and how far between them — its [`InstanceRaw::skin`](crate::gpu_types::InstanceRaw::skin),
//! from its player ([`frame`]) — and the vertex shader reads the joints from the bake. Its skeleton is
//! never posed; its player's clocks still run, so clip switches and cross-fades work as they do live.
//! Every instance of the model draws with the bake's bind group, so they batch into one draw.
//!
//! What it does not do, and leaves to live posing: animation layers, state machines, root motion,
//! inverse kinematics — anything that makes a pose other than a clip's or a fade between two. A fade
//! is drawn between the nearest baked poses of the two clips rather than between in-between ones.
//!
//! **One of them steps out.** [`PosedLive`] on a crowd model's root poses it live from the next frame drawn
//! — with layers, reaching hands, a sword that follows its hand — and taking it off puts it back in the
//! crowd. Its player runs on through both, so it is seen in the pose it was in:
//!
//! ```ignore
//! world.add_component(guest, PosedLive);
//! player.play_animation_by_name("Lunge", 0.15, false);
//! // …the lunge over, and the fade back into the walk:
//! world.remove_component::<PosedLive>(guest);
//! ```

use std::collections::HashMap;
use std::sync::Arc;

use gizmo_animation::skeletal::{
    evaluate_bound, AnimationClip, AnimationPlayer, ClipBinding, SkeletonHierarchy,
};
use gizmo_core::{Entity, World};
use gizmo_math::Mat4;
use wgpu::util::DeviceExt;

use crate::components::{BoneAttachment, Skeleton};

/// Poses a second a clip is baked at. Between two the vertex shader blends the joints' matrices.
pub const BAKE_FPS: f32 = 30.0;

/// The most joints a skin is drawn with: the skeleton uniform's 128, so a baked character is drawn
/// with the joints it would have live.
pub const MAX_JOINTS: usize = 128;

/// Put on a model's root, with its `GltfModel` and its `AnimationPlayer`, to have it drawn as one of
/// a crowd: posed from its model's baked clips — see the [module](self). Saved with a scene: it is
/// the game's choice, as the model is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CrowdAnimation;

/// A crowd model's root once its clips are baked: the bake, and the entities drawn from it (its
/// skinned meshes), which read each frame from [`CrowdFrames`] which poses to show.
/// Made by `resolve_gltf_models` when the model is built; not saved — it is made again.
#[derive(Clone)]
pub struct Crowd {
    /// The model's bake, shared by every instance of the model.
    pub bake: Arc<CrowdBake>,
    /// Its meshes drawn from the bake.
    pub members: Vec<Entity>,
    /// Its place in [`CrowdFrames`], once its members know it.
    at: Option<u32>,
    /// Whether its members were given the root's own skeleton ([`PosedLive`]).
    live: bool,
}

impl Crowd {
    /// `members`, meshes with a [`crowd_skeleton`] of `bake`, that show what the player of the entity this
    /// is put on plays.
    #[must_use]
    pub fn new(bake: Arc<CrowdBake>, members: Vec<Entity>) -> Self {
        Self {
            bake,
            members,
            at: None,
            live: false,
        }
    }
}

/// What every crowd model shows this frame: the lane ([`frame`]) of each root with a player, one after
/// another ([`update_crowd_frames`]). A resource; a mesh reads its root's by
/// [`Skeleton::crowd_lane`].
///
/// One small list, rather than a lane in every mesh's skeleton: ten thousand fish of five meshes had fifty
/// thousand skeletons written each frame, and copied for the draw, for sixteen bytes of each.
#[derive(Clone, Default)]
pub struct CrowdFrames(pub(crate) Arc<Vec<(Entity, [f32; 4])>>);

/// Put on the root of a crowd model ([`CrowdAnimation`]) to have it posed live while it is there, as a
/// model that is no crowd's is; taken off, it is drawn from the bake again. Nothing is built or read for
/// either, so it can change any frame.
///
/// While posed live it costs what any skeleton does, and may have what only a live one can: animation
/// layers, root motion, inverse kinematics, or an `AnimationStateMachine` in its player's place. The bake
/// has none of those, so let them fade out — and give it its player back — before it returns, or it is
/// seen to jump. (A crowd made by hand whose root is one of its own [`Crowd::members`] has no skeleton to
/// pose, and stays baked.)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PosedLive;

gizmo_core::impl_component!(CrowdAnimation, Crowd, PosedLive);

/// A model's clips baked and on the GPU: a storage buffer of every pose's skinning matrices and the
/// skeleton bind group that reads them, shared by every instance of the model ([`upload`]).
pub struct CrowdBake {
    /// Each clip's rows, in the order of its model's player's clips.
    pub clips: Vec<BakedClip>,
    /// Poses a second.
    pub fps: f32,
    /// Joints a pose has.
    pub joints: u32,
    /// The skeleton group every instance binds: no skeleton of its own (binding 0, 128 identity
    /// joints never read), the bake at binding 1.
    pub bind_group: Arc<wgpu::BindGroup>,
    /// Every pose's joints as they stand in the model, for what is carried on a bone: rows as the GPU's.
    pub(crate) globals: Vec<Mat4>,
    /// The joints' buffer the skeletons drawn from it hold, which nothing writes: the renderer's
    /// shared identity one.
    pub(crate) uniform: Arc<wgpu::Buffer>,
}

/// The bakes made, by model file: a model is baked once however many of it are built (a resource). One is
/// forgotten when its file is
/// ([`ModelPreloads::release`](crate::asset::preload::ModelPreloads::release)), and leaves the GPU with the
/// last character drawn from it.
#[derive(Default)]
pub struct CrowdBakes(pub HashMap<String, Arc<CrowdBake>>);

/// Uploads `poses` and makes the skeleton bind group that reads them.
#[must_use]
pub fn upload(renderer: &crate::Renderer, poses: &BakedPoses) -> CrowdBake {
    let matrices: Vec<[[f32; 4]; 4]> = if poses.matrices.is_empty() {
        vec![Mat4::IDENTITY.to_cols_array_2d()]
    } else {
        poses
            .matrices
            .iter()
            .map(|m| m.to_cols_array_2d())
            .collect()
    };
    let buffer = renderer
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("crowd_bake"),
            contents: bytemuck::cast_slice(&matrices),
            usage: wgpu::BufferUsages::STORAGE,
        });
    let uniform = renderer.scene.identity_joints.clone();
    let bind_group = renderer
        .device
        .create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("crowd_skeleton_bind_group"),
            layout: &renderer.scene.skeleton_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: buffer.as_entire_binding(),
                },
            ],
        });
    CrowdBake {
        clips: poses.clips.clone(),
        fps: poses.fps,
        joints: poses.joints,
        globals: poses.globals.clone(),
        bind_group: Arc::new(bind_group),
        uniform,
    }
}

/// The skeleton a mesh of a crowd model is drawn with: the bake's bind group, shared, and the
/// hierarchy it was baked from; its pose is never computed. Which baked poses it shows is its [`Crowd`]'s
/// to say ([`Skeleton::crowd_lane`]); the first until then.
#[must_use]
pub fn crowd_skeleton(bake: &CrowdBake, hierarchy: Arc<SkeletonHierarchy>) -> Skeleton {
    let locals = hierarchy
        .joints
        .iter()
        .map(|j| j.local_bind_transform)
        .collect();
    let mut skeleton = Skeleton::new(
        bake.bind_group.clone(),
        bake.uniform.clone(),
        hierarchy,
        locals,
    );
    skeleton.crowd_frame = [1.0, 1.0, 0.0, bake.joints as f32];
    skeleton
}

/// Makes `root`, a model of the file at `path` marked [`CrowdAnimation`], one of a crowd: its
/// player's clips baked (once for the file), and every mesh its skeleton poses given a skeleton drawn
/// from the bake. Called when the model is built, its skeletons and clips given
/// (`resolve_gltf_models`). A model it cannot draw that way is left posed live, with a warning: a
/// state machine or edited clips drive it, or it has no skeleton or clips.
pub(crate) fn build(world: &mut World, renderer: &crate::Renderer, root: Entity, path: &str) {
    let clips = world
        .query::<&AnimationPlayer>()
        .get(root)
        .map(|p| p.animations.clone())
        .filter(|c| !c.is_empty());
    let driven_otherwise = world
        .query::<&gizmo_animation::skeletal::AnimationStateMachine>()
        .get(root)
        .is_some()
        || world
            .query::<&crate::gltf_model::GltfClipEdits>()
            .get(root)
            .is_some();
    let skeleton = world
        .query::<&Skeleton>()
        .get(root)
        .map(|s| (s.hierarchy.clone(), s.buffer.clone()));
    let (Some(clips), Some((hierarchy, posed_into)), false) = (clips, skeleton, driven_otherwise)
    else {
        tracing::warn!(path, entity = root.id(), "[crowd] the model cannot be drawn as a crowd (no clips or skeleton, or a state machine or edited clips drive it): posed live");
        return;
    };
    let cached = world
        .get_resource::<CrowdBakes>()
        .and_then(|b| b.0.get(path).cloned());
    let bake = cached.unwrap_or_else(|| {
        let poses = bake(&hierarchy, &clips, BAKE_FPS);
        tracing::info!(
            path,
            clips = poses.clips.len(),
            joints = poses.joints,
            poses = poses.matrices.len() / poses.joints.max(1) as usize,
            "[crowd] model baked"
        );
        let made = Arc::new(upload(renderer, &poses));
        if world.get_resource::<CrowdBakes>().is_none() {
            world.insert_resource(CrowdBakes::default());
        }
        if let Some(mut bakes) = world.get_resource_mut::<CrowdBakes>() {
            bakes.0.insert(path.to_string(), made.clone());
        }
        made
    });
    // Its meshes: those the root's skeleton poses, the ones sharing its joints' buffer.
    let mut members = Vec::new();
    {
        let children = world.query::<&gizmo_core::component::Children>();
        let skeletons = world.query::<&Skeleton>();
        let mut walk: Vec<Entity> = children.get(root).map(|c| c.0.clone()).unwrap_or_default();
        while let Some(e) = walk.pop() {
            if skeletons
                .get(e)
                .is_some_and(|s| Arc::ptr_eq(&s.buffer, &posed_into))
            {
                members.push(e);
            }
            if let Some(c) = children.get(e) {
                walk.extend(c.0.iter().copied());
            }
        }
    }
    for &member in &members {
        world.add_component(member, crowd_skeleton(&bake, hierarchy.clone()));
    }
    world.add_component(root, Crowd::new(bake, members));
}

/// Gives the meshes of every crowd model that was marked [`PosedLive`] its root's own skeleton, and those
/// of one no longer marked the bake's: before the players are posed.
pub(crate) fn switch_posed_live(world: &mut World) {
    let mut switches: Vec<(Entity, Crowd, bool)> = Vec::new();
    {
        let skeletons = world.query::<&Skeleton>();
        let crowds = world.query::<(Entity, &Crowd, Option<&PosedLive>)>();
        for (root, crowd, marked) in crowds.iter() {
            let live = marked.is_some();
            if live == crowd.live {
                continue;
            }
            let baked = |s: &Skeleton| Arc::ptr_eq(&s.buffer, &crowd.bake.uniform);
            let Some(own) = skeletons.get(root).filter(|s| !baked(s)) else {
                continue;
            };
            let differs = |&m: &Entity| {
                (skeletons.get(m)).is_some_and(|s| live != Arc::ptr_eq(&s.buffer, &own.buffer))
            };
            if crowd.members.iter().any(differs) {
                switches.push((root, crowd.clone(), live));
            }
        }
    }
    if switches.is_empty() {
        return;
    }
    // SAFETY: exclusive `&mut World`; the two queries are of distinct component types.
    let mut skeletons = unsafe { world.query_unchecked::<&mut Skeleton>() };
    // SAFETY: as above.
    let mut crowds = unsafe { world.query_unchecked::<&mut Crowd>() };
    for (root, crowd, live) in switches {
        let Some(mut own) = skeletons.get_mut(root) else {
            continue;
        };
        // Its buffer holds the pose it was last live in: posed this frame, however small it is drawn.
        own.driven = None;
        let given = if live {
            own.clone()
        } else {
            crowd_skeleton(&crowd.bake, own.hierarchy.clone())
        };
        for &member in &crowd.members {
            if let Some(mut skeleton) = skeletons.get_mut(member) {
                *skeleton = given.clone();
            }
        }
        if let Some(mut crowd) = crowds.get_mut(root) {
            (crowd.live, crowd.at) = (live, None);
        }
    }
}

/// Works out which baked poses every crowd model shows this frame ([`CrowdFrames`]), from its player: after the
/// players' clocks have run (`animation_update_system`).
///
/// A bone that something in the world is attached to (`BoneAttachment`) is put, in the root's skeleton,
/// where the baked pose has it, so a helmet stays on a head and a tray on a hand; the skeleton's other
/// bones are left as they were, and only [`PosedLive`] moves them.
pub fn update_crowd_frames(world: &mut World) {
    let carrying: std::collections::BTreeSet<usize> = world
        .query::<&BoneAttachment>()
        .iter()
        .map(|a| a.bone_index)
        .collect();
    let mut lanes = Vec::new();
    // Whose place in the list is new, for their meshes to be told: when they came, or another went.
    let mut moved: Vec<(Entity, Crowd, u32)> = Vec::new();
    for (root, mut crowd, player) in world
        .query_mut::<(Entity, &mut Crowd, &AnimationPlayer)>()
        .iter_mut()
    {
        let at = lanes.len() as u32;
        if crowd.at != Some(at) {
            crowd.at = Some(at);
            moved.push((root, crowd.clone(), at));
        }
        let bake = &crowd.bake;
        lanes.push((root, frame(&bake.clips, bake.fps, bake.joints, player)));
    }
    if lanes.is_empty() && world.get_resource::<CrowdFrames>().is_none() {
        return;
    }
    let lanes = CrowdFrames(Arc::new(lanes));
    world.insert_resource(lanes.clone());
    if moved.is_empty() && carrying.is_empty() {
        return;
    }
    let roots: Vec<(Entity, Crowd, [f32; 4])> = match carrying.is_empty() {
        true => Vec::new(),
        false => {
            let crowds = world.query::<&Crowd>();
            let of =
                |&(root, lane): &(Entity, [f32; 4])| Some((root, crowds.get(root)?.clone(), lane));
            lanes.0.iter().filter_map(of).collect()
        }
    };
    let mut skeletons = world.query_mut::<&mut Skeleton>();
    for (root, crowd, at) in moved {
        for member in crowd.members {
            // (One posed live is drawn from its own joints: no baked pose for it.)
            let skeleton = skeletons.get_mut(member);
            if let Some(mut s) = skeleton.filter(|s| Arc::ptr_eq(&s.buffer, &crowd.bake.uniform)) {
                s.crowd_at = Some((root, at));
            }
        }
    }
    for (root, Crowd { bake, live, .. }, lane) in roots {
        if live {
            continue;
        }
        if let Some(mut skeleton) = skeletons.get_mut(root) {
            for &bone in &carrying {
                if let (Some(pose), Some(at)) =
                    (skeleton.global_poses.get_mut(bone), bake.bone(bone, lane))
                {
                    *pose = at;
                }
            }
        }
    }
}

impl CrowdBake {
    /// Where joint `bone` stands in the model in the pose an instance's `skin` lane shows: blended as the
    /// vertex shader blends the skin, so what it carries moves with the mesh.
    fn bone(&self, bone: usize, [a, b, t, _]: [f32; 4]) -> Option<Mat4> {
        let joints = self.joints as usize;
        let row = |r: f32| {
            self.globals
                .get((r as usize).checked_sub(1)? * joints + bone)
        };
        (bone < joints).then_some(())?;
        Some(*row(a)? * (1.0 - t) + *row(b)? * t)
    }
}

/// Where one clip's poses are in a bake.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BakedClip {
    /// The bake's row of its first pose, at time 0.
    pub first: u32,
    /// Its poses: one every 1 / fps seconds, and the last at its end.
    pub frames: u32,
    /// Its length, seconds.
    pub duration: f32,
}

/// A model's clips baked into skinning matrices — [`bake`]'s result, before it is uploaded.
#[derive(Clone, Debug, PartialEq)]
pub struct BakedPoses {
    /// Joints a pose has: a row's length.
    pub joints: u32,
    /// Poses a second.
    pub fps: f32,
    /// Each clip's rows, in the order of the clips baked.
    pub clips: Vec<BakedClip>,
    /// Every pose of every clip, row after row: `joints` skinning matrices each, the joint's
    /// global pose times its inverse bind matrix — what a live skeleton uploads.
    pub matrices: Vec<Mat4>,
    /// The same rows, each joint's global pose alone: where it stands in the model, which is where
    /// something attached to it goes.
    pub globals: Vec<Mat4>,
}

/// Bakes `clips`, as they pose `hierarchy`, at `fps` poses a second: each clip from time 0 every
/// 1 / fps seconds, and once more at its end. Each pose is computed exactly as a live skeleton's is
/// (the clip sampled through its binding to the joints, the local poses composed down the
/// hierarchy, each joint times its inverse bind matrix), so a baked character at a baked time is
/// the live one.
#[must_use]
pub fn bake(hierarchy: &SkeletonHierarchy, clips: &[AnimationClip], fps: f32) -> BakedPoses {
    let joints = hierarchy.joints.len().min(MAX_JOINTS);
    let mut matrices = Vec::new();
    let mut standing = Vec::new();
    let mut baked = Vec::with_capacity(clips.len());
    let mut row = 0u32;
    for clip in clips {
        let frames = if clip.duration > 0.0 {
            (clip.duration * fps).ceil() as u32 + 1
        } else {
            1
        };
        let binding = ClipBinding::new(clip, hierarchy);
        for f in 0..frames {
            let time = (f as f32 / fps).min(clip.duration.max(0.0));
            let locals: Vec<Mat4> = evaluate_bound(clip, &binding, time, hierarchy)
                .into_iter()
                .map(|(t, r, s)| Mat4::from_scale_rotation_translation(s, r, t))
                .collect();
            let globals = hierarchy.calculate_global_matrices(&locals);
            let joint_poses = globals
                .iter()
                .copied()
                .chain(std::iter::repeat(Mat4::IDENTITY));
            standing.extend(joint_poses.take(joints));
            matrices.extend(
                hierarchy
                    .joints
                    .iter()
                    .take(joints)
                    .enumerate()
                    .map(|(j, joint)| {
                        globals
                            .get(j)
                            .map_or(Mat4::IDENTITY, |g| *g * joint.inverse_bind_matrix)
                    }),
            );
        }
        baked.push(BakedClip {
            first: row,
            frames,
            duration: clip.duration,
        });
        row += frames;
    }
    BakedPoses {
        joints: joints as u32,
        fps,
        clips: baked,
        matrices,
        globals: standing,
    }
}

/// What `player` shows now, as an instance's `skin`: `[1 + a row, 1 + another, how far from the
/// first to the second, joints a row]`.
///
/// Playing one clip, the two rows are the baked poses either side of its playhead, and the blend is
/// how far between them it is. Fading from one clip into another, they are the nearest baked pose
/// of each, and the blend is the fade's weight. A player whose clip is not in the bake shows the
/// first clip's first pose: never a skeleton's, which a crowd's is not posed into.
#[must_use]
pub fn frame(clips: &[BakedClip], fps: f32, joints: u32, player: &AnimationPlayer) -> [f32; 4] {
    let lane = |a: u32, b: u32, t: f32| {
        [
            (a + 1) as f32,
            (b + 1) as f32,
            t.clamp(0.0, 1.0),
            joints as f32,
        ]
    };
    let Some(clip) = clips.get(player.active_animation) else {
        return lane(0, 0, 0.0);
    };
    // A fade in flight: the nearest pose of the clip going out and of the one coming in.
    if let Some(from) = player.prev_animation.and_then(|p| clips.get(p)) {
        if player.blend_duration > 0.0 && player.blend_time < player.blend_duration {
            let out = from.first
                + nearest(
                    from,
                    fps,
                    sample_time(player.prev_time, from.duration, player.loop_anim),
                );
            let into = clip.first + nearest(clip, fps, player.current_time);
            return lane(out, into, player.blend_time / player.blend_duration);
        }
    }
    let (f, next, t) = between(clip, fps, player.current_time);
    lane(clip.first + f, clip.first + next, t)
}

/// The pose before `time` in `clip`, the one after, and how far between them `time` is.
fn between(clip: &BakedClip, fps: f32, time: f32) -> (u32, u32, f32) {
    let last = clip.frames.saturating_sub(1);
    let time = time.clamp(0.0, clip.duration.max(0.0));
    let f = ((time * fps).floor() as u32).min(last);
    let next = (f + 1).min(last);
    if next == f {
        return (f, f, 0.0);
    }
    // The last pose is at the clip's end, which may be less than a whole step after the one before.
    let (from, to) = (f as f32 / fps, (next as f32 / fps).min(clip.duration));
    let t = if to > from {
        (time - from) / (to - from)
    } else {
        0.0
    };
    (f, next, t)
}

/// The baked pose of `clip` nearest `time`.
fn nearest(clip: &BakedClip, fps: f32, time: f32) -> u32 {
    let (f, next, t) = between(clip, fps, time);
    if t < 0.5 {
        f
    } else {
        next
    }
}

/// The time a fading-out clip is sampled at: its raw playhead wrapped or clamped into it, as the live
/// path normalizes it.
fn sample_time(time: f32, duration: f32, looped: bool) -> f32 {
    if looped && duration > 0.0 {
        time.rem_euclid(duration)
    } else {
        time.clamp(0.0, duration.max(0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_animation::skeletal::{InterpolationMode, Keyframe, SkeletonJoint, Track};
    use gizmo_math::{Quat, Vec3};

    /// A two-joint arm: a shoulder at the origin and a forearm a metre above it.
    fn arm() -> Arc<SkeletonHierarchy> {
        let joint =
            |name: &str, node_index, parent_index, local: Vec3, global: Vec3| SkeletonJoint {
                name: name.into(),
                node_index,
                inverse_bind_matrix: Mat4::from_translation(-global),
                parent_index,
                local_bind_transform: Mat4::from_translation(local),
                bind_translation: local,
                bind_rotation: Quat::IDENTITY,
                bind_scale: Vec3::ONE,
            };
        Arc::new(SkeletonHierarchy {
            joints: vec![
                joint("shoulder", 0, None, Vec3::ZERO, Vec3::ZERO),
                joint("forearm", 1, Some(0), Vec3::Y, Vec3::Y),
            ],
            root_transform: Mat4::IDENTITY,
        })
    }

    /// A clip of `duration` turning the forearm a quarter round about z, and the shoulder an eighth.
    fn wave(duration: f32) -> AnimationClip {
        let turn = |node: usize, name: &str, angle: f32| Track {
            target_node: node,
            target_node_name: Some(name.to_string()),
            interpolation: InterpolationMode::Linear,
            keyframes: vec![
                Keyframe::new(0.0, Quat::IDENTITY),
                Keyframe::new(duration, Quat::from_rotation_z(angle)),
            ],
        };
        AnimationClip {
            name: "wave".into(),
            duration,
            translations: Vec::new(),
            rotations: vec![
                turn(1, "forearm", std::f32::consts::FRAC_PI_2),
                turn(0, "shoulder", std::f32::consts::FRAC_PI_4),
            ],
            scales: Vec::new(),
            markers: Vec::new(),
        }
    }

    /// **A baked pose is the live one.** The arm posed by the animation system at a baked time has,
    /// joint for joint, the skinning matrices its bake has for that pose; and its bind pose (time 0)
    /// is identity.
    #[test]
    fn a_baked_pose_is_the_live_pose() {
        let clips: Arc<[AnimationClip]> = Arc::from(vec![wave(1.0), wave(0.71)]);
        let baked = bake(&arm(), &clips, BAKE_FPS);
        assert_eq!(baked.joints, 2);
        assert_eq!(
            baked.clips,
            vec![
                BakedClip {
                    first: 0,
                    frames: 31,
                    duration: 1.0
                },
                BakedClip {
                    first: 31,
                    frames: 23,
                    duration: 0.71
                }
            ]
        );
        assert_eq!(baked.matrices.len(), (31 + 23) * 2);
        for m in &baked.matrices[..2] {
            assert!(
                m.abs_diff_eq(Mat4::IDENTITY, 1e-5),
                "the bind pose skins as identity: {m:?}"
            );
        }

        let (device, queue) = noop_device();
        let (uniform, group) = joints_of(&device);
        for (clip, frame) in [(0usize, 7u32), (0, 15), (0, 29), (1, 13), (1, 22)] {
            let mut world = World::new();
            let hierarchy = arm();
            let locals = hierarchy
                .joints
                .iter()
                .map(|j| j.local_bind_transform)
                .collect();
            let e = world.spawn();
            world.add_component(
                e,
                Skeleton::new(group.clone(), uniform.clone(), hierarchy.clone(), locals),
            );
            let player = AnimationPlayer {
                active_animation: clip,
                loop_anim: false,
                speed: 1.0,
                animations: clips.clone(),
                ..Default::default()
            };
            world.add_component(e, player);
            let time = (frame as f32 / BAKE_FPS).min(clips[clip].duration);
            crate::animation_system::animation_update_system(&mut world, time, &queue);
            let skeleton = world.query::<&Skeleton>().get(e).expect("posed").clone();
            let row = (baked.clips[clip].first + frame) as usize * 2;
            for (j, joint) in hierarchy.joints.iter().enumerate() {
                let live = skeleton.global_poses[j] * joint.inverse_bind_matrix;
                assert!(
                    live.abs_diff_eq(baked.matrices[row + j], 1e-5),
                    "clip {clip} pose {frame} joint {j}: live {live:?}, baked {:?}",
                    baked.matrices[row + j]
                );
            }
        }
    }

    /// What a skeleton is drawn with: its uniform, and the group that binds it.
    fn joints_of(device: &wgpu::Device) -> (Arc<wgpu::Buffer>, Arc<wgpu::BindGroup>) {
        let layout = crate::pipeline::layouts::build_layouts(device).skeleton;
        let uniform = Arc::new(device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 128 * 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
        let poses = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let group = Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: poses.as_entire_binding(),
                },
            ],
        }));
        (uniform, group)
    }

    /// **Every mesh of a crowd shows what its own root plays**: read from one list, with nothing written to the
    /// mesh itself from frame to frame; and it still does when a root before it in the list is gone, or a mesh
    /// of a root that is gone stays.
    #[test]
    fn a_crowds_meshes_show_what_their_root_plays() {
        let clips: Arc<[AnimationClip]> = Arc::from(vec![wave(1.0), wave(0.71)]);
        let baked = bake(&arm(), &clips, BAKE_FPS);
        let (device, queue) = noop_device();
        let (uniform, bind_group) = joints_of(&device);
        let bake = Arc::new(CrowdBake {
            joints: baked.joints,
            fps: baked.fps,
            clips: baked.clips,
            uniform,
            bind_group,
            globals: baked.globals,
        });
        let mut world = World::new();
        let models: Vec<(Entity, [Entity; 2])> = (0..4)
            .map(|i| {
                let members = [world.spawn(), world.spawn()];
                for member in members {
                    world.add_component(member, crowd_skeleton(&bake, arm()));
                }
                let root = world.spawn();
                world.add_component(root, crowd_skeleton(&bake, arm()));
                world.add_component(
                    root,
                    AnimationPlayer {
                        active_animation: i % 2,
                        current_time: i as f32 * 0.1,
                        animations: clips.clone(),
                        ..Default::default()
                    },
                );
                world.add_component(root, Crowd::new(bake.clone(), members.to_vec()));
                (root, members)
            })
            .collect();
        let shown = |world: &World, of: Entity| {
            let frames = world.get_resource::<CrowdFrames>();
            let skeleton = world.get::<Skeleton>(of).expect("a mesh of the crowd");
            skeleton.crowd_lane(frames.as_deref())
        };
        let check = |world: &World, models: &[(Entity, [Entity; 2])]| {
            for (root, members) in models {
                let plays = world.get::<AnimationPlayer>(*root).expect("it plays");
                let lane = frame(&bake.clips, bake.fps, bake.joints, plays);
                for member in members {
                    assert_eq!(shown(world, *member), lane);
                }
            }
        };
        crate::animation_system::animation_update_system(&mut world, 0.05, &queue);
        check(&world, &models);
        assert_eq!(
            world
                .get::<AnimationPlayer>(models[1].0)
                .unwrap()
                .current_time,
            0.15,
            "its clock runs, once"
        );
        let before = shown(&world, models[2].1[0]);

        let since = world.tick;
        world.begin_change_frame(since);
        crate::animation_system::animation_update_system(&mut world, 0.05, &queue);
        check(&world, &models);
        assert_ne!(shown(&world, models[2].1[0]), before, "they move");
        let changed = world.query_since::<Entity, gizmo_core::query::Changed<Skeleton>>(since);
        assert_eq!(changed.iter().count(), 0, "a frame writes no skeleton");

        world.despawn(models[0].0);
        crate::animation_system::animation_update_system(&mut world, 0.05, &queue);
        check(&world, &models[1..]);
        assert_eq!(
            shown(&world, models[0].1[0]),
            [1.0, 1.0, 0.0, 2.0],
            "the first pose, with no root to say which"
        );
    }

    /// **An instance shows the poses either side of its playhead, and through a fade the two clips'.**
    #[test]
    fn a_player_shows_the_poses_either_side_of_its_playhead() {
        let clips = [
            BakedClip {
                first: 0,
                frames: 31,
                duration: 1.0,
            },
            BakedClip {
                first: 31,
                frames: 23,
                duration: 0.71,
            },
        ];
        let at = |clip: usize, time: f32| AnimationPlayer {
            active_animation: clip,
            current_time: time,
            loop_anim: true,
            ..Default::default()
        };
        let lane = |p: &AnimationPlayer| frame(&clips, 30.0, 2, p);
        let close = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4);
        // On a pose: it, and the next, not at all toward it.
        assert!(
            close(lane(&at(0, 0.5)), [16.0, 17.0, 0.0, 2.0]),
            "{:?}",
            lane(&at(0, 0.5))
        );
        // A third of the way to the next.
        assert!(
            close(lane(&at(0, 0.51)), [16.0, 17.0, 0.3, 2.0]),
            "{:?}",
            lane(&at(0, 0.51))
        );
        // The last step of a clip whose end is not a whole step on: 0.70 to 0.71, halfway.
        assert!(
            close(lane(&at(1, 0.705)), [53.0, 54.0, 0.5, 2.0]),
            "{:?}",
            lane(&at(1, 0.705))
        );
        // At its end, all the way to its last pose.
        assert!(
            close(lane(&at(1, 0.71)), [53.0, 54.0, 1.0, 2.0]),
            "{:?}",
            lane(&at(1, 0.71))
        );
        // A third of a fade from the first clip's pose at 0.5 s into the second's at its start.
        let mut fading = at(1, 0.0);
        (
            fading.prev_animation,
            fading.prev_time,
            fading.blend_time,
            fading.blend_duration,
        ) = (Some(0), 0.5, 0.05, 0.15);
        assert!(
            close(lane(&fading), [16.0, 32.0, 1.0 / 3.0, 2.0]),
            "{:?}",
            lane(&fading)
        );
        // A fade over: the clip alone.
        fading.blend_time = 0.15;
        assert!(
            close(lane(&fading), [32.0, 33.0, 0.0, 2.0]),
            "{:?}",
            lane(&fading)
        );
        // A clip the bake does not have: the first pose, never the unposed skeleton's.
        assert!(
            close(lane(&at(5, 0.0)), [1.0, 1.0, 0.0, 2.0]),
            "{:?}",
            lane(&at(5, 0.0))
        );
    }

    /// wgpu's noop backend: buffers and bind groups with no GPU, so the test runs in CI.
    fn noop_device() -> (wgpu::Device, wgpu::Queue) {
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
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("a noop device")
    }
}
