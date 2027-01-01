use crate::deferred::DeferredState;

/// The eight numbers that shape the screen-space reflection march.
///
/// Every one of these was a literal in `ssr.wgsl`, which is why `CAPABILITY_GAPS.md` §B recorded
/// "0 shaping knobs" against a pass that demonstrably works — the `ssr` demo measures the floor
/// under each cube picking up that cube's colour, +37.6 R / +61.1 G / +38.7 B.
///
/// The march is in screen space: the ray is projected and walked across the screen in at most
/// [`max_steps`](Self::max_steps) equal steps (one a pixel at the finest) until it leaves it or has
/// gone [`max_distance`](Self::max_distance), so how far it reaches is the screen's business, not
/// a step size's. Until 2026-11-19 it walked equal **world** steps, `step_size × max_steps` = 20 m by
/// default: a wet street, whose reflections are the lights and signs a hundred metres down it,
/// showed none of them.
///
/// Written to the GPU each frame from [`SsrState::params`]; changing a field is enough.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SsrParams {
    /// Roughness above which a surface reflects nothing at all. Shader default **0.5**.
    ///
    /// A hard cut, not a fade: this is the early-out that keeps the march off matte surfaces
    /// entirely. [`fade_start`](Self::fade_start) and [`fade_end`](Self::fade_end) shape what
    /// happens below it.
    pub roughness_cutoff: f32,
    /// Where the reflection begins to fade with roughness. Shader default **0.1**.
    pub fade_start: f32,
    /// Where that fade reaches zero. Shader default **0.5**.
    pub fade_end: f32,
    /// How far a ray may go, in metres. Default **500** — past where almost every ray has left
    /// the screen: the march's steps are spread over the part of the ray that is on screen and
    /// nearer than this, so a shorter one buys finer steps over less of the world.
    pub max_distance: f32,
    /// The most steps a ray takes across the screen. The cost knob: a ray shorter on screen than
    /// this many pixels takes one a pixel. Default **48**.
    pub max_steps: f32,
    /// How thick a surface is assumed to be, in metres: the ray hits it when, in one step, it goes
    /// from in front of the surface's back (this far behind its front) to behind its front.
    ///
    /// Too small and the ray passes through thin geometry; too large and it reports a hit on
    /// something it passed behind. Default **1.0**.
    pub thickness: f32,
    /// How far along the reflection vector the march starts, to avoid self-intersection at the
    /// origin. Shader default **0.1**.
    pub start_offset: f32,
    /// Width of the screen-edge fade, in UV. Shader default **0.1**.
    pub edge_fade: f32,
}

impl Default for SsrParams {
    fn default() -> Self {
        Self {
            roughness_cutoff: 0.5,
            fade_start: 0.1,
            fade_end: 0.5,
            max_distance: 500.0,
            max_steps: 48.0,
            thickness: 1.0,
            start_offset: 0.1,
            edge_fade: 0.1,
        }
    }
}
use crate::pipeline::{load_shader, SceneState};

/// Screen-space reflections: reflections marched through the depth buffer.
///
/// Only what is already on screen can be reflected, so a surface facing away from the camera
/// reflects nothing — the fallback is the environment probe, applied by the deferred lighting pass.
pub struct SsrState {
    /// The traced reflection colour.
    pub ssr_texture: wgpu::Texture,
    /// Its view.
    pub ssr_view: wgpu::TextureView,

    /// The trace pass.
    pub ssr_pipeline: wgpu::RenderPipeline,
    ssr_bgl: wgpu::BindGroupLayout,
    /// Its G-buffer and HDR inputs. Rebuilt on resize.
    pub ssr_bind_group: wgpu::BindGroup,

    /// The apply pass, compositing the reflection over the HDR target by the surface's Fresnel
    /// term.
    pub apply_pipeline: wgpu::RenderPipeline,
    apply_bgl: wgpu::BindGroupLayout,
    /// Its input. Rebuilt on resize.
    pub apply_bind_group: wgpu::BindGroup,

    nearest_sampler: wgpu::Sampler,

    // The geometry at the march's resolution (`ssr_prepare.wgsl`): distance and folded normal, what
    // the march and the resolve read at every step and tap instead of the full-resolution G-buffer.
    geometry_texture: wgpu::Texture,
    geometry_view: wgpu::TextureView,
    prepare_bgl: wgpu::BindGroupLayout,
    prepare_bind_group: wgpu::BindGroup,
    prepare_pipeline: wgpu::RenderPipeline,

