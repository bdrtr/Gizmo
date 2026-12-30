use crate::{
    components::{RigidBody, Velocity},
    integrator::Integrator,
    solver::ConstraintSolver,
};
use gizmo_physics_core::broadphase::SpatialHash;
use gizmo_physics_core::components::{Collider, Transform};
use gizmo_physics_core::BodyHandle;
use gizmo_physics_core::{CollisionEvent, ContactManifold, TriggerEvent};

use rustc_hash::FxHashMap;
use std::path::PathBuf;

mod construction;
#[cfg(feature = "ecs")]
pub(crate) use construction::synced_bounds;
mod entity_index_map;
mod fluid;
mod query;
mod scene_query;
mod snapshot;
mod step;
#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
// testlerde Default sonrası alan atama okunabilirlik için
mod tests;

pub use entity_index_map::EntityIndexMap;
pub use scene_query::{QueryFilter, ShapeCastHit};

/// Errors that can occur while writing a physics-world diagnostic snapshot
/// via [`PhysicsWorld::trigger_snapshot`].
#[derive(Debug)]
#[non_exhaustive]
pub enum SnapshotError {
    /// The snapshot file could not be created on disk.
    Create {
        /// Path the snapshot was being written to.
        path: PathBuf,
        /// Underlying I/O error.
        source: std::io::Error,
    },
    /// The world state could not be serialized to JSON.
    Serialize(serde_json::Error),
}

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SnapshotError::Create { path, .. } => {
                write!(
                    f,
                    "failed to create physics snapshot file '{}'",
                    path.display()
                )
            }
            SnapshotError::Serialize(_) => {
                write!(f, "failed to serialize physics snapshot to JSON")
            }
        }
    }
}

impl std::error::Error for SnapshotError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            SnapshotError::Create { source, .. } => Some(source),
            SnapshotError::Serialize(source) => Some(source),
        }
    }
}

impl From<serde_json::Error> for SnapshotError {
    fn from(e: serde_json::Error) -> Self {
        SnapshotError::Serialize(e)
    }
}

/// A world-space volume that bounds a [`GravityField`] or a [`FluidZone`].
///
/// All coordinates are world-space metres. Membership is always tested against a
/// *single point* — the body's `Transform::position`, i.e. its transform origin, which
/// coincides with the centre of mass only when `RigidBody::center_of_mass` is zero.
/// The body's collider extents play no part in the test, so a large body is either
/// wholly in or wholly out depending on where its origin sits.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum ZoneShape {
    /// Axis-aligned box. It carries no rotation, so a tilted region cannot be expressed
    /// as one.
    Box {
        /// Lower corner, world metres. Every component should be ≤ the matching
        /// component of `max`; if any axis is inverted the box is empty and
        /// [`contains`](ZoneShape::contains) is never true.
        min: gizmo_math::Vec3,
        /// Upper corner, world metres. For a [`FluidZone`] this is also the face the
        /// water surface sits on — see [`FluidZone`].
        max: gizmo_math::Vec3,
    },
    /// Ball. This is the shape both [`GravityField`] and [`FluidZone`] default to, with
    /// unit radius at the world origin.
    Sphere {
        /// Centre in world metres. Moving it moves the whole volume, including — for a
        /// [`FluidZone`] — the water surface derived from it.
        center: gizmo_math::Vec3,
        /// Radius in metres. Only its square is ever used, so a negative value behaves
        /// exactly like its absolute value; `0.0` matches only the exact centre point.
        radius: f32,
    },
}

impl ZoneShape {
    /// Whether the world-space point `p` lies inside this volume.
    ///
    /// Both variants are closed — a point exactly on the boundary counts as inside.
    /// Any NaN component in `p` or in the bounds makes the result `false`.
    pub fn contains(&self, p: gizmo_math::Vec3) -> bool {
        match self {
            ZoneShape::Box { min, max } => {
                p.x >= min.x
                    && p.x <= max.x
                    && p.y >= min.y
                    && p.y <= max.y
                    && p.z >= min.z
                    && p.z <= max.z
            }
            ZoneShape::Sphere { center, radius } => {
                (p - *center).length_squared() <= radius * radius
            }
        }
    }
}

/// A volume that replaces the world's default gravity for the bodies inside it.
///
/// Resolution is winner-takes-all, once per body per substep: of the fields whose
/// [`shape`](Self::shape) contains the body's transform origin, the one with the
/// highest [`priority`](Self::priority) supplies the entire gravity vector. If no
/// field contains it, `PhysicsWorld::integrator.gravity` applies. Fields never blend
/// and never sum — exactly one gravity vector is in effect for a given body. Which
/// field wins when several tie on priority is unspecified; do not rely on it.
///
/// `PhysicsWorld::gravity_fields` is part of the rollback snapshot, so editing the
/// list mid-simulation stays replayable.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct GravityField {
    /// Region of influence, in world metres; see [`ZoneShape`] for how membership is
    /// tested.
    pub shape: ZoneShape,
    /// Acceleration in m/s², world frame. This *replaces* the default rather than
    /// adding to it, so it must carry the full magnitude — Earth is
    /// `(0.0, -9.81, 0.0)` and `Vec3::ZERO` means weightless, not "use the default".
    ///
    /// A body with `use_gravity == false` does not free-fall under it, but this vector
    /// still sets the direction and magnitude of that body's buoyancy in any
    /// overlapping [`FluidZone`] — so an inverted field pushes floating bodies down.
    pub gravity: gizmo_math::Vec3,
    /// Intended distance-based attenuation radius in metres.
    ///
    /// **Currently inert**: no code reads this field, so gravity is uniform across the
    /// whole `shape` whatever the value. Treat it as unimplemented rather than as a
    /// knob with a subtle effect.
    pub falloff_radius: f32, // If > 0, gravity drops off
    /// Tie-break rank among *overlapping* fields; higher wins.
    ///
    /// Purely relative to the other fields — it is not compared against anything
    /// representing the world default, so a very negative priority does not fall back
    /// to `integrator.gravity`. Any containing field, at any priority, suppresses it.
    pub priority: i32,
}

impl Default for GravityField {
    fn default() -> Self {
        Self {
            shape: ZoneShape::Sphere {
                center: gizmo_math::Vec3::ZERO,
                radius: 1.0,
            },
            gravity: gizmo_math::Vec3::new(0.0, -9.81, 0.0),
            falloff_radius: 0.0,
            priority: 0,
        }
    }
}

