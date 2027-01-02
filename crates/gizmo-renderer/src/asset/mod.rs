use crate::components::mesh::PreparedMesh;
use crate::components::Mesh;
use crate::renderer::Vertex;
use gizmo_math::Vec3;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;
use wgpu::util::DeviceExt;

pub mod error;
#[cfg(any(target_arch = "wasm32", test))]
mod image_kind;
pub mod loaders;
mod moving;
pub(crate) mod pace;
pub mod preload;
pub mod primitives;
/// Meshes generated in code rather than loaded — extrusions and solids.
pub mod procedural;
/// Texture decoding, upload and the built-in fallback textures.
pub mod texture;
#[cfg(target_arch = "wasm32")]
pub(crate) mod web_image;

pub use error::{AssetError, ObjIndexKind};
pub use loaders::{read_gltf_clips, GltfNodeData, GltfPrimitive};

// ============================================================================
//  Asset metadata
// ============================================================================

/// Persisted alongside every asset file as `<filename>.meta`.
///
/// Stable UUIDs let editor tools and serialised scenes reference assets by
/// identity rather than by path, surviving renames and moves.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct AssetMeta {
    /// The asset's stable identifier, which is what a scene file references — a path can move,
    /// this cannot.
    pub uuid: Uuid,
    /// What the file held when the sidecar was last written, so that an identity whose file was
    /// renamed without it can be found again (see [`ContentId`]). `None` in a sidecar written before
    /// 2026-11-26, and absent from the file then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<ContentId>,
}

impl AssetMeta {
    /// A sidecar naming `uuid`, with no content recorded.
    pub fn new(uuid: Uuid) -> Self {
        Self {
            uuid,
            content: None,
        }
    }
}

/// A file's length and a 64-bit FNV-1a hash of its bytes: enough to recognise a file under a new
/// name, which is all it is used for — an asset renamed outside the editor, its sidecar left behind
/// under the old name. FNV-1a and not the standard library's hasher, whose output Rust does not
/// promise to keep, because this is written to disk and read back by later builds.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ContentId {
    /// The file's length in bytes.
    pub len: u64,
    /// FNV-1a (64-bit) of its bytes.
    pub fnv1a: u64,
}

impl ContentId {
    /// The content id of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        Self {
            len: bytes.len() as u64,
            fnv1a: h,
        }
    }

    /// The content id of the file at `path`, or `None` if it cannot be read.
    pub fn of_file(path: &Path) -> Option<Self> {
        gizmo_core::vfs::read(path).ok().map(|b| Self::of(&b))
    }
}

// ============================================================================
//  Free decode helpers (CPU-only, safe to call from worker threads)
// ============================================================================

/// Decode an image file to RGBA8 on a background thread (no GPU access). Read through
/// `gizmo_core::vfs`: the file system, or a mounted asset pack / file.
pub fn decode_rgba_image_file(path: &str) -> Result<(Vec<u8>, u32, u32), AssetError> {
    let bytes = gizmo_core::vfs::read(path).map_err(|e| AssetError::ImageDecode {
        path: PathBuf::from(path),
        source: image::ImageError::IoError(e),
    })?;
    let img = image::load_from_memory(&bytes)
        .map_err(|source| AssetError::ImageDecode {
            path: PathBuf::from(path),
            source,
        })?
        .to_rgba8();
    let (w, h) = img.dimensions();
    Ok((img.into_raw(), w, h))
}

/// Decode an OBJ file to a flat vertex buffer + AABB without touching the GPU.
///
/// Intended for use with [`crate::async_assets::AsyncAssetLoader`]: call this
/// on a worker thread, then hand the result to
/// [`AssetManager::install_obj_mesh`] on the main thread.
pub fn decode_obj_vertices_for_async(
    file_path: &str,
) -> Result<(Vec<Vertex>, gizmo_math::Aabb), AssetError> {
    let (models, _) = tobj::load_obj(
        file_path,
        &tobj::LoadOptions {
            single_index: true,
            triangulate: true,
            ignore_points: true,
            ignore_lines: true,
        },
    )
    .map_err(|source| AssetError::ObjLoad {
        path: PathBuf::from(file_path),
        source,
    })?;

    if models.is_empty() {
        return Err(AssetError::ObjEmpty {
            path: PathBuf::from(file_path),
        });
    }

    let mut aabb = gizmo_math::Aabb::empty();
    let mut vertices = Vec::new();

    for model in &models {
        let m = &model.mesh;
        let has_normals = !m.normals.is_empty();
        let has_texcoords = !m.texcoords.is_empty();
        let model_start = vertices.len(); // first vertex of this model

        for &raw_idx in &m.indices {
            let idx = raw_idx as usize;

            // ── Position ─────────────────────────────────────────────────
            let pos_base = idx * 3;
            if pos_base + 2 >= m.positions.len() {
                return Err(AssetError::ObjIndexOutOfRange {
                    path: PathBuf::from(file_path),
                    kind: ObjIndexKind::Position,
                    index: idx,
                    len: m.positions.len(),
                });
            }
            let position = [
                m.positions[pos_base],
                m.positions[pos_base + 1],
                m.positions[pos_base + 2],
            ];
            aabb.extend(Vec3::new(position[0], position[1], position[2]));

            // ── Normal (placeholder when absent; recalculated below) ──────
            let normal = if has_normals {
                let n_base = idx * 3;
                if n_base + 2 >= m.normals.len() {
                    return Err(AssetError::ObjIndexOutOfRange {
                        path: PathBuf::from(file_path),
                        kind: ObjIndexKind::Normal,
                        index: idx,
                        len: m.normals.len(),
                    });
                }
                [
                    m.normals[n_base],
                    m.normals[n_base + 1],
                    m.normals[n_base + 2],
                ]
            } else {
                [0.0, 1.0, 0.0] // temporary; flat normals computed below
            };

            // ── UV ────────────────────────────────────────────────────────
            let tex_coords = if has_texcoords {
                let uv_base = idx * 2;
                if uv_base + 1 >= m.texcoords.len() {
                    return Err(AssetError::ObjIndexOutOfRange {
                        path: PathBuf::from(file_path),
                        kind: ObjIndexKind::TexCoord,
                        index: idx,
                        len: m.texcoords.len(),
                    });
                }
                // OBJ UV origin is bottom-left; flip V to match GPU convention.
                [m.texcoords[uv_base], 1.0 - m.texcoords[uv_base + 1]]
            } else {
                [0.0, 0.0]
            };

            vertices.push(Vertex {
                position,
                normal,
                tex_coords,
                color: [1.0, 1.0, 1.0, 1.0],
                joint_indices: [0; 4],
                joint_weights: [0.0; 4],
                ..Default::default()
            });
        }

        // Compute flat normals per-model, only when the model lacks them.
        // This ensures models WITH normals are never touched.
        if !has_normals {
            let model_verts = &mut vertices[model_start..];
            let remainder = compute_flat_normals_inplace(model_verts);
            if remainder > 0 {
                tracing::error!(
                    "[AssetManager] WARN: '{file_path}' model '{}' has {remainder} \
                     trailing vertices that don't form a complete triangle — \
                     normals for those vertices left as Y-up.",
                    model.name
                );
            }
        }
    }

    Ok((vertices, aabb))
}

/// Compute flat (per-face) normals for a triangle-list vertex buffer in place.
///
/// Returns the number of leftover vertices that could not form a complete
/// triangle (should be 0 for well-formed meshes).
fn compute_flat_normals_inplace(vertices: &mut [Vertex]) -> usize {
    // `as_chunks_mut` returns (chunks, remainder) — the leftover is `.1`, where
    // `chunks_exact_mut` needed `into_remainder()`.
    let remainder_len = vertices.as_chunks_mut::<3>().1.len(); // borrow ends here

    for tri in vertices.as_chunks_mut::<3>().0 {
        let v0 = Vec3::from(tri[0].position);
        let v1 = Vec3::from(tri[1].position);
        let v2 = Vec3::from(tri[2].position);

        let cross = (v1 - v0).cross(v2 - v0);
        let normal = if cross.length_squared() > 1e-10 {
            cross.normalize()
        } else {
            Vec3::Y // degenerate triangle → default up
        };

        let n = [normal.x, normal.y, normal.z];
        tri[0].normal = n;
        tri[1].normal = n;
        tri[2].normal = n;
    }

    remainder_len
}

// ============================================================================
//  AssetManager
// ============================================================================

/// Shared 1×1 default textures + a neutral `MaterialParams` buffer used to fill
/// the auxiliary slots (normal / metallic-roughness / emissive / AO / params) of
/// a material bind group when the corresponding glTF map is absent.
///
/// The default values are chosen so the textured-PBR shader math reduces to the
/// scalar fallback with no branching:
/// * `flat_normal` = (0.5, 0.5, 1.0) → tangent-space (0,0,1) → unperturbed normal.
/// * `white` = (1,1,1,1) → neutral multiplier for MR / emissive / AO.
///
/// The auxiliary textures are stored as **linear** (`Rgba8Unorm`) — normal / MR /
/// AO data must NOT be gamma-decoded.
pub(crate) struct MaterialDefaults {
    // Keep the GPU textures alive for as long as any bind group references their views.
    _flat_normal_tex: wgpu::Texture,
    _white_tex: wgpu::Texture,
    _pool_placeholder_tex: wgpu::Texture,
    pub flat_normal_view: wgpu::TextureView,
    pub white_view: wgpu::TextureView,
    /// What binding 8, the texture pool's array, holds in a material that is not from a pool: two
    /// 1×1 white layers. Two, not one: an array of one layer is a plain 2D texture to WebGL2, which
    /// cannot then be bound where an array is declared.
    pub pool_placeholder_view: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
    pub params_buffer: wgpu::Buffer,
    /// What a material's occlusion and its own textures are drawn into (`crate::material_pack`).
    pub(crate) packer: crate::material_pack::MaterialPacker,
}

impl MaterialDefaults {
    /// The neutral maps, sampler and parameters every material's unset slots take — made once per
    /// asset manager (`AssetManager::ensure_material_defaults`) and once per texture pool.
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let mk_linear_1x1 = |label: &str, pixel: [u8; 4]| -> (wgpu::Texture, wgpu::TextureView) {
            let size = wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            };
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                // Linear (NOT sRGB) — normal / MR / AO carry data, not colour.
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &pixel,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4),
                    rows_per_image: Some(1),
                },
                size,
            );
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            (tex, view)
        };

        // Flat tangent-space normal (0.5, 0.5, 1.0) and neutral-white multiplier.
        let (flat_normal_tex, flat_normal_view) =
            mk_linear_1x1("__default_flat_normal__", [128, 128, 255, 255]);
        let (white_tex, white_view) = mk_linear_1x1("__default_white_map__", [255, 255, 255, 255]);

        // Tiled, blended and mipmapped: what a texture loaded by path is read through
        // (`install_decoded_material_texture`) and what glTF says a texture with no sampler gets.
        // It was nearest everywhere, so a texture handed to the builder with no sampler of its own —
        // every material built from `MaterialMaps`, and a reopened glTF model — read as hard texels
        // and shimmered at a distance, unlike the same texture loaded any other way.
        let sampler = crate::texture_quality::material_sampler(
            device,
            "material_default_sampler",
            wgpu::AddressMode::Repeat,
            wgpu::AddressMode::Repeat,
            wgpu::FilterMode::Linear,
            wgpu::FilterMode::Linear,
            true,
        );

        let params_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("__default_material_params__"),
            contents: bytemuck::cast_slice(&[crate::gpu_types::MaterialParams::default()]),
            usage: wgpu::BufferUsages::UNIFORM,
        });

        // Two white layers for binding 8 of a material that is not from a texture pool.
        let pool_placeholder_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("__texture_pool_placeholder__"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 2,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &pool_placeholder_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255u8; 8],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 2,
            },
        );
        let pool_placeholder_view =
            pool_placeholder_tex.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            });

        Self {
            _flat_normal_tex: flat_normal_tex,
            _white_tex: white_tex,
            _pool_placeholder_tex: pool_placeholder_tex,
            flat_normal_view,
            white_view,
            pool_placeholder_view,
            sampler,
            params_buffer,
            packer: crate::material_pack::MaterialPacker::new(device),
        }
    }
}

