//! Wire format: the one envelope every rollback peer sends and receives.
//!
//! Everything that crosses the network is a [`NetworkPacket`] serialized with `bincode`
//! (see `UdpTransport::send_packet`), which encodes the variant as a leading index. So
//! the variant *order* is part of the wire format: appending a variant is safe for old
//! peers' existing traffic, but an old build that receives the new index fails to
//! deserialize and `UdpTransport::poll_events` logs the datagram and drops it. Both peers
//! must therefore run the same build, which [`NetworkPacket::Hello`] checks before a session
//! simulates (`RollbackSession::handshake`). Separately, the enum
//! carries `#[non_exhaustive]` from the workspace-wide 1.0 semver pass (adding a variant must
//! not break downstream crates), so downstream `match`es need a wildcard arm.
//!
//! `Hello`, `Inputs`, `Leave`, `Resume`, `Want` and `Past` are driven by this crate, and an `Input` is understood. Nothing here emits a `Ping`, answers one
//! with a `Pong`, or acts on a `FullState`: those variants exist so an application (or a
//! future resync path) can carry them over the same socket.

use super::input_buffer::PlayerInput;
use super::snapshot::PhysicsStateSnapshot;
use serde::{Deserialize, Serialize};

/// The envelope wrapping everything sent over the network.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub enum NetworkPacket {
    /// One tick's input and nothing else. [`RollbackSession`](super::RollbackSession) sends
    /// [`Inputs`](Self::Inputs), and takes one of these in its turn.
    Input(PlayerInput),

    /// For measuring the latency between the two machines.
    Ping {
        /// The sender's clock reading when the ping left, to be echoed back verbatim in
        /// the matching [`NetworkPacket::Pong`]; subtracting it from the sender's clock
        /// on arrival of the pong gives the round trip.
        ///
        /// The unit is whatever the application stamps — nothing in this crate writes or
        /// interprets it, so both peers must agree on a scale (milliseconds is the usual
        /// choice). It is *not* a simulation tick and has no relation to
        /// [`PlayerInput::tick`].
        timestamp: u64,
    },

    /// Ping'e verilen cevap.
    Pong {
        /// The originating [`NetworkPacket::Ping`]'s `timestamp`, copied through
        /// unchanged. A responder that re-stamps it with its own clock makes the
        /// round-trip measurement meaningless, and worse, silently so — the two peers'
        /// clocks share no epoch.
        timestamp: u64,
    },

    /// Rarely — when the game desyncs badly, or a new player joins the room — the whole scene
    /// is sent.
    FullState(PhysicsStateSnapshot),

    /// A session's opening: what a peer must agree with before the two simulate together. Sent
    /// until the peer answers it, so a lost one — or a lost answer — is sent again. Appended last,
    /// so the variants before it keep their wire index.
    Hello {
        /// [`ROLLBACK_PROTOCOL`] of the sender's build.
        protocol: u32,
        /// The sender's own player id — the receiver's `remote_id`.
        player: u32,
        /// The id the sender plays against — the receiver's `local_id`.
        expects: u32,
        /// The sender's world as it starts — its state, its settings and the tick length
        /// (`PhysicsWorld::state_hash`, `PhysicsWorld::settings_hash`, `fixed_dt`) — hashed
        /// together, in that order. Equal on two peers that will step alike.
        world: u64,
        /// Whether this answers the peer's own opening. One that does not is answered; one that
        /// does is not, and tells its receiver that its own has arrived.
        answer: bool,
    },

    /// The packet sent every tick, and while waiting: the inputs the peer has not said it has, and
    /// how far this one has the peer's.
    Inputs {
        /// Which session sent it, drawn at random when it was made: a peer that was started again
        /// is not the one the match was with.
        run: u64,
        /// The sender has the receiver's inputs for every tick before this one.
        ack: u64,
        /// The sender's inputs from the first the receiver has not acknowledged, tick by tick.
        inputs: Vec<PlayerInput>,
        /// A tick whose start can no longer change for the sender, and its state there, hashed.
        checked: Option<(u64, u64)>,
    },

    /// The sender has left the match ([`RollbackSession::leave`](super::RollbackSession::leave)).
    Leave {
        /// The `run` of its [`Inputs`](Self::Inputs).
        run: u64,
    },

    /// To a peer that was started again, from one that kept the match
    /// ([`RollbackSession::allow_rejoin`](super::RollbackSession::allow_rejoin)): it goes on. Sent for
    /// each packet of the peer's that shows it does not know.
    Resume {
        /// The sender's `run`.
        run: u64,
        /// The `run` of the peer that is told; it goes on as the one after it.
        to: u64,
        /// The first tick whose inputs are not both known: where the match goes on from.
        tick: u64,
    },

    /// A returning peer's asking for the inputs before [`Resume::tick`](Self::Resume::tick).
    Want {
        /// The `run` it goes on under.
        run: u64,
        /// The first ticks of the [`Past`](Self::Past)s it wants.
        first: Vec<u64>,
    },

    /// What was asked for with [`Want`](Self::Want).
    Past {
        /// The sender's `run`.
        run: u64,
        /// The tick of the first.
        first: u64,
        /// Tick by tick the sender's input, then the receiver's: buttons, stick x, stick y.
        inputs: Vec<[(u32, i8, i8); 2]>,
    },
}

