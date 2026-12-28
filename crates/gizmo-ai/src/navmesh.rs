//! A navigation mesh: walkable surfaces in three dimensions — floors over floors, slopes, stairs —
//! and paths across them, straightened with a funnel.
//!
//! [`NavGrid`](crate::NavGrid) is flat: one plane of cells, an obstacle in a cell blocks it at every
//! height. A level where a bridge crosses over a walkway, or where a ramp climbs to a platform,
//! needs to know which surface an agent is on. This module builds that from triangles:
//!
//! 1. **Voxelise.** Every triangle is rasterised into columns of `cell_size` metres, each a list of
//!    solid spans in steps of `cell_height`. A span's top is walkable when the triangle that made it
//!    is no steeper than `max_slope`.
//! 2. **Walkable cells.** A walkable span top with at least `agent_height` of free space above it is a
//!    cell. A column can hold several: the ground under a bridge, and the bridge.
//! 3. **Links.** A cell links to a cell in each of the four neighbouring columns whose floor is
//!    within `max_climb` of its own and whose free space overlaps by `agent_height`. A stair step
//!    links, a wall top does not.
//! 4. **Erosion.** Cells closer than `agent_radius` to an edge of the walkable area are dropped, so a
//!    path along the edge keeps the agent's body off the wall (a 2–3 chamfer distance).
//! 5. **Polygons.** Cells are merged into rectangles in which every neighbour pair is linked — convex
//!    in the ground plane, so a straight line across one stays on walkable, connected cells. Where
//!    two rectangles' cells link across a shared side, that stretch of side is a portal.
//! 6. **Paths.** A* over the rectangles (through portal midpoints), then the funnel ("simple stupid
//!    funnel", Mononen) pulls the path tight around corners. Waypoints carry the floor's height.
//!
//! This is Recast's pipeline in its essentials, with rectangles in place of Recast's region
//! partitioning and contour simplification: more polygons, the same paths.
//!
//! ```
//! use gizmo_ai::navmesh::{NavMesh, NavMeshSettings};
//! use gizmo_math::Vec3;
//!
//! // A 10 m square floor at y = 0.
//! let (a, b, c, d) = (
//!     Vec3::new(-5.0, 0.0, -5.0),
//!     Vec3::new(5.0, 0.0, -5.0),
//!     Vec3::new(5.0, 0.0, 5.0),
//!     Vec3::new(-5.0, 0.0, 5.0),
//! );
//! let mesh = NavMesh::build(&[[a, b, c], [a, c, d]], &NavMeshSettings::default()).unwrap();
//! let path = mesh.find_path(Vec3::new(-3.0, 0.0, -3.0), Vec3::new(3.0, 0.0, 3.0)).unwrap();
//! assert_eq!(path.len(), 2); // nothing in the way: a straight line
//! ```

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use gizmo_math::{Quat, Vec3};
use gizmo_physics_core::ColliderShape;

/// A triangle in world space.
pub type Triangle = [Vec3; 3];

/// How a [`NavMesh`] is built: the voxel size and the agent it is built for.
#[derive(Clone, Debug, PartialEq)]
pub struct NavMeshSettings {
    /// Side of a voxel column in X and Z, metres. Smaller follows walls more closely and costs more:
    /// cells grow with the square of `1 / cell_size`.
    pub cell_size: f32,
    /// Height of a voxel, metres. Heights of floors are kept exactly; this only sets how finely free
    /// space and steps are measured.
    pub cell_height: f32,
    /// The agent's radius, metres: walkable area this close to an edge is dropped.
    pub agent_radius: f32,
    /// The agent's height, metres: a floor needs this much free space above it.
    pub agent_height: f32,
    /// The tallest step, metres, between neighbouring cells an agent walks up or down.
    pub max_climb: f32,
    /// The steepest walkable surface, radians from horizontal.
    pub max_slope: f32,
    /// The box to build in, `(min, max)`. `None` takes the triangles' own bounds. An infinite plane
    /// ([`NavMesh::from_physics`]) is cut to this box, or to the rest of the geometry's.
    pub bounds: Option<(Vec3, Vec3)>,
}

impl Default for NavMeshSettings {
    /// A human-sized agent: 0.35 m radius, 1.8 m tall, 0.35 m steps, 45° slopes; 0.2 m cells.
    fn default() -> Self {
        Self {
            cell_size: 0.2,
            cell_height: 0.05,
            agent_radius: 0.35,
            agent_height: 1.8,
            max_climb: 0.35,
            max_slope: 45f32.to_radians(),
            bounds: None,
        }
    }
}

/// Why a [`NavMesh`] was not built.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum NavMeshError {
    /// A setting is zero, negative or not a number. Names the field.
    InvalidSetting(&'static str),
    /// The area would need more columns than [`NavMesh::MAX_COLUMNS`]: a larger `cell_size`, or
    /// `bounds` round the part that is walked.
    TooLarge {
        /// Columns the build would have needed.
        columns: usize,
    },
}

impl std::fmt::Display for NavMeshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidSetting(field) => write!(f, "navmesh setting `{field}` must be positive"),
            Self::TooLarge { columns } => write!(
                f,
                "navmesh would need {columns} columns (limit {}): raise `cell_size` or narrow `bounds`",
                NavMesh::MAX_COLUMNS
            ),
        }
    }
}

impl std::error::Error for NavMeshError {}

/// Directions between columns, in this order: +X, +Z, −X, −Z.
const DIRS: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
const PX: usize = 0;
const PZ: usize = 1;
const NX: usize = 2;
const NZ: usize = 3;
/// No link / no polygon.
const NONE: u32 = u32::MAX;
/// Longest side of a polygon, in cells. Rectangles are capped so A*'s portal-midpoint distances stay
/// close to the real ones; the funnel straightens the path whatever the polygons' size.
const MAX_SIDE: usize = 24;

/// One walkable cell: a floor in a column.
#[derive(Clone, Copy, Debug)]
struct Cell {
    x: u32,
    z: u32,
    /// Floor height, metres (the top of the triangle that made it, not rounded to `cell_height`).
    y: f32,
    /// Height of what is above, metres (`f32::INFINITY` when nothing).
    ceiling: f32,
    links: [u32; 4],
}

/// A stretch of a polygon's side through which it reaches another polygon.
#[derive(Clone, Copy, Debug)]
struct Portal {
    to: u32,
    a: Vec3,
    b: Vec3,
    /// Outward direction of the side, in the ground plane.
    out: Vec3,
}

/// A rectangle of cells, `w` by `h`, row-major from its −X, −Z corner.
#[derive(Clone, Debug)]
struct Poly {
    x0: u32,
    z0: u32,
    w: u32,
    h: u32,
    cells: Vec<u32>,
    portals: Vec<Portal>,
}

/// A navigation mesh. See the [module docs](self) for how it is built and what it can answer.
#[derive(Clone, Debug)]
pub struct NavMesh {
    settings: NavMeshSettings,
    origin: Vec3,
    width: u32,
    depth: u32,
    /// Per column, `(first cell, count)`; cells of a column are sorted by height.
    columns: Vec<(u32, u32)>,
    cells: Vec<Cell>,
    poly_of: Vec<u32>,
    polys: Vec<Poly>,
    /// Ways across that are not walked ([`NavMesh::add_link`]).
    links: Vec<NavLink>,
    /// Which door each cell is in ([`NavMesh::add_door`]); empty with no doors.
    door_of: Vec<u32>,
    /// Whether each door is closed.
    closed: Vec<bool>,
    /// A door moved since [`NavMesh::take_change`].
    changed: bool,
    /// The routes agents asked for and did not get.
    pub(crate) failures: crate::pathfinding::RouteFailures,
}

/// A way between two points of the mesh that is **not walked**: a lift, a ladder, a jump down, a
/// door that opens. The mesh knows walkable ground and nothing else, so two floors joined only by
/// a lift were two meshes to it and no path crossed; a link tells it the crossing is there and
/// what it costs, and [`NavMesh::find_route`] plans through it. How an agent gets across — stands
/// on the lift until it arrives, plays a climb — is the game's: the route says which leg is a link.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavLink {
    /// Where it is entered: a point on (or within a step of) the mesh.
    pub from: Vec3,
    /// Where it lets out.
    pub to: Vec3,
    /// What crossing costs, in metres of walking: the wait and the ride, as a distance the planner
    /// weighs against going round. [`NavLink::new`] takes the straight distance.
    pub cost: f32,
    /// Whether it can be taken from `to` back to `from`.
    pub both_ways: bool,
}

impl NavLink {
    /// A one-way link from `from` to `to`, costing the distance between them.
    #[must_use]
    pub fn new(from: Vec3, to: Vec3) -> Self {
        Self {
            from,
            to,
            cost: (to - from).length(),
            both_ways: false,
        }
    }

    /// Usable in both directions.
    #[must_use]
    pub fn both_ways(mut self) -> Self {
        self.both_ways = true;
        self
    }

    /// With this cost, in metres of walking (never less than zero).
    #[must_use]
    pub fn with_cost(mut self, cost: f32) -> Self {
        self.cost = cost.max(0.0);
        self
    }
}

