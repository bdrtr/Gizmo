//! `physics::` — push bodies, give entities bodies and colliders, ask where the ground is, and read
//! what touched what.
//!
//! ```rhai
//! physics::add_rigidbody(id, 2.0, true);
//! physics::add_box_collider(id, 0.5, 0.5, 0.5);
//! physics::apply_impulse(id, 0, 5, 0);
//! for ev in physics::triggers() {
//!     if ev.status == "enter" && ev.trigger_id == id { this.collected += 1; }
//! }
//! let floor = physics::ground_at(x, z);   // a height, or () over nothing
//! ```

use crate::api_entity::xyz;
use crate::call::{add, frame, id, map, num, world, Outcome};
use crate::commands::{CommandQueue, ScriptCommand};
use gizmo_core::World;
use gizmo_physics_core::collision::CollisionEventType;
use rhai::{Array, Dynamic, Module, FLOAT, INT};
use std::sync::Arc;

/// The lower bound on a collider dimension. Negative, NaN, infinite or zero values coming from a
/// script (a typo) are clamped to it, so they cannot produce a degenerate AABB or a NaN in GJK.
const MIN_COLLIDER_DIM: f32 = 1e-4;

/// How far above the query point the ground probe starts. High enough to clear any level geometry
/// the engine is used for, and finite so the raycast has a bound.
const GROUND_PROBE_HEIGHT: f32 = 10_000.0;

/// Makes a collider dimension safe: anything not finite and positive is pulled to a small
/// positive extent. `NaN`, `-inf`, `inf`, negative and zero all fall to `MIN_COLLIDER_DIM` in one
/// branch.
fn sanitize_dim(v: f32) -> f32 {
    if v.is_finite() && v > MIN_COLLIDER_DIM {
        v
    } else {
        MIN_COLLIDER_DIM
    }
}

/// The `physics` module.
pub(crate) fn module(queue: &Arc<CommandQueue>) -> Module {
    let mut m = Module::new();
    let q = queue.clone();
    add(
        &mut m,
        "apply_force",
        move |e: INT, x: Dynamic, y: Dynamic, z: Dynamic| -> Outcome<()> {
            const CALL: &str = "physics::apply_force";
            q.push(ScriptCommand::ApplyForce(
                id(CALL, e)?,
                xyz(CALL, &x, &y, &z)?,
            ));
            Ok(())
        },
    );
    let q = queue.clone();
    add(
        &mut m,
        "apply_impulse",
        move |e: INT, x: Dynamic, y: Dynamic, z: Dynamic| -> Outcome<()> {
            const CALL: &str = "physics::apply_impulse";
            q.push(ScriptCommand::ApplyImpulse(
                id(CALL, e)?,
                xyz(CALL, &x, &y, &z)?,
            ));
            Ok(())
        },
    );
    // Contact friction and restitution live on the collider's material, not the body: that is
    // `set_material`.
    let q = queue.clone();
    add(
        &mut m,
        "add_rigidbody",
        move |e: INT, mass: Dynamic, use_gravity: bool| -> Outcome<()> {
            const CALL: &str = "physics::add_rigidbody";
            q.push(ScriptCommand::AddRigidBody {
                id: id(CALL, e)?,
                mass: num(CALL, &mass)?,
                use_gravity,
            });
            Ok(())
        },
    );
    let q = queue.clone();
    add(
        &mut m,
        "add_box_collider",
        move |e: INT, hx: Dynamic, hy: Dynamic, hz: Dynamic| -> Outcome<()> {
            const CALL: &str = "physics::add_box_collider";
            let half = xyz(CALL, &hx, &hy, &hz)?;
            q.push(ScriptCommand::AddBoxCollider {
                id: id(CALL, e)?,
                hx: sanitize_dim(half.x),
                hy: sanitize_dim(half.y),
                hz: sanitize_dim(half.z),
            });
            Ok(())
        },
    );
    let q = queue.clone();
    add(
        &mut m,
        "add_sphere_collider",
        move |e: INT, radius: Dynamic| -> Outcome<()> {
            const CALL: &str = "physics::add_sphere_collider";
            q.push(ScriptCommand::AddSphereCollider {
                id: id(CALL, e)?,
                radius: sanitize_dim(num(CALL, &radius)?),
            });
            Ok(())
        },
    );
    // Out-of-range values are clamped where the command is applied; a NaN drops it at the queue.
    let q = queue.clone();
    add(
        &mut m,
        "set_material",
        move |e: INT, friction: Dynamic, restitution: Dynamic| -> Outcome<()> {
            const CALL: &str = "physics::set_material";
            q.push(ScriptCommand::SetColliderMaterial {
                id: id(CALL, e)?,
                friction: num(CALL, &friction)?,
                restitution: num(CALL, &restitution)?,
            });
            Ok(())
        },
    );

    // The height of whatever is under (x, z), straight down from well above the world: `()` over
    // nothing at all, rather than 0.0 — a floor at height zero and no floor are different
    // answers, and a script that cannot tell them apart will place something on a floor that is
    // not there.
    add(
        &mut m,
        "ground_at",
        |x: Dynamic, z: Dynamic| -> Outcome<Dynamic> {
            const CALL: &str = "physics::ground_at";
            let (x, z) = (num(CALL, &x)?, num(CALL, &z)?);
            world(CALL, |w| ground_at(w, x, z))
        },
    );

    // The events of every physics step since the scripts last ran, each once — the same list for
    // the frame's `on_update` and every per-entity hook after it.
    add(&mut m, "triggers", || -> Outcome<Array> {
        frame("physics::triggers", |f| f.triggers.clone())
    });
    add(&mut m, "collisions", || -> Outcome<Array> {
        frame("physics::collisions", |f| f.collisions.clone())
    });
    m
}

