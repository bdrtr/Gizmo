//! One frame of a *running* game — the step the editor's ▶ Play takes, and the step an exported
//! game takes.
//!
//! **Why it is one function.** Studio's Build/Export ships `gizmo_runtime`, and that binary's
//! contract is "what Play mode does": it is how the export can promise that the game you shipped
//! behaves like the game you were just looking at. A contract written down in prose drifts the
//! first time one of the two sides is edited and nobody notices for a release. Written as a
//! shared function it cannot: there is one accumulator, one script order, one step size.
//!
//! What legitimately differs between the two is not the work but **who hears about it** — a
//! broken script is a red line in the editor's console and a line on stderr in a shipped game —
//! so the reporting is injected ([`PlayReport`]) and none of the decisions are.
//!
//! What is deliberately *not* here: hot-reload (an authoring tool, and the editor's own asset
//! watcher drives it), and the editor's default `ActionMap` scaffolding — bindings a game
//! actually needs belong in its scene. Both stay on the studio side. The fighter system that
//! scaffolding was written for is no longer commented out anywhere: the fight clock
//! (`fighter_frame_system`) runs here, on the fixed step, for both paths.

use crate::core::World;
use gizmo_core::Entity;

/// The fixed simulation step: 60 Hz, and the value both paths have always used.
///
/// It is the **gameplay** tick: the fight clock counts its frames, hit detection runs once in it,
/// and the physics world is handed one of it at a time, which the world spends in its own substeps
/// (4 at the default 240 Hz). So the world's rate has to be a whole multiple of 60 — 60, 120, 180,
/// 240, … — and the loop checks, on the first step it takes on a world, logging an error naming the
/// rates that fit when it is not ([`substeps_per_tick`](crate::systems::substeps_per_tick)).
pub const FIXED_DT: f32 = 1.0 / 60.0;

/// Ceiling on the steps one frame may take **and** on the debt the accumulator may carry.
///
/// Both halves matter. Without the per-frame cap a slow frame runs the simulation forever;
/// without the cap on the debt itself, a stall that is not the simulation's fault — a breakpoint,
/// a window drag, a laptop lid — leaves the next frame owing hundreds of steps, which makes the
/// frame after that slower still. That is the death spiral, and it is why the accumulator is
/// clamped rather than merely drained.
///
/// **Unreachable from either of this loop's two drivers**, measured 2026-08-19: the studio and the
/// exported runtime both hand it the windowed loop's delta, which `Time::update` has already
/// clamped to 0.05 s — two steps at 60 Hz, three with a leftover banked, never sixteen. The number
/// is a guard for a caller that hands in raw time, and this loop has none today. It is the same
/// story one layer down (`PhysicsTime`'s 8) and a different one further down again
/// (`PhysicsWorld`'s 64 bounds work per frame but not debt, because that accumulator is not
/// clamped) — three ceilings, and at most one of them doing anything at a time.
pub const MAX_STEPS: u32 = 16;

/// Something the step wants a human to know.
///
/// Borrowed, not owned: a report is read and formatted by the caller inside the callback, and the
/// step should not allocate a `String` per frame for a console nobody may be watching.
#[derive(Debug)]
pub enum PlayReport<'a> {
    /// The shared script pass failed. The world is intact; this frame's script logic is not.
    ScriptError {
        /// What the shared pass reported.
        error: &'a str,
    },
    /// One entity's `on_init` or `on_entity_update` failed. Others still ran.
    EntityScriptError {
        /// The entity whose script failed.
        entity: Entity,
        /// The script file it was running.
        path: &'a str,
        /// What it reported.
        error: &'a str,
    },
    /// A script file has just *started* failing to load — reported on the edge, not every frame.
    ///
    /// The edge is the point: the editor stamps `scripts/new_script.rhai`, a path nothing creates,
    /// so a script component pointing at a missing file is the common case. Announcing it per
    /// frame is sixty identical lines a second; announcing it never is what used to happen.
    ScriptBroke {
        /// The file that has started failing.
        path: &'a str,
        /// Why it will not load.
        error: &'a str,
    },
    /// A script that was failing now loads.
    ScriptRecovered {
        /// The file that loads again.
        path: &'a str,
    },
    /// A line the script itself printed, with the level it chose.
    ScriptLog {
        /// The level the script chose: `info`, `warn`, `error`.
        level: &'a str,
        /// The line itself.
        message: &'a str,
    },
    /// A script called something nothing answered — `call` is the script call, `"dialogue::show"`,
    /// `"race::start"`. Said once per call per loop, on the step after it was asked.
    ///
    /// The engine has no dialogue, cutscene or race subsystem and no camera-follow behaviour, and
    /// the editor will not let a script switch or save its scene. A game that has its own takes
    /// the commands with `PlayLoop::take_unanswered` (the `scripting` feature's, not linked: a
    /// build without it has this variant and not that) before the next step, and this is never
    /// said. Until 2026-11-23 they were dropped in silence, and nothing could take them.
    Unanswered {
        /// The script call nothing answered.
        call: &'a str,
    },
}

/// The edge a script's load attempt just crossed, if any.
///
/// The decision needs nothing from the script engine — a set and a `Result` — so it is compiled whenever its
/// tests are, which is what keeps them running in a default (scripting-off) build. It still has
/// to be gated: without `test` in this list a wasm build, where `scripting` is off, carries an
/// enum and a function nobody calls, and `-D warnings` is a CI gate. Measured the hard way.
#[cfg(any(feature = "scripting", test))]
#[derive(Debug, PartialEq, Eq)]
enum ReloadEdge {
    Broke(String),
    Recovered,
}

/// Answer everything `flush_commands` handed back that this side of the engine can reach.
///
/// The scripting crate depends on `gizmo-core`, the physics components and `gizmo-ai` — not on
/// audio, not on the renderer, not on the vehicle dynamics — so what it cannot apply it returns.
/// This is where those subsystems are, and each handler passes on what it does not speak for.
///
/// **What still goes unanswered, and why it is a list rather than a shrug.** Of `ScriptCommand`'s
/// 49 variants, 25 are applied inside the scripting crate and 24 came back here. This chain now
/// takes twelve of those (three audio, three vehicle, the camera's field of view and the camera
/// itself, a colour, the sun, a screen text and its words). The remaining twelve are scene load/save, the camera *follow* command, dialogue, cutscenes and the race
/// subsystem — see docs/ENGINE.md's Scripting section, which carries the enumerated list and what
/// each one is waiting for. They are not dropped: the loop keeps them for
/// [`PlayLoop::take_unanswered`], and says what nobody took ([`PlayReport::Unanswered`]).
#[cfg(feature = "scripting")]
fn apply_host_commands(
    world: &mut World,
    unhandled: Vec<crate::scripting::ScriptCommand>,
) -> Vec<crate::scripting::ScriptCommand> {
    let rest = apply_script_audio(world, unhandled);
    let rest = apply_script_vehicle(world, rest);
    let rest = apply_script_color(world, rest);
    let rest = apply_script_light(world, rest);
    let rest = apply_script_text(world, rest);
    apply_script_camera(world, rest)
}

/// `entity::set_color(id, r, g, b[, a])`: the entity's `MaterialDesc` takes the colour (linear),
/// one is made if it has none, and a live `Material` takes it too, so the per-frame material sync
/// has nothing to disagree about.
///
/// The colour is also what makes a script's entity drawable: it gets a `MeshRenderer` if it has
/// none. The asset loader gives one beside every material it builds from a `MaterialSource`, but a
/// description's material is built by `material_sync`, which adds none — and a script cannot name
/// the renderer's types to add one itself. Measured 2026-12-10, when `yilan` became a script
/// through and through: its board, snake and food each had a mesh and a material and none was
/// drawn, and its segments had been undrawn since the game was first written — its `--test`
/// counted the mesh and the colour, not what the draw reads.
#[cfg(all(feature = "scripting", feature = "render"))]
fn apply_script_color(
    world: &mut World,
    unhandled: Vec<crate::scripting::ScriptCommand>,
) -> Vec<crate::scripting::ScriptCommand> {
    use crate::renderer::components::{Material, MaterialDesc, MeshRenderer};
    use crate::scripting::ScriptCommand as Cmd;
    let mut rest = Vec::new();
    for cmd in unhandled {
        match cmd {
            Cmd::SetColor(id, colour) => {
                let Some(e) = world.entity(id) else { continue };
                if world.query::<&MeshRenderer>().get(e).is_none() {
                    world.add_component(e, MeshRenderer::new());
                }
                let has_desc = world.query::<&MaterialDesc>().get(e).is_some();
                if has_desc {
                    if let Some(mut d) = world.query_mut::<&mut MaterialDesc>().get_mut(e) {
                        d.albedo = colour;
                    }
                } else {
                    world.add_component(e, MaterialDesc::new().with_pbr(colour, 0.6, 0.0));
                }
                if let Some(mut m) = world.query_mut::<&mut Material>().get_mut(e) {
                    m.albedo = colour;
                }
            }
            other => rest.push(other),
        }
    }
    rest
}

