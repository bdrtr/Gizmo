//! The client-server netcode over **real** sockets on 127.0.0.1: a client connects, sends an
//! input, the server reads it and broadcasts a world state, the client reads that — all through
//! the crate's own calls, no `renet` and no serializer in the test.
//!
//! No test or game had connected the two ends before 2026-11-04, and a game that wanted to had to
//! depend on `renet` and a serializer itself and agree on a byte format by hand.

#![cfg(feature = "client-server")]

use gizmo_net::client_server::client::NetworkClient;
use gizmo_net::client_server::protocol::{
    ClientMessage, PlayerInput, ServerChannel, ServerMessage, TransformData,
};
use gizmo_net::client_server::server::NetworkServer;
use std::collections::HashMap;

fn free_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Drives both ends until `done` says so, or about two seconds pass.
fn pump(
    server: &mut NetworkServer,
    client: &mut NetworkClient,
    mut done: impl FnMut(&mut NetworkServer, &mut NetworkClient) -> bool,
) -> bool {
    for _ in 0..600 {
        client.update(1.0 / 60.0);
        server.update(1.0 / 60.0);
        if done(server, client) {
            return true;
        }
        client.send_packets();
        server.send_packets();
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    false
}

#[test]
fn a_client_and_a_server_talk_over_loopback() {
    let port = free_port();
    let mut server = NetworkServer::new(&format!("127.0.0.1:{port}")).expect("server");
    let mut client = NetworkClient::new(&format!("127.0.0.1:{port}"), 7).expect("client");
    assert!(
        pump(&mut server, &mut client, |_, c| c.is_connected()),
        "the client never connected"
    );
    assert!(
        pump(&mut server, &mut client, |s, _| s.clients() == vec![7]),
        "the server does not list the client"
    );

    let input = PlayerInput {
        tick: 12,
        move_x: 0.5,
        move_z: -1.0,
        jump: true,
        buttons: 2,
        look: [0.0; 2],
        dt: 1.0 / 60.0,
    };
    client.send(&ClientMessage::Input(input)).unwrap();
    let mut got = Vec::new();
    assert!(
        pump(&mut server, &mut client, |s, _| {
            got.extend(s.receive(7));
            !got.is_empty()
        }),
        "the server never received the input"
    );
    assert!(
        matches!(got.as_slice(), [ClientMessage::Input(i)] if *i == input),
        "{got:?}"
    );

    let state = ServerMessage::WorldStateUpdate {
        server_tick: 12,
        players: HashMap::from([(
            7,
            TransformData {
                position: [1.0, 2.0, 3.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )]),
    };
    server.broadcast(ServerChannel::Unreliable, &state).unwrap();
    let mut heard = Vec::new();
    assert!(
        pump(&mut server, &mut client, |_, c| {
            heard.extend(c.receive());
            !heard.is_empty()
        }),
        "the client never received the state"
    );
    match heard.first() {
        Some(ServerMessage::WorldStateUpdate {
            server_tick: 12,
            players,
        }) => {
            assert_eq!(players.get(&7).map(|t| t.position), Some([1.0, 2.0, 3.0]));
        }
        other => panic!("{other:?}"),
    }
}

/// **A client that leaves frees its place at once.** Dropped, it tells the server; the server
/// stops listing it within a few frames. Left unsaid, the server would find out by not hearing
/// from it — fifteen seconds later, the netcode's timeout, which the second half measures on a
/// client that is merely never driven again.
#[test]
fn a_client_that_leaves_frees_its_place_at_once() {
    let port = free_port();
    let mut server = NetworkServer::new(&format!("127.0.0.1:{port}")).expect("server");
    let mut leaver = NetworkClient::new(&format!("127.0.0.1:{port}"), 7).expect("client");
    let mut silent = NetworkClient::new(&format!("127.0.0.1:{port}"), 8).expect("client");
    for _ in 0..600 {
        leaver.update(1.0 / 60.0);
        silent.update(1.0 / 60.0);
        server.update(1.0 / 60.0);
        leaver.send_packets();
        silent.send_packets();
        server.send_packets();
        if leaver.is_connected() && silent.is_connected() && server.clients().len() == 2 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(server.clients().len(), 2, "the two clients never connected");
    assert!(!leaver.is_disconnected() && leaver.silence() < 1.0);

    drop(leaver);
    // The other one says nothing and is never driven again: a process that was killed.
    std::mem::forget(silent);
    let mut seconds_until_only_the_silent_one = None;
    let mut seconds_until_empty = None;
    for frame in 0..20 * 60 {
        server.update(1.0 / 60.0);
        server.send_packets();
        let listed = server.clients();
        let now = f64::from(frame + 1) / 60.0;
        if seconds_until_only_the_silent_one.is_none() && listed == vec![8] {
            seconds_until_only_the_silent_one = Some(now);
            // Loopback has delivered the goodbye by now; from here on nothing has to arrive.
        } else if seconds_until_only_the_silent_one.is_none() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        if seconds_until_empty.is_none() && listed.is_empty() {
            seconds_until_empty = Some(now);
        }
    }
    let left = seconds_until_only_the_silent_one.expect("the client that left is still listed");
    assert!(
        left < 0.5,
        "the server listed the client that left for {left:.2} s"
    );
    let timed_out = seconds_until_empty.expect("the silent client is still listed after 20 s");
    assert!(
        (10.0..=18.0).contains(&timed_out),
        "the silent client was given up after {timed_out:.1} s"
    );
}

/// The codec round-trips, and refuses bytes that are not a message.
#[test]
fn the_messages_have_one_wire_format() {
    let m = ClientMessage::Input(PlayerInput {
        tick: 3,
        move_x: 0.25,
        move_z: 0.0,
        jump: false,
        buttons: 0,
        look: [0.0; 2],
        dt: 1.0 / 60.0,
    });
    let bytes = m.encode().unwrap();
    assert!(
        matches!(ClientMessage::decode(&bytes), Some(ClientMessage::Input(i)) if i.tick == 3 && i.move_x == 0.25)
    );
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(
        ClientMessage::decode(&trailing).is_none(),
        "bytes left over must not pass"
    );
    assert!(ServerMessage::decode(&[0xff, 0xff, 0xff, 0xff]).is_none());
}
