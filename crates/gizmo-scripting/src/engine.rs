use crate::call::{self, Frame};
use crate::commands::{CommandQueue, ScriptCommand};
use gizmo_core::input::Input;
use gizmo_core::World;
use rhai::{CallFnOptions, Dynamic, Engine, EvalAltResult, Scope, AST, FLOAT, INT};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tracing::{debug, error, info, trace, warn};

/// The Rhai scripting engine: loads scripts, calls their hooks with the world in reach, and
/// applies what they asked for.
///
/// One Rhai engine — the API registered once — and per script its compiled form, its constants
/// and its state (`this`). See the crate documentation for what a script looks like.
pub struct ScriptEngine {
    engine: Engine,
    /// Loaded scripts, keyed by path — **ordered**, and that is load-bearing rather than tidy:
    /// `update` runs them in this order, two scripts' commands to the same entity resolve in it,
    /// and this engine's contract is same-platform bit-identical replay. A `HashMap`'s order is
    /// seeded per process.
    loaded_scripts: BTreeMap<String, Loaded>,
    command_queue: Arc<CommandQueue>,
    /// The input, clock and physics events of the frame `update` last ran, kept for the
    /// per-entity hooks that follow it.
    frame: Frame,
    /// What scripts printed, as `(level, message)` pairs: `print(..)` is `"info"`, `debug(..)` is
    /// `"debug"`. The host drains it.
    pub log_queue: Arc<Mutex<Vec<(String, String)>>>,
}

// `Send + Sync` are derived, not written: Rhai's `sync` feature makes its engine, compiled
// scripts, scopes and values thread-safe, and every other field already is. The Lua engine this
// replaced needed an `unsafe impl Sync` and a hand-kept list of methods that must not touch the
// VM; there is no such list now.

impl std::fmt::Debug for ScriptEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptEngine")
            .field("loaded_scripts", &self.loaded_scripts.keys())
            .field("elapsed", &self.frame.elapsed)
            .field("queued_commands", &self.command_queue.len())
            .field(
                "queued_logs",
                &self.log_queue.lock().map(|q| q.len()).unwrap_or(0),
            )
            .finish_non_exhaustive()
    }
}

/// One loaded script.
struct Loaded {
    /// The text it was loaded from, which `reload_if_changed` compares against.
    source: String,
    ast: AST,
    /// The script's top-level `const`s, by name: what any of its functions reads through the
    /// engine's variable resolver (see `compile`).
    constants: rhai::Map,
    /// The script's top-level `let`s, as an object map: `this` in every hook, and what the host
    /// reads and writes through `get_global`/`set_global`.
    state: Dynamic,
    /// How many parameters each hook the script defines takes.
    hooks: BTreeMap<&'static str, usize>,
}

/// The hooks a script may define, and the most parameters each is called with.
///
/// A hook may take fewer — `fn on_entity_update(id, dt)` is called without `props` — but not
/// more: there is nothing to pass.
const HOOKS: [(&str, usize); 3] = [("on_update", 1), ("on_init", 2), ("on_entity_update", 3)];

/// One value a script exposes to the editor.
///
/// Three kinds, because those are the three a property inspector can edit without inventing a
/// widget: a number, a flag, and a name. A script that needs more structure than this wants a
/// map it manages itself, not an inspector row.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ScriptValue {
    /// A number. A script's integers and decimals both arrive as this; handed to a script, it is
    /// a decimal.
    Num(f64),
    /// A flag, shown as a checkbox.
    Bool(bool),
    /// A string, shown as a text field.
    Text(String),
}

impl ScriptValue {
    /// The label the inspector shows for this kind, and what a mismatched override is checked
    /// against: an override whose kind differs from the declaration is never *coerced*, because
    /// silently turning `true` into `1` is how a script starts misbehaving in a way nobody can
    /// trace to the editor.
    ///
    /// It is not *ignored* either. Nothing filters [`Script::properties`] on its way to the
    /// script — see `every_stored_property_reaches_the_script_declared_or_not`. The inspector
    /// shows every stored value and marks the odd ones.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Num(_) => "number",
            Self::Bool(_) => "bool",
            Self::Text(_) => "text",
        }
    }

    /// The value a script holds for this.
    fn to_dynamic(&self) -> Dynamic {
        match self {
            Self::Num(n) => Dynamic::from_float(*n),
            Self::Bool(b) => Dynamic::from_bool(*b),
            Self::Text(t) => t.clone().into(),
        }
    }

    /// This for a value a script holds, when it is a number, a flag or a string.
    fn from_dynamic(value: &Dynamic) -> Option<Self> {
        if let Ok(f) = value.as_float() {
            Some(Self::Num(f))
        } else if let Ok(i) = value.as_int() {
            Some(Self::Num(i as f64))
        } else if let Ok(b) = value.as_bool() {
            Some(Self::Bool(b))
        } else {
            value.clone().into_string().ok().map(Self::Text)
        }
    }
}

/// The ECS component recording which script is attached to an entity.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Script {
    /// Path of the Rhai file. It is also the identity a script is loaded under: entities with the
    /// same path share one script, its state included.
    pub file_path: String,
    /// Has `on_init` run for this entity yet? The play loop runs it before the entity's first
    /// `on_entity_update` and sets this ([`ScriptEngine::init_entity`]).
    ///
    /// `#[serde(default, skip)]`, so it is never written to a scene and always starts false on
    /// load — which is what makes `on_init` run again when a scene is opened.
    #[serde(default, skip)]
    pub initialized: bool,
    /// Per-entity overrides for the properties this script declares.
    ///
    /// Scripts are loaded once per PATH — entities running the same file share its state — so a
    /// per-entity value cannot live there. It lives here and is handed to `on_init` and
    /// `on_entity_update` as their `props`.
    ///
    /// A `BTreeMap` for the same reason the loaded-script map is one: this crate's contract is
    /// same-platform bit-identical replay, and a `HashMap`'s iteration order is seeded per process.
    #[serde(default)]
    pub properties: BTreeMap<String, ScriptValue>,
}

impl Script {
    /// A script component pointing at `path`, not yet initialised and with no property
    /// overrides.
    pub fn new(path: &str) -> Self {
        Self {
            file_path: path.to_string(),
            initialized: false,
            properties: BTreeMap::new(),
        }
    }
}

impl Default for ScriptEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl ScriptEngine {
    /// Default ceiling on the operations a single call into a script may run: `on_update` for one
    /// script, one entity hook, or a script's top level as it loads.
    ///
    /// A runaway guard, not a performance budget: a script that trips it has a bug, and the
    /// alternative is `loop {}` hanging the frame — the window, the editor, the game — with no
    /// signal to catch and no watchdog that could help. The budget is per call, so the runaway
    /// script loses its own frame and the scripts after it still run.
    pub const DEFAULT_OPERATION_BUDGET: u64 = 1_000_000;

