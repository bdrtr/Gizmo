//! The missing link between `ParticleEmitter` and the GPU particle system.
//!
//! # Why this file exists
//!
//! Everything else on the particle path was already here. The draw path calls `update_params` and
//! `compute_pass` on `renderer.gpu_particles` every frame, and `passes/forward` draws the result.
//! What nothing did was **put anything in it**: the engine simulated and drew a particle set that
//! no scene ever populated, because the step that reads `ParticleEmitter` entities and spawns from
//! them lived only inside `gizmo-studio`'s own render pipeline.
//!
//! So an entity carrying a `ParticleEmitter` emitted nothing, for anyone using the engine's
//! out-of-the-box pass. Same shape as `LodGroup` (visible only to studio) and as skeletal
//! animation (systems written, exported, never scheduled) — see `docs/ENGINE.md`.
//!
//! # Two halves
//!
//! Stepping an emitter writes it — its burst is taken, its timer runs — so that is frame
//! preparation's ([`step_particle_emitters`], from `prepare_frame`), and what it emits is kept as
//! the [`ParticleSpawns`] resource, replaced every frame. The draw uploads what that resource
//! holds and writes nothing back: it used to step the emitters itself, which made it a writer of
//! the world it draws.
//!
//! # Why it is in the facade and not in `gizmo-renderer`
//!
//! It needs both halves and they live in different crates: `GpuParticleSystem` is in
//! `gizmo-renderer`, and `Transform` — which is where an emitter *is* — is in
//! `gizmo-physics-core`, which `gizmo-renderer` does not depend on. This is the lowest crate that
//! can see both. [`emit`] is `pub` because studio calls it instead of keeping its own copy of the
//! rule, so the two paths cannot drift.
//!
//! # Randomness
//!
//! The code this replaces called `rand::rng()`. Here the jitter comes from a four-line xorshift
//! seeded per emitter per frame instead, for two reasons that both happen to point the same way.
//! The facade would otherwise gain a dependency — every one of those is a compile-time and
//! supply-chain cost paid by everyone who builds `gizmo-engine`, and cosmetic jitter is a thin
//! reason to charge it. And a deterministic engine emitting nondeterministic sparks is a small
//! lie: a replay now reproduces its particles as exactly as it reproduces its physics. Nothing
//! here writes simulation state either way, so this was never a contract violation — only an
//! avoidable inconsistency.

use crate::renderer::components::ParticleEmitter;
use crate::renderer::gpu_particles::GpuParticle;
use gizmo_core::Entity;
use gizmo_core::World;
use gizmo_math::Vec3;

/// How many particles one emitter may spawn in a single frame.
///
/// A frame drop makes `dt` large, which makes the accumulator hand out hundreds of spawns at once
/// and turns one stutter into a sustained one. The cap converts that into dropped particles, which
/// nobody sees, instead of a frame-rate collapse, which everybody does.
const MAX_SPAWNS_PER_FRAME: u32 = 100;

/// How many particles one emitter's [`burst`](ParticleEmitter::burst) may put out in a frame.
/// Larger than the rate cap — a burst is meant to be big and happens once — but bounded, so a
/// mistyped count does not stall a frame on a giant upload.
const MAX_BURST: u32 = 4096;

/// The particles this frame's emitters put out — and its fracture dust ([`fracture_dust`]) — for the
/// draw to upload into the GPU particle system. Written whole by the frame's preparation every
/// frame, never carried over, and numbered:
/// the draw cannot clear it (it reads the world, it does not write it), so the GPU particle system
/// remembers the last batch it uploaded and skips it when it comes round again — a frame drawn
/// twice, or drawn from a copy of the world that was not refreshed, spawns nothing twice.
#[derive(Clone, Debug)]
pub struct ParticleSpawns {
    batch: u64,
    particles: Vec<GpuParticle>,
}

