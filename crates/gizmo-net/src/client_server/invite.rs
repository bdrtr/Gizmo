//! Playing with a friend in another home: the host presses "invite", the friend pastes what they are
//! sent, and nobody opens the router's page.
//!
//! An address and a [`JoinCode`] are enough on one network. Between two homes the host's machine has no
//! address the friend can use: its router must be told to let them in, and some providers' customers
//! cannot be reached at all. [`Hosting`] opens the session every way there is, and its [`Invite`] is one
//! text with all of them; [`Rejoin::invited`](super::session::Rejoin::invited) takes whichever answers.
//!
//! - **The same network**: the host's address there.
//! - **The internet, directly**: the router is asked (UPnP) to hand the session's port to this machine for
//!   as long as it is open. Not every router does, and one behind its provider's cannot
//!   ([`Reach::Home`]).
//! - **A relay**: a program on a machine both can reach ([`relay`](super::relay)), if the game has one.
//!   It works wherever the other two do not.
//!
//! ```no_run
//! use gizmo_net::client_server::invite::{Hosting, HostingOptions, Reach};
//! use gizmo_net::client_server::session::Rejoin;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! // The host.
//! let options = HostingOptions::default().with_relay("relay.example.com:5018");
//! let mut hosting = Hosting::open(5017, options)?;
//! // every tick, `server` being used in between as any other
//! hosting.update(1.0 / 60.0);
//! if let Some(invite) = hosting.invite() {
//!     println!("send this to your friend: {invite}");
//!     if hosting.reach() == Reach::Home {
//!         println!("(only somebody on this network can join)");
//!     }
//! }
//! hosting.send_packets();
//!
//! // The friend, with what they pasted.
//! # let pasted = "";
//! let link = Rejoin::invited(&pasted.parse()?, 42, 60.0)?;
//! # Ok(())
//! # }
//! ```

use super::error::NetError;
use super::relay::{RelayedHost, Room};
use super::router::{is_on_the_internet, Opening};
use super::server::{NetworkServer, ServerOptions};
use super::session::{letter, JoinCode, ALPHABET, CODE_LENGTH};
use renet_netcode::generate_random_bytes;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs, UdpSocket};
use std::sync::mpsc::Receiver;
use std::sync::Mutex;

/// Everything a friend needs to join: where the session is, every way there is to it, and its
/// [`JoinCode`]. A text of letters and digits to be sent and pasted; read as forgivingly as a code, and a
/// letter that was mistyped or lost is noticed.
///
/// Whoever has it can join: for the friend, not for a public page.
#[derive(Clone, PartialEq, Eq)]
pub struct Invite {
    /// On the host's own network.
    home: Option<SocketAddrV4>,
    internet: Option<SocketAddrV4>,
    relay: Option<(SocketAddrV4, Room)>,
    code: JoinCode,
}

impl Invite {
    /// The addresses to try, all of them the same session.
    #[must_use]
    pub fn addresses(&self) -> Vec<SocketAddr> {
        let relay = self.relay.map(|(a, _)| a);
        [self.home, self.internet, relay]
            .into_iter()
            .flatten()
            .map(SocketAddr::V4)
            .collect()
    }

    /// The port it was hosted on, as far as an address of the host's own says.
    pub(crate) fn port(&self) -> Option<u16> {
        self.home.map(|a| a.port())
    }

    /// The relay among them, and the session's room there.
    #[must_use]
    pub fn relay(&self) -> Option<(SocketAddr, Room)> {
        self.relay.map(|(a, room)| (a.into(), room))
    }

    /// The same invite by the relay alone, `None` without one: for a host who would not have their own
    /// address known to whom they invite.
    #[must_use]
    pub fn through_the_relay_only(&self) -> Option<Self> {
        self.relay?;
        Some(Self {
            home: None,
            internet: None,
            ..self.clone()
        })
    }

    /// The session's code.
    #[must_use]
    pub fn code(&self) -> &JoinCode {
        &self.code
    }

    fn body(&self) -> Vec<u8> {
        let mut body = vec![0u8];
        let mut put = |flag: u8, address: Option<SocketAddrV4>| {
            if let Some(a) = address {
                body[0] |= flag;
                body.extend_from_slice(&a.ip().octets());
                body.extend_from_slice(&a.port().to_be_bytes());
            }
        };
        put(1, self.home);
        put(2, self.internet);
        put(4, self.relay.map(|(a, _)| a));
        if let Some((_, room)) = self.relay {
            body.extend_from_slice(&room);
        }
        body
    }
}

