//! What stands still is drawn by fewer triangles where it is small (`Mesh::coarser`), like what moves by joints.

use super::instance_set_render_tests::{picture, renderer};
use crate::bundles::{CameraBundle, DirectionalLightBundle};
use crate::core::World;
use crate::math::{Mat4, Vec3, Vec4};
use crate::physics::components::{GlobalTransform, Transform};
use crate::renderer::asset::AssetManager;
use crate::renderer::components::{Material, Mesh, MeshRenderer, RenderStats};
use crate::renderer::gpu_types::Vertex;
use crate::renderer::Renderer;
use std::sync::Arc;

/// A lumpy stone as a scan is: every small patch of it a piece of the texture of its own.
fn stone() -> Vec<Vertex> {
    const RINGS: usize = 96;
    const SIDES: usize = 144;
    const PATCH: usize = 6;
    let at = |ring: usize, side: usize| {
        let (v, u) = (
            ring as f32 / RINGS as f32 * std::f32::consts::PI,
            (side % SIDES) as f32 / SIDES as f32 * std::f32::consts::TAU,
        );
        let way = Vec3::new(v.sin() * u.cos(), v.cos(), v.sin() * u.sin());
        way * (1.0 + 0.08 * (way.x * 7.0).sin() * (way.y * 6.0 + way.z * 5.0).cos())
    };
    let mut out = Vec::with_capacity(RINGS * SIDES * 6);
    for ring in 0..RINGS {
        for side in 0..SIDES {
            let piece = (ring / PATCH * 7 + side / PATCH * 5) % 16;
            let corner = |(r, s): (usize, usize)| {
                let p = at(ring + r, side + s);
                Vertex {
                    position: p.to_array(),
                    normal: p.normalize().to_array(),
                    tex_coords: [
                        (piece % 4) as f32 * 0.25 + (side % PATCH + s) as f32 * 0.04,
                        (piece / 4) as f32 * 0.25 + (ring % PATCH + r) as f32 * 0.04,
                    ],
                    ..Vertex::default()
                }
            };
            for c in [(0, 0), (0, 1), (1, 1), (0, 0), (1, 1), (1, 0)] {
                out.push(corner(c));
            }
        }
    }
    out
}

/// Stones in a row, `far` from a camera at the origin looking along -Z, every second one mirrored, in the sun.
fn scene(renderer: &Renderer, mesh: &Mesh, far: f32) -> World {
    let mut world = World::new();
    let mut time = crate::core::time::Time::new();
    time.update(1.0 / 60.0);
    world.insert_resource(time);
    let look = Material::new(renderer.create_white_texture()).with_pbr(
        Vec4::new(0.8, 0.7, 0.6, 1.0),
        0.8,
        0.0,
    );
    for i in 0..4 {
        let mirror = if i % 2 == 0 { 1.0 } else { -1.0 };
        world.spawn_bundle((
            Transform::new(Vec3::new((i as f32 - 1.5) * 2.5, 0.0, -far))
                .with_scale(Vec3::new(mirror, 1.0, 1.0)),
            GlobalTransform::default(),
            mesh.clone(),
            look.clone(),
            MeshRenderer::new(),
        ));
    }
    world.spawn_bundle(DirectionalLightBundle::default());
    world.spawn_bundle(CameraBundle {
        position: Vec3::ZERO,
        yaw: -std::f32::consts::FRAC_PI_2,
        primary: true,
        ..Default::default()
    });
    crate::systems::render::ensure_global_transforms(&mut world);
    world
}

fn mesh(renderer: &Renderer) -> Mesh {
    let mesh = Mesh::new_indexed(&renderer.device, &stone(), Vec3::ZERO, "stone".into());
    assert!(
        mesh.coarser.len() >= 5,
        "{} coarser lists: held to the seams of its texture",
        mesh.coarser.len()
    );
    assert!(mesh.lod_vbufs.is_empty(), "no second level beside them");
    mesh
}

/// **A stone far off, mirrored or not, is drawn by fewer triangles that look the same.**
#[test]
fn a_far_stone_is_drawn_by_fewer_triangles_that_look_the_same() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mesh = mesh(&renderer);
    let mut whole = mesh.clone();
    whole.coarser = Arc::default();
    let mut drawn = |mesh: &Mesh| {
        let mut world = scene(&renderer, mesh, 12.0);
        let first = picture(&mut renderer, &mut world);
        // (Again, from what was kept of each.)
        let again = picture(&mut renderer, &mut world);
        let stats = world.get_resource::<RenderStats>().map(|s| s.triangles);
        (first, again, stats.expect("RenderStats is published"))
    };
    let (coarse, again, few) = drawn(&mesh);
    let (full, _, many) = drawn(&whole);
    assert!(few * 4 < many, "{few} triangles of {many}");
    let far_off = |a: &[u8]| {
        let pairs = a.as_chunks::<4>().0.iter().zip(full.as_chunks::<4>().0);
        pairs
            .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 24))
            .count()
    };
    let lit = (full.as_chunks::<4>().0.iter())
        .filter(|p| **p != full[..4])
        .count();
    assert!(lit > 200, "{lit} pixels of stones: nothing is in view");
    for (what, picture) in [("first", &coarse), ("kept", &again)] {
        let off = far_off(picture);
        assert!(off * 20 < lit, "{what}: {off} of {lit} pixels are others");
    }
}

