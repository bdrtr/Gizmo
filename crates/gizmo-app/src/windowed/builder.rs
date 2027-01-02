use super::*;

impl<State: 'static> App<State> {
    /// A windowed application with a title and an initial inner size in physical pixels.
    ///
    /// Nothing is created yet: the window, the GPU device and the user state all come up on the
    /// first `resumed` event, once [`run`](Self::run) has an event loop to build them from. That
    /// is why `new` cannot fail and why a builder method may be called in any order after it.
    ///
    /// The engine's panic hook is installed here (in a browser also what lets sound start at the first
    /// click, `web::resume_audio_on_gesture`: a module only the browser's build has, so no link), and [`AssetPlugin`] is
    /// added so the renderer's asset collections exist before any setup hook runs.
    pub fn new(title: &str, width: u32, height: u32) -> Self {
        crate::setup_panic_hook();
        // (in a browser: before the audio output opens, so its context is one a click can start)
        #[cfg(target_arch = "wasm32")]
        crate::web::resume_audio_on_gesture();
        let mut app = Self {
            world: World::new(),
            schedule: Schedule::new(),
            update_schedule: Schedule::new(),
            window_title: title.to_string(),
            window_size: (width, height),
            setup_fn: None,
            update_fns: Vec::new(),
            render: RenderHook::None,
            input_fn: None,
            #[cfg(feature = "egui")]
            ui_fn: None,
            input: gizmo_core::input::Input::new(),
            #[cfg(feature = "gamepad")]
            gamepad_backend: None,
            initial_scene: None,
            window_icon: None,
            app_id: None,
            by_letter: None,
            record_mode: false,
            playback_file: None,
            record_data: None,
            playback_data: None,
            playback_frame_index: 0,
            runner: None,
            embedded_assets: std::collections::HashMap::new(),
            window_attributes: None,
            window: None,
            gpu: None,
            render_thread: None,
            pacing: Default::default(),
            handed_at: None,
            frame_ended_at: None,
            next_frame_at: None,
            unseen: Default::default(),
            asked_at: None,
            resized: None,
            undrawn: |_| {},
            ahead: |_| {},
            #[cfg(feature = "egui")]
            kept_textures: Default::default(),
            // The window is made with the platform's free, visible arrow.
            applied_cursor: Some(super::AppliedCursor::initial()),
            custom_cursors: std::collections::HashMap::new(),
            // A desktop window is made windowed. Android's mode is applied on the first frame: there
            // the bars are the system's, and `Fullscreen` is the default (`App::run`).
            applied_mode: if cfg!(target_os = "android") {
                None
            } else {
                Some(gizmo_core::window::WindowMode::Windowed)
            },
            #[cfg(feature = "egui")]
            editor: None,
            app_state: None,
            #[cfg(target_arch = "wasm32")]
            pending_web_init: None,
            #[cfg(not(target_arch = "wasm32"))]
            pending_init: None,
            last_frame_time: None,
            light_time: 0.0,
            init_error: None,
        };
        app = app.add_plugin(AssetPlugin);
        tracing::info!(
            title = %app.window_title,
            width,
            height,
            "[App] created (windowed)"
        );
        app
    }

    /// Replaces what [`run`](Self::run) does with `f`, handing it the whole app.
    ///
    /// The escape hatch for an embedder that owns its own event loop — the editor's play mode is
    /// the in-tree example. `f` receives the fully built app and is responsible for everything
    /// afterwards, including creating a window; nothing in the normal loop runs unless it calls
    /// it.
    pub fn set_runner<F>(mut self, f: F) -> Self
    where
        F: FnOnce(App<State>) + 'static,
    {
        self.runner = Some(Box::new(f));
        self
    }

    /// [`set_runner`](Self::set_runner) for the `&mut self` builder style.
    pub fn set_runner_mut<F>(&mut self, f: F)
    where
        F: FnOnce(App<State>) + 'static,
    {
        self.runner = Some(Box::new(f));
    }

    /// Records every frame's input and its duration, and writes the recording out on exit.
    ///
    /// What is captured is the whole [`Input`](gizmo_core::input::Input) snapshot — keys, mouse,
    /// and the gamepad — plus that frame's `dt`, so a replay reproduces one-shot triggers and the
    /// original stepping rather than the replaying machine's frame times.
    pub fn start_recording(mut self) -> Self {
        tracing::info!("[App] input recording enabled");
        self.record_mode = true;
        self.record_data = Some(gizmo_core::input::PlaybackData { frames: Vec::new() });
        self
    }

    /// Replays a recording made by [`start_recording`](Self::start_recording), from `path`.
    ///
    /// Each frame the live input is **overwritten** by the recorded one before any system runs,
    /// so a replay cannot be steered — the keyboard, the mouse and the pad are all ignored while
    /// it plays. A replay only reproduces the original run on a build whose simulation behaves
    /// identically; nothing here checks that, and there is no state or checksum in the file.
    pub fn start_playback(mut self, path: &str) -> Self {
        tracing::info!(path = %path, "[App] input playback enabled");
        self.playback_file = Some(path.to_string());
        self
    }

    /// Makes `T` an event type of the app: its queue ([`Events<T>`](gizmo_core::event::Events))
    /// is in the world, rotated once at the start of every frame ([`World::update_events`]), and
    /// emptied by [`World::clear_entities`] — [`World::init_events`] is the registration both rest
    /// on, and a plugin calling it (or `add_event` on its `AppLike`) has the same queue.
    ///
    /// **Once per type, however many times it is called.** Two plugins that both need, say,
    /// `CollisionEvent` can both ask for it: the queue and its events are kept, and it is rotated
    /// once.
    pub fn add_event<T: 'static + Send + Sync>(mut self) -> Self {
        tracing::debug!(event = %std::any::type_name::<T>(), "[App] event type registered");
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

    /// Sets the window icon from encoded image bytes (PNG and the rest of what `image` reads).
    ///
    /// Decoded when the window is created, not here, so a format the decoder refuses — or an
    /// image winit rejects, which includes anything that is not square — costs a warning and the
    /// platform default rather than a failure.
    pub fn with_icon(mut self, icon_bytes: &'static [u8]) -> Self {
        self.window_icon = Some(icon_bytes);
        self
    }

    /// Names the application to a Linux (or BSD) desktop, which finds the program's `.desktop` file
    /// by it: the window's icon in the dock and the switcher, and its windows grouped under the
    /// launcher. `"gizmol"` for `gizmol.desktop`.
    ///
    /// It is Wayland's `app_id` and the class of X11's `WM_CLASS`. Wayland takes no icon from a
    /// window ([`with_icon`](Self::with_icon) does nothing there), so without this a program's is
    /// the desktop's stand-in. Elsewhere it is ignored.
    pub fn with_app_id(mut self, app_id: &'static str) -> Self {
        self.app_id = Some(app_id);
        self
    }

    /// Has a key be the letter it writes, on whatever keyboard: `KeyCode::KeyZ` is the key that writes a
    /// z, which is another one in Germany. For a program whose menus say "Ctrl+Z"; a game's WASD are
    /// places, and without this a key is its place, named as on a US keyboard.
    ///
    /// A plus and a minus are `NumpadAdd` and `NumpadSubtract` wherever they are. A key that writes
    /// neither these nor a letter from a to z stays its place: the digits, and all keys of another
    /// alphabet.
    pub fn with_keys_by_letter(mut self) -> Self {
        self.by_letter = Some(super::keys::ByLetter::default());
        self
    }

    /// Applies a [`Plugin`](crate::Plugin): it gets to add resources, systems and schedules now,
    /// before the app runs.
    pub fn add_plugins<P: crate::Plugin>(self, plugins: P) -> Self {
        self.add_plugin(plugins)
    }

    /// Applies one plugin's setup; [`add_plugins`](Self::add_plugins) is the same call, for which a tuple
    /// of plugins is a plugin.
    pub fn add_plugin<P: crate::Plugin>(mut self, plugin: P) -> Self {
        tracing::info!(plugin = %std::any::type_name::<P>(), "[App] plugin build");
        plugin.build(&mut self);
        self
    }

    /// Registers bytes to be served as if they were the file at `path`.
    ///
    /// What a shipped build uses instead of a directory: the loaders consult this table before
    /// touching the filesystem, so an `include_bytes!` asset and one on disk are addressed the
    /// same way.
    pub fn add_embedded_asset(mut self, path: &str, data: std::borrow::Cow<'static, [u8]>) -> Self {
        self.embedded_assets.insert(path.to_string(), data);
        self
    }

    /// Builds the game's own state once, after the GPU is up and before the first frame.
    ///
    /// `f` receives the world and the live [`Renderer`], which is what makes it the place to
    /// create meshes, materials and entities; whatever it returns becomes the `State` every other
    /// hook is handed. It runs exactly once, on the first `resumed` event.
    pub fn set_setup<F>(mut self, f: F) -> Self
    where
        F: FnOnce(&mut World, &mut Renderer) -> State + 'static,
    {
        self.setup_fn = Some(Box::new(f));
        self
    }

    /// The per-frame game hook: world, state, `dt` and the current input.
    ///
    /// The `dt` here is the **raw** frame time (clamped to 50 ms), not the one the schedules see:
    /// `Time`'s `time_scale` is applied to the simulation's delta, so a paused or slow-motion
    /// game still gets a smoothly advancing camera and UI through this hook.
    ///
    /// Runs after input has been gathered for the frame and before the schedules, so
    /// `is_key_just_pressed` and the gamepad's edges are live here.
    ///
    /// # This REPLACES the hook; it does not chain
    ///
    /// There is one update hook, and the last caller wins. That matters because
    /// [`SimpleAppExt::with_simple_scene`](../../gizmo/simple/trait.SimpleAppExt.html) installs
    /// one of its own, which does four separate jobs every frame:
    ///
    ///   1. turns mouse/WASD into a camera pose (`SimpleSceneState::fly_step`);
    ///   2. writes that pose onto the scene's cameras;
    ///   3. steps the CPU physics in ≤16 ms slices;
    ///   4. runs `TransformSyncSystem` and `TransformPropagateSystem`.
    ///
    /// So `.with_simple_scene(..).set_update(..)` — the obvious thing to write when a game needs
    /// an exclusive `&mut World`, which a scheduled system can never have — **silently discards
    /// all four**. Nothing fails to compile and the frame still renders. Found this way in six
    /// demos on 2026-08-23.
    ///
    /// # What it actually costs, measured
    ///
    /// Not all four cost the same, because two of them have a second home. Measured in the
    /// `update_hooks` demo over 300 frames, three ways of installing the same hook:
    ///
    /// * **CPU physics really does stop.** A free-falling body descends 0.000 units under the
    ///   trap and ~6.9 under either working form. This is the loud one, and it is silent.
    /// * **Propagation does not stop** — it arrives one frame late. `TransformPropagateSystem`
    ///   runs in three places: here, in `TransformPlugin`'s scheduled system, and inside
    ///   `ensure_global_transforms` just before the frame is drawn. `set_update` swallows only
    ///   the first. What the hook loses is seeing a *current* `GlobalTransform` in its own frame:
    ///   the measured signature is a single 2.5-unit step on frame one, exactly the child's
    ///   distance from its parent, as `Mat4::IDENTITY` is replaced by the real pose.
    /// * **The camera** is the one job with no second home — nothing else writes a pose onto
    ///   `active_camera`. Not measured: `fly_step` is driven by input, and a windowless run has
    ///   none.
    ///
    /// An earlier version of this note claimed propagation stopped outright. It does not; the
    /// demo was written to check and the check failed.
    ///
    /// # Keeping both
    ///
    /// [`add_update_hook`](Self::add_update_hook) installs a hook *beside* the existing ones and
    /// is the direct answer. Calling the simple scene's work at the top of your own hook also
    /// works — the demo crate publishes it as `demo::simple_scene_update`.
    ///
    /// Overwriting an already-installed hook logs a warning rather than doing it quietly.
    pub fn set_update<F>(mut self, f: F) -> Self
    where
        F: FnMut(&mut World, &mut State, f32, &gizmo_core::input::Input) + 'static,
    {
        if !self.update_fns.is_empty() {
            tracing::warn!(
                "set_update replaced an existing update hook — if the previous one came from \
                 `with_simple_scene`, camera control and CPU physics stepping are now gone, and \
                 transform propagation reaches your hook a frame late. Use `add_update_hook` to \
                 install beside it instead, call `demo::simple_scene_update` (or equivalent) at \
                 the top of the new hook, or — a game with its own camera and physics — say so \
                 with `replace_update`."
            );
        }
        self.update_fns.clear();
        self.update_fns.push(Box::new(f));
        self
    }

    /// [`set_update`](Self::set_update) **on purpose**: replaces every installed update hook
    /// without the warning. For a game that runs its own camera and its own physics (a
    /// `FixedPhysics`, a `PhysicsPlugin`), for which `with_simple_scene`'s fly camera and
    /// variable-step physics are exactly what it does not want. Every game in the demo crate
    /// replaced them this way through `set_update` and printed the warning meant for the demos that
    /// lost their physics by accident — eighteen times, which is how a warning stops being read.
    pub fn replace_update<F>(mut self, f: F) -> Self
    where
        F: FnMut(&mut World, &mut State, f32, &gizmo_core::input::Input) + 'static,
    {
        self.update_fns.clear();
        self.update_fns.push(Box::new(f));
        self
    }

    /// Adds a per-frame game hook **beside** the ones already installed, instead of replacing
    /// them.
    ///
    /// Same signature and same moment in the frame as [`set_update`](Self::set_update); the only
    /// difference is that nothing is discarded. Hooks run in the order they were added, each
    /// seeing what the previous one wrote.
    ///
    /// This is the additive form of the trap `set_update` documents at length: after
    /// `.with_simple_scene(..)` there is already a hook doing camera control, CPU physics stepping
    /// and transform propagation, and `set_update` throws all of it away. `add_update_hook` keeps
    /// it and runs afterwards, which is what most callers meant.
    ///
    /// ```no_run
    /// # use gizmo_app::App;
    /// # fn demo(app: App<()>) -> App<()> {
    /// app.add_update_hook(|_world, _state, _dt, _input| { /* runs after the simple scene's */ })
    ///    .add_update_hook(|_world, _state, _dt, _input| { /* and this one after that */ })
    /// # }
    /// ```
    ///
    /// [`set_update`](Self::set_update) still clears the whole list, including hooks added here —
    /// "set" means what it says.
    pub fn add_update_hook<F>(mut self, f: F) -> Self
    where
        F: FnMut(&mut World, &mut State, f32, &gizmo_core::input::Input) + 'static,
    {
        self.update_fns.push(Box::new(f));
        self
    }

    /// The low-level render hook: raw encoder, target view, renderer and the scene's light time.
    ///
    /// Everything is handed over as wgpu types, so this is the hook for a pass the engine does
    /// not have. Most games want [`set_simple_render`](Self::set_simple_render) instead, which
    /// wraps the same call in a [`RenderContext`] and keeps `wgpu` out of the signature.
    ///
    /// The hook is handed the game world in the middle of the draw, so it runs whole at the
    /// frame's sync point; a draw that only reads what it kept is a
    /// [`set_render_stage`](Self::set_render_stage). Replaces any render hook set before.
    pub fn set_render<F>(mut self, f: F) -> Self
    where
        F: FnMut(
                &mut World,
                &State,
                &mut wgpu::CommandEncoder,
                &wgpu::TextureView,
                &mut Renderer,
                f32,
            ) + 'static,
    {
        self.render = RenderHook::Raw(Box::new(f));
        self
    }

    /// The render hook through a [`RenderContext`], which keeps `wgpu` out of the signature.
    ///
    /// Like [`set_render`](Self::set_render) it is handed the game world in the middle of the
    /// draw, so it runs whole at the frame's sync point. Replaces any render hook set before.
    pub fn set_simple_render<F>(mut self, f: F) -> Self
    where
        F: for<'a> FnMut(&mut World, &State, &mut RenderContext<'a>) + 'static,
    {
        self.render = RenderHook::Simple(Box::new(f));
        self
    }

    /// Draws the frame through a [`RenderStage`]: its `prepare` at the frame's sync point, with
    /// the game world, and its `draw` after it, without. Replaces any render hook set before.
    ///
    /// Unlike [`set_render`](Self::set_render), `prepare` runs on a frame whose swapchain image
    /// could not be acquired, too — what it does to the game world does not depend on whether the
    /// window could be drawn to.
    pub fn set_render_stage(mut self, stage: impl RenderStage) -> Self {
        self.undrawn = stage.undrawn();
        self.ahead = stage.ahead();
        self.render = RenderHook::Stage(Box::new(stage));
        self
    }

    /// Whether a [`RenderStage`](Self::set_render_stage) draws on a render thread. **It does by
    /// default**, on every native target: the frame's draw and overlay paint run there while the
    /// loop goes on to the next frame's update, and the next frame's sync point waits for them.
    /// `false` draws on the loop's thread, the update and the draw one after the other.
    ///
    /// What the thread buys is the overlap: a frame costs the longer of the update and the draw
    /// rather than their sum. The loop paces itself so the overlap does not cost the picture its
    /// freshness either: while the draw is the slower side, the next update starts as late as it
    /// can and still meet it, and window input keeps arriving until then. Measured in a window
    /// (`demo/src/bin/render_thread.rs`, 2026-11-10): with 8 ms of game work per frame, 19–37 %
    /// more frames than on the loop's thread at the same latency; with a light update, the same
    /// frame rate within the noise and up to about 1.3 ms more between the start of a frame's
    /// update and the end of its draw.
    ///
    /// Only a stage can be drawn this way: a [`set_render`](Self::set_render) or
    /// [`set_simple_render`](Self::set_simple_render) hook is handed the game world in the middle of
    /// the draw, so with one of those every frame is drawn on the loop's thread — and if the app
    /// asked for a render thread with `true`, it says so once at start. On `wasm32` there is one
    /// thread.
    pub fn with_render_thread(mut self, on: bool) -> Self {
        self.render_thread = Some(on);
        self
    }

    /// A raw winit event hook, called before the engine interprets the event.
    ///
    /// Returning `true` **consumes** the event: the engine's own handling — key state, mouse
    /// deltas, resize — does not see it. That is what an embedder needs and what a game almost
    /// never does; returning `false` is the normal answer.
    pub fn set_input<F>(mut self, f: F) -> Self
    where
        F: FnMut(&mut World, &mut State, &Event<()>) -> bool + 'static,
    {
        self.input_fn = Some(Box::new(f));
        self
    }

    /// Sets the immediate-mode overlay UI hook (egui). Only available with the
    /// `egui` feature.
    #[cfg(feature = "egui")]
    pub fn set_ui<F>(mut self, f: F) -> Self
    where
        F: FnMut(&mut World, &mut State, &egui::Context) + 'static,
    {
        self.ui_fn = Some(Box::new(f));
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

    /// Registers a system on the **fixed-timestep** schedule — the one physics runs on.
    ///
    /// It runs `0..N` times per rendered frame depending on the accumulator, with a constant
    /// `dt`. Right for simulation; wrong for anything reading input edges or driving a camera,
    /// which want [`add_update_system`](Self::add_update_system).
    pub fn add_system<Params, S: gizmo_core::system::IntoSystemConfig<Params>>(
        mut self,
        system: S,
    ) -> Self {
        self.schedule.add_di_system(system);
        self
    }

    /// Registers a system on the **per-frame** schedule: it runs exactly once per rendered
    /// frame, with the real frame `dt`.
    ///
    /// This is what gameplay code almost always wants. [`add_system`](Self::add_system)
    /// registers on the fixed-timestep schedule instead, which runs `0..N` times per frame
    /// depending on the accumulator — correct for physics, and silently wrong for anything
    /// reading `Input::is_key_just_pressed` or `mouse_delta`, since those edges are captured
    /// and cleared once per *rendered* frame.
    ///
    /// ```no_run
    /// # use gizmo_app::windowed::App;
    /// App::<()>::new("demo", 800, 600)
    ///     // camera, UI, input — once per rendered frame, with the real frame delta
    ///     .add_update_system(|| { /* … */ })
    ///     // physics-adjacent — constant dt, may run zero or several times per frame
    ///     .add_system(|| { /* … */ });
    /// ```
    pub fn add_update_system<Params, S: gizmo_core::system::IntoSystemConfig<Params>>(
        mut self,
        system: S,
    ) -> Self {
        self.update_schedule.add_di_system(system);
        self
    }

    /// Registers a chain of systems on the per-frame (update) schedule, run in the order listed —
    /// `(a, b, c).chain()`; see [`gizmo_core::system::SystemChain`].
    pub fn add_update_chain(mut self, chain: gizmo_core::system::SystemChain) -> Self {
        self.update_schedule.add_chain(chain);
        self
    }

    /// Registers a chain of systems on the fixed-timestep schedule, run in the order listed —
    /// `(a, b, c).chain()`; see [`gizmo_core::system::SystemChain`].
    pub fn add_system_chain(mut self, chain: gizmo_core::system::SystemChain) -> Self {
        self.schedule.add_chain(chain);
        self
    }

    /// [`add_update_system`](Self::add_update_system) for the `&mut self` builder style.
    pub fn add_update_system_mut<Params, S: gizmo_core::system::IntoSystemConfig<Params>>(
        &mut self,
        system: S,
    ) {
        self.update_schedule.add_di_system(system);
    }

    /// Configures a system set on the fixed-timestep schedule — ordering and run conditions.
    pub fn configure_set(mut self, config: gizmo_core::system::SetConfig) -> Self {
        self.schedule.configure_set(config);
        self
    }

    /// Queues a scene file to load once the app is up, after `set_setup` has run.
    ///
    /// Loaded through the app's own asset-identity repair, so a scene whose assets have moved
    /// still finds them by id (see [`asset_identity`](crate::asset_identity)).
    pub fn load_scene(mut self, path: &str) -> Self {
        tracing::debug!(scene = %path, "[App] initial scene queued");
        self.initial_scene = Some(path.to_string());
        self
    }
}