/// A volume of liquid that applies buoyancy and drag to the bodies inside it, and
/// supplies the underwater fog a submerged camera should use.
///
/// Unlike [`GravityField`], zones do **not** compete: a body in two overlapping zones receives
/// both zones' buoyancy and both zones' drag, additively.
///
/// **How a body is pushed** (since 2026-11-04). A sphere is one cell: its submerged share is
/// linear in the depth of its bottom below the surface plane (`max.y` for a box zone,
/// `center.y + radius` for a sphere), and the push acts through its centre. Any other collider
/// is split into a 3×3×3 grid through its local bounds; each cell displaces its share of the
/// volume times the share of its own (turned) vertical extent below the surface, and is pushed
/// and dragged **at the cell**, by its own velocity — so a tipped hull is righted and a spinning
/// body slowed. A cell counts while the water column under or around it is inside the zone, so
/// a light body floats at the depth Archimedes gives rather than with its origin at the surface.
///
/// Until then the push acted at the centre of mass only, and only while the body's **origin**
/// was inside the zone: a box of density 300 floated half under instead of 30 %, a tipped hull
/// stayed tipped, and turning met no water (`tests/buoyancy.rs`).
///
/// The cells are an estimate, not an intersected volume: a sphere's or capsule's volume is spread
/// over its bounding box's cells, and the surface is a flat plane. `PhysicsWorld::fluid_zones`
/// is part of the rollback snapshot.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FluidZone {
    /// Region of liquid, in world metres. It fixes both membership (see [`ZoneShape`])
    /// and the height of the surface plane described above, so moving or resizing the
    /// zone moves the water surface with it.
    pub shape: ZoneShape,
    /// Fluid density in kg/m³ (fresh water ≈ 1000, the [`Default`]). Buoyancy is
    /// `-gravity * submerged_volume * density`, so this scales lift linearly; `0.0`
    /// removes lift while leaving drag intact, and values above the body's own density
    /// make it float.
    pub density: f32, // kg/m^3
    /// Dynamic viscosity, intended for a Stokes-drag term.
    ///
    /// **Currently inert**: the rigid-body pipeline builds drag from
    /// [`linear_drag`](Self::linear_drag) and [`quadratic_drag`](Self::quadratic_drag)
    /// only and never reads this field. Setting it has no effect on the simulation.
    pub viscosity: f32, // dynamic viscosity for Stokes drag
    /// Coefficient of the speed-proportional drag term.
    ///
    /// The drag force magnitude is `(linear_drag * |v| + quadratic_drag * |v|²)`, worked out
    /// per cell against the cell's own velocity (see above) and weighted by the cell's share
    /// of the body and of the water — a fully submerged body moving without turning feels
    /// exactly this. Below about `1e-4` m/s a cell gets no drag at all — the direction would be
    /// ill-defined. `0.0` (the [`Default`]) means an inviscid zone that only floats
    /// bodies; nothing damps them and they will bob indefinitely.
    pub linear_drag: f32, // fallback linear drag
    /// Coefficient of the `|v|²` term of the same drag force; it dominates
    /// [`linear_drag`](Self::linear_drag) at high speed and is negligible at low
    /// speed. Same submerged-ratio scaling and same low-speed cut-off.
    pub quadratic_drag: f32, // fallback quadratic drag
    /// The underwater fog colour applied while the camera is inside this volume (linear RGB),
    /// so each body of water defines its own underwater look (shallow turquoise vs deep navy).
    /// Missing in serde → `[0;3]`.
    #[serde(default)]
    pub fog_color: [f32; 3],
    /// Underwater fog density (Beer-Lambert; larger = visibility closes in sooner). Missing in
    /// serde → 0.
    #[serde(default)]
    pub fog_density: f32,
}

impl Default for FluidZone {
    fn default() -> Self {
        Self {
            shape: ZoneShape::Sphere {
                center: gizmo_math::Vec3::ZERO,
                radius: 1.0,
            },
            density: 1000.0,
            viscosity: 1.0,
            linear_drag: 0.0,
            quadratic_drag: 0.0,
            fog_color: [0.02, 0.10, 0.14], // deniz mavisi-yeşili
            fog_density: 0.08,
        }
    }
}

/// A water sample at a point: the surface height, depth and density of the fluid zone that
/// contains it. The swimming character controller and the camera's underwater test share this
/// one query.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterSample {
    /// The water surface's world Y — the top of the zone.
    pub surface_y: f32,
    /// How far the point is below the surface (m, ≥0).
    pub depth: f32,
    /// Fluid density (kg/m³).
    pub density: f32,
    /// This volume's underwater fog colour (for post-processing while the camera is submerged).
    pub fog_color: [f32; 3],
    /// This volume's underwater fog density.
    pub fog_density: f32,
}

/// Returns a water sample if `p` is inside any of `zones` (when several overlap, the one with the
/// HIGHEST surface wins); `None` outside every zone. [`PhysicsWorld::water_at`] asks it of the
/// world's own zones; a renderer drawing from a copy of the world asks it of the zones it was handed.
pub fn water_at(zones: &[FluidZone], p: gizmo_math::Vec3) -> Option<WaterSample> {
    let mut best: Option<WaterSample> = None;
    for zone in zones {
        if !zone.shape.contains(p) {
            continue;
        }
        let surface_y = match zone.shape {
            ZoneShape::Box { max, .. } => max.y,
            ZoneShape::Sphere { center, radius } => center.y + radius,
        };
        let sample = WaterSample {
            surface_y,
            depth: (surface_y - p.y).max(0.0),
            density: zone.density,
            fog_color: zone.fog_color,
            fog_density: zone.fog_density,
        };
        if best.is_none_or(|b| surface_y > b.surface_y) {
            best = Some(sample);
        }
    }
    best
}

impl PhysicsWorld {
    /// Returns a water sample if `p` is inside any fluid zone (when several zones overlap, the
    /// one with the HIGHEST surface wins); `None` outside every zone. The shared query behind
    /// swimming and camera-submersion detection — [`water_at`] over this world's zones.
    pub fn water_at(&self, p: gizmo_math::Vec3) -> Option<WaterSample> {
        water_at(&self.fluid_zones, p)
    }

    /// Is `p` inside a body of water (i.e. submerged)?
    pub fn is_submerged(&self, p: gizmo_math::Vec3) -> bool {
        self.fluid_zones.iter().any(|z| z.shape.contains(p))
    }
}

