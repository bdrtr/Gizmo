//! What each player sees: a grid of square cells over the ground, each **unexplored**, **explored**
//! or **visible** to a player — the rules under a strategy game's fog of war.
//!
//! The game says, once per sight update, where each player's eyes are: a [`SightSource`] is a centre
//! on the ground and a radius in metres (the game works the radius out — a unit's sight, more on
//! high ground, an ally's eyes passed in as the player's own). [`SightGrid::update`] then makes every
//! cell whose centre lies within a radius **visible**; a cell that was visible and is in no radius
//! now becomes **explored**; and explored never goes back to unexplored. The cell a source stands in
//! is always visible to it, however small its radius.
//!
//! It is game state, not drawing: a server runs it with no renderer, and the answer to "can this
//! player see that cell" is the same on every machine. **Deterministic**: a source's centre and
//! radius are turned once into fixed point (1/256 of a cell) and every cell is decided by integer
//! arithmetic from there; nothing iterates a hash map. [`SightGrid::states`] lists a player's cells
//! in a fixed order, for the game's state hash.
//!
//! **Cheap**: an update costs the cells it paints, not the map — each source fills its rows as
//! spans worked out with one integer square root a row, and a cell's state is a stamp of the update
//! that last saw it, so nothing has to be cleared before painting (a cell is visible when its stamp
//! is the current update's).
//!
//! **Over hills and walls**: [`SightGrid::update_over`] is the same with a [`SightRelief`], the height of what
//! stands in each cell. A cell within the radius is then visible only if nothing between rises above the line
//! from the eye to as high over that cell: what is behind a ridge or a wall is dark, and from higher ground less
//! of it is. Two eyes of one height see each other or neither does.
//!
//! Drawing it is the renderer's fog of war: [`SightGrid::write_texels`] turns one player's cells
//! into one byte a cell, in the order `gizmo_renderer::fog_of_war::FogOfWar::texels` reads them,
//! and the facade's `gizmo::rts::sight_to_fog_of_war` does that to a `FogOfWar` and bumps its
//! version only when a byte changed. The same bytes are what a minimap shades with.
//!
//! What a game builds on it, and the engine leaves to it:
//!
//! - **Hiding what a player cannot see**: the game puts `IsHidden` on another player's unit when
//!   [`SightGrid::visible`] says its cell is not, and takes it off when it is. A hidden entity is
//!   not drawn, casts no shadow, cannot be clicked or boxed, and gets no ring or bar.
//! - **Ghosts of buildings**: what a player last saw of a building is that player's memory, so it is
//!   the game's state — kept when [`SightGrid::state_over`] says the footprint is visible, shown in
//!   its place while the footprint is only explored, dropped when the place is seen again without
//!   it.
//!
//! ```
//! use gizmo_math::Vec2;
//! use gizmo_rts::sight::{SightGrid, SightSource, SightState};
//!
//! // 64 × 64 cells of 2 m over a 128 m map, for two players.
//! let mut sight = SightGrid::centred(2.0, 64, 64, 2).unwrap();
//! sight.update(0, [SightSource::new(Vec2::new(0.0, 0.0), 10.0)]);
//! assert!(sight.visible(0, Vec2::new(6.0, 6.0)));
//! assert_eq!(sight.state(1, Vec2::new(6.0, 6.0)), SightState::Unexplored, "player 1 saw nothing");
//! sight.update(0, [SightSource::new(Vec2::new(40.0, 0.0), 10.0)]);
//! assert_eq!(sight.state(0, Vec2::new(0.0, 0.0)), SightState::Explored, "seen, and left behind");
//! ```

use gizmo_math::Vec2;

/// A cell's fixed-point units: positions and radii are kept in 1/`SUB` of a cell.
const SUB: i64 = 256;
/// How far from the origin a fixed-point coordinate is kept, either way: far past any grid that fits
/// in memory, and far enough inside `i64` that a radius added to it cannot overflow.
const FAR: i64 = 1 << 50;

/// What a player knows of a cell. Ordered: `Unexplored < Explored < Visible`.
///
/// Not `#[non_exhaustive]`: these three are what a fog of war is, and a game matching on them is
/// meant to say what it does with each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SightState {
    /// Never seen.
    Unexplored,
    /// Seen before, not now: the ground is known, what stands on it now is not.
    Explored,
    /// In sight now.
    Visible,
}

/// A player's eyes for one update: a centre on the ground (`x`, `z`) and how far it sees, metres.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct SightSource {
    /// Where it stands, world `(x, z)`.
    pub at: Vec2,
    /// How far it sees, metres. A source whose centre or radius is not finite sees nothing.
    pub radius: f32,
    /// How high its eyes are over the ground of its cell, metres; 1.7 by default. Read only by
    /// [`SightGrid::update_over`].
    pub eye: f32,
}

impl SightSource {
    /// Eyes at `at` (world `x`, `z`) seeing `radius` metres.
    #[must_use]
    pub fn new(at: Vec2, radius: f32) -> Self {
        Self {
            at,
            radius,
            eye: 1.7,
        }
    }

    /// With its eyes `eye` metres over the ground: a tower's, a flyer's.
    #[must_use]
    pub fn with_eye(mut self, eye: f32) -> Self {
        self.eye = eye;
        self
    }
}

