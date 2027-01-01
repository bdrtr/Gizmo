//! Per-frame keyboard, mouse and gamepad state ([`Input`]), logical action names layered on top
//! of it ([`ActionMap`]), and the fighting-game motion buffer and replay records
//! ([`FighterInputBuffer`], [`PlaybackData`]).
//!
//! [`Input`] is a snapshot, not a stream. The platform layer pushes events into it with the
//! `on_*` methods and calls [`Input::begin_frame`] exactly once per frame to roll the
//! edge-triggered "just pressed" / "just released" sets over; skipping or double-calling
//! `begin_frame` is what makes edge queries misfire, not the event methods themselves.
//!
//! Keys and mouse buttons are opaque `u32` codes. `gizmo-core` has no windowing dependency,
//! so the mapping from a physical key to a code is entirely the caller's convention — the
//! examples here spell it `KeyCode as u32` — and it must stay stable, or saved bindings and
//! recorded replays silently start meaning different keys.
//!
//! Gamepads are the exception to that rule: they arrive as the named [`GamepadButton`] and
//! [`GamepadAxis`] enums rather than as opaque codes, because a pad's controls mean the same
//! thing on every platform while a key code does not. The device side of it — hot-plug,
//! per-vendor button layouts, hat switches — is the platform layer's problem, and this module
//! only holds the result. [`Gamepads`] is the collection, [`Gamepad`] is one pad.

pub mod keys;
pub use keys::{code_from_name, NAMED_KEYS};

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// The logical pixels a wheel's line (notch) counts as ([`Input::mouse_scroll_pixels`]): what Chrome reports
/// as `deltaY` for one notch of a mouse wheel.
pub const SCROLL_LINE_PX: f32 = 100.0;

/// Ergonomic input abstraction layer.
///
/// Usage:
/// ```
/// use gizmo_core::prelude::*;
/// // Key codes are the caller's convention — on desktop, winit's `KeyCode as u32`.
/// # enum KeyCode { KeyW = 17, Space = 57 }
///
/// // The platform layer forwards the events:
/// let mut input = Input::new();
/// input.on_key_pressed(KeyCode::KeyW as u32);
/// input.on_key_pressed(KeyCode::Space as u32);
/// input.on_mouse_button_pressed(mouse::LEFT);
/// input.on_mouse_delta(3.0, -2.0);
/// input.on_mouse_scroll(1.0);
///
/// assert!(input.is_key_pressed(KeyCode::KeyW as u32)); // ileri git
/// assert!(input.is_key_just_pressed(KeyCode::Space as u32)); // jump (one-shot)
/// assert!(input.is_mouse_button_pressed(mouse::LEFT)); // fire
/// assert_eq!(input.mouse_delta(), (3.0, -2.0)); // fare hareketi
/// assert_eq!(input.mouse_scroll(), 1.0); // tekerlek
///
/// // `begin_frame` only clears the edge-triggered queries; a held key stays held.
/// input.begin_frame();
/// assert!(input.is_key_pressed(KeyCode::KeyW as u32));
/// assert!(!input.is_key_just_pressed(KeyCode::Space as u32));
/// assert_eq!(input.mouse_delta(), (0.0, 0.0));
/// ```
#[derive(Clone, Serialize, Deserialize)]
pub struct Input {
    // Tuş durumları
    keys_pressed: HashSet<u32>,       // Şu an basılı tuşlar
    keys_just_pressed: HashSet<u32>,  // Bu frame'de yeni basılan
    keys_just_released: HashSet<u32>, // Bu frame'de bırakılan
    /// Keys the platform repeated this frame while held (its auto-repeat) — `is_key_just_pressed_or_repeated`.
    /// `#[serde(default)]`: a replay recorded before it existed still loads (2026-11-28 it had none, and
    /// `a_replay_recorded_before_gamepads_still_loads` caught it).
    #[serde(default)]
    keys_repeated: HashSet<u32>,

    // Fare durumları
    mouse_buttons_pressed: HashSet<u32>,
    mouse_buttons_just_pressed: HashSet<u32>,
    mouse_buttons_just_released: HashSet<u32>,

    // Fare pozisyonu ve hareket
    mouse_position: (f32, f32),
    mouse_delta: (f32, f32),

    // Fare tekerlek (scroll) deltası: satır, dikey (bir fare tekerleğinin çentiği)
    mouse_scroll_delta: f32,
    /// The wheel's horizontal lines this frame (a tilting wheel). Default for replays recorded before it.
    #[serde(default)]
    mouse_scroll_x: f32,
    /// What a touchpad or a precise wheel scrolled this frame, in logical pixels, `(x, y)` — which the platform
    /// reports as pixels rather than lines ([`on_mouse_scroll_pixels`](Self::on_mouse_scroll_pixels)).
    #[serde(default)]
    mouse_scroll_px: (f32, f32),

    /// Connected gamepads and their button/axis state.
    ///
    /// `#[serde(default)]` is what keeps replays recorded before gamepads existed loadable:
    /// the field is simply absent in those files and deserialises to "no pads".
    #[serde(default)]
    gamepads: Gamepads,

    /// Rumble the game has asked for and the platform layer has not yet taken.
    ///
    /// `#[serde(skip)]`, not `#[serde(default)]`: this is an OUTPUT, and a replay records inputs.
    /// See [`crate::input::rumble`] for the three ways treating it as state would go wrong.
    #[serde(skip)]
    rumble_queue: Vec<RumbleRequest>,

    /// The text typed this frame — characters, in order, as the keyboard layout produced them.
    /// `#[serde(default)]` so replays recorded before it load (as "nothing typed").
    #[serde(default)]
    typed: String,

    /// The fingers on the screen. `#[serde(default)]` so replays recorded before touch load (as
    /// "no fingers").
    #[serde(default)]
    touches: touch::Touches,

    /// Whether the cursor is over the window: set by any cursor position, cleared when it leaves
    /// ([`Input::on_cursor_left`]). `false` until the cursor first moves, so a position of
    /// `(0, 0)` that nothing has reported yet is not mistaken for the cursor in the corner — which
    /// is what an RTS's edge scrolling would act on.
    #[serde(default)]
    cursor_inside: bool,

    /// Whether the window has the keyboard focus. `true` until the platform says otherwise.
    #[serde(default = "focused_by_default")]
    focused: bool,
}

fn focused_by_default() -> bool {
    true
}

