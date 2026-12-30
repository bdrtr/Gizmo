//! ECS system wrappers that drive the (manually-written, audited) gameplay
//! controllers in this crate from the schedule.
//!
//! All three use the exclusive-barrier signature `fn(&World, dt)` — the same
//! shape as [`gizmo_physics_rigid::physics_step_system`] — so they can be added
//! straight into a [`gizmo_core::system::Schedule`] (see
//! `gizmo_app::gameplay`). A `fn(&World, f32)` reports itself as an *exclusive*
//! system, so the scheduler runs it alone; that is what makes the
//! `query_unchecked` mutable borrows below sound.
//!
//! # Ordering / determinism
//! * [`vehicle_controller_system`] applies suspension + tire forces to the
//!   chassis `Velocity`, so it must run **before** the rigid physics step
//!   integrates that velocity. Register it in [`gizmo_core::system::Phase::Physics`]
//!   with `.before("physics_step_system")`.
//! * [`character_controller_system`] performs its own kinematic
//!   move/step/slide and writes `Transform`/`Velocity` directly; it does not
//!   depend on the rigid solver.
//! * [`fighter_frame_system`] touches no physics state at all — it counts frames on
//!   `FighterController` — so it has no ordering edge against the rigid step. It does need to
//!   run in the **fixed** schedule, once per step, because frames are what it counts.
//!
//! All three are **no-ops** on worlds that contain no vehicle/character/fighter
//! entities (the component-tuple query matches nothing), so registering them
//! does not perturb a plain rigid-body scene (e.g. the determinism oracle).
//!
//! # How each one sees the scene
//! * [`vehicle_controller_system`] casts its suspension rays through the
//!   [`PhysicsWorld`](gizmo_physics_rigid::world::PhysicsWorld) broadphase, one
//!   `raycast_filtered` per wheel. It clones nothing. **This changed what a wheel can rest
//!   on** — see that function's docs.
//! * [`character_controller_system`] still snapshots every collider in the world into an owned
//!   `Vec` each step (`gather_colliders`) and scans it. Same defect, different fix (a capsule
//!   sweep, not a ray); tracked as a follow-up.

use gizmo_core::component::IsDeleted;
use gizmo_core::query::Without;
use gizmo_core::world::World;
use gizmo_core::Entity;
use gizmo_physics_core::components::{CharacterController, FighterController};
use gizmo_physics_core::{BodyHandle, Collider, Transform};
use gizmo_physics_rigid::components::{RigidBody, Velocity};

use crate::character::update_character_prefiltered;
use crate::vehicle::{
    update_vehicle_with_query, weather_grip_factor, ColliderListQuery, VehicleController,
    WheelGroundQuery,
};

/// Snapshot every live `(Transform, Collider)` into an owned buffer so the
/// controllers can raycast against the scene while we later hold *mutable*
/// borrows on the moving entities. `Transform` is `Copy` and `Collider` is
/// cheap to clone (shapes are `Arc`-backed), matching `physics_step_system`.
///
/// The read-only query is fully drained into the returned `Vec` and dropped
/// here, so it never overlaps the mutable query opened by the callers.
///
/// # Cost, and who still pays it
///
/// This is `O(colliders)` clones **per step**, and each caller that scans the result pays
/// `O(colliders)` again per ray. [`vehicle_controller_system`] no longer calls it except on
/// the one step before the physics world has been populated — it queries the broadphase
/// instead. [`character_controller_system`] still calls it every step: the KCC is the twin of
/// the same defect and is deliberately left for a follow-up, because it needs a *capsule
/// sweep* rather than a ray, and because it is run without a `PhysicsWorld` at all (see this
/// module's tests).
fn gather_colliders(world: &World) -> Vec<(BodyHandle, Transform, Collider)> {
    let mut colliders = Vec::new();
    // The same material rule as the rigid step (`Collider::material_with`), so the first-frame
    // fallback and the broadphase path agree on how much grip a surface has.
    let materials = world.query::<&gizmo_physics_core::components::PhysicsMaterial>();
    {
        let query = world.query_filtered::<(Entity, &Transform, &Collider), Without<IsDeleted>>();
        for (entity, transform, collider) in query.iter() {
            let mut collider = collider.clone();
            collider.material = collider.material_with(materials.get(entity));
            colliders.push((BodyHandle::from_id(entity.id()), *transform, collider));
        }
    }
    colliders
}

/// Drives [`VehicleController`] (Pacejka tire model + suspension + gearbox) for
/// every vehicle entity each fixed step.
///
/// Query: `&mut VehicleController` + `&mut RigidBody` + `&Transform` +
/// `&mut Velocity`. The controller reads steering/throttle/brake inputs off the
/// `VehicleController` component and writes the resulting forces into `Velocity`
/// (which the rigid physics step then integrates), so this must run *before*
/// `physics_step_system`.
///
/// # Where the wheels look (changed in 0.10 — read this)
///
/// The suspension rays go through the **broadphase**, as one
/// [`PhysicsWorld::raycast_filtered`](gizmo_physics_rigid::world::PhysicsWorld::raycast_filtered)
/// per wheel, excluding the chassis. They used to go through an owned snapshot of *every*
/// `(Transform, Collider)` entity in the ECS — cloned in full, then scanned linearly once per
/// wheel, every step. That snapshot is gone from this path.
///
/// The set of surfaces a wheel can rest on therefore changed:
///
/// * **A wheel rests only on bodies the rigid pipeline simulates** — what `physics_step_system`
///   syncs into the [`PhysicsWorld`]: entities with a `RigidBody`, `Transform` and `Collider`,
///   and the colliders with no `RigidBody` at all, which are static geometry (neither `Pooled`
///   nor `IsDeleted`). So the wheels and the chassis agree about every surface. They did not
///   while a bare `Collider` + `Transform` was left out of that world: the chassis fell through
///   one, and the wheels, which read it from the ECS until this path went through the
///   broadphase, parked on it. Anything else — a surface of your own — goes through
///   [`update_vehicle`](crate::vehicle::update_vehicle) with your own list.
/// * **A body becomes visible to the wheels one step after it is spawned**, when the next
///   `physics_step_system` syncs it. Before the world's very first step the `PhysicsWorld`
///   holds no bodies at all, and this system falls back to the old ECS scan for that step, so
///   "spawn a car and read `is_grounded` before stepping" still works.
/// * **…and one step behind on geometry moved from OUTSIDE the solver.** This system runs
///   *before* `physics_step_system`, which is the call that copies ECS `Transform`s into the
///   [`PhysicsWorld`], so the poses the rays see are the ones the previous step left behind.
///   A body the simulation itself moves is unaffected (the step wrote both), but a teleport, a
///   scripted/kinematic mover or an editor drag applied to a `Transform` this frame reaches the
///   wheels next frame. The old ECS scan read those writes immediately. At 120 Hz a platform
///   moving 10 m/s is 8 cm of lag; if that matters, step physics before the controller or drive
///   the mover through the solver.
/// * **A body must be in the ECS to stay in the world.** `physics_step_system` syncs the ECS's
///   bodies and static colliders and *deletes* every body absent from them — so a surface pushed straight into the world with
///   `PhysicsWorld::add_body`, without the matching components, is evicted on the first step
///   and is then invisible to the wheels as well as to the solver.
/// * **A wheel sees the collider the *solver* sees**, which is the entity's own shape merged
///   with its children into a `Compound`, carrying the entity's material (its `PhysicsMaterial`
///   component when it has one, else `Collider::material` — `Collider::material_with`) — and
///   its `is_trigger` flag, which the filter used here excludes, so a trigger volume is not
///   drivable. (This line used to say the ECS→solver bridge dropped that flag and made such a
///   volume solid; the bridge has since cloned the authored collider, and the flag travels.)
/// * **Unchanged:** the chassis never hits itself, there is no layer mask (every layer is
///   fair game), dynamic bodies are still drivable, the nearest hit wins, and the surface's
///   `dynamic_friction` still comes from the collider that was hit.
///
/// [`PhysicsWorld`]: gizmo_physics_rigid::world::PhysicsWorld
#[tracing::instrument(skip_all, name = "vehicle_controller_system")]
pub fn vehicle_controller_system(world: &World, dt: f32) {
    if dt <= 0.0 {
        return;
    }

    // Hava durumu grip çarpanı ve tekerlek raycast'lerinin ikisi de PhysicsWorld'den gelir;
    // resource guard tek seferde alınır ve aşağıdaki unsafe *bileşen* query'siyle çakışmaz
    // (kaynak deposu ayrı — `character_controller_system` de aynısını yapar).
    let phys = world.get_resource::<gizmo_physics_rigid::world::PhysicsWorld>();

    let weather = match phys.as_ref() {
        Some(w) => w.weather,
        None => {
            tracing::trace!(
                "[Vehicle] no PhysicsWorld resource — defaulting weather to Sunny (no grip penalty)"
            );
            gizmo_physics_rigid::world::Weather::default()
        }
    };

    // Broadphase yolu asıl yol. Geri düşüş YALNIZ fizik dünyası henüz hiç adım atmamışken
    // (kaynak yok ya da içi boş) devreye girer: o tek kare için eski ECS taraması yapılır,
    // yoksa "aracı spawn et, hemen is_grounded oku" akışı sessizce bozulurdu.
    let broadphase_ready = phys.as_ref().is_some_and(|pw| !pw.entities.is_empty());
    let fallback = if broadphase_ready {
        None
    } else {
        Some(gather_colliders(world))
    };
    let fallback_query = fallback.as_deref().map(ColliderListQuery::new);

    let ground: &dyn WheelGroundQuery = match (fallback_query.as_ref(), phys.as_ref()) {
        (Some(list), _) => list,
        (None, Some(pw)) => &**pw,
        // `fallback` is `Some` whenever `phys` is `None`, so this arm is unreachable; it is
        // written out rather than `unreachable!()` so a future edit degrades to a no-op.
        (None, None) => return,
    };

    // SAFETY: a `fn(&World, f32)` system reports `is_exclusive`, so the scheduler
    // runs it alone — no other query mutably aliases these components while this
    // one is live. The read-only `gather_colliders` query above (fallback path only)
    // was already dropped, so there is no overlapping `&`/`&mut` on `Transform` either.
    let query = unsafe {
        world.query_filtered_unchecked::<(
            Entity,
            &mut VehicleController,
            &mut RigidBody,
            &Transform,
            &mut Velocity,
        ), Without<IsDeleted>>()
    };
    {
        let mut query = query;
        let mut vehicle_count = 0usize;
        for (entity, mut vehicle, mut rb, transform, mut vel) in query.iter_mut() {
            // Aquaplaning hıza bağlı → her araç kendi hızıyla değerlendirilir.
            let wg = weather_grip_factor(weather, vel.linear.length());
            update_vehicle_with_query(
                BodyHandle::from_id(entity.id()),
                &mut vehicle,
                &mut rb,
                transform,
                &mut vel,
                ground,
                wg,
                dt,
            );
            vehicle_count += 1;
        }
        tracing::trace!(
            vehicle_count,
            broadphase = broadphase_ready,
            cloned_colliders = fallback.as_ref().map_or(0, Vec::len),
            "[Vehicle] controller system tick"
        );
    }
}

