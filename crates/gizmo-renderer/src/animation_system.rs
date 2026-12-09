use crate::components::Skeleton;
use gizmo_animation::skeletal::{
    blend_poses, evaluate_bound, ActiveBlend, AnimationLayers, AnimationPlayer,
    AnimationStateMachine, LayerBlend, RootMotion,
};
use gizmo_core::Entity;
use gizmo_core::World;
use gizmo_math::Mat4;
use std::sync::Arc;

// ── Simple AnimationPlayer update ────────────────────────────────────────────

#[tracing::instrument(skip_all, level = "trace")]
/// Advances every [`AnimationPlayer`], composes the resulting local poses down each skeleton, and
/// uploads the joint matrices.
pub fn animation_update_system(world: &mut World, dt: f32, queue: &wgpu::Queue) {
    animation_update_system_seen(
        world,
        dt,
        queue,
        &crate::animation_lod::SkeletonsSeen::everything(),
    );
}

/// [`animation_update_system`], posing each skeleton as often as `seen` says for how big the last
/// frames drew it ([`crate::animation_lod`]): the game path passes the renderer's record. A skeleton
/// not posed this frame still has its playhead and its fade advanced.
pub fn animation_update_system_seen(
    world: &mut World,
    dt: f32,
    queue: &wgpu::Queue,
    seen: &crate::animation_lod::SkeletonsSeen,
) {
    let entities: Vec<Entity> = world
        .query::<(Entity, &AnimationPlayer)>()
        .iter()
        .map(|(entity, _)| entity)
        .collect();
    tracing::trace!(
        players = entities.len(),
        dt,
        "[Animation] updating skeletal players"
    );
    // SAFETY: exclusive `&mut World`; AnimationPlayer and Skeleton are distinct component
    // types, so these two mutable queries never alias the same storage.
    let mut players = unsafe { world.query_unchecked::<&mut AnimationPlayer>() };
    // SAFETY: as above — Skeleton is a distinct component type from AnimationPlayer.
    let mut skeletons = unsafe { world.query_unchecked::<&mut Skeleton>() };
    // SAFETY: as above — AnimationLayers is a third distinct component type.
    let mut layer_sets = unsafe { world.query_unchecked::<&mut AnimationLayers>() };
    // SAFETY: as above — RootMotion is a fourth.
    let mut root_motions = unsafe { world.query_unchecked::<&mut RootMotion>() };
    // A crowd model's root is never posed: its meshes are drawn from its model's baked poses
    // (`crate::crowd`), and only its clocks run here.
    let crowds = world.query::<&crate::crowd::Crowd>();
    {
        for entity in entities {
            let mut player = match players.get_mut(entity) {
                Some(p) => p,
                None => continue,
            };
            let mut skeleton = match skeletons.get_mut(entity) {
                Some(s) => s,
                None => continue,
            };

            if player.animations.is_empty() {
                continue;
            }

            let animations = Arc::clone(&player.animations);
            let anim = match animations.get(player.active_animation) {
                Some(c) => c,
                None => {
                    tracing::warn!(
                        entity = %entity,
                        active_animation = player.active_animation,
                        clip_count = animations.len(),
                        "[Animation] active_animation index out of range; skipping entity"
                    );
                    continue;
                }
            };

            // Moved by something other than this driver's clock since it last left it: posed this frame.
            let mut layers = layer_sets.get_mut(entity);
            let key = player_key(&player) ^ layers.as_ref().map_or(0, |l| l.key());
            let moved = skeleton.driven != Some((key, player.current_time));

            let mut root_motion = root_motions.get_mut(entity);
            let before = player.current_time;

            // Advance FIRST, then normalize. Clamping to `.max(0.0)` *before* adding
            // `dt*speed` pinned reverse playback (speed < 0) at frame 0 forever. rem_euclid
            // wraps negative times back into [0, duration) so a looping clip plays backward;
            // non-looping clips clamp into range. Forward playback is unchanged (t % dur).
            player.current_time += dt * player.speed;
            if anim.duration > 0.0 {
                if player.loop_anim {
                    player.current_time = player.current_time.rem_euclid(anim.duration);
                } else {
                    player.current_time = player.current_time.clamp(0.0, anim.duration);
                }
            } else {
                player.current_time = player.current_time.max(0.0);
            }

            skeleton.driven = Some((key, player.current_time));
            if let Some(layers) = layers.as_mut() {
                layers.advance(dt, &animations);
            }
            // Went round this frame: root motion runs on through the clip's end and its start.
            let wrapped = player.loop_anim
                && ((player.speed > 0.0 && player.current_time < before)
                    || (player.speed < 0.0 && player.current_time > before));
            // An entity with root motion is posed every frame: its motion is the game's.
            let crowd = crowds.get(entity).is_some() && layers.is_none() && root_motion.is_none();
            if crowd
                || !seen.poses(
                    &skeleton,
                    entity.id(),
                    player.update,
                    moved || root_motion.is_some(),
                )
            {
                // Not posed this frame: the fade's clocks run all the same, so it ends when it would.
                if let Some(prev_idx) = player.prev_animation {
                    if player.blend_time < player.blend_duration {
                        player.blend_time += dt;
                        if let Some(prev_anim) = animations.get(prev_idx) {
                            let (speed, looped) = (player.speed, player.loop_anim);
                            advance_and_sample_prev(
                                &mut player.prev_time,
                                dt,
                                speed,
                                prev_anim.duration,
                                looped,
                            );
                        }
                    } else {
                        player.prev_animation = None;
                    }
                }
                continue;
            }
            let poses_trs = sample_clip(
                &mut skeleton,
                &animations,
                player.active_animation,
                player.current_time,
            );

            let final_trs = if let Some(prev_idx) = player.prev_animation {
                if player.blend_time < player.blend_duration {
                    player.blend_time += dt;

                    if let Some(prev_anim) = animations.get(prev_idx) {
                        // The fading-out clip keeps playing at the player's `speed` —
                        // a crossfade must not silently reset it to 1× (`+= dt` did) or
                        // desync from the incoming clip. Normalized identically to the
                        // primary path so reverse playback (speed < 0) wraps instead of
                        // sampling at a negative time.
                        let (speed, looped) = (player.speed, player.loop_anim);
                        let prev_sample = advance_and_sample_prev(
                            &mut player.prev_time,
                            dt,
                            speed,
                            prev_anim.duration,
                            looped,
                        );
                        let prev_poses_trs =
                            sample_clip(&mut skeleton, &animations, prev_idx, prev_sample);
                        let alpha = (player.blend_time / player.blend_duration).clamp(0.0, 1.0);
                        blend_poses(&prev_poses_trs, &poses_trs, alpha)
                    } else {
                        poses_trs
                    }
                } else {
                    player.prev_animation = None;
                    poses_trs
                }
            } else {
                poses_trs
            };

            let mut final_trs = final_trs;
            if let Some(rm) = root_motion.as_mut() {
                let ends = |skeleton: &mut Skeleton| {
                    let at = |skeleton: &mut Skeleton, time: f32| {
                        sample_clip(skeleton, &animations, player.active_animation, time)
                    };
                    let (end, start) = (at(skeleton, anim.duration), at(skeleton, 0.0));
                    // Played backwards, it goes round from its start to its end.
                    if player.speed < 0.0 {
                        (start, end)
                    } else {
                        (end, start)
                    }
                };
                take_root_motion(rm, &mut skeleton, &mut final_trs, wrapped.then_some(ends));
            }
            if let Some(layers) = layers.as_ref() {
                lay_layers(&mut skeleton, &animations, layers, &mut final_trs);
            }
            let poses = final_trs
                .into_iter()
                .map(|(t, r, s)| Mat4::from_scale_rotation_translation(s, r, t))
                .collect();

            skeleton.local_poses = poses;

            upload_skin_matrices(&mut skeleton, queue);
        }
    }
    drop((players, skeletons, layer_sets, root_motions, crowds));
    // The crowds' meshes told which baked poses their players' clocks have reached.
    crate::crowd::update_crowd_frames(world);
}