/// The renderer's asset cache: what has been loaded, under which key, and how a UUID maps to a
/// path.
///
/// Everything it holds is shared (`Arc`), so loading the same mesh twice returns the same GPU
/// buffers rather than a second copy.
pub struct AssetManager {
    mesh_cache: std::collections::HashMap<String, Mesh>,
    /// Receiver layouts ([`Self::receiver_mesh`], by [`Self::receiver_key`]) that failed: warned
    /// about once, not retried every frame.
    receiver_failures: std::collections::HashSet<String>,
    /// Uploads of [`MeshData`](crate::components::MeshData), keyed by the data's allocation. The
    /// held clone keeps that allocation alive, so its address cannot be reused by other data
    /// while the entry exists.
    data_meshes: std::collections::HashMap<usize, (crate::components::MeshData, Mesh)>,
    texture_cache: std::collections::HashMap<String, Arc<wgpu::BindGroup>>,
    /// The textures a game writes while it runs ([`write_data_texture`](Self::write_data_texture)), by name,
    /// with their size.
    data_textures: std::collections::HashMap<String, (wgpu::Texture, u32, u32)>,
    /// What makes the mip chain of the pictures among them
    /// ([`write_picture_texture`](Self::write_picture_texture)), built at the first one.
    picture_mips: Option<crate::texture_quality::MipmapBlitter>,
    /// Texture views by cache key and whether they were read as sRGB: what a material's maps are.
    view_cache: std::collections::HashMap<(String, bool), Arc<wgpu::TextureView>>,
    /// The base colour view of every material bind group in [`texture_cache`](Self::texture_cache)
    /// and [`material_cache`](Self::material_cache) that has one, under the same key: what a decal
    /// drawn with that bind group projects on the forward-only path, which copies it into its decal
    /// array ([`base_colour_view_of`](Self::base_colour_view_of)).
    base_colour_views: std::collections::HashMap<String, Arc<wgpu::TextureView>>,
    /// Material bind groups by the sources and strengths they were built from
    /// ([`load_material`](Self::load_material)). An entry nothing else holds is dropped when the next
    /// one is made, so a material whose strengths are animated costs the values it is drawn with,
    /// not every value it ever took.
    material_cache: std::collections::HashMap<String, Arc<wgpu::BindGroup>>,
    /// Imported glTF scenes by the path asked for ([`gltf_scene`](Self::gltf_scene)).
    gltf_scenes: std::collections::HashMap<String, Arc<loaders::GltfSceneAsset>>,
    /// Every texture glTF files have brought, by what it is: a file embedding an image an earlier
    /// file did shares that texture ([`gltf_texture_count`](Self::gltf_texture_count)).
    gltf_images: std::collections::HashMap<loaders::GltfImageKey, loaders::GpuImage>,
    /// Lazily created magenta octahedron used while async loads are in flight.
    placeholder_mesh: Option<Mesh>,
    /// Lazily created shared default maps for the textured-PBR material bind group.
    material_defaults: Option<MaterialDefaults>,

    /// Where an asset was loaded from → its UUID.
    pub path_to_uuid: std::collections::HashMap<String, Uuid>,
    /// The reverse. Both are kept because a scene file stores UUIDs and a loader needs paths.
    pub uuid_to_path: std::collections::HashMap<Uuid, String>,
    /// Assets whose bytes are baked into the binary (e.g. via `include_bytes!`).
    pub embedded_assets: std::collections::HashMap<String, std::borrow::Cow<'static, [u8]>>,
}

impl Default for AssetManager {
    fn default() -> Self {
        Self::new()
    }
}

impl AssetManager {
    /// An empty manager. **Touches no filesystem.**
    ///
    /// This used to end with `scan_assets_directory(Path::new("assets"))`, which walked a
    /// CWD-relative directory and *wrote* a `.meta` sidecar next to every asset that lacked one.
    /// There are 43 call sites — every demo binary, every render test, the studio, the renderer's
    /// own constructor — so constructing a manager for any reason stamped files into whatever
    /// asset tree happened to sit beside the working directory.
    ///
    /// What that bought: nothing anything reads. The UUID maps it filled are consumed by exactly
    /// one function, [`Self::resolve_path_from_meta_source`], and only on its UUID branch — which
    /// requires a scene, material or prefab to *store* a UUID. None does; `.meta` files are the
    /// only place a UUID appears in this tree. The path branch normalises its argument and never
    /// looks at the maps.
    ///
    /// Registration is now something a caller asks for: [`Self::scan_assets_directory`] to read
    /// identities that already exist, [`Self::import_assets_directory`] to mint the missing ones.
    pub fn new() -> Self {
        Self {
            mesh_cache: std::collections::HashMap::new(),
            receiver_failures: std::collections::HashSet::new(),
            data_meshes: std::collections::HashMap::new(),
            texture_cache: std::collections::HashMap::new(),
            data_textures: std::collections::HashMap::new(),
            picture_mips: None,
            view_cache: std::collections::HashMap::new(),
            base_colour_views: std::collections::HashMap::new(),
            material_cache: std::collections::HashMap::new(),
            gltf_scenes: std::collections::HashMap::new(),
            gltf_images: std::collections::HashMap::new(),
            placeholder_mesh: None,
            material_defaults: None,
            path_to_uuid: std::collections::HashMap::new(),
            uuid_to_path: std::collections::HashMap::new(),
            embedded_assets: std::collections::HashMap::new(),
        }
    }

    /// Removes released GPU resources (meshes/textures) from the cache.
    /// Only assets whose reference count has fallen to 1 — i.e. unused in the ECS and known only
    /// to the AssetManager — are dropped.
    pub fn garbage_collect(&mut self) -> usize {
        let mut freed = 0;

        // A file's meshes share their buffers: they are unused when nothing but this cache holds them,
        // and it holds them once for each.
        let mut held = std::collections::HashMap::<_, usize>::new();
        for mesh in self.mesh_cache.values() {
            let lods = mesh.lod_vbufs.iter();
            let of_it = 1 + lods.filter(|lod| Arc::ptr_eq(lod, &mesh.vbuf)).count();
            *held.entry(Arc::as_ptr(&mesh.vbuf)).or_default() += of_it;
        }
        let initial_meshes = self.mesh_cache.len();
        self.mesh_cache.retain(|key, mesh| {
            if key.starts_with("primitive/") {
                return true;
            }
            Arc::strong_count(&mesh.vbuf) > held[&Arc::as_ptr(&mesh.vbuf)]
        });
        freed += initial_meshes - self.mesh_cache.len();

        // An upload of mesh data nobody draws any more: the entry's own `Mesh` is the last handle.
        let initial_data = self.data_meshes.len();
        self.data_meshes
            .retain(|_, (_, mesh)| std::sync::Arc::strong_count(&mesh.vbuf) > 1);
        freed += initial_data - self.data_meshes.len();

        let initial_textures = self.texture_cache.len();
        self.texture_cache.retain(|key, tex| {
            if key.starts_with("primitive/") {
                return true;
            }
            std::sync::Arc::strong_count(tex) > 1
        });
        freed += initial_textures - self.texture_cache.len();

        freed
    }

    // ── Textured-PBR material bind groups ─────────────────────────────────

    /// Lazily create (once) the shared default maps + neutral params buffer used
    /// to fill the auxiliary slots of a material bind group when a map is absent.
    pub(crate) fn ensure_material_defaults(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.material_defaults.is_some() {
            return;
        }
        self.material_defaults = Some(MaterialDefaults::new(device, queue));
    }

