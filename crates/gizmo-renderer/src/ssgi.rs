use crate::deferred::DeferredState;
use crate::pipeline::{load_shader, load_shader_composed, SceneState};

/// GPU uniform for the SSGI temporal-accumulation resolve. Byte-compatible with
/// `SsgiTemporalParams` in `ssgi_temporal.wgsl` (64 + 4 + 12 = 80 bytes, 16-aligned).
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct SsgiTemporalParams {
    prev_view_proj: [[f32; 4]; 4],
    alpha: f32,
    /// The camera the world-position G-buffer was written relative to — see the WGSL mirror.
    camera_pos: [f32; 3],
    /// This frame's TAA jitter in NDC, which the reprojection puts back; `[0, 0]` without TAA.
    jitter: [f32; 2],
    _pad: [f32; 2],
}

/// Screen-space global illumination: light bounced off what is already on screen.
///
/// Same shape as [`SsaoState`](crate::ssao::SsaoState) — trace, temporally accumulate, blur, apply
/// — but the trace is far noisier, which is why this one has a temporal pass that SSAO does not.
pub struct SsgiState {
    /// Which build of the effect this is — every `new` takes the next number. A split-screen
    /// view's or a texture camera's own state compares it with the renderer's to know whether the
    /// renderer's was built again since its own was (`Renderer::with_view_history`).
    pub(crate) generation: u64,
    /// The raw traced GI term.
    pub ssgi_texture: wgpu::Texture,
    /// Its view.
    pub ssgi_view: wgpu::TextureView,

    /// The blurred GI term — what is applied to the frame.
    pub ssgi_blurred_texture: wgpu::Texture,
    /// Its view.
    pub ssgi_blurred_view: wgpu::TextureView,

    /// The trace pass.
    pub ssgi_pipeline: wgpu::RenderPipeline,
    ssgi_bgl: wgpu::BindGroupLayout,
    /// Its G-buffer inputs. Rebuilt on resize.
    pub ssgi_bind_group: wgpu::BindGroup,

    // ── Temporal accumulation (denoise the 1-spp raymarch) ──────────────────────
    // Ping-pong half-res history: resolve reads history[parity] + raw ssgi, writes
    // history[!parity]; the blur then reads that just-written accumulation buffer.
    history_a: wgpu::Texture,
    history_a_view: wgpu::TextureView,
    history_b: wgpu::Texture,
    history_b_view: wgpu::TextureView,
    frame_parity: bool,
    /// The frame counter that rotates the sample pattern, so successive frames sample different
    /// directions and the temporal pass has something to average.
    pub frame_index: u32,
    prev_vp: [[f32; 4]; 4],
    temporal_params_buffer: wgpu::Buffer,
    /// The temporal accumulation pass, which blends this frame's trace into the history.
    pub temporal_pipeline: wgpu::RenderPipeline,
    temporal_bgl: wgpu::BindGroupLayout,
    temporal_bg_read_a: wgpu::BindGroup, // history=A → output=B
    temporal_bg_read_b: wgpu::BindGroup, // history=B → output=A

    /// The spatial blur pass.
    pub blur_pipeline: wgpu::RenderPipeline,
    blur_bgl: wgpu::BindGroupLayout,
    // Blur reads the accumulated history (ping-pong), not the raw ssgi buffer.
    blur_bg_a: wgpu::BindGroup, // reads history A
    blur_bg_b: wgpu::BindGroup, // reads history B

    /// The apply pass, adding the GI term into the HDR target.
    pub apply_pipeline: wgpu::RenderPipeline,
    apply_bgl: wgpu::BindGroupLayout,
    /// Its input. Rebuilt on resize.
    pub apply_bind_group: wgpu::BindGroup,

    _nearest_sampler: wgpu::Sampler,
    linear_sampler: wgpu::Sampler,

    /// The GI targets' width, in pixels.
    pub width: u32,
    /// Their height.
    pub height: u32,
    /// Whether the pass runs this frame.
    ///
    /// This is the **reversible** off switch. The destructive one — setting the renderer's
    /// `Option` field to `None` — frees the GPU objects and cannot be undone without rebuilding
    /// them; that is the only switch the engine used to have, and it is why a comparison render
    /// could not be turned back on.
    ///
    /// Off, the pass is skipped entirely rather than drawing a neutral result. That is safe here
    /// because every texture this state owns is read only by this state's own apply pass, which is
    /// skipped with it, and the apply pass composites into the HDR target with `LoadOp::Load` —
    /// so a skipped effect leaves the frame exactly as it found it. Resizing still happens while
    /// off, so switching back on costs no rebuild.
    pub enabled: bool,
}

