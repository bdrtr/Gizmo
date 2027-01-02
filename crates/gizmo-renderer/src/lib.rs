#![deny(clippy::undocumented_unsafe_blocks)]
#![warn(missing_docs)]
//! (`undocumented_unsafe_blocks` is a RATCHET: this crate carries no `unsafe` block without a
//! `// SAFETY:` line stating why it is sound, and the lint keeps it that way. Every crate in the
//! workspace except `gizmo-core` is at zero and denies it; `gizmo-core`'s ECS internals are the
//! measured remainder — see docs/ENGINE.md.)
//! GPU mesh rendering for the Gizmo engine (wgpu pipelines, materials, instancing).
//!
//! ## Frustum culling (CPU-side, before instancing)
//!
//! The renderer does not iterate entities; **your render loop** builds the instance list. So the
//! cull is yours too, and how you write it decides whether the frame costs `O(visible)` or
//! `O(everything you own)`.
//!
//! **Hold a [`RenderAabbTree`] across frames and query it.** Insert each renderable's
//! world-space box once, update it when it moves, remove it when it dies, and each frame ask
//! for the keys that survive the camera frustum and every shadow cascade. What comes back is a
//! conservative *superset* of the visible set, so your exact test still runs — on a few hundred
//! candidates instead of every mesh you own.
//!
//! Note the shape of the loop below: it still walks **every** renderable and uses the candidate
//! set only to *skip*. That is not an accident, and it is not the same as iterating the
//! candidate list. See the comment on the guard.
//!
//! ```
//! use gizmo_math::{Aabb, Mat4, Vec3};
//! use gizmo_renderer::{classify_visibility_world, Frustum, RenderAabbTree, Visibility};
//! use gizmo_renderer::components::MaterialType;
//!
//! # let view_proj = Mat4::perspective_rh(std::f32::consts::FRAC_PI_4, 1.0, 0.1, 100.0)
//! #     * Mat4::look_at_rh(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y);
//! # // Stands in for `mesh.bounds`: a unit cube in local space.
//! # let bounds = Aabb::new(Vec3::splat(-0.5), Vec3::splat(0.5));
//! // ── once, at load ──────────────────────────────────────────────────────────────
//! let mut index = RenderAabbTree::new();
//! let models = [
//!     Mat4::from_translation(Vec3::new(0.0, 0.0, -10.0)), // in front of the camera
//!     Mat4::from_translation(Vec3::new(0.0, 0.0, 50.0)),  // behind it
//! ];
//! for (key, model) in models.iter().enumerate() {
//!     // The key is yours to choose — an entity id, an index into your own array. It must be
//!     // small and dense. Insert the box of the transform the mesh is actually DRAWN with.
//!     index.insert(key as u32, bounds.transform(model));
//! }
//!
//! // ── every frame ────────────────────────────────────────────────────────────────
//! // ...`index.insert(key, new_box)` for whatever moved — an object that stayed inside its
//! // fat box costs one containment test and returns `false`.
//! // ...`index.insert(key, box)` for whatever was SPAWNED, too.
//! // ...`index.remove(key)`, or `index.retain(|k| still_alive(k))`, for whatever died.
//! let camera = Frustum::from_matrix(&view_proj);
//! let cascades: Vec<Frustum> = vec![]; // your shadow cascades, if you have them
//!
//! let mut candidates = Vec::new();
//! let mut frusta = vec![camera];
//! frusta.extend_from_slice(&cascades);
//! index.query_frusta(&frusta, &mut candidates); // sorted ascending, deduplicated
//!
//! # let mut instances = 0;
//! for (key, model) in models.iter().enumerate() {
//!     let key = key as u32;
//!     // THE GUARD — and note which way it fails. Skip a mesh only when the index KNOWS about
//!     // it and did not nominate it. A key the index never received — spawned this frame,
//!     // refused by `insert` (an empty `Mesh::bounds` is), deliberately not indexed (a
//!     // camera-locked backdrop), or simply forgotten by your maintenance — falls through to
//!     // the exact test and is drawn.
//!     //
//!     // Iterating `candidates` directly instead is the same loop with the `index.contains`
//!     // half deleted, and it converts every maintenance gap into geometry that silently
//!     // stops being drawn. Fail open: a false positive costs one exact test, a false
//!     // negative is an invisible building.
//!     if index.contains(key) && candidates.binary_search(&key).is_err() {
//!         continue;
//!     }
//!     // The index is a SKIP FILTER, never the decision. Run the exact test on what survives.
//!     let world_aabb = bounds.transform(model);
//!     match classify_visibility_world(
//!         &camera, &cascades, world_aabb, MaterialType::Pbr, false, 1.0,
//!     ) {
//!         Visibility::Culled => continue,
//!         Visibility::Camera => { /* main passes */ }
//!         Visibility::ShadowOnly => { /* shadow maps only */ }
//!     }
//! #   instances += 1;
//!     // ...push an `InstanceRaw` for this mesh.
//! }
//! # assert_eq!(instances, 1, "the box behind the camera is culled, not instanced");
//! ```
//!
//! [`Mesh`] carries a local-space [`Aabb`](gizmo_math::Aabb) (`bounds`);
//! [`Aabb::transform`](gizmo_math::Aabb::transform) puts it in world space. This pairs with
//! batched `draw(vertex_range, instance_start..instance_end)` so culled instances are never
//! written to the instance buffer.
//!
//! ### Which function to reach for
//!
//! * [`RenderAabbTree`] — the spatial index. Use it whenever you have more than a few hundred
//!   renderables. See [`visibility`] for the correctness argument (the candidate set is a
//!   superset by construction, so the draw list is unchanged) and for the two things that must
//!   **not** be indexed: camera-locked materials, and anything whose drawn box you cannot
//!   compute without the camera.
//! * [`classify_visibility_world`] — the exact per-object decision (camera / shadow-only /
//!   culled) against a world-space box. One `Aabb::transform` for the camera *and* every
//!   cascade.
//! * [`classify_visibility`] — the same, taking a model matrix and a local box. Convenience;
//!   it transforms the box for you.
//! * [`visible_in_frustum`] — the single-object primitive, one frustum, no material logic.
//!   Fine for a handful of objects, a debug overlay, or a one-off test.
//!
//! A spatial index answers "what might be on screen". If you also have a cell/region system for
//! streaming, LOD tiers or gameplay partitioning, **keep it** — a BVH has no stable region
//! identity and cannot answer those questions. The two are complementary.
//!
//! Implementation: [`frustum_cull`] re-exports [`Frustum`] and helpers from `gizmo-math`;
//! [`visibility`] holds the index.

