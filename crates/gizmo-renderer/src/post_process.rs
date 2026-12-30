use crate::gpu_types::PostProcessUniforms;
use wgpu::util::DeviceExt;

/// The post-processing state — the HDR target, the bloom's chain and the composite, their pipelines
/// and their resources.
pub struct PostProcessState {
    /// Layout of the "one HDR texture + sampler" group every pass in the chain binds.
    pub post_bind_group_layout: wgpu::BindGroupLayout,
    /// Layout of the composite pass's group: the bloom, and the depth for DoF.
    pub composite_bloom_bind_group_layout: wgpu::BindGroupLayout,
    /// The [`PostProcessUniforms`] buffer, rewritten each frame.
    pub post_params_buffer: wgpu::Buffer,
    /// Its layout.
    pub post_params_bind_group_layout: wgpu::BindGroupLayout,
    /// Its bind group. Never rebuilt — the buffer outlives every resize.
    pub post_params_bind_group: wgpu::BindGroup,
    /// The bloom's passes ([`BloomPipelines`]); `None` on the forward-only path until a game asks for a
    /// bloom there ([`Renderer::forward_only_bloom`](crate::Renderer::forward_only_bloom)).
    pub bloom_pipelines: Option<BloomPipelines>,
    /// The composite pass: tone map, add bloom, and apply DoF, grain, vignette and aberration.
    pub composite_pipeline: wgpu::RenderPipeline,
    /// The module the pipelines were built from, kept to build them again for another
    /// [`CompositeVariant`].
    pub(crate) shader: wgpu::ShaderModule,
    /// What the composite was last built for. See [`sync_composite`].
    pub(crate) composite_variant: CompositeVariant,
    /// The composites built so far on the forward-only path, by what for: two views of a frame that ask for
    /// different ones, or a game that turns a lens on and off, build each once.
    composites: Vec<(CompositeVariant, wgpu::RenderPipeline)>,
    /// The colour look-up table the composite reads; an empty one of two texels while none is set, which
    /// mode 0 never reads.
    pub(crate) lut_view: wgpu::TextureView,
    /// The fog of war's cells the composite reads (`crate::fog_of_war`): one texel in full sight while none
    /// was sent, which an off fog of war never reads.
    pub(crate) fow_texture: wgpu::Texture,
    /// Its view.
    pub(crate) fow_view: wgpu::TextureView,
    /// Its size in cells.
    pub(crate) fow_size: (u32, u32),
    /// The HDR target the world is rendered into, ahead of tone mapping.
    pub hdr_texture: wgpu::Texture,
    /// Its view.
    pub hdr_texture_view: wgpu::TextureView,
    /// It as an input to the chain.
    pub hdr_bind_group: wgpu::BindGroup,
    /// The composite pass's group 3: the exposure it multiplies by. `None` in the browser, whose
    /// reduced post shader has no such stage. See [`ExposureBinding`].
    pub exposure: Option<ExposureBinding>,
    /// The composite pass's group 4: the G-buffer's velocity target, for object motion blur.
    /// `None` in the browser. See [`VelocityBinding`].
    pub velocity: Option<VelocityBinding>,
    /// The composite pass's group 5: local exposure's grid. `None` on the forward-only path until
    /// [`Renderer::set_local_exposure`](crate::Renderer::set_local_exposure) asks, and then its group 3, in
    /// [`exposure`](Self::exposure)'s place and with it. See [`crate::local_exposure`].
    pub local: Option<crate::local_exposure::LocalExposureBinding>,
    /// The bloom's levels, the first of which is the bloom the composite adds, and the lens flare.
    pub bloom: BloomChain,
    /// The lens flare's parameters ([`LensFlare`]), as its pass reads them; rewritten every frame.
    pub flare_params_buffer: wgpu::Buffer,
    /// Their layout.
    pub flare_params_bind_group_layout: wgpu::BindGroupLayout,
    /// Their group.
    pub flare_params_bind_group: wgpu::BindGroup,
    /// The anamorphic streaks' passes' uniforms ([`LensFlare::streak`]), one a pass, rewritten every frame
    /// they are drawn; in groups of the flare's layout.
    pub streak_params_buffers: Vec<wgpu::Buffer>,
    /// Their groups.
    pub streak_params_bind_groups: Vec<wgpu::BindGroup>,
    /// The bloom and the depth buffer, as the composite pass reads them.
    pub composite_bloom_bind_group: wgpu::BindGroup,
    /// The bloom strength last written to the post uniforms ([`Renderer::update_post_process`]), as
    /// `f32` bits: [`run_bloom`] skips the chain when it is 0 and there is no flare.
    ///
    /// [`Renderer::update_post_process`]: crate::Renderer::update_post_process
    pub(crate) bloom_written: std::sync::atomic::AtomicU32,
}

/// The bloom's three passes, all drawn from `post_process.wgsl`: the first level from the frame's bright
/// part (`fs_bloom_prefilter`), each level after from the one above it (`fs_bloom_down`), and each level
/// taking in the one below it, coming back up (`fs_bloom_up`, blended by the scatter).
pub struct BloomPipelines {
    /// The first level, from the frame.
    pub prefilter: wgpu::RenderPipeline,
    /// A level from the one above it.
    pub down: wgpu::RenderPipeline,
    /// A level's share of the one below it, blended in by the constant ([`Renderer::bloom_scatter`](crate::Renderer::bloom_scatter)).
    pub up: wgpu::RenderPipeline,
    /// The lens flare's source ([`LensFlare`]): what of the first level flares, thresholded texel by texel.
    pub flare_extract: wgpu::RenderPipeline,
    /// The lens flare, from the last level of its source's chain.
    pub flare: wgpu::RenderPipeline,
    /// A pass of the anamorphic streaks ([`LensFlare::streak`]) between their two targets.
    pub streak: wgpu::RenderPipeline,
    /// Their last pass, added to the flare.
    pub streak_add: wgpu::RenderPipeline,
}

/// The lens flare ([`Renderer::lens_flare`](crate::Renderer::lens_flare)): Unreal's image-based one —
/// copies of what is brightest in the frame, scaled and mirrored about its middle (the ghosts), and a ring
/// round the middle (the halo), as a lens's elements reflect a bright light between them
/// (`post_process.wgsl`'s `fs_lens_flare`). Drawn from the bloom's second level, a quarter of the frame's
/// size, and added with the bloom. None by default. What flares is thresholded on the bloom's first level,
/// texel by texel, and then filtered down a chain of its own to a sixteenth of the frame, which the ghosts
/// and the halo copy: soft, as a lens's are, and from the lights that are bright, not the surfaces that are
/// large.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensFlare {
    /// How much of it is added over the frame. 0, the default, draws none.
    pub intensity: f32,
    /// The luminance a texel of the bloom's first level (half the frame's size, the bright part) must pass
    /// to flare, its excess what flares: high, so that lamps, headlights and the sun's glints flare and a
    /// lit window does not.
    pub threshold: f32,
    /// How far the halo stands from the middle of the frame, as a share of the frame (0.45 by default).
    pub halo: f32,
    /// How far apart the halo's red and blue are, as a share of the frame.
    pub chromatic: f32,
    /// How strong the anamorphic streaks are — the same lights drawn out sideways, far across the frame,
    /// as an anamorphic lens draws them. 0, the default, draws none. Their light is the light's own,
    /// spread along the streak, so a streak's strength wants to be several times the ghosts'.
    pub streak: f32,
    /// The luminance a texel of the bloom's first level must pass to streak (as [`threshold`](Self::threshold)
    /// is to flare, and at least it): higher, so that the brightest points streak — a lamp's core, a
    /// headlight facing the camera — and the broad highlights that flare do not draw lines across the frame.
    pub streak_threshold: f32,
    /// How far a streak reaches, as a share of the frame's width: its light falls to a third there.
    pub streak_length: f32,
    /// The streaks' colour: an anamorphic lens's coatings tint them blue.
    pub streak_tint: [f32; 3],
}

impl Default for LensFlare {
    fn default() -> Self {
        Self {
            intensity: 0.0,
            threshold: 1.0,
            halo: 0.45,
            chromatic: 0.006,
            streak: 0.0,
            streak_threshold: 3.0,
            streak_length: 0.12,
            streak_tint: [0.6, 0.75, 1.0],
        }
    }
}

impl LensFlare {
    /// This flare at `intensity` (0 for none).
    #[must_use]
    pub fn with_intensity(mut self, intensity: f32) -> Self {
        self.intensity = intensity;
        self
    }

    /// This flare starting at `threshold`.
    #[must_use]
    pub fn with_threshold(mut self, threshold: f32) -> Self {
        self.threshold = threshold;
        self
    }

    /// This flare with anamorphic streaks of `strength` (0 for none).
    #[must_use]
    pub fn with_streaks(mut self, strength: f32) -> Self {
        self.streak = strength;
        self
    }

    /// This flare's streaks starting at `threshold`.
    #[must_use]
    pub fn with_streak_threshold(mut self, threshold: f32) -> Self {
        self.streak_threshold = threshold;
        self
    }

    /// The streak passes' uniforms for a source `width` texels across, the four one way and then the four
    /// the other: `[step, attenuation, direction, threshold, scale.rgb, 0]` — the first pass of each way's
    /// threshold what the streaks want past the flare's, the others' 0; the last pass's scale half the tint
    /// times the strength, the others' one.
    fn streak_passes(&self, width: u32) -> [[f32; 8]; 2 * STREAK_PASSES] {
        let strength = if self.streak.is_finite() {
            self.streak.clamp(0.0, 1000.0)
        } else {
            0.0
        };
        let length = if self.streak_length.is_finite() {
            self.streak_length.clamp(0.001, 4.0)
        } else {
            0.25
        };
        // The power whose distance in texels falls to a third (1/e) at `length` of the width.
        let attenuation = (-1.0 / (length * width.max(1) as f32)).exp();
        let [_, flare_threshold, ..] = self.params();
        let past = if self.streak_threshold.is_finite() {
            (self.streak_threshold - flare_threshold).max(0.0)
        } else {
            0.0
        };
        std::array::from_fn(|i| {
            let (n, direction) = (
                i % STREAK_PASSES,
                if i < STREAK_PASSES { 1.0 } else { -1.0 },
            );
            let scale = if n + 1 == STREAK_PASSES {
                self.streak_tint.map(|c| {
                    if c.is_finite() {
                        c.max(0.0) * strength * 0.5
                    } else {
                        0.0
                    }
                })
            } else {
                [1.0; 3]
            };
            let threshold = if n == 0 { past } else { 0.0 };
            [
                4f32.powi(n as i32),
                attenuation,
                direction,
                threshold,
                scale[0],
                scale[1],
                scale[2],
                0.0,
            ]
        })
    }

    /// Whether this flare adds nothing: no ghosts or halo, and no streaks.
    fn is_dark(&self) -> bool {
        let streak = self.streak.is_finite()
            && self.streak > 0.0
            && self.streak_tint.iter().any(|&c| c.is_finite() && c > 0.0);
        self.params()[0] <= 0.0 && !streak
    }

