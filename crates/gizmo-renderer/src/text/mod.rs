//! Fonts, glyph rasterisation and text layout — the CPU half of drawing a string.
//!
//! # What this is
//!
//! Until this module the engine could not draw a glyph. Every demo that wanted a label used an
//! `egui` panel, which is a debug/editor UI layer rather than a game text system, and that is why
//! every one of them looked like a debug overlay. `docs/CAPABILITY_GAPS.md` §A2 is this gap and
//! §E names it the first to close.
//!
//! Three things live here and nothing else does:
//!
//! - [`FontLibrary`](crate::text::FontLibrary) owns the loaded faces and answers metric questions about them.
//! - [`GlyphAtlas`](crate::text::GlyphAtlas) rasterises glyphs on demand into one GPU texture and remembers where it put
//!   them.
//! - `layout` turns a string into placed glyphs, in text-local pixels.
//!
//! The GPU half — pipelines, the instance buffer, the pass — is [`crate::text::render`]. The split
//! is deliberate: everything in this file is testable with no adapter, and most of what can go
//! wrong with text (a baseline off by the ascent, an atlas that reuses a shelf, a UV rect flipped)
//! is in this half.
//!
//! # The dependency, and why it is sealed
//!
//! Rasterisation is `ab_glyph`: it turns an outline into coverage and answers metric questions.
//! Shaping and bidi are `harfrust` and `unicode-bidi`, in `shape`, which decide which glyphs go where.
//! Together they are sealable — none of their types appears on any `pub` signature
//! here. The surface is [`FontId`](crate::text::FontId), [`LineMetrics`](crate::text::LineMetrics), [`PositionedGlyph`](crate::text::PositionedGlyph) and [`GlyphEntry`](crate::text::GlyphEntry), all
//! ours. `gizmo-renderer` is a Stage B crate (`docs/ENGINE.md` §4), so a foreign type on its
//! surface would be *allowed*; it is sealed anyway because sealing it costs one newtype.
//!
//! # What it does not do
//!
//! No language setting: a face's `locl` lookups see its defaults, and Latin text
//! gets no ligatures (see `shape`). Font fallback is a single chain for the whole library
//! ([`FontLibrary::add_fallback`](crate::text::FontLibrary::add_fallback)): a character the text's own
//! face has no glyph for is drawn from the first fallback face that has one. Base direction is found
//! per paragraph; a bidi control that opens on one wrapped line does not carry to the next. Lines
//! break on `\n` and, given a width ([`FontLibrary::layout_wrapped`](crate::text::FontLibrary::layout_wrapped)),
//! wherever Unicode lets them.

use std::collections::HashMap;

use ab_glyph::{Font as _, ScaleFont as _};

#[cfg(feature = "bundled-font")]
pub mod bundled;
/// The GPU half: pipelines, the instance buffer and the draw.
pub mod render;
mod shape;
#[doc(hidden)]
pub mod synthetic;

pub use render::{text_caret_at, text_range_rects, GradientAxis, TextRenderer};

/// A face loaded into a [`FontLibrary`].
///
/// Opaque on purpose — it is an index, and the library owning the face is what keeps it valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontId(pub(crate) u32);

impl FontId {
    /// A face a scene names and this run has not found yet: what a `Text` read from a scene file
    /// holds until the renderer resolves its [`font_name`](crate::components::Text::font_name). It
    /// draws nothing, as an id from another library draws nothing.
    pub const UNRESOLVED: FontId = FontId(u32::MAX);

    /// The raw index, for a caller that needs to key its own map by font.
    #[must_use]
    pub fn index(self) -> u32 {
        self.0
    }
}

/// Why a font could not be loaded.
#[derive(Debug)]
#[non_exhaustive]
pub enum FontError {
    /// The bytes are not a font this engine can read.
    ///
    /// Deliberately carries no parser type: the underlying error is one line of prose with no
    /// structure worth matching on, and putting it here would make a rasteriser's next major a
    /// breaking change for anyone who wrote `match`.
    Invalid,
    /// The file could not be read.
    Io(std::io::Error),
    /// [`Renderer::load_system_font`](crate::Renderer::load_system_font) found no readable font
    /// in `GIZMO_FONT` or the platform's usual places (always, on the web).
    NotFound,
}

impl std::fmt::Display for FontError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid => write!(f, "not a readable font"),
            Self::Io(e) => write!(f, "could not read the font file: {e}"),
            Self::NotFound => write!(
                f,
                "no system font found (set GIZMO_FONT to a .ttf/.otf file)"
            ),
        }
    }
}

impl std::error::Error for FontError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Invalid | Self::NotFound => None,
            Self::Io(e) => Some(e),
        }
    }
}

/// A font's vertical metrics at one pixel size, in pixels.
///
/// [`ascent`](Self::ascent) is positive **above** the baseline and [`descent`](Self::descent) is
/// negative below it, which is the convention the font file itself uses — flipping one of them to
/// "both positive" reads nicer and then costs a sign error at every call site.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct LineMetrics {
    /// Distance from the baseline to the top of the tallest glyph. Positive.
    pub ascent: f32,
    /// Distance from the baseline to the bottom of the lowest glyph. Negative.
    pub descent: f32,
    /// The font's recommended extra space between lines.
    pub line_gap: f32,
}

impl LineMetrics {
    /// Baseline-to-baseline distance: `ascent - descent + line_gap`.
    #[must_use]
    pub fn line_height(self) -> f32 {
        self.ascent - self.descent + self.line_gap
    }
}

/// One glyph placed by `layout`, in text-local pixels.
///
/// The origin is the **first line's baseline at the left edge**, x growing right and y growing
/// *down* — the direction screen pixels run, so a screen-space caller adds nothing and a
/// world-space one flips y exactly once.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct PositionedGlyph {
    /// The face the glyph comes from: the text's own, or a fallback that covers the character
    /// (see [`FontLibrary::add_fallback`]).
    pub font: FontId,
    /// The face's own glyph index, which is what the atlas is keyed by. Not a `char`: one
    /// character can map to several glyphs and several characters to one.
    pub glyph: u16,
    /// Pen position of this glyph's origin.
    pub x: f32,
    /// Baseline of the line this glyph is on.
    pub y: f32,
    /// Which line (0-based) the glyph is on — what [`TextLayout::align`] shifts it by.
    pub line: u32,
    /// The size to rasterise it at. The text's own size for its own face. A fallback face gets
    /// whatever gives it the same em as the text's face: a size here means a face's height from
    /// ascent to descent, and in Noto Sans Arabic that height takes 2.1 em against Noto Sans's 1.4.
    pub px: f32,
    /// Byte offset into the text of the characters this glyph draws: what a coloured span of
    /// [`Text`](crate::components::Text) is matched against.
    pub cluster: u32,
    /// Lying on its side, a quarter turn clockwise, as Latin does in a column: `x` is then its baseline
    /// and `y` its pen, running down.
    pub sideways: bool,
}

/// What `layout` produced: the glyphs, and the box they occupy.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct TextLayout {
    /// The placed glyphs, each line left to right on screen, which for right-to-left text is not
    /// the order it is read in. Glyphs with no outline (a space) are **not** here:
    /// they advance the pen and rasterise to nothing, so carrying them would mean every consumer
    /// filtering them out again.
    pub glyphs: Vec<PositionedGlyph>,
    /// Width of the widest line.
    pub width: f32,
    /// The lines' heights added up, each as tall as the tallest thing on it.
    pub height: f32,
    /// How many lines there are — from `\n` and from wrapping. Always at least 1, including for
    /// the empty string.
    pub lines: u32,
    /// Each line's own width, in order: `line_widths.len() == lines`. `width` is the largest.
    pub line_widths: Vec<f32>,
    /// Whether each line runs right to left, in order: `line_rtl.len() == lines`.
    pub line_rtl: Vec<bool>,
    /// The boxes of the runs drawn in one ([`StyleRun::boxed`]), a piece per line they are on.
    pub boxes: Vec<LaidBox>,
}

impl TextLayout {
    /// Moves each line across the box: `0.0` keeps lines flush left (as laid out), `0.5` centres
    /// each one in the widest line's width, `1.0` makes them flush right. A one-line text does
    /// not move — its line *is* the box.
    pub fn align(&mut self, factor: f32) {
        if factor == 0.0 || !factor.is_finite() {
            return;
        }
        for g in &mut self.glyphs {
            let line_width = self
                .line_widths
                .get(g.line as usize)
                .copied()
                .unwrap_or(self.width);
            g.x += (self.width - line_width) * factor;
        }
        for b in &mut self.boxes {
            let d = (self.width
                - self
                    .line_widths
                    .get(b.line as usize)
                    .copied()
                    .unwrap_or(self.width))
                * factor;
            b.x0 += d;
            b.x1 += d;
        }
    }

    /// Moves each line to the side its text starts on: right-to-left lines flush right, the rest
    /// flush left.
    pub fn align_start(&mut self) {
        for g in &mut self.glyphs {
            if self.line_rtl.get(g.line as usize).copied().unwrap_or(false) {
                let line_width = self
                    .line_widths
                    .get(g.line as usize)
                    .copied()
                    .unwrap_or(self.width);
                g.x += self.width - line_width;
            }
        }
        for b in &mut self.boxes {
            if self.line_rtl.get(b.line as usize).copied().unwrap_or(false) {
                let d = self.width
                    - self
                        .line_widths
                        .get(b.line as usize)
                        .copied()
                        .unwrap_or(self.width);
                b.x0 += d;
                b.x1 += d;
            }
        }
    }
}

/// The loaded faces.
///
/// Faces are never unloaded: a [`FontId`] handed out stays valid for the library's lifetime. That
/// is a deliberate first cut and it is the same choice [`GlyphAtlas`] makes about glyphs — the
/// eviction policy is the interesting part of both, and a wrong one is worse than none.
///
/// A clone is cheap — the faces are shared, the layouts it keeps are its own — which is how the
/// faces a renderer loaded reach a layout that measures text away from it (`gizmo`'s UI text
/// measurement).
#[derive(Default)]
pub struct FontLibrary {
    fonts: Vec<std::sync::Arc<ab_glyph::FontVec>>,
    /// Each face's name, by its index: the path it was read from, the name it was loaded under
    /// ([`load_named`](Self::load_named)), or `None` for bytes given without one. What a scene saves
    /// a `Text`'s face as.
    names: Vec<Option<String>>,
    /// Other names a face is found by — the path a face renamed `"default"` was read from.
    aliases: HashMap<String, FontId>,
    /// Tried in order for a character the text's own face does not cover.
    fallbacks: Vec<FontId>,
    shaping: shape::Shaping,
    /// Layouts already worked out. Text is laid out again every frame it is drawn, and shaping a
    /// wrapped paragraph takes about a millisecond even in release.
    recent: std::sync::Mutex<HashMap<LayoutKey, HashMap<String, TextLayout>>>,
}

/// Face, size, wrap width and the runs of another style, as bits: what a layout depends on, next to its
/// text.
type LayoutKey = (
    u32,
    u32,
    Option<u32>,
    Vec<(u32, u32, u32, u32, u32)>,
    u8,
    u32,
    Option<u32>,
    Option<u32>,
);

/// A stretch of a text in another face or size, from byte `start` of it to the next run. Whatever comes
/// before the first run is in the text's own.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct StyleRun {
    /// Byte offset the run starts at.
    pub start: u32,
    /// The run's face.
    pub font: FontId,
    /// The run's size, in the same pixels as the text's.
    pub px: f32,
    /// Drawn in a box in the line ([`InlineBox`](crate::components::InlineBox)): room outside the box and
    /// inside it on each side, `(margin, inset)`. `None` for a run with no box.
    pub boxed: Option<(f32, f32)>,
}

impl StyleRun {
    /// A run of `font` at `px` from byte `start`.
    #[must_use]
    pub fn new(start: u32, font: FontId, px: f32) -> Self {
        Self {
            start,
            font,
            px,
            boxed: None,
        }
    }

    /// In a box in the line: `margin` outside it and `inset` (padding and border) inside it, on each side.
    #[must_use]
    pub fn boxed(mut self, margin: f32, inset: f32) -> Self {
        self.boxed = Some((margin.max(0.0), inset.max(0.0)));
        self
    }

    /// What a laid-out text depends on of this run, as bits.
    pub(crate) fn key(&self) -> (u32, u32, u32, u32, u32) {
        let (m, i) = self.boxed.unwrap_or((-1.0, -1.0));
        (
            self.start,
            self.font.0,
            self.px.to_bits(),
            m.to_bits(),
            i.to_bits(),
        )
    }
}

/// Where a boxed run ([`StyleRun::boxed`]) sits on one line, in text-local pixels as the glyphs are: from
/// `x0` to `x1` across (the border's outer edges, the margins outside), from `top` to `bottom` down (the
/// face's ascent and descent at the baseline; the box's own vertical padding is the drawer's to add).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct LaidBox {
    /// The byte its run starts at: which span it is.
    pub start: u32,
    /// The line it is on.
    pub line: u32,
    /// The box's left edge.
    pub x0: f32,
    /// The box's right edge.
    pub x1: f32,
    /// The run's face's ascent above the line's baseline.
    pub top: f32,
    /// The run's face's descent below it.
    pub bottom: f32,
}

/// Which faces and size each byte of a text is in: style 0 is the text's own.
struct Styles<'a> {
    faces: Vec<Faces<'a>>,
    px: Vec<f32>,
    /// Each style's box in the line, `(margin, inset)` ([`StyleRun::boxed`]).
    boxed: Vec<Option<(f32, f32)>>,
    /// Where each style starts, ascending; the first is 0.
    starts: Vec<usize>,
    /// Lines are columns, read top to bottom, the first on the right.
    vertical: bool,
    /// And everything in them stands, Latin included.
    upright: bool,
    /// Room after every character (`Text::letter_spacing`) and the line's height if set (`Text::line_height`).
    spacing: f32,
    line_height: Option<f32>,
    /// At most this many lines, the last ending in an ellipsis (`Text::max_lines`).
    max_lines: Option<u32>,
}

impl<'a> Styles<'a> {
    fn single(faces: Faces<'a>, px: f32) -> Self {
        Self {
            faces: vec![faces],
            px: vec![px],
            boxed: vec![None],
            starts: vec![0],
            vertical: false,
            upright: false,
            spacing: 0.0,
            line_height: None,
            max_lines: None,
        }
    }

