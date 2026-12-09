//! [`UiScale`] — one number that makes every pixel of a layout bigger or smaller.

use gizmo_math::Vec2;

/// How big a UI pixel is on screen: every [`Val::Px`](crate::Val::Px) of every `Style` (sizes,
/// padding, gaps, insets) is multiplied by it, and so is the font size of a `Text` that sits on a
/// UI node. Insert it as a resource; without one the scale is `1`.
///
/// A menu laid out for 1280×720 does not fit a 472×492 window, which is what a tiling window
/// manager hands a game — `birlestir` measured it. [`fit`](Self::fit) names the size the layout
/// was designed for and scales it to the window every frame, the whole layout or nothing cut off;
/// [`fixed`](Self::fixed) is a plain factor, for a "UI size" setting or a high-DPI screen.
///
/// The layout is computed in *layout pixels* (the window divided by the factor) and written to
/// each [`Node`](crate::Node) in window pixels, so everything that reads a `Node` — hit testing,
/// drags, drop targets, the facade's drawing — needs to know nothing. A
/// [`Scroll`](crate::Scroll)'s offset stays in window pixels for the same reason.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiScale {
    design: Option<Vec2>,
    factor: f32,
}

impl Default for UiScale {
    fn default() -> Self {
        Self::fixed(1.0)
    }
}

impl UiScale {
    /// The smallest factor allowed, so a minimised window does not divide by zero.
    pub const MIN: f32 = 0.05;

    /// A fixed factor: `2.0` draws every layout pixel as two window pixels.
    #[must_use]
    pub fn fixed(factor: f32) -> Self {
        let factor = if factor.is_finite() {
            factor.max(Self::MIN)
        } else {
            1.0
        };
        Self {
            design: None,
            factor,
        }
    }

    /// Scales a layout designed for `width` × `height` to the window: the largest factor at which
    /// both still fit, up or down, recomputed every frame as the window changes.
    #[must_use]
    pub fn fit(width: f32, height: f32) -> Self {
        Self {
            design: Some(Vec2::new(width.max(1.0), height.max(1.0))),
            factor: 1.0,
        }
    }

    /// The factor in effect — for `fit`, the one the last layout used.
    #[must_use]
    pub fn factor(&self) -> f32 {
        self.factor
    }

    pub(crate) fn set_factor(&mut self, factor: f32) {
        self.factor = factor;
    }

    /// Window pixels per layout pixel on a display of `density` frame pixels per logical pixel: a
    /// layout pixel is a logical pixel, so a [`fixed`](Self::fixed) factor is multiplied by the
    /// density. A [`fit`](Self::fit) already measures the window itself and needs no help.
    #[must_use]
    pub fn on_display(&self, density: f32) -> f32 {
        if self.design.is_some() {
            self.factor
        } else {
            self.factor * density
        }
    }

    /// The factor for a window of `window` pixels.
    #[must_use]
    pub fn factor_for(&self, window: Vec2) -> f32 {
        match self.design {
            Some(d) if window.x > 0.0 && window.y > 0.0 => {
                (window.x / d.x).min(window.y / d.y).max(Self::MIN)
            }
            Some(_) => self.factor,
            None => self.factor,
        }
    }
}

/// Window pixels per layout pixel in `world` now: what every `Val::Px` is multiplied by on its way
/// to the screen — the [`UiScale`] on the display's density
/// ([`DisplayScale`](gizmo_core::window::DisplayScale)), the density alone without one.
///
/// A node placed at a point found in window pixels — the pointer, a unit's head through
/// `world_to_screen` — goes at that point divided by it. Before 2026-12-07 the facade's strategy
/// overlays put window pixels straight into `Val::Px`, right on a desktop (where this is 1) and off
/// by this factor elsewhere: a health bar 7 % right of its soldier on a phone.
#[must_use]
pub fn window_px_per_layout_px(world: &gizmo_core::World) -> f32 {
    let density = world
        .get_resource::<gizmo_core::window::DisplayScale>()
        .map_or(1.0, |d| d.get());
    let k = world
        .get_resource::<UiScale>()
        .map_or(density, |s| s.on_display(density));
    if k.is_finite() && k > 0.0 {
        k
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_takes_the_tighter_axis_and_fixed_is_fixed() {
        let s = UiScale::fit(1280.0, 720.0);
        assert_eq!(s.factor_for(Vec2::new(640.0, 720.0)), 0.5);
        assert_eq!(s.factor_for(Vec2::new(2560.0, 2000.0)), 2.0);
        assert_eq!(
            s.factor_for(Vec2::new(0.0, 0.0)),
            1.0,
            "a minimised window keeps the last factor"
        );
        assert_eq!(UiScale::fixed(1.5).factor_for(Vec2::new(100.0, 100.0)), 1.5);
        assert_eq!(UiScale::fixed(0.0).factor(), UiScale::MIN);
        assert_eq!(UiScale::fixed(f32::NAN).factor(), 1.0);
    }

    /// A phone's density reaches a fixed factor; a `fit` has measured the window already.
    #[test]
    fn a_fixed_factor_scales_with_the_display_and_a_fit_does_not() {
        assert_eq!(UiScale::fixed(2.0).on_display(1.5), 3.0);
        let mut world = gizmo_core::World::new();
        assert_eq!(window_px_per_layout_px(&world), 1.0);
        world.insert_resource(gizmo_core::window::DisplayScale::from_window(
            1500.0, 2400.0, 2.0,
        ));
        world.insert_resource(UiScale::fixed(0.5));
        assert!(
            (window_px_per_layout_px(&world) - 0.625).abs() < 1e-6,
            "0.5 of a density of 1.25"
        );
        let mut fit = UiScale::fit(1280.0, 720.0);
        fit.set_factor(0.5);
        assert_eq!(fit.on_display(1.5), 0.5);
    }
}
