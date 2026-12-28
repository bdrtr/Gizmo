use gizmo_math::{Vec2, Vec4};

use crate::text::FontId;

/// A string the engine draws — on the screen, or in the world.
///
/// The engine could not draw a glyph until this existed; every demo that wanted a label used an
/// `egui` panel, which is why they all looked like debug overlays. `docs/CAPABILITY_GAPS.md` §A2.
///
/// The font comes from [`Renderer::load_font`](crate::Renderer::load_font), and the string is
/// laid out and rasterised every frame it is drawn: there is no cached mesh, so changing
/// [`content`](Self::content) costs nothing beyond the layout, and the *glyphs* are cached in the
/// atlas rather than the string.
///
/// # What it does not do
///
/// One font per `Text`, plus the library's fallback chain — see
/// [`crate::text`] for what that rules out. A `Text` with an unknown [`FontId`] draws nothing
/// rather than falling back to another font: a silent substitution is how a missing asset stops
/// looking like a missing asset.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Text {
    /// The string. `\n` breaks a line.
    pub content: String,
    /// Which loaded face to draw it with.
    #[serde(skip, default = "unresolved_font")]
    pub font: FontId,
    /// Cap height in pixels — the size the glyphs are rasterised at.
    ///
    /// In [`TextSpace::World`] this is still *pixels*: the glyphs are rasterised at this size and
    /// the quad is then scaled by [`TextSpace::World::px_per_unit`], so raising this sharpens a
    /// world label instead of enlarging it.
    pub size_px: f32,
    /// Multiplied into the glyph coverage. `a` scales the whole string's opacity.
    pub color: Vec4,
    /// Which part of the text's box sits at the anchor point.
    pub anchor: TextAnchor,
    /// Screen pixels, or a camera-facing quad in the world.
    pub space: TextSpace,
    /// Wrap lines wider than this many glyph pixels — at spaces, or between characters for a
    /// word that cannot fit on its own. `None` (the default) breaks only at `\n`.
    ///
    /// In glyph pixels in both spaces, like [`size_px`](Self::size_px): a world label 256 px wide
    /// at 64 px per unit wraps at 4 world units.
    pub max_width: Option<f32>,
    /// How lines of different widths line up inside the text's box: on the side they start on (the
    /// default, so a right-to-left paragraph lines up on the right), left, centred or right. The box
    /// itself is placed by [`anchor`](Self::anchor); this moves lines within it, so it matters only
    /// for text with more than one line.
    pub align: TextAlign,
    /// Parts of [`content`](Self::content) with a look of their own, set by [`rich`](Self::rich),
    /// ascending. Empty for a text of one look.
    pub spans: Vec<TextSpan>,
    /// Set in columns, read top to bottom with the first on the right, as [`in_columns`](Self::in_columns)
    /// asks. [`max_width`](Self::max_width) is then how long a column may be.
    pub vertical: bool,
    /// In columns, everything stands, Latin included, instead of Latin lying on its side.
    /// [`upright`](Self::upright) asks.
    pub upright: bool,
    /// [`font`](Self::font)'s name — `"default"`, a path, or the name it was loaded under — which a
    /// scene saves and finds the face by again. Kept in step with `font` by the renderer
    /// (`text_sync`): set the face, and the name follows; read from a file, the face is found by it.
    /// `None` for a face loaded from bytes with no name, which a scene cannot hold.
    pub font_name: Option<String>,
    /// A gradient that fills the glyphs in place of [`color`](Self::color) — CSS's `background:
    /// linear-gradient(180deg, …)` with `background-clip: text`. Screen text only; `color`'s alpha (a UI
    /// node's opacity) still applies.
    #[serde(default)]
    pub gradient: Option<TextGradient>,
    /// Shadows under the glyphs, the first on top — CSS's `text-shadow` (and a `filter: drop-shadow` on a
    /// text, which is the same picture). Screen text only.
    #[serde(default)]
    pub shadows: Vec<TextShadow>,
    /// Extra room after every character, in glyph pixels — CSS's `letter-spacing` (after the last one too,
    /// as a browser leaves it). Negative draws them closer.
    #[serde(default)]
    pub letter_spacing: f32,
    /// The distance from one line's top to the next one's, in glyph pixels — CSS's `line-height`; the
    /// glyphs sit in the middle of it (half the leading above, half below). `None` is the face's own.
    #[serde(default)]
    pub line_height: Option<f32>,
    /// At most this many lines, with an ellipsis ("…") where the text goes on. With one line it is CSS's
    /// `white-space: nowrap; text-overflow: ellipsis`: the line takes as much of its paragraph as fits before
    /// the "…", cut inside a word. With more it is `-webkit-line-clamp`, as Chrome draws it: the last line
    /// shown stays as it wrapped and the "…" goes after it — taking characters off its end only when it would
    /// not fit. Needs [`max_width`](Self::max_width) to cut at; without it the lines past this are dropped.
    #[serde(default)]
    pub max_lines: Option<u32>,
    /// The sizes above are the frame's own pixels, the ones a screen [`Sprite`](super::Sprite) is in,
    /// not logical pixels the display's scale enlarges (`gizmo_core::window::DisplayScale`).
    ///
    /// For a game that lays its whole screen out in frame pixels, pictures and words together: at a
    /// scale of 1.5 its labels otherwise grow out of the boxes drawn for them, and do not match
    /// what [`FontLibrary::layout_text`](crate::text::FontLibrary::layout_text) measured. `false`,
    /// the default, keeps a HUD line readable on a phone. A label on a UI node ignores it: that grows
    /// with its node.
    #[serde(default)]
    pub frame_pixels: bool,
}

