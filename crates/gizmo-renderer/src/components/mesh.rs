use gizmo_math::Vec3;
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use wgpu::util::DeviceExt;

mod coarser;
mod prepared;
#[cfg(not(target_arch = "wasm32"))]
mod shadow_indices;
pub use coarser::CoarserLevel;
pub(crate) use prepared::PreparedMesh;

/// Geometry on the GPU, plus the CPU-side facts the renderer needs about it: its bounds, a
/// triangle-list copy for picking, and any simplified LOD buffers.
///
/// Buffers are behind `Arc`s because one loaded mesh is shared by every entity that draws it —
/// cloning a `Mesh` clones the handles, not the vertices.
#[derive(Clone)]
pub struct Mesh {
    /// The vertex buffer: [`GpuVertex`](crate::gpu_types::GpuVertex)s, or
    /// [`CompactVertex`](crate::gpu_types::CompactVertex)s if the mesh is [`compact`](Self::compact).
    pub vbuf: Arc<wgpu::Buffer>,
    /// How many vertices `vbuf` holds. For an unindexed mesh this is also the draw count.
    pub vertex_count: u32,
    /// Whether [`vbuf`](Self::vbuf) holds [`CompactVertex`](crate::gpu_types::CompactVertex)s: a mesh
    /// uploaded from a [`MeshData::compact`](crate::components::MeshData::compact), where the pipelines
    /// read them ([`READS_COMPACT`](crate::pipeline::READS_COMPACT)). It is what a
    /// [`MeshPipeline`](crate::pipeline::MeshPipeline) is asked by.
    pub compact: bool,
    /// The index buffer, if there is one. `None` means the mesh is drawn as a flat triangle
    /// list (`draw`), `Some` means `draw_indexed`.
    ///
    /// It is optional because of **LOD**, not because of a migration: `lod_vbufs` holds
    /// flattened buffers, so while a LOD level is active the index buffer is NOT valid (its
    /// indices refer to the full-resolution vertex array). Batching drops the index in that
    /// case.
    pub ibuf: Option<Arc<wgpu::Buffer>>,
    /// The number of indices this mesh's triangles take in `ibuf` — this, not `vertex_count`, is
    /// how many elements get drawn. Meaningless (0) while `ibuf` is `None`.
    ///
    /// `ibuf` holds them **twice**: the triangles as given, then, straight after, the same
    /// triangles wound the other way ([`mirrored_indices`](Self::mirrored_indices)) — what an
    /// instance whose transform mirrors the mesh is drawn from, so that its front faces are still
    /// the counter-clockwise ones the pipelines cull and light by. After both, in a mesh that has one,
    /// the shadow maps' list ([`shadow_first_index`](Self::shadow_first_index)).
    pub index_count: u32,
    /// `ibuf`'s element width. Whatever format the buffer was WRITTEN in must be what
    /// `set_index_buffer` is given — binding a 16-bit buffer as 32-bit does not crash, it
    /// **draws the wrong triangles**. That is why it is carried rather than derived. Meaningless
    /// while `ibuf` is `None`.
    pub index_format: wgpu::IndexFormat,
    /// The offset used to move the geometry's centre of mass to the origin.
    /// It can be applied to the model matrix at render time.
    /// It does not affect the AABB bounds directly (those are computed from the raw vertex
    /// data).
    pub center_offset: Vec3,
    /// Where this mesh came from — a file path, or a name for generated geometry. Used for
    /// debug labels and for recognising an already-loaded asset.
    pub source: String,
    /// The model-space bounding box, from the raw vertex positions. Frustum culling and the
    /// editor's selection bounds both read it.
    pub bounds: gizmo_math::Aabb,
    /// The CPU-side copy of the geometry, **as a flat triangle list**: every consecutive triple
    /// is one triangle.
    ///
    /// It is NOT guaranteed to match `vbuf` index for index — on an indexed mesh (`ibuf` is
    /// `Some`) the vertex buffer has been deduplicated while this field stays a triangle list.
    /// That is the contract because consumers walk this in groups of three; a caller who wants
    /// the order matching the GPU buffer has to read `ibuf`.
    ///
    /// Empty for a mesh made from a [`MeshData::compact`](crate::components::MeshData::compact).
    pub cpu_vertices: Arc<Vec<Vec3>>,
    /// What a lightmap bake needs beyond the positions — each corner's normal and second UV set,
    /// in [`Self::cpu_vertices`]'s order — kept only for a mesh **that has a second UV set** (a
    /// non-zero [`Vertex::lightmap_uv`](crate::gpu_types::Vertex::lightmap_uv)): `None` for every
    /// other, which most meshes are. [`Self::lightmap_vertices`] puts the two back together, and
    /// `lightmap_bake::BakeMesh::from_mesh` bakes onto it.
    pub cpu_lightmap: Option<Arc<[LightmapCorner]>>,
    /// Simplified vertex buffers, coarsest last, generated at load time for meshes above the
    /// decimation threshold. Flattened triangle lists — see [`Self::ibuf`] for why that matters.
    pub lod_vbufs: Vec<Arc<wgpu::Buffer>>,
    /// Vertex counts matching [`Self::lod_vbufs`].
    pub lod_vertex_counts: Vec<u32>,
    /// Whether the triangles close over a volume ([`triangles_close`]), worked out once from
    /// [`Self::cpu_vertices`] when the mesh is made.
    ///
    /// It is what the sun's shadow pass culls by. A closed mesh is drawn into the cascades by its front
    /// faces, what the light meets first; a mesh that does not close may have no front toward the
    /// light — a plane seen from behind, a card, a sheet of cloth — and is drawn by both faces. (The
    /// local lights' layers draw every mesh by both.) Until 2026-11-11 everything was drawn as if
    /// closed, and by its back faces: a plane facing the sun cast no shadow at all, and a solid's
    /// soft shadow was measured from its far side.
    pub closed: bool,
    /// Where this mesh's vertices start in [`Self::vbuf`], in vertices: 0 for a mesh with a buffer
    /// of its own, its place in a shared buffer for one made in a
    /// [`MeshArena`](crate::mesh_arena::MeshArena). Every draw of the mesh starts here — and an
    /// indexed one adds it to each index (`base_vertex`).
    pub first_vertex: u32,
    /// Where this mesh's indices start in [`Self::ibuf`], in indices — 0 unless the mesh shares an
    /// index buffer in a `MeshArena`.
    pub first_index: u32,
    /// [`Self::first_vertex`] for each of [`Self::lod_vbufs`].
    pub lod_first_vertices: Vec<u32>,
    /// Where, in [`Self::ibuf`], a shadow map draws this mesh from, if not from its own indices: the same
    /// [`Self::index_count`] of them, the same triangles, but by one vertex wherever several differ only
    /// in what a shadow does not read (a normal, a UV). For an instance whose surface is neither cut nor
    /// swayed, which reads those, nor mirrored. `None` where it would save little, for a mesh without
    /// indices or a compact or changing one, and in a browser, which has no meshopt to make it.
    pub shadow_first_index: Option<u32>,
    /// Coarser index lists over the same vertices, in [`Self::ibuf`] after the rest, coarsest last: what an
    /// instance is drawn from, into the picture and the shadow maps, where it is too small on screen for the
    /// difference to show. For a mesh loaded from a file or built indexed, outside a `MeshArena`, that follows
    /// joints or has more than [`LOD_MIN_CORNERS`] corners; it has no [`lod_vbufs`](Self::lod_vbufs) then.
    /// Empty for any other mesh, and in a browser, which has no meshopt to make them.
    pub coarser: Arc<[CoarserLevel]>,
    /// How much of a texture, whose side is 1, its triangles lay on a model-space metre where they lay least
    /// (all but the twentieth of its surface that lays less): with how near it is seen, which of a texture's
    /// levels are ([`TextureLevels`](crate::Renderer::set_texture_levels)). 0 where it is not known.
    pub uv_per_metre: f32,
    /// The `MeshArena` ranges this mesh draws from, held by every clone and given back with the
    /// last. `None` for a mesh with buffers of its own.
    leases: Option<Arc<[crate::mesh_arena::Lease]>>,
}

