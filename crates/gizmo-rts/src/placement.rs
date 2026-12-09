//! Where a building may stand: a grid of square cells over the ground, each free or taken, and
//! each dry or water.
//!
//! The grid lies on the world's XZ plane. A footprint is a whole number of cells; one with an
//! even width snaps its centre to a grid line, one with an odd width to a cell's centre, so a
//! building always covers whole cells. Most buildings stand on dry ground alone
//! ([`Footing::Land`]); a harbour stands on the shore, half on the water ([`Footing::Shore`]); a
//! bridge stands across the water, dry ground at both ends ([`Footing::Across`]).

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
        (self.z..self.z + self.depth as i32)
            .flat_map(move |z| (self.x..self.x + self.width as i32).map(move |x| (x, z)))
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
    water: Vec<bool>,
}

/// The ground a building needs under its footprint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Footing {
    /// Dry ground under every cell.
    #[default]
    Land,
    /// The shore: at least half its cells on water, at least a quarter on dry ground — a harbour,
    /// a dockyard, half on the land and half out over the water.
    Shore,
    /// Across the water: a bridge. It lies along its longer side (a square one either way); each
    /// of its lanes that way runs over dry ground, then one stretch of water of at most `longest`
    /// cells, then dry ground again.
    Across {
        /// The most cells of water a lane may cross.
        longest: u32,
    },
}

