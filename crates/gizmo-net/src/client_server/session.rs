//! Who may join, and who may come back: a session a stranger cannot enter, whose players keep their
//! places when a connection breaks.
//!
//! [`NetworkServer::new`] lets in anyone who knows the address, up to 64 of them, and a player whose
//! network fails for a moment is a new player. For a game two friends play:
//!
//! - The host makes a [`JoinCode`] and opens the server with it
//!   ([`NetworkServer::with_options`],
//!   [`ServerOptions::code`](crate::client_server::server::ServerOptions::code)). Only a client given
//!   that code gets in, and all that crosses is encrypted with keys only the two of them have.
//! - The friend joins through a [`Rejoin`], which keeps trying for a while when the connection ends.
//! - The host keeps [`Seats`]: a player who is lost has their seat held, and is told apart from a
//!   newcomer on return.
//!
//! Between two homes, where nobody knows an address, [`invite`](super::invite) makes the one text the
//! friend needs.
//!
//! ```no_run
//! use gizmo_net::client_server::server::{NetworkServer, ServerOptions};
//! use gizmo_net::client_server::session::{JoinCode, Rejoin, SeatEvent, Seats};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! // The host, who shows `code` on the screen for the friend to type.
//! let code = JoinCode::random();
//! let options = ServerOptions::default().with_max_clients(2).with_code(code.clone());
//! let mut server = NetworkServer::with_options("0.0.0.0:5017", options)?;
//! let mut seats = Seats::new(2, 60.0);
//! // every tick
//! let dt = 1.0 / 60.0;
//! server.update(dt);
//! for event in seats.follow(&mut server, dt) {
//!     match event {
//!         SeatEvent::Joined { id, seat } => println!("{id} sits at {seat}: a new character"),
//!         SeatEvent::Lost { id, .. } => println!("{id} is gone for now: the character waits"),
//!         SeatEvent::Returned { id, .. } => println!("{id} is back: send them the whole state"),
//!         SeatEvent::Left { id, .. } => println!("{id} did not come back"),
//!         _ => {}
//!     }
//! }
//! server.send_packets();
//!
//! // The friend. The id is theirs for the session: kept, it is what gives them their seat back.
//! let mut link = Rejoin::new("203.0.113.7:5017", 42, Some("K7QM-2XRT-9HPA".parse()?), 60.0)?;
//! link.update(dt);
//! if link.is_lost() {
//!     println!("reconnecting, {:.0} s left", link.seconds_left());
//! }
//! link.client.send_packets();
//! # Ok(())
//! # }
//! ```

use super::client::NetworkClient;
use super::error::NetError;
use super::invite::Invite;
use super::relay::Knock;
use super::server::NetworkServer;
use renet_netcode::{generate_random_bytes, NetcodeDisconnectReason, NETCODE_KEY_BYTES};

/// Letters and digits that are not mistaken for each other when read aloud or typed (Crockford's
/// base 32): no I, L, O or U.
pub(super) const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
pub(super) const CODE_LENGTH: usize = 12;

/// The letter of [`ALPHABET`] a person meant by `c`, `None` where there is none.
pub(super) fn letter(c: char) -> Option<u8> {
    // A Turkish keyboard's small and capital I are neither of ASCII's.
    let c = match c.to_ascii_uppercase() {
        'O' => '0',
        'I' | 'L' | 'ı' | 'İ' => '1',
        c => c,
    };
    u8::try_from(c).ok().filter(|c| ALPHABET.contains(c))
}

/// What lets a player into a session: twelve letters and digits, shown as `K7QM-2XRT-9HPA`.
///
/// It is the session's secret — sixty random bits, the key both ends encrypt with — so it is not
/// guessed and not read off the wire; whoever is told it can join. Made anew for every session.
///
/// Read with [`str::parse`], forgiving what a person does to it: small letters, spaces, dashes, an
/// `O` for a zero and an `I` or `L` for a one.
#[derive(Clone, PartialEq, Eq)]
pub struct JoinCode([u8; CODE_LENGTH]);