/// Without a renderer there is nothing to colour.
#[cfg(all(feature = "scripting", not(feature = "render")))]
fn apply_script_color(
    _world: &mut World,
    unhandled: Vec<crate::scripting::ScriptCommand>,
) -> Vec<crate::scripting::ScriptCommand> {
    unhandled
}

/// Drive a vehicle from a script: `vehicle::set_engine_force`, `set_steering`, `set_brake`.
///
/// **Two unit traps here, and both were live.** `SetVehicleEngineForce`'s documentation says
/// "negative drives it backwards", while `VehicleController::throttle_input`'s says the opposite in
/// as many words: *"Only its magnitude is used, so a negative value is **not** reverse — use
/// `set_reverse` for that."* Assigning the command's value straight into the field would have
/// honoured neither: `vehicle::set_engine_force(id, -1)` would have driven the car **forwards**.
/// The mapping below keeps the script API's promise by engaging reverse, which is idempotent and safe to
/// call every frame from a held input.
///
/// Steering and brake do line up with their fields (−1..1 and 0..1), and are passed through
/// unclamped exactly as the controller's own documentation says it treats them.
#[cfg(all(feature = "scripting", feature = "physics-dynamics"))]
fn apply_script_vehicle(
    world: &mut World,
    unhandled: Vec<crate::scripting::ScriptCommand>,
) -> Vec<crate::scripting::ScriptCommand> {
    use crate::scripting::ScriptCommand as Cmd;

    let mut rest = Vec::new();
    let mut vehicles = world.query_mut::<&mut gizmo_physics_dynamics::VehicleController>();
    for cmd in unhandled {
        match cmd {
            Cmd::SetVehicleEngineForce(id, force) => {
                if let Some(mut vehicle) = vehicles.entity(id).and_then(|e| vehicles.get_mut(e)) {
                    vehicle.set_reverse(force < 0.0);
                    vehicle.throttle_input = force.abs();
                } else {
                    tracing::trace!(
                        entity = id,
                        "[Scripting] set_engine_force: hedefte VehicleController yok"
                    );
                }
            }
            Cmd::SetVehicleSteering(id, steering) => {
                if let Some(mut vehicle) = vehicles.entity(id).and_then(|e| vehicles.get_mut(e)) {
                    vehicle.steering_input = steering;
                } else {
                    tracing::trace!(
                        entity = id,
                        "[Scripting] set_steering: hedefte VehicleController yok"
                    );
                }
            }
            Cmd::SetVehicleBrake(id, brake) => {
                if let Some(mut vehicle) = vehicles.entity(id).and_then(|e| vehicles.get_mut(e)) {
                    vehicle.brake_input = brake;
                } else {
                    tracing::trace!(
                        entity = id,
                        "[Scripting] set_brake: hedefte VehicleController yok"
                    );
                }
            }
            other => rest.push(other),
        }
    }
    rest
}

/// Without the vehicle dynamics there is nothing to steer.
#[cfg(all(feature = "scripting", not(feature = "physics-dynamics")))]
fn apply_script_vehicle(
    _world: &mut World,
    unhandled: Vec<crate::scripting::ScriptCommand>,
) -> Vec<crate::scripting::ScriptCommand> {
    unhandled
}

/// `camera::set_fov` from a script, applied to the primary camera; and `camera::add`, which makes
/// an entity that camera — a game written wholly as a script has no other way to get one.
///
/// **The third unit trap of the afternoon.** `ScriptCommand::SetCameraFov`'s documentation says
/// *degrees*; `Camera::fov`'s says *radians*. A script asking for a 60° field of view would have
/// got 60 radians — and `Camera::new` clamps only the bottom (`fov.max(0.001)`), so nothing would
/// have caught it. This is the same shape as the keymap defect the scripting section already
/// records: two real units, not the same unit, and nothing comparing them.
///
/// The camera's *follow* command (`SetCameraTarget`) is still handed back:
/// they ask for a behaviour over time, not a value, and the engine ships no follow system for a
/// script to point at. **Trigger:** one.
#[cfg(all(feature = "scripting", feature = "render"))]
fn apply_script_camera(
    world: &mut World,
    unhandled: Vec<crate::scripting::ScriptCommand>,
) -> Vec<crate::scripting::ScriptCommand> {
    use crate::scripting::ScriptCommand as Cmd;

    let mut rest = Vec::new();
    for cmd in unhandled {
        match cmd {
            Cmd::AddCamera(id) => {
                let Some(e) = world.entity(id) else {
                    tracing::trace!(entity = id, "[Scripting] camera::add: böyle bir varlık yok");
                    continue;
                };
                // One camera the frame is drawn from: the others stop being it, or which one wins
                // is whichever the renderer's query reaches first.
                for (other, mut cam) in world
                    .query_mut::<(Entity, &mut crate::renderer::Camera)>()
                    .iter_mut()
                {
                    cam.primary = other == e;
                }
                let has_camera = world.query::<&crate::renderer::Camera>().get(e).is_some();
                if !has_camera {
                    // `CameraBundle`'s lens: what a camera made in code gets.
                    let lens = crate::bundles::CameraBundle::default();
                    let mut cam = crate::renderer::Camera::new(lens.fov, lens.near, lens.far, true);
                    cam.exposure = lens.exposure;
                    world.add_component(e, cam);
                }
                let has_global = world
                    .query::<&gizmo_physics_core::components::GlobalTransform>()
                    .get(e)
                    .is_some();
                if !has_global {
                    world.add_component(
                        e,
                        gizmo_physics_core::components::GlobalTransform::default(),
                    );
                }
            }
            Cmd::SetCameraFov(degrees) => {
                let radians = degrees.to_radians().max(0.001);
                // The camera the frame is drawn from — the renderer's own rule (`active_camera`),
                // which falls back to the first camera when none is marked and never answers with
                // one drawing into a texture. This used to look for the first `primary` itself.
                let primary = crate::renderer::components::active_camera(world);
                match primary {
                    Some(entity) => {
                        let mut cameras = world.query_mut::<&mut crate::renderer::Camera>();
                        if let Some(mut cam) = cameras.get_mut(entity) {
                            cam.fov = radians;
                        }
                    }
                    None => tracing::trace!("[Scripting] set_fov: sahnede birincil kamera yok"),
                }
            }
            other => rest.push(other),
        }
    }
    rest
}

/// Without a renderer there is no camera to point.
#[cfg(all(feature = "scripting", not(feature = "render")))]
fn apply_script_camera(
    _world: &mut World,
    unhandled: Vec<crate::scripting::ScriptCommand>,
) -> Vec<crate::scripting::ScriptCommand> {
    unhandled
}

/// `light::sun(id, r, g, b, intensity)`: the entity becomes the scene's sun, a directional light
/// that casts the shadows and shines along the entity's front (`entity::look_at`).
#[cfg(all(feature = "scripting", feature = "render"))]
fn apply_script_light(
    world: &mut World,
    unhandled: Vec<crate::scripting::ScriptCommand>,
) -> Vec<crate::scripting::ScriptCommand> {
    use crate::renderer::components::{DirectionalLight, LightRole};
    use crate::scripting::ScriptCommand as Cmd;
    let mut rest = Vec::new();
    for cmd in unhandled {
        match cmd {
            Cmd::AddSun {
                id,
                color,
                intensity,
            } => {
                let Some(e) = world.entity(id) else {
                    tracing::trace!(entity = id, "[Scripting] light::sun: böyle bir varlık yok");
                    continue;
                };
                world.add_component(e, DirectionalLight::new(color, intensity, LightRole::Sun));
            }
            other => rest.push(other),
        }
    }
    rest
}

/// Without a renderer there is nothing to light.
#[cfg(all(feature = "scripting", not(feature = "render")))]
fn apply_script_light(
    _world: &mut World,
    unhandled: Vec<crate::scripting::ScriptCommand>,
) -> Vec<crate::scripting::ScriptCommand> {
    unhandled
}

