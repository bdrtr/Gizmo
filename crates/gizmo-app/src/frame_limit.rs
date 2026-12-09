//! How fast a game asks to be drawn: a frame-rate cap and vertical sync, as a resource the windowed
//! loop reads every frame — a settings menu changes it while the game runs.
//!
//! Without the resource the loop draws as the display and the renderer decide (vsync on, no cap;
//! `GIZMO_VSYNC=0` turns vsync off for measuring a frame).

use std::time::Duration;

/// The frame rate a game asks for. Insert it as a resource; change it whenever.
///
/// The cap holds the start of one frame at least `1 / max_fps` after the start of the last — the loop
/// waits the rest instead of drawing. With vsync on, a cap above the display's rate changes nothing:
/// the display already holds each frame. In the browser the page's animation frames still set the
/// pace; the cap skips some of them.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct FrameLimit {
    /// Frames a second at most; `None`: no cap.
    pub max_fps: Option<f32>,
    /// Wait for the display's refresh before showing a frame (no tearing; at most its rate).
    pub vsync: bool,
}

impl Default for FrameLimit {
    fn default() -> Self {
        Self {
            max_fps: None,
            vsync: true,
        }
    }
}

impl FrameLimit {
    /// At most `max_fps` frames a second (`None`, zero or less: no cap), with or without vsync.
    pub fn new(max_fps: Option<f32>, vsync: bool) -> Self {
        Self {
            max_fps: max_fps.filter(|f| f.is_finite() && *f > 0.0),
            vsync,
        }
    }

    /// The shortest time from one frame's start to the next one's; `None` without a cap.
    #[must_use]
    pub fn period(&self) -> Option<Duration> {
        self.max_fps
            .filter(|f| f.is_finite() && *f > 0.0)
            .map(|f| Duration::from_secs_f64(1.0 / f64::from(f)))
    }
}

/// When the next frame may start: not before `began + period` (the cap), nor before `ended + pace` (the
/// render thread's pacing, zero when it has nothing to say). `None`: at once.
// Only the windowed loop paces frames, and it exists only with `window` and `render` together: a
// build with `window` alone would carry this unused and fail `-D warnings` (the feature powerset
// found it, 2026-11-29).
#[cfg(any(test, all(feature = "window", feature = "render")))]
pub(crate) fn next_frame_at<I>(
    began: I,
    ended: I,
    pace: Duration,
    period: Option<Duration>,
) -> Option<I>
where
    I: Copy + Ord + std::ops::Add<Duration, Output = I>,
{
    let paced = (!pace.is_zero()).then(|| ended + pace);
    let capped = period.map(|p| began + p).filter(|at| *at > ended);
    match (paced, capped) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cap of 50 holds the next start 20 ms after this one's; a frame that took longer starts the next
    /// at once; the render thread's pacing wins when it asks for more; no cap and no pacing: at once.
    /// Zero, negative and infinite caps are no cap.
    #[test]
    fn the_cap_holds_the_next_frame_after_the_last_ones_start() {
        let ms = Duration::from_millis;
        let cap = FrameLimit::new(Some(50.0), false).period();
        assert_eq!(cap, Some(ms(20)));
        assert_eq!(
            next_frame_at(ms(100), ms(105), Duration::ZERO, cap),
            Some(ms(120))
        );
        assert_eq!(
            next_frame_at(ms(100), ms(125), Duration::ZERO, cap),
            None,
            "a slow frame: the next at once"
        );
        assert_eq!(
            next_frame_at(ms(100), ms(105), ms(30), cap),
            Some(ms(135)),
            "the pacing asks for more"
        );
        assert_eq!(next_frame_at(ms(100), ms(105), Duration::ZERO, None), None);
        for f in [0.0, -5.0, f32::INFINITY, f32::NAN] {
            assert_eq!(FrameLimit::new(Some(f), true).period(), None, "{f}");
        }
        assert_eq!(FrameLimit::default(), FrameLimit::new(None, true));
    }
}
