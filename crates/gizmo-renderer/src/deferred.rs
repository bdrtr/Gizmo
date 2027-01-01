use crate::components::Impostor;
use crate::pipeline::{MeshPipeline, SceneState};

/// The impostors' fragment shaders in `gbuffer.wgsl`, the sphere's and the cylinder's: they write their
/// depth, but none nearer than their quad's, and are allowed an early depth test where the device has one
/// (`pipeline::shaders::load_shader_composed_early_depth`).
pub(crate) const IMPOSTOR_FRAGMENTS: [&str; 2] = ["fs_sphere", "fs_cylinder"];

// Single source of truth for the deferred G-buffer render-target formats.
//
// These are a TIGHT coupling, not a style preference: the G-buffer textures and
// *every* pipeline that renders into them (the geometry pass here, plus decals,
// forward blends, etc.) must declare an identical `ColorTargetState.format`, or
// wgpu aborts the whole frame with a validation error the instant that pipeline
// is drawn. A stray `Rgba16Float` on the decal pipeline caused exactly that
// crash (see decal.rs). Reference these constants instead of the raw literals so
// the formats can never silently drift apart again.
// Albedo is **sRGB**, and the difference is not cosmetic. What is written here is linear light,
// and linear 8-bit spends its codes where the eye has least: the perceptual range 0–32/255 gets
// **4 codes** in a linear target against 32 in an sRGB one, and the first linear code already
// sits at a perceptual 12.7/255. Measured through the real pipeline, albedo 0.004 and 0.0045
// rendered **byte-identically** before this changed. That range is not a corner case for this
// engine — its flagship level is a night city whose frame medians sit at 1–14/255. Alpha carries
// metallic and is untouched by the transfer function, and the byte budget is unchanged, so this
// costs nothing. Guarded by `golden_render_tests::two_different_dark_materials_do_not_render_identically`.
/// G-buffer target 0: `rgb` = albedo, `a` = metallic. **sRGB**, for the reason spelled out
/// above — a linear 8-bit target gives a night scene four distinct codes where sRGB gives 32.
pub const GBUFFER_ALBEDO_METALLIC_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// G-buffer target 1: `rgb` = world normal, `a` = roughness.
pub const GBUFFER_NORMAL_ROUGHNESS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
// World position is Rgba16Float and CANNOT be upgraded to Rgba32Float: the four G-buffer
// MRTs share a `max_color_attachment_bytes_per_sample` budget of 32 (the WebGPU-guaranteed
// limit). Current cost: 4 (albedo Rgba8) + 8 (normal Rgba16F) + 8 (position Rgba16F) +
// 8 (tangent Rgba16F) = 28 ≤ 32. Rgba32Float position would make it 36 > 32 and wgpu
// rejects the pipeline. (The gbuffer.wgsl header comment claiming Rgba32Float was stale.)
//
// **The precision this used to cost is no longer paid, and the way out was not a wider format.**
// The budget is about the bytes, not about what goes in them. Absolute coordinates in f16
// quantise to 6 cm at 100 m from the origin, 50 cm at 1 km and a full metre at 2 km — against a
// nearest-cascade shadow texel of 4.3 mm, so a city-sized level sampled its shadows, view vector
// and fog from a position rounded to the nearest half-metre. Measured: moving an entire scene
// 2 km from the origin changed **9.7 %** of the frame. `gbuffer.wgsl` now writes the position
// relative to the camera and every reader adds it back, which keeps the same eight bytes and puts
// the stored values at view scale, where f16 is good to centimetres anywhere in the world.
// `golden_render_tests::a_scene_renders_the_same_two_kilometres_from_the_origin` is the guard,
// and it was checked against the old form, where it fails.
//
// The other half of that `.w` slot turned out to be worse than quantisation and is now fixed:
// subsurface goes in the integer part and anisotropy in the fraction, so the pack has to `floor`
// the integer part or subsurface's own fraction lands in anisotropy's slot. It did not, and the
// result was not noise but inversion — subsurface 0.234 with anisotropy 0 decoded as 0.82, and
// the same subsurface with anisotropy 1 decoded as 0. Pinned by
// `gbuffer_packing_tests::subsurface_and_anisotropy_survive_the_round_trip`, which fails on the
// old form. Subsurface is still quantised to 1 %, which the `/100` decode always implied.
/// G-buffer target 2: `rgb` = position **relative to the camera**, `a` = packed subsurface and
/// anisotropy. It cannot be widened — see the note above on the four targets' shared byte budget,
/// and on why camera-relative storage removed the need to.
pub const GBUFFER_WORLD_POSITION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// G-buffer target 3: `rgb` = world tangent, `a` = its handedness.
pub const GBUFFER_WORLD_TANGENT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// RT5: emitted light, linear HDR — added after lighting, never lit itself. Half floats, because
/// a glow is brighter than 1.
pub const GBUFFER_EMISSIVE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// G-Buffer textures, pipelines and bind groups for the deferred rendering path.
pub struct DeferredState {
    // G-buffer colour targets
    /// Albedo + metallic — see [`GBUFFER_ALBEDO_METALLIC_FORMAT`].
    pub albedo_metallic_tex: wgpu::Texture,
    /// Its view.
    pub albedo_metallic_view: wgpu::TextureView,
    /// Normal + roughness.
    pub normal_roughness_tex: wgpu::Texture,
    /// Its view.
    pub normal_roughness_view: wgpu::TextureView,
    /// Camera-relative position + packed subsurface/anisotropy.
    pub world_position_tex: wgpu::Texture,
    /// Its view.
    pub world_position_view: wgpu::TextureView,
    /// Tangent + handedness.
    pub world_tangent_tex: wgpu::Texture,
    /// Its view.
    pub world_tangent_view: wgpu::TextureView,
    /// RT4: how far each surface moved on screen since last frame, in UV units — object and camera
    /// motion together. See [`crate::motion`]. `COPY_SRC` so a test can read it.
    pub velocity_tex: wgpu::Texture,
    /// Its view.
    pub velocity_view: wgpu::TextureView,
    /// RT5: the light each surface emits — `Material::emissive` (per instance) plus a glTF
    /// material's emissive factor × texture — added unlit by the lighting pass. See
    /// [`GBUFFER_EMISSIVE_FORMAT`].
    pub emissive_tex: wgpu::Texture,
    /// Its view.
    pub emissive_view: wgpu::TextureView,
    /// Group 5 of the G-buffer pass: last frame's model per instance and both view-projections.
    pub motion: crate::motion::MotionGpu,

