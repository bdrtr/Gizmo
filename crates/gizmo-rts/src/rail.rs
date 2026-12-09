//! Rails: wagons that run on track and nowhere else, and never into one another.
//!
//! A [`RailNetwork`] is track laid cell by cell on a grid (a strategy game's 2 m placement grid),
//! each piece joined to the pieces beside it. Where track meets three or four ways, or ends, is a
//! *node* — a switch, a crossing, a station at the end of a line; the track between two nodes is a
//! *stretch*. A loop with no node on it gets one, so every stretch has two ends.
//!
//! [`RailTraffic`] moves wagons along routes over the network, by block signalling over the
//! stretches: before a wagon runs on, it books every stretch left on its route in the way it will
//! run, all at once or none. Wagons running the same way share a stretch and keep their distance
//! (`gap`) behind one another; a wagon that would run against one booked the other way waits where
//! it stands — at the station, at the switch — until the line is clear. So on a single line one
//! wagon waits at its end for the other to come through, and no two meet head on. Wagons that may
//! *pass* ([`RailTraffic::set_passes`]: a passing place at every switch, in the game's terms) do
//! not book against one another. A switch or a crossing is held by the wagons a gap either side of
//! it going through it the same way (or the very way back, when they may pass); one coming through
//! it another way waits a gap short of it.
//! A wagon standing at an end of track, or where another stops, is at the platform: the other comes
//! in beside it.
//!
//! Wagons are points on their route, metres along it; one stands at the centre of a cell or on the
//! straight line between two neighbours' centres. Pure arithmetic over keys kept in order:
//! deterministic, for a lockstep simulation.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use gizmo_math::{Vec2, Vec3};

/// A cell of the grid the track is laid on: `(x, z)` indices.
pub type Cell = (i32, i32);

const SIDES: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

/// Track laid on a grid of square cells, and its shape: nodes and the stretches between them.
#[derive(Clone, Debug, PartialEq)]
pub struct RailNetwork {
    /// World `(x, z)` of cell `(0, 0)`'s corner.
    pub origin: Vec2,
    /// Edge of one cell, metres.
    pub cell: f32,
    track: BTreeSet<Cell>,
    nodes: BTreeSet<Cell>,
    /// Each stretch's cells in order, and the nodes at its two ends (`None`: none, an open end
    /// cannot happen — an end of track is a node).
    stretches: Vec<Stretch>,
    /// The stretch a cell is on and its place along it.
    on: BTreeMap<Cell, (usize, usize)>,
    version: u64,
}

#[derive(Clone, Debug, PartialEq)]
struct Stretch {
    cells: Vec<Cell>,
    /// The node before `cells[0]` and the one after its last cell.
    ends: (Cell, Cell),
}

impl RailNetwork {
    /// No track, on a grid of `cell`-metre cells whose cell `(0, 0)` has its corner at `origin`.
    pub fn new(origin: Vec2, cell: f32) -> Self {
        Self {
            origin,
            cell,
            track: BTreeSet::new(),
            nodes: BTreeSet::new(),
            stretches: Vec::new(),
            on: BTreeMap::new(),
            version: 0,
        }
    }

    /// Lays track on `cell` (nothing if there is some).
    pub fn lay(&mut self, cell: Cell) {
        if self.track.insert(cell) {
            self.reshape();
        }
    }

    /// Lays track on every one of `cells`.
    pub fn lay_all(&mut self, cells: impl IntoIterator<Item = Cell>) {
        let before = self.track.len();
        self.track.extend(cells);
        if self.track.len() != before {
            self.reshape();
        }
    }

    /// Takes the track off `cell`; whether there was any.
    pub fn lift(&mut self, cell: Cell) -> bool {
        let had = self.track.remove(&cell);
        if had {
            self.reshape();
        }
        had
    }

    /// Whether there is track on `cell`.
    pub fn has(&self, cell: Cell) -> bool {
        self.track.contains(&cell)
    }