    /// Has the textures loaded from here on held by the levels that are seen, where they are compressed. Whether
    /// they are.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn hold_texture_levels(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        levels: Option<crate::texture_levels::TextureLevels>,
    ) -> bool {
        self.ensure_material_defaults(device, queue);
        let defaults = self.material_defaults.as_mut();
        match defaults.and_then(|d| d.packer.compressor.as_mut()) {
            Some(compressor) => {
                compressor.levels = levels;
                true
            }
            None => false,
        }
    }

    /// Assemble a full textured-PBR material bind group from explicit
    /// texture views + a params buffer: `orm_view` is occlusion, roughness and metalness in one
    /// (`crate::material_pack`), `surface_view` the surface's own textures, an array.  Every material bind group MUST be built
    /// through here (or [`assemble_single_texture_bind_group`](Self::assemble_single_texture_bind_group))
    /// so it stays layout-compatible with `texture_bind_group_layout`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn assemble_material_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        base_view: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
        normal_view: &wgpu::TextureView,
        orm_view: &wgpu::TextureView,
        emissive_view: &wgpu::TextureView,
        surface_view: &wgpu::TextureView,
        lightmap_view: &wgpu::TextureView,
        params_buffer: &wgpu::Buffer,
        pool_view: &wgpu::TextureView,
        label: &str,
    ) -> Arc<wgpu::BindGroup> {
        Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(base_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(normal_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(orm_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(emissive_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(surface_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: params_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(lightmap_view),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(pool_view),
                },
            ],
        }))
    }

    /// Starts a [`MaterialBuilder`].
    ///
    /// This is the public door to the PBR bind group. Set only what you have; **every**
    /// slot left alone takes a neutral default, base colour and sampler included, so
    /// `AssetManager::material().normal(&view).build(..)` is a complete material. See
    /// [`MaterialBuilder`] for what "neutral" means for each and for why this exists.
    #[must_use]
    pub fn material<'a>() -> MaterialBuilder<'a> {
        MaterialBuilder {
            base: None,
            lightmap: None,
            sampler: None,
            normal: None,
            metallic_roughness: None,
            emissive: None,
            occlusion: None,
            height: None,
            surface: None,
            params: None,
            label: None,
        }
    }

    /// Borrow the shared material defaults (only `Some` after
    /// [`ensure_material_defaults`](Self::ensure_material_defaults) has run).
    pub(crate) fn material_defaults(&self) -> Option<&MaterialDefaults> {
        self.material_defaults.as_ref()
    }

    /// Build a material bind group for a single base-colour texture, filling the
    /// normal/MR/emissive/AO/params slots with the shared neutral defaults.
    pub(crate) fn assemble_single_texture_bind_group(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        base_view: &wgpu::TextureView,
        base_sampler: &wgpu::Sampler,
        label: &str,
    ) -> Arc<wgpu::BindGroup> {
        self.ensure_material_defaults(device, queue);
        let d = self
            .material_defaults
            .as_ref()
            .expect("material defaults ensured above");
        let bind_group = Self::assemble_material_bind_group(
            device,
            layout,
            base_view,
            base_sampler,
            &d.flat_normal_view,
            &d.white_view,
            &d.white_view,
            &d.pool_placeholder_view,
            &d.white_view,
            &d.params_buffer,
            &d.pool_placeholder_view,
            label,
        );
        #[cfg(not(target_arch = "wasm32"))]
        d.packer
            .bound(device, &bind_group, || crate::texture_levels::Parts {
                layout: layout.clone(),
                base: base_view.clone(),
                sampler: base_sampler.clone(),
                normal: d.flat_normal_view.clone(),
                orm: d.white_view.clone(),
                emissive: d.white_view.clone(),
                surface: d.pool_placeholder_view.clone(),
                lightmap: d.white_view.clone(),
                params: d.params_buffer.clone(),
                pool: d.pool_placeholder_view.clone(),
            });
        bind_group
    }

    // ── Path / UUID helpers ───────────────────────────────────────────────

    /// Normalise a file-system path to forward-slash form for use as a map key.
    ///
    /// Uses [`Path`] to avoid platform-specific separator assumptions.
    ///
    /// # Absolute paths
    ///
    /// `Path::components` yields the root as its own component whose text is already `"/"`, so
    /// joining every component with `"/"` used to produce `//tmp/assets/thing.png` — a doubled
    /// leading separator. Lookups still matched (both sides go through this function), which is why
    /// it survived: the damage was to the value handed *out* by
    /// [`get_path`](Self::get_path) — a path that Linux tolerates and Windows reads as the start of
    /// a UNC name, and that shows a doubled slash wherever it is printed. Found 2026-08-17 by a
    /// facade test that registered an asset under `std::env::temp_dir()`, which is the ordinary way
    /// to reach an absolute asset path (an editor opening a project outside the working directory
    /// is the other).
    pub fn normalize_path(path: &str) -> String {
        use std::path::Component;
        let mut out = String::new();
        for component in Path::new(path).components() {
            match component {
                // A leading `./` is dropped. `Path::components` keeps it (it removes only
                // *interior* `.`), so `./demo/x.png` and `demo/x.png` used to be two different
                // registry keys for one file — one identity per way of spelling the path, which is
                // the mismatch this registry exists to prevent.
                Component::CurDir => continue,
                // A Windows prefix (`C:`, `\\?\C:`) carries no separator of its own; the
                // `RootDir` component that follows it is what does.
                Component::Prefix(prefix) => {
                    out.push_str(&prefix.as_os_str().to_string_lossy().replace('\\', "/"));
                }
                // Exactly one separator, however many the platform spells it with.
                Component::RootDir => {
                    if !out.ends_with('/') {
                        out.push('/');
                    }
                }
                other => {
                    let text = other.as_os_str().to_string_lossy().replace('\\', "/");
                    if !out.is_empty() && !out.ends_with('/') {
                        out.push('/');
                    }
                    out.push_str(&text);
                }
            }
        }
        out
    }

    /// Return the UUID registered for `path`, if any.
    pub fn get_uuid(&self, path: &str) -> Option<Uuid> {
        self.path_to_uuid.get(&Self::normalize_path(path)).copied()
    }

    /// Return the filesystem path registered for `uuid`, if any.
    pub fn get_path(&self, uuid: &Uuid) -> Option<String> {
        self.uuid_to_path.get(uuid).cloned()
    }

    /// Resolve a load source to a filesystem path.
    ///
    /// If `source` parses as a UUID, the registered path is returned.
    /// Otherwise `source` is normalised and returned as-is.
    pub fn resolve_path_from_meta_source(&self, source: &str) -> Result<String, AssetError> {
        if let Ok(id) = Uuid::parse_str(source) {
            self.get_path(&id).ok_or_else(|| AssetError::MissingUuid {
                source: source.to_string(),
            })
        } else {
            Ok(Self::normalize_path(source))
        }
    }

    /// Keeps the cached uploads of the `MeshData` allocations in `live` and drops the rest — what
    /// the loader calls each pass with the keys of every `MeshData` an entity still carries, since
    /// the game path never runs [`garbage_collect`](Self::garbage_collect).
    ///
    /// Liveness is the game world's answer, not a reference count. The upload's buffers are also
    /// held by whatever drew it last — the render world's copy of the entity until its next
    /// extract, the batcher's cache, a frame in flight on a render thread — so "the cache holds
    /// the only handle" was never true of anything that had been drawn, and data rebuilt every
    /// frame (a cloth, a vision cone) kept one upload per frame for good. Dropping the cache's
    /// entry leaves those other holders theirs: the buffers go when the last of them lets go.
    ///
    /// `live` is sorted (`sort_unstable` + `dedup`): a few thousand keys a frame, which a SipHash set
    /// took a twentieth of a phone's main thread to build (Aevum's trees, 2026-12-01).
    pub fn retain_data_meshes(&mut self, live: &[usize]) {
        debug_assert!(
            live.windows(2).all(|w| w[0] < w[1]),
            "`live` must be sorted and deduplicated"
        );
        self.data_meshes
            .retain(|key, _| live.binary_search(key).is_ok());
    }

    /// How many textures the glTF files loaded so far are drawn with: an image several files embed
    /// counts once.
    #[must_use]
    pub fn gltf_texture_count(&self) -> usize {
        self.gltf_images.len()
    }

    /// How many `MeshData` uploads the cache holds.
    #[must_use]
    pub fn data_mesh_count(&self) -> usize {
        self.data_meshes.len()
    }

    /// `data` on the GPU — uploaded the first time, shared by every clone after (see
    /// [`MeshData`](crate::components::MeshData)). `None` for empty data.
    pub fn mesh_from_data(
        &mut self,
        device: &wgpu::Device,
        data: &crate::components::MeshData,
    ) -> Option<Mesh> {
        if data.is_empty() {
            return None;
        }
        if let Some((held, mesh)) = self.data_meshes.get(&data.key()) {
            if held.same_allocation(data) {
                return Some(mesh.clone());
            }
        }
        let source = format!("mesh_data_{}", data.vertex_count());
        let mesh = data
            .take_prepared()
            .unwrap_or_else(|| PreparedMesh::of(data))
            .upload(device, Vec3::ZERO, source);
        self.data_meshes
            .insert(data.key(), (data.clone(), mesh.clone()));
        Some(mesh)
    }

    /// Every key [`primitive_mesh`](Self::primitive_mesh) builds — the one list, so a host that
    /// has to tell a generated mesh from a file (the studio's missing-asset check) cannot drift
    /// from the loader.
    ///
    /// Sizes, so that a `Transform::scale` reads as half-extents and radii the way a collider's
    /// arguments do: `standard_cube` and `inverted_cube` span ±1, `sphere` has radius 1,
    /// `cylinder` and `cone` radius 1 and half-height 1 about +Y (centred, the cone's apex up),
    /// `plane` is 200 × 200 in XZ, `sprite_quad` 1 × 1.
    pub const PRIMITIVE_MESH_KEYS: [&'static str; 7] = [
        "standard_cube",
        "inverted_cube",
        "plane",
        "sphere",
        "sprite_quad",
        "cylinder",
        "cone",
    ];

    /// The built-in primitive a [`MeshSource`](gizmo_core::component::MeshSource) key names —
    /// one of [`PRIMITIVE_MESH_KEYS`](Self::PRIMITIVE_MESH_KEYS) — uploaded **once** and shared,
    /// or `None` for any other key.
    ///
    /// Before this the loader built a fresh mesh for every entity that asked: a hundred
    /// `MeshSource("sphere")` entities were a hundred identical vertex buffers. The cache key is
    /// `primitive/<key>`, the prefix [`garbage_collect`](Self::garbage_collect) already kept alive
    /// — it had been written for a primitive cache that nothing filled.
    pub fn primitive_mesh(&mut self, device: &wgpu::Device, key: &str) -> Option<Mesh> {
        let shape = PrimitiveShape::parse(key)?;
        let cache_key = format!("primitive/{key}");
        Some(
            self.mesh_cache
                .entry(cache_key)
                .or_insert_with(|| shape.build(device))
                .clone(),
        )
    }

    /// The mesh a `MeshSource` key names, built or read now: a primitive (bare or with its
    /// parameters), a glTF sub-mesh (importing the file if it has not been), an OBJ file. What the
    /// asset loader gives an entity that names one, and what a description that names meshes (a
    /// `LodGroupDesc`) is built back from. A key that will not load is a placeholder mesh and a
    /// warning, never a panic.
    pub fn mesh_from_source(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        key: &str,
    ) -> Mesh {
        if let Some(primitive) = self.primitive_mesh(device, key) {
            primitive
        } else if key.starts_with("gltf_mesh_") {
            if let Some(cached) = self.get_cached_mesh(key) {
                cached
            } else {
                // The one parse of this key shape in the workspace, shared with the scene
                // format's identity repair — see `MeshSource::split_gltf_key`. Two copies of
                // it is how the loader and the saver come to disagree about where the file
                // name ends, which for a node called `wheel_front_left` is not hypothetical.
                let file_path =
                    gizmo_core::component::MeshSource::split_gltf_key(key).map(|(path, _)| path);

                if let Some(path) = file_path {
                    let white = self.create_white_texture(device, queue, layout);
                    if let Err(e) = self.load_gltf_scene(device, queue, layout, white, path) {
                        // Previously swallowed with `let _`: on failure the mesh
                        // silently became a placeholder with no explanation.
                        tracing::warn!(
                            path,
                            mesh_source = %key,
                            error = %e,
                            "[AssetLoading] glTF scene load failed; using placeholder mesh"
                        );
                    }
                    if let Some(cached) = self.get_cached_mesh(key) {
                        cached
                    } else {
                        self.loading_placeholder_mesh(device)
                    }
                } else {
                    self.loading_placeholder_mesh(device)
                }
            }
        } else if key.starts_with("obj:") {
            let path = key.trim_start_matches("obj:");
            self.load_obj(device, path)
        } else {
            self.load_obj(device, key)
        }
    }

    /// Whether a mesh's [`source`](crate::components::Mesh::source) names geometry the engine can
    /// build again from the key alone: a primitive with its parameters (`sphere_0.5_16_16`, what
    /// `create_sphere(0.5, 16, 16)` names its mesh), a mesh inside a glTF file, or an OBJ file. Such
    /// a mesh can be saved as its `MeshSource`; one made from points in code cannot.
    #[must_use]
    pub fn rebuilds_mesh(key: &str) -> bool {
        PrimitiveShape::parse(key).is_some()
            || key.starts_with(gizmo_core::component::MeshSource::GLTF_PREFIX)
            || key.starts_with("obj:")
    }

    /// Whether a mesh key names a primitive the engine generates rather than a file: one of
    /// [`PRIMITIVE_MESH_KEYS`](Self::PRIMITIVE_MESH_KEYS), or a primitive with its parameters.
    #[must_use]
    pub fn is_primitive_mesh_key(key: &str) -> bool {
        PrimitiveShape::parse(key).is_some()
    }

    /// The triangle list a `MeshSource` key names, read on the CPU with no GPU: a primitive's, a glTF
    /// sub-mesh's (the file read again, the same code the import uploads through), an OBJ file's.
    /// `None` for a key that names nothing that loads.
    pub fn source_vertices(&self, key: &str) -> Option<Vec<Vertex>> {
        if let Some(shape) = PrimitiveShape::parse(key) {
            return Some(shape.data());
        }
        if key.starts_with("gltf_mesh_") {
            let (file, _) = gizmo_core::component::MeshSource::split_gltf_key(key)?;
            let path = self.resolve_path_from_meta_source(file).ok()?;
            let (document, buffers, _) = match self.embedded_assets.get(&path) {
                Some(data) => loaders::gltf_compat::import_slice(data.as_ref()).ok()?,
                None => loaders::gltf_compat::import(&path).ok()?,
            };
            // The import's own walk (`load_gltf_from_import`, `parse_gltf_node`): each node once,
            // depth first in scene order. Two nodes of one name share a key, and the import's cache
            // keeps the later: so does this.
            fn walk<'a>(
                node: gltf::Node<'a>,
                key: &str,
                file: &str,
                seen: &mut std::collections::HashSet<usize>,
                found: &mut Option<gltf::Primitive<'a>>,
            ) {
                if let Some(mesh) = node.mesh() {
                    for (i, primitive) in mesh.primitives().enumerate() {
                        let name = format!(
                            "gltf_mesh_{file}_{}_p{i}",
                            node.name().unwrap_or("<unnamed>")
                        );
                        if name == key && primitive.mode() == gltf::mesh::Mode::Triangles {
                            *found = Some(primitive);
                        }
                    }
                }
                let children: Vec<_> = node.children().filter(|c| seen.insert(c.index())).collect();
                for child in children {
                    walk(child, key, file, seen, found);
                }
            }
            let mut seen = std::collections::HashSet::new();
            let mut found = None;
            for scene in document.scenes() {
                for node in scene.nodes() {
                    if seen.insert(node.index()) {
                        walk(node, key, file, &mut seen, &mut found);
                    }
                }
            }
            if let Some(primitive) = found {
                return loaders::gltf_primitive_vertices(&primitive, &buffers);
            }
            return None;
        }
        let path = self.resolve_path_from_meta_source(key).ok()?;
        decode_obj_vertices_for_async(&path).ok().map(|(v, _)| v)
    }

    /// The mesh `key` names with a second UV set laid out for a `width × height` lightmap
    /// ([`crate::lightmap_uv::unwrap`] at the smaller side) on the mesh stretched by `scale` — what
    /// an entity with a [`LightmapReceiver`](crate::components::LightmapReceiver) draws when its file
    /// brings none, so the lightmap baked for it has somewhere to be read. One upload per key,
    /// resolution and scale ([`receiver_key`](Self::receiver_key), the mesh's `source`); a source that
    /// already has a second UV set is returned as it is. `None`, warned about once, for a key that
    /// does not load or a layout that does not fit.
    pub fn receiver_mesh(
        &mut self,
        device: &wgpu::Device,
        key: &str,
        width: u32,
        height: u32,
        scale: [f32; 3],
    ) -> Option<Mesh> {
        let resolution = width.min(height);
        let cache_key = Self::receiver_key(key, resolution, scale);
        if let Some(mesh) = self.mesh_cache.get(&cache_key) {
            return Some(mesh.clone());
        }
        if self.receiver_failures.contains(&cache_key) {
            return None;
        }
        let laid_out = Self::receiver_vertices(self.source_vertices(key), resolution, scale);
        match laid_out {
            Ok(vertices) => {
                let mesh = Mesh::new_indexed(device, &vertices, Vec3::ZERO, cache_key.clone());
                self.mesh_cache.insert(cache_key, mesh.clone());
                Some(mesh)
            }
            Err(reason) => {
                tracing::warn!(mesh_source = key, %reason, "[Lightmap] a receiver's mesh could not be given a second UV set; it is drawn without its lightmap");
                self.receiver_failures.insert(cache_key);
                None
            }
        }
    }

    /// The name a receiver's laid-out mesh is cached and drawn under (its `Mesh::source`): the
    /// source, the resolution, and the scale it was laid out at, rounded to a thousandth — so a
    /// receiver whose scale changed is seen to need another.
    #[must_use]
    pub fn receiver_key(key: &str, resolution: u32, scale: [f32; 3]) -> String {
        let s = Self::layout_scale(scale);
        if s == [1.0; 3] {
            format!("{key}#lightmap_uv:{resolution}")
        } else {
            format!(
                "{key}#lightmap_uv:{resolution}@{:.3}x{:.3}x{:.3}",
                s[0], s[1], s[2]
            )
        }
    }

    /// A scale fit to lay out at: its size on each axis, rounded to a thousandth; a flattened axis
    /// (0, or not a number) is left unstretched.
    fn layout_scale(scale: [f32; 3]) -> [f32; 3] {
        scale.map(|s| {
            let s = (s.abs() * 1000.0).round() / 1000.0;
            if s.is_finite() && s > 0.0 {
                s
            } else {
                1.0
            }
        })
    }

    /// A receiver's vertices: the source's own second UV set if it has one, else one laid out at
    /// `resolution` on the mesh stretched by `scale` (the vertices themselves are not moved). The
    /// one rule [`Self::receiver_mesh`] uploads by and a bake reads by, so the UVs drawn and the UVs
    /// baked are the same.
    pub fn receiver_vertices(
        vertices: Option<Vec<Vertex>>,
        resolution: u32,
        scale: [f32; 3],
    ) -> Result<Vec<Vertex>, String> {
        let mut vertices = vertices.ok_or_else(|| "the mesh source does not load".to_string())?;
        if vertices.iter().any(|v| v.lightmap_uv != [0.0, 0.0]) {
            return Ok(vertices);
        }
        let s = Self::layout_scale(scale);
        let mut stretched = vertices.clone();
        for v in &mut stretched {
            v.position = [
                v.position[0] * s[0],
                v.position[1] * s[1],
                v.position[2] * s[2],
            ];
        }
        crate::lightmap_uv::unwrap(
            &mut stretched,
            &crate::lightmap_uv::UnwrapSettings::default().with_resolution(resolution),
        )
        .map_err(|e| e.to_string())?;
        for (v, laid) in vertices.iter_mut().zip(&stretched) {
            v.lightmap_uv = laid.lightmap_uv;
        }
        Ok(vertices)
    }

    /// Return a cached mesh by its source ID without triggering a load.
    pub fn get_cached_mesh(&self, source_id: &str) -> Option<Mesh> {
        self.mesh_cache.get(source_id).cloned()
    }

    /// Embed a raw asset byte slice under `path` so it can be loaded without
    /// a filesystem read.
    pub fn embed_asset(&mut self, path: &str, data: impl Into<std::borrow::Cow<'static, [u8]>>) {
        self.embedded_assets
            .insert(Self::normalize_path(path), data.into());
    }

    // ── Asset scanning ────────────────────────────────────────────────────

    /// Recursively register the assets under `dir` that **already** carry a `.meta` sidecar.
    ///
    /// Read-only: an asset with no sidecar is skipped, not stamped. Minting is
    /// [`Self::import_assets_directory`], which is a separate call because it is a separate
    /// decision — writing into someone's asset tree is an action a project-import flow takes
    /// deliberately, not a thing that happens because a directory got walked.
    ///
    /// One exception to "skipped", which writes nothing either: an asset with no sidecar whose
    /// bytes are those a sidecar left behind under another name recorded ([`ContentId`]) is the
    /// same asset renamed outside the editor, and is registered under that sidecar's identity —
    /// in memory; [`import_assets_directory`](Self::import_assets_directory) moves the sidecar.
    ///
    /// Safe to call repeatedly; entries are updated, not duplicated.
    pub fn scan_assets_directory(&mut self, dir: &Path) {
        self.register_assets(dir, false);
    }

    /// Like [`Self::scan_assets_directory`], but **writes**: any asset with no `.meta` sidecar
    /// gets one — the identity a sidecar left behind under its old name if its content says it is
    /// that asset, a fresh UUID otherwise — and every sidecar records its file's current content.
    ///
    /// What identity by sidecar can and cannot do: the sidecar travels with the filename, so a
    /// rename outside the editor leaves it behind. Recorded content is what lets this find it
    /// again — when the file was not changed in the same move, and when exactly one orphaned
    /// sidecar and one unclaimed file share that content. A sidecar written before 2026-11-26
    /// recorded none; an import records it. Inside the editor a move carries the sidecar
    /// ([`move_asset`](Self::move_asset)), and nothing has to be found.
    pub fn import_assets_directory(&mut self, dir: &Path) {
        self.register_assets(dir, true);
    }

    /// The shared walker. `mint` decides whether a missing sidecar is written or only looked for
    /// — the only difference between scanning and importing.
    fn register_assets(&mut self, dir: &Path, mint: bool) {
        let mut found = FoundAssets::default();
        collect_assets(dir, &mut found);

        let mut claimed = std::collections::HashSet::new();
        for (asset, meta) in &found.with_sidecar {
            let meta_path = sidecar_path(asset);
            let uuid = match meta {
                Ok(meta) => {
                    if mint {
                        let content = ContentId::of_file(asset);
                        if content.is_some() && meta.content != content {
                            write_asset_meta(
                                &meta_path,
                                &AssetMeta {
                                    uuid: meta.uuid,
                                    content,
                                },
                            );
                        }
                    }
                    meta.uuid
                }
                Err(e) if mint => {
                    tracing::error!(
                        "[AssetManager] WARN: corrupt .meta for '{}' ({e}). Regenerating UUID — \
                         existing scene references to this asset will break.",
                        asset.display()
                    );
                    let meta = AssetMeta {
                        uuid: Uuid::new_v4(),
                        content: ContentId::of_file(asset),
                    };
                    write_asset_meta(&meta_path, &meta);
                    meta.uuid
                }
                // Scanning: a corrupt sidecar is left alone, and the asset has no identity.
                Err(_) => continue,
            };
            claimed.insert(uuid);
            self.register(asset, uuid);
        }

        let adopted = self.adopt_orphans(&found, &claimed, mint);
        if !mint {
            return;
        }
        for asset in found.bare.iter().filter(|a| !adopted.contains(*a)) {
            let meta = AssetMeta {
                uuid: Uuid::new_v4(),
                content: ContentId::of_file(asset),
            };
            write_asset_meta(&sidecar_path(asset), &meta);
            self.register(asset, meta.uuid);
        }
    }

    /// Gives an asset with no sidecar the identity of the orphaned sidecar whose recorded content
    /// is its own — when that pairing is the only one either side has, and the identity is not
    /// already some other file's. Returns the assets it gave one.
    fn adopt_orphans(
        &mut self,
        found: &FoundAssets,
        claimed: &std::collections::HashSet<Uuid>,
        mint: bool,
    ) -> std::collections::HashSet<PathBuf> {
        use std::collections::HashMap;
        let mut adopted = std::collections::HashSet::new();
        let mut orphans: HashMap<ContentId, Vec<&(PathBuf, AssetMeta)>> = HashMap::new();
        for orphan in &found.orphans {
            if let Some(content) = orphan.1.content {
                if !claimed.contains(&orphan.1.uuid) {
                    orphans.entry(content).or_default().push(orphan);
                }
            }
        }
        if orphans.is_empty() {
            return adopted;
        }
        // Only a file whose length some orphan recorded is read.
        let lengths: std::collections::HashSet<u64> = orphans.keys().map(|c| c.len).collect();
        let mut bare: HashMap<ContentId, Vec<&PathBuf>> = HashMap::new();
        for asset in &found.bare {
            let len = std::fs::metadata(asset).map(|m| m.len()).ok();
            if len.is_some_and(|l| lengths.contains(&l)) {
                if let Some(content) = ContentId::of_file(asset) {
                    bare.entry(content).or_default().push(asset);
                }
            }
        }
        for (content, assets) in bare {
            let (Some(candidates), [asset]) = (orphans.get(&content), assets.as_slice()) else {
                continue;
            };
            let [(orphan_path, meta)] = candidates.as_slice() else {
                continue;
            };
            if mint {
                let to = sidecar_path(asset);
                if let Err(e) = std::fs::rename(orphan_path, &to) {
                    tracing::error!(
                        "[AssetManager] could not move {} to {}: {e}",
                        orphan_path.display(),
                        to.display()
                    );
                    continue;
                }
            }
            tracing::info!(
                uuid = %meta.uuid,
                sidecar = %orphan_path.display(),
                asset = %asset.display(),
                "[AssetManager] an asset renamed without its sidecar keeps its identity"
            );
            self.register(asset, meta.uuid);
            adopted.insert((*asset).clone());
        }
        adopted
    }

    /// Records `uuid` as the asset at `path`, forgetting the path it had before, if any.
    pub(crate) fn register(&mut self, path: &Path, uuid: Uuid) {
        let normalized = Self::normalize_path(&path.to_string_lossy());
        if let Some(old) = self.uuid_to_path.insert(uuid, normalized.clone()) {
            if old != normalized && self.path_to_uuid.get(&old) == Some(&uuid) {
                self.path_to_uuid.remove(&old);
            }
        }
        self.path_to_uuid.insert(normalized, uuid);
    }

    // ── Placeholder mesh ──────────────────────────────────────────────────

    /// Return (creating if needed) a small magenta octahedron used as a
    /// stand-in while an async asset load is in flight.
    pub fn loading_placeholder_mesh(&mut self, device: &wgpu::Device) -> Mesh {
        if let Some(ref m) = self.placeholder_mesh {
            return m.clone();
        }
        let m = Self::create_loading_placeholder(device);
        self.placeholder_mesh = Some(m.clone());
        m
    }

    fn create_loading_placeholder(device: &wgpu::Device) -> Mesh {
        // Octahedron — recognisable from any angle, low vertex count.
        const POSITIONS: [[f32; 3]; 6] = [
            [1.0, 0.0, 0.0],  // +X
            [-1.0, 0.0, 0.0], // -X
            [0.0, 1.0, 0.0],  // +Y
            [0.0, -1.0, 0.0], // -Y
            [0.0, 0.0, 1.0],  // +Z
            [0.0, 0.0, -1.0], // -Z
        ];
        const TRIANGLES: [[usize; 3]; 8] = [
            [0, 2, 4],
            [2, 1, 4],
            [1, 3, 4],
            [3, 0, 4],
            [2, 0, 5],
            [1, 2, 5],
            [3, 1, 5],
            [0, 3, 5],
        ];
        const COLOR: [f32; 4] = [0.95, 0.45, 0.95, 1.0]; // magenta

        let mut vertices = Vec::with_capacity(TRIANGLES.len() * 3);

        for tri in &TRIANGLES {
            for &i in tri {
                let pos = POSITIONS[i];
                let n = Vec3::new(pos[0], pos[1], pos[2]).normalize();
                vertices.push(Vertex {
                    position: pos,
                    normal: [n.x, n.y, n.z],
                    tex_coords: [0.0, 0.0],
                    color: COLOR,
                    joint_indices: [0; 4],
                    joint_weights: [0.0; 4],
                    ..Default::default()
                });
            }
        }

        Mesh::new_indexed(
            device,
            &vertices,
            Vec3::ZERO,
            "__async_loading__".to_string(),
        )
    }
}

