//! A bad network, on purpose: [`ConditionedLink`] stands between clients and a server and delays,
//! jitters, loses and duplicates the datagrams crossing it.
//!
//! A game's netcode is written on a desk, where a datagram arrives in the frame it was sent and
//! none is ever lost; it is played over links that take 80 ms each way and lose one in twenty.
//! Prediction, reconciliation and interpolation only do anything when the network is bad, so a
//! test on `127.0.0.1` measures them idle. The rollback half of this crate had its own lossy pair
//! (`rollback::LoopbackTransport`); this half had nothing, and a game on it could not test a
//! correction under loss, a remote player under jitter, or a connection that dropped (Tepiş,
//! 2026-12-22).
//!
//! The link is a UDP relay, so what it stands between is the real thing: real sockets, the real
//! netcode handshake, its keepalives and its timeouts. A client connects to [`ConditionedLink::addr`]
//! as if it were the server. Nothing on either end is told.
//!
//! ```no_run
//! use gizmo_net::client_server::client::NetworkClient;
//! use gizmo_net::client_server::link::{ConditionedLink, NetworkConditions};
//! use gizmo_net::client_server::server::NetworkServer;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mut server = NetworkServer::new("127.0.0.1:5000")?;
//! // 80 ms each way, give or take 15, one datagram in twenty lost.
//! let bad = NetworkConditions::new(0.080, 0.015, 0.05);
//! let mut link = ConditionedLink::new("127.0.0.1:0", "127.0.0.1:5000", bad, 1)?;
//! let mut client = NetworkClient::new(&link.addr().to_string(), 7)?;
//! loop {
//!     let dt = 1.0 / 60.0;
//!     client.update(dt);
//!     client.send_packets();
//!     link.update(dt);
//!     server.update(dt);
//!     server.send_packets();
//! }
//! # }
//! ```
//!
//! **Time is the caller's.** The link has no clock of its own and no thread: [`ConditionedLink::update`]
//! moves it on by the `dt` it is given, as the server's and the client's `update` do. A test that
//! steps all three with a fixed `dt` runs twenty seconds of a cut connection in milliseconds, and
//! the same seed loses the same datagrams.
//!
//! **It adds a frame.** A datagram waits in the socket until the next `update` takes it in, so one
//! pump a frame adds up to a frame each way on top of [`NetworkConditions::latency`]. A link with
//! [`NetworkConditions::default`] forwards what it takes in within the same `update`.

use super::error::NetError;
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};

/// Datagrams held at once; one past this is lost. A stalled destination must not grow the heap
/// without bound, and at 60 Hz this is minutes of traffic for a full server.
const MAX_IN_FLIGHT: usize = 16_384;
/// Client addresses the link relays for at once; one past this is ignored.
const MAX_ROUTES: usize = 256;
/// Seconds of link time with nothing either way after which a client's route is closed. Twice the
/// netcode timeout: both ends have given up by then.
const ROUTE_IDLE_SECS: f64 = 30.0;
/// Datagrams taken from one socket in one [`ConditionedLink::update`]; the rest wait for the next.
const MAX_PER_SOCKET: usize = 4_096;

/// What a link does to the datagrams crossing it, the same in both directions.
///
/// Times are in **seconds**, like every `dt` in this crate: 80 ms is `0.080`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct NetworkConditions {
    /// Seconds a datagram takes to cross, **one way**. A round trip is twice this, plus the
    /// frames the two ends take to answer.
    pub latency: f32,
    /// How much one datagram's crossing may differ from [`latency`](Self::latency), either way,
    /// in seconds: each takes `latency ± jitter`, uniformly, and never less than nothing.
    ///
    /// Datagrams are delayed one by one, so jitter larger than the gap between two of them makes
    /// the later one arrive first. That is the reordering a real network does.
    pub jitter: f32,
    /// The share of datagrams that never arrive, `0.0..=1.0`. `1.0` is a cut cable: nothing
    /// crosses, and after the netcode's timeout (15 s) both ends give the connection up.
    pub loss: f32,
    /// The share of datagrams that arrive twice, `0.0..=1.0`, each copy with its own delay.
    pub duplicate: f32,
}

