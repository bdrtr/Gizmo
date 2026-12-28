use gizmo_core::Entity;
use gizmo_math::{Vec2, Vec4};

use crate::sprite::SpriteImageId;

/// A textured quad the engine draws — in the world on the entity's plane, or on the screen.
///
/// The engine had no 2D path at all until this existed: no sprite, no 2D layering, nothing that
/// could put an image on the screen except an `egui` panel or a textured 3D cube.
/// `docs/CAPABILITY_GAPS.md` §A1.
///
/// The image comes from [`Renderer::load_sprite_image`](crate::Renderer::load_sprite_image) (or
/// its `_file` / `_rgba` siblings), and an id that was never handed out draws nothing rather than
/// a placeholder — the same rule [`Text`](super::Text) keeps for fonts, for the same reason.
///
/// # Where it is drawn
///
/// - [`SpriteSpace::World`]: a quad in the entity's **local XY plane**, `size` world units across,
///   placed by its `GlobalTransform` — so it moves, rotates and scales with the entity, and a 2D
///   game is an orthographic camera looking down `-Z` at a field of these. It does **not** turn to
///   face the camera (that is what a world-space [`Text`](super::Text) does); a sprite seen edge-on
///   is a line, which is what a card in a 3D scene should look like.
/// - [`SpriteSpace::Screen`]: window pixels, top-left origin, over the picture — a HUD.
///
/// # Order
///
/// Within each space, lower [`layer`](Self::layer) is drawn first. World sprites on the same layer
/// are then painted back to front by distance from the camera; screen sprites on the same layer in
/// entity order. World sprites test against the scene's depth and write none: a wall hides a
/// sprite behind it, and sprites never hide each other except by being painted over.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Sprite {
    /// Which loaded image to draw.
    #[serde(skip, default = "unresolved_image")]
    pub image: SpriteImageId,
    /// The quad's size: world units in [`SpriteSpace::World`], pixels in [`SpriteSpace::Screen`].
    pub size: Vec2,
    /// Multiplied into the image. `a` scales its opacity.
    pub color: Vec4,
    /// The part of the image to draw, as `(u0, v0, u1, v1)` with `(0, 0)` the image's top-left.
    ///
    /// The whole image by default; a sub-rectangle is a frame of a sprite sheet —
    /// [`with_frame`](Self::with_frame) computes one for a regular grid.
    pub uv_rect: [f32; 4],
    /// Mirror the image left-to-right.
    pub flip_x: bool,
    /// Mirror the image top-to-bottom.
    pub flip_y: bool,
    /// Which point of the quad sits on the entity's position, as a fraction of its size with
    /// `(0, 0)` the **top-left** and `(1, 1)` the bottom-right — the convention
    /// [`TextAnchor::factors`](super::TextAnchor::factors) uses. `(0.5, 0.5)`, the centre, by
    /// default; `(0.5, 1.0)` stands a character on its feet.
    pub anchor: Vec2,
    /// Draw order within the space: lower first.
    pub layer: i32,
    /// On the entity's plane in the world, or in window pixels.
    pub space: SpriteSpace,
    /// [`image`](Self::image)'s name — its path and sampling — which a scene saves and finds the
    /// image by again. Kept in step with `image` by the renderer (`sprite_sync`). `None` for pixels
    /// loaded without a name, which a scene cannot hold.
    pub image_name: Option<crate::sprite::ImageName>,
    /// Lit by the scene's lights (a world sprite only): its colour times the ambient
    /// ([`SpriteAmbient`](crate::sprite::SpriteAmbient), white unless a game darkens it), plus what each
    /// point, spot and directional light gives the sprite's plane — the same lights, falloff and cone
    /// as a 3D surface's. `false`, the default: drawn in its own colours, as it always was.
    #[serde(default)]
    pub lit: bool,
    /// Turns the quad about its [`anchor`](Self::anchor) by this many radians, **clockwise as seen** —
    /// CSS's `transform: rotate` with `transform-origin` at the anchor. `0`, the default: upright.
    ///
    /// A screen sprite has no other way to turn: a line from one pointer position to another (a
    /// drag's direction arrow) is a sprite `length` wide, anchored at `(0, 0.5)`, turned by
    /// `atan2(dy, dx)`. A world sprite turns in its own plane, after its entity's `Transform`.
    #[serde(default)]
    pub rotation: f32,
    /// How the image fills the quad: stretched over it (the default), repeated across it, or as a
    /// frame whose corners keep their size.
    #[serde(default)]
    pub fill: SpriteFill,
    /// A flat colour painted over the image inside its own outline: `rgb` the colour, `w` how much of
    /// it, from 0 (none, the default) to 1 (a silhouette). The image's transparency stays, and on a
    /// [`lit`](Self::lit) sprite the lights do not dim it.
    ///
    /// This is a hit flash. [`color`](Self::color) cannot make one: it multiplies, so it can turn a
    /// dark texel darker but never white.
    #[serde(default)]
    pub flash: Vec4,
}

