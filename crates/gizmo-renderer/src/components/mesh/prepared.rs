//! [`PreparedMesh`] — a mesh but for its buffers.

use std::sync::Arc;

use gizmo_math::{Aabb, Vec3};
use wgpu::util::DeviceExt;

use super::{lightmap_corners, triangles_close, LightmapCorner, Mesh};
use crate::asset::pace::Pace;
use crate::components::MeshData;
use crate::gpu_types::{pack_vertices, CompactVertex, GpuVertex, Vertex};

/// All of a mesh that is worked out on the CPU: what is left is copying it into buffers
/// ([`upload`](Self::upload)). It needs no device, so it can be made on any thread
/// ([`MeshData::prepared`]); whatever uploads a mesh from its vertices goes through here, so a mesh
/// is the same wherever it was prepared.
#[derive(Debug)]
pub(crate) struct PreparedMesh {
    vertices: Vertices,
    /// `None` for a flat triangle list.
    indices: Option<Indices>,
    bounds: Aabb,
    closed: bool,
    cpu_vertices: Arc<Vec<Vec3>>,
    cpu_lightmap: Option<Arc<[LightmapCorner]>>,
    /// LOD1, flat, if one was made.
    lod: Option<Vec<GpuVertex>>,
    /// The shadow maps' index list, if one was made ([`Mesh::shadow_first_index`]).
    shadow_indices: Option<Vec<u32>>,
    /// Its coarser index lists, with what each is off by ([`Mesh::coarser`]).
    coarser: Vec<(Vec<u32>, f32)>,
    uv_per_metre: f32,
}

#[derive(Debug)]
enum Vertices {
    Full(Vec<GpuVertex>),
    Compact(Arc<[CompactVertex]>),
}

#[derive(Debug)]
enum Indices {
    Narrow(Vec<u16>),
    Wide(Arc<[u32]>),
}

impl Indices {
    /// Those of `count` vertices: 16-bit where they fit, which halves the buffer; every primitive the
    /// engine makes fits. 65535 is the largest index a `u16` holds, so 65536 vertices can be named.
    fn of(indices: Arc<[u32]>, count: usize) -> Self {
        if count <= 65536 {
            Indices::Narrow(indices.iter().map(|&i| i as u16).collect())
        } else {
            Indices::Wide(indices)
        }
    }
}

/// A buffer of `contents`, copied in a piece at a time; `None` for no contents.
async fn shared_buffer(
    device: &wgpu::Device,
    label: &str,
    contents: &[u8],
    usage: wgpu::BufferUsages,
    pace: &Pace,
) -> Option<Arc<wgpu::Buffer>> {
    const PIECE: usize = 2 << 20;
    if contents.is_empty() {
        return None;
    }
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (contents.len() as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT),
        usage,
        mapped_at_creation: true,
    });
    for (i, piece) in contents.chunks(PIECE).enumerate() {
        pace.rest().await;
        let at = (i * PIECE) as u64;
        // (the last piece may be two bytes short of a range that can be mapped)
        let len = (piece.len() as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
        let mut range = buffer
            .slice(at..at + len)
            .get_mapped_range_mut()
            .expect("mapped when it was made");
        range.slice(..piece.len()).copy_from_slice(piece);
    }
    buffer.unmap();
    Some(Arc::new(buffer))
}

impl PreparedMesh {
    /// `data`, which is not empty, as its kind is uploaded: one that stays welded and analysed, a
    /// [`changing`](MeshData::changing) or a [`compact`](MeshData::compact) one as given.
    pub(crate) fn of(data: &MeshData) -> Self {
        let indices = data.shared_indices().cloned();
        if let Some(vertices) = data.shared_compact_vertices() {
            return Self::compact(vertices, indices);
        }
        let vertices = data.vertices();
        match indices {
            Some(indices) => Self::indexed(&vertices, indices, !data.is_changing()),
            None if data.is_changing() => Self::flat(&vertices, false),
            None => Self::welded(&vertices),
        }
    }