/// Drives the kinematic character controller ([`CharacterController`] +
/// [`update_character`](crate::character::update_character)) for every character entity each fixed step.
///
/// Query: `&mut CharacterController` + `&mut Transform` + `&mut Velocity` +
/// `&Collider`. The KCC does its own gravity / ground-snap / step / slide
/// integration and writes `Transform`/`Velocity` directly, so KCC entities must
/// **not** also carry a dynamic `RigidBody` (that would double-integrate
/// gravity via the rigid step).
#[tracing::instrument(skip_all, name = "character_controller_system")]
pub fn character_controller_system(world: &World, dt: f32) {
    if dt <= 0.0 {
        return;
    }

    let mut all_colliders = gather_colliders(world);
    // The kinematic bodies where the rigid step that follows will have put them, and how they get
    // there: what a character stands on and is pushed by is where it will be, not where it was.
    let moves = foresee_kinematic_moves(world, &mut all_colliders, dt);
    // Every collider's world box once for the step, not once per character.
    let boxes: Vec<gizmo_math::Aabb> = all_colliders
        .iter()
        .map(|(_, t, c)| c.compute_aabb(t.position, t.rotation))
        .collect();
    let carried = platform_carry(world, &all_colliders, &boxes, &moves, dt);
    let shoved = moving_body_shoves(world, &all_colliders, &boxes, &moves);

    // Yüzme modu için sahnenin PhysicsWorld'ünden fluid-zone batık sorgusu (yoksa hiç su → kara).
    // Copy olmayan bir referans; aşağıdaki unsafe component query'siyle çakışmaz (resource ayrı
    // storage). Her karakter kendi konumuyla `water_at` sorgulanır.
    let phys = world.get_resource::<gizmo_physics_rigid::world::PhysicsWorld>();

    // SAFETY: see `vehicle_controller_system` — exclusive barrier system, and the
    // read-only gather query is dropped before this mutable query is opened, so
    // the `&mut Transform` here never aliases the `&Transform` used above.
    let query = unsafe {
        world.query_filtered_unchecked::<(
            Entity,
            &mut CharacterController,
            &mut Transform,
            &mut Velocity,
            &Collider,
        ), Without<IsDeleted>>()
    };
    // What each character walked into: `(body, unit walking direction, push force, walking
    // speed)`, applied after the character query is dropped.
    let mut pushes: Vec<(BodyHandle, gizmo_math::Vec3, f32, f32)> = Vec::new();
    let mut hits = Vec::new();
    {
        let mut query = query;
        let mut char_count = 0usize;
        for (entity, mut kcc, mut transform, mut vel, collider) in query.iter_mut() {
            if let Some((_, carry)) = carried.iter().find(|(c, _)| *c == entity.id()) {
                transform.position += *carry;
            }
            let pushers = shoved.iter().find(|(c, ..)| *c == entity.id());
            if let Some((_, shove, _)) = pushers {
                transform.position += *shove;
            }
            let water_surface_y = phys
                .as_ref()
                .and_then(|pw| pw.water_at(transform.position).map(|s| s.surface_y));
            let walk_speed =
                gizmo_math::Vec3::new(kcc.target_velocity.x, 0.0, kcc.target_velocity.z).length();
            hits.clear();
            update_character_prefiltered(
                BodyHandle::from_id(entity.id()),
                &mut kcc,
                &mut transform,
                &mut vel,
                collider,
                &all_colliders,
                &boxes,
                water_surface_y,
                dt,
                &mut hits,
            );
            // Caught: pushed out of a moving body's way, stopped by what was behind it, and still
            // inside the body by more than a hand's width — or held under one coming down by the
            // ground it stands on, or carried by one coming up into what is over its head.
            kcc.crushed = pushers.and_then(|(_, _, by)| {
                // How the character meets `colliders[j]` where its step left it.
                let meets = |j: usize| {
                    let (_, t, c) = &all_colliders[j];
                    gizmo_physics_core::NarrowPhase::test_collision(
                        &collider.shape,
                        transform.position,
                        transform.rotation,
                        &c.shape,
                        t.position,
                        t.rotation,
                    )
                    .filter(|contact| contact.penetration > CRUSH_DEPTH)
                };
                by.iter()
                    .copied()
                    .find(|&(i, press)| match press {
                        Press::Side => meets(i).is_some(),
                        Press::Down => kcc.is_grounded && meets(i).is_some(),
                        Press::Up => {
                            let own = collider.compute_aabb(transform.position, transform.rotation);
                            (0..all_colliders.len()).any(|j| {
                                let (handle, _, c) = &all_colliders[j];
                                j != i
                                    && handle.id() != entity.id()
                                    && !c.is_trigger
                                    && c.one_way.is_none()
                                    && own.intersects(boxes[j])
                                    // The normal runs from the character to what it is in: a
                                    // ceiling's points up.
                                    && meets(j).is_some_and(|contact| contact.normal.y > 0.7)
                            })
                        }
                    })
                    .map(|(i, _)| all_colliders[i].0)
            });
            if kcc.push_force > 0.0 && walk_speed > 0.0 {
                pushes.extend(
                    hits.iter()
                        .map(|&(body, dir)| (body, dir, kcc.push_force, walk_speed)),
                );
            }
            char_count += 1;
        }
        tracing::trace!(
            char_count,
            collider_count = all_colliders.len(),
            "[KCC] controller system tick"
        );
    }
    push_bodies(world, &pushes, dt);
}

/// Pushes the dynamic bodies characters walked into this step.
///
/// **A character stopped at a crate as at a wall** — the controller treated every collider as
/// level geometry and nothing moved it, so a box puzzle could not be built (`kapi` found it).
/// Each hit body gets `push_force · dt / mass` along the walking direction, never taking its
/// speed in that direction past the character's own: a light crate is pushed at walking pace, a
/// heavy one accelerates slowly, and one whose friction exceeds the force does not move at all,
/// since the solver's friction then takes it back. A static or kinematic body has no inverse
/// mass and is left alone. A pushed body is woken, or the integrator would skip the change.
fn push_bodies(world: &World, pushes: &[(BodyHandle, gizmo_math::Vec3, f32, f32)], dt: f32) {
    if pushes.is_empty() {
        return;
    }
    // SAFETY: as above — the character query is dropped, and this one is the only live one.
    let mut bodies = unsafe {
        world.query_filtered_unchecked::<(&mut RigidBody, &mut Velocity), Without<IsDeleted>>()
    };
    for &(body, dir, force, speed) in pushes {
        let Some((mut rb, mut vel)) = bodies.entity(body.id()).and_then(|e| bodies.get_mut(e))
        else {
            continue;
        };
        let inv_mass = rb.inv_mass();
        if inv_mass <= 0.0 {
            continue;
        }
        let along = vel.linear.dot(dir);
        let room = speed - along;
        if room <= 0.0 {
            continue;
        }
        vel.linear += dir * (force * inv_mass * dt).min(room);
        rb.wake_up();
    }
}

/// How far each character is pushed out of the moving bodies that have come into it:
/// `(character id, offset)`.
///
/// **A moving wall went through a character standing in its way.** The controller stops a
/// character at whatever it walks into, but it sees the scene as a snapshot: a body that moves
/// *into* the character — a sliding door, a kinematic crusher, a cart — was never the character's
/// move to stop, so nothing answered it and the two simply overlapped (Fenerci's sliding cover,
/// 2026-12-20: 0.65 m into the player, who did not move). Before each step, a character
/// overlapping a body that has a velocity is moved out of it, sideways, by the overlap; its own
/// step then runs from there, so a character pushed against a wall is stopped by the wall (and is
/// then inside the pusher, which [`CharacterController::crushed`] reports: what a crusher does is
/// the game's to decide).
///
/// Only bodies in motion push, so standing geometry costs nothing here and a character is not
/// popped out of scenery it was spawned in. Other characters do not push (each stops at the other
/// in its own step). A push is horizontal: a floor rising under the feet is the ground snap's and
/// `platform_carry`'s, not this.
///
/// **A body coming at a character from above or below pushes nothing, and can still catch it.**
/// A door coming down on a character standing in its doorway, a press, a lift carrying one up
/// into a ceiling: there is no sideways way out to give it, so those bodies move it nowhere here —
/// and until 2026-12-23 they were not named among the pushers either, so the door came down
/// through the character and [`CharacterController::crushed`] said nothing (Kazma's gate). They
/// are named now, with the side they press from ([`Press`]), and the character's step settles
/// whether it was caught: under a body coming down when the ground holds it there, on one coming
/// up when what is over its head stops it.
/// How far a moving body may still be inside a character it has pushed for the character to count
/// as caught in it ([`CharacterController::crushed`]): past the step's own slack, a real squeeze.
const CRUSH_DEPTH: f32 = 0.1;

/// From where a moving body presses on a character it has come into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    /// From the side: the character is pushed out of its way, and is caught when what stands
    /// behind it stops the push.
    Side,
    /// From above: the character is caught when it stands on something.
    Down,
    /// From below: the character rides it up, and is caught when it meets what is over its head.
    Up,
}

fn moving_body_shoves(
    world: &World,
    colliders: &[(BodyHandle, Transform, Collider)],
    boxes: &[gizmo_math::Aabb],
    moves: &Moves,
) -> Vec<(u32, gizmo_math::Vec3, Vec<(usize, Press)>)> {
    use gizmo_math::Vec3;
    let velocities = world.query::<&Velocity>();
    let walkers = world.query::<&CharacterController>();
    // The bodies in motion that are not characters: usually none, and then there is nothing to do.
    // A kinematic body is in motion if it moves this step (`moves`), whatever its `Velocity` — the
    // last step's — says.
    let movers: Vec<usize> = colliders
        .iter()
        .enumerate()
        .filter(|(i, (handle, _, c))| {
            !c.is_trigger
                && match moves.get(*i).copied().flatten() {
                    Some((linear, _)) => linear.length_squared() > 1.0e-8,
                    None => velocities.entity(handle.id()).is_some_and(|e| {
                        walkers.get(e).is_none()
                            && velocities
                                .get(e)
                                .is_some_and(|v| v.linear.length_squared() > 1.0e-8)
                    }),
                }
        })
        .map(|(i, _)| i)
        .collect();
    let mut out = Vec::new();
    if movers.is_empty() {
        return out;
    }
    let characters = world.query_filtered::<(Entity, &CharacterController, &Transform, &Collider), Without<IsDeleted>>();
    for (entity, _, transform, collider) in characters.iter() {
        let own = collider.compute_aabb(transform.position, transform.rotation);
        let mut shove = Vec3::ZERO;
        // The bodies pushing it, by their place in `colliders`.
        let mut by = Vec::new();
        for &i in &movers {
            let (handle, t, c) = &colliders[i];
            if handle.id() == entity.id() || !own.intersects(boxes[i]) {
                continue;
            }
            let Some(contact) = gizmo_physics_core::NarrowPhase::test_collision(
                &collider.shape,
                transform.position + shove,
                transform.rotation,
                &c.shape,
                t.position,
                t.rotation,
            ) else {
                continue;
            };
            // The normal runs from the character to the body: out of it is the other way.
            let away = Vec3::new(-contact.normal.x, 0.0, -contact.normal.z);
            // Mostly above or below: not a sideways push, but it presses on the character all the
            // same — whether that catches it is for after its step.
            if away.length_squared() < 0.25 {
                by.push((
                    i,
                    if contact.normal.y > 0.0 {
                        Press::Down
                    } else {
                        Press::Up
                    },
                ));
                continue;
            }
            shove += away.normalize() * contact.penetration.max(0.0);
            by.push((i, Press::Side));
        }
        if !by.is_empty() {
            // Only as far as there is room: what stands behind the character stops the push, as it
            // stops its own walking. It used to be pushed into the wall behind it.
            let distance = shove.length();
            if distance > 1.0e-5 {
                let dir = shove / distance;
                let (height, radius) = crate::character::character_dims(collider);
                let swept = gizmo_math::Aabb {
                    min: (Vec3::from(own.min) + shove.min(Vec3::ZERO)).into(),
                    max: (Vec3::from(own.max) + shove.max(Vec3::ZERO)).into(),
                };
                let mut room = distance;
                for (i, (handle, t, c)) in colliders.iter().enumerate() {
                    if handle.id() == entity.id()
                        || c.is_trigger
                        || movers.contains(&i)
                        || !swept.intersects(boxes[i])
                    {
                        continue;
                    }
                    for h in [-height * 0.5 + radius, 0.0, height * 0.5 - radius] {
                        let ray = gizmo_physics_core::raycast::Ray::new(
                            transform.position + Vec3::Y * h,
                            dir,
                        );
                        if let Some((d, _)) =
                            gizmo_physics_core::raycast::Raycast::ray_shape(&ray, &c.shape, t)
                        {
                            if d >= 0.0 {
                                room = room.min((d - radius).max(0.0));
                            }
                        }
                    }
                }
                shove = dir * room;
            }
            out.push((entity.id(), shove, by));
        }
    }
    out
}