/// How a [`Sprite`]'s image fills its quad.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum SpriteFill {
    /// The image, or the part of it [`Sprite::uv_rect`] picks, once over the whole quad.
    #[default]
    Stretch,
    /// The image repeated — a wall of bricks, water, a scrolling background: one quad however many
    /// times it repeats. A part of a sheet repeats as well as a whole image, without its neighbours
    /// showing in the seams.
    Tile {
        /// One repeat's size, in the unit of [`Sprite::size`]. Not positive: nothing is drawn.
        size: Vec2,
        /// How far the pattern is moved right and down, in the same unit; growing with time, it
        /// scrolls. At zero a repeat starts at the quad's top-left corner.
        offset: Vec2,
    },
    /// A frame cut in nine: the corners keep their size, the edges stretch along themselves and the
    /// middle both ways — a panel, a button, a speech bubble at any size.
    Slice {
        /// The frame's thickness in the image, in its pixels: left, top, right, bottom.
        border: [f32; 4],
        /// How large one image pixel of the frame is, in the unit of [`Sprite::size`]. A quad too
        /// small for its frame has the frame scaled down to fit, as CSS's `border-image` does.
        scale: f32,
    },
}

impl Sprite {
    /// A world sprite of an atlas's image: see [`SpriteRenderer::load_atlas`](crate::sprite::SpriteRenderer::load_atlas).
    #[must_use]
    pub fn from_region(region: crate::sprite::SpriteRegion, size: Vec2) -> Self {
        let mut sprite = Self::world(region.image, size);
        sprite.uv_rect = region.uv_rect;
        sprite
    }

    /// A white-tinted world sprite `size` world units across, centred on the entity.
    #[must_use]
    pub fn world(image: SpriteImageId, size: Vec2) -> Self {
        Self {
            image,
            size,
            color: Vec4::ONE,
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            flip_x: false,
            flip_y: false,
            anchor: Vec2::splat(0.5),
            layer: 0,
            space: SpriteSpace::World,
            image_name: None,
            lit: false,
            rotation: 0.0,
            fill: SpriteFill::Stretch,
            flash: Vec4::ZERO,
        }
    }

    /// A screen sprite `size` pixels across with its **top-left** at `position` (window pixels,
    /// origin top-left).
    ///
    /// Top-left rather than centred because that is what a HUD is laid out in, and what
    /// `gizmo-ui`'s `Node` publishes.
    #[must_use]
    pub fn screen(image: SpriteImageId, size: Vec2, position: Vec2) -> Self {
        Self {
            anchor: Vec2::ZERO,
            space: SpriteSpace::Screen { position },
            ..Self::world(image, size)
        }
    }

    /// The same sprite, lit by the scene's lights ([`lit`](Self::lit)).
    #[must_use]
    pub fn lit(mut self) -> Self {
        self.lit = true;
        self
    }

    /// Replaces the tint.
    #[must_use]
    pub fn with_color(mut self, color: Vec4) -> Self {
        self.color = color;
        self
    }

    /// Replaces the anchor — see [`anchor`](Self::anchor).
    #[must_use]
    pub fn with_anchor(mut self, anchor: Vec2) -> Self {
        self.anchor = anchor;
        self
    }

