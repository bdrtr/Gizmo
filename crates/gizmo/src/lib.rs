#![deny(clippy::undocumented_unsafe_blocks)]
#![warn(missing_docs)]
//! (`undocumented_unsafe_blocks` is a RATCHET: this crate carries no `unsafe` block without a
//! `// SAFETY:` line stating why it is sound, and the lint keeps it that way. Every crate in the
//! workspace except `gizmo-core` is at zero and denies it; `gizmo-core`'s ECS internals are the
//! measured remainder — see docs/ENGINE.md.)
//! # Gizmo Engine
//!
//! `gizmo-engine` is the all-in-one facade crate of the Gizmo game engine. It
//! re-exports the individual subsystem crates (core ECS, math, app loop,
//! physics, renderer, windowing, audio, scene, editor, UI, animation and AI)
//! and adds an ergonomic convenience layer on top: [`Color`](color::Color),
//! ready-made [`bundles`], a [`spawner`] API and prefabricated scene helpers.
//!
//! Note that the published *package* is named `gizmo-engine`, while the *library*
//! (and thus the crate path used in `use` statements and examples) is simply
//! `gizmo`. That is declared by `[lib] name = "gizmo"` in the manifest, so
//! `cargo add gizmo-engine` followed by `use gizmo::prelude::*;` works with no
//! rename in your own `Cargo.toml`:
//!
//! ```
//! use gizmo::prelude::*;
//!
//! // The path in every example on this page is the real one.
//! let mut world = World::new();
//! let e = world.spawn();
//! world.add_component(e, Transform::new(Vec3::new(0.0, 1.0, 0.0)));
//! assert_eq!(
//!     world.query::<&Transform>().get(e).unwrap().position.y,
//!     1.0
//! );
//! ```
//!
//! ## Feature flags
//!
//! Subsystems are gated behind Cargo features so you only compile what you need:
//!
//! - `window` — windowing via `winit`.
//! - `render` — the `wgpu`-based renderer (implies `window`).
//! - `audio` — audio playback.
//! - `physics`, `physics-dynamics`, `physics-soft` — physics subsystems.
//! - `scene` — scene (de)serialization.
//! - `editor` — the `egui`-based in-engine editor (implies `render`).
//! - `ui` — the UI subsystem.
//! - `animation` — skeletal/property animation.
//! - `scripting` — scripting support.
//! - `network` — networking / P2P deterministic rollback via `gizmo-net`.
//! - `headless` — run the app loop without a window (e.g. for servers/tests).
//!
//! The `default` feature enables a full desktop game setup (`window`, `render`,
//! `audio`, `physics`, `scene`, `editor`, `ui`, `animation`, `network`).
//!
//! ## Re-exported third-party crates
//!
//! For convenience the facade re-exports the external crates that appear in its
//! public API so downstream users do not have to add them separately:
//! [`wgpu`] and [`bytemuck`] (with `render`), [`egui`] (with `editor`) and
//! [`winit`] (with `window`).

// Feature gating rule for the facade's own modules:
//
// These used to be unconditional `pub mod`s whose bodies referenced the *optional*
// `gizmo-renderer` / `gizmo-physics-*` dependencies unconditionally, so `gizmo-engine`
// only ever compiled with `render` AND `physics` on — including under its own advertised
// `headless` feature. Gate at the narrowest level that still compiles: a whole module
// where every item needs the dependency, individual items where the split is inside.
//
// `Transform` is `gizmo-transform`'s, reached here through `gizmo-physics-core`, which is always
// built: what is gated on `physics` below needs the simulation, or the spawner that does.

/// The path↔UUID bridge between an asset registry and the scene format. Defined in `gizmo-app`,
/// the first layer that holds both halves; re-exported here so `gizmo::asset_identity` works.
#[cfg(all(feature = "scene", feature = "render"))]
pub use gizmo_app::asset_identity;
/// GPU asset loading — requires a renderer.
#[cfg(feature = "render")]
pub mod asset_server;
/// Ready-made component bundles. Light/camera/mesh bundles need `render`; the rigid-body
/// bundle needs `physics` (see the per-item gates inside).
#[cfg(any(feature = "render", feature = "physics"))]
pub mod bundles;
/// A small RGBA colour type with the usual named constants, for demos and tools.
pub mod color;
/// The plugins the facade ships: `PhysicsPlugin` (a `PhysicsWorld` resource plus the step system)
/// and `TransformPlugin` (transform propagation). Both need the `physics` feature, which is what
/// gates every item in the module — so without it this module is empty rather than absent.
pub mod plugins;
/// `use gizmo::prelude::*` — the one import a game is expected to need.
pub mod prelude;
// Building a glTF file's nodes into entities, for the spawner and for a `GltfModel` placed by name.
#[cfg(feature = "render")]
pub(crate) mod gltf_build;
/// Entity spawning helpers built on the renderer's mesh/material pipeline. They also spawn
/// rigid bodies, hence the `physics` half of the gate.
#[cfg(all(feature = "render", feature = "physics"))]
pub mod spawner;
/// The engine's own systems, as the facade wires them: transform propagation, the render
/// batching path, the play loop, chunk streaming and the physics bridges.
pub mod systems;
#[cfg(all(test, feature = "render"))]
mod test_gpu;

