//! Models made ready ahead of the frame that places them (`ModelPreloads`), on a GPU, with no window.
//!
//! Found writing `dipkent` (2026-12-27), a game in levels with no loading screen: a level of 15 to 75 MB
//! placed as a `GltfModel` held one frame for 0.9 to 1.1 s, and was never given back.
//!
//! ```text
//! cargo test -p gizmo-engine --test preload -- --ignored
//! ```

use gizmo::core::component::Children;
use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::asset::preload::{ModelPreloads, PreloadState};
use gizmo::renderer::gltf_model::GltfModel;
use gizmo::simple::{GpuFrames, SimpleSceneState};

const CUBE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../gizmo-renderer/tests/fixtures/meshopt_cube.glb"
);

fn idle(_: &mut World, _: &mut SimpleSceneState, _: f32, _: &Input) {}

/// Whether the engine holds the cube's file, read off the renderer after a frame.
static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn look(_: &World, renderer: &mut gizmo::renderer::Renderer) {
    let held = renderer
        .asset_manager
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .holds_gltf(CUBE);
    HELD.store(held, std::sync::atomic::Ordering::Relaxed);
}

/// **A model on its way is waited for, a ready one is built, a released one is forgotten.** Placed in
/// the frame it is asked for, the model stays empty until its import is in, and is then built from it.
/// Released, the file is gone from the engine while what was built still stands; a file that is not
/// there says so and holds nothing up.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_preloaded_model_is_waited_for_built_and_given_back() {
    let mut run = match GpuFrames::new(64, 64, |_, _| {}) {
        Ok(run) => run.with_settings(look),
        Err(e) => {
            eprintln!("skipping: no usable GPU adapter ({e})");
            return;
        }
    };
    let held = || HELD.load(std::sync::atomic::Ordering::Relaxed);
    let mut preloads = ModelPreloads::default();
    preloads.request(CUBE);
    preloads.request("no/such/level.glb");
    assert_eq!(preloads.state(CUBE), Some(PreloadState::Loading));
    run.world.insert_resource(preloads);
    let root = run.world.spawn_bundle((
        Transform::new(Vec3::ZERO),
        GlobalTransform::default(),
        GltfModel::new(CUBE),
    ));
    let state = |world: &World, path: &str| {
        world
            .get_resource::<ModelPreloads>()
            .and_then(|p| p.state(path))
    };
    let built = |world: &World| world.get::<Children>(root).is_some_and(|c| !c.0.is_empty());
    let mut frames = 0;
    while state(&run.world, "no/such/level.glb") == Some(PreloadState::Loading) {
        run.frame(1.0 / 60.0, idle);
        if state(&run.world, CUBE) == Some(PreloadState::Loading) {
            assert!(
                !built(&run.world),
                "built while still on its way: imported twice"
            );
        }
        frames += 1;
        assert!(frames < 20_000, "the imports never came in");
    }
    assert_eq!(
        state(&run.world, "no/such/level.glb"),
        Some(PreloadState::Failed)
    );
    assert_eq!(state(&run.world, CUBE), Some(PreloadState::Ready));
    run.frame(1.0 / 60.0, idle);
    assert!(built(&run.world), "ready, and not built");
    assert!(held());

    run.world
        .get_resource_mut::<ModelPreloads>()
        .expect("inserted above")
        .release(CUBE);
    run.frame(1.0 / 60.0, idle);
    run.frame(1.0 / 60.0, idle);
    assert!(!held(), "released, and still held");
    assert_eq!(state(&run.world, CUBE), None);
    assert!(built(&run.world), "what stands is not taken away");
}
