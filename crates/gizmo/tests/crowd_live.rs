//! One of a crowd stepping out of it, and back in (`gizmo_renderer::crowd::PosedLive`), drawn on a GPU with
//! no window: a real character, looked at.
//!
//! ```text
//! cargo test -p gizmo-engine --release --test crowd_live -- --ignored --test-threads=1 --nocapture
//! ```
#![cfg(all(feature = "window", feature = "render", feature = "physics"))]

use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::asset::preload::ModelPreloads;
use gizmo::renderer::components::{AnimationPlayer, RenderStats, Skeleton};
use gizmo::renderer::crowd::{CrowdAnimation, CrowdBakes, PosedLive};
use gizmo::renderer::gltf_model::GltfModel;
use gizmo::simple::{GpuFrames, SimpleSceneState};

const KNIGHT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../games/assets/kaykit/Knight.glb"
);
const SIZE: u32 = 256;
const DT: f32 = 1.0 / 60.0;

fn idle(_: &mut World, _: &mut SimpleSceneState, _: f32, _: &Input) {}

/// A run that sees the origin from `back` metres; `None` with no GPU.
fn run(back: f32) -> Option<GpuFrames> {
    let made = GpuFrames::new(SIZE, SIZE, |scene, state| {
        scene.spawn_camera(state, Vec3::new(0.0, 1.0, back), Vec3::new(0.0, 1.0, 0.0));
        scene.world.spawn_bundle(DirectionalLightBundle::default());
    });
    made.map_err(|e| eprintln!("skipping: no usable GPU adapter ({e})"))
        .ok()
}

/// A knight at `at`, walking from `time`.
fn knight(world: &mut World, at: Vec3, time: f32) -> Entity {
    world.spawn_bundle((
        Transform::new(at),
        GlobalTransform::default(),
        GltfModel::new(KNIGHT),
        CrowdAnimation,
        AnimationPlayer {
            active_animation: 11,
            current_time: time,
            loop_anim: true,
            ..Default::default()
        },
    ))
}

/// How far two pictures are apart: the mean over the channels, of 255.
fn apart(a: &[u8], b: &[u8]) -> f64 {
    let sum: u64 = a
        .iter()
        .zip(b)
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    sum as f64 / a.len() as f64
}

/// The pictures of a knight walking and then lunging (a fade into another clip), marked [`PosedLive`] in
/// the frames `live` says.
fn pictures(live: impl Fn(usize) -> bool) -> Option<Vec<Vec<u8>>> {
    let mut run = run(3.0)?;
    let root = knight(&mut run.world, Vec3::ZERO, 0.2);
    let mut out = Vec::new();
    for n in 0..70 {
        if live(n) {
            run.world.add_component(root, PosedLive);
        } else {
            run.world.remove_component::<PosedLive>(root);
        }
        if n == 45 {
            let mut players = run.world.query_mut::<&mut AnimationPlayer>();
            let mut player = players.get_mut(root).expect("placed above");
            assert!(player.play_animation_by_name("Use_Item", 0.2, false));
        }
        run.frame(DT, idle);
        out.push(run.capture());
    }
    Some(out)
}

