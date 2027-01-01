//! **The player's settings, and the screen they are changed on.** [`start`] reads them where the
//! player left them and keeps the game as they say — volumes, the window, the picture, the language,
//! subtitles, who presses what; [`open_screen`] shows them all, worked with a mouse, the keys or a
//! gamepad, and saves them as it closes.
//!
//! Every part of it could be had before — a slider, a mixer, a key's name — and every game put them
//! together again; a key could be changed only in the editor.
//!
//! ```no_run
//! use gizmo::core::input::ActionMap;
//! use gizmo::prelude::*;
//! use gizmo::settings::{self, Settings};
//!
//! fn setup(world: &mut World) {
//!     let mut actions = ActionMap::new();
//!     actions.bind_key("jump", KeyCode::Space as u32);
//!     world.insert_resource(actions); // its names are the rows, its keys the defaults
//!     settings::start(world, "my-game", Settings::default());
//! }
//!
//! fn update(world: &mut World, input: &Input, font: gizmo::renderer::text::FontId) {
//!     if settings::is_open(world) {
//!         return; // the keys are the screen's
//!     }
//!     if input.is_key_just_pressed(KeyCode::Escape as u32) {
//!         settings::open_screen(world, font);
//!     }
//! }
//! ```
//!
//! The screen's words are in Turkish and English; `settings.*` keys of the game's [`Locale`] say them
//! otherwise or in another language, and `settings.action.jump` names an action. It needs the
//! `UiPlugin`.
//!
//! The settings are in a file of their own beside the game's saves, so a game that writes its save
//! from what it read at the start does not write old settings back.

use crate::app::locale::{Locale, LocalizedText};
use crate::app::save::{SaveData, SaveError};
use crate::app::FrameLimit;
use crate::core::hierarchy::HierarchyExt;
use crate::core::input::{binding_from_name, binding_to_name, ActionMap, Input, InputBinding};
use crate::core::window::WindowMode;
use crate::core::{Entity, World};
use crate::math::{Vec2, Vec4};
use crate::renderer::components::{Text, TextAnchor};
use crate::renderer::text::FontId;
use crate::renderer::Renderer;
use crate::systems::speech::{Subtitles, VOICE_BUS};
use crate::ui::{
    AlignItems, BackgroundColor, ButtonBundle, Clicked, Dropdown, FlexDirection, Interaction,
    JustifyContent, NodeBundle, Scroll, Slider, Style, Toggle, UiNavigation, UiRect, Val, ZIndex,
};
use std::collections::BTreeMap;

/// The volume of everything, among [`Settings::volumes`].
pub const MASTER: &str = "master";

/// What the player has chosen: a resource, from [`start`] on. Changed by the game too, it takes effect
/// the same frame.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Settings {
    /// The mixer's buses and their volumes, 0 to 1; [`MASTER`] is all of them. Those named here are the
    /// ones the screen shows: everything, music, effects (`"sfx"`) and voices, unless the game says.
    pub volumes: BTreeMap<String, f32>,
    /// The whole screen, or a window.
    pub fullscreen: bool,
    /// Whether frames wait for the display.
    pub vsync: bool,
    /// The scene's size against the window's, 0.5 to 1; what is over the scene stays sharp.
    pub picture_scale: f32,
    /// How far things are seen against what the game says, 0.5 to 2
    /// ([`ViewDistance`](crate::renderer::components::ViewDistance)): what has a `DrawDistance` of its own.
    pub view_distance: f32,
    /// Whether anything casts a shadow.
    pub shadows: bool,
    /// The costlier edge smoothing (SMAA), instead of FXAA.
    pub smooth_edges: bool,
    /// The language, as [`Locale`] has it; empty, the one it is in.
    pub language: String,
    /// Whether what is said is written ([`Subtitles::shown`]).
    pub subtitles: bool,
    /// How large ([`Subtitles::size_px`]).
    pub subtitle_size: f32,
    /// What the game multiplies its camera's turning by, 0.2 to 2.
    pub look_speed: f32,
    /// Whether up is down on the camera. The game's to heed, as [`look_speed`](Self::look_speed) is.
    pub invert_look: bool,
    /// What each action is bound to, as [`ActionMap::to_named`] writes it. Empty at [`start`]: as the
    /// world's `ActionMap` has them.
    pub bindings: BTreeMap<String, Vec<String>>,
}

impl Default for Settings {
    fn default() -> Self {
        let volumes = [MASTER, "music", "sfx", VOICE_BUS];
        Self {
            volumes: volumes.iter().map(|v| ((*v).to_owned(), 1.0)).collect(),
            fullscreen: false,
            vsync: true,
            picture_scale: 1.0,
            view_distance: 1.0,
            shadows: true,
            smooth_edges: false,
            language: String::new(),
            subtitles: true,
            subtitle_size: 26.0,
            look_speed: 1.0,
            invert_look: false,
            bindings: BTreeMap::new(),
        }
    }
}

impl Settings {
    /// These, with what `save` holds in place of each it holds. A volume or an action the game no longer
    /// has is dropped, one it has since got is as it is here.
    #[must_use]
    pub fn read(mut self, save: &SaveData) -> Self {
        fn over<T: serde::de::DeserializeOwned>(save: &SaveData, key: &str, value: &mut T) {
            if let Some(saved) = save.get(key) {
                *value = saved;
            }
        }
        let volumes: BTreeMap<String, f32> = save.get("volumes").unwrap_or_default();
        for (bus, volume) in &mut self.volumes {
            if let Some(v) = volumes.get(bus).filter(|v| v.is_finite()) {
                *volume = v.clamp(0.0, 1.0);
            }
        }
        let mut bindings: BTreeMap<String, Vec<String>> = save.get("bindings").unwrap_or_default();
        for (action, bound) in &mut self.bindings {
            if let Some(b) = bindings.remove(action) {
                *bound = b;
            }
        }
        over(save, "fullscreen", &mut self.fullscreen);
        over(save, "vsync", &mut self.vsync);
        over(save, "picture_scale", &mut self.picture_scale);
        over(save, "view_distance", &mut self.view_distance);
        over(save, "shadows", &mut self.shadows);
        over(save, "smooth_edges", &mut self.smooth_edges);
        over(save, "language", &mut self.language);
        over(save, "subtitles", &mut self.subtitles);
        over(save, "subtitle_size", &mut self.subtitle_size);
        over(save, "look_speed", &mut self.look_speed);
        over(save, "invert_look", &mut self.invert_look);
        self
    }

