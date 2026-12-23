//! The sea and the sky as they are drawn: on a GPU, with no window (`GpuFrames`).
//!
//! What these pin was all found writing `karayel` (2026-12-24), whose first frame was a pale,
//! plastic sheet of water under a flat grey: the water shader carried its own four waves and a
//! constant for the sky, a hull floated on another sea than the one drawn, and the sky that lit
//! the scene was never seen.
//!
//! ```text
//! cargo test -p gizmo-engine --test ocean -- --ignored
//! ```

use gizmo::core::input::Input;
use gizmo::math::{Sea, Wave};
use gizmo::prelude::*;
use gizmo::renderer::components::{LightRole, MeshData};
use gizmo::renderer::water::{ocean_grid, Water};
use gizmo::renderer::Sky;
use gizmo::simple::{GpuFrames, SimpleSceneState};

const SIZE: u32 = 256;

fn idle(_: &mut World, _: &mut SimpleSceneState, _: f32, _: &Input) {}

/// The frame as `(r, g, b)` rows, or `None` (and a note) without a hardware GPU.
fn draw(setup: impl FnOnce(&mut gizmo::simple::SceneBuilder)) -> Option<Vec<[u8; 3]>> {
    let mut run = match GpuFrames::new(SIZE, SIZE, move |scene, _state| setup(scene)) {
        Ok(run) => run,
        Err(e) => {
            eprintln!("skipping: no usable GPU adapter ({e})");
            return None;
        }
    };
    // A few frames at a standstill: the clock stays at zero, so the sea is `Sea` at time 0.
    for _ in 0..4 {
        run.frame(0.0, idle);
    }
    if std::env::var("OCEAN_DUMP").is_ok() {
        eprintln!(
            "elapsed after the frames: {:?}",
            run.world
                .get_resource::<gizmo::core::time::Time>()
                .map(|t| t.elapsed())
        );
    }
    let frame: Vec<[u8; 3]> = run
        .capture()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| [p[0], p[1], p[2]])
        .collect();
    // `OCEAN_DUMP=<folder>` keeps each frame as a PPM, to look at when an assertion fails.
    if let Ok(dir) = std::env::var("OCEAN_DUMP") {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = std::thread::current().name().unwrap_or("frame").to_string();
        let mut bytes = format!("P6 {SIZE} {SIZE} 255\n").into_bytes();
        bytes.extend(frame.iter().flatten());
        let _ = std::fs::write(format!("{dir}/{name}-{n}.ppm"), bytes);
    }
    Some(frame)
}

fn water_surface(world: &mut World, cell: f32, inner: u32, alpha: f32) {
    world.spawn_bundle((
        Transform::new(Vec3::ZERO),
        GlobalTransform::default(),
        MeshData::new(ocean_grid(cell, inner, 0)),
        MaterialDesc::new().with_water(Vec4::new(1.0, 1.0, 1.0, alpha)),
        MeshRenderer::new(),
    ));
}

fn marker(world: &mut World, centre: Vec3, half: f32, colour: Vec4) {
    world.spawn_bundle((
        // (`standard_cube` spans ±1.)
        Transform::new(centre).with_scale(Vec3::splat(half)),
        GlobalTransform::default(),
        MeshSource("standard_cube".into()),
        MaterialDesc::new().with_unlit(colour),
        MeshRenderer::new(),
    ));
}

fn camera(world: &mut World, position: Vec3, yaw: f32, pitch: f32) {
    let id = world.spawn_bundle(CameraBundle {
        position,
        yaw,
        pitch,
        primary: true,
        far: 2000.0,
        ..Default::default()
    });
    if let Some(mut c) = world.query_mut::<&mut Camera>().get_mut(id) {
        c.clear_color = Some(Vec3::new(1.0, 0.0, 1.0));
    }
}

fn count(frame: &[[u8; 3]], which: impl Fn([u8; 3]) -> bool) -> usize {
    frame.iter().filter(|p| which(**p)).count()
}

/// A sea of two crossing trains, steep enough that the sway matters.
fn crossing_sea() -> Sea {
    Sea::still(0.0)
        .with_wave(Wave::new(0.3, 9.0, 0.55).with_steepness(0.45))
        .with_wave(Wave::new(1.9, 5.0, 0.25).with_steepness(0.35))
}

