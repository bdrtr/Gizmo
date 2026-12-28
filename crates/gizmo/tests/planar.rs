//! Planar reflections, drawn on a GPU through the game's own frame.
//!
//!     cargo test -p gizmo-engine --test planar -- --ignored
//!
//! Not on the forward-only path: what is measured here is a capture leaving the volumetric light
//! out, and that path has none to leave out — the two glasses are the same picture there.
#![cfg(all(feature = "window", feature = "render", feature = "physics"))]
#![cfg(not(gizmo_forward_only))]

use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::components::{DrawDistance, LightRole, PlanarReflection};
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

/// A looking-glass floor, a white wall standing over it in the sun, and between the sun and the wall
/// a slab out of sight that casts its shadow on it: how bright the wall is seen directly (the
/// upper part of the frame) and in the glass (the lower), 0–1.
fn shaded_wall(mirror: PlanarReflection) -> Option<(f32, f32)> {
    // (The sun shines on the face of the wall the camera sees.)
    let towards_sun = -Vec3::new(0.6, -0.7, 0.3).normalize();
    let built = GpuFrames::new(SIZE, SIZE, move |scene, _state| {
        let world = &mut *scene.world;
        world.spawn_bundle((
            Transform::new(Vec3::new(4.0, -0.05, 0.0)).with_scale(Vec3::new(12.0, 0.05, 12.0)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            MaterialDesc::new().with_unlit(Vec4::new(0.0, 0.0, 0.0, 1.0)),
            MeshRenderer::new(),
            mirror.facing(Vec3::Y, 1.0),
        ));
        let wall = Vec3::new(5.0, 1.4, 0.0);
        world.spawn_bundle((
            Transform::new(wall).with_scale(Vec3::new(0.2, 1.2, 2.5)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            MaterialDesc::new().with_pbr(Vec4::new(0.9, 0.9, 0.9, 1.0), 0.9, 0.0),
            MeshRenderer::new(),
        ));
        // (Above what the camera sees, and above what the glass shows.)
        world.spawn_bundle((
            Transform::new(wall + towards_sun * 5.0).with_scale(Vec3::new(4.0, 0.1, 4.0)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            MaterialDesc::new().with_pbr(Vec4::new(0.5, 0.5, 0.5, 1.0), 0.9, 0.0),
            MeshRenderer::new(),
        ));
        world.spawn_bundle((
            Transform::new(Vec3::ZERO)
                .with_rotation(Quat::from_rotation_arc(Vec3::NEG_Z, -towards_sun)),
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
        let name = format!("{dir}/wall-{}.ppm", u8::from(mirror.shadowless));
        let _ = std::fs::write(name, bytes);
    }
    // The middle of the wall as the frame shows it, and of its picture in the glass.
    let mean = |columns: std::ops::Range<usize>, rows: std::ops::Range<usize>| {
        let mut sum = 0.0;
        for y in rows.clone() {
            for x in columns.clone() {
                let p = pixels[y * SIZE as usize + x];
                sum += (f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2])) / 765.0;
            }
        }
        sum / (columns.len() * rows.len()) as f32
    };
    Some((mean(60..130, 45..80), mean(60..130, 102..130)))
}

/// **A shadowless capture reflects what stands in a shadow as lit, and costs no shadow pass.** A
/// wall in a shadow is as dark in the whole glass as it is seen directly; in the shadowless glass
/// it is the sunlit wall, while the wall itself — the frame's own view — stays in its shadow.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_shadowless_capture_reflects_a_shaded_wall_as_lit() {
    let (Some(whole), Some(shadowless)) = (
        shaded_wall(PlanarReflection::new()),
        shaded_wall(PlanarReflection::new().without_shadows()),
    ) else {
        return;
    };
    assert!(
        (whole.0 - shadowless.0).abs() < 0.03,
        "the wall itself is {} with a whole glass under it and {} with a shadowless one",
        whole.0,
        shadowless.0
    );
    assert!(
        shadowless.1 > whole.1 * 1.5 + 0.1,
        "the wall in the glass is {} with its shadow and {} in the shadowless capture",
        whole.1,
        shadowless.1
    );
}

/// A looking-glass floor and over it, in one place eight metres off, a red block drawn within twelve
/// metres and a green one drawn beyond them: how many pixels are (red, green) in the upper part of
/// the frame, where the block itself is, and in the lower, where the glass has it.
fn two_details(mirror: PlanarReflection) -> Option<[(usize, usize); 2]> {
    let built = GpuFrames::new(SIZE, SIZE, move |scene, _state| {
        let world = &mut *scene.world;
        world.spawn_bundle((
            Transform::new(Vec3::new(4.0, -0.05, 0.0)).with_scale(Vec3::new(12.0, 0.05, 12.0)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            MaterialDesc::new().with_unlit(Vec4::new(0.0, 0.0, 0.0, 1.0)),
            MeshRenderer::new(),
            mirror.facing(Vec3::Y, 1.0),
        ));
        for (colour, range) in [
            (Vec4::new(1.0, 0.0, 0.0, 1.0), DrawDistance::within(12.0)),
            (Vec4::new(0.0, 1.0, 0.0, 1.0), DrawDistance::beyond(12.0)),
        ] {
            let block = world.spawn_bundle((
                Transform::new(Vec3::new(5.0, 1.6, 0.0)).with_scale(Vec3::splat(0.6)),
                GlobalTransform::default(),
                MeshSource("standard_cube".into()),
                MaterialDesc::new().with_unlit(colour),
                MeshRenderer::new(),
            ));
            world.add_component(block, range);
        }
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
    let (upper, lower) = pixels.split_at(pixels.len() * 9 / 20);
    let count = |part: &[[u8; 4]]| {
        let more = |a: u8, b: u8| i32::from(a) - i32::from(b) > 60;
        (
            part.iter().filter(|p| more(p[0], p[1])).count(),
            part.iter().filter(|p| more(p[1], p[0])).count(),
        )
    };
    Some([count(upper), count(lower)])
}

/// **A mirror of less detail reflects the plain stand-in while the frame has the model.** Whole, the
/// glass has the red block the frame has; at two fifths of the detail the frame still has the red
/// one and the glass the green — from the same place, so as large.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_mirror_of_less_detail_reflects_the_stand_in() {
    let (Some([frame, glass]), Some([plain_frame, plain_glass])) = (
        two_details(PlanarReflection::new()),
        two_details(PlanarReflection::new().with_detail(0.4)),
    ) else {
        return;
    };
    assert!(frame.0 > 40 && frame.1 == 0, "the frame has {frame:?}");
    assert!(
        glass.0 > 40 && glass.1 == 0,
        "the whole glass has {glass:?}"
    );
    assert!(
        plain_frame.0 > 40 && plain_frame.1 == 0,
        "with less detail in the glass the frame has {plain_frame:?}"
    );
    assert!(
        plain_glass.0 == 0 && plain_glass.1 * 10 > glass.0 * 8,
        "the glass of less detail has {plain_glass:?}, the whole one {glass:?}"
    );
}

/// A looking-glass sea in a thin haze that thins with height, a red block standing out of it, seen from
/// sixty metres up: how red the block's side is where it is seen directly, and in the glass, 0–1.
fn block_from_high_up() -> Option<(f32, f32)> {
    let built = GpuFrames::new(SIZE, SIZE, |scene, _state| {
        scene.renderer.fog = Some(Fog::new([0.8, 0.8, 0.8], 0.002));
        let world = &mut *scene.world;
        world.spawn_bundle((
            Transform::new(Vec3::new(0.0, -0.05, 0.0)).with_scale(Vec3::new(400.0, 0.05, 400.0)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            MaterialDesc::new().with_unlit(Vec4::new(0.0, 0.0, 0.0, 1.0)),
            MeshRenderer::new(),
            PlanarReflection::new().plain().facing(Vec3::Y, 1.0),
        ));
        world.spawn_bundle((
            Transform::new(Vec3::new(40.0, 14.0, 0.0)).with_scale(Vec3::splat(14.0)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            // (A lit surface: an unlit one stands in no fog.)
            MaterialDesc::new().with_pbr(Vec4::new(0.9, 0.0, 0.0, 1.0), 0.9, 0.0),
            MeshRenderer::new(),
        ));
        world.spawn_bundle((
            Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(
                Vec3::NEG_Z,
                Vec3::new(1.0, -0.4, 0.2).normalize(),
            )),
            GlobalTransform::default(),
            DirectionalLight::new(Vec3::ONE, 4.0, LightRole::Sun),
        ));
        world.spawn_bundle(CameraBundle {
            position: Vec3::new(-120.0, 60.0, 0.0),
            yaw: 0.0,
            pitch: -0.39,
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
        run.frame(0.0, idle);
    }
    let frame = run.capture();
    let pixels = frame.as_chunks::<4>().0;
    if let Ok(dir) = std::env::var("PLANAR_DUMP") {
        let mut bytes = format!("P6 {SIZE} {SIZE} 255\n").into_bytes();
        bytes.extend(pixels.iter().flat_map(|p| [p[0], p[1], p[2]]));
        let _ = std::fs::write(format!("{dir}/high.ppm"), bytes);
    }
    // The block's side meets the glass at the angle `atan(60 / 146)`, just under the frame's middle.
    let red = |rows: std::ops::Range<usize>| {
        let n = (rows.len() * 10) as f32;
        rows.flat_map(|y| (91..101).map(move |x| y * SIZE as usize + x))
            .map(|at| (f32::from(pixels[at][0]) - f32::from(pixels[at][1])) / 255.0)
            .sum::<f32>()
            / n
    };
    Some((red(82..92), red(104..114)))
}

/// **What stands in a level mirror stands in the air over it.** The capture is drawn from the eye's
/// image, sixty metres under the glass, where a fog that thins with height is twenty times as thick: the
/// reflected block was the fog's own colour, a white cut-out on the water.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_mirror_seen_from_high_up_is_not_whited_out_by_the_fog_under_it() {
    let Some((direct, mirrored)) = block_from_high_up() else {
        return;
    };
    // (0.62 and 0.52: the haze between the eye and the glass takes the rest. It was 0.05.)
    assert!(
        direct > 0.5 && mirrored > direct * 0.7,
        "the block is {direct} red seen directly and {mirrored} in the glass"
    );
}

/// A looking-glass floor and a red block standing over it, through `mirror`: the frame's pixels.
fn block_in_the_glass(mirror: PlanarReflection) -> Option<Vec<[u8; 4]>> {
    let built = GpuFrames::new(SIZE, SIZE, move |scene, _state| {
        let world = &mut *scene.world;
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
    Some(run.capture().as_chunks::<4>().0.to_vec())
}

/// **A capture of less resolution shows the same thing, softer.** At a quarter of the frame's width
/// the block stands in the glass where it stood, as large, and its edge there is wider; the frame's
/// own view, drawn after it, is the same picture to the pixel.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_capture_of_less_resolution_is_the_same_picture_softer() {
    let (Some(whole), Some(small)) = (
        block_in_the_glass(PlanarReflection::new()),
        block_in_the_glass(PlanarReflection::new().with_resolution(0.25)),
    ) else {
        return;
    };
    let half = whole.len() * 9 / 20;
    assert!(
        whole[..half] == small[..half],
        "the frame's own view changed with the size of a mirror's capture"
    );
    // The block in the glass: its pixels, their middle, and how many pixels are neither it nor not.
    let block = |frame: &[[u8; 4]]| {
        let red = |p: &[u8; 4]| i32::from(p[0]) - i32::from(p[1]);
        let most = frame[half..].iter().map(red).max().unwrap_or(0);
        let (mut n, mut x, mut y, mut edge) = (0usize, 0usize, 0usize, 0usize);
        for (i, p) in frame.iter().enumerate().skip(half) {
            if red(p) * 2 > most {
                n += 1;
                x += i % SIZE as usize;
                y += i / SIZE as usize;
            }
            edge += usize::from((most / 10..most * 9 / 10).contains(&red(p)));
        }
        let mean = |sum: usize| sum as f32 / n.max(1) as f32;
        (n, mean(x), mean(y), edge)
    };
    let (a, b) = (block(&whole), block(&small));
    // (A soft edge's middle shows brighter than half: the block is a pixel or two larger all round.)
    assert!(
        a.0 > 200 && b.0 * 10 > a.0 * 9 && b.0 * 10 < a.0 * 14,
        "the block in the glass is {a:?} whole and {b:?} at a quarter"
    );
    assert!(
        (a.1 - b.1).abs() < 1.5 && (a.2 - b.2).abs() < 1.5,
        "the block in the glass moved: {a:?} whole, {b:?} at a quarter"
    );
    assert!(
        b.3 > a.3 * 2,
        "a quarter's edge is no softer: {a:?} whole, {b:?} at a quarter"
    );
}
