//! [`ConditionedLink`]: a bad network between real sockets on 127.0.0.1.
//!
//! The first three tests put the link between two bare UDP sockets and count what crosses and
//! when; the last two put it between a `NetworkClient` and a `NetworkServer` and check that the
//! real netcode lives with it — a round trip takes the latency twice, a cut link times both ends
//! out, and a client can come back when the link does.
//!
//! Time here is the link's own (`dt` handed to `update`), never the wall clock: a test that slept
//! through a latency would measure its neighbours in the test pool.

#![cfg(feature = "client-server")]

use gizmo_net::client_server::client::NetworkClient;
use gizmo_net::client_server::clock::ServerClock;
use gizmo_net::client_server::crowd::{crowd_updates, CrowdMember, CrowdView};
use gizmo_net::client_server::interpolation::SnapshotInterpolator;
use gizmo_net::client_server::link::{ConditionedLink, NetworkConditions};
use gizmo_net::client_server::protocol::{
    ClientMessage, PlayerInput, ServerChannel, ServerMessage, TransformData,
};
use gizmo_net::client_server::server::NetworkServer;
use std::collections::HashMap;
use std::net::UdpSocket;

const DT: f64 = 1.0 / 60.0;

fn socket() -> UdpSocket {
    let s = UdpSocket::bind("127.0.0.1:0").expect("bind");
    s.set_nonblocking(true).expect("nonblocking");
    s
}

fn addr(s: &UdpSocket) -> String {
    s.local_addr().expect("addr").to_string()
}

/// Everything waiting on `s`, as (sender's port, first four bytes as a number).
fn drain(s: &UdpSocket) -> Vec<(u16, u32)> {
    let mut out = Vec::new();
    let mut buf = [0u8; 64];
    while let Ok((len, from)) = s.recv_from(&mut buf) {
        assert!(len >= 4, "a datagram came back shorter than it left");
        out.push((
            from.port(),
            u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]),
        ));
    }
    out
}

/// Steps the link until `done`, at most `frames` times. Loopback delivers within the sending
/// call on the systems this runs on; the short sleep is for the one where it does not.
fn pump(
    link: &mut ConditionedLink,
    frames: usize,
    mut done: impl FnMut(&ConditionedLink) -> bool,
) -> bool {
    for _ in 0..frames {
        link.update(DT);
        if done(link) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_micros(200));
    }
    false
}

#[test]
fn a_datagram_crosses_after_the_latency_and_not_before_and_the_answer_finds_its_way_back() {
    let server = socket();
    let client = socket();
    // Not a whole number of frames, so "due" never lands exactly on a step of the clock.
    let latency = 0.095;
    let conditions = NetworkConditions::new(latency, 0.0, 0.0);
    let mut link =
        ConditionedLink::new("127.0.0.1:0", &addr(&server), conditions, 1).expect("link");

    client
        .send_to(&7u32.to_le_bytes(), link.addr())
        .expect("send");
    let mut heard = Vec::new();
    assert!(
        pump(&mut link, 60, |_| {
            heard.extend(drain(&server));
            !heard.is_empty()
        }),
        "the first datagram never crossed"
    );
    // Start again with a clean measurement: a second datagram, timed from the step that takes it.
    assert_eq!(
        heard.len(),
        1,
        "the first datagram should have crossed in half a second"
    );
    client
        .send_to(&8u32.to_le_bytes(), link.addr())
        .expect("send");
    let sent_at = link.time();
    let mut taken_at = None;
    let mut arrived_at = None;
    for _ in 0..60 {
        link.update(DT);
        if taken_at.is_none() && link.stats().received == 2 {
            taken_at = Some(link.time());
        }
        heard = drain(&server);
        if !heard.is_empty() {
            arrived_at = Some(link.time());
            break;
        }
        std::thread::sleep(std::time::Duration::from_micros(200));
    }
    let (taken_at, arrived_at) = (taken_at.expect("taken in"), arrived_at.expect("arrived"));
    let crossing = arrived_at - taken_at;
    assert!(
        crossing >= f64::from(latency),
        "arrived {crossing:.4} s after it was taken in; the latency is {latency}"
    );
    assert!(
        crossing < f64::from(latency) + 1.5 * DT,
        "arrived {crossing:.4} s after it was taken in: more than a frame late"
    );
    assert!(taken_at > sent_at);
    assert_eq!(heard[0].1, 8);

    // The server saw the link's socket, not the client's, and its answer comes back through it.
    let seen_from = heard[0].0;
    assert_ne!(seen_from, client.local_addr().expect("addr").port());
    assert_ne!(
        seen_from,
        link.addr().port(),
        "each client has a socket of its own upstream"
    );
    server
        .send_to(&9u32.to_le_bytes(), ("127.0.0.1", seen_from))
        .expect("answer");
    let mut back = Vec::new();
    assert!(
        pump(&mut link, 60, |_| {
            back.extend(drain(&client));
            !back.is_empty()
        }),
        "the answer never reached the client"
    );
    assert_eq!(
        back,
        [(link.addr().port(), 9)],
        "the answer comes from the address the client knows"
    );
    assert_eq!(link.clients(), 1);
    assert_eq!(link.stats().delivered, 3);
}