/// Two letters that another text has once in a thousand times.
fn check(letters: &[u8]) -> [u8; 2] {
    let mut hash = 0x811c_9dc5u32;
    for l in letters {
        hash = (hash ^ u32::from(*l)).wrapping_mul(0x0100_0193);
    }
    hash ^= hash >> 15;
    [hash & 31, (hash >> 5) & 31].map(|i| ALPHABET[i as usize])
}

impl std::fmt::Display for Invite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut letters = Vec::new();
        let (mut held, mut bits) = (0u32, 0);
        for byte in self.body() {
            held = (held << 8) | u32::from(byte);
            bits += 8;
            while bits >= 5 {
                bits -= 5;
                letters.push(ALPHABET[(held >> bits & 31) as usize]);
            }
        }
        if bits > 0 {
            letters.push(ALPHABET[(held << (5 - bits) & 31) as usize]);
        }
        let code = self.code.to_string();
        letters.extend(code.bytes().filter(|c| *c != b'-'));
        letters.extend(check(&letters));
        for (i, c) in letters.iter().enumerate() {
            if i > 0 && i % 5 == 0 {
                write!(f, "-")?;
            }
            write!(f, "{}", char::from(*c))?;
        }
        Ok(())
    }
}

/// Without what lets somebody in: a secret has no place in a log.
impl std::fmt::Debug for Invite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Invite({} ways)", self.addresses().len())
    }
}

/// What was pasted is not an [`Invite`], or not all of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotAnInvite;

impl std::fmt::Display for NotAnInvite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not an invite, or not all of it")
    }
}

impl std::error::Error for NotAnInvite {}

impl std::str::FromStr for Invite {
    type Err = NotAnInvite;

    fn from_str(typed: &str) -> Result<Self, NotAnInvite> {
        let letters: Vec<u8> = typed
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .take(100)
            .map(|c| letter(c).ok_or(NotAnInvite))
            .collect::<Result<_, _>>()?;
        let (rest, last) = letters.split_last_chunk::<2>().ok_or(NotAnInvite)?;
        if check(rest) != *last {
            return Err(NotAnInvite);
        }
        let (body, code) = rest.split_last_chunk::<CODE_LENGTH>().ok_or(NotAnInvite)?;
        let code = String::from_utf8_lossy(code);
        let code = code.parse().map_err(|_| NotAnInvite)?;
        let (mut held, mut bits) = (0u32, 0);
        let mut bytes = Vec::new();
        for l in body {
            let value = ALPHABET.iter().position(|a| a == l).ok_or(NotAnInvite)?;
            held = (held << 5) | value as u32;
            bits += 5;
            if bits >= 8 {
                bits -= 8;
                bytes.push((held >> bits & 255) as u8);
            }
        }
        let (flags, mut rest) = bytes.split_first().ok_or(NotAnInvite)?;
        // (A newer game's, with a way this one does not know.)
        if flags & !7 != 0 {
            return Err(NotAnInvite);
        }
        let mut address = |flag: u8| -> Result<Option<SocketAddrV4>, NotAnInvite> {
            if flags & flag == 0 {
                return Ok(None);
            }
            let (a, after) = rest.split_first_chunk::<6>().ok_or(NotAnInvite)?;
            rest = after;
            let ip = Ipv4Addr::new(a[0], a[1], a[2], a[3]);
            Ok(Some(SocketAddrV4::new(
                ip,
                u16::from_be_bytes([a[4], a[5]]),
            )))
        };
        let (home, internet, relay) = (address(1)?, address(2)?, address(4)?);
        let relay = match relay {
            Some(a) => {
                let room = rest.split_first_chunk::<5>().ok_or(NotAnInvite)?.0;
                Some((a, *room))
            }
            None => None,
        };
        Ok(Self {
            home,
            internet,
            relay,
            code,
        })
    }
}

/// Who can join, as far as the host can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Reach {
    /// Not known yet: the router and the relay are being asked.
    Asking,
    /// Only those on the same network. The router opens no ports, or has no address of its own on the
    /// internet, and there is no relay or it does not answer.
    Home,
    /// Anyone with the invite.
    Internet,
}

/// How a session is opened ([`Hosting::open`]).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct HostingOptions {
    /// How many players join, the host's own client among them if it has one. 2 by default.
    pub max_clients: usize,
    /// Whether the router is asked to let the friend in. On by default. While the session is open its port
    /// is reached from the whole internet, where only who has the invite is answered.
    pub ask_router: bool,
    /// A relay, `"name:port"`; `None` by default, and then nothing outside the home is spoken to.
    pub relay: Option<String>,
}

impl Default for HostingOptions {
    fn default() -> Self {
        Self {
            max_clients: 2,
            ask_router: true,
            relay: None,
        }
    }
}

impl HostingOptions {
    /// Replaces [`max_clients`](Self::max_clients).
    #[must_use]
    pub fn with_max_clients(mut self, max_clients: usize) -> Self {
        self.max_clients = max_clients;
        self
    }

