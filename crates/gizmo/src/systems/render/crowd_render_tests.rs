//! A crowd model drawn from its baked poses (`gizmo_renderer::crowd`) against the same model posed
//! live: the same picture, and every instance in one draw.

use std::sync::Arc;

use super::default_render_pass;
use crate::bundles::{CameraBundle, DirectionalLightBundle};
use crate::core::World;
use crate::math::{Mat4, Quat, Vec3, Vec4};
use crate::physics::components::{GlobalTransform, Transform};
use crate::renderer::asset::AssetManager;
use crate::renderer::components::{AnimationPlayer, Material, Mesh, MeshRenderer, RenderStats};
use crate::renderer::crowd::{bake, crowd_skeleton, upload, Crowd, BAKE_FPS};
use crate::renderer::gpu_types::Vertex;
use crate::renderer::{
    AnimationClip, InterpolationMode, Keyframe, Renderer, SkeletonHierarchy, SkeletonJoint, Track,
};

const SIZE: u32 = 128;

/// A two-joint arm: a shoulder at the origin and a forearm a metre above it.
fn arm() -> Arc<SkeletonHierarchy> {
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
    Arc::new(SkeletonHierarchy {
        joints: vec![
            joint("shoulder", 0, None, Vec3::ZERO, Vec3::ZERO),
            joint("forearm", 1, Some(0), Vec3::Y, Vec3::Y),
        ],
        root_transform: Mat4::IDENTITY,
    })
}

/// The forearm bent a quarter round about z over a second.
fn bend() -> AnimationClip {
    AnimationClip {
        name: "bend".into(),
        duration: 1.0,
        translations: Vec::new(),
        rotations: vec![Track {
            target_node: 1,
            target_node_name: Some("forearm".into()),
            interpolation: InterpolationMode::Linear,
            keyframes: vec![
                Keyframe::new(0.0, Quat::IDENTITY),
                Keyframe::new(1.0, Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)),
            ],
        }],
        scales: Vec::new(),
        markers: Vec::new(),
    }
}

/// A box 0.5 wide and 2 tall standing on the origin: its lower half skinned to the shoulder, its
/// upper half to the forearm, so the clip bends it.
fn arm_box() -> Vec<Vertex> {
    let corners = |y0: f32, y1: f32| {
        let (x, z) = (0.25, 0.25);
        [
            [-x, y0, -z],
            [x, y0, -z],
            [x, y1, -z],
            [-x, y1, -z],
            [-x, y0, z],
            [x, y0, z],
            [x, y1, z],
            [-x, y1, z],
        ]
    };
    // Each face as two triangles, counter-clockwise from outside.
    const FACES: [([usize; 4], [f32; 3]); 6] = [
        ([4, 5, 6, 7], [0.0, 0.0, 1.0]),
        ([1, 0, 3, 2], [0.0, 0.0, -1.0]),
        ([5, 1, 2, 6], [1.0, 0.0, 0.0]),
        ([0, 4, 7, 3], [-1.0, 0.0, 0.0]),
        ([7, 6, 2, 3], [0.0, 1.0, 0.0]),
        ([0, 1, 5, 4], [0.0, -1.0, 0.0]),
    ];
    let mut out = Vec::new();
    for (joint, (y0, y1)) in [(0u32, (0.0, 1.0)), (1, (1.0, 2.0))] {
        let c = corners(y0, y1);
        for (quad, normal) in FACES {
            for i in [0, 1, 2, 0, 2, 3] {
                out.push(Vertex {
                    position: c[quad[i]],
                    normal,
                    joint_indices: [joint, 0, 0, 0],
                    joint_weights: [1.0, 0.0, 0.0, 0.0],
                    ..Default::default()
                });
            }
        }
    }
    out
}

/// A world with the camera, a sun, and the arm box drawn `count` times side by side at time 0.5 s of
/// the clip: posed live, or as a crowd.
fn scene(renderer: &Renderer, crowd: bool, count: usize) -> World {
    let vertices = arm_box();
    let mesh = Mesh::new(
        &renderer.device,
        Arc::new(renderer.create_mesh(&vertices)),
        &vertices,
        Vec3::ZERO,
        "crowd_test_arm".into(),
    );
    scene_of(renderer, crowd, count, mesh, 6.0)
}

