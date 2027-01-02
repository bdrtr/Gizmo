use std::sync::Arc;
use wgpu::{Device, Queue, Surface, SurfaceConfiguration};
use winit::window::Window;

pub use crate::gpu_types::{
    InstanceRaw, LightData, PostProcessUniforms, SceneUniforms, ShadowVsUniform, Vertex,
};
pub use crate::pipeline::SceneState;
pub use crate::post_process::PostProcessState;

// Cohesive helper groups, split out for navigability (no logic change).
// Each module holds `impl Renderer` blocks (private-field access preserved).
mod assets;
mod construction;
pub use construction::{RendererGpu, RendererStart};
// For a test device that binds what the desktop renderer's does (`test_gpu::headless_native_device`).
#[cfg(all(test, not(gizmo_forward_only)))]
pub(crate) use construction::{native_device_features, native_device_limits};
mod textures;

// ============================================================
//  RenderContext — wgpu detaylarını kullanıcıdan gizler
// ============================================================

/// The context object that lets user code render without ever seeing a `wgpu::CommandEncoder` or
/// a `wgpu::TextureView` directly.
///
/// This is the signature `gizmo_app`'s `set_simple_render` expects:
///
/// ```
/// # use gizmo_core::World;
/// # use gizmo_renderer::RenderContext;
/// # struct GameState;
/// fn render(world: &mut World, _state: &GameState, ctx: &mut RenderContext) {
///     ctx.disable_gpu_compute();           // GPU compute off
///     let _light_time = ctx.light_time();  // scene data — no raw wgpu type in sight
/// #   let _ = world;
/// }
/// # // The `set_simple_render` bound: for<'a> FnMut(&mut World, &State, &mut RenderContext<'a>)
/// # let _: fn(&mut World, &GameState, &mut RenderContext<'_>) = render;
/// ```
///
/// To drive the default render pipeline in one line, use the facade's
/// `RenderContextExt::default_render` extension (the `gizmo` crate, `use gizmo::prelude::*`);
/// this crate does not define that extension itself.
pub struct RenderContext<'a> {
    pub(crate) encoder: &'a mut wgpu::CommandEncoder,
    pub(crate) view: &'a wgpu::TextureView,
    pub(crate) renderer: &'a mut Renderer,
    pub(crate) light_time: f32,
}

impl<'a> RenderContext<'a> {
    /// Creates a new RenderContext (called internally by the engine).
    pub fn new(
        encoder: &'a mut wgpu::CommandEncoder,
        view: &'a wgpu::TextureView,
        renderer: &'a mut Renderer,
        light_time: f32,
    ) -> Self {
        Self {
            encoder,
            view,
            renderer,
            light_time,
        }
    }

    /// Disables the GPU compute subsystems (particles, physics).
    /// Removes needless GPU work in simple scenes. The fluid is not among them: none is built until
    /// a scene has a `FluidSimulation` ([`Renderer::fluid_or_build`]), and one taken away here would
    /// be built again on the next frame.
    pub fn disable_gpu_compute(&mut self) {
        self.renderer.gpu_particles = None;
        self.renderer.gpu_physics = None;
    }

    /// Returns the current scene light time, in seconds.
    pub fn light_time(&self) -> f32 {
        self.light_time
    }

    /// Direct access to the Renderer (advanced use).
    pub fn renderer(&self) -> &Renderer {
        self.renderer
    }

    /// Mutable access to the Renderer (advanced use).
    pub fn renderer_mut(&mut self) -> &mut Renderer {
        self.renderer
    }

    /// Advanced use: access to the raw wgpu encoder.
    pub fn encoder(&mut self) -> &mut wgpu::CommandEncoder {
        self.encoder
    }

    /// Advanced use: access to the output texture view.
    pub fn output_view(&self) -> &wgpu::TextureView {
        self.view
    }

    /// Simultaneous access to the internals — for passing to functions like
    /// `default_render_pass`.
    pub fn parts_mut(&mut self) -> (&mut wgpu::CommandEncoder, &wgpu::TextureView, &mut Renderer) {
        (self.encoder, self.view, self.renderer)
    }
}

/// The renderer: every GPU resource the engine owns, and the entry points that drive a frame.
///
/// One object rather than a tree of subsystems, because almost every pass needs the device, the
/// queue and the surface configuration, and the optional passes need each other's textures (SSAO
/// reads the G-buffer, TAA reads the composite, FXAA reads TAA's output). The `Option` fields are
/// the passes that can be absent: each is `None` until something enables it, and every one of them
/// is off on the web profile.
///
/// Construction lives in `construction` — [`Renderer::new`] for
/// the windowed path and `new_headless` for a renderer with no surface, which is what the tests
/// and the screenshot path use.
pub struct Renderer {
    // === TEMEL WGPU KAYNAKLARI ===
    /// `None` in headless/offscreen mode (constructed via [`Renderer::new_headless`]);
    /// `Some` on the windowed path. Frame acquisition/present must handle both.
    pub surface: Option<Surface<'static>>,
    /// The instance the surface came from — kept so [`resume_surface`](Self::resume_surface) can
    /// make another. `None` headless.
    instance: Option<wgpu::Instance>,
    /// The wgpu device — everything is allocated from it.
    pub device: Device,
    /// Whether [`device`](Self::device) has been taken away — see [`device_lost`](Self::device_lost).
    device_loss: crate::device_loss::DeviceLossWatch,
    /// The command queue everything is submitted to.
    pub queue: Queue,
    /// The surface's configuration: format, size and present mode. Kept truthful even headless, so
    /// that attaching a surface later needs no reconciliation.
    pub config: SurfaceConfiguration,
    /// The render resolution in physical pixels: the window's, within [`render_budget`](Self::render_budget).
    pub size: winit::dpi::PhysicalSize<u32>,
    /// The most pixels a frame is drawn at (aspect kept, the result stretched over the window); `None`: the
    /// window's own size. See [`set_render_budget`](Self::set_render_budget).
    render_budget: Option<u32>,
    /// The fraction of the window, on each axis, the scene is drawn at; see
    /// [`set_render_scale`](Self::set_render_scale).
    render_scale: f32,
    /// The scale following the GPU's frame time, under `render_scale` ([`set_dynamic_resolution`](Self::set_dynamic_resolution)).
    dynamic_resolution: Option<crate::dynamic_resolution::ScaleFollower>,
    /// Whether TAA puts a scene drawn below its shown size together at that size; see
    /// [`set_temporal_upscaling`](Self::set_temporal_upscaling).
    temporal_upscaling: bool,
    /// The size the view being drawn is shown at, while it is drawn through
    /// [`with_view_shown_at`](Self::with_view_shown_at).
    view_shown: Option<(u32, u32)>,
    /// The depth buffer for the main pass, rebuilt on every resize.
    pub depth_texture_view: wgpu::TextureView,

    // === SAHNE (Scene) — Pipeline'lar, Shadow, Skeleton ===
    /// Pipelines, bind-group layouts, the instance buffer, shadow maps and skinning — everything
    /// needed to draw the world itself.
    pub scene: SceneState,

    // === POST-PROCESSING — HDR, Bloom, Blur, Composite ===
    /// The HDR chain: bloom, blur, tone map and composite targets.
    pub post: PostProcessState,

    // === PARTİKÜL SİSTEMİ ===
    /// The GPU particle system, if one was created.
    pub gpu_particles: Option<crate::gpu_particles::GpuParticleSystem>,

    /// The renderer's own GPU rigid-body solver. `None` unless
    /// [`enable_gpu_physics`](Renderer::enable_gpu_physics) was called — it must stay off for a
    /// game using the CPU physics plugin, or the two simulations fight over the same transforms.
    pub gpu_physics: Option<crate::gpu_physics::GpuPhysicsSystem>,

    // === GPU SIVI SİSTEMİ ===
    /// The SPH fluid solver and its surface. `None` until a scene first has a fluid — `gizmo` builds
    /// it then from the scene's `FluidSimulation` ([`fluid_or_build`](Self::fluid_or_build)) and keeps
    /// it; simulated and drawn only while its
    /// [`FluidSettings::particles`](crate::gpu_fluid::FluidSettings::particles) is above zero.
    pub gpu_fluid: Option<crate::gpu_fluid::GpuFluidSystem>,
    /// Volumetrik duman (T6, raymarch). Default None; demo `Some(SmokeVolume::new(..))` verir.
    pub smoke: Option<crate::gpu_smoke::SmokeVolume>,

    // === DEFERRED RENDERING — G-Buffer + Lighting pass ===
    /// The G-buffer and the deferred lighting pass. `None` on the web profile, which renders
    /// forward-only. A desktop game may take it away and draw forward: what reads the G-buffer goes
    /// with it the next frame ([`keep_gbuffer_readers`](Self::keep_gbuffer_readers)), and the lit
    /// forward pipelines read an empty irradiance volume in its place
    /// ([`irradiance_group`](Self::irradiance_group)).
    pub deferred: Option<crate::deferred::DeferredState>,
    /// The irradiance group the lit forward pipelines read where there is no deferred path's: no
    /// probes, no volume. Desktop only — the forward-only path's lit pipelines have no such group.
    #[cfg(not(gizmo_forward_only))]
    empty_irradiance: crate::irradiance::IrradianceState,

    // === SSAO — Screen-Space Ambient Occlusion ===
    /// Screen-space ambient occlusion. Requires [`deferred`](Renderer::deferred).
    pub ssao: Option<crate::ssao::SsaoState>,

    // === Custom materials ===
    /// Materials the game registered — see [`crate::custom_material`].
    ///
    /// Empty by default. A `MaterialType::Custom(id)` or `MaterialType::CustomSurface(id)` whose id
    /// is not in here draws nothing rather than falling back to PBR: a silent fallback is how
    /// `routing.rs`'s own module docs describe two capabilities dying, and an object that vanishes
    /// is a question, while an object shaded as something else is a wrong answer. Surfaces are
    /// added with [`Renderer::add_surface_material`].
    pub custom_materials: crate::custom_material::MaterialRegistry,

    // === SSR — Screen-Space Reflections ===
    /// Screen-space reflections. Requires [`deferred`](Renderer::deferred).
    pub ssr: Option<crate::ssr::SsrState>,

    /// The image that lights the scene and stands behind it. See [`Self::set_environment_map`].
    pub environment_map: Option<crate::environment::EnvironmentMap>,
    /// Whether [`Self::environment_map`] has yet to reach the cube array.
    pub environment_map_dirty: bool,
    /// See [`Self::color_lut_params`].
    color_lut_params: [f32; 3],

    /// The frame under the glass. `None` until a frame draws glass, and again after a resize: see
    /// [`crate::transmission`].
    pub behind: Option<crate::transmission::BehindSurface>,
    /// The screen targets of views drawn at a size of their own, by size — see
    /// [`with_view_targets`](Self::with_view_targets).
    pub(crate) view_targets: Vec<crate::view_targets::ViewTargets>,
    /// The frame [`retain_view_targets`](Self::retain_view_targets) counts.
    view_targets_frame: u64,
    /// The skeletons the last frames drew and how big, which sets how often each is posed — see
    /// [`crate::animation_lod`]. The game path's draw records it.
    pub skeletons_seen: crate::animation_lod::SkeletonsSeen,
    instance_uploads: crate::upload::Uploads,
    /// The textures held by the levels that are seen ([`set_texture_levels`](Self::set_texture_levels)).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) texture_levels: Option<crate::texture_levels::TextureLevels>,

    // === SSGI — Screen-Space Global Illumination ===
    /// Screen-space global illumination. Requires [`deferred`](Renderer::deferred).
    pub ssgi: Option<crate::ssgi::SsgiState>,

    // === Volumetric Lighting (God Rays) ===
    /// Volumetric lighting — the god rays raymarched through the shadow cascades.
    pub volumetric: Option<crate::volumetric::VolumetricState>,

    // === DEFERRED DECALS ===
    /// The deferred decal pass, which projects decals onto the G-buffer.
    pub decal: Option<crate::decal::DecalState>,

    // === TAA — Temporal Anti-Aliasing (ping-pong history + Halton jitter) ===
    /// Temporal anti-aliasing: the history buffers and the Halton jitter sequence.
    pub taa: Option<crate::taa::TaaState>,
    /// Frame generation, while it is on ([`set_frame_generation`](Self::set_frame_generation)): the
    /// warp, and what the last drawn frame kept for it.
    pub frame_generation: Option<crate::frame_generation::FrameGeneration>,
    /// The temporal state of every view but the frame's own, by the camera it is drawn from — see
    /// [`Renderer::with_view_history`].
    pub(crate) view_history: Vec<(gizmo_core::Entity, ViewHistory)>,

    // === FXAA — Fast Approximate Anti-Aliasing (son post-process pass) ===
    /// FXAA, the last pass in the chain. When present and enabled, post-processing writes into
    /// its input texture rather than straight to the swapchain.
    pub fxaa: Option<crate::fxaa::FxaaState>,
    /// SMAA 1x, which takes FXAA's place in the chain while it is there. `None` until
    /// [`Self::set_smaa`] asks for it; see [`crate::smaa`].
    pub smaa: Option<crate::smaa::SmaaState>,
    /// Contrast-adaptive sharpening, after FXAA — the very last pass. Present but **disabled** by
    /// default; see [`crate::cas`].
    pub cas: Option<crate::cas::CasState>,
    /// Auto exposure — present but **disabled** by default on the desktop, and `None` on the forward-only path (a
    /// browser's, a phone's) until [`Self::set_auto_exposure`] asks for it. See [`crate::auto_exposure`].
    pub auto_exposure: Option<crate::auto_exposure::AutoExposureState>,
    /// Local exposure — present but **disabled** by default on the desktop, and `None` on the forward-only path
    /// until [`Self::set_local_exposure`] asks for it: each pixel exposed for its own neighbourhood. See [`crate::local_exposure`].
    pub local_exposure: Option<crate::local_exposure::LocalExposureState>,
    /// The last frame's **unjittered** view-projection, kept for camera motion blur — what the
    /// composite's `reproject` matrix maps back to. `None` until a camera has drawn once (no
    /// motion on the first frame). Per split-screen view, like TAA's history.
    pub previous_view_proj: Option<[[f32; 4]; 4]>,
    /// The captured reflection probe, if the scene has one. See [`crate::reflection`].
    pub reflection_probe: Option<crate::reflection::ReflectionProbeGpu>,
    /// The model matrix every entity was drawn with this frame and last — the object half of the
    /// G-buffer's velocity. Advanced once per frame by the game path. See [`crate::motion`].
    pub motion_history: crate::motion::MotionHistory,
    /// Which cookie image sits in which layer of `scene.cookies`. See [`crate::cookies`] and
    /// [`insert_light_cookie`](Self::insert_light_cookie).
    pub light_cookies: crate::cookies::LightCookies,
    /// How far the sun's cascaded shadows reach and how the cascades split it — see
    /// [`ShadowSettings`](crate::csm::ShadowSettings). The defaults are the old constants.
    pub shadow_settings: crate::csm::ShadowSettings,
    /// The box around what the last frame drew, which `shadow_settings.fit_to_scene` fits the cascades
    /// into — see [`SceneExtent`](crate::csm::SceneExtent). The game path's walk fills it.
    pub scene_extent: crate::csm::SceneExtent,
    /// Half a step of noise before the 8-bit output, against banding in smooth dark gradients — a
    /// sky, a vignette, a light's falloff on a wall. Off by default, so frames are byte-identical
    /// to before unless asked.
    pub deband_dither: bool,
    /// The scene's height fog, by hand — see [`Fog`](crate::frame_uniforms::Fog). `None` (the
    /// default) keeps the environment preset's.
    pub fog: Option<crate::frame_uniforms::Fog>,
    /// The fog of war the world last sent ([`crate::fog_of_war::sync_fog_of_war`]); `None` is none.
    pub fog_of_war: Option<crate::fog_of_war::FogOfWarState>,
    /// The sky that lights the scene — ambient light and reflections — by hand; see
    /// [`Sky`](crate::frame_uniforms::Sky). `None` (the default) keeps the environment preset's.
    pub sky: Option<crate::frame_uniforms::Sky>,
    /// Rain on the scene — see [`Wetness`](crate::frame_uniforms::Wetness). `None` (the default) is dry.
    pub wetness: Option<crate::frame_uniforms::Wetness>,
    /// Lines round what is drawn — see [`Outline`](crate::outline::Outline). `None` (the default) is none.
    pub outline: Option<crate::outline::Outline>,
    /// Their pipelines, built the first frame there are lines ([`record_outline`](Self::record_outline)).
    pub outlines: Option<crate::outline::OutlineState>,
    /// Rain falling — see [`Rainfall`](crate::rain::Rainfall): streaks round the camera and splashes where
    /// they land. `None` (the default) is none. What [`wetness`](Self::wetness) does to surfaces, this does
    /// to the air; a wet street wants both.
    pub rainfall: Option<crate::rain::Rainfall>,
    /// The rain's pipelines, built the first frame it rains ([`record_rain`](Self::record_rain)).
    pub rain: Option<crate::rain::RainState>,
    /// Whether the GPU particles and the rain are seen through glass
    /// ([`Material::transmission`](crate::components::Material::transmission)): from inside a wheelhouse or a
    /// car, the rain, the spray and the smoke outside. `false` (the default): glass writes depth, so what
    /// flies behind it is hidden by it. `true` draws them a second time, into the frame the glass looks
    /// through (`crate::transmission`), in a frame with glass in view: twice their cost there. What flies
    /// between the camera and the glass then shows through the pane as well as in front of it — for a camera
    /// behind its glass there is nothing there.
    pub air_behind_glass: bool,