    /// What its pass reads, every number made safe: `[intensity, threshold, halo, chromatic]`.
    fn params(&self) -> [f32; 4] {
        let safe = |v: f32, lo: f32, hi: f32, default: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                default
            }
        };
        [
            safe(self.intensity, 0.0, 100.0, 0.0),
            safe(self.threshold, 0.0, 1e6, 1.0),
            safe(self.halo, 0.0, 1.0, 0.45),
            safe(self.chromatic, 0.0, 0.1, 0.006),
        ]
    }
}

/// The anamorphic streaks' passes each way ([`LensFlare::streak`]): taps 1, 4, 16 and 64 texels apart.
const STREAK_PASSES: usize = 4;

/// The most levels the bloom's chain has.
pub const BLOOM_LEVELS: u32 = 8;
/// The short side, in texels, that the chain halves down to and no further.
pub const BLOOM_SMALLEST: u32 = 8;
/// The bloom's default strength (`Renderer::bloom_intensity`, `PostProcess::bloom_intensity`): Unreal's.
/// Its bloom adds six blurs of the frame at an intensity of 0.675, tinted 0.35, 0.14, 0.12, 0.07, 0.07 and
/// 0.06 — about 0.54 of the frame's light, all told. This chain's levels add to one, so its intensity is
/// that share. It was 0.8 while the bloom was a blur a couple of pixels wide, where most of what it added
/// fell back on the clipped highlight that made it; spread across the frame, 0.8 of a sun's reflection in
/// a mirror whitened the whole mirror.
pub const DEFAULT_BLOOM_INTENSITY: f32 = 0.5;
/// [`Renderer::bloom_scatter`](crate::Renderer::bloom_scatter)'s default: as Unity's bloom has it, wide
/// enough that a street lamp's glow reaches across the road, and most of the light still near the lamp.
pub const DEFAULT_BLOOM_SCATTER: f32 = 0.7;

/// The size of the bloom's first level for a `width × height` frame, half each way, and how many levels
/// its chain has: halving until the short side would fall under [`BLOOM_SMALLEST`], at most
/// [`BLOOM_LEVELS`]. Seven for 1080p, from 960×540 down to 15×8.
#[must_use]
pub fn bloom_levels(width: u32, height: u32) -> ((u32, u32), u32) {
    let first = ((width / 2).max(1), (height / 2).max(1));
    let (mut short, mut levels) = (first.0.min(first.1), 1);
    while levels < BLOOM_LEVELS && short / 2 >= BLOOM_SMALLEST {
        short /= 2;
        levels += 1;
    }
    (first, levels)
}

/// The bloom's levels: one texture, its first mip half the frame's size and each after half the one
/// before ([`bloom_levels`]). Each level is a render target and, in a group of its own, a source. Beside
/// them, the lens flare's ([`LensFlare`]): its source's chain — a quarter of the frame, then an eighth and
/// a sixteenth — and its target, a quarter of the frame.
#[derive(Clone)]
pub struct BloomChain {
    texture: wgpu::Texture,
    targets: Vec<wgpu::TextureView>,
    sources: Vec<wgpu::BindGroup>,
    flare_targets: Vec<wgpu::TextureView>,
    flare_sources: Vec<wgpu::BindGroup>,
    streak_targets: [wgpu::TextureView; 2],
    streak_sources: [wgpu::BindGroup; 2],
    flare_texture: wgpu::Texture,
    /// The first level: the finished bloom, as the composite reads it.
    pub view: wgpu::TextureView,
    /// The lens flare, its strength in it, as the composite reads it.
    pub flare: wgpu::TextureView,
}

impl BloomChain {
    /// The chain for a `width × height` frame, each level's source group in `post_bgl` with `sampler`. A
    /// texel on the forward-only path, whose composite never samples it until a game asks for a bloom
    /// there ([`Renderer::forward_only_bloom`](crate::Renderer::forward_only_bloom)).
    pub fn new(
        device: &wgpu::Device,
        post_bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        width: u32,
        height: u32,
    ) -> Self {
        if cfg!(gizmo_forward_only) {
            return Self::sized(device, post_bgl, sampler, 1, 1);
        }
        Self::sized(device, post_bgl, sampler, width, height)
    }

    fn sized(
        device: &wgpu::Device,
        post_bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        width: u32,
        height: u32,
    ) -> Self {
        let ((w, h), levels) = bloom_levels(width, height);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Bloom Chain"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let level = |mip: u32| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some("Bloom Level"),
                base_mip_level: mip,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let targets: Vec<wgpu::TextureView> = (0..levels).map(level).collect();
        let sources = targets
            .iter()
            .map(|view| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("bloom_level_bind_group"),
                    layout: post_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(sampler),
                        },
                    ],
                })
            })
            .collect();
        // The flare's: its source's chain, from a quarter of the frame down to a sixteenth, and its target.
        let (fw, fh) = ((w / 2).max(1), (h / 2).max(1));
        let flare_levels = 3u32.min(fw.min(fh).ilog2() + 1);
        let chain = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Lens Flare Source"),
            size: wgpu::Extent3d {
                width: fw,
                height: fh,
                depth_or_array_layers: 1,
            },
            mip_level_count: flare_levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let flare_targets: Vec<wgpu::TextureView> = (0..flare_levels)
            .map(|mip| {
                chain.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("Lens Flare Source Level"),
                    base_mip_level: mip,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let flare_sources = flare_targets
            .iter()
            .map(|view| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("lens_flare_source_bind_group"),
                    layout: post_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(sampler),
                        },
                    ],
                })
            })
            .collect();
        // The streaks' two targets, the size of the flare's source: each pass reads one, writes the other.
        let streak_target = |label: &str| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: fw,
                        height: fh,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba16Float,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let streak_targets = [
            streak_target("Anamorphic Streak A"),
            streak_target("Anamorphic Streak B"),
        ];
        let streak_sources = streak_targets.clone().map(|view| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("anamorphic_streak_bind_group"),
                layout: post_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                ],
            })
        });
        let flare_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Lens Flare"),
            size: wgpu::Extent3d {
                width: fw,
                height: fh,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let flare = flare_texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            view: level(0),
            texture,
            targets,
            sources,
            flare_targets,
            flare_sources,
            streak_targets,
            streak_sources,
            flare_texture,
            flare,
        }
    }

    /// The lens flare's texture: for reading the flare back.
    #[must_use]
    pub fn flare_texture(&self) -> &wgpu::Texture {
        &self.flare_texture
    }

    /// How many levels the chain has.
    #[must_use]
    pub fn levels(&self) -> u32 {
        self.targets.len() as u32
    }

    /// The texture, every level a mip of it: for reading the bloom back.
    #[must_use]
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }
}

impl PostProcessState {
    /// Clears what the composite reads of the bloom and the flare, for a frame that draws neither.
    pub fn clear_bloom(&self, encoder: &mut wgpu::CommandEncoder) {
        for (label, view) in [
            ("Bloom Clear", &self.bloom.view),
            ("Lens Flare Clear", &self.bloom.flare),
        ] {
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
        }
    }

    /// Records the bloom: the bright part of the HDR target filtered down the chain level by level and
    /// back up, each level on the way up taking `scatter` (0–1) of the one below it and keeping the rest
    /// of its own — weights that add to one, so the bloom holds the bright part's light at any scatter,
    /// tight at 0 and wide towards 1. Into [`BloomChain::view`]. Between the way down and the way up, the
    /// lens flare `flare` from the second level, into [`BloomChain::flare`] — cleared to black while its
    /// intensity is 0. Nothing on the forward-only path without a bloom.
    pub fn record_bloom(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scatter: f32,
        flare: LensFlare,
    ) {
        let Some(pipelines) = self.bloom_pipelines.as_ref() else {
            return;
        };
        let streaks = flare.streak_passes(self.bloom.flare_texture.width());
        let streak = streaks[STREAK_PASSES - 1][4..7].iter().any(|&c| c > 0.0);
        if streak {
            for (buffer, pass) in self.streak_params_buffers.iter().zip(&streaks) {
                queue.write_buffer(buffer, 0, bytemuck::cast_slice(pass));
            }
        }
        let flare = flare.params();
        queue.write_buffer(&self.flare_params_buffer, 0, bytemuck::cast_slice(&flare));
        let scatter = f64::from(if scatter.is_finite() {
            scatter.clamp(0.0, 1.0)
        } else {
            DEFAULT_BLOOM_SCATTER
        });
        let chain = &self.bloom;
        let draw = |encoder: &mut wgpu::CommandEncoder,
                    label: &str,
                    target: &wgpu::TextureView,
                    pipeline: &wgpu::RenderPipeline,
                    source: &wgpu::BindGroup,
                    params: bool,
                    blend: Option<f64>| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        // On the way up the level keeps what it holds, which the blend weighs.
                        load: if blend.is_some() {
                            wgpu::LoadOp::Load
                        } else {
                            wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, source, &[]);
            if params {
                pass.set_bind_group(2, &self.post_params_bind_group, &[]);
            }
            if let Some(s) = blend {
                pass.set_blend_constant(wgpu::Color {
                    r: s,
                    g: s,
                    b: s,
                    a: s,
                });
            }
            pass.draw(0..3, 0..1);
        };
        let levels = chain.targets.len();
        draw(
            encoder,
            "Bloom Prefilter",
            &chain.targets[0],
            &pipelines.prefilter,
            &self.hdr_bind_group,
            true,
            None,
        );
        for i in 1..levels {
            draw(
                encoder,
                "Bloom Down",
                &chain.targets[i],
                &pipelines.down,
                &chain.sources[i - 1],
                false,
                None,
            );
        }
        // The flare, while the first level still holds the bright part alone; the way up blends it. Its
        // source thresholded on that level, filtered down its own chain, and copied from the last level.
        if flare[0] > 0.0 || streak {
            let source = |encoder: &mut wgpu::CommandEncoder,
                          target: &wgpu::TextureView,
                          pipeline: &wgpu::RenderPipeline,
                          from: &wgpu::BindGroup| {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Lens Flare Source"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    ..Default::default()
                });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, from, &[]);
                pass.set_bind_group(1, &self.flare_params_bind_group, &[]);
                pass.draw(0..3, 0..1);
            };
            source(
                encoder,
                &chain.flare_targets[0],
                &pipelines.flare_extract,
                &chain.sources[0],
            );
            for i in 1..chain.flare_targets.len() {
                source(
                    encoder,
                    &chain.flare_targets[i],
                    &pipelines.down,
                    &chain.flare_sources[i - 1],
                );
            }
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Lens Flare"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &chain.flare,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            if flare[0] > 0.0 {
                pass.set_pipeline(&pipelines.flare);
                pass.set_bind_group(
                    0,
                    chain.flare_sources.last().expect("a level at least"),
                    &[],
                );
                pass.set_bind_group(1, &self.flare_params_bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        // The streaks: from the flare's quarter-size source, back and forth between their two targets, the
        // last pass added to the flare.
        if streak {
            for (i, params) in self.streak_params_bind_groups.iter().enumerate() {
                // Each way's passes: from the flare's source, back and forth, the last added to the flare.
                let n = i % STREAK_PASSES;
                let last = n + 1 == STREAK_PASSES;
                let (target, from) = match n {
                    0 => (&chain.streak_targets[0], &chain.flare_sources[0]),
                    _ if last => (&chain.flare, &chain.streak_sources[(n + 1) % 2]),
                    _ => (
                        &chain.streak_targets[n % 2],
                        &chain.streak_sources[(n + 1) % 2],
                    ),
                };
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Anamorphic Streak"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: if last {
                                wgpu::LoadOp::Load
                            } else {
                                wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                            },
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    ..Default::default()
                });
                pass.set_pipeline(if last {
                    &pipelines.streak_add
                } else {
                    &pipelines.streak
                });
                pass.set_bind_group(0, from, &[]);
                pass.set_bind_group(1, params, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        for i in (0..levels.saturating_sub(1)).rev() {
            draw(
                encoder,
                "Bloom Up",
                &chain.targets[i],
                &pipelines.up,
                &chain.sources[i + 1],
                false,
                Some(scatter),
            );
        }
    }
}

