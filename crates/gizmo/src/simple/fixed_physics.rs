//! Physics stepped by a frame hook: [`FixedPhysics`], and the driver
//! [`simple_scene_update`](super::simple_scene_update) steps a scene with.

use crate::physics::components::Transform;
use crate::physics::world::PhysicsWorld;
use crate::systems;
use gizmo_core::Entity;

/// The physics driver of [`simple_scene_update`](super::simple_scene_update): a [`FixedPhysics`] whose step is the whole number
/// of the world's substeps nearest 1/60 s (4 at the default 240 Hz, 1 at 60, 2 at 90), kept in the
/// world between frames and rebuilt when the world's rate changes.
///
/// It sliced the frame into pieces of up to 16 ms instead, which a world's substeps do not divide:
/// a 60 fps frame became a 16 ms call and a 0.67 ms one — at 240 Hz three substeps and one, at
/// 60 Hz none and one. Each call clears the forces written for it and puts a kinematic body on its
/// target, so a force written once a frame acted for three substeps of four, a moving platform
/// stood still for one, and on a 60 Hz world the first call moved nothing at all. And nothing was
/// drawn between steps; through `FixedPhysics` the bodies are ([`InterpolationHistory`]).
///
/// [`InterpolationHistory`]: crate::systems::interpolation::InterpolationHistory
pub(super) struct SceneStepper {
    /// The world rate the driver was built for; `None` when there was no world.
    rate: Option<u32>,
    physics: FixedPhysics,
}

impl SceneStepper {
    /// The tick the simple scene steps physics at, in hertz — the app's own fixed tick.
    const TICK_HZ: f32 = 60.0;

    /// Spends `dt` of frame time (at most 0.1 s of it) in the driver's whole steps.
    pub(super) fn advance(world: &mut crate::core::World, dt: f32) {
        let rate = world
            .get_resource::<PhysicsWorld>()
            .map(|p| p.substep_rate());
        let mut stepper = match world.remove_resource::<SceneStepper>() {
            Some(stepper) if stepper.rate == rate => stepper,
            _ => {
                let physics = match world.get_resource::<PhysicsWorld>() {
                    Some(p) => {
                        let k = (p.substep_rate() as f32 / Self::TICK_HZ).round().max(1.0) as u32;
                        FixedPhysics::for_world(&p, k)
                    }
                    None => FixedPhysics::new(Self::TICK_HZ as u32),
                };
                SceneStepper { rate, physics }
            }
        };
        stepper.physics.advance(world, dt.min(0.1));
        world.insert_resource(stepper);
    }
}

/// Runs `f`, adding its time to the world's [`FrameProfiler`](crate::core::profiler::FrameProfiler)
/// as `name` when the world has one; costs one clock read otherwise.
fn timed(
    world: &mut crate::core::World,
    name: &'static str,
    f: impl FnOnce(&mut crate::core::World),
) {
    let start = gizmo_core::time::Instant::now();
    f(world);
    if let Some(mut profiler) = world.get_resource_mut::<crate::core::profiler::FrameProfiler>() {
        profiler.record_scope(name, start.elapsed());
    }
}

/// A fixed-step physics driver for a game that runs its own update hook — one that owns its
/// camera, and so cannot use [`simple_scene_update`](super::simple_scene_update), which also flies the camera with WASD and
/// the mouse.
///
/// Every step advances the simulation by exactly [`step`](Self::step) seconds whatever the frame
/// rate, so the same shot lands in the same place on every machine. Until this existed, a game
/// that needed the fixed step wrote the accumulator itself (`kule_yikici`'s `FIXED_DT`/`MAX_STEPS`,
/// `docs/CAPABILITY_GAPS.md` §C9). `simple_scene_update` steps physics through one too.
///
/// # A step is whole substeps of the world
///
/// Each step hands the [`PhysicsWorld`] one step of time, and the world spends it in its own
/// substeps ([`PhysicsWorld::substep_rate`], 240 Hz by default). The step has to be a whole number
/// of them: [`for_world`](Self::for_world) makes one that is, from the world it will drive. A
/// driver made with [`new`](Self::new) or [`with_step`](Self::with_step) is checked against the
/// world on its first `advance`, and a step that does not fit — `new(100)` on a 240 Hz world runs
/// 2, 3, 2, … substeps a step; `new(480)` runs none every other step — is logged as an error, once,
/// with the rates that would ([`substeps_per_tick`](crate::systems::substeps_per_tick)). It still
/// steps: see `TickCheck` in `systems::physics` for why it reports rather than refuses.
///
/// The game owns the value — in its state or a resource — rather than the world holding one,
/// because the windowed runtime already feeds a [`PhysicsTime`](crate::core::time::PhysicsTime)
/// resource for its fixed schedule, and two drivers spending one accumulator would each see half
/// the time.
///
/// ```no_run
/// # use gizmo::prelude::*;
/// # use gizmo::simple::{FixedPhysics, SimpleAppExt, SimpleSceneState, sync_transforms};
/// # let app = App::<SimpleSceneState>::new("x", 1, 1).with_simple_scene(|_, _| {});
/// let mut physics = FixedPhysics::new(120); // 2 substeps of the default 240 Hz world
/// app.set_update(move |world, _state, dt, _input| {
///     // …game logic that sets velocities…
///     physics.advance(world, dt);
///     sync_transforms(world);
/// })
/// # ;
/// ```
///
/// # When a frame takes too long
///
/// At most [`max_steps`](Self::with_max_steps) steps run per call (8 by default). When a frame
/// hits that ceiling the rest of the debt is **dropped**, not carried: a stall — a breakpoint, a
/// window drag — then costs one slow frame instead of a run of them, each slower than the last
/// as it tries to catch up. The game falls behind wall-clock instead, which for a game is the
/// right failure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FixedPhysics {
    step: f32,
    max_steps: u32,
    accumulator: f32,
    /// Whether it has said that a `PhysicsPlugin` steps the same world (it says so once).
    warned_double: bool,
    /// The step and world rate last checked against each other ([`crate::systems::substeps_per_tick`]).
    tick: systems::physics::TickCheck,
}