impl Input {
    /// Creates an empty input state: nothing held, no pending edges, zero scroll, and the
    /// cursor at `(0.0, 0.0)`.
    ///
    /// That cursor origin is a real value, not "unknown". [`Input::on_mouse_moved`] derives
    /// its delta from the previous position, so the very first `on_mouse_moved(x, y)` after
    /// construction reports a delta of the full `(x, y)` — one large spurious flick, which a
    /// mouse-look camera will act on. Seed the position with [`Input::set_mouse_position`]
    /// first when that matters.
    pub fn new() -> Self {
        Self {
            keys_pressed: HashSet::new(),
            keys_just_pressed: HashSet::new(),
            keys_just_released: HashSet::new(),
            keys_repeated: HashSet::new(),
            mouse_buttons_pressed: HashSet::new(),
            mouse_buttons_just_pressed: HashSet::new(),
            mouse_buttons_just_released: HashSet::new(),
            mouse_position: (0.0, 0.0),
            mouse_delta: (0.0, 0.0),
            mouse_scroll_delta: 0.0,
            mouse_scroll_x: 0.0,
            mouse_scroll_px: (0.0, 0.0),
            gamepads: Gamepads::new(),
            rumble_queue: Vec::new(),
            typed: String::new(),
            touches: touch::Touches::default(),
            cursor_inside: false,
            focused: true,
        }
    }

    // ==================== FRAME YAŞAM DÖNGÜSÜ ====================

    /// Must be called at the start of every frame — clears the "just pressed/released" sets
    /// and performs the deferred key releases.
    ///
    /// Logic:
    /// - `on_key_released()` has deferred the removal from `keys_pressed` for keys pressed
    ///   and released in the same frame (fast-tap protection). `begin_frame()` performs
    ///   these deferred removals.
    /// - Then the just_pressed and just_released sets are cleared, the mouse deltas are zeroed.
    pub fn begin_frame(&mut self) {
        // Deferred removal: aynı frame'de basılıp bırakılan tuşları artık kaldır
        for k in &self.keys_just_released {
            self.keys_pressed.remove(k);
        }
        for b in &self.mouse_buttons_just_released {
            self.mouse_buttons_pressed.remove(b);
        }

        self.keys_just_pressed.clear();
        self.keys_just_released.clear();
        self.keys_repeated.clear();
        self.mouse_buttons_just_pressed.clear();
        self.mouse_buttons_just_released.clear();
        self.mouse_delta = (0.0, 0.0);
        self.mouse_scroll_delta = 0.0;
        self.mouse_scroll_x = 0.0;
        self.mouse_scroll_px = (0.0, 0.0);
        self.typed.clear();
        self.touches.begin_frame();
        // Gamepad buttons roll the same way; axes additionally keep this frame's values as
        // the "previous" ones, which is what lets a stick report an edge (see
        // `Gamepad::axis_previous`). A pad unplugged during the frame that just ended is
        // dropped here, one frame after its release edges were readable.
        self.gamepads.begin_frame();
    }

    // ==================== DOKUNMA ====================

    /// Records a finger event — what the platform layer calls for each touch. Positions are window
    /// pixels.
    ///
    /// The first finger down while no other is down **drives the mouse**: it moves the cursor
    /// there (without a jump in `mouse_delta`), presses the left button, drags the cursor as it
    /// moves (accumulating `mouse_delta`, so a drag looks like a mouse drag) and releases the
    /// button when it lifts. Fingers after it only appear in [`touches`](Self::touches).
    pub fn on_touch(&mut self, id: u64, phase: touch::TouchPhase, x: f32, y: f32) {
        use touch::TouchPhase;
        let primary = self.touches.primary == Some(id);
        match phase {
            TouchPhase::Started => {
                // An id the platform reuses before the old finger's frame is over replaces it.
                self.touches.fingers.retain(|t| t.id != id);
                self.touches.fingers.push(touch::Touch {
                    id,
                    position: (x, y),
                    start: (x, y),
                    delta: (0.0, 0.0),
                    just_started: true,
                    just_ended: false,
                });
                if self.touches.primary.is_none() {
                    self.touches.primary = Some(id);
                    self.set_mouse_position(x, y);
                    self.on_mouse_button_pressed(mouse::LEFT);
                }
            }
            TouchPhase::Moved | TouchPhase::Ended | TouchPhase::Cancelled => {
                if let Some(t) = self
                    .touches
                    .fingers
                    .iter_mut()
                    .find(|t| t.id == id && !t.just_ended)
                {
                    t.delta.0 += x - t.position.0;
                    t.delta.1 += y - t.position.1;
                    t.position = (x, y);
                    if phase != TouchPhase::Moved {
                        t.just_ended = true;
                    }
                }
                if primary {
                    self.on_mouse_moved(x, y);
                    if phase != TouchPhase::Moved {
                        self.on_mouse_button_released(mouse::LEFT);
                        self.touches.primary = None;
                    }
                }
            }
        }
    }

    /// Every finger down this frame, plus the ones that lifted during it (`just_ended`), in the
    /// order they came down.
    #[must_use]
    pub fn touches(&self) -> &[touch::Touch] {
        &self.touches.fingers
    }

    /// The finger with this id, if it is down (or lifted this frame).
    #[must_use]
    pub fn touch(&self, id: u64) -> Option<&touch::Touch> {
        self.touches.fingers.iter().find(|t| t.id == id)
    }

    /// Two fingers moving apart or together this frame: the distance between the first two fingers
    /// down now over the distance a frame ago — `1.1` is a 10 % spread (zoom in), `0.9` a pinch.
    /// `None` with fewer than two fingers down, or when they were on top of each other.
    #[must_use]
    pub fn pinch(&self) -> Option<f32> {
        let [a, b] = self.two_fingers()?;
        let now = distance(a.position, b.position);
        let before = distance(sub(a.position, a.delta), sub(b.position, b.delta));
        (before > 1.0 && now > 0.0).then_some(now / before)
    }

    /// Two fingers moving together this frame: the average of their deltas, window pixels — a
    /// two-finger pan, while one finger is left to aim or select. `None` with fewer than two down.
    #[must_use]
    pub fn two_finger_pan(&self) -> Option<(f32, f32)> {
        let [a, b] = self.two_fingers()?;
        Some(((a.delta.0 + b.delta.0) / 2.0, (a.delta.1 + b.delta.1) / 2.0))
    }

    /// A finger that lifted this frame having travelled at least `min_px` from where it came
    /// down: its displacement, window pixels (`y` down). One per frame at most — the first such
    /// finger. A tap, or a drag that came back, is not a swipe.
    ///
    /// Distance, not speed: a slow long drag also counts. Games that care about a flick check the
    /// [`Touch`] themselves.
    #[must_use]
    pub fn swipe(&self, min_px: f32) -> Option<(f32, f32)> {
        self.touches
            .fingers
            .iter()
            .filter(|t| t.just_ended)
            .map(|t| sub(t.position, t.start))
            .find(|d| distance((0.0, 0.0), *d) >= min_px)
    }