/// How high each cell of a [`SightGrid`] stands, for a sight that hills and walls cut
/// ([`SightGrid::update_over`]). Kept in 1/256 of a metre, so that it is decided alike on every machine.
///
/// ```
/// use gizmo_math::Vec2;
/// use gizmo_rts::sight::{SightGrid, SightRelief, SightSource};
///
/// let mut sight = SightGrid::centred(2.0, 64, 64, 1).unwrap();
/// // The ground (a `HeightField::height_at`), and a wall 4 m high along z = 6.
/// let mut relief = SightRelief::from_fn(&sight, |at| 0.02 * at.x);
/// relief.raise(Vec2::new(-20.0, 6.0), Vec2::new(20.0, 6.5), 4.0);
/// sight.update_over(0, [SightSource::new(Vec2::ZERO, 20.0)], &relief);
/// assert!(sight.visible(0, Vec2::new(0.0, 6.2)), "the wall itself");
/// assert!(!sight.visible(0, Vec2::new(0.0, 14.0)), "behind it");
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SightRelief {
    origin: [u32; 2],
    cell: u32,
    width: u32,
    depth: u32,
    heights: Vec<i32>,
}

impl SightRelief {
    /// The relief of `grid` whose cells stand as high as `height` says of their centres (world `x`, `z`).
    #[must_use]
    pub fn from_fn(grid: &SightGrid, mut height: impl FnMut(Vec2) -> f32) -> Self {
        let centre = |i: u32| (i as f32 + 0.5) * grid.cell;
        let rows = 0..grid.depth;
        let cells = rows.flat_map(|z| (0..grid.width).map(move |x| (x, z)));
        Self {
            origin: grid.origin.to_array().map(f32::to_bits),
            cell: grid.cell.to_bits(),
            width: grid.width,
            depth: grid.depth,
            heights: cells
                .map(|(x, z)| fixed_height(height(grid.origin + Vec2::new(centre(x), centre(z)))))
                .collect(),
        }
    }

    /// How high cell `(x, z)` stands, metres; `None` outside the grid.
    #[must_use]
    pub fn height(&self, cell: (i32, i32)) -> Option<f32> {
        self.at(cell).map(|h| h as f32 / SUB as f32)
    }

    /// Sets how high cell `(x, z)` stands, metres. Nothing outside the grid.
    pub fn set(&mut self, (x, z): (i32, i32), height: f32) {
        if x >= 0 && z >= 0 && (x as u32) < self.width && (z as u32) < self.depth {
            self.heights[z as usize * self.width as usize + x as usize] = fixed_height(height);
        }
    }

    /// Raises every cell the world rectangle `min..max` (`x`, `z`) touches to `top` metres at least: a wall, a
    /// building, a wood. To take it away again, [`set`](Self::set) its cells to the ground's height.
    pub fn raise(&mut self, min: Vec2, max: Vec2, top: f32) {
        let (origin, cell) = (self.origin.map(f32::from_bits), f32::from_bits(self.cell));
        let (lo, hi) = (min.min(max).to_array(), min.max(max).to_array());
        let side = |axis: usize, cells: u32| {
            let at = |world: f32| {
                let cell = (f64::from(world) - f64::from(origin[axis])) / f64::from(cell);
                cell.floor() as i64
            };
            at(lo[axis]).max(0)..=at(hi[axis]).min(i64::from(cells) - 1)
        };
        if !(min.is_finite() && max.is_finite()) {
            return;
        }
        let top = fixed_height(top);
        for z in side(1, self.depth) {
            for x in side(0, self.width) {
                let height = &mut self.heights[(z * i64::from(self.width) + x) as usize];
                *height = (*height).max(top);
            }
        }
    }

    fn at(&self, (x, z): (i32, i32)) -> Option<i32> {
        (x >= 0 && z >= 0 && (x as u32) < self.width && (z as u32) < self.depth)
            .then(|| self.heights[z as usize * self.width as usize + x as usize])
    }

    /// Whether it is of `grid`'s cells.
    fn fits(&self, grid: &SightGrid) -> bool {
        self.origin == grid.origin.to_array().map(f32::to_bits)
            && self.cell == grid.cell.to_bits()
            && (self.width, self.depth) == (grid.width, grid.depth)
    }

