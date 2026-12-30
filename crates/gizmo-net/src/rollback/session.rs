//! The end-to-end P2P rollback session (phase 3).
//!
//! `RollbackSession` joins deterministic physics (`PhysicsWorld` plus phase 2/3's `state_hash` /
//! `snapshot` / `restore_snapshot`) to a network transport and drives the full GGPO-style
//! rollback loop: send the local input → receive remote inputs → on a misprediction, roll back
//! and re-simulate → advance. The transport is ABSTRACT (the `Transport` trait):
//!   * `UdpTransport` — a real network (P2P UDP),
//!   * `LoopbackTransport` — an in-memory paired channel (with lag and packet-loss simulation),
//!     for deterministic tests in CI.

use super::input_buffer::{InputBuffer, PlayerInput};
use super::packet::{NetworkPacket, ROLLBACK_PROTOCOL};
use super::rejoin::{self, Kept, Return};
use gizmo_math::{Quat, Vec3};
use gizmo_physics_core::BodyHandle;
use gizmo_physics_rigid::{PhysicsWorld, WorldSnapshot};
use std::collections::{BTreeMap, HashMap};

/// The network transport abstraction — real UDP and the test loopback run the same session
/// code.
pub trait Transport {
    /// Hands one packet to the network, best effort. Delivery, ordering and uniqueness
    /// are all unguaranteed and failures are not reported back to the caller — by design:
    /// [`RollbackSession`] sends every input again until the peer says that it has it.
    ///
    /// Implementations must not block; this runs inline in the fixed-step loop. The
    /// `UdpTransport` impl folds send errors into a `tracing::warn!`, and while its
    /// `remote_addr` is still `None` (no peer known yet) it discards the packet without
    /// even that — a session started before the peer is known simply loses its opening
    /// ticks, which the resend window then papers over.
    fn send(&mut self, packet: &NetworkPacket);

    /// Drains everything that has arrived since the last call and returns it in arrival
    /// order; an empty `Vec` means nothing was waiting. Must never block — a poll that
    /// waits for the peer stalls the simulation and defeats the point of rollback.
    ///
    /// Each packet is yielded exactly once; a second poll will not repeat it.
    /// [`RollbackSession::advance`] calls this exactly once per tick, so poll cadence
    /// *is* the tick rate — [`LoopbackTransport`] leans on that and uses the poll count
    /// itself as the clock for its lag simulation.
    fn poll(&mut self) -> Vec<NetworkPacket>;
}

/// A game that learns only from its menu what it plays over — an invite, the machine's own second
/// player — has one session type for all of them: `RollbackSession<Box<dyn Transport + Send + Sync>>`.
impl<T: Transport + ?Sized> Transport for Box<T> {
    fn send(&mut self, packet: &NetworkPacket) {
        (**self).send(packet);
    }
    fn poll(&mut self) -> Vec<NetworkPacket> {
        (**self).poll()
    }
}

// UdpTransport'u trait'e bağla (gerçek ağ yolu).
impl Transport for super::transport::UdpTransport {
    fn send(&mut self, packet: &NetworkPacket) {
        if let Err(e) = self.send_packet(packet) {
            tracing::warn!(error = ?e, "UDP paket gönderimi başarısız (rollback oturumu)");
        }
    }
    fn poll(&mut self) -> Vec<NetworkPacket> {
        self.poll_events().into_iter().map(|(_addr, p)| p).collect()
    }
}

/// A paired in-memory transport. `pair(lag, drop_modulo)` returns the two ends. `lag` is the
/// delivery delay in polls; `drop_modulo` drops every Nth sent packet (0 = no loss). To survive
/// packet loss, the session re-sends its recent inputs.
///
/// Built for the deterministic tests, and also what a game uses for two players on one machine
/// over a simulated link (`itis` does). It is `Send + Sync`, so a session over it can be a
/// `World` resource; until 2026-11-03 its queues were `Rc<RefCell<_>>` and it could not.
#[derive(Debug)]
pub struct LoopbackTransport {
    inbox: LoopbackQueue,
    outbox: LoopbackQueue,
    lag: u32,
    drop_modulo: u32,
    sent: u32,
}

type LoopbackQueue =
    std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<(u32, NetworkPacket)>>>;

/// The queue, even if a thread panicked holding it — a test transport has nothing to protect.
fn lock_queue(
    q: &LoopbackQueue,
) -> std::sync::MutexGuard<'_, std::collections::VecDeque<(u32, NetworkPacket)>> {
    q.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl LoopbackTransport {
    /// Builds two connected endpoints: whatever one sends, the *other* polls. Each
    /// endpoint is one-directional — a sender never receives its own packets — and both
    /// are created with the same `lag` / `drop_modulo` settings, so the simulated link is
    /// symmetric.
    ///
    /// `lag` is counted in **`poll()` calls on the receiving endpoint**, not seconds and
    /// not ticks: with `lag = 2` a packet first surfaces on the receiver's third poll.
    /// Since [`RollbackSession`] polls exactly once per tick, inside a session that does
    /// amount to "N ticks of latency".
    ///
    /// `drop_modulo` discards every Nth packet **sent by that endpoint** (counted from 1,
    /// tracked per endpoint); `0` disables loss entirely. Packets that survive keep their
    /// send order.
    ///
    /// Deterministic by construction — no RNG, no wall clock — which is what lets the
    /// convergence test assert exact `state_hash` equality against a ground-truth run
    /// under lag *and* loss — as long as both ends are driven in a fixed order. Not a network:
    /// both ends live in one process.
    pub fn pair(lag: u32, drop_modulo: u32) -> (Self, Self) {
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};
        let a = Arc::new(Mutex::new(VecDeque::new()));
        let b = Arc::new(Mutex::new(VecDeque::new()));
        (
            Self {
                inbox: a.clone(),
                outbox: b.clone(),
                lag,
                drop_modulo,
                sent: 0,
            },
            Self {
                inbox: b,
                outbox: a,
                lag,
                drop_modulo,
                sent: 0,
            },
        )
    }
}

impl Transport for LoopbackTransport {
    fn send(&mut self, packet: &NetworkPacket) {
        self.sent += 1;
        if self.drop_modulo != 0 && self.sent.is_multiple_of(self.drop_modulo) {
            return; // paket kaybı simülasyonu
        }
        lock_queue(&self.outbox).push_back((self.lag, packet.clone()));
    }
    fn poll(&mut self) -> Vec<NetworkPacket> {
        let mut ready = Vec::new();
        let mut q = lock_queue(&self.inbox);
        let mut keep = std::collections::VecDeque::with_capacity(q.len());
        while let Some((d, p)) = q.pop_front() {
            if d == 0 {
                ready.push(p);
            } else {
                keep.push_back((d - 1, p));
            }
        }
        *q = keep;
        ready
    }
}

/// The game-specific callback type that applies one player's input to the physics.
pub type ApplyInput = dyn Fn(&mut PhysicsWorld, u32, &PlayerInput);

/// [`ApplyInput`] for a session that carries game state `S` ([`RollbackSession::with_state`]):
/// it may read and change that state too.
pub type ApplyInputWith<'a, S> = dyn Fn(&mut PhysicsWorld, &mut S, u32, &PlayerInput) + 'a;

/// A game rule run after every physics step of a session with state `S` — the forward step and
/// every step of a re-simulation alike — so what it decides (a goal, a round's end) is rolled
/// back and decided again with everything else.
pub type StepRule<'a, S> = dyn Fn(&mut PhysicsWorld, &mut S) + 'a;

/// Where a session's opening stands: what [`RollbackSession::handshake`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Handshake {
    /// The peer's [`NetworkPacket::Hello`] has not arrived yet.
    Waiting,
    /// The peer runs the same wire, mirrors the player ids, and starts from the same world with
    /// the same settings and tick length.
    Agreed,
    /// The peer's opening disagreed; the session will not simulate with it.
    Refused(Mismatch),
}