    /// Adds `runs`, kept to byte offsets that are in `text`, on a character and in order. One that names
    /// a face never loaded falls back on the text's own, as an unknown face draws nothing.
    fn with_runs(mut self, library: &'a FontLibrary, text: &str, runs: &[StyleRun]) -> Self {
        for run in runs {
            let start = run.start as usize;
            if start > text.len()
                || !text.is_char_boundary(start)
                || start < *self.starts.last().unwrap_or(&0)
            {
                continue;
            }
            let font = if library.face(run.font).is_some() {
                run.font
            } else {
                self.faces[0].primary.0
            };
            let Some(faces) = Faces::new(library, font) else {
                continue;
            };
            if start == *self.starts.last().unwrap_or(&0) {
                let last = self.faces.len() - 1;
                self.faces[last] = faces;
                self.px[last] = run.px;
                self.boxed[last] = run.boxed;
            } else {
                self.faces.push(faces);
                self.px.push(run.px);
                self.boxed.push(run.boxed);
                self.starts.push(start);
            }
        }
        self
    }

    /// Where style `style` runs in the text, `start..end`.
    fn span_of(&self, style: usize, text_len: usize) -> std::ops::Range<usize> {
        self.starts[style]..self.starts.get(style + 1).copied().unwrap_or(text_len)
    }

    /// The style of byte `at`.
    fn at(&self, at: usize) -> usize {
        self.starts.partition_point(|&s| s <= at).saturating_sub(1)
    }

    /// Cuts `range`, in a line starting at `line_start`, wherever the style changes.
    fn pieces(
        &self,
        line_start: usize,
        range: std::ops::Range<usize>,
    ) -> Vec<(usize, std::ops::Range<usize>)> {
        let mut out = Vec::new();
        let mut at = range.start;
        while at < range.end {
            let style = self.at(line_start + at);
            let end = self
                .starts
                .get(style + 1)
                .map_or(range.end, |&next| (next - line_start).min(range.end));
            out.push((style, at..end));
            at = end;
        }
        out
    }

    /// The tallest of what the bytes `range` of the text are set in.
    fn metrics(&self, range: std::ops::Range<usize>) -> LineMetrics {
        let last = self.at(range.end.saturating_sub(1).max(range.start));
        let mut metrics: Option<LineMetrics> = None;
        for style in self.at(range.start)..=last {
            let scaled = self.faces[style].primary.1.as_scaled(self.px[style]);
            let here = LineMetrics {
                ascent: scaled.ascent(),
                descent: scaled.descent(),
                line_gap: scaled.line_gap(),
            };
            metrics = Some(match metrics {
                None => here,
                Some(m) => LineMetrics {
                    ascent: m.ascent.max(here.ascent),
                    descent: m.descent.min(here.descent),
                    line_gap: m.line_gap.max(here.line_gap),
                },
            });
        }
        metrics.unwrap_or(LineMetrics {
            ascent: 0.0,
            descent: 0.0,
            line_gap: 0.0,
        })
    }
}

/// Layouts kept per [`LayoutKey`]. A counter or a timer makes a new string every frame, so the map
/// is emptied at this size rather than left to grow.
const RECENT_LAYOUTS: usize = 256;

impl std::fmt::Debug for FontLibrary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontLibrary")
            .field("fonts", &self.fonts.len())
            .finish()
    }
}

impl Clone for FontLibrary {
    fn clone(&self) -> Self {
        Self {
            fonts: self.fonts.clone(),
            names: self.names.clone(),
            aliases: self.aliases.clone(),
            fallbacks: self.fallbacks.clone(),
            shaping: self.shaping.clone(),
            recent: std::sync::Mutex::default(),
        }
    }
}

impl FontLibrary {
    /// An empty library.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// How many faces are loaded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.fonts.len()
    }

    /// Whether no face is loaded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.fonts.is_empty()
    }

    /// Loads a face from `ttf`/`otf` bytes.
    ///
    /// # Errors
    ///
    /// [`FontError::Invalid`] if the bytes are not a font the rasteriser can parse.
    pub fn load(&mut self, bytes: Vec<u8>) -> Result<FontId, FontError> {
        let font = ab_glyph::FontVec::try_from_vec(bytes).map_err(|_| FontError::Invalid)?;
        if !self.shaping.add_face(font.as_slice()) {
            return Err(FontError::Invalid);
        }
        self.fonts.push(std::sync::Arc::new(font));
        self.names.push(None);
        // `len` is bounded by how many fonts a process loads; the cast is unreachable in practice
        // and saturating is the honest answer rather than a panic in a renderer.
        Ok(FontId(
            u32::try_from(self.fonts.len() - 1).unwrap_or(u32::MAX - 1),
        ))
    }

    /// Loads a face from bytes under `name` — a path, real or not, as a texture embedded in a game is
    /// named — so a scene can save a `Text` in it and find it again. A name already loaded is that
    /// face again, not a second copy.
    ///
    /// # Errors
    ///
    /// As [`load`](Self::load).
    pub fn load_named(&mut self, name: &str, bytes: Vec<u8>) -> Result<FontId, FontError> {
        if let Some(id) = self.by_name(name) {
            return Ok(id);
        }
        let id = self.load(bytes)?;
        self.names[id.0 as usize] = Some(name.to_string());
        Ok(id)
    }

    /// The face loaded under `name`, if one is.
    #[must_use]
    pub fn by_name(&self, name: &str) -> Option<FontId> {
        self.names
            .iter()
            .position(|n| n.as_deref() == Some(name))
            .map(|i| FontId(i as u32))
            .or_else(|| self.aliases.get(name).copied())
    }

    /// Gives a loaded face the name a scene saves it by, keeping the one it had as another way to
    /// find it. What makes `Renderer::default_font` portable: saved as `"default"`, not as the path
    /// of whichever system face this machine had.
    pub fn rename(&mut self, font: FontId, name: &str) {
        let Some(slot) = self.names.get_mut(font.0 as usize) else {
            return;
        };
        if let Some(old) = slot.replace(name.to_string()) {
            if old != name {
                self.aliases.insert(old, font);
            }
        }
    }

    /// The name a face was loaded under, `None` for one loaded from bytes alone or from another
    /// library.
    #[must_use]
    pub fn name_of(&self, font: FontId) -> Option<&str> {
        self.names.get(font.0 as usize)?.as_deref()
    }

    /// Loads a face from a file.
    ///
    /// # Errors
    ///
    /// [`FontError::Io`] if the file cannot be read, [`FontError::Invalid`] if it is not a font.
    pub fn load_file(&mut self, path: impl AsRef<std::path::Path>) -> Result<FontId, FontError> {
        let name = path.as_ref().to_string_lossy().into_owned();
        if let Some(id) = self.by_name(&name) {
            return Ok(id);
        }
        // (through `gizmo_core::vfs`: the file system, or the browser's mounted asset pack)
        let bytes = gizmo_core::vfs::read(path).map_err(FontError::Io)?.to_vec();
        self.load_named(&name, bytes)
    }

    /// The face behind an id, or `None` if the id came from another library.
    fn face(&self, font: FontId) -> Option<&ab_glyph::FontVec> {
        self.fonts.get(font.0 as usize).map(|f| &**f)
    }

    /// Adds `font` to the end of the fallback chain: a character that a text's own face has no
    /// glyph for — a symbol, an emoji, a script the face does not cover — is drawn from the first
    /// face in the chain that has one, instead of as the face's empty "missing" glyph, at the em size
    /// of the text's own face. Shaping and kerning work within a stretch of one face, not across a
    /// change of face, and line height comes from the text's own face. An unknown id, or one already
    /// in the chain, changes nothing.
    pub fn add_fallback(&mut self, font: FontId) {
        if self.face(font).is_some() && !self.fallbacks.contains(&font) {
            self.fallbacks.push(font);
            self.recent
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clear();
        }
    }

    /// The fallback chain, in the order it is tried.
    #[must_use]
    pub fn fallbacks(&self) -> &[FontId] {
        &self.fallbacks
    }

    /// Vertical metrics at `px`, or `None` for an id this library does not know.
    #[must_use]
    pub fn metrics(&self, font: FontId, px: f32) -> Option<LineMetrics> {
        let scaled = self.face(font)?.as_scaled(px);
        Some(LineMetrics {
            ascent: scaled.ascent(),
            descent: scaled.descent(),
            line_gap: scaled.line_gap(),
        })
    }

    /// Places `text` at `px`, breaking on `\n`.
    ///
    /// Returns `None` for an id this library does not know — which is a different answer from an
    /// empty layout, and the caller can tell the two apart.
    #[must_use]
    pub fn layout(&self, font: FontId, px: f32, text: &str) -> Option<TextLayout> {
        self.layout_wrapped(font, px, text, None)
    }

    /// [`layout`](Self::layout), also breaking any line wider than `max_width` pixels.
    ///
    /// Lines break where Unicode says they may: after spaces and hyphens, between ideographs but not
    /// before a closing mark, between Thai, Lao, Khmer and Burmese words, which have no spaces. The
    /// spaces a line breaks at are dropped. A stretch wider than `max_width` on its own is split
    /// between characters — text that overflows its box is the failure a width exists to prevent, so
    /// it is not allowed even for one long word. `None`, or a width that is not finite and positive,
    /// wraps nothing.
    #[must_use]
    pub fn layout_wrapped(
        &self,
        font: FontId,
        px: f32,
        text: &str,
        max_width: Option<f32>,
    ) -> Option<TextLayout> {
        self.layout_styled(font, px, text, max_width, &[])
    }

    /// [`layout_wrapped`](Self::layout_wrapped), with `runs` in another face or size. Each line is as tall
    /// as the tallest thing on it, and everything on a line shares its baseline.
    #[must_use]
    pub fn layout_styled(
        &self,
        font: FontId,
        px: f32,
        text: &str,
        max_width: Option<f32>,
        runs: &[StyleRun],
    ) -> Option<TextLayout> {
        self.laid_out(font, px, text, max_width, runs, 0, Spacing::default())
    }

    /// `text` as it is drawn: in lines or columns as it asks, in its runs' faces and sizes, with its
    /// [`letter_spacing`](crate::components::Text::letter_spacing) and
    /// [`line_height`](crate::components::Text::line_height), lines broken past `wrap`.
    #[must_use]
    pub fn layout_text(
        &self,
        text: &crate::components::Text,
        wrap: Option<f32>,
    ) -> Option<TextLayout> {
        let runs = text.style_runs();
        let orientation = u8::from(text.vertical) + u8::from(text.vertical && text.upright);
        self.laid_out(
            text.font,
            text.size_px,
            &text.content,
            wrap,
            &runs,
            orientation,
            Spacing {
                letter: text.letter_spacing,
                line: text.line_height,
                lines: text.max_lines,
            },
        )
    }

    /// Where a caret at each of `offsets` (bytes into `text.content`) stands once `text` is laid out in lines as
    /// [`layout_text`](Self::layout_text) lays it out, before alignment: what a text field draws its caret and
    /// its selection by. `None` for a font that is not loaded.
    #[must_use]
    pub fn caret_stops(
        &self,
        text: &crate::components::Text,
        wrap: Option<f32>,
        offsets: &[usize],
    ) -> Option<Vec<CaretStop>> {
        let faces = Faces::new(self, text.font)?;
        let mut styles =
            Styles::single(faces, text.size_px).with_runs(self, &text.content, &text.style_runs());
        styles.spacing = if text.letter_spacing.is_finite() {
            text.letter_spacing
        } else {
            0.0
        };
        styles.line_height = text.line_height.filter(|l| l.is_finite() && *l >= 0.0);
        styles.max_lines = text.max_lines.filter(|n| *n > 0);
        Some(caret_stops(
            &styles,
            &text.content,
            wrap.filter(|w| w.is_finite() && *w > 0.0),
            offsets,
        ))
    }

    /// Text in columns, as Chinese, Japanese and Korean can be set: each line top to bottom, breaking past
    /// `max_height`, and the first column is on the right. A face's vertical forms apply where it has
    /// them. Han, kana and Hangul stand, and Latin and the rest lie on their side, a quarter turn clockwise,
    /// as CSS's `text-orientation: mixed` has them. [`layout_vertical_upright`](Self::layout_vertical_upright)
    /// stands everything.
    ///
    /// [`layout_styled`]: Self::layout_styled
    #[must_use]
    pub fn layout_vertical(
        &self,
        font: FontId,
        px: f32,
        text: &str,
        max_height: Option<f32>,
        runs: &[StyleRun],
    ) -> Option<TextLayout> {
        self.laid_out(font, px, text, max_height, runs, 1, Spacing::default())
    }

    /// [`layout_vertical`](Self::layout_vertical) with every character standing, one below the other.
    #[must_use]
    pub fn layout_vertical_upright(
        &self,
        font: FontId,
        px: f32,
        text: &str,
        max_height: Option<f32>,
        runs: &[StyleRun],
    ) -> Option<TextLayout> {
        self.laid_out(font, px, text, max_height, runs, 2, Spacing::default())
    }

    fn laid_out(
        &self,
        font: FontId,
        px: f32,
        text: &str,
        max_width: Option<f32>,
        runs: &[StyleRun],
        // 0 in lines, 1 in columns, 2 in columns with everything standing.
        orientation: u8,
        spacing: Spacing,
    ) -> Option<TextLayout> {
        let faces = Faces::new(self, font)?;
        let max_width = max_width.filter(|w| w.is_finite() && *w > 0.0);
        let bits = runs.iter().map(StyleRun::key).collect();
        let line = spacing.line.filter(|l| l.is_finite() && *l >= 0.0);
        let key = (
            font.0,
            px.to_bits(),
            max_width.map(f32::to_bits),
            bits,
            orientation,
            spacing.letter.to_bits(),
            line.map(f32::to_bits),
            spacing.lines,
        );
        let mut recent = self
            .recent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let same_style = recent.entry(key).or_default();
        if let Some(found) = same_style.get(text) {
            return Some(found.clone());
        }
        let mut styles = Styles::single(faces, px).with_runs(self, text, runs);
        styles.vertical = orientation != 0;
        styles.upright = orientation == 2;
        styles.spacing = if spacing.letter.is_finite() {
            spacing.letter
        } else {
            0.0
        };
        styles.line_height = line;
        styles.max_lines = spacing.lines.filter(|n| *n > 0);
        let laid_out = layout(&styles, text, max_width);
        if same_style.len() >= RECENT_LAYOUTS {
            same_style.clear();
        }
        same_style.insert(text.to_string(), laid_out.clone());
        Some(laid_out)
    }
}

/// A text's letter spacing and line height, for [`FontLibrary::layout_text`].
#[derive(Clone, Copy, Debug, Default)]
struct Spacing {
    letter: f32,
    line: Option<f32>,
    lines: Option<u32>,
}

