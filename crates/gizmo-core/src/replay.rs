//! A run recorded as the commands that drove it, and played again from them.
//!
//! A simulation that changes only through commands, applied at fixed steps in one order, is the
//! same run again from the same start and the same commands — on one platform, bit for bit. A
//! [`Replay`] is that: the game's own `header` (what to set up: map, seed, players, version), every
//! command in the order applied with the step it was applied at ([`Stamped`]), and the
//! simulation's state hash at [`Checkpoint`]s, so a replay that no longer plays the same — the
//! game changed, a command was lost — says so, and at which step, instead of quietly showing
//! another match.
//!
//! - [`Recorder`] builds one as the run goes: [`Recorder::record`] each command as it is applied,
//!   [`Recorder::stepped`] after each step (a checkpoint every `every` steps, its hash asked for
//!   only then).
//! - [`Playback`] plays one: [`Playback::due`] gives the commands to apply at a step,
//!   [`Playback::check`] compares the state hash at a checkpoint, [`Playback::finished`] says the
//!   recorded run is over.
//! - [`Replay::to_ron`] / [`Replay::from_ron`] (and [`Replay::save`] / [`Replay::load`]) keep it as
//!   text; a replay of another container `FORMAT` is refused.
//!
//! What is not here: running the simulation (the game's), and how fast a replay is watched — a
//! speed is the game's clock running more steps a frame, which this neither knows nor needs to.
//! Nothing here hashes the world either: the hash is the game's, over what its simulation owns.

use std::fmt;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// The container's version: a replay written by another is refused, whatever its header says.
pub const FORMAT: u32 = 1;

/// A command and the step it was applied at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stamped<C> {
    /// The step it was applied at.
    pub step: u64,
    /// The game's command.
    pub command: C,
}

/// The simulation's state hash after a step, as recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkpoint {
    /// The step after which it was taken.
    pub step: u64,
    /// The game's state hash then.
    pub hash: u64,
}

/// A recorded run: see the module's notes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Replay<H, C> {
    /// [`FORMAT`] when written.
    pub format: u32,
    /// The game's: what to set up before the first step.
    pub header: H,
    /// Every command, in the order applied; their steps never go back.
    pub commands: Vec<Stamped<C>>,
    /// The state hash every so many steps, in step order.
    pub checkpoints: Vec<Checkpoint>,
    /// The last step the run took.
    pub last_step: u64,
}

/// Why a replay could not be kept, read, or recorded to.
#[derive(Debug)]
pub enum ReplayError {
    /// The file could not be read or written.
    Io(std::io::Error),
    /// Not a replay of these types, or not RON.
    Format(String),
    /// Written by another container version.
    Version {
        /// The replay's.
        found: u32,
        /// This build's [`FORMAT`].
        expected: u32,
    },
    /// A command stamped before one already recorded, or a step before one already run.
    OutOfOrder {
        /// The step refused.
        step: u64,
        /// The latest step already recorded.
        after: u64,
    },
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReplayError::Io(e) => write!(f, "replay: {e}"),
            ReplayError::Format(e) => write!(f, "replay: not a replay of this game: {e}"),
            ReplayError::Version { found, expected } => write!(
                f,
                "replay: written by container format {found}, this reads {expected}"
            ),
            ReplayError::OutOfOrder { step, after } => {
                write!(f, "replay: step {step} recorded after step {after}")
            }
        }
    }
}

impl std::error::Error for ReplayError {}

impl From<std::io::Error> for ReplayError {
    fn from(e: std::io::Error) -> Self {
        ReplayError::Io(e)
    }
}

/// Where a replay stopped playing the same: the recorded hash at `step`, and the one found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Divergence {
    /// The checkpoint's step.
    pub step: u64,
    /// The hash recorded there.
    pub recorded: u64,
    /// The hash the run played again has there.
    pub found: u64,
}

impl fmt::Display for Divergence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the replay plays differently from step {} on (state hash {:016x}, recorded {:016x})",
            self.step, self.found, self.recorded
        )
    }
}

impl<H, C> Replay<H, C> {
    /// An empty replay of a run set up as `header` says, before its first step.
    pub fn new(header: H) -> Self {
        Self {
            format: FORMAT,
            header,
            commands: Vec::new(),
            checkpoints: Vec::new(),
            last_step: 0,
        }
    }
}

impl<H: Serialize, C: Serialize> Replay<H, C> {
    /// The replay as RON, a command to a line.
    pub fn to_ron(&self) -> Result<String, ReplayError> {
        let config = ron::ser::PrettyConfig::new()
            .depth_limit(2)
            .separate_tuple_members(false)
            .enumerate_arrays(false);
        ron::ser::to_string_pretty(self, config).map_err(|e| ReplayError::Format(e.to_string()))
    }