/// A link on a [`NavRoute`]: which one, and where on the route it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RouteLink {
    /// Index into [`NavRoute::points`] of the point the link is entered at; the next point is where
    /// it lets out.
    pub at: usize,
    /// Which link, as [`NavMesh::add_link`] numbered it.
    pub link: usize,
    /// Taken from its `to` to its `from`.
    pub reversed: bool,
}

/// A route across the mesh and its links ([`NavMesh::find_route`]).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct NavRoute {
    /// The waypoints, start to end. Between two neighbours the agent walks a straight line —
    /// except across a link.
    pub points: Vec<Vec3>,
    /// The legs that are links, in route order.
    pub links: Vec<RouteLink>,
}

impl NavRoute {
    /// The link that lets out at point `index` (the leg `index − 1 → index` is not walked), if any.
    #[must_use]
    pub fn link_into(&self, index: usize) -> Option<RouteLink> {
        self.links.iter().copied().find(|l| l.at + 1 == index)
    }
}

impl NavMesh {
    /// Most columns a build will make (16 M: a 800 m square at 0.2 m cells).
    pub const MAX_COLUMNS: usize = 1 << 24;

    /// Builds a navmesh over `triangles`. Winding does not matter: a triangle is walkable when it is
    /// flat enough, facing up or down.
    pub fn build(triangles: &[Triangle], settings: &NavMeshSettings) -> Result<Self, NavMeshError> {
        validate(settings)?;
        let bounds = match settings.bounds {
            Some(b) => Some(b),
            None => bounds_of(triangles),
        };
        let Some((min, max)) = bounds else {
            return Ok(Self::empty(settings.clone()));
        };
        let cs = settings.cell_size;
        let width = (((max.x - min.x) / cs).ceil() as usize).max(1);
        let depth = (((max.z - min.z) / cs).ceil() as usize).max(1);
        let columns = width.saturating_mul(depth);
        if columns > Self::MAX_COLUMNS {
            return Err(NavMeshError::TooLarge { columns });
        }
        let mut field = Heightfield {
            origin: min,
            width,
            depth,
            cs,
            ch: settings.cell_height,
            spans: vec![Vec::new(); columns],
        };
        let walkable_ny = settings.max_slope.cos();
        let merge = (settings.max_climb / settings.cell_height).floor() as i32;
        for tri in triangles {
            let n = (tri[1] - tri[0]).cross(tri[2] - tri[0]);
            let len = n.length();
            if len.is_nan() || len <= 1e-12 {
                continue;
            }
            let walkable = (n.y / len).abs() >= walkable_ny - 1e-6;
            field.rasterise(tri, walkable, merge);
        }
        let mut mesh = Self {
            settings: settings.clone(),
            origin: min,
            width: width as u32,
            depth: depth as u32,
            columns: Vec::new(),
            cells: Vec::new(),
            poly_of: Vec::new(),
            polys: Vec::new(),
            links: Vec::new(),
            door_of: Vec::new(),
            closed: Vec::new(),
            changed: true,
            failures: Default::default(),
        };
        mesh.collect_cells(&field);
        mesh.link_cells();
        mesh.erode();
        mesh.build_polys();
        Ok(mesh)
    }

    /// Builds a navmesh over the static bodies of a physics world: every collider that is neither
    /// on a moving body nor a trigger. See [`static_triangles`] for how each shape is read.
    pub fn from_physics(
        physics: &gizmo_physics_rigid::world::PhysicsWorld,
        settings: &NavMeshSettings,
    ) -> Result<Self, NavMeshError> {
        let triangles = static_triangles(physics, settings.bounds);
        Self::build(&triangles, settings)
    }

    fn empty(settings: NavMeshSettings) -> Self {
        Self {
            settings,
            origin: Vec3::ZERO,
            width: 0,
            depth: 0,
            columns: Vec::new(),
            cells: Vec::new(),
            poly_of: Vec::new(),
            polys: Vec::new(),
            links: Vec::new(),
            door_of: Vec::new(),
            closed: Vec::new(),
            changed: true,
            failures: Default::default(),
        }
    }

    /// The settings it was built with.
    pub fn settings(&self) -> &NavMeshSettings {
        &self.settings
    }

    /// Walkable cells after erosion.
    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    /// Polygons (rectangles of cells).
    pub fn polygon_count(&self) -> usize {
        self.polys.len()
    }

    /// Each polygon's outline, corners at its floor heights — to draw the mesh.
    pub fn polygon_outlines(&self) -> Vec<[Vec3; 4]> {
        let cs = self.settings.cell_size;
        self.polys
            .iter()
            .map(|p| {
                let corner = |i: u32, j: u32, x: f32, z: f32| {
                    let c = &self.cells[p.cells[(j * p.w + i) as usize] as usize];
                    Vec3::new(self.origin.x + x * cs, c.y, self.origin.z + z * cs)
                };
                let (x0, z0) = (p.x0 as f32, p.z0 as f32);
                let (x1, z1) = ((p.x0 + p.w) as f32, (p.z0 + p.h) as f32);
                [
                    corner(0, 0, x0, z0),
                    corner(p.w - 1, 0, x1, z0),
                    corner(p.w - 1, p.h - 1, x1, z1),
                    corner(0, p.h - 1, x0, z1),
                ]
            })
            .collect()
    }

    /// The walkable point nearest to `point`, within `search` metres in the ground plane, on the
    /// floor closest in height. `None` when there is none.
    pub fn nearest_point(&self, point: Vec3, search: f32) -> Option<Vec3> {
        self.locate(point, search).map(|(_, p)| p)
    }

    /// The height of the floor under `point`, the one it stands on or a step from; `None` where the
    /// mesh has none there — off its edge, or in the strip an agent's radius wide along a wall.
    #[must_use]
    pub fn floor_under(&self, point: Vec3) -> Option<f32> {
        let cell = self.cell_in_column(self.column_of(point)?, point.y)?;
        let y = self.cells[cell as usize].y;
        ((y - point.y).abs() <= self.settings.agent_height).then_some(y)
    }

    /// Whether `point` stands on the mesh: a cell under it within `max_climb` of its height.
    pub fn is_walkable(&self, point: Vec3) -> bool {
        self.column_of(point)
            .and_then(|col| self.cell_in_column(col, point.y))
            .is_some_and(|c| (self.cells[c as usize].y - point.y).abs() <= self.settings.max_climb)
    }

    /// Declares a doorway: the box from `min` to `max` the closed door fills. Returns its number, for
    /// [`set_door_open`](Self::set_door_open); it starts open.
    ///
    /// The mesh is built with the doorway empty — a door is a moving body, which
    /// [`from_physics`](Self::from_physics) leaves out — and a door it knows of can then shut and
    /// open at no cost, where building the mesh again for it takes as long as the level is large.
    /// Declaring one cuts the mesh anew along it: do it when the level loads. Where two doors
    /// overlap, the ground is the first's.
    pub fn add_door(&mut self, min: Vec3, max: Vec3) -> usize {
        let id = self.closed.len();
        self.closed.push(false);
        if self.cells.is_empty() {
            return id;
        }
        self.door_of.resize(self.cells.len(), NONE);
        // Half a cell wider on each side: a door thinner than a cell still cuts through a row of them.
        let half = self.settings.cell_size * 0.5 + 1e-4;
        for i in 0..self.cells.len() {
            let at = self.cell_centre(i as u32);
            if at.x >= min.x - half
                && at.x <= max.x + half
                && at.z >= min.z - half
                && at.z <= max.z + half
                && at.y >= min.y - self.settings.max_climb
                && at.y <= max.y
                && self.door_of[i] == NONE
            {
                self.door_of[i] = id as u32;
            }
        }
        self.polys.clear();
        self.build_polys();
        self.changed = true;
        id
    }

    /// Opens or shuts the door `door` ([`add_door`](Self::add_door)): no path leads through a shut
    /// one. Agents walking ([`ai_navigation_system`](crate::ai_navigation_system)) look for another
    /// way in the same frame. A number no door has does nothing.
    pub fn set_door_open(&mut self, door: usize, open: bool) {
        if let Some(closed) = self.closed.get_mut(door) {
            self.changed |= *closed == open;
            *closed = !open;
        }
    }

    /// Whether the door `door` is open; `true` for a number no door has.
    #[must_use]
    pub fn is_door_open(&self, door: usize) -> bool {
        !self.closed.get(door).copied().unwrap_or(false)
    }