/// The post chain's own bind group layouts.
struct PostLayouts {
    /// A texture and its sampler: what each bloom level and the HDR image are read as.
    post: wgpu::BindGroupLayout,
    /// The composite's inputs — see [`PostLayouts::new`].
    composite: wgpu::BindGroupLayout,
    /// The post uniforms (`PostProcessUniforms`).
    params: wgpu::BindGroupLayout,
    /// The lens flare's uniforms, and each anamorphic streak pass's.
    flare: wgpu::BindGroupLayout,
}

impl PostLayouts {
    /// The composite reads the HDR image and its sampler (0, 1), the scene depth (2), the colour
    /// look-up table through binding 1's sampler (3, `crate::color_lut`) and the lens flare (4,
    /// `BloomChain::flare`), and the fog of war's cells (5, `crate::fog_of_war`). The forward-only path
    /// reads the bloom and the flare only where a game asked for them there.
    fn new(device: &wgpu::Device) -> Self {
        use crate::descriptors::{buffer_entry, fragment_sampler, fragment_texture};
        use wgpu::{TextureSampleType as Sample, TextureViewDimension as Dim};
        let filtered = Sample::Float { filterable: true };
        let layout = |label: &str, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let image = [
            fragment_texture(0, Dim::D2, filtered),
            fragment_sampler(1, wgpu::SamplerBindingType::Filtering),
        ];
        let mut composite = image.to_vec();
        composite.push(fragment_texture(2, Dim::D2, Sample::Depth));
        composite.push(fragment_texture(3, Dim::D3, filtered));
        composite.push(fragment_texture(4, Dim::D2, filtered));
        composite.push(fragment_texture(5, Dim::D2, filtered));
        let uniform = [buffer_entry(
            0,
            wgpu::ShaderStages::FRAGMENT,
            wgpu::BufferBindingType::Uniform,
        )];
        Self {
            post: layout("post_bind_group_layout", &image),
            composite: layout("composite_bloom_bind_group_layout", &composite),
            params: layout("post_params_bind_group_layout", &uniform),
            flare: layout("flare_params_bind_group_layout", &uniform),
        }
    }
}

/// Builds the whole post-process chain: shaders, three pipelines, every target and every bind
/// group.
///
/// The shader is loaded through the disk-override path on native (so it hot-reloads) and from a
/// separate, reduced `post_process_wasm.wgsl` in the browser.
pub fn build_post_process_resources(
    device: &wgpu::Device,
    surface_format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    depth_view: &wgpu::TextureView,
) -> PostProcessState {
    let post_shader = post_shader_module(device, ReducedExposure::Camera);

    let PostLayouts {
        post: post_bind_group_layout,
        composite: composite_bloom_bind_group_layout,
        params: post_params_bind_group_layout,
        flare: flare_params_bind_group_layout,
    } = PostLayouts::new(device);
    let uniform_group = |label: &str, layout: &wgpu::BindGroupLayout, buffer: &wgpu::Buffer| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        })
    };
    let post_params_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Post Process Params Buffer"),
        // The neutral look lives in `PostProcessUniforms::default()` (frame_uniforms.rs), which is
        // where the per-knob reasoning went with it — this was its only definition before.
        contents: bytemuck::cast_slice(&[PostProcessUniforms::default()]),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let post_params_bind_group = uniform_group(
        "post_params_bind_group",
        &post_params_bind_group_layout,
        &post_params_buffer,
    );

    #[cfg(not(gizmo_forward_only))]
    let exposure = Some(build_exposure_binding(device));
    #[cfg(gizmo_forward_only)]
    let exposure: Option<ExposureBinding> = None;
    #[cfg(not(gizmo_forward_only))]
    let velocity = Some(build_velocity_binding(device));
    #[cfg(gizmo_forward_only)]
    let velocity: Option<VelocityBinding> = None;
    #[cfg(not(gizmo_forward_only))]
    let local = Some(crate::local_exposure::build_binding(device, None));
    #[cfg(gizmo_forward_only)]
    let local: Option<crate::local_exposure::LocalExposureBinding> = None;

    let flare_params_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Lens Flare Params"),
        contents: bytemuck::cast_slice(&LensFlare::default().params()),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let flare_params_bind_group = uniform_group(
        "flare_params_bind_group",
        &flare_params_bind_group_layout,
        &flare_params_buffer,
    );
    let streak_params_buffers: Vec<wgpu::Buffer> = (0..2 * STREAK_PASSES)
        .map(|_| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Anamorphic Streak Pass"),
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        })
        .collect();
    let streak_params_bind_groups = streak_params_buffers
        .iter()
        .map(|buffer| {
            uniform_group(
                "anamorphic_streak_pass_bind_group",
                &flare_params_bind_group_layout,
                buffer,
            )
        })
        .collect();

    let composite_variant = CompositeVariant::default();
    let (bloom_pipelines, composite_pipeline) = build_post_pipelines(
        device,
        &post_shader,
        &post_bind_group_layout,
        &flare_params_bind_group_layout,
        &composite_bloom_bind_group_layout,
        &post_params_bind_group_layout,
        exposure.as_ref().map(|e| &e.layout),
        velocity.as_ref().map(|v| &v.layout),
        local.as_ref().map(|l| &l.layout),
        surface_format,
        composite_variant,
    );

    let post_sampler = create_post_sampler(device);
    let lut_view = crate::color_lut::unset_view(device);
    let (fow_texture, fow_view) = fow_texture(device, 1, 1);
    let (hdr_texture, hdr_texture_view, hdr_bind_group, bloom, composite_bloom_bind_group) =
        create_post_textures(
            device,
            &post_bind_group_layout,
            &composite_bloom_bind_group_layout,
            &post_sampler,
            width,
            height,
            depth_view,
            &lut_view,
            &fow_view,
        );

    PostProcessState {
        bloom_written: std::sync::atomic::AtomicU32::new(
            PostProcessUniforms::default().bloom_intensity.to_bits(),
        ),
        post_bind_group_layout,
        composite_bloom_bind_group_layout,
        post_params_buffer,
        post_params_bind_group_layout,
        post_params_bind_group,
        bloom_pipelines,
        composite_pipeline,
        shader: post_shader,
        composite_variant,
        composites: Vec::new(),
        lut_view,
        fow_texture,
        fow_view,
        fow_size: (1, 1),
        hdr_texture,
        hdr_texture_view,
        hdr_bind_group,
        bloom,
        flare_params_buffer,
        flare_params_bind_group_layout,
        flare_params_bind_group,
        streak_params_buffers,
        streak_params_bind_groups,
        composite_bloom_bind_group,
        exposure,
        velocity,
        local,
    }
}

/// The composite pass's **exposure input** — group 3, one read-only storage `f32`.
///
/// It is where [`AutoExposureState`](crate::auto_exposure::AutoExposureState) delivers its result
/// without the CPU seeing it. While auto exposure is off the pass binds
/// [`neutral_bind_group`](Self::neutral_bind_group), whose buffer holds exactly `1.0`, so the
/// multiplication leaves every pixel bit-identical.
#[non_exhaustive]
pub struct ExposureBinding {
    /// The group-3 layout, shared by the neutral group and every auto-exposure state's.
    pub layout: wgpu::BindGroupLayout,
    /// A buffer holding `1.0`.
    pub neutral_buffer: wgpu::Buffer,
    /// Group 3 bound to [`neutral_buffer`](Self::neutral_buffer).
    pub neutral_bind_group: wgpu::BindGroup,
}

/// The composite pass's **velocity input** — group 4, one texture: the G-buffer's per-pixel motion
/// (`DeferredState::velocity_view`, see [`crate::motion`]), which camera *and object* motion blur
/// read. Built per frame around the deferred state's view; a renderer without one binds
/// [`placeholder_bind_group`](Self::placeholder_bind_group), a 1×1 zero.
#[non_exhaustive]
pub struct VelocityBinding {
    /// The group-4 layout.
    pub layout: wgpu::BindGroupLayout,
    /// Group 4 bound to a 1×1 texture of zero velocity.
    pub placeholder_bind_group: wgpu::BindGroup,
}

/// The layout of the composite pass's velocity group (see [`VelocityBinding`]).
pub fn velocity_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("velocity_bind_group_layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                multisampled: false,
                view_dimension: wgpu::TextureViewDimension::D2,
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
            },
            count: None,
        }],
    })
}

/// Group 4 around `view` — a velocity texture.
pub fn velocity_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("velocity_bind_group"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(view),
        }],
    })
}

#[cfg(not(gizmo_forward_only))]
fn build_velocity_binding(device: &wgpu::Device) -> VelocityBinding {
    let layout = velocity_layout(device);
    let placeholder = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("velocity_placeholder"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::motion::VELOCITY_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default());
    let placeholder_bind_group = velocity_bind_group(device, &layout, &placeholder);
    VelocityBinding {
        layout,
        placeholder_bind_group,
    }
}

