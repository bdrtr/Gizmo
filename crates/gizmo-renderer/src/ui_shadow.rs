//! A text's soft shadow (`components::TextShadow`, CSS's `text-shadow` and a text's `drop-shadow`).
//!
//! The shadow glyphs of one overlay layer that share a blur and a place in their texts' shadow lists (the
//! first shadow on top, as CSS stacks them) are drawn, in their colours, into an offscreen `Rgba16Float`
//! target — premultiplied and in the display encoding, as the overlay blends — blurred there
//! (`crate::ui_blur`) inside the box they cover, and laid onto the output under that layer's glyphs. A
//! shadow with no blur skips the blur and is still drawn this way, so every shadow is stacked alike.
//!
//! Every batch of the frame is made **before the overlay pass** ([`Shadows::prepare`]) and laid on inside it
//! ([`Shadows::composite`]), so the pass does not break for them. It broke around each batch until
//! 2026-12-05: on a tiled GPU every break writes the whole output out and reads it back, and a phone
//! (Adreno 618, Aevum 20 minutes into a match, the "+5" numbers over gatherers) spent ~2.7 ms of its frame
//! on them. Batches whose boxes keep clear of each other's blur share one canvas; one that would read
//! another's glyphs gets a canvas of its own.
//!
//! A shadow of a text that is clipped (`ClipContent`, a scrolled list) is cut with its glyphs before the blur,
//! so its blur can spill a few pixels past the clip where a page's would stop at it.

/// Lays the blurred shadow onto the output: un-premultiplied, decoded for an sRGB target.
const COMPOSITE: &str = r#"
@group(0) @binding(0) var src: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32(i32(i) / 2) * 4.0 - 1.0;
    let y = f32(i32(i) % 2) * 4.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn shadow(pos: vec4<f32>) -> vec4<f32> {
    let c = textureLoad(src, vec2<i32>(pos.xy), 0);
    if (c.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(c.rgb / c.a, min(c.a, 1.0));
}

// An output drawn in the display encoding (the overlay's twin view): as it is.
@fragment
fn fs_encoded(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return shadow(pos);
}

// An sRGB output, which encodes in hardware: decoded first.
@fragment
fn fs_srgb(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = shadow(pos);
    let lo = c.rgb / 12.92;
    let hi = pow((max(c.rgb, vec3<f32>(0.0)) + 0.055) / 1.055, vec3<f32>(2.4));
    return vec4<f32>(select(hi, lo, c.rgb <= vec3<f32>(0.04045)), c.a);
}
"#;

/// One batch of shadow glyphs: their instances in the text buffer, the blur (CSS's radius, in pixels) and
/// the window-pixel box `[x0, y0, x1, y1]` the glyphs cover before it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShadowRun {
    pub(crate) range: std::ops::Range<u32>,
    pub(crate) blur: f32,
    pub(crate) bbox: [f32; 4],
}

/// A batch made ready for the overlay: its layer, the canvas holding it and the box it is laid on in.
struct Prepared {
    layer: i32,
    canvas: usize,
    scissor: [u32; 4],
}

/// The offscreen targets and the composite pass.
pub(crate) struct Shadows {
    shader: wgpu::ShaderModule,
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    composite: std::collections::HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    size: [u32; 2],
    /// The canvases batches are drawn and blurred in, as many as the frame needed (most need one).
    canvases: Vec<(wgpu::Texture, wgpu::TextureView)>,
    /// The blur's halfway target, shared.
    spare: Option<(wgpu::Texture, wgpu::TextureView)>,
    /// This frame's batches, in the order they are laid on, and each canvas's bind group.
    prepared: Vec<Prepared>,
    groups: Vec<wgpu::BindGroup>,
    format: Option<wgpu::TextureFormat>,
}

