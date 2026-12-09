//! # Tekrar — a match recorded as its commands and watched again
//!
//! Twelve tokens on a 64 m field, six blue and six red, moved only by commands: an autopilot gives
//! them orders for a minute (go there; follow that one), the simulation steps at 20 Hz in whole
//! centimetres, and a `gizmo::core::replay::Recorder` keeps each command with the step it was
//! applied at and the state's hash every second. Then the run is played again from the commands
//! alone — the tokens' starting places are the replay's header — at one, two or four times speed,
//! each checkpoint's hash compared as it passes.
//!
//! | input | does |
//! |---|---|
//! | **1 / 2 / 4** | watch the recording again at that speed |
//! | **Space** | record a new minute |
//!
//! A speed is the clock's business, not the replay's: the frame's time times the speed, in integer
//! nanoseconds, gives the steps to run, each with the commands `Playback::due` gives for it.
//!
//! `tekrar --test` opens no window. It records a minute of play (1 200 steps), keeps it as text and
//! reads it back, and watches it at ×1, ×2 and ×4 at 60 frames a second: every checkpoint must match,
//! the end must be the recorded run's, and the frames taken must be a minute's divided by the speed.
//! Then it changes one recorded order by a centimetre and checks the playback stops at the first
//! checkpoint after it, and drops one and checks the same.
//!
//! ## What the engine lacked (found writing this)
//!
//! - **No replay of commands.** Input could be recorded frame by frame (`PlaybackData`), which
//!   replays a window's keys, not a simulation's orders — and nothing said when a replay stopped
//!   playing the same. **Fixed:** `gizmo_core::replay` (`Replay`, `Recorder`, `Playback`,
//!   `Checkpoint`, `Divergence`).

use gizmo::core::input::Input;
use gizmo::core::replay::{Playback, Recorder, Replay};
use gizmo::prelude::*;
use gizmo::renderer::components::{Text, TextAnchor};
use gizmo::simple::{set_text, HeadlessFrames, SimpleAppExt, SimpleSceneState};
use serde::{Deserialize, Serialize};

/// Tokens a side, and the field's half edge in centimetres.
const SIDE: usize = 6;
const HALF_CM: i32 = 3200;
/// Steps a second, and a step in nanoseconds.
const HZ: u64 = 20;
const STEP_NS: u64 = 1_000_000_000 / HZ;
/// A recording's length: a minute.
const STEPS: u64 = 60 * HZ;
/// A checkpoint every second.
const CHECK_EVERY: u64 = HZ;
/// A token's speed, centimetres a step (4 m/s).
const SPEED_CM: i32 = 20;

/// An order to a token.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Order {
    /// Walk to a point (centimetres).
    Go { token: usize, to: (i32, i32) },
    /// Walk after another token until a new order.
    Follow { token: usize, target: usize },
}

/// What a run starts from: the tokens' places.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Start {
    places: Vec<(i32, i32)>,
}

#[derive(Clone, Copy)]
enum Goal {
    Stay,
    At((i32, i32)),
    After(usize),
}

/// The simulation: places in whole centimetres, changed only by orders and steps.
struct Sim {
    step: u64,
    at: Vec<(i32, i32)>,
    goal: Vec<Goal>,
}

impl Sim {
    fn new(start: &Start) -> Self {
        Self {
            step: 0,
            at: start.places.clone(),
            goal: vec![Goal::Stay; start.places.len()],
        }
    }

    fn apply(&mut self, order: &Order) {
        match *order {
            Order::Go { token, to } => self.goal[token] = Goal::At(to),
            Order::Follow { token, target } => self.goal[token] = Goal::After(target),
        }
    }

    fn step(&mut self) {
        self.step += 1;
        let before = self.at.clone();
        for i in 0..self.at.len() {
            let to = match self.goal[i] {
                Goal::Stay => continue,
                Goal::At(p) => p,
                Goal::After(t) => before[t],
            };
            let (dx, dz) = (to.0 - self.at[i].0, to.1 - self.at[i].1);
            let far = (i64::from(dx).pow(2) + i64::from(dz).pow(2)).isqrt() as i32;
            if far <= SPEED_CM {
                self.at[i] = to;
                if matches!(self.goal[i], Goal::At(_)) {
                    self.goal[i] = Goal::Stay;
                }
            } else {
                self.at[i].0 += dx * SPEED_CM / far;
                self.at[i].1 += dz * SPEED_CM / far;
            }
        }
    }

    fn hash(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut mix = |v: i64| {
            for b in v.to_le_bytes() {
                h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
            }
        };
        mix(self.step as i64);
        for (i, &(x, z)) in self.at.iter().enumerate() {
            mix(i64::from(x));
            mix(i64::from(z));
            mix(match self.goal[i] {
                Goal::Stay => -1,
                Goal::At((x, z)) => i64::from(x) << 32 | i64::from(z as u32),
                Goal::After(t) => t as i64,
            });
        }
        h
    }
}

