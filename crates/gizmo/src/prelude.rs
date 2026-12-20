// ============================================================
//  Gizmo Engine — Prelude
//  `use gizmo::prelude::*;` ile her şey import edilir.
// ============================================================

// === ECS Temelleri ===
pub use crate::core::{
    asset::{Assets, Handle},
    component::{Children, MeshSource, Parent},
    in_state,
    system::{FixedUpdate, IntoSystemChain, IntoSystemConfig, Local, Startup, Update},
    Bundle, BundleExt, Component, DespawnOnEnter, DespawnOnExit, Entity, EntityName, EventMutator,
    EventReader, EventWriter, Events, PoolManager, Pooled, Res, ResMut, Schedule, State, Time,
    Timer, TimerMode, WindowInfo, World,
};

// === Hazır Bundle'lar ===
// The prelude narrows with the feature set rather than disappearing: a headless build still
// gets the ECS, math, physics and app surface, just not the renderer-backed bundles.
#[cfg(all(feature = "render", feature = "physics"))]
pub use crate::bundles::Prefab;
#[cfg(feature = "physics")]
pub use crate::bundles::RigidBodyBundle;
#[cfg(feature = "render")]
pub use crate::bundles::{
    CameraBundle, DirectionalLightBundle, MeshBundle, PointLightBundle, SpotLightBundle,
};

// === ECS Sorgu Sistemi ===
pub use crate::core::query::{Changed, Mut, Or, Query, With, Without};

// === ECS Komut Kuyruğu ===
pub use crate::core::{Commands, EntityCommands};

// === Matematik ===
pub use crate::math::{EulerRot, Mat4, Quat, Ray, Vec2, Vec3, Vec4};

// === Sadelik API ===
// A plugin is written against `AppLike` (its `build` takes one), so the two go together.
pub use crate::app::{App, AppLike, Plugin};
#[cfg(feature = "render")]
pub use crate::asset_server::AssetServer;
pub use crate::color::Color;
// Everything in `plugins` is physics-gated, so without that feature this glob imports an empty
// module — which is a warning, in the one configuration no lint gate was looking at.
#[cfg(feature = "physics")]
pub use crate::plugins::*;
#[cfg(all(feature = "render", feature = "physics"))]
pub use crate::spawner::{Commands as SpawnCommands, GltfLoadError, InputExt, WorldExt};

// Temel Makrolar
pub use crate::gizmo_log;

// === Fizik ===
// NOTE: `Transform` and `GlobalTransform` live in `gizmo-physics-core`, so the `physics`
// feature is what puts even the basic spatial types in the prelude. Moving them into
// `gizmo-core` would let a render-only or logic-only build have transforms — tracked in
// docs/ENGINE.md.
pub use gizmo_math::Aabb;
pub use gizmo_math::Rng;
pub use gizmo_physics_core::components::GlobalTransform;
pub use gizmo_physics_core::{Collider, ColliderShape, Transform};
#[cfg(feature = "physics")]
pub use gizmo_physics_rigid::components::{RigidBody, Velocity};
// Strings in several languages, and labels that follow the language.
pub use crate::app::locale::{Locale, LocalizedText};
#[cfg(feature = "render")]
pub use crate::renderer::tween::{Ease, Tween};
// Keyed property tracks: which component fields a clip may animate (`"PointLight.intensity"`), and
// the world's registry of them with the engine's in it — where a game registers its own.
#[cfg(feature = "render")]
pub use crate::renderer::keyed_animation::{
    animatable_properties, PropertyError, PropertyKind, PropertyRegistry, PropertyValue,
    PropertyVector,
};

// === Renderer Bileşenleri ===
#[cfg(feature = "render")]
pub use crate::renderer::asset::AssetManager;
// A label typed out a character at a time.
#[cfg(feature = "render")]
pub use crate::renderer::components::{
    BlendMode, Camera, CameraShake, CompactInstance, DirectionalLight, Impostor, LightRole,
    Material, MaterialDesc, Mesh, MeshData, MeshInstance, MeshInstances, MeshRenderer, Occluder,
    PlanarReflection, PointLight, RectLight, SpotLight,
};
#[cfg(feature = "render")]
pub use crate::renderer::RenderContext;
#[cfg(feature = "render")]
pub use crate::renderer::Renderer;
#[cfg(feature = "render")]
pub use crate::renderer::{GizmoRendererSystem, Gizmos};
#[cfg(feature = "render")]
pub use crate::systems::render::Typewriter;

// === Hazır Sistemler ===
#[cfg(feature = "render")]
pub use crate::systems::render::default_render_pass;
// The frame drawn from a copy of the game world, on the render thread: `set_render_stage(RenderWorld::new())`,
// with the game's renderer settings (`with_settings`) and passes (`with_pass`) on it.
#[cfg(feature = "render")]
pub use crate::systems::render::RenderContextExt;
#[cfg(feature = "render")]
pub use crate::systems::render::RenderWorld;
// "Bir komponent ekle, plugin çalıştır, motor halletsin" ergonomik sistemleri —
// prelude'da öne çıkar (elle her frame yeniden yazma tuzağını önlemek için).
#[cfg(feature = "physics")]
pub use crate::systems::auto_collider::{derived_box_half_extents, AutoBoxCollider};
pub use crate::systems::lifetime::{DespawnAfter, DespawnBelowY, LifetimePlugin};
pub use crate::systems::spin::{Spin, SpinPlugin};
// Bir varlığın dünyadaki yeri ŞİMDİ — `GlobalTransform` bir kare geride.
#[cfg(feature = "render")]
pub use crate::systems::fps_look::{FpsLook, FpsLookPlugin};
pub use crate::systems::transform::{world_matrix, world_position};

// === Uygulama Çerçevesi ===

// === Windowing & Input ===
pub use crate::core::input::Input;
/// Gamepad vocabulary. Unconditional, like `Input` itself: the state types live in
/// `gizmo-core` and a game can be written against them whatever the app layer was built with —
/// with no backend (or on the web) `input.gamepad()` simply stays `None`.
pub use crate::core::input::{
    AxisDirection, Gamepad, GamepadAxis, GamepadButton, GamepadDeadzone, GamepadId, Gamepads,
};

#[cfg(feature = "window")]
pub use winit::event::{ElementState, MouseButton};
/// `KeyCode` alias for the `input.key(Key::W)` shorthand.
#[cfg(feature = "window")]
pub use winit::keyboard::KeyCode as Key;
#[cfg(feature = "window")]
pub use winit::keyboard::{KeyCode, PhysicalKey};

// === GPU (sık kullanılan tipler) ===
#[cfg(feature = "render")]
pub use wgpu;

// === Audio (feature flag ile) ===
#[cfg(feature = "audio")]
pub use crate::audio::{AudioListener, AudioManager, AudioSource, Mixer, PlayOptions, ReverbZone};

// === Scene (feature flag ile) ===
#[cfg(feature = "scene")]
pub use crate::scene::{SceneData, SceneRegistry};

// === Scripting (feature flag ile) ===
#[cfg(feature = "scripting")]
pub use crate::scripting as gizmo_scripting;

// === UI (feature flag ile) ===
#[cfg(feature = "ui")]
pub use crate::ui::prelude::*;

// === Animation (feature flag ile) ===
#[cfg(feature = "animation")]
pub use crate::animation::{clip::*, player::*};

// === Sadelik Modüler Sistemleri (Phase 3) ===
#[cfg(all(feature = "window", feature = "render", feature = "physics"))]
pub use crate::simple::{CameraSettings, CameraState, EditorState, LightingSettings};