impl JoinCode {
    /// A new code, from the system's source of randomness.
    #[must_use]
    pub fn random() -> Self {
        // 256 is a multiple of 32: every letter is as likely as any other.
        Self(generate_random_bytes::<CODE_LENGTH>().map(|b| ALPHABET[usize::from(b % 32)]))
    }

    pub(super) fn key(&self) -> [u8; NETCODE_KEY_BYTES] {
        self.key_for(b"gizmo-net join code/")
    }

    /// The key for one use of the code: what is encrypted for one is nothing to another.
    pub(crate) fn key_for(&self, what: &[u8; 20]) -> [u8; NETCODE_KEY_BYTES] {
        let mut key = [0; NETCODE_KEY_BYTES];
        key[..20].copy_from_slice(what);
        key[NETCODE_KEY_BYTES - CODE_LENGTH..].copy_from_slice(&self.0);
        key
    }
}

impl std::fmt::Display for JoinCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, c) in self.0.iter().enumerate() {
            if i > 0 && i % 4 == 0 {
                write!(f, "-")?;
            }
            write!(f, "{}", char::from(*c))?;
        }
        Ok(())
    }
}

/// Without the code itself: a secret has no place in a log.
impl std::fmt::Debug for JoinCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "JoinCode(..)")
    }
}

/// What was typed is not a [`JoinCode`]: too short, too long, or with a character no code has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotAJoinCode;

impl std::fmt::Display for NotAJoinCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not a join code: {CODE_LENGTH} letters and digits")
    }
}

impl std::error::Error for NotAJoinCode {}

impl std::str::FromStr for JoinCode {
    type Err = NotAJoinCode;

    fn from_str(typed: &str) -> Result<Self, NotAJoinCode> {
        let mut code = [0; CODE_LENGTH];
        let mut length = 0;
        for c in typed.chars().filter(|c| !c.is_whitespace() && *c != '-') {
            *code.get_mut(length).ok_or(NotAJoinCode)? = letter(c).ok_or(NotAJoinCode)?;
            length += 1;
        }
        if length == CODE_LENGTH {
            Ok(Self(code))
        } else {
            Err(NotAJoinCode)
        }
    }
}

/// What happened to a seat ([`Seats::update`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SeatEvent {
    /// A new player took a free seat.
    Joined {
        /// Their client id.
        id: u64,
        /// Which seat, from zero.
        seat: usize,
    },
    /// A player's connection ended; the seat is held for them.
    Lost {
        /// Their client id.
        id: u64,
        /// Which seat.
        seat: usize,
    },
    /// A lost player came back in time, to the seat they had. What reliable messages were on their way
    /// when they went are gone: send them the state of things as to a newcomer.
    Returned {
        /// Their client id.
        id: u64,
        /// Which seat.
        seat: usize,
    },
    /// The time to come back ran out, or the seat was given up ([`Seats::free`]). It is free.
    Left {
        /// Their client id.
        id: u64,
        /// Which seat.
        seat: usize,
    },
    /// Someone new is connected and every seat is taken or held; [`Seats::follow`] disconnects them.
    Refused {
        /// Their client id.
        id: u64,
    },
}

#[derive(Debug, Clone, Copy)]
struct Seat {
    id: u64,
    /// Seconds the player has been gone, `None` while connected.
    gone: Option<f64>,
}

/// The places in a session, by client id, each held for a while when its player is lost.
///
/// Fifteen seconds into a silence the server drops a connection (eight with a [`JoinCode`]), and that
/// was the end of the player: the game saw a client vanish and, a moment later, another one arrive.
#[derive(Debug, Clone)]
pub struct Seats {
    seats: Vec<Option<Seat>>,
    hold: f64,
}

impl Seats {
    /// `count` seats; a lost player's is held for `hold_secs` seconds.
    #[must_use]
    pub fn new(count: usize, hold_secs: f64) -> Self {
        Self {
            seats: vec![None; count],
            hold: hold_secs,
        }
    }

