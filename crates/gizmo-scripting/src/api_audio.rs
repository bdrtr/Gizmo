//! `audio::` — play and stop sounds. The host plays them: `flush_commands` hands the commands
//! back.
//!
//! ```rhai
//! audio::play("coin");
//! audio::play_3d("explosion", p.x, p.y, p.z);
//! ```

use crate::api_entity::xyz;
use crate::call::{add, Outcome};
use crate::commands::{CommandQueue, ScriptCommand};
use rhai::{Dynamic, Module};
use std::sync::Arc;

/// The `audio` module.
pub(crate) fn module(queue: &Arc<CommandQueue>) -> Module {
    let mut m = Module::new();
    let q = queue.clone();
    add(&mut m, "play", move |sound: &str| -> Outcome<()> {
        q.push(ScriptCommand::PlaySound(sound.to_string()));
        Ok(())
    });
    let q = queue.clone();
    add(
        &mut m,
        "play_3d",
        move |sound: &str, x: Dynamic, y: Dynamic, z: Dynamic| -> Outcome<()> {
            let at = xyz("audio::play_3d", &x, &y, &z)?;
            q.push(ScriptCommand::PlaySound3D(sound.to_string(), at));
            Ok(())
        },
    );
    let q = queue.clone();
    add(&mut m, "stop", move |sound: &str| -> Outcome<()> {
        q.push(ScriptCommand::StopSound(sound.to_string()));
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
    fn audio_calls_queue_their_commands() {
        let commands = run(
            &World::new(),
            r#"audio::play("coin"); audio::play_3d("boom", 1, 2.5, 3); audio::stop("coin");"#,
        );
        assert!(matches!(&commands[0], ScriptCommand::PlaySound(s) if s == "coin"));
        assert!(matches!(&commands[1], ScriptCommand::PlaySound3D(s, p)
            if s == "boom" && *p == gizmo_math::Vec3::new(1.0, 2.5, 3.0)));
        assert!(matches!(&commands[2], ScriptCommand::StopSound(s) if s == "coin"));
    }
}
