//! A* pathfinding over a uniform obstacle grid ([`NavGrid`]).
//!
//! The grid is flat in the world XZ plane, addressed by integer [`GridPos`] cells of
//! `cell_size` metres; obstacles are normally rasterised from the world AABBs of a physics
//! world's non-dynamic colliders. Queries return waypoints in world metres — one cell centre
//! per step, 8-connected, with no smoothing or string-pulling.
//!
//! This is the structure the crate's own navigation systems drive: [`crate::system`] keeps a
//! `NavGrid` resource in sync and steers agents along its paths.
//!
//! It is the engine's one navigation structure. A polygon `navmesh` module sat beside it until
//! 2026-11-22, built from the same flat rasterisation and used by nothing: one Y per polygon,
//! `agent_height` and `max_slope` carried but never enforced, and paths through shared-edge
//! midpoints with no smoothing, where this grid's are smoothed with clearance. The real
//! navigation mesh — floors over floors, slopes, stairs, a funnel — is [`crate::navmesh`]
//! (2026-12-19, for Fenerci's multi-floor level); this grid stays the one the agent systems drive.

use gizmo_math::Vec3;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashSet};

/// Integer cell coordinate on a [`NavGrid`].
///
/// The grid is laid out in the world XZ plane: `x` and `z` are the in-plane cell indices
/// and `y` is a discrete layer index. Movement never changes `y` — [`NavGrid::neighbors`]
/// only steps in X/Z — so two cells on different layers are mutually unreachable.
///
/// Cell `(x, y, z)` covers the half-open world box `[x·cell_size, (x+1)·cell_size)` on each
/// axis; see [`NavGrid::world_to_grid`] and [`NavGrid::grid_to_world`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct GridPos {
    /// Cell index along world +X, i.e. `floor(world.x / cell_size)`. Negative for negative
    /// world coordinates, and negative indices are never walkable.
    pub x: i32,
    /// Layer index, `floor(world.y / cell_size)`. Pathfinding stays within one layer; this
    /// only selects which horizontal slice of the obstacle set a query sees.
    pub y: i32,
    /// Cell index along world +Z, i.e. `floor(world.z / cell_size)`. Bounded by
    /// [`NavGrid::height`], not `width`.
    pub z: i32, // Katman veya yükseklik
}

impl GridPos {
    /// Builds a cell coordinate from raw indices. Nothing is validated or clamped: indices
    /// outside a grid's `width`/`height` are representable and simply never walkable.
    pub fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }
}

/// What a cell's ground is: dry land, or water of some depth — which [`Travel`] crosses it.
///
/// Every cell is [`Land`](Surface::Land) until [`NavGrid::set_surface_world`] says otherwise. The
/// depths follow a strategy game's map: a sea's [`Deep`](Surface::Deep) water, the
/// [`Shallow`](Surface::Shallow)s along its coast and in rivers, and the [`Ford`](Surface::Ford)s
/// where a river can be waded.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
pub enum Surface {
    /// Dry ground: walked, never sailed.
    #[default]
    Land,
    /// Water shallow enough to wade: walked, and sailed by shallow-draught boats — a river's
    /// crossing, which a boat going up the river passes too.
    Ford,
    /// Shallow water: sailed by shallow-draught boats only.
    Shallow,
    /// Deep water: sailed by every boat, deep-draught ones only here.
    Deep,
}

impl Surface {
    /// Whether it is water a boat can be on: a ford, shallows or deep water.
    pub fn is_water(self) -> bool {
        self != Surface::Land
    }
}

/// How an agent moves: on foot, or afloat with a draught — which [`Surface`]s it crosses.
///
/// | travel | land | ford | shallow | deep |
/// |---|---|---|---|---|
/// | [`Land`](Travel::Land) | yes | yes | — | — |
/// | [`ShallowDraught`](Travel::ShallowDraught) | — | yes | yes | yes |
/// | [`DeepDraught`](Travel::DeepDraught) | — | — | — | yes |
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
pub enum Travel {
    /// On foot, hoof or wheel: dry land and fords.
    #[default]
    Land,
    /// A boat that sails shallows and rivers as well as the sea: a fishing boat, a transport, a
    /// galley.
    ShallowDraught,
    /// A ship that needs deep water: a galleon.
    DeepDraught,
}

impl Travel {
    /// Whether it can be on ground of `surface`.
    pub fn crosses(self, surface: Surface) -> bool {
        matches!(
            (self, surface),
            (Travel::Land, Surface::Land | Surface::Ford)
                | (
                    Travel::ShallowDraught,
                    Surface::Ford | Surface::Shallow | Surface::Deep
                )
                | (Travel::DeepDraught, Surface::Deep)
        )
    }

    /// Whether it floats: a boat of either draught. Agents afloat and agents ashore do not avoid or
    /// push one another — a ship by the shore does not shove the soldiers on the beach.
    pub fn is_afloat(self) -> bool {
        self != Travel::Land
    }
}

/// Who is moving, as a route sees it: how it travels and the gates it opens.
///
/// The queries that take a `Mover` (`walkable_as`, `find_path_as`, …) are the general ones; the
/// older `_for(key)` ones ask for a [`Travel::Land`] mover carrying `key`, and the plain ones for
/// one carrying nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Mover {
    /// What it can cross.
    pub travel: Travel,
    /// The gates it opens (see [`NavGrid::set_gate_world`]); `None`, none.
    pub key: Option<u32>,
}

impl Mover {
    /// A mover of `travel` carrying `key`.
    pub const fn new(travel: Travel, key: Option<u32>) -> Self {
        Self { travel, key }
    }

    /// One on land carrying `key`: what the `_for(key)` queries ask for.
    pub const fn land(key: Option<u32>) -> Self {
        Self::new(Travel::Land, key)
    }
}

/// The world plane a [`NavGrid`] lies in.
///
/// The grid was the world's XZ plane and nothing else — the ground of a 3D scene. The engine's 2D
/// (sprites, tilemaps, the 2D physics a platformer is built on) is in the **XY** plane, so a
/// side-on or top-down 2D game had to hand the grid its points turned on their side and turn every
/// waypoint back (`kazma`'s bats, 2026-12-22: `(x, y)` → `(x, 0, −y)` and back, in two functions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum NavPlane {
    /// X across, Z along, Y the layer: the ground of a 3D scene. The default.
    #[default]
    Xz,
    /// X across, Y along, Z the layer: the plane the engine's 2D is drawn and simulated in.
    Xy,
}

/// Uniform obstacle grid for A* pathfinding over a world plane — XZ unless
/// [`with_plane`](NavGrid::with_plane) says otherwise.
///
/// **The docs below say X, Z and Y for the grid's "across", "along" and "layer"**, as they did
/// when XZ was the only plane; on a [`NavPlane::Xy`] grid read Y for Z and Z for Y. A cell is
/// still a [`GridPos`] whose `x` counts across, `z` along and `y` layers.
///
/// What follows the plane: every `*_world` call, [`world_to_grid`](NavGrid::world_to_grid) and
/// [`grid_to_world`](NavGrid::grid_to_world), the routes ([`find_path`](NavGrid::find_path),
/// [`find_smooth_path`](NavGrid::find_smooth_path), [`smooth_path`](NavGrid::smooth_path)),
/// flow-field routes, [`centre_on`](NavGrid::centre_on), [`fitted_on`](NavGrid::fitted_on) and
/// the rebuild from the physics world. What does **not** yet: the agent systems (`NavAgent`
/// steering, separation and avoidance, crowd flow) still move agents in XZ — on an XY grid, ask
/// the grid for routes and walk them yourself. The navigation system says so once when it meets
/// such a grid.
///
/// The navigable area is the world-space box `origin + [0, width·cell_size) × [0,
/// height·cell_size)` in X/Z. Everything outside it is unwalkable, so **where the grid sits
/// matters as much as how big it is**: with the default `origin` of `Vec3::ZERO` the navigable
/// area is the positive quadrant only, and a scene authored around the world origin — which is
/// how the editor's default scene and every demo are laid out — has half its agents standing
/// out of bounds. [`NavGrid::centred_on`] and [`NavGrid::fitted_to`] place the grid instead of
/// leaving it in the corner.
///
/// The `y` layer is unbounded and never range-checked.
///
/// Obstacles are held in a plain hash set with no spatial acceleration; the set is normally
/// filled wholesale by [`NavGrid::update_from_physics_world`].
pub struct NavGrid {
    /// World position of the grid's `(0, 0, 0)` corner — the offset subtracted before a
    /// position is floored into a cell, and added back by [`NavGrid::grid_to_world`].
    ///
    /// `Vec3::ZERO` reproduces the original grid exactly (cell index = `floor(pos / cell_size)`).
    /// The `y` component shifts the *layer* indices too, which is rarely what a caller wants:
    /// [`NavGrid::centred_on`] therefore places X/Z and leaves `origin.y` at zero, so a layer
    /// index keeps meaning "this many cells above the world floor".
    pub origin: Vec3,
    /// Edge length of one cell in metres. Must be greater than zero — it is used as a
    /// divisor by [`NavGrid::world_to_grid`]. The world extent of the grid, and therefore
    /// how much of the scene is reachable, scales with it.
    pub cell_size: f32,
    /// Number of cells along X. Walkable indices are `0..width`; everything else is treated
    /// as blocked. Not enforced when inserting into `obstacles`.
    pub width: i32,
    /// Number of cells along **Z**, not Y — despite the name this is the depth of the XZ
    /// grid. Walkable indices are `0..height`.
    pub height: i32,
    /// Blocked cells. Membership makes a cell unwalkable regardless of bounds.
    /// [`NavGrid::update_from_physics_world`] *replaces* this set, so cells placed by hand
    /// with [`NavGrid::add_obstacle_world`] do not survive a rebuild.
    pub obstacles: HashSet<GridPos>,
    /// Rebuild request flag: `true` after [`NavGrid::new`], cleared by
    /// [`NavGrid::update_from_physics_world`]. Nothing in this type acts on it; it is polled
    /// by this crate's `system::ai_nav_grid_rebuild_system`, which runs the rebuild when set.
    pub needs_rebuild: bool,
    /// Bumped by every change to the walkable set made through this type — see
    /// [`mark_changed`](Self::mark_changed).
    revision: u64,
    /// The revision the agents last planned against; the navigation system replans every agent
    /// when the two differ.
    planned_for: u64,
    /// How fast the ground is, by cell: `1` (left out) is plain ground, `1.5` a road agents cross
    /// half again as fast — see [`set_speed_world`](Self::set_speed_world).
    speeds: std::collections::HashMap<GridPos, f32>,
    /// The fastest of [`speeds`](Self::speeds) and plain ground: what keeps the search's estimate
    /// from overrating the time left.
    fastest: f32,
    /// Gates, by cell: open only to agents carrying the gate's key — see
    /// [`set_gate_world`](Self::set_gate_world).
    gates: std::collections::HashMap<GridPos, u32>,
    /// The cells that are not dry land, by what they are — see
    /// [`set_surface_world`](Self::set_surface_world).
    surfaces: std::collections::HashMap<GridPos, Surface>,
    /// The world plane the grid lies in — see [`with_plane`](Self::with_plane).
    plane: NavPlane,
    /// What searches that found nothing learned — see [`Island`].
    islands: std::sync::RwLock<Vec<Island>>,
    /// The failed routes the log has not been told of yet.
    pub(crate) failures: RouteFailures,
}

/// Every cell that can be reached from one another, as a search that ran out of cells left it: all of
/// where its start can get to. While the grid stays as it is, a route with one end in it and one out
/// is known not to exist without searching.
///
/// A search that finds nothing is the dearest there is, since it looks everywhere, and it is the one a
/// chase repeats: 240 agents after a player in a closed room searched the whole hall outside for every
/// two metres the player walked, 3.5 ms a frame (2026-12-27).
#[derive(Debug)]
struct Island {
    revision: u64,
    /// [`NavGrid::obstacles`] is public: a cell put in or taken out without
    /// [`NavGrid::mark_changed`] is caught by the count.
    obstacles: usize,
    size: (i32, i32),
    layer: i32,
    who: Mover,
    /// A bit a cell, `x + z·width`.
    cells: Vec<u64>,
}

impl Island {
    fn holds(&self, cell: usize) -> bool {
        self.cells
            .get(cell / 64)
            .is_some_and(|w| w & (1 << (cell % 64)) != 0)
    }
}

/// How many [`Island`]s a grid keeps: one a side of a wall, for a few kinds of mover.
const ISLANDS: usize = 8;

