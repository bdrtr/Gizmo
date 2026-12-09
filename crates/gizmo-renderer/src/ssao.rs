use wgpu::util::DeviceExt;

use crate::deferred::DeferredState;
use crate::pipeline::{load_shader, load_shader_composed, SceneState};

const KERNEL_SIZE: usize = 64;
const NOISE_SIZE: u32 = 4;

// ── CPU data types ────────────────────────────────────────────────────────────

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct SsaoKernel {
    samples: [[f32; 4]; KERNEL_SIZE],
    /// `x` = sampling radius in metres, `y` = depth bias, `z` = how many samples to take; `w` unused.
    /// See [`SsaoState::set_shape`] and [`SsaoState::set_quality`].
    shape: [f32; 4],
}

/// How many directions each pixel looks in for an occluder. More is a more exact shape and costs in
/// step with it: the pass runs at half resolution, and each sample is a projection and a texture read.
///
/// There is no temporal stage to go with it, because there is nothing left for one to do. The noise
/// tile is two half-resolution pixels across and the blur after this pass is five, so the noise is
/// gone before the frame sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum SsaoQuality {
    /// 8 samples.
    Low,
    /// 16 samples, what the pass has always taken.
    #[default]
    Medium,
    /// 32 samples.
    High,
    /// 64 samples.
    Ultra,
}

impl SsaoQuality {
    /// How many samples each pixel takes at this level.
    #[must_use]
    pub fn samples(self) -> usize {
        match self {
            Self::Low => 8,
            Self::Medium => 16,
            Self::High => 32,
            Self::Ultra => 64,
        }
    }
}

/// The sampling radius the AO pass starts with, in metres — how far a crease looks for an
/// occluder. The value the shader had as a literal.
pub const SSAO_DEFAULT_RADIUS: f32 = 0.5;
/// The depth bias it starts with — how far behind a sample an occluder must be to count, so a
/// flat surface does not occlude itself. The value the shader had as a literal.
pub const SSAO_DEFAULT_BIAS: f32 = 0.015;

/// The SSAO pass's one dial, in the uniform block it reads.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SsaoParams {
    /// How dark the occlusion gets. 0 = no occlusion, 1 = the raw computed term.
    pub strength: f32,
    _pad: [f32; 3],
}

impl Default for SsaoParams {
    fn default() -> Self {
        Self {
            strength: 0.8,
            _pad: [0.0; 3],
        }
    }
}

// ── SsaoState ────────────────────────────────────────────────────────────────

/// Screen-space ambient occlusion: three passes, and everything they need.
///
/// Compute the AO term from the G-buffer's depth and normals, blur it (the sample kernel is noisy
/// by construction — that is what trades banding for grain), then multiply it into the HDR target.
/// The blur is a separate texture rather than in-place because a blur that reads what it is writing
/// smears in one direction.
pub struct SsaoState {
    /// The raw, noisy AO term.
    pub ao_texture: wgpu::Texture,
    /// Its view.
    pub ao_view: wgpu::TextureView,
    /// The blurred AO term — what actually multiplies the frame.
    pub ao_blurred_texture: wgpu::Texture,
    /// Its view.
    pub ao_blurred_view: wgpu::TextureView,

    // Noise + kernel resources (static — never resized)
    _noise_texture: wgpu::Texture,
    noise_view: wgpu::TextureView,
    noise_sampler: wgpu::Sampler,
    gbuf_sampler: wgpu::Sampler,
    kernel_buffer: wgpu::Buffer,
    /// The [`SsaoParams`] uniform buffer.
    pub params_buffer: wgpu::Buffer,

    // SSAO pass: G-buffer inputs → raw AO
    /// The AO pass: G-buffer in, raw AO out.
    pub ssao_pipeline: wgpu::RenderPipeline,
    ssao_gbuf_bgl: wgpu::BindGroupLayout,
    /// Its G-buffer inputs. Rebuilt on resize, because the G-buffer views are.
    pub ssao_gbuf_bind_group: wgpu::BindGroup,

