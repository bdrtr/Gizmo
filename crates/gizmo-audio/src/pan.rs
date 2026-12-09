//! [`Panned`] — a sound placed to the left or the right, as Web Audio's `StereoPannerNode` places it.
//!
//! A strategy game hears a fight to the left of the camera on the left: Aevum's sounds were made with
//! a `StereoPannerNode`, and a port that played them centred lost where they came from. The gains are
//! the node's, from the Web Audio specification, so a ported game sounds as it did:
//!
//! - a **mono** sound is spread over both channels by an equal-power law: at `x = (pan + 1) / 2`, the
//!   left is `cos(x·π/2)` and the right `sin(x·π/2)` — centred, both at `√½`;
//! - a **stereo** sound keeps its two channels and moves one into the other: panned left (`pan ≤ 0`,
//!   `x = pan + 1`), the left is `l + r·cos(x·π/2)` and the right `r·sin(x·π/2)`; panned right
//!   (`x = pan`), the left is `l·cos(x·π/2)` and the right `r + l·sin(x·π/2)`.
//!
//! More than two channels are passed through as they are: the node is a stereo one.

use rodio::source::SeekError;
use rodio::{ChannelCount, Sample, SampleRate, Source};
use std::f32::consts::FRAC_PI_2;
use std::num::NonZero;
use std::time::Duration;

/// `input`, panned by `pan` in −1 (left) … 1 (right) — see the [module](self).
pub(crate) struct Panned<I: Source> {
    input: I,
    pan: f32,
    /// The right channel of the pair the last `next` began, still to come.
    pending: Option<Sample>,
}

impl<I: Source> Panned<I> {
    pub(crate) fn new(input: I, pan: f32) -> Self {
        Self {
            input,
            pan: pan.clamp(-1.0, 1.0),
            pending: None,
        }
    }

    fn input_channels(&self) -> u16 {
        self.input.channels().get()
    }
}

/// The two output samples of one input frame: a mono sample, or a stereo `(l, r)`.
fn pan_frame(pan: f32, frame: (Sample, Option<Sample>)) -> (Sample, Sample) {
    match frame {
        (s, None) => {
            let x = (pan + 1.0) / 2.0;
            (s * (x * FRAC_PI_2).cos(), s * (x * FRAC_PI_2).sin())
        }
        (l, Some(r)) if pan <= 0.0 => {
            let x = pan + 1.0;
            (l + r * (x * FRAC_PI_2).cos(), r * (x * FRAC_PI_2).sin())
        }
        (l, Some(r)) => {
            let x = pan;
            (l * (x * FRAC_PI_2).cos(), r + l * (x * FRAC_PI_2).sin())
        }
    }
}

impl<I: Source> Iterator for Panned<I> {
    type Item = Sample;

    fn next(&mut self) -> Option<Sample> {
        if let Some(right) = self.pending.take() {
            return Some(right);
        }
        let (left, right) = match self.input_channels() {
            1 => pan_frame(self.pan, (self.input.next()?, None)),
            2 => {
                let l = self.input.next()?;
                pan_frame(self.pan, (l, Some(self.input.next()?)))
            }
            _ => return self.input.next(),
        };
        self.pending = Some(right);
        Some(left)
    }
}

impl<I: Source> Source for Panned<I> {
    fn current_span_len(&self) -> Option<usize> {
        let len = self.input.current_span_len()?;
        Some(if self.input_channels() == 1 {
            len * 2
        } else {
            len
        })
    }

    fn channels(&self) -> ChannelCount {
        match self.input_channels() {
            1 | 2 => NonZero::new(2).expect("two is not zero"),
            _ => self.input.channels(),
        }
    }

    fn sample_rate(&self) -> SampleRate {
        self.input.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.input.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.pending = None;
        self.input.try_seek(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;

    fn run(channels: u16, input: &[f32], pan: f32) -> (u16, Vec<f32>) {
        let src = SamplesBuffer::new(
            NonZero::new(channels).unwrap(),
            NonZero::new(48_000).unwrap(),
            input.to_vec(),
        );
        let p = Panned::new(src, pan);
        let ch = p.channels().get();
        (ch, p.collect())
    }

    fn near(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
    }

    /// A mono sound becomes stereo at the node's equal-power gains: all left, all right, and `√½` each
    /// when centred.
    #[test]
    fn a_mono_sound_is_spread_by_the_equal_power_law() {
        let (ch, left) = run(1, &[1.0, 0.5], -1.0);
        assert_eq!(ch, 2);
        assert!(near(&left, &[1.0, 0.0, 0.5, 0.0]), "{left:?}");
        let (_, right) = run(1, &[1.0], 1.0);
        assert!(near(&right, &[0.0, 1.0]), "{right:?}");
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let (_, centre) = run(1, &[1.0], 0.0);
        assert!(near(&centre, &[h, h]), "{centre:?}");
    }

    /// A stereo sound panned all the way moves its other channel into the near one; half way, the far
    /// channel keeps part of itself.
    #[test]
    fn a_stereo_sound_moves_one_channel_into_the_other() {
        let (ch, left) = run(2, &[0.25, 0.5], -1.0);
        assert_eq!(ch, 2);
        assert!(near(&left, &[0.75, 0.0]), "{left:?}");
        let (_, right) = run(2, &[0.25, 0.5], 1.0);
        assert!(near(&right, &[0.0, 0.75]), "{right:?}");
        let (_, half) = run(2, &[0.25, 0.5], 0.5);
        let c = (0.5 * FRAC_PI_2).cos();
        assert!(near(&half, &[0.25 * c, 0.5 + 0.25 * c]), "{half:?}");
    }
}
