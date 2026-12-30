//! Setting up the scene render pipelines: layouts, shadow resources, the core and shadow
//! pipelines, and the global bind groups. Split into submodules; the public API (SceneState,
//! build_scene_pipelines, rebuild_pipelines, load_shader) is re-exported unchanged from this
//! module.

mod forward_build;
pub(crate) mod layouts;
mod mesh_pipeline;
mod pipelines;
// `pub(crate)` for `compose_module`: the layout contract tests parse what the pipeline composes,
// which is the point of them — see `crate::shader_contract`.
pub(crate) mod shaders;
mod uniforms;

pub(crate) use pipelines::path_shader;
pub use shaders::load_shader;
pub use shaders::load_shader_composed;
#[cfg(gizmo_forward_only)]
pub use shaders::{load_shader_composed_web, load_shader_composed_web_with};

pub use forward_build::{poll_forward_pipelines, rebuild_forward_pipelines};
use layouts::{build_layouts, LayoutRefs};
pub use mesh_pipeline::MeshPipeline;
use pipelines::{build_core_pipelines, build_shadow_pipelines};
pub(crate) use pipelines::{forward_pipeline, lit_set, shadow_pipeline, with_fog_weight};
pub use pipelines::{CorePipelines, DecalRedraw};
use uniforms::{build_global_uniforms, build_shadow_resources};

use crate::gpu_types::ShadowVsUniform;
use crate::local_shadows::MAX_LOCAL_SHADOW_LAYERS;
use std::sync::Arc;
use wgpu::util::DeviceExt;

/// Every lit pipeline a draw on one tier can need, from one shader: what
/// [`CorePipelines::lobes`] holds on the forward-only path (the top tier of
/// [`SceneState::lit_pipeline`]), and what a game's surface is drawn forward with
/// ([`SurfaceMaterial`](crate::custom_material::SurfaceMaterial)).
pub struct LitSet {
    /// As [`CorePipelines::render`].
    pub render: MeshPipeline,
    /// As [`CorePipelines::render_double_sided`].
    pub render_double_sided: MeshPipeline,
    /// As [`CorePipelines::transparent`].
    pub transparent: MeshPipeline,
    /// As [`CorePipelines::blend_lit`].
    pub blend: [MeshPipeline; 3],
}

/// Sahne render durumu — pipeline'lar, shadow, skeleton ve global bind group'lar
pub struct SceneState {
    /// The forward pipelines every surface kind is drawn with — lit, unlit, baked-lit, the sky, water,
    /// mirrors, glass, the grid ([`CorePipelines`]). Rebuilt whole when a shader changes
    /// ([`rebuild_pipelines`]); on the forward-only path, off the frame when what the scene has changes
    /// ([`rebuild_forward_pipelines`]).
    pub core: CorePipelines,
    /// Depth-only, for rendering into the shadow cascades: a mesh that closes, by its front faces —
    /// what the light meets first (see `pipelines::build_shadow_pipelines`).
    pub shadow_pipeline: MeshPipeline,
    /// The same by both faces: a mesh that does not close (`Mesh::closed` — a plane, a card, a sheet
    /// of cloth), and every mesh in a local light's layers, which a light inside a solid would shine
    /// out of by its front faces alone. [`shadow_pipeline_for`](Self::shadow_pipeline_for) chooses.
    pub shadow_open_pipeline: MeshPipeline,
    /// The two above with a fragment stage that cuts where the material does — a cut-out, a LOD
    /// crossfade — closed then open. Every shadow pipeline binds the same groups: the pass's light, the
    /// material, the skeleton and the instances.
    pub shadow_cut_out_pipelines: [MeshPipeline; 2],
    /// The wireframe pipeline's group 5, one bind group per line colour asked for.
    pub wire_color_layout: wgpu::BindGroupLayout,
    /// Those bind groups, by colour. `None` is the one that says "no colour of its own".
    pub wire_colors: std::collections::HashMap<Option<[u8; 3]>, std::sync::Arc<wgpu::BindGroup>>,
    /// What group 0 offers as the frame behind glass until something draws glass: one black texel.
    pub behind_fallback: wgpu::TextureView,
    /// What group 0 offers now: that, or [`Renderer::behind`](crate::Renderer::behind)'s view.
    pub behind_view: wgpu::TextureView,
    /// The depth of the frame behind glass until something draws glass: one texel at the far plane.
    pub behind_depth_fallback: wgpu::TextureView,
    /// What group 0 offers now as that depth: the fallback, or [`Renderer::behind`](crate::Renderer::behind)'s.
    pub behind_depth_view: wgpu::TextureView,
    /// How the glass shader reads that frame.
    pub behind_sampler: wgpu::Sampler,
    /// The environment drawn into a cube, which the forward-only path's lit shader reads (`env_cube`).
    pub(crate) env_cube: crate::env_cube::EnvironmentCube,
    /// The sky's clouds, in that cube's slot on the desktop (`crate::clouds`).
    pub clouds: crate::clouds::CloudDome,
    /// Reflection probes as the forward-only path's lit shader reads them, on group 0.
    pub(crate) forward_probes: ForwardProbes,
    /// The frame's water and its uniform on group 0 (`crate::water`).
    pub(crate) water: crate::water::WaterState,
    /// The wind (`Renderer::set_wind`); `None` is still air.
    pub(crate) wind: Option<crate::frame_uniforms::Wind>,
    /// What draws `Renderer::sky` behind the scene (`Sky::background`): group 0 and three vertices.
    pub sky_background_pipeline: wgpu::RenderPipeline,
    /// Whether the forward-only path's lit pipelines are built with the sun's shadow (`SUN_SHADOWS`):
    /// while the scene has a sun whose cascades a frame draws ([`set_forward_sun_shadows`](Self::set_forward_sun_shadows)).
    /// Frame-constant, so decided when the pipelines are built, as the probes' shape is. The desktop's
    /// read the sun's shadow always.
    pub(crate) forward_sun_shadows: bool,
    /// Whether the forward-only path's lit pipelines read the local lights' shadows and cookies
    /// (`LOCAL_LIGHT_MAPS`): while a frame draws a local light's shadow or lights a spot's cookie
    /// ([`set_forward_local_light_maps`](Self::set_forward_local_light_maps)).
    pub(crate) forward_local_light_maps: bool,
    /// The kinds of local light the forward-only path's lit pipelines are built for
    /// ([`set_forward_lights`](Self::set_forward_lights)).
    pub(crate) forward_lights: LightShape,
    /// What the last frame's views asked of the lit pipelines, and what this frame's have so far
    /// ([`need_forward`](Self::need_forward)).
    forward_needs: [ForwardNeeds; 2],
    /// Whether the forward-only path's lit shaders carry the rain: the wetness, the puddles' ripples, the
    /// rain-map lookup ([`set_forward_rain`](Self::set_forward_rain)).
    pub(crate) forward_rain: bool,
    /// Whether the forward-only path's lit shaders read the irradiance volumes (`IRRADIANCE`): while a scene
    /// has one ([`set_forward_irradiance`](Self::set_forward_irradiance)).
    pub(crate) forward_irradiance: bool,
    /// Whether the forward-only path builds its decal redraw (`DECALS`, [`DecalRedraw`]): while a frame
    /// draws a decal ([`set_forward_decals`](Self::set_forward_decals)). The lit pipelines never have it.
    pub(crate) forward_decals_drawn: bool,
    /// What [`core`](Self::core) is built for — on the forward-only path the key the scene asked for
    /// when it was last built, which a build off the frame changes when it is put in
    /// ([`rebuild_forward_pipelines`]).
    pub(crate) forward_built: forward_build::ForwardKey,
    /// That build, while it is on its way.
    pub(crate) forward_build: Option<forward_build::ForwardBuild>,
    /// The forward-only path's decals — their textures' array, the decals themselves and the
    /// sampler, on its group 0 at bindings 15–17 ([`crate::decal::ForwardDecals`]). A texel until a
    /// frame draws a decal ([`ensure_forward_decals`](Self::ensure_forward_decals)). The desktop
    /// draws its decals over the G-buffer and binds none of this.
    pub forward_decals: crate::decal::ForwardDecals,
    /// The spheres round this frame's forward-only decals, in the order of
    /// [`forward_decals`](Self::forward_decals)' buffer: what every view assigns to its clusters
    /// ([`crate::clustered::assign_decals`]). Empty on the desktop, and in a frame with no decal.
    pub forward_decal_spheres: Vec<crate::clustered::LightSphere>,
    /// The [`SceneUniforms`](crate::gpu_types::SceneUniforms) buffer — group 0, rewritten each
    /// frame.
    pub global_uniform_buffer: wgpu::Buffer,
    /// Its layout. Every pipeline in the engine declares this as group 0.
    pub global_bind_group_layout: wgpu::BindGroupLayout,
    /// Its bind group.
    ///
    /// Read it through [`view_bind_group`](SceneState::view_bind_group) rather than directly,
    /// unless you specifically mean "the frame's own camera regardless of which view is active".
    pub global_bind_group: wgpu::BindGroup,
    /// Extra scene-uniform views, each with its own camera. Empty by default.
    ///
    /// See [`SceneView`] for why a second camera needs a second buffer rather than a second write
    /// to this one.
    pub views: Vec<SceneView>,
    /// Which of [`views`](SceneState::views) the next recorded pass binds, or `None` for the
    /// frame's own camera.
    ///
    /// Set it, record a pass, set it back. Nothing reads it outside pass recording, so it is a
    /// cursor rather than state — see [`view_bind_group`](SceneState::view_bind_group).
    pub active_view: Option<usize>,
    /// Clustered lights: `(offset, count)` per cluster. Allocated for the worst case so the bind
    /// group is built once — see [`crate::clustered::index_bytes`].
    pub cluster_table_buffer: wgpu::Buffer,
    /// Clustered lights: the index list the table points into.
    pub cluster_index_buffer: wgpu::Buffer,
    /// Layout of the group the lit shaders sample the shadow maps through.
    pub shadow_bind_group_layout: wgpu::BindGroupLayout,
    /// That group: the cascade array, the local shadow array, their comparison sampler and the
    /// cookies. Rebuilt when the local shadow array grows, so a pass reads it when it records.
    pub shadow_bind_group: wgpu::BindGroup,
    /// The comparison sampler every shadow lookup reads through, kept to rebuild that group.
    pub shadow_sampler: wgpu::Sampler,
    /// Depth `texture_2d_array` (all CSM layers) for comparison sampling in lit shaders.
    pub shadow_texture_view: wgpu::TextureView,
    /// One 2D depth view per cascade for shadow map rendering passes.
    pub shadow_cascade_layer_views: [wgpu::TextureView; 4],
    /// The rain map's layer of that array (`csm::RAIN_LAYER`), for its pass (`crate::rain_map`): `None`
    /// while the array has no such layer, which is every frame `ensure_sun_shadow_maps` was not told of
    /// rain.
    pub shadow_rain_layer_view: Option<wgpu::TextureView>,
    /// The cascade depth texture itself — a depth array, one layer per cascade.
    pub shadow_depth_texture: wgpu::Texture,
    /// The light-cookie array the shadow group carries at bindings 3 and 4. See [`crate::cookies`].
    pub cookies: crate::cookies::CookieTextures,
    /// The local lights' shadow layers ([`crate::local_shadows`]), as many as a frame has asked for:
    /// see [`ensure_local_shadow_layers`](Self::ensure_local_shadow_layers).
    pub local_shadow_maps: crate::local_shadows::LocalShadowMaps,
    /// Layout of the shadow pass's own group, holding just its light-view-projection.
    pub shadow_pass_bind_group_layout: wgpu::BindGroupLayout,
    /// The rain map's pass group (`crate::rain_map`): its matrix, in that layout.
    pub rain_map: crate::rain_map::RainMap,
    /// One uniform buffer + bind group per CSM cascade (avoids per-pass overwrite races on the queue).
    pub shadow_cascade_uniform_buffers: [wgpu::Buffer; 4],
    /// The matching bind groups, one per cascade.
    pub shadow_pass_bind_groups: [wgpu::BindGroup; 4],
    /// One uniform buffer per local shadow layer, for the same reason as the cascades': passes
    /// writing one buffer would race on the queue. All of them up front — 96 bytes each — so only
    /// the texture has to grow.
    pub local_shadow_uniform_buffers: [wgpu::Buffer; MAX_LOCAL_SHADOW_LAYERS],
    /// The matching bind groups, one per layer.
    pub local_shadow_pass_bind_groups: [wgpu::BindGroup; MAX_LOCAL_SHADOW_LAYERS],
    /// Layout of a material's texture group — every [`Material`](crate::components::Material)
    /// builds its bind group against this.
    pub texture_bind_group_layout: wgpu::BindGroupLayout,
    /// Layout of a skinned mesh's joint-matrix group.
    pub skeleton_bind_group_layout: wgpu::BindGroupLayout,
    /// A one-joint identity skeleton, bound for unskinned meshes: a pipeline's groups must all be
    /// bound, so an unskinned draw still needs *something* here.
    pub dummy_skeleton_bind_group: Arc<wgpu::BindGroup>,
    /// 128 identity joints: the skeleton uniform of a group that never reads it (an unskinned
    /// mesh's, a crowd's — `crate::crowd`).
    pub identity_joints: Arc<wgpu::Buffer>,
    /// One identity matrix: the baked poses (binding 1) of a skeleton posed live, which never reads
    /// them.
    pub no_baked_poses: Arc<wgpu::Buffer>,
    /// Layout of the instances' group: the instance storage buffer, and a compact set's copies. Made
    /// with [`instance_group`](Self::instance_group).
    pub instance_bind_group_layout: wgpu::BindGroupLayout,
    /// One copy of no size: what is bound as a compact set's copies for every draw that is not of one.
    /// One, where a set binds two or more, is how the shaders tell.
    pub no_compact_instances: wgpu::Buffer,
    /// One [`GpuVertex`](crate::gpu_types::GpuVertex) of [`Vertex::default`](crate::gpu_types::Vertex):
    /// the second vertex buffer of a draw of [`CompactVertex`](crate::gpu_types::CompactVertex)s, which
    /// reads the attributes they leave out here.
    pub default_vertex: wgpu::Buffer,
    /// The per-frame [`InstanceRaw`](crate::gpu_types::InstanceRaw) buffer, grown as needed by
    /// [`ensure_instance_capacity`](Self::ensure_instance_capacity).
    pub instance_buffer: wgpu::Buffer,
    /// Its bind group. Rebuilt whenever the buffer is reallocated.
    pub instance_bind_group: wgpu::BindGroup,
    /// Current capacity (number of InstanceRaw items) of `instance_buffer`.
    pub instance_capacity: usize,
}

