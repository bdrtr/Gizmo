//! glTF mesh building — vertex assembly, per-vertex tangent fallback, flat-normal generation
//! and skin-weight normalization, plus the recursive `parse_gltf_node`. Extracted verbatim
//! from `loaders.rs` (pure move). `parse_gltf_node` is driven by `load_gltf_from_import`.

use super::*;
use crate::components::mesh::PreparedMesh;

/// Compute per-triangle flat normals and assign them to each vertex in the
/// triangle.  Vertices must already be in expanded (non-indexed) form and the
/// primitive mode must be `Triangles` (guaranteed by the caller).
/// glTF joint weights must form a partition of unity (sum = 1.0): the skinning
/// shader computes `Σ wᵢ·Mᵢ` WITHOUT renormalizing (shader.wgsl). Exporters and
/// quantized `KHR_mesh_quantization` weights frequently emit sums slightly ≠ 1
/// (e.g. 0.998), which scales the skin matrix and distorts the mesh. Normalize
/// whenever there is any weight; leave an all-zero weight (a non-skinned vertex)
/// untouched so the shader's `sum > 0` guard correctly keeps it unskinned.
fn normalize_skin_weights(w: [f32; 4]) -> [f32; 4] {
    let sum = w[0] + w[1] + w[2] + w[3];
    if sum > 1e-5 {
        [w[0] / sum, w[1] / sum, w[2] / sum, w[3] / sum]
    } else {
        w
    }
}

fn compute_flat_normals(vertices: &mut [Vertex]) {
    for tri in vertices.as_chunks_mut::<3>().0 {
        let v0 = Vec3::from(tri[0].position);
        let v1 = Vec3::from(tri[1].position);
        let v2 = Vec3::from(tri[2].position);

        let edge1 = v1 - v0;
        let edge2 = v2 - v0;
        let cross = edge1.cross(edge2);

        let normal = if cross.length_squared() > 1e-10 {
            cross.normalize()
        } else {
            Vec3::Y // degenerate triangle → point up
        };

        let n = [normal.x, normal.y, normal.z];
        tri[0].normal = n;
        tri[1].normal = n;
        tri[2].normal = n;
    }
}

/// The name a node's primitive is cached and drawn under (`Mesh::source`). Deterministic, and does not
/// depend on Debug formatting.
fn mesh_source(file_name: &str, node: &gltf::Node, primitive: usize) -> String {
    let name = node.name().unwrap_or("<unnamed>");
    format!("gltf_mesh_{file_name}_{name}_p{primitive}")
}

/// The meshes of a file's nodes, by node and primitive: what [`upload_gltf_meshes`] makes and
/// `parse_gltf_node` hands out.
pub(super) type NodeMeshes = std::collections::HashMap<(usize, usize), Mesh>;

/// Primitives made ready to upload, by mesh and place in it; `None` for one that has no triangles to read.
type Prepared = std::collections::HashMap<(usize, usize), Option<PreparedMesh>>;

