//! A room the sky does not light (`Renderer::set_interiors`), on a GPU, with no window (`GpuFrames`).
//!
//! Found writing `karayel` (2026-12-26): a freighter's cabins, doors shut, were as bright as her deck,
//! because the lighting pass gives every surface the sky's light whatever stands in between.
//!
//! ```text
//! cargo test -p gizmo-engine --test interior -- --ignored
//! ```
#![cfg(all(feature = "window", feature = "render", feature = "physics"))]
#![cfg(not(gizmo_forward_only))]

use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::interior::Interior;
use gizmo::renderer::{Fog, Sky};
use gizmo::simple::{GpuFrames, SimpleSceneState};

const SIZE: u32 = 128;

fn idle(_: &mut World, _: &mut SimpleSceneState, _: f32, _: &Input) {}

/// A white floor from straight above under an even sky, no sun, with `rooms` on it: the frame's
/// green. `None` (and a note) without a hardware GPU.
fn floor(rooms: Vec<Interior>, roughness: f32) -> Option<Vec<u8>> {
    let built = GpuFrames::new(SIZE, SIZE, move |scene, _state| {
        scene.renderer.sky = Some(Sky::uniform([0.4, 0.4, 0.4]));
        scene.renderer.fog = Some(Fog::new([0.0, 0.0, 0.0], 0.0));
        scene.renderer.volumetric = None;
        scene.renderer.set_interiors(&rooms);
        let world = &mut *scene.world;
        world.spawn_bundle((
            Transform::new(Vec3::new(0.0, -1.0, 0.0)).with_scale(Vec3::new(40.0, 1.0, 40.0)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            MaterialDesc::new().with_pbr(Vec4::new(0.8, 0.8, 0.8, 1.0), roughness, 0.0),
            MeshRenderer::new(),
        ));
        world.spawn_bundle(CameraBundle {
            position: Vec3::new(0.0, 20.0, 0.0),
            yaw: -std::f32::consts::FRAC_PI_2,
            pitch: -1.57,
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
    for _ in 0..12 {
        run.frame(1.0 / 60.0, idle);
    }
    let shot = run.capture();
    Some(shot.as_chunks::<4>().0.iter().map(|p| p[1]).collect())
}

/// The pixel at a fraction of the frame, across and down.
fn at(frame: &[u8], x: f32, y: f32) -> u8 {
    let of = |f: f32| (f * SIZE as f32) as usize;
    frame[of(y) * SIZE as usize + of(x)]
}

fn room(turn: Quat, ambient: f32) -> Interior {
    Interior::new(
        Vec3::ZERO,
        turn,
        Vec3::new(4.0, 2.0, 4.0),
        Vec3::splat(ambient),
    )
}

/// Inside the room the sky's light is gone, outside it is what it was; a room's own ambient lights it.
#[test]
#[ignore = "needs a GPU"]
fn the_sky_does_not_light_a_room() {
    for roughness in [0.9, 0.15] {
        let Some(open) = floor(vec![], roughness) else {
            return;
        };
        let dark = floor(vec![room(Quat::IDENTITY, 0.0)], roughness).expect("a second run");
        let lit = floor(vec![room(Quat::IDENTITY, 0.1)], roughness).expect("a third run");
        assert!(at(&open, 0.5, 0.5) > 100, "the open floor is dark");
        assert!(
            at(&dark, 0.5, 0.5) < 6,
            "the sky reaches into the room: {}",
            at(&dark, 0.5, 0.5)
        );
        let own = at(&lit, 0.5, 0.5);
        assert!(own > 20 && own < at(&open, 0.5, 0.5), "its ambient: {own}");
        for (x, y) in [(0.05, 0.5), (0.95, 0.5), (0.5, 0.05), (0.5, 0.95)] {
            assert_eq!(at(&dark, x, y), at(&open, x, y), "outside, at {x}, {y}");
        }
    }
}

/// The box turns with its pose: turned an eighth, its corner reaches where its side did not, and its
/// old corner is outside.
#[test]
#[ignore = "needs a GPU"]
fn a_room_turns_with_what_carries_it() {
    let turn = Quat::from_rotation_y(std::f32::consts::FRAC_PI_4);
    let Some(straight) = floor(vec![room(Quat::IDENTITY, 0.0)], 0.9) else {
        return;
    };
    let turned = floor(vec![room(turn, 0.0)], 0.9).expect("a second run");
    let dark = |f: &[u8]| f.iter().filter(|g| **g < 40).count() as f32;
    let middle = SIZE as usize / 2;
    let row = |f: &[u8]| {
        f[middle * SIZE as usize..(middle + 1) * SIZE as usize]
            .iter()
            .filter(|g| **g < 40)
            .count() as f32
    };
    let (area, across) = (
        dark(&turned) / dark(&straight),
        row(&turned) / row(&straight),
    );
    assert!((area - 1.0).abs() < 0.08, "the same room: {area}");
    assert!(
        (across - 1.414).abs() < 0.12,
        "its diagonal across: {across}"
    );
}