    // Geometry pass (writes to 4 MRTs)
    /// The geometry pass, writing all four targets at once.
    pub gbuffer_pipeline: MeshPipeline,
    /// The same pipeline with back-face culling off, for a material that declared itself
    /// [`double-sided`](crate::components::Material::is_double_sided).
    ///
    /// The flag and its builder have existed all along and only `gizmo-studio` acted on them, so
    /// a cloth or a leaf authored double-sided showed both faces in the editor and lost its back
    /// faces in the game — the deferred path culled unconditionally. Two pipelines rather than a
    /// per-draw state because wgpu bakes the cull mode into the pipeline.
    pub gbuffer_double_sided_pipeline: MeshPipeline,
    /// An opaque baked-lit surface into the G-buffer (`gbuffer.wgsl`'s `fs_baked`), single-sided then
    /// double-sided: the lighting pass finishes it as `baked_lit.wgsl` draws it, and what reads the
    /// G-buffer — decals — sees it. The forward path keeps drawing it with `baked_lit.wgsl` where there
    /// is no G-buffer.
    pub gbuffer_baked_pipelines: [MeshPipeline; 2],
    /// The geometry pass of a surface drawn once (`Material::drawn_once`), single-sided then
    /// double-sided: writing its own depth, which no prepass laid, as `gbuffer_baked_pipelines` do.
    pub gbuffer_once_pipelines: [MeshPipeline; 2],
    /// The geometry pass of a set's copies drawn as round shapes
    /// ([`MeshInstances::with_impostor`](crate::components::MeshInstances::with_impostor)), the sphere's
    /// then the cylinder's ([`Self::gbuffer_impostor_pipeline`]): a quad a copy, from no vertex buffer,
    /// each of its pixels the shape where that pixel's ray meets it, writing its own depth.
    pub gbuffer_impostor_pipelines: [MeshPipeline; 2],
    /// An opaque baked-lit surface drawn forward (`baked_lit.wgsl`'s `fs_reflective`), single-sided then
    /// double-sided, writing beside its colour what screen-space reflections read of it — RT1, RT2 and
    /// RT5's `w`, as `fs_baked` would: the route when reflections are the only reader. Four targets
    /// against the G-buffer's six and no lighting pass to finish it — in `nfsu2-gizmo`'s wet city the
    /// G-buffer's route cost twice the forward draw.
    pub baked_reflective_pipelines: [MeshPipeline; 2],

    // Z-Prepass (Depth only)
    /// The depth-only prepass, so the geometry pass shades each pixel once rather than once per
    /// overlapping triangle.
    pub z_prepass_pipeline: MeshPipeline,
    /// Depth for double-sided geometry. Needed alongside the G-buffer variant, not instead of it:
    /// the prepass owns the depth these fragments are tested against, so culling here would
    /// discard the back face's depth and leave the G-buffer pass drawing it against whatever was
    /// behind.
    pub z_prepass_double_sided_pipeline: MeshPipeline,
    /// An [`EnvironmentMap`](crate::environment::EnvironmentMap) behind the scene, drawn first in the
    /// forward pass.
    pub environment_sky_pipeline: wgpu::RenderPipeline,
    /// The prepass of a draw that discards, single-sided then double-sided: see `fs_prepass` in
    /// `gbuffer.wgsl`.
    pub z_prepass_discard_pipelines: [MeshPipeline; 2],
    /// The motion of a surface drawn forward into RT4's `xy`, single-sided then double-sided: see
    /// `fs_motion` in `gbuffer.wgsl`. Drawn after the forward pass, against the depth it left.
    pub motion_pipelines: [MeshPipeline; 2],

    // Lighting pass (fullscreen triangle → HDR texture)
    /// The lighting pass: a fullscreen triangle that reads the four targets and resolves every
    /// light.
    pub lighting_pipeline: wgpu::RenderPipeline,

    /// The irradiance probe grid the lighting pass samples for indirect light.
    ///
    /// Lives here rather than on `Renderer` because the lighting pipeline's layout names its bind
    /// group layout — the two are built together and a mismatch between them is a validation error
    /// at draw time, not at construction.
    ///
    /// Empty by default. Upload a baked [`ProbeGrid`](crate::gi::ProbeGrid) with
    /// [`IrradianceState::upload`](crate::irradiance::IrradianceState::upload) and the pass starts
    /// reading it; until then it contributes nothing.
    pub irradiance: crate::irradiance::IrradianceState,

    // Bind group used by the lighting pass to read the G-buffers
    /// The layout of the four-target bind group, kept so other passes (SSAO, SSR, decals) can
    /// declare a matching one.
    pub gbuffer_bind_group_layout: wgpu::BindGroupLayout,
    /// The G-buffer's views as the lighting pass reads them, with no ambient occlusion
    /// (`SsaoState::lighting_bind_group` has it). Rebuilt on resize.
    pub gbuffer_bind_group: wgpu::BindGroup,
    unoccluded: wgpu::Buffer,
    /// The sampler used for all four — nearest, since a G-buffer must never be interpolated
    /// between two surfaces.
    pub gbuf_sampler: wgpu::Sampler,

