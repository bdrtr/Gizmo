use super::*;

/// The upper bound on the internal render resolution on the web. Rendering a 4K/Retina canvas at
/// full resolution would destroy performance, so it is capped to this with the aspect ratio
/// preserved and the result scaled back to 100 % by CSS (a deliberate quality/performance
/// trade). **A no-op on native** (it returns its input verbatim) — it only applies to the wasm
/// target.
///
/// `Renderer::new` AND `Renderer::resize` both go through this one function; otherwise the first
/// `Resized` event (when the browser canvas grows) would silently break through the cap.
pub(crate) fn cap_web_render_size(
    size: winit::dpi::PhysicalSize<u32>,
) -> winit::dpi::PhysicalSize<u32> {
    cap_render_size(size, default_render_budget())
}

/// The render budget a renderer starts with: the reduced path's (web 640 × 360, Android 1280 × 720 worth
/// of pixels), none on the desktop. A game sets its own with `Renderer::set_render_budget`.
pub(crate) fn default_render_budget() -> Option<u32> {
    cfg!(gizmo_forward_only).then_some(FORWARD_ONLY_RENDER_PIXELS)
}

/// `size` within `budget` pixels (aspect kept); a canvas with no size yet is taken as 1280 × 720.
pub(crate) fn cap_render_size(
    mut size: winit::dpi::PhysicalSize<u32>,
    budget: Option<u32>,
) -> winit::dpi::PhysicalSize<u32> {
    // Boş boyut (WASM'da canvas 0x0 olabilir) → en az 1x1 garanti (native'de de güvenli).
    if size.width == 0 || size.height == 0 {
        size = winit::dpi::PhysicalSize::new(1280, 720);
    }
    match budget {
        Some(b) => within_pixel_budget(size, b),
        None => size,
    }
}

/// The web's render budget, in pixels: what a 640 × 360 frame costs.
pub(crate) const WEB_RENDER_PIXELS: u32 = 640 * 360;

/// An Android app's render budget: what a 1280 × 720 frame costs, four times the web's. The
/// browser's budget is set by what a page can spend beside everything else a browser does; an app
/// has the GPU to itself, and at the web's 640 × 360 an upright phone (1080 × 2400) showed a frame
/// of 328 × 701 stretched 3.3 times — soft edges and blurred text.
pub(crate) const ANDROID_RENDER_PIXELS: u32 = 1280 * 720;

/// The budget this target's reduced path renders at. Chosen with `cfg!` rather than two `#[cfg]`
/// items, so both budgets are named on every target and neither needs a dead-code allowance.
const FORWARD_ONLY_RENDER_PIXELS: u32 = if cfg!(target_os = "android") {
    ANDROID_RENDER_PIXELS
} else {
    WEB_RENDER_PIXELS
};

/// `size` scaled down, aspect kept, until it has at most `budget` pixels.
///
/// The cap used to be "640 wide or 360 tall, whichever binds", which is a budget only for a
/// landscape window: a phone held upright (1080 × 2024) was cut to 192 × 360 — a sixth of the
/// pixels a landscape window got, stretched over a screen three times taller. The same pixel
/// count for any shape gives it 350 × 657.
#[cfg_attr(not(gizmo_forward_only), allow(dead_code))]
pub(crate) fn within_pixel_budget(
    size: winit::dpi::PhysicalSize<u32>,
    budget: u32,
) -> winit::dpi::PhysicalSize<u32> {
    let pixels = size.width as f64 * size.height as f64;
    if pixels <= budget as f64 {
        return size;
    }
    let scale = (budget as f64 / pixels).sqrt();
    winit::dpi::PhysicalSize::new(
        ((size.width as f64 * scale) as u32).max(1),
        ((size.height as f64 * scale) as u32).max(1),
    )
}

/// A renderer begun on a window ([`Renderer::start`]): what touches the window, done, and the GPU to
/// build the rest on.
pub struct RendererStart {
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    gpu: RendererGpu,
}

/// The device a [`RendererStart`] made, with the surface's configuration and size: everything
/// [`build`](Self::build) needs, and nothing of the window. `Send`, so it can be built on another
/// thread while the window stays with its own.
pub struct RendererGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    size: winit::dpi::PhysicalSize<u32>,
}

impl RendererStart {
    /// Builds the rest — every pipeline — and gives the renderer its surface.
    #[must_use]
    pub fn build(self) -> Renderer {
        let mut renderer = self.gpu.build();
        renderer.attach_surface(self.instance, Some(self.surface));
        renderer
    }

    /// The instance and the surface, to keep with the window, and the GPU to build on
    /// ([`RendererGpu::build`]) — elsewhere, while the window's thread goes on answering. The two
    /// meet again in [`Renderer::attach_surface`].
    #[must_use]
    pub fn split(self) -> (wgpu::Instance, wgpu::Surface<'static>, RendererGpu) {
        (self.instance, self.surface, self.gpu)
    }
}

impl RendererGpu {
    /// Every pipeline and pass, on this device: a renderer with no surface yet
    /// ([`Renderer::attach_surface`]).
    #[must_use]
    pub fn build(self) -> Renderer {
        Renderer::finish_construction(self.device, self.queue, None, self.config, self.size)
    }
}

