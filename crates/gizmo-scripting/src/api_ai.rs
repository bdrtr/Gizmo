//! `ai::` — navigation agents: give an entity one, send it somewhere, call it back.
//!
//! ```rhai
//! ai::add_agent(guard);
//! ai::set_target(guard, 10, 0, -4);
//! ```

use crate::api_entity::xyz;
use crate::call::{add, id, Outcome};
use crate::commands::{CommandQueue, ScriptCommand};
use rhai::{Dynamic, Module, INT};
use std::sync::Arc;

/// The `ai` module.
pub(crate) fn module(queue: &Arc<CommandQueue>) -> Module {
    let mut m = Module::new();
    let q = queue.clone();
    add(&mut m, "add_agent", move |e: INT| -> Outcome<()> {
        q.push(ScriptCommand::AddNavAgent(id("ai::add_agent", e)?));
        Ok(())
    });
    let q = queue.clone();
    add(
        &mut m,
        "set_target",
        move |e: INT, x: Dynamic, y: Dynamic, z: Dynamic| -> Outcome<()> {
            const CALL: &str = "ai::set_target";
            q.push(ScriptCommand::SetAiTarget(
                id(CALL, e)?,
                xyz(CALL, &x, &y, &z)?,
            ));
            Ok(())
        },
    );
    let q = queue.clone();
    add(
        &mut m,
        "set_target",
        move |e: INT, at: gizmo_math::Vec3| -> Outcome<()> {
            q.push(ScriptCommand::SetAiTarget(id("ai::set_target", e)?, at));
            Ok(())
        },
    );
    // The target AND the planned path: clearing only the path left the target set, and the
    // navigation system planned it again.
    let q = queue.clone();
    add(&mut m, "clear_target", move |e: INT| -> Outcome<()> {
        q.push(ScriptCommand::ClearAiTarget(id("ai::clear_target", e)?));
        Ok(())
    });
    m
}

#[cfg(test)]
mod tests {
    use crate::commands::ScriptCommand;
    use crate::testing::run;
    use gizmo_core::World;

    #[test]
    fn ai_calls_queue_their_commands() {
        let commands = run(
            &World::new(),
            "ai::add_agent(4); ai::set_target(4, 1, 0, -2); ai::set_target(4, vec3(3, 0, 0)); ai::clear_target(4);",
        );
        assert!(matches!(commands[0], ScriptCommand::AddNavAgent(4)));
        assert!(
            matches!(commands[1], ScriptCommand::SetAiTarget(4, p) if p == gizmo_math::Vec3::new(1.0, 0.0, -2.0))
        );
        assert!(matches!(commands[2], ScriptCommand::SetAiTarget(4, p) if p.x == 3.0));
        assert!(matches!(commands[3], ScriptCommand::ClearAiTarget(4)));
    }
}