/// **What is kept of a stone draws what a collection from nothing would**, as the camera comes near and goes
/// again: each stone's level is its own, finer the nearer, and whole up close.
#[test]
fn a_kept_stone_changes_its_level_with_the_camera() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mesh = mesh(&renderer);
    let mut world = scene(&renderer, &mesh, 0.0);
    let mut seen = |far: f32| {
        let eye = Vec3::new(0.0, 0.0, far);
        let view = Mat4::perspective_rh(1.0, 1.0, 0.1, 2000.0)
            * Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
        let mut collect = || {
            // (A frame later: what was written this tick counts as changed.)
            world.increment_tick();
            let none = [Mat4::IDENTITY; 4];
            let _ = super::batching::collect_draw_items(
                &world,
                &mut renderer,
                view,
                &none,
                None,
                eye,
                false,
            );
            (
                super::batching::last_records(),
                super::batching::last_kept_draws(),
            )
        };
        let (changed, _) = collect();
        let (kept, from_kept) = collect();
        let (fresh, _) = super::batching::with_fresh_cache(&mut collect);
        assert!(
            changed == fresh && kept == fresh,
            "{far} m off: others than from nothing"
        );
        assert_eq!(
            from_kept,
            kept.len(),
            "{far} m off: the second time all are kept"
        );
        assert!(!kept.is_empty());
        kept.iter().map(|r| r.range.count).max().unwrap_or(0)
    };
    let [near, far, farther, back] = [4.0, 12.0, 500.0, 4.0].map(&mut seen);
    assert!(
        near > far && far > farther,
        "{near}, {far}, {farther} corners"
    );
    assert_eq!(near, back);
    assert!(farther * 50 < mesh.index_count, "{farther} corners");
}

/// **A stone the view draws finely casts by fewer triangles**, the fewer the coarser the cascade, and the
/// picture is the one its whole self casts into: on the floor, and on the stone.
#[test]
fn a_near_stone_casts_by_fewer_triangles_the_same_shadow() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    // Coarse maps, where what the lists are off by is largest in the world.
    renderer.shadow_settings.resolution = 1024;
    let mesh = mesh(&renderer);
    let mut whole = mesh.clone();
    whole.coarser = Arc::default();
    let mut drawn = |mesh: &Mesh| {
        let mut world = scene(&renderer, mesh, 5.0);
        world.spawn_bundle((
            Transform::new(Vec3::new(0.0, -1.1, -8.0)).with_scale(Vec3::new(30.0, 0.1, 30.0)),
            GlobalTransform::default(),
            AssetManager::create_cube(&renderer.device),
            Material::new(renderer.create_white_texture()).with_pbr(Vec4::ONE, 0.9, 0.0),
            MeshRenderer::new(),
        ));
        let picture = picture(&mut renderer, &mut world);
        let (seen, cast): (Vec<u32>, Vec<Vec<u32>>) = (super::batching::last_records().iter())
            .filter_map(|r| {
                let counts = r.casts?.iter().map(|c| c.1).collect();
                Some((r.range.count, counts))
            })
            .unzip();
        (picture, seen, cast)
    };
    let (coarse, seen, cast) = drawn(&mesh);
    let (full, _, none) = drawn(&whole);
    assert!(none.is_empty(), "a mesh of no levels casts as it is drawn");
    assert!(!cast.is_empty(), "no stone casts by another list");
    for (seen, cast) in seen.iter().zip(&cast) {
        assert!(cast[0] <= *seen, "{cast:?} of {seen}");
        assert!(cast.is_sorted_by(|a, b| a >= b), "{cast:?}");
        assert!(
            cast.last().is_some_and(|last| last * 2 <= *seen),
            "{cast:?} of {seen}"
        );
    }
    let (a, b) = (coarse.as_chunks::<4>().0, full.as_chunks::<4>().0);
    let off = (a.iter().zip(b))
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 24))
        .count();
    assert!(
        off * 100 < a.len(),
        "{off} of {} pixels are others",
        a.len()
    );
}

/// **What is moved as it is drawn is drawn whole**: a stone the wind sways, and one drawn as water is, whose
/// waves the vertices carry. A sea's flat grid came down to a handful of triangles, and its waves with it
/// (2027-01-01: three of `tests/ocean.rs` caught it).
#[test]
fn what_is_moved_as_it_is_drawn_is_drawn_whole() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mesh = mesh(&renderer);
    let mut triangles = |change: &dyn Fn(&mut World)| {
        let mut world = scene(&renderer, &mesh, 12.0);
        change(&mut world);
        // (The second from what was kept of each.)
        [(); 2].map(|()| {
            picture(&mut renderer, &mut world);
            let stats = world.get_resource::<RenderStats>().map(|s| s.triangles);
            stats.expect("RenderStats is published")
        })
    };
    let whole = 4 * 96 * 144 * 2;
    let still = triangles(&|_| {});
    assert!(still.iter().all(|t| t * 4 < whole), "{still:?} of {whole}");
    let swaying = triangles(&|world| {
        for mut r in world.query_mut::<&mut MeshRenderer>().iter_mut() {
            r.sway = 0.02;
        }
    });
    let water = triangles(&|world| {
        for mut m in world.query_mut::<&mut Material>().iter_mut() {
            m.material_type = crate::renderer::components::MaterialType::Water;
        }
    });
    for (what, drawn) in [("swaying", swaying), ("water", water)] {
        assert!(
            drawn.iter().all(|t| *t >= whole),
            "{what}: {drawn:?} of {whole}"
        );
    }
}

