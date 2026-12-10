//! `entity::` — move, turn, scale, push, name, make and destroy entities, and read them back.
//!
//! The writes queue a [`ScriptCommand`]; the reads look at the world the running hook was given
//! (see [`call`](crate::call)).
//!
//! ```rhai
//! let id = entity::create("crate", 0, 2, 0);   // the id, usable at once
//! entity::set_mesh(id, "standard_cube");
//! entity::set_color(id, 0.8, 0.5, 0.2);
//! entity::set_position(id, entity::get_position(id) + vec3(0, 1, 0));
//! ```

use crate::call::{add, id, num, world, Outcome};
use crate::commands::{CommandQueue, ScriptCommand};
use gizmo_core::World;
use gizmo_math::{Quat, Vec3, Vec4};
use rhai::{Dynamic, Module, INT};
use std::sync::Arc;

/// The `entity` module.
pub(crate) fn module(queue: &Arc<CommandQueue>) -> Module {
    let mut m = Module::new();
    writes(&mut m, queue);
    spawns(&mut m, queue);
    reads(&mut m);
    m
}

/// One command each.
fn writes(m: &mut Module, queue: &Arc<CommandQueue>) {
    let q = queue.clone();
    add(
        m,
        "set_position",
        move |e: INT, x: Dynamic, y: Dynamic, z: Dynamic| -> Outcome<()> {
            const CALL: &str = "entity::set_position";
            q.push(ScriptCommand::SetPosition(
                id(CALL, e)?,
                xyz(CALL, &x, &y, &z)?,
            ));
            Ok(())
        },
    );
    let q = queue.clone();
    add(m, "set_position", move |e: INT, v: Vec3| -> Outcome<()> {
        q.push(ScriptCommand::SetPosition(
            id("entity::set_position", e)?,
            v,
        ));
        Ok(())
    });
    let q = queue.clone();
    add(
        m,
        "set_rotation",
        move |e: INT, x: Dynamic, y: Dynamic, z: Dynamic, w: Dynamic| -> Outcome<()> {
            const CALL: &str = "entity::set_rotation";
            let quat = Quat::from_xyzw(
                num(CALL, &x)?,
                num(CALL, &y)?,
                num(CALL, &z)?,
                num(CALL, &w)?,
            );
            q.push(ScriptCommand::SetRotation(id(CALL, e)?, quat));
            Ok(())
        },
    );
    let q = queue.clone();
    add(m, "set_rotation", move |e: INT, r: Quat| -> Outcome<()> {
        q.push(ScriptCommand::SetRotation(
            id("entity::set_rotation", e)?,
            r,
        ));
        Ok(())
    });
    let q = queue.clone();
    add(
        m,
        "set_scale",
        move |e: INT, x: Dynamic, y: Dynamic, z: Dynamic| -> Outcome<()> {
            const CALL: &str = "entity::set_scale";
            q.push(ScriptCommand::SetScale(
                id(CALL, e)?,
                xyz(CALL, &x, &y, &z)?,
            ));
            Ok(())
        },
    );
    let q = queue.clone();
    add(m, "set_scale", move |e: INT, v: Vec3| -> Outcome<()> {
        q.push(ScriptCommand::SetScale(id("entity::set_scale", e)?, v));
        Ok(())
    });
    let q = queue.clone();
    add(
        m,
        "look_at",
        move |e: INT, x: Dynamic, y: Dynamic, z: Dynamic| -> Outcome<()> {
            const CALL: &str = "entity::look_at";
            q.push(ScriptCommand::LookAt(id(CALL, e)?, xyz(CALL, &x, &y, &z)?));
            Ok(())
        },
    );
    let q = queue.clone();
    add(m, "look_at", move |e: INT, v: Vec3| -> Outcome<()> {
        q.push(ScriptCommand::LookAt(id("entity::look_at", e)?, v));
        Ok(())
    });
    let q = queue.clone();
    add(
        m,
        "set_velocity",
        move |e: INT, x: Dynamic, y: Dynamic, z: Dynamic| -> Outcome<()> {
            const CALL: &str = "entity::set_velocity";
            q.push(ScriptCommand::SetVelocity(
                id(CALL, e)?,
                xyz(CALL, &x, &y, &z)?,
            ));
            Ok(())
        },
    );
    let q = queue.clone();
    add(m, "set_velocity", move |e: INT, v: Vec3| -> Outcome<()> {
        q.push(ScriptCommand::SetVelocity(
            id("entity::set_velocity", e)?,
            v,
        ));
        Ok(())
    });
    let q = queue.clone();
    add(
        m,
        "set_angular_velocity",
        move |e: INT, x: Dynamic, y: Dynamic, z: Dynamic| -> Outcome<()> {
            const CALL: &str = "entity::set_angular_velocity";
            q.push(ScriptCommand::SetAngularVelocity(
                id(CALL, e)?,
                xyz(CALL, &x, &y, &z)?,
            ));
            Ok(())
        },
    );
    let q = queue.clone();
    add(
        m,
        "set_angular_velocity",
        move |e: INT, v: Vec3| -> Outcome<()> {
            q.push(ScriptCommand::SetAngularVelocity(
                id("entity::set_angular_velocity", e)?,
                v,
            ));
            Ok(())
        },
    );
    let q = queue.clone();
    add(m, "set_mesh", move |e: INT, key: &str| -> Outcome<()> {
        q.push(ScriptCommand::SetMesh(
            id("entity::set_mesh", e)?,
            key.to_string(),
        ));
        Ok(())
    });
    // The colour is the host's to apply — materials are the renderer's — so it comes back from
    // `flush_commands`. Alpha is optional: opaque unless named.
    let q = queue.clone();
    add(
        m,
        "set_color",
        move |e: INT, r: Dynamic, g: Dynamic, b: Dynamic| -> Outcome<()> {
            const CALL: &str = "entity::set_color";
            let rgba = Vec4::new(num(CALL, &r)?, num(CALL, &g)?, num(CALL, &b)?, 1.0);
            q.push(ScriptCommand::SetColor(id(CALL, e)?, rgba));
            Ok(())
        },
    );
    let q = queue.clone();
    add(
        m,
        "set_color",
        move |e: INT, r: Dynamic, g: Dynamic, b: Dynamic, a: Dynamic| -> Outcome<()> {
            const CALL: &str = "entity::set_color";
            let rgba = Vec4::new(
                num(CALL, &r)?,
                num(CALL, &g)?,
                num(CALL, &b)?,
                num(CALL, &a)?,
            );
            q.push(ScriptCommand::SetColor(id(CALL, e)?, rgba));
            Ok(())
        },
    );
    let q = queue.clone();
    add(m, "destroy", move |e: INT| -> Outcome<()> {
        q.push(ScriptCommand::DestroyEntity(id("entity::destroy", e)?));
        Ok(())
    });
    let q = queue.clone();
    add(m, "set_name", move |e: INT, name: &str| -> Outcome<()> {
        q.push(ScriptCommand::SetEntityName(
            id("entity::set_name", e)?,
            name.to_string(),
        ));
        Ok(())
    });
}