/// A text's face and the library's fallback chain: which face draws each character.
struct Faces<'a> {
    library: &'a FontLibrary,
    primary: (FontId, &'a ab_glyph::FontVec),
    chain: Vec<(FontId, &'a ab_glyph::FontVec)>,
}

impl<'a> Faces<'a> {
    fn new(library: &'a FontLibrary, font: FontId) -> Option<Self> {
        let primary = (font, library.face(font)?);
        let chain = library
            .fallbacks
            .iter()
            .filter(|&&f| f != font)
            .filter_map(|&f| library.face(f).map(|face| (f, face)))
            .collect();
        Some(Self {
            library,
            primary,
            chain,
        })
    }

    /// The face that draws `c` and its glyph there: the text's own when it has one (glyph 0 is
    /// "missing"), else the first fallback that does, else the text's own missing glyph.
    fn pick(&self, c: char) -> (FontId, &'a ab_glyph::FontVec, ab_glyph::GlyphId) {
        let (font, face) = self.primary;
        let id = face.glyph_id(c);
        if id.0 != 0 {
            return (font, face, id);
        }
        self.chain
            .iter()
            .find_map(|&(f, fv)| {
                let g = fv.glyph_id(c);
                (g.0 != 0).then_some((f, fv, g))
            })
            .unwrap_or((font, face, id))
    }

    /// The size `font` is drawn at in a text of `px`: see [`PositionedGlyph::px`].
    fn px_for(&self, font: FontId, px: f32) -> f32 {
        let (primary_id, primary) = self.primary;
        match self.library.face(font) {
            Some(face) if font != primary_id => px * em_height(face) / em_height(primary),
            _ => px,
        }
    }

    /// Whether `font` has a glyph of its own for `c`.
    fn covers(&self, font: FontId, c: char) -> bool {
        self.library
            .face(font)
            .is_some_and(|face| face.glyph_id(c).0 != 0)
    }
}

/// A face's height from ascent to descent, in ems.
fn em_height(face: &ab_glyph::FontVec) -> f32 {
    face.height_unscaled() / face.units_per_em().unwrap_or(1000.0)
}

/// The pen advance of `s`, which starts at byte `at` of the text, on one line — the width [`layout`] would
/// give it.
fn measure(styles: &Styles<'_>, s: &str, at: usize) -> f32 {
    shape::shape_line(styles, s, at, None).width
}

/// The byte offsets `paragraph` may break at, ascending, the last being its end: after a space, between
/// ideographs but not before a closing mark, between Thai words, after a hyphen.
fn break_opportunities(paragraph: &str) -> Vec<usize> {
    icu_segmenter::LineSegmenter::new_auto(Default::default())
        .segment_str(paragraph)
        .filter(|&at| at > 0)
        .collect()
}

/// Breaks one `\n`-free paragraph into lines no wider than `max` — see
/// [`FontLibrary::layout_wrapped`] for the rule.
fn wrap_paragraph(
    styles: &Styles<'_>,
    paragraph: &str,
    paragraph_start: usize,
    max: f32,
    out: &mut Vec<String>,
) {
    // The spaces a line breaks at hang off its end: they take no room and are not drawn.
    let fits =
        |s: &str, at: usize| measure(styles, s.trim_end_matches(' '), paragraph_start + at) <= max;
    let breaks = break_opportunities(paragraph);
    let mut start = 0;
    let mut next = 0; // the first opportunity past `start`
    while next < breaks.len() {
        // Width only grows with the text, so the last opportunity that fits is found by halving: a
        // paragraph of ideographs has one per character, and shaping them all per line would not end.
        let (mut fitting, mut over) = (next, breaks.len());
        while fitting < over {
            let mid = (fitting + over) / 2;
            if fits(&paragraph[start..breaks[mid]], start) {
                fitting = mid + 1;
            } else {
                over = mid;
            }
        }
        if fitting > next {
            let end = breaks[fitting - 1];
            out.push(paragraph[start..end].trim_end_matches(' ').to_string());
            start = end;
            next = fitting;
            continue;
        }
        // Nothing fits, so this one unbreakable stretch is wider than the box: cut it between
        // characters, at least one per line, and carry on with what is left of it.
        let end = breaks[next];
        let piece = &paragraph[start..end];
        let mut cut = piece.char_indices().nth(1).map_or(piece.len(), |(i, _)| i);
        for (i, _) in piece.char_indices().skip(2) {
            if fits(&piece[..i], start) {
                cut = i;
            } else {
                break;
            }
        }
        if cut == piece.len() {
            out.push(piece.trim_end_matches(' ').to_string());
            next += 1;
        } else {
            out.push(piece[..cut].to_string());
        }
        start += cut;
    }
    if paragraph.is_empty() {
        out.push(String::new());
    }
}

/// Places `text`, breaking on `\n` and, given a width, wherever a line would exceed it. The library-free
/// half, so it can be tested against a face directly.
fn layout(styles: &Styles<'_>, text: &str, max_width: Option<f32>) -> TextLayout {
    let mut out = TextLayout {
        lines: 1,
        ..Default::default()
    };
    let mut widest: f32 = 0.0;
    let lines = split_lines(styles, text, max_width);
    lay_lines(styles, text, &lines, &mut out, &mut widest);
    out
}

/// A line of [`split_lines`]: its text, its paragraph's direction and where it starts in the text.
type Line<'t> = (
    std::borrow::Cow<'t, str>,
    Option<unicode_bidi::Level>,
    usize,
);

/// `text` cut into the lines [`layout`] places: at each `\n` and, given a width, wherever a line would
/// exceed it; at most `max_lines`.
fn split_lines<'t>(styles: &Styles<'_>, text: &'t str, max_width: Option<f32>) -> Vec<Line<'t>> {
    // Each line with its paragraph's direction and where it starts in `text`, which is what a glyph's
    // `cluster` counts from.
    let mut lines: Vec<Line<'t>> = Vec::new();
    let mut paragraph_start = 0;
    for paragraph in text.split('\n') {
        match max_width {
            None => lines.push((std::borrow::Cow::Borrowed(paragraph), None, paragraph_start)),
            Some(max) => {
                let level = shape::paragraph_level(paragraph);
                let mut cut = Vec::new();
                wrap_paragraph(styles, paragraph, paragraph_start, max, &mut cut);
                // Every wrapped line is a piece of the paragraph, in order, with only the spaces
                // it broke at between them.
                let mut cursor = 0;
                for line in cut {
                    let at = paragraph[cursor..]
                        .find(line.as_str())
                        .map_or(cursor, |i| cursor + i);
                    cursor = at + line.len();
                    lines.push((std::borrow::Cow::Owned(line), level, paragraph_start + at));
                }
            }
        }
        paragraph_start += paragraph.len() + 1;
    }
    // At most `max_lines`: the last shown is as much of the rest of its paragraph as fits before "…".
    if let Some(n) = styles.max_lines.map(|n| n as usize) {
        if lines.len() > n {
            lines.truncate(n);
            if let (Some(max), Some((line, _, start))) = (max_width, lines.last_mut()) {
                // One line (`text-overflow: ellipsis`): as much of the paragraph as fits, inside a word. More
                // (`-webkit-line-clamp`): the line as it wrapped, then the "…", shortened only if it must be.
                let end = text[*start..].find('\n').map_or(text.len(), |i| *start + i);
                let rest = if n == 1 {
                    &text[*start..end]
                } else {
                    &text[*start..*start + line.len()]
                };
                let mut cut = 0;
                for (i, c) in rest.char_indices() {
                    let next = i + c.len_utf8();
                    if measure(styles, &format!("{}…", rest[..next].trim_end()), *start) <= max {
                        cut = next;
                    } else {
                        break;
                    }
                }
                *line = std::borrow::Cow::Owned(format!("{}…", rest[..cut].trim_end()));
            }
        }
    }
    lines
}

/// The line height [`layout`] gives the line starting at `at`: the text's own, or its faces'.
fn line_height_at(styles: &Styles<'_>, at: std::ops::Range<usize>) -> f32 {
    styles
        .line_height
        .unwrap_or(styles.metrics(at).line_height())
}

/// Where a caret at each of `offsets` (bytes into `text`) stands in `text` laid out as [`layout`] lays it out
/// in lines: its line, `x` from the line's start, and the top and height of the line's glyph box (its faces'
/// ascent to descent, inside a taller set line height as CSS's half-leading puts it) — how tall a browser
/// draws a caret and a selection. An offset inside the spaces a wrapped line broke at stands at that line's end.
fn caret_stops(
    styles: &Styles<'_>,
    text: &str,
    max_width: Option<f32>,
    offsets: &[usize],
) -> Vec<CaretStop> {
    let lines = split_lines(styles, text, max_width);
    let mut tops = Vec::with_capacity(lines.len());
    let mut top = 0.0;
    for (line, _, at) in &lines {
        let m = styles.metrics(*at..at + line.len());
        let h = line_height_at(styles, *at..at + line.len());
        let glyphs = m.ascent - m.descent;
        let lead = if styles.line_height.is_some() {
            (h - glyphs) / 2.0
        } else {
            0.0
        };
        tops.push((top + lead, glyphs));
        top += h;
    }
    offsets
        .iter()
        .map(|&off| {
            let off = off.min(text.len());
            // (the last line starting at or before it; a caret right after a `\n` is on the next line)
            let i = lines.iter().rposition(|(_, _, at)| *at <= off).unwrap_or(0);
            let (line, _, at) = &lines[i];
            let mut k = (off - at).min(line.len());
            while !line.is_char_boundary(k) {
                k -= 1;
            }
            let (line_top, height) = tops[i];
            CaretStop {
                line: i as u32,
                x: if k == 0 {
                    0.0
                } else {
                    measure(styles, &line[..k], *at)
                },
                top: line_top,
                height,
            }
        })
        .collect()
}

/// Where [`FontLibrary::caret_stops`] puts a caret: in the text's own pixels, before alignment.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct CaretStop {
    /// The line it is on (0-based).
    pub line: u32,
    /// From the line's start.
    pub x: f32,
    /// The top of the line's glyph box (ascent above the baseline), from the text's top.
    pub top: f32,
    /// The glyph box's height, ascent to descent.
    pub height: f32,
}

/// Places `lines` of `text` into `out` ([`layout`]'s second half).
fn lay_lines(
    styles: &Styles<'_>,
    text: &str,
    lines: &[Line<'_>],
    out: &mut TextLayout,
    widest: &mut f32,
) {
    let mut top = 0.0;
    // Columns are laid out from the right, so the box's width comes first.
    // A set line height is the line's; the glyphs keep their ascent and descent, centred in it (CSS's
    // half-leading).
    let line_height = |m: LineMetrics| styles.line_height.unwrap_or(m.line_height());
    let columns: f32 = if styles.vertical {
        lines
            .iter()
            .map(|(line, _, at)| line_height(styles.metrics(*at..at + line.len())))
            .sum()
    } else {
        0.0
    };
    for (line_index, (line, level, line_start)) in lines.iter().enumerate() {
        // Line height is the faces' the text asked for, whatever a fallback glyph would want.
        let metrics = styles.metrics(*line_start..line_start + line.len());
        let height = line_height(metrics);
        let lead = if styles.line_height.is_some() {
            (height - (metrics.ascent - metrics.descent)) / 2.0
        } else {
            0.0
        };
        let (pen_x, pen_y) = if styles.vertical {
            (columns - top - height / 2.0, 0.0)
        } else {
            (0.0, top + lead + metrics.ascent)
        };
        top += height;
        let shaped = shape::shape_line(styles, line, *line_start, *level);
        for g in shaped.glyphs {
            // A glyph with no outline — a space, or a codepoint this face does not cover — still
            // advanced the pen and rasterises to nothing. Keeping it out of `glyphs` is what lets
            // every consumer treat the list as "things to draw".
            let drawn = styles.faces[0]
                .library
                .face(g.font)
                .is_some_and(|face| face.outline(ab_glyph::GlyphId(g.glyph)).is_some());
            if drawn {
                out.glyphs.push(PositionedGlyph {
                    font: g.font,
                    glyph: g.glyph,
                    x: pen_x + g.x,
                    y: pen_y + g.y,
                    line: line_index as u32,
                    px: g.px,
                    cluster: *line_start as u32 + g.cluster,
                    sideways: g.sideways,
                });
            }
        }
        for &(style, x0, x1) in &shaped.boxes {
            let m = styles.metrics(styles.span_of(style, text.len()));
            out.boxes.push(LaidBox {
                start: styles.starts[style] as u32,
                line: line_index as u32,
                x0: pen_x + x0,
                x1: pen_x + x1,
                top: pen_y - m.ascent,
                bottom: pen_y - m.descent,
            });
        }
        *widest = widest.max(shaped.width);
        // `align` moves a line by what it lacks of the box's width, and a column lacks nothing.
        out.line_widths.push(if styles.vertical {
            columns
        } else {
            shaped.width
        });
        out.line_rtl.push(shaped.rtl);
        out.lines = u32::try_from(line_index + 1).unwrap_or(u32::MAX);
    }
    (out.width, out.height) = if styles.vertical {
        (columns, *widest)
    } else {
        (*widest, top)
    };
}

/// Where one rasterised glyph sits in the atlas, and how to place it against a pen position.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct GlyphEntry {
    /// Texture coordinates of the glyph's box: `[u0, v0, u1, v1]`, already divided by the atlas
    /// size.
    pub uv: [f32; 4],
    /// The glyph's size in pixels.
    pub size: [f32; 2],
    /// Offset from the pen position (x) and the baseline (y) to the glyph box's **top-left**, with
    /// y growing down. Add it to a [`PositionedGlyph`] and the result is where the box goes.
    pub offset: [f32; 2],
}

/// The key a glyph is cached under.
///
/// `px` is the size the glyph is rasterised at, [`raster_px`]: a size slider sweeping 15.9 → 16.1 must not
/// rasterise three copies of every glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphKey {
    font: u32,
    glyph: u16,
    px: u32,
}

/// The rasterised glyphs, in one GPU texture.
///
/// Packing is a **shelf**: glyphs are placed left to right along a row whose height is the tallest
/// glyph in it, and a new row starts when the current one runs out of width. That wastes the space
/// above short glyphs on a tall row and it is the right first cut — a real packer matters when the
/// atlas is close to full, and this one reports when it is instead of pretending.
///
/// Nothing is evicted one glyph at a time: when a glyph does not fit, the atlas is emptied and starts over
/// at the next frame ([`is_full`](Self::is_full)).
pub struct GlyphAtlas {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    layout: wgpu::BindGroupLayout,
    packer: ShelfPacker,
    /// Texture coordinates of a fully-opaque patch, packed before any glyph.
    ///
    /// It is what lets a solid quad — a UI background, a highlight — go through the same pipeline
    /// and the same instance buffer as the text: sample this and the coverage is 1 everywhere, so
    /// the fragment is the instance's own colour. The alternative is a second pipeline whose only
    /// difference is that it does not sample a texture.
    solid_uv: [f32; 4],
    entries: HashMap<GlyphKey, GlyphEntry>,
    /// Set once a glyph did not fit; the atlas starts over at the next frame ([`start_over`](Self::start_over)).
    full: bool,
    /// How many times it started over.
    restarts: u32,
}

