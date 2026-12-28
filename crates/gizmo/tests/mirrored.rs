//! A mesh whose transform mirrors it — a negative scale — on a GPU, with no window (`GpuFrames`).
//!
//! Found writing `karayel` (2026-12-24), whose fore-and-aft sails were turned to the other tack by
//! a scale of −1 across the ship and came out mottled and dark. A mirror hands the rasteriser
//! every triangle wound the other way, and the engine did nothing about it: a single-sided mesh
//! was drawn by its back faces, a double-sided one had its normal turned away from the eye on
//! both sides, and a normal map leaned the wrong way along one axis.
//!
//! ```text
//! cargo test -p gizmo-engine --test mirrored -- --ignored
//! ```
#![cfg(all(feature = "window", feature = "render", feature = "physics"))]

use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::components::{
    CompactInstance, LightRole, MaterialMaps, MeshData, MeshInstance, MeshInstances,
};
use gizmo::renderer::gpu_types::Vertex;
use gizmo::renderer::{Fog, Sky};
use gizmo::simple::{GpuFrames, SimpleSceneState};

const SIZE: u32 = 256;

fn idle(_: &mut World, _: &mut SimpleSceneState, _: f32, _: &Input) {}

/// The frame as `(r, g, b)` rows, or `None` (and a note) without a hardware GPU: what `setup`
/// spawns, lit by a sun toward `to_sun`, seen from ten metres down −X looking along +X.
fn draw(to_sun: Vec3, setup: impl FnOnce(&mut World) + 'static) -> Option<Vec<[u8; 3]>> {
    let built = GpuFrames::new(SIZE, SIZE, move |scene, _state| {
        scene.renderer.sky = Some(Sky::uniform([0.05, 0.05, 0.05]));
        scene.renderer.fog = Some(Fog::new([0.0, 0.0, 0.0], 0.0));
        scene.renderer.volumetric = None;
        let world = &mut *scene.world;
        setup(world);
        world.spawn_bundle((
            Transform::new(Vec3::ZERO)
                .with_rotation(Quat::from_rotation_arc(Vec3::NEG_Z, -to_sun.normalize())),
            GlobalTransform::default(),
            DirectionalLight::new(Vec3::ONE, 2.0, LightRole::Sun),
        ));
        let id = world.spawn_bundle(CameraBundle {
            position: Vec3::new(-10.0, 0.0, 0.0),
            yaw: 0.0,
            pitch: 0.0,
            primary: true,
            ..Default::default()
        });
        if let Some(mut c) = world.query_mut::<&mut Camera>().get_mut(id) {
            c.clear_color = Some(Vec3::ZERO);
        }
    });
    let mut run = match built {
        Ok(run) => run,
        Err(e) => {
            eprintln!("skipping: no usable GPU adapter ({e})");
            return None;
        }
    };
    for _ in 0..4 {
        run.frame(0.0, idle);
    }
    let frame: Vec<[u8; 3]> = run
        .capture()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| [p[0], p[1], p[2]])
        .collect();
    // `MIRROR_DUMP=<folder>` keeps each frame as a PPM, to look at when an assertion fails.
    if let Ok(dir) = std::env::var("MIRROR_DUMP") {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = std::thread::current().name().unwrap_or("frame").to_string();
        let mut bytes = format!("P6 {SIZE} {SIZE} 255\n").into_bytes();
        bytes.extend(frame.iter().flatten());
        let _ = std::fs::write(format!("{dir}/{name}-{n}.ppm"), bytes);
    }
    Some(frame)
}

/// How many pixels of two frames differ by more than a twelfth of full scale in some channel, and
/// how many of the first are lit at all.
fn differing(a: &[[u8; 3]], b: &[[u8; 3]]) -> (usize, usize) {
    let far = |(p, q): (&[u8; 3], &[u8; 3])| p.iter().zip(q).any(|(x, y)| x.abs_diff(*y) > 21);
    let lit = |p: &&[u8; 3]| p.iter().any(|c| *c > 24);
    (
        a.iter().zip(b).filter(|pq| far(*pq)).count(),
        a.iter().filter(lit).count(),
    )
}

