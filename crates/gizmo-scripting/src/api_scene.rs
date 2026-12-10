//! `scene::`, `dialogue::`, `cutscene::`, `race::`, `camera::` — the game around the entities.
//!
//! All but `scene::`'s three reads queue a command that the HOST applies: saving and loading
//! scenes, showing dialogue, playing cutscenes, keeping a race and pointing the camera are not
//! this crate's to do, so `flush_commands` hands them back (see
//! [`ScriptCommand::script_call`](crate::ScriptCommand::script_call)).
//!
//! ```rhai
//! let door = scene::find_by_name("door");     // an id, or () if nothing has that name
//! dialogue::show("Ada", "The door is locked.");
//! camera::follow(player);
//! ```

use crate::api_entity::xyz;
use crate::call::{add, id, num, world, Outcome};
use crate::commands::{CommandQueue, ScriptCommand};
use rhai::{Array, Dynamic, Module, INT};
use std::sync::Arc;

/// How long `dialogue::show` keeps a line up when the script does not say, in seconds.
const DEFAULT_DIALOGUE_SECONDS: f32 = 3.0;
/// A checkpoint's radius when `race::add_checkpoint` is not given one, in metres.
const DEFAULT_CHECKPOINT_RADIUS: f32 = 5.0;

/// The five modules, by the name a script calls them under.
pub(crate) fn modules(queue: &Arc<CommandQueue>) -> [(&'static str, Module); 5] {
    [
        ("scene", scene(queue)),
        ("dialogue", dialogue(queue)),
        ("cutscene", cutscene(queue)),
        ("race", race(queue)),
        ("camera", camera(queue)),
    ]
}

/// Queues `command()` for a call with no arguments.
fn push0(m: &mut Module, queue: &Arc<CommandQueue>, name: &str, command: fn() -> ScriptCommand) {
    let q = queue.clone();
    add(m, name, move || -> Outcome<()> {
        q.push(command());
        Ok(())
    });
}

/// Queues `command(text)` for a call taking one string.
fn push_text(
    m: &mut Module,
    queue: &Arc<CommandQueue>,
    name: &str,
    command: fn(String) -> ScriptCommand,
) {
    let q = queue.clone();
    add(m, name, move |text: &str| -> Outcome<()> {
        q.push(command(text.to_string()));
        Ok(())
    });
}

fn scene(queue: &Arc<CommandQueue>) -> Module {
    let mut m = Module::new();
    push_text(&mut m, queue, "save", ScriptCommand::SaveScene);
    push_text(&mut m, queue, "load", ScriptCommand::LoadScene);
    // Every live entity's id, in the world's order.
    add(&mut m, "get_all_entities", || -> Outcome<Array> {
        world("scene::get_all_entities", |w| {
            w.iter_alive_entities()
                .into_iter()
                .map(|e| Dynamic::from(INT::from(e.id())))
                .collect()
        })
    });
    add(&mut m, "entity_count", || -> Outcome<INT> {
        world("scene::entity_count", |w| {
            INT::try_from(w.iter_alive_entities().len()).unwrap_or(INT::MAX)
        })
    });
    // The id of the entity with this name; with several, the last in the world's order.
    add(&mut m, "find_by_name", |name: &str| -> Outcome<Dynamic> {
        world("scene::find_by_name", |w| {
            w.query::<(gizmo_core::Entity, &gizmo_core::EntityName)>()
                .iter()
                .filter(|(_, n)| n.0 == name)
                .last()
                .map_or(Dynamic::UNIT, |(e, _)| INT::from(e.id()).into())
        })
    });
    m
}

fn dialogue(queue: &Arc<CommandQueue>) -> Module {
    let mut m = Module::new();
    let q = queue.clone();
    add(
        &mut m,
        "show",
        move |speaker: &str, text: &str| -> Outcome<()> {
            q.push(ScriptCommand::ShowDialogue {
                speaker: speaker.to_string(),
                text: text.to_string(),
                duration: DEFAULT_DIALOGUE_SECONDS,
            });
            Ok(())
        },
    );
    let q = queue.clone();
    add(
        &mut m,
        "show",
        move |speaker: &str, text: &str, seconds: Dynamic| -> Outcome<()> {
            q.push(ScriptCommand::ShowDialogue {
                speaker: speaker.to_string(),
                text: text.to_string(),
                duration: num("dialogue::show", &seconds)?,
            });
            Ok(())
        },
    );
    push0(&mut m, queue, "hide", || ScriptCommand::HideDialogue);
    m
}

fn cutscene(queue: &Arc<CommandQueue>) -> Module {
    let mut m = Module::new();
    push_text(&mut m, queue, "play", ScriptCommand::TriggerCutscene);
    push0(&mut m, queue, "stop", || ScriptCommand::EndCutscene);
    m
}

fn race(queue: &Arc<CommandQueue>) -> Module {
    let mut m = Module::new();
    let q = queue.clone();
    add(
        &mut m,
        "add_checkpoint",
        move |e: INT, x: Dynamic, y: Dynamic, z: Dynamic| -> Outcome<()> {
            const CALL: &str = "race::add_checkpoint";
            q.push(ScriptCommand::AddCheckpoint {
                id: id(CALL, e)?,
                position: xyz(CALL, &x, &y, &z)?,
                radius: DEFAULT_CHECKPOINT_RADIUS,
            });
            Ok(())
        },
    );
    let q = queue.clone();
    add(
        &mut m,
        "add_checkpoint",
        move |e: INT, x: Dynamic, y: Dynamic, z: Dynamic, radius: Dynamic| -> Outcome<()> {
            const CALL: &str = "race::add_checkpoint";
            q.push(ScriptCommand::AddCheckpoint {
                id: id(CALL, e)?,
                position: xyz(CALL, &x, &y, &z)?,
                radius: num(CALL, &radius)?,
            });
            Ok(())
        },
    );
    let q = queue.clone();
    add(
        &mut m,
        "activate_checkpoint",
        move |e: INT| -> Outcome<()> {
            q.push(ScriptCommand::ActivateCheckpoint(id(
                "race::activate_checkpoint",
                e,
            )?));
            Ok(())
        },
    );
    push_text(&mut m, queue, "finish", |winner_name| {
        ScriptCommand::FinishRace { winner_name }
    });
    push0(&mut m, queue, "reset", || ScriptCommand::ResetRace);
    push0(&mut m, queue, "start", || ScriptCommand::StartRace);
    m
}

fn camera(queue: &Arc<CommandQueue>) -> Module {
    let mut m = Module::new();
    let q = queue.clone();
    add(&mut m, "follow", move |e: INT| -> Outcome<()> {
        q.push(ScriptCommand::SetCameraTarget(id("camera::follow", e)?));
        Ok(())
    });
    let q = queue.clone();
    add(&mut m, "set_fov", move |degrees: Dynamic| -> Outcome<()> {
        q.push(ScriptCommand::SetCameraFov(num(
            "camera::set_fov",
            &degrees,
        )?));
        Ok(())
    });
    m
}

#[cfg(test)]
mod tests {
    use crate::commands::ScriptCommand;
    use crate::testing::{run, run_reading};
    use gizmo_core::World;

    /// `ScriptCommand::script_call` names the call that queued the command: run each of these
    /// modules' calls and read the name back.
    #[test]
    fn each_command_is_named_for_the_call_that_queued_it() {
        for call in [
            "scene::save(\"a\")",
            "scene::load(\"a\")",
            "dialogue::show(\"a\", \"b\")",
            "dialogue::hide()",
            "cutscene::play(\"a\")",
            "cutscene::stop()",
            "race::start()",
            "race::finish(\"Ada\")",
            "race::reset()",
            "race::add_checkpoint(1, 0, 0, 0, 1)",
            "race::activate_checkpoint(1)",
            "camera::follow(1)",
            "camera::set_fov(60)",
        ] {
            let commands = run(&World::new(), &format!("{call};"));
            assert_eq!(commands.len(), 1, "{call} queued {commands:?}");
            let name = call.split('(').next().unwrap();
            assert_eq!(
                commands[0].script_call(),
                name,
                "{call} queued {:?}",
                commands[0]
            );
        }
    }

    #[test]
    fn dialogue_and_checkpoints_take_their_optional_last_argument() {
        let commands = run(
            &World::new(),
            r#"
            dialogue::show("Ada", "merhaba");
            dialogue::show("Ada", "hoşça kal", 1.5);
            race::add_checkpoint(1, 0, 0, 0);
            race::add_checkpoint(2, 1, 2, 3, 12);
            "#,
        );
        assert!(matches!(
            &commands[0],
            ScriptCommand::ShowDialogue { speaker, text, duration }
                if speaker == "Ada" && text == "merhaba" && *duration == super::DEFAULT_DIALOGUE_SECONDS
        ));
        assert!(
            matches!(&commands[1], ScriptCommand::ShowDialogue { duration, .. } if *duration == 1.5)
        );
        assert!(matches!(
            &commands[2],
            ScriptCommand::AddCheckpoint { id: 1, radius, .. } if *radius == super::DEFAULT_CHECKPOINT_RADIUS
        ));
        assert!(matches!(
            &commands[3],
            ScriptCommand::AddCheckpoint { id: 2, position, radius }
                if *position == gizmo_math::Vec3::new(1.0, 2.0, 3.0) && *radius == 12.0
        ));
    }

    #[test]
    fn scene_finds_entities_by_name_and_counts_them() {
        let mut world = World::new();
        let a = world.spawn();
        world.add_component(a, gizmo_core::EntityName::new("kapi"));
        let _unnamed = world.spawn();
        assert_eq!(
            run_reading(&world, "scene::find_by_name(\"kapi\")"),
            a.id().to_string()
        );
        assert_eq!(
            run_reading(&world, "type_of(scene::find_by_name(\"yok\"))"),
            "()"
        );
        assert_eq!(run_reading(&world, "scene::entity_count()"), "2");
        assert_eq!(run_reading(&world, "scene::get_all_entities().len()"), "2");
    }
}