/// A [`Text`]'s fill from the top of its box to the bottom: `top` at 0, `bottom` at 1 and, if set, one more
/// stop between. Mixed in the display encoding, as a page mixes a gradient.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct TextGradient {
    /// The colour at the top of the box.
    pub top: Vec4,
    /// A stop between: where (0..1 down the box) and its colour.
    pub middle: Option<(f32, Vec4)>,
    /// The colour at the bottom of the box.
    pub bottom: Vec4,
}

impl TextGradient {
    /// From `top` to `bottom`.
    #[must_use]
    pub fn vertical(top: Vec4, bottom: Vec4) -> Self {
        Self {
            top,
            middle: None,
            bottom,
        }
    }

    /// With a stop `at` (0..1 down the box) in `color`: CSS's `linear-gradient(180deg, top, color 50%, bottom)`
    /// is `vertical(top, bottom).with_stop(0.5, color)`.
    #[must_use]
    pub fn with_stop(mut self, at: f32, color: Vec4) -> Self {
        self.middle = Some((at.clamp(0.0, 1.0), color));
        self
    }
}

/// One shadow of a [`Text`]: its glyphs in `color`, moved by `offset` window pixels (y down) and blurred
/// by `blur`, CSS's blur radius (the Gaussian's standard deviation is half of it). `text-shadow: 0 1px 2px
/// #000` is `TextShadow::new(Vec2::new(0.0, 1.0), 2.0, BLACK)`.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct TextShadow {
    /// How far the shadow is moved, window pixels, y down.
    pub offset: Vec2,
    /// CSS's blur radius, pixels: 0 for a sharp shadow.
    pub blur: f32,
    /// Its colour; the text's own alpha (a node's opacity) multiplies in.
    pub color: Vec4,
}

impl TextShadow {
    /// A shadow moved by `offset`, blurred by `blur` (CSS's radius), in `color`.
    #[must_use]
    pub fn new(offset: Vec2, blur: f32, color: Vec4) -> Self {
        Self {
            offset,
            blur: blur.max(0.0),
            color,
        }
    }
}

