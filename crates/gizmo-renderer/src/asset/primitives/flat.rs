use crate::components::Mesh;
use crate::renderer::Vertex;
use gizmo_math::Vec3;

impl crate::asset::AssetManager {
    /// Builds a simple horizontal plane.
    /// The plane's vertices (in the XZ plane, facing +Y). Pure data — no device needed, so the
    /// winding test can reach it directly.
    pub(crate) fn plane_data(size: f32) -> Vec<Vertex> {
        let half = size / 2.0;
        let y = 0.0;
        let def_j = [0; 4];
        let def_w = [0.0; 4];
        let vtx = |position: [f32; 3], tex_coords: [f32; 2]| Vertex {
            position,
            color: [1.0, 1.0, 1.0, 1.0],
            normal: [0.0, 1.0, 0.0],
            tex_coords,
            joint_indices: def_j,
            joint_weights: def_w,
            ..Default::default()
        };
        let a = ([-half, y, -half], [0.0, 0.0]);
        let b = ([half, y, -half], [size, 0.0]);
        let c = ([half, y, half], [size, size]);
        let d = ([-half, y, half], [0.0, size]);
        // Üstten bakışta CCW (sağ-el normali = +Y) → Ccw+Back-cull pipeline'ında
        // üstten görünür. (Eskiden CW idi → düzlem üstten bakınca culllanıyordu.)
        vec![
            vtx(a.0, a.1),
            vtx(c.0, c.1),
            vtx(b.0, b.1), // Üçgen 1: A→C→B
            vtx(a.0, a.1),
            vtx(d.0, d.1),
            vtx(c.0, c.1), // Üçgen 2: A→D→C
        ]
    }

    /// A square in the XZ plane, facing up.
    pub fn create_plane(device: &wgpu::Device, size: f32) -> Mesh {
        let vertices = Self::plane_data(size);
        Mesh::new_indexed(device, &vertices, Vec3::ZERO, format!("plane_{}", size))
    }

    /// The same square, cut into `segments`×`segments` cells. Pure data.
    ///
    /// [`plane_data`](Self::plane_data) is four vertices, which is enough for anything that
    /// shades a flat surface and not enough for anything that *moves* one. `water.wgsl` displaces
    /// per vertex, so a Gerstner ocean built on the four-vertex plane is a quad with four moving
    /// corners — the waves are in the shader and there is no geometry for them to happen on.
    ///
    /// Winding, normals and the world-unit UVs match `plane_data` exactly, so the two are
    /// interchangeable everywhere except in how much surface there is to bend.
    pub(crate) fn plane_subdivided_data(size: f32, segments: u32) -> Vec<Vertex> {
        let segments = segments.max(1);
        let half = size / 2.0;
        let step = size / segments as f32;
        let def_j = [0; 4];
        let def_w = [0.0; 4];
        // UVs are in world units, as in `plane_data`: the corner at −half maps to 0.
        let vtx = |x: f32, z: f32| Vertex {
            position: [x, 0.0, z],
            color: [1.0, 1.0, 1.0, 1.0],
            normal: [0.0, 1.0, 0.0],
            tex_coords: [x + half, z + half],
            joint_indices: def_j,
            joint_weights: def_w,
            ..Default::default()
        };

        let mut vertices = Vec::with_capacity((segments * segments * 6) as usize);
        for iz in 0..segments {
            let z0 = -half + iz as f32 * step;
            let z1 = z0 + step;
            for ix in 0..segments {
                let x0 = -half + ix as f32 * step;
                let x1 = x0 + step;
                // Same two triangles as `plane_data`, per cell: A→C→B then A→D→C, which is CCW
                // seen from +Y and therefore visible in the Ccw + back-cull pipelines.
                vertices.push(vtx(x0, z0));
                vertices.push(vtx(x1, z1));
                vertices.push(vtx(x1, z0));
                vertices.push(vtx(x0, z0));
                vertices.push(vtx(x0, z1));
                vertices.push(vtx(x1, z1));
            }
        }
        vertices
    }

    /// A square in the XZ plane facing up, cut into `segments`×`segments` cells.
    ///
    /// Reach for this instead of [`create_plane`](Self::create_plane) when a shader displaces
    /// vertices — a water surface, a flag, a heat haze. `segments` is clamped to at least 1, at
    /// which point this *is* `create_plane`.
    pub fn create_plane_subdivided(device: &wgpu::Device, size: f32, segments: u32) -> Mesh {
        let vertices = Self::plane_subdivided_data(size, segments);
        Mesh::new_indexed(
            device,
            &vertices,
            Vec3::ZERO,
            format!("plane_{size}_{segments}"),
        )
    }

