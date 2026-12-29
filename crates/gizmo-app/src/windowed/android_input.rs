//! The activity's input events, read by the engine while a gamepad is connected.
//!
//! winit reads the activity's queue and passes on what a phone's screen and keys do. Of a gamepad it
//! passes on the keys and the first two axes, as a finger at that place: the right stick, the
//! triggers and a d-pad that is an axis (an Xbox pad's, a DualShock's) are lost, and an event is gone
//! from the queue once read. So with a pad connected the queue is read here first, in the
//! `new_events` winit calls just before it reads: the pad's events go to the
//! [`GamepadBackend`](crate::gamepad::GamepadBackend), fingers go on as winit's own touch events, and
//! keys to the input as its keys do (the editor's UI and `with_input` hooks do not see those). With no
//! pad nothing changes.
//!
//! An event that comes between this reading and winit's, moments later, is still winit's. Of a stick
//! that is one step of its travel, and the next one is whole.

use winit::dpi::PhysicalPosition;
use winit::event::{DeviceId, Event, Force, Touch, TouchPhase, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, KeyCode, NamedKey, NativeKey, NativeKeyCode, PhysicalKey};
use winit::platform::android::activity::input::{
    Axis, InputEvent, KeyAction, KeyMapChar, Keycode, MotionAction, MotionEvent,
};
use winit::platform::android::activity::InputStatus;

use super::App;
use crate::android_pad::button_of;

/// What a queue's events are, once read: they are lent only while they are.
enum Taken {
    Touch(Touch),
    Key {
        physical: PhysicalKey,
        logical: Key,
        text: Option<char>,
        pressed: bool,
        repeat: bool,
    },
}

impl<State: 'static> App<State> {
    /// Reads every event waiting for the activity, if a gamepad is connected.
    pub(super) fn take_android_input(&mut self, event_loop: &ActiveEventLoop) {
        let Some(backend) = self.gamepad_backend.as_mut() else {
            return;
        };
        let (true, Some(app), Some(window)) = (
            backend.has_android_pads(),
            crate::android::app(),
            self.window.as_ref().map(|w| w.id()),
        ) else {
            return;
        };
        let Ok(mut events) = app.input_events_iter() else {
            return;
        };
        let mut taken = Vec::new();
        let input = &mut self.input;
        let mut read = |event: &InputEvent| match event {
            InputEvent::MotionEvent(motion) if motion.source().is_joystick_class() => {
                let stick = motion.pointer_at_index(0);
                backend.on_android_pad(input, motion.device_id(), |pad| {
                    Some(pad.motion(|axis| stick.axis_value(Axis::from(axis))))
                });
                InputStatus::Handled
            }
            InputEvent::MotionEvent(motion) => {
                touches(motion, &mut taken);
                InputStatus::Handled
            }
            InputEvent::KeyEvent(key) => {
                let (code, device) = (key.key_code(), key.device_id());
                let pressed = matches!(key.action(), KeyAction::Down);
                let button = button_of(code.into()).filter(|_| backend.has_android_pad(device));
                if let Some(button) = button {
                    backend.on_android_pad(input, device, |pad| {
                        pad.key(button, pressed);
                        None
                    });
                    return InputStatus::Handled;
                }
                // The volume is the system's, as winit leaves it.
                if matches!(
                    code,
                    Keycode::VolumeUp | Keycode::VolumeDown | Keycode::VolumeMute
                ) {
                    return InputStatus::Unhandled;
                }
                let written = app
                    .device_key_character_map(device)
                    .and_then(|map| map.get(code, key.meta_state()));
                let text = match written {
                    Ok(KeyMapChar::Unicode(c)) => Some(c),
                    _ => None,
                };
                taken.push(Taken::Key {
                    physical: physical_key(code),
                    logical: logical_key(code, text),
                    text: text.filter(|_| pressed),
                    pressed,
                    repeat: key.repeat_count() > 0,
                });
                InputStatus::Handled
            }
            _ => InputStatus::Unhandled,
        };
        while events.next(&mut read) {}
        drop(events);
        for event in taken {
            match event {
                Taken::Touch(touch) => self.handle_event(
                    Event::WindowEvent {
                        window_id: window,
                        event: WindowEvent::Touch(touch),
                    },
                    event_loop,
                ),
                Taken::Key {
                    physical,
                    logical,
                    text,
                    pressed,
                    repeat,
                } => {
                    let text = text.map(String::from);
                    self.on_key(physical, &logical, text.as_deref(), pressed, repeat, false);
                }
            }
        }
    }
}

