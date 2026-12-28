//! **A scene played out: camera, voices, words and gestures on one clock.** A [`Staging`] is a list of
//! cues — a shot, a line, a character's gesture, a signal to the game — each at a time, or after the
//! one before it; [`play`] runs it. It is data: write it in code or read it from a file.
//!
//! A clip could move a camera and a typewriter could type, and what happened when was the game's to
//! keep, by timers: a line recorded again a second longer, or in another language, and every timer
//! after it was wrong. Here what comes after a line comes after it however long it is.
//!
//! ```no_run
//! use gizmo::prelude::*;
//! use gizmo::systems::speech::Line;
//! use gizmo::systems::staging::{self, Shot, Staging, View};
//!
//! fn dinner(world: &mut World) {
//!     let scene = Staging::new()
//!         .then(Shot::still(View::from(Vec3::new(0.0, 1.6, 3.0)).at(Vec3::Y)).blended(0.8))
//!         .then(Line::new("dinner.toast").by("captain").voiced("voice/tr/toast.ogg").from("captain"))
//!         .with(0.4, staging::gesture("captain", "raise_glass"))
//!         .then(Shot::moving(
//!             View::from(Vec3::new(0.0, 0.3, 1.2)).at(Vec3::ZERO).around("elif"),
//!             View::from(Vec3::new(0.2, 0.2, 0.7)).at(Vec3::ZERO).around("elif"),
//!             4.0,
//!         ))
//!         .with(1.0, staging::signal("lights_out"));
//!     staging::play(world, &scene);
//! }
//!
//! fn update(world: &mut World) {
//!     if staging::signalled(world, "lights_out") { /* … */ }
//!     let frozen = staging::is_playing(world); // the players' controls wait
//! }
//! ```
//!
//! While a scene has shots the active camera is the scene's, whatever the game writes into it; when it
//! ends the camera goes back to where the game has it. On two machines, [`play`] it on both and
//! [`seek`] the late one: nothing here is random, and the clock is the game's (`Time::dt`).

use super::speech::{hush, load_voices, named, say, Line};
use crate::core::component::{Children, Parent};
use crate::core::{Entity, World};
use crate::math::{Ease, Mat4, Quat, Vec3};
use crate::renderer::components::{active_camera, AnimationStateMachine, Camera};
use gizmo_physics_core::components::Transform;

/// Where a shot is taken from, and at what.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct View {
    /// The camera's place; in the world, or from [`around`](Self::around).
    pub position: Vec3,
    /// The point it looks at, likewise.
    pub target: Vec3,
    /// The [`EntityName`](crate::core::component::EntityName) both are measured from, turned as it is:
    /// over a shoulder wherever its owner stands. Followed, if it moves.
    pub around: Option<String>,
    /// The vertical field of view, radians; `None`, the game's.
    pub fov: Option<f32>,
}

impl View {
    /// From `position`, looking at the origin.
    #[must_use]
    pub fn from(position: Vec3) -> Self {
        Self {
            position,
            ..Self::default()
        }
    }

    /// Looking at `target`.
    #[must_use]
    pub fn at(mut self, target: Vec3) -> Self {
        self.target = target;
        self
    }

    /// Measured from the entity named `name`.
    #[must_use]
    pub fn around(mut self, name: &str) -> Self {
        self.around = Some(name.to_owned());
        self
    }

    /// Through a lens this wide, radians.
    #[must_use]
    pub fn fov(mut self, fov: f32) -> Self {
        self.fov = Some(fov);
        self
    }

    fn eye(&self, world: &World, usual_fov: f32) -> Eye {
        let from = self
            .around
            .as_deref()
            .and_then(|n| named(world, n))
            .and_then(|e| super::transform::world_matrix(world, e))
            .map_or(Mat4::IDENTITY, |m| {
                let (_, r, t) = m.to_scale_rotation_translation();
                Mat4::from_rotation_translation(r.normalize(), t)
            });
        let position = from.transform_point3(self.position);
        let target = from.transform_point3(self.target);
        Eye {
            position,
            rotation: Camera::looking_at(position, target).unwrap_or(Quat::IDENTITY),
            fov: self.fov.unwrap_or(usual_fov),
        }
    }
}