/// One corner of a mesh as a lightmap bake reads it, beside its position in `Mesh::cpu_vertices`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightmapCorner {
    /// The model-space normal.
    pub normal: [f32; 3],
    /// The second UV set, where the lightmap is read.
    pub lightmap_uv: [f32; 2],
}

/// The corners' normals and second UV set, if any corner has a second UV set.
fn lightmap_corners<'a>(
    corners: impl IntoIterator<Item = &'a crate::gpu_types::Vertex> + Clone,
) -> Option<Arc<[LightmapCorner]>> {
    corners
        .clone()
        .into_iter()
        .any(|v| v.lightmap_uv != [0.0, 0.0])
        .then(|| {
            corners
                .into_iter()
                .map(|v| LightmapCorner {
                    normal: v.normal,
                    lightmap_uv: v.lightmap_uv,
                })
                .collect()
        })
}

/// Whether a triangle list (every three positions one triangle) closes over a volume: every edge
/// is met by exactly as many triangles running it the other way. Corners are matched by position,
/// welded to a grid a millionth of the mesh's size, because a mesh's vertices are split wherever
/// a normal or a UV changes — a cube's corners three ways — and an edge is shared by positions, not
/// by indices. Degenerate triangles are left out. A list that is empty, or not a multiple of three,
/// does not close.
///
/// When in doubt it answers `false`: drawing both faces into a shadow map is always a set of
/// casters that blocks the right light, where drawing only one side of something open loses the
/// shadow of every face turned the other way.
pub fn triangles_close(positions: &[Vec3]) -> bool {
    if positions.is_empty() || !positions.len().is_multiple_of(3) {
        return false;
    }
    let (low, high) = positions.iter().fold(
        (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
        |(lo, hi), p| (lo.min(*p), hi.max(*p)),
    );
    let size = (high - low).max_element();
    if !size.is_finite() || size <= 0.0 {
        return false;
    }
    let cell = size * 1e-6;
    let mut ids: rustc_hash::FxHashMap<[i64; 3], u32> = rustc_hash::FxHashMap::default();
    let mut id = |p: Vec3| {
        let q = (p / cell).round();
        let key = [q.x as i64, q.y as i64, q.z as i64];
        let next = ids.len() as u32;
        *ids.entry(key).or_insert(next)
    };
    let mut corners: Vec<[u32; 3]> = Vec::with_capacity(positions.len() / 3);
    for [p, q, r] in positions.as_chunks::<3>().0 {
        let [a, b, c] = [id(*p), id(*q), id(*r)];
        if a != b && b != c && c != a {
            corners.push([a, b, c]);
        }
    }
    if corners.is_empty() {
        return false;
    }
    // Where each edge out of a corner goes and where each into it comes from, the corners one after another: a
    // corner has as many of the one as of the other, for every triangle there takes one of each.
    let mut starts = vec![0u32; ids.len() + 1];
    for &corner in corners.iter().flatten() {
        starts[corner as usize + 1] += 1;
    }
    for i in 1..starts.len() {
        starts[i] += starts[i - 1];
    }
    let mut free = starts.clone();
    let (mut to, mut from) = (vec![0u32; corners.len() * 3], vec![0u32; corners.len() * 3]);
    for [a, b, c] in corners {
        for (before, corner, after) in [(c, a, b), (a, b, c), (b, c, a)] {
            let at = &mut free[corner as usize];
            to[*at as usize] = after;
            from[*at as usize] = before;
            *at += 1;
        }
    }
    // Every edge met by as many of its reverse: each corner's two lists hold the same.
    starts.windows(2).all(|w| {
        let range = w[0] as usize..w[1] as usize;
        let (to, from) = (&mut to[range.clone()], &mut from[range]);
        to.sort_unstable();
        from.sort_unstable();
        to == from
    })
}

/// [`Mesh::uv_per_metre`] of `vertices`, three by three or as `indices` say.
fn uv_per_metre_of(vertices: &[crate::gpu_types::Vertex], indices: Option<&[u32]>) -> f32 {
    let corners = indices.map_or(vertices.len(), <[u32]>::len);
    uv_per_metre(corners / 3, |i| {
        let at = indices.map_or(i, |indices| indices[i] as usize);
        (Vec3::from(vertices[at].position), vertices[at].tex_coords)
    })
}

/// [`Mesh::uv_per_metre`] of `triangles`, whose corners `corner` gives. Of a mesh of many, as many as tell: evenly
/// taken.
fn uv_per_metre(triangles: usize, corner: impl Fn(usize) -> (Vec3, [f32; 2])) -> f32 {
    const ENOUGH: usize = 8192;
    let step = triangles.div_ceil(ENOUGH).max(1);
    let mut laid: Vec<(f32, f32)> = Vec::with_capacity(triangles.min(ENOUGH));
    for t in (0..triangles).step_by(step) {
        let [(a, ua), (b, ub), (c, uc)] = [0, 1, 2].map(|i| corner(3 * t + i));
        let (e, f) = (b - a, c - a);
        let normal = e.cross(f);
        let twice = normal.length();
        let along = e.length();
        if !twice.is_finite() || twice <= 0.0 || along <= 0.0 {
            continue;
        }
        // The map from the triangle's plane to the texture's, on the plane's axes `e` and the one across it.
        let (fx, fy) = (f.dot(e) / along, twice / along);
        let (du, dv) = (ub[0] - ua[0], ub[1] - ua[1]);
        let (gu, gv) = (uc[0] - ua[0], uc[1] - ua[1]);
        let (xu, xv) = (du / along, dv / along);
        let (yu, yv) = ((gu - xu * fx) / fy, (gv - xv * fx) / fy);
        // Its smaller singular value: a texel is widest that way, and the finest level is read there.
        let sum = xu * xu + xv * xv + yu * yu + yv * yv;
        let det = xu * yv - xv * yu;
        let least = ((sum - (sum * sum - 4.0 * det * det).max(0.0).sqrt()) * 0.5)
            .max(0.0)
            .sqrt();
        laid.push((if least.is_finite() { least } else { 0.0 }, twice));
    }
    laid.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut left = laid.iter().map(|l| l.1).sum::<f32>() * 0.05;
    for (least, area) in &laid {
        left -= area;
        if left <= 0.0 {
            return *least;
        }
    }
    0.0
}

/// A mesh draws a simplified LOD1 far away once it has more than this many triangle corners
/// (flat vertices, or index-list entries — the same count): about 6 700 triangles.
pub const LOD_MIN_CORNERS: usize = 20_000;

/// Half the triangles of `(unique_vertices, indices)`, simplified by meshopt within a 10 % error,
/// expanded back to a flat vertex buffer (the form the batcher draws a LOD in). `None` when the
/// simplifier could not remove anything.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn lod1_vertices(
    unique_vertices: &[crate::gpu_types::Vertex],
    indices: &[u32],
) -> Option<Vec<crate::gpu_types::Vertex>> {
    let adapter = meshopt::VertexDataAdapter::new(
        bytemuck::cast_slice(unique_vertices),
        std::mem::size_of::<crate::gpu_types::Vertex>(),
        0,
    )
    .ok()?;
    let lod1_indices = meshopt::simplify(
        indices,
        &adapter,
        indices.len() / 2,
        0.1,
        meshopt::SimplifyOptions::empty(),
        None,
    );
    if lod1_indices.is_empty() || lod1_indices.len() >= indices.len() {
        return None;
    }
    Some(
        lod1_indices
            .iter()
            .map(|&i| unique_vertices[i as usize])
            .collect(),
    )
}

