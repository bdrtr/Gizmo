//! `input::` — the keys, the mouse, the fingers and the first gamepad, as the frame's input has
//! them.
//!
//! Read-only: it never queues a command. Key names are `gizmo_core::input::NAMED_KEYS`'s, case
//! ignored (`"w"`, `"Space"`, `"up"`); gamepad buttons and axes are
//! `gizmo_core::input::NAMED_GAMEPAD_BUTTONS`'s (`"south"`, `"left_stick_x"`). An unknown name is
//! "not pressed" and "0", never an error, so a script written for a key the platform lacks still
//! runs.
//!
//! ```rhai
//! if input::is_just_pressed("space") { this.jump(); }
//! let stick = input::gamepad_axis("left_stick_x");
//! for finger in input::touches() {
//!     let dragged = finger.x - finger.start_x;    // window pixels
//! }
//! ```
//!
//! The first finger also drives the mouse, so a script that reads the mouse works under a finger
//! as it is; `touches` is for what a mouse cannot say: a drag from where it began, several fingers.

use crate::call::{add, frame, map, Outcome};
use gizmo_core::input::{code_from_name, mouse, Gamepad, Input, NAMED_GAMEPAD_BUTTONS};
use rhai::{Array, Dynamic, Module, FLOAT, INT};

/// The `input` module.
pub(crate) fn module() -> Module {
    let mut m = Module::new();
    add(&mut m, "is_pressed", |key: &str| -> Outcome<bool> {
        read("input::is_pressed", |i| {
            code_from_name(key).is_some_and(|c| i.is_key_pressed(c))
        })
    });
    add(&mut m, "is_just_pressed", |key: &str| -> Outcome<bool> {
        read("input::is_just_pressed", |i| {
            code_from_name(key).is_some_and(|c| i.is_key_just_pressed(c))
        })
    });
    add(&mut m, "is_just_released", |key: &str| -> Outcome<bool> {
        read("input::is_just_released", |i| {
            code_from_name(key).is_some_and(|c| i.is_key_just_released(c))
        })
    });
    add(&mut m, "mouse_position", || -> Outcome<rhai::Map> {
        read("input::mouse_position", |i| xy(i.mouse_position()))
    });
    add(&mut m, "mouse_delta", || -> Outcome<rhai::Map> {
        read("input::mouse_delta", |i| xy(i.mouse_delta()))
    });
    add(
        &mut m,
        "is_mouse_pressed",
        |button: &str| -> Outcome<bool> {
            read("input::is_mouse_pressed", |i| {
                mouse_button(button).is_some_and(|b| i.is_mouse_button_pressed(b))
            })
        },
    );

    // Every finger down, in the order they came down; one that lifted this frame is in it once more,
    // with `just_ended`. Positions are window pixels, `y` down, as `ui::window_size` measures them.
    add(&mut m, "touches", || -> Outcome<Array> {
        read("input::touches", |i| {
            i.touches()
                .iter()
                .map(|t| {
                    Dynamic::from_map(map([
                        ("id", INT::try_from(t.id).unwrap_or(INT::MAX).into()),
                        ("x", FLOAT::from(t.position.0).into()),
                        ("y", FLOAT::from(t.position.1).into()),
                        ("start_x", FLOAT::from(t.start.0).into()),
                        ("start_y", FLOAT::from(t.start.1).into()),
                        ("just_started", t.just_started.into()),
                        ("just_ended", t.just_ended.into()),
                    ]))
                })
                .collect()
        })
    });

    // The first gamepad. With nothing plugged in every question answers no, nothing and zero, so
    // a script never has to ask "is there a pad" first.
    add(&mut m, "gamepad_connected", || -> Outcome<bool> {
        read("input::gamepad_connected", |i| i.gamepad().is_some())
    });
    add(&mut m, "gamepad_name", || -> Outcome<Dynamic> {
        read("input::gamepad_name", |i| {
            i.gamepad()
                .map_or(Dynamic::UNIT, |pad| pad.name().to_string().into())
        })
    });
    add(&mut m, "gamepad_pressed", |button: &str| -> Outcome<bool> {
        pad("input::gamepad_pressed", button, Gamepad::is_pressed)
    });
    add(
        &mut m,
        "gamepad_just_pressed",
        |button: &str| -> Outcome<bool> {
            pad(
                "input::gamepad_just_pressed",
                button,
                Gamepad::is_just_pressed,
            )
        },
    );
    add(
        &mut m,
        "gamepad_just_released",
        |button: &str| -> Outcome<bool> {
            pad(
                "input::gamepad_just_released",
                button,
                Gamepad::is_just_released,
            )
        },
    );
    // The DEADZONED value, because a script asking for the stick wants what the player meant,
    // not the sensor's drift.
    add(&mut m, "gamepad_axis", |axis: &str| -> Outcome<FLOAT> {
        read("input::gamepad_axis", |i| {
            let Some(pad) = i.gamepad() else { return 0.0 };
            let value = match axis {
                "left_stick_x" => pad.left_stick().0,
                "left_stick_y" => pad.left_stick().1,
                "right_stick_x" => pad.right_stick().0,
                "right_stick_y" => pad.right_stick().1,
                "left_trigger" => pad.left_trigger(),
                "right_trigger" => pad.right_trigger(),
                _ => 0.0,
            };
            FLOAT::from(value)
        })
    });
    m
}

