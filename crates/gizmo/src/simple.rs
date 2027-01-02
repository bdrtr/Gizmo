use crate::app::App;
use crate::bundles::CameraBundle;
use crate::core::input::Input;
use crate::core::world::World;
use crate::core::Bundle;
use crate::math::Vec3;
#[cfg(feature = "physics")]
use crate::physics::world::PhysicsWorld;
use crate::renderer::asset::AssetManager;
use crate::renderer::components::Camera;
use crate::renderer::Renderer;
use crate::systems;
use gizmo_core::Entity;
use gizmo_physics_core::Transform;
use std::f32::consts::PI;

#[cfg(feature = "physics")]
mod bodies;
#[cfg(feature = "physics")]
mod fixed_physics;
#[cfg(feature = "physics")]
pub use fixed_physics::FixedPhysics;

#[derive(Debug, Clone, Copy, PartialEq)]
/// The state a `SimpleApp` scene carries between frames: where the fly camera is and how fast
/// it moves.
pub struct SimpleSceneState {
    /// Fly speed in metres per second.
    pub camera_speed: f32,
    /// Pitch in radians.
    pub camera_pitch: f32,
    /// Yaw in radians.
    pub camera_yaw: f32,
    /// Camera position in world space.
    pub camera_pos: Vec3,
}

impl Default for SimpleSceneState {
    /// Where [`with_simple_scene`](SimpleAppExt::with_simple_scene) starts the fly camera:
    /// 2 m up, 5 m back, looking down −Z, at 15 m/s.
    fn default() -> Self {
        Self {
            camera_speed: 15.0,
            camera_pitch: 0.0,
            camera_yaw: 0.0,
            camera_pos: Vec3::new(0.0, 2.0, 5.0),
        }
    }
}

