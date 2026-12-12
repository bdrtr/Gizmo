//! A set whose impostors are culled where they are hidden (`MeshInstances::with_occlusion_culling`)
//! draws what it does with all of them drawn, and leaves out those that do not show.

use super::batching::impostor_culls;
use super::instance_set_render_tests::{compare, picture, renderer};
use crate::bundles::{CameraBundle, DirectionalLightBundle};
use crate::core::{Entity, World};
use crate::math::{Vec3, Vec4};
use crate::physics::components::{GlobalTransform, Transform};
use crate::renderer::asset::AssetManager;
use crate::renderer::components::{
    Camera, CompactInstance, Impostor, Material, MeshData, MeshInstances, MeshRenderer,
};
use crate::renderer::Renderer;

/// Balls along each side of the block.
const ACROSS: usize = 16;

/// The middle of the block, in front of the camera.
const MIDDLE: Vec3 = Vec3::new(0.0, 0.0, -14.0);

/// A block of `ACROSS`³ balls, each into its neighbours, a colour each by where it is: from outside,
/// its near faces, and nothing of what is behind them.
fn block() -> Vec<CompactInstance> {
    let mut balls = Vec::with_capacity(ACROSS.pow(3));
    let half = (ACROSS - 1) as f32 * 0.25;
    for x in 0..ACROSS {
        for y in 0..ACROSS {
            for z in 0..ACROSS {
                let k = Vec3::new(x as f32, y as f32, z as f32);
                let at = MIDDLE + k * 0.5 - Vec3::splat(half);
                let colour = Vec3::new(0.3, 0.3, 0.3) + k / (ACROSS as f32 * 1.5);
                balls.push(
                    CompactInstance::new(Vec3::splat(0.4), Default::default(), at)
                        .with_color(colour),
                );
            }
        }
    }
    balls
}

/// The block in the sun, as one set of impostors — culled if `culled` — and, if `walled`, a wall
/// between it and the camera that hides all of it. Returns the world and its camera.
fn scene(renderer: &Renderer, culled: bool, walled: bool) -> (World, Entity) {
    let mut world = World::new();
    let mut time = crate::core::time::Time::new();
    time.update(1.0 / 60.0);
    world.insert_resource(time);
    let mut assets = AssetManager::new();
    let texture = assets.create_white_texture(
        &renderer.device,
        &renderer.queue,
        &renderer.scene.texture_bind_group_layout,
    );
    let lit = |colour: Vec4| Material::new(texture.clone()).with_pbr(colour, 0.4, 0.0);
    let ball = assets
        .mesh_from_data(&renderer.device, &MeshData::sphere(1.0, 8, 12))
        .expect("a sphere");
    let set = MeshInstances::compact(block()).with_impostor(Impostor::Sphere);
    let set = match culled {
        true => set.with_occlusion_culling(),
        false => set,
    };
    world.spawn_bundle((
        Transform::new(Vec3::ZERO),
        GlobalTransform::default(),
        ball,
        lit(Vec4::ONE),
        MeshRenderer::new(),
        set,
    ));
    if walled {
        world.spawn_bundle((
            Transform::new(Vec3::new(0.0, 0.0, -6.0)).with_scale(Vec3::new(20.0, 20.0, 0.2)),
            GlobalTransform::default(),
            AssetManager::create_cube(&renderer.device),
            lit(Vec4::new(0.8, 0.5, 0.3, 1.0)),
            MeshRenderer::new(),
        ));
    }
    world.spawn_bundle(DirectionalLightBundle::default());
    let camera = world.spawn_bundle(CameraBundle {
        position: Vec3::ZERO,
        yaw: -std::f32::consts::FRAC_PI_2,
        primary: true,
        ..Default::default()
    });
    (world, camera)
}

/// Where the camera stands, and its yaw and pitch, in the frames drawn: straight on, then again; then
/// off to the side and turned to the block, its side face showing, and again.
const POSES: [(Vec3, f32, f32); 4] = [
    (Vec3::ZERO, -std::f32::consts::FRAC_PI_2, 0.0),
    (Vec3::ZERO, -std::f32::consts::FRAC_PI_2, 0.0),
    (Vec3::new(7.0, 4.0, -2.0), -2.1, -0.3),
    (Vec3::new(7.0, 4.0, -2.0), -2.1, -0.3),
];