/// What a walk of an asset tree found.
#[derive(Default)]
struct FoundAssets {
    /// Assets with a sidecar, and what reading it gave.
    with_sidecar: Vec<(PathBuf, Result<AssetMeta, String>)>,
    /// Assets with none.
    bare: Vec<PathBuf>,
    /// Sidecars whose asset is not there, with what they hold.
    orphans: Vec<(PathBuf, AssetMeta)>,
}

/// Whether `path` names a file the registry gives an identity to.
pub(crate) fn is_registered_asset(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        matches!(
            ext.to_string_lossy().to_lowercase().as_str(),
            "obj"
                | "gltf"
                | "glb"
                | "png"
                | "jpg"
                | "jpeg"
                | "hdr"
                | "wav"
                | "mp3"
                | "ogg"
                | "ttf"
                | "otf"
                | "ron"
        )
    })
}

/// The sidecar beside `asset`: `<file>.meta`.
pub(crate) fn sidecar_path(asset: &Path) -> PathBuf {
    PathBuf::from(format!("{}.meta", asset.display()))
}

fn collect_assets(dir: &Path, found: &mut FoundAssets) {
    if !dir.is_dir() {
        return;
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            tracing::error!(
                "[AssetManager] Cannot read directory {}: {e}",
                dir.display()
            );
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_assets(&path, found);
        } else if is_registered_asset(&path) {
            let meta_path = sidecar_path(&path);
            if meta_path.exists() {
                let meta = std::fs::read_to_string(&meta_path)
                    .map_err(|e| e.to_string())
                    .and_then(|s| ron::from_str::<AssetMeta>(&s).map_err(|e| e.to_string()));
                found.with_sidecar.push((path, meta));
            } else {
                found.bare.push(path);
            }
        } else if path.extension().is_some_and(|x| x == "meta") {
            let asset = path.with_extension("");
            if is_registered_asset(&asset) && !asset.exists() {
                if let Some(meta) = std::fs::read_to_string(&path)
                    .ok()
                    .and_then(|s| ron::from_str::<AssetMeta>(&s).ok())
                {
                    found.orphans.push((path, meta));
                }
            }
        }
    }
}

