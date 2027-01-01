//! The sea and the sky as they are drawn: on a GPU, with no window (`GpuFrames`).
//!
//! What these pin was all found writing `karayel` (2026-12-24), whose first frame was a pale,
//! plastic sheet of water under a flat grey: the water shader carried its own four waves and a
//! constant for the sky, a hull floated on another sea than the one drawn, and the sky that lit
//! the scene was never seen.
//!
//! ```text
//! cargo test -p gizmo-engine --test ocean -- --ignored
//! ```
#![cfg(all(feature = "window", feature = "render", feature = "physics"))]

use gizmo::core::input::Input;
use gizmo::math::{Lee, Sea, Wave};
use gizmo::prelude::*;
use gizmo::renderer::components::{LightRole, MeshData, PlanarReflection};
use gizmo::renderer::water::{ocean_grid, ShipWaves, Underwater, WakePoint, Water};
use gizmo::renderer::{Clouds, Sky};
use gizmo::simple::{GpuFrames, SimpleSceneState};

const SIZE: u32 = 256;

fn idle(_: &mut World, _: &mut SimpleSceneState, _: f32, _: &Input) {}

/// The frame as `(r, g, b)` rows, or `None` (and a note) without a hardware GPU.
fn draw(setup: impl FnOnce(&mut gizmo::simple::SceneBuilder)) -> Option<Vec<[u8; 3]>> {
    // One renderer at a time: the tests run side by side, and a dozen renderers alive at once ran a
    // graphics card out of memory now and then ("wgpu error: Out of Memory", a different test each
    // time).
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut run = match GpuFrames::new(SIZE, SIZE, move |scene, _state| setup(scene)) {
        Ok(run) => run,
        Err(e) => {
            eprintln!("skipping: no usable GPU adapter ({e})");
            return None;
        }
    };
    // A few frames at a standstill: the clock stays at zero, so the sea is `Sea` at time 0.
    for _ in 0..4 {
        run.frame(0.0, idle);
    }
    if std::env::var("OCEAN_DUMP").is_ok() {
        eprintln!(
            "elapsed after the frames: {:?}",
            run.world
                .get_resource::<gizmo::core::time::Time>()
                .map(|t| t.elapsed())
        );
    }
    let frame: Vec<[u8; 3]> = run
        .capture()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| [p[0], p[1], p[2]])
        .collect();
    // `OCEAN_DUMP=<folder>` keeps each frame as a PPM, to look at when an assertion fails.
    if let Ok(dir) = std::env::var("OCEAN_DUMP") {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = std::thread::current().name().unwrap_or("frame").to_string();
        let mut bytes = format!("P6 {SIZE} {SIZE} 255\n").into_bytes();
        bytes.extend(frame.iter().flatten());
        let _ = std::fs::write(format!("{dir}/{name}-{n}.ppm"), bytes);
    }
    Some(frame)
}

fn water_surface(world: &mut World, cell: f32, inner: u32, alpha: f32) {
    world.spawn_bundle((
        Transform::new(Vec3::ZERO),
        GlobalTransform::default(),
        MeshData::new(ocean_grid(cell, inner, 0)),
        MaterialDesc::new().with_water(Vec4::new(1.0, 1.0, 1.0, alpha)),
        MeshRenderer::new(),
    ));
}

fn marker(world: &mut World, centre: Vec3, half: f32, colour: Vec4) {
    world.spawn_bundle((
        // (`standard_cube` spans ±1.)
        Transform::new(centre).with_scale(Vec3::splat(half)),
        GlobalTransform::default(),
        MeshSource("standard_cube".into()),
        MaterialDesc::new().with_unlit(colour),
        MeshRenderer::new(),
    ));
}

fn camera(world: &mut World, position: Vec3, yaw: f32, pitch: f32) {
    let id = world.spawn_bundle(CameraBundle {
        position,
        yaw,
        pitch,
        primary: true,
        far: 2000.0,
        ..Default::default()
    });
    if let Some(mut c) = world.query_mut::<&mut Camera>().get_mut(id) {
        c.clear_color = Some(Vec3::new(1.0, 0.0, 1.0));
    }
}

fn count(frame: &[[u8; 3]], which: impl Fn([u8; 3]) -> bool) -> usize {
    frame.iter().filter(|p| which(**p)).count()
}

/// A sea of two crossing trains, steep enough that the sway matters.
fn crossing_sea() -> Sea {
    Sea::still(0.0)
        .with_wave(Wave::new(0.3, 9.0, 0.55).with_steepness(0.45))
        .with_wave(Wave::new(1.9, 5.0, 0.25).with_steepness(0.35))
}

/// Seen from straight above: red markers whose undersides are 3 cm over where `placed_by` says
/// the surface is at its highest under them, green ones whose tops are 3 cm under its lowest, on water drawn from `drawn`. Returns
/// how many pixels of each show.
fn markers_over(drawn: Sea, placed_by: Sea) -> Option<(usize, usize)> {
    let frame = draw(move |scene| {
        scene.renderer.set_water(Water::new(drawn).with_foam(0.0));
        let world = &mut *scene.world;
        water_surface(world, 0.125, 96, 1.0);
        for i in 0..8 {
            for j in 0..8 {
                let (x, z) = (i as f32 * 2.4 - 8.4, j as f32 * 2.4 - 8.4);
                // Under all of a marker, not its middle alone: a wave's side is steep enough for the
                // corner of one three centimetres under it to stand out of it.
                let under_it = [-0.15, 0.0, 0.15]
                    .map(|dx| [-0.15, 0.0, 0.15].map(|dz| placed_by.height(x + dx, z + dz, 0.0)));
                let highest = under_it
                    .as_flattened()
                    .iter()
                    .copied()
                    .fold(f32::MIN, f32::max);
                let lowest = under_it
                    .as_flattened()
                    .iter()
                    .copied()
                    .fold(f32::MAX, f32::min);
                let (centre, colour) = if (i + j) % 2 == 0 {
                    (highest + 0.03 + 0.15, Vec4::new(1.0, 0.0, 0.0, 1.0))
                } else {
                    (lowest - 0.03 - 0.15, Vec4::new(0.0, 1.0, 0.0, 1.0))
                };
                marker(world, Vec3::new(x, centre, z), 0.15, colour);
            }
        }
        camera(world, Vec3::new(0.0, 26.0, 0.0), 0.0, -1.5607);
    })?;
    let red = count(&frame, |[r, g, b]| r > 180 && g < 70 && b < 70);
    let green = count(&frame, |[r, g, b]| g > 180 && r < 70 && b < 70);
    Some((red, green))
}

/// Seen from straight above, still water with `drawn`'s waves on it: red markers whose undersides
/// are 3 cm over where `placed_by` says the surface is, green ones whose tops are 3 cm under it.
/// Returns how many pixels of each show.
fn markers_by_a_ship(drawn: Option<ShipWaves>, placed_by: ShipWaves) -> Option<(usize, usize)> {
    let frame = draw(move |scene| {
        scene
            .renderer
            .set_water(Water::new(Sea::still(0.0)).with_foam(0.0));
        scene.renderer.set_ship_waves(drawn.as_slice());
        let world = &mut *scene.world;
        water_surface(world, 0.125, 96, 1.0);
        for i in 0..8 {
            for j in 0..8 {
                let (x, z) = (i as f32 * 2.4 - 8.4, j as f32 * 2.4 - 8.4);
                let h = placed_by.height(Vec2::new(x, z));
                let (centre, colour) = if (i + j) % 2 == 0 {
                    (h + 0.03 + 0.15, Vec4::new(1.0, 0.0, 0.0, 1.0))
                } else {
                    (h - 0.03 - 0.15, Vec4::new(0.0, 1.0, 0.0, 1.0))
                };
                marker(world, Vec3::new(x, centre, z), 0.15, colour);
            }
        }
        camera(world, Vec3::new(0.0, 26.0, 0.0), 0.0, -1.5607);
    })?;
    let red = count(&frame, |[r, g, b]| r > 180 && g < 70 && b < 70);
    let green = count(&frame, |[r, g, b]| g > 180 && r < 70 && b < 70);
    Some((red, green))
}

/// **A ship's waves are drawn where they are reckoned.** A hull making five metres a second, her
/// bow at the edge of the picture and her wake across it, her waves a third again their height (0.43 m):
/// thirty-two markers just over `ShipWaves::height` all show and thirty-two just under it are all
/// covered, to three centimetres. On water with no ship the same markers do not sort so: those
/// placed under a crest stand clear of the still water.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_ship_s_waves_are_drawn_where_they_are_reckoned() {
    // The bow at x = 7 heading +X, having turned a little on her way: the track bends in the picture.
    let track = vec![
        Vec2::new(7.0, 0.0),
        Vec2::new(-1.0, 0.0),
        Vec2::new(-9.0, 1.5),
        Vec2::new(-30.0, 8.0),
        Vec2::new(-60.0, 20.0),
    ];
    let ship = ShipWaves::new(track, 5.0, 12.0).with_strength(1.3);
    let heights: Vec<f32> = (0..64)
        .map(|k| {
            ship.height(Vec2::new(
                (k / 8) as f32 * 2.4 - 8.4,
                (k % 8) as f32 * 2.4 - 8.4,
            ))
        })
        .collect();
    let (low, high) = heights
        .iter()
        .fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
    assert!(
        high > 0.15 && low < -0.15,
        "the markers stand on waves from {low} to {high} m: not much of a test"
    );
    let Some((red, green)) = markers_by_a_ship(Some(ship.clone()), ship.clone()) else {
        return;
    };
    assert!(red > 32 * 4, "the markers over the surface: {red} pixels");
    assert_eq!(green, 0, "a marker under the surface shows through it");
    let Some((_, green)) = markers_by_a_ship(None, ship) else {
        return;
    };
    assert!(
        green > 12,
        "with no ship the markers under her crests should stand clear of the water: {green} pixels"
    );
}

/// **What is put at the sea's height is at the surface that is drawn.** Thirty-two markers just
/// over `Sea::height` all show and thirty-two just under it are all covered — to three
/// centimetres, on waves over half a metre high. The same markers on water drawn from another sea
/// (still water) do not sort that way: the ones placed under a crest stand clear.
#[test]
#[ignore = "requires a GPU adapter"]
fn what_is_put_at_the_sea_s_height_is_at_the_drawn_surface() {
    let sea = crossing_sea();
    let Some((red, green)) = markers_over(sea, sea) else {
        return;
    };
    // A marker is 0.3 m across, seen from 26 m: about 3 × 3 pixels.
    assert!(red > 32 * 4, "the markers over the surface: {red} pixels");
    assert_eq!(green, 0, "a marker under the surface shows through it");
    let Some((_, green)) = markers_over(Sea::still(0.0), sea) else {
        return;
    };
    assert!(
        green > 4 * 4,
        "the control: on still water the markers placed by a rough sea must not all be covered ({green})"
    );
}