/// Moves the camera, a frame on — where nothing of the set is news to the collection, which would
/// upload it again, its marks cleared.
fn stand(world: &mut World, camera: Entity, (at, yaw, pitch): (Vec3, f32, f32)) {
    world.increment_tick();
    world.increment_tick();
    world.add_component(
        camera,
        Transform::new(at).with_rotation(Camera::rotation_from(yaw, pitch)),
    );
}

/// Whether the renderer culls impostors: on the full path, where an indirect draw can start past
/// instance 0.
fn culls(renderer: &mut Renderer) -> bool {
    renderer.impostor_culling().is_some()
}

/// What each step of the frame just drawn drew of the one culled set: the first's and the second's.
fn drawn(renderer: &Renderer) -> [u32; 2] {
    let sets = impostor_culls();
    assert_eq!(sets.len(), 1, "one set culled");
    sets[0]
        .drawn(&renderer.device, &renderer.queue)
        .expect("read back")
}

/// **Culled, a set draws what it does whole, and leaves out what is hidden.** A block of 4096 balls,
/// each into its neighbours, through four frames — straight on, again, then from the side and above,
/// again: the same picture as the block drawn whole each time. The first frame, with nothing marked
/// as showing yet, draws every copy in its second step; the second, every copy in its first, as the
/// first had them all show; the third, those the second found showing, a sixth of them or fewer (436
/// when this was written), and those that came into view as the camera moved; the fourth, all in its
/// first step, those that show from there, half of them or fewer (1394: three faces, slanting away, a
/// ball a few pixels across, and the test as cautious as that makes it). Drawn again, from a new world,
/// the frames are the same to the byte.
#[test]
fn culled_a_set_draws_what_it_does_whole_and_leaves_out_what_is_hidden() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let copies = ACROSS.pow(3) as u32;
    let mut culled = || {
        let (mut world, camera) = scene(&renderer, true, false);
        let mut frames = Vec::new();
        for pose in POSES {
            stand(&mut world, camera, pose);
            let picture = picture(&mut renderer, &mut world);
            let drawn = culls(&mut renderer).then(|| drawn(&renderer));
            frames.push((picture, drawn));
        }
        frames
    };
    let frames = culled();
    // Again, from a new world: the same pictures, to the byte.
    for (k, (again, _)) in culled().iter().enumerate() {
        assert!(
            *again == frames[k].0,
            "frame {k} drawn again: {:?}",
            compare(again, &frames[k].0)
        );
    }
    // (another world after: the render cache keeps one world's sets)
    let (mut world, camera) = scene(&renderer, false, false);
    for (k, (pose, (culled, drawn))) in POSES.into_iter().zip(&frames).enumerate() {
        stand(&mut world, camera, pose);
        let whole = picture(&mut renderer, &mut world);
        let (worst, off) = compare(&whole, culled);
        assert!(
            off <= 2,
            "frame {k}: {off} pixels differ by more than 3 of 255 (by up to {worst})"
        );
        assert!(
            impostor_culls().is_empty(),
            "a set not asked to be culled is not"
        );
        let Some([first, second]) = *drawn else {
            continue;
        };
        match k {
            0 => assert_eq!([first, second], [0, copies], "the first frame"),
            1 => assert_eq!([first, second], [copies, 0], "the second frame"),
            2 => assert!(
                first <= copies / 6 && second > 0,
                "the third frame drew {first} and {second}"
            ),
            _ => {
                let [before, came] = frames[2].1.expect("drawn");
                assert!(
                    second == 0 && first <= before + came,
                    "the fourth frame drew {first} and {second}"
                );
            }
        }
    }
    let shown = frames[3].1.map(|[first, _]| first);
    assert!(
        shown.is_none_or(|shown| shown > 0 && shown <= copies / 2),
        "{shown:?}"
    );
}

/// **What a wall hides is not drawn.** The block behind a wall that covers the whole view: the same
/// picture culled and whole, and, culled, not one copy drawn by either step, from the first frame —
/// the wall is drawn in the first step, before the copies are tested against it.
#[test]
fn what_a_wall_hides_is_not_drawn() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (mut world, _) = scene(&renderer, true, true);
    let culled = picture(&mut renderer, &mut world);
    let drawn = culls(&mut renderer).then(|| drawn(&renderer));
    let (mut world, _) = scene(&renderer, false, true);
    let whole = picture(&mut renderer, &mut world);
    let (worst, off) = compare(&whole, &culled);
    assert!(
        off <= 2,
        "{off} pixels differ by more than 3 of 255 (by up to {worst})"
    );
    if let Some(drawn) = drawn {
        assert_eq!(drawn, [0, 0]);
    }
}