/// The id comes back at once.
fn spawns(m: &mut Module, queue: &Arc<CommandQueue>) {
    let q = queue.clone();
    add(
        m,
        "create",
        move |name: &str, x: Dynamic, y: Dynamic, z: Dynamic| -> Outcome<INT> {
            const CALL: &str = "entity::create";
            reserve(CALL, &q, name, xyz(CALL, &x, &y, &z)?, None)
        },
    );
    let q = queue.clone();
    add(m, "create", move |name: &str, at: Vec3| -> Outcome<INT> {
        reserve("entity::create", &q, name, at, None)
    });
    let q = queue.clone();
    add(
        m,
        "create_prefab",
        move |name: &str, prefab: &str, x: Dynamic, y: Dynamic, z: Dynamic| -> Outcome<INT> {
            const CALL: &str = "entity::create_prefab";
            reserve(CALL, &q, name, xyz(CALL, &x, &y, &z)?, Some(prefab))
        },
    );
    let q = queue.clone();
    add(
        m,
        "create_prefab",
        move |name: &str, prefab: &str, at: Vec3| -> Outcome<INT> {
            reserve("entity::create_prefab", &q, name, at, Some(prefab))
        },
    );
}

/// The world as it stands.
///
/// An entity without the component — or no entity behind the id at all — reads as the
/// component's rest value: the origin, no motion, no turn, unit scale, no name. A script asking
/// about something it just destroyed gets a quiet answer rather than a failed frame;
/// `entity::exists` is there for the script that needs to tell.
fn reads(m: &mut Module) {
    add(m, "get_position", |e: INT| -> Outcome<Vec3> {
        const CALL: &str = "entity::get_position";
        let e = id(CALL, e)?;
        world(CALL, |w| transform(w, e).map_or(Vec3::ZERO, |t| t.position))
    });
    add(m, "get_rotation", |e: INT| -> Outcome<Quat> {
        const CALL: &str = "entity::get_rotation";
        let e = id(CALL, e)?;
        world(CALL, |w| {
            transform(w, e).map_or(Quat::IDENTITY, |t| t.rotation)
        })
    });
    add(m, "get_scale", |e: INT| -> Outcome<Vec3> {
        const CALL: &str = "entity::get_scale";
        let e = id(CALL, e)?;
        world(CALL, |w| transform(w, e).map_or(Vec3::ONE, |t| t.scale))
    });
    add(m, "get_velocity", |e: INT| -> Outcome<Vec3> {
        const CALL: &str = "entity::get_velocity";
        let e = id(CALL, e)?;
        world(CALL, |w| {
            w.entity(e)
                .and_then(|e| {
                    w.query::<&gizmo_physics_rigid::components::Velocity>()
                        .get(e)
                        .map(|v| v.linear)
                })
                .unwrap_or(Vec3::ZERO)
        })
    });
    add(m, "get_name", |e: INT| -> Outcome<String> {
        const CALL: &str = "entity::get_name";
        let e = id(CALL, e)?;
        world(CALL, |w| {
            w.entity(e)
                .and_then(|e| {
                    w.query::<&gizmo_core::EntityName>()
                        .get(e)
                        .map(|n| n.0.clone())
                })
                .unwrap_or_default()
        })
    });
    add(m, "exists", |e: INT| -> Outcome<bool> {
        const CALL: &str = "entity::exists";
        let e = id(CALL, e)?;
        world(CALL, |w| w.entity(e).is_some())
    });
}