/// What [`upload_gltf_meshes`] uploads together of `nodes`, prepared by half the cores, eight at most: the
/// other half is the game's, which may be running on. A mesh's coarser levels are most of a load: a street's
/// furniture, 146 meshes of over 20 000 corners, took one core 23 s.
#[cfg(not(target_arch = "wasm32"))]
fn prepared_side_by_side(nodes: &[gltf::Node], buffers: &[gltf::buffer::Data]) -> Prepared {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut seen = std::collections::HashSet::new();
    let mut work = Vec::new();
    for mesh in nodes.iter().filter_map(gltf::Node::mesh) {
        for (at, primitive) in mesh.primitives().enumerate() {
            if primitive.mode() == gltf::mesh::Mode::Triangles
                && primitive.material().alpha_mode() != gltf::material::AlphaMode::Blend
                && seen.insert((mesh.index(), at))
            {
                let corners = primitive
                    .indices()
                    .or(primitive.get(&gltf::Semantic::Positions));
                let corners = corners.map_or(0, |a| a.count());
                work.push((corners, (mesh.index(), at), primitive));
            }
        }
    }
    // The largest first: one begun last would be waited for alone.
    work.sort_by_key(|(corners, ..)| std::cmp::Reverse(*corners));
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let threads = (cores / 2).clamp(1, 8).min(work.len());
    let next = AtomicUsize::new(0);
    let take = || {
        let mut mine = Vec::new();
        while let Some((_, key, primitive)) = work.get(next.fetch_add(1, Ordering::Relaxed)) {
            let vertices = gltf_primitive_vertices(primitive, buffers);
            mine.push((*key, vertices.map(|v| PreparedMesh::welded(&v))));
        }
        mine
    };
    std::thread::scope(|s| {
        let others: Vec<_> = (1..threads).map(|_| s.spawn(take)).collect();
        let mut all: Prepared = take().into_iter().collect();
        for other in others {
            match other.join() {
                Ok(mine) => all.extend(mine),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        all
    })
}

/// Uploads what the nodes of `document`'s scenes draw. A glTF mesh several nodes name is uploaded once
/// and they share it — each under its own name — and a file's meshes share their buffers
/// ([`PreparedMesh::upload_together`]): its nodes with one material are drawn by one command.
///
/// Except what a file blends: a node of those has buffers of its own, since what shares them is one
/// draw, and blended draws are put in order by distance one by one.
///
/// Until 2026-12-27 every node had buffers of its own. A level of 664 nodes over 60 meshes was 664
/// uploads, and as many draws in each pass that saw them all.
pub(super) async fn upload_gltf_meshes(
    device: &wgpu::Device,
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    file_name: &str,
    pace: &Pace,
) -> NodeMeshes {
    // Each node of the scenes once, whatever the graph (see `parse_gltf_node`).
    let mut reached = std::collections::HashSet::new();
    let mut nodes: Vec<gltf::Node> = Vec::new();
    let mut waiting: Vec<gltf::Node> = document.scenes().flat_map(|s| s.nodes()).collect();
    while let Some(node) = waiting.pop() {
        if reached.insert(node.index()) {
            waiting.extend(node.children());
            nodes.push(node);
        }
    }
    nodes.sort_by_key(gltf::Node::index);

    #[cfg(not(target_arch = "wasm32"))]
    let mut ready = match pace.is_through() {
        true => prepared_side_by_side(&nodes, buffers),
        false => Default::default(),
    };
    #[cfg(target_arch = "wasm32")]
    let mut ready = Prepared::new();
    let mut made = NodeMeshes::new();
    // The primitives to upload together, and the nodes drawing each.
    let mut together: Vec<(PreparedMesh, String)> = Vec::new();
    let mut drawn_by: Vec<Vec<((usize, usize), String)>> = Vec::new();
    let mut places: std::collections::HashMap<(usize, usize), Option<usize>> = Default::default();
    for node in &nodes {
        let Some(mesh) = node.mesh() else { continue };
        for (at, primitive) in mesh.primitives().enumerate() {
            if primitive.mode() != gltf::mesh::Mode::Triangles {
                continue;
            }
            pace.rest().await;
            let source = mesh_source(file_name, node, at);
            let key = (node.index(), at);
            // glTF geometri burada düz üçgen listesi olarak açılıyor (primitive indekslerinden birebir
            // genişletilmiş), yani paylaşılan her köşe komşu üçgen sayısı kadar tekrarlanıyor. `welded`
            // onu geri topluyor (WASM'da meshopt yok → düz kalır, `welded` bunu kendi içinde hallediyor).
            let prepare = || {
                Some(PreparedMesh::welded(&gltf_primitive_vertices(
                    &primitive, buffers,
                )?))
            };
            if primitive.material().alpha_mode() == gltf::material::AlphaMode::Blend {
                if let Some(prepared) = prepare() {
                    made.insert(key, prepared.upload(device, Vec3::ZERO, source));
                }
                continue;
            }
            let place = *places.entry((mesh.index(), at)).or_insert_with(|| {
                let prepared = ready.remove(&(mesh.index(), at)).unwrap_or_else(prepare);
                together.push((prepared?, source.clone()));
                drawn_by.push(Vec::new());
                Some(together.len() - 1)
            });
            if let Some(place) = place {
                drawn_by[place].push((key, source));
            }
        }
    }
    pace.rest().await;
    let uploaded = PreparedMesh::upload_together(device, together, pace).await;
    for (mesh, nodes) in uploaded.into_iter().zip(drawn_by) {
        for (key, source) in nodes {
            let mut mesh = mesh.clone();
            mesh.source = source;
            made.insert(key, mesh);
        }
    }
    made
}

impl crate::asset::AssetManager {
    /// Materialises one glTF node and its subtree, with its `meshes`.
    ///
    /// `materialised` is the cycle-and-DAG guard, shared across every scene root of one import:
    /// a node index already in it is not descended into a second time. The glTF spec says the
    /// node graph MUST be a disjoint union of strict trees, so for a conforming file this set
    /// never fires and nothing changes — but nothing enforces it. `gltf` 1.4.1 validates index
    /// bounds and vocabulary only (`IndexOutOfBounds | Invalid | Missing | Oversize |
    /// Unsupported`); the word "cycle" does not appear in `gltf-json` at all, and children are
    /// stored as plain indices resolved lazily. So `[{children:[1]},{children:[0]}]` imports
    /// `Ok`, and both malformed shapes were reachable from the studio's asset browser — which
    /// is exactly where somebody opens a file they did not write:
    ///
    /// - a **cycle** recursed forever. Measured with this guard removed: `fatal runtime error:
    ///   stack overflow, aborting`, SIGABRT — the textbook case, unlike `gizmo-editor`'s
    ///   hierarchy panel, whose per-level egui allocations reach the allocator's limit before
    ///   the stack's. `gltf::import` runs on a worker thread, but THIS runs on the main one, so
    ///   it takes the editor and its unsaved scene with it.
    /// - a **DAG** terminates and was the quieter, worse one. Each path materialised a separate
    ///   `GltfNodeData`, re-running the primitive loop, which then re-uploaded its vertex buffers. A
    ///   file whose node `i` names node `i+1` twice gives 2^N materialisations from N nodes.
    ///
    /// A skipped node is dropped from the tree rather than shared: `GltfNodeData` owns its
    /// children, so it cannot represent a DAG, and the alternative to dropping is duplicating.
    pub(super) fn parse_gltf_node(
        &mut self,
        node: &gltf::Node,
        meshes: &mut NodeMeshes,
        materials: &[Material],
        file_name: &str,
        materialised: &mut std::collections::HashSet<usize>,
    ) -> GltfNodeData {
        let (translation, rotation, scale) = node.transform().decomposed();

        let mut primitives = Vec::new();

        if let Some(mesh) = node.mesh() {
            for (prim_i, primitive) in mesh.primitives().enumerate() {
                // Only handle triangles — skip lines, points, strips, etc.
                if primitive.mode() != gltf::mesh::Mode::Triangles {
                    tracing::error!(
                        "[GLTF WARN] Skipping non-triangle primitive (mode={:?}) on node '{}'",
                        primitive.mode(),
                        node.name().unwrap_or("<unnamed>"),
                    );
                    continue;
                }

                // (None: it has no positions.)
                let Some(mesh_comp) = meshes.remove(&(node.index(), prim_i)) else {
                    continue;
                };
                self.mesh_cache
                    .insert(mesh_source(file_name, node, prim_i), mesh_comp.clone());

                let material = primitive.material();
                primitives.push(GltfPrimitive {
                    mesh: mesh_comp,
                    material: material.index().and_then(|idx| materials.get(idx).cloned()),
                    material_name: material.name().map(str::to_owned),
                });
            }
        }

        let children = node
            .children()
            .filter(|child| materialised.insert(child.index()))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|child| self.parse_gltf_node(&child, meshes, materials, file_name, materialised))
            .collect();

        GltfNodeData {
            index: node.index(),
            name: node.name().map(str::to_owned),
            skin_index: node.skin().map(|s| s.index()),
            translation,
            rotation,
            scale,
            primitives,
            children,
        }
    }
}

/// A triangle primitive's corners as the engine's vertices, a flat triangle list — what the loader
/// uploads and what [`AssetManager::source_vertices`](crate::asset::AssetManager::source_vertices)
/// reads without a GPU. `None` for a primitive with no positions.
pub(crate) fn gltf_primitive_vertices(
    primitive: &gltf::Primitive,
    buffers: &[gltf::buffer::Data],
) -> Option<Vec<Vertex>> {
    let reader = primitive.reader(|buf| Some(&buffers[buf.index()]));

    let positions: Vec<[f32; 3]> = reader
        .read_positions()
        .map(|it| it.collect())
        .unwrap_or_default();

    if positions.is_empty() {
        return None; // nothing to upload
    }

    let supplied_normals: Option<Vec<[f32; 3]>> = reader.read_normals().map(|it| it.collect());

    let supplied_tangents: Option<Vec<[f32; 4]>> = reader.read_tangents().map(|it| it.collect());

    let tex_coords: Vec<[f32; 2]> = reader
        .read_tex_coords(0)
        .map(|it| it.into_f32().collect())
        .unwrap_or_else(|| vec![[0.0, 0.0]; positions.len()]);

    // The second set, for the lightmap (`Vertex::lightmap_uv`); none is zeroes.
    let lightmap_uvs: Option<Vec<[f32; 2]>> =
        reader.read_tex_coords(1).map(|it| it.into_f32().collect());

    // `COLOR_0`, where the primitive has one: glTF multiplies the base colour by it, and its alpha is a
    // channel of its own (a game's surface reads it, and it is a swaying vertex's weight —
    // `MeshRenderer::sway`). Dropped until 2026-12-24: every vertex came in opaque white.
    let colors: Option<Vec<[f32; 4]>> =
        reader.read_colors(0).map(|it| it.into_rgba_f32().collect());

    let joints: Option<Vec<[u16; 4]>> = reader.read_joints(0).map(|it| it.into_u16().collect());
    let weights: Option<Vec<[f32; 4]>> = reader.read_weights(0).map(|it| it.into_f32().collect());

    // Expand indexed geometry into a flat vertex list.
    let mut all_vertices: Vec<Vertex> = Vec::new();

    let make_vertex = |idx: usize| -> Vertex {
        let pos = positions[idx];

        // Safe access — attribute arrays may be shorter than positions.
        let normal = supplied_normals
            .as_ref()
            .and_then(|n| n.get(idx).copied())
            .unwrap_or([0.0, 1.0, 0.0]);
        let uv = tex_coords.get(idx).copied().unwrap_or([0.0, 0.0]);
        let j = joints
            .as_ref()
            .and_then(|js| js.get(idx))
            .map(|&[a, b, c, d]| [a as u32, b as u32, c as u32, d as u32])
            .unwrap_or([0; 4]);
        let w = normalize_skin_weights(
            weights
                .as_ref()
                .and_then(|ws| ws.get(idx))
                .copied()
                .unwrap_or([0.0; 4]),
        );

        let tangent = if let Some(ref tangents) = supplied_tangents {
            tangents.get(idx).copied().unwrap_or([1.0, 0.0, 0.0, 1.0])
        } else {
            // Calculate a dynamic tangent orthogonal to normal
            let n = gizmo_math::Vec3::from(normal);
            let t = if n.x.abs() > 0.9 {
                gizmo_math::Vec3::new(0.0, 1.0, 0.0).cross(n).normalize()
            } else {
                gizmo_math::Vec3::new(1.0, 0.0, 0.0).cross(n).normalize()
            };
            [t.x, t.y, t.z, 1.0]
        };

        Vertex {
            position: pos,
            normal,
            tex_coords: uv,
            color: colors
                .as_ref()
                .and_then(|c| c.get(idx).copied())
                .unwrap_or([1.0, 1.0, 1.0, 1.0]),
            joint_indices: j,
            joint_weights: w,
            tangent,
            lightmap_uv: lightmap_uvs
                .as_ref()
                .and_then(|l| l.get(idx).copied())
                .unwrap_or([0.0; 2]),
        }
    };

    if let Some(indices) = reader.read_indices() {
        // Triangle-list assembly: process indices in groups of 3 and
        // drop the WHOLE triangle if any index is out of bounds.
        // (Skipping a single OOB index would shift every later vertex
        // and corrupt the grouping of all following triangles.)
        let idx: Vec<u32> = indices.into_u32().collect();
        for tri in idx.as_chunks::<3>().0 {
            if tri.iter().any(|&t| (t as usize) >= positions.len()) {
                continue;
            }
            for &t in tri {
                all_vertices.push(make_vertex(t as usize));
            }
        }
    } else {
        for i in 0..positions.len() {
            all_vertices.push(make_vertex(i));
        }
    }

    // Compute flat normals when the file did not supply any.
    // We only do this for triangle lists (guaranteed above).
    if supplied_normals.is_none() {
        compute_flat_normals(&mut all_vertices);
    }
    Some(all_vertices)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A primitive's `COLOR_0` reaches its vertices — four channels, or three with an opaque alpha —
    /// and a primitive without one is opaque white, as every primitive was until it was read.
    #[test]
    fn a_primitive_s_vertex_colours_are_read() {
        // One triangle: positions, RGBA colours and RGB colours, all 32-bit floats in one buffer.
        let colours: [[f32; 4]; 3] = [
            [1.0, 0.0, 0.0, 0.25],
            [0.0, 1.0, 0.0, 0.5],
            [0.2, 0.4, 0.6, 1.0],
        ];
        let mut bytes: Vec<u8> = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            bytes.extend(p.iter().flat_map(|v| v.to_le_bytes()));
        }
        for c in colours {
            bytes.extend(c.iter().flat_map(|v| v.to_le_bytes()));
        }
        for c in colours {
            bytes.extend(c[..3].iter().flat_map(|v| v.to_le_bytes()));
        }
        let json = r#"{
          "asset": { "version": "2.0" },
          "buffers": [{ "byteLength": 120 }],
          "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 36 },
            { "buffer": 0, "byteOffset": 36, "byteLength": 48 },
            { "buffer": 0, "byteOffset": 84, "byteLength": 36 }
          ],
          "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
              "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0] },
            { "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC4" },
            { "bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC3" }
          ],
          "meshes": [{ "primitives": [
            { "attributes": { "POSITION": 0, "COLOR_0": 1 } },
            { "attributes": { "POSITION": 0, "COLOR_0": 2 } },
            { "attributes": { "POSITION": 0 } }
          ] }]
        }"#;
        let doc = gltf::Gltf::from_slice(json.as_bytes()).expect("the fixture parses");
        let buffers = [gltf::buffer::Data(bytes)];
        let read: Vec<Vec<[f32; 4]>> = doc
            .meshes()
            .next()
            .expect("a mesh")
            .primitives()
            .map(|p| {
                let vertices = gltf_primitive_vertices(&p, &buffers).expect("a triangle");
                vertices.iter().map(|v| v.color).collect()
            })
            .collect();
        assert_eq!(read[0], colours, "four channels");
        let opaque = colours.map(|[r, g, b, _]| [r, g, b, 1.0]);
        assert_eq!(read[1], opaque, "three channels, an opaque alpha");
        assert_eq!(read[2], [[1.0; 4]; 3], "no colours: opaque white");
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

    /// Nodes naming one glTF mesh share its upload, each under its own name; a file's other meshes lie
    /// beside it in the same buffers; and a blended one keeps to itself, once for each node. The cache
    /// lets the file's go when nothing else holds any of them.
    #[test]
    fn a_file_s_nodes_share_their_meshes_and_its_meshes_their_buffers() {
        let json = r#"{
          "asset": { "version": "2.0" },
          "buffers": [{ "byteLength": 72 }],
          "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 36 },
            { "buffer": 0, "byteOffset": 36, "byteLength": 36 }
          ],
          "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
              "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0] },
            { "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3",
              "min": [0.0, 0.0, 0.0], "max": [2.0, 2.0, 0.0] }
          ],
          "materials": [{}, { "alphaMode": "BLEND" }],
          "meshes": [
            { "primitives": [{ "attributes": { "POSITION": 0 }, "material": 0 }] },
            { "primitives": [{ "attributes": { "POSITION": 1 }, "material": 0 }] },
            { "primitives": [{ "attributes": { "POSITION": 0 }, "material": 1 }] }
          ],
          "nodes": [
            { "name": "a", "mesh": 0 }, { "name": "b", "mesh": 0, "children": [2] },
            { "name": "c", "mesh": 1 }, { "name": "pane", "mesh": 2 }, { "name": "pane 2", "mesh": 2 },
            { "name": "of no scene", "mesh": 1 }
          ],
          "scenes": [{ "nodes": [0, 1, 3, 4] }]
        }"#;
        let mut bytes: Vec<u8> = Vec::new();
        for size in [1.0f32, 2.0] {
            for p in [[0.0, 0.0, 0.0], [size, 0.0, 0.0], [0.0, size, 0.0]] {
                bytes.extend(p.iter().flat_map(|v: &f32| v.to_le_bytes()));
            }
        }
        let doc = gltf::Gltf::from_slice(json.as_bytes()).expect("the fixture parses");
        let mut made = at_once(upload_gltf_meshes(
            &noop(),
            &doc,
            &[gltf::buffer::Data(bytes)],
            "f.glb",
            &Pace::default(),
        ));
        assert_eq!(made.len(), 5, "each node of the scene, once");
        let mut take = |node: usize| made.remove(&(node, 0)).expect("drawn");
        let (a, b, c, pane, other) = (take(0), take(1), take(2), take(3), take(4));
        assert_eq!(a.source, "gltf_mesh_f.glb_a_p0");
        assert_eq!(b.source, "gltf_mesh_f.glb_b_p0");
        let place = |m: &Mesh| (Arc::as_ptr(&m.vbuf), m.first_vertex, m.first_index);
        assert_eq!(place(&a), place(&b), "one upload");
        assert!(Arc::ptr_eq(&a.vbuf, &c.vbuf), "one buffer");
        assert_eq!((a.first_vertex, c.first_vertex), (0, 3));
        assert_eq!(c.bounds.max.x, 2.0, "its own shape");
        #[cfg(not(target_arch = "wasm32"))]
        {
            let indices = |m: &Mesh| Arc::as_ptr(m.ibuf.as_ref().expect("indexed"));
            assert_eq!(indices(&a), indices(&c));
            assert_eq!(c.first_index, a.first_index + 2 * a.index_count);
        }
        assert!(!Arc::ptr_eq(&a.vbuf, &pane.vbuf), "blended: its own");
        assert!(!Arc::ptr_eq(&other.vbuf, &pane.vbuf), "and each node's");

        let mut assets = crate::asset::AssetManager::new();
        for mesh in [&a, &b, &c] {
            assets.mesh_cache.insert(mesh.source.clone(), mesh.clone());
        }
        drop((a, b));
        assert_eq!(assets.garbage_collect(), 0, "one of the file's is drawn");
        drop(c);
        assert_eq!(assets.garbage_collect(), 3, "none is");
    }

    fn wsum(w: [f32; 4]) -> f32 {
        w[0] + w[1] + w[2] + w[3]
    }

    /// Every node index the tree materialises, depth-first.
    fn indices(node: &GltfNodeData, out: &mut Vec<usize>) {
        out.push(node.index);
        for child in &node.children {
            indices(child, out);
        }
    }

    /// Parses `json`'s first scene root through `parse_gltf_node`, returning the node indices it
    /// materialised.
    fn materialised_indices(json: &str) -> Vec<usize> {
        let doc = gltf::Gltf::from_slice(json.as_bytes()).expect("the fixture parses");
        let mut manager = crate::asset::AssetManager::new();
        let mut seen = std::collections::HashSet::new();
        let root = doc
            .scenes()
            .next()
            .expect("a scene")
            .nodes()
            .next()
            .expect("a root");
        seen.insert(root.index());
        let tree = manager.parse_gltf_node(
            &root,
            &mut NodeMeshes::new(),
            &[],
            "fixture.gltf",
            &mut seen,
        );
        let mut out = Vec::new();
        indices(&tree, &mut out);
        out
    }

    /// A cyclic node graph must not recurse forever.
    ///
    /// The glTF spec says the node graph is a disjoint union of strict trees, but nothing
    /// enforces it: `gltf` 1.4.1 validates index bounds and vocabulary only, children are plain
    /// lazily-resolved indices, and this document imports `Ok`. The pre-fix failure is not a
    /// hang — the recursion allocates a `GltfNodeData` per level — so it ends the process, on
    /// the main thread, taking the editor and its unsaved scene with it.
    #[test]
    fn a_cyclic_node_graph_terminates_instead_of_recursing_forever() {
        let json = r#"{
          "asset": { "version": "2.0" },
          "scenes": [ { "nodes": [0] } ],
          "nodes": [ { "children": [1] }, { "children": [0] } ]
        }"#;
        let out = materialised_indices(json);
        // Reaching this line at all is the assertion. The identities are the evidence that the
        // walk did the work rather than bailing out at the root.
        assert_eq!(
            out,
            vec![0, 1],
            "each node of the cycle materialised exactly once"
        );
    }

    /// A node named as a child twice must be materialised once.
    ///
    /// This one terminates on its own, which is what makes it the quieter and more expensive
    /// half: each path used to materialise a SEPARATE subtree, re-running the primitive loop and
    /// re-uploading its vertex buffers (`mesh_cache` is written at the end of that loop and never
    /// consulted before it). A ladder whose node `i` names node `i+1` twice turns N nodes into
    /// 2^N materialisations from a file of a few hundred bytes.
    #[test]
    fn a_node_named_twice_is_materialised_once() {
        let json = r#"{
          "asset": { "version": "2.0" },
          "scenes": [ { "nodes": [0] } ],
          "nodes": [
            { "children": [1, 2] },
            { "children": [3] },
            { "children": [3] },
            {}
          ]
        }"#;
        let out = materialised_indices(json);
        assert_eq!(out.len(), 4, "0, 1, 2, 3 — node 3 once, not twice: {out:?}");
        assert_eq!(out.iter().filter(|&&i| i == 3).count(), 1);
    }

    #[test]
    fn skin_weights_normalize_to_unity() {
        // Sum < 1 → ölçeklenip 1'e çıkar.
        let w = normalize_skin_weights([0.25, 0.25, 0.0, 0.0]);
        assert!((wsum(w) - 1.0).abs() < 1e-6, "sum={}", wsum(w));
        assert!((w[0] - 0.5).abs() < 1e-6 && (w[1] - 0.5).abs() < 1e-6);

        // Sum > 1 → küçültülüp 1'e iner, oranlar korunur.
        let w = normalize_skin_weights([0.3, 0.3, 0.3, 0.3]);
        assert!((wsum(w) - 1.0).abs() < 1e-6);
        for c in w {
            assert!((c - 0.25).abs() < 1e-6);
        }

        // Zaten 1 → değişmez.
        let w = normalize_skin_weights([0.5, 0.5, 0.0, 0.0]);
        assert!((wsum(w) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn skin_weights_all_zero_preserved() {
        // Skinless vertex: [0,0,0,0] DOKUNULMAZ ki shader'ın `sum > 0` guard'ı
        // onu doğru şekilde unskinned tutsun (yoksa skinless mesh bozulurdu).
        assert_eq!(normalize_skin_weights([0.0; 4]), [0.0; 4]);
    }

    #[test]
    fn skin_weights_arbitrary_sum_to_one() {
        for w in [
            [0.1, 0.2, 0.3, 0.05],
            [0.9, 0.05, 0.02, 0.0],
            [2.0, 1.0, 0.5, 0.5],
        ] {
            let n = normalize_skin_weights(w);
            assert!(
                (wsum(n) - 1.0).abs() < 1e-5,
                "input {w:?} → {n:?} sum {}",
                wsum(n)
            );
        }
    }
}
