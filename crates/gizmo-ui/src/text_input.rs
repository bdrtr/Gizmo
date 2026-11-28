//! [`TextInput`] — a field the player types into: a name for the high-score table, a seed, a
//! chat line.

use gizmo_core::Entity;
use gizmo_core::input::Input;
use gizmo_core::query::Query;
use gizmo_core::system::Res;

use crate::components::{Clicked, Interaction};

/// A text field. Put it on a button-like node (a [`ButtonBundle`](crate::ButtonBundle), so it has
/// an [`Interaction`] and a [`Clicked`]) with a `Text` beside it: the `Text`'s own content is the
/// **placeholder**, shown while the field is empty; once something is typed the engine draws the
/// value instead, and while the field has focus a blinking caret where the next character goes, with
/// the selection behind it, as a browser's `<input>` does.
///
/// Pressing on the field focuses it (and only it) and, with a [`CaretHit`] installed (the engine
/// installs one over its fonts), puts the caret at the character pressed on: dragging selects, Shift
/// extends the selection, a double press selects the word. Pressing anywhere else, Escape, or Enter
/// takes the focus away. While focused it takes [`Input::typed_text`] — what the keyboard layout wrote,
/// `ş` and capitals included — at the caret. The editing keys are a browser's, each stepping again
/// at the keyboard's own auto-repeat ([`Input::is_key_just_pressed_or_repeated`]): Backspace and
/// Delete, ← → Home End (with Shift they select), Ctrl+A selects everything, and typing over a
/// selection replaces it. Enter marks it [`submitted`](Self::is_submitted) for that frame — or, in a
/// [`multiline`](Self::multiline) field (`<textarea>`), starts a new line.
///
/// Before this a game had no way to ask for a name: the input layer reported physical keys only.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TextInput {
    /// What has been typed. A game may write it (clearing a chat line after sending it); the caret
    /// then stays where it was, or at the end if the text got shorter.
    pub value: String,
    /// The most characters it takes; `0` is no limit.
    pub max_chars: usize,
    /// Enter starts a new line instead of submitting — a `<textarea>`.
    pub multiline: bool,
    /// Drawn as `•`s — `<input type="password">`.
    pub password: bool,
    /// Whether it has the keyboard — seen (the caret), so saved.
    focused: bool,
    /// Where the next character goes, in characters from the start.
    caret: usize,
    /// The selection's other end, when there is one.
    anchor: Option<usize>,
    /// This frame's Enter — a pulse, not saved.
    #[serde(skip)]
    submitted: bool,
    /// When it was last edited or focused, on [`TextCaretClock`]: the caret is drawn solid for half
    /// a second from then and blinks after.
    #[serde(skip)]
    touched: f64,
    /// The primary button went down on it and is still held: the caret follows the pointer.
    #[serde(skip)]
    dragging: bool,
    /// When and at which character it was last pressed — what makes the next press a double one.
    #[serde(skip)]
    last_press: Option<(f64, usize)>,
}

/// Which character a point is at in a field: `(world, field, pointer in window pixels)` → the
/// character index the caret goes to (the nearest boundary). Installed by whatever lays the field's
/// text out — the engine's renderer, over its fonts; without one a press focuses the field and leaves
/// the caret where it was.
#[derive(Clone)]
pub struct CaretHit(pub std::sync::Arc<dyn Fn(&gizmo_core::World, Entity, (f32, f32)) -> Option<usize> + Send + Sync>);

impl std::fmt::Debug for CaretHit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CaretHit(..)")
    }
}

/// The keys of one frame of editing, as [`text_input_system`] reads them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct EditKeys {
    /// Backspace.
    pub backspace: bool,
    /// Delete.
    pub delete: bool,
    /// ←.
    pub left: bool,
    /// →.
    pub right: bool,
    /// Home.
    pub home: bool,
    /// End.
    pub end: bool,
    /// Enter.
    pub enter: bool,
    /// Escape.
    pub escape: bool,
    /// Shift held: the arrows and Home/End select.
    pub shift: bool,
    /// Ctrl+A.
    pub select_all: bool,
}

