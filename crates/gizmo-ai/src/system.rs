//! ECS systems that move [`NavAgent`] entities along paths found on a [`NavGrid`].
//!
//! Both systems are meant to run once per frame, [`ai_nav_grid_rebuild_system`] before
//! [`ai_navigation_system`]. Neither takes `&mut World` — both mutate resources and components
//! through a shared `&World` reference.
//!
//! These systems write `Velocity::linear` directly instead of applying forces. While an agent
//! has a target the vertical component is forced to exactly zero at the end of every update;
//! while it has none, the whole velocity is damped toward zero.
//!
//! Navigation therefore never contributes vertical velocity of its own — but that is not the
//! same as the agent staying level. Anything else writing `Velocity::linear.y` between
//! navigation updates still moves it, gravity integration included, so a NavAgent on a
//! dynamic body does fall; it just re-zeroes each time this system runs instead of
//! accelerating. Kinematic agents are the case that stays level.

use crate::components::NavAgent;
use crate::navmesh::NavMesh;
use crate::pathfinding::{frame, NavGrid, NavPlane};
use crate::steering;
use gizmo_core::Entity;
use gizmo_core::World;
use gizmo_math::Vec3;
use gizmo_physics_core::Transform;
use gizmo_physics_rigid::components::Velocity;

/// Everything the AI subsystem does in one frame, in the one order that works.
///
/// **This is the entry point a host calls**, and it exists because there is more than one host:
/// the editor's update hook and `PlayLoop` (the ▶ button and every exported game) both need AI,
/// and a copy of "grid, then rebuild, then steer" in each of them is a contract with two
/// implementations — the shape that had already put the fight clock, the animation drivers and
/// GPU physics in only one of the two paths. The order is not free: navigation reads the grid
/// [`ai_nav_grid_rebuild_system`] fills, so the reverse plans one frame of paths against a stale
/// one, and both read agents a behaviour tree may have retargeted.
///
/// Takes `&mut World` because [`ensure_nav_grid`] may have to *create* the grid resource, which
/// the two systems below — which only mutate what already exists — do not.
///
/// Cheap on a scene with no AI in it: three empty component borrows and a resource lookup.
pub fn ai_frame(world: &mut World, dt: f32) {
    crate::behavior_tree::behavior_tree_system(world, dt);
    ensure_nav_grid(world);
    if world.get_resource::<crate::flow::FlowFields>().is_none() {
        world.insert_resource(crate::flow::FlowFields::default());
    }
    ai_nav_grid_rebuild_system(world, dt);
    ai_navigation_system(world, dt);
}

/// Gives the world a [`NavGrid`] if it has agents that need one and nothing supplied it.
///
/// **Nothing in the engine ever constructed a `NavGrid`.** Not the editor, not `PlayLoop`, not a
/// scene (the resource is not serialised), and not a script — `ai::add_agent` and `ai::set_target`
/// exist, so a script could ask for navigation, but the grid those two need had no way into a
/// world at all. [`ai_navigation_system`] returns on its first line without one, so every
/// `NavAgent` ever created stood still, in the editor and in exported games alike. This is the
/// missing constructor, and it is the same call the studio's navigation-grid rebuild button makes.
///
/// Only fires when at least one [`NavAgent`] exists: a scene with no agents pays a component
/// count per frame and nothing else, and — more to the point — a grid fitted before the level's
/// geometry is loaded would be fitted to nothing.
///
/// The bounds come from [`NavGrid::fitted_to`], i.e. from the static geometry, because a
/// hard-coded default would have to guess both size *and* position: the pre-`origin` grid always
/// sat in the positive quadrant, so a scene laid out around the world origin — every demo, and
/// the editor's default scene — would have had three quarters of itself out of bounds. A world
/// with no `PhysicsWorld` at all gets the fallback grid rather than nothing, so a test (or a game
/// that steers without simulating) still navigates.
///
/// Does nothing in a world with a [`NavMesh`], whose agents walk on that, or when a grid already exists, so a game that builds its own — coarser cells, tighter
/// bounds, hand-placed obstacles — keeps it.
pub fn ensure_nav_grid(world: &mut World) {
    if world.get_resource::<NavGrid>().is_some() || world.get_resource::<NavMesh>().is_some() {
        return;
    }
    if world.query::<&NavAgent>().is_empty() {
        return;
    }

    let grid = match world.get_resource::<gizmo_physics_rigid::world::PhysicsWorld>() {
        Some(physics) => NavGrid::fitted_to(NavGrid::DEFAULT_CELL_SIZE, &physics),
        None => NavGrid::centred_on(
            NavGrid::DEFAULT_CELL_SIZE,
            NavGrid::FALLBACK_CELLS,
            NavGrid::FALLBACK_CELLS,
            gizmo_math::Vec3::ZERO,
        ),
    };
    tracing::info!(
        width = grid.width,
        height = grid.height,
        cell_size = grid.cell_size,
        "[AI] NavGrid yoktu — ajanlar için oluşturuldu"
    );
    world.insert_resource(grid);
}

/// Refills the [`NavGrid`] obstacle set from the physics world's non-dynamic colliders, but
/// only when the grid's `needs_rebuild` flag is set.
///
/// A rebuild rasterises the world-space AABB of every collider whose body type is not
/// `Dynamic` into grid cells and **replaces** the obstacle set wholesale, so any cells added
/// by hand via `NavGrid::add_obstacle_world` are discarded. It then clears `needs_rebuild`, and
/// no code in this crate ever sets that flag back to `true` — after moving, spawning or
/// deleting static geometry the owner of the scene must raise it for navigation to notice.
///
/// Does nothing when either the `NavGrid` or the `PhysicsWorld` resource is absent — a missing
/// resource means navigation is simply not in use here and is not treated as an error.
///
/// `_dt` is ignored — a rebuild does not integrate anything. Run it before
/// [`ai_navigation_system`] in the frame, otherwise agents plan one frame's worth of paths
/// against the stale grid.
pub fn ai_nav_grid_rebuild_system(world: &World, _dt: f32) {
    let grid_opt = world.get_resource_mut::<NavGrid>();
    let physics_opt = world.get_resource::<gizmo_physics_rigid::world::PhysicsWorld>();

    if let (Some(mut grid), Some(physics_world)) = (grid_opt, physics_opt) {
        if grid.needs_rebuild {
            grid.update_from_physics_world(&physics_world);
            tracing::info!(
                obstacle_count = grid.obstacles.len(),
                "[AI] NavGrid PhysicsWorld üzerinden yeniden oluşturuldu"
            );
        }
    }
}

/// How long an agent must have made no progress (stayed within 5 cm, [`NavAgent::stuck_timer`])
/// before, nearly stopped near a waypoint, it is taken as having reached it, seconds. Longer than
/// an agent at rest takes to cover those 5 cm once it sets off.
const STALL_GRACE: f32 = 0.5;

/// An agent's slot in the replan interval, `0.1..=1.0`: the golden-ratio sequence over its key
/// ([`NavAgent::with_phase_key`], else its entity id), so consecutive keys land far apart. Never 0,
/// which would replan again on the next frame.
fn replan_phase(id: u32) -> f32 {
    let frac = (id as f32 * 0.618_034).fract();
    0.1 + 0.9 * frac
}

/// How far avoidance looks first around an agent of body `radius` for its nearest neighbours, metres:
/// six of its widths, between half a metre and two — where, in a crowd, its ten nearest are.
fn near_search(radius: f32) -> f32 {
    (6.0 * radius).clamp(0.5, 2.0)
}
/// How many of the nearest neighbours avoidance weighs (RVO2's `maxNeighbors`).
const MAX_AVOIDED: usize = 10;

