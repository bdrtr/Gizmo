//! `fighter::` — start a fighting-game move, spend a hit, and read a fighter as the fight clock
//! has it.
//!
//! The writes queue commands. The reads look at the fighter's `FighterController` in the world
//! the hook was given:
//!
//! ```rhai
//! let s = fighter::state(id);          // () if that entity is not a fighter
//! s.health; s.max_health;              // numbers
//! s.player_id; s.blocking; s.crouching;
//! s.hitstop; s.hitstun; s.locked;      // the counters the fight clock spends, and their sum
//! s.move                               // () when neutral, otherwise:
//!   .name .frame .total .startup .active .recovery
//!   .attacking                         // inside the hitting window on THIS frame
//!   .damage .hitstun_on_hit .hitstop_on_hit
//!
//! for hit in fighter::hits() {         // the hits the engine resolved last frame
//!     let s = fighter::state(hit.victim);
//!     fighter::set_health(hit.victim, max(0.0, s.health - hit.damage));
//! }
//! if fighter::check_combo(id, ["Down", "Right", "LightPunch"], 8) { /* … */ }
//! ```
//!
//! A per-entity hook reads the fighter after the frame's first flush and before the frame's fixed
//! steps advance it: `s.move.frame` is where the move stood when this frame's steps had not yet
//! run — the value a script reacting to it should be looking at.

use crate::call::{add, frames, id, map, num, world, Outcome};
use crate::commands::{CommandQueue, ScriptCommand};
use gizmo_core::input::FrameActions;
use gizmo_core::World;
use gizmo_physics_core::components::fighter::FrameData;
use gizmo_physics_core::components::{FighterController, HitEvent};
use rhai::{Array, Dynamic, Module, FLOAT, INT};
use std::sync::Arc;

