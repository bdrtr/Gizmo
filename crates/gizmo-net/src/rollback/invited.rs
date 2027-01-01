//! Two rollback peers in two homes: one invites, the other pastes what they were sent.

use super::packet::NetworkPacket;
use super::session::Transport;
use super::transport::{decode_packet, encode_packet};
use crate::client_server::error::NetError;
use crate::client_server::invite::{free_port, HostingOptions, Invite, Reach, Ways};
use crate::client_server::relay::{Knock, Room};
use crate::client_server::session::JoinCode;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use renet_netcode::generate_random_bytes;
use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

/// What a datagram begins with: not a relay's own mark, not netcode's.
const MARK: u8 = b'R';
const NONCE: usize = 24;
/// A way that has been silent for this long is no longer the only one tried.
const QUIET: Duration = Duration::from_secs(1);
/// A peer that has been silent for this long may be replaced by another with the invite: the same
/// person, their game started again.
const GONE: Duration = Duration::from_secs(3);

/// The [`Transport`] of two peers who meet by an [`Invite`]: the same network, the router's opened port
/// or a relay, whichever answers first, and another when that one falls silent. What passes is encrypted
/// with the invite's code; a datagram from anybody without it is dropped.
///
/// ```no_run
/// use gizmo_net::client_server::invite::HostingOptions;
/// use gizmo_net::rollback::{InvitedTransport, Transport};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// // The one who invites, once a frame until there is an invite and the friend has come:
/// let mut host = InvitedTransport::host(0, HostingOptions::default())?;
/// host.poll();
/// if let Some(invite) = host.invite() {
///     println!("send this to your friend: {invite}");
/// }
///
/// // The friend, with what they pasted:
/// # let pasted = "";
/// let friend = InvitedTransport::join(&pasted.parse()?)?;
/// // Then each makes a `RollbackSession` over theirs, the host as player 0.
/// # Ok(())
/// # }
/// ```
///
/// **Why it exists.** A rollback game had [`UdpTransport`](super::UdpTransport) and an address to type:
/// no way in from another home, and nothing but the sender's address to tell the peer by. The invites
/// were the client-server sessions' only.
pub struct InvitedTransport {
    socket: UdpSocket,
    cipher: XChaCha20Poly1305,
    side: Side,
    /// Which transport this is, and which the peer's: a third with the invite is not the peer.
    me: [u8; 8],
    peer: Option<([u8; 8], Instant)>,
    /// Where the peer is reached, and when it was last heard from there.
    to: Option<(SocketAddr, Instant)>,
    polled: Instant,
}

enum Side {
    Host(Box<Ways>),
    Guest {
        ways: Vec<SocketAddr>,
        knock: Option<Knock>,
    },
}

/// What a host holds its room at the relay with: the same for the same invite. The relay sees it, so it
/// is not the code nor anything the code can be had from.
fn relay_key(code: &JoinCode) -> [u8; 8] {
    let cipher = XChaCha20Poly1305::new(&code.key_for(b"gizmo-net relay key/").into());
    let sealed = cipher.encrypt(XNonce::from_slice(&[0; NONCE]), &b""[..]);
    let mut key = [0; 8];
    // (Sealing nothing leaves its tag, sixteen bytes; it does not fail.)
    for (to, from) in key.iter_mut().zip(sealed.unwrap_or_default()) {
        *to = from;
    }
    key
}

impl InvitedTransport {
    /// Waits for a friend on UDP `port` (0: one the system picks), open every way `options` has
    /// ([`max_clients`](HostingOptions::max_clients) aside: there is one friend).
    ///
    /// # Errors
    ///
    /// When the port is taken. A router or a relay that does not answer is no error: see
    /// [`reach`](Self::reach).
    pub fn host(port: u16, options: HostingOptions) -> Result<Self, NetError> {
        Self::open(free_port(port)?, JoinCode::random(), None, options)
    }

