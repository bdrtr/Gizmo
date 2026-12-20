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
    /// The client's current simulation tick.
    pub current_tick: u32,
}

impl Default for ClientPredictor {
    fn default() -> Self {
        Self::new()
    }
}

impl ClientPredictor {
    /// Creates an empty predictor starting at tick 0.
    pub fn new() -> Self {
        Self {
            pending_inputs: VecDeque::new(),
            current_tick: 0,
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
        let input = PlayerInput {
            tick: self.current_tick,
            move_x,
            move_z,
            jump,
            buttons,
            dt,
        };
        self.pending_inputs.push_back(input);
        self.current_tick = self.current_tick.wrapping_add(1);
        input
    }

    /// Called when authoritative state arrives from the server (reconciliation), to correct a
    /// mispredicted state.
    ///
    /// - `server_tick`: the tick of the last input the server processed
    /// - `server_state`: the authoritative position/velocity the server confirmed
    /// - `apply_physics_fn`: the closure used to re-simulate the pending inputs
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
        assert_eq!(a.tick, 0);
        assert_eq!(b.tick, 1);
        assert_eq!(p.current_tick, 2);
        assert_eq!(p.pending_inputs.len(), 2);
    }

    #[test]
    fn reconcile_acks_processed_inputs_and_replays_rest() {
        let mut p = ClientPredictor::new();
        // tick 0,1,2 — her biri +1.0 x ekler
        p.add_input(1.0, 0.0, false, 1.0); // tick 0
        p.add_input(1.0, 0.0, false, 1.0); // tick 1
        p.add_input(1.0, 0.0, false, 1.0); // tick 2

        // Sunucu tick 0'a kadar işledi ve x=10.0 otoriter durumunu bildirdi.
        let server_state = PredictedState {
            position: [10.0, 0.0, 0.0],
            velocity: [0.0; 3],
            ..Default::default()
        };
        let corrected = p.reconcile(0, server_state, step);

        // tick 1 ve 2 hâlâ onaysız → kuyrukta kalmalı ve replay edilmeli.
        assert_eq!(p.pending_inputs.len(), 2);
        assert_eq!(p.pending_inputs.front().unwrap().tick, 1);
        // 10.0 + 1.0 (tick1) + 1.0 (tick2) = 12.0
        assert_eq!(corrected.position[0], 12.0);
    }

    #[test]
    fn reconcile_clears_queue_when_all_acked() {
        let mut p = ClientPredictor::new();
        p.add_input(1.0, 0.0, false, 1.0); // tick 0
        p.add_input(1.0, 0.0, false, 1.0); // tick 1

        let server_state = PredictedState {
            position: [5.0, 0.0, 0.0],
            velocity: [0.0; 3],
            ..Default::default()
        };
        // Sunucu son girdiyi (tick 1) işledi → tüm kuyruk onaylı.
        let corrected = p.reconcile(1, server_state, step);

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
    /// each; the server has processed up to tick 10, so its player is at 11. Reconciled against
    /// that pair the prediction stands (20); against tick 10's ack with tick 8's position (9) — the
    /// two halves arriving apart — it is pulled back two whole steps.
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
        let paired = p.clone().reconcile(10, at(11.0), step);
        assert_eq!(paired.position[0], 20.0);
        let apart = p.reconcile(10, at(9.0), step);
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
        for tick in 0..10 {
            let input = predictor.add_input_with(1.0, 0.0, false, DASH, 0.1);
            predicted = step(&predicted, &input);
            if tick == 3 {
                at_ack = predicted.clone();
            }
        }
        assert!(
            (predicted.position[0] - 6.0).abs() < 1e-4 && at_ack.extra[0] > 0.5,
            "one dash and ten steps: {predicted:?}; the cooldown is running at the ack: {at_ack:?}"
        );
        let replayed = predictor.reconcile(3, at_ack, step);
        assert_eq!(
            replayed, predicted,
            "the replay ends where the prediction did"
        );
    }
}
