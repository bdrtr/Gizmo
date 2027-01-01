//! A surface with a height map (`MaterialMaps::height`) is seen where the map puts it, not where its mesh is.

use super::instance_set_render_tests::{picture, renderer};
use crate::bundles::{CameraBundle, DirectionalLightBundle};
use crate::core::World;
use crate::math::{Quat, Vec3, Vec4};
use crate::physics::components::{GlobalTransform, Transform};
use crate::renderer::components::{Material, MaterialMaps, Mesh, MeshRenderer};
use crate::renderer::gpu_types::Vertex;
use crate::renderer::Renderer;

/// How deep the height maps here are, metres.
const DEEP: f32 = 0.1;

/// Writes the pictures the surfaces here are made of: `patches`, bright squares to see a shift by; `low`, a
/// height map black all over; `step`, white on its left half and black on its right.
fn write_textures(renderer: &Renderer) {
    const N: u32 = 64;
    let image = |f: &dyn Fn(u32, u32) -> [u8; 3]| -> Vec<u8> {
        (0..N * N)
            .flat_map(|i| {
                let [r, g, b] = f(i % N, i / N);
                [r, g, b, 255]
            })
            .collect()
    };
    let patches = image(&|x, y| match ((x / 16) % 2, (y / 16) % 2) {
        (0, 0) => [230, 40, 30],
        (1, 0) => [30, 200, 50],
        (0, 1) => [40, 60, 220],
        _ => [230, 220, 200],
    });
    renderer
        .write_picture_texture("patches", &patches, N, N)
        .expect("patches");
    for (key, data) in [
        ("low", image(&|_, _| [0; 3])),
        ("step", image(&|x, _| [if x < N / 2 { 255 } else { 0 }; 3])),
    ] {
        renderer.write_data_texture(key, &data, N, N).expect(key);
    }
}

fn look(renderer: &Renderer, base: Option<&str>, maps: &MaterialMaps) -> Material {
    let group = renderer
        .asset_manager
        .write()
        .unwrap_or_else(|p| p.into_inner())
        .load_material(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
            base,
            maps,
        );
    Material::new(group)
        .with_pbr(Vec4::new(0.8, 0.8, 0.8, 1.0), 1.0, 0.0)
        .with_double_sided(true)
}

/// A floor four metres across, its texture two metres wide, as `place` has it, lit along `sun` and seen from
/// `eye` looking down by `pitch`.
fn floor(
    renderer: &mut Renderer,
    look: Material,
    place: Transform,
    sun: Vec3,
    (eye, pitch): (Vec3, f32),
) -> Vec<u8> {
    let corner = |x: f32, z: f32| Vertex {
        position: [x * 2.0, 0.0, z * 2.0],
        normal: [0.0, 1.0, 0.0],
        tangent: [1.0, 0.0, 0.0, 1.0],
        tex_coords: [x, z],
        ..Vertex::default()
    };
    let (a, b, c, d) = (
        corner(-1.0, -1.0),
        corner(-1.0, 1.0),
        corner(1.0, 1.0),
        corner(1.0, -1.0),
    );
    let mesh = Mesh::new_indexed(
        &renderer.device,
        &[a, b, c, a, c, d],
        Vec3::ZERO,
        "floor".into(),
    );
    let mut world = World::new();
    let mut time = crate::core::time::Time::new();
    time.update(1.0 / 60.0);
    world.insert_resource(time);
    world.spawn_bundle((
        place,
        GlobalTransform::default(),
        mesh,
        look,
        MeshRenderer::new(),
    ));
    world.spawn_bundle(DirectionalLightBundle {
        rotation: Quat::from_rotation_arc(Vec3::NEG_Z, sun.normalize()),
        ..Default::default()
    });
    world.spawn_bundle(CameraBundle {
        position: eye,
        yaw: -std::f32::consts::FRAC_PI_2,
        pitch,
        primary: true,
        ..Default::default()
    });
    crate::systems::render::ensure_global_transforms(&mut world);
    picture(renderer, &mut world)
}

/// How many pixels of two pictures are plainly others.
fn others(a: &[u8], b: &[u8]) -> usize {
    let pairs = a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0);
    pairs
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 40))
        .count()
}

