//! A strategy game's minimap as pixels: where on the map a pixel is, and a canvas painted in layers.
//!
//! [`MinimapArea`] maps a rectangle of the ground (world `x`, `z`) onto a `width × height` pixel
//! canvas and back — world to pixel for drawing a unit's icon, pixel or fraction to world for a click.
//! **+X is right and +Z is down**: the canvas's top row is the map's lowest `z`, so north is up when
//! north is −Z (the way a camera looking down −Z sees the ground), and the rows run in the order a
//! [`SightGrid`]'s cells do.
//!
//! [`MinimapCanvas`] is the picture: RGBA8, top row first, straight alpha — the bytes a sprite image
//! takes. A game paints it a few times a second, in layers, each over the last:
//!
//! 1. [`clear`](MinimapCanvas::clear) to the **base** — the ground's colours, given once
//!    ([`set_base`](MinimapCanvas::set_base) from a colour per world point, or
//!    [`set_base_rgba`](MinimapCanvas::set_base_rgba)) and kept;
//! 2. **tints** — who holds a region: [`tint_cells`](MinimapCanvas::tint_cells) from a value a cell
//!    and a palette, or [`tint`](MinimapCanvas::tint) from a colour per world point; a tint's alpha is
//!    how much it covers;
//! 3. the **fog**: [`shade_sight`](MinimapCanvas::shade_sight) darkens what a player has never seen
//!    and dims what is out of sight now, from the same [`SightGrid`] the fog of war draws (or
//!    [`shade`](MinimapCanvas::shade) from any grid of bytes) — the grid's cells need not be the
//!    canvas's pixels;
//! 4. **icons**: [`icon`](MinimapCanvas::icon), a filled square of a colour and a size in pixels at a
//!    world point — small for a unit, bigger for a building;
//! 5. the **camera's view**: [`outline`](MinimapCanvas::outline) of the four ground points the
//!    window's corners look at.
//!
//! A [`MinimapView`] shows a part of the canvas instead of all of it, turned as the game likes — round
//! the player, the way the camera looks up the picture: [`MinimapCanvas::write_view`].
//!
//! No window, no GPU: the facade's `gizmo::rts` minimap widget puts the canvas on the screen and
//! turns clicks on it into world points.
//!
//! **Cheap**: a layer is one pass over the canvas, in runs of pixels over one cell that the compiler
//! widens, with no allocation once the canvas exists. Measured on a 256 × 256 canvas (release, a
//! loaded desktop): clearing to the base 5 µs, tints from a 4 × 4 grid of owners 40 µs, the fog
//! from an 80 × 80 sight grid 45 µs, 600 icons 15 µs — about a tenth of a millisecond, five times a
//! second. `harita --test` measures its whole repaint at ~0.14 ms and the view outline sent with a
//! copy of the picture at ~20 µs.
//!
//! ```
//! use gizmo_math::Vec2;
//! use gizmo_rts::minimap::{CellLayout, MinimapArea, MinimapCanvas};
//! use gizmo_rts::sight::{SightGrid, SightSource};
//!
//! // A 128 m map, centred on the origin, on 128 × 128 pixels.
//! let area = MinimapArea::centred(Vec2::splat(128.0), 128, 128).unwrap();
//! assert_eq!(area.pixel_to_world(Vec2::new(64.0, 64.0)), Vec2::ZERO);
//! let mut canvas = MinimapCanvas::new(area);
//! canvas.set_base(|_| [90, 130, 60, 255]);
//!
//! let mut sight = SightGrid::centred(2.0, 64, 64, 1).unwrap();
//! sight.update(0, [SightSource::new(Vec2::new(-40.0, -40.0), 12.0)]);
//!
//! canvas.clear();
//! // Player 1 holds the east half.
//! let owners: Vec<u8> = (0..4).map(|i| if i % 2 == 1 { 1 } else { 0 }).collect();
//! canvas.tint_cells(CellLayout::new(Vec2::splat(-64.0), 64.0, 2, 2).unwrap(), &owners, &[[0; 4], [200, 40, 40, 90]]);
//! canvas.shade_sight(&sight, 0, [0, 110, 255]);
//! canvas.icon(Vec2::new(-40.0, -40.0), 3, [80, 160, 255, 255]);
//! assert_eq!(canvas.pixel_at_world(Vec2::new(-40.0, -40.0)), Some([80, 160, 255, 255]), "the icon");
//! assert_eq!(canvas.pixel_at_world(Vec2::new(40.0, 40.0)), Some([0, 0, 0, 255]), "never seen: dark");
//! ```

use gizmo_math::Vec2;

use crate::sight::SightGrid;

/// A rectangle of the ground on a `width × height` pixel canvas: the mapping between the two. See the
/// [module docs](self) for which way is up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MinimapArea {
    origin: Vec2,
    size: Vec2,
    width: u32,
    height: u32,
}

impl MinimapArea {
    /// The ground from world `origin` (`x`, `z`: the smallest corner) over `size` metres along X and
    /// Z, on `width × height` pixels. `None` when the size is not finite and above zero on both axes,
    /// the origin is not finite, or the canvas has no pixels.
    #[must_use]
    pub fn new(origin: Vec2, size: Vec2, width: u32, height: u32) -> Option<Self> {
        let ok = origin.is_finite()
            && size.is_finite()
            && size.x > 0.0
            && size.y > 0.0
            && width > 0
            && height > 0;
        ok.then_some(Self {
            origin,
            size,
            width,
            height,
        })
    }

    /// As [`new`](Self::new), centred on the world origin — as `SightGrid::centred` and
    /// `PlacementGrid::centred` are.
    #[must_use]
    pub fn centred(size: Vec2, width: u32, height: u32) -> Option<Self> {
        Self::new(-size * 0.5, size, width, height)
    }

    /// World `(x, z)` of the canvas's top-left corner.
    #[must_use]
    pub fn origin(&self) -> Vec2 {
        self.origin
    }

    /// Metres covered along X and Z.
    #[must_use]
    pub fn size(&self) -> Vec2 {
        self.size
    }

    /// Pixels across.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Pixels down.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The world point at a fraction of the canvas: `(0, 0)` its top-left corner, `(1, 1)` its
    /// bottom-right. What a click on a minimap drawn at any size asks: the pointer's place in the
    /// minimap's rectangle over the rectangle's size. Not clamped.
    #[must_use]
    pub fn fraction_to_world(&self, fraction: Vec2) -> Vec2 {
        self.origin + fraction * self.size
    }

    /// Where a world point is on the canvas, as a fraction of it (see
    /// [`fraction_to_world`](Self::fraction_to_world)). Outside `0..=1` off the map.
    #[must_use]
    pub fn world_to_fraction(&self, at: Vec2) -> Vec2 {
        (at - self.origin) / self.size
    }

