//! **Said, heard and read as one.** [`say`] has a line spoken: its voice is played, its words are on
//! screen for as long as the voice lasts, with who says them, in the player's language. A
//! [scene](super::staging) is made of these; so is a guard talking over a door while the game goes on.
//!
//! ```no_run
//! use gizmo::prelude::*;
//! use gizmo::systems::speech::{say, Line, Subtitles};
//!
//! fn on_the_bridge(world: &mut World, font: gizmo::renderer::text::FontId) {
//!     world.insert_resource(Subtitles::new(font)); // once; the player's settings change it
//!     say(world, &Line::new("bridge.warning").by("captain").voiced("voice/tr/warning.ogg"));
//! }
//! ```
//!
//! The words and the speaker are keys of the game's [`Locale`], or the words themselves where it has
//! none. A line's voice is on the mixer's [`VOICE_BUS`], whose gain is the player's.

use crate::app::locale::Locale;
use crate::core::component::EntityName;
use crate::core::{Entity, World};
use crate::math::{Vec2, Vec4};
use crate::renderer::components::{InlineBox, Span, Text, TextAlign, TextAnchor, TextShadow};
use crate::renderer::text::FontId;

/// The mixer bus the voices play on.
pub const VOICE_BUS: &str = "voice";

/// Something said — see the [module](self).
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct Line {
    /// Its words, or their key.
    pub text: String,
    /// Who says it, or the name's key; empty, nobody is named.
    pub speaker: String,
    /// The voice's sound, by the name it is loaded under or its file.
    pub voice: Option<String>,
    /// The [`EntityName`] the voice comes from; `None`, from everywhere (a thought, a loudspeaker's
    /// near end).
    pub from: Option<String>,
    /// Seconds it lasts, whatever its voice does. `None`: as long as the voice and a breath, or with no
    /// voice as long as it takes to read.
    pub seconds: Option<f32>,
}

impl Line {
    /// `text` said, by nobody named, without a voice.
    #[must_use]
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            ..Self::default()
        }
    }

    /// Said by `speaker`.
    #[must_use]
    pub fn by(mut self, speaker: &str) -> Self {
        self.speaker = speaker.to_owned();
        self
    }

    /// Heard as `voice`.
    #[must_use]
    pub fn voiced(mut self, voice: &str) -> Self {
        self.voice = Some(voice.to_owned());
        self
    }

    /// Heard from where the entity named `name` is.
    #[must_use]
    pub fn from(mut self, name: &str) -> Self {
        self.from = Some(name.to_owned());
        self
    }

    /// Lasting `seconds` — see [`seconds`](Self::seconds).
    #[must_use]
    pub fn lasting(mut self, seconds: f32) -> Self {
        self.seconds = Some(seconds);
        self
    }

    /// How long it lasts in `world` now: in its language, with the voice it has loaded.
    #[must_use]
    pub fn duration(&self, world: &World) -> f32 {
        if let Some(seconds) = self.seconds {
            return seconds.max(0.0);
        }
        #[cfg(feature = "audio")]
        if let Some(voice) = &self.voice {
            let audio = world.get_resource::<crate::audio::AudioManager>();
            if let Some(seconds) = audio.and_then(|a| a.duration(voice)) {
                return seconds + 0.25;
            }
        }
        // Fifteen letters a second, a pace subtitles are commonly set at, and time to find them.
        (0.8 + words(world, &self.text).chars().count() as f32 / 15.0).max(1.5)
    }
}

/// How lines are shown: a resource; without it they are heard and not seen. The player's to set.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Subtitles {
    /// Whether they are shown (yes).
    pub shown: bool,
    /// Whether the speaker is named (yes).
    pub names: bool,
    /// The letters' height, in the pixels of a screen text (26).
    pub size_px: f32,
    /// How dark the box behind them is, 0 to 1 (0.55).
    pub background: f32,
    /// The widest a line of them gets, in the same pixels as [`size_px`](Self::size_px) (900).
    pub max_width: f32,
    /// How far over the bottom of the screen, in window pixels (48).
    pub margin: f32,
    /// Their face.
    pub font: FontId,
}

