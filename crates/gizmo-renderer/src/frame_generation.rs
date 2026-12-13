//! **Frame generation**: a frame the GPU did not draw, presented between two that it did.
//!
//! A game that cannot draw as many frames as the display shows
//! ([`Renderer::set_frame_generation`](crate::Renderer::set_frame_generation)) keeps each finished
//! frame — its picture before the interface, its motion and depth — and presents two frames for each
//! one drawn, the interface drawn over both sharp. On a display waiting for its refresh (vsync), a
//! game drawing 30 frames a second shows 60. Two ways ([`Mode`](crate::frame_generation::Mode)):
//!
//! * [`Mode::Ahead`](crate::frame_generation::Mode::Ahead) — the drawn frame at once, then the same picture moved on by half of what moved
//!   in it ([`AHEAD`](crate::frame_generation::AHEAD)). No wait added; what the last frame could not
//!   know (where something turned, what was behind a moving thing) is wrong for half a frame.
//! * [`Mode::Between`](crate::frame_generation::Mode::Between) — the frame between the one before and the drawn one first, then the drawn
//!   one. Truer: what a moving thing uncovers is taken from the frame that shows it. But every drawn
//!   frame reaches the screen one refresh later — what a click does shows half a drawn frame later.
//!
//! # How a pixel finds its place
//!
//! Ahead, each pixel `p` is the kept picture at the place `q` whose content moves to `p`:
//! `q + AHEAD · motion(q) = p`, found by going back along the motion at `p` and correcting twice,
//! which settles where the motion is smooth and picks one side at a moving edge. Between, there are
//! two such places, one in each frame (see `fs_between` in the shader): each kept only if it leads
//! here, and of two the nearer one. The motion is the G-buffer's velocity (camera and object motion
//! together, `crate::motion`) where there is a surface; the sky, which has none, moves by the
//! camera's own reprojection. A frame keeps its motion and depth in textures of its own (`fs_pack`):
//! the next frame's draw writes over the G-buffer's.
//!
//! # What it needs, and when it does nothing
//!
//! The deferred path (the G-buffer's velocity and depth); a picture it can copy (an output with
//! `COPY_SRC` — a window's surface, where the platform allows it); one view filling the frame (a split
//! screen keeps nothing); and a present that waits for the display, or the generated frame would
//! follow the drawn one at once and never be seen. A frame that does not meet them is presented
//! alone: [`FrameGeneration::is_ready`](crate::frame_generation::FrameGeneration::is_ready) says
//! so. Between needs the two frames before to have kept; the first is shown as it was drawn.

/// How far ahead the generated frame is, [`Mode::Ahead`]: half a frame, the middle of the gap it
/// fills.
pub const AHEAD: f32 = 0.5;

/// How far from the frame before to the drawn one the in-between frame is, [`Mode::Between`].
pub const BETWEEN: f32 = 0.5;

/// Which frame is generated: see the [module](self).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// After the drawn frame, moved on by half of its motion: no wait added.
    #[default]
    Ahead,
    /// Between the frame before and the drawn one, shown before it: truer, a refresh later.
    Between,
}

/// The motion's format: screen UV a frame, which half floats hold to a hundredth of a pixel.
const MOTION: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
/// The depth's: the whole of it, as the depth buffer had it — near the far plane, where most of a
/// scene's depth is, a half float could not tell surfaces apart.
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;

/// [`fs_pack`]'s parameters.
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct PackParams {
    /// Where this frame's clip space was last frame (`PostProcessUniforms::reproject`).
    reproject: [[f32; 4]; 4],
}

/// The warps' parameters.
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct WarpParams {
    /// Ahead: how far past the drawn frame. Between: how far from the frame before to it.
    t: f32,
    _pad: [f32; 3],
}

/// What one drawn frame left: its picture before the interface (at the output's size and format),
/// and its motion and depth (at the scene's).
struct Kept {
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    motion: wgpu::Texture,
    motion_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
}

impl Kept {
    fn sizes(&self) -> (wgpu::Extent3d, wgpu::Extent3d) {
        (self.color.size(), self.motion.size())
    }
}