    /// The world point at a place on the canvas, in pixels: `(0, 0)` the top-left corner of the
    /// top-left pixel, `(x + 0.5, y + 0.5)` the middle of pixel `(x, y)`. Not clamped.
    #[must_use]
    pub fn pixel_to_world(&self, pixel: Vec2) -> Vec2 {
        self.fraction_to_world(pixel / self.pixels())
    }

    /// Where a world point is on the canvas, in pixels (as [`pixel_to_world`](Self::pixel_to_world)
    /// counts them). Off the canvas for a point off the map.
    #[must_use]
    pub fn world_to_pixel(&self, at: Vec2) -> Vec2 {
        self.world_to_fraction(at) * self.pixels()
    }

    /// The pixel a world point falls in, or `None` off the canvas.
    #[must_use]
    pub fn pixel_of(&self, at: Vec2) -> Option<(u32, u32)> {
        let p = self.world_to_pixel(at).floor();
        let inside =
            p.x >= 0.0 && p.y >= 0.0 && p.x < self.width as f32 && p.y < self.height as f32;
        inside.then_some((p.x as u32, p.y as u32))
    }

    /// The world point in the middle of pixel `(x, y)`.
    #[must_use]
    pub fn pixel_centre(&self, x: u32, y: u32) -> Vec2 {
        self.pixel_to_world(Vec2::new(x as f32 + 0.5, y as f32 + 0.5))
    }

    fn pixels(&self) -> Vec2 {
        Vec2::new(self.width as f32, self.height as f32)
    }
}

/// The part of a minimap that is shown, and which way is up: the ground round a point, turned — a
/// minimap that follows the player and turns with the camera. The canvas stays north up and is painted
/// as ever; this is how its pixels are read ([`MinimapCanvas::write_view`]), into a picture of the
/// canvas's own size, and how a click on that picture is a world point
/// ([`fraction_to_world`](Self::fraction_to_world)).
///
/// ```
/// use gizmo_math::Vec2;
/// use gizmo_rts::minimap::{MinimapArea, MinimapView};
///
/// let area = MinimapArea::centred(Vec2::splat(400.0), 200, 200).unwrap();
/// // 100 m of ground round a player at (30, 10) who looks east (+X).
/// let view = MinimapView::new(Vec2::new(30.0, 10.0), 100.0, Vec2::X).unwrap();
/// // The middle of the picture's top edge is 50 m ahead, its right edge 50 m to the south (+Z).
/// assert!(view.fraction_to_world(&area, Vec2::new(0.5, 0.0)).distance(Vec2::new(80.0, 10.0)) < 1e-3);
/// assert!(view.fraction_to_world(&area, Vec2::new(1.0, 0.5)).distance(Vec2::new(30.0, 60.0)) < 1e-3);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MinimapView {
    centre: Vec2,
    across: f32,
    up: Vec2,
    round: bool,
}

impl MinimapView {
    /// The ground round world `centre` (`x`, `z`), `across` metres from the picture's left edge to its
    /// right, with the world direction `up` (`x`, `z`, of any length) up the picture: `(0, -1)` is
    /// north up, a player's or a camera's heading turns the map with it. `None` when a number is not
    /// finite, `across` is not above zero, or `up` has no direction.
    #[must_use]
    pub fn new(centre: Vec2, across: f32, up: Vec2) -> Option<Self> {
        let up = up.try_normalize()?;
        (centre.is_finite() && across.is_finite() && across > 0.0).then_some(Self {
            centre,
            across,
            up,
            round: false,
        })
    }

    /// Cut to a disc, the largest the picture holds; outside it the picture is clear.
    #[must_use]
    pub fn round(mut self) -> Self {
        self.round = true;
        self
    }

    /// The world point in the middle.
    #[must_use]
    pub fn centre(&self) -> Vec2 {
        self.centre
    }

    /// Metres from the left edge to the right.
    #[must_use]
    pub fn across(&self) -> f32 {
        self.across
    }

    /// The world direction (`x`, `z`) up the picture, one long.
    #[must_use]
    pub fn up(&self) -> Vec2 {
        self.up
    }

    /// Whether it is cut to a disc.
    #[must_use]
    pub fn is_round(&self) -> bool {
        self.round
    }

    /// The world direction to the picture's right.
    fn right(&self) -> Vec2 {
        Vec2::new(-self.up.y, self.up.x)
    }

    /// The world point at a place on the picture, in pixels of `area`'s canvas (as
    /// [`MinimapArea::pixel_to_world`] counts them).
    #[must_use]
    pub fn pixel_to_world(&self, area: &MinimapArea, pixel: Vec2) -> Vec2 {
        let d = (pixel - area.pixels() * 0.5) * (self.across / area.width as f32);
        self.centre + self.right() * d.x - self.up * d.y
    }

    /// Where a world point is on the picture, in pixels. Off the picture for a point out of view.
    #[must_use]
    pub fn world_to_pixel(&self, area: &MinimapArea, at: Vec2) -> Vec2 {
        let d = (at - self.centre) * (area.width as f32 / self.across);
        area.pixels() * 0.5 + Vec2::new(d.dot(self.right()), -d.dot(self.up))
    }

    /// The world point at a fraction of the picture, `(0, 0)` its top-left corner and `(1, 1)` its
    /// bottom-right: what a click on it asks. Off the map where the view reaches past it.
    #[must_use]
    pub fn fraction_to_world(&self, area: &MinimapArea, fraction: Vec2) -> Vec2 {
        self.pixel_to_world(area, fraction * area.pixels())
    }

    /// Whether the picture has anything at a fraction of it: everywhere inside it, or inside the disc
    /// of a [`round`](Self::round) one.
    #[must_use]
    pub fn covers(&self, area: &MinimapArea, fraction: Vec2) -> bool {
        let inside = fraction.cmpge(Vec2::ZERO).all() && fraction.cmplt(Vec2::ONE).all();
        let from_middle = (fraction - 0.5) * area.pixels();
        inside && (!self.round || from_middle.length() <= area.pixels().min_element() * 0.5)
    }
}

/// Where a grid of square cells lies on the ground: cell `(0, 0)`'s corner at world `origin`
/// (`x`, `z`), `width × depth` cells of `cell` metres, one value a cell row by row along X — a
/// [`SightGrid`]'s layout, a `PlacementGrid`'s, or a game's own grid of who owns what.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellLayout {
    origin: Vec2,
    cell: f32,
    width: u32,
    depth: u32,
}