    /// The seat of the player `id`, connected or awaited.
    #[must_use]
    pub fn seat_of(&self, id: u64) -> Option<usize> {
        self.seats
            .iter()
            .position(|s| s.is_some_and(|s| s.id == id))
    }

    /// Who has `seat`, connected or awaited.
    #[must_use]
    pub fn player(&self, seat: usize) -> Option<u64> {
        self.seats.get(seat).copied().flatten().map(|s| s.id)
    }

    /// How many more seconds `seat` is held for a lost player; `None` for a free seat and for one
    /// whose player is here.
    #[must_use]
    pub fn awaited(&self, seat: usize) -> Option<f64> {
        let gone = self.seats.get(seat).copied().flatten()?.gone?;
        Some((self.hold - gone).max(0.0))
    }

    /// Whether any seat is held for a lost player — when a game for two waits.
    #[must_use]
    pub fn is_awaiting(&self) -> bool {
        self.seats.iter().flatten().any(|s| s.gone.is_some())
    }

    /// Gives `seat` up at once: its player said goodbye, or the others will not wait.
    pub fn free(&mut self, seat: usize) -> Option<SeatEvent> {
        let taken = self.seats.get_mut(seat)?.take()?;
        Some(SeatEvent::Left { id: taken.id, seat })
    }

    /// Moves on by `dt` seconds with the clients in `connected`, and tells what changed.
    pub fn update(&mut self, connected: &[u64], dt: f64) -> Vec<SeatEvent> {
        let mut events = Vec::new();
        for (seat, slot) in self.seats.iter_mut().enumerate() {
            let Some(taken) = slot else { continue };
            let id = taken.id;
            match (connected.contains(&id), &mut taken.gone) {
                (true, None) => {}
                (true, gone @ Some(_)) => {
                    *gone = None;
                    events.push(SeatEvent::Returned { id, seat });
                }
                (false, gone @ None) => {
                    *gone = Some(0.0);
                    events.push(SeatEvent::Lost { id, seat });
                }
                (false, Some(gone)) => {
                    *gone += dt;
                    if *gone >= self.hold {
                        *slot = None;
                        events.push(SeatEvent::Left { id, seat });
                    }
                }
            }
        }
        for &id in connected {
            if self.seat_of(id).is_some() {
                continue;
            }
            match self.seats.iter().position(Option::is_none) {
                Some(seat) => {
                    self.seats[seat] = Some(Seat { id, gone: None });
                    events.push(SeatEvent::Joined { id, seat });
                }
                None => events.push(SeatEvent::Refused { id }),
            }
        }
        events
    }

    /// [`update`](Self::update) with `server`'s clients, disconnecting whom it refuses. Call once a
    /// tick, after [`NetworkServer::update`].
    pub fn follow(&mut self, server: &mut NetworkServer, dt: f64) -> Vec<SeatEvent> {
        let events = self.update(&server.clients(), dt);
        for event in &events {
            if let SeatEvent::Refused { id } = event {
                server.server.disconnect(*id);
            }
        }
        events
    }
}

/// Where a session is.
enum Place {
    Server(String, Option<JoinCode>),
    Invite(Invite),
}

impl Place {
    /// A client for each way there, the likeliest first.
    fn connect(
        &self,
        id: u64,
    ) -> Result<(NetworkClient, Vec<NetworkClient>, Option<Knock>), NetError> {
        let invite = match self {
            Self::Server(server, None) => {
                return Ok((NetworkClient::new(server, id)?, Vec::new(), None))
            }
            Self::Server(server, Some(code)) => {
                let client = NetworkClient::with_code(server, id, code)?;
                return Ok((client, Vec::new(), None));
            }
            Self::Invite(invite) => invite,
        };
        let mut knock = None;
        let mut clients = Vec::new();
        for address in invite.addresses() {
            let socket = std::net::UdpSocket::bind("0.0.0.0:0")?;
            if let Some((relay, room)) = invite.relay().filter(|(relay, _)| *relay == address) {
                knock = Some(Knock::new(socket.try_clone()?, relay, room));
            }
            let code = invite.code();
            clients.push(NetworkClient::coded(address, id, code, socket)?);
        }
        if clients.is_empty() {
            return Err(NetError::Io(std::io::ErrorKind::AddrNotAvailable.into()));
        }
        Ok((clients.remove(0), clients, knock))
    }
}