    /// Whether a door moved since this was last asked, or the mesh is new.
    pub(crate) fn take_change(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Whether cell `c` is in a shut doorway.
    fn is_shut(&self, c: u32) -> bool {
        self.door_of
            .get(c as usize)
            .is_some_and(|&d| d != NONE && self.closed[d as usize])
    }

    /// Whether polygon `p` is in a shut doorway: a polygon lies wholly in one door or in none.
    fn is_poly_shut(&self, p: u32) -> bool {
        self.is_shut(self.polys[p as usize].cells[0])
    }

    /// Adds a way across that is not walked (see [`NavLink`]) and returns its number. Links are kept
    /// beside the mesh, not built into it: adding or removing one costs nothing.
    pub fn add_link(&mut self, link: NavLink) -> usize {
        self.links.push(link);
        self.links.len() - 1
    }

    /// The links, in the order they were added.
    #[must_use]
    pub fn links(&self) -> &[NavLink] {
        &self.links
    }

    /// Removes every link.
    pub fn clear_links(&mut self) {
        self.links.clear();
    }

    /// The cheapest route from `from` to `to` **walking and taking links**: each walked stretch is a
    /// [`find_path`](Self::find_path), each link costs its [`NavLink::cost`], and the route says
    /// which legs are links ([`NavRoute::links`]). With no links it is `find_path`'s path. `None`
    /// when no combination connects the two.
    ///
    /// An agent that is *on* a link — riding the lift, off the mesh — has no route from where it
    /// stands (`None`): it keeps the one it boarded with until it steps off.
    ///
    /// The plan is a shortest path over the start, the end and the links' ends, with a walking
    /// search between each pair it tries: fine for the handful of lifts and ladders a level has,
    /// not for hundreds.
    pub fn find_route(&self, from: Vec3, to: Vec3) -> Option<NavRoute> {
        if self.links.is_empty() {
            return self.find_path(from, to).map(|points| NavRoute {
                points,
                links: Vec::new(),
            });
        }
        // Nodes: 0 the start, 1 the end, then each link's `from` and `to`.
        let place = |n: usize| match n {
            0 => from,
            1 => to,
            n if n.is_multiple_of(2) => self.links[(n - 2) / 2].from,
            n => self.links[(n - 2) / 2].to,
        };
        let count = 2 + self.links.len() * 2;
        let mut walked: std::collections::HashMap<(usize, usize), Option<(f32, Vec<Vec3>)>> =
            std::collections::HashMap::new();
        let mut walk = |a: usize, b: usize| -> Option<(f32, Vec<Vec3>)> {
            walked
                .entry((a, b))
                .or_insert_with(|| {
                    let path = self.find_path(place(a), place(b))?;
                    let length = path.windows(2).map(|w| (w[1] - w[0]).length()).sum();
                    Some((length, path))
                })
                .clone()
        };
        // The link leg out of node `n`, if it is an end a link can be entered at.
        let ride = |n: usize| -> Option<(usize, f32)> {
            if n < 2 {
                return None;
            }
            let link = &self.links[(n - 2) / 2];
            if n.is_multiple_of(2) {
                Some((n + 1, link.cost))
            } else {
                link.both_ways.then_some((n - 1, link.cost))
            }
        };
        let mut best = vec![f32::INFINITY; count];
        // How each node was reached: from which node, and whether by a link.
        let mut came: Vec<Option<(usize, bool)>> = vec![None; count];
        let mut done = vec![false; count];
        best[0] = 0.0;
        loop {
            let u = (0..count)
                .filter(|&n| !done[n] && best[n].is_finite())
                .min_by(|&a, &b| best[a].total_cmp(&best[b]))?;
            if u == 1 {
                break;
            }
            done[u] = true;
            if let Some((v, cost)) = ride(u) {
                if best[u] + cost < best[v] {
                    best[v] = best[u] + cost;
                    came[v] = Some((u, true));
                }
            }
            for v in 1..count {
                if v == u || done[v] {
                    continue;
                }
                // Walking is never shorter than the straight line: no search when that is no better.
                if best[u] + (place(v) - place(u)).length() >= best[v] {
                    continue;
                }
                if let Some((length, _)) = walk(u, v) {
                    if best[u] + length < best[v] {
                        best[v] = best[u] + length;
                        came[v] = Some((u, false));
                    }
                }
            }
        }
        // Back from the end, then forward.
        let mut legs = Vec::new();
        let mut at = 1;
        while let Some((before, by_link)) = came[at] {
            legs.push((before, at, by_link));
            at = before;
        }
        legs.reverse();
        let mut route = NavRoute::default();
        for (a, b, by_link) in legs {
            if by_link {
                if route.points.is_empty() {
                    route.points.push(place(a));
                }
                route.links.push(RouteLink {
                    at: route.points.len() - 1,
                    link: (a - 2) / 2,
                    reversed: a % 2 == 1,
                });
                route.points.push(place(b));
            } else {
                let (_, path) = walk(a, b)?;
                let skip = usize::from(!route.points.is_empty());
                route.points.extend(path.into_iter().skip(skip));
            }
        }
        Some(route)
    }

    /// A path from `from` to `to` **on foot** (links are [`find_route`](Self::find_route)'s), both
    /// first moved to the nearest walkable point (within twice the
    /// agent's radius plus a cell). Waypoints run from the start to the end, each at the height of
    /// the floor it is on; a straight line between two neighbouring waypoints stays on walkable
    /// ground. `None` when either end is off the mesh or the two are not connected.
    pub fn find_path(&self, from: Vec3, to: Vec3) -> Option<Vec<Vec3>> {
        let snap = self.settings.agent_radius * 2.0 + self.settings.cell_size * 2.0;
        let (start_poly, start) = self.locate(from, snap)?;
        let (end_poly, end) = self.locate(to, snap)?;
        if start_poly == end_poly {
            return Some(vec![start, end]);
        }
        let route = self.search(start_poly, start, end_poly, end)?;
        Some(self.shortcut(self.funnel(start, end, &route)))
    }

    // ── building ───────────────────────────────────────────────────────────────────────────────

    fn collect_cells(&mut self, field: &Heightfield) {
        let min_clear = self.settings.agent_height - 1e-4;
        self.columns = Vec::with_capacity(field.spans.len());
        for spans in &field.spans {
            let start = self.cells.len() as u32;
            let mut sorted = spans.clone();
            sorted.sort_by_key(|s| s.min);
            for (i, s) in sorted.iter().enumerate() {
                if !s.walkable {
                    continue;
                }
                let ceiling = sorted
                    .get(i + 1)
                    .map_or(f32::INFINITY, |n| field.origin.y + n.min as f32 * field.ch);
                if ceiling - s.top < min_clear {
                    continue;
                }
                let index = self.columns.len();
                self.cells.push(Cell {
                    x: (index % field.width) as u32,
                    z: (index / field.width) as u32,
                    y: s.top,
                    ceiling,
                    links: [NONE; 4],
                });
            }
            self.columns.push((start, self.cells.len() as u32 - start));
        }
    }

    fn link_cells(&mut self) {
        let climb = self.settings.max_climb + 1e-4;
        let height = self.settings.agent_height - 1e-4;
        for i in 0..self.cells.len() {
            let c = self.cells[i];
            for (d, (dx, dz)) in DIRS.iter().enumerate() {
                let (nx, nz) = (c.x as i32 + dx, c.z as i32 + dz);
                if nx < 0 || nz < 0 || nx >= self.width as i32 || nz >= self.depth as i32 {
                    continue;
                }
                let (start, count) = self.columns[(nz as u32 * self.width + nx as u32) as usize];
                let mut best = (NONE, f32::MAX);
                for j in start..start + count {
                    let n = &self.cells[j as usize];
                    let dy = (n.y - c.y).abs();
                    let gap = c.ceiling.min(n.ceiling) - c.y.max(n.y);
                    if dy <= climb && gap >= height && dy < best.1 {
                        best = (j, dy);
                    }
                }
                self.cells[i].links[d] = best.0;
            }
        }
    }

    /// Drops the cells within `agent_radius` of an edge (a cell missing any of its four links).
    fn erode(&mut self) {
        let r = self.settings.agent_radius;
        if r <= 0.0 || self.cells.is_empty() {
            return;
        }
        // Chamfer distance: 2 per straight step, 3 per diagonal.
        let mut dist = vec![u32::MAX; self.cells.len()];
        let mut heap = BinaryHeap::new();
        for (i, c) in self.cells.iter().enumerate() {
            if c.links.contains(&NONE) {
                dist[i] = 0;
                heap.push(std::cmp::Reverse((0u32, i as u32)));
            }
        }
        while let Some(std::cmp::Reverse((d, i))) = heap.pop() {
            if d > dist[i as usize] {
                continue;
            }
            let links = self.cells[i as usize].links;
            for k in 0..4 {
                let n = links[k];
                if n == NONE {
                    continue;
                }
                let mut relax = |to: u32, cost: u32| {
                    if d + cost < dist[to as usize] {
                        dist[to as usize] = d + cost;
                        heap.push(std::cmp::Reverse((d + cost, to)));
                    }
                };
                relax(n, 2);
                let diagonal = self.cells[n as usize].links[(k + 1) % 4];
                if diagonal != NONE {
                    relax(diagonal, 3);
                }
            }
        }
        // An edge cell touches what is not walkable; a cell `d/2` cells in from it has its nearest
        // side `d/2` cells from that. Kept: cells wholly `agent_radius` clear (Recast's rule), so a
        // path along cell sides keeps the radius too.
        let cs = self.settings.cell_size;
        let keep: Vec<bool> = dist
            .iter()
            .map(|&d| d as f32 * 0.5 * cs >= r - 1e-4)
            .collect();
        let mut remap = vec![NONE; self.cells.len()];
        let mut cells = Vec::with_capacity(self.cells.len());
        let mut columns = Vec::with_capacity(self.columns.len());
        for &(start, count) in &self.columns {
            let first = cells.len() as u32;
            for i in start..start + count {
                if keep[i as usize] {
                    remap[i as usize] = cells.len() as u32;
                    cells.push(self.cells[i as usize]);
                }
            }
            columns.push((first, cells.len() as u32 - first));
        }
        for c in &mut cells {
            for l in &mut c.links {
                if *l != NONE {
                    *l = remap[*l as usize];
                }
            }
        }
        self.cells = cells;
        self.columns = columns;
    }

    fn build_polys(&mut self) {
        let n = self.cells.len();
        self.poly_of = vec![NONE; n];
        for start in 0..n as u32 {
            if self.poly_of[start as usize] != NONE {
                continue;
            }
            let door = |c: u32| self.door_of.get(c as usize).copied().unwrap_or(NONE);
            let free = |poly_of: &[u32], c: u32| {
                c != NONE && poly_of[c as usize] == NONE && door(c) == door(start)
            };
            let mut row = vec![start];
            while row.len() < MAX_SIDE {
                let next = self.cells[*row.last().unwrap() as usize].links[PX];
                if !free(&self.poly_of, next) {
                    break;
                }
                row.push(next);
            }
            let mut rows = vec![row];
            'grow: while rows.len() < MAX_SIDE {
                let prev = rows.last().unwrap();
                let mut next: Vec<u32> = Vec::with_capacity(prev.len());
                for (i, &p) in prev.iter().enumerate() {
                    let q = self.cells[p as usize].links[PZ];
                    if !free(&self.poly_of, q) || next.contains(&q) {
                        break 'grow;
                    }
                    if i > 0 && self.cells[next[i - 1] as usize].links[PX] != q {
                        break 'grow;
                    }
                    next.push(q);
                }
                rows.push(next);
            }
            let id = self.polys.len() as u32;
            let first = self.cells[start as usize];
            let poly = Poly {
                x0: first.x,
                z0: first.z,
                w: rows[0].len() as u32,
                h: rows.len() as u32,
                cells: rows.concat(),
                portals: Vec::new(),
            };
            for &c in &poly.cells {
                self.poly_of[c as usize] = id;
            }
            self.polys.push(poly);
        }
        for p in 0..self.polys.len() {
            let portals = self.portals_of(p);
            self.polys[p].portals = portals;
        }
    }