/// A box drawn around a part of a text, in the line with it — CSS's styling of an inline element: a key in
/// `<kbd>`, a `@name` in a pill. The part takes room for its box: `margin` outside it and `pad.x` plus
/// `border_width` inside it on each side, so the words around it move aside. The box covers the part's own
/// glyphs from their face's ascent to its descent, grown by `pad.y` and the border, as CSS's inline
/// background covers its content area; a line break inside the part cuts the box with no room at the cut
/// (CSS's `box-decoration-break: slice`). In a line of screen text: a world label and text set in columns
/// draw the part as they would without its box.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct InlineBox {
    /// The box's background.
    pub fill: Vec4,
    /// Its border's colour; invisible at alpha 0.
    pub border: Vec4,
    /// Its border's width, in the text's pixels (CSS's `border-width`).
    pub border_width: f32,
    /// Its corners' radius (CSS's `border-radius`).
    pub radius: f32,
    /// Room between the border and the glyphs: `x` on the left and right, `y` above and below (CSS's
    /// `padding`). Only `x` takes room on the line; `y` only grows the box.
    pub pad: Vec2,
    /// Room outside the box on the left and right (CSS's horizontal `margin`).
    pub margin: f32,
}

impl InlineBox {
    /// A box of `fill` with no border, no rounding, no padding and no margin.
    #[must_use]
    pub fn new(fill: Vec4) -> Self {
        Self {
            fill,
            border: Vec4::ZERO,
            border_width: 0.0,
            radius: 0.0,
            pad: Vec2::ZERO,
            margin: 0.0,
        }
    }

    /// With a border of `width` in `color`.
    #[must_use]
    pub fn border(mut self, width: f32, color: Vec4) -> Self {
        self.border_width = width.max(0.0);
        self.border = color;
        self
    }

    /// With its corners rounded by `radius`.
    #[must_use]
    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius.max(0.0);
        self
    }

    /// With `x` of padding left and right and `y` above and below.
    #[must_use]
    pub fn pad(mut self, x: f32, y: f32) -> Self {
        self.pad = Vec2::new(x.max(0.0), y.max(0.0));
        self
    }

    /// With `margin` of room outside it, left and right.
    #[must_use]
    pub fn margin(mut self, margin: f32) -> Self {
        self.margin = margin.max(0.0);
        self
    }

    /// The room inside the box on each side: the padding and the border.
    #[must_use]
    pub fn inset(&self) -> f32 {
        self.pad.x + self.border_width
    }
}

/// One part of a [`Text::rich`]: `("Can: ", WHITE)`, or for more than a colour
/// `Span::new("5").color(RED).size(32.0).font(bold)`, or `Span::new("Ctrl").boxed(key)` for a key cap.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    text: String,
    color: Vec4,
    font: Option<FontId>,
    size_px: Option<f32>,
    boxed: Option<InlineBox>,
}

impl Span {
    /// White text in the look of the [`Text`] around it.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            color: Vec4::ONE,
            font: None,
            size_px: None,
            boxed: None,
        }
    }

    /// Drawn in a box of its own, in the line ([`InlineBox`]).
    #[must_use]
    pub fn boxed(mut self, b: InlineBox) -> Self {
        self.boxed = Some(b);
        self
    }

    /// Its colour, multiplied by the text's.
    #[must_use]
    pub fn color(mut self, color: Vec4) -> Self {
        self.color = color;
        self
    }

    /// Its face, instead of the text's. A face with a bold or an italic is simply another face.
    #[must_use]
    pub fn font(mut self, font: FontId) -> Self {
        self.font = Some(font);
        self
    }

    /// Its size, instead of the text's.
    #[must_use]
    pub fn size(mut self, size_px: f32) -> Self {
        self.size_px = Some(size_px);
        self
    }
}

impl<S: Into<String>> From<(S, Vec4)> for Span {
    fn from((text, color): (S, Vec4)) -> Self {
        Self::new(text).color(color)
    }
}

/// A part of a [`Text`] with a look of its own, from byte `start` to the next one.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct TextSpan {
    /// Byte offset it starts at.
    pub start: u32,
    /// Multiplied by [`Text::color`], so that still fades the whole string.
    pub color: Vec4,
    /// Its face, if not the text's.
    #[serde(skip)]
    pub font: Option<FontId>,
    /// Its size, if not the text's.
    pub size_px: Option<f32>,
    /// [`font`](Self::font)'s name, as [`Text::font_name`] is the text's.
    pub font_name: Option<String>,
    /// A box around it in the line, if it has one ([`InlineBox`]).
    #[serde(default)]
    pub boxed: Option<InlineBox>,
}

