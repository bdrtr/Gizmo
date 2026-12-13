//! **Frame generation**: a frame the GPU did not draw, presented between two that it did.
//!
//! A game that cannot draw as many frames as the display shows
//! ([`Renderer::set_frame_generation`](crate::Renderer::set_frame_generation)) keeps each finished
//! frame — its picture before the interface, the G-buffer's motion and depth — and after presenting
//! it presents a second one: the same picture moved on by half of what moved in it this frame
//! ([`AHEAD`](crate::frame_generation::AHEAD)), with the interface drawn over it sharp. On a display
//! waiting for its refresh (vsync), a game drawing 30 frames a second shows 60.
//!
//! # Ahead, not between
//!
//! A generated frame can be put *between* two drawn ones (interpolation: the next frame is drawn,
//! held back, and the in-between shown first) or *after* the last one, moved on by its motion
//! (extrapolation). Between is truer where things change course or appear, but every frame is shown
//! half a frame later than it was drawn — what a click does reaches the screen later, which in a
//! strategy game is what the player feels. Ahead adds no wait: the drawn frame is shown as soon as
//! it is done, and the generated one after it. What it gets wrong is what the last frame could not
//! know — where something turned, what was behind a moving thing — for half a frame.
//!
//! # How a pixel finds its place
//!
//! Each pixel `p` of the generated frame is the kept picture at the place `q` whose content moves
//! to `p`: `q + AHEAD · motion(q) = p`. Found by going back along the motion at `p` and correcting
//! twice (`q ← p − AHEAD · motion(q)`), which settles where the motion is smooth and picks one side
//! at a moving edge. The motion is the G-buffer's velocity (camera and object motion together,
//! `crate::motion`) where there is a surface; the sky, which has none, moves by the camera's own
//! reprojection. Where the place is off the kept picture — the edge the camera is moving toward —
//! the picture's edge is stretched over it.
//!
//! # What it needs, and when it does nothing
//!
//! The deferred path (the G-buffer's velocity and depth); a picture it can copy (an output with
//! `COPY_SRC` — a window's surface, where the platform allows it); one view filling the frame (a split
//! screen keeps nothing); and a present that waits for the display, or the generated frame would
//! follow the drawn one at once and never be seen. A frame that does not meet them is presented
//! alone: [`FrameGeneration::is_ready`](crate::frame_generation::FrameGeneration::is_ready) says
//! so.

/// How far ahead the generated frame is: half a frame, the middle of the gap it fills.
pub const AHEAD: f32 = 0.5;

/// The warp's parameters, as the shader reads them.
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct WarpParams {
    /// Where this frame's clip space was last frame (`PostProcessUniforms::reproject`): the sky's
    /// motion, which the G-buffer has none of.
    reproject: [[f32; 4]; 4],
    /// How far ahead, in frames.
    ahead: f32,
    _pad: [f32; 3],
}

/// What a drawn frame left for the one generated after it.
struct Kept {
    /// The picture before the interface, at the frame's size and format.
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    /// The G-buffer's velocity and the depth, at the scene's size, as the frame left them: the next
    /// drawn frame writes over them, and the generated one is made before it.
    velocity: wgpu::TextureView,
    depth: wgpu::TextureView,
    reproject: [[f32; 4]; 4],
}

/// Frame generation's pipeline and what the last drawn frame kept — see the [module](self).
pub struct FrameGeneration {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    format: wgpu::TextureFormat,
    kept: Option<Kept>,
    /// The texture the picture is copied into, kept from frame to frame while its size holds.
    store: Option<(wgpu::Texture, wgpu::TextureView)>,
    /// The camera's reprojection for the view being drawn, set before its post chain.
    reproject: [[f32; 4]; 4],
}

impl FrameGeneration {
    /// The warp's pipeline, for outputs of `format` (the surface's).
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("frame_generation_layout"),
            entries: &[
                texture_entry(0, wgpu::TextureSampleType::Float { filterable: true }),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture_entry(2, wgpu::TextureSampleType::Float { filterable: false }),
                texture_entry(3, wgpu::TextureSampleType::Depth),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<WarpParams>() as u64
                        ),
                    },
                    count: None,
                },
            ],
        });
        let shader = crate::pipeline::load_shader(
            device,
            "demo/assets/shaders/frame_generation.wgsl",
            include_str!("shaders/frame_generation.wgsl"),
            "Frame Generation Shader",
        );
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("frame_generation_pipeline_layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("frame_generation_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_warp"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("frame_generation_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame_generation_params"),
            size: std::mem::size_of::<WarpParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            layout,
            sampler,
            params,
            format,
            kept: None,
            store: None,
            reproject: gizmo_math::Mat4::IDENTITY.to_cols_array_2d(),
        }
    }

    /// The camera's reprojection for the view about to be drawn: where its clip space was last frame.
    /// The view's draw sets it, before the post chain that keeps the frame.
    pub fn set_reproject(&mut self, reproject: [[f32; 4]; 4]) {
        self.reproject = reproject;
    }

    /// Whether the last drawn frame left what a generated one is made from.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.kept.is_some()
    }

    /// Forgets what the last drawn frame kept: a frame that keeps nothing must not be followed by one
    /// made from the frame before it.
    pub fn forget(&mut self) {
        self.kept = None;
    }

    /// Keeps the finished picture on `output` — copied, before the interface is drawn over it — and
    /// the frame's `velocity` and `depth`. Keeps nothing, and says so, when `output` cannot be copied
    /// or is not of the format the warp writes.
    pub(crate) fn keep(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        velocity: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) -> bool {
        let texture = output.texture();
        if !texture.usage().contains(wgpu::TextureUsages::COPY_SRC)
            || texture.format() != self.format
        {
            self.kept = None;
            return false;
        }
        let size = texture.size();
        let store = match self.store.take() {
            Some(store) if store.0.size() == size => store,
            _ => {
                let color = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("frame_generation_kept"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.format,
                    usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                let view = color.create_view(&wgpu::TextureViewDescriptor::default());
                (color, view)
            }
        };
        encoder.copy_texture_to_texture(texture.as_image_copy(), store.0.as_image_copy(), size);
        self.kept = Some(Kept {
            color: store.0.clone(),
            color_view: store.1.clone(),
            velocity: velocity.clone(),
            depth: depth.clone(),
            reproject: self.reproject,
        });
        self.store = Some(store);
        true
    }

    /// Records the generated frame into `target`: the kept picture moved on by `ahead` of a frame
    /// ([`AHEAD`] for the middle of the gap). Nothing when nothing was kept, or `target` is another
    /// size than the kept picture (a resize between the two); returns whether it drew.
    pub fn record(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        ahead: f32,
    ) -> bool {
        let Some(kept) = self.kept.as_ref() else {
            return false;
        };
        if target.texture().size() != kept.color.size() || target.texture().format() != self.format
        {
            return false;
        }
        queue.write_buffer(
            &self.params,
            0,
            bytemuck::bytes_of(&WarpParams {
                reproject: kept.reproject,
                ahead,
                _pad: [0.0; 3],
            }),
        );
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("frame_generation_group"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&kept.color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&kept.velocity),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&kept.depth),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: self.params.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Frame Generation Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
        true
    }
}

fn texture_entry(binding: u32, sample_type: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            multisampled: false,
            view_dimension: wgpu::TextureViewDimension::D2,
            sample_type,
        },
        count: None,
    }
}