impl Renderer {
    /// Gives a renderer built from a [`RendererGpu`] the instance and the surface it was begun with —
    /// `None` where the window went while it was being built ([`suspend_surface`](Self::suspend_surface)
    /// then, and [`resume_surface`](Self::resume_surface) when there is one again). The surface is
    /// configured already ([`start`](Self::start)).
    pub fn attach_surface(
        &mut self,
        instance: wgpu::Instance,
        surface: Option<wgpu::Surface<'static>>,
    ) {
        self.instance = Some(instance);
        self.surface = surface;
    }
}

impl Renderer {
    /// Builds a renderer against a window: adapter, device, surface, and every pass the platform
    /// profile allows.
    ///
    /// On the web the render resolution is capped below the window size — see
    /// `cap_web_render_size` — and the heavy passes (deferred, SSAO, SSR, SSGI) are left `None`.
    ///
    /// [`start`](Self::start) and then [`RendererStart::build`], on this thread. An app whose event
    /// loop must keep answering while the pipelines are made — Android's, which the system waits on —
    /// builds on another ([`RendererStart::split`]).
    pub async fn new(window: Arc<Window>) -> Self {
        Self::start(window).await.build()
    }

    /// The part of building a renderer that touches the window: the instance, the surface, the
    /// adapter that can draw to it, the device, and the surface configured. Quick. What is left —
    /// every pipeline, which takes an Adreno 618 some fifteen seconds — touches no window
    /// ([`RendererStart::build`]).
    pub async fn start(window: Arc<Window>) -> RendererStart {
        let size = cap_web_render_size(window.inner_size());

        #[cfg(target_arch = "wasm32")]
        let backends = wgpu::Backends::BROWSER_WEBGPU | wgpu::Backends::GL;
        // (`WGPU_BACKEND=vulkan` under Wine, whose shader compiler lacks Shader Model 5.1 resource arrays:
        // DX12 cannot build the renderer there and Vulkan can)
        #[cfg(not(target_arch = "wasm32"))]
        let backends = native_backends();

        log::info!("[Renderer] Window size: {}x{}", size.width, size.height);
        log::info!("[Renderer] Backends: {:?}", backends);

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            flags: wgpu::InstanceFlags::default(),
            memory_budget_thresholds: Default::default(),
            backend_options: Default::default(),
            display: None,
        });

        // Enumerate available adapters for diagnostic info
        #[cfg(not(target_arch = "wasm32"))]
        {
            let adapters = instance.enumerate_adapters(backends).await;
            log::info!("[Renderer] {} adapter bulundu", adapters.len());
            for (i, a) in adapters.iter().enumerate() {
                let info = a.get_info();
                log::info!(
                    "[Renderer]   Adapter {}: {} ({:?}, {:?})",
                    i,
                    info.name,
                    info.backend,
                    info.device_type
                );
            }
        }

        let surface = instance
            .create_surface(window.clone())
            .expect("Surface oluşturulamadı!");

        log::info!("[Renderer] Surface oluşturuldu, adapter aranıyor...");

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                // wgpu 30. Limit bucketing exists so a browser can stop untrusted content
                // fingerprinting the GPU through its exact limits. This is a native engine talking to
                // its own hardware, and bucketing would cost real limits for a threat it does not have.
                apply_limit_buckets: false,
            })
            .await;

        let adapter = match adapter {
            Ok(a) => {
                let info = a.get_info();
                log::info!(
                    "[Renderer] Adapter bulundu: {} ({:?})",
                    info.name,
                    info.backend
                );
                // (the GPU timer needs both: without them a frame's GPU half is not timed — say which is missing)
                let f = a.features();
                log::info!(
                    "[Renderer] GPU timestamps: TIMESTAMP_QUERY {}, TIMESTAMP_QUERY_INSIDE_ENCODERS {}, TIMESTAMP_QUERY_INSIDE_PASSES {}",
                    f.contains(wgpu::Features::TIMESTAMP_QUERY),
                    f.contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS),
                    f.contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES)
                );
                a
            }
            Err(_) => {
                log::warn!(
                    "[Renderer] Surface uyumlu adapter bulunamadı, surface'siz deneniyor..."
                );
                // Surface'siz adapter dene
                match instance
                    .request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference: wgpu::PowerPreference::HighPerformance,
                        compatible_surface: None,
                        force_fallback_adapter: false,
                        // wgpu 30. Limit bucketing exists so a browser can stop untrusted content
                        // fingerprinting the GPU through its exact limits. This is a native engine talking to
                        // its own hardware, and bucketing would cost real limits for a threat it does not have.
                        apply_limit_buckets: false,
                    })
                    .await
                {
                    Ok(a) => {
                        let info = a.get_info();
                        log::info!(
                            "[Renderer] Surface'siz adapter bulundu: {} ({:?})",
                            info.name,
                            info.backend
                        );
                        a
                    }
                    Err(_) => {
                        log::error!(
                            "[Renderer] Hiçbir adapter bulunamadı! Backends: {:?}",
                            backends
                        );
                        panic!(
                            "no graphics driver to draw with: none of {:?} has an adapter (window {}x{})",
                            backends, size.width, size.height
                        );
                    }
                }
            }
        };

        #[cfg(not(gizmo_forward_only))]
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                required_features: native_device_features(&adapter),
                required_limits: native_device_limits(&adapter),
                label: None,
                experimental_features: wgpu::ExperimentalFeatures::default(),
                memory_hints: wgpu::MemoryHints::default(),
                trace: wgpu::Trace::Off,
            })
            .await
            .unwrap();

        #[cfg(gizmo_forward_only)]
        let (device, queue) = forward_only_device(&adapter).await;

        let surface_caps = surface.get_capabilities(&adapter);
        let surface_format = surface_caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or(surface_caps.formats[0]);

        // `COPY_SRC` is what makes `capture::texture_to_png` able to read the presented frame back.
        // Requested only when the surface advertises it: on a backend that does not, asking is a
        // hard configure failure, and a screenshot facility must never be the reason a window
        // fails to open. Where it is missing, capture reports `NotCopyable` and the frame is fine.
        let mut usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        if surface_caps.usages.contains(wgpu::TextureUsages::COPY_SRC) {
            usage |= wgpu::TextureUsages::COPY_SRC;
        }
        // `TEXTURE_BINDING`, where offered, lets the UI's frosted glass read the frame where it is drawn
        // instead of copying it out first (`ui_backdrop`). Asked for on the same terms as `COPY_SRC`.
        if surface_caps
            .usages
            .contains(wgpu::TextureUsages::TEXTURE_BINDING)
        {
            usage |= wgpu::TextureUsages::TEXTURE_BINDING;
        }

        let config = wgpu::SurfaceConfiguration {
            usage,
            format: surface_format,
            width: size.width,
            height: size.height,
            // In step with the display by default. It was uncapped (`AutoNoVsync`) until 2026-11-14,
            // for the engine's own frame-time measurements, and a game paid for that: hundreds of
            // frames a second for a 60 Hz screen, and on a laptop that draws on its NVIDIA GPU and
            // shows through the AMD one, under Wayland, the compositor now and then showed a frame
            // that had not arrived — a black flash, at random, in `satranc` (gone with vsync; the
            // engine's frames were measured and none was black). A measurement that needs uncapped
            // frames asks for them (`Renderer::set_present_mode`, as `render_thread` does).
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: surface_caps.alpha_modes[0],
            // wgpu 30 made the surface's colour space explicit. `Auto` is the variant documented
            // as "reproducing wgpu's historical behavior", which is exactly what this upgrade
            // must not change: picking Srgb or a wide-gamut space here would be a rendering
            // decision smuggled in under a dependency bump.
            color_space: wgpu::SurfaceColorSpace::Auto,
            // The surface's encoded twin, where the platform lets a frame be viewed that way: the
            // overlay draws the UI through it, so the UI blends in display space, as a browser
            // composites (`crate::overlay`).
            view_formats: encoded_twin(
                surface_format,
                adapter
                    .get_downlevel_capabilities()
                    .flags
                    .contains(wgpu::DownlevelFlags::SURFACE_VIEW_FORMATS),
            ),
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        RendererStart {
            instance,
            surface,
            gpu: RendererGpu {
                device,
                queue,
                config,
                size,
            },
        }
    }

    /// Probes whether a GPU adapter is available for headless rendering.
    ///
    /// Unlike [`Renderer::new_headless`] — which panics when no adapter can be
    /// acquired (the correct fail-fast contract for a real headless render) — this
    /// never panics. It lets GPU-dependent tests skip gracefully on machines with
    /// no GPU (e.g. CI runners) instead of aborting the whole test binary.
    pub async fn headless_adapter_available() -> bool {
        headless_adapter().await.is_ok()
    }

    /// Whether the adapter that [`Self::new_headless`] would pick rasterises on the CPU.
    ///
    /// A test that only needs the *pipelines* built — which is what catches a backend's shader
    /// compiler rejecting generated HLSL or MSL — should build the renderer and go no further on
    /// one of these. A test that renders and reads pixels back should not run at all.
    ///
    /// The difference is not academic. `windows-latest` has no GPU and reports WARP, and once the
    /// D3D12 shader fix let the golden render tests get past pipeline creation, that job went from
    /// failing in twelve minutes to **still rendering at five and a half hours** — a 3072² × 4
    /// shadow-map array, software-rasterised, per test. Pipeline creation on the same runner takes
    /// seconds, so the split keeps the coverage that matters and drops the part that cannot finish.
    pub async fn headless_adapter_is_software() -> bool {
        headless_adapter()
            .await
            .map(|a| a.get_info().device_type == wgpu::DeviceType::Cpu)
            .unwrap_or(false)
    }

    /// Constructs a Renderer with **no window/surface** — every render target is an
    /// offscreen texture. Enables headless GPU servers, CI rendering and
    /// deterministic render harnesses. Shares `Renderer::finish_construction` with
    /// the windowed [`Renderer::new`], so every GPU subsystem initialises identically.
    ///
    /// `format` defaults to `Rgba8UnormSrgb` when `None`.
    /// Acquire a headless GPU device: an instance, a high-performance adapter and a device with
    /// this engine's limits. No surface, no window.
    ///
    /// Split out of [`new_headless`](Self::new_headless) so a caller that builds SEVERAL headless
    /// renderers can build them all on ONE device. That is not a micro-optimisation: creating a
    /// device per renderer is what made the golden-image tests flaky (a driver-level crash under
    /// sustained load, no panic and no test name), and what makes a long sweep die with
    /// `radv/amdgpu: Not enough memory for command submission` — measured at ~17 devices on this
    /// machine. Sharing the *renderer* carries what was set on it (fog, sky, exposure) into the next scene, though
    /// not the frames' history ([`begin_scene`](Self::begin_scene)); sharing the device carries nothing.
    pub async fn headless_device() -> (wgpu::Device, wgpu::Queue) {
        let adapter = headless_adapter()
            .await
            .expect("Headless Renderer: hiçbir GPU adapter bulunamadı");

        #[cfg(gizmo_forward_only)]
        return forward_only_device(&adapter).await;

        #[cfg(not(gizmo_forward_only))]
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                required_features: native_device_features(&adapter),
                required_limits: native_device_limits(&adapter),
                label: None,
                experimental_features: wgpu::ExperimentalFeatures::default(),
                memory_hints: wgpu::MemoryHints::default(),
                trace: wgpu::Trace::Off,
            })
            .await
            .expect("Headless Renderer: request_device başarısız")
    }

    /// Build a headless renderer on a device the caller already has.
    ///
    /// See [`headless_device`](Self::headless_device) for why this exists.
    pub fn new_headless_with_device(
        device: wgpu::Device,
        queue: wgpu::Queue,
        width: u32,
        height: u32,
        format: Option<wgpu::TextureFormat>,
    ) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            format: format.unwrap_or(wgpu::TextureFormat::Rgba8UnormSrgb),
            width,
            height,
            present_mode: wgpu::PresentMode::AutoNoVsync,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            // See the windowed config: `Auto` is the variant that reproduces wgpu's pre-30
            // behaviour, and a dependency bump is the wrong place to change how colour reaches
            // the screen — least of all in the headless path the golden tests read.
            color_space: wgpu::SurfaceColorSpace::Auto,
            // The targets an off-screen renderer draws into are made with these (`output_view_formats`).
            view_formats: encoded_twin(
                format.unwrap_or(wgpu::TextureFormat::Rgba8UnormSrgb),
                device.adapter_info().backend != wgpu::Backend::Gl,
            ),
            desired_maximum_frame_latency: 2,
        };

        let mut renderer = Self::finish_construction(
            device,
            queue,
            None,
            config,
            winit::dpi::PhysicalSize::new(width, height),
        );
        // A picture is the size it is asked for: a phone's budget is its window's.
        renderer.render_budget = None;
        renderer
    }

    /// Builds a renderer with no surface, rendering into an off-screen target of the given size.
    ///
    /// This is what the golden-image tests and the screenshot path use: everything works except
    /// presenting, and [`Renderer::surface`](crate::Renderer::surface) stays `None`.
    pub async fn new_headless(
        width: u32,
        height: u32,
        format: Option<wgpu::TextureFormat>,
    ) -> Self {
        let (device, queue) = Self::headless_device().await;
        Self::new_headless_with_device(device, queue, width, height, format)
    }

    /// Surface-agnostic tail of construction: configures the surface, builds the
    /// depth texture, all pipelines, post-process and GPU subsystems, then
    /// assembles the `Renderer`. Shared by `new` (windowed) and the forthcoming
    /// headless path so subsystem init order is identical regardless of how the
    /// surface/device were acquired.
    fn finish_construction(
        device: wgpu::Device,
        queue: wgpu::Queue,
        surface: Option<wgpu::Surface<'static>>,
        config: wgpu::SurfaceConfiguration,
        size: winit::dpi::PhysicalSize<u32>,
    ) -> Self {
        // A surface comes configured (`Renderer::start`, `attach_surface`).
        let depth_texture_view = Self::create_depth_texture(&device, config.width, config.height);

        let scene_state = crate::pipeline::build_scene_pipelines(&device, &queue);
        let post_state = crate::post_process::build_post_process_resources(
            &device,
            config.format,
            config.width,
            config.height,
            &depth_texture_view,
        );
        let gpu_particles = gpu_particles(&device, &scene_state);
        // GPU physics is OPT-IN — default `None`. When `Some`, the renderer runs its OWN
        // GPU rigid-body sim (`gpu_physics_submit_system` in `default_render_pass`), which
        // CONFLICTS with the CPU `PhysicsPlugin` (the common case) → wrong/blank scene, forcing
        // every CPU-physics game to set `gpu_physics = None` each frame. Defaulting to None fixes
        // that for all of them AND skips a 50 000-sphere GPU allocation. Games that genuinely
        // want GPU physics (massive counts, GPU cloth) call [`Renderer::enable_gpu_physics`].
        let gpu_physics: Option<crate::gpu_physics::GpuPhysicsSystem> = None;
        let (debug_renderer, text, sprites) = overlays(&device, &queue, &scene_state);
        let (deferred, ssao, decal, taa) = deferred_passes(
            &device,
            &queue,
            &scene_state,
            &depth_texture_view,
            &post_state.hdr_texture_view,
            size,
        );
        #[cfg(not(gizmo_forward_only))]
        let empty_irradiance = crate::irradiance::IrradianceState::new(&device);
        let (local_exposure, auto_exposure, fxaa, cas) =
            screen_effects(&device, &post_state, &config, size);
        // Not built until asked for (`Renderer::set_smaa`): its shader is long, and a phone that never turns it
        // on should not compile it three times at every start.
        let smaa = None;
        let gpu_timer = crate::gpu_timer::GpuTimer::new(&device, &queue);
        let device_type = device.adapter_info().device_type;

        let mut renderer = Self {
            device_loss: crate::device_loss::DeviceLossWatch::watch(&device),
            mesh_arena: crate::mesh_arena::MeshArena::new(&device, &queue),
            texture_pool: crate::texture_pool::TexturePool::new(
                &device,
                &queue,
                &scene_state.texture_bind_group_layout,
            ),
            // A device with `INDIRECT_FIRST_INSTANCE` has indirect execution too: the feature is a
            // desktop's and WebGPU's, and neither WebGL nor any adapter without indirect draws
            // offers it.
            multi_draw: device
                .features()
                .contains(wgpu::Features::INDIRECT_FIRST_INSTANCE),
            cull_impostors: true,
            #[cfg(not(gizmo_forward_only))]
            impostor_cull: None,
            instance: None,
            tonemap_curve: crate::gpu_types::TonemapCurve::Aces,
            tonemap_white_point: 4.0,
            custom_materials: crate::custom_material::MaterialRegistry::new(),
            surface,
            device,
            queue,
            config,
            size,
            render_budget: default_render_budget(),
            render_scale: 1.0,
            temporal_upscaling: true,
            view_shown: None,
            depth_texture_view,
            scene: scene_state,
            post: post_state,
            deferred,
            #[cfg(not(gizmo_forward_only))]
            empty_irradiance,
            ssao,
            // Built below by `enable_ssr`, the one way to build it.
            ssr: None,
            environment_map: None,
            environment_map_dirty: false,
            color_lut_params: [0.0; 3],
            behind: None,
            ssgi: None,
            volumetric: None,
            decal,
            taa,
            frame_generation: None,
            view_history: Vec::new(),
            fxaa,
            smaa,
            cas,
            auto_exposure,
            local_exposure,
            previous_view_proj: None,
            reflection_probe: None,
            motion_history: Default::default(),
            light_cookies: Default::default(),
            shadow_settings: crate::csm::ShadowSettings::for_device(device_type),
            view_targets: Vec::new(),
            view_targets_frame: 0,
            skeletons_seen: Default::default(),
            instance_uploads: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            texture_levels: None,
            scene_extent: Default::default(),
            fog: None,
            fog_of_war: None,
            sky: None,
            wetness: None,
            outline: None,
            outlines: None,
            rainfall: None,
            air_behind_glass: false,
            rain: None,
            deband_dither: false,
            gpu_particles,
            gpu_physics,
            gpu_fluid: None,
            smoke: None,
            debug_renderer,
            text,
            ui_backdrop: None,
            ui_backdrop_scene: false,
            dynamic_resolution: None,
            ui_blur: None,
            ui_shadow: None,
            sprites,
            named_atlases: std::collections::HashMap::new(),
            asset_manager: std::sync::Arc::new(std::sync::RwLock::new(
                crate::asset::AssetManager::new(),
            )),
            web_profile: crate::web_profile::WebProfile::auto(),
            shading_mode: 0,
            // Studio Neutral (1), not Sunset Gold (0): the saturated-orange sunset
            // was the default for EVERY scene, tinting the sky orange and washing
            // albedo warm (a blue cube read as pink). Neutral shows true colours by
            // default; scenes wanting a mood set the preset explicitly.
            environment_preset: 1,
            environment_preset_2: 0,
            environment_blend_t: 0.0,
            bloom_intensity: crate::post_process::DEFAULT_BLOOM_INTENSITY,
            bloom_threshold: 0.85,
            bloom_scatter: crate::post_process::DEFAULT_BLOOM_SCATTER,
            lens_flare: crate::post_process::LensFlare::default(),
            bloom_softness: 0.3,
            bloom_glint_limit: 0.0,
            forward_only_bloom: false,
            bloom_energy_conserving: false,
            occluded_objects: 0,
            render_stats: None,
            planar: Default::default(),
            skip_mirrors: false,
            capture_detail: None,
            view_camera: None,
            skip_sky: false,
            draws_editor_furniture: false,
            wire_only: false,
            hides_grid: false,
            draw_laps: Vec::new(),
            gpu_timer,
            // Depth of field is an opt-in artistic effect, not a default: with it
            // ON, any scene whose subject isn't near `dof_focus_dist` (4.5 m) is
            // uniformly blurred — e.g. 3d_scene's camera sits ~10 m out, so
            // the whole frame was smeared. Off by default; scenes enable it and
            // set the focus distance themselves.
            dof_enabled: false,
            dof_focus_dist: 4.5,
            dof_focus_range: 2.0,
            dof_blur_size: 4.0,
            dof_blur: crate::components::DofBlur::default(),
            // Off by default: chromatic aberration splits the R/B channels at every
            // high-contrast edge, so plain geometry (e.g. the ground plane against
            // the sky) got out-of-place red/blue fringes. Opt-in artistic effect,
            // like DoF — scenes that want the cinematic look set it themselves.
            chromatic_aberration: 0.0,
            // Matches `PostProcessUniforms::default()`, which is what an ungraded camera got before
            // this field existed — so the default is the old behaviour exactly.
            vignette_intensity: 0.25,
            film_grain_intensity: 0.012, // Photographic film grain — ince (statik olduğu için düşük; yüksekte düz yüzeylerde sabit gürültü kaplaması görünür)
        };
        // The deferred passes that are built at start, through the one way to build each: a game
        // that switched one off with `= None` gets it back through the same call.
        renderer.enable_ssr();
        renderer.enable_ssgi();
        renderer.enable_volumetric();
        renderer
    }
}