/// Advances every [`NavAgent`] one frame: replans its path when needed, steers it toward the
/// next waypoint and writes the result into `Velocity::linear`. `dt` is the frame time in
/// seconds.
///
/// Requires a [`NavGrid`] or a [`NavMesh`] resource; without either the system returns immediately and
/// leaves every agent's velocity untouched. Agents missing a `Transform` or a `Velocity` are skipped.
///
/// # On a `NavMesh`
///
/// **With a [`NavMesh`] in the world the agents walk on it, floor to floor**, and a grid is not looked
/// at: the target's height counts, a route goes up the stairs, a shut door
/// ([`NavMesh::set_door_open`]) sends every agent looking for another way, and agents on the floor
/// above push nobody. The vertical velocity then follows the mesh's floor, so an agent without a
/// `CharacterController` climbs too; its feet are the bottom of its `Collider`, or its origin without
/// one. What belongs to a grid — water, road speeds, gates, flow fields — the mesh does not have, and
/// its [links](crate::navmesh::NavLink) the game crosses itself.
///
/// # A `CharacterController`
///
/// decides its own velocity from what it is asked for, so an agent that has one is steered through its
/// `target_velocity`, on either ground, while it has a target.
///
/// Per agent, in order:
///
/// - **No target.** The linear velocity is damped by `1 - min(dt * 5, 1)` and the state becomes
///   `Idle`. The clamp means a frame of 0.2 s or longer zeroes the velocity outright rather than
///   reversing it.
/// - **Stuck detection.** While the agent stays within 0.05 m of the last position where it was
///   seen to move, `stuck_timer` accumulates `dt`; past 2 s the state becomes `Stuck` and the
///   path is cleared, which forces a replan on the same frame. The target is kept, so a stuck
///   agent keeps retrying rather than giving up.
/// - **Planar projection.** The target is flattened onto the agent's current Y before
///   pathfinding, so a target's height is ignored and agents only ever navigate in the XZ plane.
/// - **Replan** when the path is exhausted, `recalc.timer` has run out (it is reset to
///   `recalc.interval` seconds), the target has moved more than 2 m from the last planned one,
///   a wall moved, or nothing has been planned yet. After one of those *forced* replans the timer
///   is set to the agent's own slot of the interval (10–100 % of it, by id), so a crowd that was
///   spawned or ordered together plans together once and then spreads its replans out — it used to
///   replan on one frame every interval (1000 agents: 58 ms every 30th frame, 0.27 ms between).
///   The forced frame itself is still one spike: 56 ms for 1000 agents ordered at once.
/// - **A target inside an obstacle** — a building clicked, a tree — is routed to the open cell
///   nearest it, within [`TARGET_SNAP_CELLS`]: the agent walks up to the obstacle and stops there,
///   arrived. If `NavGrid::find_path` still finds nothing — outside the grid, or unreachable — the
///   path is cleared and the agent falls back to steering straight at the target with no obstacle
///   awareness at all, rather than stopping.
/// - **Steering.** A desired velocity: [`crate::steering::arrive_velocity`] for the final waypoint
///   (slowing radius `2 * arrival_radius`), [`crate::steering::seek_velocity`] for the others, plus
///   [`crate::steering::separation_velocity`] away from other agents times the agent's
///   `separation_weight`, the sum no faster than `max_speed`. A waypoint counts as reached within
///   `arrival_radius`, or within `2.5 * arrival_radius` once the agent has nearly stopped and made
///   no progress for half a second — what frees agents wedged in a crowd or against geometry.
/// - **Integration.** The velocity turns toward the desired one by at most
///   `steering_force * dt` ([`crate::steering::approach`]): `steering_force` is the agent's
///   acceleration limit, m/s². Avoidance then adjusts it, and the vertical component is forced to
///   zero. On finishing the path the target is cleared and the state becomes `Reached`.
///
/// Neighbours come from XZ buckets as wide as the largest [`NavAgent::separation_radius`], within
/// each agent's own radius, pushed with its [`NavAgent::separation_weight`] — linear in the agent
/// count where it used to scan every pair (1000 / 2000 agents: 13.1 / 53.2 ms a frame before,
/// 0.29 / 0.58 ms after, steering only). The neighbours are summed in agent order, so the result
/// is bit-identical to the scan. One agent with a huge radius widens every bucket and brings the
/// scan back.
///
/// # Aliasing
///
/// This takes `&World` but mutates `NavAgent` and `Velocity` through unchecked borrows, so the
/// compiler cannot catch a conflict. It must not run concurrently with any other system that
/// touches those two component types mutably.
#[tracing::instrument(skip_all, name = "ai_navigation_system")]
pub fn ai_navigation_system(world: &World, dt: f32) {
    let mut mesh_guard = world.get_resource_mut::<NavMesh>();
    let mut grid_guard = match mesh_guard {
        Some(_) => None,
        None => world.get_resource_mut::<NavGrid>(),
    };
    // A wall placed or removed since the last frame, or a door: every route may be wrong now.
    let (grid_changed, mut failures) = match (&mut mesh_guard, &mut grid_guard) {
        (Some(mesh), _) => (mesh.take_change(), std::mem::take(&mut mesh.failures)),
        (_, Some(grid)) => (grid.take_change(), std::mem::take(&mut grid.failures)),
        _ => {
            tracing::trace!("[AI] NavGrid resource yok, navigasyon atlanıyor");
            return;
        }
    };
    let mesh = mesh_guard.as_deref();
    let grid = grid_guard.as_deref();
    // **The agents are steered on the grid's plane**, in its frame: X across, Z along, Y the layer.
    // What comes in from the world is turned into it (`flat`), what goes out is turned back, and the
    // same swap does both. On XZ, and on a mesh, it changes nothing.
    let plane = grid.map_or(NavPlane::Xz, |g| g.plane());
    let flat = |v: Vec3| frame(plane, v);

    // Buckets as wide as the widest separation, and no wider than the first avoidance search: a
    // bucket the size of a whole reach puts a crowd in nine of them.
    let (agent_entities, cell): (Vec<Entity>, f32) = {
        let agents = world.query::<(Entity, &NavAgent)>();
        let widest = agents
            .iter()
            .map(|(_, a)| a.separation_radius.max(reach(a).min(near_search(a.radius))))
            .fold(0.0f32, f32::max);
        (
            agents.iter().map(|(entity, _)| entity).collect(),
            widest.max(0.01),
        )
    };
    let agent_count = agent_entities.len();

    // Frame-başı toplu sayaçlar — iç döngüde per-iterasyon log yerine çıkışta AGGREGATE.
    let mut tally = NavTally::default();

    // SAFETY: ai_navigation_system runs as a scheduled system; the scheduler guarantees no
    // other system mutably aliases NavAgent/Velocity while it runs. NavAgent and Velocity are
    // distinct component types, so their storages never overlap with each other either.
    let mut agents = unsafe { world.query_unchecked::<&mut NavAgent>() };
    let transforms = world.query::<&Transform>();
    // SAFETY: same argument as `agents` above — Velocity is a distinct component type from
    // both NavAgent and Transform, so this view aliases neither.
    let mut velocities = unsafe { world.query_unchecked::<&mut Velocity>() };

    // Neighbours by bucket, not by scanning every agent: positions do not change during this
    // pass (it writes velocities only), so one snapshot serves every agent. Buckets are XZ cells
    // as wide as the largest separation radius, so an agent's neighbours lie in the cells its
    // own radius overlaps. Measured, 1000 / 2000 agents: 13.1 / 53.2 ms a frame with the scan.
    let positions: Vec<Option<Vec3>> = agent_entities
        .iter()
        .map(|&id| transforms.get(id).map(|t| flat(t.position)))
        .collect();
    // What avoidance reads of the others, as the frame began: how they move, how wide they are,
    // whether they will step aside (they avoid, and have somewhere to go).
    let others: Vec<(Vec3, f32, bool)> = agent_entities
        .iter()
        .map(|&id| {
            let velocity = velocities
                .get_mut(id)
                .map_or(Vec3::ZERO, |v| flat(v.linear));
            let agent = agents.get_mut(id);
            let (radius, steps_aside) = agent.map_or((0.0, false), |a| {
                (a.radius, a.avoidance && a.target.is_some())
            });
            (velocity, radius, steps_aside)
        })
        .collect();
    let groups: Vec<Option<u32>> = agent_entities
        .iter()
        .map(|&id| agents.get_mut(id).and_then(|a| a.separation_group))
        .collect();
    // How fast the ground under each agent (`NavGrid::set_speed_world`) is for it: the ground's speed, by its road affinity.
    let terrain: Vec<f32> = positions
        .iter()
        .zip(agent_entities.iter())
        .map(|(p, &id)| {
            let ground = p
                .zip(grid)
                .map_or(1.0, |(p, grid)| grid.speed_at_world(flat(p)));
            let (affinity, bonus) = agents
                .get_mut(id)
                .map_or((1.0, 1.0), |a| (a.road_affinity, a.road_bonus));
            let on_road = if ground > 1.0 { bonus } else { 1.0 };
            ((1.0 + (ground - 1.0) * affinity) * on_road).max(0.1)
        })
        .collect();
    let moving: Vec<bool> = agent_entities
        .iter()
        .map(|&id| agents.get_mut(id).is_some_and(|a| a.target.is_some()))
        .collect();
    let afloat: Vec<bool> = agent_entities
        .iter()
        .map(|&id| agents.get_mut(id).is_some_and(|a| a.travel.is_afloat()))
        .collect();
    let storey = mesh.map_or(f32::INFINITY, |m| m.settings().agent_height);
    let crowd = Crowd::new(
        positions, others, groups, terrain, moving, afloat, cell, storey,
    );
    // How far each agent's origin is above its feet: only the mesh asks what floor it is on.
    let colliders = world.query::<&gizmo_physics_core::Collider>();
    let feet = |id: Entity, t: &Transform| {
        let below = colliders.get(id).map(|c| {
            let hull = c.compute_aabb(Vec3::ZERO, t.rotation);
            hull.min.y
        });
        Vec3::new(0.0, below.filter(|b| b.is_finite()).unwrap_or(0.0), 0.0)
    };
    // SAFETY: as for `agents` below: a component type of its own, which no other view here has.
    let mut characters = unsafe {
        world.query_unchecked::<&mut gizmo_physics_core::components::CharacterController>()
    };
    let mut nearby: Vec<usize> = Vec::new();

    // Pass 1, in agent order: stuck detection and the replan decision — everything that changes
    // an agent's state before its route is known. What it decides is a list of route requests.
    let mut requests: Vec<RouteRequest> = Vec::new();
    for (index, &agent_id) in agent_entities.iter().enumerate() {
        let (Some(t), true) = (
            transforms.get(agent_id),
            velocities.get_mut(agent_id).is_some(),
        ) else {
            continue;
        };
        let Some(mut agent) = agents.get_mut(agent_id) else {
            continue;
        };
        let Some(target_pos) = agent.target else {
            // Stall detection measures an order, from its start: an agent without one keeps no
            // count. Otherwise the time it stood still last — stopped, or stuck before it was
            // given up on — would count against the next order, which then stalled at once.
            agent.stuck_timer = 0.0;
            agent.last_agent_pos = None;
            continue;
        };
        if let Some(to) = decide_replan(
            &mut agent,
            agent_id,
            t,
            target_pos,
            dt,
            grid_changed,
            grid,
            &mut tally,
        ) {
            requests.push(RouteRequest {
                index,
                from: match mesh {
                    Some(_) => t.position + feet(agent_id, t),
                    None => t.position,
                },
                to,
                group: agent.flow_goal,
                who: agent.mover(),
            });
        }
    }

    // Pass 2: the routes, **in parallel**. Each search reads the grid and nothing else (its
    // scratch space is per thread), so the answers are what a sequential loop gives, in any
    // order. A crowd that gets a new target on one frame — spawned together, or an RTS "all of
    // you, there" — used to pay every search on one thread: measured, 1000 agents on a 100 × 100
    // grid, 44 ms that frame against a 2.9 ms median; 4000 agents, 168 ms.
    let routes = match (mesh, grid) {
        (Some(mesh), _) => search_all(&requests, |r| mesh.find_path(r.from, r.to)),
        (_, Some(grid)) => {
            let mut flows = world.get_resource_mut::<crate::flow::FlowFields>();
            find_routes(grid, flows.as_deref_mut(), &requests)
        }
        _ => return,
    };
    let mut planned: Vec<Option<Option<Vec<Vec3>>>> = vec![None; agent_entities.len()];
    for (request, route) in requests.into_iter().zip(routes) {
        planned[request.index] = Some(route);
    }

    // Pass 3, in agent order: take the route, then steer.
    for (index, &agent_id) in agent_entities.iter().enumerate() {
        let Some(t) = transforms.get(agent_id) else {
            continue;
        };
        let Some(mut v) = velocities.get_mut(agent_id) else {
            continue;
        };
        let mut agent = agents.get_mut(agent_id).unwrap();
        let (sent, fall) = (agent.target.is_some(), v.linear.y);
        let at = flat(t.position);
        v.linear = flat(v.linear);
        steer(
            &mut agent,
            &mut v,
            agent_id,
            at,
            plane,
            planned[index].take(),
            &crowd,
            index,
            &mut nearby,
            dt,
            &mut tally,
        );
        if let Some(grid) = grid {
            keep_to_its_ground(grid, agent.travel, &mut v, at, dt);
        }
        let walk = flat(Vec3::new(v.linear.x, 0.0, v.linear.z));
        v.linear = flat(v.linear);
        if let Some(mut character) = characters.get_mut(agent_id) {
            // The controller walks as it is asked and falls by itself.
            if sent {
                character.target_velocity = match agent.target {
                    Some(_) => walk,
                    None => Vec3::ZERO,
                };
                v.linear.y = fall;
            }
        } else if let (Some(mesh), true) = (mesh, dt > 0.0) {
            let below = feet(agent_id, t);
            let next = t.position + below + walk * dt;
            let step = mesh.settings().max_climb;
            if let Some(floor) = mesh.floor_under(next) {
                // Onto the floor at a step's height a tenth of a second at most: up a stair, not
                // thrown onto it.
                let most = (step * 10.0).max(1.0);
                v.linear.y = ((floor - next.y) / dt).clamp(-most, most);
            }
        }
    }

    let NavTally {
        recalc: recalc_count,
        path_found,
        path_failed,
        newly_failed,
        example,
        stuck: stuck_count,
        reached: reached_count,
    } = tally;
    // Çıkışta AGGREGATE — yalnız bir navigasyon kararı olduysa logla (sessiz frame'ler gürültü yapmasın).
    if recalc_count > 0 || stuck_count > 0 || reached_count > 0 || path_failed > 0 {
        tracing::debug!(
            agent_count,
            recalc_count,
            path_found,
            path_failed,
            stuck_count,
            reached_count,
            "[AI] Navigasyon frame'i işlendi"
        );
    }

    // Yol hesaplama başarısızlıkları gerçek bir sorunu gizleyebilir (ulaşılamaz harita,
    // hatalı hedef, bozuk NavGrid) — çıkışta toplu warn! ile yüzeye çıkar. Only the NEW ones: an
    // agent searching again, on its schedule, for a target it already could not reach was warned
    // about on every retry — `karinca --test` logged this 900 times for one ant. The retries are in
    // the debug summary above. And a target that moves is a new one every two metres, so what is new
    // is gathered, and told at most every ten seconds: a crowd after a player it could not get to wrote
    // a line on nearly every frame (`RouteFailures`).
    if let Some(failed) = failures.count(newly_failed, dt) {
        let (entity, from, target) = example.unwrap_or((0, Vec3::ZERO, Vec3::ZERO));
        tracing::warn!(
            failed,
            agent_count,
            entity,
            ?from,
            ?target,
            "[AI] Ajanlar hedeflerine yol bulamadı (son uyarıdan beri `failed` kez; örneği `entity`)"
        );
    }
    match (&mut mesh_guard, &mut grid_guard) {
        (Some(mesh), _) => mesh.failures = failures,
        (_, Some(grid)) => grid.failures = failures,
        _ => {}
    }
}

/// An agent's reach: how far it looks for neighbours, to separate from or to avoid (what it could
/// cover in its avoidance horizon, and two bodies' width).
fn reach(a: &NavAgent) -> f32 {
    let avoid = if a.avoidance {
        a.max_speed * a.time_horizon + 2.0 * a.radius
    } else {
        0.0
    };
    a.separation_radius.max(avoid)
}

/// One frame's navigation tallies, logged once at the end rather than per agent.
#[derive(Default)]
struct NavTally {
    recalc: u32,
    path_found: u32,
    path_failed: u32,
    /// Failures that are not an agent retrying a target it already could not reach.
    newly_failed: u32,
    /// One of those: the agent, where it was and where it was to go.
    example: Option<(u32, Vec3, Vec3)>,
    stuck: u32,
    reached: u32,
}

/// The crowd as the frame began, for separation and avoidance: where each agent is, what avoidance
/// reads of it, and which XZ bucket it is in.
struct Crowd {
    positions: Vec<Option<Vec3>>,
    /// How each agent moves, how wide it is, whether it will step aside (it avoids, and has
    /// somewhere to go).
    others: Vec<(Vec3, f32, bool)>,
    /// Each agent's separation group ([`NavAgent::separation_group`]).
    groups: Vec<Option<u32>>,
    /// How fast the ground under each agent is: its top speed this frame is its `max_speed` times
    /// this.
    terrain: Vec<f32>,
    /// Whether each agent has somewhere to go (a target): who an idle agent that yields makes way
    /// for.
    moving: Vec<bool>,
    /// Whether each agent is afloat ([`Travel::is_afloat`](crate::pathfinding::Travel::is_afloat)):
    /// it meets only agents that are as it is — boats boats, the rest the rest.
    afloat: Vec<bool>,
    /// Agents further apart in height than this are on different floors and do not meet.
    storey: f32,
    /// The widest agent's radius.
    widest: f32,
    buckets: std::collections::HashMap<(i32, i32), Vec<usize>>,
    cell: f32,
}