    /// Waits for the same friend by the `invite` they already have: the one who invited, their game
    /// started again in the middle of a match. The friend's side finds it by itself within seconds
    /// ([`RollbackSession::allow_rejoin`](super::RollbackSession::allow_rejoin) lets the match go on).
    ///
    /// # Errors
    ///
    /// When the port is taken, or the invite names no address of this machine's.
    pub fn host_again(invite: &Invite, options: HostingOptions) -> Result<Self, NetError> {
        let port = invite.port().ok_or_else(|| {
            let why = "the invite does not say which port it was";
            std::io::Error::new(ErrorKind::AddrNotAvailable, why)
        })?;
        let room = invite.relay().map(|(_, room)| room);
        Self::open(port, invite.code().clone(), room, options)
    }

    fn open(
        port: u16,
        code: JoinCode,
        room: Option<Room>,
        options: HostingOptions,
    ) -> Result<Self, NetError> {
        let socket = UdpSocket::bind(("0.0.0.0", port))?;
        let (ask, relay) = (options.ask_router, options.relay);
        let ways = Ways::held(port, code.clone(), ask, relay, (room, relay_key(&code)));
        Self::over(socket, &code, Side::Host(Box::new(ways)))
    }

    /// Goes to the friend whose `invite` it is.
    ///
    /// # Errors
    ///
    /// When there is no socket to be had. That nobody answers is found by waiting.
    pub fn join(invite: &Invite) -> Result<Self, NetError> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        let knock = match invite.relay() {
            Some((relay, room)) => Some(Knock::new(socket.try_clone()?, relay, room)),
            None => None,
        };
        let ways = invite.addresses();
        Self::over(socket, invite.code(), Side::Guest { ways, knock })
    }

    fn over(socket: UdpSocket, code: &JoinCode, side: Side) -> Result<Self, NetError> {
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            cipher: XChaCha20Poly1305::new(&code.key_for(b"gizmo-net rollback 2").into()),
            side,
            me: generate_random_bytes(),
            peer: None,
            to: None,
            polled: Instant::now(),
        })
    }

    /// What to send the friend: `None` for the first moments, while the router and the relay are asked,
    /// and always on the friend's side. [`poll`](Transport::poll) moves it on.
    #[must_use]
    pub fn invite(&self) -> Option<&Invite> {
        match &self.side {
            Side::Host(ways) => ways.invite(),
            Side::Guest { .. } => None,
        }
    }

    /// Who can come; the friend's side, who has been invited, is told [`Reach::Internet`].
    #[must_use]
    pub fn reach(&self) -> Reach {
        match &self.side {
            Side::Host(ways) => ways.reach(),
            Side::Guest { .. } => Reach::Internet,
        }
    }

    /// Whether the friend has been heard.
    #[must_use]
    pub fn has_met(&self) -> bool {
        self.peer.is_some()
    }

    /// The byte each side's datagrams are bound to, so that one's own come back are not the peer's.
    fn role(&self, mine: bool) -> &'static [u8] {
        if matches!(self.side, Side::Host(_)) == mine {
            b"host"
        } else {
            b"guest"
        }
    }

    fn seal(&self, packet: &NetworkPacket) -> Option<Vec<u8>> {
        let mut plain = self.me.to_vec();
        plain.extend(encode_packet(packet).ok()?);
        // Random, and long enough never to come twice.
        let nonce: [u8; NONCE] = generate_random_bytes();
        let what = Payload {
            msg: &plain,
            aad: self.role(true),
        };
        let sealed = self.cipher.encrypt(XNonce::from_slice(&nonce), what);
        let mut out = vec![MARK];
        out.extend_from_slice(&nonce);
        out.extend(sealed.ok()?);
        Some(out)
    }

    fn unseal(&self, datagram: &[u8]) -> Option<([u8; 8], NetworkPacket)> {
        let (nonce, sealed) = datagram
            .strip_prefix(&[MARK])?
            .split_first_chunk::<NONCE>()?;
        let what = Payload {
            msg: sealed,
            aad: self.role(false),
        };
        let plain = self.cipher.decrypt(XNonce::from_slice(nonce), what).ok()?;
        let (who, packet) = plain.split_first_chunk::<8>()?;
        Some((*who, decode_packet(packet).ok()?))
    }

    /// Whether this is the peer's: the first with the invite, until it has been gone a while.
    fn is_the_peers(&mut self, who: [u8; 8], now: Instant) -> bool {
        let theirs = match self.peer {
            Some((peer, heard)) => peer == who || now.duration_since(heard) > GONE,
            None => true,
        };
        if theirs {
            self.peer = Some((who, now));
        }
        theirs
    }
}

