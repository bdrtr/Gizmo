//! The drawable size of the window, published to systems as an ECS resource.
//!
//! [`WindowInfo`] is a plain value type with no tie to any windowing backend — `gizmo-core`
//! has no window dependency. Whoever owns the real window is responsible for refreshing this
//! resource on every resize; nothing here observes the platform on its own.

/// Current drawable size of the window, held as an ECS resource.
///
/// Sizes are *meant* to be physical pixels — the same units as the render surface — so
/// `width/height` is directly usable as a camera aspect ratio and as the denominator when
/// mapping cursor coordinates into normalized device space. Nothing here enforces that unit:
/// the resource holds whatever the window owner last wrote, and a host may seed it with a
/// placeholder before the first real resize arrives. It is also not guaranteed to equal the
/// raw window size — the windowed app loop feeds this from the renderer's *effective* surface
/// extent, which the web backend may cap below the window.
///
/// Nothing validates the values either; treat the fields as untrusted when you divide by
/// them. [`WindowInfo::aspect_ratio`] is the only accessor here that guards against a
/// non-positive height. [`Default`] is 1280x720, a placeholder for headless use.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowInfo {
    /// Width in physical pixels — the numerator of [`WindowInfo::aspect_ratio`].
    ///
    /// Unlike `height` it is not guarded anywhere: a zero width alongside a positive height
    /// yields an aspect ratio of `0.0`, passed on to the caller as-is.
    pub width: f32,
    /// Height in physical pixels — the divisor of [`WindowInfo::aspect_ratio`].
    ///
    /// Being the divisor is the whole reason it is the field `aspect_ratio` special-cases; see
    /// there for what a non-positive height yields.
    pub height: f32,
}

impl WindowInfo {
    /// Builds a `WindowInfo` from an explicit physical-pixel size, width first.
    ///
    /// This is the constructor for a size you already know — typically a surface extent in
    /// `u32` pixels cast to `f32`, which is exact up to 2^24 and so lossless for any real
    /// display. When no real size is known yet, prefer [`Default`], whose 1280x720 at least
    /// yields a sane aspect ratio.
    pub fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }

    /// Returns `(width, height)` — in that order, physical pixels.
    ///
    /// A by-value copy of the two fields, not a view: a later resize does not show up in a
    /// tuple already taken. To divide the two, use [`WindowInfo::aspect_ratio`].
    pub fn size(&self) -> (f32, f32) {
        (self.width, self.height)
    }

    /// Width divided by height.
    ///
    /// Returns `1.0` whenever `height <= 0.0` (zero *or* negative), so a minimised or
    /// not-yet-sized window yields a harmless square aspect instead of `inf`/`NaN`
    /// propagating into a projection matrix. `width == 0.0` is deliberately *not* special
    /// cased and still returns `0.0`.
    pub fn aspect_ratio(&self) -> f32 {
        if self.height > 0.0 {
            self.width / self.height
        } else {
            1.0
        }
    }
}

impl Default for WindowInfo {
    fn default() -> Self {
        Self {
            width: 1280.0,
            height: 720.0,
        }
    }
}

/// How many frame pixels one *logical* pixel is — the unit a `Val::Px`, a HUD's font size and a touch
/// stick's radius are written in. An ECS resource the windowed app keeps current; without one the
/// scale is 1.
///
/// The engine works in the frame's pixels (`WindowInfo`), and a pixel is not the same size
/// everywhere: a 22 px HUD line is 22 px on a desktop monitor, but a phone packs 2.75 physical
/// pixels into the space of one, and the frame may be rendered below the screen's resolution on
/// top of that. Measured on a Redmi Note 12 Pro (1080 × 2400, scale factor 2.75, frame 656 wide):
/// 1.67 frame pixels per logical pixel, so a 22 px line came out as 13 logical pixels — too small
/// to read comfortably, and a different size again in the browser.
///
/// On an ordinary desktop window it is exactly 1 and nothing changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayScale(f32);

impl DisplayScale {
    /// The scale for a frame `frame_width` pixels wide shown on a window `physical_width` physical
    /// pixels wide at the platform's `scale_factor` (physical pixels per logical pixel). Anything
    /// not positive and finite gives 1: a minimised window has no meaningful scale.
    #[must_use]
    pub fn from_window(frame_width: f32, physical_width: f32, scale_factor: f32) -> Self {
        let k = frame_width * scale_factor / physical_width;
        Self(if k.is_finite() && k > 0.0 { k } else { 1.0 })
    }