impl FixedPhysics {
    /// The per-call step ceiling [`new`](Self::new) starts with.
    pub const DEFAULT_MAX_STEPS: u32 = 8;

    /// A driver that steps `hz` times per simulated second. `hz` of 0 is taken as 1.
    ///
    /// `hz` has to divide the world's substep rate (at the default 240 Hz: 240, 120, 80, 60, 48,
    /// 40, 30, …); the first [`advance`](Self::advance) checks it. [`for_world`](Self::for_world)
    /// cannot get it wrong.
    #[must_use]
    pub fn new(hz: u32) -> Self {
        Self::with_step(1.0 / hz.max(1) as f32)
    }

    /// A driver whose step is `substeps` of `world`'s substeps — `k / world.substep_rate()` seconds,
    /// so every step runs exactly `k` of them, at whatever rate the world was built. 1 steps the
    /// game once per substep; at the default 240 Hz, 4 is a 60 Hz step. `substeps` of 0 is taken
    /// as 1.
    #[must_use]
    pub fn for_world(world: &PhysicsWorld, substeps: u32) -> Self {
        Self::with_step(substeps.max(1) as f32 * world.substep_dt())
    }

    /// A driver with an explicit step length in seconds — for a step that is not `1/hz` of an
    /// integer, or one already stored as seconds. Non-positive or non-finite values become 1/60.
    #[must_use]
    pub fn with_step(step: f32) -> Self {
        let step = if step.is_finite() && step > 0.0 {
            step
        } else {
            1.0 / 60.0
        };
        Self {
            step,
            max_steps: Self::DEFAULT_MAX_STEPS,
            accumulator: 0.0,
            warned_double: false,
            tick: systems::physics::TickCheck::default(),
        }
    }

    /// Replaces the per-call step ceiling — see the type's docs. 0 is taken as 1.
    #[must_use]
    pub fn with_max_steps(mut self, max_steps: u32) -> Self {
        self.max_steps = max_steps.max(1);
        self
    }

