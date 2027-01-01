//! The water surface: what `MaterialType::Water` draws, and the sea it draws it from.
//!
//! Until 2026-12-24 the water shader carried its own four waves and a constant for the sky: a game
//! could change neither, a hull floated on a sea that was not the one drawn, and the surface
//! reflected a fixed blue whatever was over it (`karayel`'s first frame: a pale, plastic sheet
//! under a sunset). A [`Water`] is the frame's water, set with
//! [`Renderer::set_water`](crate::Renderer::set_water):
//!
//! - its **waves** are a [`Sea`] — the same value anything on the CPU asks for the surface's
//!   height, so what floats sits on what is drawn;
//! - it **reflects the scene's sky** (`scene_environment`, the one function the lit shaders light
//!   by) with Fresnel's weight, and the sun as a glitter path (GGX, rougher with distance, where
//!   the waves under a pixel are averaged);
//! - it has a **body**: the colour that scatters back out of deep water, light through the crests
//!   toward the sun, and — while it is drawn blended, `albedo.a < 1` — the scene **behind** it
//!   bent by the surface and absorbed over [`clarity`](Water::clarity) metres, so a hull's
//!   underwater lines and a shore's shallows show and fade;
//! - **foam** where a crest is pulled sharp, where the water meets what stands in it, and where a
//!   game lays a **wake** ([`WakePoint`], [`Renderer::set_wake`](crate::Renderer::set_wake)): the
//!   white water a hull leaves astern and throws from its bow;
//! - it takes the **sun's shadow** (on the desktop): what stands over it darkens its glitter, the
//!   light in its body and its foam.
//!
//! The mesh is the game's: any flat grid in the XZ plane. The waves are placed in **world** space,
//! so a grid that follows the camera ([`ocean_grid`]) shows a sea that stays where it is.

use gizmo_math::{Sea, Vec3, Wave};

use crate::gpu_types::Vertex;

/// The frame's water — see the [module](self).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Water {
    /// The waves, and the still water's height.
    pub sea: Sea,
    /// The colour deep water scatters back, linear: what the sea is where nothing shows through.
    pub deep: Vec3,
    /// The colour of lit water — through a crest toward the sun, over a shallow bottom.
    pub shallow: Vec3,
    /// How far into the water one sees, metres: what is behind the surface fades to
    /// [`deep`](Self::deep) over about this distance (red first).
    pub clarity: f32,
    /// The surface's roughness at the camera, `0..1`: how tight the sun's glitter is. It grows
    /// with distance on its own.
    pub roughness: f32,
    /// How readily crests whiten, `0` (never) to `1`.
    pub foam: f32,
    /// The foam's colour, linear.
    pub foam_colour: Vec3,
    /// The strength of the ripples drawn under the waves' own detail (in the normal only), `0..`.
    pub ripples: f32,
    /// How far the scene behind the surface is bent, `0` (not at all) to about `2`.
    pub refraction: f32,
    /// Surf: the depth of water, metres, from which a bottom coming up under the surface whitens it
    /// — whole at the water's edge, where a wave runs out over the sand, thinning into lace out to
    /// this depth, in bands that wash in. `0` (the default) leaves a shore the hand's width of foam
    /// anything standing in the water has. A blended surface's only, as what is under it is.
    pub surf: f32,
    /// Whether [`surf`](Self::surf) is only about the sea's [lees](gizmo_math::Lee): whole within a
    /// lee's radius, gone an edge's width past it. What tells a shore is a face turned up under the
    /// water, and a ship's turn of bilge or a whale's back is one too: on a sea whose land has lees,
    /// this keeps the white to the land. `false` (the default) looks for a bottom everywhere.
    pub surf_in_lees: bool,
    /// How much of the sea breaks: `0` (none, the default) to `1`. The sharpest crests of its
    /// longer waves whiten, and the foam stays on the water they leave behind, thinning into lace
    /// over some four seconds. Only a sea steep enough breaks at all, and in a [`Lee`](gizmo_math::Lee)
    /// it does not. Replaces the flecks [`foam`](Self::foam) puts on the chop.
    pub whitecaps: f32,
    /// What it is like **inside**, for a camera that goes under; `None` (the default) draws the scene
    /// under the surface as if there were air there.
    pub inside: Option<Underwater>,
}

/// Water seen from inside it: what [`Water::inside`] draws once the camera is under the surface.
///
/// Every pixel whose ray starts under the waves is seen through water — a camera at the surface has
/// the waterline across its picture. What stands in the water fades into the water's own light with
/// distance (red first), and is lit less the deeper it stands; the sun comes down through the surface
/// in moving shafts, shaded by what floats over it, and draws its net of light on what is turned up.
/// The surface from below is a window: straight overhead the sky and the ships stand in it, bent, and
/// past the critical angle it is a mirror of the deep.
///
/// The desktop's. On the forward-only path (a browser's, a phone's) it draws nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Underwater {
    /// The light the water scatters toward the eye, linear, under a white sky.
    pub colour: Vec3,
    /// How far one sees, metres: what is this far off is all but the water's colour.
    pub visibility: f32,
    /// How strong the net of light on the bottom is, `0..=1`.
    pub caustics: f32,
    /// How strong the shafts of sunlight are, `0..=1`.
    pub shafts: f32,
    /// How far the water is closed over, `0..=1` ([`under_roof`](Self::under_roof)).
    pub roof: f32,
    /// What the water takes of red, green and blue, one against another
    /// ([`with_absorption`](Self::with_absorption)).
    pub absorption: Vec3,
}

impl Underwater {
    /// Water of this colour, seen through for `visibility` metres.
    #[must_use]
    pub fn new(colour: Vec3, visibility: f32) -> Self {
        Self {
            colour,
            visibility: visibility.max(0.5),
            caustics: 1.0,
            shafts: 1.0,
            roof: 0.0,
            absorption: Self::SEA,
        }
    }

    /// What clear sea water takes: the red more than twice as fast as the blue.
    pub const SEA: Vec3 = Vec3::new(2.4, 1.08, 0.95);

    /// The same water, taking this much of red, green and blue ([`SEA`](Self::SEA) by default): `1` in a
    /// channel leaves a twentieth of it at [`visibility`](Self::visibility), more takes it sooner.
    ///
    /// What [`colour`](Self::colour) cannot do: that is the light the water adds, and however red it is, the
    /// sea's water takes the red of everything in it, near ones too. Rusty or silted water takes the blue
    /// first, `Vec3::new(0.9, 1.6, 2.4)`; equal parts grey it all alike. Each at least `0.05`.
    #[must_use]
    pub fn with_absorption(mut self, absorption: Vec3) -> Self {
        self.absorption = absorption.max(Vec3::splat(0.05));
        self
    }

    /// The same water, its net of light and its shafts this strong (`0..=1` each).
    #[must_use]
    pub fn with_sunlight(mut self, caustics: f32, shafts: f32) -> Self {
        self.caustics = caustics.clamp(0.0, 1.0);
        self.shafts = shafts.clamp(0.0, 1.0);
        self
    }

    /// The same water with a roof over it, `0` (the default, the open sea) to `1` (a flooded cellar): the
    /// sky's light does not reach it, and the sun lights it only where the sun gets in. In the open sea what
    /// stands in a shadow still glows with the light scattered from the water around it, which under a roof
    /// is as dark; so without this a cistern's water shone, and darkening its colour put out the shaft
    /// through the hole in its vault with it.
    ///
    /// Something has to cast the roof's shadow: it is the sun's shadow map that says where the sun gets in,
    /// asked at the water itself. (The open sea's is asked where the light comes through the surface, bent as it
    /// is there: a hull's shadow falls right, and nothing under the surface shades the shafts.)
    /// A value between is for the way in.
    #[must_use]
    pub fn under_roof(mut self, roof: f32) -> Self {
        self.roof = roof.clamp(0.0, 1.0);
        self
    }

    /// How much of what is seen a metre of this water takes, by channel.
    fn extinction(&self) -> Vec3 {
        self.absorption.max(Vec3::splat(0.05)) * (3.0 / self.visibility.max(0.5))
    }
}

/// The most [`WakePoint`]s the water draws ([`Renderer::set_wake`](crate::Renderer::set_wake)).
pub const MAX_WAKE_POINTS: usize = 64;