/// The autopilot's orders: a fixed sequence, so every recording is the same minute.
struct Autopilot(u64);

impl Autopilot {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    /// The orders for this step: now and then one, to a random token.
    fn orders(&mut self) -> Vec<Order> {
        if !self.next().is_multiple_of(7) {
            return Vec::new();
        }
        let token = self.next() as usize % (2 * SIDE);
        if self.next().is_multiple_of(4) {
            let target = (token + 1 + self.next() as usize % (2 * SIDE - 1)) % (2 * SIDE);
            vec![Order::Follow { token, target }]
        } else {
            let span = 2 * HALF_CM as u64 - 400;
            let to = (
                (self.next() % span) as i32 - HALF_CM + 200,
                (self.next() % span) as i32 - HALF_CM + 200,
            );
            vec![Order::Go { token, to }]
        }
    }
}

fn start() -> Start {
    let places = (0..2 * SIDE).map(|i| {
        let (side, k) = (i / SIDE, (i % SIDE) as i32);
        (if side == 0 { -2400 } else { 2400 }, -1500 + k * 600)
    });
    Start {
        places: places.collect(),
    }
}

enum Mode {
    Recording {
        recorder: Recorder<Start, Order>,
        pilot: Autopilot,
    },
    /// `stopped` once it went another way: what would follow is not the recorded match.
    Watching {
        playback: Playback<Start, Order>,
        speed: u64,
        frames: u64,
        stopped: bool,
    },
}

struct Game {
    sim: Sim,
    mode: Mode,
    /// The last recording, to watch again.
    recorded: Option<Replay<Start, Order>>,
    /// Integer nanoseconds of simulation time not yet stepped.
    banked: u64,
    /// What the last playback found: checkpoints matched, or where it went another way.
    verdict: String,
    tokens: Vec<Entity>,
    hud: Option<Entity>,
}

impl Game {
    fn record() -> (Sim, Mode) {
        let start = start();
        (
            Sim::new(&start),
            Mode::Recording {
                recorder: Recorder::new(start, CHECK_EVERY),
                pilot: Autopilot(7),
            },
        )
    }

    fn watch(&mut self, speed: u64) {
        let Some(replay) = self.recorded.clone() else {
            return;
        };
        self.sim = Sim::new(&replay.header);
        self.mode = Mode::Watching {
            playback: Playback::new(replay),
            speed,
            frames: 0,
            stopped: false,
        };
        self.banked = 0;
        self.verdict.clear();
    }
}

/// One frame: the steps its time (times the speed) is worth. What a recording that finished or a
/// playback that ended or diverged says, for the test.
fn frame(game: &mut Game, dt: f32) {
    let speed = match game.mode {
        Mode::Recording { .. } => 1,
        Mode::Watching { stopped: true, .. } => return,
        Mode::Watching { speed, .. } => speed,
    };
    game.banked += (f64::from(dt) * 1e9) as u64 * speed;
    if let Mode::Watching { frames, .. } = &mut game.mode {
        *frames += 1;
    }
    while game.banked >= STEP_NS {
        game.banked -= STEP_NS;
        let next = game.sim.step + 1;
        match &mut game.mode {
            Mode::Recording { recorder, pilot } => {
                for order in pilot.orders() {
                    game.sim.apply(&order);
                    recorder.record(next, order).expect("orders in step order");
                }
                game.sim.step();
                let sim = &game.sim;
                recorder
                    .stepped(sim.step, || sim.hash())
                    .expect("steps in order");
                if sim.step >= STEPS {
                    let (sim, mode) = Game::record();
                    let Mode::Recording { recorder: done, .. } =
                        std::mem::replace(&mut game.mode, mode)
                    else {
                        unreachable!()
                    };
                    game.recorded = Some(done.finish());
                    game.sim = sim;
                    game.watch(1);
                    return;
                }
            }
            Mode::Watching {
                playback, stopped, ..
            } => {
                if playback.finished(game.sim.step) {
                    game.banked = 0;
                    return;
                }
                for c in playback.due(next) {
                    game.sim.apply(&c.command);
                }
                game.sim.step();
                let sim = &game.sim;
                match playback.check(sim.step, || sim.hash()) {
                    Ok(()) if playback.finished(sim.step) => {
                        game.verdict =
                            format!("the same run: {} checkpoints matched", playback.checked())
                    }
                    Ok(()) => {}
                    Err(wrong) => {
                        game.verdict = wrong.to_string();
                        *stopped = true;
                        game.banked = 0;
                        return;
                    }
                }
            }
        }
    }
}

