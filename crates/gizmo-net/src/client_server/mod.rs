//! Authoritative-server (client-server) netcode, built on `renet`.

/// Client-side connection: a renet client bundled with its netcode transport, driven by one
/// `update` / `send_packets` pair per frame.
///
/// Owning both halves together is the point — updating the transport without flushing it, or
/// the reverse, is the usual way a renet integration ends up silently sending nothing.
///
/// In the repository: `server/src/main.rs` is a headless reference server, and
/// `demo/src/bin/kovala.rs` a game with both halves — predicted clients, an authoritative server.
pub mod client;
pub mod clock;
pub mod crowd;
pub mod error;
pub mod interpolation;
pub mod invite;
pub mod link;
pub mod prediction;
pub mod protocol;
pub mod relay;
mod router;
pub mod session;

/// Authoritative server-side connection: a renet server plus its netcode transport, bound to a
/// public address.
///
/// By default it takes 64 clients with `ServerAuthentication::Unsecure` — there is no token exchange
/// and clients pick their own id, so anything reachable from the open internet needs a gate in front:
/// a [`session::JoinCode`] is one ([`server::ServerOptions`]).
/// See [`protocol::PlayerInput::dt`] for the matching caution about trusting client-sent input.
pub mod server;
