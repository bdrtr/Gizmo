//! A material drawn once (`Material::drawn_once`) writes its depth in the G-buffer pass, with no
//! prepass, and draws the same picture.

use super::instance_set_render_tests::{compare, picture, renderer};
use crate::bundles::{CameraBundle, DirectionalLightBundle};
use crate::core::World;
use crate::math::{Quat, Vec3, Vec4};
use crate::physics::components::{GlobalTransform, Transform};
use crate::renderer::asset::AssetManager;
use crate::renderer::components::{
    CompactInstance, Material, MaterialType, Mesh, MeshData, MeshInstances, MeshRenderer,
};
use crate::renderer::Renderer;

/// What is drawn: a floor, a ball and a cube through it, and a set of balls, each with its material
/// made by `made` from a lit one of its colour.
fn scene(renderer: &Renderer, made: &dyn Fn(Material, usize) -> Material) -> World {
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
    let lit = |colour: Vec4, which: usize| {
        made(
            Material::new(texture.clone()).with_pbr(colour, 0.5, 0.0),
            which,
        )
    };
    let cube = AssetManager::create_cube(&renderer.device);
    let ball = assets
        .mesh_from_data(&renderer.device, &MeshData::sphere(1.0, 16, 24))
        .unwrap();
    let mut add = |mesh: &Mesh, material: Material, at: Transform| {
        world.spawn_bundle((
            at,
            GlobalTransform::default(),
            mesh.clone(),
            material,
            MeshRenderer::new(),
        ))
    };
    let floor = Transform::new(Vec3::new(0.0, -2.0, -5.0)).with_scale(Vec3::new(6.0, 0.2, 4.0));
    add(&cube, lit(Vec4::new(0.8, 0.8, 0.8, 1.0), 0), floor);
    let at = Transform::new(Vec3::new(-0.6, 0.0, -4.5));
    add(&ball, lit(Vec4::new(0.9, 0.4, 0.2, 1.0), 1), at);
    let through = Transform::new(Vec3::new(-0.2, 0.2, -4.8))
        .with_rotation(Quat::from_rotation_y(0.6) * Quat::from_rotation_x(0.3))
        .with_scale(Vec3::new(1.6, 0.5, 0.7));
    add(&cube, lit(Vec4::new(0.2, 0.5, 0.9, 1.0), 2), through);
    let copies: Vec<CompactInstance> = (0..12)
        .map(|k| {
            let k = k as f32;
            let at = Vec3::new(0.3 * k - 1.2, 0.6 + 0.15 * (k * 1.7).sin(), -0.25 * k);
            let colour = Vec3::new(0.3 + 0.05 * k, 0.8, 0.5);
            CompactInstance::new(Vec3::splat(0.35), Quat::IDENTITY, at).with_color(colour)
        })
        .collect();
    let set = add(
        &ball,
        lit(Vec4::ONE, 3),
        Transform::new(Vec3::new(0.8, -0.4, -5.0)),
    );
    world.add_component(set, MeshInstances::compact(copies));
    world.spawn_bundle(DirectionalLightBundle::default());
    world.spawn_bundle(CameraBundle {
        position: Vec3::ZERO,
        yaw: -std::f32::consts::FRAC_PI_2,
        primary: true,
        ..Default::default()
    });
    world
}