fn spawn_block(world: &mut World, at: Vec3, scale: Vec3, colour: Vec4, mesh: &str) -> Entity {
    world.spawn_bundle((
        Transform::new(at).with_scale(scale),
        GlobalTransform::default(),
        MeshSource(mesh.into()),
        MaterialDesc::new().with_pbr(colour, 0.8, 0.0),
        MeshRenderer::new(),
    ))
}

fn setup(world: &mut World, font: Option<gizmo::renderer::text::FontId>) -> Game {
    let half = HALF_CM as f32 / 100.0;
    spawn_block(
        world,
        Vec3::new(0.0, -0.5, 0.0),
        Vec3::new(half, 0.5, half),
        Color::srgb_hex("#6E8B4A").to_vec4(),
        "standard_cube",
    );
    let tokens = (0..2 * SIDE)
        .map(|i| {
            let colour = if i < SIDE { "#4A90E2" } else { "#D0402B" };
            spawn_block(
                world,
                Vec3::ZERO,
                Vec3::new(0.8, 1.0, 0.8),
                Color::srgb_hex(colour).to_vec4(),
                "cylinder",
            )
        })
        .collect();
    let hud = font.map(|font| {
        world.spawn_bundle((Text::pinned(
            "",
            font,
            20.0,
            TextAnchor::TopLeft,
            Vec2::new(16.0, 16.0),
        ),))
    });
    let (sim, mode) = Game::record();
    Game {
        sim,
        mode,
        recorded: None,
        banked: 0,
        verdict: String::new(),
        tokens,
        hud,
    }
}

fn place(world: &mut World, game: &Game) {
    for (i, &e) in game.tokens.iter().enumerate() {
        let (x, z) = game.sim.at[i];
        if let Some(mut t) = world.query_mut::<&mut Transform>().get_mut(e) {
            t.position = Vec3::new(x as f32 / 100.0, 1.0, z as f32 / 100.0);
        }
    }
}

fn update(world: &mut World, _state: &mut SimpleSceneState, dt: f32, input: &Input) {
    let Some(mut game) = world.remove_resource::<Game>() else {
        return;
    };
    for (key, speed) in [
        (KeyCode::Digit1, 1),
        (KeyCode::Digit2, 2),
        (KeyCode::Digit4, 4),
    ] {
        if input.is_key_just_pressed(key as u32) {
            game.watch(speed);
        }
    }
    if input.is_key_just_pressed(KeyCode::Space as u32) {
        (game.sim, game.mode) = Game::record();
        game.banked = 0;
    }
    frame(&mut game, dt.min(0.1));
    place(world, &game);
    if let Some(hud) = game.hud {
        let seconds = game.sim.step as f32 / HZ as f32;
        let text = match &game.mode {
            Mode::Recording { recorder, .. } => format!(
                "recording: {seconds:.0} s of 60, {} orders",
                recorder.replay().commands.len()
            ),
            Mode::Watching {
                playback, speed, ..
            } => format!(
                "watching x{speed}: {:.0}% ({seconds:.0} s), {} checkpoints matched\n{}",
                playback.progress(game.sim.step) * 100.0,
                playback.checked(),
                game.verdict
            ),
        };
        set_text(
            world,
            hud,
            &format!("{text}\n1 / 2 / 4: watch again at that speed   Space: record a new minute"),
        );
    }
    world.insert_resource(game);
}

/// Plays `replay` at `speed`, 60 frames a second: frames taken, checkpoints matched, the verdict
/// and the final hash.
fn watched(replay: &Replay<Start, Order>, speed: u64) -> (u64, usize, String, u64) {
    let mut world = World::new();
    let mut game = setup(&mut world, None);
    game.recorded = Some(replay.clone());
    game.watch(speed);
    world.insert_resource(game);
    let mut run = HeadlessFrames::new(world);
    loop {
        run.frame(1.0 / 60.0, |world, _state, dt, _input| {
            let Some(mut game) = world.remove_resource::<Game>() else {
                return;
            };
            frame(&mut game, dt);
            place(world, &game);
            world.insert_resource(game);
        });
        let game = run.world.get_resource::<Game>().expect("the game");
        let Mode::Watching {
            playback,
            frames,
            stopped,
            ..
        } = &game.mode
        else {
            unreachable!()
        };
        if playback.finished(game.sim.step) || *stopped || *frames > 2 * STEPS * 3 {
            return (
                *frames,
                playback.checked(),
                game.verdict.clone(),
                game.sim.hash(),
            );
        }
    }
}