/// Failed routes gathered for the log, which is told at once of the first and then at most every
/// [`TELL_EVERY`](Self::TELL_EVERY) seconds: a target that moves is a new failure each time it does.
#[derive(Debug, Clone, Default)]
pub(crate) struct RouteFailures {
    /// Seconds until the log may be told again.
    quiet: f32,
    untold: u32,
}

impl RouteFailures {
    pub(crate) const TELL_EVERY: f32 = 10.0;

    /// `dt` seconds passed and `new` routes failed: how many to tell the log of now, if it is time.
    pub(crate) fn count(&mut self, new: u32, dt: f32) -> Option<u32> {
        self.quiet = (self.quiet - dt).max(0.0);
        self.untold += new;
        // Told with a failure of this frame at hand, for the log to name.
        if new == 0 || self.quiet > 0.0 {
            return None;
        }
        self.quiet = Self::TELL_EVERY;
        Some(std::mem::take(&mut self.untold))
    }
}

impl NavGrid {
    /// Cell size a host uses when it has to build a grid itself (see
    /// `system::ensure_nav_grid`): one metre, which is roughly a humanoid agent's footprint and
    /// keeps a fitted 1024-cell side at a kilometre.
    pub const DEFAULT_CELL_SIZE: f32 = 1.0;
    /// How many layers above and below `origin.y` a rebuild will rasterise.
    ///
    /// The grid is 2.5D — [`NavGrid::neighbors`] never changes the layer, so a query only ever
    /// consults the agent's own slice — but obstacles are stored per layer, so a rebuild has to
    /// pick a vertical range and there is no `depth` field to read it from. 64 layers each way is
    /// a 128-cell tall world at any cell size; more than that is scenery, not level. It is also
    /// what keeps the rebuild finite when a collider reports a non-finite AABB.
    pub const LAYER_LIMIT: i32 = 64;
    /// Margin [`NavGrid::fitted_to`] leaves around the static geometry, in cells, so an agent can
    /// path *around* the outermost wall instead of being pinned against the grid edge.
    pub const FIT_PADDING_CELLS: i32 = 4;
    /// Largest side [`NavGrid::fitted_to`] will produce. 1024² cells is ~1 M `GridPos` slots in
    /// the worst case and a 1 km square at the default 1 m cell — past that the answer is a
    /// coarser `cell_size`, not a bigger grid.
    pub const MAX_FIT_CELLS: i32 = 1024;
    /// Side used by [`NavGrid::fitted_to`] when there is no static geometry to measure.
    pub const FALLBACK_CELLS: i32 = 128;

    /// Creates an empty grid — no obstacles, `needs_rebuild` already set, so the first run
    /// of the rebuild system populates it from the physics world.
    ///
    /// `cell_size` is in metres and must be greater than zero; `width` and `height` are cell
    /// counts along X and Z respectively.
    pub fn new(cell_size: f32, width: i32, height: i32) -> Self {
        Self {
            origin: Vec3::ZERO,
            cell_size,
            width,
            height,
            obstacles: HashSet::new(),
            needs_rebuild: true,
            revision: 0,
            planned_for: 0,
            speeds: std::collections::HashMap::new(),
            fastest: 1.0,
            gates: std::collections::HashMap::new(),
            surfaces: std::collections::HashMap::new(),
            plane: NavPlane::Xz,
            islands: std::sync::RwLock::default(),
            failures: RouteFailures::default(),
        }
    }

    /// Whether an earlier search showed that `who` cannot get from `start` to `end`, both open cells
    /// of one layer — see [`Island`].
    fn known_apart(&self, start: GridPos, end: GridPos, who: Mover) -> bool {
        let index = |p: GridPos| (p.x + p.z * self.width) as usize;
        let islands = self.islands.read().unwrap_or_else(|e| e.into_inner());
        islands.iter().any(|island| {
            self.stands(island)
                && island.layer == start.y
                && island.who == who
                && island.holds(index(start)) != island.holds(index(end))
        })
    }

    /// Whether the grid is still the one `island` was found on.
    fn stands(&self, island: &Island) -> bool {
        island.revision == self.revision
            && island.obstacles == self.obstacles.len()
            && island.size == (self.width, self.height)
    }

    /// Keeps where a search of `who`'s from `start` could get to: every cell it closed, having run out.
    fn keep_island(&self, start: GridPos, who: Mover, closed: impl Fn(usize) -> bool) {
        let mut islands = self.islands.write().unwrap_or_else(|e| e.into_inner());
        islands.retain(|island| self.stands(island));
        // (searches run side by side: another may have found the same)
        let from = (start.x + start.z * self.width) as usize;
        if islands
            .iter()
            .any(|i| i.layer == start.y && i.who == who && i.holds(from))
        {
            return;
        }
        let count = self.width as usize * self.height as usize;
        let mut cells = vec![0u64; count.div_ceil(64)];
        for i in (0..count).filter(|&i| closed(i)) {
            cells[i / 64] |= 1 << (i % 64);
        }
        if islands.len() >= ISLANDS {
            islands.remove(0);
        }
        islands.push(Island {
            revision: self.revision,
            obstacles: self.obstacles.len(),
            size: (self.width, self.height),
            layer: start.y,
            who,
            cells,
        });
    }

    /// The same grid lying in `plane` — see [`NavPlane`]. Set it before anything is put on the
    /// grid: cells are indices, and mean other places once the plane changes. `origin` is a world
    /// position on either plane: on [`NavPlane::Xy`] the grid covers `origin + [0, width·cell_size)
    /// × [0, height·cell_size)` in X/Y.
    #[must_use]
    pub fn with_plane(mut self, plane: NavPlane) -> Self {
        self.plane = plane;
        self
    }

    /// The world plane the grid lies in.
    #[must_use]
    pub fn plane(&self) -> NavPlane {
        self.plane
    }

    /// A world vector in the grid's own frame — across, layer, along — or back: on the XY plane
    /// the two differ by swapping Y and Z, which undoes itself.
    #[inline]
    fn frame(&self, v: Vec3) -> Vec3 {
        frame(self.plane, v)
    }

    /// `point` moved onto `layer_of`'s layer: its place in the plane, `layer_of`'s height off it.
    pub(crate) fn on_layer_of(&self, point: Vec3, layer_of: Vec3) -> Vec3 {
        let (p, l) = (self.frame(point), self.frame(layer_of));
        self.frame(Vec3::new(p.x, l.y, p.z))
    }

    /// Moves the grid so its centre in the plane lands on `center`, leaving the layer axis of
    /// `origin` at zero (see the [`origin`](Self::origin) field). Move it before obstacles are
    /// rasterised, rebuild after.
    pub fn centre_on(&mut self, center: Vec3) {
        let c = self.frame(center);
        self.origin = self.frame(Vec3::new(
            c.x - self.width as f32 * self.cell_size * 0.5,
            0.0,
            c.z - self.height as f32 * self.cell_size * 0.5,
        ));
    }

    /// Makes the cell at `world_pos` a gate open to agents carrying `key` (a team, a player) and
    /// closed to every other — `None` takes the gate away. A gate is not an obstacle: its cell is
    /// ground, and the queries that take a key (`find_path_for`, `walkable_for`, a flow field's)
    /// walk through it with the right one; the ones without a key treat it as closed. Marks the
    /// grid changed, so agents replan.
    pub fn set_gate_world(&mut self, world_pos: Vec3, key: Option<u32>) {
        let cell = self.world_to_grid(world_pos);
        match key {
            Some(k) => self.gates.insert(cell, k),
            None => self.gates.remove(&cell),
        };
        self.mark_changed();
    }

    /// Makes the ground of the cell at `world_pos` `surface`: water of a depth, or dry land again.
    /// Unlike an obstacle, water is open — to the agents whose [`Travel`] crosses it (a ship's
    /// sea is a soldier's wall). Marks the grid changed, so agents replan.
    pub fn set_surface_world(&mut self, world_pos: Vec3, surface: Surface) {
        let cell = self.world_to_grid(world_pos);
        if surface == Surface::Land {
            self.surfaces.remove(&cell);
        } else {
            self.surfaces.insert(cell, surface);
        }
        self.mark_changed();
    }

    /// What the ground of `cell` is: [`Surface::Land`] unless
    /// [`set_surface_world`](Self::set_surface_world) made it water.
    pub fn surface_at(&self, cell: GridPos) -> Surface {
        self.surfaces.get(&cell).copied().unwrap_or_default()
    }

    /// Whether any cell is water: on a dry grid the navigation has no shore to keep agents to.
    pub fn has_water(&self) -> bool {
        !self.surfaces.is_empty()
    }

    /// What the ground at `world_pos` is.
    pub fn surface_at_world(&self, world_pos: Vec3) -> Surface {
        self.surface_at(self.world_to_grid(world_pos))
    }

    /// Whether `cell` is shore: open ground a land agent stands on (dry land or a ford) with water
    /// a boat can be on — shallows or deep water — among its eight neighbours. Where a coastal
    /// building stands, and where a transport puts its passengers ashore.
    pub fn is_shore(&self, cell: GridPos) -> bool {
        self.walkable_as(cell, Mover::land(None))
            && Self::around(cell).any(|n| {
                self.in_bounds(n) && matches!(self.surface_at(n), Surface::Shallow | Surface::Deep)
            })
    }

    /// The shore cell ([`is_shore`](Self::is_shore)) nearest `world_pos`, ring by ring out to
    /// `max_rings` cells, the cell itself first.
    pub fn nearest_shore(&self, world_pos: Vec3, max_rings: i32) -> Option<GridPos> {
        let cell = self.world_to_grid(world_pos);
        if self.is_shore(cell) {
            return Some(cell);
        }
        self.nearest_where(cell, max_rings, |c| self.is_shore(c))
    }

    /// Where a boat of `travel` lands what it carries near `world_pos`: the shore cell nearest it,
    /// ring by ring out to `max_rings`, that has open water the boat can be on beside it — as
    /// `(the water cell the boat goes to, the shore cell its passengers step onto)`, the water cell
    /// the one of the shore's neighbours nearest `world_pos`. `None` when no shore that near is
    /// reached by such water.
    pub fn landing_near(
        &self,
        world_pos: Vec3,
        travel: Travel,
        max_rings: i32,
    ) -> Option<(GridPos, GridPos)> {
        let boat = Mover::new(travel, None);
        let target = self.world_to_grid(world_pos);
        let water = |shore: GridPos| {
            Self::around(shore)
                .filter(|n| self.walkable_as(*n, boat))
                .min_by_key(|n| (n.x - target.x).pow(2) + (n.z - target.z).pow(2))
        };
        let landing = |c: GridPos| self.is_shore(c) && water(c).is_some();
        let shore = if landing(target) {
            Some(target)
        } else {
            self.nearest_where(target, max_rings, landing)
        }?;
        Some((water(shore)?, shore))
    }

    /// The eight cells around `cell` on its layer, straight ones first.
    fn around(cell: GridPos) -> impl Iterator<Item = GridPos> {
        [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (-1, -1),
            (-1, 1),
            (1, -1),
        ]
        .into_iter()
        .map(move |(dx, dz)| GridPos::new(cell.x + dx, cell.y, cell.z + dz))
    }

    fn in_bounds(&self, pos: GridPos) -> bool {
        pos.x >= 0 && pos.x < self.width && pos.z >= 0 && pos.z < self.height
    }

    /// The key of the gate at `cell`, if there is one.
    pub fn gate_at(&self, cell: GridPos) -> Option<u32> {
        self.gates.get(&cell).copied()
    }

    /// Makes the cell at `world_pos` ground of `speed`: a route counts its time there as its length
    /// over `speed`, so routes go out of their way for a road; an agent crossing it moves `speed`
    /// times as fast. `1` is plain ground. Clamped to 0.1–10; the agents replan.
    ///
    /// Sovereignty's roads (phase 2): a track +25 %, a stone road +50 %.
    pub fn set_speed_world(&mut self, world_pos: Vec3, speed: f32) {
        let cell = self.world_to_grid(world_pos);
        let speed = speed.clamp(0.1, 10.0);
        if (speed - 1.0).abs() < f32::EPSILON {
            self.speeds.remove(&cell);
        } else {
            self.speeds.insert(cell, speed);
        }
        self.fastest = self.speeds.values().copied().fold(1.0, f32::max);
        self.mark_changed();
    }

    /// How fast the ground of `cell` is: `1` unless [`set_speed_world`](Self::set_speed_world) said
    /// otherwise.
    pub fn speed_at(&self, cell: GridPos) -> f32 {
        self.speeds.get(&cell).copied().unwrap_or(1.0)
    }

    /// How fast the ground at `world_pos` is.
    pub fn speed_at_world(&self, world_pos: Vec3) -> f32 {
        self.speed_at(self.world_to_grid(world_pos))
    }