/// A kinematic body's motion over the step about to run — linear, and angular about its
/// `Transform`'s position — for each of `colliders`, `None` where it is not known ahead (a dynamic
/// body, static scenery, another character).
type Moves = Vec<Option<(gizmo_math::Vec3, gizmo_math::Vec3)>>;

/// Puts every kinematic body in `colliders` where the rigid step that follows this one will have
/// it, and returns how each gets there.
///
/// **The character step runs before the rigid step, and saw each body where the last rigid step
/// left it.** A kinematic body moves *in* the rigid step — to its
/// [`KinematicTarget`](gizmo_physics_rigid::components::KinematicTarget), or by its `Velocity` —
/// so a lift on its way up had not moved when its passenger was set down on it, and moved
/// afterwards: the passenger stood a step of the lift's travel inside the deck going up and the
/// same above it going down (4.2 cm at 2.5 m/s and 60 Hz; `kazma`'s lift, 2026-12-23). Sideways
/// the carry read the body's `Velocity` — the *last* step's — so a passenger was left a step
/// behind when a platform set off and slid a step forward when it stopped.
///
/// Where a kinematic body will be is no guess: nothing stops one. So the scene the characters
/// are stepped against has
///
/// - a body with a target **at its target**, moving at the velocity that takes it there;
/// - a body the rigid step integrates **a step of its `Velocity` on**;
/// - a body moved outside the step (its `Transform` written by the game, an animation) **where
///   it was put**, moving at the velocity of that move — it is already there, and its `Velocity`
///   is still the last move's.
///
/// A kinematic body that is itself a character is left to its controller. Without a
/// [`PhysicsWorld`](gizmo_physics_rigid::world::PhysicsWorld) (a scene stepped by hand, as this
/// module's tests are) nothing is known about the last step and only targets are foreseen.
fn foresee_kinematic_moves(
    world: &World,
    colliders: &mut [(BodyHandle, Transform, Collider)],
    dt: f32,
) -> Moves {
    use gizmo_math::Vec3;
    use gizmo_physics_rigid::components::KinematicTarget;
    let bodies = world.query::<&RigidBody>();
    let targets = world.query::<&KinematicTarget>();
    let velocities = world.query::<&Velocity>();
    let characters = world.query::<&CharacterController>();
    let physics = world.get_resource::<gizmo_physics_rigid::world::PhysicsWorld>();
    colliders
        .iter_mut()
        .map(|(handle, transform, _)| {
            let entity = bodies.entity(handle.id())?;
            let body = bodies.get(entity)?;
            if !body.is_kinematic() || characters.get(entity).is_some() {
                return None;
            }
            if let Some(target) = targets.get(entity) {
                let motion =
                    target.velocity_from(transform.position, transform.rotation, Vec3::ZERO, dt);
                transform.position = target.position;
                transform.rotation = target.rotation;
                return Some(motion);
            }
            let last = physics
                .as_ref()
                .and_then(|p| p.last_pose(entity.id(), entity.generation()))?;
            if last.position != transform.position || last.rotation != transform.rotation {
                // Moved outside the step: already where it is going.
                let here = KinematicTarget::new(transform.position, transform.rotation);
                return Some(here.velocity_from(last.position, last.rotation, Vec3::ZERO, dt));
            }
            if body.pose_driven {
                // It was being moved from outside and no longer is: the rigid step stops it.
                return Some((Vec3::ZERO, Vec3::ZERO));
            }
            let velocity = velocities.get(entity)?;
            transform.position += velocity.linear * dt;
            transform.rotation = (gizmo_math::portable::from_scaled_axis(velocity.angular * dt)
                * transform.rotation)
                .normalize();
            Some((velocity.linear, velocity.angular))
        })
        .collect()
}

/// How far each grounded character's floor carries it this step: `(character id, offset)`.
///
/// **A moving platform used to slide out from under the character standing on it.** The
/// controller saw the scene as a snapshot of transforms and colliders — no velocities — so a
/// platform moving sideways or turning left its passenger behind (`platformer.rs` lived with it).
/// Vertical motion was already followed by the step's ground snap, and the carry must not add to
/// that: the lift test pins both directions to the exact height.
///
/// The floor is found the way the step finds it — a ray down from the feet, within the grounded
/// threshold — and its `Velocity` taken **at the contact point**, `v + ω × r`, so a turntable
/// carries a character round as well as a lift carries it up. Only bodies that carry a `Velocity`
/// carry anything: a platform moved by writing its `Transform` alone has no motion to inherit, so
/// set its `Velocity` to match (a kinematic body does). Run before the step, which then snaps the
/// feet to the floor where it now is.
///
/// A kinematic body's motion is the one it makes in *this* step (`moves`, from
/// [`foresee_kinematic_moves`]) rather than its `Velocity`, which is the last step's: the
/// passenger sets off with the platform and stops with it.
///
/// Only a collider whose box (`boxes[i]`, `colliders[i]`'s) holds the short ray under the feet is
/// cast against, and the ray goes no further than the grounded threshold. It was cast, unbounded,
/// against every collider in the world — each terrain tile walked cell by cell to its far side —
/// for every grounded character: `dunya`'s hundred animals spent 1.1 ms a step here (2026-11-16).
fn platform_carry(
    world: &World,
    colliders: &[(BodyHandle, Transform, Collider)],
    boxes: &[gizmo_math::Aabb],
    moves: &Moves,
    dt: f32,
) -> Vec<(u32, gizmo_math::Vec3)> {
    use gizmo_math::Vec3;
    use gizmo_physics_core::raycast::{Ray, Raycast};
    let mut out = Vec::new();
    let characters = world.query_filtered::<(Entity, &CharacterController, &Transform, &Collider), Without<IsDeleted>>();
    let velocities = world.query::<&Velocity>();
    for (entity, kcc, transform, collider) in characters.iter() {
        if !kcc.is_grounded || kcc.is_submerged {
            continue;
        }
        let (height, radius) = crate::character::character_dims(collider);
        let feet = transform.position - Vec3::new(0.0, height * 0.5 - radius, 0.0);
        let ray = Ray::new(feet, Vec3::NEG_Y);
        let reach = radius + 0.1;
        let segment = gizmo_math::Aabb {
            min: (feet - Vec3::Y * reach).into(),
            max: feet.into(),
        };
        let mut floor: Option<(f32, usize, Vec3)> = None;
        for (i, ((handle, t, c), aabb)) in colliders.iter().zip(boxes).enumerate() {
            if handle.id() == entity.id() || c.is_trigger || !segment.intersects(*aabb) {
                continue;
            }
            if let Some((d, _)) = Raycast::ray_shape_within(&ray, &c.shape, t, reach) {
                if floor.is_none_or(|(best, ..)| d < best) {
                    floor = Some((d, i, t.position));
                }
            }
        }
        let Some((d, floor, centre)) = floor else {
            continue;
        };
        let Some((linear, angular)) = moves.get(floor).copied().flatten().or_else(|| {
            velocities
                .entity(colliders[floor].0.id())
                .and_then(|e| velocities.get(e))
                .map(|v| (v.linear, v.angular))
        }) else {
            continue;
        };
        let contact = feet - Vec3::Y * d;
        let at_contact = linear + angular.cross(contact - centre);
        if at_contact != Vec3::ZERO {
            out.push((entity.id(), at_contact * dt));
        }
    }
    out
}

/// Advances every [`FighterController`] in the world by one fixed frame:
/// [`FighterController::tick`] on each.
///
/// **This system is the fight subsystem's clock, and before it nothing was.** The component is
/// pure data whose every duration is a frame count, and its own documentation said "the game (or
/// a script) must tick them once per fixed frame" — but no game, script or system in the engine
/// did. The measured consequence: `fighter.apply_hitstop(id, 6)` from Lua froze that fighter for
/// the rest of the process rather than for six frames, `fighter.set_move` started a move that
/// never reached its active window, and `is_in_active_window` therefore never once answered
/// `true`. The subsystem had a full authoring surface — the studio adds the component, the
/// inspector edits it, the scene format serialises it, the fight HUD reads it, three Lua calls
/// write it — over a state machine with no clock.
///
/// **Fixed schedule, not update.** The counters are frames, so one call must mean one fixed
/// step; called once per rendered frame instead, a move's timing would follow the frame rate.
/// `gizmo_app::gameplay::register_gameplay_physics_systems` places it in
/// [`Phase::Physics`](gizmo_core::system::Phase::Physics), and `gizmo::systems::PlayLoop` calls
/// it once per step of its own accumulator.
///
/// **What it deliberately does not do**: it does not feed `input_buffer` (what to record is the
/// game's set of action names — see [`FighterInputBuffer::update`](gizmo_core::input::FighterInputBuffer::update)),
/// it does not start moves from input (which move a button means is the game's or a script's),
/// and it does not drive `Hitbox::active` from the active window. Each of those is a policy the
/// engine would be guessing at; the clock is not.
///
/// `dt` is used only as the pause signal (`dt <= 0.0` returns without ticking), matching
/// [`oxygen_system`](crate::oxygen::oxygen_system): a paused game must not spend frames.
#[tracing::instrument(skip_all, name = "fighter_frame_system")]
pub fn fighter_frame_system(world: &World, dt: f32) {
    if dt <= 0.0 {
        return;
    }

    // SAFETY: exclusive `fn(&World, f32)` system — the scheduler runs it alone — and
    // `FighterController` is the only component type borrowed here, so nothing aliases.
    let query =
        unsafe { world.query_filtered_unchecked::<&mut FighterController, Without<IsDeleted>>() };
    {
        let mut query = query;
        let mut fighter_count = 0usize;
        for mut fighter in query.iter_mut() {
            fighter.tick();
            fighter_count += 1;
        }
        if fighter_count > 0 {
            tracing::trace!(fighter_count, "[Fight] frame clock tick");
        }
    }
}

