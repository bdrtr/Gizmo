use crate::plugin::Plugin;
use gizmo_core::system::Schedule;
use gizmo_core::world::World;

/// The headless application builder and runtime.
///
/// Exported when the `window` feature is disabled. It owns the ECS
/// [`World`] and [`Schedule`] and runs a minimal update loop without a window
/// or GPU. Builder methods are typically chained ending with [`App::run`], in
/// the order `new` -> `set_setup` -> `set_update` -> `run`.
///
/// Unlike the windowed variant, the setup/update hooks here do not receive a
/// renderer or input handle.
pub struct App<State: 'static = ()> {
    /// The ECS world holding all entities, components and resources.
    pub world: World,
    /// The system schedule executed every fixed simulation step — `0..N` times per tick,
    /// always with the same `dt`. Physics and anything that must be tick-rate independent.
    pub schedule: Schedule,
    /// Mirror of [`windowed::App::update_schedule`](crate::windowed::App::update_schedule),
    /// so a [`Plugin`] can register per-frame systems without knowing which runtime it is
    /// being built into.
    ///
    /// The cadence matches the windowed runtime: `schedule` drains a fixed-timestep
    /// accumulator (`0..N` times per tick, constant `dt`) and this one runs exactly once per
    /// tick with the real elapsed delta. A plugin can therefore be written once and behave
    /// the same in either runtime.
    pub update_schedule: Schedule,
    setup_fn: Option<Box<dyn FnOnce(&mut World) -> State + 'static>>,
    update_fn: Option<Box<dyn FnMut(&mut World, &mut State, f32)>>, // dt
    runner: Option<Box<dyn FnOnce(App<State>)>>,
}

impl<State: 'static> std::fmt::Debug for App<State> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App")
            .field("setup_fn", &self.setup_fn.as_ref().map(|_| "<closure>"))
            .field("update_fn", &self.update_fn.as_ref().map(|_| "<closure>"))
            .field("runner", &self.runner.as_ref().map(|_| "<closure>"))
            .finish_non_exhaustive()
    }
}

