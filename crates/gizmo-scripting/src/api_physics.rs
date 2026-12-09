//! The physics API — the physics functions exposed to Lua.
//!
//! Used for applying forces, raycasting, setting gravity and the like.

use crate::commands::{CommandQueue, ScriptCommand};
use gizmo_math::Vec3;
use mlua::prelude::*;
use std::sync::Arc;
use tracing::trace;

/// The lower bound on a collider dimension. Negative, NaN, infinite or zero values coming from a
/// script (a typo) are clamped to it, so they cannot produce a degenerate AABB or a NaN in GJK.
const MIN_COLLIDER_DIM: f32 = 1e-4;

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

/// Registers the physics API functions with Lua.
pub fn register_physics_api(lua: &Lua, command_queue: Arc<CommandQueue>) -> Result<(), LuaError> {
    crate::api_table::register_protected(lua, "physics", |physics_table| {
        // === KUVVET UYGULA ===
        {
            let cq = command_queue.clone();
            physics_table.raw_set(
                "apply_force",
                lua.create_function(move |_, (id, fx, fy, fz): (u32, f32, f32, f32)| {
                    cq.push(ScriptCommand::ApplyForce(id, Vec3::new(fx, fy, fz)));
                    Ok(())
                })?,
            )?;
        }

        // === İMPULS UYGULA ===
        {
            let cq = command_queue.clone();
            physics_table.raw_set(
                "apply_impulse",
                lua.create_function(move |_, (id, ix, iy, iz): (u32, f32, f32, f32)| {
                    cq.push(ScriptCommand::ApplyImpulse(id, Vec3::new(ix, iy, iz)));
                    Ok(())
                })?,
            )?;
        }

        // === RIGIDBODY EKLE ===
        {
            let cq = command_queue.clone();
            physics_table.raw_set(
                "add_rigidbody",
                lua.create_function(
                    // Contact friction/restitution live on the collider material, not
                    // the body, so `add_rigidbody` no longer takes them.
                    move |_, (id, mass, use_gravity): (u32, f32, bool)| {
                        cq.push(ScriptCommand::AddRigidBody {
                            id,
                            mass,
                            use_gravity,
                        });
                        Ok(())
                    },
                )?,
            )?;
        }

        // === COLLIDER EKLE ===
        {
            let cq = command_queue.clone();
            physics_table.raw_set(
                "add_box_collider",
                lua.create_function(move |_, (id, hx, hy, hz): (u32, f32, f32, f32)| {
                    cq.push(ScriptCommand::AddBoxCollider {
                        id,
                        hx: sanitize_dim(hx),
                        hy: sanitize_dim(hy),
                        hz: sanitize_dim(hz),
                    });
                    Ok(())
                })?,
            )?;
        }

        // Friction and restitution live on the collider's material. When they left `add_rigidbody`
        // (they are not the body's), nothing in Lua took them over: every collider a script made
        // bounced at the default 0.3 and could not be made bouncier, nor slippery.
        {
            let cq = command_queue.clone();
            physics_table.raw_set(
                "set_material",
                lua.create_function(move |_, (id, friction, restitution): (u32, f32, f32)| {
                    cq.push(ScriptCommand::SetColliderMaterial {
                        id,
                        friction,
                        restitution,
                    });
                    Ok(())
                })?,
            )?;
        }

        {
            let cq = command_queue.clone();
            physics_table.raw_set(
                "add_sphere_collider",
                lua.create_function(move |_, (id, radius): (u32, f32)| {
                    cq.push(ScriptCommand::AddSphereCollider {
                        id,
                        radius: sanitize_dim(radius),
                    });
                    Ok(())
                })?,
            )?;
        }

        Ok(())
    })
}