impl CellLayout {
    /// `width × depth` cells of `cell` metres from `origin`. `None` when `cell` is not a finite size
    /// above zero, `origin` is not finite, or there are no cells.
    #[must_use]
    pub fn new(origin: Vec2, cell: f32, width: u32, depth: u32) -> Option<Self> {
        let ok = origin.is_finite() && cell.is_finite() && cell > 0.0 && width > 0 && depth > 0;
        ok.then_some(Self {
            origin,
            cell,
            width,
            depth,
        })
    }

    /// The layout of a sight grid's cells.
    #[must_use]
    pub fn of_sight(sight: &SightGrid) -> Self {
        Self {
            origin: sight.origin(),
            cell: sight.cell(),
            width: sight.width(),
            depth: sight.depth(),
        }
    }

    /// How many cells, so how many values a grid in this layout holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.width as usize * self.depth as usize
    }

    /// Never: a layout has at least one cell.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        false
    }
}

/// Which of a layout's cells the canvas samples (at each pixel's middle): `runs` the canvas's
/// columns in runs over one cell each, `(first, past the last, cell along X)`, and `rows[y]` the cell
/// along Z — `u32::MAX` off the grid. A run is one value, so its pixels go in a loop the compiler can
/// widen.
fn sample(
    area: &MinimapArea,
    layout: &CellLayout,
    runs: &mut Vec<(usize, usize, u32)>,
    rows: &mut Vec<u32>,
) {
    let index = |world: f32, origin: f32, count: u32| {
        let i = ((world - origin) / layout.cell).floor();
        if i >= 0.0 && i < count as f32 {
            i as u32
        } else {
            u32::MAX
        }
    };
    runs.clear();
    for x in 0..area.width {
        let column = index(area.pixel_centre(x, 0).x, layout.origin.x, layout.width);
        match runs.last_mut() {
            Some(run) if run.2 == column => run.1 = x as usize + 1,
            _ => runs.push((x as usize, x as usize + 1, column)),
        }
    }
    rows.clear();
    rows.extend(
        (0..area.height).map(|y| index(area.pixel_centre(0, y).y, layout.origin.y, layout.depth)),
    );
}

/// `x / 255` rounded down, for `x` below 65 536 — without a division.
#[inline]
fn div255(x: u32) -> u32 {
    (x + 1 + (x >> 8)) >> 8
}

/// A colour ready to lay over pixels: each channel times its alpha plus a half (for rounding), the
/// share of the pixel below it kept, and the alpha.
#[derive(Clone, Copy)]
struct Over {
    pre: [u32; 3],
    keep: u32,
    alpha: u8,
    colour: [u8; 4],
}

impl Over {
    #[inline]
    fn new(colour: [u8; 4]) -> Self {
        let a = u32::from(colour[3]);
        Self {
            pre: [0, 1, 2].map(|i| u32::from(colour[i]) * a + 127),
            keep: 255 - a,
            alpha: colour[3],
            colour,
        }
    }

    /// This colour over every pixel of `pixels`. In `u16`, which every sum here fits (at most
    /// 255 × 255 + 127 + 255), so the loop widens to as many lanes as the machine has.
    fn lay_run(&self, pixels: &mut [u8]) {
        match self.alpha {
            0 => {}
            255 => pixels
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .for_each(|px| *px = self.colour),
            a => {
                let div = |x: u16| (x + 1 + (x >> 8)) >> 8;
                let k = self.keep as u16;
                let pre = [
                    self.pre[0] as u16,
                    self.pre[1] as u16,
                    self.pre[2] as u16,
                    127,
                ];
                let lift = [0, 0, 0, u16::from(a)];
                for px in pixels.as_chunks_mut::<4>().0.iter_mut() {
                    for i in 0..4 {
                        px[i] = (lift[i] + div(pre[i] + u16::from(px[i]) * k)) as u8;
                    }
                }
            }
        }
    }

    /// This colour over `dst`, straight alpha.
    #[inline]
    fn lay(&self, dst: &mut [u8]) {
        match self.alpha {
            0 => {}
            255 => dst.copy_from_slice(&self.colour),
            a => {
                let Ok(px) = <&mut [u8; 4]>::try_from(dst) else {
                    return;
                };
                let k = self.keep;
                *px = [
                    div255(self.pre[0] + u32::from(px[0]) * k) as u8,
                    div255(self.pre[1] + u32::from(px[1]) * k) as u8,
                    div255(self.pre[2] + u32::from(px[2]) * k) as u8,
                    (u32::from(a) + div255(u32::from(px[3]) * k + 127)) as u8,
                ];
            }
        }
    }
}

/// `src` over `dst`, straight alpha.
#[inline]
fn blend(dst: &mut [u8], src: [u8; 4]) {
    Over::new(src).lay(dst);
}

/// A line from `from` to `to` (canvas pixels, as [`MinimapArea::world_to_pixel`] gives them) on
/// `rgba`, `width × height`, cut to the canvas first so a corner a kilometre off costs nothing.
fn draw_line(rgba: &mut [u8], width: u32, height: u32, from: Vec2, to: Vec2, colour: [u8; 4]) {
    if !(from.is_finite() && to.is_finite()) {
        return;
    }
    // Liang–Barsky against [0, width) × [0, height), a hair inside so floor() stays on the canvas.
    let (max_x, max_y) = (width as f32 - 1e-3, height as f32 - 1e-3);
    let d = to - from;
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (p, q) in [
        (-d.x, from.x),
        (d.x, max_x - from.x),
        (-d.y, from.y),
        (d.y, max_y - from.y),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                t0 = t0.max(r);
            } else {
                t1 = t1.min(r);
            }
            if t0 > t1 {
                return;
            }
        }
    }
    let (a, b) = (from + d * t0, from + d * t1);
    let steps = (b - a).abs().max_element().ceil().max(1.0) as u32;
    for i in 0..=steps {
        let p = a + (b - a) * (i as f32 / steps as f32);
        let (x, y) = (p.x.clamp(0.0, max_x) as u32, p.y.clamp(0.0, max_y) as u32);
        let at = (y as usize * width as usize + x as usize) * 4;
        blend(&mut rgba[at..at + 4], colour);
    }
}

/// The minimap's picture, painted in layers over a kept base — see the [module docs](self).
#[derive(Clone)]
pub struct MinimapCanvas {
    area: MinimapArea,
    base: Vec<u8>,
    pixels: Vec<u8>,
    /// Scratch, kept so a layer allocates nothing: which cells the columns and rows sample (see
    /// `sample`), and a sight grid's texels.
    runs: Vec<(usize, usize, u32)>,
    rows: Vec<u32>,
    texels: Vec<u8>,
}