impl PlacementGrid {
    /// An empty grid of `width × depth` cells of `cell` metres, centred on the world origin.
    pub fn centred(cell: f32, width: u32, depth: u32) -> Self {
        let origin = Vec2::new(-(width as f32) * cell / 2.0, -(depth as f32) * cell / 2.0);
        let n = (width * depth) as usize;
        Self {
            origin,
            cell,
            width,
            depth,
            taken: vec![false; n],
            water: vec![false; n],
        }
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
            let start = if n.is_multiple_of(2) {
                local.round() - (n / 2) as f32
            } else {
                local.floor() - (n / 2) as f32
            };
            start as i32
        };
        CellRect {
            x: axis(world.x, self.origin.x, size.0),
            z: axis(world.z, self.origin.y, size.1),
            width: size.0,
            depth: size.1,
        }
    }

    /// The world centre of a footprint, on the ground.
    pub fn centre_of(&self, rect: CellRect) -> Vec3 {
        let x = self.origin.x + (rect.x as f32 + rect.width as f32 / 2.0) * self.cell;
        let z = self.origin.y + (rect.z as f32 + rect.depth as f32 / 2.0) * self.cell;
        Vec3::new(x, 0.0, z)
    }

    fn index(&self, (x, z): (i32, i32)) -> Option<usize> {
        (x >= 0 && z >= 0 && (x as u32) < self.width && (z as u32) < self.depth)
            .then(|| (z as u32 * self.width + x as u32) as usize)
    }

    /// The shortest way from cell `from` to cell `to` over free dry cells, each sharing a side with the
    /// next, both ends included (they may be taken: a road may start or end on another). Of equally
    /// short ways the one turning least late — ties go to stepping along x first — so the same ends
    /// give the same way every time. `None` when no way joins them, or it would pass `limit` cells.
    pub fn route(&self, from: (i32, i32), to: (i32, i32), limit: usize) -> Option<Vec<(i32, i32)>> {
        use std::collections::{BinaryHeap, HashMap};
        let open = |c: (i32, i32)| {
            c == from
                || c == to
                || self
                    .index(c)
                    .is_some_and(|i| !self.taken[i] && !self.water[i])
        };
        if !open(from) || self.index(from).is_none() || self.index(to).is_none() {
            return None;
        }
        let h = |c: (i32, i32)| ((c.0 - to.0).abs() + (c.1 - to.1).abs()) as u32;
        // (estimate, steps, x, z) ordered smallest first: a max-heap of reversed keys.
        let mut heap = BinaryHeap::new();
        let mut came: HashMap<(i32, i32), (i32, i32)> = HashMap::new();
        let mut best: HashMap<(i32, i32), u32> = HashMap::new();
        heap.push(std::cmp::Reverse((h(from), 0u32, from.0, from.1)));
        best.insert(from, 0);
        let mut popped = 0usize;
        while let Some(std::cmp::Reverse((_, g, x, z))) = heap.pop() {
            let c = (x, z);
            if c == to {
                let mut way = vec![to];
                let mut at = to;
                while let Some(&prev) = came.get(&at) {
                    way.push(prev);
                    at = prev;
                }
                way.reverse();
                return Some(way);
            }
            // A bounded search: a way past `limit` cells is no way.
            popped += 1;
            if popped > limit * 8 {
                return None;
            }
            if g as usize > limit || best.get(&c).is_some_and(|&b| b < g) {
                continue;
            }
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let n = (x + dx, z + dz);
                if !open(n) || self.index(n).is_none() {
                    continue;
                }
                let ng = g + 1;
                if best.get(&n).is_none_or(|&b| ng < b) {
                    best.insert(n, ng);
                    came.insert(n, c);
                    heap.push(std::cmp::Reverse((ng + h(n), ng, n.0, n.1)));
                }
            }
        }
        None
    }

    /// Whether every cell of `rect` is on the grid, free and dry: room for a building on land.
    pub fn is_free(&self, rect: CellRect) -> bool {
        self.fits(rect, Footing::Land)
    }

    /// Whether a building needing `footing` may stand on `rect`: every cell on the grid and free,
    /// and the cells dry or wet as `footing` asks.
    pub fn fits(&self, rect: CellRect, footing: Footing) -> bool {
        let Some(cells) = rect
            .cells()
            .map(|c| self.index(c).filter(|&i| !self.taken[i]))
            .collect::<Option<Vec<usize>>>()
        else {
            return false;
        };
        let wet = cells.iter().filter(|&&i| self.water[i]).count();
        match footing {
            Footing::Land => wet == 0,
            Footing::Shore => 2 * wet >= cells.len() && 4 * (cells.len() - wet) >= cells.len(),
            Footing::Across { longest } => {
                let crosses = |along_x: bool| {
                    let (lanes, length) = if along_x {
                        (rect.depth, rect.width)
                    } else {
                        (rect.width, rect.depth)
                    };
                    (0..lanes as i32).all(|lane| {
                        let wet = (0..length as i32)
                            .map(|i| {
                                if along_x {
                                    (rect.x + i, rect.z + lane)
                                } else {
                                    (rect.x + lane, rect.z + i)
                                }
                            })
                            .map(|c| self.is_water(c));
                        crossing(wet, longest)
                    })
                };
                (rect.width >= rect.depth && crosses(true))
                    || (rect.depth >= rect.width && crosses(false))
            }
        }
    }

    /// The bridge a drag from cell `from` to cell `to` asks for, `width` lanes wide (centred on
    /// `from`'s): straight along the axis the drag goes furthest along, and cut, lane by lane, to
    /// the first water it meets — from the last dry cell before it (looking back from `from`, at
    /// most `longest` + 1 cells, when the drag starts on the water) to the first dry cell after it
    /// — the rectangle reaching as far as the lane that reaches furthest, so a bank that runs
    /// aslant still has dry ground under both ends of every lane. While the drag has not reached
    /// the far bank yet, or crossed no water, it runs from `from` to `to`, and does not
    /// [`fit`](Self::fits).
    pub fn span(&self, from: (i32, i32), to: (i32, i32), width: u32, longest: u32) -> CellRect {
        let along_x = (to.0 - from.0).abs() >= (to.1 - from.1).abs();
        // Positions along the axis and across it.
        let (start, end) = if along_x {
            (from.0, to.0)
        } else {
            (from.1, to.1)
        };
        let step = if end >= start { 1 } else { -1 };
        let first_lane = if along_x { from.1 } else { from.0 } - (width as i32 - 1) / 2;
        let lanes = first_lane..first_lane + width as i32;
        let wet = |lane: i32, i: i32| self.is_water(if along_x { (i, lane) } else { (lane, i) });
        let (mut lo, mut hi) = (start.min(end), start.max(end));
        for lane in lanes {
            let Some(first) = (0..=(end - start).abs())
                .map(|k| start + k * step)
                .find(|&i| wet(lane, i))
            else {
                continue;
            };
            let behind = (1..=longest as i32 + 1)
                .map(|k| first - k * step)
                .find(|&i| !wet(lane, i))
                .unwrap_or(start);
            let ahead = (1..=(end - first).abs())
                .map(|k| first + k * step)
                .find(|&i| !wet(lane, i))
                .unwrap_or(end);
            if lane == first_lane {
                (lo, hi) = (behind.min(ahead), behind.max(ahead));
            } else {
                (lo, hi) = (lo.min(behind.min(ahead)), hi.max(behind.max(ahead)));
            }
        }
        if along_x {
            CellRect {
                x: lo,
                z: first_lane,
                width: (hi - lo + 1) as u32,
                depth: width,
            }
        } else {
            CellRect {
                x: first_lane,
                z: lo,
                width,
                depth: (hi - lo + 1) as u32,
            }
        }
    }

    /// Marks `rect`'s cells water (`true`) or dry ground (`false`). Cells off the grid are ignored.
    pub fn set_water(&mut self, rect: CellRect, water: bool) {
        for c in rect.cells() {
            if let Some(i) = self.index(c) {
                self.water[i] = water;
            }
        }
    }

    /// Whether the cell `(x, z)` is water; a cell off the grid is not.
    pub fn is_water(&self, cell: (i32, i32)) -> bool {
        self.index(cell).is_some_and(|i| self.water[i])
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

/// Whether a lane whose cells are `wet` or dry, in order, crosses water: dry, then one stretch of
/// at most `longest` wet cells, then dry.
fn crossing(wet: impl Iterator<Item = bool>, longest: u32) -> bool {
    // Runs of the same ground, in order: (wet, cells).
    let mut runs: Vec<(bool, u32)> = Vec::new();
    for w in wet {
        match runs.last_mut() {
            Some((last, n)) if *last == w => *n += 1,
            _ => runs.push((w, 1)),
        }
    }
    matches!(runs.as_slice(), [(false, _), (true, n), (false, _)] if *n <= longest)
}

/// A building being placed (a resource): present while the player is choosing where.
///
/// One building goes down on a click ([`Placing::new`]). A wall, a fence, a road goes down as a
/// line ([`Placing::line`]): pressed on one cell and released on another, one piece on every cell
/// between them. A bridge goes down by a drag too, from one bank to the other, as one building
/// ([`Placing::span`]).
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
    /// A line that goes round what is in the way (a road), not straight through it.
    pub routed: bool,
    /// The ground it needs (a harbour the shore).
    pub footing: Footing,
    /// On a touch screen, the cell the finger left it over: where its ghost stands (a line's other
    /// end) and what the confirm button puts down, the finger being on the button by then. `None` with
    /// a mouse, which is always over the ground it means.
    pub held: Option<(i32, i32)>,
}

