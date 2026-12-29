// Each system module is gated on the dependencies it actually uses. `physics` is the simulation:
// `Transform` is there without it, and a system that only places things is not gated on it.
#[cfg(all(feature = "audio", feature = "render"))]
/// Spatial audio: the listener follows the camera and emitters follow their entities.
pub mod audio;
#[cfg(feature = "physics")]
/// Deriving a collider from an entity's visual scale, so the physics and the mesh cannot drift
/// apart.
pub mod auto_collider;
/// World streaming by chunk: which square of the world is loaded around the player.
pub mod chunk_system;
#[cfg(feature = "render")]
pub mod fps_look;
/// Entities that despawn themselves after a set time — particles, decals, debris.
pub mod lifetime;
// The fighting-game HUD — the fighters' bars, names, round and K.O. — in the game's own UI.
#[cfg(all(feature = "physics-dynamics", feature = "ui", feature = "render"))]
pub mod fight_hud;
/// The bridge between the ECS and the physics world: stepping it, and drawing its debug view.
#[cfg(feature = "physics")]
pub mod physics;
/// One frame of a running game — shared by the editor's Play mode and an exported game, which is
/// what makes "the export behaves like Play" a fact rather than a promise.
#[cfg(feature = "physics")]
pub mod play;
// Drawing physics between its steps — the pose before and after each fixed step, blended at draw.
/// One character held by another: grappled, arm in arm, carried.
#[cfg(feature = "physics")]
pub mod held;
#[cfg(feature = "physics")]
pub mod interpolation;
/// A lightmap receiver laid out at its size in the world (`sync_lightmap_layout_scales`).
#[cfg(feature = "render")]
pub mod lightmap_layout;
#[cfg(feature = "scene")]
/// Fulfilling a `PrefabRequest` — the resolver `gizmo-core` says the application must supply, and
/// which scripts' `entity.spawn_prefab` (now `entity::create_prefab`) had been producing requests
/// for with nothing to answer them.
pub mod prefab;
/// A skinned model that falls from the pose it is drawn in, and is drawn where its bodies are.
#[cfg(all(feature = "physics", feature = "render"))]
pub mod ragdoll;
/// The facade's render path: gathering the scene, batching it and recording the frame.
#[cfg(feature = "render")]
pub mod render;
/// Lines said: their voice, their words on the screen, who says them.
#[cfg(feature = "render")]
pub mod speech;
/// A tiny demo system that spins whatever carries its component — used in examples and tests.
pub mod spin;
/// A scene played out: camera, voices, words and gestures on one clock.
#[cfg(feature = "render")]
pub mod staging;
#[cfg(feature = "render")]
/// Texture and mesh streaming: what is resident, and what is loaded as the camera approaches.
pub mod streaming;
#[cfg(feature = "render")]
/// Turning a `Terrain` recipe into the `Mesh` a draw path can draw — on load and in an exported
/// game, not only when an editor slider moves.
pub mod terrain;
/// Transform propagation — turning a hierarchy of local transforms into world matrices.
pub mod transform;

#[cfg(all(feature = "audio", feature = "render"))]
pub use audio::*;
#[cfg(feature = "physics")]
pub use auto_collider::*;
pub use chunk_system::*;
#[cfg(feature = "render")]
pub use fps_look::*;
pub use lifetime::*;
#[cfg(feature = "render")]
pub use lightmap_layout::*;
#[cfg(feature = "physics")]
pub use physics::*;
#[cfg(feature = "physics")]
pub use play::{PlayLoop, PlayReport};
#[cfg(feature = "scene")]
pub use prefab::*;
#[cfg(feature = "render")]
pub use render::*;
pub use spin::*;
#[cfg(feature = "render")]
pub use streaming::*;
#[cfg(feature = "render")]
pub use terrain::*;
pub use transform::*;

// GPU-tested: a material edited at run time keeps the edit, in either direction. Outside
// `render/` because `render_parity` reads that directory as the game draw path.
#[cfg(all(test, feature = "render"))]
mod material_edit_tests;

/// Drawing a `Cloth` component — the mesh its nodes make, every frame.
#[cfg(all(feature = "render", feature = "physics-soft"))]
pub mod cloth;
#[cfg(all(feature = "render", feature = "physics-soft"))]
pub use cloth::{cloth_mesh_system, rope_mesh_system, soft_body_mesh_system};
