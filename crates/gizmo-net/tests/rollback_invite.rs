//! Two rollback peers who meet by an invite, over real sockets.
#![cfg(all(feature = "rollback", feature = "client-server"))]

use gizmo_math::Vec3;
use gizmo_net::client_server::invite::{HostingOptions, Invite, Reach};
use gizmo_net::client_server::relay::{Relay, RelayLimits};
use gizmo_net::rollback::{
    Handshake, InvitedTransport, NetworkPacket, PlayerInput, RollbackSession, Transport,
};
use gizmo_physics_core::{BodyHandle, Collider, Transform};
use gizmo_physics_rigid::{PhysicsWorld, RigidBody, Velocity};
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

const DT: f32 = 1.0 / 60.0;
const END: u64 = 300;

fn a_moment() {
    std::thread::sleep(Duration::from_millis(3));
}

fn at_home() -> HostingOptions {
    HostingOptions::default().with_ask_router(false)
}

/// Waits for the host's invite.
fn invited(host: &mut InvitedTransport) -> Invite {
    let start = Instant::now();
    while host.invite().is_none() {
        assert!(start.elapsed().as_secs() < 20, "no invite");
        host.poll();
        a_moment();
    }
    host.invite().unwrap().clone()
}

fn world() -> PhysicsWorld {
    let mut w = PhysicsWorld::new();
    for id in 0..2u32 {
        let shape = Collider::box_collider(Vec3::splat(0.5));
        let mut body = RigidBody::new(1.0, false);
        body.update_inertia_from_collider(&shape);
        let at = Transform::new(Vec3::new(id as f32 * 3.0, 0.5, 0.0));
        let still = Velocity::default();
        w.add_body(BodyHandle::from_id(id), body, at, still, shape);
    }
    w
}

fn apply(w: &mut PhysicsWorld, player: u32, input: &PlayerInput) {
    let i = player as usize;
    w.rigid_bodies[i].wake_up();
    w.velocities[i].linear.x += f32::from(input.joystick_x) / 127.0;
}

fn frame(s: &mut RollbackSession<InvitedTransport>, player: u64) {
    if s.tick >= END {
        s.poll_remote();
        return;
    }
    let mut input = PlayerInput::empty(s.tick);
    if s.tick < END - 100 {
        input.joystick_x = (((s.tick / 3 * 7 + player * 5) % 11) as i8 - 5) * 20;
    }
    s.try_advance(input, &apply, 12);
}

/// **Neither can be reached, and they play one match**, though the relay's machine starts again in the
/// middle of it and remembers nobody.
#[test]
fn a_match_through_a_relay_that_restarts() {
    let mut relay = Relay::open("127.0.0.1:0", RelayLimits::default()).unwrap();
    let at = relay.address().unwrap().to_string();
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let same = at.clone();
    let thread = std::thread::spawn(move || {
        while stopped.try_recv().is_err() {
            relay.serve(Duration::from_millis(20)).unwrap();
        }
        drop(relay);
        let mut relay = Relay::open(&same, RelayLimits::default()).unwrap();
        while stopped.try_recv() != Err(TryRecvError::Disconnected) {
            relay.serve(Duration::from_millis(20)).unwrap();
        }
    });
    let mut host = InvitedTransport::host(0, at_home().with_relay(&at)).unwrap();
    assert_eq!((host.reach(), host.invite()), (Reach::Asking, None));
    let invite = invited(&mut host);
    assert_eq!(host.reach(), Reach::Internet);
    let far = invite.through_the_relay_only().expect("a relay");
    let friend = InvitedTransport::join(&far.to_string().parse().unwrap()).unwrap();

    let mut a = RollbackSession::new(world(), host, 0, 1, 60, DT);
    let mut b = RollbackSession::new(world(), friend, 1, 0, 60, DT);
    let start = Instant::now();
    let mut restarted = false;
    let mut after = 0;
    while after < 60 {
        assert!(
            start.elapsed().as_secs() < 40,
            "stands at {} and {}",
            a.tick,
            b.tick
        );
        frame(&mut a, 0);
        frame(&mut b, 1);
        if a.tick > 100 && !restarted {
            restarted = true;
            stop.send(()).unwrap();
        }
        after += u32::from(a.tick >= END && b.tick >= END);
        a_moment();
    }
    assert_eq!(a.handshake(), Handshake::Agreed);
    assert_eq!((a.desync(), b.desync()), (None, None));
    assert_eq!(a.state_hash(), b.state_hash());
    drop(stop);
    thread.join().unwrap();
}

