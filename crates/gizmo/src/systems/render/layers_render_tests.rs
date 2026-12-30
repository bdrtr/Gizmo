//! Which camera sees what, on a GPU: `RenderLayers`, and `DrawDistance` in a split screen.

use super::instance_set_render_tests::{compare, picture, renderer};
use crate::bundles::{CameraBundle, DirectionalLightBundle, PointLightBundle};
use crate::core::component::IsHidden;
use crate::core::hierarchy::HierarchyExt;
use crate::core::{Entity, World};
use crate::math::{Quat, Vec3, Vec4};
use crate::physics::components::{GlobalTransform, Transform};
use crate::renderer::asset::AssetManager;
use crate::renderer::components::{
    Camera, CameraDetail, Decal, DrawDistance, Material, MeshRenderer, RenderLayers, Viewport,
};
use crate::renderer::Renderer;

/// Two cameras, one above the other, at `eyes`, looking down −Z over a floor under a sun, and a model
/// four metres before the origin: a cube, a lamp that casts shadows and a decal on the floor, all three
/// its children.
fn split(renderer: &Renderer, eyes: [Vec3; 2]) -> (World, Entity, [Entity; 2]) {
    let mut world = World::new();
    let white = renderer.create_white_texture();
    let cube = AssetManager::create_cube(&renderer.device);
    let lit = |colour| Material::new(white.clone()).with_pbr(colour, 0.6, 0.0);
    world.spawn_bundle((
        Transform::new(Vec3::new(0.0, -1.2, -5.0)).with_scale(Vec3::new(8.0, 0.1, 40.0)),
        GlobalTransform::default(),
        cube.clone(),
        lit(Vec4::ONE),
        MeshRenderer::new(),
    ));
    let model = world.spawn_bundle((
        Transform::new(Vec3::new(0.0, 0.0, -4.0)).with_rotation(Quat::from_rotation_y(0.5)),
        GlobalTransform::default(),
    ));
    let parts = [
        world.spawn_bundle((
            Transform::new(Vec3::ZERO).with_scale(Vec3::splat(0.5)),
            GlobalTransform::default(),
            cube,
            lit(Vec4::new(1.0, 0.05, 0.05, 1.0)),
            MeshRenderer::new(),
        )),
        world.spawn_bundle(PointLightBundle {
            position: Vec3::new(-1.5, 1.4, 1.5),
            intensity: 20.0,
            casts_shadows: true,
            ..Default::default()
        }),
        world.spawn_bundle((
            Transform::new(Vec3::new(1.5, -1.1, 0.0)).with_scale(Vec3::new(1.0, 0.5, 1.0)),
            GlobalTransform::default(),
            Decal::new(white, Vec4::new(0.0, 0.2, 1.0, 1.0)),
        )),
    ];
    for part in parts {
        world.add_child(model, part);
    }
    world.spawn_bundle(DirectionalLightBundle::default());
    let cameras = [0, 1].map(|n| {
        let camera = world.spawn_bundle(CameraBundle {
            position: eyes[n],
            yaw: -std::f32::consts::FRAC_PI_2,
            primary: n == 0,
            ..Default::default()
        });
        if let Some(mut c) = world.query_mut::<&mut Camera>().get_mut(camera) {
            c.viewport = Some([Viewport::top_half(), Viewport::bottom_half()][n]);
        }
        camera
    });
    (world, model, cameras)
}

/// How many pixels differ in the top half and in the bottom.
fn halves(a: &[u8], b: &[u8]) -> [usize; 2] {
    let half = a.len() / 2;
    [
        compare(&a[..half], &b[..half]).1,
        compare(&a[half..], &b[half..]).1,
    ]
}

