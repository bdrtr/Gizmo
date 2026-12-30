//! A meeting place for two players neither of whom can be reached: a small program on a machine that
//! can, which hands each what the other sends.
//!
//! Many homes have no address of their own on the internet — the provider puts hundreds behind one —
//! and then no setting of the router lets a friend in. Both can still reach a third machine. That is
//! [`Relay`], and `gizmo-relay` is the program (`cargo install gizmo-net --features client-server`):
//! one UDP port on the smallest rented machine carries hundreds of sessions for two.
//!
//! It reads nothing: what passes is encrypted with the session's [`JoinCode`](super::session::JoinCode),
//! which it is never told. It knows a session by its [`Room`] number only, and the host's hold on a room
//! by a key the guests are not given.
//!
//! The host's half is in [`Hosting`](super::invite::Hosting), the guest's in
//! [`Rejoin::invited`](super::session::Rejoin::invited).

use super::error::NetError;
use renet_netcode::generate_random_bytes;
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

/// A session's number at a relay.
pub type Room = [u8; 5];

/// What the relay's own datagrams begin with. A netcode packet's first byte ends in its kind, 0 to 6;
/// this one's ends in 7, so neither is taken for the other.
const MARK: &[u8; 4] = b"GZR1";
const HOST: u8 = b'H';
const HOSTED: u8 = b'h';
const JOIN: u8 = b'J';
const DATA: u8 = b'D';
const LEAVE: u8 = b'B';
/// The mark, the kind and the guest's number before what is carried.
const DATA_HEAD: usize = 4 + 1 + 4;
/// The largest datagram carried: the netcode's are at most 1400.
const LARGEST: usize = 1500;

/// Seconds a host or a guest is remembered in silence.
const IDLE: Duration = Duration::from_secs(30);
/// Guests a room has at once.
const GUESTS: usize = 16;

fn message(kind: u8, parts: &[&[u8]]) -> Vec<u8> {
    let mut m = MARK.to_vec();
    m.push(kind);
    parts.iter().for_each(|p| m.extend_from_slice(p));
    m
}

/// How much a [`Relay`] takes on.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct RelayLimits {
    /// Sessions at once, 1000 by default.
    pub rooms: usize,
    /// Bytes a second one session may send through it, both ways together; what is over is dropped. 512 KiB
    /// by default, several times what a game for two sends.
    pub bytes_per_second: f64,
}

impl Default for RelayLimits {
    fn default() -> Self {
        Self {
            rooms: 1000,
            bytes_per_second: 512.0 * 1024.0,
        }
    }
}

struct Guest {
    address: SocketAddr,
    /// Never given twice in a room: a newcomer is not taken for who had it.
    number: u32,
    heard: Instant,
}

struct Session {
    key: [u8; 8],
    host: SocketAddr,
    heard: Instant,
    guests: Vec<Guest>,
    next: u32,
    /// Bytes it may still send now.
    allowance: f64,
    refilled: Instant,
}

/// The relay itself: see the [module](self).
pub struct Relay {
    socket: UdpSocket,
    limits: RelayLimits,
    rooms: HashMap<Room, Session>,
    /// Whose datagrams are which room's.
    known: HashMap<SocketAddr, Room>,
    swept: Instant,
}

impl Relay {
    /// Listens at `address` (`"0.0.0.0:5018"`).
    ///
    /// # Errors
    ///
    /// When the address is none, or taken.
    pub fn open(address: &str, limits: RelayLimits) -> Result<Self, NetError> {
        let address: SocketAddr = address.parse()?;
        Ok(Self {
            socket: UdpSocket::bind(address)?,
            limits,
            rooms: HashMap::new(),
            known: HashMap::new(),
            swept: Instant::now(),
        })
    }

    /// Where it listens.
    ///
    /// # Errors
    ///
    /// When the system does not say.
    pub fn address(&self) -> Result<SocketAddr, NetError> {
        Ok(self.socket.local_addr()?)
    }

    /// Sessions it has now.
    #[must_use]
    pub fn sessions(&self) -> usize {
        self.rooms.len()
    }

