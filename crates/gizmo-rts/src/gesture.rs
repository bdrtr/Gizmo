//! What one press of the selection button meant: a click, a double click or a dragged box.
//!
//! A strategy game reads the same button three ways, and the difference is only distance and
//! time: a press that moves more than [`PointerGesture::drag_px`] before it is released draws a
//! box; one that does not is a click; a click close enough in time and place to the previous one
//! is a double click ("every unit of this kind on screen").

use gizmo_math::Vec2;

/// A finished gesture, reported on release.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Gesture {
    /// Pressed and released in place.
    Click {
        /// Where, in window pixels.
        at: Vec2,
        /// Whether it followed another click quickly and close by.
        double: bool,
    },
    /// Pressed, dragged and released: the rectangle between the two corners.
    Box {
        /// Top-left corner, window pixels.
        min: Vec2,
        /// Bottom-right corner, window pixels.
        max: Vec2,
    },
}

/// Turns presses and releases into [`Gesture`]s. Feed it every frame's button state.
#[derive(Clone, Debug)]
pub struct PointerGesture {
    /// Pixels the pointer may move during a press and still count as a click.
    pub drag_px: f32,
    /// Seconds within which a second click is a double click.
    pub double_s: f64,
    /// Pixels within which a second click is a double click.
    pub double_px: f32,
    pressed_at: Option<Vec2>,
    last_click: Option<(Vec2, f64)>,
}

impl Default for PointerGesture {
    /// 6 px of slack, and a double click within 0.3 s and 6 px: a desktop's usual values.
    fn default() -> Self {
        Self {
            drag_px: 6.0,
            double_s: 0.3,
            double_px: 6.0,
            pressed_at: None,
            last_click: None,
        }
    }
}

impl PointerGesture {
    /// The button went down at `at`.
    pub fn press(&mut self, at: Vec2) {
        self.pressed_at = Some(at);
    }

    /// The button came up at `at`, `now` seconds into the game. `None` if it was never pressed
    /// (a press that began over a UI panel, say).
    pub fn release(&mut self, at: Vec2, now: f64) -> Option<Gesture> {
        let from = self.pressed_at.take()?;
        if from.distance(at) > self.drag_px {
            self.last_click = None;
            return Some(Gesture::Box {
                min: from.min(at),
                max: from.max(at),
            });
        }
        let double = self.last_click.is_some_and(|(where_, when)| {
            now - when <= self.double_s && where_.distance(at) <= self.double_px
        });
        // A double click ends the sequence: a third click starts a new one.
        self.last_click = if double { None } else { Some((at, now)) };
        Some(Gesture::Click { at, double })
    }

    /// The box being drawn right now, while the button is held: `(min, max)` in pixels, or
    /// `None` while the press is still a click.
    pub fn dragging(&self, pointer: Vec2) -> Option<(Vec2, Vec2)> {
        let from = self.pressed_at?;
        (from.distance(pointer) > self.drag_px).then(|| (from.min(pointer), from.max(pointer)))
    }

    /// Forgets a press in progress (the window lost focus, a menu opened).
    pub fn cancel(&mut self) {
        self.pressed_at = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_still_press_is_a_click_and_a_moved_one_a_box() {
        let mut g = PointerGesture::default();
        g.press(Vec2::new(100.0, 100.0));
        assert_eq!(
            g.release(Vec2::new(103.0, 101.0), 0.0),
            Some(Gesture::Click {
                at: Vec2::new(103.0, 101.0),
                double: false
            })
        );
        g.press(Vec2::new(100.0, 100.0));
        assert_eq!(
            g.dragging(Vec2::new(40.0, 150.0)),
            Some((Vec2::new(40.0, 100.0), Vec2::new(100.0, 150.0)))
        );
        assert_eq!(
            g.release(Vec2::new(40.0, 150.0), 1.0),
            Some(Gesture::Box {
                min: Vec2::new(40.0, 100.0),
                max: Vec2::new(100.0, 150.0)
            })
        );
    }

    #[test]
    fn a_quick_second_click_is_double_and_a_third_starts_over() {
        let mut g = PointerGesture::default();
        let at = Vec2::new(50.0, 50.0);
        let click = |g: &mut PointerGesture, t: f64| {
            g.press(at);
            g.release(at, t)
        };
        assert_eq!(
            click(&mut g, 1.0),
            Some(Gesture::Click { at, double: false })
        );
        assert_eq!(
            click(&mut g, 1.2),
            Some(Gesture::Click { at, double: true })
        );
        assert_eq!(
            click(&mut g, 1.3),
            Some(Gesture::Click { at, double: false })
        );
        assert_eq!(
            click(&mut g, 2.0),
            Some(Gesture::Click { at, double: false }),
            "too slow"
        );
    }

    #[test]
    fn a_release_without_a_press_is_nothing() {
        assert_eq!(PointerGesture::default().release(Vec2::ZERO, 0.0), None);
    }
}
