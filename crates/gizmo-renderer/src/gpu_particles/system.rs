use wgpu::util::DeviceExt;

use super::pipeline::{create_particle_pipelines, ParticlePipelines};
use super::types::*;

/// A GPU particle system: one buffer that is simulated and then drawn, with no CPU round trip.
///
/// Particles are never added or removed — the buffer is a fixed-size ring, and spawning overwrites
/// the oldest slot. That is what keeps the whole system to one dispatch and one draw regardless of
/// how many particles are alive.
pub struct GpuParticleSystem {
    /// The buffer's capacity, and the ring's length.
    pub max_particles: u32,
    /// The particles themselves — [`GpuParticle`]s.
    pub particles_buffer: wgpu::Buffer,
    /// The per-frame simulation parameters.
    pub params_buffer: wgpu::Buffer,
    /// The compute and render pipelines.
    pub pipelines: ParticlePipelines,
    /// The unit quad each particle is billboarded onto.
    pub quad_vertex_buffer: wgpu::Buffer,
    /// How many particles this frame's step simulated, from [`first_particle`](Self::first_particle)
    /// on, and so how many every view of the frame draws. Written by the step (the game path's, once a
    /// frame and ahead of every view, through [`set_span`](Self::set_span)): the share the frame's
    /// level of detail asks for of the ring's [live span](Self::live_span), 0 while nothing is alive
    /// ([`is_idle`](Self::is_idle)), and 0 before the first step. A draw that picked its own
    /// count drew particles the step had not moved, or left out ones it had. The whole ring, alive or
    /// not, until 2026-11-23: a thousand live particles cost an Adreno 618 about 3 ms.
    pub active_particles: u32,
    /// The ring slot of the first particle the step simulated; the span wraps past the ring's end.
    pub first_particle: u32,
    /// Where the next spawn writes. Atomic because spawning happens from `&self`, so several
    /// emitters can spawn in the same frame without taking a lock.
    pub ring_head: std::sync::atomic::AtomicU32,
    /// When the last particle spawned so far dies — see [`is_idle`](Self::is_idle).
    clock: std::sync::Mutex<ParticleClock>,
    /// The last batch [`spawn_batch`](Self::spawn_batch) uploaded; 0 is none.
    uploaded_batch: std::sync::atomic::AtomicU64,
    /// Simulation gravity (m/s²), subtracted from each particle's `velocity.y` every frame.
    /// Defaults to 9.81 (sparks and smoke fall). For horizontal flow or streamlines set it to
    /// `0.0`, so particles run straight instead of sagging (a wind tunnel, say). Changeable at
    /// runtime.
    pub gravity: f32,
    /// Simulation drag coefficient (exponential velocity decay, `v -= v*drag*dt`). Defaults to
    /// 0.8 (particles slow down quickly). For long straight streamlines set it to `≈0.0` so the
    /// speed is preserved.
    pub drag: f32,
    /// Obstacle spheres (xyz = centre in world space, w = radius). Particles hit them and are
    /// DEFLECTED around them (flow-around). At most `MAX_PARTICLE_OBSTACLES` are used.
    /// Empty (the default) → deflection off. Fill it when the flow should hit a body, as in a
    /// wind tunnel.
    pub obstacles: Vec<[f32; 4]>,
    /// The nominal flow velocity (the relaxation target). Particle velocities are drawn towards
    /// it smoothly, so the lines become parallel again downstream of an obstacle. No effect
    /// while `flow_relax` is 0.
    pub flow_target: [f32; 3],
    /// The flow relaxation rate (1/s). 0 = off (the default).
    pub flow_relax: f32,
    /// Turbulence strength: the swirl amplitude added to the relaxation target, which turns
    /// straight flow into smoke-like curling filaments. 0 = off (the default, straight lines).
    pub turbulence: f32,
    /// Curl-noise strength: a divergence-free (time-evolving) swirl added DIRECTLY to particle
    /// velocity, which makes smoke and dust curl realistically. 0 = off (the default). For smoke,
    /// ~1.5–3.
    pub curl_strength: f32,
    /// The flipbook/SubUV atlas bind group (group 2). 1×1 (empty) by default; `set_flipbook` and
    /// `set_procedural_smoke_flipbook` upload the real atlas.
    pub flipbook_bind_group: wgpu::BindGroup,
    /// The flipbook config uniform (render FS: x = tiles per edge, y = enabled). Written by
    /// update_params.
    pub flipbook_params_buffer: wgpu::Buffer,
    /// The atlas's frames per edge (4 → 4×4 = 16 frames). For SubUV in the FS.
    pub flipbook_tiles: f32,
    /// Is the flipbook on (the FS samples the atlas rather than a procedural disc)? Off by
    /// default, so existing spark/dust effects are unchanged; a smoke demo turns it on.
    pub flipbook_on: bool,
    /// Whether the particles are lit — all but what each has of its own
    /// ([`GpuParticle::glow`]) — as smoke, dust and spray are, rather than giving off their own
    /// light, as sparks and fire do (off, the default). Lit, a particle takes the sky's light
    /// (`scene_environment`), the sun's through a spherical normal — one side of a puff bright, the
    /// other shaded — and the frame's local lights at its centre, through their cones and cookies and
    /// [`scatter_anisotropy`](Self::scatter_anisotropy)'s phase: a street lamp or a headlight lights
    /// the spray it shines through. Until 2026-11-20 a lit particle had a fixed 0.4 for its ambient and
    /// no local light at all, so a night street's mist glowed grey everywhere and nowhere brighter by
    /// its lamps.
    pub lit: bool,
    /// How much a lit particle throws its local lights' light forward, Henyey–Greenstein's `g`: 0
    /// scatters it evenly (smoke, the default), towards 1 forward — water's fine droplets, about 0.5,
    /// glow from behind a light more than in front of it.
    pub scatter_anisotropy: f32,
}