    /// `vertices` as they are, not even copied, where the pipelines read them so; written out in full
    /// where they do not. Nothing is kept for the CPU but the bounds.
    fn compact(vertices: &Arc<[CompactVertex]>, indices: Option<Arc<[u32]>>) -> Self {
        let corners = indices.as_ref().map_or(vertices.len(), |i| i.len());
        let uv_per_metre = super::uv_per_metre(corners / 3, |i| {
            let at = indices.as_ref().map_or(i, |indices| indices[i] as usize);
            let vertex = Vertex::from(&vertices[at]);
            (Vec3::from(vertex.position), vertex.tex_coords)
        });
        Self {
            uv_per_metre,
            bounds: Aabb::from_points(vertices.iter().map(CompactVertex::position)),
            indices: indices.map(|indices| Indices::of(indices, vertices.len())),
            vertices: if crate::pipeline::READS_COMPACT {
                Vertices::Compact(vertices.clone())
            } else {
                let full = |v: &CompactVertex| GpuVertex::from(&Vertex::from(v));
                Vertices::Full(vertices.iter().map(full).collect())
            },
            closed: false,
            cpu_vertices: Arc::default(),
            cpu_lightmap: None,
            lod: None,
            shadow_indices: None,
            coarser: Vec::new(),
        }
    }

    /// The triangle list `vertices` as it is: no index buffer, no LOD, and `analysed` is whether it
    /// is looked at for closing.
    pub(crate) fn flat(vertices: &[Vertex], analysed: bool) -> Self {
        let cpu_vertices: Vec<Vec3> = vertices.iter().map(|v| Vec3::from(v.position)).collect();
        Self {
            uv_per_metre: match analysed {
                true => super::uv_per_metre_of(vertices, None),
                false => 0.0,
            },
            vertices: Vertices::Full(pack_vertices(vertices)),
            indices: None,
            bounds: Aabb::from_points(vertices.iter().map(|v| v.position)),
            closed: analysed && triangles_close(&cpu_vertices),
            cpu_vertices: Arc::new(cpu_vertices),
            cpu_lightmap: lightmap_corners(vertices),
            lod: None,
            shadow_indices: None,
            coarser: Vec::new(),
        }
    }