    /// Replaces the turn — see [`rotation`](Self::rotation).
    #[must_use]
    pub fn with_rotation(mut self, radians: f32) -> Self {
        self.rotation = radians;
        self
    }

    /// Repeats the image every `size`, moved by `offset` — see [`SpriteFill::Tile`].
    #[must_use]
    pub fn tiled(mut self, size: Vec2, offset: Vec2) -> Self {
        self.fill = SpriteFill::Tile { size, offset };
        self
    }

    /// Draws the image as a frame with corners that keep their size — see [`SpriteFill::Slice`].
    #[must_use]
    pub fn sliced(mut self, border: [f32; 4], scale: f32) -> Self {
        self.fill = SpriteFill::Slice { border, scale };
        self
    }

    /// Paints a flat colour over the image — see [`flash`](Self::flash).
    #[must_use]
    pub fn with_flash(mut self, flash: Vec4) -> Self {
        self.flash = flash;
        self
    }

    /// Replaces the layer.
    #[must_use]
    pub fn with_layer(mut self, layer: i32) -> Self {
        self.layer = layer;
        self
    }

    /// Replaces the mirroring.
    #[must_use]
    pub fn with_flip(mut self, flip_x: bool, flip_y: bool) -> Self {
        self.flip_x = flip_x;
        self.flip_y = flip_y;
        self
    }

    /// Replaces the image sub-rectangle — see [`uv_rect`](Self::uv_rect).
    #[must_use]
    pub fn with_uv_rect(mut self, uv_rect: [f32; 4]) -> Self {
        self.uv_rect = uv_rect;
        self
    }

    /// Shows frame `index` of a sheet cut into `columns × rows` equal cells, counted left to
    /// right and then top to bottom.
    ///
    /// An index past the last cell wraps, so `frame = tick % count` and `frame = tick` animate the
    /// same way. A sheet with zero columns or rows has no frames and leaves the rectangle alone.
    #[must_use]
    pub fn with_frame(mut self, index: u32, columns: u32, rows: u32) -> Self {
        if let Some(rect) = sheet_frame(index, columns, rows) {
            self.uv_rect = rect;
        }
        self
    }

    /// [`with_frame`](Self::with_frame) for a sheet that is only a part of the image — see
    /// [`set_frame_in`](Self::set_frame_in).
    #[must_use]
    pub fn with_frame_in(mut self, region: [f32; 4], index: u32, columns: u32, rows: u32) -> Self {
        self.set_frame_in(region, index, columns, rows);
        self
    }

    /// Changes the frame in place — what an animation system calls every tick. See
    /// [`with_frame`](Self::with_frame).
    pub fn set_frame(&mut self, index: u32, columns: u32, rows: u32) {
        if let Some(rect) = sheet_frame(index, columns, rows) {
            self.uv_rect = rect;
        }
    }

    /// [`set_frame`](Self::set_frame) for a sheet that is only a **part** of the image — a sheet
    /// packed into an atlas with other images ([`SpriteRegion::uv_rect`](crate::sprite::SpriteRegion::uv_rect)),
    /// or one strip of a larger sheet. The cells are cut from `region`, not from the whole image.
    pub fn set_frame_in(&mut self, region: [f32; 4], index: u32, columns: u32, rows: u32) {
        if let Some(rect) = sheet_frame_in(region, index, columns, rows) {
            self.uv_rect = rect;
        }
    }
}

/// Cell `index` of a `columns × rows` grid laid over `region` of an image (`(u0, v0, u1, v1)`), as
/// a UV rectangle of the image. `None` for an empty grid. The whole image is `[0, 0, 1, 1]`.
#[must_use]
pub fn sheet_frame_in(region: [f32; 4], index: u32, columns: u32, rows: u32) -> Option<[f32; 4]> {
    let [u0, v0, u1, v1] = region;
    let (w, h) = (u1 - u0, v1 - v0);
    sheet_frame(index, columns, rows)
        .map(|[a, b, c, d]| [u0 + a * w, v0 + b * h, u0 + c * w, v0 + d * h])
}

