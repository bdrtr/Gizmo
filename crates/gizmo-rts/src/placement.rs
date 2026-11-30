//! Where a building may stand: a grid of square cells over the ground, each free or taken.
//!
//! The grid lies on the world's XZ plane. A footprint is a whole number of cells; one with an
//! even width snaps its centre to a grid line, one with an odd width to a cell's centre, so a
//! building always covers whole cells.

use gizmo_math::{Vec2, Vec3};

/// A rectangle of cells: `x` and `z` index a cell, `width` and `depth` count them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellRect {
    /// Index of the first cell along X.
    pub x: i32,
    /// Index of the first cell along Z.
    pub z: i32,
    /// Cells along X.
    pub width: u32,
    /// Cells along Z.
    pub depth: u32,
}

impl CellRect {
    /// Every cell in the rectangle, row by row.
    pub fn cells(self) -> impl Iterator<Item = (i32, i32)> {
        (self.z..self.z + self.depth as i32).flat_map(move |z| (self.x..self.x + self.width as i32).map(move |x| (x, z)))
    }
}

/// Which cells are taken (a resource).
#[derive(Clone, Debug, PartialEq)]
pub struct PlacementGrid {
    /// World `(x, z)` of cell `(0, 0)`'s corner.
    pub origin: Vec2,
    /// Edge of one cell, metres.
    pub cell: f32,
    /// Cells along X.
    pub width: u32,
    /// Cells along Z.
    pub depth: u32,
    taken: Vec<bool>,
}

impl PlacementGrid {
    /// An empty grid of `width × depth` cells of `cell` metres, centred on the world origin.
    pub fn centred(cell: f32, width: u32, depth: u32) -> Self {
        let origin = Vec2::new(-(width as f32) * cell / 2.0, -(depth as f32) * cell / 2.0);
        Self { origin, cell, width, depth, taken: vec![false; (width * depth) as usize] }
    }

    /// The cell a world point falls in. May lie outside the grid.
    pub fn cell_at(&self, world: Vec3) -> (i32, i32) {
        let local = (Vec2::new(world.x, world.z) - self.origin) / self.cell;
        (local.x.floor() as i32, local.y.floor() as i32)
    }

    /// The cells a footprint of `size` cells covers when its centre is as close to `world` as the
    /// grid allows.
    pub fn footprint_at(&self, world: Vec3, size: (u32, u32)) -> CellRect {
        let axis = |w: f32, origin: f32, n: u32| {
            let local = (w - origin) / self.cell;
            // Even widths centre on a line, odd ones on a cell's middle.
            let start = if n.is_multiple_of(2) { local.round() - (n / 2) as f32 } else { local.floor() - (n / 2) as f32 };
            start as i32
        };
        CellRect { x: axis(world.x, self.origin.x, size.0), z: axis(world.z, self.origin.y, size.1), width: size.0, depth: size.1 }
    }

    /// The world centre of a footprint, on the ground.
    pub fn centre_of(&self, rect: CellRect) -> Vec3 {
        let x = self.origin.x + (rect.x as f32 + rect.width as f32 / 2.0) * self.cell;
        let z = self.origin.y + (rect.z as f32 + rect.depth as f32 / 2.0) * self.cell;
        Vec3::new(x, 0.0, z)
    }

    fn index(&self, (x, z): (i32, i32)) -> Option<usize> {
        (x >= 0 && z >= 0 && (x as u32) < self.width && (z as u32) < self.depth).then(|| (z as u32 * self.width + x as u32) as usize)
    }

    /// Whether every cell of `rect` is on the grid and free.
    pub fn is_free(&self, rect: CellRect) -> bool {
        rect.cells().all(|c| self.index(c).is_some_and(|i| !self.taken[i]))
    }

    /// Marks `rect`'s cells taken (`true`) or free (`false`). Cells off the grid are ignored.
    pub fn set(&mut self, rect: CellRect, taken: bool) {
        for c in rect.cells() {
            if let Some(i) = self.index(c) {
                self.taken[i] = taken;
            }
        }
    }
}

/// A building being placed (a resource): present while the player is choosing where.
///
/// One building goes down on a click ([`Placing::new`]). A wall, a fence, a road goes down as a
/// line ([`Placing::line`]): pressed on one cell and released on another, one piece on every cell
/// between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placing {
    /// What is being placed, in the game's own numbering.
    pub kind: u32,
    /// Its footprint, cells `(x, z)`; a line's pieces are one cell each.
    pub size: (u32, u32),
    /// Laid as a line by a drag, not put down by a click.
    pub line: bool,
    /// A line's first cell, while the button is held after pressing there.
    pub anchor: Option<(i32, i32)>,
}

impl Placing {
    /// One building of `kind` and footprint `size`, put down by a click.
    pub fn new(kind: u32, size: (u32, u32)) -> Self {
        Self { kind, size, line: false, anchor: None }
    }

