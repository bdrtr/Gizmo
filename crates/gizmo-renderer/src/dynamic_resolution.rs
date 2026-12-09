//! **Dynamic resolution**: the scene's render scale follows the GPU's time on a frame, so a frame that
//! does not fit its budget is drawn at fewer pixels until it does, and at more again when there is room.
//!
//! A game sets the scale it wants ([`Renderer::set_render_scale`](crate::Renderer::set_render_scale)); with
//! [`DynamicResolution`] on ([`Renderer::set_dynamic_resolution`](crate::Renderer::set_dynamic_resolution))
//! that is the ceiling, and the scene is drawn at it times a factor this module keeps: lowered while the
//! GPU's frame time is over [`DynamicResolution::budget`], raised again while it is well under, never below
//! [`DynamicResolution::min_scale`] of the frame. Only the scene: the UI is drawn at the frame's size
//! whatever the scale (`Renderer::set_render_scale`).
//!
//! What it fits to is the GPU's own time on a frame, from its timestamps
//! ([`GpuTimer::frame_times`](crate::gpu_timer::GpuTimer::frame_times)) — not the frame's period, which a
//! frame cap or vsync holds still however busy the GPU is. A device without timestamps (a browser) has no
//! timer, and the scale stays the game's.
//!
//! It moves in steps of [`STEP`] and waits between them: a size the scene has not been drawn at means new
//! targets for it (`Renderer::with_view_targets`), and a frame time moves from frame to frame by more than
//! a step is worth. The frames are averaged a `WINDOW` (fifteen) at a time: down when a window's average is over the
//! budget; up when `CALM` (six) windows in a row are well under it, or — to find a scale that only just fits,
//! after a moment that was not the game (a level loading) brought it down — when windows a little under it
//! have gone on for a while. Such a try that does not fit comes back down, and the wait before the next one
//! doubles: a scale at the edge is tried less and less often instead of going up and down.

/// The factor's step: a twentieth of the game's scale.
pub const STEP: f32 = 0.05;
/// Frames averaged into one decision.
const WINDOW: u32 = 15;
/// Windows in a row under [`ROOM`] before the scale goes up a step.
const CALM: u32 = 6;
/// Under this share of the budget a window is calm.
const ROOM: f32 = 0.8;
/// Under this share a window fits, with a little to spare: after [`TRY`] of them in a row a step up is tried.
const FITS: f32 = 0.95;
/// Windows a try waits for at first (six seconds at 30 fps), and at most, as tries that did not fit double it.
const TRY: u32 = 12;
const TRY_MAX: u32 = 240;

/// How a scene's resolution follows the GPU ([module docs](self)).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct DynamicResolution {
    /// The GPU time a frame may take, in milliseconds: a 30 fps frame has 33.3, and some of that is
    /// best left free.
    pub budget: f32,
    /// The least scale of the frame's size the scene is drawn at, whatever the GPU takes. 0.5 by default.
    pub min_scale: f32,
}

impl DynamicResolution {
    /// Frames fitted to `budget` milliseconds of GPU time, drawn at no less than half the frame's size.
    #[must_use]
    pub fn new(budget: f32) -> Self {
        Self {
            budget: budget.max(0.1),
            min_scale: 0.5,
        }
    }

    /// The same, drawn at no less than `scale` of the frame's size.
    #[must_use]
    pub fn with_min_scale(mut self, scale: f32) -> Self {
        self.min_scale = scale.clamp(crate::renderer::RENDER_SCALE_MIN, 1.0);
        self
    }
}

/// The factor the game's scale is drawn at, and what it is being decided from.
#[derive(Clone, Debug)]
pub(crate) struct ScaleFollower {
    pub(crate) settings: DynamicResolution,
    /// 1 or less, in [`STEP`]s.
    factor: f32,
    /// This window's frames: their total time in milliseconds, and how many.
    sum: f32,
    count: u32,
    /// Calm windows in a row, and windows that fit in a row.
    calm: u32,
    fits: u32,
    /// The windows a try waits for now, and the windows since the last step up.
    wait: u32,
    since_up: u32,
}