// ── AnimationStateMachine update ─────────────────────────────────────────────

/// Normalize an animation clip time into `[0, duration)`.
///
/// Looping clips use `rem_euclid` so negative times (reverse playback, speed < 0)
/// wrap back into range — plain `%` preserves the dividend's sign and would leave
/// the sampler evaluating at negative times. Non-looping clips clamp into range.
fn normalize_anim_time(time: f32, duration: f32, looped: bool) -> f32 {
    if looped && duration > 0.0 {
        time.rem_euclid(duration)
    } else {
        time.clamp(0.0, duration.max(0.0))
    }
}

/// Advance the fading-out ("previous") clip during a crossfade and return the
/// time to sample it at.
///
/// The previous clip keeps advancing at the player's `speed` (a crossfade must
/// not freeze it or drop it to 1× — plain `+= dt` ignored `speed`), and the
/// sample time is normalized exactly like the primary clip so looped clips wrap
/// (including negative times from reverse playback) and others clamp.
fn advance_and_sample_prev(
    prev_time: &mut f32,
    dt: f32,
    speed: f32,
    duration: f32,
    looped: bool,
) -> f32 {
    *prev_time += dt * speed;
    normalize_anim_time(*prev_time, duration, looped)
}

/// The same, for entities driven by an [`AnimationStateMachine`]: it evaluates transitions first,
/// then blends the active states before composing the pose.
pub fn animation_state_machine_update_system(world: &mut World, dt: f32, queue: &wgpu::Queue) {
    animation_state_machine_update_system_seen(
        world,
        dt,
        queue,
        &crate::animation_lod::SkeletonsSeen::everything(),
    );
}