/// The layout of the composite pass's exposure group (see [`ExposureBinding`]).
pub fn exposure_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("exposure_bind_group_layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

fn build_exposure_binding(device: &wgpu::Device) -> ExposureBinding {
    let layout = exposure_layout(device);
    let neutral_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("neutral_exposure"),
        contents: bytemuck::cast_slice(&[1.0f32, 0.0, 0.0, 0.0]),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let neutral_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("neutral_exposure"),
        layout: &layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: neutral_buffer.as_entire_binding(),
        }],
    });
    ExposureBinding {
        layout,
        neutral_buffer,
        neutral_bind_group,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_post_pipelines(
    device: &wgpu::Device,
    post_shader: &wgpu::ShaderModule,
    post_bgl: &wgpu::BindGroupLayout,
    flare_bgl: &wgpu::BindGroupLayout,
    composite_bloom_bgl: &wgpu::BindGroupLayout,
    post_params_bgl: &wgpu::BindGroupLayout,
    exposure_bgl: Option<&wgpu::BindGroupLayout>,
    velocity_bgl: Option<&wgpu::BindGroupLayout>,
    local_bgl: Option<&wgpu::BindGroupLayout>,
    surface_format: wgpu::TextureFormat,
    variant: CompositeVariant,
) -> (Option<BloomPipelines>, wgpu::RenderPipeline) {
    // The bloom's: on the forward-only path only where the game asked for one there.
    let bloom_pipelines = (!cfg!(gizmo_forward_only) || variant.bloom).then(|| {
        let pipeline =
            |label: &str, layout: &wgpu::PipelineLayout, entry: &str, blend: wgpu::BlendState| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(layout),
                    vertex: wgpu::VertexState {
                        module: post_shader,
                        entry_point: Some("vs_fullscreen"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: post_shader,
                        entry_point: Some(entry),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: wgpu::TextureFormat::Rgba16Float,
                            blend: Some(blend),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        ..Default::default()
                    },
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };
        // The prefilter reads the frame and the parameters (its threshold), at group 2 as the composite
        // reads them; the levels read a level.
        let prefilter_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Bloom Prefilter Pipeline Layout"),
            bind_group_layouts: &[Some(post_bgl), None, Some(post_params_bgl)],
            immediate_size: 0,
        });
        let level_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Bloom Level Pipeline Layout"),
            bind_group_layouts: &[Some(post_bgl)],
            immediate_size: 0,
        });
        // Up the chain: the scatter (the blend constant) of what the pass draws, the rest of what the level holds.
        let scatter = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Constant,
            dst_factor: wgpu::BlendFactor::OneMinusConstant,
            operation: wgpu::BlendOperation::Add,
        };
        let flare_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Lens Flare Pipeline Layout"),
            bind_group_layouts: &[Some(post_bgl), Some(flare_bgl)],
            immediate_size: 0,
        });
        BloomPipelines {
            flare_extract: pipeline(
                "Lens Flare Source Pipeline",
                &flare_layout,
                "fs_flare_extract",
                wgpu::BlendState::REPLACE,
            ),
            flare: pipeline(
                "Lens Flare Pipeline",
                &flare_layout,
                "fs_lens_flare",
                wgpu::BlendState::REPLACE,
            ),
            streak: pipeline(
                "Anamorphic Streak Pipeline",
                &flare_layout,
                "fs_flare_streak",
                wgpu::BlendState::REPLACE,
            ),
            streak_add: pipeline(
                "Anamorphic Streak Add Pipeline",
                &flare_layout,
                "fs_flare_streak",
                wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::One,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent::REPLACE,
                },
            ),
            prefilter: pipeline(
                "Bloom Prefilter Pipeline",
                &prefilter_layout,
                "fs_bloom_prefilter",
                wgpu::BlendState::REPLACE,
            ),
            down: pipeline(
                "Bloom Down Pipeline",
                &level_layout,
                "fs_bloom_down",
                wgpu::BlendState::REPLACE,
            ),
            up: pipeline(
                "Bloom Up Pipeline",
                &level_layout,
                "fs_bloom_up",
                wgpu::BlendState {
                    color: scatter,
                    alpha: scatter,
                },
            ),
        }
    });

    let composite_pipeline = build_composite_pipeline(
        device,
        post_shader,
        post_bgl,
        composite_bloom_bgl,
        post_params_bgl,
        exposure_bgl,
        velocity_bgl,
        local_bgl,
        surface_format,
        variant,
    );
    (bloom_pipelines, composite_pipeline)
}

/// The composite's pipeline, for `variant` on the forward-only path.
#[allow(clippy::too_many_arguments)]
fn build_composite_pipeline(
    device: &wgpu::Device,
    post_shader: &wgpu::ShaderModule,
    post_bgl: &wgpu::BindGroupLayout,
    composite_bloom_bgl: &wgpu::BindGroupLayout,
    post_params_bgl: &wgpu::BindGroupLayout,
    exposure_bgl: Option<&wgpu::BindGroupLayout>,
    velocity_bgl: Option<&wgpu::BindGroupLayout>,
    local_bgl: Option<&wgpu::BindGroupLayout>,
    surface_format: wgpu::TextureFormat,
    variant: CompositeVariant,
) -> wgpu::RenderPipeline {
    // On the forward-only path, of four groups, local exposure's is the exposure's too.
    let (exposure_bgl, local_bgl) = if cfg!(gizmo_forward_only) {
        (local_bgl.or(exposure_bgl), None)
    } else {
        (exposure_bgl, local_bgl)
    };
    let composite_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Composite Pipeline Layout"),
        // Group 3 only where the composite reads an exposure buffer.
        bind_group_layouts: &[
            Some(post_bgl),
            Some(composite_bloom_bgl),
            Some(post_params_bgl),
            exposure_bgl,
            velocity_bgl,
            local_bgl,
        ][..match (exposure_bgl, velocity_bgl, local_bgl) {
            (Some(_), Some(_), Some(_)) => 6,
            (Some(_), Some(_), None) => 5,
            (Some(_), None, _) => 4,
            _ => 3,
        }],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Composite Pipeline"),
        layout: Some(&composite_layout),
        vertex: wgpu::VertexState {
            module: post_shader,
            entry_point: Some("vs_fullscreen"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: post_shader,
            entry_point: Some("fs_composite"),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &composite_constants(surface_format, variant)[..],
                ..Default::default()
            },
            targets: &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

/// Recompiles just the post-process pipelines against a new shader module, leaving every texture and
/// bind group in place — what shader hot-reload calls.
pub fn rebuild_post_pipelines(renderer: &mut crate::Renderer, post_shader: &wgpu::ShaderModule) {
    let variant = renderer.post.composite_variant;
    let (bloom, c) = build_post_pipelines(
        &renderer.device,
        post_shader,
        &renderer.post.post_bind_group_layout,
        &renderer.post.flare_params_bind_group_layout,
        &renderer.post.composite_bloom_bind_group_layout,
        &renderer.post.post_params_bind_group_layout,
        renderer.post.exposure.as_ref().map(|e| &e.layout),
        renderer.post.velocity.as_ref().map(|v| &v.layout),
        renderer.post.local.as_ref().map(|l| &l.layout),
        renderer.config.format,
        variant,
    );
    renderer.post.bloom_pipelines = bloom;
    renderer.post.composite_pipeline = c;
    renderer.post.composites.clear();
    renderer.post.shader = post_shader.clone();
    renderer.post.composite_variant = variant;
}

/// What the reduced composite (`post_process_wasm.wgsl`) is built for: its pipeline constants, which a
/// phone compiles as constants and so pays for no curve or dither it is not using. The desktop composite
/// reads the same choices from its parameters every frame and has no such constants.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CompositeVariant {
    /// `TonemapCurve::as_f32`.
    pub(crate) tonemap_curve: f32,
    pub(crate) deband_dither: bool,
    /// Whether there is a vignette at all; how strong stays a parameter.
    pub(crate) vignette: bool,
    /// Whether there is film grain at all.
    pub(crate) film_grain: bool,
    /// Whether the lens has a chromatic aberration at all, and a depth of field.
    pub(crate) aberration: bool,
    pub(crate) depth_of_field: bool,
    /// Whether the shutter leaves any motion blur.
    pub(crate) motion_blur: bool,
    /// The colour look-up table's mode, 0 for none.
    pub(crate) color_lut: f32,
    /// Whether the bloom and the lens flare are drawn at all ([`Renderer::forward_only_bloom`]); how strong
    /// stays a parameter, so that a view without one beside a view with one builds nothing again.
    ///
    /// [`Renderer::forward_only_bloom`]: crate::Renderer::forward_only_bloom
    pub(crate) bloom: bool,
}

impl Default for CompositeVariant {
    fn default() -> Self {
        Self {
            tonemap_curve: crate::gpu_types::TonemapCurve::default().as_f32(),
            deband_dither: false,
            vignette: false,
            film_grain: false,
            aberration: false,
            depth_of_field: false,
            motion_blur: false,
            color_lut: 0.0,
            bloom: false,
        }
    }
}

impl CompositeVariant {
    /// What a frame's parameters ask for: the renderer's, or a camera's `PostProcess` grade on top.
    pub(crate) fn of(uniforms: &PostProcessUniforms, bloom: bool) -> Self {
        Self {
            bloom,
            tonemap_curve: uniforms.tonemap_curve,
            deband_dither: uniforms.deband_dither > 0.5,
            vignette: uniforms.vignette_intensity > 0.0,
            film_grain: uniforms.film_grain_intensity > 0.0,
            aberration: uniforms.chromatic_aberration > 0.0,
            depth_of_field: uniforms.dof_blur_size > 0.0,
            motion_blur: uniforms.motion_blur > 0.0,
            color_lut: uniforms.color_lut[0],
        }
    }
}

/// Builds the post pipelines again when this frame's `uniforms` ask for another tone curve, dither,
/// vignette or grain than they were built for, on the forward-only path, whose composite takes those as
/// pipeline constants. Call it once a frame with what is about to be written; it does nothing when nothing
/// changed, and nothing on the desktop.
pub fn sync_composite(renderer: &mut crate::Renderer, uniforms: &PostProcessUniforms) {
    let wanted = CompositeVariant::of(uniforms, renderer.forward_only_bloom);
    if !cfg!(gizmo_forward_only) || wanted == renderer.post.composite_variant {
        return;
    }
    let post = &mut renderer.post;
    let (had, built) = (post.composite_variant, post.composite_pipeline.clone());
    post.composite_variant = wanted;
    if had.bloom != wanted.bloom {
        let shader = post.shader.clone();
        rebuild_post_pipelines(renderer, &shader);
        return;
    }
    if !post.composites.iter().any(|(v, _)| *v == had) {
        post.composites.push((had, built));
    }
    if let Some((_, kept)) = post.composites.iter().find(|(v, _)| *v == wanted) {
        post.composite_pipeline = kept.clone();
        return;
    }
    post.composite_pipeline = build_composite_pipeline(
        &renderer.device,
        &post.shader,
        &post.post_bind_group_layout,
        &post.composite_bloom_bind_group_layout,
        &post.post_params_bind_group_layout,
        post.exposure.as_ref().map(|e| &e.layout),
        post.velocity.as_ref().map(|v| &v.layout),
        post.local.as_ref().map(|l| &l.layout),
        renderer.config.format,
        wanted,
    );
}

/// The source of the post shader: `display.wgsl` (the tone curves), `post_common.wgsl` (the parameters, the
/// vignette and the dither, which both composites share), `post_bloom.wgsl` (the bloom's and the lens flare's
/// passes), `post_lens.wgsl` (the lens, the shutter and the water), `post_local.wgsl` (local exposure) and then
/// `main`, the composite itself.
#[cfg_attr(gizmo_forward_only, allow(dead_code))]
pub(crate) fn post_shader_source(common: &str, main: &str) -> String {
    composite_source(common, LOCAL_EXPOSURE_WGSL, main)
}

const LOCAL_EXPOSURE_WGSL: &str = include_str!("shaders/post_local.wgsl");

/// [`post_shader_source`], with `local` in local exposure's place.
fn composite_source(common: &str, local: &str, main: &str) -> String {
    // The height fog first (`fog.wgsl`, the scene's own function: the composite mixes a fog in the display
    // encoding) and the way to the display, without their import paths, which are the composer's and not WGSL.
    let plain = |module: &str| -> String {
        module
            .lines()
            .filter(|l| !l.trim_start().starts_with("#define_import_path"))
            .map(|l| format!("{l}\n"))
            .collect()
    };
    let fog = plain(crate::pipeline::shaders::FOG_WGSL);
    let display = plain(crate::pipeline::shaders::DISPLAY_WGSL);
    let (bloom, lens) = (
        include_str!("shaders/post_bloom.wgsl"),
        include_str!("shaders/post_lens.wgsl"),
    );
    format!("{fog}\n{display}\n{common}\n{bloom}\n{lens}\n{local}\n{main}")
}

/// How the reduced composite is exposed besides the camera's own. A source each and not a constant: a shader that
/// names the buffer and the grid needs them bound whether it reads them or not, and WebGL has none to bind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReducedExposure {
    /// By nothing more.
    Camera,
    /// By what auto exposure left in the buffer of group 3 ([`ExposureBinding`]).
    Auto,
    /// By that, and for each pixel's neighbourhood by the grid beside it (`crate::local_exposure`).
    Local,
}

