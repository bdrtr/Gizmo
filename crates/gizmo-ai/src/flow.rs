//! Flow fields: one search for every agent going to the same place.
//!
//! Fifty agents sent to one spot were fifty A* searches, and fifty again at every replan. A
//! [`FlowField`] is one search the other way — from the goal outward, over every cell it can reach
//! — that leaves in each cell the time to the goal from there. An agent's route is then read off it
//! by stepping, cell by cell, to the neighbour nearer the goal: as long as the route, not the map.
//!
//! The times are the grid's own step costs: plain ground and roads
//! ([`NavGrid::set_speed_world`]) count as they do for A*, so a route read off a field is as quick
//! as A*'s (it may be another of the equally quick ones). The navigation system builds fields for
//! targets several agents ask for at once and keeps the latest few ([`FlowFields`]) until the grid
//! changes; one agent alone still searches with A*.

use std::collections::BinaryHeap;

use gizmo_math::Vec3;

use crate::pathfinding::{GridPos, Mover, NavGrid};

/// Times to one goal from every cell that reaches it: a layer of the grid.
#[derive(Clone, Debug)]
pub struct FlowField {
    goal: GridPos,
    width: i32,
    height: i32,
    /// Per cell (`x + z·width`): the time to the goal, in step-cost units; `u32::MAX` when it does
    /// not reach it.
    cost: Vec<u32>,
    /// The grid's revision it was built against: stale once the grid changes.
    revision: u64,
    /// Who it is for: what ground they cross, and the gates they walk through
    /// (`NavGrid::set_gate_world`).
    who: Mover,
}

/// The eight neighbours in the order every walk over them uses: straight first, then diagonal.
const NEIGHBOURS: [(i32, i32); 8] = [
    (1, 0),
    (-1, 0),
    (0, 1),
    (0, -1),
    (1, 1),
    (-1, -1),
    (-1, 1),
    (1, -1),
];

impl FlowField {
    /// The field to `goal` on `grid` — `None` when the goal's cell is blocked or off the grid.
    pub fn build(grid: &NavGrid, goal: Vec3) -> Option<Self> {
        Self::build_for(grid, goal, None)
    }

    /// [`build`](Self::build) for agents carrying `key`: through the gates it opens.
    pub fn build_for(grid: &NavGrid, goal: Vec3, key: Option<u32>) -> Option<Self> {
        Self::build_as(grid, goal, Mover::land(key))
    }

    /// [`build`](Self::build) for agents moving as `who`: for boats, a field over the water.
    pub fn build_as(grid: &NavGrid, goal: Vec3, who: Mover) -> Option<Self> {
        let goal = grid.world_to_grid(goal);
        if !grid.walkable_as(goal, who) {
            return None;
        }
        let (width, height) = (grid.width, grid.height);
        let mut field = Self {
            goal,
            width,
            height,
            cost: vec![u32::MAX; (width * height) as usize],
            revision: grid.revision(),
            who,
        };
        let index = |p: GridPos| (p.x + p.z * width) as usize;
        field.cost[index(goal)] = 0;
        // Dijkstra outward from the goal. The time *to* the goal from a cell `c` next to a settled
        // `n` is n's plus the step c → n (its cost is the ground stepped onto, n's).
        let mut open = BinaryHeap::new();
        open.push(Reverse(0, goal));
        while let Some(Reverse(cost, at)) = open.pop() {
            if cost > field.cost[index(at)] {
                continue;
            }
            for (dx, dz) in NEIGHBOURS {
                let from = GridPos::new(at.x + dx, at.y, at.z + dz);
                if !passable(grid, from, at, who) {
                    continue;
                }
                let through = cost + grid.step_cost(from, at);
                let i = index(from);
                if through < field.cost[i] {
                    field.cost[i] = through;
                    open.push(Reverse(through, from));
                }
            }
        }
        Some(field)
    }

    /// The goal's cell.
    pub fn goal(&self) -> GridPos {
        self.goal
    }

    /// Whether `grid` has changed since the field was built (it may lead into a new wall).
    pub fn is_stale(&self, grid: &NavGrid) -> bool {
        self.revision != grid.revision()
    }

