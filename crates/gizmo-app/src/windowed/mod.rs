#[cfg(feature = "egui")]
use crate::dev_console;
#[cfg(feature = "egui")]
use crate::egui_ctx::EguiContext;
use gizmo_core::system::Schedule;
use gizmo_core::world::World;
use gizmo_renderer::renderer::Renderer;
use gizmo_renderer::RenderContext;
use std::sync::Arc;
use winit::{
    application::ApplicationHandler,
    event::{DeviceEvent, DeviceId, Event, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{WindowAttributes, WindowId},
};

// setup_panic_hook ve Plugin lib.rs ve plugin.rs'ye taşındı.

// Frame timing clock: `std::time::Instant` panics on wasm32-unknown-unknown,
// so the browser build swaps in `web_time::Instant` (same API, backed by
// `performance.now()`). Native stays on `std` — zero behavior change.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use std::time::Instant as FrameInstant;
#[cfg(target_arch = "wasm32")]
pub(crate) use web_time::Instant as FrameInstant;

/// WASM: the hand-over state of the async GPU init started inside `resumed`.
/// In the single-threaded web environment `Rc<RefCell<…>>` is enough; the `spawn_local` future
/// drops the renderer into the slot and wakes the event loop with `request_redraw`.
#[cfg(target_arch = "wasm32")]
struct PendingWebInit {
    window: Arc<winit::window::Window>,
    renderer_slot: std::rc::Rc<std::cell::RefCell<Option<Renderer>>>,
}

/// Native: the renderer's pipelines being built on a thread of their own, while the event loop goes
/// on answering the system. On Android the system waits on that loop for every turn of the app's life
/// — a pause, the screen going off, the focus leaving — and the build takes an Adreno 618 some fifteen
/// seconds: built inside `resumed`, a screen turned off in those seconds left the system's input
/// waiting more than eight, and it killed the app (`Input dispatching timed out … FocusEvent`), or
/// the app came back with nothing on the screen. The window's half — the instance, the surface —
/// stays here, where the window's life is heard (`Renderer::start`, `RendererStart::split`).
#[cfg(not(target_arch = "wasm32"))]
struct PendingInit {
    window: Arc<winit::window::Window>,
    instance: wgpu::Instance,
    /// `None` once the window has gone (`suspended`): the surface must not outlive it.
    surface: Option<wgpu::Surface<'static>>,
    /// Whether the app has a window on the screen now: `resumed` and `suspended` while it is built.
    on_screen: bool,
    built: std::sync::mpsc::Receiver<Renderer>,
    builder: Option<std::thread::JoinHandle<()>>,
}

/// Plugin that registers the default renderer asset collections (`Assets<Mesh>` and
/// `Assets<Material>`) and an [`AssetManager`](gizmo_renderer::asset::AssetManager) into the
/// [`App`]'s world.
///
/// Added automatically by [`App::new`].
///
/// **The `AssetManager` is what the loop's asset loader loads with**, every frame: geometry made in
/// code (`MeshData`), `MeshSource`s and `MaterialSource`s. The loop ran the loader only when the
/// game had put one in the world, so a game that had not — a plain `App`, unlike `with_simple_scene`
/// — and spawned `MeshData` drew nothing and was not told. A game's own replaces this one (its
/// setup inserting the manager it loaded its textures with is the usual shape).
#[derive(Debug, Clone, Copy, Default)]
pub struct AssetPlugin;

impl super::Plugin for AssetPlugin {
    fn build(&self, app: &mut dyn super::AppLike) {
        let app = app.parts_mut();
        app.world
            .insert_resource(gizmo_core::asset::Assets::<gizmo_renderer::components::Mesh>::new());
        app.world.insert_resource(gizmo_core::asset::Assets::<
            gizmo_renderer::components::Material,
        >::new());
        if app
            .world
            .get_resource::<gizmo_renderer::asset::AssetManager>()
            .is_none()
        {
            app.world
                .insert_resource(gizmo_renderer::asset::AssetManager::new());
        }
        tracing::info!(
            "[AssetPlugin] Assets<Mesh> + Assets<Material> + AssetManager kaynakları eklendi"
        );
    }
}

/// The windowed application builder and runtime.
///
/// `App` owns the ECS [`World`] and [`Schedule`], collects user-provided
/// lifecycle hooks (setup, update, render, input, UI) through its builder
/// methods, and finally drives the main event/render loop in [`App::run`].
///
/// Typical usage chains the builder methods and ends with [`App::run`]:
/// the conventional order is `new` -> `set_setup` -> `set_update` ->
/// (`set_render` / `set_simple_render` / `set_ui`) -> `run`. The render hooks
/// require the `render` feature; the `set_ui` overlay hook requires the `egui`
/// feature (also pulled in by `editor`).
///
/// This windowed variant is exported when the `window` feature is enabled.
/// With the feature disabled, a different, headless `App` type is exported
/// from the `headless` module instead.
pub struct App<State: 'static = ()> {
    /// The ECS world holding all entities, components and resources.
    pub world: World,
    /// The system schedule executed every (fixed) simulation step — `0..N` times per
    /// rendered frame, always with the same `dt`. Physics and anything that must be
    /// frame-rate independent or deterministic belongs here.
    pub schedule: Schedule,
    /// The system schedule executed **exactly once** per rendered frame, with the real
    /// frame `dt`. Gameplay, cameras, UI and anything reading input edges belongs here.
    ///
    /// Before 0.10 there was only `schedule`, and because it runs only inside the fixed
    /// loop, a system registered on it observed nothing at all on frames where the
    /// accumulator had not filled — which, with vsync off, is most of them. See
    /// [`crate::frame`] for the full story.
    pub update_schedule: Schedule,
    window_title: String,
    window_size: (u32, u32),

    setup_fn: Option<Box<dyn FnOnce(&mut World, &mut Renderer) -> State + 'static>>,
    /// The per-frame game hooks, in the order they were installed.
    ///
    /// A `Vec` rather than an `Option` so that
    /// [`add_update_hook`](App::add_update_hook) can add one without destroying what is
    /// already there. [`set_update`](App::set_update) still clears the list first, which
    /// is what makes its documented "the last caller wins" true.
    update_fns: Vec<Box<dyn FnMut(&mut World, &mut State, f32, &gizmo_core::input::Input)>>, // dt, input
    /// How the frame is drawn — see [`RenderHook`].
    render: RenderHook<State>,
    input_fn: Option<Box<dyn FnMut(&mut World, &mut State, &winit::event::Event<()>) -> bool>>, // Input handler
    #[cfg(feature = "egui")]
    ui_fn: Option<Box<dyn FnMut(&mut World, &mut State, &egui::Context)>>, // Overlay UI handler
    /// Current keyboard/mouse/gamepad input state, updated from window and device events.
    pub input: gizmo_core::input::Input,
    /// Reads physical controllers into `input`, once per frame.
    ///
    /// Created lazily at the first frame rather than in `App::new`: constructing it enumerates
    /// the system's input devices, and an `App` that is built and never run — every test that
    /// checks a builder method — should not touch `/dev/input` to do it.
    #[cfg(feature = "gamepad")]
    gamepad_backend: Option<crate::gamepad::GamepadBackend>,
    initial_scene: Option<String>,
    window_icon: Option<&'static [u8]>,
    app_id: Option<&'static str>,
    /// What keys write, where they are to be that and not their places.
    by_letter: Option<keys::ByLetter>,
    /// When `true`, per-frame input is recorded and saved on exit.
    pub record_mode: bool,
    /// Optional path to an input recording to replay instead of live input.
    pub playback_file: Option<String>,
    record_data: Option<gizmo_core::input::PlaybackData>,
    playback_data: Option<gizmo_core::input::PlaybackData>,
    playback_frame_index: usize,
    runner: Option<Box<dyn FnOnce(App<State>)>>,
    embedded_assets: std::collections::HashMap<String, std::borrow::Cow<'static, [u8]>>,

    // ── winit 0.30 `ApplicationHandler` runtime state ──
    // The window + GPU/editor/user-state are created lazily in `resumed` (the
    // window is only available from `&ActiveEventLoop` there), then driven by the
    // `window_event`/`about_to_wait`/`device_event` handlers. All `None`/default
    // until the first `resumed`.
    window_attributes: Option<WindowAttributes>,
    window: Option<Arc<winit::window::Window>>,
    /// The draw's side — the renderer, the overlay painter, the render stage — once the window
    /// exists, and where its draws run. **The renderer is not a resource of the game world**: it
    /// belongs to the frame's draw, and the game side reaches the GPU only through the `GpuContext`
    /// resource, which creates and never writes what the draw reads.
    gpu: Option<FramePipeline<DrawSide>>,
    /// What [`with_render_thread`](App::with_render_thread) asked for; `None` is the default — a
    /// render stage draws on a render thread. See `stage::draws_on_a_render_thread`.
    render_thread: Option<bool>,
    /// When the next frame's update starts, with a render thread — see `pacing`.
    pacing: pacing::FramePacing,
    /// When the last frame was handed to the render thread.
    handed_at: Option<FrameInstant>,
    /// When the last frame's handling ended.
    frame_ended_at: Option<FrameInstant>,
    /// The pacing delay's end: the next frame is not requested before it.
    next_frame_at: Option<FrameInstant>,
    /// Whether frames are played without being drawn (`unseen`).
    unseen: unseen::Unseen,
    /// When a frame was asked for and has not come: a minimized window may get none.
    asked_at: Option<FrameInstant>,
    /// A resize that came while the draw waited for the display.
    resized: Option<winit::dpi::PhysicalSize<u32>>,
    /// The stage's part of a frame that is not drawn ([`RenderStage::undrawn`]).
    undrawn: fn(&mut World),
    /// And of one that is, while the last is being drawn ([`RenderStage::ahead`]).
    ahead: fn(&mut World),
    /// The overlay UI's textures of the frames that were not drawn: it hands each over once.
    #[cfg(feature = "egui")]
    kept_textures: egui::TexturesDelta,
    /// The cursor last applied to `window` — see `apply_cursor`; `None` applies the next one
    /// whatever it is (the pointer came back into the window, where `egui_winit` re-sets its own).
    applied_cursor: Option<AppliedCursor>,
    /// The game's cursor images as the platform's cursors, made the first time each is shown.
    custom_cursors:
        std::collections::HashMap<gizmo_core::window::CursorImageId, winit::window::CustomCursor>,
    /// The window mode last applied — see `apply_window_mode`; `None` applies the next one whatever
    /// it is (Android, where the system can bring the bars back behind the app's back).
    applied_mode: Option<gizmo_core::window::WindowMode>,
    #[cfg(feature = "egui")]
    editor: Option<EguiContext>,
    app_state: Option<State>,
    /// WASM: `resumed` cannot block — `Renderer::new` (async WebGPU init)
    /// runs in `spawn_local`, and its result is handed over to `finish_initialize`
    /// through this slot on the first wake-up.
    #[cfg(target_arch = "wasm32")]
    pending_web_init: Option<PendingWebInit>,
    /// Native: the renderer being built off the event loop's thread (`PendingInit`).
    #[cfg(not(target_arch = "wasm32"))]
    pending_init: Option<PendingInit>,
    last_frame_time: Option<FrameInstant>,
    light_time: f32,
    /// Set by `resumed` when lazy initialization (renderer build / setup hook)
    /// fails, so `run` can propagate the `AppError` instead of returning `Ok(())`
    /// after the event loop exits (`resumed` itself returns `()`).
    init_error: Option<crate::AppError>,
}

