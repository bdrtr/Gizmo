//! Per-frame simulation stepping: the fixed-timestep loop and the once-per-frame update.
//!
//! # Why there are two schedules
//!
//! Until 0.9 the windowed runtime had exactly one [`Schedule`](gizmo_core::system::Schedule), and it ran **only** inside
//! the fixed-timestep loop. That loop executes zero or more times per rendered frame,
//! depending on how much simulated time has accumulated — so with the renderer's then-default
//! `PresentMode::AutoNoVsync` pushing several hundred frames per second against a 60 Hz
//! accumulator, the *majority* of rendered frames ran no systems at all. (The default is
//! `AutoVsync` since 2026-11-14; a display above 60 Hz still renders frames with no fixed step.)
//!
//! That is fine for physics, which is what the loop is for. It is wrong for everything
//! else, and it broke input in a way that is hard to see and easy to blame on hardware:
//! `Input` is captured once per rendered frame and its edges (`is_key_just_pressed`,
//! `mouse_delta`) are cleared once per rendered frame, but were consumed 0..N times. On a
//! frame with no fixed step, a keypress was written and cleared without any system
//! observing it. Taps went missing; mouse motion arrived in fragments.
//!
//! So there are now two:
//!
//! - **fixed** — runs `0..N` times per frame at a constant `dt`. Physics, and anything
//!   that must be deterministic or frame-rate independent. This is the existing
//!   `App::schedule`; nothing moved out of it.
//! - **update** — runs **exactly once** per rendered frame with the real frame `dt`.
//!   Gameplay, cameras, UI, input edges. This is `App::update_schedule`, reached through
//!   [`App::add_update_system`](crate::windowed::App::add_update_system).
//!
//! The split exists because the two have incompatible timing needs: simulation has to advance
//! in equal slices to stay reproducible, while input edges and camera motion have to be sampled
//! once per rendered frame or they stutter and double-fire.
//!
//! # Ordering
//!
//! [`run_fixed_and_update`](crate::frame::run_fixed_and_update) runs the fixed steps first, then computes the interpolation
//! alpha, then runs update. Update therefore observes the simulation *after* this frame's
//! physics, and can read [`PhysicsTime::alpha`](gizmo_core::time::PhysicsTime::alpha) — which is the fraction of a step that has
//! accumulated but not been simulated.
//!
//! **Nothing in the engine spends that alpha**, and the wording above used to imply otherwise
//! by promising "the last two simulated states": the engine keeps exactly one. There is no
//! previous `Transform` anywhere in the workspace, so the renderer draws the pose the last fixed
//! step left behind and holds it — measured at 144 Hz against a 60 Hz step, for two or three
//! frames in an irregular pattern. A game that wants interpolation snapshots its own poses each
//! fixed step and blends them with this alpha; see [`PhysicsTime::alpha`](gizmo_core::time::PhysicsTime::alpha) for the numbers.

use gizmo_core::system::Schedule;
use gizmo_core::time::PhysicsTime;
use gizmo_core::world::World;

/// What [`run_fixed_and_update`] did this frame. Useful for tracing and for tests that
/// need to assert the loop actually behaved like a fixed-timestep accumulator.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct FrameSteps {
    /// How many times the fixed schedule ran. Zero is normal and expected on a frame
    /// shorter than the fixed step; a large number means the accumulator is catching up
    /// after a stall.
    pub fixed_steps: u32,
    /// The fixed timestep used, in seconds.
    pub fixed_dt: f32,
    /// Interpolation factor left in the accumulator after the last step, `0.0..1.0`:
    /// `render_pos = lerp(prev_physics_pos, curr_physics_pos, alpha)` — a lerp the engine does
    /// not perform, since it stores no `prev_physics_pos`. See [`PhysicsTime::alpha`].
    ///
    /// A **copy** of what [`PhysicsTime`] holds, for tracing and tests; the resource is the
    /// authority, and is where a game should read it from.
    pub alpha: f32,
}