    /// The vertices of a round disc (a circular base), facing +Y. Pure data.
    pub(crate) fn circle_data(radius: f32, segments: u32) -> Vec<Vertex> {
        let segments = segments.max(3);
        let mut vertices = Vec::with_capacity((segments * 3) as usize);

        let center = [0.0, 0.0, 0.0];
        let normal = [0.0, 1.0, 0.0];
        let def_j = [0; 4];
        let def_w = [0.0; 4];
        let vtx = |position: [f32; 3], tex_coords: [f32; 2]| Vertex {
            position,
            color: [1.0, 1.0, 1.0, 1.0],
            normal,
            tex_coords,
            joint_indices: def_j,
            joint_weights: def_w,
            ..Default::default()
        };

        for i in 0..segments {
            let angle1 = (i as f32 / segments as f32) * std::f32::consts::PI * 2.0;
            let angle2 = ((i + 1) as f32 / segments as f32) * std::f32::consts::PI * 2.0;

            let p1 = [radius * angle1.cos(), 0.0, radius * angle1.sin()];
            let p2 = [radius * angle2.cos(), 0.0, radius * angle2.sin()];

            let uv_center = [0.5, 0.5];
            let uv1 = [0.5 + 0.5 * angle1.cos(), 0.5 + 0.5 * angle1.sin()];
            let uv2 = [0.5 + 0.5 * angle2.cos(), 0.5 + 0.5 * angle2.sin()];

            // CCW sarım (Center → P2 → P1) → sağ-el normali +Y, üstten görünür.
            // (Eskiden Center→P1→P2 idi → disk üstten bakınca culllanıyordu.)
            vertices.push(vtx(center, uv_center));
            vertices.push(vtx(p2, uv2));
            vertices.push(vtx(p1, uv1));
        }
        vertices
    }

    /// A filled disc in the XZ plane, facing up.
    pub fn create_circle(device: &wgpu::Device, radius: f32, segments: u32) -> Mesh {
        let vertices = Self::circle_data(radius, segments);
        Mesh::new_indexed(
            device,
            &vertices,
            Vec3::ZERO,
            format!("circle_{}_{}", radius, segments),
        )
    }

    /// The infinite grid mesh drawn on the GPU for editor scenes (a single quad). The grid
    /// itself is drawn mathematically inside the shader.
    pub fn create_editor_grid_mesh(device: &wgpu::Device, extents: f32) -> Mesh {
        let mut vertices = Vec::new();
        // Zemin boyunca devasa bir XY (veya XZ düzleminde) quad oluştur.
        let scale = extents;
        let v = [
            [-scale, 0.0, -scale],
            [scale, 0.0, -scale],
            [scale, 0.0, scale],
            [-scale, 0.0, scale],
        ];

        let indices = [0, 2, 1, 0, 3, 2];
        for i in indices {
            vertices.push(Vertex {
                position: v[i],
                color: [1.0, 1.0, 1.0, 1.0],
                normal: [0.0, 1.0, 0.0],
                tex_coords: [0.0, 0.0],
                joint_indices: [0; 4],
                joint_weights: [0.0; 4],
                ..Default::default()
            });
        }

        Mesh::new_indexed(device, &vertices, Vec3::ZERO, "editor_grid".to_string())
    }

    /// Builds a 2D sprite quad (in the XY plane, parallel to the camera).
    /// With an orthographic projection this is what makes 2D games possible.
    pub fn create_sprite_quad(device: &wgpu::Device, width: f32, height: f32) -> Mesh {
        Mesh::new_indexed(
            device,
            &Self::sprite_quad_data(width, height),
            Vec3::ZERO,
            format!("sprite_quad_{width}_{height}"),
        )
    }

    /// [`create_sprite_quad`](Self::create_sprite_quad)'s triangle list.
    pub(crate) fn sprite_quad_data(width: f32, height: f32) -> Vec<Vertex> {
        let hw = width / 2.0;
        let hh = height / 2.0;
        let def_j = [0; 4];
        let def_w = [0.0; 4];

        // XY düzleminde dörtgen (Z=0), kameraya bakan yön +Z
        let vertices = [
            Vertex {
                position: [-hw, -hh, 0.0],
                color: [1.0, 1.0, 1.0, 1.0],
                normal: [0.0, 0.0, 1.0],
                tex_coords: [0.0, 1.0],
                joint_indices: def_j,
                joint_weights: def_w,
                ..Default::default()
            },
            Vertex {
                position: [hw, -hh, 0.0],
                color: [1.0, 1.0, 1.0, 1.0],
                normal: [0.0, 0.0, 1.0],
                tex_coords: [1.0, 1.0],
                joint_indices: def_j,
                joint_weights: def_w,
                ..Default::default()
            },
            Vertex {
                position: [hw, hh, 0.0],
                color: [1.0, 1.0, 1.0, 1.0],
                normal: [0.0, 0.0, 1.0],
                tex_coords: [1.0, 0.0],
                joint_indices: def_j,
                joint_weights: def_w,
                ..Default::default()
            },
            Vertex {
                position: [hw, hh, 0.0],
                color: [1.0, 1.0, 1.0, 1.0],
                normal: [0.0, 0.0, 1.0],
                tex_coords: [1.0, 0.0],
                joint_indices: def_j,
                joint_weights: def_w,
                ..Default::default()
            },
            Vertex {
                position: [-hw, hh, 0.0],
                color: [1.0, 1.0, 1.0, 1.0],
                normal: [0.0, 0.0, 1.0],
                tex_coords: [0.0, 0.0],
                joint_indices: def_j,
                joint_weights: def_w,
                ..Default::default()
            },
            Vertex {
                position: [-hw, -hh, 0.0],
                color: [1.0, 1.0, 1.0, 1.0],
                normal: [0.0, 0.0, 1.0],
                tex_coords: [0.0, 1.0],
                joint_indices: def_j,
                joint_weights: def_w,
                ..Default::default()
            },
        ];

        vertices.to_vec()
    }
}
