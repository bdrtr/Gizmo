use gizmo_math::Vec3;
use gizmo_physics_core::components::CharacterController;
use gizmo_physics_core::raycast::{Ray, Raycast};
use gizmo_physics_core::BodyHandle;
use gizmo_physics_core::{Collider, ColliderShape, Transform};
use gizmo_physics_rigid::components::Velocity;

/// How far, in metres, a character's feet may already be *below* a one-way platform's top and
/// still be caught by it. Covers float rounding at an exact landing; anything deeper means the
/// feet are inside the platform, which then lets them through.
const ONE_WAY_SKIN: f32 = 1e-3;

/// Whether a ray hit on `col` stops the character.
///
/// `d` is the hit distance from a ray origin that sits `radius` behind the character's surface
/// (a capsule's sphere centre), `n` the hit normal and `motion` the character's velocity. Solid
/// colliders always block. A one-way collider ([`Collider::one_way`]) blocks only:
/// - when the character is not dropping through (`dropping`),
/// - for the **feet** (`feet`) — the body's middle and head rays pass through it, or a character
///   sinking through one would snag on it with its chest,
/// - when the feet are on or above the surface (`d - radius >= -ONE_WAY_SKIN`), and
/// - under the same normal/velocity rule the rigid pipeline applies to contacts
///   ([`Collider::one_way_keeps`]): the top side, and not while moving up through it.
///
/// A ray that starts inside a shape reports its exit face, so a character rising through a
/// platform sees the top face with an upward motion, and one sinking through it sees the bottom
/// face — both rejected by that last rule.
fn blocks(
    col: &Collider,
    col_trans: &Transform,
    d: f32,
    n: Vec3,
    radius: f32,
    motion: Vec3,
    feet: bool,
    dropping: bool,
) -> bool {
    let Some(up) = col.one_way else {
        return true;
    };
    !dropping
        && feet
        && d - radius >= -ONE_WAY_SKIN
        && Collider::one_way_keeps(col_trans.rotation * up, n, motion)
}

/// A character's `(height, radius)` as the controller reads them off its collider — the one place
/// that decides it, so the ground probe in `character_controller_system` casts from the same
/// feet the step does.
pub(crate) fn character_dims(collider: &Collider) -> (f32, f32) {
    match &collider.shape {
        ColliderShape::Capsule(c) => (c.half_height * 2.0 + c.radius * 2.0, c.radius),
        ColliderShape::Box(b) => (
            b.half_extents.y * 2.0,
            b.half_extents.x.min(b.half_extents.z),
        ),
        ColliderShape::Sphere(s) => (s.radius * 2.0, s.radius),
        ColliderShape::Cylinder(c) => (c.half_height * 2.0, c.radius),
        // A cone's widest point is its base, which is what a character sweeps with.
        ColliderShape::Cone(c) => (c.half_height * 2.0, c.radius),
        _ => (2.0, 0.5), // fallback
    }
}

/// Advances a kinematic character controller by one fixed step.
///
/// Resolves ground detection, gravity, slope movement, wall sliding and step
/// climbing, mutating `transform` and `vel` in place. One-way colliders are walked and jumped
/// through and landed on (see [`CharacterController`]'s docs for the rule). `colliders` must contain
/// all scene colliders to test against; the entry whose entity equals `_entity`
/// (the character itself) is skipped automatically.
#[tracing::instrument(
    skip_all,
    level = "trace",
    name = "update_character",
    fields(entity = ?_entity)
)]
pub fn update_character(
    _entity: BodyHandle,
    kcc: &mut CharacterController,
    transform: &mut Transform,
    vel: &mut Velocity,
    collider: &Collider,
    colliders: &[(BodyHandle, Transform, Collider)],
    water_surface_y: Option<f32>,
    dt: f32,
) {
    update_character_with_hits(
        _entity,
        kcc,
        transform,
        vel,
        collider,
        colliders,
        water_surface_y,
        dt,
        &mut Vec::new(),
    );
}

/// [`update_character`], also reporting what the character walked into: each body that stopped
/// it this step, with the (unit) direction it was walking — what `character_controller_system`
/// pushes dynamic bodies with ([`CharacterController::push_force`]).
#[allow(clippy::too_many_arguments)]
pub fn update_character_with_hits(
    _entity: BodyHandle,
    kcc: &mut CharacterController,
    transform: &mut Transform,
    vel: &mut Velocity,
    collider: &Collider,
    colliders: &[(BodyHandle, Transform, Collider)],
    // Karakter bir su hacmindeyse yüzeyin dünya-Y'si (yüzme modunu tetikler); değilse None.
    // Çağıran `PhysicsWorld::water_at(pos)` ile türetir.
    water_surface_y: Option<f32>,
    dt: f32,
    hits: &mut Vec<(BodyHandle, Vec3)>,
) {
    step_character(
        _entity,
        kcc,
        transform,
        vel,
        collider,
        colliders,
        None,
        water_surface_y,
        dt,
        hits,
    );
}

/// [`update_character_with_hits`] with each collider's world box given (`aabbs[i]` is
/// `colliders[i]`'s), as `character_controller_system` computes them once a step for every
/// character instead of each character computing every box again: with a hundred characters in a
/// world of a thousand colliders that was 100 000 boxes a step, and the larger part of `dunya`'s
/// physics time (measured 2026-11-16: 2.7 ms of 4.3).
#[cfg(feature = "ecs")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn update_character_prefiltered(
    entity: BodyHandle,
    kcc: &mut CharacterController,
    transform: &mut Transform,
    vel: &mut Velocity,
    collider: &Collider,
    colliders: &[(BodyHandle, Transform, Collider)],
    aabbs: &[gizmo_math::Aabb],
    water_surface_y: Option<f32>,
    dt: f32,
    hits: &mut Vec<(BodyHandle, Vec3)>,
) {
    debug_assert_eq!(colliders.len(), aabbs.len());
    step_character(
        entity,
        kcc,
        transform,
        vel,
        collider,
        colliders,
        Some(aabbs),
        water_surface_y,
        dt,
        hits,
    );
}

#[allow(clippy::too_many_arguments)]
fn step_character(
    _entity: BodyHandle,
    kcc: &mut CharacterController,
    transform: &mut Transform,
    vel: &mut Velocity,
    collider: &Collider,
    colliders: &[(BodyHandle, Transform, Collider)],
    aabbs: Option<&[gizmo_math::Aabb]>,
    water_surface_y: Option<f32>,
    dt: f32,
    hits: &mut Vec<(BodyHandle, Vec3)>,
) {
    let (height, radius) = character_dims(collider);

    // NOTE: KCC entities should NOT have a RigidBody component (or they must be kinematic).
    // If they have a dynamic RigidBody, the physics system will apply gravity twice.

    // 1. Raycast downwards to check for ground
    let foot_pos = transform.position - Vec3::new(0.0, height * 0.5 - radius, 0.0);
    let ray = Ray::new(foot_pos, Vec3::new(0.0, -1.0, 0.0));

    let grounded_threshold = radius + 0.1;

    let (near_colliders, near_triggers) = nearby_colliders(
        _entity, kcc, transform, colliders, aabbs, height, radius, dt,
    );

    let dropping = kcc.drop_through_timer > 0.0;
    let (ground_dist, ground_normal, ground) =
        ground_below(&ray, &near_colliders, radius, vel, dropping);
    let start = transform.position;

    // **Shallow water is waded, not swum.** The swim mode holds the character at the surface,
    // so with its centre in the water it could never rise out of it: at a shore whose bottom
    // climbs gently it swam against the slope for ever, and the player was stuck in the lake.
    // Where the ground under the feet is near and the water over it is under chest height
    // (`WADE_DEPTH` of the character's height), the character walks — land gravity, ground
    // snap, steps — and so walks out. It is also what keeps a swimmer out of the ground: the swim
    // step holds the centre at the surface, and over a bottom higher than half the character's
    // height under it that pushed the feet into the lake bed (measured in `dunya`: 0.95 m into
    // the shore, "stuck inside the map"). `WADE_DEPTH` above one half means the swim mode is only
    // ever used where the feet clear the bottom.
    //
    // A character that floats deeper (`swim_depth`) has its feet deeper too: where they touch
    // bottom is where it stands, so the wading depth follows — never less than the depth of a
    // floating swimmer's feet. Without that a swimmer with only its head out could not come
    // ashore at all: its feet met the rising bottom below the depth it was allowed to wade at.
    const WADE_DEPTH: f32 = 0.7;
    let wade_depth = (height * WADE_DEPTH).max(height * 0.5 + kcc.swim_depth.max(0.0) + 0.05);
    let in_water = water_surface_y.is_some();
    let water_surface_y = water_surface_y.filter(|surface_y| {
        let ground_near = ground_dist <= radius + 0.6;
        let ground_y = foot_pos.y - ground_dist;
        !(ground_near && surface_y - ground_y < wade_depth)
    });
    // A swimmer that has just found its feet: what is left of the buoyancy's upward speed (a few
    // micrometres a second, once it floats) would keep the land step from settling it on the
    // ground — the snap is for a character that is not rising — and it stood sunk into the step
    // it had drifted over, unable to climb the next.
    if in_water && water_surface_y.is_none() && kcc.is_submerged {
        vel.linear.y = vel.linear.y.min(0.0);
    }

    // ── SU / YÜZME ──────────────────────────────────────────
    // Karakter bir su hacmindeyse (merkez zone içinde → water_surface_y = Some) buoyant 6DOF
    // yüzme moduna geç: kara yerçekimi/ground-snap/step YOK; onun yerine kaldırma + su drag +
    // 3D itiş (target_velocity Y dahil yukarı/aşağı) + duvar/teren kayması. Merkez su yüzeyini
    // aşınca (veya zone'dan çıkınca) çağıran None geçer → kara moduna döner. Sığ suda (yukarıda)
    // kara modu.
    if let Some(surface_y) = water_surface_y {
        if !kcc.is_submerged {
            tracing::debug!(
                entity = ?_entity,
                surface_y,
                depth = surface_y - transform.position.y,
                "[KCC] entered water — switching to swim mode (land gravity/ground-snap/step disabled)"
            );
        }
        kcc.is_submerged = true;
        kcc.is_grounded = false;
        kcc.standing_on = None;
        swim_step(
            kcc,
            transform,
            vel,
            &near_colliders,
            height,
            radius,
            surface_y,
            dt,
        );
        record_triggers(kcc, transform, collider, &near_triggers);
        return;
    }
    if kcc.is_submerged {
        tracing::debug!(entity = ?_entity, "[KCC] left water — switching back to land mode");
    }
    kcc.is_submerged = false;

    land_step(
        kcc,
        transform,
        vel,
        _entity,
        ground_dist,
        grounded_threshold,
        radius,
        dropping,
        dt,
    );

    kcc.standing_on = ground.filter(|_| kcc.is_grounded);

    let desired_move = horizontal_move(kcc, ground_normal, _entity);
    let walk = held_by_grip(kcc, vel.linear, desired_move, dt);
    vel.linear.x = walk.x;
    vel.linear.z = walk.z;

    transform.position = slide_along_walls(
        kcc,
        transform.position,
        vel,
        &near_colliders,
        _entity,
        height,
        radius,
        dropping,
        dt,
        hits,
    );
    if transform.position.y < start.y - 1e-4 && !kcc.climbing {
        transform.position = clear_of_walls(
            kcc,
            transform.position,
            vel,
            &near_colliders,
            height,
            radius,
            dropping,
            dt,
        );
    }
    record_triggers(kcc, transform, collider, &near_triggers);
}