/// Resolves hits: drives each fighter's hitboxes from its active window, tests them — and every
/// switched-on box with no fighter above it — against everyone else's hurtboxes, and reports every
/// connection as a [`HitEvent`](gizmo_physics_core::components::HitEvent).
///
/// **The engine reports; the game decides what a hit costs.** Nothing here subtracts health,
/// applies hitstun or ends a round — those are the rules of a particular fighting game, and they
/// belong to the game reading these events. What is not game-specific, and what was missing, is
/// the middle: turning "this move is in its active frames" into "these two volumes overlap, once".
///
/// Events go to `gizmo_core::event::Events<HitEvent>` if that resource exists; with no queue in
/// the world the system still drives `Hitbox::active` (which is what the debug gizmo draws) and
/// still records the hit, so a scene without an event queue does not silently re-hit forever.
///
/// # What it decides, and how
///
/// - **Which hitbox is live.** A hitbox owned by a fighter — on the fighter entity or anywhere
///   under it — is active exactly while that fighter is inside its move's active window *and* the
///   box's [`move_name`](gizmo_physics_core::components::Hitbox::move_name) matches (or is
///   `None`, meaning every move). A hitbox with no fighter above it — a trap, a projectile, a
///   swing an action game times by its animation — is live while its own flag is on, which this
///   leaves alone, and reports with its own `damage` and `move_name`. Until 2026-12-20 such a box
///   was skipped altogether, though these docs said it drove its own flag: it never reported.
/// - **Who owns what.** Ownership is the nearest `FighterController` up the `Parent` chain, so a
///   fist entity parented to a fighter attacks *for* that fighter and a torso hurtbox on a limb
///   defends *for* it. A hurtbox under the attacker itself is skipped — nobody punches themselves.
/// - **Once per move.** The attacker records each victim in `already_hit`, which
///   [`FighterController::start_move`](gizmo_physics_core::components::fighter::FighterController::start_move)
///   and the end of a move clear. Without it a three-frame active window would report the same hit
///   three times, one per frame, since the boxes go on overlapping. A box with no fighter keeps its
///   own record (`Hitbox::struck`), cleared when its flag goes off: each victim once per switching
///   on. Neither strikes the body it is part of — a fighter's own hurtboxes, or for a lone box any
///   hurtbox under the same top of its `Parent` chain.
/// - **Where the boxes are.** Poses are composed from the local `Transform` chain up to the root,
///   so this needs no transform-propagation pass to have run. Scale is ignored — see
///   [`hit_volumes_overlap`](gizmo_physics_core::components::hit_volumes_overlap), which the
///   engine's own debug gizmo agrees with.
///
/// Fixed schedule, after `fighter_frame_system`: the window it reads has to be this frame's.
#[tracing::instrument(skip_all, name = "hit_detection_system")]
pub fn hit_detection_system(world: &World, dt: f32) {
    use gizmo_core::component::Parent;
    use gizmo_physics_core::components::{hit_volumes_overlap, HitEvent, Hitbox, Hurtbox};
    use std::collections::HashMap;

    if dt <= 0.0 {
        return;
    }

    /// What a fighter's move is worth on the frame it connects.
    struct Attack {
        move_name: String,
        damage: f32,
        hitstun: u32,
        hitstop: u32,
    }

    // ── 1. Every fighter, and which of them are swinging this frame ──────────────────────────
    let mut is_fighter: HashMap<Entity, ()> = HashMap::new();
    let mut attacks: HashMap<u32, Attack> = HashMap::new();
    let mut already_hit: HashMap<u32, Vec<gizmo_core::entity::Entity>> = HashMap::new();
    {
        for (entity, fighter) in world.query::<(Entity, &FighterController)>().iter() {
            is_fighter.insert(entity, ());
            already_hit.insert(entity.id(), fighter.already_hit.clone());
            if let Some(active) = &fighter.active_move {
                if fighter.is_in_active_window() {
                    attacks.insert(
                        entity.id(),
                        Attack {
                            move_name: active.name.clone(),
                            damage: active.frame_data.damage,
                            hitstun: active.frame_data.hitstun,
                            hitstop: active.frame_data.hitstop,
                        },
                    );
                }
            }
        }
    }
    let transforms = world.query::<&Transform>();
    let parents = world.query::<&Parent>();
    let bodies = world.query::<&RigidBody>();

    // Composed local→world pose, walking the parent chain. Depth-guarded: a `Children`/`Parent`
    // cycle is refused elsewhere, but a system that walks links must not be the one that hangs.
    // The walk ends at a rigid body, whose `Transform` is its world pose whatever its parent
    // (docs/ENGINE.md §3 item 7).
    let world_pose = |start: Entity| -> Option<(gizmo_math::Vec3, gizmo_math::Quat)> {
        let mut chain = Vec::new();
        let mut cur = start;
        for _ in 0..32 {
            chain.push(cur);
            if bodies.get(cur).is_some() {
                break;
            }
            match parents.get(cur) {
                Some(p) if world.is_alive(p.0) => cur = p.0,
                _ => break,
            }
        }
        let mut pos = gizmo_math::Vec3::ZERO;
        let mut rot = gizmo_math::Quat::IDENTITY;
        for &e in chain.iter().rev() {
            let t = transforms.get(e)?;
            pos += rot.mul_vec3(t.position);
            rot *= t.rotation;
        }
        Some((pos, rot))
    };

    // The top of `start`'s `Parent` chain: what a box with no fighter belongs to, so it does not
    // strike the body it is part of.
    let root_of = |start: Entity| -> Entity {
        let mut cur = start;
        for _ in 0..32 {
            match parents.get(cur) {
                Some(p) if world.is_alive(p.0) => cur = p.0,
                _ => break,
            }
        }
        cur
    };

    // The nearest fighter at or above `start`, if any.
    let owning_fighter = |start: Entity| -> Option<Entity> {
        let mut cur = start;
        for _ in 0..32 {
            if is_fighter.contains_key(&cur) {
                return Some(cur);
            }
            let parent = parents.get(cur)?.0;
            if !world.is_alive(parent) {
                return None;
            }
            cur = parent;
        }
        None
    };

    // ── 2. Drive `active`, and collect the boxes that are live ───────────────────────────────
    struct LiveBox {
        entity: Entity,
        /// The fighter it attacks for, or for a box with no fighter the box itself.
        owner: Entity,
        /// No fighter: its own `active`, damage and record; its body's root, never a victim.
        lone: Option<Entity>,
        hitbox: Hitbox,
        pos: gizmo_math::Vec3,
        rot: gizmo_math::Quat,
    }
    let mut live: Vec<LiveBox> = Vec::new();
    {
        // SAFETY: exclusive `fn(&World, f32)` system — the scheduler runs it alone — and `Hitbox`
        // is a different component type from the `Transform`/`Parent` queries borrowed above.
        let mut hitboxes = unsafe { world.query_unchecked::<(Entity, &mut Hitbox)>() };
        for (entity, mut hitbox) in hitboxes.iter_mut() {
            let Some(owner) = owning_fighter(entity) else {
                // Not a fighter's box — a trap, a projectile, a swing timed by its animation: its
                // `active` is somebody else's business, and while it is on it reports, each victim
                // once until it is switched off.
                if !hitbox.active {
                    hitbox.struck.clear();
                    continue;
                }
                already_hit.insert(entity.id(), hitbox.struck.clone());
                attacks.insert(
                    entity.id(),
                    Attack {
                        move_name: hitbox.move_name.clone().unwrap_or_default(),
                        damage: hitbox.damage,
                        hitstun: 0,
                        hitstop: 0,
                    },
                );
                if let Some((pos, rot)) = world_pose(entity) {
                    live.push(LiveBox {
                        entity,
                        owner: entity,
                        lone: Some(root_of(entity)),
                        hitbox: hitbox.clone(),
                        pos,
                        rot,
                    });
                }
                continue;
            };
            let swinging = attacks.get(&owner.id()).is_some_and(|attack| {
                hitbox
                    .move_name
                    .as_ref()
                    .is_none_or(|name| *name == attack.move_name)
            });
            hitbox.active = swinging;
            if swinging {
                if let Some((pos, rot)) = world_pose(entity) {
                    live.push(LiveBox {
                        entity,
                        owner,
                        lone: None,
                        hitbox: hitbox.clone(),
                        pos,
                        rot,
                    });
                }
            }
        }
    }
    if live.is_empty() {
        return;
    }

    // ── 3. Test them against every hurtbox that is not the attacker's own ────────────────────
    let mut hits: Vec<HitEvent> = Vec::new();
    {
        for (victim_entity, hurtbox) in world.query::<(Entity, &Hurtbox)>().iter() {
            let victim_owner = owning_fighter(victim_entity);
            let Some((u_pos, u_rot)) = world_pose(victim_entity) else {
                continue;
            };
            for attacker_box in &live {
                if victim_owner == Some(attacker_box.owner)
                    || victim_entity == attacker_box.owner
                    || attacker_box.lone == Some(root_of(victim_entity))
                {
                    continue; // your own hurtboxes are not targets
                }
                let victim = victim_owner.unwrap_or(victim_entity);
                if already_hit
                    .get(&attacker_box.owner.id())
                    .is_some_and(|hit| hit.contains(&victim))
                {
                    continue; // this move already connected with them
                }
                if !hit_volumes_overlap(
                    &attacker_box.hitbox,
                    attacker_box.pos,
                    attacker_box.rot,
                    hurtbox,
                    u_pos,
                    u_rot,
                ) {
                    continue;
                }

                let attack = &attacks[&attacker_box.owner.id()];
                already_hit
                    .entry(attacker_box.owner.id())
                    .or_default()
                    .push(victim);
                hits.push(HitEvent {
                    attacker: attacker_box.owner,
                    attacker_hitbox: attacker_box.entity,
                    victim,
                    victim_hurtbox: victim_entity,
                    damage: attack.damage * hurtbox.damage_multiplier,
                    hitstun: attack.hitstun,
                    hitstop: attack.hitstop,
                    move_name: attack.move_name.clone(),
                });
            }
        }
    }
    if hits.is_empty() {
        return;
    }

    // ── 4. Write the record back, then report ────────────────────────────────────────────────
    drop(transforms);
    drop(parents);
    {
        // SAFETY: as above — the `Transform`/`Parent` queries are dropped, and `FighterController`
        // is not borrowed anywhere else in this exclusive system.
        let mut controllers = unsafe { world.query_unchecked::<&mut FighterController>() };
        // SAFETY: as above — `Hitbox` is borrowed nowhere else at this point.
        let mut boxes = unsafe { world.query_unchecked::<&mut Hitbox>() };
        for hit in &hits {
            if let Some(mut fighter) = controllers.get_mut(hit.attacker) {
                if !fighter.already_hit.contains(&hit.victim) {
                    fighter.already_hit.push(hit.victim);
                }
            } else if let Some(mut hitbox) = boxes.get_mut(hit.attacker_hitbox) {
                if !hitbox.struck.contains(&hit.victim) {
                    hitbox.struck.push(hit.victim);
                }
            }
        }
    }

    let hit_count = hits.len();
    if let Ok(mut queue) = world.try_get_resource_mut::<gizmo_core::event::Events<HitEvent>>() {
        for hit in hits {
            queue.send(hit);
        }
    }
    tracing::debug!(hit_count, "[Fight] hits resolved");
}

