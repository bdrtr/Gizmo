//! A session for two over real sockets on 127.0.0.1: who gets in, and who comes back.

#![cfg(feature = "client-server")]

use gizmo_net::client_server::client::NetworkClient;
use gizmo_net::client_server::link::{ConditionedLink, NetworkConditions};
use gizmo_net::client_server::server::{NetworkServer, ServerOptions};
use gizmo_net::client_server::session::{JoinCode, Rejoin, SeatEvent, Seats};

fn free_port() -> u16 {
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.local_addr().unwrap().port()
}

/// The clocks run far faster than the wall's: the datagrams only need a moment to cross.
const DT: f64 = 1.0 / 20.0;

fn a_moment() {
    std::thread::sleep(std::time::Duration::from_millis(2));
}

fn session(code: &JoinCode) -> (NetworkServer, String) {
    let address = format!("127.0.0.1:{}", free_port());
    // It listens as a host does: on every address it has, none of them the one it is reached at.
    let listen = address.replace("127.0.0.1", "0.0.0.0");
    let options = ServerOptions::default()
        .with_max_clients(2)
        .with_code(code.clone());
    let server = NetworkServer::with_options(&listen, options).expect("a server");
    (server, address)
}

/// Only those with the code get in, and only two of them.
#[test]
fn a_code_lets_in_two_and_no_stranger() {
    let code = JoinCode::random();
    let (mut server, address) = session(&code);
    let mut clients = [
        NetworkClient::with_code(&address, 1, &JoinCode::random()).unwrap(),
        NetworkClient::new(&address, 2).unwrap(),
        NetworkClient::with_code(&address, 3, &code).unwrap(),
        NetworkClient::with_code(&address, 4, &code).unwrap(),
    ];
    let mut run = |clients: &mut [NetworkClient], steps: usize| {
        for _ in 0..steps {
            for c in clients.iter_mut() {
                c.update(DT);
                c.send_packets();
            }
            server.update(DT);
            server.send_packets();
            a_moment();
        }
        let mut ids = server.clients();
        ids.sort_unstable();
        ids
    };
    assert_eq!(run(&mut clients, 60), [3, 4]);
    assert!(clients[2].is_connected() && clients[3].is_connected());
    assert!(!clients[0].is_connected() && !clients[1].is_connected());
    let mut third = [NetworkClient::with_code(&address, 5, &code).unwrap()];
    assert!(!run(&mut third, 40).contains(&5), "a third got in");
}

/// The cable is cut for twelve seconds: both ends give the connection up, the seat is held, and the
/// player comes back to it as themselves. When the server closes the session, nobody tries again.
#[test]
fn a_lost_player_comes_back_to_their_seat() {
    let code = JoinCode::random();
    let (mut server, address) = session(&code);
    let mut link = ConditionedLink::new("127.0.0.1:0", &address, NetworkConditions::default(), 1)
        .expect("a link");
    let mut seats = Seats::new(2, 60.0);
    let through = link.addr().to_string();
    let mut player = Rejoin::new(&through, 7, Some(code), 60.0).expect("a client");
    let mut events = Vec::new();
    let mut lost = 0.0f64;
    let cut = 100..340;
    for step in 0..900 {
        let conditions =
            NetworkConditions::new(0.0, 0.0, if cut.contains(&step) { 1.0 } else { 0.0 });
        link.set_conditions(conditions);
        player.update(DT);
        player.client.send_packets();
        link.update(DT);
        server.update(DT);
        for event in seats.follow(&mut server, DT) {
            events.push((step, event));
        }
        server.send_packets();
        link.update(0.0);
        if player.is_lost() && step > cut.start {
            lost = lost.max(60.0 - player.seconds_left());
        }
        a_moment();
    }
    let told: Vec<SeatEvent> = events.iter().map(|(_, e)| *e).collect();
    let expected = [
        SeatEvent::Joined { id: 7, seat: 0 },
        SeatEvent::Lost { id: 7, seat: 0 },
        SeatEvent::Returned { id: 7, seat: 0 },
    ];
    assert_eq!(told, expected, "{events:?}");
    assert_eq!(player.connections(), 2);
    assert!(player.client.is_connected() && !player.is_lost());
    println!("away for {lost:.1} s, back at step {}", events[2].0);
    assert!(events[2].0 < cut.end + 240, "slow to come back: {events:?}");

    server.server.disconnect_all();
    for _ in 0..80 {
        server.update(DT);
        server.send_packets();
        link.update(DT);
        player.update(DT);
        a_moment();
    }
    assert!(player.is_over() && !player.is_lost());
    assert_eq!(
        player.connections(),
        2,
        "it went on after the session was closed"
    );
}