/// Where the next glyph goes.
///
/// Its own struct rather than four fields on [`GlyphAtlas`] for one reason: it is the half of the
/// atlas with no wgpu in it and the half that can silently overlap two glyphs, so it has to be
/// testable without an adapter. A test that reimplements the placement it is checking proves the
/// reimplementation.
#[derive(Debug, Clone, Copy)]
struct ShelfPacker {
    /// The atlas's side length.
    size: u32,
    /// Left edge of the next glyph on the current shelf.
    cursor_x: u32,
    /// Top edge of the current shelf.
    shelf_y: u32,
    /// Height of the current shelf.
    shelf_h: u32,
}

impl ShelfPacker {
    fn new(size: u32) -> Self {
        Self {
            size,
            cursor_x: GLYPH_PADDING,
            shelf_y: GLYPH_PADDING,
            shelf_h: 0,
        }
    }

    /// Reserves a `w`×`h` box, starting a new shelf when the current one runs out of width.
    /// `None` when the glyph does not fit anywhere — including "bigger than the whole atlas",
    /// which no shelf will ever hold and which must not wrap around.
    fn reserve(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let pad = GLYPH_PADDING;
        if w + 2 * pad > self.size || h + 2 * pad > self.size {
            return None;
        }
        if self.cursor_x + w + pad > self.size {
            self.shelf_y += self.shelf_h + pad;
            self.shelf_h = 0;
            self.cursor_x = pad;
        }
        if self.shelf_y + h + pad > self.size {
            return None;
        }
        let (x, y) = (self.cursor_x, self.shelf_y);
        self.cursor_x += w + pad;
        self.shelf_h = self.shelf_h.max(h);
        Some((x, y))
    }
}

impl std::fmt::Debug for GlyphAtlas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GlyphAtlas")
            .field("size", &self.packer.size)
            .field("glyphs", &self.entries.len())
            .field("full", &self.full)
            .finish()
    }
}

/// The size, in whole pixels, a glyph asked for at `px` is rasterised at.
///
/// Below 32 px it is `px` rounded, and the glyph is drawn at the size it was rasterised at. From 32 up it is
/// rounded **up** to a step of a sixteenth of its power of two (2 px from 32, 4 from 64, 8 from 128…) and the
/// glyph is drawn scaled down to `px`, at most about 6 %. Without the steps a heading that grows or shrinks
/// (a `UiTransform` scale animated over a second) rasterised every glyph of it at every pixel size it passed:
/// Aevum's age-up title, nine glyphs from 225 px down to 133, filled a 1024 px atlas in one animation, and the
/// atlas then drew none of the digits the clock needed next (2026-12-06).
fn raster_px(px: f32) -> u32 {
    let r = px.round().max(1.0) as u32;
    if r < 32 {
        return r;
    }
    let step = 1 << (r.ilog2() - 4);
    r.div_ceil(step) * step
}

/// The side of the fully-opaque patch.
const SOLID: u32 = 4;

/// One pixel of padding around every glyph, so a linear sampler on one glyph cannot reach into its
/// neighbour. Without it, text at a non-integer position grows a faint edge of whatever was packed
/// beside it.
const GLYPH_PADDING: u32 = 1;

impl GlyphAtlas {
    /// Allocates a `size`×`size` single-channel atlas, its bind group, and the solid patch.
    ///
    /// 1024 is the size the engine uses: at 32 px that is roughly a thousand glyphs, and it costs
    /// one megabyte. The `queue` is needed at construction because the solid patch is uploaded
    /// here — an atlas that could not draw a background until its first glyph arrived would be a
    /// startup order nobody would guess.
    #[must_use]
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, size: u32) -> Self {
        let size = size.max(64);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Glyph Atlas"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // Coverage, not colour: one byte per pixel, read as `.r` and multiplied into the
            // text's own colour by the shader.
            format: wgpu::TextureFormat::R8Unorm,
            // `COPY_SRC` is not needed to draw with; it is there so the atlas can be read back
            // and looked at — by a test asserting a glyph landed where the entry says, or by
            // anyone debugging text that renders as blank boxes. `PostProcessState::hdr_texture`
            // carries it for the same reason.
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Glyph Atlas Sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Glyph Atlas Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Glyph Atlas Bind Group"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let mut packer = ShelfPacker::new(size);
        // Packed FIRST, so it exists whatever happens to the atlas later — a full atlas must still
        // be able to draw a background, and one that starts over packs it again at the same place.
        let (sx, sy) = Self::pack_solid(&mut packer, queue, &texture);
        let s = size as f32;
        let solid_uv = [
            (sx + 1) as f32 / s,
            (sy + 1) as f32 / s,
            (sx + SOLID - 1) as f32 / s,
            (sy + SOLID - 1) as f32 / s,
        ];

        Self {
            texture,
            view,
            bind_group,
            layout,
            packer,
            solid_uv,
            entries: HashMap::new(),
            full: false,
            restarts: 0,
        }
    }

    /// Reserves and uploads the fully-opaque patch. `SOLID` is larger than the one texel a solid quad needs:
    /// the UV addresses the middle of it, so a linear sampler at any scale stays inside the patch instead of
    /// blending in whatever glyph was packed beside it.
    fn pack_solid(
        packer: &mut ShelfPacker,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
    ) -> (u32, u32) {
        let (sx, sy) = packer
            .reserve(SOLID, SOLID)
            .expect("an atlas is at least 64 px and the solid patch is 4");
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: sx, y: sy, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &[0xFF; (SOLID * SOLID) as usize],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SOLID),
                rows_per_image: Some(SOLID),
            },
            wgpu::Extent3d {
                width: SOLID,
                height: SOLID,
                depth_or_array_layers: 1,
            },
        );
        (sx, sy)
    }

    /// Empties a full atlas: every glyph is forgotten, the texture is cleared (a glyph's padding must read
    /// nothing, not the glyph packed there before), and the solid patch is packed again where it was. Its
    /// owner calls this between frames, never inside one: the glyphs queued so far this frame point into
    /// the atlas. Does nothing to an atlas that is not full.
    pub fn start_over(&mut self, queue: &wgpu::Queue) {
        if !self.full {
            return;
        }
        let n = self.packer.size;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &vec![0u8; (n * n) as usize],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(n),
                rows_per_image: Some(n),
            },
            wgpu::Extent3d {
                width: n,
                height: n,
                depth_or_array_layers: 1,
            },
        );
        self.packer = ShelfPacker::new(n);
        let at = Self::pack_solid(&mut self.packer, queue, &self.texture);
        debug_assert_eq!(
            [(at.0 + 1) as f32 / n as f32, (at.1 + 1) as f32 / n as f32],
            [self.solid_uv[0], self.solid_uv[1]],
            "the solid patch moved"
        );
        self.entries.clear();
        self.full = false;
        self.restarts += 1;
    }

    /// How many times the atlas filled and started over.
    #[must_use]
    pub fn restarts(&self) -> u32 {
        self.restarts
    }

    /// The bind group holding the atlas texture and its sampler.
    #[must_use]
    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    /// Its layout, for building a pipeline that binds the atlas.
    #[must_use]
    pub fn bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    /// Texture coordinates of the fully-opaque patch — what a solid quad samples.
    #[must_use]
    pub fn solid_uv(&self) -> [f32; 4] {
        self.solid_uv
    }

    /// The atlas texture, for a caller that wants to look at it.
    #[must_use]
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    /// Its view.
    #[must_use]
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// The atlas's side length in pixels.
    #[must_use]
    pub fn size(&self) -> u32 {
        self.packer.size
    }

    /// How many distinct (font, glyph, size) triples are packed.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether nothing is packed yet.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether a glyph has failed to fit.
    ///
    /// Until the frame ends: the glyphs that did not fit are not drawn this frame, and the text
    /// renderer empties the atlas before the next ([`start_over`](Self::start_over)), which rasterises
    /// what it draws again. It used to be sticky, and an atlas filled once — by a title animating
    /// through sizes — drew none of the new glyphs for the rest of the game.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.full
    }

    /// Rasterises `glyph` at `px` if it is not already packed, and returns where it landed.
    ///
    /// `None` means the glyph has no outline (a space) **or** the atlas is full — the caller draws
    /// nothing either way, and [`is_full`](Self::is_full) separates the two.
    pub fn glyph(
        &mut self,
        queue: &wgpu::Queue,
        library: &FontLibrary,
        font: FontId,
        glyph: u16,
        px: f32,
    ) -> Option<GlyphEntry> {
        let key = GlyphKey {
            font: font.0,
            glyph,
            px: raster_px(px),
        };
        // (a size rasterised a step up is drawn scaled down to the size asked for; below 32 px the two are one)
        let k = px.round().max(1.0) / key.px as f32;
        let drawn = |e: GlyphEntry| {
            if k == 1.0 {
                e
            } else {
                GlyphEntry {
                    size: [e.size[0] * k, e.size[1] * k],
                    offset: [e.offset[0] * k, e.offset[1] * k],
                    ..e
                }
            }
        };
        if let Some(entry) = self.entries.get(&key) {
            return Some(drawn(*entry));
        }
        if self.full {
            return None;
        }
        let face = library.face(font)?;
        let scale = ab_glyph::PxScale::from(key.px as f32);
        let outlined = face.outline_glyph(ab_glyph::Glyph {
            id: ab_glyph::GlyphId(glyph),
            scale,
            position: ab_glyph::point(0.0, 0.0),
        })?;
        let bounds = outlined.px_bounds();
        let w = bounds.width().ceil().max(1.0) as u32;
        let h = bounds.height().ceil().max(1.0) as u32;

        let Some((x, y)) = self.packer.reserve(w, h) else {
            self.full = true;
            // (once loudly; an atlas that fills again and again is said once a restart at debug level)
            if self.restarts == 0 {
                tracing::warn!(
                    atlas = self.packer.size,
                    packed = self.entries.len(),
                    "[Text] glyph atlas is full; it starts over at the next frame"
                );
            } else {
                tracing::debug!(
                    restarts = self.restarts,
                    packed = self.entries.len(),
                    "[Text] glyph atlas is full again"
                );
            }
            return None;
        };

        let mut pixels = vec![0u8; (w * h) as usize];
        outlined.draw(|gx, gy, coverage| {
            if gx < w && gy < h {
                // Coverage is 0..1 area, and it is the only channel: the shader multiplies it into
                // the text colour's alpha.
                pixels[(gy * w + gx) as usize] = (coverage * 255.0 + 0.5).min(255.0) as u8;
            }
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );

        let s = self.packer.size as f32;
        let entry = GlyphEntry {
            uv: [
                x as f32 / s,
                y as f32 / s,
                (x + w) as f32 / s,
                (y + h) as f32 / s,
            ],
            size: [w as f32, h as f32],
            // `px_bounds` is in ab_glyph's coordinates: y grows DOWN and the origin is the
            // baseline, which is already the convention `PositionedGlyph` uses. So this is the
            // offset as-is, and the one place a sign would flip is a caller that decided baselines
            // grow up.
            offset: [bounds.min.x, bounds.min.y],
        };
        self.entries.insert(key, entry);
        Some(drawn(entry))
    }
}

#[cfg(test)]
mod tests {
    /// The bundled Noto Sans, then the Arabic and Devanagari test faces.
    fn shaping_faces() -> (FontLibrary, FontId, FontId, FontId) {
        let mut lib = FontLibrary::new();
        let latin = lib
            .load(include_bytes!("../../assets/fonts/NotoSans-Regular.ttf").to_vec())
            .expect("Noto Sans");
        let arabic = lib
            .load(include_bytes!("fixtures/noto-sans-arabic-subset.ttf").to_vec())
            .expect("Arabic");
        let deva = lib
            .load(include_bytes!("fixtures/noto-sans-devanagari-subset.ttf").to_vec())
            .expect("Devanagari");
        (lib, latin, arabic, deva)
    }

    fn glyph_ids(lib: &FontLibrary, font: FontId, text: &str) -> Vec<u16> {
        lib.layout(font, 32.0, text)
            .expect("laid out")
            .glyphs
            .iter()
            .map(|g| g.glyph)
            .collect()
    }

    /// **Arabic letters join, and the first one read is the rightmost.** س has one form alone and
    /// another at the start of a word, and which it takes is the shaper's whole job here.
    #[test]
    fn arabic_letters_join_and_run_right_to_left() {
        let (lib, _, arabic, _) = shaping_faces();
        let alone = glyph_ids(&lib, arabic, "س")[0];
        let spaced = glyph_ids(&lib, arabic, "س ل ا م");
        let joined = glyph_ids(&lib, arabic, "سلام");
        assert_eq!(spaced.len(), 4);
        assert_eq!(
            *spaced.last().expect("four"),
            alone,
            "read first, so drawn last from the left"
        );
        assert_eq!(joined.len(), 4);
        assert_ne!(
            *joined.last().expect("four"),
            alone,
            "the word's first letter takes its initial form"
        );
    }

    /// **Devanagari reorders and forms conjuncts.** The vowel ि is typed after क and drawn before it,
    /// and क्ष is one glyph from three characters.
    #[test]
    fn devanagari_reorders_its_vowel_and_forms_a_conjunct() {
        let (lib, _, _, deva) = shaping_faces();
        let ka = glyph_ids(&lib, deva, "क")[0];
        let ki = glyph_ids(&lib, deva, "कि");
        assert_eq!(ki.len(), 2);
        assert_eq!(ki[1], ka, "the consonant comes second on screen");
        assert_eq!(glyph_ids(&lib, deva, "क्ष").len(), 1);
    }

    /// **A script change inside one face is a new run**, and a character of no script of its own
    /// stays with what came before it.
    #[test]
    fn a_change_of_script_within_a_face_starts_a_new_run() {
        let (lib, latin, _, _) = shaping_faces();
        let faces = Faces::new(&lib, latin).expect("a face");
        let cut = |text: &str| -> Vec<String> {
            shape::itemize_for_test(&faces, text)
                .into_iter()
                .map(|r| text[r].to_string())
                .collect()
        };
        assert_eq!(cut("abc, где"), ["abc, ", "где"]);
        assert_eq!(
            cut("12 abc"),
            ["12 abc"],
            "digits take the script that follows them"
        );
        assert_eq!(
            cut("12 "),
            ["12 "],
            "a run with no script at all is still one run"
        );
    }

