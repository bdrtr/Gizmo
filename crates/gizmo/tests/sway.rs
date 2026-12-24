//! A surface that sways in the wind — cloth, a flag, leaves — on a GPU, with no window (`GpuFrames`).
//!
//! Found writing `karayel` (2026-12-24), whose sails stood as stiff as boards in a nine-metre
//! wind: the engine had nothing that moved a vertex but a skeleton, and a game's surface shader
//! says what a fragment is, not where a vertex goes.
//!
//! ```text
//! cargo test -p gizmo-engine --test sway -- --ignored
//! ```

use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::components::{LightRole, MeshData};
use gizmo::renderer::gpu_types::Vertex;
use gizmo::renderer::{Fog, Sky, Wind};
use gizmo::simple::{GpuFrames, SimpleSceneState};

const SIZE: u32 = 256;

fn idle(_: &mut World, _: &mut SimpleSceneState, _: f32, _: &Input) {}

/// A red sheet four metres square in the YZ plane, facing the camera, hung by its top edge: its
/// vertices' weights (their colour's alpha) run from 0 along the top to 1 along the bottom.
fn hung_sheet() -> Vec<Vertex> {
    const CELLS: u32 = 16;
    let corner = |i: u32, j: u32| {
        let (y, z) = (
            2.0 - 4.0 * j as f32 / CELLS as f32,
            -2.0 + 4.0 * i as f32 / CELLS as f32,
        );
        Vertex {
            position: [0.0, y, z],
            normal: [-1.0, 0.0, 0.0],
            color: [1.0, 1.0, 1.0, (2.0 - y) / 4.0],
            ..Vertex::default()
        }
    };
    let mut out = Vec::new();
    for (i, j) in (0..CELLS).flat_map(|i| (0..CELLS).map(move |j| (i, j))) {
        // Counter-clockwise seen from −X, where +Z is to the right and +Y up.
        let (a, b, c, d) = (
            corner(i, j + 1),
            corner(i + 1, j + 1),
            corner(i + 1, j),
            corner(i, j),
        );
        out.extend([a, b, c, a, c, d]);
    }
    out
}