/// A patch of white water: where a hull has just been, where its bow breaks the sea.
///
/// A wake is a run of these — a game drops one every few metres a ship travels, lets each
/// widen and fade as it ages, and hands the lot to
/// [`Renderer::set_wake`](crate::Renderer::set_wake) every frame. A patch [joined](Self::joined)
/// to the one before it is the end of a band that runs between the two, its width and whiteness
/// going from the one's to the other's: a trail astern and the two arms off a bow are three such
/// bands, with no scallops between their patches however far apart those are. The water breaks them up with the same drifting noise as its
/// crests' foam, lights them as it lights that, and they ride the waves: a patch is a place on
/// the sea, not a decal over it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WakePoint {
    /// Where, in the world's XZ plane.
    pub position: gizmo_math::Vec2,
    /// How far from there the white water reaches, metres.
    pub radius: f32,
    /// How white, `0` (gone) to `1`.
    pub strength: f32,
    /// Whether it is joined to the patch before it in the list: the two are the ends of one band.
    pub joined: bool,
}

impl WakePoint {
    /// A patch at `position` reaching `radius` metres, `strength` white.
    #[must_use]
    pub fn new(position: gizmo_math::Vec2, radius: f32, strength: f32) -> Self {
        Self {
            position,
            radius,
            strength,
            joined: false,
        }
    }

    /// The same patch, joined to the one before it in the list: the ends of one band.
    #[must_use]
    pub fn joined(mut self) -> Self {
        self.joined = true;
        self
    }
}

/// The most ships whose waves the water draws ([`Renderer::set_ship_waves`](crate::Renderer::set_ship_waves)).
pub const MAX_SHIPS: usize = 4;

/// The most points of a ship's track the water follows ([`ShipWaves::track`]).
pub const MAX_TRACK_POINTS: usize = 12;

/// Rows of the uniform a ship takes: what it is, the circle that holds its waves, its track.
const SHIP_ROWS: usize = 2 + MAX_TRACK_POINTS;

/// The waves a hull under way makes in the water it moves through: the wave its bow piles up and
/// throws off to either side, the same again from its stern, and behind them the pattern that
/// stands in a ship's wake — crests swept back along the two arms of a wedge (19.5° either side of
/// the track, whatever the speed: Kelvin's), and crests across the track between them, a ship's
/// speed apart (`2π·v²/g`). They are **waves**: the surface rises and falls with them and is lit
/// by their slopes. A [`WakePoint`] is the white water; a game lays both.
///
/// The pattern lies along the [`track`](Self::track) — where the bow has been — so the wake of a
/// ship that has turned bends as she did, and does not swing round with her. A game keeps the
/// track: the bow where it is, then where it was every so many metres (a ship's length or less),
/// back to as far as the waves should reach, and hands it to
/// [`Renderer::set_ship_waves`](crate::Renderer::set_ship_waves) every frame.
///
/// [`height`](Self::height) is the surface's rise at a point, the same reckoning the shader
/// draws: over still water, what is put there is at the surface (with a [`Sea`], add its height).
#[derive(Clone, Debug, PartialEq)]
pub struct ShipWaves {
    /// Where the bow has been, in the world's XZ plane: where it is first, then back along the
    /// way it came. Up to [`MAX_TRACK_POINTS`] are followed; fewer than two is no waves.
    pub track: Vec<gizmo_math::Vec2>,
    /// The ship's speed through the water, m/s: the waves' length and, by its square, their
    /// height. Under a third of a metre a second there are none.
    pub speed: f32,
    /// The hull's length on the water, metres: how far behind the bow's waves the stern's start,
    /// and the measure of how soon they die away.
    pub length: f32,
    /// A multiplier on the waves' height: `1` a hull's own (a bow wave of half a metre at 6 m/s).
    pub strength: f32,
}

impl ShipWaves {
    /// The waves of a hull `length` metres long making `speed` m/s along `track`.
    #[must_use]
    pub fn new(track: impl Into<Vec<gizmo_math::Vec2>>, speed: f32, length: f32) -> Self {
        Self {
            track: track.into(),
            speed,
            length,
            strength: 1.0,
        }
    }

    /// The same waves, `strength` times as high.
    #[must_use]
    pub fn with_strength(mut self, strength: f32) -> Self {
        self.strength = strength.max(0.0);
        self
    }

    /// The track as it is followed: its sound points, to [`MAX_TRACK_POINTS`], each with how far
    /// astern of the bow it is along the track.
    fn followed(&self) -> Vec<[f32; 3]> {
        let mut out: Vec<[f32; 3]> = Vec::new();
        for p in self.track.iter().filter(|p| p.is_finite()) {
            let along = match out.last() {
                Some(last) => {
                    let step = (*p - gizmo_math::Vec2::new(last[0], last[1])).length();
                    // (A point on top of the last gives the track no direction there.)
                    if step < 1.0e-3 {
                        continue;
                    }
                    last[2] + step
                }
                None => 0.0,
            };
            out.push([p.x, p.y, along]);
            if out.len() == MAX_TRACK_POINTS {
                break;
            }
        }
        out
    }

    /// Whether there are waves at all: a hull under way, with a track to lay them along.
    fn sound(&self) -> bool {
        self.speed.is_finite()
            && self.speed > SHIP_STILL
            && self.length.is_finite()
            && self.length > 0.0
            && self.strength > 0.0
    }

    /// The rows the shader reads (`water.wgsl`'s `ship_waves_at`): `(speed, length, strength,
    /// points)`, the circle that holds the waves `(x, z, radius)` with how far astern they reach,
    /// and the track `(x, z, metres astern)`. All zeros when there are no waves.
    fn rows(&self) -> [[f32; 4]; SHIP_ROWS] {
        let mut rows = [[0.0; 4]; SHIP_ROWS];
        let track = self.followed();
        if !self.sound() || track.len() < 2 {
            return rows;
        }
        let reach = track[track.len() - 1][2];
        rows[0] = [self.speed, self.length, self.strength, track.len() as f32];
        // The middle of the track's box, and from it the farthest point of the track with the
        // widest the wedge gets beside it.
        let (mut low, mut high) = ([f32::MAX; 2], [f32::MIN; 2]);
        for p in &track {
            for axis in 0..2 {
                low[axis] = low[axis].min(p[axis]);
                high[axis] = high[axis].max(p[axis]);
            }
        }
        let centre = [(low[0] + high[0]) * 0.5, (low[1] + high[1]) * 0.5];
        let farthest = track
            .iter()
            .map(|p| ((p[0] - centre[0]).powi(2) + (p[1] - centre[1]).powi(2)).sqrt())
            .fold(0.0, f32::max);
        let beside = ship_wedge(reach, self.length);
        rows[1] = [centre[0], centre[1], farthest + beside, reach];
        for (row, p) in rows[2..].iter_mut().zip(&track) {
            *row = [p[0], p[1], p[2], 0.0];
        }
        rows
    }

    /// How far the surface stands above still water at the world point `p` (XZ), metres: the
    /// reckoning `water.wgsl` draws.
    #[must_use]
    pub fn height(&self, p: gizmo_math::Vec2) -> f32 {
        let track = self.followed();
        if !self.sound() || track.len() < 2 {
            return 0.0;
        }
        let reach = track[track.len() - 1][2];
        // The nearest stretch of the track, and where `p` is by it: metres astern, metres abeam.
        let (mut best, mut astern, mut abeam) = (f32::MAX, 0.0, 0.0);
        for (i, pair) in track.windows(2).enumerate() {
            let a = gizmo_math::Vec2::new(pair[0][0], pair[0][1]);
            let b = gizmo_math::Vec2::new(pair[1][0], pair[1][1]);
            let len = pair[1][2] - pair[0][2];
            let dir = (b - a) / len;
            let rel = p - a;
            let t = rel.dot(dir);
            let held = t.clamp(0.0, len);
            let d = (rel - dir * held).length();
            if d < best {
                best = d;
                // Off either end of the track its line is carried on.
                let free = (i == 0 && t < 0.0) || (i + 2 == track.len() && t > len);
                let lateral = dir.x * rel.y - dir.y * rel.x;
                astern = pair[0][2] + if free { t } else { held };
                abeam = if free { lateral.abs() } else { d };
            }
        }
        ship_amplitude(self.speed, self.strength)
            * ship_pattern(astern, abeam, self.speed, self.length, reach)
    }
}

/// Under this speed, m/s, a hull makes no waves.
const SHIP_STILL: f32 = 0.3;