    /// What a step into `to` costs a route, in tenths of a straight cell's crossing time at plain
    /// speed: 100 straight, 140 diagonal, over the speed of the ground stepped onto.
    pub(crate) fn step_cost(&self, from: GridPos, to: GridPos) -> u32 {
        let length = if to.x != from.x && to.z != from.z {
            140.0
        } else {
            100.0
        };
        ((length / self.speed_at(to)).round() as u32).max(1)
    }

    /// How many times the walkable set or the ground speeds have changed: what a kept
    /// [`FlowField`](crate::flow::FlowField) is checked against.
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// Tells the agents the walkable set changed, so each replans on the next navigation frame
    /// instead of walking its old route into the new wall until its timer runs out (0.5 s by
    /// default).
    ///
    /// [`add_obstacle_world`](Self::add_obstacle_world),
    /// [`remove_obstacle_world`](Self::remove_obstacle_world) and
    /// [`update_from_physics_world`](Self::update_from_physics_world) call it themselves. Writing
    /// [`obstacles`](Self::obstacles) directly does not — call this after. Found writing `kale`,
    /// which cleared every agent's path by hand after placing a tower.
    pub fn mark_changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Whether the walkable set changed since the agents last planned — and, as it answers,
    /// records that they are about to. Called once per frame by the navigation system.
    pub(crate) fn take_change(&mut self) -> bool {
        let changed = self.revision != self.planned_for;
        self.planned_for = self.revision;
        changed
    }

    /// The same grid as [`NavGrid::new`], moved so its X/Z centre lands on `center`.
    ///
    /// `origin.y` stays at zero on purpose — see the [`NavGrid::origin`] field. Cell indices are
    /// still `floor((pos - origin) / cell_size)`, so a grid moved after obstacles were rasterised
    /// keeps the old cells and means something else by them; move it first, rebuild after.
    ///
    /// On the XZ plane; for another, [`with_plane`](Self::with_plane) then
    /// [`centre_on`](Self::centre_on).
    pub fn centred_on(cell_size: f32, width: i32, height: i32, center: Vec3) -> Self {
        let mut grid = Self::new(cell_size, width, height);
        grid.centre_on(center);
        grid
    }

    /// A grid sized and placed to cover the **static** geometry of `physics`, with
    /// [`NavGrid::FIT_PADDING_CELLS`] cells of margin so an agent can walk around the outermost
    /// wall rather than along it.
    ///
    /// This is what a host builds when the scene did not supply a grid of its own; the bounds are
    /// a measurement of the level rather than a guess. Three deliberate exclusions:
    ///
    /// - **dynamic bodies** — they move, and a grid fitted to where a crate happened to be resized
    ///   the world every time the level was reloaded;
    /// - **half-space [`Plane`](gizmo_physics_core::components::ColliderShape::Plane) colliders** —
    ///   the AABB of an infinite plane is a ±10 km sentinel, so one ground plane would fit a grid
    ///   of 20 000 cells a side (and see [`NavGrid::update_from_physics_world`] for why that is
    ///   worse than merely large);
    /// - **empty worlds** — with no static geometry to measure there is nothing to fit, so the
    ///   result is a [`NavGrid::FALLBACK_CELLS`]-square grid centred on the world origin.
    ///
    /// Each side is clamped to [`NavGrid::MAX_FIT_CELLS`]; a level larger than that is covered
    /// from its centre outwards and the rest is out of bounds (reported at warn level). Raise
    /// `cell_size` to cover more ground with the same cell count.
    pub fn fitted_to(cell_size: f32, physics: &gizmo_physics_rigid::world::PhysicsWorld) -> Self {
        Self::fitted_on(NavPlane::Xz, cell_size, physics)
    }

    /// [`fitted_to`](Self::fitted_to) for a grid lying in `plane`: the static geometry is measured
    /// across and along that plane.
    pub fn fitted_on(
        plane: NavPlane,
        cell_size: f32,
        physics: &gizmo_physics_rigid::world::PhysicsWorld,
    ) -> Self {
        let cell_size = if cell_size > 0.0 { cell_size } else { 1.0 };
        let mut min = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
        let mut max = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        let mut measured = 0usize;

        for i in 0..physics.entities.len() {
            if physics.rigid_bodies[i].body_type
                == gizmo_physics_rigid::components::BodyType::Dynamic
                || is_half_space(&physics.colliders[i])
            {
                continue;
            }
            let t = &physics.transforms[i];
            let aabb = physics.colliders[i].compute_aabb(t.position, t.rotation);
            // In the grid's frame: a box is still a box with two of its axes swapped.
            let (lo, hi): (Vec3, Vec3) =
                (frame(plane, aabb.min.into()), frame(plane, aabb.max.into()));
            if !lo.x.is_finite() || !hi.x.is_finite() || lo.x > hi.x {
                continue;
            }
            min = Vec3::new(min.x.min(lo.x), min.y.min(lo.y), min.z.min(lo.z));
            max = Vec3::new(max.x.max(hi.x), max.y.max(hi.y), max.z.max(hi.z));
            measured += 1;
        }

        if measured == 0 {
            tracing::info!(
                cells = Self::FALLBACK_CELLS,
                cell_size,
                "[AI] NavGrid: ölçülecek statik geometri yok — dünya merkezine varsayılan ızgara"
            );
            let mut grid =
                Self::new(cell_size, Self::FALLBACK_CELLS, Self::FALLBACK_CELLS).with_plane(plane);
            grid.centre_on(Vec3::ZERO);
            return grid;
        }

        let pad = Self::FIT_PADDING_CELLS as f32 * cell_size;
        let span_x = (max.x - min.x) + pad * 2.0;
        let span_z = (max.z - min.z) + pad * 2.0;
        let want_w = (span_x / cell_size).ceil() as i64;
        let want_h = (span_z / cell_size).ceil() as i64;
        let width = want_w.clamp(1, Self::MAX_FIT_CELLS as i64) as i32;
        let height = want_h.clamp(1, Self::MAX_FIT_CELLS as i64) as i32;
        if want_w > width as i64 || want_h > height as i64 {
            tracing::warn!(
                want_w,
                want_h,
                max = Self::MAX_FIT_CELLS,
                cell_size,
                "[AI] NavGrid: seviye ızgara sınırından büyük — merkezden kırpıldı, dışı ulaşılamaz"
            );
        }

        let center = Vec3::new((min.x + max.x) * 0.5, 0.0, (min.z + max.z) * 0.5);
        let mut grid = Self::new(cell_size, width, height).with_plane(plane);
        grid.centre_on(frame(plane, center));
        tracing::info!(
            width,
            height,
            cell_size,
            origin_x = grid.origin.x,
            origin_z = grid.origin.z,
            static_bodies = measured,
            "[AI] NavGrid statik geometriye göre ölçüldü"
        );
        grid
    }

    /// Blocks the single cell containing `world_pos`.
    ///
    /// One cell only — the extent of whatever object sits at that point is not considered,
    /// so a large obstacle needs one call per cell it covers. No bounds check is performed;
    /// out-of-range cells can be inserted, which is harmless because they are unwalkable
    /// anyway. The next [`NavGrid::update_from_physics_world`] discards the entry.
    pub fn add_obstacle_world(&mut self, world_pos: Vec3) {
        let gp = self.world_to_grid(world_pos);
        if self.obstacles.insert(gp) {
            self.mark_changed();
        }
    }

    /// Unblocks the whole cell containing `world_pos` — the position is floored to a cell,
    /// so this clears a cell, not a point. A no-op if that cell was not blocked.
    pub fn remove_obstacle_world(&mut self, world_pos: Vec3) {
        let gp = self.world_to_grid(world_pos);
        if self.obstacles.remove(&gp) {
            self.mark_changed();
        }
    }

    /// Cell containing a world position (metres), component-wise `floor(pos / cell_size)`.
    ///
    /// Rounding is toward negative infinity on every axis, so a position `0.1 m` below the
    /// grid's `origin` maps to cell `-1`, not `0`. The result is not clamped and may lie
    /// outside the `width`/`height` bounds.
    pub fn world_to_grid(&self, pos: Vec3) -> GridPos {
        let local = self.frame(pos - self.origin);
        GridPos {
            x: (local.x / self.cell_size).floor() as i32,
            y: (local.y / self.cell_size).floor() as i32,
            z: (local.z / self.cell_size).floor() as i32, // Genelde yer zemindir ama 3D de olabilir
        }
    }

    /// Centre of a cell in world space (metres): `(index + 0.5) · cell_size` on all three
    /// axes, including the `y` layer.
    ///
    /// Inverse of [`NavGrid::world_to_grid`] up to the cell centre —
    /// `world_to_grid(grid_to_world(c)) == c`. Waypoints returned by
    /// [`NavGrid::find_path`] are produced with this, so agents are routed cell centre to
    /// cell centre rather than along the geometric shortest line.
    pub fn grid_to_world(&self, gp: GridPos) -> Vec3 {
        self.origin
            + self.frame(Vec3::new(
                (gp.x as f32 + 0.5) * self.cell_size,
                (gp.y as f32 + 0.5) * self.cell_size,
                (gp.z as f32 + 0.5) * self.cell_size,
            ))
    }

    /// Whether a cell can be stood on: inside the X/Z bounds and not in `obstacles`.
    ///
    /// Only `x` is checked against `width` and `z` against `height`; the `y` layer has no
    /// range at all, so any layer is accepted as long as the cell is free.
    /// A gate's cell is not walkable here: this is the view of an agent with no key.
    pub fn is_walkable(&self, pos: GridPos) -> bool {
        self.walkable_for(pos, None)
    }

    /// Whether a cell can be stood on by an agent carrying `key`: in bounds, not an obstacle, and
    /// not a gate whose key is another (see [`set_gate_world`](Self::set_gate_world)).
    pub fn walkable_for(&self, pos: GridPos, key: Option<u32>) -> bool {
        self.walkable_as(pos, Mover::land(key))
    }

    /// Whether a cell can be stood on by `who`: in bounds, not an obstacle, not a gate whose key is
    /// another, and ground its [`Travel`] crosses — water for a boat, the land and fords for anyone
    /// else (see [`set_surface_world`](Self::set_surface_world)).
    pub fn walkable_as(&self, pos: GridPos, who: Mover) -> bool {
        self.in_bounds(pos)
            && !self.obstacles.contains(&pos)
            && self.gates.get(&pos).is_none_or(|g| Some(*g) == who.key)
            && who.travel.crosses(self.surface_at(pos))
    }

    /// Walkable neighbours of `pos` within its own layer — at most 8, and `y` is never
    /// changed, so this graph has no vertical connectivity.
    ///
    /// Ordering is stable: the four orthogonal steps (+X, −X, +Z, −Z) first, then the
    /// diagonals. A diagonal is emitted only when both flanking orthogonal cells are also
    /// walkable, so a route can never squeeze through the corner between two obstacles.
    ///
    /// `pos` itself is neither required to be walkable nor bounds-checked — only the eight
    /// candidates are — so a cell just outside the grid still reports the in-bounds cells
    /// beside it. The result is empty only when every candidate is blocked or out of bounds.
    // Yalnızca X,Z düzleminde Dört yön hareket algılayan komşuluk.
    pub fn neighbors(&self, pos: GridPos) -> Vec<GridPos> {
        let mut neighbors = Vec::with_capacity(8);
        let dirs = [(1, 0), (-1, 0), (0, 1), (0, -1)];
        let diagonals = [(1, 1), (-1, -1), (-1, 1), (1, -1)];

        // 1. Düz yönler
        for (dx, dz) in dirs.iter() {
            let n = GridPos::new(pos.x + dx, pos.y, pos.z + dz);
            if self.is_walkable(n) {
                neighbors.push(n);
            }
        }

        // 2. Çapraz yönler (Köşeden geçerken her iki kenarın da açık olması şart! Yoksa çarpar)
        for (dx, dz) in diagonals.iter() {
            let n = GridPos::new(pos.x + dx, pos.y, pos.z + dz);
            let side1 = GridPos::new(pos.x + dx, pos.y, pos.z);
            let side2 = GridPos::new(pos.x, pos.y, pos.z + dz);

            if self.is_walkable(n) && self.is_walkable(side1) && self.is_walkable(side2) {
                neighbors.push(n);
            }
        }
        neighbors
    }