impl SimpleSceneState {
    /// Advances the built-in fly camera by one frame: look, then move.
    ///
    /// Extracted from the update closure so it can be tested at all — a closure inside
    /// `set_update` needs a window, a renderer and an event loop to reach, which is why the
    /// engine's own camera was the last mover in the workspace nothing had ever asserted on.
    ///
    /// **Looking** is the right mouse button dragging, in pixels; **moving** is
    /// [`Input::move_axis`] (WASD *and* the left stick) horizontally, with Q/E for the vertical
    /// axis the stick has no counterpart for. The total is clamped to unit length rather than
    /// normalised: for keys the two are identical, and a normalise would push a half-tilted
    /// stick back up to full speed, which is the one thing a stick expresses and a key cannot.
    pub fn fly_step(&mut self, input: &Input, dt: f32) {
        if input.is_mouse_button_pressed(1) {
            let delta = input.mouse_delta();
            self.camera_yaw -= delta.0 * 0.005;
            self.camera_pitch -= delta.1 * 0.005;
            self.camera_pitch = self.camera_pitch.clamp(-PI / 2.0 + 0.1, PI / 2.0 - 0.1);
        }

        let fx = self.camera_yaw.cos() * self.camera_pitch.cos();
        let fy = self.camera_pitch.sin();
        let fz = self.camera_yaw.sin() * self.camera_pitch.cos();
        let forward = Vec3::new(fx, fy, fz).normalize();
        let right = forward.cross(Vec3::new(0.0, 1.0, 0.0)).normalize();
        let up = Vec3::new(0.0, 1.0, 0.0);

        let speed = if input.is_key_pressed(crate::winit::keyboard::KeyCode::ShiftLeft as u32) {
            self.camera_speed * 3.0
        } else {
            self.camera_speed
        };

        let (mx, my) = input.move_axis();
        let mut cam_move = right * mx + forward * my;
        if input.is_key_pressed(crate::winit::keyboard::KeyCode::KeyE as u32) {
            cam_move += up;
        }
        if input.is_key_pressed(crate::winit::keyboard::KeyCode::KeyQ as u32) {
            cam_move -= up;
        }

        let len = cam_move.length();
        if len > 1.0 {
            cam_move /= len;
        }
        self.camera_pos += cam_move * speed * dt;
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
/// Serialisable camera settings — the same numbers as [`SimpleSceneState`] plus the two
/// post-process knobs, in a form a scene or a settings file can hold.
pub struct CameraSettings {
    /// Fly speed in metres per second.
    pub speed: f32,
    /// Pitch in radians.
    pub pitch: f32,
    /// Yaw in radians.
    pub yaw: f32,
    /// Camera position in world space.
    pub pos: Vec3,
    /// Exposure applied at tone-mapping; 1.0 leaves the HDR scene as rendered.
    pub exposure: f32,
    /// How much bloom is mixed back in, 0 for none.
    pub bloom_intensity: f32,
}

impl Default for CameraSettings {
    fn default() -> Self {
        Self {
            speed: 15.0,
            pitch: 0.0,
            yaw: 0.0,
            pos: Vec3::new(0.0, 2.0, 5.0),
            exposure: 1.0,
            bloom_intensity: 0.05,
        }
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
/// The lighting a `SimpleApp` scene runs with: two presets and the blend between them, which is
/// what makes a time-of-day sweep a single number.
pub struct LightingSettings {
    /// The preset being blended *from*.
    pub preset: u32,
    /// The preset being blended *to*.
    pub preset_2: u32,
    /// Where between the two the scene currently sits, 0 → `preset`, 1 → `preset_2`.
    pub blend_t: f32,
    /// Whether `blend_t` advances on its own.
    pub auto_cycle: bool,
    /// How fast the sun rotates, in radians per second.
    pub rotation_speed: f32,
    /// The directional light's intensity multiplier.
    pub direct_intensity: f32,
}

impl Default for LightingSettings {
    fn default() -> Self {
        Self {
            preset: 0,
            preset_2: 1,
            blend_t: 0.0,
            auto_cycle: false,
            rotation_speed: 1.0,
            direct_intensity: 4.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[non_exhaustive]
/// What the demo camera is doing.
pub enum CameraState {
    /// Circling the scene on its own.
    Orbiting,
    /// Parked; neither input nor the orbit moves it.
    Stationary,
    /// Driven by the player's input — the default.
    #[default]
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[non_exhaustive]
/// Whether the scene is being played or edited.
pub enum EditorState {
    /// Running: physics steps and scripts execute.
    #[default]
    PlayMode,
    /// Being edited: the simulation is stopped and entities can be moved freely.
    EditMode,
    /// Play mode, held still — the world keeps its state and nothing advances.
    Paused,
}

/// The handle a `with_simple_scene` setup closure builds its scene through.
///
/// Every shape it spawns gets its mesh, its material and its physics body together, so a demo scene is
/// a list of calls rather than a bundle assembly. **Those calls need the `physics` feature**: a game
/// built without it spawns what is only drawn with
/// [`SpawnCommands`](crate::spawner::Commands) over this builder's `world` and `renderer`, or with a
/// [`MeshBundle`](crate::bundles::MeshBundle).
pub struct SceneBuilder<'a> {
    /// The world being populated.
    pub world: &'a mut World,
    /// The live renderer, for creating meshes and textures — and, since it is `&mut`, for
    /// registering things that live on it.
    ///
    /// Mutable because a scene may need to *add* to the renderer, not only read from it:
    /// [`Renderer::custom_materials`](gizmo_renderer::Renderer::custom_materials) is registered
    /// here, and a `&Renderer` made the registry reachable only from `set_render`, i.e. from
    /// inside the frame loop, one frame after the entities that use it were spawned.
    pub renderer: &'a mut Renderer,
    /// The asset manager the created meshes and textures are registered with.
    pub asset_manager: &'a mut AssetManager,
}

impl<'a> SceneBuilder<'a> {
    /// Spawns a point light at `position`, with the demo defaults.
    pub fn spawn_point_light(&mut self, position: Vec3) {
        let light_ent = self.world.spawn();
        let bundle = crate::bundles::PointLightBundle {
            position,
            color: Vec3::new(1.0, 1.0, 1.0),
            intensity: 20.0,
            ..Default::default()
        };

        bundle.apply(self.world, light_ent);
    }

    /// Spawns the scene's camera at `pos` looking at `look_at`, and records it in `state`.
    pub fn spawn_camera(&mut self, state: &mut SimpleSceneState, pos: Vec3, look_at: Vec3) {
        let look_dir = (look_at - pos).normalize_or_zero();
        state.camera_pos = pos;
        if look_dir != Vec3::ZERO {
            state.camera_yaw = look_dir.z.atan2(look_dir.x);
            state.camera_pitch = look_dir.y.asin();
        }

        let camera_ent = self.world.spawn();
        let bundle = CameraBundle {
            position: state.camera_pos,
            yaw: state.camera_yaw,
            pitch: state.camera_pitch,
            ..Default::default()
        };

        bundle.apply(self.world, camera_ent);
    }
}

/// Everything the simple scene does every frame, as a callable function.
///
/// [`SimpleAppExt::with_simple_scene`] installs this as its update hook. It is public because
/// [`App::set_update`](crate::app::App::set_update) **replaces** that hook rather than chaining
/// onto it: a game that needs its own exclusive `&mut World` pass — which a scheduled system can
/// never have — would otherwise silently lose all four jobs below. Call this at the top of your
/// own hook to keep them.
///
/// [`App::add_update_hook`](crate::app::App::add_update_hook) is the direct answer to the same
/// problem and needs no call to this function; what the loss actually costs, job by job, is
/// measured under `set_update`'s own docs and in the `update_hooks` demo.
///
/// ```no_run
/// # use gizmo::prelude::*;
/// # use gizmo::simple::{simple_scene_update, SimpleAppExt, SimpleSceneState};
/// # fn my_exclusive_work(_: &mut gizmo::core::World) {}
/// # let app = App::<SimpleSceneState>::new("x", 1, 1).with_simple_scene(|_, _| {});
/// app.set_update(|world, state, dt, input| {
///     simple_scene_update(world, state, dt, input);
///     my_exclusive_work(world);
/// })
/// # ;
/// ```
///
/// The four jobs, in order:
///
///   1. turn mouse/WASD into a camera pose ([`SimpleSceneState::fly_step`]);
///   2. write that pose onto **the scene's camera** — see below;
///   3. step the CPU physics in whole steps of the world's substeps, about 1/60 s each (with the
///      `physics` feature);
///   4. run `TransformSyncSystem` then `TransformPropagateSystem`.
///
/// # Which camera step 2 writes to
///
/// Exactly the one the frame renders from, resolved through
/// [`active_camera`](crate::renderer::components::active_camera) — the camera flagged `primary`,
/// falling back to the first when none is.
///
/// It did not always. Until 2026-08-23 this loop wrote the pose to **every** entity matching
/// `(Transform, Camera)` with no filter at all, so a scene holding a second camera had it stomped
/// once per frame and could not keep its own pose. Measured while building
/// `demo/src/bin/render_to_texture.rs`: a camera spawned at `(0, 7.0, 0.2)` with pitch −1.15 read
/// back as `yaw −1.57 pitch −0.21 T(0, 1.4, 6.5)` at draw time — the *first* camera's pose. Using
/// the same rule as the renderer is what makes "the camera the player flies" and "the camera the
/// frame is drawn from" the same sentence.
pub fn simple_scene_update(
    world: &mut crate::core::World,
    state: &mut SimpleSceneState,
    dt: f32,
    input: &Input,
) {
    state.fly_step(input, dt);

    // The renderer's own rule, not a second copy of it: whichever camera `active_camera` names is
    // the one the fly controls.
    let target = crate::renderer::components::active_camera(world);
    if let Some(target) = target {
        // The aim is the rotation. (This wrote `R_y(π/2 − yaw)` here — the mirror image of the aim —
        // next to the yaw/pitch fields the renderer read instead, so nothing showed it.)
        let mut q = world.query_mut::<&mut Transform>();
        if let Some(mut trans) = q.get_mut(target) {
            trans.position = state.camera_pos;
            trans.rotation = Camera::rotation_from(state.camera_yaw, state.camera_pitch);
        }
    }

    // A `PhysicsPlugin` steps physics on the fixed schedule: stepping it here as well ran it twice a
    // frame (see `PhysicsSteppedBySchedule`).
    #[cfg(feature = "physics")]
    if world
        .get_resource::<crate::plugins::PhysicsSteppedBySchedule>()
        .is_none()
    {
        fixed_physics::SceneStepper::advance(world, dt);
    }

    sync_transforms(world);
}

/// A game's `--test`, run: the engine's warnings and errors are printed while it plays, and the
/// process exits with the verdict — non-zero when `test` fails, **or when the engine logged an
/// error while it ran**.
///
/// A windowed app installs the engine's console subscriber when it starts (`App::new`); a headless
/// test starts before any app does, so nothing listened and an engine error went nowhere:
/// `golf --test` hit "Heightfield reached GJK support_point" on every physics step its ball rolled
/// near the ground, passed, and nobody saw it until the window logged it (2026-11-10). An error
/// during an autopilot run is a defect whatever the run's own checks say, so it fails the run;
/// warnings are printed and do not. `scripts/game-tests.py` runs every game this way.
///
/// ```no_run
/// # fn self_test() -> bool { true }
/// if std::env::args().any(|a| a == "--test") {
///     gizmo::simple::run_self_test(self_test);
/// }
/// ```
pub fn run_self_test(test: impl FnOnce() -> bool) -> ! {
    crate::core::logger::install_console_subscriber();
    let passed = test();
    match crate::core::logger::errors_logged() {
        Some(errors) if errors > 0 => {
            eprintln!("{errors} engine error(s) logged during the test (above) — the test fails");
            std::process::exit(1);
        }
        _ => std::process::exit(if passed { 0 } else { 1 }),
    }
}

/// Sets the content of the [`Text`](crate::renderer::components::Text) on entity `id` —
/// **only if it differs**, so a HUD written every frame is laid out again only when it changes.
/// Returns whether it changed. Nothing happens to an entity without a `Text`.
///
/// Sixteen of the demos carried this same function, which is the reason it is here.
pub fn set_text(world: &mut World, id: Entity, content: &str) -> bool {
    let mut texts = world.query_mut::<&mut crate::renderer::components::Text>();
    match texts.get_mut(id) {
        Some(mut t) if t.content != content => {
            t.content = content.to_string();
            true
        }
        _ => false,
    }
}

/// Copies physics poses into `Transform`s and propagates them down the hierarchy into
/// `GlobalTransform` — the last job of [`simple_scene_update`], on its own.
///
/// A hook that replaces `simple_scene_update` and steps physics itself (with [`FixedPhysics`],
/// say) calls this once a frame after the step, or every sprite and mesh is drawn where it stood
/// a frame ago — or, for a body spawned this frame, at the origin.
pub fn sync_transforms(world: &mut crate::core::World) {
    use crate::core::system::System;
    // Neither system reads its `dt`.
    systems::transform::TransformSyncSystem.run(world, 0.0);
    systems::transform::propagate_transforms(world);
}

/// Plays a `SimpleApp` game's own update hook frame by frame, with no window, GPU or event loop —
/// what a game's headless `--test` mode runs on.
///
/// Build the game's scene into a plain [`World`] (meshes and materials need no GPU to exist as
/// components; [`HeadlessFrames::font`] gives HUD text a real font), hand the world over, and
/// call [`frame`](Self::frame) with the same `update` function the game gives
/// [`replace_update`](crate::app::App::replace_update):
///
/// ```no_run
/// # use gizmo::prelude::*;
/// # use gizmo::core::input::Input;
/// # use gizmo::simple::{HeadlessFrames, SimpleSceneState};
/// # struct Game { won: bool }
/// # fn setup(world: &mut World, _font: gizmo::renderer::text::FontId) -> Game { Game { won: false } }
/// # fn update(world: &mut World, _s: &mut SimpleSceneState, _dt: f32, _input: &Input) {}
/// let mut world = World::new();
/// let game = setup(&mut world, HeadlessFrames::font());
/// world.insert_resource(game);
/// let mut run = HeadlessFrames::new(world);
/// while run.elapsed < 60.0 && !run.world.get_resource::<Game>().is_some_and(|g| g.won) {
///     run.frame(1.0 / 60.0, update);
/// }
/// ```
///
/// Each frame does what the windowed loop does around the hook: the hook runs with the frame's
/// `dt` and an [`Input`] in which nothing is held, then the deferred commands it (and the systems
/// it drove) queued are applied. That last part is the reason this exists rather than a loop in
/// every game: the first headless test written that way left it out, and a building whose blocks
/// shattered on screen reported none — they were latched broken and never despawned, because
/// fracture despawns through the command queue (2026-11-04, `vinc`).
///
/// Plugins the game adds go in with [`add_plugin`](Self::add_plugin): their fixed-step systems
/// run as many times as the frame's time owes and their per-frame systems once, before the hook —
/// the windowed loop's order. After the hook it advances the clocks the draw path would (tweens,
/// typewriters, camera shakes, the screen fade) and ends the frame's debug lines, as
/// [`prepare_frame`](crate::systems::render::prepare_frame) does. The event queues turn over at the
/// frame's start, as in the windowed loop (`run_fixed_and_update`): what a frame sends, the next
/// reads. What it does **not** do: load assets or draw.
#[non_exhaustive]
pub struct HeadlessFrames {
    /// The game's world. Read its resources between frames to see how the game is going.
    pub world: World,
    /// The scene state handed to the hook, as `with_simple_scene` would start it.
    pub state: SimpleSceneState,
    /// The input handed to the hook: nothing pressed, unless the caller writes into it —
    /// `run.input.on_key_pressed(KeyCode::KeyW as u32)` before a frame holds W from then on, and
    /// is "just pressed" on that one frame, as in the windowed loop.
    pub input: Input,
    /// Frames played.
    pub frames: u64,
    /// Seconds played: the sum of every `dt` given to [`frame`](Self::frame).
    pub elapsed: f32,
    schedule: crate::core::system::Schedule,
    update_schedule: crate::core::system::Schedule,
}

impl crate::app::AppLike for HeadlessFrames {
    fn parts_mut(&mut self) -> crate::app::plugin::AppParts<'_> {
        crate::app::plugin::AppParts {
            world: &mut self.world,
            schedule: &mut self.schedule,
            update_schedule: &mut self.update_schedule,
        }
    }
}

impl HeadlessFrames {
    /// Takes over a world that already holds the game's scene and resources, and adds what
    /// [`with_simple_scene`](SimpleAppExt::with_simple_scene) adds after a game's setup: a
    /// physics world with Earth gravity unless the game made its own, an empty `Gizmos`, and an
    /// asset manager. A game that relied on the scene's physics world and was played without it
    /// simply never moved (`labirent`, the second game this was written for).
    #[must_use]
    pub fn new(mut world: World) -> Self {
        insert_scene_defaults(&mut world, AssetManager::new());
        Self {
            world,
            state: SimpleSceneState::default(),
            input: Input::default(),
            frames: 0,
            elapsed: 0.0,
            schedule: crate::core::system::Schedule::new(),
            update_schedule: crate::core::system::Schedule::new(),
        }
    }

    /// Builds a plugin into this run, as `App::add_plugin` would — the game's `LifetimePlugin`,
    /// say, without which nothing a `DespawnAfter` marks is ever removed.
    #[must_use]
    pub fn add_plugin(mut self, plugin: impl crate::app::Plugin) -> Self {
        plugin.build(&mut self);
        self
    }

    /// Plays one frame of `dt` seconds: the plugins' fixed steps and per-frame systems, then
    /// `update`, then the deferred commands.
    pub fn frame(
        &mut self,
        dt: f32,
        update: impl FnOnce(&mut World, &mut SimpleSceneState, f32, &Input),
    ) {
        // What the windowed loop does before its schedules: the input as a resource for systems
        // that read it (`UiPlugin`'s do, and stop the frame without it), and the clock.
        self.world.insert_resource(self.input.clone());
        let sim_dt = crate::app::frame::advance_time(&mut self.world, dt);
        crate::app::frame::run_fixed_and_update(
            &mut self.world,
            &mut self.schedule,
            &mut self.update_schedule,
            sim_dt,
            dt,
        );
        update(&mut self.world, &mut self.state, dt, &self.input);
        self.world.apply_commands();
        // What the draw path does to the game's world (`zindan` takes the stairs when its fade has
        // gone dark).
        crate::systems::render::undrawn_frame(&mut self.world);
        // The windowed loop ends a frame by turning this frame's edges into history: a key pressed
        // between two frames is "just pressed" for one frame, then only held.
        self.input.begin_frame();
        self.frames += 1;
        self.elapsed += dt;
    }

    /// A font for HUD text, loaded without a renderer: the engine's built-in synthetic face.
    /// Text spawned with it is a real `Text` component; it is simply never drawn.
    #[must_use]
    pub fn font() -> crate::renderer::text::FontId {
        crate::renderer::text::FontLibrary::new()
            .load(crate::renderer::text::synthetic::synthetic_face())
            .expect("the built-in synthetic face always parses")
    }
}

/// How long one [`GpuFrames::frame`] took, by part.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct GpuFrameTimes {
    /// The game's part: input, clock, fixed steps and update systems, the update hook, the
    /// deferred commands and asset loading — what the windowed loop does before its sync point.
    pub game: std::time::Duration,
    /// The sync point: the render stage taking what the draw needs from the world (extraction,
    /// culling, batching, uploads).
    pub prepare: std::time::Duration,
    /// Recording the draw and submitting it.
    pub record: std::time::Duration,
    /// Waiting for the GPU to finish the frame.
    pub gpu: std::time::Duration,
}

impl GpuFrameTimes {
    /// The whole frame.
    #[must_use]
    pub fn total(&self) -> std::time::Duration {
        self.game + self.prepare + self.record + self.gpu
    }
}

/// Why [`GpuFrames::new`] made nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum GpuFramesError {
    /// No GPU adapter at all.
    NoAdapter,
    /// Only a software one (llvmpipe, WARP): what it measures is not what a player's GPU does.
    /// [`GpuFrames::on_any_adapter`] draws on it.
    SoftwareAdapter,
}

impl std::fmt::Display for GpuFramesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GpuFramesError::NoAdapter => write!(f, "no GPU adapter"),
            GpuFramesError::SoftwareAdapter => write!(
                f,
                "only a software GPU adapter, which measures nothing a player sees"
            ),
        }
    }
}

impl std::error::Error for GpuFramesError {}

/// The windowed loop's frame — the game's part, then the draw — with no window: the scene built
/// by the same setup [`with_simple_scene`](SimpleAppExt::with_simple_scene) takes, drawn by the
/// same render stage, into a texture nobody sees. For measuring a game's frame, draw included,
/// without putting a window on anyone's screen (a benchmark, a stress scene on CI):
///
/// ```no_run
/// # use gizmo::prelude::*;
/// # use gizmo::core::input::Input;
/// # use gizmo::simple::{GpuFrames, SimpleSceneState};
/// # fn update(world: &mut World, _s: &mut SimpleSceneState, _dt: f32, _input: &Input) {}
/// let mut run = GpuFrames::new(1600, 900, |scene, _state| {
///     // what the game's `with_simple_scene` closure does
/// })
/// .expect("a hardware GPU");
/// let times = run.frame(1.0 / 60.0, update);
/// println!("{:?}", times.total());
/// ```
///
/// Unlike the window, the draw is not on a render thread and not overlapped with the next
/// frame's update: a frame here costs the sum of its parts, the window's at most that. Nothing is
/// presented, so no display's vsync paces it. The overlay UI (egui) is not drawn.
///
/// `GIZMO_SCREENSHOT` (with `_FRAME`, `_COUNT`, `_EXIT`) writes frames to PNG files as it does for a
/// window, so a game's look can be checked without one; `_EXIT=1` puts an `AppExit` in the world
/// after the last, for the caller's loop to stop on.
#[non_exhaustive]
pub struct GpuFrames {
    /// The game's world.
    pub world: World,
    /// The scene state handed to the hook.
    pub state: SimpleSceneState,
    /// The input handed to the hook: nothing pressed unless the caller writes into it.
    pub input: Input,
    /// Frames played.
    pub frames: u64,
    /// Seconds played: the sum of every `dt` given to [`frame`](Self::frame).
    pub elapsed: f32,
    schedule: crate::core::system::Schedule,
    update_schedule: crate::core::system::Schedule,
    /// Each frame waits for the one before it rather than for its own, as a window's do: the processor and the
    /// GPU work at once, and [`GpuFrameTimes::total`] is what a frame costs there. Off by default.
    pub overlapped: bool,
    before: Option<wgpu::SubmissionIndex>,
    renderer: Renderer,
    stage: systems::render::RenderWorld,
    target: wgpu::Texture,
    view: wgpu::TextureView,
    screenshot: Option<gizmo_renderer::capture::CaptureRequest>,
}

impl crate::app::AppLike for GpuFrames {
    fn parts_mut(&mut self) -> crate::app::plugin::AppParts<'_> {
        crate::app::plugin::AppParts {
            world: &mut self.world,
            schedule: &mut self.schedule,
            update_schedule: &mut self.update_schedule,
        }
    }
}