/// [`scene`] with any `mesh` skinned to the arm, `far` ahead of the camera.
fn scene_of(renderer: &Renderer, crowd: bool, count: usize, mesh: Mesh, far: f32) -> World {
    let mut world = World::new();
    let mut time = crate::core::time::Time::new();
    time.update(1.0 / 60.0);
    world.insert_resource(time);
    let mut assets = AssetManager::new();
    let tex = assets.create_white_texture(
        &renderer.device,
        &renderer.queue,
        &renderer.scene.texture_bind_group_layout,
    );
    let clips: Arc<[AnimationClip]> = Arc::from(vec![bend()]);
    let bake = Arc::new(upload(renderer, &bake(&arm(), &clips, BAKE_FPS)));
    // Stopped half way through the clip: both ways show the same pose, frame after frame.
    let player = || AnimationPlayer {
        animations: clips.clone(),
        current_time: 0.5,
        speed: 0.0,
        loop_anim: true,
        ..Default::default()
    };
    for i in 0..count {
        // (Twenty abreast, row behind row.)
        let (abreast, row) = (count.min(20), i / 20);
        let x = (i % 20) as f32 * 1.5 - (abreast as f32 - 1.0) * 0.75;
        let at = Vec3::new(x, -1.0, -far - row as f32 * 1.5);
        let body = world.spawn();
        world.add_component(body, Transform::new(at));
        world.add_component(body, GlobalTransform::default());
        world.add_component(body, mesh.clone());
        world.add_component(
            body,
            Material::new(tex.clone()).with_pbr(Vec4::new(0.8, 0.5, 0.3, 1.0), 0.6, 0.0),
        );
        world.add_component(body, MeshRenderer::new());
        world.add_component(body, player());
        if crowd {
            // The root and its mesh are one entity here: its skeleton never posed, its mesh drawn
            // from the bake.
            world.add_component(body, crowd_skeleton(&bake, arm()));
            world.add_component(body, Crowd::new(bake.clone(), vec![body]));
        } else {
            world.add_component(body, renderer.create_skeleton(arm()));
        }
    }
    world.spawn_bundle(DirectionalLightBundle::default());
    world.spawn_bundle(CameraBundle {
        position: Vec3::ZERO,
        yaw: -std::f32::consts::FRAC_PI_2,
        primary: true,
        ..Default::default()
    });
    world
}

/// Draws `world` into a `SIZE` square and reads it back.
fn draw(renderer: &mut Renderer, world: &mut World) -> Vec<u8> {
    let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("crowd_test_target"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: renderer.config.format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: renderer.output_view_formats(),
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = renderer
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    default_render_pass(world, &mut encoder, &view, renderer);
    let staging = renderer.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("crowd_test_readback"),
        size: u64::from(SIZE * SIZE * 4),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: Some(SIZE),
            },
        },
        wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
    );
    renderer.queue.submit(Some(encoder.finish()));
    let slice = staging.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |v| {
        let _ = tx.send(v);
    });
    let _ = renderer.device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    });
    rx.recv().expect("mapped").expect("mapped");
    let data = slice
        .get_mapped_range()
        .expect("a just-mapped buffer's full range is always valid");
    data.to_vec()
}

/// **A crowd model is drawn as it would be posed live, and its instances in one draw.** The arm box
/// half way through its clip, from the bake, is the picture the same box posed live makes — and not
/// the picture of its bind pose, so the clip did bend it. Three of them from the bake are one draw
/// of three instances; posed live, three draws.
#[test]
fn a_crowd_model_draws_as_it_would_live_in_one_draw() {
    let _gpu = crate::test_gpu::gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return;
    }
    // Each picture on a renderer of its own, three frames: what the temporal effects (anti-aliasing's
    // history, the exposure's adaptation) carry from frame to frame is then the same either way.
    let picture = |crowd: bool, time: f32| {
        let mut renderer = pollster::block_on(crate::test_gpu::headless_renderer(SIZE, SIZE));
        let mut world = scene(&renderer, crowd, 1);
        for mut p in world.query_mut::<&mut AnimationPlayer>().iter_mut() {
            p.current_time = time;
        }
        draw(&mut renderer, &mut world);
        draw(&mut renderer, &mut world);
        draw(&mut renderer, &mut world)
    };
    let live = picture(false, 0.5);
    let crowd = picture(true, 0.5);
    let worst = live
        .iter()
        .zip(&crowd)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    assert!(
        worst <= 3,
        "the crowd's picture differs from the live one by up to {worst} of 255"
    );

    // The bind pose, for contrast: the same box with its player at the clip's start.
    let straight = picture(true, 0.0);
    let changed = straight
        .iter()
        .zip(&crowd)
        .filter(|(a, b)| a.abs_diff(**b) > 20)
        .count();
    assert!(changed > 50, "half way through the clip looks like its start: {changed} pixels differ — the test would pass with nothing bent");

    let mut renderer = pollster::block_on(crate::test_gpu::headless_renderer(SIZE, SIZE));
    let mut calls = |crowd: bool| {
        let mut world = scene(&renderer, crowd, 3);
        draw(&mut renderer, &mut world);
        let stats = *world
            .get_resource::<RenderStats>()
            .expect("the game path publishes RenderStats");
        (stats.draw_calls, stats.instances)
    };
    assert_eq!(
        calls(true),
        (1, 3),
        "three crowd instances of one model: one draw"
    );
    assert_eq!(calls(false), (3, 3), "three posed live: a draw each");
}