impl NetworkConditions {
    /// `latency` and `jitter` in seconds, `loss` as a share (`0.05` is one in twenty); nothing
    /// duplicated.
    pub fn new(latency: f32, jitter: f32, loss: f32) -> Self {
        Self {
            latency,
            jitter,
            loss,
            duplicate: 0.0,
        }
    }

    /// The values the link works with: a negative or non-finite time is none, a share is kept
    /// within `0..=1`.
    fn sane(self) -> Self {
        let time = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
        let share = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        Self {
            latency: time(self.latency),
            jitter: time(self.jitter),
            loss: share(self.loss),
            duplicate: share(self.duplicate),
        }
    }
}

/// What a [`ConditionedLink`] has done since it was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LinkStats {
    /// Datagrams taken in, from either side.
    pub received: u64,
    /// Datagrams handed on to where they were going (a duplicate counts once more).
    pub delivered: u64,
    /// Datagrams lost: to [`NetworkConditions::loss`], to a full link, or to a client whose route
    /// had closed by the time they were due.
    pub dropped: u64,
    /// Datagrams sent on twice.
    pub duplicated: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Toward {
    Server,
    Client,
}

/// A datagram on its way.
#[derive(Debug)]
struct Flight {
    due: f64,
    /// Order of admission: two datagrams due at the same instant leave in the order they came.
    sequence: u64,
    toward: Toward,
    client: SocketAddr,
    bytes: Vec<u8>,
}

impl PartialEq for Flight {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Flight {}

impl PartialOrd for Flight {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Flight {
    /// Earliest first out of a max-heap: the comparison is reversed.
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .due
            .total_cmp(&self.due)
            .then_with(|| other.sequence.cmp(&self.sequence))
    }
}

/// One client the link relays for: the socket the server knows it by.
#[derive(Debug)]
struct Route {
    client: SocketAddr,
    /// Connected to the server; the server answers this address, and only the server is heard.
    upstream: UdpSocket,
    last_used: f64,
}

/// A UDP relay in front of a server that treats what crosses it as [`NetworkConditions`] say.
/// See the [module](self) for why and how.
///
/// Clients connect to [`addr`](Self::addr). Each is given a socket of its own toward the server,
/// so the server sees as many peers as there are clients and its answers find their way back.
/// The relay reads no datagram and knows nothing of renet or netcode: it works as well in front
/// of anything else that speaks UDP, the rollback transport included.
///
/// Not a security boundary and not for production traffic: it is a development tool, single
/// threaded, driven by the caller.
#[derive(Debug)]
pub struct ConditionedLink {
    /// Where clients send.
    front: UdpSocket,
    addr: SocketAddr,
    server: SocketAddr,
    /// In order of first appearance, so the sockets are read in the same order every run.
    routes: Vec<Route>,
    in_flight: BinaryHeap<Flight>,
    conditions: NetworkConditions,
    clock: f64,
    rng: u64,
    sequence: u64,
    stats: LinkStats,
    buf: Box<[u8]>,
}

impl ConditionedLink {
    /// Opens a link listening on `listen_addr` in front of the server at `server_addr`.
    ///
    /// `"127.0.0.1:0"` listens on a port the system picks — read it from [`addr`](Self::addr);
    /// a fixed address (`"0.0.0.0:5017"`) lets another machine play through the link. `seed`
    /// decides which datagrams are lost and how each is delayed: the same seed and the same
    /// traffic give the same run.
    ///
    /// The server does not have to be up yet, or stay up: what is sent to a server that is not
    /// there is lost, as on a real network.
    pub fn new(
        listen_addr: &str,
        server_addr: &str,
        conditions: NetworkConditions,
        seed: u64,
    ) -> Result<Self, NetError> {
        let server: SocketAddr = server_addr.parse()?;
        let listen: SocketAddr = listen_addr.parse()?;
        let front = UdpSocket::bind(listen)?;
        front.set_nonblocking(true)?;
        let addr = front.local_addr()?;
        tracing::info!(listen = %addr, server = %server, ?conditions, "koşullu bağlantı açıldı");
        Ok(Self {
            front,
            addr,
            server,
            routes: Vec::new(),
            in_flight: BinaryHeap::new(),
            conditions,
            clock: 0.0,
            rng: seed,
            sequence: 0,
            stats: LinkStats::default(),
            // The largest UDP payload.
            buf: vec![0u8; 65_535].into_boxed_slice(),
        })
    }

