//! ECS components for grid navigation.
//!
//! [`NavAgent`] is the per-entity navigation state: a destination, the waypoint list
//! computed for it, and the tuning values that turn that list into a velocity. It is a
//! plain data component — it never moves anything by itself. All of it is driven by
//! [`crate::system::ai_navigation_system`], which requires the entity to also carry a
//! `Transform` and a `Velocity`; an agent on an entity missing either is skipped
//! entirely.
//!
//! Navigation is planar: the system overwrites the target's `y` with the agent's own `y` and
//! zeroes `Velocity::linear.y` on every update in which it steers. Pathfinding and steering
//! are therefore done entirely in XZ and never contribute vertical velocity — the agent's
//! height is whatever the rest of the pipeline leaves it at. On a grid lying in the XY plane
//! ([`NavPlane::Xy`](crate::pathfinding::NavPlane::Xy)) it is `z` that is kept and zeroed, and
//! the agent is steered in X and Y.

use gizmo_math::Vec3;

/// What an agent is currently doing, as last written by
/// [`crate::system::ai_navigation_system`].
///
/// This is an output of the navigation system, not an input: assigning it yourself has
/// no effect beyond the next update, which recomputes it from the target and path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum NavAgentState {
    /// No destination set. The navigation system damps `Velocity::linear` toward zero
    /// (multiplying it by `1 - min(dt * 5, 1)` each update) and does nothing else.
    ///
    /// This is the state of a freshly constructed agent, and the state a **loaded** one starts
    /// in: a scene stores what an agent *is*, not what it was doing when someone pressed ⏹.
    #[default]
    Idle,
    /// Following a path, or — when no path could be computed — steering straight at the
    /// target. Both cases look identical from here; use [`NavAgent::path_len`] to tell
    /// them apart.
    Moving,
    /// The agent arrived at its destination during the last update. The same update
    /// clears [`NavAgent::target`], so the *next* update sees no target and switches to
    /// [`NavAgentState::Idle`] — this state is visible for one update only.
    Reached,
    /// Set when the agent has stayed within 5 cm of its last recorded position for more
    /// than 2 seconds (both thresholds are hard-coded in the navigation system); the
    /// current path is dropped so a fresh one is computed.
    ///
    /// Transient in practice: the same agent update continues on to steer and overwrites
    /// the state with [`NavAgentState::Moving`] or [`NavAgentState::Reached`] before it
    /// returns, so an observer running after the navigation system will not see `Stuck`.
    /// To detect a blocked agent from outside, watch [`NavAgent::stuck_timer`] instead.
    Stuck,
}

/// Bookkeeping that decides when an agent's path is thrown away and recomputed.
///
/// Recomputation is not free (a full A* query per agent), so it is rate-limited by
/// `timer`/`interval` and additionally forced whenever the destination has moved far
/// enough that the old waypoints are worthless.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct NavAgentRecalcState {
    /// Seconds remaining until the next scheduled recalculation. Counts *down* by `dt`
    /// each update; at `<= 0.0` a new path is computed and it is reloaded with
    /// `interval`. Setting it to `0.0` (as [`NavAgent::set_target`] does) forces a
    /// recalculation on the next update.
    pub timer: f32,
    /// Seconds between scheduled recalculations, i.e. the value `timer` is reset to.
    /// `0.0` means recompute the path every single update.
    pub interval: f32,
    /// Destination the current path was computed for, in world space (metres), with `y`
    /// already flattened to the agent's own height.
    ///
    /// If the live target has since moved more than 2 metres from this point, a
    /// recalculation is forced regardless of `timer`. `None` also forces one, which is
    /// why a newly created agent paths immediately.
    pub last_target_pos: Option<Vec3>,
    /// What spreads this agent's replans over `interval` (see [`NavAgent::with_phase_key`]);
    /// `None` spreads them by the agent's entity id.
    pub phase_key: Option<u32>,
}

fn one() -> f32 {
    1.0
}

impl Default for NavAgentRecalcState {
    /// The seeding [`NavAgent::new`] does: replan immediately, then twice a second.
    ///
    /// Written out rather than derived, and the difference is not cosmetic — a derived `Default`
    /// would give `interval: 0.0`, which means **recompute the path every single update**, i.e. a
    /// full A* query per agent per frame. This value is what a loaded agent gets, because the
    /// replan schedule is skipped by serde (see [`NavAgent`]).
    fn default() -> Self {
        Self {
            timer: 0.0,
            interval: 0.5,
            last_target_pos: None,
            phase_key: None,
        }
    }
}

