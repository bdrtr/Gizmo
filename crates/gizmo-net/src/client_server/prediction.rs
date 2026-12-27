//! Client-side prediction & server reconciliation.
//!
//! The client applies its own movement immediately instead of waiting for the server
//! (prediction), then goes back and corrects itself if the authoritative results from the server
//! disagree (reconciliation).

use super::protocol::{tick_is_newer, PlayerInput};
use std::collections::VecDeque;

/// The local state the client predicted (applied to the physics engine immediately).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PredictedState {
    /// Predicted world-space position `[x, y, z]`.
    pub position: [f32; 3],
    /// Predicted linear velocity `[x, y, z]`.
    pub velocity: [f32; 3],
    /// Whatever else the game's step reads and writes: a cooldown, a charge, a facing, whether a
    /// button was down on the last tick. The server sends it back with the position
    /// ([`ServerMessage::PlayerState`](super::protocol::ServerMessage::PlayerState)), and the
    /// replay starts from the server's.
    ///
    /// A step is replayed from the acknowledged state, so everything it depends on has to be in
    /// that state. Position and velocity were all there was: a dash on a cooldown had nowhere to
    /// keep the cooldown, and a replay fired the dash a second time (Tepiş, 2026-12-21).
    pub extra: [f32; 4],
}

impl PredictedState {
    /// A state with a position and a velocity, and nothing in [`extra`](Self::extra).
    pub fn new(position: [f32; 3], velocity: [f32; 3]) -> Self {
        Self {
            position,
            velocity,
            extra: [0.0; 4],
        }
    }
}

/// Tracks unacknowledged inputs so the client can reconcile against authoritative server state.
#[derive(Debug, Clone)]
pub struct ClientPredictor {
    /// Inputs that have been sent to the server but not yet acknowledged by it.
    pub pending_inputs: VecDeque<PlayerInput>,
    /// The tick the next input will carry. Starts at **1**: an acknowledgement of 0 from a server
    /// that has processed nothing yet then names no input (see [`ClientPredictor::new`]).
    pub current_tick: u32,
    /// The newest tick a reconciled state acknowledged; `None` before the first.
    acknowledged: Option<u32>,
}

impl Default for ClientPredictor {
    fn default() -> Self {
        Self::new()
    }
}

impl ClientPredictor {
    /// Creates an empty predictor. Its first input is tick **1**.
    ///
    /// A server that has not processed any of a client's inputs yet still sends that client its
    /// state, and has to put something in `last_processed_input`: 0. While the first input was
    /// tick 0 too, that read as "tick 0 is in this state" — so the client dropped its first input
    /// from the replay and stood one step behind its own prediction until the server caught up.
    /// On a desk the server has the input before it next speaks and nothing shows; over a link
    /// that takes a frame or more, every session opened with a correction (Tepiş, 2026-12-22: a
    /// dash begun on the first tick, 0.27 m). With the count starting at 1, 0 names no input.
    ///
    /// The count still wraps through 0 two years in; by then 0 is an input like any other.
    pub fn new() -> Self {
        Self {
            pending_inputs: VecDeque::new(),
            current_tick: 1,
            acknowledged: None,
        }
    }

    /// Produce a new input and add it to the queue.
    pub fn add_input(&mut self, move_x: f32, move_z: f32, jump: bool, dt: f32) -> PlayerInput {
        self.add_input_with(move_x, move_z, jump, 0, dt)
    }

    /// [`add_input`](Self::add_input) with the game's own buttons
    /// ([`PlayerInput::buttons`]).
    pub fn add_input_with(
        &mut self,
        move_x: f32,
        move_z: f32,
        jump: bool,
        buttons: u32,
        dt: f32,
    ) -> PlayerInput {
        self.add(PlayerInput {
            move_x,
            move_z,
            jump,
            buttons,
            dt,
            ..Default::default()
        })
    }

    /// Adds an input with everything it has, [`look`](PlayerInput::look) too, and returns it as it is to
    /// be sent: its [`tick`](PlayerInput::tick) is set here, whatever it was.
    pub fn add(&mut self, input: PlayerInput) -> PlayerInput {
        let input = PlayerInput {
            tick: self.current_tick,
            ..input
        };
        self.pending_inputs.push_back(input);
        self.current_tick = self.current_tick.wrapping_add(1);
        input
    }