    /// Every cell with track, in order.
    pub fn cells(&self) -> impl Iterator<Item = Cell> + '_ {
        self.track.iter().copied()
    }

    /// Whether `cell` is a node: a switch, a crossing or an end of track.
    pub fn is_node(&self, cell: Cell) -> bool {
        self.nodes.contains(&cell)
    }

    /// Whether `cell` is an end of track: a station's platform, where wagons may stand together.
    pub fn is_end(&self, cell: Cell) -> bool {
        self.has(cell) && self.neighbours(cell).count() <= 1
    }

    /// How many stretches the track makes between its nodes.
    pub fn stretch_count(&self) -> usize {
        self.stretches.len()
    }

    /// Counts every change to the track: a [`RailTraffic`] sees by it that the shape it booked
    /// over is gone.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The world point at the centre of `cell`, on the ground (`y` 0).
    pub fn centre_of(&self, cell: Cell) -> Vec3 {
        Vec3::new(
            self.origin.x + (cell.0 as f32 + 0.5) * self.cell,
            0.0,
            self.origin.y + (cell.1 as f32 + 0.5) * self.cell,
        )
    }

    /// The cell a world point falls in.
    pub fn cell_at(&self, at: Vec3) -> Cell {
        (
            ((at.x - self.origin.x) / self.cell).floor() as i32,
            ((at.z - self.origin.y) / self.cell).floor() as i32,
        )
    }

    /// The shortest way along the track from `from` to `to`, both included, each cell beside the
    /// next; ties go to the neighbour first in the order +x, −x, +z, −z. `None` when either has no
    /// track or the track does not join them.
    pub fn route(&self, from: Cell, to: Cell) -> Option<Vec<Cell>> {
        if !self.has(from) || !self.has(to) {
            return None;
        }
        let mut came: BTreeMap<Cell, Cell> = BTreeMap::new();
        let mut queue = VecDeque::from([from]);
        came.insert(from, from);
        while let Some(c) = queue.pop_front() {
            if c == to {
                let mut way = vec![to];
                let mut at = to;
                while at != from {
                    at = came[&at];
                    way.push(at);
                }
                way.reverse();
                return Some(way);
            }
            for n in self.neighbours(c) {
                if let std::collections::btree_map::Entry::Vacant(e) = came.entry(n) {
                    e.insert(c);
                    queue.push_back(n);
                }
            }
        }
        None
    }

    fn neighbours(&self, (x, z): Cell) -> impl Iterator<Item = Cell> + '_ {
        SIDES
            .iter()
            .map(move |(dx, dz)| (x + dx, z + dz))
            .filter(|n| self.track.contains(n))
    }

    /// Finds the nodes and the stretches again, after the track changed.
    fn reshape(&mut self) {
        self.version += 1;
        self.nodes = self
            .track
            .iter()
            .copied()
            .filter(|&c| self.neighbours(c).count() != 2)
            .collect();
        self.stretches.clear();
        self.on.clear();
        let cells: Vec<Cell> = self.track.iter().copied().collect();
        for c in cells {
            if self.nodes.contains(&c) || self.on.contains_key(&c) {
                continue;
            }
            let sides: Vec<Cell> = self.neighbours(c).collect();
            let (ahead, back) = (self.walk(c, sides[0]), self.walk(c, sides[1]));
            let (cells, ends) = match (ahead, back) {
                (Walk::To(a, ahead), Walk::To(b, back)) => {
                    let mut cells: Vec<Cell> = back.into_iter().rev().collect();
                    cells.push(c);
                    cells.extend(ahead);
                    (cells, (b, a))
                }
                // A loop with no node on it: this cell becomes its node.
                (Walk::Round(round), _) | (_, Walk::Round(round)) => {
                    self.nodes.insert(c);
                    (round, (c, c))
                }
            };
            let id = self.stretches.len();
            for (i, &cell) in cells.iter().enumerate() {
                self.on.insert(cell, (id, i));
            }
            self.stretches.push(Stretch { cells, ends });
        }
    }

    /// From `start` through its neighbour `first`, the cells up to the next node (it not
    /// included), or round to `start` again.
    fn walk(&self, start: Cell, first: Cell) -> Walk {
        let (mut prev, mut at) = (start, first);
        let mut cells = Vec::new();
        loop {
            if at == start {
                return Walk::Round(cells);
            }
            if self.nodes.contains(&at) {
                return Walk::To(at, cells);
            }
            cells.push(at);
            let next = self
                .neighbours(at)
                .find(|&n| n != prev)
                .expect("a cell between two others has a way on");
            (prev, at) = (at, next);
        }
    }

    /// The stretch a route enters at `path[i]`, and the way it runs along it: `true` from its first
    /// cell toward its last.
    fn booking(&self, path: &[Cell], i: usize) -> Option<(usize, bool)> {
        let &(id, at) = self.on.get(&path[i])?;
        let s = &self.stretches[id];
        let last = s.cells.len() - 1;
        let place = |c: &Cell| {
            self.on
                .get(c)
                .filter(|(sid, _)| *sid == id)
                .map(|&(_, p)| p)
        };
        // Along the stretch, from one of its cells to the next.
        if let Some(next) = path.get(i + 1).and_then(place) {
            return Some((id, next > at));
        }
        if let Some(prev) = i.checked_sub(1).and_then(|p| place(&path[p])) {
            return Some((id, at > prev));
        }
        // On it at one cell only: in from an end, or out to one.
        let forward = match (i.checked_sub(1).map(|p| path[p]), path.get(i + 1)) {
            (Some(prev), _)
                if at == 0 && prev == s.ends.0 && (last > 0 || s.ends.0 != s.ends.1) =>
            {
                true
            }
            (Some(prev), _) if at == last && prev == s.ends.1 => false,
            (_, Some(&next)) => at == last && next == s.ends.1,
            _ => true,
        };
        Some((id, forward))
    }
}