/// A path-following agent: where it wants to go, the route it is taking, and how hard it
/// is allowed to steer.
///
/// Attach it alongside a `Transform` and a `Velocity`: the navigation system reads the
/// transform and writes only `Velocity::linear`, never the transform itself. An agent on
/// an entity missing either component is skipped.
///
/// The waypoint list is private — it is owned by the navigation system, which replaces it
/// on every recalculation. Use [`set_path`](Self::set_path) /
/// [`clear_path`](Self::clear_path) to write it and
/// [`current_waypoint`](Self::current_waypoint) / [`path_len`](Self::path_len) /
/// [`path_index`](Self::path_index) to read it.
/// # What a scene file keeps
///
/// The **tuning** — `max_speed`, `steering_force`, `arrival_radius` — and the `target`, because
/// those are what an author sets. Everything else is skipped: the path, the cursor into it, the
/// state, the replan timer, the stall detector. Those describe a moment in a running simulation,
/// and a file that carried them would load an agent that believes it is halfway along a route
/// through a level that has just been rebuilt from scratch. (The same rule `AudioSource` needed
/// for its sink id, and for the same reason: runtime state outlives nothing.)
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct NavAgent {
    /// Destination in world space, metres. `None` means "stand still" — the agent is
    /// parked in [`NavAgentState::Idle`] and its velocity is damped out.
    ///
    /// The `y` component is ignored: the navigation system substitutes the agent's own
    /// height before pathing and steering, so only XZ matters
    /// (on an XY grid, the same of `z`).
    ///
    /// Cleared automatically on arrival, so an agent that has finished its journey is
    /// indistinguishable from one that was never given a destination. Prefer
    /// [`set_target`](Self::set_target) over assigning this directly: a raw assignment
    /// does not reset the recalculation timer, and a new destination within 2 metres of
    /// the old one is not far enough to force a recalculation on its own, so the agent
    /// may keep following the stale route until the timer next expires.
    #[serde(default)]
    pub target: Option<Vec3>,
    #[serde(skip)]
    path: Vec<Vec3>,
    /// The last route search for the current target found nothing — see
    /// [`route_failed`](Self::route_failed).
    #[serde(skip)]
    route_failed: bool,
    /// The target the last failed search was for (`recalc.last_target_pos` then).
    #[serde(skip)]
    failed_target: Option<Vec3>,
    #[serde(skip)]
    current_path_index: usize, // path.remove(0) yerine indeks takibi — O(1)
    /// Last state written by the navigation system. See [`NavAgentState`] — writing it
    /// yourself does not steer the agent.
    #[serde(skip)]
    pub state: NavAgentState,
    /// When the current route is thrown away and replanned. The navigation system only
    /// advances this while [`target`](Self::target) is `Some`, so an idle agent's timer
    /// does not tick down and its path is never replaced. [`NavAgent::new`] seeds it with
    /// `timer: 0.0`, `interval: 0.5` s and `last_target_pos: None`, which is what makes
    /// the first update after a target is set plan immediately.
    #[serde(skip)]
    pub recalc: NavAgentRecalcState,
    /// Speed cap in metres per second. Applied twice: as the magnitude of the desired
    /// velocity the steering behaviours aim for, and as a hard clamp on
    /// `Velocity::linear` after the steering force has been integrated — so the agent
    /// cannot be accelerated past it by its own steering.
    ///
    /// It is not a cap on the entity's velocity in general — the clamp is applied only
    /// while the navigation system is running, so anything else that writes the
    /// velocity in between is free to exceed it.
    pub max_speed: f32,
    /// Maximum magnitude of the steering vector, in metres per second squared.
    ///
    /// Despite the name this is an acceleration limit, not a newton force — mass is
    /// never involved: each update the velocity turns toward the desired one (route plus
    /// separation) by at most `steering_force * dt`. Larger values mean faster starts,
    /// stops and turns; small values make the agent overshoot its waypoints.
    pub steering_force: f32,
    /// Waypoint switching distance in metres: once the agent is closer than this to its
    /// current waypoint, the cursor advances to the next one.
    ///
    /// It doubles as the tolerance for the final destination (the `arrive` behaviour
    /// starts slowing down at `2 * arrival_radius`), and there is an anti-stall rule
    /// that also advances the cursor when the agent has nearly stopped
    /// (< 0.2 m/s) within `2.5 * arrival_radius` of the waypoint after making no progress for
    /// half a second ([`stuck_timer`](Self::stuck_timer)) — so an agent in a crowd round its
    /// destination may end up to `2.5 * arrival_radius` short of it.
    ///
    /// Acceptance is a distance test performed once per update, so a radius smaller than
    /// the distance covered in one update at `max_speed` can be stepped straight over,
    /// leaving the agent to overshoot and turn back.
    pub arrival_radius: f32,
    /// Metres: other agents closer than this push this one away (`radius / distance − 1` each, so
    /// the push grows as they close). Default 1.5. A formation spaced tighter than this is pushed apart
    /// to it — set it below the spacing.
    #[serde(default = "NavAgent::default_separation_radius")]
    pub separation_radius: f32,
    /// How strongly the push counts against the agent's own way: the push velocity (up to
    /// `max_speed`) times this is added to the route's, the sum capped at `max_speed`. Default 1.5;
    /// `0` lets agents pass through one another.
    #[serde(default = "NavAgent::default_separation_weight")]
    pub separation_weight: f32,
    /// Whom the separation pushes off: with a group, only agents of the same group — a side's own
    /// units keep apart without pushing off the enemies they fight. `None` (the default): every
    /// agent. Avoidance is not limited by it.
    #[serde(default)]
    pub separation_group: Option<u32>,
    /// Whether, standing with nowhere to go, it steps out of the way of agents that have
    /// somewhere to go and walk into it. Off (the default), an idle agent is a post the others go
    /// round — in a formation the first to stand at their places wall in the slots behind them.
    /// Set with [`yielding`](Self::yielding).
    #[serde(default)]
    pub yields: bool,
    /// The key it carries: the gates it walks through (`NavGrid::set_gate_world`) — a team's or a
    /// player's. `None` (the default): every gate is closed to it.
    #[serde(default)]
    pub pass_key: Option<u32>,
    /// How it moves: on land (the default) or afloat with a draught — the ground its routes cross
    /// (`NavGrid::set_surface_world`). Agents afloat and agents ashore neither avoid nor push one
    /// another. Set with [`with_travel`](Self::with_travel).
    #[serde(default)]
    pub travel: crate::pathfinding::Travel,
    /// How much it gains from fast ground (`NavGrid::set_speed_world`): on ground of speed `s` it
    /// moves `1 + (s − 1) × road_affinity` times its top speed. 1 (the default) takes the ground
    /// as it is; a cart built for roads more (a stone road's +50% is +75% to an ox cart at 1.5).
    #[serde(default = "one")]
    pub road_affinity: f32,
    /// A factor on top of that on any fast ground, whatever its speed: 1.1 is a tenth faster on
    /// every road (a nation whose post roads speed everyone on them). 1, the default, adds nothing;
    /// open ground (speed 1 or less) never takes it.
    #[serde(default = "one")]
    pub road_bonus: f32,
    /// Where a yielding agent last arrived: pushed aside, it walks back once nobody presses on it.
    /// A new order clears it. Runtime, not saved.
    #[serde(skip)]
    pub holds: Option<Vec3>,
    /// The goal of the group this agent moves with — a formation ordered somewhere, each to its
    /// own slot: its route comes off the group's one flow field to there, until its own
    /// [`target`](Self::target) is in sight. Set with [`set_target_in_group`](Self::set_target_in_group);
    /// [`set_target`](Self::set_target) and [`clear_target`](Self::clear_target) clear it. Runtime,
    /// not saved.
    #[serde(skip)]
    pub flow_goal: Option<Vec3>,
    /// A pace the agent keeps under its own top speed — a group's, the slowest member's. Set by
    /// [`set_target_in_group`](Self::set_target_in_group), cleared by an order of its own. Runtime,
    /// not saved.
    #[serde(skip)]
    pub speed_cap: Option<f32>,
    /// Whether the agent picks its velocity so as not to run into other agents over the next
    /// [`time_horizon`](Self::time_horizon) seconds — reciprocal collision avoidance
    /// ([`crate::avoidance`]), after following its route. On by default. Off, an agent still
    /// separates (above) but walks into one coming the other way, and the agents around it treat it
    /// as one that will not step aside.
    #[serde(default = "NavAgent::default_avoidance")]
    pub avoidance: bool,
    /// The agent's body radius for avoidance, metres. Default 0.4 — a person.
    #[serde(default = "NavAgent::default_radius")]
    pub radius: f32,
    /// How far ahead avoidance looks, seconds. Default 1.5: longer starts swerving earlier and
    /// is more cautious in a crowd; shorter leaves it late.
    #[serde(default = "NavAgent::default_time_horizon")]
    pub time_horizon: f32,
    /// Seconds accumulated since the agent last made meaningful progress toward its current
    /// target. Zero, with `last_agent_pos` cleared, whenever the agent has no target: the count
    /// belongs to one order.
    ///
    /// It grows while the agent stays within 5 cm of `last_agent_pos` and is reset to
    /// zero the moment it moves further than that. Note that the reference point is not
    /// last update's position but the last position at which progress was recorded, so
    /// this measures genuine stalling rather than a single slow update. Crossing 2
    /// seconds triggers [`NavAgentState::Stuck`], but the timer keeps climbing until the
    /// agent actually moves.
    #[serde(skip)]
    pub stuck_timer: f32,
    /// Reference position for stall detection, in world space (metres) — the last place
    /// the agent was seen to have made progress, not necessarily its position last
    /// update.
    ///
    /// `None` until the navigation system first observes the agent, at which point it is
    /// seeded from the transform.
    #[serde(skip)]
    pub last_agent_pos: Option<Vec3>,
}