/// [`animation_state_machine_update_system`], posing as often as `seen` says
/// ([`crate::animation_lod`]). Times, triggers and transitions run every frame regardless.
pub fn animation_state_machine_update_system_seen(
    world: &mut World,
    dt: f32,
    queue: &wgpu::Queue,
    seen: &crate::animation_lod::SkeletonsSeen,
) {
    let entities: Vec<Entity> = world
        .query::<(Entity, &AnimationStateMachine)>()
        .iter()
        .map(|(entity, _)| entity)
        .collect();
    // SAFETY: exclusive `&mut World`; AnimationStateMachine and Skeleton are distinct
    // component types, so these two mutable queries never alias the same storage.
    let mut machines = unsafe { world.query_unchecked::<&mut AnimationStateMachine>() };
    // SAFETY: as above — Skeleton is a distinct component type from AnimationStateMachine.
    let mut skeletons = unsafe { world.query_unchecked::<&mut Skeleton>() };
    // SAFETY: as above — AnimationLayers is a third distinct component type.
    let mut layer_sets = unsafe { world.query_unchecked::<&mut AnimationLayers>() };
    // SAFETY: as above — RootMotion is a fourth.
    let mut root_motions = unsafe { world.query_unchecked::<&mut RootMotion>() };
    for entity in entities {
        let mut machine_mut = match machines.get_mut(entity) {
            Some(m) => m,
            None => continue,
        };
        let machine = &mut *machine_mut;

        let mut skeleton_mut = match skeletons.get_mut(entity) {
            Some(s) => s,
            None => continue,
        };
        let skeleton = &mut *skeleton_mut;

        if machine.clips.is_empty() || machine.states.is_empty() {
            continue;
        }

        // Moved by something other than this driver since it last left it: posed this frame.
        let mut layers = layer_sets.get_mut(entity);
        let layers_key = layers.as_ref().map_or(0, |l| l.key());
        let moved =
            skeleton.driven != Some((machine_key(machine) ^ layers_key, machine.current_time));

        let mut root_motion = root_motions.get_mut(entity);
        let before = machine.current_time;
        let fading = machine.active_blend.is_some();

        // --- Advance times ---
        // A clip's seconds, or a blended state's phase at the pace of its blended cycle.
        let rate = machine
            .find_state(&machine.current_state)
            .map_or(machine.current_speed(), |s| machine.state_rate(s, s.speed));
        machine.current_time += dt * rate;

        let clip_duration = machine.current_clip_duration();
        let looped = machine.is_current_looped();
        // Capture completion BEFORE normalization wraps the time back into range,
        // so exit-time transitions still fire on the frame the clip finishes.
        let clip_finished = machine.current_time >= clip_duration;

        machine.current_time = normalize_anim_time(machine.current_time, clip_duration, looped);
        // Went round this frame, outside a fade: root motion runs on through the state's end and start.
        let wrapped = !fading
            && looped
            && ((rate > 0.0 && machine.current_time < before)
                || (rate < 0.0 && machine.current_time > before));

        if let Some((to_rate, to_duration)) =
            machine
                .active_blend
                .as_ref()
                .map(|blend| match machine.find_state(&blend.to_state) {
                    Some(to) => (
                        machine.state_rate(to, blend.to_speed),
                        machine.state_duration(to),
                    ),
                    None => (blend.to_speed, 1.0),
                })
        {
            if let Some(ref mut blend) = machine.active_blend {
                blend.elapsed += dt;
                blend.to_time += dt * to_rate;
                let to_looped = blend.to_looped;
                blend.to_time = normalize_anim_time(blend.to_time, to_duration, to_looped);
            }
        }

        // --- Evaluate pending triggers and exit-time transitions ---
        let triggers: Vec<String> = machine.drain_triggers();
        let current_name = machine.current_state.clone();

        // Only start a new blend if not already mid-transition
        if machine.active_blend.is_none() {
            let mut chosen_transition = None;

            // Trigger-based first
            'outer: for trigger in &triggers {
                if let Some(tr) =
                    machine.find_transition(&current_name, Some(trigger), clip_finished)
                {
                    chosen_transition = Some((tr.to.clone(), tr.blend_duration));
                    break 'outer;
                }
            }

            // Exit-time if no trigger matched
            if chosen_transition.is_none() && clip_finished {
                if let Some(tr) = machine.find_transition(&current_name, None, true) {
                    chosen_transition = Some((tr.to.clone(), tr.blend_duration));
                }
            }

            if let Some((to_state_name, blend_dur)) = chosen_transition {
                if let Some(to_state) = machine.find_state(&to_state_name).cloned() {
                    machine.active_blend = Some(ActiveBlend {
                        from_state: current_name.clone(),
                        from_time: machine.current_time,
                        to_time: 0.0,
                        elapsed: 0.0,
                        duration: blend_dur,
                        to_state: to_state_name,
                        to_looped: to_state.looped,
                        to_speed: to_state.speed,
                    });
                }
            }
        }

        // --- Check blend completion ---
        if machine
            .active_blend
            .as_ref()
            .map(|b| b.alpha() >= 1.0)
            .unwrap_or(false)
        {
            let blend = machine.active_blend.take().unwrap();
            machine.current_state = blend.to_state;
            machine.current_time = blend.to_time;
        }

        skeleton.driven = Some((machine_key(machine) ^ layers_key, machine.current_time));
        if let Some(layers) = layers.as_mut() {
            layers.advance(dt, &machine.clips);
        }
        // An entity with root motion is posed every frame: its motion is the game's.
        if !seen.poses(
            skeleton,
            entity.id(),
            machine.update,
            moved || root_motion.is_some(),
        ) {
            continue;
        }

        // --- Compute blended poses ---
        // Every clip that weighs anything: the state's own (one, or its blend space's), or during a
        // cross-fade the outgoing state's at its frozen time and the incoming one's, by the fade.
        let state_clips = |name: &str, time: f32, weight: f32| {
            machine
                .find_state(name)
                .map(|s| machine.state_clips(s, time))
                .unwrap_or_default()
                .into_iter()
                .map(move |(clip, t, w)| (clip, t, w * weight))
        };
        let weighted: Vec<(usize, f32, f32)> = match &machine.active_blend {
            Some(blend) => {
                let alpha = blend.alpha();
                state_clips(&blend.from_state, blend.from_time, 1.0 - alpha)
                    .chain(state_clips(&blend.to_state, blend.to_time, alpha))
                    .collect()
            }
            None => state_clips(&machine.current_state, machine.current_time, 1.0).collect(),
        };
        let clips = machine.clips.clone();
        let Some(mut poses_trs) = sample_weighted(skeleton, &clips, &weighted) else {
            continue;
        };
        if let Some(rm) = root_motion.as_mut() {
            let ends = |skeleton: &mut Skeleton| {
                let at = |skeleton: &mut Skeleton, time: f32| {
                    let weighted = machine
                        .find_state(&machine.current_state)
                        .map(|s| machine.state_clips(s, time))
                        .unwrap_or_default();
                    sample_weighted(skeleton, &clips, &weighted).unwrap_or_default()
                };
                let (end, start) = (at(skeleton, clip_duration), at(skeleton, 0.0));
                if rate < 0.0 {
                    (start, end)
                } else {
                    (end, start)
                }
            };
            take_root_motion(rm, skeleton, &mut poses_trs, wrapped.then_some(ends));
        }
        if let Some(layers) = layers.as_ref() {
            lay_layers(skeleton, &clips, layers, &mut poses_trs);
        }

        // Convert TRS to Mat4
        let poses = poses_trs
            .into_iter()
            .map(|(t, r, s)| Mat4::from_scale_rotation_translation(s, r, t))
            .collect();

        skeleton.local_poses = poses;
        upload_skin_matrices(&mut *skeleton, queue);
    }
}