impl<State: 'static> std::fmt::Debug for App<State> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut ds = f.debug_struct("App");
        ds.field("window_title", &self.window_title)
            .field("window_size", &self.window_size)
            .field("setup_fn", &self.setup_fn.as_ref().map(|_| "<closure>"))
            .field(
                "update_fns",
                &format!("<{} closures>", self.update_fns.len()),
            )
            .field("render", &self.render.name())
            .field("input_fn", &self.input_fn.as_ref().map(|_| "<closure>"));
        #[cfg(feature = "egui")]
        ds.field("ui_fn", &self.ui_fn.as_ref().map(|_| "<closure>"));
        ds.field("event_queues", &self.world.event_queue_count())
            .field("initial_scene", &self.initial_scene)
            .field("window_icon", &self.window_icon.map(|b| b.len()))
            .field("app_id", &self.app_id)
            .field("record_mode", &self.record_mode)
            .field("playback_file", &self.playback_file)
            .field("playback_frame_index", &self.playback_frame_index)
            .field("runner", &self.runner.as_ref().map(|_| "<closure>"))
            .field("embedded_assets", &self.embedded_assets.keys())
            .finish_non_exhaustive()
    }
}

#[cfg(all(target_os = "android", feature = "gamepad"))]
mod android_input;
mod builder;
mod event;
mod keys;
mod lifecycle;
mod pacing;
mod pipeline;
mod stage;
mod unseen;