    /// Scans the static objects in the physics world and updates the navigation obstacle grid.
    ///
    /// Rebuilds `obstacles` from scratch out of every non-dynamic body in `physics`: each body's
    /// world AABB is rasterised into cells on all three axes, so a tall box blocks several `y`
    /// layers. Dynamic bodies are skipped, and the previous contents of `obstacles` — including
    /// hand-placed cells — are discarded. A world with no static bodies leaves the set empty,
    /// making everything in bounds walkable.
    ///
    /// # What is deliberately NOT rasterised
    ///
    /// **Half-space [`Plane`](gizmo_physics_core::components::ColliderShape::Plane) colliders are
    /// skipped entirely**, and both halves of that matter. A plane is infinite, so
    /// `compute_aabb` hands back a ±10 000 m cube around its position — a finite sentinel meant
    /// for a broadphase, not a description of geometry. Rasterising it at the default 1 m cell is
    /// ~8·10¹² cell insertions, i.e. a hang and then an out-of-memory kill; and if it somehow
    /// finished, every cell of every layer would be an obstacle and `find_path` would return
    /// `None` for every query in the scene. The floor is not an obstacle. The cost is that a
    /// half-space used as a *wall* is not one either — model walls that navigation must see as
    /// boxes.
    ///
    /// **Cells outside the grid are not stored.** Out-of-bounds cells are unwalkable regardless,
    /// so they were always redundant; clipping them is what bounds the work of one rebuild to the
    /// grid's own size instead of the geometry's. Vertically the grid has no bounds of its own,
    /// so the layer range is clipped to ±[`NavGrid::LAYER_LIMIT`] around `origin.y` — enough for
    /// any scene an XZ-planar grid can describe, and finite even when a collider reports an
    /// infinite AABB (an `f32::INFINITY` bound saturates to `i32::MAX` when floored into a cell,
    /// which is a loop that never ends). Clipping is reported at warn level: it means part of the
    /// level is outside the navigable area.
    ///
    /// Clears `needs_rebuild` on completion. Cost grows with the number of cells the static AABBs
    /// cover, now bounded by `width · height · (2 · LAYER_LIMIT + 1)`, so this is still an
    /// on-demand rebuild rather than a per-frame operation. Native builds rasterise on scoped
    /// threads, one per chunk of `max(1, entity_count / 8)` bodies.
    pub fn update_from_physics_world(
        &mut self,
        physics: &gizmo_physics_rigid::world::PhysicsWorld,
    ) {
        let cell_size = self.cell_size;
        let entity_count = physics.entities.len();
        let bounds = GridBounds {
            plane: self.plane,
            origin: self.origin,
            cell_size,
            width: self.width,
            height: self.height,
        };

        // Native: fan the AABB→grid rasterisation out across OS threads.
        #[cfg(not(target_arch = "wasm32"))]
        let (obstacles, clipped) = {
            let chunk_size = (physics.entities.len() / 8).max(1);

            std::thread::scope(|s| {
                let mut handles = Vec::new();

                let mut start = 0;
                while start < physics.entities.len() {
                    let end = (start + chunk_size).min(physics.entities.len());
                    handles.push(s.spawn(move || {
                        let mut local_obs = HashSet::new();
                        let mut local_clipped = 0u32;
                        for i in start..end {
                            local_clipped += bounds.rasterise(physics, i, &mut local_obs) as u32;
                        }
                        (local_obs, local_clipped)
                    }));
                    start = end;
                }

                let mut combined = HashSet::new();
                let mut clipped = 0u32;
                for handle in handles {
                    let (local_obs, local_clipped) = handle.join().unwrap();
                    combined.extend(local_obs);
                    clipped += local_clipped;
                }
                (combined, clipped)
            })
        };

        // wasm32 has no OS threads → rasterise the obstacle grid single-threaded.
        #[cfg(target_arch = "wasm32")]
        let (obstacles, clipped) = {
            let mut combined = HashSet::new();
            let mut clipped = 0u32;
            for i in 0..physics.entities.len() {
                clipped += bounds.rasterise(physics, i, &mut combined) as u32;
            }
            (combined, clipped)
        };

        self.obstacles = obstacles;
        self.needs_rebuild = false;
        self.mark_changed();

        if clipped > 0 {
            tracing::warn!(
                clipped,
                width = self.width,
                height = self.height,
                cell_size,
                "[AI] NavGrid: statik gövdeler ızgara dışına taştı — o kısım ulaşılamaz kalıyor"
            );
        }

        // Yeniden oluşturma seyrek (needs_rebuild ile tetiklenir) — çıkışta AGGREGATE detay.
        tracing::debug!(
            entity_count,
            obstacle_count = self.obstacles.len(),
            cell_size,
            "[AI] NavGrid engel ızgarası PhysicsWorld'den yeniden oluşturuldu"
        );
    }
}

/// A world vector in the frame of a grid lying in `plane` — across, layer, along — or back: on the
/// XY plane the two differ by swapping Y and Z, which undoes itself.
#[inline]
fn frame(plane: NavPlane, v: Vec3) -> Vec3 {
    match plane {
        NavPlane::Xz => v,
        NavPlane::Xy => Vec3::new(v.x, v.z, v.y),
    }
}

/// Is this collider an infinite half-space?
///
/// Worth its own function because the answer is used twice and means the same thing both times:
/// a plane's AABB is a ±10 km sentinel rather than geometry, so it must not be measured
/// ([`NavGrid::fitted_to`]) and must not be rasterised
/// ([`NavGrid::update_from_physics_world`]).
fn is_half_space(collider: &gizmo_physics_core::components::Collider) -> bool {
    matches!(
        collider.shape,
        gizmo_physics_core::components::ColliderShape::Plane(_)
    )
}

/// The four numbers that place a [`NavGrid`] in the world, split out so a rebuild can hand them
/// to worker threads without borrowing the grid it is about to overwrite.
#[derive(Clone, Copy)]
struct GridBounds {
    plane: NavPlane,
    origin: Vec3,
    cell_size: f32,
    width: i32,
    height: i32,
}

impl GridBounds {
    /// Cell containing `pos`. Same rule as [`NavGrid::world_to_grid`] — and deliberately a second
    /// copy of it rather than a call, because a rebuild runs this per axis per body and the grid
    /// itself is not available to the worker threads.
    fn cell(&self, pos: Vec3) -> GridPos {
        let local = frame(self.plane, pos - self.origin);
        GridPos {
            x: (local.x / self.cell_size).floor() as i32,
            y: (local.y / self.cell_size).floor() as i32,
            z: (local.z / self.cell_size).floor() as i32,
        }
    }

    /// Adds body `i`'s cells to `out`, clipped to the grid. Returns `true` if anything was
    /// clipped away — that is a level bigger than its navigable area, which the caller reports.
    ///
    /// Skips dynamic bodies (they move) and half-spaces (see [`is_half_space`]).
    fn rasterise(
        &self,
        physics: &gizmo_physics_rigid::world::PhysicsWorld,
        i: usize,
        out: &mut HashSet<GridPos>,
    ) -> bool {
        if physics.rigid_bodies[i].body_type == gizmo_physics_rigid::components::BodyType::Dynamic
            || is_half_space(&physics.colliders[i])
        {
            return false;
        }

        let transform = &physics.transforms[i];
        let aabb = physics.colliders[i].compute_aabb(transform.position, transform.rotation);
        let lo = self.cell(aabb.min.into());
        let hi = self.cell(aabb.max.into());

        // An inverted AABB (the `empty` sentinel, or a hull with no vertices) has min > max on
        // every axis; the clamped ranges below are then empty and nothing is inserted, which is
        // the right answer for "no geometry" and not a case worth warning about.
        let x0 = lo.x.max(0);
        let x1 = hi.x.min(self.width - 1);
        let z0 = lo.z.max(0);
        let z1 = hi.z.min(self.height - 1);
        let y0 = lo.y.max(-NavGrid::LAYER_LIMIT);
        let y1 = hi.y.min(NavGrid::LAYER_LIMIT);

        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    out.insert(GridPos::new(x, y, z));
                }
            }
        }

        lo.x <= hi.x && (lo.x < x0 || hi.x > x1 || lo.z < z0 || hi.z > z1 || lo.y < y0 || hi.y > y1)
    }
}

/// A* search state for one layer, reused by every query on the thread. A cell's `g` and
/// `from` are valid only where `seen == stamp`, and it is closed only where `closed == stamp`, so
/// starting a query is one increment instead of clearing `width × height` entries.
#[derive(Default)]
struct Scratch {
    stamp: u32,
    seen: Vec<u32>,
    closed: Vec<u32>,
    g: Vec<u32>,
    from: Vec<u32>,
    /// Walkability looked up this query: `walk_seen == stamp` where `walk` is valid.
    walk_seen: Vec<u32>,
    walk: Vec<bool>,
}

impl Scratch {
    /// A fresh stamp, the arrays grown to `cells`.
    fn begin(&mut self, cells: usize) -> u32 {
        if self.seen.len() < cells {
            self.seen.resize(cells, 0);
            self.closed.resize(cells, 0);
            self.g.resize(cells, u32::MAX);
            self.from.resize(cells, u32::MAX);
            self.walk_seen.resize(cells, 0);
            self.walk.resize(cells, false);
        }
        self.stamp = self.stamp.wrapping_add(1);
        if self.stamp == 0 {
            // Wrapped: stale stamps could now collide, so clear once and skip 0.
            self.seen.fill(0);
            self.closed.fill(0);
            self.walk_seen.fill(0);
            self.stamp = 1;
        }
        self.stamp
    }

    fn g(&self, i: usize, stamp: u32) -> u32 {
        if self.seen[i] == stamp {
            self.g[i]
        } else {
            u32::MAX
        }
    }

    fn from(&self, i: usize, stamp: u32) -> Option<usize> {
        (self.seen[i] == stamp && self.from[i] != u32::MAX).then_some(self.from[i] as usize)
    }

    fn set_g(&mut self, i: usize, g: u32, from: u32, stamp: u32) {
        self.seen[i] = stamp;
        self.g[i] = g;
        self.from[i] = from;
    }

    fn walkable(&self, i: usize, stamp: u32) -> Option<bool> {
        (self.walk_seen[i] == stamp).then_some(self.walk[i])
    }

    fn set_walkable(&mut self, i: usize, free: bool, stamp: u32) {
        self.walk_seen[i] = stamp;
        self.walk[i] = free;
    }

    /// Closes cell `i`; `false` if it already was.
    fn close(&mut self, i: usize, stamp: u32) -> bool {
        let fresh = self.closed[i] != stamp;
        self.closed[i] = stamp;
        fresh
    }
}

thread_local! {
    static SCRATCH: std::cell::RefCell<Scratch> = std::cell::RefCell::new(Scratch::default());
}

#[derive(Copy, Clone, PartialEq)]
struct AStarNode {
    pos: GridPos,
    cost: u32, // f_cost
}

impl Eq for AStarNode {}

// BinaryHeap büyükten küçüğe sıralar, küçük cost için tersine çalışması lazım.
impl Ord for AStarNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .cost
            .cmp(&self.cost) // Ters çevirildi
            .then_with(|| self.pos.x.cmp(&other.pos.x))
            .then_with(|| self.pos.y.cmp(&other.pos.y))
            .then_with(|| self.pos.z.cmp(&other.pos.z))
    }
}

impl PartialOrd for AStarNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Octile distance estimate (suited to diagonal movement), in [`NavGrid::step_cost`]'s units over
/// the fastest ground there is — never more than the time left, so the search stays shortest.
fn heuristic(a: GridPos, b: GridPos, fastest: f32) -> u32 {
    let dx = (a.x - b.x).unsigned_abs();
    let dz = (a.z - b.z).unsigned_abs();
    let (mn, mx) = if dx < dz { (dx, dz) } else { (dz, dx) };
    ((140 * mn + 100 * (mx - mn)) as f32 / fastest) as u32
}

impl NavGrid {
    /// How far, in cells, a search whose start is blocked looks for an open cell to start from.
    pub const START_SNAP_CELLS: i32 = 4;

    /// The open cell nearest `pos` on its layer, ring by ring out to `max_rings` cells (Chebyshev
    /// distance); within a ring the nearest in a straight line, the first in scan order on a tie.
    pub fn nearest_walkable(&self, pos: GridPos, max_rings: i32) -> Option<GridPos> {
        self.nearest_walkable_for(pos, max_rings, None)
    }

    /// [`nearest_walkable`](Self::nearest_walkable) for an agent carrying `key`.
    pub fn nearest_walkable_for(
        &self,
        pos: GridPos,
        max_rings: i32,
        key: Option<u32>,
    ) -> Option<GridPos> {
        self.nearest_walkable_as(pos, max_rings, Mover::land(key))
    }

    /// [`nearest_walkable`](Self::nearest_walkable) for `who`: for a boat, the nearest water it can
    /// be on.
    pub fn nearest_walkable_as(&self, pos: GridPos, max_rings: i32, who: Mover) -> Option<GridPos> {
        self.nearest_where(pos, max_rings, |p| self.walkable_as(p, who))
    }