/// `ui::text(id, words, size, x, y[, dx, dy])` and `ui::set_text(id, words)`: a text on the
/// screen, pinned to a point of the window, in the engine's default font.
///
/// A script cannot hold a `FontId` — the renderer makes those — so the text names its face, as a
/// text read from a scene file does, and the renderer finds it (`Text::font_name`).
#[cfg(all(feature = "scripting", feature = "render"))]
fn apply_script_text(
    world: &mut World,
    unhandled: Vec<crate::scripting::ScriptCommand>,
) -> Vec<crate::scripting::ScriptCommand> {
    use crate::renderer::components::Text;
    use crate::scripting::ScriptCommand as Cmd;
    let mut rest = Vec::new();
    for cmd in unhandled {
        match cmd {
            Cmd::ShowText {
                id,
                content,
                size_px,
                at,
                offset,
            } => {
                let Some(e) = world.entity(id) else {
                    tracing::trace!(entity = id, "[Scripting] ui::text: böyle bir varlık yok");
                    continue;
                };
                world.add_component(e, pinned_text(content, size_px, at, offset));
            }
            Cmd::SetText(id, content) => {
                let Some(e) = world.entity(id) else {
                    tracing::trace!(
                        entity = id,
                        "[Scripting] ui::set_text: böyle bir varlık yok"
                    );
                    continue;
                };
                match world.query_mut::<&mut Text>().get_mut(e) {
                    // Unchanged words are not written: a text marked changed is laid out again.
                    Some(mut text) if text.content != content => text.content = content,
                    Some(_) => {}
                    None => tracing::trace!(
                        entity = id,
                        "[Scripting] ui::set_text: varlıkta yazı yok, önce ui::text"
                    ),
                }
            }
            other => rest.push(other),
        }
    }
    rest
}

/// The text `ui::text` asks for: pinned at `at` (fractions of the window) plus `offset` pixels,
/// with the part of its own box at the nearest of the nine anchors to `at` on that point, its
/// lines aligned to that side, and its face found by name.
#[cfg(all(feature = "scripting", feature = "render"))]
fn pinned_text(
    content: String,
    size_px: f32,
    at: crate::math::Vec2,
    offset: crate::math::Vec2,
) -> crate::renderer::components::Text {
    use crate::renderer::components::{Text, TextAlign, TextAnchor};
    let anchor = [
        TextAnchor::TopLeft,
        TextAnchor::TopCenter,
        TextAnchor::TopRight,
        TextAnchor::CenterLeft,
        TextAnchor::Center,
        TextAnchor::CenterRight,
        TextAnchor::BottomLeft,
        TextAnchor::BottomCenter,
        TextAnchor::BottomRight,
    ]
    .into_iter()
    .min_by(|a, b| {
        let da = a.factors().distance_squared(at);
        let db = b.factors().distance_squared(at);
        da.total_cmp(&db)
    })
    .unwrap_or_default();
    let align = match anchor.factors().x {
        x if x < 0.25 => TextAlign::Start,
        x if x > 0.75 => TextAlign::Right,
        _ => TextAlign::Center,
    };
    let mut text = Text::pinned_at(
        content,
        crate::renderer::text::FontId::UNRESOLVED,
        size_px,
        at,
        offset,
    )
    .with_anchor(anchor)
    .with_align(align);
    text.font_name = Some(crate::renderer::Renderer::DEFAULT_FONT.to_string());
    text
}

/// Without a renderer there is no screen to write on.
#[cfg(all(feature = "scripting", not(feature = "render")))]
fn apply_script_text(
    _world: &mut World,
    unhandled: Vec<crate::scripting::ScriptCommand>,
) -> Vec<crate::scripting::ScriptCommand> {
    unhandled
}

/// One thing a script asked the audio subsystem for.
///
/// The scripting crate cannot name `AudioManager` — it depends on `gizmo-core` and the physics
/// components, not on audio — so what it can do is queue a command and hand it back. This is the
/// vocabulary on this side of that handover.
#[cfg(all(feature = "scripting", feature = "audio"))]
#[derive(Debug, PartialEq)]
enum AudioAction {
    /// `audio::play(name)`
    Play(String),
    /// `audio::play_3d(name, x, y, z)`
    Play3d(String, crate::math::Vec3),
    /// `audio::stop(name)`
    Stop(String),
}

/// Split what `flush_commands` handed back into audio actions and everything else.
///
/// Separated from the doing so the *decision* is testable without an audio device: the defect this
/// closes was not that the sound was wrong, it was that the command was never looked at.
#[cfg(all(feature = "scripting", feature = "audio"))]
fn split_audio_actions(
    unhandled: Vec<crate::scripting::ScriptCommand>,
) -> (Vec<AudioAction>, Vec<crate::scripting::ScriptCommand>) {
    use crate::scripting::ScriptCommand as Cmd;
    let mut actions = Vec::new();
    let mut rest = Vec::new();
    for cmd in unhandled {
        match cmd {
            Cmd::PlaySound(name) => actions.push(AudioAction::Play(name)),
            Cmd::PlaySound3D(name, pos) => actions.push(AudioAction::Play3d(name, pos)),
            Cmd::StopSound(name) => actions.push(AudioAction::Stop(name)),
            other => rest.push(other),
        }
    }
    (actions, rest)
}

/// The ears a script-placed 3D sound is measured against.
///
/// The same listener the spatial system uses, so a sound placed by `audio::play_3d` does not jump
/// on the frame after it starts.
#[cfg(all(
    feature = "scripting",
    feature = "audio",
    feature = "render",
    feature = "physics"
))]
fn script_listener_ears(world: &World) -> ([f32; 3], [f32; 3]) {
    crate::systems::audio::listener(world).ears()
}

/// Without a renderer there is no camera to listen from, and without physics no `Transform` to
/// read one off. A game in that shape (a headless server with sound, a text game) still gets its
/// sound: it is placed at the origin, which is the only listening position such a world has.
#[cfg(all(
    feature = "scripting",
    feature = "audio",
    not(all(feature = "render", feature = "physics"))
))]
fn script_listener_ears(_world: &World) -> ([f32; 3], [f32; 3]) {
    ([-0.1, 0.0, 0.0], [0.1, 0.0, 0.0])
}

/// Answer the audio commands a script queued; hand back the ones this does not speak for.
///
/// **What this closes.** `ScriptEngine::flush_commands` applies everything the scripting crate can
/// reach and *returns* the rest. Both call sites in this file discarded that return value with
/// `let _unhandled = …`, and no other consumer existed anywhere in the workspace — so
/// `audio::play("jump")` from a script queued a command, passed a unit test asserting the command was
/// queued, and made no sound in the editor's Play mode or in any exported game. The API existed
/// end to end except for the end.
///
/// Scene, dialogue, race and camera commands are still returned unhandled, and that is deliberate:
/// the editor must not switch scenes under the author.
#[cfg(all(feature = "scripting", feature = "audio"))]
fn apply_script_audio(
    world: &mut World,
    unhandled: Vec<crate::scripting::ScriptCommand>,
) -> Vec<crate::scripting::ScriptCommand> {
    let (actions, rest) = split_audio_actions(unhandled);
    if actions.is_empty() {
        return rest;
    }

    // A script asking for a sound is reason enough to have a device — this path used to require
    // that the game had already built an `AudioManager` itself, which nothing in the engine did.
    // Both of these run BEFORE the manager guard below: they take their own borrows.
    gizmo_audio::host::open_audio_device(world);
    let wanted: Vec<String> = actions
        .iter()
        .filter_map(|a| match a {
            AudioAction::Play(name) | AudioAction::Play3d(name, _) => Some(name.clone()),
            AudioAction::Stop(_) => None,
        })
        .collect();
    gizmo_audio::host::load_named_sounds(world, &wanted);

    // Read the listener before taking the manager: both borrow the world.
    let (left_ear, right_ear) = script_listener_ears(world);

    let Some(mut manager) = world.get_resource_mut::<gizmo_audio::AudioManager>() else {
        // A game built without an audio device — or one whose `AudioManager::new` failed, which is
        // a `Result` the demos handle by continuing silently. Say it at debug level: a script
        // asking for sound in a world with no audio is a configuration, not an error.
        tracing::debug!(
            count = actions.len(),
            "[Scripting] ses komutu geldi ama dünyada AudioManager yok"
        );
        return rest;
    };

    for action in actions {
        match action {
            AudioAction::Play(name) => {
                if let Err(e) = manager.play(&name) {
                    tracing::warn!(sound = %name, error = %e, "[Scripting] audio::play başarısız");
                }
            }
            AudioAction::Play3d(name, pos) => {
                if let Err(e) = manager.play_3d(&name, [pos.x, pos.y, pos.z], left_ear, right_ear) {
                    tracing::warn!(sound = %name, error = %e, "[Scripting] audio::play_3d başarısız");
                }
            }
            AudioAction::Stop(name) => {
                let stopped = manager.stop_by_name(&name);
                tracing::trace!(sound = %name, stopped, "[Scripting] audio::stop");
            }
        }
    }
    rest
}

