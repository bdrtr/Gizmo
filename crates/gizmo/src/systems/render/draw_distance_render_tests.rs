//! A `DrawDistance`'s crossfade on a GPU: a pair in it splits the picture between them.

use super::instance_set_render_tests::{compare, picture, renderer};
use crate::bundles::{CameraBundle, DirectionalLightBundle, PointLightBundle};
use crate::core::hierarchy::HierarchyExt;
use crate::core::World;
use crate::math::{Quat, Vec3, Vec4};
use crate::physics::components::{GlobalTransform, Transform};
use crate::renderer::asset::AssetManager;
use crate::renderer::components::{DrawDistance, Material, MeshRenderer};
use crate::renderer::Renderer;

/// A cube with a lamp below it for each of `models`, its colour and its range, over a floor the sun and
/// the lamp shadow it on; four metres from the camera.
fn drawn(renderer: &mut Renderer, models: &[(Vec4, Option<DrawDistance>)]) -> Vec<u8> {
    let mut world = World::new();
    let white = renderer.create_white_texture();
    let lit = |colour| Material::new(white.clone()).with_pbr(colour, 0.6, 0.0);
    let cube = AssetManager::create_cube(&renderer.device);
    world.spawn_bundle((
        Transform::new(Vec3::new(0.0, -1.2, -5.0)).with_scale(Vec3::new(8.0, 0.1, 8.0)),
        GlobalTransform::default(),
        cube.clone(),
        lit(Vec4::ONE),
        MeshRenderer::new(),
    ));
    for &(colour, range) in models {
        let model = world.spawn_bundle((
            Transform::new(Vec3::new(0.0, 0.0, -4.0)).with_rotation(Quat::from_rotation_y(0.5)),
            GlobalTransform::default(),
        ));
        let part = world.spawn_bundle((
            Transform::new(Vec3::ZERO).with_scale(Vec3::splat(0.5)),
            GlobalTransform::default(),
            cube.clone(),
            lit(colour),
            MeshRenderer::new(),
        ));
        let lamp = world.spawn_bundle(PointLightBundle {
            position: Vec3::new(-1.5, 1.4, 1.5),
            intensity: 20.0,
            casts_shadows: true,
            ..Default::default()
        });
        world.add_child(model, part);
        world.add_child(model, lamp);
        if let Some(range) = range {
            world.add_component(model, range);
        }
    }
    world.spawn_bundle(DirectionalLightBundle::default());
    world.spawn_bundle(CameraBundle {
        position: Vec3::ZERO,
        yaw: -std::f32::consts::FRAC_PI_2,
        primary: true,
        ..Default::default()
    });
    super::ensure_global_transforms(&mut world);
    super::keep_draw_distances(&mut world, Vec3::ZERO);
    picture(renderer, &mut world)
}

/// Two of the same model in the middle of a crossfade are the picture of one: every pixel is one's or
/// the other's, and their lamps light it as one lamp does. Of a red and a blue one, both are in it.
#[test]
fn a_pair_in_a_crossfade_is_one_model() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (red, blue) = (
        Vec4::new(1.0, 0.05, 0.05, 1.0),
        Vec4::new(0.05, 0.05, 1.0, 1.0),
    );
    let near = Some(DrawDistance::within(4.0).with_crossfade(2.0));
    let far = Some(DrawDistance::beyond(4.0).with_crossfade(2.0));
    let one = drawn(&mut renderer, &[(red, None)]);
    let pair = drawn(&mut renderer, &[(red, near), (red, far)]);
    let (worst, differing) = compare(&one, &pair);
    println!("one and a pair: worst {worst}, {differing} pixels");
    let both = drawn(&mut renderer, &[(red, near), (blue, far)]);
    let count = |of: usize, not: usize| {
        let pixels = both.chunks(4);
        pixels.filter(|p| p[of] > p[not].saturating_add(30)).count()
    };
    let (reds, blues) = (count(0, 2), count(2, 0));
    println!("{reds} red, {blues} blue");
    assert!(reds > 50 && blues > 50, "{reds} red, {blues} blue");
    assert!(
        reds.abs_diff(blues) * 4 < reds + blues,
        "{reds} red, {blues} blue"
    );
    assert!(differing < 40, "{differing} pixels, worst {worst}");
}