impl TextSpan {
    /// A part starting at byte `start` in the text's own look: white (so the text's colour), its
    /// face and its size.
    #[must_use]
    pub fn new(start: u32) -> Self {
        Self {
            start,
            color: Vec4::ONE,
            font: None,
            size_px: None,
            font_name: None,
            boxed: None,
        }
    }
}

impl Text {
    /// White text at `size_px`, anchored at its top-left, in screen space at `position`.
    #[must_use]
    pub fn screen(content: impl Into<String>, font: FontId, size_px: f32, position: Vec2) -> Self {
        Self {
            content: content.into(),
            font,
            size_px,
            color: Vec4::ONE,
            anchor: TextAnchor::TopLeft,
            space: TextSpace::Screen { position },
            max_width: None,
            align: TextAlign::Start,
            spans: Vec::new(),
            vertical: false,
            upright: false,
            font_name: None,
            gradient: None,
            shadows: Vec::new(),
            letter_spacing: 0.0,
            line_height: None,
            max_lines: None,
            frame_pixels: false,
        }
    }

    /// White text at `size_px`, centred on the entity's `GlobalTransform`, facing the camera.
    ///
    /// `px_per_unit` is how many glyph pixels fit in one world unit: 64 makes a 32 px string half
    /// a unit tall. Centred rather than top-left because a world label is a marker on a thing,
    /// and a marker whose corner is on the thing reads as misplaced.
    #[must_use]
    pub fn world(content: impl Into<String>, font: FontId, size_px: f32, px_per_unit: f32) -> Self {
        Self {
            content: content.into(),
            font,
            size_px,
            color: Vec4::ONE,
            anchor: TextAnchor::Center,
            space: TextSpace::World { px_per_unit },
            max_width: None,
            align: TextAlign::Start,
            spans: Vec::new(),
            vertical: false,
            upright: false,
            font_name: None,
            gradient: None,
            shadows: Vec::new(),
            letter_spacing: 0.0,
            line_height: None,
            max_lines: None,
            frame_pixels: false,
        }
    }

    /// White text at `size_px`, pinned to a point of the **window** that follows its size.
    ///
    /// `anchor` names both ends: the window's point (its centre, its top-right corner, …) and the
    /// part of the text's box that sits on it, so `TopRight` hangs the box from the top-right
    /// corner and `Center` centres it. `offset` is window pixels from there, y down — a HUD in
    /// the top-right corner 16 px in is `pinned(.., TextAnchor::TopRight, Vec2::new(-16.0, 16.0))`.
    /// See [`TextSpace::Pinned`] for why this is not a [`screen`](Self::screen) position.
    #[must_use]
    pub fn pinned(
        content: impl Into<String>,
        font: FontId,
        size_px: f32,
        anchor: TextAnchor,
        offset: Vec2,
    ) -> Self {
        Self {
            content: content.into(),
            font,
            size_px,
            color: Vec4::ONE,
            anchor,
            space: TextSpace::Pinned {
                at: anchor.factors(),
                offset,
            },
            max_width: None,
            align: TextAlign::Start,
            spans: Vec::new(),
            vertical: false,
            upright: false,
            font_name: None,
            gradient: None,
            shadows: Vec::new(),
            letter_spacing: 0.0,
            line_height: None,
            max_lines: None,
            frame_pixels: false,
        }
    }

    /// White text at `size_px`, pinned to **any** point of the window: `at` is a fraction of its
    /// size (`(0.5, 0.3)` is centred, 30 % down), `offset` window pixels from there, y down.
    ///
    /// The part of the text's box that sits on the point is [`anchor`](Self::anchor), top-left
    /// by default — a title centred at 30 % is
    /// `pinned_at(.., Vec2::new(0.5, 0.3), Vec2::ZERO).with_anchor(TextAnchor::Center)`.
    /// [`pinned`](Self::pinned) is this with `at` taken from the anchor.
    #[must_use]
    pub fn pinned_at(
        content: impl Into<String>,
        font: FontId,
        size_px: f32,
        at: Vec2,
        offset: Vec2,
    ) -> Self {
        Self {
            content: content.into(),
            font,
            size_px,
            color: Vec4::ONE,
            anchor: TextAnchor::TopLeft,
            space: TextSpace::Pinned { at, offset },
            max_width: None,
            align: TextAlign::Start,
            spans: Vec::new(),
            vertical: false,
            upright: false,
            font_name: None,
            gradient: None,
            shadows: Vec::new(),
            letter_spacing: 0.0,
            line_height: None,
            max_lines: None,
            frame_pixels: false,
        }
    }

