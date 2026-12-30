//! The mouse cursor in the world.
//!
//! Every game that is played with a mouse on a 3D scene — placing a tower, selecting a unit,
//! aiming at the ground — needs "what is under the cursor", and the engine had the pieces but not
//! the answer: [`Camera::screen_to_ray`](crate::renderer::components::Camera::screen_to_ray) wants
//! the window size, the camera's world position and the cursor, each from a different place, and
//! the ray then has to be cut with the ground by hand. `kale` wrote those fifteen lines; this is
//! them, once.

use crate::core::input::Input;
use crate::core::window::WindowInfo;
use crate::core::World;
use crate::math::{Ray, Vec3};
use crate::renderer::components::{active_camera, Camera};
use gizmo_core::Entity;

/// The ray from the camera through the mouse cursor, or `None` when there is no camera, no
/// window size or no [`Input`] resource.
///
/// The camera is the one **under the cursor**: in split screen, the camera whose
/// [`viewport`](Camera::viewport) contains it (highest [`order`](Camera::order) wins where they
/// overlap), and the ray is cast through that rectangle at its own aspect ratio. Otherwise —
/// one camera, or a cursor outside every viewport — it is
/// [`active_camera`], the camera the frame is rendered through, over the whole window.
///
/// The camera's position is this frame's — through its parents, from their `Transform`s — the
/// position the frame will be rendered from once propagation has run.
pub fn cursor_ray(world: &World) -> Option<Ray> {
    let cursor = world.get_resource::<Input>()?.mouse_position();
    screen_ray(world, cursor)
}

/// The ray from the camera through `point`, in window pixels — [`cursor_ray`] for any point: a
/// finger that is not the one driving the mouse ([`Input::touches`]), a spot a game picks itself.
/// The camera is chosen as there, by which viewport holds the point. `None` when there is no camera
/// or no window size.
pub fn screen_ray(world: &World, point: (f32, f32)) -> Option<Ray> {
    let info = world.get_resource::<WindowInfo>()?;
    let window = (info.width.max(1.0), info.height.max(1.0));
    let cursor = point;

    let cameras = world.query::<&Camera>();
    // A viewport camera under the cursor, else the camera the frame is drawn through.
    let in_viewport = world
        .query::<(Entity, &Camera)>()
        .iter()
        .filter_map(|(entity, c)| c.viewport.map(|v| (entity, c.order, v)))
        .filter(|(_, _, v)| {
            let (x, y) = (cursor.0 / window.0, cursor.1 / window.1);
            x >= v.x && x < v.x + v.width && y >= v.y && y < v.y + v.height
        })
        .max_by_key(|(_, order, _)| *order);
    let (id, screen, size) = match in_viewport {
        Some((id, _, v)) => (
            id,
            (cursor.0 - v.x * window.0, cursor.1 - v.y * window.1),
            (v.width * window.0, v.height * window.1),
        ),
        None => (active_camera(world)?, cursor, window),
    };
    let camera = *cameras.get(id)?;
    drop(cameras);
    let (at, turn) = camera_pose(world, id)?;
    Some(camera.screen_to_ray(screen, size, at, turn))
}

/// Where the ray under the cursor meets the plane through `point` with normal `normal` — the
/// ground under the mouse is `cursor_on_plane(world, Vec3::ZERO, Vec3::Y)`. `None` without a ray
/// (see [`cursor_ray`]), or when the cursor looks away from the plane or along it.
pub fn cursor_on_plane(world: &World, point: Vec3, normal: Vec3) -> Option<Vec3> {
    let ray = cursor_ray(world)?;
    let t = ray.intersect_plane(point, normal)?;
    Some(Vec3::from(ray.at(t)))
}

/// Where the ray under the cursor first meets the ground `field` (a
/// [`HeightField`](crate::terrain::HeightField) centred on the world origin): [`cursor_on_plane`]
/// for ground with hills. `None` without a ray, or when the ray misses the field's heights.
#[cfg(feature = "terrain")]
pub fn cursor_on_heights(world: &World, field: &crate::terrain::HeightField) -> Option<Vec3> {
    ray_on_heights(&cursor_ray(world)?, field)
}