/// One taking of the camera: from a [`View`], perhaps to another. It lasts until the next.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct Shot {
    /// Where it begins.
    pub from: View,
    /// Where the camera goes; `None`, it stays.
    pub to: Option<View>,
    /// How long it goes for. What is cued to come [`then`](Staging::then) comes after that.
    pub seconds: f32,
    /// How it starts and stops.
    pub ease: Ease,
    /// Seconds it takes to come from what was seen before; 0, a cut.
    pub blend: f32,
}

impl Shot {
    /// The camera stands.
    #[must_use]
    pub fn still(view: View) -> Self {
        Self {
            from: view,
            ..Self::default()
        }
    }

    /// The camera goes from one view to another in `seconds`, starting and stopping gently.
    #[must_use]
    pub fn moving(from: View, to: View, seconds: f32) -> Self {
        Self {
            from,
            to: Some(to),
            seconds,
            ease: Ease::InOutQuad,
            blend: 0.0,
        }
    }

    /// Gliding there from what was seen before, in `seconds`, instead of a cut.
    #[must_use]
    pub fn blended(mut self, seconds: f32) -> Self {
        self.blend = seconds;
        self
    }

    fn eye(&self, world: &World, since: f32, usual_fov: f32) -> Eye {
        let from = self.from.eye(world, usual_fov);
        let Some(to) = &self.to else { return from };
        let part = if self.seconds > 0.0 {
            (since / self.seconds).clamp(0.0, 1.0)
        } else {
            1.0
        };
        from.mix(&to.eye(world, usual_fov), self.ease.apply(part))
    }
}

/// What a cue does.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum Act {
    /// The camera is taken.
    Shot(Shot),
    /// Something is said.
    Say(Line),
    /// The state machine of the entity named `actor`, or of what is under it, is given a trigger.
    Gesture {
        /// The entity's name.
        actor: String,
        /// The trigger.
        trigger: String,
    },
    /// The game is told: [`signalled`] is true for a frame.
    Signal(String),
    /// Nothing, for so many seconds.
    Wait(f32),
}

impl From<Shot> for Act {
    fn from(shot: Shot) -> Self {
        Self::Shot(shot)
    }
}

impl From<Line> for Act {
    fn from(line: Line) -> Self {
        Self::Say(line)
    }
}

/// `trigger` for the state machine of `actor` — [`Act::Gesture`].
#[must_use]
pub fn gesture(actor: &str, trigger: &str) -> Act {
    Act::Gesture {
        actor: actor.to_owned(),
        trigger: trigger.to_owned(),
    }
}

/// `name` for the game — [`Act::Signal`].
#[must_use]
pub fn signal(name: &str) -> Act {
    Act::Signal(name.to_owned())
}

/// When a cue comes.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum When {
    /// When everything before it in the list is over.
    Then,
    /// So many seconds after the cue before it began.
    With(f32),
    /// So many seconds into the scene.
    At(f32),
}

/// A thing that happens in a [`Staging`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Cue {
    /// When.
    pub when: When,
    /// What.
    pub act: Act,
}

/// A scene — see the [module](self).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct Staging {
    /// What happens, in order.
    pub cues: Vec<Cue>,
    /// Seconds the camera takes to go back to the game's when the scene is over (0.6).
    pub hand_back: f32,
}

impl Default for Staging {
    fn default() -> Self {
        Self {
            cues: Vec::new(),
            hand_back: 0.6,
        }
    }
}

impl Staging {
    /// Nothing yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// And when all that is over, `act`.
    #[must_use]
    pub fn then(self, act: impl Into<Act>) -> Self {
        self.cue(When::Then, act)
    }