/// **A lee is drawn as it is reckoned.** The same markers on a sea with a lee over them — its heart
/// under the middle ones, its edge under the outer — sort as they do in the open: what `Sea::height`
/// says of the calmer water is where that water is drawn. Placed by the open sea, they do not.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_lee_s_calmer_water_is_drawn_where_it_is_reckoned() {
    let open = crossing_sea();
    let sheltered = open.with_lee(Lee::new(Vec2::ZERO, 11.0).with_edge(7.0).with_swell(0.15));
    let Some((red, green)) = markers_over(sheltered, sheltered) else {
        return;
    };
    assert!(red > 32 * 4, "the markers over the surface: {red} pixels");
    assert_eq!(
        green, 0,
        "a marker under the calmer surface shows through it"
    );
    let Some((_, green)) = markers_over(sheltered, open) else {
        return;
    };
    assert!(
        green > 4 * 4,
        "the control: markers placed by the open sea must not all be covered in the lee ({green})"
    );
}

/// Still water over a bottom that slopes up to the surface, seen from above, with surf reaching to
/// `surf` metres of depth: the frame's brightness in three strips — over the shallows by the
/// water's edge, over the middle of the reach, and over deep water.
fn shoaling(surf: f32) -> Option<[f32; 3]> {
    shoaling_on(Sea::still(0.0), surf)
}

/// [`shoaling`], on `sea`.
fn shoaling_on(sea: Sea, surf: f32) -> Option<[f32; 3]> {
    shoaling_in(Water::new(sea).with_surf(surf))
}

/// [`shoaling`], in `water`, whose foam and clarity are set here.
fn shoaling_in(water: Water) -> Option<[f32; 3]> {
    let frame = draw(move |scene| {
        scene.renderer.sky = Some(Sky::uniform([0.7, 0.7, 0.7]));
        scene
            .renderer
            .set_water(water.with_foam(0.5).with_clarity(30.0));
        let world = &mut *scene.world;
        water_surface(world, 0.5, 64, 0.9);
        // A dark slab tilted about Z: its top passes through the surface at x = −6 and is a quarter
        // of a metre deeper with every metre of x.
        let tilt = (-0.25f32).atan();
        world.spawn_bundle((
            Transform::new(Vec3::new(-6.0, 0.0, 0.0) + Quat::from_rotation_z(tilt) * Vec3::NEG_Y)
                .with_rotation(Quat::from_rotation_z(tilt))
                .with_scale(Vec3::new(60.0, 1.0, 40.0)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            MaterialDesc::new().with_unlit(Vec4::new(0.05, 0.05, 0.05, 1.0)),
            MeshRenderer::new(),
        ));
        camera(world, Vec3::new(0.0, 20.0, 0.0), 0.0, -1.5607);
    })?;
    // The camera looks down with +X up the frame: a point x metres along is at the fraction
    // 0.5 − x / 23.1 of its height (20 m up, a 60° field).
    let row = |x: f32| 0.5 - x / 23.1;
    let strip = |from: f32, to: f32| brightness(mean(&frame, (0.2, 0.8), (row(to), row(from))));
    Some([strip(-5.6, -4.8), strip(-4.0, -2.4), strip(4.0, 9.0)])
}

/// **Surf told to keep to the lees whitens no back far from land.** The shoaling bottom stands for
/// anything turned up under the water — a whale's back, a ship's bilge: with
/// [`Water::with_surf_in_lees`] it is as it is with no surf when the sea's only lee is a hundred
/// metres off, and as white as ever inside a lee.
#[test]
#[ignore = "requires a GPU adapter"]
fn surf_can_keep_to_the_lees() {
    let shore = |centre: Vec2| {
        let sea = Sea::still(0.0).with_lee(Lee::new(centre, 60.0).with_edge(10.0).with_swell(1.0));
        shoaling_in(Water::new(sea).with_surf(1.0).with_surf_in_lees())
    };
    let (Some(plain), Some(open), Some(far), Some(near)) = (
        shoaling(0.0),
        shoaling(1.0),
        shore(Vec2::new(100.0, 0.0)),
        shore(Vec2::ZERO),
    ) else {
        return;
    };
    assert!(open[0] > plain[0] + 0.02, "the control: {open:?} {plain:?}");
    for k in 0..3 {
        assert!(
            (far[k] - plain[k]).abs() < 0.004 && (near[k] - open[k]).abs() < 0.004,
            "far from a lee {far:?}, with no surf {plain:?}; in a lee {near:?}, everywhere {open:?}"
        );
    }
}

/// **In a lee the surf is as little as the waves.** The same shoaling bottom inside a lee whose
/// waves are a tenth of the sea's: mid-reach — half a metre to nine tenths deep, where an open
/// beach is laced with white — the water is as it is with no surf at all, and by the edge (0.1 …
/// 0.3 m deep) it is whitened a small part of what the open beach is. In a lee whose waves are
/// half the sea's, the edge is whitened between the two. (It was the same sheet of white in a cove
/// where the sea lies still as on a beach the swell breaks on.)
#[test]
#[ignore = "requires a GPU adapter"]
fn surf_in_a_lee_is_as_little_as_its_waves() {
    let cove = |swell: f32| {
        Sea::still(0.0).with_lee(Lee::new(Vec2::ZERO, 80.0).with_edge(5.0).with_swell(swell))
    };
    let (Some(plain), Some(open), Some(still), Some(half)) = (
        shoaling(0.0),
        shoaling(1.0),
        shoaling_on(cove(0.1), 1.0),
        shoaling_on(cove(0.5), 1.0),
    ) else {
        return;
    };
    assert!(
        open[1] > plain[1] + 0.006 && (still[1] - plain[1]).abs() < 0.004,
        "mid-reach the water is {} with no surf, {} on an open beach, {} in the lee",
        plain[1],
        open[1],
        still[1]
    );
    let whitened = |strip: f32| (strip - plain[0]) / (open[0] - plain[0]);
    assert!(
        whitened(still[0]) < 0.25,
        "by the edge the lee's water is whitened {} of what an open beach's is",
        whitened(still[0])
    );
    assert!(
        whitened(half[0]) > whitened(still[0]) + 0.03 && whitened(half[0]) < 0.9,
        "by the edge: {} of an open beach's white where the waves are half, {} where a tenth",
        whitened(half[0]),
        whitened(still[0])
    );
}

/// Still water before a dark wall that stands in it, seen from low over the water, with surf
/// reaching to `surf` metres: how bright the water just before the wall is, 0–1.
fn before_a_wall(surf: f32) -> Option<f32> {
    let frame = draw(move |scene| {
        // A dim sky and a high sun: the water mirrors the one and is dark, foam is lit by the other.
        scene.renderer.sky = Some(Sky::uniform([0.03, 0.03, 0.03]));
        scene.renderer.set_water(
            Water::new(Sea::still(0.0))
                .with_foam(0.5)
                .with_clarity(30.0)
                .with_surf(surf),
        );
        let world = &mut *scene.world;
        water_surface(world, 0.5, 64, 0.9);
        // The wall's face at x = −6, from four metres over the water to eight under it.
        world.spawn_bundle((
            Transform::new(Vec3::new(-8.0, -2.0, 0.0)).with_scale(Vec3::new(2.0, 6.0, 40.0)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            MaterialDesc::new().with_unlit(Vec4::new(0.05, 0.05, 0.05, 1.0)),
            MeshRenderer::new(),
        ));
        world.spawn_bundle((
            Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(
                Vec3::NEG_Z,
                Vec3::new(-0.3, -0.9, 0.2).normalize(),
            )),
            GlobalTransform::default(),
            DirectionalLight::new(Vec3::ONE, 3.0, LightRole::Sun),
        ));
        // From 1.6 m over the water, fourteen metres off, looking at the foot of the wall.
        camera(
            world,
            Vec3::new(8.0, 1.6, 0.0),
            std::f32::consts::PI,
            -0.1138,
        );
    })?;
    // The wall's waterline is across the middle of the frame; the three metres of water before it
    // are the dozen rows under that.
    Some(brightness(mean(&frame, (0.2, 0.8), (0.505, 0.55))))
}

/// **Surf reaches as far out from a beach seen from the sea as from the same beach seen from above.**
/// Over a bottom that falls a quarter of a metre a metre, the water eight to ten metres off the
/// water's edge is two metres deep and more — past a surf that reaches to one — and is the water
/// without surf, from low over the sea as from overhead. The depth was taken along the eye's line,
/// which from low over the water meets the shelving bottom far ahead and near the surface: the band
/// of white ran many metres out to sea.
#[test]
#[ignore = "requires a GPU adapter"]
fn surf_reaches_no_further_seen_from_low_over_the_sea() {
    let off_the_beach = |surf: f32| {
        let frame = draw(move |scene| {
            scene.renderer.sky = Some(Sky::uniform([0.03, 0.03, 0.03]));
            scene.renderer.set_water(
                Water::new(Sea::still(0.0))
                    .with_foam(0.5)
                    .with_clarity(30.0)
                    .with_surf(surf),
            );
            let world = &mut *scene.world;
            water_surface(world, 0.5, 64, 0.9);
            // The slab of `shoaling`: through the surface at x = −6, a quarter of a metre deeper a
            // metre of x.
            let tilt = (-0.25f32).atan();
            world.spawn_bundle((
                Transform::new(
                    Vec3::new(-6.0, 0.0, 0.0) + Quat::from_rotation_z(tilt) * Vec3::NEG_Y,
                )
                .with_rotation(Quat::from_rotation_z(tilt))
                .with_scale(Vec3::new(60.0, 1.0, 40.0)),
                GlobalTransform::default(),
                MeshSource("standard_cube".into()),
                MaterialDesc::new().with_unlit(Vec4::new(0.05, 0.05, 0.05, 1.0)),
                MeshRenderer::new(),
            ));
            world.spawn_bundle((
                Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(
                    Vec3::NEG_Z,
                    Vec3::new(-0.3, -0.9, 0.2).normalize(),
                )),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::ONE, 3.0, LightRole::Sun),
            ));
            // From 1.6 m over the water, twenty metres off the water's edge, looking at it.
            camera(
                world,
                Vec3::new(14.0, 1.6, 0.0),
                std::f32::consts::PI,
                -0.113,
            );
        })?;
        // The water eight to ten metres off the edge: the rows a little under the frame's middle.
        Some(brightness(mean(&frame, (0.2, 0.8), (0.519, 0.544))))
    };
    let (Some(plain), Some(surf)) = (off_the_beach(0.0), off_the_beach(1.0)) else {
        return;
    };
    assert!(
        (surf - plain).abs() < 0.02,
        "two metres of water off a beach is {surf} with surf and {plain} without"
    );
}