impl GpuFrames {
    /// A renderer of `width` × `height` on the machine's hardware GPU, and the scene `setup`
    /// builds on it, as the windowed app builds it: the world holds the window's size, the GPU's
    /// creation side (`GpuContext`) and a cvar registry before `setup` runs, and the simple
    /// scene's defaults after.
    pub fn new(
        width: u32,
        height: u32,
        setup: impl FnOnce(&mut SceneBuilder, &mut SimpleSceneState),
    ) -> Result<Self, GpuFramesError> {
        if !pollster::block_on(Renderer::headless_adapter_available()) {
            return Err(GpuFramesError::NoAdapter);
        }
        if pollster::block_on(Renderer::headless_adapter_is_software()) {
            return Err(GpuFramesError::SoftwareAdapter);
        }
        Self::on_any_adapter(width, height, setup)
    }

    /// The same, drawn by whatever adapter there is, a software one (lavapipe, WARP) too: for
    /// frames that are looked at, not timed — a picture made on a server or a cluster's node with
    /// no GPU. The picture is the GPU's but for rounding; a frame takes a good part of a second
    /// instead of milliseconds.
    pub fn on_any_adapter(
        width: u32,
        height: u32,
        setup: impl FnOnce(&mut SceneBuilder, &mut SimpleSceneState),
    ) -> Result<Self, GpuFramesError> {
        if !pollster::block_on(Renderer::headless_adapter_available()) {
            return Err(GpuFramesError::NoAdapter);
        }
        let renderer = pollster::block_on(Renderer::new_headless(width, height, None));
        Ok(Self::drawn_by(renderer, width, height, setup))
    }