/// The `fighter` module.
pub(crate) fn module(queue: &Arc<CommandQueue>) -> Module {
    let mut m = Module::new();

    // `hitstun` and `hitstop` are optional trailing arguments: they are what the move inflicts
    // when it lands, and a move that does not name them takes `FrameData::default()`'s.
    let q = queue.clone();
    add(
        &mut m,
        "set_move",
        move |e: INT,
              name: &str,
              startup: INT,
              active: INT,
              recovery: INT,
              damage: Dynamic|
              -> Outcome<()> {
            let d = FrameData::default();
            let (stun, stop) = (INT::from(d.hitstun), INT::from(d.hitstop));
            set_move(
                &q,
                e,
                name,
                [startup, active, recovery, stun, stop],
                &damage,
            )
        },
    );
    let q = queue.clone();
    add(
        &mut m,
        "set_move",
        move |e: INT,
              name: &str,
              startup: INT,
              active: INT,
              recovery: INT,
              damage: Dynamic,
              hitstun: INT,
              hitstop: INT|
              -> Outcome<()> {
            set_move(
                &q,
                e,
                name,
                [startup, active, recovery, hitstun, hitstop],
                &damage,
            )
        },
    );
    // An assignment rather than a subtraction: the script reads `fighter::state(id).health` and
    // decides — a floor at zero, armour, a block that halves it — and none of that is the
    // engine's to guess.
    let q = queue.clone();
    add(
        &mut m,
        "set_health",
        move |e: INT, health: Dynamic| -> Outcome<()> {
            const CALL: &str = "fighter::set_health";
            q.push(ScriptCommand::SetFighterHealth(
                id(CALL, e)?,
                num(CALL, &health)?,
            ));
            Ok(())
        },
    );
    let q = queue.clone();
    add(
        &mut m,
        "apply_hitstop",
        move |e: INT, n: INT| -> Outcome<()> {
            const CALL: &str = "fighter::apply_hitstop";
            q.push(ScriptCommand::ApplyHitstop(id(CALL, e)?, frames(CALL, n)?));
            Ok(())
        },
    );
    let q = queue.clone();
    add(
        &mut m,
        "apply_hitstun",
        move |e: INT, n: INT| -> Outcome<()> {
            const CALL: &str = "fighter::apply_hitstun";
            q.push(ScriptCommand::ApplyHitstun(id(CALL, e)?, frames(CALL, n)?));
            Ok(())
        },
    );

    add(&mut m, "state", |e: INT| -> Outcome<Dynamic> {
        read("fighter::state", e, |f| state(f).into())
    });
    add(&mut m, "is_locked", |e: INT| -> Outcome<Dynamic> {
        read_or("fighter::is_locked", e, false.into(), |f| {
            f.is_locked().into()
        })
    });
    // Inside its hitting window right now — the one question frame data exists to answer.
    add(&mut m, "is_attacking", |e: INT| -> Outcome<Dynamic> {
        read_or("fighter::is_attacking", e, false.into(), |f| {
            (f.active_move.is_some() && f.is_in_active_window()).into()
        })
    });
    // How far through its move, `#{ frame, total }`; `()` when the fighter is neutral.
    add(&mut m, "move_frame", |e: INT| -> Outcome<Dynamic> {
        read("fighter::move_frame", e, |f| match &f.active_move {
            Some(active) => map([
                ("frame", INT::from(f.current_move_frame).into()),
                ("total", INT::from(active.frame_data.total_frames()).into()),
            ])
            .into(),
            None => Dynamic::UNIT,
        })
    });
    // The input buffer, newest frame first: each `#{ pressed, just_pressed, just_released }`, the
    // action names in each sorted, so two runs of a game list them alike.
    add(&mut m, "buffer", |e: INT| -> Outcome<Dynamic> {
        read("fighter::buffer", e, |f| {
            f.input_buffer
                .frames
                .iter()
                .map(|frame| Dynamic::from_map(buffer_frame(frame)))
                .collect::<Array>()
                .into()
        })
    });
    // Has `combo` gone down in order, newest last, with at most `max_gap` empty frames between
    // two of its inputs? The engine's own rule (`FighterInputBuffer::check_combo_strict`).
    add(
        &mut m,
        "check_combo",
        |e: INT, combo: Array, max_gap: INT| -> Outcome<bool> {
            const CALL: &str = "fighter::check_combo";
            let names = combo
                .iter()
                .map(|c| {
                    c.clone()
                        .into_string()
                        .map_err(|t| format!("{CALL}: an input is a name, not a {t}"))
                })
                .collect::<Result<Vec<String>, String>>()?;
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let gap = usize::try_from(max_gap)
                .map_err(|_| format!("{CALL}: max_gap {max_gap} is negative"))?;
            let e = id(CALL, e)?;
            world(CALL, |w| {
                with_fighter(w, e, |f| f.input_buffer.check_combo_strict(&names, gap))
                    .unwrap_or(false)
            })
        },
    );
    // The hits the engine resolved on the previous frame, oldest first; each a map of
    // `attacker`, `attacker_hitbox`, `victim`, `victim_hurtbox`, `damage`, `hitstun`, `hitstop`
    // and `move_name`.
    // The engine does not spend them: taking the health off is the script's job.
    add(&mut m, "hits", || -> Outcome<Array> {
        world("fighter::hits", |w| {
            w.try_get_resource::<gizmo_core::event::Events<HitEvent>>()
                .map(|events| events.iter().map(|h| Dynamic::from_map(hit(h))).collect())
                .unwrap_or_default()
        })
    });
    m
}

fn set_move(
    queue: &CommandQueue,
    e: INT,
    name: &str,
    [startup, active, recovery, hitstun, hitstop]: [INT; 5],
    damage: &Dynamic,
) -> Outcome<()> {
    const CALL: &str = "fighter::set_move";
    queue.push(ScriptCommand::SetFighterMove {
        id: id(CALL, e)?,
        name: name.to_string(),
        startup: frames(CALL, startup)?,
        active: frames(CALL, active)?,
        recovery: frames(CALL, recovery)?,
        damage: num(CALL, damage)?,
        hitstun: frames(CALL, hitstun)?,
        hitstop: frames(CALL, hitstop)?,
    });
    Ok(())
}

/// Answers `answer` about entity `id`'s fighter; `None` when it is not one.
fn with_fighter<R>(
    world: &World,
    id: u32,
    answer: impl FnOnce(&FighterController) -> R,
) -> Option<R> {
    let entity = world.entity(id)?;
    let fighters = world.query::<&FighterController>();
    fighters.get(entity).map(answer)
}