impl Subtitles {
    /// Shown in `font`, as the fields say.
    #[must_use]
    pub fn new(font: FontId) -> Self {
        Self {
            shown: true,
            names: true,
            size_px: 26.0,
            background: 0.55,
            max_width: 900.0,
            margin: 48.0,
            font,
        }
    }
}

/// What is being said.
#[derive(Default)]
struct Speaking {
    lines: Vec<Spoken>,
    next: u64,
    /// The text on screen, and what it was made of.
    shown: Option<(Entity, String, Subtitles)>,
}

struct Spoken {
    id: u64,
    line: Line,
    left: f32,
    #[cfg(feature = "audio")]
    sink: Option<u64>,
    /// What carries a voice that comes from somewhere.
    carrier: Option<Entity>,
}

/// `key` in the world's language.
fn words(world: &World, key: &str) -> String {
    match world.get_resource::<Locale>() {
        Some(locale) if !key.is_empty() => locale.get(key).to_owned(),
        _ => key.to_owned(),
    }
}

/// The first entity of that name.
pub(super) fn named(world: &World, name: &str) -> Option<Entity> {
    let names = world.query::<(Entity, &EntityName)>();
    let found = names.iter().find(|(_, n)| n.0 == name).map(|(e, _)| e);
    found
}

/// Loads the voices of `lines` that are files not loaded yet, so that their lengths are known and none
/// is read when it is due.
pub fn load_voices<'a>(world: &mut World, lines: impl IntoIterator<Item = &'a Line>) {
    let voices: Vec<String> = lines.into_iter().filter_map(|l| l.voice.clone()).collect();
    #[cfg(feature = "audio")]
    if !voices.is_empty() {
        crate::audio::host::load_named_sounds(world, &voices);
    }
    #[cfg(not(feature = "audio"))]
    let _ = (world, voices);
}

/// Has `line` said from now, beside whatever else is. Returns what [`hush`] takes to cut it short.
pub fn say(world: &mut World, line: &Line) -> u64 {
    load_voices(world, [line]);
    let left = line.duration(world);
    let mut spoken = Spoken {
        id: 0,
        line: line.clone(),
        left,
        #[cfg(feature = "audio")]
        sink: None,
        carrier: None,
    };
    #[cfg(feature = "audio")]
    if let Some(voice) = &line.voice {
        use crate::audio::{AudioManager, AudioSource, PlayOptions};
        use crate::core::hierarchy::HierarchyExt;
        use gizmo_physics_core::components::{GlobalTransform, Transform};
        let loaded = world
            .get_resource::<AudioManager>()
            .is_some_and(|a| a.is_loaded(voice));
        let source = line.from.as_deref().and_then(|n| named(world, n));
        if let (true, Some(source)) = (loaded, source) {
            let carrier = world.spawn();
            world.add_component(carrier, Transform::default());
            world.add_component(carrier, GlobalTransform::default());
            world.add_component(carrier, AudioSource::new(voice).with_bus(VOICE_BUS));
            world.add_child(source, carrier);
            spoken.carrier = Some(carrier);
        } else if loaded {
            let mut audio = world.get_resource_mut::<AudioManager>();
            let options = PlayOptions::on_bus(VOICE_BUS);
            spoken.sink = audio
                .as_mut()
                .and_then(|a| a.play_with(voice, &options).ok());
        }
    }
    let mut speaking = world.get_resource_mut_or_default::<Speaking>();
    speaking.next += 1;
    spoken.id = speaking.next;
    speaking.lines.push(spoken);
    speaking.next
}

/// Cuts a line short: its voice and its words are gone at once.
pub fn hush(world: &mut World, id: u64) {
    let gone = {
        let Some(mut speaking) = world.get_resource_mut::<Speaking>() else {
            return;
        };
        let at = speaking.lines.iter().position(|s| s.id == id);
        at.map(|i| speaking.lines.remove(i))
    };
    if let Some(spoken) = gone {
        end(world, &spoken);
    }
}