/// Three numbers as a position, a scale or a velocity.
pub(crate) fn xyz(call: &str, x: &Dynamic, y: &Dynamic, z: &Dynamic) -> Outcome<Vec3> {
    Ok(Vec3::new(num(call, x)?, num(call, y)?, num(call, z)?))
}

fn transform(world: &World, id: u32) -> Option<gizmo_physics_core::Transform> {
    let entity = world.entity(id)?;
    world
        .query::<&gizmo_physics_core::Transform>()
        .get(entity)
        .copied()
}

/// Reserves an entity and queues its spawn; the id is what the call returns.
///
/// The id is reserved from the world's allocator and travels in the command, so
/// `let id = entity::create(..)` followed by `entity::set_position(id, ..)` works in the same
/// frame: the queue applies them in order.
fn reserve(
    call: &str,
    queue: &CommandQueue,
    name: &str,
    position: Vec3,
    prefab: Option<&str>,
) -> Outcome<INT> {
    // Checked before reserving: the queue drops a non-finite command, and an id reserved for a
    // command that never arrives would count as alive with nothing behind it.
    if !position.is_finite() {
        return Err(format!("{call}('{name}'): the position is not finite").into());
    }
    let entity = world(call, |w| {
        w.get_resource::<gizmo_core::entity::allocator::Entities>()
            .map(|entities| entities.reserve_entity())
    })?
    .ok_or_else(|| format!("{call}: the world has no entity allocator"))?;
    queue.push(ScriptCommand::SpawnReserved {
        entity,
        name: name.to_string(),
        position,
        prefab: prefab.map(str::to_string),
    });
    Ok(INT::from(entity.id()))
}

#[cfg(test)]
mod tests {
    use crate::commands::ScriptCommand;
    use crate::testing::{run, run_err, run_reading};
    use gizmo_core::World;
    use gizmo_math::{Quat, Vec3, Vec4};
    use gizmo_physics_core::Transform;

