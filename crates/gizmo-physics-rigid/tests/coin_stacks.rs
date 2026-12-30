//! Coins stacked stand: a coin lies on another along a patch of its face (`round_face` in the
//! narrow phase), not on one point in the middle of their overlap, which it tipped on. Of twenty
//! stacks of five 3 mm coins at 240 Hz, none stood before (2026-11-26).

use gizmo_math::{Quat, Vec3};
use gizmo_physics_core::{BodyHandle, Collider, Transform};
use gizmo_physics_rigid::{PhysicsWorld, RigidBody, Velocity};

fn rnd(s: &mut u32) -> f32 {
    *s ^= *s << 13;
    *s ^= *s >> 17;
    *s ^= *s << 5;
    (*s >> 8) as f32 / (1u32 << 24) as f32
}

const STACKS: usize = 20;

/// How many of `STACKS` stacks of five coins stand after five seconds at `hz` substeps a second, and
/// how many sleep.
fn stacks(hz: u32, mut seed: u32) -> (usize, usize) {
    const COINS: usize = 5;
    let (radius, half) = (0.012f32, 0.0015f32);
    let coin = Collider::cylinder(radius, half);
    let tall = half + 2.0 * half * (COINS - 1) as f32;
    let (mut standing, mut asleep) = (0, 0);
    for _ in 0..STACKS {
        let mut w = PhysicsWorld::new().with_substep_rate(hz).unwrap();
        w.add_body(
            BodyHandle::from_id(1),
            RigidBody::new_static(),
            Transform::new(Vec3::new(0.0, -0.05, 0.0)),
            Velocity::default(),
            Collider::box_collider(Vec3::new(0.2, 0.05, 0.2)),
        );
        for k in 0..COINS {
            let mut rb = RigidBody::new(0.005, true);
            rb.update_inertia_from_collider(&coin);
            // Each a little off the one under it, turned anyhow about its axis.
            let mut t = Transform::new(Vec3::new(
                0.004 * (rnd(&mut seed) - 0.5),
                half + (2.0 * half + 2e-4) * k as f32,
                0.004 * (rnd(&mut seed) - 0.5),
            ));
            t.rotation = Quat::from_rotation_y(6.3 * rnd(&mut seed));
            w.add_body(
                BodyHandle::from_id(10 + k as u32),
                rb,
                t,
                Velocity::default(),
                coin.clone(),
            );
        }
        for _ in 0..300 {
            w.step(1.0 / 60.0).unwrap();
        }
        let top = w
            .entity_index_map
            .get(&(10 + COINS as u32 - 1))
            .copied()
            .unwrap();
        standing += usize::from(w.transforms[top].position.y > 0.85 * tall);
        asleep += usize::from(w.rigid_bodies[top].is_sleeping);
    }
    (standing, asleep)
}

#[test]
fn stacks_of_coins_stand() {
    // All 20 now; none before.
    let (standing, _) = stacks(240, 5);
    assert!(standing >= 18, "{standing} of {STACKS} stacks stand");
}

/// At 60 Hz too, where a substep's fall is nearly a coin's thickness: an island of thin bodies is
/// swept more at a coarse substep (`ConstraintSolver::thin_sweeps`). Of these sixty, 36 stood and 5
/// slept at the 20 sweeps any island had; 58 and 41 now, as at 240 Hz.
#[test]
fn stacks_of_coins_stand_at_60_hz() {
    let (mut standing, mut asleep) = (0, 0);
    for seed in [5, 77, 991] {
        let (s, a) = stacks(60, seed);
        standing += s;
        asleep += a;
    }
    let all = 3 * STACKS;
    assert!(standing >= 52, "{standing} of {all} stacks stand");
    assert!(asleep >= 25, "{asleep} of {all} stacks sleep");
}

/// A stack of coins put down square comes to rest and sleeps. A contact took the impulse it had in
/// the last substep from the first old point within the warm start's 2 cm, not the nearest: a coin's
/// points are 17 mm apart, and when the narrow phase listed them in another order a point took its
/// neighbour's. The torque that left grew every step — a stack of three rocked at 0.16 rad/s, five
/// at 0.3, and none slept (2026-11-26).
#[test]
fn a_square_stack_of_coins_sleeps() {
    let half = 0.0015f32;
    let coin = Collider::cylinder(0.012, half);
    for coins in [3usize, 5] {
        let mut w = PhysicsWorld::new();
        w.add_body(
            BodyHandle::from_id(1),
            RigidBody::new_static(),
            Transform::new(Vec3::new(0.0, -0.05, 0.0)),
            Velocity::default(),
            Collider::box_collider(Vec3::new(0.2, 0.05, 0.2)),
        );
        for k in 0..coins {
            let mut rb = RigidBody::new(0.005, true);
            rb.update_inertia_from_collider(&coin);
            w.add_body(
                BodyHandle::from_id(10 + k as u32),
                rb,
                Transform::new(Vec3::new(0.0, half + 2.0 * half * k as f32, 0.0)),
                Velocity::default(),
                coin.clone(),
            );
        }
        let mut peak = 0.0f32;
        for _ in 0..120 {
            w.step(1.0 / 60.0).unwrap();
            for k in 0..coins {
                peak = peak.max(
                    w.velocities[w.entity_index_map.get(&(10 + k as u32)).copied().unwrap()]
                        .angular
                        .length(),
                );
            }
        }
        assert!(peak < 0.01, "{coins} coins: rocked at {peak} rad/s");
        assert!(
            (0..coins).all(|k| w.rigid_bodies
                [w.entity_index_map.get(&(10 + k as u32)).copied().unwrap()]
            .is_sleeping),
            "{coins} coins: not asleep"
        );
    }
}
