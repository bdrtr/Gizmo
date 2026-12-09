use serde::{Deserialize, Serialize};

/// A player's input for a single frame (tick).
/// In most fighting and physics games a 32- or 64-bit bitmask covers every button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PlayerInput {
    /// Simulation tick this input belongs to.
    pub tick: u64,
    /// Bitmask of pressed buttons.
    pub buttons: u32,
    /// Horizontal analog-stick axis, range -127..=127.
    ///
    /// Quantised to a byte on purpose: rollback re-simulates from stored inputs, so the input
    /// itself has to be exactly reproducible. A float axis would make the replay depend on the
    /// sender's rounding.
    pub joystick_x: i8,
    /// Vertical analog-stick axis, range -127..=127.
    pub joystick_y: i8,
}

impl PlayerInput {
    /// Returns a neutral (no buttons, centered stick) input for the given tick.
    pub fn empty(tick: u64) -> Self {
        Self {
            tick,
            buttons: 0,
            joystick_x: 0,
            joystick_y: 0,
        }
    }
}

/// The ring buffer holding each player's remote and local inputs.
#[derive(Debug, Clone)]
pub struct InputBuffer {
    /// Id of the player this buffer stores inputs for.
    pub player_id: u32,
    buffer: Vec<Option<PlayerInput>>,
    capacity: usize,
    /// The most recent "confirmed" input tick (everything up to it is known-correct).
    pub last_confirmed_tick: u64,
}

impl InputBuffer {
    /// Creates a ring buffer holding up to `capacity` recent inputs for `player_id`.
    pub fn new(player_id: u32, capacity: usize) -> Self {
        // Modulo-by-zero koruması: ring buffer indekslemesi `% self.capacity`
        // kullandığı için capacity=0 ilk insert/get'te panik üretir. İmza
        // değiştirmeden en az 1 kapasiteye normalize ediyoruz (RollbackSession
        // içindeki .max(64) deseniyle tutarlı; başarı yolu etkilenmez).
        if capacity == 0 {
            tracing::warn!(
                player_id,
                "InputBuffer kapasitesi 0 verildi, 1'e normalize edildi (çağıran hatası)"
            );
        }
        let capacity = capacity.max(1);
        Self {
            player_id,
            buffer: vec![None; capacity],
            capacity,
            last_confirmed_tick: 0,
        }
    }

    /// Stores an input at its tick slot and advances `last_confirmed_tick` if it is newer.
    pub fn insert(&mut self, input: PlayerInput) {
        let index = (input.tick as usize) % self.capacity;
        self.buffer[index] = Some(input);

        // Uzak oyuncudan veri geldikçe confirmed_tick güncellenir.
        if input.tick > self.last_confirmed_tick {
            self.last_confirmed_tick = input.tick;
        }
    }