    /// Another scene on a renderer that has drawn one ([`into_renderer`](Self::into_renderer)): its
    /// frames are those of a new renderer, without the wait for one
    /// ([`Renderer::begin_scene`]). For many pictures one after another.
    pub fn on_renderer(
        mut renderer: Renderer,
        width: u32,
        height: u32,
        setup: impl FnOnce(&mut SceneBuilder, &mut SimpleSceneState),
    ) -> Self {
        renderer.begin_scene(width, height);
        Self::drawn_by(renderer, width, height, setup)
    }

    /// The renderer, the scene done with: for the next one ([`on_renderer`](Self::on_renderer)).
    #[must_use]
    pub fn into_renderer(self) -> Renderer {
        self.renderer
    }

    fn drawn_by(
        mut renderer: Renderer,
        width: u32,
        height: u32,
        setup: impl FnOnce(&mut SceneBuilder, &mut SimpleSceneState),
    ) -> Self {
        gizmo_core::heap::return_large_blocks();
        let mut world = World::new();
        world.insert_resource(gizmo_core::cvar::CVarRegistry::new());
        world.insert_resource(gizmo_core::window::WindowInfo {
            width: width as f32,
            height: height as f32,
        });
        world.insert_resource(renderer.gpu_context());
        // The simple scene's defaults, as `with_simple_scene` sets them before the game's setup.
        renderer.gpu_physics = None;
        renderer.ssr = None;
        renderer.ssgi = None;
        let mut state = SimpleSceneState::default();
        let mut asset_manager = AssetManager::new();
        {
            let mut builder = SceneBuilder {
                world: &mut world,
                renderer: &mut renderer,
                asset_manager: &mut asset_manager,
            };
            setup(&mut builder, &mut state);
        }
        insert_scene_defaults(&mut world, asset_manager);
        let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gpu-frames-target"),
            size: wgpu::Extent3d {
                width: renderer.config.width,
                height: renderer.config.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: renderer.config.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: renderer.output_view_formats(),
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            world,
            state,
            input: Input::default(),
            frames: 0,
            elapsed: 0.0,
            schedule: crate::core::system::Schedule::new(),
            update_schedule: crate::core::system::Schedule::new(),
            overlapped: false,
            before: None,
            renderer,
            stage: systems::render::RenderWorld::new(),
            target,
            view,
            screenshot: gizmo_renderer::capture::CaptureRequest::from_env(),
        }
    }

    /// Builds a plugin into this run, as `App::add_plugin` would.
    #[must_use]
    pub fn add_plugin(mut self, plugin: impl crate::app::Plugin) -> Self {
        plugin.build(&mut self);
        self
    }

    /// The renderer, to set between two frames and to read what it counted
    /// ([`draw_laps`](Renderer::draw_laps)).
    pub fn renderer_mut(&mut self) -> &mut Renderer {
        &mut self.renderer
    }

    /// Runs `settings` before every frame is prepared, with the world to read and the renderer to set:
    /// [`RenderWorld::with_settings`](systems::render::RenderWorld::with_settings), as the windowed app's
    /// own stage has it.
    #[must_use]
    pub fn with_settings(
        mut self,
        settings: impl FnMut(&World, &mut Renderer) + gizmo_app::ConditionalSend + 'static,
    ) -> Self {
        self.stage = self.stage.with_settings(settings);
        self
    }

    /// Plays one frame of `dt` seconds and draws it: the plugins' fixed steps and per-frame
    /// systems, `update`, the deferred commands and the assets that finished loading; then the
    /// render stage's sync point and its draw, submitted and waited for. Returns how long each
    /// part took.
    pub fn frame(
        &mut self,
        dt: f32,
        update: impl FnOnce(&mut World, &mut SimpleSceneState, f32, &Input),
    ) -> GpuFrameTimes {
        use gizmo_app::RenderStage;
        let began = gizmo_core::time::Instant::now();
        self.world.insert_resource(self.input.clone());
        let sim_dt = crate::app::frame::advance_time(&mut self.world, dt);
        crate::app::frame::run_fixed_and_update(
            &mut self.world,
            &mut self.schedule,
            &mut self.update_schedule,
            sim_dt,
            dt,
        );
        update(&mut self.world, &mut self.state, dt, &self.input);
        self.world.apply_commands();
        // The assets that finished loading, as the windowed loop's `run_asset_loading`.
        if let Some(gpu) = self
            .world
            .get_resource::<gizmo_renderer::GpuContext>()
            .map(|g| g.clone())
        {
            if let Some(mut assets) = self.world.remove_resource::<AssetManager>() {
                gpu.run_asset_loading(&mut self.world, &mut assets);
                self.world.insert_resource(assets);
            }
        }
        let synced = gizmo_core::time::Instant::now();
        self.stage.prepare(&mut self.world, &mut self.renderer);
        let prepared = gizmo_core::time::Instant::now();
        let mut encoder =
            self.renderer
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("gpu-frames"),
                });
        self.stage
            .draw(&mut encoder, &self.view, &mut self.renderer);
        // (What `draw` does not see: wgpu checks and translates every command here, then hands them over.)
        let drawn = gizmo_core::time::Instant::now();
        let commands = encoder.finish();
        let finished = gizmo_core::time::Instant::now();
        let this = self.renderer.queue.submit(std::iter::once(commands));
        let recorded = gizmo_core::time::Instant::now();
        self.renderer
            .draw_laps
            .push(("frame.finish", finished - drawn));
        self.renderer
            .draw_laps
            .push(("frame.submit", recorded - finished));
        let _ = self.renderer.device.poll(wgpu::PollType::Wait {
            submission_index: match self.overlapped {
                true => self.before.replace(this),
                false => None,
            },
            timeout: None,
        });
        let done = gizmo_core::time::Instant::now();
        // The forward-only path builds what a frame first asks for (the sun's shadow, the rain) off the
        // frame, which a window draws on without. Here the next frame has it: a picture of a few frames
        // showed a scene with no shadows.
        #[cfg(gizmo_forward_only)]
        while self.renderer.scene.forward_pipelines_building() {
            std::thread::sleep(std::time::Duration::from_millis(2));
            gizmo_renderer::pipeline::poll_forward_pipelines(&mut self.renderer);
        }
        if let Some(request) = &self.screenshot {
            if let Some(path) = request.path_for(self.frames) {
                match gizmo_renderer::capture::texture_to_png(
                    &self.renderer.device,
                    &self.renderer.queue,
                    &self.target,
                    &path,
                ) {
                    Ok(()) => {
                        tracing::info!(path = %path.display(), frame = self.frames, "[GpuFrames] frame written")
                    }
                    Err(error) => {
                        tracing::error!(path = %path.display(), ?error, "[GpuFrames] the frame could not be written")
                    }
                }
                if request.exit_after && request.is_last(self.frames) {
                    self.world.insert_resource(gizmo_core::window::AppExit);
                }
            }
        }
        self.input.begin_frame();
        if let Some(mut profiler) = self
            .world
            .get_resource_mut::<gizmo_core::profiler::FrameProfiler>()
        {
            profiler.end_frame();
        }
        self.frames += 1;
        self.elapsed += dt;
        GpuFrameTimes {
            game: synced - began,
            prepare: prepared - synced,
            record: recorded - prepared,
            gpu: done - recorded,
        }
    }

    /// Plays and draws `count` frames of `dt` seconds as a window does, each drawn beside the next one's game, with
    /// two at most on their way through the GPU, and returns how long each took from the last: what a window with
    /// no limit would show. [`frame`](Self::frame) gives each part the whole machine, one after another, which says
    /// what a part costs and not what the frame does: both sides want every core.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn frames_beside(
        &mut self,
        count: usize,
        dt: f32,
        mut update: impl FnMut(&mut World, &mut SimpleSceneState, f32, &Input),
    ) -> Vec<std::time::Duration> {
        use gizmo_app::RenderStage;
        use std::sync::mpsc::channel;
        let mut took = Vec::with_capacity(count);
        let mut last = std::time::Instant::now();
        self.stage.prepare(&mut self.world, &mut self.renderer);
        let (view, ahead) = (&self.view, self.stage.ahead());
        let (stage, renderer) = (&mut self.stage, &mut self.renderer);
        let (world, state, input) = (&mut self.world, &mut self.state, &mut self.input);
        let (schedule, update_schedule) = (&mut self.schedule, &mut self.update_schedule);
        // (One thread draws them all: what a draw keeps for the next is its thread's.)
        std::thread::scope(|beside| {
            let (to_draw, drawing) = channel();
            let (back, drawn) = channel();
            beside.spawn(move || {
                let mut on_its_way = None;
                while let Ok((stage, renderer)) = drawing.recv() {
                    let (stage, renderer): (&mut _, &mut Renderer) = (stage, renderer);
                    let mut encoder =
                        renderer
                            .device
                            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                                label: Some("gpu-frames"),
                            });
                    RenderStage::draw(stage, &mut encoder, view, renderer);
                    let sent = renderer.queue.submit([encoder.finish()]);
                    if let Some(before) = on_its_way.replace(sent) {
                        let _ = renderer.device.poll(wgpu::PollType::Wait {
                            submission_index: Some(before),
                            timeout: None,
                        });
                    }
                    if back.send((stage, renderer)).is_err() {
                        return;
                    }
                }
            });
            let mut held = (stage, renderer);
            for _ in 0..count {
                if to_draw.send(held).is_err() {
                    panic!("the drawing thread has gone");
                }
                world.insert_resource(input.clone());
                let sim_dt = crate::app::frame::advance_time(world, dt);
                crate::app::frame::run_fixed_and_update(
                    world,
                    schedule,
                    update_schedule,
                    sim_dt,
                    dt,
                );
                update(world, state, dt, input);
                world.apply_commands();
                ahead(world);
                held = drawn.recv().expect("the drawing thread has gone");
                held.0.prepare(world, held.1);
                input.begin_frame();
                let now = std::time::Instant::now();
                took.push(now - last);
                last = now;
            }
        });
        self.frames += count as u64;
        self.elapsed += dt * count as f32;
        took
    }

    /// The last frame drawn, read back: `width × height` pixels of 4 bytes, row after row from
    /// the top, in the target's format (RGBA, sRGB, unless the renderer chose otherwise). Waits for
    /// the GPU, which only a computer can: in a browser, [`read_back`](Self::read_back).
    #[must_use]
    pub fn capture(&self) -> Vec<u8> {
        pollster::block_on(self.read_back())
    }

    /// [`capture`](Self::capture) to be awaited. A browser answers a read only once the page's
    /// script has given it back its turn, so a page cannot wait for the pixels, only await them; on
    /// a computer they are read by the time this returns, and the future is done when first asked.
    /// Empty if the GPU could not give them.
    pub fn read_back(&self) -> impl std::future::Future<Output = Vec<u8>> + use<> {
        use std::sync::{Arc, Mutex, PoisonError};
        use std::task::{Poll, Waker};
        let (w, h) = (self.target.width(), self.target.height());
        // A copy's rows are padded to 256 bytes.
        let padded = (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let staging = self.renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gpu-frames-readback"),
            size: u64::from(padded * h),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder =
            self.renderer
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("gpu-frames-capture"),
                });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.renderer.queue.submit(Some(encoder.finish()));
        // Whether the buffer was mapped, once the GPU says; and who to wake then.
        let answer: Arc<Mutex<(Option<bool>, Option<Waker>)>> = Arc::default();
        let told = Arc::clone(&answer);
        staging
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |mapped| {
                let mut told = told.lock().unwrap_or_else(PoisonError::into_inner);
                told.0 = Some(mapped.is_ok());
                if let Some(waker) = told.1.take() {
                    waker.wake();
                }
            });
        // A computer's GPU answers here; a browser's after this returns, as nothing waits there.
        let _ = self.renderer.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        std::future::poll_fn(move |cx| {
            let mut answer = answer.lock().unwrap_or_else(PoisonError::into_inner);
            match answer.0 {
                None => {
                    answer.1 = Some(cx.waker().clone());
                    Poll::Pending
                }
                Some(false) => Poll::Ready(Vec::new()),
                Some(true) => {
                    let data = staging
                        .slice(..)
                        .get_mapped_range()
                        .expect("a just-mapped buffer's full range is always valid");
                    Poll::Ready(
                        data.chunks(padded as usize)
                            .flat_map(|row| row[..(w * 4) as usize].iter().copied())
                            .collect(),
                    )
                }
            }
        })
    }
}