// ── Shared helpers ────────────────────────────────────────────────────────────

/// Takes the frame's root motion out of `pose` ([`RootMotion::take`]); `ends`, when the playhead went
/// round, samples the pose where the clip ends and where it begins (the order it went round in).
fn take_root_motion(
    rm: &mut RootMotion,
    skeleton: &mut Skeleton,
    pose: &mut [(gizmo_math::Vec3, gizmo_math::Quat, gizmo_math::Vec3)],
    ends: Option<
        impl FnOnce(
            &mut Skeleton,
        ) -> (
            Vec<(gizmo_math::Vec3, gizmo_math::Quat, gizmo_math::Vec3)>,
            Vec<(gizmo_math::Vec3, gizmo_math::Quat, gizmo_math::Vec3)>,
        ),
    >,
) {
    let joint = rm.joint(&skeleton.hierarchy);
    let wrap = ends.and_then(|ends| {
        let (end, start) = ends(skeleton);
        let j = joint?;
        Some((end.get(j)?.0, start.get(j)?.0))
    });
    let hierarchy = skeleton.hierarchy.clone();
    rm.take(&hierarchy, pose, wrap);
}

/// Lays an entity's [`AnimationLayers`] over its base `pose`, bottom first: each layer playing a clip
/// of `clips` at some weight is sampled at its playhead (and, additive, at its first frame) and laid
/// over its mask's joints ([`gizmo_animation::skeletal::lay_over`]).
fn lay_layers(
    skeleton: &mut Skeleton,
    clips: &Arc<[gizmo_animation::skeletal::AnimationClip]>,
    layers: &AnimationLayers,
    pose: &mut [(gizmo_math::Vec3, gizmo_math::Quat, gizmo_math::Vec3)],
) {
    for layer in &layers.layers {
        if layer.weight <= 0.0 {
            continue;
        }
        let Some(index) = layer
            .clip
            .as_deref()
            .and_then(|name| clips.iter().position(|c| c.name == name))
        else {
            continue;
        };
        let now = sample_clip(skeleton, clips, index, layer.time);
        let reference = match layer.blend {
            LayerBlend::Additive => sample_clip(skeleton, clips, index, 0.0),
            _ => Vec::new(),
        };
        let mask = layer.mask.weights(&skeleton.hierarchy);
        gizmo_animation::skeletal::lay_over(
            pose,
            &now,
            &reference,
            &mask,
            layer.blend,
            layer.weight,
        );
    }
}