    /// The time to the goal from `cell`, in step-cost units; `None` when it does not reach it.
    pub fn cost_at(&self, cell: GridPos) -> Option<u32> {
        if cell.x < 0
            || cell.z < 0
            || cell.x >= self.width
            || cell.z >= self.height
            || cell.y != self.goal.y
        {
            return None;
        }
        Some(self.cost[(cell.x + cell.z * self.width) as usize]).filter(|&c| c != u32::MAX)
    }

    /// The route from `from` to `end` (a point in the goal's cell) read off the field: the cells,
    /// downhill, as their centres, `end` last, straightened as [`NavGrid::find_smooth_path`]
    /// straightens. A start in a blocked cell starts from the open one nearest it, as A* does.
    /// `None` when `from` does not reach the goal.
    pub fn route(&self, grid: &NavGrid, from: Vec3, end: Vec3) -> Option<Vec<Vec3>> {
        self.descend(grid, from, end, |_| false)
    }

    /// The route from `from` to `target` for one of a group going to the field's goal: downhill
    /// until `target` — its own place, near the goal — is in clear sight, then straight to it.
    /// `None` when `from` does not reach the goal.
    pub fn route_to_sighted(&self, grid: &NavGrid, from: Vec3, target: Vec3) -> Option<Vec<Vec3>> {
        let clearance = grid.cell_size * 0.3;
        self.descend(grid, from, target, |point| {
            grid.line_is_clear_as(point, target, clearance, self.who)
        })
    }

    /// Steps downhill from `from` until the goal or a point `arrived` accepts — `from` itself, then
    /// each cell's centre — then ends at `end`. (The start is judged from where the agent stands,
    /// not its cell's centre: half a cell off, a line clear from the centre can cut a wall's corner,
    /// and an agent held at walls stood pressed against it.)
    fn descend(
        &self,
        grid: &NavGrid,
        from: Vec3,
        end: Vec3,
        arrived: impl Fn(Vec3) -> bool,
    ) -> Option<Vec<Vec3>> {
        let mut at = grid.world_to_grid(from);
        if !grid.walkable_as(at, self.who) {
            at = grid.nearest_walkable_as(at, NavGrid::START_SNAP_CELLS, self.who)?;
        }
        self.cost_at(at)?;
        let mut cells = Vec::new();
        // Downhill: each step to the neighbour the time drops to the most, ties in NEIGHBOURS'
        // order. A field's costs only fall toward the goal, so this ends there.
        let mut point = from;
        while at != self.goal && !arrived(point) {
            let here = self.cost_at(at)?;
            let next = NEIGHBOURS
                .iter()
                .map(|(dx, dz)| GridPos::new(at.x + dx, at.y, at.z + dz))
                .filter(|n| passable(grid, at, *n, self.who))
                .filter_map(|n| self.cost_at(n).map(|c| (n, c)))
                .filter(|&(_, c)| c < here)
                .min_by_key(|&(_, c)| c)?;
            at = next.0;
            point = grid.grid_to_world(at);
            cells.push(point);
        }
        match cells.last_mut() {
            // Reached the goal's cell: its centre becomes the point asked for.
            Some(last) if at == self.goal => *last = Vec3::new(end.x, last.y, end.z),
            // Stopped where the point asked for is in sight: on to it.
            Some(last) => {
                let y = last.y;
                cells.push(Vec3::new(end.x, y, end.z));
            }
            None if at == self.goal => return Some(Vec::new()),
            None => cells.push(Vec3::new(end.x, grid.grid_to_world(at).y, end.z)),
        }
        Some(grid.smooth_path_as(from, &cells, grid.cell_size * 0.3, self.who))
    }
}

/// Whether a step from `from` to `to` (neighbours) is allowed: both open, and a diagonal one not
/// cutting a blocked corner — the rule [`NavGrid::neighbors`] keeps.
fn passable(grid: &NavGrid, from: GridPos, to: GridPos, who: Mover) -> bool {
    if !grid.walkable_as(from, who) || !grid.walkable_as(to, who) {
        return false;
    }
    if from.x != to.x && from.z != to.z {
        return grid.walkable_as(GridPos::new(to.x, from.y, from.z), who)
            && grid.walkable_as(GridPos::new(from.x, from.y, to.z), who);
    }
    true
}