    /// The newest `n` inputs the server has not acknowledged, oldest first — what to send every
    /// frame in place of the one new input.
    ///
    /// Inputs travel unreliably, so that a lost one does not hold up the ones behind it; sent
    /// once, a lost datagram is then a lost input, the server's player misses a step and the
    /// client is corrected by that much (at 5 % loss: 35 corrections in 12 s, Tepiş). Sent again
    /// until they are acknowledged, an input is lost only if `n` datagrams in a row are. The
    /// server takes each one once, whatever order and however often it arrives: see
    /// [`InputLedger`].
    pub fn unacknowledged(&self, n: usize) -> impl Iterator<Item = &PlayerInput> + '_ {
        let skip = self.pending_inputs.len().saturating_sub(n);
        self.pending_inputs.iter().skip(skip)
    }

    /// Whether a state that acknowledges `server_tick` is one to reconcile against: `false` when
    /// a state acknowledging a newer tick already has been — a datagram that was overtaken on its
    /// way. Ask before every [`reconcile`](Self::reconcile).
    ///
    /// States travel unreliably and jitter swaps them. The inputs an older state would be
    /// replayed over were dropped when the newer one acknowledged them, so reconciling against it
    /// replays too few: the client is pulled back by those inputs and thrown forward again by
    /// the next state. A state that acknowledges the *same* tick as the last is accepted: the
    /// server may have moved the player (a collision) without a new input from it.
    pub fn accepts(&self, server_tick: u32) -> bool {
        self.acknowledged
            .is_none_or(|newest| !tick_is_newer(newest, server_tick))
    }

    /// Called when authoritative state arrives from the server (reconciliation), to correct a
    /// mispredicted state.
    ///
    /// - `server_tick`: the tick of the last input the server processed
    /// - `server_state`: the authoritative position/velocity the server confirmed
    /// - `apply_physics_fn`: the closure used to re-simulate the pending inputs
    ///
    /// Not for a state older than one already reconciled against — see
    /// [`accepts`](Self::accepts).
    #[tracing::instrument(skip_all, name = "client_reconcile")]
    pub fn reconcile<F>(
        &mut self,
        server_tick: u32,
        server_state: PredictedState,
        mut apply_physics_fn: F,
    ) -> PredictedState
    where
        F: FnMut(&PredictedState, &PlayerInput) -> PredictedState,
    {
        // 1. Sunucunun onayladığı girdileri kuyruktan sil (yalnız server_tick'ten
        //    KESİN olarak daha yeni olanlar kalır — wraparound-güvenli, `tick_is_newer`).
        self.pending_inputs
            .retain(|input| tick_is_newer(input.tick, server_tick));
        if self.accepts(server_tick) {
            self.acknowledged = Some(server_tick);
        }

        // 2. Onaylanmış (Authoritative) durumu al
        let mut corrected_state = server_state;

        // 3. Kalan onaylanmamış girdileri sırayla tekrar uygula (Replay)
        for input in &self.pending_inputs {
            corrected_state = apply_physics_fn(&corrected_state, input);
        }

        // Kaç onaylanmamış girdinin yeniden simüle edildiği (resimülasyon kare sayısı).
        tracing::debug!(
            server_tick,
            replayed = self.pending_inputs.len(),
            current_tick = self.current_tick,
            "Reconciliation: onaylanmamış girdiler yeniden oynatıldı"
        );
        corrected_state
    }
}