/// Where `ray` first meets the ground `field` (centred on the world origin), coming down onto it
/// from above: marched between the field's highest and lowest heights a quarter cell at a time,
/// then halved down to a thousandth of a millimetre — so a ray that grazes a crest thinner than a
/// quarter cell may pass it. `None` when the ray never gets below the ground.
#[cfg(feature = "terrain")]
pub fn ray_on_heights(ray: &Ray, field: &crate::terrain::HeightField) -> Option<Vec3> {
    let (low, high) = field.height_range();
    let (origin, direction) = (Vec3::from(ray.origin), Vec3::from(ray.direction));
    let above = |t: f32| {
        let p = origin + direction * t;
        p.y - field.height_at(p.x, p.z)
    };
    // The stretch of the ray between the heights the ground has.
    let (from, to) = if direction.y.abs() < 1e-6 {
        if origin.y < low || origin.y > high {
            return None;
        }
        (0.0, field.grid().width().max(field.grid().depth()) * 2.0)
    } else {
        let (a, b) = (
            (high - origin.y) / direction.y,
            (low - origin.y) / direction.y,
        );
        (a.min(b).max(0.0), a.max(b))
    };
    if to < from || above(from) < 0.0 {
        return None;
    }
    let cell = field.grid().cell();
    let step = cell.x.min(cell.y) * 0.25;
    let (mut t, mut last) = (from, from);
    while t < to {
        t = (t + step).min(to);
        if above(t) <= 0.0 {
            let (mut out, mut inside) = (last, t);
            for _ in 0..40 {
                let mid = (out + inside) * 0.5;
                if above(mid) > 0.0 {
                    out = mid;
                } else {
                    inside = mid;
                }
                if inside - out < 1e-6 {
                    break;
                }
            }
            let p = origin + direction * inside;
            return Some(Vec3::new(p.x, field.height_at(p.x, p.z), p.z));
        }
        last = t;
    }
    None
}

/// The window pixel a world-space `point` is drawn at, through the camera the frame is rendered
/// from ([`active_camera`]) — what a box selection tests units against, and where a health bar or
/// a name goes over a 3D thing. Top-left origin, the same pixels as `Input::mouse_position`.
///
/// `None` when the point is behind the camera, or without a camera or a window size. A point in
/// front of the camera but out of view gets a pixel outside the window. When the camera draws into
/// a [`viewport`](Camera::viewport) the pixel is in that rectangle, offset to its place in the
/// window. For another camera, [`Camera::world_to_screen`].
///
/// ```
/// # use gizmo::prelude::*;
/// # use gizmo::core::window::WindowInfo;
/// let mut world = World::new();
/// world.spawn_bundle(CameraBundle {
///     position: Vec3::new(0.0, 0.0, 10.0),
///     yaw: -std::f32::consts::FRAC_PI_2, // looking down −Z
///     primary: true,
///     ..Default::default()
/// });
/// world.insert_resource(WindowInfo { width: 800.0, height: 600.0 });
/// // Spawned this frame, nothing propagated: the origin is still the centre of the window.
/// let p = gizmo::pointer::world_to_screen(&world, Vec3::ZERO).unwrap();
/// assert!((p.x - 400.0).abs() < 1e-3 && (p.y - 300.0).abs() < 1e-3);
/// ```
pub fn world_to_screen(world: &World, point: Vec3) -> Option<crate::math::Vec2> {
    let info = world.get_resource::<WindowInfo>()?;
    let window = (info.width.max(1.0), info.height.max(1.0));
    let id = active_camera(world)?;
    let camera = *world.query::<&Camera>().get(id)?;
    let (origin, size) = match camera.viewport {
        Some(v) => (
            (v.x * window.0, v.y * window.1),
            (v.width * window.0, v.height * window.1),
        ),
        None => ((0.0, 0.0), window),
    };
    let (at, turn) = camera_pose(world, id)?;
    let (x, y) = camera.world_to_screen(point, size, at, turn)?;
    Some(crate::math::Vec2::new(origin.0 + x, origin.1 + y))
}