/// The horizontal velocity the feet manage this step, coming from `now` and wanting `wanted`: all of
/// it without a [`CharacterController::grip`], and with one no more change than it allows, against
/// what [`CharacterController::lean`] pulls with.
fn held_by_grip(kcc: &CharacterController, now: Vec3, wanted: Vec3, dt: f32) -> Vec3 {
    let flat = |v: Vec3| Vec3::new(v.x, 0.0, v.z);
    let wanted = flat(wanted);
    let Some(grip) = kcc.grip else {
        return wanted;
    };
    let pull = if kcc.is_grounded {
        flat(kcc.lean) * dt
    } else {
        Vec3::ZERO
    };
    let carried = flat(now) + pull;
    carried + (wanted - carried).clamp_length_max(grip.max(0.0) * dt)
}

/// How fast, in m/s, a character that came down into a wall is moved out of it.
const CLEAR_SPEED: f32 = 3.0;

/// Where a character that has just come down stands clear of what is beside it.
///
/// **It went down into the ledge it stepped off.** The way down — a fall, the snap to the ground — is
/// asked of one ray under the middle of the body, so a character whose middle was past an edge fell
/// straight, with up to its radius of flank inside the wall under that edge, and stayed so at the
/// bottom; likewise one standing on something that sank beside a wall (Kazma: 0.18 m into a pit's
/// rim). Sweeping the whole capsule down instead would hold it up on every slope, where the ray lets
/// the round bottom rest a little inside the ground. So it still comes down by the ray, and is
/// then moved out sideways, over a few steps.
///
/// Only walls: ground it can walk on is the ray's business, and so is anything low enough for the
/// round bottom to ride over while it stands ([`CharacterController::step_height`]). In the air the
/// edge it is passing pushes it off as well, unless the player is steering onto that ledge.
#[allow(clippy::too_many_arguments)]
fn clear_of_walls(
    kcc: &CharacterController,
    mut position: Vec3,
    vel: &Velocity,
    near_colliders: &[&(BodyHandle, Transform, Collider)],
    height: f32,
    radius: f32,
    dropping: bool,
    dt: f32,
) -> Vec3 {
    use gizmo_physics_core::narrowphase::NarrowPhase;
    /// Left in: a character at rest against a wall touches it.
    const SLACK: f32 = 0.005;
    /// A side this near upright is a wall whatever the character's height above its edge.
    const UPRIGHT: f32 = 0.05;
    let body = Collider::capsule(radius, (height * 0.5 - radius).max(0.0)).shape;
    let too_steep = gizmo_math::portable::cos(kcc.max_slope_angle);
    let falling = !kcc.is_grounded && vel.linear.y <= 0.0;
    let mut budget = CLEAR_SPEED * dt;
    for _ in 0..4 {
        let deepest = near_colliders
            .iter()
            .filter(|(_, _, c)| c.one_way.is_none())
            .flat_map(|(_, t, c)| {
                NarrowPhase::test_collision_manifold(
                    &body,
                    position,
                    gizmo_math::Quat::IDENTITY,
                    &c.shape,
                    t.position,
                    t.rotation,
                )
            })
            .filter_map(|contact| {
                // The normal runs from the character into what it is in.
                let out = -contact.normal;
                let aside = Vec3::new(out.x, 0.0, out.z);
                let wall = out.y.abs() < UPRIGHT;
                let edge = falling
                    && (0.0..too_steep).contains(&out.y)
                    && kcc.target_velocity.dot(aside) >= -1e-3;
                // Along the ground by what of the depth lies along it: too little for an edge
                // rather than too much, and the next step has the rest.
                (wall || edge).then(|| aside * (contact.penetration - SLACK).max(0.0))
            })
            .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()));
        let Some(aside) = deepest.map(|a| a.clamp_length_max(budget)) else {
            break;
        };
        let distance = aside.length();
        if distance < 1e-4 {
            break;
        }
        // Not out of one wall into another.
        let way = aside / distance;
        let (_, free, _, _) = sweep_walls(
            position,
            way,
            distance,
            near_colliders,
            height,
            radius,
            vel,
            dropping,
        );
        position += aside * free;
        budget -= distance;
        if budget < 1e-4 || free < 1.0 {
            break;
        }
    }
    position
}

/// The colliders near enough to matter this step (an AABB around the character, as wide as it could
/// move), the trigger volumes apart: those are not stood on or walked into, only reported.
#[allow(clippy::too_many_arguments)]
fn nearby_colliders<'a>(
    _entity: BodyHandle,
    kcc: &CharacterController,
    transform: &Transform,
    colliders: &'a [(BodyHandle, Transform, Collider)],
    aabbs: Option<&[gizmo_math::Aabb]>,
    height: f32,
    radius: f32,
    dt: f32,
) -> (
    Vec<&'a (BodyHandle, Transform, Collider)>,
    Vec<&'a (BodyHandle, Transform, Collider)>,
) {
    // AABB pre-filter: gather colliders near the character
    let max_move_dist =
        (kcc.target_velocity.length() + kcc.gravity * dt + kcc.jump_speed) * dt * 2.0;
    let char_aabb = gizmo_math::Aabb {
        min: (transform.position - Vec3::splat(height.max(radius) + max_move_dist)).into(),
        max: (transform.position + Vec3::splat(height.max(radius) + max_move_dist)).into(),
    };

    // A trigger volume is not something to stand on or walk into: it goes to its own list,
    // read only to report what the character ends the step inside (`CharacterController::triggers`).
    let mut near_colliders = Vec::new();
    let mut near_triggers = Vec::new();
    for (i, col_data) in colliders.iter().enumerate() {
        if col_data.0 == _entity {
            continue;
        }
        let aabb = match aabbs {
            Some(boxes) => boxes[i],
            None => col_data
                .2
                .compute_aabb(col_data.1.position, col_data.1.rotation),
        };
        if char_aabb.intersects(aabb) {
            if col_data.2.is_trigger {
                near_triggers.push(col_data);
            } else {
                near_colliders.push(col_data);
            }
        }
    }
    (near_colliders, near_triggers)
}

/// The nearest ground under the feet that holds the character, `(distance, normal, body)`;
/// `f32::MAX`, zero and `None` with none.
fn ground_below(
    ray: &Ray,
    near_colliders: &[&(BodyHandle, Transform, Collider)],
    radius: f32,
    vel: &Velocity,
    dropping: bool,
) -> (f32, Vec3, Option<BodyHandle>) {
    let mut ground_dist = f32::MAX;
    let mut ground_normal = Vec3::ZERO;
    let mut ground = None;

    // The ground is only ever wanted this far below the feet: grounded within `radius + 0.1`, the
    // wading test within `radius + 0.6`. A ray not bounded by it walked the whole terrain.
    let ground_reach = radius + 0.7;
    for (col_ent, col_trans, col) in near_colliders {
        if let Some((d, n)) = Raycast::ray_shape_within(ray, &col.shape, col_trans, ground_reach) {
            if d < ground_dist && blocks(col, col_trans, d, n, radius, vel.linear, true, dropping) {
                ground_dist = d;
                ground_normal = n;
                ground = Some(*col_ent);
            }
        }
    }
    (ground_dist, ground_normal, ground)
}

/// The land step's vertical part: the drop-through timer, grounded or not, coyote time and the jump
/// buffer, the snap to the ground, the jump, gravity.
#[allow(clippy::too_many_arguments)]
fn land_step(
    kcc: &mut CharacterController,
    transform: &mut Transform,
    vel: &mut Velocity,
    _entity: BodyHandle,
    ground_dist: f32,
    grounded_threshold: f32,
    radius: f32,
    dropping: bool,
    dt: f32,
) {
    if dropping {
        kcc.drop_through_timer -= dt;
    }

    let was_grounded = kcc.is_grounded;
    kcc.is_grounded = ground_dist <= grounded_threshold;
    if was_grounded != kcc.is_grounded {
        tracing::debug!(
            entity = ?_entity,
            grounded = kcc.is_grounded,
            ground_dist,
            threshold = grounded_threshold,
            vy = vel.linear.y,
            "[KCC] ground contact changed"
        );
    }

    // Update Timers
    if kcc.is_grounded {
        kcc.coyote_timer = kcc.coyote_time;
    } else {
        kcc.coyote_timer -= dt;
    }

    if kcc.jump_buffer_timer > 0.0 {
        kcc.jump_buffer_timer -= dt;
    }

    // Climbing (a ladder, a vine): the vertical speed is the one asked for, and letting go
    // leaves the grace a ledge leaves. Below, a climber going down is put on the ground it
    // reaches like anyone else, and gravity is not applied.
    if kcc.climbing {
        kcc.coyote_timer = kcc.coyote_time;
        vel.linear.y = kcc.target_velocity.y;
    }

    // Snap to ground if close enough
    if kcc.is_grounded && vel.linear.y <= 0.0 {
        transform.position.y -= ground_dist - radius;
        vel.linear.y = 0.0;
    }

    // Process Jump (Buffered and Coyote). A climber has something to push off from wherever it
    // is, whatever its coyote time.
    if kcc.jump_buffer_timer > 0.0 && (kcc.coyote_timer > 0.0 || kcc.climbing) {
        tracing::debug!(
            entity = ?_entity,
            jump_speed = kcc.jump_speed,
            coyote_remaining = kcc.coyote_timer,
            buffer_remaining = kcc.jump_buffer_timer,
            "[KCC] jump fired (buffered + coyote)"
        );
        vel.linear.y = kcc.jump_speed;
        kcc.jump_buffer_timer = 0.0;
        kcc.coyote_timer = 0.0;
        kcc.is_grounded = false;
    }

    // 2. Apply Gravity
    if !kcc.is_grounded && !kcc.climbing {
        vel.linear.y -= kcc.gravity * dt;
    }
}