#[cfg(test)]
mod tests {
    use super::{character_controller_system, gather_colliders, vehicle_controller_system};
    use crate::vehicle::{
        update_vehicle, update_vehicle_with_query, Axle, VehicleController, Wheel,
    };
    use gizmo_core::entity::Entity;
    use gizmo_core::system::{Phase, Schedule, SystemConfig};
    use gizmo_core::world::World;
    use gizmo_math::Vec3;
    use gizmo_physics_core::components::CharacterController;
    use gizmo_physics_core::{BoxShape, Collider, ColliderShape, Transform};
    use gizmo_physics_rigid::components::{RigidBody, Velocity};
    use gizmo_physics_rigid::physics_step_system;
    use gizmo_physics_rigid::world::PhysicsWorld;

    fn box_collider(hx: f32, hy: f32, hz: f32) -> Collider {
        Collider::from_shape(ColliderShape::Box(BoxShape {
            half_extents: Vec3::new(hx, hy, hz),
        }))
    }

    /// A large static floor whose top surface sits at y = 0.
    fn spawn_ground(world: &mut World) -> Entity {
        let e = world.spawn();
        world.add_component(e, RigidBody::new_static());
        world.add_component(e, box_collider(100.0, 1.0, 100.0));
        world.add_component(e, Transform::new(Vec3::new(0.0, -1.0, 0.0)));
        world.add_component(e, Velocity::default());
        e
    }

    /// A four-wheeled rear-wheel-drive vehicle sized so its wheels rest on a
    /// floor whose top is at y = 0.
    fn make_vehicle() -> VehicleController {
        let mut vc = VehicleController::new();
        let corners = [
            (-0.8, -1.4, Axle::Front, true),
            (0.8, -1.4, Axle::Front, false),
            (-0.8, 1.4, Axle::Rear, true),
            (0.8, 1.4, Axle::Rear, false),
        ];
        for (x, z, axle, is_left) in corners {
            vc.add_wheel(Wheel {
                attachment_local_pos: Vec3::new(x, 0.0, z),
                axle_type: axle,
                is_left,
                radius: 0.35,
                suspension_rest_length: 0.4,
                suspension_max_travel: 0.3,
                ..Default::default()
            });
        }
        vc
    }

    fn spawn_vehicle(world: &mut World, throttle: f32) -> Entity {
        let mut rb = RigidBody::new(900.0, true);
        let collider = box_collider(0.9, 0.3, 2.0);
        rb.update_inertia_from_collider(&collider);
        rb.wake_up();

        let mut vc = make_vehicle();
        vc.throttle_input = throttle;

        let e = world.spawn();
        world.add_component(e, rb);
        world.add_component(e, collider);
        world.add_component(e, Transform::new(Vec3::new(0.0, 0.6, 0.0)));
        world.add_component(e, Velocity::default());
        world.add_component(e, vc);
        e
    }

    /// Forward is `-Z` (see `update_vehicle`): applying throttle over several
    /// fixed steps must move the chassis in `-Z`. Drives the system function
    /// directly (interleaved with the rigid step that integrates the forces).
    #[test]
    fn vehicle_drives_forward_when_called_directly() {
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        spawn_ground(&mut world);
        let car = spawn_vehicle(&mut world, 1.0);

        let start_z = world.query::<&Transform>().get(car).unwrap().position.z;

        let dt = 1.0 / 120.0;
        for _ in 0..300 {
            vehicle_controller_system(&world, dt);
            physics_step_system(&world, dt);
        }

        let end = *world.query::<&Transform>().get(car).unwrap();
        assert!(
            end.position.is_finite(),
            "vehicle position went non-finite: {:?}",
            end.position
        );
        assert!(
            start_z - end.position.z > 0.2,
            "vehicle should drive forward (-Z): start_z {start_z} -> end_z {} (Δ {})",
            end.position.z,
            start_z - end.position.z
        );
    }

    /// **A braked car stands on a slope.** Its tyres took away the speed it had at each step's start, and
    /// gravity gave it more for the rest of it: at ten degrees and 60 steps a second it slid 36 mm a
    /// second.
    #[test]
    fn a_braked_car_stands_on_a_slope() {
        for degrees in [0.0f32, 10.0, 20.0] {
            for rate in [60.0, 240.0] {
                let mut world = World::new();
                let mut physics = PhysicsWorld::new();
                // The ground stays level and down leans: the same slope.
                let (sin, cos) = degrees.to_radians().sin_cos();
                physics.integrator.gravity = Vec3::new(0.0, -9.81 * cos, 9.81 * sin);
                world.insert_resource(physics);
                spawn_ground(&mut world);
                let car = spawn_vehicle(&mut world, 0.0);
                (world.query_mut::<&mut VehicleController>().get_mut(car))
                    .unwrap()
                    .brake_input = 1.0;
                let stand = |seconds: f32| {
                    for _ in 0..(seconds * rate) as usize {
                        vehicle_controller_system(&world, 1.0 / rate);
                        physics_step_system(&world, 1.0 / rate);
                    }
                    world.query::<&Transform>().get(car).unwrap().position
                };
                let settled = stand(4.0);
                let after = stand(4.0);
                let crept = (after - settled).length();
                assert!(
                    crept < 1e-4,
                    "{degrees} degrees at {rate} Hz: braked, it slid {crept} m in 4 s"
                );
            }
        }
    }

    /// Same scenario, but the systems are wired into a `Schedule` (vehicle
    /// controller `.before("physics_step_system")` in `Phase::Physics`).
    #[test]
    fn vehicle_drives_forward_via_schedule() {
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        spawn_ground(&mut world);
        let car = spawn_vehicle(&mut world, 1.0);

        let start_z = world.query::<&Transform>().get(car).unwrap().position.z;

        let mut schedule = Schedule::new();
        schedule.add_di_system(
            SystemConfig::new(Box::new(vehicle_controller_system))
                .in_phase(Phase::Physics)
                .label("vehicle_controller_system")
                .before("physics_step_system"),
        );
        schedule.add_di_system(
            SystemConfig::new(Box::new(physics_step_system))
                .in_phase(Phase::Physics)
                .label("physics_step_system"),
        );

        let dt = 1.0 / 120.0;
        for _ in 0..300 {
            schedule.run(&mut world, dt);
        }

        let end = *world.query::<&Transform>().get(car).unwrap();
        assert!(end.position.is_finite());
        assert!(
            start_z - end.position.z > 0.2,
            "vehicle (schedule) should drive forward (-Z): Δz {}",
            start_z - end.position.z
        );
    }

    /// A 4 × 4 platform top at y = 0, moving with `linear`/`angular` — its `Transform` advanced by
    /// hand each step, the way a game moves a kinematic body — and a character standing still on
    /// it at `(x, 0.6, 0)`: a 1.2 m capsule, feet on the top. Returns the character's position
    /// after `seconds`.
    fn ride(
        linear: Vec3,
        angular: Vec3,
        with_velocity: bool,
        x: f32,
        seconds: f32,
    ) -> (Vec3, bool) {
        let mut world = World::new();
        let p = world.spawn();
        world.add_component(p, box_collider(2.0, 0.25, 2.0));
        world.add_component(p, Transform::new(Vec3::new(0.0, -0.25, 0.0)));
        if with_velocity {
            world.add_component(
                p,
                Velocity {
                    linear,
                    angular,
                    ..Default::default()
                },
            );
        }
        let e = world.spawn();
        world.add_component(
            e,
            CharacterController {
                is_grounded: true,
                ..Default::default()
            },
        );
        world.add_component(e, Collider::capsule(0.3, 0.3));
        world.add_component(e, Transform::new(Vec3::new(x, 0.6, 0.0)));
        world.add_component(e, Velocity::default());
        let dt = 1.0 / 60.0;
        for _ in 0..(seconds / dt).round() as usize {
            {
                let mut tfs = world.query_mut::<&mut Transform>();
                let mut t = tfs.get_mut(p).unwrap();
                t.position += linear * dt;
                t.rotation = gizmo_math::Quat::from_scaled_axis(angular * dt) * t.rotation;
            }
            character_controller_system(&world, dt);
        }
        let pos = world.query::<&Transform>().get(e).unwrap().position;
        let grounded = world
            .query::<&CharacterController>()
            .get(e)
            .unwrap()
            .is_grounded;
        (pos, grounded)
    }

    /// A platform moving sideways takes its passenger with it; one moved without a velocity does
    /// not — the velocity is what is inherited, so it is what a moving platform has to carry.
    #[test]
    fn a_moving_platform_carries_the_character_standing_on_it() {
        let (pos, grounded) = ride(Vec3::new(1.5, 0.0, 0.0), Vec3::ZERO, true, 0.0, 1.0);
        assert!(
            (pos.x - 1.5).abs() < 0.05,
            "carried 1.5 m in a second, got x = {}",
            pos.x
        );
        assert!(grounded, "it fell off on the way");
        let (still, _) = ride(Vec3::new(1.5, 0.0, 0.0), Vec3::ZERO, false, 0.0, 1.0);
        assert!(
            still.x.abs() < 0.05,
            "no velocity, nothing inherited — got x = {}",
            still.x
        );
    }

    /// A lift keeps its passenger on it, up and down, at exactly the lift's height. The ground snap
    /// did this before the carry existed (measured: this test passes with the carry removed); it
    /// is here so the carry cannot add a second vertical move on top of the snap.
    #[test]
    fn a_lift_carries_its_passenger_up_and_down() {
        let (up, grounded) = ride(Vec3::new(0.0, 1.0, 0.0), Vec3::ZERO, true, 0.0, 1.0);
        assert!(
            (up.y - 1.6).abs() < 0.05,
            "a 1 m/s lift for 1 s: centre y should be 1.6, got {}",
            up.y
        );
        assert!(grounded);
        let (down, grounded) = ride(Vec3::new(0.0, -0.8, 0.0), Vec3::ZERO, true, 0.0, 1.0);
        assert!(
            (down.y + 0.2).abs() < 0.05,
            "a 0.8 m/s descent: centre y should be -0.2, got {}",
            down.y
        );
        assert!(grounded, "it fell instead of riding down");
    }

    /// A turntable carries a character standing off-centre round its axis: the velocity is taken
    /// at the contact point, not at the platform's centre (which is not moving).
    #[test]
    fn a_turntable_carries_an_off_centre_character_round() {
        // A quarter turn about +Y in one second, the character 1 m out on +X.
        let w = std::f32::consts::FRAC_PI_2;
        let (pos, _) = ride(Vec3::ZERO, Vec3::new(0.0, w, 0.0), true, 1.0, 1.0);
        // A quarter turn about +Y takes +X to −Z.
        assert!(
            pos.x.abs() < 0.1 && (pos.z + 1.0).abs() < 0.1,
            "should be near (0, _, -1), got {pos:?}"
        );
    }