/// Seconds between one try to connect ending and the next beginning.
const RETRY_EVERY: f64 = 1.0;

/// A client that connects again when its connection is lost, as the same player, for as long as it is
/// given.
///
/// A [`NetworkClient`] that is over stays over. This replaces it: [`client`](Self::client) is then
/// another connection, and whatever a game keeps beside it — the server clock, what was predicted
/// and not yet acknowledged — starts over ([`connections`](Self::connections) says when).
///
/// The server closing the session is not a lost connection, and is not tried again.
pub struct Rejoin {
    /// The connection now: send and receive with it, and flush it once a frame.
    pub client: NetworkClient,
    /// The same player at the session's other addresses, until one of them answers.
    rivals: Vec<NetworkClient>,
    /// The relay's, among those: it is told whom the datagrams are for.
    knock: Option<Knock>,
    place: Place,
    id: u64,
    window: f64,
    /// Seconds without a connection.
    lost: f64,
    /// Seconds until the next try, once the last one has ended.
    wait: f64,
    connections: u32,
    was_connected: bool,
    closed: bool,
}

impl Rejoin {
    /// Joins the session at `server` as `id`, with its code if it has one. Each time the connection
    /// is lost — and at first, until there is one — it is tried again for `window_secs` seconds: the time
    /// the host's [`Seats`] hold a seat.
    pub fn new(
        server: &str,
        id: u64,
        code: Option<JoinCode>,
        window_secs: f64,
    ) -> Result<Self, NetError> {
        let place = Place::Server(server.to_owned(), code);
        Self::at(place, id, window_secs)
    }

    /// Joins the session `invite` is to, by whichever of its ways answers first: the host's own
    /// network, the internet, or the relay. Otherwise as [`new`](Self::new).
    pub fn invited(invite: &Invite, id: u64, window_secs: f64) -> Result<Self, NetError> {
        Self::at(Place::Invite(invite.clone()), id, window_secs)
    }

    fn at(place: Place, id: u64, window_secs: f64) -> Result<Self, NetError> {
        let (client, rivals, knock) = place.connect(id)?;
        Ok(Self {
            client,
            rivals,
            knock,
            place,
            id,
            window: window_secs,
            lost: 0.0,
            wait: RETRY_EVERY,
            connections: 0,
            was_connected: false,
            closed: false,
        })
    }

    /// Drives the connection, and makes another when it has ended. Call once a frame in place of
    /// [`NetworkClient::update`].
    pub fn update(&mut self, dt_secs: f64) {
        self.client.update(dt_secs);
        for rival in &mut self.rivals {
            rival.update(dt_secs);
        }
        if !self.client.is_connected() {
            // The first to answer; else one still trying in place of one that has given up.
            let better = self
                .rivals
                .iter()
                .position(NetworkClient::is_connected)
                .or_else(|| {
                    let over = self.client.is_disconnected();
                    let trying = || self.rivals.iter().position(|r| !r.is_disconnected());
                    over.then(trying).flatten()
                });
            if let Some(i) = better {
                std::mem::swap(&mut self.client, &mut self.rivals[i]);
            }
        }
        if self.client.is_connected() {
            self.rivals.clear();
            self.knock = None;
            if !self.was_connected {
                self.connections += 1;
            }
            self.was_connected = true;
            self.lost = 0.0;
            self.wait = RETRY_EVERY;
            return;
        }
        if self.was_connected {
            self.was_connected = false;
            self.closed = self.client.transport.disconnect_reason()
                == Some(NetcodeDisconnectReason::DisconnectedByServer);
        }
        if self.is_over() {
            return;
        }
        self.lost += dt_secs;
        if let Some(knock) = &mut self.knock {
            knock.update(dt_secs);
        }
        if self.is_over() {
            self.client.disconnect();
            self.rivals.clear();
            self.knock = None;
        } else if self.client.is_disconnected() {
            self.wait -= dt_secs;
            if self.wait <= 0.0 {
                self.wait = RETRY_EVERY;
                match self.place.connect(self.id) {
                    Ok((client, rivals, knock)) => {
                        self.client = client;
                        self.rivals = rivals;
                        self.knock = knock;
                    }
                    // The machine's own network is down, perhaps; the next try may find it up.
                    Err(e) => tracing::debug!(error = %e, "reconnecting failed"),
                }
            }
        }
    }