    /// Hands datagrams on for `time`, then returns: call it in a loop, on a thread of its own.
    ///
    /// # Errors
    ///
    /// When the socket no longer works.
    pub fn serve(&mut self, time: Duration) -> Result<(), NetError> {
        let end = Instant::now() + time;
        let mut buffer = [0u8; LARGEST + 1];
        loop {
            let now = Instant::now();
            if now.duration_since(self.swept) > Duration::from_secs(5) {
                self.sweep(now);
            }
            let left = end.saturating_duration_since(now);
            if left.is_zero() {
                return Ok(());
            }
            self.socket
                .set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
            match self.socket.recv_from(&mut buffer) {
                Ok((length, from)) if length <= LARGEST => self.take(&buffer[..length], from),
                Ok(_) => {}
                Err(e) => match e.kind() {
                    ErrorKind::WouldBlock
                    | ErrorKind::TimedOut
                    | ErrorKind::Interrupted
                    // Somebody it sent to has gone (Windows says it here).
                    | ErrorKind::ConnectionReset => {}
                    _ => return Err(e.into()),
                },
            }
        }
    }

    fn sweep(&mut self, now: Instant) {
        self.swept = now;
        let known = &mut self.known;
        self.rooms.retain(|_, s| {
            let stays = now.duration_since(s.heard) < IDLE;
            s.guests.retain(|g| {
                let here = stays && now.duration_since(g.heard) < IDLE;
                if !here {
                    known.remove(&g.address);
                }
                here
            });
            if !stays {
                known.remove(&s.host);
            }
            stays
        });
    }

    fn take(&mut self, datagram: &[u8], from: SocketAddr) {
        let now = Instant::now();
        let Some(own) = datagram.strip_prefix(MARK) else {
            self.pass_to_host(datagram, from, now);
            return;
        };
        match own.split_first() {
            Some((&HOST, rest)) if rest.len() == 13 => self.host(rest, from, now),
            Some((&JOIN, rest)) => {
                if let Ok(room) = Room::try_from(rest) {
                    self.join(room, from, now);
                }
            }
            Some((&DATA, rest)) => self.pass_to_guest(rest, from, now),
            Some((&LEAVE, rest)) if rest.len() == 13 => {
                let room = Room::try_from(&rest[..5]).unwrap_or_default();
                if self.rooms.get(&room).is_some_and(|s| s.key == rest[5..]) {
                    self.close(room);
                }
            }
            _ => {}
        }
    }

    fn close(&mut self, room: Room) {
        if let Some(session) = self.rooms.remove(&room) {
            self.known.remove(&session.host);
            for guest in session.guests {
                self.known.remove(&guest.address);
            }
        }
    }

    fn host(&mut self, asked: &[u8], from: SocketAddr, now: Instant) {
        let (Ok(room), Ok(key)) = (
            Room::try_from(&asked[..5]),
            <[u8; 8]>::try_from(&asked[5..]),
        ) else {
            return;
        };
        // One address, one part in one room.
        if self.known.get(&from).is_some_and(|r| *r != room) {
            return;
        }
        let full = self.rooms.len() >= self.limits.rooms;
        match self.rooms.get_mut(&room) {
            Some(session) if session.key != key => return,
            Some(session) => {
                if session.host != from {
                    // The host's router gave it another address, or it came back from a lost network.
                    self.known.remove(&session.host);
                    session.host = from;
                }
                session.heard = now;
            }
            None if full => return,
            None => {
                let session = Session {
                    key,
                    host: from,
                    heard: now,
                    guests: Vec::new(),
                    next: 0,
                    allowance: self.limits.bytes_per_second,
                    refilled: now,
                };
                self.rooms.insert(room, session);
            }
        }
        self.known.insert(from, room);
        let _ = self.socket.send_to(&message(HOSTED, &[&room]), from);
    }

    fn join(&mut self, room: Room, from: SocketAddr, now: Instant) {
        if self.known.contains_key(&from) {
            return;
        }
        let Some(session) = self.rooms.get_mut(&room) else {
            return;
        };
        if session.guests.len() >= GUESTS {
            return;
        }
        session.guests.push(Guest {
            address: from,
            number: session.next,
            heard: now,
        });
        session.next = session.next.wrapping_add(1);
        self.known.insert(from, room);
    }

    /// Whether `session` may send `bytes` more now.
    fn allowed(session: &mut Session, bytes: usize, rate: f64, now: Instant) -> bool {
        let since = now.duration_since(session.refilled).as_secs_f64();
        session.refilled = now;
        session.allowance = (session.allowance + since * rate).min(rate);
        let bytes = bytes as f64;
        let enough = session.allowance >= bytes;
        if enough {
            session.allowance -= bytes;
        }
        enough
    }