    /// The first two fingers that are down (not lifting this frame).
    fn two_fingers(&self) -> Option<[&touch::Touch; 2]> {
        let mut down = self.touches.fingers.iter().filter(|t| !t.just_ended);
        Some([down.next()?, down.next()?])
    }

    /// The finger standing in for the mouse, while it is down.
    #[must_use]
    pub fn primary_touch(&self) -> Option<&touch::Touch> {
        self.touches.primary.and_then(|id| self.touch(id))
    }

    // ==================== METİN GİRDİSİ ====================

    /// Records text the keyboard produced this frame — what the platform layer calls with each
    /// key press's text. Control characters (Backspace, Enter, Tab, Escape, Delete…) are dropped:
    /// they are keys, read through [`is_key_just_pressed`](Self::is_key_just_pressed), not text.
    pub fn on_text(&mut self, text: &str) {
        self.typed.extend(text.chars().filter(|c| !c.is_control()));
    }

    /// The text typed this frame, in order — `"ş"` on a Turkish layout, `"A"` with Shift held,
    /// one character per key repeat. Empty when nothing was typed.
    ///
    /// Key codes say which physical key went down; this says what it **wrote**, which is the
    /// question a name field, a chat box or a console asks. Before this the engine had no text
    /// input at all: a game could read `KeyA` but not tell `a` from `A`, and could not read `ş`.
    #[must_use]
    pub fn typed_text(&self) -> &str {
        &self.typed
    }

    // ==================== TUŞ GİRDİSİ ====================

    /// Returns all pressed keys (for Debug)
    pub fn pressed_keys(&self) -> Vec<u32> {
        self.keys_pressed.iter().copied().collect()
    }

    /// Call when a key is pressed (winit KeyCode's scan code)
    pub fn on_key_pressed(&mut self, key: u32) {
        // Cancel a pending fast-tap deferral: if the key was released and re-pressed
        // within the SAME frame, `begin_frame` would otherwise honor the earlier
        // deferred removal and drop a physically-held key (then spuriously re-fire
        // just_pressed on the next auto-repeat).
        self.keys_just_released.remove(&key);
        if self.keys_pressed.insert(key) {
            self.keys_just_pressed.insert(key);
        }
    }

    /// Call when the platform repeats a held key (its auto-repeat: a key event with `repeat` set). A repeat of
    /// a key not seen pressed counts as a press.
    pub fn on_key_repeated(&mut self, key: u32) {
        if self.keys_pressed.contains(&key) {
            self.keys_repeated.insert(key);
        } else {
            self.on_key_pressed(key);
        }
    }

    /// Call when a key is released.
    ///
    /// If the key was pressed and released in the same frame (if it is in `keys_just_pressed`),
    /// it defers the removal from `keys_pressed` to `begin_frame()`. This way the game does not
    /// miss this "fast tap" — both `is_key_pressed` and `is_key_just_pressed` return true
    /// throughout that frame.
    pub fn on_key_released(&mut self, key: u32) {
        self.keys_just_released.insert(key);
        if !self.keys_just_pressed.contains(&key) {
            // Normal bırakma — hemen sil
            self.keys_pressed.remove(&key);
        }
        // else: fast-tap — begin_frame()'de silinecek
    }

    /// Counts all pressed keys and mouse buttons as released (for focus loss).
    ///
    /// When the window/canvas loses focus (Alt-Tab, browser tab change) the
    /// operating system NO LONGER SENDS a key-up event → the keys pressed at
    /// that moment stay "pressed" forever and the camera/character drifts
    /// away. This clears all pressed states; a key that is still physically
    /// pressed registers again with a new key-down when focus comes back.
    ///
    /// Not-yet-consumed "just pressed" edges are cancelled too — a key pressed on this frame
    /// does not trigger the one-shot action (jump/fire) after the focus loss.
    /// The release edge (`is_key_just_released`), on the other hand, is reported: that is the
    /// method's purpose.
    pub fn release_all(&mut self) {
        for k in self.keys_pressed.drain() {
            self.keys_just_released.insert(k);
        }
        for b in self.mouse_buttons_pressed.drain() {
            self.mouse_buttons_just_released.insert(b);
        }
        // Bekleyen BASMA kenarları da gitmeli, yalnız basılı durum değil. Diğer tüm
        // yollarda `just_pressed ⊆ pressed` tutar (`on_key_pressed` kenarı yalnız
        // `keys_pressed`'e ekleme YENİ ise kaydeder; fast-tap ertelemesi de tuşu
        // `keys_pressed`'de tutar). Yalnız `keys_pressed`'i boşaltmak bu değişmezi
        // kırıyordu: son `begin_frame`'den beri basılan tuş için `is_key_just_pressed()`
        // true kalırken `is_key_pressed()` false oluyordu.
        //
        // Bu durum teorik değil, gözlemleniyor: pencereli döngü `begin_frame()`'i redraw
        // işleyicisinin SONUNDA çağırıyor (gizmo-app windowed/event.rs:692), yani
        // key-down'dan sonra gelen `Focused(false)` → `release_all()` bir SONRAKİ frame'in
        // sistemleri tarafından görülüyor ve odağın kaybedildiği frame'de tek-seferlik
        // aksiyon tetikleniyordu — release_all'ın amacının tam tersi.
        self.keys_just_pressed.clear();
        self.keys_repeated.clear();
        self.mouse_buttons_just_pressed.clear();
        self.mouse_delta = (0.0, 0.0);
        self.mouse_scroll_delta = 0.0;
        self.mouse_scroll_x = 0.0;
        self.mouse_scroll_px = (0.0, 0.0);
        // Gamepads too, and here the OS is not the reason — a driver reading the device
        // directly (evdev, XInput) keeps delivering events to an unfocused window, so without
        // this an Alt-Tabbed game would keep driving. The pads themselves stay in the list:
        // they are still plugged in, they are just not being listened to.
        //
        // The other half of this contract lives in the platform layer: since the buttons a
        // player is still physically holding produced no new events while focus was away, the
        // backend re-reads each pad's state on focus regain (`gizmo-app`'s
        // `GamepadBackend::resync`) so held controls come back rather than waiting for a
        // release-and-press.
        self.gamepads.release_all();
        // Fingers too: a lift that happens while the window is not listening never arrives, and
        // a finger left "down" would hold the emulated mouse button for good.
        for t in &mut self.touches.fingers {
            t.just_ended = true;
            t.just_started = false;
        }
        self.touches.primary = None;
        // Rumble travels the other way, so it needs the opposite treatment: pending requests are
        // dropped and a STOP is queued in their place, or an explosion that started a moment
        // before Alt-Tab keeps shaking a pad nobody is holding. See `input::rumble`.
        self.clear_rumble_on_focus_loss();
    }

