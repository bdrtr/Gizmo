//! The night's sky as it is drawn: on a GPU, with no window (`GpuFrames`).
//!
//! ```text
//! cargo test -p gizmo-engine --test night -- --ignored
//! ```

#![cfg(all(feature = "window", feature = "render", feature = "physics"))]

use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::components::LightRole;
use gizmo::renderer::{Clouds, Moon, Sky};
use gizmo::simple::{GpuFrames, SimpleSceneState};

const SIZE: usize = 512;

fn idle(_: &mut World, _: &mut SimpleSceneState, _: f32, _: &Input) {}

/// `sky` seen looking 30° up toward +X, where a light of `intensity` stands `height` degrees up (in the
/// middle of the frame at 30): the frame's green. `None` (and a note) without a hardware GPU.
fn looking_up(sky: Sky, height: f32, intensity: f32) -> Option<Vec<u8>> {
    let built = GpuFrames::new(SIZE as u32, SIZE as u32, move |scene, _state| {
        scene.renderer.sky = Some(sky);
        scene.renderer.volumetric = None;
        scene.renderer.taa = None;
        scene.renderer.bloom_intensity = 0.0;
        let (up, level) = height.to_radians().sin_cos();
        scene.world.spawn_bundle((
            Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(
                Vec3::NEG_Z,
                Vec3::new(-level, -up, 0.0),
            )),
            GlobalTransform::default(),
            DirectionalLight::new(Vec3::ONE, intensity, LightRole::Sun),
        ));
        scene.world.spawn_bundle(CameraBundle {
            position: Vec3::new(0.0, 2.0, 0.0),
            yaw: 0.0,
            pitch: 30f32.to_radians(),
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
    // (Long enough for the clouds' first cube.)
    for _ in 0..12 {
        run.frame(1.0 / 60.0, idle);
    }
    let shot = run.capture();
    // `NIGHT_DUMP=<folder>` keeps each frame as a PPM, to look at when an assertion fails.
    if let Ok(dir) = std::env::var("NIGHT_DUMP") {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = std::thread::current().name().unwrap_or("frame").to_string();
        let mut bytes = format!("P6 {SIZE} {SIZE} 255\n").into_bytes();
        bytes.extend(shot.as_chunks::<4>().0.iter().flat_map(|p| &p[..3]));
        let _ = std::fs::write(format!("{dir}/{name}-{n}.ppm"), bytes);
    }
    Some(shot.as_chunks::<4>().0.iter().map(|p| p[1]).collect())
}

/// How many pixels stand out of the sky round them: a star's middle.
fn points(frame: &[u8]) -> usize {
    let at = |x: usize, y: usize| i32::from(frame[y * SIZE + x]);
    (3..SIZE - 3)
        .flat_map(|y| (3..SIZE - 3).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let round = [at(x - 3, y), at(x + 3, y), at(x, y - 3), at(x, y + 3)];
            at(x, y) > round.into_iter().max().unwrap_or(0) + 8
        })
        .count()
}

fn dark() -> Sky {
    Sky::atmosphere(2.5, [0.0; 3])
}

/// **A night has stars where it is asked for them**: not without asking, not by day, and not through an
/// overcast sky.
#[test]
#[ignore = "needs a GPU"]
fn stars_come_out_at_night_and_clouds_hide_them() {
    let Some(plain) = looking_up(dark(), -20.0, 3.0) else {
        return;
    };
    let seen = |sky, height| looking_up(sky, height, 3.0).map_or(0, |f| points(&f));
    let none = points(&plain);
    let night = seen(dark().with_stars(4.0), -20.0);
    let day = seen(dark().with_stars(4.0), 60.0);
    let overcast = seen(dark().with_stars(4.0).with_clouds(Clouds::new(1.0)), -20.0);
    println!("stars: none {none}, night {night}, day {day}, overcast {overcast}");
    assert_eq!(none, 0, "a sky with none asked for");
    assert!(night > 150, "a clear night shows {night}");
    assert_eq!(day, 0, "by day");
    assert!(overcast * 4 < night, "overcast: {overcast} of {night}");
}

/// **The moon stands where the scene's light does, lit as far as its phase has it**: full a whole disc,
/// at the first quarter its right half, new none of it.
#[test]
#[ignore = "needs a GPU"]
fn the_moon_shows_its_phase() {
    let lit = |phase: f32| {
        let moon = Moon::new(phase).with_size(12.0).with_brightness(1.5);
        let sky = dark().with_intensity(0.0).with_moon(moon);
        let frame = looking_up(sky, 30.0, 0.4)?;
        let half = |right: bool| {
            (0..SIZE * SIZE)
                .filter(|i| (i % SIZE >= SIZE / 2) == right && frame[*i] > 60)
                .count()
        };
        Some((half(false), half(true)))
    };
    let (Some(full), Some(first), Some(last), Some(new)) =
        (lit(0.5), lit(0.25), lit(0.75), lit(0.0))
    else {
        return;
    };
    println!("lit left and right: full {full:?}, first {first:?}, last {last:?}, new {new:?}");
    assert!(full.0 > 800 && full.1 > 800, "full: {full:?}");
    assert!(
        first.0 * 10 < first.1 && first.1 * 10 > full.1 * 8,
        "first quarter: {first:?}"
    );
    assert!(
        last.1 * 10 < last.0 && last.0 * 10 > full.0 * 8,
        "last quarter: {last:?}"
    );
    assert!(new.0 + new.1 < 20, "new: {new:?}");
}