/// Why a peer's opening was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Mismatch {
    /// Its build speaks another version of the wire ([`ROLLBACK_PROTOCOL`]).
    Protocol {
        /// This build's.
        ours: u32,
        /// The peer's.
        theirs: u32,
    },
    /// The player ids do not mirror: a peer playing `(local 0, remote 1)` needs one playing
    /// `(local 1, remote 0)`.
    Players {
        /// This session's `(local_id, remote_id)`.
        ours: (u32, u32),
        /// The peer's `(local_id, remote_id)`.
        theirs: (u32, u32),
    },
    /// The worlds would not step alike: a different start, a different setting (a substep rate,
    /// a gravity, a solver's iterations, a body's mass or shape), or a different tick length.
    World {
        /// This peer's hash ([`NetworkPacket::Hello::world`]).
        ours: u64,
        /// The peer's.
        theirs: u64,
    },
}

/// How far a rollback moved a body: from where the wrong guess had it to where it is, both at the
/// tick the session had reached. What [`RollbackSession::corrections`] reports.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Correction {
    /// The body.
    pub body: BodyHandle,
    /// Its place now less its place as guessed.
    pub position: Vec3,
    /// The turn from its rotation as guessed to its rotation now.
    pub rotation: Quat,
}

/// Two peers that no longer simulate the same match: what [`RollbackSession::desync`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Desync {
    /// The first tick compared whose start was not the same. They parted at most
    /// [`RollbackSession::CHECK_EVERY`] ticks before it.
    pub tick: u64,
    /// This peer's hash of it.
    pub ours: u64,
    /// The other's.
    pub theirs: u64,
}

/// The most inputs in one packet: a datagram of about a kilobyte, which no link splits.
const INPUTS_AT_ONCE: u64 = 72;

/// A two-player deterministic rollback session (PhysicsWorld is the authoritative state).
///
/// `S` is the game's own state — a score, a round, a timer — kept and rolled back with the
/// physics ([`with_state`](Self::with_state)); it is `()` for a session made with
/// [`new`](Self::new).
pub struct RollbackSession<T: Transport, S = ()> {
    /// The authoritative simulation state. Public so gameplay and rendering can read it
    /// (and so it can be seeded before the first tick), but [`RollbackSession::advance`]
    /// may rewind and re-simulate it in place — anything read out of it belongs to a
    /// *predicted* frontier and can change retroactively once the remote input for that
    /// tick lands.
    ///
    /// Bodies may be added and removed from the input and the rule callbacks: a rollback over a
    /// throw takes the body away again. Rows move when one is removed, so look a body up by its
    /// handle, and keep the counter new handles are made from in [`state`](Self::state), where it
    /// is rolled back too.
    pub world: PhysicsWorld,

    /// The game's own state, snapshotted with the world at the start of every tick and restored
    /// with it on a rollback. Like [`world`](Self::world) it is the predicted frontier: read it
    /// to draw, and expect it to change retroactively.
    ///
    /// **Why it exists.** The session only kept the `PhysicsWorld`, so a score had to live
    /// outside it — and a goal scored on a prediction that a late input then undid stayed
    /// counted: the ball was back in play, the point was still on the board.
    pub state: S,

    /// Ticks simulated so far, and therefore the tick `advance` will simulate next.
    /// Starts at 0 and increments once per `advance`, after the step.
    ///
    /// A rollback never moves it backwards: re-simulation replays *up to* this tick
    /// rather than rewinding the frontier, so the counter is monotonic. Ticks, not
    /// seconds — simulated time is `tick * fixed_dt`. Nor is it a shared clock: each peer
    /// advances its own and [`advance`](Self::advance) never stalls waiting for remote input
    /// (it predicts instead), so two peers' tick counters drift apart in wall time unless the
    /// game drives the session with [`try_advance`](Self::try_advance), which holds the one
    /// that is ahead.
    pub tick: u64,
    transport: T,
    local_id: u32,
    remote_id: u32,
    local_buf: InputBuffer,
    remote_buf: InputBuffer,
    /// Per tick, the complete state as it was at the START of that tick (for rollback).
    snaps: HashMap<u64, (WorldSnapshot, S)>,
    max_rollback: u64,
    fixed_dt: f32,
    /// The remote inputs of every tick before this one have arrived. They are taken in order only,
    /// so nothing past it has: a hole would be guessed at for good.
    remote_next: u64,
    /// The peer has the local inputs of every tick before this one.
    peer_has: u64,
    /// This session's [`NetworkPacket::Inputs::run`], and the peer's once heard.
    run: u64,
    peer_run: Option<u64>,
    /// The peer left, or was started again.
    peer_left: bool,
    /// Polls since the peer was last heard.
    silence: u64,
    /// The state at the start of every [`CHECK_EVERY`](Self::CHECK_EVERY)th tick, hashed: this
    /// peer's (rewritten when it is simulated again), and those the other has sent.
    hashes: BTreeMap<u64, u64>,
    their_hashes: BTreeMap<u64, u64>,
    hash_state: Option<fn(&S) -> u64>,
    desync: Option<Desync>,
    /// The earliest past tick whose remote input contradicted the prediction, gathered by
    /// [`poll_remote`](Self::poll_remote) and consumed by the next [`advance`](Self::advance).
    pending_rollback: Option<u64>,
    /// Ticks the last [`advance`](Self::advance) simulated again, and what that moved.
    rolled_back: u64,
    corrections: Vec<Correction>,
    /// This peer's world as it starts, hashed ([`NetworkPacket::Hello::world`]) — on first use, as
    /// the world may be seeded after the session is made, before its first tick.
    start: Option<u64>,
    handshake: Handshake,
    /// Whether the peer has answered this peer's opening, so it has it.
    answered: bool,
    /// What a peer that comes back needs, if one may ([`allow_rejoin`](Self::allow_rejoin)).
    rejoin: Option<Kept>,
    /// The world and the state as they started, to come back from.
    origin: Option<(WorldSnapshot, S)>,
    /// This side has come back, and is catching up.
    back: Option<Return>,
}

impl<T: Transport> RollbackSession<T> {
    /// A session with no game state of its own — [`with_state`](Self::with_state) with `()`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        world: PhysicsWorld,
        transport: T,
        local_id: u32,
        remote_id: u32,
        max_rollback: u64,
        fixed_dt: f32,
    ) -> Self {
        Self::with_state(
            world,
            (),
            transport,
            local_id,
            remote_id,
            max_rollback,
            fixed_dt,
        )
    }
}

impl<T: Transport, S: Clone> RollbackSession<T, S> {
    /// Wraps an already-populated `world`, the game's starting `state` and a transport into a
    /// session that starts at tick 0. `state` is snapshotted and restored with the world.
    ///
    /// Both peers must start from **bit-identical** worlds (same bodies, added in the
    /// same order, same settings, same `fixed_dt`). The session's opening checks that before it
    /// simulates ([`handshake`](Self::handshake)), and refuses a peer that differs. `local_id` / `remote_id` are opaque tags passed straight through
    /// to the [`ApplyInput`] callback, and the two peers must mirror them: if A is
    /// `(0, 1)`, B is `(1, 0)`.
    ///
    /// `max_rollback` is a count of **ticks** of snapshot history (at 60 Hz, `120` ≈ 2 s).
    /// It is the hard limit on how late a corrected remote input may arrive: a
    /// misprediction older than the window has no snapshot left to rewind to, so
    /// `advance` can only log it and keep going, and [`desync`](Self::desync) will say so.
    /// [`try_advance`](Self::try_advance) never lets it come to that. It is
    /// also the memory knob, since one full `WorldSnapshot` (all transforms, velocities,
    /// rigid bodies, the contact warm-start cache and every joint) is retained per tick
    /// in the window.
    ///
    /// `fixed_dt` is **seconds of simulated time per tick**, handed straight to
    /// `PhysicsWorld::step`. The world sub-steps it internally at its substep rate
    /// (`PhysicsWorld::with_substep_rate`, 240 Hz by default) and carries the
    /// remainder in an accumulator that is itself part of the snapshot, so a `dt` that is
    /// not a whole multiple of 1/240 s still rewinds exactly.
    ///
    /// Input history is sized to `max(2 * max_rollback + 16, 64)` ticks so it always outlives
    /// the snapshot window — an input can never expire while a snapshot that needs it is
    /// still around.
    ///
    /// Inputs are applied in **player-id order** on both peers, whichever is local, so a rule
    /// that depends on order (one player's restart clearing a state the other's input reads)
    /// comes out the same on both. It used to be local-first, which is opposite orders on the
    /// two peers.
    #[allow(clippy::too_many_arguments)]
    pub fn with_state(
        world: PhysicsWorld,
        state: S,
        transport: T,
        local_id: u32,
        remote_id: u32,
        max_rollback: u64,
        fixed_dt: f32,
    ) -> Self {
        tracing::info!(
            local_id,
            remote_id,
            max_rollback,
            fixed_dt,
            "P2P rollback oturumu oluşturuldu"
        );
        // Behind the tick as far as a rollback goes; ahead of it as far as a peer may be, and on
        // the local side what it may not have acknowledged yet.
        let cap = (max_rollback as usize * 2 + 16).max(64);
        Self {
            world,
            state,
            tick: 0,
            transport,
            local_id,
            remote_id,
            local_buf: InputBuffer::new(local_id, cap),
            remote_buf: InputBuffer::new(remote_id, cap),
            snaps: HashMap::new(),
            max_rollback,
            fixed_dt,
            remote_next: 0,
            peer_has: 0,
            run: {
                use std::hash::{BuildHasher as _, Hasher as _};
                std::collections::hash_map::RandomState::new()
                    .build_hasher()
                    .finish()
            },
            peer_run: None,
            peer_left: false,
            silence: 0,
            hashes: BTreeMap::new(),
            their_hashes: BTreeMap::new(),
            hash_state: None,
            desync: None,
            pending_rollback: None,
            rolled_back: 0,
            corrections: Vec::new(),
            start: None,
            handshake: Handshake::Waiting,
            answered: false,
            rejoin: None,
            origin: None,
            back: None,
        }
    }