impl<State: 'static> App<State> {
    /// A headless application. `title`, `width` and `height` are recorded for logs and for the
    /// window a headless build does not open — they keep the constructor identical to the
    /// windowed runtime's, so moving a program between the two is a type change and nothing else.
    pub fn new(title: &str, width: u32, height: u32) -> Self {
        tracing::info!(title = %title, width, height, "[App:headless] created");
        Self {
            world: World::new(),
            schedule: Schedule::new(),
            update_schedule: Schedule::new(),
            setup_fn: None,
            update_fn: None,
            runner: None,
        }
    }

    /// Replaces what [`run`](Self::run) does with `f`. The escape hatch for a server that owns
    /// its own loop — a fixed-rate tick driven by the network, say, rather than by this crate.
    pub fn set_runner<F>(mut self, f: F) -> Self
    where
        F: FnOnce(App<State>) + 'static,
    {
        self.runner = Some(Box::new(f));
        self
    }

    /// Applies a [`Plugin`] to this app.
    ///
    /// Available when the headless runtime is the crate's root `App` — that is, whenever the
    /// windowed runtime is not compiled in. [`Plugin::build`] is typed against the root
    /// `App`, so with both runtimes present a plugin written for the windowed app cannot be
    /// applied to the headless one; the two are different types.
    ///
    /// Everything else on `headless::App` (`set_setup`, `set_update`, `set_runner`, `run`)
    /// stays available unconditionally, so a simulation server keeps working even if some
    /// unrelated crate in the graph turns `window` on — which is the whole point of the two
    /// runtimes no longer being mutually exclusive. Since `Plugin` speaks `AppLike` rather than
    /// a concrete runtime, this is available in EVERY build — including a windowed one, where a
    /// headless app used to be unable to take a plugin at all.
    pub fn add_plugins<P: Plugin>(self, plugins: P) -> Self {
        self.add_plugin(plugins)
    }

    /// Applies one plugin's setup; [`add_plugins`](Self::add_plugins) is the same call, for which a tuple
    /// of plugins is a plugin.
    pub fn add_plugin<P: Plugin>(mut self, plugin: P) -> Self {
        tracing::info!(plugin = %std::any::type_name::<P>(), "[App:headless] plugin build");
        plugin.build(&mut self);
        self
    }

    /// Makes `T` an event type of the app — as the windowed `App::add_event`: the queue is in the
    /// world and every frame rotates it once ([`World::update_events`]).
    pub fn add_event<T: 'static + Send + Sync>(mut self) -> Self {
        self.world.init_events::<T>();
        self
    }

    /// Makes `S` a state machine the app drives, starting in `initial` — see
    /// [`gizmo_core::state::add_state`]. Once a frame, before any schedule, a queued
    /// `State::set` is applied and the [`on_exit`](Self::on_exit) / [`on_enter`](Self::on_enter)
    /// hooks run; the first frame enters `initial`.
    pub fn add_state<S: Clone + PartialEq + Eq + Send + Sync + 'static>(
        mut self,
        initial: S,
    ) -> Self {
        gizmo_core::state::add_state(&mut self.world, initial);
        self
    }

    /// Runs `hook` with the world every time `state` is entered, the initial state included.
    pub fn on_enter<S, F>(mut self, state: S, hook: F) -> Self
    where
        S: Clone + PartialEq + Eq + Send + Sync + 'static,
        F: FnMut(&mut World) + Send + Sync + 'static,
    {
        gizmo_core::state::on_enter(&mut self.world, state, hook);
        self
    }

    /// Runs `hook` with the world every time `state` is left.
    pub fn on_exit<S, F>(mut self, state: S, hook: F) -> Self
    where
        S: Clone + PartialEq + Eq + Send + Sync + 'static,
        F: FnMut(&mut World) + Send + Sync + 'static,
    {
        gizmo_core::state::on_exit(&mut self.world, state, hook);
        self
    }

    /// Builds the simulation's own state once, before the first tick. No renderer is passed —
    /// that is the whole difference from the windowed runtime's `set_setup`.
    pub fn set_setup<F>(mut self, f: F) -> Self
    where
        F: FnOnce(&mut World) -> State + 'static,
    {
        self.setup_fn = Some(Box::new(f));
        self
    }

    /// The per-tick hook: world, state and `dt`. There is no input parameter, because a headless
    /// app has no window to receive any.
    pub fn set_update<F>(mut self, f: F) -> Self
    where
        F: FnMut(&mut World, &mut State, f32) + 'static,
    {
        self.update_fn = Some(Box::new(f));
        self
    }

    /// Adds systems to one of the app's schedules: [`Startup`](gizmo_core::system::Startup),
    /// [`Update`](gizmo_core::system::Update) or [`FixedUpdate`](gizmo_core::system::FixedUpdate). `systems`
    /// is one, a tuple of them (no order between them), or `(a, b).chain()`.
    pub fn add_systems<
        L: gizmo_core::system::ScheduleLabel,
        T,
        C: gizmo_core::system::IntoSystemConfigs<T>,
    >(
        mut self,
        label: L,
        systems: C,
    ) -> Self {
        label.with_schedule(
            &mut self.world,
            &mut self.schedule,
            &mut self.update_schedule,
            |schedule| {
                systems.into_configs(schedule);
            },
        );
        self
    }

    /// Inserts a resource, replacing any of the same type.
    pub fn insert_resource<R: Send + Sync + 'static>(mut self, resource: R) -> Self {
        self.world.insert_resource(resource);
        self
    }

    /// Inserts `R`'s default, unless the world already has an `R`.
    pub fn init_resource<R: Default + Send + Sync + 'static>(mut self) -> Self {
        if self.world.get_resource::<R>().is_none() {
            self.world.insert_resource(R::default());
        }
        self
    }

    /// Registers a system to run once, before the first frame; see
    /// [`gizmo_core::system::add_startup_system`].
    pub fn add_startup_system<Params, S: gizmo_core::system::IntoSystemConfig<Params>>(
        mut self,
        system: S,
    ) -> Self {
        gizmo_core::system::add_startup_system(&mut self.world, system);
        self
    }

    /// Registers a system on the fixed-timestep schedule — the same schedule and the same
    /// constant `dt` the windowed runtime steps physics on.
    pub fn add_system<Params, S: gizmo_core::system::IntoSystemConfig<Params>>(
        mut self,
        system: S,
    ) -> Self {
        self.schedule.add_di_system(system);
        self
    }

    /// Registers a chain of systems on the fixed-timestep schedule, run in the order listed —
    /// `(a, b, c).chain()`; see [`gizmo_core::system::SystemChain`].
    pub fn add_system_chain(mut self, chain: gizmo_core::system::SystemChain) -> Self {
        self.schedule.add_chain(chain);
        self
    }

    /// Configures a system set on the fixed-timestep schedule — ordering and run conditions.
    pub fn configure_set(mut self, config: gizmo_core::system::SetConfig) -> Self {
        self.schedule.configure_set(config);
        self
    }

    /// Runs the headless application.
    ///
    /// If a custom runner was configured via [`set_runner`](Self::set_runner)
    /// it is invoked and `Ok(())` is returned. Otherwise the default update
    /// loop is driven, which returns `Ok(())` after the frame in which the game inserts
    /// [`AppExit`](gizmo_core::window::AppExit), and not otherwise. Returns
    /// [`AppError::MissingSetup`](crate::AppError::MissingSetup) if no setup
    /// hook was assigned.
    pub fn run(mut self) -> Result<(), crate::AppError> {
        // The engine's `tracing` warnings to stderr, unless a subscriber is already set.
        #[cfg(not(target_arch = "wasm32"))]
        gizmo_core::logger::install_console_subscriber();
        gizmo_core::heap::return_large_blocks();
        crate::hotpatch::connect();
        if let Some(runner) = self.runner.take() {
            tracing::info!("[App:headless] delegating to custom runner");
            runner(self);
            return Ok(());
        }
        self.run_default()
    }

    #[tracing::instrument(skip_all, name = "app_headless_run")]
    fn run_default(mut self) -> Result<(), crate::AppError> {
        let mut state = if let Some(setup) = self.setup_fn.take() {
            let s = setup(&mut self.world);
            tracing::info!("[App:headless] setup hook complete");
            s
        } else {
            tracing::error!("[App:headless] setup hook missing; cannot run");
            return Err(crate::AppError::MissingSetup);
        };

        tracing::info!("[App:headless] entering update loop");
        let mut last_time = std::time::Instant::now();

        loop {
            let now = std::time::Instant::now();
            let dt = now.duration_since(last_time).as_secs_f32();
            last_time = now;

            if let Some(update) = self.update_fn.as_mut() {
                update(&mut self.world, &mut state, dt);
            }

            // Same sequencing as the windowed runtime: drain the fixed-timestep accumulator
            // into `schedule`, then run `update_schedule` exactly once.
            //
            // This loop used to call `schedule.run(world, dt)` directly with the real
            // elapsed delta, once per iteration. With the 1 ms sleep below that is roughly a
            // thousand ticks a second, so a server registering `PhysicsPlugin` stepped its
            // physics systems ~1000 times per second at a wall-clock dt, while the same
            // plugin in the windowed runtime stepped at a fixed 60 Hz. A plugin could not be
            // written once and behave the same in both — which for a dedicated server, the
            // one place a fixed step matters most, was the wrong way round.
            // The SIMULATED delta is `Time`'s, not the wall clock's — the same rule the windowed
            // runtime follows, and for the same reason one layer down. This loop used to hand the
            // raw delta straight in and never create a `Time` at all, so a headless game had no
            // `Res<Time>` (no `dt()`, no `elapsed()`, no `frame()`) and `set_time_scale` did
            // nothing here, `0.0` included — pause worked in a window and not on a server.
            let sim_dt = crate::frame::advance_time(&mut self.world, dt);

            crate::frame::run_fixed_and_update(
                &mut self.world,
                &mut self.schedule,
                &mut self.update_schedule,
                sim_dt,
                dt,
            );

            // One frame ended, once — the boundary belongs to the loop that owns the frame, not
            // to `Schedule::run` (which used to end one per run, i.e. several per frame). The
            // windowed loop does the same at the end of its redraw.
            if let Some(mut profiler) = self
                .world
                .get_resource_mut::<gizmo_core::profiler::FrameProfiler>()
            {
                profiler.end_frame();
            }

            // Flush deferred commands (Commands/CommandQueue) queued by the update
            // hook — mirrors the windowed loop. `Schedule::run` only flushes BETWEEN
            // batches, so with no systems registered nothing would flush and the
            // update hook's spawns/despawns would never take effect.
            self.world.apply_commands();

            // The animation clock, as the windowed frame advances it (`gizmo`'s
            // `advance_frame_clocks`): tweens and keyed players on the simulated delta. Until
            // 2026-11-16 only the draw path ran it, so on a server — a build without `render` — a
            // tween never moved and a clip never played.
            gizmo_animation::system::advance_animation(&mut self.world, sim_dt);

            if self
                .world
                .get_resource::<gizmo_core::window::AppExit>()
                .is_some()
            {
                tracing::info!("[App:headless] AppExit requested; leaving the update loop");
                return Ok(());
            }

            // Simple busy wait or sleep to avoid 100% CPU in headless if not limited
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

impl<State: 'static> crate::plugin::AppLike for App<State> {
    fn parts_mut(&mut self) -> crate::plugin::AppParts<'_> {
        crate::plugin::AppParts {
            world: &mut self.world,
            schedule: &mut self.schedule,
            update_schedule: &mut self.update_schedule,
        }
    }
}