/// Adds [`with_simple_scene`](SimpleAppExt::with_simple_scene) to an `App<SimpleSceneState>`.
pub trait SimpleAppExt {
    /// Installs a setup closure that builds the scene through a [`SceneBuilder`], and wires the
    /// fly camera, the physics world and the default lighting around it.
    fn with_simple_scene<F>(self, setup_fn: F) -> Self
    where
        F: FnOnce(&mut SceneBuilder, &mut SimpleSceneState) + 'static;
}

/// What [`SimpleAppExt::with_simple_scene`] adds to the world once the game's setup has run:
/// the asset manager, and — **unless the setup inserted its own** — a `PhysicsWorld` with Earth
/// gravity (with the `physics` feature) and an empty [`Gizmos`](crate::renderer::Gizmos) for the frame's debug lines.
///
/// Without `Gizmos` a game's `get_resource_mut::<Gizmos>()` found nothing and its
/// `draw_line` calls went nowhere, with no word said: the crane's rope in `vinc` was simply not
/// there (`docs/CAPABILITY_GAPS.md` §C16q). Nothing draws into it on its own, so an empty one
/// changes no picture.
///
/// The physics world used to be inserted unconditionally, after the setup, so a game that set
/// its own gravity there had it silently replaced — found writing `lobut`
/// (`docs/CAPABILITY_GAPS.md` §C11). The default one is marked as such
/// ([`DefaultPhysicsWorld`](crate::plugins::DefaultPhysicsWorld)): a `PhysicsPlugin` added after it
/// (a `HeadlessFrames` run) builds its own in its place, where it keeps a world the game made.
fn insert_scene_defaults(world: &mut crate::core::World, asset_manager: AssetManager) {
    #[cfg(feature = "physics")]
    if world.get_resource::<PhysicsWorld>().is_none() {
        world.insert_resource(PhysicsWorld::new().with_gravity(Vec3::new(0.0, -9.81, 0.0)));
        world.insert_resource(crate::plugins::DefaultPhysicsWorld);
    }
    if world.get_resource::<crate::renderer::Gizmos>().is_none() {
        world.insert_resource(crate::renderer::Gizmos::default());
    }
    world.insert_resource(asset_manager);
}

impl SimpleAppExt for App<SimpleSceneState> {
    fn with_simple_scene<F>(self, setup_fn: F) -> Self
    where
        F: FnOnce(&mut SceneBuilder, &mut SimpleSceneState) + 'static,
    {
        self.set_setup(move |world, renderer| {
            let mut asset_manager = AssetManager::new();
            // The simple scene's defaults, set ONCE, before the game's setup — so a game that
            // wants one of them back turns it on there. They used to be forced off in the render
            // closure every frame, which also switched off the GPU particle system and so made
            // `ParticleEmitter` do nothing in every `SimpleApp` game; the particle system is now
            // free when idle and stays on. The fluid is not here either: none is built until a
            // scene has one (`Renderer::fluid_or_build`), and taking it away here took a
            // `FluidSimulation`'s water away with it.
            renderer.gpu_physics = None;
            renderer.ssr = None;
            renderer.ssgi = None;

            let mut state = SimpleSceneState::default();

            let mut builder = SceneBuilder {
                world,
                renderer,
                asset_manager: &mut asset_manager,
            };

            setup_fn(&mut builder, &mut state);

            insert_scene_defaults(world, asset_manager);
            state
        })
        .set_update(simple_scene_update)
        // Drawn from a copy of the game world (`RenderWorld`): the draw is handed only the copy.
        .set_render_stage(systems::render::RenderWorld::new())
    }
}

#[cfg(all(test, feature = "physics"))]
mod gpu_frames_tests {
    use super::*;

    /// **A frame is drawn with no window**: a red cube before the camera is red in the middle of
    /// the picture and not at its corner, and every frame reports its parts. Skipped without a
    /// hardware GPU, as every GPU test is.
    #[test]
    fn gpu_frames_draw_the_scene_with_no_window() {
        let _gpu = crate::test_gpu::gpu_lock();
        let Ok(mut run) = GpuFrames::new(160, 90, |scene, state| {
            scene.spawn_camera(state, Vec3::new(0.0, 1.5, 5.0), Vec3::ZERO);
            scene.spawn_cube(Vec3::ZERO, 2.0, Vec3::new(0.9, 0.1, 0.1));
        }) else {
            return;
        };
        let mut last = GpuFrameTimes::default();
        for _ in 0..3 {
            last = run.frame(1.0 / 60.0, |_, _, _, _| {});
        }
        assert_eq!(run.frames, 3);
        assert!(
            last.total() > std::time::Duration::ZERO && last.gpu > std::time::Duration::ZERO,
            "{last:?}"
        );
        let pixels = run.capture();
        assert_eq!(pixels.len(), 160 * 90 * 4);
        let at = |x: usize, y: usize| {
            let i = (y * 160 + x) * 4;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        };
        let (middle, corner) = (at(80, 45), at(2, 2));
        assert!(
            middle[0] > middle[1].saturating_add(40) && middle[0] > middle[2].saturating_add(40),
            "the cube is red: {middle:?}"
        );
        assert_ne!(middle, corner, "the cube is not the background");
    }