/// Two frames, half a second apart, of the sheet with `sway` metres of sway under `wind`, before a
/// grey wall its shadow falls on to its right: as `(r, g, b)` rows, or `None` (and a note)
/// without a hardware GPU.
fn hung(sway: f32, wind: Option<Wind>) -> Option<[Vec<[u8; 3]>; 2]> {
    let built = GpuFrames::new(SIZE, SIZE, move |scene, _state| {
        scene.renderer.sky = Some(Sky::uniform([0.05, 0.05, 0.05]));
        scene.renderer.fog = Some(Fog::new([0.0, 0.0, 0.0], 0.0));
        scene.renderer.volumetric = None;
        scene.renderer.set_wind(wind);

        let world = &mut *scene.world;
        world.spawn_bundle((
            Transform::new(Vec3::ZERO),
            GlobalTransform::default(),
            MeshData::new(hung_sheet()),
            MaterialDesc::new()
                .with_pbr(Vec4::new(0.9, 0.05, 0.05, 1.0), 0.9, 0.0)
                .with_double_sided(true),
            MeshRenderer::new().with_sway(sway),
        ));
        // The wall, three metres behind (`standard_cube` spans ±1).
        world.spawn_bundle((
            Transform::new(Vec3::new(3.5, 0.0, 0.0)).with_scale(Vec3::new(0.5, 8.0, 12.0)),
            GlobalTransform::default(),
            MeshSource("standard_cube".into()),
            MaterialDesc::new().with_pbr(Vec4::new(0.6, 0.6, 0.6, 1.0), 0.9, 0.0),
            MeshRenderer::new(),
        ));
        // The sun from the camera's side and its left: the shadow falls to the sheet's right.
        let to_sun = Vec3::new(-1.0, 0.15, -0.8).normalize();
        world.spawn_bundle((
            Transform::new(Vec3::ZERO).with_rotation(Quat::from_rotation_arc(Vec3::NEG_Z, -to_sun)),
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
    let run = match built {
        Ok(run) => run,
        Err(e) => {
            eprintln!("skipping: no usable GPU adapter ({e})");
            return None;
        }
    };
    // The forward-only path builds the lit pipelines for a frame's lights and shadows off the frame
    // and draws without them until they are in: wait for them, at a standstill.
    let building = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let seen = building.clone();
    let mut run = run.with_settings(move |_, renderer| {
        seen.store(
            renderer.scene.forward_pipelines_building(),
            std::sync::atomic::Ordering::Relaxed,
        );
    });
    for _ in 0..1000 {
        run.frame(0.0, idle);
        if !building.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    run.frame(0.0, idle);
    let shot = |run: &mut GpuFrames, frames: usize, n: usize| {
        for _ in 0..frames {
            run.frame(0.125, idle);
        }
        let frame: Vec<[u8; 3]> = run
            .capture()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| [p[0], p[1], p[2]])
            .collect();
        // `SWAY_DUMP=<folder>` keeps each frame as a PPM, to look at when an assertion fails.
        if let Ok(dir) = std::env::var("SWAY_DUMP") {
            let name = std::thread::current().name().unwrap_or("frame").to_string();
            let tag = format!("{sway}-{}", wind.is_some());
            let mut bytes = format!("P6 {SIZE} {SIZE} 255\n").into_bytes();
            bytes.extend(frame.iter().flatten());
            let _ = std::fs::write(format!("{dir}/{name}-{tag}-{n}.ppm"), bytes);
        }
        frame
    };
    let first = shot(&mut run, 8, 0);
    let second = shot(&mut run, 4, 1);
    Some([first, second])
}

/// The rightmost column of row `row` (a fraction of the frame's height) that `is` holds for, if any.
fn right_edge(frame: &[[u8; 3]], row: f32, is: impl Fn([u8; 3]) -> bool) -> Option<i32> {
    let r = ((row * SIZE as f32) as usize).min(SIZE as usize - 1);
    (0..SIZE as usize)
        .rev()
        .find(|&c| is(frame[r * SIZE as usize + c]))
        .map(|c| c as i32)
}

fn red([r, g, b]: [u8; 3]) -> bool {
    r > 60 && u16::from(r) > 3 * u16::from(g) && u16::from(r) > 3 * u16::from(b)
}

/// The wall in the sheet's shadow: grey, and dim (the lit wall is several times as bright).
#[cfg(not(gizmo_forward_only))]
fn shaded([r, g, b]: [u8; 3]) -> bool {
    r.abs_diff(g) < 12 && g.abs_diff(b) < 12 && (8..70).contains(&g)
}

/// The rows the sheet's edges are read at: a little under its pinned top, and near its free bottom.
const TOP: f32 = 0.34;
const BOTTOM: f32 = 0.64;
/// The same of its shadow, which the sun, a little up, throws a little lower on the wall.
#[cfg(not(gizmo_forward_only))]
const SHADOW_TOP: f32 = 0.43;
#[cfg(not(gizmo_forward_only))]
const SHADOW_BOTTOM: f32 = 0.63;

/// A sheet that sways is carried by the wind, down the wind and across itself, as far as its
/// vertices' weights let it — its pinned edge stays — and it moves from one moment to the next.
/// In still air, and with no sway, it hangs as it was made.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_hung_sheet_sways_in_the_wind_and_its_pinned_edge_stays() {
    // Toward +Z, the camera's right, at the speed a surface sways its full reach.
    let wind = Wind::new(std::f32::consts::FRAC_PI_2, 10.0).with_gusts(0.0);
    let (Some(rigid), Some(still), Some(blown)) = (
        hung(0.0, Some(wind)),
        hung(1.0, None),
        hung(1.0, Some(wind)),
    ) else {
        return;
    };
    let at = |frame: &[[u8; 3]], row: f32| right_edge(frame, row, red).unwrap_or(-1);
    let (top, bottom) = (at(&rigid[0], TOP), at(&rigid[0], BOTTOM));
    assert!(
        top > 150 && bottom > 150,
        "the sheet is in view: {top}, {bottom}"
    );
    for (what, frames) in [("no sway", &rigid), ("still air", &still)] {
        for frame in frames {
            assert!(
                (at(frame, TOP) - top).abs() <= 1 && (at(frame, BOTTOM) - bottom).abs() <= 1,
                "{what}: the sheet hangs as it was made ({}, {} against {top}, {bottom})",
                at(frame, TOP),
                at(frame, BOTTOM)
            );
        }
    }
    let carried: Vec<i32> = blown.iter().map(|f| at(f, BOTTOM) - bottom).collect();
    let pinned: Vec<i32> = blown.iter().map(|f| at(f, TOP) - top).collect();
    assert!(
        carried.iter().any(|d| *d >= 3) && carried.iter().all(|d| *d >= 0),
        "the free edge is carried down the wind: {carried:?} pixels at the two moments"
    );
    assert!(
        pinned.iter().all(|d| d.abs() <= 2),
        "the pinned edge stays: {pinned:?} pixels"
    );
    let moved = blown[0]
        .iter()
        .zip(&blown[1])
        .filter(|(a, b)| red(**a) != red(**b))
        .count();
    assert!(
        moved > 40,
        "it moves: {moved} pixels are the sheet at one moment and not the other"
    );
}

/// The shadow of a sheet that sways is the shadow of where the wind has carried it.
///
/// On the desktop's path. The forward-only path draws this scene with no sun shadow on the wall at
/// all, in still air as in wind (2026-12-24: not looked into, and nothing of the wind's), so there
/// is no shadow there to measure; its shadow pass is the same shader.
#[cfg(not(gizmo_forward_only))]
#[test]
#[ignore = "requires a GPU adapter"]
fn a_swaying_sheet_s_shadow_sways_with_it() {
    let wind = Wind::new(std::f32::consts::FRAC_PI_2, 10.0).with_gusts(0.0);
    let (Some(still), Some(blown)) = (hung(1.0, None), hung(1.0, Some(wind))) else {
        return;
    };
    let shadow = |frame: &[[u8; 3]], row: f32| right_edge(frame, row, shaded).unwrap_or(-1);
    let (top, bottom) = (
        shadow(&still[0], SHADOW_TOP),
        shadow(&still[0], SHADOW_BOTTOM),
    );
    let sheet = right_edge(&still[0], BOTTOM, red).unwrap_or(-1);
    assert!(
        bottom > sheet + 10 && top > sheet + 10,
        "the shadow lies on the wall to the sheet's right: {top}, {bottom} past {sheet}"
    );
    let carried: Vec<i32> = blown
        .iter()
        .map(|f| shadow(f, SHADOW_BOTTOM) - bottom)
        .collect();
    let pinned: Vec<i32> = blown.iter().map(|f| shadow(f, SHADOW_TOP) - top).collect();
    assert!(
        carried.iter().any(|d| *d >= 3) && pinned.iter().all(|d| d.abs() <= 2),
        "the shadow's free edge is carried {carried:?} pixels, its pinned edge {pinned:?}"
    );
}