    /// Every stretch of polygon `p`'s four sides whose cells link into another polygon.
    fn portals_of(&self, p: usize) -> Vec<Portal> {
        let poly = &self.polys[p];
        let cs = self.settings.cell_size;
        let (ox, oz) = (self.origin.x, self.origin.z);
        let (w, h) = (poly.w as usize, poly.h as usize);
        let at = |i: usize, j: usize| poly.cells[j * w + i];
        let mut out = Vec::new();
        // Each side: its cells in order, the outward link, the fixed coordinate and the running axis.
        let sides: [(Vec<u32>, usize, Vec3); 4] = [
            ((0..h).map(|j| at(w - 1, j)).collect(), PX, Vec3::X),
            ((0..w).map(|i| at(i, h - 1)).collect(), PZ, Vec3::Z),
            ((0..h).map(|j| at(0, j)).collect(), NX, Vec3::NEG_X),
            ((0..w).map(|i| at(i, 0)).collect(), NZ, Vec3::NEG_Z),
        ];
        for (cells, dir, outward) in sides {
            let mut k = 0;
            while k < cells.len() {
                let target = |c: u32| {
                    let l = self.cells[c as usize].links[dir];
                    if l == NONE {
                        NONE
                    } else {
                        self.poly_of[l as usize]
                    }
                };
                let to = target(cells[k]);
                let mut end = k;
                while end + 1 < cells.len() && target(cells[end + 1]) == to {
                    end += 1;
                }
                if to != NONE && to as usize != p {
                    let (first, last) = (
                        &self.cells[cells[k] as usize],
                        &self.cells[cells[end] as usize],
                    );
                    let edge = |c: &Cell, low: bool| -> Vec3 {
                        let (x, z) = match dir {
                            PX => (c.x as f32 + 1.0, c.z as f32 + if low { 0.0 } else { 1.0 }),
                            NX => (c.x as f32, c.z as f32 + if low { 0.0 } else { 1.0 }),
                            PZ => (c.x as f32 + if low { 0.0 } else { 1.0 }, c.z as f32 + 1.0),
                            _ => (c.x as f32 + if low { 0.0 } else { 1.0 }, c.z as f32),
                        };
                        Vec3::new(ox + x * cs, c.y, oz + z * cs)
                    };
                    out.push(Portal {
                        to,
                        a: edge(first, true),
                        b: edge(last, false),
                        out: outward,
                    });
                }
                k = end + 1;
            }
        }
        out
    }

    // ── queries ────────────────────────────────────────────────────────────────────────────────

    fn column_of(&self, p: Vec3) -> Option<u32> {
        let cs = self.settings.cell_size;
        let x = ((p.x - self.origin.x) / cs).floor();
        let z = ((p.z - self.origin.z) / cs).floor();
        if x < 0.0 || z < 0.0 || x >= self.width as f32 || z >= self.depth as f32 {
            return None;
        }
        Some(z as u32 * self.width + x as u32)
    }

    /// The cell in `col` an agent at height `y` is on: the highest floor not above `y + max_climb`,
    /// else the lowest one above.
    fn cell_in_column(&self, col: u32, y: f32) -> Option<u32> {
        let (start, count) = *self.columns.get(col as usize)?;
        let climb = self.settings.max_climb;
        let mut best: Option<(u32, f32)> = None;
        for i in start..start + count {
            let c = &self.cells[i as usize];
            // Below (or a step above) the agent counts as standing on it; above costs more.
            let score = if c.y <= y + climb {
                y - c.y
            } else {
                (c.y - y) * 4.0
            };
            if best.is_none_or(|(_, s)| score.abs() < s) {
                best = Some((i, score.abs()));
            }
        }
        best.map(|b| b.0)
    }

    /// The polygon and point on it nearest to `p`, searching out to `search` metres.
    fn locate(&self, p: Vec3, search: f32) -> Option<(u32, Vec3)> {
        if self.cells.is_empty() {
            return None;
        }
        if let Some(c) = self
            .column_of(p)
            .and_then(|col| self.cell_in_column(col, p.y))
        {
            let cell = &self.cells[c as usize];
            if (cell.y - p.y).abs() <= self.settings.agent_height {
                return Some((self.poly_of[c as usize], Vec3::new(p.x, cell.y, p.z)));
            }
        }
        // Rings of columns outward; the closest cell centre in 3D wins.
        let cs = self.settings.cell_size;
        let reach = (search / cs).ceil() as i32;
        let cx = ((p.x - self.origin.x) / cs).floor() as i32;
        let cz = ((p.z - self.origin.z) / cs).floor() as i32;
        let mut best: Option<(u32, f32)> = None;
        for dz in -reach..=reach {
            for dx in -reach..=reach {
                let (x, z) = (cx + dx, cz + dz);
                if x < 0 || z < 0 || x >= self.width as i32 || z >= self.depth as i32 {
                    continue;
                }
                let (start, count) = self.columns[(z as u32 * self.width + x as u32) as usize];
                for i in start..start + count {
                    let centre = self.cell_centre(i);
                    let flat = Vec3::new(centre.x - p.x, 0.0, centre.z - p.z).length();
                    if flat > search || (centre.y - p.y).abs() > self.settings.agent_height {
                        continue;
                    }
                    let d = centre.distance(p);
                    if best.is_none_or(|(_, b)| d < b) {
                        best = Some((i, d));
                    }
                }
            }
        }
        best.map(|(i, _)| (self.poly_of[i as usize], self.cell_centre(i)))
    }

    fn cell_centre(&self, i: u32) -> Vec3 {
        let c = &self.cells[i as usize];
        let cs = self.settings.cell_size;
        Vec3::new(
            self.origin.x + (c.x as f32 + 0.5) * cs,
            c.y,
            self.origin.z + (c.z as f32 + 0.5) * cs,
        )
    }

    /// A* over polygons, through portal midpoints. Returns the portals crossed, in order, as
    /// `(polygon, portal index)`.
    fn search(&self, start: u32, from: Vec3, goal: u32, to: Vec3) -> Option<Vec<(u32, usize)>> {
        let n = self.polys.len();
        let mut g = vec![f32::INFINITY; n];
        let mut entry = vec![Vec3::ZERO; n];
        let mut came: Vec<Option<(u32, usize)>> = vec![None; n];
        let mut open = BinaryHeap::new();
        g[start as usize] = 0.0;
        entry[start as usize] = from;
        open.push(Open {
            f: from.distance(to),
            poly: start,
        });
        while let Some(Open { f, poly }) = open.pop() {
            let p = poly as usize;
            if f > g[p] + entry[p].distance(to) + 1e-4 {
                continue; // stale
            }
            if poly == goal {
                let mut route = Vec::new();
                let mut at = goal;
                while let Some((prev, k)) = came[at as usize] {
                    route.push((prev, k));
                    at = prev;
                }
                route.reverse();
                return Some(route);
            }
            for (k, portal) in self.polys[p].portals.iter().enumerate() {
                // Into a shut doorway only to stand in it; one who does already walks out of it.
                if portal.to != goal && self.is_poly_shut(portal.to) {
                    continue;
                }
                let q = portal.to as usize;
                let mid = (portal.a + portal.b) * 0.5;
                let step = if portal.to == goal {
                    entry[p].distance(mid) + mid.distance(to)
                } else {
                    entry[p].distance(mid)
                };
                let ng = g[p] + step;
                if ng < g[q] {
                    g[q] = ng;
                    entry[q] = if portal.to == goal { to } else { mid };
                    came[q] = Some((poly, k));
                    open.push(Open {
                        f: ng + entry[q].distance(to),
                        poly: portal.to,
                    });
                }
            }
        }
        None
    }