    /// **A game's sounds go with its drawn frame**: the stage a `SimpleApp` window draws with
    /// (`RenderWorld`) starts a sound the game placed in the world, the game calling nothing.
    #[cfg(feature = "audio")]
    #[test]
    fn a_drawn_frame_plays_the_sounds_placed_in_the_world() {
        use crate::audio::{AudioManager, AudioSource};
        let _gpu = crate::test_gpu::gpu_lock();
        let Ok(mut run) = GpuFrames::new(32, 32, |scene, state| {
            scene.spawn_camera(state, Vec3::new(0.0, 1.5, 5.0), Vec3::ZERO);
            let (mut audio, _mix) = AudioManager::offline(2, 44_100);
            audio.load_samples("hum", &[0.5; 4410], 44_100);
            scene.world.insert_resource(audio);
            scene.world.spawn_bundle((
                Transform::new(Vec3::ZERO),
                AudioSource::new("hum").with_loop(true),
            ));
        }) else {
            return;
        };
        run.frame(1.0 / 60.0, |_, _, _, _| {});
        let started = run
            .world
            .query::<&AudioSource>()
            .iter()
            .all(|s| s.has_played && s._internal_sink_id.is_some());
        assert!(started, "the source was not started by the drawn frame");
    }

    /// **A renderer goes on to another scene as a new one would begin it**: after another scene, at
    /// another size and at its own, the same pixels after every frame — nothing of the last in the
    /// anti-aliasing's history, nor in where things were.
    #[test]
    fn a_second_scene_on_a_renderer_is_the_one_a_new_renderer_draws() {
        let _gpu = crate::test_gpu::gpu_lock();
        let cube = |scene: &mut SceneBuilder, state: &mut SimpleSceneState| {
            scene.spawn_camera(state, Vec3::new(0.0, 1.5, 5.0), Vec3::ZERO);
            scene.spawn_cube(Vec3::ZERO, 2.0, Vec3::new(0.9, 0.1, 0.1));
        };
        let two = |scene: &mut SceneBuilder, state: &mut SimpleSceneState| {
            scene.spawn_camera(state, Vec3::new(3.0, 0.5, 4.0), Vec3::ZERO);
            scene.spawn_cube(Vec3::new(1.0, 0.0, 0.0), 1.0, Vec3::new(0.1, 0.2, 0.9));
            scene.spawn_cube(Vec3::new(-1.0, 0.5, 0.0), 1.5, Vec3::new(0.1, 0.9, 0.2));
        };
        let draw = |run: &mut GpuFrames| -> Vec<Vec<u8>> {
            let mut frame = |_| {
                run.frame(1.0 / 60.0, |_, _, _, _| {});
                run.capture()
            };
            (0..5).map(&mut frame).collect()
        };
        let Ok(mut run) = GpuFrames::new(160, 90, cube) else {
            return;
        };
        let first = draw(&mut run);
        for (width, height) in [(200, 120), (160, 90)] {
            let mut other = GpuFrames::on_renderer(run.into_renderer(), width, height, two);
            assert_eq!(draw(&mut other)[0].len(), (width * height * 4) as usize);
            run = GpuFrames::on_renderer(other.into_renderer(), 160, 90, cube);
            for (k, (again, new)) in draw(&mut run).iter().zip(&first).enumerate() {
                let off = again.iter().zip(new).filter(|(a, b)| a != b).count();
                assert_eq!(off, 0, "frame {k} after one of {width}x{height}");
            }
        }
        // What the thread keeps on the graphics card goes with the run, not with the process: on Windows the
        // driver is stopped by then, and the program ended in an access violation.
        assert!(systems::render::kept_batches() > 0);
        drop(run);
        assert_eq!(systems::render::kept_batches(), 0);
    }
}

#[cfg(test)]
mod fly_camera_tests {
    //! The engine's own fly camera — the one every `SimpleApp` gets, and the one nothing had
    //! ever asserted on, because it lived inside an `set_update` closure that needs a window to
    //! reach. [`SimpleSceneState::fly_step`] is that closure's body, and this is what it does.

    use super::*;
    use crate::core::input::{GamepadAxis, GamepadId, MoveKeys};

    fn state() -> SimpleSceneState {
        SimpleSceneState {
            camera_speed: 10.0,
            camera_pitch: 0.0,
            camera_yaw: 0.0,
            camera_pos: Vec3::ZERO,
        }
    }

    /// The defect this camera did NOT have — pinned so it cannot acquire it. Four demos in this
    /// repository did, and each of them was one `if` away from this shape.
    #[test]
    fn a_diagonal_is_not_faster_than_a_straight_push() {
        let mut straight = state();
        let mut input = Input::new();
        input.on_key_pressed(MoveKeys::WASD.forward);
        straight.fly_step(&input, 1.0);

        let mut diagonal = state();
        input.on_key_pressed(MoveKeys::WASD.right);
        diagonal.fly_step(&input, 1.0);

        let (a, b) = (straight.camera_pos.length(), diagonal.camera_pos.length());
        assert!(
            (a - 10.0).abs() < 1e-4,
            "one key should travel speed × dt, got {a}"
        );
        assert!(
            (b - a).abs() < 1e-4,
            "the diagonal travelled {b} against {a} — the 41 % bug"
        );
    }

    /// What a pad buys: the amount, which a key cannot express. Half a tilt is a walk.
    #[test]
    fn the_left_stick_flies_the_camera_and_carries_its_amount() {
        let mut input = Input::new();
        let id = GamepadId::new(0);
        input.on_gamepad_connected(id, "test pad");
        input.on_gamepad_axis(id, GamepadAxis::LeftStickY, 1.0);

        let mut full = state();
        full.fly_step(&input, 1.0);
        assert!(
            full.camera_pos.length() > 9.0,
            "a full stick did not fly the camera: {:?}",
            full.camera_pos
        );

        // Past the 0.15 deadzone, well short of the rim.
        input.on_gamepad_axis(id, GamepadAxis::LeftStickY, 0.5);
        let mut half = state();
        half.fly_step(&input, 1.0);
        assert!(
            half.camera_pos.length() < full.camera_pos.length() * 0.8,
            "half a tilt must walk, not run: {} against {}",
            half.camera_pos.length(),
            full.camera_pos.length()
        );
        assert!(half.camera_pos.length() > 0.1, "…but it must move at all");
    }

    /// The vertical axis has no stick counterpart, so it stays on Q/E — and adding it must not
    /// let the total exceed full speed, nor re-normalise a half-tilted stick back up to it.
    #[test]
    fn the_vertical_axis_neither_exceeds_nor_inflates_the_speed() {
        let mut input = Input::new();
        input.on_key_pressed(MoveKeys::WASD.forward);
        input.on_key_pressed(crate::winit::keyboard::KeyCode::KeyE as u32);
        let mut keys = state();
        keys.fly_step(&input, 1.0);
        assert!(
            (keys.camera_pos.length() - 10.0).abs() < 1e-4,
            "forward + up should still be one speed, got {}",
            keys.camera_pos.length()
        );

        let mut input = Input::new();
        let id = GamepadId::new(0);
        input.on_gamepad_connected(id, "test pad");
        input.on_gamepad_axis(id, GamepadAxis::LeftStickY, 0.5);
        let mut stick = state();
        stick.fly_step(&input, 1.0);
        assert!(
            stick.camera_pos.length() < 9.0,
            "a half-tilted stick was normalised back up to full speed: {}",
            stick.camera_pos.length()
        );
    }