/// Advance the world's [`Time`](gizmo_core::time::Time) by one frame of wall clock and return the **simulated** delta.
///
/// The return value is `Time::dt()` — the raw delta scaled by `time_scale` and then clamped to
/// `max_dt` — which is what a runtime should feed the fixed-timestep loop, while the update hook
/// keeps getting the raw delta so cameras and UI stay smooth through a pause. Creates the
/// resource if the world has none, the same way [`run_fixed_and_update`] creates a
/// [`PhysicsTime`].
///
/// **It exists because the two runtimes disagreed about whether `Time` exists at all.** The
/// windowed loop did this inline; the headless one never touched `Time` and handed the raw
/// wall-clock delta straight to the fixed loop. So a headless game had no `Res<Time>` — no
/// `dt()`, no `elapsed()`, no `frame()` — and `set_time_scale` did nothing there, including
/// `0.0`, which is supposed to be pause. That is the same defect the headless loop's own comment
/// records having fixed one layer up ("a plugin could not be written once and behave the same in
/// both"), left standing one layer down. One function now, called by both.
pub fn advance_time(world: &mut World, raw_dt: f32) -> f32 {
    if world.get_resource::<gizmo_core::time::Time>().is_some() {
        let mut time = world
            .get_resource_mut::<gizmo_core::time::Time>()
            .expect("just checked");
        time.update(raw_dt);
        time.dt()
    } else {
        let mut time = gizmo_core::time::Time::new();
        time.update(raw_dt);
        let sim_dt = time.dt();
        world.insert_resource(time);
        sim_dt
    }
}

/// Advance one rendered frame: drain the fixed-timestep accumulator, then run the
/// per-frame update schedule exactly once.
///
/// `sim_dt` is the *simulated* delta — `Time::dt()`, already scaled by `time_scale` and
/// clamped — and feeds the accumulator, so `set_time_scale(0.0)` genuinely stops physics.
/// `frame_dt` is the raw wall-clock frame delta handed to the update schedule, so cameras
/// and UI keep moving smoothly even while the simulation is paused.
///
/// With the `network` feature, a world holding a `RollbackManager` (`gizmo_net::rollback`) is
/// rolled back here first when a remote input says it mispredicted, and every fixed step is
/// recorded for the next rollback. Every runtime's frame comes through this function, which is why
/// it is done here: until 2026-11-22 only the windowed loop did either, so a headless app with a
/// `RollbackManager` never rolled back and never recorded a tick.
///
/// Inserts a default [`PhysicsTime`] if the world has none, so a caller that never
/// configured one still gets a working fixed step.
pub fn run_fixed_and_update(
    world: &mut World,
    fixed_schedule: &mut Schedule,
    update_schedule: &mut Schedule,
    sim_dt: f32,
    frame_dt: f32,
) -> FrameSteps {
    if world.get_resource::<PhysicsTime>().is_none() {
        world.insert_resource(PhysicsTime::default());
    }
    // A mispredicted tick is rewound and re-simulated up to the present before anything of this
    // frame runs, where the windowed loop did it before this function took it over.
    #[cfg(feature = "network")]
    service_rollback(world, fixed_schedule);

    // The event queues first: what last frame sent becomes readable, for this whole frame — every
    // registered queue, once (`World::update_events`). Here, because every runtime's frame comes
    // through this function and nothing else rotates them.
    world.update_events();
    // State machines next (`gizmo_core::state::add_state`): a switch requested last frame is
    // applied, its `on_exit` / `on_enter` hooks run, and then every schedule of this frame — fixed
    // steps and update alike — sees the one state. Nothing happens in a world without one.
    gizmo_core::state::run_state_drivers(world);
    gizmo_core::system::run_startup_systems(world);

    let fixed_dt = {
        let mut pt = world
            .get_resource_mut::<PhysicsTime>()
            .expect("PhysicsTime was just ensured");
        pt.accumulate(sim_dt);
        pt.fixed_dt()
    };

    let mut fixed_steps = 0u32;
    loop {
        let should = world
            .get_resource::<PhysicsTime>()
            .map(|pt| pt.should_step())
            .unwrap_or(false);
        if !should {
            break;
        }

        fixed_schedule.run(world, fixed_dt);
        // The step's debug lines are kept until the next step, not until the end of this frame:
        // see `Gizmos`, and the test below.
        #[cfg(feature = "render")]
        if let Some(mut gizmos) = world.get_resource_mut::<gizmo_renderer::Gizmos>() {
            gizmos.end_fixed_step();
        }
        // The step, as the next rollback will rewind to it.
        #[cfg(feature = "network")]
        if let Some(mut rollback) = world.get_resource_mut::<gizmo_net::rollback::RollbackManager>()
        {
            rollback.end_frame(world);
        }

        world
            .get_resource_mut::<PhysicsTime>()
            .expect("PhysicsTime cannot vanish mid-loop")
            .consume_step();
        fixed_steps += 1;
    }

    let alpha = {
        let mut pt = world
            .get_resource_mut::<PhysicsTime>()
            .expect("PhysicsTime cannot vanish");
        pt.compute_alpha();
        pt.alpha()
    };

    // Exactly once, no matter how many (or how few) fixed steps ran above. This is the
    // line the whole module exists for.
    update_schedule.run(world, frame_dt);

    // A game's `AudioManager` is a resource it inserts itself, and until 2026-11-02 nothing ticked
    // it: every sound it played stayed in the manager after it ended (a sink and a mixer route
    // each, for every footstep of the session), and a volume slider moved while music played
    // never reached the music — both are `update`'s job, and only the opt-in 3D audio system
    // called it. Now every frame does, fades included, on the real frame time.
    #[cfg(feature = "audio")]
    if let Some(mut audio) = world.get_resource_mut::<gizmo_audio::AudioManager>() {
        audio.tick(frame_dt);
    }

    if fixed_steps > 0 {
        tracing::debug!(
            steps = fixed_steps,
            fixed_dt,
            alpha,
            "[frame] fixed-timestep physics steps"
        );
    }

    FrameSteps {
        fixed_steps,
        fixed_dt,
        alpha,
    }
}