    /// Whether nothing between the cells `from` and `to` rises above the line from `eye` over the one to `eye`
    /// over the other. The same both ways round.
    ///
    /// The line is followed a cell at a time along its longer axis, by the cell nearest to it across that axis;
    /// where it runs as near to two, by either. From a cell to one that touches it by a corner it goes unless
    /// both cells beside that corner are in its way.
    fn clear(&self, from: (i32, i32), to: (i32, i32), eye: i64) -> bool {
        let (dx, dz) = (
            i64::from(to.0) - i64::from(from.0),
            i64::from(to.1) - i64::from(from.1),
        );
        let steps = dx.abs().max(dz.abs());
        if steps < 2 {
            return true;
        }
        let along_x = dx.abs() == steps;
        let (forward, across) = if along_x {
            (dx.signum(), dz)
        } else {
            (dz.signum(), dx)
        };
        // Off the grid an eye stands on the height of the nearest cell, and nothing is in the way.
        let (width, depth) = (i64::from(self.width), i64::from(self.depth));
        let ground = |(x, z): (i32, i32)| {
            let (x, z) = (
                i64::from(x).clamp(0, width - 1),
                i64::from(z).clamp(0, depth - 1),
            );
            i64::from(self.heights[(z * width + x) as usize]) + eye
        };
        let (start, end) = (ground(from), ground(to));
        // Whether the cell `step` along and `side` across stands above the line, `half` half steps along it.
        let above = |step: i64, side: i64, half: i64| {
            let (x, z) = if along_x {
                (forward * step, side)
            } else {
                (side, forward * step)
            };
            let (x, z) = (i64::from(from.0) + x, i64::from(from.1) + z);
            x >= 0
                && z >= 0
                && x < width
                && z < depth
                && i64::from(self.heights[(z * width + x) as usize]) * 2 * steps
                    > start * (2 * steps - half) + end * half
        };
        // The cells the line can have come by at the last step: the lower of the two across, and which are open.
        let (mut last, mut open) = (0, [true, false]);
        for step in 1..=steps {
            let twice = 2 * across * step + steps;
            let (nearest, tie) = (
                twice.div_euclid(2 * steps),
                twice.rem_euclid(2 * steps) == 0,
            );
            // (halfway between two, `nearest` is the upper)
            let low = nearest - i64::from(tie);
            let reached = |side: i64| {
                if step < steps && above(step, side, 2 * step) {
                    return false;
                }
                (0..2).any(|k| {
                    let was = last + k;
                    open[k as usize]
                        && (was == side
                            || (was - side).abs() == 1
                                && !(above(step, was, 2 * step - 1)
                                    && above(step - 1, side, 2 * step - 1)))
                })
            };
            open = [reached(low), tie && reached(low + 1)];
            if open == [false, false] {
                return false;
            }
            last = low;
        }
        true
    }
}

/// Metres in 1/[`SUB`] of one. What is not a number is no height at all.
fn fixed_height(metres: f32) -> i32 {
    // (kept far enough inside `i64` to be multiplied by a grid's width)
    const HIGH: f64 = (1 << 28) as f64;
    let q = (f64::from(metres) * SUB as f64).round();
    if q.is_nan() {
        0
    } else {
        q.clamp(-HIGH, HIGH) as i32
    }
}

/// One player's cells.
#[derive(Clone, Debug)]
struct PlayerSight {
    /// Per cell, the update that last saw it; 0 never. Visible where it equals `now`.
    stamps: Vec<u32>,
    /// The current update's stamp. Starts at 1, which no cell carries, so nothing is visible
    /// before the first update.
    now: u32,
    /// How many cells are visible now.
    visible: u32,
    /// Bumped by every update that changed a cell's state.
    revision: u64,
}

/// Every player's sight over a rectangle of the ground — see the [module docs](self). A resource,
/// or a field of the game's own simulation state.
#[derive(Clone, Debug)]
pub struct SightGrid {
    origin: Vec2,
    cell: f32,
    width: u32,
    depth: u32,
    players: Vec<PlayerSight>,
}

impl SightGrid {
    /// `width × depth` cells of `cell` metres, cell `(0, 0)`'s corner at world `origin` (`x`, `z`),
    /// for `players` players, every cell unexplored to each. `None` when `cell` is not a finite size
    /// above zero, the grid has no cells, or `origin` is not finite.
    #[must_use]
    pub fn new(origin: Vec2, cell: f32, width: u32, depth: u32, players: usize) -> Option<Self> {
        let cells = (width as usize).checked_mul(depth as usize)?;
        if !(cell.is_finite() && cell > 0.0) || cells == 0 || !origin.is_finite() {
            return None;
        }
        let player = PlayerSight {
            stamps: vec![0; cells],
            now: 1,
            visible: 0,
            revision: 0,
        };
        Some(Self {
            origin,
            cell,
            width,
            depth,
            players: vec![player; players],
        })
    }

    /// As [`new`](Self::new), centred on the world origin — as `PlacementGrid::centred` is, so the
    /// two grids share their cells when they share their size.
    #[must_use]
    pub fn centred(cell: f32, width: u32, depth: u32, players: usize) -> Option<Self> {
        Self::new(
            Vec2::new(-(width as f32) * cell / 2.0, -(depth as f32) * cell / 2.0),
            cell,
            width,
            depth,
            players,
        )
    }

    /// World `(x, z)` of cell `(0, 0)`'s corner.
    #[must_use]
    pub fn origin(&self) -> Vec2 {
        self.origin
    }

    /// Edge of one cell, metres.
    #[must_use]
    pub fn cell(&self) -> f32 {
        self.cell
    }

    /// Cells along X.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Cells along Z.
    #[must_use]
    pub fn depth(&self) -> u32 {
        self.depth
    }

    /// How much of the world it covers, metres along X and Z.
    #[must_use]
    pub fn size(&self) -> Vec2 {
        Vec2::new(self.width as f32, self.depth as f32) * self.cell
    }

    /// How many players it keeps.
    #[must_use]
    pub fn players(&self) -> usize {
        self.players.len()
    }

    /// A world coordinate along one axis in fixed point: 1/[`SUB`] of a cell from the origin. In
    /// `f64`, whose subtraction, division and rounding are exact to the IEEE rule on every machine,
    /// so the same `f32` input gives the same integer everywhere.
    /// Clamped to `±FAR`; a coordinate that is not a number is far off the grid.
    fn fixed(&self, world: f32, origin: f32) -> i64 {
        let q =
            ((f64::from(world) - f64::from(origin)) / f64::from(self.cell) * SUB as f64).round();
        if q.is_nan() {
            -FAR
        } else {
            (q as i64).clamp(-FAR, FAR)
        }
    }

