use crate::coupling::{RigidImpulse, RigidReaction};
use crate::{cloth::Cloth, rope::Rope, SoftBodyMesh};
use gizmo_core::world::World;
use gizmo_core::Entity;
use gizmo_math::Vec3;
use gizmo_physics_core::{BodyHandle, Collider, Transform};

/// The soft-body integrators blow up at a large `dt` (a frame spike or hitch), from the FEM
/// stability limit plus XPBD over-prediction. Clamp the step to this upper bound.
const MAX_SOFT_DT: f32 = 1.0 / 30.0;

/// Steps every [`SoftBodyMesh`] in the world by `dt` seconds under `gravity`,
/// resolving collisions against all rigid colliders present in the world.
///
/// The timestep is clamped to a stable upper bound to keep the FEM integrator
/// stable across frame hitches.
///
/// # Two-way coupling
///
/// With the `rigid-coupling` feature (on by default) the exchange runs **both ways**: the
/// mass properties and velocities of the rigid bodies behind the colliders are read first
/// (`collect_rigid_reactions`), so each node solves a genuine two-body impulse instead of
/// bouncing off an assumed-immovable wall, and the equal-and-opposite half is then spent on
/// the bodies (`apply_reaction_impulses`). Static and kinematic bodies are never pushed; a
/// sleeping dynamic body that *is* pushed is woken, or the integrator would skip it and
/// swallow the impulse.
///
/// The impulse lands in `Velocity` and is integrated by the **next** `physics_step_system`,
/// because the facade runs the rigid step before this one. That one-frame latency is the same
/// one every other velocity write between steps has.
///
/// Without the feature the driver is byte-for-byte the old one-way version: the reaction
/// table is empty, every collider is immovable and the impulses are discarded.
#[tracing::instrument(skip_all, name = "soft_body_step_system")]
pub fn soft_body_step_system(world: &World, dt: f32, gravity: Vec3) {
    let dt = dt.min(MAX_SOFT_DT);
    // 1. Collect all rigid colliders for collision resolution
    let rigid_colliders = collect_rigid_colliders(world);

    // 2. …and what the bodies behind them are made of, so the response can be two-sided.
    #[cfg(feature = "rigid-coupling")]
    let reactions = collect_rigid_reactions(world);
    #[cfg(not(feature = "rigid-coupling"))]
    let reactions: Vec<(BodyHandle, RigidReaction)> = Vec::new();

    // 3. Query and step all SoftBodyMesh components
    let mut impulses: Vec<RigidImpulse> = Vec::new();
    {
        // SAFETY: a scheduled system; the scheduler guarantees no other system holds a conflicting
        // view of SoftBodyMesh while this one runs, which is the invariant `query_unchecked` asks
        // the caller to supply in exchange for skipping the runtime borrow check.
        let mut q = unsafe { world.query_unchecked::<&mut SoftBodyMesh>() };
        let mut bodies: Vec<_> = q.iter_mut().collect();
        // As many sub-steps as the stiffest body needs to stay stable — see `stable_substeps`;
        // one step of the frame's `dt` exploded a dropped block at any stiffness worth calling a
        // solid. All bodies take the same sub-steps, interleaved, so that after each one the
        // bodies can be kept out of each other (`resolve_soft_contacts`): a jelly dropped on a
        // jelly fell through it.
        let n = bodies
            .iter()
            .map(|b| b.stable_substeps(dt))
            .max()
            .unwrap_or(1);
        let sub = dt / n as f32;
        // Each body's surface, found once for the frame's sub-steps (`resolve_soft_contacts_with`).
        let faces: Vec<Vec<[u32; 3]>> = if bodies.len() > 1 {
            bodies
                .iter()
                .map(|b| crate::soft_contact::surface_faces(b))
                .collect()
        } else {
            Vec::new()
        };
        for _ in 0..n {
            for body in bodies.iter_mut() {
                body.step_coupled(sub, gravity, &rigid_colliders, &reactions, &mut impulses);
            }
            if bodies.len() > 1 {
                let mut views: Vec<&mut SoftBodyMesh> =
                    bodies.iter_mut().map(|b| &mut **b).collect();
                crate::soft_contact::resolve_soft_contacts_with(&mut views, &faces);
            }
        }
    }

    // 4. Pay the rigid bodies back. This is the half that did not exist: the response
    //    computed an impulse and threw it away, so a soft body could not shove a light crate.
    #[cfg(feature = "rigid-coupling")]
    apply_reaction_impulses(world, &impulses);
    #[cfg(not(feature = "rigid-coupling"))]
    debug_assert!(
        impulses.is_empty(),
        "an empty reaction table can only produce immovable contacts"
    );
}

