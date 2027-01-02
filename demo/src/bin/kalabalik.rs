//! # Kalabalık — dört yüz yürüyen asker, tek çizim
//!
//! Yirmiye yirmi dizilmiş dört yüz asker yürüyor, her biri adımının başka bir yerinde. Her biri
//! iskeletli bir model; ama iskeletleri her kare pozlanmıyor: modelin klipleri bir kez, saniyede otuz
//! poz olarak pişiriliyor (`gizmo::renderer::crowd`), her asker yalnızca hangi iki pozun arasında
//! olduğunu söylüyor ve köşe gölgelendiricisi eklemleri pişirmeden okuyor. Dört yüzü tek çizim.
//! Sovereignty'nin orduları için (yol haritası 04, madde #5).
//!
//! | girdi | iş |
//! |---|---|
//! | **W A S D**, fare | kamerayı gezdir |
//!
//! `kalabalik --test` pencere açmaz. Pişirmeyi denetler (klip başına saniyede otuz poz, sonunda bir
//! tane daha). Makinede bir donanım GPU'su varsa (`GpuFrames`) dört yüz askeri iki yoldan çizer —
//! kalabalık olarak ve her biri canlı pozlanarak — ve kalabalığın tek çizim olduğunu, canlıların her
//! birinin ayrı çizim olduğunu, askerlerin yürüdüğünü denetler; iki yolun kare sürelerini yazar.
//!
//! ## Motorda bulunan eksikler (bu oyunu yazarken)
//!
//! - **Her iskelet her kare pozlanıyor, her asker ayrı çiziliyordu.** Sovereignty'nin 600 birimi
//!   karenin 2,4 ms'sini iskelet pozlamaya veriyordu. **Eklendi:** `crowd` — `CrowdAnimation`,
//!   `bake`, `upload`, `crowd_skeleton`, `Crowd`; `InstanceRaw::skin`; iskelet grubunun ikinci
//!   bağlaması (pişirilmiş pozlar).
//! - **Çizim penceresiz ölçülemiyordu.** **Eklendi:** `simple::GpuFrames`.

use std::sync::Arc;

use gizmo::prelude::*;
use gizmo::renderer::asset::AssetManager;
use gizmo::renderer::components::{
    AnimationPlayer, Material, Mesh, MeshRenderer, RenderStats, Skeleton,
};
use gizmo::renderer::crowd::{bake, crowd_skeleton, upload, Crowd, CrowdFrames, BAKE_FPS};
use gizmo::renderer::gpu_types::Vertex;
use gizmo::renderer::{
    AnimationClip, InterpolationMode, Keyframe, SkeletonHierarchy, SkeletonJoint, Track,
};
use gizmo::simple::{GpuFrames, SceneBuilder, SimpleAppExt, SimpleSceneState};

/// Soldiers a side: 400 in all.
const SIDE: usize = 20;
const WALK: f32 = 0.8;

/// Hips a metre up, a leg hanging from each side of them.
fn rig() -> Arc<SkeletonHierarchy> {
    let joint = |name: &str, node_index, parent_index, local: Vec3, global: Vec3| SkeletonJoint {
        name: name.into(),
        node_index,
        inverse_bind_matrix: Mat4::from_translation(-global),
        parent_index,
        local_bind_transform: Mat4::from_translation(local),
        bind_translation: local,
        bind_rotation: Quat::IDENTITY,
        bind_scale: Vec3::ONE,
    };
    let hips = Vec3::new(0.0, 1.0, 0.0);
    Arc::new(SkeletonHierarchy {
        joints: vec![
            joint("hips", 0, None, hips, hips),
            joint(
                "leg.L",
                1,
                Some(0),
                Vec3::new(-0.18, 0.0, 0.0),
                hips + Vec3::new(-0.18, 0.0, 0.0),
            ),
            joint(
                "leg.R",
                2,
                Some(0),
                Vec3::new(0.18, 0.0, 0.0),
                hips + Vec3::new(0.18, 0.0, 0.0),
            ),
        ],
        root_transform: Mat4::IDENTITY,
    })
}

/// A stride: each leg swung forward and back, the two against each other; and standing at ease.
fn clips() -> Vec<AnimationClip> {
    let swing = |node: usize, name: &str, sign: f32| Track {
        target_node: node,
        target_node_name: Some(name.into()),
        interpolation: InterpolationMode::Linear,
        keyframes: [0.0, 0.5, 0.0, -0.5, 0.0]
            .iter()
            .enumerate()
            .map(|(k, a)| Keyframe::new(k as f32 * WALK / 4.0, Quat::from_rotation_x(sign * a)))
            .collect(),
    };
    vec![
        AnimationClip {
            name: "walk".into(),
            duration: WALK,
            translations: Vec::new(),
            rotations: vec![swing(1, "leg.L", 1.0), swing(2, "leg.R", -1.0)],
            scales: Vec::new(),
            markers: Vec::new(),
        },
        AnimationClip {
            name: "stand".into(),
            duration: 1.0,
            translations: Vec::new(),
            rotations: Vec::new(),
            scales: Vec::new(),
            markers: Vec::new(),
        },
    ]
}

