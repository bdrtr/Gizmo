//! A game that throws, breaks and hits, over a rollback session: bodies come and go inside the
//! window, and what a blow lands on is asked of the world from the input callback.
#![cfg(feature = "rollback")]

use gizmo_math::{Quat, Vec3};
use gizmo_net::rollback::{LoopbackTransport, PlayerInput, RollbackSession};
use gizmo_physics_core::{BodyHandle, Collider, Transform};
use gizmo_physics_rigid::world::QueryFilter;
use gizmo_physics_rigid::{PhysicsWorld, RigidBody, Velocity};

const DT: f32 = 1.0 / 60.0;
const THROW: u32 = 1;
const HIT: u32 = 2;
const TICKS: u64 = 600;

/// The next handle, and the balls in the air with the ticks each has left.
#[derive(Clone, Debug, PartialEq)]
struct Things {
    next: u32,
    balls: Vec<(BodyHandle, u32)>,
    landed: u32,
    tick: u64,
}

fn add(w: &mut PhysicsWorld, body: BodyHandle, col: Collider, at: Vec3, going: Vec3) {
    let mut rb = RigidBody::new(1.0, true);
    rb.update_inertia_from_collider(&col);
    let v = Velocity {
        linear: going,
        ..Default::default()
    };
    w.add_body(body, rb, Transform::new(at), v, col);
}

fn start_of(player: u32) -> Vec3 {
    Vec3::new(player as f32 * 1.4 - 0.7, 0.5, 6.0)
}

fn world() -> PhysicsWorld {
    let mut w = PhysicsWorld::new();
    w.add_body(
        BodyHandle::from_id(0),
        RigidBody::new_static(),
        Transform::new(Vec3::new(0.0, -0.5, 0.0)),
        Velocity::default(),
        Collider::box_collider(Vec3::new(30.0, 0.5, 30.0)),
    );
    for p in 0..2 {
        let col = Collider::box_collider(Vec3::splat(0.5));
        add(
            &mut w,
            BodyHandle::from_id(1 + p),
            col,
            start_of(p),
            Vec3::ZERO,
        );
    }
    w
}

fn apply(w: &mut PhysicsWorld, s: &mut Things, player: u32, input: &PlayerInput) {
    let me = BodyHandle::from_id(1 + player);
    let way = if player == 0 { Vec3::X } else { -Vec3::X };
    let i = *w.entity_index_map.get(&me.id()).unwrap();
    w.rigid_bodies[i].wake_up();
    w.velocities[i].linear.x += f32::from(input.joystick_x) / 127.0 * 0.6;
    let at = w.transforms[i].position;
    if input.buttons & THROW != 0 {
        let body = BodyHandle::from_id(s.next);
        s.next += 1;
        s.balls.push((body, 25));
        add(
            w,
            body,
            Collider::sphere(0.2),
            at + way * 0.8 + Vec3::Y * 0.3,
            way * 12.0,
        );
    }
    if input.buttons & HIT != 0 {
        let hit = w.overlap_shape(
            &Collider::sphere(0.4).shape,
            at + way * 0.9,
            Quat::IDENTITY,
            QueryFilter::default().excluding(&[BodyHandle::from_id(0), me]),
        );
        for body in hit {
            let i = *w.entity_index_map.get(&body.id()).unwrap();
            w.rigid_bodies[i].wake_up();
            w.velocities[i].linear += way * 5.0 + Vec3::Y * 2.0;
            s.landed += 1;
        }
    }
}

fn rule(w: &mut PhysicsWorld, s: &mut Things) {
    for (_, left) in &mut s.balls {
        *left -= 1;
    }
    for &(body, _) in s.balls.iter().filter(|(_, left)| *left == 0) {
        w.remove_body_at(*w.entity_index_map.get(&body.id()).unwrap());
    }
    s.balls.retain(|(_, left)| *left > 0);
    // Now and then both are put back where they began, and may be hit there on the next tick: a query
    // that asked boxes from before the move would miss on the peer that did not roll back over it.
    s.tick += 1;
    if s.tick.is_multiple_of(45) {
        for p in 0..2 {
            let i = *w.entity_index_map.get(&(1 + p)).unwrap();
            w.transforms[i] = Transform::new(start_of(p));
            w.velocities[i] = Velocity::default();
        }
    }
}