impl NavAgent {
    /// Whether the last route search toward the current target found **no route** — the target
    /// is walled off, or stands in a wall. The agent then steers straight at it (as the
    /// [`Moving`](NavAgentState::Moving) docs say) and searches again only on its schedule, when
    /// the grid changes or when the target moves; until 2026-11-04 it searched again on every
    /// frame. A game can use this to say "can't get there".
    pub fn route_failed(&self) -> bool {
        self.route_failed
    }

    /// Records the last route search's outcome. For a failure, returns whether it repeats the one
    /// before for the same target: the agent searching again on its schedule for a place it could
    /// not reach — news once, not on every retry.
    pub(crate) fn set_route_failed(&mut self, failed: bool) -> bool {
        let repeat =
            failed && self.route_failed && self.failed_target == self.recalc.last_target_pos;
        self.route_failed = failed;
        self.failed_target = if failed {
            self.recalc.last_target_pos
        } else {
            None
        };
        repeat
    }

    /// Builds an idle agent: no destination, no path, [`NavAgentState::Idle`], and a
    /// recalculation interval of 0.5 s.
    ///
    /// `max_speed` is in metres per second, `steering_force` in metres per second
    /// squared, `arrival_radius` in metres; see the corresponding fields for what each
    /// one controls. The values are stored verbatim — nothing is validated or clamped.
    /// A non-negative `max_speed` is assumed: the speed clamp compares against it
    /// directly, so a negative value flips the agent's velocity every update instead of
    /// limiting it.
    pub fn new(max_speed: f32, steering_force: f32, arrival_radius: f32) -> Self {
        Self {
            target: None,
            path: Vec::new(),
            route_failed: false,
            failed_target: None,
            current_path_index: 0,
            state: NavAgentState::Idle,
            recalc: NavAgentRecalcState::default(),
            max_speed,
            steering_force,
            arrival_radius,
            separation_radius: Self::default_separation_radius(),
            separation_weight: Self::default_separation_weight(),
            separation_group: None,
            yields: false,
            pass_key: None,
            travel: crate::pathfinding::Travel::Land,
            road_affinity: 1.0,
            road_bonus: 1.0,
            holds: None,
            flow_goal: None,
            speed_cap: None,
            avoidance: Self::default_avoidance(),
            radius: Self::default_radius(),
            time_horizon: Self::default_time_horizon(),
            stuck_timer: 0.0,
            last_agent_pos: None,
        }
    }