/// Seconds of real time, kept by [`text_input_system`] — what a caret blinks by (game time stops
/// while a menu has the game paused; the caret should not).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TextCaretClock(pub f64);

impl TextInput {
    /// An empty field taking up to `max_chars` characters (`0` for no limit).
    #[must_use]
    pub fn new(max_chars: usize) -> Self {
        Self { max_chars, ..Self::default() }
    }

    /// Builder form: a `<textarea>` — Enter starts a new line.
    #[must_use]
    pub fn multiline(mut self) -> Self {
        self.multiline = true;
        self
    }

    /// Builder form: an `<input type="password">` — drawn as `•`s.
    #[must_use]
    pub fn password(mut self) -> Self {
        self.password = true;
        self
    }

    /// Whether it has the keyboard.
    #[must_use]
    pub fn is_focused(&self) -> bool {
        self.focused
    }

    /// Gives it the keyboard (or takes it away) — a menu opening on its name field. The caret goes
    /// to the end, as a browser's `focus()` puts it.
    pub fn set_focused(&mut self, focused: bool) {
        if focused && !self.focused {
            self.caret = self.len();
            self.anchor = None;
        }
        self.focused = focused;
    }

    /// Whether Enter was pressed in it this frame.
    #[must_use]
    pub fn is_submitted(&self) -> bool {
        self.submitted
    }

    fn len(&self) -> usize {
        self.value.chars().count()
    }

    /// Where the caret is, in characters from the start (never past the end).
    #[must_use]
    pub fn caret(&self) -> usize {
        self.caret.min(self.len())
    }

    /// Puts the caret at `at` characters (clamped), with nothing selected.
    pub fn set_caret(&mut self, at: usize) {
        self.caret = at.min(self.len());
        self.anchor = None;
    }

    /// The selected characters, `start..end`, when any are.
    #[must_use]
    pub fn selection(&self) -> Option<std::ops::Range<usize>> {
        let (a, c) = (self.anchor?.min(self.len()), self.caret());
        (a != c).then(|| a.min(c)..a.max(c))
    }