    /// The fly camera writes to the camera the frame renders from, and to no other.
    ///
    /// Before 2026-08-23 this loop had no filter, so a scene holding a second camera had its pose
    /// overwritten once per frame. Reverting the `id != target` guard turns this test red.
    #[test]
    fn the_fly_camera_writes_only_to_the_rendered_camera() {
        use crate::core::World;
        use crate::renderer::components::Camera;

        let mut world = World::new();

        // The scene's camera: marked primary, so `active_camera` names it.
        let primary = world.spawn_bundle((
            Transform::new(Vec3::ZERO),
            Camera::new(1.0, 0.1, 100.0, true),
        ));
        // A second camera with a pose of its own that nothing should touch.
        let other_pose = Vec3::new(0.0, 7.0, 0.2);
        let other = world.spawn_bundle((
            Transform::new(other_pose).with_rotation(Camera::rotation_from(0.0, -1.15)),
            Camera::new(1.0, 0.1, 100.0, false),
        ));

        let mut state = SimpleSceneState {
            camera_speed: 15.0,
            camera_pitch: 0.25,
            camera_yaw: 0.5,
            camera_pos: Vec3::new(3.0, 4.0, 5.0),
        };
        simple_scene_update(&mut world, &mut state, 1.0 / 60.0, &Input::new());

        let read = |entity: crate::core::Entity| {
            let q = world.query::<(Entity, &Transform, &Camera)>();
            q.iter()
                .find(|(id, ..)| (*id).id() == entity.id())
                .map(|(_, t, _)| (t.position, Camera::yaw_pitch_of(t.rotation).1))
                .expect("camera still present")
        };

        let (primary_pos, primary_pitch) = read(primary);
        assert_eq!(
            primary_pos, state.camera_pos,
            "the rendered camera must follow the fly state"
        );
        assert!(
            (primary_pitch - state.camera_pitch).abs() < 1e-5,
            "the rendered camera must take the fly pitch, got {primary_pitch}"
        );

        let (other_pos, other_pitch) = read(other);
        assert_eq!(
            other_pos, other_pose,
            "a second camera must keep its own position, got {other_pos:?}"
        );
        assert!(
            (other_pitch - (-1.15)).abs() < 1e-5,
            "a second camera must keep its own pitch, got {other_pitch}"
        );
    }

    #[test]
    fn nothing_held_does_not_move_the_camera() {
        let mut s = state();
        s.fly_step(&Input::new(), 1.0);
        assert_eq!(s.camera_pos, Vec3::ZERO);
    }

    #[test]
    fn the_right_mouse_button_is_what_looks_around() {
        let mut input = Input::new();
        input.on_mouse_delta(100.0, 0.0);

        let mut ignored = state();
        ignored.fly_step(&input, 1.0);
        assert_eq!(
            ignored.camera_yaw, 0.0,
            "a drag with no button must not turn the camera"
        );

        input.on_mouse_button_pressed(1);
        let mut looked = state();
        looked.fly_step(&input, 1.0);
        assert!(looked.camera_yaw != 0.0, "right-drag must turn the camera");
    }