impl ParticleSpawns {
    fn new(particles: Vec<GpuParticle>) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            batch: NEXT.fetch_add(1, Ordering::Relaxed),
            particles,
        }
    }

    /// This frame's new particles, in emitter order.
    #[must_use]
    pub fn particles(&self) -> &[GpuParticle] {
        &self.particles
    }

    /// Which batch this is: new every [`step_particle_emitters`], never 0, unique in the process.
    #[must_use]
    pub fn batch(&self) -> u64 {
        self.batch
    }
}

/// Advance every active emitter by `dt` and keep what it owes as this frame's [`ParticleSpawns`],
/// replacing last frame's.
///
/// Call once per frame, before the draw — `prepare_frame` does. The draw uploads the spawns before
/// its particle compute pass, so they are stepped in the same frame.
pub fn step_particle_emitters(world: &mut World, dt: f32) {
    // Where each emitter is, read before the emitters are borrowed for writing.
    // Through its parents: a car's smoke comes from the car.
    let placed: Vec<(Entity, Option<(Vec3, gizmo_math::Quat)>)> = world
        .query::<(Entity, &ParticleEmitter)>()
        .iter()
        .map(|(entity, _)| {
            let place = crate::systems::transform::world_matrix(world, entity).map(|m| {
                let (_, rotation, at) = m.to_scale_rotation_translation();
                (at, rotation)
            });
            (entity, place)
        })
        .collect();
    let mut spawned = Vec::new();
    if !placed.is_empty() {
        // Seeded from the frame so successive frames differ, and mixed with the entity below so
        // two emitters in the same frame do not emit in lockstep.
        let frame = world
            .get_resource::<gizmo_core::time::Time>()
            .map_or(0, |t| t.frame());
        let mut emitters = world.query_mut::<&mut ParticleEmitter>();
        for (id, place) in placed {
            let Some(mut emitter) = emitters.get_mut(id) else {
                continue;
            };
            // An emitter with no transform still emits, at its own local offset. It is a worse
            // answer than a position but a much better one than silence, and it is what a caller
            // who spawned a bare emitter almost certainly meant.
            let origin = match place {
                Some((position, rotation)) => position + rotation.mul_vec3(emitter.local_offset),
                None => emitter.local_offset,
            };
            if !emitter.is_active {
                // Where it is turned on again is where its smoke begins.
                emitter.path(origin, dt);
                continue;
            }
            // One stream per (frame, emitter): the same frame replays the same sparks, and
            // neighbouring emitters do not emit in lockstep.
            let mut rng = gizmo_math::Rng::with_stream(frame, u64::from(id.id()));
            emit(&mut emitter, origin, dt, &mut rng, &mut spawned);
        }
    }
    world.insert_resource(ParticleSpawns::new(spawned));
}

/// The dust of this frame's fractures: one burst per [`FractureEvent`](gizmo_physics_core::FractureEvent)
/// the physics world reported, as many particles and as fast as the impact was hard.
///
/// The frame's preparation adds it to [`ParticleSpawns`], which the draw uploads. It used to be
/// written straight into the GPU particle ring by the app loop, during the game's update — a write
/// into what the draw reads, made from the game's side.
#[cfg(feature = "physics")]
pub fn fracture_dust(world: &World) -> Vec<GpuParticle> {
    let Some(physics) = world.get_resource::<crate::physics::world::PhysicsWorld>() else {
        return Vec::new();
    };
    let dust_colour = [0.6, 0.55, 0.5, 0.8];
    physics
        .fracture_events
        .iter()
        .flat_map(|event| {
            let centre = event.impact_point.to_array();
            let force = (event.impact_force * 0.01).clamp(2.0, 15.0);
            let count = (event.impact_force * 0.1).clamp(50.0, 500.0) as u32;
            crate::renderer::gpu_particles::explosion_particles(centre, count, dust_colour, force)
        })
        .collect()
}

/// Adds this frame's [`fracture_dust`] to its [`ParticleSpawns`] — after
/// [`step_particle_emitters`], in the same batch.
#[cfg(feature = "physics")]
pub(crate) fn add_fracture_dust(world: &mut World) {
    let dust = fracture_dust(world);
    if dust.is_empty() {
        return;
    }
    let spawns = world
        .get_resource_mut::<ParticleSpawns>()
        .map(|mut s| s.particles.extend_from_slice(&dust));
    if spawns.is_none() {
        world.insert_resource(ParticleSpawns::new(dust));
    }
}

