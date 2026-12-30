//! A body on the open edge of a mesh: the top of a wall one sheet thick, past which there is no
//! surface.
//!
//! The narrow phase took every edge of a triangle for one the surface goes on past, and gave a car's
//! box astride a wall's top the wall's face, and all of the box behind it as depth. The contact was
//! nowhere the solver could use it, `PhysicsWorld::hold_set_going` put the box back to where the
//! substep began, and it hung there for good, its wheels spinning it up to 200 rad/s (found writing
//! `dugum`, a racing game, 2026-12-30).

use gizmo_math::{Quat, Vec3};
use gizmo_physics_core::{BodyHandle, Collider, Transform};
use gizmo_physics_rigid::{PhysicsWorld, RigidBody, Velocity};

/// A wall 1.3 m high along x, a sheet of triangles 3 m long.
fn wall() -> Collider {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for i in 0..41u32 {
        let x = 3.0 * i as f32 - 60.0;
        vertices.extend([Vec3::new(x, 0.0, 0.0), Vec3::new(x, 1.3, 0.0)]);
        if i < 40 {
            let a = 2 * i;
            indices.extend([a, a + 1, a + 2, a + 1, a + 3, a + 2]);
        }
    }
    Collider::trimesh(vertices, indices)
}

/// Thrown at the wall's top: how many of `shots` stood still in the air in mid-motion for three
/// substeps or more, and the longest any did, in substeps.
fn hung(hz: u32, shots: usize) -> (usize, u32) {
    let mut s = 7u32;
    let mut rnd = || {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        (s >> 8) as f32 / (1u32 << 24) as f32
    };
    let (mut hung, mut most) = (0, 0);
    let shape = Collider::box_collider(Vec3::new(0.9, 0.35, 2.0));
    for _ in 0..shots {
        let mut w = PhysicsWorld::new().with_substep_rate(hz).unwrap();
        w.add_body(
            BodyHandle::from_id(0),
            RigidBody::new_static(),
            Transform::new(Vec3::ZERO),
            Velocity::default(),
            wall(),
        );
        let mut rb = RigidBody::new(950.0, true);
        rb.update_inertia_from_collider(&shape);
        rb.center_of_mass = Vec3::new(0.0, -0.4, 0.0);
        let mut t = Transform::new(Vec3::new(-40.0, 2.0 + rnd(), 2.0 * rnd() - 1.0));
        t.rotation = Quat::from_rotation_y(6.0 * rnd()) * Quat::from_rotation_x(1.6 * rnd() - 0.8);
        let v = Velocity {
            linear: Vec3::new(40.0 * rnd(), -8.0 * rnd(), 6.0 * rnd() - 3.0),
            angular: Vec3::new(rnd() - 0.5, rnd() - 0.5, rnd() - 0.5) * 12.0,
            ..Default::default()
        };
        w.add_body(BodyHandle::from_id(1), rb, t, v, shape.clone());
        let (mut run, mut longest) = (0, 0);
        let mut last = Transform::new(Vec3::ZERO);
        for _ in 0..hz * 3 / 2 {
            w.step(1.0 / hz as f32).unwrap();
            let (t, v) = (w.transforms[1], &w.velocities[1]);
            let still = t.position.distance(last.position) < 1e-5
                && t.rotation.dot(last.rotation).abs() > 1.0 - 1e-7;
            run = if still && v.linear.length() > 0.5 {
                run + 1
            } else {
                0
            };
            longest = longest.max(run);
            last = t;
        }
        hung += usize::from(longest >= 3);
        most = most.max(longest);
    }
    (hung, most)
}

/// Of 400 at each rate 308 hung at 60 Hz and 170 at 120, for as long as they were watched. What is left
/// is a box rocking on the edge for a moment: 7 and 5, none longer than a quarter of a second.
#[test]
fn a_car_on_a_walls_top_does_not_hang_there() {
    std::thread::scope(|s| {
        for (hz, few) in [(60, 12), (120, 12), (240, 2)] {
            s.spawn(move || {
                let (hung, most) = hung(hz, 400);
                assert!(
                    hung <= few && most <= hz / 4,
                    "{hz} Hz: {hung} of 400 hung in mid-motion, up to {most} substeps"
                );
            });
        }
    });
}
