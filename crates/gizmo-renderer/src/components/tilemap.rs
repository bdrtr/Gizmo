use gizmo_math::{Mat4, Vec2, Vec3, Vec4};

use crate::sprite::SpriteImageId;

use super::sprite::{Sprite, SpriteSpace};

/// How a tile sits in its cell: mirrored, turned by quarter turns, nudged — set per tile with
/// [`Tilemap::set_transform`].
///
/// The tile is mirrored first, then turned **clockwise as seen**, about the centre of its cell
/// (so a square tile still fills the cell; a tile that is not square keeps its own shape, turned),
/// then moved by [`offset`](Self::offset).
///
/// Every tile used to be drawn upright where its cell is. One grass tile repeated is a visible
/// stripe, which a tile-based game breaks by mirroring and turning it at random — or by drawing
/// four copies of every tile into the tileset; a corner piece needed its three turns drawn too;
/// and a block about to fall could be tinted but not shaken (`kazma`'s sand).
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TileTransform {
    /// Mirror the tile left-to-right.
    pub flip_x: bool,
    /// Mirror the tile top-to-bottom.
    pub flip_y: bool,
    /// Quarter turns clockwise, after the mirroring; taken modulo 4.
    pub quarter_turns: u8,
    /// Moves the tile from its cell, in the map's local plane (world units, Y up). The draw path
    /// culls by cell, with a margin of one tile: keep an offset within a tile's size.
    pub offset: Vec2,
}

impl TileTransform {
    /// Upright, unmirrored, in its cell — every tile's unless told otherwise.
    pub const IDENTITY: Self = Self {
        flip_x: false,
        flip_y: false,
        quarter_turns: 0,
        offset: Vec2::ZERO,
    };

    /// Mirrored.
    #[must_use]
    pub fn flipped(flip_x: bool, flip_y: bool) -> Self {
        Self {
            flip_x,
            flip_y,
            ..Self::IDENTITY
        }
    }

    /// Turned by this many quarter turns clockwise.
    #[must_use]
    pub fn turned(quarter_turns: u8) -> Self {
        Self {
            quarter_turns,
            ..Self::IDENTITY
        }
    }

    /// The same, moved by `offset`.
    #[must_use]
    pub fn with_offset(mut self, offset: Vec2) -> Self {
        self.offset = offset;
        self
    }

    /// One of the eight ways a square tile can sit — the four turns, mirrored or not — picked by
    /// `n` (modulo 8): what a game feeds a hash of the cell to break up a repeated tile.
    #[must_use]
    pub fn variant(n: u32) -> Self {
        Self {
            flip_x: n & 4 != 0,
            flip_y: false,
            quarter_turns: (n & 3) as u8,
            offset: Vec2::ZERO,
        }
    }
}