    /// Pitch is clamped just short of vertical: at exactly ±90° the forward/right basis is
    /// degenerate and `right` comes out as a zero vector, which loses the camera's heading.
    #[test]
    fn pitch_cannot_reach_straight_up() {
        let mut input = Input::new();
        input.on_mouse_button_pressed(1);
        input.on_mouse_delta(0.0, -10_000.0);
        let mut s = state();
        s.fly_step(&input, 1.0);
        assert!(
            s.camera_pitch < PI / 2.0,
            "pitch reached {}",
            s.camera_pitch
        );
        assert!(s.camera_pitch > PI / 2.0 - 0.2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Scenes drawn without a window on several threads at once, each from nothing: what two pictures
    /// asked for together are. The Vulkan loader crashed on it while each had an instance of its own.
    #[test]
    #[ignore = "needs a GPU adapter"]
    fn frames_without_a_window_are_drawn_on_several_threads_at_once() {
        for _ in 0..3 {
            std::thread::scope(|scope| {
                let one = || {
                    let mut run = GpuFrames::on_any_adapter(32, 32, |_, _| {}).expect("an adapter");
                    run.frame(1.0 / 60.0, |_, _, _, _| {});
                };
                (0..4).for_each(|_| drop(scope.spawn(one)));
            });
        }
    }

    #[test]
    fn test_camera_settings_default() {
        let settings = CameraSettings::default();
        assert_eq!(settings.speed, 15.0);
        assert_eq!(settings.pitch, 0.0);
        assert_eq!(settings.yaw, 0.0);
        assert_eq!(settings.pos, Vec3::new(0.0, 2.0, 5.0));
        assert_eq!(settings.exposure, 1.0);
        assert_eq!(settings.bloom_intensity, 0.05);
    }

    #[test]
    fn test_lighting_settings_default() {
        let settings = LightingSettings::default();
        assert_eq!(settings.preset, 0);
        assert_eq!(settings.preset_2, 1);
        assert_eq!(settings.blend_t, 0.0);
        assert!(!settings.auto_cycle);
        assert_eq!(settings.rotation_speed, 1.0);
        assert_eq!(settings.direct_intensity, 4.0);
    }

    #[test]
    fn test_camera_state_transitions() {
        let mut state = CameraState::default();
        assert_eq!(state, CameraState::Manual);

        state = CameraState::Orbiting;
        assert_eq!(state, CameraState::Orbiting);

        state = CameraState::Stationary;
        assert_eq!(state, CameraState::Stationary);
    }

    #[test]
    fn test_editor_state_transitions() {
        let mut state = EditorState::default();
        assert_eq!(state, EditorState::PlayMode);

        state = EditorState::EditMode;
        assert_eq!(state, EditorState::EditMode);

        state = EditorState::Paused;
        assert_eq!(state, EditorState::Paused);
    }
}

#[cfg(all(test, feature = "physics"))]
mod headless_frames_tests {
    use super::*;

    #[test]
    fn a_frame_runs_the_hook_with_nothing_pressed_and_applies_what_it_queued() {
        let mut world = World::new();
        let doomed = world.spawn();
        let mut run = HeadlessFrames::new(world);
        let mut seen = None;
        run.frame(0.25, |world, _state, dt, input| {
            seen = Some((dt, input.move_axis()));
            world
                .get_resource::<crate::core::commands::CommandQueue>()
                .expect("every World has a command queue")
                .push(move |w: &mut World| w.despawn(doomed));
        });
        assert_eq!(seen, Some((0.25, (0.0, 0.0))));
        assert!(
            !run.world.is_alive(doomed),
            "the despawn the hook queued was left in the queue"
        );
        run.frame(0.5, |_, _, _, _| {});
        assert_eq!((run.frames, run.elapsed), (2, 0.75));
    }

    #[test]
    fn a_headless_world_gets_the_simple_scenes_defaults_but_keeps_its_own_physics() {
        let run = HeadlessFrames::new(World::new());
        let gravity = run
            .world
            .get_resource::<PhysicsWorld>()
            .map(|p| p.integrator.gravity);
        assert_eq!(gravity, Some(Vec3::new(0.0, -9.81, 0.0)));
        assert!(run
            .world
            .get_resource::<crate::renderer::Gizmos>()
            .is_some());

        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new().with_gravity(Vec3::new(0.0, -1.0, 0.0)));
        let run = HeadlessFrames::new(world);
        let gravity = run
            .world
            .get_resource::<PhysicsWorld>()
            .map(|p| p.integrator.gravity);
        assert_eq!(
            gravity,
            Some(Vec3::new(0.0, -1.0, 0.0)),
            "the game's own physics world was replaced"
        );
    }

    #[test]
    fn a_plugin_added_to_a_headless_run_runs_its_systems() {
        use crate::systems::lifetime::{DespawnAfter, LifetimePlugin};
        let mut world = World::new();
        let spark = world.spawn();
        world.add_component(spark, DespawnAfter::secs(0.05));
        let mut run = HeadlessFrames::new(world).add_plugin(LifetimePlugin);
        for _ in 0..10 {
            run.frame(1.0 / 60.0, |_, _, _, _| {});
        }
        assert!(
            !run.world.is_alive(spark),
            "a DespawnAfter outlived its time under the plugin"
        );
    }

    /// **A `PhysicsPlugin` on a simple scene steps physics once, not twice.** `simple_scene_update`
    /// — the hook `with_simple_scene` installs — stepped physics by the frame's time itself, so a game
    /// written with systems that also added `PhysicsPlugin` had its physics stepped by both: things
    /// fell twice as fast in the window, while its `--test` (which runs the plugin and not the hook)
    /// saw nothing wrong. A ball dropped for one second falls ½·g·t² ≈ 4.9 m either way: with the
    /// hook alone, with the plugin alone, and with both.
    /// **An event a plugin registers reaches its readers, once each.** A writer sends one a frame,
    /// a reader counts what it reads: after N frames it has read N − 1 (the last is still in flight)
    /// — never 0, which is what it read until 2026-11-17, when only the windowed app rotated event
    /// queues and only the ones its own `add_event` named; and never 2N, which a second rotation
    /// would not give either but would lose half.
    #[test]
    fn an_event_a_plugin_registers_reaches_its_readers_in_headless_frames() {
        use crate::core::event::{EventReader, EventWriter};
        use crate::core::system::{IntoSystemChain, Local, ResMut};
        struct Ping(u32);
        #[derive(Default)]
        struct Read(Vec<u32>);
        struct Game;
        impl crate::app::Plugin for Game {
            fn build(&self, app: &mut dyn crate::app::AppLike) {
                fn send(mut out: EventWriter<Ping>, mut n: Local<u32>) {
                    *n += 1;
                    out.send(Ping(*n));
                }
                fn read(pings: EventReader<Ping>, mut read: ResMut<Read>) {
                    read.0.extend(pings.iter().map(|p| p.0));
                }
                app.add_event::<Ping>()
                    .add_event::<Ping>()
                    .insert_resource(Read::default())
                    .add_systems(crate::core::system::Update, (send, read).chain());
            }
        }
        let mut run = HeadlessFrames::new(World::new()).add_plugin(Game);
        for _ in 0..5 {
            run.frame(1.0 / 60.0, |_, _, _, _| {});
        }
        assert_eq!(run.world.get_resource::<Read>().unwrap().0, [1, 2, 3, 4]);
    }

    #[test]
    fn a_physics_plugin_on_a_simple_scene_steps_physics_once() {
        use crate::physics::{Collider, RigidBody, Velocity};
        let fallen = |plugin: bool, hook: bool| {
            let mut world = World::new();
            let ball = world.spawn_bundle((
                Transform::new(Vec3::new(0.0, 100.0, 0.0)),
                RigidBody::new(1.0, true),
                Velocity::default(),
                Collider::sphere(0.2),
            ));
            let mut run = HeadlessFrames::new(world);
            if plugin {
                run = run.add_plugin(crate::plugins::PhysicsPlugin::default());
            }
            for _ in 0..60 {
                if hook {
                    run.frame(1.0 / 60.0, simple_scene_update);
                } else {
                    run.frame(1.0 / 60.0, |_, _, _, _| {});
                }
            }
            100.0
                - run
                    .world
                    .get::<Transform>(ball)
                    .map_or(100.0, |t| t.position.y)
        };
        let (hook, plugin, both) = (fallen(false, true), fallen(true, false), fallen(true, true));
        for (name, d) in [
            ("the hook alone", hook),
            ("the plugin alone", plugin),
            ("both", both),
        ] {
            assert!(
                (d - 4.9).abs() < 0.4,
                "{name}: the ball fell {d:.2} m in a second, not 4.9"
            );
        }
    }

    #[test]
    fn systems_that_read_input_and_time_find_them() {
        let mut run = HeadlessFrames::new(World::new());
        run.frame(0.25, |world, _, _, _| {
            assert!(
                world.get_resource::<Input>().is_some(),
                "no Input resource for systems"
            );
        });
        let time = run
            .world
            .get_resource::<crate::core::time::Time>()
            .map(|t| t.elapsed());
        assert!(
            time.is_some_and(|t| t > 0.0),
            "the clock did not move: {time:?}"
        );
    }

    #[test]
    fn a_screen_fade_finishes_without_drawing() {
        use crate::renderer::screen_fade::ScreenFade;
        let mut world = World::new();
        let mut fade = ScreenFade::default();
        fade.fade_out(0.2);
        world.insert_resource(fade);
        let mut run = HeadlessFrames::new(world);
        for _ in 0..30 {
            run.frame(1.0 / 60.0, |_, _, _, _| {});
        }
        assert!(
            run.world
                .get_resource::<ScreenFade>()
                .is_some_and(|f| f.is_opaque()),
            "a 0.2 s fade had not gone dark in 0.5 s"
        );
    }

    /// A skeletal state machine with no skeleton — every one, headless — runs on the frame clock:
    /// a trigger plays its clip once and the exit-time rule brings the loop back. Until 2026-12-20 the
    /// only thing that moved a machine was the driver that poses a skeleton, so here it stood still
    /// and a game's animation-timed logic (a roll over when its clip is) could not be tested.
    #[test]
    fn a_state_machine_without_a_skeleton_runs_on_the_frame_clock() {
        use crate::renderer::components::{
            AnimationClip, AnimationState, AnimationStateMachine, AnimationTransition,
        };
        let clip = |name: &str, duration: f32| AnimationClip {
            name: name.into(),
            duration,
            translations: vec![],
            rotations: vec![],
            scales: vec![],
            markers: Vec::new(),
        };
        let rule = |from: &str, to: &str, trigger: Option<&str>| AnimationTransition {
            from: from.into(),
            to: to.into(),
            blend_duration: 0.1,
            trigger: trigger.map(Into::into),
            has_exit_time: trigger.is_none(),
        };
        let machine = AnimationStateMachine::new(
            "ground",
            std::sync::Arc::from(vec![clip("Idle", 2.0), clip("Roll", 0.7)]),
            vec![
                AnimationState::clip("ground", 0),
                AnimationState::clip("roll", 1).once(),
            ],
            vec![
                rule("*", "roll", Some("roll")),
                rule("roll", "ground", None),
            ],
        );
        let mut world = World::new();
        let body = world.spawn_bundle((machine,));
        let mut run = HeadlessFrames::new(world);
        let state = |run: &HeadlessFrames| {
            let machines = run.world.query::<&AnimationStateMachine>();
            let m = machines.get(body).expect("the machine");
            (m.current_state.clone(), m.current_time)
        };
        for _ in 0..30 {
            run.frame(1.0 / 60.0, |_, _, _, _| {});
        }
        let (name, time) = state(&run);
        assert_eq!(name, "ground");
        assert!(
            (time - 0.5).abs() < 0.02,
            "half a second of idle, got {time}"
        );

        run.frame(1.0 / 60.0, |world, _, _, _| {
            let mut machines = world.query_mut::<&mut AnimationStateMachine>();
            machines.get_mut(body).expect("the machine").trigger("roll");
        });
        let mut rolled = false;
        for _ in 0..90 {
            run.frame(1.0 / 60.0, |_, _, _, _| {});
            rolled |= state(&run).0 == "roll";
        }
        assert!(rolled, "the trigger never took the machine into the roll");
        assert_eq!(
            state(&run).0,
            "ground",
            "the roll's end never brought the ground back"
        );
    }

    #[test]
    fn a_key_pressed_before_a_frame_is_just_pressed_on_that_frame_only() {
        let mut run = HeadlessFrames::new(World::new());
        let w = crate::prelude::KeyCode::KeyW as u32;
        run.input.on_key_pressed(w);
        let mut seen = Vec::new();
        for _ in 0..3 {
            run.frame(1.0 / 60.0, |_, _, _, input| {
                seen.push((input.is_key_just_pressed(w), input.is_key_pressed(w)))
            });
        }
        assert_eq!(seen, [(true, true), (false, true), (false, true)]);
    }

    /// **A sprite sheet plays in a frame that is not drawn.** A four-frame run at ten frames a
    /// second, played once: half a second of headless frames later it shows its last frame and
    /// says it has finished. The draw alone used to advance it, so here it stood on its first
    /// frame, and a game waiting on `finished` — an explosion to remove, a blow to land — waited
    /// for good in its headless test.
    #[cfg(feature = "render")]
    #[test]
    fn a_sprite_animation_plays_in_headless_frames() {
        use crate::renderer::components::SpriteAnimation;
        let mut world = World::new();
        let once = world.spawn_bundle((SpriteAnimation::new(4, 1, 0, 3, 10.0).once(),));
        let looping = world.spawn_bundle((SpriteAnimation::new(4, 1, 0, 3, 10.0),));
        let mut run = HeadlessFrames::new(world);
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..30 {
            run.frame(1.0 / 60.0, |_, _, _, _| {});
            let animations = run.world.query::<&SpriteAnimation>();
            seen.insert(animations.get(looping).expect("the animation").frame());
        }
        let animations = run.world.query::<&SpriteAnimation>();
        let once = animations.get(once).expect("the animation");
        assert!(
            once.finished() && once.frame() == 3,
            "after half a second a 0.4 s run shows frame {} and has {}finished",
            once.frame(),
            if once.finished() { "" } else { "not " }
        );
        assert_eq!(
            seen.into_iter().collect::<Vec<_>>(),
            [0, 1, 2, 3],
            "the frames a looping run showed in half a second"
        );
    }

    #[test]
    fn the_headless_font_is_a_real_font() {
        let font = HeadlessFrames::font();
        let mut world = World::new();
        let id = world.spawn_bundle((crate::renderer::components::Text::pinned(
            "puan 3",
            font,
            22.0,
            crate::renderer::components::TextAnchor::TopLeft,
            crate::math::Vec2::ZERO,
        ),));
        assert!(set_text(&mut world, id, "puan 4"));
    }

    #[test]
    fn the_default_scene_state_is_where_with_simple_scene_starts() {
        let s = SimpleSceneState::default();
        assert_eq!(
            (s.camera_speed, s.camera_pos),
            (15.0, Vec3::new(0.0, 2.0, 5.0))
        );
    }
}