    /// Selects everything — Ctrl+A.
    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.caret = self.len();
    }

    /// Selects the word around character `at` — a double press: the run of letters and digits it is in
    /// (or of anything else that is not a space, or of spaces).
    pub fn select_word(&mut self, at: usize) {
        let chars: Vec<char> = self.value.chars().collect();
        let at = at.min(chars.len());
        let class = |c: char| if c.is_alphanumeric() || c == '_' { 0 } else if c.is_whitespace() { 1 } else { 2 };
        // (the character after the boundary, or the one before at the end)
        let Some(&k) = chars.get(at).or_else(|| at.checked_sub(1).and_then(|i| chars.get(i))) else { return };
        let k = class(k);
        let mut a = at.min(chars.len().saturating_sub(1));
        while a > 0 && class(chars[a - 1]) == k {
            a -= 1;
        }
        let mut b = at;
        while b < chars.len() && class(chars[b]) == k {
            b += 1;
        }
        self.anchor = Some(a);
        self.caret = b;
    }

    /// When it was last edited or focused, on [`TextCaretClock`].
    #[must_use]
    pub fn touched(&self) -> f64 {
        self.touched
    }

    /// Whether the caret is drawn at `now` (on [`TextCaretClock`]): solid for half a second after an
    /// edit, then half a second on, half off — Chrome's 500 ms.
    #[must_use]
    pub fn caret_shown(&self, now: f64) -> bool {
        self.focused && (((now - self.touched).max(0.0) / 0.5) as u64).is_multiple_of(2)
    }

    /// What the engine draws for it: the value (as `•`s for a password), or `None` while it is
    /// empty and unfocused (the `Text`'s placeholder is drawn then). The caret is drawn apart from it.
    #[must_use]
    pub fn display(&self) -> Option<String> {
        if self.value.is_empty() && !self.focused {
            return None;
        }
        Some(if self.password { "•".repeat(self.len()) } else { self.value.clone() })
    }

    /// Byte offset of character `i` in what [`display`](Self::display) shows.
    #[must_use]
    pub fn display_byte(&self, i: usize) -> usize {
        if self.password {
            return i.min(self.len()) * '•'.len_utf8();
        }
        self.value.char_indices().nth(i).map_or(self.value.len(), |(b, _)| b)
    }

    /// Takes the selection out; the caret goes to where it was.
    fn delete_selection(&mut self) -> bool {
        let Some(r) = self.selection() else {
            self.anchor = None;
            return false;
        };
        let (a, b) = (self.display_byte_plain(r.start), self.display_byte_plain(r.end));
        self.value.replace_range(a..b, "");
        self.caret = r.start;
        self.anchor = None;
        true
    }

    fn display_byte_plain(&self, i: usize) -> usize {
        self.value.char_indices().nth(i).map_or(self.value.len(), |(b, _)| b)
    }

    /// Moves the caret to `to`, selecting from where it was when `shift` is held.
    fn go(&mut self, to: usize, shift: bool) {
        if shift {
            self.anchor.get_or_insert(self.caret);
        } else {
            self.anchor = None;
        }
        self.caret = to;
    }

    /// One frame of editing: `typed` inserted at the caret (over the selection, up to the limit) and
    /// the editing keys. Does nothing unless focused. `now` is [`TextCaretClock`]'s.
    pub fn edit(&mut self, typed: &str, keys: EditKeys, now: f64) {
        self.submitted = false;
        if !self.focused {
            return;
        }
        let before = (self.value.clone(), self.caret, self.anchor);
        self.caret = self.caret();
        let n = self.len();
        if keys.select_all {
            self.select_all();
        }
        if keys.backspace && !self.delete_selection() && self.caret > 0 {
            let (a, b) = (self.display_byte_plain(self.caret - 1), self.display_byte_plain(self.caret));
            self.value.replace_range(a..b, "");
            self.caret -= 1;
        }
        if keys.delete && !self.delete_selection() && self.caret < self.len() {
            let (a, b) = (self.display_byte_plain(self.caret), self.display_byte_plain(self.caret + 1));
            self.value.replace_range(a..b, "");
        }
        if keys.left {
            match self.selection().filter(|_| !keys.shift) {
                Some(r) => self.go(r.start, false),
                None => self.go(self.caret.saturating_sub(1), keys.shift),
            }
        }
        if keys.right {
            match self.selection().filter(|_| !keys.shift) {
                Some(r) => self.go(r.end, false),
                None => self.go((self.caret + 1).min(self.len()), keys.shift),
            }
        }
        // (Home/End: the line's start and end in a textarea, as a browser's are)
        if keys.home {
            let to = if self.multiline { self.value.chars().take(self.caret).collect::<Vec<_>>().iter().rposition(|&c| c == '\n').map_or(0, |i| i + 1) } else { 0 };
            self.go(to, keys.shift);
        }
        if keys.end {
            let to = if self.multiline { self.value.chars().skip(self.caret).position(|c| c == '\n').map_or(self.len(), |i| self.caret + i) } else { self.len() };
            self.go(to, keys.shift);
        }
        let mut insert: String = typed.into();
        if keys.enter && self.multiline {
            insert.push('\n');
        }
        if !insert.is_empty() {
            self.delete_selection();
            for c in insert.chars() {
                if self.max_chars == 0 || self.len() < self.max_chars {
                    let at = self.display_byte_plain(self.caret);
                    self.value.insert(at, c);
                    self.caret += 1;
                }
            }
        }
        let _ = n;
        if keys.enter && !self.multiline {
            self.submitted = true;
            self.focused = false;
            self.anchor = None;
        }
        if keys.escape {
            self.focused = false;
            self.anchor = None;
        }
        if (self.value.clone(), self.caret, self.anchor) != before {
            self.touched = now;
        }
    }
}

gizmo_core::impl_component!(TextInput);

fn key(name: &str) -> u32 {
    gizmo_core::input::keys::code_from_name(name).unwrap_or(u32::MAX)
}