pub(crate) mod material_pack;
pub mod material_sync;
// Which engine fields a keyed property track may animate, and the world's registry of them.
/// Loading, decoding and uploading meshes, textures and glTF scenes.
pub mod asset;
pub mod async_assets;
/// Auto exposure: the luminance sensor fed back into the composite pass, on the GPU.
pub mod auto_exposure;
pub mod backdrop;
pub(crate) mod block_compress;
pub mod capture;
/// Contrast-adaptive sharpening, the last post pass.
pub mod cas;
/// Clustered light culling — which lights can reach which part of the frame.
pub mod clustered;
pub mod components;
/// Light cookies: images a spot light projects through its cone.
pub mod cookies;
pub mod csm;
pub mod custom_material;
/// The immediate-mode line renderer behind the debug gizmos.
pub mod debug_renderer;
/// The deferred decal pass.
pub mod decal;
/// The G-buffer, its formats, and the deferred lighting pass.
pub mod deferred;
pub mod device_loss;
pub mod draw_order;
pub mod fog_of_war;
/// Frame generation: a frame moved on from the last one, presented between two drawn ones.
pub mod frame_generation;
pub mod frame_uniforms;
pub mod frustum_cull;
pub mod fxaa;
pub mod gi;
pub mod gltf_model;
pub mod gpu_memory;
pub mod ground;
/// Impostors culled on the GPU where they are hidden (`MeshInstances::with_occlusion_culling`): on
/// the full path, as the forward-only one draws no impostor.
#[cfg(not(gizmo_forward_only))]
pub mod impostor_cull;
pub mod interior;
pub mod irradiance;
mod irradiance_bake;
#[cfg(not(target_arch = "wasm32"))]
mod kept_chain;
pub mod lightmap_bake;
pub mod lightmap_uv;
#[cfg(not(gizmo_forward_only))]
pub mod live_irradiance;
pub mod local_exposure;
/// The shadow maps point, spot and rectangle lights cast through: one array, layers by rank.
pub mod local_shadows;
pub mod look;
pub mod luminance;
pub mod mesh_arena;
pub mod mesh_sync;
/// Per-object motion: last frame's model matrices and the G-buffer velocity target.
pub mod motion;
/// Occlusion culling: a small CPU depth buffer of what a game marked as an [`Occluder`](components::Occluder).
pub mod occlusion;
/// Planar reflections: the scene drawn again from the camera reflected in a mirror.
pub mod planar;
pub mod property_animation;
/// Reflection probes: the scene captured into a prefiltered cube for specular lighting.
pub mod reflection;
pub mod routing;
pub mod shader_graph;
/// Which casters a shadow pass draws: chunks of a batch's instances, culled by the pass's frustum.
pub mod shadow_culling;
pub mod sprite_sync;
pub mod text_sync;
#[cfg(not(target_arch = "wasm32"))]
pub mod texture_levels;
pub mod texture_pool;
pub mod upload;
// The wgpu descriptors written once (`compute_pipeline`, `buffer_entry`, `texture_2d_entry`).
pub(crate) mod descriptors;
pub mod gpu_context;
/// GPU SPH fluid simulation and its surface rendering.
pub mod gpu_fluid;
/// The GPU particle system — simulated and drawn from the same buffer.
pub mod gpu_particles;
pub mod gpu_smoke;
// How long the parts of a frame take on the GPU: timestamps read back a few frames later.
pub mod animation_lod;
pub mod crowd;
pub mod dynamic_resolution;
/// The renderer's own GPU rigid-body solver, separate from `gizmo-physics-rigid`.
pub mod gpu_physics;
pub mod gpu_timer;
/// The structs that mirror the shaders' own byte layouts.
pub mod gpu_types;
pub mod hot_reload;
pub mod pipeline;
/// The HDR post-process chain: bloom, depth of field, tone mapping and composite.
pub mod post_process;
pub mod view_targets;
// Rain falling round the camera and splashing where it lands (`Renderer::rainfall`).
/// The convenience loaders on [`Renderer`] — load a mesh or texture without touching the asset
/// manager directly.
pub mod asset_loading;
/// The sea's short waves, by a Fourier transform.
#[cfg(not(gizmo_forward_only))]
pub(crate) mod chop;
pub mod clouds;
/// Colour look-up tables: a grade, or a view transform defined by a table.
pub mod color_lut;
/// The environment drawn into a cube for the forward-only path.
pub(crate) mod env_cube;
/// An image as the sky: [`EnvironmentMap`](environment::EnvironmentMap).
pub mod environment;
pub mod outline;
/// The post-tonemap overlay: screen sprites, UI backgrounds and screen text on the final image.
mod overlay;
pub mod rain;
/// The rain map: the scene's depth from straight above, keeping what is under cover dry.
pub mod rain_map;
/// The [`Renderer`] itself — every GPU resource, and the entry points that drive a frame.
pub mod renderer;
/// [`ScreenFade`](screen_fade::ScreenFade): a colour over the whole picture — fades and flashes.
pub mod screen_fade;
#[cfg(test)]
mod shader_contract;
/// SMAA 1x, which takes FXAA's place in the post chain when it is on.
pub mod smaa;
/// Sprites: loaded images and the 2D quad pass.
pub mod sprite;
/// Screen-space ambient occlusion.
pub mod ssao;
/// Screen-space global illumination.
pub mod ssgi;
/// Screen-space reflections.
pub mod ssr;
/// Temporal anti-aliasing.
pub mod taa;
#[cfg(test)]
mod test_gpu;
/// Fonts, glyph rasterisation and text layout.
pub mod text;
mod texture_quality;
/// The frame copied under glass, for [`Material::transmission`](crate::components::Material::transmission).
pub mod transmission;
/// The UI's frosted glass: the frame behind a box, blurred (`gizmo_ui::BackdropBlur`).
mod ui_backdrop;
/// The Gaussian blur the UI's effects share.
mod ui_blur;
/// A text's soft shadow (`components::TextShadow`).
mod ui_shadow;
pub mod visibility;
/// Volumetric lighting — god rays through the shadow cascades.
pub mod volumetric;
pub mod water;
pub mod web_profile;