impl Transport for InvitedTransport {
    fn send(&mut self, packet: &NetworkPacket) {
        let Some(datagram) = self.seal(packet) else {
            return;
        };
        let lost = self.to.is_none_or(|(_, heard)| heard.elapsed() > QUIET);
        if let Some((at, _)) = self.to {
            let _ = self.socket.send_to(&datagram, at);
        }
        match &mut self.side {
            Side::Host(ways) => ways.send_out(),
            Side::Guest { ways, .. } if lost => {
                for at in ways.iter().filter(|a| self.to.is_none_or(|t| t.0 != **a)) {
                    let _ = self.socket.send_to(&datagram, *at);
                }
            }
            Side::Guest { .. } => {}
        }
    }

    fn poll(&mut self) -> Vec<NetworkPacket> {
        let now = Instant::now();
        let dt = now.duration_since(self.polled).as_secs_f64();
        self.polled = now;
        let lost = self.to.is_none_or(|(_, heard)| heard.elapsed() > QUIET);
        match &mut self.side {
            Side::Host(ways) => ways.update(dt),
            // Again after a silence: the relay may have been started anew, and know nobody.
            Side::Guest { knock: Some(k), .. } if lost => k.update(dt),
            Side::Guest { .. } => {}
        }
        let mut packets = Vec::new();
        let mut buffer = [0u8; 2048];
        // (Bounded: a flood is the next frame's.)
        for _ in 0..1024 {
            let (length, from) = match self.socket.recv_from(&mut buffer) {
                Ok(got) => got,
                Err(e) if e.kind() == ErrorKind::ConnectionReset => continue,
                // A datagram larger than any of ours, as Windows says it.
                Err(e) if e.raw_os_error() == Some(10040) => continue,
                Err(_) => break,
            };
            let Some((who, packet)) = self.unseal(&buffer[..length]) else {
                continue;
            };
            if !self.is_the_peers(who, now) {
                continue;
            }
            match &mut self.to {
                Some((at, heard)) if *at == from => *heard = now,
                Some((_, heard)) if now.duration_since(*heard) <= QUIET => {}
                to => *to = Some((from, now)),
            }
            packets.push(packet);
        }
        packets
    }
}

/// Without the key.
impl std::fmt::Debug for InvitedTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "InvitedTransport(met: {})", self.has_met())
    }
}

#[cfg(test)]
mod tests {
    use super::super::PlayerInput;
    use super::*;

    fn side(code: &JoinCode, host: bool) -> InvitedTransport {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let side = if host {
            Side::Host(Box::new(Ways::to(9, code.clone(), false, None)))
        } else {
            Side::Guest {
                ways: Vec::new(),
                knock: None,
            }
        };
        InvitedTransport::over(socket, code, side).unwrap()
    }

    /// Only the other side of the same invite is understood: not another's, not one's own come back,
    /// not one changed on the way.
    #[test]
    fn only_the_friends_datagrams_are_opened() {
        let code = JoinCode::random();
        let (host, guest) = (side(&code, true), side(&code, false));
        let other = side(&JoinCode::random(), true);
        let packet = NetworkPacket::Input(PlayerInput::empty(7));
        let sent = guest.seal(&packet).unwrap();
        assert!(host.unseal(&sent).is_some_and(|(who, _)| who == guest.me));
        assert!(other.unseal(&sent).is_none());
        assert!(guest.unseal(&sent).is_none());
        for i in 0..sent.len() {
            let mut changed = sent.clone();
            changed[i] ^= 1;
            assert!(host.unseal(&changed).is_none(), "byte {i}");
            assert!(host.unseal(&sent[..i]).is_none());
        }
        assert_ne!(sent, guest.seal(&packet).unwrap());
    }
}