/// What a player is playing, for `Skeleton::driven`: its clip table (a timeline edit swaps it), its
/// clip and the one fading out.
fn player_key(player: &AnimationPlayer) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::ptr::hash(Arc::as_ptr(&player.animations), &mut h);
    (player.active_animation, player.prev_animation).hash(&mut h);
    h.finish()
}

/// What a state machine is playing, for `Skeleton::driven`: its clip table, its state and the state
/// it is fading to.
fn machine_key(machine: &AnimationStateMachine) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::ptr::hash(Arc::as_ptr(&machine.clips), &mut h);
    machine.current_state.hash(&mut h);
    machine
        .active_blend
        .as_ref()
        .map(|b| &b.to_state)
        .hash(&mut h);
    h.finish()
}

/// The pose of several clips at once — `(clip, time, weight)` each — blended by weight, the weights
/// taken relative to one another; `None` when no clip weighs anything. Folded two at a time: each
/// clip joins the running blend at its share of the weight so far, which for the translation and
/// scale lerps is exactly the weighted average and for the rotations' slerps is close to it.
fn sample_weighted(
    skeleton: &mut Skeleton,
    clips: &Arc<[gizmo_animation::skeletal::AnimationClip]>,
    weighted: &[(usize, f32, f32)],
) -> Option<Vec<(gizmo_math::Vec3, gizmo_math::Quat, gizmo_math::Vec3)>> {
    let mut pose: Option<Vec<_>> = None;
    let mut total = 0.0;
    for &(clip, time, weight) in weighted {
        if weight <= 1.0e-4 || clip >= clips.len() {
            continue;
        }
        let this = sample_clip(skeleton, clips, clip, time);
        total += weight;
        pose = Some(match pose {
            None => this,
            Some(so_far) => blend_poses(&so_far, &this, weight / total),
        });
    }
    pose
}

