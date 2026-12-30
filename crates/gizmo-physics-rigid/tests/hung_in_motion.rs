//! A body held after the solve (`PhysicsWorld::hold_set_going`) goes on: a thin body sliding and
//! turning on a floor was put back to where it began the substep for sinking half a millimetre too
//! far, and did the same again in the next, awake, with its velocity, going nowhere (2026-12-30).
//! Nor does it end in the floor: a rod rolling fast went in by a little every substep.

use gizmo_math::{Quat, Vec3};
use gizmo_physics_core::{BodyHandle, Collider, Transform};
use gizmo_physics_rigid::{PhysicsWorld, RigidBody, Velocity};

fn rnd(s: &mut u32) -> f32 {
    *s ^= *s << 13;
    *s ^= *s >> 17;
    *s ^= *s << 5;
    (*s >> 8) as f32 / (1u32 << 24) as f32
}

/// Of `shots` thin bodies thrown spinning at a floor, how many stood in one pose for three substeps
/// or more, awake and moving, and how many ended with their middle under the floor.
fn thrown(hz: u32, shots: usize) -> (usize, usize) {
    let mut s = 7u32;
    let (mut hung, mut under) = (0, 0);
    for n in 0..shots {
        let mut w = PhysicsWorld::new().with_substep_rate(hz).unwrap();
        w.add_body(
            BodyHandle::from_id(1),
            RigidBody::new_static(),
            Transform::new(Vec3::new(0.0, -0.5, 0.0)),
            Velocity::default(),
            Collider::box_collider(Vec3::new(100.0, 0.5, 100.0)),
        );
        let shape = match n % 4 {
            0 => Collider::cylinder(0.012, 0.001),
            1 => Collider::box_collider(Vec3::new(0.2, 0.004, 0.05)),
            2 => Collider::capsule(0.01, 0.2),
            _ => Collider::box_collider(Vec3::new(0.02, 0.03, 0.01)),
        };
        let mut rb = RigidBody::new(0.02, true);
        rb.update_inertia_from_collider(&shape);
        let mut t = Transform::new(Vec3::new(0.0, 0.05 + 0.3 * rnd(&mut s), 0.0));
        t.rotation =
            Quat::from_rotation_y(6.0 * rnd(&mut s)) * Quat::from_rotation_x(6.0 * rnd(&mut s));
        let v = Velocity {
            linear: Vec3::new(4.0 * rnd(&mut s), -30.0 * rnd(&mut s) * rnd(&mut s), 0.0),
            angular: Vec3::new(rnd(&mut s) - 0.5, rnd(&mut s) - 0.5, rnd(&mut s) - 0.5) * 400.0,
            ..Default::default()
        };
        w.add_body(BodyHandle::from_id(2), rb, t, v, shape);
        let (mut run, mut longest) = (0, 0);
        let mut last = (Vec3::ZERO, Quat::IDENTITY);
        for _ in 0..hz * 4 {
            w.step(1.0 / hz as f32).unwrap();
            let i = w.entity_index_map.get(&2).copied().unwrap();
            let (t, v) = (&w.transforms[i], &w.velocities[i]);
            let still =
                t.position.distance(last.0) < 1e-6 && t.rotation.dot(last.1).abs() > 1.0 - 1e-7;
            let going = v.linear.length() > 0.05 || v.angular.length() > 0.5;
            run = if still && going && !w.rigid_bodies[i].is_sleeping {
                run + 1
            } else {
                0
            };
            longest = longest.max(run);
            last = (t.position, t.rotation);
        }
        hung += usize::from(longest >= 3);
        under += usize::from(last.0.y < 0.0);
    }
    (hung, under)
}

/// At 60 Hz 65 of 800 hung before and 39 ended in the floor, 6 at 240, every one a rod: its spin about
/// its own axis, hundreds of rad/s, swung the axis round a cone (`integrator::Turn`). None now.
#[test]
fn a_thin_body_thrown_spinning_at_a_floor_neither_hangs_nor_ends_in_it() {
    for (hz, most) in [(60, 6), (120, 4), (240, 0)] {
        let (hung, under) = thrown(hz, 800);
        assert!(hung <= most, "{hz} Hz: {hung} of 800 hung in mid-motion");
        assert_eq!(under, 0, "{hz} Hz: of 800, in the floor");
    }
}