/// Hermite's step, as WGSL's `smoothstep`.
fn step_between(low: f32, high: f32, x: f32) -> f32 {
    let t = ((x - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How high a hull's waves stand, metres: as the square of its speed, as waves' heights go, to a
/// limit; coming in over the first metre a second.
fn ship_amplitude(speed: f32, strength: f32) -> f32 {
    strength * (0.13 * speed * speed / 9.81).min(0.9) * step_between(SHIP_STILL, 1.2, speed)
}

/// How far abeam a hull's waves reach `astern` metres behind its bow: the wedge's arm and the
/// width of the crests along it.
fn ship_wedge(astern: f32, length: f32) -> f32 {
    let astern = astern.max(0.0);
    0.3536 * astern + 3.0 * (0.08 * length + 0.10 * astern)
}

/// The waves of one end of a hull, of height 1, at `astern` metres behind that end and `abeam`
/// metres off the track (unsigned).
fn ship_end(astern: f32, abeam: f32, k0: f32, length: f32, reach: f32) -> f32 {
    let behind = astern.max(0.0);
    let start = 0.08 * length;
    // (Rounded off at the track itself, where `abeam` turns: no crease along the centreline.)
    let off = (abeam * abeam + 0.25).sqrt() - 0.5;
    let ahead = step_between(-start, 0.0, astern);
    let decay = 1.0 / (1.0 + behind / (0.5 * length)).sqrt();
    let far = 1.0 - step_between(0.6 * reach, reach, astern);
    // The arms: crests swept back, standing along the wedge's edge — and at the end itself, where
    // the edge is the track, the wave the hull piles up.
    let width = start + 0.10 * behind;
    let from_edge = (off - 0.3536 * behind) / width;
    let arms = (1.5 * k0 * (0.8165 * astern - 0.5774 * off)).cos() * (-from_edge * from_edge).exp();
    // Between them: crests across the track, a ship's speed apart, coming in behind the end.
    let across = 0.45
        * (k0 * astern + 1.0).cos()
        * (1.0 - step_between(0.5, 1.0, off / (0.3536 * behind + start)))
        * step_between(0.0, 0.5 * length, astern);
    ahead * decay * far * (arms + across)
}

/// A hull's waves of height 1: its bow's, and its stern's a length behind, lower.
fn ship_pattern(astern: f32, abeam: f32, speed: f32, length: f32, reach: f32) -> f32 {
    if astern < -0.08 * length || astern > reach || abeam > ship_wedge(astern, length) {
        return 0.0;
    }
    let k0 = 9.81 / (speed * speed);
    ship_end(astern, abeam, k0, length, reach)
        + 0.6 * ship_end(astern - length, abeam, k0, length, reach)
}

/// The ships' waves as the shader reads them: [`ShipWaves::rows`] for each of the first
/// [`MAX_SHIPS`] that makes any, and how many those are.
fn ship_rows(ships: &[ShipWaves]) -> ([[f32; 4]; MAX_SHIPS * SHIP_ROWS], [f32; 4]) {
    let mut rows = [[0.0; 4]; MAX_SHIPS * SHIP_ROWS];
    let mut count = 0;
    for ship in ships {
        let own = ship.rows();
        if own[0][3] < 2.0 {
            continue;
        }
        rows[count * SHIP_ROWS..(count + 1) * SHIP_ROWS].copy_from_slice(&own);
        count += 1;
        if count == MAX_SHIPS {
            break;
        }
    }
    (rows, [count as f32, 0.0, 0.0, 0.0])
}

/// The wake as the shader reads it: a row a patch (`x`, `z`, radius, strength), and the circle
/// that holds them all with their count — outside it a pixel does not look at any.
fn wake_rows(points: &[WakePoint]) -> ([[f32; 4]; MAX_WAKE_POINTS], [f32; 4]) {
    let mut rows = [[0.0; 4]; MAX_WAKE_POINTS];
    // A patch that is gone is left out, unless a band runs from it to the next; and a patch whose
    // band's other end was left out stands alone. A joined patch is told by a negative radius.
    let sound = |p: &WakePoint| p.radius > 0.0 && p.strength >= 0.0 && p.position.is_finite();
    let mut live: Vec<(WakePoint, bool)> = Vec::new();
    let mut before_kept = false;
    for (i, p) in points.iter().enumerate() {
        let ends_a_band = points.get(i + 1).is_some_and(|n| n.joined && sound(n));
        let kept = sound(p) && (p.strength > 0.0 || ends_a_band || (p.joined && before_kept));
        if kept && live.len() < MAX_WAKE_POINTS {
            live.push((*p, p.joined && before_kept));
        }
        before_kept = kept;
    }
    if !live.iter().any(|(p, _)| p.strength > 0.0) {
        return (rows, [0.0; 4]);
    }
    let (mut lo, mut hi) = (live[0].0.position, live[0].0.position);
    for (row, (p, joined)) in rows.iter_mut().zip(&live) {
        let radius = if *joined { -p.radius } else { p.radius };
        *row = [p.position.x, p.position.y, radius, p.strength.min(1.0)];
        lo = lo.min(p.position - gizmo_math::Vec2::splat(p.radius));
        hi = hi.max(p.position + gizmo_math::Vec2::splat(p.radius));
    }
    let centre = (lo + hi) * 0.5;
    (
        rows,
        [
            centre.x,
            centre.y,
            (hi - lo).length() * 0.5,
            live.len() as f32,
        ],
    )
}

impl Default for Water {
    /// The sea the water shader used to carry — four waves, the longest 12 m and 0.4 m high — in
    /// a temperate ocean's colours.
    fn default() -> Self {
        let wave = |x: f32, z: f32, length: f32, amplitude: f32, steepness: f32, speed: f32| Wave {
            direction: gizmo_math::Vec2::new(x, z).normalize(),
            length,
            amplitude,
            steepness: steepness * amplitude * std::f32::consts::TAU / length,
            speed,
        };
        Self::new(
            Sea::still(0.0)
                .with_wave(wave(-1.0, -0.3, 12.0, 0.40, 0.50, 1.2))
                .with_wave(wave(0.7, -1.0, 7.0, 0.22, 0.55, 1.6))
                .with_wave(wave(-0.4, 0.9, 3.5, 0.11, 0.60, 2.1))
                .with_wave(wave(-1.0, 0.2, 1.8, 0.05, 0.70, 2.8)),
        )
    }
}

impl Water {
    /// Water over `sea`, in a temperate ocean's colours.
    #[must_use]
    pub fn new(sea: Sea) -> Self {
        Self {
            sea,
            deep: Vec3::new(0.004, 0.030, 0.052),
            shallow: Vec3::new(0.02, 0.26, 0.24),
            clarity: 9.0,
            roughness: 0.07,
            foam: 0.5,
            foam_colour: Vec3::splat(0.86),
            ripples: 1.0,
            refraction: 1.0,
            surf: 0.0,
            surf_in_lees: false,
            whitecaps: 0.0,
            inside: None,
        }
    }

    /// The same water with other body colours: deep, and lit or shallow.
    #[must_use]
    pub fn with_colours(mut self, deep: Vec3, shallow: Vec3) -> Self {
        self.deep = deep;
        self.shallow = shallow;
        self
    }

    /// The same water seen `metres` into.
    #[must_use]
    pub fn with_clarity(mut self, metres: f32) -> Self {
        self.clarity = metres.max(0.05);
        self
    }

    /// The same water, its surface `roughness` rough at the camera.
    #[must_use]
    pub fn with_roughness(mut self, roughness: f32) -> Self {
        self.roughness = roughness.clamp(0.02, 1.0);
        self
    }

    /// The same water, its crests whitening as readily as `foam` says (`0..=1`).
    #[must_use]
    pub fn with_foam(mut self, foam: f32) -> Self {
        self.foam = foam.clamp(0.0, 1.0);
        self
    }

    /// The same water, `amount` of its sharpest crests breaking ([`whitecaps`](Self::whitecaps)).
    #[must_use]
    pub fn with_whitecaps(mut self, amount: f32) -> Self {
        self.whitecaps = amount.clamp(0.0, 1.0);
        self
    }

    /// The same water with [`surf`](Self::surf) over a bottom nearer than `depth` metres.
    #[must_use]
    pub fn with_surf(mut self, depth: f32) -> Self {
        self.surf = depth.max(0.0);
        self
    }

    /// The same water, its surf only about the sea's lees ([`surf_in_lees`](Self::surf_in_lees)).
    #[must_use]
    pub fn with_surf_in_lees(mut self) -> Self {
        self.surf_in_lees = true;
        self
    }

    /// The same water, seen from [inside](Self::inside) as `inside` says.
    #[must_use]
    pub fn with_inside(mut self, inside: Underwater) -> Self {
        self.inside = Some(inside);
        self
    }

    /// Whether some of what an eye here sees is seen from inside the water: it stands under the
    /// waves, or so little over them that they may cross its picture.
    #[must_use]
    pub fn may_be_inside(&self, eye: Vec3, time: f32) -> bool {
        self.inside.is_some() && eye.y < self.sea.height(eye.x, eye.z, time) + INSIDE_MARGIN
    }

    /// How much of the sun's haze in the air an eye here still sees: 1 over the water, none from
    /// [`SUNK`] metres under it, where the shafts of [`inside`](Self::inside) are the sun's haze and the
    /// water has taken what the air past it would add.
    #[cfg(any(test, not(gizmo_forward_only)))]
    pub(crate) fn sun_in_air(&self, eye: Vec3, time: f32) -> f32 {
        if self.inside.is_none() {
            return 1.0;
        }
        let depth = self.sea.height(eye.x, eye.z, time) - eye.y;
        let t = (depth / SUNK).clamp(0.0, 1.0);
        1.0 - t * t * (3.0 - 2.0 * t)
    }

    /// The same water with ripples `strength` strong.
    #[must_use]
    pub fn with_ripples(mut self, strength: f32) -> Self {
        self.ripples = strength.max(0.0);
        self
    }

    /// What the shader reads — see `water.wgsl`'s `WaterUniforms`.
    #[must_use]
    pub(crate) fn uniform(&self) -> WaterUniform {
        // Beer–Lambert over `clarity`: red goes first, blue last, as in sea water.
        let absorb = Vec3::new(1.0, 0.42, 0.30) * (3.0 / self.clarity.max(0.05));
        let mut lees = self.sea.packed_lees();
        lees[gizmo_math::sea::MAX_LEES + 1][3] = f32::from(u8::from(self.surf_in_lees));
        let inside = self
            .inside
            .unwrap_or_else(|| Underwater::new(Vec3::ZERO, 1.0));
        let extinction = inside.extinction();
        WaterUniform {
            waves: self.sea.packed(),
            shape: [
                self.sea.len() as f32,
                self.sea.level,
                self.ripples,
                self.foam,
            ],
            deep: [self.deep.x, self.deep.y, self.deep.z, self.refraction],
            shallow: [
                self.shallow.x,
                self.shallow.y,
                self.shallow.z,
                self.roughness,
            ],
            foam: [
                self.foam_colour.x,
                self.foam_colour.y,
                self.foam_colour.z,
                self.sea.max_height(),
            ],
            absorb: [absorb.x, absorb.y, absorb.z, self.surf],
            wake_bounds: [0.0; 4],
            wakes: [[0.0; 4]; MAX_WAKE_POINTS],
            lees,
            crests: [
                self.whitecaps.clamp(0.0, 1.0),
                slope_spread(&self.sea),
                wind_of(&self.sea).x,
                wind_of(&self.sea).y,
            ],
            crest_turns: crest_turns(&self.sea),
            ship_count: [0.0; 4],
            ships: [[0.0; 4]; MAX_SHIPS * SHIP_ROWS],
            inside: [
                inside.colour.x,
                inside.colour.y,
                inside.colour.z,
                inside.caustics,
            ],
            extinction: [extinction.x, extinction.y, extinction.z, inside.shafts],
            open: [1.0 - inside.roof, 0.0, 0.0, 0.0],
        }
    }
}

/// How far over the waves an eye may stand and still have some of them across its picture, metres:
/// the reach of a near plane, and what the ships' own waves may add to the sea's.
const INSIDE_MARGIN: f32 = 0.8;

/// How far under the surface the air's haze is gone from an eye's picture ([`Water::sun_in_air`]), metres.
#[cfg(any(test, not(gizmo_forward_only)))]
const SUNK: f32 = 3.0;

/// How long ago a crest stood where its foam now lies, seconds: what the shader's `CREST_LEFT` is
/// left of it at.
const CREST_AGES: [f32; 4] = [0.0, 0.9, 2.0, 3.4];

/// The way the wind that raised `sea` blows: its waves' headings, the steeper counting for more (a
/// swell from elsewhere is long and low).
pub(crate) fn wind_of(sea: &Sea) -> gizmo_math::Vec2 {
    sea.waves()
        .iter()
        .map(|w| w.direction * (w.k() * w.amplitude).powi(2))
        .sum::<gizmo_math::Vec2>()
        .normalize_or(gizmo_math::Vec2::X)
}

/// The spread (standard deviation) of the open sea's slopes.
fn slope_spread(sea: &Sea) -> f32 {
    sea.waves()
        .iter()
        .map(|w| (w.k() * w.amplitude).powi(2) * 0.5)
        .sum::<f32>()
        .sqrt()
}

/// How sharp each wave pulls the crests together, now and [`CREST_AGES`] ago, in spreads of the
/// whole sea's: two rows a wave, what `sin θ` and `cos θ` of its phase now are multiplied by —
/// `sin(θ + ω·age)` taken apart, so that the shader, which has both, works out no more sines. Waves under a dozen metres count for less and
/// under four for nothing: their crests are not the ones that break, they would be specks.
fn crest_turns(sea: &Sea) -> [[f32; 4]; gizmo_math::sea::MAX_WAVES * 2] {
    let packed = sea.packed();
    let share = |i: usize| {
        let t = ((sea.waves()[i].length - 4.0) / 8.0).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t) * packed[i * 2 + 1][2]
    };
    let spread = (0..sea.len())
        .map(|i| share(i).powi(2) * 0.5)
        .sum::<f32>()
        .sqrt()
        .max(1.0e-4);
    let mut out = [[0.0; 4]; gizmo_math::sea::MAX_WAVES * 2];
    for i in 0..sea.len() {
        for (k, age) in CREST_AGES.into_iter().enumerate() {
            let (s, c) = (packed[i * 2 + 1][1] * age).sin_cos();
            out[i * 2][k] = share(i) / spread * c;
            out[i * 2 + 1][k] = share(i) / spread * s;
        }
    }
    out
}

/// [`Water`] as the shader's uniform. Rows of four floats throughout, so the layout is the same
/// under every packing rule.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct WaterUniform {
    /// [`Sea::packed`]: two rows a wave.
    waves: [[f32; 4]; gizmo_math::sea::MAX_WAVES * 2],
    /// Wave count, still-water level, ripple strength, foam amount.
    shape: [f32; 4],
    /// Deep colour; refraction strength.
    deep: [f32; 4],
    /// Shallow colour; roughness.
    shallow: [f32; 4],
    /// Foam colour; the sea's greatest height.
    foam: [f32; 4],
    /// Absorption per metre, by channel.
    absorb: [f32; 4],
    /// The circle that holds the wake (`x`, `z`, radius) and how many patches it has.
    wake_bounds: [f32; 4],
    /// The wake's patches: `x`, `z`, radius, strength.
    wakes: [[f32; 4]; MAX_WAKE_POINTS],
    /// The sea's lees, a row of their swells, and their weather sides ([`Sea::packed_lees`]).
    lees: [[f32; 4]; gizmo_math::sea::MAX_LEES * 2 + 1],
    /// How much of the sea's sharpest crests break ([`Water::whitecaps`]), the sea's slopes'
    /// spread, the wind's heading ([`wind_of`]).
    crests: [f32; 4],
    /// [`crest_turns`].
    crest_turns: [[f32; 4]; gizmo_math::sea::MAX_WAVES * 2],
    /// How many ships make waves; 1 while the short waves are in their tiles (`crate::chop`).
    ship_count: [f32; 4],
    /// Their waves ([`ShipWaves::rows`]).
    ships: [[f32; 4]; MAX_SHIPS * SHIP_ROWS],
    /// [`Underwater::colour`]; the strength of its net of light.
    inside: [f32; 4],
    /// [`Underwater::extinction`]; the strength of its shafts.
    extinction: [f32; 4],
    /// How open to the sky it is: 1 less [`Underwater::roof`].
    open: [f32; 4],
}

/// The water's uniform buffer on group 0 (binding 18), and what is in it.
pub(crate) struct WaterState {
    pub(crate) buffer: wgpu::Buffer,
    pub(crate) water: Water,
    /// The wake as last written (`wake_rows`).
    wake: ([[f32; 4]; MAX_WAKE_POINTS], [f32; 4]),
    /// The ships' waves as last written (`ship_rows`).
    ships: ([[f32; 4]; MAX_SHIPS * SHIP_ROWS], [f32; 4]),
    /// The short waves (`crate::chop`).
    #[cfg(not(gizmo_forward_only))]
    pub(crate) chop: crate::chop::Chop,
    /// Whether a game has set its water, which is what draws them.
    pub(crate) set: bool,
    /// What puts the water before a camera inside it ([`Underwater`]), once a water has one.
    #[cfg(not(gizmo_forward_only))]
    pub(crate) inside: Option<InsidePasses>,
}

impl WaterState {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let water = Water::default();
        let buffer = wgpu::util::DeviceExt::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("water"),
                contents: bytemuck::bytes_of(&water.uniform()),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            },
        );
        Self {
            buffer,
            water,
            wake: ([[0.0; 4]; MAX_WAKE_POINTS], [0.0; 4]),
            ships: ([[0.0; 4]; MAX_SHIPS * SHIP_ROWS], [0.0; 4]),
            #[cfg(not(gizmo_forward_only))]
            chop: crate::chop::Chop::new(device),
            set: false,
            #[cfg(not(gizmo_forward_only))]
            inside: None,
        }
    }

    fn write(&self, queue: &wgpu::Queue) {
        let mut uniform = self.water.uniform();
        (uniform.wakes, uniform.wake_bounds) = self.wake;
        (uniform.ships, uniform.ship_count) = self.ships;
        uniform.ship_count[1] = f32::from(u8::from(self.set && !cfg!(gizmo_forward_only)));
        queue.write_buffer(&self.buffer, 0, bytemuck::bytes_of(&uniform));
    }

    pub(crate) fn set(&mut self, queue: &wgpu::Queue, water: Water) {
        if water != self.water || !self.set {
            self.set = true;
            self.water = water;
            self.write(queue);
        }
    }

    pub(crate) fn set_wake(&mut self, queue: &wgpu::Queue, points: &[WakePoint]) {
        let wake = wake_rows(points);
        if wake != self.wake {
            self.wake = wake;
            self.write(queue);
        }
    }

    pub(crate) fn set_ship_waves(&mut self, queue: &wgpu::Queue, ships: &[ShipWaves]) {
        let ships = ship_rows(ships);
        if ships != self.ships {
            self.ships = ships;
            self.write(queue);
        }
    }
}