impl SsgiState {
    /// Builds every SSGI resource for a target of the given size.
    pub fn new(
        device: &wgpu::Device,
        scene: &SceneState,
        deferred: &DeferredState,
        hdr_view: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Self {
        let nearest_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        // SSGI usually runs at half or full resolution. Half res is better for performance.
        let half_w = (width / 2).max(1);
        let half_h = (height / 2).max(1);

        let (ssgi_texture, ssgi_view) = Self::mk_tex(device, half_w, half_h, "ssgi_texture");
        let (ssgi_blurred_texture, ssgi_blurred_view) =
            Self::mk_tex(device, half_w, half_h, "ssgi_blurred_texture");
        let (history_a, history_a_view) = Self::mk_tex(device, half_w, half_h, "ssgi_history_a");
        let (history_b, history_b_view) = Self::mk_tex(device, half_w, half_h, "ssgi_history_b");

        let ssgi_bgl = Self::mk_ssgi_bgl(device);
        let blur_bgl = Self::mk_blur_bgl(device);
        let apply_bgl = Self::mk_apply_bgl(device);
        let temporal_bgl = Self::mk_temporal_bgl(device);

        let ssgi_bind_group = Self::mk_ssgi_bg(
            device,
            &ssgi_bgl,
            hdr_view,
            &deferred.normal_roughness_view,
            &deferred.world_position_view,
            &linear_sampler,
            &deferred.albedo_metallic_view,
        );

        let temporal_params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ssgi_temporal_params"),
            size: std::mem::size_of::<SsgiTemporalParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let temporal_bg_read_a = Self::mk_temporal_bg(
            device,
            &temporal_bgl,
            &temporal_params_buffer,
            &ssgi_view,
            &history_a_view,
            &deferred.world_position_view,
            &linear_sampler,
        );
        let temporal_bg_read_b = Self::mk_temporal_bg(
            device,
            &temporal_bgl,
            &temporal_params_buffer,
            &ssgi_view,
            &history_b_view,
            &deferred.world_position_view,
            &linear_sampler,
        );

        // Blur reads the accumulated history (ping-pong), never the raw ssgi buffer.
        let blur_bg_a = Self::mk_blur_bg(device, &blur_bgl, &history_a_view, &linear_sampler);
        let blur_bg_b = Self::mk_blur_bg(device, &blur_bgl, &history_b_view, &linear_sampler);
        let apply_bind_group = Self::mk_apply_bg(
            device,
            &apply_bgl,
            &ssgi_blurred_view,
            &linear_sampler,
            &deferred.seen_view,
        );

        let ssgi_pipeline = Self::mk_ssgi_pipeline(device, scene, &ssgi_bgl);
        let blur_pipeline = Self::mk_blur_pipeline(device, &blur_bgl);
        let apply_pipeline = Self::mk_apply_pipeline(device, &apply_bgl);
        let temporal_pipeline = Self::mk_temporal_pipeline(device, &temporal_bgl);

        let identity: [[f32; 4]; 4] = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];

        Self {
            generation: crate::renderer::next_state_generation(),
            enabled: true,
            ssgi_texture,
            ssgi_view,
            ssgi_blurred_texture,
            ssgi_blurred_view,
            ssgi_pipeline,
            ssgi_bgl,
            ssgi_bind_group,
            history_a,
            history_a_view,
            history_b,
            history_b_view,
            frame_parity: false,
            frame_index: 0,
            prev_vp: identity,
            temporal_params_buffer,
            temporal_pipeline,
            temporal_bgl,
            temporal_bg_read_a,
            temporal_bg_read_b,
            blur_pipeline,
            blur_bgl,
            blur_bg_a,
            blur_bg_b,
            apply_pipeline,
            apply_bgl,
            apply_bind_group,
            _nearest_sampler: nearest_sampler,
            linear_sampler,
            width,
            height,
        }
    }