enum Walk {
    /// Reached this node, through these cells.
    To(Cell, Vec<Cell>),
    /// Came round to the start, through these cells: a loop.
    Round(Vec<Cell>),
}

/// Where a wagon is in its run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Going {
    /// Standing with no route: never sent, arrived, or stopped where the track broke.
    Idle,
    /// Sent, and waiting for the line to clear.
    Waiting,
    /// Running along its route.
    Moving,
}

#[derive(Clone, Debug, PartialEq)]
struct Wagon {
    path: Vec<Cell>,
    /// Metres along `path` from its first cell's centre.
    along: f32,
    speed: f32,
    passes: bool,
    /// The furthest place on `path` it may run to: as far as its bookings go.
    clear_to: usize,
    going: Going,
}

impl Wagon {
    fn index(&self, cell: f32) -> usize {
        ((self.along / cell) + 1e-4).floor() as usize
    }
}

/// Wagons on a [`RailNetwork`] (a resource): where each is, where it is going, and the stretches
/// booked for them.
#[derive(Clone, Debug, PartialEq)]
pub struct RailTraffic {
    /// How far apart wagons keep, metres, centre to centre.
    pub gap: f32,
    wagons: BTreeMap<u32, Wagon>,
    /// Per stretch, the wagons booked on it and the way each runs.
    booked: BTreeMap<usize, Vec<(u32, bool)>>,
    /// Per node (a switch or a crossing), the wagons holding it and the way each goes through it:
    /// the cells before and after.
    held: BTreeMap<Cell, Vec<(u32, Through)>>,
    version: u64,
}

/// The way a wagon goes through a node: the cell it comes from and the one it goes on to.
type Through = (Option<Cell>, Option<Cell>);

impl RailTraffic {
    /// No wagons; those that come keep `gap` metres apart.
    pub fn new(gap: f32) -> Self {
        Self {
            gap,
            wagons: BTreeMap::new(),
            booked: BTreeMap::new(),
            held: BTreeMap::new(),
            version: 0,
        }
    }

    /// Puts wagon `id` on the track at `cell`, standing, running at `speed` metres a second once
    /// sent (it replaces one of that id). Nothing when `cell` has no track.
    pub fn add(&mut self, net: &RailNetwork, id: u32, cell: Cell, speed: f32) -> bool {
        if !net.has(cell) {
            return false;
        }
        self.remove(id);
        self.wagons.insert(
            id,
            Wagon {
                path: vec![cell],
                along: 0.0,
                speed,
                passes: false,
                clear_to: 0,
                going: Going::Idle,
            },
        );
        true
    }

    /// Takes wagon `id` off the track, and its bookings.
    pub fn remove(&mut self, id: u32) {
        self.wagons.remove(&id);
        self.unbook(id);
    }

    /// How fast wagon `id` runs, metres a second.
    pub fn set_speed(&mut self, id: u32, speed: f32) {
        if let Some(w) = self.wagons.get_mut(&id) {
            w.speed = speed;
        }
    }

    /// Whether wagon `id` may pass wagons running the other way (both must).
    pub fn set_passes(&mut self, id: u32, passes: bool) {
        if let Some(w) = self.wagons.get_mut(&id) {
            w.passes = passes;
        }
    }