/// [`lod1_vertices`], uploaded.
#[cfg(not(target_arch = "wasm32"))]
fn build_lod1(
    device: &wgpu::Device,
    unique_vertices: &[crate::gpu_types::Vertex],
    indices: &[u32],
    source: &str,
) -> Option<(Arc<wgpu::Buffer>, u32)> {
    let lod_flat = lod1_vertices(unique_vertices, indices)?;
    let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(&format!("LOD1 VBuf: {source}")),
        contents: bytemuck::cast_slice(&crate::gpu_types::pack_vertices(&lod_flat)),
        usage: wgpu::BufferUsages::VERTEX,
    });
    Some((Arc::new(buf), lod_flat.len() as u32))
}

impl Mesh {
    /// Creates a new `Mesh` component.
    /// `vertex_count` and `bounds` are computed from the `vertices` array automatically.
    /// For an empty mesh on an error path, use `Mesh::empty()`.
    // WASM: meshopt LOD üretimi native-only cfg'li — `device` ve `mut`'lar orada
    // kullanılmadığından hedefli allow (native lint gücü korunur).
    #[cfg_attr(target_arch = "wasm32", allow(unused_variables, unused_mut))]
    ///
    /// `vbuf` holds `vertices` packed for the GPU ([`pack_vertices`](crate::gpu_types::pack_vertices)),
    /// as every mesh buffer does: the pipelines read [`GpuVertex`](crate::gpu_types::GpuVertex)s.
    /// [`Mesh::from_vertices`] makes the buffer itself.
    pub fn new(
        device: &wgpu::Device,
        vbuf: Arc<wgpu::Buffer>,
        vertices: &[crate::gpu_types::Vertex],
        center_offset: Vec3,
        source: String,
    ) -> Self {
        debug_assert!(
            !vertices.is_empty(),
            "Kullanım hatası: Normal kullanımlarda vertices boş olamaz. Boş (fallback) mesh için Mesh::empty() kullanın."
        );
        let vertex_count = vertices.len() as u32;
        // The buffer holds the vertices packed (`GpuVertex`): one built from `cast_slice(vertices)` —
        // what every caller wrote until 2026-11-18 — is 104 bytes a vertex and is read as garbage.
        debug_assert_eq!(
            vertex_count as usize * std::mem::size_of::<crate::gpu_types::GpuVertex>(),
            vbuf.size() as usize,
            "`{source}`: its vertex buffer is not `gpu_types::pack_vertices(vertices)`"
        );
        let bounds = gizmo_math::Aabb::from_points(vertices.iter().map(|v| v.position));
        let cpu_vertices: Arc<Vec<Vec3>> =
            Arc::new(vertices.iter().map(|v| Vec3::from(v.position)).collect());
        let closed = triangles_close(&cpu_vertices);
        let cpu_lightmap = lightmap_corners(vertices);

        let mut lod_vbufs = Vec::new();
        let mut lod_vertex_counts = Vec::new();

        // A flat triangle list: every three vertices are one triangle, so remapping recovers the
        // shared corners and the simplifier sees real topology. (`new_indexed` does not come
        // through here: `PreparedMesh::indexed` has the topology already.)
        #[cfg(not(target_arch = "wasm32"))]
        if vertex_count as usize > LOD_MIN_CORNERS {
            let (unique_count, indices) = meshopt::generate_vertex_remap(vertices, None);
            let mut unique_vertices = vec![crate::gpu_types::Vertex::default(); unique_count];
            for (i, &new_idx) in indices.iter().enumerate() {
                unique_vertices[new_idx as usize] = vertices[i];
            }
            if let Some((buf, count)) = build_lod1(device, &unique_vertices, &indices, &source) {
                lod_vbufs.push(buf);
                lod_vertex_counts.push(count);
            }
        }

        Self {
            vbuf,
            vertex_count,
            compact: false,
            ibuf: None,
            index_count: 0,
            index_format: wgpu::IndexFormat::Uint32,
            center_offset,
            source,
            bounds,
            cpu_vertices,
            cpu_lightmap,
            uv_per_metre: uv_per_metre_of(vertices, None),
            lod_first_vertices: vec![0; lod_vbufs.len()],
            lod_vbufs,
            lod_vertex_counts,
            closed,
            first_vertex: 0,
            first_index: 0,
            shadow_first_index: None,
            coarser: Arc::default(),
            leases: None,
        }
    }

    /// A flat triangle list in one vertex buffer of its own, with none of the analysis an upload
    /// that lives for a frame never pays back: no index buffer, no closedness test (`closed` is
    /// false), no LOD. What a [`MeshData::changing`](crate::components::MeshData::changing) is
    /// uploaded as.
    pub fn new_changing(
        device: &wgpu::Device,
        vertices: &[crate::gpu_types::Vertex],
        source: String,
    ) -> Self {
        PreparedMesh::flat(vertices, false).upload(device, Vec3::ZERO, source)
    }

    /// Like [`Mesh::new`], but it **deduplicates** the vertices and builds an index buffer as
    /// well, and creates the vertex buffer itself (the caller does not hand in a ready `vbuf`).
    ///
    /// The engine's deduplication machinery already existed and its output was being thrown
    /// away: above 20000 vertices [`Mesh::new`] calls `meshopt::generate_vertex_remap` to build
    /// LODs, produces an index array, and then expands `unique_vertices[idx]` back into a flat
    /// array ("the Gizmo renderer expects flat"). A cube's 36 vertices become 8, and a glTF
    /// scene's shared corners fall to as few as the number of adjacent triangles — both as
    /// upload bandwidth and as vertex-shader invocations.
    ///
    /// **Callable on every target.** `meshopt` is native-only, so there is no deduplication on
    /// WASM: the mesh stays flat and `ibuf` comes back `None`. That is NOT a burden on the
    /// caller — the draw path already carries both cases (`record_draw`), so the `cfg` branch
    /// happens once here rather than at every call site.
    pub fn new_indexed(
        device: &wgpu::Device,
        vertices: &[crate::gpu_types::Vertex],
        center_offset: Vec3,
        source: String,
    ) -> Self {
        PreparedMesh::welded(vertices).upload(device, center_offset, source)
    }

    /// The triangle list a lightmap bake reads — positions, normals and the second UV set — or
    /// `None` for a mesh with no second UV set ([`Self::cpu_lightmap`]).
    #[must_use]
    pub fn lightmap_vertices(&self) -> Option<Vec<crate::gpu_types::Vertex>> {
        let corners = self.cpu_lightmap.as_ref()?;
        Some(
            self.cpu_vertices
                .iter()
                .zip(corners.iter())
                .map(|(p, c)| crate::gpu_types::Vertex {
                    position: p.to_array(),
                    normal: c.normal,
                    lightmap_uv: c.lightmap_uv,
                    ..Default::default()
                })
                .collect(),
        )
    }