/// A grid of tiles cut from one tileset image, drawn on the entity's plane — a level's ground,
/// walls and platforms as one component instead of one entity per tile.
///
/// Before this a 2D level was hundreds of [`Sprite`] entities: `sprite_2d`'s ground alone was 240
/// (`docs/CAPABILITY_GAPS.md` §C9). A tilemap is one entity, and because every tile shares the
/// tileset image the whole map still costs **one draw call** — it goes through the same sprite
/// queue, sort and batching as world sprites, on both draw paths.
///
/// # Coordinates
///
/// The tileset is cut into `tileset_columns × tileset_rows` equal cells, numbered left to right
/// then top to bottom — the rule [`Sprite::with_frame`] uses — and a tile is the number of its
/// cell. The map is `width × height` tiles, `tile_size` world units each, laid out the way it reads
/// in a text file: tile `(0, 0)` is the **top-left**, `x` grows right and `y` grows **down**. The
/// entity's origin is the map's top-left corner, so the map hangs right and down from it in the
/// entity's local XY plane, placed by its `GlobalTransform` like a world sprite.
///
/// Within the world-sprite queue a tilemap sorts on its [`layer`](Self::layer) like a sprite.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Tilemap {
    /// The tileset image, from [`Renderer::load_sprite_image`](crate::Renderer::load_sprite_image)
    /// or its siblings.
    #[serde(skip, default = "crate::components::sprite::unresolved_image")]
    pub tileset: SpriteImageId,
    /// Cells across the tileset image.
    pub tileset_columns: u32,
    /// Cells down the tileset image.
    pub tileset_rows: u32,
    /// The size of one tile, in world units.
    pub tile_size: Vec2,
    /// Multiplied into every tile.
    pub color: Vec4,
    /// Draw order among world sprites: lower first.
    pub layer: i32,
    width: u32,
    height: u32,
    /// Row-major, `width * height` long; [`Self::EMPTY`] where there is no tile.
    tiles: Vec<u32>,
    /// Per-tile tints, row-major — EMPTY until the first [`set_tint`](Self::set_tint), so a map
    /// that never tints a tile carries nothing for it.
    tints: Vec<Vec4>,
    /// Per-tile [`TileTransform`]s, row-major — empty until the first
    /// [`set_transform`](Self::set_transform), as the tints are.
    #[serde(default)]
    transforms: Vec<TileTransform>,
    /// The part of the tileset image the tileset is, as `(u0, v0, u1, v1)`: the whole image unless
    /// the tileset was packed into an atlas with other images — then
    /// [`SpriteRegion::uv_rect`](crate::sprite::SpriteRegion::uv_rect). `tileset_columns ×
    /// tileset_rows` cut this rectangle.
    #[serde(default = "whole_image")]
    pub tileset_region: [f32; 4],
    /// [`tileset`](Self::tileset)'s name, as [`Sprite::image_name`](crate::components::Sprite::image_name)
    /// is a sprite's.
    pub tileset_name: Option<crate::sprite::ImageName>,
    /// Its tiles lit by the scene's lights, as a [`Sprite::lit`](crate::components::Sprite::lit) one is.
    #[serde(default)]
    pub lit: bool,
}

fn whole_image() -> [f32; 4] {
    [0.0, 0.0, 1.0, 1.0]
}

impl Tilemap {
    /// The stored value of a cell with no tile.
    const EMPTY: u32 = u32::MAX;

    /// An empty `width × height` map over a `tileset_columns × tileset_rows` tileset.
    #[must_use]
    pub fn new(
        tileset: SpriteImageId,
        tileset_columns: u32,
        tileset_rows: u32,
        width: u32,
        height: u32,
        tile_size: Vec2,
    ) -> Self {
        let len = (width as usize).saturating_mul(height as usize);
        Self {
            tileset,
            tileset_columns,
            tileset_rows,
            tile_size,
            color: Vec4::ONE,
            layer: 0,
            width,
            height,
            tiles: vec![Self::EMPTY; len],
            tints: Vec::new(),
            transforms: Vec::new(),
            tileset_region: whole_image(),
            tileset_name: None,
            lit: false,
        }
    }

    /// Builds a map from text, one string per row, top row first: each character is looked up in
    /// `legend` and becomes that tile; a character `legend` returns `None` for is empty. The map is
    /// as wide as the longest row.
    ///
    /// ```
    /// # use gizmo_renderer::components::Tilemap;
    /// # fn tileset() -> gizmo_renderer::sprite::SpriteImageId { unimplemented!() }
    /// # fn build() -> Tilemap {
    /// let map = Tilemap::from_rows(tileset(), 2, 1, gizmo_math::Vec2::ONE, &[
    ///     "      ##  ",
    ///     "==========",
    /// ], |c| match c { '=' => Some(0), '#' => Some(1), _ => None });
    /// # map }
    /// ```
    #[must_use]
    pub fn from_rows(
        tileset: SpriteImageId,
        tileset_columns: u32,
        tileset_rows: u32,
        tile_size: Vec2,
        rows: &[&str],
        legend: impl Fn(char) -> Option<u32>,
    ) -> Self {
        let width = rows.iter().map(|r| r.chars().count()).max().unwrap_or(0) as u32;
        let mut map = Self::new(
            tileset,
            tileset_columns,
            tileset_rows,
            width,
            rows.len() as u32,
            tile_size,
        );
        for (y, row) in rows.iter().enumerate() {
            for (x, c) in row.chars().enumerate() {
                map.set(x as u32, y as u32, legend(c));
            }
        }
        map
    }

