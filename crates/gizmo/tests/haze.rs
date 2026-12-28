//! The sun's light in the air as it is drawn: on a GPU, with no window (`GpuFrames`).
//!
//! ```text
//! cargo test -p gizmo-engine --test haze -- --ignored
//! ```

#![cfg(all(feature = "window", feature = "render", feature = "physics"))]

use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::components::LightRole;
use gizmo::renderer::Sky;
use gizmo::simple::{GpuFrames, SimpleSceneState};

const SIZE: u32 = 256;

fn idle(_: &mut World, _: &mut SimpleSceneState, _: f32, _: &Input) {}

/// Dark air under a grating the sun comes through, marched in `steps`, one ray to `divisor` × `divisor`
/// pixels. `None` (and a note) without a hardware GPU.
fn under_a_grating(steps: f32, divisor: u32) -> Option<Vec<u8>> {
    let built = GpuFrames::new(SIZE, SIZE, move |scene, _state| {
        scene.renderer.sky = Some(Sky::uniform([0.0, 0.0, 0.0]));
        scene.renderer.bloom_intensity = 0.0;
        let renderer = &mut *scene.renderer;
        renderer.enable_volumetric();
        if let Some(air) = renderer.volumetric.as_mut() {
            air.enabled = true;
            air.params.steps = steps;
            air.params.max_distance = 40.0;
            air.params.sun_scatter = 0.02;
            air.set_march_divisor(&renderer.device, &renderer.depth_texture_view, divisor);
        }
        let world = &mut *scene.world;
        for i in 0..12 {
            // (`standard_cube` spans ±1.)
            world.spawn_bundle((
                Transform::new(Vec3::new(0.0, 6.0, i as f32 * 2.5))
                    .with_scale(Vec3::new(20.0, 0.1, 0.7)),
                GlobalTransform::default(),
                MeshSource("standard_cube".into()),
                MaterialDesc::new().with_pbr(Vec4::new(0.02, 0.02, 0.02, 1.0), 0.9, 0.0),
                MeshRenderer::new(),
            ));
        }
        world.spawn_bundle((
            Transform::new(Vec3::ZERO)
                .with_rotation(Quat::from_rotation_arc(Vec3::NEG_Z, Vec3::NEG_Y)),
            GlobalTransform::default(),
            DirectionalLight::new(Vec3::ONE, 4.0, LightRole::Sun),
        ));
        world.spawn_bundle(CameraBundle {
            position: Vec3::new(0.0, 1.0, -4.0),
            yaw: std::f32::consts::FRAC_PI_2,
            pitch: 0.0,
            primary: true,
            ..Default::default()
        });
    });
    let mut run = match built {
        Ok(run) => run,
        Err(e) => {
            eprintln!("skipping: no usable GPU adapter ({e})");
            return None;
        }
    };
    for _ in 0..40 {
        run.frame(1.0 / 60.0, idle);
    }
    Some(run.capture().to_vec())
}

/// **The air has next to no grain**, few as its samples are: eight to a ray, a ray to three by three
/// pixels, against sixty-four to a ray and a ray to every pixel, by the root of the mean square over the
/// air under the grating. With a random number a ray for where its samples stand, the same in every frame,
/// it was 6.0 steps of 255; now 3.1.
#[test]
#[ignore = "needs a GPU"]
fn few_samples_leave_the_air_no_grain() {
    let (Some(fine), Some(few)) = (under_a_grating(64.0, 1), under_a_grating(8.0, 3)) else {
        return;
    };
    let lit = fine.iter().map(|v| f64::from(*v)).sum::<f64>() / fine.len() as f64;
    let square = |(a, b): (&u8, &u8)| (f64::from(*a) - f64::from(*b)).powi(2);
    let off = (fine.iter().zip(&few).map(square).sum::<f64>() / fine.len() as f64).sqrt();
    assert!(lit > 20.0, "the setup: the sun lights the air ({lit:.1})");
    assert!(off < 4.5, "few samples show: {off:.2} steps of 255");
}