    /// Makes [`content`](Self::content) out of `parts`, each drawn in its own colour.
    ///
    /// ```ignore
    /// Text::screen("", font, 24.0, at).rich([("Can: ", WHITE), ("5", RED)])
    /// ```
    #[must_use]
    pub fn rich<P: Into<Span>>(mut self, parts: impl IntoIterator<Item = P>) -> Self {
        self.content.clear();
        self.spans.clear();
        for part in parts {
            let part = part.into();
            self.spans.push(TextSpan {
                start: self.content.len() as u32,
                color: part.color,
                font: part.font,
                size_px: part.size_px,
                font_name: None,
                boxed: part.boxed,
            });
            self.content.push_str(&part.text);
        }
        self
    }

    /// The stretches in another face or size, for [`FontLibrary::layout_styled`](crate::text::FontLibrary::layout_styled).
    /// Empty, and no allocation, for a text in one.
    #[must_use]
    pub fn style_runs(&self) -> Vec<crate::text::StyleRun> {
        if self
            .spans
            .iter()
            .all(|s| s.font.is_none() && s.size_px.is_none() && s.boxed.is_none())
        {
            return Vec::new();
        }
        self.spans
            .iter()
            .map(|s| {
                let run = crate::text::StyleRun::new(
                    s.start,
                    s.font.unwrap_or(self.font),
                    s.size_px.unwrap_or(self.size_px),
                );
                match s.boxed {
                    Some(b) => run.boxed(b.margin, b.inset()),
                    None => run,
                }
            })
            .collect()
    }

    /// The colour of the character at byte offset `at`, [`color`](Self::color) included.
    #[must_use]
    pub fn color_at(&self, at: u32) -> Vec4 {
        let span = self.spans.partition_point(|s| s.start <= at);
        match span.checked_sub(1) {
            Some(i) => self.spans[i].color * self.color,
            None => self.color,
        }
    }

    /// Sets the text in columns: see [`vertical`](Self#structfield.vertical).
    #[must_use]
    pub fn in_columns(mut self) -> Self {
        self.vertical = true;
        self
    }

    /// In columns, stands everything, one character below the other. By default Latin lies on its side
    /// and Han, kana and Hangul stand, as CSS's `text-orientation: mixed` has them.
    #[must_use]
    pub fn upright(mut self) -> Self {
        self.upright = true;
        self
    }

    /// Replaces the colour.
    #[must_use]
    pub fn with_color(mut self, color: Vec4) -> Self {
        self.color = color;
        self
    }

    /// Replaces the anchor.
    #[must_use]
    pub fn with_anchor(mut self, anchor: TextAnchor) -> Self {
        self.anchor = anchor;
        self
    }

    /// Takes the text's sizes as the frame's own pixels — see [`frame_pixels`](Self::frame_pixels).
    #[must_use]
    pub fn in_frame_pixels(mut self) -> Self {
        self.frame_pixels = true;
        self
    }

    /// Replaces the line alignment — see [`align`](Self::align).
    #[must_use]
    pub fn with_align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }

    /// Wraps lines at `max_width` glyph pixels — see [`max_width`](Self::max_width).
    #[must_use]
    pub fn with_max_width(mut self, max_width: f32) -> Self {
        self.max_width = Some(max_width);
        self
    }

    /// Fills the glyphs with `gradient` — see [`gradient`](Self::gradient).
    #[must_use]
    pub fn with_gradient(mut self, gradient: TextGradient) -> Self {
        self.gradient = Some(gradient);
        self
    }

    /// Sets the room after every character — see [`letter_spacing`](Self::letter_spacing).
    #[must_use]
    pub fn with_letter_spacing(mut self, px: f32) -> Self {
        self.letter_spacing = px;
        self
    }

    /// Sets the line's height — see [`line_height`](Self::line_height).
    #[must_use]
    pub fn with_line_height(mut self, px: f32) -> Self {
        self.line_height = Some(px);
        self
    }

    /// Adds a shadow under the ones already there — see [`shadows`](Self::shadows).
    #[must_use]
    pub fn with_shadow(mut self, shadow: TextShadow) -> Self {
        self.shadows.push(shadow);
        self
    }
}