    /// The cell a world point falls in. May lie outside the grid.
    #[must_use]
    pub fn cell_at(&self, at: Vec2) -> (i32, i32) {
        let clamp = |q: i64| {
            q.div_euclid(SUB)
                .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
        };
        (
            clamp(self.fixed(at.x, self.origin.x)),
            clamp(self.fixed(at.y, self.origin.y)),
        )
    }

    fn index(&self, (x, z): (i32, i32)) -> Option<usize> {
        (x >= 0 && z >= 0 && (x as u32) < self.width && (z as u32) < self.depth)
            .then(|| z as usize * self.width as usize + x as usize)
    }

    fn player(&self, player: usize) -> &PlayerSight {
        let count = self.players.len();
        self.players
            .get(player)
            .unwrap_or_else(|| panic!("sight: player {player} of {count}"))
    }

    /// One sight update for `player`: the cells within any source's radius become visible, the
    /// visible ones no source reaches now become explored. Returns whether any cell's state changed
    /// (then [`revision`](Self::revision) moved too).
    ///
    /// # Panics
    /// If `player` is not below [`players`](Self::players).
    pub fn update(
        &mut self,
        player: usize,
        sources: impl IntoIterator<Item = SightSource>,
    ) -> bool {
        self.update_cut(player, sources, None)
    }

    /// [`update`](Self::update) where `relief` cuts the sight: a cell within a radius is visible if nothing
    /// between it and the source's cell rises above the line from the source's [`eye`](SightSource::eye) to as
    /// high over that cell. The cells next to a source are always in its sight.
    ///
    /// It costs the cells between as well as the cells seen, but a cell one source has seen is not worked out
    /// for the next.
    ///
    /// # Panics
    /// If `player` is not below [`players`](Self::players), or `relief` was made for another grid.
    pub fn update_over(
        &mut self,
        player: usize,
        sources: impl IntoIterator<Item = SightSource>,
        relief: &SightRelief,
    ) -> bool {
        assert!(relief.fits(self), "sight: the relief is another grid's");
        self.update_cut(player, sources, Some(relief))
    }

    fn update_cut(
        &mut self,
        player: usize,
        sources: impl IntoIterator<Item = SightSource>,
        relief: Option<&SightRelief>,
    ) -> bool {
        let count = self.players.len();
        let (width, depth) = (i64::from(self.width), i64::from(self.depth));
        // A radius past the grid's width plus its depth covers all of it from anywhere in it.
        let reach = (width + depth) * SUB;
        let quantised: Vec<(i64, i64, i64, i64)> = sources
            .into_iter()
            .filter(|s| s.at.is_finite() && s.radius.is_finite())
            .map(|s| {
                let r = (f64::from(s.radius.max(0.0)) / f64::from(self.cell) * SUB as f64).round()
                    as i64;
                (
                    self.fixed(s.at.x, self.origin.x),
                    self.fixed(s.at.y, self.origin.y),
                    r.min(reach),
                    i64::from(fixed_height(s.eye)),
                )
            })
            .collect();
        let sight = self
            .players
            .get_mut(player)
            .unwrap_or_else(|| panic!("sight: player {player} of {count}"));
        if sight.now == u32::MAX {
            // Four billion updates: renumber, keeping what is visible visible and the rest explored.
            let last = sight.now;
            for s in &mut sight.stamps {
                *s = match *s {
                    0 => 0,
                    s if s == last => 2,
                    _ => 1,
                };
            }
            sight.now = 2;
        }
        let was = sight.now;
        sight.now += 1;
        let now = sight.now;
        let (mut newly, mut kept, mut visible) = (0u32, 0u32, 0u32);
        let mut mark = |stamps: &mut [u32], i: usize| {
            let s = stamps[i];
            if s != now {
                if s == was {
                    kept += 1;
                } else {
                    newly += 1;
                }
                stamps[i] = now;
                visible += 1;
            }
        };
        let stamps = &mut sight.stamps;
        // A cell's centre is at `c * SUB + SUB / 2`; `floor` and `ceil` of a division by `SUB`.
        let floor = |a: i64| a.div_euclid(SUB);
        let ceil = |a: i64| -(-a).div_euclid(SUB);
        for &(qx, qz, r, eye) in &quantised {
            // The cell it stands in, whatever its radius.
            let (cx, cz) = (floor(qx), floor(qz));
            if (0..width).contains(&cx) && (0..depth).contains(&cz) {
                mark(stamps, (cz * width + cx) as usize);
            }
            let rows = ceil(qz - r - SUB / 2).max(0)..=floor(qz + r - SUB / 2).min(depth - 1);
            for row in rows {
                let dz = i128::from(row * SUB + SUB / 2 - qz);
                let left = i128::from(r) * i128::from(r) - dz * dz;
                if left < 0 {
                    continue;
                }
                // At most `r`, which is at most the grid's width plus its depth.
                let span = (left as u128).isqrt() as i64;
                let (first, last) = (
                    ceil(qx - span - SUB / 2).max(0),
                    floor(qx + span - SUB / 2).min(width - 1),
                );
                for col in first..=last {
                    let cell = (row * width + col) as usize;
                    if let Some(relief) = relief {
                        // (an eye so far off that its cell is no `i32` reaches no cell)
                        let from = (cx as i32, cz as i32);
                        if stamps[cell] == now || !relief.clear(from, (col as i32, row as i32), eye)
                        {
                            continue;
                        }
                    }
                    mark(stamps, cell);
                }
            }
        }
        let changed = newly > 0 || kept != sight.visible;
        sight.visible = visible;
        if changed {
            sight.revision += 1;
        }
        changed
    }

