//! What a gamepad's keys and axes are on Android, as the engine's own: the table alone, so that a
//! desk can test it. The events come in through [`GamepadBackend`](crate::gamepad::GamepadBackend).

use gizmo_core::input::{GamepadAxis, GamepadButton};

/// `MotionEvent.AXIS_*`, those a gamepad has.
pub(crate) mod axis {
    pub const X: u32 = 0;
    pub const Y: u32 = 1;
    pub const Z: u32 = 11;
    pub const RZ: u32 = 14;
    pub const HAT_X: u32 = 15;
    pub const HAT_Y: u32 = 16;
    pub const LTRIGGER: u32 = 17;
    pub const RTRIGGER: u32 = 18;
    pub const GAS: u32 = 22;
    pub const BRAKE: u32 = 23;
}

/// How far a trigger is pulled, or a d-pad's axis pushed, to count as pressed.
const PRESSED: f32 = 0.5;

/// The button a `KeyEvent.KEYCODE_*` of a gamepad is, by where it sits: Android names the faces as an
/// Xbox pad does, A below and X on the left.
pub(crate) fn button_of(keycode: u32) -> Option<GamepadButton> {
    Some(match keycode {
        19 => GamepadButton::DPadUp,
        20 => GamepadButton::DPadDown,
        21 => GamepadButton::DPadLeft,
        22 => GamepadButton::DPadRight,
        96 => GamepadButton::South,
        97 => GamepadButton::East,
        98 => GamepadButton::C,
        99 => GamepadButton::West,
        100 => GamepadButton::North,
        101 => GamepadButton::Z,
        102 => GamepadButton::LeftBumper,
        103 => GamepadButton::RightBumper,
        104 => GamepadButton::LeftTrigger,
        105 => GamepadButton::RightTrigger,
        106 => GamepadButton::LeftStick,
        107 => GamepadButton::RightStick,
        108 => GamepadButton::Start,
        109 => GamepadButton::Select,
        110 => GamepadButton::Mode,
        _ => return None,
    })
}

/// What one pad's keys and axes say, kept apart: a d-pad is keys on one pad and an axis pair on
/// another, a trigger is often both, and either letting go does not let go of the other.
#[derive(Default)]
pub(crate) struct PadState {
    keys: Vec<GamepadButton>,
    pushed: Vec<GamepadButton>,
}

impl PadState {
    /// A key went down or came up.
    pub(crate) fn key(&mut self, button: GamepadButton, down: bool) {
        self.keys.retain(|b| *b != button);
        if down {
            self.keys.push(button);
        }
    }

    /// The axes as a motion event gives them, all of them in every event: `value` answers for an
    /// `AXIS_*`, zero for one the pad does not have. Down is positive on Android; the engine's up is.
    pub(crate) fn motion(&mut self, value: impl Fn(u32) -> f32) -> [(GamepadAxis, f32); 6] {
        let left = value(axis::LTRIGGER).max(value(axis::BRAKE));
        let right = value(axis::RTRIGGER).max(value(axis::GAS));
        let (across, down) = (value(axis::HAT_X), value(axis::HAT_Y));
        self.pushed.clear();
        for (pushed, button) in [
            (left, GamepadButton::LeftTrigger),
            (right, GamepadButton::RightTrigger),
            (-across, GamepadButton::DPadLeft),
            (across, GamepadButton::DPadRight),
            (-down, GamepadButton::DPadUp),
            (down, GamepadButton::DPadDown),
        ] {
            if pushed >= PRESSED {
                self.pushed.push(button);
            }
        }
        [
            (GamepadAxis::LeftStickX, value(axis::X)),
            (GamepadAxis::LeftStickY, -value(axis::Y)),
            (GamepadAxis::RightStickX, value(axis::Z)),
            (GamepadAxis::RightStickY, -value(axis::RZ)),
            (GamepadAxis::LeftTrigger, left),
            (GamepadAxis::RightTrigger, right),
        ]
    }

    /// Whether `button` is held, by a key or an axis.
    pub(crate) fn holds(&self, button: GamepadButton) -> bool {
        self.keys.contains(&button) || self.pushed.contains(&button)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_button_has_one_key() {
        for button in GamepadButton::ALL {
            let keys = (0..400).filter(|k| button_of(*k) == Some(button)).count();
            assert_eq!(keys, 1, "{button:?}");
        }
    }

    /// A pad that gives its d-pad and triggers as axes, as an Xbox or a DualShock does.
    #[test]
    fn axes_are_sticks_triggers_and_a_d_pad() {
        let mut pad = PadState::default();
        let axes = pad.motion(|a| match a {
            axis::Y => 1.0,
            axis::Z => 0.25,
            axis::RZ => -0.5,
            axis::GAS => 0.8,
            axis::HAT_Y => -1.0,
            _ => 0.0,
        });
        let of = |axis| axes.iter().find(|(a, _)| *a == axis).unwrap().1;
        assert_eq!(of(GamepadAxis::LeftStickY), -1.0, "pulled back is down");
        assert_eq!(of(GamepadAxis::RightStickX), 0.25);
        assert_eq!(of(GamepadAxis::RightStickY), 0.5);
        assert_eq!(of(GamepadAxis::RightTrigger), 0.8);
        assert!(pad.holds(GamepadButton::RightTrigger));
        assert!(pad.holds(GamepadButton::DPadUp) && !pad.holds(GamepadButton::DPadDown));
        assert!(!pad.holds(GamepadButton::LeftTrigger));
    }

    /// The axis at rest does not let go of a key that is down.
    #[test]
    fn a_stick_moved_does_not_let_go_of_a_d_pad_key() {
        let mut pad = PadState::default();
        pad.key(GamepadButton::DPadLeft, true);
        pad.motion(|a| if a == axis::X { 1.0 } else { 0.0 });
        assert!(pad.holds(GamepadButton::DPadLeft));
        pad.key(GamepadButton::DPadLeft, false);
        assert!(!pad.holds(GamepadButton::DPadLeft));
    }
}