/// The server's half of the contract: which of one client's inputs to simulate, and when.
///
/// A server that steps a player once for every input, the moment it arrives, has handed the
/// player's clock to the network and to the client. Four things follow, and a game on this crate
/// had to meet each of them for itself (the reference server guarded the first; `kovala` and
/// Tepiş none):
///
/// - **Order.** Jitter larger than the gap between two inputs delivers them swapped. Stepped as
///   they come, the player goes somewhere the client never predicted, and the acknowledgement
///   goes *back* to the older tick — the client then replays inputs it has already dropped. Over
///   a link of 80 ± 15 ms that was 222 corrections in 12 s, 35 m of them.
/// - **Once.** A datagram a network duplicates, or an input the client sends again so that a loss
///   does not cost it ([`ClientPredictor::unacknowledged`]), is the same step twice.
/// - **No faster than time.** A client that sends three inputs a frame moves three times as fast.
///   [`PlayerInput::dt`] is the client's word, and so is how often it speaks.
/// - **By the clock, not by the post.** The same jitter delivers none this tick and three the
///   next. Stepped as they come, the player stands still and then jumps three steps, and that is
///   what every other client is shown.
///
/// The ledger is a short queue. [`receive`](Self::receive) keeps an input if it is newer than
/// every one stepped so far and is not already waiting; [`take`](Self::take), once a server tick,
/// hands back the inputs to step now, oldest first — about as much input time as the tick is
/// long. What a hold-up delivers together waits its turn, and that wait is the buffer that covers
/// the next hold-up. When more than [`slack`](Self::slack) is waiting the player hurries
/// ([`hurry`](Self::hurry) times as fast) rather than jumps, and it can do that only with time it
/// did not use before: over any stretch a client is stepped for the time that passed and at most
/// [`burst`](Self::burst) more.
///
/// One per connection: a client that connects again starts a new count.
///
/// ```
/// use gizmo_net::client_server::prediction::InputLedger;
/// # use gizmo_net::client_server::protocol::PlayerInput;
/// # let received: Vec<PlayerInput> = Vec::new();
/// # let dt = 1.0 / 60.0;
/// let mut ledger = InputLedger::new();
/// // Every server tick:
/// for input in received {
///     ledger.receive(input);
/// }
/// ledger.take(dt, |input| {
///     // step the player with it
/// # let _ = input;
/// });
/// let ack = ledger.last_processed(); // → ServerMessage::PlayerState::last_processed_input
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct InputLedger {
    /// Tick of the newest input stepped; `None` until the first.
    last: Option<u32>,
    /// Inputs received and not yet stepped, oldest first.
    waiting: VecDeque<PlayerInput>,
    /// Seconds of input the client may have stepped beyond the time that passes: what it did not
    /// use while it was held up.
    credit: f32,
    /// Seconds of input this tick may still step.
    allowance: f32,
    /// The most time a client can be owed, in seconds: how long a hold-up it can make good, and
    /// how far ahead of the server's clock it can ever get. 0.25 s by default.
    pub burst: f32,
    /// The longest step one input may ask for, in seconds — the same ceiling the game's step puts
    /// on [`PlayerInput::dt`]. A larger `dt` costs this much. 0.05 s by default.
    pub max_step: f32,
    /// Seconds of input that may wait without the player hurrying. The wait is what covers jitter:
    /// too little and a late input finds the player with nothing to do, too much and everyone
    /// else sees the player that much later. 0.06 s by default — three inputs of a 60 Hz client
    /// wait in peace, the fourth hurries.
    pub slack: f32,
    /// How many times faster than the clock a player is stepped while more than
    /// [`slack`](Self::slack) is waiting. 1.5 by default; 1.0 never hurries.
    pub hurry: f32,
}

impl Default for InputLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl InputLedger {
    /// The least an input costs, so that inputs claiming no time at all are not free.
    const MIN_STEP: f32 = 0.001;
    /// Inputs that may wait at once; one past this is refused (and sent again by a client that
    /// resends). Four seconds at 60 Hz, which no honest queue reaches.
    const MAX_WAITING: usize = 256;
    /// Time is credited this much faster than it passes: two clocks never agree exactly, and
    /// without it a client whose clock runs a hair fast is slowly starved. The price is a client
    /// that can run one part in a hundred fast.
    const TOLERANCE: f32 = 1.01;

    /// A ledger with nothing stepped yet and a full [`burst`](Self::burst) to spend.
    pub fn new() -> Self {
        Self {
            last: None,
            waiting: VecDeque::new(),
            credit: 0.25,
            allowance: 0.0,
            burst: 0.25,
            max_step: 0.05,
            slack: 0.06,
            hurry: 1.5,
        }
    }

    /// What `input` costs: the time it asks for, within what an input may ask.
    fn cost(&self, input: &PlayerInput) -> f32 {
        let most = self.max_step.max(Self::MIN_STEP);
        if input.dt.is_finite() {
            input.dt.clamp(Self::MIN_STEP, most)
        } else {
            most
        }
    }

    /// An input arrived. Kept — `true` — if its tick is newer than every tick stepped so far
    /// ([`tick_is_newer`]) and is not waiting already. An input that arrives after a newer one
    /// but before its turn is stepped in its place.
    pub fn receive(&mut self, input: PlayerInput) -> bool {
        if self
            .last
            .is_some_and(|last| !tick_is_newer(input.tick, last))
        {
            return false;
        }
        // Where it goes: after everything older. The usual case is the end.
        let at = self
            .waiting
            .iter()
            .rposition(|w| !tick_is_newer(w.tick, input.tick))
            .map_or(0, |i| i + 1);
        if at > 0 && self.waiting[at - 1].tick == input.tick {
            return false;
        }
        if self.waiting.len() >= Self::MAX_WAITING {
            return false;
        }
        self.waiting.insert(at, input);
        true
    }