    /// The frame's depth (`Renderer::depth_texture_view`), as the lighting pass's contact shadows and
    /// the [`seen`](Self::seen_view) pass read it. Replaced on resize.
    pub depth_view: wgpu::TextureView,
    /// How much of each pixel's G-buffer surface the finished opaque frame shows: 1 where the
    /// frame's depth is that surface, 0 where something drawn forward stands in front of it (see
    /// `seen.wgsl`). SSR and SSGI are added in proportion to it. Written by
    /// [`record_seen`](Self::record_seen) after the forward pass; `COPY_SRC` so a test can read it.
    pub seen_texture: wgpu::Texture,
    /// Its view.
    pub seen_view: wgpu::TextureView,
    seen_pipeline: wgpu::RenderPipeline,
    seen_bgl: wgpu::BindGroupLayout,
    seen_bind_group: wgpu::BindGroup,

    /// The G-buffer's width, in pixels.
    pub width: u32,
    /// Its height.
    pub height: u32,
}

/// What [`DeferredState::create_pipelines`] builds, by what it is drawn with.
struct GeometryPipelines {
    /// Single-sided, then double-sided.
    gbuffer: [MeshPipeline; 2],
    /// `fs_baked`'s, likewise.
    gbuffer_baked: [MeshPipeline; 2],
    /// `fs_main`'s writing its own depth, likewise.
    gbuffer_once: [MeshPipeline; 2],
    /// A sphere's impostors, then a cylinder's.
    gbuffer_impostor: [MeshPipeline; 2],
    /// `baked_lit.wgsl`'s `fs_reflective`, likewise.
    baked_reflective: [MeshPipeline; 2],
    /// The prepass with no fragment stage: single-sided, then double-sided.
    z_prepass: [MeshPipeline; 2],
    /// The prepass that cuts what its surface cuts, likewise.
    z_prepass_discard: [MeshPipeline; 2],
    environment_sky: wgpu::RenderPipeline,
    lighting: wgpu::RenderPipeline,
    seen: wgpu::RenderPipeline,
    /// Single-sided, then double-sided.
    motion: [MeshPipeline; 2],
}