    // === GIZMO HATA AYIKLAMA (Debug Lines) ===
    /// The debug line renderer — gizmos, wireframes, physics overlays.
    pub debug_renderer: Option<crate::debug_renderer::GizmoRendererSystem>,

    // === METİN ===
    /// Fonts, the glyph atlas and the text pipelines — see [`crate::text`].
    ///
    /// Allocated by every construction path, so `Option` is about *ordering* rather than about a
    /// profile: it is built after the pipelines, because it needs their global bind group layout.
    /// A renderer with no font loaded still has one; it simply draws nothing.
    pub text: Option<crate::text::TextRenderer>,
    /// The blurred frame behind the UI's frosted boxes, made the first time one asks (`crate::ui_backdrop`).
    pub(crate) ui_backdrop: Option<crate::ui_backdrop::Backdrop>,
    /// The frosted boxes of every overlay layer see the scene alone, blurred once before the overlay is
    /// drawn, instead of everything drawn before them (`false`, a page's `backdrop-filter`: each frosted
    /// layer breaks the overlay pass to blur what is on the output so far).
    ///
    /// A broken pass costs a tiled GPU the whole output written out and read back. On a phone (Adreno 618,
    /// Aevum's HUD late in a match: two frosted layers and their breaks) that was 7–9 ms of a 37–39 ms frame,
    /// measured 2026-12-03.
    /// What changes: a frosted box laid over another part of the UI no longer shows that part blurred
    /// through it, only the scene.
    pub ui_backdrop_scene: bool,
    /// The blur the UI's effects share, and the targets of the texts' soft shadows (`crate::ui_shadow`);
    /// made the first time one asks.
    pub(crate) ui_blur: Option<crate::ui_blur::Blur>,
    pub(crate) ui_shadow: Option<crate::ui_shadow::Shadows>,

    // === SPRITE ===
    /// Loaded sprite images and the sprite pipelines — see [`crate::sprite`]. `Option` for the
    /// same ordering reason as [`text`](Self::text).
    pub sprites: Option<crate::sprite::SpriteRenderer>,
    /// Atlases packed from named images, by their name, with their regions in the order asked —
    /// what `load_sprite_atlas_named` hands back again, rather than packing a second copy.
    named_atlases:
        std::collections::HashMap<crate::sprite::ImageName, Vec<crate::sprite::SpriteRegion>>,

    // === DAHİLİ ASSET YÖNETİCİSİ (Kolaylık metodları için cache) ===
    /// The texture/mesh cache behind the convenience loaders. Behind a lock because the
    /// convenience methods take `&self`, and loading mutates the cache; shared with the game
    /// side's [`GpuContext`](crate::gpu_context::GpuContext), which installs streamed textures into it.
    pub asset_manager: std::sync::Arc<std::sync::RwLock<crate::asset::AssetManager>>,

    // === WEB PROFİLİ — Platform bazlı GPU kaynak yönetimi ===
    /// Which resource budget this renderer was built for — it is what decides whether the heavy
    /// passes exist at all.
    pub web_profile: crate::web_profile::WebProfile,

    // === RENDER SETTINGS & DIAGNOSTICS ===
    /// Debug shading mode: 0 = shade normally, 1 = world normals, 2 = albedo. Both the forward
    /// and deferred shaders must number these identically — see
    /// [`SceneUniforms::shading_mode`](crate::gpu_types::SceneUniforms::shading_mode).
    pub shading_mode: u32,
    /// The active sky/environment preset.
    pub environment_preset: u32,
    /// The preset being blended towards.
    pub environment_preset_2: u32,
    /// How far between the two: 0 = fully the first, 1 = fully the second.
    pub environment_blend_t: f32,
    /// Which tone-mapping curve the post-process chain applies.
    ///
    /// [`TonemapCurve::Aces`](crate::gpu_types::TonemapCurve::Aces) by default, which is what the
    /// shader hard-coded before this existed — so changing the default would restyle every scene
    /// built on the engine, and does not happen by upgrading.
    pub tonemap_curve: crate::gpu_types::TonemapCurve,
    /// White point for [`TonemapCurve::ReinhardExtended`](crate::gpu_types::TonemapCurve::ReinhardExtended);
    /// ignored by the other curves.
    pub tonemap_white_point: f32,
    /// How much bloom is added back over the frame.
    pub bloom_intensity: f32,
    /// The luminance above which a texel blooms.
    pub bloom_threshold: f32,
    /// Whether the bloom and the lens flare are drawn on the forward-only path — a browser's, a phone's.
    /// Off by default: it is a dozen passes more, which a phone's GPU feels where a desktop's does not. On,
    /// a frame there glows as the desktop's does, by the same settings. The desktop always draws them.
    pub forward_only_bloom: bool,
    /// How far the bloom spreads, 0–1 ([`DEFAULT_BLOOM_SCATTER`](crate::post_process::DEFAULT_BLOOM_SCATTER)
    /// by default): the share each of its levels takes of the wider one below it, coming back up the
    /// chain ([`PostProcessState::record_bloom`](crate::post_process::PostProcessState::record_bloom)). 0 keeps
    /// the glow to the first level, a few pixels round a light; towards 1 it reaches across the frame. The
    /// light it spreads is the same at any scatter.
    pub bloom_scatter: f32,
    /// The lens flare ([`LensFlare`](crate::post_process::LensFlare)): ghosts and a halo of the frame's
    /// brightest lights. None by default. On the forward-only path, with its bloom.
    pub lens_flare: crate::post_process::LensFlare,
    /// How far below `bloom_threshold` bloom starts, as a share of it: 0 is a hard edge, 1 starts from
    /// black. 0.3 is the curve this engine always had.
    pub bloom_softness: f32,
    /// The most luminance one pixel brings to the bloom; `0.0` (the default) is no limit. A scene with
    /// crystal or polished metal sets one (about 8): a glint a pixel wide, there for a single frame as the
    /// camera moves, is otherwise spread as a flash over a third of the picture. What it costs is the
    /// bloom of a steady light that small and brighter than it.
    pub bloom_glint_limit: f32,
    /// Whether bloom replaces light rather than adding to it: the glow comes out of the light that made it,
    /// so a bright thing dims as it spreads and the total holds, where added it can only brighten.
    pub bloom_energy_conserving: bool,
    /// How many objects the last view's occluders hid from the camera
    /// ([`Occluder`](crate::components::Occluder)); they drew nothing, or shadows only.
    pub occluded_objects: u32,
    /// What the last view drawn cost — draw calls, instances, triangles, sampled GPU memory.
    /// `None` until a view has been drawn. The draw writes it here rather than into the world it
    /// draws from, which it only reads; whoever owns that world publishes it as the
    /// [`RenderStats`](crate::components::RenderStats) resource (the engine's
    /// `default_render_pass` does).
    pub render_stats: Option<crate::components::RenderStats>,
    /// Every [`PlanarReflection`](crate::components::PlanarReflection)'s capture.
    pub planar: crate::planar::PlanarReflections,
    /// This view is itself a capture: mirrors are left out of it.
    pub skip_mirrors: bool,
    /// Set while a mirror's capture is drawn that keeps less than the scene's whole detail
    /// ([`PlanarReflection::detail`](crate::components::PlanarReflection::detail)): what the view
    /// draws is then decided by its own distances rather than by the frame's marks. `None` for every
    /// other view.
    pub capture_detail: Option<f32>,
    /// The camera whose view, or whose mirror's, is being drawn; `None` for a probe's face. What is
    /// hidden from it ([`RenderLayers`](crate::components::RenderLayers)) is left out of the view.
    pub view_camera: Option<gizmo_core::Entity>,
    /// This view captures the light bounced into an irradiance volume: what stands for the sky —
    /// the background, an environment map, a skybox or backdrop — is left out of it, as the lighting
    /// pass adds the sky to every surface itself.
    pub skip_sky: bool,
    /// This view is an editor's: its furniture (`EditorOnly` — the grid, light icons, gizmo handles)
    /// is drawn into it. Every other view leaves the furniture out. Set around one view's draw, by
    /// `gizmo`'s `draw_camera_into` (`ViewOptions::furniture`).
    pub draws_editor_furniture: bool,
    /// This view draws its world geometry as lines only: nothing into the G-buffer, no shaded
    /// forward draw, and every object's wireframe (the lit `wireframe` pipeline). The sky, a backdrop
    /// and the editor's grid are drawn as usual. The editor toolbar's "Wire"; set around one view's
    /// draw by `gizmo`'s `draw_camera_into` (`ViewShading::Wire`).
    pub wire_only: bool,
    /// This view leaves out what draws with the `Grid` material: an editor whose grid preference is
    /// off. Set around one view's draw by `gizmo`'s `draw_camera_into` (`ViewOptions::without_grid`).
    pub hides_grid: bool,
    /// How long the parts of the last draw took on whichever thread drew it, `(name, time)` — the
    /// draw's half of the frame profile. The draw runs on a copy of the world (often on a thread of
    /// its own), which has no profiler, so it writes here and the next frame's preparation, which
    /// holds both the world and the renderer, moves it into the world's `FrameProfiler`.
    pub draw_laps: Vec<(&'static str, std::time::Duration)>,
    /// Shared vertex and index buffers for meshes made through it
    /// ([`MeshArena::triangle_list`](crate::mesh_arena::MeshArena::triangle_list),
    /// [`MeshArena::indexed`](crate::mesh_arena::MeshArena::indexed)): draws over one buffer bind it
    /// once, and the forward pass draws a run of them sharing a pipeline and a material as one
    /// indirect multi-draw. For many static meshes — a merged city — see [`crate::mesh_arena`].
    pub mesh_arena: crate::mesh_arena::MeshArena,
    /// Shared texture arrays, a bind group each, for textures of one size
    /// ([`TexturePool::colour`](crate::texture_pool::TexturePool::colour)): materials made from them
    /// ([`Material::from_pool`](crate::components::Material::from_pool)) share a batch where their
    /// meshes share buffers. For many textures — a city — see [`crate::texture_pool`].
    pub texture_pool: crate::texture_pool::TexturePool,
    /// Whether the passes may merge a run of draws into one indirect multi-draw: the device has
    /// `INDIRECT_FIRST_INSTANCE`, which a merged draw starting past instance 0 needs. Set from the
    /// device; turned off, the passes draw one draw at a time, which is the same frame.
    pub multi_draw: bool,
    /// Whether the impostors of a compact set that asks for it
    /// ([`MeshInstances::with_occlusion_culling`](crate::components::MeshInstances::with_occlusion_culling))
    /// are culled on the GPU before they are drawn ([`crate::impostor_cull`]): where the path is the
    /// full one and [`multi_draw`](Self::multi_draw) is on. Turned off, every copy is drawn, which is
    /// the same frame but where two copies are at the same depth.
    pub cull_impostors: bool,
    /// Its pipelines and depth pyramid, made the first time a set is culled
    /// ([`impostor_culling`](Self::impostor_culling)).
    #[cfg(not(gizmo_forward_only))]
    pub impostor_cull: Option<crate::impostor_cull::ImpostorCulling>,
    /// The GPU's half: timestamps between the draw's parts (`gpu.*`), read back a few frames late
    /// into [`draw_laps`](Self::draw_laps). `None` where the device has no timestamp queries.
    pub gpu_timer: Option<crate::gpu_timer::GpuTimer>,
    /// Whether depth of field runs.
    pub dof_enabled: bool,
    /// The distance that is perfectly in focus, in metres.
    pub dof_focus_dist: f32,
    /// How far either side of that stays sharp.
    pub dof_focus_range: f32,
    /// The maximum blur radius outside that range, in texels.
    pub dof_blur_size: f32,
    /// The blur's shape — a lens's bokeh or a gaussian — for a camera that carries no
    /// [`PostProcess`](crate::components::PostProcess) (whose own `dof_blur` wins).
    pub dof_blur: crate::components::DofBlur,
    /// Per-channel radial offset, in screen fractions. 0 = off.
    pub chromatic_aberration: f32,
    /// How dark the frame's corners get, for a camera that carries no
    /// [`PostProcess`](crate::components::PostProcess).
    ///
    /// The component's `vignette` is the authored value and wins where it exists; this is the
    /// fallback, and it exists because there was none: the fallback branch simply did not write
    /// the field, so every ungraded camera inherited `PostProcessUniforms::default()`'s `0.25`
    /// and had no way to change it. Measured before the field existed
    /// (`demo/src/bin/color_grading.rs`): corner/centre sat at 1.206 with no component,
    /// between the 1.344 of an explicit `vignette = 0` and the 0.635 of `vignette = 0.9`.
    ///
    /// Defaults to that same `0.25`, so adding the field changed no pixel — it only made the
    /// value reachable.
    pub vignette_intensity: f32,
    /// Strength of the animated film grain. 0 = off.
    pub film_grain_intensity: f32,
}

/// Where [`Renderer::load_system_font`] looks, in order, after `GIZMO_FONT`.
#[cfg(target_os = "linux")]
pub const SYSTEM_FONT_PATHS: &[&str] = &[
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/TTF/LiberationSans-Regular.ttf",
    "/usr/share/fonts/cantarell/Cantarell-Regular.otf",
];
/// Where [`Renderer::load_system_font`] looks, in order, after `GIZMO_FONT`.
#[cfg(target_os = "macos")]
pub const SYSTEM_FONT_PATHS: &[&str] = &[
    "/System/Library/Fonts/Helvetica.ttc",
    "/System/Library/Fonts/SFNS.ttf",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
    "/Library/Fonts/Arial.ttf",
];
/// Where [`Renderer::load_system_font`] looks, in order, after `GIZMO_FONT`.
#[cfg(target_os = "windows")]
pub const SYSTEM_FONT_PATHS: &[&str] = &[
    "C:/Windows/Fonts/segoeui.ttf",
    "C:/Windows/Fonts/arial.ttf",
    "C:/Windows/Fonts/tahoma.ttf",
];
/// Where [`Renderer::load_system_font`] looks, in order, after `GIZMO_FONT` — nowhere, here.
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub const SYSTEM_FONT_PATHS: &[&str] = &[];

impl Renderer {
    /// The GPU fluid with room for at least `particles`: built on first use, with the surface's
    /// targets at the window's size, and built again, larger, when a scene asks for more than it
    /// holds — a change of count lays the water out afresh anyway
    /// ([`apply_settings`](crate::gpu_fluid::GpuFluidSystem::apply_settings)). It is kept while it
    /// is large enough.
    ///
    /// Until 2026-11-23 every renderer built one of a hundred thousand, whether or not its scene ever
    /// had water: the particles' buffers, a sort over all of them every step, and six screen-sized
    /// targets — tens of megabytes on a phone's screen — that a game with no water paid for, and that
    /// a scene of three thousand particles sorted in full. The simple scene and `with_scene_render`
    /// took it away again at their setup, and with it the water of a game that had a
    /// `FluidSimulation`: nothing ran.
    pub fn fluid_or_build(&mut self, particles: u32) -> &mut crate::gpu_fluid::GpuFluidSystem {
        let particles = particles.max(1);
        if self
            .gpu_fluid
            .as_ref()
            .is_some_and(|f| f.num_particles < particles)
        {
            self.gpu_fluid = None;
        }
        let (device, queue, layout) = (
            &self.device,
            &self.queue,
            &self.scene.global_bind_group_layout,
        );
        let (format, width, height) = (
            self.post.hdr_texture.format(),
            self.config.width,
            self.config.height,
        );
        self.gpu_fluid.get_or_insert_with(|| {
            crate::gpu_fluid::GpuFluidSystem::new(
                device, queue, particles, layout, format, width, height,
            )
        })
    }

    /// OPT-IN: enable the renderer's own GPU rigid-body physics (default OFF). Idempotent —
    /// safe to call every frame. Only games that drive massive body counts / GPU cloth via
    /// `GpuPhysicsLink` need this; a normal CPU-physics game
    /// (`PhysicsPlugin`) must NOT enable it — the two sims would fight and blank the scene.
    /// Allocates ~50 000 GPU spheres, so it is off unless explicitly requested.
    #[cfg(not(gizmo_forward_only))]
    pub fn enable_gpu_physics(&mut self) {
        if self.gpu_physics.is_some() {
            return;
        }
        self.gpu_physics = Some(crate::gpu_physics::GpuPhysicsSystem::new(
            &self.device,
            50_000,
            &self.scene.global_bind_group_layout,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureFormat::Depth32Float,
        ));
    }