impl ReducedExposure {
    /// What `post` has the inputs of.
    pub(crate) fn of(post: &PostProcessState) -> Self {
        if post.local.is_some() {
            Self::Local
        } else if post.exposure.is_some() {
            Self::Auto
        } else {
            Self::Camera
        }
    }

    /// What the composite reads it through.
    fn source(self) -> String {
        let exposure = match self {
            Self::Camera => "fn adapted_exposure() -> f32 { return 1.0; }",
            Self::Auto | Self::Local => {
                "@group(3) @binding(0) var<storage, read> auto_exposure: array<f32>;\n\
                 fn adapted_exposure() -> f32 { return auto_exposure[0]; }"
            }
        };
        let local = match self {
            Self::Camera | Self::Auto => {
                "fn local_exposure(colour: vec3<f32>, uv: vec2<f32>, exposure: f32) -> vec3<f32> { return colour; }"
                    .to_string()
            }
            Self::Local => format!(
                "@group(3) @binding(1) var t_local: texture_3d<f32>;\n\
                 @group(3) @binding(2) var s_local: sampler;\n\
                 @group(3) @binding(3) var<uniform> local: LocalParams;\n{LOCAL_EXPOSURE_WGSL}"
            ),
        };
        format!("{exposure}\n{local}")
    }
}

/// The reduced composite's source, exposed by `exposure`.
#[cfg_attr(not(gizmo_forward_only), allow(dead_code))]
pub(crate) fn reduced_shader_source(exposure: ReducedExposure) -> String {
    composite_source(
        include_str!("shaders/post_common.wgsl"),
        &exposure.source(),
        include_str!("shaders/post_process_wasm.wgsl"),
    )
}

/// Gives the forward-only path's composite the exposure input the desktop's is built with ([`ExposureBinding`]),
/// and `local` exposure's, and builds it again to read them. Nothing where they are there already.
pub(crate) fn ensure_exposure(renderer: &mut crate::Renderer, local: bool) {
    let post = &mut renderer.post;
    if post.exposure.is_some() && (post.local.is_some() || !local) {
        return;
    }
    let exposure = post
        .exposure
        .get_or_insert_with(|| build_exposure_binding(&renderer.device));
    if local {
        post.local = Some(crate::local_exposure::build_binding(
            &renderer.device,
            cfg!(gizmo_forward_only).then_some(&exposure.neutral_buffer),
        ));
    }
    let shader = post_shader_module(&renderer.device, ReducedExposure::of(&renderer.post));
    rebuild_post_pipelines(renderer, &shader);
}

/// The post shader this path draws with: the desktop's composite, read from disk first so it hot-reloads,
/// or the reduced one in the browser and on a phone, each behind `post_common.wgsl`. `exposure`: what the
/// reduced one is exposed by, once a game asked for more than the camera's
/// ([`Renderer::set_auto_exposure`](crate::Renderer::set_auto_exposure)); the desktop's always reads all of it.
#[cfg_attr(not(gizmo_forward_only), allow(unused_variables))]
pub(crate) fn post_shader_module(
    device: &wgpu::Device,
    exposure: ReducedExposure,
) -> wgpu::ShaderModule {
    #[cfg(not(gizmo_forward_only))]
    let source = {
        let read = |path: &str, fallback: &str| {
            std::fs::read_to_string(path).unwrap_or_else(|_| fallback.to_string())
        };
        post_shader_source(
            &read(
                "demo/assets/shaders/post_common.wgsl",
                include_str!("shaders/post_common.wgsl"),
            ),
            &read(
                "demo/assets/shaders/post_process.wgsl",
                include_str!("shaders/post_process.wgsl"),
            ),
        )
    };
    #[cfg(gizmo_forward_only)]
    let source = reduced_shader_source(exposure);
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Post-Processing Shader"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}

pub(crate) fn create_post_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    })
}

// WASM: composite-bloom bind group'un depth girdisi native dalında — `depth_view`
// web'de kullanılmaz (hedefli allow, native lint gücü korunur).
#[cfg_attr(gizmo_forward_only, allow(unused_variables))]
/// (Re)creates every size-dependent target in the chain and the bind groups that read them, in the order
/// the caller assigns them: the HDR texture, view and group; the bloom's chain; and the composite group.
pub fn create_post_textures(
    device: &wgpu::Device,
    post_bgl: &wgpu::BindGroupLayout,
    composite_bloom_bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
    depth_view: &wgpu::TextureView,
    lut_view: &wgpu::TextureView,
    fow_view: &wgpu::TextureView,
) -> (
    wgpu::Texture,
    wgpu::TextureView,
    wgpu::BindGroup,
    BloomChain,
    wgpu::BindGroup,
) {
    let hdr = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("HDR Texture"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let hdr_view = hdr.create_view(&wgpu::TextureViewDescriptor::default());
    let hdr_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        layout: post_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&hdr_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
        label: Some("HDR Texture_bind_group"),
    });
    let bloom = BloomChain::new(device, post_bgl, sampler, width, height);
    let cb_bg = composite_bloom_group(
        device,
        composite_bloom_bgl,
        &bloom,
        sampler,
        depth_view,
        lut_view,
        fow_view,
    );
    (hdr, hdr_view, hdr_bg, bloom, cb_bg)
}

/// The fog of war's cells as the composite reads them (`crate::fog_of_war`): one byte a cell, filtered
/// between cells; all in sight until written.
pub(crate) fn fow_texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fog_of_war"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

/// The composite's group 1: the bloom, its sampler, the depth (depth of field on the desktop, the fog of
/// war on both), the colour look-up table, the lens flare and the fog of war's cells. Built on a resize and when a table is set.
pub(crate) fn composite_bloom_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    bloom: &BloomChain,
    sampler: &wgpu::Sampler,
    depth: &wgpu::TextureView,
    lut: &wgpu::TextureView,
    fow: &wgpu::TextureView,
) -> wgpu::BindGroup {
    let entries = [
        wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&bloom.view),
        },
        wgpu::BindGroupEntry {
            binding: 1,
            resource: wgpu::BindingResource::Sampler(sampler),
        },
        wgpu::BindGroupEntry {
            binding: 2,
            resource: wgpu::BindingResource::TextureView(depth),
        },
        wgpu::BindGroupEntry {
            binding: 3,
            resource: wgpu::BindingResource::TextureView(lut),
        },
        wgpu::BindGroupEntry {
            binding: 5,
            resource: wgpu::BindingResource::TextureView(fow),
        },
        wgpu::BindGroupEntry {
            binding: 4,
            resource: wgpu::BindingResource::TextureView(&bloom.flare),
        },
    ];
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("composite_bloom_bind_group"),
        layout,
        entries: &entries,
    })
}

/// Runs the post-processing render passes in order: the bloom ([`run_bloom`]), then the composite
/// ([`run_composite`]).
#[tracing::instrument(skip_all, level = "trace")]
pub fn run_post_processing(
    renderer: &crate::Renderer,
    encoder: &mut wgpu::CommandEncoder,
    output_view: &wgpu::TextureView,
    region: Option<[f32; 4]>,
) {
    run_bloom(renderer, encoder);
    run_composite(renderer, encoder, output_view, region);
}

/// Whether the bloom's chain adds anything to a frame whose composite weighs it by `intensity`: a
/// bloom above 0, or a lens flare, which is drawn from the chain's first level.
fn bloom_needed(intensity: f32, flare: &LensFlare) -> bool {
    intensity > 0.0 || !flare.is_dark()
}

/// The bloom ([`PostProcessState::record_bloom`]), spread as [`Renderer::bloom_scatter`](crate::Renderer::bloom_scatter)
/// says. The forward-only path has none unless a game asks for it there, and a frame it would add nothing to — a bloom of 0 and no lens
/// flare — skips it ([`PostProcessState::clear_bloom`] instead).
pub fn run_bloom(renderer: &crate::Renderer, encoder: &mut wgpu::CommandEncoder) {
    // A bloom the composite multiplies by 0, and no flare: the chain would be drawn for nothing — 0.35
    // ms a frame at 1080p on a laptop's integrated GPU, measured 2026-11-24. What the composite reads
    // is cleared instead, so a level left from a frame that bloomed is not multiplied (`0 × ∞`).
    if renderer.post.bloom_pipelines.is_none() {
        return; // The forward-only path without a bloom: its composite never samples the texel it binds.
    }
    let written = f32::from_bits(
        renderer
            .post
            .bloom_written
            .load(std::sync::atomic::Ordering::Relaxed),
    );
    if !bloom_needed(written, &renderer.lens_flare) {
        renderer.post.clear_bloom(encoder);
        return;
    }
    renderer.post.record_bloom(
        &renderer.queue,
        encoder,
        renderer.bloom_scatter,
        renderer.lens_flare,
    );
}

/// Makes the bloom's levels for the frame's size where the forward-only path draws one and has none of that
/// size: the targets are made without them there ([`BloomChain::new`]).
pub(crate) fn ensure_forward_bloom(renderer: &mut crate::Renderer) {
    if !cfg!(gizmo_forward_only) || renderer.post.bloom_pipelines.is_none() {
        return;
    }
    let frame = renderer.post.hdr_texture.size();
    let ((w, h), _) = bloom_levels(frame.width, frame.height);
    let held = renderer.post.bloom.texture.size();
    if (held.width, held.height) == (w, h) {
        return;
    }
    let device = &renderer.device;
    let sampler = create_post_sampler(device);
    let layout = &renderer.post.post_bind_group_layout;
    let bloom = BloomChain::sized(device, layout, &sampler, frame.width, frame.height);
    renderer.post.composite_bloom_bind_group = composite_bloom_group(
        device,
        &renderer.post.composite_bloom_bind_group_layout,
        &bloom,
        &sampler,
        &renderer.depth_texture_view,
        &renderer.post.lut_view,
        &renderer.post.fow_view,
    );
    renderer.post.bloom = bloom;
}

/// How a final pass begins on `output`: cleared, unless it draws into a `region` that leaves some of
/// `output` to other views (a split screen), which must survive — then loaded. A region that covers the
/// whole target — one view drawn below the frame's size and stretched over it
/// (`Renderer::set_render_scale`) — clears: loading what the target held before is a read of every
/// pixel, and on a tiled GPU (a phone's) a trip to memory for nothing.
pub(crate) fn region_load(
    output: &wgpu::TextureView,
    region: Option<[f32; 4]>,
) -> wgpu::LoadOp<wgpu::Color> {
    let size = output.texture().size();
    let covers = |[x, y, w, h]: [f32; 4]| {
        x <= 0.0 && y <= 0.0 && x + w >= size.width as f32 && y + h >= size.height as f32
    };
    if region.is_some_and(|r| !covers(r)) {
        wgpu::LoadOp::Load
    } else {
        wgpu::LoadOp::Clear(wgpu::Color::BLACK)
    }
}

