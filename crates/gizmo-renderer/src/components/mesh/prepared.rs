//! [`PreparedMesh`] — a mesh but for its buffers.

use std::sync::Arc;

use gizmo_math::{Aabb, Vec3};
use wgpu::util::DeviceExt;

use super::{lightmap_corners, triangles_close, LightmapCorner, Mesh};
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
        Self {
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
        }
    }

    /// The triangle list `vertices` as it is: no index buffer, no LOD, and `analysed` is whether it
    /// is looked at for closing.
    pub(crate) fn flat(vertices: &[Vertex], analysed: bool) -> Self {
        let cpu_vertices: Vec<Vec3> = vertices.iter().map(|v| Vec3::from(v.position)).collect();
        Self {
            vertices: Vertices::Full(pack_vertices(vertices)),
            indices: None,
            bounds: Aabb::from_points(vertices.iter().map(|v| v.position)),
            closed: analysed && triangles_close(&cpu_vertices),
            cpu_vertices: Arc::new(cpu_vertices),
            cpu_lightmap: lightmap_corners(vertices),
            lod: None,
            shadow_indices: None,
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
        let lod = (analysed && indices.len() > super::LOD_MIN_CORNERS)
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
            vertices: Vertices::Full(pack_vertices(vertices)),
            bounds: Aabb::from_points(vertices.iter().map(|v| v.position)),
            closed: analysed && triangles_close(&cpu_vertices),
            cpu_vertices: Arc::new(cpu_vertices),
            cpu_lightmap: lightmap_corners(corners),
            lod,
            shadow_indices,
            indices: Some(Indices::of(indices, vertices.len())),
        }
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
        let shadow = self.shadow_indices.as_deref().unwrap_or_default();
        let indices = |bytes| buffer("IBuf", bytes, wgpu::BufferUsages::INDEX);
        let (ibuf, index_count, index_format) = match &self.indices {
            None => (None, 0, wgpu::IndexFormat::Uint32),
            // Both windings, the mirrored copy after the mesh's own (`Mesh::index_count`), and the shadow
            // maps' list after them.
            Some(Indices::Narrow(list)) => (
                Some(indices(bytemuck::cast_slice(&{
                    let mut all = super::wound_both_ways(list);
                    all.extend(shadow.iter().map(|&i| i as u16));
                    all
                }))),
                list.len() as u32,
                wgpu::IndexFormat::Uint16,
            ),
            Some(Indices::Wide(list)) => (
                Some(indices(bytemuck::cast_slice(&{
                    let mut all = super::wound_both_ways(list);
                    all.extend_from_slice(shadow);
                    all
                }))),
                list.len() as u32,
                wgpu::IndexFormat::Uint32,
            ),
        };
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
            leases: None,
            source,
        }
    }
}