    /// The longest string a script may build, in bytes.
    ///
    /// Rhai has no ceiling on its heap as a whole; it bounds each string, array and map instead,
    /// and every call's operations. Together they stop a script that allocates in a loop — the
    /// next push past a bound is an error in that script's hook — long before the process is the
    /// one the OOM killer picks.
    pub const MAX_STRING_BYTES: usize = 1 << 20;
    /// The most elements one array may hold.
    pub const MAX_ARRAY_LEN: usize = 1 << 20;
    /// The most entries one object map may hold.
    pub const MAX_MAP_LEN: usize = 1 << 16;

    /// How deep functions may call each other, and how deeply expressions may nest at a script's
    /// top level and inside a function.
    ///
    /// Rhai's release defaults, set explicitly because its defaults are not one set: a debug
    /// build of Rhai allows 8 call levels and 16 levels of nesting in a function, where a release
    /// build allows 64 and 32. `if ev.status == "enter" && ev.trigger_id == id && ..` in a loop in
    /// a hook is past 16 — measured: two of the demo scripts would not load in a debug build and
    /// did in a release one. A script loads in every build or in none.
    pub const MAX_CALL_LEVELS: usize = 64;
    /// See [`MAX_CALL_LEVELS`](Self::MAX_CALL_LEVELS).
    pub const MAX_EXPR_DEPTH: usize = 64;
    /// See [`MAX_CALL_LEVELS`](Self::MAX_CALL_LEVELS).
    pub const MAX_FUNCTION_EXPR_DEPTH: usize = 32;

    /// A Rhai engine with the engine's API registered, sandboxed and bounded.
    ///
    /// **The sandbox** is Rhai's own: a script reaches only what is registered. Here that is
    /// Rhai's standard library without its clock (a script reading the wall clock would break
    /// replay; `time::` gives the frame's), the engine's modules, and no module resolver — `import`
    /// finds nothing, so a script cannot read another file. `eval` is disabled: a script's code
    /// is what was loaded, never a string it built.
    pub fn new() -> Self {
        let mut engine = Engine::new_raw();
        {
            use rhai::packages::*;
            // Rhai's `StandardPackage` without `BasicTimePackage`, named one by one so a new
            // package in a Rhai update is a decision here, not a surprise in every script.
            let packages = [
                CorePackage::new().as_shared_module(),
                BitFieldPackage::new().as_shared_module(),
                LogicPackage::new().as_shared_module(),
                BasicMathPackage::new().as_shared_module(),
                BasicArrayPackage::new().as_shared_module(),
                BasicBlobPackage::new().as_shared_module(),
                BasicMapPackage::new().as_shared_module(),
                MoreStringPackage::new().as_shared_module(),
            ];
            for package in packages {
                engine.register_global_module(package);
            }
        }
        engine.disable_symbol("eval");
        // A script's constants, in whichever of its functions reads them (see `compile`). A name
        // the function itself declares — a parameter, a `let` — is never answered from here:
        // a precomputed slot (`index > 0`) or a name in the function's scope goes on to the
        // scope. What this answers is read-only, so a constant stays one.
        //
        // `allow(deprecated)`: Rhai marks `on_var` so to say it is volatile, not that it is going
        // away; its note reads "This API is NOT deprecated". A Rhai update that changes it fails
        // to compile here, which is where it should.
        #[allow(deprecated)]
        engine.on_var(|name, index, context| {
            if index > 0 || context.scope().contains(name) {
                return Ok(None);
            }
            Ok(call::constant(name))
        });
        engine.set_max_operations(Self::DEFAULT_OPERATION_BUDGET);
        engine.set_max_string_size(Self::MAX_STRING_BYTES);
        engine.set_max_array_size(Self::MAX_ARRAY_LEN);
        engine.set_max_map_size(Self::MAX_MAP_LEN);
        engine.set_max_call_levels(Self::MAX_CALL_LEVELS);
        engine.set_max_expr_depths(Self::MAX_EXPR_DEPTH, Self::MAX_FUNCTION_EXPR_DEPTH);

        let log_queue = Arc::new(Mutex::new(Vec::new()));
        let log = log_queue.clone();
        engine.on_print(move |text| {
            if let Ok(mut q) = log.lock() {
                q.push(("info".to_string(), text.to_string()));
            }
        });
        let log = log_queue.clone();
        engine.on_debug(move |text, _source, _position| {
            if let Ok(mut q) = log.lock() {
                q.push(("debug".to_string(), text.to_string()));
            }
        });

        let command_queue = Arc::new(CommandQueue::new());
        crate::api_math::register(&mut engine);
        let modules = [
            ("entity", crate::api_entity::module(&command_queue)),
            ("input", crate::api_input::module()),
            ("physics", crate::api_physics::module(&command_queue)),
            ("time", crate::api_time::module()),
            ("animation", crate::api_animation::module(&command_queue)),
            ("fighter", crate::api_fighter::module(&command_queue)),
            ("audio", crate::api_audio::module(&command_queue)),
            ("vehicle", crate::api_vehicle::module(&command_queue)),
            ("ai", crate::api_ai::module(&command_queue)),
        ]
        .into_iter()
        .chain(crate::api_scene::modules(&command_queue));
        for (name, module) in modules {
            engine.register_static_module(name, module.into());
        }

        info!("[Scripting] ScriptEngine started: Rhai, the engine's API registered");
        Self {
            engine,
            loaded_scripts: BTreeMap::new(),
            command_queue,
            frame: Frame::default(),
            log_queue,
        }
    }

    /// Changes the per-call operation ceiling; zero is taken as one, since a budget of none
    /// would fail every script at its first step.
    pub fn set_operation_budget(&mut self, operations: u64) {
        self.engine.set_max_operations(operations.max(1));
    }

    #[tracing::instrument(skip_all, name = "script_load", fields(path = %path))]
    /// Loads (or reloads) the Rhai file at `path`.
    ///
    /// A read, syntax or top-level error comes back as a message rather than a panic.
    pub fn load_script(&mut self, path: &str) -> Result<(), String> {
        let source = std::fs::read_to_string(path).map_err(|e| {
            error!(path, error = %e, "[Scripting] could not read the script");
            format!("could not read the script {path}: {e}")
        })?;
        self.load_script_source(path, source)
    }

