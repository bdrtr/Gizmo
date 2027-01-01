//! The coarser index lists a mesh is drawn by where it is small on screen ([`coarser_levels`]).

/// One of [`Mesh::coarser`](super::Mesh::coarser): fewer triangles of the same vertices.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoarserLevel {
    /// Where its indices start in [`Mesh::ibuf`](super::Mesh::ibuf).
    pub first_index: u32,
    /// Where the same triangles start wound the other way, for an instance whose transform mirrors the mesh
    /// ([`Mesh::mirrored_indices`](super::Mesh::mirrored_indices)).
    pub mirrored_index: u32,
    /// How many there are.
    pub index_count: u32,
    /// How far its surface is from the mesh's at most, as a share of the radius of the mesh's box. Never
    /// less than the level before it.
    pub error: f32,
}

/// Index lists over `vertices`, each with about half the triangles of the one before, and the error of
/// each ([`CoarserLevel::error`]). Empty for a mesh of few triangles: without joints, of no more corners than
/// [`LOD_MIN_CORNERS`](super::LOD_MIN_CORNERS).
///
/// The surface is what is held to: a vertex keeps its normal and UVs, and what moves them counts as error
/// too, a little. Collapses stay among the mesh's own vertices, so a level needs no vertices of its own
/// and is skinned by the same joints.
///
/// Without joints it may also collapse across a seam of the texture, which counts by how far the UVs are
/// apart. A scan is unwrapped into hundreds of pieces: held to their edges, a 66 000-triangle boulder
/// had no level at all and a 150 000-triangle coral stopped at 5 000; freed, they go to 32 and 72, each
/// level off by less than the one held to the seams.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn coarser_levels(
    vertices: &[crate::gpu_types::Vertex],
    indices: &[u32],
) -> Vec<(Vec<u32>, f32)> {
    /// Fewer triangles than this are not worth a list, nor is a list of fewer worth another.
    const FEWEST: usize = 32;
    /// What a unit of normal and of UV weighs beside the mesh's own size.
    const WEIGHTS: [f32; 5] = [0.05, 0.05, 0.05, 0.1, 0.1];
    /// Past this share of its size a level is another shape.
    const MOST: f32 = 0.25;
    let skinned = vertices.iter().any(|v| v.joint_weights != [0.0; 4]);
    let fewest = match skinned {
        true => FEWEST * 3,
        false => super::LOD_MIN_CORNERS + 1,
    };
    if indices.len() < fewest {
        return Vec::new();
    }
    let options = match skinned {
        true => meshopt::SimplifyOptions::Prune,
        false => meshopt::SimplifyOptions::Prune | meshopt::SimplifyOptions::Permissive,
    };
    let Ok(adapter) = meshopt::VertexDataAdapter::new(
        bytemuck::cast_slice(vertices),
        std::mem::size_of::<crate::gpu_types::Vertex>(),
        0,
    ) else {
        return Vec::new();
    };
    let attributes: Vec<f32> = vertices
        .iter()
        .flat_map(|v| {
            let ([x, y, z], [s, t]) = (v.normal, v.tex_coords);
            [x, y, z, s, t]
        })
        .collect();
    let locks = vec![false; vertices.len()];
    // meshopt's errors are shares of the box's longest side; ours of its radius.
    let bounds = gizmo_math::Aabb::from_points(vertices.iter().map(|v| v.position));
    let size = bounds.max - bounds.min;
    let radius = size.length() * 0.5;
    if radius <= 0.0 {
        return Vec::new();
    }
    let share = meshopt::simplify_scale(&adapter) / radius;
    let mut levels: Vec<(Vec<u32>, f32)> = Vec::new();
    loop {
        let from = levels.last().map_or(indices, |l| &l.0[..]);
        if from.len() < FEWEST * 3 {
            break;
        }
        let mut error = 0.0;
        let list = meshopt::simplify_with_attributes_and_locks(
            from,
            &adapter,
            &attributes,
            &WEIGHTS,
            std::mem::size_of::<[f32; 5]>(),
            &locks,
            from.len() / 6 * 3,
            MOST,
            options,
            Some(&mut error),
        );
        // (Seams and borders it cannot cross leave it no smaller.)
        if list.is_empty() || list.len() * 5 > from.len() * 4 {
            break;
        }
        // Each is made from the one before: what it is off by is on top of that.
        let before = levels.last().map_or(0.0, |l| l.1);
        let list = meshopt::optimize_vertex_cache(&list, vertices.len());
        levels.push((list, before + error * share));
    }
    levels
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::gpu_types::Vertex;

    /// A ball, welded: its vertices and indices, `skinned` to one joint or to none.
    fn ball(skinned: bool) -> (Vec<Vertex>, Vec<u32>) {
        let mut list = crate::asset::AssetManager::sphere_data(1.0, 24, 32);
        for v in &mut list {
            v.joint_weights = [f32::from(u8::from(skinned)), 0.0, 0.0, 0.0];
        }
        let (count, indices) = meshopt::generate_vertex_remap(&list, None);
        let mut vertices = vec![Vertex::default(); count];
        for (v, &i) in list.iter().zip(&indices) {
            vertices[i as usize] = *v;
        }
        (vertices, indices)
    }

    /// Each level has at most four fifths of the triangles of the one before, all of the mesh's own
    /// vertices, and is off by more; and no point of it is further from the ball than it says.
    #[test]
    fn each_level_is_coarser_and_says_how_far_off_it_is() {
        let (vertices, indices) = ball(true);
        let levels = coarser_levels(&vertices, &indices);
        assert!(levels.len() >= 3, "{} levels", levels.len());
        let (mut count, mut off) = (indices.len(), 0.0);
        for (list, error) in &levels {
            assert!(list.len() % 3 == 0 && list.len() * 5 <= count * 4);
            assert!(*error >= off, "{error} after {off}");
            let at = |i: u32| gizmo_math::Vec3::from(vertices[i as usize].position);
            let deepest = list.as_chunks::<3>().0.iter().map(|&[a, b, c]| {
                let middle = (at(a) + at(b) + at(c)) / 3.0;
                1.0 - middle.length()
            });
            let deepest = deepest.fold(0.0, f32::max) / 3f32.sqrt();
            assert!(deepest <= error * 1.5 + 0.02, "{deepest} off, {error} said");
            (count, off) = (list.len(), *error);
        }
    }

    /// What is small already has none; without joints, nor has what is not past `LOD_MIN_CORNERS`.
    #[test]
    fn only_a_mesh_with_triangles_to_spare_has_levels() {
        let (vertices, indices) = ball(false);
        assert!(coarser_levels(&vertices, &indices).is_empty());
        let (vertices, indices) = ball(true);
        assert!(coarser_levels(&vertices, &indices[..30]).is_empty());
    }

    /// A still mesh whose every square is a piece of the texture of its own, as a scan's patches are: each
    /// vertex is on a seam, and it has levels all the same.
    #[test]
    fn a_still_mesh_in_pieces_has_levels() {
        const N: usize = 64;
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for (i, j) in (0..N).flat_map(|i| (0..N).map(move |j| (i, j))) {
            let first = vertices.len() as u32;
            for (a, b) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
                let (x, z) = ((i + a) as f32 / N as f32, (j + b) as f32 / N as f32);
                vertices.push(Vertex {
                    position: [x, 0.05 * (6.0 * x).sin() * (5.0 * z).cos(), z],
                    normal: [0.0, 1.0, 0.0],
                    tex_coords: [
                        ((i * 7 + j * 3) % 8 + a) as f32 * 0.1,
                        ((i * 5 + j) % 8 + b) as f32 * 0.1,
                    ],
                    ..Vertex::default()
                });
            }
            indices.extend([0, 1, 2, 0, 2, 3].map(|c| first + c));
        }
        let levels = coarser_levels(&vertices, &indices);
        assert!(levels.len() >= 3, "{} levels", levels.len());
    }
}