/// Clip `index` of `clips` at `time`, on `skeleton`, with the skeleton's kept binding of that clip
/// (`Skeleton::bindings`) — matched to the joints once, not every frame. The caller has checked the
/// index.
fn sample_clip(
    skeleton: &mut Skeleton,
    clips: &Arc<[gizmo_animation::skeletal::AnimationClip]>,
    index: usize,
    time: f32,
) -> Vec<(gizmo_math::Vec3, gizmo_math::Quat, gizmo_math::Vec3)> {
    let hierarchy = skeleton.hierarchy.clone();
    match skeleton.bindings.get(clips, index, &hierarchy) {
        Some(binding) => evaluate_bound(&clips[index], &binding, time, &hierarchy),
        None => Vec::new(),
    }
}
//
// `evaluate_clip`, `blend_poses`, and `decompose_mat4` now live in
// `gizmo_animation::skeletal::sample` and are imported above.

fn upload_skin_matrices(skeleton: &mut Skeleton, queue: &wgpu::Queue) {
    skeleton.global_poses = skeleton
        .hierarchy
        .calculate_global_matrices(&skeleton.local_poses);
    upload_skin_poses(skeleton, queue);
}

/// Uploads the skinning matrices of `skeleton.global_poses` **as they are** — for a pass that has
/// written the drawn pose itself rather than from the local poses (the engine's IK pass, which
/// bends the drawn pose and leaves the animated one alone).
pub fn upload_skin_poses(skeleton: &Skeleton, queue: &wgpu::Queue) {
    // The skeleton's own joints only: the buffer holds 128 slots, and a model's vertices index only
    // its joints, so writing all 128 every frame (8 KiB a skeleton) uploaded three times what a
    // 40-joint character uses.
    let joint_matrices: Vec<Mat4> = skeleton
        .hierarchy
        .joints
        .iter()
        .take(128)
        .enumerate()
        .map(|(i, joint)| {
            skeleton
                .global_poses
                .get(i)
                .map_or(Mat4::IDENTITY, |global| *global * joint.inverse_bind_matrix)
        })
        .collect();
    if !joint_matrices.is_empty() {
        queue.write_buffer(&skeleton.buffer, 0, bytemuck::cast_slice(&joint_matrices));
    }
}