    /// The funnel: the shortest path in the ground plane through the portals of `route`.
    fn funnel(&self, start: Vec3, end: Vec3, route: &[(u32, usize)]) -> Vec<Vec3> {
        // Left and right ends of each portal as seen walking through it; the start and end are
        // degenerate portals of their own.
        let mut portals = Vec::with_capacity(route.len() + 2);
        portals.push((start, start));
        for &(poly, k) in route {
            let p = &self.polys[poly as usize].portals[k];
            let mid = (p.a + p.b) * 0.5;
            if side(p.out, p.a - mid) > 0.0 {
                portals.push((p.a, p.b));
            } else {
                portals.push((p.b, p.a));
            }
        }
        portals.push((end, end));

        let mut path = vec![start];
        let (mut apex, mut left, mut right) = (start, start, start);
        let (mut left_i, mut right_i) = (0usize, 0usize);
        let mut i = 1;
        while i < portals.len() {
            let (l, r) = portals[i];
            // Right side.
            if side(right - apex, r - apex) >= 0.0 {
                if same(apex, right) || side(left - apex, r - apex) < 0.0 {
                    right = r;
                    right_i = i;
                } else {
                    let k = left_i;
                    apex = left;
                    push_point(&mut path, apex);
                    (left, right, left_i, right_i) = (apex, apex, k, k);
                    i = k + 1;
                    continue;
                }
            }
            // Left side.
            if side(left - apex, l - apex) <= 0.0 {
                if same(apex, left) || side(right - apex, l - apex) > 0.0 {
                    left = l;
                    left_i = i;
                } else {
                    let k = right_i;
                    apex = right;
                    push_point(&mut path, apex);
                    (left, right, left_i, right_i) = (apex, apex, k, k);
                    i = k + 1;
                    continue;
                }
            }
            i += 1;
        }
        push_point(&mut path, end);
        if path.len() == 1 {
            path.push(end);
        }
        path
    }
}

impl NavMesh {
    /// Drops every waypoint the agent can walk past in a straight line. A* goes through portal
    /// midpoints, so the corridor it picks can bend where the shortest way would not (round a
    /// polygon's corner it did not need to touch); the funnel is shortest only inside that corridor.
    fn shortcut(&self, path: Vec<Vec3>) -> Vec<Vec3> {
        if path.len() <= 2 {
            return path;
        }
        let mut out = vec![path[0]];
        let mut i = 0;
        while i + 1 < path.len() {
            let mut j = path.len() - 1;
            while j > i + 1 && !self.line_clear(path[i], path[j]) {
                j -= 1;
            }
            out.push(path[j]);
            i = j;
        }
        out
    }

    /// The cells a point stands on: its column's, and for a point on a cell's edge or corner (the
    /// funnel's corners are) the neighbouring columns' too, each on the floor nearest its height.
    fn cells_at(&self, p: Vec3) -> Vec<u32> {
        let e = 1e-3;
        let mut out = Vec::new();
        for (dx, dz) in [(0.0, 0.0), (e, e), (-e, e), (e, -e), (-e, -e)] {
            let q = Vec3::new(p.x + dx, p.y, p.z + dz);
            if let Some(c) = self
                .column_of(q)
                .and_then(|col| self.cell_in_column(col, p.y))
            {
                if (self.cells[c as usize].y - p.y).abs() <= self.settings.max_climb + 1e-4
                    && !out.contains(&c)
                {
                    out.push(c);
                }
            }
        }
        out
    }

    /// Whether the straight line `a`–`b` crosses only linked cells, ending on `b`'s floor.
    fn line_clear(&self, a: Vec3, b: Vec3) -> bool {
        let ends = self.cells_at(b);
        !ends.is_empty()
            && self
                .cells_at(a)
                .into_iter()
                .any(|start| self.walk(start, a, b).is_some_and(|c| ends.contains(&c)))
    }

    /// Walks the columns the line `a`–`b` crosses (a 2D DDA), from `start` along the cells' links;
    /// the cell it ends in, or `None` where a link is missing. A line through a column corner goes
    /// either way round it.
    fn walk(&self, start: u32, a: Vec3, b: Vec3) -> Option<u32> {
        let cs = self.settings.cell_size;
        let (dx, dz) = (b.x - a.x, b.z - a.z);
        let sign = |v: f32| {
            if v > 0.0 {
                1
            } else if v < 0.0 {
                -1
            } else {
                0
            }
        };
        let (sx, sz) = (sign(dx), sign(dz));
        let first = self.cells[start as usize];
        let edge = |i: u32, s: i32, o: f32| (i as f32 + if s > 0 { 1.0 } else { 0.0 }) * cs + o;
        let (mut tx, ddx) = if sx != 0 {
            ((edge(first.x, sx, self.origin.x) - a.x) / dx, cs / dx.abs())
        } else {
            (f32::INFINITY, f32::INFINITY)
        };
        let (mut tz, ddz) = if sz != 0 {
            ((edge(first.z, sz, self.origin.z) - a.z) / dz, cs / dz.abs())
        } else {
            (f32::INFINITY, f32::INFINITY)
        };
        let dir_x = if sx > 0 { PX } else { NX };
        let dir_z = if sz > 0 { PZ } else { NZ };
        let step = |c: u32, d: usize| {
            let l = self.cells[c as usize].links[d];
            (l != NONE && !self.is_shut(l)).then_some(l)
        };
        let mut cell = start;
        for _ in 0..(self.width + self.depth) as usize * 2 + 4 {
            if tx.min(tz) >= 1.0 - 1e-6 {
                return Some(cell);
            }
            if (tx - tz).abs() < 1e-6 {
                cell = step(cell, dir_x)
                    .and_then(|c| step(c, dir_z))
                    .or_else(|| step(cell, dir_z).and_then(|c| step(c, dir_x)))?;
                tx += ddx;
                tz += ddz;
            } else if tx < tz {
                cell = step(cell, dir_x)?;
                tx += ddx;
            } else {
                cell = step(cell, dir_z)?;
                tz += ddz;
            }
        }
        None
    }
}

/// `u × v` in the ground plane: positive when `v` turns from `u` toward +Z (from +X).
fn side(u: Vec3, v: Vec3) -> f32 {
    u.x * v.z - u.z * v.x
}

fn same(a: Vec3, b: Vec3) -> bool {
    (a.x - b.x).abs() < 1e-5 && (a.z - b.z).abs() < 1e-5
}

fn push_point(path: &mut Vec<Vec3>, p: Vec3) {
    if path.last().is_none_or(|&last| !same(last, p)) {
        path.push(p);
    }
}

#[derive(Clone, Copy)]
struct Open {
    f: f32,
    poly: u32,
}

impl PartialEq for Open {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Open {}
impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Open {
    /// Smallest `f` first (a max-heap reversed); ties by polygon so the order is deterministic.
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f
            .total_cmp(&self.f)
            .then_with(|| other.poly.cmp(&self.poly))
    }
}

fn validate(s: &NavMeshSettings) -> Result<(), NavMeshError> {
    let positive = |v: f32| v.is_finite() && v > 0.0;
    let non_negative = |v: f32| v.is_finite() && v >= 0.0;
    if !positive(s.cell_size) {
        return Err(NavMeshError::InvalidSetting("cell_size"));
    }
    if !positive(s.cell_height) {
        return Err(NavMeshError::InvalidSetting("cell_height"));
    }
    if !non_negative(s.agent_radius) {
        return Err(NavMeshError::InvalidSetting("agent_radius"));
    }
    if !positive(s.agent_height) {
        return Err(NavMeshError::InvalidSetting("agent_height"));
    }
    if !non_negative(s.max_climb) {
        return Err(NavMeshError::InvalidSetting("max_climb"));
    }
    if !positive(s.max_slope) {
        return Err(NavMeshError::InvalidSetting("max_slope"));
    }
    Ok(())
}