/// The GPU particles a renderer is built with, 100 000 of them, on every path: their pass needs only
/// the HDR target and the depth, and a frame with none alive steps and draws nothing. The forward-only
/// path has them since 2026-11-23 (docs/ENGINE.md §3 item 6). The fluid is not built here: it is
/// built when a scene first has one ([`Renderer::fluid_or_build`]).
fn gpu_particles(
    device: &wgpu::Device,
    scene: &crate::pipeline::SceneState,
) -> Option<crate::gpu_particles::GpuParticleSystem> {
    Some(crate::gpu_particles::GpuParticleSystem::new(
        device,
        100_000,
        &scene.global_bind_group_layout,
        wgpu::TextureFormat::Rgba16Float,
    ))
}

/// What is drawn over the world into the HDR target, against the main depth buffer: the debug
/// lines, then the sprites, then text.
fn overlays(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &crate::pipeline::SceneState,
) -> (
    Option<crate::debug_renderer::GizmoRendererSystem>,
    Option<crate::text::TextRenderer>,
    Option<crate::sprite::SpriteRenderer>,
) {
    let (hdr, depth) = (
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureFormat::Depth32Float,
    );
    (
        Some(crate::debug_renderer::GizmoRendererSystem::new(
            device,
            &scene.global_bind_group_layout,
            hdr,
            depth,
        )),
        Some(crate::text::TextRenderer::new(
            device,
            queue,
            &scene.global_bind_group_layout,
            hdr,
            depth,
        )),
        Some(crate::sprite::SpriteRenderer::new(device, hdr, depth)),
    )
}

