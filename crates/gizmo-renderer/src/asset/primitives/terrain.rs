use crate::components::Mesh;
use crate::renderer::Vertex;
use gizmo_math::Vec3;

impl crate::asset::AssetManager {
    /// Builds a terrain mesh from a heightmap image — see
    /// [`Terrain`](crate::components::Terrain), which holds the recipe this reads.
    pub fn create_terrain(
        device: &wgpu::Device,
        heightmap_path: &str,
        width: f32,
        depth: f32,
        max_height: f32,
    ) -> Result<(Mesh, Vec<f32>, u32, u32), crate::asset::error::AssetError> {
        let canonical = std::path::Path::new(heightmap_path)
            .canonicalize()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| heightmap_path.to_string());

        let img = image::open(&canonical)
            .map_err(|source| crate::asset::error::AssetError::ImageDecode {
                path: std::path::PathBuf::from(&canonical),
                source,
            })?
            .into_luma8(); // Grayscale format

        let (img_width, img_height) = img.dimensions();
        if img_width < 2 || img_height < 2 {
            return Err(crate::asset::error::AssetError::HeightmapTooSmall {
                path: std::path::PathBuf::from(&canonical),
                width: img_width,
                height: img_height,
            });
        }
        let heights: Vec<f32> = img.pixels().map(|p| p[0] as f32 / 255.0).collect();
        let final_vertices =
            Self::terrain_triangles(&heights, img_width, img_height, width, depth, max_height);

        let mesh = Mesh::new_indexed(
            device,
            &final_vertices,
            Vec3::ZERO,
            format!("terrain:{}", heightmap_path),
        );
        Ok((mesh, heights, img_width, img_height))
    }

    /// The terrain surface as a flat-shaded triangle list, from `heights` (row-major, `0..=1`,
    /// `cols` along X and `rows` along Z) stretched over `width × depth`, centred on the origin,
    /// `0..=max_height` tall — what [`create_terrain`](Self::create_terrain) uploads. Empty for
    /// heights that do not fit `cols × rows` or have no cell.
    ///
    /// The triangles are a [`HeightField`](gizmo_terrain::HeightField)'s — the one definition of the
    /// cell's diagonal, which `Collider::heightfield` splits along too, so the surface drawn and the
    /// surface collided with are the same two triangles. (They were the opposite diagonals until
    /// 2026-11-04: on any cell that is not flat a body rested above or inside the ground it was drawn
    /// on.) The texture coordinate repeats ten times across, for a plain textured material.
    pub fn terrain_triangles(
        heights: &[f32],
        cols: u32,
        rows: u32,
        width: f32,
        depth: f32,
        max_height: f32,
    ) -> Vec<Vertex> {
        let Some(field) = unit_field(heights, cols, rows, width, depth, max_height) else {
            return Vec::new();
        };
        let uv = |p: Vec3| [(p.x / width + 0.5) * 10.0, (p.z / depth + 0.5) * 10.0];
        let mut out = Vec::with_capacity(((cols - 1) * (rows - 1) * 6) as usize);
        for p in field.triangles() {
            let n = (p[1] - p[0]).cross(p[2] - p[0]);
            let normal = if n.length_squared() > 1e-12 {
                n.normalize()
            } else {
                Vec3::Y
            };
            for corner in p {
                out.push(Vertex {
                    position: corner.to_array(),
                    normal: normal.to_array(),
                    tex_coords: uv(corner),
                    ..Default::default()
                });
            }
        }
        out
    }

    /// The height of [`terrain_triangles`](Self::terrain_triangles)' surface at world `(x, z)`:
    /// [`HeightField::height_at`](gizmo_terrain::HeightField::height_at) of the same samples — the
    /// same cell, the same diagonal, the same plane, so what is laid on it (a road, a marker) sits on
    /// the ground as drawn. Clamped to the terrain's edge outside it; 0 for heights that do not fit
    /// `cols × rows`.
    pub fn terrain_height_at(
        heights: &[f32],
        cols: u32,
        rows: u32,
        width: f32,
        depth: f32,
        max_height: f32,
        x: f32,
        z: f32,
    ) -> f32 {
        unit_field(heights, cols, rows, width, depth, max_height)
            .map_or(0.0, |field| field.height_at(x, z))
    }
}

/// The height field of a heightmap's `0..=1` samples stretched to `width × depth × max_height`, or
/// `None` for samples that do not make one.
fn unit_field(
    heights: &[f32],
    cols: u32,
    rows: u32,
    width: f32,
    depth: f32,
    max_height: f32,
) -> Option<gizmo_terrain::HeightField> {
    if cols < 2 || rows < 2 {
        return None;
    }
    let grid = gizmo_terrain::TerrainGrid::new(
        cols,
        rows,
        gizmo_math::Vec2::new(width / (cols - 1) as f32, depth / (rows - 1) as f32),
    )
    .ok()?;
    gizmo_terrain::HeightField::from_samples(grid, heights.iter().map(|h| h * max_height).collect())
        .ok()
}
