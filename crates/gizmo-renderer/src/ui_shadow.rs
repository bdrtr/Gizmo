//! A text's soft shadow (`components::TextShadow`, CSS's `text-shadow` and a text's `drop-shadow`).
//!
//! The shadow glyphs of one overlay layer that share a blur and a place in their texts' shadow lists (the
//! first shadow on top, as CSS stacks them) and stand near each other ([`batches_of`]) are drawn, in their colours, into an offscreen `Rgba16Float`
//! target — premultiplied and in the display encoding, as the overlay blends — blurred there
//! (`crate::ui_blur`) inside the box they cover, and laid onto the output under that layer's glyphs. A
//! shadow with no blur skips the blur and is still drawn this way, so every shadow is stacked alike.
//!
//! Every batch of the frame is made **before the overlay pass** ([`Shadows::prepare`]) and laid on inside it
//! ([`Shadows::composite`]), so the pass does not break for them. It broke around each batch until
//! 2026-12-05: on a tiled GPU every break writes the whole output out and reads it back, and a phone
//! (Adreno 618, Aevum 20 minutes into a match, the "+5" numbers over gatherers) spent ~2.7 ms of its frame
//! on them.
//!
//! And each batch is made in **a box of its own size**, packed in rows into one atlas: the box its glyphs
//! and their blur cover, with room around it for the blur to read nothing but its own. Each batch had a
//! canvas the size of the output, cleared, drawn and blurred whole, for a "+5" a few dozen pixels across.
//! The glyphs are drawn there moved by whole pixels (`text.wgsl`'s `Canvas`), so a shadow is the pixels it
//! was — but at the edge of the output, past which the blur now reads nothing where it read the edge's
//! pixels again.
//!
//! A small blur (a deviation up to [`IN_PLACE_SIGMA`]: CSS's radius up to 8 px) is made **as the batch is laid
//! on**, in both directions at once, and has no pass at all: each pass of the separable blur cost a phone
//! (Adreno 618) about a third of a millisecond however small its box, and Aevum's "+5" numbers, two shadows
//! each, made four (2026-12-05: with the blur's passes left out the frame waited on the GPU 1.1 ms, not 4.5).
//! A larger blur, whose taps squared would cost more than the passes, keeps them; and so does a small one over
//! a large box ([`blurs_in_place`]): a hint across the screen's foot is a box of tens of thousands of pixels,
//! and at 361 taps each it and a title took 0.3 ms of a 1920 × 1080 frame on a laptop's RTX 3050 (2026-12-29).
//!
//! A shadow of a text that is clipped (`ClipContent`, a scrolled list) is cut with its glyphs before the blur,
//! so its blur can spill a few pixels past the clip where a page's would stop at it.

/// Lays the blurred shadow onto the output: un-premultiplied, decoded for an sRGB target.
const COMPOSITE: &str = r#"
@group(0) @binding(0) var src: texture_2d<f32>;
// Where the batch is in the atlas (an output pixel minus `shift`), and the Gaussian's deviation in pixels when
// the blur is made here, as it is laid on (0: made before, or none).
struct Batch {
    shift: vec2<i32>,
    sigma: f32,
    pad: f32,
};
@group(0) @binding(1) var<uniform> batch: Batch;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32(i32(i) / 2) * 4.0 - 1.0;
    let y = f32(i32(i) % 2) * 4.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

// The blur in both directions at once: the separable passes' weights, each tap's the product of its row's and
// its column's — what the two passes give, without a pass of their own.
fn blurred(p: vec2<i32>, s: f32) -> vec4<f32> {
    let n = min(i32(ceil(s * 3.0)), 12);
    var w: array<f32, 13>;
    for (var k = 0; k <= n; k = k + 1) {
        w[k] = exp(-0.5 * f32(k * k) / (s * s));
    }
    var sum = vec4<f32>(0.0);
    var wsum = 0.0;
    for (var j = -n; j <= n; j = j + 1) {
        for (var k = -n; k <= n; k = k + 1) {
            let wk = w[abs(j)] * w[abs(k)];
            sum = sum + wk * textureLoad(src, p + vec2<i32>(k, j), 0);
            wsum = wsum + wk;
        }
    }
    return sum / wsum;
}