    /// [`load_script`](Self::load_script) for a script that is not a file: `source` is loaded
    /// under the name `path`, which is what [`get_global`](Self::get_global),
    /// [`set_global`](Self::set_global) and the hooks name it by.
    ///
    /// What a game that ships its rules inside the binary (`include_str!`) needs.
    /// [`reload_if_changed`](Self::reload_if_changed) has no file to watch for such a script.
    ///
    /// Loading runs the script's top level once, with no world in reach: that is where it
    /// declares its `const`s and its state (`let`), not where it plays.
    pub fn load_script_source(&mut self, path: &str, source: String) -> Result<(), String> {
        let bytes = source.len();
        let loaded = self.compile(source).map_err(|e| {
            error!(path, bytes, error = %e, "[Scripting] the script did not load");
            format!("{path}: {e}")
        })?;
        if self
            .loaded_scripts
            .insert(path.to_string(), loaded)
            .is_some()
        {
            debug!(
                path,
                "[Scripting] reloaded: the previous version and its state are gone"
            );
        }
        info!(path, bytes, "[Scripting] script loaded");
        Ok(())
    }

    /// Compiles `source`, runs its top level, and sorts what that left behind: `const`s stay a
    /// scope every hook is called with, `let`s become the script's state.
    ///
    /// **Constants, wherever they are read.** Rhai's functions are pure: one reads its own
    /// parameters and `let`s and nothing of the script's top level — measured, `const N = 16;`
    /// read inside a helper was "variable not found". The engine's variable resolver answers such
    /// a name from the running script's constants (`call::constant`).
    ///
    /// Not by compiling the script against its constants, which was the first way and looked
    /// lighter: the optimiser then writes the values into every function, but it also wrote an
    /// array constant over a *parameter* of the same name — measured, `fn shadow(LINES) { LINES }`
    /// returned the constant — and it left an array read through a method (`HATLAR.len()`) out.
    ///
    /// The top level runs before there are constants to answer from: a function *it* calls reads
    /// none of them, and is handed what it needs as arguments.
    fn compile(&self, source: String) -> Result<Loaded, String> {
        let mut ast = self.engine.compile(&source).map_err(|e| e.to_string())?;
        let mut top = Scope::new();
        self.engine
            .run_ast_with_scope(&mut top, &ast)
            .map_err(|e| e.to_string())?;
        // Run once; what is kept is its functions.
        ast.clear_statements();

        let mut constants = rhai::Map::new();
        let mut state = rhai::Map::new();
        for (name, constant, value) in top.iter_raw() {
            if constant {
                constants.insert(name.into(), value.clone());
            } else {
                state.insert(name.into(), value.clone());
            }
        }
        let mut hooks = BTreeMap::new();
        for function in ast.iter_functions() {
            let Some((name, most)) = HOOKS.iter().find(|(name, _)| *name == function.name) else {
                continue;
            };
            let count = function.params.len();
            if count > *most {
                return Err(format!(
                    "fn {name} takes {count} parameters; it is called with at most {most}"
                ));
            }
            // Several overloads: the one taking the most of what there is to pass.
            let entry = hooks.entry(*name).or_insert(count);
            *entry = (*entry).max(count);
        }

        Ok(Loaded {
            source,
            ast,
            constants,
            state: Dynamic::from_map(state),
            hooks,
        })
    }

