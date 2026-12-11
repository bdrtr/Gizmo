//! [`MeshData`] — geometry as data, uploaded by the draw path.

use std::borrow::Cow;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gizmo_math::Vec2;

use crate::asset::AssetManager;
use crate::components::mesh::PreparedMesh;
use crate::gpu_types::{CompactVertex, Vertex};

/// A mesh that is still **data**: a triangle list — flat, or with
/// [indices](Self::with_indices) — the asset loader uploads the first frame its entity has no
/// [`Mesh`](crate::components::Mesh).
///
/// [`MeshSource`](gizmo_core::component::MeshSource) covers the built-in primitives and files;
/// anything else — an extrusion, a lathed vase, a terrain chunk a system just generated — needed
/// the `Device`, which an `on_enter` hook or a scheduled system does not have. This is the same
/// deferral for geometry made in code: build it anywhere, spawn it beside a material description
/// and a `MeshRenderer`, and it is drawn the next frame.
///
/// ```
/// use gizmo_math::Vec2;
/// use gizmo_renderer::components::MeshData;
///
/// let star: Vec<Vec2> = (0..10)
///     .map(|i| {
///         let a = i as f32 * std::f32::consts::TAU / 10.0;
///         let r = if i % 2 == 0 { 1.0 } else { 0.45 };
///         Vec2::new(a.cos() * r, a.sin() * r)
///     })
///     .collect();
/// let data = MeshData::extrude(&star, 0.3).expect("a star triangulates");
/// assert_eq!(data.vertices().len() % 3, 0);
/// ```
///
/// **Clones share one upload.** The vertices sit behind an `Arc`, and the loader keys its upload
/// on that allocation (and the indices'): a hundred entities spawned with clones of one
/// `MeshData` draw one vertex buffer, while two `MeshData` built separately are two uploads even if their vertices are equal
/// (comparing contents would cost more than the upload it saved).
///
/// **Saved with a scene**, vertices and all (decided 2026-11-14), and so carried through the
/// editor's Play/Stop snapshot too: an entity a game made from points and the game then destroyed
/// comes back with its geometry, and a level baked in code saves as what it is. A scene stores one
/// list per vertex channel and leaves out a channel every vertex holds at its default — see
/// `MeshDataFile` — so a plain extrusion is its positions, normals and UVs. What that costs the
/// editor, measured 2026-11-14 in release: a 59 400-vertex sphere takes 29 ms to capture into the
/// ▶ snapshot and 36 ms to restore at ⏹, about half a millisecond per thousand vertices.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(into = "MeshDataFile", try_from = "MeshDataFile")]
pub struct MeshData {
    vertices: Vertices,
    /// The triangles, three corners each, as places in `vertices`; `None` when `vertices` is the
    /// triangle list itself.
    indices: Option<Arc<[u32]>>,
    changing: bool,
    /// What [`prepared`](Self::prepared) worked out, until an upload takes it: the clones share one,
    /// as they share the upload.
    prepared: Arc<Mutex<Option<PreparedMesh>>>,
}

/// A mesh's vertices, shared by its clones.
#[derive(Clone, Debug)]
enum Vertices {
    Full(Arc<[Vertex]>),
    Compact(Arc<[CompactVertex]>),
}

/// What is wrong with `indices` as triangles of `vertices` vertices, if anything.
fn wrong_indices(indices: &[u32], vertices: usize) -> Option<String> {
    if !indices.len().is_multiple_of(3) {
        return Some(format!(
            "a MeshData's indices are triangles, and {} are not whole ones",
            indices.len()
        ));
    }
    let last = indices.iter().copied().max()?;
    (last as usize >= vertices)
        .then(|| format!("a MeshData's indices name vertex {last}, and it has {vertices}"))
}

impl MeshData {
    /// A mesh from a flat, counter-clockwise triangle list. Empty input is accepted and uploads
    /// nothing.
    #[must_use]
    pub fn new(vertices: impl Into<Arc<[Vertex]>>) -> Self {
        Self::of(Vertices::Full(vertices.into()), false)
    }

    fn of(vertices: Vertices, changing: bool) -> Self {
        Self {
            vertices,
            indices: None,
            changing,
            prepared: Arc::default(),
        }
    }