    // Blur pass: raw AO → blurred AO
    /// The blur pass: raw AO in, blurred AO out.
    pub blur_pipeline: wgpu::RenderPipeline,
    blur_bgl: wgpu::BindGroupLayout,
    /// Its input. Rebuilt on resize.
    pub blur_bind_group: wgpu::BindGroup,

    // Apply pass: blurred AO × HDR (multiply blend)
    /// The apply pass: multiplies the blurred AO into the HDR target.
    pub apply_pipeline: wgpu::RenderPipeline,
    apply_bgl: wgpu::BindGroupLayout,
    /// Its input. Rebuilt on resize.
    pub apply_bind_group: wgpu::BindGroup,

    /// The AO targets' width, in pixels.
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

impl SsaoState {
    /// Builds every SSAO resource for a target of the given size, including the hemisphere sample
    /// kernel and the tiling noise texture (which are static and survive a resize).
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneState,
        deferred: &DeferredState,
        width: u32,
        height: u32,
    ) -> Self {
        let kernel_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ssao_kernel"),
            contents: bytemuck::bytes_of(&build_kernel(SsaoQuality::default().samples())),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let (noise_texture, noise_view) = build_noise_texture(device, queue);

        let noise_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let gbuf_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let params_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ssao_params"),
            contents: bytemuck::bytes_of(&SsaoParams::default()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let half_w = (width / 2).max(1);
        let half_h = (height / 2).max(1);
        let (ao_texture, ao_view) = mk_ao_tex(device, half_w, half_h);
        let (ao_blurred_texture, ao_blurred_view) = mk_ao_tex(device, half_w, half_h);

        // ── Bind group layouts ──────────────────────────────────────────────
        let ssao_gbuf_bgl = mk_ssao_gbuf_bgl(device);
        let blur_bgl = mk_blur_bgl(device);
        let apply_bgl = mk_apply_bgl(device);

        // ── Bind groups ─────────────────────────────────────────────────────
        let ssao_gbuf_bind_group = mk_ssao_gbuf_bg(
            device,
            &ssao_gbuf_bgl,
            &deferred.normal_roughness_view,
            &deferred.world_position_view,
            &noise_view,
            &gbuf_sampler,
            &noise_sampler,
            &kernel_buffer,
        );
        let blur_bind_group = mk_blur_bg(
            device,
            &blur_bgl,
            &ao_view,
            &gbuf_sampler,
            &deferred.world_position_view,
            &deferred.normal_roughness_view,
        );
        let apply_bind_group = mk_apply_bg(
            device,
            &apply_bgl,
            &ao_blurred_view,
            &gbuf_sampler,
            &params_buffer,
            &deferred.world_position_view,
            &deferred.normal_roughness_view,
        );

        // ── Pipelines ───────────────────────────────────────────────────────
        let ssao_pipeline = mk_ssao_pipeline(device, scene, &ssao_gbuf_bgl);
        let blur_pipeline = mk_blur_pipeline(device, &blur_bgl);
        let apply_pipeline = mk_apply_pipeline(device, &apply_bgl);

        Self {
            enabled: true,
            ao_texture,
            ao_view,
            ao_blurred_texture,
            ao_blurred_view,
            _noise_texture: noise_texture,
            noise_view,
            noise_sampler,
            gbuf_sampler,
            kernel_buffer,
            params_buffer,
            ssao_pipeline,
            ssao_gbuf_bgl,
            ssao_gbuf_bind_group,
            blur_pipeline,
            blur_bgl,
            blur_bind_group,
            apply_pipeline,
            apply_bgl,
            apply_bind_group,
            width,
            height,
        }
    }

    /// Recreate AO textures and rebind G-buffer views after a resize.
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        deferred: &DeferredState,
        width: u32,
        height: u32,
    ) {
        let half_w = (width / 2).max(1);
        let half_h = (height / 2).max(1);
        let (ao_texture, ao_view) = mk_ao_tex(device, half_w, half_h);
        let (ao_blurred_texture, ao_blurred_view) = mk_ao_tex(device, half_w, half_h);

        self.ssao_gbuf_bind_group = mk_ssao_gbuf_bg(
            device,
            &self.ssao_gbuf_bgl,
            &deferred.normal_roughness_view,
            &deferred.world_position_view,
            &self.noise_view,
            &self.gbuf_sampler,
            &self.noise_sampler,
            &self.kernel_buffer,
        );
        self.blur_bind_group = mk_blur_bg(
            device,
            &self.blur_bgl,
            &ao_view,
            &self.gbuf_sampler,
            &deferred.world_position_view,
            &deferred.normal_roughness_view,
        );
        self.apply_bind_group = mk_apply_bg(
            device,
            &self.apply_bgl,
            &ao_blurred_view,
            &self.gbuf_sampler,
            &self.params_buffer,
            &deferred.world_position_view,
            &deferred.normal_roughness_view,
        );

        self.ao_texture = ao_texture;
        self.ao_view = ao_view;
        self.ao_blurred_texture = ao_blurred_texture;
        self.ao_blurred_view = ao_blurred_view;
        self.width = width;
        self.height = height;
    }