    /// And `act`, `seconds` after the last one began.
    #[must_use]
    pub fn with(self, seconds: f32, act: impl Into<Act>) -> Self {
        self.cue(When::With(seconds), act)
    }

    /// And `act`, `seconds` into the scene.
    #[must_use]
    pub fn at(self, seconds: f32, act: impl Into<Act>) -> Self {
        self.cue(When::At(seconds), act)
    }

    fn cue(mut self, when: When, act: impl Into<Act>) -> Self {
        let act = act.into();
        self.cues.push(Cue { when, act });
        self
    }

    /// When each cue begins, and when all are over, with the lines as long as they are in `world` now.
    #[must_use]
    pub fn times(&self, world: &World) -> (Vec<f32>, f32) {
        let (mut before, mut over) = (0.0f32, 0.0f32);
        let mut times = Vec::with_capacity(self.cues.len());
        for cue in &self.cues {
            let at = match cue.when {
                When::Then => over,
                When::With(seconds) => before + seconds,
                When::At(seconds) => seconds,
            }
            .max(0.0);
            let lasts = match &cue.act {
                Act::Shot(shot) => shot.seconds,
                Act::Say(line) => line.duration(world),
                Act::Wait(seconds) => *seconds,
                _ => 0.0,
            };
            times.push(at);
            before = at;
            over = over.max(at + lasts.max(0.0));
        }
        (times, over)
    }
}

/// The camera, somewhere.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Eye {
    position: Vec3,
    rotation: Quat,
    fov: f32,
}

impl Eye {
    /// The same, seen from outside `above`.
    fn under(&self, above: Mat4) -> Eye {
        let (_, turned, _) = above.to_scale_rotation_translation();
        Eye {
            position: above.transform_point3(self.position),
            rotation: (turned * self.rotation).normalize(),
            fov: self.fov,
        }
    }

    fn mix(&self, to: &Eye, part: f32) -> Eye {
        Eye {
            position: self.position.lerp(to.position, part),
            rotation: self.rotation.slerp(to.rotation, part).normalize(),
            fov: self.fov + (to.fov - self.fov) * part,
        }
    }
}

/// The scene that is playing: one at a time.
#[derive(Default)]
struct Stage {
    playing: Option<Playing>,
    signals: Vec<String>,
    /// The camera while a scene has it, and on its way back.
    held: Option<HeldCamera>,
}

struct Playing {
    cues: Vec<Cue>,
    times: Vec<f32>,
    done: Vec<bool>,
    end: f32,
    time: f32,
    hand_back: f32,
    said: Vec<u64>,
}

struct HeldCamera {
    camera: Entity,
    /// The game's view: what it last wrote, from the camera's parent.
    game: Eye,
    /// What this wrote last, likewise.
    ours: Eye,
    /// The shot it is on, by its cue; `None` on the way back.
    shot: Option<usize>,
    /// What was seen when that began, and how long ago.
    before: Eye,
    since: f32,
    back: f32,
}

/// Plays `staging` from its beginning; one playing already is cut off there, its remaining cues
/// dropped. Its voices are loaded now.
pub fn play(world: &mut World, staging: &Staging) {
    if let Some(cut) = take_playing(world) {
        cut.said.into_iter().for_each(|id| hush(world, id));
    }
    load_voices(
        world,
        staging.cues.iter().filter_map(|c| match &c.act {
            Act::Say(line) => Some(line),
            _ => None,
        }),
    );
    let (times, end) = staging.times(world);
    let mut stage = world.get_resource_mut_or_default::<Stage>();
    stage.playing = Some(Playing {
        done: vec![false; staging.cues.len()],
        cues: staging.cues.clone(),
        times,
        end,
        time: 0.0,
        hand_back: staging.hand_back,
        said: Vec::new(),
    });
}

fn take_playing(world: &mut World) -> Option<Playing> {
    world.get_resource_mut::<Stage>()?.playing.take()
}

/// Whether a scene is playing. (The camera's way back after one is not.)
#[must_use]
pub fn is_playing(world: &World) -> bool {
    time(world).is_some()
}