fn bounds_of(triangles: &[Triangle]) -> Option<(Vec3, Vec3)> {
    let mut it = triangles.iter().flatten();
    let first = *it.next()?;
    let (min, max) = it.fold((first, first), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    Some((min, max))
}

// ── voxels ─────────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug)]
struct Span {
    min: i32,
    max: i32,
    /// The exact height of the top, metres.
    top: f32,
    walkable: bool,
}

struct Heightfield {
    origin: Vec3,
    width: usize,
    depth: usize,
    cs: f32,
    ch: f32,
    spans: Vec<Vec<Span>>,
}

impl Heightfield {
    /// Adds a span to a column, merging it with every span it touches. The merged top's walkable
    /// flag is the higher top's; tops within `merge` voxels of each other combine theirs.
    fn add_span(&mut self, column: usize, mut s: Span, merge: i32) {
        let spans = &mut self.spans[column];
        let mut i = 0;
        while i < spans.len() {
            let c = spans[i];
            if c.max < s.min || c.min > s.max {
                i += 1;
                continue;
            }
            let walkable = if (c.max - s.max).abs() <= merge {
                c.walkable || s.walkable
            } else if c.max > s.max {
                c.walkable
            } else {
                s.walkable
            };
            s = Span {
                min: s.min.min(c.min),
                max: s.max.max(c.max),
                top: s.top.max(c.top),
                walkable,
            };
            spans.swap_remove(i);
        }
        spans.push(s);
    }

    fn rasterise(&mut self, tri: &Triangle, walkable: bool, merge: i32) {
        let (o, cs, ch) = (self.origin, self.cs, self.ch);
        let lo = tri[0].min(tri[1]).min(tri[2]);
        let hi = tri[0].max(tri[1]).max(tri[2]);
        let (w, d) = (self.width as i32, self.depth as i32);
        let z0 = (((lo.z - o.z) / cs).floor() as i32).max(0);
        let z1 = (((hi.z - o.z) / cs).floor() as i32).min(d - 1);
        if z0 > z1 || ((hi.x - o.x) / cs).floor() < 0.0 || ((lo.x - o.x) / cs).floor() as i32 >= w {
            return;
        }
        let mut rest = split(tri, 2, o.z + z0 as f32 * cs).1;
        for z in z0..=z1 {
            let (row, above) = split(&rest, 2, o.z + (z + 1) as f32 * cs);
            rest = above;
            if row.len() < 3 {
                continue;
            }
            let (min_x, max_x) = row
                .iter()
                .fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v.x), b.max(v.x)));
            let x0 = (((min_x - o.x) / cs).floor() as i32).max(0);
            let x1 = (((max_x - o.x) / cs).floor() as i32).min(w - 1);
            if x0 > x1 {
                continue;
            }
            let mut cells = split(&row, 0, o.x + x0 as f32 * cs).1;
            for x in x0..=x1 {
                let (cell, right) = split(&cells, 0, o.x + (x + 1) as f32 * cs);
                cells = right;
                if cell.len() < 3 {
                    continue;
                }
                let (min_y, max_y) = cell
                    .iter()
                    .fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v.y), b.max(v.y)));
                let smin = ((min_y - o.y) / ch).floor() as i32;
                let smax = (((max_y - o.y) / ch).ceil() as i32).max(smin + 1);
                self.add_span(
                    z as usize * self.width + x as usize,
                    Span {
                        min: smin,
                        max: smax,
                        top: max_y,
                        walkable,
                    },
                    merge,
                );
            }
        }
    }
}

/// Cuts a convex polygon by the plane `v[axis] = at`: the part below, the part at or above.
fn split(poly: &[Vec3], axis: usize, at: f32) -> (Vec<Vec3>, Vec<Vec3>) {
    let mut below = Vec::with_capacity(poly.len() + 2);
    let mut above = Vec::with_capacity(poly.len() + 2);
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        let (da, db) = (a[axis] - at, b[axis] - at);
        if da < 0.0 {
            below.push(a);
        } else {
            above.push(a);
        }
        if (da < 0.0) != (db < 0.0) {
            let p = a + (b - a) * (da / (da - db));
            below.push(p);
            above.push(p);
        }
    }
    (below, above)
}

// ── colliders to triangles ─────────────────────────────────────────────────────────────────────

/// The triangles of every static, solid collider in `physics`: what [`NavMesh::from_physics`]
/// builds from. Dynamic and kinematic bodies move, triggers are not solid; both are left out.
///
/// Boxes, hulls, meshes and height fields are exact. Spheres, capsules, cylinders and cones are
/// polygons of twelve sides (a capsule as the cylinder round it). An infinite plane is cut to
/// `bounds`. **Give `bounds` when the ground is a plane:** without them it is cut to the bounds of
/// everything else, widened by a metre, which round a few walls is a strip; a plane alone with no
/// bounds gives nothing.
pub fn static_triangles(
    physics: &gizmo_physics_rigid::world::PhysicsWorld,
    bounds: Option<(Vec3, Vec3)>,
) -> Vec<Triangle> {
    let mut out = Vec::new();
    let mut planes = Vec::new();
    for i in 0..physics.colliders.len() {
        let collider = &physics.colliders[i];
        if !physics.rigid_bodies[i].is_static() || collider.is_trigger {
            continue;
        }
        if let ColliderShape::Plane(p) = &collider.shape {
            planes.push((p.normal, p.distance));
            continue;
        }
        let t = &physics.transforms[i];
        shape_triangles(&collider.shape, t.position, t.rotation, &mut out);
    }
    if !planes.is_empty() {
        let area =
            bounds.or_else(|| bounds_of(&out).map(|(lo, hi)| (lo - Vec3::ONE, hi + Vec3::ONE)));
        if let Some((lo, hi)) = area {
            for (normal, distance) in planes {
                plane_triangles(normal, distance, lo, hi, &mut out);
            }
        }
    }
    out
}

/// A plane `dot(x, n) = d` over the box's XZ: only planes facing mostly up or down are walked on.
fn plane_triangles(n: Vec3, d: f32, lo: Vec3, hi: Vec3, out: &mut Vec<Triangle>) {
    if n.y.abs() < 1e-3 {
        return;
    }
    let y = |x: f32, z: f32| (d - n.x * x - n.z * z) / n.y;
    let corners = [(lo.x, lo.z), (hi.x, lo.z), (hi.x, hi.z), (lo.x, hi.z)];
    let [a, b, c, e] = corners.map(|(x, z)| Vec3::new(x, y(x, z), z));
    out.push([a, b, c]);
    out.push([a, c, e]);
}

/// Appends the triangles of `shape` placed at `position`/`rotation`.
pub fn shape_triangles(
    shape: &ColliderShape,
    position: Vec3,
    rotation: Quat,
    out: &mut Vec<Triangle>,
) {
    let place = |v: Vec3| position + rotation * v;
    match shape {
        ColliderShape::Box(b) => {
            let h = b.half_extents;
            let v = |sx: f32, sy: f32, sz: f32| place(Vec3::new(sx * h.x, sy * h.y, sz * h.z));
            let c = [
                v(-1.0, -1.0, -1.0),
                v(1.0, -1.0, -1.0),
                v(1.0, 1.0, -1.0),
                v(-1.0, 1.0, -1.0),
                v(-1.0, -1.0, 1.0),
                v(1.0, -1.0, 1.0),
                v(1.0, 1.0, 1.0),
                v(-1.0, 1.0, 1.0),
            ];
            for [a, b, d, e] in [
                [0, 1, 2, 3],
                [5, 4, 7, 6],
                [4, 0, 3, 7],
                [1, 5, 6, 2],
                [3, 2, 6, 7],
                [4, 5, 1, 0],
            ] {
                out.push([c[a], c[b], c[d]]);
                out.push([c[a], c[d], c[e]]);
            }
        }
        ColliderShape::Sphere(s) => {
            round(s.radius, -s.radius, s.radius, true, &place, out);
        }
        ColliderShape::Capsule(c) => {
            let half = c.half_height + c.radius;
            round(c.radius, -half, half, false, &place, out);
        }
        ColliderShape::Cylinder(c) => {
            round(c.radius, -c.half_height, c.half_height, false, &place, out);
        }
        ColliderShape::Cone(c) => {
            let apex = place(Vec3::Y * c.half_height);
            let ring = ring(c.radius, -c.half_height, &place);
            let centre = place(Vec3::NEG_Y * c.half_height);
            for k in 0..ring.len() {
                let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
                out.push([a, b, apex]);
                out.push([centre, b, a]);
            }
        }
        ColliderShape::ConvexHull(hull) => {
            for f in hull.faces.iter() {
                out.push(f.map(|i| place(hull.vertices[i as usize])));
            }
        }
        ColliderShape::TriMesh(mesh) => {
            for t in mesh.indices.as_chunks::<3>().0 {
                out.push([
                    place(mesh.vertices[t[0] as usize]),
                    place(mesh.vertices[t[1] as usize]),
                    place(mesh.vertices[t[2] as usize]),
                ]);
            }
        }
        ColliderShape::Heightfield(field) => {
            if field.rows < 2 || field.cols < 2 {
                return;
            }
            let s = field.scale;
            let (half_c, half_r) = ((field.cols - 1) as f32 * 0.5, (field.rows - 1) as f32 * 0.5);
            let at = |row: u32, col: u32| {
                place(Vec3::new(
                    (col as f32 - half_c) * s.x,
                    field.height_at(row, col),
                    (row as f32 - half_r) * s.z,
                ))
            };
            for row in 0..field.rows - 1 {
                for col in 0..field.cols - 1 {
                    let (a, b) = (at(row, col), at(row, col + 1));
                    let (c, d) = (at(row + 1, col + 1), at(row + 1, col));
                    out.push([a, b, c]);
                    out.push([a, c, d]);
                }
            }
        }
        ColliderShape::Compound(parts) => {
            for (t, part) in parts {
                shape_triangles(part, place(t.position), rotation * t.rotation, out);
            }
        }
        // World-space and infinite: `static_triangles` cuts it to the level's bounds.
        ColliderShape::Plane(_) => {}
    }
}

const ROUND_SIDES: usize = 12;

fn ring(radius: f32, y: f32, place: &impl Fn(Vec3) -> Vec3) -> Vec<Vec3> {
    (0..ROUND_SIDES)
        .map(|k| {
            let a = k as f32 / ROUND_SIDES as f32 * std::f32::consts::TAU;
            place(Vec3::new(a.cos() * radius, y, a.sin() * radius))
        })
        .collect()
}