/// A second camera for the same frame, with its own scene-uniform buffer.
///
/// # Why a second buffer and not a second write
///
/// The camera matrices live in one [`SceneState::global_uniform_buffer`], written with
/// `queue.write_buffer`. Those writes order against **submission**, not against encoder recording,
/// so two passes recorded into one encoder both read whichever camera was written last — recording
/// order is not write order. Measured in the `render_to_texture` demo: an offscreen pass and a
/// window pass gave byte-identical brightness profiles until the offscreen one was moved into its
/// own encoder and submitted immediately, at which point all three sampled bands changed
/// (54.07/113.55/83.28 → 87.95/95.83/60.11).
///
/// So the workaround was one encoder and one submit *per camera*, which is neither documented nor
/// cheap, and does not scale to the several views a planar mirror or a reflection probe wants.
///
/// A `SceneView` owns its own uniform buffer, so the writes have nowhere to collide: two views can
/// be written, then two passes recorded into one encoder, then one submit.
///
/// # Use
///
/// ```no_run
/// # use gizmo_renderer::pipeline::{SceneState, SceneView};
/// # fn demo(device: &wgpu::Device, queue: &wgpu::Queue, scene: &mut SceneState,
/// #         mirror: &gizmo_renderer::gpu_types::SceneUniforms) {
/// // Once, at setup:
/// scene.views.push(SceneView::new(device, scene, "mirror"));
///
/// // Each frame, before recording the mirror's pass:
/// scene.views[0].write(queue, mirror);
/// scene.active_view = Some(0);
/// // ... record the pass ...
/// scene.active_view = None;
/// # }
/// ```
///
/// Everything a camera derives and the draw writes with `queue.write_buffer` is the view's own: its
/// scene uniforms, its cluster lists, its shadow passes' matrices and its instances — what it sees.
/// (This line said the cluster lists were shared, being "built from the scene"; they are a
/// view-space grid, and have been the view's own since 2026-08-24. The instances shared one buffer
/// until 2026-11-11.) Textures are shared — the shadow maps, the G-buffer — because render passes
/// run in recording order and each view's passes rewrite them in turn; and temporal state (TAA,
/// SSGI accumulation, last frame's models) is the renderer's, not a view's.
pub struct SceneView {
    /// This view's [`SceneUniforms`](crate::gpu_types::SceneUniforms) buffer.
    pub uniform_buffer: wgpu::Buffer,
    /// Its group-0 bind group, layout-identical to [`SceneState::global_bind_group`].
    pub bind_group: wgpu::BindGroup,

    /// This view's clustered-light table and index list.
    ///
    /// Clusters are a **view-space** grid, so two cameras do not agree about them — sharing them
    /// meant the second camera's upload overwrote the first's before either pass ran.
    pub cluster_table_buffer: wgpu::Buffer,
    /// The index list [`cluster_table_buffer`](Self::cluster_table_buffer) points into.
    pub cluster_index_buffer: wgpu::Buffer,

    /// This view's cascade light-view-projections, one per CSM cascade.
    ///
    /// The **shadow maps themselves are shared** and are not duplicated here: render passes execute
    /// in the order they are recorded, so a view's shadow pass rewrites the same texture just
    /// before that view's main pass reads it. What could not be shared is this — a uniform buffer,
    /// written with `queue.write_buffer`, which orders against submission rather than recording.
    ///
    /// That is the same distinction `SceneView` exists for, and it is why a second camera costs
    /// about **460 KB** rather than the 144 MB a second 3072²×4 cascade array would.
    pub shadow_cascade_uniform_buffers: [wgpu::Buffer; 4],
    /// The matching bind groups, one per cascade.
    pub shadow_pass_bind_groups: [wgpu::BindGroup; 4],
    /// This view's local shadow layer matrices, one per layer: which lights cast, and from where,
    /// depends on the camera that ranks them.
    pub local_shadow_uniform_buffers: [wgpu::Buffer; MAX_LOCAL_SHADOW_LAYERS],
    /// The matching bind groups, one per layer.
    pub local_shadow_pass_bind_groups: [wgpu::BindGroup; MAX_LOCAL_SHADOW_LAYERS],
    /// This view's instances. What a camera draws is what it sees, so two views see two lists —
    /// and with one buffer between them, written with `queue.write_buffer`, the first view's draws
    /// read the second's list (until 2026-11-11: it held only while both happened to lay their
    /// instances out alike).
    pub instance_buffer: wgpu::Buffer,
    /// Its bind group, rebuilt when the buffer grows.
    pub instance_bind_group: wgpu::BindGroup,
    /// How many instances it holds.
    pub instance_capacity: usize,
}

impl SceneView {
    /// Builds a view with its own camera uniform, cluster buffers and shadow-pass uniforms.
    ///
    /// Everything here is per-camera *derived* state written with `queue.write_buffer`, its instance
    /// buffer as large as the frame's is now (it grows, as that one does, with what it draws).
    /// Textures are not: the cascade array, the local shadow array and the G-buffer are all shared, because
    /// render passes run in recording order and each view's passes rewrite them in turn.
    #[must_use]
    pub fn new(device: &wgpu::Device, scene: &SceneState, label: &str) -> Self {
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: std::mem::size_of::<crate::gpu_types::SceneUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Sized from the shared ones rather than from the grid, so a view cannot disagree with the
        // scene about how big a cluster table is.
        let cluster_table_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: scene.cluster_table_buffer.size(),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let cluster_index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: scene.cluster_index_buffer.size(),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group = global_group(
            device,
            &scene.global_bind_group_layout,
            label,
            [
                &uniform_buffer,
                &cluster_table_buffer,
                &cluster_index_buffer,
            ],
            (&scene.behind_view, &scene.behind_depth_view),
            &scene.behind_sampler,
            scene.environment_view(),
            &scene.forward_probes,
            &scene.water.buffer,
            (&scene.shadow_texture_view, &scene.shadow_sampler),
            (
                &scene.local_shadow_maps.view,
                &scene.cookies,
                &scene.forward_decals,
            ),
        );

        let mk_shadow_uniform = |i: usize, kind: &str| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(&format!("{label} {kind} {i}")),
                size: std::mem::size_of::<crate::gpu_types::ShadowVsUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let mk_shadow_bg = |buf: &wgpu::Buffer, i: usize, kind: &str| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                layout: &scene.shadow_pass_bind_group_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buf.as_entire_binding(),
                }],
                label: Some(&format!("{label} {kind} bg {i}")),
            })
        };

        let shadow_cascade_uniform_buffers: [wgpu::Buffer; 4] =
            std::array::from_fn(|i| mk_shadow_uniform(i, "cascade"));
        let shadow_pass_bind_groups: [wgpu::BindGroup; 4] =
            std::array::from_fn(|i| mk_shadow_bg(&shadow_cascade_uniform_buffers[i], i, "cascade"));
        let local_shadow_uniform_buffers: [wgpu::Buffer; MAX_LOCAL_SHADOW_LAYERS] =
            std::array::from_fn(|i| mk_shadow_uniform(i, "local shadow"));
        let local_shadow_pass_bind_groups: [wgpu::BindGroup; MAX_LOCAL_SHADOW_LAYERS] =
            std::array::from_fn(|i| {
                mk_shadow_bg(&local_shadow_uniform_buffers[i], i, "local shadow")
            });
        let instance_capacity = scene.instance_capacity.max(1);
        let (instance_buffer, instance_bind_group) = instance_store(
            device,
            &scene.instance_bind_group_layout,
            &scene.no_compact_instances,
            instance_capacity,
            label,
        );

        Self {
            uniform_buffer,
            bind_group,
            cluster_table_buffer,
            cluster_index_buffer,
            shadow_cascade_uniform_buffers,
            shadow_pass_bind_groups,
            local_shadow_uniform_buffers,
            local_shadow_pass_bind_groups,
            instance_buffer,
            instance_bind_group,
            instance_capacity,
        }
    }

    /// Writes this view's camera. Independent of every other view's write, which is the point.
    pub fn write(&self, queue: &wgpu::Queue, uniforms: &crate::gpu_types::SceneUniforms) {
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(uniforms));
    }
}

impl SceneState {
    /// The pipeline a transparent draw blending with `mode` uses instead of the default one —
    /// `None` for [`BlendMode::Alpha`](crate::components::BlendMode::Alpha), which is the
    /// `transparent` / `unlit` pipeline itself.
    pub fn blend_variant(
        &self,
        unlit: bool,
        mode: crate::components::BlendMode,
    ) -> Option<&MeshPipeline> {
        let i = crate::components::BlendMode::VARIANTS
            .iter()
            .position(|m| *m == mode)?;
        Some(if unlit {
            &self.core.blend_unlit[i]
        } else {
            &self.core.blend_lit[i]
        })
    }

    /// The pipeline an unlit draw over everything (`Material::on_top`) blending with `mode` uses.
    pub fn on_top_unlit(&self, mode: crate::components::BlendMode) -> &MeshPipeline {
        let i = pipelines::ON_TOP_MODES
            .iter()
            .position(|m| *m == mode)
            .unwrap_or(0);
        &self.core.on_top_unlit[i]
    }