// === Motor Alt Sistemleri ===
#[cfg(feature = "ai")]
pub use gizmo_ai as ai;
#[cfg(feature = "analysis")]
pub use gizmo_analysis as analysis;
pub use gizmo_app as app;
pub use gizmo_core as core;
pub use gizmo_math as math;
/// Re-exports of the split physics crates under one `gizmo::physics` path.
#[cfg(feature = "physics")]
pub mod physics;
#[cfg(feature = "render")]
pub use gizmo_renderer as renderer;
/// The world's registry of animatable fields, with the engine's in it — see
/// [`renderer::property_animation`]. Where a game registers a field of its own for keyed tracks.
#[cfg(feature = "render")]
pub use gizmo_renderer::property_animation::animatable_properties;
#[cfg(all(feature = "render", not(target_arch = "wasm32")))]
pub mod lightmap;
/// In the browser: the running half of `lightmap` — wearing what a bake kept ([`lightmap_kept`]).
/// Baking itself is a desktop job.
#[cfg(all(feature = "render", target_arch = "wasm32"))]
pub mod lightmap {
    pub use crate::lightmap_kept::*;
}
#[cfg(feature = "render")]
pub mod lightmap_kept;

#[cfg(feature = "window")]
pub use gizmo_window as window;

/// The mouse cursor in the world: [`cursor_ray`](pointer::cursor_ray) and
/// [`cursor_on_plane`](pointer::cursor_on_plane).
#[cfg(all(feature = "render", feature = "physics"))]
pub mod pointer;

// A strategy game's selection, control groups, orders and placement; its docs are its own `//!`
// (an outer `///` here would be read in this module's scope, where its links do not resolve).
#[cfg(feature = "rts")]
pub mod rts;

// The ground a game owns — heights, footprints levelled for buildings, painted layers — and, with
// `render`, the layered surface that draws it; its docs are its own `//!`.
#[cfg(feature = "terrain")]
pub mod terrain;

// Sık kullanılan matematik tiplerini lib.rs'ten doğrudan aç:
pub use math::{Mat4, Quat, Vec2, Vec3, Vec4};

/// `SimpleApp` — the batteries-included entry point, for a game that wants
/// a window, physics and a renderer without wiring plugins by hand.
#[cfg(all(feature = "window", feature = "render", feature = "physics"))]
pub mod simple;
#[cfg(all(feature = "window", feature = "render", feature = "physics"))]
pub use simple::*;

// === Opsiyonel Modüller ===
#[cfg(feature = "audio")]
pub use gizmo_audio as audio;

#[cfg(feature = "editor")]
pub use gizmo_editor as editor;

#[cfg(feature = "scripting")]
pub use gizmo_scripting as scripting;

#[cfg(feature = "scene")]
pub use gizmo_scene as scene;
// `pub use gizmo_scene::ron;` used to sit here. It went away with `gizmo-scene`'s own
// re-export (2026-08-09): the RON parser is an implementation detail of the scene file
// format, not API. What it was there for — turning a hand-written RON level string into a
// scene — is `scene::SceneData::from_ron_str` / `to_ron_string` now. This facade is Stage B
// and could have kept leaking the parser (docs/ENGINE.md §4), but only by taking a direct
// dependency on it and pinning that pin in lock-step with `gizmo-scene`'s, where a drift
// between the two would hand callers a parser type the `From` impls in `gizmo-scene` do not
// accept.

/// A [`scene::registry::SceneRegistry`] holding every component the enabled feature set
/// can round-trip — not just the physics ones.
///
/// `gizmo-scene` deliberately depends on neither the renderer nor the scripting layer, so
/// that scene save/load works in a GPU-free headless build. The cost is that
/// [`scene::registry::default_scene_registry`] can only register what physics owns:
/// transforms, bodies, colliders and the fighter components. Everything a scene visibly
/// consists of — lights, cameras, audio emitters — lived outside its reach, so saving a
/// scene from the editor and loading it back returned the physics and dropped the rest,
/// silently.
///
/// This is the facade's job, because the facade is the layer that can see all of them. Use
/// it wherever you would otherwise call `default_scene_registry`.
///
/// To round-trip your *own* components, register them on the result — anything that is
/// `Component + Serialize + DeserializeOwned` qualifies:
///
/// ```no_run
/// # use gizmo::scene::scene::SceneData;
/// # #[derive(Clone, serde::Serialize, serde::Deserialize)]
/// # struct Health(f32);
/// # gizmo::core::impl_component!(Health);
/// let mut registry = gizmo::full_scene_registry();
/// registry
///     .register_serializable::<Health>("Health")
///     .expect("name must not collide with a built-in");
/// // `registry` now round-trips Health alongside everything the engine registers.
/// ```
#[cfg(feature = "scene")]
pub fn full_scene_registry() -> scene::registry::SceneRegistry {
    let mut reg = app::scene_registry::full_scene_registry();
    register_facade_components(&mut reg);
    reg
}