    /// The same agent with its own separation — see
    /// [`separation_radius`](Self::separation_radius) and
    /// [`separation_weight`](Self::separation_weight). Negative values are taken as 0.
    #[must_use]
    pub fn with_separation(mut self, radius: f32, weight: f32) -> Self {
        self.separation_radius = radius.max(0.0);
        self.separation_weight = weight.max(0.0);
        self
    }

    /// Separates this agent only from agents of `group` (see
    /// [`separation_group`](Self::separation_group)): one side's units keep apart from each other
    /// and close freely with the other side's. Until 2026-11-30 separation pushed off every
    /// neighbour: spacing a game's riders by their size kept its spearmen off the riders they were
    /// fighting (Sovereignty).
    #[must_use]
    pub fn with_separation_group(mut self, group: u32) -> Self {
        self.separation_group = Some(group);
        self
    }

    /// The same agent moving as `travel` — a boat's routes keep to the water deep enough for it
    /// (see [`travel`](Self::travel)).
    #[must_use]
    pub fn with_travel(mut self, travel: crate::pathfinding::Travel) -> Self {
        self.travel = travel;
        self
    }

    /// Who it is to a route: how it travels and the gates it opens.
    pub fn mover(&self) -> crate::pathfinding::Mover {
        crate::pathfinding::Mover::new(self.travel, self.pass_key)
    }