/// How far into its scene the world is, seconds.
#[must_use]
pub fn time(world: &World) -> Option<f32> {
    let stage = world.get_resource::<Stage>()?;
    stage.playing.as_ref().map(|p| p.time)
}

/// Whether the scene gave this signal in the last frame. A skipped scene gives all it had left at once.
#[must_use]
pub fn signalled(world: &World, name: &str) -> bool {
    world
        .get_resource::<Stage>()
        .is_some_and(|s| s.signals.iter().any(|n| n == name))
}

/// Puts the scene at `seconds`: a machine that joined late. What it jumps over is done, but for the
/// lines: nobody hears one from its middle.
pub fn seek(world: &mut World, seconds: f32) {
    if let Some(mut stage) = world.get_resource_mut::<Stage>() {
        if let Some(playing) = &mut stage.playing {
            playing.time = playing.time.max(seconds);
        }
    }
}

/// Ends the scene in the next frame: its signals and gestures are given, so the game is where it would
/// have been, and its lines are not said.
pub fn skip(world: &mut World) {
    seek(world, f32::INFINITY);
}

/// Steps the scene. One of the frame's clocks ([`advance_frame_clocks`](super::render::advance_frame_clocks)),
/// after the keyed animation and before the camera's shake and the transforms.
pub(super) fn staging_system(world: &mut World, dt: f32) {
    let mut playing = {
        let Some(mut stage) = world.get_resource_mut::<Stage>() else {
            return;
        };
        stage.signals.clear();
        if stage.playing.is_none() && stage.held.is_none() {
            return;
        }
        stage.playing.take()
    };
    let mut signals = Vec::new();
    if let Some(p) = &mut playing {
        // The first frame is the scene's first moment.
        if p.done.iter().any(|d| *d) || p.time > 0.0 {
            p.time += dt;
        }
        // In the order they come, not the order they are written in.
        let mut due: Vec<usize> = (0..p.cues.len())
            .filter(|&i| !p.done[i] && p.times[i] <= p.time)
            .collect();
        due.sort_by(|a, b| p.times[*a].total_cmp(&p.times[*b]));
        for i in due {
            p.done[i] = true;
            match &p.cues[i].act {
                Act::Say(line) if p.time - p.times[i] <= dt.max(0.25) => {
                    p.said.push(say(world, line));
                }
                Act::Gesture { actor, trigger } => give_trigger(world, actor, trigger),
                Act::Signal(name) => signals.push(name.clone()),
                _ => {}
            }
        }
        if p.time == 0.0 {
            p.time = f32::MIN_POSITIVE;
        }
    }
    let over = playing.as_ref().is_some_and(|p| p.time >= p.end);
    if over && playing.as_ref().is_some_and(|p| p.time.is_infinite()) {
        for id in playing.iter().flat_map(|p| p.said.clone()) {
            hush(world, id);
        }
    }
    let shot = playing.as_ref().filter(|_| !over).and_then(|p| {
        let shots = (0..p.cues.len()).filter_map(|i| match &p.cues[i].act {
            Act::Shot(shot) if p.times[i] <= p.time => Some((i, shot, p.time - p.times[i])),
            _ => None,
        });
        shots.min_by(|a, b| a.2.total_cmp(&b.2).then(b.0.cmp(&a.0)))
    });
    let back = playing.as_ref().map_or(0.0, |p| p.hand_back);
    aim(world, shot, back, dt);
    if let Some(mut stage) = world.get_resource_mut::<Stage>() {
        stage.signals = signals;
        stage.playing = playing.filter(|_| !over);
    }
}