/// A new world's substep rate, in hertz: [`PhysicsWorld::substep_rate`]. 240 — every substep runs
/// the whole pipeline, collision detection included, and four of them a 60 Hz frame are what keep a
/// 0.5 m sphere from passing through another at 320 m/s (docs/ENGINE.md). A game that wants the
/// physics cheaper picks a lower one with [`PhysicsWorld::with_substep_rate`].
pub const DEFAULT_SUBSTEP_RATE: u32 = 240;
/// The substep rates a world accepts, in hertz. Below 30 a substep is longer than most frames and a
/// body's travel in one is past what the narrow phase and the contacts are built for; above 1000 it
/// is past any use.
pub const SUBSTEP_RATES: std::ops::RangeInclusive<u32> = 30..=1000;
/// The most time one [`PhysicsWorld::step`] takes in, in seconds: a longer frame delta is clamped
/// to it.
pub(crate) const MAX_FRAME_DT: f32 = 0.25;
/// The most time one `step` simulates, in seconds, so a world behind real time pays its debt off
/// over several frames instead of stalling one (the spiral of death). A little over
/// [`MAX_FRAME_DT`], so a clamped frame is always paid in full: 64 substeps at 240 Hz, which is what
/// it was as a count before the rate could be chosen.
pub(crate) const MAX_SIMULATED_PER_STEP: f32 = 64.0 / 240.0;
/// How close to a whole substep the accumulator has to be for [`PhysicsWorld::step`] to count it
/// as one, as a fraction of a substep: f32 rounding of a step that is a whole number of substeps,
/// and nothing a frame delta means. See the substep loop in `step`.
pub(crate) const SUBSTEP_SNAP: f32 = 1e-4;

fn default_substep_rate() -> u32 {
    DEFAULT_SUBSTEP_RATE
}

/// A substep rate the world does not accept ([`PhysicsWorld::with_substep_rate`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SubstepRateError {
    /// Outside [`SUBSTEP_RATES`].
    OutOfRange {
        /// The rate asked for, in hertz.
        hz: u32,
    },
}

impl std::fmt::Display for SubstepRateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutOfRange { hz } => write!(
                f,
                "a substep rate of {hz} Hz is outside the {}–{} Hz a world accepts",
                SUBSTEP_RATES.start(),
                SUBSTEP_RATES.end()
            ),
        }
    }
}

impl std::error::Error for SubstepRateError {}

/// Global weather condition carried on the world as a shared setting.
///
/// The rigid-body pipeline itself ignores it completely: nothing in integration,
/// broadphase, narrowphase or the constraint solver reads this value, so changing it
/// cannot by itself alter a rigid-body trajectory. It lives here only so that one
/// value can be shared by the subsystems that do care — the vehicle tyre model reads
/// it to scale the friction-circle limit.
///
/// It IS captured by [`PhysicsWorld::snapshot`] and restored by
/// [`PhysicsWorld::restore_snapshot`] — not because the rigid pipeline needs it, but because
/// the subsystems that read it do, and it cannot be recomputed from transforms or velocities.
/// Being `#[non_exhaustive]`, downstream `match`es need a fallback arm; the vehicle model
/// treats unknown variants as the no-penalty case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[non_exhaustive]
pub enum Weather {
    /// Dry conditions and the [`Default`] — the neutral, no-penalty baseline every
    /// consumer is expected to calibrate against.
    #[default]
    Sunny,
    /// Wet conditions. The only variant whose grip penalty is speed-dependent in the
    /// vehicle model (aquaplaning above a threshold speed); the other two are flat.
    Rain,
    /// Snow or ice — a grip penalty that does not vary with speed.
    Snow,
}

/// A compact snapshot of the physics state for rewinding
///
/// Captured once per simulated frame (not per substep) into
/// [`PhysicsWorld::history`] and consumed by the one-frame debug rewind. It holds
/// pose and motion **only**: sleep state, contact warm-start impulses, joint latches
/// and the substep accumulator are all absent, so restoring one gives a plausible
/// visual state but *not* a bit-exact continuation. Use [`WorldSnapshot`] via
/// [`PhysicsWorld::snapshot`] when the resimulation has to match.
#[derive(Debug, Clone)]
pub struct PhysicsStateSnapshot {
    /// One entry per body, in the world's SoA row order at capture time. Since that
    /// order is not stable across body removal, a rewind is refused outright when the
    /// length no longer matches the world's — restoring would pair poses with the
    /// wrong bodies.
    pub transforms: Vec<Transform>,
    /// Linear (m/s) and angular (rad/s) velocity per body, world frame, in the same
    /// row order as [`transforms`](Self::transforms) and always the same length.
    pub velocities: Vec<Velocity>,
}

