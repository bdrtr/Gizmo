//! A player connected to its bus once its sound is in it, so the bus converts the sound at its own
//! rate from the first sample.
//!
//! rodio's `Player::connect_new` connects a player's queue to a mixer at once, and the mixer
//! builds its rate converter for the queue right then — from what the queue holds then, its empty
//! start, which reads as 48 kHz. The sound appended after came out converted at that rate for the
//! queue's first span: a 400-sample sound at 8 kHz on an 8 kHz output played as 66 samples, and on
//! a 44.1 kHz device the first ~512 samples of every sound would have played 9 % slow (measured
//! 2026-11-26, rodio 0.22.2). Here the player is built apart (`Player::new`), its sound appended,
//! its queue moved onto the sound by taking its first sample (`Primed`), and only then connected:
//! the converter is built for the sound's own rate.
//!
//! `SpatialPlayer` can only be built connected, so a spatial sound is a `Player` with rodio's own
//! `Spatial` stage in front of it, its positions read every 10 ms as `SpatialPlayer` does.
//!
//! **The ears go to that stage the other way round.** rodio's `Spatial` (0.22.2) gives each
//! channel a share that grows with how much *farther* its ear is than the other
//! (`((left − right) / ear distance + 1) / 4 + 0.5`, for the left): handed the ears as they are, a
//! sound on the listener's right came out of the left speaker, 4.4 to 6 dB the louder at any
//! distance (measured 2026-12-23 on the offline mix; Kazma, a side-on game where every sound is
//! to one side or the other). The engine had only ever checked the geometry — that the right ear
//! is the nearer to a sound on the right — and never the sound. Given the ears swapped, the
//! nearer ear's channel is the louder, which is what the stage is for; its other term (one over
//! each ear's distance squared, which [`spatial_gain`](crate::spatial_gain) cancels at the
//! listener's centre) then leans the other way by `(far / near)²`, under a decibel past four
//! metres. `tests/spatial_sides.rs` holds the sound itself.

use rodio::source::{SeekError, Spatial};
use rodio::{ChannelCount, Player, Sample, SampleRate, Source};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A source with its first **frame** already taken, handed out first.
///
/// A whole frame, not one sample: the bus converts a sound span by span, starting each span on
/// what it takes for a frame's first sample, and the span it is told of here is the inner one's
/// plus what is held back. With one sample held, a stereo sound's first span was an odd number
/// of samples — it ended between a left sample and its right — and from the second span on the
/// converter read every frame one sample late: right as left, left as the next frame's right.
/// Nothing shows at the sound's own rate, where the bus converts nothing; at any other (a pitch
/// of 0.97, a Doppler shift) a sound panned hard right came out of the left speaker (measured
/// 2026-12-23: pan 1.0 at pitch 0.97, left 0.337 and right 0.106, where pitch 1.0 gives 0 and
/// 0.354), and a 3D sound in the wrong ear.
pub(crate) struct Primed<S> {
    /// The frame's samples not yet handed out, the next one last.
    first: Vec<Sample>,
    inner: S,
}

impl<S: Source> Primed<S> {
    fn new(mut inner: S) -> Self {
        let mut first = Vec::new();
        // The first sample moves the queue onto its sound: only then are its channels the sound's.
        if let Some(sample) = inner.next() {
            first.push(sample);
            for _ in 1..inner.channels().get() {
                first.extend(inner.next());
            }
        }
        first.reverse();
        Self { first, inner }
    }
}

impl<S: Source> Iterator for Primed<S> {
    type Item = Sample;

    fn next(&mut self) -> Option<Sample> {
        self.first.pop().or_else(|| self.inner.next())
    }
}

impl<S: Source> Source for Primed<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len().map(|n| n + self.first.len())
    }
    fn channels(&self) -> ChannelCount {
        self.inner.channels()
    }
    fn sample_rate(&self) -> SampleRate {
        self.inner.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.first.clear();
        self.inner.try_seek(pos)
    }
}

/// A player on `bus`, `fill`ed (its volume, speed and sound) before it is connected.
pub(crate) fn connect(bus: &rodio::mixer::Mixer, fill: impl FnOnce(&Player)) -> Player {
    let (player, queue) = Player::new();
    fill(&player);
    bus.add(Primed::new(queue));
    player
}

/// A spatial sound: a [`Player`] with rodio's `Spatial` stage in front of its source, which reads
/// the positions set here every 10 ms. Everything else is the player's.
pub(crate) struct SpatialSink {
    player: Player,
    positions: Arc<Mutex<[[f32; 3]; 3]>>,
}

impl SpatialSink {
    /// A spatial sink at `(emitter, left ear, right ear)` on `bus`, its volume and speed set by
    /// `price` and `source` appended before it is connected.
    pub(crate) fn connect<S>(
        bus: &rodio::mixer::Mixer,
        (emitter, left, right): ([f32; 3], [f32; 3], [f32; 3]),
        price: impl FnOnce(&Player),
        source: S,
    ) -> Self
    where
        S: Source + Send + 'static,
    {
        let positions = Arc::new(Mutex::new([emitter, left, right]));
        let read = Arc::clone(&positions);
        let player = connect(bus, |player| {
            price(player);
            // The ears swapped: see the module's docs.
            player.append(Spatial::new(source, emitter, right, left).periodic_access(
                Duration::from_millis(10),
                move |s| {
                    let [e, l, r] = *read
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    s.set_positions(e, r, l);
                },
            ));
        });
        Self { player, positions }
    }

    fn set(&self, k: usize, pos: [f32; 3]) {
        self.positions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)[k] = pos;
    }

    pub(crate) fn set_emitter_position(&self, pos: [f32; 3]) {
        self.set(0, pos);
    }

    pub(crate) fn set_left_ear_position(&self, pos: [f32; 3]) {
        self.set(1, pos);
    }

    pub(crate) fn set_right_ear_position(&self, pos: [f32; 3]) {
        self.set(2, pos);
    }
}

impl std::ops::Deref for SpatialSink {
    type Target = Player;

    fn deref(&self) -> &Player {
        &self.player
    }
}