/// The horizontal move this step: the input along the ground on a walkable slope, or the slide down
/// a steep one.
fn horizontal_move(
    kcc: &CharacterController,
    mut ground_normal: Vec3,
    _entity: BodyHandle,
) -> Vec3 {
    // A climber's `y` is its climbing speed (`land_step`), not part of its walk.
    let wanted = if kcc.climbing {
        Vec3::new(kcc.target_velocity.x, 0.0, kcc.target_velocity.z)
    } else {
        kcc.target_velocity
    };
    let mut desired_move = wanted;

    if kcc.is_grounded {
        if ground_normal.length_squared() < 1e-6 {
            ground_normal = Vec3::new(0.0, 1.0, 0.0);
        }

        let slope_angle = ground_normal.angle_between(Vec3::new(0.0, 1.0, 0.0));

        if slope_angle <= kcc.max_slope_angle {
            desired_move = desired_move - ground_normal * desired_move.dot(ground_normal);
            if desired_move.length_squared() > 1e-6 {
                desired_move = desired_move.normalize() * wanted.length();
            }
        } else {
            // Sliding down steep slope using new slope_slide_speed.
            // Project the downward (gravity) direction onto the slope plane to get the
            // true downslope direction, rather than the horizontal component of the normal.
            let down = Vec3::new(0.0, -1.0, 0.0);
            let slide_dir = (down - ground_normal * down.dot(ground_normal)).normalize_or_zero();
            desired_move += slide_dir * kcc.slope_slide_speed;
            tracing::trace!(
                entity = ?_entity,
                slope_deg = slope_angle.to_degrees(),
                max_slope_deg = kcc.max_slope_angle.to_degrees(),
                slide_speed = kcc.slope_slide_speed,
                "[KCC] slope too steep — sliding down"
            );
        }
    }
    desired_move
}

/// Moves the character from `position` by this step's velocity, sliding along what it hits and
/// stepping up onto ledges low enough; returns where it ends. What stopped it goes into `hits`.
#[allow(clippy::too_many_arguments)]
fn slide_along_walls(
    kcc: &CharacterController,
    position: Vec3,
    vel: &mut Velocity,
    near_colliders: &[&(BodyHandle, Transform, Collider)],
    _entity: BodyHandle,
    height: f32,
    radius: f32,
    dropping: bool,
    dt: f32,
    hits: &mut Vec<(BodyHandle, Vec3)>,
) -> Vec3 {
    // 4. Collision Sliding against Walls
    let move_delta = vel.linear * dt;
    let mut final_delta = move_delta;

    let mut current_pos = position;
    for _ in 0..3 {
        let move_dist = final_delta.length();
        if move_dist < 1e-4 {
            break;
        }

        let move_dir = final_delta.normalize_or_zero();

        let (hit, min_t, closest_n, closest_ent) = sweep_walls(
            current_pos,
            move_dir,
            move_dist,
            near_colliders,
            height,
            radius,
            vel,
            dropping,
        );

        if hit {
            // Attempt Step Climbing
            let climbed = if kcc.is_grounded && kcc.step_height > 0.0 {
                try_step_up(
                    kcc,
                    current_pos,
                    move_dir,
                    move_dist,
                    min_t,
                    closest_n,
                    near_colliders,
                    height,
                    radius,
                    vel,
                    dropping,
                )
            } else {
                None
            };

            if let Some(raised) = climbed {
                current_pos = raised;
                // We climbed onto the ledge and already advanced up to the wall
                // base (`move_dist * min_t`). Reduce `final_delta` to the *remaining*
                // movement so the next sweep iteration carries us forward onto the
                // ledge without re-applying the whole delta. Without this the loop
                // would run again with the full (unchanged) `final_delta` and, now
                // that the raised body clears the wall, add another full `move_dist`
                // — making the character lurch forward by up to ~2× its intended
                // speed every time it steps up.
                final_delta = move_dir * (move_dist * (1.0 - min_t)).max(0.0);
                tracing::trace!(
                    entity = ?_entity,
                    new_y = current_pos.y,
                    "[KCC] step-climb: raised onto ledge, carrying remaining move"
                );
            } else {
                current_pos += move_dir * (move_dist * min_t).max(0.0);
                // Report what stopped us, with the horizontal direction we were walking —
                // the system pushes it if it is a dynamic body. A floor-like normal (a slope
                // the character can walk) is ground, not something to push.
                if let Some(ent) = closest_ent {
                    let flat = Vec3::new(move_dir.x, 0.0, move_dir.z).normalize_or_zero();
                    if flat != Vec3::ZERO
                        && closest_n.angle_between(Vec3::Y) > kcc.max_slope_angle
                        && !hits.iter().any(|(e, _)| *e == ent)
                    {
                        hits.push((ent, flat));
                    }
                }

                let remaining_dist = move_dist * (1.0 - min_t);
                let remaining_dir = move_dir;

                let slide_dir = remaining_dir - closest_n * remaining_dir.dot(closest_n);
                final_delta = slide_dir * remaining_dist;

                vel.linear = vel.linear - closest_n * vel.linear.dot(closest_n);
                tracing::trace!(
                    entity = ?_entity,
                    normal = ?closest_n,
                    blocked_frac = 1.0 - min_t,
                    "[KCC] wall hit — deflecting velocity and sliding along surface"
                );
            }
        } else {
            current_pos += final_delta;
            break;
        }
    }
    current_pos
}

/// Sweeps the character's three heights (feet, middle, head) along `move_dir` for `move_dist`:
/// `(hit, fraction of the move before the nearest hit, its normal, its body)`.
#[allow(clippy::too_many_arguments)]
fn sweep_walls(
    current_pos: Vec3,
    move_dir: Vec3,
    move_dist: f32,
    near_colliders: &[&(BodyHandle, Transform, Collider)],
    height: f32,
    radius: f32,
    vel: &Velocity,
    dropping: bool,
) -> (bool, f32, Vec3, Option<BodyHandle>) {
    let mut hit = false;
    let mut closest_n = Vec3::ZERO;
    let mut closest_ent = None;
    let mut min_t = 1.0;

    let sweep_heights = [-height * 0.5 + radius, 0.0, height * 0.5 - radius];

    for (i, h_offset) in sweep_heights.into_iter().enumerate() {
        let mut local_min_t = 1.0;
        let mut local_closest_n = Vec3::ZERO;
        let mut local_closest_ent = None;
        let origin = current_pos + Vec3::new(0.0, h_offset, 0.0);
        let move_ray = Ray::new(origin, move_dir);

        // A hit further than this step's move past the character's surface stops nothing.
        let reach = move_dist + radius + 0.05;
        for (col_ent, col_trans, col) in near_colliders {
            if let Some((d, n)) = Raycast::ray_shape_within(&move_ray, &col.shape, col_trans, reach)
            {
                // The character's surface sits `radius` ahead of its center. Clamp
                // the surface distance to 0 so a contact or slightly-penetrating hit
                // (`d - radius <= 0`, common exactly at contact where FP rounding
                // makes it a hair negative) still BLOCKS (min_t → 0) instead of being
                // rejected by an `actual_d >= 0` test — which let the body walk
                // straight through the wall.
                if d >= 0.0 && blocks(col, col_trans, d, n, radius, vel.linear, i == 0, dropping) {
                    let actual_d = (d - radius).max(0.0);
                    if actual_d < move_dist * local_min_t {
                        local_min_t = actual_d / move_dist;
                        local_closest_n = n;
                        local_closest_ent = Some(*col_ent);
                    }
                }
            }
        }
        if local_min_t < min_t {
            min_t = local_min_t;
            closest_n = local_closest_n;
            closest_ent = local_closest_ent;
            hit = true;
        }
    }
    (hit, min_t, closest_n, closest_ent)
}

/// Step climbing, for a grounded character that hit a wall: the ledge's top found by a ray cast
/// down from `step_height` above the feet, just inside the wall. `Some(where it stands)` when the
/// ledge is low enough, walkable and higher than the feet.
#[allow(clippy::too_many_arguments)]
fn try_step_up(
    kcc: &CharacterController,
    mut current_pos: Vec3,
    move_dir: Vec3,
    move_dist: f32,
    min_t: f32,
    closest_n: Vec3,
    near_colliders: &[&(BodyHandle, Transform, Collider)],
    height: f32,
    radius: f32,
    vel: &Velocity,
    dropping: bool,
) -> Option<Vec3> {
    // Determine if the hit normal represents a wall
    let wall_angle = closest_n.angle_between(Vec3::new(0.0, 1.0, 0.0));
    if wall_angle > kcc.max_slope_angle {
        // Cast down from `step_height` above the bottom of the collider, slightly
        // forward into the obstacle: a ledge is a step only when its top is between
        // the feet and that height. This was cast from `step_height` above the
        // bottom sphere's *centre* and accepted twice that distance, so a capsule of
        // radius 0.35 climbed anything up to ~0.65 m with `step_height` 0.3 — a
        // bridge's railing among them (`dunya`, 2026-11-16).
        const STEP_SKIN: f32 = 0.01;
        let step_check_origin = current_pos
            + Vec3::new(0.0, -height * 0.5 + kcc.step_height + STEP_SKIN, 0.0)
            + move_dir * (radius + 0.05); // Push forward into the wall

        let step_down_ray = Ray::new(step_check_origin, Vec3::new(0.0, -1.0, 0.0));

        let mut step_dist = f32::MAX;
        let mut step_normal = Vec3::ZERO;

        for (_col_ent, col_trans, col) in near_colliders {
            if let Some((d, n)) = Raycast::ray_shape_within(
                &step_down_ray,
                &col.shape,
                col_trans,
                kcc.step_height + STEP_SKIN,
            ) {
                if d < step_dist && blocks(col, col_trans, d, n, 0.0, vel.linear, true, dropping) {
                    step_dist = d;
                    step_normal = n;
                }
            }
        }

        // If we found a surface within step_height bounds and it's walkable
        if step_dist <= kcc.step_height + STEP_SKIN {
            let step_slope_angle = step_normal.angle_between(Vec3::new(0.0, 1.0, 0.0));
            if step_slope_angle <= kcc.max_slope_angle {
                // Calculate new Y position
                let target_y = step_check_origin.y - step_dist + height * 0.5 - radius;
                // Only step up, don't step down (handled by gravity/ground snapping)
                if target_y > current_pos.y + 0.01 {
                    current_pos.y = target_y + 0.01; // Tiny lift to avoid precision issues
                    current_pos += move_dir * (move_dist * min_t).max(0.0); // Move forward to the ledge
                    return Some(current_pos);
                }
            }
        }
    }
    None
}

/// Writes [`CharacterController::triggers`]: the trigger colliders the character's collider
/// overlaps where the step left it.
fn record_triggers(
    kcc: &mut CharacterController,
    transform: &Transform,
    collider: &Collider,
    near_triggers: &[&(BodyHandle, Transform, Collider)],
) {
    use gizmo_physics_core::narrowphase::NarrowPhase;
    kcc.triggers.clear();
    for (handle, t, c) in near_triggers {
        let inside = NarrowPhase::test_collision(
            &collider.shape,
            transform.position,
            transform.rotation,
            &c.shape,
            t.position,
            t.rotation,
        )
        .is_some();
        if inside {
            kcc.triggers.push(*handle);
        }
    }
}