    /// Sends wagon `id` to `to` along the track. A wagon running finishes the stretch it is on, to
    /// the node ahead, and goes on from there. Whether there is a way: when there is none it stops
    /// at that node.
    pub fn send(&mut self, net: &RailNetwork, id: u32, to: Cell) -> bool {
        let Some(w) = self.wagons.get(&id) else {
            return false;
        };
        let i = w.index(net.cell);
        let on_cell = (w.along - i as f32 * net.cell).abs() < 1e-3;
        // Where the new way starts: here when standing on a cell, else the next node ahead.
        let from = if on_cell {
            i
        } else {
            (i + 1..w.path.len())
                .find(|&j| net.is_node(w.path[j]))
                .unwrap_or(w.path.len() - 1)
        };
        let mut path: Vec<Cell> = w.path[..=from].to_vec();
        let found = net.route(path[from], to);
        if let Some(way) = &found {
            path.extend_from_slice(&way[1..]);
        }
        let along = w.along;
        self.unbook(id);
        // What it is running through stays its own: as far as `from`.
        let held: Vec<(usize, bool)> = (i..from).filter_map(|k| net.booking(&path, k)).collect();
        for (s, forward) in held {
            self.book(id, s, forward);
        }
        let w = self.wagons.get_mut(&id).expect("found above");
        w.path = path;
        w.along = along;
        w.clear_to = from;
        w.going = if w.path.len() > from + 1 {
            Going::Waiting
        } else if from > i {
            Going::Moving
        } else {
            Going::Idle
        };
        found.is_some()
    }

    /// Where wagon `id` is, on the ground.
    pub fn position(&self, net: &RailNetwork, id: u32) -> Option<Vec3> {
        self.wagons.get(&id).map(|w| point(net, w))
    }

    /// Which way wagon `id` faces: along its route where it is, unit length on the ground.
    pub fn heading(&self, net: &RailNetwork, id: u32) -> Option<Vec3> {
        self.wagons.get(&id).map(|w| heading(net, w))
    }

    /// Where wagon `id` is in its run.
    pub fn going(&self, id: u32) -> Option<Going> {
        self.wagons.get(&id).map(|w| w.going)
    }

    /// The cell wagon `id` is on or has last passed.
    pub fn cell(&self, net: &RailNetwork, id: u32) -> Option<Cell> {
        self.wagons
            .get(&id)
            .map(|w| w.path[w.index(net.cell).min(w.path.len() - 1)])
    }

