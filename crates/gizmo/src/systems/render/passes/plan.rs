//! A pass's draws recorded as a plan first, then replayed into the pass with every run of draws
//! that share what is bound merged into one indirect multi-draw.
//!
//! wgpu validates and tracks each command a render pass records, on the CPU, when the frame's
//! commands are finished — per `set_pipeline`, per `set_bind_group`, per `set_vertex_buffer`, per
//! draw. A city merged into thousands of meshes draws thousands of times a pass, and that
//! bookkeeping was as large as recording the frame itself (`nfsu2-gizmo` MOTOR-NOTLARI #29).
//!
//! A [`PassPlan`] takes the same calls a pass would, drops the ones that set again what is already
//! set, and on [`replay`](PassPlan::replay) turns each run of two or more draws with nothing set
//! between them into one `multi_draw_indirect` / `multi_draw_indexed_indirect`, reading their
//! arguments from a buffer made for the pass. Meshes in a shared buffer
//! ([`MeshArena`](crate::renderer::mesh_arena::MeshArena)), drawn in the order the batcher puts the
//! opaque world in (by pipeline, then material, then buffer), make such runs: a run per material.
//!
//! Only in a pass of many draws ([`FEWEST_MERGED`]). wgpu checks an indirect draw's arguments on the
//! GPU, in a compute pass before the one that draws, and that costs more than a few hundred draws do
//! once nothing is bound between them.
//!
//! An indirect draw that starts past instance 0 needs `INDIRECT_FIRST_INSTANCE`; without it — or
//! without indirect execution at all — the plan replays every draw as it came, which is the frame
//! the pass recorded before plans existed.

use crate::renderer::pipeline::MeshPipeline;
use crate::renderer::Renderer;
use std::ops::Range;