/// Where a swimmer pushing against a ledge stands once it has climbed onto it, if there is such
/// a ledge: one ahead of where it is swimming, whose top is above its feet and no more than
/// [`CharacterController::swim_climb`] above the water, flat enough to stand on, with room for
/// the character above it. `None` when it is not pushing anywhere, the setting is off, or there is
/// no such ledge within reach (a wall goes up past the reach; open water has nothing ahead).
fn climb_out(
    kcc: &CharacterController,
    at: Vec3,
    near_colliders: &[&(BodyHandle, Transform, Collider)],
    height: f32,
    radius: f32,
    water_y: f32,
) -> Option<Vec3> {
    // Off; or diving — a swimmer on its way down is not hoisted onto the shelf beside it.
    if kcc.swim_climb <= 0.0 || kcc.target_velocity.y < -0.1 {
        return None;
    }
    let ahead = Vec3::new(kcc.target_velocity.x, 0.0, kcc.target_velocity.z);
    if ahead.length_squared() < 1.0e-4 {
        return None;
    }
    let ahead = ahead.normalize();
    let feet = at.y - height * 0.5;
    let reach_top = water_y + kcc.swim_climb;
    // Straight down onto the ledge, from just above the highest top it may have.
    let over = at + ahead * (radius + 0.3);
    let probe = Ray::new(Vec3::new(over.x, reach_top + 0.05, over.z), Vec3::NEG_Y);
    let mut top: Option<(f32, Vec3)> = None;
    for (_, ct, c) in near_colliders {
        if c.is_trigger {
            continue;
        }
        if let Some((d, n)) = Raycast::ray_shape(&probe, &c.shape, ct) {
            if d >= 0.0 && top.is_none_or(|(best, _)| d < best) {
                top = Some((d, n));
            }
        }
    }
    let (d, normal) = top?;
    let top_y = reach_top + 0.05 - d;
    // A ledge, not the bottom it is already over; and one it can stand on.
    if top_y <= feet + 0.05 || normal.y < gizmo_math::portable::cos(kcc.max_slope_angle) {
        return None;
    }
    // Room to stand: nothing over the ledge within the character's height.
    let head = Ray::new(Vec3::new(over.x, top_y + 0.05, over.z), Vec3::Y);
    let blocked = near_colliders.iter().any(|(_, ct, c)| {
        !c.is_trigger
            && Raycast::ray_shape(&head, &c.shape, ct).is_some_and(|(d, _)| d >= 0.0 && d < height)
    });
    if blocked {
        return None;
    }
    // Only when the ledge is what stops it: something solid between here and there, below the top.
    let chest = Ray::new(Vec3::new(at.x, (feet + top_y) * 0.5, at.z), ahead);
    let stopped = near_colliders.iter().any(|(_, ct, c)| {
        !c.is_trigger
            && Raycast::ray_shape(&chest, &c.shape, ct)
                .is_some_and(|(d, _)| d >= 0.0 && d < radius + 0.35)
    });
    stopped.then(|| Vec3::new(over.x, top_y + height * 0.5 + 0.02, over.z))
}

/// Buoyant underwater movement plus wall/terrain sliding (NO step-climb). `surface_y` is the
/// water surface's world Y. Called instead of the on-land `update_character` while submerged.
#[allow(clippy::too_many_arguments)]
#[tracing::instrument(skip_all, level = "trace", name = "swim_step")]
fn swim_step(
    kcc: &CharacterController,
    transform: &mut Transform,
    vel: &mut Velocity,
    near_colliders: &[&(BodyHandle, Transform, Collider)],
    height: f32,
    radius: f32,
    surface_y: f32,
    dt: f32,
) {
    // The water's own surface, and the line the centre floats at: the surface, or `swim_depth`
    // below it.
    let water_y = surface_y;
    let surface_y = surface_y - kcc.swim_depth.max(0.0);
    // 1) Kaldırma: yalnız yüzeyin ALTINDAYKEN yukarı net ivme → yüzeyde kapanır (suda yüzersin,
    //    havaya fırlamazsın). Drag ile terminal yükseliş hızına oturur.
    if transform.position.y < surface_y - 0.05 {
        vel.linear.y += kcc.buoyancy * dt;
    }
    // 2) Yüzme itişi: hızı istenen 3D hıza (target_velocity, Y dahil) yaklaştır — su tepkisel ama ağdalı.
    let approach = (kcc.swim_acceleration * dt).min(1.0);
    vel.linear += (kcc.target_velocity - vel.linear) * approach;
    // 3) Su sürüklenmesi: runaway'i önler.
    let drag = (1.0 - kcc.water_drag * dt).clamp(0.0, 1.0);
    vel.linear *= drag;

    // 4) Çarpışma kayması (3 iterasyon, step-climb YOK) — terenden/duvardan geçme.
    let mut current = transform.position;
    let mut delta = vel.linear * dt;
    for _ in 0..3 {
        let dist = delta.length();
        if dist < 1e-4 {
            break;
        }
        let dir = delta / dist;
        let mut min_t = 1.0;
        let mut closest_n = Vec3::ZERO;
        let mut hit = false;
        for (i, h) in [-height * 0.5 + radius, 0.0, height * 0.5 - radius]
            .into_iter()
            .enumerate()
        {
            let origin = current + Vec3::new(0.0, h, 0.0);
            let move_ray = Ray::new(origin, dir);
            for (_e, ct, c) in near_colliders {
                if let Some((d, n)) = Raycast::ray_shape(&move_ray, &c.shape, ct) {
                    if d >= 0.0 && blocks(c, ct, d, n, radius, vel.linear, i == 0, false) {
                        let actual_d = (d - radius).max(0.0);
                        if actual_d < dist * min_t {
                            min_t = actual_d / dist;
                            closest_n = n;
                            hit = true;
                        }
                    }
                }
            }
        }
        if hit {
            current += dir * (dist * min_t).max(0.0);
            let remaining = dist * (1.0 - min_t);
            let slide = dir - closest_n * dir.dot(closest_n);
            delta = slide * remaining;
            vel.linear = vel.linear - closest_n * vel.linear.dot(closest_n);
        } else {
            current += delta;
            break;
        }
    }

    // Out of the water onto a ledge the swimmer is pushing against (`swim_climb`).
    if let Some(up) = climb_out(kcc, current, near_colliders, height, radius, water_y) {
        transform.position = up;
        vel.linear.y = 0.0;
        return;
    }

    // 5) Yüzey tavanı: merkez su yüzeyini aşmasın (yüzeyde sekmeden yüzer). Suyu terk etmek için
    //    zone'un bittiği sığ yere doğru yüz (merkez zone dışına çıkınca çağıran None geçip kara
    //    moduna döndürür).
    if current.y > surface_y {
        tracing::trace!(
            overshoot = current.y - surface_y,
            "[KCC] swim: clamped to water surface (no breaching)"
        );
        current.y = surface_y;
        if vel.linear.y > 0.0 {
            vel.linear.y = 0.0;
        }
    }
    transform.position = current;
}

#[cfg(test)]
mod tests {
    use super::update_character;
    use gizmo_math::Vec3;
    use gizmo_physics_core::components::CharacterController;
    use gizmo_physics_core::{BodyHandle, BoxShape, Collider, ColliderShape, Transform};
    use gizmo_physics_rigid::components::Velocity;

    fn box_collider(hx: f32, hy: f32, hz: f32) -> Collider {
        Collider::from_shape(ColliderShape::Box(BoxShape {
            half_extents: Vec3::new(hx, hy, hz),
        }))
    }

    /// A grounded character that climbs a small step must not advance forward by
    /// more than its intended per-frame distance (`speed * dt`). The old code left
    /// `final_delta` at its full length after a step, so the next sweep iteration —
    /// now clearing the raised wall — re-applied the whole delta, lurching the
    /// character forward by up to ~2× its speed on every stair. Discriminating:
    /// reverting the step-branch `final_delta` reduction makes this fail.
    #[test]
    fn step_climb_does_not_overshoot_forward() {
        let entity = BodyHandle::from_id(0);

        // Thin character so the low horizontal sweep ray sits near the feet and can
        // actually hit a short step: box half-extents (0.1, 0.9, 0.1) → radius 0.1,
        // height 1.8. At rest its centre sits at y = height/2 = 0.9 above ground.
        let collider = box_collider(0.1, 0.9, 0.1);

        // Flat ground with its top surface at y = 0, and a 0.15-high step whose
        // vertical face is at x = 1.0 (climbable: 0.15 < step_height 0.3, and the
        // step top 0.15 > radius 0.1 so the lowest sweep ray hits its face).
        let ground = box_collider(50.0, 0.5, 50.0);
        let step = box_collider(25.0, 0.075, 50.0);
        let colliders = vec![
            (
                BodyHandle::from_id(1),
                Transform::new(Vec3::new(0.0, -0.5, 0.0)),
                ground,
            ),
            (
                BodyHandle::from_id(2),
                Transform::new(Vec3::new(26.0, 0.075, 0.0)),
                step,
            ),
        ];

        // Start just short of the step face so a single frame's move reaches it.
        let start = Vec3::new(0.88, 0.9, 0.0);
        let mut transform = Transform::new(start);
        let mut vel = Velocity::new(Vec3::ZERO);

        let speed = 2.0;
        let dt = 0.0125; // move_dist = 0.025, wall is 0.02 ahead → step is hit
        let mut kcc = CharacterController {
            target_velocity: Vec3::new(speed, 0.0, 0.0),
            is_grounded: true,
            ..Default::default()
        };

        update_character(
            entity,
            &mut kcc,
            &mut transform,
            &mut vel,
            &collider,
            &colliders,
            None,
            dt,
        );

        let advanced = transform.position.x - start.x;
        let intended = speed * dt;

        // The step must actually have been climbed (otherwise the test is vacuous).
        assert!(
            transform.position.y > start.y + 0.01,
            "character should have stepped up onto the ledge, y {} -> {}",
            start.y,
            transform.position.y
        );
        // And it must not have lurched past its intended per-frame distance.
        assert!(
            advanced <= intended * 1.2,
            "step-up overshoot: advanced {advanced} > intended {intended} (×1.2 tol)"
        );
        assert!(
            advanced > 0.0,
            "character should still move forward, got {advanced}"
        );
    }

    /// **`step_height` is the tallest ledge climbed, measured from the feet.** A capsule (radius
    /// 0.35, as `dunya`'s player) steps onto a 0.25 m ledge and is stopped by a 0.54 m one — a
    /// bridge's railing, which until 2026-11-16 it climbed onto and walked over: the probe was cast
    /// from `step_height` above the bottom sphere's centre, not the feet, and accepted twice that.
    #[test]
    fn step_height_is_measured_from_the_feet() {
        let walk = |ledge: f32| {
            let entity = BodyHandle::from_id(0);
            let collider = Collider::capsule(0.35, 0.55);
            let ground = box_collider(50.0, 0.5, 50.0);
            // Thick enough that the probe, cast a little ahead of the character, lands on its top.
            let block = box_collider(0.3, ledge * 0.5, 5.0);
            let colliders = vec![
                (
                    BodyHandle::from_id(1),
                    Transform::new(Vec3::new(0.0, -0.5, 0.0)),
                    ground,
                ),
                (
                    BodyHandle::from_id(2),
                    Transform::new(Vec3::new(1.5, ledge * 0.5, 0.0)),
                    block,
                ),
            ];
            let mut transform = Transform::new(Vec3::new(0.5, 0.9, 0.0));
            let mut vel = Velocity::new(Vec3::ZERO);
            let mut kcc = CharacterController {
                target_velocity: Vec3::new(3.0, 0.0, 0.0),
                is_grounded: true,
                ..Default::default()
            };
            for _ in 0..90 {
                update_character(
                    entity,
                    &mut kcc,
                    &mut transform,
                    &mut vel,
                    &collider,
                    &colliders,
                    None,
                    1.0 / 60.0,
                );
            }
            transform.position
        };
        let kerb = walk(0.25);
        assert!(
            kerb.x > 2.2,
            "a 0.25 m ledge (under step_height 0.3) is stepped over: centre at {kerb:?}"
        );
        let railing = walk(0.54);
        assert!(
            railing.x < 1.2 && railing.y < 1.0,
            "a 0.54 m railing stops the character: centre at {railing:?}"
        );
    }

