//! [`HeightField`]: heights in metres on a [`TerrainGrid`], and the surface they make.

use gizmo_math::{Vec2, Vec3};
use gizmo_physics_core::Collider;

use crate::{SampleRegion, TerrainError, TerrainGrid};

/// The ground's heights, in metres, one per sample of a [`TerrainGrid`] — held by the game, read and
/// edited in memory, with no GPU.
///
/// The surface is the grid's triangles ([`TerrainGrid::cell_corners`]) through those heights, and
/// everything here agrees on it to the float: [`height_at`](Self::height_at) is the plane of the
/// triangle a point is in, [`triangles`](Self::triangles) are what a renderer draws (the engine's
/// `gizmo_renderer::ground::ground_vertices` draws exactly these), and [`collider`](Self::collider)
/// is a heightfield split along the same diagonal. A simulation that asks "how high is the ground
/// here" on a server with no renderer gets the number the player sees.
///
/// Edits: [`set_height`](Self::set_height) one sample at a time, or
/// [`flatten`](Self::flatten) a building's footprint. A field remembers which samples a footprint
/// levelled (**pinned** samples), so that the falloff of a later footprint next to it does not tilt
/// it; see [`Flatten`](crate::Flatten).
///
/// Deterministic: the same edits on the same field give the same samples, bit for bit, on one
/// platform — the engine's determinism contract (`f32`, same-platform).
#[derive(Clone, Debug, PartialEq)]
pub struct HeightField {
    pub(crate) grid: TerrainGrid,
    pub(crate) heights: Vec<f32>,
    pub(crate) pinned: Vec<bool>,
}

impl HeightField {
    /// A flat field, every sample at `height`.
    #[must_use]
    pub fn flat(grid: TerrainGrid, height: f32) -> Self {
        let n = grid.sample_count();
        Self {
            grid,
            heights: vec![height; n],
            pinned: vec![false; n],
        }
    }

    /// A field whose sample at `(x, z)` (field frame) is `height(Vec2::new(x, z))` — hills made in
    /// code.
    ///
    /// # Errors
    ///
    /// [`TerrainError::NotFinite`] when `height` gives a NaN or an infinity.
    pub fn from_fn(
        grid: TerrainGrid,
        mut height: impl FnMut(Vec2) -> f32,
    ) -> Result<Self, TerrainError> {
        let heights = grid
            .all()
            .samples()
            .map(|(c, r)| height(grid.sample_xz(c, r)))
            .collect();
        Self::from_samples(grid, heights)
    }

    /// A field of these heights, row-major: `heights[row · cols + col]`, rows along Z.
    ///
    /// # Errors
    ///
    /// [`TerrainError::SampleCount`] when there is not one height per sample,
    /// [`TerrainError::NotFinite`] for a NaN or an infinity.
    pub fn from_samples(grid: TerrainGrid, heights: Vec<f32>) -> Result<Self, TerrainError> {
        if heights.len() != grid.sample_count() {
            return Err(TerrainError::SampleCount {
                expected: grid.sample_count(),
                got: heights.len(),
            });
        }
        if let Some(index) = heights.iter().position(|h| !h.is_finite()) {
            return Err(TerrainError::NotFinite { index });
        }
        let n = heights.len();
        Ok(Self {
            grid,
            heights,
            pinned: vec![false; n],
        })
    }

    /// The grid the samples are on.
    #[must_use]
    pub fn grid(&self) -> &TerrainGrid {
        &self.grid
    }

    /// Every height, row-major.
    #[must_use]
    pub fn heights(&self) -> &[f32] {
        &self.heights
    }

    /// The height of sample `(col, row)`.
    ///
    /// # Panics
    ///
    /// When the sample is off the grid.
    #[must_use]
    pub fn height(&self, col: u32, row: u32) -> f32 {
        self.heights[self.grid.index(col, row)]
    }

    /// Sets sample `(col, row)` to `height`. A pinned sample stays pinned.
    ///
    /// # Panics
    ///
    /// When the sample is off the grid, or `height` is not finite.
    pub fn set_height(&mut self, col: u32, row: u32, height: f32) {
        assert!(
            height.is_finite(),
            "terrain height must be finite, got {height}"
        );
        let i = self.grid.index(col, row);
        self.heights[i] = height;
    }

