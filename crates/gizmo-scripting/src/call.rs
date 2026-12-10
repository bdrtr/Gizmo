//! What a script's call into the engine can reach while it runs, and how its arguments arrive.
//!
//! # The world, for the length of a hook
//!
//! A Rhai native function is `'static`: it is registered once and cannot hold the `&World` a hook
//! was called with. Yet half of the API is a question about that world — where is this entity,
//! what is the ground height at (x, z), which fighter is mid-move — and `entity::create` has to
//! reserve an id from the world's allocator to return it.
//!
//! So [`within`] lends the world (and the [`Frame`]) to the calls made inside it, through a
//! scoped thread-local: set for the length of one hook, gone the moment it returns, panic or not.
//! A function that reads it outside — at a script's top level, which runs at load with no world —
//! gets an error naming the call, never a stale value.
//!
//! The Lua engine this replaced copied the world into tables at the top of every frame instead —
//! every position, velocity, name and fighter, whether a script asked or not — and answered only
//! a few questions, such as the ground's height, at call time. Per-entity hooks read that copy
//! after the frame's first commands had already moved things. A read here is the world as it
//! stands when the script asks.

use gizmo_core::input::Input;
use gizmo_core::World;
use rhai::{Dynamic, EvalAltResult, FuncRegistration, Module, RhaiNativeFunc, INT};

scoped_tls::scoped_thread_local!(static WORLD: World);
scoped_tls::scoped_thread_local!(static FRAME: Frame);
scoped_tls::scoped_thread_local!(static CONSTANTS: rhai::Map);

/// What a frame hands its scripts besides the world: the input, the clock, and the physics events
/// of every step since the scripts last ran.
///
/// Taken once per [`ScriptEngine::update`](crate::ScriptEngine::update) and kept until the next,
/// so the frame's per-entity hooks read the same input and the same events as its `on_update`.
#[derive(Default)]
pub(crate) struct Frame {
    /// The frame's input, as the host handed it to `update`.
    pub(crate) input: Input,
    /// Seconds this frame stands for.
    pub(crate) dt: f32,
    /// Seconds since the engine was made, summed from `dt`.
    pub(crate) elapsed: f32,
    /// Frames per second, from how long the frame took (`Time::fps`).
    pub(crate) fps: f32,
    /// `physics::triggers()`: every trigger event since the last update, each once.
    pub(crate) triggers: rhai::Array,
    /// `physics::collisions()`: every collision event since the last update, each once.
    pub(crate) collisions: rhai::Array,
}

/// Runs `run` with `world` and `frame` in reach of every native function it calls.
pub(crate) fn within<R>(world: &World, frame: &Frame, run: impl FnOnce() -> R) -> R {
    WORLD.set(world, || FRAME.set(frame, run))
}

/// Runs `run` with the calling script's constants in reach of [`constant`].
pub(crate) fn with_constants<R>(constants: &rhai::Map, run: impl FnOnce() -> R) -> R {
    CONSTANTS.set(constants, run)
}

/// The running script's constant `name`: what the engine's variable resolver answers with.
pub(crate) fn constant(name: &str) -> Option<Dynamic> {
    if !CONSTANTS.is_set() {
        return None;
    }
    CONSTANTS.with(|constants| constants.get(name).cloned())
}

/// What a native function returns: its value, or an error the script's hook reports.
pub(crate) type Outcome<T> = Result<T, Box<EvalAltResult>>;

/// Reads the world the running hook was given; an error naming `call` outside a hook.
pub(crate) fn world<R>(call: &str, read: impl FnOnce(&World) -> R) -> Outcome<R> {
    if WORLD.is_set() {
        Ok(WORLD.with(read))
    } else {
        Err(outside_a_hook(call))
    }
}

/// Reads the running frame; an error naming `call` outside a hook.
pub(crate) fn frame<R>(call: &str, read: impl FnOnce(&Frame) -> R) -> Outcome<R> {
    if FRAME.is_set() {
        Ok(FRAME.with(read))
    } else {
        Err(outside_a_hook(call))
    }
}

fn outside_a_hook(call: &str) -> Box<EvalAltResult> {
    format!(
        "{call} reads the running game: call it from a hook (on_update, on_init, \
         on_entity_update), not from the script's top level, which runs once when it loads"
    )
    .into()
}

/// An entity id as a script holds it — an integer — as the engine's `u32`.
pub(crate) fn id(call: &str, value: INT) -> Outcome<u32> {
    u32::try_from(value).map_err(|_| format!("{call}: {value} is not an entity id").into())
}

/// A number as a script wrote it, integer or decimal.
///
/// Rhai keeps the two apart and does not turn one into the other for a call, so a function taking
/// a decimal would refuse `entity::set_position(id, 0, 1, 0)` with "function not found". Every
/// number the API takes therefore arrives as a `Dynamic` and comes through here.
pub(crate) fn num(call: &str, value: &Dynamic) -> Outcome<f32> {
    if let Ok(f) = value.as_float() {
        Ok(f as f32)
    } else if let Ok(i) = value.as_int() {
        Ok(i as f32)
    } else {
        Err(format!("{call}: expected a number, got {}", value.type_name()).into())
    }
}

/// A count of frames as a script wrote it: a whole number, not negative.
pub(crate) fn frames(call: &str, value: INT) -> Outcome<u32> {
    u32::try_from(value).map_err(|_| format!("{call}: {value} is not a count of frames").into())
}

/// Adds `func` to `module` as `name`.
///
/// **Volatile**, every one: an API call either queues a command or reads the running game, so its
/// answer to the same arguments is not the same twice. A function Rhai believes non-volatile may
/// be evaluated once by the optimiser, while the script compiles — `entity::set_position(1, 0, 0,
/// 0)` would then queue its command at load, and never again.
pub(crate) fn add<A: 'static, const N: usize, const X: bool, R, F>(
    module: &mut Module,
    name: &str,
    func: F,
) where
    // Rhai's `Variant`, which it implements for exactly these and names only with `internals`.
    R: std::any::Any + Clone + Send + Sync,
    F: RhaiNativeFunc<A, N, X, R, true> + Send + Sync + 'static,
{
    FuncRegistration::new(name)
        .with_volatility(true)
        .set_into_module(module, func);
}

/// A Rhai object map from `(key, value)` pairs.
pub(crate) fn map<const N: usize>(entries: [(&str, Dynamic); N]) -> rhai::Map {
    entries
        .into_iter()
        .map(|(key, value)| (key.into(), value))
        .collect()
}