    /// Lets a peer whose game was closed come back to the match. Both sides call it, before the first
    /// tick; the opening refuses a peer that did not.
    ///
    /// The one who comes back makes a session as at the start — the same world, state and player ids,
    /// over a transport that reaches the same peer (an [`InvitedTransport`](super::InvitedTransport) by
    /// the same invite does) — and finds the match going on: its [`try_advance`](Self::try_advance)
    /// plays what has been played, a second of it a call, and then goes on from where the two were.
    /// Until then it returns `false` and [`catching_up`](Self::catching_up) says how far it is. The one
    /// who stayed waits meanwhile ([`peer_returning`](Self::peer_returning)), as for any silence.
    ///
    /// It keeps every input of the match, sixteen bytes a tick: 3.5 MB for an hour at 60 Hz. A peer that
    /// [left](Self::leave) does not come back.
    ///
    /// **Why it exists.** A crash or a closed window ended the match for both.
    pub fn allow_rejoin(&mut self) {
        self.rejoin.get_or_insert_with(Kept::default);
    }

    /// While this side, started again, plays what it has missed: the tick it is at, and the one the
    /// match goes on from. The world is a past one until then: nothing to be drawn or heard.
    pub fn catching_up(&self) -> Option<(u64, u64)> {
        self.back.as_ref().map(|b| (self.tick, b.to))
    }

    /// Whether the peer was started again and is catching up.
    pub fn peer_returning(&self) -> bool {
        self.rejoin.as_ref().is_some_and(|k| k.returning.is_some())
    }

    /// Writes down the ticks that both players' inputs are now known for.
    fn write_down(&mut self) {
        let settled = self.remote_next.min(self.tick);
        let kept = self.kept();
        let Some(rejoin) = &mut self.rejoin else {
            return;
        };
        for t in rejoin.past.len() as u64..settled {
            if t + kept <= self.tick.max(self.remote_next) {
                // Only the plain `advance`, which never waits, gets this far.
                tracing::warn!("the match has run too far apart for the peer to come back to it");
                self.rejoin = None;
                return;
            }
            let both = [&self.local_buf, &self.remote_buf];
            rejoin
                .past
                .push(both.map(|b| rejoin::brief(b.get_or_predict(t))));
        }
    }

    /// The peer sends under a run that is not the one the match is with. Whether that is dealt with: a
    /// game that is over, or one started again that may come back.
    fn another_run(&mut self, run: u64) -> bool {
        self.write_down();
        let settled = self.remote_next.min(self.tick);
        let Some(rejoin) = &mut self.rejoin else {
            return false;
        };
        if rejoin.returning != Some(run) {
            if rejoin.gone.contains(&run) {
                return true;
            }
            tracing::info!(
                settled,
                "the rollback peer was started again; the match goes on"
            );
            rejoin.gone.extend(self.peer_run);
            rejoin.gone.push(run);
            rejoin.returning = Some(run);
            // Both were started again, one after the other: what this side has caught up with is what
            // is left of the match.
            self.back = None;
            self.peer_run = Some(rejoin::goes_on_as(run));
            // What it sent and will not have sent: an input for a tick this side has not reached.
            self.remote_next = settled;
            self.peer_has = settled;
        }
        self.silence = 0;
        self.transport.send(&NetworkPacket::Resume {
            run: self.run,
            to: run,
            tick: settled,
        });
        true
    }

    /// The match this session thought was starting has been going on: back to the start, to play it.
    fn come_back(&mut self, peer: u64, to: u64) {
        let Some((world, state)) = self.origin.clone() else {
            return;
        };
        tracing::info!(to, "the match goes on; catching up");
        self.world.restore_snapshot(&world);
        self.state = state;
        self.run = rejoin::goes_on_as(self.run);
        self.peer_run = Some(peer);
        (self.tick, self.remote_next, self.peer_has) = (0, 0, 0);
        let cap = self.kept() as usize;
        self.local_buf = InputBuffer::new(self.local_id, cap);
        self.remote_buf = InputBuffer::new(self.remote_id, cap);
        self.snaps.clear();
        self.hashes.clear();
        self.their_hashes.clear();
        self.pending_rollback = None;
        self.rejoin = Some(Kept::default());
        self.back = Some(Return::new(to));
    }

    /// Plays what has come of the match so far. `true` for a call this was the work of, the last one too:
    /// the input it was given is of a player who had not seen the match yet.
    fn catch_up(&mut self, apply: &ApplyInputWith<'_, S>, rule: &StepRule<'_, S>) -> bool {
        if self.back.is_none() {
            return false;
        }
        self.receive();
        self.rolled_back = 0;
        self.corrections.clear();
        for _ in 0..rejoin::AT_ONCE {
            let t = self.tick;
            let Some(back) = self.back.as_mut().filter(|b| t < b.to) else {
                break;
            };
            let Some([theirs, mine]) = back.inputs(t) else {
                return true;
            };
            let (local, remote) = (rejoin::whole(t, mine), rejoin::whole(t, theirs));
            self.local_buf.insert(local);
            self.remote_buf.insert(remote);
            self.hash_start(t);
            self.simulate_tick(t, &local, &remote, apply, rule);
            self.tick = t + 1;
            (self.remote_next, self.peer_has) = (self.tick, self.tick);
            self.write_down();
        }
        if self.back.as_ref().is_some_and(|b| self.tick >= b.to) {
            tracing::info!(tick = self.tick, "caught up");
            self.back = None;
        }
        true
    }

    /// Where the session's opening stands. Each peer sends a [`NetworkPacket::Hello`] — its wire
    /// version, its player ids, and a hash of its world as it starts (the state, the settings
    /// none of a snapshot carries, and the tick length) — until the other answers it, and checks
    /// the other's against its own. The hash is taken at the session's first poll or tick: seed
    /// [`world`](Self::world) before that.
    ///
    /// **Why it exists.** Both peers must start from bit-identical worlds stepped alike, and
    /// nothing checked: two peers with a different substep rate, gravity or solver setting, or
    /// with player ids that did not mirror, started together and drifted apart with nothing to
    /// say why, their `state_hash` never meeting.
    ///
    /// [`try_advance`](Self::try_advance) holds until [`Handshake::Agreed`]. The plain
    /// [`advance`](Self::advance) predicts on while [`Handshake::Waiting`], as it predicts the
    /// peer's inputs, and stops simulating once [`Handshake::Refused`].
    pub fn handshake(&self) -> Handshake {
        self.handshake
    }

