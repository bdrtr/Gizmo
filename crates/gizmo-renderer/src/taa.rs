use crate::pipeline::load_shader;
use gizmo_math::{Mat3, Mat4, Vec3};

// ── GPU-side uniform ──────────────────────────────────────────────────────────

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct TaaParamsGpu {
    jitter: [f32; 2],  // NDC-space subpixel offset of this frame's projection
    alpha: f32, // 1 = no history to keep (the first frame, after a reset); below, history is kept
    motion_share: f32, // `TaaState::motion_share`
    input: [f32; 2], // the size the scene is drawn at, which the blit writes back into
    motion_slack: f32, // `TaaState::motion_slack`
    _pad2: f32,
    sky_to_last: [[f32; 4]; 3], // ndc (x, y, 1) of the sky → where it was: clip (x, y, w)
}

/// Where the sky is seen from in a frame, for the next one to find it by ([`TaaState::follow_sky`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyView {
    /// The camera's view-projection, without the frame's jitter.
    pub view_proj: Mat4,
    /// Where the eye is over the sky's clouds, metres along X and Z
    /// ([`clouds::eye_over`](crate::clouds::eye_over)); `None` with no clouds.
    pub over_clouds: Option<[f64; 2]>,
}

impl SkyView {
    /// Takes a point of the sky seen at NDC `(x, y, 1)` from here to where `last` saw it, as clip `(x,
    /// y, w)`. The identity under a projection that sees no sky (an orthographic one: every direction
    /// is the same one).
    fn to_last(self, last: Self) -> Mat3 {
        // A direction in clip space: the view-projection without where the camera is.
        let directions = |m: Mat4| {
            Mat3::from_cols(
                Vec3::new(m.x_axis.x, m.x_axis.y, m.x_axis.w),
                Vec3::new(m.y_axis.x, m.y_axis.y, m.y_axis.w),
                Vec3::new(m.z_axis.x, m.z_axis.y, m.z_axis.w),
            )
        };
        let (now, before) = (directions(self.view_proj), directions(last.view_proj));
        if now.determinant().abs() < 1e-6 || before.determinant().abs() < 1e-6 {
            return Mat3::IDENTITY;
        }
        // A cloud at the height the shaders take them to be at (`clouds_over`) stood aside by as much
        // as the eye has gone under it.
        let mut aside = Mat3::IDENTITY;
        if let (Some(here), Some(there)) = (self.over_clouds, last.over_clouds) {
            let gone = |i: usize| ((here[i] - there[i]) / f64::from(crate::clouds::MIDDLE)) as f32;
            aside.y_axis = Vec3::new(gone(0), 1.0, gone(1));
        }
        before * aside * now.inverse()
    }
}

// ── TaaState ──────────────────────────────────────────────────────────────────

/// Temporal anti-aliasing: this frame resolved against the last one — and, for a scene drawn below
/// the size it is shown at, **temporal upscaling** (TAAU): the history is kept at the shown size and
/// each frame's jittered samples are put where they belong in it, so over a few frames the picture
/// gathers the detail of the larger size instead of being one small frame stretched.
///
/// The camera is jittered by a sub-pixel Halton offset each frame, so successive frames sample
/// different points inside each pixel; the resolve pass finds each pixel's history through the
/// G-buffer's velocity target (camera and object motion together, `crate::motion`) and blends. Hence the ping-pong: a frame cannot be both the history being read
/// and the output being written, so the two textures swap roles every frame.
pub struct TaaState {
    /// Which build of the effect this is — every `new` takes the next number. A split-screen
    /// view's or a texture camera's own state compares it with the renderer's to know whether the
    /// renderer's was built again since its own was (`Renderer::with_view_history`).
    pub(crate) generation: u64,
    // Ping-pong history buffers (Rgba16Float)
    history_a: wgpu::Texture,
    history_a_view: wgpu::TextureView,
    history_b: wgpu::Texture,
    history_b_view: wgpu::TextureView,

    // false → read A (history), write B (output)
    // true  → read B (history), write A (output)
    frame_parity: bool,
    /// The frame counter driving the Halton jitter sequence.
    pub frame_index: u32,
    /// Where the last frame saw the sky from, and what takes this one's there.
    sky_view: Option<SkyView>,
    sky_to_last: Mat3,

    // Samplers and uniform buffer (never recreated on resize)
    params_buffer: wgpu::Buffer,
    linear_sampler: wgpu::Sampler,
    nearest_sampler: wgpu::Sampler,