    /// Frame pixels per logical pixel.
    #[must_use]
    pub fn get(self) -> f32 {
        self.0
    }
}

impl Default for DisplayScale {
    fn default() -> Self {
        Self(1.0)
    }
}

/// How much of each window edge the system covers, in frame pixels — on a phone, the navigation
/// bar over the bottom of the app, a camera hole or notch, curved edges. An ECS resource; without
/// one nothing is covered. A control a thumb has to reach, or a panel that must be seen, belongs
/// inside it: a UI root does so with `gizmo_ui::SafeAreaRoot`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SafeArea {
    /// Covered at the left edge.
    pub left: f32,
    /// Covered at the top edge.
    pub top: f32,
    /// Covered at the right edge.
    pub right: f32,
    /// Covered at the bottom edge.
    pub bottom: f32,
}

/// Whether the window can be seen at all, as an ECS resource — a browser page's `document.hidden`.
///
/// Hidden is not unfocused: a window behind another, minimized, on another workspace, or a browser tab
/// in the background is hidden; a visible window that only lost the keyboard is not (that is
/// `Input::is_focused`). What a game does with it is what a page does on `visibilitychange`: play only
/// the sounds that must be heard from the background (a battle running behind another window must not
/// fill the speakers), save, pause.
///
/// The windowed app writes it from the platform: the window's occlusion (`WindowEvent::Occluded`, which
/// a browser gives from the tab's visibility) and, on Android, the app going to the background and
/// coming back. Where the platform does not say (Wayland, Windows), a window whose frames the display
/// has not taken for a second is hidden, until it takes one. No resource reads as visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct WindowVisibility {
    /// The window cannot be seen.
    pub hidden: bool,
}

impl WindowVisibility {
    /// Visible (`hidden` false) or not.
    #[must_use]
    pub const fn new(hidden: bool) -> Self {
        Self { hidden }
    }
}

/// How the mouse cursor behaves over the window — what a game asks of it, as an ECS resource.
///
/// A first-person or third-person game turns the camera with the mouse and must keep the cursor
/// from leaving the window or showing over the scene; nothing in the engine could ask for that.
/// The windowed app applies this resource to the real window whenever it changes (it compares
/// with what it last applied, so writing it every frame costs nothing):
///
/// ```
/// use gizmo_core::window::{CursorGrab, CursorOptions};
/// # let mut world = gizmo_core::World::new();
/// // Mouse-look on: the cursor is held in place and hidden; motion still arrives as
/// // `Input::mouse_delta`, which is fed from raw device motion, not the cursor position.
/// world.insert_resource(CursorOptions::mouse_look());
/// // A menu opened: give the cursor back.
/// world.insert_resource(CursorOptions::default());
/// # assert_eq!(world.get_resource::<CursorOptions>().map(|c| c.grab), Some(CursorGrab::None));
/// ```
///
/// It also says what the cursor looks like over the game ([`shape`](Self::shape)) — a strategy
/// game's crosshair while an order waits for its target, an axe over a tree. A UI node can say
/// what it looks like over itself instead (`gizmo_ui::UiCursor`, written to [`HoverCursor`]), as a
/// page's button does over the canvas behind it.
///
/// No resource means the default: free, visible, the platform's arrow. `gizmo-core` has no window,
/// so nothing here applies it — a headless world simply holds the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct CursorOptions {
    /// Whether the cursor is held.
    pub grab: CursorGrab,
    /// Whether it is drawn.
    pub visible: bool,
    /// What it looks like over the game, where no UI node says otherwise ([`HoverCursor`]).
    pub shape: CursorShape,
}

impl CursorOptions {
    /// Free and visible — the window's own behaviour.
    #[must_use]
    pub const fn free() -> Self {
        Self {
            grab: CursorGrab::None,
            visible: true,
            shape: CursorShape::Default,
        }
    }

    /// Held in place and hidden: what mouse-look wants.
    #[must_use]
    pub const fn mouse_look() -> Self {
        Self {
            grab: CursorGrab::Locked,
            visible: false,
            shape: CursorShape::Default,
        }
    }

    /// Replaces the grab mode.
    #[must_use]
    pub const fn with_grab(mut self, grab: CursorGrab) -> Self {
        self.grab = grab;
        self
    }