    /// `dt` seconds passed on the server: calls `step` with each input to simulate now, oldest
    /// first. Call once a server tick, after the tick's inputs were [`receive`](Self::receive)d.
    ///
    /// Usually that is the one input the client made in that time. None if nothing is waiting
    /// (the client is held up: the player stands, and what arrives later waits its turn); more
    /// when the client's frames are shorter than the server's tick, or while it hurries.
    pub fn take(&mut self, dt: f32, mut step: impl FnMut(&PlayerInput)) {
        if dt.is_finite() && dt > 0.0 {
            let behind: f32 = self.waiting.iter().map(|w| self.cost(w)).sum();
            let rate = if behind > self.slack {
                self.hurry.max(1.0)
            } else {
                1.0
            };
            // What is left of the last tick's allowance is less than one input (or the queue ran
            // dry and it was dropped, below).
            self.allowance += dt * rate;
            self.credit = (self.credit + dt * Self::TOLERANCE).min(self.burst.max(dt));
        }
        // A hair of tolerance: sixty steps of 1/60 do not sum to exactly one second.
        const HAIR: f32 = 1e-5;
        while let Some(next) = self.waiting.front() {
            let cost = self.cost(next);
            if cost > self.allowance + HAIR || cost > self.credit + HAIR {
                break;
            }
            self.allowance -= cost;
            self.credit -= cost;
            self.last = Some(next.tick);
            step(next);
            self.waiting.pop_front();
        }
        if self.waiting.is_empty() {
            // Time the client had nothing for is not saved up for the next tick: stepped then, it
            // would be the jump this queue is here to take out.
            self.allowance = 0.0;
        }
    }

    /// Tick of the newest input stepped, 0 before the first: what the client is told in
    /// [`ServerMessage::PlayerState`](super::protocol::ServerMessage::PlayerState), with the
    /// state the player has after that input.
    pub fn last_processed(&self) -> u32 {
        self.last.unwrap_or(0)
    }

    /// Inputs received and not yet stepped.
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simple deterministic physics: advances the position according to the input.
    fn step(state: &PredictedState, input: &PlayerInput) -> PredictedState {
        PredictedState {
            position: [
                state.position[0] + input.move_x * input.dt,
                state.position[1],
                state.position[2] + input.move_z * input.dt,
            ],
            velocity: state.velocity,
            ..Default::default()
        }
    }

    #[test]
    fn add_input_assigns_increasing_ticks() {
        let mut p = ClientPredictor::new();
        let a = p.add_input(1.0, 0.0, false, 1.0);
        let b = p.add_input(1.0, 0.0, false, 1.0);
        assert_eq!(a.tick, 1);
        assert_eq!(b.tick, 2);
        assert_eq!(p.current_tick, 3);
        assert_eq!(p.pending_inputs.len(), 2);
    }

    #[test]
    fn reconcile_acks_processed_inputs_and_replays_rest() {
        let mut p = ClientPredictor::new();
        // tick 1,2,3 — her biri +1.0 x ekler
        p.add_input(1.0, 0.0, false, 1.0); // tick 1
        p.add_input(1.0, 0.0, false, 1.0); // tick 2
        p.add_input(1.0, 0.0, false, 1.0); // tick 3

        // Sunucu tick 1'e kadar işledi ve x=10.0 otoriter durumunu bildirdi.
        let server_state = PredictedState {
            position: [10.0, 0.0, 0.0],
            velocity: [0.0; 3],
            ..Default::default()
        };
        let corrected = p.reconcile(1, server_state, step);

        // tick 2 ve 3 hâlâ onaysız → kuyrukta kalmalı ve replay edilmeli.
        assert_eq!(p.pending_inputs.len(), 2);
        assert_eq!(p.pending_inputs.front().unwrap().tick, 2);
        // 10.0 + 1.0 (tick2) + 1.0 (tick3) = 12.0
        assert_eq!(corrected.position[0], 12.0);
    }

    #[test]
    fn reconcile_clears_queue_when_all_acked() {
        let mut p = ClientPredictor::new();
        p.add_input(1.0, 0.0, false, 1.0); // tick 1
        p.add_input(1.0, 0.0, false, 1.0); // tick 2

        let server_state = PredictedState {
            position: [5.0, 0.0, 0.0],
            velocity: [0.0; 3],
            ..Default::default()
        };
        // Sunucu son girdiyi (tick 2) işledi → tüm kuyruk onaylı.
        let corrected = p.reconcile(2, server_state, step);

        assert!(p.pending_inputs.is_empty());
        assert_eq!(corrected.position[0], 5.0); // replay yok
    }

    // add_input, current_tick'i wrapping_add ile ilerletir: u32::MAX'ta 0'a sarmalı
    // (panik/overflow YOK) ve üretilen girdi taşmadan ÖNCEki tick'i taşımalı.
    #[test]
    fn add_input_wraps_current_tick_at_u32_max() {
        let mut p = ClientPredictor::new();
        p.current_tick = u32::MAX;
        let a = p.add_input(0.0, 0.0, false, 1.0);
        assert_eq!(a.tick, u32::MAX, "girdi taşmadan önceki tick'i taşımalı");
        assert_eq!(p.current_tick, 0, "current_tick 0'a sarmalı");
    }