    // The glossy resolve (`ssr_blur.wgsl`): along the axis the surface's normal takes on screen,
    // from `ssr_texture` into this one, then across it, back into `ssr_texture`.
    blur_texture: wgpu::Texture,
    blur_view: wgpu::TextureView,
    blur_bgl: wgpu::BindGroupLayout,
    blur_along_bind_group: wgpu::BindGroup,
    blur_across_bind_group: wgpu::BindGroup,
    blur_along_pipeline: wgpu::RenderPipeline,
    blur_across_pipeline: wgpu::RenderPipeline,

    /// The reflection target's width, in pixels.
    pub width: u32,
    /// Its height.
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

    /// Holds the reflections steady as the camera moves (`ssr_steady.wgsl`): each is blended into what was
    /// seen in the same mirror the frames before, found by the reflected image's own motion. Off by
    /// default. Each camera keeps a history of its own
    /// ([`Renderer::with_view_history`](crate::Renderer::with_view_history)).
    pub steady: bool,
    /// How much of a frame goes into the steadied reflection: 0.1 by default.
    pub steady_share: f32,
    // The view the history was drawn from, unjittered, and where its eye was; `None` while there is none.
    last_view: Option<(gizmo_math::Mat4, gizmo_math::Vec3)>,
    steady_bgl: wgpu::BindGroupLayout,
    steady_pipeline: wgpu::RenderPipeline,
    steady_buffer: wgpu::Buffer,
    steady_set: SteadySet,

    /// The eight shaping numbers. Write to them directly; they reach the GPU on the next frame.
    pub params: SsrParams,
    /// Their uniform buffer, with the frame's noise index after them ([`upload`](Self::upload)).
    pub params_buffer: wgpu::Buffer,
}

/// What the march's uniform holds: the knobs, and which frame's noise to start the steps with.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SsrUniform {
    params: SsrParams,
    frame: u32,
    _pad: [u32; 3],
}

/// `ssr_steady.wgsl`'s uniform.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SteadyUniform {
    inv_view_proj: [[f32; 4]; 4],
    last_view_proj: [[f32; 4]; 4],
    last_inv_view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    last_camera: [f32; 4],
    share: [f32; 4],
}

/// One camera's steadied reflections: two views of one size share the march's targets, and must not share
/// what was reflected in the frames before.
pub(crate) struct SteadyHistory {
    /// The march's target it was made beside: over another, it is made again.
    over: wgpu::TextureView,
    set: SteadySet,
    last_view: Option<(gizmo_math::Mat4, gizmo_math::Vec3)>,
}

/// The steadying pass's own targets, at the march's size.
#[derive(Clone)]
struct SteadySet {
    /// How far each ray went, and how bright what it found is: the march's second target.
    hits_view: wgpu::TextureView,
    out: wgpu::Texture,
    out_view: wgpu::TextureView,
    history: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    apply_bind_group: wgpu::BindGroup,
}

impl SsrState {
    /// Where the march writes how far its rays went (its second target).
    pub fn hits_view(&self) -> &wgpu::TextureView {
        &self.steady_set.hits_view
    }

    /// What the apply pass adds: the steadied reflection, or the frame's own.
    pub fn applied(&self) -> &wgpu::BindGroup {
        if self.steady {
            &self.steady_set.apply_bind_group
        } else {
            &self.apply_bind_group
        }
    }

    /// Uploads where this frame is seen from, without the jitter, and where the last was: once a frame.
    pub fn follow(
        &mut self,
        queue: &wgpu::Queue,
        view_proj: gizmo_math::Mat4,
        eye: gizmo_math::Vec3,
    ) {
        if !(self.enabled && self.steady) {
            self.last_view = None;
            return;
        }
        let (last, last_eye) = self.last_view.unwrap_or((view_proj, eye));
        let known = if self.last_view.is_some() { 1.0 } else { 0.0 };
        queue.write_buffer(
            &self.steady_buffer,
            0,
            bytemuck::bytes_of(&SteadyUniform {
                inv_view_proj: view_proj.inverse().to_cols_array_2d(),
                last_view_proj: last.to_cols_array_2d(),
                last_inv_view_proj: last.inverse().to_cols_array_2d(),
                camera: eye.extend(1.0).to_array(),
                last_camera: last_eye.extend(known).to_array(),
                share: [self.steady_share.clamp(0.02, 1.0), 0.0, 0.0, 0.0],
            }),
        );
        self.last_view = Some((view_proj, eye));
    }

