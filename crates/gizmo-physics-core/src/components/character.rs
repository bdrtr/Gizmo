use gizmo_math::Vec3;
use serde::{Deserialize, Serialize};

/// Tunables and per-step state for a **kinematic** character — one that walks, jumps, climbs
/// steps and swims by being moved directly, instead of by having forces applied to it.
///
/// The component itself is inert; the movement is performed by the kinematic character step
/// in `gizmo-physics-dynamics` (`update_character`), which reads these fields and writes the
/// entity's `Transform` and `Velocity`. Two things are worth knowing before tuning it. First,
/// a character driven this way should not also be a *dynamic* rigid body: the rigid-body
/// pipeline and this controller would each apply gravity. Second, not every field is read by
/// the step — `speed` and `jump_buffer_time` are values the game reads and acts on (see their
/// own docs), which is why changing them alone appears to do nothing.
///
/// **In the physics world or not.** With a collider and a `Velocity` alone, a character is not in
/// the rigid-body world: a thrown ball flies through it and the world's queries (`raycast`,
/// `cast_shape`, `overlap_shape`) do not see it — it only meets things through its own step. Give
/// it a **kinematic** `RigidBody` (`RigidBody::new_kinematic()`) and it is there: bodies stop
/// against it and bounce off, queries hit it. It moves exactly as it did without one — the body
/// stands where this controller puts it each step, and this controller's `Velocity` stays its own.
/// The body has no velocity of its own for contacts: what a character does to a body it walks into
/// is still `push_force`. Its own queries must then leave it out (a camera sweep from its head, a
/// ray from its eyes): `QueryFilter::excluding` its handle, or put characters on a layer and mask
/// it off.
///
/// Nine fields are `#[serde(skip)]` (`is_grounded`, `coyote_timer`, `jump_buffer_timer`,
/// `drop_through_timer`, `climbing`, `crushed`, `is_submerged`, `standing_on`, `triggers`), so a scene reload
/// restores a character with no coyote grace, no buffered jump or drop, not climbing, neither
/// grounded nor submerged, caught in nothing and inside no trigger until its first step
/// re-derives them; the tuning fields round-trip intact.
///
/// **One-way platforms** ([`Collider::one_way`](crate::Collider::one_way)) are honoured: the
/// character jumps up through one, walks through its sides, and lands on its top — but only
/// with its feet, and only if the feet were on or above that top, so a half-height jump that
/// leaves the feet inside the platform falls back rather than being popped onto it. Set
/// `drop_through_timer` to drop down through one.
///
/// Units are SI throughout — lengths in metres, times in seconds, angles in radians — but
/// the derived unit differs per field (m/s, m/s², per-second rates), so read each field's
/// own doc rather than assuming.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CharacterController {
    /// Nominal ground movement speed in m/s (`5.0` by default).
    ///
    /// Read by the game, not by the character step, which moves the body at
    /// `target_velocity` instead. The usual idiom in the input handler —
    /// `kcc.target_velocity = dir.normalize_or_zero() * kcc.speed` — is what ties the two
    /// together; without it this field has no effect at all.
    pub speed: f32,
    /// How hard the character pushes a dynamic body it walks into, in newtons (`400.0` by
    /// default; `0.0` pushes nothing). Applied along the walking direction for as long as the
    /// body is slower than the character in that direction, so a crate is pushed at walking pace
    /// and a heavy one barely moves; a static or kinematic body is never pushed. Without it a
    /// character stopped at a crate as at a wall.
    #[serde(default = "CharacterController::default_push_force")]
    pub push_force: f32,
    /// Upward launch speed in m/s applied the moment a jump fires (`5.0` by default).
    ///
    /// It is *assigned* to the vertical velocity rather than added as an impulse, so a jump
    /// taken during a fall is not weakened by the downward speed already accumulated. Nothing
    /// scales it by mass — a kinematic character has none as far as this controller cares.
    pub jump_speed: f32,
    /// Downward acceleration in m/s² (`9.81` by default), given as a positive **magnitude**
    /// rather than a signed vector: it is subtracted from the vertical velocity, so a negative
    /// value here makes the character fall upwards.
    ///
    /// This is the character's own gravity, unrelated to the rigid-body world's, and it is
    /// integrated only while `is_grounded` is false and only on land — while submerged,
    /// `buoyancy` and `water_drag` take over entirely.
    pub gravity: f32,
    /// Steepest ground still considered walkable, in **radians** measured from world +Y
    /// (45° by default).
    ///
    /// Ground within this angle carries the character normally; anything steeper makes it
    /// slide at `slope_slide_speed`. The same threshold classifies obstacles: a surface run
    /// into head-on counts as a wall — and so as a step-climb candidate — exactly when its
    /// normal exceeds this angle. `0.0` leaves only perfectly flat ground walkable, and π/2 or
    /// more makes even vertical faces count as walkable ground.
    pub max_slope_angle: f32, // in radians
    /// Speed in m/s at which the character slides down ground steeper than `max_slope_angle`
    /// (`10.0` by default).
    ///
    /// Added to the desired movement along the downslope direction rather than replacing it,
    /// so input still steers during a slide. `0.0` disables sliding, leaving the character
    /// standing on the steep face.
    pub slope_slide_speed: f32,
    /// The tallest ledge the character climbs onto instead of being stopped by, in metres above
    /// the bottom of its collider (`0.3` by default).
    ///
    /// Climbing is attempted only while grounded and only when this is greater than `0.0`, so
    /// `0.0` turns every kerb into a wall. The probe is cast down from this height above the feet
    /// and the ledge top must itself be walkable under `max_slope_angle`. A ledge lower than the
    /// collider's radius is not a step at all: the rounded bottom rides over it.
    pub step_height: f32,
    /// How fast the ground lets the character change its speed, in m/s²; `None` (the default) at
    /// once: it walks at `target_velocity` from the first step and stops dead.
    ///
    /// With a number the feet slip: the character gathers speed no faster than this, slides on when
    /// the input ends, and turns wide. Wet ice is about `1.0`, a wet deck `4.0`, a dry floor `8.0`.
    /// It also has to hold against [`lean`](Self::lean). In the air the same limit applies, so a
    /// slide goes on through a jump. The game writes it — for the ground under the feet, see
    /// [`standing_on`](Self::standing_on).
    #[serde(default)]
    pub grip: Option<f32>,
    /// What pulls the character sideways while it stands, in m/s², world space, `y` ignored: a ship
    /// that heels (`9.81 * sin(angle)` towards the low side), a train that brakes, a wind.
    ///
    /// Up to [`grip`](Self::grip) the feet hold and nothing shows; past it the character slides, and
    /// walking against it slows the slide. With `grip` at `None` it does nothing.
    #[serde(default)]
    pub lean: Vec3,

    /// Whether the character was resting on something at the end of the last step.
    ///
    /// An **output**, not a request: each step recomputes it (from a downward ray on land,
    /// forced to `false` while swimming) before acting on it, so a value written by game code
    /// is overwritten rather than obeyed. `#[serde(skip)]`.
    #[serde(skip)]
    pub is_grounded: bool,

    /// Desired velocity for this step, in **world space**, m/s — the movement request that
    /// drives the whole controller.
    ///
    /// On land only X and Z are honoured; vertical motion comes from `gravity` and
    /// `jump_speed`, so a non-zero `y` will not lift the character — though it does still
    /// count toward the vector's length, which the on-ground slope projection preserves, and
    /// so inflates the resulting horizontal speed. While [`climbing`](Self::climbing) `y` is the
    /// climbing speed, and counts toward nothing else. While submerged all three components are
    /// used, which is what lets a swimmer aim up and down. It is a velocity, not a per-step
    /// displacement — the step applies `dt` itself — and it persists until overwritten, so it
    /// must be set back to `Vec3::ZERO` to stop.
    pub target_velocity: Vec3, // Desired movement from input

    /// Grace period in seconds, after walking off a ledge, during which a jump still works
    /// (`0.1` s by default).
    ///
    /// The *reload* value for `coyote_timer`, refilled on every grounded step; raising it
    /// mid-air changes nothing until the character next touches ground. `0.0` removes the
    /// grace, allowing a jump only on a step that found ground.
    pub coyote_time: f32,
    /// Seconds of coyote grace remaining: refilled to `coyote_time` while grounded, counted
    /// down by `dt` while airborne, and zeroed when a jump fires so one launch cannot be spent
    /// twice.
    ///
    /// Not clamped at zero — it keeps going negative for as long as the character stays
    /// airborne, so only `> 0.0` is meaningful. `#[serde(skip)]`.
    #[serde(skip)]
    pub coyote_timer: f32,

    /// How long, in seconds, a jump press should stay queued while the character cannot yet
    /// jump (`0.1` s by default).
    ///
    /// Like `speed`, this is for the game rather than the step, which never reads it. It is
    /// the value an input handler copies into `jump_buffer_timer` on a jump press.
    pub jump_buffer_time: f32,
    /// Seconds left on a queued jump request; any value `> 0.0` means "jump at the first
    /// opportunity".
    ///
    /// Writing it is how a jump is actually requested: the step fires the jump when this and
    /// `coyote_timer` are both positive, then zeroes both. It is decremented by `dt` only
    /// while still positive, so an expired request settles just below zero instead of running
    /// away — it simply never fires. `#[serde(skip)]`, so a queued jump does not survive a
    /// save/load.
    #[serde(skip)]
    pub jump_buffer_timer: f32,

    /// Seconds left during which the character ignores **one-way** colliders
    /// ([`Collider::one_way`](crate::Collider::one_way)) entirely — how a game lets the player
    /// drop down through the platform they are standing on (the usual "down + jump").
    ///
    /// Written by the game, counted down by `dt` by the step, same idiom as
    /// `jump_buffer_timer`. It only has to last until the feet have sunk below the platform's
    /// top: from then on the platform no longer carries the character anyway (a one-way
    /// collider only ever catches feet that are on or above it). `0.1` s is ample at any step
    /// rate. Solid colliders are unaffected. `#[serde(skip)]`.
    #[serde(skip)]
    pub drop_through_timer: f32,

    /// Whether the character is **climbing** this step: holding on to a ladder, a vine, a rope,
    /// a wall with handholds. An **input**, like `target_velocity` — the game knows where its
    /// ladders are and writes it; the step never changes it. `#[serde(skip)]`.
    ///
    /// While it is set the land step applies no gravity and `target_velocity.y` is the climbing
    /// speed, up or down; X and Z are the walk they always are, so a climber can shuffle
    /// sideways, and with a zero `y` the character hangs where it is. Walls and ceilings stop it
    /// as they stop a jump, and going down it stands on the ground it reaches (`is_grounded`
    /// says so, as ever). A jump can fire from anywhere on the climb, and letting go leaves the
    /// usual coyote grace — **but a jump fired while this is still set is overwritten by the next
    /// step's climbing speed**: to jump off, clear it in the step that asks for the jump.
    /// Swimming takes precedence, as it does over walking.
    ///
    /// Without it `target_velocity.y` does nothing on land, and a ladder was the game rewriting
    /// the character around the step: `gravity` zeroed and put back, `Velocity` written by hand
    /// every step, the coyote timer refilled so that the jump off still fired (Kazma).
    #[serde(skip)]
    pub climbing: bool,

    // ── Su / yüzme ──────────────────────────────────────────
    /// Net upward lift acceleration while submerged (m/s²). 0 = neutral buoyancy, >0 rises to the
    /// surface; together with drag it settles at a terminal ascent speed.
    pub buoyancy: f32,
    /// Linear drag coefficient in water (each step `vel *= 1 - water_drag*dt`). Makes water viscous.
    pub water_drag: f32,
    /// How fast the swim thrust approaches `target_velocity` (water responsiveness).
    pub swim_acceleration: f32,
    /// How far below the water's surface the character's **centre** floats, in metres (`0.0` by
    /// default). Buoyancy lifts it to that line and it cannot swim above it. At `0` the centre
    /// rides on the surface — the upper half of the body out of the water, standing waist-deep
    /// in a lake of any depth; a swimmer with only its head out wants about half its height less
    /// a head (Fenerci: 0.55 for a 1.8 m character).
    #[serde(default)]
    pub swim_depth: f32,
    /// How high above the water's surface a ledge may be for a swimmer to **climb out onto it**,
    /// in metres (`0.0` by default: off). A swimmer pushing against a bank, a pool's rim or a
    /// boat's deck whose top is no higher than this — and any shelf under the water its feet do
    /// not clear — is put on top of it, where there is room to stand. Not while it is swimming
    /// downward: a diver is not hoisted onto the shelf beside it. Without it the swim mode
    /// has no way up: it does not climb steps, so a pool with a rim could only be left where its
    /// bottom rose to wading depth (a ramp, stairs), and a game had to build those into every
    /// shore (Fenerci's cistern).
    #[serde(default)]
    pub swim_climb: f32,
    /// The moving body this character is **caught in**: one that has pushed it as far as it could
    /// be pushed — against a wall, into a corner — and is still inside it by more than a hand's
    /// width. `None` when nothing is crushing it. An **output**, rewritten every step
    /// (`#[serde(skip)]`): the step moves a character out of the way of a moving body, and when
    /// there is no way it says so here, for the game to decide what a crusher does.
    #[serde(skip)]
    pub crushed: Option<crate::BodyHandle>,
    /// Runtime: is the character currently inside a water volume (swim mode active). Not serialised.
    #[serde(skip)]
    pub is_submerged: bool,
    /// The body under the character's feet at the end of the last step's ground check, `None` in the
    /// air and in the water: how a game knows it is on ice, on a metal grating, on a lift. An
    /// **output**, rewritten every step. `#[serde(skip)]`.
    #[serde(skip)]
    pub standing_on: Option<crate::BodyHandle>,
    /// The trigger colliders ([`Collider::is_trigger`](crate::Collider::is_trigger)) the
    /// character's collider overlapped at the end of the last step — a pressure plate it stands
    /// on, a door sensor, a goal zone. An **output**, rewritten every step. `#[serde(skip)]`.
    ///
    /// A character without a `RigidBody` is not in the physics world, so the world's
    /// `trigger_events()` never name it; this is where a game finds out. The step walks
    /// through trigger colliders rather than into them.
    #[serde(skip)]
    pub triggers: Vec<crate::BodyHandle>,
}

impl CharacterController {
    fn default_push_force() -> f32 {
        400.0
    }
}

impl Default for CharacterController {
    fn default() -> Self {
        Self {
            speed: 5.0,
            push_force: Self::default_push_force(),
            jump_speed: 5.0,
            gravity: 9.81,
            max_slope_angle: 45.0_f32.to_radians(),
            slope_slide_speed: 10.0,
            step_height: 0.3,
            grip: None,
            lean: Vec3::ZERO,
            is_grounded: false,
            target_velocity: Vec3::ZERO,
            coyote_time: 0.1,
            coyote_timer: 0.0,
            jump_buffer_time: 0.1,
            jump_buffer_timer: 0.0,
            drop_through_timer: 0.0,
            climbing: false,
            buoyancy: 2.0,
            water_drag: 2.0,
            swim_acceleration: 8.0,
            swim_depth: 0.0,
            swim_climb: 0.0,
            crushed: None,
            is_submerged: false,
            standing_on: None,
            triggers: Vec::new(),
        }
    }
}

#[cfg(feature = "ecs")]
gizmo_core::impl_component!(CharacterController);