fn self_test() -> bool {
    // A minute recorded, at 60 frames a second.
    let mut world = World::new();
    let game = setup(&mut world, None);
    world.insert_resource(game);
    let mut run = HeadlessFrames::new(world);
    while run
        .world
        .get_resource::<Game>()
        .is_some_and(|g| g.recorded.is_none())
    {
        run.frame(1.0 / 60.0, |world, _state, dt, _input| {
            let Some(mut game) = world.remove_resource::<Game>() else {
                return;
            };
            frame(&mut game, dt);
            world.insert_resource(game);
        });
        if run.elapsed > 70.0 {
            break;
        }
    }
    let Some(replay) = run
        .world
        .get_resource::<Game>()
        .and_then(|g| g.recorded.clone())
    else {
        eprintln!("tekrar: no recording after 70 s");
        return false;
    };
    let mut ok = true;
    let mut fail = |what: String| {
        eprintln!("tekrar: {what}");
        ok = false;
    };
    // The recording's own end, played straight through without frames.
    let mut sim = Sim::new(&replay.header);
    let mut straight = Playback::new(replay.clone());
    while !straight.finished(sim.step) {
        for c in straight.due(sim.step + 1) {
            sim.apply(&c.command);
        }
        sim.step();
    }
    let end = sim.hash();
    if replay.last_step != STEPS
        || replay.checkpoints.len() as u64 != STEPS / CHECK_EVERY
        || replay.commands.is_empty()
    {
        fail(format!(
            "a minute's recording has {} steps, {} checkpoints, {} orders",
            replay.last_step,
            replay.checkpoints.len(),
            replay.commands.len()
        ));
    }
    // Kept as text and read back.
    let text = match replay.to_ron() {
        Ok(text) => text,
        Err(e) => {
            fail(e.to_string());
            return false;
        }
    };
    let back = Replay::<Start, Order>::from_ron(&text);
    if back.as_ref().ok() != Some(&replay) {
        fail(format!(
            "the replay read back from text is not the same: {:?}",
            back.err()
        ));
    }
    for speed in [1, 2, 4] {
        let (frames, checked, verdict, hash) = watched(&replay, speed);
        let expected = STEPS * 3 / speed;
        println!("tekrar: x{speed}: {frames} frames, {checked} checkpoints matched — {verdict}");
        if checked != replay.checkpoints.len() || hash != end || frames.abs_diff(expected) > 2 {
            fail(format!("x{speed}: {checked} of {} checkpoints, end {hash:016x} against {end:016x}, {frames} frames against {expected}", replay.checkpoints.len()));
        }
    }
    // One order changed by a centimetre: caught at the first checkpoint after it.
    let mut changed = replay.clone();
    let i = changed
        .commands
        .iter()
        .position(|c| c.step > 400 && matches!(c.command, Order::Go { .. }))
        .expect("an order to go somewhere");
    let at = changed.commands[i].step;
    if let Order::Go { to, .. } = &mut changed.commands[i].command {
        to.0 += 1;
    }
    let (_, checked, verdict, _) = watched(&changed, 4);
    let first = at.div_ceil(CHECK_EVERY) * CHECK_EVERY;
    println!("tekrar: an order changed at step {at}: {verdict}");
    if !verdict.contains(&format!("from step {first} on"))
        || checked as u64 != first / CHECK_EVERY - 1
    {
        fail(format!(
            "an order changed at step {at} was not caught at step {first}: {verdict}"
        ));
    }
    // One order lost: caught too.
    let mut lost = replay.clone();
    let gone = lost.commands.remove(lost.commands.len() / 2);
    let (_, _, verdict, _) = watched(&lost, 2);
    println!("tekrar: an order lost at step {}: {verdict}", gone.step);
    if !verdict.contains("plays differently") {
        fail(format!(
            "an order lost at step {} was not caught: {verdict}",
            gone.step
        ));
    }
    println!(
        "tekrar: a minute is {} orders, {} checkpoints, {} bytes of text",
        replay.commands.len(),
        replay.checkpoints.len(),
        text.len()
    );
    ok
}

fn main() {
    if std::env::args().any(|a| a == "--test") {
        gizmo::simple::run_self_test(self_test);
    }
    App::<SimpleSceneState>::new("Gizmo Engine - Tekrar", 1280, 720)
        .with_simple_scene(|scene, _state| {
            let font = scene.renderer.default_font();
            scene.world.spawn_bundle((
                Transform::new(Vec3::ZERO)
                    .with_rotation(Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.8)),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::new(1.0, 0.95, 0.85), 2.4, LightRole::Sun),
            ));
            scene.world.spawn_bundle(CameraBundle {
                position: Vec3::new(0.0, 60.0, -58.0),
                yaw: std::f32::consts::FRAC_PI_2,
                pitch: -0.82,
                primary: true,
                far: 400.0,
                ..Default::default()
            });
            let game = setup(scene.world, Some(font));
            scene.world.insert_resource(game);
        })
        .replace_update(update)
        .run()
        .expect("the app could not run");
}