/// The composite: the frame with its bloom, exposed, tone-mapped and finished (motion blur, depth of
/// field, aberration, vignette, grain), into `output_view` — into `region` of it, for a split screen.
pub fn run_composite(
    renderer: &crate::Renderer,
    encoder: &mut wgpu::CommandEncoder,
    output_view: &wgpu::TextureView,
    region: Option<[f32; 4]>,
) {
    // Pass 3: Composite + Tone Mapping
    // Group 4, the G-buffer's velocity, for motion blur: around this frame's target when there is
    // a deferred state, else the 1×1 zero.
    let velocity_group =
        renderer
            .post
            .velocity
            .as_ref()
            .map(|v| match renderer.deferred.as_ref() {
                Some(def) => velocity_bind_group(&renderer.device, &v.layout, &def.velocity_view),
                None => v.placeholder_bind_group.clone(),
            });
    // Group 0, the frame: TAA's output while it puts the scene together at the view's size
    // (`Renderer::set_temporal_upscaling`) — larger than the HDR target, which it reads down for bloom
    // and exposure — else the HDR target. Every read of it in the composite is by UV, so its size is
    // free to differ from the depth's and the bloom's.
    let upscaled = renderer
        .taa
        .as_ref()
        .filter(|_| renderer.taa_upscales())
        .map(|taa| {
            renderer
                .device
                .create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("composite_upscaled_frame"),
                    layout: &renderer.post.post_bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(taa.output_view()),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(taa.sampler()),
                        },
                    ],
                })
        });
    // On the forward-only path local exposure's group is the exposure's: the frame's, with its grid.
    #[cfg(gizmo_forward_only)]
    let exposed_locally = (renderer.post.local.as_ref()).zip(renderer.post.exposure.as_ref());
    #[cfg(gizmo_forward_only)]
    let exposed_locally = exposed_locally.map(|(local, exposure)| {
        let auto = renderer.auto_exposure.as_ref().filter(|a| a.enabled);
        local.group_with(
            &renderer.device,
            auto.map_or(&exposure.neutral_buffer, |a| a.exposure_buffer()),
            renderer.local_exposure.as_ref().filter(|l| l.enabled),
        )
    });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Composite + Tone Mapping Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    // Into a region of a shared target (split screen), the rest of the target is
                    // another view's and must survive.
                    load: region_load(output_view, region),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        if let Some([x, y, w, h]) = region {
            pass.set_viewport(x, y, w, h, 0.0, 1.0);
        }
        pass.set_pipeline(&renderer.post.composite_pipeline);
        pass.set_bind_group(
            0,
            upscaled.as_ref().unwrap_or(&renderer.post.hdr_bind_group),
            &[],
        );
        pass.set_bind_group(1, &renderer.post.composite_bloom_bind_group, &[]);
        pass.set_bind_group(2, &renderer.post.post_params_bind_group, &[]);
        if let Some(exposure) = &renderer.post.exposure {
            let group = renderer
                .auto_exposure
                .as_ref()
                .filter(|a| a.enabled)
                .map(|a| a.composite_bind_group())
                .unwrap_or(&exposure.neutral_bind_group);
            pass.set_bind_group(3, group, &[]);
        }
        if let Some(group) = velocity_group.as_ref() {
            pass.set_bind_group(4, group, &[]);
        }
        #[cfg(gizmo_forward_only)]
        if let Some(group) = exposed_locally.as_ref() {
            pass.set_bind_group(3, group, &[]);
        }
        #[cfg(not(gizmo_forward_only))]
        if let Some(local) = &renderer.post.local {
            let group = renderer
                .local_exposure
                .as_ref()
                .filter(|l| l.enabled)
                .and_then(|l| l.composite_bind_group())
                .unwrap_or(&local.neutral_bind_group);
            pass.set_bind_group(5, group, &[]);
        }
        pass.draw(0..3, 0..1);
    }

    tracing::trace!("[PostProcess] recorded the composite");
}

/// The reduced path's composite constants: the sRGB encode when the surface will not do it
/// (`ENCODE_SRGB`), the tone curve and the dither. The desktop composite declares none of them, and wgpu
/// rejects a constant a shader does not declare.
#[cfg(gizmo_forward_only)]
fn composite_constants(
    surface_format: wgpu::TextureFormat,
    variant: CompositeVariant,
) -> Vec<(&'static str, f64)> {
    vec![
        (
            "ENCODE_SRGB",
            f64::from(u8::from(composite_encodes_srgb(surface_format))),
        ),
        ("TONEMAP_CURVE", f64::from(variant.tonemap_curve)),
        ("DEBAND_DITHER", f64::from(u8::from(variant.deband_dither))),
        ("VIGNETTE", f64::from(u8::from(variant.vignette))),
        ("FILM_GRAIN", f64::from(u8::from(variant.film_grain))),
        ("ABERRATION", f64::from(u8::from(variant.aberration))),
        (
            "DEPTH_OF_FIELD",
            f64::from(u8::from(variant.depth_of_field)),
        ),
        ("MOTION_BLUR", f64::from(u8::from(variant.motion_blur))),
        ("COLOR_LUT", f64::from(variant.color_lut)),
        ("BLOOM", f64::from(u8::from(variant.bloom))),
    ]
}

/// Whether the reduced path's composite has to encode sRGB for a surface of `format`: when the
/// hardware will not, on write.
#[cfg_attr(not(gizmo_forward_only), allow(dead_code))]
fn composite_encodes_srgb(format: wgpu::TextureFormat) -> bool {
    !format.is_srgb()
}

#[cfg(not(gizmo_forward_only))]
fn composite_constants(
    _surface_format: wgpu::TextureFormat,
    _variant: CompositeVariant,
) -> Vec<(&'static str, f64)> {
    Vec::new()
}

crate::view_targets::screen_targets! {
    PostProcessState => PostTargets {
        key post_bind_group_layout: wgpu::BindGroupLayout;
        hdr_texture: wgpu::Texture,
        hdr_texture_view: wgpu::TextureView,
        hdr_bind_group: wgpu::BindGroup,
        bloom: BloomChain,
        composite_bloom_bind_group: wgpu::BindGroup,
    }
}

#[cfg(all(test, gizmo_forward_only))]
mod composite_variant_tests {
    use super::{sync_composite, CompositeVariant};
    use crate::gpu_types::PostProcessUniforms;

    /// Two views of a frame with lenses of their own, or a game that focuses and stops: each composite is
    /// built once, and put back when it is asked for again. A new shader lets them all go.
    #[test]
    fn a_composite_asked_for_again_is_the_one_already_built() {
        let _gpu = crate::test_gpu::gpu_lock();
        if !pollster::block_on(crate::Renderer::headless_adapter_available()) {
            eprintln!("skipped: no GPU");
            return;
        }
        let mut renderer = pollster::block_on(crate::Renderer::new_headless(64, 64, None));
        let plain = PostProcessUniforms::default();
        let focused = PostProcessUniforms {
            dof_blur_size: 8.0,
            ..plain
        };
        sync_composite(&mut renderer, &plain);
        let first = renderer.post.composite_pipeline.clone();
        sync_composite(&mut renderer, &focused);
        let second = renderer.post.composite_pipeline.clone();
        assert!(first != second && renderer.post.composite_variant.depth_of_field);
        for _ in 0..3 {
            sync_composite(&mut renderer, &plain);
            assert!(renderer.post.composite_pipeline == first);
            sync_composite(&mut renderer, &focused);
            assert!(renderer.post.composite_pipeline == second);
        }
        assert_eq!(
            renderer.post.composite_variant,
            CompositeVariant::of(&focused, false)
        );

        assert!(renderer.set_auto_exposure(Some(Default::default())));
        sync_composite(&mut renderer, &plain);
        assert!(
            renderer.post.composite_pipeline != first,
            "one from before the shader changed was put back"
        );
    }
}

#[cfg(test)]
mod bloom_skip_tests {
    use super::{bloom_needed, LensFlare};

    /// The chain runs while it adds anything: a bloom above 0, or a flare's ghosts, halo or streaks,
    /// which are drawn from its first level. Not for a bloom of 0 with the default (dark) flare — the
    /// case of every game that turns its bloom off.
    #[test]
    fn the_bloom_chain_runs_only_while_it_adds_something() {
        let dark = LensFlare::default();
        assert!(!bloom_needed(0.0, &dark));
        assert!(!bloom_needed(-1.0, &dark));
        assert!(bloom_needed(0.04, &dark));
        assert!(
            bloom_needed(0.0, &dark.with_intensity(0.5)),
            "a flare needs the chain's first level"
        );
        assert!(
            bloom_needed(0.0, &dark.with_streaks(1.0)),
            "so do its streaks"
        );
        assert!(
            !bloom_needed(0.0, &dark.with_streaks(f32::NAN)),
            "a streak that is not a number is none"
        );
    }
}

#[cfg(test)]
mod srgb_tests {
    /// A browser canvas (`bgra8unorm`, `rgba8unorm`) gets the encode; an sRGB surface (Android's
    /// Vulkan, every desktop) does not, or the image would be encoded twice and washed out.
    #[test]
    fn the_reduced_composite_encodes_only_for_a_surface_that_will_not() {
        use wgpu::TextureFormat::*;
        assert!(
            super::composite_encodes_srgb(Bgra8Unorm) && super::composite_encodes_srgb(Rgba8Unorm)
        );
        assert!(
            !super::composite_encodes_srgb(Bgra8UnormSrgb)
                && !super::composite_encodes_srgb(Rgba8UnormSrgb)
        );
    }

    /// The reduced composite is valid WGSL and declares the constant the pipeline sets — wgpu
    /// rejects a pipeline constant its shader does not declare, and this shader is only ever
    /// compiled by a browser or a phone, never by a desktop test.
    #[test]
    fn the_reduced_composite_declares_its_srgb_constant() {
        let src = super::reduced_shader_source(super::ReducedExposure::Camera);
        let module = naga::front::wgsl::parse_str(&src).expect("post_process_wasm.wgsl parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("post_process_wasm.wgsl validates");
        for name in [
            "ENCODE_SRGB",
            "TONEMAP_CURVE",
            "DEBAND_DITHER",
            "VIGNETTE",
            "FILM_GRAIN",
            "ABERRATION",
            "DEPTH_OF_FIELD",
            "MOTION_BLUR",
            "COLOR_LUT",
            "BLOOM",
        ] {
            assert!(
                module
                    .overrides
                    .iter()
                    .any(|(_, o)| o.name.as_deref() == Some(name)),
                "the pipeline sets {name}; the shader must declare it"
            );
        }
    }
}

#[cfg(test)]
mod reduced_composite_tests {
    use crate::gpu_types::PostProcessUniforms;

    /// Draws `post_process_wasm.wgsl`'s composite, as the browser and a phone build it, over one row of
    /// HDR values on this machine's GPU, and reads back what it wrote.
    fn run(
        curve: f32,
        dither: bool,
        params: PostProcessUniforms,
        input: &[f32],
    ) -> Option<Vec<[f32; 3]>> {
        run_with(curve, dither, params, input, None)
    }