/// **Nobody sees one step out of the crowd or back into it.** A knight walking, then lunging, stepping out
/// at frame 30 and back in at 60: every frame is the picture of the same knight posed live throughout, to a
/// small part of what one frame of its walk changes. And while it walks in the crowd it is that knight
/// already, helmet on its head: what a bone carries was left at the bind pose, by the hip, until this test.
#[test]
#[ignore = "requires a GPU adapter"]
fn stepping_out_of_the_crowd_and_back_is_not_seen() {
    let Some(switched) = pictures(|n| (30..60).contains(&n)) else {
        return;
    };
    let live = pictures(|_| true).expect("a GPU, as before");
    let baked = pictures(|_| false).expect("a GPU, as before");
    // (The first frames settle the exposure.)
    let step = (20..45)
        .map(|n| apart(&live[n], &live[n - 1]))
        .fold(f64::MAX, f64::min);
    let worst = |a: &[Vec<u8>], frames: std::ops::Range<usize>| {
        (frames.map(|n| (apart(&a[n], &live[n]), n)))
            .fold((0.0, 0), |a, b| if b.0 > a.0 { b } else { a })
    };
    // (A fade is drawn coarser in the crowd: the walk alone.)
    let (switches, walk) = (worst(&switched, 20..70), worst(&baked, 20..45));
    let seen = format!(
        "a frame of the walk changes {step:.3} of 255 at least; stepping out and back differs from live by \
         {switches:.3?}, the crowd's walk by {walk:.3?} (difference, frame)"
    );
    println!("{seen}");
    assert!(step > 0.05, "nothing moves: {seen}");
    assert!(switches.0 < 0.25 * step && walk.0 < 0.25 * step, "{seen}");
}

fn draws(run: &GpuFrames) -> u32 {
    (run.world.get_resource::<RenderStats>())
        .expect("published")
        .draw_calls
}

/// One that stepped out has a skeleton of its own again — what an attachment, a layer or a reaching hand
/// needs — and draws of its own; back in the crowd it costs none, and the others never noticed.
#[test]
#[ignore = "requires a GPU adapter"]
fn one_that_stepped_out_is_drawn_on_its_own_and_only_it() {
    let Some(mut run) = run(9.0) else {
        return;
    };
    let guests: Vec<Entity> = (0..9u8)
        .map(|i| {
            let at = Vec3::new(f32::from(i % 3) - 1.0, 0.0, -f32::from(i / 3));
            knight(&mut run.world, at, f32::from(i) * 0.1)
        })
        .collect();
    (0..4).for_each(|_| {
        run.frame(DT, idle);
    });
    let together = draws(&run);
    let poses = |run: &GpuFrames, e: Entity| {
        let skeletons = run.world.query::<&Skeleton>();
        skeletons.get(e).expect("given").local_poses.clone()
    };
    let (still, other) = (poses(&run, guests[4]), poses(&run, guests[5]));
    run.world.add_component(guests[4], PosedLive);
    run.frame(DT, idle);
    assert!(
        poses(&run, guests[4]) != still,
        "not posed in its first frame"
    );
    assert!(poses(&run, guests[5]) == other, "another was posed too");
    run.frame(DT, idle);
    let out = draws(&run);
    run.world.remove_component::<PosedLive>(guests[4]);
    (0..2).for_each(|_| {
        run.frame(DT, idle);
    });
    let back = draws(&run);
    println!("draws: {together} together, {out} with one out, {back} after");
    assert!(
        out > together,
        "{out} draws with one out, {together} before"
    );
    assert_eq!(back, together);
}

/// **A crowd's poses are given back with its file.** Released, the bake is forgotten while the knights
/// drawn from it stand; with the last of them it is gone from the GPU.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_released_model_takes_its_baked_poses_with_it() {
    let Some(mut run) = run(3.0) else {
        return;
    };
    run.world.insert_resource(ModelPreloads::default());
    let root = knight(&mut run.world, Vec3::ZERO, 0.0);
    run.frame(DT, idle);
    let bake = {
        let bakes = run.world.get_resource::<CrowdBakes>().expect("baked");
        std::sync::Arc::downgrade(&bakes.0[KNIGHT])
    };
    (run.world.get_resource_mut::<ModelPreloads>())
        .expect("inserted above")
        .release(KNIGHT);
    run.frame(DT, idle);
    let kept = |run: &GpuFrames| {
        let bakes = run.world.get_resource::<CrowdBakes>().expect("baked");
        bakes.0.len()
    };
    assert_eq!(kept(&run), 0, "released, and still held");
    assert!(bake.upgrade().is_some(), "taken from under one that stands");
    run.world.despawn(root);
    run.frame(DT, idle);
    assert!(bake.upgrade().is_none(), "held with nobody drawn from it");
}