/// A min-heap entry: cost first, then the cell (a fixed order on ties, so the field is the same
/// every time).
#[derive(PartialEq, Eq)]
struct Reverse(u32, GridPos);

impl Ord for Reverse {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other
            .0
            .cmp(&self.0)
            .then_with(|| (other.1.x, other.1.y, other.1.z).cmp(&(self.1.x, self.1.y, self.1.z)))
    }
}

impl PartialOrd for Reverse {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// The latest flow fields (a resource the navigation system keeps): one per goal cell, at most
/// [`FlowFields::KEPT`], the oldest dropped first, all of them dropped when the grid changes.
#[derive(Default)]
pub struct FlowFields {
    fields: Vec<FlowField>,
    built: u64,
}

impl FlowFields {
    /// How many fields are kept.
    pub const KEPT: usize = 8;

    /// The field to `goal`'s cell, if one is kept and fresh.
    pub fn get(&self, grid: &NavGrid, goal: GridPos) -> Option<&FlowField> {
        self.get_for(grid, goal, None)
    }

    /// The field to `goal`'s cell for agents carrying `key`, if one is kept and fresh.
    pub fn get_for(&self, grid: &NavGrid, goal: GridPos, key: Option<u32>) -> Option<&FlowField> {
        self.get_as(grid, goal, Mover::land(key))
    }

    /// The field to `goal`'s cell for agents moving as `who`, if one is kept and fresh.
    pub fn get_as(&self, grid: &NavGrid, goal: GridPos, who: Mover) -> Option<&FlowField> {
        self.fields
            .iter()
            .find(|f| f.goal == goal && f.who == who && !f.is_stale(grid))
    }

    /// Keeps `field`, dropping stale fields, any older one to the same goal, and the oldest past
    /// [`KEPT`](Self::KEPT).
    pub fn keep(&mut self, grid: &NavGrid, field: FlowField) {
        self.fields
            .retain(|f| !f.is_stale(grid) && (f.goal, f.who) != (field.goal, field.who));
        if self.fields.len() >= Self::KEPT {
            self.fields.remove(0);
        }
        self.fields.push(field);
        self.built += 1;
    }

    /// How many fields are kept now.
    pub fn len(&self) -> usize {
        self.fields.len()
    }