    /// The wireframe pipeline's group 5 for this colour (`None`: the frame's, or the lit colour).
    pub fn wire_color_group(
        &mut self,
        device: &wgpu::Device,
        color: Option<[f32; 3]>,
    ) -> std::sync::Arc<wgpu::BindGroup> {
        let key = color.map(|c| c.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8));
        let layout = &self.wire_color_layout;
        self.wire_colors
            .entry(key)
            .or_insert_with(|| {
                let [r, g, b] = color.unwrap_or([0.0; 3]);
                let alpha = if color.is_some() { 1.0f32 } else { 0.0 };
                let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("wire colour"),
                    contents: bytemuck::cast_slice(&[r, g, b, alpha]),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                std::sync::Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("wire colour"),
                    layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    }],
                }))
            })
            .clone()
    }

    /// The shadow pass's pipeline for a draw of the engine's own material: by its front faces alone
    /// when `front_faces` — a mesh that closes, in the sun's cascades — and by both otherwise (an open
    /// mesh anywhere, and every mesh in a local light's layers); and through the cut-out stage if the
    /// draw `cuts` — a cut-out or a LOD crossfade. A game's surface has its own
    /// ([`SurfaceMaterial::shadow_pipeline`](crate::custom_material::SurfaceMaterial::shadow_pipeline)).
    pub fn shadow_pipeline_for(&self, front_faces: bool, cuts: bool) -> &MeshPipeline {
        match (cuts, front_faces) {
            (true, front_faces) => &self.shadow_cut_out_pipelines[usize::from(!front_faces)],
            (false, true) => &self.shadow_pipeline,
            (false, false) => &self.shadow_open_pipeline,
        }
    }

    /// The lit pipeline that also reads the frame behind it, for a draw that
    /// [is glass](crate::components::Material::is_transmissive). Opaque as far as the blend goes,
    /// and it writes depth: what it shows of the world, it read.
    pub fn transmissive_pipeline(&self, double_sided: bool) -> &MeshPipeline {
        &self.core.transmissive[usize::from(double_sided)]
    }

    /// Points every view's group 0 at this frame behind glass, or back at the black texel. Group 0
    /// is the one bind group every pass uses, so this is the only place that has to know.
    pub fn set_behind_view(
        &mut self,
        device: &wgpu::Device,
        behind: Option<(&wgpu::TextureView, &wgpu::TextureView)>,
    ) {
        let (colour, depth) =
            behind.unwrap_or((&self.behind_fallback, &self.behind_depth_fallback));
        self.behind_view = colour.clone();
        self.behind_depth_view = depth.clone();
        let build = |uniform: &wgpu::Buffer, table: &wgpu::Buffer, indices: &wgpu::Buffer| {
            self.global_group_behind(
                device,
                [uniform, table, indices],
                (&self.behind_view, &self.behind_depth_view),
            )
        };
        let global = build(
            &self.global_uniform_buffer,
            &self.cluster_table_buffer,
            &self.cluster_index_buffer,
        );
        let views: Vec<wgpu::BindGroup> = self
            .views
            .iter()
            .map(|v| {
                build(
                    &v.uniform_buffer,
                    &v.cluster_table_buffer,
                    &v.cluster_index_buffer,
                )
            })
            .collect();
        self.global_bind_group = global;
        for (v, group) in self.views.iter_mut().zip(views) {
            v.bind_group = group;
        }
    }

    /// Group 0 over these buffers (uniform, cluster table, cluster indices), with this frame and depth as
    /// what is behind a surface.
    fn global_group_behind(
        &self,
        device: &wgpu::Device,
        buffers: [&wgpu::Buffer; 3],
        behind: (&wgpu::TextureView, &wgpu::TextureView),
    ) -> wgpu::BindGroup {
        global_group(
            device,
            &self.global_bind_group_layout,
            "global_bind_group",
            buffers,
            behind,
            &self.behind_sampler,
            self.environment_view(),
            &self.forward_probes,
            &self.water.buffer,
            (&self.shadow_texture_view, &self.shadow_sampler),
            (
                &self.local_shadow_maps.view,
                &self.cookies,
                &self.forward_decals,
            ),
        )
    }

    /// [`view_bind_group`](Self::view_bind_group) with the depth behind a surface read from `depth` rather
    /// than from the copy: for a pass that has no depth attachment, which can read the frame's own.
    #[cfg(not(gizmo_forward_only))]
    pub(crate) fn view_group_over(
        &self,
        device: &wgpu::Device,
        depth: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let (table, indices) = self.view_cluster_buffers();
        self.global_group_behind(
            device,
            [self.view_uniform_buffer(), table, indices],
            (&self.behind_view, depth),
        )
    }

    /// Points the forward-only path's lit shader at a set of captured reflection probes, or at none. True
    /// when their shape changed — whether there is a background probe, whether there are boxed
    /// ones: the caller builds the pipelines again then ([`rebuild_pipelines`]), so a scene pays only for
    /// the probes it has, and nothing without any. The desktop path reads its probes through the
    /// irradiance group instead, and decides per pixel.
    pub fn set_forward_reflections(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        set: Option<crate::irradiance::ReflectionSet<'_>>,
    ) -> bool {
        let data = crate::irradiance::reflection_uniform(set.as_ref());
        // (The rooms behind the probes are `set_forward_interiors`'s.)
        let probes = &data[..crate::irradiance::PROBE_SLOT_FLOATS];
        queue.write_buffer(
            &self.forward_probes.uniform,
            0,
            bytemuck::cast_slice(probes),
        );
        let shape = ProbeShape {
            rooms: self.forward_probes.shape.rooms,
            ..set
                .as_ref()
                .map_or(ProbeShape::default(), |s| ProbeShape::of(&s.probes))
        };
        // Called when the probes change, which is rare, so every view's group 0 is simply built again.
        self.forward_probes.view = set.map(|s| s.view.clone());
        let behind = (self.behind_view.clone(), self.behind_depth_view.clone());
        self.set_behind_view(device, Some((&behind.0, &behind.1)));
        let changed = shape != self.forward_probes.shape;
        self.forward_probes.shape = shape;
        changed
    }

    /// The rooms the sky does not light, as the forward-only path's lit shader reads them. True when there
    /// are some and were none, or the other way about: the caller builds the pipelines again then, as for
    /// the probes ([`set_forward_reflections`](Self::set_forward_reflections)).
    pub fn set_forward_interiors(
        &mut self,
        queue: &wgpu::Queue,
        rooms: &[crate::interior::Interior],
    ) -> bool {
        crate::interior::write(queue, &self.forward_probes.uniform, rooms);
        let changed = self.forward_probes.shape.rooms == rooms.is_empty();
        self.forward_probes.shape.rooms = !rooms.is_empty();
        changed
    }

    /// Whether the forward-only path's lit pipelines read the sun's shadow — `draws`: this frame draws the
    /// sun's cascades. True when that changed: the caller builds the pipelines again then
    /// ([`rebuild_pipelines`]), so a scene without a sun pays nothing for it per fragment.
    pub fn set_forward_sun_shadows(&mut self, draws: bool) -> bool {
        let changed = draws != self.forward_sun_shadows;
        self.forward_sun_shadows = draws;
        changed
    }

    /// Whether the forward-only path's lit pipelines read the local lights' shadow layers and the spots'
    /// cookies — `reads`: this frame draws a local light's shadow or lights a spot through a cookie. True
    /// when that changed, and the caller builds the pipelines again ([`rebuild_pipelines`]), as for the
    /// sun ([`set_forward_sun_shadows`](Self::set_forward_sun_shadows)): a scene without them pays
    /// nothing for them per fragment.
    pub fn set_forward_local_light_maps(&mut self, reads: bool) -> bool {
        let changed = reads != self.forward_local_light_maps;
        self.forward_local_light_maps = reads;
        changed
    }

    /// Whether the forward-only path builds its decal redraw ([`DecalRedraw`]) — `draws`: this frame
    /// draws a decal. True when that changed, and the caller builds the pipelines again
    /// ([`rebuild_pipelines`]): a scene with no decal holds none of it.
    pub fn set_forward_decals(&mut self, draws: bool) -> bool {
        let changed = draws != self.forward_decals_drawn;
        self.forward_decals_drawn = draws;
        changed
    }

    /// Makes the forward-only path's decal array and buffer — a texel until a frame draws a decal —
    /// and returns whether it did, rebuilding every view's group 0 to hold them.
    pub fn ensure_forward_decals(&mut self, device: &wgpu::Device) -> bool {
        if self.forward_decals.is_resident() {
            return false;
        }
        self.forward_decals = crate::decal::ForwardDecals::resident(device);
        let behind = (self.behind_view.clone(), self.behind_depth_view.clone());
        self.set_behind_view(device, Some((&behind.0, &behind.1)));
        true
    }

    /// Whether the forward-only path's lit pipelines carry the rain — `wet`: the scene has a wetness or a
    /// rainfall. True when that changed, and the caller builds the pipelines again ([`rebuild_pipelines`]).
    /// The rain's terms cost a phone a third of its lit pass with no rain at all (Aevum, Adreno 618: the
    /// forward pass 27.4 ms with them, 17.3 without, 2026-11-30); a dry scene now leaves them out.
    pub fn set_forward_rain(&mut self, wet: bool) -> bool {
        let changed = wet != self.forward_rain;
        self.forward_rain = wet;
        changed
    }

    /// Whether the forward-only path's lit pipelines read the irradiance volumes — `lit`: the scene has one,
    /// or a grid was uploaded. True when that changed, and the caller builds the pipelines again
    /// ([`rebuild_pipelines`]): a scene without them pays nothing for them per fragment.
    pub fn set_forward_irradiance(&mut self, lit: bool) -> bool {
        let changed = lit != self.forward_irradiance;
        self.forward_irradiance = lit;
        changed
    }

    /// Has every view's group 0 bind the probes the forward-only path's irradiance volumes are in now: a bake
    /// or an upload may have put them in another buffer. Nothing when it is the one bound.
    #[cfg(gizmo_forward_only)]
    pub fn bind_forward_irradiance(&mut self, device: &wgpu::Device) {
        let probes = self.forward_probes.irradiance.buffers()[0];
        if self.forward_probes.irradiance_bound.as_ref() == Some(probes) {
            return;
        }
        self.forward_probes.irradiance_bound = Some(probes.clone());
        let behind = (self.behind_view.clone(), self.behind_depth_view.clone());
        self.set_behind_view(device, Some((&behind.0, &behind.1)));
    }

    /// Starts a frame's account of what its views need ([`need_forward`](Self::need_forward)).
    pub fn begin_forward_needs(&mut self) {
        self.forward_needs = [self.forward_needs[1], ForwardNeeds::default()];
    }

    /// What the forward-only path's lit pipelines are built for, with a view that needs `view`: all that
    /// any view of this frame or the last one needed. One set of pipelines draws every view, so what goes
    /// is dropped a frame after the last view needed it, and two views that differ — a split screen with a
    /// lamp in one half — do not build them again in turn, which left the lamp dark for as long as it went on.
    #[must_use]
    pub fn need_forward(&mut self, view: ForwardNeeds) -> ForwardNeeds {
        self.forward_needs[1] = self.forward_needs[1].and(view);
        self.forward_needs[0].and(self.forward_needs[1])
    }

    /// The kinds of local light the forward-only path's lit pipelines read — `shape`: this frame's
    /// ([`LightShape::of`]). True when that changed, and the caller builds the pipelines again
    /// ([`rebuild_pipelines`]): a scene pays per fragment only for the kinds of light it has.
    pub fn set_forward_lights(&mut self, shape: LightShape) -> bool {
        let changed = shape != self.forward_lights;
        self.forward_lights = shape;
        changed
    }

    /// Draws the environment cube again if this frame's sky, presets or sun changed what it shows; true if
    /// it did. The forward-only path's lit shader reads the cube. The desktop path works the environment
    /// out per pixel, next to its reflection probes, and has no reason to call this.
    pub fn update_environment(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        uniforms: &crate::gpu_types::SceneUniforms,
    ) -> bool {
        self.env_cube.update(device, queue, encoder, uniforms)
    }

    /// What group 0's environment slot shows: the clouds' cube on the desktop once a sky has had some,
    /// the environment's cube otherwise.
    fn environment_view(&self) -> &wgpu::TextureView {
        self.clouds.view().unwrap_or(self.env_cube.view())
    }

    /// Draws this frame's share of the sky's clouds ([`clouds`](crate::clouds)), once a frame whichever view
    /// asks first. The desktop's: the forward-only path does nothing here.
    pub fn update_clouds(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        frame: &crate::frame_uniforms::SceneFrame,
    ) {
        if self.clouds.update(device, queue, encoder, frame) {
            let behind = (self.behind_view.clone(), self.behind_depth_view.clone());
            self.set_behind_view(device, Some((&behind.0, &behind.1)));
        }
    }

    /// Draws the sea's short waves (`crate::chop`) as they are at `elapsed` seconds, once a game has set
    /// its water. The desktop's: the forward-only path keeps the shader's own.
    #[cfg(not(gizmo_forward_only))]
    pub fn update_chop(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        elapsed: f32,
    ) {
        if self.water.set {
            let wind = crate::water::wind_of(&self.water.water.sea);
            (self.water.chop).update(device, queue, encoder, wind, elapsed);
        }
    }

    /// The water pipelines' group 5.
    #[cfg(not(gizmo_forward_only))]
    #[must_use]
    pub fn chop_group(&self) -> &wgpu::BindGroup {
        &self.water.chop.group
    }

    /// Lights the scene from `map`, reflects it and draws it behind the scene, on the forward-only path,
    /// or gives the sky back with `None`. A map at another size than the cube's makes a new cube, and every
    /// view's group 0 is built again to see it. The desktop path takes a map through its reflection probes.
    pub fn set_environment_map(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        map: Option<&crate::environment::EnvironmentMap>,
    ) {
        if self
            .env_cube
            .set_map(device, queue, encoder, &self.global_bind_group_layout, map)
        {
            let behind = (self.behind_view.clone(), self.behind_depth_view.clone());
            self.set_behind_view(device, Some((&behind.0, &behind.1)));
        }
    }

    /// What draws the environment map behind the scene on the forward-only path, while there is one. Bind
    /// group 0 and draw three vertices.
    pub fn environment_background(&self) -> Option<&wgpu::RenderPipeline> {
        self.env_cube.background()
    }

    /// The pipeline for an unlit draw that is opaque, or `transparent` and blending by alpha.
    /// `discards` says an opaque one may discard; a blended one always may.
    pub fn unlit_for(&self, discards: bool, transparent: bool) -> &MeshPipeline {
        if transparent {
            return &self.core.unlit_blended;
        }
        self.core
            .unlit_keeps
            .as_ref()
            .filter(|_| discards)
            .unwrap_or(&self.core.unlit)
    }

    /// The pipeline for a lit, non-custom draw, on the tier it needs.
    ///
    /// Desktop has one tier. On the forward-only path a phone pays for code whether or not a draw takes
    /// it, and not in proportion to it either (see `shader.wgsl`), so a plain surface has a pipeline of its
    /// own: single-sided and opaque, with no discard in it. A double-sided or blended draw's pipeline
    /// has `DETAILS` already, since its back faces show. `details` asks for them on a single-sided opaque
    /// draw (see [`routing::needs_details`](crate::routing::needs_details)), and `lobes` says the material
    /// uses anisotropy, clear coat or subsurface, which is the tier above.
    pub fn lit_pipeline(
        &self,
        lobes: bool,
        details: bool,
        transparent: bool,
        double_sided: bool,
        mode: crate::components::BlendMode,
    ) -> &MeshPipeline {
        let index = crate::components::BlendMode::VARIANTS
            .iter()
            .position(|m| *m == mode);
        match self.core.lobes.as_ref().filter(|_| lobes) {
            Some(set) => match (transparent, index) {
                (true, Some(i)) => &set.blend[i],
                (true, None) => &set.transparent,
                (false, _) if double_sided => &set.render_double_sided,
                (false, _) => &set.render,
            },
            None => match (transparent, index) {
                (true, Some(i)) => &self.core.blend_lit[i],
                (true, None) => &self.core.transparent,
                (false, _) if double_sided => &self.core.render_double_sided,
                (false, _) => self
                    .core
                    .render_details
                    .as_ref()
                    .filter(|_| details)
                    .unwrap_or(&self.core.render),
            },
        }
    }
}