/// Seen from straight above: red markers whose undersides are 3 cm over where `placed_by` says
/// the surface is, green ones whose tops are 3 cm under it, on water drawn from `drawn`. Returns
/// how many pixels of each show.
fn markers_over(drawn: Sea, placed_by: Sea) -> Option<(usize, usize)> {
    let frame = draw(move |scene| {
        scene.renderer.set_water(Water::new(drawn).with_foam(0.0));
        let world = &mut *scene.world;
        water_surface(world, 0.125, 96, 1.0);
        for i in 0..8 {
            for j in 0..8 {
                let (x, z) = (i as f32 * 2.4 - 8.4, j as f32 * 2.4 - 8.4);
                let h = placed_by.height(x, z, 0.0);
                let (centre, colour) = if (i + j) % 2 == 0 {
                    (h + 0.03 + 0.15, Vec4::new(1.0, 0.0, 0.0, 1.0))
                } else {
                    (h - 0.03 - 0.15, Vec4::new(0.0, 1.0, 0.0, 1.0))
                };
                marker(world, Vec3::new(x, centre, z), 0.15, colour);
            }
        }
        camera(world, Vec3::new(0.0, 26.0, 0.0), 0.0, -1.5607);
    })?;
    let red = count(&frame, |[r, g, b]| r > 180 && g < 70 && b < 70);
    let green = count(&frame, |[r, g, b]| g > 180 && r < 70 && b < 70);
    Some((red, green))
}

/// **What is put at the sea's height is at the surface that is drawn.** Thirty-two markers just
/// over `Sea::height` all show and thirty-two just under it are all covered — to three
/// centimetres, on waves over half a metre high. The same markers on water drawn from another sea
/// (still water) do not sort that way: the ones placed under a crest stand clear.
#[test]
#[ignore = "requires a GPU adapter"]
fn what_is_put_at_the_sea_s_height_is_at_the_drawn_surface() {
    let sea = crossing_sea();
    let Some((red, green)) = markers_over(sea, sea) else {
        return;
    };
    // A marker is 0.3 m across, seen from 26 m: about 3 × 3 pixels.
    assert!(red > 32 * 4, "the markers over the surface: {red} pixels");
    assert_eq!(green, 0, "a marker under the surface shows through it");
    let Some((_, green)) = markers_over(Sea::still(0.0), sea) else {
        return;
    };
    assert!(
        green > 4 * 4,
        "the control: on still water the markers placed by a rough sea must not all be covered ({green})"
    );
}

/// The mean colour of a rectangle of the frame, as fractions of its size.
fn mean(frame: &[[u8; 3]], x: (f32, f32), y: (f32, f32)) -> [f32; 3] {
    let (x0, x1) = ((x.0 * SIZE as f32) as usize, (x.1 * SIZE as f32) as usize);
    let (y0, y1) = ((y.0 * SIZE as f32) as usize, (y.1 * SIZE as f32) as usize);
    let mut sum = [0.0f32; 3];
    let mut n = 0.0;
    for yy in y0..y1 {
        for xx in x0..x1 {
            let p = frame[yy * SIZE as usize + xx];
            for c in 0..3 {
                sum[c] += f32::from(p[c]);
            }
            n += 1.0;
        }
    }
    sum.map(|s| s / n / 255.0)
}

/// Still water seen low across it, under `sky`.
fn water_under(sky: Sky) -> Option<Vec<[u8; 3]>> {
    draw(move |scene| {
        scene.renderer.sky = Some(sky);
        scene
            .renderer
            .set_water(Water::new(Sea::still(0.0)).with_foam(0.0));
        let world = &mut *scene.world;
        water_surface(world, 4.0, 64, 1.0);
        camera(world, Vec3::new(0.0, 1.5, 0.0), 0.0, -0.12);
    })
}

/// **Water mirrors the sky it is under.** Seen at a grazing angle, still water under a red sky is
/// red and under a blue one blue — it was the same fixed blue under both.
#[test]
#[ignore = "requires a GPU adapter"]
fn water_mirrors_the_sky_it_is_under() {
    let red_sky = Sky::uniform([0.8, 0.05, 0.05]);
    let blue_sky = Sky::uniform([0.05, 0.05, 0.8]);
    let (Some(red), Some(blue)) = (water_under(red_sky), water_under(blue_sky)) else {
        return;
    };
    // The far water, just under the horizon (which is a little above the middle of the frame).
    let far = |f: &[[u8; 3]]| mean(f, (0.3, 0.7), (0.56, 0.62));
    let (r, b) = (far(&red), far(&blue));
    assert!(
        r[0] > 2.0 * r[2] && r[0] > 0.3,
        "under a red sky the far water is {r:?}"
    );
    assert!(
        b[2] > 2.0 * b[0] && b[2] > 0.3,
        "under a blue sky the far water is {b:?}"
    );
}