impl DeferredState {
    /// Builds all four G-buffer targets and the three pipelines for a frame of the given size, whose
    /// depth is `depth_view` (the renderer's, which the lighting pass reads for contact shadows).
    pub fn new(
        device: &wgpu::Device,
        scene: &SceneState,
        depth_view: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Self {
        let (
            albedo_metallic_tex,
            albedo_metallic_view,
            normal_roughness_tex,
            normal_roughness_view,
            world_position_tex,
            world_position_view,
            world_tangent_tex,
            world_tangent_view,
            gbuf_sampler,
        ) = Self::create_gbuffer_textures(device, width, height);

        let gbuffer_bind_group_layout = Self::create_gbuffer_layout(device);
        let (emissive_tex, emissive_view) = Self::create_emissive_texture(device, width, height);
        let (velocity_tex, velocity_view) = Self::create_velocity_texture(device, width, height);

        let unoccluded = Self::create_unoccluded(device);
        let gbuffer_bind_group = Self::create_gbuffer_bind_group(
            device,
            &gbuffer_bind_group_layout,
            &albedo_metallic_view,
            &normal_roughness_view,
            &world_position_view,
            &world_tangent_view,
            &gbuf_sampler,
            &emissive_view,
            &velocity_view,
            depth_view,
            // (Never read, at the strength beside it.)
            &normal_roughness_view,
            &unoccluded,
        );

        let seen_bgl = Self::create_seen_layout(device);
        let (seen_texture, seen_view) = Self::create_seen_texture(device, width, height);
        let seen_bind_group =
            Self::create_seen_bind_group(device, &seen_bgl, depth_view, &world_position_view);

        let motion = crate::motion::MotionGpu::new(device, 1024);
        let irradiance = crate::irradiance::IrradianceState::new(device);
        let GeometryPipelines {
            gbuffer: [gbuffer_pipeline, gbuffer_double_sided_pipeline],
            gbuffer_baked: gbuffer_baked_pipelines,
            gbuffer_once: gbuffer_once_pipelines,
            gbuffer_impostor: gbuffer_impostor_pipelines,
            baked_reflective: baked_reflective_pipelines,
            z_prepass: [z_prepass_pipeline, z_prepass_double_sided_pipeline],
            z_prepass_discard: z_prepass_discard_pipelines,
            environment_sky: environment_sky_pipeline,
            lighting: lighting_pipeline,
            seen: seen_pipeline,
            motion: motion_pipelines,
        } = Self::create_pipelines(
            device,
            scene,
            &motion.layout,
            &gbuffer_bind_group_layout,
            &irradiance.bind_group_layout,
            &seen_bgl,
        );

        Self {
            albedo_metallic_tex,
            albedo_metallic_view,
            normal_roughness_tex,
            normal_roughness_view,
            world_position_tex,
            world_position_view,
            world_tangent_tex,
            world_tangent_view,
            velocity_tex,
            velocity_view,
            emissive_tex,
            emissive_view,
            motion,
            gbuffer_pipeline,
            gbuffer_double_sided_pipeline,
            gbuffer_baked_pipelines,
            gbuffer_once_pipelines,
            gbuffer_impostor_pipelines,
            baked_reflective_pipelines,
            z_prepass_pipeline,
            z_prepass_double_sided_pipeline,
            z_prepass_discard_pipelines,
            motion_pipelines,
            environment_sky_pipeline,
            lighting_pipeline,
            irradiance,
            gbuffer_bind_group_layout,
            gbuffer_bind_group,
            unoccluded,
            gbuf_sampler,
            depth_view: depth_view.clone(),
            seen_texture,
            seen_view,
            seen_pipeline,
            seen_bgl,
            seen_bind_group,
            width,
            height,
        }
    }

    /// Every pipeline this state draws with, from the shaders on disk if there are copies there — what
    /// both construction and a hot reload ([`Self::rebuild_pipelines`]) build.
    fn create_pipelines(
        device: &wgpu::Device,
        scene: &SceneState,
        motion_layout: &wgpu::BindGroupLayout,
        gbuffer_layout: &wgpu::BindGroupLayout,
        irradiance_layout: &wgpu::BindGroupLayout,
        seen_layout: &wgpu::BindGroupLayout,
    ) -> GeometryPipelines {
        let geometry = crate::pipeline::shaders::load_shader_composed_early_depth(
            device,
            "demo/assets/shaders/gbuffer.wgsl",
            include_str!("shaders/gbuffer.wgsl"),
            "GBuffer Shader",
            &IMPOSTOR_FRAGMENTS,
        );
        let back = Some(wgpu::Face::Back);
        let prepass = |cull, discards, label| {
            Self::create_z_prepass_pipeline(
                device,
                scene,
                motion_layout,
                &geometry,
                cull,
                discards,
                label,
            )
        };
        GeometryPipelines {
            gbuffer: [
                Self::create_gbuffer_pipeline(
                    device,
                    scene,
                    motion_layout,
                    &geometry,
                    "fs_main",
                    false,
                    back,
                    "GBuffer Pipeline",
                ),
                Self::create_gbuffer_pipeline(
                    device,
                    scene,
                    motion_layout,
                    &geometry,
                    "fs_main",
                    false,
                    None,
                    "GBuffer TwoSided Pipeline",
                ),
            ],
            gbuffer_baked: [
                Self::create_gbuffer_pipeline(
                    device,
                    scene,
                    motion_layout,
                    &geometry,
                    "fs_baked",
                    true,
                    back,
                    "GBuffer Baked Pipeline",
                ),
                Self::create_gbuffer_pipeline(
                    device,
                    scene,
                    motion_layout,
                    &geometry,
                    "fs_baked",
                    true,
                    None,
                    "GBuffer Baked TwoSided Pipeline",
                ),
            ],
            gbuffer_once: [
                (back, "GBuffer Once Pipeline"),
                (None, "GBuffer Once TwoSided Pipeline"),
            ]
            .map(|(cull, label)| {
                Self::create_gbuffer_pipeline(
                    device,
                    scene,
                    motion_layout,
                    &geometry,
                    "fs_main",
                    true,
                    cull,
                    label,
                )
            }),
            gbuffer_impostor: ["sphere", "cylinder"].map(|shape| {
                Self::create_impostor_pipeline(device, scene, motion_layout, &geometry, shape)
            }),
            baked_reflective: {
                let baked = crate::pipeline::shaders::load_shader_composed_with(
                    device,
                    "demo/assets/shaders/baked_lit.wgsl",
                    include_str!("shaders/baked_lit.wgsl"),
                    "Baked-Lit Reflective Shader",
                    &[(
                        "REFLECTION_INPUTS",
                        naga_oil::compose::ShaderDefValue::Bool(true),
                    )],
                );
                [
                    Self::create_baked_reflective_pipeline(
                        device,
                        scene,
                        motion_layout,
                        &baked,
                        back,
                        "Baked-Lit Reflective Pipeline",
                    ),
                    Self::create_baked_reflective_pipeline(
                        device,
                        scene,
                        motion_layout,
                        &baked,
                        None,
                        "Baked-Lit Reflective TwoSided Pipeline",
                    ),
                ]
            },
            z_prepass: [
                prepass(back, false, "Z-Prepass Pipeline"),
                prepass(None, false, "Z-Prepass TwoSided Pipeline"),
            ],
            z_prepass_discard: [
                prepass(back, true, "Z-Prepass Discard Pipeline"),
                prepass(None, true, "Z-Prepass Discard TwoSided Pipeline"),
            ],
            environment_sky: Self::create_environment_sky_pipeline(
                device,
                scene,
                irradiance_layout,
            ),
            lighting: Self::create_lighting_pipeline(
                device,
                scene,
                gbuffer_layout,
                irradiance_layout,
            ),
            seen: Self::create_seen_pipeline(device, scene, seen_layout),
            motion: [back, None].map(|cull| {
                Self::create_motion_pipeline(device, scene, motion_layout, &geometry, cull)
            }),
        }
    }

    /// The geometry pass's pipeline for a set's copies drawn as `impostor`.
    pub fn gbuffer_impostor_pipeline(&self, impostor: Impostor) -> &MeshPipeline {
        &self.gbuffer_impostor_pipelines[match impostor {
            Impostor::Sphere => 0,
            Impostor::Cylinder => 1,
        }]
    }

    /// Recompiles `gbuffer.wgsl`, `deferred_lighting.wgsl` and `environment_sky.wgsl` and rebuilds the
    /// pipelines drawn with them, keeping the targets, the bind groups and the irradiance volume.
    ///
    /// [`rebuild_pipelines`](crate::pipeline::rebuild_pipelines) did not reach these until
    /// 2026-11-11, so a hot-reloaded copy of any of the three changed nothing in a running studio,
    /// while the skill that describes hot reload names `deferred_lighting` as what it is for.
    pub fn rebuild_pipelines(&mut self, device: &wgpu::Device, scene: &SceneState) {
        let GeometryPipelines {
            gbuffer,
            gbuffer_baked,
            gbuffer_once,
            gbuffer_impostor,
            baked_reflective,
            z_prepass,
            z_prepass_discard,
            environment_sky,
            lighting,
            seen,
            motion,
        } = Self::create_pipelines(
            device,
            scene,
            &self.motion.layout,
            &self.gbuffer_bind_group_layout,
            &self.irradiance.bind_group_layout,
            &self.seen_bgl,
        );
        [self.gbuffer_pipeline, self.gbuffer_double_sided_pipeline] = gbuffer;
        self.gbuffer_baked_pipelines = gbuffer_baked;
        self.gbuffer_once_pipelines = gbuffer_once;
        self.gbuffer_impostor_pipelines = gbuffer_impostor;
        self.baked_reflective_pipelines = baked_reflective;
        [
            self.z_prepass_pipeline,
            self.z_prepass_double_sided_pipeline,
        ] = z_prepass;
        self.z_prepass_discard_pipelines = z_prepass_discard;
        self.environment_sky_pipeline = environment_sky;
        self.lighting_pipeline = lighting;
        self.seen_pipeline = seen;
        self.motion_pipelines = motion;
    }

    /// Recreate G-buffer textures and bind groups when the window is resized; `depth_view` is the
    /// frame's depth at the new size.
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        depth_view: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) {
        if self.width == width && self.height == height {
            return;
        }
        let (
            albedo_metallic_tex,
            albedo_metallic_view,
            normal_roughness_tex,
            normal_roughness_view,
            world_position_tex,
            world_position_view,
            world_tangent_tex,
            world_tangent_view,
            gbuf_sampler,
        ) = Self::create_gbuffer_textures(device, width, height);

        let (emissive_tex, emissive_view) = Self::create_emissive_texture(device, width, height);
        let (velocity_tex, velocity_view) = Self::create_velocity_texture(device, width, height);
        self.gbuffer_bind_group = Self::create_gbuffer_bind_group(
            device,
            &self.gbuffer_bind_group_layout,
            &albedo_metallic_view,
            &normal_roughness_view,
            &world_position_view,
            &world_tangent_view,
            &gbuf_sampler,
            &emissive_view,
            &velocity_view,
            depth_view,
            &normal_roughness_view,
            &self.unoccluded,
        );
        self.emissive_tex = emissive_tex;
        self.emissive_view = emissive_view;
        self.velocity_tex = velocity_tex;
        self.velocity_view = velocity_view;

        self.albedo_metallic_tex = albedo_metallic_tex;
        self.albedo_metallic_view = albedo_metallic_view;
        self.normal_roughness_tex = normal_roughness_tex;
        self.normal_roughness_view = normal_roughness_view;
        self.world_position_tex = world_position_tex;
        self.world_position_view = world_position_view;
        self.world_tangent_tex = world_tangent_tex;
        self.world_tangent_view = world_tangent_view;
        self.gbuf_sampler = gbuf_sampler;
        let (seen_texture, seen_view) = Self::create_seen_texture(device, width, height);
        self.seen_bind_group = Self::create_seen_bind_group(
            device,
            &self.seen_bgl,
            depth_view,
            &self.world_position_view,
        );
        self.seen_texture = seen_texture;
        self.seen_view = seen_view;
        self.depth_view = depth_view.clone();
        self.width = width;
        self.height = height;
    }

