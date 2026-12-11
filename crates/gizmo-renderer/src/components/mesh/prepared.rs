//! [`PreparedMesh`] — a mesh but for its buffers.

use std::sync::Arc;

use gizmo_math::{Aabb, Vec3};
use wgpu::util::DeviceExt;

use super::{lightmap_corners, triangles_close, LightmapCorner, Mesh};
use crate::components::MeshData;
use crate::gpu_types::{pack_vertices, GpuVertex, Vertex};

/// All of a mesh that is worked out on the CPU: what is left is copying it into buffers
/// ([`upload`](Self::upload)). It needs no device, so it can be made on any thread
/// ([`MeshData::prepared`]); whatever uploads a mesh from its vertices goes through here, so a mesh
/// is the same wherever it was prepared.
#[derive(Debug)]
pub(crate) struct PreparedMesh {
    vertices: Vec<GpuVertex>,
    /// `None` for a flat triangle list.
    indices: Option<Indices>,
    bounds: Aabb,
    closed: bool,
    cpu_vertices: Arc<Vec<Vec3>>,
    cpu_lightmap: Option<Arc<[LightmapCorner]>>,
    /// LOD1, flat, if one was made.
    lod: Option<Vec<GpuVertex>>,
}

#[derive(Debug)]
enum Indices {
    Narrow(Vec<u16>),
    Wide(Arc<[u32]>),
}

impl PreparedMesh {
    /// `data`, which is not empty, as its kind is uploaded: one that stays welded and analysed, a
    /// [`changing`](MeshData::changing) one as given.
    pub(crate) fn of(data: &MeshData) -> Self {
        match data.shared_indices() {
            Some(indices) => Self::indexed(data.vertices(), indices.clone(), !data.is_changing()),
            None if data.is_changing() => Self::flat(data.vertices(), false),
            None => Self::welded(data.vertices()),
        }
    }

    /// The triangle list `vertices` as it is: no index buffer, no LOD, and `analysed` is whether it
    /// is looked at for closing.
    pub(crate) fn flat(vertices: &[Vertex], analysed: bool) -> Self {
        let cpu_vertices: Vec<Vec3> = vertices.iter().map(|v| Vec3::from(v.position)).collect();
        Self {
            vertices: pack_vertices(vertices),
            indices: None,
            bounds: Aabb::from_points(vertices.iter().map(|v| v.position)),
            closed: analysed && triangles_close(&cpu_vertices),
            cpu_vertices: Arc::new(cpu_vertices),
            cpu_lightmap: lightmap_corners(vertices),
            lod: None,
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
        #[cfg(target_arch = "wasm32")]
        let lod = None;
        Self {
            vertices: pack_vertices(vertices),
            bounds: Aabb::from_points(vertices.iter().map(|v| v.position)),
            closed: analysed && triangles_close(&cpu_vertices),
            cpu_vertices: Arc::new(cpu_vertices),
            cpu_lightmap: lightmap_corners(corners),
            lod,
            // 16-bit indices where they fit, which halves the buffer; every primitive the engine
            // makes fits. 65535 is the largest index a `u16` holds, so 65536 vertices can be named.
            indices: Some(if vertices.len() <= 65536 {
                Indices::Narrow(indices.iter().map(|&i| i as u16).collect())
            } else {
                Indices::Wide(indices)
            }),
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
        let vertices = |what, list: &[GpuVertex]| {
            buffer(what, bytemuck::cast_slice(list), wgpu::BufferUsages::VERTEX)
        };
        let indices = |bytes| buffer("IBuf", bytes, wgpu::BufferUsages::INDEX);
        let (ibuf, index_count, index_format) = match &self.indices {
            None => (None, 0, wgpu::IndexFormat::Uint32),
            Some(Indices::Narrow(list)) => (
                Some(indices(bytemuck::cast_slice(list))),
                list.len() as u32,
                wgpu::IndexFormat::Uint16,
            ),
            Some(Indices::Wide(list)) => (
                Some(indices(bytemuck::cast_slice(list))),
                list.len() as u32,
                wgpu::IndexFormat::Uint32,
            ),
        };
        let lods: Vec<&Vec<GpuVertex>> = self.lod.iter().collect();
        Mesh {
            vbuf: vertices("VBuf", &self.vertices),
            vertex_count: self.vertices.len() as u32,
            ibuf,
            index_count,
            index_format,
            center_offset,
            bounds: self.bounds,
            cpu_vertices: self.cpu_vertices,
            cpu_lightmap: self.cpu_lightmap,
            lod_first_vertices: vec![0; lods.len()],
            lod_vbufs: lods.iter().map(|lod| vertices("LOD1 VBuf", lod)).collect(),
            lod_vertex_counts: lods.iter().map(|lod| lod.len() as u32).collect(),
            closed: self.closed,
            first_vertex: 0,
            first_index: 0,
            leases: None,
            source,
        }
    }
}