    /// A character walking into a solid wall must be stopped at its surface, not let
    /// through. The old sweep rejected the blocking hit with an `actual_d >= 0.0`
    /// guard — but `actual_d = d - radius` is ≤ 0 exactly at contact (a hair negative
    /// under FP rounding), so the hit was dropped and the full delta applied every
    /// frame, walking the body clean through the wall. Discriminating: reverting to
    /// the `>= 0.0` guard lets `x` sail past the wall face.
    #[test]
    fn character_does_not_walk_through_a_wall() {
        let entity = BodyHandle::from_id(0);
        // radius 0.3, height 1.8, centre rests at y = 0.9.
        let collider = box_collider(0.3, 0.9, 0.3);
        let ground = box_collider(50.0, 0.5, 50.0);
        // A 4 m-tall wall whose near face is at x = 2.0 (too tall to step over).
        let wall = box_collider(0.5, 2.0, 10.0);
        let colliders = vec![
            (
                BodyHandle::from_id(1),
                Transform::new(Vec3::new(0.0, -0.5, 0.0)),
                ground,
            ),
            (
                BodyHandle::from_id(2),
                Transform::new(Vec3::new(2.5, 1.0, 0.0)),
                wall,
            ),
        ];

        let mut transform = Transform::new(Vec3::new(1.0, 0.9, 0.0));
        let mut vel = Velocity::new(Vec3::ZERO);
        let mut kcc = CharacterController {
            target_velocity: Vec3::new(3.0, 0.0, 0.0),
            is_grounded: true,
            ..Default::default()
        };
        let dt = 1.0 / 60.0;
        // Walk into the wall for two seconds — far more than enough to reach it.
        for _ in 0..120 {
            update_character(
                entity,
                &mut kcc,
                &mut transform,
                &mut vel,
                &collider,
                &colliders,
                None,
                dt,
            );
        }

        // The front surface (centre + radius) must not pass the wall face at x = 2.0,
        // i.e. centre stays ≲ 1.7. The old code let it run through to x > 5.
        assert!(
            transform.position.x <= 1.7 + 0.05,
            "character walked into/through the wall: centre x = {} (expected ≲ 1.7)",
            transform.position.x
        );
    }

    /// Reproduces the downslope-direction computation used when sliding down a
    /// too-steep slope (see `update_character_controller`).
    fn downslope_dir(ground_normal: Vec3) -> Vec3 {
        let down = Vec3::new(0.0, -1.0, 0.0);
        (down - ground_normal * down.dot(ground_normal)).normalize_or_zero()
    }

    #[test]
    fn slide_direction_points_downhill_not_sideways() {
        // 60-degree slope: normal tilted in +x. normalize([0.5, 0.866, 0]).
        let ground_normal = Vec3::new(0.5, 0.866, 0.0).normalize();
        let slide_dir = downslope_dir(ground_normal);

        // Correct downslope has a NEGATIVE y component (points downward along the
        // slope) and no z drift for an x-tilted normal.
        assert!(
            slide_dir.y < -0.1,
            "slide direction must descend, got y={}",
            slide_dir.y
        );
        assert!(
            slide_dir.z.abs() < 1e-5,
            "no lateral z drift, got z={}",
            slide_dir.z
        );
        assert!(
            slide_dir.x > 0.0,
            "should slide toward +x (downhill), got x={}",
            slide_dir.x
        );

        // The slide direction must lie in the slope plane (perpendicular to normal).
        assert!(
            slide_dir.dot(ground_normal).abs() < 1e-5,
            "slide dir must be tangent to the slope, dot={}",
            slide_dir.dot(ground_normal)
        );

        // Regression guard against the old bug, which used the horizontal
        // projection of the normal: normalize([0.5, 0, 0]) = [1, 0, 0].
        let old_buggy = Vec3::new(ground_normal.x, 0.0, ground_normal.z).normalize_or_zero();
        assert!(
            (slide_dir - old_buggy).length() > 0.1,
            "fixed slide dir must differ from the old horizontal-normal projection"
        );
    }

    // ── SU / YÜZME (W1 + W2) ────────────────────────────────

    /// W1: PhysicsWorld::water_at returns surface/depth/density inside a fluid zone, and None
    /// outside one.
    #[test]
    fn water_at_reports_surface_depth_and_density() {
        use gizmo_physics_rigid::world::{FluidZone, PhysicsWorld, ZoneShape};
        let mut pw = PhysicsWorld::new();
        pw.fluid_zones.push(FluidZone {
            shape: ZoneShape::Box {
                min: Vec3::new(-50.0, -20.0, -50.0),
                max: Vec3::new(50.0, 0.0, 50.0), // yüzey y=0
            },
            density: 1025.0, // deniz suyu
            ..Default::default()
        });
        // İçeride (y=-5): batık, yüzey 0, derinlik 5.
        let s = pw
            .water_at(Vec3::new(0.0, -5.0, 0.0))
            .expect("zone içinde → Some");
        assert_eq!(s.surface_y, 0.0);
        assert!((s.depth - 5.0).abs() < 1e-4);
        assert_eq!(s.density, 1025.0);
        // Fog Default'tan gelir (deniz mavisi-yeşili: mavi > kırmızı, yoğunluk > 0).
        assert!(s.fog_density > 0.0);
        assert!(s.fog_color[2] > s.fog_color[0]);
        // Yüzey üstünde (y=5) → zone dışı → None.
        assert!(pw.water_at(Vec3::new(0.0, 5.0, 0.0)).is_none());
        // Yanlarda (x=100) → None.
        assert!(!pw.is_submerged(Vec3::new(100.0, -1.0, 0.0)));
        assert!(pw.is_submerged(Vec3::new(0.0, -1.0, 0.0)));
    }

    /// A: every FluidZone defines its own underwater fog; where zones overlap the one with the
    /// highest surface wins and ITS fog is returned (the camera gets the look of whichever body
    /// of water it is in).
    #[test]
    fn water_at_returns_per_zone_fog() {
        use gizmo_physics_rigid::world::{FluidZone, PhysicsWorld, ZoneShape};
        let mut pw = PhysicsWorld::new();
        // Derin karanlık zone (yüzey y=-10) + üstte sığ turkuaz zone (yüzey y=0).
        pw.fluid_zones.push(FluidZone {
            shape: ZoneShape::Box {
                min: Vec3::new(-9.0, -50.0, -9.0),
                max: Vec3::new(9.0, -10.0, 9.0),
            },
            fog_color: [0.0, 0.02, 0.05],
            fog_density: 0.3,
            ..Default::default()
        });
        pw.fluid_zones.push(FluidZone {
            shape: ZoneShape::Box {
                min: Vec3::new(-9.0, -50.0, -9.0),
                max: Vec3::new(9.0, 0.0, 9.0),
            },
            fog_color: [0.1, 0.4, 0.5],
            fog_density: 0.05,
            ..Default::default()
        });
        // Her iki zone da y=-20'yi içeriyor; en üst yüzeyli (y=0, turkuaz) kazanır.
        let s = pw.water_at(Vec3::new(0.0, -20.0, 0.0)).expect("Some");
        assert_eq!(s.surface_y, 0.0);
        assert!(
            (s.fog_density - 0.05).abs() < 1e-6,
            "üst zone'un fog'u dönmeli, {}",
            s.fog_density
        );
        assert!((s.fog_color[1] - 0.4).abs() < 1e-6);
    }

    /// W2: a submerged character with no input RISES towards the surface under buoyancy and
    /// does not shoot past it.
    #[test]
    fn submerged_character_rises_toward_surface() {
        let entity = BodyHandle::from_id(0);
        let collider = box_collider(0.3, 0.9, 0.3);
        let colliders: Vec<(BodyHandle, Transform, Collider)> = vec![]; // açık su
        let surface_y = 0.0;
        let start_y = -5.0;
        let mut transform = Transform::new(Vec3::new(0.0, start_y, 0.0));
        let mut vel = Velocity::new(Vec3::ZERO);
        let mut kcc = CharacterController::default(); // target_velocity = 0
        let dt = 1.0 / 60.0;
        for _ in 0..120 {
            update_character(
                entity,
                &mut kcc,
                &mut transform,
                &mut vel,
                &collider,
                &colliders,
                Some(surface_y),
                dt,
            );
        }
        assert!(kcc.is_submerged, "batık bayrağı set olmalı");
        assert!(
            transform.position.y > start_y + 0.15,
            "kaldırma karakteri yüzeye doğru yükseltmeli, {start_y} → {}",
            transform.position.y
        );
        assert!(
            transform.position.y <= surface_y + 1e-3,
            "yüzey tavanı: merkez su yüzeyini aşmamalı, y={}",
            transform.position.y
        );
    }

    /// A character floats with its centre `swim_depth` below the surface: it rises to that line
    /// and stays, and swimming upward does not take it past; at 0 the centre rides the surface,
    /// as it always did.
    #[test]
    fn a_swimmer_floats_at_its_swim_depth() {
        let float = |swim_depth: f32, upward: f32| {
            let colliders: Vec<(BodyHandle, Transform, Collider)> = vec![];
            // From 2 m down: with no input a swimmer rises at about 0.2 m/s.
            let mut transform = Transform::new(Vec3::new(0.0, -2.0, 0.0));
            let mut vel = Velocity::new(Vec3::ZERO);
            let mut kcc = CharacterController {
                swim_depth,
                target_velocity: Vec3::Y * upward,
                ..Default::default()
            };
            for _ in 0..900 {
                update_character(
                    BodyHandle::from_id(0),
                    &mut kcc,
                    &mut transform,
                    &mut vel,
                    &box_collider(0.3, 0.9, 0.3),
                    &colliders,
                    Some(0.0),
                    1.0 / 60.0,
                );
            }
            transform.position.y
        };
        let deep = float(0.55, 0.0);
        assert!(
            (deep + 0.55).abs() < 0.1,
            "floats at {deep}, 0.55 m under was asked"
        );
        let pushed = float(0.55, 3.0);
        assert!(
            pushed <= -0.55 + 1e-3,
            "swam above its float line: {pushed}"
        );
        let old = float(0.0, 0.0);
        assert!(
            old.abs() < 0.1,
            "with no depth the centre rides the surface: {old}"
        );
    }