/// Rewind to a mispredicted tick and silently re-simulate up to the present.
///
/// `begin_frame` restores both halves of the snapshot (the ECS components and the physics
/// world — see `gizmo_net`), then this catches up tick by tick on the fixed schedule, recording
/// each re-simulated frame so a second rollback into the same window still has something to
/// rewind to. The windowed loop's own method until 2026-11-22.
#[cfg(feature = "network")]
fn service_rollback(world: &mut World, fixed_schedule: &mut Schedule) {
    let mut rollback_needed = false;
    let mut rm = world.remove_resource::<gizmo_net::rollback::RollbackManager>();

    if let Some(ref mut manager) = rm {
        rollback_needed = manager.begin_frame(world);
    }

    if rollback_needed {
        let target_tick = rm.as_ref().unwrap().latest_tick;

        // The `clear_bodies()` that used to be here is gone. It threw
        // the physics world away so `sync_bodies` would rebuild it
        // from the ECS — a resync that made sense while the ECS was
        // the only thing being restored. `begin_frame` now restores
        // the physics world itself (joints, accumulator, contact
        // cache), and clearing it afterwards would discard exactly
        // that.

        let fixed_dt = world
            .get_resource::<gizmo_core::time::PhysicsTime>()
            .map(|pt| pt.fixed_dt())
            .unwrap_or(1.0 / 60.0);

        let mut catchup_steps = 0u32;
        loop {
            let curr = rm.as_ref().unwrap().current_tick;
            if curr >= target_tick {
                break;
            }

            // Simüle et (Geçmişten Günümüze Fast-Forward)
            // Dikkat: rm World'de olmadığı için içeride rollback.rs çalışmayabilir.
            // Ama physics_step_system RollbackManager'i kullanmıyor!
            fixed_schedule.run(world, fixed_dt);

            // Yeni geçmiş karesini hafızaya al. `record_resimulated_tick`
            // captures BOTH halves — this loop used to inline the wire
            // half only, which is how the physics snapshot came to be
            // missing from the catch-up path as well as the rewind.
            if let Some(ref mut manager) = rm {
                manager.record_resimulated_tick(world);
            }
            catchup_steps += 1;
        }
        if catchup_steps > 0 {
            tracing::debug!(
                catchup_steps,
                target_tick,
                "[frame] rollback fast-forward re-simulated ticks"
            );
        }
    }

    // Tekrar yerine koy
    if let Some(manager) = rm {
        world.insert_resource(manager);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A startup system is an ordinary one, with a query and commands, and it runs once: after the
    /// initial state's `on_enter`, before the first fixed step and update.
    #[test]
    fn a_startup_system_runs_once_before_the_first_frame() {
        use gizmo_core::prelude::*;
        #[derive(Clone)]
        struct Seed(u32);
        #[derive(Clone)]
        struct Grown;
        gizmo_core::impl_component!(Seed, Grown);
        #[derive(Default)]
        struct Log(Vec<&'static str>);
        #[derive(Clone, PartialEq, Eq)]
        enum Screen {
            Only,
        }

        fn grow(seeds: Query<(Entity, &Seed)>, mut commands: Commands, mut log: ResMut<Log>) {
            log.0.push("startup");
            for (entity, seed) in &seeds {
                assert_eq!(seed.0, 7);
                commands.entity(entity).insert(Grown);
            }
        }
        fn update(mut log: ResMut<Log>, grown: Query<&Grown>) {
            assert_eq!(
                grown.iter().count(),
                1,
                "the startup system's commands are applied by then"
            );
            log.0.push("update");
        }

        let mut world = World::new();
        world.insert_resource(Log::default());
        let seed = world.spawn();
        world.add_component(seed, Seed(7));
        gizmo_core::state::add_state(&mut world, Screen::Only);
        gizmo_core::state::on_enter(&mut world, Screen::Only, |w| {
            w.get_resource_mut::<Log>().unwrap().0.push("enter");
        });
        gizmo_core::system::add_startup_system(&mut world, grow);
        let (mut fixed, mut updates) = (Schedule::new(), Schedule::new());
        updates.add_di_system(update);
        run_fixed_and_update(&mut world, &mut fixed, &mut updates, 0.0, 0.016);
        run_fixed_and_update(&mut world, &mut fixed, &mut updates, 0.0, 0.016);
        assert_eq!(
            world.get_resource::<Log>().unwrap().0,
            ["enter", "startup", "update", "update"]
        );
    }
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    /// A system that bumps a shared counter and records the `dt` it was handed.
    fn counting_system(
        runs: Arc<AtomicU32>,
        dts: Arc<std::sync::Mutex<Vec<f32>>>,
    ) -> impl FnMut(&World, f32) + Send + Sync + 'static {
        move |_world: &World, dt: f32| {
            runs.fetch_add(1, Ordering::Relaxed);
            dts.lock().unwrap().push(dt);
        }
    }

    struct Harness {
        world: World,
        fixed: Schedule,
        update: Schedule,
        fixed_runs: Arc<AtomicU32>,
        update_runs: Arc<AtomicU32>,
        fixed_dts: Arc<std::sync::Mutex<Vec<f32>>>,
        update_dts: Arc<std::sync::Mutex<Vec<f32>>>,
    }

    impl Harness {
        fn new(hz: u32) -> Self {
            let mut world = World::new();
            world.insert_resource(PhysicsTime::new(hz));

            let fixed_runs = Arc::new(AtomicU32::new(0));
            let update_runs = Arc::new(AtomicU32::new(0));
            let fixed_dts = Arc::new(std::sync::Mutex::new(Vec::new()));
            let update_dts = Arc::new(std::sync::Mutex::new(Vec::new()));

            let mut fixed = Schedule::new();
            fixed.add_system(counting_system(fixed_runs.clone(), fixed_dts.clone()));
            let mut update = Schedule::new();
            update.add_system(counting_system(update_runs.clone(), update_dts.clone()));

            Self {
                world,
                fixed,
                update,
                fixed_runs,
                update_runs,
                fixed_dts,
                update_dts,
            }
        }

        fn frame(&mut self, dt: f32) -> FrameSteps {
            run_fixed_and_update(&mut self.world, &mut self.fixed, &mut self.update, dt, dt)
        }
    }

    /// The regression this module exists for.
    ///
    /// At 600 fps against a 60 Hz accumulator, nine frames out of ten take no fixed step.
    /// Before the split, a system registered on the only schedule ran on just those tenth
    /// frames — and because `Input` is captured and cleared once per *rendered* frame, a
    /// keypress landing on any of the other nine was never observed by anything.
    #[test]
    fn update_runs_every_frame_even_when_no_fixed_step_does() {
        let mut h = Harness::new(60);
        let dt = 1.0 / 600.0; // ten rendered frames per fixed step

        for _ in 0..9 {
            let steps = h.frame(dt);
            assert_eq!(steps.fixed_steps, 0, "accumulator should not be full yet");
        }

        assert_eq!(
            h.fixed_runs.load(Ordering::Relaxed),
            0,
            "nine short frames must not advance the fixed schedule"
        );
        assert_eq!(
            h.update_runs.load(Ordering::Relaxed),
            9,
            "the update schedule must run on every rendered frame regardless"
        );

        // The tenth frame tips the accumulator over.
        let steps = h.frame(dt);
        assert_eq!(steps.fixed_steps, 1);
        assert_eq!(h.fixed_runs.load(Ordering::Relaxed), 1);
        assert_eq!(h.update_runs.load(Ordering::Relaxed), 10);
    }

    /// The mirror case: one long frame runs the fixed schedule several times, and update
    /// still exactly once. A system that assumed one-run-per-frame on the old single
    /// schedule was silently running N times here.
    #[test]
    fn update_runs_once_even_when_several_fixed_steps_do() {
        let mut h = Harness::new(60);

        let steps = h.frame(4.5 / 60.0); // four and a half fixed steps' worth
        assert_eq!(steps.fixed_steps, 4, "four whole steps fit");
        assert_eq!(h.fixed_runs.load(Ordering::Relaxed), 4);
        assert_eq!(
            h.update_runs.load(Ordering::Relaxed),
            1,
            "update is once per rendered frame, not once per simulation step"
        );
        assert!(
            (steps.alpha - 0.5).abs() < 1e-3,
            "half a step should remain in the accumulator, got alpha={}",
            steps.alpha
        );
    }

    /// The two schedules are handed different deltas on purpose: fixed gets the constant
    /// step, update gets the real frame time. Feeding update the fixed dt would make
    /// camera motion lurch whenever the step count changed.
    #[test]
    fn fixed_gets_the_constant_step_and_update_gets_the_frame_delta() {
        let mut h = Harness::new(60);
        let frame_dt = 2.5 / 60.0;
        h.frame(frame_dt);

        let fixed_dts = h.fixed_dts.lock().unwrap().clone();
        let update_dts = h.update_dts.lock().unwrap().clone();

        assert_eq!(fixed_dts.len(), 2);
        for d in &fixed_dts {
            assert!(
                (d - 1.0 / 60.0).abs() < 1e-6,
                "fixed schedule must always see the constant step, saw {d}"
            );
        }
        assert_eq!(update_dts.len(), 1);
        assert!(
            (update_dts[0] - frame_dt).abs() < 1e-6,
            "update schedule must see the real frame delta, saw {}",
            update_dts[0]
        );
    }

    /// A paused simulation (`time_scale = 0` upstream, which arrives here as `sim_dt = 0`)
    /// must still run update, or the camera and UI freeze along with the physics.
    #[test]
    fn a_paused_simulation_still_runs_update() {
        let mut h = Harness::new(60);
        let steps = run_fixed_and_update(
            &mut h.world,
            &mut h.fixed,
            &mut h.update,
            0.0,        // sim_dt — paused
            1.0 / 60.0, // frame_dt — wall clock keeps going
        );
        assert_eq!(steps.fixed_steps, 0);
        assert_eq!(h.fixed_runs.load(Ordering::Relaxed), 0);
        assert_eq!(
            h.update_runs.load(Ordering::Relaxed),
            1,
            "pausing the simulation must not pause the frame"
        );
    }

    /// Every fixed step is recorded for the next rollback: once per step, not once per frame, and
    /// not at all on a frame in which the simulation did not advance. This was a test of the
    /// per-step hook the windowed loop recorded through, until the frame did it itself.
    ///
    /// Asserted against the reported step count rather than a literal, deliberately: at
    /// 60 Hz the fixed step is not representable in binary, so a `sim_dt` of exactly
    /// `3.0 / 60.0` yields 2.9999994 steps' worth and the loop runs twice. Hard-coding
    /// "3" here would be testing f32 rounding, not the contract.
    #[cfg(feature = "network")]
    #[test]
    fn every_fixed_step_is_recorded_for_rollback_and_only_those() {
        use gizmo_net::rollback::RollbackManager;
        let mut h = Harness::new(60);
        h.world.insert_resource(RollbackManager::new(60));

        let steps = h.frame(3.5 / 60.0);
        assert!(
            steps.fixed_steps >= 3,
            "expected several steps, got {}",
            steps.fixed_steps
        );
        let recorded = h
            .world
            .get_resource::<RollbackManager>()
            .unwrap()
            .current_tick;
        assert_eq!(
            recorded,
            u64::from(steps.fixed_steps),
            "one record per fixed step"
        );
        assert_eq!(
            h.fixed_runs.load(Ordering::Relaxed),
            steps.fixed_steps,
            "and the fixed schedule agrees"
        );

        let steps = h.frame(1.0 / 600.0);
        assert_eq!(steps.fixed_steps, 0);
        assert_eq!(
            h.world
                .get_resource::<RollbackManager>()
                .unwrap()
                .current_tick,
            recorded,
            "a frame that did not step records nothing"
        );
        assert_eq!(
            h.update_runs.load(Ordering::Relaxed),
            2,
            "but update still ran"
        );
    }

    /// A misprediction is rolled back by the shared frame, so by every runtime: the world goes
    /// back to the tick after the mispredicted one and the fixed schedule re-simulates up to the
    /// present before the frame's own steps. Until 2026-11-22 only the windowed loop did this, and
    /// a headless app with a `RollbackManager` (a dedicated host, a bot, a test) kept its
    /// mispredicted past.
    #[cfg(feature = "network")]
    #[test]
    fn a_misprediction_is_rolled_back_and_resimulated_by_the_frame() {
        use gizmo_net::rollback::RollbackManager;
        let mut h = Harness::new(60);
        h.world.insert_resource(RollbackManager::new(60));
        while h
            .world
            .get_resource::<RollbackManager>()
            .unwrap()
            .latest_tick
            < 10
        {
            h.frame(1.0 / 60.0);
        }
        let latest = h
            .world
            .get_resource::<RollbackManager>()
            .unwrap()
            .latest_tick;
        let runs_before = h.fixed_runs.load(Ordering::Relaxed);

        const MISPREDICTED: u64 = 4;
        h.world
            .get_resource_mut::<RollbackManager>()
            .unwrap()
            .rollback_target_tick = Some(MISPREDICTED);
        let steps = h.frame(0.0);

        assert_eq!(steps.fixed_steps, 0, "the frame itself had no time to step");
        let resimulated = h.fixed_runs.load(Ordering::Relaxed) - runs_before;
        assert_eq!(
            u64::from(resimulated),
            latest - (MISPREDICTED + 1),
            "re-simulated from the tick after the mispredicted one up to the present"
        );
        let rollback = h.world.get_resource::<RollbackManager>().unwrap();
        assert_eq!(rollback.current_tick, latest, "back at the present");
        assert_eq!(
            rollback.rollback_target_tick, None,
            "and the rollback is done"
        );
    }

    /// A world that never configured `PhysicsTime` still gets a working fixed step rather
    /// than silently never stepping.
    #[test]
    fn a_missing_physics_time_resource_is_created_rather_than_skipped() {
        let mut world = World::new();
        assert!(world.get_resource::<PhysicsTime>().is_none());

        let mut fixed = Schedule::new();
        let mut update = Schedule::new();
        let steps = run_fixed_and_update(&mut world, &mut fixed, &mut update, 1.0, 1.0);

        assert!(world.get_resource::<PhysicsTime>().is_some());
        assert!(
            steps.fixed_steps > 0,
            "a full second of simulated time must produce fixed steps"
        );
    }

    /// **`advance_time` creates the clock if the world has none** — which is the whole of what the
    /// headless runtime was missing. A game there had no `Res<Time>` at all: no `dt()`, no
    /// `elapsed()`, no `frame()`.
    #[test]
    fn advance_time_creates_the_clock_and_returns_the_simulated_delta() {
        use gizmo_core::time::Time;

        let mut world = World::new();
        assert!(
            world.get_resource::<Time>().is_none(),
            "the fixture starts without one"
        );

        let sim_dt = advance_time(&mut world, 1.0 / 60.0);
        assert!(
            (sim_dt - 1.0 / 60.0).abs() < 1e-6,
            "an ordinary frame passes through untouched: {sim_dt}"
        );

        let time = world.get_resource::<Time>().expect("it was created");
        assert_eq!(time.frame(), 1, "and the frame counter started");
        assert!(
            (time.dt() - sim_dt).abs() < 1e-9,
            "the resource agrees with the return value"
        );
    }

    /// It keeps using the clock the game configured rather than replacing it, so `set_time_scale`
    /// and a custom `max_dt` survive from frame to frame.
    #[test]
    fn advance_time_honours_the_clock_the_game_configured() {
        use gizmo_core::time::Time;

        let mut world = World::new();
        let mut time = Time::new();
        time.set_time_scale(0.0); // pause
        world.insert_resource(time);

        let sim_dt = advance_time(&mut world, 1.0 / 60.0);
        assert_eq!(
            sim_dt, 0.0,
            "time_scale 0.0 is pause, and this is the value that feeds the fixed loop — it did \
             nothing at all on the headless path, where no Time existed to read"
        );

        {
            let mut time = world.get_resource_mut::<Time>().expect("still there");
            time.set_time_scale(0.5);
        }
        let half = advance_time(&mut world, 1.0 / 60.0);
        assert!(
            (half - (1.0 / 120.0)).abs() < 1e-6,
            "half speed halves the simulated delta: {half}"
        );

        let elapsed = world.get_resource::<Time>().expect("still there").elapsed();
        assert!(
            (elapsed - (1.0 / 120.0)).abs() < 1e-6,
            "and elapsed counts SIMULATED time, so the paused frame added nothing: {elapsed}"
        );
    }

    /// A stalled frame is clamped by `max_dt`, which is the ceiling that actually governs the
    /// fixed loop's catch-up — see `PhysicsTime`'s docs on the three of them.
    #[test]
    fn advance_time_clamps_a_stall() {
        use gizmo_core::time::Time;

        let mut world = World::new();
        let sim_dt = advance_time(&mut world, 1.0); // a one-second stall
        assert!(
            (sim_dt - 0.05).abs() < 1e-6,
            "clamped to the default max_dt of 50 ms, not passed through: {sim_dt}"
        );
        assert!(
            world.get_resource::<Time>().expect("created").raw_dt() > 0.9,
            "the raw delta is still readable — the clamp is on the simulated one"
        );
    }

    /// **Both runtimes take the simulated delta from the same place.** A source-shape guard,
    /// because neither loop can be driven from a test: the windowed one needs a window and the
    /// headless one never returns. Comments are cut first — this file's prose names the call.
    #[test]
    fn both_runtimes_feed_the_fixed_loop_the_simulated_delta() {
        fn code_only(src: &str) -> String {
            src.lines()
                .map(|line| {
                    let bytes = line.as_bytes();
                    let mut end = line.len();
                    let mut i = 0;
                    while i + 1 < bytes.len() {
                        if bytes[i] == b'/'
                            && bytes[i + 1] == b'/'
                            && (i == 0 || bytes[i - 1] != b':')
                        {
                            end = i;
                            break;
                        }
                        i += 1;
                    }
                    &line[..end]
                })
                .collect::<Vec<_>>()
                .join("\n")
        }

        for (name, src) in [
            ("headless", include_str!("headless.rs")),
            ("windowed", include_str!("windowed/event.rs")),
        ] {
            let code: String = code_only(src)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            assert!(
                code.contains("advance_time(&mutself.world,dt)"),
                "{name} must take its simulated delta from `advance_time`"
            );
            assert!(
                !code.contains("run_fixed_and_update(&mutself.world,&mutself.schedule,&mutself.update_schedule,dt,dt,"),
                "{name} is feeding the RAW delta to the fixed loop again — that is the defect \
                 where a headless game had no clock and `set_time_scale` did nothing"
            );
        }
    }

    /// A driven state switch is applied before either schedule runs, so the frame it lands in is
    /// one state throughout: an update system reading `State` sees the new value on that very
    /// frame, and an `on_enter` hook has already run when it does.
    #[test]
    fn a_state_switch_lands_before_the_frames_schedules() {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum Mode {
            Menu,
            Play,
        }
        let mut world = World::new();
        world.insert_resource(PhysicsTime::new(60));
        gizmo_core::state::add_state(&mut world, Mode::Menu);
        let entered = Arc::new(AtomicU32::new(0));
        let e = entered.clone();
        gizmo_core::state::on_enter(&mut world, Mode::Play, move |_| {
            e.fetch_add(1, Ordering::Relaxed);
        });
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (s, e) = (seen.clone(), entered.clone());
        let mut update = Schedule::new();
        update.add_system(move |world: &World, _dt: f32| {
            let mode = *world
                .get_resource::<gizmo_core::state::State<Mode>>()
                .unwrap()
                .get();
            s.lock().unwrap().push((mode, e.load(Ordering::Relaxed)));
        });
        let mut fixed = Schedule::new();

        run_fixed_and_update(&mut world, &mut fixed, &mut update, 0.001, 0.001);
        world
            .get_resource_mut::<gizmo_core::state::State<Mode>>()
            .unwrap()
            .set(Mode::Play);
        run_fixed_and_update(&mut world, &mut fixed, &mut update, 0.001, 0.001);

        assert_eq!(*seen.lock().unwrap(), [(Mode::Menu, 0), (Mode::Play, 1)]);
    }

    /// The frame loop ticks a game's `AudioManager`: a sound faded out over 0.1 s is stopped
    /// after 0.2 s of frames, with nobody but the loop calling into the manager.
    ///
    /// Needs a real output device (CI has none): `cargo test -p gizmo-app --features audio --
    /// --ignored the_frame_loop_ticks`.
    #[cfg(feature = "audio")]
    #[test]
    #[ignore = "needs a real audio output device — run with --ignored"]
    fn the_frame_loop_ticks_the_audio_manager() {
        use gizmo_audio::AudioManager;
        let mut audio = AudioManager::new().expect("an audio output device");
        audio.load_samples("hum", &vec![0.0; 4410], 44_100);
        let id = audio.play_looped("hum").unwrap();
        audio.fade_out(id, 0.1);
        let mut world = World::new();
        world.insert_resource(audio);
        let (mut fixed, mut update) = (Schedule::new(), Schedule::new());
        for _ in 0..12 {
            run_fixed_and_update(&mut world, &mut fixed, &mut update, 1.0 / 60.0, 1.0 / 60.0);
        }
        assert_eq!(
            world
                .get_resource::<AudioManager>()
                .unwrap()
                .mixer()
                .fade_of(id),
            0.0,
            "the fade ran"
        );
        // `stop` is a request to rodio's thread; poll for it with a ceiling, as the audio
        // crate's own stop test does.
        let mut stopped = false;
        for _ in 0..100 {
            run_fixed_and_update(&mut world, &mut fixed, &mut update, 0.0, 0.0);
            if !world.get_resource::<AudioManager>().unwrap().is_playing(id) {
                stopped = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(stopped, "the faded-out loop was stopped");
    }

    /// A fixed-step system's debug lines are drawn once per frame — on a frame with no step and
    /// on a frame with two — and a per-frame system's once.
    #[test]
    #[cfg(feature = "render")]
    fn each_schedules_debug_lines_are_drawn_once() {
        use gizmo_math::Vec3;
        use gizmo_renderer::Gizmos;
        fn draw(world: &World, x: f32) {
            let mut g = world.get_resource_mut::<Gizmos>().unwrap();
            g.draw_line(Vec3::new(x, 0.0, 0.0), Vec3::new(x, 1.0, 0.0), [1.0; 4]);
        }
        let mut world = World::new();
        world.insert_resource(PhysicsTime::new(60));
        world.insert_resource(Gizmos::default());
        let mut fixed = Schedule::new();
        fixed.add_system(|w: &World, _dt: f32| draw(w, 1.0));
        let mut update = Schedule::new();
        update.add_system(|w: &World, _dt: f32| draw(w, 2.0));

        let step = 1.0 / 60.0;
        // One step, then none, then two.
        for (dt, steps) in [(step * 1.01, 1), (step * 0.3, 0), (step * 1.9, 2)] {
            let ran = run_fixed_and_update(&mut world, &mut fixed, &mut update, dt, dt);
            assert_eq!(ran.fixed_steps, steps);
            let mut g = world.get_resource_mut::<Gizmos>().unwrap();
            // What the frame's preparation does before the draw: the draw gets this frame's lines
            // and the game's `Gizmos` starts the next frame without them.
            let drawn = g.take_frame();
            assert_eq!(
                drawn.gizmos().vertex_count(),
                4,
                "{steps} steps: not one line per schedule"
            );
        }
    }
}
