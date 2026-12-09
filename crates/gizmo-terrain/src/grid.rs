//! The lattice a field's samples sit on, and rectangles of its samples.

use gizmo_math::Vec2;

use crate::TerrainError;

/// Where the samples of a [`HeightField`](crate::HeightField) or a
/// [`GroundPaint`](crate::GroundPaint) are: `cols` along X, `rows` along Z, `cell` metres apart,
/// **centred on the field's own origin** — the convention of the ground's mesh and of
/// [`Collider::heightfield`](gizmo_physics_core::Collider::heightfield), so a field drawn and
/// collided with at an entity's position is where its numbers say.
///
/// Sample `(col, row)` is at `x = -width/2 + col·cell.x`, `z = -depth/2 + row·cell.y`, and is the
/// `row · cols + col`-th of the field's samples. Cell `(col, row)` is the square between samples
/// `(col, row)` and `(col + 1, row + 1)`, split into two triangles along that diagonal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerrainGrid {
    cols: u32,
    rows: u32,
    cell: Vec2,
}

impl TerrainGrid {
    /// `cols × rows` samples, `cell.x` metres apart along X and `cell.y` along Z.
    ///
    /// # Errors
    ///
    /// [`TerrainError::TooFewSamples`] with fewer than two samples along either axis (no cell),
    /// [`TerrainError::CellSize`] for a cell that is not a positive, finite size.
    pub fn new(cols: u32, rows: u32, cell: Vec2) -> Result<Self, TerrainError> {
        if cols < 2 || rows < 2 {
            return Err(TerrainError::TooFewSamples { cols, rows });
        }
        if !(cell.x > 0.0 && cell.y > 0.0 && cell.is_finite()) {
            return Err(TerrainError::CellSize { cell });
        }
        Ok(Self { cols, rows, cell })
    }

    /// A grid over `width × depth` metres with samples about `spacing` apart: as many cells as
    /// fit, rounded to the nearest whole number, stretched to cover the size exactly — 160 m at 2 m
    /// is 81 samples, 2 m apart.
    ///
    /// # Errors
    ///
    /// As [`new`](Self::new), and [`TerrainError::CellSize`] for a size or spacing that is not
    /// positive and finite.
    pub fn spanning(width: f32, depth: f32, spacing: f32) -> Result<Self, TerrainError> {
        let ok = |v: f32| v > 0.0 && v.is_finite();
        if !(ok(width) && ok(depth) && ok(spacing)) {
            return Err(TerrainError::CellSize {
                cell: Vec2::new(width, depth) / spacing,
            });
        }
        let count = |extent: f32| ((extent / spacing).round() as u32).max(1) + 1;
        let (cols, rows) = (count(width), count(depth));
        Self::new(
            cols,
            rows,
            Vec2::new(width / (cols - 1) as f32, depth / (rows - 1) as f32),
        )
    }

    /// Samples along X.
    #[must_use]
    pub fn cols(&self) -> u32 {
        self.cols
    }

    /// Samples along Z.
    #[must_use]
    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// The distance between neighbouring samples: `x` along X, `y` along Z, in metres.
    #[must_use]
    pub fn cell(&self) -> Vec2 {
        self.cell
    }

    /// The size along X, in metres: `(cols − 1) · cell.x`.
    #[must_use]
    pub fn width(&self) -> f32 {
        (self.cols - 1) as f32 * self.cell.x
    }

    /// The size along Z, in metres.
    #[must_use]
    pub fn depth(&self) -> f32 {
        (self.rows - 1) as f32 * self.cell.y
    }

    /// How many samples: `cols · rows`.
    #[must_use]
    pub fn sample_count(&self) -> usize {
        self.cols as usize * self.rows as usize
    }

    /// Every sample, as a region.
    #[must_use]
    pub fn all(&self) -> SampleRegion {
        SampleRegion {
            first_col: 0,
            first_row: 0,
            last_col: self.cols - 1,
            last_row: self.rows - 1,
        }
    }