    /// Writes them into `save`, which is not yet on the disk.
    ///
    /// # Errors
    ///
    /// As [`SaveData::set`].
    pub fn write(&self, save: &mut SaveData) -> Result<(), SaveError> {
        save.set("volumes", &self.volumes)?;
        save.set("bindings", &self.bindings)?;
        save.set("fullscreen", &self.fullscreen)?;
        save.set("vsync", &self.vsync)?;
        save.set("picture_scale", &self.picture_scale)?;
        save.set("view_distance", &self.view_distance)?;
        save.set("shadows", &self.shadows)?;
        save.set("smooth_edges", &self.smooth_edges)?;
        save.set("language", &self.language)?;
        save.set("subtitles", &self.subtitles)?;
        save.set("subtitle_size", &self.subtitle_size)?;
        save.set("look_speed", &self.look_speed)?;
        save.set("invert_look", &self.invert_look)
    }

    /// Binds `action` to `binding` in place of what it had on that device — the keyboard and mouse, or
    /// the gamepad. An action that had `binding` gets the other's old one: none is left with nothing
    /// because of it.
    pub fn rebind(&mut self, action: &str, binding: &InputBinding) {
        let Some(name) = binding_to_name(binding) else {
            return;
        };
        let pad = is_pad(&name);
        let Some(bound) = self.bindings.get_mut(action) else {
            return;
        };
        let at = bound.iter().position(|b| is_pad(b) == pad);
        let old = at.map(|i| bound[i].clone());
        bound.retain(|b| is_pad(b) != pad);
        bound.insert(at.unwrap_or(bound.len()).min(bound.len()), name.clone());
        for (other, bound) in &mut self.bindings {
            if other == action {
                continue;
            }
            // (An axis is the same control whatever its threshold.)
            for i in (0..bound.len()).rev() {
                if control(&bound[i]) != control(&name) {
                    continue;
                }
                match &old {
                    Some(old) if !bound.contains(old) => bound[i] = old.clone(),
                    _ => {
                        bound.remove(i);
                    }
                }
            }
        }
    }
}

fn is_pad(binding: &str) -> bool {
    binding.starts_with("pad:") || binding.starts_with("axis:")
}

/// A binding's name without an axis's threshold.
fn control(binding: &str) -> &str {
    match binding.strip_prefix("axis:").and(binding.find(['+', '-'])) {
        Some(sign) => &binding[..=sign],
        None => binding,
    }
}

/// What [`start`] keeps beside the settings.
struct Kept {
    save: SaveData,
    defaults: Settings,
    /// The languages the game itself speaks.
    languages: Vec<String>,
    applied: Option<Settings>,
    /// Whether the mixer has been told: the sound card may be opened later.
    heard: bool,
    subtitled: bool,
    drawn: Option<(f32, bool, bool)>,
    screen: Option<Screen>,
}

/// Reads `game`'s settings, `defaults` where the player has chosen nothing, and keeps the world as they
/// say from now on. Call it once, with the game's `ActionMap` and `Locale` in the world.
pub fn start(world: &mut World, game: &str, defaults: Settings) {
    start_with(world, SaveData::open(&format!("{game}-settings")), defaults);
}

/// [`start`], from a save of the game's choosing.
pub fn start_with(world: &mut World, save: SaveData, mut defaults: Settings) {
    if defaults.bindings.is_empty() {
        if let Some(actions) = world.get_resource::<ActionMap>() {
            defaults.bindings = actions.to_named();
        }
    }
    let languages: Vec<String> = world.get_resource::<Locale>().map_or(Vec::new(), |l| {
        l.languages().iter().map(|l| (*l).to_owned()).collect()
    });
    if defaults.language.is_empty() {
        if let Some(locale) = world.get_resource::<Locale>() {
            defaults.language = locale.language().to_owned();
        }
    }
    if world.get_resource::<Locale>().is_none() {
        let language = Locale::system_language().unwrap_or_else(|| "en".to_owned());
        let mut locale = Locale::new(&language);
        locale.set_fallback("en");
        world.insert_resource(locale);
    }
    if let Some(mut locale) = world.get_resource_mut::<Locale>() {
        for (key, tr, en) in WORDS {
            locale.insert_default("tr", key, tr);
            locale.insert_default("en", key, en);
        }
    }
    let settings = defaults.clone().read(&save);
    world.insert_resource(settings);
    world.insert_resource(Kept {
        save,
        defaults,
        languages,
        applied: None,
        heard: false,
        subtitled: false,
        drawn: None,
        screen: None,
    });
    apply(world);
}

/// Writes the settings to the disk. [`open_screen`]'s closing does.
///
/// # Errors
///
/// As [`SaveData::save`].
pub fn save(world: &mut World) -> Result<(), SaveError> {
    let Some(settings) = world.get_resource::<Settings>().map(|s| s.clone()) else {
        return Ok(());
    };
    match world.get_resource_mut::<Kept>() {
        Some(mut kept) => {
            settings.write(&mut kept.save)?;
            kept.save.save()
        }
        None => Ok(()),
    }
}

