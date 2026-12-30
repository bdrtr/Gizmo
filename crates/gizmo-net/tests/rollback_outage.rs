//! A link that goes quiet and comes back, packets that overtake each other, a peer that simulates
//! otherwise and one that goes away: what the internet has and a steady simulated lag does not.
#![cfg(feature = "rollback")]

use gizmo_math::Vec3;
use gizmo_net::rollback::{
    Handshake, LoopbackTransport, NetworkPacket, PlayerInput, RollbackSession, Transport,
};
use gizmo_physics_core::{BodyHandle, Collider, Transform};
use gizmo_physics_rigid::{PhysicsWorld, RigidBody, Velocity};
use std::cell::Cell;
use std::rc::Rc;

const DT: f32 = 1.0 / 60.0;
const LEAD: u64 = 12;
const END: u64 = 300;

/// Loses everything sent while `down`.
struct Link {
    wire: LoopbackTransport,
    down: Rc<Cell<bool>>,
}

impl Transport for Link {
    fn send(&mut self, packet: &NetworkPacket) {
        if !self.down.get() {
            self.wire.send(packet);
        }
    }
    fn poll(&mut self) -> Vec<NetworkPacket> {
        self.wire.poll()
    }
}

fn world() -> PhysicsWorld {
    let mut w = PhysicsWorld::new();
    let ground = Transform::new(Vec3::new(0.0, -1.0, 0.0));
    let slab = Collider::box_collider(Vec3::new(60.0, 1.0, 60.0));
    w.add_body(
        BodyHandle::from_id(0),
        RigidBody::new_static(),
        ground,
        Velocity::default(),
        slab,
    );
    for id in 1..=2u32 {
        let shape = Collider::box_collider(Vec3::splat(0.5));
        let mut body = RigidBody::new(1.0, true);
        body.update_inertia_from_collider(&shape);
        let at = Transform::new(Vec3::new(id as f32 * 1.2, 0.5, 0.0));
        w.add_body(
            BodyHandle::from_id(id),
            body,
            at,
            Velocity::default(),
            shape,
        );
    }
    w
}

fn apply(w: &mut PhysicsWorld, player: u32, input: &PlayerInput) {
    let i = player as usize + 1;
    w.rigid_bodies[i].wake_up();
    w.velocities[i].linear.x += f32::from(input.joystick_x) / 127.0;
}

/// Changes every few ticks, so a lost one is a wrong guess; nothing in the last hundred, so that by
/// the end every guess has been put right.
fn input(player: u32, tick: u64) -> PlayerInput {
    let mut i = PlayerInput::empty(tick);
    if tick < END - 100 {
        i.joystick_x = (((tick / 3 * 7 + u64::from(player) * 5) % 11) as i8 - 5) * 20;
    }
    i
}

type Session = RollbackSession<Link>;

fn pair() -> (Session, Session, Rc<Cell<bool>>) {
    let (a, b) = LoopbackTransport::pair(2, 0);
    let down = Rc::new(Cell::new(false));
    let link = |wire| Link {
        wire,
        down: down.clone(),
    };
    let a = RollbackSession::new(world(), link(a), 0, 1, 60, DT);
    let b = RollbackSession::new(world(), link(b), 1, 0, 60, DT);
    (a, b, down)
}

/// One frame of a peer that plays to `END` and then only listens.
fn frame(s: &mut Session, player: u32) {
    if s.tick < END {
        let i = input(player, s.tick);
        s.try_advance(i, &apply, LEAD);
    } else {
        s.poll_remote();
    }
}

/// The same match with no network.
fn alone() -> u64 {
    let mut w = world();
    for t in 0..END {
        w.refresh_queries();
        apply(&mut w, 0, &input(0, t));
        apply(&mut w, 1, &input(1, t));
        w.step(DT).unwrap();
        w.refresh_queries();
    }
    w.state_hash()
}

/// A fifth of a second, and two whole seconds, of nothing arriving either way: the match goes on
/// from where it stood and ends as it would have without.
#[test]
fn a_match_goes_on_after_the_link_was_down() {
    let truth = alone();
    for outage in [12, 120] {
        let (mut a, mut b, down) = pair();
        for f in 0..END + 300 {
            down.set((100..100 + outage).contains(&f));
            frame(&mut a, 0);
            frame(&mut b, 1);
        }
        assert_eq!(a.handshake(), Handshake::Agreed);
        assert_eq!(
            (a.tick, b.tick),
            (END, END),
            "down for {outage}: held for good"
        );
        assert_eq!(
            (a.state_hash(), b.state_hash()),
            (truth, truth),
            "down for {outage}: parted"
        );
    }
}