    // Resolve pipeline: group 0 → { params, t_current, t_history, t_position, samplers }
    /// The resolve pass: current frame + reprojected history → the anti-aliased result.
    pub resolve_pipeline: wgpu::RenderPipeline,
    resolve_bgl: wgpu::BindGroupLayout,
    resolve_bg_read_a: wgpu::BindGroup, // history=A → output=B
    resolve_bg_read_b: wgpu::BindGroup, // history=B → output=A

    // Blit pipeline: group 0 empty, group 1 → { t_taa_out, s_blit }
    /// The blit pass, copying whichever history buffer is this frame's output onward.
    pub blit_pipeline: wgpu::RenderPipeline,
    blit_bgl: wgpu::BindGroupLayout,
    blit_bg_a: wgpu::BindGroup, // reads A (used when parity=true, A is output)
    blit_bg_b: wgpu::BindGroup, // reads B (used when parity=false, B is output)
    _empty_bgl: wgpu::BindGroupLayout,
    /// An empty bind group for the blit pipeline's unused group 0 — a pipeline's groups must all
    /// be bound even when a shader reads none of them.
    pub empty_bg: wgpu::BindGroup,

    /// The history buffers' width, in pixels: the size the view is shown at, which is the scene's
    /// unless it [upscales](Self::upscales).
    pub width: u32,
    /// Their height.
    pub height: u32,
    /// The size the scene is drawn at — the current frame the resolve reads.
    input: (u32, u32),
    /// How many frames the jitter takes to come round: more when each frame's samples are spread over
    /// more output pixels ([`jitter_phases`]).
    phases: u32,
    /// The most of a frame that goes into the picture where things move: 0.2 by default. Lower holds
    /// reflections and thin bright edges steadier as the camera moves, and lets go of what changes slower.
    pub motion_share: f32,
    /// How many of its neighbourhood's spreads further than usual the history of a moving point may lie
    /// before it is clipped: 0 by default. A scene of lamps and polished surfaces takes 1 to 2, as each
    /// frame's few samples catch or miss a highlight; more leaves trails.
    pub motion_slack: f32,
    /// Whether TAA runs. Off, the camera is not jittered either.
    pub enabled: bool,
}