    /// W2: a submerged character swims in 3D along target_velocity (forward + up/down).
    #[test]
    fn submerged_character_swims_in_3d_target_direction() {
        let entity = BodyHandle::from_id(0);
        let collider = box_collider(0.3, 0.9, 0.3);
        let colliders: Vec<(BodyHandle, Transform, Collider)> = vec![];
        let surface_y = 0.0;
        let start = Vec3::new(0.0, -10.0, 0.0);
        let mut transform = Transform::new(start);
        let mut vel = Velocity::new(Vec3::ZERO);
        let mut kcc = CharacterController {
            target_velocity: Vec3::new(3.0, 2.0, 0.0), // +X ileri, +Y yukarı yüz
            ..Default::default()
        };
        let dt = 1.0 / 60.0;
        for _ in 0..60 {
            update_character(
                entity,
                &mut kcc,
                &mut transform,
                &mut vel,
                &collider,
                &colliders,
                Some(surface_y),
                dt,
            );
        }
        assert!(
            transform.position.x > start.x + 0.5,
            "yatay yüzme +X ilerlemeli, Δx={}",
            transform.position.x - start.x
        );
        assert!(
            transform.position.y > start.y + 0.3,
            "yukarı yüzme +Y yükseltmeli, Δy={}",
            transform.position.y - start.y
        );
        assert!(transform.position.is_finite());
    }

    /// W2: swimming must not pass THROUGH terrain (wall sliding works without step-climb too).
    #[test]
    fn submerged_character_does_not_swim_through_wall() {
        let entity = BodyHandle::from_id(0);
        let collider = box_collider(0.3, 0.9, 0.3);
        // Duvar: yakın yüzü x=2.0.
        let wall = box_collider(0.5, 5.0, 10.0);
        let colliders = vec![(
            BodyHandle::from_id(1),
            Transform::new(Vec3::new(2.5, 0.0, 0.0)),
            wall,
        )];
        let surface_y = 5.0; // derin su
        let mut transform = Transform::new(Vec3::new(1.0, 0.0, 0.0));
        let mut vel = Velocity::new(Vec3::ZERO);
        let mut kcc = CharacterController {
            target_velocity: Vec3::new(4.0, 0.0, 0.0), // duvara doğru yüz
            ..Default::default()
        };
        let dt = 1.0 / 60.0;
        for _ in 0..120 {
            update_character(
                entity,
                &mut kcc,
                &mut transform,
                &mut vel,
                &collider,
                &colliders,
                Some(surface_y),
                dt,
            );
        }
        assert!(
            transform.position.x <= 1.7 + 0.05,
            "yüzücü duvardan geçmemeli: merkez x={} (≲1.7 beklenir)",
            transform.position.x
        );
    }

    /// **A swimmer with only its head out comes ashore up steps.** Its feet float deeper than the
    /// old wading depth, so on a stepped bottom they met a riser while the step above was still
    /// "too deep to wade": it swam against the stairs for ever (Fenerci's cistern, 2026-12-20).
    /// The wading depth follows the depth the feet float at.
    #[test]
    fn a_deep_floating_swimmer_comes_ashore_up_steps() {
        // Steps 0.25 m high and 0.5 m deep from 3 m under the surface (y = 0) to 0.5 m above it.
        let colliders: Vec<(BodyHandle, Transform, Collider)> = (0..15)
            .map(|i| {
                let top = -3.0 + 0.25 * i as f32;
                let height = top + 4.0;
                (
                    BodyHandle::from_id(1 + i),
                    Transform::new(Vec3::new(0.25 + 0.5 * i as f32, top - height * 0.5, 0.0)),
                    box_collider(0.25, height * 0.5, 3.0),
                )
            })
            .chain(std::iter::once((
                // The landing at the top.
                BodyHandle::from_id(99),
                Transform::new(Vec3::new(11.5, -1.5, 0.0)),
                box_collider(4.0, 2.0, 3.0),
            )))
            .collect();
        for swim_depth in [0.0, 0.55] {
            let mut transform = Transform::new(Vec3::new(-3.0, -1.0, 0.0));
            let mut vel = Velocity::new(Vec3::ZERO);
            let mut kcc = CharacterController {
                target_velocity: Vec3::new(2.5, 0.0, 0.0),
                swim_depth,
                ..Default::default()
            };
            for _ in 0..(60 * 12) {
                let water = (transform.position.y < 0.0).then_some(0.0);
                if transform.position.x > 9.0 {
                    kcc.target_velocity = Vec3::ZERO;
                }
                update_character(
                    BodyHandle::from_id(0),
                    &mut kcc,
                    &mut transform,
                    &mut vel,
                    &box_collider(0.3, 0.9, 0.3),
                    &colliders,
                    water,
                    1.0 / 60.0,
                );
            }
            assert!(
                transform.position.x > 8.0 && !kcc.is_submerged,
                "swim_depth {swim_depth}: still in the water at {:?}",
                transform.position
            );
        }
    }

    /// **A swimmer climbs out onto a bank it is pushing against** (`swim_climb`): a pool with a rim
    /// half a metre above the water is left by swimming at the rim, not only where there are
    /// stairs; a wall higher than the reach is still a wall, and with the setting off nothing
    /// changes.
    #[test]
    fn a_swimmer_climbs_out_onto_a_bank_within_its_reach() {
        let me = box_collider(0.3, 0.9, 0.3);
        let (height, _) = super::character_dims(&me);
        // Water to y = 0; a bank on +X whose top is `rim` above it.
        let swim_at_bank = |rim: f32, swim_climb: f32| {
            let colliders = vec![(
                BodyHandle::from_id(1),
                Transform::new(Vec3::new(8.0, rim - 5.0, 0.0)),
                box_collider(5.0, 5.0, 5.0),
            )];
            let mut transform = Transform::new(Vec3::new(0.0, -1.0, 0.0));
            let mut vel = Velocity::new(Vec3::ZERO);
            let mut kcc = CharacterController {
                target_velocity: Vec3::new(2.5, 0.0, 0.0),
                swim_depth: 0.55,
                swim_climb,
                ..Default::default()
            };
            for _ in 0..600 {
                let water = (transform.position.y < 0.0).then_some(0.0);
                if transform.position.x > 5.0 {
                    kcc.target_velocity = Vec3::ZERO;
                }
                update_character(
                    BodyHandle::from_id(0),
                    &mut kcc,
                    &mut transform,
                    &mut vel,
                    &me,
                    &colliders,
                    water,
                    1.0 / 60.0,
                );
            }
            (transform.position, kcc.is_submerged)
        };
        let (out, swimming) = swim_at_bank(0.5, 0.6);
        assert!(
            out.x > 3.0 && !swimming && (out.y - (0.5 + height * 0.5)).abs() < 0.1,
            "still in the water at {out:?}"
        );
        let (walled, swimming) = swim_at_bank(1.5, 0.6);
        assert!(
            walled.x < 3.0 && swimming,
            "climbed a 1.5 m wall: {walled:?}"
        );
        let (off, swimming) = swim_at_bank(0.5, 0.0);
        assert!(
            off.x < 3.0 && swimming,
            "climbed with the setting off: {off:?}"
        );

        // Diving beside a shelf under the water: down it goes, not up onto the shelf.
        let colliders = vec![(
            BodyHandle::from_id(1),
            Transform::new(Vec3::new(6.0, -6.5, 0.0)),
            box_collider(5.0, 5.0, 5.0),
        )];
        let mut transform = Transform::new(Vec3::new(0.3, -1.0, 0.0));
        let mut vel = Velocity::new(Vec3::ZERO);
        let mut kcc = CharacterController {
            target_velocity: Vec3::new(1.0, -2.0, 0.0),
            swim_depth: 0.55,
            swim_climb: 0.6,
            ..Default::default()
        };
        for _ in 0..180 {
            update_character(
                BodyHandle::from_id(0),
                &mut kcc,
                &mut transform,
                &mut vel,
                &me,
                &colliders,
                Some(0.0),
                1.0 / 60.0,
            );
        }
        assert!(
            transform.position.y < -3.0,
            "a diving swimmer was put on the shelf beside it: {:?}",
            transform.position
        );
    }

    /// **A swimmer that floats deep stands on a shelf its feet reach.** The wading depth follows
    /// the depth the feet float at: over a shelf a little shallower than that, the swimmer wades
    /// (and stands on it) instead of swimming with its feet sunk into it.
    #[test]
    fn a_deep_floating_swimmer_stands_on_a_shelf_its_feet_reach() {
        let me = box_collider(0.3, 0.9, 0.3);
        let (height, _) = super::character_dims(&me);
        let swim_depth = 0.55;
        // 8 cm shallower than where the feet float.
        let shelf_top = -(height * 0.5 + swim_depth) + 0.08;
        let colliders = vec![(
            BodyHandle::from_id(1),
            Transform::new(Vec3::new(0.0, shelf_top - 1.0, 0.0)),
            box_collider(10.0, 1.0, 10.0),
        )];
        let mut transform = Transform::new(Vec3::new(0.0, shelf_top + height * 0.5 + 0.2, 0.0));
        let mut vel = Velocity::new(Vec3::ZERO);
        let mut kcc = CharacterController {
            swim_depth,
            ..Default::default()
        };
        for _ in 0..600 {
            let water = (transform.position.y < 0.0).then_some(0.0);
            update_character(
                BodyHandle::from_id(0),
                &mut kcc,
                &mut transform,
                &mut vel,
                &me,
                &colliders,
                water,
                1.0 / 60.0,
            );
        }
        let feet = transform.position.y - height * 0.5;
        assert!(
            feet >= shelf_top - 0.02 && !kcc.is_submerged && kcc.is_grounded,
            "feet at {feet}, the shelf's top at {shelf_top}; swimming {}",
            kcc.is_submerged
        );
    }

    /// **A swimmer walks out of the lake.** A shore whose bottom climbs gently out of the water:
    /// swimming toward it, the character used to stay in swim mode — its centre in the water,
    /// held at the surface — and pushed against the slope for ever (`dunya`'s player was stuck in
    /// a lake). Where the water over the ground drops under chest height it wades, and walks out.
    #[test]
    fn a_swimmer_walks_out_of_the_water_up_a_shore() {
        // Floating at the surface, and with only the head out (`swim_depth`).
        for swim_depth in [0.0, 0.55] {
            walks_out_up_a_shore(swim_depth);
        }
    }