    /// Writes [`seen_view`](Self::seen_view) from the frame's depth, after the forward pass has drawn
    /// into it and before SSR and SSGI are added. `scene` is the view's group 0 (its
    /// `SceneUniforms`).
    pub fn record_seen(&self, encoder: &mut wgpu::CommandEncoder, scene: &wgpu::BindGroup) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Seen Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.seen_view,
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
        pass.set_pipeline(&self.seen_pipeline);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(1, &self.seen_bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// The format of [`seen_view`](Self::seen_view).
    pub const SEEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

    fn create_seen_texture(
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("deferred_seen"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: Self::SEEN_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    }

    fn create_seen_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("deferred_seen_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Depth,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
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

    fn create_seen_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        depth: &wgpu::TextureView,
        position: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("deferred_seen_bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(position),
                },
            ],
        })
    }

    fn create_seen_pipeline(
        device: &wgpu::Device,
        scene: &SceneState,
        seen_layout: &wgpu::BindGroupLayout,
    ) -> wgpu::RenderPipeline {
        let shader = crate::pipeline::shaders::load_shader_composed(
            device,
            "demo/assets/shaders/seen.wgsl",
            include_str!("shaders/seen.wgsl"),
            "Seen Shader",
        );
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Seen Layout"),
            bind_group_layouts: &[Some(&scene.global_bind_group_layout), Some(seen_layout)],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Seen Pipeline"),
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
                    format: Self::SEEN_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    // ── helpers ─────────────────────────────────────────────────────────────

    fn create_gbuffer_textures(
        device: &wgpu::Device,
        w: u32,
        h: u32,
    ) -> (
        wgpu::Texture,
        wgpu::TextureView,
        wgpu::Texture,
        wgpu::TextureView,
        wgpu::Texture,
        wgpu::TextureView,
        wgpu::Texture,
        wgpu::TextureView,
        wgpu::Sampler,
    ) {
        let mk = |label: &str, fmt: wgpu::TextureFormat| {
            let t = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: fmt,
                // `COPY_SRC`, as the velocity target has, so a test can read what a surface wrote:
                // that a game's own surface lands in the G-buffer is a fact about these bytes.
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let v = t.create_view(&wgpu::TextureViewDescriptor::default());
            (t, v)
        };

        let (a, av) = mk("gbuf_albedo_metallic", GBUFFER_ALBEDO_METALLIC_FORMAT);
        let (n, nv) = mk("gbuf_normal_roughness", GBUFFER_NORMAL_ROUGHNESS_FORMAT);
        let (p, pv) = mk("gbuf_world_position", GBUFFER_WORLD_POSITION_FORMAT);
        let (t, tv) = mk("gbuf_world_tangent", GBUFFER_WORLD_TANGENT_FORMAT);

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        (a, av, n, nv, p, pv, t, tv, sampler)
    }

    fn create_gbuffer_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gbuffer_bind_group_layout"),
            entries: &[
                // albedo_metallic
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
                // normal_roughness
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                // world_position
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
                // nearest sampler
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
                // world_tangent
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
                // emissive (RT5)
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                // RT4: the motion, and the specular tint's hue in `zw`.
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                // The frame's depth (`Renderer::depth_texture_view`): the contact-shadow march reads
                // the scene from it, f32, where the world position above is f16.
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Depth,
                    },
                    count: None,
                },
                // The ambient occlusion (`ssao_blur.wgsl`'s target) the lit colour is multiplied by.
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                // Its strength (`SsaoParams`); 0 where there is none, and nothing is read then.
                wgpu::BindGroupLayoutEntry {
                    binding: 9,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<
                            crate::ssao::SsaoParams,
                        >() as u64),
                    },
                    count: None,
                },
            ],
        })
    }

    /// The buffer that says there is no ambient occlusion: [`SsaoParams`](crate::ssao::SsaoParams) of
    /// strength 0.
    fn create_unoccluded(device: &wgpu::Device) -> wgpu::Buffer {
        // Zeros, as every buffer starts.
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("no ambient occlusion"),
            size: std::mem::size_of::<crate::ssao::SsaoParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: false,
        })
    }

    /// [`gbuffer_bind_group`](Self::gbuffer_bind_group) with an ambient occlusion in it, `ao` at the strength
    /// in `params`: what the lighting pass reads while SSAO is on.
    pub(crate) fn occluded_bind_group(
        &self,
        device: &wgpu::Device,
        ao: &wgpu::TextureView,
        params: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        Self::create_gbuffer_bind_group(
            device,
            &self.gbuffer_bind_group_layout,
            &self.albedo_metallic_view,
            &self.normal_roughness_view,
            &self.world_position_view,
            &self.world_tangent_view,
            &self.gbuf_sampler,
            &self.emissive_view,
            &self.velocity_view,
            &self.depth_view,
            ao,
            params,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn create_gbuffer_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        albedo_v: &wgpu::TextureView,
        normal_v: &wgpu::TextureView,
        pos_v: &wgpu::TextureView,
        tangent_v: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
        emissive_v: &wgpu::TextureView,
        velocity_v: &wgpu::TextureView,
        depth_v: &wgpu::TextureView,
        ao_v: &wgpu::TextureView,
        ao_params: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gbuffer_bind_group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(albedo_v),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(normal_v),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(pos_v),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(tangent_v),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(emissive_v),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(velocity_v),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(depth_v),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(ao_v),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: ao_params.as_entire_binding(),
                },
            ],
        })
    }

    fn create_emissive_texture(
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gbuf_emissive"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: GBUFFER_EMISSIVE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    }
    fn create_velocity_texture(
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gbuf_velocity"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::motion::VELOCITY_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    }

    /// A G-buffer pipeline drawn with `shader`, which is `gbuffer.wgsl` composed: the engine's own
    /// material, or a game's surface ([`SurfaceMaterial`](crate::custom_material::SurfaceMaterial)).
    pub(crate) fn create_gbuffer_pipeline(
        device: &wgpu::Device,
        scene: &SceneState,
        motion_layout: &wgpu::BindGroupLayout,
        shader: &wgpu::ShaderModule,
        // `fs_main` for a lit surface, `fs_baked` for a baked-lit one.
        entry: &str,
        // Whether it writes the depth itself (`Less`) rather than test against the prepass's
        // (`LessEqual`): a baked-lit surface is not in the prepass — its fragment stage is a texture
        // and a few products, cheaper shaded twice where surfaces overlap than drawn twice.
        writes_depth: bool,
        cull_mode: Option<wgpu::Face>,
        label: &str,
    ) -> MeshPipeline {
        let layout = Self::gbuffer_pipeline_layout(device, scene, motion_layout);
        let targets = Self::gbuffer_targets();
        MeshPipeline::new(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode,
                    ..Default::default()
                },
                depth_stencil: Some(Self::gbuffer_depth(writes_depth)),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            },
        )
    }

    /// The layout every G-buffer pipeline is drawn with.
    fn gbuffer_pipeline_layout(
        device: &wgpu::Device,
        scene: &SceneState,
        motion_layout: &wgpu::BindGroupLayout,
    ) -> wgpu::PipelineLayout {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("GBuffer Pipeline Layout"),
            bind_group_layouts: &[
                Some(&scene.global_bind_group_layout),   // 0: SceneUniforms
                Some(&scene.texture_bind_group_layout),  // 1: albedo texture
                Some(&scene.shadow_bind_group_layout), // 2: shadow (unused in G-pass but slot must exist)
                Some(&scene.skeleton_bind_group_layout), // 3: skeleton
                Some(&scene.instance_bind_group_layout), // 4: instances
                Some(motion_layout),                   // 5: last frame's models + view-projs
            ],
            immediate_size: 0,
        })
    }

    /// The G-buffer's targets, as every pipeline that draws into it writes them.
    fn gbuffer_targets() -> [Option<wgpu::ColorTargetState>; 6] {
        [
            // RT0: albedo_metallic
            Some(wgpu::ColorTargetState {
                format: GBUFFER_ALBEDO_METALLIC_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }),
            // RT1: normal_roughness
            Some(wgpu::ColorTargetState {
                format: GBUFFER_NORMAL_ROUGHNESS_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }),
            // RT2: world_position
            Some(wgpu::ColorTargetState {
                format: GBUFFER_WORLD_POSITION_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }),
            // RT3: world_tangent
            Some(wgpu::ColorTargetState {
                format: GBUFFER_WORLD_TANGENT_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }),
            // RT4: velocity.
            Some(wgpu::ColorTargetState {
                format: crate::motion::VELOCITY_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }),
            // RT5: emissive — 44 bytes per sample in all, inside the 64 native devices
            // are asked for (`native_device_limits`).
            Some(wgpu::ColorTargetState {
                format: GBUFFER_EMISSIVE_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }),
        ]
    }

    /// The depth a G-buffer pipeline tests: its own, which it `writes_depth` (`Less`), or the
    /// prepass's (`LessEqual`).
    fn gbuffer_depth(writes_depth: bool) -> wgpu::DepthStencilState {
        wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(writes_depth),
            depth_compare: Some(if writes_depth {
                wgpu::CompareFunction::Less
            } else {
                wgpu::CompareFunction::LessEqual
            }),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }
    }

    /// The G-buffer pipeline of a set's copies drawn as round `shape`s, `"sphere"` or `"cylinder"`
    /// ([`MeshInstances::with_impostor`](crate::components::MeshInstances::with_impostor)):
    /// `gbuffer.wgsl`'s `vs_{shape}` and `fs_{shape}`, a strip of four vertices a copy from no vertex
    /// buffer, facing the eye, and writing the depth its fragments work out.
    fn create_impostor_pipeline(
        device: &wgpu::Device,
        scene: &SceneState,
        motion_layout: &wgpu::BindGroupLayout,
        shader: &wgpu::ShaderModule,
        shape: &str,
    ) -> MeshPipeline {
        let layout = Self::gbuffer_pipeline_layout(device, scene, motion_layout);
        let targets = Self::gbuffer_targets();
        let (vertex, fragment) = (format!("vs_{shape}"), format!("fs_{shape}"));
        let label = format!("GBuffer Impostor Pipeline ({shape})");
        let described = wgpu::RenderPipelineDescriptor {
            label: Some(&label),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(&vertex),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(&fragment),
                compilation_options: Default::default(),
                targets: &targets,
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: Some(Self::gbuffer_depth(true)),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        };
        MeshPipeline::from(device.create_render_pipeline(&described))
    }

    /// `baked_lit.wgsl`'s `fs_reflective` over the forward pass's layout and depth: the HDR target, then
    /// RT1, RT2 and RT5, which it writes as `fs_baked` does for the reflections to read, and the
    /// velocity (RT4), with the motion's group at 5 as the G-buffer's pipelines have it.
    fn create_baked_reflective_pipeline(
        device: &wgpu::Device,
        scene: &SceneState,
        motion_layout: &wgpu::BindGroupLayout,
        shader: &wgpu::ShaderModule,
        cull_mode: Option<wgpu::Face>,
        label: &str,
    ) -> MeshPipeline {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Baked-Lit Reflective Pipeline Layout"),
            // The forward pass's: what `baked_lit.wgsl` is bound with there; and the motion's.
            bind_group_layouts: &[
                Some(&scene.global_bind_group_layout),
                Some(&scene.texture_bind_group_layout),
                Some(&scene.shadow_bind_group_layout),
                Some(&scene.skeleton_bind_group_layout),
                Some(&scene.instance_bind_group_layout),
                Some(motion_layout),
            ],
            immediate_size: 0,
        });
        let target = |format| {
            Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })
        };
        MeshPipeline::new(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some("fs_reflective"),
                    compilation_options: Default::default(),
                    targets: &[
                        target(wgpu::TextureFormat::Rgba16Float),
                        target(GBUFFER_NORMAL_ROUGHNESS_FORMAT),
                        target(GBUFFER_WORLD_POSITION_FORMAT),
                        target(GBUFFER_EMISSIVE_FORMAT),
                        target(crate::motion::VELOCITY_FORMAT),
                    ],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode,
                    ..Default::default()
                },
                // As the forward pass's opaque baked-lit pipeline: its own depth, against the frame's.
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            },
        )
    }

    /// `fs_motion`: a forward surface's motion into RT4's `xy`, nothing else, where the forward pass left
    /// the frame's depth. The forward shaders project a point through the same matrices but are other
    /// modules, so the depth they wrote is matched with a pull of a few units toward the camera rather
    /// than exactly.
    fn create_motion_pipeline(
        device: &wgpu::Device,
        scene: &SceneState,
        motion_layout: &wgpu::BindGroupLayout,
        shader: &wgpu::ShaderModule,
        cull_mode: Option<wgpu::Face>,
    ) -> MeshPipeline {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Forward Motion Pipeline Layout"),
            bind_group_layouts: &[
                Some(&scene.global_bind_group_layout),
                Some(&scene.texture_bind_group_layout),
                Some(&scene.shadow_bind_group_layout),
                Some(&scene.skeleton_bind_group_layout),
                Some(&scene.instance_bind_group_layout),
                Some(motion_layout),
            ],
            immediate_size: 0,
        });
        MeshPipeline::new(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some(if cull_mode.is_some() {
                    "Forward Motion Pipeline"
                } else {
                    "Forward Motion TwoSided Pipeline"
                }),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some("fs_motion"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: crate::motion::VELOCITY_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::RED | wgpu::ColorWrites::GREEN,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState {
                        constant: -4,
                        slope_scale: -1.0,
                        clamp: 0.0,
                    },
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            },
        )
    }

    /// The depth prepass of the draws [`create_gbuffer_pipeline`](Self::create_gbuffer_pipeline) draws
    /// with the same `shader`. `discards` gives it `fs_prepass`, which cuts what the surface cuts.
    pub(crate) fn create_z_prepass_pipeline(
        device: &wgpu::Device,
        scene: &SceneState,
        motion_layout: &wgpu::BindGroupLayout,
        shader: &wgpu::ShaderModule,
        cull_mode: Option<wgpu::Face>,
        discards: bool,
        label: &str,
    ) -> MeshPipeline {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Z-Prepass Pipeline Layout"),
            bind_group_layouts: &[
                Some(&scene.global_bind_group_layout),   // 0: SceneUniforms
                Some(&scene.texture_bind_group_layout), // 1: albedo texture (unused but required by shader layout)
                Some(&scene.shadow_bind_group_layout),  // 2: shadow
                Some(&scene.skeleton_bind_group_layout), // 3: skeleton
                Some(&scene.instance_bind_group_layout), // 4: instances
                // 5: the motion group — the same `vs_main` as the G-buffer pass reads it.
                Some(motion_layout),
            ],
            immediate_size: 0,
        });

        MeshPipeline::new(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                // No colour targets either way. No fragment stage at all unless the draw discards, which is
                // what makes this pass cheap.
                fragment: discards.then(|| wgpu::FragmentState {
                    module: shader,
                    entry_point: Some("fs_prepass"),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode,
                    ..Default::default()
                },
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
            },
        )
    }

    fn create_environment_sky_pipeline(
        device: &wgpu::Device,
        scene: &SceneState,
        reflections: &wgpu::BindGroupLayout,
    ) -> wgpu::RenderPipeline {
        let shader = crate::pipeline::shaders::load_shader_composed_with(
            device,
            "demo/assets/shaders/environment_sky.wgsl",
            include_str!("shaders/environment_sky.wgsl"),
            "Environment Sky Shader",
            &[(
                "REFLECTION_GROUP",
                naga_oil::compose::ShaderDefValue::UInt(1),
            )],
        );
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Environment Sky Layout"),
            bind_group_layouts: &[Some(&scene.global_bind_group_layout), Some(reflections)],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Environment Sky Pipeline"),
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

    /// Records putting `face` of a live volume's probe, just drawn into the G-buffer, among its surfaces
    /// ([`live_irradiance`](crate::live_irradiance)).
    #[cfg(not(gizmo_forward_only))]
    pub fn record_live_face(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        capture: &crate::live_irradiance::LiveCapture,
        face: usize,
    ) {
        let Some(backs) = self.irradiance.bake_backs().cloned() else {
            return;
        };
        let views = crate::live_irradiance::FaceViews {
            albedo: &self.albedo_metallic_view,
            normal: &self.normal_roughness_view,
            position: &self.world_position_view,
            tangent: &self.world_tangent_view,
            emissive: &self.emissive_view,
            depth: &self.depth_view,
            backs: &backs,
        };
        self.irradiance
            .live
            .record_face(device, queue, encoder, &views, capture, face);
    }

    fn create_lighting_pipeline(
        device: &wgpu::Device,
        scene: &SceneState,
        gbuffer_layout: &wgpu::BindGroupLayout,
        irradiance_layout: &wgpu::BindGroupLayout,
    ) -> wgpu::RenderPipeline {
        let shader = crate::pipeline::shaders::load_shader_composed_with(
            device,
            "demo/assets/shaders/deferred_lighting.wgsl",
            include_str!("shaders/deferred_lighting.wgsl"),
            "Deferred Lighting Shader",
            &[(
                "REFLECTION_GROUP",
                naga_oil::compose::ShaderDefValue::UInt(3),
            )],
        );

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Deferred Lighting Layout"),
            bind_group_layouts: &[
                Some(&scene.global_bind_group_layout), // 0: SceneUniforms
                Some(&scene.shadow_bind_group_layout), // 1: shadow CSM
                Some(gbuffer_layout),                  // 2: G-buffers
                // 3: the irradiance probe grid. Always declared, so always bound — a renderer
                // with no baked GI binds a one-probe grid of zeros and the shader adds nothing.
                // Two pipeline variants would cost more than a 112-byte buffer.
                Some(irradiance_layout),
            ],
            immediate_size: 0,
        });

        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Deferred Lighting Pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[], // fullscreen triangle — no vertex buffer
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
            depth_stencil: None, // no depth write in lighting pass
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }
}