/// Cell `index` of a `columns × rows` grid, as a UV rectangle. `None` for an empty grid.
fn sheet_frame(index: u32, columns: u32, rows: u32) -> Option<[f32; 4]> {
    let count = columns.checked_mul(rows).filter(|&n| n > 0)?;
    let i = index % count;
    let (col, row) = (i % columns, i / columns);
    let (w, h) = (1.0 / columns as f32, 1.0 / rows as f32);
    Some([
        col as f32 * w,
        row as f32 * h,
        (col + 1) as f32 * w,
        (row + 1) as f32 * h,
    ])
}

/// Plays a run of frames from a sprite sheet on the entity's [`Sprite`] — a walk cycle, a coin
/// spinning, an explosion that plays once.
///
/// The sheet is cut into `columns × rows` equal cells counted left to right, then top to bottom
/// (the rule [`Sprite::with_frame`] uses), and the animation shows cells `first..=last` at `fps`
/// frames per second. The engine advances it every frame on both draw paths — the game's
/// `default_render_pass` and the editor's viewport — by the clock's delta, so `set_time_scale`
/// and pause apply to it as they do to skeletal animation. Nothing has to be registered. A frame
/// that is not drawn advances it too (a headless test's, `HeadlessFrames`): what a game waits on
/// [`finished`](Self::finished) for comes there as it does in a window.
///
/// Until this existed a game animated a sprite by computing `frame = (t * fps) as u32` and
/// calling [`Sprite::set_frame`] itself every frame (`docs/CAPABILITY_GAPS.md` §C9).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct SpriteAnimation {
    /// Cells across the sheet.
    pub columns: u32,
    /// Cells down the sheet.
    pub rows: u32,
    /// The first cell shown.
    pub first: u32,
    /// The last cell shown, inclusive. A `last` before `first` plays the run backwards.
    pub last: u32,
    /// Frames per second. Zero or negative holds the current frame.
    pub fps: f32,
    /// Wrap around at the end, or stop on the last frame.
    pub looping: bool,
    /// Whether time advances it. A paused animation keeps showing its current frame.
    pub playing: bool,
    /// Seconds into the run. Kept below one loop's length while looping, so a long-running
    /// animation does not lose precision.
    elapsed: f32,
    /// The part of the image the sheet is, as `(u0, v0, u1, v1)` — the whole image unless
    /// [`within`](Self::within) said otherwise.
    #[serde(default = "whole_image")]
    region: [f32; 4],
}

fn whole_image() -> [f32; 4] {
    [0.0, 0.0, 1.0, 1.0]
}

impl SpriteAnimation {
    /// A looping, playing animation over cells `first..=last` of a `columns × rows` sheet.
    #[must_use]
    pub fn new(columns: u32, rows: u32, first: u32, last: u32, fps: f32) -> Self {
        Self {
            columns,
            rows,
            first,
            last,
            fps,
            looping: true,
            playing: true,
            elapsed: 0.0,
            region: whole_image(),
        }
    }

    /// The sheet is only this part of the image — `(u0, v0, u1, v1)`, as
    /// [`SpriteRegion::uv_rect`](crate::sprite::SpriteRegion::uv_rect) gives it for a sheet packed
    /// into an atlas — and `columns × rows` cut **it**, not the image.
    ///
    /// The frame arithmetic took the whole image for the sheet, so a walk cycle packed into an atlas
    /// beside the tiles and the HUD showed slices of the atlas: an animated sheet had to stay an
    /// image of its own, one more texture and one more draw call per character kind.
    #[must_use]
    pub fn within(mut self, region: [f32; 4]) -> Self {
        self.region = region;
        self
    }

    /// The part of the image the sheet is — see [`within`](Self::within).
    #[must_use]
    pub fn region(&self) -> [f32; 4] {
        self.region
    }

    /// The UV rectangle of the frame showing now, or `None` for a sheet with no cells.
    #[must_use]
    pub fn frame_rect(&self) -> Option<[f32; 4]> {
        sheet_frame_in(self.region, self.frame(), self.columns, self.rows)
    }