impl TaaState {
    /// Builds both history buffers, both pipelines and all four bind-group permutations for a
    /// target of the given size.
    /// `velocity_view` is the G-buffer's velocity target (`DeferredState::velocity_view`): where each
    /// pixel's surface was last frame, which is where its history is read.
    pub fn new(
        device: &wgpu::Device,
        hdr_view: &wgpu::TextureView,
        position_view: &wgpu::TextureView,
        velocity_view: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Self {
        Self::upscaling(
            device,
            hdr_view,
            position_view,
            velocity_view,
            (width, height),
            (width, height),
        )
    }

    /// [`new`](Self::new) for a scene drawn at `input` and shown at `output`: the history, and what
    /// the resolve writes, at `output`. The same size twice is plain TAA.
    pub fn upscaling(
        device: &wgpu::Device,
        hdr_view: &wgpu::TextureView,
        position_view: &wgpu::TextureView,
        velocity_view: &wgpu::TextureView,
        input: (u32, u32),
        (width, height): (u32, u32),
    ) -> Self {
        let params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("taa_params"),
            size: std::mem::size_of::<TaaParamsGpu>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let nearest_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let (history_a, history_a_view) = mk_history_tex(device, width, height);
        let (history_b, history_b_view) = mk_history_tex(device, width, height);

        let resolve_bgl = mk_resolve_bgl(device);
        let blit_bgl = mk_blit_bgl(device);
        let empty_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("taa_empty_bgl"),
            entries: &[],
        });
        let empty_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("taa_empty_bg"),
            layout: &empty_bgl,
            entries: &[],
        });

        let resolve_bg_read_a = mk_resolve_bg(
            device,
            &resolve_bgl,
            &params_buffer,
            hdr_view,
            &history_a_view,
            position_view,
            velocity_view,
            &linear_sampler,
            &nearest_sampler,
        );
        let resolve_bg_read_b = mk_resolve_bg(
            device,
            &resolve_bgl,
            &params_buffer,
            hdr_view,
            &history_b_view,
            position_view,
            velocity_view,
            &linear_sampler,
            &nearest_sampler,
        );
        let blit_bg_a = mk_blit_bg(
            device,
            &blit_bgl,
            &history_a_view,
            &linear_sampler,
            &params_buffer,
        );
        let blit_bg_b = mk_blit_bg(
            device,
            &blit_bgl,
            &history_b_view,
            &linear_sampler,
            &params_buffer,
        );

        let resolve_pipeline = mk_resolve_pipeline(device, &resolve_bgl, input != (width, height));
        let blit_pipeline = mk_blit_pipeline(device, &empty_bgl, &blit_bgl);

        Self {
            generation: crate::renderer::next_state_generation(),
            history_a,
            history_a_view,
            history_b,
            history_b_view,
            frame_parity: false,
            frame_index: 0,
            sky_view: None,
            sky_to_last: Mat3::IDENTITY,
            params_buffer,
            linear_sampler,
            nearest_sampler,
            resolve_pipeline,
            resolve_bgl,
            resolve_bg_read_a,
            resolve_bg_read_b,
            blit_pipeline,
            blit_bgl,
            blit_bg_a,
            blit_bg_b,
            _empty_bgl: empty_bgl,
            empty_bg,
            width,
            height,
            input,
            motion_share: 0.2,
            motion_slack: 0.0,
            phases: jitter_phases(input, (width, height)),
            enabled: true,
        }
    }

    /// Recreate history textures and rebind after a window resize. The scene is then drawn at the
    /// history's size: a state that [upscaled](Self::upscales) no longer does.
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        hdr_view: &wgpu::TextureView,
        position_view: &wgpu::TextureView,
        velocity_view: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) {
        let (history_a, history_a_view) = mk_history_tex(device, width, height);
        let (history_b, history_b_view) = mk_history_tex(device, width, height);

        self.resolve_bg_read_a = mk_resolve_bg(
            device,
            &self.resolve_bgl,
            &self.params_buffer,
            hdr_view,
            &history_a_view,
            position_view,
            velocity_view,
            &self.linear_sampler,
            &self.nearest_sampler,
        );
        self.resolve_bg_read_b = mk_resolve_bg(
            device,
            &self.resolve_bgl,
            &self.params_buffer,
            hdr_view,
            &history_b_view,
            position_view,
            velocity_view,
            &self.linear_sampler,
            &self.nearest_sampler,
        );
        self.blit_bg_a = mk_blit_bg(
            device,
            &self.blit_bgl,
            &history_a_view,
            &self.linear_sampler,
            &self.params_buffer,
        );
        self.blit_bg_b = mk_blit_bg(
            device,
            &self.blit_bgl,
            &history_b_view,
            &self.linear_sampler,
            &self.params_buffer,
        );

        if self.upscales() {
            self.resolve_pipeline = mk_resolve_pipeline(device, &self.resolve_bgl, false);
        }
        self.history_a = history_a;
        self.history_a_view = history_a_view;
        self.history_b = history_b;
        self.history_b_view = history_b_view;
        self.width = width;
        self.height = height;
        self.input = (width, height);
        self.phases = jitter_phases(self.input, (width, height));
        // Reset parity so stale history doesn't ghost after resize
        self.frame_parity = false;
        self.frame_index = 0;
        self.sky_view = None;
    }

    /// Halton sequence jitter: pixel offsets in [−0.5, 0.5] range.
    /// 8-frame repeating sequence using base-2 (x) and base-3 (y).
    pub fn get_jitter(frame: u32) -> [f32; 2] {
        Self::jitter_in(frame, 8)
    }

    /// The jitter of `frame` in a sequence of `phases` frames: [`get_jitter`](Self::get_jitter) for
    /// any length.
    pub fn jitter_in(frame: u32, phases: u32) -> [f32; 2] {
        let i = (frame % phases.max(1)) + 1;
        [halton(i, 2) - 0.5, halton(i, 3) - 0.5]
    }

    /// This frame's jitter, in pixels of the scene's size: eight frames to a cycle, or more while it
    /// [upscales](Self::upscales) ([`jitter_phases`]).
    pub fn jitter(&self) -> [f32; 2] {
        Self::jitter_in(self.frame_index, self.phases)
    }

    /// Whether the history is larger than the scene: a scene drawn below its shown size and put
    /// together at it (temporal upscaling). The composite then reads the resolve's output
    /// ([`output_view`](Self::output_view)) instead of the HDR target.
    pub fn upscales(&self) -> bool {
        self.input != (self.width, self.height)
    }

    /// The size the scene is drawn at: the current frame the resolve reads.
    pub fn input_size(&self) -> (u32, u32) {
        self.input
    }

    /// What the last resolve wrote, after [`advance_frame`](Self::advance_frame): the anti-aliased
    /// frame at the history's size, which the composite reads while TAA [upscales](Self::upscales).
    pub fn output_view(&self) -> &wgpu::TextureView {
        if self.frame_parity {
            &self.history_b_view
        } else {
            &self.history_a_view
        }
    }

    /// A bilinear, clamped sampler: what reads [`output_view`](Self::output_view) at any size.
    pub fn sampler(&self) -> &wgpu::Sampler {
        &self.linear_sampler
    }

    /// Takes where this frame sees the sky from: its history is read from where the last frame saw it.
    /// Before [`update_params`](Self::update_params), once a frame.
    pub fn follow_sky(&mut self, view: SkyView) {
        self.sky_to_last = self
            .sky_view
            .map_or(Mat3::IDENTITY, |last| view.to_last(last));
        self.sky_view = Some(view);
    }

    /// Uploads this frame's jitter (NDC) and whether there is history to keep (`alpha` 1 = none).
    pub fn update_params(&self, queue: &wgpu::Queue, jitter: [f32; 2], alpha: f32) {
        let data = TaaParamsGpu {
            jitter,
            alpha,
            motion_share: self.motion_share.clamp(0.02, 1.0),
            input: [self.input.0 as f32, self.input.1 as f32],
            motion_slack: self.motion_slack.max(0.0),
            _pad2: 0.0,
            sky_to_last: [
                self.sky_to_last.x_axis.extend(0.0).to_array(),
                self.sky_to_last.y_axis.extend(0.0).to_array(),
                self.sky_to_last.z_axis.extend(0.0).to_array(),
            ],
        };
        queue.write_buffer(&self.params_buffer, 0, bytemuck::bytes_of(&data));
    }

    /// Advance ping-pong and frame counter (call after both resolve and blit passes).
    pub fn advance_frame(&mut self) {
        self.frame_parity = !self.frame_parity;
        self.frame_index = self.frame_index.wrapping_add(1);
    }

    /// Returns (resolve_bind_group, output_history_view) for the current frame.
    pub fn current_resolve_inputs_output(&self) -> (&wgpu::BindGroup, &wgpu::TextureView) {
        if !self.frame_parity {
            (&self.resolve_bg_read_a, &self.history_b_view)
        } else {
            (&self.resolve_bg_read_b, &self.history_a_view)
        }
    }

    /// Returns the blit bind group that reads this frame's resolve output.
    pub fn current_blit_bg(&self) -> &wgpu::BindGroup {
        if !self.frame_parity {
            &self.blit_bg_b // B was just written
        } else {
            &self.blit_bg_a // A was just written
        }
    }
}