/// Writes a sidecar, reporting (not returning) a failure: an identity that could not be written is
/// still the asset's for this session.
pub(crate) fn write_asset_meta(meta_path: &Path, meta: &AssetMeta) {
    match ron::ser::to_string_pretty(meta, ron::ser::PrettyConfig::default()) {
        Ok(text) => {
            if let Err(e) = std::fs::write(meta_path, text) {
                tracing::error!(
                    "[AssetManager] WARN: could not write {}: {e}",
                    meta_path.display()
                );
            }
        }
        Err(e) => tracing::error!("[AssetManager] WARN: RON serialisation failed: {e}"),
    }
}

/// Reads an asset's `.meta` sidecar, or `None` when it has none.
///
/// The read-only half of `read_meta_or_mint`, and the distinction is the point: this never mints
/// an identity. The editor's asset detail pane calls it, and a pane that created a UUID because you
/// clicked a file would stamp identities onto assets you merely looked at.
///
/// A free function rather than a method, because a reader needs no `AssetManager` — and because the
/// editor must not gain a `ron` dependency to parse this itself. `gizmo_scene::SceneData::from_ron_str`
/// exists for exactly that reason: parsing belongs to the crate that already owns the parser.
pub fn read_asset_meta(asset_path: &Path) -> Option<AssetMeta> {
    let meta_path = PathBuf::from(format!("{}.meta", asset_path.display()));
    let text = std::fs::read_to_string(&meta_path).ok()?;
    match ron::from_str::<AssetMeta>(&text) {
        Ok(meta) => Some(meta),
        Err(e) => {
            // Reported, and deliberately NOT repaired: `import_assets_directory` answers a corrupt
            // sidecar by minting a fresh UUID, which silently breaks every reference to the old
            // one. Doing that from a mouse click would be worse still.
            tracing::warn!(path = %meta_path.display(), error = %e, "[AssetManager] bozuk .meta sidecar");
            None
        }
    }
}

#[cfg(test)]
mod asset_meta_tests {
    use super::{read_asset_meta, AssetMeta};

    fn temp(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "gizmo_meta_{tag}_{}",
            N.fetch_add(1, Ordering::Relaxed)
        ))
    }

    /// Reads the sidecar beside a file, in the shape the 22 committed ones use.
    #[test]
    fn a_sidecar_next_to_the_asset_is_read() {
        let asset = temp("read");
        std::fs::write(&asset, b"not really an image").unwrap();
        let meta_path = format!("{}.meta", asset.display());
        std::fs::write(
            &meta_path,
            "(\n    uuid: \"ed91a228-ef2a-49ab-a525-1eb3ed0660c0\",\n)",
        )
        .unwrap();

        let meta = read_asset_meta(&asset).expect("sidecar should be read");
        assert_eq!(
            meta.uuid.to_string(),
            "ed91a228-ef2a-49ab-a525-1eb3ed0660c0"
        );

        let _ = std::fs::remove_file(&asset);
        let _ = std::fs::remove_file(&meta_path);
    }

    /// No sidecar is `None`, and — the part that matters — reading does not CREATE one.
    ///
    /// `import_assets_directory` mints a UUID when the sidecar is missing. This function must not: the
    /// editor calls it when you click a thumbnail, and minting identity from a mouse click would
    /// stamp UUIDs onto files the user merely looked at.
    #[test]
    fn reading_never_creates_a_sidecar() {
        let asset = temp("nocreate");
        std::fs::write(&asset, b"x").unwrap();
        let meta_path = std::path::PathBuf::from(format!("{}.meta", asset.display()));

        assert!(read_asset_meta(&asset).is_none());
        assert!(
            !meta_path.exists(),
            "the reader wrote a sidecar — it must never mint identity"
        );

        let _ = std::fs::remove_file(&asset);
    }

    /// A corrupt sidecar reads as absent rather than as a fresh identity.
    #[test]
    fn a_corrupt_sidecar_is_not_silently_reminted() {
        let asset = temp("corrupt");
        std::fs::write(&asset, b"x").unwrap();
        let meta_path = format!("{}.meta", asset.display());
        std::fs::write(&meta_path, "this is not ron at all").unwrap();

        assert!(read_asset_meta(&asset).is_none());
        // And the corrupt file is left exactly as it was, for a human to look at.
        assert_eq!(
            std::fs::read_to_string(&meta_path).unwrap(),
            "this is not ron at all"
        );

        let _ = std::fs::remove_file(&asset);
        let _ = std::fs::remove_file(&meta_path);
    }

    /// The shape the sidecars on disk actually have round-trips.
    #[test]
    fn the_committed_sidecar_shape_round_trips() {
        let meta = AssetMeta::new(uuid::Uuid::new_v4());
        let text = ron::ser::to_string(&meta).unwrap();
        let back: AssetMeta = ron::from_str(&text).unwrap();
        assert_eq!(back.uuid, meta.uuid);
    }
}

/// Constructing a manager, and scanning with one, must not write to the asset tree.
///
/// # What these pin
///
/// `AssetManager::new()` used to walk a CWD-relative `assets/` and stamp a `.meta` sidecar next to
/// every asset that lacked one — from 43 call sites, including every render test and every demo
/// binary. The first test here fails the moment that scan comes back; the second and third pin the
/// split that replaced it, so "scan" cannot quietly regain the ability to write.
#[cfg(test)]
mod scan_does_not_write_tests {
    use super::AssetManager;
    use std::path::{Path, PathBuf};