/// **The edge of what lies under water draws no line of surf.** A slab three metres under still
/// water that ends under the middle of the view, with nothing past it: the water with surf is the
/// water without, at every pixel. The bottom's face is worked out from its points under neighbouring
/// pixels, and across such an edge those are no face: the depth worked out from them was a dotted
/// white line along the edge of an island's sea bed.
#[test]
#[ignore = "requires a GPU adapter"]
fn the_edge_of_a_sunken_floor_draws_no_surf() {
    let over_the_edge = |surf: f32| {
        draw(move |scene| {
            scene.renderer.sky = Some(Sky::uniform([0.03, 0.03, 0.03]));
            scene.renderer.set_water(
                Water::new(Sea::still(0.0))
                    .with_foam(0.5)
                    .with_clarity(30.0)
                    .with_surf(surf),
            );
            let world = &mut *scene.world;
            water_surface(world, 0.5, 64, 0.9);
            // Its top three metres down, from x = −40 to x = 0; its edge runs askew across the view.
            world.spawn_bundle((
                Transform::new(Vec3::new(-20.0, -3.5, 0.0))
                    .with_rotation(Quat::from_rotation_y(0.3))
                    .with_scale(Vec3::new(20.0, 0.5, 40.0)),
                GlobalTransform::default(),
                MeshSource("standard_cube".into()),
                MaterialDesc::new().with_unlit(Vec4::new(0.3, 0.3, 0.3, 1.0)),
                MeshRenderer::new(),
            ));
            world.spawn_bundle((
                Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(
                    Vec3::NEG_Z,
                    Vec3::new(-0.3, -0.9, 0.2).normalize(),
                )),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::ONE, 3.0, LightRole::Sun),
            ));
            camera(world, Vec3::new(12.0, 5.0, 0.0), std::f32::consts::PI, -0.4);
        })
    };
    let (Some(plain), Some(surf)) = (over_the_edge(0.0), over_the_edge(1.5)) else {
        return;
    };
    let whitened = plain
        .iter()
        .zip(&surf)
        .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 12))
        .count();
    assert_eq!(
        whitened, 0,
        "pixels of the water over a sunken floor's edge that surf changed"
    );
}

/// **Surf is for a bottom that shelves, not for a wall standing in the water.** Before a wall — a
/// hull's side, a quay — water with surf is the water without. Seen from low over the water the
/// eye's line meets the wall under water within the surf's reach for metres out from it, and what
/// was drawn there was a white stripe along a ship's side.
#[test]
#[ignore = "requires a GPU adapter"]
fn surf_leaves_a_wall_standing_in_the_water_alone() {
    let (Some(plain), Some(surf)) = (before_a_wall(0.0), before_a_wall(1.5)) else {
        return;
    };
    assert!(
        (surf - plain).abs() < 0.02,
        "the water before the wall is {surf} with surf and {plain} without"
    );
}

/// **Surf whitens the water over a bottom that comes up under it**, most by the water's edge, and
/// leaves deep water alone; without it there is none (the hand's width of foam at the very edge is
/// all a shore had).
#[test]
#[ignore = "requires a GPU adapter"]
fn surf_whitens_the_water_over_a_shoaling_bottom() {
    let (Some(plain), Some(surf)) = (shoaling(0.0), shoaling(1.0)) else {
        return;
    };
    assert!(
        surf[0] > plain[0] + 0.08 && surf[0] > surf[1] + 0.05,
        "by the edge (0.1 … 0.3 m deep) the water is {} with surf and {} without; mid-reach \
         (0.5 … 0.9 m) {}",
        surf[0],
        plain[0],
        surf[1]
    );
    assert!(
        surf[1] > plain[1] + 0.006,
        "mid-reach the water is {} with surf, {} without",
        surf[1],
        plain[1]
    );
    assert!(
        (surf[2] - plain[2]).abs() < 0.01,
        "deep water is {} with surf and {} without",
        surf[2],
        plain[2]
    );
}

/// The mean colour of a rectangle of the frame, as fractions of its size.
fn mean(frame: &[[u8; 3]], x: (f32, f32), y: (f32, f32)) -> [f32; 3] {
    let (x0, x1) = ((x.0 * SIZE as f32) as usize, (x.1 * SIZE as f32) as usize);
    let (y0, y1) = ((y.0 * SIZE as f32) as usize, (y.1 * SIZE as f32) as usize);
    let mut sum = [0.0f32; 3];
    let mut n = 0.0;
    for yy in y0..y1 {
        for xx in x0..x1 {
            let p = frame[yy * SIZE as usize + xx];
            for c in 0..3 {
                sum[c] += f32::from(p[c]);
            }
            n += 1.0;
        }
    }
    sum.map(|s| s / n / 255.0)
}

/// Still water seen low across it, under `sky`.
fn water_under(sky: Sky) -> Option<Vec<[u8; 3]>> {
    draw(move |scene| {
        scene.renderer.sky = Some(sky);
        scene
            .renderer
            .set_water(Water::new(Sea::still(0.0)).with_foam(0.0));
        let world = &mut *scene.world;
        water_surface(world, 4.0, 64, 1.0);
        camera(world, Vec3::new(0.0, 1.5, 0.0), 0.0, -0.12);
    })
}

/// **Water mirrors the sky it is under.** Seen at a grazing angle, still water under a red sky is
/// red and under a blue one blue — it was the same fixed blue under both.
#[test]
#[ignore = "requires a GPU adapter"]
fn water_mirrors_the_sky_it_is_under() {
    let red_sky = Sky::uniform([0.8, 0.05, 0.05]);
    let blue_sky = Sky::uniform([0.05, 0.05, 0.8]);
    let (Some(red), Some(blue)) = (water_under(red_sky), water_under(blue_sky)) else {
        return;
    };
    // The far water, just under the horizon (which is a little above the middle of the frame).
    let far = |f: &[[u8; 3]]| mean(f, (0.3, 0.7), (0.56, 0.62));
    let (r, b) = (far(&red), far(&blue));
    assert!(
        r[0] > 2.0 * r[2] && r[0] > 0.3,
        "under a red sky the far water is {r:?}"
    );
    assert!(
        b[2] > 2.0 * b[0] && b[2] > 0.3,
        "under a blue sky the far water is {b:?}"
    );
}

/// The sky over open water, the sun low in front of the camera.
fn sky_frame(sky: Sky) -> Option<Vec<[u8; 3]>> {
    draw(move |scene| {
        scene.renderer.sky = Some(sky);
        let world = &mut *scene.world;
        // The sun 10° up, shining toward −X: it stands toward +X, where the camera looks.
        world.spawn_bundle((
            Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(
                Vec3::NEG_Z,
                Vec3::new(-0.9848, -0.1736, 0.0),
            )),
            GlobalTransform::default(),
            DirectionalLight::new(Vec3::new(1.0, 0.8, 0.6), 3.0, LightRole::Sun),
        ));
        camera(world, Vec3::new(0.0, 2.0, 0.0), 0.0, 0.1745);
    })
}

/// **The sky that lights the scene is the sky behind it.** An atmosphere is drawn where nothing
/// else is — not the camera's clear colour (magenta here) — brightest round the sun, bluer and
/// darker away from it and overhead, with the sun's disc where the sun stands; and a sky told
/// not to be the background leaves the clear colour there, as every sky did.
#[test]
#[ignore = "requires a GPU adapter"]
fn the_sky_that_lights_the_scene_is_behind_it() {
    let Some(frame) = sky_frame(Sky::atmosphere(3.0, [0.02, 0.06, 0.09])) else {
        return;
    };
    let magenta = |[r, g, b]: [u8; 3]| r > 200 && g < 60 && b > 200;
    assert_eq!(count(&frame, magenta), 0, "the clear colour shows");
    // The camera looks 10° up at the sun, which is 10° up: the disc is at the middle of the frame.
    let disc = mean(&frame, (0.49, 0.51), (0.49, 0.51));
    assert!(disc.iter().all(|c| *c > 0.9), "the sun's disc is {disc:?}");
    // Beside the sun the sky glows warm; high up and off to the side it is darker and bluer.
    let glow = mean(&frame, (0.36, 0.44), (0.46, 0.54));
    let high = mean(&frame, (0.02, 0.12), (0.02, 0.12));
    assert!(
        glow[0] + glow[1] + glow[2] > 1.25 * (high[0] + high[1] + high[2]),
        "the sky beside the sun is {glow:?}, the far corner {high:?}"
    );
    assert!(
        high[2] / high[0].max(1e-3) > glow[2] / glow[0].max(1e-3),
        "away from a low sun the sky is bluer: {high:?} against {glow:?}"
    );
    // Ozone takes the yellow-green out of a low sun's long path: without it this corner is olive.
    assert!(
        high[2] > high[1],
        "away from a low sun the sky is blue, not green: {high:?}"
    );
    let Some(hidden) = sky_frame(Sky::atmosphere(3.0, [0.02, 0.06, 0.09]).with_background(false))
    else {
        return;
    };
    // (Away from the sun, whose light in the air still glows over it.)
    let corner = mean(&hidden, (0.02, 0.12), (0.02, 0.12));
    assert!(
        corner[0] > 0.7 && corner[2] > 0.7 && corner[1] < 0.3,
        "a sky that is not the background leaves the clear colour: {corner:?}"
    );
}

/// Blended water over a white floor `depth` metres down, seen from above: the mean colour of the
/// middle of the frame.
fn floor_through(depth: f32) -> Option<[f32; 3]> {
    let frame = draw(move |scene| {
        scene.renderer.sky = Some(Sky::uniform([0.2, 0.2, 0.2]));
        scene
            .renderer
            .set_water(Water::new(Sea::still(0.0)).with_foam(0.0).with_clarity(6.0));
        let world = &mut *scene.world;
        water_surface(world, 1.0, 16, 0.9);
        world.spawn_bundle((
            Transform::new(Vec3::new(0.0, -depth - 1.0, 0.0))
                .with_scale(Vec3::new(40.0, 1.0, 40.0)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            MaterialDesc::new().with_unlit(Vec4::new(1.0, 1.0, 1.0, 1.0)),
            MeshRenderer::new(),
        ));
        camera(world, Vec3::new(0.0, 8.0, 0.0), 0.0, -1.5607);
    })?;
    Some(mean(&frame, (0.4, 0.6), (0.4, 0.6)))
}

/// **Water shows what is under it, and hides it with depth.** A white floor a hand under the
/// surface is nearly white; six metres down it is dim and has lost its red before its blue; thirty
/// metres down it is gone. (A water surface was a sheet of one colour over whatever lay beneath.)
#[test]
#[ignore = "requires a GPU adapter"]
fn water_shows_what_is_under_it_and_hides_it_with_depth() {
    let (Some(shallow), Some(mid), Some(deep)) =
        (floor_through(0.1), floor_through(6.0), floor_through(30.0))
    else {
        return;
    };
    assert!(
        shallow.iter().all(|c| *c > 0.8),
        "a hand under: {shallow:?}"
    );
    assert!(
        mid[2] < shallow[2] && mid[0] < mid[2] * 0.75,
        "six metres down: {mid:?}"
    );
    assert!(
        deep.iter().all(|c| *c < 0.25) && deep[0] < mid[0],
        "thirty metres down: {deep:?}"
    );
}

/// Still water seen from straight above under a sun `sun_from` shines from, with `wake` laid on it
/// and, if asked, a slab hanging three metres over the strip `x` −6 … −2.
fn water_from_above(wake: Vec<WakePoint>, to_sun: Vec3, slab: bool) -> Option<Vec<[u8; 3]>> {
    draw(move |scene| {
        scene.renderer.sky = Some(Sky::uniform([0.15, 0.15, 0.15]));
        scene
            .renderer
            .set_water(Water::new(Sea::still(0.0)).with_ripples(0.0));
        scene.renderer.set_wake(&wake);
        let world = &mut *scene.world;
        water_surface(world, 0.5, 48, 1.0);
        world.spawn_bundle((
            Transform::new(Vec3::ZERO)
                .with_rotation(Quat::from_rotation_arc(Vec3::NEG_Z, -to_sun.normalize())),
            GlobalTransform::default(),
            DirectionalLight::new(Vec3::ONE, 3.0, LightRole::Sun),
        ));
        if slab {
            world.spawn_bundle((
                Transform::new(Vec3::new(-4.0, 3.0, 0.0)).with_scale(Vec3::new(2.0, 0.1, 5.0)),
                GlobalTransform::default(),
                MeshSource("standard_cube".into()),
                MaterialDesc::new().with_pbr(Vec4::new(0.5, 0.5, 0.5, 1.0), 0.8, 0.0),
                MeshRenderer::new(),
            ));
        }
        camera(world, Vec3::new(0.0, 22.0, 0.0), 0.0, -1.5607);
    })
}

fn brightness(c: [f32; 3]) -> f32 {
    (c[0] + c[1] + c[2]) / 3.0
}

/// **A wake whitens the water where it is laid, and nowhere else.** A run of patches along the
/// middle of the frame is a white band there; the water beside it is as dark as water with no wake
/// at all.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_wake_whitens_the_water_where_it_is_laid() {
    let wake: Vec<WakePoint> = (0..13)
        .map(|i| WakePoint::new(Vec2::new(i as f32 - 6.0, 0.0), 1.6, 1.0))
        .collect();
    let sun = Vec3::new(0.2, 1.0, 0.1);
    let (Some(laid), Some(bare)) = (
        water_from_above(wake, sun, false),
        water_from_above(Vec::new(), sun, false),
    ) else {
        return;
    };
    // Seen from above with the camera's top toward +X, the band runs up the middle of the frame; a
    // strip well to one side of it is open water. (Below the middle: the sun's glint is above it.)
    let band = |f: &[[u8; 3]]| brightness(mean(f, (0.48, 0.52), (0.55, 0.7)));
    let beside = |f: &[[u8; 3]]| brightness(mean(f, (0.15, 0.25), (0.55, 0.7)));
    assert!(
        band(&laid) > 0.7 && band(&laid) > 1.5 * beside(&laid),
        "the wake is {} and the water beside it {}",
        band(&laid),
        beside(&laid)
    );
    assert!(
        (beside(&laid) - beside(&bare)).abs() < 0.03 && (band(&bare) - beside(&bare)).abs() < 0.05,
        "without a wake the middle is {} and the side {}; with one the side is {}",
        band(&bare),
        beside(&bare),
        beside(&laid)
    );
}