/// A box from `min` to `max`, its every vertex on `joint`.
fn cuboid(min: Vec3, max: Vec3, joint: u32) -> Vec<Vertex> {
    let c = |i: usize| {
        [
            if i & 1 == 0 { min.x } else { max.x },
            if i & 2 == 0 { min.y } else { max.y },
            if i & 4 == 0 { min.z } else { max.z },
        ]
    };
    // Counter-clockwise from outside: each face's corners and its normal.
    const FACES: [([usize; 4], [f32; 3]); 6] = [
        ([4, 5, 7, 6], [0.0, 0.0, 1.0]),
        ([1, 0, 2, 3], [0.0, 0.0, -1.0]),
        ([5, 1, 3, 7], [1.0, 0.0, 0.0]),
        ([0, 4, 6, 2], [-1.0, 0.0, 0.0]),
        ([6, 7, 3, 2], [0.0, 1.0, 0.0]),
        ([0, 1, 5, 4], [0.0, -1.0, 0.0]),
    ];
    let mut out = Vec::new();
    for (quad, normal) in FACES {
        for i in [0, 1, 2, 0, 2, 3] {
            out.push(Vertex {
                position: c(quad[i]),
                normal,
                joint_indices: [joint, 0, 0, 0],
                joint_weights: [1.0, 0.0, 0.0, 0.0],
                ..Default::default()
            });
        }
    }
    out
}

/// A soldier: a body and a head on the hips, a leg on each leg joint.
fn soldier() -> Vec<Vertex> {
    let mut v = cuboid(Vec3::new(-0.3, 1.0, -0.18), Vec3::new(0.3, 1.8, 0.18), 0);
    v.extend(cuboid(
        Vec3::new(-0.14, 1.85, -0.14),
        Vec3::new(0.14, 2.15, 0.14),
        0,
    ));
    v.extend(cuboid(
        Vec3::new(-0.27, 0.0, -0.1),
        Vec3::new(-0.09, 1.0, 0.1),
        1,
    ));
    v.extend(cuboid(
        Vec3::new(0.09, 0.0, -0.1),
        Vec3::new(0.27, 1.0, 0.1),
        2,
    ));
    v
}

/// The square of soldiers, each a step further on than the one before, as a crowd or posed live;
/// the ground, the sun and the camera.
fn build(scene: &mut SceneBuilder, crowd: bool) {
    let renderer = &*scene.renderer;
    let white = scene.asset_manager.create_white_texture(
        &renderer.device,
        &renderer.queue,
        &renderer.scene.texture_bind_group_layout,
    );
    let vertices = soldier();
    let mesh = Mesh::new(
        &renderer.device,
        Arc::new(renderer.create_mesh(&vertices)),
        &vertices,
        Vec3::ZERO,
        "kalabalik_soldier".into(),
    );
    let clips: Arc<[AnimationClip]> = Arc::from(clips());
    let bake = Arc::new(upload(renderer, &bake(&rig(), &clips, BAKE_FPS)));
    let mut live = (0..if crowd { 0 } else { SIDE * SIDE })
        .map(|_| renderer.create_skeleton(rig()))
        .collect::<Vec<Skeleton>>()
        .into_iter();
    let material = Material::new(white.clone()).with_pbr(Vec4::new(0.02, 0.1, 0.8, 1.0), 0.6, 0.0);
    for i in 0..SIDE * SIDE {
        let at = Vec3::new(
            (i % SIDE) as f32 * 1.6 - SIDE as f32 * 0.8,
            0.0,
            -((i / SIDE) as f32) * 1.6 - 8.0,
        );
        let soldier = scene.world.spawn();
        scene.world.add_component(soldier, Transform::new(at));
        scene
            .world
            .add_component(soldier, GlobalTransform::default());
        scene.world.add_component(soldier, mesh.clone());
        scene.world.add_component(soldier, material.clone());
        scene.world.add_component(soldier, MeshRenderer::new());
        let player = AnimationPlayer {
            animations: clips.clone(),
            current_time: (i as f32 * 0.137) % WALK,
            speed: 1.0,
            loop_anim: true,
            ..Default::default()
        };
        scene.world.add_component(soldier, player);
        if crowd {
            scene
                .world
                .add_component(soldier, crowd_skeleton(&bake, rig()));
            scene
                .world
                .add_component(soldier, Crowd::new(bake.clone(), vec![soldier]));
        } else {
            scene
                .world
                .add_component(soldier, live.next().expect("a skeleton for each soldier"));
        }
    }
    let ground = AssetManager::create_cube(&renderer.device);
    scene.world.spawn_bundle((
        Transform::new(Vec3::new(0.0, -0.5, -24.0)).with_scale(Vec3::new(30.0, 0.5, 30.0)),
        GlobalTransform::default(),
        ground,
        Material::new(white).with_pbr(Vec4::new(0.35, 0.4, 0.25, 1.0), 0.95, 0.0),
        MeshRenderer::new(),
    ));
    scene.world.spawn_bundle((
        Transform::new(Vec3::ZERO)
            .with_rotation(Quat::from_rotation_y(0.6) * Quat::from_rotation_x(-0.9)),
        GlobalTransform::default(),
        DirectionalLight::new(Vec3::new(1.0, 0.93, 0.82), 2.0, LightRole::Sun),
    ));
    scene.world.spawn_bundle(CameraBundle {
        position: Vec3::new(0.0, 14.0, 10.0),
        yaw: -std::f32::consts::FRAC_PI_2,
        pitch: -0.75,
        primary: true,
        ..Default::default()
    });
}