    fn walks_out_up_a_shore(swim_depth: f32) {
        let entity = BodyHandle::from_id(0);
        let collider = box_collider(0.3, 0.9, 0.3);
        // The lake bed, rising 1 in 5 toward +X: its top crosses the surface (y = 0) near x = 2.5.
        let tilt = (4.0f32 / 20.0).atan();
        let shore = Transform::new(Vec3::new(0.0, -1.0, 0.0))
            .with_rotation(gizmo_math::Quat::from_rotation_z(tilt));
        let colliders = vec![(BodyHandle::from_id(1), shore, box_collider(12.0, 0.5, 5.0))];
        let surface_y = 0.0;
        let mut transform = Transform::new(Vec3::new(-6.0, -0.5, 0.0));
        let mut vel = Velocity::new(Vec3::ZERO);
        let mut kcc = CharacterController {
            target_velocity: Vec3::new(3.0, 0.0, 0.0),
            swim_depth,
            ..Default::default()
        };
        let dt = 1.0 / 60.0;
        let mut swam = false;
        for _ in 0..(60 * 10) {
            // What `character_controller_system` passes: the surface while the centre is in the water.
            let water = (transform.position.y < surface_y).then_some(surface_y);
            // Stop on the beach (the slope ends at x ≈ 11.8).
            if transform.position.x > 7.0 {
                kcc.target_velocity = Vec3::ZERO;
            }
            update_character(
                entity,
                &mut kcc,
                &mut transform,
                &mut vel,
                &collider,
                &colliders,
                water,
                dt,
            );
            swam |= kcc.is_submerged;
        }
        assert!(swam, "it started out swimming in deep water");
        assert!(
            transform.position.x > 6.0 && transform.position.y > surface_y,
            "still in the lake at {:?}",
            transform.position
        );
        assert!(!kcc.is_submerged);
    }

    /// A 2D side-on scene: ground with its top at y = 0, and a thin platform (top at y = 2.6,
    /// bottom at 2.4) over the character's head, `one_way` or solid.
    fn platform_scene(one_way: bool) -> Vec<(BodyHandle, Transform, Collider)> {
        let platform = box_collider(2.0, 0.1, 0.5);
        let platform = if one_way {
            platform.one_way(Vec3::Y)
        } else {
            platform
        };
        vec![
            (
                BodyHandle::from_id(1),
                Transform::new(Vec3::new(0.0, -0.5, 0.0)),
                box_collider(50.0, 0.5, 0.5),
            ),
            (
                BodyHandle::from_id(2),
                Transform::new(Vec3::new(0.0, 2.5, 0.0)),
                platform,
            ),
        ]
    }

    /// Steps a 1.8 m-tall, 0.3 m-radius character (`centre_y` = 0.9 stands on the ground,
    /// 3.5 on the platform) for `seconds`, calling `each` before every step.
    fn run_character(
        colliders: &[(BodyHandle, Transform, Collider)],
        centre_y: f32,
        jump_speed: f32,
        seconds: f32,
        mut each: impl FnMut(usize, &mut CharacterController),
    ) -> (Transform, CharacterController) {
        let collider = box_collider(0.3, 0.9, 0.3);
        let mut transform = Transform::new(Vec3::new(0.0, centre_y, 0.0));
        let mut vel = Velocity::new(Vec3::ZERO);
        let mut kcc = CharacterController {
            jump_speed,
            ..Default::default()
        };
        let dt = 1.0 / 60.0;
        for frame in 0..(seconds / dt) as usize {
            each(frame, &mut kcc);
            update_character(
                BodyHandle::from_id(0),
                &mut kcc,
                &mut transform,
                &mut vel,
                &collider,
                colliders,
                None,
                dt,
            );
        }
        (transform, kcc)
    }

    /// A character 1.8 m tall and 0.3 m in radius over `scene`, which `each` may move and steer it
    /// through; its position after every step.
    fn walk(
        mut scene: Vec<(BodyHandle, Transform, Collider)>,
        start: Vec3,
        steps: usize,
        mut each: impl FnMut(
            usize,
            &mut CharacterController,
            &mut Vec<(BodyHandle, Transform, Collider)>,
        ),
    ) -> (Vec<Vec3>, CharacterController, Velocity) {
        let collider = Collider::capsule(0.3, 0.6);
        let mut transform = Transform::new(start);
        let mut vel = Velocity::new(Vec3::ZERO);
        let mut kcc = CharacterController::default();
        let mut path = Vec::new();
        for i in 0..steps {
            each(i, &mut kcc, &mut scene);
            update_character(
                BodyHandle::from_id(0),
                &mut kcc,
                &mut transform,
                &mut vel,
                &collider,
                &scene,
                None,
                1.0 / 60.0,
            );
            path.push(transform.position);
        }
        (path, kcc, vel)
    }

    /// A block whose top is at `top`, from `x0` to `x1`.
    fn block(id: u32, x0: f32, x1: f32, top: f32) -> (BodyHandle, Transform, Collider) {
        (
            BodyHandle::from_id(id),
            Transform::new(Vec3::new((x0 + x1) * 0.5, top - 3.0, 0.0)),
            box_collider((x1 - x0) * 0.5, 3.0, 5.0),
        )
    }

    /// **A character that drops off a ledge falls beside it, not inside it.** Its middle two
    /// centimetres past the edge, it fell straight down with 0.28 m of its flank in the wall and
    /// stood so at the bottom.
    #[test]
    fn a_fall_off_a_ledge_clears_the_wall_under_it() {
        let scene = vec![block(1, -10.0, 0.0, 0.0), block(2, 0.0, 10.0, -4.0)];
        let (path, kcc, _) = walk(scene, Vec3::new(0.02, 0.9, 0.0), 120, |_, _, _| {});
        let end = path[path.len() - 1];
        assert!(kcc.is_grounded && (end.y - -3.1).abs() < 0.02, "{end:?}");
        assert!(end.x > 0.29 && end.x < 0.32, "{end:?}");
        // Out by the time the round bottom is past the edge, and never thrown.
        for (a, b) in path.iter().zip(&path[1..]) {
            assert!((b.x - a.x).abs() <= 3.0 / 60.0 + 1e-4, "{a:?} to {b:?}");
            assert!(b.y > 0.0 || b.x > 0.24, "{b:?}");
        }
    }

    /// The same standing on something that sinks beside a wall (Kazma's boulder in a pit).
    #[test]
    fn ground_that_sinks_beside_a_wall_does_not_take_the_character_into_it() {
        let scene = vec![block(1, -10.0, 0.0, 0.0), block(2, 0.0, 10.0, 0.0)];
        let (path, kcc, _) = walk(scene, Vec3::new(0.1, 0.9, 0.0), 120, |_, _, scene| {
            scene[1].1.position.y -= 1.0 / 60.0;
        });
        let end = path[path.len() - 1];
        assert!(kcc.is_grounded, "it rode the ground down");
        assert_eq!(kcc.standing_on, Some(BodyHandle::from_id(2)));
        assert!(end.y < -1.0 && end.x > 0.29 && end.x < 0.32, "{end:?}");
    }

    /// Going down stairs is not slowed or shoved by the steps' own edges, and a player falling
    /// past a ledge who steers back at it is not pushed away from it.
    #[test]
    fn stairs_and_a_ledge_steered_at_push_nothing() {
        let stairs = (0..20)
            .map(|i| {
                let x = i as f32 * 0.4;
                block(1 + i, x - 0.4, x, -0.2 * i as f32)
            })
            .collect();
        let (path, ..) = walk(stairs, Vec3::new(-0.2, 0.9, 0.0), 120, |_, kcc, _| {
            kcc.target_velocity = Vec3::new(2.0, 0.0, 0.0);
        });
        let end = path[path.len() - 1];
        assert!((end.x - 3.8).abs() < 0.05, "{end:?}");

        let scene = vec![block(1, -10.0, 0.0, 0.0), block(2, 0.0, 10.0, -4.0)];
        let (path, ..) = walk(scene, Vec3::new(0.25, 0.85, 0.0), 12, |_, kcc, _| {
            kcc.target_velocity = Vec3::new(-0.5, 0.0, 0.0);
        });
        assert!(path.iter().all(|p| p.x <= 0.25 + 1e-4), "{path:?}");
    }

    /// On ice a walk gathers and goes on; without `grip` it starts and stops at once, as it always
    /// did, whatever leans on it.
    #[test]
    fn grip_limits_how_fast_a_walk_changes() {
        let ice = || vec![block(1, -50.0, 50.0, 0.0)];
        let start = Vec3::new(0.0, 0.9, 0.0);
        let steer = |grip: Option<f32>| {
            move |i: usize, kcc: &mut CharacterController, _: &mut Vec<_>| {
                kcc.grip = grip;
                let speed = if i < 60 { 4.0 } else { 0.0 };
                kcc.target_velocity = Vec3::new(speed, 0.0, 0.0);
            }
        };
        let (path, _, vel) = walk(ice(), start, 90, steer(Some(2.0)));
        // Two metres a second after a second, one of them left half a second later.
        assert!((path[59].x - 1.0).abs() < 0.05, "{}", path[59].x);
        assert!((vel.linear.x - 1.0).abs() < 0.05, "{:?}", vel.linear);
        let (path, _, vel) = walk(ice(), start, 90, steer(None));
        assert!((path[59].x - 4.0).abs() < 0.01 && vel.linear.x == 0.0);
        assert!((path[89].x - path[59].x).abs() < 1e-4);
    }

    /// A deck that heels holds the character while the grip is the greater, and past that it slides
    /// with the difference; walking uphill it still gains if its grip allows it.
    #[test]
    fn a_leaning_deck_slides_what_it_cannot_hold() {
        let slid = |grip: Option<f32>, walking: f32| {
            let deck = vec![block(1, -50.0, 50.0, 0.0)];
            let (path, ..) = walk(deck, Vec3::new(0.0, 0.9, 0.0), 60, |_, kcc, _| {
                kcc.grip = grip;
                kcc.lean = Vec3::new(1.5, 0.0, 0.0);
                kcc.target_velocity = Vec3::new(walking, 0.0, 0.0);
            });
            path[59].x
        };
        assert!(slid(Some(2.0), 0.0).abs() < 1e-4);
        assert!((slid(Some(0.5), 0.0) - 0.5).abs() < 0.03);
        assert!(slid(None, 0.0).abs() < 1e-4);
        assert!(slid(Some(2.0), -2.0) < -0.2);
    }

    /// The ground alone: `platform_scene` without its platform.
    fn open_ground() -> Vec<(BodyHandle, Transform, Collider)> {
        vec![(
            BodyHandle::from_id(1),
            Transform::new(Vec3::new(0.0, -0.5, 0.0)),
            box_collider(50.0, 0.5, 0.5),
        )]
    }