#[cfg(test)]
mod exit_tests {
    /// The shape a Bevy program has: resources and plugins on the app, systems named by schedule, a
    /// tuple, a chain, and the startup that runs before them all.
    #[test]
    fn an_app_reads_like_a_bevy_one() {
        use gizmo_core::prelude::*;
        use gizmo_core::system::{FixedUpdate, IntoSystemChain, Startup, Update};

        #[derive(Default)]
        struct Log(Vec<&'static str>);
        struct Limit(u32);

        struct Greet;
        impl crate::Plugin for Greet {
            fn build(&self, app: &mut dyn crate::AppLike) {
                app.parts_mut().world.insert_resource(7u8);
            }
        }
        struct Part;
        impl crate::Plugin for Part {
            fn build(&self, app: &mut dyn crate::AppLike) {
                app.parts_mut().world.insert_resource(9u16);
            }
        }

        fn setup(mut log: ResMut<Log>) {
            log.0.push("startup");
        }
        fn first(mut log: ResMut<Log>) {
            log.0.push("first");
        }
        fn second(mut log: ResMut<Log>) {
            log.0.push("second");
        }
        fn alone(limit: Res<Limit>) {
            assert_eq!(limit.0, 2);
        }
        fn fixed(limit: Res<Limit>) {
            assert_eq!(limit.0, 2);
        }

        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let out = seen.clone();
        let result = super::App::<()>::new("bevy", 1, 1)
            .init_resource::<Log>()
            .insert_resource(Limit(2))
            .add_plugins((Greet, Part))
            .add_systems(Startup, setup)
            .add_systems(Update, (first, second).chain())
            .add_systems(Update, alone)
            .add_systems(FixedUpdate, (fixed, alone))
            .set_setup(|_| ())
            .set_update(move |world, _, _| {
                assert_eq!(*world.get_resource::<u8>().unwrap(), 7);
                assert_eq!(*world.get_resource::<u16>().unwrap(), 9);
                out.lock()
                    .unwrap()
                    .clone_from(&world.get_resource::<Log>().unwrap().0);
                if out.lock().unwrap().len() >= 5 {
                    world.insert_resource(gizmo_core::window::AppExit);
                }
            })
            .run();
        assert!(result.is_ok());
        assert_eq!(
            &seen.lock().unwrap()[..5],
            ["startup", "first", "second", "first", "second"]
        );
    }

    /// **A headless app plays the animation clock.** A door keyed to slide along x and a crate
    /// tweened along z both move under the headless loop — a build without a renderer, a server.
    /// Until 2026-11-16 only the draw path advanced them, and neither moved here at all.
    #[cfg(feature = "physics")]
    #[test]
    fn the_headless_loop_plays_tweens_and_keyed_clips() {
        use gizmo_animation::clip::{AnimationClip, Keyframes, Track};
        use gizmo_animation::player::AnimationPlayer;
        use gizmo_animation::tween::Tween;
        use gizmo_math::Vec3;
        use gizmo_physics_core::Transform;
        use std::sync::{Arc, Mutex};

        let moved = Arc::new(Mutex::new((0.0_f32, 0.0_f32)));
        let out = moved.clone();
        let frames = std::sync::atomic::AtomicU32::new(0);
        let result = super::App::<(gizmo_core::Entity, gizmo_core::Entity)>::new("clock", 1, 1)
            .set_setup(|world| {
                let mut clip = AnimationClip::default();
                clip.tracks.push(
                    Track::new(
                        "",
                        vec![0.0, 1.0],
                        Keyframes::Translation(vec![Vec3::ZERO, Vec3::new(10.0, 0.0, 0.0)]),
                    )
                    .expect("a valid track"),
                );
                let mut player = AnimationPlayer::new().looping(false);
                player.play(Arc::new(clip));
                let door = world.spawn();
                world.add_component(door, Transform::new(Vec3::ZERO));
                world.add_component(door, player);
                let crate_ = world.spawn();
                world.add_component(crate_, Transform::new(Vec3::ZERO));
                world.add_component(crate_, Tween::to_position(Vec3::new(0.0, 0.0, 10.0), 1.0));
                (door, crate_)
            })
            .set_update(move |world, &mut (door, crate_), _| {
                let x = world.get::<Transform>(door).map_or(0.0, |t| t.position.x);
                let z = world.get::<Transform>(crate_).map_or(0.0, |t| t.position.z);
                *out.lock().unwrap() = (x, z);
                let n = frames.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if (x > 0.0 && z > 0.0) || n > 5000 {
                    world.insert_resource(gizmo_core::window::AppExit);
                }
            })
            .run();
        assert!(result.is_ok());
        let (x, z) = *moved.lock().unwrap();
        assert!(
            x > 0.0,
            "the keyed door never moved on the headless loop (x = {x})"
        );
        assert!(
            z > 0.0,
            "the tweened crate never moved on the headless loop (z = {z})"
        );
    }

    /// **A plugin writes what an app writes**: `app.insert_resource(..)` and `app.add_systems(Startup,
    /// ..)` / `(Update, ..)` on the `&mut dyn AppLike` its `build` gets. The startup system runs once,
    /// the update system every frame, in order with what the plugin chained.
    #[test]
    fn a_plugin_adds_systems_and_resources_as_an_app_does() {
        use gizmo_core::prelude::*;
        use gizmo_core::system::{IntoSystemChain, Startup, Update};

        #[derive(Default)]
        struct Log(Vec<&'static str>);
        struct Game;
        impl crate::Plugin for Game {
            fn build(&self, app: &mut dyn crate::AppLike) {
                fn start(mut log: ResMut<Log>) {
                    log.0.push("start");
                }
                fn first(mut log: ResMut<Log>) {
                    log.0.push("first");
                }
                fn second(mut log: ResMut<Log>) {
                    log.0.push("second");
                }
                app.insert_resource(Log::default())
                    .add_systems(Startup, start)
                    .add_systems(Update, (first, second).chain());
            }
        }
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let out = seen.clone();
        let result = super::App::<()>::new("plugin", 1, 1)
            .add_plugin(Game)
            .set_setup(|_| ())
            .set_update(move |world, _, _| {
                out.lock()
                    .unwrap()
                    .clone_from(&world.get_resource::<Log>().unwrap().0);
                if out.lock().unwrap().len() >= 5 {
                    world.insert_resource(gizmo_core::window::AppExit);
                }
            })
            .run();
        assert!(result.is_ok());
        assert_eq!(
            &seen.lock().unwrap()[..5],
            ["start", "first", "second", "first", "second"]
        );
    }

    /// A headless app whose game inserts `AppExit` on its third frame returns from `run` — the
    /// loop used to have no way out at all.
    #[test]
    fn app_exit_ends_the_headless_loop() {
        let frames = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let seen = frames.clone();
        let result = super::App::<()>::new("exit", 1, 1)
            .set_setup(|_| ())
            .set_update(move |world, _, _| {
                if seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 2 {
                    world.insert_resource(gizmo_core::window::AppExit);
                }
            })
            .run();
        assert!(result.is_ok());
        assert_eq!(
            frames.load(std::sync::atomic::Ordering::SeqCst),
            3,
            "it ran past the frame that asked to quit"
        );
    }
}