    /// Reshape the occlusion: `radius` is how far (metres) each pixel looks for an occluder — small
    /// for the contact darkening of a crease, large for the broad dimming of a room's corners —
    /// and `bias` how far behind a sample an occluder must sit to count, against self-occlusion
    /// on flat surfaces. Starts at [`SSAO_DEFAULT_RADIUS`] / [`SSAO_DEFAULT_BIAS`]. Radius is
    /// clamped to 0.01–10 m and bias to 0–1.
    pub fn set_shape(&self, queue: &wgpu::Queue, radius: f32, bias: f32) {
        let radius = if radius.is_finite() {
            radius.clamp(0.01, 10.0)
        } else {
            SSAO_DEFAULT_RADIUS
        };
        let bias = if bias.is_finite() {
            bias.clamp(0.0, 1.0)
        } else {
            SSAO_DEFAULT_BIAS
        };
        let offset = std::mem::offset_of!(SsaoKernel, shape) as u64;
        queue.write_buffer(
            &self.kernel_buffer,
            offset,
            bytemuck::cast_slice(&[radius, bias]),
        );
    }

    /// How many directions each pixel looks in. Starts at [`SsaoQuality::Medium`]. The radius and bias
    /// stay as [`set_shape`](Self::set_shape) left them.
    pub fn set_quality(&self, queue: &wgpu::Queue, quality: SsaoQuality) {
        let kernel = build_kernel(quality.samples());
        queue.write_buffer(
            &self.kernel_buffer,
            0,
            bytemuck::cast_slice(&kernel.samples),
        );
        let count = std::mem::offset_of!(SsaoKernel, shape) as u64 + 8;
        queue.write_buffer(
            &self.kernel_buffer,
            count,
            bytemuck::cast_slice(&[quality.samples() as f32]),
        );
    }

    /// Update the AO strength parameter at runtime.
    pub fn set_strength(&self, queue: &wgpu::Queue, strength: f32) {
        queue.write_buffer(
            &self.params_buffer,
            0,
            bytemuck::bytes_of(&SsaoParams {
                strength,
                _pad: [0.0; 3],
            }),
        );
    }
}

// ── Kernel & noise generation ─────────────────────────────────────────────────

