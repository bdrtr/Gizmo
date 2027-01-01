//! A live `IrradianceVolume` holds the light the scene bounces as a bake does, and goes on holding it as the
//! lights, the scene and the camera move.
#![cfg(not(gizmo_forward_only))]

use super::instance_set_render_tests::{compare, picture, renderer};
use crate::bundles::CameraBundle;
use crate::core::{Entity, World};
use crate::math::{Quat, Vec3};
use crate::physics::components::{GlobalTransform, Transform};
use crate::renderer::asset::AssetManager;
use crate::renderer::components::{
    DirectionalLight, LightRole, Material, MeshRenderer, PointLight,
};
use crate::renderer::irradiance::IrradianceVolume;
use crate::renderer::Renderer;

fn slab(world: &mut World, renderer: &Renderer, at: Vec3, half: Vec3, colour: Vec3) -> Entity {
    let white = AssetManager::new().create_white_texture(
        &renderer.device,
        &renderer.queue,
        &renderer.scene.texture_bind_group_layout,
    );
    world.spawn_bundle((
        Transform::new(at).with_scale(half),
        GlobalTransform::default(),
        AssetManager::create_cube(&renderer.device),
        Material::new(white)
            .with_pbr(colour.extend(1.0), 1.0, 0.0)
            .with_reflectance(0.0),
        MeshRenderer::new(),
    ))
}

const RED: Vec3 = Vec3::new(0.9, 0.05, 0.05);

/// A white floor and, `x` along it, a red wall the sun shines on from the floor's side. The camera is over the
/// floor before the wall looking straight down, and does not see the wall.
fn red_wall(world: &mut World, renderer: &Renderer, x: f32) -> Entity {
    slab(
        world,
        renderer,
        Vec3::new(x - 2.5, 1.5, 0.0),
        Vec3::new(0.1, 1.5, 3.0),
        RED,
    )
}

fn scene(renderer: &Renderer) -> (World, Entity, Entity, Entity) {
    let mut world = World::new();
    let floor = Vec3::new(60.0, 0.2, 20.0);
    slab(
        &mut world,
        renderer,
        Vec3::Y * -0.2,
        floor,
        Vec3::splat(0.8),
    );
    let wall = red_wall(&mut world, renderer, 0.0);
    let shines = Vec3::new(-1.0, -0.6, 0.0).normalize();
    let sun = world.spawn_bundle((
        Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(Vec3::NEG_Z, shines)),
        GlobalTransform::default(),
        DirectionalLight::new(Vec3::ONE, 3.0, LightRole::Sun),
    ));
    let camera = world.spawn_bundle(CameraBundle {
        position: over(0.0),
        pitch: -std::f32::consts::FRAC_PI_2 + 0.01,
        primary: true,
        ..Default::default()
    });
    (world, wall, sun, camera)
}

fn over(x: f32) -> Vec3 {
    Vec3::new(x + 0.2, 3.5, 0.0)
}

fn volume() -> IrradianceVolume {
    let half = Vec3::new(3.0, 1.0, 3.0);
    IrradianceVolume::new(Vec3::Y - half, Vec3::Y + half, [3, 2, 3])
}

/// The mean red − blue of the picture: how much of the wall's light the floor takes.
fn tint(picture: &[u8]) -> f32 {
    let of = |p: &[u8; 4]| f32::from(p[0]) - f32::from(p[2]);
    picture.as_chunks::<4>().0.iter().map(of).sum::<f32>() / (picture.len() / 4) as f32
}

fn frames(renderer: &mut Renderer, world: &mut World, count: usize) -> f32 {
    (0..count).fold(0.0, |_, _| tint(&picture(renderer, world)))
}

/// The light the probe 0.4 m before the wall has from its side and from the other.
fn by_the_wall(renderer: &Renderer) -> (Vec3, Vec3) {
    let irradiance = renderer.irradiance().expect("the deferred path");
    let probe = irradiance.read_probes(&renderer.device, &renderer.queue)[6];
    (probe.evaluate(Vec3::NEG_X), probe.evaluate(Vec3::X))
}

/// Lit from its surfaces, a probe has the light a bake of it has, and a little over: a bake is one bounce.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_live_volume_holds_what_a_bake_of_it_does() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (mut world, ..) = scene(&renderer);
    let plain = frames(&mut renderer, &mut world, 1);
    let held = world.spawn_bundle((volume(),));
    let baked = (frames(&mut renderer, &mut world, 1), by_the_wall(&renderer));
    world
        .query_mut::<&mut IrradianceVolume>()
        .get_mut(held)
        .expect("it")
        .live = true;
    let live = (frames(&mut renderer, &mut world, 1), by_the_wall(&renderer));
    eprintln!("tint {plain:.2}; baked {baked:.3?}; live {live:.3?}");
    assert!(baked.0 > plain + 4.0, "the bake tints the floor");
    assert!(
        live.0 > baked.0 * 0.9 && live.0 < baked.0 * 1.5,
        "and so does the live one, in its first frame"
    );
    let ((baked_red, _), (red, open)) = (baked.1, live.1);
    assert!(
        red.x > baked_red.x * 0.9 && red.x < baked_red.x * 1.45,
        "the wall: {red:.3} against the bake's {baked_red:.3}"
    );
    // The open side is the sunlit floor, half of what a surface facing it sees: 0.8/π × 3 × 0.514 / 2, and
    // the sky's share of it, 0.03. (A bake has the floor's glint towards the probe besides.) Under it if the far
    // floor stands in its own shadow: 0.199.
    assert!(
        (0.215..0.25).contains(&open.y),
        "the floor, by its green: {open:.3}"
    );
    assert!(red.x - red.z > 0.4, "red from the wall's side: {red:.3}");
}