/// Has the world as the settings say, where they have changed since it last did: each by itself, so a
/// game's own F11 is not undone by a volume.
fn apply(world: &mut World) {
    let Some(now) = world.get_resource::<Settings>().map(|s| s.clone()) else {
        return;
    };
    let Some((before, heard, subtitled)) = world
        .get_resource::<Kept>()
        .map(|k| (k.applied.clone(), k.heard, k.subtitled))
    else {
        return;
    };
    #[cfg(feature = "audio")]
    let audible = world.get_resource::<crate::audio::AudioManager>().is_some();
    #[cfg(not(feature = "audio"))]
    let audible = false;
    let shown = world.get_resource::<Subtitles>().is_some();
    if before.as_ref() == Some(&now) && heard == audible && subtitled == shown {
        return;
    }
    let old = before.as_ref();
    if old.is_none_or(|o| o.fullscreen != now.fullscreen) {
        world.insert_resource(match now.fullscreen {
            true => WindowMode::Fullscreen,
            false => WindowMode::Windowed,
        });
    }
    if old.is_none_or(|o| o.vsync != now.vsync) {
        let cap = world.get_resource::<FrameLimit>().and_then(|l| l.max_fps);
        world.insert_resource(FrameLimit::new(cap, now.vsync));
    }
    if old.is_none_or(|o| o.view_distance != now.view_distance) {
        world.insert_resource(crate::renderer::components::ViewDistance(now.view_distance));
    }
    if !now.language.is_empty() && old.is_none_or(|o| o.language != now.language) {
        if let Some(mut locale) = world.get_resource_mut::<Locale>() {
            locale.set_language(&now.language);
        }
    }
    if old.is_none_or(|o| o.bindings != now.bindings) && !now.bindings.is_empty() {
        if let Some(mut actions) = world.get_resource_mut::<ActionMap>() {
            for unknown in actions.apply_named(&now.bindings) {
                tracing::warn!(
                    "[settings] '{}' of '{}' is no control: {}",
                    unknown.text,
                    unknown.action,
                    unknown.reason
                );
            }
        }
    }
    if let Some(mut subtitles) = world.get_resource_mut::<Subtitles>() {
        subtitles.shown = now.subtitles;
        subtitles.size_px = now.subtitle_size;
    }
    #[cfg(feature = "audio")]
    if let Some(mut audio) = world.get_resource_mut::<crate::audio::AudioManager>() {
        for (bus, volume) in &now.volumes {
            match bus.as_str() {
                MASTER => audio.mixer_mut().set_master_gain(*volume),
                bus => audio.mixer_mut().set_bus_gain(bus, *volume),
            }
        }
    }
    if let Some(mut kept) = world.get_resource_mut::<Kept>() {
        kept.applied = Some(now);
        kept.heard = audible;
        kept.subtitled = shown;
    }
}

/// Keeps the renderer's half of the settings: in the frame's preparation.
pub(crate) fn keep_picture(world: &mut World, renderer: &mut Renderer) {
    let Some(wanted) = world
        .get_resource::<Settings>()
        .map(|s| (s.picture_scale, s.shadows, s.smooth_edges))
    else {
        return;
    };
    let Some(mut kept) = world.get_resource_mut::<Kept>() else {
        return;
    };
    if kept.drawn == Some(wanted) {
        return;
    }
    let before = kept.drawn.replace(wanted);
    let (scale, shadows, smooth) = wanted;
    if before.is_none_or(|b| b.0 != scale) {
        renderer.set_render_scale(scale);
    }
    if before.is_none_or(|b| b.1 != shadows) {
        renderer.shadow_settings.enabled = shadows;
    }
    if before.is_none_or(|b| b.2 != smooth) {
        renderer.set_smaa(smooth.then_some(crate::renderer::smaa::SmaaQuality::High));
    }
}

// ── The screen ────────────────────────────────────────────────────────────────

/// The screen's words: key, Turkish, English.
const WORDS: &[(&str, &str, &str)] = &[
    ("settings.title", "Ayarlar", "Settings"),
    ("settings.sound", "Ses", "Sound"),
    ("settings.picture", "Görüntü", "Picture"),
    ("settings.game", "Oyun", "Game"),
    ("settings.controls", "Tuşlar", "Controls"),
    ("settings.volume.master", "Bütün sesler", "Everything"),
    ("settings.volume.music", "Müzik", "Music"),
    ("settings.volume.sfx", "Efektler", "Effects"),
    ("settings.volume.voice", "Konuşmalar", "Voices"),
    ("settings.fullscreen", "Tam ekran", "Full screen"),
    ("settings.vsync", "Ekranla eşzamanlı", "Vertical sync"),
    (
        "settings.picture_scale",
        "Görüntü çözünürlüğü",
        "Picture resolution",
    ),
    ("settings.view_distance", "Çizim mesafesi", "View distance"),
    ("settings.shadows", "Gölgeler", "Shadows"),
    ("settings.smooth_edges", "Pürüzsüz kenarlar", "Smooth edges"),
    ("settings.language", "Dil", "Language"),
    ("settings.subtitles", "Altyazılar", "Subtitles"),
    ("settings.subtitle_size", "Altyazı boyu", "Subtitle size"),
    ("settings.look_speed", "Bakış hızı", "Look speed"),
    (
        "settings.invert_look",
        "Yukarı aşağı ters",
        "Invert up and down",
    ),
    ("settings.press", "Bir tuşa basın…", "Press a control…"),
    ("settings.defaults", "Varsayılana dön", "Back to defaults"),
    ("settings.done", "Tamam", "Done"),
    ("settings.percent", "%{v}", "{v}%"),
    ("settings.on", "Açık", "On"),
    ("settings.off", "Kapalı", "Off"),
    ("control.mouse:left", "Sol tık", "Left click"),
    ("control.mouse:right", "Sağ tık", "Right click"),
    ("control.mouse:middle", "Orta tık", "Middle click"),
    ("control.key:space", "Boşluk", "Space"),
    ("control.key:up", "Yukarı ok", "Up arrow"),
    ("control.key:down", "Aşağı ok", "Down arrow"),
    ("control.key:left", "Sol ok", "Left arrow"),
    ("control.key:right", "Sağ ok", "Right arrow"),
    ("control.key:tab", "Tab", "Tab"),
    ("control.key:enter", "Enter", "Enter"),
    ("control.key:backspace", "Geri sil", "Backspace"),
    ("control.key:delete", "Sil", "Delete"),
    ("control.key:lshift", "Sol Shift", "Left Shift"),
    ("control.key:rshift", "Sağ Shift", "Right Shift"),
    ("control.key:lctrl", "Sol Ctrl", "Left Ctrl"),
    ("control.key:rctrl", "Sağ Ctrl", "Right Ctrl"),
    ("control.key:lalt", "Sol Alt", "Left Alt"),
    ("control.key:ralt", "Sağ Alt", "Right Alt"),
    ("control.pad:south", "A / ✕", "A / ✕"),
    ("control.pad:east", "B / ○", "B / ○"),
    ("control.pad:west", "X / □", "X / □"),
    ("control.pad:north", "Y / △", "Y / △"),
];