    /// Creates an empty placeholder Mesh with 0 vertices, so that the engine does not crash
    /// when a file fails to load.
    pub fn empty(vbuf: Arc<wgpu::Buffer>, source: String) -> Self {
        Self {
            vbuf,
            vertex_count: 0,
            compact: false,
            ibuf: None,
            index_count: 0,
            index_format: wgpu::IndexFormat::Uint32,
            center_offset: Vec3::ZERO,
            source,
            bounds: gizmo_math::Aabb::empty(),
            cpu_vertices: Arc::new(Vec::new()),
            cpu_lightmap: None,
            uv_per_metre: 0.0,
            lod_vbufs: Vec::new(),
            lod_vertex_counts: Vec::new(),
            closed: false,
            first_vertex: 0,
            first_index: 0,
            lod_first_vertices: Vec::new(),
            shadow_first_index: None,
            coarser: Arc::default(),
            leases: None,
        }
    }

    /// Builds a mesh from arbitrary (triangle-list) vertex data — it creates the vertex buffer
    /// and hands it to [`Mesh::new`]. A shortcut for procedural geometry (streamline ribbons,
    /// debug drawing), so the caller does not have to deal with wgpu buffer details.
    pub fn from_vertices(
        device: &wgpu::Device,
        vertices: &[crate::gpu_types::Vertex],
        source: impl Into<String>,
    ) -> Self {
        use wgpu::util::DeviceExt;
        let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ProcMesh VBuf"),
            contents: bytemuck::cast_slice(&crate::gpu_types::pack_vertices(vertices)),
            // COPY_DST → içerik her frame güncellenebilir (bkz `update_vertices`).
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });
        Mesh::new(device, Arc::new(vbuf), vertices, Vec3::ZERO, source.into())
    }

    /// Updates the CONTENTS of the vertex buffer in place (same vertex count;
    /// position/colour/uv may change). For procedural or animated geometry — it can be written
    /// every frame without rebuilding the mesh. The buffer must have been created with
    /// `COPY_DST` (`from_vertices` does) and the vertex count must NOT change. Note:
    /// `bounds`/`vertex_count` are not updated (the position range is expected to stay the same)
    /// and above 20000 vertices the LOD buffers are not updated.
    pub fn update_vertices(&self, queue: &wgpu::Queue, vertices: &[crate::gpu_types::Vertex]) {
        debug_assert!(
            !self.compact,
            "a compact mesh's buffer is not written again"
        );
        let packed = crate::gpu_types::pack_vertices(vertices);
        let bytes: &[u8] = bytemuck::cast_slice(&packed);
        // Within this mesh's own vertices: in a shared buffer, past them is another mesh.
        debug_assert!(vertices.len() <= self.vertex_count as usize);
        let offset = u64::from(self.first_vertex)
            * std::mem::size_of::<crate::gpu_types::GpuVertex>() as u64;
        debug_assert!(offset + bytes.len() as u64 <= self.vbuf.size());
        queue.write_buffer(&self.vbuf, offset, bytes);
    }

    /// [`Self::from_vertices`] — the same mesh, LOD and all — with its vertices placed in `arena`.
    // The LOD is native-only (meshopt), and with it what the `mut`s are for.
    #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
    pub(crate) fn triangle_list_in(
        arena: &crate::mesh_arena::MeshArena,
        vertices: &[crate::gpu_types::Vertex],
        center_offset: Vec3,
        source: String,
    ) -> Self {
        let placed = arena.place_vertices(vertices);
        let mut leases = vec![placed.lease];
        // The triangle-list LOD from `Mesh::new` would make a buffer of its own: built
        // here instead, into the arena.
        let mut mesh = Self::assemble(placed.buffer, vertices, center_offset, source, true);
        mesh.first_vertex = placed.first;
        #[cfg(not(target_arch = "wasm32"))]
        if vertices.len() > LOD_MIN_CORNERS {
            let (unique_count, indices) = meshopt::generate_vertex_remap(vertices, None);
            let mut unique_vertices = vec![crate::gpu_types::Vertex::default(); unique_count];
            for (i, &new_idx) in indices.iter().enumerate() {
                unique_vertices[new_idx as usize] = vertices[i];
            }
            if let Some(lod) = lod1_vertices(&unique_vertices, &indices) {
                let placed = arena.place_vertices(&lod);
                mesh.lod_vbufs.push(placed.buffer);
                mesh.lod_vertex_counts.push(lod.len() as u32);
                mesh.lod_first_vertices.push(placed.first);
                leases.push(placed.lease);
            }
        }
        mesh.leases = Some(leases.into());
        mesh
    }

    /// [`Self::new_indexed`] with its vertices and indices placed in `arena`, the indices 32-bit.
    pub(crate) fn indexed_in(
        arena: &crate::mesh_arena::MeshArena,
        vertices: &[crate::gpu_types::Vertex],
        center_offset: Vec3,
        source: String,
    ) -> Self {
        // No deduplication without meshopt: a triangle list, as `new_indexed` falls back to.
        #[cfg(target_arch = "wasm32")]
        {
            let mut mesh = Self::triangle_list_in(arena, vertices, center_offset, source);
            mesh.center_offset = center_offset;
            mesh
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (unique_count, indices) = meshopt::generate_vertex_remap(vertices, None);
            let mut unique_vertices = vec![crate::gpu_types::Vertex::default(); unique_count];
            for (i, &new_idx) in indices.iter().enumerate() {
                unique_vertices[new_idx as usize] = vertices[i];
            }
            let placed_vertices = arena.place_vertices(&unique_vertices);
            // Both windings in one piece of the arena: the mirrored copy follows the mesh's own.
            // The shadow maps' list after them.
            let shadow = shadow_indices::shadow_indices(&unique_vertices, &indices);
            let mut all = wound_both_ways(&indices);
            all.extend(shadow.iter().flatten());
            let placed_indices = arena.place_indices(&all);
            let mut mesh = Self::assemble(
                placed_vertices.buffer,
                &unique_vertices,
                center_offset,
                source,
                false,
            );
            mesh.first_vertex = placed_vertices.first;
            mesh.ibuf = Some(placed_indices.buffer);
            mesh.first_index = placed_indices.first;
            mesh.index_count = indices.len() as u32;
            mesh.shadow_first_index = shadow.map(|_| mesh.first_index + 2 * mesh.index_count);
            mesh.index_format = wgpu::IndexFormat::Uint32;
            let mut leases = vec![placed_vertices.lease, placed_indices.lease];
            if indices.len() > LOD_MIN_CORNERS {
                if let Some(lod) = lod1_vertices(&unique_vertices, &indices) {
                    let placed = arena.place_vertices(&lod);
                    mesh.lod_vbufs.push(placed.buffer);
                    mesh.lod_vertex_counts.push(lod.len() as u32);
                    mesh.lod_first_vertices.push(placed.first);
                    leases.push(placed.lease);
                }
            }
            // As `new_indexed`: the CPU copy is the original triangle list.
            mesh.cpu_vertices = Arc::new(vertices.iter().map(|v| Vec3::from(v.position)).collect());
            mesh.cpu_lightmap = lightmap_corners(vertices);
            mesh.closed = triangles_close(&mesh.cpu_vertices);
            mesh.leases = Some(leases.into());
            mesh
        }
    }

    /// The CPU-side facts of a mesh over `vbuf` — bounds, the triangle-list copy, the lightmap
    /// corners, whether it closes — with no LOD and nothing placed: what both arena constructors
    /// start from. `triangles` says whether `vertices` is a triangle list (and so whether `closed`
    /// can be worked out from it here).
    fn assemble(
        vbuf: Arc<wgpu::Buffer>,
        vertices: &[crate::gpu_types::Vertex],
        center_offset: Vec3,
        source: String,
        triangles: bool,
    ) -> Self {
        let cpu_vertices: Arc<Vec<Vec3>> =
            Arc::new(vertices.iter().map(|v| Vec3::from(v.position)).collect());
        Self {
            vbuf,
            vertex_count: vertices.len() as u32,
            compact: false,
            ibuf: None,
            index_count: 0,
            index_format: wgpu::IndexFormat::Uint32,
            center_offset,
            source,
            bounds: gizmo_math::Aabb::from_points(vertices.iter().map(|v| v.position)),
            closed: triangles && triangles_close(&cpu_vertices),
            cpu_vertices,
            cpu_lightmap: lightmap_corners(vertices),
            uv_per_metre: match triangles {
                true => uv_per_metre_of(vertices, None),
                false => 0.0,
            },
            lod_vbufs: Vec::new(),
            lod_vertex_counts: Vec::new(),
            lod_first_vertices: Vec::new(),
            first_vertex: 0,
            first_index: 0,
            shadow_first_index: None,
            coarser: Arc::default(),
            leases: None,
        }
    }
}