#[cfg(test)]
mod update_hook_tests {
    use super::*;

    /// The builder without a window. `App::new` does not open one — that happens on the
    /// first `resumed` event — so the hook list can be inspected here even though *running* a
    /// hook cannot.
    fn app() -> App<()> {
        App::<()>::new("test", 64, 64)
    }

    /// **An event type asked for twice is one queue, rotated once.** Two plugins can both need one
    /// event type — one through the world, one through `add_event`; the second request used to
    /// replace the queue, or add a second rotation, or (the plugin's) arrange none.
    #[test]
    fn an_event_type_asked_for_twice_is_one_queue_rotated_once() {
        struct Ping;
        struct Registers;
        impl crate::plugin::Plugin for Registers {
            fn build(&self, app: &mut dyn crate::plugin::AppLike) {
                app.parts_mut().world.init_events::<Ping>();
            }
        }
        let app = app().add_plugin(Registers);
        app.world
            .get_resource_mut::<gizmo_core::event::Events<Ping>>()
            .unwrap()
            .send(Ping);
        let mut app = app.add_event::<Ping>().add_event::<Ping>();
        assert_eq!(app.world.event_queue_count(), 1);
        app.world.update_events();
        assert_eq!(
            app.world
                .get_resource::<gizmo_core::event::Events<Ping>>()
                .unwrap()
                .len(),
            1,
            "the event sent before the later registrations did not reach a reader"
        );
    }

