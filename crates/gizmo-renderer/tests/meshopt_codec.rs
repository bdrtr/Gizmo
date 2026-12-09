//! The meshopt decoders (`asset::loaders::meshopt`) against meshoptimizer 0.25 itself: the
//! reference library encoded each stream and decoded it, and the Rust decoders must give the same
//! bytes (`tools/meshopt-fixtures/gen.cpp` writes the fixture).

use gizmo_renderer::asset::loaders::meshopt::{self, Filter};

fn bytes(h: &str) -> Vec<u8> {
    (0..h.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())
        .collect()
}

fn fnv(b: &[u8]) -> String {
    let mut h: u64 = 1469598103934665603;
    for &x in b {
        h ^= x as u64;
        h = h.wrapping_mul(1099511628211);
    }
    format!("{h:016x}")
}

#[test]
fn every_stream_decodes_to_the_reference_bytes() {
    let mut checked = [0usize; 4];
    for line in include_str!("fixtures/meshopt.txt").lines() {
        let p: Vec<&str> = line.split(' ').collect();
        match p[0] {
            "vertex" => {
                let (count, size): (usize, usize) = (p[1].parse().unwrap(), p[2].parse().unwrap());
                let out = meshopt::decode_vertex_buffer(count, size, &bytes(p[3]))
                    .unwrap_or_else(|e| panic!("vertex {count}x{size}: {e}"));
                assert_eq!(
                    fnv(&out),
                    p[4],
                    "vertex {count}x{size} (header {})",
                    &p[3][..2]
                );
                checked[0] += 1;
            }
            "triangles" | "sequence" => {
                let count: usize = p[1].parse().unwrap();
                let enc = bytes(p[2]);
                let out = if p[0] == "triangles" {
                    meshopt::decode_index_buffer(count, &enc)
                } else {
                    meshopt::decode_index_sequence(count, &enc)
                }
                .unwrap_or_else(|e| panic!("{} {count}: {e}", p[0]));
                let raw: Vec<u8> = out.iter().flat_map(|i| i.to_le_bytes()).collect();
                assert_eq!(fnv(&raw), p[3], "{} {count} (header {})", p[0], &p[2][..2]);
                checked[1] += 1;
            }
            "filter" => {
                let filter = match p[1] {
                    "octahedral" => Filter::Octahedral,
                    "quaternion" => Filter::Quaternion,
                    "exponential" => Filter::Exponential,
                    _ => Filter::Color,
                };
                let (count, stride): (usize, usize) =
                    (p[2].parse().unwrap(), p[3].parse().unwrap());
                let mut data = bytes(p[4]);
                meshopt::decode_filter(filter, &mut data, count, stride).unwrap();
                assert_eq!(data, bytes(p[5]), "filter {} stride {stride}", p[1]);
                checked[2] += 1;
            }
            other => panic!("unknown fixture line {other}"),
        }
    }
    assert!(
        checked[0] >= 50 && checked[1] >= 10 && checked[2] >= 7,
        "{checked:?}"
    );
}

#[test]
fn a_truncated_or_foreign_stream_is_an_error_not_a_panic() {
    let line = include_str!("fixtures/meshopt.txt")
        .lines()
        .find(|l| l.starts_with("vertex 257 12"))
        .unwrap();
    let p: Vec<&str> = line.split(' ').collect();
    let enc = bytes(p[3]);
    for cut in [0, 1, 10, enc.len() / 2, enc.len() - 1] {
        assert!(
            meshopt::decode_vertex_buffer(257, 12, &enc[..cut]).is_err(),
            "cut at {cut}"
        );
    }
    let mut longer = enc.clone();
    longer.push(0);
    assert!(meshopt::decode_vertex_buffer(257, 12, &longer).is_err());
    assert!(meshopt::decode_index_buffer(3, &[0x10; 40]).is_err());
    assert!(
        meshopt::decode_vertex_buffer(4, 6, &enc).is_err(),
        "a size that is not a multiple of four"
    );
}

/// A file as gltfpack writes one — quantized positions under a node scale, octahedral normals,
/// every view compressed — is rewritten into one the `gltf` crate imports, with the geometry it
/// encodes. The `gltf` crate alone refuses it (`extensionsRequired`).
#[test]
fn a_compressed_quantized_glb_imports_with_its_geometry() {
    use gizmo_renderer::asset::loaders::gltf_compat;
    let bytes = include_bytes!("fixtures/meshopt_cube.glb");
    assert!(
        gltf::Gltf::from_slice(bytes).is_err(),
        "premise: the gltf crate refuses the file as it is"
    );
    let plain = gltf_compat::normalize(bytes, None)
        .expect("rewrites")
        .expect("the file requires the extensions");
    let (doc, buffers, _) = gltf::import_slice(&plain).expect("the rewritten file imports");
    let prim = doc.meshes().next().unwrap().primitives().next().unwrap();
    let r = prim.reader(|b| Some(&buffers[b.index()]));
    let pos: Vec<[f32; 3]> = r.read_positions().unwrap().collect();
    let nrm: Vec<[f32; 3]> = r.read_normals().unwrap().collect();
    let uv: Vec<[f32; 2]> = r.read_tex_coords(0).unwrap().into_f32().collect();
    let idx: Vec<u32> = r.read_indices().unwrap().into_u32().collect();
    assert_eq!(
        (pos.len(), nrm.len(), uv.len(), idx.len()),
        (24, 24, 24, 36)
    );
    for p in &pos {
        assert!(
            p.iter().all(|c| (c.abs() - 1.0).abs() < 1e-4),
            "a corner at ±1 before the node's scale: {p:?}"
        );
    }
    for (k, n) in nrm.iter().enumerate() {
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        assert!((len - 1.0).abs() < 0.02, "normal {k} {n:?}");
        // The face's normal points out of the face: along the corner's one ±1 coordinate it shares with its face.
        let face = k / 4;
        let axis = face / 2;
        assert!(
            (n[axis] - pos[k][axis]).abs() < 0.02,
            "normal {k} {n:?} at {:?}",
            pos[k]
        );
    }
    assert!(
        uv.iter().all(|t| t.iter().all(|c| *c == 0.0 || *c == 1.0)),
        "{uv:?}"
    );
    assert!(idx.iter().all(|&i| i < 24));
    let node = doc.nodes().next().unwrap();
    assert_eq!(node.transform().decomposed().2, [0.5, 0.5, 0.5]);
    let acc = prim.get(&gltf::Semantic::Positions).unwrap();
    assert_eq!(
        acc.min().unwrap().as_array().unwrap()[0].as_f64().unwrap(),
        -1.0,
        "bounds dequantized too"
    );
}