    /// Spends `dt` seconds of frame time in whole steps of physics, and returns how many ran.
    ///
    /// The first call on a world checks the step against the world's substeps (see the type's
    /// docs), and so does the first after the world is replaced by one at another rate.
    ///
    /// Time short of a full step is kept for the next call; a negative or non-finite `dt` adds
    /// nothing. This steps physics only — call [`sync_transforms`](super::sync_transforms) afterwards to make the result
    /// visible.
    ///
    /// Each step runs the gameplay controllers first, in the order `GameplayPhysicsPlugin` runs
    /// them — vehicles, characters, the fight clock, hit detection — and then the rigid step
    /// they feed. They did not run here at all, so a car on this driver sat still with its
    /// throttle down. Do not also add `GameplayPhysicsPlugin`: that is a second driver of the same
    /// controllers, as `PhysicsPlugin` is of the rigid step.
    ///
    /// A [`KinematicTarget`](crate::physics::components::KinematicTarget) is reached across the
    /// call's steps, not in the first: a target set once a frame is cut into one piece per step
    /// (position along the line, rotation along the short arc), so a body the game moves every
    /// frame moves at the speed it asked for. It used to make the whole move in the first step and
    /// stand still for the rest — at 240 Hz and 60 fps, four times too fast in jerks, which threw
    /// a ball off a board just starting to tilt (`labirent`). The target itself is left as it was.
    ///
    /// A kinematic body **moved outside the step** — its `Transform` written by an animation or the
    /// game — is carried there by the step as if to a target (`RigidBody::pose_driven`), and is cut
    /// across the call's steps the same way: its `Transform` is put on the step's share of the way
    /// before each step, from where the last step left it.
    pub fn advance(&mut self, world: &mut crate::core::World, dt: f32) -> u32 {
        use crate::physics::components::KinematicTarget;
        if world
            .get_resource::<crate::plugins::PhysicsSteppedBySchedule>()
            .is_some()
            && !self.warned_double
        {
            self.warned_double = true;
            tracing::warn!(
                "[Physics] FixedPhysics::advance on a world a PhysicsPlugin already steps: the rigid step runs twice a frame. Use one of the two."
            );
        }
        if let Some(physics) = world.get_resource::<PhysicsWorld>() {
            self.tick.check(&physics, self.step, "FixedPhysics");
        }
        let steps = self.plan(dt);
        // Each driven body's pose now and where the caller wants it after the last step.
        let driven: Vec<(Entity, Transform, KinematicTarget)> = if steps > 1 {
            let transforms = world.query::<&Transform>();
            world
                .query::<(Entity, &KinematicTarget)>()
                .iter()
                .filter_map(|(entity, t)| transforms.get(entity).map(|from| (entity, *from, *t)))
                .collect()
        } else {
            Vec::new()
        };
        // Each kinematic body moved outside the step since the last one: where that step left it, and
        // where it was moved to.
        let moved: Vec<(Entity, Transform, Transform)> = if steps > 1 {
            world
                .get_resource::<crate::physics::world::PhysicsWorld>()
                .map_or_else(Vec::new, |physics| {
                    let targeted = world.query::<&KinematicTarget>();
                    world
                        .query::<(Entity, &crate::physics::RigidBody, &Transform)>()
                        .iter()
                        .filter(|(entity, body, _)| {
                            body.is_kinematic() && targeted.get(*entity).is_none()
                        })
                        .filter_map(|(entity, _, now)| {
                            let last = physics.last_pose(entity.id(), entity.generation())?;
                            (last.position != now.position || last.rotation != now.rotation)
                                .then_some((entity, last, *now))
                        })
                        .collect()
                })
        } else {
            Vec::new()
        };
        // Bodies drawn between the steps (`systems::interpolation`): the poses either side of each.
        if world
            .get_resource::<crate::systems::interpolation::InterpolationHistory>()
            .is_none()
        {
            world.insert_resource(crate::systems::interpolation::InterpolationHistory::default());
        }
        for step in 0..steps {
            if let Some(mut history) =
                world.get_resource_mut::<crate::systems::interpolation::InterpolationHistory>()
            {
                history.begin_step(world);
            }
            if !moved.is_empty() {
                let f = (step + 1) as f32 / steps as f32;
                let mut transforms = world.query_mut::<&mut Transform>();
                for (id, from, goal) in &moved {
                    if let Some(mut t) = transforms.get_mut(*id) {
                        if step + 1 == steps {
                            t.position = goal.position;
                            t.rotation = goal.rotation;
                        } else {
                            t.position = from.position.lerp(goal.position, f);
                            t.rotation = from.rotation.slerp(goal.rotation, f);
                        }
                    }
                }
            }
            if !driven.is_empty() {
                let f = (step + 1) as f32 / steps as f32;
                let mut targets = world.query_mut::<&mut KinematicTarget>();
                for (id, from, goal) in &driven {
                    if let Some(mut t) = targets.get_mut(*id) {
                        *t = if step + 1 == steps {
                            *goal
                        } else {
                            KinematicTarget::new(
                                from.position.lerp(goal.position, f),
                                from.rotation.slerp(goal.rotation, f),
                            )
                        };
                    }
                }
            }
            // Each part timed into the world's `FrameProfiler` when there is one, a scope per step:
            // `physics.vehicles`, `physics.characters`, `physics.step`, `physics.history`.
            // With `physics` alone too: see `physics` in this crate's Cargo.toml.
            {
                timed(world, "physics.vehicles", |world| {
                    gizmo_physics_dynamics::vehicle_controller_system(world, self.step);
                    gizmo_physics_dynamics::wheel_visual_system(world, self.step);
                    gizmo_physics_dynamics::boat_controller_system(world, self.step);
                    gizmo_physics_dynamics::sinking_system(world, self.step);
                });
                timed(world, "physics.characters", |world| {
                    gizmo_physics_dynamics::character_controller_system(world, self.step);
                    gizmo_physics_dynamics::fighter_frame_system(world, self.step);
                    gizmo_physics_dynamics::hit_detection_system(world, self.step);
                });
            }
            timed(world, "physics.step", |world| {
                systems::cpu_physics_step_system(world, self.step)
            });
            timed(world, "physics.history", |world| {
                if let Some(mut history) =
                    world.get_resource_mut::<crate::systems::interpolation::InterpolationHistory>()
                {
                    history.end_step(world);
                }
            });
        }
        let alpha = self.accumulator / self.step;
        if let Some(mut history) =
            world.get_resource_mut::<crate::systems::interpolation::InterpolationHistory>()
        {
            history.set_alpha(alpha);
        }
        steps
    }