    /// The address clients connect to in place of the server's.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The conditions in force.
    pub fn conditions(&self) -> NetworkConditions {
        self.conditions
    }

    /// Changes the conditions for the datagrams taken in from now on. What is already on its way
    /// arrives when it was going to.
    pub fn set_conditions(&mut self, conditions: NetworkConditions) {
        self.conditions = conditions;
    }

    /// What the link has done so far.
    pub fn stats(&self) -> LinkStats {
        self.stats
    }

    /// Datagrams taken in and not yet due.
    pub fn in_flight(&self) -> usize {
        self.in_flight.len()
    }

    /// Clients the link is relaying for now.
    pub fn clients(&self) -> usize {
        self.routes.len()
    }

    /// Seconds of link time since it was opened: the sum of every `dt` given to
    /// [`update`](Self::update).
    pub fn time(&self) -> f64 {
        self.clock
    }

    /// Moves the link on by `dt_secs`: takes in what has arrived on either side, decides each
    /// datagram's fate, and hands on everything that is due. Call once a frame, between the
    /// client's `send_packets` and the server's `update` (or anywhere: the order only moves
    /// which frame a datagram is seen in).
    pub fn update(&mut self, dt_secs: f64) {
        if dt_secs.is_finite() && dt_secs > 0.0 {
            self.clock += dt_secs;
        }
        self.take_in_from_clients();
        self.take_in_from_server();
        self.hand_on_what_is_due();
        let now = self.clock;
        self.routes.retain(|r| now - r.last_used <= ROUTE_IDLE_SECS);
    }

    fn take_in_from_clients(&mut self) {
        for _ in 0..MAX_PER_SOCKET {
            let (len, from) = match self.front.recv_from(&mut self.buf) {
                Ok(got) => got,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                // An ICMP "port unreachable" for something sent earlier surfaces here on some
                // systems. It says a client went away, not that the socket is broken.
                Err(e) => {
                    tracing::debug!(error = %e, "koşullu bağlantı: istemci tarafında alım hatası");
                    break;
                }
            };
            let known = self.routes.iter().position(|r| r.client == from);
            let index = match known {
                Some(i) => i,
                None => match self.open_route(from) {
                    Some(i) => i,
                    None => continue,
                },
            };
            self.routes[index].last_used = self.clock;
            let bytes = self.buf[..len].to_vec();
            self.admit(Toward::Server, from, bytes);
        }
    }

    fn take_in_from_server(&mut self) {
        for index in 0..self.routes.len() {
            for _ in 0..MAX_PER_SOCKET {
                let len = match self.routes[index].upstream.recv(&mut self.buf) {
                    Ok(len) => len,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    // A server that is not there answers with "connection refused".
                    Err(e) => {
                        tracing::debug!(error = %e, "koşullu bağlantı: sunucu tarafında alım hatası");
                        break;
                    }
                };
                self.routes[index].last_used = self.clock;
                let client = self.routes[index].client;
                let bytes = self.buf[..len].to_vec();
                self.admit(Toward::Client, client, bytes);
            }
        }
    }

    /// A socket toward the server for a client seen for the first time.
    fn open_route(&mut self, client: SocketAddr) -> Option<usize> {
        if self.routes.len() >= MAX_ROUTES {
            tracing::warn!(%client, "koşullu bağlantı dolu; istemci yok sayıldı");
            return None;
        }
        let any: SocketAddr = if self.server.is_ipv4() {
            ([0, 0, 0, 0], 0).into()
        } else {
            ([0u16; 8], 0).into()
        };
        let opened = UdpSocket::bind(any).and_then(|socket| {
            socket.connect(self.server)?;
            socket.set_nonblocking(true)?;
            Ok(socket)
        });
        match opened {
            Ok(upstream) => {
                tracing::debug!(%client, "koşullu bağlantı: yeni istemci");
                self.routes.push(Route {
                    client,
                    upstream,
                    last_used: self.clock,
                });
                Some(self.routes.len() - 1)
            }
            Err(e) => {
                tracing::warn!(%client, error = %e, "koşullu bağlantı: sunucuya soket açılamadı");
                None
            }
        }
    }