/// The sky over open water, the sun low in front of the camera.
fn sky_frame(sky: Sky) -> Option<Vec<[u8; 3]>> {
    draw(move |scene| {
        scene.renderer.sky = Some(sky);
        let world = &mut *scene.world;
        // The sun 10° up, shining toward −X: it stands toward +X, where the camera looks.
        world.spawn_bundle((
            Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(
                Vec3::NEG_Z,
                Vec3::new(-0.9848, -0.1736, 0.0),
            )),
            GlobalTransform::default(),
            DirectionalLight::new(Vec3::new(1.0, 0.8, 0.6), 3.0, LightRole::Sun),
        ));
        camera(world, Vec3::new(0.0, 2.0, 0.0), 0.0, 0.1745);
    })
}

/// **The sky that lights the scene is the sky behind it.** An atmosphere is drawn where nothing
/// else is — not the camera's clear colour (magenta here) — brightest round the sun, bluer and
/// darker away from it and overhead, with the sun's disc where the sun stands; and a sky told
/// not to be the background leaves the clear colour there, as every sky did.
#[test]
#[ignore = "requires a GPU adapter"]
fn the_sky_that_lights_the_scene_is_behind_it() {
    let Some(frame) = sky_frame(Sky::atmosphere(3.0, [0.02, 0.06, 0.09])) else {
        return;
    };
    let magenta = |[r, g, b]: [u8; 3]| r > 200 && g < 60 && b > 200;
    assert_eq!(count(&frame, magenta), 0, "the clear colour shows");
    // The camera looks 10° up at the sun, which is 10° up: the disc is at the middle of the frame.
    let disc = mean(&frame, (0.49, 0.51), (0.49, 0.51));
    assert!(disc.iter().all(|c| *c > 0.9), "the sun's disc is {disc:?}");
    // Beside the sun the sky glows warm; high up and off to the side it is darker and bluer.
    let glow = mean(&frame, (0.36, 0.44), (0.46, 0.54));
    let high = mean(&frame, (0.02, 0.12), (0.02, 0.12));
    assert!(
        glow[0] + glow[1] + glow[2] > 1.25 * (high[0] + high[1] + high[2]),
        "the sky beside the sun is {glow:?}, the far corner {high:?}"
    );
    assert!(
        high[2] / high[0].max(1e-3) > glow[2] / glow[0].max(1e-3),
        "away from a low sun the sky is bluer: {high:?} against {glow:?}"
    );
    let Some(hidden) = sky_frame(Sky::atmosphere(3.0, [0.02, 0.06, 0.09]).with_background(false))
    else {
        return;
    };
    // (Away from the sun, whose light in the air still glows over it.)
    let corner = mean(&hidden, (0.02, 0.12), (0.02, 0.12));
    assert!(
        corner[0] > 0.7 && corner[2] > 0.7 && corner[1] < 0.3,
        "a sky that is not the background leaves the clear colour: {corner:?}"
    );
}

/// Blended water over a white floor `depth` metres down, seen from above: the mean colour of the
/// middle of the frame.
fn floor_through(depth: f32) -> Option<[f32; 3]> {
    let frame = draw(move |scene| {
        scene.renderer.sky = Some(Sky::uniform([0.2, 0.2, 0.2]));
        scene
            .renderer
            .set_water(Water::new(Sea::still(0.0)).with_foam(0.0).with_clarity(6.0));
        let world = &mut *scene.world;
        water_surface(world, 1.0, 16, 0.9);
        world.spawn_bundle((
            Transform::new(Vec3::new(0.0, -depth - 1.0, 0.0))
                .with_scale(Vec3::new(40.0, 1.0, 40.0)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            MaterialDesc::new().with_unlit(Vec4::new(1.0, 1.0, 1.0, 1.0)),
            MeshRenderer::new(),
        ));
        camera(world, Vec3::new(0.0, 8.0, 0.0), 0.0, -1.5607);
    })?;
    Some(mean(&frame, (0.4, 0.6), (0.4, 0.6)))
}

/// **Water shows what is under it, and hides it with depth.** A white floor a hand under the
/// surface is nearly white; six metres down it is dim and has lost its red before its blue; thirty
/// metres down it is gone. (A water surface was a sheet of one colour over whatever lay beneath.)
#[test]
#[ignore = "requires a GPU adapter"]
fn water_shows_what_is_under_it_and_hides_it_with_depth() {
    let (Some(shallow), Some(mid), Some(deep)) =
        (floor_through(0.1), floor_through(6.0), floor_through(30.0))
    else {
        return;
    };
    assert!(
        shallow.iter().all(|c| *c > 0.8),
        "a hand under: {shallow:?}"
    );
    assert!(
        mid[2] < shallow[2] && mid[0] < mid[2] * 0.75,
        "six metres down: {mid:?}"
    );
    assert!(
        deep.iter().all(|c| *c < 0.25) && deep[0] < mid[0],
        "thirty metres down: {deep:?}"
    );
}