    /// The bookkeeping half of [`advance`](Self::advance), without a world: adds `dt`, takes the
    /// whole steps out, applies the ceiling.
    fn plan(&mut self, dt: f32) -> u32 {
        if dt.is_finite() && dt > 0.0 {
            self.accumulator += dt;
        }
        let mut steps = 0;
        while self.accumulator >= self.step && steps < self.max_steps {
            self.accumulator -= self.step;
            steps += 1;
        }
        if steps == self.max_steps {
            self.accumulator = 0.0;
        }
        steps
    }

    /// The step length, in seconds.
    #[must_use]
    pub fn step(&self) -> f32 {
        self.step
    }

    /// How far the simulation is into the next step, `0.0..1.0` — the coefficient for
    /// `lerp(previous_pose, current_pose, alpha)` if the game keeps previous poses to blend.
    #[must_use]
    pub fn alpha(&self) -> f32 {
        (self.accumulator / self.step).clamp(0.0, 1.0)
    }

    /// Forgets the time owed — for a pause, or a level restart, where the time that passed
    /// should not be simulated afterwards.
    pub fn reset(&mut self) {
        self.accumulator = 0.0;
    }
}

impl Default for FixedPhysics {
    /// 60 steps per second.
    fn default() -> Self {
        Self::new(60)
    }
}

#[cfg(test)]
mod fixed_physics_tests {
    use super::super::*;
    use super::*;
    use crate::math::Quat;
    use crate::physics::components::Collider;

    /// The step count is fixed by the time spent, not by how it was split into frames: 1 s at
    /// 120 Hz is 120 steps whether it arrives as 60 frames, 144 frames or 37 uneven ones.
    #[test]
    fn the_same_time_takes_the_same_steps_at_any_frame_rate() {
        for frames in [60u32, 144, 240] {
            let mut p = FixedPhysics::new(120);
            let total: u32 = (0..frames).map(|_| p.plan(1.0 / frames as f32)).sum();
            assert!((119..=120).contains(&total), "{frames} fps: {total} steps");
        }
        // Uneven frames that add up to one second.
        let mut p = FixedPhysics::new(100);
        let pattern: [f32; 5] = [0.004, 0.031, 0.017, 0.009, 0.039];
        let mut t = 0.0;
        let mut total = 0;
        while t < 0.999 {
            let dt = pattern[total as usize % pattern.len()].min(1.0 - t);
            t += dt;
            total += p.plan(dt);
        }
        assert!((99..=100).contains(&total), "{total}");
    }

    /// A kinematic body given a new target once a frame moves through the frame's steps evenly.
    ///
    /// `KinematicTarget` reaches its target "in the next step". A frame that runs four steps used
    /// to spend the whole move in the first and stand still for three — the body moved in jerks at
    /// four times the speed asked. Measured in `labirent` (240 Hz physics, 60 fps): a ball at rest
    /// on a board starting to tilt at 0.6 rad/s, 3 m from its axis — a surface rising at 1.8 m/s —
    /// was thrown up at 3.7 m/s.
    #[test]
    fn a_kinematic_target_set_once_a_frame_is_spread_over_the_frames_steps() {
        // One step per substep of the world, at three of its rates: 1, 2 and 4 steps a 60 fps frame.
        for hz in [60, 120, 240] {
            kinematic_target_at(hz);
        }
    }