/// Its area only: a quarter of a megabyte of pixels is not a debug line.
impl std::fmt::Debug for MinimapCanvas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MinimapCanvas")
            .field("area", &self.area)
            .finish_non_exhaustive()
    }
}

impl MinimapCanvas {
    /// A canvas over `area`, its base and its pixels opaque black.
    #[must_use]
    pub fn new(area: MinimapArea) -> Self {
        let black: Vec<u8> = [0, 0, 0, 255].repeat(area.width as usize * area.height as usize);
        Self {
            area,
            base: black.clone(),
            pixels: black,
            runs: Vec::new(),
            rows: Vec::new(),
            texels: Vec::new(),
        }
    }

    /// The ground it shows and its size in pixels.
    #[must_use]
    pub fn area(&self) -> &MinimapArea {
        &self.area
    }

    /// Sets the base to `colour` of the world point in the middle of each pixel — the ground's
    /// colours, worked out once (from the terrain's paint, its heights, water) and kept for every
    /// [`clear`](Self::clear).
    pub fn set_base(&mut self, mut colour: impl FnMut(Vec2) -> [u8; 4]) {
        let area = self.area;
        for (i, px) in self.base.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (
                (i % area.width as usize) as u32,
                (i / area.width as usize) as u32,
            );
            px.copy_from_slice(&colour(area.pixel_centre(x, y)));
        }
    }

    /// Sets the base to the game's own picture: RGBA8, top row first, as many bytes as the canvas
    /// has. Returns `false`, and keeps the base it had, when the length is wrong.
    pub fn set_base_rgba(&mut self, rgba: &[u8]) -> bool {
        if rgba.len() != self.base.len() {
            return false;
        }
        self.base.copy_from_slice(rgba);
        true
    }

    /// The kept base.
    #[must_use]
    pub fn base(&self) -> &[u8] {
        &self.base
    }

    /// Starts a new picture: every pixel back to the base.
    pub fn clear(&mut self) {
        self.pixels.copy_from_slice(&self.base);
    }

    /// Lays `colour` of the world point in the middle of each pixel over it, by its alpha: `0`
    /// leaves the pixel, `255` covers it. A region's owner as a light wash, say, worked out from the
    /// game's own idea of a region.
    pub fn tint(&mut self, mut colour: impl FnMut(Vec2) -> [u8; 4]) {
        let area = self.area;
        for (i, px) in self.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (
                (i % area.width as usize) as u32,
                (i / area.width as usize) as u32,
            );
            blend(px, colour(area.pixel_centre(x, y)));
        }
    }

    /// Lays a colour over each pixel by the cell of `layout` under it: `cells` one value a cell (row
    /// by row along X), `palette[value]` the colour laid, by its alpha. A value past the palette, a
    /// pixel off the grid, and a `cells` of the wrong length lay nothing. Who owns each region,
    /// with `palette[0]` clear for "nobody".
    pub fn tint_cells(&mut self, layout: CellLayout, cells: &[u8], palette: &[[u8; 4]]) {
        if cells.len() != layout.len() {
            return;
        }
        sample(&self.area, &layout, &mut self.runs, &mut self.rows);
        let prepared: Vec<Over> = palette.iter().map(|&c| Over::new(c)).collect();
        let width = self.area.width as usize;
        for (y, &row) in self.rows.iter().enumerate() {
            if row == u32::MAX {
                continue;
            }
            let line = &cells[row as usize * layout.width as usize..][..layout.width as usize];
            let out = &mut self.pixels[y * width * 4..][..width * 4];
            for &(from, to, column) in &self.runs {
                if column == u32::MAX {
                    continue;
                }
                if let Some(over) = prepared.get(usize::from(line[column as usize])) {
                    over.lay_run(&mut out[from * 4..to * 4]);
                }
            }
        }
    }

    /// Scales each pixel's colour by the byte of `layout`'s cell under it over 255 — `255` leaves it,
    /// `0` makes it black — and by `outside` off the grid. Alpha is left alone. `texels` one byte a
    /// cell, row by row along X; of the wrong length, nothing is done.
    pub fn shade(&mut self, layout: CellLayout, texels: &[u8], outside: u8) {
        if texels.len() != layout.len() {
            return;
        }
        sample(&self.area, &layout, &mut self.runs, &mut self.rows);
        shade_rows(
            &mut self.pixels,
            self.area.width as usize,
            &self.runs,
            &self.rows,
            layout.width as usize,
            texels,
            outside,
        );
    }

    /// The fog: [`shade`](Self::shade) by what `player` knows in `sight` — each cell's colour scaled
    /// by `shades[0]` where never seen, `shades[1]` where seen before, `shades[2]` where in sight
    /// (`[0, 110, 255]`: dark, dimmed, as is) — and by `shades[0]` off the grid. The same bytes
    /// `SightGrid::write_texels` gives the fog of war.
    ///
    /// # Panics
    /// If `player` is not below [`SightGrid::players`].
    pub fn shade_sight(&mut self, sight: &SightGrid, player: usize, shades: [u8; 3]) {
        sight.write_texels(player, shades, &mut self.texels);
        let layout = CellLayout::of_sight(sight);
        sample(&self.area, &layout, &mut self.runs, &mut self.rows);
        shade_rows(
            &mut self.pixels,
            self.area.width as usize,
            &self.runs,
            &self.rows,
            layout.width as usize,
            &self.texels,
            shades[0],
        );
    }

    /// A filled square `size` pixels across, centred on world point `at`, laid over by `colour`'s
    /// alpha — a unit (2 or 3 pixels) or a building (5 or more). Whatever of it is off the canvas is
    /// left out; `size` 0 draws nothing.
    pub fn icon(&mut self, at: Vec2, size: u32, colour: [u8; 4]) {
        let p = self.area.world_to_pixel(at);
        if size == 0 || !p.is_finite() {
            return;
        }
        let half = size as f32 * 0.5;
        let (left, top) = ((p.x - half).round(), (p.y - half).round());
        let (w, h) = (self.area.width as f32, self.area.height as f32);
        let (x0, y0) = (left.clamp(0.0, w) as usize, top.clamp(0.0, h) as usize);
        let (x1, y1) = (
            (left + size as f32).clamp(0.0, w) as usize,
            (top + size as f32).clamp(0.0, h) as usize,
        );
        let (width, over) = (self.area.width as usize, Over::new(colour));
        for y in y0..y1 {
            for px in self.pixels[(y * width + x0) * 4..(y * width + x1) * 4]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
            {
                over.lay(px);
            }
        }
    }

    /// A one-pixel line between two world points, cut to the canvas.
    pub fn line(&mut self, from: Vec2, to: Vec2, colour: [u8; 4]) {
        let (a, b) = (self.area.world_to_pixel(from), self.area.world_to_pixel(to));
        draw_line(
            &mut self.pixels,
            self.area.width,
            self.area.height,
            a,
            b,
            colour,
        );
    }

    /// The four sides of a quadrilateral of world points, in order — the ground the camera's window
    /// corners look at.
    pub fn outline(&mut self, corners: [Vec2; 4], colour: [u8; 4]) {
        for i in 0..4 {
            self.line(corners[i], corners[(i + 1) % 4], colour);
        }
    }

    /// The pixels as they are now, with [`outline`](Self::outline) of `corners` drawn into the copy
    /// written to `out` and the canvas itself left as it was: a picture painted a few times a second,
    /// with a view outline that follows the camera every frame.
    pub fn write_with_outline(&self, corners: [Vec2; 4], colour: [u8; 4], out: &mut Vec<u8>) {
        out.clear();
        out.extend_from_slice(&self.pixels);
        let pixel = corners.map(|c| self.area.world_to_pixel(c));
        for i in 0..4 {
            draw_line(
                out,
                self.area.width,
                self.area.height,
                pixel[i],
                pixel[(i + 1) % 4],
                colour,
            );
        }
    }

    /// The picture as `view` shows it, written to `out`: a picture of the canvas's size, each pixel
    /// read from the canvas between its four nearest, clear (alpha 0) where the view reaches past the
    /// map and outside a round view's disc. With an `outline`, its four world corners are joined by
    /// lines in its colour, drawn on the picture and so a pixel wide however far it is zoomed in. The
    /// canvas is left as it was.
    ///
    /// Icons are part of the canvas, so they turn and grow with the ground.
    pub fn write_view(
        &self,
        view: &MinimapView,
        outline: Option<([Vec2; 4], [u8; 4])>,
        out: &mut Vec<u8>,
    ) {
        let area = &self.area;
        let (w, h) = (area.width as usize, area.height as usize);
        out.clear();
        out.resize(w * h * 4, 0);
        // The canvas pixel under the picture's: a step along X and along Y, from the first's middle.
        let source = |p: Vec2| area.world_to_pixel(view.pixel_to_world(area, p));
        let first = source(Vec2::splat(0.5));
        let along = source(Vec2::new(1.5, 0.5)) - first;
        let down = source(Vec2::new(0.5, 1.5)) - first;
        let size = area.pixels();
        let (texels, _) = self.pixels.as_chunks::<4>();
        // Two channels at a time in one number, 16 bits apart: `a` to `b` by `f` 256ths.
        const PAIR: u32 = 0x00ff_00ff;
        let mix = |a: u32, b: u32, f: u32| {
            let low = ((a & PAIR) * (256 - f) + (b & PAIR) * f) >> 8;
            let high = ((a >> 8) & PAIR) * (256 - f) + ((b >> 8) & PAIR) * f;
            (low & PAIR) | (high & !PAIR)
        };
        let radius = size.min_element() * 0.5;
        let step = [along.x, along.y].map(|v| (f64::from(v) * 65_536.0) as i64);
        let limit = [w, h].map(|n| (n as i64) << 16);
        for (y, row) in out.chunks_exact_mut(w * 4).enumerate() {
            // The columns the picture has: all of them, or the disc's, its soft edge with it.
            let (from, to) = if view.round {
                let dy = y as f32 + 0.5 - size.y * 0.5;
                let half = ((radius + 1.0).powi(2) - dy * dy).max(0.0).sqrt();
                let middle = size.x * 0.5;
                (
                    (middle - half) as usize,
                    ((middle + half) as usize + 1).min(w),
                )
            } else {
                (0, w)
            };
            // In 65 536ths of a canvas pixel, stepped in whole numbers along the row.
            let fixed = |p: Vec2| [p.x, p.y].map(|v| (f64::from(v) * 65_536.0) as i64);
            let [mut px, mut py] = fixed(first + down * y as f32 + along * from as f32);
            for pixel in &mut row.as_chunks_mut::<4>().0[from..to] {
                let (x, y) = (px, py);
                (px, py) = (px.saturating_add(step[0]), py.saturating_add(step[1]));
                if x < 0 || y < 0 || x >= limit[0] || y >= limit[1] {
                    continue;
                }
                // From the first pixel's middle.
                let (x, y) = ((x - 32_768).max(0) as usize, (y - 32_768).max(0) as usize);
                let (column, line) = (x >> 16, y >> 16);
                let (fx, fy) = ((x >> 8 & 255) as u32, (y >> 8 & 255) as u32);
                let right = usize::from(column + 1 < w);
                let above = &texels[line * w..][..w];
                let below = if line + 1 < h {
                    &texels[(line + 1) * w..][..w]
                } else {
                    above
                };
                let read = |line: &[[u8; 4]]| {
                    let [a, b] = [line[column], line[column + right]];
                    mix(u32::from_le_bytes(a), u32::from_le_bytes(b), fx)
                };
                *pixel = mix(read(above), read(below), fy).to_le_bytes();
            }
        }
        if let Some((corners, colour)) = outline {
            let pixel = corners.map(|c| view.world_to_pixel(area, c));
            for i in 0..4 {
                let (from, to) = (pixel[i], pixel[(i + 1) % 4]);
                draw_line(out, area.width, area.height, from, to, colour);
            }
        }
        if view.round {
            for (y, row) in out.chunks_exact_mut(w * 4).enumerate() {
                let dy = y as f32 + 0.5 - size.y * 0.5;
                let row = row.as_chunks_mut::<4>().0;
                let mut soften = |columns: std::ops::Range<usize>| {
                    for x in columns {
                        let from = Vec2::new(x as f32 + 0.5 - size.x * 0.5, dy);
                        let share = (radius - from.length() + 0.5).clamp(0.0, 1.0);
                        let alpha = &mut row[x][3];
                        *alpha = (f32::from(*alpha) * share).round() as u8;
                    }
                };
                // The columns whole inside the disc, a pixel short of its edge, are as they are.
                let within = (radius - 1.0).max(0.0).powi(2) - dy * dy;
                let half = within.max(0.0).sqrt();
                let middle = size.x * 0.5;
                let (from, to) = if within > 0.0 {
                    ((middle - half).ceil() as usize, (middle + half) as usize)
                } else {
                    (w, w)
                };
                soften(0..from.min(w));
                soften(to.max(from).min(w)..w);
            }
        }
    }

    /// The picture: RGBA8, top row first, `width × height × 4` bytes.
    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// The picture, to draw into directly — what the layers do not cover.
    #[must_use]
    pub fn pixels_mut(&mut self) -> &mut [u8] {
        &mut self.pixels
    }

    /// Pixel `(x, y)`, or `None` off the canvas.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        (x < self.area.width && y < self.area.height).then(|| {
            let at = (y as usize * self.area.width as usize + x as usize) * 4;
            [
                self.pixels[at],
                self.pixels[at + 1],
                self.pixels[at + 2],
                self.pixels[at + 3],
            ]
        })
    }

    /// The pixel a world point falls in, or `None` off the canvas.
    #[must_use]
    pub fn pixel_at_world(&self, at: Vec2) -> Option<[u8; 4]> {
        let (x, y) = self.area.pixel_of(at)?;
        self.pixel(x, y)
    }
}