enum Cmd<'a> {
    /// For meshes whose vertices are compact, or for the others.
    Pipeline(&'a MeshPipeline, bool),
    BindGroup(u32, &'a wgpu::BindGroup),
    Vertex(&'a wgpu::Buffer),
    Index(&'a wgpu::Buffer, wgpu::IndexFormat),
    /// The blend constant, every channel this value: the fog of war's weight a forward draw blends into the
    /// HDR target's alpha (`gizmo_renderer`'s `with_fog_weight`).
    BlendConstant(f64),
    Draw {
        vertices: Range<u32>,
        instances: Range<u32>,
    },
    DrawIndexed {
        indices: Range<u32>,
        base_vertex: i32,
        instances: Range<u32>,
    },
    /// A draw whose arguments the GPU wrote, at an offset into a buffer: never merged, as the plan
    /// does not know them.
    DrawIndirect(&'a wgpu::Buffer, u64),
}

/// The fewest draws of a pass that are worth merging. Measured on a level of 1 800 draws over eight
/// passes, 300 a pass, its buffers shared: merged, 0.1 ms of CPU and 0.1 ms of GPU more a frame than
/// drawn one by one; and 1 300 draws fewer took 0.03 ms off it.
const FEWEST_MERGED: usize = 1024;

/// Bind group slots a plan keeps track of.
const GROUPS: usize = 8;

/// Where a pass bound the view's instances, and its motion group if it has one: what a
/// `MeshInstances` set's draw puts its own in place of, and back after — see
/// [`PassPlan::with_instances`].
#[derive(Clone, Copy)]
struct InstanceSlots<'a> {
    index: u32,
    view: &'a wgpu::BindGroup,
    /// The motion group's slot, the view's group and the one with no previous models.
    motion: Option<(u32, &'a wgpu::BindGroup, &'a wgpu::BindGroup)>,
}

/// A pass's draws, waiting to be [replayed](Self::replay) — see the [module](self).
#[derive(Default)]
pub(crate) struct PassPlan<'a> {
    cmds: Vec<Cmd<'a>>,
    /// What the next draw is drawn with, and whether its vertices are compact: the two together say
    /// which of the pipeline's own it takes, so that is put down with the draw.
    pipeline: Option<&'a MeshPipeline>,
    compact: bool,
    bound: Option<(*const MeshPipeline, bool)>,
    groups: [Option<*const wgpu::BindGroup>; GROUPS],
    vertex: Option<*const wgpu::Buffer>,
    index: Option<(*const wgpu::Buffer, wgpu::IndexFormat)>,
    fog_weight: Option<bool>,
    instances: Option<InstanceSlots<'a>>,
}

/// What [`PassPlan::replay`] did, for tests and for the frame's statistics.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Replayed {
    /// Draws the plan was given.
    pub(crate) draws: u32,
    /// Draw commands the pass recorded for them: one per multi-draw, one per draw left alone.
    pub(crate) commands: u32,
}

impl<'a> PassPlan<'a> {
    /// Notes that the pass has bound the view's instances, `view`, at `index` — so a draw of a
    /// `MeshInstances` set, whose instances are in a buffer of its own, can bind that buffer's group
    /// there for its draw and the view's again after ([`bind_set`](Self::bind_set)). A pass that
    /// draws items through a plan says this, or the plan draws no set.
    pub(crate) fn with_instances(mut self, index: u32, view: &'a wgpu::BindGroup) -> Self {
        self.groups[index as usize] = Some(view as *const _);
        self.instances = Some(InstanceSlots {
            index,
            view,
            motion: None,
        });
        self
    }

    /// Notes that the pass has bound the motion group, `view`, at `index`: a set's draw binds
    /// `still` there, the same group with no previous models, since the view's are indexed by the
    /// view's instances (`gizmo_renderer::motion`). After [`with_instances`](Self::with_instances).
    pub(crate) fn with_motion(
        mut self,
        index: u32,
        view: &'a wgpu::BindGroup,
        still: &'a wgpu::BindGroup,
    ) -> Self {
        self.groups[index as usize] = Some(view as *const _);
        if let Some(slots) = self.instances.as_mut() {
            slots.motion = Some((index, view, still));
        }
        self
    }

    /// Binds a set's own instances, `group`, where the view's are, for the draws that follow until
    /// [`unbind_set`](Self::unbind_set). False, binding nothing, when the pass did not say where its
    /// instances are: the set's draw would read the view's.
    pub(crate) fn bind_set(&mut self, group: &'a wgpu::BindGroup) -> bool {
        let Some(slots) = self.instances else {
            debug_assert!(
                false,
                "a pass drawing a MeshInstances set says where it bound its instances \
                 (`PassPlan::with_instances`)"
            );
            return false;
        };
        self.set_bind_group(slots.index, group);
        if let Some((index, _, still)) = slots.motion {
            self.set_bind_group(index, still);
        }
        true
    }

    /// Binds the view's instances (and motion group) again after a set's draw.
    pub(crate) fn unbind_set(&mut self) {
        if let Some(slots) = self.instances {
            self.set_bind_group(slots.index, slots.view);
            if let Some((index, view, _)) = slots.motion {
                self.set_bind_group(index, view);
            }
        }
    }

    pub(crate) fn set_pipeline(&mut self, pipeline: &'a MeshPipeline) {
        self.pipeline = Some(pipeline);
    }

    /// Puts down the pipeline for the mesh that is bound, if it is another than the last draw's. False
    /// when there is none: a pipeline of the game's own, for a compact mesh.
    fn bind_pipeline(&mut self) -> bool {
        let Some(pipeline) = self.pipeline else {
            return true;
        };
        if !pipeline.draws(self.compact) {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(
                    "a mesh made with `MeshData::compact` is not drawn: its material's pipeline is the \
                     game's own, and reads `GpuVertex`s (`CustomMaterial::from_wgsl` makes one for both)"
                );
            });
            return false;
        }
        let wanted = (pipeline as *const _, self.compact);
        if self.bound != Some(wanted) {
            self.bound = Some(wanted);
            self.cmds.push(Cmd::Pipeline(pipeline, self.compact));
        }
        true
    }

    pub(crate) fn set_bind_group(&mut self, index: u32, group: &'a wgpu::BindGroup) {
        let at = group as *const _;
        let slot = &mut self.groups[index as usize];
        if *slot != Some(at) {
            *slot = Some(at);
            self.cmds.push(Cmd::BindGroup(index, group));
        }
    }

    /// Binds a mesh's vertices, `compact` ([`Mesh::compact`](crate::renderer::components::Mesh::compact))
    /// or not.
    pub(crate) fn set_vertex_buffer(&mut self, buffer: &'a wgpu::Buffer, compact: bool) {
        self.compact = compact;
        let at = buffer as *const _;
        if self.vertex != Some(at) {
            self.vertex = Some(at);
            self.cmds.push(Cmd::Vertex(buffer));
        }
    }

    pub(crate) fn set_index_buffer(&mut self, buffer: &'a wgpu::Buffer, format: wgpu::IndexFormat) {
        let at = (buffer as *const _, format);
        if self.index != Some(at) {
            self.index = Some(at);
            self.cmds.push(Cmd::Index(buffer, format));
        }
    }

    /// How the fog of war treats what is drawn next (`MeshRenderer::fog_of_war`): the blend constant a forward
    /// pipeline weighs the HDR target's alpha with — 1 darkened, 0 left alone. A pass starts with 0, so every
    /// pass that draws forward pipelines sets it before its first draw.
    pub(crate) fn set_fog_weight(&mut self, darkened: bool) {
        if self.fog_weight != Some(darkened) {
            self.fog_weight = Some(darkened);
            self.cmds
                .push(Cmd::BlendConstant(if darkened { 1.0 } else { 0.0 }));
        }
    }

    pub(crate) fn draw(&mut self, vertices: Range<u32>, instances: Range<u32>) {
        if !vertices.is_empty() && !instances.is_empty() && self.bind_pipeline() {
            self.cmds.push(Cmd::Draw {
                vertices,
                instances,
            });
        }
    }

    /// A draw that reads no vertex buffer — whose vertex stage works its vertices out from their index
    /// alone, as an impostor's does — of `vertices` for each of `instances`: drawn with the pipeline's
    /// own, for meshes that are not compact (`MeshPipeline::from`).
    pub(crate) fn draw_unbuffered(&mut self, vertices: Range<u32>, instances: Range<u32>) {
        self.compact = false;
        self.draw(vertices, instances);
    }

    /// An unbuffered draw ([`draw_unbuffered`](Self::draw_unbuffered)) whose arguments are at `offset`
    /// in `buffer`, written there by the GPU: a culled set's impostors (`gizmo_renderer::impostor_cull`).
    pub(crate) fn draw_unbuffered_indirect(&mut self, buffer: &'a wgpu::Buffer, offset: u64) {
        self.compact = false;
        if self.bind_pipeline() {
            self.cmds.push(Cmd::DrawIndirect(buffer, offset));
        }
    }

    pub(crate) fn draw_indexed(
        &mut self,
        indices: Range<u32>,
        base_vertex: i32,
        instances: Range<u32>,
    ) {
        if !indices.is_empty() && !instances.is_empty() && self.bind_pipeline() {
            self.cmds.push(Cmd::DrawIndexed {
                indices,
                base_vertex,
                instances,
            });
        }
    }

    /// The runs `replay` merges: two or more draws of one kind (indexed or not) with nothing set
    /// between them. Their arguments, packed as the indirect draw structs, and per command where a
    /// run starts — `Some((byte offset into the arguments, draws))`. Nothing when `!multi`.
    fn runs(&self, multi: bool) -> (Vec<u32>, Vec<Option<(u64, u32)>>) {
        let mut args: Vec<u32> = Vec::new();
        let mut runs: Vec<Option<(u64, u32)>> = Vec::new();
        if !multi {
            return (args, runs);
        }
        runs.resize(self.cmds.len(), None);
        let mut i = 0;
        while i < self.cmds.len() {
            let indexed = match self.cmds[i] {
                Cmd::Draw { .. } => false,
                Cmd::DrawIndexed { .. } => true,
                _ => {
                    i += 1;
                    continue;
                }
            };
            let mut end = i + 1;
            while end < self.cmds.len()
                && matches!(
                    (&self.cmds[end], indexed),
                    (Cmd::Draw { .. }, false) | (Cmd::DrawIndexed { .. }, true)
                )
            {
                end += 1;
            }
            if end - i >= 2 {
                let offset = (args.len() * 4) as u64;
                for cmd in &self.cmds[i..end] {
                    match cmd {
                        Cmd::Draw {
                            vertices,
                            instances,
                        } => args.extend([
                            vertices.end - vertices.start,
                            instances.end - instances.start,
                            vertices.start,
                            instances.start,
                        ]),
                        Cmd::DrawIndexed {
                            indices,
                            base_vertex,
                            instances,
                        } => args.extend([
                            indices.end - indices.start,
                            instances.end - instances.start,
                            indices.start,
                            *base_vertex as u32,
                            instances.start,
                        ]),
                        _ => unreachable!("a run is draws only"),
                    }
                }
                runs[i] = Some((offset, (end - i) as u32));
            }
            i = end;
        }
        (args, runs)
    }

    /// Whether it has enough draws to merge, [`FEWEST_MERGED`].
    fn worth_merging(&self) -> bool {
        let draws = |c: &&Cmd| matches!(c, Cmd::Draw { .. } | Cmd::DrawIndexed { .. });
        self.cmds.iter().filter(draws).count() >= FEWEST_MERGED
    }

    /// Records the plan into `pass`: what it set, in order, and its draws — each run of two or
    /// more with nothing set between them as one multi-draw where there are [`FEWEST_MERGED`] draws and
    /// the device has indirect execution and `INDIRECT_FIRST_INSTANCE` ([`Renderer::multi_draw`]),
    /// every one on its own otherwise.
    pub(crate) fn replay(self, pass: &mut wgpu::RenderPass<'_>, renderer: &Renderer) -> Replayed {
        use wgpu::util::DeviceExt;
        let device = &renderer.device;
        let multi = renderer.multi_draw && self.worth_merging();
        // The runs, found first: their arguments go into one buffer, which has to exist before
        // the first of them is recorded.
        let (args, runs) = self.runs(multi);
        let indirect = (!args.is_empty()).then(|| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("pass plan indirect"),
                contents: bytemuck::cast_slice(&args),
                usage: wgpu::BufferUsages::INDIRECT,
            })
        });

        // What a compact mesh's vertices leave out, beside every one of them: a pipeline that does not
        // read it does not mind it.
        if (self.cmds.iter()).any(|cmd| matches!(cmd, Cmd::Pipeline(_, true))) {
            pass.set_vertex_buffer(1, renderer.scene.default_vertex.slice(..));
        }
        let mut replayed = Replayed::default();
        let mut i = 0;
        while i < self.cmds.len() {
            if let (Some(Some((offset, count))), Some(buffer)) = (runs.get(i), indirect.as_ref()) {
                match self.cmds[i] {
                    Cmd::DrawIndexed { .. } => {
                        pass.multi_draw_indexed_indirect(buffer, *offset, *count)
                    }
                    _ => pass.multi_draw_indirect(buffer, *offset, *count),
                }
                replayed.draws += count;
                replayed.commands += 1;
                i += *count as usize;
                continue;
            }
            match &self.cmds[i] {
                Cmd::Pipeline(p, compact) => {
                    // (`bind_pipeline` put down none that does not draw it)
                    if let Some(p) = p.for_mesh(device, *compact) {
                        pass.set_pipeline(p);
                    }
                }
                Cmd::BindGroup(index, group) => pass.set_bind_group(*index, *group, &[]),
                Cmd::Vertex(buffer) => pass.set_vertex_buffer(0, buffer.slice(..)),
                Cmd::Index(buffer, format) => pass.set_index_buffer(buffer.slice(..), *format),
                Cmd::BlendConstant(v) => pass.set_blend_constant(wgpu::Color {
                    r: *v,
                    g: *v,
                    b: *v,
                    a: *v,
                }),
                Cmd::Draw {
                    vertices,
                    instances,
                } => {
                    pass.draw(vertices.clone(), instances.clone());
                    replayed.draws += 1;
                    replayed.commands += 1;
                }
                Cmd::DrawIndexed {
                    indices,
                    base_vertex,
                    instances,
                } => {
                    pass.draw_indexed(indices.clone(), *base_vertex, instances.clone());
                    replayed.draws += 1;
                    replayed.commands += 1;
                }
                Cmd::DrawIndirect(buffer, offset) => {
                    pass.draw_indirect(buffer, *offset);
                    replayed.draws += 1;
                    replayed.commands += 1;
                }
            }
            i += 1;
        }
        replayed
    }
}