impl Mesh {
    /// Where, in [`ibuf`](Self::ibuf), this mesh's triangles start again wound the other way:
    /// [`index_count`](Self::index_count) indices from there draw the mesh for an instance its
    /// transform mirrors (a negative scale). Meaningless while `ibuf` is `None` — a mesh without
    /// indices is drawn mirrored through
    /// [`MeshArena::reversed_triangles`](crate::mesh_arena::MeshArena::reversed_triangles).
    #[must_use]
    pub fn mirrored_indices(&self) -> u32 {
        self.first_index + self.index_count
    }
}

/// `indices` — whole triangles — and after them the same triangles wound the other way: what a
/// mesh's index buffer holds (see [`Mesh::index_count`]).
pub(crate) fn wound_both_ways<T: Copy>(indices: &[T]) -> Vec<T> {
    let mut both = Vec::with_capacity(indices.len() * 2);
    both.extend_from_slice(indices);
    let triangles = indices.as_chunks::<3>().0;
    both.extend(triangles.iter().flat_map(|t| [t[0], t[2], t[1]]));
    both
}

/// The ECS component saying an entity is a Mesh that can be drawn, and how it is drawn.
///
/// The doc above this said "it carries no fields" for as long as it had them, and the stale
/// sentence had a cost: the two fields below are edited in the inspector's "Mesh Renderer"
/// section, and nothing registered the component for save/load, so every artist decision here
/// was lost on the next reopen — silently, because an unregistered component is simply not
/// written. That is why this derives `Serialize`; `full_scene_registry` is where it is claimed.
///
/// `#[serde(default)]` because the defaults are the pre-existing behaviour rather than zero:
/// a scene written before a field existed loads as "no LOD bias, casts shadows", not as a
/// `lod_bias` of 0.0.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MeshRenderer {
    /// Scales the distance used to pick a level of detail.
    ///
    /// Above 1.0 holds the higher-detail mesh further out, below 1.0 switches down sooner — the
    /// convention every engine with this knob uses, because the number reads as "how much quality
    /// this object is worth". Applied as a division: [`effective_lod_distance`].
    ///
    /// Per-object because that is the only place it means anything: a global multiplier is a
    /// quality setting, and the thing an artist wants is "this hero prop stays sharp, that fence
    /// does not".
    pub lod_bias: f32,
    /// Whether this object casts a shadow, and whether it is drawn at all.
    ///
    /// Per-object rather than per-material, which is where the engine used to decide it: shadow
    /// casting fell out of the material's routing (unlit/skybox/grid were excluded and everything
    /// else cast), so two crates sharing one material could not differ. A light fixture's glowing
    /// panel and the wall behind it often want opposite answers.
    pub shadows: ShadowCasting,
    /// Whether shadows fall on this object — the receiving half that [`shadows`](Self::shadows)
    /// does not cover. `false` keeps it lit wherever its light reaches: a lamp's own shade, a
    /// character that must stay readable, a HUD-like object placed in the world. The sun's
    /// cascades, the point-light cube and contact shadows all skip it. `true` by default.
    pub receives_shadows: bool,
    /// Where a blended draw goes among the other blended draws — three.js's `Object3D.renderOrder`. The
    /// transparent (and the [`on_top`](crate::components::Material::on_top)) draws are painted lowest order
    /// first and, within one order, back to front; 0 by default, so an object that does not set it is
    /// sorted by distance alone, as before. A water surface drawn after the ripples floating on it (which a
    /// distance sort cannot promise: the plane's centre is the map's) is the use. An opaque draw ignores
    /// it: the depth buffer decides.
    pub render_order: i32,
    /// Cut away above this world height: the part of the object above it is not drawn, nor its shadow
    /// (three.js's `material.clippingPlanes` with a downward plane and `clipShadows`). What shows through the
    /// open top — the inside of its walls — is lit as a surface facing up, a little darker, glowing faintly
    /// (Aevum's construction sites, whose walls rise course by course, cap it so). A clipped object is drawn
    /// double-sided and through the discarding passes. `None`, the default, cuts nothing.
    ///
    /// Honoured by the engine's lit, unlit and baked-lit surfaces and a game's `SurfaceMaterial`; a game's own
    /// pipeline (`CustomMaterial`) reads it from the instance's `texture.zw` itself.
    pub clip_above: Option<f32>,
    /// Darkened by the [fog of war](crate::fog_of_war) where it stands. `false` keeps the object as lit as it
    /// is wherever the player's sight does not reach: what a three.js strategy game leaves unpatched — its
    /// water, its buildings, units and resources, its markers — while the ground and what grows on it are
    /// darkened. `true` by default, so a world without exemptions is darkened as a whole.
    ///
    /// Honoured by every surface the engine draws and a game's `SurfaceMaterial` and `CustomMaterial`; a
    /// blended draw is exempt over the share of the pixel it covers.
    pub fog_of_war: bool,
    /// How far the wind moves it, metres: cloth, a flag, leaves. 0 (the default) is rigid.
    ///
    /// Under a [`Wind`](crate::frame_uniforms::Wind) (`Renderer::set_wind`) each vertex is carried
    /// out along its normal and a little down the wind, by ripples that run down the wind, as far
    /// as this times the vertex's weight — its colour's alpha, which is 1 unless the mesh was
    /// painted: 0 pins a vertex (a sail's edge on its yard, a leaf's stem). In every pass, so the
    /// shadow sways with it; its box is widened by twice this for culling. Stored in 5 mm steps,
    /// to ten metres. Lit surfaces only (`Pbr`, a game's `CustomSurface`).
    pub sway: f32,
}

/// What an object contributes to the shadow maps and to the picture.
///
/// The third state is not a curiosity: a low-poly stand-in that casts for an expensive mesh, or a
/// blocker that shapes a light without appearing, both need "cast but do not draw". It is the
/// prototype's `On / Off / Only`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ShadowCasting {
    /// Drawn, and casts. The default, and what every object did before this existed.
    #[default]
    On,
    /// Drawn, casts nothing.
    Off,
    /// Casts, but is not drawn.
    Only,
}