fn read<R>(call: &str, question: impl FnOnce(&Input) -> R) -> Outcome<R> {
    frame(call, |f| question(&f.input))
}

fn pad(
    call: &str,
    button: &str,
    question: fn(&Gamepad, gizmo_core::input::GamepadButton) -> bool,
) -> Outcome<bool> {
    read(call, |i| {
        let named = NAMED_GAMEPAD_BUTTONS
            .iter()
            .find(|(name, _)| *name == button)
            .map(|(_, b)| *b);
        match (i.gamepad(), named) {
            (Some(pad), Some(b)) => question(pad, b),
            _ => false,
        }
    })
}

fn mouse_button(name: &str) -> Option<u32> {
    match name {
        "left" => Some(mouse::LEFT),
        "right" => Some(mouse::RIGHT),
        "middle" => Some(mouse::MIDDLE),
        _ => None,
    }
}

fn xy((x, y): (f32, f32)) -> rhai::Map {
    map([("x", FLOAT::from(x).into()), ("y", FLOAT::from(y).into())])
}

#[cfg(test)]
mod tests {
    use crate::testing::run_reading_with;
    use gizmo_core::input::{code_from_name, mouse, Input};
    use gizmo_core::World;

    fn holding(held: &[&str], just: &[&str]) -> Input {
        let mut input = Input::new();
        for key in held {
            input.on_key_pressed(code_from_name(key).expect("a known key"));
        }
        input.begin_frame();
        for key in just {
            input.on_key_pressed(code_from_name(key).expect("a known key"));
        }
        input
    }

    fn ask(input: &Input, expr: &str) -> String {
        run_reading_with(&World::new(), input, expr)
    }