    /// The index of sample `(col, row)` in the field's row-major samples.
    ///
    /// # Panics
    ///
    /// When the sample is not on the grid.
    #[must_use]
    pub fn index(&self, col: u32, row: u32) -> usize {
        assert!(
            col < self.cols && row < self.rows,
            "sample ({col}, {row}) is off a {}×{} grid",
            self.cols,
            self.rows
        );
        row as usize * self.cols as usize + col as usize
    }

    /// Where sample `(col, row)` is, `(x, z)` in the field's own frame.
    #[must_use]
    pub fn sample_xz(&self, col: u32, row: u32) -> Vec2 {
        Vec2::new(
            -self.width() * 0.5 + col as f32 * self.cell.x,
            -self.depth() * 0.5 + row as f32 * self.cell.y,
        )
    }

    /// The cell `(x, z)` falls in and where in it, `(col, row, u, v)` with `u, v` in `0..=1` from
    /// the cell's first corner; a point off the field is taken to its nearest edge.
    #[must_use]
    pub fn locate(&self, x: f32, z: f32) -> (u32, u32, f32, f32) {
        let fx = ((x + self.width() * 0.5) / self.cell.x).clamp(0.0, (self.cols - 1) as f32);
        let fz = ((z + self.depth() * 0.5) / self.cell.y).clamp(0.0, (self.rows - 1) as f32);
        let (col, row) = (
            (fx as u32).min(self.cols - 2),
            (fz as u32).min(self.rows - 2),
        );
        (col, row, fx - col as f32, fz - row as f32)
    }

    /// The corners of cell `(col, row)`'s two triangles, as `(col, row)` samples, counter-clockwise
    /// seen from above: `[c00, c10, c11]` and `[c00, c11, c01]`, meeting on the
    /// `(col, row)`–`(col + 1, row + 1)` diagonal — the one [`Collider::heightfield`](gizmo_physics_core::Collider::heightfield)
    /// splits its cells along, so what is drawn is what is hit. [`interpolate`](Self::interpolate)
    /// is the same two planes.
    #[must_use]
    pub fn cell_corners(&self, col: u32, row: u32) -> [[(u32, u32); 3]; 2] {
        let (c00, c01, c10, c11) = (
            (col, row),
            (col + 1, row),
            (col, row + 1),
            (col + 1, row + 1),
        );
        [[c00, c10, c11], [c00, c11, c01]]
    }

    /// A value given at the samples, at `(x, z)` between them as the ground's triangles carry it:
    /// the plane through the corners of the triangle of [`cell_corners`](Self::cell_corners) the
    /// point is in. A GPU interpolates a vertex attribute the same way, so a height read here is the
    /// height drawn, and a paint weight the weight drawn. Off the field, the nearest edge's.
    #[must_use]
    pub fn interpolate(&self, x: f32, z: f32, value: impl Fn(u32, u32) -> f32) -> f32 {
        let (col, row, u, v) = self.locate(x, z);
        let v00 = value(col, row);
        let (v01, v10, v11) = (
            value(col + 1, row),
            value(col, row + 1),
            value(col + 1, row + 1),
        );
        if v >= u {
            v00 + (v11 - v10) * u + (v10 - v00) * v
        } else {
            v00 + (v01 - v00) * u + (v11 - v01) * v
        }
    }

    /// The samples whose positions lie in the rectangle `min..=max` (field frame), or `None` when
    /// none does.
    #[must_use]
    pub fn samples_in(&self, min: Vec2, max: Vec2) -> Option<SampleRegion> {
        self.samples_covering(min, max, false)
    }

    /// The fewest samples whose cells cover the rectangle `min..=max`, clamped to the grid: every
    /// sample in it and the ring of samples just outside it, so that every cell the rectangle
    /// touches has all four corners in the region. `None` when the rectangle is off the field.
    #[must_use]
    pub fn samples_around(&self, min: Vec2, max: Vec2) -> Option<SampleRegion> {
        self.samples_covering(min, max, true)
    }