/// Reflection probes as the forward-only path reads them, on group 0: the captured cube array (a
/// placeholder while there is none), a sampler and the uniform that places them. See
/// [`SceneState::set_forward_reflections`].
pub(crate) struct ForwardProbes {
    #[cfg_attr(not(gizmo_forward_only), allow(dead_code))]
    // Bound on group 0 by the forward-only path alone.
    placeholder: wgpu::TextureView,
    view: Option<wgpu::TextureView>,
    #[cfg_attr(not(gizmo_forward_only), allow(dead_code))]
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    /// What the lit pipelines are built to read.
    pub(crate) shape: ProbeShape,
    /// The irradiance volumes, which the desktop's deferred path has ([`crate::Renderer::irradiance`]).
    #[cfg(gizmo_forward_only)]
    pub(crate) irradiance: crate::irradiance::IrradianceState,
    /// The buffer of their probes that group 0 binds, once it is not the first.
    #[cfg(gizmo_forward_only)]
    irradiance_bound: Option<wgpu::Buffer>,
}

/// Which kinds of reflection probe a scene has, which is what the forward-only path's lit shader is
/// compiled for: `PROBE_BACKGROUND` reads the background probe where the sky would be, and `PROBE_BOXES`
/// blends the boxed ones over that. Neither, and the shader has no probe code at all.
///
/// Frame-constant, so decided when the pipelines are built rather than per fragment: on an Adreno 618 a
/// mirror floor read 107 fps without a probe and 77 with one when the shader asked the uniform every
/// pixel and worked out the sky it then replaced (2026-11-08).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProbeShape {
    pub(crate) background: bool,
    pub(crate) boxes: bool,
    /// Rooms the sky does not light (`ROOMS`, `SceneState::set_forward_interiors`), which are in the
    /// probes' uniform and stand where the sky would, as a probe does.
    pub(crate) rooms: bool,
}

impl ProbeShape {
    /// The shape of `probes`, as many of them as the shader reads.
    pub(crate) fn of(probes: &[crate::irradiance::ReflectionSource]) -> Self {
        let probes = &probes[..probes.len().min(crate::reflection::MAX_PROBES)];
        Self {
            background: probes.iter().any(|p| p.box_half_extents.is_none()),
            boxes: probes.iter().any(|p| p.box_half_extents.is_some()),
            rooms: false,
        }
    }

    /// The shader defs that build a lit shader for it.
    pub(crate) fn defs(self) -> [(&'static str, naga_oil::compose::ShaderDefValue); 3] {
        [
            (
                "PROBE_BACKGROUND",
                naga_oil::compose::ShaderDefValue::Bool(self.background),
            ),
            (
                "PROBE_BOXES",
                naga_oil::compose::ShaderDefValue::Bool(self.boxes),
            ),
            ("ROOMS", naga_oil::compose::ShaderDefValue::Bool(self.rooms)),
        ]
    }
}

/// What a view reads that the forward-only path's lit pipelines are built with or without
/// ([`SceneState::need_forward`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ForwardNeeds {
    /// The sun's shadow ([`SceneState::set_forward_sun_shadows`]).
    pub sun_shadows: bool,
    /// The local lights' shadow layers and cookies ([`SceneState::set_forward_local_light_maps`]).
    pub local_light_maps: bool,
    /// The kinds of local light ([`SceneState::set_forward_lights`]).
    pub lights: LightShape,
}

impl ForwardNeeds {
    /// Both's.
    fn and(self, other: Self) -> Self {
        Self {
            sun_shadows: self.sun_shadows || other.sun_shadows,
            local_light_maps: self.local_light_maps || other.local_light_maps,
            lights: LightShape {
                local: self.lights.local || other.lights.local,
                sized: self.lights.sized || other.lights.sized,
                rect: self.lights.rect || other.lights.rect,
            },
        }
    }
}

/// Which kinds of local light a scene has, which is what the forward-only path's lit shaders are built
/// for (`LOCAL_LIGHTS`, `SIZED_LIGHTS`, `RECT_LIGHTS`) — as they are built for its reflection probes
/// (`ProbeShape`). On an Adreno 618 a branch not taken is not free: a floor under one plain point light
/// read 64 fps with the rectangle's, tube's and sphere's branches compiled in and none of them taken, and
/// 92 without them (2026-11-13). The desktop's are built for every kind, deciding per light.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LightShape {
    /// Any light in the clustered list — a point, a spot, a rectangle or a fill light.
    pub local: bool,
    /// A point or spot light with a source radius, or a tube.
    pub sized: bool,
    /// A rectangle light.
    pub rect: bool,
}

impl LightShape {
    /// The shape of a frame's packed lights (`SceneFrame::lights`, `num_lights` of them live).
    pub fn of(lights: &[crate::gpu_types::LightData]) -> Self {
        let mut shape = Self {
            local: !lights.is_empty(),
            ..Self::default()
        };
        for light in lights {
            let kind = light.params[1] as u32;
            shape.rect |= kind == 3;
            // A tube (a point with a length), or a point or spot with a source radius.
            shape.sized |=
                (kind == 0 && light.params[3] > 0.0) || (kind <= 1 && light.params[2] > 0.0);
        }
        shape
    }

    /// The shader defs that build a lit shader for it.
    pub(crate) fn defs(self) -> [(&'static str, naga_oil::compose::ShaderDefValue); 3] {
        [
            (
                "LOCAL_LIGHTS",
                naga_oil::compose::ShaderDefValue::Bool(self.local),
            ),
            (
                "SIZED_LIGHTS",
                naga_oil::compose::ShaderDefValue::Bool(self.sized),
            ),
            (
                "RECT_LIGHTS",
                naga_oil::compose::ShaderDefValue::Bool(self.rect),
            ),
        ]
    }
}

impl ForwardProbes {
    fn new(device: &wgpu::Device) -> Self {
        let placeholder = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("no reflection probes"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 6,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::CubeArray),
                ..Default::default()
            });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("reflection probes"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let uniform = wgpu::util::DeviceExt::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("reflection probes"),
                contents: bytemuck::cast_slice(&crate::irradiance::reflection_uniform(None)),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            },
        );
        Self {
            placeholder,
            view: None,
            sampler,
            uniform,
            shape: ProbeShape::default(),
            #[cfg(gizmo_forward_only)]
            irradiance: crate::irradiance::IrradianceState::new(device),
            #[cfg(gizmo_forward_only)]
            irradiance_bound: None,
        }
    }

    #[cfg_attr(not(gizmo_forward_only), allow(dead_code))]
    fn view(&self) -> &wgpu::TextureView {
        self.view.as_ref().unwrap_or(&self.placeholder)
    }
}

/// The pipeline that draws `Renderer::sky` behind the scene (`sky_background.wgsl`): into the scene's
/// HDR target at the far plane, depth-tested and not written, as the environment map's is.
fn sky_background(device: &wgpu::Device, global: &wgpu::BindGroupLayout) -> wgpu::RenderPipeline {
    let shader = shaders::load_shader_composed_with(
        device,
        "demo/assets/shaders/sky_background.wgsl",
        include_str!("../shaders/sky_background.wgsl"),
        "Sky Background Shader",
        &[],
    );
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Sky Background Layout"),
        bind_group_layouts: &[Some(global)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Sky Background Pipeline"),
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
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

/// Group 0 for one view: its uniforms and light lists, the frame behind glass, the environment cube and
/// the forward-only path's reflection probes. Every place that builds one goes through here, so a binding
/// cannot be left out of one of them.
fn global_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    label: &str,
    [uniform, table, indices]: [&wgpu::Buffer; 3],
    (behind, behind_depth): (&wgpu::TextureView, &wgpu::TextureView),
    sampler: &wgpu::Sampler,
    environment: &wgpu::TextureView,
    #[cfg_attr(not(gizmo_forward_only), allow(unused_variables))] probes: &ForwardProbes,
    water: &wgpu::Buffer,
    #[cfg_attr(not(gizmo_forward_only), allow(unused_variables))] (sun_shadow, sun_shadow_sampler): (
        &wgpu::TextureView,
        &wgpu::Sampler,
    ),
    #[cfg_attr(not(gizmo_forward_only), allow(unused_variables))] (local_shadow, cookies, decals): (
        &wgpu::TextureView,
        &crate::cookies::CookieTextures,
        &crate::decal::ForwardDecals,
    ),
) -> wgpu::BindGroup {
    #[allow(unused_mut)] // The forward-only path adds to it.
    let mut entries = vec![
        wgpu::BindGroupEntry {
            binding: 0,
            resource: uniform.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 1,
            resource: table.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 2,
            resource: indices.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 3,
            resource: wgpu::BindingResource::TextureView(behind),
        },
        wgpu::BindGroupEntry {
            binding: 4,
            resource: wgpu::BindingResource::Sampler(sampler),
        },
        wgpu::BindGroupEntry {
            binding: 5,
            resource: wgpu::BindingResource::TextureView(environment),
        },
        wgpu::BindGroupEntry {
            binding: 14,
            resource: wgpu::BindingResource::TextureView(behind_depth),
        },
        wgpu::BindGroupEntry {
            binding: 18,
            resource: water.as_entire_binding(),
        },
    ];
    // The reflection probes, the sun's cascades, the local lights' layers and cookies: the forward-only
    // path's only (see `build_layouts`).
    #[cfg(gizmo_forward_only)]
    entries.extend([
        wgpu::BindGroupEntry {
            binding: 6,
            resource: wgpu::BindingResource::TextureView(probes.view()),
        },
        wgpu::BindGroupEntry {
            binding: 7,
            resource: wgpu::BindingResource::Sampler(&probes.sampler),
        },
        wgpu::BindGroupEntry {
            binding: 8,
            resource: probes.uniform.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 9,
            resource: wgpu::BindingResource::TextureView(sun_shadow),
        },
        wgpu::BindGroupEntry {
            binding: 10,
            resource: wgpu::BindingResource::Sampler(sun_shadow_sampler),
        },
        wgpu::BindGroupEntry {
            binding: 11,
            resource: wgpu::BindingResource::TextureView(local_shadow),
        },
        wgpu::BindGroupEntry {
            binding: 12,
            resource: wgpu::BindingResource::TextureView(&cookies.view),
        },
        wgpu::BindGroupEntry {
            binding: 13,
            resource: wgpu::BindingResource::Sampler(&cookies.sampler),
        },
        wgpu::BindGroupEntry {
            binding: 15,
            resource: wgpu::BindingResource::TextureView(&decals.view),
        },
        wgpu::BindGroupEntry {
            binding: 16,
            resource: decals.buffer.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 17,
            resource: wgpu::BindingResource::Sampler(&decals.sampler),
        },
    ]);
    #[cfg(gizmo_forward_only)]
    entries.extend(
        (19..)
            .zip(probes.irradiance.buffers())
            .map(|(binding, buffer)| wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            }),
    );
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &entries,
    })
}

impl SceneState {
    /// The group-0 bind group the next recorded pass should use.
    ///
    /// [`active_view`](Self::active_view) selects it; `None` means the frame's own camera. Every
    /// pass in the engine binds through here, which is what makes setting `active_view` enough.
    ///
    /// # Panics
    ///
    /// If `active_view` names an index that is not in [`views`](Self::views). That is a caller
    /// bug and silently falling back to the wrong camera would render a plausible wrong frame —
    /// exactly the failure this type exists to end.
    #[must_use]
    pub fn view_bind_group(&self) -> &wgpu::BindGroup {
        match self.active() {
            None => &self.global_bind_group,
            Some(v) => &v.bind_group,
        }
    }

    /// The clustered-light table and index list the next recorded pass reads, selected as
    /// [`view_bind_group`](Self::view_bind_group) selects its group: for a pass that binds them in a
    /// group of its own (a lit particle's lights, in its vertex stage).
    #[must_use]
    pub fn view_cluster_buffers(&self) -> (&wgpu::Buffer, &wgpu::Buffer) {
        match self.active() {
            None => (&self.cluster_table_buffer, &self.cluster_index_buffer),
            Some(v) => (&v.cluster_table_buffer, &v.cluster_index_buffer),
        }
    }

    /// The scene-uniform buffer the next recorded pass will read, selected the same way
    /// [`view_bind_group`](Self::view_bind_group) selects its group.
    ///
    /// A pass that writes the camera must write *here*, not to
    /// [`global_uniform_buffer`](Self::global_uniform_buffer) — otherwise setting `active_view`
    /// binds one view's group and fills another view's buffer, which renders the wrong camera
    /// with no error anywhere.
    ///
    /// # Panics
    ///
    /// Same condition as [`view_bind_group`](Self::view_bind_group): an `active_view` that names
    /// no view.
    #[must_use]
    pub fn view_uniform_buffer(&self) -> &wgpu::Buffer {
        match self.active() {
            None => &self.global_uniform_buffer,
            Some(v) => &v.uniform_buffer,
        }
    }

    /// The active view, or `None` for the frame's own camera. The one place that resolves
    /// [`active_view`](Self::active_view), so every selector below agrees about which view is meant.
    fn active(&self) -> Option<&SceneView> {
        self.active_view.map(|i| {
            self.views.get(i).unwrap_or_else(|| {
                panic!(
                    "active_view = Some({i}) but only {} view(s) exist",
                    self.views.len()
                )
            })
        })
    }