    /// Records the steadying pass and keeps its result for the next frame: after the glossy resolve.
    /// A history for one camera's view, over the targets this has now.
    pub(crate) fn new_steady_history(
        &self,
        device: &wgpu::Device,
        deferred: &crate::deferred::DeferredState,
    ) -> SteadyHistory {
        SteadyHistory {
            over: self.ssr_view.clone(),
            set: Self::mk_steady_set(
                device,
                &self.steady_bgl,
                &self.apply_bgl,
                &self.ssr_view,
                &self.geometry_view,
                &deferred.seen_view,
                &self.nearest_sampler,
                &self.steady_buffer,
                (self.ssr_texture.width(), self.ssr_texture.height()),
            ),
            last_view: None,
        }
    }

    /// Whether `history` reads the targets this has now.
    pub(crate) fn steadies_over(&self, history: &SteadyHistory) -> bool {
        history.over == self.ssr_view
    }

    /// Exchanges the history this steadies with for a camera's own.
    pub(crate) fn swap_steady_history(&mut self, history: &mut SteadyHistory) {
        std::mem::swap(&mut self.steady_set, &mut history.set);
        std::mem::swap(&mut self.last_view, &mut history.last_view);
    }

    /// Blends the resolved reflections into their history, where [`steady`](Self::steady) is set.
    pub fn record_steady(&self, encoder: &mut wgpu::CommandEncoder) {
        if !self.steady {
            return;
        }
        let set = &self.steady_set;
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("SSR Steady"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &set.out_view,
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
            pass.set_pipeline(&self.steady_pipeline);
            pass.set_bind_group(0, &set.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_texture(
            set.out.as_image_copy(),
            set.history.as_image_copy(),
            set.out.size(),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn mk_steady_set(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        apply_bgl: &wgpu::BindGroupLayout,
        ssr_view: &wgpu::TextureView,
        geometry_view: &wgpu::TextureView,
        seen: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
        buffer: &wgpu::Buffer,
        (w, h): (u32, u32),
    ) -> SteadySet {
        let (_, hits_view) = Self::mk_ssr_tex(device, w, h);
        let (out, out_view) = Self::mk_ssr_tex(device, w, h);
        let (history, history_view) = Self::mk_ssr_tex(device, w, h);
        let view = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ssr_steady_bg"),
            layout,
            entries: &[
                view(0, ssr_view),
                view(1, geometry_view),
                view(2, &hits_view),
                view(3, &history_view),
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: buffer.as_entire_binding(),
                },
            ],
        });
        let apply_bind_group = Self::mk_apply_bg(device, apply_bgl, &out_view, sampler, seen);
        SteadySet {
            hits_view,
            out,
            out_view,
            history,
            bind_group,
            apply_bind_group,
        }
    }

    fn mk_steady_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let texture = |filterable| wgpu::BindingType::Texture {
            multisampled: false,
            view_dimension: wgpu::TextureViewDimension::D2,
            sample_type: wgpu::TextureSampleType::Float { filterable },
        };
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ssr_steady_bgl"),
            entries: &[
                entry(0, texture(false)),
                entry(1, texture(false)),
                entry(2, texture(false)),
                entry(3, texture(true)),
                entry(
                    4,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
                entry(
                    5,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
            ],
        })
    }

    /// Writes [`params`](Self::params) to the GPU with the frame's noise index: where in its first
    /// step each pixel's ray starts is noise, so that the steps' banding becomes grain a temporal
    /// filter averages away. `frame` is TAA's frame counter, or 0 without TAA, where a fixed grain
    /// is better than one that flickers.
    pub fn upload(&self, queue: &wgpu::Queue, frame: u32) {
        queue.write_buffer(
            &self.params_buffer,
            0,
            bytemuck::bytes_of(&SsrUniform {
                params: self.params,
                frame,
                _pad: [0; 3],
            }),
        );
    }