    /// One frame: takes the frame's input, clock and physics events, then runs every loaded
    /// script's `on_update(ctx)` — `ctx.dt` and `ctx.elapsed` in seconds — with `world` in reach.
    ///
    /// **One script's failure does not cancel the others**: a script that throws, or runs out of
    /// its operation budget, loses its own frame, and the error names it. Every failure of the
    /// frame comes back together.
    #[tracing::instrument(skip_all, name = "script_update")]
    pub fn update(&mut self, world: &World, input: &Input, dt: f32) -> Result<(), String> {
        self.frame.dt = dt;
        self.frame.elapsed += dt;
        // What the frame took, not `dt`, which a host may cap: under 20 fps the windowed loop's is
        // 50 ms whatever happened. A world with no clock has only `dt` to go by.
        self.frame.fps = world
            .get_resource::<gizmo_core::time::Time>()
            .map(|time| time.fps())
            .filter(|fps| *fps > 0.0)
            .unwrap_or_else(|| 1.0 / dt.max(1e-4));
        self.frame.input = input.clone();
        let (triggers, collisions) = crate::api_physics::take_events(world);
        self.frame.triggers = triggers;
        self.frame.collisions = collisions;

        let ctx: Dynamic = call::map([
            ("dt", FLOAT::from(dt).into()),
            ("elapsed", FLOAT::from(self.frame.elapsed).into()),
        ])
        .into();
        let Self {
            engine,
            loaded_scripts,
            frame,
            ..
        } = self;
        let mut failures = Vec::new();
        call::within(world, frame, || {
            for (path, script) in loaded_scripts.iter_mut() {
                if let Err(e) = script.call(engine, "on_update", [ctx.clone()]) {
                    warn!(path = %path, error = %e, "[Scripting] on_update failed");
                    failures.push(format!("on_update ({path}): {e}"));
                }
            }
        });
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join(" | "))
        }
    }

    /// Runs `on_init(id, props)` for one entity — what its script does once, when the entity
    /// starts playing — with `world` in reach.
    ///
    /// Returns whether the script is loaded: `Ok(true)` means the entity is initialised (its
    /// `on_init` ran, or the script has none) and its [`Script::initialized`] can be set;
    /// `Ok(false)` means the file has not loaded yet, so the call must be made again once it does.
    pub fn init_entity(
        &mut self,
        world: &World,
        entity_id: u32,
        script_path: &str,
        properties: &BTreeMap<String, ScriptValue>,
    ) -> Result<bool, String> {
        if !self.loaded_scripts.contains_key(script_path) {
            trace!(
                entity_id,
                script_path,
                "[Scripting] init_entity: the script has not loaded yet"
            );
            return Ok(false);
        }
        self.entity_hook(
            world,
            script_path,
            "on_init",
            [INT::from(entity_id).into(), props(properties)],
        )
        .map_err(|e| hook_error("on_init", entity_id, script_path, &e))?;
        Ok(true)
    }

    /// Runs `on_entity_update(id, dt, props)` for one entity, with `world` in reach.
    ///
    /// `props` are that entity's own values: entities running the same file share the script's
    /// state, so a per-entity value cannot live in it. A script not loaded is skipped.
    pub fn update_entity(
        &mut self,
        world: &World,
        entity_id: u32,
        script_path: &str,
        dt: f32,
        properties: &BTreeMap<String, ScriptValue>,
    ) -> Result<(), String> {
        if !self.loaded_scripts.contains_key(script_path) {
            trace!(
                entity_id,
                script_path,
                "[Scripting] update_entity: the script has not loaded, skipped"
            );
            return Ok(());
        }
        self.entity_hook(
            world,
            script_path,
            "on_entity_update",
            [
                INT::from(entity_id).into(),
                FLOAT::from(dt).into(),
                props(properties),
            ],
        )
        .map_err(|e| hook_error("on_entity_update", entity_id, script_path, &e))
    }

    fn entity_hook<const N: usize>(
        &mut self,
        world: &World,
        script_path: &str,
        hook: &str,
        args: [Dynamic; N],
    ) -> Result<(), Box<EvalAltResult>> {
        let Self {
            engine,
            loaded_scripts,
            frame,
            ..
        } = self;
        let Some(script) = loaded_scripts.get_mut(script_path) else {
            return Ok(());
        };
        call::within(world, frame, || script.call(engine, hook, args))
    }

    /// The properties a script DECLARES — its top-level `properties` map:
    ///
    /// ```rhai
    /// const properties = #{ open_speed: 2.4, locked: false };
    /// ```
    ///
    /// The schema and the defaults: the editor lists these names. `let` works as well as `const`.
    /// Anything that is not a number, flag or string is skipped rather than guessed at — a nested
    /// map is the script's own business and not an inspector row.
    pub fn declared_properties(&self, script_path: &str) -> BTreeMap<String, ScriptValue> {
        let Some(script) = self.loaded_scripts.get(script_path) else {
            return BTreeMap::new();
        };
        let declared = script
            .constants
            .get("properties")
            .cloned()
            .or_else(|| script.global("properties"));
        let Some(table) = declared.and_then(|d| d.try_cast::<rhai::Map>()) else {
            return BTreeMap::new();
        };
        table
            .iter()
            .filter_map(|(name, value)| {
                ScriptValue::from_dynamic(value).map(|v| (name.to_string(), v))
            })
            .collect()
    }

    /// A script's state — a top-level `let`, or what its hooks set on `this` — or one of its
    /// constants: what a game's own code reads to show a script's state, a score on the HUD or a
    /// phase to branch on. `None` when the script is not loaded, the name is unset, or the value
    /// is not a number, flag or string.
    pub fn get_global(&self, script_path: &str, name: &str) -> Option<ScriptValue> {
        let script = self.loaded_scripts.get(script_path)?;
        let value = script
            .global(name)
            .or_else(|| script.constants.get(name).cloned())?;
        ScriptValue::from_dynamic(&value)
    }

    /// Sets a value in the script's state, as if its top level had declared it — a flag or a
    /// setting the host decides (`OTO = true` for an automated run, a difficulty). The script
    /// reads it as `this.OTO`.
    ///
    /// # Errors
    /// When the script is not loaded, or `name` is one of its constants.
    pub fn set_global(
        &mut self,
        script_path: &str,
        name: &str,
        value: ScriptValue,
    ) -> Result<(), String> {
        let script = self
            .loaded_scripts
            .get_mut(script_path)
            .ok_or_else(|| format!("{script_path} is not loaded"))?;
        if script.constants.contains_key(name) {
            return Err(format!("{script_path}: {name} is a constant"));
        }
        let mut state = script
            .state
            .write_lock::<rhai::Map>()
            .ok_or_else(|| format!("{script_path}: its state is no longer a map"))?;
        state.insert(name.into(), value.to_dynamic());
        Ok(())
    }

    /// Applies every command in the queue to the world and returns the ones left for the host:
    /// scenes, dialogue, races, the camera, sounds, colours, vehicles.
    #[tracing::instrument(skip_all, name = "script_flush_commands")]
    pub fn flush_commands(&self, world: &mut World, dt: f32) -> Vec<ScriptCommand> {
        let commands = self.command_queue.drain();
        let total = commands.len();
        let unhandled: Vec<ScriptCommand> = commands
            .into_iter()
            .filter_map(|command| crate::apply::apply(world, command, dt))
            .collect();
        if total > 0 {
            trace!(
                total,
                unhandled = unhandled.len(),
                "[Scripting] command queue flushed"
            );
        }
        unhandled
    }

    /// Reloads the script at `path` if its file has changed since it was loaded; whether it did.
    ///
    /// A reload starts the script afresh: its state is what its top level declares, not what the
    /// previous version had made of it.
    pub fn reload_if_changed(&mut self, path: &str) -> Result<bool, String> {
        let current = std::fs::read_to_string(path)
            .map_err(|e| format!("could not read the script {path}: {e}"))?;
        if self
            .loaded_scripts
            .get(path)
            .is_some_and(|s| s.source == current)
        {
            return Ok(false);
        }
        self.load_script_source(path, current)?;
        Ok(true)
    }

    /// Does the script loaded from `path` define a function named `name`?
    pub fn has_function(&self, path: &str, name: &str) -> bool {
        self.loaded_scripts
            .get(path)
            .is_some_and(|s| s.ast.iter_functions().any(|f| f.name == name))
    }

    /// The queue scripts push their commands to.
    pub fn command_queue(&self) -> &Arc<CommandQueue> {
        &self.command_queue
    }

    /// Evaluates `source` on its own — no script, no world — for the tests of the parts of the
    /// API that need neither.
    #[cfg(test)]
    pub(crate) fn eval_float(&self, source: &str) -> Result<FLOAT, String> {
        let value = self
            .engine
            .eval::<Dynamic>(source)
            .map_err(|e| e.to_string())?;
        value
            .as_float()
            .or_else(|_| value.as_int().map(|i| i as FLOAT))
            .map_err(|t| format!("{source} is a {t}, not a number"))
    }
}

impl Loaded {
    /// A value in the script's state.
    fn global(&self, name: &str) -> Option<Dynamic> {
        self.state.read_lock::<rhai::Map>()?.get(name).cloned()
    }

    /// Calls `hook` with as many of `args` as it takes, its state bound as `this`; nothing when
    /// the script does not define it.
    fn call<const N: usize>(
        &mut self,
        engine: &Engine,
        hook: &str,
        args: [Dynamic; N],
    ) -> Result<(), Box<EvalAltResult>> {
        let Some(&count) = self.hooks.get(hook) else {
            return Ok(());
        };
        let args: Vec<Dynamic> = args.into_iter().take(count).collect();
        call::with_constants(&self.constants, || {
            let options = CallFnOptions::new()
                .eval_ast(false)
                .bind_this_ptr(&mut self.state);
            // What a hook returns means nothing: its effects are its commands and its state.
            let _returned = engine.call_fn_with_options::<Dynamic>(
                options,
                &mut Scope::new(),
                &self.ast,
                hook,
                args,
            )?;
            Ok(())
        })
    }
}