/// How near (metres between bodies) a walking agent comes before an idle one that yields steps
/// aside.
const YIELD_GAP: f32 = 0.25;

impl Crowd {
    /// The crowd, bucketed in XZ cells `cell` wide.
    #[allow(clippy::too_many_arguments)]
    fn new(
        positions: Vec<Option<Vec3>>,
        others: Vec<(Vec3, f32, bool)>,
        groups: Vec<Option<u32>>,
        terrain: Vec<f32>,
        moving: Vec<bool>,
        afloat: Vec<bool>,
        cell: f32,
        storey: f32,
    ) -> Self {
        let widest = others.iter().map(|o| o.1).fold(0.0, f32::max);
        let mut crowd = Crowd {
            positions,
            others,
            groups,
            terrain,
            moving,
            afloat,
            storey,
            widest,
            buckets: std::collections::HashMap::new(),
            cell,
        };
        for (k, p) in crowd.positions.iter().enumerate() {
            if let Some(p) = p {
                crowd.buckets.entry(crowd.key(*p)).or_default().push(k);
            }
        }
        crowd
    }

    fn key(&self, p: Vec3) -> (i32, i32) {
        (
            (p.x / self.cell).floor() as i32,
            (p.z / self.cell).floor() as i32,
        )
    }

    /// How an idle agent `index` of `radius` at `at` is pushed by the agents with somewhere to go
    /// that touch it (bodies within [`YIELD_GAP`] of each other): aside from each — away from it,
    /// less the part along the way it walks, so it is not pushed ahead down the walker's path —
    /// harder the deeper, at most a unit vector. Summed in agent order.
    fn yield_push(&self, index: usize, at: Vec3, radius: f32, nearby: &mut Vec<usize>) -> Vec3 {
        let within = radius + self.widest + YIELD_GAP;
        let (lo, hi) = (
            self.key(at - Vec3::splat(within)),
            self.key(at + Vec3::splat(within)),
        );
        nearby.clear();
        for x in lo.0..=hi.0 {
            for z in lo.1..=hi.1 {
                if let Some(bucket) = self.buckets.get(&(x, z)) {
                    nearby.extend_from_slice(bucket);
                }
            }
        }
        nearby.sort_unstable();
        let mut push = Vec3::ZERO;
        for &k in nearby.iter() {
            let (Some(p), true) = (
                self.positions[k],
                k != index && self.moving[k] && self.afloat[k] == self.afloat[index],
            ) else {
                continue;
            };
            let reach = radius + self.others[k].1 + YIELD_GAP;
            if (at.y - p.y).abs() > self.storey {
                continue;
            }
            let away = Vec3::new(at.x - p.x, 0.0, at.z - p.z);
            let d = away.length();
            if d > f32::EPSILON && d < reach {
                let walk =
                    Vec3::new(self.others[k].0.x, 0.0, self.others[k].0.z).normalize_or_zero();
                let aside = away - walk * away.dot(walk);
                // Straight in its way: either side; the one to the walker's right, the same every run.
                let aside = if aside.length() > d * 0.1 {
                    aside.normalize()
                } else {
                    Vec3::new(-walk.z, 0.0, walk.x).normalize_or(away / d)
                };
                push += aside * (1.0 - d / reach);
            }
        }
        push.clamp_length_max(1.0)
    }

    /// Agent `index`'s neighbours: the ones within its separation radius, and for avoidance the
    /// ones within its reach with their squared distances.
    fn neighbours(
        &self,
        index: usize,
        at: Vec3,
        agent: &NavAgent,
        nearby: &mut Vec<usize>,
    ) -> (Vec<Vec3>, Vec<(f32, crate::avoidance::Neighbour)>) {
        // Neighbours, for separation and for avoidance: the buckets a radius around the agent
        // overlaps, visited in agent order (sorted), so the forces sum in the same order a full scan
        // sums them. Avoidance wants the ten nearest within the agent's reach; in a crowd they are a
        // few of its own widths away, so the search starts there (`near_search`) and widens to the
        // whole reach only when it has not found ten — measured, 600 ants searching their whole 4 m
        // reach every frame: 12 ms.
        let radius = agent.separation_radius;
        let look = reach(agent);
        let mut neighbor_positions = Vec::new();
        let mut avoid_neighbours: Vec<(f32, crate::avoidance::Neighbour)> = Vec::new();
        let first = if agent.avoidance {
            look.min(near_search(agent.radius)).max(radius)
        } else {
            radius
        };
        for (pass, within) in [first, look].into_iter().enumerate() {
            if within <= 0.0
                || (pass == 1
                    && (!agent.avoidance
                        || within <= first
                        || avoid_neighbours.len() >= MAX_AVOIDED))
            {
                continue;
            }
            neighbor_positions.clear();
            avoid_neighbours.clear();
            let (lo, hi) = (
                self.key(at - Vec3::splat(within)),
                self.key(at + Vec3::splat(within)),
            );
            nearby.clear();
            for x in lo.0..=hi.0 {
                for z in lo.1..=hi.1 {
                    if let Some(bucket) = self.buckets.get(&(x, z)) {
                        nearby.extend_from_slice(bucket);
                    }
                }
            }
            nearby.sort_unstable();
            for &k in nearby.iter() {
                // Itself, and agents in the other element: a boat and a soldier never meet.
                if k == index || self.afloat[k] != self.afloat[index] {
                    continue;
                }
                let level = |p: &Vec3| (p.y - at.y).abs() <= self.storey;
                if let Some(p) = self.positions[k].filter(level) {
                    let dist_sq = (p - at).length_squared();
                    // Separated from everyone, or — with a group — from its own group alone.
                    let pushes = agent
                        .separation_group
                        .is_none_or(|g| self.groups[k] == Some(g));
                    if pushes && dist_sq < radius * radius {
                        neighbor_positions.push(p);
                    }
                    if agent.avoidance && dist_sq < within * within {
                        let (velocity, r, steps_aside) = self.others[k];
                        avoid_neighbours.push((
                            dist_sq,
                            crate::avoidance::Neighbour {
                                position: gizmo_math::Vec2::new(p.x, p.z),
                                velocity: gizmo_math::Vec2::new(velocity.x, velocity.z),
                                radius: r,
                                reciprocal: steps_aside,
                                before: k < index,
                            },
                        ));
                    }
                }
            }
        }
        (neighbor_positions, avoid_neighbours)
    }
}

/// Pass 1 for one agent with a target: stuck detection, and whether its route is planned again
/// this frame — `Some(target)`, flattened onto the agent's layer of the `grid` if there is one, when it is.
#[allow(clippy::too_many_arguments)]
fn decide_replan(
    agent: &mut NavAgent,
    agent_id: Entity,
    t: &Transform,
    mut target_pos: Vec3,
    dt: f32,
    grid_changed: bool,
    grid: Option<&NavGrid>,
    tally: &mut NavTally,
) -> Option<Vec3> {
    // Stuck Algılama
    if let Some(last_pos) = agent.last_agent_pos {
        if (t.position - last_pos).length_squared() < 0.0025 {
            // 0.05^2
            agent.stuck_timer += dt;
            if agent.stuck_timer > 2.0 {
                // Yalnız YENİ sıkışma geçişini say/logla (her frame tekrar etmesin).
                if agent.state != crate::components::NavAgentState::Stuck {
                    tally.stuck += 1;
                    tracing::trace!(
                        entity = %agent_id,
                        stuck_timer = agent.stuck_timer,
                        "[AI] Ajan sıkıştı — yol temizleniyor, yeniden hesaplanacak"
                    );
                }
                agent.state = crate::components::NavAgentState::Stuck;
                agent.clear_path();
            }
        } else {
            agent.stuck_timer = 0.0;
            agent.last_agent_pos = Some(t.position);
        }
    } else {
        agent.last_agent_pos = Some(t.position);
    }

    // On a grid agents walk in its plane alone (pathfinding would fail otherwise); on a mesh the target's
    // height says which floor.
    if let Some(grid) = grid {
        target_pos = grid.on_layer_of(target_pos, t.position);
    }

    agent.recalc.timer -= dt;
    // Forced: no route yet, the route is used up, a wall moved, or the target moved > 2 m.
    // A route that was searched for and does not exist is not "used up": retrying it every
    // frame is the same answer bought again — measured, 4000 agents on a cluttered grid put
    // ~950 searches into every frame that way. It waits for the schedule, a wall or a move.
    let target_moved = agent
        .recalc
        .last_target_pos
        .is_none_or(|last| (last - target_pos).length() > 2.0);
    let forced = (agent.is_done() && !agent.route_failed()) || grid_changed || target_moved;
    let scheduled = agent.recalc.timer <= 0.0;

    if forced || scheduled {
        agent.recalc.last_target_pos = Some(target_pos);
        // A scheduled replan keeps the agent's cadence. A forced one — which a whole crowd
        // gets on the same frame when it is spawned or ordered together — puts the next
        // scheduled one at the agent's own phase of the interval, so the crowd's replans
        // spread over it instead of all landing on one frame every `interval` (measured,
        // 1000 agents: 58 ms on every 30th frame against a 0.27 ms median).
        agent.recalc.timer = if forced {
            agent.recalc.interval * replan_phase(agent.recalc.phase_key.unwrap_or(agent_id.id()))
        } else {
            agent.recalc.interval
        };
        tally.recalc += 1;
        return Some(target_pos);
    }
    None
}

/// How far, in cells, the open cell a route to a blocked target ends at is looked for.
pub const TARGET_SNAP_CELLS: i32 = 8;

/// Where a route from `from` to `to` ends: `to`, or — when it is inside an obstacle — the centre
/// of an open cell on the nearest ring of cells around it that has any, the one of those nearest
/// `from` (at `to`'s height): the agent walks up to the obstacle on its own side, not round it.
/// Until 2026-11-30 a target in a blocked cell had no route at all: the agent walked straight at
/// it, into the building, with a warning (Sovereignty's playtest: a right click on one's own town
/// center).
fn route_end(grid: &NavGrid, from: Vec3, to: Vec3, who: crate::pathfinding::Mover) -> Vec3 {
    let cell = grid.world_to_grid(to);
    if grid.walkable_as(cell, who) {
        return to;
    }
    for ring in 1..=TARGET_SNAP_CELLS {
        let open = (-ring..=ring)
            .flat_map(|dx| (-ring..=ring).map(move |dz| (dx, dz)))
            .filter(|(dx, dz)| dx.abs() == ring || dz.abs() == ring)
            .map(|(dx, dz)| crate::pathfinding::GridPos::new(cell.x + dx, cell.y, cell.z + dz))
            .filter(|c| grid.walkable_as(*c, who))
            .map(|c| grid.grid_to_world(c))
            // Nearest the agent; ties by position, the same on every machine.
            .min_by(|a, b| {
                a.distance(from)
                    .total_cmp(&b.distance(from))
                    .then(a.x.total_cmp(&b.x))
                    .then(a.y.total_cmp(&b.y))
                    .then(a.z.total_cmp(&b.z))
            });
        if let Some(at) = open {
            return grid.on_layer_of(at, to);
        }
    }
    to
}

/// How many agents asking for a route to one cell in one frame get a [`FlowField`](crate::flow::FlowField) built for it
/// instead of an A* search each (`crate::flow::FlowField`).
pub const FLOW_GROUP: usize = 8;

/// Pass 2: the routes the replans asked for, in their order. A goal cell [`FLOW_GROUP`] or more of
/// them share — or one a kept field already covers — is read off a flow field; the rest are A*
/// searches.
fn find_routes(
    grid: &NavGrid,
    mut flows: Option<&mut crate::flow::FlowFields>,
    requests: &[RouteRequest],
) -> Vec<Option<Vec<Vec3>>> {
    // Each request's ends snapped to open ground, its group's goal too.
    let requests: Vec<RouteRequest> = requests
        .iter()
        .map(|r| RouteRequest {
            to: route_end(grid, r.from, r.to, r.who),
            group: r.group.map(|g| route_end(grid, r.from, g, r.who)),
            ..*r
        })
        .collect();
    // The goal cells (with the key of who asks) a group asks for, in the order first asked, so
    // fields are built in the same order every run.
    if let Some(flows) = flows.as_deref_mut() {
        let mut counts: Vec<(
            crate::pathfinding::GridPos,
            crate::pathfinding::Mover,
            usize,
            Vec3,
        )> = Vec::new();
        for r in &requests {
            let to = r.group.unwrap_or(r.to);
            let cell = grid.world_to_grid(to);
            match counts
                .iter_mut()
                .find(|(c, w, _, _)| *c == cell && *w == r.who)
            {
                Some(entry) => entry.2 += 1,
                None => counts.push((cell, r.who, 1, to)),
            }
        }
        for (cell, who, count, to) in counts {
            if count >= FLOW_GROUP && flows.get_as(grid, cell, who).is_none() {
                if let Some(field) = crate::flow::FlowField::build_as(grid, to, who) {
                    tracing::debug!(goal = ?cell, agents = count, ?who, "[AI] flow field built");
                    flows.keep(grid, field);
                }
            }
        }
    }
    let flows = flows.as_deref();
    let route = |r: &RouteRequest| {
        let goal = grid.world_to_grid(r.group.unwrap_or(r.to));
        match (flows.and_then(|f| f.get_as(grid, goal, r.who)), r.group) {
            (Some(field), None) => field.route(grid, r.from, r.to),
            (Some(field), Some(_)) => field.route_to_sighted(grid, r.from, r.to),
            (None, _) => grid.find_smooth_path_as(r.from, r.to, r.who),
        }
    };
    search_all(&requests, route)
}

