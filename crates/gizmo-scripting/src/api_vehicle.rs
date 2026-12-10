//! `vehicle::` — drive a vehicle body. The host applies these (`VehicleController` lives in
//! `gizmo-physics-dynamics`, which this crate does not depend on): `flush_commands` hands them
//! back.
//!
//! ```rhai
//! vehicle::set_engine_force(car, 0.8);   // negative drives it backwards
//! vehicle::set_steering(car, -0.35);      // -1 (left) to 1 (right)
//! vehicle::set_brake(car, 0);             // 0 to 1
//! ```

use crate::call::{add, id, num, Outcome};
use crate::commands::{CommandQueue, ScriptCommand};
use rhai::{Dynamic, Module, INT};
use std::sync::Arc;

/// The `vehicle` module.
pub(crate) fn module(queue: &Arc<CommandQueue>) -> Module {
    let mut m = Module::new();
    let calls: [(&str, fn(u32, f32) -> ScriptCommand); 3] = [
        ("set_engine_force", ScriptCommand::SetVehicleEngineForce),
        ("set_steering", ScriptCommand::SetVehicleSteering),
        ("set_brake", ScriptCommand::SetVehicleBrake),
    ];
    for (name, command) in calls {
        let q = queue.clone();
        let call = format!("vehicle::{name}");
        add(&mut m, name, move |e: INT, value: Dynamic| -> Outcome<()> {
            q.push(command(id(&call, e)?, num(&call, &value)?));
            Ok(())
        });
    }
    m
}

#[cfg(test)]
mod tests {
    use crate::commands::ScriptCommand;
    use crate::testing::run;
    use gizmo_core::World;

    /// Negative values survive: reverse gear, steering left.
    #[test]
    fn vehicle_calls_queue_their_commands() {
        let commands = run(
            &World::new(),
            "vehicle::set_engine_force(3, -1); vehicle::set_steering(3, -0.35); vehicle::set_brake(3, 0.5);",
        );
        assert!(matches!(commands[0], ScriptCommand::SetVehicleEngineForce(3, f) if f == -1.0));
        assert!(matches!(commands[1], ScriptCommand::SetVehicleSteering(3, a) if a == -0.35));
        assert!(matches!(commands[2], ScriptCommand::SetVehicleBrake(3, f) if f == 0.5));
    }
}