    fn kinematic_target_at(hz: u32) {
        use crate::physics::components::{KinematicTarget, RigidBody, Velocity};
        let mut world = crate::core::World::new();
        world.insert_resource(
            PhysicsWorld::new()
                .with_gravity(Vec3::new(0.0, -9.81, 0.0))
                .with_substep_rate(hz)
                .expect("in range"),
        );
        let mut plank = RigidBody::new_kinematic();
        plank.ccd_enabled = false;
        let board = world.spawn_bundle((
            Transform::new(Vec3::ZERO),
            plank,
            Velocity::default(),
            Collider::box_collider(Vec3::new(4.0, 0.1, 1.0)),
            KinematicTarget::new(Vec3::ZERO, Quat::IDENTITY),
        ));
        let mut body = RigidBody::new(0.2, true);
        let col = Collider::sphere(0.3);
        body.update_inertia_from_collider(&col);
        let ball = world.spawn_bundle((
            Transform::new(Vec3::new(-3.0, 0.4, 0.0)),
            body,
            Velocity::default(),
            col,
        ));
        let mut physics =
            FixedPhysics::for_world(&world.get_resource::<PhysicsWorld>().unwrap(), 1);
        let frame = 1.0 / 60.0;
        // Settle, then tilt the right edge down at 0.6 rad/s: the ball's side rises.
        for _ in 0..60 {
            physics.advance(&mut world, frame);
        }
        let (mut tilt, mut fastest_up) = (0.0f32, 0.0f32);
        for _ in 0..18 {
            tilt = (tilt + 0.6 * frame).min(0.16);
            if let Some(mut t) = world.query_mut::<&mut KinematicTarget>().get_mut(board) {
                *t = KinematicTarget::new(Vec3::ZERO, Quat::from_rotation_z(-tilt));
            }
            physics.advance(&mut world, frame);
            fastest_up = fastest_up.max(
                world
                    .query::<&Velocity>()
                    .get(ball)
                    .map_or(0.0, |v| v.linear.y),
            );
        }
        let surface = 0.6 * 3.0;
        assert!(
            fastest_up < surface * 1.25,
            "{hz} Hz: a ball on a surface rising at {surface} m/s was thrown up at {fastest_up:.2} m/s"
        );
        let at = world
            .query::<&Transform>()
            .get(board)
            .map(|t| t.rotation)
            .unwrap();
        assert!(
            at.angle_between(Quat::from_rotation_z(-tilt)) < 1e-5,
            "{hz} Hz: the board did not end on its target"
        );
    }

    /// A stall runs the ceiling and then forgets the rest instead of owing it.
    #[test]
    fn a_stall_runs_the_ceiling_and_drops_the_rest() {
        let mut p = FixedPhysics::new(60).with_max_steps(4);
        assert_eq!(p.plan(10.0), 4);
        assert_eq!(p.alpha(), 0.0, "the debt was dropped");
        assert_eq!(p.plan(1.0 / 60.0), 1, "the next ordinary frame is ordinary");
    }

    #[test]
    fn short_frames_bank_their_time_and_bad_input_adds_none() {
        let mut p = FixedPhysics::new(10);
        assert_eq!(p.plan(0.06), 0);
        assert!((p.alpha() - 0.6).abs() < 1e-5);
        assert_eq!(p.plan(f32::NAN), 0);
        assert_eq!(p.plan(-1.0), 0);
        assert_eq!(p.plan(0.05), 1);
        p.reset();
        assert_eq!(p.alpha(), 0.0);
        assert_eq!(FixedPhysics::with_step(0.0).step(), 1.0 / 60.0);
        assert_eq!(FixedPhysics::new(0).step(), 1.0);
    }

    /// A free-falling body in a world at `hz`, with no damping, so each substep adds exactly `g·dt`.
    fn falling_body(hz: u32) -> (crate::core::World, Entity) {
        let mut world = crate::core::World::new();
        world.insert_resource(
            PhysicsWorld::new()
                .with_gravity(Vec3::new(0.0, -9.81, 0.0))
                .with_substep_rate(hz)
                .expect("in range"),
        );
        let mut body = crate::physics::RigidBody::new(1.0, true);
        body.linear_damping = 0.0;
        let id = world.spawn_bundle((
            Transform::new(Vec3::new(0.0, 1000.0, 0.0)),
            body,
            crate::physics::Velocity::default(),
            Collider::sphere(0.5),
        ));
        (world, id)
    }