fn shadow(pos: vec4<f32>) -> vec4<f32> {
    let p = vec2<i32>(pos.xy) - batch.shift;
    var c: vec4<f32>;
    if (batch.sigma > 0.0) {
        c = blurred(p, batch.sigma);
    } else {
        c = textureLoad(src, p, 0);
    }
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

/// Empty pixels a batch may take in rather than be two: about what a batch costs of its own.
const SLACK: f32 = 128.0 * 128.0;

/// How far past its glyphs a batch of CSS's radius `blur` is laid on, pixels: three deviations, and one more.
fn reach_of(blur: f32) -> f32 {
    (blur * 0.5 * 3.0).ceil() + 1.0
}

/// Which batch each of `boxes` (window pixels, `[x0, y0, x1, y1]`, of one layer, rank and blur) goes in:
/// numbers from 0 up. Glyphs share one when their shadows could touch, or when the box around both takes in
/// little that is empty. A title at the top of the screen and a hint at its foot were one batch until
/// 2026-12-27, blurred over all the screen between them: 1.6 ms of a 1920 × 1080 frame for two short lines.
pub(crate) fn batches_of(boxes: &[[f32; 4]], blur: f32) -> Vec<usize> {
    let reach = reach_of(blur);
    let around = |a: &[f32; 4], b: &[f32; 4]| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    };
    let area = |b: &[f32; 4]| (b[2] - b[0] + 2.0 * reach) * (b[3] - b[1] + 2.0 * reach);
    let together = |a: &[f32; 4], b: &[f32; 4]| {
        let gap = (a[0].max(b[0]) - a[2].min(b[2])).max(a[1].max(b[1]) - a[3].min(b[3]));
        gap <= 2.0 * reach || area(&around(a, b)) <= area(a) + area(b) + SLACK
    };
    // The batches so far: the box, and `None` once taken into another; `into` says which.
    let mut found: Vec<Option<[f32; 4]>> = Vec::new();
    let mut into: Vec<usize> = Vec::new();
    let mut of: Vec<usize> = Vec::with_capacity(boxes.len());
    for b in boxes {
        // (The next glyph is nearly always the last one's neighbour.)
        let near = of.last().map(|&k: &usize| {
            let mut k = k;
            while into[k] != k {
                k = into[k];
            }
            k
        });
        let mut at = match near {
            Some(k) if found[k].is_some_and(|f| together(&f, b)) => k,
            _ => {
                found.push(Some(*b));
                into.push(found.len() - 1);
                found.len() - 1
            }
        };
        let mut grown = around(&found[at].expect("a live batch"), b);
        if found[at] != Some(grown) || near != Some(at) {
            // Grown, it may have come up to others: they are one.
            while let Some(k) = (0..found.len())
                .find(|&k| k != at && found[k].is_some_and(|f| together(&f, &grown)))
            {
                let (keep, gone) = (k.min(at), k.max(at));
                grown = around(&grown, &found[k].expect("found so"));
                found[gone] = None;
                into[gone] = keep;
                at = keep;
            }
            found[at] = Some(grown);
        }
        of.push(at);
    }
    // Numbered from 0 with none left out, in the order they were begun.
    let mut number = vec![0; found.len()];
    let mut next = 0;
    for (k, f) in found.iter().enumerate() {
        if f.is_some() {
            number[k] = next;
            next += 1;
        }
    }
    of.into_iter()
        .map(|mut k| {
            while into[k] != k {
                k = into[k];
            }
            number[k]
        })
        .collect()
}

/// The largest deviation, in pixels, blurred as a batch is laid on rather than in passes of its own: at most 25
/// × 25 taps a pixel of a box a few dozen pixels across, against two passes.
pub(crate) const IN_PLACE_SIGMA: f32 = 4.0;

/// The most taps a batch's blur may take in all to be made as the batch is laid on: about what the two passes
/// of the separable blur cost of their own, on a phone and on a desktop alike.
const IN_PLACE_TAPS: u64 = 2 << 20;

/// Whether a blur of this deviation over a box of `size` pixels is made as the batch is laid on, rather than in
/// passes of its own.
fn blurs_in_place(sigma: f32, size: [u32; 2]) -> bool {
    // (`blurred`'s taps: so many each way, squared)
    let across = 2 * ((sigma * 3.0).ceil() as u64).min(12) + 1;
    sigma <= IN_PLACE_SIGMA
        && u64::from(size[0]) * u64::from(size[1]) * across * across <= IN_PLACE_TAPS
}

/// A batch made ready for the overlay: its layer, the box it is laid on in (output pixels) and its slot.
struct Prepared {
    layer: i32,
    scissor: [u32; 4],
    slot: usize,
}

