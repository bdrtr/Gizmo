//! A set drawn as impostors (`MeshInstances::with_impostor`) draws what a fine mesh of its shape does,
//! and one that cannot be is drawn as its mesh.

use super::instance_set_render_tests::{compare, picture, renderer};
use crate::bundles::{CameraBundle, DirectionalLightBundle};
use crate::core::{Entity, World};
use crate::math::{Mat4, Quat, Vec3, Vec4};
use crate::physics::components::{GlobalTransform, Transform};
use crate::renderer::asset::AssetManager;
use crate::renderer::components::{
    Camera, CompactInstance, Impostor, Material, MaterialType, Mesh, MeshData, MeshInstance,
    MeshInstances, MeshRenderer, ProjectionMode, RenderStats, ShadowCasting,
};
use crate::renderer::Renderer;

/// The middle of the molecule, in front of the camera.
const MIDDLE: Vec3 = Vec3::new(0.0, 0.0, -6.0);

/// Where the balls of the molecule are, beside the middle one: a ring of six.
fn ring() -> Vec<Vec3> {
    (0..6)
        .map(|k| {
            let turn = k as f32 * std::f32::consts::TAU / 6.0;
            MIDDLE + Vec3::new(1.5 * turn.cos(), 1.1 * turn.sin(), 0.6 * turn.sin())
        })
        .collect()
}

/// The molecule's balls, a colour each: the ring and its middle, one near the eye and off to the side
/// — whose outline the eye sees as an ellipse, not a circle — and one longer one way and turned.
fn balls() -> Vec<CompactInstance> {
    let ball = |scale: Vec3, rotation: Quat, at: Vec3, k: usize| {
        let k = k as f32;
        let colour = Vec3::new(0.3 + 0.07 * k, 0.8 - 0.05 * k, 0.4 + 0.04 * k);
        CompactInstance::new(scale, rotation, at).with_color(colour)
    };
    let mut balls: Vec<CompactInstance> = ring()
        .into_iter()
        .enumerate()
        .map(|(k, at)| ball(Vec3::splat(0.45), Quat::IDENTITY, at, k))
        .collect();
    balls.push(ball(Vec3::splat(0.6), Quat::IDENTITY, MIDDLE, 6));
    balls.push(ball(
        Vec3::splat(0.5),
        Quat::IDENTITY,
        Vec3::new(-1.3, -0.5, -2.6),
        7,
    ));
    let turned = Quat::from_rotation_z(0.7) * Quat::from_rotation_x(0.4);
    balls.push(ball(
        Vec3::new(0.5, 0.25, 0.3),
        turned,
        Vec3::new(2.3, 1.5, -5.5),
        8,
    ));
    balls
}

/// The molecule's sticks, a colour each: from the middle into each ball of the ring, the first slanted
/// by a shear.
fn sticks() -> Vec<MeshInstance> {
    ring()
        .into_iter()
        .enumerate()
        .map(|(k, to)| {
            let way = to - MIDDLE;
            let turned = Quat::from_rotation_arc(Vec3::Y, way.normalize());
            let scale = Vec3::new(0.15, way.length() * 0.5, 0.15);
            let mut transform =
                Mat4::from_scale_rotation_translation(scale, turned, MIDDLE + way * 0.5);
            if k == 0 {
                transform *=
                    Mat4::from_cols(Vec4::X, Vec4::new(0.3, 1.0, 0.0, 0.0), Vec4::Z, Vec4::W);
            }
            let k = k as f32;
            MeshInstance::new(transform).with_color(Vec4::new(
                0.9 - 0.1 * k,
                0.6,
                0.3 + 0.1 * k,
                1.0,
            ))
        })
        .collect()
}

/// How the molecule is drawn in [`scene`].
#[derive(Clone, Copy)]
struct Drawn {
    /// As impostors, or as the meshes.
    impostors: bool,
    /// Through an orthographic camera, or a perspective one.
    orthographic: bool,
    /// Whether the molecule casts its shadow.
    casts: bool,
    /// The camera's near and far planes, where not its own: hugging the molecule, as a molecule
    /// viewer's do.
    depths: Option<(f32, f32)>,
}