    /// The cell nearest `pos` that `wanted` accepts, ring by ring out to `max_rings` (not `pos`
    /// itself): within a ring the nearest in a straight line, the first in scan order on a tie.
    fn nearest_where(
        &self,
        pos: GridPos,
        max_rings: i32,
        wanted: impl Fn(GridPos) -> bool,
    ) -> Option<GridPos> {
        for r in 1..=max_rings {
            let mut best: Option<(i32, GridPos)> = None;
            for dz in -r..=r {
                for dx in -r..=r {
                    if dx.abs() != r && dz.abs() != r {
                        continue;
                    }
                    let p = GridPos::new(pos.x + dx, pos.y, pos.z + dz);
                    let d = dx * dx + dz * dz;
                    if best.is_none_or(|(bd, _)| d < bd) && wanted(p) {
                        best = Some((d, p));
                    }
                }
            }
            if let Some((_, p)) = best {
                return Some(p);
            }
        }
        None
    }

    /// A* Pathfinding Function
    ///
    /// Returns the world-space centre of every cell to step onto, in order. The start cell
    /// is **excluded** and the destination cell is the last element; when both positions
    /// fall in the same cell the result is `Some` with an empty vector.
    ///
    /// The search stays inside the layer (`GridPos::y`) of `start_world`, because
    /// [`NavGrid::neighbors`] never changes the layer. A destination whose Y floors to a
    /// different layer is therefore unreachable and yields `None`.
    ///
    /// Step costs are integers — 100 orthogonal, 140 diagonal (100·√2 rounded), over the speed of
    /// the ground stepped onto ([`set_speed_world`](Self::set_speed_world)) — paired with an octile
    /// heuristic over the fastest ground there is, so the route is a quickest 8-connected path under
    /// that cost model (a shortest one where all the ground is plain). The search state is dense per-cell arrays reused across queries on the
    /// thread (an increment invalidates them), and each cell's `obstacles` lookup is made once
    /// per query: a long route on a cluttered 200×200 grid takes ~210 µs, where the HashMap
    /// search it replaced took ~726 µs for the same route. The waypoints are raw cell centres: no string-pulling or smoothing is
    /// applied, and the path is not clamped to the grid bounds any tighter than
    /// [`NavGrid::is_walkable`] already does.
    ///
    /// A start in a blocked cell searches from the nearest open cell instead, within
    /// [`START_SNAP_CELLS`](Self::START_SNAP_CELLS), and the route begins there: an agent a wall was
    /// placed on, or a crowd pushed into one, is led out.
    ///
    /// Returns `None` when the destination cell is blocked or out of bounds, when the start is and no
    /// open cell lies near it, when no connected route exists, or when the search exceeds its hard cap of 25 000 queue
    /// POPS — the cap makes a huge or heavily fragmented map fail fast instead of stalling the
    /// frame, and is reported at warn level.
    ///
    /// Pops, not expansions: there is no decrease-key, so an improving relaxation pushes a
    /// duplicate entry (up to one per incoming neighbour) and popping an already-settled cell
    /// still spends budget. The number of DISTINCT cells reached before the cap trips can
    /// therefore be several times below 25 000 — do not size a grid against it as if it were
    /// a cell count.
    pub fn find_path(&self, start_world: Vec3, end_world: Vec3) -> Option<Vec<Vec3>> {
        self.find_path_for(start_world, end_world, None)
    }

    /// [`find_path`](Self::find_path) for an agent carrying `key`: through the gates it opens.
    pub fn find_path_for(
        &self,
        start_world: Vec3,
        end_world: Vec3,
        key: Option<u32>,
    ) -> Option<Vec<Vec3>> {
        self.find_path_as(start_world, end_world, Mover::land(key))
    }

    /// [`find_path`](Self::find_path) for `who`: over the ground its [`Travel`] crosses — a boat's
    /// route keeps to the water deep enough for it — and through the gates it opens.
    #[tracing::instrument(skip_all, name = "navgrid_find_path")]
    pub fn find_path_as(
        &self,
        start_world: Vec3,
        end_world: Vec3,
        who: Mover,
    ) -> Option<Vec<Vec3>> {
        let start = self.world_to_grid(start_world);
        let end = self.world_to_grid(end_world);
        // From inside a blocked cell, from the nearest open one. Until 2026-11-22 there was no route
        // at all: in `karinca` the ants a wall was put down on failed every search while it stood,
        // walking straight through it, with a warning on every frame.
        let start = if self.walkable_as(start, who) {
            start
        } else {
            self.nearest_walkable_as(start, Self::START_SNAP_CELLS, who)
                .unwrap_or(start)
        };

        if !self.walkable_as(end, who) || !self.walkable_as(start, who) {
            tracing::debug!(
                start = ?start,
                end = ?end,
                start_walkable = self.walkable_as(start, who),
                end_walkable = self.walkable_as(end, who),
                "[AI] Pathfinding erken çıkış: başlangıç/hedef yürünebilir değil"
            );
            return None;
        }
        if start.y != end.y {
            // `neighbors` never changes the layer: a destination on another one is unreachable.
            return None;
        }
        if self.known_apart(start, end, who) {
            return None;
        }

        // The search state lives in dense per-cell arrays (one layer: `x + z·width`), reused
        // across queries and invalidated by a stamp rather than cleared — it was three HashMaps
        // filled per query, and a long query on a cluttered 200×200 grid took 726 µs.
        SCRATCH.with(|scratch| {
            let mut scratch = scratch.borrow_mut();
            let cells = (self.width as usize) * (self.height as usize);
            let stamp = scratch.begin(cells);
            let width = self.width;
            let index = |p: GridPos| (p.x + p.z * width) as usize;
            let layer = start.y;
            let at = |i: usize| GridPos::new(i as i32 % width, layer, i as i32 / width);

            let mut open_set = BinaryHeap::new();
            open_set.push(AStarNode { pos: start, cost: 0 });
            scratch.set_g(index(start), 0, u32::MAX, stamp);

            let max_iterations = 25_000usize;
            let mut iterations = 0usize;
            let mut ran_out = true;
            while let Some(current_node) = open_set.pop() {
                iterations += 1;
                if iterations > max_iterations {
                    tracing::warn!(
                        iterations,
                        max_iterations,
                        start = ?start,
                        end = ?end,
                        "[AI] Pathfinding iterasyon limiti aşıldı — ulaşılamaz/çok uzak rota, yol yok"
                    );
                    ran_out = false;
                    break;
                }
                let current = current_node.pos;
                let ci = index(current);
                if !scratch.close(ci, stamp) {
                    continue;
                }

                if current == end {
                    let mut path = Vec::new();
                    let mut curr = ci;
                    let first = index(start);
                    while curr != first {
                        path.push(self.grid_to_world(at(curr)));
                        match scratch.from(curr, stamp) {
                            Some(p) => curr = p,
                            None => break,
                        }
                    }
                    path.reverse();
                    tracing::debug!(path_len = path.len(), iterations, "[AI] Pathfinding yol buldu");
                    return Some(path);
                }

                let curr_g = scratch.g(ci, stamp);
                // `neighbors`' cells in its order, with each cell's walkability looked up in
                // `obstacles` once per query rather than once per time it is asked.
                let mut walk = |p: GridPos| -> bool {
                    if p.x < 0 || p.x >= self.width || p.z < 0 || p.z >= self.height {
                        return false;
                    }
                    let i = index(p);
                    if let Some(known) = scratch.walkable(i, stamp) {
                        return known;
                    }
                    let free = self.walkable_as(p, who);
                    scratch.set_walkable(i, free, stamp);
                    free
                };
                let mut next = [current; 8];
                let mut count = 0;
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let n = GridPos::new(current.x + dx, layer, current.z + dz);
                    if walk(n) {
                        next[count] = n;
                        count += 1;
                    }
                }
                for (dx, dz) in [(1, 1), (-1, -1), (-1, 1), (1, -1)] {
                    let n = GridPos::new(current.x + dx, layer, current.z + dz);
                    if walk(n)
                        && walk(GridPos::new(current.x + dx, layer, current.z))
                        && walk(GridPos::new(current.x, layer, current.z + dz))
                    {
                        next[count] = n;
                        count += 1;
                    }
                }
                for &neighbor in &next[..count] {
                    let tentative_g = curr_g + self.step_cost(current, neighbor);
                    let ni = index(neighbor);
                    if tentative_g < scratch.g(ni, stamp) {
                        scratch.set_g(ni, tentative_g, ci as u32, stamp);
                        open_set.push(AStarNode { pos: neighbor, cost: tentative_g + heuristic(neighbor, end, self.fastest) });
                    }
                }
            }

            tracing::debug!(
                iterations,
                start = ?start,
                end = ?end,
                "[AI] Pathfinding yol bulamadı (açık liste tükendi)"
            );
            if ran_out {
                self.keep_island(start, who, |i| scratch.closed[i] == stamp);
            }
            None
        })
    }

    /// [`find_path`](Self::find_path), **straightened**: each waypoint the route can skip in a
    /// straight, unobstructed line is dropped (see [`smooth_path`](Self::smooth_path)), and it
    /// ends at `end_world` itself rather than at its cell's centre. What a walking agent wants —
    /// [`NavAgent`](crate::NavAgent) routes come from here.
    ///
    /// The end is safe to walk to: a route exists only when `end_world`'s cell is open, and the
    /// point lies inside it. Until 2026-11-29 the route ended on the cell centre, so an agent
    /// stopped up to half a cell's diagonal from where it was sent — 1.4 m on a 2 m grid — and a
    /// strategy game's worker sent to a door or a tree stopped short of it.
    pub fn find_smooth_path(&self, start_world: Vec3, end_world: Vec3) -> Option<Vec<Vec3>> {
        self.find_smooth_path_for(start_world, end_world, None)
    }

    /// [`find_smooth_path`](Self::find_smooth_path) for an agent carrying `key`.
    pub fn find_smooth_path_for(
        &self,
        start_world: Vec3,
        end_world: Vec3,
        key: Option<u32>,
    ) -> Option<Vec<Vec3>> {
        self.find_smooth_path_as(start_world, end_world, Mover::land(key))
    }

    /// [`find_smooth_path`](Self::find_smooth_path) for `who` (see [`find_path_as`](Self::find_path_as)).
    pub fn find_smooth_path_as(
        &self,
        start_world: Vec3,
        end_world: Vec3,
        who: Mover,
    ) -> Option<Vec<Vec3>> {
        let mut raw = self.find_path_as(start_world, end_world, who)?;
        if let Some(last) = raw.last_mut() {
            // Keep the layer's height; the point on the ground is the one asked for.
            *last = self.on_layer_of(end_world, *last);
        }
        Some(self.smooth_path_as(start_world, &raw, self.cell_size * 0.3, who))
    }

    /// Drops the waypoints of `path` that a straight line can skip: from where the walker is
    /// (`from`, then each kept waypoint) it reaches as far along the route as it can see, and
    /// keeps only that point. "Can see" means every point along the line — and along two lines
    /// beside it, `clearance` metres to either side — is in a walkable cell, so a straightened
    /// route keeps that much room from the walls it passes.
    ///
    /// On a grid with fast ground ([`set_speed_world`](Self::set_speed_world)) a line is also
    /// taken only when it is no slower than the stretch of route it replaces, so a route that went
    /// out of its way for a road keeps to the road. Until 2026-11-30 the straightening looked at
    /// walls alone and cut every such detour short: a worker sent 100 m along a road two metres
    /// off its straight line walked beside it, as slow as with no road (Sovereignty's measure).
    ///
    /// **Why it exists.** Routes were raw 8-connected cell centres, so an agent sent anywhere
    /// but along a row, a column or an exact diagonal walked a staircase: from (0.5, 0.5) to
    /// (9.5, 3.5) on an open grid that is 9 waypoints and 10.3 m, where the straight line is one
    /// waypoint and 9.5 m.
    pub fn smooth_path(&self, from: Vec3, path: &[Vec3], clearance: f32) -> Vec<Vec3> {
        self.smooth_path_for(from, path, clearance, None)
    }

    /// [`smooth_path`](Self::smooth_path) for an agent carrying `key`: a gate it opens is seen
    /// through.
    pub fn smooth_path_for(
        &self,
        from: Vec3,
        path: &[Vec3],
        clearance: f32,
        key: Option<u32>,
    ) -> Vec<Vec3> {
        self.smooth_path_as(from, path, clearance, Mover::land(key))
    }

    /// [`smooth_path`](Self::smooth_path) for `who`: a line is clear when every cell it crosses is
    /// one `who` can be on.
    pub fn smooth_path_as(
        &self,
        from: Vec3,
        path: &[Vec3],
        clearance: f32,
        who: Mover,
    ) -> Vec<Vec3> {
        // Only the corners can be kept: a waypoint in the middle of a straight run is skipped by
        // any line that reaches the run's end. Dropping them first leaves the line-of-sight scan
        // a handful of candidates instead of every cell centre (measured, 1000 routes on a
        // cluttered 100 × 100 grid: the straightening's own cost fell from ~33 µs a route to ~9).
        let path = self.corners(from, path);
        let path = &path[..];
        let timed = !self.speeds.is_empty();
        let mut out = Vec::with_capacity(path.len().min(8));
        let mut anchor = from;
        let mut i = 0;
        while i < path.len() {
            // Furthest waypoint visible from the anchor, scanning forward until the line breaks —
            // or, on fast ground, until it would be slower than the route.
            let mut reach = i;
            // The route's time from the anchor to `path[reach]`.
            let mut route = if timed {
                self.line_time(anchor, path[i])
            } else {
                0.0
            };
            while reach + 1 < path.len()
                && self.line_is_clear_as(anchor, path[reach + 1], clearance, who)
            {
                if timed {
                    let further = route + self.line_time(path[reach], path[reach + 1]);
                    if self.line_time(anchor, path[reach + 1]) > further * 1.001 + 1e-4 {
                        break;
                    }
                    route = further;
                }
                reach += 1;
            }
            out.push(path[reach]);
            anchor = path[reach];
            i = reach + 1;
        }
        out
    }

    /// How long the straight segment `a`→`b` takes at unit speed over this grid's ground: its
    /// length, each quarter cell of it over the speed of the cell it lies in.
    fn line_time(&self, a: Vec3, b: Vec3) -> f32 {
        // In the grid's frame, where the plane is XZ; each sample goes back to the world.
        let (a, b) = (self.frame(a), self.frame(b));
        let d = Vec3::new(b.x - a.x, 0.0, b.z - a.z);
        let len = d.length();
        if len < 1e-6 {
            return 0.0;
        }
        let samples = (len / (self.cell_size * 0.25)).ceil().max(1.0) as usize;
        let piece = len / samples as f32;
        (0..samples)
            .map(|k| {
                let at = a + d * ((k as f32 + 0.5) / samples as f32);
                piece / self.speed_at_world(self.frame(at))
            })
            .sum()
    }

    /// `path` without the waypoints where it carries straight on — each kept one is where the
    /// direction changes, plus the last.
    fn corners(&self, from: Vec3, path: &[Vec3]) -> Vec<Vec3> {
        let mut out: Vec<Vec3> = Vec::with_capacity(path.len());
        let mut prev = from;
        for (i, &p) in path.iter().enumerate() {
            let next = path.get(i + 1);
            let straight = next.is_some_and(|n| {
                let (d0, d1) = (self.frame(p - prev), self.frame(*n - p));
                (d0.x * d1.z - d0.z * d1.x).abs() < 1e-4 && d0.x * d1.x + d0.z * d1.z > 0.0
            });
            if !straight {
                out.push(p);
            }
            prev = p;
        }
        out
    }

    /// Whether the straight segment `a`→`b`, and the two parallel to it `clearance` metres to each
    /// side, cross only walkable cells (sampled every quarter cell, in `a`'s layer).
    /// For `who`: a gate it opens is seen through, ground it cannot cross is not.
    pub(crate) fn line_is_clear_as(&self, a: Vec3, b: Vec3, clearance: f32, who: Mover) -> bool {
        // In the grid's frame, where the plane is XZ; each sample goes back to the world.
        let (a, b) = (self.frame(a), self.frame(b));
        let d = Vec3::new(b.x - a.x, 0.0, b.z - a.z);
        let len = d.length();
        if len < 1e-6 {
            return true;
        }
        let side = Vec3::new(-d.z, 0.0, d.x) / len * clearance;
        let samples = (len / (self.cell_size * 0.25)).ceil() as usize;
        (0..=samples).all(|k| {
            let p = a + d * (k as f32 / samples as f32);
            [Vec3::ZERO, side, -side].iter().all(|o| {
                self.walkable_as(
                    self.world_to_grid(self.frame(Vec3::new(p.x + o.x, a.y, p.z + o.z))),
                    who,
                )
            })
        })
    }

    /// The HashMap A* `find_path` replaced, kept to prove the dense one returns the same routes.
    #[cfg(test)]
    pub(crate) fn find_path_reference(
        &self,
        start_world: Vec3,
        end_world: Vec3,
    ) -> Option<Vec<Vec3>> {
        let start = self.world_to_grid(start_world);
        let end = self.world_to_grid(end_world);

        if !self.is_walkable(end) || !self.is_walkable(start) {
            // Beklenen sorgu sonucu (hedef/başlangıç duvar içinde ya da sınır dışı) — çağıran
            // None'ı ele alır, ama sessiz dönmek yerine sebebi göster.
            tracing::debug!(
                start = ?start,
                end = ?end,
                start_walkable = self.is_walkable(start),
                end_walkable = self.is_walkable(end),
                "[AI] Pathfinding erken çıkış: başlangıç/hedef yürünebilir değil"
            );
            return None; // Hedef duvar içinde
        }

        let mut open_set = BinaryHeap::new();
        let mut came_from: std::collections::HashMap<GridPos, GridPos> =
            std::collections::HashMap::new();
        let mut g_score: std::collections::HashMap<GridPos, u32> = std::collections::HashMap::new();
        let mut closed_set: HashSet<GridPos> = HashSet::new();

        open_set.push(AStarNode {
            pos: start,
            cost: 0,
        });
        g_score.insert(start, 0);

        let max_iterations = 25_000usize;

        let mut iterations = 0usize;
        while let Some(current_node) = open_set.pop() {
            iterations += 1;
            if iterations > max_iterations {
                // Kurtarılabilir: yol döndürülmez, ajan hareketsiz kalır. Ama gerçek bir
                // sorunu (çok büyük/parçalı harita, ulaşılamaz hedef) gizleyebilir → warn!.
                tracing::warn!(
                    iterations,
                    max_iterations,
                    start = ?start,
                    end = ?end,
                    "[AI] Pathfinding iterasyon limiti aşıldı — ulaşılamaz/çok uzak rota, yol yok"
                );
                break;
            }

            let current = current_node.pos;

            if closed_set.contains(&current) {
                continue;
            }
            closed_set.insert(current);

            if current == end {
                // Yolu Geri İzle
                let mut path = Vec::new();
                let mut curr = end;
                while curr != start {
                    path.push(self.grid_to_world(curr));
                    curr = match came_from.get(&curr) {
                        Some(p) => *p,
                        None => break,
                    };
                }
                path.reverse();
                tracing::debug!(
                    path_len = path.len(),
                    iterations,
                    "[AI] Pathfinding yol buldu"
                );
                return Some(path);
            }

            let curr_g = *g_score.get(&current).unwrap_or(&u32::MAX);

            for neighbor in self.neighbors(current) {
                let tentative_g = curr_g + self.step_cost(current, neighbor);

                if tentative_g < *g_score.get(&neighbor).unwrap_or(&u32::MAX) {
                    came_from.insert(neighbor, current);
                    g_score.insert(neighbor, tentative_g);

                    let f_score = tentative_g + heuristic(neighbor, end, self.fastest);
                    open_set.push(AStarNode {
                        pos: neighbor,
                        cost: f_score,
                    });
                }
            }
        }

        // Açık liste tükendi: bağlı bir yol yok. Beklenen sorgu sonucu → debug!.
        tracing::debug!(
            iterations,
            start = ?start,
            end = ?end,
            "[AI] Pathfinding yol bulamadı (açık liste tükendi)"
        );
        None // Yol bulunamadı
    }
}