impl ShadowCasting {
    /// Does this object go into the shadow maps?
    pub fn casts(self) -> bool {
        matches!(self, Self::On | Self::Only)
    }

    /// Does this object go into the camera's picture?
    pub fn visible(self) -> bool {
        matches!(self, Self::On | Self::Off)
    }
}

impl MeshRenderer {
    /// The default render settings: no LOD bias, casting and receiving shadows.
    pub fn new() -> Self {
        Self {
            lod_bias: 1.0,
            shadows: ShadowCasting::On,
            receives_shadows: true,
            render_order: 0,
            clip_above: None,
            fog_of_war: true,
            sway: 0.0,
        }
    }

    /// Builder form: `MeshRenderer::new().with_sway(0.3)` — see [`sway`](Self::sway).
    pub fn with_sway(mut self, metres: f32) -> Self {
        self.sway = metres.max(0.0);
        self
    }

    /// Builder form: `MeshRenderer::new().with_lod_bias(2.0)`.
    pub fn with_lod_bias(mut self, bias: f32) -> Self {
        self.lod_bias = bias;
        self
    }

    /// Builder form: `MeshRenderer::new().with_shadows(ShadowCasting::Only)`.
    pub fn with_shadows(mut self, shadows: ShadowCasting) -> Self {
        self.shadows = shadows;
        self
    }

    /// Builder form: `MeshRenderer::new().with_render_order(1)` — see [`render_order`](Self::render_order).
    pub fn with_render_order(mut self, order: i32) -> Self {
        self.render_order = order;
        self
    }

    /// Builder form: `MeshRenderer::new().with_fog_of_war(false)` — see [`fog_of_war`](Self::fog_of_war).
    pub fn with_fog_of_war(mut self, darkened: bool) -> Self {
        self.fog_of_war = darkened;
        self
    }

    /// Builder form: `MeshRenderer::new().with_clip_above(Some(2.0))` — see [`clip_above`](Self::clip_above).
    pub fn with_clip_above(mut self, height: Option<f32>) -> Self {
        self.clip_above = height;
        self
    }

    /// Builder form: `MeshRenderer::new().with_receives_shadows(false)` — see
    /// [`receives_shadows`](Self::receives_shadows).
    pub fn with_receives_shadows(mut self, receives: bool) -> Self {
        self.receives_shadows = receives;
        self
    }
}

/// The distance a LOD decision should be made against, given an object's bias.
///
/// `bias > 1` divides the distance down, so the object behaves as if it were nearer and keeps its
/// higher-detail mesh further out; `bias < 1` does the reverse. One function rather than the
/// division written at each call site, because the two render paths pick LODs by completely
/// different mechanisms (the editor by `LodGroup`, the engine by a mesh's flattened `lod_vbufs`)
/// and the only thing they must agree on is what the number means.
///
/// A non-finite or non-positive bias is ignored rather than obeyed: zero would divide by zero and
/// a negative would invert the whole scale, and neither is a thing a user meant to ask for.
pub fn effective_lod_distance(distance: f32, bias: f32) -> f32 {
    if bias.is_finite() && bias > 0.0 {
        distance / bias
    } else {
        distance
    }
}

impl Default for MeshRenderer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod lod_bias_tests {
    use super::effective_lod_distance;

    /// The direction of the knob, which is the only thing a user can get wrong about it.
    #[test]
    fn a_higher_bias_holds_detail_further_out() {
        // Twice the bias means the object is treated as half as far away, so a LOD boundary at
        // 50 m is not crossed until 100 m.
        assert_eq!(effective_lod_distance(100.0, 2.0), 50.0);
        assert_eq!(effective_lod_distance(100.0, 0.5), 200.0);
        assert_eq!(effective_lod_distance(100.0, 1.0), 100.0, "1.0 is a no-op");
    }

    /// Values that cannot mean anything are ignored rather than obeyed.
    ///
    /// Zero would divide by zero — `inf` distance, everything culled to the coarsest level or
    /// dropped entirely — and a negative would invert the scale so that moving away increased
    /// detail. Both are typos, not requests.
    #[test]
    fn a_bias_that_cannot_mean_anything_is_ignored() {
        assert_eq!(effective_lod_distance(100.0, 0.0), 100.0);
        assert_eq!(effective_lod_distance(100.0, -2.0), 100.0);
        assert_eq!(effective_lod_distance(100.0, f32::NAN), 100.0);
        assert_eq!(effective_lod_distance(100.0, f32::INFINITY), 100.0);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod lod_tests {
    use super::*;
    use crate::gpu_types::Vertex;

    /// A UV sphere of radius 1 as a flat triangle list, its corners shared the way an importer's
    /// are — and remapped as `new_indexed` remaps it.
    fn sphere(rings: usize, segments: usize) -> (Vec<Vertex>, Vec<u32>) {
        let point = |r: usize, s: usize| {
            let theta = std::f32::consts::PI * r as f32 / rings as f32;
            let phi = std::f32::consts::TAU * (s % segments) as f32 / segments as f32;
            Vertex {
                position: [
                    theta.sin() * phi.cos(),
                    theta.cos(),
                    theta.sin() * phi.sin(),
                ],
                ..Default::default()
            }
        };
        let mut flat = Vec::new();
        for r in 0..rings {
            for s in 0..segments {
                let (a, b, c, d) = (
                    point(r, s),
                    point(r + 1, s),
                    point(r + 1, s + 1),
                    point(r, s + 1),
                );
                flat.extend([a, b, c, a, c, d]);
            }
        }
        let (unique_count, indices) = meshopt::generate_vertex_remap(&flat, None);
        let mut unique = vec![Vertex::default(); unique_count];
        for (i, &u) in indices.iter().enumerate() {
            unique[u as usize] = flat[i];
        }
        (unique, indices)
    }

    fn area(flat: &[Vertex]) -> f32 {
        flat.as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let [a, b, c] = [t[0].position, t[1].position, t[2].position].map(Vec3::from);
                (b - a).cross(c - a).length() * 0.5
            })
            .sum()
    }

    /// The engine's own indexed sphere gets a LOD now: 20 736 corners is past the gate. It used
    /// to get none — the gate counted its 3 575 unique vertices, a number that measures sharing,
    /// not detail — while the same sphere built flat got one.
    #[test]
    #[ignore = "needs a GPU adapter"]
    fn an_indexed_sphere_past_the_gate_gets_a_lod() {
        let _gpu = crate::test_gpu::gpu_lock();
        let Some((device, _queue)) = pollster::block_on(crate::test_gpu::headless_device()) else {
            eprintln!("skipping: no usable GPU adapter");
            return;
        };
        let sphere = crate::asset::AssetManager::create_sphere(&device, 1.0, 48, 72);
        assert!(sphere.ibuf.is_some(), "the primitive is indexed");
        assert!(
            sphere.index_count as usize > LOD_MIN_CORNERS,
            "{} corners",
            sphere.index_count
        );
        assert_eq!(
            sphere.lod_vbufs.len(),
            1,
            "an indexed mesh past the gate has a LOD1"
        );
        assert!(
            sphere.lod_vertex_counts[0] <= sphere.index_count / 2 + 3
                && sphere.lod_vertex_counts[0].is_multiple_of(3),
            "about half the corners, whole triangles: {} of {}",
            sphere.lod_vertex_counts[0],
            sphere.index_count
        );
        let small = crate::asset::AssetManager::create_sphere(&device, 1.0, 16, 24);
        assert!(small.lod_vbufs.is_empty(), "under the gate, none");
    }

