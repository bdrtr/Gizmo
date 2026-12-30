//! Lines round what is drawn, as an illustrator inks a figure (`Renderer::outline`).
//!
//! An edge is where one surface ends in front of another, or of nothing: where the depth on screen jumps
//! by more than [`Outline::step`]. The line is drawn on what is behind, right beside the edge, so a thin
//! thing keeps its width, and it lies there in the scene's light: what blends in front of it — glass, a
//! see-through surface — covers it as much as it covers the rest, the fog takes it as far as its surface,
//! and the temporal anti-aliasing smooths it with everything else.
//!
//! Round the lit, opaque surfaces, and round what blends but shows its nearest layer alone
//! ([`Material::single_layer`](crate::components::Material::single_layer)), whose outline goes over what
//! is seen through it. What is unlit — a label, a line, a marker — has none. The surfaces are told apart
//! by the G-buffer; on the forward-only path, which has none, by the depth as the lit ones left it, kept
//! before the unlit ones are drawn ([`Renderer::keep_lit_depth_for_outline`](crate::Renderer::keep_lit_depth_for_outline)).

use wgpu::util::DeviceExt;

/// The widest a line is drawn, pixels: what a pixel looks at grows as the square of it.
pub const MAX_OUTLINE_WIDTH: f32 = 16.0;

/// Lines round what is drawn. See the [module](self).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outline {
    /// Their colour, linear RGB, before the camera's exposure; black by default.
    pub color: [f32; 3],
    /// How much they cover what is under them, 0..=1.
    pub opacity: f32,
    /// How wide they are, in the frame's pixels, up to [`MAX_OUTLINE_WIDTH`].
    pub width: f32,
    /// How much nearer than what is behind it a surface has to end to have a line there, metres.
    pub step: f32,
}

impl Default for Outline {
    fn default() -> Self {
        Self::new(1.0, 0.1)
    }
}

impl Outline {
    /// Black lines `width` pixels wide, where the depth jumps by more than `step` metres.
    pub fn new(width: f32, step: f32) -> Self {
        Self {
            color: [0.0; 3],
            opacity: 1.0,
            width,
            step,
        }
    }

    /// The same in `color`, linear RGB.
    #[must_use]
    pub fn with_color(mut self, color: [f32; 3]) -> Self {
        self.color = color;
        self
    }

    /// The same, covering `opacity` of what is under them.
    #[must_use]
    pub fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    /// Whether it draws anything.
    fn is_drawn(&self) -> bool {
        self.width > 0.0 && self.opacity > 0.0
    }
}

/// The uniform `outline.wgsl` reads (`OutlineParams`).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct OutlineParams {
    color: [f32; 4],
    shape: [f32; 4],
}

impl OutlineParams {
    fn new(outline: &Outline, lit_kept: bool) -> Self {
        let [r, g, b] = outline.color;
        Self {
            color: [r, g, b, outline.opacity.clamp(0.0, 1.0)],
            shape: [
                outline.width.clamp(0.0, MAX_OUTLINE_WIDTH),
                outline.step.max(0.0),
                f32::from(u8::from(lit_kept)),
                0.0,
            ],
        }
    }
}

/// What the lines are round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outlined {
    /// The opaque, lit surfaces: recorded before anything that blends.
    Surfaces,
    /// What blends and shows its nearest layer alone: recorded once it is drawn, and told from what was
    /// there before by the depth [`Renderer::keep_depth_for_outline`](crate::Renderer::keep_depth_for_outline)
    /// kept.
    Layers,
}

/// The pipelines and what they read. Built the first frame there are lines.
pub struct OutlineState {
    surfaces: wgpu::RenderPipeline,
    layers: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    /// The depth before what blends was drawn; a single texel until it is first kept.
    before: wgpu::TextureView,
    /// The forward-only path's depth before what is unlit was drawn, as `before`, and whether this view kept
    /// one: a view with nothing unlit in it has no need to.
    lit: Option<wgpu::TextureView>,
    lit_kept: bool,
}