    /// Rebuilds the size-dependent textures and the bind groups that read them.
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        deferred: &DeferredState,
        hdr_view: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) {
        let half_w = (width / 2).max(1);
        let half_h = (height / 2).max(1);
        let (t1, v1) = Self::mk_tex(device, half_w, half_h, "ssgi_texture");
        let (t2, v2) = Self::mk_tex(device, half_w, half_h, "ssgi_blurred_texture");
        let (ha, hav) = Self::mk_tex(device, half_w, half_h, "ssgi_history_a");
        let (hb, hbv) = Self::mk_tex(device, half_w, half_h, "ssgi_history_b");

        self.ssgi_bind_group = Self::mk_ssgi_bg(
            device,
            &self.ssgi_bgl,
            hdr_view,
            &deferred.normal_roughness_view,
            &deferred.world_position_view,
            &self.linear_sampler,
            &deferred.albedo_metallic_view,
        );
        self.temporal_bg_read_a = Self::mk_temporal_bg(
            device,
            &self.temporal_bgl,
            &self.temporal_params_buffer,
            &v1,
            &hav,
            &deferred.world_position_view,
            &self.linear_sampler,
        );
        self.temporal_bg_read_b = Self::mk_temporal_bg(
            device,
            &self.temporal_bgl,
            &self.temporal_params_buffer,
            &v1,
            &hbv,
            &deferred.world_position_view,
            &self.linear_sampler,
        );
        self.blur_bg_a = Self::mk_blur_bg(device, &self.blur_bgl, &hav, &self.linear_sampler);
        self.blur_bg_b = Self::mk_blur_bg(device, &self.blur_bgl, &hbv, &self.linear_sampler);
        self.apply_bind_group = Self::mk_apply_bg(
            device,
            &self.apply_bgl,
            &v2,
            &self.linear_sampler,
            &deferred.seen_view,
        );

        self.ssgi_texture = t1;
        self.ssgi_view = v1;
        self.ssgi_blurred_texture = t2;
        self.ssgi_blurred_view = v2;
        self.history_a = ha;
        self.history_a_view = hav;
        self.history_b = hb;
        self.history_b_view = hbv;
        // Stale history from the old resolution would ghost — restart accumulation.
        self.frame_parity = false;
        self.frame_index = 0;
        self.width = width;
        self.height = height;
    }

    /// Upload the temporal-resolve uniform: `self.prev_vp` (last frame's unjittered
    /// view-proj) drives reprojection; `alpha` is the blend weight (1.0 = ignore
    /// history, used on the first frame / after a reset).
    /// `jitter` is this frame's TAA projection offset in NDC (`[0, 0]` without TAA): the G-buffer
    /// position the history is reprojected from was found by the jittered raster.
    pub fn update_params(
        &self,
        queue: &wgpu::Queue,
        alpha: f32,
        camera_pos: [f32; 3],
        jitter: [f32; 2],
    ) {
        let data = SsgiTemporalParams {
            prev_view_proj: self.prev_vp,
            alpha,
            camera_pos,
            jitter,
            _pad: [0.0; 2],
        };
        queue.write_buffer(&self.temporal_params_buffer, 0, bytemuck::bytes_of(&data));
    }

    /// Store the current frame's unjittered view-proj for reprojection next frame.
    pub fn store_prev_vp(&mut self, vp: [[f32; 4]; 4]) {
        self.prev_vp = vp;
    }

    /// Advance ping-pong parity and frame counter (call once per frame, after the passes).
    pub fn advance_frame(&mut self) {
        self.frame_parity = !self.frame_parity;
        self.frame_index = self.frame_index.wrapping_add(1);
    }

    /// (temporal resolve bind group, output history view) for the current frame.
    /// Reads `history[parity]` + raw ssgi, writes `history[!parity]`.
    pub fn current_temporal_io(&self) -> (&wgpu::BindGroup, &wgpu::TextureView) {
        if !self.frame_parity {
            (&self.temporal_bg_read_a, &self.history_b_view)
        } else {
            (&self.temporal_bg_read_b, &self.history_a_view)
        }
    }

    /// Blur bind group that reads this frame's freshly-written accumulation buffer.
    pub fn current_blur_bg(&self) -> &wgpu::BindGroup {
        if !self.frame_parity {
            &self.blur_bg_b // B was just written by the resolve
        } else {
            &self.blur_bg_a
        }
    }

    fn mk_tex(
        device: &wgpu::Device,
        w: u32,
        h: u32,
        label: &str,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let t = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let v = t.create_view(&wgpu::TextureViewDescriptor::default());
        (t, v)
    }

    fn mk_ssgi_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ssgi_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                // binding 4: albedo (RT0.rgb) — receiver surface colour, so gathered GI is
                // tinted/absorbed by the surface it lands on instead of applied untinted.
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
            ],
        })
    }

    fn mk_blur_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ssgi_blur_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        })
    }

    fn mk_apply_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ssgi_apply_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                // How much of the G-buffer's surface the frame shows (`DeferredState::seen_view`):
                // the term is added in proportion, so not over what was drawn forward in front of it.
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
            ],
        })
    }

    fn mk_ssgi_bg(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        hdr: &wgpu::TextureView,
        nrm: &wgpu::TextureView,
        pos: &wgpu::TextureView,
        samp: &wgpu::Sampler,
        albedo: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ssgi_bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(hdr),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(nrm),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(pos),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(samp),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(albedo),
                },
            ],
        })
    }

    fn mk_blur_bg(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        ssgi_raw: &wgpu::TextureView,
        samp: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ssgi_blur_bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(ssgi_raw),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(samp),
                },
            ],
        })
    }

    fn mk_apply_bg(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        ssgi_blurred: &wgpu::TextureView,
        samp: &wgpu::Sampler,
        seen: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ssgi_apply_bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(ssgi_blurred),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(samp),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(seen),
                },
            ],
        })
    }

    fn mk_ssgi_pipeline(
        device: &wgpu::Device,
        scene: &SceneState,
        bgl: &wgpu::BindGroupLayout,
    ) -> wgpu::RenderPipeline {
        let shader = load_shader_composed(
            device,
            "demo/assets/shaders/ssgi.wgsl",
            include_str!("shaders/ssgi.wgsl"),
            "SSGI Shader",
        );
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ssgi_layout"),
            bind_group_layouts: &[Some(&scene.global_bind_group_layout), Some(bgl)],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ssgi_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba16Float,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    fn mk_blur_pipeline(
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
    ) -> wgpu::RenderPipeline {
        let shader = load_shader(
            device,
            "demo/assets/shaders/ssgi_blur.wgsl",
            include_str!("shaders/ssgi_blur.wgsl"),
            "SSGI Blur Shader",
        );
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ssgi_blur_layout"),
            bind_group_layouts: &[Some(bgl)],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ssgi_blur_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba16Float,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    fn mk_apply_pipeline(
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
    ) -> wgpu::RenderPipeline {
        let shader = load_shader(
            device,
            "demo/assets/shaders/ssgi_apply.wgsl",
            include_str!("shaders/ssgi_apply.wgsl"),
            "SSGI Apply Shader",
        );
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ssgi_apply_layout"),
            bind_group_layouts: &[Some(bgl)],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ssgi_apply_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba16Float,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::REPLACE,
                    }),
                    // Colour only: the HDR target's alpha is the fog of war's weight (`fog_of_war`), which this keeps.
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    fn mk_temporal_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ssgi_temporal_bgl"),
            entries: &[
                // 0: SsgiTemporalParams uniform
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<
                            SsgiTemporalParams,
                        >() as u64),
                    },
                    count: None,
                },
                // 1: t_current — raw ssgi this frame (textureLoad → non-filterable)
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                // 2: t_history — accumulated last frame (textureSample bilinear → filterable)
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                // 3: t_position — full-res world position (textureLoad → non-filterable)
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                // 4: s_linear (only paired with t_history)
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn mk_temporal_bg(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        params_buf: &wgpu::Buffer,
        current: &wgpu::TextureView,
        history: &wgpu::TextureView,
        position: &wgpu::TextureView,
        samp: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ssgi_temporal_bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(current),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(history),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(position),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(samp),
                },
            ],
        })
    }

    fn mk_temporal_pipeline(
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
    ) -> wgpu::RenderPipeline {
        let shader = load_shader(
            device,
            "demo/assets/shaders/ssgi_temporal.wgsl",
            include_str!("shaders/ssgi_temporal.wgsl"),
            "SSGI Temporal Shader",
        );
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ssgi_temporal_layout"),
            bind_group_layouts: &[Some(bgl)],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ssgi_temporal_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_resolve"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba16Float,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }
}
