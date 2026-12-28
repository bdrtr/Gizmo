//! `DrawDistance`, drawn on a GPU through the game's own frame — which draws from a copy of the
//! world, so what the frame's preparation marks has to reach that copy.
//!
//!     cargo test -p gizmo-engine --test draw_distance -- --ignored
#![cfg(all(feature = "window", feature = "render", feature = "physics"))]

use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::components::DrawDistance;
use gizmo::simple::{GpuFrames, SimpleSceneState};

const SIZE: u32 = 96;

fn idle(_: &mut World, _: &mut SimpleSceneState, _: f32, _: &Input) {}

/// Moves the camera back to twenty metres from the origin.
fn back_off(world: &mut World, _: &mut SimpleSceneState, _: f32, _: &Input) {
    let cameras: Vec<Entity> = world
        .query::<(Entity, &Camera)>()
        .iter()
        .map(|(e, _)| e)
        .collect();
    let mut transforms = world.query_mut::<&mut Transform>();
    for camera in cameras {
        if let Some(mut t) = transforms.get_mut(camera) {
            t.position = Vec3::new(-20.0, 0.0, 0.0);
        }
    }
}

/// How many pixels of the frame are (red, blue).
fn counted(frame: &[u8]) -> (usize, usize) {
    let pixels = frame.as_chunks::<4>().0;
    let red = pixels.iter().filter(|p| p[0] > 150 && p[2] < 80).count();
    let blue = pixels.iter().filter(|p| p[2] > 150 && p[0] < 80).count();
    (red, blue)
}

/// **A model within a distance and its stand-in beyond it are drawn one at a time.** A red block
/// drawn within ten metres and a blue one, in the same place, drawn beyond them — each with a part
/// below it, as a model has: from six metres the frame has red in it and no blue, from twenty blue
/// and no red.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_model_and_its_stand_in_are_drawn_one_at_a_time() {
    let built = GpuFrames::new(SIZE, SIZE, |scene, _state| {
        let world = &mut *scene.world;
        let mut model = |colour: Vec4, range: DrawDistance| {
            let block = |at: Vec3| {
                (
                    Transform::new(at).with_scale(Vec3::splat(0.8)),
                    GlobalTransform::default(),
                    MeshSource("standard_cube".into()),
                    MaterialDesc::new().with_unlit(colour),
                    MeshRenderer::new(),
                )
            };
            let root = world.spawn_bundle(block(Vec3::ZERO));
            world.add_component(root, range);
            let part = world.spawn_bundle(block(Vec3::new(0.0, 0.0, 2.2)));
            {
                use gizmo::core::hierarchy::HierarchyExt;
                world.add_child(root, part);
            }
        };
        model(Vec4::new(1.0, 0.0, 0.0, 1.0), DrawDistance::within(10.0));
        model(Vec4::new(0.0, 0.0, 1.0, 1.0), DrawDistance::beyond(10.0));
        let camera = world.spawn_bundle(CameraBundle {
            position: Vec3::new(-6.0, 0.0, 0.0),
            yaw: 0.0,
            pitch: 0.0,
            primary: true,
            ..Default::default()
        });
        if let Some(mut c) = world.query_mut::<&mut Camera>().get_mut(camera) {
            c.clear_color = Some(Vec3::ZERO);
        }
    });
    let mut run = match built {
        Ok(run) => run,
        Err(e) => {
            eprintln!("skipping: no usable GPU adapter ({e})");
            return;
        }
    };
    for _ in 0..4 {
        run.frame(0.0, idle);
    }
    let near = counted(&run.capture());
    for _ in 0..4 {
        run.frame(0.0, back_off);
    }
    let far = counted(&run.capture());
    assert!(
        near.0 > 200 && near.1 == 0,
        "from six metres: {} red pixels, {} blue",
        near.0,
        near.1
    );
    assert!(
        far.1 > 20 && far.0 == 0,
        "from twenty metres: {} red pixels, {} blue",
        far.0,
        far.1
    );
}