impl GpuParticleSystem {
    /// Allocates the particle ring and builds both pipelines.
    pub fn new(
        device: &wgpu::Device,
        max_particles: u32,
        global_bind_group_layout: &wgpu::BindGroupLayout,
        output_format: wgpu::TextureFormat,
    ) -> Self {
        let mut initial_particles = Vec::with_capacity(max_particles as usize);
        for _ in 0..max_particles {
            initial_particles.push(GpuParticle {
                position: [0.0, 0.0, 0.0],
                life: 999.0, // Başlangıçta hepsi ÖLÜ
                velocity: [0.0, 0.0, 0.0],
                max_life: 0.1,
                color: [0.0, 0.0, 0.0, 0.0],
                color_end: [0.0, 0.0, 0.0, 0.0],
                size_start: 0.0,
                size_end: 0.0,
                gravity_scale: 1.0,
                glow: 0.0,
            });
        }

        let particles_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("GPU Particles Buffer"),
            contents: bytemuck::cast_slice(&initial_particles),
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC, // readback (debug/tests)
        });

        let params = ParticleSimParams {
            dt: 0.0,
            global_gravity: 0.0,
            global_drag: 0.0,
            obstacle_count: 0.0,
            flow_target: [0.0; 4],
            misc: [0.0; 4],
            obstacles: [[0.0; 4]; crate::gpu_particles::types::MAX_PARTICLE_OBSTACLES],
            span: [0; 4],
        };
        let params_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("GPU Particle Params Buffer"),
            contents: bytemuck::cast_slice(&[params]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let quad_vertices: [[f32; 2]; 4] = [[-0.5, -0.5], [0.5, -0.5], [-0.5, 0.5], [0.5, 0.5]];

        let quad_vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Particle Quad Vertex Buffer"),
            contents: bytemuck::cast_slice(&quad_vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let pipelines = create_particle_pipelines(
            device,
            global_bind_group_layout,
            output_format,
            &params_buffer,
            &particles_buffer,
        );

        // Flipbook config uniform (x=tiles, y=on). Default: 4 kare, kapalı.
        let flipbook_params_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("particle_flipbook_config"),
            contents: bytemuck::cast_slice(&[4.0f32, 0.0, 0.0, 0.0]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        // Default flipbook: 1×1 (yazılmamış) doku + linear sampler. flipbook_on=false iken
        // FS örneklemez (prosedürel yuvarlak kullanır) → içerik önemsiz.
        let flipbook_bind_group = Self::build_flipbook_bind_group(
            device,
            &pipelines.flipbook_bind_group_layout,
            &Self::empty_flipbook_texture(device)
                .create_view(&wgpu::TextureViewDescriptor::default()),
            &flipbook_params_buffer,
        );

        Self {
            max_particles,
            particles_buffer,
            params_buffer,
            pipelines,
            quad_vertex_buffer,
            active_particles: 0,
            first_particle: 0,
            ring_head: std::sync::atomic::AtomicU32::new(0),
            clock: std::sync::Mutex::new(ParticleClock::default()),
            uploaded_batch: std::sync::atomic::AtomicU64::new(0),
            gravity: 9.81,
            drag: 0.8,
            obstacles: Vec::new(),
            flow_target: [0.0; 3],
            flow_relax: 0.0,
            turbulence: 0.0,
            curl_strength: 0.0,
            flipbook_bind_group,
            flipbook_params_buffer,
            flipbook_tiles: 4.0,
            flipbook_on: false,
            lit: false,
            scatter_anisotropy: 0.0,
        }
    }

    fn empty_flipbook_texture(device: &wgpu::Device) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("particle_flipbook_default"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    }

    fn build_flipbook_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        view: &wgpu::TextureView,
        config_buffer: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("particle_flipbook_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("particle_flipbook_bind_group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: config_buffer.as_entire_binding(),
                },
            ],
        })
    }

    /// Uploads RGBA8 atlas data as a flipbook (`tiles` frames per edge) and enables it.
    pub fn set_flipbook(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rgba: &[u8],
        width: u32,
        height: u32,
        tiles: u32,
    ) {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("particle_flipbook_atlas"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * width),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        self.flipbook_bind_group = Self::build_flipbook_bind_group(
            device,
            &self.pipelines.flipbook_bind_group_layout,
            &view,
            &self.flipbook_params_buffer,
        );
        self.flipbook_tiles = tiles as f32;
        self.flipbook_on = true;
    }

    /// Generates and uploads a PROCEDURAL smoke flipbook (no external asset needed):
    /// `tiles`×`tiles` frames, each one an animation phase of an fBm-modulated smoke puff (it
    /// grows, disperses and curls).
    pub fn set_procedural_smoke_flipbook(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let tiles: u32 = 4;
        let tile_px: u32 = 128;
        let (rgba, size) = generate_smoke_atlas(tiles, tile_px);
        self.set_flipbook(device, queue, &rgba, size, size, tiles);
    }

    /// Where the particles alive now can be, as a box (its two corners): spanned by where each was born
    /// and where its speed, its share of the gravity and the drag could take it over its life
    /// ([`reach`]), since the set was last idle. `None` while it is
    /// idle. What the frame's level of detail measures a camera's distance from — not the world's origin,
    /// which a city or a level far from it would have stood every particle past.
    #[must_use]
    pub fn region(&self) -> Option<(gizmo_math::Vec3, gizmo_math::Vec3)> {
        let c = self.clock.lock().ok()?;
        if c.idle() {
            return None;
        }
        c.region.map(|(lo, hi)| {
            (
                gizmo_math::Vec3::from_array(lo),
                gizmo_math::Vec3::from_array(hi),
            )
        })
    }

    /// Whether nothing spawned so far can still be alive — no spawn yet, or the elapsed time is
    /// past the end of the longest-lived particle ever spawned.
    ///
    /// The simulation dispatch and the draw covered the whole ring (`max_particles`, 100 000 by
    /// default) every frame, alive or not, and that is why `SimpleApp` used to switch the system
    /// off for every game — which made `ParticleEmitter` do nothing in all of them. The draw path
    /// skips both while this is true instead, so an idle particle system costs nothing and an
    /// emitter works everywhere; while it is not, both cover the [live span](Self::live_span) alone
    /// (since 2026-11-23). Every write into the ring goes through
    /// [`spawn_particles`](Self::spawn_particles), which is what keeps this honest.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.clock.lock().map(|c| c.idle()).unwrap_or(false)
    }

    /// Uploads this frame's timestep and elapsed time.
    pub fn update_params(&self, queue: &wgpu::Queue, dt: f32, time: f32) {
        if let Ok(mut c) = self.clock.lock() {
            c.now = time;
        }
        let count = self
            .obstacles
            .len()
            .min(crate::gpu_particles::types::MAX_PARTICLE_OBSTACLES);
        let mut obstacles = [[0.0f32; 4]; crate::gpu_particles::types::MAX_PARTICLE_OBSTACLES];
        obstacles[..count].copy_from_slice(&self.obstacles[..count]);
        let params = ParticleSimParams {
            dt,
            global_gravity: self.gravity,
            global_drag: self.drag,
            obstacle_count: count as f32,
            flow_target: [
                self.flow_target[0],
                self.flow_target[1],
                self.flow_target[2],
                self.flow_relax,
            ],
            // COMPUTE misc: x=türbülans, y=curl_strength (duman kıvrılması), z=mutlak zaman.
            // (flipbook config compute'ta kullanılmaz; ayrı flipbook_params_buffer'da.)
            misc: [self.turbulence, self.curl_strength, time, 0.0],
            obstacles,
            span: [self.first_particle, self.active_particles, 0, 0],
        };
        queue.write_buffer(&self.params_buffer, 0, bytemuck::cast_slice(&[params]));
        // Flipbook render config (FS group 2): x=tiles, y=flipbook açık, z=ışıklandırma açık.
        let fb = [
            self.flipbook_tiles,
            if self.flipbook_on { 1.0f32 } else { 0.0 },
            if self.lit { 1.0f32 } else { 0.0 },
            self.scatter_anisotropy.clamp(-0.95, 0.95),
        ];
        queue.write_buffer(&self.flipbook_params_buffer, 0, bytemuck::cast_slice(&fb));
    }

    /// [`spawn_particles`](Self::spawn_particles) for a numbered batch, **once**: a batch already
    /// uploaded is skipped, and the return says whether this call uploaded it.
    ///
    /// Spawning is not idempotent — every call advances the ring head and writes new particles — and
    /// the batch is read from a world the draw does not write: a frame drawn twice (a split screen,
    /// a test drawing the same prepared frame again) or drawn from a copy that was not refreshed
    /// would otherwise put the same particles out every time. `batch` must be new per frame of
    /// spawns and never 0.
    pub fn spawn_batch(
        &self,
        queue: &wgpu::Queue,
        batch: u64,
        new_particles: &[GpuParticle],
    ) -> bool {
        use std::sync::atomic::Ordering;
        if self.uploaded_batch.swap(batch, Ordering::Relaxed) == batch {
            return false;
        }
        self.spawn_particles(queue, new_particles);
        true
    }

    /// Writes new particles at the ring head, wrapping — a spawn larger than the remaining tail
    /// is split into two writes rather than truncated.
    pub fn spawn_particles(&self, queue: &wgpu::Queue, new_particles: &[GpuParticle]) {
        if new_particles.is_empty() {
            return;
        }

        let count = new_particles.len() as u32;
        // Where in the ring's whole history this spawn starts: the live span is counted from it.
        let start = self
            .ring_head
            .fetch_add(count, std::sync::atomic::Ordering::Relaxed);
        if let Ok(mut c) = self.clock.lock() {
            let longest = new_particles
                .iter()
                .map(|p| p.max_life)
                .fold(0.0f32, f32::max);
            // Where these can be over their lives: where each starts, and where its speed, its share
            // of the gravity and the drag could take it.
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for p in new_particles {
                for k in 0..3 {
                    let accel = if k == 1 {
                        -self.gravity * p.gravity_scale
                    } else {
                        0.0
                    };
                    let (low, high) = reach(
                        p.position[k],
                        p.velocity[k],
                        accel,
                        self.drag,
                        p.max_life.max(0.0),
                    );
                    lo[k] = lo[k].min(low);
                    hi[k] = hi[k].max(high);
                }
            }
            c.spawned(longest, (lo, hi));
            c.batch(start, longest);
        }

        let mut head = start % self.max_particles;

        let mut remaining = count;
        let mut offset = 0;

        while remaining > 0 {
            let to_write = remaining.min(self.max_particles - head);
            let slice = &new_particles[offset as usize..(offset + to_write) as usize];

            queue.write_buffer(
                &self.particles_buffer,
                (head as usize * std::mem::size_of::<GpuParticle>()) as wgpu::BufferAddress,
                bytemuck::cast_slice(slice),
            );

            head = (head + to_write) % self.max_particles;
            offset += to_write;
            remaining -= to_write;
        }
    }

    /// The span of the ring every particle that can still be alive is in: the slot of the first and
    /// how many, from the oldest spawn whose longest-lived particle has not yet died to the last
    /// written, at most the whole ring. `(0, 0)` with none. Spawns are written one after another
    /// round the ring, so what lies between two live ones is at worst dead.
    #[must_use]
    pub fn live_span(&self) -> (u32, u32) {
        let head = self.ring_head.load(std::sync::atomic::Ordering::Relaxed);
        let Ok(mut c) = self.clock.lock() else {
            return (0, self.max_particles);
        };
        match c.oldest_live() {
            None => (0, 0),
            Some(start) => {
                let count = head.wrapping_sub(start).min(self.max_particles);
                (head.wrapping_sub(count) % self.max_particles, count)
            }
        }
    }

    /// Sets the span this frame's step covers and every view draws — `count` particles from slot
    /// `first`, wrapping past the ring's end — and writes it where the step reads it.
    pub fn set_span(&mut self, queue: &wgpu::Queue, first: u32, count: u32) {
        self.first_particle = first % self.max_particles.max(1);
        self.active_particles = count.min(self.max_particles);
        let span = [self.first_particle, self.active_particles, 0, 0];
        queue.write_buffer(
            &self.params_buffer,
            std::mem::offset_of!(ParticleSimParams, span) as wgpu::BufferAddress,
            bytemuck::cast_slice(&span),
        );
    }

    /// Draws the span the step covered: one instance a particle, its slot's, in one draw or two
    /// where the span wraps past the ring's end.
    fn draw_span(&self, rpass: &mut wgpu::RenderPass<'_>) {
        let (first, count) = (self.first_particle, self.active_particles);
        let to_end = count.min(self.max_particles - first);
        rpass.draw(0..4, first..first + to_end);
        if count > to_end {
            rpass.draw(0..4, 0..count - to_end);
        }
    }

    #[tracing::instrument(skip_all, level = "trace")]
    /// Records the simulation dispatch for `active_particles` particles: the span
    /// [`set_span`](Self::set_span) wrote.
    pub fn compute_pass(&self, encoder: &mut wgpu::CommandEncoder, active_particles: u32) {
        if active_particles == 0 {
            return;
        }
        let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Particle Compute Pass"),
            timestamp_writes: None,
        });
        cpass.set_pipeline(&self.pipelines.compute_pipeline);
        cpass.set_bind_group(0, &self.pipelines.compute_bind_group, &[]);
        let workgroups = active_particles.div_ceil(64);
        cpass.dispatch_workgroups(workgroups, 1, 1);
        tracing::trace!(active_particles, workgroups, "[GpuParticles] simulated");
    }

    /// Builds group 1 for the draw: the scene's depth (`depth_view`, for soft particles), the view's
    /// clustered lights (`clusters`, `SceneState::view_cluster_buffers`) and the spots' `cookies`, which
    /// light a lit particle; and the fog of war (`post`) it stands in. The depth view changes on resize and the clusters with the view, so this is
    /// built every frame (it is cheap).
    pub fn create_depth_bind_group(
        &self,
        device: &wgpu::Device,
        depth_view: &wgpu::TextureView,
        clusters: (&wgpu::Buffer, &wgpu::Buffer),
        cookies: &crate::cookies::CookieTextures,
        post: &crate::post_process::PostProcessState,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("particle_depth_bind_group"),
            layout: &self.pipelines.depth_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: clusters.0.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: clusters.1.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&cookies.view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&cookies.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&post.fow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &post.post_params_buffer,
                        offset: 0,
                        // As far as the fog of war's end.
                        size: wgpu::BufferSize::new(320),
                    }),
                },
            ],
        })
    }

    #[tracing::instrument(skip_all, level = "trace")]
    /// Records the billboard draw of the span the step covered, taking the simulation buffer directly
    /// as instance data.
    pub fn render_pass<'a>(
        &'a self,
        rpass: &mut wgpu::RenderPass<'a>,
        global_bind_group: &'a wgpu::BindGroup,
        depth_bind_group: &'a wgpu::BindGroup,
    ) {
        if self.active_particles == 0 {
            return;
        }
        tracing::trace!(
            active_particles = self.active_particles,
            "[GpuParticles] drawing billboards"
        );
        rpass.set_pipeline(&self.pipelines.render_pipeline);
        rpass.set_bind_group(0, global_bind_group, &[]);
        rpass.set_bind_group(1, depth_bind_group, &[]); // soft particles: sahne derinliği
        rpass.set_bind_group(2, &self.flipbook_bind_group, &[]); // flipbook/SubUV atlas
        rpass.set_vertex_buffer(0, self.quad_vertex_buffer.slice(..));
        rpass.set_vertex_buffer(1, self.particles_buffer.slice(..));
        self.draw_span(rpass);
    }

    /// Records the billboards of the span the step covered depth only, where they show at all, into a
    /// pass whose depth attachment is the volumetric march's `veil_depth_view`: what it splits the air at.
    pub fn record_veil<'a>(
        &'a self,
        rpass: &mut wgpu::RenderPass<'a>,
        global_bind_group: &'a wgpu::BindGroup,
        depth_bind_group: &'a wgpu::BindGroup,
    ) {
        if self.active_particles == 0 {
            return;
        }
        rpass.set_pipeline(&self.pipelines.veil_pipeline);
        rpass.set_bind_group(0, global_bind_group, &[]);
        rpass.set_bind_group(1, depth_bind_group, &[]);
        rpass.set_bind_group(2, &self.flipbook_bind_group, &[]);
        rpass.set_vertex_buffer(0, self.quad_vertex_buffer.slice(..));
        rpass.set_vertex_buffer(1, self.particles_buffer.slice(..));
        self.draw_span(rpass);
    }

    /// Helper method to spawn an explosion of particles (e.g. dust or debris from a fracture).
    pub fn spawn_explosion(
        &self,
        queue: &wgpu::Queue,
        center: [f32; 3],
        count: u32,
        base_color: [f32; 4],
        force: f32,
    ) {
        self.spawn_particles(
            queue,
            &explosion_particles(center, count, base_color, force),
        );
    }
}