/// The molecule over a floor in the sun, its balls one set of `meshes.0` and its sticks one of
/// `meshes.1`, lit and white but for their colours, drawn as `drawn` says. Returns the world and the two
/// sets' entities.
fn scene(renderer: &Renderer, meshes: &(Mesh, Mesh), drawn: Drawn) -> (World, [Entity; 2]) {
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
    world.spawn_bundle((
        Transform::new(MIDDLE + Vec3::new(0.0, -2.2, 0.0)).with_scale(Vec3::new(8.0, 0.2, 6.0)),
        GlobalTransform::default(),
        AssetManager::create_cube(&renderer.device),
        lit(Vec4::new(0.8, 0.8, 0.8, 1.0)),
        MeshRenderer::new(),
    ));
    let shadows = match drawn.casts {
        true => ShadowCasting::On,
        false => ShadowCasting::Off,
    };
    let mut set = |mesh: &Mesh, copies: MeshInstances, impostor| {
        let copies = match drawn.impostors {
            true => copies.with_impostor(impostor),
            false => copies,
        };
        world.spawn_bundle((
            Transform::new(Vec3::ZERO),
            GlobalTransform::default(),
            mesh.clone(),
            lit(Vec4::ONE),
            MeshRenderer::new().with_shadows(shadows),
            copies,
        ))
    };
    let sets = [
        set(&meshes.0, MeshInstances::compact(balls()), Impostor::Sphere),
        set(&meshes.1, MeshInstances::new(sticks()), Impostor::Cylinder),
    ];
    world.spawn_bundle(DirectionalLightBundle::default());
    let camera = world.spawn_bundle(CameraBundle {
        position: Vec3::ZERO,
        yaw: -std::f32::consts::FRAC_PI_2,
        primary: true,
        ..Default::default()
    });
    let mut seen = *world.query::<&Camera>().get(camera).unwrap();
    if drawn.orthographic {
        seen.projection = ProjectionMode::Orthographic { height: 7.0 };
    }
    if let Some((near, far)) = drawn.depths {
        (seen.near, seen.far) = (near, far);
    }
    world.add_component(camera, seen);
    (world, sets)
}

/// A sphere as fine as `stacks` and `slices` say, and a cylinder of `segments`: the shapes an impostor
/// draws, as meshes.
fn meshes(renderer: &Renderer, (stacks, slices, segments): (u32, u32, u32)) -> (Mesh, Mesh) {
    let mut assets = AssetManager::new();
    let mut mesh = |data: &MeshData| assets.mesh_from_data(&renderer.device, data).unwrap();
    (
        mesh(&MeshData::sphere(1.0, stacks, slices)),
        mesh(&MeshData::cylinder(1.0, 2.0, segments)),
    )
}