    /// The tileset is only this part of its image — see [`tileset_region`](Self::tileset_region).
    #[must_use]
    pub fn with_tileset_region(mut self, region: [f32; 4]) -> Self {
        self.tileset_region = region;
        self
    }

    /// Replaces the tint.
    #[must_use]
    pub fn with_color(mut self, color: Vec4) -> Self {
        self.color = color;
        self
    }

    /// The same map, its tiles lit by the scene's lights ([`lit`](Self::lit)).
    #[must_use]
    pub fn lit(mut self) -> Self {
        self.lit = true;
        self
    }

    /// The same map on `layer`.
    #[must_use]
    pub fn with_layer(mut self, layer: i32) -> Self {
        self.layer = layer;
        self
    }

    /// The map's size in tiles, `(width, height)`.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn index(&self, x: u32, y: u32) -> Option<usize> {
        (x < self.width && y < self.height).then(|| y as usize * self.width as usize + x as usize)
    }

    /// The tile at `(x, y)`, or `None` for an empty cell or one outside the map.
    #[must_use]
    pub fn get(&self, x: u32, y: u32) -> Option<u32> {
        let t = *self.tiles.get(self.index(x, y)?)?;
        (t != Self::EMPTY).then_some(t)
    }

    /// Puts `tile` at `(x, y)` (`None` empties it). Returns `false`, changing nothing, when the
    /// cell is outside the map. `Some(u32::MAX)` is the empty marker and empties the cell too.
    pub fn set(&mut self, x: u32, y: u32, tile: Option<u32>) -> bool {
        match self.index(x, y) {
            Some(i) => {
                self.tiles[i] = tile.unwrap_or(Self::EMPTY);
                true
            }
            None => false,
        }
    }

    /// Tints the tile at `(x, y)` — multiplied into it on top of the map's [`color`](Self::color):
    /// fog of war (dim what was seen and is not seen now), torchlight, a tile flashing when hit.
    /// Returns `false` outside the map. The tint stays with the cell when its tile changes.
    ///
    /// A tile-based game's fog used to need a darker copy of every tile in the tileset.
    pub fn set_tint(&mut self, x: u32, y: u32, tint: Vec4) -> bool {
        let Some(i) = self.index(x, y) else {
            return false;
        };
        if self.tints.is_empty() {
            if tint == Vec4::ONE {
                return true;
            }
            self.tints = vec![Vec4::ONE; self.tiles.len()];
        }
        self.tints[i] = tint;
        true
    }

    /// The tint of `(x, y)` — white unless [`set_tint`](Self::set_tint) said otherwise, or outside
    /// the map.
    #[must_use]
    pub fn tint(&self, x: u32, y: u32) -> Vec4 {
        self.index(x, y)
            .and_then(|i| self.tints.get(i).copied())
            .unwrap_or(Vec4::ONE)
    }

    /// Every tile back to white, and the per-tile tints dropped.
    pub fn clear_tints(&mut self) {
        self.tints = Vec::new();
    }

    /// Mirrors, turns or nudges the tile at `(x, y)` — see [`TileTransform`]. Returns `false`
    /// outside the map. Like a tint, it stays with the cell when its tile changes.
    pub fn set_transform(&mut self, x: u32, y: u32, transform: TileTransform) -> bool {
        let Some(i) = self.index(x, y) else {
            return false;
        };
        let transform = TileTransform {
            quarter_turns: transform.quarter_turns % 4,
            ..transform
        };
        if self.transforms.is_empty() {
            if transform == TileTransform::IDENTITY {
                return true;
            }
            self.transforms = vec![TileTransform::IDENTITY; self.tiles.len()];
        }
        self.transforms[i] = transform;
        true
    }

    /// How the tile at `(x, y)` sits — [`TileTransform::IDENTITY`] unless
    /// [`set_transform`](Self::set_transform) said otherwise, or outside the map.
    #[must_use]
    pub fn transform(&self, x: u32, y: u32) -> TileTransform {
        self.index(x, y)
            .and_then(|i| self.transforms.get(i).copied())
            .unwrap_or(TileTransform::IDENTITY)
    }

    /// Every tile upright in its cell again, and the per-tile transforms dropped.
    pub fn clear_transforms(&mut self) {
        self.transforms = Vec::new();
    }

    /// Sets every cell of the rectangle starting at `(x, y)`, `w × h` tiles, clipped to the map.
    pub fn fill(&mut self, x: u32, y: u32, w: u32, h: u32, tile: Option<u32>) {
        for ty in y..y.saturating_add(h).min(self.height) {
            for tx in x..x.saturating_add(w).min(self.width) {
                self.set(tx, ty, tile);
            }
        }
    }

    /// Every non-empty cell, as `(x, y, tile)`, row by row.
    pub fn tiles(&self) -> impl Iterator<Item = (u32, u32, u32)> + '_ {
        let w = self.width.max(1) as usize;
        self.tiles
            .iter()
            .enumerate()
            .filter(|(_, t)| **t != Self::EMPTY)
            .map(move |(i, t)| ((i % w) as u32, (i / w) as u32, *t))
    }

    /// The cell under a point in the map's **local** plane (the entity's frame, origin at the
    /// map's top-left, Y up) — what a game asks to find the ground under a character. `None`
    /// outside the map. The point's tile, if any, is then [`get`](Self::get).
    #[must_use]
    pub fn cell_at(&self, local: Vec2) -> Option<(u32, u32)> {
        if !(self.tile_size.x > 0.0 && self.tile_size.y > 0.0) {
            return None;
        }
        let fx = (local.x / self.tile_size.x).floor();
        let fy = (-local.y / self.tile_size.y).floor();
        if !(fx >= 0.0 && fy >= 0.0 && fx < self.width as f32 && fy < self.height as f32) {
            return None;
        }
        Some((fx as u32, fy as u32))
    }

    /// The centre of cell `(x, y)` in the map's local plane — the inverse of
    /// [`cell_at`](Self::cell_at).
    #[must_use]
    pub fn cell_center(&self, x: u32, y: u32) -> Vec2 {
        Vec2::new(
            (x as f32 + 0.5) * self.tile_size.x,
            -(y as f32 + 0.5) * self.tile_size.y,
        )
    }

    /// The cells a camera can see, as `[x0, y0, x1, y1)` (ends exclusive), given the matrix from
    /// the map's local plane to clip space (`view_proj * entity_matrix`).
    ///
    /// The four corners of the screen are cast through the view onto the map's plane, and the
    /// cells under the hull of those four points — plus one cell of margin — are the visible
    /// ones. **Conservative**: when any corner's ray misses the plane (a perspective camera that
    /// sees past the horizon, a view edge-on to the map) or the matrix cannot be inverted, the
    /// whole map is returned. Never smaller than what is on screen; that is what the tests hold.
    #[must_use]
    pub fn visible_cells(&self, clip_from_map: Mat4) -> [u32; 4] {
        let all = [0, 0, self.width, self.height];
        if self.width == 0
            || self.height == 0
            || !(self.tile_size.x > 0.0 && self.tile_size.y > 0.0)
        {
            return all;
        }
        let inv = clip_from_map.inverse();
        if !inv.is_finite() {
            return all;
        }
        let (mut lo, mut hi) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
        for ndc in [
            Vec2::new(-1.0, -1.0),
            Vec2::new(1.0, -1.0),
            Vec2::new(-1.0, 1.0),
            Vec2::new(1.0, 1.0),
        ] {
            // Near (z = 0) and far (z = 1) points of this corner's ray, in map space.
            let unproject = |z: f32| {
                let p = inv * Vec4::new(ndc.x, ndc.y, z, 1.0);
                (p.w.abs() > 1e-12).then(|| p.truncate() / p.w)
            };
            let (Some(a), Some(b)) = (unproject(0.0), unproject(1.0)) else {
                return all;
            };
            let Some(hit) = ray_hits_plane(a, b) else {
                return all;
            };
            lo = lo.min(hit);
            hi = hi.max(hit);
        }
        if !(lo.is_finite() && hi.is_finite()) {
            return all;
        }
        // Map space: x right, y UP; cells count rows DOWN from y = 0.
        let col = |x: f32| (x / self.tile_size.x).floor();
        let row = |y: f32| (-y / self.tile_size.y).floor();
        let clamp = |v: f32, max: u32| v.clamp(0.0, max as f32) as u32;
        let x0 = clamp(col(lo.x) - 1.0, self.width);
        let x1 = clamp(col(hi.x) + 2.0, self.width);
        let y0 = clamp(row(hi.y) - 1.0, self.height);
        let y1 = clamp(row(lo.y) + 2.0, self.height);
        [x0, y0, x1.max(x0), y1.max(y0)]
    }

    /// Each non-empty tile as the [`Sprite`] that draws it, with its offset from the map's origin.
    /// What the draw path queues; a tile whose number is past the tileset's last cell is skipped.
    pub fn tile_sprites(&self) -> impl Iterator<Item = (Vec2, Sprite)> + '_ {
        self.tile_sprites_in([0, 0, self.width, self.height])
    }

    /// [`tile_sprites`](Self::tile_sprites) for the cells `[x0, y0, x1, y1)` only — what the draw
    /// path asks for with [`visible_cells`](Self::visible_cells), so an off-screen tile costs
    /// nothing.
    pub fn tile_sprites_in(&self, cells: [u32; 4]) -> impl Iterator<Item = (Vec2, Sprite)> + '_ {
        let [x0, y0, x1, y1] = cells;
        let (x1, y1) = (x1.min(self.width), y1.min(self.height));
        let base = Sprite {
            image: self.tileset,
            size: self.tile_size,
            color: self.color,
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            flip_x: false,
            flip_y: false,
            anchor: Vec2::ZERO,
            layer: self.layer,
            space: SpriteSpace::World,
            // A drawn tile, not a component: the map carries the name.
            image_name: None,
            lit: self.lit,
            rotation: 0.0,
            fill: super::SpriteFill::Stretch,
            flash: Vec4::ZERO,
        };
        let sheet = self.tileset_columns.saturating_mul(self.tileset_rows);
        (y0..y1)
            .flat_map(move |y| (x0..x1).map(move |x| (x, y)))
            .filter_map(move |(x, y)| self.get(x, y).map(|t| (x, y, t)))
            .filter(move |&(_, _, t)| t < sheet)
            .map(move |(x, y, t)| {
                let mut s = base.clone();
                s.set_frame_in(
                    self.tileset_region,
                    t,
                    self.tileset_columns,
                    self.tileset_rows,
                );
                if !self.tints.is_empty() {
                    s.color *= self.tint(x, y);
                }
                let corner = Vec2::new(x as f32 * self.tile_size.x, -(y as f32) * self.tile_size.y);
                let pose = self.transform(x, y);
                if pose == TileTransform::IDENTITY {
                    return (corner, s);
                }
                // Mirrored in its quad, then turned about the middle of the cell: the quad is
                // hung by its centre there, so a square tile turned still covers the cell.
                s.flip_x = pose.flip_x;
                s.flip_y = pose.flip_y;
                s.anchor = Vec2::splat(0.5);
                s.rotation = f32::from(pose.quarter_turns % 4) * std::f32::consts::FRAC_PI_2;
                let centre = corner + self.tile_size * Vec2::new(0.5, -0.5);
                (centre + pose.offset, s)
            })
    }
}