/// The G-buffer and the passes that read it: SSAO, decals and TAA — none on the forward-only path,
/// which has no G-buffer. SSR, SSGI and the volumetric light are built after the renderer, each by
/// its own `enable_*`.
#[cfg_attr(gizmo_forward_only, allow(unused_variables))]
fn deferred_passes(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &crate::pipeline::SceneState,
    depth: &wgpu::TextureView,
    hdr: &wgpu::TextureView,
    size: winit::dpi::PhysicalSize<u32>,
) -> (
    Option<crate::deferred::DeferredState>,
    Option<crate::ssao::SsaoState>,
    Option<crate::decal::DecalState>,
    Option<crate::taa::TaaState>,
) {
    #[cfg(not(gizmo_forward_only))]
    let deferred = Some(crate::deferred::DeferredState::new(
        device,
        scene,
        depth,
        size.width,
        size.height,
    ));
    #[cfg(gizmo_forward_only)]
    let deferred: Option<crate::deferred::DeferredState> = None;
    let ssao = deferred
        .as_ref()
        .map(|def| crate::ssao::SsaoState::new(device, queue, scene, def, size.width, size.height));
    let decal = deferred
        .as_ref()
        .map(|def| crate::decal::DecalState::new(device, scene, def));
    let taa = deferred.as_ref().map(|def| {
        crate::taa::TaaState::new(
            device,
            hdr,
            &def.world_position_view,
            &def.velocity_view,
            size.width,
            size.height,
        )
    });
    (deferred, ssao, decal, taa)
}