// ── Prosedürel duman flipbook üretimi (fBm) ──────────────────────────────────
fn hash2(x: i32, y: i32) -> f32 {
    let mut h = (x.wrapping_mul(374761393)).wrapping_add(y.wrapping_mul(668265263)) as u32;
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    h ^= h >> 16;
    h as f32 / u32::MAX as f32
}

fn vnoise(px: f32, py: f32) -> f32 {
    let x0 = px.floor() as i32;
    let y0 = py.floor() as i32;
    let fx = px - x0 as f32;
    let fy = py - y0 as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let n00 = hash2(x0, y0);
    let n10 = hash2(x0 + 1, y0);
    let n01 = hash2(x0, y0 + 1);
    let n11 = hash2(x0 + 1, y0 + 1);
    let nx0 = n00 * (1.0 - ux) + n10 * ux;
    let nx1 = n01 * (1.0 - ux) + n11 * ux;
    nx0 * (1.0 - uy) + nx1 * uy
}

fn fbm(px: f32, py: f32) -> f32 {
    let mut v = 0.0;
    let mut amp = 0.5;
    let mut freq = 1.0;
    for _ in 0..4 {
        v += amp * vnoise(px * freq, py * freq);
        freq *= 2.0;
        amp *= 0.5;
    }
    v
}