crate::view_targets::screen_targets! {
    DeferredState => DeferredTargets {
        key gbuffer_bind_group_layout: wgpu::BindGroupLayout;
        albedo_metallic_tex: wgpu::Texture,
        albedo_metallic_view: wgpu::TextureView,
        normal_roughness_tex: wgpu::Texture,
        normal_roughness_view: wgpu::TextureView,
        world_position_tex: wgpu::Texture,
        world_position_view: wgpu::TextureView,
        world_tangent_tex: wgpu::Texture,
        world_tangent_view: wgpu::TextureView,
        emissive_tex: wgpu::Texture,
        emissive_view: wgpu::TextureView,
        velocity_tex: wgpu::Texture,
        velocity_view: wgpu::TextureView,
        gbuf_sampler: wgpu::Sampler,
        gbuffer_bind_group: wgpu::BindGroup,
        seen_texture: wgpu::Texture,
        seen_view: wgpu::TextureView,
        seen_bind_group: wgpu::BindGroup,
        depth_view: wgpu::TextureView,
        width: u32,
        height: u32,
    }
}

#[cfg(test)]
mod gbuffer_packing_tests {
    /// Mirror of `gbuffer.wgsl`'s `packed_ss_aniso`.
    fn pack(subsurface: f32, anisotropy: f32) -> f32 {
        (0.5 + 0.49 * anisotropy) + (100.0 * subsurface).floor()
    }