/// The answer to each request, in their order, searched for on all cores when there are many.
fn search_all(
    requests: &[RouteRequest],
    route: impl Fn(&RouteRequest) -> Option<Vec<Vec3>> + Send + Sync,
) -> Vec<Option<Vec<Vec3>>> {
    {
        // A handful of searches is cheaper on this thread than spread over the pool.
        #[cfg(not(target_arch = "wasm32"))]
        if requests.len() >= 16 {
            use rayon::prelude::*;
            requests.par_iter().with_min_len(4).map(route).collect()
        } else {
            requests.iter().map(route).collect()
        }
        #[cfg(target_arch = "wasm32")]
        {
            requests.iter().map(route).collect()
        }
    }
}

/// One agent's ask for a route this frame.
#[derive(Clone, Copy, Debug)]
struct RouteRequest {
    /// The agent's place in the frame's list.
    index: usize,
    from: Vec3,
    to: Vec3,
    /// The goal of the group it moves with ([`NavAgent::flow_goal`]).
    group: Option<Vec3>,
    /// How it travels and the gates it opens ([`NavAgent::mover`]).
    who: crate::pathfinding::Mover,
}

/// The route pass 2 found for this agent, if it asked for one: taken, or the failure recorded.
fn take_route(
    agent: &mut NavAgent,
    agent_id: Entity,
    from: Vec3,
    route: Option<Option<Vec<Vec3>>>,
    tally: &mut NavTally,
) {
    if let Some(route) = route {
        if let Some(new_path) = route {
            let path_len = new_path.len();
            agent.set_path(new_path);
            agent.set_route_failed(false);
            tally.path_found += 1;
            tracing::trace!(
                entity = %agent_id,
                path_len,
                "[AI] Ajan yolu yeniden hesaplandı"
            );
        } else {
            // Yol bulunamadı: path temizlenir (sessiz yutmayı sayaca bağla — çıkışta warn!).
            agent.clear_path();
            let repeat = agent.set_route_failed(true);
            tally.path_failed += 1;
            if !repeat {
                tally.newly_failed += 1;
                let target = agent.recalc.last_target_pos.unwrap_or(from);
                tally.example.get_or_insert((agent_id.id(), from, target));
            }
            tracing::trace!(
                entity = %agent_id,
                "[AI] Ajan için yol bulunamadı (hedef ulaşılamaz/duvar içinde?)"
            );
        }
    }
}

/// Pass 3 for one agent: take its route, then steer — the route's force, separation, the speed
/// limit, avoidance — or slow to a stop with no target.
#[allow(clippy::too_many_arguments)]
fn steer(
    agent: &mut NavAgent,
    v: &mut Velocity,
    agent_id: Entity,
    at: Vec3,
    plane: NavPlane,
    route: Option<Option<Vec<Vec3>>>,
    crowd: &Crowd,
    index: usize,
    nearby: &mut Vec<usize>,
    dt: f32,
    tally: &mut NavTally,
) {
    if agent.target.is_none() {
        agent.state = crate::components::NavAgentState::Idle;
        if agent.yields {
            // Out of the way of whoever walks into it, no faster than it would walk; and, nobody
            // pressing, back to where it arrived.
            let top = agent
                .speed_cap
                .map_or(agent.max_speed, |cap| cap.min(agent.max_speed))
                * crowd.terrain[index];
            let push = crowd.yield_push(index, at, agent.radius, nearby);
            let wanted = match agent.holds {
                Some(home) if push == Vec3::ZERO => {
                    let home = frame(plane, home);
                    let home = Vec3::new(home.x, at.y, home.z);
                    if home.distance(at) > agent.arrival_radius * 0.5 {
                        steering::arrive_velocity(at, home, top, agent.arrival_radius * 2.0)
                    } else {
                        Vec3::ZERO
                    }
                }
                _ => push * top,
            };
            v.linear = steering::approach(v.linear, wanted, agent.steering_force, dt);
            v.linear.y = 0.0;
        } else {
            // Yavaşla ve dur (Fiziksel sönümleme)
            v.linear *= 1.0 - (dt * 5.0).min(1.0);
        }
        return;
    }

    let mut target_pos = frame(plane, agent.target.unwrap());
    target_pos.y = at.y;

    take_route(agent, agent_id, frame(plane, at), route, tally);

    // Neighbours, for separation and for avoidance: the buckets a radius around the agent
    // overlaps, visited in agent order (sorted), so the forces sum in the same order a full scan
    // sums them. Avoidance wants the ten nearest within the agent's reach; in a crowd they are a
    // few of its own widths away, so the search starts there (`near_search`) and widens to the
    // whole reach only when it has not found ten — measured, 600 ants searching their whole 4 m
    // reach every frame: 12 ms.
    let (neighbor_positions, avoid_neighbours) = crowd.neighbours(index, at, agent, nearby);

    // Its top speed this frame: its own, on the ground it stands on (a road is faster).
    let top = agent
        .speed_cap
        .map_or(agent.max_speed, |cap| cap.min(agent.max_speed))
        * crowd.terrain[index];
    let Some(along_route) =
        path_velocity(agent, v, agent_id, at, plane, target_pos, top, dt, tally)
    else {
        return;
    };

    // What the agent wants: along its route, pushed off its neighbours — velocities blended, then
    // reached no faster than its acceleration limit. (Integrating `desired − current` steering
    // terms instead closed on the desired velocity in a fixed second whatever `steering_force`
    // said, and a weighted sum of two such terms counted the current velocity twice.)
    let push = steering::separation_velocity(at, &neighbor_positions, agent.separation_radius, top);
    let desired = (along_route + push * agent.separation_weight).clamp_length_max(top);
    v.linear = steering::approach(v.linear, desired, agent.steering_force, dt);

    apply_avoidance(
        agent,
        v,
        at,
        crowd.others[index].0,
        avoid_neighbours,
        top,
        dt,
    );

    // Ajanın uzaya uçuşunu engellemek için Y eksenindeki suni birikimleri sıfırla
    v.linear.y = 0.0;
}

/// An agent's velocity kept from carrying it, in this step, onto ground its [`Travel`] cannot
/// cross — a boat onto land, a soldier into the river: the part across the edge is dropped, so it
/// slides along the shore, and at a corner with no way along it stops. An agent already on such
/// ground (put there) is left to find its way back.
///
/// The edge is the ground's ([`NavGrid::set_surface_world`]), not the obstacles': a wall put down
/// on an agent is still walked out of. A route keeps every agent to its ground, but the crowd's
/// pushes and a corner taken wide carried it over by up to two thirds of a metre — found writing
/// `liman`: boats packed into a river mouth rode up its banks (630 steps in a minute), soldiers
/// crowding a ford waded into the river beside it. On a grid with no water nothing is looked up.
///
/// [`Travel`]: crate::pathfinding::Travel
fn keep_to_its_ground(
    grid: &NavGrid,
    travel: crate::pathfinding::Travel,
    v: &mut Velocity,
    at: Vec3,
    dt: f32,
) {
    if !grid.has_water() {
        return;
    }
    let open = |d: Vec3| travel.crosses(grid.surface_at_world(frame(grid.plane(), at + d * dt)));
    if !open(Vec3::ZERO) || open(Vec3::new(v.linear.x, 0.0, v.linear.z)) {
        return;
    }
    if open(Vec3::new(v.linear.x, 0.0, 0.0)) {
        v.linear.z = 0.0;
    } else if open(Vec3::new(0.0, 0.0, v.linear.z)) {
        v.linear.x = 0.0;
    } else {
        v.linear.x = 0.0;
        v.linear.z = 0.0;
    }
}

/// The force along the agent's route — seek, or arrive on its last waypoint — or straight at the
/// target with no route: a desired velocity. `None` when the agent arrived this frame (its velocity
/// then already set).
#[allow(clippy::too_many_arguments)]
fn path_velocity(
    agent: &mut NavAgent,
    v: &mut Velocity,
    agent_id: Entity,
    at: Vec3,
    plane: NavPlane,
    target_pos: Vec3,
    top: f32,
    dt: f32,
    tally: &mut NavTally,
) -> Option<Vec3> {
    let desired;

    // Eğer yolda node varsa o node'a doğru ilerle
    if !agent.is_done() {
        let mut next_node = agent.current_waypoint().map_or(at, |&w| frame(plane, w));
        next_node.y = at.y;

        let dist_to_node = (next_node - at).length();

        // Reached the waypoint — or stalled close to it: nearly stopped, within 2.5 arrival radii,
        // and no progress for STALL_GRACE (a crowd round the destination, a neighbour in the way).
        // Speed alone is not a stall: an agent at rest that has just been given an order is slow
        // too, and until 2026-11-29 one sent less than 2.5 arrival radii off counted as arrived
        // without taking a step.
        if dist_to_node < agent.arrival_radius
            || (v.linear.length() < 0.2
                && agent.stuck_timer >= STALL_GRACE
                && dist_to_node < agent.arrival_radius * 2.5)
        {
            agent.advance(); // O(1) — remove(0) yerine indeks ilerlet
            if agent.is_done() {
                // Arrived: slow down toward the target as fast as the agent may.
                let wanted =
                    steering::arrive_velocity(at, target_pos, top, agent.arrival_radius * 2.0);
                v.linear = steering::approach(v.linear, wanted, agent.steering_force, dt);
                v.linear.y = 0.0;

                agent.holds = agent.yields.then_some(frame(plane, target_pos));
                agent.target = None;
                agent.state = crate::components::NavAgentState::Reached;
                tally.reached += 1;
                tracing::trace!(entity = %agent_id, "[AI] Ajan hedefe ulaştı");
                return None;
            } else {
                next_node = agent.current_waypoint().map_or(at, |&w| frame(plane, w));
                next_node.y = at.y;
            }
        }

        // Eğer son node'a geldiysek Arrive, aksi halde Seek kullan
        let remaining_nodes = agent.path_len() - agent.path_index();
        desired = if remaining_nodes == 1 {
            steering::arrive_velocity(at, next_node, top, agent.arrival_radius * 2.0)
        } else {
            steering::seek_velocity(at, next_node, top)
        };

        agent.state = crate::components::NavAgentState::Moving;
    } else {
        // No route: the target is in the agent's own cell (an empty path), or there is none to
        // it. Steering straight at it is all there is — and arriving has to count here too: an
        // agent sent to the cell it stands in used to stay `Moving` with its target set forever,
        // so a patrol whose first point was where the guard started never went on to the next.
        if (target_pos - at).length() < agent.arrival_radius {
            v.linear = Vec3::ZERO;
            agent.holds = agent.yields.then_some(frame(plane, target_pos));
            agent.target = None;
            agent.state = crate::components::NavAgentState::Reached;
            tally.reached += 1;
            return None;
        }
        // No route to it at all: stand. Steering straight at it walked through the walls in the
        // way — a closed gate let an enemy through it (Sovereignty, 2026-11-30). The agent keeps
        // its target and says it has no route (`NavAgent::route_failed`), so the game can choose
        // another; a replan later may find one.
        if agent.route_failed() {
            v.linear *= 1.0 - (dt * 5.0).min(1.0);
            return None;
        }
        // The target is in its own cell: straight at it.
        desired = steering::arrive_velocity(at, target_pos, top, agent.arrival_radius * 2.0);
        agent.state = crate::components::NavAgentState::Moving;
    }
    Some(desired)
}