fn sstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Generates a `tiles`×`tiles` frame smoke atlas; each frame is one animation phase (it grows,
/// disperses and curls through fBm). White smoke, with alpha as density. Returns (RGBA8 data,
/// atlas edge in pixels).
pub fn generate_smoke_atlas(tiles: u32, tile_px: u32) -> (Vec<u8>, u32) {
    let size = tiles * tile_px;
    let frames = tiles * tiles;
    let mut data = vec![0u8; (size * size * 4) as usize];
    for f in 0..frames {
        let phase = f as f32 / frames as f32; // 0..1
        let tx = (f % tiles) * tile_px;
        let ty = (f / tiles) * tile_px;
        let ox = phase * 7.3; // fBm kayması → kare kare evrilir
        let oy = phase * 3.1;
        let radius = 0.35 + phase * 0.55; // topak büyür
        let dissip = 1.0 - phase * 0.65; // ömür sonuna doğru soluklaşır
        for py in 0..tile_px {
            for px in 0..tile_px {
                let u = (px as f32 / (tile_px - 1) as f32) * 2.0 - 1.0;
                let v = (py as f32 / (tile_px - 1) as f32) * 2.0 - 1.0;
                let r = (u * u + v * v).sqrt();
                let radial = 1.0 - sstep(radius * 0.35, radius, r); // merkez dolu, kenar boş
                let n = fbm(u * 2.3 + ox, v * 2.3 + oy); // ~0..1
                let density = (radial * (0.3 + 0.95 * n) * dissip).clamp(0.0, 1.0);
                let a = (density * 255.0) as u8;
                let idx = (((ty + py) * size + (tx + px)) * 4) as usize;
                data[idx] = 240;
                data[idx + 1] = 244;
                data[idx + 2] = 255;
                data[idx + 3] = a;
            }
        }
    }
    (data, size)
}

/// Where a particle can be over `life` seconds along one axis, as the lowest and the highest point:
/// from `start` at `velocity`, under a constant `accel` (m/s²) and the system's `drag` — the motion
/// the compute pass steps, `dv/dt = accel − drag·v`, without the swirl, the flow and the obstacles.
///
/// The box this spans used to be where each particle started and where its first speed would take
/// it in a straight line: a falling spark's was its whole life's fall short, and smoke that rises
/// (a negative [`GpuParticle::gravity_scale`]) was outside its own box.
#[must_use]
pub fn reach(start: f32, velocity: f32, accel: f32, drag: f32, life: f32) -> (f32, f32) {
    let at = |t: f32| {
        if drag > 1e-6 {
            let terminal = accel / drag;
            start + terminal * t + (velocity - terminal) * (1.0 - (-drag * t).exp()) / drag
        } else {
            start + velocity * t + 0.5 * accel * t * t
        }
    };
    // Where it turns back, if it does within its life: the speed is zero there.
    let turn = if drag > 1e-6 {
        let ratio = accel / (accel - drag * velocity);
        (ratio > 0.0 && ratio < 1.0).then(|| -ratio.ln() / drag)
    } else {
        (accel != 0.0)
            .then_some(-velocity / accel)
            .filter(|t| *t > 0.0)
    };
    let end = at(life);
    let mut lo = start.min(end);
    let mut hi = start.max(end);
    if let Some(t) = turn.filter(|t| *t < life) {
        let x = at(t);
        lo = lo.min(x);
        hi = hi.max(x);
    }
    (lo, hi)
}

/// `count` particles bursting from `center` with up to `force` m/s and an upward bias, in
/// `base_color` — what [`GpuParticleSystem::spawn_explosion`] puts out, made on the CPU so a frame
/// can hand them to the draw (the facade's `ParticleSpawns`) instead of writing the GPU ring itself.
#[must_use]
pub fn explosion_particles(
    center: [f32; 3],
    count: u32,
    base_color: [f32; 4],
    force: f32,
) -> Vec<GpuParticle> {
    let mut new_particles = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let u: f32 = rand::random();
        let v: f32 = rand::random();
        let theta = u * 2.0 * std::f32::consts::PI;
        let phi = (2.0 * v - 1.0).acos();
        let r = force * (0.5 + 0.5 * rand::random::<f32>());

        let vx = r * phi.sin() * theta.cos();
        let vy = r * phi.sin() * theta.sin() + force * 0.5; // Upward bias
        let vz = r * phi.cos();

        let life = 0.5 + rand::random::<f32>() * 1.5;

        new_particles.push(GpuParticle {
            position: center,
            // `life` is an AGE that starts at 0 and grows toward `max_life`;
            // the compute/render shaders treat `life >= max_life` as dead.
            // Spawning with `life == max_life` makes every particle born dead
            // (never integrated, never drawn), so explosion/dust bursts were
            // completely invisible. Start the age at 0.
            life: 0.0,
            velocity: [vx, vy, vz],
            max_life: life,
            color: base_color,
            color_end: base_color,
            size_start: 0.1 + rand::random::<f32>() * 0.2,
            size_end: 0.0,
            gravity_scale: 1.0,
            glow: 0.0,
        });
    }
    new_particles
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu_particles::types::GpuParticle;

    async fn setup_headless_gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
        crate::test_gpu::headless_device().await
    }

    async fn read_buffer<T: bytemuck::Pod>(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
    ) -> Vec<T> {
        let size = buffer.size();
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Test Staging Buffer"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_buffer_to_buffer(buffer, 0, &staging, 0, size);
        queue.submit(Some(encoder.finish()));
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |v| tx.send(v).unwrap());
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv().unwrap().unwrap();
        let data = slice
            .get_mapped_range()
            // wgpu 30 made this fallible; the range is the whole buffer we just mapped, so a
            // failure here is a programming error rather than a runtime condition.
            .expect("a just-mapped buffer's full range is always valid");
        let out = bytemuck::cast_slice(&data).to_vec();
        drop(data);
        staging.unmap();
        out
    }

    fn dummy_global_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        // Matches particle_render.wgsl @group(0): a single uniform buffer.
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("test_particle_global_layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        })
    }

    // Regression: spawn_explosion used to write `life == max_life`, so every
    // spawned particle was born dead — the compute/render shaders treat
    // `life >= max_life` as dead, so impact/fracture dust bursts were invisible
    // and never integrated. A born-alive particle must (a) satisfy life<max_life
    // and (b) have its age advanced by a compute step (the dead branch would
    // leave it untouched).
    #[test]
    fn test_spawn_explosion_particles_are_born_alive() {
        // Guard testin tamamı boyunca: aynı anda birden fazla canlı cihaz sürücüyü
        // düşürüyor (bkz. `crate::test_gpu`).
        let _gpu = crate::test_gpu::gpu_lock();
        pollster::block_on(async {
            let Some((device, queue)) = setup_headless_gpu().await else {
                tracing::info!("Skipping GPU test: no wgpu adapter found");
                return;
            };
            let layout = dummy_global_layout(&device);
            let mut system =
                GpuParticleSystem::new(&device, 64, &layout, wgpu::TextureFormat::Rgba8UnormSrgb);

            // Explosion fills the ring buffer starting at head 0 → indices [0, 8).
            system.spawn_explosion(&queue, [0.0, 10.0, 0.0], 8, [1.0, 1.0, 1.0, 1.0], 2.0);
            let before: Vec<GpuParticle> =
                read_buffer(&device, &queue, &system.particles_buffer).await;
            for (i, p) in before.iter().take(8).enumerate() {
                assert!(
                    p.life < p.max_life,
                    "spawned particle {} born dead: life={} max_life={}",
                    i,
                    p.life,
                    p.max_life
                );
            }

            // One compute step must advance the age of the (live) spawned particles.
            // With the old life==max_life bug the shader's dead branch returns
            // immediately and life would be unchanged — a clean discriminator.
            system.update_params(&queue, 1.0 / 60.0, 0.0);
            assert_eq!(
                system.live_span(),
                (0, 8),
                "the live span is the eight spawned"
            );
            system.set_span(&queue, 0, 8);
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            system.compute_pass(&mut encoder, system.active_particles);
            queue.submit(Some(encoder.finish()));
            let after: Vec<GpuParticle> =
                read_buffer(&device, &queue, &system.particles_buffer).await;
            for i in 0..8 {
                assert!(
                    after[i].life > before[i].life,
                    "particle {} did not integrate (age {} -> {}); born-dead?",
                    i,
                    before[i].life,
                    after[i].life
                );
            }

            // The step covers its span and nothing else, wrapping past the ring's end: slots 62, 63, 0
            // and 1 of a span of four from 62 age, slots 2 – 7, alive too, do not.
            system.set_span(&queue, 62, 4);
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            system.compute_pass(&mut encoder, system.active_particles);
            queue.submit(Some(encoder.finish()));
            let spanned: Vec<GpuParticle> =
                read_buffer(&device, &queue, &system.particles_buffer).await;
            for i in 0..8 {
                let stepped = spanned[i].life > after[i].life;
                assert_eq!(
                    stepped,
                    i < 2,
                    "slot {i}: stepped {stepped}, in the span {}",
                    i < 2
                );
            }
        });
    }

    /// A particle's share of the gravity is what pulls it: at 1 it falls, at 0 it floats where it
    /// was, below 0 it rises — and the system's box ([`GpuParticleSystem::region`]) holds where
    /// each went. Every particle fell alike before 2026-12-08, so smoke could not rise.
    #[test]
    fn a_particle_falls_floats_or_rises_by_its_gravity_scale() {
        let _gpu = crate::test_gpu::gpu_lock();
        pollster::block_on(async {
            let Some((device, queue)) = setup_headless_gpu().await else {
                tracing::info!("Skipping GPU test: no wgpu adapter found");
                return;
            };
            let layout = dummy_global_layout(&device);
            let mut system =
                GpuParticleSystem::new(&device, 64, &layout, wgpu::TextureFormat::Rgba8UnormSrgb);
            let at = |gravity_scale: f32| GpuParticle {
                position: [0.0, 10.0, 0.0],
                life: 0.0,
                velocity: [0.0; 3],
                max_life: 5.0,
                color: [1.0; 4],
                color_end: [1.0; 4],
                size_start: 1.0,
                size_end: 1.0,
                gravity_scale,
                glow: 0.0,
            };
            system.spawn_particles(&queue, &[at(1.0), at(0.0), at(-0.2)]);
            system.update_params(&queue, 1.0 / 60.0, 0.0);
            system.set_span(&queue, 0, 3);
            for _ in 0..60 {
                let mut encoder =
                    device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
                system.compute_pass(&mut encoder, system.active_particles);
                queue.submit(Some(encoder.finish()));
            }
            let after: Vec<GpuParticle> =
                read_buffer(&device, &queue, &system.particles_buffer).await;
            let heights: Vec<f32> = after.iter().take(3).map(|p| p.position[1]).collect();
            assert!(
                heights[0] < 7.0,
                "a whole gravity's particle fell a second's worth: {heights:?}"
            );
            assert!(
                (heights[1] - 10.0).abs() < 1e-4,
                "a weightless particle floated: {heights:?}"
            );
            assert!(
                heights[2] > 10.5,
                "a negative gravity's particle rose: {heights:?}"
            );
            let (lo, hi) = system.region().expect("three particles alive");
            assert!(
                lo.y <= heights[0] && hi.y >= heights[2],
                "the box {lo:?}..{hi:?} holds them: {heights:?}"
            );
        });
    }

    /// [`reach`] holds the path the compute pass steps — a spark thrown up and falling back, smoke
    /// climbing, a stone with no drag — and no more than a step's worth beyond it.
    #[test]
    fn reach_spans_the_stepped_path() {
        let cases = [
            (2.0, -9.81, 0.8, 1.5),
            (0.0, 1.5, 0.8, 4.0),
            (-1.0, 2.0, 0.8, 3.0),
            (3.0, -9.81, 0.0, 1.0),
            (1.0, 0.0, 0.8, 2.0),
        ];
        for (velocity, accel, drag, life) in cases {
            // The compute pass's step: the velocity first, then the position.
            let dt = 1.0 / 1000.0;
            let (mut x, mut v, mut lo, mut hi) = (5.0f32, velocity, 5.0f32, 5.0f32);
            let mut t = 0.0;
            while t < life {
                v += accel * dt;
                v -= v * drag * dt;
                x += v * dt;
                lo = lo.min(x);
                hi = hi.max(x);
                t += dt;
            }
            let (r_lo, r_hi) = reach(5.0, velocity, accel, drag, life);
            let slack = 0.02;
            assert!(r_lo <= lo + slack && r_hi >= hi - slack, "{velocity} m/s, {accel} m/s², drag {drag}: reach {r_lo}..{r_hi}, stepped {lo}..{hi}");
            assert!(r_lo >= lo - slack && r_hi <= hi + slack, "{velocity} m/s, {accel} m/s², drag {drag}: reach {r_lo}..{r_hi} is wider than {lo}..{hi}");
        }
    }
}