pub use backdrop::{
    backdrop_clip_position, backdrop_rgba, camera_locked_model, instance_model, is_camera_locked,
    BACKDROP_NDC_DEPTH,
};
pub use frame_uniforms::{
    CameraFrame, Clouds, EnvironmentFrame, Fog, Moon, SceneFrame, ShadowFrame, Sky, SunFrame,
    UnderwaterFog, Wetness, Wind, MAX_LIGHTS,
};
pub use frustum_cull::{
    classify_visibility, classify_visibility_world, unseen_visibility, visible_in_frustum, Frustum,
    Visibility,
};
// `NO_KEY` is deliberately NOT re-exported at the crate root — the name only means anything
// next to the index. Reach it as `gizmo_renderer::visibility::NO_KEY`.
pub use visibility::{RenderAabbTree, VisibleSet};
pub use web_profile::{PostProcessLevel, ShadowQuality, WebProfile};

pub use gizmo_animation::skeletal::{
    ActiveBlend, AnimationClip, AnimationLayer, AnimationLayers, AnimationPlayer, AnimationState,
    AnimationStateMachine, AnimationTransition, AnimationUpdate, BlendPoint, BlendSpace,
    BoneAttachment, BoneMask, InterpolationMode, Keyframe, LayerBlend, RootMotion,
    SkeletonHierarchy, SkeletonJoint, Track,
};
/// The ECS systems that advance animation players and write their poses into skeletons.
pub mod animation_system;
pub use animation_system::{
    advance_unposed_state_machines, animation_state_machine_update_system,
    animation_state_machine_update_system_seen, animation_update_system,
    animation_update_system_seen, upload_skin_poses,
};
pub use gizmo_animation::skeletal::decompose_mat4;