fn input(player: u64, tick: u64) -> PlayerInput {
    let mut r = (tick / 5 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (player << 17);
    r ^= r >> 29;
    r = r.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    r ^= r >> 32;
    let mut input = PlayerInput::empty(tick);
    // Still at the end, so that the last inputs are what the other peer guesses.
    if tick + 40 > TICKS {
        return input;
    }
    // Toward the other, mostly.
    let toward = if player == 0 { 1 } else { -1 };
    input.joystick_x = if r.is_multiple_of(4) { -90 } else { 110 } * toward;
    if tick.is_multiple_of(5) {
        input.buttons = [THROW, HIT, HIT, 0][(r >> 8) as usize % 4];
    }
    input
}

/// **Two peers and the unhurried run agree**, thrown balls, removed balls and landed blows alike.
#[test]
fn bodies_and_blows_come_out_the_same_on_both_peers() {
    let start = Things {
        next: 10,
        balls: Vec::new(),
        landed: 0,
        tick: 0,
    };
    let (mut truth, mut told) = (world(), start.clone());
    for t in 0..TICKS {
        truth.refresh_queries();
        for p in 0..2 {
            apply(&mut truth, &mut told, p, &input(u64::from(p), t));
        }
        truth.step(DT).unwrap();
        truth.refresh_queries();
        rule(&mut truth, &mut told);
    }
    assert!(told.next > 20 && told.landed > 20, "{told:?}");

    for (lag, drop) in [(0, 0), (4, 0), (6, 7)] {
        let (a, b) = LoopbackTransport::pair(lag, drop);
        let mut peers = [(a, 0u32), (b, 1)]
            .map(|(t, p)| RollbackSession::with_state(world(), start.clone(), t, p, 1 - p, 60, DT));
        for _ in 0..TICKS * 3 {
            for (p, s) in peers.iter_mut().enumerate() {
                if s.tick < TICKS {
                    s.try_advance_with(input(p as u64, s.tick), &apply, &rule, 12);
                } else {
                    s.poll_remote();
                }
            }
        }
        for (p, peer) in peers.iter().enumerate() {
            let name = format!("player {p}, lag {lag}, drop {drop}");
            assert_eq!(peer.tick, TICKS, "{name}");
            assert_eq!(peer.state, told, "{name}");
            assert_eq!(peer.state_hash(), truth.state_hash(), "{name}");
        }
    }
}

/// **A rollback says how far it moved what it moved**: the other player set off four ticks before it
/// was known, and is that much further on; nothing else is mentioned, nor on a tick with no rollback.
#[test]
fn a_correction_is_what_the_late_input_moved() {
    const SPEED: f32 = 6.0;
    let world = || {
        let mut w = PhysicsWorld::new().with_gravity(Vec3::ZERO);
        for p in 0..2 {
            let at = Vec3::new(0.0, 0.0, p as f32 * 5.0);
            add(
                &mut w,
                BodyHandle::from_id(1 + p),
                Collider::sphere(0.5),
                at,
                Vec3::ZERO,
            );
        }
        w
    };
    let go = |w: &mut PhysicsWorld, player: u32, input: &PlayerInput| {
        let i = player as usize;
        w.rigid_bodies[i].wake_up();
        w.velocities[i].linear = Vec3::X * SPEED * f32::from(input.joystick_x) / 127.0;
    };
    let (a, b) = LoopbackTransport::pair(4, 0);
    let mut a = RollbackSession::new(world(), a, 0, 1, 60, DT);
    let mut b = RollbackSession::new(world(), b, 1, 0, 60, DT);
    let mut told = Vec::new();
    for _ in 0..60 {
        a.try_advance(PlayerInput::empty(a.tick), &go, 12);
        if a.rolled_back() > 0 {
            told.push((a.rolled_back(), a.corrections().to_vec()));
        } else {
            assert!(a.corrections().is_empty());
        }
        let mut input = PlayerInput::empty(b.tick);
        input.joystick_x = if b.tick >= 20 { 127 } else { 0 };
        b.try_advance(input, &go, 12);
    }
    let [(ticks, moved)] = &told[..] else {
        panic!("one rollback: {told:?}");
    };
    assert_eq!(moved.len(), 1, "{moved:?}");
    assert_eq!(moved[0].body, BodyHandle::from_id(2));
    let far = SPEED * DT * *ticks as f32;
    assert!(
        *ticks >= 4 && (moved[0].position - Vec3::X * far).length() < far * 0.1,
        "{ticks} ticks, {moved:?}"
    );
}