    fn pass_to_host(&mut self, datagram: &[u8], from: SocketAddr, now: Instant) {
        let rate = self.limits.bytes_per_second;
        let session = self.known.get(&from).and_then(|r| self.rooms.get_mut(r));
        let Some(session) = session else { return };
        let Some(guest) = session.guests.iter_mut().find(|g| g.address == from) else {
            return;
        };
        guest.heard = now;
        let number = guest.number.to_le_bytes();
        if Self::allowed(session, datagram.len(), rate, now) {
            let framed = message(DATA, &[&number, datagram]);
            let _ = self.socket.send_to(&framed, session.host);
        }
    }

    fn pass_to_guest(&mut self, rest: &[u8], from: SocketAddr, now: Instant) {
        let rate = self.limits.bytes_per_second;
        let session = self.known.get(&from).and_then(|r| self.rooms.get_mut(r));
        let Some(session) = session.filter(|s| s.host == from) else {
            return;
        };
        let Some((number, datagram)) = rest.split_first_chunk::<4>() else {
            return;
        };
        session.heard = now;
        let number = u32::from_le_bytes(*number);
        let guest = session.guests.iter().find(|g| g.number == number);
        let Some(address) = guest.map(|g| g.address) else {
            return;
        };
        if Self::allowed(session, datagram.len(), rate, now) {
            let _ = self.socket.send_to(datagram, address);
        }
    }
}

/// A guest's asking to be let into a room, until it is answered through it.
pub(crate) struct Knock {
    socket: UdpSocket,
    relay: SocketAddr,
    room: Room,
    wait: f64,
}

impl Knock {
    /// `socket` is the one the guest's client sends with.
    pub(crate) fn new(socket: UdpSocket, relay: SocketAddr, room: Room) -> Self {
        let mut knock = Self {
            socket,
            relay,
            room,
            wait: 0.0,
        };
        knock.update(0.0);
        knock
    }

    pub(crate) fn update(&mut self, dt: f64) {
        self.wait -= dt;
        if self.wait <= 0.0 {
            self.wait = 0.5;
            let _ = self
                .socket
                .send_to(&message(JOIN, &[&self.room]), self.relay);
        }
    }
}

/// The host's end of a relay: each guest there is a socket here, so that the server beside it sees as
/// many clients as there are.
pub(super) struct RelayedHost {
    socket: UdpSocket,
    relay: SocketAddr,
    server: SocketAddr,
    room: Room,
    key: [u8; 8],
    guests: Vec<(u32, UdpSocket, f64)>,
    /// Seconds until it says again that it is here, which also keeps the router's way open.
    wait: f64,
    /// Seconds since the relay last said it has the room.
    silence: f64,
}