fn end(world: &mut World, spoken: &Spoken) {
    #[cfg(feature = "audio")]
    {
        let of_carrier = spoken
            .carrier
            .and_then(|c| world.get::<crate::audio::AudioSource>(c)?._internal_sink_id);
        if let Some(mut audio) = world.get_resource_mut::<crate::audio::AudioManager>() {
            for sink in spoken.sink.into_iter().chain(of_carrier) {
                audio.stop(sink);
            }
        }
    }
    if let Some(carrier) = spoken.carrier.filter(|c| world.is_alive(*c)) {
        world.despawn(carrier);
    }
}

/// What is being said now, in the player's language: `(speaker, words)`, the first begun first.
#[must_use]
pub fn spoken_now(world: &World) -> Vec<(String, String)> {
    let Some(speaking) = world.get_resource::<Speaking>() else {
        return Vec::new();
    };
    speaking
        .lines
        .iter()
        .map(|s| (words(world, &s.line.speaker), words(world, &s.line.text)))
        .collect()
}

/// Ends the lines that are over, and puts the others' words on the screen. One of the frame's clocks
/// ([`advance_frame_clocks`](super::render::advance_frame_clocks)): a paused game's lines wait.
pub(super) fn speech_system(world: &mut World, dt: f32) {
    let over: Vec<Spoken> = {
        let Some(mut speaking) = world.get_resource_mut::<Speaking>() else {
            return;
        };
        if speaking.lines.is_empty() && speaking.shown.is_none() {
            return;
        }
        for spoken in &mut speaking.lines {
            spoken.left -= dt;
        }
        let (over, on) = std::mem::take(&mut speaking.lines)
            .into_iter()
            .partition(|s| s.left <= 0.0);
        speaking.lines = on;
        over
    };
    for spoken in &over {
        end(world, spoken);
    }

    let look = world.get_resource::<Subtitles>().map(|s| s.clone());
    let lines = spoken_now(world);
    let wanted = look.filter(|s| s.shown && !lines.is_empty()).map(|look| {
        let written: Vec<String> = lines
            .iter()
            .map(|(speaker, text)| match look.names && !speaker.is_empty() {
                true => format!("{speaker}: {text}"),
                false => text.clone(),
            })
            .collect();
        (written.join("\n"), look)
    });
    let shown = world
        .get_resource_mut::<Speaking>()
        .and_then(|mut s| s.shown.take())
        .filter(|(e, ..)| world.is_alive(*e));
    let now = match (shown, wanted) {
        (Some((e, words, look)), Some(wanted)) if (&words, &look) == (&wanted.0, &wanted.1) => {
            Some((e, words, look))
        }
        (shown, Some((words, look))) => {
            let entity = shown.map_or_else(|| world.spawn(), |(e, ..)| e);
            world.add_component(entity, subtitle(&words, &look));
            Some((entity, words, look))
        }
        (Some((e, ..)), None) => {
            world.despawn(e);
            None
        }
        (None, None) => None,
    };
    if let Some(mut speaking) = world.get_resource_mut::<Speaking>() {
        speaking.shown = now;
    }
}