    // Kuyruk boşken reconcile hiç replay yapmadan otoriter durumu aynen döndürmeli.
    #[test]
    fn reconcile_with_empty_queue_returns_server_state_untouched() {
        let mut p = ClientPredictor::new();
        let server = PredictedState {
            position: [3.0, 4.0, 5.0],
            velocity: [1.0, 0.0, 0.0],
            ..Default::default()
        };
        let corrected = p.reconcile(0, server, |_s, _i| panic!("boş kuyrukta replay olmamalı"));
        assert_eq!(corrected.position, [3.0, 4.0, 5.0]);
        assert_eq!(corrected.velocity, [1.0, 0.0, 0.0]);
        assert!(p.pending_inputs.is_empty());
    }

    // Onaylanmamış girdiler kuyruğa eklenme (FIFO) sırasıyla oynatılmalı. Sıra-duyarlı
    // (komütatif OLMAYAN) fizik ile ters sıra farklı sonuç verir → sıra ayırt edicidir.
    #[test]
    fn reconcile_replays_pending_in_fifo_order() {
        fn scale_step(s: &PredictedState, i: &PlayerInput) -> PredictedState {
            // x' = x*2 + move_x  → uygulama sırası sonucu değiştirir.
            PredictedState {
                position: [s.position[0] * 2.0 + i.move_x, s.position[1], s.position[2]],
                velocity: s.velocity,
                ..Default::default()
            }
        }
        let mut p = ClientPredictor::new();
        p.current_tick = 5;
        p.add_input(1.0, 0.0, false, 1.0); // tick 5, move_x=1
        p.add_input(2.0, 0.0, false, 1.0); // tick 6, move_x=2
                                           // Sunucu tick 4'e kadar işledi → tick 5,6 onaysız, ikisi de replay edilir.
                                           // FIFO (5 sonra 6): ((0*2+1)*2+2) = 4.  Ters sıra ((0*2+2)*2+1) = 5 olurdu.
        let server = PredictedState {
            position: [0.0, 0.0, 0.0],
            velocity: [0.0; 3],
            ..Default::default()
        };
        let corrected = p.reconcile(4, server, scale_step);
        assert_eq!(
            corrected.position[0], 4.0,
            "pending girdiler FIFO sırayla oynatılmalı"
        );
    }

    // REGRESYON (wraparound-güvenli reconcile): tick uzayı u32::MAX→0 taştıktan sonra
    // sunucu onayı KESİN daha yeni olan girdileri korumalı. Düz `>` ile 0 > (u32::MAX-1)
    // YANLIŞ (false) olur ve sarma-sonrası girdiler hatalı düşerdi (kuyruk sonsuz büyür).
    #[test]
    fn reconcile_keeps_post_wraparound_inputs_a_naive_compare_would_drop() {
        let mut p = ClientPredictor::new();
        p.current_tick = u32::MAX - 1;
        p.add_input(1.0, 0.0, false, 1.0); // tick u32::MAX-1
        p.add_input(1.0, 0.0, false, 1.0); // tick u32::MAX
        p.add_input(1.0, 0.0, false, 1.0); // tick 0 (sardı), current_tick → 1
        assert_eq!(p.pending_inputs.len(), 3);

        // Sunucu tick (u32::MAX-1)'i işledi → kalanlar u32::MAX ve 0.
        let server = PredictedState {
            position: [100.0, 0.0, 0.0],
            velocity: [0.0; 3],
            ..Default::default()
        };
        let corrected = p.reconcile(u32::MAX - 1, server, step);

        assert_eq!(
            p.pending_inputs.len(),
            2,
            "sarma sonrası girdiler korunmalı"
        );
        assert_eq!(p.pending_inputs.front().unwrap().tick, u32::MAX);
        assert_eq!(p.pending_inputs.back().unwrap().tick, 0);
        // 100 + 1 (tick u32::MAX) + 1 (tick 0) = 102.
        assert_eq!(corrected.position[0], 102.0);
    }

    /// The ack and the state must come from the same server moment. Twenty inputs of one step
    /// each, ticks 1 to 20; the server has processed up to tick 10, so its player is at 10.
    /// Reconciled against that pair the prediction stands (20); against tick 10's ack with tick
    /// 8's position (8) — the two halves arriving apart — it is pulled back two whole steps.
    #[test]
    fn an_ack_paired_with_another_ticks_state_corrects_a_perfect_prediction() {
        let mut p = ClientPredictor::new();
        for _ in 0..20 {
            p.add_input(1.0, 0.0, false, 1.0);
        }
        let at = |x: f32| PredictedState {
            position: [x, 0.0, 0.0],
            velocity: [0.0; 3],
            ..Default::default()
        };
        let paired = p.clone().reconcile(10, at(10.0), step);
        assert_eq!(paired.position[0], 20.0);
        let apart = p.reconcile(10, at(8.0), step);
        assert_eq!(
            apart.position[0], 18.0,
            "the mismatch is what PlayerState exists to prevent"
        );
    }