/// Every entity carrying both a `Transform` and a `Collider`, as the soft solvers want them:
/// the same list `soft_body_step_system` and `cloth_step_system` both sweep against.
///
/// Panic guard: an entity may have been despawned between the query and `get_entity` (a race or
/// an inconsistency) → rather than unwrapping, that collider is silently skipped.
fn collect_rigid_colliders(world: &World) -> Vec<(BodyHandle, Transform, Collider)> {
    let mut rigid_colliders = Vec::new();
    {
        let q = world.query::<(Entity, &Transform, &Collider)>();
        for (e, trans, col) in q.iter() {
            if let Some(entity) = world.live(e) {
                // Bridge: ECS entity -> opaque physics BodyHandle (id only).
                rigid_colliders.push((BodyHandle::from_id(entity.id()), *trans, col.clone()));
            }
        }
    }
    rigid_colliders
}

/// Reads the mass properties and current velocity of every rigid body that a soft-body node
/// could actually push, keyed by the same [`BodyHandle`] `collect_rigid_colliders` uses.
///
/// **Static bodies are deliberately omitted.** A missing entry resolves to
/// [`RigidReaction::IMMOVABLE`], which is both the physically right answer for them and the
/// value that makes the node response take its bit-for-bit legacy branch — so level geometry
/// behaves exactly as it did before coupling existed, with no float drift.
///
/// Kinematic bodies *are* included, with zero inverse mass but their real velocity: they
/// cannot be pushed, but a moving platform now kicks a node it sweeps into, where before
/// every collider was assumed to be at rest.
#[cfg(feature = "rigid-coupling")]
pub fn collect_rigid_reactions(world: &World) -> Vec<(BodyHandle, RigidReaction)> {
    use gizmo_physics_rigid::components::{RigidBody, Velocity};

    let mut out = Vec::new();
    {
        let q = world.query::<(Entity, &RigidBody, &Velocity, &Transform)>();
        for (e, rb, vel, trans) in q.iter() {
            if rb.is_static() {
                continue;
            }
            let Some(entity) = world.live(e) else {
                continue;
            };
            out.push((
                BodyHandle::from_id(entity.id()),
                RigidReaction::new(
                    rb.inv_mass(),
                    rb.inv_world_inertia_tensor(trans.rotation),
                    // The lever arms are measured about the CENTRE OF MASS, not the transform
                    // origin; the two agree only while the body's COM offset is zero.
                    trans.position + trans.rotation * rb.center_of_mass,
                    vel.linear,
                    vel.angular,
                ),
            ));
        }
    }
    out
}