/// The elapsed time the particle set was last told, and when the last particle spawned so far
/// dies. Pure arithmetic, so it is tested without a device.
#[derive(Debug, Default, Clone)]
struct ParticleClock {
    now: f32,
    /// `None` until the first spawn: a set nothing was ever put into is idle.
    quiet_after: Option<f32>,
    /// Where the particles spawned since the set was last idle can be ([`GpuParticleSystem::region`]).
    region: Option<([f32; 3], [f32; 3])>,
    /// The spawns that can still have a particle alive, oldest first: where each started in the ring's
    /// whole history (`ring_head` before it) and when its longest-lived particle dies.
    batches: std::collections::VecDeque<(u32, f32)>,
}

impl ParticleClock {
    /// A spawn at the current time whose longest-lived particle lives `max_life` seconds, its particles
    /// within `bounds` over their lives. A spawn into an idle set starts the region again.
    fn spawned(&mut self, max_life: f32, bounds: ([f32; 3], [f32; 3])) {
        self.region = match self.region.filter(|_| !self.idle()) {
            Some((lo, hi)) => Some((
                std::array::from_fn(|k| lo[k].min(bounds.0[k])),
                std::array::from_fn(|k| hi[k].max(bounds.1[k])),
            )),
            None => Some(bounds),
        };
        // A frame of slack, so the frame a particle dies on is still drawn.
        let end = self.now + max_life.max(0.0) + 0.1;
        self.quiet_after = Some(self.quiet_after.map_or(end, |q| q.max(end)));
    }

