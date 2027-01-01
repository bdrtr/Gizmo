//! glTF / OBJ asset loading for `AssetManager`, decomposed into focused submodules:
//! `obj` (OBJ meshes), `images` (texture upload + colour-space), `material` (samplers +
//! bind groups), `mesh` (vertex assembly / tangents / `parse_gltf_node`), `animation` and
//! `skeleton` (skinned-mesh data). This module keeps the public scene types and the two
//! top-level glTF entry points; each submodule owns one concern. Split from the former
//! 1347-line `loaders.rs` — pure moves, no behaviour change.

use super::decode_obj_vertices_for_async;
use super::error::AssetError;
use super::pace::{at_once, Pace};
use crate::components::{Material, Mesh};
use crate::renderer::Vertex;
use gizmo_animation::skeletal::{AnimationClip, Keyframe, SkeletonHierarchy, SkeletonJoint, Track};
use gizmo_math::{Quat, Vec3};
use std::sync::Arc;
use wgpu::util::DeviceExt;

mod animation;
pub mod gltf_compat;
mod images;
mod material;
pub mod meshopt;
pub use material::{gltf_image_key, split_gltf_image_key};
mod mesh;
pub(crate) use mesh::gltf_primitive_vertices;
mod obj;
mod skeleton;

// Submodule helpers invoked (unqualified) by `load_gltf_from_import` below.
use animation::parse_animations;
use images::{classify_gltf_image_srgb, gltf_normal_maps, upload_gltf_images, wants_its_texels};
pub(crate) use images::{GltfImageKey, GpuImage};
use material::build_gltf_materials;
use skeleton::parse_skeletons;

/// A glTF/GLB file's animation clips, read without a GPU.
///
/// The clips [`load_gltf_scene`](crate::asset::AssetManager::load_gltf_scene) gives a spawned
/// model, and only those: no mesh, texture or skeleton is made, so a run with no GPU — a headless
/// test, a server — builds the same `AnimationStateMachine` the windowed game builds from the same
/// file, and its logic is timed by the same clips (a roll over when its clip is). Until 2026-12-20
/// the clips came only out of that GPU import, and a headless game had to make up their lengths.
pub fn read_gltf_clips(path: &str) -> Result<Vec<AnimationClip>, AssetError> {
    let (document, buffers, _images) =
        gltf_compat::import(path).map_err(|source| AssetError::GltfImport {
            path: std::path::PathBuf::from(path),
            source,
        })?;
    Ok(parse_animations(&document, &buffers))
}

// ============================================================================
//  Public data structures
// ============================================================================

/// One node of an imported glTF scene tree, flattened into engine terms.
///
/// The transform is kept decomposed rather than as a matrix because that is how the engine's
/// `Transform` stores it, and because recomposing then re-decomposing a matrix loses the
/// distinction between a negative scale and a rotation.
pub struct GltfNodeData {
    /// Its index in the glTF document, which is how animation channels refer to it.
    pub index: usize,
    /// Its name, if the file gave it one.
    pub name: Option<String>,
    /// Index into [`GltfSceneAsset::skeletons`] if this node drives a skin.
    pub skin_index: Option<usize>,
    /// Its local translation.
    pub translation: [f32; 3],
    /// Its local rotation, as a quaternion `xyzw`.
    pub rotation: [f32; 4],
    /// Its local scale.
    pub scale: [f32; 3],
    /// Its glTF primitives: a mesh each, with its material.
    pub primitives: Vec<GltfPrimitive>,
    /// Its children, already resolved — the tree is materialised at import rather than left as
    /// indices.
    pub children: Vec<GltfNodeData>,
}

/// One primitive of a glTF node: its mesh, its material, and the name the file gives that
/// material.
///
/// The name is what a game finds a model's parts by once the model is built — the surfaces it
/// recolours per owner, a part it hides: `spawn_gltf` and a `GltfModel` name each primitive's
/// entity after it.
pub struct GltfPrimitive {
    /// The geometry.
    pub mesh: Mesh,
    /// Its material, if the file gives one.
    pub material: Option<Material>,
    /// That material's name in the file.
    pub material_name: Option<String>,
}