    /// Reads the input at the given tick. If it has not arrived over the network yet, it
    /// predicts by returning the most recent known input.
    pub fn get_or_predict(&self, tick: u64) -> PlayerInput {
        let index = (tick as usize) % self.capacity;

        if let Some(input) = &self.buffer[index] {
            if input.tick == tick {
                return *input; // Orijinal gerçek girdi var
            }
        }

        // Girdi henüz gelmemiş, "Tahmin" (Prediction) yap.
        // Genellikle oyuncu tuşa basılı tutmaya devam ediyordur mantığıyla
        // en son doğrulanmış girdi kopyalanır.
        let mut predicted = PlayerInput::empty(tick);
        let last_idx = (self.last_confirmed_tick as usize) % self.capacity;

        if let Some(last_input) = &self.buffer[last_idx] {
            if last_input.tick == self.last_confirmed_tick {
                predicted.buttons = last_input.buttons;
                predicted.joystick_x = last_input.joystick_x;
                predicted.joystick_y = last_input.joystick_y;
            }
        }

        predicted
    }
}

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

    fn input(tick: u64, buttons: u32) -> PlayerInput {
        PlayerInput {
            tick,
            buttons,
            joystick_x: 0,
            joystick_y: 0,
        }
    }

    #[test]
    fn insert_then_get_returns_the_exact_input() {
        let mut b = InputBuffer::new(1, 64);
        b.insert(input(10, 0b101));
        let got = b.get_or_predict(10);
        assert_eq!(got.tick, 10);
        assert_eq!(
            got.buttons, 0b101,
            "confirmed input must be returned verbatim"
        );
    }

    #[test]
    fn last_confirmed_tracks_the_newest_insert_only() {
        let mut b = InputBuffer::new(1, 64);
        b.insert(input(5, 0));
        b.insert(input(9, 0));
        b.insert(input(7, 0)); // older than 9 — must NOT lower last_confirmed
        assert_eq!(b.last_confirmed_tick, 9);
    }

    #[test]
    fn missing_input_predicts_by_repeating_last_confirmed() {
        let mut b = InputBuffer::new(1, 64);
        b.insert(input(4, 0b11));
        // Tick 5 hasn't arrived → predict; GGPO repeats the last confirmed input.
        let p = b.get_or_predict(5);
        assert_eq!(p.tick, 5, "prediction carries the requested tick");
        assert_eq!(
            p.buttons, 0b11,
            "prediction must repeat the last confirmed buttons"
        );
    }

    #[test]
    fn prediction_is_neutral_before_any_input() {
        let b = InputBuffer::new(1, 64);
        let p = b.get_or_predict(3);
        assert_eq!(p, PlayerInput::empty(3), "no history → neutral prediction");
    }

    // The ring buffer indexes by `tick % capacity`. A stale entry sharing a slot
    // with the requested tick must NOT be mistaken for a real input — otherwise a
    // rollback peer would treat an ancient input as confirmed and desync. Two
    // inserts make the correct answer (predict from the last confirmed) differ
    // from the stale slot occupant, so the two cases are distinguishable.
    #[test]
    fn wraparound_slot_is_not_returned_as_a_real_input() {
        let cap = 8;
        let mut b = InputBuffer::new(1, cap);
        b.insert(input(2, 0b1)); // occupies slot 2 (== slot for tick 10)
        b.insert(input(3, 0b10)); // slot 3; now the last confirmed input
                                  // Tick 10 (== 2 + cap) shares slot 2 with the stale tick-2 input.
        let got = b.get_or_predict(2 + cap as u64);
        assert_eq!(got.tick, 10);
        assert_eq!(
            got.buttons, 0b10,
            "tick 10 must be predicted from the last confirmed input (tick 3), not \
             read from the stale tick-2 occupant of its ring slot"
        );
    }

    #[test]
    fn capacity_zero_is_normalized_and_never_panics() {
        let mut b = InputBuffer::new(1, 0);
        b.insert(input(0, 1));
        let _ = b.get_or_predict(0);
        let _ = b.get_or_predict(1000);
    }

    // Tahmin (GGPO tekrar) yalnız buttons'ı değil analog eksenleri de taşımalı;
    // aksi halde girdi gelmeyen karede stick sıfırlanıp karakter sürüklenir.
    #[test]
    fn prediction_carries_joystick_axes_not_just_buttons() {
        let mut b = InputBuffer::new(1, 64);
        b.insert(PlayerInput {
            tick: 4,
            buttons: 0b1,
            joystick_x: -50,
            joystick_y: 77,
        });
        let p = b.get_or_predict(5); // tick 5 gelmedi → son doğrulanan tekrarlanır
        assert_eq!(p.tick, 5);
        assert_eq!(p.buttons, 0b1);
        assert_eq!(p.joystick_x, -50, "joystick_x tahmine taşınmalı");
        assert_eq!(p.joystick_y, 77, "joystick_y tahmine taşınmalı");
    }

    // Aynı tick'e ikinci insert öncekini ezmeli (geç gelen düzeltilmiş girdi kazanır).
    #[test]
    fn insert_overwrites_same_tick_slot_with_latest() {
        let mut b = InputBuffer::new(1, 64);
        b.insert(input(5, 0b001));
        b.insert(input(5, 0b110));
        assert_eq!(
            b.get_or_predict(5).buttons,
            0b110,
            "aynı tick ikinci insert ezmeli"
        );
    }

    // Wire tur-gidişi: i8 eksen işaretleri, u32 buton maskesi ve u64 tick tam korunmalı.
    #[test]
    fn player_input_serde_roundtrip_preserves_signed_axes() {
        let original = PlayerInput {
            tick: 9_000_000_000, // > u32::MAX → u64 alanı doğrular
            buttons: 0xDEAD_BEEF,
            joystick_x: -127,
            joystick_y: 120,
        };
        let bytes = enc(&original);
        let back: PlayerInput = dec(&bytes);
        assert_eq!(back, original);
    }
}