    fn idle(&self) -> bool {
        self.quiet_after.is_none_or(|q| self.now > q)
    }

    /// A spawn written from `start` in the ring's history now, whose longest-lived particle lives
    /// `max_life` seconds.
    fn batch(&mut self, start: u32, max_life: f32) {
        // The same frame of slack as `spawned`.
        self.batches
            .push_back((start, self.now + max_life.max(0.0) + 0.1));
    }

    /// Where the oldest spawn that can still have a particle alive started; the dead ones before it are
    /// forgotten. A later spawn can die first: it stays until the ones before it have gone, and the
    /// span covers it, dead, as it covers whatever lies between live ones.
    fn oldest_live(&mut self) -> Option<u32> {
        while self
            .batches
            .front()
            .is_some_and(|&(_, dies)| self.now > dies)
        {
            self.batches.pop_front();
        }
        self.batches.front().map(|&(start, _)| start)
    }
}

#[cfg(test)]
mod clock_tests {
    use super::ParticleClock;

    const HERE: ([f32; 3], [f32; 3]) = ([0.0; 3], [1.0; 3]);

    #[test]
    fn idle_until_the_first_spawn_and_after_the_last_particle_dies() {
        let mut c = ParticleClock::default();
        assert!(c.idle(), "nothing spawned yet");
        c.now = 10.0;
        c.spawned(2.0, HERE);
        assert!(!c.idle());
        c.spawned(0.5, HERE); // a shorter one later does not cut the longer one short
        c.now = 12.0;
        assert!(!c.idle(), "the 2 s particle is still alive");
        c.now = 12.2;
        assert!(c.idle(), "everything spawned has died");
        c.spawned(1.0, HERE);
        assert!(!c.idle(), "a new spawn wakes it");
    }