/// Frame generation's pipelines, and what the last two drawn frames kept — see the [module](self).
pub struct FrameGeneration {
    mode: Mode,
    pack_pipeline: wgpu::RenderPipeline,
    pack_layout: wgpu::BindGroupLayout,
    pack_params: wgpu::Buffer,
    ahead_pipeline: wgpu::RenderPipeline,
    between_pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    format: wgpu::TextureFormat,
    /// The last drawn frame's, and the one before's — in the order they were drawn, the last last.
    /// Each is reused for the frame after next while its sizes hold.
    kept: [Option<Kept>; 2],
    /// How many of `kept`, from the last back, are frames drawn one after the other: 0, 1 or 2. A
    /// frame that keeps nothing breaks the run.
    run: u8,
    /// The last drawn frame kept, and no frame has been generated from it yet.
    fresh: bool,
    /// The camera's reprojection for the view being drawn, set before its post chain.
    reproject: [[f32; 4]; 4],
}

impl FrameGeneration {
    /// The pipelines, for outputs of `format` (the surface's).
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, mode: Mode) -> Self {
        let shader = crate::pipeline::load_shader(
            device,
            "demo/assets/shaders/frame_generation.wgsl",
            include_str!("shaders/frame_generation.wgsl"),
            "Frame Generation Shader",
        );
        let uniform = |binding: u32, size: usize| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(size as u64),
            },
            count: None,
        };
        let unfiltered = wgpu::TextureSampleType::Float { filterable: false };
        let pack_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("frame_generation_pack_layout"),
            entries: &[
                texture_entry(0, unfiltered),
                texture_entry(1, wgpu::TextureSampleType::Depth),
                uniform(2, std::mem::size_of::<PackParams>()),
            ],
        });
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
                texture_entry(2, unfiltered),
                texture_entry(3, unfiltered),
                uniform(4, std::mem::size_of::<WarpParams>()),
                texture_entry(5, wgpu::TextureSampleType::Float { filterable: true }),
                texture_entry(6, unfiltered),
                texture_entry(7, unfiltered),
            ],
        });
        let pipeline = |label: &str,
                        layout: &wgpu::BindGroupLayout,
                        entry: &str,
                        targets: &[Option<wgpu::ColorTargetState>]| {
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets,
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let target = |format| {
            Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })
        };
        let pack_pipeline = pipeline(
            "frame_generation_pack",
            &pack_layout,
            "fs_pack",
            &[target(MOTION), target(DEPTH)],
        );
        let ahead_pipeline = pipeline(
            "frame_generation_ahead",
            &layout,
            "fs_ahead",
            &[target(format)],
        );
        let between_pipeline = pipeline(
            "frame_generation_between",
            &layout,
            "fs_between",
            &[target(format)],
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("frame_generation_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let buffer = |label: &str, size: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            mode,
            pack_pipeline,
            pack_layout,
            pack_params: buffer(
                "frame_generation_pack_params",
                std::mem::size_of::<PackParams>(),
            ),
            ahead_pipeline,
            between_pipeline,
            layout,
            sampler,
            params: buffer("frame_generation_params", std::mem::size_of::<WarpParams>()),
            format,
            kept: [None, None],
            run: 0,
            fresh: false,
            reproject: gizmo_math::Mat4::IDENTITY.to_cols_array_2d(),
        }
    }

    /// Which frame it generates.
    #[must_use]
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Generates the other frame from the next drawn one on. What was kept stays: both ways keep the
    /// same.
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    /// The camera's reprojection for the view about to be drawn: where its clip space was last frame.
    /// The view's draw sets it, before the post chain that keeps the frame.
    pub fn set_reproject(&mut self, reproject: [[f32; 4]; 4]) {
        self.reproject = reproject;
    }

    /// Whether the last drawn frame left what a frame after it is made from, and none has been yet.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.fresh
    }

    /// The frame after the last drawn one has been made: no second one from it.
    pub fn forget(&mut self) {
        self.fresh = false;
    }

    /// A frame kept nothing (a split screen, an output that cannot be copied): nothing is generated
    /// after it, and the next frame has no frame before it to be put between.
    pub fn lose(&mut self) {
        self.fresh = false;
        self.run = 0;
    }

    /// Keeps the finished picture on `output` — copied, before the interface is drawn over it — and
    /// the frame's motion and depth, from the G-buffer's `velocity` and `depth`. Keeps nothing, and
    /// says so, when `output` cannot be copied or is not of the format the warp writes.
    pub(crate) fn keep(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        velocity: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) -> bool {
        let texture = output.texture();
        if !texture.usage().contains(wgpu::TextureUsages::COPY_SRC)
            || texture.format() != self.format
        {
            self.lose();
            return false;
        }
        let size = texture.size();
        let scene = depth.texture().size();
        // The frame before last's textures, for this one, while their sizes hold.
        let kept = match self.kept[0].take() {
            Some(kept) if kept.sizes() == (size, scene) => kept,
            _ => self.make(device, size, scene),
        };
        encoder.copy_texture_to_texture(texture.as_image_copy(), kept.color.as_image_copy(), size);
        queue.write_buffer(
            &self.pack_params,
            0,
            bytemuck::bytes_of(&PackParams {
                reproject: self.reproject,
            }),
        );
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("frame_generation_pack_group"),
            layout: &self.pack_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(velocity),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.pack_params.as_entire_binding(),
                },
            ],
        });
        {
            let attachment = |view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Frame Generation Keep Pass"),
                color_attachments: &[attachment(&kept.motion_view), attachment(&kept.depth_view)],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pack_pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.kept.swap(0, 1);
        self.kept[1] = Some(kept);
        // A frame before at other sizes (a resize between them) is no frame to put this one after.
        let follows = self.kept[0]
            .as_ref()
            .is_some_and(|before| before.sizes() == (size, scene));
        self.run = if self.run >= 1 && follows { 2 } else { 1 };
        self.fresh = true;
        true
    }

    /// One frame's textures at these sizes.
    fn make(&self, device: &wgpu::Device, size: wgpu::Extent3d, scene: wgpu::Extent3d) -> Kept {
        let texture = |label, size, format, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: usage | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let color = texture(
            "frame_generation_kept",
            size,
            self.format,
            wgpu::TextureUsages::COPY_DST,
        );
        let motion = texture(
            "frame_generation_motion",
            scene,
            MOTION,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let depth = texture(
            "frame_generation_depth",
            scene,
            DEPTH,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        Kept {
            color_view: color.create_view(&wgpu::TextureViewDescriptor::default()),
            color,
            motion_view: motion.create_view(&wgpu::TextureViewDescriptor::default()),
            motion,
            depth_view: depth.create_view(&wgpu::TextureViewDescriptor::default()),
        }
    }

    /// Records the frame between the one before and the last drawn one into `target`, [`BETWEEN`] of
    /// the way: what [`Mode::Between`] shows in the drawn frame's place, before it. Nothing when the
    /// two frames before were not both kept, one after the other; returns whether it drew.
    pub(crate) fn record_between(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) -> bool {
        let (Some(before), Some(last)) = (&self.kept[0], &self.kept[1]) else {
            return false;
        };
        if self.run < 2 {
            return false;
        }
        self.warp(
            device,
            queue,
            encoder,
            target,
            &self.between_pipeline,
            last,
            before,
            BETWEEN,
        )
    }

    /// Records the generated frame into `target`: the last drawn frame moved on by `ahead` of a frame
    /// ([`AHEAD`] for the middle of the gap; 0 is the frame itself, which [`Mode::Between`] shows
    /// after the in-between one). Nothing when nothing was kept, or `target` is another size than the
    /// kept picture (a resize between the two); returns whether it drew.
    pub fn record(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        ahead: f32,
    ) -> bool {
        let Some(last) = &self.kept[1] else {
            return false;
        };
        if !self.fresh {
            return false;
        }
        self.warp(
            device,
            queue,
            encoder,
            target,
            &self.ahead_pipeline,
            last,
            last,
            ahead,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn warp(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        pipeline: &wgpu::RenderPipeline,
        last: &Kept,
        before: &Kept,
        t: f32,
    ) -> bool {
        if target.texture().size() != last.color.size() || target.texture().format() != self.format
        {
            return false;
        }
        queue.write_buffer(
            &self.params,
            0,
            bytemuck::bytes_of(&WarpParams { t, _pad: [0.0; 3] }),
        );
        let view = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("frame_generation_group"),
            layout: &self.layout,
            entries: &[
                view(0, &last.color_view),
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                view(2, &last.motion_view),
                view(3, &last.depth_view),
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: self.params.as_entire_binding(),
                },
                view(5, &before.color_view),
                view(6, &before.motion_view),
                view(7, &before.depth_view),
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
        pass.set_pipeline(pipeline);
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