    /// The shadow-pass bind group for cascade `i` in the active view.
    ///
    /// Per-view because the cascade split is derived from the *camera's* frustum: two cameras
    /// disagree about where the splits are, and the uniform carrying that is written with
    /// `queue.write_buffer`, which orders against submission rather than recording. The cascade
    /// **texture** is shared — passes run in recording order, so each view's shadow pass rewrites
    /// it just before that view's main pass reads it.
    ///
    /// # Panics
    ///
    /// If `active_view` names no view, or `i` is not a cascade index.
    #[must_use]
    pub fn view_shadow_pass_bind_group(&self, i: usize) -> &wgpu::BindGroup {
        match self.active() {
            None => &self.shadow_pass_bind_groups[i],
            Some(v) => &v.shadow_pass_bind_groups[i],
        }
    }

    /// The cascade light-view-projection buffer for cascade `i` in the active view.
    ///
    /// Write the matrices here, not to [`shadow_cascade_uniform_buffers`](Self::shadow_cascade_uniform_buffers)
    /// — otherwise a view binds its own group and fills the frame's buffer, and the shadow pass
    /// draws with the wrong camera's splits with nothing reporting it.
    ///
    /// # Panics
    ///
    /// Same condition as [`view_shadow_pass_bind_group`](Self::view_shadow_pass_bind_group).
    #[must_use]
    pub fn view_shadow_cascade_buffer(&self, i: usize) -> &wgpu::Buffer {
        match self.active() {
            None => &self.shadow_cascade_uniform_buffers[i],
            Some(v) => &v.shadow_cascade_uniform_buffers[i],
        }
    }

    /// The bind group for local shadow layer `i` in the active view.
    ///
    /// # Panics
    ///
    /// Same condition as [`view_shadow_pass_bind_group`](Self::view_shadow_pass_bind_group), and
    /// when `i` is not below [`MAX_LOCAL_SHADOW_LAYERS`].
    #[must_use]
    pub fn view_local_shadow_pass_bind_group(&self, i: usize) -> &wgpu::BindGroup {
        match self.active() {
            None => &self.local_shadow_pass_bind_groups[i],
            Some(v) => &v.local_shadow_pass_bind_groups[i],
        }
    }

    /// The matrix buffer for local shadow layer `i` in the active view.
    ///
    /// # Panics
    ///
    /// As [`view_local_shadow_pass_bind_group`](Self::view_local_shadow_pass_bind_group).
    #[must_use]
    pub fn view_local_shadow_buffer(&self, i: usize) -> &wgpu::Buffer {
        match self.active() {
            None => &self.local_shadow_uniform_buffers[i],
            Some(v) => &v.local_shadow_uniform_buffers[i],
        }
    }

    /// Gives the sun's cascades `res` texels a side (`ShadowSettings::resolution`) the first frame that
    /// `draws` them, or the first after the resolution changed, rebuilding the shadow group over them,
    /// and returns whether it did. Until then they are a texel a layer (`build_shadow_resources`), so a
    /// scene with no sun, and a path that draws no shadow maps, holds none of their memory (144 MiB at
    /// 3072). They are kept from then on, as the local layers are.
    ///
    /// `rain`: the frame has a rain map (`crate::rain_map`), which is a layer of the same array past the
    /// cascades (`csm::RAIN_LAYER`), and needs it whether or not there is a sun. The array is built again
    /// when the rain comes, and when it has gone and the cascades are drawn, so that a dry scene with a
    /// sun holds no layer for it (36 MiB at 3072); the cascades come with it, and the next shadow pass
    /// draws them anyway.
    pub fn ensure_sun_shadow_maps(
        &mut self,
        device: &wgpu::Device,
        draws: bool,
        res: u32,
        rain: bool,
    ) -> bool {
        let res = res.max(1);
        let layers = crate::csm::shadow_array_layers(rain) as u32;
        let size = self.shadow_depth_texture.size();
        if !(draws || rain) || (size.width == res && size.depth_or_array_layers == layers) {
            return false;
        }
        let (texture, view, layers, rain, sampler) = build_shadow_resources(device, res, rain);
        self.shadow_depth_texture = texture;
        self.shadow_texture_view = view;
        self.shadow_cascade_layer_views = layers;
        self.shadow_rain_layer_view = rain;
        self.shadow_sampler = sampler;
        // The shadow group, and every view's group 0, which holds them too (bindings 9 and 10).
        self.rebuild_light_map_groups(device);
        true
    }

    /// Grows the local shadow array to hold at least `layers` layers (up to
    /// [`MAX_LOCAL_SHADOW_LAYERS`]), rebuilding [`shadow_bind_group`](Self::shadow_bind_group) and every
    /// view's group 0 over it, and returns whether it did. A frame calls it with its plan's layer count
    /// before recording the passes that draw them; it never shrinks. Until a frame plans one the array is
    /// a texel ([`LocalShadowMaps::placeholder`](crate::local_shadows::LocalShadowMaps::placeholder)).
    pub fn ensure_local_shadow_layers(&mut self, device: &wgpu::Device, layers: usize) -> bool {
        let layers = layers.min(MAX_LOCAL_SHADOW_LAYERS);
        if layers == 0
            || (layers <= self.local_shadow_maps.layers()
                && !self.local_shadow_maps.is_placeholder())
        {
            return false;
        }
        self.local_shadow_maps = crate::local_shadows::LocalShadowMaps::new(device, layers as u32);
        self.rebuild_light_map_groups(device);
        true
    }

    /// Makes the cookie array — a texel until a game registers a cookie — and returns whether it did,
    /// rebuilding the groups that hold it. [`Renderer::insert_light_cookie`](crate::Renderer::insert_light_cookie)
    /// and the cookie sync call it.
    pub fn ensure_cookies(&mut self, device: &wgpu::Device) -> bool {
        if self.cookies.is_resident() {
            return false;
        }
        self.cookies = crate::cookies::CookieTextures::new(device);
        self.rebuild_light_map_groups(device);
        true
    }

    /// The shadow group and every view's group 0 again, over the shadow maps and cookies there are now.
    fn rebuild_light_map_groups(&mut self, device: &wgpu::Device) {
        self.shadow_bind_group = shadow_group(
            device,
            &self.shadow_bind_group_layout,
            &self.shadow_texture_view,
            &self.shadow_sampler,
            &self.local_shadow_maps.view,
            &self.cookies,
        );
        let behind = (self.behind_view.clone(), self.behind_depth_view.clone());
        self.set_behind_view(device, Some((&behind.0, &behind.1)));
    }

    /// Grows the active view's instance buffer — the frame's own when no view is active — to hold
    /// at least `needed` instances, rebuilding its bind group, and returns whether it reallocated.
    /// A caller holding the old bind group must re-read it when this returns `true`.
    pub fn ensure_instance_capacity(&mut self, device: &wgpu::Device, needed: usize) -> bool {
        let (layout, none) = (&self.instance_bind_group_layout, &self.no_compact_instances);
        let (buffer, bind_group, capacity) = match self.active_view {
            None => (
                &mut self.instance_buffer,
                &mut self.instance_bind_group,
                &mut self.instance_capacity,
            ),
            Some(i) => {
                let count = self.views.len();
                let v = self.views.get_mut(i).unwrap_or_else(|| {
                    panic!("active_view = Some({i}) but only {count} view(s) exist")
                });
                (
                    &mut v.instance_buffer,
                    &mut v.instance_bind_group,
                    &mut v.instance_capacity,
                )
            }
        };
        if needed <= *capacity {
            return false;
        }
        let new_capacity = if *capacity == 0 {
            needed.max(8_192)
        } else {
            needed.max(*capacity + *capacity / 2).max(*capacity + 4096)
        };
        let label = "instances (grown)";
        (*buffer, *bind_group) = instance_store(device, layout, none, new_capacity, label);
        *capacity = new_capacity;
        true
    }

    /// The group a draw binds its instances with, for instances of the caller's own: `instances`, each an
    /// [`InstanceRaw`](crate::gpu_types::InstanceRaw); or with `copies`, two
    /// [`CompactInstance`](crate::components::CompactInstance)s or more, the one instance whose transform
    /// and material they share: where the shaders read them ([`READS_COMPACT`]).
    pub fn instance_group(
        &self,
        device: &wgpu::Device,
        instances: &wgpu::Buffer,
        copies: Option<&wgpu::Buffer>,
        label: &str,
    ) -> wgpu::BindGroup {
        let layout = &self.instance_bind_group_layout;
        let copies = copies.unwrap_or(&self.no_compact_instances);
        instance_group(device, layout, instances, copies, label)
    }

    /// The instance buffer the active view's draws read — its own, or the frame's (selected as
    /// [`view_bind_group`](Self::view_bind_group) selects): a frame's instances are what its camera
    /// sees, written there by the batcher.
    ///
    /// # Panics
    ///
    /// Same condition as [`view_shadow_pass_bind_group`](Self::view_shadow_pass_bind_group).
    #[must_use]
    pub fn view_instance_buffer(&self) -> &wgpu::Buffer {
        self.active()
            .map_or(&self.instance_buffer, |v| &v.instance_buffer)
    }

    /// [`view_instance_buffer`](Self::view_instance_buffer)'s bind group, for every pass that draws
    /// instances.
    ///
    /// # Panics
    ///
    /// Same condition as [`view_shadow_pass_bind_group`](Self::view_shadow_pass_bind_group).
    #[must_use]
    pub fn view_instance_bind_group(&self) -> &wgpu::BindGroup {
        self.active()
            .map_or(&self.instance_bind_group, |v| &v.instance_bind_group)
    }

    /// How many instances [`view_instance_buffer`](Self::view_instance_buffer) holds.
    ///
    /// # Panics
    ///
    /// Same condition as [`view_shadow_pass_bind_group`](Self::view_shadow_pass_bind_group).
    #[must_use]
    pub fn view_instance_capacity(&self) -> usize {
        self.active()
            .map_or(self.instance_capacity, |v| v.instance_capacity)
    }
}

/// Whether the engine's shaders read a compact set's copies, and its pipelines a compact mesh's vertices,
/// as they are kept ([`MeshInstances::compact`](crate::components::MeshInstances::compact),
/// [`MeshData::compact`](crate::components::MeshData::compact)): on the desktop. The forward-only path's
/// shaders and pipelines are what they were without them, and a set or a mesh is written out for it in
/// full: the phones it is for have drivers that miscompile more than can be seen here, and have not been
/// tried.
pub const READS_COMPACT: bool = !cfg!(gizmo_forward_only);

/// How many bindings the instances' group has: them, and where they are read a compact set's copies.
const INSTANCE_BINDINGS: usize = 1 + READS_COMPACT as usize;

/// The group of `instances`, and of a compact set's `copies` or what stands for none.
fn instance_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    instances: &wgpu::Buffer,
    copies: &wgpu::Buffer,
    label: &str,
) -> wgpu::BindGroup {
    fn entry((binding, buffer): (u32, &wgpu::Buffer)) -> wgpu::BindGroupEntry<'_> {
        wgpu::BindGroupEntry {
            binding,
            resource: buffer.as_entire_binding(),
        }
    }
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[(0, instances), (1, copies)].map(entry)[..INSTANCE_BINDINGS],
    })
}

/// An instance buffer of `capacity` instances and its bind group; `none` stands for a compact set's
/// copies.
fn instance_store(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    none: &wgpu::Buffer,
    capacity: usize,
    label: &str,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (capacity * std::mem::size_of::<crate::InstanceRaw>()) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group = instance_group(device, layout, &buffer, none, label);
    (buffer, bind_group)
}

// ------------------------------------------------------------------
// ANA YÖNETİCİ METOTLAR
// ------------------------------------------------------------------

impl SceneState {
    /// Upload one frame's clustered-light assignment.
    ///
    /// Both buffers are allocated for the worst case, so this only ever writes a prefix and can
    /// never need to grow — which is what keeps `global_bind_group` valid for the life of the
    /// renderer. A cluster whose count is zero is still written: a stale table from an earlier frame
    /// would light fragments from lights that are no longer there.
    ///
    /// `assignment.dropped` is the caller's to report; this is the transport, not the policy.
    /// Uploads the clustered-light assignment **for the active view**.
    ///
    /// Clusters are a view-space grid, so two cameras genuinely disagree about them; this writes
    /// to whichever view [`active_view`](Self::active_view) names, and the group-0 bind group that
    /// view binds reads those same buffers.
    ///
    /// # Panics
    ///
    /// If `active_view` names no view.
    pub fn upload_clusters(
        &self,
        queue: &wgpu::Queue,
        assignment: &crate::clustered::ClusterAssignment,
    ) {
        let (table_buf, index_buf) = match self.active() {
            None => (&self.cluster_table_buffer, &self.cluster_index_buffer),
            Some(v) => (&v.cluster_table_buffer, &v.cluster_index_buffer),
        };
        let table: Vec<u32> = assignment.table.iter().flat_map(|pair| *pair).collect();
        queue.write_buffer(table_buf, 0, bytemuck::cast_slice(&table));
        if !assignment.indices.is_empty() {
            queue.write_buffer(index_buf, 0, bytemuck::cast_slice(&assignment.indices));
        }
    }
}