    fn samples_covering(&self, min: Vec2, max: Vec2, outward: bool) -> Option<SampleRegion> {
        let (half_w, half_d) = (self.width() * 0.5, self.depth() * 0.5);
        if max.x < -half_w
            || max.y < -half_d
            || min.x > half_w
            || min.y > half_d
            || min.x > max.x
            || min.y > max.y
        {
            return None;
        }
        // A sample within a micrometre of the edge counts as on it: a footprint that ends exactly on
        // a sample line must not pull in the cell beyond it through rounding.
        const SNAP: f32 = 1e-4;
        let to_col = |x: f32| (x + half_w) / self.cell.x;
        let to_row = |z: f32| (z + half_d) / self.cell.y;
        let (lo_c, hi_c, lo_r, hi_r) = (to_col(min.x), to_col(max.x), to_row(min.y), to_row(max.y));
        let (first_col, last_col, first_row, last_row) = if outward {
            (
                (lo_c + SNAP).floor(),
                (hi_c - SNAP).ceil(),
                (lo_r + SNAP).floor(),
                (hi_r - SNAP).ceil(),
            )
        } else {
            (
                (lo_c - SNAP).ceil(),
                (hi_c + SNAP).floor(),
                (lo_r - SNAP).ceil(),
                (hi_r + SNAP).floor(),
            )
        };
        // A rectangle thinner than the snap between two lines covers the cell it is in.
        let (first_col, last_col) = if outward && last_col < first_col {
            (first_col, first_col + 1.0)
        } else {
            (first_col, last_col)
        };
        let (first_row, last_row) = if outward && last_row < first_row {
            (first_row, first_row + 1.0)
        } else {
            (first_row, last_row)
        };
        let clamp = |v: f32, n: u32| v.clamp(0.0, (n - 1) as f32) as u32;
        let region = SampleRegion {
            first_col: clamp(first_col, self.cols),
            first_row: clamp(first_row, self.rows),
            last_col: clamp(last_col, self.cols),
            last_row: clamp(last_row, self.rows),
        };
        (first_col <= last_col
            && first_row <= last_row
            && region.first_col <= region.last_col
            && region.first_row <= region.last_row)
            .then_some(region)
    }
}

/// A rectangle of samples, both ends included — what an edit reports it may have changed.
///
/// A game that draws or collides with the field in pieces rebuilds the pieces this touches; a cell
/// has changed when any of its four corners is in the region.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SampleRegion {
    /// The first column (X) in it.
    pub first_col: u32,
    /// The first row (Z) in it.
    pub first_row: u32,
    /// The last column in it, included.
    pub last_col: u32,
    /// The last row in it, included.
    pub last_row: u32,
}

impl SampleRegion {
    /// Whether sample `(col, row)` is in the region.
    #[must_use]
    pub fn contains(&self, col: u32, row: u32) -> bool {
        (self.first_col..=self.last_col).contains(&col)
            && (self.first_row..=self.last_row).contains(&row)
    }

    /// The smallest region holding both.
    #[must_use]
    pub fn union(&self, other: &Self) -> Self {
        Self {
            first_col: self.first_col.min(other.first_col),
            first_row: self.first_row.min(other.first_row),
            last_col: self.last_col.max(other.last_col),
            last_row: self.last_row.max(other.last_row),
        }
    }

    /// How many samples are in it.
    #[must_use]
    pub fn sample_count(&self) -> usize {
        (self.last_col - self.first_col + 1) as usize
            * (self.last_row - self.first_row + 1) as usize
    }

