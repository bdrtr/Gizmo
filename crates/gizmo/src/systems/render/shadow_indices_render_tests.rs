//! A shadow map draws a mesh by its shadow indices (`Mesh::shadow_first_index`) as it would by its own.

use super::instance_set_render_tests::{compare, picture, renderer};
use crate::bundles::{CameraBundle, DirectionalLightBundle, PointLightBundle};
use crate::core::World;
use crate::math::{Quat, Vec3, Vec4};
use crate::physics::components::{GlobalTransform, Transform};
use crate::renderer::asset::AssetManager;
use crate::renderer::components::{Material, Mesh, MeshRenderer, ShadowCasting};
use crate::renderer::frame_uniforms::Wind;
use crate::renderer::gpu_types::Vertex;
use crate::renderer::Renderer;

/// What of an instance a shadow could read beside its vertices' places.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Is {
    Plain,
    Mirrored,
    Swaying,
    Cut,
}

/// A wavy sheet standing on its edge, each of its triangles with a normal and a piece of the texture of its
/// own: what its shadow is by one vertex a place, if the shadow read either, would be another.
fn sheet() -> Vec<Vertex> {
    const N: i32 = 12;
    let at = |i: i32, j: i32| {
        let (x, y) = (i as f32 / N as f32 - 0.5, j as f32 / N as f32 - 0.5);
        Vec3::new(x, y, 0.15 * (9.0 * x).sin() * (7.0 * y).cos())
    };
    let mut vertices = Vec::new();
    for i in 0..N {
        for j in 0..N {
            for (t, corners) in [[(0, 0), (1, 0), (1, 1)], [(0, 0), (1, 1), (0, 1)]]
                .into_iter()
                .enumerate()
            {
                let p = corners.map(|(x, y)| at(i + x, j + y));
                let normal = (p[1] - p[0]).cross(p[2] - p[0]).normalize();
                let half = ((i + j) % 2) as f32 * 0.5;
                for (p, (u, _)) in p.into_iter().zip(corners) {
                    vertices.push(Vertex {
                        position: p.to_array(),
                        normal: normal.to_array(),
                        tex_coords: [half + 0.1 + 0.2 * u as f32, 0.25 + 0.5 * t as f32],
                        ..Vertex::default()
                    });
                }
            }
        }
    }
    vertices
}

/// The sheet, drawn so, before a wall and over a floor that a lamp and the sun shadow it on; its mesh's
/// shadow indices as `shadow` leaves them.
fn drawn(renderer: &mut Renderer, is: Is, shadow: impl FnOnce(&mut Mesh)) -> Vec<u8> {
    let mut world = World::new();
    let mut time = crate::core::time::Time::new();
    time.update(1.0 / 60.0);
    world.insert_resource(time);
    let white = renderer.create_white_texture();
    // Its left half clear, its right half solid.
    let halves = renderer.create_texture(&[255, 255, 255, 0, 255, 255, 255, 255], 2, 1);
    let mut mesh = Mesh::new_indexed(&renderer.device, &sheet(), Vec3::ZERO, "sheet".into());
    assert_eq!(
        mesh.shadow_first_index,
        Some(2 * mesh.index_count),
        "a sheet of hard corners has shadow indices"
    );
    shadow(&mut mesh);
    let material =
        |texture| Material::new(texture).with_pbr(Vec4::new(0.8, 0.8, 0.8, 1.0), 0.6, 0.0);
    let mut sheets = material(if is == Is::Cut { halves } else { white.clone() });
    if is == Is::Cut {
        sheets.alpha_cutoff = 0.5;
    }
    let mirror = if is == Is::Mirrored { -1.0 } else { 1.0 };
    world.spawn_bundle((
        Transform::new(Vec3::new(0.0, 0.0, -4.0))
            .with_rotation(Quat::from_rotation_y(0.5))
            .with_scale(Vec3::new(1.6 * mirror, 1.6, 1.6)),
        GlobalTransform::default(),
        mesh,
        sheets,
        MeshRenderer::new().with_sway(if is == Is::Swaying { 0.4 } else { 0.0 }),
    ));
    for (at, size) in [
        (Vec3::new(0.0, -1.2, -5.0), Vec3::new(8.0, 0.1, 8.0)),
        (Vec3::new(0.0, 0.0, -6.5), Vec3::new(8.0, 8.0, 0.1)),
    ] {
        world.spawn_bundle((
            Transform::new(at).with_scale(size),
            GlobalTransform::default(),
            AssetManager::create_cube(&renderer.device),
            material(white.clone()),
            MeshRenderer::new(),
        ));
    }
    renderer.set_wind(Some(Wind::new(0.4, 10.0)));
    world.spawn_bundle(DirectionalLightBundle::default());
    world.spawn_bundle(PointLightBundle {
        position: Vec3::new(-1.5, 1.4, -2.0),
        intensity: 20.0,
        casts_shadows: true,
        ..Default::default()
    });
    world.spawn_bundle(CameraBundle {
        position: Vec3::ZERO,
        yaw: -std::f32::consts::FRAC_PI_2,
        primary: true,
        ..Default::default()
    });
    picture(renderer, &mut world)
}