/// **The same picture, drawn once.** Every kind of material that is drawn through the G-buffer, all of
/// the scene drawn once or a part of it, against the same with a prepass: to the byte. A floor, a ball,
/// a cube through the ball and a set of balls in front of each other, so that what is nearest is what
/// the depth decided.
#[test]
fn what_is_drawn_once_is_drawn_as_it_is_with_a_prepass() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let surface = renderer
        .add_surface_material(
            "smoother",
            "#import gizmo::surface::{Surface, SurfaceInput}\n\
             #import gizmo::material::{standard_surface}\n\
             fn material_surface(input: SurfaceInput) -> Surface {\n\
                 var surface = standard_surface(input);\n\
                 surface.roughness = 0.3;\n\
                 return surface;\n\
             }\n",
        )
        .expect("composes");
    type Made = Box<dyn Fn(Material, usize) -> Material>;
    let kinds: Vec<(&str, Made)> = vec![
        ("lit", Box::new(|m, _| m)),
        ("two-sided", Box::new(|m, _| m.with_double_sided(true))),
        ("cut out", Box::new(|m, _| m.with_alpha_cutoff(0.5))),
        (
            "a game's surface",
            Box::new(move |mut m, _| {
                m.material_type = MaterialType::CustomSurface(surface);
                m
            }),
        ),
    ];
    for (what, made) in &kinds {
        let mut draw = |once: &dyn Fn(usize) -> bool| {
            let mut world = scene(&renderer, &|m, k| made(m, k).with_drawn_once(once(k)));
            picture(&mut renderer, &mut world)
        };
        let before = draw(&|_| false);
        for (part, once) in [
            ("all of it", &(|_| true) as &dyn Fn(usize) -> bool),
            ("the ball and the set", &|k| k == 1 || k == 3),
            ("the floor and the cube", &|k| k == 0 || k == 2),
        ] {
            let (worst, off) = compare(&before, &draw(once));
            assert_eq!((worst, off), (0, 0), "{what}, {part} drawn once");
        }
        let empty = {
            let mut world = World::new();
            world.spawn_bundle(CameraBundle {
                position: Vec3::ZERO,
                yaw: -std::f32::consts::FRAC_PI_2,
                primary: true,
                ..Default::default()
            });
            picture(&mut renderer, &mut world)
        };
        let shown = compare(&before, &empty).1;
        assert!(shown > 2000, "{what}: {shown} pixels are of the scene");
    }
}

/// **It is drawn once.** Two copies of a cube in one place, red then green: the prepass lays their
/// depth, and the G-buffer pass then takes both, the last over the first; drawn once, the first writes
/// its depth and the second, no nearer, is not drawn. So the picture shows which way it went. The
/// forward-only path, with neither a prepass nor a G-buffer, draws it as it draws everything else.
#[test]
fn what_is_drawn_once_has_no_prepass() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let deferred = renderer.deferred.is_some();
    let mut colour_in_the_middle = |once: bool| {
        let mut world = World::new();
        let mut assets = AssetManager::new();
        let texture = assets.create_white_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
        );
        let set = world.spawn_bundle((
            Transform::new(Vec3::new(0.0, 0.0, -4.0)),
            GlobalTransform::default(),
            AssetManager::create_cube(&renderer.device),
            Material::new(texture)
                .with_pbr(Vec4::ONE, 0.5, 0.0)
                .with_drawn_once(once),
            MeshRenderer::new(),
        ));
        let one =
            |colour| CompactInstance::new(Vec3::ONE, Quat::IDENTITY, Vec3::ZERO).with_color(colour);
        let both = vec![one(Vec3::new(1.0, 0.0, 0.0)), one(Vec3::new(0.0, 1.0, 0.0))];
        world.add_component(set, MeshInstances::compact(both));
        world.spawn_bundle(DirectionalLightBundle::default());
        world.spawn_bundle(CameraBundle {
            position: Vec3::ZERO,
            yaw: -std::f32::consts::FRAC_PI_2,
            primary: true,
            ..Default::default()
        });
        let picture = picture(&mut renderer, &mut world);
        let middle = super::instance_set_render_tests::SIZE as usize / 2;
        let at = (middle * super::instance_set_render_tests::SIZE as usize + middle) * 4;
        [picture[at], picture[at + 1]]
    };
    let [red, green] = colour_in_the_middle(false);
    assert!(
        green > red,
        "with a prepass, the last copy: {red} red, {green} green"
    );
    let [red, green] = colour_in_the_middle(true);
    match deferred {
        true => assert!(
            red > green,
            "drawn once, the first: {red} red, {green} green"
        ),
        false => assert!(green > red, "forward, the last: {red} red, {green} green"),
    }
}