    /// **The paragraph's first strong letter sets the direction.** Latin first: Latin on the left,
    /// Arabic after it. Arabic first: the Arabic is read first, so it is on the right.
    #[test]
    fn mixed_text_is_ordered_by_its_paragraph_direction() {
        let (mut lib, latin, arabic, _) = shaping_faces();
        lib.add_fallback(arabic);
        let mean_x = |text: &str, font: FontId| {
            let l = lib.layout(latin, 32.0, text).expect("laid out");
            let xs: Vec<f32> = l
                .glyphs
                .iter()
                .filter(|g| g.font == font)
                .map(|g| g.x)
                .collect();
            assert!(!xs.is_empty(), "{text}: no glyph from that face");
            xs.iter().sum::<f32>() / xs.len() as f32
        };
        assert!(
            mean_x("abc سلام", latin) < mean_x("abc سلام", arabic),
            "left-to-right paragraph"
        );
        assert!(
            mean_x("سلام abc", latin) < mean_x("سلام abc", arabic),
            "right-to-left paragraph"
        );
        // The Latin word is read first in the first string and second in the other, and in both it
        // ends up on the left. Reading order tells them apart only with three pieces.
        let first = lib.layout(latin, 32.0, "سلام abc سلام").expect("laid out");
        let arabic_xs: Vec<f32> = first
            .glyphs
            .iter()
            .filter(|g| g.font == arabic)
            .map(|g| g.x)
            .collect();
        let latin_xs: Vec<f32> = first
            .glyphs
            .iter()
            .filter(|g| g.font == latin)
            .map(|g| g.x)
            .collect();
        let (lo, hi) = (latin_xs[0], latin_xs[latin_xs.len() - 1]);
        assert!(
            arabic_xs.iter().any(|x| *x < lo) && arabic_xs.iter().any(|x| *x > hi),
            "abc stays between the two words"
        );
        assert!(
            latin_xs.windows(2).all(|w| w[0] < w[1]),
            "abc still reads left to right inside"
        );
    }

    /// **Inside a right-to-left run the pieces are reversed too.** The Arabic face has no space, so
    /// the space comes from the Latin face and cuts this run into three pieces. The word read first
    /// must still be on the right.
    #[test]
    fn words_split_by_a_change_of_face_keep_their_right_to_left_order() {
        let (mut lib, latin, arabic, _) = shaping_faces();
        lib.add_fallback(arabic);
        let second_word = glyph_ids(&lib, arabic, "مرحبا");
        let both = glyph_ids(&lib, latin, "سلام مرحبا");
        assert_eq!(
            both[..second_word.len()],
            second_word[..],
            "the word read second comes first from the left"
        );
    }

    /// **A mark goes where the face's `GPOS` says.** Above a capital that is higher than the mark was
    /// drawn, which only the vertical offset can do; y grows down.
    #[test]
    fn a_mark_is_lifted_over_a_tall_letter() {
        let (lib, latin, _, _) = shaping_faces();
        let l = lib.layout(latin, 32.0, "Q\u{301}").expect("laid out");
        assert_eq!(
            l.glyphs.len(),
            2,
            "no precomposed Q with an acute, so a letter and a mark"
        );
        assert!(
            l.glyphs[1].y < l.glyphs[0].y - 1.0,
            "mark at {}, letter at {}",
            l.glyphs[1].y,
            l.glyphs[0].y
        );
    }

    /// **A wrapped line keeps its paragraph's direction**, even when it starts with a Latin word and
    /// would call itself left to right on its own.
    #[test]
    fn a_wrapped_line_keeps_the_direction_of_its_paragraph() {
        let (mut lib, latin, arabic, _) = shaping_faces();
        lib.add_fallback(arabic);
        let wide = |s: &str| lib.layout(latin, 32.0, s).expect("laid out").width;
        let width = wide("abc سلام").max(wide("سلام سلام")) + 2.0;
        let l = lib
            .layout_wrapped(latin, 32.0, "سلام سلام abc سلام", Some(width))
            .expect("laid out");
        assert_eq!(l.lines, 2);
        let on_second = |font: FontId| {
            l.glyphs
                .iter()
                .filter(|g| g.line == 1 && g.font == font)
                .map(|g| g.x)
                .sum::<f32>()
        };
        let count = |font: FontId| {
            l.glyphs
                .iter()
                .filter(|g| g.line == 1 && g.font == font)
                .count() as f32
        };
        assert!(
            on_second(latin) / count(latin) > on_second(arabic) / count(arabic),
            "read first, so on the right"
        );
    }

    /// **Kerning comes from `GPOS`.** Noto Sans has no `kern` table, so the engine drew it unkerned
    /// until shaping arrived.
    #[test]
    fn a_face_with_only_gpos_kerning_is_kerned() {
        let (lib, latin, _, _) = shaping_faces();
        let width = |s: &str| lib.layout(latin, 32.0, s).expect("laid out").width;
        assert!(
            width("AV") < width("A") + width("V") - 0.5,
            "AV {} against {} + {}",
            width("AV"),
            width("A"),
            width("V")
        );
    }

    /// **A base letter and its combining mark compose**, rather than the mark landing after the letter.
    #[test]
    fn a_combining_mark_composes_with_its_letter() {
        let (lib, latin, _, _) = shaping_faces();
        assert_eq!(
            glyph_ids(&lib, latin, "e\u{301}"),
            glyph_ids(&lib, latin, "é")
        );
    }

    /// **Latin text has no ligatures**: Noto Sans's `fi` hides the dot that tells i from dotless i.
    #[test]
    fn latin_text_keeps_i_and_dotless_i_apart() {
        let (lib, latin, _, _) = shaping_faces();
        let i = glyph_ids(&lib, latin, "i")[0];
        let dotless = glyph_ids(&lib, latin, "ı")[0];
        assert_eq!(glyph_ids(&lib, latin, "fi")[1], i);
        assert_eq!(glyph_ids(&lib, latin, "fı")[1], dotless);
    }

    /// **A fallback face is as big as the text's own.** A size means a face's height from ascent to
    /// descent, and Noto Sans Arabic is far taller in ems than Noto Sans, so at the same number its
    /// letters came out about two thirds as big beside Latin.
    #[test]
    fn a_fallback_face_is_drawn_at_the_em_size_of_the_text() {
        let (mut lib, latin, arabic, _) = shaping_faces();
        lib.add_fallback(arabic);
        let l = lib.layout(latin, 40.0, "Aس").expect("laid out");
        let em = |g: &PositionedGlyph| g.px / em_height(lib.face(g.font).expect("a face"));
        assert_eq!(
            l.glyphs[0].px, 40.0,
            "the text's own face keeps the size asked for"
        );
        assert_eq!(l.glyphs[1].font, arabic);
        assert!(
            (em(&l.glyphs[0]) - em(&l.glyphs[1])).abs() < 0.01,
            "{} against {}",
            em(&l.glyphs[0]),
            em(&l.glyphs[1])
        );
        // The Arabic face on its own at that size gives the advance the fallback was given.
        let alone = lib.layout(arabic, l.glyphs[1].px, "س").expect("laid out");
        assert!((l.width - l.glyphs[1].x - alone.width).abs() < 0.01);
    }

    /// **A glyph knows which bytes of the text it draws,** across lines, wraps and multi-byte letters,
    /// and in a right-to-left run, where the screen order is the reverse of the text's.
    #[test]
    fn a_glyph_knows_where_in_the_text_it_came_from() {
        let (mut lib, latin, arabic, _) = shaping_faces();
        let clusters = |l: &TextLayout| l.glyphs.iter().map(|g| g.cluster).collect::<Vec<_>>();
        assert_eq!(
            clusters(&lib.layout(latin, 32.0, "ab\ncd").expect("laid out")),
            [0, 1, 3, 4]
        );
        assert_eq!(
            clusters(&lib.layout(latin, 32.0, "şğa").expect("laid out")),
            [0, 2, 4],
            "bytes, not characters"
        );

        let word = lib.layout(latin, 32.0, "kelime").expect("laid out").width;
        let wrapped = lib
            .layout_wrapped(latin, 32.0, "iki kelime", Some(word + 2.0))
            .expect("laid out");
        assert_eq!(wrapped.lines, 2);
        assert_eq!(
            clusters(&wrapped),
            [0, 1, 2, 4, 5, 6, 7, 8, 9],
            "the second line starts after the space"
        );

        lib.add_fallback(arabic);
        let rtl = lib.layout(arabic, 32.0, "س ل").expect("laid out");
        assert_eq!(
            clusters(&rtl),
            [3, 0],
            "the letter read second is drawn first from the left"
        );
    }

    /// **A right-to-left paragraph starts on the right.** Each line of it is flush with the right edge
    /// of the box, and left-to-right lines beside it stay on the left.
    #[test]
    fn align_start_puts_each_line_on_the_side_it_starts_on() {
        let (mut lib, latin, arabic, _) = shaping_faces();
        lib.add_fallback(arabic);
        let mut l = lib
            .layout(latin, 32.0, "سلام\niki kelime uzun")
            .expect("laid out");
        assert_eq!(l.line_rtl, [true, false]);
        let before: Vec<f32> = l.glyphs.iter().map(|g| g.x).collect();
        l.align_start();
        let moved = l
            .glyphs
            .iter()
            .zip(&before)
            .filter(|(g, _)| g.line == 0)
            .map(|(g, b)| g.x - b)
            .next()
            .expect("a glyph");
        assert!(
            (moved - (l.width - l.line_widths[0])).abs() < 1e-3,
            "the Arabic line moved {moved}"
        );
        assert!(
            l.glyphs
                .iter()
                .zip(&before)
                .filter(|(g, _)| g.line == 1)
                .all(|(g, b)| g.x == *b),
            "the Latin line stayed"
        );
    }

    /// **Only Latin gives up `liga`.** Thai writes ฤๅ as one glyph, through that same feature.
    #[test]
    fn other_scripts_keep_their_ligatures() {
        let mut lib = FontLibrary::new();
        let thai = lib
            .load(include_bytes!("fixtures/noto-sans-thai-subset.ttf").to_vec())
            .expect("Thai");
        assert_eq!(glyph_ids(&lib, thai, "ฤๅ").len(), 1);
    }

    /// A layout remembered before a fallback was added must not outlive it: the same string now has
    /// glyphs from the new face.
    #[test]
    fn adding_a_fallback_forgets_the_layouts_it_changes() {
        let (mut lib, latin, arabic, _) = shaping_faces();
        let before = lib.layout(latin, 32.0, "سلام").expect("laid out");
        assert!(before.glyphs.iter().all(|g| g.font == latin));
        assert_eq!(
            lib.layout(latin, 32.0, "سلام").expect("laid out"),
            before,
            "remembered, and the same"
        );
        lib.add_fallback(arabic);
        let after = lib.layout(latin, 32.0, "سلام").expect("laid out");
        assert!(
            after.glyphs.iter().all(|g| g.font == arabic),
            "still the layout from before the fallback"
        );
    }

    /// Each style remembers its own layouts: another size or width is another answer.
    #[test]
    fn remembered_layouts_are_kept_apart_by_size_and_width() {
        let (lib, latin, _, _) = shaping_faces();
        let small = lib.layout(latin, 16.0, "iki kelime").expect("laid out");
        let large = lib.layout(latin, 32.0, "iki kelime").expect("laid out");
        assert!(large.width > small.width * 1.5);
        let word = lib.layout(latin, 32.0, "kelime").expect("laid out").width;
        let wrapped = lib
            .layout_wrapped(latin, 32.0, "iki kelime", Some(word + 2.0))
            .expect("laid out");
        assert_eq!((large.lines, wrapped.lines), (1, 2));
    }

    /// A string a frame must not grow the memory without bound.
    #[test]
    fn remembered_layouts_stay_bounded() {
        let (lib, latin, _, _) = shaping_faces();
        for i in 0..RECENT_LAYOUTS * 3 {
            let _ = lib.layout(latin, 16.0, &i.to_string());
        }
        let recent = lib.recent.lock().expect("not poisoned");
        assert!(recent.values().all(|m| m.len() <= RECENT_LAYOUTS));
    }

    /// A character the text's face lacks is drawn from the first fallback that has it, at the
    /// pen position the text's own advance gives; the text's own characters stay its own; with no
    /// chain nothing changes; unknown and repeated ids do not join the chain.
    #[test]
    fn a_missing_character_is_drawn_from_the_fallback_chain() {
        use super::synthetic::{synthetic_face, synthetic_face_drawing, ADVANCE, EM};
        let mut lib = FontLibrary::new();
        let a = lib.load(synthetic_face()).unwrap();
        let b = lib.load(synthetic_face_drawing('B')).unwrap();
        let fonts = |l: &TextLayout| {
            l.glyphs
                .iter()
                .map(|g| (g.font, g.glyph))
                .collect::<Vec<_>>()
        };

        let before = lib.layout(a, 100.0, "AB").unwrap();
        assert_eq!(
            fonts(&before),
            vec![(a, 1)],
            "without a chain the B is the face's missing glyph"
        );

        lib.add_fallback(FontId(99));
        lib.add_fallback(b);
        lib.add_fallback(b);
        assert_eq!(lib.fallbacks(), &[b]);
        let after = lib.layout(a, 100.0, "AB").unwrap();
        assert_eq!(fonts(&after), vec![(a, 1), (b, 1)]);
        let step = f32::from(ADVANCE) / f32::from(EM) * 100.0;
        assert!(
            (after.glyphs[1].x - step).abs() < 1e-3,
            "{}",
            after.glyphs[1].x
        );
        assert_eq!(after.width, before.width, "the same advances either way");
        // The fallback's own face, used directly, does not fall back to itself — and the chain
        // holds nothing else, so its missing `A` stays missing.
        assert_eq!(fonts(&lib.layout(b, 100.0, "AB").unwrap()), vec![(b, 1)]);
    }
    use super::*;

    use super::synthetic::{synthetic_face, ADVANCE, ASCENT, DESCENT, EM, GLYPH_BOX};