/// Where the camera is and how it is turned **this frame** — through its parents, from this
/// frame's `Transform`s ([`world_matrix`](crate::systems::transform::world_matrix)). It used to
/// read `GlobalTransform` first, which in game code is a frame behind: a camera spawned this frame
/// read as the origin, and one following a player was a frame late against the frame it renders.
pub(crate) fn camera_pose(world: &World, id: Entity) -> Option<(Vec3, crate::math::Quat)> {
    let (_, rotation, at) = crate::systems::transform::world_matrix(world, world.live(id)?)?
        .to_scale_rotation_translation();
    Some((at, rotation))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundles::CameraBundle;
    use crate::renderer::components::Viewport;

    /// A camera 10 m up and 10 m back, pitched 45° down — the centre of its view is the origin.
    fn scene(width: f32, height: f32, cursor: (f32, f32)) -> World {
        let mut world = World::new();
        world.spawn_bundle(CameraBundle {
            position: Vec3::new(0.0, 10.0, 10.0),
            yaw: -std::f32::consts::FRAC_PI_2,
            pitch: -std::f32::consts::FRAC_PI_4,
            primary: true,
            ..Default::default()
        });
        world.insert_resource(WindowInfo { width, height });
        let mut input = Input::new();
        input.set_mouse_position(cursor.0, cursor.1);
        world.insert_resource(input);
        propagate(&mut world);
        world
    }

    /// `GlobalTransform` is what the frame renders from, and it is written by propagation — run
    /// it, as the app loop does every frame.
    fn propagate(world: &mut World) {
        use crate::core::system::System;
        crate::systems::transform::TransformPropagateSystem.run(world, 0.0);
    }

    #[test]
    fn the_centre_of_the_window_looks_at_what_the_camera_looks_at() {
        for (w, h) in [(1280.0, 720.0), (472.0, 492.0)] {
            let world = scene(w, h, (w * 0.5, h * 0.5));
            let hit = cursor_on_plane(&world, Vec3::ZERO, Vec3::Y).expect("the ground is in view");
            assert!(
                hit.length() < 1e-3,
                "{w}×{h}: the centre ray should hit the origin, got {hit:?}"
            );
        }
    }

    /// Up the screen is further away on the ground, right is right.
    /// A ray through any point is the cursor's ray had the cursor been there: in one window and in
    /// split screen (the camera is the point's, not the cursor's).
    #[test]
    fn a_screen_ray_is_the_cursor_ray_at_that_point() {
        let points = [(640.0, 360.0), (100.0, 600.0), (1200.0, 80.0)];
        for split in [false, true] {
            for p in points {
                let mut at_p = scene(1280.0, 720.0, p);
                let mut elsewhere = scene(1280.0, 720.0, (5.0, 5.0));
                if split {
                    for world in [&mut at_p, &mut elsewhere] {
                        let right = world.spawn_bundle(CameraBundle {
                            position: Vec3::new(20.0, 10.0, 10.0),
                            yaw: -std::f32::consts::FRAC_PI_2,
                            pitch: -std::f32::consts::FRAC_PI_4,
                            ..Default::default()
                        });
                        if let Some(mut c) = world.query_mut::<&mut Camera>().get_mut(right) {
                            c.viewport = Some(Viewport::right_half());
                        }
                        propagate(world);
                    }
                }
                let want = cursor_ray(&at_p).unwrap();
                let got = screen_ray(&elsewhere, p).unwrap();
                assert!(
                    want.origin.distance(got.origin) < 1e-5
                        && want.direction.distance(got.direction) < 1e-5,
                    "{p:?} split {split}: {want:?} / {got:?}"
                );
            }
        }
    }

    #[test]
    fn moving_the_cursor_moves_the_ground_point_the_right_way() {
        let up =
            cursor_on_plane(&scene(1280.0, 720.0, (640.0, 200.0)), Vec3::ZERO, Vec3::Y).unwrap();
        let right =
            cursor_on_plane(&scene(1280.0, 720.0, (1000.0, 360.0)), Vec3::ZERO, Vec3::Y).unwrap();
        assert!(
            up.z < -0.5,
            "higher on screen is further from the camera (−Z), got {up:?}"
        );
        assert!(right.x > 0.5, "right on screen is +X, got {right:?}");
    }

    /// `world_to_screen` is the cursor ray's inverse: the ground point under a cursor projects back
    /// to that cursor, in two window shapes and away from the centre; a point behind the camera has
    /// no pixel; and a camera drawing into the right half puts the pixel in that half.
    #[test]
    fn world_to_screen_inverts_the_cursor_ray() {
        for (w, h) in [(1280.0, 720.0), (472.0, 492.0)] {
            for cursor in [(w * 0.5, h * 0.5), (w * 0.2, h * 0.7), (w * 0.9, h * 0.35)] {
                let world = scene(w, h, cursor);
                let ground =
                    cursor_on_plane(&world, Vec3::ZERO, Vec3::Y).expect("ground under the cursor");
                let back = world_to_screen(&world, ground).expect("in front of the camera");
                assert!(
                    (back.x - cursor.0).abs() < 0.05 && (back.y - cursor.1).abs() < 0.05,
                    "{w}×{h}: {cursor:?} → {ground:?} → {back:?}"
                );
            }
            let world = scene(w, h, (0.0, 0.0));
            assert_eq!(
                world_to_screen(&world, Vec3::new(0.0, 12.0, 14.0)),
                None,
                "behind the camera"
            );
        }
        let mut world = scene(1000.0, 500.0, (0.0, 0.0));
        let id = active_camera(&world).unwrap();
        if let Some(mut c) = world.query_mut::<&mut Camera>().get_mut(id) {
            c.viewport = Some(Viewport::right_half());
        }
        let centre = world_to_screen(&world, Vec3::ZERO).unwrap();
        assert!(
            (centre.x - 750.0).abs() < 0.05 && (centre.y - 250.0).abs() < 0.05,
            "{centre:?}"
        );
    }

    /// A camera spawned this frame, before any propagation: its `GlobalTransform` is still the
    /// default (the origin), and the ray must come from where it is — the centre of the window
    /// still looks at the origin.
    #[test]
    fn a_camera_spawned_this_frame_casts_from_where_it_is() {
        let mut world = World::new();
        world.spawn_bundle(CameraBundle {
            position: Vec3::new(0.0, 10.0, 10.0),
            yaw: -std::f32::consts::FRAC_PI_2,
            pitch: -std::f32::consts::FRAC_PI_4,
            primary: true,
            ..Default::default()
        });
        world.insert_resource(WindowInfo {
            width: 800.0,
            height: 600.0,
        });
        let mut input = Input::new();
        input.set_mouse_position(400.0, 300.0);
        world.insert_resource(input);
        let hit = cursor_on_plane(&world, Vec3::ZERO, Vec3::Y).expect("the ground is in view");
        assert!(
            hit.length() < 1e-3,
            "the ray came from the stale GlobalTransform: {hit:?}"
        );
    }

    /// Looking at the sky: no ground point.
    #[test]
    fn a_cursor_above_the_horizon_has_no_ground_point() {
        assert!(cursor_on_plane(
            &scene(1280.0, 720.0, (640.0, 0.0)),
            Vec3::new(0.0, 20.0, 0.0),
            Vec3::Y
        )
        .is_none());
    }

    /// In split screen the camera under the cursor casts the ray, through its own rectangle: the
    /// centre of the right half looks where the right camera looks.
    #[test]
    fn in_split_screen_the_camera_under_the_cursor_casts_the_ray() {
        let mut world = scene(1280.0, 720.0, (960.0, 360.0));
        // A second camera on the right half, 20 m to the side of the first.
        let right = world.spawn_bundle(CameraBundle {
            position: Vec3::new(20.0, 10.0, 10.0),
            yaw: -std::f32::consts::FRAC_PI_2,
            pitch: -std::f32::consts::FRAC_PI_4,
            ..Default::default()
        });
        if let Some(mut c) = world.query_mut::<&mut Camera>().get_mut(right) {
            c.viewport = Some(Viewport::right_half());
        }
        propagate(&mut world);
        let hit = cursor_on_plane(&world, Vec3::ZERO, Vec3::Y).unwrap();
        assert!(
            (hit - Vec3::new(20.0, 0.0, 0.0)).length() < 1e-2,
            "the right camera's centre is (20, 0, 0), got {hit:?}"
        );
    }
}