    /// [`new`](Self::new) for geometry that is **replaced every frame or so**: a pool of
    /// particles drawn as quads, a vision cone, a trail. Uploaded as it is, in one vertex buffer:
    /// no welding of shared corners into an index buffer, no closedness test, no LOD — the
    /// analysis an upload that lives for one frame never pays back. Drawn the same.
    ///
    /// Measured 2026-12-05 (Aevum's two particle pools, ~1 000 vertices each, desktop, release):
    /// an upload through [`new`](Self::new)'s path took ~0.16 ms — welding and buffers 0.11, the
    /// closedness test 0.05 — every frame, for each pool.
    #[must_use]
    pub fn changing(vertices: impl Into<Arc<[Vertex]>>) -> Self {
        Self::of(Vertices::Full(vertices.into()), true)
    }

    /// A mesh of millions of vertices in as little memory as draws the same picture: each takes 28 bytes
    /// ([`CompactVertex`]) instead of 104 here and 60 on the graphics card, where it is written as it is.
    /// Uploaded as given, like a [`changing`](Self::changing) one, and best
    /// [with indices](Self::with_indices).
    ///
    /// A place, a normal and a colour are all it has room for: no texture can be laid on it, no skeleton
    /// moves it and no lightmap is baked for it, and the CPU keeps no copy of its triangles
    /// ([`Mesh::cpu_vertices`](crate::components::Mesh::cpu_vertices) is empty). On the forward-only path
    /// (a phone, the browser) it is written to the graphics card in full; here it is as small there too.
    /// A material of the game's own draws it if it was made by
    /// [`CustomMaterial::from_wgsl`](crate::custom_material::CustomMaterial::from_wgsl), and not with a
    /// pipeline of its own.
    ///
    /// Measured 2026-12-11 in `gizmol`, which draws a molecule's ribbons and surface so, on an RTX 3050
    /// laptop: a virus's ribbons, 5.7 million vertices in 11.3 million triangles, took 2.0 GB at their
    /// peak and 1239 MB on the card, now 1.2 GB and 997 MB, and a frame 14.8 ms of the card's time, now
    /// 12.8; its surface 2075 MB on the card, now 1299, and a frame 42.7 ms, now 32.0. The pictures are
    /// the same to the byte.
    ///
    /// ```
    /// use gizmo_math::{Vec3, Vec4};
    /// use gizmo_renderer::components::MeshData;
    /// use gizmo_renderer::gpu_types::CompactVertex;
    ///
    /// let red = Vec4::new(1.0, 0.0, 0.0, 1.0);
    /// let corner = |x, y| CompactVertex::new(Vec3::new(x, y, 0.0), Vec3::Z).with_color(red);
    /// let quad = MeshData::compact(vec![
    ///     corner(0.0, 0.0),
    ///     corner(1.0, 0.0),
    ///     corner(1.0, 1.0),
    ///     corner(0.0, 1.0),
    /// ])
    /// .with_indices(vec![0, 1, 2, 0, 2, 3]);
    /// assert_eq!(quad.vertices()[2].position, [1.0, 1.0, 0.0]);
    /// ```
    #[must_use]
    pub fn compact(vertices: impl Into<Arc<[CompactVertex]>>) -> Self {
        Self::of(Vertices::Compact(vertices.into()), true)
    }

    /// The same vertices, drawn as the triangles `indices` makes of them: each three consecutive
    /// indices are the corners of one, counter-clockwise, as places in [`vertices`](Self::vertices).
    /// A vertex the triangles share is then held, packed and uploaded once, where a flat list holds
    /// it once for each — six times on a smooth surface.
    ///
    /// For a [`changing`](Self::changing) mesh this is the whole difference: it is uploaded as given,
    /// so what is given is what it costs. One made with [`new`](Self::new) is welded on upload
    /// anyway; with indices it is taken as already welded, and only analysed.
    ///
    /// ```
    /// use gizmo_renderer::components::MeshData;
    /// use gizmo_renderer::gpu_types::Vertex;
    ///
    /// let corner = |x, y| Vertex { position: [x, y, 0.0], ..Default::default() };
    /// let quad = MeshData::new(vec![
    ///     corner(0.0, 0.0),
    ///     corner(1.0, 0.0),
    ///     corner(1.0, 1.0),
    ///     corner(0.0, 1.0),
    /// ])
    /// .with_indices(vec![0, 1, 2, 0, 2, 3]);
    /// assert_eq!(quad.vertices().len(), 4);
    /// assert_eq!(quad.triangle_list().len(), 6);
    /// ```
    ///
    /// # Panics
    ///
    /// When the indices are not whole triangles, or one names a vertex that is not there.
    #[must_use]
    pub fn with_indices(self, indices: impl Into<Arc<[u32]>>) -> Self {
        let indices = indices.into();
        if let Some(wrong) = wrong_indices(&indices, self.vertex_count()) {
            panic!("{wrong}");
        }
        Self {
            indices: Some(indices),
            prepared: Arc::default(),
            ..self
        }
    }