fn ground_at(world: &World, x: f32, z: f32) -> Dynamic {
    let Ok(physics) = world.try_get_resource::<gizmo_physics_rigid::world::PhysicsWorld>() else {
        return Dynamic::UNIT;
    };
    let ray = gizmo_physics_core::raycast::Ray::new(
        gizmo_math::Vec3::new(x, GROUND_PROBE_HEIGHT, z),
        gizmo_math::Vec3::new(0.0, -1.0, 0.0),
    );
    match physics.raycast(&ray, GROUND_PROBE_HEIGHT * 2.0) {
        Some(hit) => FLOAT::from(hit.point.y).into(),
        None => Dynamic::UNIT,
    }
}

fn status(kind: CollisionEventType) -> Dynamic {
    match kind {
        CollisionEventType::Started => "enter",
        CollisionEventType::Persisting => "stay",
        CollisionEventType::Ended => "exit",
    }
    .into()
}

/// The trigger and collision events since the last call, as the lists `physics::triggers()` and
/// `physics::collisions()` hand a script: each `#{ trigger_id, other_id, status }` and
/// `#{ entity_a, entity_b, status }`, `status` being `"enter"`, `"stay"` or `"exit"`.
///
/// From the host's log when it keeps one (`PhysicsEventLog`, which `PlayLoop` does): every step
/// since the last update, each once, and the log is emptied. Without one, the last step's events
/// — right only at exactly one step a frame. A trigger reports `"stay"` on every step it is
/// overlapped; a solid collision only when the physics world reports contacts that go on
/// (`PhysicsWorld::persisting_contact_events`, off by default).
pub(crate) fn take_events(world: &World) -> (Array, Array) {
    let logged = world
        .try_get_resource_mut::<gizmo_physics_rigid::system::PhysicsEventLog>()
        .ok()
        .map(|mut log| {
            (
                std::mem::take(&mut log.triggers),
                std::mem::take(&mut log.collisions),
            )
        });
    let Ok(physics) = world.try_get_resource::<gizmo_physics_rigid::world::PhysicsWorld>() else {
        tracing::trace!("[Scripting] no PhysicsWorld: the trigger and collision lists are empty");
        return (Array::new(), Array::new());
    };
    let (triggers, collisions) = logged.unwrap_or_else(|| {
        (
            physics.trigger_events().to_vec(),
            physics.collision_events().to_vec(),
        )
    });
    let triggers = triggers
        .iter()
        .map(|t| {
            map([
                ("trigger_id", INT::from(t.trigger_entity.id()).into()),
                ("other_id", INT::from(t.other_entity.id()).into()),
                ("status", status(t.event_type)),
            ])
            .into()
        })
        .collect();
    let collisions = collisions
        .iter()
        .map(|c| {
            map([
                ("entity_a", INT::from(c.entity_a.id()).into()),
                ("entity_b", INT::from(c.entity_b.id()).into()),
                ("status", status(c.event_type)),
            ])
            .into()
        })
        .collect();
    (triggers, collisions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{run, run_reading};
    use gizmo_physics_core::collision::{CollisionEvent, TriggerEvent};
    use gizmo_physics_core::BodyHandle;
    use gizmo_physics_rigid::world::PhysicsWorld;

    fn enter(trigger: u32, other: u32) -> TriggerEvent {
        TriggerEvent {
            trigger_entity: BodyHandle::from_id(trigger),
            other_entity: BodyHandle::from_id(other),
            event_type: CollisionEventType::Started,
        }
    }

    /// With the host's event log in the world, the lists are the log's — every step since the last
    /// update — and the log is emptied, so the next update does not hand them over again.
    #[test]
    fn the_lists_take_the_event_log_and_empty_it() {
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        world.insert_resource(gizmo_physics_rigid::system::PhysicsEventLog {
            triggers: vec![enter(1, 2), enter(1, 3)],
            collisions: Vec::new(),
        });
        let (triggers, _) = take_events(&world);
        assert_eq!(triggers.len(), 2, "both steps' entries");
        assert!(
            world
                .get_resource::<gizmo_physics_rigid::system::PhysicsEventLog>()
                .unwrap()
                .triggers
                .is_empty(),
            "taken"
        );
        assert!(
            take_events(&world).0.is_empty(),
            "and not handed over again"
        );
    }

    /// A script reads the events as maps, `status` named.
    #[test]
    fn a_script_reads_the_frames_events() {
        let mut world = World::new();
        let mut physics = PhysicsWorld::new();
        physics.trigger_events.push(enter(4, 5));
        physics.trigger_events.push(TriggerEvent {
            event_type: CollisionEventType::Ended,
            ..enter(4, 5)
        });
        physics.collision_events.push(CollisionEvent {
            entity_a: BodyHandle::from_id(6),
            entity_b: BodyHandle::from_id(7),
            event_type: CollisionEventType::Persisting,
            contact_points: Default::default(),
        });
        world.insert_resource(physics);
        assert_eq!(
            run_reading(
                &world,
                r#"let t = physics::triggers()[0]; `${t.trigger_id} ${t.other_id} ${t.status}`"#
            ),
            "4 5 enter"
        );
        assert_eq!(run_reading(&world, "physics::triggers()[1].status"), "exit");
        assert_eq!(
            run_reading(
                &world,
                r#"let c = physics::collisions()[0]; `${c.entity_a} ${c.entity_b} ${c.status}`"#
            ),
            "6 7 stay"
        );
    }

    #[test]
    fn without_a_physics_world_the_lists_are_empty() {
        let world = World::new();
        assert_eq!(run_reading(&world, "physics::triggers().len()"), "0");
        assert_eq!(run_reading(&world, "physics::collisions().len()"), "0");
        assert_eq!(
            run_reading(&world, "type_of(physics::ground_at(0, 0))"),
            "()"
        );
    }

    #[test]
    fn sanitize_dim_rejects_bad_values() {
        assert_eq!(sanitize_dim(f32::NAN), MIN_COLLIDER_DIM);
        assert_eq!(sanitize_dim(f32::INFINITY), MIN_COLLIDER_DIM);
        assert_eq!(sanitize_dim(-1.0), MIN_COLLIDER_DIM);
        assert_eq!(sanitize_dim(0.0), MIN_COLLIDER_DIM);
        assert_eq!(sanitize_dim(0.5), 0.5);
    }

    #[test]
    fn force_impulse_body_and_colliders_queue_their_commands() {
        let commands = run(
            &World::new(),
            r#"
            physics::apply_force(1, 0, 10, 0);
            physics::apply_impulse(1, 1.5, 0, 0);
            physics::add_rigidbody(1, 2, false);
            physics::add_box_collider(1, -1, 0.5, 0);
            physics::add_sphere_collider(1, 0.25);
            physics::set_material(1, 0.8, 0.1);
            "#,
        );
        assert!(matches!(commands[0], ScriptCommand::ApplyForce(1, f) if f.y == 10.0));
        assert!(matches!(commands[1], ScriptCommand::ApplyImpulse(1, i) if i.x == 1.5));
        assert!(matches!(
            commands[2],
            ScriptCommand::AddRigidBody { id: 1, mass, use_gravity: false } if mass == 2.0
        ));
        assert!(
            matches!(commands[3], ScriptCommand::AddBoxCollider { id: 1, hx, hy, hz }
                if hx == MIN_COLLIDER_DIM && hy == 0.5 && hz == MIN_COLLIDER_DIM),
            "bad dimensions are pulled to the minimum, good ones pass: {:?}",
            commands[3]
        );
        assert!(
            matches!(commands[4], ScriptCommand::AddSphereCollider { id: 1, radius } if radius == 0.25)
        );
        assert!(matches!(
            commands[5],
            ScriptCommand::SetColliderMaterial { id: 1, friction, restitution }
                if friction == 0.8 && restitution == 0.1
        ));
    }
}