/// What one emitter puts out this frame, appended to `out`: its pending
/// [`burst`](ParticleEmitter::burst) all at once, then what its `spawn_rate` owes for `dt`, each
/// where the emitter was when it was due ([`ParticleEmitter::path`]).
///
/// The one place the emission rule lives, so the game's frame ([`step_particle_emitters`]) and the
/// studio's agree. They used to be two copies of the loop — the studio's comment said "the two
/// must change together" — and a burst added to one would have been a burst in one picture only.
pub fn emit(
    emitter: &mut ParticleEmitter,
    origin: Vec3,
    dt: f32,
    rng: &mut gizmo_math::Rng,
    out: &mut Vec<GpuParticle>,
) {
    for _ in 0..emitter.take_burst().min(MAX_BURST) {
        out.push(particle(emitter, origin, rng));
    }
    let path = emitter.path(origin, dt);
    if emitter.spawn_rate <= 0.0 {
        return;
    }
    emitter.add_time(dt);
    let interval = 1.0 / emitter.spawn_rate;
    let mut this_frame = 0;
    while emitter.get_accumulator() >= interval && this_frame < MAX_SPAWNS_PER_FRAME {
        emitter.consume_time(interval);
        this_frame += 1;
        // What is left owed is how long ago this one was due.
        let ago = (emitter.get_accumulator() / dt.max(f32::MIN_POSITIVE)).clamp(0.0, 1.0);
        out.push(particle(emitter, origin - path * ago, rng));
    }
}