    /// Sample `(col, row)` as a point, in the field's own frame.
    #[must_use]
    pub fn position(&self, col: u32, row: u32) -> Vec3 {
        let xz = self.grid.sample_xz(col, row);
        Vec3::new(xz.x, self.height(col, row), xz.y)
    }

    /// The height of the surface at `(x, z)` (field frame): the plane of the drawn triangle the point
    /// is in, so a unit, a marker or a road laid at this height sits on the ground as drawn. Off the
    /// field, the nearest edge's.
    #[must_use]
    pub fn height_at(&self, x: f32, z: f32) -> f32 {
        let cols = self.grid.cols() as usize;
        self.grid
            .interpolate(x, z, |c, r| self.heights[r as usize * cols + c as usize])
    }

    /// The up-facing unit normal of the triangle `(x, z)` is in: the slope as drawn and as collided
    /// with. Its `y` is the cosine of the slope's angle.
    #[must_use]
    pub fn normal_at(&self, x: f32, z: f32) -> Vec3 {
        let (col, row, u, v) = self.grid.locate(x, z);
        let [first, second] = self.cell_triangles(col, row);
        let [a, b, c] = if v >= u { first } else { second };
        (b - a).cross(c - a).normalize_or(Vec3::Y)
    }

    /// A smooth normal at sample `(col, row)`: from its neighbours' heights (central differences,
    /// one-sided at an edge) — what a ground drawn without facets lights by.
    #[must_use]
    pub fn sample_normal(&self, col: u32, row: u32) -> Vec3 {
        let cell = self.grid.cell();
        let (l, r) = (col.saturating_sub(1), (col + 1).min(self.grid.cols() - 1));
        let (d, u) = (row.saturating_sub(1), (row + 1).min(self.grid.rows() - 1));
        let dx = (self.height(r, row) - self.height(l, row)) / ((r - l) as f32 * cell.x);
        let dz = (self.height(col, u) - self.height(col, d)) / ((u - d) as f32 * cell.y);
        Vec3::new(-dx, 1.0, -dz).normalize()
    }

    /// Cell `(col, row)`'s two triangles, counter-clockwise seen from above
    /// ([`TerrainGrid::cell_corners`]).
    #[must_use]
    pub fn cell_triangles(&self, col: u32, row: u32) -> [[Vec3; 3]; 2] {
        self.grid
            .cell_corners(col, row)
            .map(|tri| tri.map(|(c, r)| self.position(c, r)))
    }