/// What puts the water before a camera inside it, three full-screen passes of `water.wgsl` over the frame as
/// group 0 holds it (`Renderer::behind`), with the sun's shadow in the shadow group: the sun's shafts
/// (`fs_shafts`), marched at half the frame's size each way, their points laid together evenly
/// (`fs_shafts_even`), and the water itself (`fs_inside`), which lays them on by how far each pixel's line
/// goes. The march was the most of it at the frame's own size.
#[cfg(not(gizmo_forward_only))]
pub(crate) struct InsidePasses {
    shafts: wgpu::RenderPipeline,
    even: wgpu::RenderPipeline,
    water: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    /// Whether `water` blends over the frame — what it lets through of it, and what it adds — rather than
    /// reading a copy of it.
    blends: bool,
    /// The shafts of a frame this size, as marched and evened.
    targets: Option<((u32, u32), [wgpu::TextureView; 2])>,
    /// What is bound as the air's light where there is none.
    no_air: wgpu::TextureView,
}

/// How much sun, and how long the line was: a length in metres wants the range, not the bits.
#[cfg(not(gizmo_forward_only))]
const SHAFTS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;

#[cfg(not(gizmo_forward_only))]
impl InsidePasses {
    /// `may_blend`: whether the water is blended over the frame where the device can.
    pub(crate) fn new(
        device: &wgpu::Device,
        global: &wgpu::BindGroupLayout,
        shadow: &wgpu::BindGroupLayout,
        may_blend: bool,
    ) -> Self {
        let blends = may_blend
            && device
                .features()
                .contains(wgpu::Features::DUAL_SOURCE_BLENDING);
        let shader = crate::pipeline::shaders::load_shader_composed_with(
            device,
            "demo/assets/shaders/water.wgsl",
            include_str!("shaders/water.wgsl"),
            "Underwater Shader",
            &[(
                "INSIDE_BLENDS",
                naga_oil::compose::ShaderDefValue::Bool(blends),
            )],
        );
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("underwater shafts"),
            // The shafts, and the air's light the water is laid over (`t_air`).
            entries: &[9, 10].map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                },
                count: None,
            }),
        });
        let pipeline = |label, entry, own, format, blend, write_mask| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(global), own, Some(shadow)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_inside"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        // (a texel of no light, as wgpu clears it)
        let no_air = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("no air over the water"),
                size: wgpu::Extent3d::default(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            no_air,
            shafts: pipeline(
                "underwater shafts",
                "fs_shafts",
                None,
                SHAFTS_FORMAT,
                None,
                wgpu::ColorWrites::ALL,
            ),
            even: pipeline(
                "underwater shafts, evened",
                "fs_shafts_even",
                Some(&layout),
                SHAFTS_FORMAT,
                None,
                wgpu::ColorWrites::ALL,
            ),
            water: pipeline(
                "underwater",
                "fs_inside",
                Some(&layout),
                wgpu::TextureFormat::Rgba16Float,
                blends.then_some(wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::One,
                        dst_factor: wgpu::BlendFactor::Src1,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent::REPLACE,
                }),
                // The HDR target's alpha is the fog of war's weight, which this keeps.
                wgpu::ColorWrites::COLOR,
            ),
            layout,
            blends,
            targets: None,
        }
    }

    /// Whether the frame's colour need not be copied for it.
    pub(crate) fn blends(&self) -> bool {
        self.blends
    }

    /// Draws them over `frame`, whose size is `size`, and the air's light first (`air`, the march's texture:
    /// `volumetric.rs`) — which it lays on itself only where it [blends](Self::blends).
    pub(crate) fn record(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        (frame, size): (&wgpu::TextureView, (u32, u32)),
        global: &wgpu::BindGroup,
        shadow: &wgpu::BindGroup,
        air: Option<&wgpu::TextureView>,
    ) {
        if self.targets.as_ref().is_none_or(|t| t.0 != size) {
            let target = || {
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some("underwater shafts"),
                        size: wgpu::Extent3d {
                            width: size.0.div_ceil(2).max(1),
                            height: size.1.div_ceil(2).max(1),
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: SHAFTS_FORMAT,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                    .create_view(&wgpu::TextureViewDescriptor::default())
            };
            self.targets = Some((size, [target(), target()]));
        }
        let Some((_, [marched, even])) = &self.targets else {
            return;
        };
        // (made a frame at a time: the air's texture is another's to make again)
        let own = |shafts: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("underwater shafts"),
                layout: &self.layout,
                entries: &[(9, shafts), (10, air.unwrap_or(&self.no_air))].map(
                    |(binding, view)| wgpu::BindGroupEntry {
                        binding,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                ),
            })
        };
        let (marched_group, even_group) = (own(marched), own(even));
        let clear = wgpu::LoadOp::Clear(wgpu::Color::BLACK);
        for (label, pipeline, view, load, own) in [
            ("Underwater shafts", &self.shafts, marched, clear, None),
            (
                "Underwater shafts, evened",
                &self.even,
                even,
                clear,
                Some(&marched_group),
            ),
            (
                "Underwater",
                &self.water,
                frame,
                wgpu::LoadOp::Load,
                Some(&even_group),
            ),
        ] {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, global, &[]);
            if let Some(own) = own {
                pass.set_bind_group(1, own, &[]);
            }
            pass.set_bind_group(2, shadow, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

/// A flat grid for a sea that reaches the horizon: fine round its centre and coarser ring by ring,
/// a flat triangle list in the XZ plane at `y = 0`, facing up.
///
/// The middle is a square of `2·inner` cells a side, `cell` metres each; each of `rings` rings
/// round it doubles the cell and the reach, so `rings` rings cover `±inner·cell·2^rings` metres
/// with `4·inner²·(1 + 3·rings)` cells — eight rings round a 64-cell middle of half-metre cells
/// reach four kilometres in 100 000 triangles, where an even grid that fine would need
/// 130 million. A ring's inner edge has twice the points its own cells do: the cells along it are
/// cut into three triangles that take the extra point, so the grid has no cracks for a wave to
/// open.
///
/// Put it on an entity that follows the camera in **steps** ([`ocean_grid_step`]): the water shader
/// places its waves in world space, so the sea stays where it is while the grid moves under it,
/// and stepping by whole cells keeps a vertex from sliding along a wave (which shows as swimming).
///
/// Each vertex carries its ring's cell size (in its colour: red the size in metres, green and
/// blue zero — no painted colour is that; where two rings meet, the coarser's), and the water shader leaves out of a vertex's
/// displacement the waves too short for cells that size to carry: a ring of 32 m cells cannot
/// hold a 20 m wave, and moved by one it shows a sea that flickers as the grid steps. Those waves
/// are still in the surface's normal, pixel by pixel, for as long as a pixel resolves them.
///
/// **What it costs.** The grid is one mesh, drawn whole every frame, the three quarters of it behind the
/// camera too. That is the lesser part (0.06 ms of the 0.2 below): toward the horizon its triangles are
/// thinner than a pixel, a GPU shades four pixels for each one it touches, and so the same water is
/// shaded several times over. Measured in Karayel (2026-12-28, 1920 × 1080, RTX 4060), the water took
/// 1.3 ms on `ocean_grid(1.0, 64, 8)` and 1.1 on `ocean_grid(1.0, 32, 9)`, the same sixteen kilometres,
/// and the two seas could not be told apart by eye. A middle wider than the waves it carries are seen to
/// move is spent on nothing.
#[must_use]
pub fn ocean_grid(cell: f32, inner: u32, rings: u32) -> Vec<Vertex> {
    // Even, so a ring's hole falls on its own cells' edges.
    let inner = (inner.max(1) + inner.max(1) % 2) as i32;
    let mut out = Vec::new();
    let coarsest = cell * 2f32.powi(rings as i32);
    let vertex = |x: f32, z: f32, size: f32| {
        // Where two rings meet a point is moved by the waves both can carry, the coarser's: left its
        // own ring's on each side, the two went different ways and the sea opened between them.
        let seam = size < coarsest && x.abs().max(z.abs()) >= inner as f32 * size;
        Vertex {
            position: [x, 0.0, z],
            normal: [0.0, 1.0, 0.0],
            tex_coords: [x, z],
            color: [if seam { size * 2.0 } else { size }, 0.0, 0.0, 1.0],
            ..Vertex::default()
        }
    };
    // Counter-clockwise seen from above (+Y): (x, z), (x, z + s), (x + s, z).
    let mut tri = |a: (f32, f32), b: (f32, f32), c: (f32, f32), s: f32| {
        out.extend([
            vertex(a.0, a.1, s),
            vertex(b.0, b.1, s),
            vertex(c.0, c.1, s),
        ]);
    };
    let mut quad = |x: f32, z: f32, s: f32, split: [bool; 4]| {
        // Corners: (x, z) a, (x + s, z) b, (x + s, z + s) c, (x, z + s) d; `split` marks the edges
        // that carry a midpoint — the one toward −z, +x, +z, −x.
        let (a, b, c, d) = ((x, z), (x + s, z), (x + s, z + s), (x, z + s));
        let m = (x + s * 0.5, z + s * 0.5);
        let mids = [
            (x + s * 0.5, z),
            (x + s, z + s * 0.5),
            (x + s * 0.5, z + s),
            (x, z + s * 0.5),
        ];
        if split.iter().any(|s| *s) {
            // A fan round the middle, an edge's midpoint taken where it has one.
            let corners = [a, b, c, d];
            for e in 0..4 {
                let (p, q) = (corners[e], corners[(e + 1) % 4]);
                if split[e] {
                    tri(m, mids[e], p, s);
                    tri(m, q, mids[e], s);
                } else {
                    tri(m, q, p, s);
                }
            }
        } else {
            tri(a, d, b, s);
            tri(b, d, c, s);
        }
    };
    for i in -inner..inner {
        for j in -inner..inner {
            quad(i as f32 * cell, j as f32 * cell, cell, [false; 4]);
        }
    }
    let mut size = cell;
    for _ in 0..rings {
        // The ring: cells twice the size, from `inner` out to `2·inner` of the old cells.
        size *= 2.0;
        let hole = inner / 2; // the finer rings, in this ring's cells
        for i in -inner..inner {
            for j in -inner..inner {
                let inside = i >= -hole && i < hole && j >= -hole && j < hole;
                if inside {
                    continue;
                }
                // An edge on the hole carries the finer ring's midpoint.
                let on = |ii: i32, jj: i32| ii >= -hole && ii < hole && jj >= -hole && jj < hole;
                let split = [on(i, j - 1), on(i + 1, j), on(i, j + 1), on(i - 1, j)];
                quad(i as f32 * size, j as f32 * size, size, split);
            }
        }
    }
    out
}

/// The step an [`ocean_grid`] of this shape should follow its camera by: the cell of its fourth
/// ring (sixteen of the middle's), or of its last if it has fewer. The rings up to that one keep
/// their vertices on the same points of the sea as the grid moves; the ones beyond it are far
/// enough, and carry only waves long enough, that a step does not show — and a step no larger
/// than this keeps the camera inside the middle square, which should be at least as wide.
#[must_use]
pub fn ocean_grid_step(cell: f32, rings: u32) -> f32 {
    cell * 2f32.powi(rings.min(4) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// The sun's haze goes as the eye sinks, all of it there at the surface and none from `SUNK` metres
    /// down, and only in water that has an inside to take its place.
    #[test]
    fn the_air_s_haze_goes_as_the_eye_sinks() {
        let water = Water::new(Sea::still(2.0));
        let inside = water.with_inside(Underwater::new(Vec3::new(0.02, 0.17, 0.24), 30.0));
        let at = |water: &Water, y: f32| water.sun_in_air(Vec3::new(3.0, y, 1.0), 0.0);
        assert_eq!(at(&water, -10.0), 1.0);
        assert_eq!(at(&inside, 5.0), 1.0);
        assert_eq!(at(&inside, 2.0), 1.0);
        assert_eq!(at(&inside, 2.0 - SUNK), 0.0);
        assert_eq!(at(&inside, -10.0), 0.0);
        let down: Vec<f32> = (0..=30)
            .map(|i| at(&inside, 2.0 - 0.1 * i as f32))
            .collect();
        assert!(
            down.windows(2).all(|w| w[1] <= w[0] && w[0] - w[1] < 0.06),
            "{down:?}"
        );
    }

    /// **A sea's grid has no cracks and no gaps**: every edge inside it is shared by exactly two
    /// triangles (a T-junction, where a ring meets a finer one, would leave an edge with one), it
    /// covers the square it says it does, and every triangle faces up.
    #[test]
    fn an_ocean_grid_is_watertight_and_faces_up() {
        for (cell, inner, rings) in [
            (0.5, 8, 3),
            (1.0, 6, 5),
            (2.0, 2, 1),
            (1.0, 4, 0),
            (1.0, 3, 2),
        ] {
            let grid = ocean_grid(cell, inner, rings);
            let reach = cell * (inner + inner % 2) as f32 * 2f32.powi(rings as i32);
            let key = |v: &Vertex| {
                (
                    (v.position[0] * 64.0).round() as i64,
                    (v.position[2] * 64.0).round() as i64,
                )
            };
            let mut edges: HashMap<((i64, i64), (i64, i64)), i32> = HashMap::new();
            let mut area = 0.0f64;
            for t in grid.as_chunks::<3>().0 {
                let p = |i: usize| (f64::from(t[i].position[0]), f64::from(t[i].position[2]));
                let (a, b, c) = (p(0), p(1), p(2));
                // Up-facing in a right-handed frame: turning from +Z toward +X.
                let double = (b.1 - a.1) * (c.0 - a.0) - (b.0 - a.0) * (c.1 - a.1);
                assert!(double > 0.0, "a triangle faces down: {a:?} {b:?} {c:?}");
                area += double * 0.5;
                for (i, j) in [(0, 1), (1, 2), (2, 0)] {
                    let (u, v) = (key(&t[i]), key(&t[j]));
                    *edges.entry((u.min(v), u.max(v))).or_default() += 1;
                }
                assert!(t
                    .iter()
                    .all(|v| v.position[1] == 0.0 && v.normal == [0.0, 1.0, 0.0]));
            }
            let side = f64::from(reach) * 2.0;
            assert!(
                (area - side * side).abs() < side * side * 1e-6,
                "{cell} × {inner} × {rings}: covers {area} m² of {}",
                side * side
            );
            let lim = (reach * 64.0).round() as i64;
            let on_rim = |p: (i64, i64)| p.0.abs() == lim || p.1.abs() == lim;
            for ((u, v), n) in &edges {
                let rim = on_rim(*u) && on_rim(*v) && (u.0 == v.0 || u.1 == v.1);
                assert_eq!(
                    *n,
                    if rim { 1 } else { 2 },
                    "{cell} × {inner} × {rings}: the edge {u:?}–{v:?} is shared by {n} triangles"
                );
            }
            assert_eq!(
                ocean_grid_step(cell, rings),
                cell * 2f32.powi(rings.min(4) as i32)
            );
            // Each vertex says how big its ring's cells are: the middle's `cell`, the outermost
            // ring's `cell·2^rings`.
            let sizes = |pick: fn(f32, f32) -> f32| {
                grid.iter().map(|v| v.color[0]).fold(grid[0].color[0], pick)
            };
            assert_eq!(sizes(f32::min), cell);
            assert_eq!(sizes(f32::max), cell * 2f32.powi(rings as i32));
            assert!(grid.iter().all(|v| v.color[1] == 0.0 && v.color[2] == 0.0));
            // One point, one size, whichever triangle it is a corner of: the waves move it by its size,
            // and two sizes would open the grid there.
            let mut at_point = HashMap::new();
            for v in &grid {
                let size = *at_point.entry(key(v)).or_insert(v.color[0]);
                assert_eq!(
                    size, v.color[0],
                    "{cell} × {inner} × {rings}: at {:?}",
                    v.position
                );
            }
        }
    }

    /// A wake is packed with the circle that holds it: a pixel outside that circle looks at none of
    /// its patches. Patches that are gone are left out, and the sixty-fifth is not drawn.
    #[test]
    fn a_wake_is_packed_with_the_circle_that_holds_it() {
        use gizmo_math::Vec2;
        let (rows, bounds) = wake_rows(&[]);
        assert_eq!((rows[0], bounds), ([0.0; 4], [0.0; 4]));
        let wake = [
            WakePoint::new(Vec2::new(10.0, 0.0), 2.0, 1.0),
            WakePoint::new(Vec2::new(0.0, 0.0), 3.0, 0.0),
            WakePoint::new(Vec2::new(20.0, 0.0), 4.0, 1.5),
        ];
        let (rows, bounds) = wake_rows(&wake);
        assert_eq!(rows[0], [10.0, 0.0, 2.0, 1.0]);
        assert_eq!(
            rows[1],
            [20.0, 0.0, 4.0, 1.0],
            "the faded patch is left out"
        );
        assert_eq!(bounds[3], 2.0);
        // From x = 8 to x = 24, z = −4 to 4: every patch is inside the circle.
        assert_eq!((bounds[0], bounds[1]), (16.0, 0.0));
        for p in [&wake[0], &wake[2]] {
            assert!(
                p.position.distance(Vec2::new(bounds[0], bounds[1])) + p.radius <= bounds[2] + 1e-4
            );
        }
        let many: Vec<WakePoint> = (0..80)
            .map(|i| WakePoint::new(Vec2::new(i as f32, 0.0), 1.0, 1.0))
            .collect();
        assert_eq!(wake_rows(&many).1[3], MAX_WAKE_POINTS as f32);
    }

    /// A joined patch is packed with a negative radius; a faded patch that a band runs from is
    /// kept, as the band's end; and a patch joined to one that was left out stands alone.
    #[test]
    fn a_band_s_patches_are_packed_joined() {
        use gizmo_math::Vec2;
        let at = |x: f32, strength: f32| WakePoint::new(Vec2::new(x, 0.0), 2.0, strength);
        let band = [at(0.0, 0.0), at(5.0, 0.6).joined(), at(10.0, 1.0).joined()];
        let (rows, bounds) = wake_rows(&band);
        assert_eq!(rows[0], [0.0, 0.0, 2.0, 0.0], "the faded end of the band");
        assert_eq!(rows[1], [5.0, 0.0, -2.0, 0.6]);
        assert_eq!(rows[2], [10.0, 0.0, -2.0, 1.0]);
        assert_eq!(bounds[3], 3.0);
        // The band's first patch is not sound: the second stands alone, the third is joined to it.
        let broken = [
            WakePoint::new(Vec2::new(f32::NAN, 0.0), 2.0, 1.0),
            at(5.0, 0.6).joined(),
            at(10.0, 1.0).joined(),
        ];
        let (rows, bounds) = wake_rows(&broken);
        assert_eq!(rows[0], [5.0, 0.0, 2.0, 0.6]);
        assert_eq!(rows[1], [10.0, 0.0, -2.0, 1.0]);
        assert_eq!(bounds[3], 2.0);
        // A band wholly faded is no wake.
        assert_eq!(
            wake_rows(&[at(0.0, 0.0), at(5.0, 0.0).joined()]).1,
            [0.0; 4]
        );
    }

    /// Surf and the sea's lees reach the shader: the depth surf reaches to beside the absorption,
    /// the lees as the sea packs them. A sea saved before it had lees loads with none.
    #[test]
    fn surf_and_lees_reach_the_shader() {
        use gizmo_math::{Lee, Vec2};
        let plain = Water::new(Sea::from_wind(0.3, 8.0, 0.0));
        assert_eq!(plain.uniform().absorb[3], 0.0);
        assert_eq!(plain.uniform().lees, [[0.0; 4]; 9]);
        let lee = Lee::new(Vec2::new(5.0, -7.0), 90.0)
            .with_edge(30.0)
            .with_swell(0.25);
        let shore = Water::new(plain.sea.with_lee(lee)).with_surf(1.5);
        let u = shore.uniform();
        assert_eq!(u.absorb[3], 1.5);
        assert_eq!(u.lees[0], [5.0, -7.0, 90.0, 30.0]);
        assert_eq!(u.lees[4], [0.25, 0.0, 0.0, 0.0]);
        assert_eq!(u.lees[5][3], 0.0);
        assert_eq!(shore.with_surf_in_lees().uniform().lees[5][3], 1.0);
        assert_eq!(Water::new(Sea::still(0.0)).with_surf(-2.0).surf, 0.0);
        let mut saved = serde_json::to_value(shore.sea).expect("a sea serialises");
        saved.as_object_mut().expect("as a map").remove("lees");
        let old: Sea = serde_json::from_value(saved).expect("a sea saved before lees loads");
        assert_eq!(old, plain.sea);
    }

    /// A ship's track run straight back from a bow at the origin heading +X, a point every 20 m.
    fn straight(points: usize) -> Vec<gizmo_math::Vec2> {
        (0..points)
            .map(|i| gizmo_math::Vec2::new(-(i as f32) * 20.0, 0.0))
            .collect()
    }

    /// **A hull's waves lie astern of it, inside their wedge, as high as its speed makes them.** None
    /// ahead of the bow, none far abeam, none from a hull at rest; the bow piles the water up; the
    /// two sides are one another's mirror; along the wedge's arm the surface rises and falls; and
    /// twice the speed is four times the height.
    #[test]
    fn a_hull_s_waves_lie_astern_inside_their_wedge() {
        use gizmo_math::Vec2;
        let ship = ShipWaves::new(straight(10), 6.0, 30.0);
        let high = ship_amplitude(6.0, 1.0);
        assert!((high - 0.13 * 36.0 / 9.81).abs() < 1.0e-5, "{high}");
        assert_eq!(ship.height(Vec2::new(8.0, 0.0)), 0.0, "ahead of the bow");
        assert_eq!(ship.height(Vec2::new(-60.0, 70.0)), 0.0, "far abeam");
        assert_eq!(
            ShipWaves::new(straight(10), 0.0, 30.0).height(Vec2::new(-20.0, 5.0)),
            0.0
        );
        assert_eq!(
            ShipWaves::new(straight(1), 6.0, 30.0).height(Vec2::new(-20.0, 5.0)),
            0.0
        );
        let bow = ship.height(Vec2::ZERO);
        assert!(bow > 0.8 * high, "the bow's wave is {bow} of {high}");
        for (x, z) in [(-30.0, 9.0), (-75.0, 26.0), (-12.0, 2.0)] {
            let (port, starboard) = (ship.height(Vec2::new(x, z)), ship.height(Vec2::new(x, -z)));
            assert!(
                (port - starboard).abs() < 1.0e-5,
                "{port} and {starboard} at {x}, ±{z}"
            );
        }
        // Along the arm (19.5° off the track), from 20 m to 120 m astern: crests and troughs.
        let along: Vec<f32> = (0..200)
            .map(|i| {
                let astern = 20.0 + i as f32 * 0.5;
                ship.height(Vec2::new(-astern, 0.3536 * astern))
            })
            .collect();
        let (lowest, highest) = along
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
        assert!(
            highest > 0.3 * high && lowest < -0.3 * high,
            "along the arm the surface runs from {lowest} to {highest} (a wave of {high})"
        );
        let turns = along.windows(2).filter(|w| w[0] * w[1] < 0.0).count();
        assert!(turns >= 8, "it crosses still water {turns} times in 100 m");
        // The same point of the pattern at twice the speed: a wave four times as high. (The
        // pattern is a ship's speed squared long, so the point is four times as far.)
        let slow = ShipWaves::new(straight(10), 3.0, 30.0);
        assert!((ship_amplitude(6.0, 1.0) / ship_amplitude(3.0, 1.0) - 4.0).abs() < 1.0e-4);
        assert!(slow.height(Vec2::ZERO) > 0.0 && slow.height(Vec2::ZERO) < 0.3 * bow);
        // And twice as strong is twice as high.
        let doubled = ship
            .clone()
            .with_strength(2.0)
            .height(Vec2::new(-30.0, 9.0));
        assert!((doubled - 2.0 * ship.height(Vec2::new(-30.0, 9.0))).abs() < 1.0e-5);
    }

    /// **The waves lie along the way the ship came.** A ship that ran east and turned north leaves
    /// her older waves beside the eastward leg, where a ship that had run straight north would
    /// have none; and beside a straight stretch of a bent track the surface is what it is beside
    /// a straight track, as far astern and as far abeam.
    #[test]
    fn a_hull_s_waves_follow_the_way_she_came() {
        use gizmo_math::Vec2;
        // North (+Z) for 60 m to the bow at the origin, having come east (+X) before that.
        let mut bent: Vec<Vec2> = (0..4).map(|i| Vec2::new(0.0, -(i as f32) * 20.0)).collect();
        bent.extend((1..6).map(|i| Vec2::new(-(i as f32) * 20.0, -60.0)));
        let turned = ShipWaves::new(bent, 6.0, 30.0);
        let north: Vec<Vec2> = (0..9).map(|i| Vec2::new(0.0, -(i as f32) * 20.0)).collect();
        let never_turned = ShipWaves::new(north, 6.0, 30.0);
        // Beside the eastward leg, 50 m back along it from the turn: 110 m astern by the track.
        let old = Vec2::new(-50.0, -60.0 + 0.3536 * 110.0);
        let by_track = turned.height(old);
        let straight_one = ShipWaves::new(straight(9), 6.0, 30.0);
        let same_place = straight_one.height(Vec2::new(-110.0, 0.3536 * 110.0));
        assert!(
            (by_track - same_place).abs() < 1.0e-4 && by_track.abs() > 1.0e-3,
            "110 m astern on the arm: {by_track} by the bent track, {same_place} by a straight one"
        );
        assert_eq!(
            never_turned.height(old),
            0.0,
            "a ship that never came that way"
        );
    }

    /// The ships' waves are packed a ship to fourteen rows — what she is, the circle that holds
    /// its waves, its track with how far astern each point is — and a ship that makes none takes
    /// no rows.
    #[test]
    fn ships_waves_are_packed_with_the_circles_that_hold_them() {
        use gizmo_math::Vec2;
        let ship = ShipWaves::new(straight(20), 6.0, 30.0);
        let (rows, count) = ship_rows(&[
            ShipWaves::new(straight(5), 0.1, 30.0),
            ship.clone(),
            ShipWaves::new(vec![Vec2::ZERO], 6.0, 30.0),
        ]);
        assert_eq!(count[0], 1.0);
        assert_eq!(rows[0], [6.0, 30.0, 1.0, MAX_TRACK_POINTS as f32]);
        let reach = (MAX_TRACK_POINTS - 1) as f32 * 20.0;
        assert_eq!(rows[2], [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(rows[3], [-20.0, 0.0, 20.0, 0.0]);
        assert_eq!(rows[SHIP_ROWS - 1], [-reach, 0.0, reach, 0.0]);
        // Every point the waves reach is inside the circle.
        let [x, z, radius, astern] = rows[1];
        assert_eq!(astern, reach);
        for i in 0..400 {
            let p = Vec2::new(
                40.0 - (i % 20) as f32 * 15.0,
                (i / 20) as f32 * 10.0 - 100.0,
            );
            if ship.height(p) != 0.0 {
                let d = (p - Vec2::new(x, z)).length();
                assert!(
                    d <= radius,
                    "{p:?} has waves, {d} m from the middle of a circle of {radius}"
                );
            }
        }
        assert!(rows[SHIP_ROWS..].iter().all(|r| *r == [0.0; 4]));
        // A point laid twice gives the track no direction, and is followed once.
        let doubled = ShipWaves::new(
            vec![Vec2::ZERO, Vec2::ZERO, Vec2::new(-20.0, 0.0)],
            6.0,
            30.0,
        );
        assert_eq!(doubled.rows()[0][3], 2.0);
        assert!(doubled.height(Vec2::ZERO) > 0.0);
    }

    /// **A crest's foam is where the crest was.** What the turns give on a phase's sine and cosine
    /// is the wave's pull at each age before it, in the sea's spreads; a wave too short to break
    /// has none.
    #[test]
    fn crest_turns_look_back_along_the_waves() {
        let sea = Sea::from_wind(0.3, 12.0, 0.0);
        let (packed, turns) = (sea.packed(), crest_turns(&sea));
        let long = sea.waves()[0].length;
        assert!(long > 12.0, "the longest wave is {long} m");
        let whole = turns[0][0];
        assert!(whole > 0.0 && turns[1][0] == 0.0);
        for (k, age) in CREST_AGES.into_iter().enumerate() {
            let now = 0.7f32;
            let looked = turns[0][k] * now.sin() + turns[1][k] * now.cos();
            let then = whole * (now + packed[1][1] * age).sin();
            assert!(
                (looked - then).abs() < 1.0e-5,
                "{age} s ago: {looked} for {then}"
            );
        }
        let short = Sea::still(0.0).with_wave(gizmo_math::Wave::new(0.0, 3.0, 0.1));
        assert_eq!(crest_turns(&short)[0], [0.0; 4]);
        assert!(slope_spread(&Sea::still(0.0)) == 0.0 && slope_spread(&sea) > 0.05);
    }

    /// The uniform is rows of four floats — the size `water.wgsl` declares — and says
    /// what the water is: its waves as the sea packs them, its level, its colours.
    #[test]
    fn the_water_uniform_is_what_the_shader_declares() {
        assert_eq!(
            std::mem::size_of::<WaterUniform>(),
            (32 + 5 + 1 + 64 + 9 + 1 + 32 + 1 + MAX_SHIPS * SHIP_ROWS + 3) * 16
        );
        let sea = Sea::from_wind(0.3, 9.0, 1.5);
        let water = Water::new(sea).with_clarity(6.0).with_foam(0.25);
        let u = water.uniform();
        assert_eq!(u.waves, sea.packed());
        assert_eq!(u.shape, [12.0, 1.5, 1.0, 0.25]);
        assert_eq!(&u.deep[..3], &water.deep.to_array());
        assert!(
            (u.absorb[0] - 0.5).abs() < 1e-6,
            "red is gone in about clarity / 3"
        );
        assert!(u.absorb[0] > u.absorb[1] && u.absorb[1] > u.absorb[2]);
        // Its inside: the red goes first, two thirds of the light in a third of the visibility.
        let inside = Underwater::new(Vec3::new(0.02, 0.17, 0.24), 30.0).with_sunlight(0.6, 0.4);
        let u = water.with_inside(inside).uniform();
        assert_eq!(u.inside, [0.02, 0.17, 0.24, 0.6]);
        assert_eq!(u.extinction[3], 0.4);
        assert_eq!(u.open[0], 1.0, "the open sea has no roof");
        assert_eq!(
            water.with_inside(inside.under_roof(1.0)).uniform().open[0],
            0.0
        );
        assert!(u.extinction[0] > u.extinction[1] && u.extinction[1] > u.extinction[2]);
        // Silted water takes the blue first; none takes nothing at all, which the shader divides by.
        let silt = inside.with_absorption(Vec3::new(1.0, 1.5, 0.0));
        let u = water.with_inside(silt).uniform();
        assert!((u.extinction[0] - 0.1).abs() < 1e-6 && (u.extinction[1] - 0.15).abs() < 1e-6);
        assert!(u.extinction[2] > 0.0);
        // The default is the four waves the shader used to carry.
        let old = Water::default();
        assert_eq!(old.sea.len(), 4);
        assert!((old.sea.waves()[0].length - 12.0).abs() < 1e-6);
        assert!((old.sea.max_height() - 0.78).abs() < 1e-6);
    }

    /// The short waves follow the wind that raised the steep waves, not a long swell from elsewhere.
    #[test]
    fn a_swell_does_not_turn_the_wind() {
        let sea = Sea::still(0.0)
            .with_wave(Wave::new(1.6, 120.0, 0.4))
            .with_wave(Wave::new(0.2, 30.0, 0.5))
            .with_wave(Wave::new(-0.2, 12.0, 0.2));
        let wind = wind_of(&sea);
        assert!(wind.x > 0.98 && wind.y.abs() < 0.2, "{wind}");
        assert_eq!(wind_of(&Sea::still(0.0)), gizmo_math::Vec2::X);
    }
}