    /// **The loop's asset loader has a manager to load with in every app.** It runs only when the
    /// world holds an `AssetManager`, and a plain `App` held none until its game put one there — so a
    /// game that spawned `MeshData` without doing so drew nothing, silently.
    #[test]
    fn every_app_starts_with_an_asset_manager_for_the_loader() {
        assert!(app()
            .world
            .get_resource::<gizmo_renderer::asset::AssetManager>()
            .is_some());
    }

    #[test]
    fn add_update_hook_keeps_what_is_already_there() {
        let app = app()
            .set_update(|_, _, _, _| {})
            .add_update_hook(|_, _, _, _| {})
            .add_update_hook(|_, _, _, _| {});
        assert_eq!(app.update_fns.len(), 3);
    }

    #[test]
    fn set_update_still_clears_the_list_including_added_hooks() {
        // "set" means what it says. If this ever becomes additive, the warning `set_update` logs
        // — about `with_simple_scene`'s camera and transform work being discarded — turns into a
        // lie, so the two have to change together.
        let app = app()
            .add_update_hook(|_, _, _, _| {})
            .add_update_hook(|_, _, _, _| {})
            .set_update(|_, _, _, _| {});
        assert_eq!(app.update_fns.len(), 1);
    }

    #[test]
    fn replace_update_clears_the_list_as_set_update_does() {
        let app = app()
            .add_update_hook(|_, _, _, _| {})
            .add_update_hook(|_, _, _, _| {})
            .replace_update(|_, _, _, _| {});
        assert_eq!(app.update_fns.len(), 1);
    }

    #[test]
    fn a_fresh_app_has_no_update_hooks() {
        assert!(app().update_fns.is_empty());
    }
}