    /// This peer's opening, or its answer to the other's.
    fn opening(&mut self, answer: bool) -> NetworkPacket {
        let (world, fixed_dt, rejoin) = (&self.world, self.fixed_dt, self.rejoin.is_some());
        if rejoin && self.origin.is_none() {
            self.origin = Some((world.snapshot(), self.state.clone()));
        }
        let start = *self.start.get_or_insert_with(|| {
            use std::hash::Hasher as _;
            let mut h = std::collections::hash_map::DefaultHasher::new();
            h.write_u64(world.state_hash());
            h.write_u64(world.settings_hash());
            h.write_u32(fixed_dt.to_bits());
            if rejoin {
                h.write(b"rejoin");
            }
            h.finish()
        });
        NetworkPacket::Hello {
            protocol: ROLLBACK_PROTOCOL,
            player: self.local_id,
            expects: self.remote_id,
            world: start,
            answer,
        }
    }

    /// The peer's opening against this one's, which it is answered with unless it is an answer
    /// itself. Answered whatever it says, and every time: the peer repeats it until it hears, and a
    /// peer that is refused has to be told why as much as one that agrees.
    fn heard(&mut self, (protocol, player, expects): (u32, u32, u32), world: u64, answer: bool) {
        let mine = self.opening(true);
        if answer {
            self.answered = true;
        } else {
            self.transport.send(&mine);
        }
        let NetworkPacket::Hello { world: ours, .. } = mine else {
            return;
        };
        if self.handshake != Handshake::Waiting {
            return;
        }
        self.handshake = if protocol != ROLLBACK_PROTOCOL {
            Handshake::Refused(Mismatch::Protocol {
                ours: ROLLBACK_PROTOCOL,
                theirs: protocol,
            })
        } else if (player, expects) != (self.remote_id, self.local_id) {
            Handshake::Refused(Mismatch::Players {
                ours: (self.local_id, self.remote_id),
                theirs: (player, expects),
            })
        } else if world != ours {
            Handshake::Refused(Mismatch::World {
                ours,
                theirs: world,
            })
        } else {
            Handshake::Agreed
        };
        match self.handshake {
            Handshake::Refused(why) => tracing::error!(
                ?why,
                "the rollback peer will not step alike; the session stops"
            ),
            _ => tracing::info!(
                local_id = self.local_id,
                remote_id = self.remote_id,
                "rollback peers agree"
            ),
        }
    }

    /// How many ticks this peer has simulated past the newest input it has from the other one:
    /// `tick - (newest remote tick + 1)`, or `tick` before anything has arrived.
    ///
    /// **Why it exists.** The session never waits for the peer — it predicts — so nothing kept
    /// two peers' clocks together: one that started 150 ticks earlier stayed 150 ticks ahead
    /// for good, every remote input reached it 150 ticks late, past a 120-tick rollback window,
    /// and the two never agreed again. In steady play this hovers around the one-way lag in
    /// ticks; a peer far ahead of that should wait — [`try_advance`](Self::try_advance) does.
    pub fn frames_ahead(&self) -> u64 {
        self.tick.saturating_sub(self.remote_next)
    }

    /// How often the two peers compare states, in ticks.
    pub const CHECK_EVERY: u64 = 30;

    /// The first tick at which the two peers were found not to simulate the same match, if one was.
    /// They compare the state at the start of every [`CHECK_EVERY`](Self::CHECK_EVERY)th tick once
    /// both have every input before it: the physics, and the game's own with
    /// [`hash_state_with`](Self::hash_state_with).
    ///
    /// **Why it exists.** Nothing said so. Each peer went on alone, and the players each saw
    /// themselves win. There is no way back from it here: a game ends the match and says why.
    pub fn desync(&self) -> Option<Desync> {
        self.desync
    }

    /// Has [`desync`](Self::desync) compare the game's own state too, by what `hash` makes of it.
    /// Both peers must, or neither.
    pub fn hash_state_with(&mut self, hash: fn(&S) -> u64) {
        self.hash_state = Some(hash);
    }

    /// How many polls it is since the peer was last heard: one a call of
    /// [`try_advance`](Self::try_advance), [`advance`](Self::advance) or
    /// [`poll_remote`](Self::poll_remote), so ticks for a game that calls one each tick. A peer
    /// sends on each of them, waiting or not: a few is lag, a second's worth is a link that is down.
    /// The match goes on if it comes back.
    pub fn silence(&self) -> u64 {
        self.silence
    }

    /// Whether the peer [left](Self::leave), or was started again and is in another match (unless it
    /// [may come back](Self::allow_rejoin)).
    /// [`try_advance`](Self::try_advance) holds from then on.
    pub fn peer_left(&self) -> bool {
        self.peer_left
    }

    /// Tells the peer that this side is leaving, so that it need not wait out a silence. Best
    /// effort: sent a few times over, not acknowledged.
    pub fn leave(&mut self) {
        for _ in 0..3 {
            self.transport.send(&NetworkPacket::Leave { run: self.run });
        }
    }

    /// The bodies the last [`advance`](Self::advance) found elsewhere than guessed, before it
    /// simulated its own tick; empty when it did not roll back.
    ///
    /// A picture drawn at the corrected place jumps. Drawn at the place it was and let go of the
    /// difference over a few frames it does not, and only the session knows the difference: outside
    /// it, a correction and a tick's own movement are one step. A body added or removed by the
    /// rollback is not here.
    pub fn corrections(&self) -> &[Correction] {
        &self.corrections
    }

    /// How many ticks the last [`advance`](Self::advance) simulated again.
    pub fn rolled_back(&self) -> u64 {
        self.rolled_back
    }

    /// Hears the peer without simulating: stores the remote inputs that arrived and notes
    /// any that contradict a past prediction, for the next [`advance`](Self::advance) to roll
    /// back to. What a waiting peer calls each frame — it also sends what the other has not
    /// acknowledged, or two peers each waiting for the other's lost inputs would wait for good.
    pub fn poll_remote(&mut self) {
        if self.handshake == Handshake::Agreed && self.back.is_none() {
            self.send_inputs(self.tick);
        }
        self.receive();
    }

    /// The local inputs before tick `end` that the peer has not said it has.
    fn send_inputs(&mut self, end: u64) {
        // (One that is catching up has no use for them yet.)
        if self.peer_left || self.peer_returning() {
            return;
        }
        let first = self.peer_has.max(end.saturating_sub(self.kept()));
        let inputs = (first..end.min(first + INPUTS_AT_ONCE))
            .map(|t| self.local_buf.get_or_predict(t))
            .collect();
        self.transport.send(&NetworkPacket::Inputs {
            run: self.run,
            ack: self.remote_next,
            inputs,
            checked: self.settled(),
        });
    }

    /// How many ticks of input are kept.
    fn kept(&self) -> u64 {
        (self.max_rollback * 2 + 16).max(64)
    }

    /// The newest state hashed that no late input can change any more.
    fn settled(&self) -> Option<(u64, u64)> {
        let end = self
            .remote_next
            .min(self.pending_rollback.unwrap_or(u64::MAX));
        self.hashes
            .range(..=end)
            .next_back()
            .map(|(&tick, &hash)| (tick, hash))
    }

    /// Compares what the peer has sent with this side's, as far as both are settled.
    fn compare(&mut self) {
        let Some((settled, _)) = self.settled() else {
            return;
        };
        while let Some(entry) = self.their_hashes.first_entry() {
            if *entry.key() > settled {
                break;
            }
            let (tick, theirs) = entry.remove_entry();
            let Some(&ours) = self.hashes.get(&tick) else {
                continue;
            };
            if ours != theirs && self.desync.is_none() {
                let found = Desync { tick, ours, theirs };
                tracing::error!(?found, "the rollback peers simulate different matches");
                self.desync = Some(found);
            }
        }
        // A peer that has fallen silent for longer than this is compared from here on.
        let old = settled.saturating_sub(Self::CHECK_EVERY * 20);
        self.hashes = self.hashes.split_off(&old);
    }