impl OutlineState {
    fn new(
        device: &wgpu::Device,
        global_layout: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
    ) -> Self {
        let shader = crate::pipeline::path_shader(
            device,
            "outline.wgsl",
            include_str!("shaders/outline.wgsl"),
            "Outline Shader",
            &[(
                "LIT_DEPTH",
                naga_oil::compose::ShaderDefValue::Bool(cfg!(gizmo_forward_only)),
            )],
        );
        let texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                multisampled: false,
                view_dimension: wgpu::TextureViewDimension::D2,
                sample_type,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("outline_layout"),
            entries: &[
                texture(0, wgpu::TextureSampleType::Depth),
                texture(
                    1,
                    if cfg!(gizmo_forward_only) {
                        wgpu::TextureSampleType::Depth
                    } else {
                        wgpu::TextureSampleType::Float { filterable: false }
                    },
                ),
                texture(2, wgpu::TextureSampleType::Depth),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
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
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("outline_pipeline_layout"),
            bind_group_layouts: &[Some(global_layout), Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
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
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        // The alpha is the fog of war's weight, which a line leaves alone.
                        write_mask: wgpu::ColorWrites::COLOR,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            surfaces: pipeline("fs_surfaces"),
            layers: pipeline("fs_layers"),
            params: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("outline_params"),
                contents: bytemuck::bytes_of(&OutlineParams::new(&Outline::default(), false)),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            }),
            before: depth_like(device, 1, 1),
            lit: cfg!(gizmo_forward_only).then(|| depth_like(device, 1, 1)),
            lit_kept: false,
            layout,
        }
    }
}

/// A depth texture the frame's is copied into.
fn depth_like(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("outline_depth_before"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    texture.create_view(&Default::default())
}

/// Copies the frame's depth into `kept`, made again at its size when that is another.
fn copy_depth(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    depth: &wgpu::TextureView,
    kept: &mut wgpu::TextureView,
) {
    let size = depth.texture().size();
    if kept.texture().size() != size {
        *kept = depth_like(device, size.width, size.height);
    }
    encoder.copy_texture_to_texture(
        depth.texture().as_image_copy(),
        kept.texture().as_image_copy(),
        size,
    );
}

impl crate::Renderer {
    /// Whether this frame has lines round what is drawn ([`Self::outline`]): they are asked for, and there
    /// is a G-buffer to tell the surfaces by, or the forward-only path's kept depth.
    pub fn draws_outlines(&self) -> bool {
        (cfg!(gizmo_forward_only) || self.deferred.is_some())
            && self.outline.is_some_and(|o| o.is_drawn())
    }

    /// On the forward-only path, once the view's lit surfaces are drawn: keeps the depth as they left it when
    /// something unlit is to be drawn after them (`unlit`), so that no line is drawn round that. Without it
    /// every depth is a lit surface's. Nothing while there are no lines.
    pub fn keep_lit_depth_for_outline(&mut self, encoder: &mut wgpu::CommandEncoder, unlit: bool) {
        if !self.draws_outlines() {
            return;
        }
        self.ready_outlines();
        let Some(state) = self.outlines.as_mut() else {
            return;
        };
        state.lit_kept = unlit && state.lit.is_some();
        let Some(lit) = state.lit.as_mut().filter(|_| unlit) else {
            return;
        };
        copy_depth(&self.device, encoder, &self.depth_texture_view, lit);
    }

    /// Keeps the frame's depth as it is, for the lines round what is drawn after
    /// ([`Outlined::Layers`]). Nothing while there are no lines.
    pub fn keep_depth_for_outline(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if !self.draws_outlines() {
            return;
        }
        self.ready_outlines();
        let Some(state) = self.outlines.as_mut() else {
            return;
        };
        copy_depth(
            &self.device,
            encoder,
            &self.depth_texture_view,
            &mut state.before,
        );
    }

    /// Draws the lines round `what` into the HDR target, as [`Self::outline`] says; nothing while it is
    /// `None`. The depth buffer holds the frame so far.
    pub fn record_outline(&mut self, encoder: &mut wgpu::CommandEncoder, what: Outlined) {
        let Some(outline) = self.outline.filter(|_| self.draws_outlines()) else {
            return;
        };
        self.ready_outlines();
        let Some(state) = self.outlines.as_ref() else {
            return;
        };
        let gbuffer = self.deferred.as_ref().map(|d| &d.world_position_view);
        let Some(told_by) = state.lit.as_ref().or(gbuffer) else {
            return;
        };
        self.queue.write_buffer(
            &state.params,
            0,
            bytemuck::bytes_of(&OutlineParams::new(&outline, state.lit_kept)),
        );
        let texture = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("outline"),
            layout: &state.layout,
            entries: &[
                texture(0, &self.depth_texture_view),
                texture(1, told_by),
                texture(2, &state.before),
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: state.params.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Outline Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.post.hdr_texture_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(match what {
            Outlined::Surfaces => &state.surfaces,
            Outlined::Layers => &state.layers,
        });
        pass.set_bind_group(0, self.scene.view_bind_group(), &[]);
        pass.set_bind_group(1, &group, &[]);
        pass.draw(0..3, 0..1);
    }

    fn ready_outlines(&mut self) {
        if self.outlines.is_none() {
            self.outlines = Some(OutlineState::new(
                &self.device,
                &self.scene.global_bind_group_layout,
                self.post.hdr_texture.format(),
            ));
        }
    }
}