    /// A KCC with an `+X` target velocity walks forward on flat ground. The KCC
    /// does its own integration, so no `RigidBody` / physics step is involved.
    #[test]
    fn character_walks_forward_on_flat_ground() {
        let mut world = World::new();
        spawn_ground(&mut world);

        let kcc = CharacterController {
            target_velocity: Vec3::new(2.0, 0.0, 0.0),
            is_grounded: true,
            ..Default::default()
        };
        let e = world.spawn();
        world.add_component(e, kcc);
        world.add_component(e, Collider::capsule(0.3, 0.6));
        world.add_component(e, Transform::new(Vec3::new(0.0, 0.9, 0.0)));
        world.add_component(e, Velocity::default());

        let dt = 1.0 / 60.0;
        for _ in 0..60 {
            character_controller_system(&world, dt);
        }

        let pos = world.query::<&Transform>().get(e).unwrap().position;
        assert!(
            pos.is_finite(),
            "character position went non-finite: {pos:?}"
        );
        assert!(
            pos.x > 0.5,
            "character should have walked forward in +X, got x = {}",
            pos.x
        );
    }

    /// A KCC walking into a low ledge (< step_height) climbs onto it: its `y`
    /// rises. Exercises the step/slide path through the ECS system wrapper.
    #[test]
    fn character_steps_up_a_low_ledge() {
        let mut world = World::new();
        // Flat ground (top at y = 0).
        let g = world.spawn();
        world.add_component(g, box_collider(50.0, 0.5, 50.0));
        world.add_component(g, Transform::new(Vec3::new(0.0, -0.5, 0.0)));
        // A 0.15-high step whose vertical face is at x = 1.0.
        let s = world.spawn();
        world.add_component(s, box_collider(25.0, 0.075, 50.0));
        world.add_component(s, Transform::new(Vec3::new(26.0, 0.075, 0.0)));

        // Thin character so the low sweep ray can hit the short step.
        let kcc = CharacterController {
            target_velocity: Vec3::new(2.0, 0.0, 0.0),
            is_grounded: true,
            step_height: 0.3,
            ..Default::default()
        };
        let e = world.spawn();
        world.add_component(e, kcc);
        world.add_component(e, box_collider(0.1, 0.9, 0.1));
        world.add_component(e, Transform::new(Vec3::new(0.88, 0.9, 0.0)));
        world.add_component(e, Velocity::default());

        let dt = 0.0125;
        let start_y = 0.9;
        for _ in 0..40 {
            character_controller_system(&world, dt);
        }

        let pos = world.query::<&Transform>().get(e).unwrap().position;
        assert!(pos.is_finite());
        assert!(
            pos.y > start_y + 0.05,
            "character should have stepped up onto the ledge, y {start_y} -> {}",
            pos.y
        );
        assert!(
            pos.x > 1.0,
            "character should have advanced past the step face, x = {}",
            pos.x
        );
    }

    /// Determinism guard: on a scene with no vehicle/character components, both
    /// gameplay systems are strict no-ops, so a plain rigid-body simulation
    /// evolves bit-identically whether or not they run each step (the
    /// determinism oracle scene relies on this).
    #[test]
    fn gameplay_systems_are_noop_without_components() {
        fn run(with_gameplay: bool) -> Vec3 {
            let mut world = World::new();
            world.insert_resource(PhysicsWorld::new());
            // static floor
            let g = world.spawn();
            world.add_component(g, RigidBody::new_static());
            world.add_component(g, box_collider(50.0, 0.5, 50.0));
            world.add_component(g, Transform::new(Vec3::new(0.0, -0.5, 0.0)));
            world.add_component(g, Velocity::default());
            // a plain falling dynamic box
            let mut rb = RigidBody::new(1.0, true);
            let c = box_collider(0.5, 0.5, 0.5);
            rb.update_inertia_from_collider(&c);
            rb.wake_up();
            let b = world.spawn();
            world.add_component(b, rb);
            world.add_component(b, c);
            world.add_component(b, Transform::new(Vec3::new(0.0, 5.0, 0.0)));
            world.add_component(b, Velocity::default());

            let dt = 1.0 / 120.0;
            for _ in 0..120 {
                if with_gameplay {
                    vehicle_controller_system(&world, dt);
                    character_controller_system(&world, dt);
                }
                physics_step_system(&world, dt);
            }
            world.query::<&Transform>().get(b).unwrap().position
        }

        let baseline = run(false);
        let with_systems = run(true);
        assert_eq!(
            baseline, with_systems,
            "gameplay systems must not perturb a plain rigid-body scene"
        );
    }

    /// Track C wiring: vehicle_controller_system reads PhysicsWorld.weather and applies it to
    /// grip. Snow (weather_grip 0.3) must cover markedly less ground than sunny, which exercises
    /// the read-weather → wg → grip chain end to end (every earlier test was Sunny only).
    #[test]
    fn snow_weather_reduces_travel_vs_sunny() {
        use gizmo_physics_rigid::world::Weather;
        fn run(weather: Weather) -> f32 {
            let mut world = World::new();
            let mut pw = PhysicsWorld::new();
            pw.weather = weather;
            world.insert_resource(pw);
            spawn_ground(&mut world);
            let car = spawn_vehicle(&mut world, 1.0);
            let start_z = world.query::<&Transform>().get(car).unwrap().position.z;
            let dt = 1.0 / 120.0;
            for _ in 0..300 {
                vehicle_controller_system(&world, dt);
                physics_step_system(&world, dt);
            }
            let end_z = world.query::<&Transform>().get(car).unwrap().position.z;
            start_z - end_z // ileri (-Z) kat edilen mesafe
        }
        let sunny = run(Weather::Sunny);
        let snow = run(Weather::Snow);
        assert!(sunny > 0.2, "sunny'de araç ilerlemeli, Δ {sunny}");
        assert!(
            snow < sunny * 0.75,
            "kar hava PhysicsWorld'den okunup grip'i düşürmeli: sunny Δ{sunny:.2} vs snow Δ{snow:.2}"
        );
    }

    /// Track C wiring: with NO PhysicsWorld resource, weather is unwrap_or_default() = Sunny →
    /// no panic and the vehicle drives normally (the fallback path).
    #[test]
    fn vehicle_controller_system_ok_without_physics_world_resource() {
        let mut world = World::new();
        spawn_ground(&mut world);
        let car = spawn_vehicle(&mut world, 1.0);
        let dt = 1.0 / 120.0;
        for _ in 0..30 {
            vehicle_controller_system(&world, dt); // yalnız kontrolcü; kuvvetleri Velocity'ye yazar
        }
        let v = world.query::<&Velocity>().get(car).unwrap().linear;
        assert!(
            v.is_finite(),
            "PhysicsWorld'süz kontrolcü sonlu kalmalı, bulundu {v:?}"
        );
    }

    // ================================================================================
    // Broadphase-backed suspension rays (0.10). See `vehicle_controller_system`'s docs
    // for the behaviour contract these pin.
    // ================================================================================

    /// Per-wheel `is_grounded`, read out of the ECS.
    fn grounded_flags(world: &World, car: Entity) -> Vec<bool> {
        let q = world.query::<&VehicleController>();
        q.get(car)
            .unwrap()
            .wheels
            .iter()
            .map(|w| w.is_grounded)
            .collect()
    }

    /// A `Transform` + `Collider` entity with **no** `RigidBody`: present in the ECS, never
    /// synced into the `PhysicsWorld`, and therefore intangible to the solver.
    fn spawn_ecs_only_ground(world: &mut World) -> Entity {
        let e = world.spawn();
        world.add_component(e, box_collider(100.0, 1.0, 100.0));
        world.add_component(e, Transform::new(Vec3::new(0.0, -1.0, 0.0)));
        e
    }

    /// The wheel rays go through the `PhysicsWorld` broadphase, so they see what the solver
    /// simulates — and a floor that is only a `Collider` is simulated, as static geometry.
    ///
    /// The wheels and the chassis agree. They did not: the old system cloned every
    /// `(Transform, Collider)` entity in the ECS for the wheels, which parked on a bare floor
    /// the chassis fell straight through; then the wheels went through the broadphase, which
    /// held no bare collider, and this test pinned them off it. The solver now holds it.
    #[test]
    fn wheels_rest_on_a_collider_only_floor_the_solver_simulates() {
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        spawn_ecs_only_ground(&mut world);
        let car = spawn_vehicle(&mut world, 0.0);

        let dt = 1.0 / 120.0;
        // One step so the physics world is populated (and so the pre-first-step fallback is
        // not what answers): the chassis, and the floor as static geometry.
        physics_step_system(&world, dt);
        assert_eq!(
            world.get_resource::<PhysicsWorld>().unwrap().entities.len(),
            2,
            "the chassis and the Collider-only floor reach the PhysicsWorld"
        );

        vehicle_controller_system(&world, dt);

        assert_eq!(
            grounded_flags(&world, car),
            vec![true; 4],
            "the solver holds the Collider-only floor, so the wheels rest on it too — see \
             vehicle_controller_system's docs"
        );
    }

    /// The control for the test above: the identical scene with a `RigidBody` on the floor
    /// grounds all four wheels. Without this, "no wheel is grounded" could just mean the ray
    /// never reached that far.
    #[test]
    fn wheels_rest_on_rigid_body_ground_through_the_broadphase() {
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        spawn_ground(&mut world); // same geometry, plus RigidBody::new_static() + Velocity
        let car = spawn_vehicle(&mut world, 0.0);

        let dt = 1.0 / 120.0;
        physics_step_system(&world, dt);
        assert_eq!(
            world.get_resource::<PhysicsWorld>().unwrap().entities.len(),
            2,
            "floor + chassis"
        );

        vehicle_controller_system(&world, dt);

        assert_eq!(grounded_flags(&world, car), vec![true; 4]);
    }

    /// **A `PhysicsMaterial` component on the ground is the grip the tyres feel** — on both
    /// paths: the pre-first-step ECS fallback and the broadphase.
    ///
    /// The ground's collider is left at the default material and ICE is given as a component.
    /// Until 2026-11-01 the component was read by nothing, so every wheel reported the collider's
    /// default 0.5 and the car gripped on "ice" like on a mid-range surface.
    #[test]
    fn a_physics_material_component_on_the_ground_reaches_the_wheels_on_both_paths() {
        use gizmo_physics_core::components::PhysicsMaterial;
        let surface = |world: &World, car: Entity| -> Vec<f32> {
            let q = world.query::<&VehicleController>();
            q.get(car)
                .unwrap()
                .wheels
                .iter()
                .map(|w| w.surface_friction)
                .collect()
        };
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        let ground = spawn_ground(&mut world);
        world.add_component(ground, PhysicsMaterial::ICE);
        let car = spawn_vehicle(&mut world, 0.0);
        let ice = PhysicsMaterial::ICE.dynamic_friction;
        assert_ne!(
            ice,
            box_collider(1.0, 1.0, 1.0).material.dynamic_friction,
            "the test needs two different values"
        );

        // First step: the physics world is empty, so this is the ECS fallback.
        vehicle_controller_system(&world, 1.0 / 120.0);
        assert_eq!(
            surface(&world, car),
            vec![ice; 4],
            "fallback path ignored the component"
        );

        // After a step: the broadphase path, reading the world's rebuilt collider.
        physics_step_system(&world, 1.0 / 120.0);
        vehicle_controller_system(&world, 1.0 / 120.0);
        assert_eq!(
            surface(&world, car),
            vec![ice; 4],
            "broadphase path ignored the component"
        );
    }