/// Main physics world that manages all physics simulation
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PhysicsWorld {
    /// Optional execution policy. Never part of a saved scene or simulation state.
    #[cfg(not(target_arch = "wasm32"))]
    #[serde(skip)]
    worker_pool: Option<std::sync::Arc<rayon::ThreadPool>>,

    /// Shared weather setting. Inert for rigid-body simulation — see [`Weather`].
    pub weather: Weather,

    /// Default gravity, air density and wind for bodies that no [`GravityField`]
    /// covers. Changing `integrator.gravity` retunes the whole world at once.
    ///
    /// Not serialized: a world loaded from a JSON snapshot comes back with
    /// `Integrator::default()` (Earth gravity, sea-level air, no wind), so a scene
    /// with custom gravity must reapply it after loading.
    #[serde(skip)]
    pub integrator: Integrator,
    /// Contact-solver tuning: iteration counts, warm-start factor, penetration slop,
    /// TGS-soft parameters — see [`ConstraintSolver`]. Not serialized; reset to the
    /// defaults on load.
    #[serde(skip)]
    pub solver: ConstraintSolver,
    /// Broadphase acceleration structure. Despite the name it is backed by a dynamic
    /// AABB tree, and the `cell_size` its constructor takes is ignored.
    ///
    /// Derived state, not authoritative. The first substep of every `step` refreshes every
    /// body's bounds — swept along the velocity for CCD-enabled movers — and then evicts any id
    /// the world no longer has, so anything you insert or remove by hand is undone by the next
    /// `step`. Later substeps refresh only what may have moved (see `settled_bounds`).
    ///
    /// The tree is now KEPT between substeps rather than cleared and refilled (2026-08-06). It
    /// fattens each leaf's box, so refreshing a body that has not left its box costs a lookup
    /// and a containment test instead of a descent, an allocation and a refit — which is most
    /// bodies most of the time, and all of them in a sleeping pile. Measured: the 1024-body
    /// broadphase benchmark 1.73 ms -> 564 us. Pair emission order differs from a freshly built
    /// tree, which is safe because the island solve is pair-order-invariant (`support_ordering`,
    /// on by default) — and the determinism hash did not move.
    #[serde(skip)]
    pub spatial_hash: SpatialHash,
    /// For each body, its id and pose when the broadphase last refreshed its bounds, if it was
    /// static or asleep then — `None` for a body that was moving. Emptied at the start of every
    /// `step`, so its first substep refreshes every body.
    ///
    /// A later substep skips a body still static or asleep at that same pose: its bounds are the
    /// unswept box of the same collider at the same pose, which the tree already holds, so the
    /// refresh could only have found it inside its fat box and returned. Skipping it saves the
    /// box, a hash lookup and a read of a tree node scattered in memory — for 14 600 static
    /// bodies, three of the four substeps of a 60 Hz frame paid that for nothing.
    #[serde(skip)]
    pub(crate) settled_bounds: Vec<Option<(u32, gizmo_math::Vec3, gizmo_math::Quat)>>,
    /// Each body's bounds as the broad phase worked them out this substep: at its pose now, and at
    /// the pose its velocity takes it to by the substep's end. The narrow phase reads them for every
    /// candidate pair that does not touch (`closes_fast`, `near_contacts`), which worked out the
    /// same four boxes again, pair by pair. Kept by the same rule as `settled_bounds`.
    #[serde(skip)]
    pub(crate) body_bounds: Vec<(gizmo_physics_core::Aabb, gizmo_physics_core::Aabb)>,
    /// Bumped by everything that changes the body set or its rows from outside a step's own
    /// work: `add_body`, `remove_body_at`, `clear_bodies`, `sync_bodies`, `restore_snapshot`.
    /// The ECS bridge reads only what changed since its last step, and a revision it did not
    /// leave behind tells it the world was changed under it: it reads everything again.
    #[serde(skip)]
    pub(crate) body_revision: u64,
    /// Ids of bodies the last `step` moved while they stayed asleep: a sleeping member of a
    /// solved island that nothing woke still takes its share of the split-impulse position
    /// correction. Everything else the step changes belongs to a body awake by its end. Emptied
    /// at the start of every `step`; may repeat an id.
    #[serde(skip)]
    pub(crate) moved_asleep: Vec<u32>,
    /// The gravity the last `step` ran under (`Integrator::gravity`), so the next can tell it
    /// changed: a body asleep under one gravity is not at rest under another, and is woken.
    #[serde(skip)]
    pub(crate) stepped_gravity: Option<gizmo_math::Vec3>,
    /// What the ECS bridge brought over last time — see `system::EcsSync`.
    #[cfg(feature = "ecs")]
    #[serde(skip)]
    pub(crate) ecs_sync: crate::system::EcsSync,
    /// Non-trigger contacts observed during the last `step`: `Started` on the first
    /// substep a pair touches, `Ended` on the substep the pair separates, and — only with
    /// [`persisting_contact_events`](Self::persisting_contact_events) on — `Persisting` on
    /// each substep in between. Cleared and refilled by `step`, so entries accumulate across
    /// that frame's substeps: one continuous contact yields one event per substep, not
    /// one per frame. A paused `step` clears without refilling, but one servicing a
    /// rewind returns before the clear and leaves the previous frame's entries in
    /// place. Each event carries at most 4 contact points, whatever the manifold's real
    /// size. Not serialized.
    #[serde(skip)]
    pub collision_events: Vec<CollisionEvent>,
    /// Whether a solid contact that goes on reports `Persisting` in [`collision_events`](Self::collision_events)
    /// on every substep it lasts, with its solved contact points. Off by default:
    /// `Started` and `Ended` mark the beginning and end without copying every ongoing
    /// contact into the event queue each substep. Enable this for a scraping sound,
    /// damage over time or a script's `"stay"` callback.
    /// Triggers are not affected: [`trigger_events`](Self::trigger_events) always reports
    /// `Persisting`. May be changed between steps.
    pub persisting_contact_events: bool,
    /// Overlaps where at least one collider has `is_trigger` set. Such a pair never
    /// produces a manifold, so it exchanges no impulse and the bodies pass through
    /// each other. Same clear-and-refill cadence as
    /// [`collision_events`](Self::collision_events). An overlap is reported in every
    /// substep it lasts — `Started`, then `Persisting` — whether or not its bodies are
    /// awake: what has fallen asleep in a trigger is still in it. Not serialized.
    #[serde(skip)]
    pub trigger_events: Vec<TriggerEvent>,
    /// Bodies whose solved contact impulse exceeded their `fracture_threshold` during
    /// the last `step`. Recording the event is all the pipeline does — the body is
    /// left intact and unchanged; replacing it with chunks is a separate step the
    /// caller (or the fracture system) performs. Not serialized.
    #[serde(skip)]
    pub fracture_events: Vec<gizmo_physics_core::FractureEvent>,
    /// Pre-computed shatter chunks keyed by body, so a fracture at runtime is a clone
    /// of stored geometry instead of a Voronoi decomposition. Meant to be filled ahead
    /// of time (during loading); it is empty by default, and a body with no entry
    /// simply misses — what happens then is the caller's choice, not this cache's.
    /// Not serialized.
    #[serde(skip)]
    pub fracture_cache: crate::fracture::PreFracturedCache,
    /// Explicit constraints (fixed, hinge, ball-socket, slider, spring, distance, D6),
    /// solved after contacts in every substep. Joints with `is_broken` set are skipped
    /// by the solver but stay in the list, and a joint with `collision_enabled == false`
    /// also suppresses narrowphase between its two bodies.
    ///
    /// Not serialized — a JSON snapshot loses them — but they *are* carried by
    /// [`snapshot`](Self::snapshot)/[`restore_snapshot`](Self::restore_snapshot),
    /// because the broken latch and the latched reference poses cannot be rederived
    /// from transforms and velocities.
    #[serde(skip)]
    pub joints: Vec<crate::joints::Joint>,
    /// Iteration count and correction/bias clamps for the joint pass. Like
    /// [`solver`](Self::solver) these are simulation inputs, and more iterations trade
    /// speed for stiffer, less stretchy joints. Not serialized.
    #[serde(skip)]
    pub joint_solver: crate::joints::JointSolver,
    /// How many `RigidBody` entities without a `Collider` the last ECS sync saw — they are not
    /// simulated, and the sync warns when the count grows. Diagnostic only.
    pub(crate) bodies_without_collider: usize,
    /// The ECS generation each body's id belonged to when the ECS bridge last synced it. An id
    /// is recycled the moment its entity is despawned, so a body despawned and another spawned
    /// before the next step arrive under the same id; without this the new body inherited the
    /// old one's row — and its joints. Written only by the ECS bridge; a world stepped directly
    /// leaves it empty.
    #[serde(skip)]
    pub(crate) ecs_generations: rustc_hash::FxHashMap<u32, u32>,
    /// Cached contacts of bodies removed since the last step, `(pair, is_trigger)`: taken out of
    /// `contact_cache` by `remove_body_at` so a body that gets the id next does not inherit them
    /// (it was told `Persisting` in a trigger it had just come into, and took the warm-start
    /// impulses), and reported `Ended` by the next step, as the vanished pair always was.
    #[serde(skip)]
    pub(crate) departed_contacts: Vec<((BodyHandle, BodyHandle), bool)>,
    /// The ids of bodies at rest — static, kinematic or asleep — whose collider changed since the
    /// last step. A pair of two bodies at rest is not looked at (`pair_is_dormant`): the contact
    /// it had is kept as it was. That holds while neither moves, and a collider can change
    /// without anything moving — a tile dug out of a level's grid, a wall that grows. The next
    /// step tests these bodies' pairs whatever their state: a contact that is gone ends, and its
    /// sleeper wakes (`end_contact`); one that is new wakes the sleeper it reached; one that is
    /// still there leaves it asleep. Without it a boulder slept on in the air over the tile dug
    /// from under it (Kazma, 2026-12-22).
    #[serde(skip)]
    pub(crate) reshaped: rustc_hash::FxHashSet<u32>,
    /// The poses the substep's free joints left their bodies in, when they were substepped
    /// (`JointSolver::finish`): written over the position integration's, by the same substep.
    #[serde(skip)]
    pub(crate) joint_poses: Vec<(usize, Transform)>,

    /// Localized gravity overrides; see [`GravityField`] for how overlaps resolve.
    /// Empty (the default) means every body uses `integrator.gravity`.
    pub gravity_fields: Vec<GravityField>,
    /// Liquid volumes applying buoyancy and drag; see [`FluidZone`].
    pub fluid_zones: Vec<FluidZone>,

    /// Every pair the narrow phase found, or kept as dormant, by its pair: kept from substep to
    /// substep and updated in place (see [`CachedPair`]).
    #[serde(skip)]
    pub(crate) contact_cache: ContactCache,

    /// The substep rate, in hertz ([`substep_rate`](Self::substep_rate)), chosen when the world
    /// is built ([`with_substep_rate`](Self::with_substep_rate)) and otherwise changed only by
    /// restoring a snapshot taken at another one. Not a setting to change in play: the contacts'
    /// warm-start impulses and the sleep counters are kept in its units.
    #[serde(default = "default_substep_rate")]
    pub(crate) substep_rate: u32,

    /// Unspent simulation time in seconds, always less than one fixed substep except
    /// when the substep ceiling was hit. `step` adds the (clamped) frame delta to it
    /// and drains it in substeps of [`substep_dt`](Self::substep_dt), which is what decouples
    /// the physics rate from the frame rate.
    ///
    /// Part of the rollback snapshot: it decides how many substeps the next frame
    /// runs, so restoring poses without it makes the resimulation diverge.
    pub accumulator: f32,
    /// Interpolation factor for rendering, written at the end of each `step` as
    /// `accumulator / fixed_dt`: `0.0` means the last substep landed exactly on the
    /// frame boundary, values near `1.0` mean nearly a full substep of unsimulated
    /// time is pending. Output only — nothing in the pipeline reads it back.
    ///
    /// **There is a second one, and they are not interchangeable.**
    /// `gizmo_core::time::PhysicsTime::alpha` measures the leftover of the *caller's* fixed step
    /// (60 Hz on the `App`/`PlayLoop` path); this measures the leftover of **this world's own
    /// substep accumulator**, which is near zero whenever the caller hands in whole numbers of
    /// substeps. Use this one only when you drive
    /// [`PhysicsWorld::step`] yourself with a variable frame delta — then this world's
    /// accumulator is the only one there is. Neither is spent by the engine: no previous
    /// `Transform` is stored anywhere, so nothing can interpolate against it.
    ///
    /// Normally in `0.0..1.0`, but it can exceed `1.0` on a frame that hit the substep
    /// ceiling and left real time unspent, so clamp it before use. A `step` that was
    /// paused or that serviced a rewind returns early and leaves the previous value.
    pub render_alpha: f32,

    /// Per-frame profiling counters — see [`PhysicsMetrics`](crate::island::PhysicsMetrics)
    /// for the accumulation window and why they cannot perturb the simulation. Read only
    /// for logging and HUDs. Not serialized.
    #[serde(skip)]
    pub metrics: crate::island::PhysicsMetrics,

    // SoA (Structure of Arrays) Memory Layout
    /// Handle of the body in each SoA row; row `i` of this and of the four arrays
    /// below describe the same body, and all five always have the same length.
    ///
    /// Row order is an implementation detail and is **not** stable: removing a body
    /// moves the last row into the hole. Never cache a row index across a removal —
    /// keep the [`BodyHandle`], which is what events, joints and queries refer to.
    /// (`state_hash` sorts by handle id precisely so that it does not depend on this
    /// order.)
    pub entities: Vec<BodyHandle>,
    /// Mass, inertia, damping, body type, lock flags, sleep state and accumulators.
    /// Mutated in place during a step: forces are drained, sleep counters advance, and
    /// contacts or joints can wake a body. Part of the rollback snapshot, because the
    /// sleep flag and its counter cannot be rederived from pose and velocity.
    pub rigid_bodies: Vec<RigidBody>,
    /// World-space pose per body. `position` is the *transform origin*, not the centre
    /// of mass — the two coincide only when `RigidBody::center_of_mass` is zero, and
    /// zone containment ([`GravityField`], [`FluidZone`]) tests the origin. The solver
    /// writes both the integrated pose and split-impulse position corrections here.
    pub transforms: Vec<Transform>,
    /// Linear velocity in m/s and angular velocity in rad/s, both in the world frame.
    /// Written by integration and by the solver.
    ///
    /// `RigidBody` axis locks act on this array in place: velocity integration zeroes
    /// the locked components of the stored velocity rather than masking a copy.
    pub velocities: Vec<Velocity>,
    /// Shape, material and collision layer per body. A collider with `is_trigger` set
    /// reports overlaps through [`trigger_events`](Self::trigger_events) and is never
    /// given a manifold, so it exerts no force.
    pub colliders: Vec<Collider>,
    /// `BodyHandle::id()` → SoA row index, the reverse of
    /// [`entities`](Self::entities). It must be kept in lockstep with the arrays: a
    /// stale entry silently points at whichever body now occupies that row. Lookups
    /// that miss are treated as "not a rigid body" rather than as an error.
    ///
    /// No longer a `rustc_hash::FxHashMap` — see [`EntityIndexMap`] for the read API
    /// (`get`, `contains_key`, `len`, `is_empty`, unchanged in behaviour) and for why the
    /// hash map is sealed away. Individual entries can no longer be edited from outside
    /// the crate (`insert`/`remove`/`clear` are `pub(crate)`), but the field itself is
    /// still `pub`: assigning a whole new map over it is possible and still breaks the
    /// lockstep invariant, so that invariant remains a convention, not an enforcement.
    pub entity_index_map: EntityIndexMap,

    // Timeline and Debugging
    /// While set, `step` clears the event lists and returns without simulating, unless
    /// [`step_once`](Self::step_once) is also set. Time does not accumulate while
    /// paused, so unpausing does not produce a catch-up burst. Not serialized.
    #[serde(skip)]
    pub is_paused: bool,
    /// One-shot single-substep advance, mainly to inch a paused world forward. `step`
    /// consumes it (clearing the flag itself), zeroes the accumulator and runs exactly
    /// one fixed substep — so the advance is 1/240 s of simulation, not one render
    /// frame, and any time already banked in the accumulator is discarded. It takes
    /// effect whether or not the world is paused, overriding the `dt` passed to `step`.
    /// Not serialized.
    #[serde(skip)]
    pub step_once: bool,
    /// One-shot request to step back one recorded frame. The next `step` consumes it,
    /// pops the newest [`history`](Self::history) entry, restores pose and velocity
    /// from it and returns **without simulating** that frame. The restore is skipped
    /// with a warning when the body count has changed since capture, and it is silently
    /// a no-op when the history is empty.
    ///
    /// A debugging aid only: since only pose and velocity are restored, the world does
    /// not resume bit-identically. Not serialized.
    #[serde(skip)]
    pub rewind_requested: bool,
    /// Ring buffer of end-of-frame [`PhysicsStateSnapshot`]s, newest at the back. One
    /// entry is pushed per *simulated* `step` — paused and rewinding frames record
    /// nothing. Not serialized.
    #[serde(skip)]
    pub history: std::collections::VecDeque<PhysicsStateSnapshot>,
    /// Cap on [`history`](Self::history) length; the oldest entry is dropped once it
    /// is exceeded. Also the rewind depth, in simulated frames.
    ///
    /// **Defaults to `0`, so rewind is off until you ask for it** (changed 2026-08-06; it used
    /// to default to 600). One retained frame costs 160 bytes per body — `Transform` 112 plus
    /// `Velocity` 48 — so the old default was 37 MB resident on a 384-body pile and 192 MB on
    /// this engine's own 2000-box stress scene, for a debugging aid most scenes never use. Set
    /// it to the number of frames you actually want to be able to step back.
    ///
    /// At `0` nothing is recorded and no clone is taken, so the timeline costs exactly nothing;
    /// [`rewind_requested`](Self::rewind_requested) then finds an empty buffer and is a no-op.
    pub max_history_frames: usize,

    /// Bodies to trace-log during velocity integration, one line per body per substep
    /// with position and linear velocity. Purely diagnostic — membership never changes
    /// the simulation. An empty set (the default) short-circuits the check, so leave it
    /// empty in production. Not serialized.
    #[serde(skip)]
    pub watchlist: std::collections::HashSet<BodyHandle>,
}