    #[test]
    fn the_region_grows_with_the_spawns_and_starts_again_after_idle() {
        let mut c = ParticleClock::default();
        c.spawned(1.0, ([500.0, 0.0, 400.0], [501.0, 2.0, 401.0]));
        c.spawned(1.0, ([490.0, 0.0, 405.0], [491.0, 1.0, 406.0]));
        assert_eq!(
            c.region,
            Some(([490.0, 0.0, 400.0], [501.0, 2.0, 406.0])),
            "a car's trail: the region spans it"
        );
        c.now = 5.0;
        c.spawned(1.0, ([0.0; 3], [1.0; 3]));
        assert_eq!(
            c.region,
            Some(([0.0; 3], [1.0; 3])),
            "after the last died, it starts again where the next is born"
        );
    }

    /// The live span starts at the oldest spawn that can still have a particle alive: a stream of
    /// one-second spawns a frame apart covers about a second of them, not everything ever spawned.
    #[test]
    fn the_live_span_starts_at_the_oldest_spawn_still_alive() {
        let mut c = ParticleClock::default();
        assert_eq!(c.oldest_live(), None, "nothing spawned");
        for frame in 0..120u32 {
            c.now = frame as f32 / 60.0;
            c.batch(frame * 10, 1.0);
        }
        // At t = 119/60 the spawns of the last 1.1 s (1 s and the frame of slack) are alive.
        let oldest = c.oldest_live().expect("alive");
        assert!(
            (520..=540).contains(&oldest),
            "the oldest live spawn started at {oldest}"
        );
        c.now = 10.0;
        assert_eq!(c.oldest_live(), None, "all of them have died");
        // A long-lived spawn holds the span open behind shorter ones after it.
        c.batch(5000, 5.0);
        c.now = 10.5;
        c.batch(5100, 0.1);
        c.now = 11.0;
        assert_eq!(
            c.oldest_live(),
            Some(5000),
            "the five-second spawn is alive"
        );
    }
}