/// **What is on a layer only the first camera sees is not in the second's picture at all**: the first
/// player's half is the picture with the model plainly there, the second's the picture with it hidden —
/// cube, shadows, the lamp's light and, where decals are a view's own, the decal. Without layers the
/// two halves were one picture.
#[test]
fn a_layer_is_seen_by_its_camera_alone() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut draw = |mark: &dyn Fn(&mut World, Entity, [Entity; 2])| {
        let (mut world, model, cameras) = split(&renderer, [Vec3::ZERO; 2]);
        mark(&mut world, model, cameras);
        // The second frame of a still scene, when a view could go by what the other's drew.
        picture(&mut renderer, &mut world);
        picture(&mut renderer, &mut world)
    };
    let shown = draw(&|_, _, _| {});
    let hidden = draw(&|world, model, _| world.add_component(model, IsHidden));
    let layered = draw(&|world, model, cameras| {
        world.add_component(model, RenderLayers::layer(1));
        world.add_component(cameras[0], RenderLayers::DEFAULT.with(1));
        world.add_component(cameras[1], RenderLayers::DEFAULT.with(2));
        // The forward-only path places its decals once a frame, for every view.
        if cfg!(gizmo_forward_only) {
            world.add_component(cameras[1], RenderLayers::DEFAULT);
        }
    });
    let there = halves(&shown, &hidden);
    println!("the model is {there:?} pixels");
    assert!(there[0] > 300 && there[1] > 300, "{there:?}");
    let [first, _] = halves(&layered, &shown);
    let [_, second] = halves(&layered, &hidden);
    println!("{first} and {second} pixels off");
    assert!(first <= 2, "the first camera sees all of it: {first} off");
    if cfg!(not(gizmo_forward_only)) {
        assert!(second <= 2, "the second nothing of it: {second} off");
    } else {
        assert!(second < there[1] / 2, "{second} of {}", there[1]);
    }
}

/// **A view without shadows beside one with them is lit as it is alone**, and so is the one with them:
/// on the forward-only path one set of pipelines draws both.
#[test]
fn a_simple_view_beside_a_whole_one_is_each_as_it_is_alone() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut draw = |simple: [bool; 2]| {
        let (mut world, _, cameras) = split(&renderer, [Vec3::ZERO; 2]);
        for (camera, simple) in cameras.into_iter().zip(simple) {
            if let Some(mut c) = world.query_mut::<&mut Camera>().get_mut(camera) {
                c.detail = [CameraDetail::Full, CameraDetail::Simple][usize::from(simple)];
            }
        }
        picture(&mut renderer, &mut world);
        picture(&mut renderer, &mut world)
    };
    let (whole, simple, mixed) = (draw([false; 2]), draw([true; 2]), draw([false, true]));
    let apart = halves(&whole, &simple);
    let off = [halves(&mixed, &whole)[0], halves(&mixed, &simple)[1]];
    println!("{apart:?} between the two, {off:?} off");
    assert!(apart[1] > 100, "the simple one has no shadows: {apart:?}");
    assert!(off[0] <= 2 && off[1] <= 2, "{off:?} pixels off");
}

/// **A `DrawDistance` in a split screen is each camera's own.** The first camera stands far from a
/// model drawn within ten metres, the second beside it: the second must see it. The frame's marks are
/// the first camera's, and both halves went by them.
#[test]
fn a_draw_distance_is_each_cameras_own() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut draw = |eyes: [Vec3; 2], range: Option<DrawDistance>| {
        let (mut world, model, _) = split(&renderer, eyes);
        if let Some(range) = range {
            world.add_component(model, range);
        }
        picture(&mut renderer, &mut world);
        picture(&mut renderer, &mut world)
    };
    let within = Some(DrawDistance::within(10.0));
    let nowhere = Some(DrawDistance::beyond(1000.0));
    for (eyes, near) in [
        ([Vec3::Z * 12.0, Vec3::ZERO], 1),
        ([Vec3::ZERO, Vec3::Z * 12.0], 0),
    ] {
        let (always, never) = (draw(eyes, None), draw(eyes, nowhere));
        let ranged = draw(eyes, within);
        let there = halves(&always, &never);
        let (as_shown, as_hidden) = (halves(&ranged, &always), halves(&ranged, &never));
        println!("{there:?}: {as_shown:?} off shown, {as_hidden:?} off hidden");
        if cfg!(gizmo_forward_only) {
            assert!(as_shown[near] < there[near] / 2, "the near one sees it");
            continue;
        }
        assert!(there[near] > 300);
        assert!(as_shown[near] <= 2, "the near one sees it");
        assert!(as_hidden[1 - near] <= 2, "the far one does not");
    }
}

/// **A hidden decal paints nothing**, nor one on something hidden: a hidden car's number stayed on the
/// road under it.
#[test]
fn a_hidden_decal_paints_nothing() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(renderer) = renderer() else {
        return;
    };
    let (mut world, model, _) = split(&renderer, [Vec3::ZERO; 2]);
    let count = |world: &World| super::collect_decals(world, Vec3::ZERO).0.len();
    assert_eq!(count(&world), 1);
    world.add_component(model, IsHidden);
    assert_eq!(count(&world), 0, "its parent is hidden");
}