    /// Whether none is.
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    /// How many fields have been built in all.
    pub fn built(&self) -> u64 {
        self.built
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cluttered() -> NavGrid {
        let mut g = NavGrid::new(1.0, 30, 30);
        // Walls with gaps, and a road.
        for z in 0..25 {
            g.add_obstacle_world(Vec3::new(10.5, 0.0, z as f32 + 0.5));
        }
        for z in 5..30 {
            g.add_obstacle_world(Vec3::new(20.5, 0.0, z as f32 + 0.5));
        }
        for x in 0..30 {
            g.set_speed_world(Vec3::new(x as f32 + 0.5, 0.0, 27.5), 2.0);
        }
        g
    }

    /// The time a field gives from a cell is the time of A*'s route from it: both are quickest.
    #[test]
    fn a_fields_time_is_the_quickest_routes() {
        let grid = cluttered();
        let goal = Vec3::new(28.5, 0.0, 2.5);
        let field = FlowField::build(&grid, goal).expect("open goal");
        for start in [
            Vec3::new(1.5, 0.0, 1.5),
            Vec3::new(5.5, 0.0, 20.5),
            Vec3::new(15.5, 0.0, 28.5),
        ] {
            let cells = grid.find_path(start, goal).expect("a route");
            let mut at = grid.world_to_grid(start);
            let mut time = 0;
            for c in &cells {
                let next = grid.world_to_grid(*c);
                time += grid.step_cost(at, next);
                at = next;
            }
            assert_eq!(
                field.cost_at(grid.world_to_grid(start)),
                Some(time),
                "from {start:?}"
            );
        }
    }

    /// A route read off a field reaches the goal, goes round the walls, and ends at the point asked.
    #[test]
    fn a_route_off_a_field_reaches_the_goal() {
        let grid = cluttered();
        let goal = Vec3::new(28.5, 0.0, 2.5);
        let field = FlowField::build(&grid, goal).unwrap();
        let route = field
            .route(&grid, Vec3::new(1.5, 0.0, 1.5), Vec3::new(28.7, 0.0, 2.3))
            .expect("reachable");
        let last = route.last().copied().unwrap();
        assert_eq!(
            (last.x, last.z),
            (28.7, 2.3),
            "ends at the point asked (at the layer's height, as A*'s does)"
        );
        let mut from = Vec3::new(1.5, 0.0, 1.5);
        for p in &route {
            for k in 0..=20 {
                let q = from.lerp(*p, k as f32 / 20.0);
                assert!(
                    grid.is_walkable(grid.world_to_grid(q)),
                    "through a wall at {q:?}"
                );
            }
            from = *p;
        }
    }

    #[test]
    fn a_blocked_goal_has_no_field_and_a_cut_off_cell_no_route() {
        let mut grid = NavGrid::new(1.0, 10, 10);
        grid.add_obstacle_world(Vec3::new(5.5, 0.0, 5.5));
        assert!(FlowField::build(&grid, Vec3::new(5.5, 0.0, 5.5)).is_none());
        // A cell walled in on every side.
        for (x, z) in [(0, 1), (1, 0), (1, 1)] {
            grid.add_obstacle_world(Vec3::new(x as f32 + 0.5, 0.0, z as f32 + 0.5));
        }
        let field = FlowField::build(&grid, Vec3::new(8.5, 0.0, 8.5)).unwrap();
        assert!(field
            .route(&grid, Vec3::new(0.5, 0.0, 0.5), Vec3::new(8.5, 0.0, 8.5))
            .is_none());
    }

    /// A wall across the grid with one gate: the gate's key holders go through it, everyone else
    /// has no way — by A* and by a flow field alike.
    #[test]
    fn a_gate_lets_through_only_its_key() {
        let mut grid = NavGrid::new(1.0, 20, 20);
        for z in 0..20 {
            if z == 10 {
                grid.set_gate_world(Vec3::new(10.5, 0.0, 10.5), Some(7));
            } else {
                grid.add_obstacle_world(Vec3::new(10.5, 0.0, z as f32 + 0.5));
            }
        }
        let (from, to) = (Vec3::new(2.5, 0.0, 10.5), Vec3::new(18.5, 0.0, 10.5));
        assert!(
            grid.find_path_for(from, to, Some(7)).is_some(),
            "through the gate"
        );
        assert!(
            grid.find_path_for(from, to, Some(3)).is_none(),
            "another key: no way"
        );
        assert!(grid.find_path(from, to).is_none(), "no key: no way");
        let field = FlowField::build_for(&grid, to, Some(7)).unwrap();
        assert!(field.route(&grid, from, to).is_some());
        let closed = FlowField::build(&grid, to).unwrap();
        assert!(closed.route(&grid, from, to).is_none());
        let mut kept = FlowFields::default();
        kept.keep(&grid, field);
        kept.keep(&grid, closed);
        let goal = grid.world_to_grid(to);
        assert!(
            kept.get_for(&grid, goal, Some(7)).is_some() && kept.get(&grid, goal).is_some(),
            "one field per key"
        );
    }

    #[test]
    fn a_field_goes_stale_when_the_grid_changes() {
        let mut grid = NavGrid::new(1.0, 10, 10);
        let field = FlowField::build(&grid, Vec3::new(8.5, 0.0, 8.5)).unwrap();
        let mut kept = FlowFields::default();
        kept.keep(&grid, field);
        assert!(kept
            .get(&grid, grid.world_to_grid(Vec3::new(8.5, 0.0, 8.5)))
            .is_some());
        grid.add_obstacle_world(Vec3::new(3.5, 0.0, 3.5));
        assert!(
            kept.get(&grid, grid.world_to_grid(Vec3::new(8.5, 0.0, 8.5)))
                .is_none(),
            "a wall went up"
        );
    }
}