/// Install the **call-time** physics queries for the duration of one frame's script run.
///
/// # Why a scope
///
/// Everything else in this API is a per-frame *snapshot*: Rust copies what it has into a table and
/// Lua reads it. That works for "what collided this frame" and cannot work for a parameterised
/// question — "what is the ground height at (x, z)" has no answer to precompute, because the
/// engine does not know which (x, z) the script will ask about. Answering it means running a
/// raycast **while the script is calling**, from a closure that holds the world.
///
/// The record said that was blocked: with mlua's `send` feature, `Lua::create_function` demands
/// `Fn(..) + Send + 'static`, and `&World` is neither. That is true of `Lua::create_function` and
/// **not** of `Scope::create_function`, whose bound is `F: Fn(..) + 'scope` — no `Send`, no
/// `'static`. A scoped closure may borrow the world, and mlua invalidates it when the scope ends,
/// which is exactly the lifetime the borrow has.
///
/// So the frame looks like this: enter a scope, hand Lua a function that borrows the world, run
/// the scripts, leave. Outside that window the function is gone rather than dangling — removed
/// below, so a script that squirrelled the name away and called it later gets a plain "nil value"
/// instead of an mlua error about a destructed callback.
pub fn with_call_time_queries<R>(
    lua: &Lua,
    world: &gizmo_core::World,
    run: impl FnOnce() -> Result<R, LuaError>,
) -> Result<R, LuaError> {
    let physics_table = crate::api_table::raw(lua, "physics")?;

    let out = lua.scope(|scope| {
        let ground_at = scope.create_function(|_, (x, z): (f32, f32)| {
            // Straight down from well above the world; the height is where it lands.
            let Ok(pw) = world.try_get_resource::<gizmo_physics_rigid::world::PhysicsWorld>()
            else {
                return Ok(LuaValue::Nil);
            };
            let ray = gizmo_physics_core::raycast::Ray::new(
                gizmo_math::Vec3::new(x, GROUND_PROBE_HEIGHT, z),
                gizmo_math::Vec3::new(0.0, -1.0, 0.0),
            );
            Ok(match pw.raycast(&ray, GROUND_PROBE_HEIGHT * 2.0) {
                Some(hit) => LuaValue::Number(f64::from(hit.point.y)),
                // Nothing under that point. `nil` rather than 0.0: a floor at height zero and no
                // floor at all are different answers, and a script that cannot tell them apart
                // will happily place something on a floor that is not there.
                None => LuaValue::Nil,
            })
        })?;
        physics_table.raw_set("ground_at", ground_at)?;
        run()
    });

    // Whatever happened, the borrow is over — take the name with it.
    physics_table.raw_set("ground_at", LuaValue::Nil)?;
    out
}

/// How far above the query point the ground probe starts. High enough to clear any level geometry
/// the engine is used for, and finite so the raycast has a bound.
const GROUND_PROBE_HEIGHT: f32 = 10_000.0;