#[cfg(test)]
mod tests {
    /// **What failed searches leave behind never changes an answer**: on cluttered grids cut into
    /// pockets, for walkers with and without a gate's key, a grid asked many times over says what a
    /// fresh one says each time — while walls open and close, through the methods and by hand.
    #[test]
    fn a_grid_that_remembers_answers_as_a_fresh_one() {
        let mut random = 12345u64;
        let mut next = |n: u64| {
            random = random
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (random >> 33) % n
        };
        let at = |x: u64, z: u64| Vec3::new(x as f32 + 0.5, 0.0, z as f32 + 0.5);
        let (mut none, mut remembered) = (0, 0);
        for _ in 0..6 {
            let mut grid = NavGrid::new(1.0, 24, 24);
            for _ in 0..230 {
                grid.add_obstacle_world(at(next(24), next(24)));
            }
            for _ in 0..25 {
                grid.set_gate_world(at(next(24), next(24)), Some(7));
            }
            for step in 0..400 {
                if step % 40 == 39 {
                    let (x, z) = (next(24), next(24));
                    match next(3) {
                        0 => grid.add_obstacle_world(at(x, z)),
                        1 => grid.remove_obstacle_world(at(x, z)),
                        _ => {
                            let cell = grid.world_to_grid(at(x, z));
                            grid.obstacles.remove(&cell);
                        }
                    }
                }
                let who = Mover::land([None, Some(7)][next(2) as usize]);
                let (from, to) = (at(next(24), next(24)), at(next(24), next(24)));
                let mut fresh = NavGrid::new(1.0, 24, 24);
                fresh.obstacles = grid.obstacles.clone();
                fresh.gates = grid.gates.clone();
                let (start, end) = (grid.world_to_grid(from), grid.world_to_grid(to));
                if grid.walkable_as(start, who) && grid.walkable_as(end, who) {
                    remembered += usize::from(grid.known_apart(start, end, who));
                }
                let says = grid.find_path_as(from, to, who);
                assert_eq!(says, fresh.find_path_as(from, to, who), "{from} to {to}");
                none += usize::from(says.is_none());
            }
        }
        assert!(
            none > 200 && remembered > 100,
            "{none} without a route, {remembered} known"
        );
    }

    /// The log hears of the first failure at once, then of the rest together.
    #[test]
    fn failures_are_told_together() {
        let mut failures = RouteFailures::default();
        assert_eq!(failures.count(0, 0.1), None);
        assert_eq!(failures.count(3, 0.1), Some(3), "the first at once");
        let told: Vec<u32> = (0..250).filter_map(|_| failures.count(2, 0.1)).collect();
        assert_eq!(told.len(), 2, "25 seconds: {told:?}");
        assert!(told.iter().all(|&n| (198..=202).contains(&n)), "{told:?}");
    }

    use super::*;

    /// An agent a wall was put down on still finds its way: the search starts from the nearest
    /// open cell, and the route's first waypoint is that cell, out of the wall. It had no route.
    #[test]
    fn a_start_inside_an_obstacle_searches_from_the_nearest_open_cell() {
        let mut grid = NavGrid::new(1.0, 12, 12);
        grid.needs_rebuild = false;
        for z in 2..10 {
            grid.add_obstacle_world(Vec3::new(5.5, 0.0, z as f32 + 0.5));
        }
        let inside = Vec3::new(5.5, 0.0, 5.5);
        assert!(!grid.is_walkable(grid.world_to_grid(inside)));
        let path = grid
            .find_path(inside, Vec3::new(10.5, 0.0, 5.5))
            .expect("a route out of the wall");
        let first = grid.world_to_grid(path[0]);
        assert!(
            grid.is_walkable(first),
            "the route starts in the wall: {first:?}"
        );
        assert!(
            (first.x - 5).abs() <= 1 && (first.z - 5).abs() <= 1,
            "the route does not start next to the agent: {first:?}"
        );
        // Enclosed beyond the snap: still no route, rather than a jump across the map.
        let mut sealed = NavGrid::new(1.0, 20, 20);
        sealed.needs_rebuild = false;
        for x in 0..20i32 {
            for z in 0..20i32 {
                if (x - 10).abs() <= NavGrid::START_SNAP_CELLS + 1
                    && (z - 10).abs() <= NavGrid::START_SNAP_CELLS + 1
                {
                    sealed.add_obstacle_world(Vec3::new(x as f32 + 0.5, 0.0, z as f32 + 0.5));
                }
            }
        }
        assert!(sealed
            .find_path(Vec3::new(10.5, 0.0, 10.5), Vec3::new(0.5, 0.0, 0.5))
            .is_none());
    }