impl Placing {
    /// One building of `kind` and footprint `size`, put down by a click.
    pub fn new(kind: u32, size: (u32, u32)) -> Self {
        Self {
            kind,
            size,
            line: false,
            anchor: None,
            routed: false,
            footing: Footing::Land,
            held: None,
        }
    }

    /// The same, standing on `footing` (a harbour on the shore).
    #[must_use]
    pub fn on(self, footing: Footing) -> Self {
        Self { footing, ..self }
    }

    /// Pieces of `kind`, one cell each, laid as a line by a drag.
    pub fn line(kind: u32) -> Self {
        Self {
            kind,
            size: (1, 1),
            line: true,
            anchor: None,
            routed: false,
            footing: Footing::Land,
            held: None,
        }
    }

    /// A bridge of `kind`, `width` cells wide, laid by a drag from one bank to the other across at
    /// most `longest` cells of water: one building, as long as the crossing
    /// ([`PlacementGrid::span`]).
    pub fn span(kind: u32, width: u32, longest: u32) -> Self {
        Self {
            kind,
            size: (width, width),
            line: true,
            anchor: None,
            routed: false,
            footing: Footing::Across { longest },
            held: None,
        }
    }

    /// Pieces of `kind` laid by a drag along the shortest way round what is in the way, a cell
    /// each: a road (straight across the open, bending round buildings, trees and walls).
    pub fn route(kind: u32) -> Self {
        Self {
            routed: true,
            ..Self::line(kind)
        }
    }