/// Has the camera where `shot` — its cue, itself, how long it has run — has it, or on its way back.
fn aim(world: &mut World, shot: Option<(usize, &Shot, f32)>, back: f32, dt: f32) {
    let held = world
        .get_resource_mut::<Stage>()
        .and_then(|mut s| s.held.take())
        .filter(|h| world.is_alive(h.camera));
    let Some(camera) = held.as_ref().map(|h| h.camera).or_else(|| {
        shot?;
        active_camera(world)
    }) else {
        return;
    };
    let Some(now) = written(world, camera) else {
        return;
    };
    let above = world
        .get::<Parent>(camera)
        .map(|p| p.0)
        .and_then(|p| super::transform::world_matrix(world, p))
        .unwrap_or(Mat4::IDENTITY);
    let mut held = match held {
        Some(mut held) => {
            // What is there is what this wrote, unless the game has written since — a place and no
            // lens, perhaps: each by itself.
            if now.position != held.ours.position {
                held.game.position = now.position;
            }
            if now.rotation != held.ours.rotation {
                held.game.rotation = now.rotation;
            }
            if now.fov != held.ours.fov {
                held.game.fov = now.fov;
            }
            held
        }
        None => HeldCamera {
            camera,
            game: now,
            ours: now,
            shot: None,
            before: now.under(above),
            since: f32::INFINITY,
            back: 0.0,
        },
    };
    let on = shot.map(|(i, ..)| i);
    if on != held.shot {
        held.shot = on;
        held.before = held.ours.under(above);
        held.since = shot.map_or(0.0, |(.., since)| since);
        held.back = back;
    } else {
        held.since += dt;
    }
    let (wanted, blend) = match shot {
        Some((_, shot, since)) => (shot.eye(world, since, held.game.fov), shot.blend),
        None => (held.game.under(above), held.back),
    };
    let part = if blend > 0.0 {
        (held.since / blend).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let eye = held.before.mix(&wanted, part * part * (3.0 - 2.0 * part));
    let returned = shot.is_none() && part >= 1.0;
    held.ours = if returned {
        held.game
    } else {
        eye.under(above.inverse())
    };
    if let Some(mut t) = world.query_mut::<&mut Transform>().get_mut(camera) {
        t.position = held.ours.position;
        t.rotation = held.ours.rotation;
        t.update_local_matrix();
    }
    if let Some(mut c) = world.query_mut::<&mut Camera>().get_mut(camera) {
        c.fov = held.ours.fov;
    }
    if !returned {
        if let Some(mut stage) = world.get_resource_mut::<Stage>() {
            stage.held = Some(held);
        }
    }
}

/// What the camera's own components say, from its parent.
fn written(world: &World, camera: Entity) -> Option<Eye> {
    let t = world.get::<Transform>(camera)?;
    Some(Eye {
        position: t.position,
        rotation: t.rotation,
        fov: world.get::<Camera>(camera)?.fov,
    })
}

/// Gives `trigger` to the first state machine at or under the entity named `actor`.
fn give_trigger(world: &mut World, actor: &str, trigger: &str) {
    let machine = named(world, actor).and_then(|root| {
        let machines = world.query::<&AnimationStateMachine>();
        let children = world.query::<&Children>();
        let mut queue = std::collections::VecDeque::from([root]);
        let mut seen = 0;
        while let Some(e) = queue.pop_front() {
            if machines.get(e).is_some() {
                return Some(e);
            }
            seen += 1;
            if seen > 100_000 {
                break; // (a hierarchy that loops)
            }
            if let Some(c) = children.get(e) {
                queue.extend(c.0.iter().copied());
            }
        }
        None
    });
    let Some(machine) = machine else {
        tracing::warn!("[staging] nobody named '{actor}' has a state machine to give '{trigger}'");
        return;
    };
    let mut machines = world.query_mut::<&mut AnimationStateMachine>();
    if let Some(mut m) = machines.get_mut(machine) {
        m.trigger(trigger);
    }
}

#[cfg(test)]
mod tests {
    use super::super::speech::{speech_system, spoken_now};
    use super::*;
    use crate::core::component::EntityName;
    use crate::core::hierarchy::HierarchyExt;

    const DT: f32 = 1.0 / 60.0;

    fn world_with_camera(at: Vec3) -> (World, Entity) {
        let mut world = World::new();
        let camera = world.spawn();
        world.add_component(camera, Transform::new(at));
        world.add_component(camera, Camera::new(1.0, 0.1, 100.0, true));
        (world, camera)
    }

    fn frame(world: &mut World) {
        staging_system(world, DT);
        speech_system(world, DT);
    }

    fn scene(line: f32) -> Staging {
        Staging::new()
            .then(Shot::still(
                View::from(Vec3::new(0.0, 0.0, 5.0)).at(Vec3::ZERO),
            ))
            .then(Line::new("first").lasting(line))
            .with(0.5, signal("glass"))
            .then(Line::new("second").lasting(1.0))
            .then(Shot::moving(
                View::from(Vec3::X * 4.0),
                View::from(Vec3::X * 2.0).fov(0.5),
                1.0,
            ))
            .with(0.25, signal("lights"))
    }

    /// **What comes after a line comes after it, however long it is** — the timers it replaces did not
    /// move — and what is with it stays with its beginning.
    #[test]
    fn a_longer_line_moves_all_that_follows_it() {
        for line in [2.0, 3.5] {
            let (mut world, camera) = world_with_camera(Vec3::Y);
            play(&mut world, &scene(line));
            let mut at = std::collections::HashMap::new();
            let mut frames = 0;
            while is_playing(&world) {
                frame(&mut world);
                let now = frames as f32 * DT;
                frames += 1;
                assert!(frames < 1000);
                for name in ["glass", "lights"] {
                    if signalled(&world, name) {
                        assert_eq!(at.insert(name, now), None, "{name} given twice");
                    }
                }
                let said: Vec<String> = spoken_now(&world).into_iter().map(|l| l.1).collect();
                let wanted: &[&str] = match now {
                    t if t < line - 0.05 => &["first"],
                    t if t > line + 0.05 && t < line + 0.95 => &["second"],
                    t if t > line + 1.05 => &[],
                    _ => continue,
                };
                assert_eq!(said, wanted, "{now} s");
                let x = world.get::<Transform>(camera).unwrap().position.x;
                assert_eq!(x > 1.0, now > line + 1.0, "{now} s: the shot");
            }
            assert!((at["glass"] - 0.5).abs() < 0.06, "{at:?}");
            assert!((at["lights"] - line - 1.25).abs() < 0.06, "{at:?}");
        }
    }

    /// **The camera is lent, not taken.** The scene's while it plays — whatever the game writes — and
    /// after it back to the game's place as that is *then*, without a jump; one the game does not
    /// write is back where it was, its lens too.
    #[test]
    fn the_camera_goes_back_to_the_game() {
        for driven in [true, false] {
            let (mut world, camera) = world_with_camera(Vec3::Y);
            play(&mut world, &scene(1.0));
            let mut before: Option<Vec3> = None;
            let mut ended = 0;
            for i in 0..300 {
                let game = if driven {
                    Vec3::new(0.0, 1.0, i as f32 * 0.01)
                } else {
                    Vec3::Y
                };
                if driven {
                    let mut t = world.query_mut::<&mut Transform>();
                    t.get_mut(camera).unwrap().position = game;
                }
                frame(&mut world);
                let at = world.get::<Transform>(camera).unwrap().position;
                if is_playing(&world) {
                    assert!(
                        (1.9..5.1).contains(&at.length()) && at.y == 0.0,
                        "{i}: {at}"
                    );
                    assert!((at - game).length() > 0.9);
                } else {
                    ended += 1;
                    let jump = before.map_or(0.0, |b| b.distance(at));
                    assert!(jump < 0.2, "{i}: jumped {jump} m");
                    if ended > 40 {
                        assert!(at.distance(game) < 1e-5, "{i}: {at}, {game}");
                        assert_eq!(world.get::<Camera>(camera).unwrap().fov, 1.0);
                    }
                }
                before = Some(at);
            }
            assert!(ended > 60);
        }
    }

    fn eye_of(world: &World, camera: Entity) -> Eye {
        let m = super::super::transform::world_matrix(world, camera).unwrap();
        written(world, camera)
            .map(|e| Eye {
                position: Vec3::ZERO,
                rotation: Quat::IDENTITY,
                ..e
            })
            .unwrap()
            .under(m)
    }

    /// A shot measured from someone goes with them, under a parent as well, and a blended one glides.
    #[test]
    fn a_shot_follows_whom_it_is_around() {
        let (mut world, camera) = world_with_camera(Vec3::ZERO);
        let rig = world.spawn();
        world.add_component(
            rig,
            Transform::new(Vec3::X * 10.0).with_rotation(Quat::from_rotation_y(1.0)),
        );
        world.add_child(rig, camera);
        let elif = world.spawn();
        world.add_component(elif, EntityName("elif".into()));
        let behind = View::from(Vec3::new(0.0, 1.0, -2.0))
            .at(Vec3::new(0.0, 1.0, 0.0))
            .around("elif");
        let shot = Shot::still(behind).blended(0.5);
        play(&mut world, &Staging::new().then(shot).then(Act::Wait(2.0)));
        let mut before = eye_of(&world, camera).position;
        for i in 0..100 {
            let turn = i as f32 * 0.01;
            let there = Vec3::new(5.0 + turn, 0.0, 3.0);
            world.add_component(
                elif,
                Transform::new(there).with_rotation(Quat::from_rotation_y(turn)),
            );
            frame(&mut world);
            let eye = eye_of(&world, camera);
            assert!(eye.position.distance(before) < 0.5, "{i}: a cut");
            before = eye.position;
            if i > 31 {
                let turned = Quat::from_rotation_y(turn);
                let wanted = there + turned * Vec3::new(0.0, 1.0, -2.0);
                assert!(eye.position.distance(wanted) < 1e-3, "{i}");
                assert!((eye.rotation * -Vec3::Z).distance(turned * Vec3::Z) < 1e-3);
            }
        }
    }

    /// **Skipped, the game is where the scene would have left it**: every signal and gesture given once,
    /// nobody talking; and one joined late has what is behind it, from there on time.
    #[test]
    fn a_skipped_scene_leaves_the_game_where_it_would_have() {
        let (mut world, _) = world_with_camera(Vec3::Y);
        play(&mut world, &scene(2.0));
        for _ in 0..10 {
            frame(&mut world);
        }
        assert_eq!(spoken_now(&world).len(), 1);
        skip(&mut world);
        frame(&mut world);
        assert!(signalled(&world, "glass") && signalled(&world, "lights"));
        assert!(!is_playing(&world) && spoken_now(&world).is_empty());
        frame(&mut world);
        assert!(!signalled(&world, "glass"));

        play(&mut world, &scene(2.0));
        frame(&mut world);
        seek(&mut world, 2.5);
        frame(&mut world);
        assert!(signalled(&world, "glass") && !signalled(&world, "lights"));
        assert!((time(&world).unwrap() - 2.5).abs() < 0.05);
        assert!(!spoken_now(&world).iter().any(|l| l.1 == "second"));
    }

    /// A gesture reaches the machine of a model under the actor.
    #[test]
    fn a_gesture_reaches_the_actors_model() {
        let (mut world, _) = world_with_camera(Vec3::Y);
        let (captain, model) = (world.spawn(), world.spawn());
        world.add_component(captain, EntityName("captain".into()));
        let none: std::sync::Arc<[crate::renderer::AnimationClip]> = std::sync::Arc::from([]);
        world.add_component(
            model,
            AnimationStateMachine::new("stand", none, Vec::new(), Vec::new()),
        );
        world.add_child(captain, model);
        play(
            &mut world,
            &Staging::new().then(gesture("captain", "raise_glass")),
        );
        frame(&mut world);
        let mut machines = world.query_mut::<&mut AnimationStateMachine>();
        let given = machines.get_mut(model).unwrap().drain_triggers();
        assert_eq!(given, ["raise_glass"]);
    }
}