fn packet(tick: u64) -> NetworkPacket {
    NetworkPacket::Input(PlayerInput::empty(tick))
}

fn ticks(packets: Vec<NetworkPacket>) -> Vec<u64> {
    let tick = |p| match p {
        NetworkPacket::Input(i) => i.tick,
        other => panic!("{other:?}"),
    };
    packets.into_iter().map(tick).collect()
}

/// On one network the friend comes straight in, though the invite names a relay that is gone; and a
/// third the invite was passed on to does not get between the two.
#[test]
fn at_home_no_relay_is_needed_and_two_are_enough() {
    let mut host = InvitedTransport::host(0, at_home().with_relay("127.0.0.1:9")).unwrap();
    let invite = invited(&mut host);
    assert_eq!(host.reach(), Reach::Home);
    if invite.addresses().is_empty() {
        eprintln!("skipping: this machine is on no network");
        return;
    }
    let mut friend = InvitedTransport::join(&invite).unwrap();
    let mut third = InvitedTransport::join(&invite).unwrap();
    let (mut at_host, mut at_friend, mut at_third) = (Vec::new(), Vec::new(), Vec::new());
    for step in 0..60 {
        friend.send(&packet(step));
        a_moment();
        at_host.extend(ticks(host.poll()));
        if step > 5 {
            third.send(&packet(1000 + step));
        }
        host.send(&packet(500 + step));
        a_moment();
        at_friend.extend(ticks(friend.poll()));
        at_third.extend(ticks(third.poll()));
    }
    assert!(host.has_met() && friend.has_met() && !third.has_met());
    assert!(at_host.len() > 50 && at_friend.len() > 50);
    assert!(at_host.iter().all(|t| *t < 500), "the third was heard");
    assert!(at_third.is_empty());
}

/// Two hosts of one port: the second is told, and no router is sent to the first one's game.
#[test]
fn a_port_that_is_taken_is_said() {
    let taken = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    assert!(InvitedTransport::host(port, at_home()).is_err());
}

/// The one who invited comes back with the invite the friend already has: straight, and through a
/// relay, where the room is theirs by the invite and nobody else's.
#[test]
fn the_host_comes_back_by_the_same_invite() {
    let mut relay = Relay::open("127.0.0.1:0", RelayLimits::default()).unwrap();
    let at = relay.address().unwrap().to_string();
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let thread = std::thread::spawn(move || {
        while stopped.try_recv() != Err(TryRecvError::Disconnected) {
            relay.serve(Duration::from_millis(20)).unwrap();
        }
    });
    let options = at_home().with_relay(&at);
    let mut host = InvitedTransport::host(0, options.clone()).unwrap();
    let invite = invited(&mut host);
    if invite.addresses().len() < 2 {
        eprintln!("skipping: this machine is on no network");
        return;
    }
    let far = invite.through_the_relay_only().expect("a relay");
    let make = |wire, me: u32| {
        let mut s = RollbackSession::new(world(), wire, me, 1 - me, 60, DT);
        s.allow_rejoin();
        s
    };
    for way in [&invite, &far] {
        let friend = InvitedTransport::join(&way.to_string().parse().unwrap()).unwrap();
        let mut a = Some(make(host, 0));
        let mut b = make(friend, 1);
        let start = Instant::now();
        let mut closed = false;
        let mut after = 0;
        while after < 60 {
            assert!(
                start.elapsed().as_secs() < 40,
                "stands at {:?} and {}",
                a.map(|a| a.tick),
                b.tick
            );
            if !closed && a.as_ref().is_some_and(|a| a.tick > 150) {
                closed = true;
                a = None;
                let again = InvitedTransport::host_again(&invite, options.clone()).unwrap();
                a.replace(make(again, 0));
            }
            let a = a.as_mut().unwrap();
            frame(a, 0);
            frame(&mut b, 1);
            after += u32::from(a.tick >= END && b.tick >= END);
            a_moment();
        }
        let a = a.unwrap();
        assert_eq!((a.desync(), b.desync()), (None, None));
        assert_eq!(a.state_hash(), b.state_hash());
        drop((a, b));
        host = InvitedTransport::host_again(&invite, options.clone()).unwrap();
        assert_eq!(invited(&mut host).code(), invite.code());
    }
    drop(host);
    drop(stop);
    thread.join().unwrap();
}