    /// **`for_world` steps exactly `k` of the world's substeps a step**, at 60, 120 and 240 Hz:
    /// the world holds nothing back after any step, and each step adds `k` substeps' worth of
    /// falling speed — never `k − 1` with the rest carried, never `k + 1`.
    #[test]
    fn for_world_steps_exactly_k_substeps_a_step() {
        for hz in [60, 120, 240] {
            for k in [1, 2, 4] {
                let (mut world, id) = falling_body(hz);
                let substep = world.get_resource::<PhysicsWorld>().unwrap().substep_dt();
                let mut physics =
                    FixedPhysics::for_world(&world.get_resource::<PhysicsWorld>().unwrap(), k);
                assert_eq!(physics.step(), k as f32 * substep);
                let errors = crate::systems::physics::errors_during(|| {
                    let mut before = 0.0f32;
                    for step in 0..240 {
                        assert_eq!(
                            physics.advance(&mut world, physics.step()),
                            1,
                            "{hz} Hz, k = {k}: step {step}"
                        );
                        assert_eq!(
                            world.get_resource::<PhysicsWorld>().unwrap().accumulator,
                            0.0,
                            "{hz} Hz, k = {k}: step {step} left time in the world"
                        );
                        let v = world
                            .query::<&crate::physics::Velocity>()
                            .get(id)
                            .unwrap()
                            .linear
                            .y;
                        let ran = (before - v) / (9.81 * substep);
                        assert!(
                            (ran - k as f32).abs() < 0.01,
                            "{hz} Hz: step {step} ran {ran:.3} substeps, not {k}"
                        );
                        before = v;
                    }
                });
                assert!(errors.is_empty(), "{hz} Hz, k = {k}: {errors:?}");
            }
        }
    }

    /// **`new(hz)` is checked against the world it drives**, on its first step and once: 120 fits a
    /// 240 Hz world; 100 is 2.4 substeps and 480 half of one, and each is logged with the rates that
    /// would fit.
    #[test]
    fn a_step_that_is_not_whole_substeps_is_reported_once() {
        let errors = |hz: u32| {
            let (mut world, _) = falling_body(240);
            let mut physics = FixedPhysics::new(hz);
            crate::systems::physics::errors_during(|| {
                for _ in 0..30 {
                    physics.advance(&mut world, 1.0 / 60.0);
                }
            })
        };
        assert!(errors(120).is_empty());
        let at_100 = errors(100);
        assert_eq!(at_100.len(), 1, "{at_100:?}");
        assert!(
            at_100[0].contains("FixedPhysics")
                && at_100[0].contains("240 Hz")
                && at_100[0].contains("not a whole number"),
            "{}",
            at_100[0]
        );
        let at_480 = errors(480);
        assert_eq!(at_480.len(), 1, "{at_480:?}");
        assert!(
            at_480[0].contains("shorter than one substep"),
            "{}",
            at_480[0]
        );
    }

    /// **The simple scene steps physics in whole substeps, at any world rate**: a 60 fps frame is
    /// one step of the substeps nearest 1/60 s, and the world holds nothing back after it. It cut the
    /// frame into a 16 ms piece and a 0.67 ms one, and on a 60 Hz world the first moved nothing.
    #[test]
    fn the_simple_scene_steps_whole_substeps() {
        for hz in [60, 120, 240] {
            let (mut world, id) = falling_body(hz);
            let mut state = SimpleSceneState::default();
            let input = Input::default();
            let mut before = 0.0f32;
            for frame in 0..120 {
                simple_scene_update(&mut world, &mut state, 1.0 / 60.0, &input);
                assert_eq!(
                    world.get_resource::<PhysicsWorld>().unwrap().accumulator,
                    0.0,
                    "{hz} Hz: frame {frame}"
                );
                let v = world
                    .query::<&crate::physics::Velocity>()
                    .get(id)
                    .unwrap()
                    .linear
                    .y;
                assert!(
                    ((before - v) - 9.81 / 60.0).abs() < 1e-3,
                    "{hz} Hz: frame {frame} gained {} m/s",
                    before - v
                );
                before = v;
            }
        }
    }

    /// The render stage draws and does nothing else: renderer settings forced there every frame
    /// overrode the game's own (and switched particles off for every game). The simple scene's
    /// stage is a bare `RenderWorld` — not `with_scene_render`'s, which switches the heavy passes
    /// off. Source guard — the stage needs a window to run.
    #[test]
    fn the_simple_scene_does_not_override_the_renderer_every_frame() {
        let src = include_str!("../simple.rs");
        let stage = src
            .split(".set_render_stage(")
            .nth(1)
            .and_then(|r| r.split('\n').next())
            .expect("the simple scene sets a render stage");
        assert_eq!(
            stage.trim(),
            "systems::render::RenderWorld::new())",
            "the simple scene's stage is no longer a bare copy of the world"
        );
        assert!(
            !src.contains(concat!("renderer.gpu_particles", " = None")),
            "particles are switched off for every simple scene again"
        );
        assert!(
            !src.contains(concat!("renderer.gpu_fluid", " = None")),
            "the fluid is taken away from every simple scene again, and a FluidSimulation with it"
        );
    }