/// **Water takes the sun's shadow.** White water under a slanting sun, a slab hanging over part of
/// it: the foam in the slab's shadow is darker than the foam in the sun. (It was as bright: the
/// water's shader held the shadow maps and did not read them.)
/// A matt floor under an atmosphere, with a sun too faint to light it itself: what lights it is the
/// sky, which is the day's while the sun is up and the night's once it is down. The forward-only path
/// lights by a cube of the sky that was drawn without the sun (`EnvInputs` left it out of a set sky's
/// inputs, as a hand-set gradient has no use for it), so there an atmosphere lit every surface by
/// its night at noon.
fn floor_under(to_sun: Vec3) -> Option<f32> {
    let frame = draw(move |scene| {
        scene.renderer.sky = Some(Sky::atmosphere(3.0, [0.1, 0.1, 0.1]));
        let world = &mut *scene.world;
        world.spawn_bundle((
            Transform::new(Vec3::new(0.0, -1.0, 0.0)).with_scale(Vec3::new(40.0, 1.0, 40.0)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            MaterialDesc::new().with_pbr(Vec4::new(0.9, 0.9, 0.9, 1.0), 1.0, 0.0),
            MeshRenderer::new(),
        ));
        world.spawn_bundle((
            Transform::new(Vec3::ZERO)
                .with_rotation(Quat::from_rotation_arc(Vec3::NEG_Z, -to_sun.normalize())),
            GlobalTransform::default(),
            DirectionalLight::new(Vec3::ONE, 1.0e-4, LightRole::Sun),
        ));
        camera(world, Vec3::new(0.0, 6.0, 0.0), 0.0, -1.2);
    })?;
    Some(brightness(mean(&frame, (0.3, 0.7), (0.4, 0.8))))
}

#[test]
#[ignore = "requires a GPU adapter"]
fn an_atmosphere_lights_by_its_day_while_the_sun_is_up() {
    let (Some(day), Some(night)) = (
        floor_under(Vec3::new(0.5, 0.7, 0.2)),
        floor_under(Vec3::new(0.5, -0.5, 0.2)),
    ) else {
        return;
    };
    assert!(
        day > 0.3 && day > 2.5 * night,
        "a floor under a day's sky is {day} of 1, under a night's {night}"
    );
}

/// Clouds fill about their share of the sky, more of it the more cover they are given and none of
/// it at none; where they are, the sky is another colour; and water under them reflects them.
#[test]
#[ignore = "requires a GPU adapter"]
fn clouds_fill_their_share_of_the_sky_and_the_water_reflects_them() {
    let air = Sky::atmosphere(3.0, [0.02, 0.06, 0.09]);
    let (Some(clear), Some(none), Some(some), Some(most)) = (
        sky_frame(air),
        sky_frame(air.with_clouds(Clouds::new(0.0))),
        sky_frame(air.with_clouds(Clouds::new(0.4))),
        sky_frame(air.with_clouds(Clouds::new(0.85))),
    ) else {
        return;
    };
    // The share of the sky's pixels (the top two fifths of the frame, clear of the horizon's haze
    // and of the sun's disc) that are not the clear sky's.
    let clouded = |f: &[[u8; 3]]| {
        let rows = SIZE as usize * 2 / 5;
        let other = |i: &usize| f[*i].iter().zip(clear[*i]).any(|(a, b)| a.abs_diff(b) > 10);
        (0..rows * SIZE as usize).filter(other).count() as f32 / (rows * SIZE as usize) as f32
    };
    let (none, some, most) = (clouded(&none), clouded(&some), clouded(&most));
    assert!(
        none < 0.001,
        "no cover is a clear sky: {none} of it differs"
    );
    assert!(
        some > 0.1 && some < 0.7 && most > some + 0.15 && most > 0.6,
        "cover of 0.4 clouds {some} of the sky, of 0.85 {most}"
    );
    // Still water under the same low sun (which is what lights a cloud).
    let under = |sky: Sky| {
        draw(move |scene| {
            scene.renderer.sky = Some(sky);
            scene
                .renderer
                .set_water(Water::new(Sea::still(0.0)).with_foam(0.0));
            let world = &mut *scene.world;
            water_surface(world, 4.0, 64, 1.0);
            world.spawn_bundle((
                Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(
                    Vec3::NEG_Z,
                    Vec3::new(-0.9848, -0.1736, 0.0),
                )),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::new(1.0, 0.8, 0.6), 3.0, LightRole::Sun),
            ));
            camera(world, Vec3::new(0.0, 1.5, 0.0), 0.0, -0.12);
        })
    };
    let (Some(under_clear), Some(under_cloud)) =
        (under(air), under(air.with_clouds(Clouds::new(0.85))))
    else {
        return;
    };
    let lower = SIZE as usize * SIZE as usize * 3 / 5;
    let differing = under_clear[lower..]
        .iter()
        .zip(&under_cloud[lower..])
        .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 10))
        .count() as f32
        / (SIZE as usize * SIZE as usize - lower) as f32;
    assert!(
        differing > 0.2,
        "the water under the clouds is the water under a clear sky over all but {differing} of it"
    );
}

/// **Lightning lights the clouds from inside**: the sky is brighter for it, most toward the stroke, and
/// a sky without clouds is not.
#[test]
#[ignore = "requires a GPU adapter"]
fn lightning_lights_the_clouds_it_is_in() {
    let air = Sky::atmosphere(3.0, [0.02, 0.06, 0.09]).with_intensity(0.1);
    let clouds = Clouds::new(0.85);
    // (The camera looks along +X.)
    let (ahead, back) = (0.0, std::f32::consts::PI);
    let (Some(dark), Some(near), Some(behind), Some(clear), Some(clear_lit)) = (
        sky_frame(air.with_clouds(clouds)),
        sky_frame(air.with_clouds(clouds.flashing(ahead, 1.0))),
        sky_frame(air.with_clouds(clouds.flashing(back, 1.0))),
        sky_frame(air),
        sky_frame(air.with_clouds(Clouds::new(0.0).flashing(ahead, 1.0))),
    ) else {
        return;
    };
    let mean = |f: &[[u8; 3]]| {
        let sky = &f[..SIZE as usize * SIZE as usize * 2 / 5];
        sky.iter().map(|p| f32::from(p[2])).sum::<f32>() / sky.len() as f32
    };
    let (dark, near, behind) = (mean(&dark), mean(&near), mean(&behind));
    println!("the sky is {dark} of 255, {near} with a stroke ahead, {behind} with one behind");
    assert!(
        near > behind + 15.0 && behind > dark + 2.0,
        "the sky is {dark} of 255, {near} with a stroke ahead and {behind} with one behind"
    );
    assert_eq!(clear, clear_lit, "there is nothing in a clear sky to light");
}

/// **The sea shows the lightning over it**, on every path: still water under a flash ahead is brighter than
/// under the same clouds dark, and under a sky with no clouds it is the same water.
#[test]
#[ignore = "requires a GPU adapter"]
fn water_shows_the_lightning_over_it() {
    let sea = |clouds: Clouds| {
        draw(move |scene| {
            scene.renderer.sky = Some(
                Sky::atmosphere(3.0, [0.02, 0.06, 0.09])
                    .with_intensity(0.1)
                    .with_clouds(clouds),
            );
            scene
                .renderer
                .set_water(Water::new(Sea::still(0.0)).with_ripples(0.0));
            water_surface(&mut *scene.world, 0.5, 64, 1.0);
            // (Looking along +X and down, at water alone.)
            camera(&mut *scene.world, Vec3::new(0.0, 1.0, 0.0), 0.0, -0.6);
        })
    };
    let mean = |f: &[[u8; 3]]| f.iter().map(|p| f32::from(p[2])).sum::<f32>() / f.len() as f32;
    let clouds = Clouds::new(0.85);
    let (Some(dark), Some(lit), Some(clear), Some(clear_lit)) = (
        sea(clouds),
        sea(clouds.flashing(0.0, 3.0)),
        sea(Clouds::new(0.0)),
        sea(Clouds::new(0.0).flashing(0.0, 3.0)),
    ) else {
        return;
    };
    let (dark, lit) = (mean(&dark), mean(&lit));
    println!("the sea is {dark} of 255, {lit} under a flash");
    assert!(lit > dark + 3.0, "the sea is {dark}, {lit} under a flash");
    assert_eq!(clear, clear_lit, "nothing in a clear sky flashes");
}