/// A sun that goes down and a lamp that is lit are in the light a few frames later, with nothing drawn again.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_live_volume_follows_the_lights() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (mut world, _, sun, _) = scene(&renderer);
    world.spawn_bundle((volume().with_live().with_captures_per_frame(0),));
    let lit = frames(&mut renderer, &mut world, 2);
    world
        .query_mut::<&mut DirectionalLight>()
        .get_mut(sun)
        .expect("it")
        .intensity = 0.0;
    let out = frames(&mut renderer, &mut world, 24);
    // A lamp before the wall, its light short of the floor the camera sees by its being white there.
    world.spawn_bundle((
        Transform::new(Vec3::new(-1.9, 1.0, 0.0)),
        GlobalTransform::default(),
        PointLight::new(Vec3::ONE, 3.0, 4.0),
    ));
    let lamp = frames(&mut renderer, &mut world, 24);
    eprintln!("tint: sun {lit:.2}, none {out:.2}, lamp {lamp:.2}");
    assert!(lit > out + 4.0, "the sun's went with it");
    assert!(lamp > out + 2.0, "and the lamp's came");
}

/// What shades the wall where the camera does not see it takes its light out of the volume, and a wall taken
/// away is gone from it once its probes have been drawn again.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_live_volume_sees_what_moves_out_of_sight() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (mut world, wall, ..) = scene(&renderer);
    let held = world.spawn_bundle((volume().with_live().with_captures_per_frame(0),));
    let lit = frames(&mut renderer, &mut world, 2);
    // High between the wall and the sun, and nowhere near the floor below the camera.
    let shade = slab(
        &mut world,
        &renderer,
        Vec3::new(5.1, 6.0, 0.0),
        Vec3::new(0.1, 1.9, 6.0),
        Vec3::splat(0.5),
    );
    let shaded = frames(&mut renderer, &mut world, 24);
    world.despawn(shade);
    let again = frames(&mut renderer, &mut world, 24);
    world.despawn(wall);
    let unseen = frames(&mut renderer, &mut world, 24);
    world
        .query_mut::<&mut IrradianceVolume>()
        .get_mut(held)
        .expect("it")
        .captures_per_frame = 12;
    let gone = frames(&mut renderer, &mut world, 40);
    eprintln!("tint: {lit:.2}, shaded {shaded:.2}, again {again:.2}; wall gone {unseen:.2}, seen to be {gone:.2}");
    assert!(shaded < lit * 0.6, "a shadow falls on the wall");
    assert!((again - lit).abs() < lit * 0.1, "and lifts");
    assert!(gone < lit * 0.3, "the wall is gone");
}

/// A volume that goes with the camera lights the next wall the camera comes to, fills in a few probes a frame, and
/// lights nothing past its faces.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_live_volume_goes_with_the_camera() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (mut world, _, _, camera) = scene(&renderer);
    red_wall(&mut world, &renderer, 30.0);
    let go = |world: &mut World, x: f32| {
        world
            .query_mut::<&mut Transform>()
            .get_mut(camera)
            .expect("it")
            .position = over(x);
    };
    let plain = frames(&mut renderer, &mut world, 1);
    let around = IrradianceVolume::around_camera(Vec3::splat(8.0), [6, 6, 6]);
    world.spawn_bundle((around.with_captures_per_frame(12),));
    let first = frames(&mut renderer, &mut world, 1);
    // Half way to the next wall there is none, and none of the last one's light.
    go(&mut world, 15.0);
    let between = frames(&mut renderer, &mut world, 120);
    for step in 1..=60 {
        go(&mut world, 15.0 + step as f32 * 0.25);
        frames(&mut renderer, &mut world, 1);
    }
    let walked = frames(&mut renderer, &mut world, 60);
    go(&mut world, 30.0);
    eprintln!("tint: {plain:.2}, first {first:.2}, between {between:.2}, second {walked:.2}");
    assert!(first > plain + 4.0, "the first wall's light");
    assert!((between - plain).abs() < 1.5, "none between");
    assert!(
        (walked - first).abs() < first * 0.15,
        "the second's, as the first's"
    );
}

/// Light where a volume that goes with the camera ends is none, and another volume's where there is one.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_live_volume_ends_where_it_ends() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (mut world, ..) = scene(&renderer);
    let plain = picture(&mut renderer, &mut world);
    // A small one high over the floor: the picture is all outside it.
    let far = IrradianceVolume::around_camera(Vec3::splat(1.0), [2, 2, 2]);
    let small = world.spawn_bundle((far,));
    let outside = picture(&mut renderer, &mut world);
    assert!(compare(&plain, &outside).0 <= 1, "nothing past its faces");
    world.spawn_bundle((volume(),));
    let both = picture(&mut renderer, &mut world);
    world.despawn(small);
    let alone = picture(&mut renderer, &mut world);
    assert!(
        compare(&both, &alone).0 <= 1,
        "a baked one's as if it were alone"
    );
    assert!(tint(&alone) > tint(&plain) + 4.0, "which is some");
}