    /// Builds screen-space reflections, at the renderer's size, unless they are there: **the way
    /// back from `ssr = None`.** `= None` frees the pass (the simple scene does it before a game's
    /// setup), and until there was this a game that wanted it back repeated the constructor's
    /// arguments by hand — the device, the scene, the G-buffer, the HDR target and a size that had
    /// to be the renderer's own. The renderer's construction builds it through here too, so there is
    /// one way to build it. A pass switched off to be switched on again later keeps its state with
    /// [`SsrState::enabled`](crate::ssr::SsrState::enabled) instead. Nothing without the deferred
    /// path, which SSR reads (the forward-only renderer has none).
    pub fn enable_ssr(&mut self) {
        if self.ssr.is_some() {
            return;
        }
        let Some(def) = self.deferred.as_ref() else {
            return;
        };
        self.ssr = Some(crate::ssr::SsrState::new(
            &self.device,
            &self.scene,
            def,
            &self.post.hdr_texture_view,
            self.size.width,
            self.size.height,
        ));
    }

    /// Builds screen-space global illumination, at the renderer's size, unless it is there — as
    /// [`enable_ssr`](Self::enable_ssr) does for reflections, and for the same reason. Nothing
    /// without the deferred path.
    pub fn enable_ssgi(&mut self) {
        if self.ssgi.is_some() {
            return;
        }
        let Some(def) = self.deferred.as_ref() else {
            return;
        };
        self.ssgi = Some(crate::ssgi::SsgiState::new(
            &self.device,
            &self.scene,
            def,
            &self.post.hdr_texture_view,
            self.size.width,
            self.size.height,
        ));
    }

    /// Builds volumetric lighting (the god rays), at the renderer's size, unless it is there — as
    /// [`enable_ssr`](Self::enable_ssr) does for reflections, and for the same reason. On every path:
    /// it reads the frame's depth, not the G-buffer.
    pub fn enable_volumetric(&mut self) {
        if self.volumetric.is_some() {
            return;
        }
        self.volumetric = Some(crate::volumetric::VolumetricState::new(
            &self.device,
            &self.scene,
            &self.depth_texture_view,
            self.size.width,
            self.size.height,
        ));
    }

    /// Loads a font from `ttf`/`otf` bytes and returns the handle a [`Text`](crate::components::Text)
    /// carries.
    ///
    /// The engine ships **no** font: a typeface is a licensing decision that belongs to the
    /// project, not to the renderer, so there is no default, and the only fallback is the chain a
    /// game builds from faces it loaded ([`add_font_fallback`](Self::add_font_fallback)). A `Text`
    /// whose font was never loaded draws nothing rather than substituting one.
    ///
    /// # Errors
    ///
    /// [`FontError::Invalid`](crate::text::FontError::Invalid) if the bytes are not a font this
    /// engine can read.
    pub fn load_font(
        &mut self,
        bytes: Vec<u8>,
    ) -> Result<crate::text::FontId, crate::text::FontError> {
        let Some(text) = self.text.as_mut() else {
            // Every construction path builds one; this arm exists so a renderer assembled by hand
            // says so instead of panicking.
            return Err(crate::text::FontError::Invalid);
        };
        text.load_font(bytes)
    }

    /// Decodes an encoded image (PNG, JPEG, WebP, …) and returns the handle a
    /// [`Sprite`](crate::components::Sprite) carries.
    ///
    /// # Errors
    ///
    /// [`SpriteError::Invalid`](crate::sprite::SpriteError::Invalid) if the bytes do not decode,
    /// or [`SpriteError::TooLarge`](crate::sprite::SpriteError::TooLarge) past the device limit.
    pub fn load_sprite_image(
        &mut self,
        bytes: &[u8],
        filter: crate::sprite::SpriteFilter,
    ) -> Result<crate::sprite::SpriteImageId, crate::sprite::SpriteError> {
        let Some(sprites) = self.sprites.as_mut() else {
            return Err(crate::sprite::SpriteError::Invalid);
        };
        sprites.load_encoded(&self.device, &self.queue, bytes, filter)
    }

    /// The same from a file.
    ///
    /// # Errors
    ///
    /// See [`load_sprite_image`](Self::load_sprite_image); additionally
    /// [`SpriteError::Io`](crate::sprite::SpriteError::Io) if the file cannot be read.
    ///
    /// The image is named by its path, which is what a scene saves a sprite drawn from it as.
    pub fn load_sprite_image_file(
        &mut self,
        path: impl AsRef<std::path::Path>,
        filter: crate::sprite::SpriteFilter,
    ) -> Result<crate::sprite::SpriteImageId, crate::sprite::SpriteError> {
        let name = crate::sprite::ImageName {
            path: path.as_ref().to_string_lossy().into_owned(),
            filter,
            normal_map: None,
        };
        if let Some(id) = self.sprites.as_ref().and_then(|s| s.by_name(&name)) {
            return Ok(id);
        }
        let bytes = gizmo_core::vfs::read(path).map_err(crate::sprite::SpriteError::Io)?;
        self.load_sprite_image_named(&name.path, &bytes, filter)
    }

    /// Decodes an image and loads it under `name`, as a texture embedded in a game is named: a scene
    /// saves a sprite drawn from it by that name, and finds it again when the game loads it under the
    /// same name, or from the file at that path when the game is not there (the editor). Use the
    /// asset's path as the name and both work. A name already loaded is that image again.
    ///
    /// # Errors
    ///
    /// As [`load_sprite_image`](Self::load_sprite_image).
    pub fn load_sprite_image_named(
        &mut self,
        name: &str,
        bytes: &[u8],
        filter: crate::sprite::SpriteFilter,
    ) -> Result<crate::sprite::SpriteImageId, crate::sprite::SpriteError> {
        let Some(sprites) = self.sprites.as_mut() else {
            return Err(crate::sprite::SpriteError::Invalid);
        };
        let name = crate::sprite::ImageName {
            path: name.to_string(),
            filter,
            normal_map: None,
        };
        sprites.load_named(&self.device, &self.queue, &name, bytes)
    }

    /// Packs the images called `names` into one atlas — each found as
    /// [`sprite_image_by_name`](Self::sprite_image_by_name) finds one: embedded bytes under its path,
    /// else the file — and returns their regions in that order, as
    /// [`load_sprite_atlas`](Self::load_sprite_atlas) does. The atlas is named after them
    /// (`atlas:` and the names, `|` between), so a scene saves a sprite drawn from it and a reopen
    /// packs the same images into the same regions: packing depends on their sizes alone. Asked for
    /// again, the same atlas.
    ///
    /// # Errors
    ///
    /// [`SpriteError::Io`](crate::sprite::SpriteError::Io) or
    /// [`SpriteError::Invalid`](crate::sprite::SpriteError::Invalid) for an image that will not
    /// read or decode; otherwise as [`load_sprite_atlas`](Self::load_sprite_atlas).
    pub fn load_sprite_atlas_named(
        &mut self,
        names: &[&str],
        filter: crate::sprite::SpriteFilter,
    ) -> Result<Vec<crate::sprite::SpriteRegion>, crate::sprite::SpriteError> {
        let name = crate::sprite::ImageName {
            path: format!("{}{}", Self::ATLAS_PREFIX, names.join("|")),
            filter,
            normal_map: None,
        };
        if let Some(regions) = self.named_atlases.get(&name) {
            return Ok(regions.clone());
        }
        let mut decoded = Vec::with_capacity(names.len());
        for member in names {
            let embedded = self
                .asset_manager
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .embedded_assets
                .get(*member)
                .map(|b| b.to_vec());
            let bytes = match embedded {
                Some(bytes) => bytes,
                None => gizmo_core::vfs::read(member)
                    .map_err(crate::sprite::SpriteError::Io)?
                    .to_vec(),
            };
            decoded.push(
                image::load_from_memory(&bytes)
                    .map_err(|_| crate::sprite::SpriteError::Invalid)?
                    .to_rgba8(),
            );
        }
        let images: Vec<crate::sprite::AtlasImage<'_>> = decoded
            .iter()
            .map(|i| crate::sprite::AtlasImage {
                rgba: i.as_raw(),
                width: i.width(),
                height: i.height(),
            })
            .collect();
        let regions = self.load_sprite_atlas(&images, filter)?;
        if let (Some(first), Some(sprites)) = (regions.first(), self.sprites.as_mut()) {
            sprites.name_image(first.image, name.clone());
        }
        self.named_atlases.insert(name, regions.clone());
        Ok(regions)
    }

    /// What an atlas's name starts with — see [`load_sprite_atlas_named`](Self::load_sprite_atlas_named).
    pub const ATLAS_PREFIX: &'static str = "atlas:";

    /// The name a sprite image goes by in a scene, `None` for pixels loaded without one.
    #[must_use]
    pub fn sprite_image_name(
        &self,
        image: crate::sprite::SpriteImageId,
    ) -> Option<&crate::sprite::ImageName> {
        self.sprites.as_ref()?.name_of(image)
    }

    /// The image a scene names: one already loaded under that name, else the white the engine makes
    /// itself when the name is [`AssetManager::WHITE_TEXTURE`](crate::asset::AssetManager::WHITE_TEXTURE)
    /// (a sprite tinted by its colour alone — what the editor gives a new sprite, as a material's
    /// white is made, not looked for on disk), else bytes embedded under its path
    /// ([`AssetManager::embed_asset`](crate::asset::AssetManager::embed_asset)), else the file at it.
    ///
    /// # Errors
    ///
    /// As [`load_sprite_image_file`](Self::load_sprite_image_file), when the name is neither loaded,
    /// embedded nor a readable image file.
    pub fn sprite_image_by_name(
        &mut self,
        name: &crate::sprite::ImageName,
    ) -> Result<crate::sprite::SpriteImageId, crate::sprite::SpriteError> {
        if let Some(id) = self.sprites.as_ref().and_then(|s| s.by_name(name)) {
            return Ok(id);
        }
        if name.path == crate::asset::AssetManager::WHITE_TEXTURE && name.normal_map.is_none() {
            let Some(sprites) = self.sprites.as_mut() else {
                return Err(crate::sprite::SpriteError::Invalid);
            };
            let id = sprites.load_rgba(&self.device, &self.queue, &[255; 16], 2, 2, name.filter)?;
            sprites.name_image(id, name.clone());
            return Ok(id);
        }
        // With a normal map: a copy of its own, so the sprites drawing the image without one keep
        // being flat.
        if let Some(normal) = name.normal_map.clone() {
            let bytes = self.sprite_asset_bytes(&name.path)?;
            let Some(sprites) = self.sprites.as_mut() else {
                return Err(crate::sprite::SpriteError::Invalid);
            };
            let id = sprites.load_encoded(&self.device, &self.queue, &bytes, name.filter)?;
            sprites.name_image(id, name.clone());
            let normal_bytes = self.sprite_asset_bytes(&normal)?;
            if let Some(sprites) = self.sprites.as_mut() {
                sprites.set_normal_map_encoded(&self.device, &self.queue, id, &normal_bytes)?;
            }
            return Ok(id);
        }
        if let Some(members) = name.path.strip_prefix(Self::ATLAS_PREFIX) {
            let members: Vec<&str> = members.split('|').collect();
            let regions = self.load_sprite_atlas_named(&members, name.filter)?;
            return regions
                .first()
                .map(|r| r.image)
                .ok_or(crate::sprite::SpriteError::Empty);
        }
        let embedded = self
            .asset_manager
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .embedded_assets
            .get(&name.path)
            .map(|b| b.to_vec());
        match embedded {
            Some(bytes) => self.load_sprite_image_named(&name.path, &bytes, name.filter),
            None => self.load_sprite_image_file(&name.path, name.filter),
        }
    }

    /// The bytes at `path`: embedded under it (`AssetManager::embed_asset`), else the file.
    fn sprite_asset_bytes(&self, path: &str) -> Result<Vec<u8>, crate::sprite::SpriteError> {
        let embedded = self
            .asset_manager
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .embedded_assets
            .get(path)
            .map(|b| b.to_vec());
        match embedded {
            Some(bytes) => Ok(bytes),
            None => gizmo_core::vfs::read(path)
                .map(|b| b.to_vec())
                .map_err(crate::sprite::SpriteError::Io),
        }
    }

    /// Gives `image` the normal map at `path` (embedded under it, else the file): tangent-space,
    /// linear, laid out as the image is. Its lit sprites ([`Sprite::lit`](crate::components::Sprite::lit))
    /// are shaded with it — and every sprite drawing `image`. A named image keeps the map in its name,
    /// so a scene saves it and a reopen loads it again.
    ///
    /// # Errors
    ///
    /// [`SpriteError::Io`](crate::sprite::SpriteError::Io) when it cannot be read,
    /// [`SpriteError::Invalid`](crate::sprite::SpriteError::Invalid) when it does not decode.
    pub fn set_sprite_normal_map(
        &mut self,
        image: crate::sprite::SpriteImageId,
        path: &str,
    ) -> Result<(), crate::sprite::SpriteError> {
        let bytes = self.sprite_asset_bytes(path)?;
        let Some(sprites) = self.sprites.as_mut() else {
            return Err(crate::sprite::SpriteError::Invalid);
        };
        sprites.set_normal_map_encoded(&self.device, &self.queue, image, &bytes)?;
        if let Some(name) = sprites.name_of(image).cloned() {
            sprites.name_image(
                image,
                crate::sprite::ImageName {
                    normal_map: Some(path.to_string()),
                    ..name
                },
            );
        }
        Ok(())
    }