/// One particle as `emitter` makes them, at `origin`.
fn particle(emitter: &ParticleEmitter, origin: Vec3, rng: &mut gizmo_math::Rng) -> GpuParticle {
    let jitter = Vec3::new(
        rng.signed() * emitter.velocity_randomness,
        rng.signed() * emitter.velocity_randomness,
        rng.signed() * emitter.velocity_randomness,
    );
    let velocity = emitter.initial_velocity + jitter;
    let life = (emitter.lifespan + rng.signed() * emitter.lifespan_randomness).max(0.1);
    GpuParticle {
        position: [origin.x, origin.y, origin.z],
        life: 0.0,
        velocity: [velocity.x, velocity.y, velocity.z],
        max_life: life,
        color: emitter.color_start.into(),
        color_end: emitter.color_end.into(),
        size_start: emitter.size_start,
        size_end: emitter.size_end,
        gravity_scale: emitter.gravity_scale,
        glow: emitter.glow,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_physics_core::components::Transform;

    /// Where the particles of `frames` frames were put out, the entity `place` moves to each.
    fn trail(world: &mut World, frames: u32, mut place: impl FnMut(&mut World, u32)) -> Vec<Vec3> {
        let mut out = Vec::new();
        for frame in 0..frames {
            place(world, frame);
            step_particle_emitters(world, 1.0 / 60.0);
            let spawns = world.get_resource::<ParticleSpawns>().expect("stepped");
            out.extend(spawns.particles().iter().map(|p| Vec3::from(p.position)));
        }
        out
    }

    /// **A fast emitter's particles are laid along its way.** A tyre at 72 m/s smoking 300 a second goes
    /// 1.2 m a frame: one every 0.24 m, however the frames fall. Discriminating: put out where the frame
    /// finds it, five to a place and the places 1.2 m apart. A jump of 40 m has none along it, nor has
    /// the way it went turned off.
    #[test]
    fn a_fast_emitter_lays_its_particles_along_its_way() {
        let mut world = World::new();
        let mut smoke = ParticleEmitter::with_rate(300.0);
        smoke.velocity_randomness = 0.0;
        let tyre = world.spawn_bundle((Transform::new(Vec3::ZERO), smoke));
        let step = 72.0 / 60.0;
        let put = |world: &mut World, x: f32| {
            world
                .query_mut::<&mut Transform>()
                .get_mut(tyre)
                .expect("the tyre")
                .position = Vec3::new(x, 0.0, 0.0);
        };
        let turn = |world: &mut World, on: bool| {
            world
                .query_mut::<&mut ParticleEmitter>()
                .get_mut(tyre)
                .expect("the tyre")
                .is_active = on;
        };
        let way = trail(&mut world, 30, |w, frame| put(w, frame as f32 * step));
        assert!(way.len() > 140);
        // Past the first frame, which has no way behind it.
        for pair in way[6..].windows(2) {
            let gap = pair[1].x - pair[0].x;
            assert!((gap - 0.24).abs() < 0.01, "a gap of {gap} m");
        }
        let end = 29.0 * step;
        let after = trail(&mut world, 1, |w, _| put(w, end + 40.0));
        assert!(!after.is_empty() && after.iter().all(|p| (p.x - end - 40.0).abs() < 0.01));
        // It drives on, at a speed that would itself be a jump from rest.
        let on = trail(&mut world, 4, |w, k| {
            put(w, end + 40.0 + (k + 1) as f32 * step)
        });
        let widest = on.windows(2).map(|p| p[1].x - p[0].x).fold(0.0, f32::max);
        assert!(widest < 0.25, "after the jump, {widest} m between two");
        // Off for ten frames of its way, then on again.
        let from = end + 40.0 + 4.0 * step;
        turn(&mut world, false);
        let off = trail(&mut world, 10, |w, k| put(w, from + (k + 1) as f32 * step));
        turn(&mut world, true);
        let on = trail(&mut world, 1, |w, _| put(w, from + 11.0 * step));
        assert!(off.is_empty() && !on.is_empty());
        assert!(on.iter().all(|p| p.x > from + 9.9 * step), "{on:?}");
    }

    /// An emitter on a child entity puts out where that is in the world, its offset turned with the
    /// parent. It was read off its own `Transform`, so a car's smoke rose at the world's origin.
    #[test]
    fn a_child_emitter_puts_out_where_it_is() {
        use gizmo_core::hierarchy::HierarchyExt;
        let mut world = World::new();
        let car = world.spawn_bundle((Transform::new(Vec3::new(50.0, 1.0, 0.0)).with_rotation(
            gizmo_math::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        ),));
        let mut puff = ParticleEmitter::one_shot(1);
        puff.local_offset = Vec3::new(0.0, 0.0, 1.0);
        let pipe = world.spawn_bundle((Transform::new(Vec3::new(0.0, 0.0, 2.0)), puff));
        world.add_child(car, pipe);
        let at = trail(&mut world, 1, |_, _| {});
        // +z is turned into +x.
        assert!(at[0].distance(Vec3::new(53.0, 1.0, 0.0)) < 1.0e-4, "{at:?}");
    }

    /// A particle is born with its emitter's two tints: the one it starts in and the one it ends
    /// in. The second reached nothing — a particle had one tint — so `color_end` did nothing.
    #[test]
    fn an_emitter_s_particles_carry_both_its_tints() {
        let mut emitter = ParticleEmitter::one_shot(3);
        emitter.color_start = gizmo_math::Vec4::new(1.0, 0.0, 0.0, 0.8);
        emitter.color_end = gizmo_math::Vec4::new(0.0, 0.0, 1.0, 0.0);
        let mut out = Vec::new();
        let mut rng = gizmo_math::Rng::with_stream(1, 2);
        emit(&mut emitter, Vec3::ZERO, 1.0 / 60.0, &mut rng, &mut out);
        assert_eq!(out.len(), 3);
        for p in &out {
            assert_eq!(p.color, [1.0, 0.0, 0.0, 0.8]);
            assert_eq!(p.color_end, [0.0, 0.0, 1.0, 0.0]);
        }
        // The record is five `vec4`s, as the shaders read it.
        assert_eq!(std::mem::size_of::<GpuParticle>(), 80);
    }

    /// A fracture's dust reaches the draw through the frame's `ParticleSpawns`, in the batch the
    /// emitters' particles are in — as many particles as its impact asks for, at its impact point —
    /// and a frame without fractures adds nothing. It used to be written into the GPU ring by the
    /// app loop, from the game's side.
    #[cfg(feature = "physics")]
    #[test]
    fn a_fractures_dust_joins_the_frames_spawns() {
        use crate::physics::world::PhysicsWorld;
        let mut world = World::new();
        world.spawn_bundle((Transform::new(Vec3::ZERO), ParticleEmitter::one_shot(7)));
        world.insert_resource(PhysicsWorld::new());
        step_particle_emitters(&mut world, 1.0 / 60.0);
        add_fracture_dust(&mut world);
        let quiet = world
            .get_resource::<ParticleSpawns>()
            .map(|s| (s.batch(), s.particles().len()));
        assert_eq!(
            quiet.map(|q| q.1),
            Some(7),
            "a frame with no fracture added dust"
        );

        world
            .get_resource_mut::<PhysicsWorld>()
            .unwrap()
            .fracture_events
            .push(gizmo_physics_core::FractureEvent {
                entity: gizmo_physics_core::BodyHandle::INVALID,
                impact_point: Vec3::new(1.0, 2.0, 3.0),
                impact_force: 1500.0,
            });
        step_particle_emitters(&mut world, 1.0 / 60.0);
        let batch = world.get_resource::<ParticleSpawns>().map(|s| s.batch());
        add_fracture_dust(&mut world);
        let spawns = world.get_resource::<ParticleSpawns>().unwrap();
        assert_eq!(
            Some(spawns.batch()),
            batch,
            "the dust started a batch of its own"
        );
        // The one-shot is spent; 1500 × 0.1 = 150 particles of dust, all at the impact point.
        assert_eq!(spawns.particles().len(), 150);
        assert!(spawns
            .particles()
            .iter()
            .all(|p| p.position == [1.0, 2.0, 3.0]));
    }

    /// A one-shot emitter puts its whole burst out on its first frame and nothing after; a rate
    /// emitter's burst comes on top of its rate.
    #[test]
    fn a_burst_comes_out_at_once_and_only_once() {
        let mut rng = gizmo_math::Rng::new(1);
        let mut boom = ParticleEmitter::one_shot(250);
        let mut out = Vec::new();
        emit(&mut boom, Vec3::ZERO, 1.0 / 60.0, &mut rng, &mut out);
        assert_eq!(out.len(), 250);
        out.clear();
        emit(&mut boom, Vec3::ZERO, 1.0 / 60.0, &mut rng, &mut out);
        assert!(out.is_empty(), "a one-shot emitter emitted again");

        let mut stream = ParticleEmitter::with_rate(60.0).with_burst(10);
        emit(
            &mut stream,
            Vec3::new(1.0, 2.0, 3.0),
            1.0 / 60.0,
            &mut rng,
            &mut out,
        );
        assert_eq!(
            out.len(),
            11,
            "ten from the burst and one from a frame at 60 a second"
        );
        assert!(out.iter().all(|p| p.position == [1.0, 2.0, 3.0]));
        out.clear();
        stream.burst(5000);
        emit(&mut stream, Vec3::ZERO, 0.0, &mut rng, &mut out);
        assert_eq!(out.len(), MAX_BURST as usize, "a burst is capped");
    }

    /// An emitter's share of the gravity is its particles': smoke that rises, sparks that fall as
    /// they always did.
    #[test]
    fn an_emitters_gravity_scale_is_its_particles() {
        let mut rng = gizmo_math::Rng::new(1);
        let mut out = Vec::new();
        let mut smoke = ParticleEmitter::one_shot(4);
        smoke.gravity_scale = -0.15;
        emit(&mut smoke, Vec3::ZERO, 1.0 / 60.0, &mut rng, &mut out);
        let mut sparks = ParticleEmitter::one_shot(3);
        emit(&mut sparks, Vec3::ZERO, 1.0 / 60.0, &mut rng, &mut out);
        let scales: Vec<f32> = out.iter().map(|p| p.gravity_scale).collect();
        assert_eq!(scales, [-0.15, -0.15, -0.15, -0.15, 1.0, 1.0, 1.0]);
    }
}