/// **An impostor draws what a fine mesh of its shape does.** A small molecule — sticks into balls, a
/// ball near the eye and off to the side, one longer one way, a stick slanted by a shear — over a floor
/// it shadows, through a perspective camera and an orthographic one, with the camera's own near and far
/// planes and with planes that hug the molecule as a molecule viewer's do: as meshes of 24 576 and 1024
/// triangles, and as impostors of the same meshes, the same picture to within the meshes' facets — 10 to
/// 28 pixels of 16 384 off by more than 3 of 255 when this was written, at the edges (where a near plane
/// more than half as far as the far one pushed the quads past the far plane, 2150). Its shadow is still
/// its mesh's; and the frame counts two triangles a copy.
#[test]
fn an_impostor_draws_what_a_fine_mesh_does() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let fine = meshes(&renderer, (96, 128, 256));
    let impostors = renderer.deferred.is_some();
    // The camera's own planes; planes that cut the ball near the eye in two; and planes that hug the
    // molecule, the near one more than half as far as the far one.
    let depths = [None, Some((2.6, 8.0)), Some((4.2, 8.0))];
    for (orthographic, depths) in depths.into_iter().flat_map(|d| [(false, d), (true, d)]) {
        let view = ["perspective", "orthographic"][usize::from(orthographic)];
        let view = format!("{view}, {depths:?}");
        let mut draw = |impostors, casts| {
            let drawn = Drawn {
                impostors,
                orthographic,
                casts,
                depths,
            };
            let (mut world, _) = scene(&renderer, &fine, drawn);
            let picture = picture(&mut renderer, &mut world);
            let stats = *world.get_resource::<RenderStats>().expect("published");
            (picture, stats)
        };
        let (as_meshes, _) = draw(false, true);
        let (as_impostors, stats) = draw(true, true);
        let (worst, off) = compare(&as_meshes, &as_impostors);
        assert!(
            off <= 40,
            "{view}: {off} pixels differ by more than 3 of 255 (by up to {worst})"
        );

        let shadow = compare(&as_impostors, &draw(true, false).0).1;
        assert!(
            shadow > 200,
            "{view}: the impostors' shadow is {shadow} pixels"
        );
        let copies = (balls().len() + sticks().len()) as u32;
        if impostors {
            assert_eq!(
                stats.triangles,
                12 + 2 * copies,
                "{view}: the floor's and a quad a copy"
            );
        }
    }
}

/// **What cannot be an impostor is drawn as its mesh.** A set that asks to be one, of coarse meshes,
/// is drawn as them, to the byte, where its material is seen through, unlit, baked-lit or a game's
/// surface, and where its `MeshRenderer` cuts it; and as an impostor where it can be.
#[test]
fn what_cannot_be_an_impostor_is_drawn_as_its_mesh() {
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
    let coarse = meshes(&renderer, (6, 8, 6));
    type Change = Box<dyn Fn(Material, MeshRenderer) -> (Material, MeshRenderer)>;
    let kinds: Vec<(&str, Change)> = vec![
        ("as it is", Box::new(|m, r| (m, r))),
        (
            "seen through",
            Box::new(|m, r| {
                let m = m.with_pbr(Vec4::new(1.0, 1.0, 1.0, 0.5), 0.4, 0.0);
                (m.with_transparent(true), r)
            }),
        ),
        ("unlit", Box::new(|m, r| (m.with_unlit(Vec4::ONE), r))),
        (
            "baked-lit",
            Box::new(|m, r| (m.with_baked_lit(Vec4::ONE), r)),
        ),
        (
            "a game's surface",
            Box::new(move |mut m, r| {
                m.material_type = MaterialType::CustomSurface(surface);
                (m, r)
            }),
        ),
        ("cut", Box::new(|m, r| (m, r.with_clip_above(Some(0.2))))),
    ];
    for (what, change) in &kinds {
        let mut draw = |impostors| {
            let drawn = Drawn {
                impostors,
                orthographic: false,
                casts: true,
                depths: None,
            };
            let (mut world, sets) = scene(&renderer, &coarse, drawn);
            for e in sets {
                let material = world.query::<&Material>().get(e).unwrap().clone();
                let mesh_renderer = world.query::<&MeshRenderer>().get(e).unwrap().clone();
                let (material, mesh_renderer) = change(material, mesh_renderer);
                world.add_component(e, material);
                world.add_component(e, mesh_renderer);
            }
            picture(&mut renderer, &mut world)
        };
        let (worst, off) = compare(&draw(false), &draw(true));
        match *what {
            // Where an impostor can be, and is: the coarse meshes are not what is drawn.
            "as it is" if renderer.deferred.is_some() => {
                assert!(
                    off > 200,
                    "{what}: {off} pixels differ from the coarse meshes"
                )
            }
            _ => assert_eq!((worst, off), (0, 0), "{what}"),
        }
    }
}