impl Default for PhysicsWorld {
    fn default() -> Self {
        Self::new()
    }
}

/// A COMPLETE simulation-state snapshot for rollback/replay (phase 3 netcode).
///
/// DIFFERENT from `PhysicsStateSnapshot` (transform+velocity only, for a 1-frame rewind): it
/// also carries the INTERNAL state deterministic RE-SIMULATION needs — `rigid_bodies` (sleep
/// state + counters), **`contact_cache` (the warm-start impulses)**, the substep `accumulator`
/// and **`joints`** (the `is_broken` latch + latched reference poses). Without those the solver
/// converges from a different warm start after a restore, and the rollback re-simulation DIVERGES
/// from the uninterrupted one. `entities` and `colliders` come too, so bodies may be added and
/// removed inside the rollback window: a restore over a spawn takes the body away again.
///
/// **The rule for adding a field:** the test is not "is it big" but *can it be derived from
/// `transforms`/`velocities`*. If it cannot, it MUST be here — and for most fields its absence
/// CANNOT be caught by `state_hash`. That is exactly how joint state stayed silently missing for
/// years.
///
/// Today `state_hash` mixes in, IN ADDITION to transform/velocity/sleep, these per joint: the
/// endpoint handle pair, `is_broken`, and `JointScratch`'s ten λ slots. Only the first two are
/// CARRIED state; λ is zeroed at the start of every pass, so it sits there as a tripwire (it
/// separates two runs that have diverged inside the solver but not yet leaked into velocities,
/// one substep earlier). What it does not mix is still there and the rule has not changed for
/// them: `initial_relative_rotation`, `current_angle`, `current_position` and the rest of
/// `JointData` in general are carried in the snapshot but INVISIBLE to the hash — a stale
/// reference pose is only noticed once it has leaked into the velocities.
#[derive(Debug, Clone)]
pub struct WorldSnapshot {
    // Which bodies there are, in which row, and their shapes. Until 2026-12-30 a restore required
    // them unchanged, and nothing said so: a crate broken or a bottle thrown inside the window
    // left the rows of one body set under the poses of another.
    entities: Vec<BodyHandle>,
    colliders: Vec<Collider>,
    // A removed body's contacts, owed an `Ended` by the next step.
    departed_contacts: Vec<((BodyHandle, BodyHandle), bool)>,
    transforms: Vec<Transform>,
    velocities: Vec<crate::components::Velocity>,
    rigid_bodies: Vec<crate::components::RigidBody>,
    contact_cache: ContactCache,
    accumulator: f32,
    // The rate the accumulator, the contacts' warm-start impulses and the sleep counters above are
    // in: CARRIED, like `weather` below — a restore puts the world back at the rate those were
    // taken at, never reads them at another.
    substep_rate: u32,
    // Force-field state also feeds `velocity_integration_step`, so it MUST be part of
    // the rollback snapshot: these are public mutable `Vec`s that gameplay can add to /
    // clear at runtime, and if one changes inside a rollback window a restore that left
    // them untouched would resimulate under the wrong forces and diverge.
    gravity_fields: Vec<GravityField>,
    fluid_zones: Vec<FluidZone>,
    // Eklemler de simülasyon durumunun parçası. `transforms`/`velocities`'ten TÜRETİLEMEYEN
    // runtime alanları var:
    //   * `is_broken` TEK YÖNLÜ bir mandal — sahne yüklemesi dışında hiçbir yer `false`'a
    //     çekmiyor. Rollback penceresi içinde kopan bir eklem restore'dan sonra da kopuk
    //     kalıyor, yani re-simülasyon kesintisiz simülasyonun hâlâ sahip olduğu bir eklem
    //     olmadan koşuyordu.
    //   * `initial_relative_rotation` eklemin İLK çözümünde mandallanan referans pozu
    //     (ball-socket / slider / D6). Bütün koni/twist/swing limitleri ona göre ölçülüyor,
    //     dolayısıyla bayat bir referans eklemin dinlenme pozunu sessizce yeniden tanımlar.
    //
    // İkisi de `state_hash`'e giriyor (uç handle çifti, `JointScratch`'in λ yuvaları ve
    // hinge/slider'ın ölçtüğü açı/konumla birlikte), yani ondaki bir desync anında görünür.
    joints: Vec<crate::joints::Joint>,
    // `weather` girdiği için: rigid pipeline onu okumuyor ama araç lastik modeli okuyor
    // (sürtünme dairesi limitini ölçekliyor) ve transform/velocity'den TÜRETİLEMİYOR — yani
    // yukarıdaki ekleme kuralının tam olarak kapsadığı şey. Rollback penceresi içinde hava
    // değişirse re-simülasyon, çoktan geri alınmış bir havanın tutuşuyla koşuyordu.
    weather: Weather,
}