    fn receive(&mut self) {
        // Its opening until the peer has answered it: an input is no sign that it has it, a peer on
        // the plain `advance` sends them while it waits.
        if !self.answered && !self.peer_left {
            let mine = self.opening(false);
            self.transport.send(&mine);
        }
        self.silence += 1;
        if let Some(back) = self.back.as_mut().filter(|_| !self.peer_left) {
            let first = back.wanted(self.tick);
            // (Asked for nothing it is still a sign of life.)
            let run = self.run;
            self.transport.send(&NetworkPacket::Want { run, first });
        }
        for pkt in self.transport.poll() {
            if self.peer_left {
                // Drained: a session made next over the same socket should not hear it.
                continue;
            }
            match pkt {
                NetworkPacket::Hello {
                    protocol,
                    player,
                    expects,
                    world,
                    answer,
                } => {
                    self.silence = 0;
                    self.heard((protocol, player, expects), world, answer);
                }
                NetworkPacket::Input(input) => {
                    self.silence = 0;
                    self.take_input(input);
                }
                NetworkPacket::Inputs {
                    run,
                    ack,
                    inputs,
                    checked,
                } => {
                    if self.rejoin.is_some()
                        && self.peer_run.is_some_and(|r| r != run)
                        && self.another_run(run)
                    {
                        continue;
                    }
                    if self.back.is_some() {
                        self.silence = 0;
                        continue;
                    }
                    // Meant for whoever sat here before: this session has not got that far.
                    if ack > self.tick + 1 {
                        continue;
                    }
                    if *self.peer_run.get_or_insert(run) != run {
                        tracing::info!("the rollback peer was started again; the match is over");
                        self.peer_left = true;
                        continue;
                    }
                    self.silence = 0;
                    if let Some(rejoin) = &mut self.rejoin {
                        rejoin.returning = None;
                    }
                    self.peer_has = self.peer_has.max(ack);
                    if let Some(first) = inputs.first().filter(|i| i.tick > self.remote_next) {
                        // It no longer has them: only a peer that never waits gets this far ahead.
                        tracing::warn!(
                            from = self.remote_next,
                            to = first.tick,
                            "the rollback peer's inputs are lost"
                        );
                        self.remote_next = first.tick;
                    }
                    for input in inputs {
                        self.take_input(input);
                    }
                    if let Some((tick, hash)) = checked.filter(|c| c.0 <= self.tick + self.kept()) {
                        self.their_hashes.insert(tick, hash);
                    }
                }
                NetworkPacket::Resume { run, to, tick } if to == self.run => {
                    if self.rejoin.is_some() {
                        self.silence = 0;
                        self.come_back(run, tick);
                    }
                }
                NetworkPacket::Want { run, first } if self.peer_run == Some(run) => {
                    self.silence = 0;
                    let (Some(kept), run) = (&self.rejoin, self.run) else {
                        continue;
                    };
                    for first in first.into_iter().take(8) {
                        let inputs = kept.chunk(first);
                        let past = NetworkPacket::Past { run, first, inputs };
                        self.transport.send(&past);
                    }
                }
                NetworkPacket::Past { run, first, inputs } if self.peer_run == Some(run) => {
                    self.silence = 0;
                    if let Some(back) = &mut self.back {
                        back.take(first, inputs, self.tick);
                    }
                }
                NetworkPacket::Leave { run }
                    if self.peer_run == Some(run)
                        || (self.rejoin.as_ref()).is_some_and(|k| k.returning == Some(run)) =>
                {
                    tracing::info!("the rollback peer left");
                    self.peer_left = true;
                }
                _ => {}
            }
        }
        self.write_down();
        self.compare();
    }

    /// One remote input, if it is the next: those before it have been taken, and one after a gap is
    /// sent again with the rest.
    fn take_input(&mut self, input: PlayerInput) {
        let t = self.tick;
        if input.tick != self.remote_next || input.tick >= t + self.kept() - self.max_rollback {
            return;
        }
        let guess = self.remote_buf.get_or_predict(input.tick);
        self.remote_buf.insert(input);
        self.remote_next += 1;
        if guess != input && input.tick < t && self.pending_rollback.is_none() {
            self.pending_rollback = Some(input.tick);
        }
    }

    /// The start of tick `t`: kept to roll back to, and hashed where the peers compare.
    fn keep(&mut self, t: u64) {
        self.hash_start(t);
        self.snaps
            .insert(t, (self.world.snapshot(), self.state.clone()));
    }

    fn hash_start(&mut self, t: u64) {
        if t.is_multiple_of(Self::CHECK_EVERY) {
            let mut hash = self.world.state_hash();
            if let Some(of) = self.hash_state {
                use std::hash::Hasher as _;
                let mut h = std::collections::hash_map::DefaultHasher::new();
                h.write_u64(hash);
                h.write_u64(of(&self.state));
                hash = h.finish();
            }
            self.hashes.insert(t, hash);
        }
    }

    /// [`advance`](Self::advance), unless this peer is more than `max_lead` ticks ahead of the
    /// other ([`frames_ahead`](Self::frames_ahead)) — then it only polls and returns `false`,
    /// and the caller should hold `local_input` and try again next frame.
    ///
    /// This is the time sync the session otherwise lacks: a peer that starts first runs
    /// `max_lead` ticks and waits for the other to appear, and one whose frames run faster is
    /// held back to the slower one. Pick `max_lead` above the one-way lag in ticks (a 50 ms
    /// link is 3 ticks at 60 Hz) and below `max_rollback`, so a late input can always still be
    /// rolled back to.
    pub fn try_advance(
        &mut self,
        local_input: PlayerInput,
        apply: &ApplyInput,
        max_lead: u64,
    ) -> bool {
        self.try_advance_with(
            local_input,
            &|w, _, p, i| apply(w, p, i),
            &|_, _| {},
            max_lead,
        )
    }

    /// [`try_advance`](Self::try_advance) for a session with game state: `apply` may change the
    /// state, and `rule` runs after every step (see [`advance_with`](Self::advance_with)).
    pub fn try_advance_with(
        &mut self,
        local_input: PlayerInput,
        apply: &ApplyInputWith<'_, S>,
        rule: &StepRule<'_, S>,
        max_lead: u64,
    ) -> bool {
        if self.handshake != Handshake::Agreed || self.peer_left {
            self.poll_remote();
            if self.handshake != Handshake::Agreed || self.peer_left {
                return false;
            }
        }
        if self.catch_up(apply, rule) {
            return false;
        }
        if self.frames_ahead() > max_lead {
            self.poll_remote();
            return false;
        }
        self.advance_with(local_input, apply, rule);
        true
    }

    /// Both players' inputs for one tick, applied in player-id order, then the step and `rule`.
    fn simulate_tick(
        &mut self,
        tick: u64,
        local: &PlayerInput,
        remote: &PlayerInput,
        apply: &ApplyInputWith<'_, S>,
        rule: &StepRule<'_, S>,
    ) {
        let (first, second) = if self.local_id <= self.remote_id {
            ((self.local_id, local), (self.remote_id, remote))
        } else {
            ((self.remote_id, remote), (self.local_id, local))
        };
        // What a query finds is part of the state both peers must share: asked of the bodies as they
        // are, not of boxes that hold where this peer's rolled-back guesses took them.
        self.world.refresh_queries();
        apply(&mut self.world, &mut self.state, first.0, first.1);
        apply(&mut self.world, &mut self.state, second.0, second.1);
        // `.ok()` fizik adımı hatasını (NaN/Inf) sessizce yutuyordu; davranışı koruyup (kareyi
        // atla, ilerlemeye devam et) artık bağlamlı raporluyoruz.
        if let Err(e) = self.world.step(self.fixed_dt) {
            tracing::warn!(tick, error = ?e, "Fizik adımı başarısız");
        }
        self.world.refresh_queries();
        rule(&mut self.world, &mut self.state);
    }

    /// Mevcut durum hash'i (desync tespiti / test).
    pub fn state_hash(&self) -> u64 {
        self.world.state_hash()
    }