use pipeline::FramePipeline;
pub use stage::{ConditionalSend, RenderStage};
use stage::{DrawSide, RenderHook};

impl<State: 'static> App<State> {
    /// The renderer, back from a draw in flight if there is one — for a window event that changes
    /// what the next frame draws to (a resize, the surface going or coming back).
    fn renderer_mut(&mut self) -> Option<&mut Renderer> {
        self.gpu.as_mut().map(|gpu| &mut gpu.sync().renderer)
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

/// What `App::apply_cursor` last set on the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AppliedCursor {
    grab: gizmo_core::window::CursorGrab,
    visible: bool,
    look: CursorLook,
}

/// What the cursor looks like: the game's (or its UI's) shape, or the overlay UI's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum CursorLook {
    Shape(gizmo_core::window::CursorShape),
    /// egui's icon, while the pointer is over egui.
    #[cfg(feature = "egui")]
    Egui(egui::CursorIcon),
    /// egui's own cursor image, which `egui_winit` applies.
    #[cfg(feature = "egui")]
    EguiImage,
}

impl AppliedCursor {
    /// A new window's cursor: free, visible, the arrow.
    pub(crate) fn initial() -> Self {
        Self {
            grab: gizmo_core::window::CursorGrab::None,
            visible: true,
            look: CursorLook::Shape(gizmo_core::window::CursorShape::Default),
        }
    }
}

/// A named shape as the window's icon.
pub(crate) fn winit_icon(shape: gizmo_core::window::CursorShape) -> winit::window::CursorIcon {
    use gizmo_core::window::CursorShape as S;
    use winit::window::CursorIcon as W;
    match shape {
        S::Pointer => W::Pointer,
        S::Crosshair => W::Crosshair,
        S::Text => W::Text,
        S::Move => W::Move,
        S::Grab => W::Grab,
        S::Grabbing => W::Grabbing,
        S::NotAllowed => W::NotAllowed,
        S::Progress => W::Progress,
        S::Wait => W::Wait,
        S::Help => W::Help,
        S::EwResize => W::EwResize,
        S::NsResize => W::NsResize,
        // (a custom image is made into a cursor by the app; the arrow where it cannot be)
        _ => W::Default,
    }
}
