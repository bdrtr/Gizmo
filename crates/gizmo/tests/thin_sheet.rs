//! A thin sheet with the sun behind it — a sail, a leaf, a lampshade — on a GPU, with no window
//! (`GpuFrames`).
//!
//! Found writing `karayel` (2026-12-24), whose sails were a flat grey seen from down-sun at sunset:
//! `Material::subsurface` scattered light through a surface in one skin red whatever the surface
//! was, and through a sheet not at all — the light that came through was weighed by the shadow of
//! the near side, which is the sheet's own.
//!
//! ```text
//! cargo test -p gizmo-engine --test thin_sheet -- --ignored
//! ```
#![cfg(all(feature = "window", feature = "render", feature = "physics"))]

use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::components::{LightRole, MeshData};
use gizmo::renderer::gpu_types::Vertex;
use gizmo::renderer::{Fog, Sky};
use gizmo::simple::{GpuFrames, SimpleSceneState};

const SIZE: u32 = 256;
/// The scene's scale: the size of a sail seen from a ship's length away, which puts it in the
/// cascades it is in in a game. (At a third of this the sheet lay in the nearest cascade, whose
/// texels are fine enough for the bias to hide what these tests pin.)
const K: f32 = 3.0;

fn idle(_: &mut World, _: &mut SimpleSceneState, _: f32, _: &Input) {}

/// What stands at the origin between the camera (on −X) and the sun (on +X).
#[derive(Clone, Copy)]
enum Body {
    /// One double-sided quad, eighteen metres square, across the line from the camera to the sun; its
    /// front is toward the sun or toward the camera. (The sun's shadow map holds a sheet whose
    /// front it sees: only that one has a shadow of its own to be wrongly under.)
    Sheet { front_to_sun: bool },
    /// A cube as wide and high, six metres through.
    Block,
}

/// Where the sun stands: behind the body on the camera's line of sight, where the glow toward a
/// light shows through anything `subsurface`; and well off that line, where only what a sheet
/// spreads of the light on its far side does — and where the sun meets the sheet at a slant, as it
/// meets most of a sail.
const BEHIND: Vec3 = Vec3::new(1.0, 0.25, 0.0);
/// The lamp's intensity: about the sun's light on the sheet, from where it hangs.
const LAMP: f32 = 2400.0;
const ASLANT: Vec3 = Vec3::new(0.55, 0.25, 0.8);

/// What lights the body from behind: the sun toward a direction, or a lamp that casts shadows, that
/// way and twelve metres (× the scale) off.
#[derive(Clone, Copy)]
enum Light {
    Sun(Vec3),
    Lamp(Vec3),
}