    /// Before the world's first `physics_step_system` the `PhysicsWorld` holds no bodies at
    /// all, so the system falls back to the ECS scan for that one step. "Spawn a car, read
    /// `is_grounded`, then start stepping" therefore behaves exactly as it did.
    #[test]
    fn first_step_falls_back_to_the_ecs_scan() {
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        spawn_ground(&mut world);
        let car = spawn_vehicle(&mut world, 0.0);

        assert!(
            world
                .get_resource::<PhysicsWorld>()
                .unwrap()
                .entities
                .is_empty(),
            "nothing has been stepped yet"
        );
        vehicle_controller_system(&world, 1.0 / 120.0);

        assert_eq!(
            grounded_flags(&world, car),
            vec![true; 4],
            "the pre-first-step fallback must still find the ground"
        );
    }

    /// Equivalence: on a scene both paths can see in full — every collider belongs to a rigid
    /// body — the broadphase query and the old linear scan produce **bit-identical** vehicle
    /// state and forces. This is what makes the switch safe for every existing scene.
    #[test]
    fn broadphase_and_legacy_scan_produce_identical_vehicle_state() {
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        spawn_ground(&mut world);
        // A kerb to one side and a distant block, so the ray has more than one candidate and
        // the broadphase has something to reject.
        for (x, z, hy) in [(1.6f32, 0.0f32, 0.06f32), (40.0, 40.0, 2.0)] {
            let e = world.spawn();
            world.add_component(e, RigidBody::new_static());
            world.add_component(e, box_collider(0.4, hy, 4.0));
            world.add_component(e, Transform::new(Vec3::new(x, hy, z)));
            world.add_component(e, Velocity::default());
        }
        let car = spawn_vehicle(&mut world, 1.0);

        let dt = 1.0 / 120.0;
        for _ in 0..20 {
            vehicle_controller_system(&world, dt);
            physics_step_system(&world, dt);
        }

        // Freeze the inputs both paths will be handed.
        let transform = *world.query::<&Transform>().get(car).unwrap();
        let rb0 = *world.query::<&RigidBody>().get(car).unwrap();
        let vel0 = *world.query::<&Velocity>().get(car).unwrap();
        let handle = gizmo_physics_core::BodyHandle::from_id(car.id());

        let colliders = gather_colliders(&world);
        let phys = world.get_resource::<PhysicsWorld>().unwrap();
        assert_eq!(
            colliders.len(),
            phys.entities.len(),
            "this scene must be fully visible to both paths for the comparison to mean anything"
        );

        let mut legacy = (make_vehicle(), rb0, vel0);
        let mut queried = (make_vehicle(), rb0, vel0);
        for v in [&mut legacy.0, &mut queried.0] {
            v.throttle_input = 0.7;
            v.steering_input = 0.35;
        }

        update_vehicle(
            handle,
            &mut legacy.0,
            &mut legacy.1,
            &transform,
            &mut legacy.2,
            &colliders,
            1.0,
            dt,
        );
        update_vehicle_with_query(
            handle,
            &mut queried.0,
            &mut queried.1,
            &transform,
            &mut queried.2,
            &*phys,
            1.0,
            dt,
        );

        for (i, (a, b)) in legacy
            .0
            .wheels
            .iter()
            .zip(queried.0.wheels.iter())
            .enumerate()
        {
            assert_eq!(a.is_grounded, b.is_grounded, "wheel {i} is_grounded");
            assert_eq!(
                a.suspension_length, b.suspension_length,
                "wheel {i} suspension_length"
            );
            assert_eq!(
                a.suspension_force, b.suspension_force,
                "wheel {i} suspension_force"
            );
            assert_eq!(
                a.surface_friction, b.surface_friction,
                "wheel {i} surface_friction"
            );
            assert_eq!(
                a.angular_velocity, b.angular_velocity,
                "wheel {i} angular_velocity"
            );
            let (ha, hb) = (a.ground_hit.as_ref(), b.ground_hit.as_ref());
            assert_eq!(
                ha.map(|h| h.entity),
                hb.map(|h| h.entity),
                "wheel {i} hit entity"
            );
            assert_eq!(
                ha.map(|h| h.distance),
                hb.map(|h| h.distance),
                "wheel {i} hit distance"
            );
            assert_eq!(
                ha.map(|h| h.normal),
                hb.map(|h| h.normal),
                "wheel {i} hit normal"
            );
        }
        assert_eq!(
            legacy.2.linear, queried.2.linear,
            "resulting linear velocity"
        );
        assert_eq!(
            legacy.2.angular, queried.2.angular,
            "resulting angular velocity"
        );
        assert!(
            legacy.0.wheels.iter().any(|w| w.is_grounded),
            "the comparison is vacuous if no wheel touched anything"
        );
    }

    /// The measurement behind the change. `#[ignore]`d — it is a cost report, not a gate.
    ///
    /// ```text
    /// cargo test -p gizmo-physics-dynamics --release wheel_query_cost -- --ignored --nocapture
    /// ```
    ///
    /// Reports, for a scene of a few thousand static bodies:
    ///   * `Collider` clones per step — the `gather_colliders` snapshot the old path rebuilt
    ///     every step, and which the new path does not build at all;
    ///   * colliders *visited* per step — 4 wheels × every body, versus the broadphase
    ///     candidate set the BVH hands back for the same four rays;
    ///   * wall time for `vehicle_controller_system` over N steps, both ways.
    ///
    /// Measured 2026-08-09, `--release`, 4 098 colliders, one vehicle:
    ///
    /// ```text
    /// Collider clones per step   : linear scan    4098   broadphase       0
    /// colliders visited per step : linear scan   16392   broadphase       8  (4 rays)
    /// vehicle_controller_system  : linear scan   0.434 ms/step   broadphase 0.002 ms/step  (212x)
    /// ```
    #[test]
    #[ignore = "measurement, not a gate — run with --ignored --nocapture"]
    fn wheel_query_cost_scan_vs_broadphase() {
        use std::time::Instant;

        const BODIES: usize = 4_000;
        const STEPS: usize = 100;

        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        spawn_ground(&mut world);
        // A grid of static blocks well away from the car, standing in for city geometry.
        let side = (BODIES as f32).sqrt().ceil() as i32;
        for i in 0..side {
            for j in 0..side {
                let e = world.spawn();
                world.add_component(e, RigidBody::new_static());
                world.add_component(e, box_collider(0.4, 0.4, 0.4));
                world.add_component(
                    e,
                    Transform::new(Vec3::new(20.0 + i as f32 * 3.0, 0.4, 20.0 + j as f32 * 3.0)),
                );
                world.add_component(e, Velocity::default());
            }
        }
        let car = spawn_vehicle(&mut world, 1.0);

        let dt = 1.0 / 120.0;
        physics_step_system(&world, dt); // populate the PhysicsWorld

        let n_colliders = gather_colliders(&world).len();

        // --- counts -----------------------------------------------------------------
        // Reconstruct the four suspension rays and ask the broadphase what it would return.
        let (candidates, ray_count) = {
            let transform = *world.query::<&Transform>().get(car).unwrap();
            let q = world.query::<&VehicleController>();
            let vc = q.get(car).unwrap();
            let phys = world.get_resource::<PhysicsWorld>().unwrap();
            let mut total = 0usize;
            for w in &vc.wheels {
                let attach =
                    transform.position + transform.rotation.mul_vec3(w.attachment_local_pos);
                let dir = transform.rotation.mul_vec3(w.direction_local).normalize();
                let start = attach - dir * 0.5;
                let max = w.suspension_rest_length + w.radius + w.suspension_max_travel + 0.5;
                total += phys.spatial_hash.query_ray(start, dir, max).len();
            }
            (total, vc.wheels.len())
        };

        // --- timing -----------------------------------------------------------------
        let t0 = Instant::now();
        for _ in 0..STEPS {
            vehicle_controller_system(&world, dt);
        }
        let broadphase_time = t0.elapsed();

        // The old path, reproduced exactly: rebuild the owned snapshot every step, then scan
        // it once per wheel.
        let transform = *world.query::<&Transform>().get(car).unwrap();
        let rb0 = *world.query::<&RigidBody>().get(car).unwrap();
        let vel0 = *world.query::<&Velocity>().get(car).unwrap();
        let handle = gizmo_physics_core::BodyHandle::from_id(car.id());
        let t0 = Instant::now();
        for _ in 0..STEPS {
            let colliders = gather_colliders(&world);
            let (mut vc, mut rb, mut vel) = (make_vehicle(), rb0, vel0);
            vc.throttle_input = 1.0;
            update_vehicle(
                handle, &mut vc, &mut rb, &transform, &mut vel, &colliders, 1.0, dt,
            );
        }
        let scan_time = t0.elapsed();

        println!("\n--- wheel suspension query, {n_colliders} colliders, {STEPS} steps ---");
        println!("Collider clones per step   : linear scan {n_colliders:>7}   broadphase       0");
        println!(
            "colliders visited per step : linear scan {:>7}   broadphase {candidates:>7}  ({ray_count} rays)",
            n_colliders * ray_count
        );
        println!(
            "vehicle_controller_system  : linear scan {:>7.3} ms/step   broadphase {:>7.3} ms/step   speedup {:.1}x",
            scan_time.as_secs_f64() * 1e3 / STEPS as f64,
            broadphase_time.as_secs_f64() * 1e3 / STEPS as f64,
            scan_time.as_secs_f64() / broadphase_time.as_secs_f64().max(f64::EPSILON),
        );

        assert!(
            candidates * 50 < n_colliders * ray_count,
            "the broadphase should visit orders of magnitude fewer colliders: \
             {candidates} vs {}",
            n_colliders * ray_count
        );
    }

    // ── Hit detection ───────────────────────────────────────────────────────────────────────

    use super::{fighter_frame_system, hit_detection_system};
    use gizmo_core::component::Parent;
    use gizmo_core::event::Events;
    use gizmo_physics_core::components::fighter::{CombatMove, FighterController, FrameData};
    use gizmo_physics_core::components::{HitEvent, Hitbox, Hurtbox};

    const DT: f32 = 1.0 / 60.0;

    /// A 2/2/1 move: five frames long, hitting on the third and fourth.
    fn jab() -> CombatMove {
        let mut fd = FrameData::default();
        fd.startup = 2;
        fd.active = 2;
        fd.recovery = 1;
        fd.damage = 8.0;
        fd.hitstun = 20;
        fd.hitstop = 5;
        let mut m = CombatMove::default();
        m.name = "Jab".to_string();
        m.frame_data = fd;
        m
    }

    /// Two fighters a metre apart, the attacker's fist parented to it and reaching the defender's
    /// torso. Returns `(world, attacker, fist, defender)`.
    fn versus() -> (World, Entity, Entity, Entity) {
        let mut world = World::new();
        world.insert_resource(Events::<HitEvent>::new());

        let attacker = world.spawn();
        world.add_component(attacker, Transform::new(Vec3::ZERO));
        world.add_component(attacker, FighterController::new(1));

        // The fist: a child, so the pose has to be composed through the parent link.
        let fist = world.spawn();
        world.add_component(fist, Transform::new(Vec3::new(0.0, 0.0, -0.8)));
        world.add_component(fist, Parent(attacker));
        world.add_component(fist, Hitbox::new(Vec3::splat(0.2), 99.0));

        let defender = world.spawn();
        world.add_component(defender, Transform::new(Vec3::new(0.0, 0.0, -1.0)));
        world.add_component(defender, FighterController::new(2));
        world.add_component(defender, Hurtbox::new(Vec3::new(0.3, 0.5, 0.3)));

        (world, attacker, fist, defender)
    }

