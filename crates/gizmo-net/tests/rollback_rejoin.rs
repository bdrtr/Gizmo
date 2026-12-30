//! A player whose game was closed in the middle of a match comes back to it.
#![cfg(feature = "rollback")]

use gizmo_math::Vec3;
use gizmo_net::rollback::{
    Handshake, LoopbackTransport, NetworkPacket, PlayerInput, RollbackSession, Transport,
};
use gizmo_physics_core::{BodyHandle, Collider, Transform};
use gizmo_physics_rigid::{PhysicsWorld, RigidBody, Velocity};
use std::cell::RefCell;
use std::rc::Rc;

const DT: f32 = 1.0 / 60.0;
const LEAD: u64 = 12;
const END: u64 = 420;

/// A wire that outlives the session over it, as an address does.
#[derive(Clone)]
struct Wire(Rc<RefCell<LoopbackTransport>>);

impl Transport for Wire {
    fn send(&mut self, packet: &NetworkPacket) {
        self.0.borrow_mut().send(packet);
    }
    fn poll(&mut self) -> Vec<NetworkPacket> {
        self.0.borrow_mut().poll()
    }
}

fn world() -> PhysicsWorld {
    let mut w = PhysicsWorld::new();
    let slab = Collider::box_collider(Vec3::new(60.0, 1.0, 60.0));
    let ground = Transform::new(Vec3::new(0.0, -1.0, 0.0));
    let still = Velocity::default();
    let fixed = RigidBody::new_static();
    w.add_body(BodyHandle::from_id(0), fixed, ground, still, slab);
    for id in 1..=2u32 {
        let shape = Collider::box_collider(Vec3::splat(0.5));
        let mut body = RigidBody::new(1.0, true);
        body.update_inertia_from_collider(&shape);
        let at = Transform::new(Vec3::new(id as f32 * 1.2, 0.5, 0.0));
        w.add_body(BodyHandle::from_id(id), body, at, still, shape);
    }
    w
}

/// The game's own state: not something a physics snapshot has.
type Score = [u64; 2];

fn apply(w: &mut PhysicsWorld, score: &mut Score, player: u32, input: &PlayerInput) {
    let i = player as usize + 1;
    w.rigid_bodies[i].wake_up();
    w.velocities[i].linear.x += f32::from(input.joystick_x) / 127.0;
    score[player as usize] = score[player as usize]
        .wrapping_mul(31)
        .wrapping_add(u64::from(input.buttons) + 1);
}

/// Every tick's differs by player; nothing in the last hundred, so that every guess is put right.
fn input(player: u32, tick: u64) -> PlayerInput {
    let mut i = PlayerInput::empty(tick);
    if tick < END - 100 {
        i.joystick_x = (((tick / 3 * 7 + u64::from(player) * 5) % 11) as i8 - 5) * 20;
        i.buttons = (tick / 5 * 13 + u64::from(player)) as u32 % 7;
    }
    i
}

type Session = RollbackSession<Wire, Score>;

fn session(wire: &Wire, player: u32) -> Session {
    let ids = (player, 1 - player);
    let mut s = RollbackSession::with_state(world(), [0; 2], wire.clone(), ids.0, ids.1, 60, DT);
    s.hash_state_with(|s: &Score| s[0] ^ s[1].rotate_left(32));
    s.allow_rejoin();
    s
}

fn frame(s: &mut Session, player: u32) {
    if s.tick < END {
        // What a player who has just come back holds is of no matter until they have caught up.
        let i = match s.catching_up() {
            Some(_) => PlayerInput {
                buttons: 6,
                ..PlayerInput::empty(0)
            },
            None => input(player, s.tick),
        };
        s.try_advance_with(i, &apply, &|_, _| {}, LEAD);
    } else {
        s.poll_remote();
    }
}

fn alone() -> (u64, Score) {
    let (mut w, mut score) = (world(), [0; 2]);
    for t in 0..END {
        w.refresh_queries();
        apply(&mut w, &mut score, 0, &input(0, t));
        apply(&mut w, &mut score, 1, &input(1, t));
        w.step(DT).unwrap();
        w.refresh_queries();
    }
    (w.state_hash(), score)
}