/// The frame as `(r, g, b)` rows, or `None` (and a note) without a hardware GPU: `body` in `albedo`
/// with `subsurface`, `light` behind it, and — with `post` — a post between it and the light.
fn backlit(
    body: Body,
    albedo: Vec3,
    subsurface: f32,
    post: bool,
    light: Light,
) -> Option<Vec<[u8; 3]>> {
    let built = GpuFrames::new(SIZE, SIZE, move |scene, _state| {
        scene.renderer.sky = Some(Sky::uniform([0.04, 0.04, 0.04]));
        // No air between the camera and the sheet to glow with the sun.
        scene.renderer.fog = Some(Fog::new([0.0, 0.0, 0.0], 0.0));
        scene.renderer.volumetric = None;
        let world = &mut *scene.world;
        let material = MaterialDesc::new()
            .with_pbr(albedo.extend(1.0), 0.9, 0.0)
            .with_subsurface(subsurface)
            .with_double_sided(true);
        match body {
            Body::Sheet { front_to_sun } => {
                // In the YZ plane; counter-clockwise seen from the side its normal is on.
                let toward = if front_to_sun { 1.0 } else { -1.0 };
                let corner = |y: f32, z: f32| Vertex {
                    position: [0.0, y * K, z * K],
                    normal: [toward, 0.0, 0.0],
                    tex_coords: [z / 6.0 + 0.5, y / 6.0 + 0.5],
                    ..Vertex::default()
                };
                let (a, b, c, d) = (
                    corner(-3.0, -3.0),
                    corner(-3.0, 3.0),
                    corner(3.0, 3.0),
                    corner(3.0, -3.0),
                );
                let triangles = if front_to_sun {
                    vec![a, c, b, a, d, c]
                } else {
                    vec![a, b, c, a, c, d]
                };
                world.spawn_bundle((
                    Transform::new(Vec3::ZERO),
                    GlobalTransform::default(),
                    MeshData::new(triangles),
                    material,
                    MeshRenderer::new(),
                ));
            }
            Body::Block => {
                world.spawn_bundle((
                    // (`standard_cube` spans ±1.)
                    Transform::new(Vec3::ZERO).with_scale(Vec3::new(1.0, 3.0, 3.0) * K),
                    GlobalTransform::default(),
                    MeshSource("standard_cube".into()),
                    material,
                    MeshRenderer::new(),
                ));
            }
        }
        let (Light::Sun(to_light) | Light::Lamp(to_light)) = light;
        let to_sun = to_light.normalize();
        if post {
            // On the line from the sheet's middle to the sun: its shadow falls on the far side as a
            // band up the middle.
            world.spawn_bundle((
                Transform::new(to_sun * (2.5 * K / to_sun.x))
                    .with_scale(Vec3::new(0.3, 2.2, 0.3) * K),
                GlobalTransform::default(),
                MeshSource("standard_cube".into()),
                MaterialDesc::new().with_pbr(Vec4::new(0.5, 0.5, 0.5, 1.0), 0.8, 0.0),
                MeshRenderer::new(),
            ));
        }
        match light {
            Light::Sun(_) => {
                world.spawn_bundle((
                    Transform::new(Vec3::ZERO)
                        .with_rotation(Quat::from_rotation_arc(Vec3::NEG_Z, -to_sun)),
                    GlobalTransform::default(),
                    // (Dim, so that what comes through is not clipped to white.)
                    DirectionalLight::new(Vec3::ONE, 1.0, LightRole::Sun),
                ));
            }
            Light::Lamp(_) => {
                world.spawn_bundle((
                    Transform::new(to_sun * (12.0 * K)),
                    GlobalTransform::default(),
                    PointLight::new(Vec3::ONE, LAMP, 40.0 * K).with_shadows(),
                ));
            }
        }
        let id = world.spawn_bundle(CameraBundle {
            position: Vec3::new(-10.0, 0.0, 0.0) * K,
            yaw: 0.0,
            pitch: 0.0,
            primary: true,
            ..Default::default()
        });
        if let Some(mut c) = world.query_mut::<&mut Camera>().get_mut(id) {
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
    let frame: Vec<[u8; 3]> = run
        .capture()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| [p[0], p[1], p[2]])
        .collect();
    // `SHEET_DUMP=<folder>` keeps each frame as a PPM, to look at when an assertion fails.
    if let Ok(dir) = std::env::var("SHEET_DUMP") {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = std::thread::current().name().unwrap_or("frame").to_string();
        let mut bytes = format!("P6 {SIZE} {SIZE} 255\n").into_bytes();
        bytes.extend(frame.iter().flatten());
        let _ = std::fs::write(format!("{dir}/{name}-{n}.ppm"), bytes);
    }
    Some(frame)
}

/// The mean colour, 0 … 1, of the part of the frame from `x.0` to `x.1` across and `y.0` to `y.1`
/// down, as fractions of it.
fn mean(frame: &[[u8; 3]], x: (f32, f32), y: (f32, f32)) -> [f32; 3] {
    let at = |f: f32| ((f * SIZE as f32) as usize).min(SIZE as usize - 1);
    let (mut sum, mut n) = ([0.0f32; 3], 0.0f32);
    for row in at(y.0)..=at(y.1) {
        for col in at(x.0)..=at(x.1) {
            let p = frame[row * SIZE as usize + col];
            for (s, c) in sum.iter_mut().zip(p) {
                *s += f32::from(c) / 255.0;
            }
            n += 1.0;
        }
    }
    sum.map(|s| s / n)
}

fn brightness(c: [f32; 3]) -> f32 {
    (c[0] + c[1] + c[2]) / 3.0
}

/// Beside the post's shadow, and in it: both on the body's near face, at the camera's height.
const BESIDE: ((f32, f32), (f32, f32)) = ((0.30, 0.38), (0.46, 0.58));
const BEHIND_THE_POST: ((f32, f32), (f32, f32)) = ((0.492, 0.508), (0.46, 0.58));

/// A sheet with the sun behind it glows on the side turned from the sun, in its own colour; an
/// opaque sheet there has the sky's light alone. Whichever of its sides is the front, and whether
/// the sun is behind it on the line of sight or well off it.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_sheet_lets_the_sun_through_in_its_own_colour() {
    let green = Vec3::new(0.2, 0.7, 0.2);
    for (front_to_sun, to_sun) in [
        (false, BEHIND),
        (true, BEHIND),
        (false, ASLANT),
        (true, ASLANT),
    ] {
        let sheet = Body::Sheet { front_to_sun };
        let (Some(lit), Some(opaque)) = (
            backlit(sheet, green, 0.8, false, Light::Sun(to_sun)),
            backlit(sheet, green, 0.0, false, Light::Sun(to_sun)),
        ) else {
            return;
        };
        let (through, dark) = (
            mean(&lit, BESIDE.0, BESIDE.1),
            mean(&opaque, BESIDE.0, BESIDE.1),
        );
        assert!(
            brightness(through) > 2.0 * brightness(dark),
            "front to the sun {front_to_sun}, the sun toward {to_sun}: the sheet's unlit side is \
             {through:?} with the sun coming through, {dark:?} opaque"
        );
        assert!(
            through[1] > 2.0 * through[0] && through[1] > 2.0 * through[2],
            "front to the sun {front_to_sun}, the sun toward {to_sun}: what comes through a green \
             sheet is green: {through:?}"
        );
    }
}

/// What stands between the sheet and the sun casts its shadow on the light that comes through; the
/// sheet's own shadow does not.
#[test]
#[ignore = "requires a GPU adapter"]
fn what_is_behind_a_sheet_shadows_the_light_through_it() {
    let cream = Vec3::new(0.8, 0.74, 0.6);
    for (front_to_sun, to_sun) in [
        (false, BEHIND),
        (true, BEHIND),
        (false, ASLANT),
        (true, ASLANT),
    ] {
        let sheet = Body::Sheet { front_to_sun };
        let (Some(frame), Some(opaque)) = (
            backlit(sheet, cream, 0.8, true, Light::Sun(to_sun)),
            backlit(sheet, cream, 0.0, true, Light::Sun(to_sun)),
        ) else {
            return;
        };
        let band = brightness(mean(&frame, BEHIND_THE_POST.0, BEHIND_THE_POST.1));
        let beside = brightness(mean(&frame, BESIDE.0, BESIDE.1));
        let dark = brightness(mean(&opaque, BESIDE.0, BESIDE.1));
        assert!(
            beside > 2.0 * dark && band < 0.6 * beside,
            "front to the sun {front_to_sun}, the sun toward {to_sun}: behind the post the sheet \
             is {band}, beside it {beside}; opaque it is {dark}"
        );
    }
}

/// A thick body's far side is inside it: no sun comes through to the side turned from the sun.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_thick_body_stays_dark_on_its_far_side() {
    let cream = Vec3::new(0.8, 0.74, 0.6);
    for to_sun in [BEHIND, ASLANT] {
        let (Some(with), Some(without)) = (
            backlit(Body::Block, cream, 0.8, false, Light::Sun(to_sun)),
            backlit(Body::Block, cream, 0.0, false, Light::Sun(to_sun)),
        ) else {
            return;
        };
        let (with, without) = (
            brightness(mean(&with, BESIDE.0, BESIDE.1)),
            brightness(mean(&without, BESIDE.0, BESIDE.1)),
        );
        // (Subsurface lifts the sky's light on it by up to 0.45 × the subsurface.)
        assert!(
            with < 1.5 * without + 0.01,
            "the sun toward {to_sun}: a block's unlit face is {with} with subsurface, {without} \
             without"
        );
    }
}