impl Shadows {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("Text Shadow Composite"), source: wgpu::ShaderSource::Wgsl(COMPOSITE.into()) });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Text Shadow Composite"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("Text Shadow Composite"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        Self {
            shader,
            layout,
            pipeline_layout,
            composite: std::collections::HashMap::new(),
            size: [0, 0],
            canvases: Vec::new(),
            spare: None,
            prepared: Vec::new(),
            groups: Vec::new(),
            format: None,
        }
    }

    fn target(device: &wgpu::Device, size: [u32; 2], label: &str) -> (wgpu::Texture, wgpu::TextureView) {
        let t = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: size[0].max(1), height: size[1].max(1), depth_or_array_layers: 1 },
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

    /// Draws and blurs every batch of `runs` (layer, batch — in the order they are laid on) for an output of
    /// `size` pixels in `format`, ready for [`composite`](Self::composite). `glyphs` draws a batch's glyphs
    /// (its instance range) into the pass it is given.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        blur: &mut crate::ui_blur::Blur,
        runs: &[(i32, ShadowRun)],
        size: [u32; 2],
        format: wgpu::TextureFormat,
        mut glyphs: impl FnMut(&mut wgpu::RenderPass<'_>, std::ops::Range<u32>),
    ) {
        self.prepared.clear();
        self.groups.clear();
        if runs.is_empty() {
            return;
        }
        if self.size != size {
            self.canvases.clear();
            self.spare = None;
            self.size = size;
        }
        let [w, h] = size;
        // Each batch's box on the output, and the canvas it goes in: the first whose batches keep clear of
        // it. CSS's blur radius is twice the Gaussian's deviation; the blur reaches three deviations, and a
        // batch's blur reads that far past its box — so boxes grown by twice the reach do not meet.
        let mut taken: Vec<Vec<[f32; 4]>> = Vec::new();
        let mut placed: Vec<(usize, &ShadowRun, [u32; 4], f32)> = Vec::new();
        for (layer, run) in runs {
            let sigma = run.blur * 0.5;
            let reach = (sigma * 3.0).ceil() + 1.0;
            let x0 = (run.bbox[0] - reach).floor().clamp(0.0, w as f32) as u32;
            let y0 = (run.bbox[1] - reach).floor().clamp(0.0, h as f32) as u32;
            let x1 = (run.bbox[2] + reach).ceil().clamp(0.0, w as f32) as u32;
            let y1 = (run.bbox[3] + reach).ceil().clamp(0.0, h as f32) as u32;
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let pad = 2.0 * reach;
            let room = [run.bbox[0] - pad, run.bbox[1] - pad, run.bbox[2] + pad, run.bbox[3] + pad];
            let apart = |b: &[f32; 4]| room[2] <= b[0] || b[2] <= room[0] || room[3] <= b[1] || b[3] <= room[1];
            let canvas = match taken.iter().position(|boxes| boxes.iter().all(apart)) {
                Some(c) => c,
                None => {
                    taken.push(Vec::new());
                    taken.len() - 1
                }
            };
            taken[canvas].push(room);
            self.prepared.push(Prepared { layer: *layer, canvas, scissor: [x0, y0, x1 - x0, y1 - y0] });
            placed.push((canvas, run, [x0, y0, x1 - x0, y1 - y0], sigma));
        }
        while self.canvases.len() < taken.len() {
            self.canvases.push(Self::target(device, size, "Text Shadow Canvas"));
        }
        let spare = self.spare.get_or_insert_with(|| Self::target(device, size, "Text Shadow Spare"));
        for (c, (_, canvas)) in self.canvases.iter().enumerate().take(taken.len()) {
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Text Shadow Glyphs"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: canvas,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                for (_, run, _, _) in placed.iter().filter(|p| p.0 == c) {
                    glyphs(&mut pass, run.range.clone());
                }
            }
            // Blurred in place, each batch inside its own box: across into the spare, then down back into
            // the canvas over what the box held, the other batches' boxes left as they are.
            for &(_, _, scissor, sigma) in placed.iter().filter(|p| p.0 == c) {
                if sigma > 0.25 {
                    // At most 48 taps a side: past a deviation of 16 pixels the taps spread out (the sampler's
                    // filter fills between them).
                    let stride = (sigma / 16.0).ceil().max(1.0);
                    let s = sigma / stride;
                    blur.pass(device, queue, encoder, canvas, &spare.1, [stride / w as f32, 0.0], s, Some(scissor));
                    blur.pass_onto(device, queue, encoder, &spare.1, canvas, [0.0, stride / h as f32], s, Some(scissor));
                }
            }
            self.groups.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Text Shadow Composite"),
                layout: &self.layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(canvas) }],
            }));
        }
        self.composite.entry(format).or_insert_with(|| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Text Shadow Composite"),
                layout: Some(&self.pipeline_layout),
                vertex: wgpu::VertexState { module: &self.shader, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some(if format.is_srgb() { "fs_srgb" } else { "fs_encoded" }),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        });
        self.format = Some(format);
    }

    /// Lays `layer`'s batches, made by [`prepare`](Self::prepare), onto the overlay `pass` — under the layer's
    /// glyphs. The pass's scissor is the whole output again afterwards.
    pub(crate) fn composite(&self, pass: &mut wgpu::RenderPass<'_>, layer: i32) {
        let Some(pipeline) = self.format.and_then(|f| self.composite.get(&f)) else { return };
        let mut any = false;
        for p in self.prepared.iter().filter(|p| p.layer == layer) {
            let [x, y, w, h] = p.scissor;
            pass.set_scissor_rect(x, y, w, h);
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.groups[p.canvas], &[]);
            pass.draw(0..3, 0..1);
            any = true;
        }
        if any {
            pass.set_scissor_rect(0, 0, self.size[0].max(1), self.size[1].max(1));
        }
    }
}