/// **A cascade draws what can shadow its own slice of the view, and the picture is the same to the bit.** Blocks
/// from under the camera to past the shadows' distance, off the view's sides and behind it, in suns from every
/// way, sharp and wide. And of a shoal with nothing before it, which the nearer cascades have no use for, far fewer.
#[test]
fn a_cascade_draws_only_what_can_shadow_its_slice() {
    use crate::renderer::components::{DirectionalLight, LightRole};
    use std::sync::atomic::Ordering::Relaxed;
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let block = renderer.create_cube();
    let look = Material::new(renderer.create_white_texture()).with_pbr(
        Vec4::new(0.8, 0.7, 0.6, 1.0),
        0.8,
        0.0,
    );
    let suns = [
        (Vec3::new(0.3, -0.8, -0.4), 0.0),
        (Vec3::new(0.1, -0.3, 0.9), 0.0),
        (Vec3::new(-0.9, -0.35, -0.1), 0.0),
        (Vec3::new(0.0, -1.0, 0.0), 0.0),
        (Vec3::new(0.5, -0.5, -0.7), 0.03),
    ];
    for (sun, wide) in suns {
        for (pitch, shoal) in [(-0.45, false), (0.15, false), (0.0, true)] {
            let mut drawn = |every: bool| {
                let mut world = World::new();
                let mut time = crate::core::time::Time::new();
                time.update(1.0 / 60.0);
                world.insert_resource(time);
                let mut place = |at: Vec3, size: Vec3| {
                    world.spawn_bundle((
                        Transform::new(at).with_scale(size),
                        GlobalTransform::default(),
                        block.clone(),
                        look.clone(),
                        MeshRenderer::new(),
                    ));
                };
                if !shoal {
                    place(Vec3::new(0.0, -0.5, -60.0), Vec3::new(200.0, 0.5, 200.0));
                }
                for i in 0..if shoal { 3000 } else { 600 } {
                    let share = |k: i32| ((i * k) % 97) as f32 / 97.0;
                    if shoal {
                        let at = Vec3::new(share(31) - 0.5, share(57) - 0.5, share(71) - 0.5);
                        place(Vec3::new(0.0, 4.0, -13.0) + at * 8.0, Vec3::splat(0.04));
                        continue;
                    }
                    let at = Vec3::new(
                        (share(31) - 0.5) * 90.0,
                        share(57) * 9.0,
                        20.0 - (i as f32 / 600.0).powi(2) * 130.0,
                    );
                    place(at, Vec3::splat(0.15 + 0.5 * share(13)));
                }
                world.spawn_bundle((
                    Transform::new(Vec3::ZERO).with_rotation(crate::math::Quat::from_rotation_arc(
                        Vec3::NEG_Z,
                        sun.normalize(),
                    )),
                    GlobalTransform::default(),
                    DirectionalLight::new(Vec3::ONE, 3.0, LightRole::Sun).with_angular_radius(wide),
                ));
                world.spawn_bundle(CameraBundle {
                    position: Vec3::new(0.0, 4.0, 0.0),
                    yaw: -std::f32::consts::FRAC_PI_2,
                    pitch,
                    primary: true,
                    ..Default::default()
                });
                crate::systems::render::ensure_global_transforms(&mut world);
                super::passes::EVERY_CASTER.store(every, Relaxed);
                // (The cascades are fitted to what the frame before drew.)
                picture(&mut renderer, &mut world);
                let shown = picture(&mut renderer, &mut world);
                super::passes::EVERY_CASTER.store(false, Relaxed);
                let stats = world.get_resource::<RenderStats>();
                let casters = stats.map(|s| s.shadow_instances);
                (shown, casters.expect("RenderStats is published"))
            };
            let (shown, culled) = drawn(false);
            let (whole, all) = drawn(true);
            let off = shown.iter().zip(&whole).filter(|(a, b)| a != b).count();
            assert_eq!(off, 0, "sun along {sun}, {wide} wide, pitch {pitch}");
            assert!(culled <= all && culled > 0, "{culled} of {all}");
            println!("sun along {sun}, pitch {pitch}: {culled} casters drawn of {all}");
            // (Down the view's own way: what is ahead shadows nothing nearer. One cascade holds it all.)
            let cascades = crate::renderer::csm::CASCADES_DRAWN;
            if shoal && sun == suns[0].0 && cascades > 1 {
                assert!(culled * 4 < all * 3, "{culled} casters drawn of {all}");
            }
        }
    }
}