/// Avoidance: the velocity nearest the agent's that runs into none of its nearest neighbours
/// within the horizon. `own` is how it moved as the frame began.
fn apply_avoidance(
    agent: &NavAgent,
    v: &mut Velocity,
    at: Vec3,
    own: Vec3,
    mut avoid_neighbours: Vec<(f32, crate::avoidance::Neighbour)>,
    top: f32,
    dt: f32,
) {
    // Avoidance: the velocity nearest this one that runs into no neighbour within the horizon —
    // the ten nearest, as RVO2 takes them.
    if agent.avoidance && !avoid_neighbours.is_empty() {
        if avoid_neighbours.len() > MAX_AVOIDED {
            avoid_neighbours.select_nth_unstable_by(MAX_AVOIDED - 1, |a, b| a.0.total_cmp(&b.0));
            avoid_neighbours.truncate(MAX_AVOIDED);
        }
        // Nearest first, and so the same order whatever the buckets gave.
        avoid_neighbours.sort_by(|a, b| a.0.total_cmp(&b.0));
        let neighbours: Vec<crate::avoidance::Neighbour> =
            avoid_neighbours.iter().map(|(_, n)| *n).collect();
        let chosen = crate::avoidance::avoid(
            gizmo_math::Vec2::new(at.x, at.z),
            gizmo_math::Vec2::new(own.x, own.z),
            agent.radius,
            gizmo_math::Vec2::new(v.linear.x, v.linear.z),
            top,
            &neighbours,
            agent.time_horizon,
            dt,
        );
        // No faster than its top: when no velocity is free of every neighbour, the solver's
        // fallback (the least-bad velocity) could exceed it — a soldier kept to its group's pace
        // ran 2.83 m/s at a pace of 2.6 (`alay`, 2026-11-30).
        let chosen = chosen.clamp_length_max(top);
        v.linear.x = chosen.x;
        v.linear.z = chosen.y;
    }
}

#[cfg(test)]
mod plane_tests {
    use super::*;

    /// A crowd crossing another through a gap in a wall, with a river, a road, an idle agent in the
    /// way and separation and avoidance on, in `plane`: where each is after every step, in the
    /// plane's own frame, and how many arrived.
    fn crossing(plane: NavPlane) -> (Vec<Vec3>, usize) {
        let at = |x: f32, z: f32| frame(plane, Vec3::new(x, 0.0, z));
        let mut world = World::new();
        let mut grid = NavGrid::new(1.0, 40, 24).with_plane(plane);
        grid.centre_on(Vec3::ZERO);
        for z in (-12..-3).chain(3..12) {
            grid.add_obstacle_world(at(0.5, z as f32 + 0.5));
        }
        for x in -20..-8 {
            grid.set_speed_world(at(x as f32 + 0.5, 0.5), 2.0);
            grid.set_surface_world(
                at(x as f32 + 0.5, 9.5),
                crate::pathfinding::Surface::Shallow,
            );
        }
        grid.needs_rebuild = false;
        world.insert_resource(grid);
        world.insert_resource(crate::flow::FlowFields::default());
        let mut agents = Vec::new();
        for k in 0..25 {
            let (row, column) = ((k % 6) as f32 * 1.5 - 4.0, (k / 6) as f32 * 1.3);
            let side = if k < 12 { -1.0 } else { 1.0 };
            let mut agent = NavAgent::default();
            agent.avoidance = k % 3 != 0;
            agent.separation_weight = 1.0;
            let mut start = at(side * (6.0 + column), row);
            if k == 24 {
                (start, agent.yields) = (at(0.5, 0.0), true);
            } else {
                agent.target = Some(at(-side * 12.0, row * 0.5));
            }
            let e = world.spawn();
            world.add_component(e, Transform::new(start));
            world.add_component(e, Velocity::default());
            world.add_component(e, agent);
            agents.push(e);
        }
        let dt = 1.0 / 60.0;
        let mut seen = Vec::new();
        for _ in 0..1200 {
            ai_navigation_system(&world, dt);
            let moves: Vec<Vec3> = {
                let velocities = world.query::<&Velocity>();
                let moved = |&e: &Entity| velocities.get(e).unwrap().linear * dt;
                agents.iter().map(moved).collect()
            };
            let mut transforms = world.query_mut::<&mut Transform>();
            for (&e, by) in agents.iter().zip(moves) {
                let mut t = transforms.get_mut(e).unwrap();
                t.position += by;
                seen.push(frame(plane, t.position));
            }
        }
        let states = world.query::<&NavAgent>();
        let arrived = agents[..24]
            .iter()
            .filter(|&&e| states.get(e).unwrap().target.is_none())
            .count();
        (seen, arrived)
    }

    /// **Agents walk an XY grid as they walk an XZ one**, to the bit: routes, separation, avoidance,
    /// making way, roads. They were steered in XZ whatever the grid, so on an upright one the system
    /// left them standing and said so.
    #[test]
    fn a_crowd_moves_on_an_upright_grid_as_on_the_ground() {
        let (ground, arrived) = crossing(NavPlane::Xz);
        assert!(arrived >= 20, "only {arrived} of 24 arrived on the ground");
        let (upright, there) = crossing(NavPlane::Xy);
        assert_eq!(arrived, there);
        let apart = ground.iter().zip(&upright).position(|(a, b)| a != b);
        assert_eq!(apart, None, "the two crowds part at this sample");
        assert!(upright.iter().all(|p| p.y == 0.0), "left the plane");
    }

    /// A character walking an upright grid is asked for the velocity in the plane, up and down too.
    #[test]
    fn a_character_on_an_upright_grid_is_asked_to_climb() {
        let mut world = World::new();
        let mut grid = NavGrid::new(1.0, 20, 20).with_plane(NavPlane::Xy);
        grid.centre_on(Vec3::ZERO);
        grid.needs_rebuild = false;
        world.insert_resource(grid);
        let e = world.spawn();
        world.add_component(e, Transform::new(Vec3::new(0.5, -5.5, 3.0)));
        world.add_component(e, Velocity::default());
        world.add_component(
            e,
            gizmo_physics_core::components::CharacterController::default(),
        );
        let mut agent = NavAgent::default();
        agent.target = Some(Vec3::new(0.5, 6.5, 0.0));
        world.add_component(e, agent);
        for _ in 0..30 {
            ai_navigation_system(&world, 1.0 / 60.0);
        }
        let characters = world.query::<&gizmo_physics_core::components::CharacterController>();
        let asked = characters.get(e).unwrap().target_velocity;
        assert!(asked.y > 0.0 && asked.z == 0.0, "asked for {asked}");
    }
}

#[cfg(test)]
mod frame_tests {
    use super::*;
    use crate::components::NavAgentState;
    use gizmo_math::Vec3;
    use gizmo_physics_rigid::components::Velocity;