    /// A `PhysicsWorld` the game's setup inserted survives; a world without one gets Earth's.
    #[test]
    fn the_setups_own_physics_world_is_kept() {
        let mut w = crate::core::World::new();
        w.insert_resource(PhysicsWorld::new().with_gravity(Vec3::new(0.0, -1.62, 0.0)));
        insert_scene_defaults(&mut w, AssetManager::new());
        let g = w
            .get_resource::<PhysicsWorld>()
            .map(|p| p.integrator.gravity);
        assert_eq!(
            g,
            Some(Vec3::new(0.0, -1.62, 0.0)),
            "the setup's Moon gravity was replaced"
        );

        let mut empty = crate::core::World::new();
        insert_scene_defaults(&mut empty, AssetManager::new());
        let g = empty
            .get_resource::<PhysicsWorld>()
            .map(|p| p.integrator.gravity);
        assert_eq!(g, Some(Vec3::new(0.0, -9.81, 0.0)));
        assert!(empty.get_resource::<AssetManager>().is_some());
    }

    /// `set_text` writes only a different content, says whether it did, and ignores an entity
    /// without a `Text`.
    #[test]
    fn set_text_writes_only_a_change() {
        use crate::renderer::components::{Text, TextAnchor};
        let mut w = crate::core::World::new();
        let font = crate::renderer::text::FontLibrary::default()
            .load(crate::renderer::text::synthetic::synthetic_face())
            .expect("the synthetic face parses");
        let e = w.spawn();
        w.add_component(
            e,
            Text::pinned(
                "a",
                font,
                12.0,
                TextAnchor::TopLeft,
                crate::math::Vec2::ZERO,
            ),
        );
        assert!(set_text(&mut w, e, "b"));
        assert!(
            !set_text(&mut w, e, "b"),
            "the same content is not a change"
        );
        assert_eq!(w.query::<&Text>().get(e).unwrap().content, "b");
        let bare = w.spawn();
        assert!(!set_text(&mut w, bare, "x"));
    }

    /// A simple scene has somewhere for debug lines to go, and a setup's own `Gizmos` survives.
    #[test]
    fn a_simple_scene_has_gizmos_and_keeps_the_setups() {
        let mut w = crate::core::World::new();
        insert_scene_defaults(&mut w, AssetManager::new());
        let mut g = w
            .get_resource_mut::<crate::renderer::Gizmos>()
            .expect("no Gizmos: draw_line goes nowhere");
        g.draw_line(Vec3::ZERO, Vec3::X, [1.0; 4]);
        assert_eq!(g.lines.len(), 2);
        drop(g);

        let mut own = crate::core::World::new();
        own.insert_resource(crate::renderer::Gizmos {
            depth_test: true,
            ..Default::default()
        });
        insert_scene_defaults(&mut own, AssetManager::new());
        assert!(
            own.get_resource::<crate::renderer::Gizmos>()
                .unwrap()
                .depth_test,
            "the setup's Gizmos was replaced"
        );
    }

    /// `advance` actually moves the world: a falling body falls exactly `steps` steps' worth, and
    /// the same total time split two ways leaves it bit-identical.
    #[test]
    fn advance_steps_the_world_independently_of_the_frame_split() {
        fn world_with_ball() -> (crate::core::World, Entity) {
            let mut w = crate::core::World::new();
            // 256 Hz, so a 128 Hz step is two whole substeps: on the default 240 Hz it was 1.875,
            // and the steps ran one or two substeps (`FixedPhysics::advance` now says so).
            w.insert_resource(
                PhysicsWorld::new()
                    .with_gravity(Vec3::new(0.0, -9.81, 0.0))
                    .with_substep_rate(256)
                    .expect("in range"),
            );
            let e = w.spawn_bundle((
                Transform::new(Vec3::new(0.0, 10.0, 0.0)),
                crate::physics::RigidBody::new(1.0, true),
                crate::physics::Velocity::default(),
                crate::physics::Collider::sphere(0.5),
            ));
            (w, e)
        }
        let y = |w: &crate::core::World, id: Entity| {
            w.query::<&Transform>().get(id).unwrap().position.y
        };

        // Powers of two, so the frame times are exact in f32 and both splits owe the same steps.
        let (mut a, ida) = world_with_ball();
        let mut pa = FixedPhysics::new(128);
        let steps_a: u32 = (0..64).map(|_| pa.advance(&mut a, 1.0 / 64.0)).sum();

        let (mut b, idb) = world_with_ball();
        let mut pb = FixedPhysics::new(128);
        let steps_b: u32 = (0..256).map(|_| pb.advance(&mut b, 1.0 / 256.0)).sum();

        assert_eq!((steps_a, steps_b), (128, 128));
        assert!(y(&a, ida) < 9.0, "the ball fell: {}", y(&a, ida));
        assert_eq!(
            y(&a, ida).to_bits(),
            y(&b, idb).to_bits(),
            "same steps, same world"
        );
    }