    /// Every triangle of the surface, cell by cell, row by row: two per cell, counter-clockwise seen
    /// from above.
    pub fn triangles(&self) -> impl Iterator<Item = [Vec3; 3]> + '_ {
        let (cols, rows) = (self.grid.cols(), self.grid.rows());
        (0..rows - 1)
            .flat_map(move |row| (0..cols - 1).flat_map(move |col| self.cell_triangles(col, row)))
    }

    /// The lowest and the highest sample.
    #[must_use]
    pub fn height_range(&self) -> (f32, f32) {
        self.heights
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), &h| {
                (lo.min(h), hi.max(h))
            })
    }

    /// The field as a static collider: a [`Collider::heightfield`] of these samples, centred on the
    /// entity like the mesh, whose cells are split along the same diagonal as the drawn triangles —
    /// so a ray, a wheel or a falling body meets the ground where [`height_at`](Self::height_at) says.
    ///
    /// Cheap: one copy of the heights and a pass for the bounds (see the crate's docs for a measure).
    /// Rebuild it after an edit; a collider does not watch its field.
    #[must_use]
    pub fn collider(&self) -> Collider {
        self.bare_collider()
    }

    /// [`collider`](Self::collider), with the ground's grip where it is painted: each sample's
    /// dynamic friction is its layers' (`layer_friction`, one per layer of `paint`) weighed by the
    /// paint — gravel on the road, grass beside it. A wheel reads the friction where it touches
    /// (`Collider::dynamic_friction_at`); without this a terrain is one collider with one grip,
    /// whatever is painted on it.
    ///
    /// # Panics
    ///
    /// When `paint` is on another grid than the field, or `layer_friction` is not one value per
    /// layer of the paint.
    #[must_use]
    pub fn collider_with_friction(
        &self,
        paint: &crate::GroundPaint,
        layer_friction: &[f32],
    ) -> Collider {
        assert_eq!(
            paint.grid(),
            &self.grid,
            "the paint is on another grid than the field"
        );
        assert_eq!(
            layer_friction.len(),
            paint.layers() as usize,
            "one friction per layer of the paint"
        );
        let friction = self
            .grid
            .all()
            .samples()
            .map(|(c, r)| {
                paint
                    .weights(c, r)
                    .iter()
                    .zip(layer_friction)
                    .map(|(w, f)| w * f)
                    .sum()
            })
            .collect();
        self.bare_collider().with_heightfield_friction(friction)
    }

    fn bare_collider(&self) -> Collider {
        let cell = self.grid.cell();
        Collider::heightfield(
            self.heights.clone(),
            self.grid.rows(),
            self.grid.cols(),
            Vec3::new(cell.x, 1.0, cell.y),
        )
    }

    /// Whether sample `(col, row)` was levelled for a footprint and is held there against the falloff
    /// of later ones ([`Flatten`](crate::Flatten)).
    #[must_use]
    pub fn is_pinned(&self, col: u32, row: u32) -> bool {
        self.pinned[self.grid.index(col, row)]
    }

    /// Lets the samples of `region` go: later falloffs may move them again — the ground of a building
    /// that has been pulled down. Heights are left as they are.
    pub fn unpin(&mut self, region: SampleRegion) {
        for (c, r) in region.samples() {
            if c < self.grid.cols() && r < self.grid.rows() {
                let i = self.grid.index(c, r);
                self.pinned[i] = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_physics_core::raycast::{Ray, Raycast};
    use gizmo_physics_core::{ColliderShape, Transform};

    /// A 4 × 3 field with every cell sloped and a saddle: the case a wrong diagonal shows on.
    fn saddle() -> HeightField {
        let grid = TerrainGrid::new(4, 3, Vec2::new(10.0, 10.0)).unwrap();
        let h = [0.0, 3.0, 1.2, 5.4, 1.8, 6.0, 0.6, 2.4, 4.8, 1.2, 4.2, 0.0];
        HeightField::from_samples(grid, h.to_vec()).unwrap()
    }

    /// A painted field's collider has, at each sample, the grip of what is painted there: a layer's
    /// own where it is alone, the weighted mean where two meet.
    #[test]
    fn a_painted_fields_collider_grips_by_its_paint() {
        let field = saddle();
        let mut paint = crate::GroundPaint::new(*field.grid(), 2).unwrap();
        paint.fill(0);
        // Layer 1 fully on the first sample, half on the second.
        paint.set_weights(0, 0, &[0.0, 1.0]);
        paint.set_weights(1, 0, &[0.5, 0.5]);
        let collider = field.collider_with_friction(&paint, &[0.5, 0.9]);
        let at = |col: u32, row: u32| {
            let p = field.position(col, row);
            collider.dynamic_friction_at(&Transform::new(Vec3::ZERO), p)
        };
        assert!((at(0, 0) - 0.9).abs() < 1e-6);
        assert!((at(1, 0) - 0.7).abs() < 1e-6);
        assert!((at(2, 0) - 0.5).abs() < 1e-6);
        assert!((at(3, 2) - 0.5).abs() < 1e-6);
        // The surface itself is the plain collider's.
        let same_surface = match (&collider.shape, &field.collider().shape) {
            (ColliderShape::Heightfield(a), ColliderShape::Heightfield(b)) => {
                (&a.heights, a.rows, a.cols) == (&b.heights, b.rows, b.cols)
            }
            _ => false,
        };
        assert!(same_surface);
    }

    /// Points inside every drawn triangle, by barycentric weights, and the triangle's own height there.
    fn inside_points(field: &HeightField) -> Vec<Vec3> {
        let weights = [
            [0.5, 0.3, 0.2],
            [0.2, 0.2, 0.6],
            [0.1, 0.8, 0.1],
            [0.34, 0.33, 0.33],
        ];
        field
            .triangles()
            .flat_map(|t| weights.map(|w| t[0] * w[0] + t[1] * w[1] + t[2] * w[2]))
            .collect()
    }

    /// **`height_at` is the drawn surface**, inside every triangle and not only on the samples —
    /// where the other diagonal, or a bilinear blend, is off by up to a third of a cell's rise.
    #[test]
    fn height_at_matches_the_triangles() {
        let field = saddle();
        assert_eq!(field.triangles().count(), 3 * 2 * 2);
        for p in inside_points(&field) {
            let h = field.height_at(p.x, p.z);
            assert!(
                (h - p.y).abs() < 1e-4,
                "at ({}, {}) the triangle is at {} and height_at says {h}",
                p.x,
                p.z,
                p.y
            );
        }
        for (c, r) in field.grid().all().samples() {
            let p = field.position(c, r);
            assert!(
                (field.height_at(p.x, p.z) - p.y).abs() < 1e-5,
                "on sample ({c}, {r})"
            );
        }
    }

    /// **The collider is the surface drawn**: a ray straight down lands at `height_at`, inside cells.
    #[test]
    fn the_collider_agrees_with_height_at() {
        let field = saddle();
        let collider = field.collider();
        assert!(matches!(collider.shape, ColliderShape::Heightfield(_)));
        for p in inside_points(&field) {
            let from = Vec3::new(p.x, 100.0, p.z);
            let (d, _) = Raycast::ray_shape(
                &Ray::new(from, -Vec3::Y),
                &collider.shape,
                &Transform::default(),
            )
            .unwrap_or_else(|| panic!("a ray at ({}, {}) misses the ground", p.x, p.z));
            assert!(
                (100.0 - d - field.height_at(p.x, p.z)).abs() < 1e-3,
                "collided at {}, drawn at {}",
                100.0 - d,
                p.y
            );
        }
    }

    #[test]
    fn every_triangle_faces_up_and_normal_at_is_its_normal() {
        let field = saddle();
        for t in field.triangles() {
            let n = (t[1] - t[0]).cross(t[2] - t[0]);
            assert!(n.y > 0.0, "{t:?} is wound clockwise from above");
            let c = (t[0] + t[1] + t[2]) / 3.0;
            assert!((field.normal_at(c.x, c.z) - n.normalize()).length() < 1e-5);
        }
        let flat = HeightField::flat(TerrainGrid::new(3, 3, Vec2::ONE).unwrap(), 2.0);
        assert_eq!(flat.sample_normal(0, 0), Vec3::Y);
        assert_eq!(flat.sample_normal(1, 1), Vec3::Y);
    }

    #[test]
    fn samples_that_do_not_fit_are_refused() {
        let grid = TerrainGrid::new(3, 3, Vec2::ONE).unwrap();
        assert_eq!(
            HeightField::from_samples(grid, vec![0.0; 8]),
            Err(TerrainError::SampleCount {
                expected: 9,
                got: 8
            })
        );
        let mut h = vec![0.0; 9];
        h[4] = f32::NAN;
        assert_eq!(
            HeightField::from_samples(grid, h),
            Err(TerrainError::NotFinite { index: 4 })
        );
        assert!(
            HeightField::from_fn(grid, |p| p.x / p.y).is_err(),
            "0/0 at the centre"
        );
    }

    #[test]
    fn from_fn_samples_at_the_grid_positions() {
        let grid = TerrainGrid::spanning(10.0, 20.0, 5.0).unwrap();
        let field = HeightField::from_fn(grid, |p| p.x + 100.0 * p.y).unwrap();
        assert_eq!(field.height(0, 0), -5.0 - 1000.0);
        assert_eq!(field.height(2, 4), 5.0 + 1000.0);
        assert_eq!(field.height_range(), (-1005.0, 1005.0));
    }
}