/// Reads entity `e`'s fighter: `()` when it is not one.
fn read(
    call: &str,
    e: INT,
    answer: impl FnOnce(&FighterController) -> Dynamic,
) -> Outcome<Dynamic> {
    read_or(call, e, Dynamic::UNIT, answer)
}

fn read_or(
    call: &str,
    e: INT,
    otherwise: Dynamic,
    answer: impl FnOnce(&FighterController) -> Dynamic,
) -> Outcome<Dynamic> {
    let e = id(call, e)?;
    world(call, |w| with_fighter(w, e, answer).unwrap_or(otherwise))
}

fn state(f: &FighterController) -> rhai::Map {
    let mut s = map([
        ("player_id", INT::from(f.player_id).into()),
        ("health", FLOAT::from(f.health).into()),
        ("max_health", FLOAT::from(f.max_health).into()),
        ("blocking", f.is_blocking.into()),
        ("crouching", f.is_crouching.into()),
        ("hitstop", INT::from(f.hitstop_frames).into()),
        ("hitstun", INT::from(f.hitstun_frames).into()),
        ("locked", f.is_locked().into()),
        ("move", Dynamic::UNIT),
    ]);
    if let Some(active) = &f.active_move {
        let fd = &active.frame_data;
        let move_state = map([
            ("name", active.name.clone().into()),
            ("frame", INT::from(f.current_move_frame).into()),
            ("total", INT::from(fd.total_frames()).into()),
            ("startup", INT::from(fd.startup).into()),
            ("active", INT::from(fd.active).into()),
            ("recovery", INT::from(fd.recovery).into()),
            ("damage", FLOAT::from(fd.damage).into()),
            // Named apart from `hitstun`/`hitstop` above: these are what the move INFLICTS when it
            // lands, not what this fighter is currently serving.
            ("hitstun_on_hit", INT::from(fd.hitstun).into()),
            ("hitstop_on_hit", INT::from(fd.hitstop).into()),
            ("attacking", f.is_in_active_window().into()),
        ]);
        s.insert("move".into(), move_state.into());
    }
    s
}

fn buffer_frame(frame: &FrameActions) -> rhai::Map {
    let names = |set: &std::collections::HashSet<String>| -> Dynamic {
        let mut sorted: Vec<&String> = set.iter().collect();
        sorted.sort();
        sorted
            .into_iter()
            .map(|n| Dynamic::from(n.clone()))
            .collect::<Array>()
            .into()
    };
    map([
        ("pressed", names(&frame.pressed)),
        ("just_pressed", names(&frame.just_pressed)),
        ("just_released", names(&frame.just_released)),
    ])
}

fn hit(h: &HitEvent) -> rhai::Map {
    map([
        ("attacker", INT::from(h.attacker.id()).into()),
        ("attacker_hitbox", INT::from(h.attacker_hitbox.id()).into()),
        ("victim", INT::from(h.victim.id()).into()),
        ("victim_hurtbox", INT::from(h.victim_hurtbox.id()).into()),
        ("damage", FLOAT::from(h.damage).into()),
        ("hitstun", INT::from(h.hitstun).into()),
        ("hitstop", INT::from(h.hitstop).into()),
        ("move_name", h.move_name.clone().into()),
    ])
}

#[cfg(test)]
mod tests {
    use crate::commands::ScriptCommand;
    use crate::testing::{run, run_reading};
    use gizmo_core::input::FrameActions;
    use gizmo_core::{Entity, World};
    use gizmo_physics_core::components::fighter::{CombatMove, FighterController, FrameData};
    use std::collections::HashSet;