/// A batch's numbers, one buffer each, written for the frame: its place for the glyphs (`text.wgsl`'s
/// `Canvas`) and the composite's `Batch` (its shift, and the blur made there).
struct Slot {
    canvas: wgpu::Buffer,
    batch: wgpu::Buffer,
}

/// The atlas, its blur's halfway target, and the composite pass.
pub(crate) struct Shadows {
    shader: wgpu::ShaderModule,
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    composite: std::collections::HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    /// The atlas and the spare, the same size; grown when a frame needs more, never shrunk.
    targets: Option<[(wgpu::Texture, wgpu::TextureView); 2]>,
    slots: Vec<Slot>,
    /// This frame's batches, in the order they are laid on, each with its composite group.
    prepared: Vec<Prepared>,
    groups: Vec<wgpu::BindGroup>,
    format: Option<wgpu::TextureFormat>,
    output: [u32; 2],
}

impl Shadows {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Text Shadow Composite"),
            source: wgpu::ShaderSource::Wgsl(COMPOSITE.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Text Shadow Composite"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(16),
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Text Shadow Composite"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        Self {
            shader,
            layout,
            pipeline_layout,
            composite: std::collections::HashMap::new(),
            targets: None,
            slots: Vec::new(),
            prepared: Vec::new(),
            groups: Vec::new(),
            format: None,
            output: [0, 0],
        }
    }

    fn target(
        device: &wgpu::Device,
        size: [u32; 2],
        label: &str,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let t = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size[0].max(1),
                height: size[1].max(1),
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

    /// Draws and blurs every batch of `runs` (layer, batch — in the order they are laid on) for an output of
    /// `size` pixels in `format`, ready for [`composite`](Self::composite): each in its place in the atlas,
    /// its glyphs drawn by `text` there.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        blur: &mut crate::ui_blur::Blur,
        text: &crate::text::TextRenderer,
        globals: &wgpu::BindGroup,
        size: [u32; 2],
        format: wgpu::TextureFormat,
    ) {
        self.prepared.clear();
        self.groups.clear();
        self.output = size;
        let runs = text.all_shadow_runs();
        if runs.is_empty() {
            return;
        }
        let [w, h] = [size[0] as f32, size[1] as f32];
        // Each batch's boxes, output pixels: `inner` what its blur reaches (CSS's blur radius is twice the
        // Gaussian's deviation, which reaches three deviations) and is laid on, `outer` as far as that blur
        // reads, both cut to the output; and its room in the atlas, `outer` with the reach again around it
        // (where `outer` was cut, the blur reads past it).
        struct Batch<'a> {
            layer: i32,
            run: &'a ShadowRun,
            sigma: f32,
            inner: [u32; 4],
            outer: [u32; 4],
            pad: u32,
            at: [u32; 2],
        }
        impl Batch<'_> {
            fn in_place(&self) -> bool {
                let [x0, y0, x1, y1] = self.inner;
                blurs_in_place(self.sigma, [x1 - x0, y1 - y0])
            }
        }
        let cut = |b: [f32; 4]| -> [u32; 4] {
            [
                b[0].floor().clamp(0.0, w) as u32,
                b[1].floor().clamp(0.0, h) as u32,
                b[2].ceil().clamp(0.0, w) as u32,
                b[3].ceil().clamp(0.0, h) as u32,
            ]
        };
        let mut batches: Vec<Batch> = Vec::new();
        for (layer, run) in runs {
            let sigma = run.blur * 0.5;
            let reach = reach_of(run.blur);
            let grow = |r: f32| {
                [
                    run.bbox[0] - r,
                    run.bbox[1] - r,
                    run.bbox[2] + r,
                    run.bbox[3] + r,
                ]
            };
            let inner = cut(grow(reach));
            if inner[2] <= inner[0] || inner[3] <= inner[1] {
                continue;
            }
            batches.push(Batch {
                layer: *layer,
                run,
                sigma,
                inner,
                outer: cut(grow(2.0 * reach)),
                pad: reach as u32,
                at: [0, 0],
            });
        }
        if batches.is_empty() {
            return;
        }
        // Packed in rows, in order, as wide as the output (or the widest room).
        let room = |b: &Batch| {
            [
                b.outer[2] - b.outer[0] + 2 * b.pad,
                b.outer[3] - b.outer[1] + 2 * b.pad,
            ]
        };
        let width = batches
            .iter()
            .map(|b| room(b)[0])
            .max()
            .unwrap_or(1)
            .max(size[0].min(1024));
        let (mut x, mut y, mut row) = (0u32, 0u32, 0u32);
        for b in &mut batches {
            let [rw, rh] = room(b);
            if x + rw > width {
                (x, y, row) = (0, y + row, 0);
            }
            b.at = [x + b.pad, y + b.pad];
            x += rw;
            row = row.max(rh);
        }
        let needed = [width, y + row];
        let fits = self
            .targets
            .as_ref()
            .is_some_and(|t| t[0].0.width() >= needed[0] && t[0].0.height() >= needed[1]);
        if !fits {
            // (grown a little past the need, so a frame with one more batch does not make it again)
            let have = self
                .targets
                .as_ref()
                .map_or([0, 0], |t| [t[0].0.width(), t[0].0.height()]);
            let grown = [needed[0].max(have[0]), needed[1].div_ceil(64) * 64];
            let grown = [grown[0], grown[1].max(have[1])];
            self.targets = Some([
                Self::target(device, grown, "Text Shadow Atlas"),
                Self::target(device, grown, "Text Shadow Spare"),
            ]);
        }
        let targets = self.targets.as_ref().expect("made above");
        let (aw, ah) = (targets[0].0.width() as f32, targets[0].0.height() as f32);
        while self.slots.len() < batches.len() {
            let make = |label: &str, size: u64| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            };
            self.slots.push(Slot {
                canvas: make("Text Shadow Canvas", 32),
                batch: make("Text Shadow Batch", 16),
            });
        }
        // Each batch's place: an output pixel `p` is `p - shift` in the atlas.
        let mut canvases = Vec::with_capacity(batches.len());
        for (i, b) in batches.iter().enumerate() {
            let shift = [
                b.outer[0] as i32 - b.at[0] as i32,
                b.outer[1] as i32 - b.at[1] as i32,
            ];
            let (sx, sy) = (shift[0] as f32, shift[1] as f32);
            let canvas: [f32; 8] = [
                w / aw,
                h / ah,
                (w - 2.0 * sx) / aw - 1.0,
                1.0 - (h - 2.0 * sy) / ah,
                sx,
                sy,
                0.0,
                0.0,
            ];
            queue.write_buffer(&self.slots[i].canvas, 0, bytemuck::cast_slice(&canvas));
            let here = if b.sigma > 0.25 && b.in_place() {
                b.sigma
            } else {
                0.0
            };
            let mut batch = [0u8; 16];
            batch[0..4].copy_from_slice(&shift[0].to_le_bytes());
            batch[4..8].copy_from_slice(&shift[1].to_le_bytes());
            batch[8..12].copy_from_slice(&here.to_le_bytes());
            queue.write_buffer(&self.slots[i].batch, 0, &batch);
            canvases.push(text.shadow_canvas_group(device, &self.slots[i].canvas));
        }
        let (atlas, spare) = (&targets[0].1, &targets[1].1);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Text Shadow Glyphs"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: atlas,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            for (b, canvas) in batches.iter().zip(&canvases) {
                // (only its place: a glyph cut by the output's edge is cut here too)
                pass.set_scissor_rect(
                    b.at[0],
                    b.at[1],
                    b.outer[2] - b.outer[0],
                    b.outer[3] - b.outer[1],
                );
                text.render_shadow_glyphs(&mut pass, device, globals, canvas, b.run.range.clone());
            }
        }
        // A large blur in passes, each batch inside its box: across into the spare, then down back into the atlas
        // (a small one is made as it is laid on, `blurs_in_place`; one of no width is none).
        for b in &batches {
            let x0 = b.at[0] + (b.inner[0] - b.outer[0]);
            let y0 = b.at[1] + (b.inner[1] - b.outer[1]);
            let scissor = [x0, y0, b.inner[2] - b.inner[0], b.inner[3] - b.inner[1]];
            if b.sigma > 0.25 && !b.in_place() {
                // At most 48 taps a side: past a deviation of 16 pixels the taps spread out (the sampler's
                // filter fills between them).
                let stride = (b.sigma / 16.0).ceil().max(1.0);
                let s = b.sigma / stride;
                blur.pass(
                    device,
                    queue,
                    encoder,
                    atlas,
                    spare,
                    [stride / aw, 0.0],
                    s,
                    Some(scissor),
                );
                blur.pass_onto(
                    device,
                    queue,
                    encoder,
                    spare,
                    atlas,
                    [0.0, stride / ah],
                    s,
                    Some(scissor),
                );
            }
        }
        for (i, b) in batches.iter().enumerate() {
            self.groups
                .push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Text Shadow Composite"),
                    layout: &self.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(atlas),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: self.slots[i].batch.as_entire_binding(),
                        },
                    ],
                }));
            self.prepared.push(Prepared {
                layer: b.layer,
                scissor: [
                    b.inner[0],
                    b.inner[1],
                    b.inner[2] - b.inner[0],
                    b.inner[3] - b.inner[1],
                ],
                slot: i,
            });
        }
        self.composite.entry(format).or_insert_with(|| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Text Shadow Composite"),
                layout: Some(&self.pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some(if format.is_srgb() {
                        "fs_srgb"
                    } else {
                        "fs_encoded"
                    }),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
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
        let Some(pipeline) = self.format.and_then(|f| self.composite.get(&f)) else {
            return;
        };
        let mut any = false;
        for p in self.prepared.iter().filter(|p| p.layer == layer) {
            let [x, y, w, h] = p.scissor;
            pass.set_scissor_rect(x, y, w, h);
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.groups[p.slot], &[]);
            pass.draw(0..3, 0..1);
            any = true;
        }
        if any {
            pass.set_scissor_rect(0, 0, self.output[0].max(1), self.output[1].max(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{batches_of, blurs_in_place};

    /// **A small blur is made in place only over a small box**: the numbers over a gatherer's head are, a hint
    /// across the screen's foot with the same blur is not, and a large blur never is.
    #[test]
    fn a_small_blur_over_a_large_box_has_passes_of_its_own() {
        assert!(blurs_in_place(3.0, [60, 44]));
        assert!(!blurs_in_place(3.0, [600, 60]));
        assert!(!blurs_in_place(6.0, [60, 44]));
    }

    /// A line of `n` glyphs, 14 pixels apart, from `(x, y)`.
    fn line(x: f32, y: f32, n: usize) -> Vec<[f32; 4]> {
        (0..n)
            .map(|i| x + 14.0 * i as f32)
            .map(|x| [x, y, x + 12.0, y + 24.0])
            .collect()
    }

    /// **Texts far apart are blurred apart**: a title and a hint under it are two batches, each no larger
    /// than its text, and a line's own glyphs and the next line's stay one.
    #[test]
    fn texts_far_apart_are_batches_of_their_own() {
        let title = line(900.0, 300.0, 8);
        let hint = [line(700.0, 900.0, 30), line(700.0, 930.0, 20)].concat();
        let of = batches_of(&[title, hint].concat(), 6.0);
        assert!(of[..8].iter().all(|&k| k == 0), "{of:?}");
        assert!(of[8..].iter().all(|&k| k == 1), "{of:?}");
    }

    /// **Shadows that could touch are never in two batches**, whatever order their glyphs came in: laid on
    /// one over the other they would be darker than blurred together.
    #[test]
    fn shadows_that_touch_are_one_batch() {
        let (left, right) = (line(100.0, 500.0, 10), line(900.0, 500.0, 10));
        let bridge = line(240.0, 500.0, 47);
        assert_eq!(
            batches_of(&[left.clone(), right.clone()].concat(), 6.0)[19],
            1
        );
        let of = batches_of(&[left, right, bridge].concat(), 6.0);
        assert!(of.iter().all(|&k| k == 0), "{of:?}");

        // Strewn about, every pair within reach of each other shares a batch.
        let mut seed = 7u32;
        let mut roll = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % n
        };
        let strewn: Vec<[f32; 4]> = (0..300)
            .map(|_| [roll(1900) as f32, roll(1000) as f32])
            .map(|[x, y]| [x, y, x + 12.0, y + 24.0])
            .collect();
        for blur in [0.0, 6.0, 20.0] {
            let of = batches_of(&strewn, blur);
            let reach = 2.0 * super::reach_of(blur);
            for (i, a) in strewn.iter().enumerate() {
                for (k, b) in strewn.iter().enumerate() {
                    let gap =
                        (a[0].max(b[0]) - a[2].min(b[2])).max(a[1].max(b[1]) - a[3].min(b[3]));
                    assert!(
                        gap > reach || of[i] == of[k],
                        "{a:?} and {b:?}, blur {blur}"
                    );
                }
            }
        }
    }
}
