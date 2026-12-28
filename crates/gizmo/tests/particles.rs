//! Particles, drawn on a GPU through the game's own frame: what an emitter asks for is what is seen.
//!
//!     cargo test -p gizmo-engine --test particles -- --ignored
#![cfg(all(feature = "window", feature = "render", feature = "physics"))]

use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::components::ParticleEmitter;
use gizmo::simple::{GpuFrames, SimpleSceneState};

const SIZE: u32 = 128;

fn idle(_: &mut World, _: &mut SimpleSceneState, _: f32, _: &Input) {}

/// The mean colour of the frame's middle, 0–1, `age` seconds after one still particle two metres
/// across was born four metres in front of the camera, living four seconds, going from `from` to
/// `to`.
fn particle_at(age: f32, from: Vec4, to: Vec4) -> Option<[f32; 3]> {
    let built = GpuFrames::new(SIZE, SIZE, move |scene, _state| {
        if let Some(particles) = scene.renderer.gpu_particles.as_mut() {
            particles.gravity = 0.0;
        }
        let world = &mut *scene.world;
        let mut emitter = ParticleEmitter::one_shot(1);
        emitter.initial_velocity = Vec3::ZERO;
        emitter.velocity_randomness = 0.0;
        emitter.lifespan = 4.0;
        emitter.lifespan_randomness = 0.0;
        emitter.size_start = 2.0;
        emitter.size_end = 2.0;
        emitter.color_start = from;
        emitter.color_end = to;
        world.spawn_bundle((
            Transform::new(Vec3::new(4.0, 0.0, 0.0)),
            GlobalTransform::default(),
            emitter,
        ));
        let camera = world.spawn_bundle(CameraBundle {
            position: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            primary: true,
            ..Default::default()
        });
        if let Some(mut c) = world.query_mut::<&mut Camera>().get_mut(camera) {
            c.clear_color = Some(Vec3::ZERO);
        }
    });
    let mut run = match built {
        Ok(run) => run,
        Err(e) => {
            eprintln!("skipping: no usable GPU adapter ({e})");
            return None;
        }
    };
    // The frame it is born in, then its age in thirtieths of a second (the simulation does not take
    // a long frame whole).
    run.frame(0.0, idle);
    let steps = (age * 30.0).round() as usize;
    for _ in 0..steps {
        run.frame(age / steps as f32, idle);
    }
    let frame = run.capture();
    let pixels = frame.as_chunks::<4>().0;
    let (lo, hi) = (SIZE as usize * 7 / 16, SIZE as usize * 9 / 16);
    let mut sum = [0.0f32; 3];
    for y in lo..hi {
        for x in lo..hi {
            let p = pixels[y * SIZE as usize + x];
            for (s, c) in sum.iter_mut().zip(p) {
                *s += f32::from(c) / 255.0;
            }
        }
    }
    let n = ((hi - lo) * (hi - lo)) as f32;
    Some(sum.map(|s| s / n))
}

/// A particle goes from the tint it is born in to the tint it ends in: red at first, blue at last,
/// and a particle that ends at zero alpha has thinned by the middle of its life. It kept the first
/// tint all its life and went in the last fifth of it, whatever `ParticleEmitter::color_end` said.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_particle_goes_from_its_first_tint_to_its_last() {
    let (red, blue) = (Vec4::new(1.0, 0.0, 0.0, 1.0), Vec4::new(0.0, 0.0, 1.0, 1.0));
    let (Some(young), Some(old)) = (particle_at(0.8, red, blue), particle_at(3.0, red, blue))
    else {
        return;
    };
    assert!(
        young[0] > young[2] + 0.2,
        "a fifth of the way through its life it is {young:?}, not mostly red"
    );
    assert!(
        old[2] > old[0] + 0.2,
        "three quarters of the way through it is {old:?}, not mostly blue"
    );
    let white = Vec4::ONE;
    let (Some(held), Some(thinned)) = (
        particle_at(2.0, white, white),
        particle_at(2.0, white, Vec4::new(1.0, 1.0, 1.0, 0.0)),
    ) else {
        return;
    };
    assert!(
        held[1] > 0.5 && thinned[1] < 0.9 * held[1] && thinned[1] > 0.4 * held[1],
        "halfway through its life a particle that holds its tint is {held:?}, one that ends \
         clear {thinned:?}"
    );
}