/// One pair's entry in [`PhysicsWorld`]'s contact cache: a trigger's overlap, or a solid contact's
/// manifold as the last solve left it (its impulses are the next step's warm start).
///
/// The cache is one map kept from substep to substep. Until 2026-11-25 every substep built a new
/// one and moved each pair over from the last, three hash operations a pair and a map allocated and
/// freed a substep; a pair is now looked up once and updated where it is.
#[derive(Debug, Clone)]
pub(crate) struct CachedPair {
    pub(crate) is_trigger: bool,
    pub(crate) manifold: Option<ContactManifold>,
    /// Found by this substep's narrow phase, or kept as a dormant pair's. Cleared by the sweep at
    /// the narrow phase's end, which takes out the entries without it: false between substeps.
    pub(crate) seen: bool,
    /// The pair has touched since it was found: a contact at or past zero depth, a speculative one
    /// the solve leant on (a solid pair), or a reach the substep's motion makes (a trigger,
    /// `PhysicsWorld::confirm_triggers`). `Started` goes out when it becomes true, and `Ended` only
    /// for a pair it is true of.
    ///
    /// A speculative contact is a constraint, not an overlap: a pair found by one only may never
    /// meet. A CCD ball landing on a floor fired `Started` and `Ended` on the kill-zone trigger 2 cm
    /// under it, which it never entered (2026-11-25).
    pub(crate) touched: bool,
}