    /// The face every test here uses — see [`super::synthetic`] for why it is built rather than
    /// shipped.
    /// A boxed part (`InlineBox`) takes room for its box on each side — margin and inset — so the text after
    /// it moves aside, and its box spans its glyphs and its inset; wrapped across two lines, it is cut in two
    /// with no room at the cut.
    #[test]
    fn a_boxed_part_takes_room_and_is_cut_at_a_line_break() {
        let mut lib = FontLibrary::new();
        let font = lib
            .load(include_bytes!("../../assets/fonts/NotoSans-Regular.ttf").to_vec())
            .expect("Noto Sans");
        let text = "Press Ctrl now";
        let at = text.find("Ctrl").unwrap() as u32;
        let end = at + 4;
        let plain = lib.layout_styled(font, 20.0, text, None, &[]).unwrap();
        let runs = [
            StyleRun::new(at, font, 20.0).boxed(2.0, 7.0),
            StyleRun::new(end, font, 20.0),
        ];
        let boxed = lib.layout_styled(font, 20.0, text, None, &runs).unwrap();
        assert!(
            (boxed.width - plain.width - 18.0).abs() < 0.01,
            "{} → {}",
            plain.width,
            boxed.width
        );
        assert_eq!(boxed.boxes.len(), 1);
        let b = boxed.boxes[0];
        let pre = lib
            .layout_styled(font, 20.0, "Press ", None, &[])
            .unwrap()
            .width;
        let ctrl = lib
            .layout_styled(font, 20.0, "Ctrl", None, &[])
            .unwrap()
            .width;
        assert!(
            (b.x0 - (pre + 2.0)).abs() < 0.01 && (b.x1 - b.x0 - (ctrl + 14.0)).abs() < 0.01,
            "{b:?}"
        );
        // (down from the text's top, as the glyphs: the face's ascent above the baseline, its descent below)
        let base = boxed.glyphs[0].y;
        assert!(b.top < base && b.bottom > base && b.start == at, "{b:?}");
        // the glyphs after it moved by the whole room
        let first_after = |l: &TextLayout| l.glyphs.iter().find(|g| g.cluster > end).unwrap().x;
        assert!((first_after(&boxed) - first_after(&plain) - 18.0).abs() < 0.01);

        // a part that wraps: two pieces, the room only at its outer ends
        let long = "aa bbbb cccc dd";
        let (s, e) = (
            long.find("bbbb").unwrap() as u32,
            long.find(" dd").unwrap() as u32,
        );
        let runs = [
            StyleRun::new(s, font, 20.0).boxed(0.0, 10.0),
            StyleRun::new(e, font, 20.0),
        ];
        let w = lib
            .layout_styled(font, 20.0, "aa bbbb", None, &[])
            .unwrap()
            .width
            + 12.0;
        let wrapped = lib.layout_styled(font, 20.0, long, Some(w), &runs).unwrap();
        assert!(
            wrapped.lines >= 2 && wrapped.boxes.len() == 2,
            "{:?}",
            wrapped.boxes
        );
        let (b0, b1) = (wrapped.boxes[0], wrapped.boxes[1]);
        let bbbb = lib
            .layout_styled(font, 20.0, "bbbb", None, &[])
            .unwrap()
            .width;
        let cccc = lib
            .layout_styled(font, 20.0, "cccc", None, &[])
            .unwrap()
            .width;
        assert!(
            (b0.x1 - b0.x0 - (10.0 + bbbb)).abs() < 1.0,
            "first piece: inset on the left only: {b0:?}"
        );
        assert!(
            (b1.x0).abs() < 0.01 && (b1.x1 - (cccc + 10.0)).abs() < 0.01,
            "second piece starts the line, inset on the right: {b1:?}"
        );
    }

    fn library() -> (FontLibrary, FontId) {
        let mut lib = FontLibrary::new();
        let id = lib
            .load(synthetic_face())
            .expect("the synthetic face must parse");
        (lib, id)
    }

    /// One em in pixels, where a font unit is a pixel and every assertion below is arithmetic.
    const PX: f32 = EM as f32;

    /// A caret's place in laid-out text: a character's advance per character (a space's too, and a trailing
    /// one), a `\n` puts the next one at the start of the next line, a wrapped line's first character is at its
    /// start and the space it broke at stays at the end of the line before; the box is the glyphs' height,
    /// centred in a taller set line height.
    #[test]
    fn a_caret_stands_after_the_characters_before_it() {
        let (lib, id) = library();
        let adv = ADVANCE as f32;
        let glyphs = (ASCENT - DESCENT) as f32;
        let stops = |t: &crate::components::Text, wrap: Option<f32>, at: &[usize]| {
            lib.caret_stops(t, wrap, at).unwrap()
        };
        let t = crate::components::Text::screen("AA A ", id, PX, gizmo_math::Vec2::ZERO);
        let s = stops(&t, None, &[0, 2, 3, 5]);
        let xs: Vec<f32> = s.iter().map(|c| c.x).collect();
        for (got, want) in xs.iter().zip([0.0, 2.0 * adv, 3.0 * adv, 5.0 * adv]) {
            assert!((got - want).abs() < 0.5, "{xs:?}");
        }
        assert!(
            s.iter()
                .all(|c| c.line == 0 && c.top.abs() < 0.5 && (c.height - glyphs).abs() < 0.5),
            "{s:?}"
        );
        let t = crate::components::Text::screen("AA\nA", id, PX, gizmo_math::Vec2::ZERO);
        let s = stops(&t, None, &[2, 3, 4]);
        assert_eq!((s[0].line, s[1].line, s[2].line), (0, 1, 1));
        assert!(
            s[1].x.abs() < 0.5 && (s[2].x - adv).abs() < 0.5 && s[1].top > glyphs,
            "{s:?}"
        );
        // ("AA AA" in three advances: the second "AA" wraps)
        let t = crate::components::Text::screen("AA AA", id, PX, gizmo_math::Vec2::ZERO);
        let s = stops(&t, Some(3.5 * adv), &[2, 3, 4]);
        assert_eq!((s[0].line, s[1].line, s[2].line), (0, 1, 1), "{s:?}");
        assert!(s[1].x.abs() < 0.5 && (s[2].x - adv).abs() < 0.5, "{s:?}");
        let t = crate::components::Text::screen("A", id, PX, gizmo_math::Vec2::ZERO)
            .with_line_height(2.0 * glyphs);
        let s = stops(&t, None, &[0]);
        assert!(
            (s[0].top - glyphs / 2.0).abs() < 0.5 && (s[0].height - glyphs).abs() < 0.5,
            "half-leading: {s:?}"
        );
        assert!(
            stops(
                &crate::components::Text::screen("", id, PX, gizmo_math::Vec2::ZERO),
                None,
                &[0]
            )[0]
            .x == 0.0,
            "an empty field"
        );
    }

    #[test]
    fn a_synthetic_font_loads_and_reports_the_metrics_it_was_built_with() {
        let (lib, id) = library();
        let m = lib.metrics(id, PX).expect("metrics for a known id");
        // At a scale of exactly one em, a font unit is a pixel.
        assert!(
            (m.ascent - ASCENT as f32).abs() < 0.5,
            "ascent {} vs {ASCENT}",
            m.ascent
        );
        assert!(
            (m.descent - DESCENT as f32).abs() < 0.5,
            "descent {} vs {DESCENT}",
            m.descent
        );
        assert!(
            m.line_height() > m.ascent,
            "line height must clear the ascent"
        );
    }

    #[test]
    fn an_unknown_id_is_none_rather_than_a_panic() {
        let (lib, _) = library();
        assert!(lib.metrics(FontId(99), 16.0).is_none());
        assert!(lib.layout(FontId(99), 16.0, "x").is_none());
    }

    #[test]
    fn the_pen_advances_by_the_advance_the_font_declares() {
        let (lib, id) = library();
        let one = lib.layout(id, PX, "A").expect("layout");
        let two = lib.layout(id, PX, "AA").expect("layout");
        assert_eq!(one.glyphs.len(), 1);
        assert_eq!(two.glyphs.len(), 2);
        assert!(
            (two.glyphs[1].x - ADVANCE as f32).abs() < 0.5,
            "second glyph at {}",
            two.glyphs[1].x
        );
        assert!(
            (two.width - one.width - ADVANCE as f32).abs() < 0.5,
            "two glyphs are one advance wider than one: {} vs {}",
            two.width,
            one.width
        );
    }

    /// A space advances the pen and produces no glyph to draw.
    ///
    /// Both halves matter. Dropping it from `glyphs` is the contract; forgetting to advance the
    /// pen for it is the bug that contract invites, and it shows up as "A B" rendering as "AB".
    #[test]
    fn a_space_advances_without_producing_a_glyph() {
        let (lib, id) = library();
        let joined = lib.layout(id, PX, "AA").expect("layout");
        let spaced = lib.layout(id, PX, "A A").expect("layout");
        assert_eq!(
            spaced.glyphs.len(),
            2,
            "the space must not be in the draw list"
        );
        assert!(
            spaced.glyphs[1].x > joined.glyphs[1].x + 1.0,
            "the space did not advance the pen: {} vs {}",
            spaced.glyphs[1].x,
            joined.glyphs[1].x
        );
    }

    #[test]
    fn newlines_make_lines_and_the_box_grows_by_one_line_height() {
        let (lib, id) = library();
        let one = lib.layout(id, PX, "A").expect("layout");
        let two = lib.layout(id, PX, "A\nA").expect("layout");
        let m = lib.metrics(id, PX).expect("metrics");
        assert_eq!(one.lines, 1);
        assert_eq!(two.lines, 2);
        assert!((two.height - one.height - m.line_height()).abs() < 0.01);
        assert!(
            (two.glyphs[1].y - two.glyphs[0].y - m.line_height()).abs() < 0.01,
            "the second line's baseline is one line height below the first"
        );
        assert!(
            (two.width - one.width).abs() < 0.01,
            "two identical lines are as wide as one, not twice as wide"
        );
    }

    /// Words wrap at spaces; the box is as wide as the widest line and never wider than the width.
    /// Every advance is 600 px at this size, so each expectation is arithmetic.
    /// **A run has its own size.** Its glyphs are that size, its advances move the pen by that size, the line
    /// is as tall as the run and everything on the line sits on one baseline.
    #[test]
    fn a_run_in_another_size_scales_its_glyphs_and_makes_its_line_taller() {
        let (lib, id) = library();
        let plain = lib.layout(id, 20.0, "AAAA").unwrap();
        let big = lib.layout(id, 40.0, "AA").unwrap();
        let mixed = lib
            .layout_styled(id, 20.0, "AAAA", None, &[StyleRun::new(2, id, 40.0)])
            .unwrap();

        assert_eq!(
            mixed.glyphs.iter().map(|g| g.px).collect::<Vec<_>>(),
            [20.0, 20.0, 40.0, 40.0]
        );
        let half = lib.layout(id, 20.0, "AA").unwrap().width;
        assert_eq!(
            mixed.width,
            half + big.width,
            "each part advances at its own size"
        );
        assert_eq!(
            mixed.glyphs[2].x, half,
            "and the large part starts where the small one ended"
        );
        assert_eq!(
            mixed.height, big.height,
            "the line is as tall as what is tallest on it"
        );
        assert!(mixed.height > plain.height);
        assert!(
            mixed.glyphs.iter().all(|g| g.y == mixed.glyphs[0].y),
            "one baseline: {:?}",
            mixed.glyphs.iter().map(|g| g.y).collect::<Vec<_>>()
        );
        assert_eq!(
            mixed.glyphs[2].y, big.glyphs[0].y,
            "at the large part's ascent"
        );
    }

    /// **CSS's `letter-spacing` and `line-height`.** Spacing is added after every character, the last one
    /// too (a browser's inline box keeps it), so "AAA" with 5 px is 15 px wider and its glyphs step 5 px
    /// further each; a wrap measures with it. A set line height is the line's, the glyphs centred in it:
    /// half of what it adds to the face's ascent and descent above the baseline.
    #[test]
    fn letter_spacing_widens_after_each_character_and_line_height_centres_the_line() {
        use crate::components::Text;
        let (lib, id) = library();
        let plain = lib
            .layout_text(&Text::screen("AAA", id, 20.0, gizmo_math::Vec2::ZERO), None)
            .unwrap();
        let spaced = lib
            .layout_text(
                &Text::screen("AAA", id, 20.0, gizmo_math::Vec2::ZERO).with_letter_spacing(5.0),
                None,
            )
            .unwrap();
        assert_eq!(
            spaced.width,
            plain.width + 15.0,
            "after each of three characters"
        );
        for (i, (a, b)) in plain.glyphs.iter().zip(&spaced.glyphs).enumerate() {
            assert_eq!(b.x, a.x + 5.0 * i as f32, "glyph {i}");
        }
        // "AA AA" wraps between the words once the spacing makes the line too wide.
        let one = lib
            .layout_text(
                &Text::screen("AA AA", id, 20.0, gizmo_math::Vec2::ZERO),
                Some(plain.width * 2.0),
            )
            .unwrap();
        let two = lib
            .layout_text(
                &Text::screen("AA AA", id, 20.0, gizmo_math::Vec2::ZERO).with_letter_spacing(10.0),
                Some(plain.width * 2.0),
            )
            .unwrap();
        assert_eq!(
            (one.lines, two.lines),
            (1, 2),
            "the wrap measures with the spacing"
        );
        // Line height: two lines 30 px apart, the baseline half the leading lower.
        let m = lib.metrics(id, 20.0).unwrap();
        let tall = lib
            .layout_text(
                &Text::screen("A\nA", id, 20.0, gizmo_math::Vec2::ZERO).with_line_height(30.0),
                None,
            )
            .unwrap();
        assert_eq!(tall.height, 60.0);
        let lead = (30.0 - (m.ascent - m.descent)) / 2.0;
        assert!(
            (tall.glyphs[0].y - (lead + m.ascent)).abs() < 1e-4,
            "{} vs {}",
            tall.glyphs[0].y,
            lead + m.ascent
        );
        assert!((tall.glyphs[1].y - tall.glyphs[0].y - 30.0).abs() < 1e-4);
    }

    /// **`max_lines` is CSS's line clamp.** "AA AA AA" wrapped two words a line and clamped to one line is the first
    /// line filled with as much of the rest as fits before "…" (`text-overflow: ellipsis`, cut inside a word, as
    /// Chrome cuts "Türkç…"); clamped to more lines the last stays as it wrapped (`-webkit-line-clamp`); a text that
    /// fits keeps all of itself and no ellipsis.
    #[test]
    fn max_lines_clamps_with_an_ellipsis_filling_the_last_line() {
        use crate::components::Text;
        let (lib, id) = library();
        let adv = lib.layout(id, 20.0, "A").unwrap().width;
        let t =
            Text::screen("AA AA AA", id, 20.0, gizmo_math::Vec2::ZERO).with_max_width(adv * 5.5);
        let free = lib.layout_text(&t, t.max_width).unwrap();
        assert_eq!(free.lines, 2);
        let mut one = t.clone();
        one.max_lines = Some(1);
        let l = lib.layout_text(&one, one.max_width).unwrap();
        assert_eq!(l.lines, 1, "one line");
        assert!(
            l.width <= adv * 5.5 + 1e-3,
            "inside the width: {} vs {}",
            l.width,
            adv * 5.5
        );
        // "AA AA" is 5 advances; with "…" (one more: the synthetic face's fallback advance) it would be 6 > 5.5, so
        // "AA A…" (5): the cut is inside the second word.
        assert_eq!(
            l.glyphs.iter().filter(|g| g.cluster < 5).count(),
            3,
            "AA A, then the ellipsis"
        );
        let mut two = t.clone();
        two.max_lines = Some(2);
        assert_eq!(
            lib.layout_text(&two, two.max_width).unwrap(),
            free,
            "it fits: nothing cut"
        );
        // More than one line (`-webkit-line-clamp`, as Chrome draws it): the last line stays as it wrapped, then
        // "…" — "AAAA…", not "AAAA A…" though that would fit too. (The synthetic face draws no "…": the A's count.)
        let t = Text::screen("AAAAAA AAAA AAAA", id, 20.0, gizmo_math::Vec2::ZERO)
            .with_max_width(adv * 7.5);
        assert_eq!(lib.layout_text(&t, t.max_width).unwrap().lines, 3);
        let mut clamp = t.clone();
        clamp.max_lines = Some(2);
        let l = lib.layout_text(&clamp, clamp.max_width).unwrap();
        assert_eq!(l.lines, 2);
        assert_eq!(
            l.glyphs.iter().filter(|g| g.line == 1).count(),
            4,
            "the wrapped line, then the ellipsis"
        );
    }