    /// Writes [`Replay::to_ron`] to `path`.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), ReplayError> {
        Ok(std::fs::write(path, self.to_ron()?)?)
    }
}

impl<H: DeserializeOwned, C: DeserializeOwned> Replay<H, C> {
    /// A replay read from RON; one of another [`FORMAT`] is refused before its body is read.
    pub fn from_ron(text: &str) -> Result<Self, ReplayError> {
        #[derive(Deserialize)]
        struct Format {
            format: u32,
        }
        // Only the version first, every other field passed over: a later container's body may not
        // parse as this one's.
        let found = ron::from_str::<Format>(text)
            .map(|f| f.format)
            .map_err(|e| ReplayError::Format(e.to_string()))?;
        if found != FORMAT {
            return Err(ReplayError::Version {
                found,
                expected: FORMAT,
            });
        }
        ron::from_str(text).map_err(|e| ReplayError::Format(e.to_string()))
    }

    /// Reads [`Replay::from_ron`] from `path`.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ReplayError> {
        Self::from_ron(&std::fs::read_to_string(path)?)
    }
}

/// Builds a [`Replay`] as the run goes.
#[derive(Clone, Debug)]
pub struct Recorder<H, C> {
    replay: Replay<H, C>,
    every: u64,
}

impl<H, C> Recorder<H, C> {
    /// Records a run set up as `header` says, with a checkpoint every `every` steps (at least 1).
    pub fn new(header: H, every: u64) -> Self {
        Self {
            replay: Replay::new(header),
            every: every.max(1),
        }
    }

    /// `command`, applied at `step`. Refused if stamped before a command or a step already
    /// recorded: a replay's steps never go back.
    pub fn record(&mut self, step: u64, command: C) -> Result<(), ReplayError> {
        let after = self
            .replay
            .commands
            .last()
            .map_or(0, |c| c.step)
            .max(self.replay.last_step);
        if step < after {
            return Err(ReplayError::OutOfOrder { step, after });
        }
        self.replay.commands.push(Stamped { step, command });
        Ok(())
    }

    /// `step` has run: the run's last step, and at every `every`th a checkpoint of `hash()`,
    /// which is asked for then only. Refused for a step before the last.
    pub fn stepped(&mut self, step: u64, hash: impl FnOnce() -> u64) -> Result<(), ReplayError> {
        if step < self.replay.last_step {
            return Err(ReplayError::OutOfOrder {
                step,
                after: self.replay.last_step,
            });
        }
        self.replay.last_step = step;
        if step.is_multiple_of(self.every)
            && self.replay.checkpoints.last().is_none_or(|c| c.step < step)
        {
            self.replay
                .checkpoints
                .push(Checkpoint { step, hash: hash() });
        }
        Ok(())
    }

    /// The replay so far (to keep one while the run goes on).
    pub fn replay(&self) -> &Replay<H, C> {
        &self.replay
    }

    /// The replay, the run over.
    pub fn finish(self) -> Replay<H, C> {
        self.replay
    }
}

/// Plays a [`Replay`] back, a step at a time.
#[derive(Clone, Debug)]
pub struct Playback<H, C> {
    replay: Replay<H, C>,
    /// The next command to give, and the next checkpoint to compare.
    next: usize,
    next_check: usize,
    checked: usize,
}

impl<H, C> Playback<H, C> {
    /// Plays `replay` from its first step.
    pub fn new(replay: Replay<H, C>) -> Self {
        Self {
            replay,
            next: 0,
            next_check: 0,
            checked: 0,
        }
    }

    /// What the run was set up as.
    pub fn header(&self) -> &H {
        &self.replay.header
    }

    /// The replay being played.
    pub fn replay(&self) -> &Replay<H, C> {
        &self.replay
    }

    /// The commands to apply at `step`, in their recorded order: those stamped with it, and any
    /// stamped earlier not yet given (a step passed over).
    pub fn due(&mut self, step: u64) -> &[Stamped<C>] {
        let from = self.next;
        let commands = &self.replay.commands;
        while self.next < commands.len() && commands[self.next].step <= step {
            self.next += 1;
        }
        &commands[from..self.next]
    }