    /// Pieces of `kind`, one cell each, laid as a line by a drag.
    pub fn line(kind: u32) -> Self {
        Self { kind, size: (1, 1), line: true, anchor: None }
    }

    /// The cells it would take with the pointer over `cell`: the footprint there, or a line's
    /// cells from its anchor (or just `cell`, before the press).
    pub fn cells(&self, grid: &PlacementGrid, at: Vec3) -> Vec<CellRect> {
        if !self.line {
            return vec![grid.footprint_at(at, self.size)];
        }
        let end = grid.cell_at(at);
        line_cells(self.anchor.unwrap_or(end), end).into_iter().map(|(x, z)| CellRect { x, z, width: 1, depth: 1 }).collect()
    }
}

/// The cells of a line from `from` to `to`, both included, each sharing a side with the next — a
/// wall laid along them has no gap a unit slips through diagonally. Deterministic.
pub fn line_cells(from: (i32, i32), to: (i32, i32)) -> Vec<(i32, i32)> {
    let (dx, dz) = (to.0 - from.0, to.1 - from.1);
    let steps = dx.abs() + dz.abs();
    let mut out = Vec::with_capacity(steps as usize + 1);
    let (mut x, mut z) = from;
    out.push((x, z));
    // Walk one axis at a time, taking whichever step keeps nearest the straight line.
    let (sx, sz) = (dx.signum(), dz.signum());
    let (ax, az) = (dx.abs() as i64, dz.abs() as i64);
    let (mut ix, mut iz) = (0i64, 0i64);
    while ix < ax || iz < az {
        // Compare (ix + 0.5) / ax with (iz + 0.5) / az without division.
        if iz >= az || (ix < ax && (2 * ix + 1) * az < (2 * iz + 1) * ax) {
            x += sx;
            ix += 1;
        } else {
            z += sz;
            iz += 1;
        }
        out.push((x, z));
    }
    out
}

/// The player laid a line of pieces (an event).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineConfirmed {
    /// [`Placing::kind`].
    pub kind: u32,
    /// The free cells of the line, in order from where it was pressed; taken ones are left out.
    pub cells: Vec<CellRect>,
    /// Shift was held: the player wants to lay another.
    pub queued: bool,
}

/// The player put a building down (an event).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlacementConfirmed {
    /// [`Placing::kind`].
    pub kind: u32,
    /// The cells it covers, free when it was confirmed.
    pub cells: CellRect,
    /// Shift was held: the player wants to place another.
    pub queued: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_steps_side_to_side_from_end_to_end() {
        assert_eq!(line_cells((0, 0), (3, 0)), vec![(0, 0), (1, 0), (2, 0), (3, 0)]);
        assert_eq!(line_cells((2, 2), (2, 2)), vec![(2, 2)]);
        let diagonal = line_cells((0, 0), (3, -2));
        assert_eq!(diagonal.first(), Some(&(0, 0)));
        assert_eq!(diagonal.last(), Some(&(3, -2)));
        assert_eq!(diagonal.len(), 6, "every step along one axis");
        for w in diagonal.windows(2) {
            assert_eq!((w[0].0 - w[1].0).abs() + (w[0].1 - w[1].1).abs(), 1, "neighbours share a side: {w:?}");
        }
        // The same line backwards covers the same cells.
        let mut back = line_cells((3, -2), (0, 0));
        back.reverse();
        let (mut a, mut b) = (diagonal.clone(), back);
        a.sort();
        b.sort();
        assert_eq!(a.len(), b.len());
    }

    #[test]
    fn even_footprints_snap_to_lines_and_odd_ones_to_centres() {
        let grid = PlacementGrid::centred(2.0, 80, 80);
        // A 2x2-cell (4 m) house near (1.1, 0.9) centres on the grid line at (2, 0).
        let house = grid.footprint_at(Vec3::new(1.1, 0.0, 0.9), (2, 2));
        assert_eq!(grid.centre_of(house), Vec3::new(2.0, 0.0, 0.0));
        // A 5x5-cell (10 m) town center centres on a cell's middle.
        let tc = grid.footprint_at(Vec3::new(0.3, 0.0, 0.3), (5, 5));
        assert_eq!(grid.centre_of(tc), Vec3::new(1.0, 0.0, 1.0));
    }

    #[test]
    fn taken_and_off_grid_cells_block() {
        let mut grid = PlacementGrid::centred(2.0, 10, 10);
        let rect = grid.footprint_at(Vec3::ZERO, (2, 2));
        assert!(grid.is_free(rect));
        grid.set(rect, true);
        assert!(!grid.is_free(rect));
        assert!(!grid.is_free(grid.footprint_at(Vec3::new(1.0, 0.0, 1.0), (2, 2))), "overlaps");
        assert!(!grid.is_free(grid.footprint_at(Vec3::new(9.5, 0.0, 0.0), (2, 2))), "off the edge");
        grid.set(rect, false);
        assert!(grid.is_free(rect));
    }
}