    /// **A cooldown carried in the predicted state survives a reconciliation.** A dash on a button,
    /// with a cooldown: the client holds the button for ten ticks, the server acknowledges the
    /// fourth with the state it had then — cooldown included — and the replay of the rest ends
    /// where a straight run of all ten does. With nowhere to carry the cooldown the replay starts
    /// with none, dashes again, and lands somewhere the server never put the player.
    #[test]
    fn a_cooldown_in_the_predicted_state_survives_reconciliation() {
        const DASH: u32 = 1;
        fn step(s: &PredictedState, i: &PlayerInput) -> PredictedState {
            let mut next = s.clone();
            next.extra[0] = (s.extra[0] - i.dt).max(0.0);
            if i.buttons & DASH != 0 && next.extra[0] == 0.0 {
                next.position[0] += 5.0;
                next.extra[0] = 1.0;
            }
            next.position[0] += i.move_x * i.dt;
            next
        }
        let mut predictor = ClientPredictor::new();
        let mut predicted = PredictedState::default();
        let mut at_ack = predicted.clone();
        for _ in 0..10 {
            let input = predictor.add_input_with(1.0, 0.0, false, DASH, 0.1);
            predicted = step(&predicted, &input);
            if input.tick == 4 {
                at_ack = predicted.clone();
            }
        }
        assert!(
            (predicted.position[0] - 6.0).abs() < 1e-4 && at_ack.extra[0] > 0.5,
            "one dash and ten steps: {predicted:?}; the cooldown is running at the ack: {at_ack:?}"
        );
        let replayed = predictor.reconcile(4, at_ack, step);
        assert_eq!(
            replayed, predicted,
            "the replay ends where the prediction did"
        );
    }

    /// **A server that has processed nothing yet acknowledges nothing.** Its first state for a
    /// client says `last_processed_input: 0`; the client has three inputs on their way by then.
    /// Reconciled against that, all three are replayed and the prediction stands. While the first
    /// input was tick 0 the acknowledgement named it, the replay left it out, and the client was
    /// pulled back a step it had every right to.
    #[test]
    fn the_first_input_is_not_acknowledged_before_the_server_has_it() {
        let mut predictor = ClientPredictor::new();
        let mut predicted = PredictedState::default();
        for _ in 0..3 {
            let input = predictor.add_input(1.0, 0.0, false, 1.0);
            predicted = step(&predicted, &input);
        }
        let untouched = InputLedger::new();
        let replayed =
            predictor.reconcile(untouched.last_processed(), PredictedState::default(), step);
        assert_eq!(
            predictor.pending_inputs.len(),
            3,
            "no input was acknowledged"
        );
        assert_eq!(replayed, predicted);
    }

    /// **A state that was overtaken is not reconciled against.** The server's states for ticks
    /// 5 and 6 arrive swapped. Taken as they come, the second one in — tick 5's — is replayed
    /// over a queue tick 6 has already been dropped from, and the client stands a step short of
    /// its own prediction. `accepts` says which to skip.
    #[test]
    fn a_state_that_was_overtaken_is_not_reconciled_against() {
        let mut predictor = ClientPredictor::new();
        let mut predicted = PredictedState::default();
        for _ in 0..10 {
            let input = predictor.add_input(1.0, 0.0, false, 1.0);
            predicted = step(&predicted, &input);
        }
        let at = |x: f32| PredictedState::new([x, 0.0, 0.0], [0.0; 3]);
        assert!(predictor.accepts(0) && predictor.accepts(6));
        let newer = predictor.reconcile(6, at(6.0), step);
        assert_eq!(newer, predicted);

        assert!(!predictor.accepts(5), "tick 5's state came after tick 6's");
        assert!(predictor.accepts(6), "the same tick again may carry a push");
        assert!(predictor.accepts(7));
        // What taking it anyway costs: the premise of the rule.
        let overtaken = predictor.clone().reconcile(5, at(5.0), step);
        assert_eq!(
            overtaken.position[0], 9.0,
            "replayed over a queue that no longer holds tick 6"
        );
        // And it does not move the mark back.
        let mut careless = predictor.clone();
        let _ = careless.reconcile(5, at(5.0), step);
        assert!(!careless.accepts(5));
    }