    /// Mirror of `deferred_lighting.wgsl`'s decode of `pos_sample.w`.
    fn unpack(w: f32) -> (f32, f32) {
        let subsurface = w.floor() / 100.0;
        let anisotropy = ((w - w.floor() - 0.5) / 0.49).clamp(0.0, 1.0);
        (subsurface, anisotropy)
    }

    /// The two values packed into the world-position target's `.w` come back out independently.
    ///
    /// They did not. The pack was `100.0 * subsurface` without the `floor`, and the decode reads
    /// the integer part as subsurface and the fraction as anisotropy — which only works when
    /// `100 · subsurface` is *already* an integer. When it is not, subsurface's own fraction lands
    /// in anisotropy's slot: subsurface 0.234 with anisotropy 0 decoded as 0.82, and the same
    /// subsurface with anisotropy 1 decoded as 0. Exactly inverted, which is worse than noise —
    /// a material with no anisotropy rendered as though it were fully anisotropic.
    ///
    /// This is a mirror test, in the same spirit as `csm`'s `shader_shadow_fade_matches_the_rust
    /// _mirror`: the arithmetic lives in WGSL and cannot be reached from here, so it is restated
    /// and pinned. Change one side and change the other.
    #[test]
    fn subsurface_and_anisotropy_survive_the_round_trip() {
        for &s in &[0.0f32, 0.07, 0.234, 0.5, 0.777, 0.999, 1.0] {
            for &a in &[0.0f32, 0.25, 0.5, 1.0] {
                let (ds, da) = unpack(pack(s, a));
                // Subsurface is deliberately quantised to 1 % — the `/100` decode always was.
                assert!(
                    (ds - s).abs() <= 0.011,
                    "subsurface {s} came back as {ds} (anisotropy {a})"
                );
                assert!(
                    (da - a).abs() <= 0.02,
                    "anisotropy {a} came back as {da} — subsurface {s} is leaking into its slot"
                );
            }
        }
    }
}