    /// Every wagon's id, in order.
    pub fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.wagons.keys().copied()
    }

    /// Runs every wagon on by `dt` seconds, in id order: each books the line ahead if it can, then
    /// runs as far as its bookings, its speed and the wagons around it let it.
    pub fn step(&mut self, net: &RailNetwork, dt: f32) {
        if net.version() != self.version {
            self.reshaped(net);
        }
        let ids: Vec<u32> = self.wagons.keys().copied().collect();
        for id in ids {
            self.try_book(net, id);
            self.run(net, id, dt);
        }
    }

    /// The track changed: every wagon's route is cut where the track is gone, and the bookings are
    /// made again over the new stretches — first what each runs through, then the rest as it can.
    fn reshaped(&mut self, net: &RailNetwork) {
        self.version = net.version();
        self.booked.clear();
        self.held.clear();
        let ids: Vec<u32> = self.wagons.keys().copied().collect();
        for id in ids {
            let w = self.wagons.get_mut(&id).expect("listed above");
            let i = w.index(net.cell).min(w.path.len() - 1);
            if let Some(gone) = (i..w.path.len()).find(|&k| !net.has(w.path[k])) {
                w.path.truncate(gone.max(i + 1));
                if gone <= i {
                    // The track under it is gone: it stands where it is.
                    w.going = Going::Idle;
                }
            }
            let last = w.path.len() - 1;
            let along = w.along.min(last as f32 * net.cell);
            w.along = along;
            let next = (i + 1..=last)
                .find(|&j| net.is_node(w.path[j]))
                .unwrap_or(last);
            let on_cell = (along - i as f32 * net.cell).abs() < 1e-3;
            let to = if on_cell { i } else { next };
            w.clear_to = to;
            if w.going != Going::Idle {
                w.going = if last > to {
                    Going::Waiting
                } else if to > i {
                    Going::Moving
                } else {
                    Going::Idle
                };
            }
            let path = w.path.clone();
            for (s, forward) in (i..to).filter_map(|k| net.booking(&path, k)) {
                self.book(id, s, forward);
            }
        }
    }

    /// Books every stretch left on wagon `id`'s route beyond where it is cleared to, all or none.
    fn try_book(&mut self, net: &RailNetwork, id: u32) {
        let Some(w) = self.wagons.get(&id) else {
            return;
        };
        let last = w.path.len() - 1;
        if w.going == Going::Idle || w.clear_to >= last {
            return;
        }
        let wanted: Vec<(usize, bool)> = (w.clear_to..last)
            .filter_map(|k| net.booking(&w.path, k))
            .collect();
        let passes = w.passes;
        let against = wanted.iter().any(|&(s, forward)| {
            self.booked.get(&s).is_some_and(|on| {
                on.iter().any(|&(other, way)| {
                    other != id
                        && way != forward
                        && !(passes && self.wagons.get(&other).is_some_and(|o| o.passes))
                })
            })
        });
        if against {
            return;
        }
        for (s, forward) in wanted {
            self.book(id, s, forward);
        }
        let w = self.wagons.get_mut(&id).expect("found above");
        w.clear_to = last;
        w.going = Going::Moving;
    }

    /// Runs wagon `id` on, unless a wagon too near ahead holds it.
    fn run(&mut self, net: &RailNetwork, id: u32, dt: f32) {
        let Some(w) = self.wagons.get(&id) else {
            return;
        };
        if w.going != Going::Moving
            && !(w.going == Going::Waiting && w.clear_to > w.index(net.cell))
        {
            return;
        }
        let mut limit = w.clear_to as f32 * net.cell;
        let wanted = (w.along + w.speed * dt).min(limit);
        // The switches and crossings ahead within the gap: held, or waited for a gap short of.
        let (path, start) = (w.path.clone(), w.along);
        let mut holding: Vec<(Cell, Through)> = Vec::new();
        for (k, &c) in path.iter().enumerate() {
            let at = k as f32 * net.cell;
            if !net.is_node(c) || net.is_end(c) || at < start - self.gap || at > wanted + self.gap {
                continue;
            }
            let through = (k.checked_sub(1).map(|p| path[p]), path.get(k + 1).copied());
            let mine = self
                .held
                .get(&c)
                .is_some_and(|on| on.iter().any(|&(o, _)| o == id));
            // Through it the same way, or the very way back when both may pass: shared.
            let reverse = (through.1, through.0);
            let other_way = self.held.get(&c).is_some_and(|on| {
                on.iter().any(|&(o, way)| {
                    o != id
                        && way != through
                        && !(way == reverse
                            && w.passes
                            && self.wagons.get(&o).is_some_and(|o| o.passes))
                })
            });
            if !mine && other_way {
                limit = limit.min(at - self.gap);
                break;
            }
            holding.push((c, through));
        }
        for (c, through) in holding {
            let on = self.held.entry(c).or_default();
            if !on.iter().any(|&(o, _)| o == id) {
                on.push((id, through));
            }
        }
        let w = self.wagons.get(&id).expect("found above");
        let along = wanted.min(limit);
        if along <= w.along {
            return;
        }
        let mut next = w.clone();
        next.along = along;
        // Which way it faces where it is going to: round a corner, its new way.
        let (here, there, facing) = (point(net, w), point(net, &next), heading(net, &next));
        for (&other_id, other) in &self.wagons {
            // One standing at the end of the line, or where this one stops, is at the platform:
            // they stand there together.
            let stands = other.path[other.index(net.cell).min(other.path.len() - 1)];
            if other_id == id
                || (other.going != Going::Moving
                    && (net.is_end(stands) || Some(&stands) == w.path.last()))
            {
                continue;
            }
            let at = point(net, other);
            if there.distance(at) >= self.gap
                || (w.passes && other.passes && facing.dot(heading(net, other)) < -0.5)
            {
                continue;
            }
            let ahead = facing.dot(at - here) > 1e-4 || (here.distance(at) < 1e-3 && other_id < id);
            if !ahead {
                continue;
            }
            // Facing one another: head on, both stay; across (at a node) the second in order waits.
            let other_facing = heading(net, other);
            let mutual = other_facing.dot(here - at) > 1e-4;
            let head_on = facing.dot(other_facing) < -0.5;
            if !mutual || head_on || other_id < id {
                return;
            }
        }
        let w = self.wagons.get_mut(&id).expect("found above");
        w.along = along;
        let i = w.index(net.cell);
        let last = w.path.len() - 1;
        if i >= last && w.clear_to >= last {
            w.along = last as f32 * net.cell;
            w.going = Going::Idle;
            self.unbook(id);
            return;
        }
        // Nodes a gap behind, and stretches left behind, are free again.
        let path = w.path.clone();
        let behind = w.along - self.gap;
        let passed: BTreeSet<Cell> = path
            .iter()
            .enumerate()
            .filter(|&(k, c)| {
                k as f32 * net.cell < behind && !path[k..].iter().skip(1).any(|d| d == c)
            })
            .map(|(_, &c)| c)
            .collect();
        for (c, on) in self.held.iter_mut() {
            if passed.contains(c) {
                on.retain(|(other, _)| *other != id);
            }
        }
        self.held.retain(|_, on| !on.is_empty());
        let keep: BTreeSet<usize> = (i..last)
            .filter_map(|k| net.booking(&path, k))
            .map(|(s, _)| s)
            .collect();
        for (s, on) in self.booked.iter_mut() {
            if !keep.contains(s) {
                on.retain(|(other, _)| *other != id);
            }
        }
        self.booked.retain(|_, on| !on.is_empty());
    }

    fn book(&mut self, id: u32, stretch: usize, forward: bool) {
        let on = self.booked.entry(stretch).or_default();
        if !on.iter().any(|&(other, way)| other == id && way == forward) {
            on.push((id, forward));
        }
    }

    fn unbook(&mut self, id: u32) {
        for on in self.booked.values_mut() {
            on.retain(|(other, _)| *other != id);
        }
        self.booked.retain(|_, on| !on.is_empty());
        for on in self.held.values_mut() {
            on.retain(|(other, _)| *other != id);
        }
        self.held.retain(|_, on| !on.is_empty());
    }
}