/// Spends the reactions the soft bodies owe: `v += inv_mass · linear`,
/// `ω += I⁻¹ · angular`.
///
/// Two guards, both load-bearing:
///
/// * **Non-dynamic bodies are skipped.** `inv_mass()` and `inv_world_inertia_tensor()` are
///   already zero for them so the arithmetic would be a no-op, but skipping outright keeps a
///   static or kinematic body from being woken by a push that cannot move it. (The solver
///   also withholds the impulse at the source — see [`RigidReaction::can_react`] — so this is
///   the second of two locks on "static/kinematic bodies are never pushed".)
///
/// * **A body that is pushed is WOKEN.** A sleeping body is skipped by both integration
///   stages and its island is not even solved, so the velocity would sit in the component
///   unspent and move nothing — the exact bug `physics_explosion_system` was fixed for. The
///   wake is scoped the same way it is there: only bodies the impulse actually MOVES
///   (non-zero Δv or Δω), never a body that merely appeared in the list.
#[cfg(feature = "rigid-coupling")]
pub fn apply_reaction_impulses(world: &World, impulses: &[RigidImpulse]) {
    use gizmo_physics_rigid::components::{RigidBody, Velocity};

    if impulses.is_empty() {
        return;
    }

    // SAFETY: scheduled system; the scheduler guarantees disjoint mutable access, and the
    // collider/reaction queries above have already been dropped.
    let mut q = unsafe {
        world.query_unchecked::<(
            gizmo_core::Entity,
            &mut RigidBody,
            &Transform,
            &mut Velocity,
        )>()
    };
    {
        let q = &mut q;
        for (entity, mut rb, trans, mut vel) in q.iter_mut() {
            if !rb.is_dynamic() {
                continue;
            }
            let handle = BodyHandle::from_id(entity.id());
            let Some(impulse) = impulses.iter().find(|i| i.body == handle) else {
                continue;
            };

            let delta_v = impulse.linear * rb.inv_mass();
            let delta_w = rb.inv_world_inertia_tensor(trans.rotation) * impulse.angular;
            if delta_v == Vec3::ZERO && delta_w == Vec3::ZERO {
                continue;
            }

            vel.linear += delta_v;
            vel.angular += delta_w;
            rb.wake_up();
        }
    }
}

/// Steps every [`Cloth`] in the world by `dt` seconds under `gravity` using a fixed
/// number of XPBD sub-steps. The timestep is clamped to a stable upper bound.
///
/// Two-way, like [`SoftBodyMesh`] (with the `rigid-coupling` feature): the cloth is resolved
/// against each body's motion and the bodies it pushes are paid back
/// ([`Cloth::step_coupled`]).
#[tracing::instrument(skip_all, name = "cloth_step_system")]
pub fn cloth_step_system(world: &World, dt: f32, gravity: Vec3) {
    let dt = dt.min(MAX_SOFT_DT);
    // Determine a fixed number of XPBD substeps for stability
    let sub_steps = 10;

    // Collect rigid colliders so the cloth drapes over them (not just the floor).
    let rigid_colliders = collect_rigid_colliders(world);

    // …and, like the soft bodies, what the bodies behind them are made of, so the cloth pushes
    // back (a hammock holds a ball; it used to part around it).
    #[cfg(feature = "rigid-coupling")]
    let reactions = collect_rigid_reactions(world);
    #[cfg(not(feature = "rigid-coupling"))]
    let reactions: Vec<(BodyHandle, RigidReaction)> = Vec::new();
    let mut impulses: Vec<RigidImpulse> = Vec::new();

    {
        // SAFETY: scheduled system, exclusive view of Cloth — see `soft_body_step_system` above.
        let mut q = unsafe { world.query_unchecked::<&mut Cloth>() };
        for mut cloth in q.iter_mut() {
            cloth.step_coupled(
                dt,
                gravity,
                sub_steps,
                &rigid_colliders,
                &reactions,
                &mut impulses,
            );
        }
    }
    #[cfg(feature = "rigid-coupling")]
    apply_reaction_impulses(world, &impulses);
}

/// Steps every [`Rope`] in the world by `dt` seconds under `gravity`, keeping it out of the
/// world's colliders ([`Rope::step_with_colliders`]; it used to know only the floor).
/// The timestep is clamped to a stable upper bound.
#[tracing::instrument(skip_all, name = "rope_step_system")]
pub fn rope_step_system(world: &World, dt: f32, gravity: Vec3) {
    let dt = dt.min(MAX_SOFT_DT);
    {
        // SAFETY: scheduled system, exclusive view of Rope — see `soft_body_step_system` above.
        let mut q = unsafe { world.query_unchecked::<&mut Rope>() };
        let colliders = collect_rigid_colliders(world);
        for mut rope in q.iter_mut() {
            rope.step_with_colliders(dt, gravity, &colliders);
        }
    }
}