/// A motion event's fingers, as winit gives them: the one that came down or went up, or all that
/// moved.
fn touches(motion: &MotionEvent, taken: &mut Vec<Taken>) {
    let (phase, one) = match motion.action() {
        MotionAction::Down | MotionAction::PointerDown => (TouchPhase::Started, true),
        MotionAction::Up | MotionAction::PointerUp => (TouchPhase::Ended, true),
        MotionAction::Move => (TouchPhase::Moved, false),
        MotionAction::Cancel => (TouchPhase::Cancelled, false),
        _ => return,
    };
    let acting = motion.pointer_index();
    for pointer in motion.pointers() {
        if one && pointer.pointer_index() != acting {
            continue;
        }
        taken.push(Taken::Touch(Touch {
            device_id: DeviceId::dummy(),
            phase,
            location: PhysicalPosition::new(pointer.x() as f64, pointer.y() as f64),
            force: Some(Force::Normalized(pointer.pressure() as f64)),
            id: pointer.pointer_id() as u64,
        }));
    }
}

/// What a key wrote, or its name for one that writes nothing: the back button's is all that has no
/// place on a keyboard.
fn logical_key(code: Keycode, text: Option<char>) -> Key {
    match (code, text) {
        (Keycode::Back, _) => Key::Named(NamedKey::BrowserBack),
        (_, Some(c)) if !c.is_control() => Key::Character(String::from(c).as_str().into()),
        _ => Key::Unidentified(NativeKey::Android(code.into())),
    }
}