    /// LOD1 from the real topology keeps the surface — its triangles still cover a sphere's area
    /// (4π) — while halving the corners. Taking the unique vertex array as a triangle list, which
    /// is what an indexed mesh's LOD used to be built from, covers almost nothing.
    #[test]
    fn lod1_from_the_indices_keeps_the_surface() {
        let (unique, indices) = sphere(48, 72);
        assert!(
            indices.len() > LOD_MIN_CORNERS,
            "a mesh this size gets a LOD"
        );
        let lod = lod1_vertices(&unique, &indices).expect("the simplifier removes something");
        assert!(
            lod.len() <= indices.len() / 2 + 3,
            "about half the corners: {} of {}",
            lod.len(),
            indices.len()
        );
        let full = std::f32::consts::PI * 4.0;
        let kept = area(&lod);
        assert!(
            (kept - full).abs() < 0.15 * full,
            "LOD1 covers the sphere: area {kept:.2} against {full:.2}"
        );
        let nonsense = area(&unique[..unique.len() / 3 * 3]);
        assert!(
            nonsense < 0.2 * full,
            "the old reading of the unique array covers next to nothing: {nonsense:.2}"
        );
    }
}

#[cfg(test)]
mod closed_tests {
    use super::triangles_close;
    use gizmo_math::Vec3;

    fn positions(vertices: &[crate::gpu_types::Vertex]) -> Vec<Vec3> {
        vertices.iter().map(|v| Vec3::from(v.position)).collect()
    }