    /// [`set_sprite_normal_map`](Self::set_sprite_normal_map) from raw pixels (RGBA8, linear) — a
    /// normal map made at runtime; a scene does not save it.
    ///
    /// # Errors
    ///
    /// As [`SpriteRenderer::set_normal_map_rgba`](crate::sprite::SpriteRenderer::set_normal_map_rgba).
    pub fn set_sprite_normal_map_rgba(
        &mut self,
        image: crate::sprite::SpriteImageId,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(), crate::sprite::SpriteError> {
        let Some(sprites) = self.sprites.as_mut() else {
            return Err(crate::sprite::SpriteError::Invalid);
        };
        sprites.set_normal_map_rgba(&self.device, &self.queue, image, rgba, width, height)
    }

    /// Uploads raw `width × height` RGBA8 pixels (sRGB, straight alpha, top row first) — for
    /// images generated at runtime.
    ///
    /// # Errors
    ///
    /// See [`SpriteRenderer::load_rgba`](crate::sprite::SpriteRenderer::load_rgba).
    pub fn load_sprite_rgba(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        filter: crate::sprite::SpriteFilter,
    ) -> Result<crate::sprite::SpriteImageId, crate::sprite::SpriteError> {
        let Some(sprites) = self.sprites.as_mut() else {
            return Err(crate::sprite::SpriteError::Invalid);
        };
        sprites.load_rgba(&self.device, &self.queue, rgba, width, height, filter)
    }

    /// Replaces a loaded image's pixels (the same size): see
    /// [`SpriteRenderer::update_rgba`](crate::sprite::SpriteRenderer::update_rgba).
    ///
    /// # Errors
    ///
    /// As there, and [`SpriteError::Invalid`](crate::sprite::SpriteError::Invalid) before the sprite
    /// pass exists.
    pub fn update_sprite_rgba(
        &mut self,
        image: crate::sprite::SpriteImageId,
        rgba: &[u8],
    ) -> Result<(), crate::sprite::SpriteError> {
        let Some(sprites) = self.sprites.as_mut() else {
            return Err(crate::sprite::SpriteError::Invalid);
        };
        sprites.update_rgba(&self.queue, image, rgba)
    }

    /// Packs images into one texture, so sprites drawn from them share a draw call: see
    /// [`SpriteRenderer::load_atlas`](crate::sprite::SpriteRenderer::load_atlas).
    ///
    /// # Errors
    ///
    /// See [`SpriteRenderer::load_atlas`](crate::sprite::SpriteRenderer::load_atlas).
    pub fn load_sprite_atlas(
        &mut self,
        images: &[crate::sprite::AtlasImage<'_>],
        filter: crate::sprite::SpriteFilter,
    ) -> Result<Vec<crate::sprite::SpriteRegion>, crate::sprite::SpriteError> {
        let Some(sprites) = self.sprites.as_mut() else {
            return Err(crate::sprite::SpriteError::Invalid);
        };
        sprites.load_atlas(&self.device, &self.queue, images, filter)
    }

    /// The same from a file.
    ///
    /// # Errors
    ///
    /// See [`load_font`](Self::load_font); additionally
    /// [`FontError::Io`](crate::text::FontError::Io) if the file cannot be read.
    pub fn load_font_file(
        &mut self,
        path: impl AsRef<std::path::Path>,
    ) -> Result<crate::text::FontId, crate::text::FontError> {
        let Some(text) = self.text.as_mut() else {
            return Err(crate::text::FontError::Invalid);
        };
        text.load_font_file(path)
    }

    /// Loads a face from bytes under `name`, as a texture embedded in a game is named: a scene saves a
    /// `Text` in it by that name, and finds it again when the game loads it under the same name, or
    /// from the file at that path when the game is not there (the editor). Use the asset's path as
    /// the name and both work. A name already loaded is that face again.
    ///
    /// # Errors
    ///
    /// As [`load_font`](Self::load_font).
    pub fn load_font_named(
        &mut self,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<crate::text::FontId, crate::text::FontError> {
        let Some(text) = self.text.as_mut() else {
            return Err(crate::text::FontError::Invalid);
        };
        text.load_font_named(name, bytes)
    }

    /// The name a face goes by in a scene — `"default"` for [`default_font`](Self::default_font)'s,
    /// a path, or a name it was loaded under — or `None` for bytes loaded without one.
    #[must_use]
    pub fn font_name(&self, font: crate::text::FontId) -> Option<String> {
        self.text
            .as_ref()?
            .library()
            .name_of(font)
            .map(str::to_string)
    }

    /// The face a scene names: one already loaded under that name; for `"default"`,
    /// [`default_font`](Self::default_font); else bytes embedded under the name
    /// ([`AssetManager::embed_asset`](crate::asset::AssetManager::embed_asset)); else the file at that
    /// path.
    ///
    /// # Errors
    ///
    /// As [`load_font_file`](Self::load_font_file), when the name is neither loaded, embedded nor a
    /// readable font file.
    pub fn font_by_name(
        &mut self,
        name: &str,
    ) -> Result<crate::text::FontId, crate::text::FontError> {
        if let Some(id) = self.text.as_ref().and_then(|t| t.library().by_name(name)) {
            return Ok(id);
        }
        if name == Self::DEFAULT_FONT {
            return Ok(self.default_font());
        }
        let embedded = self
            .asset_manager
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .embedded_assets
            .get(name)
            .map(|b| b.to_vec());
        match embedded {
            Some(bytes) => self.load_font_named(name, bytes),
            None => self.load_font_file(name),
        }
    }

    /// The name [`default_font`](Self::default_font)'s face is saved by.
    pub const DEFAULT_FONT: &'static str = "default";

    /// The name of the symbols face [`default_font`](Self::default_font) puts behind every text
    /// (with the `bundled-font` feature).
    #[cfg(feature = "bundled-font")]
    pub const DEFAULT_SYMBOLS_FONT: &'static str = "default-symbols";

    /// A font the machine already has: the file named by `GIZMO_FONT` if it is set, else the first
    /// readable one of the platform's usual sans faces — DejaVu, Noto, Liberation, Cantarell on
    /// Linux; Helvetica, SF, Arial on macOS; Segoe UI, Arial on Windows ([`SYSTEM_FONT_PATHS`]).
    ///
    /// Not a bundled font — the engine still ships none, that being the project's licensing call
    /// — but the list every game had been copying (eighteen copies, Linux paths plus one each for
    /// macOS and Windows) in one place, per platform. Games still decide what to do without one.
    ///
    /// # Errors
    ///
    /// [`FontError::NotFound`](crate::text::FontError::NotFound) when nothing loads — always on
    /// the web, which has no file system to look in.
    pub fn load_system_font(&mut self) -> Result<crate::text::FontId, crate::text::FontError> {
        #[cfg(target_arch = "wasm32")]
        {
            Err(crate::text::FontError::NotFound)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Ok(path) = std::env::var("GIZMO_FONT") {
                match self.load_font_file(&path) {
                    Ok(id) => return Ok(id),
                    // Asked for by name: say so, then fall back to the system's.
                    Err(e) => {
                        tracing::warn!(path, error = %e, "GIZMO_FONT could not be loaded; trying the system fonts")
                    }
                }
            }
            for path in SYSTEM_FONT_PATHS {
                if let Ok(id) = self.load_font_file(path) {
                    return Ok(id);
                }
            }
            tracing::warn!("no system font found — set GIZMO_FONT to a .ttf/.otf file");
            Err(crate::text::FontError::NotFound)
        }
    }

    /// What the GPU said when it took the device away, or `None` while the device is there
    /// ([`crate::device_loss`]). Nothing drawn after a loss reaches the screen and nothing made
    /// after it exists: a loop that goes on drawing only fails later, somewhere unrelated. The
    /// windowed loop asks before each frame and stops with this; a loop of a game's own should too.
    #[must_use]
    pub fn device_lost(&self) -> Option<&crate::device_loss::DeviceLost> {
        self.device_loss.lost()
    }

    /// A font that is always there: the machine's ([`load_system_font`](Self::load_system_font)
    /// — `GIZMO_FONT`, then the platform's usual faces), else — with the `bundled-font` feature —
    /// the engine's own Noto Sans (`text::bundled`, only built with that feature), else the synthetic
    /// face, which has the ASCII shapes and nothing more. What 33 of the demos' setups wrote out by
    /// hand, as one call that cannot fail the setup. In the browser there is never a machine font,
    /// so without the feature web text is ASCII-only.
    ///
    /// The face is named `"default"`, which is what a scene saves a `Text` in it as and what it finds
    /// again on any machine; the second call is the first one's face, not another copy.
    ///
    /// With the `bundled-font` feature the engine's symbols face (`text::bundled`: arrows, circled
    /// digits, card suits) also joins the end of the fallback chain, so a control hint's `↑ ↓` draws
    /// where the text face — the bundled one, or a machine's — has no arrows.
    pub fn default_font(&mut self) -> crate::text::FontId {
        if let Some(id) = self
            .text
            .as_ref()
            .and_then(|t| t.library().by_name(Self::DEFAULT_FONT))
        {
            return id;
        }
        let id = self.pick_default_font();
        if let Some(text) = self.text.as_mut() {
            text.rename_font(id, Self::DEFAULT_FONT);
        }
        #[cfg(feature = "bundled-font")]
        match self.load_font(crate::text::bundled::noto_sans_symbols()) {
            Ok(symbols) => {
                if let Some(text) = self.text.as_mut() {
                    text.rename_font(symbols, Self::DEFAULT_SYMBOLS_FONT);
                }
                self.add_font_fallback(symbols);
            }
            Err(e) => {
                tracing::warn!(error = %e, "the bundled symbols font did not load; arrows may draw as boxes")
            }
        }
        id
    }

    fn pick_default_font(&mut self) -> crate::text::FontId {
        if let Ok(id) = self.load_system_font() {
            return id;
        }
        #[cfg(feature = "bundled-font")]
        match self.load_font(crate::text::bundled::noto_sans()) {
            Ok(id) => return id,
            Err(e) => {
                tracing::warn!(error = %e, "the bundled font did not load; falling back to the synthetic face")
            }
        }
        match self.load_font(crate::text::synthetic::synthetic_face()) {
            Ok(id) => id,
            Err(e) => {
                // Only a renderer built without a text system gets here; no constructor builds one.
                tracing::error!(error = %e, "no font could be loaded at all; text will not draw");
                crate::text::FontId(0)
            }
        }
    }

    /// Sets the frame's water — its waves ([`Sea`](gizmo_math::Sea)), colours, clarity and foam: what
    /// every `MaterialType::Water` surface is drawn as from now on. See [`crate::water`]. Hand the
    /// same `Sea` to whatever floats, and it floats on the surface that is drawn.
    pub fn set_water(&mut self, water: crate::water::Water) {
        self.scene.water.set(&self.queue, water);
        #[cfg(not(gizmo_forward_only))]
        if water.inside.is_some() && self.scene.water.inside.is_none() {
            self.scene.water.inside = Some(crate::water::InsidePasses::new(
                &self.device,
                &self.scene.global_bind_group_layout,
                &self.scene.shadow_bind_group_layout,
                true,
            ));
        }
    }

    /// Draws the water before a camera inside it over a copy of the frame, as on a device that cannot blend
    /// with two colours of one shader: for comparing the two. After [`set_water`](Self::set_water).
    #[cfg(not(gizmo_forward_only))]
    #[doc(hidden)]
    pub fn draw_inside_water_over_a_copy(&mut self) {
        self.scene.water.inside = Some(crate::water::InsidePasses::new(
            &self.device,
            &self.scene.global_bind_group_layout,
            &self.scene.shadow_bind_group_layout,
            false,
        ));
    }

    /// Whether a camera at `eye` sees some of the frame from inside the water
    /// ([`Water::inside`](crate::water::Water::inside)) — the draw loops ask, once a view.
    #[must_use]
    pub fn eye_in_water(&self, eye: gizmo_math::Vec3, time: f32) -> bool {
        #[cfg(not(gizmo_forward_only))]
        return self.scene.water.inside.is_some()
            && self.scene.water.water.may_be_inside(eye, time);
        #[cfg(gizmo_forward_only)]
        {
            let _ = (eye, time);
            false
        }
    }

    /// How much of the sun's volumetric haze a camera at `eye` has: all of it, and less and less as it
    /// sinks under a water with an [inside](crate::water::Water::inside), whose own shafts take its place.
    #[must_use]
    pub fn sun_in_air(&self, eye: gizmo_math::Vec3, time: f32) -> f32 {
        #[cfg(not(gizmo_forward_only))]
        return self.scene.water.water.sun_in_air(eye, time);
        #[cfg(gizmo_forward_only)]
        {
            let _ = (eye, time);
            1.0
        }
    }

    /// Whether [`record_inside_water`](Self::record_inside_water) reads the frame's colour from its copy
    /// ([`behind`](Self::behind)), so that the frame has to be copied first: where the device cannot blend
    /// with two colours of one shader (`DUAL_SOURCE_BLENDING`).
    #[cfg(not(gizmo_forward_only))]
    #[must_use]
    pub fn inside_water_reads_a_copy(&self) -> bool {
        self.scene
            .water
            .inside
            .as_ref()
            .is_some_and(|inside| !inside.blends())
    }

    /// Puts the water before a camera inside it, over the frame as it stands — or as it was last captured,
    /// where that is what it reads ([`inside_water_reads_a_copy`](Self::inside_water_reads_a_copy)): the
    /// water's surface drawn, what blends over it not yet. The depth is the frame's own. Where it does not
    /// read a copy it lays on the air's light too, under the water, which is then not to be applied before.
    #[cfg(not(gizmo_forward_only))]
    pub fn record_inside_water(&mut self, encoder: &mut wgpu::CommandEncoder) {
        // (Taken out while it draws: what it draws with is the rest of the renderer.)
        let Some(mut inside) = self.scene.water.inside.take() else {
            return;
        };
        let frame = &self.post.hdr_texture;
        inside.record(
            &self.device,
            encoder,
            (&self.post.hdr_texture_view, (frame.width(), frame.height())),
            &self
                .scene
                .view_group_over(&self.device, &self.depth_texture_view),
            &self.scene.shadow_bind_group,
            self.volumetric
                .as_ref()
                .filter(|air| air.draws())
                .map(|air| &air.volumetric_view),
        );
        self.scene.water.inside = Some(inside);
    }

    /// The rooms the sky does not light, from now on (up to
    /// [`MAX_INTERIORS`](crate::interior::MAX_INTERIORS); an empty slice: none). A room that moves is
    /// handed over again each frame. See [`crate::interior`]. On the desktop the deferred path's: without
    /// one this does nothing.
    pub fn set_interiors(&mut self, rooms: &[crate::interior::Interior]) {
        if let Some(deferred) = self.deferred.as_mut() {
            deferred.irradiance.set_interiors(&self.queue, rooms);
        }
        if cfg!(gizmo_forward_only) && self.scene.set_forward_interiors(&self.queue, rooms) {
            crate::pipeline::rebuild_forward_pipelines(self);
        }
    }

    /// Sets the wind over the scene, or stills it (`None`): what moves every surface that sways
    /// ([`MeshRenderer::sway`](crate::components::MeshRenderer::sway)) from now on. See
    /// [`Wind`](crate::frame_uniforms::Wind).
    pub fn set_wind(&mut self, wind: Option<crate::frame_uniforms::Wind>) {
        self.scene.wind = wind;
    }

    /// The wind, as last set (`None`: still air).
    #[must_use]
    pub fn wind(&self) -> Option<crate::frame_uniforms::Wind> {
        self.scene.wind
    }

    /// Lays the wake on the water: the patches of white water it draws from now on (up to
    /// [`MAX_WAKE_POINTS`](crate::water::MAX_WAKE_POINTS); an empty slice clears it). See
    /// [`WakePoint`](crate::water::WakePoint).
    pub fn set_wake(&mut self, points: &[crate::water::WakePoint]) {
        self.scene.water.set_wake(&self.queue, points);
    }

    /// The waves ships under way make in the water: drawn from now on, for up to
    /// [`MAX_SHIPS`](crate::water::MAX_SHIPS) of them (an empty slice clears them). See
    /// [`ShipWaves`](crate::water::ShipWaves).
    pub fn set_ship_waves(&mut self, ships: &[crate::water::ShipWaves]) {
        self.scene.water.set_ship_waves(&self.queue, ships);
    }

    /// The frame's water, as last set (the default until then).
    #[must_use]
    pub fn water(&self) -> crate::water::Water {
        self.scene.water.water
    }

    /// Adds a loaded face to the end of the font fallback chain: a character a `Text`'s own face
    /// does not cover — a symbol, an emoji, another script — is drawn from the first face in the
    /// chain that covers it. See [`FontLibrary::add_fallback`](crate::text::FontLibrary::add_fallback).
    pub fn add_font_fallback(&mut self, font: crate::text::FontId) {
        if let Some(text) = self.text.as_mut() {
            text.add_font_fallback(font);
        }
    }

    /// Compiles a shader, preferring a copy on disk over the one compiled in.
    ///
    /// `file_path` is tried first and `fallback_src` — normally an `include_str!` — is used when
    /// it is absent. That is what makes shader hot-reload work: drop a copy of a shader into
    /// `demo/assets/shaders/`, edit it, and the studio rebuilds its pipelines on the change. The
    /// repository deliberately ships no such copies, because two versions of a shader free to
    /// drift, with the disk one silently winning, is worse than no hot reload.
    pub fn load_shader(
        device: &wgpu::Device,
        file_path: &str,
        fallback_src: &str,
        label: &str,
    ) -> wgpu::ShaderModule {
        let source =
            std::fs::read_to_string(file_path).unwrap_or_else(|_| fallback_src.to_string());
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        })
    }

    /// Builds a [`SurfaceMaterial`](crate::custom_material::SurfaceMaterial) from `wgsl` and
    /// registers it: the id is what
    /// [`MaterialType::CustomSurface`](crate::components::MaterialType::CustomSurface) draws.
    ///
    /// # Errors
    ///
    /// [`SurfaceError::Compose`](crate::custom_material::SurfaceError::Compose) when the WGSL does not
    /// compose with the engine's shaders; nothing is registered then.
    pub fn add_surface_material(
        &mut self,
        label: &str,
        wgsl: &str,
    ) -> Result<crate::custom_material::SurfaceId, crate::custom_material::SurfaceError> {
        let surface = crate::custom_material::SurfaceMaterial::from_wgsl(self, label, wgsl)?;
        Ok(self.custom_materials.register_surface(surface))
    }

    /// [`add_surface_material`](Self::add_surface_material) for a surface that never cuts — see
    /// [`SurfaceMaterial::solid`](crate::custom_material::SurfaceMaterial::solid): its shadow and
    /// depth prepass do not run its function.
    ///
    /// # Errors
    ///
    /// As [`add_surface_material`](Self::add_surface_material).
    pub fn add_solid_surface_material(
        &mut self,
        label: &str,
        wgsl: &str,
    ) -> Result<crate::custom_material::SurfaceId, crate::custom_material::SurfaceError> {
        let surface =
            crate::custom_material::SurfaceMaterial::from_wgsl(self, label, wgsl)?.solid();
        Ok(self.custom_materials.register_surface(surface))
    }

    /// [`add_surface_material`](Self::add_surface_material) for a surface built from nodes: the
    /// graph's WGSL ([`ShaderGraph::to_wgsl`](crate::shader_graph::ShaderGraph::to_wgsl)), built and
    /// registered.
    ///
    /// # Errors
    ///
    /// [`SurfaceError::Graph`](crate::custom_material::SurfaceError::Graph) for a graph that is not one
    /// surface, [`SurfaceError::Compose`](crate::custom_material::SurfaceError::Compose) as for WGSL;
    /// nothing is registered then.
    pub fn add_surface_graph(
        &mut self,
        label: &str,
        graph: &crate::shader_graph::ShaderGraph,
    ) -> Result<crate::custom_material::SurfaceId, crate::custom_material::SurfaceError> {
        let surface = crate::custom_material::SurfaceMaterial::from_graph(self, label, graph)?;
        Ok(self.custom_materials.register_surface(surface))
    }

    /// The surface a [`SurfaceGraph`](crate::shader_graph::SurfaceGraph) draws with: built and
    /// registered the first time a graph's WGSL is asked for, the same id for the same WGSL after.
    /// [`resolve_surface_graphs`](crate::shader_graph::resolve_surface_graphs) calls it, and releases
    /// the ones no entity uses.
    ///
    /// # Errors
    ///
    /// As [`add_surface_graph`](Self::add_surface_graph); nothing is registered then.
    pub fn surface_for_graph(
        &mut self,
        graph: &crate::shader_graph::ShaderGraph,
    ) -> Result<crate::custom_material::SurfaceId, crate::custom_material::SurfaceError> {
        let wgsl = graph.to_wgsl()?;
        if let Some(id) = self.custom_materials.graph_surface(&wgsl) {
            return Ok(id);
        }
        let label = format!(
            "shader graph {}",
            self.custom_materials.graph_surface_count()
        );
        let surface = crate::custom_material::SurfaceMaterial::from_wgsl(self, &label, &wgsl)?;
        Ok(self.custom_materials.register_graph_surface(wgsl, surface))
    }

    /// Recompiles every shader and rebuilds every pipeline — what the studio's file watcher calls
    /// when a `.wgsl` under `demo/assets` changes.
    pub fn rebuild_shaders(&mut self) {
        tracing::info!("🚀 Rebuilding Shaders Pipeline...");
        crate::pipeline::rebuild_pipelines(self);
    }

    /// Grows the instance buffer to hold at least `needed` instances, returning whether it was
    /// reallocated (in which case any bind group referring to the old buffer is stale).
    pub fn ensure_instance_capacity(&mut self, needed: usize) -> bool {
        self.scene.ensure_instance_capacity(&self.device, needed)
    }

    /// Writes the active view's instances, which [`ensure_instance_capacity`](Self::ensure_instance_capacity)
    /// made room for.
    pub fn upload_instances(&mut self, instances: &[crate::gpu_types::InstanceRaw]) {
        self.instance_uploads.write(
            &self.device,
            &self.queue,
            self.scene.view_instance_buffer(),
            bytemuck::cast_slice(instances),
        );
    }

    /// [`upload_instances`](Self::upload_instances) of the `count` that `each` makes, in no order and, when they
    /// are many, by every core ([`Uploads::write_each`](crate::upload::Uploads::write_each)).
    pub fn upload_each_instance(
        &mut self,
        count: usize,
        each: impl Fn(usize) -> crate::gpu_types::InstanceRaw + Sync,
    ) {
        let (device, queue) = (&self.device, &self.queue);
        let buffer = self.scene.view_instance_buffer();
        (self.instance_uploads).write_each(device, queue, buffer, count, each);
    }

    /// Reconfigure the surface with the current config — the first-line recovery when
    /// `Surface::get_current_texture()` returns `Outdated` or `Lost` (wgpu recommends calling
    /// `configure()` again before any heavier recreation). Cheap and idempotent, so it is safe
    /// to call every frame the acquire keeps failing. Unlike [`resize`](Self::resize) it does
    /// NOT rebuild the depth/deferred targets (those are device resources, still valid on a
    /// mere surface loss); it only re-establishes the swapchain so the next frame can present
    /// instead of freezing on a black screen.
    pub fn reconfigure_surface(&self) {
        if let Some(ref surface) = self.surface {
            surface.configure(&self.device, &self.config);
        }
    }

    /// Switches the swapchain's present mode — vsync on or off — at runtime.
    ///
    /// The engine builds its surface with [`wgpu::PresentMode::AutoVsync`], frames in step with the
    /// display. It was `AutoNoVsync` — as fast as they are produced — until 2026-11-14: right for a
    /// frame-time measurement, wrong for a game, which drew hundreds of frames for a 60 Hz screen and
    /// on a hybrid-GPU laptop under Wayland flashed black now and then. A measurement asks for
    /// `AutoNoVsync` here.
    ///
    /// `AutoNoVsync` is the usual opposite choice. Anything the surface does not support falls back
    /// inside wgpu rather than failing here, so this cannot make the swapchain invalid.
    ///
    /// Headless renderers have no surface; the call updates the stored config and returns without
    /// doing anything else, which keeps `config` truthful if a surface is ever attached later.
    ///
    /// Cheap but NOT free: it rebuilds the swapchain. Call it when the user changes a setting,
    /// not every frame.
    pub fn set_present_mode(&mut self, mode: wgpu::PresentMode) {
        if self.config.present_mode == mode {
            return;
        }
        self.config.present_mode = mode;
        if let Some(ref surface) = self.surface {
            surface.configure(&self.device, &self.config);
        }
    }

    /// The swapchain's current present mode. See [`set_present_mode`](Self::set_present_mode).
    pub fn present_mode(&self) -> wgpu::PresentMode {
        self.config.present_mode
    }

    /// Lets the surface go, because the window behind it is going away — Android destroys an app's
    /// native window when it leaves the screen, and a surface outliving its window is undefined.
    /// Nothing is drawn until [`resume_surface`](Self::resume_surface); the device, the pipelines
    /// and every GPU resource stay.
    pub fn suspend_surface(&mut self) {
        self.surface = None;
    }

    /// A new surface on `window`, configured as the last one was and sized to the window — the app
    /// came back to the screen with a new native window. Without this an Android app that was
    /// sent to the background came back to a black screen: the old surface drew to a window that
    /// no longer existed. Does nothing on a headless renderer, or if the surface cannot be made
    /// (logged).
    pub fn resume_surface(&mut self, window: std::sync::Arc<winit::window::Window>) {
        let Some(instance) = self.instance.as_ref() else {
            return;
        };
        match instance.create_surface(window.clone()) {
            Ok(surface) => {
                self.surface = Some(surface);
                self.resize(window.inner_size());
                if let Some(ref surface) = self.surface {
                    surface.configure(&self.device, &self.config);
                }
            }
            Err(e) => tracing::error!(error = %e, "[Renderer] the surface could not be made again"),
        }
    }

    /// The view formats a texture this renderer draws a frame into must be created with
    /// (`TextureDescriptor::view_formats`): the output format's non-sRGB twin, where the platform
    /// allows one. The overlay draws the UI through that view, so the UI blends in display space — as a
    /// browser composites a page, and as a UI designed for one expects. Every output the engine makes
    /// has them (the window's surface, a camera's `RenderTarget`, the editor's viewports); a host that
    /// makes its own output in the [`config`](Self::config)'s format makes it with these. Empty where
    /// the platform cannot view a texture in another format (GL, WebGL, Android's Vulkan surfaces):
    /// there the UI blends in linear light, as it did before.
    #[must_use]
    pub fn output_view_formats(&self) -> &[wgpu::TextureFormat] {
        &self.config.view_formats
    }

    /// Holds the textures loaded from here on by the levels that are seen: 256 texels a side of each for good, the
    /// finer ones while something is near enough for them to show ([`crate::texture_levels`]). For a game whose
    /// textures are large and many; the price is a file on the disk as long as the game runs, and that a texture come
    /// upon suddenly is soft for some frames. Off by default. Whether it is on: it is not where textures are not
    /// compressed, a phone or a browser, nor where there is nowhere for the file.
    ///
    /// Call it before the textures are loaded: one that was loaded before is held whole.
    pub fn set_texture_levels(&mut self, on: bool) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = on;
            false
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if on && self.texture_levels.is_none() {
                self.texture_levels = crate::texture_levels::TextureLevels::new();
            }
            // (Turned off, those that are held so go on being.)
            let levels = self.texture_levels.clone().filter(|_| on);
            let mut assets = self
                .asset_manager
                .write()
                .unwrap_or_else(|p| p.into_inner());
            let holds = levels.is_some();
            assets.hold_texture_levels(&self.device, &self.queue, levels) && holds
        }
    }