    /// Builds every SSR resource for a target of the given size.
    pub fn new(
        device: &wgpu::Device,
        scene: &SceneState,
        deferred: &DeferredState,
        hdr_view: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Self {
        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let half_w = (width / 2).max(1);
        let half_h = (height / 2).max(1);
        let (ssr_texture, ssr_view) = Self::mk_ssr_tex(device, half_w, half_h);

        let ssr_bgl = Self::mk_ssr_bgl(device);
        let apply_bgl = Self::mk_apply_bgl(device);
        let (geometry_texture, geometry_view) = Self::mk_ssr_tex(device, half_w, half_h);
        let prepare_bgl = Self::mk_blur_bgl(device, "ssr_prepare_bgl");
        let prepare_bind_group = Self::mk_textures_bg(
            device,
            &prepare_bgl,
            &deferred.normal_roughness_view,
            &deferred.world_position_view,
        );
        let prepare_pipeline = Self::mk_prepare_pipeline(
            device,
            &prepare_bgl,
            "demo/assets/shaders/ssr_prepare.wgsl",
            include_str!("shaders/ssr_prepare.wgsl"),
            "SSR Prepare Shader",
        );

        let params = SsrParams::default();
        let params_buffer = wgpu::util::DeviceExt::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("ssr_params"),
                contents: bytemuck::bytes_of(&SsrUniform {
                    params,
                    frame: 0,
                    _pad: [0; 3],
                }),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            },
        );

        let ssr_bind_group = Self::mk_ssr_bg(
            device,
            &ssr_bgl,
            hdr_view,
            &deferred.normal_roughness_view,
            &deferred.world_position_view,
            &deferred.emissive_view,
            &deferred.albedo_metallic_view,
            &deferred.velocity_view,
            &geometry_view,
            &linear_sampler,
            &params_buffer,
        );

        let apply_bind_group = Self::mk_apply_bg(
            device,
            &apply_bgl,
            &ssr_view,
            &linear_sampler,
            &deferred.seen_view,
        );

        let ssr_pipeline = Self::mk_ssr_pipeline(
            device,
            scene,
            &ssr_bgl,
            &deferred.irradiance.bind_group_layout,
        );
        let apply_pipeline = Self::mk_apply_pipeline(device, &apply_bgl);

        let (blur_texture, blur_view) = Self::mk_ssr_tex(device, half_w, half_h);
        let blur_bgl = Self::mk_blur_bgl(device, "ssr_blur_bgl");
        let blur_along_bind_group =
            Self::mk_textures_bg(device, &blur_bgl, &ssr_view, &geometry_view);
        let blur_across_bind_group =
            Self::mk_textures_bg(device, &blur_bgl, &blur_view, &geometry_view);
        let blur_along_pipeline = Self::mk_blur_pipeline(device, scene, &blur_bgl, "fs_along");
        let blur_across_pipeline = Self::mk_blur_pipeline(device, scene, &blur_bgl, "fs_across");

        let steady_bgl = Self::mk_steady_bgl(device);
        let steady_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ssr_steady"),
            size: std::mem::size_of::<SteadyUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let steady_pipeline = Self::mk_prepare_pipeline(
            device,
            &steady_bgl,
            "demo/assets/shaders/ssr_steady.wgsl",
            include_str!("shaders/ssr_steady.wgsl"),
            "SSR Steady",
        );
        let steady_set = Self::mk_steady_set(
            device,
            &steady_bgl,
            &apply_bgl,
            &ssr_view,
            &geometry_view,
            &deferred.seen_view,
            &linear_sampler,
            &steady_buffer,
            (half_w, half_h),
        );