    /// Replaces [`ask_router`](Self::ask_router).
    #[must_use]
    pub fn with_ask_router(mut self, ask_router: bool) -> Self {
        self.ask_router = ask_router;
        self
    }

    /// Meets at `relay` those who cannot be let in otherwise.
    #[must_use]
    pub fn with_relay(mut self, relay: &str) -> Self {
        self.relay = Some(relay.to_owned());
        self
    }
}

/// Seconds a router and a relay are waited for before the invite is made without them.
const WAIT: f64 = 6.0;

/// A session a friend is invited to: a [`NetworkServer`] with a [`JoinCode`], open every way there is.
/// See the [module](self).
pub struct Hosting {
    /// The server, to send and receive with. Driven by [`update`](Self::update) and
    /// [`send_packets`](Self::send_packets) here, not by its own.
    pub server: NetworkServer,
    ways: Ways,
}

/// The ways to a UDP port of this machine, and the invite that has them: all of a [`Hosting`] but the
/// server, which a game without one ([`rollback::InvitedTransport`](crate::rollback::InvitedTransport))
/// opens too.
pub(crate) struct Ways {
    port: u16,
    code: JoinCode,
    hold: (Option<Room>, [u8; 8]),
    home: Option<Ipv4Addr>,
    internet: Option<SocketAddrV4>,
    opening: Option<Opening>,
    /// Whether the router has yet to say.
    router_asked: bool,
    looked_up: Option<Mutex<Receiver<Option<SocketAddr>>>>,
    relay: Option<RelayedHost>,
    waited: f64,
    invite: Option<Invite>,
}

/// This machine's address on its network. Nothing is sent: a socket that would send to the internet is
/// asked which address it would send from.
pub(crate) fn lan_address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    match socket.local_addr().ok()? {
        SocketAddr::V4(a) if !a.ip().is_unspecified() && !a.ip().is_loopback() => Some(*a.ip()),
        _ => None,
    }
}

impl Ways {
    /// The ways to `port`, which something has open.
    pub(crate) fn to(port: u16, code: JoinCode, ask_router: bool, relay: Option<String>) -> Self {
        let hold = (None, generate_random_bytes());
        Self::held(port, code, ask_router, relay, hold)
    }

    /// With the relay's room held as `hold` says ([`RelayedHost::new`]).
    pub(crate) fn held(
        port: u16,
        code: JoinCode,
        ask_router: bool,
        relay: Option<String>,
        hold: (Option<Room>, [u8; 8]),
    ) -> Self {
        let home = lan_address();
        // A machine that is on the internet itself needs no router.
        let internet = home
            .filter(|ip| is_on_the_internet(*ip))
            .map(|ip| SocketAddrV4::new(ip, port));
        let opening = home
            .filter(|_| ask_router && internet.is_none())
            .map(|lan| Opening::ask(lan, port));
        let looked_up = relay.map(|name| {
            let (tell, told) = std::sync::mpsc::channel();
            // (A name is looked up for seconds when the network is down.)
            std::thread::spawn(move || {
                let mut all = name.to_socket_addrs().into_iter().flatten();
                let _ = tell.send(all.find(SocketAddr::is_ipv4));
            });
            Mutex::new(told)
        });
        Self {
            port,
            code,
            hold,
            home,
            internet,
            router_asked: opening.is_some(),
            opening,
            looked_up,
            relay: None,
            waited: 0.0,
            invite: None,
        }
    }

    pub(crate) fn update(&mut self, dt: f64) {
        self.waited += dt;
        match self.opening.as_mut().and_then(Opening::found) {
            Some(Ok(outside)) => {
                self.router_asked = false;
                self.internet = Some(outside);
                self.invite = None;
            }
            Some(Err(why)) => {
                tracing::info!(%why, "the router lets nobody in");
                self.router_asked = false;
                self.opening = None;
            }
            None => {}
        }
        let told = self.looked_up.as_mut().and_then(|l| l.get_mut().ok());
        if let Some(told) = told.and_then(|l| l.try_recv().ok()) {
            self.looked_up = None;
            let relay = told.and_then(|at| RelayedHost::new(at, self.port, self.hold).ok());
            if relay.is_none() {
                tracing::warn!("the relay's address is not found");
            }
            self.relay = relay;
        }
        if let Some(relay) = &mut self.relay {
            let was_up = relay.is_up();
            relay.update(dt);
            if relay.is_up() != was_up {
                self.invite = None;
            }
        }
        if self.invite.is_none() && self.reach() != Reach::Asking {
            let relay = self.relay.as_ref().filter(|r| r.is_up());
            self.invite = Some(Invite {
                home: self.home.map(|ip| SocketAddrV4::new(ip, self.port)),
                internet: self.internet.filter(|a| Some(*a.ip()) != self.home),
                relay: relay.and_then(|r| match r.relay() {
                    SocketAddr::V4(at) => Some((at, r.room())),
                    SocketAddr::V6(_) => None,
                }),
                code: self.code.clone(),
            });
        }
    }

