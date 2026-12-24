//! Planar reflections, drawn on a GPU through the game's own frame.
//!
//!     cargo test -p gizmo-engine --test planar -- --ignored
//!
//! Not on the forward-only path: what is measured here is a capture leaving the volumetric light
//! out, and that path has none to leave out — the two glasses are the same picture there.
#![cfg(not(gizmo_forward_only))]

use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::components::{LightRole, PlanarReflection};
use gizmo::renderer::Fog;
use gizmo::simple::{GpuFrames, SimpleSceneState};

const SIZE: u32 = 192;

fn idle(_: &mut World, _: &mut SimpleSceneState, _: f32, _: &Input) {}

/// A looking-glass floor in thick, sunlit air, a red block standing over it, seen from a little
/// above: how many pixels of the lower half of the frame (the glass) are the block's red, and how
/// bright the rest of the glass is, 0–1.
fn glass(mirror: PlanarReflection) -> Option<(usize, f32)> {
    let built = GpuFrames::new(SIZE, SIZE, move |scene, _state| {
        scene.renderer.fog = Some(Fog::new([0.8, 0.8, 0.8], 0.06));
        let world = &mut *scene.world;
        // (`standard_cube` spans ±1: the glass is its top face.)
        world.spawn_bundle((
            Transform::new(Vec3::new(4.0, -0.05, 0.0)).with_scale(Vec3::new(12.0, 0.05, 12.0)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            MaterialDesc::new().with_unlit(Vec4::new(0.0, 0.0, 0.0, 1.0)),
            MeshRenderer::new(),
            mirror.facing(Vec3::Y, 1.0),
        ));
        world.spawn_bundle((
            Transform::new(Vec3::new(5.0, 1.6, 0.0)).with_scale(Vec3::splat(0.6)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            MaterialDesc::new().with_unlit(Vec4::new(1.0, 0.0, 0.0, 1.0)),
            MeshRenderer::new(),
        ));
        world.spawn_bundle((
            Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(
                Vec3::NEG_Z,
                Vec3::new(-0.6, -0.7, 0.3).normalize(),
            )),
            GlobalTransform::default(),
            DirectionalLight::new(Vec3::ONE, 4.0, LightRole::Sun),
        ));
        let camera = world.spawn_bundle(CameraBundle {
            position: Vec3::new(-3.0, 2.2, 0.0),
            yaw: 0.0,
            pitch: -0.3,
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
    for _ in 0..4 {
        run.frame(0.0, idle);
    }
    let frame = run.capture();
    let pixels = frame.as_chunks::<4>().0;
    if let Ok(dir) = std::env::var("PLANAR_DUMP") {
        let mut bytes = format!("P6 {SIZE} {SIZE} 255\n").into_bytes();
        bytes.extend(pixels.iter().flat_map(|p| [p[0], p[1], p[2]]));
        let _ = std::fs::write(format!("{dir}/glass-{}.ppm", u8::from(mirror.plain)), bytes);
    }
    // (The block's own picture ends two fifths of the way down; its reflection is washed by the air.)
    let lower = &pixels[pixels.len() * 9 / 20..];
    let red = |p: &&[u8; 4]| i32::from(p[0]) - i32::from(p[1]) > 40;
    let block = lower.iter().filter(red).count();
    let (sum, n) = lower
        .iter()
        .filter(|p| !red(p))
        .fold((0.0f32, 0usize), |(s, n), p| {
            (
                s + (f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2])) / 765.0,
                n + 1,
            )
        });
    Some((block, sum / n.max(1) as f32))
}

/// **A plain capture reflects what stands before the glass and leaves the air's light out.** The
/// block shows in both glasses, as large; the whole capture has the volumetric light in it (the
/// glass is bright with the sunlit air it mirrors) and the plain one has not.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_plain_capture_reflects_the_scene_without_the_air_s_light() {
    let (Some(whole), Some(plain)) = (
        glass(PlanarReflection::new()),
        glass(PlanarReflection::new().plain()),
    ) else {
        return;
    };
    assert!(
        whole.0 > 40 && plain.0 * 10 > whole.0 * 7 && plain.0 * 7 < whole.0 * 10,
        "the block is {} pixels in the whole glass, {} in the plain one",
        whole.0,
        plain.0
    );
    assert!(
        whole.1 > plain.1 + 0.08,
        "the glass is {} with the air's light in it and {} without",
        whole.1,
        plain.1
    );
}