    fn run_with(
        curve: f32,
        dither: bool,
        params: PostProcessUniforms,
        input: &[f32],
        lut: Option<&crate::color_lut::ColorLut>,
    ) -> Option<Vec<[f32; 3]>> {
        let (vignette, grain) = (
            params.vignette_intensity > 0.0,
            params.film_grain_intensity > 0.0,
        );
        let _gpu = crate::test_gpu::gpu_lock();
        pollster::block_on(async {
            let (device, queue) = crate::test_gpu::headless_device().await?;
            let width = input.len() as u32;
            let format = wgpu::TextureFormat::Rgba16Float;
            let texels: Vec<u16> = input
                .iter()
                .flat_map(|&v| [v, v, v, 1.0])
                .map(|v| half::f16::from_f32(v).to_bits())
                .collect();
            let source = device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            queue.write_texture(
                source.as_image_copy(),
                bytemuck::cast_slice(&texels),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 8),
                    rows_per_image: Some(1),
                },
                wgpu::Extent3d {
                    width,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            let target = device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
            let group0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: None,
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
                ],
            });
            // (the composite's group 1 as the forward-only path builds it, `PostLayouts::new`: the depth and the fog
            // of war's cells are bound though the fog is off here — since 2026-11-30 the shader declares them)
            let empty = {
                use crate::descriptors::{fragment_sampler, fragment_texture};
                use wgpu::{TextureSampleType as Sample, TextureViewDimension as Dim};
                device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: None,
                    entries: &[
                        fragment_sampler(1, wgpu::SamplerBindingType::Filtering),
                        fragment_texture(2, Dim::D2, Sample::Depth),
                        fragment_texture(3, Dim::D3, Sample::Float { filterable: true }),
                        fragment_texture(5, Dim::D2, Sample::Float { filterable: true }),
                    ],
                })
            };
            let depth = device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let depth_view = depth.create_view(&Default::default());
            let (_fow, fow_view) = super::fow_texture(&device, 1, 1);
            let lut_view = match lut {
                Some(lut) => lut.upload(&device, &queue),
                None => crate::color_lut::unset_view(&device),
            };
            let linear = device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            });
            let group2 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: None,
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });
            let buffer = wgpu::util::DeviceExt::create_buffer_init(
                &device,
                &wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents: bytemuck::bytes_of(&params),
                    usage: wgpu::BufferUsages::UNIFORM,
                },
            );
            let view = source.create_view(&Default::default());
            let bind0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &group0,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                ],
            });
            let bind1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &empty,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&linear),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&depth_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&lut_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(&fow_view),
                    },
                ],
            });
            let bind2 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &group2,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: None,
                source: wgpu::ShaderSource::Wgsl(
                    super::reduced_shader_source(super::ReducedExposure::Camera).into(),
                ),
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(&group0), Some(&empty), Some(&group2)],
                immediate_size: 0,
            });
            let flag = |on: bool| f64::from(u8::from(on));
            let constants = [
                ("ENCODE_SRGB", 0.0),
                ("TONEMAP_CURVE", f64::from(curve)),
                ("DEBAND_DITHER", flag(dither)),
                ("VIGNETTE", flag(vignette)),
                ("FILM_GRAIN", flag(grain)),
                ("COLOR_LUT", f64::from(params.color_lut[0])),
            ];
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_composite"),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants: &constants,
                        ..Default::default()
                    },
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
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
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 256.max(u64::from(width) * 8),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let out_view = target.create_view(&Default::default());
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &out_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    ..Default::default()
                });
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &bind0, &[]);
                pass.set_bind_group(1, &bind1, &[]);
                pass.set_bind_group(2, &bind2, &[]);
                pass.draw(0..3, 0..1);
            }
            encoder.copy_texture_to_buffer(
                target.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &staging,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(256.max(width * 8)),
                        rows_per_image: Some(1),
                    },
                },
                wgpu::Extent3d {
                    width,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            queue.submit(Some(encoder.finish()));
            let slice = staging.slice(..);
            slice.map_async(wgpu::MapMode::Read, |_| {});
            let _ = device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            });
            let bytes = slice.get_mapped_range().expect("mapped").to_vec();
            let half = |i: usize| {
                half::f16::from_bits(u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]])).to_f32()
            };
            Some(
                (0..width as usize)
                    .map(|p| [half(p * 4), half(p * 4 + 1), half(p * 4 + 2)])
                    .collect(),
            )
        })
    }

    fn plain(exposure: f32) -> PostProcessUniforms {
        PostProcessUniforms {
            exposure,
            vignette_intensity: 0.0,
            film_grain_intensity: 0.0,
            ..Default::default()
        }
    }

    fn aces(x: f32) -> f32 {
        ((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)).clamp(0.0, 1.0)
    }

    /// **The browser's and a phone's composite honour the curve, the exposure, the vignette and the
    /// dither.** It applied fixed ACES to the frame as it came and nothing else, so `Renderer::tonemap_curve`,
    /// `Camera::exposure`, `deband_dither` and the vignette did nothing there. Each is checked against the
    /// formula over one row of values, at the precision of a half float.
    #[test]
    #[ignore = "requires a GPU adapter"]
    fn the_reduced_composite_honours_curve_exposure_vignette_and_dither() {
        let input = [0.0, 0.1, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0];
        let close = |got: &[[f32; 3]], want: &dyn Fn(f32) -> f32, what: &str| {
            for (pixel, &x) in got.iter().zip(&input) {
                let w = want(x);
                assert!(
                    (pixel[0] - w).abs() <= 2e-3 + w * 2e-3,
                    "{what}: {x} gave {}, wanted {w}",
                    pixel[0]
                );
            }
        };
        let Some(reinhard) = run(1.0, false, plain(2.0), &input) else {
            eprintln!("skipping: no usable GPU adapter");
            return;
        };
        close(
            &reinhard,
            &|x| 2.0 * x / (1.0 + 2.0 * x),
            "Reinhard at exposure 2",
        );
        close(
            &run(3.0, false, plain(1.0), &input).unwrap(),
            &aces,
            "ACES, the default",
        );
        close(
            &run(0.0, false, plain(0.5), &input).unwrap(),
            &|x| (0.5 * x).clamp(0.0, 1.0),
            "none: clamped",
        );

        // The vignette: none at 0, as documented; at 1 the edge of the row is darker than its middle.
        let flat = [1.0; 8];
        let none = run(0.0, false, plain(1.0), &flat).unwrap();
        assert!(
            none.iter().all(|p| (p[0] - 1.0).abs() < 2e-3),
            "vignette 0 is no vignette: {none:?}"
        );
        let strong = run(
            0.0,
            false,
            PostProcessUniforms {
                vignette_intensity: 1.0,
                ..plain(1.0)
            },
            &flat,
        )
        .unwrap();
        assert!(
            strong[0][0] < strong[3][0] && strong[3][0] <= 1.0,
            "vignette 1 darkens the edge: {strong:?}"
        );

        // The dither moves a dark row's values by up to half an 8-bit step, and the curve alone does not.
        let dark = [0.02; 8];
        let still = run(0.0, false, plain(1.0), &dark).unwrap();
        let dithered = run(0.0, true, plain(1.0), &dark).unwrap();
        assert!(
            still.iter().all(|p| (p[0] - 0.02).abs() < 1e-4),
            "{still:?}"
        );
        assert!(
            dithered.iter().any(|p| (p[0] - 0.02).abs() > 1e-4),
            "the dither moved nothing: {dithered:?}"
        );
    }

    /// **The reduced composite reads a colour table as a grade and in the curve's place**, as the desktop's
    /// does: one shared function. An identity grade leaves a row as the curve made it; an identity table fed
    /// `x / (1 + x)` gives Reinhard; fed `log2` over -8..8 stops it gives that ramp, display-decoded; and a
    /// table that halves every channel halves the result.
    #[test]
    #[ignore = "requires a GPU adapter"]
    fn the_reduced_composite_reads_a_colour_table() {
        use crate::color_lut::{ColorLut, LutDomain};
        let input = [0.0, 0.1, 0.25, 0.5, 1.0, 2.0, 4.0];
        let with = |domain: LutDomain| PostProcessUniforms {
            color_lut: domain.params(),
            ..plain(1.0)
        };
        let identity = ColorLut::identity(33);
        let Some(graded) = run_with(1.0, false, with(LutDomain::Grade), &input, Some(&identity))
        else {
            eprintln!("skipping: no usable GPU adapter");
            return;
        };
        let check = |got: &[[f32; 3]], want: &dyn Fn(f32) -> f32, what: &str| {
            for (pixel, &x) in got.iter().zip(&input) {
                let w = want(x);
                assert!(
                    (pixel[0] - w).abs() <= 4e-3 + w * 4e-3,
                    "{what}: {x} gave {}, wanted {w}",
                    pixel[0]
                );
            }
        };
        check(
            &graded,
            &|x| x / (1.0 + x),
            "an identity grade after Reinhard",
        );
        let shaped = run_with(
            3.0,
            false,
            with(LutDomain::Reinhard),
            &input,
            Some(&identity),
        )
        .unwrap();
        check(
            &shaped,
            &|x| x / (1.0 + x),
            "an identity table in the curve's place, fed x / (1 + x)",
        );
        let log = LutDomain::Log2 {
            min_ev: -8.0,
            max_ev: 8.0,
        };
        let logged = run_with(
            3.0,
            false,
            with(log),
            &input,
            Some(&identity.clone().with_domain(log)),
        )
        .unwrap();
        let decode = |c: f32| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        check(
            &logged,
            &|x| decode(((x.max(1e-10).log2() + 8.0) / 16.0).clamp(0.0, 1.0)),
            "log2 over 16 stops",
        );
        let half_text = {
            let mut t = String::from("LUT_3D_SIZE 2\n");
            for b in [0.0, 0.5] {
                for g in [0.0, 0.5] {
                    for r in [0.0, 0.5] {
                        t.push_str(&format!("{r} {g} {b}\n"));
                    }
                }
            }
            t
        };
        let halving = ColorLut::from_cube(&half_text)
            .unwrap()
            .with_domain(LutDomain::Reinhard);
        let halved = run_with(
            3.0,
            false,
            with(LutDomain::Reinhard),
            &input,
            Some(&halving),
        )
        .unwrap();
        check(&halved, &|x| 0.5 * x / (1.0 + x), "a table that halves");
    }
}

#[cfg(all(test, not(gizmo_forward_only)))]
mod bloom_tests {
    use crate::gpu_types::PostProcessUniforms;

    fn f32_to_f16(v: f32) -> u16 {
        let bits = v.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
        let mantissa = bits & 0x7f_ffff;
        if v == 0.0 {
            sign
        } else if exp >= 31 {
            sign | 0x7c00
        } else if exp <= 0 {
            sign
        } else {
            sign | ((exp as u16) << 10) | ((mantissa >> 13) as u16)
        }
    }

    fn f16_to_f32(h: u16) -> f32 {
        let sign = if h >> 15 == 1 { -1.0 } else { 1.0 };
        let exp = i32::from((h >> 10) & 0x1f);
        let frac = f32::from(h & 0x3ff);
        sign * match exp {
            0 => frac * 2f32.powi(-24),
            31 => f32::INFINITY,
            _ => (1.0 + frac / 1024.0) * 2f32.powi(exp - 15),
        }
    }

    /// The bloom's first level (the red channel of each texel, and the level's width) after the chain ran at
    /// `scatter` over a `side`² frame that is black but for a `patch`² square of 10 at its middle.
    fn bloom(side: u32, patch: u32, scatter: f32) -> Option<(Vec<f32>, u32)> {
        chain(
            side,
            patch,
            (side / 2, side / 2),
            scatter,
            super::LensFlare::default(),
        )
        .map(|c| (c.bloom, c.first))
    }

