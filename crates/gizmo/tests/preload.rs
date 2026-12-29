//! Models made ready ahead of the frame that places them (`ModelPreloads`), on a GPU, with no window.
//!
//! Found writing `dipkent` (2026-12-27), a game in levels with no loading screen: a level of 15 to 75 MB
//! placed as a `GltfModel` held one frame for 0.9 to 1.1 s, and was never given back.
//!
//! ```text
//! cargo test -p gizmo-engine --test preload -- --ignored
//! ```
#![cfg(all(feature = "window", feature = "render", feature = "physics"))]

use gizmo::core::component::{Children, IsHidden};
use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::asset::preload::{ModelPreloads, PreloadState};
use gizmo::renderer::gltf_model::{BuildOverFrames, GltfModel, GltfModelResolved};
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

/// A model of two trees, three deep, with a mesh on some of the nodes and not on others, in a file of `whose`
/// own: the tests run side by side, and each removes its file.
fn small_tree(whose: &str) -> std::path::PathBuf {
    let text = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0,5]}],
"nodes":[{"name":"a","translation":[1,0,0],"children":[1,2]},{"name":"a1","mesh":0,"children":[3,4]},
{"name":"a2","translation":[0,2,0],"mesh":0},{"name":"a11","mesh":0},{"name":"a12"},
{"name":"b","mesh":0,"children":[6]},{"name":"b1","translation":[0,0,3],"mesh":0}],
"meshes":[{"primitives":[{"attributes":{"POSITION":0}},{"attributes":{"POSITION":0}}]}],
"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}],
"bufferViews":[{"buffer":0,"byteLength":36}],
"buffers":[{"byteLength":36,"uri":"data:application/octet-stream;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAA"}]}"#;
    let path = std::env::temp_dir().join(format!(
        "gizmo_small_tree_{whose}_{}.gltf",
        std::process::id()
    ));
    std::fs::write(&path, text).expect("the temporary folder can be written");
    path
}

/// What stands under `root`, depth first: how deep, what it is called, and whether it is drawn.
fn tree(world: &World, root: Entity) -> Vec<(usize, Option<String>, bool, Vec3)> {
    let mut out = Vec::new();
    let mut stack = vec![(root, 0)];
    while let Some((e, depth)) = stack.pop() {
        out.push((
            depth,
            world.get::<EntityName>(e).map(|n| n.0.clone()),
            world.get::<Mesh>(e).is_some(),
            world.get::<Transform>(e).map_or(Vec3::ZERO, |t| t.position),
        ));
        if let Some(children) = world.get::<Children>(e) {
            stack.extend(children.0.iter().rev().map(|c| (*c, depth + 1)));
        }
    }
    out
}

/// **A model built over frames is the same model, hidden until it is whole.** It comes out node for node as
/// it does in one frame, a part more every frame; what the game had hidden stays hidden, and a pace on a file that will not load is taken off.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_model_built_over_frames_is_the_same_model_and_hidden_until_whole() {
    let mut run = match GpuFrames::new(64, 64, |_, _| {}) {
        Ok(run) => run,
        Err(e) => {
            eprintln!("skipping: no usable GPU adapter ({e})");
            return;
        }
    };
    let file = small_tree("built");
    let path = file.to_str().expect("a temporary path is text");
    let place = |world: &mut World, path: &str| {
        world.spawn_bundle((
            Transform::new(Vec3::ZERO),
            GlobalTransform::default(),
            GltfModel::new(path),
        ))
    };
    let whole = place(&mut run.world, path);
    let paced = place(&mut run.world, path);
    let kept_hidden = place(&mut run.world, path);
    let missing = place(&mut run.world, "no/such/level.glb");
    for e in [paced, kept_hidden, missing] {
        run.world.add_component(e, BuildOverFrames::new(1));
    }
    run.world.add_component(kept_hidden, IsHidden);
    let done = |world: &World, e| world.get::<GltfModelResolved>(e).is_some();
    let (mut frames, mut before) = (0, 0);
    while !done(&run.world, paced) {
        run.frame(1.0 / 60.0, idle);
        frames += 1;
        assert!(done(&run.world, whole), "unpaced, it is there at once");
        let now = tree(&run.world, paced).len();
        assert!(
            now > before || done(&run.world, paced),
            "a frame that built nothing"
        );
        before = now;
        assert_eq!(
            run.world.get::<IsHidden>(paced).is_some(),
            !done(&run.world, paced),
            "hidden exactly while it is unfinished (frame {frames}, {now} entities)"
        );
        assert!(frames < 1000, "never finished");
    }
    let _ = std::fs::remove_file(&file);
    let expected = tree(&run.world, whole);
    assert_eq!(expected.len(), 1 + 7 + 5 * 2);
    assert!(frames > 2, "{} entities in {frames} frames", expected.len());
    assert_eq!(tree(&run.world, paced), expected);
    assert_eq!(tree(&run.world, kept_hidden), expected);
    assert!(
        run.world.get::<IsHidden>(kept_hidden).is_some(),
        "the game's own hiding is its own"
    );
    assert!(run.world.get::<BuildOverFrames>(paced).is_none());
    assert!(run.world.get::<BuildOverFrames>(missing).is_none());
}

/// **Imported over frames, it is the same model, and no frame has it all to do.** With no time to spare a
/// frame does one part: the file read, its document, each image, each mesh. The model placed on it waits as
/// for a thread and comes out the same; one released half way is dropped, and the next in line is begun.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_model_imported_over_frames_is_the_same_model() {
    let mut run = match GpuFrames::new(64, 64, |_, _| {}) {
        Ok(run) => run,
        Err(e) => {
            eprintln!("skipping: no usable GPU adapter ({e})");
            return;
        }
    };
    let file = small_tree("imported");
    let path = file.to_str().expect("a temporary path is text");
    let place = |world: &mut World| {
        world.spawn_bundle((
            Transform::new(Vec3::ZERO),
            GlobalTransform::default(),
            GltfModel::new(path),
        ))
    };
    let at_once = place(&mut run.world);
    run.frame(1.0 / 60.0, idle);
    let expected = tree(&run.world, at_once);
    assert_eq!(expected.len(), 1 + 7 + 5 * 2);

    let mut preloads = ModelPreloads::default().over_frames(std::time::Duration::ZERO);
    preloads.request(CUBE);
    preloads.request(path);
    run.world.insert_resource(preloads);
    let state = |world: &World| {
        world
            .get_resource::<ModelPreloads>()
            .and_then(|p| p.state(path))
    };
    run.frame(1.0 / 60.0, idle);
    run.frame(1.0 / 60.0, idle);
    run.world
        .get_resource_mut::<ModelPreloads>()
        .expect("inserted above")
        .release(CUBE);
    let waiting = place(&mut run.world);
    let mut frames = 0;
    while state(&run.world) == Some(PreloadState::Loading) {
        run.frame(1.0 / 60.0, idle);
        frames += 1;
        if state(&run.world) == Some(PreloadState::Loading) {
            assert_eq!(tree(&run.world, waiting).len(), 1, "built before it was in");
        }
        assert!(frames < 100, "never through");
    }
    let _ = std::fs::remove_file(&file);
    assert_eq!(state(&run.world), Some(PreloadState::Ready));
    assert!(frames > 5, "all of it in {frames} frames");
    run.frame(1.0 / 60.0, idle);
    assert_eq!(tree(&run.world, waiting), expected);
}