/// How many frames the jitter takes to come round for a scene drawn at `input` and shown at `output`:
/// eight at the same size, and eight times the output pixels each scene pixel covers when it is
/// smaller (at most 32), so that every output pixel has a sample land near it within a cycle, as
/// every pixel has at the same size.
pub fn jitter_phases(input: (u32, u32), output: (u32, u32)) -> u32 {
    let covers =
        (output.0 as f32 * output.1 as f32) / (input.0.max(1) as f32 * input.1.max(1) as f32);
    ((8.0 * covers.max(1.0)).round() as u32).clamp(8, 32)
}

// ── Halton sequence ───────────────────────────────────────────────────────────

fn halton(mut i: u32, base: u32) -> f32 {
    let mut result = 0.0f32;
    let mut f = 1.0f32 / base as f32;
    while i > 0 {
        result += f * (i % base) as f32;
        i /= base;
        f /= base as f32;
    }
    result
}

// ── Texture helpers ───────────────────────────────────────────────────────────

fn mk_history_tex(device: &wgpu::Device, w: u32, h: u32) -> (wgpu::Texture, wgpu::TextureView) {
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("taa_history"),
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

// ── Bind group layouts ────────────────────────────────────────────────────────

fn mk_resolve_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let tex_nf = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            multisampled: false,
            view_dimension: wgpu::TextureViewDimension::D2,
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
        },
        count: None,
    };
    let tex_f = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            multisampled: false,
            view_dimension: wgpu::TextureViewDimension::D2,
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
        },
        count: None,
    };
    let sampler = |binding: u32, ty: wgpu::SamplerBindingType| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(ty),
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("taa_resolve_bgl"),
        entries: &[
            // binding 0: TaaParams uniform
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(
                        std::mem::size_of::<TaaParamsGpu>() as u64
                    ),
                },
                count: None,
            },
            tex_f(1),  // t_current  (HDR, textureSample bilinear to undo jitter)
            tex_f(2),  // t_history  (history, textureSample bilinear)
            tex_nf(3), // t_position (G-buffer, textureLoad)
            sampler(4, wgpu::SamplerBindingType::Filtering), // s_linear
            sampler(5, wgpu::SamplerBindingType::NonFiltering), // s_nearest
            tex_nf(6), // t_velocity (G-buffer, textureLoad)
        ],
    })
}