/// Sends `count` numbered datagrams through a link and returns the numbers that arrived, in the
/// order they arrived.
fn survivors(conditions: NetworkConditions, seed: u64, count: u32) -> Vec<u32> {
    let server = socket();
    let client = socket();
    let mut link =
        ConditionedLink::new("127.0.0.1:0", &addr(&server), conditions, seed).expect("link");
    let mut got = Vec::new();
    // In small batches: a socket's buffer holds a few hundred datagrams, and what overflows it
    // is lost by the system, not by the link.
    for batch in 0..count / 20 {
        for n in 0..20 {
            client
                .send_to(&(batch * 20 + n).to_le_bytes(), link.addr())
                .expect("send");
        }
        let taken = u64::from((batch + 1) * 20);
        assert!(
            pump(&mut link, 200, |link| link.stats().received == taken),
            "the link did not take the batch in"
        );
        got.extend(drain(&server).into_iter().map(|(_, n)| n));
    }
    // Let what is still on its way arrive.
    for _ in 0..120 {
        link.update(DT);
        got.extend(drain(&server).into_iter().map(|(_, n)| n));
    }
    assert_eq!(link.in_flight(), 0);
    got
}

#[test]
fn loss_takes_its_share_and_a_seed_takes_the_same_ones() {
    let lossy = NetworkConditions::new(0.0, 0.0, 0.25);
    let first = survivors(lossy, 42, 2000);
    let lost = 2000 - first.len();
    assert!(
        (400..=600).contains(&lost),
        "{lost} of 2000 lost at 25 %: the share is off"
    );
    // With no jitter nothing overtakes anything.
    assert!(
        first.windows(2).all(|w| w[0] < w[1]),
        "arrived out of order with no jitter"
    );
    assert_eq!(
        first,
        survivors(lossy, 42, 2000),
        "the same seed lost different datagrams"
    );
    assert_ne!(
        first,
        survivors(lossy, 43, 2000),
        "another seed lost the very same datagrams"
    );

    let none = survivors(NetworkConditions::default(), 42, 200);
    assert_eq!(
        none,
        (0..200).collect::<Vec<_>>(),
        "a link with no conditions lost or reordered"
    );
    assert!(
        survivors(NetworkConditions::new(0.0, 0.0, 1.0), 42, 200).is_empty(),
        "something crossed a cut link"
    );
}

#[test]
fn jitter_reorders_and_a_duplicate_arrives_twice() {
    // Twenty datagrams taken in at one instant, each delayed 20–80 ms: they arrive shuffled.
    let jittery = NetworkConditions::new(0.050, 0.030, 0.0);
    let shuffled = survivors(jittery, 7, 400);
    assert_eq!(shuffled.len(), 400, "jitter lost a datagram");
    assert!(
        shuffled.windows(2).any(|w| w[0] > w[1]),
        "nothing overtook anything with 30 ms of jitter"
    );
    let mut sorted = shuffled.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, (0..400).collect::<Vec<_>>());

    let doubled = survivors(
        NetworkConditions {
            duplicate: 1.0,
            ..Default::default()
        },
        7,
        100,
    );
    assert_eq!(doubled.len(), 200);
    assert!((0..100).all(|n| doubled.iter().filter(|&&m| m == n).count() == 2));
}

