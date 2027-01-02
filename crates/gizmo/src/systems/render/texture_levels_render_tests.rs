//! Textures held by the levels that are seen (`Renderer::set_texture_levels`) are the picture that whole ones are.

use super::instance_set_render_tests::{compare, picture, renderer};
use crate::bundles::{CameraBundle, DirectionalLightBundle};
use crate::core::World;
use crate::math::{Quat, Vec3, Vec4};
use crate::physics::components::{GlobalTransform, Transform};
use crate::renderer::components::{Material, MaterialMaps, Mesh, MeshRenderer};
use crate::renderer::gpu_types::Vertex;
use crate::renderer::Renderer;

const SIDE: u32 = 1024;

/// A PNG the renderer finds by `name`.
fn embed(renderer: &Renderer, name: &str, texel: impl Fn(u32, u32) -> [u8; 4]) {
    let picture = image::RgbaImage::from_fn(SIDE, SIDE, |x, y| image::Rgba(texel(x, y)));
    let mut png = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("a PNG");
    renderer
        .asset_manager
        .write()
        .unwrap_or_else(|p| p.into_inner())
        .embed_asset(name, png.into_inner());
}

/// A wall two metres across, a texture with every map on it, `off` metres from the camera.
fn wall(renderer: &Renderer, off: f32) -> World {
    let wave = |v: u32, n: u32| ((v as f32 / n as f32).sin() * 60.0 + 128.0) as u8;
    embed(renderer, "levels/base.png", |x, y| {
        [wave(x, 3), wave(y, 4), wave(x + y, 9), 255]
    });
    embed(renderer, "levels/normal.png", |x, y| {
        [wave(x, 5), wave(y, 5), 230, 255]
    });
    embed(renderer, "levels/rough.png", |x, y| {
        [255, wave(x + 2 * y, 7), 0, 255]
    });
    embed(renderer, "levels/occlusion.png", |x, _| {
        [wave(x, 11), 0, 0, 255]
    });
    embed(renderer, "levels/height.png", |x, y| {
        [wave(x, 40) / 2 + wave(y, 30) / 2; 4]
    });
    let maps = MaterialMaps::default()
        .with_normal("levels/normal.png", 1.0)
        .with_metallic_roughness("levels/rough.png")
        .with_occlusion("levels/occlusion.png", 1.0)
        .with_height("levels/height.png", 0.02);
    let group = renderer
        .asset_manager
        .write()
        .unwrap_or_else(|p| p.into_inner())
        .load_material(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
            Some("levels/base.png"),
            &maps,
        );
    let corner = |x: f32, y: f32| Vertex {
        position: [x, y, 0.0],
        normal: [0.0, 0.0, 1.0],
        tangent: [1.0, 0.0, 0.0, 1.0],
        tex_coords: [x * 0.5 + 0.5, 0.5 - y * 0.5],
        ..Vertex::default()
    };
    let (a, b, c, d) = (
        corner(-1.0, -1.0),
        corner(1.0, -1.0),
        corner(1.0, 1.0),
        corner(-1.0, 1.0),
    );
    let corners = [a, b, c, a, c, d];
    let mesh = Mesh::new_indexed(&renderer.device, &corners, Vec3::ZERO, "wall".into());
    assert!((mesh.uv_per_metre - 0.5).abs() < 1.0e-3);
    let mut world = World::new();
    let mut time = crate::core::time::Time::new();
    time.update(1.0 / 60.0);
    world.insert_resource(time);
    world.spawn_bundle((
        Transform::new(Vec3::ZERO),
        GlobalTransform::default(),
        mesh,
        Material::new(group).with_pbr(Vec4::ONE, 1.0, 0.0),
        MeshRenderer::new(),
    ));
    let way = Vec3::new(-0.3, -0.5, -1.0).normalize();
    world.spawn_bundle(DirectionalLightBundle {
        rotation: Quat::from_rotation_arc(Vec3::NEG_Z, way),
        ..Default::default()
    });
    world.spawn_bundle(CameraBundle {
        position: Vec3::new(0.0, 0.0, off),
        yaw: -std::f32::consts::FRAC_PI_2,
        pitch: 0.0,
        primary: true,
        ..Default::default()
    });
    crate::systems::render::ensure_global_transforms(&mut world);
    world
}

/// **What is drawn over the levels that are seen is what is drawn over all of them**, near and far; and from far off
/// less than a quarter of them is held.
#[test]
fn a_wall_is_the_same_picture_by_the_levels_that_are_seen() {
    let _gpu = crate::test_gpu::gpu_lock();
    for off in [0.12, 0.8, 6.0] {
        let Some(mut whole) = renderer() else {
            return;
        };
        let mut world = wall(&whole, off);
        let expected = picture(&mut whole, &mut world);
        let Some(mut held) = renderer() else {
            return;
        };
        if !held.set_texture_levels(true) {
            eprintln!("skipping: no BC");
            return;
        }
        let mut world = wall(&held, off);
        let first = picture(&mut held, &mut world);
        let mut drawn = Vec::new();
        for frame in 0..600 {
            drawn = picture(&mut held, &mut world);
            let levels = held.texture_levels().expect("asked for");
            if frame > 3 * crate::renderer::texture_levels::ROUND && levels.settled() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let usage = held.texture_levels().expect("asked for").usage();
        let (worst, pixels) = compare(&expected, &drawn);
        assert!(
            worst <= 1,
            "{off} m off: {pixels} pixels another, by {worst}; {usage:?}"
        );
        // (The base, the normals, and what the other three were drawn into.)
        assert!(usage.textures >= 3, "{usage:?}");
        match off {
            o if o < 0.2 => {
                assert!(usage.held > usage.whole / 2, "{usage:?}");
                assert!(
                    compare(&expected, &first).1 > 100,
                    "the small ones show no difference: the test does not see one"
                );
            }
            o if o > 5.0 => assert!(usage.held < usage.whole / 4, "{usage:?}"),
            _ => {}
        }
    }
}