/// A twelve-sided prism from `y0` to `y1`: a cylinder, a capsule's bounding cylinder, or (with
/// `sphere`) a sphere as the prism round it, its caps narrowed to keep the top walkable-sized.
fn round(
    radius: f32,
    y0: f32,
    y1: f32,
    sphere: bool,
    place: &impl Fn(Vec3) -> Vec3,
    out: &mut Vec<Triangle>,
) {
    let cap = if sphere { radius * 0.5 } else { radius };
    let (bottom, top) = (ring(cap, y0, place), ring(cap, y1, place));
    let (mid_lo, mid_hi) = if sphere {
        (ring(radius, y0 * 0.5, place), ring(radius, y1 * 0.5, place))
    } else {
        (bottom.clone(), top.clone())
    };
    let (cb, ct) = (place(Vec3::Y * y0), place(Vec3::Y * y1));
    for k in 0..ROUND_SIDES {
        let j = (k + 1) % ROUND_SIDES;
        out.push([cb, bottom[j], bottom[k]]);
        out.push([ct, top[k], top[j]]);
        let mut band = |lo: &[Vec3], hi: &[Vec3]| {
            out.push([lo[k], lo[j], hi[j]]);
            out.push([lo[k], hi[j], hi[k]]);
        };
        if sphere {
            band(&bottom, &mid_lo);
            band(&mid_lo, &mid_hi);
            band(&mid_hi, &top);
        } else {
            band(&mid_lo, &mid_hi);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(centre: Vec3, half: Vec3) -> Vec<Triangle> {
        let mut out = Vec::new();
        shape_triangles(
            &gizmo_physics_core::components::Collider::box_collider(half).shape,
            centre,
            Quat::IDENTITY,
            &mut out,
        );
        out
    }

    fn ground(size: f32) -> Vec<Triangle> {
        boxed(Vec3::new(0.0, -0.5, 0.0), Vec3::new(size, 0.5, size))
    }

    fn build(tris: &[Triangle]) -> NavMesh {
        NavMesh::build(tris, &NavMeshSettings::default()).expect("builds")
    }

    fn length(path: &[Vec3]) -> f32 {
        path.windows(2).map(|w| w[0].distance(w[1])).sum()
    }

    #[test]
    fn an_open_floor_is_one_straight_line() {
        let mesh = build(&ground(10.0));
        assert!(mesh.polygon_count() > 0);
        let path = mesh
            .find_path(Vec3::new(-6.0, 0.0, -6.0), Vec3::new(6.0, 0.0, 7.0))
            .expect("a path");
        assert_eq!(path.len(), 2, "{path:?}");
        assert!(
            path.iter().all(|p| p.y.abs() < 1e-4),
            "on the floor: {path:?}"
        );
    }

    /// A wall across the middle with a gap at one end: the path goes through the gap, turning at
    /// the wall's end no closer to it than the agent's radius.
    #[test]
    fn a_path_turns_round_a_wall_with_the_agents_radius_to_spare() {
        let mut tris = ground(10.0);
        // Wall along X at z = 0, from x = -10 to x = 4 (gap from 4 to 10), 2 m tall.
        tris.extend(boxed(Vec3::new(-3.0, 1.0, 0.0), Vec3::new(7.0, 1.0, 0.2)));
        let mesh = build(&tris);
        let (from, to) = (Vec3::new(-5.0, 0.0, -5.0), Vec3::new(-5.0, 0.0, 5.0));
        let path = mesh.find_path(from, to).expect("round the wall");
        // It turns at the wall's end and nowhere else: the eroded corner is a staircase of cells,
        // so a few turning points, all past the end.
        assert!(path.len() >= 3, "{path:?}");
        assert!(
            path[1..path.len() - 1].iter().all(|p| p.x > 4.0),
            "turns only round the wall's end: {path:?}"
        );
        // Every point of the path keeps the agent's radius from the wall (x ∈ [-10, 4], |z| ≤ 0.2),
        // to within the chamfer distance's 6 % on the diagonal.
        let r = NavMeshSettings::default().agent_radius;
        for w in path.windows(2) {
            for s in 0..=50 {
                let p = w[0].lerp(w[1], s as f32 / 50.0);
                let outside =
                    Vec3::new((p.x - (-3.0)).abs() - 7.0, 0.0, p.z.abs() - 0.2).max(Vec3::ZERO);
                assert!(
                    outside.length() >= r * 0.94,
                    "{:.3} m from the wall at {p}: {path:?}",
                    outside.length()
                );
            }
        }
        // And it is tight: not much longer than going via the wall's end corner.
        let corner = Vec3::new(4.0 + r, 0.0, 0.0);
        let ideal = from.distance(corner) + corner.distance(to);
        assert!(length(&path) < ideal * 1.05, "{} vs {ideal}", length(&path));
    }

    /// A bridge over a walkway: under it and on it are two different floors, both found, both
    /// walked, and a path along the walkway stays at ground level.
    #[test]
    fn floors_over_floors_are_kept_apart() {
        let mut tris = ground(10.0);
        // Bridge deck 5 m up, x ∈ [-2, 2], z ∈ [-8, 8].
        tris.extend(boxed(Vec3::new(0.0, 4.8, 0.0), Vec3::new(2.0, 0.2, 8.0)));
        let mesh = build(&tris);
        let under = mesh.nearest_point(Vec3::new(0.0, 0.0, 0.0), 0.5).unwrap();
        let over = mesh.nearest_point(Vec3::new(0.0, 5.0, 0.0), 0.5).unwrap();
        assert!(
            under.y.abs() < 1e-3 && (over.y - 5.0).abs() < 1e-3,
            "{under} {over}"
        );
        let path = mesh
            .find_path(Vec3::new(-6.0, 0.0, 0.0), Vec3::new(6.0, 0.0, 0.0))
            .expect("under the bridge");
        assert!(
            path.iter().all(|p| p.y.abs() < 1e-3),
            "stays on the ground: {path:?}"
        );
        let deck = mesh
            .find_path(Vec3::new(0.0, 5.0, -6.0), Vec3::new(0.0, 5.0, 6.0))
            .expect("along the deck");
        assert!(deck.iter().all(|p| (p.y - 5.0).abs() < 1e-3), "{deck:?}");
        // Nothing climbs from the ground onto a deck 5 m up.
        assert!(mesh
            .find_path(Vec3::new(-6.0, 0.0, 0.0), Vec3::new(0.0, 5.0, 0.0))
            .is_none());
    }

    fn ramp(rise: f32, run: f32) -> Vec<Triangle> {
        // From (z = 0, y = 0) up to (z = run, y = rise), x ∈ [-2, 2], then a landing.
        let mut tris = ground(12.0);
        let (a, b) = (Vec3::new(-2.0, 0.0, 0.0), Vec3::new(2.0, 0.0, 0.0));
        let (c, d) = (Vec3::new(2.0, rise, run), Vec3::new(-2.0, rise, run));
        tris.push([a, b, c]);
        tris.push([a, c, d]);
        tris.extend(boxed(
            Vec3::new(0.0, rise * 0.5, run + 2.0),
            Vec3::new(2.0, rise * 0.5, 2.0),
        ));
        tris
    }

    #[test]
    fn a_gentle_ramp_is_walked_and_a_steep_one_is_not() {
        let top = |rise: f32, run: f32| {
            build(&ramp(rise, run))
                .find_path(Vec3::new(0.0, 0.0, -4.0), Vec3::new(0.0, rise, run + 2.0))
        };
        let gentle = top(3.0, 8.0).expect("20° walks");
        assert!((gentle.last().unwrap().y - 3.0).abs() < 1e-3, "{gentle:?}");
        assert!(top(3.0, 1.5).is_none(), "63° does not");
    }

    fn stairs(step: f32, steps: usize) -> Vec<Triangle> {
        let mut tris = ground(12.0);
        for i in 1..=steps {
            let h = step * i as f32;
            tris.extend(boxed(
                Vec3::new(0.0, h * 0.5, 0.25 + 0.5 * (i - 1) as f32),
                Vec3::new(2.0, h * 0.5, 0.25),
            ));
        }
        let h = step * steps as f32;
        tris.extend(boxed(
            Vec3::new(0.0, h * 0.5, 0.5 * steps as f32 + 2.0),
            Vec3::new(2.0, h * 0.5, 2.0),
        ));
        tris
    }

    #[test]
    fn steps_below_max_climb_are_stairs_and_taller_ones_are_walls() {
        let up = |step: f32| {
            let tris = stairs(step, 8);
            let top = step * 8.0;
            build(&tris).find_path(Vec3::new(0.0, 0.0, -4.0), Vec3::new(0.0, top, 6.0))
        };
        let path = up(0.25).expect("0.25 m steps climb");
        assert!((path.last().unwrap().y - 2.0).abs() < 1e-3, "{path:?}");
        assert!(up(0.5).is_none(), "0.5 m steps are walls");
    }

    /// A gap under a beam lower than the agent: no way through it, the path goes round.
    #[test]
    fn a_ceiling_lower_than_the_agent_blocks() {
        let mut tris = ground(10.0);
        // Walls across z = 0 except at x ∈ [-1, 1], over which a beam leaves 1.2 m.
        tris.extend(boxed(Vec3::new(-5.5, 1.5, 0.0), Vec3::new(4.5, 1.5, 0.3)));
        tris.extend(boxed(Vec3::new(5.5, 1.5, 0.0), Vec3::new(4.5, 1.5, 0.3)));
        let beam = boxed(Vec3::new(0.0, 1.6, 0.0), Vec3::new(1.0, 0.4, 0.3));
        let blocked = {
            let mut t = tris.clone();
            t.extend(beam);
            build(&t).find_path(Vec3::new(0.0, 0.0, -5.0), Vec3::new(0.0, 0.0, 5.0))
        };
        assert!(
            blocked.is_none(),
            "1.2 m of headroom for a 1.8 m agent: {blocked:?}"
        );
        assert!(build(&tris)
            .find_path(Vec3::new(0.0, 0.0, -5.0), Vec3::new(0.0, 0.0, 5.0))
            .is_some());
    }

    /// The walkable area stops `agent_radius` short of a wall.
    #[test]
    fn the_area_is_eroded_by_the_radius() {
        let mut tris = ground(10.0);
        tris.extend(boxed(Vec3::new(0.0, 1.0, 0.0), Vec3::new(1.0, 1.0, 1.0)));
        let mesh = build(&tris);
        assert!(
            !mesh.is_walkable(Vec3::new(1.15, 0.0, 0.0)),
            "0.15 m from the box"
        );
        assert!(
            mesh.is_walkable(Vec3::new(1.6, 0.0, 0.0)),
            "0.6 m from the box"
        );
        assert!(
            mesh.is_walkable(Vec3::new(0.0, 2.0, 0.0)),
            "its top is a floor of its own"
        );
    }

    #[test]
    fn paths_are_the_same_every_build() {
        let mut tris = ground(10.0);
        tris.extend(boxed(Vec3::new(1.0, 1.0, 2.0), Vec3::new(3.0, 1.0, 0.5)));
        tris.extend(boxed(Vec3::new(-3.0, 1.0, -2.0), Vec3::new(0.5, 1.0, 3.0)));
        let (a, b) = (Vec3::new(-8.0, 0.0, -8.0), Vec3::new(7.0, 0.0, 8.0));
        let first = build(&tris).find_path(a, b).unwrap();
        for _ in 0..3 {
            assert_eq!(build(&tris).find_path(a, b).unwrap(), first);
        }
    }

    #[test]
    fn bad_settings_and_huge_areas_are_refused() {
        let s = NavMeshSettings {
            cell_size: 0.0,
            ..Default::default()
        };
        assert_eq!(
            NavMesh::build(&ground(1.0), &s).unwrap_err(),
            NavMeshError::InvalidSetting("cell_size")
        );
        let s = NavMeshSettings {
            cell_size: 0.01,
            ..Default::default()
        };
        assert!(matches!(
            NavMesh::build(&ground(1000.0), &s),
            Err(NavMeshError::TooLarge { .. })
        ));
        let empty = NavMesh::build(&[], &NavMeshSettings::default()).unwrap();
        assert!(empty.find_path(Vec3::ZERO, Vec3::ONE).is_none());
    }

    /// Built from a physics world: static boxes and a ground plane; a dynamic box and a trigger
    /// are not obstacles.
    #[test]
    fn from_physics_reads_static_solids_only() {
        use gizmo_physics_core::components::Collider;
        use gizmo_physics_core::components::Transform;
        use gizmo_physics_core::BodyHandle;
        use gizmo_physics_rigid::components::{RigidBody, Velocity};
        use gizmo_physics_rigid::world::PhysicsWorld;
        let mut physics = PhysicsWorld::new();
        let mut id = 0;
        let mut add = |physics: &mut PhysicsWorld, body: RigidBody, at: Vec3, c: Collider| {
            id += 1;
            physics.add_body(
                BodyHandle::from_id(id),
                body,
                Transform::new(at),
                Velocity::default(),
                c,
            );
        };
        add(
            &mut physics,
            RigidBody::new_static(),
            Vec3::ZERO,
            Collider::plane(Vec3::Y, 0.0),
        );
        // A wall from x = -10 to x = 10 at z = 0 except the gap is filled by a dynamic box and a
        // trigger, neither of which blocks.
        add(
            &mut physics,
            RigidBody::new_static(),
            Vec3::new(-6.0, 1.0, 0.0),
            Collider::box_collider(Vec3::new(4.0, 1.0, 0.3)),
        );
        add(
            &mut physics,
            RigidBody::new_static(),
            Vec3::new(6.0, 1.0, 0.0),
            Collider::box_collider(Vec3::new(4.0, 1.0, 0.3)),
        );
        add(
            &mut physics,
            RigidBody::new(1.0, true),
            Vec3::new(0.0, 1.0, 0.0),
            Collider::box_collider(Vec3::new(1.0, 1.0, 0.3)),
        );
        let mut trigger = Collider::box_collider(Vec3::new(2.0, 1.0, 1.0));
        trigger.is_trigger = true;
        add(
            &mut physics,
            RigidBody::new_static(),
            Vec3::new(0.0, 1.0, 3.0),
            trigger,
        );
        // The plane is infinite: `bounds` says how much of it is walked.
        let settings = NavMeshSettings {
            bounds: Some((Vec3::new(-10.0, -1.0, -10.0), Vec3::new(10.0, 3.0, 10.0))),
            ..Default::default()
        };
        let mesh = NavMesh::from_physics(&physics, &settings).unwrap();
        let path = mesh
            .find_path(Vec3::new(0.0, 0.0, -4.0), Vec3::new(0.0, 0.0, 4.0))
            .expect("through the gap");
        assert_eq!(path.len(), 2, "straight through: {path:?}");
        assert!(
            !mesh.is_walkable(Vec3::new(-6.0, 0.0, 0.0)),
            "the wall's foot is not"
        );
    }

    /// Two floors joined only by a link: on foot there is no path; the route takes the link, says
    /// which leg it is, and takes it backwards only when it goes both ways. Where walking is
    /// cheaper than a link, the link is left alone.
    #[test]
    fn a_route_takes_a_link_where_walking_cannot_or_costs_more() {
        let quad = |x0: f32, x1: f32, z0: f32, z1: f32, y: f32| -> [Triangle; 2] {
            let (a, b, c, d) = (
                Vec3::new(x0, y, z0),
                Vec3::new(x1, y, z0),
                Vec3::new(x1, y, z1),
                Vec3::new(x0, y, z1),
            );
            [[a, b, c], [a, c, d]]
        };
        // Ground, and a deck 4 m up beside it: no way between them on foot.
        let mut triangles: Vec<Triangle> = quad(-10.0, 10.0, -10.0, 10.0, 0.0).to_vec();
        triangles.extend(quad(12.0, 20.0, -4.0, 4.0, 4.0));
        let mut mesh = NavMesh::build(&triangles, &NavMeshSettings::default()).unwrap();
        let (below, above) = (Vec3::new(-6.0, 0.0, 0.0), Vec3::new(18.0, 4.0, 0.0));
        assert!(
            mesh.find_path(below, above).is_none(),
            "the floors are joined on foot"
        );
        assert!(
            mesh.find_route(below, above).is_none(),
            "a route with no link"
        );

        let (foot, top) = (Vec3::new(9.0, 0.0, 0.0), Vec3::new(13.0, 4.0, 0.0));
        let lift = mesh.add_link(NavLink::new(foot, top));
        let route = mesh.find_route(below, above).expect("by the lift");
        assert_eq!(route.links.len(), 1);
        let leg = route.links[0];
        assert_eq!((leg.link, leg.reversed), (lift, false));
        assert!(
            (route.points[leg.at] - foot).length() < 0.5,
            "{:?}",
            route.points
        );
        assert!(
            (route.points[leg.at + 1] - top).length() < 0.5,
            "{:?}",
            route.points
        );
        assert_eq!(route.link_into(leg.at + 1), Some(leg));
        assert_eq!(route.link_into(leg.at), None);
        assert!((*route.points.first().unwrap() - below).length() < 0.5);
        assert!((*route.points.last().unwrap() - above).length() < 0.5);
        // One way: not back down it.
        assert!(
            mesh.find_route(above, below).is_none(),
            "a one-way link was taken backwards"
        );
        assert!(
            mesh.find_path(below, above).is_none(),
            "find_path is on foot"
        );

        mesh.clear_links();
        mesh.add_link(NavLink::new(foot, top).both_ways());
        let down = mesh.find_route(above, below).expect("back down");
        assert_eq!(down.links.len(), 1);
        assert!(down.links[0].reversed);
        assert!((down.points[down.links[0].at] - top).length() < 0.5);

        // A link across ground that can be walked: taken when it is a shortcut, not when it costs more.
        let (near, far) = (Vec3::new(-8.0, 0.0, -8.0), Vec3::new(8.0, 0.0, 8.0));
        mesh.clear_links();
        mesh.add_link(NavLink::new(near, far).with_cost(100.0));
        let walked = mesh.find_route(near + Vec3::X, far - Vec3::X).unwrap();
        assert!(
            walked.links.is_empty(),
            "a 100 m link was taken over a 20 m walk"
        );
        mesh.clear_links();
        mesh.add_link(NavLink::new(near, far).with_cost(1.0));
        let jumped = mesh.find_route(near + Vec3::X, far - Vec3::X).unwrap();
        assert_eq!(
            jumped.links.len(),
            1,
            "a 1 m link was not taken over a 20 m walk"
        );
    }
}