    /// Makes the agent step aside, when idle, for agents walking into it (see
    /// [`yields`](Self::yields)).
    pub fn yielding(mut self) -> Self {
        self.yields = true;
        self
    }

    /// Spreads this agent's replans by `key` instead of by its entity id.
    ///
    /// After a forced replan (spawned, ordered, a wall moved) an agent's next scheduled one falls
    /// at its own phase of the replan interval, so a crowd ordered together does not replan
    /// together every interval. The phase came from the entity id alone — and an entity id
    /// depends on everything else ever spawned and despawned in the world: a game's effects, its
    /// views, its interface. A simulation that must come out the same from the same orders — on
    /// a server and on a client, in a replay — gives each agent its own stable id here.
    #[must_use]
    pub fn with_phase_key(mut self, key: u32) -> Self {
        self.recalc.phase_key = Some(key);
        self
    }

    fn default_separation_radius() -> f32 {
        1.5
    }

    fn default_avoidance() -> bool {
        true
    }

    fn default_radius() -> f32 {
        0.4
    }

    fn default_time_horizon() -> f32 {
        1.5
    }

    /// The same agent avoiding others with a body of `radius` metres, looking `time_horizon`
    /// seconds ahead — see [`avoidance`](Self::avoidance).
    #[must_use]
    pub fn with_avoidance(mut self, radius: f32, time_horizon: f32) -> Self {
        self.avoidance = true;
        self.radius = radius.max(0.0);
        self.time_horizon = time_horizon.max(0.05);
        self
    }

    /// The same agent not avoiding others — see [`avoidance`](Self::avoidance).
    #[must_use]
    pub fn without_avoidance(mut self) -> Self {
        self.avoidance = false;
        self
    }

    fn default_separation_weight() -> f32 {
        1.5
    }

    /// Replaces the waypoint list and rewinds the cursor to the first waypoint.
    ///
    /// `path` is a sequence of world-space points in metres ordered from the agent
    /// outward, ending at the destination. Passing an empty vector is legal and leaves
    /// the agent [`is_done`](Self::is_done) — it will then steer straight at
    /// [`target`](Self::target) with no route.
    ///
    /// Neither the target nor the state is touched, so this does not by itself make an
    /// idle agent move. While [`target`](Self::target) is `None` the navigation system
    /// skips the agent before it looks at the path at all, so a hand-written route
    /// survives indefinitely; once a target is set, the system replaces it at the next
    /// recalculation — at the latest after [`NavAgentRecalcState::interval`] seconds.
    pub fn set_path(&mut self, path: Vec<Vec3>) {
        self.path = path;
        self.current_path_index = 0;
    }

    /// Discards the current route and rewinds the cursor.
    ///
    /// This does *not* stop the agent: [`target`](Self::target) survives, and an empty
    /// path forces a recalculation on the very next update, so the route comes straight
    /// back. If no path can be found the agent steers directly at the target instead.
    /// Use [`clear_target`](Self::clear_target) to actually halt.
    pub fn clear_path(&mut self) {
        self.path.clear();
        self.current_path_index = 0;
    }

    /// Stops the agent: clears the destination AND the current path. Clearing only the
    /// path (see [`clear_path`](Self::clear_path)) leaves `target` set, so the navigation system just
    /// recomputes the path and keeps moving — use this to actually halt the agent.
    pub fn clear_target(&mut self) {
        self.target = None;
        self.flow_goal = None;
        self.speed_cap = None;
        self.holds = None;
        self.clear_path();
    }