impl ScaleFollower {
    pub(crate) fn new(settings: DynamicResolution) -> Self {
        Self {
            settings,
            factor: 1.0,
            sum: 0.0,
            count: 0,
            calm: 0,
            fits: 0,
            wait: TRY,
            since_up: u32::MAX,
        }
    }

    /// The factor on the game's scale now.
    #[cfg(test)]
    fn factor(&self) -> f32 {
        self.factor
    }

    /// The scale a scene is drawn at: `chosen`, the game's, times the factor — at least
    /// [`DynamicResolution::min_scale`], and never above `chosen`.
    pub(crate) fn scale(&self, chosen: f32) -> f32 {
        (chosen * self.factor).max(self.settings.min_scale.min(chosen))
    }

    /// Takes the GPU's time on the frames read back since the last call (milliseconds); true when the factor
    /// moved. `chosen` is the game's scale, which bounds how far down the factor can go.
    pub(crate) fn update(&mut self, frames: &[f32], chosen: f32) -> bool {
        let mut moved = false;
        for &ms in frames.iter().filter(|ms| ms.is_finite() && **ms > 0.0) {
            self.sum += ms;
            self.count += 1;
            if self.count >= WINDOW {
                moved |= self.decide(self.sum / self.count as f32, chosen);
                self.sum = 0.0;
                self.count = 0;
            }
        }
        moved
    }