/// The screen's own effects, built and off until a scene asks: local and automatic exposure (the
/// frame is the authored one until then), FXAA, and CAS (sharpening changes every frame's look).
fn screen_effects(
    device: &wgpu::Device,
    post: &crate::post_process::PostProcessState,
    config: &wgpu::SurfaceConfiguration,
    size: winit::dpi::PhysicalSize<u32>,
) -> (
    Option<crate::local_exposure::LocalExposureState>,
    Option<crate::auto_exposure::AutoExposureState>,
    Option<crate::fxaa::FxaaState>,
    Option<crate::cas::CasState>,
) {
    (
        post.local
            .as_ref()
            .map(|l| crate::local_exposure::LocalExposureState::new(device, &l.layout)),
        post.exposure.as_ref().map(|e| {
            crate::auto_exposure::AutoExposureState::new(
                device,
                &post.hdr_texture_view,
                size.width,
                size.height,
                &e.layout,
            )
        }),
        Some(crate::fxaa::FxaaState::new(
            device,
            config.format,
            size.width,
            size.height,
        )),
        Some(crate::cas::CasState::new(
            device,
            config.format,
            size.width,
            size.height,
        )),
    )
}

/// The graphics APIs a native renderer looks for an adapter in, with a window or without: those its
/// shaders can be made for. The full path's cannot be made for OpenGL (they read depth textures texel by
/// texel, which its shading language has no word for), so a machine with that alone has no adapter,
/// and is told so, instead of failing in the first pipeline. `WGPU_BACKEND=vulkan|dx12|metal|gl`, wgpu's
/// own variable, picks one whatever this says.
fn native_backends() -> wgpu::Backends {
    let ours = if cfg!(gizmo_forward_only) {
        wgpu::Backends::all()
    } else {
        wgpu::Backends::PRIMARY
    };
    wgpu::Backends::from_env().unwrap_or(ours)
}

