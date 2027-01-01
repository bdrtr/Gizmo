//! A scene a long way from the world's origin, on a GPU, with no window (`GpuFrames`).
//!
//! Found writing `karayel` (2026-12-26): aboard a ship a kilometre out, a door's frame three
//! millimetres proud of the wall behind it flickered through it. A vertex was projected from its
//! world position by one matrix, whose rounding at that distance is centimetres of depth.
//!
//! ```text
//! cargo test -p gizmo-engine --test far -- --ignored
//! ```
#![cfg(all(feature = "window", feature = "render", feature = "physics"))]

use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::{Fog, Sky};
use gizmo::simple::{GpuFrames, SimpleSceneState};

const SIZE: u32 = 256;

fn idle(_: &mut World, _: &mut SimpleSceneState, _: f32, _: &Input) {}

/// How many of the frame's middle pixels are the black wall's, over a dozen views of a white plate
/// three millimetres in front of it, `out` metres from the origin. `None` without a hardware GPU.
fn showing_through(out: f32) -> Option<usize> {
    let mut seen = 0;
    for k in 0..12 {
        let turn = 0.3 + 0.017 * k as f32;
        let at = Vec3::new(out, 3.0, 0.63 * out);
        let built = GpuFrames::new(SIZE, SIZE, move |scene, _state| {
            scene.renderer.sky = Some(Sky::uniform([0.8, 0.8, 0.8]));
            scene.renderer.fog = Some(Fog::new([0.0, 0.0, 0.0], 0.0));
            scene.renderer.volumetric = None;
            let world = &mut *scene.world;
            // (`standard_cube` spans ±1: each box's face is `x` metres before `at`.)
            for (x, tint, size) in [(0.0, 0.0, 9.0), (0.003, 1.0, 8.0)] {
                world.spawn_bundle((
                    Transform::new(at + Vec3::X * (0.5 - x)).with_scale(Vec3::new(0.5, size, size)),
                    GlobalTransform::default(),
                    MeshSource("standard_cube".into()),
                    MaterialDesc::new().with_pbr(Vec4::new(tint, tint, tint, 1.0), 1.0, 0.0),
                    MeshRenderer::new(),
                ));
            }
            world.spawn_bundle(CameraBundle {
                position: at - Vec3::new(7.0 * turn.cos(), 0.0, 7.0 * turn.sin()),
                yaw: turn,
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
        for _ in 0..4 {
            run.frame(1.0 / 60.0, idle);
        }
        let shot = run.capture();
        let (lo, hi) = (SIZE as usize / 4, 3 * SIZE as usize / 4);
        let green = |x: usize, y: usize| shot[(y * SIZE as usize + x) * 4 + 1];
        assert!(green(SIZE as usize / 2, SIZE as usize / 2) > 20 || out > 0.0);
        seen += (lo..hi)
            .flat_map(|y| (lo..hi).map(move |x| (x, y)))
            .filter(|&(x, y)| green(x, y) < 90)
            .count();
    }
    Some(seen)
}

/// A plate three millimetres before a wall hides it, at the origin and kilometres from it.
#[test]
#[ignore = "needs a GPU"]
fn a_wall_does_not_show_through_a_plate_far_from_the_origin() {
    for out in [0.0, 1000.0, 4000.0] {
        let Some(seen) = showing_through(out) else {
            return;
        };
        assert_eq!(seen, 0, "the wall's pixels, {out} m out");
    }
}