    /// The dense-array A* returns exactly the HashMap A*'s routes — same cells, same order, same
    /// failures — on cluttered grids, with a query to the same cell, one into a wall, one off the
    /// grid, and one to another layer, and with the scratch reused across all of them.
    #[test]
    fn the_dense_search_finds_the_routes_the_hashmap_search_found() {
        use gizmo_math::Rng;
        let mut rng = Rng::new(11);
        let mut compared = 0;
        for density in [0.0f32, 0.15, 0.3] {
            let mut g = NavGrid::centred_on(1.0, 64, 48, Vec3::ZERO);
            g.needs_rebuild = false;
            for _ in 0..((64.0 * 48.0 * density) as usize) {
                g.add_obstacle_world(Vec3::new(
                    rng.range(-32.0..32.0),
                    0.0,
                    rng.range(-24.0..24.0),
                ));
            }
            let mut queries: Vec<(Vec3, Vec3)> = (0..120)
                .map(|_| {
                    (
                        Vec3::new(rng.range(-32.0..32.0), 0.0, rng.range(-24.0..24.0)),
                        Vec3::new(rng.range(-32.0..32.0), 0.0, rng.range(-24.0..24.0)),
                    )
                })
                .collect();
            queries.push((Vec3::new(1.2, 0.0, 1.2), Vec3::new(1.7, 0.0, 1.4)));
            queries.push((Vec3::ZERO, Vec3::new(500.0, 0.0, 0.0)));
            queries.push((Vec3::ZERO, Vec3::new(5.0, 3.0, 5.0)));
            for (a, b) in queries {
                // The reference has no start snap: it is handed the cell the search starts from.
                let start = g.world_to_grid(a);
                let from = if g.is_walkable(start) {
                    a
                } else {
                    g.nearest_walkable(start, NavGrid::START_SNAP_CELLS)
                        .map_or(a, |p| g.grid_to_world(p))
                };
                assert_eq!(
                    g.find_path(a, b),
                    g.find_path_reference(from, b),
                    "{a:?} → {b:?} at density {density}"
                );
                compared += 1;
            }
        }
        assert_eq!(compared, 369);
    }

    use gizmo_physics_core::components::Collider;
    use gizmo_physics_core::components::Transform as PhysTransform;
    use gizmo_physics_core::BodyHandle;
    use gizmo_physics_rigid::components::{RigidBody, Velocity};
    use gizmo_physics_rigid::world::PhysicsWorld;

    /// A physics world holding one static body with `collider` at `pos`.
    fn static_world(collider: Collider, pos: Vec3) -> PhysicsWorld {
        let mut physics = PhysicsWorld::new();
        physics.add_body(
            BodyHandle::from_id(1),
            RigidBody::new_static(),
            PhysTransform::new(pos),
            Velocity::default(),
            collider,
        );
        physics
    }

    // cell_size 1.0 → cell (x,z) center is world (x+0.5, y+0.5, z+0.5).
    fn center(x: i32, z: i32) -> Vec3 {
        Vec3::new(x as f32 + 0.5, 0.5, z as f32 + 0.5)
    }

    // Verify a returned path is actually walkable & connected: every waypoint is a
    // walkable cell, consecutive cells are 4/8-neighbours, and it ends at `end`.
    fn assert_valid_path(grid: &NavGrid, start: GridPos, end: GridPos, path: &[Vec3]) {
        assert!(
            !path.is_empty(),
            "path should have at least the destination"
        );
        let cells: Vec<GridPos> = path.iter().map(|w| grid.world_to_grid(*w)).collect();
        assert_eq!(
            *cells.last().unwrap(),
            end,
            "path must end at the destination"
        );
        let mut prev = start;
        for &c in &cells {
            assert!(
                grid.is_walkable(c),
                "path steps onto a non-walkable cell {c:?}"
            );
            let dx = (c.x - prev.x).abs();
            let dz = (c.z - prev.z).abs();
            assert!(
                dx <= 1 && dz <= 1 && (dx + dz) > 0,
                "path step {prev:?} -> {c:?} is not a single-cell move"
            );
            prev = c;
        }
    }

    #[test]
    fn straight_path_is_optimal_length() {
        let grid = NavGrid::new(1.0, 20, 20);
        let path = grid
            .find_path(center(0, 5), center(5, 5))
            .expect("path exists");
        // 5 cells east, no diagonals needed → exactly 5 steps (start excluded).
        assert_eq!(
            path.len(),
            5,
            "straight path should be 5 steps, got {}",
            path.len()
        );
        assert_valid_path(&grid, GridPos::new(0, 0, 5), GridPos::new(5, 0, 5), &path);
    }

    #[test]
    fn diagonal_path_is_optimal_length() {
        let grid = NavGrid::new(1.0, 20, 20);
        let path = grid
            .find_path(center(0, 0), center(5, 5))
            .expect("path exists");
        // Pure diagonal → 5 diagonal steps.
        assert_eq!(
            path.len(),
            5,
            "diagonal path should be 5 steps, got {}",
            path.len()
        );
        assert_valid_path(&grid, GridPos::new(0, 0, 0), GridPos::new(5, 0, 5), &path);
    }

    /// A route goes out of its way for fast ground: a road three times as fast, three cells off the
    /// straight line, is the quicker way and the route takes it; plain ground, it goes straight.
    #[test]
    fn a_route_goes_out_of_its_way_for_a_road() {
        let mut grid = NavGrid::new(1.0, 24, 12);
        let at = |x: i32, z: i32| Vec3::new(x as f32 + 0.5, 0.0, z as f32 + 0.5);
        let straight = grid.find_path(at(1, 5), at(22, 5)).expect("open ground");
        assert!(
            straight.iter().all(|p| (p.z - 5.5).abs() < 0.01),
            "plain ground: straight along z = 5"
        );
        for x in 0..24 {
            grid.set_speed_world(at(x, 8), 3.0);
        }
        assert_eq!(grid.speed_at_world(at(10, 8)), 3.0);
        let path = grid.find_path(at(1, 5), at(22, 5)).expect("open ground");
        assert!(
            path.iter().any(|p| (p.z - 8.5).abs() < 0.01),
            "it takes the road: {path:?}"
        );
        grid.set_speed_world(at(10, 8), 1.0);
        assert_eq!(
            grid.speed_at_world(at(10, 8)),
            1.0,
            "speed 1 is plain ground again"
        );
    }

    /// The straightened route keeps to the road the raw one took: the line straight across is clear
    /// of walls but slower, so it is not taken. On plain ground the same route straightens to one
    /// line.
    #[test]
    fn a_straightened_route_keeps_to_its_road() {
        let mut grid = NavGrid::new(1.0, 40, 12);
        let at = |x: f32, z: f32| Vec3::new(x, 0.0, z);
        let plain = grid
            .find_smooth_path(at(1.5, 3.5), at(38.5, 3.5))
            .expect("open ground");
        assert_eq!(plain.len(), 1, "plain ground: one straight line, {plain:?}");
        for x in 0..40 {
            grid.set_speed_world(at(x as f32 + 0.5, 6.5), 3.0);
        }
        let route = grid
            .find_smooth_path(at(1.5, 3.5), at(38.5, 3.5))
            .expect("open ground");
        // Where the route crosses x = 20 it is on the road (z 6..7).
        let mut prev = at(1.5, 3.5);
        let mid = route
            .iter()
            .find_map(|&p| {
                let crossed = (prev.x - 20.0) * (p.x - 20.0) <= 0.0 && (p.x - prev.x).abs() > 1e-4;
                let z = prev.z + (p.z - prev.z) * (20.0 - prev.x) / (p.x - prev.x);
                prev = p;
                crossed.then_some(z)
            })
            .expect("it crosses x = 20");
        assert!(
            (6.0..7.0).contains(&mid),
            "on the road at x = 20: z {mid}, route {route:?}"
        );
        let time = |r: &[Vec3]| {
            let mut from = at(1.5, 3.5);
            r.iter()
                .map(|&p| std::mem::replace(&mut from, p))
                .zip(r.iter())
                .map(|(a, &b)| grid.line_time(a, b))
                .sum::<f32>()
        };
        assert!(
            time(&route) < time(&plain) * 0.6,
            "the road is the quicker way: {} s against {} s",
            time(&route),
            time(&plain)
        );
    }

    #[test]
    fn path_routes_around_a_wall() {
        let mut grid = NavGrid::new(1.0, 20, 20);
        // Vertical wall at x=3 blocking z=0..=8, leaving a gap at z=9.
        for z in 0..=8 {
            grid.obstacles.insert(GridPos::new(3, 0, z));
        }
        let start = GridPos::new(1, 0, 4);
        let end = GridPos::new(6, 0, 4);
        let path = grid
            .find_path(center(1, 4), center(6, 4))
            .expect("path around wall exists");
        assert_valid_path(&grid, start, end, &path);
        // The path must never step on the wall.
        for w in &path {
            assert!(grid.world_to_grid(*w).x != 3 || grid.world_to_grid(*w).z > 8);
        }
    }

    #[test]
    fn unreachable_target_returns_none() {
        let mut grid = NavGrid::new(1.0, 20, 20);
        // Fully wall off the target cell (5,5) on all 8 sides.
        for dx in -1..=1 {
            for dz in -1..=1 {
                if dx == 0 && dz == 0 {
                    continue;
                }
                grid.obstacles.insert(GridPos::new(5 + dx, 0, 5 + dz));
            }
        }
        assert!(
            grid.find_path(center(0, 0), center(5, 5)).is_none(),
            "a fully-walled target must be unreachable"
        );
    }

    #[test]
    fn diagonal_does_not_cut_corners() {
        let mut grid = NavGrid::new(1.0, 20, 20);
        // Obstacles at (1,0) and (0,1): the diagonal (0,0)->(1,1) would clip the
        // corner between them and must be forbidden.
        grid.obstacles.insert(GridPos::new(1, 0, 0));
        grid.obstacles.insert(GridPos::new(0, 0, 1));
        let n = grid.neighbors(GridPos::new(0, 0, 0));
        assert!(
            !n.contains(&GridPos::new(1, 0, 1)),
            "diagonal move must be blocked when both flanking cells are obstacles"
        );
    }

    #[test]
    fn an_end_in_an_obstacle_returns_none_and_a_start_in_one_is_led_out() {
        let mut grid = NavGrid::new(1.0, 20, 20);
        grid.obstacles.insert(GridPos::new(5, 0, 5));
        assert!(
            grid.find_path(center(0, 0), center(5, 5)).is_none(),
            "end in wall"
        );
        // A start in a wall searches from the nearest open cell (`START_SNAP_CELLS`), and the route
        // begins there.
        let out = grid
            .find_path(center(5, 5), center(0, 0))
            .expect("a start in a wall is led out");
        assert!(
            grid.is_walkable(grid.world_to_grid(out[0])),
            "start in wall"
        );
        // Out-of-bounds target too.
        assert!(
            grid.find_path(center(0, 0), center(50, 50)).is_none(),
            "end out of bounds"
        );
    }

    /// **The floor is not an obstacle, and a rebuild that meets one must still finish.**
    ///
    /// A half-space `Plane` reports a ±10 000 m AABB — a broadphase sentinel, not geometry. The
    /// rebuild used to rasterise it: ~8·10¹² cell insertions at a 1 m cell, so this test did not
    /// fail against the old code, it never returned (measured with a timeout — see the commit).
    /// And had it returned, every cell of every layer would have been an obstacle: `find_path`
    /// returns `None` for a blocked start with no open cell near it, so a single ground plane made
    /// the whole scene unnavigable.
    #[test]
    fn a_ground_plane_does_not_swallow_the_entire_grid() {
        let physics = static_world(Collider::plane(Vec3::new(0.0, 1.0, 0.0), 0.0), Vec3::ZERO);
        let mut grid = NavGrid::new(1.0, 16, 16);
        grid.update_from_physics_world(&physics);

        assert!(
            grid.obstacles.is_empty(),
            "a half-space is the floor, not an obstacle: {} cells blocked",
            grid.obstacles.len()
        );
        assert!(
            grid.find_path(center(0, 0), center(15, 15)).is_some(),
            "the scene must still be navigable with a ground plane in it"
        );
    }

    /// A body far bigger than the grid contributes only the cells that exist.
    ///
    /// The obstacle set used to grow with the *geometry*, not with the grid — cells outside the
    /// bounds were inserted and then ignored by `is_walkable`, so the wasted work was invisible
    /// until something reported an AABB of a few kilometres.
    /// Regression (2026-11-29): a walking route ended on the destination cell's centre, not at
    /// the destination — 0.7 m off here, on a 1 m grid.
    #[test]
    fn a_smooth_route_ends_where_it_was_asked_to() {
        let grid = NavGrid::centred_on(1.0, 16, 16, Vec3::ZERO);
        let to = Vec3::new(4.1, 0.0, 2.9);
        let route = grid
            .find_smooth_path(Vec3::new(-3.5, 0.0, -3.5), to)
            .expect("open grid");
        let end = *route.last().expect("a route of more than one cell");
        assert_eq!((end.x, end.z), (to.x, to.z));
    }