    /// Every `(col, row)` in it, row by row.
    pub fn samples(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        (self.first_row..=self.last_row)
            .flat_map(move |row| (self.first_col..=self.last_col).map(move |col| (col, row)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grid_spanning_a_size_covers_it_exactly() {
        let grid = TerrainGrid::spanning(160.0, 160.0, 2.0).unwrap();
        assert_eq!((grid.cols(), grid.rows()), (81, 81));
        assert_eq!(grid.width(), 160.0);
        assert_eq!(grid.sample_xz(0, 0), Vec2::new(-80.0, -80.0));
        assert_eq!(grid.sample_xz(80, 80), Vec2::new(80.0, 80.0));
        // 10 m at 3 m: three cells, stretched to 3.33 m.
        let odd = TerrainGrid::spanning(10.0, 10.0, 3.0).unwrap();
        assert_eq!(odd.cols(), 4);
        assert!((odd.width() - 10.0).abs() < 1e-5);
    }

    #[test]
    fn a_grid_without_a_cell_is_refused() {
        assert_eq!(
            TerrainGrid::new(1, 5, Vec2::ONE),
            Err(TerrainError::TooFewSamples { cols: 1, rows: 5 })
        );
        assert!(matches!(
            TerrainGrid::new(3, 3, Vec2::new(0.0, 1.0)),
            Err(TerrainError::CellSize { .. })
        ));
        assert!(matches!(
            TerrainGrid::new(3, 3, Vec2::new(f32::NAN, 1.0)),
            Err(TerrainError::CellSize { .. })
        ));
    }

    /// A footprint that ends on sample lines covers those lines and no more; one between them takes
    /// the cells it touches whole.
    #[test]
    fn the_samples_around_a_rectangle_cover_every_cell_it_touches() {
        let grid = TerrainGrid::spanning(20.0, 20.0, 2.0).unwrap(); // samples at -10, -8, …, 10
        let on_lines = grid
            .samples_around(Vec2::new(-4.0, 0.0), Vec2::new(2.0, 4.0))
            .unwrap();
        assert_eq!(
            on_lines,
            SampleRegion {
                first_col: 3,
                first_row: 5,
                last_col: 6,
                last_row: 7
            }
        );
        let between = grid
            .samples_around(Vec2::new(-3.0, 0.5), Vec2::new(1.0, 3.5))
            .unwrap();
        assert_eq!(
            between,
            SampleRegion {
                first_col: 3,
                first_row: 5,
                last_col: 6,
                last_row: 7
            }
        );
        let inside = grid
            .samples_in(Vec2::new(-3.0, 0.5), Vec2::new(1.0, 3.5))
            .unwrap();
        assert_eq!(
            inside,
            SampleRegion {
                first_col: 4,
                first_row: 6,
                last_col: 5,
                last_row: 6
            }
        );
        assert_eq!(
            grid.samples_around(Vec2::new(30.0, 0.0), Vec2::new(40.0, 4.0)),
            None,
            "off the field"
        );
        let edge = grid
            .samples_around(Vec2::new(8.0, 8.0), Vec2::new(14.0, 14.0))
            .unwrap();
        assert_eq!(
            (edge.last_col, edge.last_row),
            (10, 10),
            "clamped to the field"
        );
        let sliver = grid
            .samples_around(Vec2::new(1.0, 1.0), Vec2::new(1.0, 1.0))
            .unwrap();
        assert_eq!(
            sliver,
            SampleRegion {
                first_col: 5,
                first_row: 5,
                last_col: 6,
                last_row: 6
            },
            "a point covers its cell"
        );
    }

    #[test]
    fn locating_a_point_finds_its_cell_and_clamps_off_the_field() {
        let grid = TerrainGrid::spanning(20.0, 20.0, 2.0).unwrap();
        let (col, row, u, v) = grid.locate(-9.0, -7.5);
        assert_eq!((col, row), (0, 1));
        assert!((u - 0.5).abs() < 1e-6 && (v - 0.25).abs() < 1e-6);
        assert_eq!(grid.locate(50.0, 50.0), (9, 9, 1.0, 1.0));
    }
}