fn point(net: &RailNetwork, w: &Wagon) -> Vec3 {
    let i = w.index(net.cell).min(w.path.len() - 1);
    let a = net.centre_of(w.path[i]);
    let Some(&next) = w.path.get(i + 1) else {
        return a;
    };
    let t = ((w.along - i as f32 * net.cell) / net.cell).clamp(0.0, 1.0);
    a.lerp(net.centre_of(next), t)
}

fn heading(net: &RailNetwork, w: &Wagon) -> Vec3 {
    let i = w.index(net.cell).min(w.path.len() - 1);
    let (a, b) = match (w.path.get(i + 1), i.checked_sub(1)) {
        (Some(&next), _) => (w.path[i], next),
        (None, Some(prev)) => (w.path[prev], w.path[i]),
        (None, None) => return Vec3::Z,
    };
    (net.centre_of(b) - net.centre_of(a)).normalize_or(Vec3::Z)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net() -> RailNetwork {
        RailNetwork::new(Vec2::ZERO, 2.0)
    }

    /// A straight line from (0, 0) to (n − 1, 0).
    fn line(n: i32) -> RailNetwork {
        let mut net = net();
        net.lay_all((0..n).map(|x| (x, 0)));
        net
    }

    fn run(
        traffic: &mut RailTraffic,
        net: &RailNetwork,
        seconds: f32,
        mut each: impl FnMut(&RailTraffic),
    ) {
        for _ in 0..(seconds * 20.0) as u32 {
            traffic.step(net, 0.05);
            each(traffic);
        }
    }

    #[test]
    fn the_track_falls_into_nodes_and_stretches() {
        // A line with a branch off its middle: three ends and a switch, three stretches.
        let mut net = line(9);
        net.lay_all((1..5).map(|z| (4, z)));
        assert!(
            net.is_node((0, 0))
                && net.is_node((8, 0))
                && net.is_node((4, 0))
                && net.is_node((4, 4))
        );
        assert_eq!(net.stretch_count(), 3);
        assert!(!net.is_node((2, 0)));
        // A loop alone gets a node of its own.
        let mut ring = self::net();
        ring.lay_all([(0, 0), (1, 0), (1, 1), (0, 1)]);
        assert_eq!(
            (
                ring.stretch_count(),
                ring.cells().filter(|&c| ring.is_node(c)).count()
            ),
            (1, 1)
        );
        // An L is one stretch.
        let mut l = line(4);
        l.lay_all([(3, 1), (3, 2)]);
        assert_eq!(l.stretch_count(), 1);
    }

    #[test]
    fn a_route_keeps_to_the_track() {
        let mut net = line(6);
        net.lay_all([(5, 1), (5, 2), (4, 2), (3, 2)]);
        let way = net.route((0, 0), (3, 2)).expect("joined");
        assert_eq!(way.len(), 6 + 4);
        assert!(way.iter().all(|&c| net.has(c)));
        assert!(way
            .windows(2)
            .all(|w| (w[0].0 - w[1].0).abs() + (w[0].1 - w[1].1).abs() == 1));
        net.lift((5, 1));
        assert_eq!(net.route((0, 0), (3, 2)), None, "the line is cut");
        assert_eq!(net.route((0, 0), (9, 9)), None, "no track there");
    }

    #[test]
    fn a_wagon_runs_to_the_end_of_the_line_at_its_speed() {
        let net = line(11);
        let mut traffic = RailTraffic::new(4.0);
        assert!(traffic.add(&net, 1, (0, 0), 4.0));
        assert!(!traffic.add(&net, 2, (0, 3), 4.0), "no track there");
        assert!(traffic.send(&net, 1, (10, 0)));
        run(&mut traffic, &net, 4.9, |_| {});
        assert_eq!(
            traffic.going(1),
            Some(Going::Moving),
            "20 m at 4 m/s takes 5 s"
        );
        run(&mut traffic, &net, 0.2, |_| {});
        assert_eq!(traffic.going(1), Some(Going::Idle));
        assert_eq!(traffic.position(&net, 1), Some(net.centre_of((10, 0))));
    }

    /// Two wagons sent the same way keep their distance and both arrive.
    #[test]
    fn wagons_following_keep_their_distance() {
        let net = line(21);
        let mut traffic = RailTraffic::new(4.0);
        traffic.add(&net, 1, (0, 0), 3.0);
        traffic.add(&net, 2, (0, 0), 6.0);
        traffic.send(&net, 1, (20, 0));
        traffic.send(&net, 2, (20, 0));
        let mut closest = f32::MAX;
        run(&mut traffic, &net, 20.0, |t| {
            if t.going(1) == Some(Going::Moving) && t.going(2) == Some(Going::Moving) {
                let (a, b) = (t.position(&net, 1).unwrap(), t.position(&net, 2).unwrap());
                // Once the first is a gap out from the platform they both left.
                if a.x > net.centre_of((0, 0)).x + 4.5 {
                    closest = closest.min(a.distance(b));
                }
            }
        });
        assert!(closest >= 3.9, "the faster one stays behind: {closest}");
        assert_eq!(
            (traffic.going(1), traffic.going(2)),
            (Some(Going::Idle), Some(Going::Idle))
        );
    }

    /// On a single line, the wagon sent second waits at its end until the other is through; wagons
    /// that may pass do not wait.
    #[test]
    fn on_a_single_line_one_waits_for_the_other_unless_they_may_pass() {
        let net = line(16);
        for passes in [false, true] {
            let mut traffic = RailTraffic::new(4.0);
            traffic.add(&net, 1, (0, 0), 5.0);
            traffic.add(&net, 2, (15, 0), 5.0);
            traffic.set_passes(1, passes);
            traffic.set_passes(2, passes);
            traffic.send(&net, 1, (15, 0));
            traffic.send(&net, 2, (0, 0));
            let (mut closest, mut both_out, mut done) = (f32::MAX, false, 0.0);
            let mut t = 0.0;
            run(&mut traffic, &net, 20.0, |tr| {
                t += 0.05;
                let (a, b) = (tr.position(&net, 1).unwrap(), tr.position(&net, 2).unwrap());
                let out = |p: Vec3| p.x > 1.5 && p.x < 29.5;
                if out(a) && out(b) {
                    both_out = true;
                    closest = closest.min(a.distance(b));
                }
                if done == 0.0
                    && tr.going(1) == Some(Going::Idle)
                    && tr.going(2) == Some(Going::Idle)
                {
                    done = t;
                }
            });
            assert!(done > 0.0, "both arrive");
            if passes {
                assert!(
                    both_out && done < 6.5,
                    "they pass on the line: done in {done} s"
                );
            } else {
                assert!(!both_out, "never on the line together");
                assert!(done > 11.0, "one after the other: {done} s");
            }
        }
    }

    /// Two lines crossing: wagons on both, through the crossing, never closer than the gap.
    #[test]
    fn wagons_cross_at_a_crossing_one_after_the_other() {
        let mut net = line(11);
        net.lay_all((-5..=5).map(|z| (5, z)));
        let mut traffic = RailTraffic::new(4.0);
        traffic.add(&net, 1, (0, 0), 5.0);
        traffic.add(&net, 2, (5, -5), 5.0);
        traffic.send(&net, 1, (10, 0));
        traffic.send(&net, 2, (5, 5));
        let mut closest = f32::MAX;
        run(&mut traffic, &net, 10.0, |t| {
            closest = closest.min(
                t.position(&net, 1)
                    .unwrap()
                    .distance(t.position(&net, 2).unwrap()),
            );
        });
        assert!(closest >= 3.0, "{closest}");
        assert_eq!(
            (traffic.going(1), traffic.going(2)),
            (Some(Going::Idle), Some(Going::Idle))
        );
    }

    /// The track cut ahead of a wagon: it stops at the last track before the gap; sent somewhere
    /// it cannot reach, it says so.
    #[test]
    fn a_wagon_stops_where_the_track_is_cut() {
        let mut net = line(16);
        let mut traffic = RailTraffic::new(4.0);
        traffic.add(&net, 1, (0, 0), 5.0);
        traffic.send(&net, 1, (15, 0));
        run(&mut traffic, &net, 1.0, |_| {});
        net.lift((10, 0));
        run(&mut traffic, &net, 10.0, |_| {});
        let at = traffic.position(&net, 1).unwrap();
        assert!(
            at.x <= net.centre_of((9, 0)).x + 1e-3 && at.x > 10.0,
            "short of the gap: {at}"
        );
        assert!(!traffic.send(&net, 1, (15, 0)), "no way over it");
    }

    /// Sent elsewhere halfway along a stretch, a wagon runs on to the next node and turns there.
    #[test]
    fn a_wagon_sent_elsewhere_turns_at_the_next_node() {
        let mut net = line(11);
        net.lay_all((1..=4).map(|z| (5, z)));
        let mut traffic = RailTraffic::new(4.0);
        traffic.add(&net, 1, (0, 0), 4.0);
        traffic.send(&net, 1, (10, 0));
        run(&mut traffic, &net, 1.1, |_| {});
        assert!(traffic.send(&net, 1, (5, 4)));
        let mut cells = BTreeSet::new();
        run(&mut traffic, &net, 6.0, |t| {
            cells.insert(t.cell(&net, 1).unwrap());
        });
        assert_eq!(traffic.position(&net, 1), Some(net.centre_of((5, 4))));
        assert!(!cells.contains(&(6, 0)), "it turned at the switch");
    }

    /// A platform partway along a line: a wagon standing there waiting to go one way, another coming
    /// to stop there from the other. The one coming comes in beside it, then the other goes.
    #[test]
    fn wagons_share_the_cell_they_stop_at() {
        let net = line(12);
        let mut traffic = RailTraffic::new(4.0);
        traffic.add(&net, 1, (2, 0), 5.0);
        traffic.add(&net, 2, (11, 0), 5.0);
        traffic.send(&net, 2, (2, 0));
        run(&mut traffic, &net, 0.5, |_| {});
        traffic.send(&net, 1, (11, 0));
        assert_eq!(
            traffic.going(1),
            Some(Going::Waiting),
            "the line is booked the other way"
        );
        run(&mut traffic, &net, 12.0, |_| {});
        assert_eq!(
            traffic.position(&net, 2),
            Some(net.centre_of((2, 0))),
            "in beside it"
        );
        assert_eq!(
            traffic.position(&net, 1),
            Some(net.centre_of((11, 0))),
            "then away"
        );
    }

    /// Wagons that may pass go through a switch both ways at once, branch to main line and back,
    /// and none stands waiting for ever.
    #[test]
    fn passing_wagons_go_through_a_switch_both_ways() {
        let mut net = line(21);
        net.lay_all((1..=10).map(|z| (10, z)));
        let mut traffic = RailTraffic::new(4.0);
        let ends = [
            ((0, 0), (10, 10)),
            ((10, 10), (0, 0)),
            ((20, 0), (10, 10)),
            ((10, 10), (20, 0)),
        ];
        for (id, &(from, to)) in ends.iter().enumerate() {
            traffic.add(&net, id as u32, from, 5.0);
            traffic.set_passes(id as u32, true);
            traffic.send(&net, id as u32, to);
        }
        run(&mut traffic, &net, 15.0, |_| {});
        for (id, &(_, to)) in ends.iter().enumerate() {
            assert_eq!(
                traffic.position(&net, id as u32),
                Some(net.centre_of(to)),
                "wagon {id} arrived"
            );
        }
    }

    #[test]
    fn the_same_sends_make_the_same_runs() {
        let play = || {
            let mut net = line(21);
            net.lay_all((-6..=6).map(|z| (10, z)));
            let mut traffic = RailTraffic::new(4.0);
            for id in 0..6u32 {
                let from = [(0, 0), (20, 0), (10, -6), (10, 6)][id as usize % 4];
                traffic.add(&net, id, from, 3.0 + id as f32 * 0.5);
            }
            for id in 0..6u32 {
                traffic.send(
                    &net,
                    id,
                    [(20, 0), (0, 0), (10, 6), (10, -6)][id as usize % 4],
                );
            }
            run(&mut traffic, &net, 30.0, |_| {});
            traffic
        };
        assert_eq!(play(), play());
    }
}