fn brightness(frame: &[[u8; 3]], x: (f32, f32), y: (f32, f32)) -> f32 {
    let at = |f: f32| ((f * SIZE as f32) as usize).min(SIZE as usize - 1);
    let (mut sum, mut n) = (0.0f32, 0.0f32);
    for row in at(y.0)..=at(y.1) {
        for col in at(x.0)..=at(x.1) {
            let p = frame[row * SIZE as usize + col];
            sum += (f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2])) / 765.0;
            n += 1.0;
        }
    }
    sum / n
}

/// A box about the origin, `half` its half extents, as a triangle list wound counter-clockwise seen
/// from outside, each face in a colour of its own and `cells` squares along each of its edges.
fn box_triangles(half: Vec3, cells: u32) -> Vec<Vertex> {
    let mut out = Vec::new();
    for axis in 0..3 {
        for sign in [-1.0f32, 1.0] {
            let mut n = Vec3::ZERO;
            n[axis] = sign;
            // Two edges of the face with `u × v = n`.
            let (mut u, mut v) = (Vec3::ZERO, Vec3::ZERO);
            u[(axis + 1) % 3] = sign;
            v[(axis + 2) % 3] = 1.0;
            let corner = |a: f32, b: f32| Vertex {
                position: ((n + u * a + v * b) * half).to_array(),
                normal: n.to_array(),
                color: [
                    0.5 + 0.5 * n.x.abs(),
                    0.5 + 0.5 * n.y.abs(),
                    0.5 + 0.5 * n.z.abs(),
                    1.0,
                ],
                ..Vertex::default()
            };
            let at = |k: u32| k as f32 / cells as f32 * 2.0 - 1.0;
            for (i, j) in (0..cells).flat_map(|i| (0..cells).map(move |j| (i, j))) {
                let (a, b, c, d) = (
                    corner(at(i), at(j)),
                    corner(at(i + 1), at(j)),
                    corner(at(i + 1), at(j + 1)),
                    corner(at(i), at(j + 1)),
                );
                out.extend([a, b, c, a, c, d]);
            }
        }
    }
    out
}

/// A box turned so that three of its faces show, scaled by `scale`: its mesh as `mesh` makes it.
fn turned_box(world: &mut World, mesh: MeshData, scale: Vec3, lod_bias: f32) {
    world.spawn_bundle((
        Transform::new(Vec3::ZERO)
            .with_rotation(Quat::from_euler(EulerRot::YXZ, 0.6, 0.45, 0.0))
            .with_scale(scale),
        GlobalTransform::default(),
        mesh,
        MaterialDesc::new().with_pbr(Vec4::new(0.8, 0.8, 0.8, 1.0), 0.9, 0.0),
        MeshRenderer::new().with_lod_bias(lod_bias),
    ));
}

/// A box is its own mirror image: scaled by −1 along an axis it is the same box, and is drawn as
/// the same box — by its front faces, lit as they are. Indexed (its equal corners welded), as a
/// triangle list drawn without indices, and at its second detail level (a box of 130 000 corners
/// is given one, and a bias of a hundredth draws it from ten metres).
#[test]
#[ignore = "requires a GPU adapter"]
fn a_mirrored_box_is_the_same_box() {
    let sun = Vec3::new(-1.0, 0.8, -0.5);
    let half = Vec3::new(1.6, 1.2, 2.0);
    let kinds: [(&str, fn(Vec<Vertex>) -> MeshData, u32, f32); 3] = [
        ("indexed", |v| MeshData::new(v), 1, 1.0),
        ("a triangle list", |v| MeshData::changing(v), 1, 1.0),
        ("the second detail level", |v| MeshData::new(v), 60, 0.01),
    ];
    for (kind, mesh, cells, lod_bias) in kinds {
        let triangles = box_triangles(half, cells);
        let as_made = mesh(triangles.clone());
        let Some(plain) = draw(sun, move |world| {
            turned_box(world, as_made, Vec3::ONE, lod_bias);
        }) else {
            return;
        };
        for mirror in [
            Vec3::new(-1.0, 1.0, 1.0),
            Vec3::new(1.0, -1.0, 1.0),
            Vec3::new(1.0, 1.0, -1.0),
            Vec3::NEG_ONE,
        ] {
            let mirrored = mesh(triangles.clone());
            let Some(frame) = draw(sun, move |world| {
                turned_box(world, mirrored, mirror, lod_bias);
            }) else {
                return;
            };
            let (differ, lit) = differing(&plain, &frame);
            assert!(
                lit > 3000 && differ * 50 < lit,
                "{kind}, scaled by {mirror}: {differ} of the box's {lit} pixels differ from the \
                 box as it was made"
            );
        }
    }
}