/// What goes up through kept memory (`Uploads`) is what the buffer then holds, one write after another: the
/// later over the earlier, a shorter one over the start of a longer, and a little as well as much.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn what_is_uploaded_through_kept_memory_arrives() {
    let _gpu = crate::test_gpu::gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available()) {
        eprintln!("skipping: no usable GPU adapter");
        return;
    }
    let renderer = pollster::block_on(crate::test_gpu::headless_renderer(SIZE, SIZE));
    let (device, queue) = (&renderer.device, &renderer.queue);
    const LONG: usize = 1 << 20;
    let buffer = |usage| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: LONG as u64 * 4,
            usage: usage | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    };
    let (to, back) = (
        buffer(wgpu::BufferUsages::COPY_SRC),
        buffer(wgpu::BufferUsages::MAP_READ),
    );
    let mut uploads = crate::renderer::upload::Uploads::default();
    let mut expected = vec![0u32; LONG];
    for (write, many) in [LONG, LONG, LONG / 2, 1000, LONG, LONG / 3]
        .into_iter()
        .enumerate()
    {
        let words: Vec<u32> = (0..many)
            .map(|i| (i * 7 + write * 1_000_003) as u32)
            .collect();
        uploads.write(device, queue, &to, bytemuck::cast_slice(&words));
        expected[..many].copy_from_slice(&words);
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&to, 0, &back, 0, LONG as u64 * 4);
        queue.submit([encoder.finish()]);
        back.map_async(wgpu::MapMode::Read, .., |mapped| mapped.expect("mapped"));
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        let held = back.get_mapped_range(..).expect("mapped").to_vec();
        back.unmap();
        assert!(
            held == bytemuck::cast_slice::<u32, u8>(&expected),
            "write {write}, of {many} words"
        );
    }
}

/// A finely cut ball of radius 1 standing on the origin, all of it skinned to the shoulder.
#[cfg(not(target_arch = "wasm32"))]
fn ball() -> Vec<Vertex> {
    const RINGS: u32 = 40;
    let at = |ring: u32, side: u32| {
        let down = std::f32::consts::PI * ring as f32 / RINGS as f32;
        let round = std::f32::consts::TAU * (side % RINGS) as f32 / RINGS as f32;
        let (x, y, z) = (
            down.sin() * round.sin(),
            down.cos(),
            down.sin() * round.cos(),
        );
        Vertex {
            position: [x, y + 1.0, z],
            normal: [x, y, z],
            joint_weights: [1.0, 0.0, 0.0, 0.0],
            ..Default::default()
        }
    };
    let mut out = Vec::new();
    for ring in 0..RINGS {
        for side in 0..RINGS {
            let (a, b) = (at(ring, side), at(ring + 1, side));
            let (c, d) = (at(ring + 1, side + 1), at(ring, side + 1));
            if ring + 1 < RINGS {
                out.extend([a, b, c]);
            }
            if ring > 0 {
                out.extend([a, c, d]);
            }
        }
    }
    out
}