/// Focuses the clicked field, unfocuses the rest on a click elsewhere, and feeds the focused one
/// this frame's typing. Runs after [`ui_interaction_system`](crate::interaction::ui_interaction_system),
/// whose `Clicked` it reads. Keeps [`TextCaretClock`] on the real frame time.
pub fn text_input_system(
    input: Res<Input>,
    time: Option<Res<gizmo_core::time::Time>>,
    clock: Option<gizmo_core::system::ResMut<TextCaretClock>>,
    mut fields: Query<(Entity, &mut TextInput, Option<&Clicked>, Option<&Interaction>)>,
) {
    let now = match clock {
        Some(mut c) => {
            c.0 += f64::from(time.map_or(0.0, |t| t.raw_dt()));
            c.0
        }
        None => 0.0,
    };
    let pressed_anywhere = input.is_mouse_button_just_pressed(0);
    let typed = input.typed_text();
    let fired = |name: &str| input.is_key_just_pressed_or_repeated(key(name));
    let held = |name: &str| input.is_key_pressed(key(name));
    let ctrl = held("lctrl") || held("rctrl");
    let keys = EditKeys {
        backspace: fired("backspace"),
        delete: fired("delete"),
        left: fired("left"),
        right: fired("right"),
        home: fired("home"),
        end: fired("end"),
        enter: fired("enter"),
        escape: input.is_key_just_pressed(key("escape")),
        shift: held("lshift") || held("rshift"),
        select_all: ctrl && input.is_key_just_pressed(key("a")),
    };
    // (Ctrl+A writes no `a`, but a layout may still report one as text)
    let typed = if ctrl { "" } else { typed };
    // (a press on a field focuses it, as a browser's mousedown does; a click without a press — a keyboard's
    // Enter on a focused button — too)
    let clicked: Option<Entity> = fields
        .iter_mut()
        .find(|(_, _, c, i)| c.is_some_and(|c| c.0) || (pressed_anywhere && i.is_some_and(|i| *i == Interaction::Pressed)))
        .map(|(entity, ..)| entity);
    for (entity, mut field, _, interaction) in fields.iter_mut() {
        if let Some(c) = clicked {
            let focus = c == entity;
            if focus && !field.focused {
                field.touched = now;
            }
            field.set_focused(focus);
        } else if pressed_anywhere && interaction.is_none_or(|i| *i == Interaction::None) {
            // A press that is not on this field takes its focus away.
            field.set_focused(false);
        }
        field.edit(typed, keys, now);
    }
}