    /// Advance one tick. `local_input` is this tick's local input; `apply` applies an input to
    /// the physics.
    pub fn advance(&mut self, local_input: PlayerInput, apply: &ApplyInput) {
        self.advance_with(local_input, &|w, _, p, i| apply(w, p, i), &|_, _| {});
    }

    /// [`advance`](Self::advance) for a session with game state: `apply` applies one player's
    /// input and may change the state; `rule` runs after every physics step — this tick's and
    /// each re-simulated one — and is where a game decides what the step meant (a goal, a
    /// round's end), so a rollback decides it again.
    #[tracing::instrument(skip_all, name = "rollback_advance")]
    pub fn advance_with(
        &mut self,
        mut local_input: PlayerInput,
        apply: &ApplyInputWith<'_, S>,
        rule: &StepRule<'_, S>,
    ) {
        if matches!(self.handshake, Handshake::Refused(_)) {
            // Still answering: the peer may not have heard why yet.
            self.poll_remote();
            return;
        }
        if self.catch_up(apply, rule) {
            return;
        }
        let t = self.tick;
        local_input.tick = t;
        self.local_buf.insert(local_input);

        self.send_inputs(t + 1);

        // Uzak girdileri al; geçmiş bir tick için tahmin bozulursa rollback hedefi belirle.
        self.receive();
        if self.back.is_some() {
            // Heard just now that the match has been going on.
            return;
        }
        let rollback_to = self.pending_rollback.take();
        self.rolled_back = 0;
        self.corrections.clear();

        // Rollback: hedefin başına dön, hedef..t arası iki oyuncunun (düzeltilmiş) girdisiyle resim.
        if let Some(target) = rollback_to {
            if let Some((snap, state)) = self.snaps.get(&target).cloned() {
                let resim_frames = t.saturating_sub(target);
                let guessed: HashMap<u32, (Vec3, Quat)> = (self.world.entities.iter())
                    .zip(&self.world.transforms)
                    .map(|(body, at)| (body.id(), (at.position, at.rotation)))
                    .collect();
                self.world.restore_snapshot(&snap);
                self.state = state;
                for rt in target..t {
                    self.keep(rt);
                    let li = self.local_buf.get_or_predict(rt);
                    let rr = self.remote_buf.get_or_predict(rt);
                    self.simulate_tick(rt, &li, &rr, apply, rule);
                }
                self.rolled_back = resim_frames;
                for (&body, at) in self.world.entities.iter().zip(&self.world.transforms) {
                    let Some(&(position, rotation)) = guessed.get(&body.id()) else {
                        continue;
                    };
                    if (position, rotation) != (at.position, at.rotation) {
                        self.corrections.push(Correction {
                            body,
                            position: at.position - position,
                            rotation: at.rotation * rotation.inverse(),
                        });
                    }
                }
                tracing::debug!(
                    target,
                    current_tick = t,
                    resim_frames,
                    "Rollback: hedef tick'e dönüldü ve yeniden simüle edildi"
                );
            } else {
                // snap yoksa: rollback penceresi aşıldı = desync; gerçek oyunda FullState istenir.
                tracing::warn!(
                    target,
                    current_tick = t,
                    max_rollback = self.max_rollback,
                    "Rollback penceresi aşıldı: hedef snapshot yok (desync); FullState gerekli"
                );
            }
        }

        // t'nin başını kaydet, iki oyuncunun girdisini uygula, ilerle.
        self.keep(t);
        let ri = self.remote_buf.get_or_predict(t);
        self.simulate_tick(t, &local_input, &ri, apply, rule);
        self.tick += 1;

        // Eski snapshot'ları buda (pencere dışı).
        if t >= self.max_rollback {
            let cutoff = t - self.max_rollback;
            self.snaps.retain(|&k, _| k >= cutoff);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_math::Vec3;
    use gizmo_physics_core::{Collider, Transform};
    use gizmo_physics_rigid::BodyHandle;
    use gizmo_physics_rigid::{PhysicsWorld, RigidBody, Velocity};

    const DT: f32 = 1.0 / 60.0;

    // player 0 → cisim idx 1, player 1 → cisim idx 2 (zemin idx 0). Bağımsız cisimler →
    // uygulama sırası önemsiz (komütatif).
    fn body_of(player_id: u32) -> usize {
        if player_id == 0 {
            1
        } else {
            2
        }
    }

    fn build_scene() -> PhysicsWorld {
        let mut w = PhysicsWorld::new();
        let mut g = RigidBody::new_static();
        g.wake_up();
        w.add_body(
            BodyHandle::from_id(0),
            g,
            Transform::new(Vec3::new(0.0, -1.0, 0.0)),
            Velocity::default(),
            Collider::box_collider(Vec3::new(20.0, 1.0, 20.0)),
        );
        for id in 1..=3u32 {
            let mut rb = RigidBody::new(1.0, true);
            rb.wake_up();
            let col = Collider::box_collider(Vec3::splat(0.5));
            rb.update_inertia_from_collider(&col);
            w.add_body(
                BodyHandle::from_id(id),
                rb,
                Transform::new(Vec3::new(id as f32 * 1.02 - 1.5, 0.5, 0.0)),
                Velocity::default(),
                col,
            );
        }
        w
    }

    fn apply(w: &mut PhysicsWorld, player_id: u32, input: &PlayerInput) {
        let idx = body_of(player_id);
        if input.joystick_x != 0 && w.rigid_bodies[idx].is_sleeping {
            w.rigid_bodies[idx].wake_up();
        }
        let inv_m = w.rigid_bodies[idx].inv_mass();
        w.velocities[idx].linear.x += (input.joystick_x as f32 / 127.0) * 2.0 * inv_m;
    }

    fn input_for(player: u32, tick: usize) -> PlayerInput {
        let r = (tick.wrapping_mul(if player == 0 { 2654435761 } else { 40503 }) >> 20) % 7;
        PlayerInput {
            tick: tick as u64,
            buttons: 0,
            joystick_x: (r as i8 - 3) * 30,
            joystick_y: 0,
        }
    }

    /// Two sessions over a pair, `b_world` for the second peer; both driven with `try_advance`
    /// for `frames`. Returns the two sessions.
    fn opening(
        b_world: PhysicsWorld,
        b_ids: (u32, u32),
        drop_modulo: u32,
        frames: usize,
    ) -> (
        RollbackSession<LoopbackTransport>,
        RollbackSession<LoopbackTransport>,
    ) {
        let (mut ta, mut tb) = LoopbackTransport::pair(2, drop_modulo);
        // One packet out of each first, so with every second one dropped each peer's first
        // opening is the one lost.
        ta.send(&NetworkPacket::Ping { timestamp: 0 });
        tb.send(&NetworkPacket::Ping { timestamp: 0 });
        let mut a = RollbackSession::new(build_scene(), ta, 0, 1, 32, DT);
        let mut b = RollbackSession::new(b_world, tb, b_ids.0, b_ids.1, 32, DT);
        let apply_fn: &ApplyInput = &apply;
        for f in 0..frames {
            a.try_advance(input_for(0, f), apply_fn, 8);
            b.try_advance(input_for(1, f), apply_fn, 8);
        }
        (a, b)
    }

    /// Two peers set up alike agree, through lag and a lost opening — every second packet is
    /// dropped, so each peer's first `Hello` is lost — and then play.
    #[test]
    fn peers_set_up_alike_agree_and_play() {
        let (a, b) = opening(build_scene(), (1, 0), 2, 40);
        assert_eq!(
            (a.handshake(), b.handshake()),
            (Handshake::Agreed, Handshake::Agreed)
        );
        assert!(
            a.tick > 20 && b.tick > 20,
            "agreed but held: ticks {} and {}",
            a.tick,
            b.tick
        );
    }

    /// A peer whose world would step differently — another substep rate, gravity or solver
    /// iteration count, or the same bodies with another mass — is refused on both sides, and
    /// neither simulates a tick. Each of these started and drifted apart unseen.
    #[test]
    fn a_peer_whose_world_steps_differently_is_refused() {
        let mut heavier = build_scene();
        heavier.rigid_bodies[2].mass = 2.0;
        let mut iterations = build_scene();
        iterations.solver.iterations += 1;
        let differences = [
            (
                "substep rate",
                build_scene().with_substep_rate(120).unwrap(),
            ),
            (
                "gravity",
                build_scene().with_gravity(Vec3::new(0.0, -9.0, 0.0)),
            ),
            ("solver iterations", iterations),
            ("a body's mass", heavier),
        ];
        for (what, b_world) in differences {
            let (a, b) = opening(b_world, (1, 0), 0, 30);
            for (peer, s) in [("a", &a), ("b", &b)] {
                assert!(
                    matches!(s.handshake(), Handshake::Refused(Mismatch::World { .. })),
                    "{what}: {peer} {:?}",
                    s.handshake()
                );
                assert_eq!(s.tick, 0, "{what}: {peer} simulated with a peer it refused");
            }
        }
    }

    /// Player ids that do not mirror — both peers playing as 0 against 1 — are refused.
    #[test]
    fn peers_whose_ids_do_not_mirror_are_refused() {
        let (a, b) = opening(build_scene(), (0, 1), 0, 30);
        assert_eq!(
            a.handshake(),
            Handshake::Refused(Mismatch::Players {
                ours: (0, 1),
                theirs: (0, 1)
            })
        );
        assert!(matches!(
            b.handshake(),
            Handshake::Refused(Mismatch::Players { .. })
        ));
        assert_eq!((a.tick, b.tick), (0, 0));
    }

    /// A transport that loses the first `lose` openings sent through it, and nothing else.
    struct LosesOpenings(LoopbackTransport, u32);
    impl Transport for LosesOpenings {
        fn send(&mut self, packet: &NetworkPacket) {
            if matches!(packet, NetworkPacket::Hello { .. }) && self.1 > 0 {
                self.1 -= 1;
                return;
            }
            self.0.send(packet);
        }
        fn poll(&mut self) -> Vec<NetworkPacket> {
            self.0.poll()
        }
    }

    /// An input from the peer is no sign that it has this one's opening: on the plain `advance`
    /// it sends them while it waits. The first openings of `a` are lost and `b`'s inputs arrive;
    /// `b` still hears `a` and both agree.
    #[test]
    fn a_peer_that_plays_while_it_waits_still_hears_the_opening() {
        let (ta, tb) = LoopbackTransport::pair(0, 0);
        let mut a = RollbackSession::new(build_scene(), LosesOpenings(ta, 5), 0, 1, 32, DT);
        let mut b = RollbackSession::new(build_scene(), LosesOpenings(tb, 0), 1, 0, 32, DT);
        let apply_fn: &ApplyInput = &apply;
        for f in 0..20 {
            a.try_advance(input_for(0, f), apply_fn, 8);
            b.advance(input_for(1, f), apply_fn);
        }
        assert_eq!(
            (a.handshake(), b.handshake()),
            (Handshake::Agreed, Handshake::Agreed)
        );
        assert!(a.tick > 0);
    }

    /// The plain `advance` predicts on before the opening is answered, and stops once refused —
    /// on both sides, though the openings of one were lost at first.
    #[test]
    fn advance_stops_once_the_peer_is_refused() {
        let (ta, tb) = LoopbackTransport::pair(3, 0);
        let mut a = RollbackSession::new(build_scene(), LosesOpenings(ta, 5), 0, 1, 32, DT);
        let mut b = RollbackSession::new(
            build_scene().with_substep_rate(120).unwrap(),
            LosesOpenings(tb, 0),
            1,
            0,
            32,
            DT,
        );
        let apply_fn: &ApplyInput = &apply;
        for f in 0..40 {
            a.advance(input_for(0, f), apply_fn);
            b.advance(input_for(1, f), apply_fn);
        }
        for (peer, s) in [("a", &a), ("b", &b)] {
            assert!(
                matches!(s.handshake(), Handshake::Refused(Mismatch::World { .. })),
                "{peer}: {:?}",
                s.handshake()
            );
            assert!(
                s.tick > 0 && s.tick < 40,
                "{peer} ran {} ticks: it should run until it heard, then stop",
                s.tick
            );
        }
    }

    #[test]
    fn two_peers_converge_under_lag_and_packet_loss() {
        const N: usize = 60;
        const DRAIN: usize = 25;
        let total = N + DRAIN;

        // Ground truth: tek dünya, her tick İKİ oyuncunun gerçek girdisiyle.
        let mut gt = build_scene();
        for t in 0..total {
            let i0 = if t < N {
                input_for(0, t)
            } else {
                PlayerInput::empty(t as u64)
            };
            let i1 = if t < N {
                input_for(1, t)
            } else {
                PlayerInput::empty(t as u64)
            };
            apply(&mut gt, 0, &i0);
            apply(&mut gt, 1, &i1);
            gt.step(DT).ok();
        }
        let truth = gt.state_hash();

        // İki peer, lag=3 + her 7. paket düşer (resend_window=8 ile kurtarılır).
        let (ta, tb) = LoopbackTransport::pair(3, 7);
        let mut a = RollbackSession::new(build_scene(), ta, 0, 1, 32, DT);
        let mut b = RollbackSession::new(build_scene(), tb, 1, 0, 32, DT);
        let apply_fn: &ApplyInput = &apply;

        for t in 0..total {
            let ia = if t < N {
                input_for(0, t)
            } else {
                PlayerInput::empty(t as u64)
            };
            let ib = if t < N {
                input_for(1, t)
            } else {
                PlayerInput::empty(t as u64)
            };
            a.advance(ia, apply_fn);
            b.advance(ib, apply_fn);
        }

        // Her iki peer birbirine VE ground-truth'a yakınsamalı (senkron).
        assert_eq!(a.state_hash(), b.state_hash(), "iki peer ayrıştı (desync)");
        assert_eq!(
            a.state_hash(),
            truth,
            "peer A ground-truth'a yakınsamadı (lag/loss sonrası)"
        );
    }

    /// One peer starts `late` frames after the other; both play `N` ticks of real input then
    /// idle, each stopping at `total`. `lead` = `None` runs the plain `advance`, `Some(m)` runs
    /// `try_advance(.., m)`. Returns the two final hashes and the ground truth.
    fn late_start(late: usize, lead: Option<u64>) -> (u64, u64, u64) {
        const N: usize = 60;
        let total = N + 40;
        let mut gt = build_scene();
        for t in 0..total {
            let i0 = if t < N {
                input_for(0, t)
            } else {
                PlayerInput::empty(t as u64)
            };
            let i1 = if t < N {
                input_for(1, t)
            } else {
                PlayerInput::empty(t as u64)
            };
            apply(&mut gt, 0, &i0);
            apply(&mut gt, 1, &i1);
            gt.step(DT).ok();
        }
        let (ta, tb) = LoopbackTransport::pair(3, 0);
        let mut a = RollbackSession::new(build_scene(), ta, 0, 1, 32, DT);
        let mut b = RollbackSession::new(build_scene(), tb, 1, 0, 32, DT);
        let apply_fn: &ApplyInput = &apply;
        let input = |player: u32, t: u64| {
            if (t as usize) < N {
                input_for(player, t as usize)
            } else {
                PlayerInput::empty(t)
            }
        };
        let step = |s: &mut RollbackSession<LoopbackTransport>, player: u32| {
            let i = input(player, s.tick);
            match lead {
                None => s.advance(i, apply_fn),
                Some(m) => {
                    s.try_advance(i, apply_fn, m);
                }
            }
        };
        for frame in 0..total * 4 {
            if a.tick < total as u64 {
                step(&mut a, 0);
            } else {
                a.poll_remote();
            }
            if frame >= late {
                if b.tick < total as u64 {
                    step(&mut b, 1);
                } else {
                    b.poll_remote();
                }
            }
        }
        assert_eq!((a.tick, b.tick), (total as u64, total as u64));
        (a.state_hash(), b.state_hash(), gt.state_hash())
    }

    #[test]
    fn a_peer_that_starts_late_desyncs_without_time_sync() {
        // The measurement behind `try_advance`: 50 frames late against a 32-tick window.
        let (a, b, _) = late_start(50, None);
        assert_ne!(
            a, b,
            "expected the plain advance to desync after a late start"
        );
    }

    #[test]
    fn try_advance_holds_the_early_peer_until_the_late_one_catches_up() {
        let (a, b, truth) = late_start(50, Some(8));
        assert_eq!(a, b, "the peers desynced");
        assert_eq!(a, truth, "the peers agree, but not with the real run");
    }

    #[test]
    fn frames_ahead_counts_from_the_newest_remote_input() {
        let (ta, tb) = LoopbackTransport::pair(0, 0);
        let mut a = RollbackSession::new(build_scene(), ta, 0, 1, 32, DT);
        let mut b = RollbackSession::new(build_scene(), tb, 1, 0, 32, DT);
        let apply_fn: &ApplyInput = &apply;
        for _ in 0..5 {
            a.advance(PlayerInput::empty(0), apply_fn);
        }
        assert_eq!(a.frames_ahead(), 5, "nothing heard from b yet");
        // `try_advance` refuses past the lead and leaves the tick alone.
        assert!(!a.try_advance(PlayerInput::empty(0), apply_fn, 4));
        assert_eq!(a.tick, 5);
        b.advance(PlayerInput::empty(0), apply_fn);
        b.advance(PlayerInput::empty(0), apply_fn);
        a.poll_remote();
        assert_eq!(a.frames_ahead(), 3, "b's tick 1 arrived: 5 - (1 + 1)");
        assert!(a.try_advance(PlayerInput::empty(0), apply_fn, 4));
    }

    /// Player 0 pushes body 1 for `PUSH` ticks and stops; the peer that has it as remote keeps
    /// predicting the push until the stop arrives `lag` polls later.
    const PUSH: u64 = 4;
    fn shove(w: &mut PhysicsWorld, _goals: &mut Goals, player: u32, input: &PlayerInput) {
        if player == 0 && input.joystick_x != 0 {
            w.rigid_bodies[1].wake_up();
            w.velocities[1].linear.x += input.joystick_x as f32 / 127.0 * 0.6;
        }
    }
    fn shove_input(player: u32, t: u64) -> PlayerInput {
        PlayerInput {
            tick: t,
            buttons: 0,
            joystick_x: if player == 0 && t < PUSH { 127 } else { 0 },
            joystick_y: 0,
        }
    }
    #[derive(Clone, Debug, PartialEq)]
    struct Goals {
        count: u32,
        max_x: f32,
    }
    impl Default for Goals {
        fn default() -> Self {
            Self {
                count: 0,
                max_x: f32::NEG_INFINITY,
            }
        }
    }
    fn goal_line(w: &mut PhysicsWorld, g: &mut Goals) {
        let x = w.transforms[1].position.x;
        g.max_x = g.max_x.max(x);
        if x > GOAL_X && g.count == 0 {
            g.count = 1;
        }
    }
    const GOAL_X: f32 = -0.27;

    /// A goal scored only on a prediction is taken back by the rollback that undoes the
    /// prediction: the real push carries body 1 to x −0.39, the predicted one (the push repeated
    /// until the stop arrives 12 polls late) to −0.15, and the line is at −0.27.
    #[test]
    fn game_state_rolls_back_with_the_physics() {
        let mut gt = build_scene();
        let mut truth = Goals::default();
        for t in 0..120u64 {
            shove(&mut gt, &mut truth, 0, &shove_input(0, t));
            gt.step(DT).ok();
            goal_line(&mut gt, &mut truth);
        }
        assert_eq!(
            truth.count, 0,
            "the real run must not score (it reached {:.2})",
            truth.max_x
        );
        let (ta, tb) = LoopbackTransport::pair(12, 0);
        let mut a = RollbackSession::with_state(build_scene(), Goals::default(), ta, 1, 0, 32, DT);
        let mut b = RollbackSession::with_state(build_scene(), Goals::default(), tb, 0, 1, 32, DT);
        let mut predicted_a_goal = false;
        for t in 0..120u64 {
            b.advance_with(shove_input(0, t), &shove, &goal_line);
            a.advance_with(shove_input(1, t), &shove, &goal_line);
            predicted_a_goal |= a.state.count == 1;
        }
        assert!(
            predicted_a_goal,
            "the scenario must score on the prediction, or it tests nothing"
        );
        assert_eq!(
            a.state, truth,
            "a goal scored on a prediction outlived the rollback"
        );
        assert_eq!(b.state, truth);
        assert_eq!(a.state_hash(), gt.state_hash());
    }

    /// Inputs reach `apply` in player-id order on both peers. Each tick's two calls are logged;
    /// local-first, peer A logged 0,1 and peer B 1,0.
    #[test]
    fn inputs_apply_in_player_id_order_on_both_peers() {
        fn log(_: &mut PhysicsWorld, order: &mut Vec<u32>, player: u32, _: &PlayerInput) {
            order.push(player);
        }
        let (ta, tb) = LoopbackTransport::pair(0, 0);
        let mut a = RollbackSession::with_state(build_scene(), Vec::new(), ta, 0, 1, 32, DT);
        let mut b = RollbackSession::with_state(build_scene(), Vec::new(), tb, 1, 0, 32, DT);
        for t in 0..3 {
            a.advance_with(PlayerInput::empty(t), &log, &|_, _| {});
            b.advance_with(PlayerInput::empty(t), &log, &|_, _| {});
        }
        assert_eq!(a.state, vec![0, 1, 0, 1, 0, 1]);
        assert_eq!(b.state, a.state);
    }

    #[test]
    fn a_loopback_session_can_be_a_world_resource() {
        fn send_sync<T: Send + Sync>() {}
        send_sync::<RollbackSession<LoopbackTransport>>();
    }

    // --- LoopbackTransport (deterministik test transport'unun kendisi) ---
    // Bu transport tüm rollback testlerinin temeli; buradaki bir hata convergence
    // testini geçersiz kılar, bu yüzden lag/drop/yön davranışı doğrudan test edilir.

    fn ping(ts: u64) -> NetworkPacket {
        NetworkPacket::Ping { timestamp: ts }
    }

    fn ping_ts(p: &NetworkPacket) -> u64 {
        match p {
            NetworkPacket::Ping { timestamp } => *timestamp,
            other => panic!("Ping beklendi, gelen {other:?}"),
        }
    }

    #[test]
    fn loopback_delivers_one_way_across_the_pair() {
        let (mut a, mut b) = LoopbackTransport::pair(0, 0);
        a.send(&ping(1));
        assert!(
            a.poll().is_empty(),
            "gönderen kendi paketini almamalı (tek yönlü)"
        );
        let got = b.poll();
        assert_eq!(got.len(), 1);
        assert_eq!(ping_ts(&got[0]), 1);
        assert!(b.poll().is_empty(), "paket yalnız bir kez teslim edilmeli");
    }

    #[test]
    fn loopback_lag_delays_delivery_by_poll_count() {
        let (mut a, mut b) = LoopbackTransport::pair(2, 0); // 2 poll gecikme
        a.send(&ping(7));
        assert!(b.poll().is_empty(), "poll #1: henüz gelmemeli (lag=2)");
        assert!(b.poll().is_empty(), "poll #2: henüz gelmemeli");
        let got = b.poll(); // poll #3: teslim
        assert_eq!(got.len(), 1);
        assert_eq!(ping_ts(&got[0]), 7);
    }

    #[test]
    fn loopback_drops_every_nth_packet() {
        let (mut a, mut b) = LoopbackTransport::pair(0, 2); // her 2. gönderim düşer
        for ts in 1..=4 {
            a.send(&ping(ts));
        }
        // sent=1→teslim, 2→düş, 3→teslim, 4→düş → yalnız 1 ve 3 gelir, sıra korunur.
        let tss: Vec<u64> = b.poll().iter().map(ping_ts).collect();
        assert_eq!(tss, vec![1, 3], "her 2. paket düşmeli, sıra korunmalı");
    }

    #[test]
    fn loopback_never_drops_when_modulo_zero() {
        let (mut a, mut b) = LoopbackTransport::pair(0, 0);
        for ts in 1..=5 {
            a.send(&ping(ts));
        }
        assert_eq!(
            b.poll().len(),
            5,
            "drop_modulo=0 iken hiçbir paket düşmemeli"
        );
    }
}