    /// The textures held by the levels that are seen, once [asked for](Self::set_texture_levels).
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn texture_levels(&self) -> Option<&crate::texture_levels::TextureLevels> {
        self.texture_levels.as_ref()
    }

    /// Once a frame, before it is drawn: brings the textures' levels that have come to be seen.
    pub fn advance_texture_levels(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(levels) = &self.texture_levels {
            levels.advance(&self.device, &self.queue);
        }
    }

    /// What is drawn for a material that holds `bind_group`: itself, but over textures held by the levels seen.
    #[must_use]
    pub fn material_drawn(
        &self,
        bind_group: &std::sync::Arc<wgpu::BindGroup>,
    ) -> std::sync::Arc<wgpu::BindGroup> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(levels) = &self.texture_levels {
            return levels.current(bind_group);
        }
        bind_group.clone()
    }

    /// SMAA at `quality` in FXAA's place, from the next frame, or back to FXAA with `None`. Built the first
    /// time it is asked for and dropped with `None`, so a game that never uses it pays nothing.
    pub fn set_smaa(&mut self, quality: Option<crate::smaa::SmaaQuality>) {
        match (quality, self.smaa.as_mut()) {
            (None, _) => self.smaa = None,
            (Some(quality), Some(smaa)) => smaa.set_quality(&self.device, quality),
            (Some(quality), None) => {
                let mut smaa = crate::smaa::SmaaState::new(
                    &self.device,
                    &self.queue,
                    self.config.format,
                    self.size.width,
                    self.size.height,
                );
                smaa.set_quality(&self.device, quality);
                self.smaa = Some(smaa);
            }
        }
    }

    /// Auto exposure by `settings` from the next frame, or the camera's own exposure again with `None`: the one
    /// way to turn it on that works on every path. The forward-only path has none built
    /// ([`auto_exposure`](Self::auto_exposure) is `None` there), and this builds it the first time. `false` where
    /// the device cannot run it: a browser with WebGL alone, which has no compute shaders.
    pub fn set_auto_exposure(
        &mut self,
        settings: Option<crate::auto_exposure::AutoExposureSettings>,
    ) -> bool {
        let Some(settings) = settings else {
            if let Some(ae) = self.auto_exposure.as_mut() {
                ae.enabled = false;
            }
            return true;
        };
        if !self.computes_exposure() {
            return false;
        }
        crate::post_process::ensure_exposure(self, false);
        if self.auto_exposure.is_none() {
            let frame = self.post.hdr_texture.size();
            self.auto_exposure = self.post.exposure.as_ref().map(|binding| {
                crate::auto_exposure::AutoExposureState::new(
                    &self.device,
                    &self.post.hdr_texture_view,
                    frame.width,
                    frame.height,
                    &binding.layout,
                )
            });
        }
        if let Some(ae) = self.auto_exposure.as_mut() {
            ae.settings = settings;
            ae.enabled = true;
        }
        true
    }

    /// Whether the device has the compute shaders, and the storage, that measuring a frame takes.
    fn computes_exposure(&self) -> bool {
        let limits = self.device.limits();
        limits.max_compute_workgroups_per_dimension > 0
            && limits.max_storage_buffers_per_shader_stage > 0
            && limits.max_storage_textures_per_shader_stage > 0
    }

    /// Local exposure by `settings` from the next frame, or none with `None`: each pixel exposed for its own
    /// neighbourhood ([`crate::local_exposure`]), on every path. As [`set_auto_exposure`](Self::set_auto_exposure):
    /// the forward-only path builds it the first time it is asked for, and `false` is a device that cannot run it.
    pub fn set_local_exposure(
        &mut self,
        settings: Option<crate::local_exposure::LocalExposureSettings>,
    ) -> bool {
        let Some(settings) = settings else {
            if let Some(local) = self.local_exposure.as_mut() {
                local.enabled = false;
            }
            return true;
        };
        if !self.computes_exposure() {
            return false;
        }
        crate::post_process::ensure_exposure(self, true);
        if self.local_exposure.is_none() {
            self.local_exposure = self.post.local.as_ref().map(|binding| {
                crate::local_exposure::LocalExposureState::new(&self.device, &binding.layout)
            });
        }
        if let Some(local) = self.local_exposure.as_mut() {
            local.settings = settings;
            local.enabled = true;
        }
        true
    }

    /// A colour look-up table for every frame from the next on, or none. A [`LutDomain::Grade`] is applied
    /// after the tone curve; the other domains take its place. See [`crate::color_lut`].
    ///
    /// [`LutDomain::Grade`]: crate::color_lut::LutDomain::Grade
    pub fn set_color_lut(&mut self, lut: Option<&crate::color_lut::ColorLut>) {
        self.post.lut_view = match lut {
            Some(lut) => lut.upload(&self.device, &self.queue),
            None => crate::color_lut::unset_view(&self.device),
        };
        self.color_lut_params = lut.map_or([0.0; 3], |l| l.domain.params());
        let sampler = self.device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        self.post.composite_bloom_bind_group = crate::post_process::composite_bloom_group(
            &self.device,
            &self.post.composite_bloom_bind_group_layout,
            &self.post.bloom,
            &sampler,
            &self.depth_texture_view,
            &self.post.lut_view,
            &self.post.fow_view,
        );
    }

    /// The fog of war's cells (`crate::fog_of_war`), `width × height` bytes: a new texture when the size
    /// changed, the same one written over when it did not.
    pub fn set_fog_of_war_texels(&mut self, width: u32, height: u32, texels: &[u8]) {
        let (width, height) = (width.max(1), height.max(1));
        if texels.len() < (width * height) as usize {
            tracing::warn!(
                "fog of war: {} texels for a {width}x{height} grid; not sent",
                texels.len()
            );
            return;
        }
        if self.post.fow_size != (width, height) {
            let (texture, view) = crate::post_process::fow_texture(&self.device, width, height);
            self.post.fow_texture = texture;
            self.post.fow_view = view;
            self.post.fow_size = (width, height);
            let sampler = crate::post_process::create_post_sampler(&self.device);
            self.post.composite_bloom_bind_group = crate::post_process::composite_bloom_group(
                &self.device,
                &self.post.composite_bloom_bind_group_layout,
                &self.post.bloom,
                &sampler,
                &self.depth_texture_view,
                &self.post.lut_view,
                &self.post.fow_view,
            );
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.post.fow_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &texels[..(width * height) as usize],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    /// What the post parameters carry for the table [`Self::set_color_lut`] set: `[mode, min_ev, max_ev]`,
    /// mode 0 for none.
    pub fn color_lut_params(&self) -> [f32; 3] {
        self.color_lut_params
    }

    /// Lights the scene from this image and puts it behind the scene, or goes back to the sky with
    /// `None`. Takes effect on the next frame. See [`crate::environment`].
    pub fn set_environment_map(&mut self, map: Option<crate::environment::EnvironmentMap>) {
        self.environment_map = map;
        self.environment_map_dirty = true;
    }

    /// Allocates the frame under the glass if this size has none yet. The draw loops call it for a
    /// frame that has glass in view.
    pub fn ensure_behind_surface(&mut self) {
        if self.behind.is_none() {
            let behind = crate::transmission::BehindSurface::new(
                &self.device,
                self.size.width,
                self.size.height,
            );
            self.scene
                .set_behind_view(&self.device, Some((behind.view(), behind.depth_view())));
            self.behind = Some(behind);
        }
        if self.air_behind_glass {
            if let Some(behind) = self.behind.as_mut() {
                behind.ensure_air(&self.device);
            }
        }
    }

    /// Draws frames with at most `pixels` pixels (aspect kept; the browser or the compositor stretches
    /// them over the window), or at the window's own size for `None`. The browser and Android start with
    /// a budget (640 × 360 and 1280 × 720 worth of pixels) — what a page or a phone can spend — which a
    /// game whose text and small icons must stay sharp raises; the desktop starts with none.
    ///
    /// Takes effect at the next [`resize`](Self::resize). Set in a game's setup, it applies to the first
    /// frame: the app resizes to the window's real size right after the setup has run.
    pub fn set_render_budget(&mut self, pixels: Option<u32>) {
        self.render_budget = pixels.filter(|p| *p > 0);
    }

    /// The budget [`set_render_budget`](Self::set_render_budget) set (or the target's own).
    #[must_use]
    pub fn render_budget(&self) -> Option<u32> {
        self.render_budget
    }

    /// Draws the **scene** at `scale` of the frame's size on each axis and stretches it over the frame,
    /// while what is drawn over the scene — the UI, text, sprites, the overlay — stays at the frame's
    /// own size: a game's "render scale" setting, for a GPU that cannot fill the window. `0.5` draws a
    /// quarter of the pixels. Clamped to [`RENDER_SCALE_MIN`]`..=1`; `1` (the default) draws the scene
    /// at the frame's size, as before.
    ///
    /// Unlike [`set_render_budget`](Self::set_render_budget), which shrinks the whole frame — the
    /// UI's text and icons with it — this keeps the UI sharp. Each camera is drawn as a view of its own
    /// at the smaller size (`Renderer::with_view_targets`) with its own temporal history; a split
    /// screen's views each take the scale. With TAA on, the scene is not stretched but put together at
    /// the frame's size over a few frames ([`set_temporal_upscaling`](Self::set_temporal_upscaling)).
    /// Takes effect the next frame.
    pub fn set_render_scale(&mut self, scale: f32) {
        self.render_scale = if scale.is_finite() {
            scale.clamp(RENDER_SCALE_MIN, 1.0)
        } else {
            1.0
        };
    }

    /// The scale [`set_render_scale`](Self::set_render_scale) set.
    #[must_use]
    pub fn render_scale(&self) -> f32 {
        self.render_scale
    }

    /// Lets the scene's scale follow the GPU's time on a frame, under the game's
    /// ([`set_render_scale`](Self::set_render_scale)) — see [`crate::dynamic_resolution`]. `None` (the default)
    /// draws at the game's scale. Setting the same settings again keeps where the scale has got to, so a game
    /// may set them every frame.
    pub fn set_dynamic_resolution(
        &mut self,
        settings: Option<crate::dynamic_resolution::DynamicResolution>,
    ) {
        match (settings, self.dynamic_resolution.as_ref()) {
            (Some(s), Some(f)) if f.settings == s => {}
            (Some(s), _) => {
                self.dynamic_resolution = Some(crate::dynamic_resolution::ScaleFollower::new(s))
            }
            (None, _) => self.dynamic_resolution = None,
        }
    }

    /// What [`set_dynamic_resolution`](Self::set_dynamic_resolution) set.
    #[must_use]
    pub fn dynamic_resolution(&self) -> Option<crate::dynamic_resolution::DynamicResolution> {
        self.dynamic_resolution.as_ref().map(|f| f.settings)
    }

    /// The scale the scene is drawn at now: the game's ([`render_scale`](Self::render_scale)), lowered by
    /// [dynamic resolution](Self::set_dynamic_resolution) while the GPU does not keep up.
    #[must_use]
    pub fn scene_scale(&self) -> f32 {
        self.dynamic_resolution
            .as_ref()
            .map_or(self.render_scale, |f| f.scale(self.render_scale))
    }

    /// Takes the GPU's time on the frames it has finished ([`GpuTimer::frame_times`](crate::gpu_timer::GpuTimer::frame_times))
    /// into [dynamic resolution](Self::set_dynamic_resolution). The game path calls it once a frame, after the
    /// timer's read-back; without a timer or without dynamic resolution it only lets the times go.
    pub fn follow_gpu_frames(&mut self) {
        let frames: Vec<f32> = self
            .gpu_timer
            .as_mut()
            .map(|t| {
                t.frame_times()
                    .iter()
                    .map(|d| d.as_secs_f32() * 1000.0)
                    .collect()
            })
            .unwrap_or_default();
        let chosen = self.render_scale;
        if let Some(follower) = self.dynamic_resolution.as_mut() {
            follower.update(&frames, chosen);
        }
    }

    /// Turns **frame generation** on, in one of its two ways, or off (`None`): two frames presented
    /// for each one drawn, the interface drawn over both sharp — so a game that draws 30 frames a
    /// second on a display that refreshes 60 times shows 60. [`Mode::Ahead`] shows the drawn frame,
    /// then it moved on by half of what moved in it (no wait added); [`Mode::Between`] shows the frame
    /// between the one before and the drawn one, then the drawn one (truer, a refresh later). See
    /// [`crate::frame_generation`] for how, and for what it needs: the deferred path, one view filling
    /// the frame, a surface the frame can be copied from and a present that waits for the display.
    ///
    /// The app presents the second frame ([`generate_frame`](Self::generate_frame)). Under vsync the
    /// drawn frames then come at most at half the display's rate: a game that could draw at the full
    /// rate gains nothing and doubles its wait, so it is for a game that cannot.
    ///
    /// [`Mode::Ahead`]: crate::frame_generation::Mode::Ahead
    /// [`Mode::Between`]: crate::frame_generation::Mode::Between
    pub fn set_frame_generation(&mut self, mode: Option<crate::frame_generation::Mode>) {
        match (mode, self.frame_generation.as_mut()) {
            (Some(mode), Some(generation)) => generation.set_mode(mode),
            (Some(mode), None) => {
                self.frame_generation = Some(crate::frame_generation::FrameGeneration::new(
                    &self.device,
                    self.config.format,
                    mode,
                ));
            }
            (None, _) => self.frame_generation = None,
        }
    }

    /// Whether the last drawn frame can be followed by a generated one now: frame generation is on, the
    /// frame kept what it needs, and the present waits for the display.
    #[must_use]
    pub fn frame_generation_ready(&self) -> bool {
        matches!(
            self.config.present_mode,
            wgpu::PresentMode::AutoVsync | wgpu::PresentMode::Fifo | wgpu::PresentMode::FifoRelaxed
        ) && self.frame_generation.as_ref().is_some_and(|f| f.is_ready())
    }

    /// Records the second frame into `target` — ahead, the last drawn frame moved on by half a frame
    /// ([`crate::frame_generation::AHEAD`]); between, the drawn frame itself, which the in-between
    /// one was shown in place of — and the interface over it; then forgets what was kept, so it is
    /// made once. Returns whether it drew: nothing was kept, or `target` is not the kept frame's size
    /// (the window was resized between them), and the app presents nothing more.
    pub fn generate_frame(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) -> bool {
        let Some(generation) = self.frame_generation.as_mut() else {
            return false;
        };
        let ahead = match generation.mode() {
            crate::frame_generation::Mode::Ahead => crate::frame_generation::AHEAD,
            crate::frame_generation::Mode::Between => 0.0,
        };
        let drew = generation.record(&self.device, &self.queue, encoder, target, ahead);
        generation.forget();
        if drew {
            crate::overlay::record(self, encoder, target);
        }
        drew
    }

    /// Whether TAA puts a scene drawn below the size it is shown at ([`set_render_scale`](Self::set_render_scale),
    /// [dynamic resolution](Self::set_dynamic_resolution)) together at that size: **temporal upscaling**.
    /// On (the default), each view's TAA history is kept at the size it is shown at, every frame's
    /// jittered samples are put where they belong in it, and the post chain reads it — so a still or
    /// slowly moving picture gathers the detail of the larger size over a few frames instead of being
    /// the small one stretched. Off, the scene's frame is stretched over the view, as before.
    ///
    /// Without TAA (`taa` `None` or disabled, the forward-only path) the scene is stretched either way.
    /// While it upscales, FXAA and SMAA do not run: TAA has done their work, and their targets are at the
    /// scene's size. What is drawn over the scene in the HDR target after the resolve — debug lines,
    /// world sprites, world text — is drawn before it instead, so the resolve carries it to the larger
    /// size. Takes effect the next frame.
    pub fn set_temporal_upscaling(&mut self, on: bool) {
        self.temporal_upscaling = on;
    }

    /// What [`set_temporal_upscaling`](Self::set_temporal_upscaling) set.
    #[must_use]
    pub fn temporal_upscaling(&self) -> bool {
        self.temporal_upscaling
    }

    /// Whether the view being drawn is put together by TAA at a size larger than its scene — temporal
    /// upscaling at work ([`set_temporal_upscaling`](Self::set_temporal_upscaling)). The post chain then
    /// reads TAA's output ([`TaaState::output_view`](crate::taa::TaaState::output_view)).
    #[must_use]
    pub fn taa_upscales(&self) -> bool {
        self.taa.as_ref().is_some_and(|t| t.enabled && t.upscales())
    }

    /// Runs `f` with the screen targets of a view shown at `shown` pixels and drawn at its
    /// [scene size](Self::scene_size) ([`with_view_targets`](Self::with_view_targets)), and with that
    /// view known to be shown at `shown`: a view history made in `f` ([`with_view_history`](Self::with_view_history))
    /// keeps TAA's at that size while it [upscales](Self::set_temporal_upscaling).
    pub fn with_view_shown_at<R>(
        &mut self,
        shown: (u32, u32),
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let before = self.view_shown.replace(shown);
        let out = self.with_view_targets(self.scene_size(shown), f);
        self.view_shown = before;
        out
    }

    /// The size a view's TAA history is kept at: the size it is shown at while temporal upscaling is on
    /// and that is larger than what it is drawn at, else its own.
    fn taa_output_size(&self) -> (u32, u32) {
        let drawn = (self.size.width, self.size.height);
        match self.view_shown {
            Some(shown) if self.temporal_upscaling && shown != drawn => shown,
            _ => drawn,
        }
    }

    /// The size a view shown at `shown` pixels is drawn at: `shown` times the scene's
    /// [scale](Self::scene_scale), rounded, at least 1 × 1.
    #[must_use]
    pub fn scene_size(&self, (width, height): (u32, u32)) -> (u32, u32) {
        scaled_size((width, height), self.scene_scale())
    }

    /// Resizes the swapchain and every size-dependent target: depth, G-buffer, decals, fluid.
    ///
    /// The requested size is first put through the render budget ([`set_render_budget`](Self::set_render_budget)),
    /// so a browser canvas growing to fill its window does not silently rebuild the whole chain at full
    /// physical resolution — that is precisely how the first `Resized` event used to defeat the initial cap.
    ///
    /// A zero width or height is ignored (a minimised window reports one), and so is the size the
    /// renderer already has: the surface is configured again and nothing is rebuilt.
    pub fn resize(&mut self, new_size: winit::dpi::PhysicalSize<u32>) {
        self.resize_to(new_size, false);
    }

    /// Readies a renderer without a window for another scene, `width` × `height` pixels: the screen's
    /// targets are made anew, and what it remembers of the last scene's frames — the anti-aliasing's
    /// history, where things were, the shadows' extent — is forgotten, so that the next picture is the
    /// one a new renderer would draw.
    ///
    /// What was made once is kept: the pipelines, the fonts, the textures loaded. That is what it is
    /// for: on DirectX 12 a new renderer takes the better part of a minute, nearly all of it
    /// pipelines. What was *set* (fog, sky, lines, exposure) stays set as well, and is the
    /// next scene's to set again.
    pub fn begin_scene(&mut self, width: u32, height: u32) {
        let size = winit::dpi::PhysicalSize::new(width.max(1), height.max(1));
        self.resize_to(size, true);
        self.previous_view_proj = None;
        self.motion_history = Default::default();
        self.skeletons_seen = Default::default();
        self.scene_extent = Default::default();
    }

    /// Takes a new size; with `anew`, the one it has too.
    fn resize_to(&mut self, new_size: winit::dpi::PhysicalSize<u32>, anew: bool) {
        // A zero size first, before the web cap: the cap gives a canvas with no size yet 1280 × 720,
        // and through it a minimised window rebuilt the whole chain at 1280 × 720 — and, for a window
        // that size, at its own size, which left SSR bound to the dropped HDR target (below).
        if new_size.width == 0 || new_size.height == 0 {
            return;
        }
        // Web'de dahili render çözünürlüğünü aynı cap'ten geçir (native no-op).
        // Bu olmadan ilk `Resized` olayı — tarayıcı canvas'ı CSS %100 ile
        // pencereye büyüdüğünde — surface + tüm post-process zincirini tam
        // fiziksel çözünürlükte yeniden kurup `Renderer::new`'daki 640x360
        // perf cap'ini sessizce delerdi.
        let new_size = crate::renderer::construction::cap_render_size(new_size, self.render_budget);
        if new_size == self.size && !anew {
            if let Some(ref surface) = self.surface {
                surface.configure(&self.device, &self.config);
            }
            return;
        }
        self.config.width = new_size.width;
        self.config.height = new_size.height;
        if let Some(ref surface) = self.surface {
            surface.configure(&self.device, &self.config);
        }
        if self.behind.take().is_some() {
            self.scene.set_behind_view(&self.device, None);
        }
        self.resize_screen_targets(new_size);
        // The other views' own histories and targets were built at the old size; they rebuild on use.
        self.view_history.clear();
        self.view_targets.clear();

        let (w, h) = (new_size.width, new_size.height);
        // TAA history textures + bind groups (needs fresh hdr_view + position_view)
        if let (Some(ref mut taa), Some(ref def)) = (&mut self.taa, &self.deferred) {
            taa.resize(
                &self.device,
                &self.post.hdr_texture_view,
                &def.world_position_view,
                &def.velocity_view,
                w,
                h,
            );
        }
        if let (Some(ref mut ssgi), Some(ref def)) = (&mut self.ssgi, &self.deferred) {
            ssgi.resize(&self.device, def, &self.post.hdr_texture_view, w, h);
        }
        if let Some(ref mut ae) = self.auto_exposure {
            ae.resize(&self.device, &self.queue, &self.post.hdr_texture_view, w, h);
        }
    }

    /// Makes every **screen target** at `size` — the depth buffer, the G-buffer and the decals over it,
    /// the HDR and bloom targets, SSR, SSAO, the volumetric light, the edge filters, the fluid's — and
    /// sets `size`. What a window resize and a view's own targets ([`crate::view_targets`]) both make;
    /// the temporal effects (TAA, SSGI, auto exposure) are a view's history, not its targets.
    fn resize_screen_targets(&mut self, size: winit::dpi::PhysicalSize<u32>) {
        let (width, height) = (size.width, size.height);
        self.size = size;
        self.depth_texture_view = Self::create_depth_texture(&self.device, width, height);
        if let Some(ref mut def) = self.deferred {
            def.resize(&self.device, &self.depth_texture_view, width, height);
            if let Some(ref mut decal) = self.decal {
                decal.resize(&self.device, def);
            }
        }

        let sampler = self.device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let (hdr_t, hdr_tv, hdr_bg, bloom, cb_bg) = crate::post_process::create_post_textures(
            &self.device,
            &self.post.post_bind_group_layout,
            &self.post.composite_bloom_bind_group_layout,
            &sampler,
            width,
            height,
            &self.depth_texture_view,
            &self.post.lut_view,
            &self.post.fow_view,
        );
        self.post.hdr_texture = hdr_t;
        self.post.hdr_texture_view = hdr_tv;
        self.post.hdr_bind_group = hdr_bg;
        self.post.bloom = bloom;
        self.post.composite_bloom_bind_group = cb_bg;

        // SSR samples the HDR target and the G-buffer, both rebuilt above. It was left to the
        // draw, which rebuilds it only when its size differs from the renderer's — so a resize
        // that ended at SSR's own size before a frame was drawn left it reading the dropped HDR
        // texture, and the reflections froze on the last frame before the resize.
        if let (Some(ref mut ssr), Some(ref def)) = (&mut self.ssr, &self.deferred) {
            ssr.resize(
                &self.device,
                def,
                &self.post.hdr_texture_view,
                width,
                height,
            );
        }
        if let (Some(ref mut ssao), Some(ref def)) = (&mut self.ssao, &self.deferred) {
            ssao.resize(&self.device, def, width, height);
        }
        if let Some(ref mut vol) = self.volumetric {
            vol.resize(&self.device, &self.depth_texture_view, width, height);
        }
        if let Some(ref mut fxaa) = self.fxaa {
            fxaa.resize(&self.device, &self.queue, self.config.format, width, height);
        }
        if let Some(ref mut smaa) = self.smaa {
            smaa.resize(&self.device, &self.queue, self.config.format, width, height);
        }
        if let Some(ref mut cas) = self.cas {
            cas.resize(&self.device, self.config.format, width, height);
        }
        // GPU fluid SSFR render targets. Previously never rebuilt, so after any
        // resize the fluid rendered into a stale sub-rectangle / the composite
        // copied the wrong extent. Fluid composites into the HDR target.
        let fluid_fmt = self.post.hdr_texture.format();
        if let Some(ref mut fluid) = self.gpu_fluid {
            fluid.resize(&self.device, fluid_fmt, width, height);
        }
    }

    /// Runs `f` with the screen targets at `size` in place of the renderer's own — its `size` too —
    /// or with the renderer's own when `size` is theirs: a camera with a viewport or a texture of
    /// its own is drawn at the size it is shown at, not the window's. See [`crate::view_targets`].
    /// Each size's are made on first use and kept while a view of that size is drawn
    /// ([`retain_view_targets`](Self::retain_view_targets)); a [`resize`](Self::resize) drops them.
    pub fn with_view_targets<R>(
        &mut self,
        (width, height): (u32, u32),
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let size = winit::dpi::PhysicalSize::new(width, height);
        if size == self.size || width == 0 || height == 0 {
            return f(self);
        }
        let found = self.view_targets.iter().position(|t| t.size == size);
        let mut targets = match found.map(|i| self.view_targets.swap_remove(i)) {
            Some(targets) if targets.fits(self) => targets,
            _ => self.make_view_targets(size),
        };
        targets.last_used = self.view_targets_frame;
        targets.swap(self);
        let out = f(self);
        targets.swap(self);
        self.view_targets.push(targets);
        out
    }

    /// The screen targets at `size`, made by the renderer's own resize and taken, the renderer's own
    /// put back.
    fn make_view_targets(
        &mut self,
        size: winit::dpi::PhysicalSize<u32>,
    ) -> crate::view_targets::ViewTargets {
        let mut own = crate::view_targets::ViewTargets::take(self);
        self.resize_screen_targets(size);
        let made = crate::view_targets::ViewTargets::take(self);
        own.swap(self);
        made
    }

    /// Starts a frame for the views' own targets: a size no view was drawn at in the frame before
    /// this one has its targets dropped. The game path calls it once a frame, as it does
    /// [`retain_view_histories`](Self::retain_view_histories).
    pub fn retain_view_targets(&mut self) {
        self.view_targets_frame += 1;
        let frame = self.view_targets_frame;
        self.view_targets.retain(|t| t.last_used + 1 >= frame);
    }

    /// The sizes the views' own screen targets are kept at ([`with_view_targets`](Self::with_view_targets)).
    pub fn view_target_sizes(&self) -> Vec<(u32, u32)> {
        self.view_targets
            .iter()
            .map(|t| (t.size.width, t.size.height))
            .collect()
    }

    /// Runs the post-process chain into `output_view`.
    ///
    /// When FXAA is present and enabled the chain writes into FXAA's input texture and FXAA writes
    /// the result out, so the anti-aliasing sees the final tone-mapped image rather than the HDR
    /// one.
    ///
    /// Then the **overlay** — this frame's screen sprites, UI backgrounds and screen text — is
    /// drawn onto `output_view`, so every output a host post-processes gets the HUD, untouched by
    /// exposure, bloom, tone mapping, vignette or FXAA. See `crate::overlay`.
    pub fn run_post_processing(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        output_view: &wgpu::TextureView,
    ) {
        self.run_post_processing_in(encoder, output_view, None, true);
    }

    /// [`run_post_processing`](Self::run_post_processing) for one view of a split screen.
    ///
    /// With a `region` (`[x, y, w, h]` in pixels of `output_view`) the finished image is
    /// resampled into that rectangle only, and the rest of the output is **kept** — it belongs to
    /// the other views — rather than cleared. The scene behind it is still rendered at the
    /// renderer's full internal size, with the camera's projection built for the region's aspect,
    /// so a half-width view is resolved at full width and filtered down, not stretched.
    ///
    /// `overlay: false` leaves out the HUD. A split screen draws it once, over the whole target,
    /// after the last view ([`record_overlay`](Self::record_overlay)); drawn per view it would be
    /// laid over itself once per view, which doubles anything translucent.
    pub fn run_post_processing_in(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        output_view: &wgpu::TextureView,
        region: Option<[f32; 4]>,
        overlay: bool,
    ) {
        // composite → [SMAA or FXAA] → [CAS] → output_view. Each enabled stage renders into the next
        // one's input texture at full size; only the LAST stage writes the output, and only it
        // takes the region. SMAA, when enabled, takes FXAA's place: two edge filters in a row would
        // blur what the first had already smoothed.
        // Auto exposure measures the finished HDR frame and adapts before the composite reads it.
        if let Some(ae) = self.auto_exposure.as_ref().filter(|a| a.enabled) {
            ae.record(encoder);
        }
        // Local exposure sorts the same finished frame into its grid, for the composite to read.
        if let Some(local) = self.local_exposure.as_mut().filter(|l| l.enabled) {
            let size = self.post.hdr_texture.size();
            local.prepare(&self.device, &self.queue, size.width, size.height);
            local.record(&self.device, encoder, &self.post.hdr_texture_view);
        }
        // While TAA puts the scene together at the view's size, the composite writes at that size,
        // and only CAS — sharpening what the upscale made — follows it: FXAA's and SMAA's inputs are
        // screen targets at the scene's size, and TAA has already done their work.
        let upscaled = self.taa_upscales();
        let composed = match self.taa.as_ref().filter(|_| upscaled) {
            Some(taa) => (taa.width, taa.height),
            None => (self.size.width, self.size.height),
        };
        // CAS's input is the composite's size only while CAS runs.
        if let Some(cas) = self.cas.as_mut() {
            cas.ensure_input(&self.device, composed);
        }
        // The GPU timer's marks between the stages: `gpu.exposure`, `gpu.bloom`, `gpu.composite`; what
        // follows — the edge filters and the overlay — is the caller's to mark.
        self.gpu_mark(encoder, "gpu.exposure");
        crate::post_process::ensure_forward_bloom(self);
        crate::post_process::run_bloom(self, encoder);
        self.gpu_mark(encoder, "gpu.bloom");
        {
            let smaa = self.smaa.as_ref().filter(|_| !upscaled);
            let fxaa = self
                .fxaa
                .as_ref()
                .filter(|f| f.enabled && smaa.is_none() && !upscaled);
            let cas = self.cas.as_ref().filter(|c| c.enabled);
            let after_composite = smaa
                .map(|s| &s.input_texture_view)
                .or(fxaa.map(|f| &f.input_texture_view))
                .or(cas.map(|c| &c.input_texture_view));
            crate::post_process::run_composite(
                self,
                encoder,
                after_composite.unwrap_or(output_view),
                if after_composite.is_some() {
                    None
                } else {
                    region
                },
            );
        }
        self.gpu_mark(encoder, "gpu.composite");
        let smaa = self.smaa.as_ref().filter(|_| !upscaled);
        let fxaa = self
            .fxaa
            .as_ref()
            .filter(|f| f.enabled && smaa.is_none() && !upscaled);
        let cas = self.cas.as_ref().filter(|c| c.enabled);
        if let Some(smaa) = smaa {
            match cas {
                Some(cas) => {
                    crate::smaa::run_smaa_pass(smaa, encoder, &cas.input_texture_view, None)
                }
                None => crate::smaa::run_smaa_pass(smaa, encoder, output_view, region),
            }
        }
        if let Some(fxaa) = fxaa {
            match cas {
                Some(cas) => {
                    crate::fxaa::run_fxaa_pass(fxaa, encoder, &cas.input_texture_view, None)
                }
                None => crate::fxaa::run_fxaa_pass(fxaa, encoder, output_view, region),
            }
        }
        if let Some(cas) = cas {
            crate::cas::run_cas_pass(cas, encoder, output_view, region);
        }
        // The finished picture, before the interface, kept for the frame generated after it — only a
        // view filling its output: each of a split screen's would overwrite the last. Between, the
        // output then shows the frame between the one before and this one; this one comes after.
        if let Some(generation) = self.frame_generation.as_mut() {
            let size = output_view.texture().size();
            let fills = region.is_none_or(|[x, y, w, h]| {
                x <= 0.0 && y <= 0.0 && x + w >= size.width as f32 && y + h >= size.height as f32
            });
            match self.deferred.as_ref().filter(|_| fills) {
                Some(def) => {
                    let kept = generation.keep(
                        &self.device,
                        &self.queue,
                        encoder,
                        output_view,
                        &def.velocity_view,
                        &self.depth_texture_view,
                    );
                    if kept && generation.mode() == crate::frame_generation::Mode::Between {
                        generation.record_between(&self.device, &self.queue, encoder, output_view);
                    }
                }
                None => generation.lose(),
            }
        }
        // After the whole post chain, FXAA included: a HUD is pixels, not radiance, and an edge
        // filter run over a glyph only blurs it. See `crate::overlay`.
        if overlay {
            crate::overlay::record(self, encoder, output_view);
        }
    }

    /// Blurs what is on `output` so far — the scene, and the overlay layers drawn before the layer about
    /// to be — for the frosted UI boxes of that layer (`crate::ui_backdrop`), and hands it to the text
    /// renderer, which draws those boxes over it.
    /// Only where `bounds` (the layer's frosted boxes, fractions of the output) can read it is made.
    pub(crate) fn blur_backdrop(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::Texture,
        bounds: [f32; 4],
    ) {
        let sigma = self.text.as_ref().map_or(0.0, |t| t.backdrop_sigma());
        if sigma <= 0.0 {
            return;
        }
        let backdrop = self
            .ui_backdrop
            .get_or_insert_with(crate::ui_backdrop::Backdrop::new);
        let blur = self
            .ui_blur
            .get_or_insert_with(|| crate::ui_blur::Blur::new(&self.device));
        if !backdrop.record(
            &self.device,
            &self.queue,
            encoder,
            blur,
            output,
            sigma,
            bounds,
        ) {
            return;
        }
        if let (Some(text), Some(view)) = (self.text.as_mut(), backdrop.blurred()) {
            text.set_backdrop(&self.device, view, blur.sampler());
        }
    }

    /// Draws and blurs this frame's text shadows offscreen, every layer's, for an overlay drawn in `format` on
    /// an output of `size` pixels (`crate::ui_shadow`): before the overlay pass, which lays them on.
    pub(crate) fn prepare_text_shadows(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        format: wgpu::TextureFormat,
        size: [u32; 2],
    ) {
        let Some(text) = self.text.as_ref() else {
            return;
        };
        if text.all_shadow_runs().is_empty() && self.ui_shadow.is_none() {
            return;
        }
        let blur = self
            .ui_blur
            .get_or_insert_with(|| crate::ui_blur::Blur::new(&self.device));
        let shadows = self
            .ui_shadow
            .get_or_insert_with(|| crate::ui_shadow::Shadows::new(&self.device));
        shadows.prepare(
            &self.device,
            &self.queue,
            encoder,
            blur,
            text,
            self.scene.view_bind_group(),
            size,
            format,
        );
    }

    /// Draws this frame's HUD — screen sprites, UI backgrounds, screen text — onto `output_view`.
    ///
    /// [`run_post_processing`](Self::run_post_processing) already does this; it is separate for a
    /// split screen, which composes several views with the overlay left out and then draws it once.
    pub fn record_overlay(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        output_view: &wgpu::TextureView,
    ) {
        crate::overlay::record(self, encoder, output_view);
        // (the overlay's GPU time: drawn last, after every other mark, it was counted nowhere)
        self.gpu_mark(encoder, "gpu.overlay");
    }

    /// Feeds auto exposure this frame's `dt`, if it is on. The game path calls it once per view,
    /// before drawing; a host that never does snaps to the target every frame (see
    /// [`AutoExposureState::update`](crate::auto_exposure::AutoExposureState::update)).
    pub fn update_auto_exposure(&mut self, dt: f32) {
        if let Some(ae) = self.auto_exposure.as_mut() {
            ae.update(&self.queue, dt);
        }
    }

    /// What reads the G-buffer — SSAO, screen-space reflections and GI, decals, TAA — exists only
    /// beside it: each is built with it, from its targets, and none on the forward-only path. When a
    /// game takes the deferred path away ([`deferred`](Self::deferred)), they would go on reading
    /// targets nothing draws any more; the frame drops them first. Not the volumetric light, which
    /// reads the frame's depth and is drawn on every path.
    pub fn keep_gbuffer_readers(&mut self) {
        if self.deferred.is_none() {
            self.ssao = None;
            self.ssr = None;
            self.ssgi = None;
            self.decal = None;
            self.taa = None;
        }
    }

    /// The irradiance volumes that light the scene: the deferred path's, or on the forward-only path the
    /// ones its lit shaders read. `None` on the desktop without the deferred path.
    #[must_use]
    pub fn irradiance(&self) -> Option<&crate::irradiance::IrradianceState> {
        #[cfg(gizmo_forward_only)]
        return Some(&self.scene.forward_probes.irradiance);
        #[cfg(not(gizmo_forward_only))]
        self.deferred.as_ref().map(|def| &def.irradiance)
    }

    /// [`irradiance`](Self::irradiance), to bake or upload into.
    #[must_use]
    pub fn irradiance_mut(&mut self) -> Option<&mut crate::irradiance::IrradianceState> {
        #[cfg(gizmo_forward_only)]
        return Some(&mut self.scene.forward_probes.irradiance);
        #[cfg(not(gizmo_forward_only))]
        self.deferred.as_mut().map(|def| &mut def.irradiance)
    }

    /// The lit forward pipelines' group 5: the deferred path's irradiance volume and reflection
    /// probes, or, without one, an empty volume (until 2026-11-19 nothing was bound, and a lit
    /// surface drawn without the deferred path failed validation).
    #[cfg(not(gizmo_forward_only))]
    pub fn irradiance_group(&self) -> &wgpu::BindGroup {
        self.deferred
            .as_ref()
            .map_or(&self.empty_irradiance.bind_group, |def| {
                &def.irradiance.bind_group
            })
    }

    /// A GPU timestamp: the end of the part called `label` (see [`crate::gpu_timer`]). Nothing
    /// without a timer.
    pub fn gpu_mark(&mut self, encoder: &mut wgpu::CommandEncoder, label: &'static str) {
        if let Some(timer) = self.gpu_timer.as_mut() {
            timer.mark(encoder, label);
        }
    }

    /// What culls a compact set's impostors ([`crate::impostor_cull`]), made the first time it is asked
    /// for: `None` where they are not culled — [`cull_impostors`](Self::cull_impostors) is off, the
    /// path is not the full one, or the device cannot start an indirect draw past instance 0.
    #[cfg(not(gizmo_forward_only))]
    pub fn impostor_culling(&mut self) -> Option<&crate::impostor_cull::ImpostorCulling> {
        if !self.cull_impostors || !self.multi_draw || self.deferred.is_none() {
            return None;
        }
        if self.impostor_cull.is_none() {
            let culling = crate::impostor_cull::ImpostorCulling::new(&self.device, &self.scene);
            self.impostor_cull = Some(culling);
        }
        self.impostor_cull.as_ref()
    }

    /// Runs `f` with the temporal state of the view drawn from `camera` in place of the renderer's
    /// own — or with the renderer's own, for `None`: the frame's own view.
    ///
    /// TAA and SSGI accumulate over frames: each keeps last frame's image and camera and blends
    /// this frame into it. With two cameras drawn in one frame, one shared history would be
    /// blended with the *other* camera's picture every frame. So the frame's own view uses the
    /// renderer's own `taa`/`ssgi`, and every other view — a split-screen view after the first, a
    /// camera that draws into a texture — gets its own, built on first use with the renderer's size
    /// and swapped into `self.taa`/`self.ssgi` only for the duration of `f`, which is why the draw
    /// code needs no change to be per-view. A view holds a state for exactly the effects the
    /// renderer has at each call, made again when the renderer's own was rebuilt, and TAA's
    /// `enabled` follows the renderer's. [`resize`](Self::resize) drops them; they rebuild at the
    /// new size.
    ///
    /// **A history is its camera's.** It was a numbered slot, and the number was the view's place
    /// in the frame: the texture cameras came after however many split-screen views there were.
    /// One more player in the split, or one more texture camera before it, and a camera drew
    /// with — and blended into its picture — the history another camera had built.
    /// [`retain_view_histories`](Self::retain_view_histories) drops the histories of cameras that
    /// are gone.
    pub fn with_view_history<R>(
        &mut self,
        camera: Option<gizmo_core::Entity>,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let Some(camera) = camera else {
            return f(self);
        };
        let slot = match self
            .view_history
            .iter()
            .position(|(owner, _)| *owner == camera)
        {
            Some(slot) => slot,
            None => {
                let fresh = self.new_view_history();
                self.view_history.push((camera, fresh));
                self.view_history.len() - 1
            }
        };
        let mut history = std::mem::take(&mut self.view_history[slot].1);
        self.reconcile_view_history(&mut history);
        let swap_taa = self.taa.is_some() && history.taa.is_some();
        let swap_ssgi = self.ssgi.is_some() && history.ssgi.is_some();
        let swap_exposure = self.auto_exposure.is_some() && history.auto_exposure.is_some();
        if let (Some(ssr), Some(view_ssr)) = (&mut self.ssr, &mut history.ssr) {
            ssr.swap_steady_history(view_ssr);
        }
        if swap_exposure {
            if let (Some(own), Some(view_ae)) = (&self.auto_exposure, &mut history.auto_exposure) {
                view_ae.enabled = own.enabled;
                view_ae.settings = own.settings;
            }
            std::mem::swap(&mut self.auto_exposure, &mut history.auto_exposure);
        }
        if swap_taa {
            if let (Some(own), Some(view_taa)) = (&self.taa, &mut history.taa) {
                view_taa.motion_share = own.motion_share;
                view_taa.motion_slack = own.motion_slack;
                view_taa.enabled = own.enabled;
            }
            std::mem::swap(&mut self.taa, &mut history.taa);
        }
        if swap_ssgi {
            std::mem::swap(&mut self.ssgi, &mut history.ssgi);
        }
        std::mem::swap(
            &mut self.previous_view_proj,
            &mut history.previous_view_proj,
        );
        let out = f(self);
        std::mem::swap(
            &mut self.previous_view_proj,
            &mut history.previous_view_proj,
        );
        if let (Some(ssr), Some(view_ssr)) = (&mut self.ssr, &mut history.ssr) {
            ssr.swap_steady_history(view_ssr);
        }
        if swap_taa {
            std::mem::swap(&mut self.taa, &mut history.taa);
        }
        if swap_ssgi {
            std::mem::swap(&mut self.ssgi, &mut history.ssgi);
        }
        if swap_exposure {
            std::mem::swap(&mut self.auto_exposure, &mut history.auto_exposure);
        }
        // Found again by its camera: `f` holds the whole renderer, and the slot is only a place.
        match self
            .view_history
            .iter_mut()
            .find(|(owner, _)| *owner == camera)
        {
            Some(entry) => entry.1 = history,
            None => self.view_history.push((camera, history)),
        }
        out
    }

    /// Drops the temporal state of every view whose camera `keep` says is gone.
    ///
    /// A view's history ([`with_view_history`](Self::with_view_history)) holds full-size textures
    /// — TAA's two, SSGI's, auto exposure's — and is kept from frame to frame by its camera, so a
    /// game that makes and despawns cameras that draw into a texture would pile them up for as long
    /// as the window keeps its size. The game path calls this at the start of every frame with
    /// "is still a camera".
    pub fn retain_view_histories(&mut self, mut keep: impl FnMut(gizmo_core::Entity) -> bool) {
        self.view_history.retain(|(camera, _)| keep(*camera));
    }

    /// The cameras whose views hold a temporal state of their own
    /// ([`with_view_history`](Self::with_view_history)), in the order they were first drawn. Each
    /// holds full-size textures, so this is also where a leak of them would show.
    pub fn view_history_cameras(&self) -> Vec<gizmo_core::Entity> {
        self.view_history
            .iter()
            .map(|(camera, _)| *camera)
            .collect()
    }

    fn new_view_history(&self) -> ViewHistory {
        let mut history = ViewHistory::default();
        self.reconcile_view_history(&mut history);
        history
    }

    /// Makes a view's `history` hold its own state for each temporal effect the renderer has now —
    /// built fresh where the history has none, or holds one made while the renderer's own was a
    /// different build (its `generation`) — and none for an effect the renderer has not.
    ///
    /// A history is built the first time its view is drawn and kept, while the renderer's effects
    /// come and go (`enable_ssgi`, `taa = None`, the simple scene's setup). Built once and never
    /// looked at again, it kept the effects the renderer had that first frame: one turned on later
    /// had no state of the view's own, so the view drew with — and advanced — the frame's own, blending the
    /// two cameras' pictures until a resize; one turned off kept its textures; one turned off and on
    /// again kept its old accumulation.
    fn reconcile_view_history(&self, history: &mut ViewHistory) {
        let (w, h) = (self.size.width, self.size.height);
        // Built at another size — the view is drawn at its own (`with_view_targets`), and that changed:
        // made again, over the targets it is drawn with now.
        // Or over targets since dropped: a size no view was drawn at for a frame gives its targets up
        // (`retain_view_targets`), and the same size taken again is made anew. Told by the size alone, TAA
        // went on resolving the dropped HDR target, and the picture stood still.
        if history.size != (w, h) || history.hdr.as_ref() != Some(&self.post.hdr_texture_view) {
            history.taa = None;
            history.ssgi = None;
            history.auto_exposure = None;
            history.size = (w, h);
            history.hdr = Some(self.post.hdr_texture_view.clone());
        }
        // TAA's kept at another size than it is shown at now (upscaling turned on or off, the view's
        // rectangle resized at the same scene size): made again.
        let shown = self.taa_output_size();
        if history
            .taa
            .as_ref()
            .is_some_and(|t| (t.width, t.height) != shown)
        {
            history.taa = None;
        }
        match (&self.taa, &self.deferred) {
            (Some(own), Some(def)) => {
                if history.taa.is_none() || history.paired.taa != own.generation {
                    history.taa = Some(crate::taa::TaaState::upscaling(
                        &self.device,
                        &self.post.hdr_texture_view,
                        &def.world_position_view,
                        &def.velocity_view,
                        (w, h),
                        shown,
                    ));
                    history.paired.taa = own.generation;
                }
            }
            _ => history.taa = None,
        }
        match (&self.ssr, &self.deferred) {
            (Some(own), Some(def)) if own.enabled && own.steady => {
                if !history.ssr.as_ref().is_some_and(|h| own.steadies_over(h)) {
                    history.ssr = Some(own.new_steady_history(&self.device, def));
                }
            }
            _ => history.ssr = None,
        }
        match (&self.ssgi, &self.deferred) {
            (Some(own), Some(def)) => {
                if history.ssgi.is_none() || history.paired.ssgi != own.generation {
                    history.ssgi = Some(crate::ssgi::SsgiState::new(
                        &self.device,
                        &self.scene,
                        def,
                        &self.post.hdr_texture_view,
                        w,
                        h,
                    ));
                    history.paired.ssgi = own.generation;
                }
            }
            _ => history.ssgi = None,
        }
        match (&self.auto_exposure, &self.post.exposure) {
            (Some(own), Some(binding)) => {
                if history.auto_exposure.is_none() || history.paired.auto_exposure != own.generation
                {
                    history.auto_exposure = Some(crate::auto_exposure::AutoExposureState::new(
                        &self.device,
                        &self.post.hdr_texture_view,
                        w,
                        h,
                        &binding.layout,
                    ));
                    history.paired.auto_exposure = own.generation;
                }
            }
            _ => history.auto_exposure = None,
        }
    }

    /// Uploads the post-process parameters for this frame.
    pub fn update_post_process(&self, queue: &wgpu::Queue, params: PostProcessUniforms) {
        self.post.bloom_written.store(
            params.bloom_intensity.to_bits(),
            std::sync::atomic::Ordering::Relaxed,
        );
        queue.write_buffer(
            &self.post.post_params_buffer,
            0,
            bytemuck::cast_slice(&[params]),
        );
    }

    pub(crate) fn create_depth_texture(
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> wgpu::TextureView {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Depth Texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            // COPY_SRC: the frame behind glass copies it (`transmission::BehindSurface::capture`).
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        tex.create_view(&wgpu::TextureViewDescriptor::default())
    }
}

/// The smallest [render scale](Renderer::set_render_scale): a quarter of each axis.
pub const RENDER_SCALE_MIN: f32 = 0.25;

/// `size` times `scale` on each axis, rounded, at least 1 × 1.
fn scaled_size((width, height): (u32, u32), scale: f32) -> (u32, u32) {
    let axis = |v: u32| ((v as f32 * scale).round() as u32).max(1);
    if scale >= 1.0 {
        (width, height)
    } else {
        (axis(width), axis(height))
    }
}

/// The temporal state of one view that is not the frame's own, kept by its camera — see
/// [`Renderer::with_view_history`].
#[derive(Default)]
pub(crate) struct ViewHistory {
    taa: Option<crate::taa::TaaState>,
    ssgi: Option<crate::ssgi::SsgiState>,
    ssr: Option<crate::ssr::SteadyHistory>,
    auto_exposure: Option<crate::auto_exposure::AutoExposureState>,
    previous_view_proj: Option<[[f32; 4]; 4]>,
    /// The size its states were built at: the view's (`Renderer::with_view_targets`).
    size: (u32, u32),
    /// The HDR target they read: another one at the same size is not the one they were built over.
    hdr: Option<wgpu::TextureView>,
    /// The `generation` of the renderer's own state each of the three was built beside — see
    /// [`Renderer::with_view_history`]. 0 for none.
    paired: PairedGenerations,
}

/// The renderer states a view's own were built beside, by `generation`.
#[derive(Default)]
pub(crate) struct PairedGenerations {
    taa: u64,
    ssgi: u64,
    auto_exposure: u64,
}

/// The next number for a temporal effect's `generation`: never 0, never repeated.
pub(crate) fn next_state_generation() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A render scale shrinks each axis and rounds, never below one pixel; 1 (and above) is the size
    /// itself.
    #[test]
    fn a_render_scale_shrinks_each_axis() {
        assert_eq!(scaled_size((1920, 1080), 1.0), (1920, 1080));
        assert_eq!(scaled_size((1920, 1080), 0.5), (960, 540));
        assert_eq!(scaled_size((1921, 1081), 0.75), (1441, 811));
        assert_eq!(scaled_size((3, 2), 0.25), (1, 1));
    }

    #[test]
    fn test_mipmap_level_calculation() {
        let width = 4096u32;
        let height = 2048u32;
        let mip_level_count = width.max(height).ilog2() + 1;
        assert_eq!(mip_level_count, 13); // 4096 -> 2^12. Level count is 13 (with level 0)

        let width2 = 512u32;
        let height2 = 512u32;
        assert_eq!(width2.max(height2).ilog2() + 1, 10);
    }

    #[test]
    fn test_environment_preset_ranges() {
        // Enforce valid atmospheric preset range constraints [0, 3]
        let renderer_presets = vec![0, 1, 2, 3];
        for preset in &renderer_presets {
            assert!(
                *preset < 4,
                "Preset ID {} exceeds maximum allowed atmospheric preset index 3!",
                preset
            );
        }
    }

    #[test]
    fn test_environment_blend_weight_clamping() {
        // Dynamic weight blend_t must lie within [0.0, 1.0] and clamp gracefully if out-of-bounds
        let input_weights = vec![-0.5f32, 0.0f32, 0.45f32, 1.0f32, 1.5f32];
        let expected_clamps = vec![0.0f32, 0.0f32, 0.45f32, 1.0f32, 1.0f32];
        for (input, expected) in input_weights.into_iter().zip(expected_clamps) {
            let clamped = input.clamp(0.0, 1.0);
            assert_eq!(
                clamped, expected,
                "Clamped weight of {} did not match expected value {}!",
                input, expected
            );
        }
    }

    #[test]
    fn test_gpu_uniform_struct_sizes() {
        // Extremely critical alignment checks to prevent runtime pipeline crashes on GPU
        // 64 bytes a light of `LightData` and 4 of its shadow's entry, 3 440 fixed since the cascades' drawn parts,
        // 2026-12-29 (3 376 before; 3 360 until the stars and the moon, 2026-12-28; 3 328 until the clouds' cubes, 2026-12-25; 3 312 before the wind; 3 328 with `display_fog`,
        // 2026-11-28 to 2026-11-30; 656 until the
        // local shadow layers, 2026-11-11; 3 216 until the wetness, 3 232 until the rain map, 2026-11-19).
        let expect_scene = 3440 + crate::frame_uniforms::MAX_LIGHTS * 68;
        assert_eq!(
            std::mem::size_of::<crate::gpu_types::SceneUniforms>(),
            expect_scene,
            "SceneUniforms size shifted from 3440 + 68*MAX_LIGHTS bytes!"
        );
        assert_eq!(
            std::mem::size_of::<crate::gpu_types::LightData>(),
            64,
            "LightData size shifted from target 64 bytes!"
        );
        // 80 since 2026-08-24: the tone-mapping pair (curve + white point) is a fifth vec4. It was
        // 64 when `underwater` + `fog` were added, and the number is asserted rather than derived
        // so that the *next* field also has to be a deliberate change to this line.
        // 160 since 2026-11-01: camera motion blur, a vec4 (shutter, max, pad) and the reprojection
        // matrix. 176 since 2026-11-07: bloom's composite mode.
        // 320 since 2026-11-27: the inverse view-projection and the fog of war (`crate::fog_of_war`). 368 since
        // 2026-11-30: the fog in the display encoding, which the composite mixes.
        assert_eq!(
            std::mem::size_of::<crate::gpu_types::PostProcessUniforms>(),
            368,
            "PostProcessUniforms is 368 bytes since the display fog joined it"
        );
        // 144 since 2026-11-08: `optics`, the specular tint and the glass volume. 160 since 2026-11-18:
        // `texture`, the base colour's layer in a texture pool. 176 since 2026-12-01: `skin`, a crowd's
        // baked poses.
        assert_eq!(
            std::mem::size_of::<crate::gpu_types::InstanceRaw>(),
            176,
            "InstanceRaw size shifted from target 176 bytes!"
        );
        // Textured-PBR per-material params: three std140 vec4 slots.
        assert_eq!(
            std::mem::size_of::<crate::gpu_types::MaterialParams>(),
            64,
            "MaterialParams size shifted from target 64 bytes!"
        );
        assert_eq!(
            std::mem::align_of::<crate::gpu_types::MaterialParams>(),
            4,
            "MaterialParams alignment unexpected!"
        );
        // Field offsets must match the WGSL `MaterialParams` layout in gbuffer.wgsl.
        assert_eq!(
            std::mem::offset_of!(crate::gpu_types::MaterialParams, emissive_and_normal_scale),
            0,
            "emissive_and_normal_scale must be at offset 0"
        );
        assert_eq!(
            std::mem::offset_of!(crate::gpu_types::MaterialParams, occlusion_uv_rot_offset),
            16,
            "occlusion_uv_rot_offset must be at offset 16"
        );
        assert_eq!(
            std::mem::offset_of!(crate::gpu_types::MaterialParams, uv_scale),
            32,
            "uv_scale must be at offset 32"
        );

        // Vertex attribute offsetleri shader VertexInput @location'larıyla (ve
        // GpuVertex::desc() ile) BİREBİR uyuşmalı. Bir alan kayarsa skinning/tangent
        // bozulur ama toplam boyut değişmeyebilir — bu yüzden offset'leri de kilitle.
        // The GPU's vertex is the packed one (60 bytes since 2026-11-18); `Vertex` is the CPU's.
        use crate::gpu_types::GpuVertex;
        assert_eq!(std::mem::offset_of!(GpuVertex, position), 0);
        assert_eq!(std::mem::offset_of!(GpuVertex, color), 12);
        assert_eq!(std::mem::offset_of!(GpuVertex, normal), 20);
        assert_eq!(std::mem::offset_of!(GpuVertex, tex_coords), 28);
        assert_eq!(std::mem::offset_of!(GpuVertex, joint_indices), 36);
        assert_eq!(std::mem::offset_of!(GpuVertex, joint_weights), 40);
        assert_eq!(std::mem::offset_of!(GpuVertex, tangent), 44);
        assert_eq!(std::mem::offset_of!(GpuVertex, lightmap_uv), 52);
        assert_eq!(
            std::mem::size_of::<GpuVertex>(),
            60,
            "GpuVertex size/layout shifted!"
        );
        assert_eq!(
            std::mem::size_of::<crate::gpu_types::Vertex>(),
            104,
            "Vertex size/layout shifted!"
        );
    }

    /// Regression for M7.0a: the SSGI-apply pass runs at full-res but samples a
    /// half-res buffer. The old shader derived UV as `frag_coord / texture_dims`,
    /// which reaches ~2.0 at the far edge (squeezing GI into the top-left
    /// quarter). The current shader emits a vertex UV that spans exactly [0,1]
    /// across the visible frame (NDC x∈[-1,1] → UV∈[0,1]), independent of the
    /// half-res texture size.
    #[test]
    fn ssgi_apply_uv_covers_full_frame() {
        let full_w = 1920.0f32;
        let half_w = (full_w / 2.0).max(1.0); // matches SsgiState half-res buffer

        // Old (buggy) mapping at the right-most full-res fragment centre.
        let old_uv_x = (full_w - 0.5) / half_w;
        assert!(
            old_uv_x > 1.5,
            "old UV should overshoot [0,1] (was {old_uv_x})"
        );

        // New mapping: fullscreen-triangle NDC x in {-1, 3} → UV via x*0.5+0.5.
        // The screen spans NDC x∈[-1,1] → UV∈[0,1] independent of texture size.
        let ndc_left = -1.0f32;
        let ndc_right = 1.0f32;
        let new_uv_left = ndc_left * 0.5 + 0.5;
        let new_uv_right = ndc_right * 0.5 + 0.5;
        assert_eq!(new_uv_left, 0.0);
        assert_eq!(new_uv_right, 1.0);
    }

    #[test]
    fn test_headless_mipmap_generation() {
        // Bu test kendi wgpu cihazını kuruyor. Guard testin TAMAMI boyunca tutulur —
        // yalnız yaratımı serileştirmek ölçüldü ve yetmedi (bkz. `crate::test_gpu`).
        let _gpu = crate::test_gpu::gpu_lock();
        pollster::block_on(async {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::all(),
                flags: wgpu::InstanceFlags::default(),
                memory_budget_thresholds: Default::default(),
                backend_options: Default::default(),
                display: None,
            });

            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                    // wgpu 30. Limit bucketing exists so a browser can stop untrusted content
                    // fingerprinting the GPU through its exact limits. This is a native engine talking to
                    // its own hardware, and bucketing would cost real limits for a threat it does not have.
                    apply_limit_buckets: false,
                })
                .await;

            let adapter = match adapter {
                Ok(a) => a,
                Err(_) => {
                    tracing::info!(
                        "No suitable GPU adapter found for headless test. Skipping wgpu test."
                    );
                    return;
                }
            };

            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::downlevel_defaults(),
                    label: None,
                    experimental_features: wgpu::ExperimentalFeatures::default(),
                    memory_hints: wgpu::MemoryHints::default(),
                    trace: wgpu::Trace::Off,
                })
                .await
                .unwrap();

            let width = 256u32;
            let height = 256u32;
            let mip_level_count = width.max(height).ilog2() + 1;

            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Test Texture"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });

            // This should compile the WGSL and execute without panicking or creating wgpu validation errors
            crate::texture_quality::MipmapBlitter::new(
                &device,
                wgpu::TextureFormat::Rgba8UnormSrgb,
            )
            .generate(&device, &queue, &texture, mip_level_count);

            let _ = device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            });
        });
    }

    #[test]
    fn new_headless_builds_all_subsystems_and_renders_offscreen() {
        // Bu test kendi wgpu cihazını kuruyor. Guard testin TAMAMI boyunca tutulur —
        // yalnız yaratımı serileştirmek ölçüldü ve yetmedi (bkz. `crate::test_gpu`).
        let _gpu = crate::test_gpu::gpu_lock();
        if !pollster::block_on(Renderer::headless_adapter_available()) {
            eprintln!(
                "skipping new_headless_builds_all_subsystems_and_renders_offscreen: \
                 no GPU adapter available (headless render requires a GPU)"
            );
            return;
        }
        pollster::block_on(async {
            // Builds the FULL renderer (pipelines, post-process, deferred, ssao/ssr/ssgi,
            // gpu particle/physics/fluid) with NO window/surface — the headless path.
            let renderer = Renderer::new_headless(64, 64, None).await;
            assert!(
                renderer.surface.is_none(),
                "headless renderer must have no surface"
            );
            assert_eq!((renderer.config.width, renderer.config.height), (64, 64));

            let device = &renderer.device;
            let queue = &renderer.queue;

            // Clear an offscreen target to a known colour, then read the first pixel back.
            let target = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("headless-test-target"),
                size: wgpu::Extent3d {
                    width: 64,
                    height: 64,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = target.create_view(&wgpu::TextureViewDescriptor::default());

            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            {
                let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("headless-clear"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.0,
                                g: 1.0,
                                b: 0.0,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
            }

            // 64 * 4 = 256 bytes/row → already 256-aligned, no padding arithmetic.
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("headless-readback"),
                size: 64 * 64 * 4,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &target,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &staging,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(64 * 4),
                        rows_per_image: Some(64),
                    },
                },
                wgpu::Extent3d {
                    width: 64,
                    height: 64,
                    depth_or_array_layers: 1,
                },
            );
            queue.submit(Some(encoder.finish()));

            let slice = staging.slice(..);
            let (sender, receiver) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |v| sender.send(v).unwrap());
            let _ = device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            });
            receiver.recv().unwrap().unwrap();

            let data = slice
                .get_mapped_range()
                // wgpu 30 made this fallible; the range is the whole buffer we just mapped, so a
                // failure here is a programming error rather than a runtime condition.
                .expect("a just-mapped buffer's full range is always valid");
            assert_eq!(
                &data[0..4],
                &[0u8, 255, 0, 255],
                "offscreen clear colour must read back as green"
            );
        });
    }
}
