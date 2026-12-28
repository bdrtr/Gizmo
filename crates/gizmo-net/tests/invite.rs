//! A friend invited to a session, over real sockets: by the way there is.

#![cfg(feature = "client-server")]

use gizmo_net::client_server::invite::{Hosting, HostingOptions, Invite, Reach};
use gizmo_net::client_server::protocol::{ServerChannel, ServerMessage};
use gizmo_net::client_server::relay::{Relay, RelayLimits};
use gizmo_net::client_server::session::Rejoin;
use std::time::Duration;

const DT: f64 = 1.0 / 20.0;

fn a_moment() {
    std::thread::sleep(Duration::from_millis(3));
}

/// `text` with only the relay's way left in it: a friend in another home.
fn from_far(invite: &Invite) -> Invite {
    let far = invite.to_string();
    let far: Invite = far.parse().unwrap();
    far.through_the_relay_only().expect("a relay")
}

/// **Neither can be reached, and they play**: the friend comes in through the relay, what is said arrives,
/// and when the relay's machine starts again the friend is back by themselves.
#[test]
fn two_meet_at_a_relay_and_again_after_it_restarts() {
    let mut relay = Relay::open("127.0.0.1:0", RelayLimits::default()).unwrap();
    let at = relay.address().unwrap().to_string();
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let same = at.clone();
    let thread = std::thread::spawn(move || {
        while stopped.try_recv().is_err() {
            relay.serve(Duration::from_millis(20)).unwrap();
        }
        // Another process, which remembers nothing.
        drop(relay);
        let mut relay = Relay::open(&same, RelayLimits::default()).unwrap();
        while stopped.try_recv() != Err(std::sync::mpsc::TryRecvError::Disconnected) {
            relay.serve(Duration::from_millis(20)).unwrap();
        }
    });
    let options = HostingOptions::default()
        .with_ask_router(false)
        .with_relay(&at);
    let mut hosting = Hosting::open(0, options).unwrap();
    assert_eq!((hosting.reach(), hosting.invite()), (Reach::Asking, None));
    for _ in 0..100 {
        hosting.update(DT);
        a_moment();
    }
    assert_eq!(hosting.reach(), Reach::Internet);
    let invite = from_far(hosting.invite().expect("an invite"));
    let mut friend = Rejoin::invited(&invite, 42, 60.0).unwrap();
    let mut heard = 0;
    let mut run = |friend: &mut Rejoin, hosting: &mut Hosting, steps: usize| {
        for step in 0..steps {
            hosting.update(DT);
            if step % 5 == 0 {
                let word = ServerMessage::PlayerConnected { client_id: 42 };
                let _ = hosting.server.send(42, ServerChannel::Reliable, &word);
            }
            hosting.send_packets();
            friend.update(DT);
            heard += friend.client.receive().len();
            friend.client.send_packets();
            a_moment();
        }
        std::mem::take(&mut heard)
    };
    let said = run(&mut friend, &mut hosting, 200);
    assert!(friend.client.is_connected(), "not in through the relay");
    assert_eq!(hosting.server.clients(), [42]);
    assert!(said > 20, "only {said} arrived");

    stop.send(()).unwrap();
    run(&mut friend, &mut hosting, 500);
    assert!(friend.client.is_connected(), "not back");
    assert_eq!(friend.connections(), 2);
    assert!(run(&mut friend, &mut hosting, 40) > 3);
    drop(stop);
    thread.join().unwrap();
}

/// On one network the friend comes straight in, though the invite names a relay that is gone.
#[test]
fn at_home_no_relay_is_needed() {
    let options = HostingOptions::default()
        .with_ask_router(false)
        .with_relay("127.0.0.1:9");
    let mut hosting = Hosting::open(0, options).unwrap();
    for _ in 0..140 {
        hosting.update(DT);
        a_moment();
    }
    assert_eq!(hosting.reach(), Reach::Home);
    let invite = hosting.invite().expect("an invite").clone();
    if invite.addresses().is_empty() {
        eprintln!("skipping: this machine is on no network");
        return;
    }
    let mut friend = Rejoin::invited(&invite, 7, 60.0).unwrap();
    for _ in 0..100 {
        hosting.update(DT);
        hosting.send_packets();
        friend.update(DT);
        friend.client.send_packets();
        a_moment();
    }
    assert!(friend.client.is_connected());
    assert_eq!(hosting.server.clients(), [7]);
}