/// How the lines of a multi-line [`Text`] line up with each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum TextAlign {
    /// On the side each line starts on: right for a right-to-left line, left for the rest.
    #[default]
    Start,
    /// Flush left — every line starts at the box's left edge.
    Left,
    /// Each line centred in the box.
    Center,
    /// Flush right.
    Right,
}

impl TextAlign {
    /// How far across the slack each line moves: 0 left, 0.5 centre, 1 right, and 0 for
    /// [`Start`](Self::Start), which depends on the line and goes through
    /// [`TextLayout::align_start`](crate::text::TextLayout::align_start) — the argument
    /// [`TextLayout::align`](crate::text::TextLayout::align) takes.
    #[must_use]
    pub fn factor(self) -> f32 {
        match self {
            Self::Start | Self::Left => 0.0,
            Self::Center => 0.5,
            Self::Right => 1.0,
        }
    }
}

/// Where a [`Text`] is drawn.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum TextSpace {
    /// Window pixels, origin at the **top-left** — the same coordinates the mouse arrives in and
    /// the same ones `gizmo-ui`'s `Node` reports, so a UI rect can be handed straight over.
    Screen {
        /// The anchor point, in window pixels.
        position: Vec2,
    },
    /// Window pixels measured from a point that moves with the window: `at`, a fraction of the
    /// window's size (`(0, 0)` top-left, `(1, 1)` bottom-right), plus `offset`.
    ///
    /// [`Screen`](Self::Screen) is absolute, so a title centred at `(640, 240)` for a 1280-wide
    /// window is off-screen in a 472-wide one — which is where `kristal_avcisi`'s menu went the
    /// first time it ran under a tiling window manager. Before this existed every HUD that wanted
    /// a centre or a right-hand corner re-wrote its own `position` from `WindowInfo` each frame
    /// (`demo/src/bin/text.rs`, `kule_yikici`).
    Pinned {
        /// The point, as a fraction of the window's width and height, y down.
        at: Vec2,
        /// Window pixels from that point, y down.
        offset: Vec2,
    },
    /// At the entity's `GlobalTransform`, as a quad turned to face the camera.
    World {
        /// Glyph pixels per world unit. Larger means smaller text.
        px_per_unit: f32,
    },
}

impl TextSpace {
    /// Whether this space needs the entity's world position.
    ///
    /// It exists so the draw loops do not have to `match` on this enum. `TextSpace` is
    /// `#[non_exhaustive]`, so a downstream crate is *obliged* to write a wildcard — and a
    /// wildcard is where a variant nobody remembered gets silently treated as something else.
    /// `crate::routing`'s module docs record the two capabilities that died in exactly that arm.
    /// Inside this crate the match is exhaustive, so a third space is a compile error **here**,
    /// once, instead of a silent misplacement out there.
    #[must_use]
    pub fn needs_world_position(self) -> bool {
        match self {
            Self::Screen { .. } | Self::Pinned { .. } => false,
            Self::World { .. } => true,
        }
    }

    /// Where on a `viewport`-sized window the text's anchor point lands, in window pixels — or
    /// `None` for a text that lives in the world.
    ///
    /// The one place a [`Pinned`](Self::Pinned) fraction becomes a pixel, so the renderer and any
    /// host that wants to know where a label went agree.
    #[must_use]
    pub fn screen_point(self, viewport: Vec2) -> Option<Vec2> {
        match self {
            Self::Screen { position } => Some(position),
            Self::Pinned { at, offset } => Some(viewport * at + offset),
            Self::World { .. } => None,
        }
    }

