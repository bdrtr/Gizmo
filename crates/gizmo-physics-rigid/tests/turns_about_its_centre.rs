//! A body turns about its centre of mass, wherever its origin is.
//!
//! Position integration moved the origin by the linear velocity and turned the body about it, while
//! the solver read that velocity as the centre of mass's: a point it had stopped went on moving. A
//! car's box, its centre of mass 0.4 m down, tumbling down a road, was sunk in it by its own turn
//! after each solve and put back to where it began (`PhysicsWorld::hold_set_going`), and hung in the
//! air at 150 km/h (found writing `dugum`, a racing game, 2026-12-30).

use gizmo_math::{Quat, Vec3};
use gizmo_physics_core::{BodyHandle, Collider, Transform};
use gizmo_physics_rigid::{Joint, PhysicsWorld, RigidBody, Velocity};

const OFFSET: Vec3 = Vec3::new(0.0, -0.4, 0.3);

fn car() -> (RigidBody, Collider) {
    let shape = Collider::box_collider(Vec3::new(0.9, 0.35, 2.0));
    let mut rb = RigidBody::new(950.0, true);
    rb.update_inertia_from_collider(&shape);
    rb.center_of_mass = OFFSET;
    rb.linear_damping = 0.0;
    rb.angular_damping = 0.0;
    (rb, shape)
}

fn centre(w: &PhysicsWorld, i: usize) -> Vec3 {
    let t = &w.transforms[i];
    t.position + t.rotation * w.rigid_bodies[i].center_of_mass
}

/// Nothing touching it, its centre of mass goes straight on, however it turns; with a second body on
/// a joint far off the first, which is solved by the joints' own steps, the pair's does.
#[test]
fn a_free_bodys_centre_of_mass_goes_straight() {
    for hz in [60u32, 240] {
        for jointed in [false, true] {
            let mut w = PhysicsWorld::new()
                .with_gravity(Vec3::ZERO)
                .with_substep_rate(hz)
                .unwrap();
            let going = Vec3::new(3.0, 1.0, -2.0);
            for i in 0..1 + usize::from(jointed) {
                let (rb, shape) = car();
                let mut v = Velocity::new(going);
                v.angular = Vec3::new(2.0, 7.0, 1.0);
                let at = Vec3::new(0.0, 5.0 * i as f32, 0.0);
                w.add_body(
                    BodyHandle::from_id(i as u32),
                    rb,
                    Transform::new(at),
                    v,
                    shape,
                );
            }
            if jointed {
                // Turning alike, they turn about each other on the joint from then on.
                w.joints.push(Joint::ball_socket(
                    BodyHandle::from_id(0),
                    BodyHandle::from_id(1),
                    Vec3::new(0.0, 2.5, 0.0),
                    Vec3::new(0.0, -2.5, 0.0),
                ));
            }
            let n = w.transforms.len();
            let middle = |w: &PhysicsWorld| (0..n).map(|i| centre(w, i)).sum::<Vec3>() / n as f32;
            let from = middle(&w);
            for _ in 0..hz {
                w.step(1.0 / hz as f32).unwrap();
            }
            let off = middle(&w) - from - going;
            assert!(
                off.length() < 5e-3,
                "{hz} Hz, jointed {jointed}: its centre of mass is {off} off its way"
            );
        }
    }
}

/// A kinematic body turns about its `Transform`, where a game puts a turntable's axis.
#[test]
fn a_kinematic_body_turns_about_its_origin() {
    let mut w = PhysicsWorld::new();
    let (_, shape) = car();
    let mut rb = RigidBody::new_kinematic();
    rb.center_of_mass = OFFSET;
    let v = Velocity {
        angular: Vec3::Y * 2.0,
        ..Default::default()
    };
    w.add_body(
        BodyHandle::from_id(0),
        rb,
        Transform::new(Vec3::Y),
        v,
        shape,
    );
    for _ in 0..60 {
        w.step(1.0 / 60.0).unwrap();
    }
    assert_eq!(w.transforms[0].position, Vec3::Y);
    assert!(w.transforms[0].rotation.angle_between(Quat::IDENTITY) > 1.9);
}

/// Cars thrown tumbling at a floor do not stand in the air in mid-motion. Of 300 at each rate 59 did at
/// 60 Hz, 35 at 120 and 21 at 240, the longest for two seconds. What is left at 60 Hz (3 of 1500) is
/// what a box with its centre of mass in the middle does there too (1 of 1500); at 120 and 240, none.
#[test]
fn a_tumbling_car_does_not_hang_in_the_air() {
    for hz in [60u32, 120, 240] {
        let mut s = 11u32;
        let mut rnd = || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            (s >> 8) as f32 / (1u32 << 24) as f32
        };
        let mut hung = 0;
        for _ in 0..200 {
            let mut w = PhysicsWorld::new().with_substep_rate(hz).unwrap();
            w.add_body(
                BodyHandle::from_id(0),
                RigidBody::new_static(),
                Transform::new(Vec3::new(0.0, -0.5, 0.0)),
                Velocity::default(),
                Collider::box_collider(Vec3::new(100.0, 0.5, 300.0)),
            );
            let (mut rb, shape) = car();
            rb.center_of_mass = Vec3::new(0.0, -0.4, 0.0);
            let mut t = Transform::new(Vec3::new(0.0, 2.2, -150.0));
            t.rotation = Quat::from_rotation_y(6.0 * rnd()) * Quat::from_rotation_x(6.0 * rnd());
            let v = Velocity {
                linear: Vec3::new(5.0 * rnd(), -10.0 * rnd(), 60.0 * rnd()),
                angular: Vec3::new(rnd() - 0.5, rnd() - 0.5, rnd() - 0.5) * 60.0,
                ..Default::default()
            };
            w.add_body(BodyHandle::from_id(1), rb, t, v, shape);
            let (mut run, mut longest) = (0, 0);
            let mut last = (Vec3::ZERO, Quat::IDENTITY);
            for _ in 0..hz * 3 {
                w.step(1.0 / hz as f32).unwrap();
                let (t, v) = (&w.transforms[1], &w.velocities[1]);
                let still =
                    t.position.distance(last.0) < 1e-5 && t.rotation.dot(last.1).abs() > 1.0 - 1e-7;
                let going = v.linear.length() > 0.5 || v.angular.length() > 0.5;
                run = if still && going && !w.rigid_bodies[1].is_sleeping {
                    run + 1
                } else {
                    0
                };
                longest = longest.max(run);
                last = (t.position, t.rotation);
            }
            hung += usize::from(longest >= 3);
        }
        let most = if hz == 60 { 3 } else { 0 };
        assert!(hung <= most, "{hz} Hz: {hung} of 200 hung in mid-motion");
    }
}