/// Counts what is logged at WARN or above while it is the thread's subscriber.
#[derive(Clone, Default)]
struct Warnings(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl Warnings {
    fn count(&self) -> usize {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl tracing::Subscriber for Warnings {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        if *event.metadata().level() <= tracing::Level::WARN {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// One frame of a client, the link and a server, in the order a game runs them.
fn frame(client: &mut NetworkClient, link: &mut ConditionedLink, server: &mut NetworkServer) {
    client.update(DT);
    client.send_packets();
    link.update(DT);
    server.update(DT);
    server.send_packets();
    link.update(0.0);
}

fn free_port() -> u16 {
    socket().local_addr().expect("addr").port()
}

#[test]
fn a_client_plays_through_the_link_and_a_round_trip_takes_the_latency_twice() {
    let server_addr = format!("127.0.0.1:{}", free_port());
    let mut server = NetworkServer::new(&server_addr).expect("server");
    let latency = 0.060;
    let mut link = ConditionedLink::new(
        "127.0.0.1:0",
        &server_addr,
        NetworkConditions::new(latency, 0.0, 0.0),
        3,
    )
    .expect("link");
    let mut client = NetworkClient::new(&link.addr().to_string(), 7).expect("client");
    let mut frames = 0;
    while !(client.is_connected() && server.clients() == vec![7]) {
        frame(&mut client, &mut link, &mut server);
        frames += 1;
        assert!(frames < 600, "the client never connected through the link");
        std::thread::sleep(std::time::Duration::from_micros(200));
    }
    // The handshake is two round trips; none of it can have been faster than the link.
    assert!(
        link.time() >= 4.0 * f64::from(latency),
        "connected after {:.3} s over a link {latency} s each way",
        link.time()
    );

    // An input out, the server's echo of its tick back: one round trip.
    let input = PlayerInput {
        tick: 41,
        move_x: 1.0,
        move_z: 0.0,
        jump: false,
        buttons: 0,
        look: [0.0; 2],
        dt: DT as f32,
    };
    client.send(&ClientMessage::Input(input)).expect("send");
    let asked_at = link.time();
    let mut answered_at = None;
    for _ in 0..600 {
        frame(&mut client, &mut link, &mut server);
        for message in server.receive(7) {
            if let ClientMessage::Input(i) = message {
                let ack = ServerMessage::InputAck {
                    last_processed_input: i.tick,
                };
                server
                    .send(7, ServerChannel::Unreliable, &ack)
                    .expect("ack");
            }
        }
        if client.receive().iter().any(|m| {
            matches!(
                m,
                ServerMessage::InputAck {
                    last_processed_input: 41
                }
            )
        }) {
            answered_at = Some(link.time());
            break;
        }
        std::thread::sleep(std::time::Duration::from_micros(200));
    }
    let round_trip = answered_at.expect("the acknowledgement never came back") - asked_at;
    assert!(
        round_trip >= 2.0 * f64::from(latency),
        "a round trip took {round_trip:.3} s over a link {latency} s each way"
    );
    assert!(
        round_trip < 2.0 * f64::from(latency) + 6.0 * DT,
        "a round trip took {round_trip:.3} s: frames are being lost somewhere"
    );
}

#[test]
fn a_cut_link_times_both_ends_out_and_a_client_joins_again_when_it_returns() {
    let server_addr = format!("127.0.0.1:{}", free_port());
    let mut server = NetworkServer::new(&server_addr).expect("server");
    let good = NetworkConditions::new(0.020, 0.0, 0.0);
    let mut link = ConditionedLink::new("127.0.0.1:0", &server_addr, good, 5).expect("link");
    let mut client = NetworkClient::new(&link.addr().to_string(), 7).expect("client");
    let mut frames = 0;
    while !(client.is_connected() && server.clients() == vec![7]) {
        frame(&mut client, &mut link, &mut server);
        frames += 1;
        assert!(frames < 600, "the client never connected");
        std::thread::sleep(std::time::Duration::from_micros(200));
    }

    // The cable is cut. Nothing has to arrive, so nothing has to be waited for: twenty seconds
    // of link time, in as long as the loop takes.
    link.set_conditions(NetworkConditions::new(0.0, 0.0, 1.0));
    let cut_at = link.time();
    let (mut client_gave_up, mut server_gave_up) = (None, None);
    assert!(client.silence() < 0.5 && !client.is_disconnected());
    // A connection timing out is not a fault, and a game goes on driving the client it has:
    // neither is worth a warning, let alone one a frame.
    let warnings = Warnings::default();
    let listening = tracing::subscriber::set_default(warnings.clone());
    for _ in 0..30 * 60 {
        frame(&mut client, &mut link, &mut server);
        if client_gave_up.is_none() && !client.is_connected() {
            client_gave_up = Some(link.time() - cut_at);
            assert!(
                client.is_disconnected(),
                "not connected, and not over either"
            );
        }
        // Long before it gives up, the client can tell the server has gone quiet. (What was
        // already on its way when the link was cut still arrives: a few frames.)
        let since_cut = link.time() - cut_at;
        if client_gave_up.is_none() && since_cut > 1.0 {
            assert!(
                (client.silence() - since_cut).abs() < 0.2,
                "{since_cut:.2} s after the cut the client says it last heard {:.2} s ago",
                client.silence()
            );
        }
        if server_gave_up.is_none() && server.clients().is_empty() {
            server_gave_up = Some(link.time() - cut_at);
        }
    }
    drop(listening);
    assert_eq!(
        warnings.count(),
        0,
        "warnings while a connection timed out and was driven for fifteen seconds more"
    );
    let (client_gave_up, server_gave_up) = (
        client_gave_up.expect("the client still thinks it is connected, 20 s after the cut"),
        server_gave_up.expect("the server still lists the client, 20 s after the cut"),
    );
    // Not at once (a lost datagram is not a lost connection), and not never.
    for (who, after) in [("client", client_gave_up), ("server", server_gave_up)] {
        assert!(
            (5.0..=18.0).contains(&after),
            "the {who} gave the connection up {after:.1} s after the cut"
        );
    }

    // The cable is back. The old client is finished; a new one, same player, gets in.
    link.set_conditions(good);
    assert!(!client.is_connected());
    let mut again = NetworkClient::new(&link.addr().to_string(), 7).expect("client");
    let mut frames = 0;
    while !(again.is_connected() && server.clients() == vec![7]) {
        frame(&mut again, &mut link, &mut server);
        frames += 1;
        assert!(
            frames < 600,
            "the client could not join again after the link returned"
        );
        std::thread::sleep(std::time::Duration::from_micros(200));
    }
}

/// A client and a server joined through a link of `conditions`.
fn joined(conditions: NetworkConditions) -> (NetworkClient, ConditionedLink, NetworkServer) {
    let to = format!("127.0.0.1:{}", free_port());
    let mut server = NetworkServer::new(&to).expect("server");
    let mut link = ConditionedLink::new("127.0.0.1:0", &to, conditions, 3).expect("link");
    let mut client = NetworkClient::new(&link.addr().to_string(), 7).expect("client");
    for _ in 0..2000 {
        frame(&mut client, &mut link, &mut server);
        if client.is_connected() && server.clients() == vec![7] {
            return (client, link, server);
        }
        std::thread::sleep(std::time::Duration::from_micros(200));
    }
    panic!("the client never connected through the link");
}

/// **What a client must not lose is not lost.** A hundred doors closed over a link that drops one
/// datagram in five: the server hears of all hundred, once each and in order, and its word on each comes
/// back the same way. Sent as inputs are, some never arrive.
#[test]
fn a_hundred_doors_closed_over_a_bad_link_are_closed_on_both_ends() {
    let (mut client, mut link, mut server) = joined(NetworkConditions::new(0.100, 0.015, 0.20));
    let (mut told, mut careless, mut echoed) = (Vec::new(), Vec::new(), Vec::new());
    for n in 0..1500u32 {
        if n % 5 == 0 && n / 5 < 100 {
            let door = (n / 5) as u8;
            let closed = ClientMessage::Custom(vec![1, door]);
            client.send_reliable(&closed).expect("send");
            let closed = ClientMessage::Custom(vec![2, door]);
            client.send(&closed).expect("send");
        }
        frame(&mut client, &mut link, &mut server);
        for message in server.receive(7) {
            match message {
                ClientMessage::Custom(bytes) if bytes[0] == 1 => {
                    told.push(bytes[1]);
                    let answer = ServerMessage::Custom(bytes);
                    (server.send(7, ServerChannel::Reliable, &answer)).expect("send");
                }
                ClientMessage::Custom(bytes) => careless.push(bytes[1]),
                other => panic!("{other:?}"),
            }
        }
        for message in client.receive() {
            if let ServerMessage::Custom(bytes) = message {
                echoed.push(bytes[1]);
            }
        }
        if echoed.len() == 100 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_micros(200));
    }
    let all: Vec<u8> = (0..100).collect();
    assert_eq!(told, all, "what the server heard");
    assert_eq!(echoed, all, "what came back");
    assert!(careless.len() < 95, "the link lost next to nothing");
}

/// The guest `id` of a ship at `time`: 240 of them each going round a circle of its own, most at a walk
/// and one in ten at a run.
fn guest(id: u16, time: f64) -> CrowdMember {
    let pace = if id.is_multiple_of(10) { 3.5 } else { 1.4 };
    let radius = 4.0;
    let turn = (time * pace / radius + f64::from(id)) as f32;
    let radius = radius as f32;
    CrowdMember {
        id,
        position: [
            f32::from(id % 20) * 12.0 + radius * turn.cos(),
            f32::from(id / 120) * 3.0,
            f32::from(id / 20) * 12.0 + radius * turn.sin(),
        ],
        yaw: turn,
        state: 0,
    }
}

/// **A crowd is seen where it is, and a lost datagram does not stop it.** 240 guests over 100 ± 15 ms with
/// one datagram in twenty lost, sent twenty times a second: nobody is drawn a metre from where the server
/// has them at that moment. Sent as one `WorldStateUpdate`, at over three times the bytes, the whole crowd stands
/// still together whenever two updates in a row are lost; as `crowd` sends it, only a part ever does.
#[test]
fn a_crowd_over_a_bad_link_is_seen_where_it_is() {
    const GUESTS: u16 = 240;
    let (mut client, mut link, mut server) = joined(NetworkConditions::new(0.100, 0.015, 0.05));
    let mut clock = ServerClock::new();
    let mut view = CrowdView::new(120.0);
    let mut one_map: HashMap<u64, SnapshotInterpolator> = HashMap::new();
    // How many stood still in a frame, of those that were to be moving: the new way and the old.
    let (mut stuck, mut stuck_map) = (Vec::new(), Vec::new());
    let mut before: HashMap<u16, [[f32; 3]; 2]> = HashMap::new();
    let (mut small, mut large) = (0, 0);
    let mut worst = 0.0f32;
    for tick in 0..1200u32 {
        let time = f64::from(tick) * DT;
        if tick.is_multiple_of(3) {
            let crowd: Vec<CrowdMember> = (0..GUESTS).map(|id| guest(id, time)).collect();
            for message in crowd_updates(tick, &crowd) {
                small += message.encode().expect("encodes").len();
                (server.broadcast(ServerChannel::Unreliable, &message)).expect("send");
            }
            let players = (crowd.iter())
                .map(|m| {
                    let rotation = [0.0, (m.yaw * 0.5).sin(), 0.0, (m.yaw * 0.5).cos()];
                    let position = m.position;
                    (u64::from(m.id), TransformData { position, rotation })
                })
                .collect();
            let server_tick = tick;
            let message = ServerMessage::WorldStateUpdate {
                server_tick,
                players,
            };
            large += message.encode().expect("encodes").len();
            (server.broadcast(ServerChannel::Unreliable, &message)).expect("send");
        }
        frame(&mut client, &mut link, &mut server);
        for message in client.receive() {
            match message {
                ServerMessage::Crowd(update) => {
                    let of = f64::from(update.server_tick) * DT;
                    clock.observe(of, time);
                    view.receive(of, &update);
                }
                ServerMessage::WorldStateUpdate {
                    server_tick,
                    players,
                } => {
                    for (id, t) in players {
                        (one_map.entry(id))
                            .or_insert_with(|| SnapshotInterpolator::new(120.0))
                            .add_snapshot(f64::from(server_tick) * DT, t.position, t.rotation);
                    }
                }
                other => panic!("{other:?}"),
            }
        }
        std::thread::sleep(std::time::Duration::from_micros(200));
        // (Two seconds for the clock to settle and the buffers to fill.)
        let (Some(now), true) = (clock.now(time), tick > 120) else {
            continue;
        };
        let (mut still, mut still_map) = (0, 0);
        for id in 0..GUESTS {
            let seen = view.member(id, now).expect("heard of").position;
            let map = one_map[&u64::from(id)].get_interpolated_transform(now);
            let map = map.expect("heard of").0;
            let there = guest(id, time).position;
            let off = |a: [f32; 3], b: [f32; 3]| {
                (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
            };
            worst = worst.max(off(seen, there));
            if let Some([last, last_map]) = before.insert(id, [seen, map]) {
                still += u32::from(off(seen, last) < 1e-4);
                still_map += u32::from(off(map, last_map) < 1e-4);
            }
        }
        stuck.push(still);
        stuck_map.push(still_map);
    }
    let all = |stuck: &[u32]| stuck.iter().filter(|&&n| n == u32::from(GUESTS)).count();
    let share = |stuck: &[u32]| {
        f64::from(stuck.iter().sum::<u32>()) / (stuck.len() as f64 * f64::from(GUESTS)) * 100.0
    };
    let seen = format!(
        "off by {worst:.2} m at most; standing still {:.2}% of the time (one map {:.2}%), all at once in {} \
         frames (one map {}) of {}; {small} bytes against {large}",
        share(&stuck), share(&stuck_map), all(&stuck), all(&stuck_map), stuck.len()
    );
    println!("{seen}");
    assert!(worst < 1.0, "{seen}");
    assert!(share(&stuck) < 0.5 * share(&stuck_map), "{seen}");
    assert!(all(&stuck) < all(&stuck_map), "{seen}");
    assert!(small * 3 < large, "{seen}");
}