    /// Where a touch left it ([`held`](Self::held)), as a point on the ground: that cell's centre.
    pub fn held_at(&self, grid: &PlacementGrid) -> Option<Vec3> {
        self.held.map(|(x, z)| {
            grid.centre_of(CellRect {
                x,
                z,
                width: 1,
                depth: 1,
            })
        })
    }

    /// The longest way a routed line looks for, cells.
    pub const ROUTE_LIMIT: usize = 400;

    /// The cells it would take with the pointer over `cell`: the footprint there, a line's cells
    /// from its anchor (or just `cell`, before the press), or a bridge's one rectangle.
    pub fn cells(&self, grid: &PlacementGrid, at: Vec3) -> Vec<CellRect> {
        if !self.line {
            return vec![grid.footprint_at(at, self.size)];
        }
        let end = grid.cell_at(at);
        let start = self.anchor.unwrap_or(end);
        if let Footing::Across { longest } = self.footing {
            return vec![grid.span(start, end, self.size.0, longest)];
        }
        let cells = if self.routed {
            grid.route(start, end, Self::ROUTE_LIMIT)
        } else {
            None
        }
        .unwrap_or_else(|| line_cells(start, end));
        cells
            .into_iter()
            .map(|(x, z)| CellRect {
                x,
                z,
                width: 1,
                depth: 1,
            })
            .collect()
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
    /// The free cells of the line, in order from where it was pressed; taken ones are left out. A
    /// bridge's ([`Placing::span`]): its one rectangle.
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

    /// A route goes round a wall in its way by the shortest way, side to side, from end to end.
    #[test]
    fn a_route_goes_round_what_is_in_its_way() {
        let mut grid = PlacementGrid::centred(2.0, 20, 20);
        // A wall across x = 10, z 2..=15.
        grid.set(
            CellRect {
                x: 10,
                z: 2,
                width: 1,
                depth: 14,
            },
            true,
        );
        let way = grid.route((5, 8), (15, 8), 400).expect("round the wall");
        assert_eq!((way.first(), way.last()), (Some(&(5, 8)), Some(&(15, 8))));
        assert!(way
            .windows(2)
            .all(|w| (w[0].0 - w[1].0).abs() + (w[0].1 - w[1].1).abs() == 1));
        assert!(way.iter().all(|&c| c == (5, 8)
            || c == (15, 8)
            || grid.is_free(CellRect {
                x: c.0,
                z: c.1,
                width: 1,
                depth: 1
            })));
        // Round the near end, z = 1: 10 across and 7 down and up again.
        assert_eq!(way.len(), 1 + 10 + 2 * 7, "the shortest way");
        assert_eq!(
            grid.route((5, 8), (15, 8), 400),
            Some(way),
            "the same way every time"
        );
        let mut shut = grid.clone();
        shut.set(
            CellRect {
                x: 10,
                z: 0,
                width: 1,
                depth: 20,
            },
            true,
        );
        assert_eq!(shut.route((5, 8), (15, 8), 400), None, "no way through");
    }

    /// A river 4 cells wide, x 8..=11, the whole grid long.
    fn river() -> PlacementGrid {
        let mut grid = PlacementGrid::centred(2.0, 20, 20);
        grid.set_water(
            CellRect {
                x: 8,
                z: 0,
                width: 4,
                depth: 20,
            },
            true,
        );
        grid
    }

    /// A bridge dragged across a river is cut to it, a dry cell at each end, and fits; one too
    /// short for the river, one along the bank, one into the water, one onto a building do not.
    #[test]
    fn a_bridge_spans_a_river_from_bank_to_bank() {
        let grid = river();
        let across = Footing::Across { longest: 6 };
        let bridge = grid.span((3, 10), (16, 10), 2, 6);
        assert_eq!(
            bridge,
            CellRect {
                x: 7,
                z: 10,
                width: 6,
                depth: 2
            },
            "cut to the river, two lanes"
        );
        assert!(grid.fits(bridge, across));
        assert_eq!(
            grid.span((16, 10), (3, 10), 2, 6),
            bridge,
            "the same from the other bank"
        );
        assert_eq!(
            grid.span((9, 10), (15, 11), 2, 6),
            bridge,
            "from the water: back to the bank behind"
        );
        assert!(
            !grid.fits(bridge, Footing::Across { longest: 3 }),
            "too wide a river for it"
        );
        let half = grid.span((3, 10), (10, 10), 2, 6);
        assert_eq!(
            half,
            CellRect {
                x: 7,
                z: 10,
                width: 4,
                depth: 2
            },
            "the drag still on the water"
        );
        assert!(!grid.fits(half, across), "it ends in the water");
        let along = grid.span((3, 4), (4, 15), 2, 6);
        assert_eq!(
            (along.width, along.depth),
            (2, 12),
            "along the bank, not across"
        );
        assert!(!grid.fits(along, across), "it crosses no water");
        assert!(
            !grid.fits(
                CellRect {
                    x: 7,
                    z: 10,
                    width: 6,
                    depth: 2
                },
                Footing::Land
            ),
            "not on land"
        );
        let mut built = grid.clone();
        built.set(
            CellRect {
                x: 12,
                z: 11,
                width: 1,
                depth: 1,
            },
            true,
        );
        assert!(!built.fits(bridge, across), "a building on its far end");
    }

    /// Every lane must cross: a bank that juts into one lane, or a second river, is no crossing.
    #[test]
    fn every_lane_of_a_bridge_crosses_one_stretch_of_water() {
        let mut grid = river();
        let across = Footing::Across { longest: 6 };
        // The far bank one cell further out in the upper lane: still dry, water, dry.
        grid.set_water(
            CellRect {
                x: 12,
                z: 11,
                width: 1,
                depth: 1,
            },
            true,
        );
        let aslant = grid.span((3, 10), (16, 10), 2, 6);
        assert_eq!(
            aslant,
            CellRect {
                x: 7,
                z: 10,
                width: 7,
                depth: 2
            },
            "as far as the lane reaching furthest"
        );
        assert!(grid.fits(aslant, across));
        // A pond beyond the far bank: two stretches.
        grid.set_water(
            CellRect {
                x: 14,
                z: 0,
                width: 1,
                depth: 20,
            },
            true,
        );
        assert!(!grid.fits(
            CellRect {
                x: 7,
                z: 10,
                width: 9,
                depth: 2
            },
            across
        ));
        assert!(crossing([false, true, true, false].into_iter(), 2));
        assert!(
            !crossing([true, true, false].into_iter(), 2),
            "starting in the water"
        );
        assert!(
            !crossing([false, true, true, true, false].into_iter(), 2),
            "too long"
        );
    }

    #[test]
    fn a_line_steps_side_to_side_from_end_to_end() {
        assert_eq!(
            line_cells((0, 0), (3, 0)),
            vec![(0, 0), (1, 0), (2, 0), (3, 0)]
        );
        assert_eq!(line_cells((2, 2), (2, 2)), vec![(2, 2)]);
        let diagonal = line_cells((0, 0), (3, -2));
        assert_eq!(diagonal.first(), Some(&(0, 0)));
        assert_eq!(diagonal.last(), Some(&(3, -2)));
        assert_eq!(diagonal.len(), 6, "every step along one axis");
        for w in diagonal.windows(2) {
            assert_eq!(
                (w[0].0 - w[1].0).abs() + (w[0].1 - w[1].1).abs(),
                1,
                "neighbours share a side: {w:?}"
            );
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
        assert!(
            !grid.is_free(grid.footprint_at(Vec3::new(1.0, 0.0, 1.0), (2, 2))),
            "overlaps"
        );
        assert!(
            !grid.is_free(grid.footprint_at(Vec3::new(9.5, 0.0, 0.0), (2, 2))),
            "off the edge"
        );
        grid.set(rect, false);
        assert!(grid.is_free(rect));
    }

    /// A sea over the east half of a 10 × 10 grid: cells x ≥ 5 are water.
    fn coast() -> PlacementGrid {
        let mut grid = PlacementGrid::centred(1.0, 10, 10);
        grid.set_water(
            CellRect {
                x: 5,
                z: 0,
                width: 5,
                depth: 10,
            },
            true,
        );
        grid
    }

    #[test]
    fn a_land_building_stays_dry_and_a_shore_one_stands_half_on_the_water() {
        let mut grid = coast();
        let at = |x: i32| CellRect {
            x,
            z: 2,
            width: 4,
            depth: 4,
        };
        // Wholly dry, the land's; three quarters dry, a quarter wet, neither's; half and half, the
        // shore's; three quarters wet, still the shore's; wholly wet, no one's.
        for (x, land, shore) in [
            (0, true, false),
            (2, false, false),
            (3, false, true),
            (4, false, true),
            (6, false, false),
        ] {
            assert_eq!(
                grid.fits(at(x), Footing::Land),
                land,
                "land building at {x}"
            );
            assert_eq!(
                grid.fits(at(x), Footing::Shore),
                shore,
                "shore building at {x}"
            );
            assert_eq!(grid.is_free(at(x)), land, "is_free is the land's rule");
        }
        assert!(grid.is_water((5, 0)) && !grid.is_water((4, 0)) && !grid.is_water((20, 0)));
        // A shore building still needs its cells free.
        grid.set(
            CellRect {
                x: 4,
                z: 3,
                width: 1,
                depth: 1,
            },
            true,
        );
        assert!(!grid.fits(at(3), Footing::Shore), "a taken cell blocks");
        // Off the edge, out at sea.
        assert!(!grid.fits(
            CellRect {
                x: 8,
                z: 2,
                width: 4,
                depth: 4
            },
            Footing::Shore
        ));
    }

    #[test]
    fn a_road_goes_round_the_water() {
        // A bay: water at x = 4..6 for z = 0..7, open below it.
        let mut grid = PlacementGrid::centred(1.0, 10, 10);
        grid.set_water(
            CellRect {
                x: 4,
                z: 0,
                width: 2,
                depth: 7,
            },
            true,
        );
        let way = grid.route((1, 1), (8, 1), 100).expect("round the bay");
        assert!(
            way.iter().all(|&c| !grid.is_water(c)),
            "never over the water: {way:?}"
        );
        assert!(way.iter().any(|&(_, z)| z >= 7), "round its end");
        assert_eq!(Placing::new(0, (2, 2)).footing, Footing::Land);
        assert_eq!(
            Placing::new(0, (2, 2)).on(Footing::Shore).footing,
            Footing::Shore
        );
    }
}