/// Three boxes in a row across the view, each turned by `turn`, as one entity's set of copies of
/// one mesh: `copies` makes the set of their three scales, and the entity is turned about X and
/// scaled by `entity_scale`.
fn row_of_boxes(
    mesh: MeshData,
    entity_scale: Vec3,
    (scales, turn): ([Vec3; 3], Quat),
    copies: fn([(Vec3, Quat, Vec3); 3]) -> MeshInstances,
) -> Option<Vec<[u8; 3]>> {
    let places = [-3.2f32, 0.0, 3.2].map(|z| Vec3::new(0.0, 0.0, z));
    let set = copies([0, 1, 2].map(|i| (scales[i], turn, places[i])));
    draw(Vec3::new(-1.0, 0.8, -0.5), move |world| {
        world.spawn_bundle((
            Transform::new(Vec3::ZERO)
                .with_rotation(Quat::from_rotation_x(0.4))
                .with_scale(entity_scale),
            GlobalTransform::default(),
            mesh,
            MaterialDesc::new().with_pbr(Vec4::new(0.8, 0.8, 0.8, 1.0), 0.9, 0.0),
            MeshRenderer::new(),
            set,
        ));
    })
}

/// A set's copies that are mirrored — one by one, by their own transforms, or all of them by the
/// entity's — are the same boxes: the set is drawn in two hands, each from the winding that reaches
/// the screen counter-clockwise.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_set_s_mirrored_copies_are_the_same_boxes() {
    let half = Vec3::new(0.9, 0.7, 1.1);
    let full: fn([(Vec3, Quat, Vec3); 3]) -> MeshInstances = |copies| {
        MeshInstances::new(
            copies
                .map(|(s, r, t)| MeshInstance::new(Mat4::from_scale_rotation_translation(s, r, t)))
                .to_vec(),
        )
    };
    let compact: fn([(Vec3, Quat, Vec3); 3]) -> MeshInstances = |copies| {
        MeshInstances::compact(
            copies
                .map(|(s, r, t)| CompactInstance::new(s, r, t))
                .to_vec(),
        )
    };
    let meshes: [(&str, fn(Vec<Vertex>) -> MeshData); 2] = [
        ("indexed", |v| MeshData::new(v)),
        ("a triangle list", |v| MeshData::changing(v)),
    ];
    let flipped = Vec3::new(-1.0, 1.0, 1.0);
    let turn = Quat::from_euler(EulerRot::YXZ, 0.5, 0.3, 0.0);
    // The same turn seen in a mirror across X: what a box under a mirrored entity is turned by.
    let turn_in_the_mirror = Quat::from_xyzw(turn.x, -turn.y, -turn.z, turn.w);
    let plain = [Vec3::ONE; 3];
    for (mesh_kind, mesh) in meshes {
        for (set_kind, copies) in [("matrices", full), ("compact copies", compact)] {
            let boxes = || mesh(box_triangles(half, 1));
            for (what, entity_scale, scales, as_made) in [
                (
                    "one copy mirrored",
                    Vec3::ONE,
                    [Vec3::ONE, flipped, Vec3::ONE],
                    turn,
                ),
                ("every copy mirrored", Vec3::ONE, [flipped; 3], turn),
                // (The row lies in the mirror's plane, so only the boxes' turn is mirrored.)
                ("the entity mirrored", flipped, plain, turn_in_the_mirror),
                (
                    "two copies mirrored, the entity too",
                    flipped,
                    [flipped, Vec3::ONE, flipped],
                    turn_in_the_mirror,
                ),
            ] {
                let (Some(wanted), Some(frame)) = (
                    row_of_boxes(boxes(), Vec3::ONE, (plain, as_made), copies),
                    row_of_boxes(boxes(), entity_scale, (scales, turn), copies),
                ) else {
                    return;
                };
                let (differ, lit) = differing(&wanted, &frame);
                assert!(
                    lit > 3000 && differ * 50 < lit,
                    "{mesh_kind}, {set_kind}, {what}: {differ} of the row's {lit} pixels differ \
                     from the same boxes with no mirror"
                );
            }
        }
    }
}