    /// Whether there is no connection now and one is still being tried for.
    #[must_use]
    pub fn is_lost(&self) -> bool {
        !self.client.is_connected() && !self.is_over()
    }

    /// Whether it is all over: the server closed the session, or the time to come back has run out.
    #[must_use]
    pub fn is_over(&self) -> bool {
        self.closed || self.lost >= self.window
    }

    /// How many more seconds a connection is tried for: the whole window while there is one.
    #[must_use]
    pub fn seconds_left(&self) -> f64 {
        (self.window - self.lost).max(0.0)
    }

    /// How many connections there have been. One more than before means a new one: start the clock and
    /// the prediction over.
    #[must_use]
    pub fn connections(&self) -> u32 {
        self.connections
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_read_as_people_type_it() {
        let code: JoinCode = "K7QM-2XRT-90PA".parse().unwrap();
        assert_eq!(code.to_string(), "K7QM-2XRT-90PA");
        assert_eq!(" k7qm2xrt 9opa ".parse(), Ok(code.clone()));
        assert_eq!(
            "ILıi-0000-0000".parse(),
            "1111-0000-0000".parse::<JoinCode>()
        );
        for wrong in [
            "",
            "K7QM-2XRT-90P",
            "K7QM-2XRT-90PAA",
            "K7QM-2XRT-90P*",
            "ÇÇÇÇÇÇÇÇÇÇÇÇ",
        ] {
            assert_eq!(wrong.parse::<JoinCode>(), Err(NotAJoinCode), "{wrong}");
        }
        let (a, b) = (JoinCode::random(), JoinCode::random());
        assert_ne!(a.to_string(), b.to_string());
        assert_eq!(a.to_string().parse(), Ok(a.clone()));
        assert_ne!(a.key(), b.key());
        assert!(!format!("{a:?}").contains(&a.to_string()[..4]));
    }

    #[test]
    fn a_lost_players_seat_is_held_and_then_freed() {
        let mut seats = Seats::new(2, 60.0);
        let joined = seats.update(&[7, 9], 1.0);
        let expected = [
            SeatEvent::Joined { id: 7, seat: 0 },
            SeatEvent::Joined { id: 9, seat: 1 },
        ];
        assert_eq!(joined, expected);
        assert!(seats.update(&[7, 9], 1.0).is_empty());
        // Seven goes; a stranger does not get the seat.
        assert_eq!(
            seats.update(&[9], 1.0),
            [SeatEvent::Lost { id: 7, seat: 0 }]
        );
        assert!(seats.is_awaiting());
        assert_eq!(seats.update(&[9, 5], 30.0), [SeatEvent::Refused { id: 5 }]);
        assert_eq!(seats.awaited(0), Some(30.0));
        // Back in time, to the same seat.
        let back = seats.update(&[9, 7], 1.0);
        assert_eq!(back, [SeatEvent::Returned { id: 7, seat: 0 }]);
        assert_eq!((seats.awaited(0), seats.is_awaiting()), (None, false));
        // Gone for good.
        seats.update(&[9], 1.0);
        assert_eq!(
            seats.update(&[9], 60.0),
            [SeatEvent::Left { id: 7, seat: 0 }]
        );
        assert_eq!(
            seats.update(&[9, 5], 1.0),
            [SeatEvent::Joined { id: 5, seat: 0 }]
        );
        assert_eq!(seats.free(1), Some(SeatEvent::Left { id: 9, seat: 1 }));
        assert_eq!((seats.player(1), seats.player(0)), (None, Some(5)));
    }
}