/// Packets overtaking each other: every pair of them the wrong way round.
#[test]
fn a_match_survives_packets_out_of_order() {
    struct Swapped(LoopbackTransport, Vec<NetworkPacket>);
    impl Transport for Swapped {
        fn send(&mut self, packet: &NetworkPacket) {
            self.1.push(packet.clone());
            if self.1.len() == 7 {
                for p in self.1.drain(..).rev() {
                    self.0.send(&p);
                }
            }
        }
        fn poll(&mut self) -> Vec<NetworkPacket> {
            self.0.poll()
        }
    }
    let (a, b) = LoopbackTransport::pair(2, 0);
    let mut peers = [(a, 0), (b, 1)].map(|(wire, me)| {
        RollbackSession::new(world(), Swapped(wire, Vec::new()), me, 1 - me, 60, DT)
    });
    for _ in 0..END + 300 {
        for (p, s) in peers.iter_mut().enumerate() {
            if s.tick < END {
                let i = input(p as u32, s.tick);
                s.try_advance(i, &apply, LEAD);
            } else {
                s.poll_remote();
            }
        }
    }
    let truth = alone();
    assert_eq!(
        peers.each_ref().map(|s| (s.tick, s.state_hash())),
        [(END, truth); 2]
    );
}

/// Two peers that simulate otherwise — here in one's rule — are told so, both of them,
/// and at most one comparison late. Two that agree are not.
#[test]
fn peers_that_part_are_told() {
    for parts in [false, true] {
        let (mut a, mut b, _) = pair();
        // The last bit of one number, once.
        let other = move |w: &mut PhysicsWorld, player: u32, i: &PlayerInput| {
            apply(w, player, i);
            if parts && player == 1 && i.tick == 100 {
                let x = &mut w.velocities[2].linear.x;
                *x = f32::from_bits(x.to_bits() ^ 1);
            }
        };
        for _ in 0..200 {
            frame(&mut a, 0);
            b.try_advance(input(1, b.tick), &other, LEAD);
        }
        let ticks = [&a, &b].map(|s| s.desync().map(|d| d.tick));
        let want = parts.then_some(120);
        assert_eq!(ticks, [want, want]);
    }
}

/// The game's own state is compared when the session is told how.
#[test]
fn a_score_that_differs_is_a_desync() {
    let (a, b) = LoopbackTransport::pair(2, 0);
    let mut peers = [(a, 0u32), (b, 1)].map(|(wire, me)| {
        let mut s = RollbackSession::with_state(world(), 0u64, wire, me, 1 - me, 60, DT);
        s.hash_state_with(|score| *score);
        s
    });
    for _ in 0..90 {
        for (p, s) in peers.iter_mut().enumerate() {
            let i = input(p as u32, s.tick);
            s.try_advance_with(
                i,
                &|w, _, who, i| apply(w, who, i),
                &|_, score| *score += p as u64,
                LEAD,
            );
        }
    }
    assert!(peers
        .iter()
        .all(|s| s.desync().is_some_and(|d| d.tick == 30)));
}

/// A peer that leaves says so; one that is started again is another; one that is merely unheard
/// is counted, and holds the match without ending it.
#[test]
fn a_peer_that_goes_is_noticed() {
    let (mut a, mut b, down) = pair();
    let play = |a: &mut Session, b: &mut Session, frames| {
        for _ in 0..frames {
            frame(a, 0);
            frame(b, 1);
        }
    };
    play(&mut a, &mut b, 60);
    assert!(a.silence() < 5 && !a.peer_left());
    down.set(true);
    play(&mut a, &mut b, 90);
    assert!(a.silence() > 80, "{}", a.silence());
    let held = a.tick;
    down.set(false);
    play(&mut a, &mut b, 30);
    assert!(a.silence() < 5 && !a.peer_left() && a.tick > held);
    b.leave();
    for _ in 0..4 {
        frame(&mut a, 0);
    }
    let held = a.tick;
    assert!(a.peer_left());
    frame(&mut a, 0);
    assert_eq!(a.tick, held, "it plays on alone");

    /// A place at the table: who sits down there is another session over the same wire.
    #[derive(Clone)]
    struct Seat(Rc<std::cell::RefCell<LoopbackTransport>>);
    impl Transport for Seat {
        fn send(&mut self, packet: &NetworkPacket) {
            self.0.borrow_mut().send(packet);
        }
        fn poll(&mut self) -> Vec<NetworkPacket> {
            self.0.borrow_mut().poll()
        }
    }
    let (a, b) = LoopbackTransport::pair(2, 0);
    let seat = Seat(Rc::new(std::cell::RefCell::new(b)));
    let mut a = RollbackSession::new(world(), a, 0, 1, 60, DT);
    for again in [false, true] {
        let mut b = RollbackSession::new(world(), seat.clone(), 1, 0, 60, DT);
        for _ in 0..60 {
            let (i, j) = (input(0, a.tick), input(1, b.tick));
            a.try_advance(i, &apply, LEAD);
            b.try_advance(j, &apply, LEAD);
        }
        assert_eq!(a.peer_left(), again);
    }
}