    fn with_fighter(fighter: FighterController) -> (World, u32) {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, fighter);
        (world, e.id())
    }

    fn ask(world: &World, id: u32, expr: &str) -> String {
        run_reading(world, &expr.replace("ID", &id.to_string()))
    }

    /// Not a fighter at all: `()`, `false`, never an error. A script asking about the wrong id
    /// is the common case, not an exception.
    #[test]
    fn the_reads_have_quiet_answers_for_a_missing_fighter() {
        let world = World::new();
        assert_eq!(run_reading(&world, "type_of(fighter::state(1))"), "()");
        assert_eq!(run_reading(&world, "fighter::is_locked(1)"), "false");
        assert_eq!(run_reading(&world, "fighter::is_attacking(1)"), "false");
        assert_eq!(run_reading(&world, "type_of(fighter::move_frame(1))"), "()");
        assert_eq!(
            run_reading(&world, "fighter::check_combo(1, [\"a\"], 2)"),
            "false"
        );
        assert_eq!(run_reading(&world, "fighter::hits().len()"), "0");
    }

    /// The whole component, off a real world: the move in flight, the frame it is on, and the
    /// counters the fight clock spends.
    #[test]
    fn the_state_carries_the_move_in_flight_and_its_counters() {
        let mut frame_data = FrameData::default();
        frame_data.startup = 5;
        frame_data.active = 3;
        frame_data.recovery = 2;
        frame_data.damage = 8.0;
        frame_data.hitstun = 20;
        frame_data.hitstop = 5;
        let mut combat_move = CombatMove::default();
        combat_move.name = "Jab".to_string();
        combat_move.frame_data = frame_data;
        let mut fighter = FighterController::new(2);
        fighter.health = 73.5;
        fighter.is_crouching = true;
        fighter.active_move = Some(combat_move);
        fighter.current_move_frame = 6; // inside the 5..8 window
        fighter.apply_hitstop(4);
        let (world, id) = with_fighter(fighter);

        let ask = |expr: &str| ask(&world, id, expr);
        assert_eq!(ask("fighter::state(ID).player_id"), "2");
        assert_eq!(ask("fighter::state(ID).health"), "73.5");
        assert_eq!(ask("fighter::state(ID).max_health"), "100.0");
        assert_eq!(
            ask("let s = fighter::state(ID); `${s.crouching} ${s.blocking}`"),
            "true false"
        );
        assert_eq!(
            ask("let s = fighter::state(ID); `${s.hitstop} ${s.hitstun} ${s.locked}`"),
            "4 0 true"
        );
        assert_eq!(ask("fighter::state(ID).move.name"), "Jab");
        assert_eq!(
            ask("let m = fighter::state(ID).move; `${m.frame}/${m.total} ${m.startup} ${m.active} ${m.recovery}`"),
            "6/10 5 3 2"
        );
        assert_eq!(ask("fighter::state(ID).move.attacking"), "true");
        assert_eq!(
            ask("let m = fighter::state(ID).move; `${m.hitstun_on_hit} ${m.hitstop_on_hit}`"),
            "20 5",
            "what the move inflicts when it lands, not the fighter's own counters"
        );
        assert_eq!(ask("fighter::is_locked(ID)"), "true");
        assert_eq!(ask("fighter::is_attacking(ID)"), "true");
        assert_eq!(
            ask("let f = fighter::move_frame(ID); `${f.frame} ${f.total}`"),
            "6 10"
        );
    }

    /// A neutral fighter has no `move` at all, rather than a stale one.
    #[test]
    fn a_neutral_fighter_has_no_move() {
        let (world, id) = with_fighter(FighterController::new(1));
        assert_eq!(ask(&world, id, "type_of(fighter::state(ID).move)"), "()");
        assert_eq!(ask(&world, id, "fighter::is_attacking(ID)"), "false");
        assert_eq!(ask(&world, id, "type_of(fighter::move_frame(ID))"), "()");
    }

    /// The buffer carries the RELEASE edge too: without it a charge move — hold, then let go — is
    /// invisible to a script however carefully the buffer is filled.
    #[test]
    fn the_buffer_carries_the_release_edge() {
        let mut fighter = FighterController::new(1);
        fighter.input_buffer.frames.push_front(FrameActions {
            pressed: HashSet::new(),
            just_pressed: HashSet::new(),
            just_released: HashSet::from(["Back".to_string()]),
        });
        let (world, id) = with_fighter(fighter);
        assert_eq!(
            ask(
                &world,
                id,
                r#""Back" in fighter::buffer(ID)[0].just_released"#
            ),
            "true"
        );
    }

    /// `check_combo` is the engine's own rule: in order, newest last, the gap bounded exactly.
    #[test]
    fn check_combo_is_the_engines_rule() {
        let frame = |just: &[&str]| FrameActions {
            pressed: just.iter().map(|s| s.to_string()).collect(),
            just_pressed: just.iter().map(|s| s.to_string()).collect(),
            just_released: HashSet::new(),
        };
        // Oldest first: a, two empty frames, b — so a gap of exactly 2.
        let mut fighter = FighterController::new(1);
        for f in [frame(&["a"]), frame(&[]), frame(&[]), frame(&["b"])] {
            fighter.input_buffer.frames.push_front(f);
        }
        let (world, id) = with_fighter(fighter);
        assert_eq!(
            ask(&world, id, r#"fighter::check_combo(ID, ["a", "b"], 2)"#),
            "true"
        );
        assert_eq!(
            ask(&world, id, r#"fighter::check_combo(ID, ["a", "b"], 1)"#),
            "false"
        );
        assert_eq!(
            ask(&world, id, r#"fighter::check_combo(ID, ["b", "a"], 2)"#),
            "false"
        );
        assert_eq!(ask(&world, id, "fighter::check_combo(ID, [], 2)"), "false");
    }

    /// `HitEvent` is the event-based design's whole point: the engine says a hit connected and
    /// what it is worth, and a script that cannot see it has nothing to spend.
    #[test]
    fn a_script_reads_the_engines_hits() {
        use gizmo_core::event::Events;
        use gizmo_physics_core::components::HitEvent;

        let mut world = World::new();
        let mut queue = Events::<HitEvent>::new();
        queue.send(HitEvent {
            attacker: Entity::new(7, 0),
            attacker_hitbox: Entity::new(8, 0),
            victim: Entity::new(9, 0),
            victim_hurtbox: Entity::new(10, 0),
            damage: 12.0,
            hitstun: 20,
            hitstop: 5,
            move_name: "Jab".to_string(),
        });
        // `iter` reads the rotated buffer, so a frame has to have ended for the hit to be visible.
        queue.update();
        world.insert_resource(queue);
        assert_eq!(
            run_reading(
                &world,
                "let h = fighter::hits()[0]; \
                 `${h.attacker} ${h.attacker_hitbox} ${h.victim} ${h.victim_hurtbox} \
                  ${h.damage} ${h.hitstun} ${h.hitstop} ${h.move_name}`"
            ),
            "7 8 9 10 12.0 20 5 Jab"
        );
    }

    #[test]
    fn the_writes_queue_their_commands() {
        let commands = run(
            &World::new(),
            r#"
            fighter::set_move(1, "jab", 3, 2, 8, 5.5);
            fighter::set_move(1, "heavy", 6, 3, 12, 14, 30, 9);
            fighter::apply_hitstop(1, 6);
            fighter::apply_hitstun(2, 20);
            fighter::set_health(3, 61.5);
            "#,
        );
        let defaults = FrameData::default();
        assert!(matches!(
            &commands[0],
            ScriptCommand::SetFighterMove { id: 1, name, startup: 3, active: 2, recovery: 8, damage, hitstun, hitstop }
                if name == "jab" && *damage == 5.5 && *hitstun == defaults.hitstun && *hitstop == defaults.hitstop
        ));
        assert!(matches!(
            &commands[1],
            ScriptCommand::SetFighterMove { name, hitstun: 30, hitstop: 9, damage, .. }
                if name == "heavy" && *damage == 14.0
        ));
        assert!(matches!(commands[2], ScriptCommand::ApplyHitstop(1, 6)));
        assert!(matches!(commands[3], ScriptCommand::ApplyHitstun(2, 20)));
        assert!(matches!(commands[4], ScriptCommand::SetFighterHealth(3, h) if h == 61.5));
    }

    #[test]
    fn a_negative_frame_count_is_an_error() {
        let err = crate::testing::run_err(&World::new(), "fighter::apply_hitstop(1, -3);");
        assert!(
            err.contains("fighter::apply_hitstop") && err.contains("-3"),
            "{err}"
        );
    }
}
