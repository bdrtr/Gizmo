//! [`MeshPipeline`] — a pipeline for meshes, whichever of the two vertex layouts they are in.

#[cfg(not(gizmo_forward_only))]
use crate::gpu_types::CompactVertex;
use crate::gpu_types::GpuVertex;

/// A pipeline that draws meshes: those whose vertices are [`GpuVertex`]s, and where the
/// [shaders read them](super::READS_COMPACT) those whose are
/// [`CompactVertex`](crate::gpu_types::CompactVertex)s
/// ([`MeshData::compact`](crate::components::MeshData::compact)).
///
/// The layout is part of a wgpu pipeline, so these are two. They are told apart here and nowhere
/// else: a pass names a `MeshPipeline` and a mesh, and the plan it draws through asks for the one of the
/// mesh's layout. The second is made the first time a compact mesh is drawn, since making one is slow on
/// some drivers and most programs have no such mesh.
///
/// On the forward-only path, which has no second, the first is made when it is first drawn: a phone's driver takes
/// about a second for each of the lit ones, there are over twenty, and a scene draws two or three of them.
///
/// One made elsewhere, with `wgpu` alone ([`From`]), draws only the first kind.
pub struct MeshPipeline {
    full: Full,
    #[cfg(not(gizmo_forward_only))]
    compact: Option<Described>,
}

/// The pipeline for [`GpuVertex`]s.
enum Full {
    Made(wgpu::RenderPipeline),
    #[cfg(gizmo_forward_only)]
    Described(Box<Described>),
}

impl MeshPipeline {
    /// `described`, for either layout. Its vertex buffers are this one's to say, and are left empty; its
    /// shaders are given no constants, which the second pipeline would not have.
    pub(crate) fn new(
        device: &wgpu::Device,
        described: &wgpu::RenderPipelineDescriptor<'_>,
    ) -> Self {
        debug_assert!(described.vertex.buffers.is_empty());
        #[cfg(gizmo_forward_only)]
        {
            let _ = device;
            Self {
                full: Full::Described(Box::new(Described::new(described, ""))),
            }
        }
        #[cfg(not(gizmo_forward_only))]
        {
            let mut full = described.clone();
            let buffers = [Some(GpuVertex::desc())];
            full.vertex.buffers = &buffers;
            Self {
                full: Full::Made(device.create_render_pipeline(&full)),
                compact: Some(Described::new(described, " (compact)")),
            }
        }
    }

    /// The pipeline for a mesh whose vertices are `compact` or not
    /// ([`Mesh::compact`](crate::components::Mesh::compact)), which need `device` the first time. `None`
    /// when this pipeline [draws no such mesh](Self::draws).
    #[must_use]
    pub fn for_mesh(&self, device: &wgpu::Device, compact: bool) -> Option<&wgpu::RenderPipeline> {
        if !compact {
            return Some(match &self.full {
                Full::Made(pipeline) => pipeline,
                #[cfg(gizmo_forward_only)]
                Full::Described(later) => later.pipeline(device, &[Some(GpuVertex::desc())]),
            });
        }
        #[cfg(not(gizmo_forward_only))]
        return (self.compact.as_ref())
            .map(|c| c.pipeline(device, &CompactVertex::desc().map(Some)));
        #[cfg(gizmo_forward_only)]
        {
            None
        }
    }

    /// Whether it can draw a mesh whose vertices are `compact` or not.
    #[must_use]
    pub fn draws(&self, compact: bool) -> bool {
        #[cfg(not(gizmo_forward_only))]
        return !compact || self.compact.is_some();
        #[cfg(gizmo_forward_only)]
        return !compact;
    }
}

/// A pipeline of the caller's own, whose vertex buffer is [`GpuVertex::desc`] — or that reads none, as
/// an impostor's (`DeferredState::gbuffer_impostor_pipelines`).
impl From<wgpu::RenderPipeline> for MeshPipeline {
    fn from(full: wgpu::RenderPipeline) -> Self {
        Self {
            full: Full::Made(full),
            #[cfg(not(gizmo_forward_only))]
            compact: None,
        }
    }
}

/// A pipeline not made yet: what it is made of, until it is asked for.
struct Described {
    made: std::sync::OnceLock<wgpu::RenderPipeline>,
    label: String,
    layout: Option<wgpu::PipelineLayout>,
    vertex: Stage,
    fragment: Option<(Stage, Vec<Option<wgpu::ColorTargetState>>)>,
    primitive: wgpu::PrimitiveState,
    depth_stencil: Option<wgpu::DepthStencilState>,
    multisample: wgpu::MultisampleState,
}

/// A shader's entry point.
struct Stage {
    module: wgpu::ShaderModule,
    entry: Option<String>,
}

impl Described {
    fn new(of: &wgpu::RenderPipelineDescriptor<'_>, kind: &str) -> Self {
        let stage = |module: &wgpu::ShaderModule,
                     entry: Option<&str>,
                     options: &wgpu::PipelineCompilationOptions<'_>| {
            debug_assert!(options.constants.is_empty());
            Stage {
                module: module.clone(),
                entry: entry.map(str::to_owned),
            }
        };
        let (v, f) = (&of.vertex, &of.fragment);
        Self {
            made: std::sync::OnceLock::new(),
            label: format!("{}{kind}", of.label.unwrap_or_default()),
            layout: of.layout.cloned(),
            vertex: stage(v.module, v.entry_point, &v.compilation_options),
            fragment: f.as_ref().map(|f| {
                let stage = stage(f.module, f.entry_point, &f.compilation_options);
                (stage, f.targets.to_vec())
            }),
            primitive: of.primitive,
            depth_stencil: of.depth_stencil.clone(),
            multisample: of.multisample,
        }
    }

    fn pipeline(
        &self,
        device: &wgpu::Device,
        buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
    ) -> &wgpu::RenderPipeline {
        self.made.get_or_init(|| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(&self.label),
                layout: self.layout.as_ref(),
                vertex: wgpu::VertexState {
                    module: &self.vertex.module,
                    entry_point: self.vertex.entry.as_deref(),
                    compilation_options: Default::default(),
                    buffers,
                },
                fragment: self
                    .fragment
                    .as_ref()
                    .map(|(stage, targets)| wgpu::FragmentState {
                        module: &stage.module,
                        entry_point: stage.entry.as_deref(),
                        compilation_options: Default::default(),
                        targets,
                    }),
                primitive: self.primitive,
                depth_stencil: self.depth_stencil.clone(),
                multisample: self.multisample,
                multiview_mask: None,
                cache: None,
            })
        })
    }
}