/// An entity's property overrides, as the map its hooks take as `props`.
fn props(properties: &BTreeMap<String, ScriptValue>) -> Dynamic {
    properties
        .iter()
        .map(|(name, value)| (name.as_str().into(), value.to_dynamic()))
        .collect::<rhai::Map>()
        .into()
}

/// A per-entity hook's error, logged and worded for the report.
fn hook_error(hook: &str, entity_id: u32, script_path: &str, e: &EvalAltResult) -> String {
    warn!(entity_id, script_path, hook, error = %e, "[Scripting] a hook failed");
    format!("{hook} (entity {entity_id}, {script_path}): {e}")
}

gizmo_core::impl_component!(Script);

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_math::Vec3;

    fn loaded(path: &str, source: &str) -> ScriptEngine {
        let mut engine = ScriptEngine::new();
        engine
            .load_script_source(path, source.to_string())
            .unwrap_or_else(|e| panic!("{e}"));
        engine
    }

    fn frame(engine: &mut ScriptEngine, world: &World) -> Result<(), String> {
        engine.update(world, &Input::default(), 1.0 / 60.0)
    }

    fn logged(engine: &ScriptEngine) -> Vec<String> {
        engine
            .log_queue
            .lock()
            .unwrap()
            .iter()
            .map(|(_, m)| m.clone())
            .collect()
    }

    /// Produces a unique temporary script path that will not collide across parallel test runs.
    fn unique_temp(tag: &str) -> String {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir()
            .join(format!(
                "gizmo_scripting_{tag}_{}_{n}.rhai",
                std::process::id()
            ))
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn script_engine_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ScriptEngine>();
    }

    /// `entity::create` returns the new entity's id, and commands naming it in the same frame land
    /// on it.
    #[test]
    fn spawn_returns_an_id_the_same_frame_can_use() {
        let mut engine = loaded(
            "spawn.rhai",
            r#"
            let made = ();
            fn on_update(ctx) {
                if this.made != () { return; }
                this.made = entity::create("kutu", 1, 2, 3);
                entity::set_position(this.made, 4, 5, 6);
                entity::set_mesh(this.made, "sphere");
            }
            "#,
        );
        let mut world = World::new();
        frame(&mut engine, &world).unwrap();
        engine.flush_commands(&mut world, 0.016);
        let Some(ScriptValue::Num(id)) = engine.get_global("spawn.rhai", "made") else {
            panic!(
                "entity::create returned {:?}",
                engine.get_global("spawn.rhai", "made")
            );
        };
        let id = world.entity(id as u32).expect("the script's entity");
        assert_eq!(
            world
                .query::<&gizmo_core::EntityName>()
                .get(id)
                .map(|n| n.0.clone())
                .as_deref(),
            Some("kutu")
        );
        assert_eq!(
            world
                .query::<&gizmo_physics_core::Transform>()
                .get(id)
                .map(|t| t.position),
            Some(Vec3::new(4.0, 5.0, 6.0)),
            "the position set right after the spawn did not reach it"
        );
        assert_eq!(
            world
                .query::<&gizmo_core::component::MeshSource>()
                .get(id)
                .map(|m| m.0.clone())
                .as_deref(),
            Some("sphere")
        );
    }

    /// An entity's hook spawns with an id too, and names it in the same call.
    #[test]
    fn an_entity_hook_spawns_with_an_id() {
        let mut engine = loaded(
            "key.rhai",
            r#"let got = (); fn on_entity_update(id, dt, props) { this.got = entity::create("anahtar", vec3(0, 0, 0)); }"#,
        );
        let mut world = World::new();
        engine
            .update_entity(&world, 7, "key.rhai", 0.016, &BTreeMap::new())
            .unwrap();
        engine.flush_commands(&mut world, 0.016);
        let Some(ScriptValue::Num(id)) = engine.get_global("key.rhai", "got") else {
            panic!("no id from on_entity_update")
        };
        assert_eq!(
            world
                .query::<&gizmo_core::EntityName>()
                .get(world.entity(id as u32).unwrap())
                .map(|n| n.0.clone())
                .as_deref(),
            Some("anahtar")
        );
    }

    /// The host reads a script's state and sets it; a script reads what the host set as `this`.
    #[test]
    fn the_host_reads_and_sets_a_scripts_state() {
        let mut engine = loaded(
            "score.rhai",
            r#"
            const STEP = 1;
            let score = 0;
            let FAST = false;
            fn on_update(ctx) { this.score += if this.FAST { 10 } else { STEP }; }
            "#,
        );
        let world = World::new();
        frame(&mut engine, &world).unwrap();
        assert_eq!(
            engine.get_global("score.rhai", "score"),
            Some(ScriptValue::Num(1.0))
        );
        engine
            .set_global("score.rhai", "FAST", ScriptValue::Bool(true))
            .unwrap();
        frame(&mut engine, &world).unwrap();
        assert_eq!(
            engine.get_global("score.rhai", "score"),
            Some(ScriptValue::Num(11.0))
        );
        assert_eq!(
            engine.get_global("score.rhai", "STEP"),
            Some(ScriptValue::Num(1.0)),
            "a constant reads as well"
        );
        assert_eq!(engine.get_global("score.rhai", "missing"), None);
        assert!(engine
            .set_global("score.rhai", "STEP", ScriptValue::Num(2.0))
            .is_err());
        assert!(engine
            .set_global("not/loaded.rhai", "x", ScriptValue::Num(1.0))
            .is_err());
    }

    /// A constant reaches every function — the hook and the helpers it calls — and the state
    /// reaches the helpers through `this`.
    #[test]
    fn constants_and_state_reach_the_helpers() {
        let mut engine = loaded(
            "helpers.rhai",
            r#"
            const N = 16;
            let cells = [];
            fn on_update(ctx) { this.grow(); }
            fn grow() { this.cells.push(N); this.last(); }
            fn last() { this.size = this.cells.len() * N; }
            "#,
        );
        frame(&mut engine, &World::new()).unwrap();
        assert_eq!(
            engine.get_global("helpers.rhai", "size"),
            Some(ScriptValue::Num(16.0))
        );
    }

    /// A constant of any kind reaches a helper: a number is written in by the optimiser, an array
    /// is answered by the resolver. A local of the same name still wins, and a constant cannot be
    /// assigned to.
    #[test]
    fn every_kind_of_constant_reaches_the_helpers() {
        let mut engine = loaded(
            "kinds.rhai",
            r#"
            const LINES = [-4.0, 0.0, 4.0];
            const NAMES = #{ first: "bekci1" };
            const COUNT = 3;
            fn on_update(ctx) { this.read(); }
            fn read() {
                this.lines = LINES.len() + COUNT;
                this.first = NAMES.first;
                this.shadowed = shadow(7);
            }
            fn shadow(LINES) { LINES }
            fn assign() { LINES = []; }
            "#,
        );
        frame(&mut engine, &World::new()).unwrap();
        let read = |name| engine.get_global("kinds.rhai", name);
        assert_eq!(read("lines"), Some(ScriptValue::Num(6.0)));
        assert_eq!(read("first"), Some(ScriptValue::Text("bekci1".into())));
        assert_eq!(
            read("shadowed"),
            Some(ScriptValue::Num(7.0)),
            "the parameter, not the constant"
        );

        let mut writer = loaded(
            "write.rhai",
            "const LINES = [1]; fn on_update(ctx) { write(); } fn write() { LINES = []; }",
        );
        let err = frame(&mut writer, &World::new()).unwrap_err();
        assert!(err.contains("LINES"), "{err}");
    }

    /// A colour is the host's to apply (the renderer owns materials): it comes back, naming the
    /// entity the script got from `entity::create`.
    #[test]
    fn set_color_is_handed_to_the_host() {
        let mut engine = loaded(
            "colour.rhai",
            r#"let made = (); fn on_update(ctx) { this.made = entity::create("x", 0, 0, 0); entity::set_color(this.made, 0.1, 0.2, 0.3); }"#,
        );
        let mut world = World::new();
        frame(&mut engine, &world).unwrap();
        let back = engine.flush_commands(&mut world, 0.016);
        let Some(ScriptValue::Num(id)) = engine.get_global("colour.rhai", "made") else {
            panic!("no id")
        };
        assert!(
            back.iter()
                .any(|c| matches!(c, ScriptCommand::SetColor(i, v)
                if *i == id as u32 && *v == gizmo_math::Vec4::new(0.1, 0.2, 0.3, 1.0))),
            "{back:?}"
        );
    }

    /// One script's state is not another's, and neither are its functions: a script that names a
    /// function after part of the API changes nothing for the others.
    #[test]
    fn scripts_are_each_their_own() {
        let mut engine = ScriptEngine::new();
        engine
            .load_script_source(
                "a_writer.rhai",
                r#"let mine = "from-a"; fn vec3(x, y, z) { "CLOBBERED" } fn on_update(ctx) { print(`a sees ${vec3(1, 2, 3)}`); }"#.into(),
            )
            .unwrap();
        engine
            .load_script_source(
                "b_reader.rhai",
                r#"fn on_update(ctx) { print(`b sees ${this.mine} and ${vec3(1, 2, 3)}`); }"#
                    .into(),
            )
            .unwrap();
        frame(&mut engine, &World::new()).unwrap();
        let log = logged(&engine);
        assert!(log.contains(&"a sees CLOBBERED".to_string()), "{log:?}");
        assert!(
            log.contains(&"b sees  and (1.0, 2.0, 3.0)".to_string()),
            "another script's state or function reached this one: {log:?}"
        );
    }

    /// `physics::ground_at` asks the world a question nobody could have answered in advance.
    #[test]
    fn a_script_asks_where_the_ground_is() {
        use gizmo_physics_core::{BodyHandle, Collider, Transform};
        use gizmo_physics_rigid::world::PhysicsWorld;
        use gizmo_physics_rigid::{RigidBody, Velocity};

        let mut world = World::new();
        let mut pw = PhysicsWorld::new();
        // A floor slab whose top sits at y = 2.
        pw.add_body(
            BodyHandle::from_id(0),
            RigidBody::new_static(),
            Transform::new(Vec3::ZERO),
            Velocity::default(),
            Collider::box_collider(Vec3::new(50.0, 2.0, 50.0)),
        );
        world.insert_resource(pw);
        let mut engine = loaded(
            "probe.rhai",
            "let on = (); let off = (); fn on_update(ctx) { this.on = physics::ground_at(0, 0); this.off = type_of(physics::ground_at(500.0, 500.0)); }",
        );
        frame(&mut engine, &world).unwrap();
        let Some(ScriptValue::Num(on)) = engine.get_global("probe.rhai", "on") else {
            panic!("no height over the slab");
        };
        assert!(
            (on - 2.0).abs() < 0.01,
            "the slab's top is at 2.0, read {on}"
        );
        assert_eq!(
            engine.get_global("probe.rhai", "off"),
            Some(ScriptValue::Text("()".into())),
            "no floor there must read as nothing, not as zero"
        );
    }

    /// A script that never returns loses its frame, not the process.
    #[test]
    fn an_endless_loop_ends_the_call_instead_of_the_process() {
        let mut engine = loaded("runaway.rhai", "fn on_update(ctx) { loop { } }");
        engine.set_operation_budget(200_000);
        let started = std::time::Instant::now();
        let err = frame(&mut engine, &World::new()).unwrap_err();
        assert!(err.contains("runaway.rhai"), "{err}");
        assert!(err.to_lowercase().contains("operations"), "{err}");
        assert!(
            started.elapsed().as_secs() < 5,
            "the guard took {:?} — that is a hang with extra steps",
            started.elapsed()
        );
    }

    /// The budget is per call: the runaway loses its own frame, and the next script still runs.
    #[test]
    fn a_runaway_script_does_not_spend_another_scripts_budget() {
        let mut engine = ScriptEngine::new();
        engine.set_operation_budget(200_000);
        // `a_` sorts before `b_`, and scripts run in path order, so the runaway runs first.
        engine
            .load_script_source("a_runaway.rhai", "fn on_update(ctx) { loop { } }".into())
            .unwrap();
        engine
            .load_script_source(
                "b_neighbour.rhai",
                r#"fn on_update(ctx) { print("neighbour ran"); }"#.into(),
            )
            .unwrap();
        assert!(frame(&mut engine, &World::new()).is_err());
        assert!(
            logged(&engine).iter().any(|m| m == "neighbour ran"),
            "the second script never got its turn"
        );
    }

    /// A script that builds without bound hits a size limit in its own hook.
    #[test]
    fn runaway_growth_fails_in_the_script() {
        let mut engine = loaded(
            "hungry.rhai",
            r#"fn on_update(ctx) { let s = "x"; loop { s += s; } }"#,
        );
        let err = frame(&mut engine, &World::new()).unwrap_err();
        assert!(err.to_lowercase().contains("length"), "{err}");
    }

    /// The nesting limits are the same in every build: this loads in a debug build too, where
    /// Rhai's own default allows a function only 16 levels.
    #[test]
    fn a_script_loads_the_same_in_every_build() {
        let engine = loaded(
            "deep.rhai",
            r#"
            fn on_update(ctx) {
                for ev in [#{ status: "enter", a: 1, b: 2 }] {
                    if ev.status == "enter" && ev.a == 1 && ev.b == 2 && ev.a + ev.b == 3 {
                        this.found = [[[ev.a]]];
                    }
                }
            }
            "#,
        );
        assert!(engine.has_function("deep.rhai", "on_update"));
    }

    /// A script runs only what the engine gave it: no `eval`, no `import`, no clock.
    #[test]
    fn the_sandbox_is_what_was_registered() {
        let mut engine = ScriptEngine::new();
        let eval = engine.load_script_source("e.rhai", r#"let x = eval("1");"#.into());
        assert!(eval.is_err(), "eval must be refused");
        let import = engine.load_script_source("i.rhai", r#"import "other" as o;"#.into());
        assert!(import.is_err(), "import must find nothing");
        let clock = engine.load_script_source("t.rhai", "let t = timestamp();".into());
        assert!(clock.is_err(), "the wall clock would break replay");
    }

    /// `on_init`'s three answers: not loaded (`Ok(false)`, try again), loaded with or without
    /// an `on_init` (`Ok(true)`), and an `on_init` that fails (`Err`, naming the hook).
    #[test]
    fn init_entity_says_whether_the_entity_is_initialised() {
        let mut engine = ScriptEngine::new();
        let world = World::new();
        let none = BTreeMap::new();
        assert_eq!(
            engine.init_entity(&world, 1, "absent.rhai", &none),
            Ok(false)
        );
        engine
            .load_script_source(
                "plain.rhai",
                "fn on_entity_update(id, dt, props) { }".into(),
            )
            .unwrap();
        assert_eq!(
            engine.init_entity(&world, 1, "plain.rhai", &none),
            Ok(true),
            "no on_init is nothing to wait for"
        );
        engine
            .load_script_source(
                "count.rhai",
                "let n = 0; fn on_init(id, props) { this.n += id; }".into(),
            )
            .unwrap();
        assert_eq!(engine.init_entity(&world, 5, "count.rhai", &none), Ok(true));
        assert_eq!(
            engine.get_global("count.rhai", "n"),
            Some(ScriptValue::Num(5.0)),
            "on_init ran with the entity's id"
        );
        engine
            .load_script_source("bad.rhai", r#"fn on_init(id) { throw "boom"; }"#.into())
            .unwrap();
        let err = engine
            .init_entity(&world, 1, "bad.rhai", &none)
            .unwrap_err();
        assert!(err.contains("on_init") && err.contains("boom"), "{err}");
    }

    /// A hook may take fewer parameters than it is called with, never more.
    #[test]
    fn a_hook_takes_as_many_parameters_as_it_wants() {
        let mut engine = loaded(
            "few.rhai",
            "let calls = 0; fn on_update() { this.calls += 1; } fn on_entity_update(id) { this.calls += id; }",
        );
        let world = World::new();
        frame(&mut engine, &world).unwrap();
        engine
            .update_entity(&world, 10, "few.rhai", 0.016, &BTreeMap::new())
            .unwrap();
        assert_eq!(
            engine.get_global("few.rhai", "calls"),
            Some(ScriptValue::Num(11.0))
        );
        let err = ScriptEngine::new()
            .load_script_source("many.rhai", "fn on_update(a, b) { }".into())
            .unwrap_err();
        assert!(err.contains("on_update") && err.contains('2'), "{err}");
    }

    /// `physics::set_material` reaches the collider a script added on the same frame: the commands
    /// apply in order. Out-of-range values are clamped; a NaN drops the whole command.
    #[test]
    fn a_script_sets_the_material_of_the_collider_it_just_added() {
        use gizmo_physics_core::Collider;
        let mut world = World::new();
        let ball = world.spawn();
        let block = world.spawn();
        let mut engine = loaded(
            "m.rhai",
            &format!(
                "fn on_update(ctx) {{
                    physics::add_sphere_collider({a}, 0.5);
                    physics::set_material({a}, 0.0, 1.0);
                    physics::add_box_collider({b}, 1, 1, 1);
                    physics::set_material({b}, -2.0, 0.0 / 0.0);
                }}",
                a = ball.id(),
                b = block.id()
            ),
        );
        frame(&mut engine, &world).unwrap();
        engine.flush_commands(&mut world, 0.016);
        {
            let cols = world.query::<&Collider>();
            let m = cols.get(ball).expect("the sphere").material;
            assert_eq!(
                (m.static_friction, m.dynamic_friction, m.restitution),
                (0.0, 0.0, 1.0)
            );
            assert_eq!(
                cols.get(block).expect("the box").material.restitution,
                Collider::sphere(1.0).material.restitution,
                "a NaN drops the command: the box keeps its default material"
            );
        }
        let mut clamp = loaded(
            "c.rhai",
            &format!(
                "fn on_update(ctx) {{ physics::set_material({}, -2.0, 3.0); }}",
                block.id()
            ),
        );
        frame(&mut clamp, &world).unwrap();
        clamp.flush_commands(&mut world, 0.016);
        let m = world
            .query::<&Collider>()
            .get(block)
            .expect("the box")
            .material;
        assert_eq!(
            (m.dynamic_friction, m.restitution),
            (0.0, 1.0),
            "clamped into range"
        );
    }

    /// Scripts run in the order of their paths, whatever order they were loaded in.
    #[test]
    fn scripts_run_in_a_stable_order() {
        let mut engine = ScriptEngine::new();
        for stem in ["c", "a", "b"] {
            engine
                .load_script_source(
                    &format!("{stem}.rhai"),
                    format!(r#"fn on_update(ctx) {{ print("{stem}"); }}"#),
                )
                .unwrap();
        }
        frame(&mut engine, &World::new()).unwrap();
        assert_eq!(logged(&engine), ["a", "b", "c"]);
    }

    #[test]
    fn script_new_starts_uninitialized() {
        let s = Script::new("scripts/player.rhai");
        assert_eq!(s.file_path, "scripts/player.rhai");
        assert!(!s.initialized);
        assert!(s.properties.is_empty());
    }

    #[test]
    fn script_serde_roundtrip_resets_initialized() {
        let mut s = Script::new("a.rhai");
        s.initialized = true;
        let json = serde_json::to_string(&s).unwrap();
        assert!(
            !json.contains("initialized"),
            "a skipped field is not written: {json}"
        );
        let back: Script = serde_json::from_str(&json).unwrap();
        assert_eq!(back.file_path, "a.rhai");
        assert!(!back.initialized, "loads as not yet initialised");
    }

    /// The declaration is read from the script; what is not a number, flag or string is skipped.
    #[test]
    fn declared_properties_are_read_from_the_script() {
        let engine = loaded(
            "declared.rhai",
            r#"const properties = #{ open_speed: 2.4, locked: false, label: "gate", nested: #{ nope: 1 }, steps: 3 };"#,
        );
        let declared = engine.declared_properties("declared.rhai");
        assert_eq!(declared.get("open_speed"), Some(&ScriptValue::Num(2.4)));
        assert_eq!(declared.get("locked"), Some(&ScriptValue::Bool(false)));
        assert_eq!(
            declared.get("label"),
            Some(&ScriptValue::Text("gate".into()))
        );
        assert_eq!(declared.get("steps"), Some(&ScriptValue::Num(3.0)));
        assert!(
            !declared.contains_key("nested"),
            "a map is not an inspector row and must not be guessed at"
        );
        let as_let = loaded("let.rhai", "let properties = #{ speed: 1.5 };");
        assert_eq!(
            as_let.declared_properties("let.rhai").get("speed"),
            Some(&ScriptValue::Num(1.5))
        );
    }

    #[test]
    fn a_script_without_properties_declares_none() {
        let engine = loaded("none.rhai", "fn on_entity_update(id, dt, props) { }");
        assert!(engine.declared_properties("none.rhai").is_empty());
    }

    /// Two entities running the same file each see their own values: the script's state is
    /// shared, so the values cannot live there.
    #[test]
    fn each_entity_sees_its_own_property_values() {
        let mut engine = loaded(
            "doors.rhai",
            "let seen = #{}; fn on_entity_update(id, dt, props) { this.seen[id.to_string()] = props.open_speed; }",
        );
        let world = World::new();
        let speed = |v: f64| BTreeMap::from([("open_speed".to_string(), ScriptValue::Num(v))]);
        engine
            .update_entity(&world, 1, "doors.rhai", 0.016, &speed(1.5))
            .unwrap();
        engine
            .update_entity(&world, 2, "doors.rhai", 0.016, &speed(9.25))
            .unwrap();
        let Some(seen) = engine.loaded_scripts["doors.rhai"]
            .global("seen")
            .and_then(|d| d.try_cast::<rhai::Map>())
        else {
            panic!("no map");
        };
        assert_eq!(seen["1"].as_float(), Ok(1.5));
        assert_eq!(
            seen["2"].as_float(),
            Ok(9.25),
            "the second entity saw the first one's value — the properties are being shared"
        );
    }

    /// **Every** stored value reaches the script — declared or not, right type or not. The editor
    /// once showed the declared default for a mismatched override while the script ran on the
    /// override; whatever the editor draws has to agree with this test.
    #[test]
    fn every_stored_property_reaches_the_script_declared_or_not() {
        let mut engine = loaded(
            "undeclared.rhai",
            r#"
            const properties = #{ open_speed: 2.4, locked: false };
            let speed = (); let locked_type = (); let undeclared = ();
            fn on_entity_update(id, dt, props) {
                this.speed = props.open_speed;
                this.locked_type = type_of(props.locked);
                this.undeclared = props.nobody_declared_me;
            }
            "#,
        );
        let declared = engine.declared_properties("undeclared.rhai");
        assert_eq!(declared.get("locked").map(ScriptValue::kind), Some("bool"));
        assert!(!declared.contains_key("nobody_declared_me"));

        let stored = BTreeMap::from([
            ("open_speed".to_string(), ScriptValue::Num(7.5)),
            // A stale override: the script now declares this as a flag.
            ("locked".to_string(), ScriptValue::Text("yes".to_string())),
            ("nobody_declared_me".to_string(), ScriptValue::Num(42.0)),
        ]);
        engine
            .update_entity(&World::new(), 1, "undeclared.rhai", 0.016, &stored)
            .unwrap();
        let read = |name| engine.get_global("undeclared.rhai", name);
        assert_eq!(read("speed"), Some(ScriptValue::Num(7.5)));
        assert_eq!(
            read("locked_type"),
            Some(ScriptValue::Text("string".into())),
            "the mismatched override is handed over verbatim — NOT ignored"
        );
        assert_eq!(read("undeclared"), Some(ScriptValue::Num(42.0)));
    }

    #[test]
    fn load_missing_file_returns_error() {
        let err = ScriptEngine::new()
            .load_script("/nonexistent/gizmo/definitely_missing_5f2a.rhai")
            .unwrap_err();
        assert!(err.contains("could not read"), "{err}");
    }

    #[test]
    fn a_syntax_error_names_the_script_and_the_place() {
        let err = ScriptEngine::new()
            .load_script_source("broken.rhai", "fn on_update(ctx) { let = ; }".into())
            .unwrap_err();
        assert!(
            err.contains("broken.rhai") && err.contains("line 1"),
            "{err}"
        );
    }

    #[test]
    fn has_function_detects_defined_and_missing() {
        let engine = loaded("has.rhai", "fn on_update(ctx) { }");
        assert!(engine.has_function("has.rhai", "on_update"));
        assert!(!engine.has_function("has.rhai", "on_missing"));
        assert!(!engine.has_function("unloaded.rhai", "on_update"));
    }

    /// The hot-reload state machine: false while unchanged, true on a change, false again after.
    #[test]
    fn reload_if_changed_detects_content_change() {
        let path = unique_temp("reload");
        std::fs::write(&path, "let v = 1;").unwrap();
        let mut engine = ScriptEngine::new();
        engine.load_script(&path).unwrap();
        assert!(!engine.reload_if_changed(&path).unwrap(), "unchanged");
        std::fs::write(&path, "let v = 2;").unwrap();
        assert!(engine.reload_if_changed(&path).unwrap(), "changed");
        assert_eq!(engine.get_global(&path, "v"), Some(ScriptValue::Num(2.0)));
        assert!(!engine.reload_if_changed(&path).unwrap(), "settled");
        std::fs::remove_file(&path).ok();
    }

    /// `print` and `debug` reach the host's log with their levels.
    #[test]
    fn print_and_debug_reach_the_log() {
        let mut engine = loaded(
            "log.rhai",
            r#"fn on_update(ctx) { print("hello"); debug("detail"); }"#,
        );
        frame(&mut engine, &World::new()).unwrap();
        let log = engine.log_queue.lock().unwrap().clone();
        assert!(
            log.contains(&("info".to_string(), "hello".to_string())),
            "{log:?}"
        );
        assert!(
            log.iter()
                .any(|(l, m)| l == "debug" && m.contains("detail")),
            "{log:?}"
        );
    }
}