    /// Each line is as tall as its own tallest thing, and a line below a tall one starts below it.
    #[test]
    fn each_line_takes_the_height_of_what_is_on_it() {
        let (lib, id) = library();
        let small = lib.layout(id, 20.0, "A").unwrap();
        let large = lib.layout(id, 40.0, "A").unwrap();
        let l = lib
            .layout_styled(
                id,
                20.0,
                "A\nAA\nA",
                None,
                &[StyleRun::new(2, id, 40.0), StyleRun::new(5, id, 20.0)],
            )
            .unwrap();
        assert_eq!(l.lines, 3);
        assert_eq!(l.height, small.height * 2.0 + large.height);
        let ys: Vec<f32> = l.glyphs.iter().map(|g| g.y).collect();
        assert_eq!(ys[0], small.glyphs[0].y);
        assert_eq!(
            ys[1],
            small.height + large.glyphs[0].y,
            "below the first line, at its own ascent"
        );
        assert_eq!(ys[3], small.height + large.height + small.glyphs[0].y);
    }

    /// Wrapping measures a run at its own size: what fits at 20 px does not at 40.
    #[test]
    fn wrapping_measures_a_run_at_its_size() {
        let (lib, id) = library();
        let word = lib.layout(id, 20.0, "AAAA").unwrap().width;
        let max = Some(word * 2.5);
        assert_eq!(
            lib.layout_wrapped(id, 20.0, "AAAA AAAA", max)
                .unwrap()
                .lines,
            1
        );
        let styled = lib
            .layout_styled(id, 20.0, "AAAA AAAA", max, &[StyleRun::new(5, id, 40.0)])
            .unwrap();
        assert_eq!(styled.lines, 2, "the second word is twice as wide");

        // In a later paragraph too: the offset a candidate is measured at counts from the whole text.
        let later = lib
            .layout_styled(
                id,
                20.0,
                "AA\nAAAA AAAA",
                max,
                &[StyleRun::new(8, id, 40.0)],
            )
            .unwrap();
        assert_eq!(later.lines, 3, "the large word goes to a line of its own");
    }

    /// **A run has its own face,** and its own face's fallbacks work from it: the em of a fallback is matched
    /// to the run's face, not the text's.
    #[test]
    fn a_run_in_another_face_draws_from_it() {
        let mut lib = FontLibrary::new();
        let latin = lib
            .load(include_bytes!("../../assets/fonts/NotoSans-Regular.ttf").to_vec())
            .unwrap();
        let thai = lib
            .load(include_bytes!("fixtures/noto-sans-thai-subset.ttf").to_vec())
            .unwrap();
        let l = lib
            .layout_styled(latin, 24.0, "aฤ", None, &[StyleRun::new(1, thai, 24.0)])
            .unwrap();
        assert_eq!(
            l.glyphs.iter().map(|g| g.font).collect::<Vec<_>>(),
            [latin, thai]
        );
    }

    /// A run that cannot apply does nothing rather than panic: past the end, inside a character, out of order,
    /// or naming a face that was never loaded.
    #[test]
    fn a_bad_run_is_ignored() {
        let (lib, id) = library();
        let plain = lib.layout(id, 20.0, "AöB").unwrap();
        for bad in [
            StyleRun::new(99, id, 40.0),
            StyleRun::new(2, id, 40.0), // inside `ö`
        ] {
            assert_eq!(
                lib.layout_styled(id, 20.0, "AöB", None, &[bad]).unwrap(),
                plain,
                "{bad:?}"
            );
        }
        let out_of_order = [StyleRun::new(3, id, 40.0), StyleRun::new(1, id, 80.0)];
        let once = lib
            .layout_styled(id, 20.0, "AöB", None, &out_of_order[..1])
            .unwrap();
        assert_eq!(
            lib.layout_styled(id, 20.0, "AöB", None, &out_of_order)
                .unwrap(),
            once
        );
        let unknown = lib
            .layout_styled(id, 20.0, "AöB", None, &[StyleRun::new(0, FontId(99), 20.0)])
            .unwrap();
        assert_eq!(unknown, plain);
    }

    /// The remembered layout is per set of runs: the same string in another size must not come back as the
    /// old one.
    #[test]
    fn a_remembered_layout_knows_its_runs() {
        let (lib, id) = library();
        let plain = lib.layout(id, 20.0, "ABAB").unwrap();
        let styled = lib
            .layout_styled(id, 20.0, "ABAB", None, &[StyleRun::new(2, id, 40.0)])
            .unwrap();
        assert_ne!(plain, styled);
        assert_eq!(lib.layout(id, 20.0, "ABAB").unwrap(), plain);
    }

    /// **Columns read top to bottom, the first on the right.** Each glyph starts below the last, a column's
    /// glyphs share an `x`, and the box is as wide as the columns and as tall as the longest.
    #[test]
    fn vertical_text_runs_down_in_columns_from_the_right() {
        let (lib, id) = library();
        let line_height = lib.layout(id, 20.0, "A").unwrap().height;
        let l = lib.layout_vertical(id, 20.0, "AAA\nA", None, &[]).unwrap();
        assert_eq!(l.lines, 2);
        assert!(
            (l.width - 2.0 * line_height).abs() < 1e-3,
            "{} against {line_height}",
            l.width
        );
        let (first, second): (Vec<&PositionedGlyph>, Vec<&PositionedGlyph>) =
            l.glyphs.iter().partition(|g| g.line == 0);
        assert_eq!((first.len(), second.len()), (3, 1));
        assert!(
            first.windows(2).all(|p| p[1].y > p[0].y),
            "down the column: {first:?}"
        );
        assert!(first.iter().all(|g| g.x == first[0].x), "one column");
        assert!(
            second[0].x < first[0].x,
            "the second column is to the left of the first"
        );
        assert!(
            l.height > 0.0 && first[2].y < l.height,
            "the box holds the longest column"
        );

        // Nothing moves a column along the box: there is no line shorter than it.
        let mut aligned = l.clone();
        aligned.align(1.0);
        assert_eq!(aligned, l);
    }

    /// **Latin lies on its side in a column, unless asked to stand.** Lying down it advances by its width, on a
    /// baseline left of the column's middle; standing, by the height a vertical run gives it, on the middle.
    #[test]
    fn latin_lies_on_its_side_in_a_column() {
        let (lib, id) = library();
        let across = lib.layout(id, 20.0, "AA").unwrap();
        let lying = lib.layout_vertical(id, 20.0, "AA", None, &[]).unwrap();
        let standing = lib
            .layout_vertical_upright(id, 20.0, "AA", None, &[])
            .unwrap();
        assert!(lying.glyphs.iter().all(|g| g.sideways));
        assert!(standing.glyphs.iter().all(|g| !g.sideways));
        assert!(
            across.glyphs.iter().all(|g| !g.sideways),
            "only a column turns anything"
        );
        let lying_step = lying.glyphs[1].y - lying.glyphs[0].y;
        let across_step = across.glyphs[1].x - across.glyphs[0].x;
        assert!(
            (lying_step - across_step).abs() < 1e-3,
            "it advances by its width: {lying_step} and {across_step}"
        );
        assert!((lying.height - across.width).abs() < 1e-3);
        assert!(
            lying.glyphs[0].x < lying.width / 2.0,
            "the baseline is left of the middle, for its ascender to reach right"
        );
        assert_ne!(lying, standing, "and a remembered layout knows which it is");
    }

    /// What stands and what lies down, by the characters a column mixes.
    #[test]
    fn han_kana_and_hangul_stand_and_latin_lies_down() {
        use shape::stands_upright_in_a_column as stands;
        for c in ['中', 'あ', 'ア', '한', '。', '「', 'Ａ', '１', '😀'] {
            assert!(stands(c), "{c}");
        }
        for c in ['A', 'z', '1', 'ş', 'я', 'ا', ' '] {
            assert!(!stands(c), "{c}");
        }
    }

    /// `max_height` breaks a column the way a width breaks a line, and a remembered layout knows which it is.
    #[test]
    fn a_column_breaks_at_its_height() {
        let (lib, id) = library();
        let long = lib.layout_vertical(id, 20.0, "AAAA", None, &[]).unwrap();
        let broken = lib
            .layout_vertical(id, 20.0, "AAAA", Some(long.height * 0.6), &[])
            .unwrap();
        assert_eq!(broken.lines, 2);
        assert!(broken.height <= long.height * 0.6 + 1e-3);
        assert_ne!(lib.layout(id, 20.0, "AAAA").unwrap(), long);
    }

    /// Where a line may break, for each of the things a space does not mark. Spaces and hyphens in Latin;
    /// between ideographs, but a closing mark stays with what it closes; and between Thai words, which
    /// nothing separates.
    #[test]
    fn lines_may_break_where_each_script_allows() {
        assert_eq!(break_opportunities("foo bar-baz"), [4, 8, 11]);

        let cjk = "你好世界。再见";
        let breaks = break_opportunities(cjk);
        assert!(
            breaks.contains(&3) && breaks.contains(&6),
            "between ideographs: {breaks:?}"
        );
        assert!(
            !breaks.contains(&12),
            "a line must not start with the full stop: {breaks:?}"
        );
        assert_eq!(breaks.last(), Some(&cjk.len()));

        // `สวัสดี` then `ครับ`, three bytes a letter, with no mark between them but the words themselves.
        let thai = "สวัสดีครับ";
        let breaks = break_opportunities(thai);
        assert!(breaks.contains(&18), "between the two words: {breaks:?}");
        // The model may also break a word at a syllable, as Thai allows, but never inside one: `สวั` is one.
        assert!(
            !breaks.contains(&3) && !breaks.contains(&6),
            "inside a syllable: {breaks:?}"
        );
    }

    /// Wrapping uses those: at every width, no line of Chinese starts with a closing mark, none of Thai
    /// starts inside a word while the word still fits, and the text survives whole.
    #[test]
    fn a_width_wraps_chinese_and_thai_where_they_may_break() {
        let mut lib = FontLibrary::new();
        let latin = lib
            .load(include_bytes!("../../assets/fonts/NotoSans-Regular.ttf").to_vec())
            .unwrap();
        let styles = Styles::single(Faces::new(&lib, latin).unwrap(), 24.0);
        let cjk = "你好世界。再见你好世界。再见";
        let whole = measure(&styles, cjk, 0);
        for step in 1..40 {
            let max = whole * step as f32 / 40.0;
            let mut lines = Vec::new();
            wrap_paragraph(&styles, cjk, 0, max, &mut lines);
            assert_eq!(lines.concat(), cjk, "at {max}");
            // A width narrower than one stretch cuts between characters, which is the rule's last resort.
            if max >= measure(&styles, "界。", 0) {
                assert!(
                    lines.iter().all(|l| !l.starts_with('。')),
                    "at {max}: {lines:?}"
                );
            }
            assert!(
                lines
                    .iter()
                    .all(|l| measure(&styles, l, 0) <= max || l.chars().count() == 1),
                "at {max}: {lines:?}"
            );
        }

        let thai = "สวัสดีครับ";
        let first = "สวัสดี";
        let max = measure(&styles, first, 0) + 1.0;
        let mut lines = Vec::new();
        wrap_paragraph(&styles, thai, 0, max, &mut lines);
        assert_eq!(lines, [first, "ครับ"]);
    }

    /// A paragraph of ideographs has a break after every character. Halving finds the line, so wrapping it
    /// measures a handful of candidates per line rather than every one.
    #[test]
    fn a_long_paragraph_of_ideographs_wraps_every_line_full() {
        let mut lib = FontLibrary::new();
        let latin = lib
            .load(include_bytes!("../../assets/fonts/NotoSans-Regular.ttf").to_vec())
            .unwrap();
        let styles = Styles::single(Faces::new(&lib, latin).unwrap(), 16.0);
        let text = "界".repeat(400);
        let one = measure(&styles, "界", 0);
        let mut lines = Vec::new();
        wrap_paragraph(&styles, &text, 0, one * 20.5, &mut lines);
        assert_eq!(lines.len(), 20);
        assert!(
            lines.iter().all(|l| l.chars().count() == 20),
            "a line was not filled: {lines:?}"
        );
    }

    #[test]
    fn a_width_wraps_at_spaces_and_drops_the_space_it_breaks_at() {
        let (lib, id) = library();
        let adv = ADVANCE as f32;
        // "AA AA AA" in 2.2 advances: each "AA" fits, "AA AA" (5) does not.
        let w = lib
            .layout_wrapped(id, PX, "AA AA AA", Some(2.2 * adv))
            .expect("layout");
        assert_eq!(w.lines, 3);
        assert!((w.width - 2.0 * adv).abs() < 0.5, "width {}", w.width);
        assert_eq!(w.glyphs.len(), 6);
        assert!(
            w.glyphs.iter().all(|g| g.x < 2.0 * adv),
            "a broken-at space shifted a line start"
        );
        // Wide enough for two words on a line: "AA AA" / "AA".
        let two = lib
            .layout_wrapped(id, PX, "AA AA AA", Some(5.5 * adv))
            .expect("layout");
        assert_eq!(two.lines, 2);
        // No width, or a nonsense one, wraps nothing — the old behaviour.
        for none in [None, Some(0.0), Some(f32::NAN), Some(-5.0)] {
            assert_eq!(
                lib.layout_wrapped(id, PX, "AA AA AA", none)
                    .expect("layout")
                    .lines,
                1
            );
        }
        // `\n` still breaks, and wrapping happens within each paragraph.
        let paras = lib
            .layout_wrapped(id, PX, "AA AA\nAA", Some(2.2 * adv))
            .expect("layout");
        assert_eq!(paras.lines, 3);
    }

    /// One word wider than the width is cut between characters rather than overflowing; a width
    /// narrower than one character still puts one character on each line.
    #[test]
    fn a_word_wider_than_the_width_is_cut_between_characters() {
        let (lib, id) = library();
        let adv = ADVANCE as f32;
        let cut = lib
            .layout_wrapped(id, PX, "AAAAA", Some(2.5 * adv))
            .expect("layout");
        assert_eq!(cut.lines, 3, "AA / AA / A");
        assert!(cut.width <= 2.5 * adv);
        let tiny = lib
            .layout_wrapped(id, PX, "AAA", Some(1.0))
            .expect("layout");
        assert_eq!(
            (tiny.lines, tiny.glyphs.len()),
            (3, 3),
            "one character per line, none lost"
        );
    }