/// Where a key is, as winit has it.
fn physical_key(code: Keycode) -> PhysicalKey {
    PhysicalKey::Code(match code {
        Keycode::A => KeyCode::KeyA,
        Keycode::B => KeyCode::KeyB,
        Keycode::C => KeyCode::KeyC,
        Keycode::D => KeyCode::KeyD,
        Keycode::E => KeyCode::KeyE,
        Keycode::F => KeyCode::KeyF,
        Keycode::G => KeyCode::KeyG,
        Keycode::H => KeyCode::KeyH,
        Keycode::I => KeyCode::KeyI,
        Keycode::J => KeyCode::KeyJ,
        Keycode::K => KeyCode::KeyK,
        Keycode::L => KeyCode::KeyL,
        Keycode::M => KeyCode::KeyM,
        Keycode::N => KeyCode::KeyN,
        Keycode::O => KeyCode::KeyO,
        Keycode::P => KeyCode::KeyP,
        Keycode::Q => KeyCode::KeyQ,
        Keycode::R => KeyCode::KeyR,
        Keycode::S => KeyCode::KeyS,
        Keycode::T => KeyCode::KeyT,
        Keycode::U => KeyCode::KeyU,
        Keycode::V => KeyCode::KeyV,
        Keycode::W => KeyCode::KeyW,
        Keycode::X => KeyCode::KeyX,
        Keycode::Y => KeyCode::KeyY,
        Keycode::Z => KeyCode::KeyZ,
        Keycode::Keycode0 => KeyCode::Digit0,
        Keycode::Keycode1 => KeyCode::Digit1,
        Keycode::Keycode2 => KeyCode::Digit2,
        Keycode::Keycode3 => KeyCode::Digit3,
        Keycode::Keycode4 => KeyCode::Digit4,
        Keycode::Keycode5 => KeyCode::Digit5,
        Keycode::Keycode6 => KeyCode::Digit6,
        Keycode::Keycode7 => KeyCode::Digit7,
        Keycode::Keycode8 => KeyCode::Digit8,
        Keycode::Keycode9 => KeyCode::Digit9,
        Keycode::Numpad0 => KeyCode::Numpad0,
        Keycode::Numpad1 => KeyCode::Numpad1,
        Keycode::Numpad2 => KeyCode::Numpad2,
        Keycode::Numpad3 => KeyCode::Numpad3,
        Keycode::Numpad4 => KeyCode::Numpad4,
        Keycode::Numpad5 => KeyCode::Numpad5,
        Keycode::Numpad6 => KeyCode::Numpad6,
        Keycode::Numpad7 => KeyCode::Numpad7,
        Keycode::Numpad8 => KeyCode::Numpad8,
        Keycode::Numpad9 => KeyCode::Numpad9,
        Keycode::NumpadAdd => KeyCode::NumpadAdd,
        Keycode::NumpadSubtract => KeyCode::NumpadSubtract,
        Keycode::NumpadMultiply => KeyCode::NumpadMultiply,
        Keycode::NumpadDivide => KeyCode::NumpadDivide,
        Keycode::NumpadEnter => KeyCode::NumpadEnter,
        Keycode::NumpadEquals => KeyCode::NumpadEqual,
        Keycode::NumpadComma => KeyCode::NumpadComma,
        Keycode::NumpadDot => KeyCode::NumpadDecimal,
        Keycode::NumLock => KeyCode::NumLock,
        Keycode::DpadLeft => KeyCode::ArrowLeft,
        Keycode::DpadRight => KeyCode::ArrowRight,
        Keycode::DpadUp => KeyCode::ArrowUp,
        Keycode::DpadDown => KeyCode::ArrowDown,
        Keycode::F1 => KeyCode::F1,
        Keycode::F2 => KeyCode::F2,
        Keycode::F3 => KeyCode::F3,
        Keycode::F4 => KeyCode::F4,
        Keycode::F5 => KeyCode::F5,
        Keycode::F6 => KeyCode::F6,
        Keycode::F7 => KeyCode::F7,
        Keycode::F8 => KeyCode::F8,
        Keycode::F9 => KeyCode::F9,
        Keycode::F10 => KeyCode::F10,
        Keycode::F11 => KeyCode::F11,
        Keycode::F12 => KeyCode::F12,
        Keycode::Space => KeyCode::Space,
        Keycode::Escape => KeyCode::Escape,
        Keycode::Enter => KeyCode::Enter,
        Keycode::Tab => KeyCode::Tab,
        Keycode::PageUp => KeyCode::PageUp,
        Keycode::PageDown => KeyCode::PageDown,
        Keycode::MoveHome => KeyCode::Home,
        Keycode::MoveEnd => KeyCode::End,
        Keycode::Insert => KeyCode::Insert,
        Keycode::Del => KeyCode::Backspace,
        Keycode::ForwardDel => KeyCode::Delete,
        Keycode::Copy => KeyCode::Copy,
        Keycode::Paste => KeyCode::Paste,
        Keycode::Cut => KeyCode::Cut,
        Keycode::MediaPlayPause => KeyCode::MediaPlayPause,
        Keycode::MediaStop => KeyCode::MediaStop,
        Keycode::MediaNext => KeyCode::MediaTrackNext,
        Keycode::MediaPrevious => KeyCode::MediaTrackPrevious,
        Keycode::Plus => KeyCode::Equal,
        Keycode::Minus => KeyCode::Minus,
        Keycode::Equals => KeyCode::Equal,
        Keycode::Semicolon => KeyCode::Semicolon,
        Keycode::Slash => KeyCode::Slash,
        Keycode::Backslash => KeyCode::Backslash,
        Keycode::Comma => KeyCode::Comma,
        Keycode::Period => KeyCode::Period,
        Keycode::Apostrophe => KeyCode::Quote,
        Keycode::Grave => KeyCode::Backquote,
        Keycode::Sysrq => KeyCode::PrintScreen,
        Keycode::Break => KeyCode::Pause,
        Keycode::ScrollLock => KeyCode::ScrollLock,
        Keycode::Yen => KeyCode::IntlYen,
        Keycode::Kana => KeyCode::Lang1,
        Keycode::KatakanaHiragana => KeyCode::KanaMode,
        Keycode::CtrlLeft => KeyCode::ControlLeft,
        Keycode::CtrlRight => KeyCode::ControlRight,
        Keycode::ShiftLeft => KeyCode::ShiftLeft,
        Keycode::ShiftRight => KeyCode::ShiftRight,
        Keycode::AltLeft => KeyCode::AltLeft,
        Keycode::AltRight => KeyCode::AltRight,
        Keycode::MetaLeft => KeyCode::SuperLeft,
        Keycode::MetaRight => KeyCode::SuperRight,
        Keycode::LeftBracket => KeyCode::BracketLeft,
        Keycode::RightBracket => KeyCode::BracketRight,
        Keycode::Power => KeyCode::Power,
        Keycode::Sleep => KeyCode::Sleep,
        Keycode::Wakeup => KeyCode::WakeUp,
        _ => return PhysicalKey::Unidentified(NativeKeyCode::Android(code.into())),
    })
}