/// **Water with a mirror shows the clouds it is under**: they are in its capture, and come from
/// there (the sky each face reflects for itself is the clear one — worked out per face as well, the
/// clouds were worked out twice a pixel). Still water under a clouded sky is another picture from
/// still water under a clear one, over much of it.
#[test]
#[ignore = "requires a GPU adapter"]
fn mirrored_water_shows_the_clouds_it_is_under() {
    let under = |sky: Sky| {
        draw(move |scene| {
            scene.renderer.sky = Some(sky);
            scene
                .renderer
                .set_water(Water::new(Sea::still(0.0)).with_foam(0.0));
            let world = &mut *scene.world;
            let water = world.spawn_bundle((
                Transform::new(Vec3::ZERO),
                GlobalTransform::default(),
                MeshData::new(ocean_grid(4.0, 64, 0)),
                MaterialDesc::new().with_water(Vec4::new(1.0, 1.0, 1.0, 1.0)),
                MeshRenderer::new(),
            ));
            world.add_component(water, PlanarReflection::water().plain());
            world.spawn_bundle((
                Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(
                    Vec3::NEG_Z,
                    Vec3::new(-0.9848, -0.1736, 0.0),
                )),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::new(1.0, 0.8, 0.6), 3.0, LightRole::Sun),
            ));
            camera(world, Vec3::new(0.0, 1.5, 0.0), 0.0, -0.12);
        })
    };
    let air = Sky::atmosphere(3.0, [0.02, 0.06, 0.09]);
    let (Some(clear), Some(clouded)) = (under(air), under(air.with_clouds(Clouds::new(0.85))))
    else {
        return;
    };
    let lower = SIZE as usize * SIZE as usize * 3 / 5;
    let differing = clear[lower..]
        .iter()
        .zip(&clouded[lower..])
        .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 10))
        .count() as f32
        / (SIZE as usize * SIZE as usize - lower) as f32;
    assert!(
        differing > 0.2,
        "the mirrored water under the clouds is the water under a clear sky over all but \
         {differing} of it"
    );
}

/// A choppy sea under a low sun's sky, seen from just above it looking along it: plain, or with a
/// mirror's capture to reflect by (`PlanarReflection::water`), and with or without a red block
/// standing in it ahead.
fn choppy_sea(mirror: bool, block: bool) -> Option<Vec<[u8; 3]>> {
    draw(move |scene| {
        scene.renderer.sky = Some(Sky::atmosphere(3.0, [0.02, 0.06, 0.09]));
        let sea = Sea::from_wind(0.4, 8.0, 0.0);
        scene.renderer.set_water(Water::new(sea).with_foam(0.0));
        let world = &mut *scene.world;
        let water = world.spawn_bundle((
            Transform::new(Vec3::ZERO),
            GlobalTransform::default(),
            MeshData::new(ocean_grid(1.0, 48, 4)),
            MaterialDesc::new().with_water(Vec4::new(1.0, 1.0, 1.0, 1.0)),
            MeshRenderer::new(),
        ));
        if mirror {
            world.add_component(water, PlanarReflection::water());
        }
        if block {
            marker(
                world,
                Vec3::new(30.0, 4.0, 0.0),
                4.0,
                Vec4::new(1.0, 0.0, 0.0, 1.0),
            );
        }
        // The sun low and off to one side, behind the camera's right shoulder.
        let to_sun = Vec3::new(-0.6, 0.2, 0.75).normalize();
        world.spawn_bundle((
            Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(Vec3::NEG_Z, -to_sun)),
            GlobalTransform::default(),
            DirectionalLight::new(Vec3::new(1.0, 0.7, 0.45), 4.0, LightRole::Sun),
        ));
        camera(world, Vec3::new(0.0, 5.0, 0.0), 0.0, -0.12);
    })
}

/// Water that has a mirror's capture to reflect by still reflects the sky each of its faces' own
/// way: the capture is what a flat mirror would show, and laid over every face of a rough sea it
/// made the surface an oiled sheet. With nothing standing in the water, the sea with a mirror is
/// the sea without one; and what does stand in it is still reflected.
#[test]
#[ignore = "requires a GPU adapter"]
fn mirrored_water_reflects_the_sky_each_face_s_own_way() {
    let (Some(plain), Some(mirrored), Some(with_block)) = (
        choppy_sea(false, false),
        choppy_sea(true, false),
        choppy_sea(true, true),
    ) else {
        return;
    };
    // The water in the lower half of the frame: how light it is, and how much it varies — its
    // faces lit by different parts of the sky.
    let stats = |f: &[[u8; 3]]| {
        let rows = (SIZE as usize * 6 / 10)..(SIZE as usize * 95 / 100);
        let lights: Vec<f32> = rows
            .flat_map(|r| (0..SIZE as usize).map(move |c| r * SIZE as usize + c))
            .map(|i| (f32::from(f[i][0]) + f32::from(f[i][1]) + f32::from(f[i][2])) / 765.0)
            .collect();
        let mean = lights.iter().sum::<f32>() / lights.len() as f32;
        let spread =
            (lights.iter().map(|l| (l - mean).powi(2)).sum::<f32>() / lights.len() as f32).sqrt();
        (mean, spread)
    };
    let ((plain_mean, plain_spread), (mean, spread)) = (stats(&plain), stats(&mirrored));
    assert!(
        plain_spread > 0.01,
        "the plain sea's faces differ: a spread of {plain_spread}"
    );
    assert!(
        (mean - plain_mean).abs() < 0.15 * plain_mean && spread > 0.7 * plain_spread,
        "with a mirror the sea is {mean} ± {spread}; without, {plain_mean} ± {plain_spread}"
    );
    // The block stands ahead, over the middle of the frame: its reflection is red water under it.
    let red = |f: &[[u8; 3]]| {
        f[SIZE as usize * SIZE as usize / 2..]
            .iter()
            .filter(|[r, g, b]| *r > 60 && u16::from(*r) > 2 * u16::from(*g) && r > b)
            .count()
    };
    assert!(
        red(&with_block) > red(&mirrored) + 40,
        "the block is reflected: {} red pixels of water against {} with no block",
        red(&with_block),
        red(&mirrored)
    );
}

/// Two patches joined are the ends of one band: the water between them is white, however far
/// apart they are. Unjoined, they are two patches with open water between.
#[test]
#[ignore = "requires a GPU adapter"]
fn joined_patches_are_one_band() {
    let sun = Vec3::new(0.2, 1.0, 0.1);
    // Twelve metres apart along X (up the frame), two metres in radius.
    let ends = |joined: bool| {
        let far = WakePoint::new(Vec2::new(6.0, 0.0), 2.0, 1.0);
        vec![
            WakePoint::new(Vec2::new(-6.0, 0.0), 2.0, 1.0),
            if joined { far.joined() } else { far },
        ]
    };
    let (Some(band), Some(apart)) = (
        water_from_above(ends(true), sun, false),
        water_from_above(ends(false), sun, false),
    ) else {
        return;
    };
    // The middle of the frame is half way between them; a patch is a quarter of the way up or down.
    let middle = |f: &[[u8; 3]]| brightness(mean(f, (0.48, 0.52), (0.47, 0.53)));
    let at_a_patch = |f: &[[u8; 3]]| brightness(mean(f, (0.48, 0.52), (0.71, 0.76)));
    assert!(
        at_a_patch(&apart) > 0.7 && middle(&apart) < 0.6 * at_a_patch(&apart),
        "unjoined: a patch is {}, the water between the two {}",
        at_a_patch(&apart),
        middle(&apart)
    );
    assert!(
        middle(&band) > 0.9 * at_a_patch(&band),
        "joined: a patch is {}, the band between the two {}",
        at_a_patch(&band),
        middle(&band)
    );
}

/// A wake that has thinned is broken: foam in streaks and threads with churned water between them,
/// not the whole band still white (as it was when overlapping patches were summed) nor a dimmer
/// sheet of the same shape.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_thinning_wake_breaks_into_lace() {
    let sun = Vec3::new(0.3, 1.0, 0.2);
    let band = |strength: f32| -> Vec<WakePoint> {
        (-8..=8)
            .map(|i| WakePoint::new(Vec2::new(i as f32 * 1.5, 0.0), 6.0, strength))
            .collect()
    };
    let (Some(thick), Some(thin), Some(bare)) = (
        water_from_above(band(1.0), sun, false),
        water_from_above(band(0.5), sun, false),
        water_from_above(Vec::new(), sun, false),
    ) else {
        return;
    };
    // The middle of the band, clear of its edges and of the sun's glint.
    let pixels = |f: &[[u8; 3]]| -> Vec<f32> {
        let at = |v: f32| (v * SIZE as f32) as usize;
        (at(0.55)..at(0.72))
            .flat_map(|row| (at(0.44)..at(0.56)).map(move |col| (row, col)))
            .map(|(row, col)| {
                let p = f[row * SIZE as usize + col];
                (f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2])) / 765.0
            })
            .collect()
    };
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
    let (white, water) = (mean(&pixels(&thick)), mean(&pixels(&bare)));
    let mut thin = pixels(&thin);
    thin.sort_by(f32::total_cmp);
    // How far from open water (0) to the whole wake (1) a pixel is.
    let toward_white = |p: f32| (p - water) / (white - water);
    let foam = thin.iter().filter(|p| toward_white(**p) > 0.7).count() as f32 / thin.len() as f32;
    let darkest = toward_white(thin[thin.len() / 10]);
    assert!(
        foam > 0.05 && foam < 0.85 && darkest < 0.6,
        "of a wake at half its strength {foam} is white, and its darkest tenth is {darkest} of the way \
         from open water ({water}) to the whole wake ({white})"
    );
}

#[test]
#[ignore = "requires a GPU adapter"]
fn water_takes_the_sun_s_shadow() {
    // White water over the whole middle of the frame.
    let wake: Vec<WakePoint> = (0..9)
        .flat_map(|i| (0..5).map(move |j| (i, j)))
        .map(|(i, j)| {
            WakePoint::new(
                Vec2::new(i as f32 * 2.0 - 8.0, j as f32 * 2.0 - 4.0),
                3.2,
                1.0,
            )
        })
        .collect();
    // The sun 45° up on the −X side, shining toward +X: the slab's shadow falls three metres to its +X.
    let sun = Vec3::new(-1.0, 1.0, 0.0);
    let (Some(shaded), Some(open)) = (
        water_from_above(wake.clone(), sun, true),
        water_from_above(wake, sun, false),
    ) else {
        return;
    };
    // The slab covers x −6 … −2 (and hides the water under it from above); its shadow lies on
    // x −3 … 1, of which −1.5 … 0.5 is clear of the slab. The frame is about 25 m across, +X up it.
    let patch = |f: &[[u8; 3]], x: f32| {
        let v = 0.5 - x / 25.4;
        brightness(mean(f, (0.45, 0.55), (v - 0.02, v + 0.02)))
    };
    let (in_shadow, in_sun) = (patch(&shaded, -0.5), patch(&shaded, 5.0));
    assert!(
        in_shadow < 0.8 * in_sun,
        "the foam in the slab's shadow is {in_shadow}, in the sun {in_sun}"
    );
    let same_place = patch(&open, -0.5);
    assert!(
        (same_place - in_sun).abs() < 0.1 * in_sun,
        "with no slab the same foam is {same_place}, as bright as the rest ({in_sun})"
    );
}

/// The longest straight cut in a picture of the sky, pixels: neighbours in one row or column with a
/// step across them between the same two pixels, of more than 7 of 255 over what the pixels either
/// side step by. A cloud's own edge is a step too in a picture this small, but it wanders.
fn longest_cut(frame: &[[u8; 3]]) -> usize {
    let size = SIZE as usize;
    let light = |x: usize, y: usize| {
        let p = frame[y * size + x];
        (f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2])) / 3.0
    };
    let mut longest = 0;
    for down in [false, true] {
        let at = |across: usize, along: usize| {
            if down {
                light(along, across)
            } else {
                light(across, along)
            }
        };
        for x in 2..size - 1 {
            let mut run = 0;
            for y in 0..size {
                let step = |x: usize| (at(x, y) - at(x - 1, y)).abs();
                run = if step(x) - step(x - 1).max(step(x + 1)) > 7.0 {
                    run + 1
                } else {
                    0
                };
                longest = longest.max(run);
            }
        }
    }
    longest
}