    /// This space with a [`Pinned`](Self::Pinned) margin at `k` times its size; anything else is
    /// unchanged. A margin is a length the author wrote, while a [`Screen`](Self::Screen) position
    /// is a place in the frame — often computed from it, as a world point's pixel is — and stays.
    #[must_use]
    pub fn with_scaled_margin(self, k: f32) -> Self {
        match self {
            Self::Pinned { at, offset } => Self::Pinned {
                at,
                offset: offset * k,
            },
            other => other,
        }
    }

    /// The authored window-pixel anchor, or `None` for a text that lives in the world — or is
    /// [`Pinned`](Self::Pinned), whose pixel depends on the window
    /// ([`screen_point`](Self::screen_point) answers that).
    ///
    /// Here for the same reason as [`needs_world_position`](Self::needs_world_position): reading
    /// the position out of the enum is a `match`, and a `match` downstream is a wildcard. A host
    /// that overrides the position — the UI bridge does, from a `Node` — needs the authored value
    /// as its fallback, and this is how it gets one without opening the enum.
    #[must_use]
    pub fn screen_position(self) -> Option<Vec2> {
        match self {
            Self::Screen { position } => Some(position),
            Self::Pinned { .. } | Self::World { .. } => None,
        }
    }
}

/// Which corner or edge of a text's box sits on its anchor point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum TextAnchor {
    /// The default: the anchor is the top-left of the box, which is how screen coordinates read.
    #[default]
    TopLeft,
    /// Top edge, centred horizontally.
    TopCenter,
    /// Top-right corner.
    TopRight,
    /// Left edge, centred vertically.
    CenterLeft,
    /// The middle of the box.
    Center,
    /// Right edge, centred vertically.
    CenterRight,
    /// Bottom-left corner.
    BottomLeft,
    /// Bottom edge, centred horizontally.
    BottomCenter,
    /// Bottom-right corner.
    BottomRight,
}

impl TextAnchor {
    /// How much of the box's width and height to subtract from the anchor point, as fractions.
    ///
    /// `(0, 0)` is top-left and `(1, 1)` is bottom-right, in a y-grows-down space — so a caller
    /// computes `top_left = anchor - factors * size` and the nine variants collapse to one line.
    #[must_use]
    pub fn factors(self) -> Vec2 {
        let (x, y) = match self {
            Self::TopLeft => (0.0, 0.0),
            Self::TopCenter => (0.5, 0.0),
            Self::TopRight => (1.0, 0.0),
            Self::CenterLeft => (0.0, 0.5),
            Self::Center => (0.5, 0.5),
            Self::CenterRight => (1.0, 0.5),
            Self::BottomLeft => (0.0, 1.0),
            Self::BottomCenter => (0.5, 1.0),
            Self::BottomRight => (1.0, 1.0),
        };
        Vec2::new(x, y)
    }
}

/// What a `Text` read from a scene holds until its face is found by name (`text_sync`).
fn unresolved_font() -> FontId {
    FontId::UNRESOLVED
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The nine anchors are nine distinct placements, and the two corners are opposite.
    ///
    /// Written because `factors` is a table, and a table is where a copy-paste puts `TopRight`'s
    /// row under `TopCenter` — which no compiler catches and which reads as "the anchor is
    /// slightly off" rather than as a bug.
    #[test]
    fn every_anchor_is_a_different_place_and_the_corners_are_opposite() {
        let all = [
            TextAnchor::TopLeft,
            TextAnchor::TopCenter,
            TextAnchor::TopRight,
            TextAnchor::CenterLeft,
            TextAnchor::Center,
            TextAnchor::CenterRight,
            TextAnchor::BottomLeft,
            TextAnchor::BottomCenter,
            TextAnchor::BottomRight,
        ];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(
                    a.factors(),
                    b.factors(),
                    "{a:?} and {b:?} anchor to the same point"
                );
            }
        }
        assert_eq!(TextAnchor::TopLeft.factors(), Vec2::ZERO);
        assert_eq!(TextAnchor::BottomRight.factors(), Vec2::ONE);
        assert_eq!(TextAnchor::Center.factors(), Vec2::splat(0.5));
        assert_eq!(TextAnchor::default(), TextAnchor::TopLeft);
    }
}