/// What a press and a drag do to a field once [`text_input_system`] has focused it: the caret goes to
/// the character under the pointer ([`CaretHit`]), follows it while the button is held (selecting from
/// where it went down; with Shift, from where the caret was), and a second press within half a second
/// at the same character selects the word. Without a [`CaretHit`] it does nothing.
pub fn text_input_pointer_system(world: &mut gizmo_core::World) {
    let Some(hit) = world.get_resource::<CaretHit>().map(|h| h.0.clone()) else { return };
    let Some((pointer, pressed, held, shift)) = world.get_resource::<Input>().map(|i| {
        let (x, y) = i.mouse_position();
        ((x, y), i.is_mouse_button_just_pressed(0), i.is_mouse_button_pressed(0), i.is_key_pressed(key("lshift")) || i.is_key_pressed(key("rshift")))
    }) else {
        return;
    };
    let now = world.get_resource::<TextCaretClock>().map_or(0.0, |c| c.0);
    let fields: Vec<(Entity, bool, bool)> = world
        .query::<(Entity, &TextInput, Option<&Interaction>)>()
        .iter()
        .filter(|(_, f, _)| f.focused)
        .map(|(e, f, i)| (e, f.dragging, i.is_some_and(|i| *i == Interaction::Pressed)))
        .collect();
    for (e, dragging, on_it) in fields {
        let press = pressed && on_it;
        if !(press || dragging) {
            continue;
        }
        let at = hit(world, e, pointer);
        let mut q = world.query_mut::<&mut TextInput>();
        let Some(mut f) = q.get_mut(e) else { continue };
        if !held && !press {
            f.dragging = false;
            continue;
        }
        let Some(at) = at else { continue };
        if press {
            let double = f.last_press.is_some_and(|(t, i)| now - t <= 0.5 && i == at);
            f.last_press = if double { None } else { Some((now, at)) };
            f.touched = now;
            if double {
                f.select_word(at);
                f.dragging = false;
                continue;
            }
            let from = if shift { f.anchor.unwrap_or(f.caret()) } else { at };
            f.anchor = Some(from);
            f.caret = at;
            f.dragging = true;
        } else if f.caret != at {
            f.caret = at;
            f.touched = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(f: impl FnOnce(&mut EditKeys)) -> EditKeys {
        let mut e = EditKeys::default();
        f(&mut e);
        e
    }

    #[test]
    fn a_focused_field_takes_typing_backspace_and_enter() {
        let mut f = TextInput::new(5);
        f.edit("ab", EditKeys::default(), 0.0);
        assert_eq!(f.value, "", "an unfocused field took typing");
        f.set_focused(true);
        f.edit("Şeker", EditKeys::default(), 0.0);
        assert_eq!(f.value, "Şeker");
        f.edit("!", EditKeys::default(), 0.0);
        assert_eq!(f.value, "Şeker", "past the limit");
        f.edit("", k(|e| e.backspace = true), 0.0);
        assert_eq!(f.value, "Şeke");
        assert_eq!((f.display().as_deref(), f.caret()), (Some("Şeke"), 4));
        f.edit("", k(|e| e.enter = true), 0.0);
        assert!(f.is_submitted() && !f.is_focused());
        f.edit("", EditKeys::default(), 0.0);
        assert!(!f.is_submitted(), "submitted lasts one frame");
        assert_eq!(TextInput::new(0).display(), None, "empty and unfocused shows the placeholder");
        let mut empty = TextInput::new(0);
        empty.set_focused(true);
        assert_eq!(empty.display().as_deref(), Some(""), "focused and empty: nothing but the caret");
    }

    /// The caret moves with the arrows and Home/End, typing goes in at it, Backspace and Delete take
    /// the character before and after it — in characters, `ş` being two bytes.
    #[test]
    fn typing_goes_in_at_the_caret() {
        let mut f = TextInput::new(0);
        f.set_focused(true);
        f.edit("aşb", EditKeys::default(), 0.0);
        f.edit("", k(|e| e.left = true), 0.0);
        f.edit("X", EditKeys::default(), 0.0);
        assert_eq!((f.value.as_str(), f.caret()), ("aşXb", 3));
        f.edit("", k(|e| e.home = true), 0.0);
        f.edit("", k(|e| e.delete = true), 0.0);
        assert_eq!((f.value.as_str(), f.caret()), ("şXb", 0));
        f.edit("", k(|e| e.end = true), 0.0);
        f.edit("", k(|e| e.left = true), 0.0);
        f.edit("", k(|e| e.backspace = true), 0.0);
        assert_eq!((f.value.as_str(), f.caret()), ("şb", 1));
        f.edit("", k(|e| e.right = true), 0.0);
        f.edit("", k(|e| e.right = true), 0.0);
        assert_eq!(f.caret(), 2, "not past the end");
        f.value = "a".into();
        assert_eq!(f.caret(), 1, "a shorter value written by the game keeps the caret inside it");
    }

    /// Shift+arrows and Ctrl+A select; typing, Backspace or Delete replace the selection; an arrow
    /// without Shift drops it at its own end.
    #[test]
    fn a_selection_is_replaced_by_what_is_typed() {
        let mut f = TextInput::new(0);
        f.set_focused(true);
        f.edit("merhaba", EditKeys::default(), 0.0);
        f.edit("", k(|e| { e.left = true; e.shift = true; }), 0.0);
        f.edit("", k(|e| { e.left = true; e.shift = true; }), 0.0);
        assert_eq!(f.selection(), Some(5..7));
        f.edit("ns", EditKeys::default(), 0.0);
        assert_eq!((f.value.as_str(), f.selection()), ("merhans", None));
        f.edit("", k(|e| e.select_all = true), 0.0);
        assert_eq!(f.selection(), Some(0..7));
        f.edit("", k(|e| e.left = true), 0.0);
        assert_eq!((f.caret(), f.selection()), (0, None), "← collapses to the start");
        f.edit("", k(|e| { e.end = true; e.shift = true; }), 0.0);
        f.edit("", k(|e| e.backspace = true), 0.0);
        assert_eq!(f.value, "", "Backspace took the selection");
    }

    /// A textarea: Enter is a new line, not a submit; Home and End are the line's.
    #[test]
    fn a_multiline_field_takes_enter_as_a_new_line() {
        let mut f = TextInput::new(0).multiline();
        f.set_focused(true);
        f.edit("ab", k(|e| e.enter = true), 0.0);
        f.edit("cd", EditKeys::default(), 0.0);
        assert_eq!(f.value, "ab\ncd");
        assert!(f.is_focused() && !f.is_submitted());
        f.edit("", k(|e| e.home = true), 0.0);
        assert_eq!(f.caret(), 3, "the second line's start");
        f.edit("", k(|e| { e.left = true; e.left = true; }), 0.0);
        f.edit("", k(|e| e.end = true), 0.0);
        assert_eq!(f.caret(), 2, "the first line's end");
    }

    /// A password shows dots, one per character; the caret's byte offset counts dots.
    #[test]
    fn a_password_shows_dots() {
        let mut f = TextInput::new(0).password();
        f.set_focused(true);
        f.edit("şifre", EditKeys::default(), 0.0);
        assert_eq!(f.display().as_deref(), Some("•••••"));
        assert_eq!(f.display_byte(2), 2 * '•'.len_utf8());
        assert_eq!(f.value, "şifre");
    }

    /// The caret is solid for half a second after an edit, then blinks every half second.
    #[test]
    fn the_caret_blinks_from_the_last_edit() {
        let mut f = TextInput::new(0);
        f.set_focused(true);
        f.edit("a", EditKeys::default(), 10.0);
        assert!(f.caret_shown(10.0) && f.caret_shown(10.49));
        assert!(!f.caret_shown(10.6) && f.caret_shown(11.1));
        f.edit("b", EditKeys::default(), 10.7);
        assert!(f.caret_shown(10.8), "an edit shows it again");
        f.set_focused(false);
        assert!(!f.caret_shown(10.8));
    }

    /// Through the system: a click focuses the field, typing lands in it, a click elsewhere
    /// takes the focus away; a held Backspace repeats at the platform's auto-repeat.
    #[test]
    fn clicking_focuses_and_clicking_elsewhere_unfocuses() {
        use gizmo_core::system::{IntoSystemConfig, Schedule};
        let mut world = gizmo_core::World::new();
        world.insert_resource(Input::new());
        let field = world.spawn_bundle((TextInput::new(0), Clicked(true), Interaction::Hovered));
        let run = |world: &mut gizmo_core::World| {
            let mut s = Schedule::new();
            s.add_di_system(text_input_system.into_config());
            s.build();
            s.run(world, 0.0);
        };
        run(&mut world);
        assert!(world.query::<&TextInput>().get(field).unwrap().is_focused());

        world.query_mut::<&mut Clicked>().get_mut(field).unwrap().0 = false;
        world.get_resource_mut::<Input>().unwrap().on_text("hiya");
        run(&mut world);
        assert_eq!(world.query::<&TextInput>().get(field).unwrap().value, "hiya");

        let bs = key("backspace");
        {
            let mut input = world.get_resource_mut::<Input>().unwrap();
            input.begin_frame();
            input.on_key_pressed(bs);
        }
        run(&mut world);
        for _ in 0..2 {
            let mut input = world.get_resource_mut::<Input>().unwrap();
            input.begin_frame();
            input.on_key_repeated(bs);
            drop(input);
            run(&mut world);
        }
        {
            world.get_resource_mut::<Input>().unwrap().begin_frame();
        }
        run(&mut world);
        assert_eq!(world.query::<&TextInput>().get(field).unwrap().value, "h", "a press and two repeats, then nothing while held");

        {
            let mut input = world.get_resource_mut::<Input>().unwrap();
            input.begin_frame();
            input.on_mouse_button_pressed(0);
        }
        *world.query_mut::<&mut Interaction>().get_mut(field).unwrap() = Interaction::None;
        run(&mut world);
        assert!(!world.query::<&TextInput>().get(field).unwrap().is_focused(), "a click elsewhere kept the focus");
    }

    /// A press puts the caret at the character under the pointer, a drag selects from there, Shift extends
    /// from where the caret was, and a second press at the same character within half a second selects the
    /// word. (A fake `CaretHit`: a character every 10 px.)
    #[test]
    fn a_press_and_a_drag_place_the_caret_and_select() {
        use gizmo_core::system::{IntoSystemConfig, Schedule};
        let mut world = gizmo_core::World::new();
        world.insert_resource(Input::new());
        world.insert_resource(TextCaretClock::default());
        world.insert_resource(CaretHit(std::sync::Arc::new(|_: &gizmo_core::World, _, (x, _): (f32, f32)| Some(((x / 10.0).round() as usize).min(11)))));
        let mut field = TextInput::new(0);
        field.value = "merhaba ben".into();
        let field = world.spawn_bundle((field, Interaction::Hovered));
        let mut s = Schedule::new();
        s.add_di_system(text_input_system.into_config().label("t"));
        s.add_di_system(text_input_pointer_system.into_config().after("t"));
        s.build();
        let mut frame = |world: &mut gizmo_core::World, x: f32, press: bool, release: bool, shift: bool, dt: f64| {
            {
                let mut input = world.get_resource_mut::<Input>().unwrap();
                input.begin_frame();
                input.set_mouse_position(x, 5.0);
                if press {
                    input.on_mouse_button_pressed(0);
                }
                if release {
                    input.on_mouse_button_released(0);
                }
                let sh = key("lshift");
                if shift && !input.is_key_pressed(sh) {
                    input.on_key_pressed(sh);
                } else if !shift && input.is_key_pressed(sh) {
                    input.on_key_released(sh);
                }
            }
            let held = world.get_resource::<Input>().unwrap().is_mouse_button_pressed(0);
            *world.query_mut::<&mut Interaction>().get_mut(field).unwrap() = if held { Interaction::Pressed } else { Interaction::Hovered };
            world.get_resource_mut::<TextCaretClock>().unwrap().0 += dt;
            s.run(world, 0.0);
        };
        let get = |world: &gizmo_core::World| {
            let f = world.query::<&TextInput>();
            let f = f.get(field).unwrap();
            (f.is_focused(), f.caret(), f.selection())
        };
        frame(&mut world, 31.0, true, false, false, 0.0);
        assert_eq!(get(&world), (true, 3, None), "the press focuses it at the third character");
        frame(&mut world, 62.0, false, false, false, 0.1);
        assert_eq!(get(&world), (true, 6, Some(3..6)), "the drag selects");
        frame(&mut world, 62.0, false, true, false, 0.1);
        frame(&mut world, 90.0, false, false, false, 0.1);
        assert_eq!(get(&world).2, Some(3..6), "released: the pointer no longer moves it");
        frame(&mut world, 20.0, true, false, true, 1.0);
        assert_eq!(get(&world).2, Some(2..3), "Shift: from the selection's anchor to the press");
        frame(&mut world, 20.0, false, true, false, 0.1);
        frame(&mut world, 20.0, true, false, false, 1.0);
        assert_eq!(get(&world).2, None, "a press a second later is a single one");
        frame(&mut world, 20.0, false, true, false, 0.1);
        frame(&mut world, 20.0, true, false, false, 0.1);
        assert_eq!(get(&world).2, Some(0..7), "a double press selects the word");
    }
}