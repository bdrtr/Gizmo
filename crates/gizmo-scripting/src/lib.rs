#![deny(clippy::undocumented_unsafe_blocks)]
#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! (`undocumented_unsafe_blocks` is a RATCHET: this crate carries no `unsafe` block without a
//! `// SAFETY:` line stating why it is sound, and the lint keeps it that way. Every crate in the
//! workspace except `gizmo-core` is at zero and denies it; `gizmo-core`'s ECS internals are the
//! measured remainder — see docs/ENGINE.md. This one forbids `unsafe` outright since its Lua VM,
//! which needed an `unsafe impl Sync`, gave way to Rhai.)
//! Gizmo Scripting — game logic in [Rhai](https://rhai.rs) scripts.
//!
//! Rhai is pure Rust, so scripts run wherever the engine does: the desktop, the browser and
//! Android alike. A script reads the world while one of its hooks runs; what it changes is queued
//! as [`ScriptCommand`]s into a [`CommandQueue`], and the [`ScriptEngine`] applies them at a point
//! of the frame the host chooses ([`ScriptEngine::flush_commands`]).
//!
//! ## Usage
//! ```
//! use gizmo_core::input::Input;
//! use gizmo_core::World;
//! use gizmo_math::Vec3;
//! use gizmo_physics_core::Transform;
//! use gizmo_scripting::ScriptEngine;
//!
//! let mut world = World::new();
//! let player = world.spawn();
//! world.add_component(player, Transform::new(Vec3::ZERO));
//!
//! let mut scripts = ScriptEngine::new();
//! // `load_script("scripts/player.rhai")` reads it from a file.
//! let source = format!("fn on_update(ctx) {{ entity::set_position({}, 1, 2, 3); }}", player.id());
//! scripts.load_script_source("player.rhai", source).unwrap();
//!
//! // Each frame:
//! let (input, dt) = (Input::default(), 1.0 / 60.0);
//! scripts.update(&world, &input, dt).unwrap(); // runs `on_update`; commands are queued
//! scripts.flush_commands(&mut world, dt); // the queue is applied to the World here
//!
//! // The script never wrote the World itself — the command it queued did, at flush time.
//! let pos = world.query::<&Transform>().get(player).unwrap().position;
//! assert_eq!(pos, Vec3::new(1.0, 2.0, 3.0));
//! ```
//!
//! ## A script
//! ```rhai
//! const SPEED = 4.0;             // a constant: every function reads it
//! let player = ();               // state: `this.player` in every hook
//! let jumps = 0;
//!
//! fn on_init(id, props) { this.player = id; }
//!
//! fn on_update(ctx) {
//!     if input::is_just_pressed("Space") { this.jump(); }
//! }
//!
//! fn jump() {                    // a helper, called as `this.jump()` so it sees the state
//!     entity::set_velocity(this.player, 0, SPEED, 0);
//!     this.jumps += 1;
//! }
//! ```
//!
//! The top level runs once, when the script loads, with no world in reach: it declares the
//! script's constants (`const`) and its state (`let`). The state lives on `this`; the host reads
//! and writes it with [`ScriptEngine::get_global`] and [`ScriptEngine::set_global`].
//!
//! ## Hooks a script defines
//! - `on_update(ctx)` — once a frame, for every loaded script; `ctx.dt` and `ctx.elapsed` in
//!   seconds.
//! - `on_init(id, props)` — once per entity carrying a [`Script`], before that entity's first
//!   `on_entity_update`: on the first frame, or the frame it was spawned
//!   ([`ScriptEngine::init_entity`]).
//! - `on_entity_update(id, dt, props)` — every frame, per entity. Entities running the same file
//!   share its state; `props` is the entity's own [`Script::properties`].
//!
//! A hook may take fewer parameters than these.
//!
//! ## The API
//! - Everywhere: `vec3(x, y, z)` with `+ - *` and `/`, `.length()`, `.normalize()`, `.dot(b)`,
//!   `.cross(b)`, `.distance(b)`, `.lerp(b, t)`; `quat(x, y, z, w)`; `clamp(v, lo, hi)`,
//!   `lerp(a, b, t)`; `print(..)` and `debug(..)` reach [`ScriptEngine::log_queue`].
//! - `entity::` — read and write position, rotation, scale, velocity; `look_at` a point (the
//!   front, `−Z`, is where a camera looks and a light shines); `create` and `create_prefab`
//!   return the new id at once (not `spawn`: Rhai reserves the word); `destroy`, `set_name`,
//!   `set_mesh`, `set_color` (applied by the host; with a mesh and a colour the entity is drawn),
//!   `exists`.
//! - `input::` — keys, mouse buttons and movement, the fingers on a touchscreen (`touches`),
//!   gamepads.
//! - `physics::` — forces and impulses; bodies and colliders, a collider's friction and
//!   restitution (`set_material`); `ground_at(x, z)`; the trigger and collision events since the
//!   last frame, each once (`triggers`, `collisions`).
//! - `time::` — the frame's `dt`, `elapsed`, `fps`.
//! - `animation::` — play clips with a cross-fade, their speed and state.
//! - `fighter::` — moves and frame data, health, hit-stop and hit-stun, the input buffer, combos,
//!   this frame's hits.
//! - `ai::` — navigation agents and their targets.
//! - `camera::add(id)` (the camera the frame is drawn from), `light::sun(id, r, g, b, intensity)`,
//!   `ui::text(id, words, size, x, y[, dx, dy])` pinned to a point of the window and
//!   `ui::set_text(id, words)`, `ui::window_size()` — so a whole game, its view and its HUD
//!   included, can be a script.
//! - `audio::`, `scene::`, `dialogue::`, `cutscene::`, `race::`, `camera::`, `light::`, `ui::`,
//!   `vehicle::` — queued and handed back to the host by [`ScriptEngine::flush_commands`]; the
//!   facade's play loop answers them.
//!
//! ## What a script cannot do
//! Read a file, `import` a module, `eval` a string, or read the wall clock. Each call into a
//! script has an operation budget, and strings, arrays and maps have a size limit, so a runaway
//! script fails its own hook instead of hanging or exhausting the process.

mod api_ai;
mod api_animation;
mod api_audio;
mod api_entity;
mod api_fighter;
mod api_input;
mod api_math;
mod api_physics;
mod api_scene;
mod api_time;
mod api_vehicle;
mod apply;
mod call;
pub mod commands;

/// The Rhai engine, the `Script` component and the per-entity update path.
pub mod engine;

#[cfg(test)]
mod testing;

pub use commands::{CommandQueue, ScriptCommand};

pub use engine::{Script, ScriptEngine, ScriptValue};

/// Registers the scripting layer's serializable scene components (currently
/// [`Script`]) into a scene `ComponentRegistry`.
///
/// Call this from the layer that wires both scenes and scripting together (the
/// app / editor / facade) so that `gizmo-scene` itself stays free of any
/// dependency on `gizmo-scripting`. Without this call a scene round-trips fine,
/// it simply won't (de)serialize `Script` components.
pub fn register_script_components(reg: &mut gizmo_core::registry::ComponentRegistry) {
    reg.register_serializable::<Script>("Script")
        .expect("built-in component 'Script' registration must not conflict");
}