fn subtitle(words: &str, look: &Subtitles) -> Text {
    let mut text = Text::pinned(
        "",
        look.font,
        look.size_px,
        TextAnchor::BottomCenter,
        Vec2::new(0.0, -look.margin),
    )
    .with_align(TextAlign::Center)
    .with_max_width(look.max_width)
    .with_shadow(TextShadow::new(
        Vec2::new(0.0, 1.0),
        3.0,
        Vec4::new(0.0, 0.0, 0.0, 0.9),
    ));
    let mut span = Span::new(words);
    if look.background > 0.0 {
        let dark = Vec4::new(0.0, 0.0, 0.0, look.background.min(1.0));
        span = span.boxed(InlineBox::new(dark).pad(look.size_px * 0.3, look.size_px * 0.1));
    }
    text = text.rich([span]);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on_screen(world: &World) -> Option<String> {
        let texts = world.query::<&Text>();
        let found = texts.iter().next().map(|t| t.content.clone());
        found
    }

    /// **The words are up as long as the line lasts, in the language chosen now**, two at once one over
    /// the other, and gone after; switched off, they are not shown and the line goes on.
    #[test]
    fn a_line_is_read_while_it_is_said() {
        let mut world = World::new();
        let mut locale = Locale::new("tr");
        locale.insert("tr", "captain", "Kaptan");
        locale.insert("tr", "warn", "Güverteye çıkmayın, kapılar kilitlenecek.");
        locale.insert("en", "captain", "Captain");
        locale.insert("en", "warn", "Stay off the deck.");
        world.insert_resource(locale);
        world.insert_resource(Subtitles::new(FontId::UNRESOLVED));
        say(&mut world, &Line::new("warn").by("captain").lasting(2.0));
        speech_system(&mut world, 0.5);
        let shown = on_screen(&world).unwrap();
        assert_eq!(shown, "Kaptan: Güverteye çıkmayın, kapılar kilitlenecek.");

        world
            .get_resource_mut::<Locale>()
            .unwrap()
            .set_language("en");
        let second = say(&mut world, &Line::new("Osman!").lasting(9.0));
        speech_system(&mut world, 0.5);
        let shown = on_screen(&world).unwrap();
        assert_eq!(shown, "Captain: Stay off the deck.\nOsman!");

        world.get_resource_mut::<Subtitles>().unwrap().shown = false;
        speech_system(&mut world, 0.5);
        assert_eq!(on_screen(&world), None);
        assert_eq!(spoken_now(&world).len(), 2);
        world.get_resource_mut::<Subtitles>().unwrap().shown = true;
        speech_system(&mut world, 0.6);
        assert_eq!(on_screen(&world).unwrap(), "Osman!");
        hush(&mut world, second);
        speech_system(&mut world, 0.1);
        assert_eq!(on_screen(&world), None);
    }

    /// A line lasts as long as its voice, plays it on the voices' bus, from who says it when it is
    /// someone's, and with no voice as long as its words take to read.
    #[cfg(feature = "audio")]
    #[test]
    fn a_line_lasts_as_long_as_its_voice() {
        use crate::audio::{AudioManager, AudioSource};
        use gizmo_physics_core::components::{GlobalTransform, Transform};
        let mut world = World::new();
        let (mut audio, _mix) = AudioManager::offline(2, 48_000);
        audio.load_samples("voice", &vec![0.1; 24_000], 8_000);
        world.insert_resource(audio);
        let line = Line::new("a").voiced("voice");
        assert!((line.duration(&world) - 3.25).abs() < 0.02);
        assert_eq!(Line::new("a").duration(&world), 1.5);
        let long = Line::new(&"word ".repeat(30));
        assert!((long.duration(&world) - 10.8).abs() < 0.01);

        say(&mut world, &line);
        let sink = {
            let speaking = world.get_resource::<Speaking>().unwrap();
            speaking.lines[0].sink.expect("it is heard")
        };
        {
            let audio = world.get_resource::<AudioManager>().unwrap();
            assert_eq!(audio.mixer().sink_bus(sink), Some(VOICE_BUS));
        }
        let captain = world.spawn();
        world.add_component(captain, Transform::default());
        world.add_component(captain, GlobalTransform::default());
        world.add_component(captain, EntityName("captain".into()));
        say(&mut world, &line.clone().from("captain"));
        let sources = |w: &World| w.query::<&AudioSource>().iter().count();
        assert_eq!(sources(&world), 1);
        speech_system(&mut world, 4.0);
        assert_eq!(sources(&world), 0);
        assert!(spoken_now(&world).is_empty());
    }
}