    /// Replaces the visibility.
    #[must_use]
    pub const fn with_visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    /// Replaces the shape.
    #[must_use]
    pub const fn with_shape(mut self, shape: CursorShape) -> Self {
        self.shape = shape;
        self
    }
}

/// What the cursor looks like — CSS's `cursor`. The platform draws each named shape in its own
/// style; [`Custom`](Self::Custom) is an image the game registered in [`CursorImages`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
#[non_exhaustive]
pub enum CursorShape {
    /// The platform's arrow (`default`).
    #[default]
    Default,
    /// A hand: something to click (`pointer`).
    Pointer,
    /// A cross: a point to pick (`crosshair`).
    Crosshair,
    /// An I-beam: text to type in or select (`text`).
    Text,
    /// Four arrows: something to move (`move`).
    Move,
    /// An open hand: something to drag (`grab`).
    Grab,
    /// A closed hand: something being dragged (`grabbing`).
    Grabbing,
    /// A barred circle: what the click would do is not possible (`not-allowed`).
    NotAllowed,
    /// The arrow, busy: working, but still usable (`progress`).
    Progress,
    /// Busy: not usable until done (`wait`).
    Wait,
    /// A question mark (`help`).
    Help,
    /// Left–right arrows: an edge to drag sideways (`ew-resize`).
    EwResize,
    /// Up–down arrows: an edge to drag up or down (`ns-resize`).
    NsResize,
    /// A registered image ([`CursorImages::add`]). An id no image has draws the arrow.
    Custom(CursorImageId),
}

/// An image registered as a cursor: see [`CursorImages`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct CursorImageId(u32);

/// One cursor image: straight (not premultiplied) RGBA8 rows, top first, and the pixel that points.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CursorImage {
    /// `width × height × 4` bytes.
    pub rgba: Vec<u8>,
    /// Pixels across.
    pub width: u16,
    /// Pixels down.
    pub height: u16,
    /// The pixel at the pointer's position, `(x, y)` from the top-left — CSS's `url(…) x y`.
    pub hotspot: (u16, u16),
}

impl CursorImage {
    /// An image `width × height` from its RGBA bytes, pointing at `hotspot`.
    ///
    /// # Errors
    /// See [`CursorImageError`].
    pub fn new(
        rgba: Vec<u8>,
        width: u16,
        height: u16,
        hotspot: (u16, u16),
    ) -> Result<Self, CursorImageError> {
        if width == 0 || height == 0 {
            return Err(CursorImageError::Empty);
        }
        if width > CursorImage::MAX_SIDE || height > CursorImage::MAX_SIDE {
            return Err(CursorImageError::TooLarge { width, height });
        }
        let expected = usize::from(width) * usize::from(height) * 4;
        if rgba.len() != expected {
            return Err(CursorImageError::WrongLength {
                expected,
                actual: rgba.len(),
            });
        }
        if hotspot.0 >= width || hotspot.1 >= height {
            return Err(CursorImageError::HotspotOutside {
                hotspot,
                width,
                height,
            });
        }
        Ok(Self {
            rgba,
            width,
            height,
            hotspot,
        })
    }

    /// The largest side a cursor image may have: what every desktop platform draws (Windows and
    /// browsers cap a cursor at 256, and some draw only up to 128 without scaling).
    pub const MAX_SIDE: u16 = 256;
}

/// Why an image cannot be a cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CursorImageError {
    /// A width or height of zero.
    Empty,
    /// A side over [`CursorImage::MAX_SIDE`].
    TooLarge {
        /// The image's width.
        width: u16,
        /// The image's height.
        height: u16,
    },
    /// The bytes are not `width × height × 4`.
    WrongLength {
        /// `width × height × 4`.
        expected: usize,
        /// What was given.
        actual: usize,
    },
    /// The hotspot is not a pixel of the image.
    HotspotOutside {
        /// The hotspot given.
        hotspot: (u16, u16),
        /// The image's width.
        width: u16,
        /// The image's height.
        height: u16,
    },
}

impl std::fmt::Display for CursorImageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "a cursor image has no pixels"),
            Self::TooLarge { width, height } => {
                write!(
                    f,
                    "a {width} × {height} cursor image is over {} pixels on a side",
                    CursorImage::MAX_SIDE
                )
            }
            Self::WrongLength { expected, actual } => {
                write!(f, "a cursor image of {actual} bytes, not {expected}")
            }
            Self::HotspotOutside {
                hotspot,
                width,
                height,
            } => {
                write!(
                    f,
                    "the hotspot {hotspot:?} is outside the {width} × {height} cursor image"
                )
            }
        }
    }
}