/// A whole imported glTF scene: its node trees, its animations and its skeletons.
pub struct GltfSceneAsset {
    /// The scene's root nodes.
    pub roots: Vec<GltfNodeData>,
    /// Every animation clip in the file.
    pub animations: Vec<AnimationClip>,
    /// Every skin, as a joint hierarchy.
    pub skeletons: Vec<SkeletonHierarchy>,
}

// ============================================================================
//  glTF — top-level entry points (orchestration; concerns live in the submodules)
// ============================================================================

impl super::AssetManager {
    /// [`load_gltf_scene`](Self::load_gltf_scene), once per path: the second call for a path hands back
    /// the first one's scene. For what has to be read from a model again and again — its skeletons
    /// and clips, for every reopened instance of it — without importing the file each time.
    ///
    /// # Errors
    ///
    /// As [`load_gltf_scene`](Self::load_gltf_scene); a failure is not remembered, so the next call
    /// tries again.
    pub fn gltf_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture_bind_group_layout: &wgpu::BindGroupLayout,
        path_or_uuid: &str,
    ) -> Result<Arc<GltfSceneAsset>, AssetError> {
        let pace = Pace::default();
        at_once(self.gltf_scene_paced(
            device,
            queue,
            texture_bind_group_layout,
            path_or_uuid,
            &pace,
        ))
    }

    /// [`gltf_scene`](Self::gltf_scene), stopping as `pace` says.
    pub(crate) async fn gltf_scene_paced(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture_bind_group_layout: &wgpu::BindGroupLayout,
        path_or_uuid: &str,
        pace: &Pace,
    ) -> Result<Arc<GltfSceneAsset>, AssetError> {
        if let Some(scene) = self.gltf_scenes.get(path_or_uuid) {
            return Ok(scene.clone());
        }
        let white = self.create_white_texture(device, queue, texture_bind_group_layout);
        let scene = self
            .load_gltf_scene_paced(
                device,
                queue,
                texture_bind_group_layout,
                white,
                path_or_uuid,
                pace,
            )
            .await?;
        let scene = Arc::new(scene);
        self.gltf_scenes
            .insert(path_or_uuid.to_string(), scene.clone());
        Ok(scene)
    }

    /// Imports a glTF/GLB file into engine types: meshes and materials into the cache, and the
    /// node tree, animations and skeletons into the returned [`GltfSceneAsset`].
    pub fn load_gltf_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture_bind_group_layout: &wgpu::BindGroupLayout,
        default_tbind: Arc<wgpu::BindGroup>,
        path_or_uuid: &str,
    ) -> Result<GltfSceneAsset, AssetError> {
        let pace = Pace::default();
        at_once(self.load_gltf_scene_paced(
            device,
            queue,
            texture_bind_group_layout,
            default_tbind,
            path_or_uuid,
            &pace,
        ))
    }

    async fn load_gltf_scene_paced(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture_bind_group_layout: &wgpu::BindGroupLayout,
        default_tbind: Arc<wgpu::BindGroup>,
        path_or_uuid: &str,
        pace: &Pace,
    ) -> Result<GltfSceneAsset, AssetError> {
        let file_path = self.resolve_path_from_meta_source(path_or_uuid)?;
        let cache_key = self
            .get_uuid(&file_path)
            .map(|id| id.to_string())
            .unwrap_or_else(|| file_path.clone());

        let import_result = if let Some(data) = self.embedded_assets.get(&file_path) {
            gltf_compat::import_slice_paced(data.as_ref(), pace).await
        } else {
            gltf_compat::import_paced(&file_path, pace).await
        };

        let (document, buffers, images) =
            import_result.map_err(|source| AssetError::GltfImport {
                path: std::path::PathBuf::from(&file_path),
                source,
            })?;
        pace.rest().await;
        self.load_gltf_from_import_paced(
            device,
            queue,
            texture_bind_group_layout,
            default_tbind,
            &cache_key,
            document,
            buffers,
            images,
            pace,
        )
        .await
    }

    /// Upload a pre-parsed glTF import to the GPU.
    ///
    /// Split from `load_gltf_scene` so that `gltf::import` (which is
    /// CPU-bound and blocks) can be called off the main thread while GPU
    /// upload happens here on the main thread.
    pub fn load_gltf_from_import(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture_bind_group_layout: &wgpu::BindGroupLayout,
        default_tbind: Arc<wgpu::BindGroup>,
        file_path: &str,
        document: gltf::Document,
        buffers: Vec<gltf::buffer::Data>,
        images: Vec<gltf::image::Data>,
    ) -> Result<GltfSceneAsset, AssetError> {
        let pace = Pace::default();
        at_once(self.load_gltf_from_import_paced(
            device,
            queue,
            texture_bind_group_layout,
            default_tbind,
            file_path,
            document,
            buffers,
            images,
            &pace,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    async fn load_gltf_from_import_paced(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture_bind_group_layout: &wgpu::BindGroupLayout,
        default_tbind: Arc<wgpu::BindGroup>,
        file_path: &str,
        document: gltf::Document,
        buffers: Vec<gltf::buffer::Data>,
        images: Vec<gltf::image::Data>,
        pace: &Pace,
    ) -> Result<GltfSceneAsset, AssetError> {
        // ── 1. Textures ───────────────────────────────────────────────────
        // Classify each image by usage so colour maps (base/emissive) are uploaded
        // as sRGB while data maps (normal/MR/AO) stay linear, then upload.
        self.ensure_material_defaults(device, queue);
        // (A file that asks for its texels as they are, pixel art, keeps them.)
        let compressor = self
            .material_defaults()
            .and_then(|d| d.packer.compressor.clone())
            .filter(|_| !wants_its_texels(&document));
        let srgb_flags = classify_gltf_image_srgb(&document, images.len());
        let gpu_images = upload_gltf_images(
            device,
            queue,
            file_path,
            &images,
            &srgb_flags,
            &gltf_normal_maps(&document, images.len()),
            &mut self.gltf_images,
            compressor.as_ref(),
            pace,
        )
        .await;
        // Each image by its name (`gltf_image_key`), in the colour space it was uploaded in: what a
        // glTF material's description names, so it resolves to these same textures.
        for (index, (image, srgb)) in gpu_images.iter().zip(&srgb_flags).enumerate() {
            self.view_cache.insert(
                (gltf_image_key(file_path, index), *srgb),
                Arc::new(image.view.clone()),
            );
        }

        // ── 2. Materials ──────────────────────────────────────────────────
        let defaults = self
            .material_defaults()
            .expect("material defaults ensured above");
        let gltf_materials = build_gltf_materials(
            device,
            queue,
            texture_bind_group_layout,
            file_path,
            &document,
            &gpu_images,
            defaults,
            &default_tbind,
        );

        // ── 3. Node tree ──────────────────────────────────────────────────
        let mut roots = Vec::new();
        let mut meshes =
            mesh::upload_gltf_meshes(device, &document, &buffers, file_path, pace).await;
        pace.rest().await;
        // One guard for the whole import, not one per root: a node named by two scenes — or
        // twice by one scene's root list — is the same duplicate as a node named by two
        // parents, and it materialises the same subtree twice. See `parse_gltf_node`.
        let mut materialised: std::collections::HashSet<usize> = std::collections::HashSet::new();
        for scene in document.scenes() {
            for node in scene.nodes() {
                if !materialised.insert(node.index()) {
                    continue;
                }
                roots.push(self.parse_gltf_node(
                    &node,
                    &mut meshes,
                    &gltf_materials,
                    file_path,
                    &mut materialised,
                ));
            }
        }

        pace.rest().await;

        // ── 4. Animations ─────────────────────────────────────────────────
        let animations = parse_animations(&document, &buffers);

        pace.rest().await;

        // ── 5. Skeletons ──────────────────────────────────────────────────
        // Build a node-index → parent-node-index lookup (used when resolving
        // bone parents and the armature root transform).
        let node_parents: std::collections::HashMap<usize, usize> = document
            .nodes()
            .flat_map(|parent| {
                parent
                    .children()
                    .map(move |child| (child.index(), parent.index()))
            })
            .collect();

        // Build a fast node-index → Node lookup so we avoid O(n) `.nth()`.
        let nodes_by_index: Vec<gltf::Node> = document.nodes().collect();

        let skeletons = parse_skeletons(&document, &buffers, &node_parents, &nodes_by_index);

        Ok(GltfSceneAsset {
            roots,
            animations,
            skeletons,
        })
    }
}

#[cfg(test)]
mod read_gltf_clips_tests {
    use super::*;

    /// A GLB with one node and one clip, "Wave": the node goes 1 m up and back in 1.25 s.
    fn waving_glb() -> Vec<u8> {
        waving_glb_with("")
    }

    /// [`waving_glb`] with `animation` added to the clip's JSON object (`,"extras":{…}`).
    fn waving_glb_with(animation: &str) -> Vec<u8> {
        let times = [0.0f32, 0.625, 1.25];
        let places = [[0.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 0.0]];
        let mut bin: Vec<u8> = times.iter().flat_map(|t| t.to_le_bytes()).collect();
        bin.extend(places.iter().flatten().flat_map(|v| v.to_le_bytes()));
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],
            "nodes":[{{"name":"hand"}}],
            "buffers":[{{"byteLength":{len}}}],
            "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":12}},
                           {{"buffer":0,"byteOffset":12,"byteLength":36}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"SCALAR","min":[0.0],"max":[1.25]}},
                         {{"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"}}],
            "animations":[{{"name":"Wave","samplers":[{{"input":0,"output":1}}],
                            "channels":[{{"sampler":0,"target":{{"node":0,"path":"translation"}}}}]{animation}}}]}}"#,
            len = bin.len()
        );
        let mut json = json.into_bytes();
        json.resize(json.len().next_multiple_of(4), b' ');
        let total = 12 + 8 + json.len() + 8 + bin.len();
        let mut glb = Vec::with_capacity(total);
        glb.extend(b"glTF");
        glb.extend(2u32.to_le_bytes());
        glb.extend((total as u32).to_le_bytes());
        glb.extend((json.len() as u32).to_le_bytes());
        glb.extend(b"JSON");
        glb.extend(json);
        glb.extend((bin.len() as u32).to_le_bytes());
        glb.extend(b"BIN\0");
        glb.extend(bin);
        glb
    }

    #[test]
    fn a_files_clips_are_read_without_a_gpu() {
        let dir = std::env::temp_dir().join(format!("gizmo-clips-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wave.glb");
        std::fs::write(&path, waving_glb()).unwrap();
        let clips = read_gltf_clips(path.to_str().unwrap());
        std::fs::remove_dir_all(&dir).ok();
        let clips = clips.expect("the file imports");
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].name, "Wave");
        assert!(
            (clips[0].duration - 1.25).abs() < 1e-6,
            "{}",
            clips[0].duration
        );
        assert_eq!(clips[0].translations.len(), 1, "one channel, the hand's");
    }

    /// A clip's named moments come from its `extras.markers` (what Blender writes for an action's
    /// custom property), in time order; a time that is not a number of seconds is left out.
    #[test]
    fn a_clips_markers_come_from_its_extras() {
        let dir = std::env::temp_dir().join(format!("gizmo-clip-markers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wave.glb");
        std::fs::write(
            &path,
            waving_glb_with(
                r#","extras":{"markers":{"top":0.625,"start":0.0,"late":"soon","back":-1.0},"other":1}"#,
            ),
        )
        .unwrap();
        let clips = read_gltf_clips(path.to_str().unwrap());
        std::fs::remove_dir_all(&dir).ok();
        let clip = &clips.expect("the file imports")[0];
        let markers: Vec<(&str, f32)> = clip
            .markers
            .iter()
            .map(|m| (m.name.as_str(), m.time))
            .collect();
        assert_eq!(markers, [("start", 0.0), ("top", 0.625)]);
        assert_eq!(clip.marker("top"), Some(0.625));

        let plain = read_gltf_clips_from(&waving_glb());
        assert!(
            plain[0].markers.is_empty(),
            "a clip with no extras has no markers"
        );
    }

    /// The clips of a GLB held in memory, through a file.
    fn read_gltf_clips_from(glb: &[u8]) -> Vec<AnimationClip> {
        let dir = std::env::temp_dir().join(format!("gizmo-clip-plain-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plain.glb");
        std::fs::write(&path, glb).unwrap();
        let clips = read_gltf_clips(path.to_str().unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        clips
    }

    #[test]
    fn a_missing_file_is_an_import_error() {
        let error = read_gltf_clips("/nonexistent/gizmo/clips.glb").unwrap_err();
        assert!(matches!(error, AssetError::GltfImport { .. }), "{error}");
    }
}