    /// What `player` knows of cell `(x, z)`; unexplored outside the grid.
    ///
    /// # Panics
    /// If `player` is not below [`players`](Self::players).
    #[must_use]
    pub fn cell_state(&self, player: usize, cell: (i32, i32)) -> SightState {
        let sight = self.player(player);
        match self.index(cell).map(|i| sight.stamps[i]) {
            Some(s) if s == sight.now => SightState::Visible,
            Some(0) | None => SightState::Unexplored,
            Some(_) => SightState::Explored,
        }
    }

    /// What `player` knows of the cell under world `(x, z)`; unexplored outside the grid.
    ///
    /// # Panics
    /// If `player` is not below [`players`](Self::players).
    #[must_use]
    pub fn state(&self, player: usize, at: Vec2) -> SightState {
        self.cell_state(player, self.cell_at(at))
    }

    /// Whether `player` sees world `(x, z)` now.
    ///
    /// # Panics
    /// If `player` is not below [`players`](Self::players).
    #[must_use]
    pub fn visible(&self, player: usize, at: Vec2) -> bool {
        self.state(player, at) == SightState::Visible
    }

    /// The most `player` knows of any cell the world rectangle `min..max` (`x`, `z`) touches: visible
    /// if one of them is in sight. For a building's footprint — it is seen when any of it is.
    ///
    /// # Panics
    /// If `player` is not below [`players`](Self::players).
    #[must_use]
    pub fn state_over(&self, player: usize, min: Vec2, max: Vec2) -> SightState {
        let (lo, hi) = (self.cell_at(min.min(max)), self.cell_at(min.max(max)));
        let (x0, z0) = (lo.0.max(0), lo.1.max(0));
        let (x1, z1) = (
            hi.0.min(self.width as i32 - 1),
            hi.1.min(self.depth as i32 - 1),
        );
        let mut best = SightState::Unexplored;
        for z in z0..=z1 {
            for x in x0..=x1 {
                best = best.max(self.cell_state(player, (x, z)));
                if best == SightState::Visible {
                    return best;
                }
            }
        }
        best
    }

    /// How many cells `player` sees now.
    ///
    /// # Panics
    /// If `player` is not below [`players`](Self::players).
    #[must_use]
    pub fn visible_cells(&self, player: usize) -> u32 {
        self.player(player).visible
    }

    /// Bumped by every [`update`](Self::update) of `player` that changed a cell's state: while it
    /// stands, what was drawn from this player's cells is still right.
    ///
    /// # Panics
    /// If `player` is not below [`players`](Self::players).
    #[must_use]
    pub fn revision(&self, player: usize) -> u64 {
        self.player(player).revision
    }