    /// The waypoint currently being steered towards, in world space (metres), or `None`
    /// once the route has been walked to the end (equivalently, when
    /// [`is_done`](Self::is_done) is `true`).
    ///
    /// This is the *next* point to reach, not the last one passed.
    pub fn current_waypoint(&self) -> Option<&Vec3> {
        self.path.get(self.current_path_index)
    }

    /// Moves the cursor to the next waypoint.
    ///
    /// Purely an index bump: it does not check that the current waypoint was actually
    /// reached, and it does not saturate at the end of the route — calling it on a
    /// finished path just pushes the cursor further past the end, which
    /// [`is_done`](Self::is_done) and [`current_waypoint`](Self::current_waypoint)
    /// handle without panicking. No waypoint is ever removed, so
    /// [`path_len`](Self::path_len) is unaffected.
    pub fn advance(&mut self) {
        self.current_path_index += 1;
    }

    /// Whether the route has been exhausted — the cursor is at or past the last
    /// waypoint.
    ///
    /// Also `true` when there is no path at all, so a freshly constructed agent is
    /// "done". This means "nothing left to follow", not "arrived": the agent may still
    /// be far from [`target`](Self::target), and the navigation system treats a done
    /// path as a signal to recompute one.
    pub fn is_done(&self) -> bool {
        self.current_path_index >= self.path.len()
    }

    /// Total number of waypoints in the current route, including the ones already
    /// passed. `0` when the agent has no path.
    pub fn path_len(&self) -> usize {
        self.path.len()
    }

    /// Index of the waypoint being steered towards, counting from `0` at the start of
    /// the route. Equal to or greater than [`path_len`](Self::path_len) once the route
    /// is finished, so `path_len() - path_index()` is only a valid "waypoints remaining"
    /// count while [`is_done`](Self::is_done) is `false`.
    pub fn path_index(&self) -> usize {
        self.current_path_index
    }

    /// Sets the destination (world space, metres) and forces the path to be recomputed
    /// on the next navigation update by zeroing the recalculation timer.
    ///
    /// The `y` component is ignored during navigation — the agent's own height is used
    /// instead. The existing path is deliberately *not* cleared, so the agent keeps
    /// following its old route until the recalculation replaces it rather than stalling
    /// for an update.
    pub fn set_target(&mut self, target: Vec3) {
        self.target = Some(target);
        self.flow_goal = None;
        self.speed_cap = None;
        self.holds = None;
        self.recalc.timer = 0.0; // Zorla yeniden hesaplat
    }

    /// Sends the agent to `target` as one of a group going to `group_goal` (see
    /// [`flow_goal`](Self::flow_goal)) at the group's `pace` (see [`speed_cap`](Self::speed_cap)):
    /// the whole group's routes come off one flow field.
    pub fn set_target_in_group(&mut self, target: Vec3, group_goal: Vec3, pace: Option<f32>) {
        self.target = Some(target);
        self.flow_goal = Some(group_goal);
        self.speed_cap = pace;
        self.holds = None;
        self.recalc.timer = 0.0;
    }
}

impl Default for NavAgent {
    /// A human-scale walker: 5 m/s top speed, 10 m/s² of steering authority, and a
    /// 0.5 m arrival radius.
    fn default() -> Self {
        Self::new(5.0, 10.0, 0.5)
    }
}

gizmo_core::impl_component!(NavAgent);

#[cfg(test)]
mod tests {
    use super::*;

    /// A failed search for the target the last one failed for too is a retry; a failure for a new
    /// target, or after a route was found, is news. The navigation warning counts only the news.
    #[test]
    fn a_route_failure_repeats_only_for_the_same_target() {
        let mut agent = NavAgent::default();
        agent.recalc.last_target_pos = Some(Vec3::new(1.0, 0.0, 0.0));
        assert!(!agent.set_route_failed(true), "the first failure is news");
        assert!(
            agent.set_route_failed(true),
            "the same target again is a retry"
        );
        agent.recalc.last_target_pos = Some(Vec3::new(5.0, 0.0, 0.0));
        assert!(
            !agent.set_route_failed(true),
            "a new target that fails is news"
        );
        agent.set_route_failed(false);
        assert!(
            !agent.set_route_failed(true),
            "a failure after a found route is news"
        );
        assert!(agent.route_failed());
    }