/// [`MinimapCanvas::shade`]'s pass, over sampled columns and rows.
fn shade_rows(
    pixels: &mut [u8],
    width: usize,
    runs: &[(usize, usize, u32)],
    rows: &[u32],
    cells_across: usize,
    texels: &[u8],
    outside: u8,
) {
    // In `u16`, as `Over::lay_run`: c × t + 127 + 255 fits.
    let darken = |run: &mut [u8], t: u8| match t {
        255 => {}
        0 => run
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|px| px[..3].fill(0)),
        t => {
            let t = u16::from(t);
            for px in run.as_chunks_mut::<4>().0.iter_mut() {
                for c in &mut px[..3] {
                    let x = u16::from(*c) * t + 127;
                    *c = ((x + 1 + (x >> 8)) >> 8) as u8;
                }
            }
        }
    };
    for (y, &row) in rows.iter().enumerate() {
        let out = &mut pixels[y * width * 4..][..width * 4];
        if row == u32::MAX {
            darken(out, outside);
            continue;
        }
        let line = &texels[row as usize * cells_across..][..cells_across];
        for &(from, to, column) in runs {
            darken(
                &mut out[from * 4..to * 4],
                if column == u32::MAX {
                    outside
                } else {
                    line[column as usize]
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sight::SightSource;

    /// 100 m × 50 m from (-50, -25), on 200 × 100 pixels: half a metre a pixel.
    fn area() -> MinimapArea {
        MinimapArea::new(Vec2::new(-50.0, -25.0), Vec2::new(100.0, 50.0), 200, 100).unwrap()
    }

    #[test]
    fn world_and_pixels_map_both_ways_with_north_up() {
        let a = area();
        assert_eq!(
            a.fraction_to_world(Vec2::ZERO),
            Vec2::new(-50.0, -25.0),
            "top-left is the smallest x and z"
        );
        assert_eq!(a.fraction_to_world(Vec2::ONE), Vec2::new(50.0, 25.0));
        assert_eq!(
            a.world_to_pixel(Vec2::new(0.0, 0.0)),
            Vec2::new(100.0, 50.0)
        );
        assert_eq!(a.pixel_centre(0, 0), Vec2::new(-49.75, -24.75));
        assert_eq!(a.pixel_of(Vec2::new(-49.9, -24.9)), Some((0, 0)));
        assert_eq!(a.pixel_of(Vec2::new(49.9, 24.9)), Some((199, 99)));
        assert_eq!(
            a.pixel_of(Vec2::new(50.0, 0.0)),
            None,
            "the far edge is off"
        );
        assert_eq!(a.pixel_of(Vec2::new(-60.0, 0.0)), None);
        for p in [
            Vec2::new(3.3, -7.1),
            Vec2::new(-49.0, 24.0),
            Vec2::new(80.0, -90.0),
        ] {
            assert!(
                a.pixel_to_world(a.world_to_pixel(p)).distance(p) < 1e-4,
                "{p:?}"
            );
            assert!(
                a.fraction_to_world(a.world_to_fraction(p)).distance(p) < 1e-4,
                "{p:?}"
            );
        }
        assert!(MinimapArea::new(Vec2::ZERO, Vec2::new(0.0, 1.0), 4, 4).is_none());
        assert!(MinimapArea::new(Vec2::ZERO, Vec2::ONE, 0, 4).is_none());
        assert!(MinimapArea::new(Vec2::NAN, Vec2::ONE, 4, 4).is_none());
        assert_eq!(
            MinimapArea::centred(Vec2::new(100.0, 50.0), 200, 100),
            Some(area())
        );
    }

    #[test]
    fn the_base_is_kept_and_each_clear_starts_from_it() {
        let mut c = MinimapCanvas::new(area());
        assert_eq!(c.pixel(5, 5), Some([0, 0, 0, 255]), "black before a base");
        c.set_base(|p| {
            if p.x < 0.0 {
                [10, 20, 30, 255]
            } else {
                [200, 100, 50, 255]
            }
        });
        c.clear();
        assert_eq!(
            c.pixel_at_world(Vec2::new(-10.0, 0.0)),
            Some([10, 20, 30, 255])
        );
        assert_eq!(
            c.pixel_at_world(Vec2::new(10.0, 0.0)),
            Some([200, 100, 50, 255])
        );
        c.icon(Vec2::new(10.0, 0.0), 4, [255; 4]);
        c.clear();
        assert_eq!(
            c.pixel_at_world(Vec2::new(10.0, 0.0)),
            Some([200, 100, 50, 255]),
            "the icon is gone, the base stays"
        );
        assert!(!c.set_base_rgba(&[1, 2, 3]), "a picture of another size");
        assert!(c.set_base_rgba(&[7; 200 * 100 * 4]));
        c.clear();
        assert_eq!(c.pixel(199, 99), Some([7; 4]));
        assert_eq!(c.pixel(200, 0), None);
    }

    #[test]
    fn tints_lay_their_colour_by_its_alpha() {
        let mut c = MinimapCanvas::new(area());
        c.set_base(|_| [100, 100, 100, 255]);
        c.clear();
        // Two by one cells of 50 m: west owned by 1, east by nobody (0) — and a value past the palette.
        let layout = CellLayout::new(Vec2::new(-50.0, -25.0), 50.0, 2, 1).unwrap();
        c.tint_cells(layout, &[1, 0], &[[0, 0, 0, 0], [255, 0, 0, 128]]);
        assert_eq!(
            c.pixel_at_world(Vec2::new(-20.0, 0.0)),
            Some([178, 50, 50, 255]),
            "half red over grey"
        );
        assert_eq!(
            c.pixel_at_world(Vec2::new(20.0, 0.0)),
            Some([100, 100, 100, 255]),
            "a clear colour lays nothing"
        );
        c.tint_cells(layout, &[9, 9], &[[0; 4]]);
        assert_eq!(
            c.pixel_at_world(Vec2::new(20.0, 0.0)),
            Some([100, 100, 100, 255]),
            "past the palette"
        );
        c.tint_cells(layout, &[1], &[[0; 4], [255, 0, 0, 255]]);
        assert_eq!(
            c.pixel_at_world(Vec2::new(-20.0, 0.0)),
            Some([178, 50, 50, 255]),
            "cells of the wrong length: nothing"
        );
        c.tint(|p| if p.y > 0.0 { [0, 0, 255, 255] } else { [0; 4] });
        assert_eq!(
            c.pixel_at_world(Vec2::new(20.0, 10.0)),
            Some([0, 0, 255, 255])
        );
        assert_eq!(
            c.pixel_at_world(Vec2::new(20.0, -10.0)),
            Some([100, 100, 100, 255])
        );
    }

    /// A grid coarser than the canvas, offset from it and smaller: each pixel takes the cell under
    /// its middle, and off the grid is `outside`.
    #[test]
    fn the_fog_samples_a_grid_of_another_resolution() {
        let mut c = MinimapCanvas::new(area());
        c.set_base(|_| [200, 200, 200, 255]);
        c.clear();
        // 10 × 5 cells of 8 m from (-40, -20): covers x -40..40, z -20..20.
        let layout = CellLayout::new(Vec2::new(-40.0, -20.0), 8.0, 10, 5).unwrap();
        let mut texels = vec![255u8; 50];
        texels[0] = 0; // cell (0, 0): x -40..-32, z -20..-12
        texels[2 * 10 + 5] = 110; // cell (5, 2): x 0..8, z -4..4
        c.shade(layout, &texels, 0);
        assert_eq!(
            c.pixel_at_world(Vec2::new(-36.0, -16.0)),
            Some([0, 0, 0, 255]),
            "unexplored"
        );
        assert_eq!(
            c.pixel_at_world(Vec2::new(4.0, 0.0)),
            Some([86, 86, 86, 255]),
            "explored: 200 × 110 / 255"
        );
        assert_eq!(
            c.pixel_at_world(Vec2::new(20.0, 10.0)),
            Some([200, 200, 200, 255]),
            "visible: as is"
        );
        assert_eq!(
            c.pixel_at_world(Vec2::new(-45.0, 0.0)),
            Some([0, 0, 0, 255]),
            "off the grid: outside"
        );
        assert_eq!(c.pixel_at_world(Vec2::new(0.0, 22.0)), Some([0, 0, 0, 255]));
    }

    #[test]
    fn the_fog_from_a_sight_grid_is_the_fog_of_wars_bytes() {
        let mut sight = SightGrid::new(Vec2::new(-50.0, -25.0), 5.0, 20, 10, 2).unwrap();
        sight.update(0, [SightSource::new(Vec2::new(-30.0, 0.0), 6.0)]);
        sight.update(0, [SightSource::new(Vec2::new(30.0, 0.0), 6.0)]);
        let mut c = MinimapCanvas::new(area());
        c.set_base(|_| [100, 150, 200, 255]);
        c.clear();
        c.shade_sight(&sight, 0, [10, 128, 255]);
        assert_eq!(
            c.pixel_at_world(Vec2::new(30.0, 0.0)),
            Some([100, 150, 200, 255]),
            "in sight"
        );
        assert_eq!(
            c.pixel_at_world(Vec2::new(-30.0, 0.0)),
            Some([50, 75, 100, 255]),
            "seen before"
        );
        assert_eq!(
            c.pixel_at_world(Vec2::new(0.0, 20.0)),
            Some([4, 6, 8, 255]),
            "never seen"
        );
        c.clear();
        c.shade_sight(&sight, 1, [0, 128, 255]);
        assert!(
            c.pixels()
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [0, 0, 0, 255]),
            "player 1 saw nothing"
        );
    }

    #[test]
    fn an_icon_is_a_square_of_its_size_centred_on_its_point_and_cut_at_the_edge() {
        let mut c = MinimapCanvas::new(area());
        let count = |c: &MinimapCanvas| {
            c.pixels()
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[0] == 255)
                .count()
        };
        c.icon(Vec2::new(0.1, 0.1), 3, [255, 0, 0, 255]);
        assert_eq!(count(&c), 9);
        assert_eq!(
            c.pixel(100, 50),
            Some([255, 0, 0, 255]),
            "centred on the point's pixel"
        );
        assert_eq!(
            (c.pixel(99, 49), c.pixel(101, 51)),
            (Some([255, 0, 0, 255]), Some([255, 0, 0, 255]))
        );
        c.clear();
        c.icon(Vec2::new(0.0, 0.0), 2, [255, 0, 0, 255]);
        assert_eq!(count(&c), 4, "an even size about a pixel corner");
        assert_eq!(c.pixel(99, 49), Some([255, 0, 0, 255]));
        assert_eq!(c.pixel(100, 50), Some([255, 0, 0, 255]));
        c.clear();
        c.icon(Vec2::new(-50.0, -25.0), 6, [255, 0, 0, 255]);
        assert_eq!(count(&c), 9, "a corner: a quarter of it on the canvas");
        c.clear();
        c.icon(Vec2::new(500.0, 0.0), 6, [255, 0, 0, 255]);
        c.icon(Vec2::new(f32::NAN, 0.0), 6, [255, 0, 0, 255]);
        c.icon(Vec2::ZERO, 0, [255, 0, 0, 255]);
        assert_eq!(count(&c), 0);
        c.icon(Vec2::ZERO, 1, [255, 0, 0, 0]);
        assert_eq!(count(&c), 0, "clear");
    }

    #[test]
    fn the_view_outline_joins_its_corners_and_is_cut_to_the_canvas() {
        let mut c = MinimapCanvas::new(area());
        let white = [255; 4];
        // A rectangle 20 m × 10 m about the origin: 40 × 20 pixels.
        let corners = [
            Vec2::new(-10.0, -5.0),
            Vec2::new(10.0, -5.0),
            Vec2::new(10.0, 5.0),
            Vec2::new(-10.0, 5.0),
        ];
        let mut out = Vec::new();
        c.write_with_outline(corners, white, &mut out);
        assert!(
            c.pixels()
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [0, 0, 0, 255]),
            "the canvas itself untouched"
        );
        let at = |x: usize, y: usize| out[(y * 200 + x) * 4];
        for (x, y) in [
            (80, 40),
            (100, 40),
            (120, 40),
            (120, 50),
            (100, 60),
            (80, 55),
        ] {
            assert_eq!(at(x, y), 255, "on the outline at ({x}, {y})");
        }
        assert_eq!(at(100, 50), 0, "inside is not filled");
        let lit = out
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] == 255)
            .count();
        assert!(
            (118..=124).contains(&lit),
            "a one-pixel outline round 40 × 20: {lit}"
        );
        // A view reaching far past the map: drawn where it crosses the canvas, cheaply.
        c.outline(
            [
                Vec2::new(-1e6, -1e6),
                Vec2::new(1e6, -1e6),
                Vec2::new(0.0, 0.0),
                Vec2::new(-1e6, 0.0),
            ],
            white,
        );
        assert!(c.pixels().as_chunks::<4>().0.iter().any(|p| p[0] == 255));
        assert_eq!(c.pixel(100, 50), Some(white), "the corner on the map");
        c.clear();
        c.outline(
            [
                Vec2::new(-1e6, 1e6),
                Vec2::new(1e6, 1e6),
                Vec2::new(1e6, 2e6),
                Vec2::new(-1e6, 2e6),
            ],
            white,
        );
        assert!(
            c.pixels()
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [0, 0, 0, 255]),
            "wholly off the map: nothing"
        );
        c.outline([Vec2::NAN; 4], white);
    }

    /// North up, over the whole map, a view is the canvas itself.
    #[test]
    fn a_view_of_the_whole_map_north_up_is_the_canvas() {
        let mut c = MinimapCanvas::new(area());
        c.set_base(|p| [(p.x + 50.0) as u8, (p.y + 25.0) as u8, 7, 255]);
        c.clear();
        let view = MinimapView::new(Vec2::ZERO, 100.0, Vec2::new(0.0, -3.0)).unwrap();
        let mut out = Vec::new();
        c.write_view(&view, None, &mut out);
        assert!(out == c.pixels());
    }

    /// Every way it is turned: what is ahead is up, what is to the right is right, as a player who
    /// looks that way sees the ground; and the icon is where the mapping says, both ways.
    #[test]
    fn a_turned_view_has_ahead_up_and_right_right() {
        let a = area();
        let red = [255, 0, 0, 255];
        for k in 0..16 {
            let angle = k as f32 * std::f32::consts::TAU / 16.0;
            let up = Vec2::from_angle(angle);
            // Facing north (−Z), east (+X) is on the right.
            let right = Vec2::new(-up.y, up.x);
            let centre = Vec2::new(5.0, -3.0);
            let view = MinimapView::new(centre, 40.0, up).unwrap();
            // 40 m on 200 pixels: five pixels a metre.
            for (at, pixel) in [
                (centre + up * 8.0, Vec2::new(100.0, 10.0)),
                (centre + right * 8.0, Vec2::new(140.0, 50.0)),
            ] {
                assert!(
                    view.world_to_pixel(&a, at).distance(pixel) < 1e-3,
                    "{angle}"
                );
                assert!(
                    view.pixel_to_world(&a, pixel).distance(at) < 1e-4,
                    "{angle}"
                );
                let mut c = MinimapCanvas::new(a);
                c.icon(at, 3, red);
                let mut out = Vec::new();
                c.write_view(&view, None, &mut out);
                let i = (pixel.y as usize * 200 + pixel.x as usize) * 4;
                assert_eq!(out[i..i + 4], red, "{angle}: {at}");
            }
        }
    }

    #[test]
    fn a_view_is_clear_off_the_map_and_outside_its_disc() {
        let a = area();
        let c = MinimapCanvas::new(a);
        let alpha = |out: &[u8], x: usize, y: usize| out[(y * 200 + x) * 4 + 3];
        let mut out = Vec::new();
        // The map's north-west corner in the middle: only the south-east quarter has ground.
        let view = MinimapView::new(Vec2::new(-50.0, -25.0), 40.0, Vec2::NEG_Y).unwrap();
        let far = [Vec2::splat(-1e6), Vec2::splat(1e6), Vec2::NAN, Vec2::ZERO];
        c.write_view(&view, Some((far, [0; 4])), &mut out);
        assert_eq!(
            [(50, 25), (150, 25), (50, 75), (150, 75)].map(|(x, y)| alpha(&out, x, y)),
            [0, 0, 0, 255]
        );
        let round = MinimapView::new(Vec2::ZERO, 40.0, Vec2::X).unwrap().round();
        c.write_view(&round, None, &mut out);
        assert_eq!(
            [(100, 50), (100, 1), (148, 50), (152, 50), (51, 1)].map(|(x, y)| alpha(&out, x, y)),
            [255, 255, 255, 0, 0]
        );
        assert!(round.covers(&a, Vec2::splat(0.5)) && !round.covers(&a, Vec2::new(0.1, 0.5)));
        for bad in [
            MinimapView::new(Vec2::NAN, 1.0, Vec2::X),
            MinimapView::new(Vec2::ZERO, 0.0, Vec2::X),
            MinimapView::new(Vec2::ZERO, 1.0, Vec2::ZERO),
        ] {
            assert_eq!(bad, None);
        }
    }

    /// A round view is the square one with each pixel's alpha its share of the disc, at every size.
    #[test]
    fn a_round_view_is_the_square_one_cut_to_a_disc() {
        for (w, h) in [(1, 1), (2, 3), (7, 7), (64, 40), (63, 101)] {
            let area = MinimapArea::centred(Vec2::splat(100.0), w, h).unwrap();
            let mut c = MinimapCanvas::new(area);
            c.set_base(|p| [p.x as u8, p.y as u8, 9, 200]);
            let view = MinimapView::new(Vec2::ZERO, 20.0, Vec2::new(0.6, 0.8)).unwrap();
            let (mut square, mut round) = (Vec::new(), Vec::new());
            c.write_view(&view, None, &mut square);
            c.write_view(&view.round(), None, &mut round);
            let size = Vec2::new(w as f32, h as f32);
            for (i, (a, b)) in square.chunks(4).zip(round.chunks(4)).enumerate() {
                let (x, y) = (i as u32 % w, i as u32 / w);
                let from = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - size * 0.5;
                let share = (size.min_element() * 0.5 - from.length() + 0.5).clamp(0.0, 1.0);
                let alpha = (f32::from(a[3]) * share).round() as u8;
                assert_eq!(b[3], alpha, "{w} x {h}: ({x}, {y})");
                assert!(alpha == 0 || a[..3] == b[..3]);
            }
        }
    }

    /// What a turning minimap costs a frame: `cargo test --release -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement"]
    fn what_a_turned_view_costs() {
        let c = MinimapCanvas::new(MinimapArea::centred(Vec2::splat(256.0), 256, 256).unwrap());
        let view = MinimapView::new(Vec2::ZERO, 120.0, Vec2::new(0.6, 0.8)).unwrap();
        let mut out = Vec::new();
        for (what, view) in [("square", view), ("round", view.round())] {
            let start = std::time::Instant::now();
            for _ in 0..500 {
                c.write_view(std::hint::black_box(&view), None, &mut out);
            }
            println!("{what}: {:?} a frame", start.elapsed() / 500);
        }
    }
}