    /// **A climbing character goes up and down at the speed asked for and hangs where it is.**
    /// On land `target_velocity.y` did nothing, so a ladder was the game rewriting the character
    /// around the step — gravity zeroed, the vertical velocity written by hand (Kazma).
    /// Discriminating: without `climbing` read by the land step the character never leaves the
    /// ground (centre y stays 0.9).
    #[test]
    fn a_climbing_character_moves_at_the_speed_asked_and_hangs() {
        // Up at 2 m/s for a second, sideways at 1 m/s all the while; then a second holding still.
        let (t, kcc) = run_character(&open_ground(), 0.9, 5.0, 2.0, |frame, kcc| {
            kcc.climbing = true;
            kcc.target_velocity = if frame < 60 {
                Vec3::new(1.0, 2.0, 0.0)
            } else {
                Vec3::ZERO
            };
        });
        assert!(
            (t.position.y - 2.9).abs() < 0.05,
            "a second up at 2 m/s from 0.9, then hanging: centre y = {} (2.9)",
            t.position.y
        );
        // The climb is not part of the walk: a metre sideways, not √5.
        assert!(
            (t.position.x - 1.0).abs() < 0.05,
            "a second sideways at 1 m/s: x = {} (1.0)",
            t.position.x
        );
        assert!(!kcc.is_grounded, "hanging two metres up is not standing");

        // Down again: it stands on the ground it reaches, and stops there.
        let (t, kcc) = run_character(&open_ground(), 0.9, 5.0, 3.0, |frame, kcc| {
            kcc.climbing = true;
            kcc.target_velocity = Vec3::new(0.0, if frame < 60 { 2.0 } else { -2.0 }, 0.0);
        });
        assert!(kcc.is_grounded, "climbed down to y = {}", t.position.y);
        assert!(
            (t.position.y - 0.9).abs() < 0.02,
            "back on the ground: centre y = {} (0.9)",
            t.position.y
        );

        // Letting go is falling.
        let (t, kcc) = run_character(&open_ground(), 0.9, 5.0, 3.0, |frame, kcc| {
            kcc.climbing = frame < 60;
            kcc.target_velocity = Vec3::new(0.0, if frame < 60 { 2.0 } else { 0.0 }, 0.0);
        });
        assert!(kcc.is_grounded && (t.position.y - 0.9).abs() < 0.02);
    }

    /// **A climber can jump off, however long it has hung there.** The jump needs coyote grace,
    /// which runs out a tenth of a second after the feet leave the ground: a ladder done by hand
    /// had to refill the timer itself. Discriminating: without the grace kept by the climb, the
    /// jump asked for after a second on the ladder never fires and the character just drops.
    #[test]
    fn a_climber_jumps_off() {
        let mut top = f32::MIN;
        let mut fired_at = None;
        let colliders = open_ground();
        let collider = box_collider(0.3, 0.9, 0.3);
        let mut transform = Transform::new(Vec3::new(0.0, 0.9, 0.0));
        let mut vel = Velocity::new(Vec3::ZERO);
        let mut kcc = CharacterController {
            jump_speed: 6.0,
            ..Default::default()
        };
        let dt = 1.0 / 60.0;
        for frame in 0..240 {
            // Up for half a second (1 m), hang for a second, then let go and jump.
            kcc.climbing = frame < 90;
            kcc.target_velocity = Vec3::new(0.0, if frame < 30 { 2.0 } else { 0.0 }, 0.0);
            if frame == 90 {
                kcc.jump_buffer_timer = 0.1;
            }
            update_character(
                BodyHandle::from_id(0),
                &mut kcc,
                &mut transform,
                &mut vel,
                &collider,
                &colliders,
                None,
                dt,
            );
            if frame >= 90 && fired_at.is_none() && vel.linear.y > 5.0 {
                fired_at = Some(frame);
            }
            top = top.max(transform.position.y);
        }
        assert_eq!(fired_at, Some(90), "the jump off the ladder did not fire");
        // From 1.9 (a metre up the ladder), 6 m/s rises 6² / (2 · 9.81) = 1.83 m.
        assert!(
            (top - 3.73).abs() < 0.1,
            "the jump's top: centre y = {top} (3.73)"
        );
    }

    /// **A character walks over the seam between two flush floors at the speed it walks.** A
    /// level in several colliders side by side — a tile map in chunks — has a seam wherever two
    /// meet, and a character whose step lands its centre on one (it does, walking 1/12 m a step
    /// from a whole-number start) asked the ground under it for its slope: the ray down onto the
    /// rim of a box came back with the diagonal of the top and the end face, 45°, and the walk
    /// was turned down it — 3.54 m/s of 5 for that step (Kazma's chunked ground).
    /// Discriminating: with the box normal read off the hit point the slowest step is 3.54.
    #[test]
    fn a_character_keeps_its_speed_over_the_seam_between_two_floors() {
        let floors: Vec<(BodyHandle, Transform, Collider)> = [8.0, 24.0]
            .into_iter()
            .enumerate()
            .map(|(i, x)| {
                (
                    BodyHandle::from_id(i as u32 + 1),
                    Transform::new(Vec3::new(x, -0.5, 0.0)),
                    box_collider(8.0, 0.5, 0.5),
                )
            })
            .collect();
        let collider = Collider::capsule(0.3, 0.15);
        let mut transform = Transform::new(Vec3::new(1.5, 0.45, 0.0));
        let mut vel = Velocity::new(Vec3::ZERO);
        let mut kcc = CharacterController::default();
        let dt = 1.0 / 60.0;
        let (mut slowest, mut lowest, mut airborne) = (f32::MAX, f32::MAX, 0);
        for frame in 0..300 {
            kcc.target_velocity = Vec3::new(5.0, 0.0, 0.0);
            let before = transform.position.x;
            update_character(
                BodyHandle::from_id(0),
                &mut kcc,
                &mut transform,
                &mut vel,
                &collider,
                &floors,
                None,
                dt,
            );
            if frame > 5 {
                slowest = slowest.min((transform.position.x - before) / dt);
                lowest = lowest.min(transform.position.y);
                airborne += usize::from(!kcc.is_grounded);
            }
        }
        // It crossed the seam at x = 16 (and its centre stood on it: 1.5 + 174/12).
        assert!(transform.position.x > 25.0, "x = {}", transform.position.x);
        assert!(slowest > 4.99, "the slowest step was {slowest:.2} m/s of 5");
        assert!(
            lowest > 0.44 && airborne == 0,
            "y down to {lowest}, {airborne} steps in the air"
        );
    }

    /// Jump on frame 10 (the character has settled by then).
    fn jump_at_10(frame: usize, kcc: &mut CharacterController) {
        if frame == 10 {
            kcc.jump_buffer_timer = 0.1;
        }
    }

    /// The point of a one-way platform: jumped into from below, the character passes through
    /// it and lands on top. The control — the same jump under a solid platform — bonks its head
    /// and falls back to the ground, so the run is not passing because the jump missed.
    /// Discriminating: treating one-way colliders as solid gives the control's result.
    #[test]
    fn a_character_jumps_up_through_a_one_way_platform_and_lands_on_it() {
        // 8 m/s rises 3.26 m: the feet clear the top (2.6) with room to spare.
        let (t, kcc) = run_character(&platform_scene(true), 0.9, 8.0, 3.0, jump_at_10);
        assert!(
            kcc.is_grounded,
            "should end standing, at y = {}",
            t.position.y
        );
        assert!(
            (t.position.y - 3.5).abs() < 0.02,
            "feet on the platform top: centre y = {} (3.5)",
            t.position.y
        );
        assert_eq!(
            t.position.z, 0.0,
            "a side-on character must stay in its plane"
        );

        let (t, _) = run_character(&platform_scene(false), 0.9, 8.0, 3.0, jump_at_10);
        assert!(
            (t.position.y - 0.9).abs() < 0.02,
            "a solid platform must stop it: centre y = {} (0.9)",
            t.position.y
        );
    }

    /// A jump that gets the feet only part of the way into the platform must fall back, not be
    /// popped up onto it. The character's ground ray starts at its foot-sphere centre, `radius`
    /// above the feet, so without the "feet on or above the top" condition that ray finds the
    /// top surface at the apex and the ground snap lifts the body by up to `radius`.
    /// Discriminating: dropping that condition lands it at 3.5.
    #[test]
    fn a_jump_that_leaves_the_feet_inside_a_one_way_platform_falls_back() {
        // 6.95 m/s rises ~2.46 m: apex feet at ~2.46, inside the 2.4–2.6 slab, with the
        // foot-sphere centre (feet + 0.3) above its top.
        let (t, kcc) = run_character(&platform_scene(true), 0.9, 6.95, 3.0, jump_at_10);
        assert!(kcc.is_grounded);
        assert!(
            (t.position.y - 0.9).abs() < 0.02,
            "should be back on the ground: centre y = {} (0.9)",
            t.position.y
        );
    }

    /// `drop_through_timer` lets a character standing on a one-way platform fall through it to
    /// the ground. The control — no request — stays on the platform. Discriminating: ignoring the
    /// timer leaves the character at 3.5.
    #[test]
    fn drop_through_timer_lets_a_character_fall_through_a_one_way_platform() {
        let request = |frame: usize, kcc: &mut CharacterController| {
            if frame == 30 {
                kcc.drop_through_timer = 0.1;
            }
        };
        let (t, kcc) = run_character(&platform_scene(true), 3.5, 5.0, 2.5, request);
        assert!(kcc.is_grounded);
        assert!(
            (t.position.y - 0.9).abs() < 0.02,
            "should have dropped to the ground: centre y = {} (0.9)",
            t.position.y
        );

        let (t, _) = run_character(&platform_scene(true), 3.5, 5.0, 2.5, |_, _| {});
        assert!(
            (t.position.y - 3.5).abs() < 0.02,
            "without a request it stays up: centre y = {} (3.5)",
            t.position.y
        );

        // On a solid platform the request changes nothing.
        let (t, _) = run_character(&platform_scene(false), 3.5, 5.0, 2.5, request);
        assert!(
            (t.position.y - 3.5).abs() < 0.02,
            "a solid platform ignores the request: centre y = {} (3.5)",
            t.position.y
        );
    }

    /// A one-way platform's sides do not block: a character walks straight through one at waist
    /// height. The control — a solid one — stops it at the face.
    #[test]
    fn a_character_walks_through_the_side_of_a_one_way_platform() {
        let scene = |one_way: bool| {
            let slab = box_collider(0.5, 0.1, 0.5);
            let slab = if one_way { slab.one_way(Vec3::Y) } else { slab };
            vec![
                (
                    BodyHandle::from_id(1),
                    Transform::new(Vec3::new(0.0, -0.5, 0.0)),
                    box_collider(50.0, 0.5, 0.5),
                ),
                // Waist height (0.8–1.0, across the body's middle sweep ray at 0.9 — the
                // controller sweeps three rays, and a slab between them is missed even when
                // solid), near face at x = 2.5.
                (
                    BodyHandle::from_id(2),
                    Transform::new(Vec3::new(3.0, 0.9, 0.0)),
                    slab,
                ),
            ]
        };
        let walk = |_: usize, kcc: &mut CharacterController| {
            kcc.target_velocity = Vec3::new(3.0, 0.0, 0.0)
        };
        let (t, _) = run_character(&scene(true), 0.9, 5.0, 2.0, walk);
        assert!(
            t.position.x > 5.5,
            "should walk through: x = {}",
            t.position.x
        );
        let (t, _) = run_character(&scene(false), 0.9, 5.0, 2.0, walk);
        assert!(
            t.position.x < 2.3,
            "a solid slab stops it: x = {}",
            t.position.x
        );
    }
}
