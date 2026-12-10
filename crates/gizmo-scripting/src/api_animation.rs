//! `animation::` — skeletal playback: start a clip, set its speed, and read what is playing.
//!
//! ```rhai
//! if !animation::is_playing(id, "run") { animation::play(id, "run"); }  // cross-fades, loops
//! animation::play(id, "punch", 0.05, false);                           // a one-shot
//! let s = animation::state(id);   // () if that entity has no player, otherwise:
//! s.clip; s.time; s.duration; s.speed; s.looping; s.clips
//! ```
//!
//! `s.clips` is what lets a script choose: a clip name that does not exist is ignored by the
//! engine with a warning, so a script that wants to be robust checks the list rather than hoping.

use crate::call::{add, id, map, num, world, Outcome};
use crate::commands::{CommandQueue, ScriptCommand};
use gizmo_animation::skeletal::AnimationPlayer;
use rhai::{Array, Dynamic, Module, FLOAT, INT};
use std::sync::Arc;

/// Cross-fade used when a script does not name one, in seconds.
///
/// Not zero: a clip switch with no blend is a visible pop, and a script saying
/// `animation::play(id, "run")` is asking for the ordinary thing. Name a blend to override it,
/// `0` included.
const DEFAULT_BLEND: f32 = 0.2;

/// The `animation` module.
pub(crate) fn module(queue: &Arc<CommandQueue>) -> Module {
    let mut m = Module::new();
    let q = queue.clone();
    add(&mut m, "play", move |e: INT, clip: &str| -> Outcome<()> {
        play(&q, e, clip, DEFAULT_BLEND, true)
    });
    let q = queue.clone();
    add(
        &mut m,
        "play",
        move |e: INT, clip: &str, blend: Dynamic| -> Outcome<()> {
            play(&q, e, clip, num("animation::play", &blend)?, true)
        },
    );
    let q = queue.clone();
    add(
        &mut m,
        "play",
        move |e: INT, clip: &str, blend: Dynamic, looping: bool| -> Outcome<()> {
            play(&q, e, clip, num("animation::play", &blend)?, looping)
        },
    );
    let q = queue.clone();
    add(
        &mut m,
        "set_speed",
        move |e: INT, speed: Dynamic| -> Outcome<()> {
            const CALL: &str = "animation::set_speed";
            q.push(ScriptCommand::SetAnimationSpeed(
                id(CALL, e)?,
                num(CALL, &speed)?,
            ));
            Ok(())
        },
    );

    add(&mut m, "state", |e: INT| -> Outcome<Dynamic> {
        read("animation::state", e, |p| state(p).into())
    });
    // The clip playing right now; `()` with no player, or with a clip index out of range, which
    // the engine treats as a supported state.
    add(&mut m, "clip", |e: INT| -> Outcome<Dynamic> {
        read("animation::clip", e, |p| {
            p.current_clip()
                .map_or(Dynamic::UNIT, |c| c.name.clone().into())
        })
    });
    // Is `clip` the one playing? The question a script asks before switching, since re-selecting
    // the active clip is deliberately a no-op in the engine.
    add(
        &mut m,
        "is_playing",
        |e: INT, clip: &str| -> Outcome<Dynamic> {
            read("animation::is_playing", e, |p| {
                p.current_clip().is_some_and(|c| c.name == clip).into()
            })
            .map(|answer| {
                if answer.is_unit() {
                    false.into()
                } else {
                    answer
                }
            })
        },
    );
    m
}

fn play(queue: &CommandQueue, e: INT, clip: &str, blend: f32, looping: bool) -> Outcome<()> {
    queue.push(ScriptCommand::PlayAnimation {
        id: id("animation::play", e)?,
        name: clip.to_string(),
        blend,
        loop_anim: looping,
    });
    Ok(())
}

/// Reads entity `e`'s player: `()` when it has none.
fn read(call: &str, e: INT, answer: impl FnOnce(&AnimationPlayer) -> Dynamic) -> Outcome<Dynamic> {
    let e = id(call, e)?;
    world(call, |w| {
        let Some(entity) = w.entity(e) else {
            return Dynamic::UNIT;
        };
        let players = w.query::<&AnimationPlayer>();
        players.get(entity).map_or(Dynamic::UNIT, answer)
    })
}

fn state(p: &AnimationPlayer) -> rhai::Map {
    let clips: Array = p
        .animations
        .iter()
        .map(|c| Dynamic::from(c.name.clone()))
        .collect();
    let (clip, duration) = match p.current_clip() {
        Some(c) => (c.name.clone().into(), FLOAT::from(c.duration).into()),
        None => (Dynamic::UNIT, Dynamic::UNIT),
    };
    map([
        ("clip", clip),
        ("duration", duration),
        ("time", FLOAT::from(p.current_time).into()),
        ("speed", FLOAT::from(p.speed).into()),
        ("looping", p.loop_anim.into()),
        ("clips", clips.into()),
    ])
}

#[cfg(test)]
mod tests {
    use crate::commands::ScriptCommand;
    use crate::testing::{run, run_reading};
    use gizmo_core::World;

    /// `animation::play` fills in the ordinary case — a cross-fade and a loop — and takes an
    /// override for either. A one-shot attack clip is the reason the override exists.
    #[test]
    fn play_defaults_to_a_looping_cross_fade_and_takes_overrides() {
        let commands = run(
            &World::new(),
            r#"
            animation::play(1, "run");
            animation::play(2, "punch", 0.05, false);
            animation::play(3, "walk", 0);
            animation::set_speed(1, 1.5);
            "#,
        );
        assert!(matches!(
            &commands[0],
            ScriptCommand::PlayAnimation { id: 1, name, blend, loop_anim: true }
                if name == "run" && *blend == super::DEFAULT_BLEND
        ));
        assert!(matches!(
            &commands[1],
            ScriptCommand::PlayAnimation { id: 2, name, blend, loop_anim: false }
                if name == "punch" && *blend == 0.05
        ));
        assert!(matches!(
            &commands[2],
            ScriptCommand::PlayAnimation { id: 3, blend, loop_anim: true, .. } if *blend == 0.0
        ));
        assert!(matches!(commands[3], ScriptCommand::SetAnimationSpeed(1, s) if s == 1.5));
    }

    /// No player: `()`, `()`, `false`.
    #[test]
    fn the_reads_have_quiet_answers_for_a_missing_player() {
        let world = World::new();
        assert_eq!(run_reading(&world, "type_of(animation::state(1))"), "()");
        assert_eq!(run_reading(&world, "type_of(animation::clip(1))"), "()");
        assert_eq!(
            run_reading(&world, "animation::is_playing(1, \"run\")"),
            "false"
        );
    }
}