/// A lamp behind a sheet shows through it as the sun does: in the sheet's colour, and with the
/// shadow of what stands between the two.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_lamp_behind_a_sheet_shows_through_it() {
    let green = Vec3::new(0.2, 0.7, 0.2);
    for (front_to_lamp, to_lamp) in [
        (false, BEHIND),
        (true, BEHIND),
        (false, ASLANT),
        (true, ASLANT),
    ] {
        let sheet = Body::Sheet {
            front_to_sun: front_to_lamp,
        };
        let lamp = Light::Lamp(to_lamp);
        let (Some(lit), Some(opaque), Some(shaded)) = (
            backlit(sheet, green, 0.8, false, lamp),
            backlit(sheet, green, 0.0, false, lamp),
            backlit(sheet, green, 0.8, true, lamp),
        ) else {
            return;
        };
        let (through, dark) = (
            mean(&lit, BESIDE.0, BESIDE.1),
            mean(&opaque, BESIDE.0, BESIDE.1),
        );
        assert!(
            brightness(through) > 2.0 * brightness(dark)
                && through[1] > 2.0 * through[0]
                && through[1] > 2.0 * through[2],
            "front to the lamp {front_to_lamp}, the lamp toward {to_lamp}: the sheet's unlit side \
             is {through:?} with the lamp showing through, {dark:?} opaque"
        );
        let band = brightness(mean(&shaded, BEHIND_THE_POST.0, BEHIND_THE_POST.1));
        let beside = brightness(mean(&shaded, BESIDE.0, BESIDE.1));
        assert!(
            band < 0.6 * beside,
            "front to the lamp {front_to_lamp}, the lamp toward {to_lamp}: behind the post the \
             sheet is {band}, beside it {beside}"
        );
    }
}