    /// Every cell's state for `player`, row by row along X from cell `(0, 0)` — for a state hash,
    /// or a save.
    ///
    /// # Panics
    /// If `player` is not below [`players`](Self::players).
    pub fn states(&self, player: usize) -> impl Iterator<Item = SightState> + '_ {
        let sight = self.player(player);
        sight.stamps.iter().map(move |&s| match s {
            0 => SightState::Unexplored,
            s if s == sight.now => SightState::Visible,
            _ => SightState::Explored,
        })
    }

    /// `player`'s cells as one byte each — `shades[0]` unexplored, `shades[1]` explored, `shades[2]`
    /// visible — row by row along X from cell `(0, 0)`, which is the order and the meaning of the
    /// renderer's `FogOfWar::texels` (255 full sight). `out` is resized to the grid; returns whether
    /// any byte changed.
    ///
    /// # Panics
    /// If `player` is not below [`players`](Self::players).
    pub fn write_texels(&self, player: usize, shades: [u8; 3], out: &mut Vec<u8>) -> bool {
        let sight = self.player(player);
        let mut changed = out.len() != sight.stamps.len();
        out.resize(sight.stamps.len(), 0);
        for (texel, &s) in out.iter_mut().zip(&sight.stamps) {
            let shade = shades[match s {
                0 => 0,
                s if s == sight.now => 2,
                _ => 1,
            }];
            changed |= *texel != shade;
            *texel = shade;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 32 × 32 cells of 2 m with cell (0, 0)'s corner at the world origin, two players.
    fn grid() -> SightGrid {
        SightGrid::new(Vec2::ZERO, 2.0, 32, 32, 2).unwrap()
    }

    /// The centre of cell `(x, z)` in the grid above.
    fn centre(x: i32, z: i32) -> Vec2 {
        Vec2::new(x as f32 * 2.0 + 1.0, z as f32 * 2.0 + 1.0)
    }

    #[test]
    fn a_cell_is_visible_when_its_centre_is_within_the_radius() {
        let mut s = grid();
        // At cell (10, 10)'s centre, seeing 6 m: three cells either way along an axis, and the
        // diagonal (2, 2) at 5.66 m, but not (3, 2) at 7.2 m.
        assert!(s.update(0, [SightSource::new(centre(10, 10), 6.0)]));
        for (dx, dz, seen) in [
            (0, 0, true),
            (3, 0, true),
            (0, -3, true),
            (4, 0, false),
            (2, 2, true),
            (3, 2, false),
            (-2, -2, true),
        ] {
            assert_eq!(
                s.cell_state(0, (10 + dx, 10 + dz)) == SightState::Visible,
                seen,
                "({dx}, {dz})"
            );
        }
        // A disc of radius 3 cells counted by centres: 29 cells.
        assert_eq!(s.visible_cells(0), 29);
        assert_eq!(
            s.states(0).filter(|&c| c == SightState::Visible).count(),
            29
        );
        assert_eq!(
            s.state(1, centre(10, 10)),
            SightState::Unexplored,
            "player 1 saw nothing"
        );
    }

    /// Flat ground cuts nothing: the same cells as without it, wherever the eyes are, off the grid as well.
    #[test]
    fn over_flat_ground_sight_is_the_radius() {
        let eyes: Vec<_> = (0..40)
            .map(|i| {
                let at = Vec2::new((i * 37 % 83) as f32 - 9.0, (i * 53 % 79) as f32 - 7.0);
                SightSource::new(at, 3.0 + (i % 9) as f32)
            })
            .collect();
        let (mut open, mut over) = (grid(), grid());
        let flat = SightRelief::from_fn(&over, |_| 12.5);
        for n in [40, 17, 0] {
            open.update(0, eyes[..n].iter().copied());
            over.update_over(0, eyes[..n].iter().copied(), &flat);
            assert!(open.states(0).eq(over.states(0)), "{n} eyes");
            assert_eq!(open.visible_cells(0), over.visible_cells(0));
        }
    }

    /// A wall is seen and what is behind it is not, straight or slantwise, however thin; past its end, and over
    /// it from a tower, the ground behind is seen.
    #[test]
    fn a_wall_hides_what_is_behind_it() {
        let mut s = grid();
        let mut relief = SightRelief::from_fn(&s, |_| 0.0);
        relief.raise(Vec2::new(20.5, 0.0), Vec2::new(21.5, 39.0), 3.0);
        assert_eq!(relief.height((10, 19)), Some(3.0));
        assert_eq!(relief.height((10, 20)), Some(0.0));
        assert_eq!(relief.height((9, 5)), Some(0.0));
        s.update_over(0, [SightSource::new(centre(5, 5), 30.0)], &relief);
        for z in 0..12 {
            assert_eq!(s.cell_state(0, (9, z)), SightState::Visible, "before, {z}");
            assert_eq!(
                s.cell_state(0, (10, z)),
                SightState::Visible,
                "the wall, {z}"
            );
            for x in 11..17 {
                assert_eq!(s.cell_state(0, (x, z)), SightState::Unexplored, "{x} {z}");
            }
        }
        s.update_over(0, [SightSource::new(centre(9, 24), 12.0)], &relief);
        assert_eq!(
            s.cell_state(0, (13, 25)),
            SightState::Visible,
            "past its end"
        );
        let tower = SightSource::new(centre(5, 5), 30.0).with_eye(20.0);
        s.update_over(0, [tower], &relief);
        assert_eq!(s.cell_state(0, (16, 5)), SightState::Visible, "over it");

        // Slantwise, a cell touching the next by its corner alone: no line goes between them.
        let mut relief = SightRelief::from_fn(&s, |_| 0.0);
        for i in 0..32 {
            relief.set((i, 31 - i), 3.0);
        }
        let mut s = grid();
        s.update_over(0, [SightSource::new(centre(12, 12), 60.0)], &relief);
        for z in 0..32 {
            for x in 0..32 {
                let seen = s.cell_state(0, (x, z)) == SightState::Visible;
                assert_eq!(seen, x + z <= 31, "{x} {z}");
            }
        }
    }

    /// Up on a ridge both sides are in sight; from the foot of it the far side is not.
    #[test]
    fn a_ridge_hides_its_far_side_from_below() {
        let mut s = grid();
        let relief = SightRelief::from_fn(&s, |at| (12.0 - (at.x - 33.0).abs() * 0.8).max(0.0));
        s.update_over(0, [SightSource::new(centre(16, 16), 24.0)], &relief);
        for x in 5..28 {
            assert_eq!(
                s.cell_state(0, (x, 16)),
                SightState::Visible,
                "from the top, {x}"
            );
        }
        let mut s = grid();
        s.update_over(0, [SightSource::new(centre(8, 16), 40.0)], &relief);
        for x in 0..32 {
            let seen = s.cell_state(0, (x, 16)) == SightState::Visible;
            if x <= 16 || x >= 19 {
                assert_eq!(seen, x <= 16, "from the foot, {x}");
            }
        }
    }

    /// Over any relief: what one eye sees sees it, eyes together see what each does and in any order, and a
    /// higher eye sees no less on flat ground with walls.
    #[test]
    fn sight_over_a_relief_is_mutual_and_the_eyes_order_is_nothing() {
        let mut s = SightGrid::new(Vec2::new(-7.0, 3.0), 1.5, 20, 17, 1).unwrap();
        let rough = SightRelief::from_fn(&s, |at| {
            ((at.x * 12.9898 + at.y * 78.233).sin() * 43_758.547)
                .fract()
                .abs()
                * 6.0
        });
        let at =
            |x: i32, z: i32| Vec2::new(-7.0 + 1.5 * (x as f32 + 0.5), 3.0 + 1.5 * (z as f32 + 0.5));
        let cells: Vec<(i32, i32)> = (0..17).flat_map(|z| (0..20).map(move |x| (x, z))).collect();
        let sees: Vec<Vec<bool>> = cells
            .iter()
            .map(|&(x, z)| {
                s.update_over(0, [SightSource::new(at(x, z), 100.0)], &rough);
                s.states(0).map(|c| c == SightState::Visible).collect()
            })
            .collect();
        let mut hidden = 0;
        for (i, row) in sees.iter().enumerate() {
            for (j, &seen) in row.iter().enumerate() {
                assert_eq!(seen, sees[j][i], "{:?} and {:?}", cells[i], cells[j]);
                hidden += usize::from(!seen);
                let near = (cells[i].0 - cells[j].0)
                    .abs()
                    .max((cells[i].1 - cells[j].1).abs());
                assert!(seen || near > 1, "neighbours");
            }
        }
        assert!(hidden > 20_000, "a rough ground hides: {hidden}");
        let some = [7, 130, 222, 301];
        let eyes = some.map(|i| SightSource::new(at(cells[i].0, cells[i].1), 100.0));
        for eyes in [eyes, [eyes[2], eyes[0], eyes[3], eyes[1]]] {
            s.update_over(0, eyes, &rough);
            for (j, state) in s.states(0).enumerate() {
                let any = some.iter().any(|&i| sees[i][j]);
                assert_eq!(state == SightState::Visible, any, "{:?}", cells[j]);
            }
        }
    }

    #[test]
    #[should_panic(expected = "another grid's")]
    fn a_relief_of_another_grid_is_refused() {
        let relief = SightRelief::from_fn(&SightGrid::centred(2.0, 32, 32, 1).unwrap(), |_| 0.0);
        grid().update_over(0, [], &relief);
    }

    #[test]
    fn what_is_left_behind_is_explored_and_stays_so() {
        let mut s = grid();
        s.update(0, [SightSource::new(centre(5, 5), 4.0)]);
        s.update(0, [SightSource::new(centre(20, 20), 4.0)]);
        assert_eq!(s.cell_state(0, (5, 5)), SightState::Explored);
        assert_eq!(s.cell_state(0, (20, 20)), SightState::Visible);
        assert_eq!(s.cell_state(0, (12, 12)), SightState::Unexplored);
        // No eyes at all: nothing visible, everything once seen explored.
        s.update(0, []);
        assert_eq!(s.visible_cells(0), 0);
        assert_eq!(s.cell_state(0, (5, 5)), SightState::Explored);
        assert_eq!(s.cell_state(0, (20, 20)), SightState::Explored);
        let explored = s.states(0).filter(|&c| c == SightState::Explored).count();
        assert_eq!(explored, 2 * 13, "two discs of radius 2 cells");
    }

    #[test]
    fn an_update_says_whether_anything_changed() {
        let mut s = grid();
        let eyes = [
            SightSource::new(centre(8, 8), 5.0),
            SightSource::new(centre(9, 8), 5.0),
        ];
        assert!(s.update(0, eyes));
        let rev = s.revision(0);
        assert!(!s.update(0, eyes), "the same eyes again");
        assert!(!s.update(0, [eyes[1], eyes[0]]), "in another order");
        assert_eq!(s.revision(0), rev);
        assert!(s.update(0, [eyes[0]]), "one eye fewer: a column goes dark");
        assert_eq!(s.revision(0), rev + 1);
        assert!(s.update(0, eyes), "and back");
    }

    #[test]
    fn a_source_sees_its_own_cell_and_off_grid_eyes_see_inside_only() {
        let mut s = grid();
        s.update(0, [SightSource::new(Vec2::new(0.3, 0.3), 0.1)]);
        assert_eq!(s.visible_cells(0), 1, "the cell it stands in");
        // 3 m off the grid's left edge, seeing 6 m: only the columns within reach.
        s.update(1, [SightSource::new(Vec2::new(-3.0, 31.0), 6.0)]);
        assert_eq!(s.cell_state(1, (0, 15)), SightState::Visible);
        assert_eq!(
            s.cell_state(1, (1, 15)),
            SightState::Visible,
            "6 m from 3 m off: the second column's centre is 6 m away"
        );
        assert_eq!(s.cell_state(1, (2, 15)), SightState::Unexplored);
        assert_eq!(
            s.state(1, Vec2::new(-1.0, 31.0)),
            SightState::Unexplored,
            "off the grid is unexplored"
        );
        // Far off, at the end of `f32`, not finite.
        let far = [(1e9, 0.0), (-f32::MAX, f32::MAX), (f32::NAN, 0.0)]
            .map(|(x, z)| SightSource::new(Vec2::new(x, z), 10.0));
        assert!(s.update(1, far), "what was visible is no longer");
        assert_eq!(s.visible_cells(1), 0);
        assert_eq!(
            s.state(1, Vec2::new(f32::NAN, 1.0)),
            SightState::Unexplored,
            "nowhere is off the grid"
        );
        s.update(1, [SightSource::new(centre(0, 0), f32::MAX)]);
        assert_eq!(
            s.visible_cells(1),
            32 * 32,
            "a radius past the map sees all of it"
        );
        s.update(1, [SightSource::new(centre(0, 0), f32::INFINITY)]);
        assert_eq!(
            s.visible_cells(1),
            0,
            "an infinite radius is not finite: it sees nothing"
        );
    }

    #[test]
    fn texels_follow_the_states_in_the_fog_of_wars_order() {
        let mut s = SightGrid::new(Vec2::new(-10.0, 4.0), 2.0, 8, 5, 1).unwrap();
        s.update(
            0,
            [SightSource::new(
                Vec2::new(-10.0 + 2.0 * 6.5, 4.0 + 2.0 * 1.5),
                0.5,
            )],
        );
        s.update(
            0,
            [SightSource::new(
                Vec2::new(-10.0 + 2.0 * 2.5, 4.0 + 2.0 * 3.5),
                0.5,
            )],
        );
        let mut texels = Vec::new();
        assert!(s.write_texels(0, [0, 110, 255], &mut texels));
        assert_eq!(texels.len(), 40);
        // Row by row along x: index z * width + x.
        assert_eq!(texels[8 + 6], 110, "cell (6, 1): seen before");
        assert_eq!(texels[3 * 8 + 2], 255, "cell (2, 3): in sight");
        assert_eq!(texels.iter().filter(|&&t| t == 0).count(), 38);
        for (t, state) in texels.iter().zip(s.states(0)) {
            assert_eq!(*t, [0, 110, 255][state as usize]);
        }
        assert!(
            !s.write_texels(0, [0, 110, 255], &mut texels),
            "nothing changed"
        );
        assert!(
            s.write_texels(0, [0, 90, 255], &mut texels),
            "another shade is a change"
        );
    }

    #[test]
    fn a_footprint_is_seen_when_any_of_it_is() {
        let mut s = grid();
        s.update(0, [SightSource::new(centre(10, 10), 1.0)]);
        let (min, max) = (Vec2::new(19.0, 19.0), Vec2::new(26.0, 26.0));
        assert_eq!(
            s.state_over(0, min, max),
            SightState::Visible,
            "cell (10, 10) is under its corner"
        );
        s.update(0, []);
        assert_eq!(s.state_over(0, min, max), SightState::Explored);
        assert_eq!(
            s.state_over(0, Vec2::new(40.0, 40.0), Vec2::new(30.0, 30.0)),
            SightState::Unexplored,
            "corners either way"
        );
        assert_eq!(
            s.state_over(0, Vec2::new(-50.0, -50.0), Vec2::new(-40.0, -40.0)),
            SightState::Unexplored,
            "off the grid"
        );
    }

    #[test]
    fn the_same_eyes_give_the_same_cells_in_any_order_and_every_time() {
        let eyes: Vec<SightSource> = (0..200)
            .map(|i| {
                SightSource::new(
                    Vec2::new(
                        (i * 37 % 61) as f32 * 0.97 + 0.13,
                        (i * 53 % 59) as f32 * 1.03,
                    ),
                    3.0 + (i % 7) as f32 * 1.3,
                )
            })
            .collect();
        let run = |eyes: &[SightSource]| {
            let mut s = grid();
            s.update(0, eyes.iter().copied());
            s.update(0, eyes.iter().take(120).copied());
            s.states(0).collect::<Vec<_>>()
        };
        let forward = run(&eyes);
        let mut reversed = eyes.clone();
        reversed[..120].reverse();
        assert_eq!(forward, run(&reversed));
        assert_eq!(forward, run(&eyes));
        // And against the definition, cell by cell: within a radius of the second set, visible;
        // otherwise explored if within one of the first.
        let near = |c: Vec2, set: &[SightSource]| {
            set.iter().any(|e| (c - e.at).length() <= e.radius - 0.01)
        };
        let far = |c: Vec2, set: &[SightSource]| {
            set.iter().all(|e| (c - e.at).length() > e.radius + 0.01)
        };
        for (i, state) in forward.iter().enumerate() {
            let c = centre(i as i32 % 32, i as i32 / 32);
            if near(c, &eyes[..120]) {
                assert_eq!(*state, SightState::Visible, "{c:?}");
            } else if far(c, &eyes[..120]) && near(c, &eyes) {
                assert_eq!(*state, SightState::Explored, "{c:?}");
            } else if far(c, &eyes) {
                assert_eq!(*state, SightState::Unexplored, "{c:?}");
            }
        }
    }

    #[test]
    fn renumbering_after_four_billion_updates_keeps_what_was_known() {
        let mut s = grid();
        s.update(0, [SightSource::new(centre(4, 4), 2.0)]);
        s.update(0, [SightSource::new(centre(20, 4), 2.0)]);
        let before: Vec<_> = s.states(0).collect();
        s.players[0].now = u32::MAX;
        for st in &mut s.players[0].stamps {
            if *st == 3 {
                *st = u32::MAX;
            }
        }
        assert_eq!(s.states(0).collect::<Vec<_>>(), before);
        assert!(
            !s.update(0, [SightSource::new(centre(20, 4), 2.0)]),
            "the same eyes after the wrap change nothing"
        );
        assert_eq!(s.states(0).collect::<Vec<_>>(), before);
    }

    #[test]
    fn a_grid_needs_a_cell_and_cells() {
        assert!(SightGrid::new(Vec2::ZERO, 0.0, 4, 4, 1).is_none());
        assert!(SightGrid::new(Vec2::ZERO, f32::NAN, 4, 4, 1).is_none());
        assert!(SightGrid::new(Vec2::ZERO, 2.0, 0, 4, 1).is_none());
        assert!(SightGrid::new(Vec2::new(f32::INFINITY, 0.0), 2.0, 4, 4, 1).is_none());
        let s = SightGrid::centred(2.0, 10, 6, 3).unwrap();
        assert_eq!(
            (s.origin(), s.size(), s.players()),
            (Vec2::new(-10.0, -6.0), Vec2::new(20.0, 12.0), 3)
        );
    }
}