fn build_kernel(count: usize) -> SsaoKernel {
    let mut kernel = SsaoKernel {
        samples: [[0.0; 4]; KERNEL_SIZE],
        shape: [SSAO_DEFAULT_RADIUS, SSAO_DEFAULT_BIAS, count as f32, 0.0],
    };
    // **A stratified set, not a random one.** The samples were directions from a seeded LCG — points
    // in a cube pushed onto the sphere, which crowds them toward its corners — and each level drew a
    // set of its own, so 32 samples were not a better estimate than 16, only another one (measured
    // away from 64: 16 at 2630, 32 at 2567, and the order flipped with any change to the pass). Here
    // each level covers the same distribution evenly: the height on the hemisphere from the van der
    // Corput sequence (every `count` here is a power of two, so it is exactly the `count` strata),
    // uniform over the hemisphere as the pass always meant (cosine-weighted would be Lambert's, and
    // would take most of the darkness out of a crease, whose occluder is seen edge-on); the turn by
    // the golden angle; the length stratified on its own index, still
    // crowded toward the surface (`0.1 + 0.9 t²`) for close-range occlusion. Height and length come
    // from different sequences, so a near sample is not always one along the normal.
    const GOLDEN_ANGLE: f32 = 2.399_963_2;
    let radical_inverse = |mut i: u32| -> f32 {
        i = i.reverse_bits();
        i as f32 / 4_294_967_296.0
    };
    for (i, sample) in kernel.samples.iter_mut().enumerate().take(count) {
        let u = radical_inverse(i as u32) + 0.5 / count as f32;
        let (sin_theta, cos_theta) = ((1.0 - u * u).max(0.0).sqrt(), u);
        let phi = i as f32 * GOLDEN_ANGLE;
        let t = (i as f32 + 0.5) / count as f32;
        let scale = 0.1 + t * t * 0.9;
        *sample = [
            sin_theta * phi.cos() * scale,
            sin_theta * phi.sin() * scale,
            cos_theta * scale,
            0.0,
        ];
    }
    kernel
}

fn build_noise_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> (wgpu::Texture, wgpu::TextureView) {
    let mut state: u32 = 0xCAFE_BABE;
    let mut rng = move || -> f32 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 9) as f32 / (u32::MAX >> 9) as f32
    };

    let n = (NOISE_SIZE * NOISE_SIZE) as usize;
    let mut pixels: Vec<[u8; 4]> = Vec::with_capacity(n);
    for _ in 0..n {
        let angle = rng() * 2.0 * std::f32::consts::PI;
        let (c, s) = (angle.cos(), angle.sin());
        let r = ((c * 0.5 + 0.5) * 255.0) as u8;
        let g = ((s * 0.5 + 0.5) * 255.0) as u8;
        pixels.push([r, g, 128, 255]); // z=0.5 → decoded as 0 (not used)
    }
    let raw: Vec<u8> = pixels.into_iter().flatten().collect();

    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ssao_noise"),
        size: wgpu::Extent3d {
            width: NOISE_SIZE,
            height: NOISE_SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        tex.as_image_copy(),
        &raw,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(NOISE_SIZE * 4),
            rows_per_image: None,
        },
        wgpu::Extent3d {
            width: NOISE_SIZE,
            height: NOISE_SIZE,
            depth_or_array_layers: 1,
        },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

// ── Texture helpers ───────────────────────────────────────────────────────────

fn mk_ao_tex(device: &wgpu::Device, w: u32, h: u32) -> (wgpu::Texture, wgpu::TextureView) {
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ssao_ao"),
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

fn mk_ssao_gbuf_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let tex_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            multisampled: false,
            view_dimension: wgpu::TextureViewDimension::D2,
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
        },
        count: None,
    };
    let filterable_tex = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            multisampled: false,
            view_dimension: wgpu::TextureViewDimension::D2,
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
        },
        count: None,
    };
    let sampler_entry = |binding: u32, ty: wgpu::SamplerBindingType| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(ty),
        count: None,
    };
    let uniform_entry = |binding: u32, size: u64| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(size),
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ssao_gbuf_bgl"),
        entries: &[
            tex_entry(0),      // t_normal
            tex_entry(1),      // t_position
            filterable_tex(2), // t_noise (filterable for repeat sampler)
            sampler_entry(3, wgpu::SamplerBindingType::Filtering),
            sampler_entry(4, wgpu::SamplerBindingType::Filtering),
            uniform_entry(5, std::mem::size_of::<SsaoKernel>() as u64),
        ],
    })
}