// find_joint_for_node artik kullanilmiyor

#[cfg(test)]
mod tests {
    use super::{advance_and_sample_prev, normalize_anim_time};

    #[test]
    fn crossfade_prev_time_respects_player_speed() {
        // During a crossfade the fading-out clip must keep the player's speed.
        // Old `prev_time += dt` advanced it at 1× regardless; at speed 2 the
        // previous clip should advance twice as fast.
        let mut prev = 0.0_f32;
        let sample = advance_and_sample_prev(&mut prev, 0.1, 2.0, 5.0, true);
        assert!(
            (prev - 0.2).abs() < 1e-6,
            "prev_time should advance dt*speed, got {prev}"
        );
        assert!((sample - 0.2).abs() < 1e-6, "sample time got {sample}");
    }

    #[test]
    fn crossfade_prev_time_reverse_playback_wraps() {
        // Reverse playback (speed < 0) drives prev_time below 0; it must wrap
        // into range for a looped clip, not sample at a negative time (which the
        // old `%=` clamp branch never handled).
        let mut prev = 0.05_f32;
        let sample = advance_and_sample_prev(&mut prev, 0.1, -1.0, 5.0, true);
        assert!(
            prev < 0.0,
            "prev_time accumulates the negative step, got {prev}"
        );
        assert!(
            (sample - 4.95).abs() < 1e-5,
            "reverse sample should wrap to ~4.95, got {sample}"
        );
        assert!(sample >= 0.0);
    }

    #[test]
    fn crossfade_prev_time_non_looped_clamps() {
        // A non-looping previous clip clamps at its end instead of wrapping.
        let mut prev = 4.9_f32;
        let sample = advance_and_sample_prev(&mut prev, 0.5, 1.0, 5.0, false);
        assert_eq!(sample, 5.0, "non-looped prev clamps at duration");
    }

    #[test]
    fn looped_negative_time_wraps_forward() {
        // Reverse playback drove time just below 0; rem_euclid wraps it near the
        // clip end instead of leaving it negative (which `%` would do).
        let wrapped = normalize_anim_time(-0.1, 5.0, true);
        assert!((wrapped - 4.9).abs() < 1e-5, "expected ~4.9, got {wrapped}");
        assert!(wrapped >= 0.0, "wrapped time must be non-negative");
    }

    #[test]
    fn looped_forward_overflow_wraps() {
        let wrapped = normalize_anim_time(5.2, 5.0, true);
        assert!((wrapped - 0.2).abs() < 1e-5, "expected ~0.2, got {wrapped}");
    }

    #[test]
    fn non_looped_clamps_both_ends() {
        assert_eq!(normalize_anim_time(-1.0, 5.0, false), 0.0);
        assert_eq!(normalize_anim_time(7.0, 5.0, false), 5.0);
        assert_eq!(normalize_anim_time(2.0, 5.0, false), 2.0);
    }

    #[test]
    fn zero_duration_is_safe() {
        // rem_euclid path is skipped for duration == 0; clamp keeps it at 0.
        assert_eq!(normalize_anim_time(1.0, 0.0, true), 0.0);
        assert_eq!(normalize_anim_time(-1.0, 0.0, false), 0.0);
    }
}