/// **A skinned model far off is drawn by fewer triangles, and looks the same** (`Mesh::coarser`): a crowd of
/// fine balls where each is a few pixels is drawn by less than a quarter of their triangles, into the picture
/// the whole of them make; one that fills the view is drawn whole. And what a collection works out of a
/// crowd by every thread, its batches known, is what it works out one by one, the first time it sees it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_far_crowd_is_drawn_by_fewer_triangles_that_look_the_same() {
    let _gpu = crate::test_gpu::gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return;
    }
    let drawn = |far: f32, count: usize, coarser: bool| {
        let mut renderer = pollster::block_on(crate::test_gpu::headless_renderer(SIZE, SIZE));
        let mut mesh = Mesh::new_indexed(&renderer.device, &ball(), Vec3::ZERO, "ball".into());
        assert!(!mesh.coarser.is_empty(), "a skinned mesh has coarser lists");
        if !coarser {
            mesh.coarser = Arc::default();
        }
        let mut world = scene_of(&renderer, true, count, mesh, far);
        draw(&mut renderer, &mut world);
        let one_by_one = super::batching::last_records();
        draw(&mut renderer, &mut world);
        let picture = draw(&mut renderer, &mut world);
        assert_eq!(one_by_one.len(), count);
        assert!(
            one_by_one == super::batching::last_records(),
            "worked out together, a crowd's instances are others"
        );
        let stats = world.get_resource::<RenderStats>().map(|s| s.triangles);
        (picture, stats.expect("the game path publishes RenderStats"))
    };
    let (coarse, few) = drawn(60.0, 300, true);
    let (whole, many) = drawn(60.0, 300, false);
    assert!(few * 4 < many, "{few} triangles of {many}");
    let pairs = || coarse.iter().zip(&whole);
    let off = pairs().filter(|(a, b)| a.abs_diff(**b) > 24).count();
    let lit = whole
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| **p != whole[..4])
        .count();
    assert!(lit > 100, "{lit} pixels of balls: nothing is in view");
    assert!(
        off * 20 < lit,
        "{off} values differ over {lit} pixels of balls"
    );

    let (near, all) = drawn(2.6, 1, true);
    let (whole, many) = drawn(2.6, 1, false);
    assert_eq!(all, many, "a ball that fills the view is drawn whole");
    assert!(near == whole);
}

#[cfg(not(target_arch = "wasm32"))]
fn written<T: crate::core::Component>(
    world: &mut World,
    of: crate::core::Entity,
    with: impl FnOnce(&mut T),
) {
    let mut all = world.query_mut::<&mut T>();
    with(&mut all.get_mut(of).expect("it has one"));
}

/// **What is kept of a crowd is what it is.** Frame after frame of a crowd in which one thing at a time is
/// written — a material, a `MeshRenderer`, a place, a mirrored one, one gone and another in its place — its
/// instances are those of a collection that has seen nothing before.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_crowds_kinds_are_forgotten_when_they_are_written() {
    let _gpu = crate::test_gpu::gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return;
    }
    let mut renderer = pollster::block_on(crate::test_gpu::headless_renderer(SIZE, SIZE));
    let mesh = Mesh::new_indexed(&renderer.device, &ball(), Vec3::ZERO, "ball".into());
    let mut world = scene_of(&renderer, true, 300, mesh, 20.0);
    let fish: Vec<_> = (world.query::<(crate::core::Entity, &Crowd)>().iter())
        .map(|(e, _)| e)
        .collect();
    // (Without the velocity: a collection from nothing has its own frame, and a thing's last model is then
    // this one's.)
    let drawn = |renderer: &mut Renderer, world: &mut World| {
        world.increment_tick();
        draw(renderer, world);
        let mut records = super::batching::last_records();
        for record in &mut records {
            record.previous = Default::default();
        }
        // (one worked out alone is written after the rest)
        records.sort_by(|a, b| a.instance.cmp(&b.instance));
        records
    };
    let mut settled = Vec::new();
    for turn in 0..9 {
        match turn {
            4 => written::<Material>(&mut world, fish[7], |m| m.roughness = 0.1),
            5 => written::<MeshRenderer>(&mut world, fish[8], |shown| {
                shown.shadows = crate::renderer::components::ShadowCasting::Off;
            }),
            6 => written::<Transform>(&mut world, fish[9], |at| at.position.y += 1.0),
            7 => written::<Transform>(&mut world, fish[10], |at| at.scale.x = -1.0),
            8 => world.despawn(fish[11]),
            _ => {}
        }
        let kept = drawn(&mut renderer, &mut world);
        let fresh = super::batching::with_fresh_cache(|| drawn(&mut renderer, &mut world));
        assert_eq!(kept.len(), 300 - usize::from(turn == 8));
        assert!(kept == fresh, "turn {turn}: kept, the crowd is another");
        if turn >= 4 {
            assert!(kept != settled, "turn {turn}: what was written is not seen");
        }
        if turn == 3 {
            assert_eq!(super::batching::known_kinds(), (1, 300));
        }
        settled = kept;
    }
}