    /// Centred and right-aligned lines sit in the widest line's box; left is what layout gives.
    #[test]
    fn align_moves_each_line_across_the_widest_one() {
        let (lib, id) = library();
        let adv = ADVANCE as f32;
        let base = lib.layout(id, PX, "AAA\nA").expect("layout");
        assert_eq!(base.line_widths.len(), 2);
        assert!(
            (base.line_widths[0] - 3.0 * adv).abs() < 0.5
                && (base.line_widths[1] - adv).abs() < 0.5
        );
        let short_line_x = |l: &TextLayout| l.glyphs.iter().find(|g| g.line == 1).unwrap().x;

        let mut centre = base.clone();
        centre.align(0.5);
        assert!(
            (short_line_x(&centre) - adv).abs() < 0.5,
            "centred: one advance in, got {}",
            short_line_x(&centre)
        );
        let mut right = base.clone();
        right.align(1.0);
        assert!((short_line_x(&right) - 2.0 * adv).abs() < 0.5);
        // The widest line never moves, and neither does the box.
        assert_eq!(right.glyphs[0].x, base.glyphs[0].x);
        assert_eq!((right.width, right.height), (base.width, base.height));
    }

    #[test]
    fn the_empty_string_is_one_empty_line_rather_than_zero() {
        let (lib, id) = library();
        let empty = lib.layout(id, PX, "").expect("layout");
        assert_eq!(empty.lines, 1);
        assert_eq!(empty.width, 0.0);
        assert!(empty.glyphs.is_empty());
        assert!(empty.height > 0.0, "an empty line still occupies a line");
    }

    #[test]
    fn layout_scales_with_the_pixel_size() {
        let (lib, id) = library();
        let small = lib.layout(id, PX / 2.0, "AA").expect("layout");
        let big = lib.layout(id, PX, "AA").expect("layout");
        assert!(
            (big.width - 2.0 * small.width).abs() < 1.0,
            "doubling the size doubles the width: {} vs {}",
            big.width,
            small.width
        );
    }

    /// The shelf packer, exercised without a GPU.
    ///
    /// Every rectangle it hands out is checked against every earlier one for overlap — the
    /// property, not a sample of it.
    #[test]
    fn the_shelf_packer_never_overlaps_two_glyphs() {
        let mut atlas = ShelfPacker::new(64);
        let mut placed: Vec<(u32, u32, u32, u32)> = Vec::new();
        // Sizes chosen to force several shelves and to mix tall with short, which is where a
        // shelf packer goes wrong.
        for i in 0..40u32 {
            let w = 3 + i % 11;
            let h = 2 + (i * 7) % 9;
            let Some((x, y)) = atlas.reserve(w, h) else {
                break;
            };
            assert!(
                x + w <= atlas.size && y + h <= atlas.size,
                "ran off the atlas"
            );
            for &(px, py, pw, ph) in &placed {
                let disjoint = x + w <= px || px + pw <= x || y + h <= py || py + ph <= y;
                assert!(disjoint, "({x},{y},{w},{h}) overlaps ({px},{py},{pw},{ph})");
            }
            placed.push((x, y, w, h));
        }
        assert!(
            placed.len() > 10,
            "only {} rectangles fitted in 64²",
            placed.len()
        );
    }

    /// Below 32 px a glyph is rasterised at its size; from 32 up at a step of a sixteenth of its power of
    /// two, never smaller than asked — a title shrinking from 225 px to 133 passes 5 raster sizes, not 15.
    #[test]
    fn large_glyphs_are_rasterised_at_a_few_sizes() {
        assert_eq!(
            (1..32).map(|p| raster_px(p as f32)).collect::<Vec<_>>(),
            (1..32).collect::<Vec<u32>>()
        );
        assert_eq!(raster_px(15.6), 16);
        assert_eq!(
            [
                raster_px(32.0),
                raster_px(33.0),
                raster_px(63.0),
                raster_px(64.0),
                raster_px(65.0)
            ],
            [32, 34, 64, 64, 68]
        );
        for p in 32..2000u32 {
            let r = raster_px(p as f32);
            assert!(
                r >= p && (r - p) as f32 <= p as f32 / 16.0,
                "{p} px rasterised at {r}"
            );
        }
        let sizes: std::collections::BTreeSet<u32> =
            (133..=225).map(|p| raster_px(p as f32)).collect();
        assert_eq!(sizes.len(), 13, "93 sizes, a raster every 8 px: {sizes:?}");
        let animated: std::collections::BTreeSet<u32> = (133..=151)
            .chain([180, 225])
            .map(|p| raster_px(p as f32))
            .collect();
        assert_eq!(animated.len(), 5, "{animated:?}");
    }

    #[test]
    fn a_glyph_larger_than_the_atlas_is_refused_rather_than_wrapped() {
        let mut atlas = ShelfPacker::new(64);
        assert!(
            atlas.reserve(80, 8).is_none(),
            "a too-wide glyph must not be placed"
        );
        assert!(
            atlas.reserve(8, 80).is_none(),
            "a too-tall glyph must not be placed"
        );
        // …and refusing it must not have disturbed the cursor, so ordinary glyphs still fit.
        assert!(atlas.reserve(8, 8).is_some());
    }

    /// The glyph the synthetic font declares is a box of known size, so the outline the rasteriser
    /// produces can be checked against arithmetic rather than against a picture.
    #[test]
    fn the_synthetic_glyph_outlines_at_the_size_it_declares() {
        let (lib, id) = library();
        let face = lib.face(id).expect("face");
        let scaled = face.as_scaled(PX);
        let outlined = scaled
            .outline_glyph(ab_glyph::Glyph {
                id: face.glyph_id('A'),
                scale: ab_glyph::PxScale::from(PX),
                position: ab_glyph::point(0.0, 0.0),
            })
            .expect("the box glyph has an outline");
        let b = outlined.px_bounds();
        assert!(
            (b.width() - GLYPH_BOX as f32).abs() < 2.0,
            "the box is {} px wide, the font says {GLYPH_BOX}",
            b.width()
        );
        assert!(
            (b.height() - GLYPH_BOX as f32).abs() < 2.0,
            "the box is {} px tall, the font says {GLYPH_BOX}",
            b.height()
        );
    }

    /// A rasterised glyph reaches the atlas texture, where the entry says it is.
    ///
    /// The CPU tests above check what the atlas *claims*; this checks the texture. Both halves are
    /// needed and the second is the one that catches a UV rect divided by the wrong size, a row
    /// pitch that is not the glyph width, or an origin passed in the wrong order — none of which
    /// change any number the CPU side reports.
    ///
    /// The synthetic face's one glyph is a filled box, so the expected image is arithmetic: at
    /// `px` the box is `GLYPH_BOX/EM * px` on a side and every pixel inside it is fully covered.
    #[test]
    fn a_rasterised_glyph_lands_where_the_atlas_says_it_did() {
        let _gpu = crate::test_gpu::gpu_lock();
        let Some((device, queue)) = pollster::block_on(crate::test_gpu::headless_device()) else {
            eprintln!("skipping: no usable GPU adapter");
            return;
        };
        let (lib, id) = library();
        let mut atlas = GlyphAtlas::new(&device, &queue, 64);
        assert!(atlas.is_empty());

        const SIZE: f32 = 32.0;
        let glyph = lib.layout(id, SIZE, "A").expect("layout").glyphs[0].glyph;
        let entry = atlas
            .glyph(&queue, &lib, id, glyph, SIZE)
            .expect("the box glyph rasterises");

        let expected = f32::from(GLYPH_BOX) / f32::from(EM) * SIZE;
        assert!(
            (entry.size[0] - expected).abs() <= 1.0 && (entry.size[1] - expected).abs() <= 1.0,
            "the box is {:?} px, the font's own numbers say {expected}",
            entry.size
        );
        assert_eq!(atlas.len(), 1);

        // A second request must hit the cache: same entry, and nothing new packed. Without this,
        // an atlas that never evicts fills up at the frame rate.
        let again = atlas.glyph(&queue, &lib, id, glyph, SIZE).expect("cached");
        assert_eq!(again, entry, "the second lookup rasterised a second copy");
        assert_eq!(atlas.len(), 1, "the cache did not hold");
        // …and a different size is a different glyph, because the raster is size-specific.
        atlas
            .glyph(&queue, &lib, id, glyph, SIZE * 2.0)
            .expect("a second size");
        assert_eq!(atlas.len(), 2, "two sizes must be two entries");

        let pixels = read_atlas(&device, &queue, &atlas);
        let n = atlas.size() as usize;
        let x0 = (entry.uv[0] * atlas.size() as f32).round() as usize;
        let y0 = (entry.uv[1] * atlas.size() as f32).round() as usize;
        let w = entry.size[0].round() as usize;
        let h = entry.size[1].round() as usize;

        // The interior of a filled box is fully covered. Sampled one pixel in from every edge, so
        // the assertion is about the fill rather than about how the rasteriser antialiases a seam.
        let mut interior_min = 255u8;
        for y in (y0 + 1)..(y0 + h - 1) {
            for x in (x0 + 1)..(x0 + w - 1) {
                interior_min = interior_min.min(pixels[y * n + x]);
            }
        }
        assert!(
            interior_min > 200,
            "the darkest pixel inside the box is {interior_min}; a filled glyph should be opaque"
        );

        // And everything outside the entry is untouched, which is what proves the entry's
        // rectangle is where the upload actually went.
        let mut outside_max = 0u8;
        for y in 0..n {
            for x in 0..n {
                let inside_first = x >= x0 && x < x0 + w && y >= y0 && y < y0 + h;
                // The second size was packed too; skip the whole first shelf rather than model it.
                let on_a_used_shelf = y < y0 + (h.max(2 * h));
                if !inside_first && !on_a_used_shelf {
                    outside_max = outside_max.max(pixels[y * n + x]);
                }
            }
        }
        assert_eq!(
            outside_max, 0,
            "something was written outside every packed glyph"
        );
    }

    /// A glyph rasterised a step up is drawn at the size asked for: its box and offset scaled down, its
    /// texture the step's. And the two sizes share one raster.
    #[test]
    fn a_large_glyph_is_drawn_at_its_size_from_the_steps_raster() {
        let _gpu = crate::test_gpu::gpu_lock();
        let Some((device, queue)) = pollster::block_on(crate::test_gpu::headless_device()) else {
            eprintln!("skipping: no usable GPU adapter");
            return;
        };
        let (lib, id) = library();
        let mut atlas = GlyphAtlas::new(&device, &queue, 256);
        let glyph = lib.layout(id, 40.0, "A").expect("layout").glyphs[0].glyph;
        let step = atlas.glyph(&queue, &lib, id, glyph, 40.0).expect("40 px");
        let asked = atlas.glyph(&queue, &lib, id, glyph, 39.0).expect("39 px");
        assert_eq!(atlas.len(), 1, "39 and 40 px are one raster");
        assert_eq!(asked.uv, step.uv);
        let k = 39.0 / 40.0;
        for i in 0..2 {
            assert!(
                (asked.size[i] - step.size[i] * k).abs() < 1e-4,
                "{asked:?} vs {step:?}"
            );
            assert!(
                (asked.offset[i] - step.offset[i] * k).abs() < 1e-4,
                "{asked:?} vs {step:?}"
            );
        }
    }

    /// An atlas that fills draws nothing more that frame, and starts over at the next: empty, cleared, the
    /// solid patch where it was, and the glyphs it is asked for packed again. It used to stay full, and a
    /// game drew none of its new glyphs for the rest of the session.
    #[test]
    fn a_full_atlas_starts_over() {
        let _gpu = crate::test_gpu::gpu_lock();
        let Some((device, queue)) = pollster::block_on(crate::test_gpu::headless_device()) else {
            eprintln!("skipping: no usable GPU adapter");
            return;
        };
        let (lib, id) = library();
        let mut atlas = GlyphAtlas::new(&device, &queue, 64);
        let solid = atlas.solid_uv();
        let glyph = lib.layout(id, 16.0, "A").expect("layout").glyphs[0].glyph;
        let mut px = 10.0;
        while atlas.glyph(&queue, &lib, id, glyph, px).is_some() {
            px += 1.0;
            assert!(px < 64.0, "a 64 px atlas never filled");
        }
        assert!(atlas.is_full());
        let packed = atlas.len();
        assert!(
            atlas.glyph(&queue, &lib, id, glyph, 10.0).is_some(),
            "what is packed still draws this frame"
        );

        atlas.start_over(&queue);
        assert!(!atlas.is_full());
        assert!(atlas.is_empty());
        assert_eq!(atlas.restarts(), 1);
        assert_eq!(atlas.solid_uv(), solid);
        let pixels = read_atlas(&device, &queue, &atlas);
        let n = atlas.size() as usize;
        assert_eq!(
            pixels[(n / 2) * n + n / 2],
            0,
            "the old glyphs were not cleared"
        );
        let (sx, sy) = (
            (solid[0] * n as f32) as usize,
            (solid[1] * n as f32) as usize,
        );
        assert_eq!(
            pixels[sy * n + sx],
            255,
            "the solid patch was not packed again"
        );

        assert!(
            atlas.glyph(&queue, &lib, id, glyph, px).is_some(),
            "the glyph that did not fit now does"
        );
        assert_eq!(atlas.len(), 1);
        atlas.start_over(&queue);
        assert_eq!(
            (atlas.len(), atlas.restarts()),
            (1, 1),
            "an atlas that is not full is left alone"
        );
        let _ = packed;
    }

    /// The atlas texture as one byte per pixel.
    fn read_atlas(device: &wgpu::Device, queue: &wgpu::Queue, atlas: &GlyphAtlas) -> Vec<u8> {
        let n = atlas.size();
        // `copy_texture_to_buffer` wants rows padded to 256 bytes; the atlas is R8 so a row is
        // `n` bytes and the padding has to be taken back out below.
        let row = n.div_ceil(256) * 256;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("atlas-readback"),
            size: u64::from(row * n),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: atlas.texture(),
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(n),
                },
            },
            wgpu::Extent3d {
                width: n,
                height: n,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(std::iter::once(enc.finish()));
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv().expect("readback channel").expect("readback");
        let padded = slice
            .get_mapped_range()
            .expect("a just-mapped buffer's full range is always valid")
            .to_vec();
        let mut out = Vec::with_capacity((n * n) as usize);
        for y in 0..n as usize {
            let start = y * row as usize;
            out.extend_from_slice(&padded[start..start + n as usize]);
        }
        out
    }
}