fn mk_blit_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("taa_blit_bgl"),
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
            // Bilinear: an upscaled output is read down to the scene's size.
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            // The parameters: the scene's size, which the blit writes into.
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(
                        std::mem::size_of::<TaaParamsGpu>() as u64
                    ),
                },
                count: None,
            },
        ],
    })
}

// ── Bind group constructors ───────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn mk_resolve_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    params_buf: &wgpu::Buffer,
    current_view: &wgpu::TextureView,
    history_view: &wgpu::TextureView,
    position_view: &wgpu::TextureView,
    velocity_view: &wgpu::TextureView,
    linear_sampler: &wgpu::Sampler,
    nearest_sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("taa_resolve_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: params_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(current_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(history_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(position_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(linear_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::Sampler(nearest_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(velocity_view),
            },
        ],
    })
}

fn mk_blit_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    taa_out: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    params_buf: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("taa_blit_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(taa_out),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: params_buf.as_entire_binding(),
            },
        ],
    })
}

// ── Pipeline constructors ─────────────────────────────────────────────────────

/// The resolve for a history larger than the scene (`upscaling`), or for one of its size.
fn mk_resolve_pipeline(
    device: &wgpu::Device,
    resolve_bgl: &wgpu::BindGroupLayout,
    upscaling: bool,
) -> wgpu::RenderPipeline {
    let shader = load_shader(
        device,
        "demo/assets/shaders/taa.wgsl",
        include_str!("shaders/taa.wgsl"),
        "TAA Shader",
    );
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("taa_resolve_layout"),
        bind_group_layouts: &[Some(resolve_bgl)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("taa_resolve_pipeline"),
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
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &[("UPSCALING", f64::from(u8::from(upscaling)))],
                ..Default::default()
            },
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

fn mk_blit_pipeline(
    device: &wgpu::Device,
    empty_bgl: &wgpu::BindGroupLayout,
    blit_bgl: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let shader = load_shader(
        device,
        "demo/assets/shaders/taa.wgsl",
        include_str!("shaders/taa.wgsl"),
        "TAA Blit Shader",
    );
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("taa_blit_layout"),
        bind_group_layouts: &[Some(empty_bgl), Some(blit_bgl)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("taa_blit_pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_blit"),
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

#[cfg(test)]
mod tests {
    use super::*;

    // Pure Halton-sequence coverage for the TAA subpixel jitter — no GPU state.
    #[test]
    fn halton_matches_known_base_values() {
        // Base-2: 1/2, 1/4, 3/4, 1/8 ...
        assert!((halton(1, 2) - 0.5).abs() < 1e-6);
        assert!((halton(2, 2) - 0.25).abs() < 1e-6);
        assert!((halton(3, 2) - 0.75).abs() < 1e-6);
        assert!((halton(4, 2) - 0.125).abs() < 1e-6);
        // Base-3: 1/3, 2/3 ...
        assert!((halton(1, 3) - 1.0 / 3.0).abs() < 1e-6);
        assert!((halton(2, 3) - 2.0 / 3.0).abs() < 1e-6);
        // i = 0 is the empty sum.
        assert_eq!(halton(0, 2), 0.0);
    }

    #[test]
    fn jitter_stays_in_the_subpixel_range_and_repeats_every_8_frames() {
        for f in 0..40u32 {
            let [x, y] = TaaState::get_jitter(f);
            // Halton ∈ [0,1) → jitter ∈ [−0.5, 0.5).
            assert!((-0.5..0.5).contains(&x), "x out of range at frame {f}: {x}");
            assert!((-0.5..0.5).contains(&y), "y out of range at frame {f}: {y}");
            // 8-frame period.
            let [x8, y8] = TaaState::get_jitter(f + 8);
            assert!(
                (x - x8).abs() < 1e-6 && (y - y8).abs() < 1e-6,
                "not periodic at frame {f}"
            );
        }
    }

    #[test]
    fn an_upscaled_scene_jitters_over_more_frames() {
        assert_eq!(jitter_phases((128, 128), (128, 128)), 8);
        // Each scene pixel covers two output pixels: sixteen frames to a cycle.
        assert_eq!(jitter_phases((100, 100), (100, 200)), 16);
        // Half each way covers four; a quarter each way would be 128, held at 32.
        assert_eq!(jitter_phases((64, 64), (128, 128)), 32);
        assert_eq!(jitter_phases((32, 32), (128, 128)), 32);
        // Never fewer than eight, whatever the sizes say.
        assert_eq!(jitter_phases((200, 200), (100, 100)), 8);
        // Every phase of the longer cycle is a jitter of its own, still inside the pixel.
        let all: Vec<[f32; 2]> = (0..32).map(|f| TaaState::jitter_in(f, 32)).collect();
        for (i, j) in all.iter().enumerate() {
            assert!(j.iter().all(|c| (-0.5..0.5).contains(c)), "{j:?}");
            assert!(all[..i].iter().all(|k| k != j), "phase {i} repeats {j:?}");
        }
        assert_eq!(TaaState::jitter_in(5, 8), TaaState::get_jitter(5));
    }

    #[test]
    fn jitter_is_deterministic_and_varies_between_frames() {
        // Frame 0 uses Halton index 1: x = halton(1,2) − 0.5 = 0.0,
        // y = halton(1,3) − 0.5 = 1/3 − 1/2.
        let [x0, y0] = TaaState::get_jitter(0);
        assert!(x0.abs() < 1e-6);
        assert!((y0 - (1.0 / 3.0 - 0.5)).abs() < 1e-6);
        // Same input → same output; consecutive frames differ (real sampling spread).
        assert_eq!(TaaState::get_jitter(3), TaaState::get_jitter(3));
        assert_ne!(TaaState::get_jitter(0), TaaState::get_jitter(1));
    }

    /// Where the sky was: turned with the camera, moved with nothing but its clouds, and left where it
    /// is by a projection in which every line of sight is the same one.
    #[test]
    fn the_sky_is_found_where_the_last_frame_saw_it() {
        let proj = Mat4::perspective_rh(1.0, 1.5, 0.1, 1000.0);
        let seen_from = |eye: Vec3, toward: Vec3, over_clouds| SkyView {
            view_proj: proj * Mat4::look_at_rh(eye, eye + toward, Vec3::Y),
            over_clouds,
        };
        let ndc = |view: SkyView, dir: Vec3| {
            let c = view.view_proj * dir.extend(0.0);
            Vec3::new(c.x / c.w, c.y / c.w, 1.0)
        };
        let dir = Vec3::new(0.2, 0.5, -1.0).normalize();
        let before = seen_from(Vec3::new(5.0, 2.0, 1.0), Vec3::new(0.1, 0.3, -1.0), None);
        // Turned, and walked: the walk moves no sky.
        let now = seen_from(Vec3::new(9.0, 2.0, 4.0), Vec3::new(0.2, 0.35, -1.0), None);
        let was = now.to_last(before) * ndc(now, dir);
        assert!((was / was.z - ndc(before, dir)).length() < 1e-4);

        // The eye three metres on under the clouds: one now along `dir` stood three metres further on.
        let still = |over| seen_from(Vec3::ZERO, Vec3::new(0.1, 0.3, -1.0), Some(over));
        let (before, now) = (still([10.0, 20.0]), still([13.0, 20.0]));
        let was = now.to_last(before) * ndc(now, dir);
        let cloud = dir * (crate::clouds::MIDDLE / dir.y) + Vec3::X * 3.0;
        assert!((was / was.z - ndc(before, cloud)).length() < 1e-4);
        assert!(was.x / was.z > ndc(now, dir).x);

        let flat = SkyView {
            view_proj: Mat4::orthographic_rh(-5.0, 5.0, -5.0, 5.0, 0.1, 100.0),
            over_clouds: None,
        };
        assert_eq!(flat.to_last(flat), Mat3::IDENTITY);
    }
}