#[tracing::instrument(skip_all)]
/// Builds every scene pipeline, bind-group layout, shadow target and shared buffer — the whole of
/// [`SceneState`].
pub fn build_scene_pipelines(device: &wgpu::Device, queue: &wgpu::Queue) -> SceneState {
    let global_uniform_buffer = build_global_uniforms(device);
    // A texel a cascade until a frame draws them (`ensure_sun_shadow_maps`).
    let (
        shadow_depth_texture,
        shadow_texture_view,
        shadow_cascade_layer_views,
        shadow_rain_layer_view,
        shadow_sampler,
    ) = build_shadow_resources(device, 1, false);
    // A texel each until a frame draws a local light's shadow, or a game registers a cookie
    // (`ensure_local_shadow_layers`, `ensure_cookies`).
    let local_shadow_maps = crate::local_shadows::LocalShadowMaps::placeholder(device);
    let layouts = build_layouts(device);
    let cookies = crate::cookies::CookieTextures::placeholder(device);

    let (cluster_table_buffer, cluster_index_buffer) = cluster_buffers(device);

    let (behind_fallback, behind_depth_fallback, behind_sampler) = behind_fallbacks(device, queue);
    let env_cube = crate::env_cube::EnvironmentCube::new(device);
    let forward_probes = ForwardProbes::new(device);
    let water = crate::water::WaterState::new(device);
    let sky_background_pipeline = sky_background(device, &layouts.global);
    let forward_decals = crate::decal::ForwardDecals::placeholder(device);
    let global_bind_group = global_group(
        device,
        &layouts.global,
        "global_bind_group",
        [
            &global_uniform_buffer,
            &cluster_table_buffer,
            &cluster_index_buffer,
        ],
        (&behind_fallback, &behind_depth_fallback),
        &behind_sampler,
        env_cube.view(),
        &forward_probes,
        &water.buffer,
        (&shadow_texture_view, &shadow_sampler),
        (&local_shadow_maps.view, &cookies, &forward_decals),
    );

    let shadow_bind_group = shadow_group(
        device,
        &layouts.shadow,
        &shadow_texture_view,
        &shadow_sampler,
        &local_shadow_maps.view,
        &cookies,
    );

    let (shadow_cascade_uniform_buffers, shadow_pass_bind_groups) = shadow_pass_uniforms(
        device,
        &layouts.shadow_pass,
        "Shadow cascade VS uniform",
        "shadow_pass_bind_group_",
    );
    // The cascades' layout: every shadow pass binds the same group 0.
    let (local_shadow_uniform_buffers, local_shadow_pass_bind_groups) = shadow_pass_uniforms(
        device,
        &layouts.shadow_pass,
        "Local shadow VS uniform",
        "local_shadow_pass_bind_group_",
    );

    let (dummy_skeleton_bind_group, identity_joints, no_baked_poses) =
        dummy_skeleton(device, &layouts.skeleton);
    let initial_capacity: usize = 8_192;
    let no_compact_instances = {
        use wgpu::util::DeviceExt;
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("no compact instances"),
            contents: bytemuck::bytes_of(
                &<crate::components::CompactInstance as bytemuck::Zeroable>::zeroed(),
            ),
            usage: wgpu::BufferUsages::STORAGE,
        })
    };
    let (instance_buffer, instance_bind_group) = instance_store(
        device,
        &layouts.instance,
        &no_compact_instances,
        initial_capacity,
        "Instance Buffer",
    );

    let default_vertex = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("the default vertex"),
        contents: bytemuck::bytes_of(&crate::gpu_types::GpuVertex::from(
            &crate::gpu_types::Vertex::default(),
        )),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let wire_color_layout = layouts::wire_color_layout(device);
    let indirect = crate::irradiance::IrradianceState::layout(device);
    let layout_refs = LayoutRefs {
        global: &layouts.global,
        shadow: &layouts.shadow,
        shadow_pass: &layouts.shadow_pass,
        texture: &layouts.texture,
        skeleton: &layouts.skeleton,
        instance: &layouts.instance,
        indirect: &indirect,
        wire_color: &wire_color_layout,
        #[cfg(not(gizmo_forward_only))]
        chop: &water.chop.layout,
    };
    let core_pipelines = build_core_pipelines(
        device,
        &layout_refs,
        ProbeShape::default(),
        false,
        false,
        LightShape::default(),
        false,
        false,
        false,
    );
    let pipelines::ShadowPipelines {
        plain: [shadow_pipeline, shadow_open_pipeline],
        cut_out: shadow_cut_out_pipelines,
    } = build_shadow_pipelines(device, &layout_refs);

    tracing::info!(
        initial_instance_capacity = initial_capacity,
        "[Pipeline] scene render pipelines built (core + shadow + global bind groups)"
    );

    SceneState {
        core: core_pipelines,
        wire_color_layout,
        wire_colors: std::collections::HashMap::new(),
        behind_view: behind_fallback.clone(),
        behind_depth_view: behind_depth_fallback.clone(),
        behind_depth_fallback,
        env_cube,
        clouds: crate::clouds::CloudDome::default(),
        forward_probes,
        water,
        wind: None,
        sky_background_pipeline,
        forward_sun_shadows: false,
        forward_local_light_maps: false,
        forward_lights: LightShape::default(),
        forward_needs: Default::default(),
        forward_rain: false,
        forward_irradiance: false,
        forward_decals_drawn: false,
        forward_built: forward_build::ForwardKey::default(),
        forward_build: None,
        forward_decals,
        forward_decal_spheres: Vec::new(),
        behind_fallback,
        behind_sampler,
        shadow_pipeline,
        shadow_open_pipeline,
        shadow_cut_out_pipelines,
        global_uniform_buffer,
        global_bind_group_layout: layouts.global,
        global_bind_group,
        views: Vec::new(),
        active_view: None,
        cluster_table_buffer,
        cluster_index_buffer,
        shadow_bind_group_layout: layouts.shadow,
        shadow_bind_group,
        shadow_sampler,
        shadow_texture_view,
        shadow_cascade_layer_views,
        shadow_rain_layer_view,
        shadow_depth_texture,
        cookies,
        local_shadow_maps,
        rain_map: crate::rain_map::RainMap::new(device, &layouts.shadow_pass),
        shadow_pass_bind_group_layout: layouts.shadow_pass,
        shadow_cascade_uniform_buffers,
        shadow_pass_bind_groups,
        local_shadow_uniform_buffers,
        local_shadow_pass_bind_groups,
        texture_bind_group_layout: layouts.texture,
        skeleton_bind_group_layout: layouts.skeleton,
        dummy_skeleton_bind_group,
        identity_joints,
        no_baked_poses,
        instance_bind_group_layout: layouts.instance,
        no_compact_instances,
        default_vertex,
        instance_buffer,
        instance_bind_group,
        instance_capacity: initial_capacity,
    }
}

/// The clustered lights' table and index buffers, at the default grid's size.
fn cluster_buffers(device: &wgpu::Device) -> (wgpu::Buffer, wgpu::Buffer) {
    let grid = crate::clustered::ClusterGrid::default();
    let buffer = |label: &str, size| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    };
    (
        buffer("cluster_table", crate::clustered::table_bytes(grid)),
        buffer("cluster_light_indices", crate::clustered::index_bytes(grid)),
    )
}

/// What glass reads until a frame copies what is behind it (`crate::transmission`): a texel of
/// nothing, a texel of depth at the far plane — nothing behind, which `behind_distance` reads as sky
/// — and the sampler.
///
/// The depth texel is cleared to 1.0 by a pass. It was left as made until 2026-11-23, and a texture
/// starts zeroed: 0.0 is the near plane, so a glass draw over the fallback read its volume as the
/// distance back to the camera instead of open sky. (No draw reaches it today — a frame with glass
/// in view builds the real surface first — but the fallback is there for the draw that does.) A
/// pass, because WebGPU does not let a buffer be written into a `Depth32Float` texture.
fn behind_fallbacks(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> (wgpu::TextureView, wgpu::TextureView, wgpu::Sampler) {
    let texel = |label: &str, format: wgpu::TextureFormat, usage: wgpu::TextureUsages| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let colour = texel(
        "nothing behind glass yet",
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureUsages::TEXTURE_BINDING,
    )
    .create_view(&wgpu::TextureViewDescriptor::default());
    let depth = texel(
        "nothing behind glass yet (depth)",
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC,
    )
    .create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("behind glass: the far plane"),
    });
    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("behind glass: the far plane"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &depth,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    }));
    queue.submit(Some(encoder.finish()));
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("behind glass"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    });
    (colour, depth, sampler)
}

/// One shadow pass's vertex uniform per layer — `uniform_label {i}` — and the group 0 that binds
/// it — `group_label{i}` — over `layout`, each starting at the identity.
fn shadow_pass_uniforms<const N: usize>(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform_label: &str,
    group_label: &str,
) -> ([wgpu::Buffer; N], [wgpu::BindGroup; N]) {
    let identity = gizmo_math::Mat4::IDENTITY.to_cols_array_2d();
    let buffers: [wgpu::Buffer; N] = std::array::from_fn(|i| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(&format!("{uniform_label} {i}")),
            contents: bytemuck::bytes_of(&ShadowVsUniform::new(identity, [0.0; 3], 0.0)),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        })
    });
    let groups = std::array::from_fn(|i| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(&format!("{group_label}{i}")),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffers[i].as_entire_binding(),
            }],
        })
    });
    (buffers, groups)
}

/// The skeleton group a mesh with no skin binds: 128 identity bones, and no baked poses — with the
/// two buffers, which other groups share: the bones a crowd's group binds and never reads, the
/// stand-in a live skeleton's binds for baked poses.
fn dummy_skeleton(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
) -> (Arc<wgpu::BindGroup>, Arc<wgpu::Buffer>, Arc<wgpu::Buffer>) {
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Dummy Skeleton Buffer"),
        contents: bytemuck::cast_slice(&[gizmo_math::Mat4::IDENTITY.to_cols_array_2d(); 128]),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let baked = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("No Baked Poses"),
        contents: bytemuck::cast_slice(&[gizmo_math::Mat4::IDENTITY.to_cols_array_2d()]),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let group = Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("dummy_skeleton_bind_group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: baked.as_entire_binding(),
            },
        ],
    }));
    (group, Arc::new(buffer), Arc::new(baked))
}

/// The lit shaders' shadow group: the cascades, the comparison sampler, the local shadow array and
/// the cookies, in binding order.
fn shadow_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    cascades: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    local: &wgpu::TextureView,
    cookies: &crate::cookies::CookieTextures,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(cascades),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(local),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&cookies.view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(&cookies.sampler),
            },
        ],
        label: Some("shadow_bind_group"),
    })
}

/// The layouts a [`SceneState`] was built with, as the pipeline builders take them. `indirect` is the
/// irradiance volume's group layout, which the scene does not keep.
fn layout_refs<'a>(scene: &'a SceneState, indirect: &'a wgpu::BindGroupLayout) -> LayoutRefs<'a> {
    LayoutRefs {
        global: &scene.global_bind_group_layout,
        shadow: &scene.shadow_bind_group_layout,
        shadow_pass: &scene.shadow_pass_bind_group_layout,
        texture: &scene.texture_bind_group_layout,
        skeleton: &scene.skeleton_bind_group_layout,
        instance: &scene.instance_bind_group_layout,
        indirect,
        wire_color: &scene.wire_color_layout,
        #[cfg(not(gizmo_forward_only))]
        chop: &scene.water.chop.layout,
    }
}

/// The layout a lit forward pipeline has on this path, for one built outside this module: a game's
/// surface ([`SurfaceMaterial`](crate::custom_material::SurfaceMaterial)).
pub(crate) fn lit_pipeline_layout(
    device: &wgpu::Device,
    scene: &SceneState,
) -> wgpu::PipelineLayout {
    let indirect = crate::irradiance::IrradianceState::layout(device);
    pipelines::lit_pipeline_layout(device, &layout_refs(scene, &indirect))
}

#[tracing::instrument(skip_all)]
/// Recompiles every shader and rebuilds every pipeline in place, keeping the existing buffers,
/// textures and bind groups — what [`Renderer::rebuild_shaders`](crate::Renderer::rebuild_shaders)
/// calls on a hot reload.
pub fn rebuild_pipelines(renderer: &mut crate::Renderer) {
    use crate::post_process::ReducedExposure;
    let device = &renderer.device;
    let post_shader =
        crate::post_process::post_shader_module(device, ReducedExposure::of(&renderer.post));

    // Geçici LayoutRefs tutucusu, render pipeline'ı için mevcut layoutları referans alır
    let indirect = crate::irradiance::IrradianceState::layout(device);
    let layouts = layout_refs(&renderer.scene, &indirect);

    let core_pipelines = build_core_pipelines(
        device,
        &layouts,
        renderer.scene.forward_probes.shape,
        renderer.scene.forward_sun_shadows,
        renderer.scene.forward_local_light_maps,
        renderer.scene.forward_lights,
        renderer.scene.forward_decals_drawn,
        renderer.scene.forward_rain,
        renderer.scene.forward_irradiance,
    );
    let pipelines::ShadowPipelines {
        plain: [shadow_pipeline, shadow_open_pipeline],
        cut_out: shadow_cut_out_pipelines,
    } = build_shadow_pipelines(device, &layouts);
    renderer.scene.core = core_pipelines;
    // (built for what the scene asks now: a build off the frame for an older key is let go, once it
    // is done — `ForwardBuild`'s `Drop`)
    renderer.scene.forward_built = renderer.scene.forward_key();
    renderer.scene.forward_build = None;
    renderer.scene.shadow_pipeline = shadow_pipeline;
    renderer.scene.shadow_open_pipeline = shadow_open_pipeline;
    renderer.scene.shadow_cut_out_pipelines = shadow_cut_out_pipelines;

    crate::post_process::rebuild_post_pipelines(renderer, &post_shader);

    // Text's two pipelines, rebuilt from the same disk-first source as everything above — without
    // this, `text.wgsl` is the one shader in the engine that hot reload silently ignores. The
    // fonts and the rasterised glyphs are kept; only the pipelines are replaced.
    if let Some(text) = renderer.text.as_mut() {
        text.rebuild_pipelines(
            &renderer.device,
            &renderer.scene.global_bind_group_layout,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureFormat::Depth32Float,
        );
    }
    if let Some(sprites) = renderer.sprites.as_mut() {
        sprites.rebuild_pipelines(
            &renderer.device,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureFormat::Depth32Float,
        );
    }
    // The deferred path's own, and then every game surface, which is composed from both: a surface
    // that kept its pipelines would be drawn by the old shaders beside everything drawn by the new.
    if let Some(deferred) = renderer.deferred.as_mut() {
        deferred.rebuild_pipelines(&renderer.device, &renderer.scene);
    }
    renderer.custom_materials.rebuild_surfaces(
        &renderer.device,
        &renderer.scene,
        renderer.deferred.as_ref(),
    );
    tracing::info!("[Pipeline] core + shadow + deferred + post-process + text + sprite + surface pipelines rebuilt");
}