fn wires(lag: u32, drop: u32) -> [Wire; 2] {
    let (a, b) = LoopbackTransport::pair(lag, drop);
    [a, b].map(|w| Wire(Rc::new(RefCell::new(w))))
}

/// Plays a match in which `closed` says, at every frame, whose game is closed and started again
/// `away` frames later. Both must end where the match without any of it ends.
fn plays(lag: u32, drop: u32, away: u64, closed: &[(u64, u32)]) {
    let what = format!("lag {lag}, drop {drop}, away {away}, {closed:?}");
    let wires = wires(lag, drop);
    let mut sides = [0, 1].map(|p| Some(session(&wires[p as usize], p)));
    let mut seen = 0;
    for f in 0..END + 500 {
        for (at, who) in closed {
            if f == *at {
                sides[*who as usize] = None;
            } else if f == at + away {
                sides[*who as usize] = Some(session(&wires[*who as usize], *who));
            }
        }
        for (p, side) in sides.iter_mut().enumerate() {
            if let Some(s) = side {
                frame(s, p as u32);
                seen += u64::from(s.catching_up().is_some() || s.peer_returning());
                assert!(!s.peer_left(), "{what}: given up at {f}");
            }
        }
    }
    let truth = alone();
    for (p, s) in sides.iter().flatten().enumerate() {
        assert_eq!(s.desync(), None, "{what}: player {p}");
        assert_eq!(s.tick, END, "{what}: player {p} is held");
        let end = (s.state_hash(), s.state);
        assert_eq!(end, truth, "{what}: player {p} ended elsewhere");
        assert!(!s.peer_returning() && s.catching_up().is_none(), "{what}");
    }
    assert!(seen > 0, "{what}: nobody came back");
}

/// Early, in the middle, late; either player; at once or after a while; over a link that loses
/// every fifth packet.
#[test]
fn who_comes_back_plays_on_from_where_the_match_stood() {
    for (at, who) in [(14, 0), (40, 1), (163, 0), (250, 1)] {
        plays(0, 0, 1, &[(at, who)]);
        plays(3, 0, 200, &[(at, 1 - who)]);
        plays(4, 5, 30, &[(at, who)]);
    }
}

/// Twice the same one, the second time while still catching up; one after the other; and one while
/// the other is catching up.
#[test]
fn it_may_happen_again() {
    plays(3, 7, 5, &[(200, 1), (209, 1)]);
    plays(3, 7, 5, &[(150, 1), (250, 1)]);
    plays(3, 7, 5, &[(150, 1), (250, 0)]);
    for at in 225..228 {
        plays(3, 0, 5, &[(200, 1), (at, 0)]);
    }
}

/// Without `allow_rejoin` a peer that was started again has left, as before; and one that allows it
/// does not play with one that does not.
#[test]
fn both_must_allow_it() {
    let [a, b] = wires(1, 0);
    let plain = |wire: &Wire, p: u32| {
        RollbackSession::with_state(world(), [0; 2], wire.clone(), p, 1 - p, 60, DT)
    };
    let (mut one, mut other) = (session(&a, 0), plain(&b, 1));
    for _ in 0..20 {
        frame(&mut one, 0);
        frame(&mut other, 1);
    }
    assert!(matches!(one.handshake(), Handshake::Refused(_)));
    assert!(matches!(other.handshake(), Handshake::Refused(_)));

    let [a, b] = wires(1, 0);
    let (mut one, mut other) = (plain(&a, 0), plain(&b, 1));
    for f in 0..200 {
        if f == 100 {
            other = plain(&b, 1);
        }
        frame(&mut one, 0);
        frame(&mut other, 1);
    }
    assert!(one.peer_left());
}

/// Who left said so, and is not waited for.
#[test]
fn who_leaves_does_not_come_back() {
    let [a, b] = wires(1, 0);
    let (mut one, mut other) = (session(&a, 0), session(&b, 1));
    for f in 0..200 {
        if f == 100 {
            other.leave();
            other = session(&b, 1);
        }
        frame(&mut one, 0);
        frame(&mut other, 1);
    }
    assert!(one.peer_left());
}