/// The components this crate defines itself, which `gizmo-app`'s registry cannot see.
#[cfg(feature = "scene")]
fn register_facade_components(reg: &mut scene::registry::SceneRegistry) {
    #[allow(unused_macros)]
    macro_rules! reg_or_warn {
        ($ty:ty, $name:literal) => {
            if let Err(e) = reg.register_serializable::<$ty>($name) {
                tracing::warn!(component = $name, error = ?e, "[Scene] component registration failed");
            }
        };
    }
    // A strategy game's units keep being selectable, with their bars and ring colours.
    #[cfg(feature = "rts")]
    reg_or_warn!(gizmo_rts::Selectable, "Selectable");
    #[cfg(all(
        feature = "rts",
        feature = "render",
        feature = "physics",
        feature = "ui"
    ))]
    {
        reg_or_warn!(rts::HealthBar, "HealthBar");
        reg_or_warn!(rts::RingColour, "RingColour");
    }
    #[cfg(feature = "render")]
    {
        reg_or_warn!(systems::render::Typewriter, "Typewriter");
        reg_or_warn!(systems::render::LocalizedLabel, "LocalizedLabel");
        reg_or_warn!(systems::fps_look::FpsLook, "FpsLook");
    }
    // **A UI is saved as it stands.** Its tree and look (`Style`, `BackgroundColor`, `ZIndex`, …),
    // the boxes the last layout gave it (`Node`, laid out again the next frame), and each control's
    // value — a slider's, a switch's, a list's selection and whether it is open, a scroll's offset,
    // what was typed, a tween where it had got to. Not the pointer's: a drag, a press, a finger on
    // a stick, a click and this frame's "changed" are a gesture under way, and come back at rest
    // (see each type) — brought back held, the first frame would let go of them.
    #[cfg(feature = "ui")]
    {
        reg_or_warn!(gizmo_ui::UiRoot, "UiRoot");
        // (a root laid out in the window's safe area — a HUD's place on a phone; 2026-12-02, registered
        // when the scene-fidelity test caught it)
        reg_or_warn!(gizmo_ui::SafeAreaRoot, "SafeAreaRoot");
        reg_or_warn!(gizmo_ui::Node, "Node");
        reg_or_warn!(gizmo_ui::Style, "Style");
        reg_or_warn!(gizmo_ui::BackgroundColor, "BackgroundColor");
        reg_or_warn!(gizmo_ui::ZIndex, "ZIndex");
        reg_or_warn!(gizmo_ui::ClipContent, "ClipContent");
        reg_or_warn!(gizmo_ui::SidewaysKeys, "SidewaysKeys");
        reg_or_warn!(gizmo_ui::Interaction, "Interaction");
        reg_or_warn!(gizmo_ui::Clicked, "Clicked");
        reg_or_warn!(gizmo_ui::DoubleClicked, "DoubleClicked");
        reg_or_warn!(gizmo_ui::Scroll, "Scroll");
        reg_or_warn!(gizmo_ui::Drag, "Drag");
        reg_or_warn!(gizmo_ui::DropTarget, "DropTarget");
        reg_or_warn!(gizmo_ui::Tooltip, "Tooltip");
        reg_or_warn!(gizmo_ui::Slider, "Slider");
        reg_or_warn!(gizmo_ui::ProgressBar, "ProgressBar");
        reg_or_warn!(gizmo_ui::Toggle, "Toggle");
        reg_or_warn!(gizmo_ui::Dropdown, "Dropdown");
        reg_or_warn!(gizmo_ui::text_input::TextInput, "TextInput");
        reg_or_warn!(gizmo_ui::UiTransform, "UiTransform");
        reg_or_warn!(gizmo_ui::UiTween, "UiTween");
        reg_or_warn!(gizmo_ui::VirtualStick, "VirtualStick");
        reg_or_warn!(gizmo_ui::VirtualButton, "VirtualButton");
        // The look the UI gained on 2026-11-27/28 — each already serde, none registered until the
        // scene-fidelity test caught it (2026-11-29).
        reg_or_warn!(gizmo_ui::BackdropBlur, "BackdropBlur");
        reg_or_warn!(gizmo_ui::BackgroundGradient, "BackgroundGradient");
        reg_or_warn!(gizmo_ui::BorderColor, "BorderColor");
        reg_or_warn!(gizmo_ui::BorderRadius, "BorderRadius");
        reg_or_warn!(gizmo_ui::BorderStyle, "BorderStyle");
        reg_or_warn!(gizmo_ui::BorderArc, "BorderArc");
        reg_or_warn!(gizmo_ui::BoxShadow, "BoxShadow");
        reg_or_warn!(gizmo_ui::ContentSize, "ContentSize");
        reg_or_warn!(gizmo_ui::Outline, "Outline");
        reg_or_warn!(gizmo_ui::UiCursor, "UiCursor");
    }
    #[cfg(feature = "physics")]
    reg_or_warn!(systems::auto_collider::AutoBoxCollider, "AutoBoxCollider");
    // Saved with the body it holds: the body's `RigidBody` is saved kinematic while it waits, and
    // only this says what to give it back.
    #[cfg(feature = "physics")]
    reg_or_warn!(systems::chunk_system::ChunkFrozen, "ChunkFrozen");
    reg_or_warn!(systems::lifetime::DespawnAfter, "DespawnAfter");
    reg_or_warn!(systems::lifetime::DespawnBelowY, "DespawnBelowY");
    reg_or_warn!(systems::spin::Spin, "Spin");
    #[cfg(feature = "physics-soft")]
    {
        reg_or_warn!(gizmo_physics_soft::Cloth, "Cloth");
        reg_or_warn!(gizmo_physics_soft::Rope, "Rope");
        reg_or_warn!(gizmo_physics_soft::SoftBodyMesh, "SoftBodyMesh");
    }
    let _ = reg;
}