/// **The sky has no cuts in it.** All round, in eight pictures looking up from the horizon under a high
/// sun (its disc out of them): nowhere a straight step from one pixel to the next, as where two faces of
/// the clouds' cube would not meet, or two blocks of one drawn in different frames. There was one while
/// clouds were flat: a sharp-cornered patch standing in a soft sky, where the cells of their noise round
/// one lattice point did not meet.
#[test]
#[ignore = "requires a GPU adapter"]
fn clouds_have_no_cuts() {
    // (A cut is found: one down a flat picture, a tenth of its height long.)
    let size = SIZE as usize;
    let cut = |i: usize| i % size > 100 && i / size < size / 10;
    let picture: Vec<[u8; 3]> = (0..size * size)
        .map(|i| [if cut(i) { 120 } else { 100 }; 3])
        .collect();
    assert_eq!(longest_cut(&picture), size - 101);

    let mut worst = (0usize, 0usize);
    for turn in 0..8 {
        let yaw = turn as f32 * std::f32::consts::FRAC_PI_4;
        let frame = draw(move |scene| {
            scene.renderer.sky = Some(
                Sky::atmosphere(3.4, [0.015, 0.05, 0.075])
                    .with_clouds(Clouds::new(0.5).drifting(0.6, 14.0)),
            );
            let world = &mut *scene.world;
            world.spawn_bundle((
                Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(
                    Vec3::NEG_Z,
                    Vec3::new(0.05, -0.99, 0.05).normalize(),
                )),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::new(1.0, 0.9, 0.8), 3.0, LightRole::Sun),
            ));
            camera(world, Vec3::new(0.0, 2.0, 0.0), yaw, 0.8);
        });
        let Some(frame) = frame else {
            return;
        };
        if let Ok(dir) = std::env::var("OCEAN_DUMP") {
            let mut bytes = format!("P6 {SIZE} {SIZE} 255\n").into_bytes();
            bytes.extend(frame.iter().flatten());
            let _ = std::fs::write(format!("{dir}/clouds-{turn}.ppm"), bytes);
        }
        let edge = longest_cut(&frame);
        if edge > worst.0 {
            worst = (edge, turn);
        }
    }
    eprintln!("the longest straight step in the sky: {} pixels", worst.0);
    assert!(
        // (12 down the round side of a small cloud; a face of the cube is most of the picture long.)
        worst.0 < 24,
        "a straight cut {} pixels long in the sky, looking {} eighths of a turn round",
        worst.0,
        worst.1
    );
}

/// A steep sea seen from above, `whitecaps` of its crests breaking: the share of the frame's pixels
/// that are foam (far brighter than any water under this even sky), 0–1.
fn broken_crests(sea: Sea, whitecaps: f32) -> Option<f32> {
    let frame = draw(move |scene| {
        scene.renderer.sky = Some(Sky::uniform([0.7, 0.7, 0.7]));
        scene.renderer.set_water(
            Water::new(sea)
                .with_foam(0.0)
                .with_ripples(0.0)
                .with_whitecaps(whitecaps),
        );
        let world = &mut *scene.world;
        water_surface(world, 1.0, 128, 1.0);
        camera(world, Vec3::new(0.0, 70.0, 0.0), 0.0, -1.5607);
    })?;
    let white = count(&frame, |p| p.iter().all(|c| *c > 110));
    Some(white as f32 / frame.len() as f32)
}

/// **The sharpest crests of a steep sea break, and only they.** With whitecaps a gale's sea is
/// white in places, a small part of it; with none, on a sea too flat to break, and in a lee, it is not.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_steep_sea_s_crests_break() {
    let gale = Sea::from_wind(0.4, 14.0, 0.0);
    let lee = Lee::new(Vec2::ZERO, 400.0).with_edge(10.0).with_swell(0.1);
    let (Some(none), Some(broken), Some(light), Some(sheltered)) = (
        broken_crests(gale, 0.0),
        broken_crests(gale, 1.0),
        broken_crests(Sea::from_wind(0.4, 2.0, 0.0), 1.0),
        broken_crests(gale.with_lee(lee), 1.0),
    ) else {
        return;
    };
    println!(
        "foam: {none} with none, {broken} in a gale, {light} in a light air, {sheltered} in a lee"
    );
    assert!(
        none < 1.0e-3,
        "with no whitecaps {none} of the sea is white"
    );
    assert!(
        (0.003..0.35).contains(&broken),
        "in a gale {broken} of the sea is white"
    );
    assert!(
        light < 1.0e-3,
        "a sea too flat to break is white over {light}"
    );
    assert!(
        sheltered < 1.0e-3,
        "in a lee {sheltered} of the sea is white"
    );
}

/// **Clouds shade the ground.** A white floor four kilometres wide, seen from 900 m up under a high sun,
/// with the clouds' shadow and without it: some of it is a good deal darker for it, some is not
/// touched, and there is no more than that to it (no clouds, no shadow).
#[cfg(not(gizmo_forward_only))] // The forward-only path draws them flat, with no shadow.
#[test]
#[ignore = "requires a GPU adapter"]
fn clouds_shade_the_ground() {
    let floor = |clouds: Clouds| {
        draw(move |scene| {
            scene.renderer.sky = Some(Sky::atmosphere(3.0, [0.02; 3]).with_clouds(clouds));
            scene.renderer.auto_exposure = None;
            let world = &mut *scene.world;
            world.spawn_bundle((
                Transform::new(Vec3::new(0.0, -1.0, 0.0)).with_scale(Vec3::new(2e3, 1.0, 2e3)),
                GlobalTransform::default(),
                MeshSource("standard_cube".into()),
                MaterialDesc::new().with_pbr(Vec4::new(0.5, 0.5, 0.5, 1.0), 1.0, 0.0),
                MeshRenderer::new(),
            ));
            world.spawn_bundle((
                Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(
                    Vec3::NEG_Z,
                    Vec3::new(0.3, -0.9, 0.2).normalize(),
                )),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::ONE, 2.0, LightRole::Sun),
            ));
            camera(world, Vec3::new(0.0, 900.0, 0.0), 0.0, -1.0);
        })
    };
    let clouds = Clouds::new(0.5);
    let (Some(shaded), Some(open), Some(clear)) = (
        floor(clouds.with_shadow(1.0)),
        floor(clouds.with_shadow(0.0)),
        floor(Clouds::new(0.0).with_shadow(1.0)),
    ) else {
        return;
    };
    let share = |a: &[[u8; 3]], b: &[[u8; 3]], which: &dyn Fn(f32) -> bool| {
        let light = |p: &[u8; 3]| p.iter().map(|c| f32::from(*c)).sum::<f32>();
        let hits = a.iter().zip(b).filter(|(a, b)| which(light(a) / light(b)));
        hits.count() as f32 / a.len() as f32
    };
    let dark = share(&shaded, &open, &|r| r < 0.85); // (After the tone map: 0.78 in the thick of it.)
    let untouched = share(&shaded, &open, &|r| r > 0.97);
    eprintln!("of the ground {dark} is shaded, {untouched} is not");
    assert!(
        dark > 0.05 && untouched > 0.05,
        "of the ground {dark} is shaded, {untouched} is not"
    );
    let spots = share(&clear, &open, &|r| r < 0.9);
    assert!(spots < 0.01, "a clear sky shades {spots} of the ground");
}

/// **The sky stands still far from the origin.** The same sky with the sun's disc in it, seen from the
/// origin and from far from it: the same picture. The line of sight was worked out from two points of
/// it centimetres from the camera, and tens of kilometres out, in 32 bits, those are nowhere.
#[test]
#[ignore = "requires a GPU adapter"]
fn the_sky_stands_still_far_from_the_origin() {
    let from = |at: Vec3| {
        draw(move |scene| {
            scene.renderer.sky = Some(Sky::atmosphere(3.0, [0.02, 0.06, 0.09]));
            let world = &mut *scene.world;
            world.spawn_bundle((
                Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(
                    Vec3::NEG_Z,
                    Vec3::new(-0.9848, -0.1736, 0.0),
                )),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::new(1.0, 0.8, 0.6), 3.0, LightRole::Sun),
            ));
            camera(world, at, 0.13, 0.2);
        })
    };
    let (Some(near), Some(far)) = (
        from(Vec3::new(0.0, 2.0, 0.0)),
        from(Vec3::new(9_137.0, 2.0, -7_411.0)),
    ) else {
        return;
    };
    let worst = near
        .iter()
        .zip(&far)
        .flat_map(|(a, b)| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)))
        .max();
    assert!(
        worst <= Some(3),
        "twelve kilometres from the origin the sky is another by {worst:?} of 255"
    );
}

/// **TAA follows the sky as the camera turns.** The sun's disc after sixteen frames of turning a
/// pixel or two a frame, against the camera standing where it ended: as round and as bright. The sky
/// writes no velocity, and its history was read from its own pixel, where another part of it had been.
#[cfg(not(gizmo_forward_only))] // The forward-only path has no TAA.
#[test]
#[ignore = "requires a GPU adapter"]
fn taa_follows_the_sky_as_the_camera_turns() {
    let turning = |step: f32| {
        let mut run = GpuFrames::new(SIZE, SIZE, move |scene, _state: &mut SimpleSceneState| {
            assert!(scene.renderer.taa.is_some());
            scene.renderer.auto_exposure = None;
            scene.renderer.sky =
                Some(Sky::atmosphere(3.0, [0.02, 0.06, 0.09]).with_clouds(Clouds::new(0.6)));
            let world = &mut *scene.world;
            world.spawn_bundle((
                Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(
                    Vec3::NEG_Z,
                    Vec3::new(0.05, -0.99, 0.05).normalize(),
                )),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::new(1.0, 0.9, 0.8), 3.0, LightRole::Sun),
            ));
            camera(world, Vec3::new(0.0, 2.0, 0.0), 0.6, 0.7);
        })
        .ok()?;
        let mut ends = None;
        for i in 0..32 {
            let back = Quat::from_rotation_y((i as f32 - 31.0) * step);
            let mut cameras = run.world.query_mut::<(&mut Transform, &Camera)>();
            for (mut place, _) in cameras.iter_mut() {
                let end = *ends.get_or_insert(place.rotation);
                place.rotation = back * end;
            }
            drop(cameras);
            run.frame(0.0, idle);
        }
        Some(run.capture())
    };
    let (Some(turned), Some(still)) = (turning(0.0067), turning(0.0)) else {
        eprintln!("skipping: no usable GPU adapter");
        return;
    };
    // How far the picture is from the still one, against how much there is in that to miss.
    let mut off = 0.0;
    let mut detail = 0.0;
    for (i, (a, b)) in turned.iter().zip(&still).enumerate() {
        if i % 4 == 0 && i + 4 < still.len() {
            off += f64::from(a.abs_diff(*b));
            detail += f64::from(b.abs_diff(still[i + 4]));
        }
    }
    eprintln!(
        "turning, the sky is off by {:.3} of its detail",
        off / detail
    );
    assert!(
        off < 0.35 * detail,
        "turning, the sky is off by {:.3} of its detail",
        off / detail
    );
}