/// [`PhysicsWorld`]'s contact cache: each pair's [`CachedPair`] in a slot of its own, found by the
/// pair through a map. A slot stays put while its pair lasts, so the narrow phase hands each
/// manifold's slot on with it and the write-back after the solve goes straight to it: it looked
/// every manifold's pair up again, on the thread the step waits for.
///
/// The map sees the same pairs come and go as the map of entries it replaced, so it walks them in
/// the same order — the order the ended contacts are reported in.
#[derive(Debug, Clone, Default)]
pub(crate) struct ContactCache {
    slot_of: FxHashMap<(BodyHandle, BodyHandle), u32>,
    slots: Vec<CachedPair>,
    /// Slots whose pairs ended, for the next new pair.
    free: Vec<u32>,
}

impl ContactCache {
    pub(crate) fn slot(&self, pair: &(BodyHandle, BodyHandle)) -> Option<u32> {
        self.slot_of.get(pair).copied()
    }

    pub(crate) fn get(&self, pair: &(BodyHandle, BodyHandle)) -> Option<&CachedPair> {
        self.slot(pair).map(|s| &self.slots[s as usize])
    }

    pub(crate) fn get_mut(&mut self, pair: &(BodyHandle, BodyHandle)) -> Option<&mut CachedPair> {
        self.slot(pair).map(|s| &mut self.slots[s as usize])
    }

    /// The entry in `slot` (from [`slot`](Self::slot) or [`insert`](Self::insert)), which must
    /// still be its pair's.
    pub(crate) fn at_mut(&mut self, slot: u32) -> &mut CachedPair {
        &mut self.slots[slot as usize]
    }

    /// Puts `entry` in for `pair`, in the pair's slot if it has one; returns the slot and what was
    /// there.
    pub(crate) fn insert(
        &mut self,
        pair: (BodyHandle, BodyHandle),
        entry: CachedPair,
    ) -> (u32, Option<CachedPair>) {
        if let Some(slot) = self.slot(&pair) {
            return (
                slot,
                Some(std::mem::replace(&mut self.slots[slot as usize], entry)),
            );
        }
        let slot = match self.free.pop() {
            Some(slot) => {
                self.slots[slot as usize] = entry;
                slot
            }
            None => {
                self.slots.push(entry);
                (self.slots.len() - 1) as u32
            }
        };
        self.slot_of.insert(pair, slot);
        (slot, None)
    }