/// The rollback wire's version, carried in [`NetworkPacket::Hello`]. Raised whenever a packet's
/// encoding changes, so two builds that would misread each other say so at the start instead of
/// dropping each other's datagrams.
pub const ROLLBACK_PROTOCOL: u32 = 2;

#[cfg(test)]
mod tests {

    /// bincode 2 with the LEGACY config — the same encoding `rollback::transport` puts on the
    /// wire. Using 2.x's `standard()` default here would round-trip perfectly while testing an
    /// encoding no peer ever sees.
    fn enc<T: serde::Serialize>(v: &T) -> Vec<u8> {
        bincode::serde::encode_to_vec(v, bincode::config::legacy()).unwrap()
    }
    fn dec<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> T {
        bincode::serde::decode_from_slice::<T, _>(bytes, bincode::config::legacy())
            .unwrap()
            .0
    }
    use super::*;
    use crate::rollback::snapshot::EntityState;
    use gizmo_core::Entity;
    use gizmo_math::{Quat, Vec3};

    #[test]
    fn input_packet_roundtrips() {
        let inp = PlayerInput {
            tick: 123,
            buttons: 0b1010,
            joystick_x: -12,
            joystick_y: 34,
        };
        let bytes = enc(&NetworkPacket::Input(inp));
        match dec::<NetworkPacket>(&bytes) {
            NetworkPacket::Input(back) => assert_eq!(back, inp),
            other => panic!("Input bekleniyordu, gelen {other:?}"),
        }
    }

    // Ping ve Pong ayrı varyantlar: zarf, timestamp'i koruyarak ve varyantı KARIŞTIRMADAN
    // tur-gidiş yapmalı (gecikme ölçümü buna dayanır).
    #[test]
    fn ping_and_pong_roundtrip_without_variant_confusion() {
        let ping_bytes = enc(&NetworkPacket::Ping { timestamp: 9 });
        match dec::<NetworkPacket>(&ping_bytes) {
            NetworkPacket::Ping { timestamp } => assert_eq!(timestamp, 9),
            other => panic!("Ping bekleniyordu, gelen {other:?}"),
        }
        let pong_bytes = enc(&NetworkPacket::Pong { timestamp: 9 });
        match dec::<NetworkPacket>(&pong_bytes) {
            NetworkPacket::Pong { timestamp } => assert_eq!(timestamp, 9),
            other => panic!("Pong bekleniyordu, gelen {other:?}"),
        }
    }

    // FullState, iç içe PhysicsStateSnapshot'ı (EntityState listesi dahil) korumalı.
    #[test]
    fn full_state_packet_roundtrips_nested_snapshot() {
        let mut snap = PhysicsStateSnapshot {
            tick: 55,
            ..Default::default()
        };
        snap.states.push(EntityState {
            entity: Entity::INVALID,
            position: Vec3::new(1.0, -2.0, 3.0),
            rotation: Quat::IDENTITY,
            linear_velocity: Vec3::new(0.5, 0.0, -0.5),
            angular_velocity: Vec3::ZERO,
            is_sleeping: true,
        });

        let bytes = enc(&NetworkPacket::FullState(snap));
        match dec::<NetworkPacket>(&bytes) {
            NetworkPacket::FullState(back) => {
                assert_eq!(back.tick, 55);
                assert_eq!(back.states.len(), 1);
                assert_eq!(back.states[0].position, Vec3::new(1.0, -2.0, 3.0));
                assert_eq!(back.states[0].linear_velocity, Vec3::new(0.5, 0.0, -0.5));
                assert!(back.states[0].is_sleeping);
            }
            other => panic!("FullState bekleniyordu, gelen {other:?}"),
        }
    }
}