    /// The triangle list `vertices` with its equal corners made one and an index list, analysed. In
    /// the browser, which has no meshopt to do it, [`flat`](Self::flat).
    pub(crate) fn welded(vertices: &[Vertex]) -> Self {
        #[cfg(target_arch = "wasm32")]
        return Self::flat(vertices, true);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (unique_count, indices) = meshopt::generate_vertex_remap(vertices, None);
            let mut unique = vec![Vertex::default(); unique_count];
            for (vertex, &place) in vertices.iter().zip(&indices) {
                unique[place as usize] = *vertex;
            }
            Self::indexed(&unique, indices.into(), true)
        }
    }

    /// The triangles `indices` makes of `vertices`: whole ones, each index in range (`MeshData`
    /// refuses others).
    ///
    /// `analysed` is for a mesh that stays: whether it closes, and a LOD where there is meshopt to
    /// make one. Without, `closed` is false and there is no LOD.
    pub(crate) fn indexed(vertices: &[Vertex], indices: Arc<[u32]>, analysed: bool) -> Self {
        // The CPU copy is the triangle list, not the shared vertices: whoever reads it walks it in
        // threes (see the field).
        let corners = indices.iter().map(|&i| &vertices[i as usize]);
        let cpu_vertices: Vec<Vec3> = corners.clone().map(|v| Vec3::from(v.position)).collect();
        // The LOD is under the same gate as `Mesh::new`'s: it counts corners, which is what a flat
        // mesh's vertex count also is.
        #[cfg(not(target_arch = "wasm32"))]
        let coarser = match analysed {
            true => super::coarser::coarser_levels(vertices, &indices),
            false => Vec::new(),
        };
        #[cfg(target_arch = "wasm32")]
        let coarser = Vec::new();
        #[cfg(not(target_arch = "wasm32"))]
        let lod = (analysed && coarser.is_empty() && indices.len() > super::LOD_MIN_CORNERS)
            .then(|| super::lod1_vertices(vertices, &indices))
            .flatten()
            .map(|lod| pack_vertices(&lod));
        #[cfg(not(target_arch = "wasm32"))]
        let shadow_indices = analysed
            .then(|| super::shadow_indices::shadow_indices(vertices, &indices))
            .flatten();
        #[cfg(target_arch = "wasm32")]
        let (lod, shadow_indices) = (None, None);
        Self {
            uv_per_metre: match analysed {
                true => super::uv_per_metre_of(vertices, Some(&indices)),
                false => 0.0,
            },
            vertices: Vertices::Full(pack_vertices(vertices)),
            bounds: Aabb::from_points(vertices.iter().map(|v| v.position)),
            closed: analysed && triangles_close(&cpu_vertices),
            cpu_vertices: Arc::new(cpu_vertices),
            cpu_lightmap: lightmap_corners(corners),
            lod,
            shadow_indices,
            coarser,
            indices: Some(Indices::of(indices, vertices.len())),
        }
    }

    /// The indices that follow both windings of the mesh's own: the shadow maps', then the coarser levels',
    /// then those wound the other way.
    fn indices_after(&self) -> impl Iterator<Item = u32> + '_ {
        let coarser = self.coarser.iter().flat_map(|(list, _)| list).copied();
        let mirrored = self.coarser.iter().flat_map(|(list, _)| {
            let triangles = list.as_chunks::<3>().0.iter();
            triangles.flat_map(|&[a, b, c]| [a, c, b])
        });
        let shadow = self.shadow_indices.iter().flatten().copied();
        shadow.chain(coarser).chain(mirrored)
    }

    /// Where its coarser levels are, for a mesh whose indices start at `first_index`, `index_count` of them.
    fn coarser_at(&self, first_index: u32, index_count: u32) -> Arc<[super::CoarserLevel]> {
        let shadow = self.shadow_indices.as_ref().map_or(0, Vec::len) as u32;
        let mut next = first_index + 2 * index_count + shadow;
        let all = self
            .coarser
            .iter()
            .map(|(list, _)| list.len())
            .sum::<usize>() as u32;
        let place = |(list, error): &(Vec<u32>, f32)| {
            let level = super::CoarserLevel {
                first_index: next,
                mirrored_index: next + all,
                index_count: list.len() as u32,
                error: *error,
            };
            next += level.index_count;
            level
        };
        self.coarser.iter().map(place).collect()
    }

    /// Bytes its vertices and its LOD's take, and its indices with what follows them.
    fn bytes(&self) -> (u64, u64) {
        let vertices = match &self.vertices {
            Vertices::Full(list) => std::mem::size_of_val(&list[..]),
            Vertices::Compact(list) => std::mem::size_of_val(&list[..]),
        };
        let lod = self
            .lod
            .as_ref()
            .map_or(0, |l| std::mem::size_of_val(&l[..]));
        let (count, wide) = match &self.indices {
            None => (0, 4),
            Some(Indices::Narrow(list)) => (list.len(), 2),
            Some(Indices::Wide(list)) => (list.len(), 4),
        };
        let after = self.indices_after().count();
        ((vertices + lod) as u64, ((2 * count + after) * wide) as u64)
    }

    /// `meshes`, each at its own range of buffers they share, made to their size: what is drawn of them
    /// with one material binds once and is one multi-draw (see [`crate::mesh_arena`], whose buffers are
    /// for meshes that come and go; these go together, with the last of them).
    ///
    /// One vertex buffer, one of 16-bit indices and one of 32-bit ones — more where the device would
    /// not hold them in one. A compact mesh, which is another vertex layout, has buffers of its own.
    pub(crate) async fn upload_together(
        device: &wgpu::Device,
        meshes: Vec<(PreparedMesh, String)>,
        pace: &Pace,
    ) -> Vec<Mesh> {
        Self::upload_within(device, meshes, device.limits().max_buffer_size, pace).await
    }

    /// [`upload_together`](Self::upload_together), with no shared buffer larger than `limit` bytes.
    pub(super) async fn upload_within(
        device: &wgpu::Device,
        meshes: Vec<(PreparedMesh, String)>,
        limit: u64,
        pace: &Pace,
    ) -> Vec<Mesh> {
        let mut done = Vec::with_capacity(meshes.len());
        let mut group = Vec::new();
        let (mut vertices, mut indices) = (0, 0);
        for (mesh, source) in meshes {
            if matches!(mesh.vertices, Vertices::Compact(_)) {
                done.extend(Self::upload_group(device, std::mem::take(&mut group), pace).await);
                (vertices, indices) = (0, 0);
                done.push(mesh.upload(device, Vec3::ZERO, source));
                continue;
            }
            let (v, i) = mesh.bytes();
            if vertices + v > limit || indices + i > limit {
                done.extend(Self::upload_group(device, std::mem::take(&mut group), pace).await);
                (vertices, indices) = (0, 0);
            }
            vertices += v;
            indices += i;
            group.push((mesh, source));
        }
        done.extend(Self::upload_group(device, group, pace).await);
        done
    }

    /// One set of shared buffers, for `group`: none of it compact.
    async fn upload_group(
        device: &wgpu::Device,
        group: Vec<(PreparedMesh, String)>,
        pace: &Pace,
    ) -> Vec<Mesh> {
        if group.len() < 2 {
            let alone = |(mesh, source): (Self, String)| mesh.upload(device, Vec3::ZERO, source);
            return group.into_iter().map(alone).collect();
        }
        let mut vertices: Vec<GpuVertex> = Vec::new();
        let (mut narrow, mut wide) = (Vec::<u16>::new(), Vec::<u32>::new());
        // Where each lies: its vertices, its LOD's, its indices.
        let mut places = Vec::with_capacity(group.len());
        for (mesh, _) in &group {
            pace.rest().await;
            let Vertices::Full(list) = &mesh.vertices else {
                unreachable!("a compact mesh has buffers of its own")
            };
            let first_vertex = vertices.len() as u32;
            vertices.extend_from_slice(list);
            let first_lod = vertices.len() as u32;
            vertices.extend(mesh.lod.iter().flatten());
            let first_index = match &mesh.indices {
                None => 0,
                Some(Indices::Narrow(list)) => {
                    let first = narrow.len();
                    narrow.extend(super::wound_both_ways(list));
                    narrow.extend(mesh.indices_after().map(|i| i as u16));
                    first as u32
                }
                Some(Indices::Wide(list)) => {
                    let first = wide.len();
                    wide.extend(super::wound_both_ways(list));
                    wide.extend(mesh.indices_after());
                    first as u32
                }
            };
            places.push((first_vertex, first_lod, first_index));
        }
        let bytes = bytemuck::cast_slice(&vertices);
        let vbuf = shared_buffer(
            device,
            "shared VBuf",
            bytes,
            wgpu::BufferUsages::VERTEX,
            pace,
        )
        .await
        .expect("an uploaded mesh is not empty");
        let bytes = bytemuck::cast_slice(&narrow);
        let narrow = shared_buffer(
            device,
            "shared 16-bit IBuf",
            bytes,
            wgpu::BufferUsages::INDEX,
            pace,
        )
        .await;
        let bytes = bytemuck::cast_slice(&wide);
        let wide = shared_buffer(
            device,
            "shared 32-bit IBuf",
            bytes,
            wgpu::BufferUsages::INDEX,
            pace,
        )
        .await;

        group
            .into_iter()
            .zip(places)
            .map(|((mesh, source), (first_vertex, first_lod, first_index))| {
                let vertex_count = match &mesh.vertices {
                    Vertices::Full(list) => list.len() as u32,
                    Vertices::Compact(list) => list.len() as u32,
                };
                let (ibuf, index_count, index_format) = match &mesh.indices {
                    None => (None, 0, wgpu::IndexFormat::Uint32),
                    Some(Indices::Narrow(list)) => {
                        (narrow.clone(), list.len(), wgpu::IndexFormat::Uint16)
                    }
                    Some(Indices::Wide(list)) => {
                        (wide.clone(), list.len(), wgpu::IndexFormat::Uint32)
                    }
                };
                let index_count = index_count as u32;
                let lod = mesh.lod.as_ref().map(|lod| lod.len() as u32);
                let coarser = mesh.coarser_at(first_index, index_count);
                Mesh {
                    vbuf: vbuf.clone(),
                    vertex_count,
                    compact: false,
                    ibuf,
                    index_count,
                    index_format,
                    center_offset: Vec3::ZERO,
                    bounds: mesh.bounds,
                    cpu_vertices: mesh.cpu_vertices,
                    cpu_lightmap: mesh.cpu_lightmap,
                    uv_per_metre: mesh.uv_per_metre,
                    lod_first_vertices: lod.iter().map(|_| first_lod).collect(),
                    lod_vbufs: lod.iter().map(|_| vbuf.clone()).collect(),
                    lod_vertex_counts: lod.into_iter().collect(),
                    closed: mesh.closed,
                    first_vertex,
                    first_index,
                    shadow_first_index: mesh.shadow_indices.map(|_| first_index + 2 * index_count),
                    coarser,
                    leases: None,
                    source,
                }
            })
            .collect()
    }

    /// The mesh, in buffers of its own.
    pub(crate) fn upload(self, device: &wgpu::Device, center_offset: Vec3, source: String) -> Mesh {
        let buffer = |what: &str, contents: &[u8], usage| {
            // (an odd number of `u16`s is no trouble: the size is padded to
            // `COPY_BUFFER_ALIGNMENT`)
            Arc::new(
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(&format!("{what}: {source}")),
                    contents,
                    usage,
                }),
            )
        };
        let vertices = |what, bytes| buffer(what, bytes, wgpu::BufferUsages::VERTEX);
        let (vbuf, vertex_count, compact) = match &self.vertices {
            Vertices::Full(list) => (bytemuck::cast_slice(list), list.len(), false),
            Vertices::Compact(list) => (bytemuck::cast_slice(list), list.len(), true),
        };
        let indices = |bytes| buffer("IBuf", bytes, wgpu::BufferUsages::INDEX);
        let (ibuf, index_count, index_format) = match &self.indices {
            None => (None, 0, wgpu::IndexFormat::Uint32),
            // Both windings, the mirrored copy after the mesh's own (`Mesh::index_count`), and the shadow
            // maps' list after them.
            Some(Indices::Narrow(list)) => (
                Some(indices(bytemuck::cast_slice(&{
                    let mut all = super::wound_both_ways(list);
                    all.extend(self.indices_after().map(|i| i as u16));
                    all
                }))),
                list.len() as u32,
                wgpu::IndexFormat::Uint16,
            ),
            Some(Indices::Wide(list)) => (
                Some(indices(bytemuck::cast_slice(&{
                    let mut all = super::wound_both_ways(list);
                    all.extend(self.indices_after());
                    all
                }))),
                list.len() as u32,
                wgpu::IndexFormat::Uint32,
            ),
        };
        let coarser = self.coarser_at(0, index_count);
        let lods: Vec<&Vec<GpuVertex>> = self.lod.iter().collect();
        Mesh {
            vbuf: vertices("VBuf", vbuf),
            vertex_count: vertex_count as u32,
            compact,
            ibuf,
            index_count,
            index_format,
            center_offset,
            bounds: self.bounds,
            cpu_vertices: self.cpu_vertices,
            cpu_lightmap: self.cpu_lightmap,
            uv_per_metre: self.uv_per_metre,
            lod_first_vertices: vec![0; lods.len()],
            lod_vbufs: lods
                .iter()
                .map(|lod| vertices("LOD1 VBuf", bytemuck::cast_slice(lod)))
                .collect(),
            lod_vertex_counts: lods.iter().map(|lod| lod.len() as u32).collect(),
            closed: self.closed,
            first_vertex: 0,
            first_index: 0,
            shadow_first_index: self.shadow_indices.map(|_| 2 * index_count),
            coarser,
            leases: None,
            source,
        }
    }
}
