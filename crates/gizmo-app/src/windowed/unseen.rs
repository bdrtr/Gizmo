//! A window nobody sees, and the game behind it that goes on.
//!
//! A system that does not show a window gives it no image to draw into, and says so by making the
//! draw wait: on Wayland a covered window's frame under vsync comes back when the window is seen
//! again. The loop waited for the draw, so the game stood still for that long — and with it the
//! match it was playing with somebody else, the session it was hosting, its sounds. Neither Wayland
//! nor Windows tells winit that a window is covered.
//!
//! So the draw says when it waits for the display ([`at_the_display`]), and a frame whose turn comes
//! while it does is played without being drawn ([`Unseen`]).

use super::FrameInstant;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

/// How long the display is waited for before frames go on without it: longer than any display's
/// refresh, shorter than a player on the other end notices.
pub(super) const PATIENCE: Duration = Duration::from_millis(100);
/// After this long the window counts as hidden (`WindowVisibility`).
const HIDDEN: Duration = Duration::from_secs(1);
/// Frames a second while there is nothing to pace them.
const PERIOD: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// When the draw began to wait for the display, in milliseconds since [`epoch`] and one; 0 when it
/// does not wait. A static, as the draw is a free function that may run on the render thread; a
/// process has one window.
static SINCE: AtomicU64 = AtomicU64::new(0);

fn epoch() -> FrameInstant {
    static EPOCH: OnceLock<FrameInstant> = OnceLock::new();
    *EPOCH.get_or_init(FrameInstant::now)
}

/// Runs `wait`, which the display may hold: the acquire and the present.
pub(super) fn at_the_display<R>(wait: impl FnOnce() -> R) -> R {
    let now = epoch().elapsed().as_millis() as u64 + 1;
    SINCE.store(now, Ordering::Relaxed);
    let got = wait();
    SINCE.store(0, Ordering::Relaxed);
    got
}

/// How long the draw has been waiting for the display; `None` when it is at work, or done.
pub(super) fn waited() -> Option<Duration> {
    let since = SINCE.load(Ordering::Relaxed).checked_sub(1)?;
    let now = epoch().elapsed().as_millis() as u64;
    Some(Duration::from_millis(now.saturating_sub(since)))
}

/// Whether the last frames were shown to anybody.
#[derive(Default)]
pub(super) struct Unseen {
    since: Option<FrameInstant>,
    /// `WindowVisibility` was written here, not by the platform.
    told: bool,
}

impl Unseen {
    /// Frames are being played without being drawn.
    pub(super) fn is_on(&self) -> bool {
        self.since.is_some()
    }

    /// How long the loop waits for a draw before it goes on without it.
    pub(super) fn patience(&self) -> Duration {
        if self.is_on() {
            Duration::ZERO
        } else {
            PATIENCE
        }
    }

    /// A frame was played and not drawn. `true` when the window is now to be called hidden.
    pub(super) fn played(&mut self) -> bool {
        let since = *self.since.get_or_insert_with(FrameInstant::now);
        let tell = !self.told && since.elapsed() >= HIDDEN;
        self.told |= tell;
        tell
    }

    /// A frame reached the display. `true` when the window is to be called visible again.
    pub(super) fn presented(&mut self) -> bool {
        self.since = None;
        std::mem::take(&mut self.told)
    }

    /// The least time between two frames' starts, with the game's own cap: no display paces a frame
    /// that is not drawn.
    pub(super) fn period(&self, cap: Option<Duration>) -> Option<Duration> {
        if self.is_on() {
            Some(cap.unwrap_or_default().max(PERIOD))
        } else {
            cap
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The game is not told of a hitch, is told once of a window that stays unseen, and once when it
    /// is back; meanwhile frames are paced, by the game's cap when that is the slower.
    #[test]
    fn an_unseen_window_is_told_once_and_paced() {
        let mut u = Unseen::default();
        assert_eq!((u.patience(), u.period(None)), (PATIENCE, None));
        assert!(!u.played());
        assert!(!u.presented(), "a hitch was told");
        assert!(!u.played());
        assert_eq!(
            (u.patience(), u.period(None)),
            (Duration::ZERO, Some(PERIOD))
        );
        let slow = Duration::from_millis(50);
        assert_eq!(u.period(Some(slow)), Some(slow));
        assert_eq!(u.period(Some(Duration::from_millis(1))), Some(PERIOD));
        std::thread::sleep(HIDDEN);
        assert!(u.played());
        assert!(!u.played());
        assert!(u.presented());
        assert!(!u.presented());
        assert!(!u.is_on());
    }

    /// The loop's wait for a draw ends only when it is the display that holds it.
    #[test]
    fn a_draw_says_when_it_waits_for_the_display() {
        assert_eq!(waited(), None);
        let seen = at_the_display(|| {
            std::thread::sleep(Duration::from_millis(30));
            waited()
        });
        assert!(seen.is_some_and(|w| w >= Duration::from_millis(25)));
        assert_eq!(waited(), None);
    }
}