    /// After `step` has run: if it has a checkpoint, `hash()` against it. A checkpoint of a step
    /// already passed, never checked, is passed over (not counted as checked).
    pub fn check(&mut self, step: u64, hash: impl FnOnce() -> u64) -> Result<(), Divergence> {
        let points = &self.replay.checkpoints;
        while self.next_check < points.len() && points[self.next_check].step < step {
            self.next_check += 1;
        }
        let Some(point) = points
            .get(self.next_check)
            .filter(|p| p.step == step)
            .copied()
        else {
            return Ok(());
        };
        self.next_check += 1;
        let found = hash();
        if found != point.hash {
            return Err(Divergence {
                step,
                recorded: point.hash,
                found,
            });
        }
        self.checked += 1;
        Ok(())
    }

    /// How many checkpoints have matched so far.
    pub fn checked(&self) -> usize {
        self.checked
    }

    /// Whether the recorded run is over at `step`.
    pub fn finished(&self, step: u64) -> bool {
        step >= self.replay.last_step
    }

    /// How far through the recorded run `step` is, 0 to 1.
    pub fn progress(&self, step: u64) -> f32 {
        if self.replay.last_step == 0 {
            1.0
        } else {
            (step as f64 / self.replay.last_step as f64).min(1.0) as f32
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A toy simulation: counters a command adds to, a step that mixes them.
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    enum Order {
        Add { counter: usize, by: i64 },
        Swap(usize, usize),
    }

    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    struct Setup {
        counters: usize,
        seed: u64,
    }

    struct Sim {
        counters: Vec<i64>,
        step: u64,
    }

    impl Sim {
        fn new(setup: &Setup) -> Self {
            Self {
                counters: (0..setup.counters as i64)
                    .map(|i| i * setup.seed as i64)
                    .collect(),
                step: 0,
            }
        }

        fn apply(&mut self, order: &Order) {
            match *order {
                Order::Add { counter, by } => self.counters[counter] += by,
                Order::Swap(a, b) => self.counters.swap(a, b),
            }
        }

        fn step(&mut self) {
            self.step += 1;
            let n = self.counters.len();
            for i in 0..n {
                let next = self.counters[(i + 1) % n];
                self.counters[i] = self.counters[i].wrapping_mul(31).wrapping_add(next) % 1_000_003;
            }
        }

        fn hash(&self) -> u64 {
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for v in std::iter::once(self.step as i64).chain(self.counters.iter().copied()) {
                for b in v.to_le_bytes() {
                    h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
                }
            }
            h
        }
    }

    /// A run of `steps` with orders from a fixed sequence, recorded.
    fn recorded(steps: u64) -> (Replay<Setup, Order>, u64) {
        let setup = Setup {
            counters: 8,
            seed: 7,
        };
        let mut sim = Sim::new(&setup);
        let mut recorder = Recorder::new(setup, 50);
        let mut dice: u64 = 1;
        for _ in 0..steps {
            let step = sim.step + 1;
            for _ in 0..(dice % 3) {
                dice = dice
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let order = if dice.is_multiple_of(5) {
                    Order::Swap((dice >> 8) as usize % 8, (dice >> 16) as usize % 8)
                } else {
                    Order::Add {
                        counter: (dice >> 8) as usize % 8,
                        by: (dice >> 20) as i64 % 100,
                    }
                };
                sim.apply(&order);
                recorder.record(step, order).unwrap();
            }
            dice = dice.wrapping_add(17);
            sim.step();
            recorder.stepped(sim.step, || sim.hash()).unwrap();
        }
        (recorder.finish(), sim.hash())
    }

    /// Plays `replay` to its end: the final hash, or where it went another way.
    fn played(replay: Replay<Setup, Order>) -> Result<(u64, usize), Divergence> {
        let mut sim = Sim::new(&replay.header);
        let mut playback = Playback::new(replay);
        while !playback.finished(sim.step) {
            let step = sim.step + 1;
            for c in playback.due(step).to_vec() {
                sim.apply(&c.command);
            }
            sim.step();
            playback.check(sim.step, || sim.hash())?;
        }
        Ok((sim.hash(), playback.checked()))
    }

    #[test]
    fn a_run_played_again_from_its_commands_ends_the_same_and_matches_every_checkpoint() {
        let (replay, end) = recorded(1000);
        assert_eq!(replay.checkpoints.len(), 20, "a checkpoint every 50 steps");
        assert_eq!(replay.last_step, 1000);
        assert!(replay.commands.windows(2).all(|w| w[0].step <= w[1].step));
        assert_eq!(played(replay), Ok((end, 20)));
    }

    #[test]
    fn a_replay_kept_as_text_reads_back_the_same_and_plays_the_same() {
        let (replay, end) = recorded(300);
        let text = replay.to_ron().unwrap();
        assert!(
            text.lines().count() > replay.commands.len(),
            "a command to a line"
        );
        let back: Replay<Setup, Order> = Replay::from_ron(&text).unwrap();
        assert_eq!(back, replay);
        assert_eq!(played(back).map(|r| r.0), Ok(end));
        let dir = std::env::temp_dir().join(format!("gizmo-replay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("run.ron");
        replay.save(&path).unwrap();
        assert_eq!(Replay::<Setup, Order>::load(&path).unwrap(), replay);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_command_changed_is_caught_at_the_first_checkpoint_after_it() {
        let (mut replay, _) = recorded(1000);
        let i = replay
            .commands
            .iter()
            .position(|c| c.step > 420 && matches!(c.command, Order::Add { .. }))
            .unwrap();
        let at = replay.commands[i].step;
        if let Order::Add { by, .. } = &mut replay.commands[i].command {
            *by += 1;
        }
        let first = at.div_ceil(50) * 50;
        let wrong = played(replay).unwrap_err();
        assert_eq!(wrong.step, first, "changed at step {at}");
        assert_ne!(wrong.found, wrong.recorded);
        assert!(wrong.to_string().contains(&format!("step {first}")));
    }

    #[test]
    fn a_lost_command_is_caught_too() {
        let (mut replay, _) = recorded(400);
        let lost = replay.commands.remove(replay.commands.len() / 2);
        assert!(played(replay).unwrap_err().step >= lost.step);
    }

    #[test]
    fn commands_come_out_at_their_step_in_order_and_a_step_passed_over_gives_its_own_late() {
        let mut replay = Replay::new(());
        replay.commands = vec![
            Stamped {
                step: 1,
                command: 'a',
            },
            Stamped {
                step: 1,
                command: 'b',
            },
            Stamped {
                step: 3,
                command: 'c',
            },
            Stamped {
                step: 5,
                command: 'd',
            },
        ];
        replay.last_step = 6;
        let mut playback = Playback::new(replay);
        let given = |p: &mut Playback<(), char>, step| {
            p.due(step).iter().map(|c| c.command).collect::<String>()
        };
        assert_eq!(given(&mut playback, 1), "ab");
        assert_eq!(given(&mut playback, 2), "");
        assert_eq!(
            given(&mut playback, 4),
            "c",
            "step 3 passed over: its command at 4"
        );
        assert_eq!(given(&mut playback, 5), "d");
        assert_eq!(given(&mut playback, 6), "");
        assert!(!playback.finished(5) && playback.finished(6));
        assert_eq!((playback.progress(3), playback.progress(9)), (0.5, 1.0));
    }

    #[test]
    fn steps_that_go_back_are_refused_and_a_checkpoint_hash_is_asked_for_only_at_one() {
        let mut recorder: Recorder<(), u8> = Recorder::new((), 10);
        recorder.record(3, 1).unwrap();
        assert!(matches!(
            recorder.record(2, 1),
            Err(ReplayError::OutOfOrder { step: 2, after: 3 })
        ));
        let mut asked = 0;
        for step in 1..=25 {
            recorder
                .stepped(step, || {
                    asked += 1;
                    step * 7
                })
                .unwrap();
        }
        assert_eq!(asked, 2, "at steps 10 and 20");
        assert!(matches!(
            recorder.stepped(24, || 0),
            Err(ReplayError::OutOfOrder { .. })
        ));
        assert!(matches!(
            recorder.record(24, 1),
            Err(ReplayError::OutOfOrder {
                step: 24,
                after: 25
            })
        ));
        let replay = recorder.finish();
        assert_eq!(
            replay.checkpoints,
            [
                Checkpoint { step: 10, hash: 70 },
                Checkpoint {
                    step: 20,
                    hash: 140
                }
            ]
        );
        assert_eq!(replay.last_step, 25);
    }

    #[test]
    fn a_replay_of_another_container_format_or_of_other_types_is_refused() {
        let (replay, _) = recorded(60);
        let text = replay
            .to_ron()
            .unwrap()
            .replacen(&format!("format: {FORMAT}"), "format: 99", 1);
        assert!(matches!(
            Replay::<Setup, Order>::from_ron(&text),
            Err(ReplayError::Version {
                found: 99,
                expected: FORMAT
            })
        ));
        let other = Replay::<Setup, String>::from_ron(&replay.to_ron().unwrap());
        assert!(matches!(other, Err(ReplayError::Format(_))), "{other:?}");
        assert!(matches!(
            Replay::<Setup, Order>::from_ron("not a replay"),
            Err(ReplayError::Format(_))
        ));
    }
}