    /// Each write becomes its command, integer and decimal arguments alike.
    #[test]
    fn write_calls_push_expected_commands() {
        let world = World::new();
        let commands = run(
            &world,
            r#"
            entity::set_position(1, 1.0, 2, 3.0);
            entity::set_scale(1, vec3(2, 2, 2));
            entity::set_velocity(1, -5, 0, 0);
            entity::set_angular_velocity(1, 0, 1.5, 0);
            entity::set_rotation(1, 0, 0, 0, 1);
            entity::set_color(1, 1, 0.5, 0);
            entity::set_color(1, 1, 0.5, 0, 0.25);
            entity::set_mesh(1, "sphere");
            entity::set_name(9, "renamed");
            entity::destroy(9);
            "#,
        );
        assert!(
            matches!(commands[0], ScriptCommand::SetPosition(1, p) if p == Vec3::new(1.0, 2.0, 3.0))
        );
        assert!(matches!(commands[1], ScriptCommand::SetScale(1, s) if s == Vec3::splat(2.0)));
        assert!(
            matches!(commands[2], ScriptCommand::SetVelocity(1, v) if v == Vec3::new(-5.0, 0.0, 0.0))
        );
        assert!(
            matches!(commands[3], ScriptCommand::SetAngularVelocity(1, v) if v == Vec3::new(0.0, 1.5, 0.0))
        );
        assert!(matches!(commands[4], ScriptCommand::SetRotation(1, q) if q == Quat::IDENTITY));
        assert!(
            matches!(commands[5], ScriptCommand::SetColor(1, c) if c == Vec4::new(1.0, 0.5, 0.0, 1.0)),
            "alpha is opaque unless named"
        );
        assert!(
            matches!(commands[6], ScriptCommand::SetColor(1, c) if c == Vec4::new(1.0, 0.5, 0.0, 0.25))
        );
        assert!(matches!(&commands[7], ScriptCommand::SetMesh(1, k) if k == "sphere"));
        assert!(matches!(&commands[8], ScriptCommand::SetEntityName(9, n) if n == "renamed"));
        assert!(matches!(commands[9], ScriptCommand::DestroyEntity(9)));
        assert_eq!(commands.len(), 10);
    }

    /// A negative id is refused by name rather than wrapped into some other entity's.
    #[test]
    fn a_negative_id_is_an_error() {
        let err = run_err(&World::new(), "entity::destroy(-1);");
        assert!(
            err.contains("entity::destroy") && err.contains("-1"),
            "{err}"
        );
    }

    /// The reads are the world as it stands.
    #[test]
    fn the_reads_see_the_world() {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(
            e,
            Transform::new(Vec3::new(7.0, 8.0, 9.0)).with_scale(Vec3::new(1.0, 2.0, 3.0)),
        );
        world.add_component(e, gizmo_core::EntityName::new("kapi"));
        let read = |expr: &str| run_reading(&world, &expr.replace("ID", &e.id().to_string()));
        assert_eq!(read("entity::get_position(ID).y"), "8.0");
        assert_eq!(read("entity::get_scale(ID).z"), "3.0");
        assert_eq!(read("entity::get_rotation(ID).w"), "1.0");
        assert_eq!(read("entity::get_name(ID)"), "kapi");
        assert_eq!(read("entity::exists(ID)"), "true");
    }

    /// An id with nothing behind it reads as the components' rest values.
    #[test]
    fn an_unknown_id_reads_as_rest_values() {
        let world = World::new();
        let read = |expr: &str| run_reading(&world, expr);
        assert_eq!(read("entity::get_position(999)"), "(0.0, 0.0, 0.0)");
        assert_eq!(read("entity::get_velocity(999)"), "(0.0, 0.0, 0.0)");
        assert_eq!(read("entity::get_scale(999)"), "(1.0, 1.0, 1.0)");
        assert_eq!(read("entity::get_rotation(999).w"), "1.0");
        assert_eq!(read("entity::get_name(999)"), "");
        assert_eq!(read("entity::exists(999)"), "false");
    }

    /// At a script's top level there is no world to read, and the error says where to call from.
    #[test]
    fn a_read_at_load_names_the_hook_to_call_it_from() {
        let mut engine = crate::ScriptEngine::new();
        let err = engine
            .load_script_source("top.rhai", "let p = entity::get_position(1);".into())
            .unwrap_err();
        assert!(
            err.contains("entity::get_position") && err.contains("on_update"),
            "{err}"
        );
    }
}