    /// Plays once and stops on the last frame — see [`finished`](Self::finished).
    #[must_use]
    pub fn once(mut self) -> Self {
        self.looping = false;
        self
    }

    /// How many frames the run has.
    #[must_use]
    pub fn len(&self) -> u32 {
        self.first.abs_diff(self.last) + 1
    }

    /// Never true — a run has at least one frame. Here because `len` is.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        false
    }

    /// The sheet cell showing now.
    #[must_use]
    pub fn frame(&self) -> u32 {
        let step = self.step();
        if self.first <= self.last {
            self.first + step
        } else {
            self.first - step
        }
    }

    /// Which frame of the run (0-based) is showing.
    fn step(&self) -> u32 {
        if self.fps <= 0.0 || !self.fps.is_finite() {
            return 0;
        }
        let n = (self.elapsed * self.fps).floor().max(0.0) as u32;
        let len = self.len();
        if self.looping {
            n % len
        } else {
            n.min(len - 1)
        }
    }

    /// Whether a one-shot animation has reached its last frame. Always `false` while looping.
    #[must_use]
    pub fn finished(&self) -> bool {
        !self.looping && self.fps > 0.0 && self.elapsed * self.fps >= self.len() as f32 - 1.0
    }

    /// Switches to cells `first..=last` and starts them from the beginning — **unless** that is
    /// already the run, in which case nothing changes.
    ///
    /// That exception is the point: a game picks the run from its state every frame ("walking",
    /// "in the air", "standing"), and restarting a walk cycle sixty times a second would freeze it
    /// on its first frame. A single-frame run (`first == last`) is how a still pose is shown.
    pub fn set_run(&mut self, first: u32, last: u32) {
        if (self.first, self.last) != (first, last) {
            self.first = first;
            self.last = last;
            self.elapsed = 0.0;
        }
    }

    /// Back to the first frame, keeping `playing` as it is.
    pub fn restart(&mut self) {
        self.elapsed = 0.0;
    }

    /// Moves the animation `dt` seconds on, if it is playing. Negative and non-finite `dt` are
    /// ignored.
    pub fn advance(&mut self, dt: f32) {
        if !self.playing
            || !(dt.is_finite() && dt > 0.0)
            || !(self.fps.is_finite() && self.fps > 0.0)
        {
            return;
        }
        self.elapsed += dt;
        let period = self.len() as f32 / self.fps;
        if self.looping {
            self.elapsed %= period;
        } else {
            // Past the end nothing changes; stop the clock so it cannot grow without bound.
            self.elapsed = self.elapsed.min(period);
        }
    }
}

/// Advances every [`SpriteAnimation`] by `dt` and writes its frame onto the entity's [`Sprite`].
///
/// Every frame calls this once with the clock's delta, drawn or not (`advance_frame_clocks`, with
/// the other clocks a game can see); a game does not call it. A `SpriteAnimation` on an entity with no `Sprite` still
/// advances and simply has nothing to show.
pub fn sprite_animation_system(world: &mut gizmo_core::World, dt: f32) {
    // Two passes: an animation advances whether or not its entity has a sprite, so it cannot be
    // a joint `(SpriteAnimation, Sprite)` query.
    let frames: Vec<(Entity, [f32; 4])> = world
        .query_mut::<(Entity, &mut SpriteAnimation)>()
        .iter_mut()
        .filter_map(|(entity, mut anim)| {
            anim.advance(dt);
            anim.frame_rect().map(|rect| (entity, rect))
        })
        .collect();
    let mut sprites = world.query_mut::<&mut Sprite>();
    for (id, rect) in frames {
        if let Some(mut sprite) = sprites.get_mut(id) {
            if sprite.uv_rect != rect {
                sprite.uv_rect = rect;
            }
        }
    }
}

/// Where a [`Sprite`] is drawn.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum SpriteSpace {
    /// In the entity's local XY plane, placed by its `GlobalTransform`.
    World,
    /// Window pixels, origin at the **top-left**.
    Screen {
        /// Where the anchor point goes, in window pixels.
        position: Vec2,
    },
}