    /// A world with one agent standing at `pos`, wanting to be at `target`.
    fn world_with_agent(pos: Vec3, target: Option<Vec3>) -> (World, gizmo_core::Entity) {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Transform::new(pos));
        world.add_component(e, Velocity::default());
        let mut agent = NavAgent::default();
        agent.target = target;
        world.add_component(e, agent);
        (world, e)
    }

    /// **The grid nothing ever built.** `ai_navigation_system` returns on its first line without
    /// a `NavGrid`, and no host, scene or script ever inserted one — so this is the assertion
    /// that navigation is reachable at all, not a detail of how the grid is sized.
    #[test]
    fn a_world_with_agents_and_no_grid_gets_one() {
        let (mut world, _) = world_with_agent(Vec3::ZERO, None);
        assert!(world.get_resource::<NavGrid>().is_none());

        ensure_nav_grid(&mut world);

        let grid = world.get_resource::<NavGrid>().expect("agents need a grid");
        assert!(
            grid.is_walkable(grid.world_to_grid(Vec3::ZERO)),
            "an agent standing at the world origin must be inside the grid it was given"
        );
    }

    /// Two things it must NOT do: build a grid for a world with no agents in it, and replace one
    /// a game built for itself (coarser cells, tighter bounds, hand-placed obstacles).
    #[test]
    fn an_existing_grid_is_kept_and_an_agentless_world_gets_none() {
        let mut empty = World::new();
        ensure_nav_grid(&mut empty);
        assert!(empty.get_resource::<NavGrid>().is_none());

        let (mut world, _) = world_with_agent(Vec3::ZERO, None);
        world.insert_resource(NavGrid::new(4.0, 7, 7));
        ensure_nav_grid(&mut world);
        let grid = world.get_resource::<NavGrid>().unwrap();
        assert_eq!((grid.cell_size, grid.width), (4.0, 7));
    }

    /// Steps `world`'s navigation for `seconds`, moving every agent by its velocity.
    fn walk(world: &mut World, seconds: f32) {
        let dt = 1.0 / 60.0;
        for _ in 0..(seconds / dt) as usize {
            ai_navigation_system(world, dt);
            let moves: Vec<(gizmo_core::Entity, Vec3)> = world
                .query::<(gizmo_core::Entity, &Velocity)>()
                .iter()
                .map(|(e, v)| (e, v.linear))
                .collect();
            let mut t = world.query_mut::<&mut Transform>();
            for (e, v) in moves {
                t.get_mut(e).unwrap().position += v * dt;
            }
        }
    }

    /// Forty agents sent to one place in one frame share one flow field — one search, not forty —
    /// and all get there, round a wall.
    #[test]
    fn a_crowd_sent_to_one_place_shares_one_flow_field() {
        let mut world = World::new();
        world.insert_resource({
            let mut g = NavGrid::centred_on(1.0, 60, 40, Vec3::ZERO);
            for z in -20..12 {
                g.add_obstacle_world(Vec3::new(0.5, 0.0, z as f32 + 0.5));
            }
            g.needs_rebuild = false;
            g
        });
        world.insert_resource(crate::flow::FlowFields::default());
        let target = Vec3::new(20.5, 0.0, -10.5);
        let ids: Vec<gizmo_core::Entity> = (0..40)
            .map(|k| {
                let e = world.spawn();
                world.add_component(
                    e,
                    Transform::new(Vec3::new(
                        -25.0 + (k % 8) as f32 * 1.5,
                        0.0,
                        -12.0 + (k / 8) as f32 * 1.5,
                    )),
                );
                world.add_component(e, Velocity::default());
                let mut a = NavAgent::new(3.0, 12.0, 0.6);
                a.target = Some(target);
                world.add_component(e, a);
                e
            })
            .collect();
        walk(&mut world, 30.0);
        let flows = world.get_resource::<crate::flow::FlowFields>().unwrap();
        assert_eq!(flows.built(), 1, "one field for the crowd");
        let t = world.query::<&Transform>();
        let far: Vec<f32> = ids
            .iter()
            .map(|&e| t.get(e).unwrap().position.distance(target))
            .filter(|d| *d > 6.0)
            .collect();
        assert!(
            far.is_empty(),
            "every agent got there (some held by the crowd round the spot): {far:?}"
        );
    }

    /// A group sent as one — each to its own slot, all with one group goal and one pace — routes
    /// off one flow field, keeps to the pace, and every member reaches its slot.
    #[test]
    fn a_group_with_one_goal_routes_off_one_field_at_its_pace() {
        let mut world = World::new();
        world.insert_resource({
            let mut g = NavGrid::centred_on(1.0, 70, 40, Vec3::ZERO);
            for z in -20..10 {
                g.add_obstacle_world(Vec3::new(0.5, 0.0, z as f32 + 0.5));
            }
            g.needs_rebuild = false;
            g
        });
        world.insert_resource(crate::flow::FlowFields::default());
        let goal = Vec3::new(22.0, 0.0, -10.0);
        let pace = 2.0;
        // Slots 3 m apart, room to walk between those already standing.
        let ids: Vec<(gizmo_core::Entity, Vec3)> = (0..30)
            .map(|k| {
                let slot =
                    goal + Vec3::new((k % 6) as f32 * 3.0 - 7.5, 0.0, (k / 6) as f32 * 3.0 - 6.0);
                let e = world.spawn();
                world.add_component(
                    e,
                    Transform::new(Vec3::new(
                        -28.0 + (k % 6) as f32 * 1.6,
                        0.0,
                        -14.0 + (k / 6) as f32 * 1.6,
                    )),
                );
                world.add_component(e, Velocity::default());
                let mut a = NavAgent::new(4.0, 12.0, 0.6);
                a.set_target_in_group(slot, goal, Some(pace));
                world.add_component(e, a);
                (e, slot)
            })
            .collect();
        let dt = 1.0 / 60.0;
        let mut fastest: f32 = 0.0;
        // About 80 m round the wall at 2 m/s, and the crowd.
        for _ in 0..(70.0 / dt) as usize {
            ai_navigation_system(&world, dt);
            let moves: Vec<(gizmo_core::Entity, Vec3)> = world
                .query::<(gizmo_core::Entity, &Velocity)>()
                .iter()
                .map(|(e, v)| (e, v.linear))
                .collect();
            let mut t = world.query_mut::<&mut Transform>();
            for (e, v) in moves {
                fastest = fastest.max(gizmo_math::Vec2::new(v.x, v.z).length());
                t.get_mut(e).unwrap().position += v * dt;
            }
        }
        assert_eq!(
            world
                .get_resource::<crate::flow::FlowFields>()
                .unwrap()
                .built(),
            1,
            "one field for the group"
        );
        assert!(fastest <= pace + 0.05, "kept to the pace: {fastest} m/s");
        let t = world.query::<&Transform>();
        let off: Vec<f32> = ids
            .iter()
            .map(|&(e, slot)| t.get(e).unwrap().position.distance(slot))
            .filter(|d| *d > 1.5)
            .collect();
        assert!(off.is_empty(), "every member at its slot: {off:?}");
    }

    /// An agent with a gate's key walks through it; one without has no route and says so.
    #[test]
    fn a_keyed_agent_walks_through_its_gate() {
        let mut world = World::new();
        world.insert_resource({
            let mut g = NavGrid::centred_on(1.0, 30, 20, Vec3::ZERO);
            for z in -10..10 {
                if z == 0 {
                    g.set_gate_world(Vec3::new(0.5, 0.0, 0.5), Some(1));
                } else {
                    g.add_obstacle_world(Vec3::new(0.5, 0.0, z as f32 + 0.5));
                }
            }
            g.needs_rebuild = false;
            g
        });
        let target = Vec3::new(8.5, 0.0, 0.5);
        let spawn = |world: &mut World, key: Option<u32>, z: f32| {
            let e = world.spawn();
            world.add_component(e, Transform::new(Vec3::new(-8.5, 0.0, z)));
            world.add_component(e, Velocity::default());
            let mut a = NavAgent::new(3.0, 12.0, 0.4);
            a.pass_key = key;
            a.set_target(target);
            world.add_component(e, a);
            e
        };
        let friend = spawn(&mut world, Some(1), 0.5);
        let stranger = spawn(&mut world, Some(2), -3.5);
        walk(&mut world, 12.0);
        let t = world.query::<&Transform>();
        assert!(
            t.get(friend).unwrap().position.distance(target) < 1.0,
            "through the gate: {:?}",
            t.get(friend).unwrap().position
        );
        assert!(
            t.get(stranger).unwrap().position.x < 0.0,
            "still on its side"
        );
        assert!(
            world
                .query::<&NavAgent>()
                .get(stranger)
                .unwrap()
                .route_failed(),
            "no route, and it knows"
        );
    }

    /// An idle agent that yields steps aside for one walking through where it stands, and walks
    /// back once it has passed; one that does not yield stays put.
    #[test]
    fn a_yielding_agent_steps_aside_and_comes_back() {
        for yields in [true, false] {
            let mut world = World::new();
            world.insert_resource({
                let mut g = NavGrid::centred_on(1.0, 30, 30, Vec3::ZERO);
                g.needs_rebuild = false;
                g
            });
            let home = Vec3::new(0.5, 0.0, 0.5);
            let standing = world.spawn();
            world.add_component(standing, Transform::new(home));
            world.add_component(standing, Velocity::default());
            let mut a = NavAgent::new(3.0, 12.0, 0.3);
            a.yields = yields;
            a.holds = yields.then_some(home);
            world.add_component(standing, a);
            let walker = world.spawn();
            world.add_component(walker, Transform::new(Vec3::new(-6.5, 0.0, 0.5)));
            world.add_component(walker, Velocity::default());
            let mut b = NavAgent::new(3.0, 12.0, 0.3);
            b.avoidance = false; // straight through where the other stands
            b.set_target(Vec3::new(7.5, 0.0, 0.5));
            world.add_component(walker, b);
            let dt = 1.0 / 60.0;
            let mut widest: f32 = 0.0;
            for _ in 0..(8.0 / dt) as usize {
                ai_navigation_system(&world, dt);
                let moves: Vec<(gizmo_core::Entity, Vec3)> = world
                    .query::<(gizmo_core::Entity, &Velocity)>()
                    .iter()
                    .map(|(e, v)| (e, v.linear))
                    .collect();
                let mut t = world.query_mut::<&mut Transform>();
                for (e, v) in moves {
                    t.get_mut(e).unwrap().position += v * dt;
                }
                let off = t.get_mut(standing).unwrap().position - home;
                // Aside, not ahead: across the walker's way more than along it.
                assert!(off.x.abs() <= off.z.abs() + 0.05, "pushed ahead: {off:?}");
                widest = widest.max(off.length());
            }
            let back = world
                .query::<&Transform>()
                .get(standing)
                .unwrap()
                .position
                .distance(home);
            if yields {
                assert!(widest > 0.2, "stepped aside: {widest}");
                assert!(back < 0.3, "came back: {back}");
            } else {
                assert!(widest < 0.01, "a post: {widest}");
            }
        }
    }

    /// An agent on fast ground (`NavGrid::set_speed_world`) moves that much faster: on a road of
    /// speed 2 it covers about twice the ground in the same time.
    #[test]
    fn an_agent_on_a_road_moves_faster() {
        let walked = |speed: f32, affinity: f32| walked_with(speed, affinity, 1.0);
        let (plain, road) = (walked(1.0, 1.0), walked(2.0, 1.0));
        assert!(road > plain * 1.8, "plain {plain} m, road {road} m in 3 s");
        // A cart built for roads gains more from the same road: 1 + (1.5 − 1) × 1.5 = 1.75.
        let (walker, cart) = (walked(1.5, 1.0), walked(1.5, 1.5));
        assert!(
            (cart / walker - 1.75 / 1.5).abs() < 0.06,
            "walker {walker} m, cart {cart} m"
        );
    }

    /// A road bonus is a factor on any road, the same on a slow one as on a fast one, and nothing
    /// on open ground.
    #[test]
    fn a_road_bonus_speeds_an_agent_on_every_road_alike() {
        for road in [1.25, 1.5] {
            let (without, with) = (walked_with(road, 1.0, 1.0), walked_with(road, 1.0, 1.1));
            assert!(
                (with / without - 1.1).abs() < 0.03,
                "on a road of {road}: {without} m, then {with} m"
            );
        }
        let (without, with) = (walked_with(1.0, 1.0, 1.0), walked_with(1.0, 1.0, 1.1));
        assert!(
            (with - without).abs() < 0.01,
            "open ground: {without} m, then {with} m"
        );
    }

    /// How far an agent at 2 m/s walks in 3 s over ground of `speed`, by its road affinity and
    /// bonus.
    fn walked_with(speed: f32, affinity: f32, bonus: f32) -> f32 {
        {
            let mut world = World::new();
            world.insert_resource({
                let mut g = NavGrid::centred_on(1.0, 80, 10, Vec3::ZERO);
                for x in -40..40 {
                    for z in -5..5 {
                        g.set_speed_world(Vec3::new(x as f32 + 0.5, 0.0, z as f32 + 0.5), speed);
                    }
                }
                g.needs_rebuild = false;
                g
            });
            let e = world.spawn();
            world.add_component(e, Transform::new(Vec3::new(-30.0, 0.0, 0.5)));
            world.add_component(e, Velocity::default());
            let mut a = NavAgent::new(2.0, 20.0, 0.5);
            a.target = Some(Vec3::new(35.0, 0.0, 0.5));
            a.road_affinity = affinity;
            a.road_bonus = bonus;
            world.add_component(e, a);
            walk(&mut world, 3.0);
            world.query::<&Transform>().get(e).unwrap().position.x + 30.0
        }
    }

    /// Agents with a separation group push off their own group only: two walking abreast, half a
    /// metre apart, spread when they share a group and stay together when they do not.
    #[test]
    fn a_separation_group_pushes_off_its_own_alone() {
        let gap_after = |a: u32, b: u32| {
            let mut world = World::new();
            world.insert_resource({
                let mut g = NavGrid::centred_on(1.0, 60, 20, Vec3::ZERO);
                g.needs_rebuild = false;
                g
            });
            let ids: Vec<gizmo_core::Entity> = [(a, -0.25), (b, 0.25)]
                .iter()
                .map(|&(group, z)| {
                    let e = world.spawn();
                    world.add_component(e, Transform::new(Vec3::new(-20.0, 0.0, z)));
                    world.add_component(e, Velocity::default());
                    let mut agent = NavAgent::new(2.0, 10.0, 0.5)
                        .with_separation(2.0, 1.5)
                        .with_separation_group(group)
                        .without_avoidance();
                    agent.target = Some(Vec3::new(20.0, 0.0, z));
                    world.add_component(e, agent);
                    e
                })
                .collect();
            walk(&mut world, 3.0);
            let t = world.query::<&Transform>();
            (t.get(ids[0]).unwrap().position.z - t.get(ids[1]).unwrap().position.z).abs()
        };
        let (same, other) = (gap_after(1, 1), gap_after(1, 2));
        assert!(same > 1.0, "one group spreads: {same} m apart");
        assert!(
            other < 0.6,
            "two groups do not push each other: {other} m apart"
        );
    }

    /// Regression (2026-11-30): an agent sent into an obstacle — a building clicked — had no route,
    /// walked straight at it with a warning, and never arrived. It walks to the open ground beside
    /// it and arrives there.
    #[test]
    fn an_agent_sent_into_an_obstacle_stops_beside_it() {
        let mut world = World::new();
        world.insert_resource({
            let mut g = NavGrid::centred_on(1.0, 40, 40, Vec3::ZERO);
            // A 5 × 5 block, x and z in 4..9.
            for x in 4..9 {
                for z in 4..9 {
                    g.add_obstacle_world(Vec3::new(x as f32 + 0.5, 0.0, z as f32 + 0.5));
                }
            }
            g.needs_rebuild = false;
            g
        });
        let e = world.spawn();
        world.add_component(e, Transform::new(Vec3::new(-8.0, 0.0, 6.5)));
        world.add_component(e, Velocity::default());
        let mut a = NavAgent::new(3.0, 12.0, 0.5);
        a.target = Some(Vec3::new(6.5, 0.0, 6.5)); // the block's middle
        world.add_component(e, a);
        walk(&mut world, 10.0);
        let agent = world.query::<&NavAgent>().get(e).unwrap().clone();
        let at = world.query::<&Transform>().get(e).unwrap().position;
        assert!(agent.target.is_none(), "arrived, at {at:?}");
        assert!(!agent.route_failed(), "a route was found");
        assert!(
            (2.5..=4.5).contains(&at.x) && (4.0..=9.0).contains(&at.z),
            "beside the block's near side: {at:?}"
        );
    }

    /// Regression (2026-11-29): when an agent replans was set by its entity id, so the same agents
    /// given the same orders walked differently in a world where other entities had been spawned
    /// before them (Sovereignty: a 10-minute match ended otherwise with hit sparks on). With
    /// [`NavAgent::with_phase_key`] they walk alike, to the bit, whatever their entity ids.
    #[test]
    fn agents_keyed_for_replans_walk_alike_whatever_their_entity_ids() {
        let run = |strangers: usize| {
            let mut world = World::new();
            for _ in 0..strangers {
                let e = world.spawn();
                world.add_component(e, Transform::new(Vec3::ZERO));
            }
            world.insert_resource({
                let mut g = NavGrid::centred_on(1.0, 40, 40, Vec3::ZERO);
                // A wall with a gap: routes bend, and where a replan starts from changes them.
                for z in -15..12 {
                    g.add_obstacle_world(Vec3::new(0.0, 0.0, z as f32 + 0.5));
                }
                g.needs_rebuild = false;
                g
            });
            let ids: Vec<gizmo_core::Entity> = (0..8u32)
                .map(|k| {
                    let e = world.spawn();
                    world.add_component(
                        e,
                        Transform::new(Vec3::new(
                            -10.0 + (k % 4) as f32 * 1.5,
                            0.0,
                            -6.0 + (k / 4) as f32 * 3.0,
                        )),
                    );
                    world.add_component(e, Velocity::default());
                    let mut a = NavAgent::new(2.0, 10.0, 0.5).with_phase_key(k);
                    a.target = Some(Vec3::new(10.0, 0.0, 4.0 - k as f32));
                    world.add_component(e, a);
                    e
                })
                .collect();
            walk(&mut world, 12.0);
            let t = world.query::<&Transform>();
            let at: Vec<[u32; 3]> = ids
                .iter()
                .map(|&e| t.get(e).unwrap().position.to_array().map(f32::to_bits))
                .collect();
            (ids[0].id(), at)
        };
        let ((first_id, alone), (shifted_id, crowded)) = (run(0), run(37));
        assert_ne!(
            first_id, shifted_id,
            "the second world's agents have other entity ids"
        );
        assert_eq!(
            alone, crowded,
            "the same agents, the same orders: the same walk"
        );
    }

    /// Regression (2026-11-29): agents spawned on one point, moving alike, parted the same way —
    /// all +X — and walked together, away from their target, off the edge of the grid. They part,
    /// and reach it.
    #[test]
    fn agents_on_one_point_part_and_reach_their_target() {
        let mut world = World::new();
        world.insert_resource({
            let mut g = NavGrid::centred_on(1.0, 40, 40, Vec3::ZERO);
            g.needs_rebuild = false;
            g
        });
        let target = Vec3::new(-8.0, 0.0, 0.5);
        let ids: Vec<gizmo_core::Entity> = (0..3)
            .map(|_| {
                let e = world.spawn();
                world.add_component(e, Transform::new(Vec3::new(4.0, 0.0, 0.5)));
                world.add_component(e, Velocity::default());
                let mut a = NavAgent::new(2.0, 10.0, 0.5);
                a.target = Some(target);
                world.add_component(e, a);
                e
            })
            .collect();
        walk(&mut world, 10.0);
        let t = world.query::<&Transform>();
        let at: Vec<Vec3> = ids.iter().map(|&e| t.get(e).unwrap().position).collect();
        for p in &at {
            assert!(
                p.distance(target) < 2.5,
                "an agent ended at {p:?}, far from the target"
            );
        }
        assert!(
            at[0].distance(at[1]) > 0.3 && at[1].distance(at[2]) > 0.3,
            "they never parted: {at:?}"
        );
    }

    /// Regression (2026-11-29): `steering_force` is the agent's acceleration limit. Every agent
    /// used to close on its desired velocity with the same one-second time constant unless the
    /// limit was lower still: the 40 m/s² agent was at 0.9 m/s after 0.25 s, like one of 4 m/s².
    #[test]
    fn steering_force_is_the_acceleration_limit() {
        let speed_after = |steering: f32| {
            let mut agent = NavAgent::new(4.0, steering, 0.5);
            agent.target = Some(Vec3::new(30.0, 0.0, 0.5));
            let (mut world, e) = world_with_agent(Vec3::new(0.0, 0.0, 0.5), None);
            if let Some(mut slot) = world.query_mut::<&mut NavAgent>().get_mut(e) {
                *slot = agent;
            }
            world.insert_resource({
                let mut g = NavGrid::centred_on(1.0, 80, 8, Vec3::ZERO);
                g.needs_rebuild = false;
                g
            });
            walk(&mut world, 0.25);
            world.query::<&Velocity>().get(e).unwrap().linear.length()
        };
        let (slow, fast) = (speed_after(2.0), speed_after(40.0));
        assert!(
            (slow - 0.5).abs() < 0.05,
            "2 m/s² for 0.25 s is 0.5 m/s, got {slow}"
        );
        assert!(
            fast > 3.9,
            "40 m/s² reaches the 4 m/s top speed within 0.1 s, got {fast}"
        );
    }

    /// Regression (2026-11-29): an agent at rest sent less than 2.5 arrival radii away was "stalled"
    /// — slow, and close to its waypoint — so it counted as arrived without taking a step. It walks.
    #[test]
    fn an_agent_at_rest_sent_a_short_way_walks_there() {
        // Twice the arrival radius off: outside arrival, inside the stall rule's 2.5 radii.
        let radius = NavAgent::default().arrival_radius;
        let to = Vec3::new(radius * 2.0, 0.0, 0.0);
        let (mut world, e) = world_with_agent(Vec3::ZERO, Some(to));
        world.insert_resource({
            let mut g = NavGrid::centred_on(1.0, 16, 16, Vec3::ZERO);
            g.needs_rebuild = false;
            g
        });
        walk(&mut world, 3.0);
        let at = world.query::<&Transform>().get(e).unwrap().position;
        assert!(
            at.distance(to) < radius,
            "stopped {} m short of where it was sent",
            at.distance(to)
        );
        assert!(
            world.query::<&NavAgent>().get(e).unwrap().target.is_none(),
            "the order is done"
        );
    }

    /// The stall count is per order: an agent that stood stuck, then was stopped, does not carry
    /// that count into its next order (which would make the next order stall at once).
    #[test]
    fn a_new_order_starts_with_no_stall_count() {
        let (mut world, e) = world_with_agent(Vec3::ZERO, None);
        world.insert_resource({
            let mut g = NavGrid::centred_on(1.0, 16, 16, Vec3::ZERO);
            g.needs_rebuild = false;
            g
        });
        {
            let mut agents = world.query_mut::<&mut NavAgent>();
            let mut a = agents.get_mut(e).unwrap();
            a.stuck_timer = 3.0;
            a.last_agent_pos = Some(Vec3::ZERO);
        }
        ai_navigation_system(&world, 1.0 / 60.0);
        let radius = NavAgent::default().arrival_radius;
        let to = Vec3::new(radius * 2.0, 0.0, 0.0);
        world
            .query_mut::<&mut NavAgent>()
            .get_mut(e)
            .unwrap()
            .set_target(to);
        walk(&mut world, 3.0);
        let at = world.query::<&Transform>().get(e).unwrap().position;
        assert!(at.distance(to) < radius, "stopped at {at:?}, {to:?} wanted");
    }

    /// One call, three systems, in the order that works — and the agent moves toward its target
    /// without the caller having built anything.
    #[test]
    fn one_frame_of_ai_steers_an_agent_that_has_a_target() {
        let (mut world, e) = world_with_agent(Vec3::ZERO, Some(Vec3::new(10.0, 0.0, 0.0)));

        for _ in 0..3 {
            ai_frame(&mut world, 1.0 / 60.0);
        }

        let velocities = world.query::<&Velocity>();
        let v = velocities.get(e).unwrap().linear;
        assert!(
            v.x > 0.0,
            "the agent should be steered toward +X, got {v:?}"
        );
        assert_eq!(v.y, 0.0, "navigation never adds vertical velocity");

        let agents = world.query::<&NavAgent>();
        assert_eq!(agents.get(e).unwrap().state, NavAgentState::Moving);
    }

    /// A wall dropped on an agent's route makes it replan at once — not when its timer next runs
    /// out — and the new route is longer, because it goes round.
    #[test]
    fn a_wall_on_the_route_makes_the_agent_replan_at_once() {
        let (mut world, e) =
            world_with_agent(Vec3::new(0.5, 0.0, 0.5), Some(Vec3::new(8.5, 0.0, 0.5)));
        world.insert_resource({
            let mut g = NavGrid::centred_on(1.0, 32, 32, Vec3::ZERO);
            g.needs_rebuild = false;
            g
        });
        let step = 1.0 / 240.0; // far inside the 0.5 s replan interval
        ai_navigation_system(&world, step);
        let straight = world.query::<&NavAgent>().get(e).unwrap().path_len();
        assert!(straight > 0, "no first path");

        // A wall across the route, thirteen cells tall: the grid steps diagonally, so going round
        // a short wall can cost no extra waypoints — this one costs about six.
        if let Some(mut grid) = world.get_resource_mut::<NavGrid>() {
            for z in -6..=6 {
                grid.add_obstacle_world(Vec3::new(4.5, 0.0, z as f32 + 0.5));
            }
        }
        ai_navigation_system(&world, step);
        let detour = world.query::<&NavAgent>().get(e).unwrap().path_len();
        assert!(
            detour > straight,
            "still on the old route: {straight} waypoints before, {detour} after"
        );

        // And an unchanged grid does not replan every frame.
        {
            let mut agents = world.query_mut::<&mut NavAgent>();
            for mut a in agents.iter_mut() {
                a.advance();
            }
        }
        let advanced = world.query::<&NavAgent>().get(e).unwrap().path_index();
        ai_navigation_system(&world, step);
        assert_eq!(
            world.query::<&NavAgent>().get(e).unwrap().path_index(),
            advanced,
            "replanned with nothing changed"
        );
    }

    /// **Two agents walking at each other step aside and pass.** Head-on along a corridor-free grid,
    /// each to the other's start: with avoidance (the default) they never come closer than their two
    /// bodies' width and both arrive; with it off they meet nearer and stay stuck face to face —
    /// separation pushes straight back along the line they walk, so it holds them apart but never
    /// round each other. (With separation integrated as a force, until 2026-11-29, it was weak
    /// enough that they came 0.2 m nearer; blended as a velocity it holds them at 0.9 m.)
    #[test]
    fn two_agents_head_on_step_aside_and_pass() {
        let closest = |agent: NavAgent| {
            let mut world = World::new();
            world.insert_resource({
                let mut g = NavGrid::centred_on(1.0, 40, 20, Vec3::ZERO);
                g.needs_rebuild = false;
                g
            });
            let ends = [(-8.0f32, 8.0f32), (8.0, -8.0)];
            let ids: Vec<Entity> = ends
                .iter()
                .map(|&(from, to)| {
                    let e = world.spawn();
                    world.add_component(e, Transform::new(Vec3::new(from, 0.0, 0.0)));
                    world.add_component(e, Velocity::default());
                    let mut a = agent.clone();
                    a.max_speed = 2.0;
                    a.target = Some(Vec3::new(to, 0.0, 0.0));
                    world.add_component(e, a);
                    e
                })
                .collect();
            let dt = 1.0 / 60.0;
            let mut nearest = f32::INFINITY;
            for _ in 0..(14.0 / dt) as usize {
                ai_navigation_system(&world, dt);
                let moves: Vec<(Entity, Vec3)> = {
                    let v = world.query::<&Velocity>();
                    ids.iter()
                        .map(|&id| (id, v.get(id).unwrap().linear))
                        .collect()
                };
                let mut t = world.query_mut::<&mut Transform>();
                for (id, vel) in moves {
                    t.get_mut(id).unwrap().position += vel * dt;
                }
                drop(t);
                let t = world.query::<&Transform>();
                nearest = nearest.min(
                    (t.get(ids[0]).unwrap().position - t.get(ids[1]).unwrap().position).length(),
                );
            }
            let arrived = ids.iter().all(|&id| {
                world
                    .query::<&NavAgent>()
                    .get(id)
                    .is_some_and(|a| a.target.is_none())
            });
            (nearest, arrived)
        };
        let (avoiding, arrived) = closest(NavAgent::default());
        assert!(
            avoiding >= 0.8 - 0.05,
            "they came {avoiding} m apart, under their bodies' 0.8 m"
        );
        assert!(arrived, "both arrived");
        let (blind, blind_arrived) = closest(NavAgent::default().without_avoidance());
        assert!(!blind_arrived && blind < avoiding, "without avoidance they meet and stay stuck face to face: {blind} m apart, arrived {blind_arrived}");
    }

    /// Separation is the agent's own: two agents walking side by side 1 m apart are pushed apart
    /// by the default 1.5 m radius, and keep their 1 m with a 0.8 m radius or a weight of 0 —
    /// what a formation spaced tighter than 1.5 m needs. A scene written before the fields
    /// existed loads with the defaults.
    #[test]
    fn separation_radius_and_weight_are_per_agent() {
        let gap_after = |agent: NavAgent| {
            let mut world = World::new();
            world.insert_resource({
                let mut g = NavGrid::centred_on(1.0, 80, 20, Vec3::ZERO);
                g.needs_rebuild = false;
                g
            });
            let mut ids = Vec::new();
            for z in [-0.5f32, 0.5] {
                let e = world.spawn();
                world.add_component(e, Transform::new(Vec3::new(0.0, 0.0, z)));
                world.add_component(e, Velocity::default());
                let mut a = agent.clone();
                a.target = Some(Vec3::new(30.0, 0.0, z));
                world.add_component(e, a);
                ids.push(e);
            }
            let dt = 1.0 / 60.0;
            for _ in 0..60 {
                ai_navigation_system(&world, dt);
                let moves: Vec<(Entity, Vec3)> = {
                    let v = world.query::<&Velocity>();
                    ids.iter()
                        .map(|&id| (id, v.get(id).unwrap().linear))
                        .collect()
                };
                let mut t = world.query_mut::<&mut Transform>();
                for (id, vel) in moves {
                    t.get_mut(id).unwrap().position += vel * dt;
                }
            }
            let t = world.query::<&Transform>();
            assert!(t.get(ids[0]).unwrap().position.x > 1.0, "they walk");
            (t.get(ids[1]).unwrap().position.z - t.get(ids[0]).unwrap().position.z).abs()
        };
        let pushed = gap_after(NavAgent::default());
        let tight = gap_after(NavAgent::default().with_separation(0.8, 1.5));
        let off = gap_after(NavAgent::default().with_separation(1.5, 0.0));
        assert!(
            pushed > 1.1,
            "the default 1.5 m radius pushes 1 m neighbours apart: {pushed}"
        );
        assert!(
            (tight - 1.0).abs() < 1e-3,
            "a 0.8 m radius leaves 1 m alone: {tight}"
        );
        assert!(
            (off - 1.0).abs() < 1e-3,
            "weight 0 leaves them alone: {off}"
        );

        let old: NavAgent = serde_json::from_str(
            r#"{"target":null,"max_speed":5.0,"steering_force":10.0,"arrival_radius":0.5}"#,
        )
        .expect("a pre-separation scene row");
        assert_eq!((old.separation_radius, old.separation_weight), (1.5, 1.5));
    }

    /// The bucketed neighbour lookup gives what a scan of every agent gives, to the bit. A crowd
    /// of mixed radii (0.4–3 m) is stepped twice: once as it is, and once beside a far-off agent
    /// with a 1000 m radius, which widens the buckets until they hold the whole crowd — a full
    /// scan in agent order. The crowd's velocities must not differ in a single bit.
    #[test]
    fn bucketed_neighbours_match_a_full_scan_bit_for_bit() {
        use gizmo_math::Rng;
        let crowd = |far_radius: f32| -> Vec<Vec3> {
            let mut world = World::new();
            world.insert_resource({
                let mut g = NavGrid::centred_on(1.0, 2048, 64, Vec3::ZERO);
                g.needs_rebuild = false;
                g
            });
            let mut rng = Rng::new(7);
            let mut ids = Vec::new();
            for _ in 0..120 {
                let e = world.spawn();
                world.add_component(
                    e,
                    Transform::new(Vec3::new(rng.range(-6.0..6.0), 0.0, rng.range(-6.0..6.0))),
                );
                world.add_component(
                    e,
                    Velocity {
                        linear: Vec3::new(rng.range(-1.0..1.0), 0.0, rng.range(-1.0..1.0)),
                        ..Default::default()
                    },
                );
                let mut a = NavAgent::default().with_separation(rng.range(0.4..3.0), 1.5);
                a.target = Some(Vec3::new(20.0, 0.0, rng.range(-5.0..5.0)));
                world.add_component(e, a);
                ids.push(e);
            }
            let far = world.spawn();
            world.add_component(far, Transform::new(Vec3::new(900.0, 0.0, 0.0)));
            world.add_component(far, Velocity::default());
            world.add_component(far, NavAgent::default().with_separation(far_radius, 1.5));
            ai_navigation_system(&world, 1.0 / 60.0);
            let v = world.query::<&Velocity>();
            ids.iter().map(|&id| v.get(id).unwrap().linear).collect()
        };
        let bucketed = crowd(0.5);
        let scanned = crowd(1000.0);
        let differ = bucketed
            .iter()
            .zip(&scanned)
            .filter(|(a, b)| a.to_array().map(f32::to_bits) != b.to_array().map(f32::to_bits))
            .count();
        assert_eq!(
            differ,
            0,
            "{differ} of {} velocities differ from the full scan",
            bucketed.len()
        );
        assert!(
            bucketed.iter().any(|v| v.z.abs() > 0.5),
            "the crowd is pushed at all"
        );
    }

    /// A crowd spawned together plans together once, and then spreads out: after the first
    /// frame, no frame replans more than a few agents more than its share of the interval —
    /// where all 300 used to replan on every 30th frame.
    #[test]
    fn a_crowd_spreads_its_replans_over_the_interval() {
        let mut world = World::new();
        world.insert_resource({
            let mut g = NavGrid::centred_on(1.0, 128, 128, Vec3::ZERO);
            g.needs_rebuild = false;
            g
        });
        let mut ids = Vec::new();
        for i in 0..300u32 {
            let e = world.spawn();
            world.add_component(
                e,
                Transform::new(Vec3::new(
                    (i % 20) as f32 * 1.2 - 30.0,
                    0.0,
                    (i / 20) as f32 * 1.2 - 30.0,
                )),
            );
            world.add_component(e, Velocity::default());
            let mut a = NavAgent::default();
            a.target = Some(Vec3::new(50.0, 0.0, 50.0));
            world.add_component(e, a);
            ids.push(e);
        }
        let timers = |world: &World| -> Vec<f32> {
            let agents = world.query::<&NavAgent>();
            ids.iter()
                .map(|&id| agents.get(id).unwrap().recalc.timer)
                .collect()
        };
        let dt = 1.0 / 60.0;
        ai_navigation_system(&world, dt);
        let mut worst = 0;
        for _ in 0..90 {
            let before = timers(&world);
            ai_navigation_system(&world, dt);
            // A replan reloads the timer, so it goes up; otherwise it only counts down.
            let replanned = timers(&world)
                .iter()
                .zip(&before)
                .filter(|(after, b)| after > b)
                .count();
            worst = worst.max(replanned);
        }
        // 300 agents over a 30-frame interval is 10 a frame; the golden-ratio slots are not
        // perfectly even, so allow some bunching — but nothing like 300.
        assert!(worst <= 30, "{worst} agents replanned on one frame");
    }

    /// An agent sent to the cell it stands in arrives — target cleared, `Reached` — instead of
    /// staying `Moving` with the target set forever (its route is empty, and only the route-
    /// following branch used to check for arrival). A patrol whose first point is where the guard
    /// starts depended on it.
    #[test]
    fn an_agent_sent_to_its_own_cell_arrives() {
        let (mut world, e) =
            world_with_agent(Vec3::new(3.5, 0.0, 3.5), Some(Vec3::new(3.6, 0.0, 3.4)));
        world.insert_resource({
            let mut g = NavGrid::centred_on(1.0, 16, 16, Vec3::ZERO);
            g.needs_rebuild = false;
            g
        });
        ai_navigation_system(&world, 1.0 / 60.0);
        let agents = world.query::<&NavAgent>();
        let agent = agents.get(e).unwrap();
        // `Reached` on the step it arrives; the next one, with no target, is `Idle`.
        assert_eq!((agent.target, agent.state), (None, NavAgentState::Reached));
    }

    /// An agent with nothing to do is damped, not steered — the same call, the other branch.
    #[test]
    fn an_agent_without_a_target_is_brought_to_a_stop() {
        let (mut world, e) = world_with_agent(Vec3::ZERO, None);
        {
            let mut velocities = world.query_mut::<&mut Velocity>();
            velocities.get_mut(e).unwrap().linear = Vec3::new(4.0, 0.0, 0.0);
        }

        for _ in 0..30 {
            ai_frame(&mut world, 1.0 / 60.0);
        }

        let velocities = world.query::<&Velocity>();
        assert!(velocities.get(e).unwrap().linear.length() < 0.5);
    }

    /// A target walled in on every side: the search fails, `route_failed` says so, and the next
    /// search waits for the schedule instead of running again on every frame (the timer counts
    /// down rather than being reloaded each frame — measured before: ~950 of 4000 agents
    /// re-searching every frame on a cluttered grid).
    #[test]
    fn an_unreachable_target_is_not_searched_for_every_frame() {
        let mut world = World::new();
        let mut grid = NavGrid::new(1.0, 20, 20);
        // A ring of walls around cell (15, 15).
        for (x, z) in [
            (14, 14),
            (15, 14),
            (16, 14),
            (14, 15),
            (16, 15),
            (14, 16),
            (15, 16),
            (16, 16),
        ] {
            grid.add_obstacle_world(Vec3::new(x as f32 + 0.5, 0.0, z as f32 + 0.5));
        }
        grid.needs_rebuild = false;
        world.insert_resource(grid);
        let e = world.spawn();
        world.add_component(e, Transform::new(Vec3::new(2.5, 0.0, 2.5)));
        world.add_component(e, Velocity::default());
        let mut agent = NavAgent::new(2.0, 8.0, 0.3);
        agent.set_target(Vec3::new(15.5, 0.0, 15.5));
        world.add_component(e, agent);
        let dt = 1.0 / 60.0;
        ai_navigation_system(&world, dt);
        assert!(world.query::<&NavAgent>().get(e).unwrap().route_failed());
        // Each search reloads the timer; between searches it only counts down. Half a second of
        // frames holds one scheduled search (interval 0.5 s) and maybe the phase-shortened first.
        let mut timers = Vec::new();
        for _ in 0..30 {
            ai_navigation_system(&world, dt);
            timers.push(world.query::<&NavAgent>().get(e).unwrap().recalc.timer);
        }
        let searches = timers.windows(2).filter(|w| w[1] >= w[0]).count();
        assert!(
            searches <= 2,
            "{searches} searches in 30 frames: timers {timers:?}"
        );
        // A reachable target clears the flag.
        world
            .query_mut::<&mut NavAgent>()
            .get_mut(e)
            .unwrap()
            .set_target(Vec3::new(8.5, 0.0, 2.5));
        ai_navigation_system(&world, dt);
        let a = world.query::<&NavAgent>().get(e).cloned().unwrap();
        assert!(!a.route_failed() && a.path_len() > 0);
    }

    /// **A crowd after someone it cannot get to costs next to nothing.** 240 in a hall, their prey walking
    /// about a room shut off from it: every step of it is a new target, and a new search each, which
    /// flooded the hall to find no way out.
    #[test]
    #[ignore = "a measurement"]
    fn a_crowd_after_an_unreachable_target() {
        let mut world = World::new();
        let mut grid = NavGrid::new(0.5, 72, 40);
        for z in 0..40 {
            grid.add_obstacle_world(Vec3::new(26.25, 0.0, z as f32 * 0.5 + 0.25));
        }
        grid.needs_rebuild = false;
        world.insert_resource(grid);
        let crowd: Vec<_> = (0..240)
            .map(|i| {
                let at = Vec3::new(1.0 + (i % 24) as f32, 0.0, 1.0 + (i / 24) as f32 * 1.8);
                let e = world.spawn();
                world.add_component(e, Transform::new(at));
                world.add_component(e, Velocity::default());
                world.add_component(e, NavAgent::new(3.0, 8.0, 0.3));
                e
            })
            .collect();
        let mut times = Vec::new();
        for frame in 0..300 {
            let turn = frame as f32 / 60.0;
            for (i, &e) in crowd.iter().enumerate() {
                // (each a place of its own round the prey, as a game spreads them)
                let round = i as f32 * 0.7;
                let prey = Vec3::new(31.0 + 2.0 * turn.cos(), 0.0, 10.0 + 6.0 * turn.sin());
                let mut agents = world.query_mut::<&mut NavAgent>();
                agents.get_mut(e).unwrap().target =
                    Some(prey + Vec3::new(round.cos(), 0.0, round.sin()));
            }
            let began = std::time::Instant::now();
            ai_navigation_system(&world, 1.0 / 60.0);
            times.push(began.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(f64::total_cmp);
        println!(
            "mean {:.2} ms, worst {:.2} ms",
            times.iter().sum::<f64>() / times.len() as f64,
            times[times.len() - 1]
        );
    }

    /// The searches run in parallel and give every agent the route a search of its own gives,
    /// the same on every run.
    #[test]
    fn a_crowd_gets_the_routes_a_search_each_would_give() {
        let build = || {
            let mut world = World::new();
            let mut grid = NavGrid::new(1.0, 40, 40);
            for i in 0..40 {
                grid.add_obstacle_world(Vec3::new(20.5, 0.0, i as f32 + 0.5));
            }
            grid.remove_obstacle_world(Vec3::new(20.5, 0.0, 30.5));
            grid.needs_rebuild = false;
            world.insert_resource(grid);
            let mut ids = Vec::new();
            for i in 0..120u32 {
                let e = world.spawn();
                let start = Vec3::new((i % 15) as f32 + 2.5, 0.0, (i / 15) as f32 * 4.0 + 2.5);
                world.add_component(e, Transform::new(start));
                world.add_component(e, Velocity::default());
                let mut a = NavAgent::new(2.0, 8.0, 0.3);
                a.set_target(Vec3::new(35.5, 0.0, (i % 40) as f32 + 0.5));
                world.add_component(e, a);
                ids.push((e, start, Vec3::new(35.5, 0.0, (i % 40) as f32 + 0.5)));
            }
            (world, ids)
        };
        let (world, ids) = build();
        ai_navigation_system(&world, 1.0 / 60.0);
        let grid = world.get_resource::<NavGrid>().unwrap();
        for &(id, start, target) in &ids {
            let alone = grid
                .find_smooth_path(start, target)
                .map(|p| p.len())
                .unwrap_or(0);
            assert_eq!(
                world.query::<&NavAgent>().get(id).unwrap().path_len(),
                alone,
                "agent {id}"
            );
        }
        drop(grid);
        let (again, _) = build();
        ai_navigation_system(&again, 1.0 / 60.0);
        for &(id, ..) in &ids {
            assert_eq!(
                world.query::<&Velocity>().get(id).unwrap().linear,
                again.query::<&Velocity>().get(id).unwrap().linear,
                "agent {id} differs between two runs"
            );
        }
    }
}