/// What a language calls itself.
fn own_name(language: &str) -> &str {
    match language {
        "tr" => "Türkçe",
        "en" => "English",
        "de" => "Deutsch",
        "fr" => "Français",
        "es" => "Español",
        "it" => "Italiano",
        "pt" => "Português",
        "ru" => "Русский",
        "ja" => "日本語",
        "ko" => "한국어",
        "zh" => "中文",
        "ar" => "العربية",
        other => other,
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Control {
    Volume(String),
    Fullscreen,
    Vsync,
    PictureScale,
    ViewDistance,
    Shadows,
    SmoothEdges,
    Language,
    Subtitles,
    SubtitleSize,
    LookSpeed,
    InvertLook,
    /// An action's control, on the gamepad or not.
    Binding(String, bool),
    Defaults,
    Done,
}

/// The slider's 0..1 for a setting between two ends.
const PICTURE_SCALE: (f32, f32) = (0.5, 1.0);
const VIEW_DISTANCE: (f32, f32) = (0.5, 2.0);
const SUBTITLE_SIZE: (f32, f32) = (16.0, 48.0);
const LOOK_SPEED: (f32, f32) = (0.2, 2.0);

fn part((low, high): (f32, f32), value: f32) -> f32 {
    ((value - low) / (high - low)).clamp(0.0, 1.0)
}

fn value((low, high): (f32, f32), part: f32) -> f32 {
    low + (high - low) * part
}

struct Screen {
    root: Entity,
    controls: Vec<(Entity, Control)>,
    /// The binding that waits for a press.
    waiting: Option<(String, bool)>,
    /// Frames until the keys walk the menu again: not in the one that bound Enter.
    rest: u8,
    /// Whether they did before the screen.
    walked: bool,
}

/// Whether the settings are on the screen.
#[must_use]
pub fn is_open(world: &World) -> bool {
    world
        .get_resource::<Kept>()
        .is_some_and(|k| k.screen.is_some())
}

/// The strings for one control: its name on the left of the row.
fn name_of(control: &Control) -> String {
    match control {
        Control::Volume(bus) => format!("settings.volume.{bus}"),
        Control::Fullscreen => "settings.fullscreen".into(),
        Control::Vsync => "settings.vsync".into(),
        Control::PictureScale => "settings.picture_scale".into(),
        Control::ViewDistance => "settings.view_distance".into(),
        Control::Shadows => "settings.shadows".into(),
        Control::SmoothEdges => "settings.smooth_edges".into(),
        Control::Language => "settings.language".into(),
        Control::Subtitles => "settings.subtitles".into(),
        Control::SubtitleSize => "settings.subtitle_size".into(),
        Control::LookSpeed => "settings.look_speed".into(),
        Control::InvertLook => "settings.invert_look".into(),
        Control::Binding(action, _) => format!("settings.action.{action}"),
        Control::Defaults => "settings.defaults".into(),
        Control::Done => "settings.done".into(),
    }
}

/// Shows the settings over everything, in `font`. Nothing before [`start`], or when they are shown.
pub fn open_screen(world: &mut World, font: FontId) {
    if is_open(world) {
        return;
    }
    let Some(settings) = world.get_resource::<Settings>().map(|s| s.clone()) else {
        return;
    };
    let Some(languages) = world.get_resource::<Kept>().map(|k| k.languages.clone()) else {
        return;
    };
    // An action or a volume the game has no words for shows its own name.
    if let Some(mut locale) = world.get_resource_mut::<Locale>() {
        let named = settings.bindings.keys().map(|a| ("action", a));
        for (kind, name) in named.chain(settings.volumes.keys().map(|v| ("volume", v))) {
            let key = format!("settings.{kind}.{name}");
            if locale.find(&key).is_none() {
                let language = locale.language().to_owned();
                locale.insert_default(&language, &key, &pretty(name));
            }
        }
    }

    let clear = BackgroundColor(Vec4::ZERO);
    let root = world.spawn_bundle(NodeBundle {
        style: Style {
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            padding: UiRect::all(Val::Px(24.0)),
            row_gap: Val::Px(12.0),
            flex_direction: FlexDirection::Column,
            align_items: Some(AlignItems::Center),
            ..Style::DEFAULT
        },
        background_color: BackgroundColor(Vec4::new(0.006, 0.008, 0.014, 0.96)),
        ..Default::default()
    });
    world.add_component(root, ZIndex(1000));
    let title = world.spawn_bundle(NodeBundle {
        style: Style {
            height: Val::Px(52.0),
            width: Val::Px(ROW),
            flex_shrink: 0.0,
            max_width: Val::Percent(100.0),
            ..Style::DEFAULT
        },
        background_color: clear,
        ..Default::default()
    });
    write(world, title, font, 34.0, TextAnchor::CenterLeft, Vec4::ONE);
    world.add_component(title, LocalizedText::new("settings.title"));
    world.add_child(root, title);
    let list = world.spawn_bundle(NodeBundle {
        style: Style {
            width: Val::Px(ROW),
            max_width: Val::Percent(100.0),
            flex_grow: 1.0,
            flex_basis: Val::Px(0.0),
            min_height: Val::Px(0.0),
            row_gap: Val::Px(6.0),
            padding: UiRect::new(Val::ZERO, Val::Px(14.0), Val::ZERO, Val::ZERO),
            flex_direction: FlexDirection::Column,
            ..Style::DEFAULT
        },
        background_color: clear,
        ..Default::default()
    });
    world.add_component(list, Scroll::default());
    world.add_component(list, crate::ui::ClipContent);
    world.add_child(root, list);

    let mut volumes: Vec<&String> = settings.volumes.keys().collect();
    volumes.sort_by_key(|v| (v.as_str() != MASTER, v.as_str() != "music"));
    let mut groups: Vec<(&str, Vec<Control>)> = vec![
        (
            "settings.sound",
            volumes.into_iter().cloned().map(Control::Volume).collect(),
        ),
        (
            "settings.picture",
            vec![
                Control::Fullscreen,
                Control::Vsync,
                Control::PictureScale,
                Control::ViewDistance,
                Control::Shadows,
                Control::SmoothEdges,
            ],
        ),
        ("settings.game", Vec::new()),
        (
            "settings.controls",
            settings
                .bindings
                .keys()
                .map(|a| Control::Binding(a.clone(), false))
                .collect(),
        ),
    ];
    if languages.len() > 1 {
        groups[2].1.push(Control::Language);
    }
    groups[2].1.extend([
        Control::Subtitles,
        Control::SubtitleSize,
        Control::LookSpeed,
        Control::InvertLook,
    ]);

    let mut controls = Vec::new();
    for (heading, rows) in groups {
        if rows.is_empty() {
            continue;
        }
        let head = world.spawn_bundle(NodeBundle {
            style: Style {
                height: Val::Px(40.0),
                flex_shrink: 0.0,
                ..Style::DEFAULT
            },
            background_color: clear,
            ..Default::default()
        });
        let faint = Vec4::new(0.55, 0.7, 0.95, 1.0);
        write(world, head, font, 20.0, TextAnchor::BottomLeft, faint);
        world.add_component(head, LocalizedText::new(heading));
        world.add_child(list, head);
        for control in rows {
            let row = world.spawn_bundle(NodeBundle {
                style: Style {
                    height: Val::Px(42.0),
                    flex_shrink: 0.0,
                    column_gap: Val::Px(8.0),
                    ..Style::DEFAULT
                },
                background_color: clear,
                ..Default::default()
            });
            world.add_child(list, row);
            let label = world.spawn_bundle(NodeBundle {
                style: Style {
                    flex_grow: 1.0,
                    flex_basis: Val::Px(0.0),
                    ..Style::DEFAULT
                },
                background_color: clear,
                ..Default::default()
            });
            write(world, label, font, 20.0, TextAnchor::CenterLeft, Vec4::ONE);
            world.add_component(label, LocalizedText::new(&name_of(&control)));
            world.add_child(row, label);
            let both = match control {
                Control::Binding(action, _) => vec![
                    Control::Binding(action.clone(), false),
                    Control::Binding(action, true),
                ],
                other => vec![other],
            };
            let width = 320.0 / both.len() as f32 - 4.0 * (both.len() - 1) as f32;
            for control in both {
                let button = button(world, row, font, width);
                match &control {
                    Control::Language => {
                        let names = languages.iter().map(|l| own_name(l));
                        world.add_component(button, Dropdown::new(names, 0));
                    }
                    Control::Volume(_)
                    | Control::PictureScale
                    | Control::ViewDistance
                    | Control::SubtitleSize
                    | Control::LookSpeed => {
                        let fill = Vec4::new(0.04, 0.16, 0.42, 1.0);
                        world.add_component(button, Slider::new(0.0).with_fill(fill));
                    }
                    Control::Binding(..) => {}
                    _ => world.add_component(button, Toggle::new(false)),
                }
                controls.push((button, control));
            }
        }
    }
    let foot = world.spawn_bundle(NodeBundle {
        style: Style {
            width: Val::Px(ROW),
            max_width: Val::Percent(100.0),
            height: Val::Px(48.0),
            flex_shrink: 0.0,
            justify_content: Some(JustifyContent::SpaceBetween),
            ..Style::DEFAULT
        },
        background_color: clear,
        ..Default::default()
    });
    world.add_child(root, foot);
    for control in [Control::Defaults, Control::Done] {
        let button = button(world, foot, font, 240.0);
        world.add_component(button, LocalizedText::new(&name_of(&control)));
        controls.push((button, control));
    }

    let first = controls.first().map(|(e, _)| *e);
    let mut walked = false;
    if let Some(mut nav) = world.get_resource_mut::<UiNavigation>() {
        walked = nav.enabled;
        nav.enabled = true;
        nav.focus(first);
    }
    if let Some(mut kept) = world.get_resource_mut::<Kept>() {
        kept.screen = Some(Screen {
            root,
            controls,
            waiting: None,
            rest: 0,
            walked,
        });
    }
    show_values(world);
}

/// The width of the screen's column.
const ROW: f32 = 760.0;

fn write(world: &mut World, e: Entity, font: FontId, px: f32, anchor: TextAnchor, color: Vec4) {
    let text = Text::screen("", font, px, Vec2::ZERO)
        .with_anchor(anchor)
        .with_color(color);
    world.add_component(e, text);
}

fn button(world: &mut World, under: Entity, font: FontId, width: f32) -> Entity {
    let button = world.spawn_bundle(ButtonBundle {
        style: Style {
            width: Val::Px(width),
            ..Style::DEFAULT
        },
        background_color: BackgroundColor(colour(Interaction::None)),
        ..Default::default()
    });
    write(world, button, font, 18.0, TextAnchor::Center, Vec4::ONE);
    world.add_child(under, button);
    button
}

fn colour(i: Interaction) -> Vec4 {
    match i {
        Interaction::Pressed => Vec4::new(0.05, 0.16, 0.4, 1.0),
        Interaction::Hovered => Vec4::new(0.08, 0.11, 0.18, 1.0),
        _ => Vec4::new(0.022, 0.028, 0.042, 1.0),
    }
}

/// `move_left`, for a person: `Move left`.
fn pretty(name: &str) -> String {
    let spaced = name.replace(['_', '.'], " ");
    let mut letters = spaced.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => spaced,
    }
}

/// A binding's name, for a person.
fn control_name(locale: &Locale, binding: &str) -> String {
    let binding = control(binding);
    if let Some(name) = locale.find(&format!("control.{binding}")) {
        return name.to_owned();
    }
    let bare = binding.split_once(':').map_or(binding, |(_, name)| name);
    pretty(bare)
}

/// Writes the settings' values on the controls.
fn show_values(world: &mut World) {
    let Some(settings) = world.get_resource::<Settings>().map(|s| s.clone()) else {
        return;
    };
    let Some((controls, waiting, languages)) = world.get_resource::<Kept>().and_then(|k| {
        let s = k.screen.as_ref()?;
        Some((s.controls.clone(), s.waiting.clone(), k.languages.clone()))
    }) else {
        return;
    };
    for (entity, control) in controls {
        let slider = |part: f32, label: String| (Some(part), None, label);
        let word = |key: &str| {
            let locale = world.get_resource::<Locale>();
            locale.map_or_else(|| key.to_owned(), |l| l.get(key).to_owned())
        };
        let toggle = |on: bool| {
            let key = if on { "settings.on" } else { "settings.off" };
            (None, Some(on), word(key))
        };
        let percent = |v: f32| {
            let v = format!("{:.0}", v * 100.0);
            let locale = world.get_resource::<Locale>();
            locale.map_or_else(
                || v.clone(),
                |l| l.format("settings.percent", &[("v", v.as_str())]),
            )
        };
        let (part, on, label) = match &control {
            Control::Volume(bus) => {
                let v = settings.volumes.get(bus).copied().unwrap_or(1.0);
                slider(v, percent(v))
            }
            Control::PictureScale => slider(
                part(PICTURE_SCALE, settings.picture_scale),
                percent(settings.picture_scale),
            ),
            Control::ViewDistance => slider(
                part(VIEW_DISTANCE, settings.view_distance),
                percent(settings.view_distance),
            ),
            Control::SubtitleSize => slider(
                part(SUBTITLE_SIZE, settings.subtitle_size),
                format!("{:.0}", settings.subtitle_size),
            ),
            Control::LookSpeed => slider(
                part(LOOK_SPEED, settings.look_speed),
                percent(settings.look_speed),
            ),
            Control::Fullscreen => toggle(settings.fullscreen),
            Control::Vsync => toggle(settings.vsync),
            Control::Shadows => toggle(settings.shadows),
            Control::SmoothEdges => toggle(settings.smooth_edges),
            Control::Subtitles => toggle(settings.subtitles),
            Control::InvertLook => toggle(settings.invert_look),
            Control::Binding(action, pad) => {
                let label = if waiting.as_ref() == Some(&(action.clone(), *pad)) {
                    word("settings.press")
                } else {
                    let bound = settings.bindings.get(action);
                    let locale = world.get_resource::<Locale>();
                    let names: Vec<String> = bound
                        .into_iter()
                        .flatten()
                        .filter(|b| is_pad(b) == *pad)
                        .map(|b| match &locale {
                            Some(locale) => control_name(locale, b),
                            None => b.clone(),
                        })
                        .collect();
                    match names.is_empty() {
                        true => "—".to_owned(),
                        false => names.join(", "),
                    }
                };
                (None, None, label)
            }
            Control::Language => {
                let at = languages.iter().position(|l| *l == settings.language);
                let mut lists = world.query_mut::<&mut Dropdown>();
                if let (Some(mut d), Some(at)) = (lists.get_mut(entity), at) {
                    d.selected = at;
                }
                continue;
            }
            Control::Defaults | Control::Done => continue,
        };
        if let Some(part) = part {
            if let Some(mut s) = world.query_mut::<&mut Slider>().get_mut(entity) {
                if !s.is_dragging() {
                    s.value = part;
                }
            }
        }
        if let Some(on) = on {
            if let Some(mut t) = world.query_mut::<&mut Toggle>().get_mut(entity) {
                t.on = on;
            }
        }
        if let Some(mut t) = world.query_mut::<&mut Text>().get_mut(entity) {
            if t.content != label {
                t.content = label;
            }
        }
    }
}

/// Takes the screen away and saves what was chosen. Its "Done", Escape and the gamepad's east button do.
pub fn close_screen(world: &mut World) {
    let screen = world
        .get_resource_mut::<Kept>()
        .and_then(|mut k| k.screen.take());
    let Some(screen) = screen else { return };
    world.despawn_recursive(screen.root);
    if let Some(mut nav) = world.get_resource_mut::<UiNavigation>() {
        nav.enabled = screen.walked;
        nav.focus(None);
    }
    if let Err(error) = save(world) {
        tracing::warn!("[settings] they could not be saved: {error}");
    }
}

/// The screen's frame and the settings' upkeep: one of the frame's clocks
/// ([`advance_frame_clocks`](crate::systems::render::advance_frame_clocks)).
pub(crate) fn settings_system(world: &mut World) {
    if world.get_resource::<Kept>().is_none() {
        return;
    }
    screen_frame(world);
    apply(world);
}

fn screen_frame(world: &mut World) {
    let Some(input) = world.get_resource::<Input>().map(|i| i.clone()) else {
        return;
    };
    let (controls, waiting) = {
        let Some(mut kept) = world.get_resource_mut::<Kept>() else {
            return;
        };
        let Some(screen) = kept.screen.as_mut() else {
            return;
        };
        if screen.waiting.is_none() && screen.rest > 0 {
            screen.rest -= 1;
        }
        (screen.controls.clone(), screen.waiting.clone())
    };
    let cancel = crate::core::input::code_from_name("escape")
        .is_some_and(|escape| input.is_key_just_pressed(escape));

    if let Some((action, pad)) = waiting {
        let pressed = InputBinding::captured_from(&input);
        let name = pressed.as_ref().and_then(binding_to_name);
        // A press on the other device is not the answer: the row's other button is for that.
        let answer = pressed.filter(|_| name.is_some_and(|n| is_pad(&n) == pad));
        if let (Some(binding), false) = (&answer, cancel) {
            if let Some(mut settings) = world.get_resource_mut::<Settings>() {
                settings.rebind(&action, binding);
            }
        }
        if cancel || answer.is_some() {
            if let Some(mut kept) = world.get_resource_mut::<Kept>() {
                if let Some(screen) = kept.screen.as_mut() {
                    screen.waiting = None;
                    screen.rest = 2;
                }
            }
            show_values(world);
        }
        return;
    }
    let resting = world
        .get_resource::<Kept>()
        .and_then(|k| k.screen.as_ref().map(|s| s.rest > 0))
        .unwrap_or(false);
    if let Some(mut nav) = world.get_resource_mut::<UiNavigation>() {
        nav.enabled = !resting;
    }
    if resting {
        return;
    }
    let away = input
        .gamepad()
        .is_some_and(|p| p.is_just_pressed(crate::core::input::GamepadButton::East));
    let list_open = world.query::<&Dropdown>().iter().any(|d| d.is_open());
    if list_open && (cancel || away) {
        for mut d in world.query_mut::<&mut Dropdown>().iter_mut() {
            d.set_open(false);
        }
        return;
    }
    if cancel || away {
        close_screen(world);
        return;
    }

    let mut settings = match world.get_resource::<Settings>() {
        Some(s) => s.clone(),
        None => return,
    };
    let before = settings.clone();
    let mut done = false;
    let mut wait = None;
    for (entity, control) in &controls {
        let clicked = world.get::<Clicked>(*entity).is_some_and(|c| c.0);
        let slid = world
            .get::<Slider>(*entity)
            .filter(|s| s.just_changed())
            .map(|s| s.value);
        let flipped = world
            .get::<Toggle>(*entity)
            .filter(|t| t.just_changed())
            .map(|t| t.on);
        let picked = world
            .get::<Dropdown>(*entity)
            .filter(|d| d.just_changed())
            .map(|d| d.selected);
        match (control, slid, flipped) {
            (Control::Volume(bus), Some(v), _) => {
                settings.volumes.insert(bus.clone(), v);
            }
            (Control::PictureScale, Some(v), _) => {
                settings.picture_scale = value(PICTURE_SCALE, v);
            }
            (Control::ViewDistance, Some(v), _) => {
                settings.view_distance = value(VIEW_DISTANCE, v);
            }
            (Control::SubtitleSize, Some(v), _) => {
                settings.subtitle_size = value(SUBTITLE_SIZE, v).round();
            }
            (Control::LookSpeed, Some(v), _) => settings.look_speed = value(LOOK_SPEED, v),
            (Control::Fullscreen, _, Some(on)) => settings.fullscreen = on,
            (Control::Vsync, _, Some(on)) => settings.vsync = on,
            (Control::Shadows, _, Some(on)) => settings.shadows = on,
            (Control::SmoothEdges, _, Some(on)) => settings.smooth_edges = on,
            (Control::Subtitles, _, Some(on)) => settings.subtitles = on,
            (Control::InvertLook, _, Some(on)) => settings.invert_look = on,
            (Control::Binding(action, pad), ..) if clicked => wait = Some((action.clone(), *pad)),
            (Control::Defaults, ..) if clicked => {
                if let Some(kept) = world.get_resource::<Kept>() {
                    settings = kept.defaults.clone();
                }
            }
            (Control::Done, ..) if clicked => done = true,
            (Control::Language, ..) => {
                let language = picked.and_then(|i| {
                    let kept = world.get_resource::<Kept>()?;
                    kept.languages.get(i).cloned()
                });
                if let Some(language) = language {
                    settings.language = language;
                }
            }
            _ => {}
        }
        let state = world.get::<Interaction>(*entity).copied();
        let state = state.unwrap_or(Interaction::None);
        if let Some(mut c) = world.query_mut::<&mut BackgroundColor>().get_mut(*entity) {
            c.0 = colour(state);
        }
    }
    let changed = settings != before;
    if changed {
        world.insert_resource(settings);
        // Now, so that the labels below are in a language just chosen.
        apply(world);
    }
    if done {
        close_screen(world);
        return;
    }
    if let Some(wait) = wait {
        if let Some(mut kept) = world.get_resource_mut::<Kept>() {
            if let Some(screen) = kept.screen.as_mut() {
                screen.waiting = Some(wait);
            }
        }
        if let Some(mut nav) = world.get_resource_mut::<UiNavigation>() {
            nav.enabled = false;
        }
    }
    show_values(world);
}

/// Whether `name` is a control this build knows: for a game that writes [`Settings::bindings`] itself.
#[must_use]
pub fn is_control(name: &str) -> bool {
    binding_from_name(name).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simple::HeadlessFrames;
    use crate::ui::{Node, UiPlugin};

    fn code(name: &str) -> u32 {
        crate::core::input::code_from_name(name).unwrap()
    }

    fn actions() -> ActionMap {
        let mut actions = ActionMap::new();
        actions.bind_key("jump", code("space"));
        actions.bind_key("use", code("e"));
        actions.bind_gamepad_button("use", crate::core::input::GamepadButton::South);
        actions
    }

    /// **No action is left without a control by another's getting it**: they change places; and the
    /// other device's binding stays.
    #[test]
    fn a_control_taken_is_a_control_given() {
        let mut s = Settings {
            bindings: actions().to_named(),
            ..Settings::default()
        };
        s.rebind("jump", &InputBinding::Key(code("e")));
        assert_eq!(s.bindings["jump"], ["key:e"]);
        assert_eq!(s.bindings["use"], ["key:space", "pad:south"]);
        s.rebind("use", &InputBinding::MouseButton(0));
        assert_eq!(s.bindings["jump"], ["key:e"]);
        assert_eq!(s.bindings["use"].len(), 2);
        assert!(s.bindings["use"].contains(&"pad:south".to_owned()));
        let east = InputBinding::GamepadButton(crate::core::input::GamepadButton::East);
        s.rebind("jump", &east);
        assert_eq!(s.bindings["jump"], ["key:e", "pad:east"]);
    }

    /// What was chosen is read again, and what the game has since added or taken away is as it is now.
    #[test]
    fn chosen_settings_survive_a_newer_game() {
        let mut save = SaveData::in_memory();
        let mut chosen = Settings {
            bindings: actions().to_named(),
            shadows: false,
            ..Settings::default()
        };
        chosen.volumes.insert("music".into(), 0.25);
        chosen.rebind("jump", &InputBinding::Key(code("q")));
        chosen.write(&mut save).unwrap();
        let mut newer = actions();
        newer.bind_key("dive", code("c"));
        let mut bindings = newer.to_named();
        bindings.remove("use");
        let mut volumes = Settings::default().volumes;
        volumes.insert("rain".into(), 0.8);
        let read = Settings {
            bindings,
            volumes,
            ..Settings::default()
        }
        .read(&save);
        assert_eq!(read.bindings["jump"], ["key:q"]);
        assert_eq!(read.bindings["dive"], ["key:c"]);
        assert_eq!(read.bindings.len(), 2);
        assert!(!read.shadows);
        assert_eq!((read.volumes["music"], read.volumes["rain"]), (0.25, 0.8));
    }

    struct Run(HeadlessFrames);

    impl Run {
        fn frames(&mut self, n: usize) {
            for _ in 0..n {
                self.0.frame(1.0 / 60.0, |_, _, _, _| {});
            }
        }

        fn tap(&mut self, key: &str) {
            self.0.input.on_key_pressed(code(key));
            self.frames(1);
            self.0.input.on_key_released(code(key));
            self.frames(2);
        }

        fn settings(&self) -> Settings {
            self.0.world.get_resource::<Settings>().unwrap().clone()
        }

        /// Walks down to `control` with the keys.
        fn walk_to(&mut self, control: &Control) {
            for _ in 0..60 {
                let on = {
                    let nav = self.0.world.get_resource::<UiNavigation>().unwrap();
                    nav.focused()
                };
                let kept = self.0.world.get_resource::<Kept>().unwrap();
                let screen = kept.screen.as_ref().unwrap();
                let at = screen.controls.iter().find(|(e, _)| Some(*e) == on);
                if at.is_some_and(|(_, c)| c == control) {
                    return;
                }
                drop(kept);
                self.tap("down");
            }
            panic!("{control:?} is not reached with the keys");
        }
    }

    fn game(save: SaveData) -> Run {
        let mut run = HeadlessFrames::new(World::new()).add_plugin(UiPlugin);
        let mut locale = Locale::new("tr");
        locale.insert("tr", "settings.action.jump", "Zıpla");
        locale.insert("en", "settings.action.jump", "Jump");
        run.world.insert_resource(locale);
        run.world.insert_resource(actions());
        run.world
            .insert_resource(crate::core::window::WindowInfo::new(1280.0, 720.0));
        start_with(&mut run.world, save, Settings::default());
        Run(run)
    }

    /// **Somebody who has only a keyboard sets everything**: a volume, the window, the language, a key —
    /// each in effect at once — and finds it so the next time.
    #[test]
    fn the_whole_screen_is_worked_from_the_keyboard() {
        let path = std::env::temp_dir().join(format!("gizmo-settings-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut run = game(SaveData::at(&path));
        #[cfg(feature = "audio")]
        run.0
            .world
            .insert_resource(crate::audio::AudioManager::offline(2, 48_000).0);
        run.frames(2);
        assert!(!is_open(&run.0.world));
        open_screen(&mut run.0.world, HeadlessFrames::font());
        run.frames(3);
        assert!(is_open(&run.0.world));

        run.walk_to(&Control::Volume("music".into()));
        run.tap("left");
        run.tap("left");
        assert!((run.settings().volumes["music"] - 0.9).abs() < 1e-4);
        #[cfg(feature = "audio")]
        {
            let audio = run.0.world.get_resource::<crate::audio::AudioManager>();
            let gain = audio.unwrap().mixer().bus_gain("music");
            assert!((gain - 0.9).abs() < 1e-4, "{gain}");
        }
        run.walk_to(&Control::Fullscreen);
        run.tap("enter");
        let mode = run.0.world.get_resource::<WindowMode>().map(|m| *m);
        assert_eq!(mode, Some(WindowMode::Fullscreen));

        run.walk_to(&Control::Language);
        run.tap("right");
        let language = |run: &Run| {
            let l = run.0.world.get_resource::<Locale>().unwrap();
            l.language().to_owned()
        };
        assert_eq!(language(&run), "en");

        // Enter, asked for as the key, is the key; the menu does not take it for a click.
        run.walk_to(&Control::Binding("jump".into(), false));
        run.tap("enter");
        run.tap("enter");
        assert_eq!(run.settings().bindings["jump"], ["key:enter"]);
        run.frames(3);
        run.tap("enter");
        run.tap("escape");
        assert_eq!(run.settings().bindings["jump"], ["key:enter"]);
        assert!(is_open(&run.0.world), "Escape stopped the asking alone");
        {
            let mut input = Input::new();
            input.on_key_pressed(code("enter"));
            let actions = run.0.world.get_resource::<ActionMap>().unwrap();
            assert!(actions.is_action_just_pressed(&input, "jump"));
        }
        run.frames(3);
        run.tap("escape");
        assert!(!is_open(&run.0.world));
        assert_eq!(run.0.world.query::<&Node>().iter().count(), 0);
        assert!(!run.0.world.get_resource::<UiNavigation>().unwrap().enabled);

        let mut again = game(SaveData::at(&path));
        again.frames(1);
        assert_eq!(again.settings(), run.settings());
        assert_eq!(language(&again), "en");
        open_screen(&mut again.0.world, HeadlessFrames::font());
        again.frames(3);
        again.walk_to(&Control::Defaults);
        again.tap("enter");
        assert_eq!(again.settings().bindings["jump"], ["key:space"]);
        assert_eq!(language(&again), "tr");
        let _ = std::fs::remove_file(&path);
    }

    /// What the game does by itself is not undone by a setting that is not about it.
    #[test]
    fn a_volume_does_not_undo_the_games_own_full_screen() {
        let mut run = game(SaveData::in_memory());
        run.frames(1);
        run.0.world.insert_resource(WindowMode::Fullscreen);
        let mut settings = run.settings();
        settings.volumes.insert(MASTER.into(), 0.5);
        run.0.world.insert_resource(settings);
        run.frames(1);
        let mode = run.0.world.get_resource::<WindowMode>().map(|m| *m);
        assert_eq!(mode, Some(WindowMode::Fullscreen));
    }

    /// The screen as it is drawn, in Turkish, written where `GIZMO_SETTINGS_PNG` says.
    #[test]
    fn the_screen_is_drawn() {
        let _gpu = crate::test_gpu::gpu_lock();
        if !pollster::block_on(Renderer::headless_adapter_available())
            || pollster::block_on(Renderer::headless_adapter_is_software())
        {
            eprintln!("skipping: no usable GPU adapter");
            return;
        }
        let renderer = pollster::block_on(crate::test_gpu::headless_renderer(1280, 720));
        let mut drawn = false;
        let mut frames = crate::simple::GpuFrames::on_renderer(renderer, 1280, 720, |scene, _| {
            let Ok(font) = scene.renderer.load_system_font() else {
                return;
            };
            drawn = true;
            let mut locale = Locale::new("tr");
            locale.insert("tr", "settings.action.jump", "Zıpla");
            locale.insert("en", "settings.action.jump", "Jump");
            scene.world.insert_resource(locale);
            scene.world.insert_resource(actions());
            let settings = Settings {
                picture_scale: 0.75,
                shadows: false,
                ..Settings::default()
            };
            start_with(scene.world, SaveData::in_memory(), settings);
            open_screen(scene.world, font);
        })
        .add_plugin(UiPlugin);
        if !drawn {
            eprintln!("skipping: no font on this machine");
            return;
        }
        for _ in 0..4 {
            frames.frame(1.0 / 60.0, |_, _, _, _| {});
        }
        let picture = frames.capture();
        let bright = picture.chunks(4).filter(|p| p[0] > 200).count();
        assert!(bright > 200, "its words are not on the screen: {bright}");
        if let Some(path) = std::env::var_os("GIZMO_SETTINGS_PNG") {
            let mut ppm = b"P6 1280 720 255\n".to_vec();
            picture
                .chunks(4)
                .for_each(|p| ppm.extend_from_slice(&p[..3]));
            std::fs::write(path, ppm).unwrap();
        }
        let renderer = frames.into_renderer();
        assert_eq!(renderer.render_scale(), 0.75);
        assert!(!renderer.shadow_settings.enabled);
    }
}
