//! A game with no physics in it: `SimpleApp`'s scene, its frame hook, the cursor, a terrain and
//! particles, drawn on a GPU with no window — built with and without the `physics` feature, and the
//! same either way.
//!
//! ```text
//! cargo test -p gizmo-engine --no-default-features --features render --test without_physics -- --ignored
//! ```
//!
//! CI builds it without the feature; that it compiles is half of what it says.

#![cfg(all(feature = "window", feature = "render"))]

use gizmo::prelude::*;
use gizmo::renderer::components::{Mesh, ParticleEmitter, Terrain};
use gizmo::simple::{simple_scene_update, GpuFrames, SceneBuilder, SimpleAppExt, SimpleSceneState};

const SIZE: u32 = 128;

/// A window's app is built from the same scene and hook. Never called: a window needs a screen.
#[allow(dead_code)]
fn windowed() {
    let _ = App::<SimpleSceneState>::new("no physics", 640, 480)
        .with_simple_scene(|_, _| {})
        .set_update(simple_scene_update)
        .add_plugin(TransformPlugin)
        .run();
}

/// `scene`, from ten metres back on +Z looking at the origin over a black sky; `None` (and a note)
/// without a hardware GPU.
fn run(scene: impl FnOnce(&mut SceneBuilder)) -> Option<GpuFrames> {
    let built = GpuFrames::new(SIZE, SIZE, |builder, state| {
        builder.spawn_camera(state, Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO);
        if let Some(mut camera) = builder.world.query_mut::<&mut Camera>().iter_mut().next() {
            camera.clear_color = Some(Vec3::ZERO);
        }
        scene(builder);
    });
    match built {
        Ok(run) => Some(run),
        Err(e) => {
            eprintln!("skipping: no usable GPU adapter ({e})");
            None
        }
    }
}

/// The middle pixel of the last frame.
fn middle(run: &GpuFrames) -> [u8; 3] {
    let at = ((SIZE / 2 * SIZE + SIZE / 2) * 4) as usize;
    let shot = run.capture();
    [shot[at], shot[at + 1], shot[at + 2]]
}

/// A cube is drawn where the game puts it, frame by frame, through the simple scene's own hook.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_cube_is_drawn_and_moved() {
    let Some(mut run) = run(|scene| {
        SpawnCommands::new(scene.world, scene.renderer)
            .spawn_cube(Vec3::ZERO, Color::RED)
            .with_name("cube");
    }) else {
        return;
    };
    for _ in 0..3 {
        run.frame(1.0 / 60.0, simple_scene_update);
    }
    let here = middle(&run);
    assert!(here[0] > 100 && here[1] < 60, "no red cube: {here:?}");

    for _ in 0..3 {
        run.frame(1.0 / 60.0, |world, state, dt, input| {
            world.move_entity_named("cube", |t| t.position.x = 6.0);
            simple_scene_update(world, state, dt, input);
        });
    }
    let gone = middle(&run);
    assert!(gone[0] < 30, "the cube stayed where it was: {gone:?}");
}

/// The cursor in the middle of the window is a ray to what the camera looks at.
#[test]
#[ignore = "needs a GPU adapter"]
fn the_cursor_finds_the_place_it_is_over() {
    let Some(mut run) = run(|_| {}) else {
        return;
    };
    run.input
        .on_mouse_moved(SIZE as f32 / 2.0, SIZE as f32 / 2.0);
    run.frame(1.0 / 60.0, simple_scene_update);
    let at = gizmo::pointer::cursor_on_plane(&run.world, Vec3::ZERO, Vec3::Z);
    assert!(at.is_some_and(|p| p.length() < 0.2), "{at:?}");
}

/// A `Terrain` gets its mesh, and an emitter's particles are seen: neither waits for physics.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_terrain_and_particles_are_drawn() {
    let path =
        std::env::temp_dir().join(format!("gizmo_without_physics_{}.png", std::process::id()));
    image::GrayImage::from_pixel(4, 4, image::Luma([128u8]))
        .save(&path)
        .expect("the heightmap is written");
    let heightmap = path.to_string_lossy().into_owned();
    let drawn = run(move |scene| {
        if let Some(particles) = scene.renderer.gpu_particles.as_mut() {
            particles.gravity = 0.0;
        }
        scene.world.spawn_bundle((
            Transform::new(Vec3::new(0.0, -5.0, 0.0)),
            GlobalTransform::default(),
            Terrain::new(heightmap, 8.0, 8.0, 1.0),
        ));
        let mut emitter = ParticleEmitter::one_shot(1);
        emitter.initial_velocity = Vec3::ZERO;
        emitter.velocity_randomness = 0.0;
        emitter.lifespan = 4.0;
        emitter.lifespan_randomness = 0.0;
        emitter.size_start = 4.0;
        emitter.size_end = 4.0;
        emitter.color_start = Vec4::new(0.0, 1.0, 0.0, 1.0);
        emitter.color_end = Vec4::new(0.0, 1.0, 0.0, 1.0);
        scene.world.spawn_bundle((
            Transform::new(Vec3::ZERO),
            GlobalTransform::default(),
            emitter,
        ));
    })
    .map(|mut run| {
        for _ in 0..4 {
            run.frame(1.0 / 60.0, simple_scene_update);
        }
        run
    });
    let _ = std::fs::remove_file(&path);
    let Some(run) = drawn else {
        return;
    };
    let meshed = run.world.query::<(&Terrain, &Mesh)>().iter().count();
    assert_eq!(meshed, 1, "the terrain has no mesh");
    let at = middle(&run);
    assert!(
        at[1] > 60 && at[1] > 2 * at[0].max(1),
        "no green particle: {at:?}"
    );
}
