//! Lines round what is drawn (`Renderer::outline`): right beside an edge and on what is behind it, none
//! across a surface seen edge-on, none round what is unlit, and round a see-through surface that shows
//! its nearest layer alone.

use super::instance_set_render_tests::{picture, renderer, SIZE};
use crate::bundles::{CameraBundle, DirectionalLightBundle};
use crate::core::World;
use crate::math::{Vec3, Vec4};
use crate::physics::components::{GlobalTransform, Transform};
use crate::renderer::asset::AssetManager;
use crate::renderer::components::{Camera, Material, Mesh, MeshRenderer};
use crate::renderer::outline::Outline;
use crate::renderer::Renderer;

/// What stands in front of the floor.
#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(gizmo_forward_only, allow(dead_code))] // Drawn lit alone there: no lines to tell them by.
enum Cube {
    Lit,
    Unlit,
    SeeThrough,
}

/// A cube two metres wide, seen face on from six metres, its middle in the middle of the frame; a floor
/// under it that runs away from the camera, and the background over it.
fn scene(renderer: &Renderer, cube: Cube) -> World {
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
    let mesh: Mesh = AssetManager::create_cube(&renderer.device);
    let lit = |albedo: Vec4| Material::new(texture.clone()).with_pbr(albedo, 0.9, 0.0);
    let material = match cube {
        Cube::Lit => lit(Vec4::new(0.8, 0.5, 0.3, 1.0)),
        Cube::Unlit => Material::new(texture.clone()).with_unlit(Vec4::new(0.8, 0.5, 0.3, 1.0)),
        Cube::SeeThrough => lit(Vec4::new(0.8, 0.5, 0.3, 0.4))
            .with_transparent(true)
            .with_single_layer(true),
    };
    world.spawn_bundle((
        Transform::new(Vec3::new(0.0, 0.0, -7.0)),
        GlobalTransform::default(),
        mesh.clone(),
        material,
        MeshRenderer::new(),
    ));
    // From behind the eye to far behind the cube, a metre and a half below them: no near edge in view.
    world.spawn_bundle((
        Transform::new(Vec3::new(0.0, -1.6, -30.0)).with_scale(Vec3::new(60.0, 0.1, 36.0)),
        GlobalTransform::default(),
        mesh,
        lit(Vec4::new(0.8, 0.8, 0.8, 1.0)),
        MeshRenderer::new(),
    ));
    world.spawn_bundle(DirectionalLightBundle::default());
    let camera = world.spawn_bundle(CameraBundle {
        position: Vec3::ZERO,
        yaw: -std::f32::consts::FRAC_PI_2,
        primary: true,
        ..Default::default()
    });
    if let Some(mut camera) = world.query_mut::<&mut Camera>().get_mut(camera) {
        camera.clear_color = Some(Vec3::ONE);
    }
    world
}

/// The picture without lines and with them, `width` pixels wide, and where the two differ: a row of
/// pixels after another.
fn lines(renderer: &mut Renderer, cube: Cube, width: f32) -> (Vec<u8>, Vec<u8>, Vec<bool>) {
    // (what else spreads a pixel onto those beside it)
    renderer.bloom_intensity = 0.0;
    renderer.fxaa = None;
    let mut world = scene(renderer, cube);
    renderer.outline = None;
    let plain = picture(renderer, &mut world);
    renderer.outline = Some(Outline::new(width, 0.5));
    let lined = picture(renderer, &mut world);
    let differ = plain.chunks(4).zip(lined.chunks(4));
    let differ = differ.map(|(a, b)| a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 3));
    let differ = differ.collect();
    (plain, lined, differ)
}

/// A row of pixels across the cube's upper half, over the far end of the floor: the background alone is
/// behind the cube there.
const ROW: u32 = SIZE / 2 - 8;

/// Where a row's line pixels are.
fn in_row(differ: &[bool], y: u32) -> Vec<u32> {
    (0..SIZE)
        .filter(|x| differ[(y * SIZE + x) as usize])
        .collect()
}

/// **A line runs right beside the cube's edge, as wide as asked, on what is behind, and nowhere else.**
/// The floor under it goes from a few metres deep to sixty within a few rows of pixels, and no line
/// crosses it; and with no outline the picture is what it was.
#[test]
fn lines_run_beside_an_edge_and_not_across_a_surface() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (_, lined, differ) = lines(&mut renderer, Cube::Lit, 2.0);
    if cfg!(gizmo_forward_only) {
        assert!(!differ.contains(&true), "no G-buffer, no lines");
        return;
    }
    // Across the cube: two pixels on either side of the cube, black, and the cube untouched between.
    let row = in_row(&differ, ROW);
    let [a, b, c, d] = row[..] else {
        panic!("{row:?}");
    };
    assert!(b == a + 1 && d == c + 1 && c > b + 20, "{row:?}");
    assert_eq!(a + d, SIZE - 1, "as far on the left as on the right");
    for x in [a, d, b, c] {
        let at = ((ROW * SIZE + x) * 4) as usize;
        assert!(
            lined[at..at + 3].iter().all(|c| *c < 32),
            "black at {x}: {:?}",
            &lined[at..at + 3]
        );
    }
    // Beside the cube there is the floor alone, from near its far edge, where it is metres deeper from
    // one row to the next, to right under the eye.
    for y in SIZE / 2 + 8..SIZE {
        let beside: Vec<u32> = in_row(&differ, y).into_iter().filter(|x| *x < 40).collect();
        assert_eq!(beside, [] as [u32; 0], "row {y}");
    }
    let (_, _, differ) = lines(&mut renderer, Cube::Lit, 5.0);
    assert_eq!(in_row(&differ, ROW).len(), 10, "five on either side");
}

/// **What is unlit has no line, and a see-through surface has one**, over what is seen through it.
#[cfg(not(gizmo_forward_only))] // The forward-only path has no G-buffer, so no lines.
#[test]
fn an_unlit_surface_has_no_line_and_a_see_through_one_has() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let row = |differ: &[bool]| in_row(differ, ROW);
    let (_, _, unlit) = lines(&mut renderer, Cube::Unlit, 2.0);
    assert_eq!(row(&unlit), [] as [u32; 0]);
    let (_, _, lit) = lines(&mut renderer, Cube::Lit, 2.0);
    let (_, _, through) = lines(&mut renderer, Cube::SeeThrough, 2.0);
    assert_eq!(row(&through), row(&lit));
    assert_eq!(row(&through).len(), 4);
}

/// **A line fades with the surface it is round**: in a fog as white as the background, the cube's line is
/// lighter the deeper the cube stands in it.
#[cfg(not(gizmo_forward_only))] // The forward-only path has no G-buffer, so no lines.
#[test]
fn a_line_stands_in_its_surfaces_fog() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut darkest = |start: f32, end: f32| {
        renderer.fog = Some(crate::renderer::Fog::linear([1.0; 3], start, end));
        let (_, lined, differ) = lines(&mut renderer, Cube::Lit, 2.0);
        let x = in_row(&differ, ROW)[0];
        lined[((ROW * SIZE + x) * 4) as usize]
    };
    let (none, some, most) = (darkest(20.0, 30.0), darkest(4.0, 12.0), darkest(0.0, 7.5));
    assert!(
        none < 32 && some > none + 60 && most > some + 20,
        "{none} {some} {most}"
    );
}