/// Without the `audio` feature there is nothing to hand them to, so they stay unhandled.
#[cfg(all(feature = "scripting", not(feature = "audio")))]
fn apply_script_audio(
    _world: &mut World,
    unhandled: Vec<crate::scripting::ScriptCommand>,
) -> Vec<crate::scripting::ScriptCommand> {
    unhandled
}

/// Decide what to say about one reload result, and remember the answer.
///
/// The studio used to run `let _ = engine.reload_if_changed(&path);` — result discarded — and the
/// only other call, `update_entity`, returns `Ok(())` for a script it never loaded. So a `Script`
/// component pointing at a file that is not there did nothing, forever, and said nothing; the
/// editor's own `➕ Bileşen Ekle ▸ Script` stamps `scripts/new_script.rhai`, a path no part of the
/// editor creates. Reporting it naively is no better: this runs per entity per frame.
///
/// `failed` is the memory that turns a stream into two edges — the moment it breaks and the
/// moment it comes back, which are the two a person needs.
#[cfg(any(feature = "scripting", test))]
fn reload_edge(
    failed: &mut std::collections::BTreeSet<String>,
    path: &str,
    result: Result<bool, String>,
) -> Option<ReloadEdge> {
    match result {
        Ok(_) => failed.remove(path).then_some(ReloadEdge::Recovered),
        Err(e) => failed
            .insert(path.to_string())
            .then_some(ReloadEdge::Broke(e)),
    }
}

/// The state a play loop carries between frames.
#[derive(Debug, Default)]
pub struct PlayLoop {
    /// Simulation time owed, in seconds.
    accumulator: f32,
    /// Scripts that are currently failing to load — the memory that makes [`PlayReport::ScriptBroke`]
    /// an edge rather than a stream.
    #[cfg(feature = "scripting")]
    failed_scripts: std::collections::BTreeSet<String>,
    /// Commands the scripts asked for and the engine does not answer, kept for
    /// [`take_unanswered`](Self::take_unanswered) until the next step.
    #[cfg(feature = "scripting")]
    unanswered: Vec<crate::scripting::ScriptCommand>,
    /// The script calls already reported as [`PlayReport::Unanswered`], each said once.
    #[cfg(feature = "scripting")]
    reported_unanswered: std::collections::BTreeSet<&'static str>,
    /// The scene's UI systems (`gizmo_ui::register`): built on the first step the world has a UI.
    #[cfg(feature = "ui")]
    ui: Option<UiPass>,
    /// [`FIXED_DT`] and the world's rate, checked against each other.
    tick: crate::systems::physics::TickCheck,
}

/// `gizmo_ui`'s layout and interaction systems on a schedule of their own, the play loop's.
#[cfg(feature = "ui")]
struct UiPass(gizmo_core::system::Schedule);

#[cfg(feature = "ui")]
impl std::fmt::Debug for UiPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UiPass")
    }
}

impl PlayLoop {
    /// A loop with no accumulated debt and nothing recorded as broken.
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget the accumulated debt.
    ///
    /// The editor calls this while it is *not* playing: simulated time does not pass in a stopped
    /// game, and carrying a paused editor's debt into the next ▶ would spend it all in one frame.
    pub fn reset(&mut self) {
        self.accumulator = 0.0;
    }

    /// The commands the scripts asked for this step that the engine does not answer — dialogue,
    /// cutscenes, races, a camera follow, a scene switch — in the order they were asked, for a
    /// game that answers them itself. Take them before the next step: what is left then is
    /// reported, once per script call ([`PlayReport::Unanswered`]), and dropped.
    #[cfg(feature = "scripting")]
    pub fn take_unanswered(&mut self) -> Vec<crate::scripting::ScriptCommand> {
        std::mem::take(&mut self.unanswered)
    }

