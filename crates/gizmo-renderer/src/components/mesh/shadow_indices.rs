//! The index list a shadow map draws a mesh by ([`shadow_indices`]).

/// The triangles `indices` makes of `vertices` again, for a pass that reads only where a vertex is and which
/// joints it follows: vertices that differ in nothing else are drawn as one, the first of them, and the
/// triangles are in the order that shades the fewest. The same triangles, wound the same way.
///
/// A corner where two faces meet hard, or two pieces of a texture, is a vertex for each; a shadow map
/// shaded them all, and vertices are what one costs. The parts of a game character lose two in five.
///
/// `None` where that saves less than a tenth of the vertices: the list is as long as the mesh's own.
pub(super) fn shadow_indices(
    vertices: &[crate::gpu_types::Vertex],
    indices: &[u32],
) -> Option<Vec<u32>> {
    // By their bits; an unweighted joint moves nothing.
    #[repr(C)]
    #[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
    struct Corner {
        position: [f32; 3],
        joints: [u32; 4],
        weights: [f32; 4],
    }
    let corners: Vec<Corner> = vertices
        .iter()
        .map(|v| Corner {
            position: v.position,
            joints: std::array::from_fn(|i| match v.joint_weights[i] == 0.0 {
                true => 0,
                false => v.joint_indices[i],
            }),
            weights: v.joint_weights,
        })
        .collect();
    let (count, remap) = meshopt::generate_vertex_remap(&corners, None);
    if count * 10 > vertices.len() * 9 {
        return None;
    }
    let mut first = vec![u32::MAX; count];
    for (i, &to) in remap.iter().enumerate() {
        let first = &mut first[to as usize];
        *first = (*first).min(i as u32);
    }
    let welded: Vec<u32> = indices.iter().map(|&i| remap[i as usize]).collect();
    Some(
        meshopt::optimize_vertex_cache(&welded, count)
            .iter()
            .map(|&i| first[i as usize])
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu_types::Vertex;

    /// A strip of `n` squares along x whose every triangle has corners of its own, by their normals, and
    /// whose far half follows another joint.
    fn strip(n: usize) -> (Vec<Vertex>, Vec<u32>) {
        let mut vertices = Vec::new();
        for i in 0..n {
            for (t, [x, y]) in [[0, 0], [1, 0], [1, 1], [0, 0], [1, 1], [0, 1]]
                .into_iter()
                .enumerate()
            {
                let x = (i + x) as f32;
                vertices.push(Vertex {
                    position: [x, y as f32, 0.0],
                    normal: [(i * 2 + t / 3) as f32, 0.0, 1.0],
                    joint_indices: [u32::from(x > n as f32 / 2.0), 7, 0, 0],
                    joint_weights: [1.0, 0.0, 0.0, 0.0],
                    ..Default::default()
                });
            }
        }
        let indices = (0..vertices.len() as u32).collect();
        (vertices, indices)
    }

    /// Each triangle as what a shadow reads of its corners, from its least corner on, so that where it
    /// starts does not matter and which way it is wound does; sorted.
    fn drawn(vertices: &[Vertex], indices: &[u32]) -> Vec<[[u32; 4]; 3]> {
        let mut triangles: Vec<_> = indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let mut t = t.map(|i| {
                    let v = &vertices[i as usize];
                    let [x, y, z] = v.position.map(f32::to_bits);
                    [x, y, z, v.joint_indices[0]]
                });
                let least = (0..3).min_by_key(|&i| t[i]).unwrap();
                t.rotate_left(least);
                t
            })
            .collect();
        triangles.sort_unstable();
        triangles
    }

    /// The same triangles, wound the same, of as many vertices as there are places.
    #[test]
    fn the_same_triangles_of_fewer_vertices() {
        let (vertices, indices) = strip(40);
        let list = shadow_indices(&vertices, &indices).expect("six corners a square, two places");
        assert_eq!(drawn(&vertices, &list), drawn(&vertices, &indices));
        let used: std::collections::HashSet<u32> = list.iter().copied().collect();
        assert_eq!((indices.len(), used.len()), (240, 82));
    }

    /// Two vertices in one place that follow different joints part when the joints do: they stay two.
    #[test]
    fn a_seam_between_joints_stays_open() {
        let (mut vertices, indices) = strip(2);
        for (i, v) in vertices.iter_mut().enumerate() {
            v.joint_indices[0] = (i / 6) as u32;
        }
        let list = shadow_indices(&vertices, &indices).unwrap();
        assert_eq!(drawn(&vertices, &list), drawn(&vertices, &indices));
        let used: std::collections::HashSet<u32> = list.iter().copied().collect();
        assert_eq!(used.len(), 8);
    }

    /// A mesh whose vertices differ in place already has no second list.
    #[test]
    fn a_smooth_mesh_has_none() {
        let vertices: Vec<Vertex> = (0..30)
            .map(|i| Vertex {
                position: [i as f32, (i * i) as f32, 0.0],
                ..Default::default()
            })
            .collect();
        assert_eq!(
            shadow_indices(&vertices, &(0..30).collect::<Vec<_>>()),
            None
        );
    }
}