    /// Is the key pressed right now? (continuous check)
    #[inline]
    pub fn is_key_pressed(&self, key: u32) -> bool {
        self.keys_pressed.contains(&key)
    }

    /// Was the key pressed on this frame? (one-shot trigger)
    #[inline]
    pub fn is_key_just_pressed(&self, key: u32) -> bool {
        self.keys_just_pressed.contains(&key)
    }

    /// Was the key pressed this frame, or repeated by the platform while held — what a text field's
    /// Backspace, Delete and arrows answer to, as a browser's do: one step on the press, then one per auto-repeat,
    /// at the rate the player set for their keyboard. [`HoldRepeat`] is the game's own
    /// rate instead.
    #[inline]
    #[must_use]
    pub fn is_key_just_pressed_or_repeated(&self, key: u32) -> bool {
        self.keys_just_pressed.contains(&key) || self.keys_repeated.contains(&key)
    }

    /// Was the key released on this frame?
    #[inline]
    pub fn is_key_just_released(&self, key: u32) -> bool {
        self.keys_just_released.contains(&key)
    }

    /// Takes the keyboard away for this frame: its keys released (the release edge is reported),
    /// their press and repeat edges cancelled, the typed text gone. The mouse and the pads are left.
    ///
    /// For a view that does not have the keyboard — a game under an editor's ▶ while a text field of
    /// the editor is typed into.
    pub fn release_keyboard(&mut self) {
        for k in self.keys_pressed.drain() {
            self.keys_just_released.insert(k);
        }
        self.keys_just_pressed.clear();
        self.keys_repeated.clear();
        self.typed.clear();
    }

    /// Takes the mouse away for this frame: its buttons released (the release edge is reported),
    /// their press edges cancelled, no motion and no wheel. The keyboard and the pads are left.
    ///
    /// What [`release_all`](Self::release_all) does on a focus loss, for the mouse alone — for a
    /// view that the pointer is not over (a game drawn into one panel of an editor must not be
    /// clicked through another).
    pub fn release_mouse(&mut self) {
        for b in self.mouse_buttons_pressed.drain() {
            self.mouse_buttons_just_released.insert(b);
        }
        self.mouse_buttons_just_pressed.clear();
        self.mouse_delta = (0.0, 0.0);
        self.mouse_scroll_delta = 0.0;
        self.mouse_scroll_x = 0.0;
        self.mouse_scroll_px = (0.0, 0.0);
    }

    // ==================== FARE GİRDİSİ ====================

    /// Call when a mouse button is pressed (0=Left, 1=Right, 2=Middle)
    pub fn on_mouse_button_pressed(&mut self, button: u32) {
        // See `on_key_pressed`: a re-press cancels a same-frame fast-tap deferral.
        self.mouse_buttons_just_released.remove(&button);
        if self.mouse_buttons_pressed.insert(button) {
            self.mouse_buttons_just_pressed.insert(button);
        }
    }

    /// Call when a mouse button is released
    pub fn on_mouse_button_released(&mut self, button: u32) {
        self.mouse_buttons_just_released.insert(button);
        if !self.mouse_buttons_just_pressed.contains(&button) {
            self.mouse_buttons_pressed.remove(&button);
        }
    }

    /// Is the mouse button pressed?
    #[inline]
    pub fn is_mouse_button_pressed(&self, button: u32) -> bool {
        self.mouse_buttons_pressed.contains(&button)
    }

    /// Was the mouse button pressed on this frame?
    #[inline]
    pub fn is_mouse_button_just_pressed(&self, button: u32) -> bool {
        self.mouse_buttons_just_pressed.contains(&button)
    }

    /// Was the mouse button released on this frame?
    #[inline]
    pub fn is_mouse_button_just_released(&self, button: u32) -> bool {
        self.mouse_buttons_just_released.contains(&button)
    }

    // ==================== FARE POZİSYONU ====================

    /// Call when the mouse screen position changes.
    /// The delta is accumulated from the position difference — it provides a fallback on
    /// platforms without `DeviceEvent::MouseMotion` (web, some Linux configurations).
    pub fn on_mouse_moved(&mut self, x: f32, y: f32) {
        self.mouse_delta.0 += x - self.mouse_position.0;
        self.mouse_delta.1 += y - self.mouse_position.1;
        self.mouse_position = (x, y);
        self.cursor_inside = true;
    }

    /// Updates the mouse screen position — DOES NOT ACCUMULATE a delta.
    /// On platforms that provide `DeviceEvent::MouseMotion` (desktop) the delta comes from
    /// that channel (`on_mouse_delta`); `CursorMoved` must carry only the absolute position,
    /// otherwise the two of them together count the delta TWICE (2× mouse-look sensitivity).
    pub fn set_mouse_position(&mut self, x: f32, y: f32) {
        self.mouse_position = (x, y);
        self.cursor_inside = true;
    }

    /// The cursor left the window: [`Input::cursor_inside`] is `false` until it comes back (any
    /// position reported brings it back).
    pub fn on_cursor_left(&mut self) {
        self.cursor_inside = false;
    }

    /// Whether the cursor is over the window — see the field's docs. The browser's
    /// `mouseenter`/`mouseleave`, winit's `CursorEntered`/`CursorLeft`.
    #[inline]
    pub fn cursor_inside(&self) -> bool {
        self.cursor_inside
    }