    /// Runs one fixed frame of the fight: clock, then hit detection, then the event swap an app
    /// does at the end of a frame. Returns what was reported this frame.
    fn fight_frame(world: &mut World) -> Vec<HitEvent> {
        fighter_frame_system(world, DT);
        hit_detection_system(world, DT);
        let mut queue = world
            .get_resource_mut::<Events<HitEvent>>()
            .expect("the queue is a resource");
        queue.update();
        queue.iter().cloned().collect()
    }

    fn start(world: &mut World, fighter: Entity, m: CombatMove) {
        let mut controllers = world.query_mut::<&mut FighterController>();
        controllers.get_mut(fighter).expect("fighter").start_move(m);
    }

    /// A fighter that is a rigid body under a group is where its `Transform` says, whatever the
    /// group: a body's `Transform` is its world pose (docs/ENGINE.md §3 item 7). The fist was
    /// composed with the group too, and swung ten metres from the fighter it hangs under.
    #[test]
    fn a_body_fighter_under_a_group_hits_where_it_stands() {
        let (mut world, attacker, _fist, _defender) = versus();
        let group = world.spawn();
        world.add_component(group, Transform::new(Vec3::new(10.0, 0.0, 0.0)));
        world.add_component(attacker, Parent(group));
        world.add_component(attacker, RigidBody::new(70.0, true));
        start(&mut world, attacker, jab());
        fight_frame(&mut world);
        assert_eq!(
            fight_frame(&mut world).len(),
            1,
            "the fist reaches the defender a metre in front of the fighter"
        );
    }

    /// **A move connects once, on the frames it is meant to.**
    ///
    /// The whole chain in one test: the clock advances the move, the active window drives the
    /// fist's `Hitbox::active`, the boxes overlap, and one `HitEvent` comes out — one, not one per
    /// active frame, and not on the startup or recovery frames.
    #[test]
    fn a_move_reports_one_hit_on_its_active_frames() {
        let (mut world, attacker, _fist, _defender) = versus();
        start(&mut world, attacker, jab());

        let mut reported: Vec<(u32, usize)> = Vec::new();
        for frame in 1..=6u32 {
            let hits = fight_frame(&mut world);
            if !hits.is_empty() {
                reported.push((frame, hits.len()));
            }
        }

        assert_eq!(
            reported,
            vec![(2, 1)],
            "a 2/2/1 jab must connect exactly once, on the first frame of its active window — \
             two entries here is a hit reported once per active frame"
        );

        let hit = {
            // Re-run to inspect the payload: same setup, stopped on the frame that connects.
            let (mut world, attacker, fist, defender) = versus();
            start(&mut world, attacker, jab());
            fight_frame(&mut world);
            let hits = fight_frame(&mut world);
            assert_eq!(hits.len(), 1);
            let hit = hits[0].clone();
            assert_eq!((hit.attacker, hit.attacker_hitbox), (attacker, fist));
            assert_eq!((hit.victim, hit.victim_hurtbox), (defender, defender));
            hit
        };
        assert_eq!(hit.move_name, "Jab");
        assert_eq!(
            hit.damage, 8.0,
            "the MOVE's damage scaled by the region's multiplier — not the hitbox's own 99, which \
             is for a hit volume with no fighter behind it"
        );
        assert_eq!((hit.hitstun, hit.hitstop), (20, 5));
    }

    /// A weak point multiplies the move's damage; the engine reports the product and applies
    /// nothing.
    #[test]
    fn the_hurtbox_multiplier_scales_the_reported_damage() {
        let (mut world, attacker, _fist, defender) = versus();
        {
            let mut hurtboxes = world.query_mut::<&mut Hurtbox>();
            hurtboxes
                .get_mut(defender)
                .expect("hurtbox")
                .damage_multiplier = 1.5;
        }
        start(&mut world, attacker, jab());

        fight_frame(&mut world);
        let hits = fight_frame(&mut world);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].damage, 12.0, "8 damage on a 1.5× weak point");

        // And the health is untouched: reporting is not applying.
        let health = world
            .query::<&FighterController>()
            .get(defender)
            .expect("defender")
            .health;
        assert_eq!(
            health, 100.0,
            "the engine reports hits, the game spends them"
        );
    }

    /// **A hitbox tagged with a move's name goes live only for that move**, which is what keeps a
    /// fighter's jab box out of its kick. An untagged box belongs to every move.
    #[test]
    fn a_tagged_hitbox_only_goes_live_for_its_own_move() {
        let (mut world, attacker, fist, _defender) = versus();
        {
            let mut hitboxes = world.query_mut::<&mut Hitbox>();
            hitboxes.get_mut(fist).expect("fist").move_name = Some("Roundhouse".to_string());
        }
        start(&mut world, attacker, jab());

        let mut hits = 0;
        for _ in 0..6 {
            hits += fight_frame(&mut world).len();
        }
        assert_eq!(hits, 0, "the jab must not swing the kick's hitbox");

        // The same box, with the move it belongs to, does connect.
        let mut roundhouse = jab();
        roundhouse.name = "Roundhouse".to_string();
        start(&mut world, attacker, roundhouse);
        let mut hits = 0;
        for _ in 0..6 {
            hits += fight_frame(&mut world).len();
        }
        assert_eq!(hits, 1, "its own move swings it");
    }

    /// Nobody punches themselves: a hurtbox under the attacker is not a target.
    #[test]
    fn a_fighter_cannot_hit_its_own_hurtbox() {
        let (mut world, attacker, _fist, defender) = versus();
        // Give the attacker a hurtbox of its own, right where its fist is.
        {
            let e = world.live(attacker).expect("attacker");
            world.add_component(e, Hurtbox::new(Vec3::splat(0.6)));
        }
        // And move the defender out of reach so only the self-hit could report.
        {
            let mut transforms = world.query_mut::<&mut Transform>();
            transforms.get_mut(defender).expect("defender").position = Vec3::new(0.0, 0.0, -50.0);
        }
        start(&mut world, attacker, jab());

        let mut hits = 0;
        for _ in 0..6 {
            hits += fight_frame(&mut world).len();
        }
        assert_eq!(hits, 0, "the attacker's own hurtbox is not a target");
    }

    /// A second move connects again — the once-per-move record is cleared when the move ends, not
    /// kept for the life of the fighter.
    #[test]
    fn the_next_move_can_hit_the_same_victim_again() {
        let (mut world, attacker, _fist, _defender) = versus();

        let mut total = 0;
        for _ in 0..3 {
            start(&mut world, attacker, jab());
            for _ in 0..6 {
                total += fight_frame(&mut world).len();
            }
        }
        assert_eq!(total, 3, "three jabs, three hits");
    }

    /// A move connects once with a *victim*, not with an id: an entity born mid-swing on a dead
    /// victim's id is somebody else, and it gets hit.
    #[test]
    fn a_new_victim_on_a_dead_ones_id_is_not_immune() {
        let (mut world, attacker, _fist, defender) = versus();
        let mut long = jab();
        long.frame_data.active = 20;
        long.frame_data.hitstop = 0;
        start(&mut world, attacker, long);
        let mut first = 0;
        for _ in 0..8 {
            first += fight_frame(&mut world).len();
            if first > 0 {
                break;
            }
        }
        assert_eq!(first, 1, "the setup: the swing connected");

        let dead = world.live(defender).expect("the victim");
        world.despawn(dead);
        let reborn = (0..64)
            .map(|_| world.spawn())
            .find(|e| e.id() == defender.id())
            .expect("the id came back");
        world.add_component(reborn, Transform::new(Vec3::new(0.0, 0.0, -1.0)));
        world.add_component(reborn, FighterController::new(3));
        world.add_component(reborn, Hurtbox::new(Vec3::new(0.3, 0.5, 0.3)));

        let hits = fight_frame(&mut world);
        assert_eq!(
            hits.len(),
            1,
            "the newcomer was immune because of who had its id before"
        );
        assert_eq!(hits[0].victim, reborn);
        assert!(
            fight_frame(&mut world).is_empty(),
            "and it too is hit only once"
        );
    }

    /// A box with no fighter — a thrown stone — is live while its flag is on: it reports a victim
    /// once, not once per frame, says nothing while off, and reports again once switched back on.
    /// Until 2026-12-20 it was skipped and never reported at all.
    #[test]
    fn a_box_with_no_fighter_reports_each_victim_once_while_it_is_on() {
        let mut world = World::new();
        world.insert_resource(Events::<HitEvent>::new());
        let stone = world.spawn();
        world.add_component(stone, Transform::new(Vec3::new(0.0, 1.0, 0.0)));
        let mut hitbox = Hitbox::new(Vec3::splat(0.1), 25.0);
        hitbox.move_name = Some("Stone".into());
        world.add_component(stone, hitbox);
        let guard = world.spawn();
        world.add_component(guard, Transform::new(Vec3::new(0.0, 1.0, 0.2)));
        world.add_component(guard, Hurtbox::new(Vec3::new(0.3, 0.9, 0.3)));

        let first = fight_frame(&mut world);
        assert_eq!(first.len(), 1, "the stone strikes the guard it is in");
        let hit = &first[0];
        assert_eq!(
            (hit.attacker, hit.attacker_hitbox, hit.victim),
            (stone, stone, guard)
        );
        assert_eq!((hit.damage, hit.move_name.as_str()), (25.0, "Stone"));
        assert!(
            fight_frame(&mut world).is_empty(),
            "once, not once per frame"
        );

        let set_active = |world: &mut World, on: bool| {
            world
                .query_mut::<&mut Hitbox>()
                .get_mut(stone)
                .expect("hitbox")
                .active = on;
        };
        set_active(&mut world, false);
        assert!(
            fight_frame(&mut world).is_empty(),
            "off, it reports nothing"
        );
        set_active(&mut world, true);
        assert_eq!(
            fight_frame(&mut world).len(),
            1,
            "switched on again, it strikes again"
        );
    }

    /// A lone box does not strike the body it is part of: a swing box on a character's model,
    /// whose hurtbox is on the same model — or on a part of it.
    #[test]
    fn a_box_with_no_fighter_spares_its_own_body() {
        let mut world = World::new();
        world.insert_resource(Events::<HitEvent>::new());
        let body = world.spawn();
        world.add_component(body, Transform::new(Vec3::ZERO));
        world.add_component(body, Hurtbox::new(Vec3::new(0.3, 0.9, 0.3)));
        world.add_component(body, Hitbox::new(Vec3::splat(0.5), 10.0));
        let arm = world.spawn();
        world.add_component(arm, Transform::new(Vec3::new(0.0, 0.0, 0.4)));
        world.add_component(arm, Parent(body));
        world.add_component(arm, Hitbox::new(Vec3::splat(0.3), 10.0));
        assert!(
            fight_frame(&mut world).is_empty(),
            "nobody strikes themselves"
        );

        let other = world.spawn();
        world.add_component(other, Transform::new(Vec3::new(0.0, 0.0, 0.8)));
        world.add_component(other, Hurtbox::new(Vec3::new(0.3, 0.9, 0.3)));
        let hits = fight_frame(&mut world);
        assert_eq!(hits.len(), 2, "both boxes reach the one in front");
        assert!(hits.iter().all(|h| h.victim == other));
    }
}
