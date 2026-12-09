//! A separable Gaussian blur for the UI's effects — the frosted glass behind a box (`crate::ui_backdrop`)
//! and a text's soft shadow (`crate::ui_shadow`): one direction per pass into an `Rgba16Float` target, its
//! weights worked out per pixel from the standard deviation.

/// One direction per pass, weights worked out per pixel from `sigma`.
const SHADER: &str = r#"
struct Params {
    // The step between taps in the source's UV, and the standard deviation in those steps.
    step: vec2<f32>,
    sigma: f32,
    _pad: f32,
};
@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> params: Params;

struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> Out {
    let x = f32(i32(i) / 2) * 4.0 - 1.0;
    let y = f32(i32(i) % 2) * 4.0 - 1.0;
    var o: Out;
    o.pos = vec4<f32>(x, y, 0.0, 1.0);
    o.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    return o;
}

@fragment
fn fs_main(in: Out) -> @location(0) vec4<f32> {
    // (no deviation: one tap — a 2× downsample whose texel centre falls between four source texels,
    // which the linear sampler averages)
    if (params.sigma <= 0.0) {
        return textureSampleLevel(src, samp, in.uv, 0.0);
    }
    let s = params.sigma;
    let n = min(i32(ceil(s * 3.0)), 48);
    var sum = vec4<f32>(0.0);
    var wsum = 0.0;
    for (var k = -n; k <= n; k = k + 1) {
        let w = exp(-0.5 * f32(k * k) / (s * s));
        sum = sum + w * textureSampleLevel(src, samp, in.uv + params.step * f32(k), 0.0);
        wsum = wsum + w;
    }
    return sum / wsum;
}
"#;

/// The pass that blurs, shared by the UI's effects, and a pool of uniform buffers: a frame may blur several
/// times (a frosted layer, a text's shadows), each pass with its own numbers, and a buffer written twice in a
/// frame would hand every pass the last of them.
pub(crate) struct Blur {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: Vec<wgpu::Buffer>,
    used: usize,
}

impl Blur {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("UI Blur"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("UI Blur Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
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
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("UI Blur"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("UI Blur"),
            layout: Some(&pl),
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
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("UI Blur"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        Self {
            pipeline,
            layout,
            sampler,
            params: Vec::new(),
            used: 0,
        }
    }

    /// A linear, edge-clamped sampler, for reading what was blurred.
    pub(crate) fn sampler(&self) -> &wgpu::Sampler {
        &self.sampler
    }

    /// A new frame: the uniform buffers may be written again.
    pub(crate) fn begin_frame(&mut self) {
        self.used = 0;
    }

    /// One pass: `src` blurred along `step` (a tap's offset in `src`'s UV) by `sigma` taps into `dst`, an
    /// `Rgba16Float` target cleared first; only inside `scissor` (`[x, y, w, h]` in `dst`'s pixels) if set.
    /// A `sigma` of 0 is one linear tap per pixel: into a target half the size, a 2 × 2 average.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn pass(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        src: &wgpu::TextureView,
        dst: &wgpu::TextureView,
        step: [f32; 2],
        sigma: f32,
        scissor: Option<[u32; 4]>,
    ) {
        self.record(
            device,
            queue,
            encoder,
            src,
            dst,
            step,
            sigma,
            scissor,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
    }

    /// [`pass`](Self::pass) into a `dst` that keeps what it holds outside `scissor`: several blurs, each in
    /// its own box, in one target (the texts' shadows, `crate::ui_shadow`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn pass_onto(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        src: &wgpu::TextureView,
        dst: &wgpu::TextureView,
        step: [f32; 2],
        sigma: f32,
        scissor: Option<[u32; 4]>,
    ) {
        self.record(
            device,
            queue,
            encoder,
            src,
            dst,
            step,
            sigma,
            scissor,
            wgpu::LoadOp::Load,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        src: &wgpu::TextureView,
        dst: &wgpu::TextureView,
        step: [f32; 2],
        sigma: f32,
        scissor: Option<[u32; 4]>,
        load: wgpu::LoadOp<wgpu::Color>,
    ) {
        if self.used == self.params.len() {
            self.params
                .push(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("UI Blur Params"),
                    size: 16,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
        }
        let params = &self.params[self.used];
        self.used += 1;
        let data: [f32; 4] = [step[0], step[1], sigma, 0.0];
        queue.write_buffer(params, 0, bytemuck::cast_slice(&data));
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("UI Blur"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(src),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("UI Blur"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: dst,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let Some([x, y, w, h]) = scissor {
            pass.set_scissor_rect(x, y, w, h);
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
}