/// One way of drawing, measured: the main pass's draws and instances, the mean frame on the GPU
/// path (sync point, recording and the GPU), and whether the first soldier's pose moved.
struct Drawn {
    draws: u32,
    instances: u32,
    ms: f32,
    walked: bool,
}

/// Plays 60 frames of the square drawn one way, timing the last 40; `None` without a hardware GPU.
fn measure(crowd: bool) -> Option<Drawn> {
    let mut run = GpuFrames::new(1280, 720, |scene, _| build(scene, crowd)).ok()?;
    let first = run
        .world
        .query::<(Entity, &AnimationPlayer)>()
        .iter()
        .map(|(e, _)| e)
        .min_by_key(|e| e.id())?;
    // What says where its legs are: its crowd row, or its posed joints.
    let pose = |world: &World| {
        let frames = world.get_resource::<CrowdFrames>();
        world.query::<&Skeleton>().get(first).map(|s| {
            if crowd {
                s.crowd_lane(frames.as_deref()).to_vec()
            } else {
                s.global_poses
                    .iter()
                    .flat_map(|m| m.to_cols_array())
                    .collect()
            }
        })
    };
    let mut spent = std::time::Duration::ZERO;
    let mut before = None;
    for k in 0..60 {
        let t = run.frame(1.0 / 60.0, |_, _, _, _| {});
        if k >= 20 {
            spent += t.prepare + t.record + t.gpu;
        }
        if k == 20 {
            before = pose(&run.world);
        }
    }
    let stats = *run.world.get_resource::<RenderStats>()?;
    Some(Drawn {
        draws: stats.draw_calls,
        instances: stats.instances,
        ms: spent.as_secs_f32() * 1000.0 / 40.0,
        walked: pose(&run.world) != before,
    })
}

/// `--test`: the bake has its poses; with a GPU, the crowd is one draw and walks, each soldier posed
/// live is a draw of its own.
fn self_test() -> bool {
    let poses = bake(&rig(), &clips(), BAKE_FPS);
    // 0.8 s at 30 a second and one more at its end; 1 s likewise.
    let rows = poses.clips.iter().map(|c| c.frames).collect::<Vec<_>>();
    let baked = rows == [25, 31] && poses.joints == 3 && poses.matrices.len() == (25 + 31) * 3;
    let Some((crowd, live)) = measure(true).zip(measure(false)) else {
        println!(
            "kalabalik --test: {} poses baked, {} — no hardware GPU, the draw is not measured",
            rows.iter().sum::<u32>(),
            if baked { "as they should be" } else { "WRONG" }
        );
        return baked;
    };
    let soldiers = (SIDE * SIDE) as u32;
    // The ground is one draw more either way.
    let one_draw = crowd.draws <= 2 && crowd.instances >= soldiers;
    let each_its_own = live.draws > soldiers;
    let ok = baked && one_draw && each_its_own && crowd.walked && live.walked;
    println!(
        "kalabalik --test: {soldiers} soldiers — as a crowd {} draws, {:.1} ms a frame on the GPU path, walking {}; posed live {} draws, {:.1} ms, walking {}; bake {} → {}",
        crowd.draws,
        crowd.ms,
        crowd.walked,
        live.draws,
        live.ms,
        live.walked,
        if baked { "ok" } else { "WRONG" },
        if ok { "ok" } else { "FAILED" }
    );
    ok
}

fn main() {
    if std::env::args().any(|a| a == "--test") {
        gizmo::simple::run_self_test(self_test);
    }
    App::<SimpleSceneState>::new("Gizmo Engine - Kalabalık", 1280, 720)
        .with_simple_scene(|scene, _state| build(scene, true))
        .run()
        .expect("the application failed to run");
}