/// Mirrors the current physics events (triggers, collisions) into Lua, every frame.
///
/// `status` is `"enter"`, `"stay"` or `"exit"`. A trigger reports `"stay"` on every step it is
/// overlapped; a solid collision only when the physics world reports contacts that go on
/// (`PhysicsWorld::persisting_contact_events`, off by default): otherwise a collision is its
/// `"enter"` and its `"exit"`.
#[tracing::instrument(skip_all, name = "script_physics_read")]
pub fn update_physics_api(lua: &Lua, world: &gizmo_core::World) -> Result<(), LuaError> {
    // The real table, not the global: the global is a read-only proxy so a script cannot
    // rewrite the API (see `api_table`), and the engine's per-frame writes go behind it.
    let physics_table = crate::api_table::raw(lua, "physics")?;

    let triggers = lua.create_table()?;
    let collisions = lua.create_table()?;

    // The steps since the last update, each event once, from the host's log when it keeps one
    // (`PhysicsEventLog`, which `PlayLoop` does). Without one, the last step's events: right only
    // at exactly one step a frame — a frame with two steps lost the first's, and a frame with none
    // handed the script the last step's events again.
    let logged = world
        .try_get_resource_mut::<gizmo_physics_rigid::system::PhysicsEventLog>()
        .ok()
        .map(|mut log| {
            (
                std::mem::take(&mut log.triggers),
                std::mem::take(&mut log.collisions),
            )
        });

    if let Ok(physics_world) = world.try_get_resource::<gizmo_physics_rigid::world::PhysicsWorld>()
    {
        let (trigger_events, collision_events) = match logged {
            Some(events) => events,
            None => (
                physics_world.trigger_events().to_vec(),
                physics_world.collision_events().to_vec(),
            ),
        };
        // Trigger (Tetikleyici) Olayları
        for (i, t_event) in trigger_events.iter().enumerate() {
            let ev = lua.create_table()?;
            ev.set("trigger_id", t_event.trigger_entity.id())?;
            ev.set("other_id", t_event.other_entity.id())?;
            let status = match t_event.event_type {
                gizmo_physics_core::collision::CollisionEventType::Started => "enter",
                gizmo_physics_core::collision::CollisionEventType::Persisting => "stay",
                gizmo_physics_core::collision::CollisionEventType::Ended => "exit",
            };
            ev.set("status", status)?;
            triggers.set(i + 1, ev)?;
        }

        // Fiziksel Çarpışma Olayları
        for (i, c_event) in collision_events.iter().enumerate() {
            let ev = lua.create_table()?;
            ev.set("entity_a", c_event.entity_a.id())?;
            ev.set("entity_b", c_event.entity_b.id())?;
            let status = match c_event.event_type {
                gizmo_physics_core::collision::CollisionEventType::Started => "enter",
                gizmo_physics_core::collision::CollisionEventType::Persisting => "stay",
                gizmo_physics_core::collision::CollisionEventType::Ended => "exit",
            };
            ev.set("status", status)?;
            collisions.set(i + 1, ev)?;
        }

        trace!(
            trigger_count = trigger_events.len(),
            collision_count = collision_events.len(),
            "[Scripting] fizik olayları Lua'ya aktarıldı"
        );
    } else {
        // PhysicsWorld kaynağı yoksa listeler sessizce boş kalır; olay bekleyen bir
        // script'in neden hiçbir şey almadığını anlamak için görünür kıl.
        trace!("[Scripting] PhysicsWorld kaynağı yok — trigger/collision listeleri boş");
    }

    // Her frame listeleri güncelle
    physics_table.raw_set("triggers", triggers)?;
    physics_table.raw_set("collisions", collisions)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_core::World;
    use gizmo_physics_core::collision::{CollisionEvent, CollisionEventType, TriggerEvent};
    use gizmo_physics_rigid::world::PhysicsWorld;
    use mlua::Lua;

    /// With the host's event log in the world, the lists are the log's — every step since the last
    /// update — and the log is emptied, so the next update does not hand them over again.
    #[test]
    fn the_lists_take_the_event_log_and_empty_it() {
        let lua = Lua::new();
        register_physics_api(&lua, Arc::new(CommandQueue::new())).unwrap();
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        let enter = |id: u32| TriggerEvent {
            trigger_entity: gizmo_physics_core::BodyHandle::from_id(1),
            other_entity: gizmo_physics_core::BodyHandle::from_id(id),
            event_type: CollisionEventType::Started,
        };
        // Two steps' events, logged.
        world.insert_resource(gizmo_physics_rigid::system::PhysicsEventLog {
            triggers: vec![enter(2), enter(3)],
            collisions: Vec::new(),
        });
        update_physics_api(&lua, &world).unwrap();
        let count = |lua: &Lua| {
            lua.load("return #physics.triggers")
                .eval::<usize>()
                .unwrap()
        };
        assert_eq!(count(&lua), 2, "both steps' entries");
        assert!(
            world
                .get_resource::<gizmo_physics_rigid::system::PhysicsEventLog>()
                .unwrap()
                .triggers
                .is_empty(),
            "taken"
        );
        update_physics_api(&lua, &world).unwrap();
        assert_eq!(count(&lua), 0, "and not handed over again");
    }

    #[test]
    fn test_update_physics_api() {
        let lua = Lua::new();
        // Register the API the way the engine does: the update path reads the real table from the
        // registry, and a hand-built global is a different table that nothing writes to.
        register_physics_api(&lua, Arc::new(CommandQueue::new())).unwrap();

        let mut world = World::new();
        let ent1 = world.spawn();
        let ent2 = world.spawn();

        let mut physics_world = PhysicsWorld::new();
        physics_world.trigger_events.push(TriggerEvent {
            trigger_entity: gizmo_physics_core::BodyHandle::from_id(ent1.id()),
            other_entity: gizmo_physics_core::BodyHandle::from_id(ent2.id()),
            event_type: CollisionEventType::Started,
        });

        physics_world.collision_events.push(CollisionEvent {
            entity_a: gizmo_physics_core::BodyHandle::from_id(ent1.id()),
            entity_b: gizmo_physics_core::BodyHandle::from_id(ent2.id()),
            event_type: CollisionEventType::Started,
            contact_points: Default::default(),
        });

        world.insert_resource(physics_world);

        update_physics_api(&lua, &world).unwrap();

        let script = r#"
            local triggers = physics.triggers
            local collisions = physics.collisions
            assert(#triggers == 1)
            assert(triggers[1].status == "enter")
            assert(#collisions == 1)
            assert(collisions[1].status == "enter")
        "#;

        lua.load(script).exec().unwrap();
    }

    #[test]
    fn sanitize_dim_rejects_bad_values() {
        assert_eq!(sanitize_dim(f32::NAN), MIN_COLLIDER_DIM);
        assert_eq!(sanitize_dim(f32::INFINITY), MIN_COLLIDER_DIM);
        assert_eq!(sanitize_dim(f32::NEG_INFINITY), MIN_COLLIDER_DIM);
        assert_eq!(sanitize_dim(-5.0), MIN_COLLIDER_DIM);
        assert_eq!(sanitize_dim(0.0), MIN_COLLIDER_DIM);
        assert_eq!(sanitize_dim(2.5), 2.5); // valid values pass through
    }

    #[test]
    fn box_collider_dims_are_sanitized_from_lua() {
        let lua = Lua::new();
        let cq = Arc::new(CommandQueue::new());
        register_physics_api(&lua, cq.clone()).unwrap();
        // hx negative, hy NaN (0/0), hz valid — script typo hardening.
        lua.load("physics.add_box_collider(1, -5.0, 0/0, 2.0)")
            .exec()
            .unwrap();

        let cmds = cq.drain();
        assert_eq!(cmds.len(), 1);
        match &cmds[0] {
            ScriptCommand::AddBoxCollider { hx, hy, hz, .. } => {
                assert!(
                    hx.is_finite() && *hx > 0.0,
                    "negative hx must be clamped, got {hx}"
                );
                assert!(
                    hy.is_finite() && *hy > 0.0,
                    "NaN hy must be clamped, got {hy}"
                );
                assert_eq!(*hz, 2.0, "valid hz must pass through untouched");
            }
            other => panic!("expected AddBoxCollider, got {other:?}"),
        }
    }

    #[test]
    fn sphere_collider_radius_is_sanitized_from_lua() {
        let lua = Lua::new();
        let cq = Arc::new(CommandQueue::new());
        register_physics_api(&lua, cq.clone()).unwrap();
        lua.load("physics.add_sphere_collider(7, -3.0)")
            .exec()
            .unwrap();

        let cmds = cq.drain();
        assert_eq!(cmds.len(), 1);
        match &cmds[0] {
            ScriptCommand::AddSphereCollider { radius, .. } => {
                assert!(
                    radius.is_finite() && *radius > 0.0,
                    "radius clamped, got {radius}"
                );
            }
            other => panic!("expected AddSphereCollider, got {other:?}"),
        }
    }

    /// apply_force / apply_impulse / add_rigidbody must translate their Lua arguments into the
    /// right commands.
    #[test]
    fn force_impulse_rigidbody_calls_push_expected_commands() {
        let lua = Lua::new();
        let cq = Arc::new(CommandQueue::new());
        register_physics_api(&lua, cq.clone()).unwrap();

        lua.load(
            r#"
            physics.apply_force(1, 0.0, -9.8, 0.0)
            physics.apply_impulse(1, 10.0, 0.0, 0.0)
            physics.add_rigidbody(1, 2.5, true)
            "#,
        )
        .exec()
        .unwrap();

        let cmds = cq.drain();
        assert_eq!(cmds.len(), 3);
        assert!(
            matches!(cmds[0], ScriptCommand::ApplyForce(1, f) if f == Vec3::new(0.0, -9.8, 0.0))
        );
        assert!(
            matches!(cmds[1], ScriptCommand::ApplyImpulse(1, i) if i == Vec3::new(10.0, 0.0, 0.0))
        );
        match cmds[2] {
            ScriptCommand::AddRigidBody {
                id,
                mass,
                use_gravity,
            } => {
                assert_eq!(id, 1);
                assert!((mass - 2.5).abs() < 1e-6);
                assert!(use_gravity);
            }
            ref other => panic!("beklenen AddRigidBody, gelen {other:?}"),
        }
    }

    /// Valid (finite, positive) box dimensions must pass through untouched.
    #[test]
    fn valid_box_dims_pass_through() {
        let lua = Lua::new();
        let cq = Arc::new(CommandQueue::new());
        register_physics_api(&lua, cq.clone()).unwrap();
        lua.load("physics.add_box_collider(1, 0.5, 1.0, 2.0)")
            .exec()
            .unwrap();

        let cmds = cq.drain();
        match &cmds[0] {
            ScriptCommand::AddBoxCollider { hx, hy, hz, .. } => {
                assert_eq!((*hx, *hy, *hz), (0.5, 1.0, 2.0));
            }
            other => panic!("beklenen AddBoxCollider, gelen {other:?}"),
        }
    }

    /// With no PhysicsWorld resource at all, update_physics_api must not panic and must set
    /// triggers/collisions to EMPTY tables (not leave them undefined).
    #[test]
    fn update_without_physics_world_yields_empty_lists() {
        let lua = Lua::new();
        register_physics_api(&lua, Arc::new(CommandQueue::new())).unwrap();

        let world = World::new(); // PhysicsWorld kaynağı eklenmedi
        update_physics_api(&lua, &world).unwrap();

        lua.load(
            r#"
            assert(type(physics.triggers) == "table", "triggers tablo olmalı")
            assert(#physics.triggers == 0, "triggers boş olmalı")
            assert(#physics.collisions == 0, "collisions boş olmalı")
            "#,
        )
        .exec()
        .unwrap();
    }

    /// The collision event kind → state string mapping: Persisting="stay", Ended="exit".
    #[test]
    fn collision_event_status_maps_stay_and_exit() {
        let lua = Lua::new();
        register_physics_api(&lua, Arc::new(CommandQueue::new())).unwrap();

        let mut world = World::new();
        let a = world.spawn();
        let b = world.spawn();
        let mut pw = PhysicsWorld::new();
        pw.collision_events.push(CollisionEvent {
            entity_a: gizmo_physics_core::BodyHandle::from_id(a.id()),
            entity_b: gizmo_physics_core::BodyHandle::from_id(b.id()),
            event_type: CollisionEventType::Persisting,
            contact_points: Default::default(),
        });
        pw.trigger_events.push(TriggerEvent {
            trigger_entity: gizmo_physics_core::BodyHandle::from_id(a.id()),
            other_entity: gizmo_physics_core::BodyHandle::from_id(b.id()),
            event_type: CollisionEventType::Ended,
        });
        world.insert_resource(pw);

        update_physics_api(&lua, &world).unwrap();

        lua.load(
            r#"
            assert(physics.collisions[1].status == "stay", "Persisting -> stay")
            assert(physics.triggers[1].status == "exit", "Ended -> exit")
            "#,
        )
        .exec()
        .unwrap();
    }
}