/// A calm red sea looked down on through a pane that fills the frame, or through none, over a grey sky.
/// `rain`: seen through it, rain lit by a lamp, with `Renderer::air_behind_glass` as given.
fn through_a_pane(pane: bool, rain: Option<bool>) -> Option<Vec<[u8; 3]>> {
    draw(move |scene| {
        scene.renderer.sky = Some(Sky::uniform([0.05, 0.05, 0.05]));
        scene.renderer.set_water(
            Water::new(Sea::still(0.0))
                .with_foam(0.0)
                .with_colours(Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0)),
        );
        if let Some(behind) = rain {
            let mut falling = gizmo::renderer::rain::Rainfall::default();
            falling.drops = 60_000;
            falling.drop_width = 0.02;
            falling.ambient = 3.0;
            scene.renderer.rainfall = Some(falling);
            scene.renderer.air_behind_glass = behind;
        }
        let world = &mut *scene.world;
        water_surface(world, 0.5, 64, 0.9);
        let sun = world.spawn_bundle((
            Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_x(-1.2)),
            GlobalTransform::default(),
        ));
        world.add_component(
            sun,
            DirectionalLight::new(Vec3::ONE, 3.0, gizmo::renderer::components::LightRole::Sun),
        );
        if pane {
            // All of the view, and no more of a roof than that: it keeps the rain off what is under it.
            world.spawn_bundle((
                Transform::new(Vec3::new(0.0, 9.0, 0.0)).with_scale(Vec3::new(0.8, 0.01, 0.8)),
                GlobalTransform::default(),
                MeshSource("standard_cube".into()),
                MaterialDesc::new()
                    .with_pbr(Vec4::ONE, 0.0, 0.0)
                    .with_transmission(1.0),
                MeshRenderer::new(),
            ));
        }
        camera(world, Vec3::new(0.0, 10.0, 0.0), 0.0, -1.5607);
    })
}

/// **A sea is seen through glass.** The same sea through a clear pane and with none: as red, but for the
/// little the glass reflects. (Glass was drawn ahead of blended water and wrote depth: the pane showed the
/// empty bottom of the frame and no sea.)
#[test]
#[ignore = "requires a GPU adapter"]
fn a_sea_is_seen_through_glass() {
    let (Some(open), Some(glazed)) = (through_a_pane(false, None), through_a_pane(true, None))
    else {
        return;
    };
    let redness = |frame: &[[u8; 3]]| {
        let [r, g, _] = mean(frame, (0.2, 0.8), (0.2, 0.8));
        r - g
    };
    let (open, glazed) = (redness(&open), redness(&glazed));
    assert!(open > 0.1, "the sea is not red with no pane: {open}");
    assert!(
        glazed > open * 0.8,
        "the sea through the pane is {glazed} red, {open} with none"
    );
}

/// **Rain behind glass shows through it when asked to, and not otherwise.**
#[test]
#[ignore = "requires a GPU adapter"]
fn rain_behind_glass_shows_when_asked() {
    let (Some(dry), Some(hidden), Some(shown)) = (
        through_a_pane(true, None),
        through_a_pane(true, Some(false)),
        through_a_pane(true, Some(true)),
    ) else {
        return;
    };
    // The green the white streaks add to a red sea.
    let green = |frame: &[[u8; 3]]| mean(frame, (0.2, 0.8), (0.2, 0.8))[1];
    let (dry, hidden, shown) = (green(&dry), green(&hidden), green(&shown));
    assert!(
        shown > hidden + 0.01,
        "rain behind the pane adds nothing: {dry} dry, {hidden} not asked, {shown} asked"
    );
}

/// An eye at `height` over (or under) still water that has an inside, or none, looking along −Z at a
/// white board `away` metres off.
fn board_seen_from(height: f32, away: f32, inside: Option<Underwater>) -> Option<Vec<[u8; 3]>> {
    draw(move |scene| {
        let mut water = Water::new(Sea::still(0.0)).with_foam(0.0);
        if let Some(inside) = inside {
            water = water.with_inside(inside);
        }
        scene.renderer.set_water(water);
        let world = &mut *scene.world;
        water_surface(world, 0.5, 96, 1.0);
        let board = Vec3::new(0.0, height, -away);
        marker(world, board, away * 0.12, Vec4::new(1.0, 1.0, 1.0, 1.0));
        camera(
            world,
            Vec3::new(0.0, height, 0.0),
            -std::f32::consts::FRAC_PI_2,
            0.0,
        );
    })
}

/// Under the surface the water stands between the eye and what it looks at: it takes the red first,
/// and what is past its visibility is gone into its own colour.
/// (The desktop path's: the forward-only one draws no inside.)
#[cfg(not(gizmo_forward_only))]
#[test]
#[ignore = "requires a GPU adapter"]
fn water_is_seen_from_inside() {
    let water = Underwater::new(Vec3::new(0.02, 0.17, 0.24), 30.0);
    let board = |away: f32, inside| {
        board_seen_from(-6.0, away, inside).map(|f| mean(&f, (0.47, 0.53), (0.47, 0.53)))
    };
    let (Some(near), Some(mid), Some(gone), Some(open)) = (
        board(1.5, Some(water)),
        board(8.0, Some(water)),
        board(90.0, Some(water)),
        board_seen_from(-6.0, 90.0, Some(water)).map(|f| mean(&f, (0.1, 0.2), (0.47, 0.53))),
    ) else {
        return;
    };
    assert!(
        near[0] > mid[0] + 0.08 && mid[0] > gone[0],
        "red goes with distance: {near:?}, {mid:?}, {gone:?}"
    );
    assert!(
        near[0] - mid[0] > 1.5 * (near[2] - mid[2]),
        "the red goes before the blue: {near:?}, {mid:?}"
    );
    let apart = (0..3)
        .map(|i| (gone[i] - open[i]).abs())
        .fold(0.0, f32::max);
    assert!(
        apart < 0.05,
        "a board 90 m off is the water's own colour: {gone:?}, and beside it {open:?}"
    );
}

/// What the water takes is its own: silted water keeps the red of what stands in it and takes the blue.
#[cfg(not(gizmo_forward_only))]
#[test]
#[ignore = "requires a GPU adapter"]
fn what_the_water_takes_is_chosen() {
    let sea = Underwater::new(Vec3::splat(0.02), 30.0);
    let board = |inside| {
        board_seen_from(-6.0, 8.0, Some(inside)).map(|f| mean(&f, (0.47, 0.53), (0.47, 0.53)))
    };
    let (Some(sea), Some(silt)) = (
        board(sea),
        board(sea.with_absorption(Vec3::new(0.95, 1.08, 2.4))),
    ) else {
        return;
    };
    assert!(
        sea[2] > sea[0] + 0.1,
        "the sea takes a white board's red: {sea:?}"
    );
    assert!(silt[0] > silt[2] + 0.1, "silt takes its blue: {silt:?}");
}

/// The water of a flooded cellar, seen level from under its roof toward a shaft of sun through a hole in it
/// nine metres off: the light in the shaft, and beside it.
#[cfg(not(gizmo_forward_only))]
fn under_a_holed_roof(roof: f32) -> Option<[f32; 2]> {
    let frame = draw(move |scene| {
        scene.renderer.sky = Some(Sky::uniform([0.4, 0.4, 0.4]));
        let inside = Underwater::new(Vec3::new(0.02, 0.17, 0.24), 30.0).under_roof(roof);
        scene
            .renderer
            .set_water(Water::new(Sea::still(0.0)).with_inside(inside));
        let world = &mut *scene.world;
        water_surface(world, 0.5, 96, 1.0);
        world.spawn_bundle((
            Transform::new(Vec3::ZERO)
                .with_rotation(Quat::from_rotation_arc(Vec3::NEG_Z, Vec3::NEG_Y)),
            GlobalTransform::default(),
            DirectionalLight::new(Vec3::ONE, 5.0, LightRole::Sun),
        ));
        // Forty metres of roof either way, but for x −1.5 … 1.5, z −10.5 … −7.5.
        for (x, z, half_x, half_z) in [
            (-20.75, 0.0, 19.25, 40.0),
            (20.75, 0.0, 19.25, 40.0),
            (0.0, 16.25, 1.5, 23.75),
            (0.0, -25.25, 1.5, 14.75),
        ] {
            world.spawn_bundle((
                Transform::new(Vec3::new(x, -1.0, z)).with_scale(Vec3::new(half_x, 0.2, half_z)),
                GlobalTransform::default(),
                MeshSource("standard_cube".into()),
                MaterialDesc::new().with_pbr(Vec4::new(0.5, 0.5, 0.5, 1.0), 0.8, 0.0),
                MeshRenderer::new(),
            ));
        }
        let ahead = -std::f32::consts::FRAC_PI_2;
        camera(world, Vec3::new(0.0, -6.0, 0.0), ahead, 0.0);
    })?;
    let at = |x: (f32, f32)| brightness(mean(&frame, x, (0.48, 0.56)));
    Some([at((0.47, 0.53)), at((0.08, 0.2))])
}

/// Under a roof the water is dark but where the sun gets in: the shaft through a hole stands out of it,
/// where the open sea's own light would drown it.
#[cfg(not(gizmo_forward_only))]
#[test]
#[ignore = "requires a GPU adapter"]
fn water_under_a_roof_is_lit_only_where_the_sun_gets_in() {
    let (Some(open), Some(roofed)) = (under_a_holed_roof(0.0), under_a_holed_roof(1.0)) else {
        return;
    };
    let seen = format!("open {open:?}, roofed {roofed:?}");
    assert!(roofed[1] < 0.4 * open[1], "the water in the dark: {seen}");
    assert!(roofed[0] > 2.0 * roofed[1], "the shaft stands out: {seen}");
    assert!(
        roofed[0] / roofed[1] > 1.5 * open[0] / open[1],
        "more than it does in the open: {seen}"
    );
}

/// The shafts are marched at half the frame's size: none of that shows. In open water, where nothing but
/// the shafts changes from pixel to pixel, no pixel stands out of its neighbours — a weave of the march's
/// own points did — while the shafts themselves are there.
#[cfg(not(gizmo_forward_only))]
#[test]
#[ignore = "requires a GPU adapter"]
fn the_shafts_under_water_show_no_weave() {
    let open_water = |shafts: f32| {
        draw(move |scene| {
            scene.renderer.sky = Some(Sky::uniform([0.4, 0.4, 0.4]));
            let mut inside = Underwater::new(Vec3::new(0.02, 0.17, 0.24), 30.0);
            inside.shafts = shafts;
            scene
                .renderer
                .set_water(Water::new(Sea::still(0.0)).with_inside(inside));
            let world = &mut *scene.world;
            water_surface(world, 0.5, 96, 1.0);
            world.spawn_bundle((
                Transform::new(Vec3::ZERO)
                    .with_rotation(Quat::from_rotation_arc(Vec3::NEG_Z, Vec3::NEG_Y)),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::ONE, 5.0, LightRole::Sun),
            ));
            let ahead = -std::f32::consts::FRAC_PI_2;
            camera(world, Vec3::new(0.0, -8.0, 0.0), ahead, 0.0);
        })
    };
    let (Some(with), Some(without)) = (open_water(1.0), open_water(0.0)) else {
        return;
    };
    const SIZE: usize = self::SIZE as usize;
    // What the shafts alone add: the frame's own grain is in both pictures.
    let added = |i: usize| {
        (0..3)
            .map(|c| f32::from(with[i][c]) - f32::from(without[i][c]))
            .sum::<f32>()
    };
    // Below the middle, away from the surface: how far a pixel is from the mean of the four two pixels off
    // (a texel of the shafts is two wide), and how much the shafts change the picture at all.
    let (mut weave, mut shown, mut n) = (0.0, 0.0f32, 0.0);
    for y in SIZE / 2..SIZE - 2 {
        for x in 2..SIZE - 2 {
            let i = y * SIZE + x;
            let round = added(i - 2) + added(i + 2) + added(i - 2 * SIZE) + added(i + 2 * SIZE);
            weave += (added(i) - 0.25 * round).abs();
            shown = shown.max(added(i).abs());
            n += 1.0;
        }
    }
    weave /= n;
    eprintln!("weave {weave:.3} levels, shafts up to {shown}");
    assert!(shown > 6.0, "no shafts to look at: {shown} levels");
    assert!(weave < 0.75, "the march's points show: {weave} levels");
}

