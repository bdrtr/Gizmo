//! The UI's frosted glass: what is behind a box that asks for it (`gizmo_ui::BackdropBlur`, CSS's
//! `backdrop-filter: blur(…)`), blurred, under the box's own fill.
//!
//! Right before the first frosted box of each overlay layer, what is on the output so far — the scene, the
//! layers already drawn and the backgrounds before it in its layer, as a page's `backdrop-filter` sees
//! everything painted before the element — is
//! copied out and blurred — a separable Gaussian at half resolution, its standard deviation the largest
//! asked for this frame, in output pixels as CSS's is — and that layer's frosted boxes sample it where
//! they stand. An output that cannot be copied from (no `COPY_SRC`) gets no blur: its boxes are drawn as
//! plain ones.

/// The blur pass's shader: one direction per pass, weights worked out per pixel from `sigma`.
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
    let s = max(params.sigma, 0.001);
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

/// The copy of the frame, the two half-resolution blur targets, and the pass that blurs.
pub(crate) struct Backdrop {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: [wgpu::Buffer; 2],
    /// `(full size, format)` of the targets below, rebuilt when the output's differ.
    key: Option<([u32; 2], wgpu::TextureFormat)>,
    copy: Option<(wgpu::Texture, wgpu::TextureView)>,
    half: Option<[(wgpu::Texture, wgpu::TextureView); 2]>,
}

impl Backdrop {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("Backdrop Blur"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Backdrop Blur Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
                wgpu::BindGroupLayoutEntry { binding: 2, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("Backdrop Blur"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Backdrop Blur"),
            layout: Some(&pl),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: wgpu::TextureFormat::Rgba16Float, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Backdrop"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let buffer = || device.create_buffer(&wgpu::BufferDescriptor { label: Some("Backdrop Blur Params"), size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        Self { pipeline, layout, sampler, params: [buffer(), buffer()], key: None, copy: None, half: None }
    }

    /// The sampler the overlay reads the blurred backdrop with.
    pub(crate) fn sampler(&self) -> &wgpu::Sampler {
        &self.sampler
    }

    /// The blurred frame [`record`](Self::record) last made.
    pub(crate) fn blurred(&self) -> Option<&wgpu::TextureView> {
        self.half.as_ref().map(|h| &h[1].1)
    }

    /// Copies `output` and blurs it by `sigma` output pixels ([`blurred`](Self::blurred)). False when the
    /// output cannot be copied from.
    pub(crate) fn record(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, output: &wgpu::Texture, sigma: f32) -> bool {
        if !output.usage().contains(wgpu::TextureUsages::COPY_SRC) || output.dimension() != wgpu::TextureDimension::D2 {
            return false;
        }
        let size = [output.width(), output.height()];
        let key = (size, output.format());
        if self.key != Some(key) {
            let make = |w: u32, h: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages, label: &str| {
                let t = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                });
                let v = t.create_view(&wgpu::TextureViewDescriptor::default());
                (t, v)
            };
            self.copy = Some(make(size[0], size[1], output.format(), wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING, "Backdrop Copy"));
            let (hw, hh) = (size[0].div_ceil(2), size[1].div_ceil(2));
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
            self.half = Some([make(hw, hh, wgpu::TextureFormat::Rgba16Float, usage, "Backdrop Blur A"), make(hw, hh, wgpu::TextureFormat::Rgba16Float, usage, "Backdrop Blur B")]);
            self.key = Some(key);
        }
        let (Some(copy), Some(half)) = (self.copy.as_ref(), self.half.as_ref()) else { return false };
        encoder.copy_texture_to_texture(
            output.as_image_copy(),
            copy.0.as_image_copy(),
            wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        );
        // Across the full-size copy into A (a half-size target: the filter averages pairs), then down A into B;
        // the deviation in each pass's own texels.
        let hh = half[0].0.height() as f32;
        let passes = [(&copy.1, &half[0].1, [1.0 / size[0] as f32, 0.0], sigma), (&half[0].1, &half[1].1, [0.0, 1.0 / hh], sigma * 0.5)];
        for (i, (src, dst, step, s)) in passes.into_iter().enumerate() {
            let data: [f32; 4] = [step[0], step[1], s, 0.0];
            queue.write_buffer(&self.params[i], 0, bytemuck::cast_slice(&data));
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Backdrop Blur"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(src) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                    wgpu::BindGroupEntry { binding: 2, resource: self.params[i].as_entire_binding() },
                ],
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Backdrop Blur"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: dst,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        true
    }
}