impl std::error::Error for CursorImageError {}

/// The images a game registered as cursors, as an ECS resource; [`CursorShape::Custom`] names one.
///
/// ```
/// use gizmo_core::window::{CursorImage, CursorImages, CursorOptions, CursorShape};
/// # let mut world = gizmo_core::World::new();
/// let mut images = CursorImages::default();
/// // A 2 × 2 white square pointing with its top-left pixel.
/// let axe = images.add(CursorImage::new(vec![255; 16], 2, 2, (0, 0)).unwrap());
/// world.insert_resource(images);
/// world.insert_resource(CursorOptions::default().with_shape(CursorShape::Custom(axe)));
/// ```
///
/// The windowed app turns each image into a platform cursor the first time it is shown and keeps
/// it; an image is never replaced, so an id always means the same picture.
#[derive(Debug, Clone, Default)]
pub struct CursorImages {
    images: Vec<CursorImage>,
}

impl CursorImages {
    /// Registers `image`; its id names it from now on.
    pub fn add(&mut self, image: CursorImage) -> CursorImageId {
        self.images.push(image);
        CursorImageId(u32::try_from(self.images.len() - 1).unwrap_or(u32::MAX))
    }

    /// The image `id` names, if one was registered.
    #[must_use]
    pub fn get(&self, id: CursorImageId) -> Option<&CursorImage> {
        self.images.get(id.0 as usize)
    }
}

/// What the cursor looks like over the UI node under the pointer, written each frame by `gizmo-ui`
/// (`UiCursor`, the node's own or its nearest ancestor's); `None` where no node says, and then the
/// game's [`CursorOptions::shape`] shows. It wins over the game's because it is in front of it, as
/// a page's button's `cursor` wins over the canvas behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HoverCursor(pub Option<CursorShape>);

impl HoverCursor {
    /// What the window should show: the hovered node's shape, else the game's.
    #[must_use]
    pub fn over(self, options: CursorOptions) -> CursorShape {
        self.0.unwrap_or(options.shape)
    }
}

impl Default for CursorOptions {
    fn default() -> Self {
        Self::free()
    }
}

/// How far a [`CursorOptions`] holds the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum CursorGrab {
    /// Free to leave the window.
    #[default]
    None,
    /// Kept inside the window, still moving.
    Confined,
    /// Held where it is. Where the platform cannot lock (X11), the window falls back to
    /// [`Confined`](Self::Confined) — mouse-look works either way, because it reads raw motion.
    Locked,
}

/// Whether the window fills the screen — what a settings menu or an Alt+Enter handler asks of it,
/// as an ECS resource.
///
/// Nothing in the engine could switch a running game to fullscreen: the window was created
/// windowed and stayed so. The windowed app applies this resource whenever it changes, like
/// [`CursorOptions`]; no resource reads as [`Windowed`](Self::Windowed).
///
/// **On Android** the window is always the screen, and the mode is the system bars: `Fullscreen`
/// hides the status and navigation bars (a tablet's taskbar too — a swipe from the edge shows them
/// for a moment), `Windowed` shows them. There the app starts with `Fullscreen` inserted.
///
/// ```
/// use gizmo_core::window::WindowMode;
/// # let mut world = gizmo_core::World::new();
/// let next = match world.get_resource::<WindowMode>().map(|m| *m).unwrap_or_default() {
///     WindowMode::Windowed => WindowMode::Fullscreen,
///     _ => WindowMode::Windowed,
/// };
/// world.insert_resource(next);
/// # assert_eq!(world.get_resource::<WindowMode>().map(|m| *m), Some(WindowMode::Fullscreen));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum WindowMode {
    /// A normal window.
    #[default]
    Windowed,
    /// Borderless fullscreen on the monitor the window is on — the desktop's resolution, no mode
    /// switch, so Alt+Tab is instant. On Android: the system bars hidden.
    Fullscreen,
}

/// Insert this resource to end the application — the "Quit" button in a menu.
///
/// A game could not ask to quit: the windowed loop exited only when the window was closed, and the
/// headless loop never. Both now check for this after each frame's update and commands, and leave
/// by the same path closing the window takes (the input recording is written, everything drops in
/// order).
///
/// ```
/// # let mut world = gizmo_core::World::new();
/// world.insert_resource(gizmo_core::window::AppExit);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AppExit;