    /// Regression, from the Lua table this replaced: 'n' and 'w' shared a code.
    #[test]
    fn n_and_w_keys_do_not_collide() {
        let input = holding(&["w"], &[]);
        assert_eq!(ask(&input, r#"input::is_pressed("w")"#), "true");
        assert_eq!(ask(&input, r#"input::is_pressed("n")"#), "false");
    }

    /// Regression, from the same table: `down` and `right` held each other's codes.
    #[test]
    fn the_arrow_keys_are_not_swapped() {
        let input = holding(&["down"], &[]);
        assert_eq!(ask(&input, r#"input::is_pressed("down")"#), "true");
        assert_eq!(ask(&input, r#"input::is_pressed("right")"#), "false");
    }

    /// A key held since an earlier frame is pressed but not just pressed; one that went down this
    /// frame is both.
    #[test]
    fn is_just_pressed_is_independent_from_held() {
        let input = holding(&["a"], &["d"]);
        assert_eq!(ask(&input, r#"input::is_pressed("a")"#), "true");
        assert_eq!(ask(&input, r#"input::is_just_pressed("a")"#), "false");
        assert_eq!(ask(&input, r#"input::is_just_pressed("d")"#), "true");
    }

    #[test]
    fn key_name_casing_unknown_and_digits() {
        let input = holding(&["space", "1"], &[]);
        assert_eq!(ask(&input, r#"input::is_pressed("SPACE")"#), "true");
        assert_eq!(ask(&input, r#"input::is_pressed("1")"#), "true");
        assert_eq!(ask(&input, r#"input::is_pressed("no_such_key")"#), "false");
    }

    #[test]
    fn the_mouse_reads_as_the_input_has_it() {
        let mut input = Input::new();
        input.on_mouse_moved(120.0, 40.0);
        input.on_mouse_button_pressed(mouse::RIGHT);
        assert_eq!(ask(&input, "input::mouse_position().x"), "120.0");
        assert_eq!(ask(&input, "input::mouse_position().y"), "40.0");
        assert_eq!(ask(&input, r#"input::is_mouse_pressed("right")"#), "true");
        assert_eq!(ask(&input, r#"input::is_mouse_pressed("left")"#), "false");
        assert_eq!(ask(&input, r#"input::is_mouse_pressed("thumb")"#), "false");
    }

    /// A script follows a finger from where it landed to where it lifts; the first one is also the
    /// mouse.
    #[test]
    fn a_script_follows_a_finger_from_where_it_landed() {
        use gizmo_core::input::touch::TouchPhase;

        let mut input = Input::new();
        assert_eq!(ask(&input, "input::touches().len()"), "0");
        input.on_touch(7, TouchPhase::Started, 100.0, 300.0);
        assert_eq!(ask(&input, "input::touches()[0].just_started"), "true");
        input.begin_frame();
        input.on_touch(7, TouchPhase::Moved, 160.0, 290.0);
        input.on_touch(9, TouchPhase::Started, 5.0, 6.0);
        assert_eq!(ask(&input, "input::touches().len()"), "2");
        assert_eq!(
            ask(
                &input,
                "let f = input::touches()[0]; [f.id, f.start_x, f.x, f.start_y, f.y]"
            ),
            "[7, 100.0, 160.0, 300.0, 290.0]"
        );
        assert_eq!(ask(&input, "input::touches()[0].just_started"), "false");
        assert_eq!(ask(&input, "input::mouse_position().x"), "160.0");
        input.begin_frame();
        input.on_touch(7, TouchPhase::Ended, 160.0, 290.0);
        assert_eq!(ask(&input, "input::touches()[0].just_ended"), "true");
        input.begin_frame();
        assert_eq!(ask(&input, "input::touches()[0].id"), "9");
    }

    /// What a game's real `Input` holds turns into what a script reads — including the deadzoned
    /// stick and the trigger that is a button and an axis.
    #[test]
    fn a_script_reads_the_pad_the_engine_holds() {
        use gizmo_core::input::{GamepadAxis, GamepadButton, GamepadId};

        let mut input = Input::new();
        assert_eq!(ask(&input, "input::gamepad_connected()"), "false");
        assert_eq!(ask(&input, r#"input::gamepad_pressed("south")"#), "false");
        assert_eq!(ask(&input, r#"input::gamepad_axis("left_stick_x")"#), "0.0");
        assert_eq!(ask(&input, "type_of(input::gamepad_name())"), "()");

        let pad = GamepadId::new(0);
        input.on_gamepad_connected(pad, "Test Pad");
        input.on_gamepad_button_pressed(pad, GamepadButton::South);
        input.on_gamepad_axis(pad, GamepadAxis::LeftStickX, 1.0);
        input.on_gamepad_axis(pad, GamepadAxis::RightTrigger, 1.0);
        // Inside the deadzone: the script must see a centred stick, not a drifting one.
        input.on_gamepad_axis(pad, GamepadAxis::RightStickY, 0.05);
        assert_eq!(ask(&input, "input::gamepad_connected()"), "true");
        assert_eq!(ask(&input, "input::gamepad_name()"), "Test Pad");
        assert_eq!(ask(&input, r#"input::gamepad_pressed("south")"#), "true");
        assert_eq!(
            ask(&input, r#"input::gamepad_just_pressed("south")"#),
            "true"
        );
        assert_eq!(ask(&input, r#"input::gamepad_pressed("north")"#), "false");
        assert_eq!(
            ask(&input, r#"input::gamepad_axis("left_stick_x") > 0.99"#),
            "true"
        );
        assert_eq!(
            ask(&input, r#"input::gamepad_axis("right_trigger") > 0.99"#),
            "true"
        );
        assert_eq!(
            ask(&input, r#"input::gamepad_axis("right_stick_y")"#),
            "0.0"
        );
        assert_eq!(ask(&input, r#"input::gamepad_axis("no_such_axis")"#), "0.0");

        // And the pad going away must not leave a pressed button behind.
        input.begin_frame();
        input.on_gamepad_disconnected(pad);
        input.begin_frame();
        assert_eq!(ask(&input, "input::gamepad_connected()"), "false");
        assert_eq!(ask(&input, r#"input::gamepad_pressed("south")"#), "false");
    }
}