#[cfg(test)]
mod tests {
    use super::{Cmd, PassPlan};

    fn noop() -> wgpu::Device {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::NOOP,
            backend_options: wgpu::BackendOptions {
                noop: wgpu::NoopBackendOptions {
                    enable: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("the noop adapter");
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("a noop device")
            .0
    }

    /// What is set again unchanged records nothing, so draws sharing what is bound stay next to each
    /// other; a run of two or more of one kind is merged, its arguments packed as wgpu's indirect
    /// structs; anything set between draws ends a run, and so does a change of kind.
    #[test]
    fn a_plan_merges_runs_of_draws_with_nothing_set_between() {
        let device = noop();
        let buffer = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 64,
                usage,
                mapped_at_creation: false,
            })
        };
        let (vertices, other_vertices, indices) = (
            buffer(wgpu::BufferUsages::VERTEX),
            buffer(wgpu::BufferUsages::VERTEX),
            buffer(wgpu::BufferUsages::INDEX),
        );
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[],
        });
        let group = |_: u8| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &layout,
                entries: &[],
            })
        };
        let (red, green) = (group(0), group(1));

        let mut plan = PassPlan::default();
        plan.set_bind_group(1, &red);
        plan.set_vertex_buffer(&vertices, false);
        plan.draw(0..3, 0..1);
        plan.set_bind_group(1, &red); // the same: nothing recorded
        plan.set_vertex_buffer(&vertices, false); // the same
        plan.draw(3..9, 1..3);
        plan.draw(9..12, 3..4);
        plan.set_bind_group(1, &green); // a change ends the run
        plan.draw(12..15, 4..5);
        plan.set_vertex_buffer(&other_vertices, false);
        plan.set_index_buffer(&indices, wgpu::IndexFormat::Uint32);
        plan.draw_indexed(0..6, 10, 5..6);
        plan.draw_indexed(6..9, 20, 6..8);
        plan.draw(0..3, 8..9); // a change of kind ends it too
        plan.draw(0..0, 0..1); // empty: not a draw
        plan.set_fog_weight(true);
        plan.set_fog_weight(true); // the same: nothing recorded
        plan.draw(0..3, 9..10);
        plan.set_fog_weight(false); // another weight ends a run, as anything set does
        plan.draw(0..3, 10..11);
        let kinds: Vec<&str> = plan
            .cmds
            .iter()
            .map(|c| match c {
                Cmd::Pipeline(..) => "pipeline",
                Cmd::BindGroup(..) => "group",
                Cmd::Vertex(_) => "vertex",
                Cmd::Index(..) => "index",
                Cmd::BlendConstant(_) => "blend",
                Cmd::Draw { .. } => "draw",
                Cmd::DrawIndexed { .. } => "indexed",
                Cmd::DrawIndirect(..) => "indirect",
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "group", "vertex", "draw", "draw", "draw", "group", "draw", "vertex", "index",
                "indexed", "indexed", "draw", "blend", "draw", "blend", "draw"
            ],
        );
        let (args, runs) = plan.runs(true);
        assert_eq!(runs[2], Some((0, 3)), "three draws, one run");
        assert_eq!(
            runs[9],
            Some((48, 2)),
            "two indexed draws, after the three four-word ones"
        );
        assert_eq!(
            runs.iter().flatten().count(),
            2,
            "a single draw is left alone"
        );
        assert_eq!(
            args,
            [3, 1, 0, 0, 6, 2, 3, 1, 3, 1, 9, 3, 6, 1, 0, 10, 5, 3, 2, 6, 20, 6],
            "(count, instances, first, first instance) and (indices, instances, first index, base vertex, first instance)"
        );
        let (args, runs) = plan.runs(false);
        assert!(
            args.is_empty() && runs.is_empty(),
            "nothing is merged without multi-draw"
        );
        assert!(
            !plan.worth_merging(),
            "a handful of draws is drawn as it is"
        );
        for i in 0..super::FEWEST_MERGED as u32 {
            plan.draw(0..3, i..i + 1);
        }
        assert!(plan.worth_merging());
    }

    /// The pipeline is put down with the draw, for the layout of the mesh that is bound: again where the
    /// layout changes under the same pipeline, not where it does not. A pipeline of a game's own, which
    /// has no second layout, draws no compact mesh, and nothing of it is put down.
    #[test]
    fn a_plan_puts_down_the_pipeline_for_the_bound_mesh() {
        use crate::renderer::pipeline::MeshPipeline;
        let device = noop();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(
                "@vertex fn vs(@location(0) p: vec3<f32>) -> @builtin(position) vec4<f32> \
                 { return vec4<f32>(p, 1.0); }"
                    .into(),
            ),
        });
        let own: MeshPipeline = device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[Some(crate::renderer::gpu_types::GpuVertex::desc())],
                },
                fragment: None,
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
            .into();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 64,
            usage: wgpu::BufferUsages::VERTEX,
            mapped_at_creation: false,
        });
        let mut plan = PassPlan::default();
        plan.set_pipeline(&own);
        plan.set_vertex_buffer(&buffer, false);
        plan.draw(0..3, 0..1);
        plan.set_pipeline(&own); // the same: nothing put down
        plan.draw(3..6, 0..1);
        plan.set_vertex_buffer(&buffer, true);
        plan.draw(0..3, 0..1); // not drawn
        plan.set_vertex_buffer(&buffer, false);
        plan.draw(6..9, 0..1);
        let put: Vec<String> = plan
            .cmds
            .iter()
            .map(|c| match c {
                Cmd::Pipeline(_, compact) => format!("pipeline {compact}"),
                Cmd::Vertex(_) => "vertex".into(),
                Cmd::Draw { .. } => "draw".into(),
                _ => "other".into(),
            })
            .collect();
        assert_eq!(
            put,
            ["vertex", "pipeline false", "draw", "draw", "draw"],
            "one buffer, and a pipeline for full vertices"
        );
    }
}