    /// The window gained (`true`) or lost the keyboard focus.
    pub fn on_focus(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// Whether the window has the keyboard focus (`document.hasFocus()`).
    #[inline]
    pub fn is_focused(&self) -> bool {
        self.focused
    }

    /// Mouse delta movement (DeviceEvent::MouseMotion).
    /// Since `on_mouse_moved` already accumulates the delta, this method only
    /// provides extra accuracy if the platform supplies `DeviceEvent::MouseMotion`.
    /// The two must not be called together — use one of them according to the platform.
    pub fn on_mouse_delta(&mut self, dx: f32, dy: f32) {
        self.mouse_delta.0 += dx;
        self.mouse_delta.1 += dy;
    }

    /// Mouse screen position
    #[inline]
    pub fn mouse_position(&self) -> (f32, f32) {
        self.mouse_position
    }

    /// The mouse movement on this frame (delta)
    #[inline]
    pub fn mouse_delta(&self) -> (f32, f32) {
        self.mouse_delta
    }

    // ==================== FARE TEKERLEK (SCROLL) ====================

    /// Call when the mouse wheel moves by `delta` lines (notches), vertically.
    /// Positive = up/forward, negative = down/back.
    pub fn on_mouse_scroll(&mut self, delta: f32) {
        self.mouse_scroll_delta += delta;
    }

    /// Call when the wheel moves by lines: `x` right, `y` up/forward — a mouse wheel's notches.
    pub fn on_mouse_scroll_lines(&mut self, x: f32, y: f32) {
        self.mouse_scroll_x += x;
        self.mouse_scroll_delta += y;
    }

    /// Call when the platform reports the scroll in pixels — a touchpad, a precise wheel: `x` right, `y`
    /// up/forward, logical pixels. Until 2026-11-28 the window passed these on as lines, so a touchpad's two
    /// fingers moved a game's zoom about a hundred times as far as a wheel's notch.
    pub fn on_mouse_scroll_pixels(&mut self, x: f32, y: f32) {
        self.mouse_scroll_px.0 += x;
        self.mouse_scroll_px.1 += y;
    }

    /// The vertical scroll on this frame, in lines (a mouse wheel's notches); pixels count as
    /// [`SCROLL_LINE_PX`] to the line. Positive = up/forward, negative = down/back.
    #[inline]
    pub fn mouse_scroll(&self) -> f32 {
        self.mouse_scroll_delta + self.mouse_scroll_px.1 / SCROLL_LINE_PX
    }

    /// The scroll on this frame in logical pixels, `(x right, y up/forward)`; a line counts as [`SCROLL_LINE_PX`].
    /// What a page reads as `deltaX` / `deltaY` (with `y` the other way round): a touchpad's two fingers pan by
    /// it, a pinch's zoom is graded by it.
    #[inline]
    pub fn mouse_scroll_pixels(&self) -> (f32, f32) {
        (
            self.mouse_scroll_px.0 + self.mouse_scroll_x * SCROLL_LINE_PX,
            self.mouse_scroll_px.1 + self.mouse_scroll_delta * SCROLL_LINE_PX,
        )
    }

    // ==================== GAMEPAD ====================
    //
    // The `on_gamepad_*` half is the platform layer's (in this workspace `gizmo-app`, over
    // gilrs); everything below it is the game's. See `input::gamepad` for the state model.

    /// Call when a gamepad appears — at startup for pads already plugged in, and on hot-plug.
    ///
    /// Calling it twice for the same id is safe and is how the platform layer re-announces
    /// pads: an existing entry keeps its held buttons and axes and only refreshes its name.
    pub fn on_gamepad_connected(&mut self, id: GamepadId, name: &str) {
        self.gamepads.connect(id, name);
    }

    /// Call when a gamepad is unplugged.
    ///
    /// Everything the pad held is reported as released and its axes go to zero *on this
    /// frame*; the pad disappears from [`Input::gamepads`] at the next
    /// [`begin_frame`](Input::begin_frame). Unknown ids are ignored — a disconnect never
    /// creates a pad.
    pub fn on_gamepad_disconnected(&mut self, id: GamepadId) {
        self.gamepads.disconnect(id);
    }

    /// Call when a gamepad button goes down.
    ///
    /// Fast taps are preserved exactly as they are for keys: press and release inside one
    /// frame leaves the button readable as held, just-pressed and just-released for that
    /// frame. An event for an id that never connected creates the pad rather than dropping the
    /// press.
    pub fn on_gamepad_button_pressed(&mut self, id: GamepadId, button: GamepadButton) {
        self.gamepads.press(id, button);
    }

    /// Call when a gamepad button comes up.
    pub fn on_gamepad_button_released(&mut self, id: GamepadId, button: GamepadButton) {
        self.gamepads.release(id, button);
    }

    /// Call when a stick or trigger moves.
    ///
    /// The value is stored as given — sticks `-1..=1` with +Y up, triggers `0..=1` — and the
    /// deadzone is applied when the game reads it, not here, so a settings change re-reads the
    /// same input differently instead of needing the device to move again.
    pub fn on_gamepad_axis(&mut self, id: GamepadId, axis: GamepadAxis, value: f32) {
        self.gamepads.set_axis(id, axis, value);
    }

    /// The pad a single-player game should read: the connected one with the lowest id, or
    /// `None` when nothing is plugged in.
    ///
    /// ```
    /// # use gizmo_core::prelude::*;
    /// # use gizmo_core::input::{GamepadButton, GamepadId};
    /// # let mut input = Input::new();
    /// # input.on_gamepad_connected(GamepadId::new(0), "pad");
    /// # input.on_gamepad_button_pressed(GamepadId::new(0), GamepadButton::South);
    /// // Keyboard and pad, side by side — the pad is simply absent when unplugged.
    /// let jump = input.is_key_just_pressed(57)
    ///     || input.gamepad().is_some_and(|p| p.is_just_pressed(GamepadButton::South));
    /// assert!(jump);
    /// ```
    #[inline]
    pub fn gamepad(&self) -> Option<&Gamepad> {
        self.gamepads.first()
    }

    /// Every gamepad, for local multiplayer, per-pad settings and controller-select UIs.
    #[inline]
    pub fn gamepads(&self) -> &Gamepads {
        &self.gamepads
    }

    /// Mutable access to the gamepad collection — deadzone settings live here.
    #[inline]
    pub fn gamepads_mut(&mut self) -> &mut Gamepads {
        &mut self.gamepads
    }
}

impl Default for Input {
    fn default() -> Self {
        Self::new()
    }
}

/// Mouse button constants
///
/// The canonical codes for the three standard mouse buttons — the names to use on both sides
/// of the API rather than writing the literals.
///
/// The set is not exhaustive: `Input` stores a button as an opaque `u32`, so codes outside
/// this module (side buttons, tilt wheels) work just as well; there is simply no constant for
/// them here. What matters is that the code the platform layer passes to
/// `on_mouse_button_pressed` is the same one the game queries with.
pub mod mouse {
    /// Primary (left) button.
    ///
    /// Its code is `0`, which is also what an uninitialised or defaulted `u32` holds: there is
    /// no "no button" sentinel in this API, so a button code that was never assigned reads as
    /// a left click rather than as nothing.
    pub const LEFT: u32 = 0;
    /// Secondary button — the one a context menu or alternate fire hangs off.
    pub const RIGHT: u32 = 1;
    /// Wheel click, code `2`. Distinct from wheel *rotation*, which is not a button at all
    /// and arrives through [`Input::on_mouse_scroll`](super::Input::on_mouse_scroll).
    pub const MIDDLE: u32 = 2;
}

// Action mapping and the fighting-game input buffer live in submodules; re-export so the
// public paths (`input::ActionMap`, `input::InputBinding`, `input::FrameRecord`,
// `input::PlaybackData`, …) and the crate-root `pub use input::{...}` stay unchanged.
mod axis;
mod binding_names;
mod fighter;
mod gamepad;
/// [`HoldRepeat`]: a held key that fires again and again.
pub mod hold_repeat;
mod mapping;
pub mod rumble;
/// Fingers on a touchscreen — [`Touch`], and the first one as the mouse.
pub mod touch;
pub use axis::{blend_move_axis, MoveKeys};
pub use binding_names::{binding_from_name, binding_to_name, UnknownBinding};
pub use fighter::{FighterInputBuffer, FrameActions, FrameRecord, PlaybackData};
pub use gamepad::{
    apply_stick_deadzone, apply_trigger_deadzone, gamepad_axis_from_name, gamepad_button_from_name,
    AxisDirection, Gamepad, GamepadAxis, GamepadButton, GamepadDeadzone, GamepadId, Gamepads,
    NAMED_GAMEPAD_AXES, NAMED_GAMEPAD_BUTTONS,
};
pub use hold_repeat::HoldRepeat;
pub use mapping::{ActionMap, InputBinding};
pub use rumble::RumbleRequest;
pub use touch::{Touch, TouchPhase};

fn sub(a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    (a.0 - b.0, a.1 - b.1)
}

fn distance(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Taking the mouse away releases its buttons (a release edge, no press edge), stills it, and
    /// leaves the keyboard.
    #[test]
    fn releasing_the_mouse_leaves_the_keyboard() {
        let mut input = Input::new();
        input.on_key_pressed(87);
        input.on_mouse_button_pressed(0);
        input.on_mouse_delta(3.0, 1.0);
        input.on_mouse_scroll(2.0);
        input.release_mouse();
        assert!(!input.is_mouse_button_pressed(0));
        assert!(!input.is_mouse_button_just_pressed(0));
        assert!(input.is_mouse_button_just_released(0));
        assert_eq!(input.mouse_delta(), (0.0, 0.0));
        assert_eq!(input.mouse_scroll(), 0.0);
        assert!(input.is_key_pressed(87) && input.is_key_just_pressed(87));
    }

    /// Taking the keyboard away releases its keys and what was typed, and leaves the mouse.
    #[test]
    fn releasing_the_keyboard_leaves_the_mouse() {
        let mut input = Input::new();
        input.on_key_pressed(87);
        input.on_text("w");
        input.on_mouse_button_pressed(0);
        input.release_keyboard();
        assert!(!input.is_key_pressed(87) && !input.is_key_just_pressed(87));
        assert!(input.is_key_just_released(87));
        assert!(input.typed_text().is_empty());
        assert!(input.is_mouse_button_pressed(0) && input.is_mouse_button_just_pressed(0));
    }

    /// Typed text accumulates in order within a frame, drops control characters, keeps
    /// non-ASCII letters, and is gone next frame.
    #[test]
    fn typed_text_is_this_frames_characters() {
        let mut input = Input::new();
        input.on_text("A");
        input.on_text("ş");
        input.on_text("\u{8}"); // Backspace
        input.on_text("\r"); // Enter
        input.on_text("1");
        assert_eq!(input.typed_text(), "Aş1");
        input.begin_frame();
        assert_eq!(input.typed_text(), "");
    }

    /// A held key released and re-pressed within the SAME frame must STAY held.
    /// The release defers removal to begin_frame (fast-tap protection); without
    /// cancelling that deferral on the re-press, begin_frame dropped the physically
    /// held key (and it then spuriously re-fired just_pressed on auto-repeat).
    #[test]
    fn fast_tap_release_then_repress_keeps_key_held() {
        let mut input = Input::new();
        input.on_key_pressed(5);
        input.begin_frame(); // 5 is now a plain held key
        assert!(input.is_key_pressed(5));

        // Same frame: release, then immediately re-press.
        input.on_key_released(5);
        input.on_key_pressed(5);
        input.begin_frame();

        assert!(input.is_key_pressed(5), "re-pressed key must stay held");
        assert!(
            !input.is_key_just_pressed(5),
            "no spurious just_pressed after begin_frame"
        );
    }

    // ──── Fast-Tap Testleri ────

    #[test]
    fn test_fast_tap_preserves_pressed_for_one_frame() {
        let mut input = Input::new();

        // Aynı frame'de basılıp bırakılan tuş
        input.on_key_pressed(42);
        input.on_key_released(42);

        // O frame boyunca hem pressed hem just_pressed true olmalı
        assert!(input.is_key_pressed(42), "fast-tap: tuş pressed olmalı");
        assert!(
            input.is_key_just_pressed(42),
            "fast-tap: tuş just_pressed olmalı"
        );
        assert!(
            input.is_key_just_released(42),
            "fast-tap: tuş just_released olmalı"
        );

        // Sonraki frame
        input.begin_frame();

        // Artık hiçbiri true olmamalı
        assert!(
            !input.is_key_pressed(42),
            "sonraki frame: pressed false olmalı"
        );
        assert!(
            !input.is_key_just_pressed(42),
            "sonraki frame: just_pressed false olmalı"
        );
        assert!(
            !input.is_key_just_released(42),
            "sonraki frame: just_released false olmalı"
        );
    }

    #[test]
    fn test_normal_press_release_across_frames() {
        let mut input = Input::new();

        // Frame 1: Tuş basıldı
        input.on_key_pressed(10);
        assert!(input.is_key_pressed(10));
        assert!(input.is_key_just_pressed(10));

        // Frame 2: Tuş hâlâ basılı
        input.begin_frame();
        assert!(input.is_key_pressed(10));
        assert!(!input.is_key_just_pressed(10));

        // Frame 3: Tuş bırakıldı
        input.on_key_released(10);
        assert!(!input.is_key_pressed(10)); // Normal bırakma — hemen silinir
        assert!(input.is_key_just_released(10));

        // Frame 4: Temiz
        input.begin_frame();
        assert!(!input.is_key_pressed(10));
        assert!(!input.is_key_just_released(10));
    }

    #[test]
    fn test_fast_tap_mouse_button() {
        let mut input = Input::new();

        input.on_mouse_button_pressed(mouse::LEFT);
        input.on_mouse_button_released(mouse::LEFT);

        assert!(input.is_mouse_button_pressed(mouse::LEFT));
        assert!(input.is_mouse_button_just_pressed(mouse::LEFT));
        assert!(input.is_mouse_button_just_released(mouse::LEFT));

        input.begin_frame();

        assert!(!input.is_mouse_button_pressed(mouse::LEFT));
        assert!(!input.is_mouse_button_just_pressed(mouse::LEFT));
        assert!(!input.is_mouse_button_just_released(mouse::LEFT));
    }

    // ──── Mouse Delta Testleri ────

    #[test]
    fn test_mouse_moved_accumulates_delta() {
        let mut input = Input::new();

        input.on_mouse_moved(100.0, 200.0);
        // İlk hareket: (0,0) → (100,200) = delta (100, 200)
        assert_eq!(input.mouse_delta(), (100.0, 200.0));

        input.on_mouse_moved(150.0, 250.0);
        // İkinci hareket: (100,200) → (150,250) = ek delta (50, 50), toplam (150, 250)
        assert_eq!(input.mouse_delta(), (150.0, 250.0));

        assert_eq!(input.mouse_position(), (150.0, 250.0));
    }

    #[test]
    fn test_mouse_delta_resets_on_begin_frame() {
        let mut input = Input::new();

        input.on_mouse_moved(100.0, 200.0);
        assert_ne!(input.mouse_delta(), (0.0, 0.0));

        input.begin_frame();
        assert_eq!(input.mouse_delta(), (0.0, 0.0));
        // Pozisyon korunmalı
        assert_eq!(input.mouse_position(), (100.0, 200.0));
    }

    // ──── Odak Kaybı (release_all) Testleri ────

    #[test]
    fn test_release_all_clears_held_keys_and_buttons() {
        let mut input = Input::new();
        input.on_key_pressed(65); // 'A' basılı tutuluyor
        input.on_key_pressed(87); // 'W' basılı tutuluyor
        input.on_mouse_button_pressed(1);
        input.on_mouse_moved(10.0, 10.0);
        input.begin_frame(); // just_pressed temizlenir, pressed KALIR
        assert!(input.is_key_pressed(65));
        assert!(input.is_key_pressed(87));
        assert!(input.is_mouse_button_pressed(1));

        // Odak kaybı: OS artık key-up göndermez → release_all hepsini bırakmalı.
        input.release_all();
        assert!(
            !input.is_key_pressed(65),
            "A odak kaybından sonra hâlâ basılı"
        );
        assert!(
            !input.is_key_pressed(87),
            "W odak kaybından sonra hâlâ basılı"
        );
        assert!(!input.is_mouse_button_pressed(1));
        assert_eq!(input.mouse_delta(), (0.0, 0.0));
        // Bırakma bu frame'de just_released olarak görünür (temiz kenar).
        assert!(input.is_key_just_released(65));
    }

    /// Focus loss must cancel PENDING press edges too, not just the pressed state.
    ///
    /// `begin_frame()` is called at the END of the frame (gizmo-app windowed/event.rs:692), so
    /// in the "key-down, then `Focused(false)`" sequence the key was still inside
    /// `keys_just_pressed` when the next frame's systems ran: jump/fire was being triggered on
    /// the frame where the window was lost. Moreover, while `just_pressed == true` it left
    /// `pressed == false` — a state no other path could produce (in the fast-tap deferral the
    /// key STAYS in `keys_pressed`, see the test above).
    #[test]
    fn the_cursor_is_outside_until_it_reports_a_position_and_after_it_leaves() {
        let mut input = Input::new();
        assert!(
            !input.cursor_inside(),
            "(0, 0) before any report is not the cursor in the corner"
        );
        assert!(
            input.is_focused(),
            "a window is focused until told otherwise"
        );
        input.set_mouse_position(5.0, 7.0);
        assert!(input.cursor_inside());
        input.on_cursor_left();
        assert!(!input.cursor_inside());
        input.on_mouse_moved(9.0, 9.0);
        assert!(input.cursor_inside(), "a move brings it back");
        input.on_focus(false);
        assert!(!input.is_focused());
    }

    #[test]
    fn release_all_cancels_pending_just_pressed_edges() {
        let mut input = Input::new();
        input.on_key_pressed(32); // Space — bu frame içinde basıldı, henüz tüketilmedi
        input.on_mouse_button_pressed(mouse::LEFT);
        assert!(input.is_key_just_pressed(32));
        assert!(input.is_mouse_button_just_pressed(mouse::LEFT));

        input.release_all(); // odak kaybı, frame'in sistemleri daha koşmadan

        assert!(
            !input.is_key_just_pressed(32),
            "odak kaybı bekleyen basma kenarını iptal etmeli"
        );
        assert!(
            !input.is_mouse_button_just_pressed(mouse::LEFT),
            "fare düğmesi için de aynısı"
        );
        assert!(!input.is_key_pressed(32));
        // Bırakma kenarı RAPORLANMALI — release_all'ın amacı bu.
        assert!(input.is_key_just_released(32));
        assert!(input.is_mouse_button_just_released(mouse::LEFT));

        // Odak geri gelince fiziksel olarak basılı tuş yeni bir key-down ile TAZE kenar alır.
        input.on_key_pressed(32);
        assert!(input.is_key_pressed(32) && input.is_key_just_pressed(32));
    }

    // ──── Scroll Testleri ────

    #[test]
    fn test_scroll_accumulates_and_resets() {
        let mut input = Input::new();

        input.on_mouse_scroll(3.0);
        input.on_mouse_scroll(-1.0);
        assert_eq!(input.mouse_scroll(), 2.0);

        input.begin_frame();
        assert_eq!(input.mouse_scroll(), 0.0);
    }

    // ──── Pressed Keys ────

    #[test]
    fn test_pressed_keys() {
        let mut input = Input::new();
        input.on_key_pressed(1);
        input.on_key_pressed(2);
        input.on_key_pressed(3);

        let mut keys = input.pressed_keys();
        keys.sort();
        assert_eq!(keys, vec![1, 2, 3]);
    }

    // ──── ActionMap Testleri ────

    #[test]
    fn test_action_map_key_binding() {
        let mut input = Input::new();
        let mut actions = ActionMap::new();
        actions.bind_key("Jump", 42);

        input.on_key_pressed(42);
        assert!(actions.is_action_pressed(&input, "Jump"));
        assert!(actions.is_action_just_pressed(&input, "Jump"));
    }

    #[test]
    fn test_action_map_mouse_binding() {
        let mut input = Input::new();
        let mut actions = ActionMap::new();
        actions.bind_mouse_button("Attack", mouse::LEFT);

        input.on_mouse_button_pressed(mouse::LEFT);
        assert!(actions.is_action_pressed(&input, "Attack"));
        assert!(actions.is_action_just_pressed(&input, "Attack"));

        input.begin_frame();
        input.on_mouse_button_released(mouse::LEFT);
        assert!(actions.is_action_just_released(&input, "Attack"));
    }

    #[test]
    fn test_action_map_mixed_bindings() {
        let mut input = Input::new();
        let mut actions = ActionMap::new();
        actions.bind_key("Fire", 42);
        actions.bind_mouse_button("Fire", mouse::LEFT);

        // Hiçbiri basılı değil
        assert!(!actions.is_action_pressed(&input, "Fire"));

        // Sadece fare basılı
        input.on_mouse_button_pressed(mouse::LEFT);
        assert!(actions.is_action_pressed(&input, "Fire"));

        input.begin_frame();
        input.on_mouse_button_released(mouse::LEFT);

        // Sadece tuş basılı
        input.on_key_pressed(42);
        assert!(actions.is_action_pressed(&input, "Fire"));
    }

    #[test]
    fn test_action_map_just_released() {
        let mut input = Input::new();
        let mut actions = ActionMap::new();
        actions.bind_key("Charge", 99);

        input.on_key_pressed(99);
        input.begin_frame();
        input.on_key_released(99);

        assert!(actions.is_action_just_released(&input, "Charge"));
        assert!(!actions.is_action_pressed(&input, "Charge"));
    }

    #[test]
    fn test_bind_action_backward_compat() {
        let mut actions = ActionMap::new();
        actions.bind_action("Jump", 42); // Eski API
        assert!(matches!(
            actions.bindings.get("Jump").unwrap()[0],
            InputBinding::Key(42)
        ));
    }

    // ──── ActionMap × Gamepad ────

    /// The point of binding both: the same action name answers to the keyboard and to the pad,
    /// and the player may switch between them mid-session without the game noticing.
    #[test]
    fn an_action_answers_to_the_keyboard_and_the_pad_alike() {
        let pad = GamepadId::new(0);
        let mut actions = ActionMap::new();
        actions.bind_key("Jump", 57);
        actions.bind_gamepad_button("Jump", GamepadButton::South);

        let mut input = Input::new();
        input.on_gamepad_connected(pad, "pad");

        input.on_key_pressed(57);
        assert!(actions.is_action_just_pressed(&input, "Jump"));

        input.begin_frame();
        input.on_key_released(57);
        input.begin_frame();
        assert!(!actions.is_action_pressed(&input, "Jump"));

        input.on_gamepad_button_pressed(pad, GamepadButton::South);
        assert!(actions.is_action_just_pressed(&input, "Jump"));
        assert!(actions.is_action_pressed(&input, "Jump"));

        input.begin_frame();
        input.on_gamepad_button_released(pad, GamepadButton::South);
        assert!(actions.is_action_just_released(&input, "Jump"));
    }

    /// An axis bound as a button must fire ONCE per push. Without the previous-frame value it
    /// would re-fire every frame the stick is held over, which turns one menu step into a
    /// scroll to the bottom of the list.
    #[test]
    fn an_axis_binding_fires_once_per_push() {
        let pad = GamepadId::new(0);
        let mut actions = ActionMap::new();
        actions.bind_gamepad_axis(
            "MenuRight",
            GamepadAxis::LeftStickX,
            AxisDirection::Positive,
            0.5,
        );

        let mut input = Input::new();
        input.on_gamepad_connected(pad, "pad");

        input.on_gamepad_axis(pad, GamepadAxis::LeftStickX, 0.8);
        assert!(actions.is_action_pressed(&input, "MenuRight"));
        assert!(actions.is_action_just_pressed(&input, "MenuRight"));

        input.begin_frame(); // still held over
        assert!(actions.is_action_pressed(&input, "MenuRight"));
        assert!(
            !actions.is_action_just_pressed(&input, "MenuRight"),
            "holding must not re-fire"
        );

        input.on_gamepad_axis(pad, GamepadAxis::LeftStickX, 0.0);
        assert!(actions.is_action_just_released(&input, "MenuRight"));
        assert!(!actions.is_action_pressed(&input, "MenuRight"));

        // The other direction is a different binding and must stay silent throughout.
        input.begin_frame();
        input.on_gamepad_axis(pad, GamepadAxis::LeftStickX, -0.9);
        assert!(!actions.is_action_pressed(&input, "MenuRight"));
    }

    /// The fighting-game buffer reads its frames through [`ActionMap`], so binding the pad is
    /// all it takes to make a motion input enterable on a d-pad — there is no second code path
    /// and nothing in `FighterInputBuffer` knows a gamepad exists. This is the test that says
    /// so, because "it should work by construction" is how a stack quietly does not.
    #[test]
    fn a_quarter_circle_motion_can_be_entered_on_a_dpad() {
        let pad = GamepadId::new(0);
        let mut actions = ActionMap::new();
        actions.bind_gamepad_button("Down", GamepadButton::DPadDown);
        actions.bind_gamepad_button("Forward", GamepadButton::DPadRight);
        actions.bind_gamepad_button("Punch", GamepadButton::West);

        let mut input = Input::new();
        input.on_gamepad_connected(pad, "pad");
        let mut buffer = FighterInputBuffer::new(60);
        let tracked = ["Down", "Forward", "Punch"];

        let frame = |input: &mut Input, buffer: &mut FighterInputBuffer| {
            buffer.update(input, &actions, &tracked);
            input.begin_frame();
        };

        // ↓ — hold it, as a player would.
        input.on_gamepad_button_pressed(pad, GamepadButton::DPadDown);
        frame(&mut input, &mut buffer);
        // ↘ — down and forward together, the diagonal a d-pad expresses as two buttons.
        input.on_gamepad_button_pressed(pad, GamepadButton::DPadRight);
        frame(&mut input, &mut buffer);
        // → — down released.
        input.on_gamepad_button_released(pad, GamepadButton::DPadDown);
        frame(&mut input, &mut buffer);
        // Punch.
        input.on_gamepad_button_pressed(pad, GamepadButton::West);
        frame(&mut input, &mut buffer);

        assert!(
            buffer.check_combo_strict(&tracked, 12),
            "quarter-circle-forward + punch must register from the pad"
        );
    }

    /// Local multiplayer: one map per player, each watching its own pad. Player one's stick
    /// must not move player two.
    #[test]
    fn a_map_watching_one_pad_ignores_the_other() {
        let (p1, p2) = (GamepadId::new(0), GamepadId::new(1));
        let mut input = Input::new();
        input.on_gamepad_connected(p1, "one");
        input.on_gamepad_connected(p2, "two");

        let mut player_one = ActionMap::new();
        player_one.bind_gamepad_button("Fire", GamepadButton::RightTrigger);
        player_one.watch_gamepad(Some(p1));
        let mut player_two = player_one.clone();
        player_two.watch_gamepad(Some(p2));
        assert_eq!(player_two.watched_gamepad(), Some(p2));

        input.on_gamepad_button_pressed(p2, GamepadButton::RightTrigger);
        assert!(!player_one.is_action_pressed(&input, "Fire"));
        assert!(player_two.is_action_pressed(&input, "Fire"));

        // The default — watching nothing in particular — answers to either pad.
        let mut anyone = ActionMap::new();
        anyone.bind_gamepad_button("Fire", GamepadButton::RightTrigger);
        assert!(anyone.is_action_pressed(&input, "Fire"));
    }
}