    /// A character driven by `FixedPhysics` falls and walks with `physics` alone — no
    /// `physics-dynamics`. Its step was behind that feature while the component was not: a game
    /// built with `physics` had a character that stood in the air and never moved, and nothing
    /// said why (Fenerci, 2026-12-19). Run it under the bare set too:
    /// `cargo test -p gizmo-engine --lib --no-default-features --features window,render,physics
    /// fixed_physics_steps_a_character`.
    #[test]
    fn fixed_physics_steps_a_character() {
        use crate::physics::components::CharacterController;
        use crate::physics::world::PhysicsWorld;
        use crate::physics::{Collider, RigidBody, Velocity};
        let mut w = crate::core::World::new();
        w.insert_resource(PhysicsWorld::new().with_gravity(Vec3::new(0.0, -9.81, 0.0)));
        w.spawn_bundle((
            Transform::new(Vec3::new(0.0, -1.0, 0.0)),
            RigidBody::new_static(),
            Velocity::default(),
            Collider::box_collider(Vec3::new(100.0, 1.0, 100.0)),
        ));
        let id = w.spawn_bundle((
            Transform::new(Vec3::new(0.0, 2.0, 0.0)),
            CharacterController {
                target_velocity: Vec3::new(2.0, 0.0, 0.0),
                ..Default::default()
            },
            Velocity::default(),
            Collider::capsule(0.3, 0.5),
        ));
        let mut physics = FixedPhysics::new(60);
        for _ in 0..120 {
            physics.advance(&mut w, 1.0 / 60.0);
        }
        let at = w.query::<&Transform>().get(id).unwrap().position;
        let grounded = w
            .query::<&CharacterController>()
            .get(id)
            .unwrap()
            .is_grounded;
        // Capsule centre at rest: 0.3 + 0.5 above the ground's top (y = 0).
        assert!(
            grounded && (at.y - 0.8).abs() < 0.1,
            "fell to the ground: {at}, grounded {grounded}"
        );
        assert!(at.x > 3.0, "walked +X at 2 m/s for 2 s: x = {}", at.x);
    }

    /// A car driven by `FixedPhysics` moves under its throttle: the vehicle controller runs in
    /// each step, before the rigid step it feeds. It did not run at all — a game on this driver
    /// had cars that sat still with the pedal down.
    #[cfg(feature = "physics-dynamics")]
    #[test]
    fn fixed_physics_drives_a_vehicle() {
        use crate::physics::vehicle::{Axle, VehicleController, Wheel};
        use crate::physics::world::PhysicsWorld;
        use crate::physics::{Collider, RigidBody, Velocity};
        let mut w = crate::core::World::new();
        w.insert_resource(PhysicsWorld::new().with_gravity(Vec3::new(0.0, -9.81, 0.0)));
        w.spawn_bundle((
            Transform::new(Vec3::new(0.0, -1.0, 0.0)),
            RigidBody::new_static(),
            Velocity::default(),
            Collider::box_collider(Vec3::new(100.0, 1.0, 100.0)),
        ));
        let collider = Collider::box_collider(Vec3::new(0.9, 0.3, 2.0));
        let mut body = RigidBody::new(900.0, true);
        body.update_inertia_from_collider(&collider);
        let mut car = VehicleController::new();
        for (x, z, axle, is_left) in [
            (-0.8, -1.4, Axle::Front, true),
            (0.8, -1.4, Axle::Front, false),
            (-0.8, 1.4, Axle::Rear, true),
            (0.8, 1.4, Axle::Rear, false),
        ] {
            car.add_wheel(Wheel {
                attachment_local_pos: Vec3::new(x, 0.0, z),
                axle_type: axle,
                is_left,
                radius: 0.35,
                suspension_rest_length: 0.4,
                suspension_max_travel: 0.3,
                ..Default::default()
            });
        }
        car.throttle_input = 1.0;
        let id = w.spawn_bundle((
            Transform::new(Vec3::new(0.0, 0.6, 0.0)),
            body,
            Velocity::default(),
            collider,
            car,
        ));
        let mut physics = FixedPhysics::new(120);
        for _ in 0..150 {
            physics.advance(&mut w, 1.0 / 60.0);
        }
        let z = w.query::<&Transform>().get(id).unwrap().position.z;
        assert!(z < -0.5, "the throttled car went forward (−Z): z = {z}");
    }
}