/// The instance every renderer without a window is made on: one for the whole process, made the first
/// time it is asked for. Making and dropping one each, two threads would load and unload the graphics
/// drivers under each other, which the Vulkan loader does not survive: one jumps into a driver the other
/// has just closed (seen as a crash in `vkEnumerateInstanceExtensionProperties`, nine runs in ten, with
/// two pictures drawn at once).
fn headless_instance() -> wgpu::Instance {
    let make = || {
        wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: native_backends(),
            flags: wgpu::InstanceFlags::default(),
            memory_budget_thresholds: Default::default(),
            backend_options: Default::default(),
            display: None,
        })
    };
    // (a browser's is no thread's but its own, and loads nothing)
    #[cfg(target_arch = "wasm32")]
    return make();
    #[cfg(not(target_arch = "wasm32"))]
    {
        static SHARED: std::sync::OnceLock<wgpu::Instance> = std::sync::OnceLock::new();
        SHARED.get_or_init(make).clone()
    }
}

/// The adapter every renderer without a window draws on: the fastest there is.
///
/// Asked for by one thread at a time. Vulkan lets any number ask at once, and NVIDIA's driver (620.73)
/// crashed, once in some hundred runs, with four threads in its answer together.
async fn headless_adapter() -> Result<wgpu::Adapter, wgpu::RequestAdapterError> {
    let instance = headless_instance();
    let asked = {
        static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
        // (it guards nothing that a panic could leave half done)
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        // The driver is asked here, not when the answer is awaited (but a browser's).
        instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            // wgpu 30. Limit bucketing exists so a browser can stop untrusted content
            // fingerprinting the GPU through its exact limits. This is a native engine talking to
            // its own hardware, and bucketing would cost real limits for a threat it does not have.
            apply_limit_buckets: false,
        })
    };
    asked.await
}