/// Where the segment `a → b`, extended into a line, meets the plane `z = 0` — `None` when it runs
/// parallel to the plane or meets it only behind `a` (the camera).
fn ray_hits_plane(a: Vec3, b: Vec3) -> Option<Vec2> {
    let d = b - a;
    if d.z.abs() < 1e-9 {
        return None;
    }
    let t = -a.z / d.z;
    (t >= 0.0).then(|| (a + d * t).truncate())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tint multiplies into its tile on top of the map's colour; untinted tiles keep the map's;
    /// a map that never tints allocates nothing; clearing drops them all.
    #[test]
    fn a_tile_tint_multiplies_into_that_tile_only() {
        let mut m = Tilemap::new(SpriteImageId(0), 2, 1, 3, 2, Vec2::ONE)
            .with_color(Vec4::new(0.5, 1.0, 1.0, 1.0));
        m.fill(0, 0, 3, 2, Some(0));
        assert!(
            m.set_tint(1, 0, Vec4::ONE) && m.tints.is_empty(),
            "a white tint allocated the table"
        );
        assert!(m.set_tint(1, 0, Vec4::new(0.2, 0.2, 0.2, 1.0)));
        assert!(!m.set_tint(9, 9, Vec4::ZERO));
        let colours: Vec<(Vec2, Vec4)> = m.tile_sprites().map(|(at, s)| (at, s.color)).collect();
        let at = |x: f32, y: f32| {
            colours
                .iter()
                .find(|(p, _)| *p == Vec2::new(x, -y))
                .unwrap()
                .1
        };
        assert_eq!(
            at(1.0, 0.0),
            Vec4::new(0.1, 0.2, 0.2, 1.0),
            "tint × map colour"
        );
        assert_eq!(
            at(0.0, 0.0),
            Vec4::new(0.5, 1.0, 1.0, 1.0),
            "an untinted neighbour changed"
        );
        m.set(1, 0, Some(1));
        assert_eq!(
            m.tint(1, 0),
            Vec4::new(0.2, 0.2, 0.2, 1.0),
            "the tint stays with the cell"
        );
        m.clear_tints();
        assert!(m.tints.is_empty() && m.tint(1, 0) == Vec4::ONE);
    }

    /// A transform is the cell's: default tiles are drawn exactly as before (hung by the top-left
    /// corner), a transformed one is hung by its centre in the middle of its cell, mirrored and
    /// turned; a map that never sets one allocates nothing.
    #[test]
    fn a_tile_transform_mirrors_turns_and_moves_that_tile_only() {
        let mut m = Tilemap::new(SpriteImageId(0), 2, 1, 3, 2, Vec2::new(2.0, 2.0));
        m.fill(0, 0, 3, 2, Some(1));
        assert!(m.set_transform(1, 0, TileTransform::IDENTITY) && m.transforms.is_empty());
        assert!(!m.set_transform(9, 9, TileTransform::turned(1)));
        let pose = TileTransform {
            flip_x: true,
            flip_y: false,
            quarter_turns: 5,
            offset: Vec2::new(0.25, 0.0),
        };
        assert!(m.set_transform(1, 1, pose));
        assert_eq!(m.transform(1, 1).quarter_turns, 1, "turns are modulo 4");
        let at = |x: f32, y: f32| {
            m.tile_sprites()
                .find(|(o, _)| *o == Vec2::new(x, y))
                .map(|(_, s)| s)
        };
        // Cell (2, 1), untouched, hangs by its top-left corner at (4, −2) as it always did.
        let plain = at(4.0, -2.0).expect("an untransformed tile is where it was");
        assert_eq!(
            (plain.anchor, plain.rotation, plain.flip_x),
            (Vec2::ZERO, 0.0, false)
        );
        // Cell (1, 1) spans x 2..4, y −2..−4: its middle is (3, −3), plus the offset.
        let turned = at(3.25, -3.0).expect("the transformed tile hangs by the cell's middle");
        assert_eq!(turned.anchor, Vec2::splat(0.5));
        assert!((turned.rotation - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        assert!(turned.flip_x && !turned.flip_y);
        assert_eq!(
            turned.uv_rect, plain.uv_rect,
            "the same tile of the tileset"
        );
        m.set(1, 1, Some(0));
        assert_eq!(m.transform(1, 1).quarter_turns, 1, "it stays with the cell");
        m.clear_transforms();
        assert!(m.transforms.is_empty() && m.transform(1, 1) == TileTransform::IDENTITY);
        // The eight variants are eight different ways to sit.
        let all: Vec<TileTransform> = (0..8).map(TileTransform::variant).collect();
        assert!((0..8).all(|i| (0..i).all(|j| all[i] != all[j])));
    }

    /// A tileset packed into an atlas: its cells are cut from its region of the image.
    #[test]
    fn a_tileset_in_an_atlas_region_is_cut_from_the_region() {
        let mut m = Tilemap::new(SpriteImageId(0), 2, 2, 1, 1, Vec2::ONE)
            .with_tileset_region([0.0, 0.5, 0.5, 1.0]);
        m.set(0, 0, Some(3));
        let (_, tile) = m.tile_sprites().next().unwrap();
        assert_eq!(tile.uv_rect, [0.25, 0.75, 0.5, 1.0]);
    }

    fn map() -> Tilemap {
        Tilemap::from_rows(
            SpriteImageId(0),
            2,
            2,
            Vec2::new(2.0, 1.0),
            &["ab.", "..b", "a"],
            |c| match c {
                'a' => Some(0),
                'b' => Some(3),
                _ => None,
            },
        )
    }

    #[test]
    fn rows_read_top_down_and_the_widest_row_sets_the_width() {
        let m = map();
        assert_eq!(m.size(), (3, 3));
        assert_eq!(
            (m.get(0, 0), m.get(1, 0), m.get(2, 0)),
            (Some(0), Some(3), None)
        );
        assert_eq!(m.get(2, 1), Some(3));
        assert_eq!(m.get(0, 2), Some(0));
        assert_eq!(m.get(9, 9), None);
        let all: Vec<_> = m.tiles().collect();
        assert_eq!(all, vec![(0, 0, 0), (1, 0, 3), (2, 1, 3), (0, 2, 0)]);
    }

    #[test]
    fn set_and_fill_stay_inside_the_map() {
        let mut m = Tilemap::new(SpriteImageId(0), 1, 1, 4, 3, Vec2::ONE);
        assert!(!m.set(4, 0, Some(0)));
        m.fill(2, 1, 10, 10, Some(0));
        assert_eq!(m.tiles().count(), 4, "2 columns × 2 rows survive the clip");
        m.fill(0, 0, 4, 3, None);
        assert_eq!(m.tiles().count(), 0);
        assert!(Tilemap::new(SpriteImageId(0), 1, 1, 0, 5, Vec2::ONE)
            .tiles()
            .next()
            .is_none());
    }

    /// The map hangs right and DOWN from the origin: a point just below-right of the origin is
    /// cell (0, 0), and `cell_center` inverts `cell_at`.
    #[test]
    fn cells_hang_right_and_down_from_the_origin() {
        let m = map(); // tiles 2 × 1
        assert_eq!(m.cell_at(Vec2::new(0.1, -0.1)), Some((0, 0)));
        assert_eq!(m.cell_at(Vec2::new(4.5, -1.5)), Some((2, 1)));
        assert_eq!(m.cell_at(Vec2::new(0.1, 0.1)), None, "above the map");
        assert_eq!(m.cell_at(Vec2::new(-0.1, -0.1)), None, "left of the map");
        assert_eq!(m.cell_at(Vec2::new(6.0, -0.5)), None, "past the right edge");
        for (x, y) in [(0, 0), (2, 1), (1, 2)] {
            assert_eq!(m.cell_at(m.cell_center(x, y)), Some((x, y)));
        }
    }

    /// Each tile becomes a top-left-anchored sprite at its cell's corner, showing its tileset cell.
    #[test]
    fn tiles_become_sprites_at_their_cells_showing_their_cells() {
        let m = map()
            .with_layer(4)
            .with_color(Vec4::new(1.0, 0.5, 0.5, 1.0));
        let sprites: Vec<_> = m.tile_sprites().collect();
        assert_eq!(sprites.len(), 4);
        let (offset, s) = &sprites[2]; // (2, 1) = tile 3
        assert_eq!(*offset, Vec2::new(4.0, -1.0));
        assert_eq!(
            s.uv_rect,
            [0.5, 0.5, 1.0, 1.0],
            "cell 3 of a 2 × 2 sheet is bottom-right"
        );
        assert_eq!(
            (s.anchor, s.size, s.layer),
            (Vec2::ZERO, Vec2::new(2.0, 1.0), 4)
        );
        assert_eq!(s.color, Vec4::new(1.0, 0.5, 0.5, 1.0));
        // A tile number past the sheet draws nothing rather than wrapping onto another cell.
        let mut bad = Tilemap::new(SpriteImageId(0), 2, 1, 1, 1, Vec2::ONE);
        bad.set(0, 0, Some(2));
        assert_eq!(bad.tile_sprites().count(), 0);
    }

    fn ortho_view(centre: Vec2, half: Vec2) -> Mat4 {
        let proj = Mat4::orthographic_rh(-half.x, half.x, -half.y, half.y, 0.1, 100.0);
        let view = Mat4::look_at_rh(centre.extend(10.0), centre.extend(0.0), Vec3::Y);
        proj * view
    }

    fn big_map() -> Tilemap {
        let mut m = Tilemap::new(SpriteImageId(0), 1, 1, 1000, 500, Vec2::ONE);
        m.fill(0, 0, 1000, 500, Some(0));
        m
    }

    /// A small orthographic view of a big map asks for a small window of it — and every tile
    /// whose quad reaches the screen is inside that window.
    #[test]
    fn an_orthographic_view_sees_a_window_that_holds_every_tile_on_screen() {
        let m = big_map();
        // Looking at x ∈ [90, 110], y ∈ [-55, -45] → columns 90..110, rows 45..55.
        let vp = ortho_view(Vec2::new(100.0, -50.0), Vec2::new(10.0, 5.0));
        let [x0, y0, x1, y1] = m.visible_cells(vp);
        assert!(
            (x1 - x0) * (y1 - y0) < 400,
            "asked for {} cells of 500 000",
            (x1 - x0) * (y1 - y0)
        );
        let window: std::collections::HashSet<_> = m
            .tile_sprites_in([x0, y0, x1, y1])
            .map(|(o, _)| o.to_array().map(f32::to_bits))
            .collect();
        let mut on_screen = 0;
        for (offset, s) in m.tile_sprites() {
            // Any corner inside the clip box means the tile is on screen.
            let visible = [(0.0, 0.0), (1.0, 0.0), (0.0, -1.0), (1.0, -1.0)]
                .iter()
                .any(|&(dx, dy)| {
                    let c = vp
                        * Vec4::new(offset.x + dx * s.size.x, offset.y + dy * s.size.y, 0.0, 1.0);
                    c.x.abs() < c.w && c.y.abs() < c.w
                });
            if visible {
                on_screen += 1;
                assert!(
                    window.contains(&offset.to_array().map(f32::to_bits)),
                    "tile at {offset:?} is on screen but culled"
                );
            }
        }
        assert!(
            on_screen >= 200,
            "the probe saw only {on_screen} tiles — it checks nothing"
        );
    }

    /// A perspective camera tilted to see past the horizon cannot bound the map, so it gets all of
    /// it; one looking straight at it gets a window.
    #[test]
    fn a_view_that_sees_the_horizon_gets_the_whole_map() {
        let m = big_map();
        let proj = Mat4::perspective_rh(1.0, 1.6, 0.1, 1000.0);
        let straight = proj
            * Mat4::look_at_rh(
                Vec3::new(100.0, -50.0, 20.0),
                Vec3::new(100.0, -50.0, 0.0),
                Vec3::Y,
            );
        let [x0, y0, x1, y1] = m.visible_cells(straight);
        assert!(x1 - x0 < 100 && y1 - y0 < 100, "{:?}", [x0, y0, x1, y1]);
        let grazing = proj
            * Mat4::look_at_rh(
                Vec3::new(100.0, -50.0, 2.0),
                Vec3::new(100.0, 50.0, 1.5),
                Vec3::Z,
            );
        assert_eq!(m.visible_cells(grazing), [0, 0, 1000, 500]);
        assert_eq!(
            m.visible_cells(Mat4::ZERO),
            [0, 0, 1000, 500],
            "a singular matrix culls nothing"
        );
    }
}