    /// The same mesh with the CPU's share of its upload done **now, on the calling thread**: the
    /// vertices packed for the GPU, the bounds, the copy the CPU keeps, and for one made with
    /// [`new`](Self::new) the welding, the closedness test and the LOD. Copying it into buffers is all
    /// that is left to the frame that first draws it.
    ///
    /// For a large mesh made on a thread of its own, while the frames go on: 810 000 vertices in a
    /// million triangles ([`changing`](Self::changing), [with indices](Self::with_indices)) held the
    /// frame that brought them 190 ms, 13 of them the copying (2026-12-11, on a busy laptop). On the
    /// thread that draws it saves nothing.
    ///
    /// Last, after [`with_indices`](Self::with_indices), which makes another mesh. The upload takes
    /// what was prepared, so it is not held twice; a mesh uploaded a second time, its entity having
    /// been gone for a while, is worked out then like any other.
    #[must_use]
    pub fn prepared(self) -> Self {
        if !self.is_empty() {
            let prepared = PreparedMesh::of(&self);
            *self.lock_prepared() = Some(prepared);
        }
        self
    }

    fn lock_prepared(&self) -> MutexGuard<'_, Option<PreparedMesh>> {
        self.prepared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What [`prepared`](Self::prepared) worked out, if it did and no upload has taken it.
    pub(crate) fn take_prepared(&self) -> Option<PreparedMesh> {
        self.lock_prepared().take()
    }

    /// Whether it was made with [`changing`](Self::changing) or [`compact`](Self::compact): uploaded as
    /// given, without analysis.
    #[must_use]
    pub fn is_changing(&self) -> bool {
        self.changing
    }