impl SpriteSpace {
    /// Whether this space needs the entity's world transform.
    ///
    /// Here so a draw loop outside this crate does not have to `match` a `#[non_exhaustive]` enum
    /// with a wildcard — the same reasoning as
    /// [`TextSpace::needs_world_position`](super::TextSpace::needs_world_position).
    #[must_use]
    pub fn needs_world_transform(self) -> bool {
        match self {
            Self::World => true,
            Self::Screen { .. } => false,
        }
    }
}

/// What a `Sprite` or `Tilemap` read from a scene holds until its image is found by name.
pub(crate) fn unresolved_image() -> SpriteImageId {
    SpriteImageId::UNRESOLVED
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A sheet that is a part of its image animates inside that part.** A 4 × 1 walk strip
    /// packed into the right half of an atlas's lower half: frame 2 is the third quarter of THAT
    /// rectangle. The arithmetic used to cut the whole image, and showed a slice of the atlas.
    #[test]
    fn an_animation_inside_an_atlas_region_stays_inside_it() {
        let region = [0.5, 0.5, 1.0, 1.0];
        let mut world = gizmo_core::World::new();
        let id = world.spawn_bundle((
            Sprite::world(SpriteImageId(0), Vec2::ONE),
            SpriteAnimation::new(4, 1, 0, 3, 10.0).within(region),
        ));
        let rect = |w: &gizmo_core::World| w.query::<&Sprite>().get(id).unwrap().uv_rect;
        sprite_animation_system(&mut world, 0.0);
        assert_eq!(rect(&world), [0.5, 0.5, 0.625, 1.0], "frame 0");
        sprite_animation_system(&mut world, 0.25);
        assert_eq!(rect(&world), [0.75, 0.5, 0.875, 1.0], "frame 2");
        for _ in 0..40 {
            sprite_animation_system(&mut world, 0.07);
            let [u0, v0, u1, v1] = rect(&world);
            assert!(
                u0 >= 0.5 && u1 <= 1.0 && v0 >= 0.5 && v1 <= 1.0,
                "a frame left the region: {:?}",
                rect(&world)
            );
        }
        // Without a region the sheet is the image, as before.
        assert_eq!(
            SpriteAnimation::new(4, 2, 5, 5, 1.0).frame_rect(),
            Some([0.25, 0.5, 0.5, 1.0])
        );
        let mut still = Sprite::world(SpriteImageId(0), Vec2::ONE);
        still.set_frame_in(region, 1, 2, 2);
        assert_eq!(still.uv_rect, [0.75, 0.5, 1.0, 0.75]);
    }

    #[test]
    fn frames_count_left_to_right_then_down_and_wrap() {
        // 4 × 2: frame 5 is column 1 of row 1.
        assert_eq!(sheet_frame(5, 4, 2), Some([0.25, 0.5, 0.5, 1.0]));
        assert_eq!(sheet_frame(0, 4, 2), Some([0.0, 0.0, 0.25, 0.5]));
        assert_eq!(
            sheet_frame(8, 4, 2),
            sheet_frame(0, 4, 2),
            "past the last cell wraps"
        );
    }

    #[test]
    fn an_empty_sheet_leaves_the_rectangle_alone() {
        let s = Sprite::world(SpriteImageId(0), Vec2::ONE).with_uv_rect([0.1, 0.2, 0.3, 0.4]);
        assert_eq!(s.clone().with_frame(3, 0, 4).uv_rect, [0.1, 0.2, 0.3, 0.4]);
        assert_eq!(s.with_frame(3, 4, 0).uv_rect, [0.1, 0.2, 0.3, 0.4]);
        assert_eq!(
            sheet_frame(0, u32::MAX, u32::MAX),
            None,
            "an overflowing grid is not a grid"
        );
    }

    #[test]
    fn screen_sprites_default_to_their_top_left_and_world_ones_to_their_centre() {
        let s = Sprite::screen(SpriteImageId(0), Vec2::ONE, Vec2::new(3.0, 4.0));
        assert_eq!(s.anchor, Vec2::ZERO);
        assert!(!s.space.needs_world_transform());
        let w = Sprite::world(SpriteImageId(0), Vec2::ONE);
        assert_eq!(w.anchor, Vec2::splat(0.5));
        assert!(w.space.needs_world_transform());
    }

    #[test]
    fn an_animation_steps_through_its_run_at_its_rate_and_loops() {
        let mut a = SpriteAnimation::new(4, 2, 2, 5, 10.0);
        assert_eq!(a.frame(), 2);
        a.advance(0.25); // 2.5 frames in
        assert_eq!(a.frame(), 4);
        a.advance(0.2); // 4.5 → wraps to step 0
        assert_eq!(a.frame(), 2);
        assert!(!a.finished());
        // A long run keeps its clock inside one loop.
        for _ in 0..100_000 {
            a.advance(1.0 / 60.0);
        }
        assert!(a.elapsed < a.len() as f32 / a.fps + 1e-6);
    }

    #[test]
    fn a_one_shot_stops_on_its_last_frame_and_says_so() {
        let mut a = SpriteAnimation::new(8, 1, 0, 3, 4.0).once();
        a.advance(0.5);
        assert_eq!((a.frame(), a.finished()), (2, false));
        a.advance(10.0);
        assert_eq!((a.frame(), a.finished()), (3, true));
        a.restart();
        assert_eq!((a.frame(), a.finished()), (0, false));
    }

    #[test]
    fn backwards_runs_paused_runs_and_bad_input() {
        let mut back = SpriteAnimation::new(4, 1, 3, 0, 1.0);
        back.advance(1.5);
        assert_eq!(back.frame(), 2);

        let mut paused = SpriteAnimation::new(4, 1, 0, 3, 1.0);
        paused.playing = false;
        paused.advance(2.0);
        assert_eq!(paused.frame(), 0);

        let mut a = SpriteAnimation::new(4, 1, 0, 3, 1.0);
        a.advance(f32::NAN);
        a.advance(-1.0);
        assert_eq!(a.frame(), 0);
        a.fps = 0.0;
        a.advance(5.0);
        assert_eq!(a.frame(), 0, "zero fps holds the frame");
    }

    /// Choosing the same run every frame keeps it playing; choosing another restarts it.
    #[test]
    fn set_run_restarts_only_on_a_change() {
        let mut a = SpriteAnimation::new(4, 1, 0, 3, 10.0);
        for _ in 0..3 {
            a.set_run(0, 3);
            a.advance(0.1);
        }
        assert_eq!(a.frame(), 3, "the walk cycle kept walking");
        a.set_run(3, 3);
        assert_eq!(a.frame(), 3);
        a.advance(1.0);
        assert_eq!(a.frame(), 3, "a one-cell run is a still pose");
        a.set_run(0, 3);
        assert_eq!(a.frame(), 0, "a new run starts at its beginning");
    }

    /// The system writes the animation's frame onto the sprite, and a sprite without an
    /// animation is left alone.
    #[test]
    fn the_system_writes_the_frame_onto_the_sprite() {
        let mut world = gizmo_core::World::new();
        let animated = world.spawn();
        world.add_component(animated, Sprite::world(SpriteImageId(0), Vec2::ONE));
        world.add_component(animated, SpriteAnimation::new(4, 2, 0, 7, 10.0));
        let still = world.spawn();
        world.add_component(
            still,
            Sprite::world(SpriteImageId(0), Vec2::ONE).with_uv_rect([0.1, 0.2, 0.3, 0.4]),
        );

        sprite_animation_system(&mut world, 0.55); // step 5 → column 1 of row 1
        let sprites = world.query::<&Sprite>();
        assert_eq!(
            sprites.get(animated).unwrap().uv_rect,
            [0.25, 0.5, 0.5, 1.0]
        );
        assert_eq!(sprites.get(still).unwrap().uv_rect, [0.1, 0.2, 0.3, 0.4]);
    }
}