impl RelayedHost {
    /// `hold`: the room, if not a new one, and what it is held with. A host started again has its room
    /// again by them.
    pub(super) fn new(
        relay: SocketAddr,
        server_port: u16,
        hold: (Option<Room>, [u8; 8]),
    ) -> Result<Self, NetError> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            relay,
            server: (Ipv4Addr::LOCALHOST, server_port).into(),
            room: hold.0.unwrap_or_else(generate_random_bytes),
            key: hold.1,
            guests: Vec::new(),
            wait: 0.0,
            silence: f64::INFINITY,
        })
    }

    pub(super) fn room(&self) -> Room {
        self.room
    }

    pub(super) fn relay(&self) -> SocketAddr {
        self.relay
    }

    /// Whether the relay has the room.
    pub(super) fn is_up(&self) -> bool {
        self.silence < 15.0
    }

    pub(super) fn update(&mut self, dt: f64) {
        self.silence += dt;
        self.wait -= dt;
        if self.wait <= 0.0 {
            self.wait = if self.is_up() { 5.0 } else { 0.5 };
            let hello = message(HOST, &[&self.room, &self.key]);
            let _ = self.socket.send_to(&hello, self.relay);
        }
        self.guests.retain_mut(|(_, _, idle)| {
            *idle += dt;
            *idle < 60.0
        });
        self.take_in();
        self.send_out();
    }

    fn take_in(&mut self) {
        let mut buffer = [0u8; LARGEST + DATA_HEAD];
        // (Bounded: a flood is the next frame's.)
        for _ in 0..512 {
            let length = match self.socket.recv_from(&mut buffer) {
                Ok((length, from)) if from == self.relay => length,
                Ok(_) => continue,
                Err(e) if e.kind() == ErrorKind::ConnectionReset => continue,
                Err(_) => return,
            };
            let Some(own) = buffer[..length].strip_prefix(MARK) else {
                continue;
            };
            match own.split_first() {
                Some((&HOSTED, room)) if room == self.room => self.silence = 0.0,
                Some((&DATA, rest)) => {
                    if let Some((number, datagram)) = rest.split_first_chunk::<4>() {
                        self.hand_in(u32::from_le_bytes(*number), datagram);
                    }
                }
                _ => {}
            }
        }
    }

    fn hand_in(&mut self, number: u32, datagram: &[u8]) {
        let at = self.guests.iter().position(|g| g.0 == number);
        let at = match at {
            Some(at) => at,
            None if self.guests.len() >= 4 * GUESTS => return,
            None => {
                let opened = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).and_then(|s| {
                    s.connect(self.server)?;
                    s.set_nonblocking(true)?;
                    Ok(s)
                });
                let Ok(socket) = opened else { return };
                self.guests.push((number, socket, 0.0));
                self.guests.len() - 1
            }
        };
        let (_, socket, idle) = &mut self.guests[at];
        *idle = 0.0;
        let _ = socket.send(datagram);
    }

    /// Sends on what the server has answered.
    pub(super) fn send_out(&mut self) {
        let mut buffer = [0u8; LARGEST];
        for (number, socket, _) in &self.guests {
            for _ in 0..512 {
                match socket.recv(&mut buffer) {
                    Ok(length) => {
                        let framed = message(DATA, &[&number.to_le_bytes(), &buffer[..length]]);
                        let _ = self.socket.send_to(&framed, self.relay);
                    }
                    Err(e) if e.kind() == ErrorKind::ConnectionReset => continue,
                    Err(_) => break,
                }
            }
        }
    }
}

impl Drop for RelayedHost {
    fn drop(&mut self) {
        let bye = message(LEAVE, &[&self.room, &self.key]);
        let _ = self.socket.send_to(&bye, self.relay);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn socket() -> UdpSocket {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        s.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        s
    }

    fn heard(s: &UdpSocket) -> Option<Vec<u8>> {
        let mut b = [0u8; 2000];
        s.recv(&mut b).ok().map(|n| b[..n].to_vec())
    }

    /// A room is its host's: who has the number but not the key does not get what the guests send, and
    /// who is in no room is answered by nobody.
    #[test]
    fn a_room_is_not_taken_from_its_host() {
        let limits = RelayLimits {
            bytes_per_second: 2000.0,
            ..RelayLimits::default()
        };
        let mut relay = Relay::open("127.0.0.1:0", limits).unwrap();
        let at = relay.address().unwrap();
        let mut turn = || relay.serve(Duration::from_millis(30)).unwrap();
        let (host, thief, guest, stranger) = (socket(), socket(), socket(), socket());
        let room = [1, 2, 3, 4, 5];
        host.send_to(&message(HOST, &[&room, &[7; 8]]), at).unwrap();
        turn();
        assert_eq!(heard(&host), Some(message(HOSTED, &[&room])));
        thief
            .send_to(&message(HOST, &[&room, &[8; 8]]), at)
            .unwrap();
        thief
            .send_to(&message(LEAVE, &[&room, &[8; 8]]), at)
            .unwrap();
        stranger.send_to(b"\0hello", at).unwrap();
        guest.send_to(&message(JOIN, &[&room]), at).unwrap();
        turn();
        guest.send_to(b"\0hello", at).unwrap();
        turn();
        let framed = message(DATA, &[&0u32.to_le_bytes(), b"\0hello"]);
        assert_eq!(heard(&host), Some(framed.clone()));
        assert_eq!((heard(&host), heard(&thief)), (None, None));
        // Not the host, not to be sent on.
        thief.send_to(&framed, at).unwrap();
        host.send_to(&message(DATA, &[&0u32.to_le_bytes(), b"\0back"]), at)
            .unwrap();
        turn();
        assert_eq!(heard(&guest), Some(b"\0back".to_vec()));
        assert_eq!((heard(&guest), heard(&stranger)), (None, None));
        // Over its share: some of it is dropped.
        for _ in 0..10 {
            guest.send_to(&[0; 1000], at).unwrap();
        }
        turn();
        let mut passed = 0;
        while heard(&host).is_some() {
            passed += 1;
        }
        assert!((1..=3).contains(&passed), "{passed}");
    }
}