    /// The vertices: the triangle list itself, or, where there are [`indices`](Self::indices), what
    /// those pick from. [`triangle_list`](Self::triangle_list) is the triangles either way. Borrowed,
    /// but for a [`compact`](Self::compact) mesh's, which are written out in full.
    #[must_use]
    pub fn vertices(&self) -> Cow<'_, [Vertex]> {
        match &self.vertices {
            Vertices::Full(vertices) => Cow::Borrowed(vertices),
            Vertices::Compact(vertices) => vertices.iter().map(Vertex::from).collect(),
        }
    }

    /// A [`compact`](Self::compact) mesh's vertices, as it keeps them.
    #[must_use]
    pub fn compact_vertices(&self) -> Option<&[CompactVertex]> {
        match &self.vertices {
            Vertices::Full(_) => None,
            Vertices::Compact(vertices) => Some(vertices),
        }
    }

    /// [`compact_vertices`](Self::compact_vertices), to hold on to without a copy.
    pub(crate) fn shared_compact_vertices(&self) -> Option<&Arc<[CompactVertex]>> {
        match &self.vertices {
            Vertices::Full(_) => None,
            Vertices::Compact(vertices) => Some(vertices),
        }
    }

    /// How many [`vertices`](Self::vertices) it has.
    #[must_use]
    pub fn vertex_count(&self) -> usize {
        match &self.vertices {
            Vertices::Full(vertices) => vertices.len(),
            Vertices::Compact(vertices) => vertices.len(),
        }
    }

    /// The triangles' corners as places in [`vertices`](Self::vertices), if it was given any
    /// ([`with_indices`](Self::with_indices)).
    #[must_use]
    pub fn indices(&self) -> Option<&[u32]> {
        self.indices.as_deref()
    }

    /// [`indices`](Self::indices), to hold on to without a copy.
    pub(crate) fn shared_indices(&self) -> Option<&Arc<[u32]>> {
        self.indices.as_ref()
    }

    /// The flat triangle list: every three consecutive vertices are one triangle. Borrowed from a
    /// mesh without indices, written out for one with.
    #[must_use]
    pub fn triangle_list(&self) -> Cow<'_, [Vertex]> {
        let vertices = self.vertices();
        match self.indices() {
            Some(indices) => indices.iter().map(|&i| vertices[i as usize]).collect(),
            None => vertices,
        }
    }

    /// Whether there is nothing to draw: no vertices, or no triangles made of them.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.vertex_count() == 0 || self.indices().is_some_and(<[u32]>::is_empty)
    }

    /// The same mesh with a second UV set laid out for a lightmap ([`crate::lightmap_uv::unwrap`]):
    /// what a mesh made in code needs before it can be baked and drawn lightmapped. Always flat: a
    /// corner two triangles share can have a place on the map for each.
    pub fn with_lightmap_uvs(
        &self,
        settings: &crate::lightmap_uv::UnwrapSettings,
    ) -> Result<Self, crate::lightmap_uv::UnwrapError> {
        let mut vertices = self.triangle_list().into_owned();
        crate::lightmap_uv::unwrap(&mut vertices, settings)?;
        Ok(Self::new(vertices))
    }

    /// Whether any vertex has a second UV set (`Vertex::lightmap_uv` not zero).
    #[must_use]
    pub fn has_lightmap_uvs(&self) -> bool {
        match &self.vertices {
            Vertices::Full(vertices) => vertices.iter().any(|v| v.lightmap_uv != [0.0, 0.0]),
            Vertices::Compact(_) => false,
        }
    }

    /// What the loader keys its shared upload on — the same for every clone: the address of the
    /// vertices, and that of the indices mixed in. Both, because either can be shared by two
    /// meshes that differ in the other: a mesh coloured again keeps its indices, one with a part
    /// left out its vertices.
    ///
    /// An address is a key only while its allocation lives, so whatever keeps one keeps a clone
    /// beside it: the upload cache does, and so does the loader's record of what an entity was
    /// uploaded from. Two meshes can in principle mix to one key, which
    /// [`same_allocation`](Self::same_allocation) tells apart: they then only take turns in the cache.
    pub(crate) fn key(&self) -> usize {
        let vertices = match &self.vertices {
            Vertices::Full(v) => Arc::as_ptr(v) as *const Vertex as usize,
            Vertices::Compact(v) => Arc::as_ptr(v) as *const CompactVertex as usize,
        };
        let indices = self
            .indices
            .as_ref()
            .map_or(0, |i| Arc::as_ptr(i) as *const u32 as usize);
        // An odd multiplier (the golden ratio's, cut to the word), so that two addresses that move
        // together do not cancel out.
        vertices ^ indices.wrapping_mul(0x9e37_79b9_7f4a_7c15_u64 as usize)
    }

    /// Whether `other` is a clone of this one (the same allocations), not merely equal.
    pub(crate) fn same_allocation(&self, other: &Self) -> bool {
        let vertices = match (&self.vertices, &other.vertices) {
            (Vertices::Full(a), Vertices::Full(b)) => Arc::ptr_eq(a, b),
            (Vertices::Compact(a), Vertices::Compact(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        vertices
            && match (&self.indices, &other.indices) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }

    /// A closed 2-D outline extruded along Z by `depth`, centred — see
    /// [`extrude_data`](crate::asset::primitives::extrude::extrude_data). `None` when the outline
    /// cannot be triangulated.
    #[must_use]
    pub fn extrude(outline: &[Vec2], depth: f32) -> Option<Self> {
        crate::asset::primitives::extrude::extrude_data(outline, depth).map(Self::new)
    }

    /// A ribbon through `points` (on the ground plane, XZ) laid on `ground(x, z)` — a road, a
    /// track, a bridge deck: see [`ribbon_data`](crate::asset::primitives::ribbon::ribbon_data).
    #[must_use]
    pub fn ribbon(
        points: &[Vec2],
        ribbon: &crate::asset::primitives::ribbon::Ribbon,
        ground: &dyn Fn(f32, f32) -> f32,
    ) -> Self {
        Self::new(crate::asset::primitives::ribbon::ribbon_data(
            points, ribbon, ground,
        ))
    }

    /// A closed 2-D profile swept round the Y axis — see
    /// [`sweep_data`](crate::asset::primitives::extrude::sweep_data).
    #[must_use]
    pub fn sweep(profile: &[Vec2], radius: f32, segments: u32) -> Option<Self> {
        crate::asset::primitives::extrude::sweep_data(profile, radius, segments).map(Self::new)
    }

    /// A **convex** 2-D outline extruded along Y by `depth` — see
    /// [`AssetManager::create_convex_extrusion`].
    #[must_use]
    pub fn convex_extrusion(points: &[[f32; 2]], depth: f32) -> Self {
        Self::new(AssetManager::convex_extrusion_data(points, depth))
    }

    /// The ring between an inner and an outer 2-D outline, extruded along Y by `depth` — see
    /// [`AssetManager::create_ring_extrusion`].
    #[must_use]
    pub fn ring_extrusion(inner: &[[f32; 2]], outer: &[[f32; 2]], depth: f32) -> Self {
        Self::new(AssetManager::ring_extrusion_data(inner, outer, depth))
    }

    /// A UV sphere of `radius`.
    #[must_use]
    pub fn sphere(radius: f32, stacks: u32, slices: u32) -> Self {
        Self::new(AssetManager::sphere_data(radius, stacks, slices))
    }

    /// A capped cylinder about Y, `height` tall, centred.
    #[must_use]
    pub fn cylinder(radius: f32, height: f32, segments: u32) -> Self {
        Self::new(AssetManager::cylinder_data(radius, height, segments))
    }

    /// A cone about Y with a capped base, `height` tall, centred, apex up.
    #[must_use]
    pub fn cone(radius: f32, height: f32, segments: u32) -> Self {
        Self::new(AssetManager::cone_data(radius, height, segments))
    }

    /// A capsule about Y: a cylinder of length `depth` with a hemisphere of `radius` on each end.
    #[must_use]
    pub fn capsule(radius: f32, depth: f32, latitudes: u32, longitudes: u32) -> Self {
        Self::new(AssetManager::capsule_data(
            radius, depth, latitudes, longitudes,
        ))
    }
}

gizmo_core::impl_component!(MeshData);

/// How a [`MeshData`] is written in a scene: one list per vertex channel, positions always, every
/// other channel left out when all of its vertices hold [`Vertex::default`]'s value there (no UVs,
/// white, no skin, the default tangent). Read back, a channel left out is that default, and one
/// whose length is not the positions' is an error rather than a mesh with holes in it.
#[derive(serde::Serialize, serde::Deserialize)]
struct MeshDataFile {
    positions: Vec<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    normals: Vec<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    uvs: Vec<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    colors: Vec<[f32; 4]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    joints: Vec<[u32; 4]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    weights: Vec<[f32; 4]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tangents: Vec<[f32; 4]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    lightmap_uvs: Vec<[f32; 2]>,
    /// [`MeshData::with_indices`]; left out for a flat list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    indices: Option<Vec<u32>>,
    /// [`MeshData::changing`]; left out when not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    changing: bool,
    /// [`MeshData::compact`]; left out when not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    compact: bool,
}

impl From<MeshData> for MeshDataFile {
    fn from(data: MeshData) -> Self {
        let vertices = data.vertices();
        let v = &*vertices;
        let d = Vertex::default();
        // A channel's values, or nothing when every vertex holds the default there.
        fn channel<T: Copy + PartialEq>(
            v: &[Vertex],
            default: T,
            get: impl Fn(&Vertex) -> T,
        ) -> Vec<T> {
            if v.iter().all(|x| get(x) == default) {
                Vec::new()
            } else {
                v.iter().map(get).collect()
            }
        }
        Self {
            positions: v.iter().map(|x| x.position).collect(),
            normals: channel(v, d.normal, |x| x.normal),
            uvs: channel(v, d.tex_coords, |x| x.tex_coords),
            colors: channel(v, d.color, |x| x.color),
            joints: channel(v, d.joint_indices, |x| x.joint_indices),
            weights: channel(v, d.joint_weights, |x| x.joint_weights),
            tangents: channel(v, d.tangent, |x| x.tangent),
            lightmap_uvs: channel(v, d.lightmap_uv, |x| x.lightmap_uv),
            indices: data.indices().map(<[u32]>::to_vec),
            changing: data.changing,
            compact: data.compact_vertices().is_some(),
        }
    }
}

impl TryFrom<MeshDataFile> for MeshData {
    type Error = String;

    fn try_from(file: MeshDataFile) -> Result<Self, String> {
        let n = file.positions.len();
        for (name, len, in_compact) in [
            ("normals", file.normals.len(), true),
            ("uvs", file.uvs.len(), false),
            ("colors", file.colors.len(), true),
            ("joints", file.joints.len(), false),
            ("weights", file.weights.len(), false),
            ("tangents", file.tangents.len(), false),
            ("lightmap_uvs", file.lightmap_uvs.len(), false),
        ] {
            if len != 0 && file.compact && !in_compact {
                return Err(format!("a compact MeshData has no room for {name}"));
            }
            if len != 0 && len != n {
                return Err(format!(
                    "a MeshData's {name} hold {len} values for {n} positions"
                ));
            }
        }
        match &file.indices {
            Some(indices) => {
                if let Some(wrong) = wrong_indices(indices, n) {
                    return Err(wrong);
                }
            }
            None if !n.is_multiple_of(3) => {
                return Err(format!(
                    "a MeshData is a triangle list, and {n} positions are not whole triangles"
                ));
            }
            None => {}
        }
        let d = Vertex::default();
        fn pick<T: Copy>(list: &[T], i: usize, default: T) -> T {
            list.get(i).copied().unwrap_or(default)
        }
        let vertices: Vec<Vertex> = (0..n)
            .map(|i| Vertex {
                position: file.positions[i],
                normal: pick(&file.normals, i, d.normal),
                tex_coords: pick(&file.uvs, i, d.tex_coords),
                color: pick(&file.colors, i, d.color),
                joint_indices: pick(&file.joints, i, d.joint_indices),
                joint_weights: pick(&file.weights, i, d.joint_weights),
                tangent: pick(&file.tangents, i, d.tangent),
                lightmap_uv: pick(&file.lightmap_uvs, i, d.lightmap_uv),
            })
            .collect();
        let data = if file.compact {
            Self::compact(vertices.iter().map(CompactVertex::from).collect::<Vec<_>>())
        } else {
            Self::of(Vertices::Full(vertices.into()), file.changing)
        };
        Ok(Self {
            indices: file.indices.map(Into::into),
            ..data
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What was prepared is there for one upload, the clones' too, and is never another mesh's.
    #[test]
    fn a_prepared_mesh_is_taken_once_and_is_of_these_triangles() {
        let quad = MeshData::new(MeshData::sphere(1.0, 4, 6).vertices()[..6].to_vec());
        assert!(quad.take_prepared().is_none(), "nothing prepared unasked");
        let quad = quad.prepared();
        let clone = quad.clone();
        // Other triangles of the same vertices are another mesh, with nothing prepared.
        let half = quad.clone().with_indices(vec![0, 1, 2]);
        assert!(half.take_prepared().is_none());
        assert!(clone.take_prepared().is_some());
        assert!(quad.take_prepared().is_none(), "the clones share it");
        // Again if asked again; of nothing, nothing.
        assert!(quad.prepared().take_prepared().is_some());
        assert!(MeshData::new(vec![]).prepared().take_prepared().is_none());
    }

    fn star() -> MeshData {
        let star: Vec<Vec2> = (0..10)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 10.0;
                let r = if i % 2 == 0 { 1.0 } else { 0.45 };
                Vec2::new(a.cos() * r, a.sin() * r)
            })
            .collect();
        MeshData::extrude(&star, 0.3).expect("a star triangulates")
    }

    fn bytes(data: &MeshData) -> Vec<u8> {
        bytemuck::cast_slice(&data.vertices()).to_vec()
    }

    /// **Saved and read back, a mesh is the same mesh, to the bit**: every channel of every vertex.
    /// RON writes the shortest decimal that reads back as the same `f32`, so nothing drifts.
    #[test]
    fn mesh_data_round_trips_through_ron_bit_for_bit() {
        let mut vertices = star().vertices().to_vec();
        // Every channel off its default somewhere, so each is written and read.
        vertices[0].color = [0.25, 0.5, 0.75, 1.0];
        vertices[1].joint_indices = [1, 2, 3, 4];
        vertices[1].joint_weights = [0.1, 0.2, 0.3, 0.4];
        vertices[2].tangent = [0.0, 0.0, 1.0, -1.0];
        vertices[3].position = [1.0e-7, -3.333_333_3, 1.0e9];
        vertices[4].lightmap_uv = [0.125, 0.875];
        let data = MeshData::new(vertices);
        let text = ron::to_string(&data).expect("writes");
        let back: MeshData = ron::from_str(&text).expect("reads");
        assert_eq!(
            bytes(&back),
            bytes(&data),
            "a vertex changed on the way through a scene file"
        );
    }

    /// A compact mesh is its vertices as a full one has them, but for what it has no room for; it is
    /// saved and read back to the bit, and a file that gives it what it has no room for is refused.
    #[test]
    fn a_compact_mesh_is_kept_and_saved_as_it_is() {
        let full = star().vertices().into_owned();
        let compact: Vec<CompactVertex> = full.iter().map(CompactVertex::from).collect();
        let data = MeshData::compact(compact.clone()).with_indices(vec![0, 1, 2, 2, 1, 0]);
        assert!(data.is_changing() && !data.has_lightmap_uvs());
        assert_eq!(data.vertex_count(), full.len());
        assert_eq!(data.compact_vertices(), Some(&compact[..]));
        for (kept, given) in data.vertices().iter().zip(&full) {
            assert_eq!(kept.position, given.position);
            for (k, g) in kept.normal.iter().zip(given.normal) {
                assert!((k - g).abs() <= 0.5 / 32767.0, "{k} {g}");
            }
            assert_eq!(
                (kept.tex_coords, kept.tangent),
                (Vertex::default().tex_coords, Vertex::default().tangent)
            );
        }
        // Read back, written out in full and made compact again, it is the same vertices to the bit.
        let again: Vec<CompactVertex> = data.vertices().iter().map(CompactVertex::from).collect();
        assert_eq!(again, compact);
        let text = ron::to_string(&data).expect("writes");
        assert!(
            text.contains("compact:true") && !text.contains("uvs"),
            "{text}"
        );
        let back: MeshData = ron::from_str(&text).expect("reads");
        assert_eq!(back.compact_vertices(), Some(&compact[..]));
        assert_eq!(back.indices(), data.indices());
        let clone = data.clone();
        assert!(clone.same_allocation(&data) && clone.key() == data.key());
        assert!(!back.same_allocation(&data));
        let damaged =
            "(positions: [(0,0,0), (1,0,0), (0,1,0)], uvs: [(0,0), (1,0), (0,1)], compact: true)";
        let error = ron::from_str::<MeshData>(damaged).expect_err("a compact mesh with UVs");
        assert!(error.to_string().contains("no room for uvs"), "{error}");
    }

    /// A channel every vertex holds at its default is not written: a plain extrusion is its
    /// positions, normals and UVs, and reads back with white, no skin and the default tangent.
    #[test]
    fn a_channel_at_its_default_is_left_out() {
        let plain = star();
        let text = ron::to_string(&plain).expect("writes");
        for absent in ["colors", "joints", "weights", "tangents", "lightmap_uvs"] {
            assert!(
                !text.contains(absent),
                "{absent} written for a mesh that has none: {text}"
            );
        }
        assert!(text.contains("positions") && text.contains("normals"));
        let back: MeshData = ron::from_str(&text).expect("reads");
        assert_eq!(bytes(&back), bytes(&plain));
    }

    /// What a hand-edited or damaged file can hold is an error, not a mesh with holes in it.
    #[test]
    fn a_damaged_mesh_is_refused() {
        let two_colours =
            "(positions: [(0,0,0), (1,0,0), (0,1,0)], colors: [(1,1,1,1), (1,0,0,1)])";
        let error =
            ron::from_str::<MeshData>(two_colours).expect_err("two colours for three positions");
        assert!(
            error
                .to_string()
                .contains("colors hold 2 values for 3 positions"),
            "{error}"
        );
        let not_triangles = "(positions: [(0,0,0), (1,0,0)])";
        assert!(ron::from_str::<MeshData>(not_triangles).is_err());
    }

    /// `changing` is kept through a scene file, and not written for a mesh that is not.
    #[test]
    fn changing_survives_a_scene_file() {
        let text = ron::to_string(&MeshData::changing(star().vertices().to_vec())).expect("writes");
        assert!(
            ron::from_str::<MeshData>(&text)
                .expect("reads")
                .is_changing(),
            "{text}"
        );
        let plain = ron::to_string(&star()).expect("writes");
        assert!(
            !plain.contains("changing")
                && !ron::from_str::<MeshData>(&plain)
                    .expect("reads")
                    .is_changing()
        );
    }

    /// Four corners, two triangles.
    fn quad() -> MeshData {
        let corners = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let vertices: Vec<Vertex> = corners
            .iter()
            .map(|&[x, y]| Vertex {
                position: [x, y, 0.0],
                ..Default::default()
            })
            .collect();
        MeshData::new(vertices).with_indices(vec![0, 1, 2, 0, 2, 3])
    }

    /// The triangles an indexed mesh stands for, whoever asks for them flat.
    #[test]
    fn indices_make_the_triangle_list() {
        let quad = quad();
        let at = |v: &Vertex| [v.position[0], v.position[1]];
        let flat: Vec<[f32; 2]> = quad.triangle_list().iter().map(at).collect();
        assert_eq!(
            flat,
            [
                [0.0, 0.0],
                [1.0, 0.0],
                [1.0, 1.0],
                [0.0, 0.0],
                [1.0, 1.0],
                [0.0, 1.0]
            ]
        );
        assert!(
            matches!(star().triangle_list(), Cow::Borrowed(_)),
            "a flat mesh is its own triangle list"
        );
        assert!(!quad.is_empty());
        assert!(quad.clone().with_indices(Vec::new()).is_empty());
        assert!(MeshData::new(Vec::new()).is_empty());
        // Laid out for a lightmap it is flat, the same as the flat mesh of the same triangles.
        let settings = crate::lightmap_uv::UnwrapSettings::default();
        let laid_out = quad.with_lightmap_uvs(&settings).expect("a quad unwraps");
        let flat = MeshData::new(quad.triangle_list().into_owned())
            .with_lightmap_uvs(&settings)
            .expect("and flat");
        assert!(laid_out.indices().is_none() && laid_out.has_lightmap_uvs());
        assert_eq!(bytes(&laid_out), bytes(&flat));
    }

    #[test]
    #[should_panic(expected = "name vertex 4, and it has 4")]
    fn an_index_past_the_vertices_is_refused() {
        let _ = quad().with_indices(vec![0, 1, 4]);
    }

    #[test]
    #[should_panic(expected = "4 are not whole ones")]
    fn half_a_triangle_is_refused() {
        let _ = quad().with_indices(vec![0, 1, 2, 3]);
    }

    /// Indices are kept through a scene file, not written for a flat mesh, and refused where they
    /// do not fit the positions — an empty list too is kept, not read back as a flat mesh.
    #[test]
    fn indices_survive_a_scene_file() {
        let text = ron::to_string(&quad()).expect("writes");
        let back: MeshData = ron::from_str(&text).expect("reads");
        assert_eq!(back.indices(), quad().indices());
        assert_eq!(bytes(&back), bytes(&quad()));
        assert!(!ron::to_string(&star()).expect("writes").contains("indices"));
        let none = quad().with_indices(Vec::new());
        let text = ron::to_string(&none).expect("writes");
        assert!(ron::from_str::<MeshData>(&text).expect("reads").is_empty());
        for (indices, why) in [("0, 1, 3", "name vertex 3"), ("0, 1", "not whole ones")] {
            let damaged =
                format!("(positions: [(0,0,0), (1,0,0), (0,1,0)], indices: Some([{indices}]))");
            let error = ron::from_str::<MeshData>(&damaged).expect_err(why);
            assert!(error.to_string().contains(why), "{error}");
        }
    }

    /// Either half shared with another mesh does not make it that mesh: one coloured again keeps
    /// its indices, one with a part left out keeps its vertices.
    #[test]
    fn a_mesh_is_its_vertices_and_its_indices() {
        let vertices: Arc<[Vertex]> = quad().vertices().into();
        let again: Arc<[Vertex]> = quad().vertices().into();
        let indices: Arc<[u32]> = vec![0, 1, 2, 0, 2, 3].into();
        let half: Arc<[u32]> = vec![0, 1, 2].into();
        let of =
            |v: &Arc<[Vertex]>, i: &Arc<[u32]>| MeshData::new(v.clone()).with_indices(i.clone());
        let mesh = of(&vertices, &indices);
        let same = of(&vertices, &indices);
        assert!(mesh.same_allocation(&same) && mesh.key() == same.key());
        for (other, what) in [
            (of(&vertices, &half), "other triangles of the same vertices"),
            (of(&again, &indices), "other vertices, the same triangles"),
            (MeshData::new(vertices.clone()), "the vertices alone"),
        ] {
            assert!(
                !mesh.same_allocation(&other) && !other.same_allocation(&mesh),
                "{what}"
            );
            assert_ne!(mesh.key(), other.key(), "{what}");
        }
    }

    #[test]
    fn clones_share_an_allocation_and_separate_builds_do_not() {
        let a = MeshData::cylinder(1.0, 2.0, 12);
        let b = a.clone();
        let c = MeshData::cylinder(1.0, 2.0, 12);
        assert!(a.same_allocation(&b) && a.key() == b.key());
        assert!(
            !a.same_allocation(&c),
            "two builds are two meshes, even when equal"
        );
        assert_eq!(a.vertices().len(), c.vertices().len());
    }

    #[test]
    fn every_builder_makes_a_triangle_list() {
        let outline = [
            Vec2::new(-1.0, -1.0),
            Vec2::new(1.0, -1.0),
            Vec2::new(0.0, 1.0),
        ];
        for (name, m) in [
            ("sphere", MeshData::sphere(1.0, 8, 12)),
            ("cylinder", MeshData::cylinder(1.0, 2.0, 12)),
            ("cone", MeshData::cone(1.0, 2.0, 12)),
            ("capsule", MeshData::capsule(0.5, 1.0, 8, 12)),
            ("extrude", MeshData::extrude(&outline, 0.5).unwrap()),
            ("sweep", MeshData::sweep(&outline, 2.0, 12).unwrap()),
        ] {
            assert!(
                !m.vertices().is_empty() && m.vertices().len() % 3 == 0,
                "{name}: {}",
                m.vertices().len()
            );
        }
        assert!(
            MeshData::extrude(&outline[..2], 0.5).is_none(),
            "a two-point outline is not a shape"
        );
    }
}
