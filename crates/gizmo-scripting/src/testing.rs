//! Running a few lines of script in one frame, for the API modules' tests.

use crate::{ScriptCommand, ScriptEngine, ScriptValue};
use gizmo_core::input::Input;
use gizmo_core::World;

/// The path the snippets load under.
const PATH: &str = "test.rhai";

/// `body` as the `on_update` of a fresh engine, run for one frame of 1/60 s against `world`.
fn frame(world: &World, input: &Input, body: &str) -> (ScriptEngine, Result<(), String>) {
    let mut engine = ScriptEngine::new();
    engine
        .load_script_source(PATH, format!("fn on_update(ctx) {{\n{body}\n}}"))
        .unwrap_or_else(|e| panic!("the snippet did not load: {e}"));
    let ran = engine.update(world, input, 1.0 / 60.0);
    (engine, ran)
}

/// The commands `body` queued, in order, not applied.
pub(crate) fn run(world: &World, body: &str) -> Vec<ScriptCommand> {
    let (engine, ran) = frame(world, &Input::default(), body);
    ran.unwrap_or_else(|e| panic!("{e}"));
    engine.command_queue().drain()
}

/// The error `body` ends in; a panic if it runs through.
pub(crate) fn run_err(world: &World, body: &str) -> String {
    let (_, ran) = frame(world, &Input::default(), body);
    ran.expect_err("the snippet was expected to fail")
}

/// What the block `body` evaluates to, as a script would print it.
pub(crate) fn run_reading(world: &World, body: &str) -> String {
    run_reading_with(world, &Input::default(), body)
}

/// [`run_reading`] with this frame's input.
pub(crate) fn run_reading_with(world: &World, input: &Input, body: &str) -> String {
    let (engine, ran) = frame(
        world,
        input,
        &format!("let v = {{ {body} }};\nthis.out = `${{v}}`;"),
    );
    ran.unwrap_or_else(|e| panic!("{e}"));
    match engine.get_global(PATH, "out") {
        Some(ScriptValue::Text(text)) => text,
        other => panic!("{body} read as {other:?}"),
    }
}