/// A device of the forward-only path, in a window or without one: four bind groups where the desktop's asks for six,
/// which a phone's driver refuses, and the optional features the adapter has.
#[cfg(gizmo_forward_only)]
async fn forward_only_device(adapter: &wgpu::Adapter) -> (wgpu::Device, wgpu::Queue) {
    let mut limits = adapter.limits();
    limits.max_bind_groups = limits.max_bind_groups.max(4);
    limits.max_storage_buffers_per_shader_stage =
        limits.max_storage_buffers_per_shader_stage.max(8);
    limits.max_storage_buffer_binding_size = limits.max_storage_buffer_binding_size.max(128 << 20);

    // The optional features the adapter has, as the desktop path asks for them (`native_device_features`
    // less the debug wireframe's line polygons): the GPU timer's timestamps, the merged indirect draws'
    // `INDIRECT_FIRST_INSTANCE`, `MULTIVIEW`. A phone has them all (an Adreno 618 does) and went without:
    // its frames could not be timed on the GPU and its draws were never merged; a browser exposes only
    // what WebGPU names, and the mask asks for nothing it lacks. A device that refuses them falls back
    // below, to none.
    let optional = adapter.features()
        & (crate::gpu_timer::GpuTimer::FEATURES
            | wgpu::Features::INDIRECT_FIRST_INSTANCE
            | wgpu::Features::MULTIVIEW);
    match adapter
        .request_device(&wgpu::DeviceDescriptor {
            required_features: optional,
            required_limits: limits.clone(),
            label: None,
            experimental_features: wgpu::ExperimentalFeatures::default(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
        })
        .await
    {
        Ok(dq) => dq,
        Err(e) => {
            log::warn!(
                "[Renderer] request_device with custom adapter.limits() failed: {:?}",
                e
            );
            match adapter
                .request_device(&wgpu::DeviceDescriptor {
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::downlevel_webgl2_defaults(),
                    label: None,
                    experimental_features: wgpu::ExperimentalFeatures::default(),
                    memory_hints: wgpu::MemoryHints::default(),
                    trace: wgpu::Trace::Off,
                })
                .await
            {
                Ok(dq) => dq,
                Err(e2) => {
                    log::warn!(
                        "[Renderer] request_device with downlevel_webgl2_defaults failed: {:?}",
                        e2
                    );
                    adapter
                        .request_device(&wgpu::DeviceDescriptor {
                            required_features: wgpu::Features::empty(),
                            required_limits: wgpu::Limits::default(),
                            label: None,
                            experimental_features: wgpu::ExperimentalFeatures::default(),
                            memory_hints: wgpu::MemoryHints::default(),
                            trace: wgpu::Trace::Off,
                        })
                        .await
                        .unwrap_or_else(|e3| {
                            panic!("Fatal: no wgpu device for the forward-only path: {:?}", e3);
                        })
                }
            }
        }
    }
}

/// The features every native renderer device is asked for: line polygons (the debug wireframe), the
/// GPU timer's timestamps (`crate::gpu_timer`) where the adapter has them, and
/// `INDIRECT_FIRST_INSTANCE` where it has that — what lets a run of draws become one indirect
/// multi-draw ([`Renderer::multi_draw`](crate::Renderer::multi_draw)).
#[cfg(not(gizmo_forward_only))]
pub(crate) fn native_device_features(adapter: &wgpu::Adapter) -> wgpu::Features {
    // `MULTIVIEW`, where the adapter has it, for one thing: clearing every layer of the sun's shadow array
    // in one pass (`passes::shadow::clear_sun_layers`), which a driver can do as a fast clear.
    // `SHADER_EARLY_DEPTH_TEST` (Vulkan, GLES; Metal and DirectX 12 with `vendor/`'s naga and wgpu-hal) for
    // the impostors' fragments, which write their depth but never nearer than their quad's
    // (`load_shader_composed_early_depth`).
    wgpu::Features::POLYGON_MODE_LINE
        | (adapter.features()
            & (crate::gpu_timer::GpuTimer::FEATURES
                | wgpu::Features::INDIRECT_FIRST_INSTANCE
                | wgpu::Features::MULTIVIEW
                // (the materials' textures in a quarter of the memory: `crate::block_compress`)
                | wgpu::Features::TEXTURE_COMPRESSION_BC
                | wgpu::Features::DUAL_SOURCE_BLENDING
                | wgpu::Features::SHADER_EARLY_DEPTH_TEST))
}

/// The limits every native renderer device is asked for.
///
/// `max_color_attachment_bytes_per_sample` is raised past the default 32 because the G-buffer
/// pass writes 36 since 2026-11-01: WebGPU's table counts `Rgba8UnormSrgb` as 8, the three
/// `Rgba16Float` targets 8 each, and the velocity target ([`crate::motion`]) 4. (A comment in
/// `gbuffer.wgsl` had added it up to 28 and called the budget unspent; it was full.) Desktop
/// adapters report 64 and more; this asks for what the adapter has, up to 64.
///
/// A buffer may be as large as the adapter's largest. The default, 256 MB, holds 1.5 million
/// instances of a [`MeshInstances`](crate::components::MeshInstances) set or some 4 million
/// vertices, and a set or a mesh past it is a validation error, which ends the program; an RTX 3050
/// binds 4 GB.
#[cfg(not(gizmo_forward_only))]
pub(crate) fn native_device_limits(adapter: &wgpu::Adapter) -> wgpu::Limits {
    wgpu::Limits {
        max_buffer_size: adapter.limits().max_buffer_size,
        max_bind_groups: 6,
        max_storage_buffers_per_shader_stage: 8,
        max_storage_buffer_binding_size: adapter.limits().max_storage_buffer_binding_size,
        max_color_attachment_bytes_per_sample: adapter
            .limits()
            .max_color_attachment_bytes_per_sample
            .clamp(32, 64),
        // The sun's shadow array cleared in one multiview pass (`native_device_features`): a view a layer,
        // the cascades and the rain map's, as many as the adapter allows.
        max_multiview_view_count: adapter
            .limits()
            .max_multiview_view_count
            .min(crate::csm::shadow_array_layers(true) as u32),
        ..wgpu::Limits::default()
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use winit::dpi::PhysicalSize;

    /// An upright phone in the APK renders at four times the web's pixels, aspect kept, and never
    /// more than the budget.
    #[test]
    fn an_android_app_renders_at_four_times_the_webs_pixels() {
        let phone = within_pixel_budget(PhysicalSize::new(1080, 2400), ANDROID_RENDER_PIXELS);
        let web = within_pixel_budget(PhysicalSize::new(1080, 2400), WEB_RENDER_PIXELS);
        let pixels = |s: PhysicalSize<u32>| s.width * s.height;
        assert!(
            pixels(phone) <= ANDROID_RENDER_PIXELS,
            "{phone:?} is over the budget"
        );
        assert!(
            pixels(phone) > 3 * pixels(web),
            "{phone:?} against the web's {web:?}"
        );
        let aspect = |s: PhysicalSize<u32>| s.width as f32 / s.height as f32;
        assert!(
            (aspect(phone) - 1080.0 / 2400.0).abs() < 0.01,
            "{phone:?} lost the screen's shape"
        );
    }

    #[test]
    fn a_portrait_window_gets_the_same_pixels_as_a_landscape_one() {
        let landscape = within_pixel_budget(PhysicalSize::new(1920, 1080), WEB_RENDER_PIXELS);
        let portrait = within_pixel_budget(PhysicalSize::new(1080, 2024), WEB_RENDER_PIXELS);
        assert_eq!((landscape.width, landscape.height), (640, 360));
        assert_eq!((portrait.width, portrait.height), (350, 657));
        let small = PhysicalSize::new(300, 200);
        assert_eq!(
            within_pixel_budget(small, WEB_RENDER_PIXELS),
            small,
            "a small window is left alone"
        );
    }

    /// A game's budget (`Renderer::set_render_budget`) caps the window's size by pixels, aspect kept; none
    /// leaves it whole; the desktop starts with none and the reduced path with its own; a canvas with no
    /// size yet is taken as 1280 × 720.
    #[test]
    fn a_render_budget_caps_by_pixels_or_not_at_all() {
        let window = PhysicalSize::new(1904, 976);
        assert_eq!(cap_render_size(window, None), window);
        let full_hd = cap_render_size(PhysicalSize::new(3840, 2160), Some(1920 * 1080));
        assert_eq!((full_hd.width, full_hd.height), (1920, 1080));
        assert_eq!(
            cap_render_size(window, Some(1920 * 1080)),
            window,
            "within the budget: untouched"
        );
        assert_eq!(
            cap_render_size(PhysicalSize::new(0, 0), None),
            PhysicalSize::new(1280, 720)
        );
        assert_eq!(
            default_render_budget(),
            cfg!(gizmo_forward_only).then_some(FORWARD_ONLY_RENDER_PIXELS)
        );
    }
}

#[cfg(test)]
mod start_tests {
    /// What an app builds off the thread the system waits on must be able to go there: Android's
    /// event loop hands a [`RendererGpu`](super::RendererGpu) to a thread of its own and takes the
    /// [`Renderer`](crate::Renderer) back (`gizmo-app`'s `PendingInit`).
    #[test]
    fn the_gpu_half_and_the_renderer_cross_threads() {
        fn send<T: Send>() {}
        send::<super::RendererGpu>();
        send::<crate::Renderer>();
    }
}

/// An sRGB output format's non-sRGB twin, as the only allowed view format, when `allowed` (the platform
/// can view a texture in another format: not GL, WebGL, or Vulkan's surfaces on Android); nothing for a
/// format that is not sRGB, whose bytes are already the encoded ones.
fn encoded_twin(format: wgpu::TextureFormat, allowed: bool) -> Vec<wgpu::TextureFormat> {
    if allowed && format.is_srgb() {
        vec![format.remove_srgb_suffix()]
    } else {
        Vec::new()
    }
}