    /// A directory holding one asset file with no sidecar.
    ///
    /// Named by `tag` alone — no counter. A shared counter made the directory name depend on which
    /// test the harness scheduled first, so a run could land on a name a *previous* run had left
    /// behind, inherit its minted sidecars, and fail with a count that had nothing to do with the
    /// code. Tags are unique per test, and the tree is wiped before it is built, so each test gets
    /// the same directory in the same state every time.
    fn tree(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gizmo_scan_{tag}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("nested")).unwrap();
        std::fs::write(dir.join("thing.png"), b"not really a png").unwrap();
        std::fs::write(dir.join("nested").join("deep.obj"), b"o cube").unwrap();
        dir
    }

    fn sidecars(dir: &Path) -> usize {
        let mut n = 0;
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                n += sidecars(&p);
            } else if p.extension().is_some_and(|x| x == "meta") {
                n += 1;
            }
        }
        n
    }

    /// The defect itself: the constructor's body must not reach the filesystem.
    ///
    /// # Why this reads source instead of behaviour
    ///
    /// The obvious runtime test — construct a manager, assert the maps are empty — **does not
    /// bite**, and I verified that by reintroducing the defect: the old code scanned
    /// `Path::new("assets")` relative to the process CWD, which under `cargo test` is
    /// `crates/gizmo-renderer/`, and that directory has no `assets/` subtree. The scan returns at
    /// its first `is_dir()` check, the maps stay empty, and the test passes with the bug present.
    /// Making it bite would need `set_current_dir`, which is process-global and would race every
    /// other test in this binary.
    ///
    /// So the instrument matches the invariant: *the constructor performs no I/O*. The body is
    /// extracted by brace matching rather than scanning the whole file, so nothing in this test
    /// module can satisfy the search — the failure mode of the first guard test I wrote in this
    /// codebase, which searched for a string that appeared in its own assertion.
    #[test]
    fn the_constructor_body_touches_no_filesystem() {
        let src = include_str!("mod.rs");
        let sig = "pub fn new() -> Self {";
        let start = src
            .find(sig)
            .expect("AssetManager::new not found — was it renamed?");

        // Brace-match from the opening `{` of the signature to its close.
        let open = start + sig.len() - 1;
        let mut depth = 0usize;
        let mut end = open;
        for (i, c) in src[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + i;
                        break;
                    }
                }
                _ => {}
            }
        }
        let body = &src[open..=end];
        assert!(
            body.len() > 20,
            "brace matching failed; the guard would be vacuous"
        );

        for needle in [
            "scan_assets_directory",
            "import_assets_directory",
            "walk_assets",
            "read_dir",
            "fs::",
            "Path::new",
        ] {
            assert!(
                !body.contains(needle),
                "`AssetManager::new` mentions `{needle}`. The constructor must not touch the \
                 filesystem: it has 43 call sites — every demo binary, every render test, the \
                 studio — and the version that scanned a CWD-relative `assets/` stamped `.meta` \
                 sidecars into whatever asset tree sat next to the working directory. Registration \
                 belongs to `scan_assets_directory` (read-only) or `import_assets_directory` \
                 (mints), called by whoever actually wants it."
            );
        }
    }

    /// A primitive key uploads once: the second request is the same vertex buffer, a different
    /// primitive is a different one, an unknown key is not a primitive, and collection keeps the
    /// cached one alive with no entity holding it.
    #[test]
    #[ignore = "requires a GPU adapter"]
    fn a_primitive_key_uploads_once_and_survives_collection() {
        let _gpu = crate::test_gpu::gpu_lock();
        pollster::block_on(async {
            let Some((device, _queue)) = crate::test_gpu::headless_device().await else {
                eprintln!("skipping: no usable GPU adapter");
                return;
            };
            let mut m = AssetManager::new();
            let a = m
                .primitive_mesh(&device, "sphere")
                .expect("sphere is a primitive");
            let b = m
                .primitive_mesh(&device, "sphere")
                .expect("sphere is a primitive");
            assert!(
                std::sync::Arc::ptr_eq(&a.vbuf, &b.vbuf),
                "two requests uploaded two spheres"
            );
            let cube = m
                .primitive_mesh(&device, "standard_cube")
                .expect("standard_cube is a primitive");
            assert!(
                !std::sync::Arc::ptr_eq(&a.vbuf, &cube.vbuf),
                "the cube came back as the sphere"
            );
            assert!(m.primitive_mesh(&device, "demo/assets/tree.obj").is_none());
            for key in AssetManager::PRIMITIVE_MESH_KEYS {
                assert!(
                    m.primitive_mesh(&device, key).is_some(),
                    "`{key}` is listed and not built"
                );
            }

            let first = std::sync::Arc::downgrade(&a.vbuf);
            drop((a, b, cube));
            m.garbage_collect();
            let again = m
                .primitive_mesh(&device, "sphere")
                .expect("sphere is a primitive");
            assert!(
                first
                    .upgrade()
                    .is_some_and(|f| std::sync::Arc::ptr_eq(&f, &again.vbuf)),
                "collection dropped the cached primitive, so the next entity uploads it again"
            );
        });
    }

    /// A key that is neither a primitive nor a readable file fails once: the second entity naming
    /// it gets the same empty mesh from the cache, not another disk read, log line and upload —
    /// and collection forgets it once nobody holds it, so a file that appears later still loads.
    #[test]
    #[ignore = "requires a GPU adapter"]
    fn a_missing_mesh_fails_once_not_per_entity() {
        let _gpu = crate::test_gpu::gpu_lock();
        pollster::block_on(async {
            let Some((device, _queue)) = crate::test_gpu::headless_device().await else {
                eprintln!("skipping: no usable GPU adapter");
                return;
            };
            let mut m = AssetManager::new();
            let a = m.load_obj(&device, "standard_sphere");
            let b = m.load_obj(&device, "standard_sphere");
            assert!(
                std::sync::Arc::ptr_eq(&a.vbuf, &b.vbuf),
                "the second request failed all over again"
            );
            assert!(m.mesh_cache.contains_key("standard_sphere"));
            drop((a, b));
            m.garbage_collect();
            assert!(
                !m.mesh_cache.contains_key("standard_sphere"),
                "the failure outlived every entity naming it"
            );
        });
    }

    /// Clones of one `MeshData` share one upload; a separate build is its own; collection drops
    /// an upload nobody draws.
    #[test]
    #[ignore = "requires a GPU adapter"]
    fn mesh_data_clones_share_one_upload() {
        let _gpu = crate::test_gpu::gpu_lock();
        pollster::block_on(async {
            let Some((device, _queue)) = crate::test_gpu::headless_device().await else {
                eprintln!("skipping: no usable GPU adapter");
                return;
            };
            let mut m = AssetManager::new();
            let data = crate::components::MeshData::cylinder(1.0, 2.0, 12);
            let a = m.mesh_from_data(&device, &data).unwrap();
            let b = m.mesh_from_data(&device, &data.clone()).unwrap();
            assert!(
                std::sync::Arc::ptr_eq(&a.vbuf, &b.vbuf),
                "a clone uploaded again"
            );
            let other = m
                .mesh_from_data(
                    &device,
                    &crate::components::MeshData::cylinder(1.0, 2.0, 12),
                )
                .unwrap();
            assert!(!std::sync::Arc::ptr_eq(&a.vbuf, &other.vbuf));
            assert!(m
                .mesh_from_data(&device, &crate::components::MeshData::new(Vec::new()))
                .is_none());
            drop((a, b, other));
            assert_eq!(m.garbage_collect(), 2, "two uploads nobody draws");
        });
    }

    /// A `MeshData::changing` is uploaded flat — the vertices as given, no index buffer, `closed`
    /// not worked out — and a plain one of the same vertices welded and tested, as before.
    #[test]
    #[ignore = "requires a GPU adapter"]
    fn changing_mesh_data_is_uploaded_flat() {
        let _gpu = crate::test_gpu::gpu_lock();
        pollster::block_on(async {
            let Some((device, _queue)) = crate::test_gpu::headless_device().await else {
                eprintln!("skipping: no usable GPU adapter");
                return;
            };
            let mut m = AssetManager::new();
            let sphere = crate::components::MeshData::sphere(1.0, 8, 12);
            let n = sphere.vertices().len() as u32;
            let plain = m.mesh_from_data(&device, &sphere).unwrap();
            let changing = m
                .mesh_from_data(
                    &device,
                    &crate::components::MeshData::changing(sphere.vertices().to_vec()),
                )
                .unwrap();
            assert!(
                plain.ibuf.is_some() && plain.closed && plain.vertex_count < n,
                "the plain path welds and tests"
            );
            assert!(
                changing.ibuf.is_none() && !changing.closed,
                "the changing path does neither"
            );
            assert_eq!(changing.vertex_count, n);
            assert_eq!(
                changing.vbuf.size() as usize,
                n as usize * std::mem::size_of::<crate::gpu_types::GpuVertex>()
            );
            assert_eq!(changing.bounds, plain.bounds);
        });
    }

    /// A `MeshData` with indices is uploaded with them — the vertices as given, its triangles
    /// the same as the flat mesh's — and analysed unless it is changing.
    #[test]
    #[ignore = "requires a GPU adapter"]
    fn mesh_data_with_indices_is_uploaded_with_them() {
        use crate::components::{MeshData, LOD_MIN_CORNERS};
        let _gpu = crate::test_gpu::gpu_lock();
        pollster::block_on(async {
            let Some((device, _queue)) = crate::test_gpu::headless_device().await else {
                eprintln!("skipping: no usable GPU adapter");
                return;
            };
            let mut m = AssetManager::new();
            // A small sphere, and one past where a LOD is made and 16 bits are enough.
            for (stacks, slices, format, lods) in [
                (8, 12, wgpu::IndexFormat::Uint16, 0),
                (260, 280, wgpu::IndexFormat::Uint32, 1),
            ] {
                let flat = MeshData::sphere(1.0, stacks, slices);
                let corners = flat.vertices();
                assert_eq!(corners.len() > LOD_MIN_CORNERS, lods == 1);
                let mut unique: Vec<crate::gpu_types::Vertex> = Vec::new();
                let mut places = std::collections::HashMap::new();
                let indices: Vec<u32> = corners
                    .iter()
                    .map(|v| {
                        *places.entry(bytemuck::bytes_of(v)).or_insert_with(|| {
                            unique.push(*v);
                            unique.len() as u32 - 1
                        })
                    })
                    .collect();
                let n = unique.len() as u32;
                assert!(n * 4 < indices.len() as u32, "a sphere shares its corners");

                let welded = m.mesh_from_data(&device, &flat).unwrap();
                let plain = MeshData::new(unique.clone()).with_indices(indices.clone());
                let plain = m.mesh_from_data(&device, &plain).unwrap();
                let changing = MeshData::changing(unique).with_indices(indices.clone());
                let changing = m.mesh_from_data(&device, &changing).unwrap();
                for mesh in [&plain, &changing] {
                    assert!(mesh.ibuf.is_some());
                    assert_eq!(mesh.vertex_count, n);
                    assert_eq!(mesh.index_count as usize, indices.len());
                    assert_eq!(mesh.index_format, format);
                    assert_eq!(mesh.bounds, welded.bounds);
                    assert_eq!(
                        mesh.cpu_vertices, welded.cpu_vertices,
                        "the CPU copy is the flat triangle list"
                    );
                    assert_eq!(
                        mesh.vbuf.size() as usize,
                        n as usize * std::mem::size_of::<crate::gpu_types::GpuVertex>()
                    );
                }
                assert_eq!(plain.closed, welded.closed);
                assert!(plain.closed && !changing.closed);
                assert_eq!(plain.lod_vbufs.len(), lods);
                assert_eq!(plain.lod_vertex_counts, welded.lod_vertex_counts);
                assert!(changing.lod_vbufs.is_empty());
            }
            let none = MeshData::sphere(1.0, 8, 12).with_indices(Vec::new());
            assert!(m.mesh_from_data(&device, &none).is_none(), "no triangles");
        });
    }

    /// A prepared `MeshData` is the same mesh on the GPU as one that was not, of every kind; what was
    /// prepared is gone with the upload, and a second upload does without.
    #[test]
    #[ignore = "requires a GPU adapter"]
    fn prepared_mesh_data_is_uploaded_the_same() {
        use crate::components::MeshData;
        let _gpu = crate::test_gpu::gpu_lock();
        pollster::block_on(async {
            let Some((device, _queue)) = crate::test_gpu::headless_device().await else {
                eprintln!("skipping: no usable GPU adapter");
                return;
            };
            // Past where a LOD is made.
            let corners = MeshData::sphere(1.0, 80, 90).vertices().to_vec();
            let order: Vec<u32> = (0..corners.len() as u32).rev().collect();
            for (what, data) in [
                ("flat", MeshData::new(corners.clone())),
                ("changing", MeshData::changing(corners.clone())),
                (
                    "indexed",
                    MeshData::new(corners.clone()).with_indices(order.clone()),
                ),
                (
                    "changing, indexed",
                    MeshData::changing(corners).with_indices(order),
                ),
            ] {
                let facts = |data: &MeshData| {
                    let mesh = AssetManager::new().mesh_from_data(&device, data).unwrap();
                    (
                        (mesh.vertex_count, mesh.index_count, mesh.index_format),
                        (mesh.vbuf.size(), mesh.ibuf.as_ref().map(|b| b.size())),
                        (mesh.bounds, mesh.closed, mesh.lod_vertex_counts.clone()),
                        mesh.cpu_vertices.clone(),
                    )
                };
                let plain = facts(&data);
                let prepared = data.prepared();
                assert_eq!(facts(&prepared), plain, "{what}");
                assert!(prepared.take_prepared().is_none(), "{what}: held twice");
                assert_eq!(facts(&prepared), plain, "{what}, uploaded again");
            }
        });
    }

    /// A freshly constructed manager knows about nothing.
    ///
    /// Weaker than the guard above and kept for the behaviour it states directly — see that test
    /// for why this one cannot catch the original defect on its own.
    #[test]
    fn a_new_manager_has_registered_nothing() {
        let m = AssetManager::new();
        assert!(m.path_to_uuid.is_empty() && m.uuid_to_path.is_empty());
    }

    /// Scanning registers what already has identity, and creates none.
    /// An absolute path keeps exactly one leading separator.
    ///
    /// It used to gain a second one, because `Path::components` hands back the root as a component
    /// whose text is already `"/"` and every component was joined with another. Lookups matched
    /// anyway (both sides normalise), so only the value handed out was wrong — which is the kind of
    /// defect that hides until something reads it: `get_path` feeds a loader, and `//tmp/x` is
    /// tolerated on Linux and a UNC prefix on Windows.
    #[test]
    fn normalising_an_absolute_path_does_not_double_the_root() {
        assert_eq!(
            AssetManager::normalize_path("/tmp/assets/thing.png"),
            "/tmp/assets/thing.png"
        );
        assert_eq!(
            AssetManager::normalize_path("demo/assets/thing.png"),
            "demo/assets/thing.png"
        );
        assert_eq!(
            AssetManager::normalize_path("./demo/thing.png"),
            "demo/thing.png"
        );
        assert!(!AssetManager::normalize_path("demo\\assets\\thing.png").contains('\\'));
        // Idempotent: normalising a normalised path must not change it, or a re-scan would key the
        // same asset twice.
        let once = AssetManager::normalize_path("/tmp/assets/thing.png");
        assert_eq!(AssetManager::normalize_path(&once), once);

        // Windows shape, and it is `#[cfg]`-gated because `Path::components` is platform-specific:
        // only there does `C:\\Users\\x` yield a `Prefix` followed by a `RootDir`, and the first
        // fix for the doubled slash handled the POSIX root while turning that pair into
        // `C:///Users/x`. The Windows CI job is what found it — the same day this function was
        // "fixed" for absolute paths.
        #[cfg(windows)]
        {
            assert_eq!(
                AssetManager::normalize_path("C:\\Users\\dev\\assets\\thing.png"),
                "C:/Users/dev/assets/thing.png"
            );
            let once = AssetManager::normalize_path("C:\\Users\\dev\\thing.png");
            assert_eq!(AssetManager::normalize_path(&once), once);
        }
    }

    #[test]
    fn scanning_reads_existing_identities_and_mints_none() {
        let dir = tree("scan");
        // Give exactly one of the two assets an identity.
        let known = uuid::Uuid::new_v4();
        std::fs::write(
            dir.join("thing.png.meta"),
            ron::ser::to_string(&super::AssetMeta::new(known)).unwrap(),
        )
        .unwrap();

        let mut m = AssetManager::new();
        m.scan_assets_directory(&dir);

        assert_eq!(
            m.path_to_uuid.len(),
            1,
            "scan registered {} assets; only the one with a sidecar has an identity to register",
            m.path_to_uuid.len()
        );
        assert_eq!(
            m.get_uuid(&dir.join("thing.png").to_string_lossy()),
            Some(known)
        );
        assert_eq!(
            sidecars(&dir),
            1,
            "scanning minted a sidecar for the asset that had none"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Importing is the half that writes — including into subdirectories.
    #[test]
    fn importing_mints_the_missing_sidecars() {
        let dir = tree("import");
        let mut m = AssetManager::new();
        m.import_assets_directory(&dir);

        assert_eq!(m.path_to_uuid.len(), 2, "import missed the nested asset");
        assert_eq!(sidecars(&dir), 2, "import did not write both sidecars");

        // And a second import is idempotent: identities are read back, not reminted.
        let first = m
            .get_uuid(&dir.join("thing.png").to_string_lossy())
            .unwrap();
        let mut m2 = AssetManager::new();
        m2.import_assets_directory(&dir);
        assert_eq!(
            m2.get_uuid(&dir.join("thing.png").to_string_lossy()),
            Some(first),
            "re-importing changed an asset's identity, breaking every reference to it"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// MaterialBuilder — the assembler, opened
// ─────────────────────────────────────────────────────────────────────────────

/// Builds a full PBR material bind group, filling in whatever you do not supply.
///
/// The layout — base colour, sampler, normal, metallic-roughness, emissive, occlusion, params, and
/// since then the lightmap, the pool and the surface's own textures — was reachable only through `AssetManager::assemble_material_bind_group`, which is
/// `pub(crate)`. So a hand-built scene could bind exactly one texture, through
/// [`create_white_texture`](AssetManager::create_white_texture) and friends, and the other four
/// maps were unreachable: the only way to add surface detail was to add geometry.
///
/// The cost of that is measurable and large. A surface whose bumps come from a normal map is 6
/// vertices; the same bumps modelled are 55 296.
///
/// # The two ends
///
/// Nothing at all, and every slot is a neutral default — white base colour, the shared sampler, a
/// flat normal, white metallic-roughness, no emission, no occlusion, the shared params buffer. So
/// naming one map is a complete material:
///
/// ```no_run
/// # use gizmo_renderer::asset::AssetManager;
/// # fn demo(am: &mut AssetManager, device: &wgpu::Device, queue: &wgpu::Queue,
/// #         layout: &wgpu::BindGroupLayout, normal: &wgpu::TextureView) {
/// // A complete material whose only non-default slot is the normal map.
/// let bg = AssetManager::material()
///     .normal(normal)
///     .build(am, device, queue, layout);
/// # }
/// ```
///
/// Or every slot your own, including the params buffer the shader reads its per-material
/// constants from:
///
/// ```no_run
/// # use gizmo_renderer::asset::AssetManager;
/// # fn demo(am: &mut AssetManager, device: &wgpu::Device, queue: &wgpu::Queue,
/// #         layout: &wgpu::BindGroupLayout, view: &wgpu::TextureView,
/// #         sampler: &wgpu::Sampler, normal: &wgpu::TextureView,
/// #         mr: &wgpu::TextureView, emissive: &wgpu::TextureView,
/// #         ao: &wgpu::TextureView, params: &wgpu::Buffer) {
/// let bg = AssetManager::material()
///     .base_colour(view)
///     .sampler(sampler)
///     .normal(normal)
///     .metallic_roughness(mr)
///     .emissive(emissive)
///     .occlusion(ao)
///     .params(params)
///     .label("my_material")
///     .build(am, device, queue, layout);
/// # }
/// ```
///
/// Anything in between works too; a slot left unset takes the neutral default rather than
/// forcing you to name one. That is the whole point — the automatic part stays automatic, and
/// the detailed part has no floor.
///
/// # Layout compatibility
///
/// The result is layout-compatible with `texture_bind_group_layout` by construction: the builder
/// calls the same assembler the engine's own loaders call. Passing a different layout is where
/// it can go wrong, and wgpu will say so.
pub struct MaterialBuilder<'a> {
    base: Option<&'a wgpu::TextureView>,
    sampler: Option<&'a wgpu::Sampler>,
    normal: Option<&'a wgpu::TextureView>,
    metallic_roughness: Option<&'a wgpu::TextureView>,
    emissive: Option<&'a wgpu::TextureView>,
    occlusion: Option<&'a wgpu::TextureView>,
    height: Option<&'a wgpu::TextureView>,
    surface: Option<&'a wgpu::TextureView>,
    lightmap: Option<&'a wgpu::TextureView>,
    params: Option<&'a wgpu::Buffer>,
    label: Option<&'a str>,
}

impl<'a> MaterialBuilder<'a> {
    /// The base-colour (albedo) texture. Unset, plain white — which leaves the `Material`'s
    /// `albedo` tint in charge, and is what every hand-built scene in this repo already renders
    /// with.
    #[must_use]
    pub fn base_colour(mut self, view: &'a wgpu::TextureView) -> Self {
        self.base = Some(view);
        self
    }

    /// The sampler every texture in this material is read through. Unset, the shared default.
    #[must_use]
    pub fn sampler(mut self, sampler: &'a wgpu::Sampler) -> Self {
        self.sampler = Some(sampler);
        self
    }

    /// The tangent-space normal map. Unset, a flat normal — the surface stays as the geometry
    /// describes it.
    #[must_use]
    pub fn normal(mut self, view: &'a wgpu::TextureView) -> Self {
        self.normal = Some(view);
        self
    }

    /// The metallic-roughness map: roughness in green, metalness in blue, glTF's packing. Unset,
    /// white, which leaves the `Material`'s scalar `roughness` and `metallic` in charge.
    #[must_use]
    pub fn metallic_roughness(mut self, view: &'a wgpu::TextureView) -> Self {
        self.metallic_roughness = Some(view);
        self
    }

    /// The emissive map, multiplied by the material's emissive colour. Unset, white — which emits
    /// nothing, because the multiplier is what decides.
    #[must_use]
    pub fn emissive(mut self, view: &'a wgpu::TextureView) -> Self {
        self.emissive = Some(view);
        self
    }

    /// The ambient-occlusion map, read in red. Unset, white: no occlusion.
    ///
    /// The group has no occlusion texture of its own: occlusion rides the metallic-roughness map's
    /// red channel (glTF's ORM), and [`build`](Self::build) draws the two into one texture
    /// (`crate::material_pack`). The same view as the metallic-roughness map — an ORM texture — is
    /// used as it is.
    #[must_use]
    pub fn occlusion(mut self, view: &'a wgpu::TextureView) -> Self {
        self.occlusion = Some(view);
        self
    }

    /// The height map, read in red: how high the surface stands, white at the mesh. Shown only when the
    /// params say how deep it is (`MaterialParams::with_relief`).
    ///
    /// Drawn into the metallic-roughness map's alpha, as occlusion is into its red.
    #[must_use]
    pub fn height(mut self, view: &'a wgpu::TextureView) -> Self {
        self.height = Some(view);
        self
    }

    /// The surface's own textures: a 2D **array** view, each layer one of them, for a custom
    /// surface's or a shader graph's WGSL to sample at `t_surface` (`gizmo::material`). Unset, two
    /// white layers. [`AssetManager::load_material`] makes it from `MaterialMaps::surface`.
    #[must_use]
    pub fn surface(mut self, view: &'a wgpu::TextureView) -> Self {
        self.surface = Some(view);
        self
    }

    /// The lightmap: baked light in linear RGB, read at the mesh's second UV set
    /// (`Vertex::lightmap_uv`). Shown only when the params say how strong it is
    /// (`MaterialParams::with_lightmap`); unset, never read.
    #[must_use]
    pub fn lightmap(mut self, view: &'a wgpu::TextureView) -> Self {
        self.lightmap = Some(view);
        self
    }

    /// The per-material parameter buffer the shader reads. Unset, the shared default buffer —
    /// which is also why materials built without one cannot disagree about their constants.
    ///
    /// A game's own uniforms may go here, for a shader of its own, but the buffer must hold at least
    /// a [`MaterialParams`](crate::gpu_types::MaterialParams) (64 bytes): the engine draws a
    /// material's group with its own shaders too — the wireframe overlay, the editor's debug views —
    /// and a smaller buffer is a validation error at that draw, far from here. [`build`](Self::build)
    /// checks it.
    #[must_use]
    pub fn params(mut self, buffer: &'a wgpu::Buffer) -> Self {
        self.params = Some(buffer);
        self
    }

    /// A debug label, which is what a wgpu validation error names when something is wrong.
    #[must_use]
    pub fn label(mut self, label: &'a str) -> Self {
        self.label = Some(label);
        self
    }

    /// Assembles the bind group, filling every unset slot from the shared neutral defaults.
    ///
    /// Takes `&mut AssetManager` because the defaults are created on first use and cached there;
    /// the second call onwards costs nothing extra.
    ///
    /// # Panics
    ///
    /// If [`params`](Self::params) was given a buffer smaller than a
    /// [`MaterialParams`](crate::gpu_types::MaterialParams).
    pub fn build(
        self,
        assets: &mut AssetManager,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
    ) -> Arc<wgpu::BindGroup> {
        if let Some(params) = self.params {
            let least = std::mem::size_of::<crate::gpu_types::MaterialParams>() as u64;
            assert!(
                params.size() >= least,
                "material `{}`: its params buffer is {} bytes and must be at least {least}, a `MaterialParams`, \
                 because the engine's own shaders read this group too (the wireframe overlay, the debug views)",
                self.label.unwrap_or("material"),
                params.size(),
            );
        }
        assets.ensure_material_defaults(device, queue);
        let d = assets
            .material_defaults
            .as_ref()
            .expect("material defaults ensured above");
        let packed;
        let orm = match (self.occlusion, self.metallic_roughness, self.height) {
            (None, None, None) => &d.white_view,
            (Some(ao), Some(mr), None) if ao.texture() == mr.texture() => mr,
            (ao, mr, height) => {
                packed = d.packer.orm(
                    device,
                    queue,
                    ao.unwrap_or(&d.white_view),
                    mr.unwrap_or(&d.white_view),
                    height.unwrap_or(&d.white_view),
                );
                &packed
            }
        };
        let bind_group = AssetManager::assemble_material_bind_group(
            device,
            layout,
            self.base.unwrap_or(&d.white_view),
            self.sampler.unwrap_or(&d.sampler),
            self.normal.unwrap_or(&d.flat_normal_view),
            orm,
            self.emissive.unwrap_or(&d.white_view),
            self.surface.unwrap_or(&d.pool_placeholder_view),
            self.lightmap.unwrap_or(&d.white_view),
            self.params.unwrap_or(&d.params_buffer),
            &d.pool_placeholder_view,
            self.label.unwrap_or("material"),
        );
        #[cfg(not(target_arch = "wasm32"))]
        d.packer
            .bound(device, &bind_group, || crate::texture_levels::Parts {
                layout: layout.clone(),
                base: self.base.unwrap_or(&d.white_view).clone(),
                sampler: self.sampler.unwrap_or(&d.sampler).clone(),
                normal: self.normal.unwrap_or(&d.flat_normal_view).clone(),
                orm: orm.clone(),
                emissive: self.emissive.unwrap_or(&d.white_view).clone(),
                surface: self.surface.unwrap_or(&d.pool_placeholder_view).clone(),
                lightmap: self.lightmap.unwrap_or(&d.white_view).clone(),
                params: self.params.unwrap_or(&d.params_buffer).clone(),
                pool: d.pool_placeholder_view.clone(),
            });
        bind_group
    }
}

/// A primitive a mesh key names, with its parameters — see
/// [`AssetManager::primitive_mesh`]. The keys are the ones the `create_*` builders name their meshes
/// with, so a mesh built in code is described by its own `source`, and the bare names of
/// [`AssetManager::PRIMITIVE_MESH_KEYS`] are the defaults they always were.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PrimitiveShape {
    Cube,
    InvertedCube,
    Plane(f32),
    PlaneSubdivided(f32, u32),
    Circle(f32, u32),
    Sphere(f32, u32, u32),
    Cylinder(f32, f32, u32),
    Cone(f32, f32, u32),
    Torus(f32, f32, u32, u32),
    Capsule(f32, f32, u32, u32),
    SpriteQuad(f32, f32),
    Tetrahedron(f32),
    Frustum(f32, f32, f32, u32),
}

impl PrimitiveShape {
    /// The shape `key` names, `None` for any other key — and for one whose numbers do not parse,
    /// are not finite, or ask for fewer segments than a shape can be built from (a hand-edited file).
    fn parse(key: &str) -> Option<Self> {
        use PrimitiveShape::*;
        match key {
            "standard_cube" => return Some(Cube),
            "inverted_cube" => return Some(InvertedCube),
            "plane" => return Some(Plane(200.0)),
            "sphere" => return Some(Sphere(1.0, 16, 16)),
            "sprite_quad" => return Some(SpriteQuad(1.0, 1.0)),
            // Radius 1, half-height 1 — what `Collider::cylinder(r, h)` takes, so the same
            // numbers in `Transform::scale` and in the collider draw and collide the same shape.
            "cylinder" => return Some(Cylinder(1.0, 2.0, 24)),
            "cone" => return Some(Cone(1.0, 2.0, 24)),
            _ => {}
        }
        // Longest names first: `sprite_quad_` and `conical_frustum_` hold an underscore of their own.
        let names = [
            "conical_frustum",
            "sprite_quad",
            "tetrahedron",
            "cylinder",
            "capsule",
            "sphere",
            "circle",
            "torus",
            "plane",
            "cone",
        ];
        let name = names.iter().find(|n| {
            key.strip_prefix(**n)
                .is_some_and(|rest| rest.starts_with('_'))
        })?;
        let args: Vec<&str> = key[name.len() + 1..].split('_').collect();
        let f = |i: usize| -> Option<f32> {
            args.get(i)?.parse::<f32>().ok().filter(|v| v.is_finite())
        };
        let n = |i: usize, least: u32| -> Option<u32> {
            args.get(i)?.parse::<u32>().ok().filter(|v| *v >= least)
        };
        let arity = |count: usize| (args.len() == count).then_some(());
        Some(match *name {
            "plane" if args.len() == 1 => Plane(f(0)?),
            "plane" => {
                arity(2)?;
                PlaneSubdivided(f(0)?, n(1, 1)?)
            }
            "circle" => {
                arity(2)?;
                Circle(f(0)?, n(1, 3)?)
            }
            "sphere" => {
                arity(3)?;
                Sphere(f(0)?, n(1, 2)?, n(2, 3)?)
            }
            "cylinder" => {
                arity(3)?;
                Cylinder(f(0)?, f(1)?, n(2, 3)?)
            }
            "cone" => {
                arity(3)?;
                Cone(f(0)?, f(1)?, n(2, 3)?)
            }
            "torus" => {
                arity(4)?;
                Torus(f(0)?, f(1)?, n(2, 3)?, n(3, 3)?)
            }
            "capsule" => {
                arity(4)?;
                Capsule(f(0)?, f(1)?, n(2, 2)?, n(3, 3)?)
            }
            "sprite_quad" => {
                arity(2)?;
                SpriteQuad(f(0)?, f(1)?)
            }
            "tetrahedron" => {
                arity(1)?;
                Tetrahedron(f(0)?)
            }
            "conical_frustum" => {
                arity(4)?;
                Frustum(f(0)?, f(1)?, f(2)?, n(3, 3)?)
            }
            _ => return None,
        })
    }

    /// The triangle list [`Self::build`] uploads, on the CPU.
    fn data(self) -> Vec<Vertex> {
        use PrimitiveShape::*;
        match self {
            Cube => AssetManager::cube_data(),
            InvertedCube => AssetManager::inverted_cube_data(),
            Plane(size) => AssetManager::plane_data(size),
            PlaneSubdivided(size, segments) => AssetManager::plane_subdivided_data(size, segments),
            Circle(radius, segments) => AssetManager::circle_data(radius, segments),
            Sphere(radius, stacks, slices) => AssetManager::sphere_data(radius, stacks, slices),
            Cylinder(radius, height, segments) => {
                AssetManager::cylinder_data(radius, height, segments)
            }
            Cone(radius, height, segments) => AssetManager::cone_data(radius, height, segments),
            Torus(radius, tube, radial, tubular) => {
                AssetManager::torus_data(radius, tube, radial, tubular)
            }
            Capsule(radius, depth, latitudes, longitudes) => {
                AssetManager::capsule_data(radius, depth, latitudes, longitudes)
            }
            SpriteQuad(width, height) => AssetManager::sprite_quad_data(width, height),
            Tetrahedron(size) => AssetManager::tetrahedron_data(size),
            Frustum(bottom, top, height, segments) => {
                AssetManager::conical_frustum_data(bottom, top, height, segments)
            }
        }
    }

    fn build(self, device: &wgpu::Device) -> Mesh {
        use PrimitiveShape::*;
        match self {
            Cube => AssetManager::create_cube(device),
            InvertedCube => AssetManager::create_inverted_cube(device),
            Plane(size) => AssetManager::create_plane(device, size),
            PlaneSubdivided(size, segments) => {
                AssetManager::create_plane_subdivided(device, size, segments)
            }
            Circle(radius, segments) => AssetManager::create_circle(device, radius, segments),
            Sphere(radius, stacks, slices) => {
                AssetManager::create_sphere(device, radius, stacks, slices)
            }
            Cylinder(radius, height, segments) => {
                AssetManager::create_cylinder(device, radius, height, segments)
            }
            Cone(radius, height, segments) => {
                AssetManager::create_cone(device, radius, height, segments)
            }
            Torus(radius, tube, radial, tubular) => {
                AssetManager::create_torus(device, radius, tube, radial, tubular)
            }
            Capsule(radius, depth, latitudes, longitudes) => {
                AssetManager::create_capsule(device, radius, depth, latitudes, longitudes)
            }
            SpriteQuad(width, height) => AssetManager::create_sprite_quad(device, width, height),
            Tetrahedron(size) => AssetManager::create_tetrahedron(device, size),
            Frustum(bottom, top, height, segments) => {
                AssetManager::create_conical_frustum(device, bottom, top, height, segments)
            }
        }
    }
}

#[cfg(test)]
mod receiver_layout_tests {
    use super::*;

    /// A receiver's second UV set is laid out at its entity's scale: on a unit cube stretched into a
    /// 40 × 1 × 40 floor, the top takes forty times the texels of a side, as their areas ask, and
    /// keeps its square shape; unstretched, every face takes the same. The vertices are not moved.
    #[test]
    fn a_receiver_is_laid_out_at_its_entity_s_scale() {
        let assets = AssetManager::new();
        let area = |vertices: &[Vertex], normal: [f32; 3]| -> f32 {
            vertices
                .chunks(3)
                .filter(|t| {
                    let n = Vec3::from(t[1].position) - Vec3::from(t[0].position);
                    let m = Vec3::from(t[2].position) - Vec3::from(t[0].position);
                    n.cross(m).normalize().dot(Vec3::from(normal)) > 0.99
                })
                .map(|t| {
                    let uv = |v: &Vertex| gizmo_math::Vec2::from(v.lightmap_uv);
                    let (a, b, c) = (uv(&t[0]), uv(&t[1]), uv(&t[2]));
                    ((b - a).perp_dot(c - a)).abs() * 0.5
                })
                .sum()
        };
        let source = assets
            .source_vertices("standard_cube")
            .expect("a primitive");
        let floor = AssetManager::receiver_vertices(Some(source.clone()), 256, [40.0, 1.0, 40.0])
            .expect("laid out");
        let top = area(&floor, [0.0, 1.0, 0.0]);
        let side = area(&floor, [1.0, 0.0, 0.0]);
        assert!(
            (top / side - 40.0).abs() < 2.0,
            "the top's share against a side's: {:.2} (40 by their areas)",
            top / side
        );
        let plain = AssetManager::receiver_vertices(Some(source.clone()), 256, [1.0; 3]).unwrap();
        let ratio = area(&plain, [0.0, 1.0, 0.0]) / area(&plain, [1.0, 0.0, 0.0]);
        assert!((ratio - 1.0).abs() < 0.05, "unstretched: {ratio:.2}");
        assert!(
            floor
                .iter()
                .zip(&source)
                .all(|(a, b)| a.position == b.position),
            "the layout moved the vertices"
        );
        assert_ne!(
            AssetManager::receiver_key("standard_cube", 256, [40.0, 1.0, 40.0]),
            AssetManager::receiver_key("standard_cube", 256, [1.0; 3]),
            "two layouts, one name"
        );
    }
}