    /// Reports what the last step's scripts asked and nobody took, once per script call.
    #[cfg(feature = "scripting")]
    fn report_unanswered(&mut self, report: &mut dyn FnMut(PlayReport<'_>)) {
        for cmd in std::mem::take(&mut self.unanswered) {
            let call = cmd.script_call();
            if self.reported_unanswered.insert(call) {
                report(PlayReport::Unanswered { call });
            }
        }
    }

    /// Seconds of simulation currently owed. Exposed for tests and for a profiler that wants to
    /// show the loop falling behind.
    pub fn debt(&self) -> f32 {
        self.accumulator
    }

    /// One frame of the running game: scripts first, then fixed-step physics, then AI. Returns
    /// how many physics steps ran, which is what a profiler wants and what a test can assert.
    ///
    /// Scripts before physics, because a script that sets a velocity this frame expects the
    /// solver to act on it this frame — the reverse order delays every input by a frame.
    ///
    /// **Audio last**, because it reads where everything ended up: the listener is the primary
    /// camera, and a sound's position, its Doppler shift and its distance attenuation are all
    /// read off transforms this frame already moved. It is also the call that gives a scene's
    /// `AudioSource`s a device at all — see [`crate::systems::audio::audio_frame`].
    ///
    /// **AI once per rendered frame, after the step**, matching the editor's own order — an agent
    /// steers toward where things ended up, and the velocity it writes is spent by the next
    /// frame's steps. Before this it ran in the *editor only*: `gizmo-studio`'s update hook
    /// called the two navigation systems and nothing on this path did, so a `NavAgent` in an
    /// exported game — or in the editor the moment ▶ was pressed — stopped being steered by
    /// anything. Same shape as the fight clock and the animation drivers: one contract, and it
    /// had been implemented in one of the two hosts.
    ///
    /// **Event queues are the frame's, not this step's:** the app's frame rotates them before its
    /// hook runs this ([`World::update_events`](crate::core::world::World::update_events)). A caller
    /// that drives this on a world of its own — a `--test`, a unit test — is the frame, and calls
    /// `world.update_events()` once before each step.
    pub fn step(
        &mut self,
        world: &mut World,
        dt: f32,
        input: &crate::core::input::Input,
        report: &mut dyn FnMut(PlayReport<'_>),
    ) -> u32 {
        #[cfg(feature = "scripting")]
        {
            self.report_unanswered(report);
            self.script_pass(world, dt, input, report);
        }
        #[cfg(not(feature = "scripting"))]
        {
            let _ = (input, report);
        }
        // Straight after the scripts, because a script is what asks: `entity::create_prefab` queues
        // a command that `flush_commands` turns into an entity carrying a `PrefabRequest`, and
        // until this call nothing in the workspace read that component. So the call counted as
        // applied and produced a named, empty transform — no mesh, no collider, nothing of the
        // prefab, and no warning, because unlike the script commands this engine drops on purpose
        // that one is not handed back to the caller. Resolving here rather than later in the frame
        // means the entities it spawns are physics-stepped and drawn on the same frame they were
        // asked for.
        #[cfg(feature = "scene")]
        crate::systems::prefab::prefab_request_system(world);

        let steps = self.physics_pass(world, dt);
        #[cfg(feature = "ai")]
        crate::ai::system::ai_frame(world, dt);
        // Two calls, because the halves need different things. `gizmo_audio::host` opens the
        // device, resolves the sounds a scene names and starts its flat sources — no camera, no
        // transform, so an audio-only or headless build gets all of that. `systems::audio` is
        // gated on `audio+render+physics` because the listener reads a `Camera`.
        // Before the UI pass, so the HUD's nodes are laid out on the frame they change.
        #[cfg(all(feature = "physics-dynamics", feature = "ui", feature = "render"))]
        crate::systems::fight_hud::fight_hud_system(world, dt);
        #[cfg(feature = "ui")]
        self.ui_pass(world, dt, input);
        #[cfg(feature = "audio")]
        gizmo_audio::host::host_frame(world);
        #[cfg(all(feature = "audio", feature = "render", feature = "physics"))]
        crate::systems::audio::audio_spatial_system(world, dt);
        steps
    }

    /// The script half: the shared pass, the queued commands, then each entity's own update.
    #[cfg(feature = "scripting")]
    fn script_pass(
        &mut self,
        world: &mut World,
        dt: f32,
        input: &crate::core::input::Input,
        report: &mut dyn FnMut(PlayReport<'_>),
    ) {
        if world
            .try_get_resource::<crate::scripting::ScriptEngine>()
            .is_err()
        {
            // No script engine: this game has no scripts. Physics still runs —
            // a game whose scripts cannot load is still a game that should draw and fall.
            return;
        }

        let failed = &mut self.failed_scripts;
        let unanswered = &mut self.unanswered;
        world.resource_scope(|world, engine: &mut crate::scripting::ScriptEngine| {
            if let Err(e) = engine.update(world, input, dt) {
                report(PlayReport::ScriptError { error: &e });
            }

            // Commands the shared pass queued, applied before the per-entity hooks run so those
            // hooks read a world that already reflects them.
            //
            // (`entity::set_position` and its neighbours do not write the world; they push a
            // command. So "flush" is not bookkeeping — it is when a script's decision becomes
            // true.) What `flush_commands` hands back is what the scripting crate cannot reach
            // from where it stands; the audio half is answered here, and scene switching is still
            // dropped on purpose — the editor must not switch scenes under the author.
            let unhandled = engine.flush_commands(world, dt);
            unanswered.extend(apply_host_commands(world, unhandled));

            // Per-entity `on_update`. The entity's own property overrides ride along: scripts are
            // cached per path, so a per-entity value cannot live in the script's shared state.
            let mut entity_calls = Vec::new();
            {
                for (entity, script) in world
                    .query::<(crate::core::Entity, &crate::scripting::Script)>()
                    .iter()
                {
                    entity_calls.push((
                        entity,
                        script.file_path.clone(),
                        script.properties.clone(),
                        script.initialized,
                    ));
                }
            }

            for (entity_id, path, properties, initialized) in entity_calls {
                match reload_edge(failed, &path, engine.reload_if_changed(&path)) {
                    Some(ReloadEdge::Broke(e)) => report(PlayReport::ScriptBroke {
                        path: &path,
                        error: &e,
                    }),
                    Some(ReloadEdge::Recovered) => {
                        report(PlayReport::ScriptRecovered { path: &path })
                    }
                    None => {}
                }
                // `on_init` first, once: before the entity's first update, on the frame it starts
                // playing — the first frame, or the frame it was spawned. A script whose file has
                // not loaded is not initialised yet, so it is tried again when the file is there.
                // One whose `on_init` failed is: the error is reported once, not every frame.
                if !initialized {
                    let done = match engine.init_entity(world, entity_id.id(), &path, &properties) {
                        Ok(loaded) => loaded,
                        Err(e) => {
                            report(PlayReport::EntityScriptError {
                                entity: entity_id,
                                path: &path,
                                error: &e,
                            });
                            true
                        }
                    };
                    if done {
                        if let Some(mut script) = world
                            .query_mut::<&mut crate::scripting::Script>()
                            .get_mut(entity_id)
                        {
                            script.initialized = true;
                        }
                    }
                }
                if let Err(e) = engine.update_entity(world, entity_id.id(), &path, dt, &properties)
                {
                    report(PlayReport::EntityScriptError {
                        entity: entity_id,
                        path: &path,
                        error: &e,
                    });
                }
            }

            // **The second flush, and the reason it exists.** Everything an `on_entity_update`
            // just asked for is sitting in the queue, and with only the flush above it would wait
            // for the *next* frame — measured: an entity whose script sets its position on frame
            // 1 was still at the origin at the end of frame 1 and moved at the end of frame 2.
            // That is a frame of latency on every per-entity script in the engine, in the editor
            // and in every exported game, and nothing caught it because the movement did happen.
            // Draining an empty queue is a `Vec` swap, so the frame that queued nothing pays
            // nothing.
            let unhandled = engine.flush_commands(world, dt);
            unanswered.extend(apply_host_commands(world, unhandled));

            if let Ok(mut logs) = engine.log_queue.lock() {
                for (level, message) in logs.drain(..) {
                    report(PlayReport::ScriptLog {
                        level: &level,
                        message: &message,
                    });
                }
            }
        });
    }

    /// The UI half: a scene's UI laid out against the window and answering the pointer.
    ///
    /// `gizmo_ui`'s systems — layout, scrolling, tweens, clicks, sliders, toggles, drags, text
    /// input, touch controls — are registered by `UiPlugin`, which a game adds to its own app. The
    /// editor's ▶ and the exported runtime run this loop, which added nothing, so a scene's UI was
    /// never laid out there: measured, a 100 × 40 px button stayed at size zero and a click on it
    /// never set `Clicked`. A file-loaded UI drew at the boxes the editor last saved, and answered
    /// nothing. The loop now runs those systems itself, once a world has any UI (`Style`), with
    /// this step's input as the world's `Input`.
    #[cfg(feature = "ui")]
    fn ui_pass(&mut self, world: &mut World, dt: f32, input: &crate::core::input::Input) {
        if self.ui.is_none() {
            if world.query::<&crate::ui::Style>().is_empty() {
                return;
            }
            let mut schedule = gizmo_core::system::Schedule::new();
            crate::ui::register(world, &mut schedule);
            self.ui = Some(UiPass(schedule));
        }
        world.insert_resource(input.clone());
        if let Some(UiPass(schedule)) = self.ui.as_mut() {
            schedule.run(world, dt);
        }
    }

    /// The physics half: spend the debt in fixed steps.
    ///
    /// The fight systems ride on the same steps, and this is the only place they can: a
    /// fighting move's timing is measured in **frames**, so the clock has to be spent by the same
    /// accumulator that spends the physics steps — not once per rendered frame, which would tie a
    /// jab's startup to the frame rate. Everything the fight subsystem promises (a hitstop that
    /// ends, a move that reaches its active window) hangs off this line, in the editor's ▶ and in
    /// every exported game alike.
    fn physics_pass(&mut self, world: &mut World, dt: f32) -> u32 {
        ensure_physics_world(world);
        if let Some(physics) = world.get_resource::<crate::physics::world::PhysicsWorld>() {
            self.tick.check(
                &physics,
                FIXED_DT,
                "PlayLoop (the editor's Play and the exported game)",
            );
        }
        // The scripts read the physics events of every step since their last update, each once
        // (`PhysicsEventLog`): kept only when there are scripts to read it.
        #[cfg(feature = "scripting")]
        if world
            .get_resource::<crate::scripting::ScriptEngine>()
            .is_some()
            && world
                .get_resource::<crate::physics::system::PhysicsEventLog>()
                .is_none()
        {
            world.insert_resource(crate::physics::system::PhysicsEventLog::default());
        }
        let (steps, remaining) = plan_steps(self.accumulator, dt);
        for _ in 0..steps {
            #[cfg(feature = "physics-dynamics")]
            {
                crate::physics::fighter_frame_system(world, FIXED_DT);
                // After the clock: the active window it resolves has to be this step's.
                crate::physics::hit_detection_system(world, FIXED_DT);
            }
            // The facade's step, not the rigid world's alone: explosions, fracture and the
            // break's sound and pieces, and soft bodies, ride on it. Until 2026-11-22 this was the
            // bare rigid step, and in the editor's ▶ and every exported game nothing broke.
            crate::systems::cpu_physics_step_system(world, FIXED_DT);
        }
        self.accumulator = remaining;
        register_event_queues(world);
        steps
    }
}

/// Gives the world a `PhysicsWorld` with Earth gravity when it has bodies to simulate and nothing
/// supplied one: what `SimpleApp` does for its scenes (`insert_scene_defaults`), here for the loop
/// the editor's ▶ and every exported game run on. Bodies in a world without one stood still, with a
/// warning on every step. A world with no `RigidBody` gets none, so a game without physics carries
/// no physics world.
///
/// It is built at [`DEFAULT_SUBSTEP_RATE`](gizmo_physics_rigid::DEFAULT_SUBSTEP_RATE), the one rate
/// this loop can know nothing better than: a scene file carries no physics settings yet, so a game
/// that wants another rate under ▶ and in its export inserts its own world (the studio's ▶ builds the
/// play world at the edited world's rate). That world is kept, whatever its rate; [`FIXED_DT`] is
/// checked against it.
fn ensure_physics_world(world: &mut World) {
    use crate::physics::world::PhysicsWorld;
    if world.get_resource::<PhysicsWorld>().is_some() {
        return;
    }
    if world
        .query::<&crate::physics::components::RigidBody>()
        .iter()
        .next()
        .is_none()
    {
        return;
    }
    tracing::info!(
        "[Play] the world has RigidBodies and no PhysicsWorld — one with Earth gravity is added"
    );
    world
        .insert_resource(PhysicsWorld::new().with_gravity(crate::math::Vec3::new(0.0, -9.81, 0.0)));
}

/// The event queue this loop's own systems fill and nothing else creates: `HitEvent`.
///
/// It is **registered**, not rotated: the frame rotates every registered queue once
/// ([`World::update_events`](crate::core::world::World::update_events), first thing in
/// [`run_fixed_and_update`](gizmo_app::frame::run_fixed_and_update)), on every runtime. This used to
/// rotate `HitEvent`, `CollisionEvent` and `TriggerEvent` itself, because nothing else did on this
/// path — and so a game that had also asked for `CollisionEvent` (`add_event`, as `lobut` does) had it
/// rotated twice a frame, and lost every batch before a reader saw it.
///
/// The collision and trigger queues are not created here: `physics_step_system` clones every
/// collision event it produced into that queue, which in a scene like the 200-box tower is thousands
/// of contact lists a frame, and nobody should pay that for a resource they never asked for. A game
/// that wants them registers them.
fn register_event_queues(world: &mut World) {
    #[cfg(feature = "physics-dynamics")]
    {
        world.init_events::<gizmo_physics_core::components::HitEvent>();
    }
    #[cfg(not(feature = "physics-dynamics"))]
    let _ = world;
}

/// How many fixed steps this frame runs, and the debt left over.
///
/// Split out from the loop that uses it so the rule is testable without a physics world — the
/// interesting cases are the ones a running game rarely reaches and a stalled one always does.
fn plan_steps(accumulator: f32, dt: f32) -> (u32, f32) {
    let mut debt = (accumulator + dt).min(FIXED_DT * MAX_STEPS as f32);
    let mut steps = 0;
    while debt >= FIXED_DT && steps < MAX_STEPS {
        debt -= FIXED_DT;
        steps += 1;
    }
    (steps, debt)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A world with bodies and no `PhysicsWorld` gets one, and its bodies fall. They stood still,
    /// with a warning on every fixed step.
    #[test]
    fn bodies_in_a_world_without_a_physics_world_are_simulated() {
        use crate::physics::components::{RigidBody, Transform, Velocity};
        let mut world = World::new();
        let ball = world.spawn();
        world.add_component(ball, Transform::new(crate::math::Vec3::new(0.0, 10.0, 0.0)));
        world.add_component(ball, RigidBody::new(1.0, true));
        world.add_component(ball, Velocity::default());
        world.add_component(ball, crate::physics::Collider::sphere(0.5));
        let mut play = PlayLoop::new();
        for _ in 0..30 {
            play.step(
                &mut world,
                FIXED_DT,
                &crate::core::input::Input::default(),
                &mut |_| {},
            );
        }
        assert!(world
            .get_resource::<crate::physics::world::PhysicsWorld>()
            .is_some());
        let y = world.query::<&Transform>().get(ball).unwrap().position.y;
        assert!(y < 9.5, "the body did not fall: y = {y}");
    }

    /// A world with no body gets no physics world: a game without physics carries none.
    #[test]
    fn a_world_without_bodies_gets_no_physics_world() {
        let mut world = World::new();
        world.spawn();
        let mut play = PlayLoop::new();
        for _ in 0..5 {
            play.step(
                &mut world,
                FIXED_DT,
                &crate::core::input::Input::default(),
                &mut |_| {},
            );
        }
        assert!(world
            .get_resource::<crate::physics::world::PhysicsWorld>()
            .is_none());
    }

    /// `entity::set_color` reaches the entity as a `MaterialDesc` (made if missing, edited if
    /// there) beside a `MeshRenderer`, and leaves the unhandled pile.
    #[cfg(all(feature = "scripting", feature = "render"))]
    #[test]
    fn a_script_colour_becomes_the_entitys_material_description() {
        use crate::renderer::components::MaterialDesc;
        use crate::scripting::ScriptCommand as Cmd;
        let mut world = World::new();
        let fresh = world.spawn();
        let painted = world.spawn();
        world.add_component(
            painted,
            MaterialDesc::new().with_pbr(crate::math::Vec4::ONE, 0.2, 0.9),
        );
        let red = crate::math::Vec4::new(0.9, 0.1, 0.1, 1.0);
        let rest = super::apply_script_color(
            &mut world,
            vec![
                Cmd::SetColor(fresh.id(), red),
                Cmd::SetColor(painted.id(), red),
                Cmd::HideDialogue,
            ],
        );
        assert!(matches!(rest.as_slice(), [Cmd::HideDialogue]), "{rest:?}");
        let descs = world.query::<&MaterialDesc>();
        assert_eq!(descs.get(fresh).map(|d| d.albedo), Some(red));
        let renderers = world.query::<&crate::renderer::components::MeshRenderer>();
        assert!(
            renderers.get(fresh).is_some() && renderers.get(painted).is_some(),
            "a coloured script entity is drawable: without a `MeshRenderer` the draw skips it"
        );
        let p = descs.get(painted).unwrap();
        assert_eq!(
            (p.albedo, p.roughness),
            (red, 0.2),
            "only the colour changes on an authored material"
        );
    }

    /// `camera::add` makes the entity the camera the frame is drawn from — the one camera that is,
    /// so a camera the app made before the script ran stops being it — with a `GlobalTransform` as
    /// a `CameraBundle` has.
    #[cfg(all(feature = "scripting", feature = "render"))]
    #[test]
    fn a_script_camera_becomes_the_one_the_frame_is_drawn_from() {
        use crate::renderer::Camera;
        use crate::scripting::ScriptCommand as Cmd;
        let mut world = World::new();
        let before = world.spawn_bundle(crate::bundles::CameraBundle::default());
        let eye = world.spawn();
        world.add_component(
            eye,
            gizmo_physics_core::Transform::new(crate::math::Vec3::new(0.0, 17.0, 7.0)),
        );
        let rest = super::apply_script_camera(
            &mut world,
            vec![Cmd::AddCamera(eye.id()), Cmd::HideDialogue],
        );
        assert!(matches!(rest.as_slice(), [Cmd::HideDialogue]), "{rest:?}");
        assert_eq!(
            crate::renderer::components::active_camera(&world),
            Some(eye)
        );
        let cameras = world.query::<&Camera>();
        assert!(cameras.get(eye).is_some_and(|c| c.primary));
        assert!(cameras.get(before).is_some_and(|c| !c.primary));
        assert!(world
            .query::<&gizmo_physics_core::components::GlobalTransform>()
            .get(eye)
            .is_some());
    }

    /// `entity::look_at` aims an entity as the renderer aims a camera at a point
    /// (`Camera::looking_at`): the scripting crate cannot call that, so this holds its own rule to
    /// it, straight down and up included (where the camera keeps 0.001 rad short of vertical).
    #[cfg(all(feature = "scripting", feature = "render"))]
    #[test]
    fn a_script_aims_as_the_renderer_aims_a_camera() {
        use crate::math::Vec3;
        use crate::renderer::Camera;
        use crate::scripting::{ScriptCommand as Cmd, ScriptEngine};
        let from = Vec3::new(1.0, 4.0, -2.0);
        for target in [
            Vec3::ZERO,
            Vec3::new(9.0, 4.0, -2.0),
            Vec3::new(-3.0, 9.0, 5.0),
            Vec3::new(1.0, -6.0, -2.0),
            Vec3::new(1.0, 12.0, -2.0),
        ] {
            let mut world = World::new();
            let e = world.spawn();
            world.add_component(e, gizmo_physics_core::Transform::new(from));
            let engine = ScriptEngine::new();
            engine.command_queue().push(Cmd::LookAt(e.id(), target));
            engine.flush_commands(&mut world, 0.016);
            let got = world
                .query::<&gizmo_physics_core::Transform>()
                .get(e)
                .unwrap()
                .rotation;
            let want = Camera::looking_at(from, target).unwrap();
            for axis in [Vec3::NEG_Z, Vec3::Y, Vec3::X] {
                let (g, w) = (got * axis, want * axis);
                assert!(
                    (g - w).length() < 2e-3,
                    "toward {target:?}, {axis:?}: script {g:?}, camera {w:?}"
                );
            }
        }
    }

    /// `light::sun` makes the entity the scene's sun.
    #[cfg(all(feature = "scripting", feature = "render"))]
    #[test]
    fn a_script_sun_is_the_scenes_sun() {
        use crate::renderer::components::{DirectionalLight, LightRole};
        use crate::scripting::ScriptCommand as Cmd;
        let mut world = World::new();
        let sun = world.spawn();
        let warm = crate::math::Vec3::new(1.0, 0.97, 0.92);
        let rest = super::apply_script_light(
            &mut world,
            vec![
                Cmd::AddSun {
                    id: sun.id(),
                    color: warm,
                    intensity: 1.8,
                },
                Cmd::HideDialogue,
            ],
        );
        assert!(matches!(rest.as_slice(), [Cmd::HideDialogue]), "{rest:?}");
        let lights = world.query::<&DirectionalLight>();
        let light = lights.get(sun).unwrap();
        assert_eq!(
            (light.color, light.intensity, light.role),
            (warm, 1.8, LightRole::Sun)
        );
    }

    /// `ui::text` pins a text where it asked — the nearest of the nine anchors on the point, its
    /// lines to that side — naming the default face for the renderer to find; `ui::set_text`
    /// changes the words, and on an entity with no text does nothing.
    #[cfg(all(feature = "scripting", feature = "render"))]
    #[test]
    fn a_script_text_is_pinned_where_it_asked_and_names_its_face() {
        use crate::math::Vec2;
        use crate::renderer::components::{Text, TextAlign, TextAnchor, TextSpace};
        use crate::scripting::ScriptCommand as Cmd;
        let mut world = World::new();
        let (hud, banner, bare) = (world.spawn(), world.spawn(), world.spawn());
        let show = |id: Entity, content: &str, at: Vec2, offset: Vec2| Cmd::ShowText {
            id: id.id(),
            content: content.into(),
            size_px: 22.0,
            at,
            offset,
        };
        let rest = super::apply_script_text(
            &mut world,
            vec![
                show(hud, "skor 0", Vec2::ZERO, Vec2::new(16.0, 16.0)),
                show(banner, "Bitti!", Vec2::new(0.5, 0.3), Vec2::ZERO),
                Cmd::SetText(hud.id(), "skor 1".into()),
                Cmd::SetText(bare.id(), "nowhere".into()),
                Cmd::HideDialogue,
            ],
        );
        assert!(matches!(rest.as_slice(), [Cmd::HideDialogue]), "{rest:?}");
        let texts = world.query::<&Text>();
        let h = texts.get(hud).unwrap();
        assert_eq!(h.content, "skor 1");
        assert_eq!((h.anchor, h.align), (TextAnchor::TopLeft, TextAlign::Start));
        assert_eq!(
            h.space,
            TextSpace::Pinned {
                at: Vec2::ZERO,
                offset: Vec2::new(16.0, 16.0)
            }
        );
        assert_eq!(h.font_name.as_deref(), Some("default"));
        assert_eq!(h.font, crate::renderer::text::FontId::UNRESOLVED);
        let b = texts.get(banner).unwrap();
        assert_eq!((b.anchor, b.align), (TextAnchor::Center, TextAlign::Center));
        assert!(texts.get(bare).is_none());
    }

    /// The audio commands must be *recognised* — the half of the defect that has nothing to do
    /// with sound, and the only half that can be asserted without a device.
    ///
    /// What was broken was never the playing; it was that `flush_commands`' return value went
    /// into `let _unhandled` and no one ever looked at it. So this asserts the looking: the three
    /// audio commands leave the unhandled list, and everything else — scene switching, which is
    /// dropped on purpose — stays in it.
    #[cfg(all(feature = "scripting", feature = "audio"))]
    #[test]
    fn the_audio_commands_are_taken_out_of_the_unhandled_pile() {
        use crate::math::Vec3;
        use crate::scripting::ScriptCommand as Cmd;

        let (actions, rest) = split_audio_actions(vec![
            Cmd::PlaySound("jump".into()),
            Cmd::LoadScene("level2".into()),
            Cmd::PlaySound3D("explosion".into(), Vec3::new(1.0, 2.0, 3.0)),
            Cmd::StopSound("music".into()),
        ]);

        assert_eq!(
            actions,
            vec![
                AudioAction::Play("jump".into()),
                AudioAction::Play3d("explosion".into(), Vec3::new(1.0, 2.0, 3.0)),
                AudioAction::Stop("music".into()),
            ],
            "all three of the script audio API's calls must be answered"
        );
        assert_eq!(
            rest.len(),
            1,
            "and the scene command must still be handed back, not eaten"
        );
    }

    /// **A script can drive a car** — the second of the silent script APIs.
    ///
    /// `vehicle::set_engine_force` / `set_steering` / `set_brake` queued commands nobody applied,
    /// exactly like `audio::play`. Unlike audio these need no device, so the effect itself is
    /// assertable here.
    #[cfg(all(feature = "scripting", feature = "physics-dynamics"))]
    #[test]
    fn a_script_drives_the_vehicle_it_names() {
        use crate::scripting::ScriptCommand as Cmd;

        let mut world = World::new();
        let car = world.spawn();
        world.add_component(car, gizmo_physics_dynamics::VehicleController::new());
        let id = car;

        let rest = apply_script_vehicle(
            &mut world,
            vec![
                Cmd::SetVehicleEngineForce(id.id(), 0.75),
                Cmd::SetVehicleSteering(id.id(), -0.4),
                Cmd::SetVehicleBrake(id.id(), 0.2),
                Cmd::LoadScene("level2".into()),
            ],
        );

        let vehicles = world.query::<&gizmo_physics_dynamics::VehicleController>();
        let car = vehicles.get(id).expect("the car is still there");
        assert_eq!(car.throttle_input, 0.75);
        assert_eq!(car.steering_input, -0.4);
        assert_eq!(car.brake_input, 0.2);
        assert!(!car.reverse_input, "a positive force is not reverse");
        assert_eq!(
            rest.len(),
            1,
            "the scene command is not the vehicle handler's to eat"
        );
    }

    /// **Reverse is a gear, not a negative throttle** — and the two sides of this command said
    /// opposite things.
    ///
    /// `SetVehicleEngineForce`'s documentation: *"Negative drives it backwards."*
    /// `VehicleController::throttle_input`'s: *"Only its magnitude is used, so a negative value is
    /// **not** reverse."* Assigning the value straight through would have honoured neither —
    /// `vehicle::set_engine_force(id, -1)` would have driven the car **forwards** at full throttle,
    /// which is the worst possible reading of "backwards".
    #[cfg(all(feature = "scripting", feature = "physics-dynamics"))]
    #[test]
    fn a_negative_engine_force_engages_reverse_rather_than_driving_forwards() {
        use crate::scripting::ScriptCommand as Cmd;

        let mut world = World::new();
        let car = world.spawn();
        world.add_component(car, gizmo_physics_dynamics::VehicleController::new());
        let id = car;

        apply_script_vehicle(&mut world, vec![Cmd::SetVehicleEngineForce(id.id(), -0.8)]);
        {
            let vehicles = world.query::<&gizmo_physics_dynamics::VehicleController>();
            let car = vehicles.get(id).expect("the car");
            assert!(car.reverse_input, "a negative force must engage reverse");
            assert_eq!(
                car.throttle_input, 0.8,
                "and spend its magnitude as throttle"
            );
            assert_eq!(car.current_gear, 0, "reverse is gear 0");
        }

        // And it must come back out again, or a script that taps reverse strands the car in it.
        apply_script_vehicle(&mut world, vec![Cmd::SetVehicleEngineForce(id.id(), 0.5)]);
        let vehicles = world.query::<&gizmo_physics_dynamics::VehicleController>();
        let car = vehicles.get(id).expect("the car");
        assert!(!car.reverse_input);
        assert_eq!(car.throttle_input, 0.5);
    }

    /// **The fov a script asks for is in degrees; the camera's is in radians.**
    ///
    /// `SetCameraFov`'s documentation says degrees and `Camera::fov`'s says radians, so a script
    /// asking for 60 would have got 60 *radians* — and `Camera::new` clamps only the bottom, so
    /// nothing downstream would have objected. Same shape as the keymap defect this crate already
    /// records: two real units, not the same unit, nothing comparing them.
    #[cfg(all(feature = "scripting", feature = "render"))]
    #[test]
    fn the_field_of_view_a_script_asks_for_is_converted_not_copied() {
        use crate::scripting::ScriptCommand as Cmd;

        let mut world = World::new();
        let eye = world.spawn();
        world.add_component(
            eye,
            crate::renderer::Camera::new(std::f32::consts::FRAC_PI_4, 0.1, 100.0, true),
        );

        apply_script_camera(&mut world, vec![Cmd::SetCameraFov(60.0)]);

        let cameras = world.query::<&crate::renderer::Camera>();
        let fov = cameras.get(eye).expect("the camera").fov;
        assert!(
            (fov - std::f32::consts::FRAC_PI_3).abs() < 1e-5,
            "60 degrees is {} radians, not {fov}",
            std::f32::consts::FRAC_PI_3
        );
    }

    #[test]
    fn a_frame_worth_of_time_buys_exactly_one_step() {
        let (steps, debt) = plan_steps(0.0, FIXED_DT);
        assert_eq!(steps, 1);
        assert!(debt < FIXED_DT, "a spent frame leaves no whole step behind");
    }

    #[test]
    fn a_short_frame_buys_nothing_and_keeps_its_change() {
        let (steps, debt) = plan_steps(0.0, FIXED_DT / 3.0);
        assert_eq!(
            steps, 0,
            "a 180 Hz frame must not step the solver three times a second late"
        );
        assert!(
            (debt - FIXED_DT / 3.0).abs() < 1e-6,
            "the unspent time is owed, not dropped: {debt}"
        );
    }

    #[test]
    fn three_short_frames_add_up_to_one_step() {
        let (s1, d1) = plan_steps(0.0, FIXED_DT / 3.0);
        let (s2, d2) = plan_steps(d1, FIXED_DT / 3.0);
        let (s3, _) = plan_steps(d2, FIXED_DT / 3.0);
        assert_eq!((s1, s2, s3), (0, 0, 1));
    }

    /// The death-spiral guard, and the reason the cap is on the *debt* and not only on the steps.
    ///
    /// A ten-second stall — a breakpoint, a dragged window, a laptop lid — must not buy six
    /// hundred steps, and must not leave 590 of them owed to the next frame either. Capping only
    /// the per-frame count would do the first and not the second, and the loop would then run 16
    /// steps every frame for the next forty seconds while the game appeared to run in fast
    /// forward.
    #[test]
    fn a_long_stall_does_not_buy_hundreds_of_steps_or_leave_them_owed() {
        let (steps, debt) = plan_steps(0.0, 10.0);
        assert_eq!(steps, MAX_STEPS);
        assert!(
            debt < FIXED_DT,
            "the stall's remaining debt survived the cap: {debt}"
        );

        // And the frame after the stall is an ordinary frame again.
        let (next, _) = plan_steps(debt, FIXED_DT);
        assert_eq!(next, 1);
    }

    #[test]
    fn reset_forgets_the_debt() {
        let mut loop_state = PlayLoop::new();
        loop_state.accumulator = FIXED_DT * 4.0;
        loop_state.reset();
        assert_eq!(loop_state.debt(), 0.0);
    }

    /// A script that cannot load is reported once, and its recovery once.
    ///
    /// Both halves are defects that happened. Saying nothing is what the code did before anyone
    /// looked: the reload result was discarded and `update_entity` returns `Ok(())` for a script
    /// it never loaded, so an entity whose script pointed at a missing file did nothing and said
    /// nothing. Saying it every frame is the other failure — this runs per entity per frame, so
    /// an unconditional line is sixty copies a second on top of whatever the user is reading.
    #[test]
    fn a_broken_script_is_reported_once_and_its_recovery_too() {
        let mut failed = std::collections::BTreeSet::new();
        let path = "scripts/new_script.rhai";

        assert_eq!(
            reload_edge(&mut failed, path, Err("Script okunamadı".into())),
            Some(ReloadEdge::Broke("Script okunamadı".into())),
            "the first failure has to reach the console; nothing else in the chain says a word"
        );

        for _ in 0..120 {
            assert_eq!(
                reload_edge(&mut failed, path, Err("Script okunamadı".into())),
                None,
                "a failure already on screen must not be printed again every frame"
            );
        }

        assert_eq!(
            reload_edge(&mut failed, path, Ok(true)),
            Some(ReloadEdge::Recovered),
            "coming back has to be reported too — otherwise the last word on screen is an error \
             about a script that is now running fine"
        );
        assert_eq!(reload_edge(&mut failed, path, Ok(false)), None);
        assert!(
            failed.is_empty(),
            "a recovered path must not stay in the set"
        );
    }

    /// Two broken scripts are two reports, not one: the memory is keyed by path.
    #[test]
    fn each_script_is_tracked_on_its_own() {
        let mut failed = std::collections::BTreeSet::new();
        assert!(matches!(
            reload_edge(&mut failed, "a.rhai", Err("yok".into())),
            Some(ReloadEdge::Broke(_))
        ));
        assert!(
            matches!(
                reload_edge(&mut failed, "b.rhai", Err("yok".into())),
                Some(ReloadEdge::Broke(_))
            ),
            "a second broken script was swallowed because the first one had already reported"
        );
        assert_eq!(
            reload_edge(&mut failed, "a.rhai", Ok(true)),
            Some(ReloadEdge::Recovered)
        );
        assert_eq!(failed.iter().collect::<Vec<_>>(), ["b.rhai"]);
    }

    /// **A `NavAgent` in a running game is steered.**
    ///
    /// Before this, the two navigation systems were called from exactly one place in the
    /// workspace — `gizmo-studio`'s update hook — so an agent moved while the editor sat stopped
    /// and froze the instant ▶ was pressed, and an exported game never steered one at all. This
    /// drives the real play frame, and the only thing the caller supplies is the agent: the grid
    /// navigation needs is built by the frame itself, because nothing else in the engine ever
    /// built one.
    ///
    /// Negative control: with the `ai_frame` call removed from `step`, the velocity below stays
    /// exactly `(0, 0, 0)` — which is the state every agent the engine has ever had was in.
    #[cfg(feature = "ai")]
    #[test]
    fn the_play_frame_steers_a_nav_agent() {
        use crate::math::Vec3;

        let mut world = World::new();
        let agent = world.spawn();
        world.add_component(agent, gizmo_physics_core::Transform::new(Vec3::ZERO));
        world.add_component(agent, gizmo_physics_rigid::components::Velocity::default());
        let mut nav = crate::ai::components::NavAgent::default();
        nav.target = Some(Vec3::new(12.0, 0.0, 0.0));
        world.add_component(agent, nav);
        let id = agent;

        let mut loop_ = PlayLoop::new();
        let input = crate::core::input::Input::default();
        for _ in 0..4 {
            loop_.step(&mut world, FIXED_DT, &input, &mut |_| {});
        }

        let velocities = world.query::<&gizmo_physics_rigid::components::Velocity>();
        let v = velocities.get(id).expect("the agent is still there").linear;
        assert!(
            v.x > 0.0,
            "the play frame must steer the agent toward its target, got {v:?}"
        );
    }

    /// **The play frame is where the engine's hostless subsystems get their frame.**
    ///
    /// Both of these had exactly one caller in the workspace and it was not this one — AI ran in
    /// `gizmo-studio`'s update hook (so only while the editor sat stopped), and audio ran in two
    /// demos that built their own `AudioManager`. A behavioural test covers the AI half below;
    /// the audio half needs a sound card, so it lives behind `#[ignore]` in
    /// `systems::audio`, and this pins the wiring itself. Comments cut, because the paragraph
    /// above `step` names both calls.
    #[test]
    fn the_play_frame_runs_the_subsystems_with_no_other_host() {
        fn code_only(src: &str) -> String {
            src.lines()
                .map(|line| {
                    let bytes = line.as_bytes();
                    let mut end = line.len();
                    let mut i = 0;
                    while i + 1 < bytes.len() {
                        if bytes[i] == b'/'
                            && bytes[i + 1] == b'/'
                            && (i == 0 || bytes[i - 1] != b':')
                        {
                            end = i;
                            break;
                        }
                        i += 1;
                    }
                    &line[..end]
                })
                .collect::<Vec<_>>()
                .join("\n")
        }

        let code: String = code_only(include_str!("play.rs"))
            .split("#[cfg(test)]")
            .next()
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();

        for call in [
            "systems::cpu_physics_step_system(world,FIXED_DT)",
            "ai::system::ai_frame(world,dt)",
            "gizmo_audio::host::host_frame(world)",
            "audio::audio_spatial_system(world,dt)",
        ] {
            assert!(
                code.contains(call),
                "the play frame no longer runs `{call}` — that subsystem has no other host"
            );
        }
    }
}