    /// A unit cube as a triangle list, each face its own four corners as a mesh with normals has
    /// them, wound outwards; `skip` leaves one face out.
    fn cube(skip: Option<usize>) -> Vec<Vec3> {
        let p = |x: f32, y: f32, z: f32| Vec3::new(x, y, z);
        let faces = [
            [
                p(1., -1., -1.),
                p(-1., -1., -1.),
                p(-1., 1., -1.),
                p(1., 1., -1.),
            ],
            [
                p(-1., -1., 1.),
                p(1., -1., 1.),
                p(1., 1., 1.),
                p(-1., 1., 1.),
            ],
            [
                p(-1., -1., -1.),
                p(1., -1., -1.),
                p(1., -1., 1.),
                p(-1., -1., 1.),
            ],
            [
                p(-1., 1., 1.),
                p(1., 1., 1.),
                p(1., 1., -1.),
                p(-1., 1., -1.),
            ],
            [
                p(-1., -1., -1.),
                p(-1., -1., 1.),
                p(-1., 1., 1.),
                p(-1., 1., -1.),
            ],
            [
                p(1., -1., 1.),
                p(1., -1., -1.),
                p(1., 1., -1.),
                p(1., 1., 1.),
            ],
        ];
        faces
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != skip)
            .flat_map(|(_, [a, b, c, d])| [*a, *b, *c, *a, *c, *d])
            .collect()
    }

    /// The rule by its words: every directed edge as often as its reverse, counted in a map.
    fn closes_by_counting(positions: &[Vec3]) -> bool {
        let mut runs = std::collections::HashMap::new();
        for t in positions.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|i| t[i].to_array().map(|x| x as i32));
            if a != b && b != c && c != a {
                for edge in [(a, b), (b, c), (c, a)] {
                    *runs.entry(edge).or_insert(0) += 1;
                }
            }
        }
        !runs.is_empty() && runs.iter().all(|(&(a, b), n)| runs.get(&(b, a)) == Some(n))
    }

    /// Triangles thrown between a few places, many of them sharing edges, some degenerate, and every other
    /// list made to close by the same triangles turned round, in another order: the answer is the count's.
    #[test]
    fn closing_is_every_edge_as_often_as_its_reverse() {
        let mut state = 7u32;
        let mut next = |n: u32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) % n
        };
        let mut seen = [0, 0];
        for case in 0..2000 {
            let count = 1 + next(12) as usize;
            let mut triangles: Vec<[Vec3; 3]> = (0..count)
                .map(|_| {
                    [(); 3].map(|()| Vec3::new(next(2) as f32, next(2) as f32, next(2) as f32))
                })
                .collect();
            if case % 2 == 0 {
                let back: Vec<_> = triangles
                    .iter()
                    .rev()
                    .map(|[a, b, c]| [*b, *a, *c])
                    .collect();
                triangles.extend(back);
                if case % 4 == 0 {
                    triangles.remove(next(triangles.len() as u32) as usize);
                }
            }
            let flat = triangles.concat();
            let closes = triangles_close(&flat);
            assert_eq!(closes, closes_by_counting(&flat), "{flat:?}");
            seen[usize::from(closes)] += 1;
        }
        assert!(seen[0] > 200 && seen[1] > 200, "{seen:?}");
    }

    fn noop() -> wgpu::Device {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::NOOP,
            backend_options: wgpu::BackendOptions {
                noop: wgpu::NoopBackendOptions {
                    enable: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("the noop adapter");
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("a noop device")
            .0
    }

    /// Meshes uploaded together are what each would be alone, at its own place in shared buffers — its
    /// detail level, its mirrored indices and its shadow ones too — one after another without a gap or
    /// an overlap; and what a device would not hold in one buffer goes into more.
    #[test]
    fn meshes_uploaded_together_are_what_each_is_alone() {
        use super::PreparedMesh;
        use crate::asset::pace::{at_once, Pace};
        let device = noop();
        let mut followed = crate::asset::AssetManager::sphere_data(1.0, 16, 24);
        for v in &mut followed {
            v.joint_weights[0] = 1.0;
        }
        let lists = [
            crate::asset::AssetManager::plane_subdivided_data(2.0, 3),
            // (Past `LOD_MIN_CORNERS`: with coarser index lists.)
            crate::asset::AssetManager::plane_subdivided_data(5.0, 90),
            // (Skinned: with them too.)
            followed,
            crate::asset::AssetManager::plane_data(1.0),
        ];
        let prepared = || {
            let of = |(i, list): (usize, &Vec<_>)| (PreparedMesh::welded(list), format!("m{i}"));
            lists.iter().enumerate().map(of).collect::<Vec<_>>()
        };
        let shared = at_once(PreparedMesh::upload_together(
            &device,
            prepared(),
            &Pace::default(),
        ));
        let size = std::mem::size_of::<crate::gpu_types::GpuVertex>() as u64;
        let (mut vertex, mut index) = (0, 0);
        for (mesh, (alone, source)) in shared.iter().zip(prepared()) {
            let alone = alone.upload(&device, Vec3::ZERO, source.clone());
            assert_eq!(mesh.source, source);
            assert!(std::sync::Arc::ptr_eq(&mesh.vbuf, &shared[0].vbuf));
            assert_eq!(mesh.first_vertex, vertex);
            vertex += mesh.vertex_count;
            for (at, count) in mesh.lod_first_vertices.iter().zip(&mesh.lod_vertex_counts) {
                assert_eq!(*at, vertex);
                vertex += count;
            }
            assert_eq!(mesh.lod_vertex_counts, alone.lod_vertex_counts);
            assert_eq!(mesh.first_index, index);
            assert_eq!(
                (mesh.vertex_count, mesh.index_count, mesh.index_format),
                (alone.vertex_count, alone.index_count, alone.index_format)
            );
            assert_eq!(
                mesh.shadow_first_index.map(|i| i - mesh.first_index),
                alone.shadow_first_index
            );
            index += mesh.index_count
                * if mesh.shadow_first_index.is_some() {
                    3
                } else {
                    2
                };
            for (level, alone) in mesh.coarser.iter().zip(&*alone.coarser) {
                assert_eq!(level.first_index, index);
                assert_eq!(level.first_index - mesh.first_index, alone.first_index);
                assert_eq!(level.index_count, alone.index_count);
                index += level.index_count;
            }
            for level in mesh.coarser.iter() {
                assert_eq!(level.mirrored_index, index, "and wound the other way");
                index += level.index_count;
            }
            assert_eq!(mesh.coarser.len(), alone.coarser.len());
            assert_eq!((mesh.bounds, mesh.closed), (alone.bounds, alone.closed));
            assert_eq!(mesh.cpu_vertices, alone.cpu_vertices);
        }
        #[cfg(not(target_arch = "wasm32"))]
        assert!(
            shared[1..3].iter().all(|m| !m.coarser.is_empty()),
            "coarser lists are among them"
        );
        assert_eq!(u64::from(vertex) * size, shared[0].vbuf.size());

        let split = at_once(PreparedMesh::upload_within(
            &device,
            prepared(),
            shared[0].vbuf.size() - 1,
            &Pace::default(),
        ));
        assert_eq!(split.len(), 4);
        assert!(split
            .iter()
            .any(|m| !std::sync::Arc::ptr_eq(&m.vbuf, &split[0].vbuf)));
        assert_eq!(split[3].source, "m3", "in the order they came");
    }

    /// A mesh with a second UV set keeps it, with its normals, in the order of its triangle list —
    /// on the flat path and the indexed one, which hands the GPU deduplicated corners — and gives
    /// back the vertices a lightmap bake reads. A mesh without one keeps nothing.
    #[test]
    fn a_mesh_with_a_second_uv_set_keeps_it_for_baking() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::NOOP,
            backend_options: wgpu::BackendOptions {
                noop: wgpu::NoopBackendOptions {
                    enable: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("the noop adapter");
        let (device, _queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("a noop device");

        use super::Mesh;
        let mut vertices = crate::asset::AssetManager::plane_subdivided_data(2.0, 3);
        for (i, v) in vertices.iter_mut().enumerate() {
            v.lightmap_uv = [v.tex_coords[0] * 0.5, 0.25 + i as f32 * 1e-3];
        }
        let flat = Mesh::from_vertices(&device, &vertices, "flat");
        let indexed = Mesh::new_indexed(&device, &vertices, Vec3::ZERO, "indexed".into());
        for mesh in [&flat, &indexed] {
            let back = mesh.lightmap_vertices().expect("a second UV set");
            assert_eq!(back.len(), vertices.len(), "{}", mesh.source);
            for (b, v) in back.iter().zip(&vertices) {
                assert_eq!(
                    (b.position, b.normal, b.lightmap_uv),
                    (v.position, v.normal, v.lightmap_uv),
                    "{}",
                    mesh.source
                );
            }
        }
        let plain = crate::asset::AssetManager::plane_data(2.0);
        assert!(Mesh::from_vertices(&device, &plain, "plain")
            .cpu_lightmap
            .is_none());
        assert!(
            Mesh::new_indexed(&device, &plain, Vec3::ZERO, "plain".into())
                .lightmap_vertices()
                .is_none()
        );
    }

    /// The engine's solids close and its flat shapes do not; a cube closes with its corners split
    /// per face, and stops closing with a face gone.
    #[test]
    fn solids_close_and_sheets_do_not() {
        use crate::asset::AssetManager;
        assert!(triangles_close(&cube(None)), "a cube");
        for face in 0..6 {
            assert!(
                !triangles_close(&cube(Some(face))),
                "a cube without face {face}"
            );
        }
        assert!(
            triangles_close(&positions(&AssetManager::sphere_data(1.0, 16, 24))),
            "a sphere"
        );
        for latitudes in [4, 7, 8] {
            assert!(
                triangles_close(&positions(&AssetManager::capsule_data(
                    0.5, 1.0, latitudes, 16
                ))),
                "a capsule of {latitudes}"
            );
        }
        assert!(
            triangles_close(&positions(&AssetManager::cylinder_data(0.5, 1.0, 12))),
            "a cylinder"
        );
        assert!(
            triangles_close(&positions(&AssetManager::cone_data(0.5, 1.0, 12))),
            "a cone"
        );
        assert!(
            !triangles_close(&positions(&AssetManager::plane_data(2.0))),
            "a plane"
        );
        assert!(
            !triangles_close(&positions(&AssetManager::plane_subdivided_data(2.0, 4))),
            "a subdivided plane"
        );
        assert!(
            !triangles_close(&positions(&AssetManager::circle_data(1.0, 12))),
            "a disc"
        );
    }

    /// A sheet drawn as two layers wound opposite ways closes — and casting it from its front faces
    /// is right, since the layer turned to the light is the one drawn. A sheet with one triangle
    /// turned over does not, nor does anything empty, ragged or degenerate.
    #[test]
    fn two_layers_close_and_broken_lists_do_not() {
        let sheet: Vec<Vec3> = positions(&crate::asset::AssetManager::plane_data(2.0));
        let mut both = sheet.clone();
        both.extend(sheet.chunks(3).flat_map(|t| [t[0], t[2], t[1]]));
        assert!(triangles_close(&both), "a sheet and its reverse");
        let mut flipped = cube(None);
        flipped.swap(1, 2);
        assert!(
            !triangles_close(&flipped),
            "a cube with one triangle wound the wrong way"
        );
        assert!(!triangles_close(&[]), "nothing");
        assert!(
            !triangles_close(&cube(None)[..7]),
            "not a multiple of three"
        );
        assert!(
            !triangles_close(&[Vec3::ZERO; 6]),
            "only degenerate triangles"
        );
    }

    /// Every way a mesh is made answers: the engine's solids close through `new_indexed` (which hands
    /// its unique vertices to `Mesh::new` and works the answer out from its own triangle list) and
    /// through the flat `Mesh::new`, and its sheets do not.
    #[test]
    fn a_mesh_knows_whether_it_closes() {
        use crate::asset::AssetManager;
        let _gpu = crate::test_gpu::gpu_lock();
        let Some((device, _queue)) = pollster::block_on(crate::test_gpu::headless_device()) else {
            eprintln!("skipping: no GPU adapter");
            return;
        };
        assert!(AssetManager::create_cube(&device).closed, "a cube");
        assert!(
            AssetManager::create_sphere(&device, 1.0, 12, 16).closed,
            "a sphere"
        );
        assert!(!AssetManager::create_plane(&device, 2.0).closed, "a plane");
        let flat = super::Mesh::from_vertices(
            &device,
            &AssetManager::sphere_data(1.0, 12, 16),
            "flat sphere",
        );
        assert!(flat.closed, "a sphere made flat");
        let sheet =
            super::Mesh::from_vertices(&device, &AssetManager::plane_data(2.0), "flat plane");
        assert!(!sheet.closed, "a plane made flat");
    }

    /// Corners a float's rounding apart are one corner: a mesh whose shared corners came out of two
    /// computations a few ulps apart still closes.
    #[test]
    fn corners_a_rounding_apart_are_one() {
        let jittered: Vec<Vec3> = cube(None)
            .into_iter()
            .enumerate()
            .map(|(i, p)| p + Vec3::splat(if i % 2 == 0 { 1e-7 } else { -1e-7 }))
            .collect();
        assert!(triangles_close(&jittered));
    }
}