    /// Hands the relay what was sent to those who came through it.
    pub(crate) fn send_out(&mut self) {
        if let Some(relay) = &mut self.relay {
            relay.send_out();
        }
    }

    pub(crate) fn invite(&self) -> Option<&Invite> {
        self.invite.as_ref()
    }

    pub(crate) fn reach(&self) -> Reach {
        let relayed = self.relay.as_ref().is_some_and(RelayedHost::is_up);
        let relay_asked = self.looked_up.is_some() || (self.relay.is_some() && !relayed);
        if self.waited < WAIT && (self.router_asked || relay_asked) {
            Reach::Asking
        } else if self.internet.is_some() || relayed {
            Reach::Internet
        } else {
            Reach::Home
        }
    }
}

/// `port`, or for 0 one the system picks.
pub(crate) fn free_port(port: u16) -> std::io::Result<u16> {
    match port {
        0 => Ok(UdpSocket::bind("0.0.0.0:0")?.local_addr()?.port()),
        port => Ok(port),
    }
}

impl Hosting {
    /// Opens a session on UDP `port` (0: one the system picks).
    ///
    /// # Errors
    ///
    /// When the port is taken. A router or a relay that does not answer is no error: see
    /// [`reach`](Self::reach).
    pub fn open(port: u16, options: HostingOptions) -> Result<Self, NetError> {
        let port = free_port(port)?;
        let code = JoinCode::random();
        let server = ServerOptions::default()
            .with_max_clients(options.max_clients)
            .with_code(code.clone());
        // Before the router is asked: a port that is taken is another program's to be reached at.
        let server = NetworkServer::with_options(&format!("0.0.0.0:{port}"), server)?;
        let ways = Ways::to(port, code, options.ask_router, options.relay);
        Ok(Self { server, ways })
    }

    /// Moves the session on by `dt` seconds, taking in what the players sent. Call once a tick.
    pub fn update(&mut self, dt: f64) {
        self.ways.update(dt);
        self.server.update(dt);
    }

    /// Sends what the tick has queued. Call at its end.
    pub fn send_packets(&mut self) {
        self.server.send_packets();
        self.ways.send_out();
    }

    /// What to send the friend: `None` for the first moments, while the router and the relay are asked. It
    /// may gain a way later; one sent before still works by those it had.
    #[must_use]
    pub fn invite(&self) -> Option<&Invite> {
        self.ways.invite()
    }

    /// Who can join.
    #[must_use]
    pub fn reach(&self) -> Reach {
        self.ways.reach()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A game keeps its session in its `World`, whose resources are both.
    #[test]
    fn a_session_can_be_a_resource() {
        fn resource<T: Send + Sync + 'static>() {}
        resource::<Hosting>();
        #[cfg(feature = "rollback")]
        resource::<crate::rollback::InvitedTransport>();
    }

    #[test]
    fn an_invite_is_pasted_as_people_paste() {
        let home = Some("192.168.1.20:5017".parse().unwrap());
        let internet = Some("81.2.69.160:40123".parse().unwrap());
        let relay = Some(("198.51.100.9:5018".parse().unwrap(), [1, 200, 3, 4, 255]));
        let code = JoinCode::random();
        for (home, internet, relay) in [
            (home, None, None),
            (home, internet, None),
            (home, None, relay),
            (None, internet, relay),
            (home, internet, relay),
        ] {
            let code = code.clone();
            let invite = Invite {
                home,
                internet,
                relay,
                code,
            };
            let text = invite.to_string();
            println!("{text}");
            assert_eq!(text.parse(), Ok(invite.clone()));
            let typed = format!("  {}\n", text.to_lowercase().replace('-', " "));
            assert_eq!(typed.parse(), Ok(invite.clone()));
            // Cut short, or a letter wrong.
            assert_eq!(text[..text.len() - 3].parse::<Invite>(), Err(NotAnInvite));
            let first = if text.starts_with('7') { "8" } else { "7" };
            let wrong = format!("{first}{}", &text[1..]);
            assert_eq!(wrong.parse::<Invite>(), Err(NotAnInvite));
            assert!(!format!("{invite:?}").contains(&text[..4]));
        }
        for wrong in ["", "hello", "K7QM-2XRT-90PA"] {
            assert_eq!(wrong.parse::<Invite>(), Err(NotAnInvite));
        }
    }
}