    /// One window's verdict, from its `average` frame time in milliseconds.
    fn decide(&mut self, average: f32, chosen: f32) -> bool {
        let budget = self.settings.budget;
        // The least factor: where the scale reaches the floor.
        let least = (self.settings.min_scale / chosen.max(1e-3)).min(1.0);
        let step = |f: f32| (f / STEP).round() * STEP;
        self.calm = if average < budget * ROOM {
            self.calm + 1
        } else {
            0
        };
        self.fits = if average < budget * FITS {
            self.fits + 1
        } else {
            0
        };
        self.since_up = self.since_up.saturating_add(1);
        if average > budget && self.factor > least + 1e-4 {
            // Down by what the pixels would take back (time over budget, as a share of the frame's pixels,
            // the scale's square) — at least a step, at most four.
            let want = self.factor * (budget / average).sqrt();
            self.factor = step(want)
                .clamp(self.factor - 4.0 * STEP, self.factor - STEP)
                .max(least);
            // A try that did not fit: the next waits twice as long.
            if self.since_up <= 2 {
                self.wait = (self.wait * 2).min(TRY_MAX);
            }
            self.calm = 0;
            self.fits = 0;
            return true;
        }
        if self.factor < 1.0 - 1e-4 && (self.calm >= CALM || self.fits >= self.wait) {
            self.factor = (step(self.factor) + STEP).min(1.0);
            self.calm = 0;
            self.fits = 0;
            self.since_up = 0;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(follower: &mut ScaleFollower, ms: f32, frames: usize, chosen: f32) {
        for _ in 0..frames {
            follower.update(&[ms], chosen);
        }
    }

    /// Over budget, the scale comes down — by what the pixels give back, in steps — and stops where the
    /// frame fits; it does not move on a frame or two.
    #[test]
    fn a_frame_over_budget_comes_down_until_it_fits() {
        let mut f = ScaleFollower::new(DynamicResolution::new(30.0));
        // A frame that is 10 ms of geometry and 30 ms of pixels at the full scale.
        let cost = |f: &ScaleFollower| 10.0 + 30.0 * f.scale(1.0) * f.scale(1.0);
        assert!(!f.update(&[60.0], 1.0), "one late frame is not a trend");
        for _ in 0..400 {
            let ms = cost(&f);
            f.update(&[ms], 1.0);
        }
        assert!(
            cost(&f) <= 30.0 * 1.02,
            "it fits: {} ms at {}",
            cost(&f),
            f.scale(1.0)
        );
        assert!(
            f.scale(1.0) >= 0.75,
            "and not far below what fits: {}",
            f.scale(1.0)
        );
        assert_eq!((f.factor() / STEP).round() * STEP, f.factor(), "in steps");
    }

    /// Well under budget, it goes back up — a step at a time, slowly — to the game's own scale and no further.
    #[test]
    fn room_to_spare_brings_it_back_up_to_the_games_scale() {
        let mut f = ScaleFollower::new(DynamicResolution::new(30.0));
        run(&mut f, 60.0, 60, 0.8);
        let low = f.factor();
        assert!(low < 1.0);
        run(&mut f, 10.0, (WINDOW * CALM) as usize - 1, 0.8);
        assert_eq!(f.factor(), low, "not before it has waited");
        run(&mut f, 10.0, 2000, 0.8);
        assert_eq!(f.factor(), 1.0);
        assert!(
            (f.scale(0.8) - 0.8).abs() < 1e-6,
            "the game's scale is the ceiling"
        );
    }

    /// Never under the floor, whatever the GPU takes; and the floor is never above the game's own scale.
    #[test]
    fn it_stops_at_the_floor() {
        let mut f = ScaleFollower::new(DynamicResolution::new(16.0).with_min_scale(0.5));
        run(&mut f, 500.0, 1000, 0.67);
        assert!((f.scale(0.67) - 0.5).abs() < 1e-3, "{}", f.scale(0.67));
        let g = ScaleFollower::new(DynamicResolution::new(16.0).with_min_scale(0.9));
        assert!(
            (g.scale(0.67) - 0.67).abs() < 1e-6,
            "a floor above the game's scale leaves it alone"
        );
    }

    /// After a long calm, a heavy stretch is seen within a window — the past does not dilute it.
    #[test]
    fn a_long_calm_does_not_hide_a_heavy_stretch() {
        let mut f = ScaleFollower::new(DynamicResolution::new(30.0));
        run(&mut f, 20.0, 20_000, 1.0);
        assert_eq!(f.factor(), 1.0);
        run(&mut f, 45.0, WINDOW as usize, 1.0);
        assert!(f.factor() < 1.0, "one window over budget brings it down");
    }

    /// Just under the budget but not by much, it holds still — no hunting.
    #[test]
    fn inside_the_band_it_holds() {
        let mut f = ScaleFollower::new(DynamicResolution::new(30.0));
        run(&mut f, 50.0, 30, 1.0);
        let held = f.factor();
        run(&mut f, 29.0, 3000, 1.0);
        assert_eq!(f.factor(), held);
    }

    /// A moment that was not the game — a level loading — brings it down; once frames fit again, a little under
    /// the budget, it goes back to the scale that fits. (On a phone the load took the scale from 67 % to 64 %,
    /// and with 30 ms frames against a 31 ms budget it never came back.)
    #[test]
    fn it_comes_back_after_a_load() {
        let mut f = ScaleFollower::new(DynamicResolution::new(31.0));
        run(&mut f, 100.0, WINDOW as usize, 1.0);
        assert!(f.factor() < 1.0, "the load brings it down");
        // 30 ms at the game's scale; less below it.
        // (the load can take it down four steps at once; each comes back after `TRY` windows that fit)
        for _ in 0..(WINDOW * TRY * 5) {
            let ms = 12.0 + 18.0 * f.factor() * f.factor();
            f.update(&[ms], 1.0);
        }
        assert_eq!(f.factor(), 1.0);
    }

    /// At the edge — the game's scale a little over budget, the step below a little under — it tries the scale
    /// above now and then, less and less often: a handful of tries in five minutes, not one every few seconds.
    #[test]
    fn at_the_edge_it_tries_less_and_less() {
        let mut f = ScaleFollower::new(DynamicResolution::new(31.0));
        let mut ups = 0;
        let mut was = f.factor();
        for _ in 0..(30 * 300) {
            // (31.5 ms at the game's scale, 29.4 a step below: under `FITS` of the budget)
            let ms = 10.0 + 21.5 * f.factor() * f.factor();
            f.update(&[ms], 1.0);
            if f.factor() > was {
                ups += 1;
            }
            was = f.factor();
        }
        assert!(f.factor() < 1.0, "the game's scale does not fit");
        assert!((1..=6).contains(&ups), "tries in five minutes: {ups}");
    }
}