/// [`full_scene_registry`] plus every component the game registered into `world` with
/// [`register_editor_component`] — what to save and load a scene with when the game has
/// components of its own. The editor's save and load use exactly this.
#[cfg(feature = "scene")]
pub fn scene_registry_for(world: &core::World) -> scene::registry::SceneRegistry {
    let mut reg = app::scene_registry::scene_registry_for_world(world);
    register_facade_components(&mut reg);
    reg
}

/// Makes one of the game's own components a first-class citizen of the editor and of scene files.
///
/// Registers `T` under `name` in `world`'s `ComponentRegistry` resource (creating the resource if
/// there is none), with everything an editor needs: the inspector shows and edits its fields, the
/// ➕ menu adds it (as `T::default()`), its section removes it, and an editor save writes it —
/// as does any save through [`scene_registry_for`].
///
/// ```no_run
/// # use gizmo::prelude::*;
/// #[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
/// struct Health { hp: f32, lives: u32 }
/// gizmo::core::impl_component!(Health);
///
/// # let mut world = World::new();
/// gizmo::register_editor_component::<Health>(&mut world, "Health")
///     .expect("the name must not collide with a built-in");
/// ```
///
/// # Errors
/// [`RegistryError`](core::RegistryError) if `name` is taken by another type or `T` is already
/// registered under another name.
pub fn register_editor_component<T>(
    world: &mut core::World,
    name: &str,
) -> Result<(), core::RegistryError>
where
    T: core::component::Component + serde::Serialize + serde::de::DeserializeOwned + Default,
{
    if world.get_resource::<core::ComponentRegistry>().is_none() {
        world.insert_resource(core::ComponentRegistry::new());
    }
    let mut registry = world
        .get_resource_mut::<core::ComponentRegistry>()
        .expect("inserted just above");
    registry.register_editable::<T>(name)
}

#[cfg(feature = "ui")]
pub use gizmo_ui as ui;

#[cfg(feature = "animation")]
pub use gizmo_animation as animation;

#[cfg(feature = "network")]
pub use gizmo_net as net;

// === 3. Parti Re-Export (Kullanıcının ayrıca eklemesine gerek kalmasın) ===
pub use gizmo_core::gizmo_log;

/// 1.0 contract: the external graphics/window types below (`wgpu`, `bytemuck`,
/// `egui`, `winit`) are deliberately part of the public API. Their versions
/// depend on the semver of the relevant renderer/window crate; a major version
/// bump in these external crates counts as breaking for the facade too.
#[cfg(feature = "render")]
pub use bytemuck;

/// 1.0 contract: this external graphics type is deliberately part of the public
/// API; its version depends on the semver of the relevant UI crate. It is enabled
/// with the `egui` feature (overlay UI / editor).
#[cfg(feature = "egui")]
pub use egui;

/// 1.0 contract: this external graphics type is deliberately part of the public
/// API; its version depends on the semver of the renderer crate.
#[cfg(feature = "render")]
pub use wgpu;

/// 1.0 contract: this external window type is deliberately part of the public
/// API; its version depends on the semver of the window crate.
#[cfg(feature = "window")]
pub use winit;