fn mk_blur_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ssao_blur_bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            // The G-buffer's position: which neighbours are on the same surface.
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
            // The G-buffer's normal: the plane a neighbour has to lie on.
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
        ],
    })
}

fn mk_apply_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ssao_apply_bgl"),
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
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(
                        std::mem::size_of::<SsaoParams>() as u64
                    ),
                },
                count: None,
            },
            // The G-buffer's position: which neighbours are on the same surface.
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
            // The G-buffer's normal: the plane a neighbour has to lie on.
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

// ── Bind group constructors ───────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn mk_ssao_gbuf_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    normal_view: &wgpu::TextureView,
    position_view: &wgpu::TextureView,
    noise_view: &wgpu::TextureView,
    gbuf_sampler: &wgpu::Sampler,
    noise_sampler: &wgpu::Sampler,
    kernel_buf: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ssao_gbuf_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(normal_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(position_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(noise_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(gbuf_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(noise_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: kernel_buf.as_entire_binding(),
            },
        ],
    })
}

fn mk_blur_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    ao_view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    position_view: &wgpu::TextureView,
    normal_view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ssao_blur_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(ao_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(position_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(normal_view),
            },
        ],
    })
}

fn mk_apply_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    ao_view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    params_buf: &wgpu::Buffer,
    position_view: &wgpu::TextureView,
    normal_view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ssao_apply_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(ao_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: params_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(position_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(normal_view),
            },
        ],
    })
}

// ── Pipeline constructors ─────────────────────────────────────────────────────

fn mk_ssao_pipeline(
    device: &wgpu::Device,
    scene: &SceneState,
    gbuf_bgl: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let shader = load_shader_composed(
        device,
        "demo/assets/shaders/ssao.wgsl",
        include_str!("shaders/ssao.wgsl"),
        "SSAO Shader",
    );
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ssao_layout"),
        bind_group_layouts: &[Some(&scene.global_bind_group_layout), Some(gbuf_bgl)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("ssao_pipeline"),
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

fn mk_blur_pipeline(device: &wgpu::Device, bgl: &wgpu::BindGroupLayout) -> wgpu::RenderPipeline {
    let shader = load_shader(
        device,
        "demo/assets/shaders/ssao_blur.wgsl",
        include_str!("shaders/ssao_blur.wgsl"),
        "SSAO Blur Shader",
    );
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ssao_blur_layout"),
        bind_group_layouts: &[Some(bgl)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("ssao_blur_pipeline"),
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

fn mk_apply_pipeline(device: &wgpu::Device, bgl: &wgpu::BindGroupLayout) -> wgpu::RenderPipeline {
    let shader = load_shader(
        device,
        "demo/assets/shaders/ssao_apply.wgsl",
        include_str!("shaders/ssao_apply.wgsl"),
        "SSAO Apply Shader",
    );
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ssao_apply_layout"),
        bind_group_layouts: &[Some(bgl)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("ssao_apply_pipeline"),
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
                // Multiply blend: hdr_final = hdr_existing * ao
                blend: Some(wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::Dst,
                        dst_factor: wgpu::BlendFactor::Zero,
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

crate::view_targets::screen_targets! {
    SsaoState => SsaoTargets {
        key blur_bgl: wgpu::BindGroupLayout;
        ao_texture: wgpu::Texture,
        ao_view: wgpu::TextureView,
        ao_blurred_texture: wgpu::Texture,
        ao_blurred_view: wgpu::TextureView,
        apply_bind_group: wgpu::BindGroup,
        blur_bind_group: wgpu::BindGroup,
        ssao_gbuf_bind_group: wgpu::BindGroup,
        width: u32,
        height: u32,
    }
}
