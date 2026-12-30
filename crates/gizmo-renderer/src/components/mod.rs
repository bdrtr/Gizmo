//! The renderer's ECS components — what an entity needs to be drawn, lit or looked at.
//!
//! Every submodule is re-exported here, so `components::Mesh` and `components::mesh::Mesh` are the
//! same type and callers need not know which file a component lives in.

/// Skinning and animation playback components.
pub mod animation;
/// Cameras: 3-D and 2-D, perspective and orthographic.
pub mod camera;
/// Trauma that shakes a camera — [`CameraShake`].
pub mod camera_shake;
/// A colour eased to a target — [`ColorTween`].
pub mod color_tween;
/// Projected decals.
pub mod decal;
/// Many copies of one mesh, drawn by one entity — [`MeshInstances`].
pub mod instances;
/// Lights: point (sphere, tube), spot, directional and rectangle.
pub mod light;
/// Marks a static mesh as given a lightmap when the scene is baked — [`LightmapReceiver`].
pub mod lightmap_receiver;
/// Materials and the shading route each one takes.
pub mod material;
/// Meshes and their per-entity render settings.
pub mod mesh;
/// Geometry made in code, as data the draw path uploads — [`MeshData`].
pub mod mesh_data;
/// Everything else an entity can carry: terrain, LOD groups, particle emitters, render targets,
/// fluid markers and the frame's render statistics.
pub mod misc;
/// Marks a big opaque thing as hiding what is behind it — [`Occluder`].
pub mod occluder;
/// The [`LightOccluder2D`] component — a shape that casts 2D shadows onto lit sprites.
pub mod occluder2d;
/// A flat surface that reflects the scene — [`PlanarReflection`].
pub mod planar_reflection;
/// The authored look — bloom, vignette, depth of field — on the camera that renders it.
pub mod post_process;
/// Where the scene is captured for specular reflections.
pub mod reflection_probe;
/// The [`Sprite`] component — an image the engine draws.
pub mod sprite;
/// The [`Text`] component — a string the engine draws.
pub mod text;
/// The [`Tilemap`] component — a grid of tiles from one tileset image.
pub mod tilemap;
/// Wireframes one entity at a time.
pub mod wireframe;

pub use animation::*;
pub use camera::*;
pub use camera_shake::CameraShake;
pub use color_tween::{color_tween_system, ColorTween};
pub use decal::*;
pub use instances::{CompactInstance, Impostor, MeshInstance, MeshInstances};
pub use light::*;
pub use lightmap_receiver::LightmapReceiver;
pub use material::*;
pub use mesh::*;
pub use mesh_data::MeshData;
pub use misc::*;
pub use occluder::Occluder;
pub use occluder2d::LightOccluder2D;
pub use planar_reflection::PlanarReflection;
pub use post_process::*;
pub use reflection_probe::*;
pub use sprite::*;
pub use text::*;
pub use tilemap::*;
pub use wireframe::{draws_wireframe, NoWireframe, Wireframe, WireframeColor};

gizmo_core::impl_component!(
    Mesh,
    Material,
    MaterialDesc,
    Skeleton,
    MeshRenderer,
    Camera,
    PointLight,
    Terrain,
    DirectionalLight,
    SpotLight,
    RectLight,
    LodGroup,
    LodLevel,
    LodGroupDesc,
    DrawDistance,
    RenderLayers,
    OutOfDrawDistance,
    DrawDistanceFade,
    ParticleEmitter,
    EditorRenderTarget,
    GameRenderTarget,
    RenderStats,
    Decal,
    DecalDesc,
    PostProcess,
    ReflectionProbe,
    Sprite,
    SpriteAnimation,
    Text,
    Tilemap
);
gizmo_core::impl_component!(
    FluidParticle,
    FluidHandle,
    FluidPhase,
    FluidInteractor,
    LightOccluder2D
);