#[cfg(test)]
mod tests {
    /// The depth glass reads before a frame has copied what is behind it is the far plane: nothing
    /// behind, which `behind_distance` reads as open sky. It was a texture left as made, and a texture
    /// starts zeroed — the near plane, 0.0, read back on the old code.
    #[test]
    fn the_glass_depth_fallback_is_the_far_plane() {
        let _gpu = crate::test_gpu::gpu_lock();
        pollster::block_on(async {
            #[cfg(not(gizmo_forward_only))]
            let device = crate::test_gpu::headless_native_device().await;
            #[cfg(gizmo_forward_only)]
            let device = crate::test_gpu::headless_device().await;
            let Some((device, queue)) = device else {
                eprintln!("skipped: no GPU");
                return;
            };
            let scene = build_scene_pipelines(&device, &queue);
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("the fallback's texel"),
                size: 256,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: scene.behind_depth_fallback.texture(),
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::DepthOnly,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &staging,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(256),
                        rows_per_image: Some(1),
                    },
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            queue.submit(Some(encoder.finish()));
            let slice = staging.slice(..);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            let _ = device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            });
            rx.recv().expect("mapped").expect("mapped");
            let depth = f32::from_le_bytes(
                slice.get_mapped_range().expect("the range")[..4]
                    .try_into()
                    .expect("four bytes"),
            );
            assert_eq!(depth, 1.0, "the fallback is the far plane");
        });
    }

    /// **The forward-only path's lit shader carries only the kinds of local light a scene has.** On an
    /// Adreno 618 a floor under one plain point light read 64 fps with the rectangle's, tube's and sphere's
    /// lighting compiled in and none taken, 92 without them, and a scene with no local light pays for the
    /// loop and its cluster lookup the same way. The desktop's shader has every kind.
    #[test]
    fn the_web_shader_carries_only_the_kinds_of_light_a_scene_has() {
        use super::shaders::{compose_wgsl, native_render_defs, web_render_defs};
        use naga_oil::compose::ShaderDefValue::Bool;
        let src = include_str!("../shaders/shader.wgsl");
        let compose = |kinds: &[&str]| {
            let mut defs = web_render_defs();
            for kind in kinds {
                defs.insert(kind.to_string(), Bool(true));
            }
            compose_wgsl(src, "shader.wgsl", defs)
        };
        let has = |wgsl: &str, f: &str| wgsl.contains(&format!("fn {f}"));
        let none = compose(&[]);
        let plain = compose(&["LOCAL_LIGHTS"]);
        let sized = compose(&["LOCAL_LIGHTS", "SIZED_LIGHTS"]);
        let rect = compose(&["LOCAL_LIGHTS", "RECT_LIGHTS"]);
        let desktop = compose_wgsl(src, "shader.wgsl", native_render_defs());
        assert!(
            !has(&none, "gizmo_cluster_index") && !none.contains("cluster_light_indices["),
            "no light, no loop"
        );
        assert!(
            has(&plain, "gizmo_cluster_index") && has(&plain, "light_falloff"),
            "a light, its loop"
        );
        for (wgsl, label, sphere, rectangle) in [
            (&plain, "plain lights", false, false),
            (&sized, "sized sources", true, false),
            (&rect, "rectangles", false, true),
            (&desktop, "the desktop", true, true),
        ] {
            assert_eq!(
                has(wgsl, "compute_sphere_lighting"),
                sphere,
                "{label}: the sphere's lighting"
            );
            assert_eq!(
                has(wgsl, "compute_tube_lighting"),
                sphere,
                "{label}: the tube's lighting"
            );
            assert_eq!(
                has(wgsl, "compute_rect_lighting"),
                rectangle,
                "{label}: the rectangle's lighting"
            );
        }
    }

    /// The kinds a frame's packed lights are: a plain point, a spot with a source radius, a tube (a point
    /// with a length), a rectangle and a fill light (directional, in the list).
    #[test]
    fn a_frames_lights_have_the_shape_of_their_kinds() {
        use crate::gpu_types::LightData;
        let light = |kind: f32, radius: f32, w: f32| LightData {
            position: [0.0; 4],
            color: [1.0; 4],
            direction: [0.0, -1.0, 0.0, 0.9],
            params: [0.8, kind, radius, w],
        };
        let shape = |lights: &[LightData]| LightShape::of(lights);
        assert_eq!(shape(&[]), LightShape::default());
        assert_eq!(
            shape(&[light(0.0, 0.0, 0.0)]),
            LightShape {
                local: true,
                sized: false,
                rect: false
            }
        );
        assert_eq!(
            shape(&[light(2.0, 0.0, 0.0)]),
            LightShape {
                local: true,
                sized: false,
                rect: false
            },
            "a fill light"
        );
        // A spot's `w` is its cookie, not a length.
        assert_eq!(
            shape(&[light(1.0, 0.0, 3.0)]),
            LightShape {
                local: true,
                sized: false,
                rect: false
            },
            "a cookie"
        );
        assert!(
            shape(&[light(1.0, 0.1, 0.0)]).sized,
            "a spot with a source radius"
        );
        assert!(shape(&[light(0.0, 0.0, 1.5)]).sized, "a tube");
        assert_eq!(
            shape(&[light(3.0, 0.5, 0.25)]),
            LightShape {
                local: true,
                sized: false,
                rect: true
            },
            "a rectangle's zw are its size"
        );
        assert_eq!(
            shape(&[
                light(0.0, 0.0, 0.0),
                light(3.0, 0.5, 0.25),
                light(0.0, 0.2, 0.0)
            ]),
            LightShape {
                local: true,
                sized: true,
                rect: true
            },
        );
    }

    /// **The forward-only path's plain lit shader carries no anisotropy, clear coat or subsurface.**
    /// An Adreno 618 pays for those branches even when no material takes them: 20 fps against 43,
    /// drawing a cube and a floor. Only a phone can measure that, so this holds the cause in place.
    #[test]
    fn the_plain_web_shader_leaves_the_lobes_out_and_the_variant_has_them() {
        use super::shaders::{compose_wgsl, native_render_defs, web_render_defs};
        use naga_oil::compose::ShaderDefValue::Bool;
        let src = include_str!("../shaders/shader.wgsl");
        let lobes = [
            "compute_direct_lighting_anisotropic",
            "layer_clear_coat",
            "subsurface_light",
        ];
        // The builtin, not the word: `gizmo::surface::SurfaceInput` has a field of that name, and an
        // unused type is no code.
        let details = [
            "@builtin(front_facing)",
            "discard",
            "dielectric_f0",
            "instance_keeps",
        ];
        let plain = compose_wgsl(src, "shader.wgsl", web_render_defs());
        let mut defs = web_render_defs();
        defs.insert("DETAILS".to_string(), Bool(true));
        let with_details = compose_wgsl(src, "shader.wgsl", defs.clone());
        defs.insert("LOBES".to_string(), Bool(true));
        let with_lobes = compose_wgsl(src, "shader.wgsl", defs);
        let desktop = compose_wgsl(src, "shader.wgsl", native_render_defs());
        for lobe in lobes {
            assert!(!plain.contains(lobe), "the plain web shader has {lobe}");
            assert!(!with_details.contains(lobe), "the details tier has {lobe}");
            assert!(with_lobes.contains(lobe), "the web variant lost {lobe}");
            assert!(desktop.contains(lobe), "the desktop shader lost {lobe}");
        }
        for detail in details {
            assert!(
                !plain.contains(detail),
                "a plain surface pays for {detail} on a phone"
            );
            assert!(
                with_details.contains(detail),
                "the details tier lost {detail}"
            );
            assert!(with_lobes.contains(detail), "the lobes tier lost {detail}");
            assert!(desktop.contains(detail), "the desktop shader lost {detail}");
        }
        // The entry points a blended draw needs are in every tier that draws one.
        assert!(with_details.contains("fs_additive") && !plain.contains("fs_additive"));

        let unlit = include_str!("../shaders/unlit.wgsl");
        assert!(!compose_wgsl(unlit, "unlit.wgsl", web_render_defs()).contains("discard"));
        let mut defs = web_render_defs();
        defs.insert("KEEPS".to_string(), Bool(true));
        assert!(compose_wgsl(unlit, "unlit.wgsl", defs).contains("discard"));
        assert!(compose_wgsl(unlit, "unlit.wgsl", native_render_defs()).contains("discard"));
    }

    use super::*;

    /// The core WGSL shaders must compile with naga on a headless device.
    /// This checks that edits to shader.wgsl/gbuffer.wgsl (the skinned-normal inverse-transpose
    /// and the like) have not made the WGSL invalid. Skipped gracefully when there is no GPU
    /// adapter.
    ///
    /// **Passing does NOT mean the shader compiles on every backend — and that cost something
    /// once.** What happens here is a `create_shader_module`: naga validates the WGSL. Real
    /// compilation finishes when naga has emitted the target language (HLSL on D3D12) and *that*
    /// language's compiler (FXC) accepts it — and that compiler has constraints this layer knows
    /// nothing about. On 2026-08-14 the shadow PCF loop called `textureSampleCompare` — an
    /// implicit derivative — inside a conditional branch. Flawless by WGSL, but to FXC a
    /// *"gradient instruction used in a loop with varying iteration"*, and **the deferred
    /// lighting pipeline could not be created at all on Windows**: on D3D12 the engine drew
    /// nothing. A defect this test stayed green through for nine months.
    ///
    /// The only thing that catches backend-specific compilation is a test that actually
    /// **creates a pipeline** on that backend: `gizmo`'s `golden_render_tests`, which drive three
    /// different backends across CI's three platforms. The list here is a type check; the list
    /// there is coverage.
    #[test]
    fn core_shaders_compile() {
        // Bu test kendi wgpu cihazını kuruyor. Guard testin TAMAMI boyunca tutulur —
        // yalnız yaratımı serileştirmek ölçüldü ve yetmedi (bkz. `crate::test_gpu`).
        let _gpu = crate::test_gpu::gpu_lock();
        pollster::block_on(async {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::all(),
                flags: wgpu::InstanceFlags::default(),
                memory_budget_thresholds: Default::default(),
                backend_options: Default::default(),
                display: None,
            });
            let Ok(adapter) = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    ..Default::default()
                })
                .await
            else {
                tracing::info!("No GPU adapter; skipping core_shaders_compile.");
                return;
            };
            let Ok((device, _queue)) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    // shader.wgsl group(4) kullanıyor → renderer'ın gerçek limitiyle eşle.
                    required_limits: wgpu::Limits {
                        max_bind_groups: 6,
                        ..wgpu::Limits::default()
                    },
                    ..Default::default()
                })
                .await
            else {
                return;
            };

            // Motorun standalone modül olarak yüklediği render/post-process shader'ları.
            // (fluid_*/kernels/fluid_bindings concatenate edilen fragmanlar — hariç.)
            let post = crate::post_process::post_shader_source(
                include_str!("../shaders/post_common.wgsl"),
                include_str!("../shaders/post_process.wgsl"),
            );
            use crate::post_process::ReducedExposure::{Auto, Camera, Local};
            let [post_reduced, post_adapting, post_local] =
                [Camera, Auto, Local].map(crate::post_process::reduced_shader_source);
            let shaders: &[(&str, &str)] = &[
                ("shader.wgsl", include_str!("../shaders/shader.wgsl")),
                ("gbuffer.wgsl", include_str!("../shaders/gbuffer.wgsl")),
                (
                    "deferred_lighting.wgsl",
                    include_str!("../shaders/deferred_lighting.wgsl"),
                ),
                ("env_bake.wgsl", include_str!("../shaders/env_bake.wgsl")),
                (
                    "environment_sky.wgsl",
                    include_str!("../shaders/environment_sky.wgsl"),
                ),
                ("post_process.wgsl", post.as_str()),
                ("post_process_wasm.wgsl", post_reduced.as_str()),
                ("post_process_wasm.wgsl, adapting", post_adapting.as_str()),
                ("post_process_wasm.wgsl, local", post_local.as_str()),
                ("ssao.wgsl", include_str!("../shaders/ssao.wgsl")),
                ("ssao_blur.wgsl", include_str!("../shaders/ssao_blur.wgsl")),
                ("ssr.wgsl", include_str!("../shaders/ssr.wgsl")),
                ("ssr_apply.wgsl", include_str!("../shaders/ssr_apply.wgsl")),
                ("ssr_blur.wgsl", include_str!("../shaders/ssr_blur.wgsl")),
                (
                    "ssr_prepare.wgsl",
                    include_str!("../shaders/ssr_prepare.wgsl"),
                ),
                ("ssgi.wgsl", include_str!("../shaders/ssgi.wgsl")),
                ("ssgi_blur.wgsl", include_str!("../shaders/ssgi_blur.wgsl")),
                (
                    "ssgi_apply.wgsl",
                    include_str!("../shaders/ssgi_apply.wgsl"),
                ),
                ("taa.wgsl", include_str!("../shaders/taa.wgsl")),
                ("fxaa.wgsl", include_str!("../shaders/fxaa.wgsl")),
                (
                    "volumetric.wgsl",
                    include_str!("../shaders/volumetric.wgsl"),
                ),
                (
                    "volumetric_apply.wgsl",
                    include_str!("../shaders/volumetric_apply.wgsl"),
                ),
                ("sky.wgsl", include_str!("../shaders/sky.wgsl")),
                ("backdrop.wgsl", include_str!("../shaders/backdrop.wgsl")),
                ("unlit.wgsl", include_str!("../shaders/unlit.wgsl")),
                ("baked_lit.wgsl", include_str!("../shaders/baked_lit.wgsl")),
                ("grid.wgsl", include_str!("../shaders/grid.wgsl")),
                ("water.wgsl", include_str!("../shaders/water.wgsl")),
                (
                    "planar_mirror.wgsl",
                    include_str!("../shaders/planar_mirror.wgsl"),
                ),
                ("shadow.wgsl", include_str!("../shaders/shadow.wgsl")),
                ("decal.wgsl", include_str!("../shaders/decal.wgsl")),
                (
                    "debug_lines.wgsl",
                    include_str!("../shaders/debug_lines.wgsl"),
                ),
                ("mipmap.wgsl", include_str!("../shaders/mipmap.wgsl")),
                // Self-contained compute shaders (own bindings inline). The fluid
                // shaders (spatial_hash/fluid_compute) share bindings via
                // fluid_bindings.wgsl so they are validated by the gpu_fluid
                // dispatch test instead; fem_compute/particle_compute by their own
                // GPU tests.
                (
                    "physics_compute.wgsl",
                    include_str!("../shaders/physics_compute.wgsl"),
                ),
                (
                    "physics_culling.wgsl",
                    include_str!("../shaders/physics_culling.wgsl"),
                ),
                (
                    "physics_debug.wgsl",
                    include_str!("../shaders/physics_debug.wgsl"),
                ),
                // Loaded via create_shader_module in gpu_physics/gpu_particles (not in the
                // golden render test's pipelines), so validate their naga_oil composition
                // here — this test auto-composes any src containing `#import`.
                (
                    "physics_render.wgsl",
                    include_str!("../shaders/physics_render.wgsl"),
                ),
                (
                    "particle_render.wgsl",
                    include_str!("../shaders/particle_render.wgsl"),
                ),
                ("text.wgsl", include_str!("../shaders/text.wgsl")),
            ];

            // Shaders that go through the wasm `load_shader_composed_web` path: validate BOTH
            // the native and web shader-def variants here so the web build (no browser in CI)
            // is verified — the web variant strips `#ifdef SHADOWS` and remaps
            // `@group(#{SKELETON_GROUP/INSTANCE_GROUP})`, which is exactly where a bad #ifdef
            // (e.g. a shadow binding used outside the guard) would surface as an undefined id.
            let web_path = [
                "shader.wgsl",
                "unlit.wgsl",
                "baked_lit.wgsl",
                "water.wgsl",
                "sky.wgsl",
                "backdrop.wgsl",
                "grid.wgsl",
                "env_bake.wgsl",
                "environment_sky.wgsl",
            ];

            let mut failures: Vec<String> = Vec::new();
            for (name, src) in shaders {
                // Shaders that `#import gizmo::common` (or use `#ifdef`/`#{...}`) are
                // naga_oil-composed before validation; new migrations are picked up
                // automatically. Compose under the NATIVE defs, and additionally under the WEB
                // defs for shaders on the web path.
                let mut variants: Vec<(&str, String)> = Vec::new();
                if src.contains("#import") || src.contains("#ifdef") || src.contains("#{") {
                    variants.push((
                        "native",
                        shaders::compose_wgsl(src, name, shaders::native_render_defs()),
                    ));
                    if web_path.contains(name) {
                        variants.push((
                            "web",
                            shaders::compose_wgsl(src, name, shaders::web_render_defs()),
                        ));
                    }
                    if *name == "unlit.wgsl" {
                        let mut defs = shaders::web_render_defs();
                        defs.insert(
                            "KEEPS".to_string(),
                            naga_oil::compose::ShaderDefValue::Bool(true),
                        );
                        variants.push(("web keeps", shaders::compose_wgsl(src, name, defs)));
                    }
                    if *name == "shader.wgsl" {
                        // Every `ProbeShape` a scene can have, plain and with every tier.
                        for (label, shape) in [
                            ("background probe", ["PROBE_BACKGROUND"].as_slice()),
                            ("boxed probes", ["PROBE_BOXES"].as_slice()),
                            ("rooms", ["ROOMS"].as_slice()),
                            (
                                "rooms and a background probe",
                                ["PROBE_BACKGROUND", "ROOMS"].as_slice(),
                            ),
                            (
                                "both kinds of probe",
                                ["PROBE_BACKGROUND", "PROBE_BOXES"].as_slice(),
                            ),
                        ] {
                            let mut probes = shaders::web_render_defs();
                            for def in shape {
                                probes.insert(
                                    def.to_string(),
                                    naga_oil::compose::ShaderDefValue::Bool(true),
                                );
                            }
                            variants
                                .push((label, shaders::compose_wgsl(src, name, probes.clone())));
                            for tier in ["DETAILS", "LOBES", "TRANSMISSION"] {
                                probes.insert(
                                    tier.to_string(),
                                    naga_oil::compose::ShaderDefValue::Bool(true),
                                );
                            }
                            variants.push((label, shaders::compose_wgsl(src, name, probes)));
                        }
                        // And with the irradiance volumes, alone and with every tier.
                        let mut volumes = shaders::web_render_defs();
                        for (label, tiers) in [
                            ("web with irradiance volumes", [].as_slice()),
                            (
                                "web with irradiance volumes and every tier",
                                ["DETAILS", "LOBES", "TRANSMISSION", "DECALS"].as_slice(),
                            ),
                        ] {
                            for def in ["IRRADIANCE"].iter().chain(tiers) {
                                volumes.insert(
                                    def.to_string(),
                                    naga_oil::compose::ShaderDefValue::Bool(true),
                                );
                            }
                            variants
                                .push((label, shaders::compose_wgsl(src, name, volumes.clone())));
                        }
                        let mut sun = shaders::web_render_defs();
                        sun.insert(
                            "SUN_SHADOWS".to_string(),
                            naga_oil::compose::ShaderDefValue::Bool(true),
                        );
                        variants.push((
                            "web with the sun's shadow",
                            shaders::compose_wgsl(src, name, sun.clone()),
                        ));
                        sun.insert(
                            "LOBES".to_string(),
                            naga_oil::compose::ShaderDefValue::Bool(true),
                        );
                        sun.insert(
                            "DETAILS".to_string(),
                            naga_oil::compose::ShaderDefValue::Bool(true),
                        );
                        variants.push((
                            "web with lobes and the sun's shadow",
                            shaders::compose_wgsl(src, name, sun),
                        ));
                        // The local lights' kinds, each alone.
                        for kind in ["LOCAL_LIGHTS", "SIZED_LIGHTS", "RECT_LIGHTS"] {
                            let mut defs = shaders::web_render_defs();
                            defs.insert(
                                "LOCAL_LIGHTS".to_string(),
                                naga_oil::compose::ShaderDefValue::Bool(true),
                            );
                            defs.insert(
                                kind.to_string(),
                                naga_oil::compose::ShaderDefValue::Bool(true),
                            );
                            variants.push((
                                "web with a kind of local light",
                                shaders::compose_wgsl(src, name, defs),
                            ));
                        }
                        // The local lights' layers and cookies, alone and with everything else.
                        let mut local = shaders::web_render_defs();
                        local.insert(
                            "LOCAL_LIGHTS".to_string(),
                            naga_oil::compose::ShaderDefValue::Bool(true),
                        );
                        local.insert(
                            "LOCAL_LIGHT_MAPS".to_string(),
                            naga_oil::compose::ShaderDefValue::Bool(true),
                        );
                        variants.push((
                            "web with the local lights' maps",
                            shaders::compose_wgsl(src, name, local.clone()),
                        ));
                        for def in [
                            "SUN_SHADOWS",
                            "DETAILS",
                            "LOBES",
                            "TRANSMISSION",
                            "SIZED_LIGHTS",
                            "RECT_LIGHTS",
                        ] {
                            local.insert(
                                def.to_string(),
                                naga_oil::compose::ShaderDefValue::Bool(true),
                            );
                        }
                        variants.push((
                            "web glass with every shadow",
                            shaders::compose_wgsl(src, name, local),
                        ));
                        let mut defs = shaders::web_render_defs();
                        defs.insert(
                            "DETAILS".to_string(),
                            naga_oil::compose::ShaderDefValue::Bool(true),
                        );
                        variants.push((
                            "web with details",
                            shaders::compose_wgsl(src, name, defs.clone()),
                        ));
                        defs.insert(
                            "LOBES".to_string(),
                            naga_oil::compose::ShaderDefValue::Bool(true),
                        );
                        variants.push((
                            "web with lobes",
                            shaders::compose_wgsl(src, name, defs.clone()),
                        ));
                        defs.insert(
                            "TRANSMISSION".to_string(),
                            naga_oil::compose::ShaderDefValue::Bool(true),
                        );
                        variants.push(("web glass", shaders::compose_wgsl(src, name, defs)));
                        let mut defs = shaders::native_render_defs();
                        defs.insert(
                            "TRANSMISSION".to_string(),
                            naga_oil::compose::ShaderDefValue::Bool(true),
                        );
                        variants.push(("native glass", shaders::compose_wgsl(src, name, defs)));
                    }
                } else {
                    variants.push(("raw", src.to_string()));
                }
                for (variant, final_src) in &variants {
                    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
                    let _module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                        label: Some(name),
                        source: wgpu::ShaderSource::Wgsl(final_src.as_str().into()),
                    });
                    if let Some(err) = scope.pop().await {
                        failures.push(format!("{name} [{variant}]: {err:?}"));
                    }
                }
            }
            assert!(
                failures.is_empty(),
                "WGSL doğrulaması başarısız shader('lar):\n{}",
                failures.join("\n")
            );
        });
    }

    #[test]
    fn test_dynamic_instance_buffer_resize() {
        // Bu test kendi wgpu cihazını kuruyor. Guard testin TAMAMI boyunca tutulur —
        // yalnız yaratımı serileştirmek ölçüldü ve yetmedi (bkz. `crate::test_gpu`).
        let _gpu = crate::test_gpu::gpu_lock();
        pollster::block_on(async {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::all(),
                flags: wgpu::InstanceFlags::default(),
                memory_budget_thresholds: Default::default(),
                backend_options: Default::default(),
                display: None,
            });

            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    ..Default::default()
                })
                .await;

            let adapter = match adapter {
                Ok(a) => a,
                Err(_) => {
                    tracing::info!(
                        "No suitable GPU adapter found for headless test. Skipping wgpu test."
                    );
                    return;
                }
            };

            // Wireframe pipeline requires POLYGON_MODE_LINE
            let adapter_features = adapter.features();
            if !adapter_features.contains(wgpu::Features::POLYGON_MODE_LINE) {
                tracing::info!(
                    "GPU adapter does not support POLYGON_MODE_LINE. Skipping pipeline test."
                );
                return;
            }

            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    required_features: wgpu::Features::POLYGON_MODE_LINE,
                    required_limits: wgpu::Limits {
                        max_bind_groups: 6,
                        ..wgpu::Limits::default()
                    },
                    label: None,
                    experimental_features: wgpu::ExperimentalFeatures::default(),
                    memory_hints: wgpu::MemoryHints::default(),
                    trace: wgpu::Trace::Off,
                })
                .await
                .unwrap();

            // Sahnemizi kur, default capacity 8_192 olmali!
            let mut scene_state = build_scene_pipelines(&device, &queue);
            assert_eq!(scene_state.instance_capacity, 8_192);

            // Daha kucuk bir obje listesi istenirse buyumez.
            let grew = scene_state.ensure_instance_capacity(&device, 100);
            assert!(!grew, "Buffer should not grow if capacity is enough");
            assert_eq!(scene_state.instance_capacity, 8_192);

            // Mevcudun disine ciktiginda (Ornegin 10_000) 1.5 katina grow eder.
            let grew2 = scene_state.ensure_instance_capacity(&device, 10_000);
            assert!(grew2, "Buffer should grow since needed > capacity");
            assert_eq!(scene_state.instance_capacity, 12_288);

            // Gercek byte miktarinin da artmis oldugundan emin olalim.
            let expected_bytes = (12_288 * std::mem::size_of::<crate::InstanceRaw>()) as u64;
            assert_eq!(scene_state.instance_buffer.size(), expected_bytes);

            // Yeniden mevcut sinirlar icinde kaldiginda grow etmez
            let grew3 = scene_state.ensure_instance_capacity(&device, 12_000);
            assert!(!grew3, "Buffer should not grow if capacity is enough");
            assert_eq!(scene_state.instance_capacity, 12_288);
        });
    }
}