    // REGRESYON (audit round 2): ai.clear_target() hem hedefi hem path'i temizlemeli.
    // Sadece path temizlenirse target durur, ai_navigation_system yeniden hesaplayıp
    // ajanı yürütmeye devam eder.
    #[test]
    fn clear_target_clears_both_target_and_path() {
        let mut a = NavAgent::default();
        a.set_target(Vec3::new(5.0, 0.0, 0.0));
        a.set_path(vec![Vec3::ZERO, Vec3::new(1.0, 0.0, 0.0)]);
        assert!(a.target.is_some() && a.path_len() > 0);

        a.clear_target();
        assert!(a.target.is_none(), "clear_target hedefi temizlemeli");
        assert_eq!(a.path_len(), 0, "clear_target path'i de temizlemeli");
    }

    #[test]
    fn clear_path_keeps_target() {
        // Ayrımı belgeler: clear_path tek başına ajanı durdurmaz (target kalır).
        let mut a = NavAgent::default();
        a.set_target(Vec3::new(5.0, 0.0, 0.0));
        a.set_path(vec![Vec3::ZERO]);
        a.clear_path();
        assert!(a.target.is_some(), "clear_path target'ı temizlememeli");
        assert_eq!(a.path_len(), 0);
    }
}

#[cfg(test)]
mod scene_serde_tests {
    use super::*;

    /// **What a scene keeps of an agent is what an author set.**
    ///
    /// The tuning and the destination survive; the route, the cursor into it, the state and the
    /// replan schedule do not. A file that carried those would load an agent that believes it is
    /// halfway along a path through a level that has just been rebuilt.
    #[test]
    fn a_saved_agent_keeps_its_tuning_and_forgets_where_it_was() {
        let mut agent = NavAgent::new(3.5, 12.0, 0.75);
        agent.set_target(Vec3::new(4.0, 0.0, -9.0));
        agent.set_path(vec![
            Vec3::ZERO,
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(2.0, 0.0, 0.0),
        ]);
        agent.advance();
        agent.state = NavAgentState::Moving;
        agent.stuck_timer = 1.9;
        agent.last_agent_pos = Some(Vec3::new(1.0, 0.0, 0.0));

        let json = serde_json::to_string(&agent).expect("NavAgent is serializable");
        let loaded: NavAgent = serde_json::from_str(&json).expect("and round-trips");

        assert_eq!(loaded.max_speed, 3.5);
        assert_eq!(loaded.steering_force, 12.0);
        assert_eq!(loaded.arrival_radius, 0.75);
        assert_eq!(loaded.target, Some(Vec3::new(4.0, 0.0, -9.0)));

        assert_eq!(
            loaded.path_len(),
            0,
            "the route is a moment, not a property"
        );
        assert_eq!(loaded.path_index(), 0);
        assert_eq!(loaded.state, NavAgentState::Idle);
        assert_eq!(loaded.stuck_timer, 0.0);
        assert_eq!(loaded.last_agent_pos, None);
    }

    /// The replan schedule a loaded agent gets is the one `new` seeds — **not** a derived
    /// `Default`, whose `interval: 0.0` would mean a full A* query per agent per frame.
    #[test]
    fn a_loaded_agent_replans_twice_a_second_not_every_frame() {
        let json = serde_json::to_string(&NavAgent::default()).unwrap();
        let loaded: NavAgent = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.recalc.interval, NavAgent::default().recalc.interval);
        assert!(loaded.recalc.interval > 0.0, "0.0 is 'replan every update'");
        assert_eq!(
            loaded.recalc.timer, 0.0,
            "and the first update plans at once"
        );
    }

    /// A scene written before any of this loads: every skipped field has a default, so the file
    /// only has to carry what an author set.
    #[test]
    fn a_file_with_only_the_authored_fields_loads() {
        let minimal = r#"{"max_speed":6.0,"steering_force":9.0,"arrival_radius":1.0}"#;
        let agent: NavAgent = serde_json::from_str(minimal).expect("the tuning is enough");
        assert_eq!(agent.max_speed, 6.0);
        assert_eq!(agent.target, None);
        assert_eq!(agent.state, NavAgentState::Idle);
    }
}