/// Under a lamp and the sun, plain, mirrored, swaying and cut, a sheet is the same picture to the byte
/// drawn by its shadow indices and without them; and it is by them that a plain one's shadow is drawn.
#[test]
fn the_same_shadow_by_fewer_vertices() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    for is in [Is::Plain, Is::Mirrored, Is::Swaying, Is::Cut] {
        let by_them = drawn(&mut renderer, is, |_| {});
        let without = drawn(&mut renderer, is, |mesh| mesh.shadow_first_index = None);
        assert_eq!(compare(&by_them, &without), (0, 0), "{is:?}");
        // Its own indices from the second on, whose threes are not its triangles: another shadow.
        let torn = drawn(&mut renderer, is, |mesh| {
            mesh.shadow_first_index = Some(1);
        });
        let (_, pixels) = compare(&by_them, &torn);
        assert_eq!(pixels > 100, is == Is::Plain, "{is:?}: {pixels} pixels");
    }
}

/// An unlit object casts nothing, and one that is there for its shadow alone casts what a lit one there
/// would, on screen and off it.
#[test]
fn an_unlit_object_kept_for_its_shadow_casts_it() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut drawn = |at: Vec3, unlit: bool, shadows: ShadowCasting| {
        let mut world = World::new();
        let white = renderer.create_white_texture();
        let lit = |texture| Material::new(texture).with_pbr(Vec4::ONE, 0.6, 0.0);
        let cube = AssetManager::create_cube(&renderer.device);
        world.spawn_bundle((
            Transform::new(Vec3::new(0.0, -1.2, -5.0)).with_scale(Vec3::new(8.0, 0.1, 8.0)),
            GlobalTransform::default(),
            cube.clone(),
            lit(white.clone()),
            MeshRenderer::new(),
        ));
        world.spawn_bundle((
            Transform::new(at).with_scale(Vec3::splat(0.5)),
            GlobalTransform::default(),
            cube,
            match unlit {
                true => Material::new(white.clone()).with_unlit(Vec4::ONE),
                false => lit(white.clone()),
            },
            MeshRenderer::new().with_shadows(shadows),
        ));
        world.spawn_bundle(DirectionalLightBundle {
            rotation: Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
            ..Default::default()
        });
        world.spawn_bundle(CameraBundle {
            position: Vec3::ZERO,
            yaw: -std::f32::consts::FRAC_PI_2,
            primary: true,
            ..Default::default()
        });
        picture(&mut renderer, &mut world)
    };
    for at in [Vec3::new(0.0, 0.0, -4.0), Vec3::new(0.0, 6.0, -4.0)] {
        let by_lit = drawn(at, false, ShadowCasting::Only);
        let by_unlit = drawn(at, true, ShadowCasting::Only);
        assert_eq!(compare(&by_lit, &by_unlit), (0, 0), "at {at}");
        let none = drawn(at, true, ShadowCasting::Off);
        let (_, shadow) = compare(&by_unlit, &none);
        // (Off drawn is on screen at the first of the two: there it is the cube that differs.)
        assert!(shadow > 50, "at {at}: {shadow} pixels");
    }
    let above = Vec3::new(0.0, 6.0, -4.0);
    let (on, off) = (
        drawn(above, true, ShadowCasting::On),
        drawn(above, true, ShadowCasting::Off),
    );
    assert_eq!(compare(&on, &off), (0, 0), "an unlit one drawn casts none");
}