    fn input(tick: u32, dt: f32) -> PlayerInput {
        PlayerInput {
            tick,
            move_x: 1.0,
            move_z: 0.0,
            jump: false,
            buttons: 0,
            dt,
            ..Default::default()
        }
    }

    /// What `ledger` steps in one tick of `dt`, as ticks.
    fn stepped(ledger: &mut InputLedger, dt: f32) -> Vec<u32> {
        let mut out = Vec::new();
        ledger.take(dt, |i| out.push(i.tick));
        out
    }

    /// Late, twice, swapped or after a gap: each tick is stepped once, oldest first, and nothing
    /// older than the last one stepped is taken back.
    #[test]
    fn the_ledger_steps_each_input_once_and_in_order() {
        let mut ledger = InputLedger::new();
        assert_eq!(ledger.last_processed(), 0);
        // One second of server time at once, so that time is not what limits this.
        ledger.burst = 1.0;
        let kept: Vec<bool> = [2, 1, 2, 5, 4, 4]
            .iter()
            .map(|&tick| ledger.receive(input(tick, 0.01)))
            .collect();
        assert_eq!(
            kept,
            [true, true, false, true, true, false],
            "2 and 4 came twice"
        );
        assert_eq!(ledger.waiting(), 4);
        assert_eq!(
            stepped(&mut ledger, 1.0),
            [1, 2, 4, 5],
            "swapped inputs are stepped in order"
        );
        assert_eq!(ledger.last_processed(), 5);
        // 3 was overtaken and stepped past; 5 is done.
        assert!(!ledger.receive(input(3, 0.01)) && !ledger.receive(input(5, 0.01)));
        assert!(ledger.receive(input(6, 0.01)));

        // Whatever the first tick is, it is the first; and the count wraps.
        let mut late = InputLedger::new();
        assert!(late.receive(input(0, 0.01)) && late.receive(input(u32::MAX, 0.01)));
        assert_eq!(stepped(&mut late, 0.1), [u32::MAX, 0], "0 follows u32::MAX");
        assert!(!late.receive(input(u32::MAX, 0.01)));
        assert_eq!(late.last_processed(), 0);
    }

    /// Ten seconds of a client that sends three inputs for every server tick: it is stepped for
    /// ten seconds and the burst it started with, not thirty, and what it floods with is refused
    /// rather than kept.
    #[test]
    fn the_ledger_steps_no_more_input_than_time_has_passed() {
        let dt = 1.0 / 60.0;
        let mut ledger = InputLedger::new();
        let (mut tick, mut simulated, mut most_waiting) = (0u32, 0.0f32, 0usize);
        for _ in 0..600 {
            for _ in 0..3 {
                tick += 1;
                ledger.receive(input(tick, dt));
            }
            ledger.take(dt, |i| simulated += i.dt);
            most_waiting = most_waiting.max(ledger.waiting());
        }
        assert!(
            (10.0..=10.0 * 1.01 + ledger.burst + dt).contains(&simulated),
            "a client sending at three times the rate was stepped for {simulated:.2} s in 10 s"
        );
        assert!(
            most_waiting <= 256,
            "{most_waiting} inputs kept for a flooding client"
        );

        // A step longer than the game allows costs what the game allows, and no input is free.
        let mut greedy = InputLedger::new();
        // No hurrying, so that it is the cost alone being counted.
        greedy.hurry = 1.0;
        greedy.receive(input(1, 5.0));
        greedy.receive(input(2, f32::NAN));
        greedy.receive(input(3, 0.05));
        assert_eq!(
            stepped(&mut greedy, 0.1),
            [1, 2],
            "0.1 s of server time is two steps of the longest an input may be"
        );
        let mut idle = InputLedger::new();
        for t in 1..=200 {
            idle.receive(input(t, 0.0));
        }
        // 10 ms, hurrying (200 are waiting), at the least an input can cost: fifteen.
        let free = stepped(&mut idle, 0.01).len();
        assert!(free <= 16, "{free} inputs of no time were stepped in 10 ms");
    }