/// Keyed animation — a door, a platform, a cutscene camera keyed by position, rotation and scale; a
/// lamp, a material, a sprite keyed by a field:
/// [`KeyedAnimationPlayer`](keyed_animation::KeyedAnimationPlayer) plays an
/// [`AnimationClip`](keyed_animation::AnimationClip) of [`Track`](keyed_animation::Track)s —
/// transform tracks and property tracks, whose names the world's
/// [`PropertyRegistry`](keyed_animation::PropertyRegistry) holds (the engine's fields:
/// [`property_animation`]) — and the engine's frame drives it
/// ([`keyed_animation_system`](keyed_animation::keyed_animation_system)).
/// Named apart from the skeletal [`AnimationPlayer`] and [`AnimationClip`], which play a skin.
pub mod keyed_animation {
    pub use crate::property_animation::{animatable_properties, engine_properties};
    pub use gizmo_animation::clip::{
        AnimationClip, CubicTangents, InterpolatedValue, Interpolation, Keyframes, PropertyKind,
        Track, TrackError,
    };
    pub use gizmo_animation::player::AnimationPlayer as KeyedAnimationPlayer;
    pub use gizmo_animation::property::{
        PropertyError, PropertyRegistry, PropertyValue, PropertyVector,
    };
    pub use gizmo_animation::system::{
        advance_animation, apply_interpolated, keyed_animation_system,
    };
}
pub use asset::{
    decode_obj_vertices_for_async, decode_rgba_image_file, AssetError, AssetManager, GltfNodeData,
    GltfPrimitive, ObjIndexKind,
};
pub use async_assets::{
    AsyncAssetLoader, CompletedAsyncLoads, GltfImportCompletion, GltfImportError,
    ObjLoadCompletion, TextureReloadCompletion,
};
pub use cas::CasState;
pub use components::{
    Camera, DirectionalLight, LodGroup, LodLevel, Material, Mesh, MeshRenderer, PointLight,
    PostProcess, RectLight, SpotLight,
};
pub use csm::{
    cascade_split_distances, compute_directional_cascades, compute_directional_cascades_with,
    directional_cascade_view_projs, fitted_reach, seen_depth, shadow_distance_fade, SceneExtent,
    ShadowCascades, ShadowSettings, CASCADE_COUNT, CASCADE_LAMBDA, SHADOW_DISTANCE,
    SHADOW_FADE_FRACTION, SHADOW_MAP_RES,
};
pub use debug_renderer::{EditorLines, GizmoFrame, GizmoRendererSystem, Gizmos};
pub use decal::DecalState;
pub use deferred::{
    DeferredState, GBUFFER_ALBEDO_METALLIC_FORMAT, GBUFFER_NORMAL_ROUGHNESS_FORMAT,
    GBUFFER_WORLD_POSITION_FORMAT, GBUFFER_WORLD_TANGENT_FORMAT,
};
pub use draw_order::{batch_depth, sort_back_to_front};
pub use fxaa::{FxaaQuality, FxaaState};
pub use gi::{LightProbe, ProbeGrid, SHCoeffs};
/// Inverse kinematics — re-exported for the same reason: the frame preparation applies every
/// `ik::IkChains` to the skeleton beside it.
pub use gizmo_animation::ik;
/// Tweens — re-exported because the draw path drives them (`tween::tween_system`), the same way
/// it drives skeletal animation.
pub use gizmo_animation::tween;
pub use gpu_context::GpuContext;
pub use gpu_types::{
    InstanceRaw, LightData, MaterialParams, PostProcessUniforms, SceneUniforms, ShadowVsUniform,
    Vertex,
};
pub use hot_reload::AssetWatcher;
pub use pipeline::SceneState;
pub use post_process::PostProcessState;
pub use renderer::{RenderContext, Renderer, RendererGpu, RendererStart, RENDER_SCALE_MIN};
pub use ssao::{SsaoParams, SsaoQuality, SsaoState};
pub use ssgi::SsgiState;
pub use taa::TaaState;