        Self {
            enabled: true,
            steady: false,
            steady_share: 0.1,
            last_view: None,
            steady_bgl,
            steady_pipeline,
            steady_buffer,
            steady_set,
            params,
            params_buffer,
            ssr_texture,
            ssr_view,
            ssr_pipeline,
            ssr_bgl,
            ssr_bind_group,
            apply_pipeline,
            apply_bgl,
            apply_bind_group,
            nearest_sampler: linear_sampler,
            geometry_texture,
            geometry_view,
            prepare_bgl,
            prepare_bind_group,
            prepare_pipeline,
            blur_texture,
            blur_view,
            blur_bgl,
            blur_along_bind_group,
            blur_across_bind_group,
            blur_along_pipeline,
            blur_across_pipeline,
            width,
            height,
        }
    }

    /// Records the geometry the march and the resolve read (`ssr_prepare.wgsl`): before the march.
    pub fn record_prepare(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("SSR Prepare"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.geometry_view,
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
        pass.set_pipeline(&self.prepare_pipeline);
        pass.set_bind_group(0, &self.prepare_bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Records the glossy resolve: the march's result in [`ssr_view`](Self::ssr_view) spread over each
    /// surface's lobe, in two passes, and left there for the apply pass.
    pub fn record_blur(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        scene_bind_group: &wgpu::BindGroup,
    ) {
        for (label, target, pipeline, bind_group) in [
            (
                "SSR Blur Along",
                &self.blur_view,
                &self.blur_along_pipeline,
                &self.blur_along_bind_group,
            ),
            (
                "SSR Blur Across",
                &self.ssr_view,
                &self.blur_across_pipeline,
                &self.blur_across_bind_group,
            ),
        ] {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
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
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, scene_bind_group, &[]);
            pass.set_bind_group(1, bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// Rebuilds the size-dependent texture and the bind groups that read it.
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        deferred: &DeferredState,
        hdr_view: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) {
        let half_w = (width / 2).max(1);
        let half_h = (height / 2).max(1);
        let (ssr_texture, ssr_view) = Self::mk_ssr_tex(device, half_w, half_h);
        let (geometry_texture, geometry_view) = Self::mk_ssr_tex(device, half_w, half_h);
        self.prepare_bind_group = Self::mk_textures_bg(
            device,
            &self.prepare_bgl,
            &deferred.normal_roughness_view,
            &deferred.world_position_view,
        );

        self.ssr_bind_group = Self::mk_ssr_bg(
            device,
            &self.ssr_bgl,
            hdr_view,
            &deferred.normal_roughness_view,
            &deferred.world_position_view,
            &deferred.emissive_view,
            &deferred.albedo_metallic_view,
            &deferred.velocity_view,
            &geometry_view,
            &self.nearest_sampler,
            &self.params_buffer,
        );
        self.apply_bind_group = Self::mk_apply_bg(
            device,
            &self.apply_bgl,
            &ssr_view,
            &self.nearest_sampler,
            &deferred.seen_view,
        );
        let (blur_texture, blur_view) = Self::mk_ssr_tex(device, half_w, half_h);
        self.blur_along_bind_group =
            Self::mk_textures_bg(device, &self.blur_bgl, &ssr_view, &geometry_view);
        self.blur_across_bind_group =
            Self::mk_textures_bg(device, &self.blur_bgl, &blur_view, &geometry_view);
        self.blur_texture = blur_texture;
        self.blur_view = blur_view;
        self.geometry_texture = geometry_texture;
        self.geometry_view = geometry_view;

        self.steady_set = Self::mk_steady_set(
            device,
            &self.steady_bgl,
            &self.apply_bgl,
            &ssr_view,
            &self.geometry_view,
            &deferred.seen_view,
            &self.nearest_sampler,
            &self.steady_buffer,
            (half_w, half_h),
        );
        self.last_view = None;
        self.ssr_texture = ssr_texture;
        self.ssr_view = ssr_view;
        self.width = width;
        self.height = height;
    }

    fn mk_ssr_tex(device: &wgpu::Device, w: u32, h: u32) -> (wgpu::Texture, wgpu::TextureView) {
        let t = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ssr_texture"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let v = t.create_view(&wgpu::TextureViewDescriptor::default());
        (t, v)
    }

    fn mk_ssr_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ssr_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    // t_hdr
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
                    // t_normal_roughness
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    // t_world_position
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    // s_nearest
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    // params — the eight shaping numbers, see `SsrParams`.
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    // t_emissive: RT5, whose alpha is the surface's reflectance
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    // t_albedo_metallic: RT0
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    // RT4: the specular tint's hue in `zw` (`gbuffer.wgsl`)
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    // The geometry at the march's resolution (`ssr_prepare.wgsl`).
                    binding: 8,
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

    /// Two unfilterable textures: the resolve's source and the geometry, or the prepare pass's normals
    /// and positions.
    fn mk_blur_bgl(device: &wgpu::Device, label: &str) -> wgpu::BindGroupLayout {
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                multisampled: false,
                view_dimension: wgpu::TextureViewDimension::D2,
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
            },
            count: None,
        };
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &[texture(0), texture(1)],
        })
    }

    fn mk_textures_bg(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        first: &wgpu::TextureView,
        second: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ssr_textures_bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(first),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(second),
                },
            ],
        })
    }

    /// A full-screen pass over one group of inputs into one target: the prepare pass's and the steadying's.
    fn mk_prepare_pipeline(
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        path: &str,
        source: &'static str,
        name: &str,
    ) -> wgpu::RenderPipeline {
        let shader =
            crate::pipeline::shaders::load_shader_composed_with(device, path, source, name, &[]);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ssr_prepare_layout"),
            bind_group_layouts: &[Some(bgl)],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ssr_prepare_pipeline"),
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
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    fn mk_blur_pipeline(
        device: &wgpu::Device,
        scene: &SceneState,
        bgl: &wgpu::BindGroupLayout,
        entry: &str,
    ) -> wgpu::RenderPipeline {
        let shader = crate::pipeline::shaders::load_shader_composed_with(
            device,
            "demo/assets/shaders/ssr_blur.wgsl",
            include_str!("shaders/ssr_blur.wgsl"),
            "SSR Blur Shader",
            &[],
        );
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ssr_blur_layout"),
            bind_group_layouts: &[Some(&scene.global_bind_group_layout), Some(bgl)],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ssr_blur_pipeline"),
            layout: Some(&layout),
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

    fn mk_apply_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ssr_apply_bgl"),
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
                // How much of the G-buffer's surface the frame shows (`DeferredState::seen_view`):
                // the term is added in proportion, so not over what was drawn forward in front of it.
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
            ],
        })
    }

    fn mk_ssr_bg(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        hdr_view: &wgpu::TextureView,
        normal_view: &wgpu::TextureView,
        pos_view: &wgpu::TextureView,
        emissive_view: &wgpu::TextureView,
        albedo_metallic_view: &wgpu::TextureView,
        velocity_view: &wgpu::TextureView,
        geometry_view: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
        params: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ssr_bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(hdr_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(normal_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(pos_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(emissive_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(albedo_metallic_view),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(velocity_view),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(geometry_view),
                },
            ],
        })
    }

    fn mk_apply_bg(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        ssr_view: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
        seen: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ssr_apply_bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(ssr_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(seen),
                },
            ],
        })
    }

    fn mk_ssr_pipeline(
        device: &wgpu::Device,
        scene: &SceneState,
        bgl: &wgpu::BindGroupLayout,
        reflections: &wgpu::BindGroupLayout,
    ) -> wgpu::RenderPipeline {
        let shader = crate::pipeline::shaders::load_shader_composed_with(
            device,
            "demo/assets/shaders/ssr.wgsl",
            include_str!("shaders/ssr.wgsl"),
            "SSR Shader",
            &[(
                "REFLECTION_GROUP",
                naga_oil::compose::ShaderDefValue::UInt(2),
            )],
        );
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ssr_layout"),
            // Group 2 is the irradiance volume's, which holds the reflection probes.
            bind_group_layouts: &[
                Some(&scene.global_bind_group_layout),
                Some(bgl),
                Some(reflections),
            ],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ssr_pipeline"),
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
                // The reflection, and how far its ray went (`hits_view`).
                targets: &[const {
                    Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba16Float,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })
                }; 2],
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

    fn mk_apply_pipeline(
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
    ) -> wgpu::RenderPipeline {
        let shader = load_shader(
            device,
            "demo/assets/shaders/ssr_apply.wgsl",
            include_str!("shaders/ssr_apply.wgsl"),
            "SSR Apply Shader",
        );
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ssr_apply_layout"),
            bind_group_layouts: &[Some(bgl)],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ssr_apply_pipeline"),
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
                    // Screen Space Reflections are additive!
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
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
}

crate::view_targets::screen_targets! {
    SsrState => SsrTargets {
        key apply_bgl: wgpu::BindGroupLayout;
        apply_bind_group: wgpu::BindGroup,
        ssr_bind_group: wgpu::BindGroup,
        ssr_texture: wgpu::Texture,
        ssr_view: wgpu::TextureView,
        geometry_texture: wgpu::Texture,
        geometry_view: wgpu::TextureView,
        prepare_bind_group: wgpu::BindGroup,
        blur_texture: wgpu::Texture,
        blur_view: wgpu::TextureView,
        blur_along_bind_group: wgpu::BindGroup,
        blur_across_bind_group: wgpu::BindGroup,
        steady_set: SteadySet,
        last_view: Option<(gizmo_math::Mat4, gizmo_math::Vec3)>,
        width: u32,
        height: u32,
    }
}