    /// What [`chain`] read back: the red channel of the bloom's first level and of the lens flare, and their widths.
    struct Read {
        bloom: Vec<f32>,
        first: u32,
        flare: Vec<f32>,
        flare_side: u32,
    }

    /// The chain run at `scatter` and with `flare` over a `side`² frame that is black but for a `patch`²
    /// square of 10 centred on `at`.
    fn chain(
        side: u32,
        patch: u32,
        at: (u32, u32),
        scatter: f32,
        flare: super::LensFlare,
    ) -> Option<Read> {
        let _gpu = crate::test_gpu::gpu_lock();
        pollster::block_on(async {
            let (device, queue) = crate::test_gpu::headless_native_device().await?;
            let depth = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("bloom_test_depth"),
                size: wgpu::Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth32Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
            let mut post = super::build_post_process_resources(
                &device,
                wgpu::TextureFormat::Rgba8UnormSrgb,
                side,
                side,
                &depth_view,
            );
            // The frame, as the HDR target would hold it, bound where the chain reads the HDR target.
            let (xs, ys) = (
                at.0 - patch / 2..at.0 + patch / 2,
                at.1 - patch / 2..at.1 + patch / 2,
            );
            let bytes: Vec<u8> = (0..side * side)
                .flat_map(|i| {
                    let (x, y) = (i % side, i / side);
                    let v = if xs.contains(&x) && ys.contains(&y) {
                        10.0
                    } else {
                        0.0
                    };
                    [v, v, v, 1.0]
                        .map(f32_to_f16)
                        .into_iter()
                        .flat_map(u16::to_le_bytes)
                })
                .collect();
            let frame = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("bloom_test_frame"),
                size: wgpu::Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &frame,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(side * 8),
                    rows_per_image: Some(side),
                },
                wgpu::Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: 1,
                },
            );
            let view = frame.create_view(&wgpu::TextureViewDescriptor::default());
            let sampler = super::create_post_sampler(&device);
            post.hdr_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bloom_test_frame_group"),
                layout: &post.post_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                ],
            });
            // The defaults' threshold (0.85) and softness: all of a 10 blooms, none of a 0.
            queue.write_buffer(
                &post.post_params_buffer,
                0,
                bytemuck::cast_slice(&[PostProcessUniforms::default()]),
            );
            let (first, flare_side) = (side / 2, side / 4);
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("bloom_test"),
            });
            post.record_bloom(&queue, &mut encoder, scatter, flare);
            // A buffer the first level of `texture`, `n` texels a side, is copied into.
            let read = |encoder: &mut wgpu::CommandEncoder, texture: &wgpu::Texture, n: u32| {
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("bloom_test_readback"),
                    size: u64::from(n * n * 8),
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                encoder.copy_texture_to_buffer(
                    wgpu::TexelCopyTextureInfo {
                        texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyBufferInfo {
                        buffer: &buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(n * 8),
                            rows_per_image: Some(n),
                        },
                    },
                    wgpu::Extent3d {
                        width: n,
                        height: n,
                        depth_or_array_layers: 1,
                    },
                );
                buffer
            };
            let bloom_buffer = read(&mut encoder, post.bloom.texture(), first);
            let flare_buffer = read(&mut encoder, post.bloom.flare_texture(), flare_side);
            queue.submit([encoder.finish()]);
            let mut reds = Vec::new();
            for buffer in [&bloom_buffer, &flare_buffer] {
                let slice = buffer.slice(..);
                slice.map_async(wgpu::MapMode::Read, |_| {});
                device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
                let data = slice.get_mapped_range().ok()?;
                reds.push(
                    data.as_chunks::<8>()
                        .0
                        .iter()
                        .map(|t| f16_to_f32(u16::from_le_bytes([t[0], t[1]])))
                        .collect::<Vec<f32>>(),
                );
            }
            let flare = reds.pop()?;
            let bloom = reds.pop()?;
            Some(Read {
                bloom,
                first,
                flare,
                flare_side,
            })
        })
    }

    /// **The lens flare puts a light's ghost across the middle of the frame, and nothing while it is off or
    /// the light is under its threshold.** A 16-pixel square of 10 in the upper left quarter of a black 256²
    /// frame, at (64, 64): its first ghost (scale -1) is its mirror through the middle, round (192, 192) —
    /// texel (48, 48) of the flare, a quarter of the frame's size. There the flare holds light; at
    /// (192, 64), where no ghost of it lands, next to none. At an intensity of 0 the flare is black, and so
    /// it is with a threshold above what the square reads at that size.
    #[test]
    #[ignore = "requires a GPU adapter"]
    fn the_lens_flare_ghosts_a_light_through_the_middle_and_is_black_while_off() {
        let on = super::LensFlare::default().with_intensity(1.0);
        let Some(lit) = chain(256, 16, (64, 64), 0.7, on) else {
            eprintln!("skipping: no usable GPU adapter");
            return;
        };
        let n = lit.flare_side as usize;
        // The flare's light within 4 texels of (x, y).
        let near = |flare: &[f32], x: usize, y: usize| -> f32 {
            (0..n * n)
                .filter(|i| (i % n).abs_diff(x).pow(2) + (i / n).abs_diff(y).pow(2) <= 16)
                .map(|i| flare[i])
                .sum()
        };
        let (ghost, elsewhere) = (near(&lit.flare, 48, 48), near(&lit.flare, 48, 16));
        eprintln!("FLARE ghost {ghost:.3}, where none lands {elsewhere:.3}");
        assert!(
            ghost > 1.0,
            "the square's ghost, through the middle of the frame: {ghost:.3}"
        );
        assert!(
            ghost > 20.0 * elsewhere,
            "and not where no ghost of it lands: {ghost:.3} against {elsewhere:.3}"
        );
        let off = chain(256, 16, (64, 64), 0.7, super::LensFlare::default())
            .expect("the adapter was there");
        assert!(
            off.flare.iter().all(|&v| v == 0.0),
            "off, the flare is black"
        );
        let above =
            chain(256, 16, (64, 64), 0.7, on.with_threshold(100.0)).expect("the adapter was there");
        assert!(
            above.flare.iter().all(|&v| v == 0.0),
            "under its threshold, the square does not flare"
        );
    }

    /// **The bloom keeps the light it spreads, at any scatter, and spreads it further the higher the
    /// scatter.** A 16-pixel square of 10 on a black 256² frame: its bright part is all of it, 2,560. The
    /// first level is half the frame's size, so each texel stands for four pixels; its light, four times
    /// its sum, must be that 2,560 whatever the scatter — the levels' shares add to one going up the
    /// chain — and the share of it lying more than 32 pixels from the square's middle must grow with the
    /// scatter.
    #[test]
    #[ignore = "requires a GPU adapter"]
    fn the_bloom_keeps_the_light_it_spreads_and_spreads_it_further_with_the_scatter() {
        let (side, patch) = (256, 16);
        let mut far_shares = Vec::new();
        for scatter in [0.0, 0.7, 0.95] {
            let Some((red, first)) = bloom(side, patch, scatter) else {
                eprintln!("skipping: no usable GPU adapter");
                return;
            };
            let light: f32 = red.iter().sum::<f32>() * 4.0;
            let middle = first as f32 / 2.0;
            let far: f32 = red
                .iter()
                .enumerate()
                .filter(|(i, _)| {
                    let (x, y) = (
                        (i % first as usize) as f32 + 0.5 - middle,
                        (i / first as usize) as f32 + 0.5 - middle,
                    );
                    (x * x + y * y).sqrt() > 16.0
                })
                .map(|(_, v)| v)
                .sum::<f32>()
                * 4.0;
            eprintln!(
                "BLOOM scatter {scatter}: light {light:.1}, beyond 32 px {:.3}",
                far / light
            );
            let expected = (patch * patch) as f32 * 10.0;
            assert!(
                (light - expected).abs() < 0.02 * expected,
                "at a scatter of {scatter} the bloom holds {light:.1} of the square's {expected}"
            );
            far_shares.push(far / light);
        }
        assert!(
            far_shares[0] < far_shares[1] && far_shares[1] < far_shares[2],
            "the share past 32 px grows with the scatter (0, 0.7, 0.95): {far_shares:?}"
        );
    }

    /// **The anamorphic streaks draw a light out sideways, and nowhere else, fading smoothly.** A 16-pixel
    /// square of 10 at the middle of a black 1024² frame, the ghosts off and the streaks on: the flare (a
    /// quarter of the frame, 256 texels a side) holds light 80 texels to the square's left and right, next to
    /// none 80 above and below it, and along the streak's row it fades without a bead. Off, or with the
    /// streaks' threshold above the square, it is black.
    #[test]
    #[ignore = "requires a GPU adapter"]
    fn the_anamorphic_streaks_draw_a_light_out_sideways() {
        let streaks = super::LensFlare::default().with_streaks(1.0);
        let Some(lit) = chain(1024, 16, (512, 512), 0.7, streaks) else {
            eprintln!("skipping: no usable GPU adapter");
            return;
        };
        let n = lit.flare_side as usize;
        let at = |x: usize, y: usize| lit.flare[y * n + x];
        let middle = n / 2;
        let sideways = at(middle - 80, middle) + at(middle + 80, middle);
        let across = at(middle, middle - 80) + at(middle, middle + 80);
        eprintln!("STREAK sideways {sideways:.5}, above and below {across:.5}");
        assert!(
            sideways > 1e-4,
            "the streak reaches 80 texels either side: {sideways:.5}"
        );
        assert!(
            sideways > 50.0 * across,
            "and not above or below: {sideways:.5} against {across:.5}"
        );
        // And it fades smoothly: along its row, out from the square's edge to the frame's, each texel no
        // brighter than the one before. Taps either side of each pass reached a distance more ways than
        // one, and beaded the streak.
        let row: Vec<f32> = (middle + 4..n).map(|x| at(x, middle)).collect();
        let rises = row
            .windows(2)
            .filter(|w| w[1] > w[0] * 1.001 + 1e-7)
            .count();
        assert_eq!(rises, 0, "the streak fades smoothly out from the light, {rises} texels brighter than the one before");
        let off = chain(1024, 16, (512, 512), 0.7, super::LensFlare::default())
            .expect("the adapter was there");
        assert!(
            off.flare.iter().all(|&v| v == 0.0),
            "without streaks or ghosts the flare is black"
        );
        let faint = chain(
            1024,
            16,
            (512, 512),
            0.7,
            streaks.with_streak_threshold(100.0),
        )
        .expect("the adapter was there");
        assert!(
            faint.flare.iter().all(|&v| v == 0.0),
            "under the streaks' threshold, the square does not streak"
        );
    }

    /// The chain for 1080p: seven levels, from half the frame down to eight texels on the short side.
    #[test]
    fn a_1080p_frame_blooms_through_seven_levels() {
        assert_eq!(super::bloom_levels(1920, 1080), ((960, 540), 7));
        assert_eq!(super::bloom_levels(1, 1), ((1, 1), 1));
        assert_eq!(
            super::bloom_levels(16, 16).1,
            1,
            "a level of eight is where it stops"
        );
        assert_eq!(super::bloom_levels(32, 32).1, 2);
    }
}