    /// **A player is stepped by the clock, not by the post.** The client makes one input a tick;
    /// the network delivers them none, two, one, none, three at a time. Stepped as they come the
    /// player stands and jumps. Through the ledger, after the first hold-up has left an input
    /// waiting, it is one step every tick.
    #[test]
    fn inputs_that_arrive_in_bunches_are_stepped_one_a_tick() {
        let dt = 1.0 / 60.0;
        let mut ledger = InputLedger::new();
        let (mut tick, mut uneven_as_they_come, mut uneven, mut all) = (0u32, 0, 0, 0);
        // Six ticks, six inputs, and the pattern repeats: it averages one a tick.
        let bunches = [0, 2, 1, 0, 3, 0];
        // The pattern starts with a tick of nothing, so the first cycle has the player wait once;
        // from there on the wait is the buffer.
        for round in 0..100 {
            for &arriving in &bunches {
                for _ in 0..arriving {
                    tick += 1;
                    assert!(ledger.receive(input(tick, dt)));
                }
                let now = stepped(&mut ledger, dt).len();
                all += now;
                if round > 0 {
                    uneven += usize::from(now != 1);
                    uneven_as_they_come += usize::from(arriving != 1);
                }
            }
        }
        assert_eq!(
            uneven_as_they_come,
            99 * 5,
            "the test's own premise: the post is uneven"
        );
        assert_eq!(
            uneven, 0,
            "ticks on which the player was not stepped exactly once"
        );
        assert!(
            ledger.waiting() <= 3,
            "{} waiting: the buffer keeps growing",
            ledger.waiting()
        );
        assert_eq!(all + ledger.waiting(), 600, "an input was lost");
    }

    /// **A held-up player hurries; it does not jump.** A quarter of a second of silence, then the
    /// fifteen inputs it held back and the sixteenth, together. None is lost, the player is never
    /// stepped more than twice in a tick, and inside a second it is as close behind as before.
    #[test]
    fn a_held_up_client_catches_up_without_a_jump() {
        let dt = 1.0 / 60.0;
        let mut ledger = InputLedger::new();
        let mut tick = 0u32;
        let steady = |ledger: &mut InputLedger, tick: &mut u32| {
            *tick += 1;
            ledger.receive(input(*tick, dt));
            stepped(ledger, dt).len()
        };
        for _ in 0..60 {
            assert_eq!(steady(&mut ledger, &mut tick), 1);
        }
        for _ in 0..15 {
            assert_eq!(
                stepped(&mut ledger, dt).len(),
                0,
                "nothing came, nothing is stepped"
            );
        }
        for _ in 0..15 {
            tick += 1;
            ledger.receive(input(tick, dt));
        }
        let (mut most, mut caught_up_after) = (0, None);
        for frame in 0..90 {
            most = most.max(steady(&mut ledger, &mut tick));
            if caught_up_after.is_none() && ledger.waiting() <= 3 {
                caught_up_after = Some(frame);
            }
        }
        assert_eq!(most, 2, "the most the player was stepped in one tick");
        assert!(
            caught_up_after.is_some_and(|f| f < 60),
            "still {} inputs behind 1.5 s after the hold-up",
            ledger.waiting()
        );
        assert_eq!(
            ledger.last_processed() as usize + ledger.waiting(),
            tick as usize,
            "an input was lost"
        );
    }

    /// **A lost datagram loses no input when the unacknowledged are sent again.** Every third
    /// datagram is lost. Sent once, a third of the inputs never reach the server; with the last
    /// three unacknowledged in every datagram, all of them do, each stepped once.
    #[test]
    fn a_lost_datagram_loses_no_input_when_the_unacknowledged_are_sent_again() {
        let dt = 1.0 / 60.0;
        let run = |resend: usize| {
            let mut predictor = ClientPredictor::new();
            let mut ledger = InputLedger::new();
            let mut server = PredictedState::default();
            let mut predicted = PredictedState::default();
            for frame in 0..300 {
                let new = predictor.add_input(1.0, 0.0, false, dt);
                predicted = step(&predicted, &new);
                let datagram: Vec<PlayerInput> =
                    predictor.unacknowledged(resend).copied().collect();
                assert_eq!(datagram.last(), Some(&new), "the newest input goes last");
                if frame % 3 != 2 {
                    for input in datagram {
                        ledger.receive(input);
                    }
                }
                ledger.take(dt, |input| server = step(&server, input));
                // The acknowledgement comes straight back (the link is lossy, not slow).
                let _ = predictor.reconcile(ledger.last_processed(), server.clone(), step);
            }
            // The server's steps, the inputs it never got, and the client's own count.
            let never_got = 300 - ledger.last_processed() as usize - ledger.waiting();
            (server.position[0], predicted.position[0], never_got)
        };
        let (once, predicted, _) = run(1);
        assert!(
            once < predicted * 0.7,
            "sent once, a third of the inputs should be missing: server {once}, client {predicted}"
        );
        let (again, predicted, never_got) = run(3);
        // The 300th frame's datagram is itself the lost one: its input is still on its way.
        assert_eq!(never_got, 1, "inputs that never reached the server");
        assert!(
            again > predicted - 4.0 * dt,
            "sent again, the server is a few waiting inputs behind and no more: server {again}, \
             client {predicted}"
        );
    }
}