    #[test]
    fn a_static_body_never_writes_a_cell_outside_the_grid() {
        let physics = static_world(Collider::box_collider(Vec3::splat(2_000.0)), Vec3::ZERO);
        let mut grid = NavGrid::new(1.0, 8, 8);
        grid.update_from_physics_world(&physics);

        let layers = (2 * NavGrid::LAYER_LIMIT + 1) as usize;
        assert!(
            grid.obstacles.len() <= 8 * 8 * layers,
            "{} cells is more than the grid can hold",
            grid.obstacles.len()
        );
        for cell in &grid.obstacles {
            assert!(
                cell.x >= 0 && cell.x < 8 && cell.z >= 0 && cell.z < 8,
                "{cell:?} is outside the grid"
            );
            assert!(
                cell.y.abs() <= NavGrid::LAYER_LIMIT,
                "{cell:?} is outside the layer window"
            );
        }
    }

    /// The grid can sit where the scene is.
    ///
    /// Without an `origin` the navigable area was the positive quadrant, so an agent at
    /// `(-10, 0, -10)` — an ordinary spot in a scene laid out around the world origin — was
    /// permanently out of bounds and `find_path` refused every query it made.
    #[test]
    fn a_placed_grid_makes_negative_coordinates_navigable() {
        let grid = NavGrid::centred_on(1.0, 40, 40, Vec3::ZERO);
        let start = Vec3::new(-10.0, 0.0, -10.0);
        let end = Vec3::new(8.0, 0.0, 6.0);

        assert!(grid.is_walkable(grid.world_to_grid(start)));
        assert!(grid.is_walkable(grid.world_to_grid(end)));
        assert!(grid.find_path(start, end).is_some());

        // The round trip still holds with an offset: a cell centre maps back to its own cell.
        let cell = grid.world_to_grid(start);
        assert_eq!(grid.world_to_grid(grid.grid_to_world(cell)), cell);

        // ...and the default grid is what the offset one is being contrasted with.
        assert!(
            !NavGrid::new(1.0, 40, 40).is_walkable(NavGrid::new(1.0, 40, 40).world_to_grid(start)),
            "an unplaced grid still starts at the world origin"
        );
    }

    /// A fitted grid covers the level it was measured from, including the parts at negative
    /// coordinates, and does not let one ground plane decide its size.
    #[test]
    fn a_fitted_grid_covers_the_static_geometry_it_measured() {
        let mut physics = static_world(
            Collider::box_collider(Vec3::splat(1.0)),
            Vec3::new(-20.0, 0.0, -20.0),
        );
        physics.add_body(
            BodyHandle::from_id(2),
            RigidBody::new_static(),
            PhysTransform::new(Vec3::new(20.0, 0.0, 20.0)),
            Velocity::default(),
            Collider::box_collider(Vec3::splat(1.0)),
        );
        physics.add_body(
            BodyHandle::from_id(3),
            RigidBody::new_static(),
            PhysTransform::new(Vec3::ZERO),
            Velocity::default(),
            Collider::plane(Vec3::new(0.0, 1.0, 0.0), 0.0),
        );

        let grid = NavGrid::fitted_to(1.0, &physics);

        assert!(
            grid.width < 100 && grid.height < 100,
            "the ±10 km plane sentinel leaked into the fit: {}×{}",
            grid.width,
            grid.height
        );
        for corner in [Vec3::new(-20.0, 0.0, -20.0), Vec3::new(20.0, 0.0, 20.0)] {
            assert!(
                grid.is_walkable(grid.world_to_grid(corner)),
                "{corner:?} is outside a grid fitted to it"
            );
        }
    }

    /// **A grid in the XY plane finds the routes an XZ grid finds, on their side.** The same walls
    /// with a gap, a road and a gate, laid in XZ and in XY: raw routes, straightened routes and
    /// the cell under a point agree once Y and Z are swapped — and the XY grid's own answers are
    /// in the plane the 2D game is in, with no turning by the caller.
    #[test]
    fn a_grid_in_the_xy_plane_finds_the_same_routes_on_their_side() {
        let swap = |p: Vec3| Vec3::new(p.x, p.z, p.y);
        let build = |plane: NavPlane| {
            let on = |x: f32, z: f32| match plane {
                NavPlane::Xy => Vec3::new(x, z, 0.0),
                _ => Vec3::new(x, 0.0, z),
            };
            let mut grid = NavGrid::new(1.0, 24, 16).with_plane(plane);
            grid.origin = on(-3.0, -2.0);
            // A wall across the middle with one gap, a strip of road, and a gate nobody opens.
            for z in 0..16 {
                if z != 12 {
                    grid.add_obstacle_world(on(8.5, z as f32 - 1.5));
                }
            }
            for x in 10..20 {
                grid.set_speed_world(on(x as f32 + 0.5, 11.5), 3.0);
            }
            grid.set_gate_world(on(5.5, 10.5), Some(7));
            grid
        };
        let (flat, upright) = (build(NavPlane::Xz), build(NavPlane::Xy));
        assert_eq!(upright.plane(), NavPlane::Xy);
        let (from, to) = (Vec3::new(-1.5, 0.0, 0.5), Vec3::new(18.2, 0.0, 1.7));
        // A point and its cell, both ways round.
        assert_eq!(upright.world_to_grid(swap(to)), flat.world_to_grid(to));
        let cell = flat.world_to_grid(to);
        assert_eq!(upright.grid_to_world(cell), swap(flat.grid_to_world(cell)));
        assert_eq!(upright.world_to_grid(upright.grid_to_world(cell)), cell);

        let raw = flat.find_path(from, to).expect("there is a gap");
        let raw_xy = upright.find_path(swap(from), swap(to)).expect("a gap");
        assert_eq!(raw_xy, raw.iter().map(|p| swap(*p)).collect::<Vec<_>>());
        let smooth = flat.find_smooth_path(from, to).expect("there is a gap");
        let smooth_xy = upright
            .find_smooth_path(swap(from), swap(to))
            .expect("a gap");
        assert_eq!(
            smooth_xy,
            smooth.iter().map(|p| swap(*p)).collect::<Vec<_>>()
        );
        // It is a route in XY: it never leaves z = the layer's middle, it goes through the gap
        // (y ≈ 10.5), and it ends on the point asked for.
        assert!(
            smooth_xy.iter().all(|p| (p.z - 0.5).abs() < 1e-5),
            "{smooth_xy:?}"
        );
        assert!(smooth_xy.len() >= 2 && smooth_xy.len() < raw_xy.len());
        assert!(raw_xy
            .iter()
            .any(|p| (p.x - 8.5).abs() < 0.01 && (p.y - 10.5).abs() < 0.01));
        let end = smooth_xy.last().unwrap();
        assert!(
            (end.x - 18.2).abs() < 1e-5 && (end.y - 1.7).abs() < 1e-5,
            "{end:?}"
        );
        // A flow field's route too.
        let field = crate::flow::FlowField::build(&upright, swap(to)).expect("the goal is open");
        let flowed = field.route(&upright, swap(from), swap(to)).expect("a gap");
        let flat_field = crate::flow::FlowField::build(&flat, to).expect("the goal is open");
        let flat_flowed = flat_field.route(&flat, from, to).expect("a gap");
        assert_eq!(
            flowed,
            flat_flowed.iter().map(|p| swap(*p)).collect::<Vec<_>>()
        );

        // Centring it works in its plane.
        let mut centred = NavGrid::new(2.0, 10, 6).with_plane(NavPlane::Xy);
        centred.centre_on(Vec3::new(4.0, -7.0, 9.0));
        assert_eq!(centred.origin, Vec3::new(-6.0, -13.0, 0.0));
    }

    /// **An XY grid reads the physics world in its plane**: fitted to static geometry spread in X
    /// and Y, and rebuilt from it, the boxes block the cells they stand in. (Fitted in XZ the same
    /// world is one cell deep and the boxes are off the grid.)
    #[test]
    fn a_grid_in_the_xy_plane_is_fitted_and_rebuilt_in_its_plane() {
        let mut physics = static_world(
            Collider::box_collider(Vec3::splat(0.5)),
            Vec3::new(-10.0, -6.0, 0.0),
        );
        physics.add_body(
            BodyHandle::from_id(2),
            RigidBody::new_static(),
            PhysTransform::new(Vec3::new(10.0, 14.0, 0.0)),
            Velocity::default(),
            Collider::box_collider(Vec3::splat(0.5)),
        );
        let mut grid = NavGrid::fitted_on(NavPlane::Xy, 1.0, &physics);
        let pad = 2 * NavGrid::FIT_PADDING_CELLS;
        assert_eq!((grid.width, grid.height), (21 + pad, 21 + pad));
        assert_eq!(
            grid.origin.z, 0.0,
            "the layer axis stays at the world's zero"
        );
        grid.update_from_physics_world(&physics);
        for (at, blocked) in [
            (Vec3::new(-10.0, -6.0, 0.0), true),
            (Vec3::new(10.0, 14.0, 0.0), true),
            (Vec3::new(0.0, 4.0, 0.0), false),
            (Vec3::new(10.0, -6.0, 0.0), false),
        ] {
            assert_eq!(
                !grid.is_walkable(grid.world_to_grid(at)),
                blocked,
                "the cell at {at:?}"
            );
        }
        let route = grid
            .find_smooth_path(Vec3::new(-12.0, -6.0, 0.0), Vec3::new(-8.0, -6.0, 0.0))
            .expect("round the box");
        assert!(route.len() >= 2, "it went through the box: {route:?}");
        // The same world fitted in XZ: a strip one box deep.
        let flat = NavGrid::fitted_to(1.0, &physics);
        assert_eq!(flat.height, 1 + pad);
    }

    /// With nothing to measure, a fit still produces a usable grid rather than a 1×1 one.
    #[test]
    fn a_fit_with_no_static_geometry_falls_back_to_a_grid_around_the_origin() {
        let grid = NavGrid::fitted_to(1.0, &PhysicsWorld::new());
        assert_eq!(grid.width, NavGrid::FALLBACK_CELLS);
        assert!(grid.is_walkable(grid.world_to_grid(Vec3::ZERO)));
        assert!(grid.is_walkable(grid.world_to_grid(Vec3::new(-30.0, 0.0, -30.0))));
    }

    fn route_length(from: Vec3, path: &[Vec3]) -> f32 {
        let mut at = from;
        path.iter()
            .map(|p| {
                let d = (*p - at).length();
                at = *p;
                d
            })
            .sum()
    }

    /// On an open grid a route off the eight directions is a staircase of cell centres; the
    /// straightened one is the line itself.
    #[test]
    fn an_open_route_is_one_straight_line() {
        let grid = NavGrid::new(1.0, 12, 12);
        let (from, to) = (Vec3::new(0.5, 0.0, 0.5), Vec3::new(9.5, 0.0, 3.5));
        let raw = grid.find_path(from, to).unwrap();
        let smooth = grid.find_smooth_path(from, to).unwrap();
        eprintln!(
            "raw {} waypoints {:.2} m, smooth {} waypoints {:.2} m",
            raw.len(),
            route_length(from, &raw),
            smooth.len(),
            route_length(from, &smooth)
        );
        assert_eq!(smooth.len(), 1, "{smooth:?}");
        assert_eq!((smooth[0].x, smooth[0].z), (to.x, to.z));
        assert!(raw.len() > 5);
    }

    /// Around a wall the straightened route keeps to walkable cells with room to spare, and is
    /// shorter and simpler than the cell-by-cell one.
    #[test]
    fn a_straightened_route_still_goes_round_the_wall() {
        let mut grid = NavGrid::new(1.0, 12, 12);
        for z in 0..9 {
            grid.add_obstacle_world(Vec3::new(5.5, 0.0, z as f32 + 0.5));
        }
        let (from, to) = (Vec3::new(2.5, 0.0, 2.5), Vec3::new(8.5, 0.0, 2.5));
        let raw = grid.find_path(from, to).unwrap();
        let smooth = grid.find_smooth_path(from, to).unwrap();
        assert!(
            smooth.len() < raw.len(),
            "{} vs {} waypoints",
            smooth.len(),
            raw.len()
        );
        assert!(route_length(from, &smooth) < route_length(from, &raw) - 0.5);
        let mut at = from;
        for p in &smooth {
            for k in 0..=40 {
                let q = at + (*p - at) * (k as f32 / 40.0);
                assert!(
                    grid.is_walkable(grid.world_to_grid(q)),
                    "the route crosses a wall at {q:?}"
                );
            }
            at = *p;
        }
    }
}