/// A sheet in the YZ plane facing the camera, four metres square, with texture coordinates and a
/// tangent along +Z (its bitangent +Y).
fn sheet() -> Vec<Vertex> {
    let corner = |y: f32, z: f32| Vertex {
        position: [0.0, y, z],
        normal: [-1.0, 0.0, 0.0],
        tex_coords: [z / 4.0 + 0.5, 0.5 - y / 4.0],
        tangent: [0.0, 0.0, 1.0, 1.0],
        ..Vertex::default()
    };
    let (a, b, c, d) = (
        corner(-2.0, -2.0),
        corner(-2.0, 2.0),
        corner(2.0, 2.0),
        corner(2.0, -2.0),
    );
    vec![a, b, c, a, c, d]
}

/// A double-sided surface mirrored by its transform is lit on the side the light is on: the
/// rasteriser's "front" is not taken for the mesh's back.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_mirrored_double_sided_sheet_is_lit_from_its_lit_side() {
    let sun = Vec3::new(-1.0, 0.3, 0.2);
    let frame = |scale: Vec3| {
        draw(sun, move |world| {
            world.spawn_bundle((
                Transform::new(Vec3::ZERO).with_scale(scale),
                GlobalTransform::default(),
                MeshData::new(sheet()),
                MaterialDesc::new()
                    .with_pbr(Vec4::new(0.8, 0.8, 0.8, 1.0), 0.9, 0.0)
                    .with_double_sided(true),
                MeshRenderer::new(),
            ));
        })
    };
    let (Some(plain), Some(mirrored)) = (frame(Vec3::ONE), frame(Vec3::new(1.0, 1.0, -1.0))) else {
        return;
    };
    let middle = |f: &[[u8; 3]]| brightness(f, (0.4, 0.6), (0.4, 0.6));
    let (plain, mirrored) = (middle(&plain), middle(&mirrored));
    assert!(
        plain > 0.3 && (mirrored - plain).abs() < 0.05 * plain,
        "the sheet facing the sun is {plain}; mirrored across itself, {mirrored}"
    );
}

/// A normal map on a mirrored mesh leans as the mirror image of the mesh would: mirrored top to
/// bottom and lit from above, the sheet looks as it does unmirrored and lit from below.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_normal_map_leans_the_mirrored_way_on_a_mirrored_mesh() {
    // One colour: every normal leans the same way along the bitangent.
    let dir = std::env::temp_dir().join(format!("gizmo-mirrored-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder for the normal map");
    let path = dir.join("lean.png");
    image::RgbaImage::from_pixel(4, 4, image::Rgba([128, 236, 190, 255]))
        .save(&path)
        .expect("the normal map written");
    let map = path.to_string_lossy().into_owned();
    let frame = |scale: Vec3, sun: Vec3| {
        let map = map.clone();
        draw(sun, move |world| {
            world.spawn_bundle((
                Transform::new(Vec3::ZERO).with_scale(scale),
                GlobalTransform::default(),
                MeshData::new(sheet()),
                MaterialDesc::new()
                    .with_pbr(Vec4::new(0.8, 0.8, 0.8, 1.0), 0.9, 0.0)
                    .with_maps(MaterialMaps::default().with_normal(map, 1.0)),
                MeshRenderer::new(),
            ));
        })
    };
    let (above, below) = (Vec3::new(-0.7, 0.7, 0.0), Vec3::new(-0.7, -0.7, 0.0));
    let (Some(from_above), Some(from_below), Some(mirrored)) = (
        frame(Vec3::ONE, above),
        frame(Vec3::ONE, below),
        frame(Vec3::new(1.0, -1.0, 1.0), above),
    ) else {
        return;
    };
    let _ = std::fs::remove_dir_all(&dir);
    let middle = |f: &[[u8; 3]]| brightness(f, (0.4, 0.6), (0.4, 0.6));
    let (from_above, from_below, mirrored) =
        (middle(&from_above), middle(&from_below), middle(&mirrored));
    assert!(
        (from_above - from_below).abs() > 0.15,
        "the map leans: lit from above the sheet is {from_above}, from below {from_below}"
    );
    assert!(
        (mirrored - from_below).abs() < 0.03,
        "mirrored top to bottom and lit from above the sheet is {mirrored}: as lit from below \
         unmirrored ({from_below}), not as from above ({from_above})"
    );
}