    pub(crate) fn remove(&mut self, pair: &(BodyHandle, BodyHandle)) -> Option<CachedPair> {
        let slot = self.slot_of.remove(pair)?;
        self.free.push(slot);
        Some(std::mem::replace(
            &mut self.slots[slot as usize],
            CachedPair {
                is_trigger: false,
                manifold: None,
                seen: false,
                touched: false,
            },
        ))
    }

    /// Keeps the pairs `keep` says yes to, walking them in the map's order.
    pub(crate) fn retain(
        &mut self,
        mut keep: impl FnMut(&(BodyHandle, BodyHandle), &mut CachedPair) -> bool,
    ) {
        let ContactCache {
            slot_of,
            slots,
            free,
        } = self;
        slot_of.retain(|pair, &mut slot| {
            let entry = &mut slots[slot as usize];
            if keep(pair, entry) {
                return true;
            }
            entry.manifold = None;
            free.push(slot);
            false
        });
    }

    pub(crate) fn keys(&self) -> impl Iterator<Item = &(BodyHandle, BodyHandle)> {
        self.slot_of.keys()
    }

    /// What the next step reads from the cache, for `PhysicsWorld::state_hash`: each pair's
    /// contacts as the last solve left them (their warm-start impulses, whether they slid) and
    /// whether it has touched, walked in the pairs' order so that two caches holding the same pairs
    /// in other slots hash alike.
    pub(crate) fn hash_into(&self, h: &mut impl std::hash::Hasher) {
        let mut pairs: Vec<_> = self.slot_of.iter().collect();
        pairs.sort_unstable_by_key(|((a, b), _)| (a.id(), b.id()));
        h.write_usize(pairs.len());
        for ((a, b), &slot) in pairs {
            // `seen` is false between steps, so it is not in here.
            let CachedPair {
                is_trigger,
                manifold,
                seen: _,
                touched,
            } = &self.slots[slot as usize];
            h.write_u32(a.id());
            h.write_u32(b.id());
            h.write_u8(*is_trigger as u8 | (*touched as u8) << 1 | (manifold.is_some() as u8) << 2);
            let Some(m) = manifold else { continue };
            h.write_u32(m.lifetime);
            for bits in [
                m.friction,
                m.static_friction,
                m.restitution,
                m.rolling_friction,
            ] {
                h.write_u32(bits.to_bits());
            }
            h.write_usize(m.contacts.len());
            for c in &m.contacts {
                let gizmo_physics_core::collision::ContactPoint {
                    point,
                    normal,
                    penetration,
                    local_point_a,
                    local_point_b,
                    normal_impulse,
                    tangent_impulse,
                    sliding,
                } = c;
                for v in [point, normal, local_point_a, local_point_b, tangent_impulse] {
                    for bits in v.to_array() {
                        h.write_u32(bits.to_bits());
                    }
                }
                h.write_u32(penetration.to_bits());
                h.write_u32(normal_impulse.to_bits());
                h.write_u8(*sliding as u8);
            }
        }
    }
}

#[cfg(test)]
mod contact_cache_tests {
    use super::{CachedPair, ContactCache};
    use gizmo_physics_core::{BodyHandle, ContactManifold};
    use rustc_hash::FxHashMap;

    fn entry(tag: u32) -> CachedPair {
        let mut manifold =
            ContactManifold::new(BodyHandle::from_id(tag), BodyHandle::from_id(tag + 1));
        manifold.lifetime = tag;
        CachedPair {
            is_trigger: tag.is_multiple_of(5),
            manifold: Some(manifold),
            seen: true,
            touched: true,
        }
    }

    /// Through a churn of new pairs, replaced entries, removals and sweeps, the slotted cache holds
    /// what a plain map given the same operations holds, walks its pairs in that map's order — the
    /// order ended contacts are reported in — and a slot, while its pair lasts, stays the pair's.
    #[test]
    fn the_slotted_cache_is_the_map_it_replaced() {
        let mut cache = ContactCache::default();
        let mut model: FxHashMap<(BodyHandle, BodyHandle), u32> = FxHashMap::default();
        let mut slot_of: FxHashMap<(BodyHandle, BodyHandle), u32> = FxHashMap::default();
        let mut seed = 99u32;
        let mut next = |m: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % m
        };
        for round in 0..400u32 {
            let pair = (
                BodyHandle::from_id(next(30)),
                BodyHandle::from_id(30 + next(30)),
            );
            match next(10) {
                0..=5 => {
                    let tag = round * 3 + 1;
                    let (slot, old) = cache.insert(pair, entry(tag));
                    assert_eq!(
                        old.and_then(|e| e.manifold).map(|m| m.lifetime),
                        model.insert(pair, tag)
                    );
                    if let Some(&kept) = slot_of.get(&pair) {
                        assert_eq!(slot, kept, "a pair moved slot while it lasted");
                    }
                    slot_of.insert(pair, slot);
                }
                6..=7 => {
                    assert_eq!(
                        cache
                            .remove(&pair)
                            .and_then(|e| e.manifold)
                            .map(|m| m.lifetime),
                        model.remove(&pair)
                    );
                    slot_of.remove(&pair);
                }
                _ => {
                    let cut = next(4);
                    let mut seen = Vec::new();
                    cache.retain(|p, e| {
                        seen.push(*p);
                        e.manifold.as_ref().is_some_and(|m| m.lifetime % 4 != cut)
                    });
                    let expected: Vec<_> = model.keys().copied().collect();
                    assert_eq!(
                        seen, expected,
                        "the sweep walked the pairs in another order"
                    );
                    model.retain(|_, tag| *tag % 4 != cut);
                    slot_of.retain(|p, _| model.contains_key(p));
                }
            }
            assert_eq!(
                cache.keys().copied().collect::<Vec<_>>(),
                model.keys().copied().collect::<Vec<_>>()
            );
            for (pair, &tag) in &model {
                assert_eq!(
                    cache
                        .get(pair)
                        .and_then(|e| e.manifold.as_ref())
                        .map(|m| m.lifetime),
                    Some(tag)
                );
                let slot = cache.slot(pair).unwrap();
                assert_eq!(
                    cache.at_mut(slot).manifold.as_ref().map(|m| m.lifetime),
                    Some(tag)
                );
            }
        }
        assert!(
            cache.free.len() + cache.slot_of.len() == cache.slots.len(),
            "a slot was lost or shared"
        );
    }
}