/// The system clipboard — what a text field's Ctrl+C, Ctrl+X and Ctrl+V go through. The windowed loop
/// installs one on the desktop (X11, Wayland, Windows, macOS); a world without one (headless, the
/// browser, a phone) has no clipboard and those keys do nothing. A test installs its own.
#[derive(Clone)]
pub struct Clipboard {
    read: std::sync::Arc<dyn Fn() -> Option<String> + Send + Sync>,
    write: std::sync::Arc<dyn Fn(&str) + Send + Sync>,
}

impl Clipboard {
    /// A clipboard read by `read` and written by `write`.
    pub fn new(
        read: impl Fn() -> Option<String> + Send + Sync + 'static,
        write: impl Fn(&str) + Send + Sync + 'static,
    ) -> Self {
        Self {
            read: std::sync::Arc::new(read),
            write: std::sync::Arc::new(write),
        }
    }

    /// One held in memory, for a test: what was written is what is read.
    #[must_use]
    pub fn in_memory() -> Self {
        let held = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
        let w = held.clone();
        Self::new(
            move || held.lock().ok()?.clone(),
            move |s| {
                if let Ok(mut h) = w.lock() {
                    *h = Some(s.to_string());
                }
            },
        )
    }

    /// Its text, when it holds text.
    #[must_use]
    pub fn read(&self) -> Option<String> {
        (self.read)()
    }

    /// Puts `text` on it.
    pub fn write(&self, text: &str) {
        (self.write)(text);
    }
}

impl std::fmt::Debug for Clipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Clipboard(..)")
    }
}

#[cfg(test)]
mod display_scale_tests {
    use super::*;

    /// A desktop window is 1; the phone it was measured on is 1.67; a frame stretched up in a
    /// browser is under 1; a minimised window does not divide by zero.
    #[test]
    fn the_scale_is_frame_pixels_per_logical_pixel() {
        assert_eq!(DisplayScale::from_window(1280.0, 1280.0, 1.0).get(), 1.0);
        assert!((DisplayScale::from_window(656.0, 1080.0, 2.75).get() - 1.67).abs() < 0.01);
        assert!((DisplayScale::from_window(328.0, 1080.0, 2.75).get() - 0.835).abs() < 0.01);
        assert_eq!(DisplayScale::from_window(100.0, 0.0, 1.0).get(), 1.0);
        assert_eq!(DisplayScale::default().get(), 1.0);
    }

    /// A cursor image is checked when made (size, length, hotspot); registered images keep their
    /// ids; the hovered node's shape wins over the game's, and with no node the game's shows.
    #[test]
    fn cursor_images_are_checked_and_the_hovered_node_wins() {
        assert_eq!(
            CursorImage::new(vec![], 0, 2, (0, 0)),
            Err(CursorImageError::Empty)
        );
        assert_eq!(
            CursorImage::new(vec![0; 12], 2, 2, (0, 0)),
            Err(CursorImageError::WrongLength {
                expected: 16,
                actual: 12
            })
        );
        assert!(matches!(
            CursorImage::new(vec![0; 16], 2, 2, (2, 0)),
            Err(CursorImageError::HotspotOutside { .. })
        ));
        assert!(matches!(
            CursorImage::new(vec![0; 257 * 4], 257, 1, (0, 0)),
            Err(CursorImageError::TooLarge { .. })
        ));
        let mut images = CursorImages::default();
        let a = images.add(CursorImage::new(vec![1; 16], 2, 2, (1, 1)).unwrap());
        let b = images.add(CursorImage::new(vec![2; 4], 1, 1, (0, 0)).unwrap());
        assert_ne!(a, b);
        assert_eq!(
            images.get(a).map(|i| (i.rgba[0], i.hotspot)),
            Some((1, (1, 1)))
        );
        assert_eq!(images.get(b).map(|i| i.rgba[0]), Some(2));
        let game = CursorOptions::default().with_shape(CursorShape::Crosshair);
        assert_eq!(HoverCursor(None).over(game), CursorShape::Crosshair);
        assert_eq!(
            HoverCursor(Some(CursorShape::Pointer)).over(game),
            CursorShape::Pointer
        );
        assert_eq!(CursorOptions::default().shape, CursorShape::Default);
    }
}