/// **What floats over the eye keeps the net of light off the floor ahead**: a slanting sun is bent at the surface,
/// so its light on the floor comes in outside the view, where the near shadow maps are not drawn
/// (`csm::cascade_footprints`), and is looked up in one that is.
#[cfg(not(gizmo_forward_only))]
#[test]
#[ignore = "requires a GPU adapter"]
fn no_net_of_light_lies_on_the_floor_under_a_raft() {
    let net_on_the_floor = |raft: bool| {
        let frame = draw(move |scene| {
            scene.renderer.sky = Some(Sky::uniform([0.4, 0.4, 0.4]));
            let mut inside = Underwater::new(Vec3::new(0.02, 0.17, 0.24), 30.0);
            inside.shafts = 0.0;
            scene
                .renderer
                .set_water(Water::new(Sea::still(0.0)).with_inside(inside));
            let world = &mut *scene.world;
            water_surface(world, 0.5, 96, 1.0);
            let down = Vec3::new(0.0, -0.64, -0.77).normalize();
            world.spawn_bundle((
                Transform::new(Vec3::ZERO)
                    .with_rotation(Quat::from_rotation_arc(Vec3::NEG_Z, down)),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::ONE, 5.0, LightRole::Sun),
            ));
            let mut slab = |at: Vec3, half: Vec3| {
                world.spawn_bundle((
                    Transform::new(at).with_scale(half),
                    GlobalTransform::default(),
                    MeshSource("standard_cube".into()),
                    MaterialDesc::new().with_pbr(Vec4::new(0.5, 0.5, 0.5, 1.0), 0.8, 0.0),
                    MeshRenderer::new(),
                ));
            };
            slab(Vec3::new(0.0, -9.5, 0.0), Vec3::new(40.0, 0.5, 40.0));
            if raft {
                slab(Vec3::new(0.0, 0.5, 9.0), Vec3::new(25.0, 0.2, 12.0));
            }
            let toward_the_sun = std::f32::consts::FRAC_PI_2;
            camera(world, Vec3::new(0.0, -7.5, 0.0), toward_the_sun, -0.6);
        })?;
        // How far a pixel of the floor is from the mean of those about it.
        let size = SIZE as usize;
        let at = |x: usize, y: usize| f32::from(frame[y * size + x][1]);
        let (mut net, mut n) = (0.0, 0.0);
        for y in size / 2..size - 8 {
            for x in 8..size - 8 {
                let round = at(x - 8, y) + at(x + 8, y) + at(x, y - 8) + at(x, y + 7);
                net += (at(x, y) - 0.25 * round).abs();
                n += 1.0;
            }
        }
        Some(net / n)
    };
    let (Some(open), Some(shaded)) = (net_on_the_floor(false), net_on_the_floor(true)) else {
        return;
    };
    eprintln!("net {open:.3} levels, under the raft {shaded:.3}");
    assert!(open > 2.0, "no net to look at: {open} levels");
    assert!(
        shaded < 0.2 * open,
        "the net lies in the shade: {shaded} levels, {open} in the open"
    );
}

/// The sun's haze in the air is the water's to draw once the eye is deep in it: thick enough to whiten the
/// picture from over the sea, it changes nothing six metres under.
#[cfg(not(gizmo_forward_only))]
#[test]
#[ignore = "requires a GPU adapter"]
fn the_sun_s_haze_stays_over_the_water() {
    let seen_from = |height: f32, haze: f32| {
        draw(move |scene| {
            let inside = Underwater::new(Vec3::new(0.02, 0.17, 0.24), 30.0);
            let water = Water::new(Sea::still(0.0)).with_inside(inside);
            scene.renderer.set_water(water);
            scene.renderer.enable_volumetric();
            if let Some(air) = scene.renderer.volumetric.as_mut() {
                air.enabled = true;
                air.params.sun_scatter = haze;
            }
            let world = &mut *scene.world;
            water_surface(world, 0.5, 96, 1.0);
            world.spawn_bundle((
                Transform::new(Vec3::ZERO)
                    .with_rotation(Quat::from_rotation_arc(Vec3::NEG_Z, Vec3::NEG_Y)),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::ONE, 5.0, LightRole::Sun),
            ));
            let ahead = -std::f32::consts::FRAC_PI_2;
            camera(world, Vec3::new(0.0, height, 0.0), ahead, 0.0);
        })
    };
    let added = |height: f32| {
        let (with, without) = (seen_from(height, 0.05)?, seen_from(height, 0.0)?);
        let all = |f: &[[u8; 3]]| mean(f, (0.0, 1.0), (0.0, 1.0)).iter().sum::<f32>();
        Some(all(&with) - all(&without))
    };
    let (Some(over), Some(under)) = (added(6.0), added(-6.0)) else {
        return;
    };
    eprintln!("haze over the water {over:.4}, under it {under:.4}");
    assert!(over > 0.05, "no haze over the water: {over}");
    assert!(under.abs() < 0.002, "the air's haze under water: {under}");
}

/// **The water blended over the frame is the water laid over a copy of it** (`inside_water_reads_a_copy`), the
/// air's light under it too: from the deep, and with the waterline across the picture.
#[cfg(not(gizmo_forward_only))]
#[test]
#[ignore = "requires a GPU adapter"]
fn water_blended_over_the_frame_is_water_over_its_copy() {
    let seen = |height: f32, copied: bool, haze: f32| {
        draw(move |scene| {
            let inside = Underwater::new(Vec3::new(0.02, 0.17, 0.24), 30.0);
            let water = Water::new(Sea::still(0.0)).with_inside(inside);
            scene.renderer.set_water(water);
            if copied {
                scene.renderer.draw_inside_water_over_a_copy();
                assert!(scene.renderer.inside_water_reads_a_copy());
            }
            scene.renderer.enable_volumetric();
            if let Some(air) = scene.renderer.volumetric.as_mut() {
                air.enabled = true;
                air.params.bulb_scatter = haze;
            }
            let world = &mut *scene.world;
            water_surface(world, 0.5, 96, 1.0);
            marker(
                world,
                Vec3::new(1.5, -1.0, -6.0),
                1.0,
                Vec4::new(0.9, 0.3, 0.1, 1.0),
            );
            for y in [-1.0, 1.0] {
                world.spawn_bundle((
                    Transform::new(Vec3::new(-1.0, y, -5.0)),
                    GlobalTransform::default(),
                    PointLight::new(Vec3::ONE, 60.0, 12.0),
                ));
            }
            let ahead = -std::f32::consts::FRAC_PI_2;
            camera(world, Vec3::new(0.0, height, 0.0), ahead, 0.0);
        })
    };
    let worst = |a: &[[u8; 3]], b: &[[u8; 3]]| {
        let apart = |(a, b): (&[u8; 3], &[u8; 3])| (0..3).map(|i| a[i].abs_diff(b[i])).max();
        a.iter().zip(b).filter_map(apart).max().unwrap_or(0)
    };
    for height in [-2.0, 0.0] {
        let (Some(blended), Some(copied), Some(clear)) = (
            seen(height, false, 0.02),
            seen(height, true, 0.02),
            seen(height, false, 0.0),
        ) else {
            return;
        };
        let (apart, haze) = (worst(&blended, &copied), worst(&blended, &clear));
        eprintln!("eye at {height}: {apart} levels apart, the air's light {haze}");
        assert!(haze > 8, "no light in the air to look at: {haze} levels");
        assert!(apart <= 2, "eye at {height}: {apart} levels apart");
    }
}

/// From over the water, its inside changes nothing.
#[test]
#[ignore = "requires a GPU adapter"]
fn an_inside_is_not_seen_from_over_the_water() {
    let water = Underwater::new(Vec3::new(0.02, 0.17, 0.24), 30.0);
    let (Some(with), Some(without)) = (
        board_seen_from(6.0, 12.0, Some(water)),
        board_seen_from(6.0, 12.0, None),
    ) else {
        return;
    };
    let worst = with
        .iter()
        .zip(&without)
        .flat_map(|(a, b)| (0..3).map(move |i| a[i].abs_diff(b[i])))
        .max();
    assert!(worst <= Some(3), "a pixel is {worst:?} levels off");
}

/// **Falling rain rings the water it reaches.** A flat sea under rain that draws no drops, over ground
/// that was never wetted: seen from low over it the rings are in its picture; under a wide roof the
/// water is as it is with no rain.
#[test]
#[ignore = "requires a GPU adapter"]
fn rain_rings_the_sea_and_not_under_a_roof() {
    let seen = |rings: f32, roof: bool| {
        draw(move |scene| {
            let mut rain = gizmo::renderer::rain::Rainfall::default();
            (rain.drops, rain.splash_cells, rain.ripples) = (0, 0, rings);
            scene.renderer.rainfall = Some(rain);
            scene
                .renderer
                .set_water(Water::new(Sea::still(0.0)).with_ripples(0.0));
            scene.renderer.sky = Some(Sky::gradient([0.1, 0.3, 0.9], [1.0; 3], [0.0; 3]));
            let world = &mut *scene.world;
            water_surface(world, 0.25, 64, 1.0);
            world.spawn_bundle(DirectionalLightBundle::default());
            if roof {
                world.spawn_bundle((
                    Transform::new(Vec3::new(0.0, 6.0, 0.0)).with_scale(Vec3::new(60.0, 0.2, 60.0)),
                    GlobalTransform::default(),
                    MeshSource("standard_cube".into()),
                    MaterialDesc::new().with_pbr(Vec4::ONE, 0.8, 0.0),
                    MeshRenderer::new(),
                ));
            }
            camera(world, Vec3::new(0.0, 0.7, 0.0), 0.0, -0.35);
        })
    };
    let changed = |roof: bool| {
        let (dry, rain) = (seen(0.0, roof)?, seen(90.0, roof)?);
        let far = |(a, b): (&[u8; 3], &[u8; 3])| (0..3).any(|i| a[i].abs_diff(b[i]) > 3);
        Some(dry.iter().zip(&rain).filter(|p| far(*p)).count())
    };
    let (Some(open), Some(under)) = (changed(false), changed(true)) else {
        return;
    };
    println!("{open} pixels ringed in the open, {under} under the roof");
    assert!(open > 250, "{open} pixels ringed");
    assert_eq!(under, 0, "{under} pixels ringed under a roof");
}