/// **A height map black all over is the surface `height_depth` metres lower**, to the eye: whatever the texture's
/// tiling and turning, the instance's scale or a mirrored one, in the G-buffer and drawn forward.
#[test]
fn a_black_height_map_is_the_surface_that_much_lower() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    write_textures(&renderer);
    // (An offset, so that the floor without a height map is read through the same sampler as the one with.)
    let plain = MaterialMaps::default().with_uv_transform([1.0, 1.0], 0.0, [0.1, 0.0]);
    let turned = MaterialMaps::default().with_uv_transform([1.5, 0.75], 0.5, [0.2, 0.1]);
    let at = Transform::new(Vec3::ZERO);
    for (what, maps, place, forward) in [
        ("as it is", &plain, at, false),
        ("tiled and turned", &turned, at, false),
        (
            "stretched",
            &plain,
            at.with_scale(Vec3::new(1.5, 1.0, 0.7)),
            false,
        ),
        (
            "mirrored",
            &plain,
            at.with_scale(Vec3::new(-1.0, 1.0, 1.0)),
            false,
        ),
        ("forward", &turned, at, true),
    ] {
        // (The floor fills the picture: its outline stays where the mesh is.)
        let seen = (Vec3::new(0.0, 0.9, 0.5), -1.05);
        let mut drawn = |maps: &MaterialMaps, lower: f32| {
            let mut look = look(&renderer, Some("patches"), maps);
            look.is_transparent = forward;
            let mut place = place;
            place.position.y -= lower;
            floor(&mut renderer, look, place, Vec3::new(0.3, -1.0, -0.2), seen)
        };
        // (What a renderer draws first of all is drawn before its sky is baked.)
        drawn(maps, 0.0);
        let sunk = drawn(&maps.clone().with_height("low", DEEP), 0.0);
        let lower = drawn(maps, DEEP);
        let flat = drawn(maps, 0.0);
        let (off, moved) = (others(&sunk, &lower), others(&flat, &lower));
        eprintln!(
            "{what}: {off} pixels are others than the lowered floor's; the flat one's {moved}"
        );
        assert!(
            moved > 500,
            "{what}: the lowered floor looks like the flat one"
        );
        assert!(off * 12 < moved, "{what}: {off} pixels off, of {moved}");
        // And a height map of no depth is none.
        let none = drawn(&maps.clone().with_height("low", 0.0), 0.0);
        assert_eq!(others(&none, &flat), 0, "{what}: of no depth");
    }
}

/// **A crest throws the sun's shadow into the hollow beside it**, on the side away from the sun and no other, in the
/// G-buffer and drawn forward — and leaves the surface its tint (RT4 carries both).
#[test]
fn a_crest_shades_the_hollow_beside_it() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    write_textures(&renderer);
    // A metre of crest and a metre of hollow, the edge under the camera: u = 0.5 at x = 0.
    let maps = MaterialMaps::default()
        .with_uv_transform([1.0, 1.0], 0.0, [0.5, 0.0])
        .with_height("step", DEEP);
    for forward in [false, true] {
        let mut drawn = |sun: Vec3| {
            let mut look = look(&renderer, None, &maps);
            look.is_transparent = forward;
            look.specular_tint = Vec3::new(1.0, 0.35, 0.2);
            let seen = (Vec3::new(0.0, 0.5, 0.0), -1.55);
            floor(&mut renderer, look, Transform::new(Vec3::ZERO), sun, seen)
        };
        let over_the_crest = drawn(Vec3::new(1.0, -1.0, 0.0));
        let into_the_hollow = drawn(Vec3::new(-1.0, -1.0, 0.0));
        let side = (over_the_crest.len() as f64 / 4.0).sqrt() as usize;
        // The middle row: how bright it is `metres` right of the edge, at the hollow's depth.
        let bright = |picture: &[u8], metres: f32| {
            let fov = CameraBundle::default().fov;
            let half = (0.5 + DEEP) * (fov * 0.5).tan();
            let x = ((0.5 + 0.5 * metres / half) * side as f32) as usize;
            let i = (side / 2 * side + x) * 4;
            picture[i..i + 3].iter().map(|c| i32::from(*c)).sum::<i32>()
        };
        let (near, far) = (bright(&over_the_crest, 0.04), bright(&over_the_crest, 0.22));
        let (near_lit, far_lit) = (
            bright(&into_the_hollow, 0.04),
            bright(&into_the_hollow, 0.22),
        );
        eprintln!("forward {forward}: crest's side {near} / {far}, the sun from the other {near_lit} / {far_lit}");
        assert!(
            near * 3 < far * 2,
            "no shadow beside the crest: {near} against {far}"
        );
        assert!(
            near_lit * 10 > far_lit * 9,
            "a shadow on the sun's side: {near_lit}, {far_lit}"
        );
        assert!(
            (far - far_lit).abs() * 10 < far_lit,
            "the open hollow: {far}, {far_lit}"
        );
    }
}
