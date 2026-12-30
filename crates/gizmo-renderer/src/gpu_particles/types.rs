/// One GPU-simulated particle: 80 bytes that are stepped by a compute pass and then drawn, with
/// no copy in between, as the instance data [`GpuParticle::desc`] describes.
///
/// A particle is respawned rather than removed — the buffer's length never changes, and a dead
/// particle is one whose [`Self::life`] has reached its [`Self::max_life`]. That is what keeps the whole system to one
/// dispatch and one draw with no CPU readback.
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GpuParticle {
    /// World-space position.
    pub position: [f32; 3],
    /// Its **age**, in seconds: spawn it at `0.0`. The compute pass adds each step's `dt`, and at
    /// [`max_life`](Self::max_life) or over the particle is dead and its slot free.
    ///
    /// This said "seconds of life left, dead at or below zero" until 2026-11-15 — the opposite of
    /// what the shaders do — and a particle spawned by that reading (`life = max_life`) was born
    /// dead: `dunya`'s rain, every drop of it.
    pub life: f32,
    /// Velocity, m/s.
    pub velocity: [f32; 3],
    /// How long it lives, in seconds; `life / max_life` is the 0→1 age the shader fades and scales
    /// by. `0` is never drawn.
    pub max_life: f32,
    /// Tint at spawn, RGBA.
    pub color: [f32; 4],
    /// Tint at death: the shader goes from [`color`](Self::color) to this over the particle's age.
    /// The same as `color` holds the tint, as every particle did until 2026-12-24 — there was only
    /// the one, so [`ParticleEmitter::color_end`](crate::components::ParticleEmitter::color_end)
    /// reached nothing, and smoke or spray could not thin out as it aged: it stood at its full
    /// alpha and went in the last fifth of its life. (That last fifth, and the first tenth, still
    /// fade it in and out, whatever the two tints.)
    pub color_end: [f32; 4],
    /// Billboard size at spawn.
    pub size_start: f32,
    /// Billboard size at death; the shader interpolates between the two over the particle's age.
    pub size_end: f32,
    /// How much of the system's gravity ([`GpuParticleSystem::gravity`](super::GpuParticleSystem::gravity))
    /// pulls it: `1` falls as every particle did before this, `0` floats, below `0` rises — smoke and
    /// steam, which climb at `-gravity_scale × gravity / drag` once the drag has caught up.
    pub gravity_scale: f32,
    /// How much of its light is its own where the system's particles are lit
    /// ([`GpuParticleSystem::lit`](super::GpuParticleSystem::lit)): `0` is lit as the rest are, `1`
    /// gives off its colour whatever falls on it — a spark in a scene whose smoke is shaded. With
    /// the system unlit every particle does. The 80th byte ends here, and the `vec4` attribute the
    /// sizes are read as.
    pub glow: f32,
}

impl GpuParticle {
    /// This struct as a per-instance vertex layout — five `vec4`s covering the whole record, at
    /// locations 0..=3 and 5 (4 is the quad's corner: `billboard_pipeline`), so the simulation
    /// buffer is bound directly as instance data.
    pub fn desc<'a>() -> wgpu::VertexBufferLayout<'a> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<GpuParticle>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x4,
                }, // pos + life
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x4,
                }, // vel + max_life
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x4,
                }, // color
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 5,
                    format: wgpu::VertexFormat::Float32x4,
                }, // color at death
                wgpu::VertexAttribute {
                    offset: 64,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32x4,
                }, // sizes + padding
            ],
        }
    }
}

/// The maximum number of obstacle spheres the particle-sim uniform can carry.
pub const MAX_PARTICLE_OBSTACLES: usize = 8;

/// The per-frame parameters the particle compute pass reads.
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ParticleSimParams {
    /// The timestep, in seconds.
    pub dt: f32,
    /// Downward acceleration applied to every particle, m/s².
    pub global_gravity: f32,
    /// Per-second velocity damping.
    pub global_drag: f32,
    /// How many obstacles are active (0 = none → deflection OFF, the old behaviour).
    pub obstacle_count: f32,
    /// xyz = the nominal flow velocity (the relaxation target), w = the relaxation rate
    /// (0 = off). Particle velocities are drawn smoothly towards the target each frame, so the
    /// flow lines become parallel again downstream of an obstacle.
    pub flow_target: [f32; 4],
    /// x = turbulence strength (the divergence-free swirl amplitude added to the relaxation
    /// target, which gives smoke-like undulating filaments). yzw are reserved for future use.
    pub misc: [f32; 4],
    /// Obstacle spheres: xyz = the centre (world), w = the radius. The first `obstacle_count`
    /// are valid.
    pub obstacles: [[f32; 4]; MAX_PARTICLE_OBSTACLES],
    /// The span of the ring the step covers: x = the slot of its first particle, y = how many,
    /// wrapping past the ring's end; zw unused. Every particle that can still be alive is in it
    /// ([`GpuParticleSystem::live_span`](crate::gpu_particles::GpuParticleSystem::live_span)).
    pub span: [u32; 4],
}