    /// Decides a datagram's fate. Four numbers are drawn for every datagram whatever the
    /// conditions are, so the n-th datagram's draws depend on the seed and on n alone.
    fn admit(&mut self, toward: Toward, client: SocketAddr, bytes: Vec<u8>) {
        self.stats.received += 1;
        let c = self.conditions.sane();
        let (lost, twice, first, second) = (self.roll(), self.roll(), self.roll(), self.roll());
        if lost < f64::from(c.loss) {
            self.stats.dropped += 1;
            return;
        }
        let delay =
            |roll: f64| (f64::from(c.latency) + f64::from(c.jitter) * (2.0 * roll - 1.0)).max(0.0);
        let copy = (twice < f64::from(c.duplicate)).then(|| bytes.clone());
        self.launch(toward, client, bytes, delay(first));
        if let Some(copy) = copy {
            self.stats.duplicated += 1;
            self.launch(toward, client, copy, delay(second));
        }
    }

    fn launch(&mut self, toward: Toward, client: SocketAddr, bytes: Vec<u8>, delay: f64) {
        if self.in_flight.len() >= MAX_IN_FLIGHT {
            self.stats.dropped += 1;
            return;
        }
        self.sequence += 1;
        self.in_flight.push(Flight {
            due: self.clock + delay,
            sequence: self.sequence,
            toward,
            client,
            bytes,
        });
    }

    fn hand_on_what_is_due(&mut self) {
        while self
            .in_flight
            .peek()
            .is_some_and(|flight| flight.due <= self.clock)
        {
            let Some(flight) = self.in_flight.pop() else {
                break;
            };
            let sent = match flight.toward {
                Toward::Client => self.front.send_to(&flight.bytes, flight.client).map(drop),
                Toward::Server => match self.routes.iter().find(|r| r.client == flight.client) {
                    Some(route) => route.upstream.send(&flight.bytes).map(drop),
                    // The route closed while the datagram was on its way.
                    None => Err(ErrorKind::NotConnected.into()),
                },
            };
            match sent {
                Ok(()) => self.stats.delivered += 1,
                // Nobody there to take it: lost, as on a real network.
                Err(_) => self.stats.dropped += 1,
            }
        }
    }

    /// A number in `0.0..1.0` (splitmix64: small, seedable, and the same on every platform).
    fn roll(&mut self) -> f64 {
        self.rng = self.rng.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        // The top 53 bits: every value an f64 holds exactly below 1.
        (z >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_earliest_flight_leaves_first_and_ties_in_the_order_they_came() {
        let client: SocketAddr = ([127, 0, 0, 1], 9).into();
        let flight = |due: f64, sequence: u64| Flight {
            due,
            sequence,
            toward: Toward::Server,
            client,
            bytes: Vec::new(),
        };
        let mut heap = BinaryHeap::new();
        for (due, sequence) in [(0.3, 1), (0.1, 2), (0.2, 3), (0.1, 4), (0.1, 5)] {
            heap.push(flight(due, sequence));
        }
        let order: Vec<u64> = std::iter::from_fn(|| heap.pop().map(|f| f.sequence)).collect();
        assert_eq!(order, [2, 4, 5, 3, 1]);
    }

    #[test]
    fn conditions_that_make_no_sense_are_read_as_none() {
        let odd = NetworkConditions {
            latency: -1.0,
            jitter: f32::NAN,
            loss: 7.0,
            duplicate: f32::NEG_INFINITY,
        }
        .sane();
        assert_eq!(odd, NetworkConditions::new(0.0, 0.0, 1.0));
    }
}
