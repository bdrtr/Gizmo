//! A sea: a set of Gerstner waves, as **one description** for whatever draws the water and whatever
//! floats on it.
//!
//! The water the engine drew and the water its hulls rode were two unrelated things: the surface
//! shader summed four waves written into it, and a floating hull read two sines of its own
//! (`Swell`) — a ship never sat on the wave that was drawn under it, and a game could change
//! neither sea (`karayel`, 2026-12-24). A [`Sea`] is plain data both read: the renderer packs it
//! for its water shader ([`Sea::packed`]), and anything on the CPU asks it where the surface is
//! ([`Sea::height`], [`Sea::normal`]) and gets the surface that is on screen.
//!
//! # The waves
//!
//! Each [`Wave`] is a Gerstner (trochoidal) wave: a point of the still water at `p` moves on a
//! circle — up and down by the amplitude, and back and forth along the wave's direction by
//! `steepness / k` — which pulls the crests sharp and the troughs wide as a sine does not. The
//! sea is their sum. Summed steepness of 1 is the limit where a crest folds over itself; the sea
//! scales the waves' sharpness down when they add up to more ([`Sea::sharpness`]).

use crate::portable;
use glam::{Vec2, Vec3};

/// The most waves a [`Sea`] holds — what a water shader's uniform has room for.
pub const MAX_WAVES: usize = 16;

/// Standard gravity, m/s²: sets how fast a deep-water wave of a given length travels.
const GRAVITY: f32 = 9.81;

/// One train of waves — see the [module](self).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Wave {
    /// The way it travels in the XZ plane, a unit vector (`x` along world X, `y` along world Z).
    pub direction: Vec2,
    /// Crest to crest, metres.
    pub length: f32,
    /// How far the surface rises above (and falls below) the still water, metres.
    pub amplitude: f32,
    /// How sharp its crests are, `0` (a sine) to `1` (about to fold): the horizontal sway is
    /// `steepness / k` with `k = 2π / length`.
    pub steepness: f32,
    /// How fast its crests travel, m/s.
    pub speed: f32,
}

impl Wave {
    /// A wave travelling at `heading` radians about +Y from +X (toward +Z at a quarter turn),
    /// `length` metres crest to crest and `amplitude` metres high, at the speed deep water gives a
    /// wave of that length (`√(g·length / 2π)`) and half as sharp as it can be.
    #[must_use]
    pub fn new(heading: f32, length: f32, amplitude: f32) -> Self {
        let length = length.max(1.0e-3);
        Self {
            direction: Vec2::new(portable::cos(heading), portable::sin(heading)),
            length,
            amplitude,
            steepness: 0.5,
            speed: (GRAVITY * length / std::f32::consts::TAU).sqrt(),
        }
    }

    /// The same wave, its crests `steepness` sharp (`0..=1`).
    #[must_use]
    pub fn with_steepness(mut self, steepness: f32) -> Self {
        self.steepness = steepness.clamp(0.0, 1.0);
        self
    }

    /// The same wave travelling at `speed` m/s.
    #[must_use]
    pub fn with_speed(mut self, speed: f32) -> Self {
        self.speed = speed;
        self
    }

    /// The wave number, `2π / length`.
    #[inline]
    #[must_use]
    pub fn k(&self) -> f32 {
        std::f32::consts::TAU / self.length.max(1.0e-3)
    }

    /// Its phase at the still-water point `(x, z)` at `time`: a crest where the sine of it is 1.
    #[inline]
    fn phase(&self, x: f32, z: f32, time: f32) -> f32 {
        let k = self.k();
        k * (self.direction.x * x + self.direction.y * z) - k * self.speed * time
    }
}

/// The most [`Lee`]s a sea has.
pub const MAX_LEES: usize = 4;

/// A lee: a round stretch of sheltered water — behind an island, in a bay, over a shoal — where
/// the sea's waves die down. A sea was the same sea everywhere: the swell that ran in the open ran
/// as high up a beach and into a harbour. Within [`radius`](Self::radius) less
/// [`edge`](Self::edge) of [`centre`](Self::centre) the waves stand at [`swell`](Self::swell) of
/// their height; across the edge they grow back to all of it. What floats there rides the calmer
/// water that is drawn: the lee is part of the [`Sea`] ([`Sea::with_lee`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Lee {
    /// Its middle, in the world's XZ plane.
    pub centre: Vec2,
    /// How far from there the shelter reaches, metres. `0`: no lee.
    pub radius: f32,
    /// The width of the band, inside the radius, across which the waves grow from the lee's own
    /// to the open sea's, metres.
    pub edge: f32,
    /// What is left of the waves at its heart, `0` (glass) to `1` (no shelter at all).
    pub swell: f32,
    /// Where the wind blows **to** over it, a unit vector in the XZ plane; zero for a lee that
    /// shelters every way alike ([`with_weather_side`](Self::with_weather_side)).
    #[serde(default)]
    pub downwind: Vec2,
    /// What is left of the waves on the side the wind comes from, when there is one.
    #[serde(default)]
    pub weather_swell: f32,
}

impl Lee {
    /// A lee about `centre` reaching `radius` metres, its edge the outer two fifths of that, with
    /// an eighth of the sea's height left at its heart.
    #[must_use]
    pub fn new(centre: Vec2, radius: f32) -> Self {
        let radius = radius.max(0.0);
        Self {
            centre,
            radius,
            edge: radius * 0.4,
            swell: 0.125,
            downwind: Vec2::ZERO,
            weather_swell: 0.0,
        }
    }

    /// The same lee with its edge `edge` metres wide (no wider than the lee).
    #[must_use]
    pub fn with_edge(mut self, edge: f32) -> Self {
        self.edge = edge.clamp(0.0, self.radius);
        self
    }

    /// The same lee with `swell` of the sea's height left at its heart.
    #[must_use]
    pub fn with_swell(mut self, swell: f32) -> Self {
        self.swell = swell.clamp(0.0, 1.0);
        self
    }

    /// The same lee with a weather side: an island shelters the water behind it and not the water
    /// before it, where the wind drives the sea on the rocks. `downwind` is where the wind blows
    /// to; upwind of the centre `swell` of the sea's height is left, downwind still
    /// [`swell`](Self::swell), and round the flanks the one passes into the other.
    #[must_use]
    pub fn with_weather_side(mut self, downwind: Vec2, swell: f32) -> Self {
        self.downwind = downwind.normalize_or_zero();
        self.weather_swell = swell.clamp(0.0, 1.0);
        self
    }

    /// How much of the open sea's waves stand over the point `(x, z)`: [`swell`](Self::swell) in
    /// the heart (more on its weather side, if it has one), 1 from the radius out.
    #[must_use]
    pub fn factor(&self, x: f32, z: f32) -> f32 {
        if self.radius <= 0.0 {
            return 1.0;
        }
        let smooth = |t: f32| {
            let t = t.clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let from = Vec2::new(x, z) - self.centre;
        let d = from.length();
        // (From the centre, which has no side, out to four tenths of the radius it comes in.)
        let upwind = -from.dot(self.downwind) / d.max(1.0e-3);
        let weather = smooth((upwind + 0.1) / 0.8) * smooth(d / (0.4 * self.radius));
        let faces = if self.downwind == Vec2::ZERO {
            0.0
        } else {
            weather
        };
        let swell = self.swell + (self.weather_swell - self.swell) * faces;
        let edge = self.edge.max(1.0e-3);
        swell + (1.0 - swell) * smooth((d - (self.radius - edge)) / edge)
    }
}

/// A sea — see the [module](self). Up to [`MAX_WAVES`] waves over still water at
/// [`level`](Self::level), calmer in up to [`MAX_LEES`] [`Lee`]s.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Sea {
    waves: [Wave; MAX_WAVES],
    count: u32,
    /// The still water's height, metres (world Y).
    pub level: f32,
    /// Where the water is sheltered ([`with_lee`](Self::with_lee)); a radius of 0 is none.
    #[serde(default)]
    lees: [Lee; MAX_LEES],
}

impl Default for Sea {
    /// Still water at height 0.
    fn default() -> Self {
        Self::still(0.0)
    }
}

impl Sea {
    /// Still water at `level`: no waves.
    #[must_use]
    pub fn still(level: f32) -> Self {
        Self {
            waves: [Wave::new(0.0, 1.0, 0.0); MAX_WAVES],
            count: 0,
            level,
            lees: [Lee::default(); MAX_LEES],
        }
    }

    /// The same sea with one more [`Lee`]. Past [`MAX_LEES`] it is left out.
    #[must_use]
    pub fn with_lee(mut self, lee: Lee) -> Self {
        if let Some(free) = self.lees.iter_mut().find(|l| l.radius <= 0.0) {
            *free = lee;
        }
        self
    }

    /// The sea's lees, those it has.
    pub fn lees(&self) -> impl Iterator<Item = &Lee> {
        self.lees.iter().filter(|l| l.radius > 0.0)
    }

    /// How much of the open sea's waves stand over the water that rests at `(x, z)`: 1 in the open,
    /// each [`Lee`]'s share inside it (two that overlap shelter twice).
    #[must_use]
    pub fn shelter(&self, x: f32, z: f32) -> f32 {
        self.lees.iter().map(|l| l.factor(x, z)).product()
    }

    /// The lees for a shader: a row each of `(centre.x, centre.z, radius, edge)` — the unused ones
    /// zeros, which shelter nothing — then a row of their four swells, then a row each of
    /// `(downwind.x, downwind.z, weather swell, 0)`.
    #[must_use]
    pub fn packed_lees(&self) -> [[f32; 4]; MAX_LEES * 2 + 1] {
        let mut out = [[0.0; 4]; MAX_LEES * 2 + 1];
        for (i, l) in self.lees.iter().enumerate() {
            if l.radius > 0.0 {
                out[i] = [l.centre.x, l.centre.y, l.radius, l.edge.max(1.0e-3)];
                out[MAX_LEES][i] = l.swell;
                out[MAX_LEES + 1 + i] = [l.downwind.x, l.downwind.y, l.weather_swell, 0.0];
            }
        }
        out
    }

    /// The same sea with one more wave. Past [`MAX_WAVES`] the wave is left out.
    #[must_use]
    pub fn with_wave(mut self, wave: Wave) -> Self {
        if (self.count as usize) < MAX_WAVES {
            self.waves[self.count as usize] = wave;
            self.count += 1;
        }
        self
    }

    /// The sea a steady wind raises on open water: twelve trains, the longest travelling with the
    /// wind and the shorter ones fanned further off it, their heights in the proportions of a
    /// wind sea's spectrum. `heading` is where the wind blows **to**, radians about +Y from +X;
    /// `speed` is its speed in m/s (5: a light chop of a quarter metre; 10: a two-metre sea of
    /// eighty-metre waves; 15: a gale's). `level` is the still water's height.
    ///
    /// The same wind always gives the same sea.
    #[must_use]
    pub fn from_wind(heading: f32, speed: f32, level: f32) -> Self {
        let speed = speed.max(0.0);
        let mut sea = Self::still(level);
        if speed < 0.05 {
            return sea;
        }
        // A fully developed sea (Pierson–Moskowitz): the peak wave's length and the significant
        // height (the mean of the highest third, four standard deviations of the surface).
        let peak = 0.83 * speed * speed;
        let significant = 0.21 * speed * speed / GRAVITY;
        const N: usize = 12;
        let mut waves = [Wave::new(0.0, 1.0, 0.0); N];
        let mut variance = 0.0;
        for (i, wave) in waves.iter_mut().enumerate() {
            let f = i as f32 / (N - 1) as f32;
            // From a little longer than the peak down to a fortieth of it, evenly in ratio.
            let length = (peak * 1.25 * (0.72f32).powi(i as i32)).max(0.4);
            // The spectrum's shape: below the peak a wave is as steep as any other (its height in
            // proportion to its length — the range the wind has saturated), and at the peak and
            // past it the height falls away (`exp(−1.25·(ω_p/ω)⁴)`, here on the amplitude).
            let x = length / peak;
            let amplitude = x * portable::exp(-0.625 * x * x);
            // Off the wind by the golden angle's scatter, wider for the shorter trains.
            let scatter = ((i as f32 * 0.618_034).fract() - 0.5) * 2.0;
            let spread = 0.30 + 0.95 * f;
            *wave = Wave::new(heading + scatter * spread, length, amplitude);
            variance += 0.5 * amplitude * amplitude;
        }
        let scale = significant / (4.0 * variance.sqrt()).max(1.0e-6);
        for wave in &mut waves {
            wave.amplitude *= scale;
            // As sharp as its own slope allows: a wave half as steep as the limit has half-sharp
            // crests. The sea's total is brought under the fold by `sharpness`.
            wave.steepness = (wave.k() * wave.amplitude * 3.2).clamp(0.05, 1.0);
            sea = sea.with_wave(*wave);
        }
        sea
    }

    /// The waves.
    #[must_use]
    pub fn waves(&self) -> &[Wave] {
        &self.waves[..self.count as usize]
    }

    /// The waves, to change one in place.
    pub fn waves_mut(&mut self) -> &mut [Wave] {
        &mut self.waves[..self.count as usize]
    }

    /// The factor the waves' steepness is applied by so that their sum stays under the fold
    /// (`0.95`): `1` for a sea that is nowhere near it.
    #[must_use]
    pub fn sharpness(&self) -> f32 {
        let total: f32 = self.waves().iter().map(|w| w.steepness.max(0.0)).sum();
        if total > 0.95 {
            0.95 / total
        } else {
            1.0
        }
    }

    /// Where the water that rests at `(x, z)` is at `time`, as an offset from there: sideways along
    /// each wave and up by the sum of them. The surface's shape is this over every `(x, z)` —
    /// what a vertex shader adds to a flat grid.
    #[must_use]
    pub fn displacement(&self, x: f32, z: f32, time: f32) -> Vec3 {
        let sharp = self.sharpness();
        let mut d = Vec3::ZERO;
        for w in self.waves() {
            let (s, c) = portable::sin_cos(w.phase(x, z, time));
            let sway = sharp * w.steepness / w.k() * c;
            d.x += w.direction.x * sway;
            d.z += w.direction.y * sway;
            d.y += w.amplitude * s;
        }
        // In a lee the water that rests here moves by its share of that.
        d * self.shelter(x, z)
    }

    /// The still-water point whose water is over the world point `(x, z)` at `time` — the inverse
    /// of the sideways part of [`displacement`](Self::displacement), found by a few rounds of
    /// correction (the sway is a contraction while the sea is under the fold).
    fn rest_point(&self, x: f32, z: f32, time: f32) -> (f32, f32) {
        let (mut px, mut pz) = (x, z);
        for _ in 0..8 {
            let d = self.displacement(px, pz, time);
            px = x - d.x;
            pz = z - d.z;
        }
        (px, pz)
    }

    /// The surface's height (world Y) over the world point `(x, z)` at `time` — what a hull's
    /// corner, a swimmer or a splash is compared with. On the drawn surface to within a few
    /// millimetres for any sea [`from_wind`](Self::from_wind) makes (1 mm under a five-metre gale
    /// sea).
    #[must_use]
    pub fn height(&self, x: f32, z: f32, time: f32) -> f32 {
        if self.count == 0 {
            return self.level;
        }
        let (px, pz) = self.rest_point(x, z, time);
        self.level + self.displacement(px, pz, time).y
    }

    /// The surface's unit normal over the world point `(x, z)` at `time`.
    #[must_use]
    pub fn normal(&self, x: f32, z: f32, time: f32) -> Vec3 {
        if self.count == 0 {
            return Vec3::Y;
        }
        let (px, pz) = self.rest_point(x, z, time);
        self.normal_at_rest(px, pz, time)
    }

    /// The normal of the surface point that rests at `(x, z)`: the analytic one a shader computes —
    /// the cross product of the surface's two tangents, sway included (the sum of each wave's own
    /// normal, which is often written instead, leans the wrong way by a tenth where waves cross).
    #[must_use]
    pub fn normal_at_rest(&self, x: f32, z: f32, time: f32) -> Vec3 {
        let sharp = self.sharpness();
        // (In a lee the waves are their share as high: their slopes too. The lee's own edge, tens of
        // metres wide, adds none worth counting.)
        let lee = self.shelter(x, z);
        // The tangents: ∂P/∂x = (jxx, sx, jxz) and ∂P/∂z = (jxz, sz, jzz).
        let (mut jxx, mut jzz, mut jxz, mut sx, mut sz) = (1.0f32, 1.0f32, 0.0f32, 0.0f32, 0.0f32);
        for w in self.waves() {
            let (s, c) = portable::sin_cos(w.phase(x, z, time));
            let slope = lee * w.k() * w.amplitude * c;
            let pull = lee * sharp * w.steepness * s;
            sx += w.direction.x * slope;
            sz += w.direction.y * slope;
            jxx -= pull * w.direction.x * w.direction.x;
            jzz -= pull * w.direction.y * w.direction.y;
            jxz -= pull * w.direction.x * w.direction.y;
        }
        Vec3::new(
            sz * jxz - jzz * sx,
            jzz * jxx - jxz * jxz,
            jxz * sx - sz * jxx,
        )
        .normalize_or(Vec3::Y)
    }

    /// How fast the water at the world point `(x, z)` is moving at `time`, m/s — the orbital
    /// motion that carries a floating thing back and forth as the waves pass.
    #[must_use]
    pub fn velocity(&self, x: f32, z: f32, time: f32) -> Vec3 {
        let (px, pz) = self.rest_point(x, z, time);
        let sharp = self.sharpness();
        let mut v = Vec3::ZERO;
        for w in self.waves() {
            let (s, c) = portable::sin_cos(w.phase(px, pz, time));
            let omega = w.k() * w.speed;
            let sway = sharp * w.steepness / w.k() * omega * s;
            v.x += w.direction.x * sway;
            v.z += w.direction.y * sway;
            v.y -= w.amplitude * omega * c;
        }
        v * self.shelter(px, pz)
    }

    /// The highest the surface can stand above the still water: the sum of the amplitudes. What a
    /// drawn surface's bounds are padded by.
    #[must_use]
    pub fn max_height(&self) -> f32 {
        self.waves().iter().map(|w| w.amplitude.abs()).sum()
    }

    /// The sea for a shader: two rows of four floats a wave, [`MAX_WAVES`] waves (the unused ones
    /// zero) — `(direction.x, direction.z, k, amplitude)` and `(steepness applied / k, k·speed,
    /// steepness applied, 0)` — with the steepness already scaled by
    /// [`sharpness`](Self::sharpness).
    #[must_use]
    pub fn packed(&self) -> [[f32; 4]; MAX_WAVES * 2] {
        let sharp = self.sharpness();
        let mut out = [[0.0; 4]; MAX_WAVES * 2];
        for (i, w) in self.waves().iter().enumerate() {
            let k = w.k();
            let steep = sharp * w.steepness;
            out[i * 2] = [w.direction.x, w.direction.y, k, w.amplitude];
            out[i * 2 + 1] = [steep / k, k * w.speed, steep, 0.0];
        }
        out
    }

    /// How many waves it has.
    #[must_use]
    pub fn len(&self) -> usize {
        self.count as usize
    }

    /// Whether it is still water.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **In a lee the sea is its share as high, and what floats there reads that sea.** At the
    /// lee's heart every point of the surface moves by the lee's share of what it moves by in the
    /// open; past its radius the sea is the open sea's, to the bit; across the edge the share only
    /// grows; and `height` over where a point of the calmer surface ended up is that point's height.
    #[test]
    fn a_lee_calms_the_sea_and_what_floats_rides_it() {
        let open = Sea::from_wind(0.7, 11.0, 1.0);
        let lee = Lee::new(Vec2::new(40.0, -30.0), 200.0)
            .with_edge(60.0)
            .with_swell(0.2);
        let sea = open.with_lee(lee);
        assert_eq!(sea.lees().count(), 1);
        assert_eq!(open.lees().count(), 0);
        let mut worst = 0.0f32;
        for i in 0..200 {
            let a = i as f32 * 0.61;
            let t = i as f32 * 0.43;
            // In the heart: within 140 m of the centre.
            let r = (i % 14) as f32 * 10.0;
            let (x, z) = (40.0 + a.cos() * r, -30.0 + a.sin() * r);
            let (calm, full) = (sea.displacement(x, z, t), open.displacement(x, z, t));
            assert!(
                (calm - full * 0.2).length() < 1.0e-5,
                "{calm:?} of {full:?}"
            );
            assert!((sea.velocity(x, z, t).y.abs()) <= open.max_height() * 3.0);
            // Past the radius: the open sea.
            let far = 200.0 + (i % 9) as f32 * 30.0;
            let (x, z) = (40.0 + a.cos() * far, -30.0 + a.sin() * far);
            assert_eq!(sea.displacement(x, z, t), open.displacement(x, z, t));
            assert_eq!(sea.normal_at_rest(x, z, t), open.normal_at_rest(x, z, t));
            // Anywhere, the edge included: what is asked for is on the surface that is drawn.
            let anywhere = (i % 26) as f32 * 10.0;
            let (x, z) = (40.0 + a.cos() * anywhere, -30.0 + a.sin() * anywhere);
            let d = sea.displacement(x, z, t);
            worst = worst.max((sea.height(x + d.x, z + d.z, t) - (1.0 + d.y)).abs());
        }
        assert!(
            worst < 5.0e-3,
            "the height is {worst} m off the calmer surface"
        );
        let mut last = 0.0;
        for step in 0..=60 {
            let f = lee.factor(40.0 + 130.0 + step as f32 * 1.5, -30.0);
            assert!(
                f >= last && (0.2..=1.0).contains(&f),
                "the share across the edge: {f}"
            );
            last = f;
        }
        assert_eq!(lee.factor(40.0, -30.0), 0.2);
        assert_eq!(last, 1.0);
        // A flatter sea is a flatter normal.
        let steep = |s: &Sea| {
            (0..100)
                .map(|i| 1.0 - s.normal_at_rest(40.0 + i as f32 * 0.9, -30.0, 3.0).y)
                .sum::<f32>()
        };
        assert!(steep(&sea) < 0.2 * steep(&open));
        // As a shader reads them; a fifth lee is left out.
        let packed = sea.packed_lees();
        assert_eq!(packed[0], [40.0, -30.0, 200.0, 60.0]);
        assert_eq!(packed[1], [0.0; 4]);
        assert_eq!(packed[MAX_LEES], [0.2, 0.0, 0.0, 0.0]);
        let crowded = (0..6).fold(open, |s, i| {
            s.with_lee(Lee::new(Vec2::splat(i as f32 * 1000.0), 10.0))
        });
        assert_eq!(crowded.lees().count(), MAX_LEES);
    }

    /// **An island shelters the water behind it, not the water before it.** With a weather side the
    /// share left is the lee's own downwind and the weather side's upwind, passes from one to the
    /// other round the flank without a step, and is still the open sea past the radius.
    #[test]
    fn a_lee_with_a_weather_side_leaves_the_sea_on_it() {
        let wind = Vec2::new(0.6, 0.8);
        let round = Lee::new(Vec2::new(10.0, 20.0), 300.0)
            .with_edge(100.0)
            .with_swell(0.1);
        let lee = round.with_weather_side(wind * 7.0, 0.6);
        let at = |l: &Lee, way: Vec2, d: f32| l.factor(10.0 + way.x * d, 20.0 + way.y * d);
        assert!((at(&lee, wind, 180.0) - 0.1).abs() < 1.0e-6);
        assert!((at(&lee, -wind, 180.0) - 0.6).abs() < 1.0e-6);
        assert!((at(&round, -wind, 180.0) - 0.1).abs() < 1.0e-6);
        assert_eq!(at(&lee, -wind, 300.0), 1.0);
        let mut last = at(&lee, wind, 180.0);
        for step in 1..=180 {
            let a = (step as f32).to_radians();
            let way = Vec2::new(
                wind.x * a.cos() - wind.y * a.sin(),
                wind.x * a.sin() + wind.y * a.cos(),
            );
            let f = at(&lee, way, 180.0);
            assert!(
                f >= last - 1.0e-6 && f - last < 0.02,
                "a step at {step}°: {last} to {f}"
            );
            last = f;
        }
        let packed = Sea::still(0.0).with_lee(lee).packed_lees();
        assert!((packed[MAX_LEES + 1][0] - 0.6).abs() < 1.0e-6);
        assert_eq!(packed[MAX_LEES + 1][2], 0.6);
    }

    /// **What floats reads the surface that is drawn.** The drawn surface is a flat grid moved by
    /// `displacement`; `height` over where a grid point ended up is that point's height — for a
    /// gale's sea as for a chop, to a few millimetres.
    #[test]
    fn the_height_asked_for_is_on_the_drawn_surface() {
        for wind in [4.0, 9.0, 16.0] {
            let sea = Sea::from_wind(0.7, wind, 2.0);
            assert_eq!(sea.len(), 12);
            let mut worst = 0.0f32;
            for i in 0..400 {
                let (x, z) = (i as f32 * 3.7 - 600.0, (i * 7 % 113) as f32 * 5.3 - 250.0);
                let t = i as f32 * 0.37;
                let d = sea.displacement(x, z, t);
                let h = sea.height(x + d.x, z + d.z, t);
                worst = worst.max((h - (2.0 + d.y)).abs());
            }
            assert!(
                worst < 3.0e-3,
                "a {wind} m/s sea: the height is {worst} m off the surface"
            );
        }
    }

    /// The normal is the surface's: it agrees with the slope of `height` taken by differences.
    #[test]
    fn the_normal_is_the_slope_of_the_height() {
        let sea = Sea::from_wind(-0.4, 10.0, 0.0);
        for i in 0..50 {
            let (x, z, t) = (i as f32 * 11.0, i as f32 * -4.3, i as f32 * 0.9);
            let e = 0.02;
            let dx = (sea.height(x + e, z, t) - sea.height(x - e, z, t)) / (2.0 * e);
            let dz = (sea.height(x, z + e, t) - sea.height(x, z - e, t)) / (2.0 * e);
            let by_slope = Vec3::new(-dx, 1.0, -dz).normalize();
            let n = sea.normal(x, z, t);
            assert!(
                n.dot(by_slope) > 0.9995,
                "at ({x}, {z}): {n:?} against the slope's {by_slope:?}"
            );
        }
    }

    /// A wave travels the way it points, at its speed: the crest is found that far on a second
    /// later. And a wind's sea runs with the wind.
    #[test]
    fn a_wave_travels_the_way_it_points() {
        let wave = Wave::new(0.0, 20.0, 0.5).with_steepness(0.0);
        let sea = Sea::still(0.0).with_wave(wave);
        let crest = |t: f32| {
            (0..2000)
                .map(|i| i as f32 * 0.01)
                .max_by(|a, b| sea.height(*a, 0.0, t).total_cmp(&sea.height(*b, 0.0, t)))
                .unwrap()
        };
        let moved = crest(1.0) - crest(0.0);
        assert!(
            (moved - wave.speed).abs() < 0.03,
            "the crest moved {moved} m in a second; the wave's speed is {}",
            wave.speed
        );
        assert!((wave.speed - 5.588).abs() < 0.01, "√(g·20 / 2π)");
        let windy = Sea::from_wind(1.2, 8.0, 0.0);
        let along = Vec2::new(1.2f32.cos(), 1.2f32.sin());
        assert!(windy.waves()[0].direction.dot(along) > 0.9);
        assert!(windy.waves().iter().all(|w| w.direction.dot(along) > 0.0));
    }

    /// A wind sea is as high as its wind makes it, and never folds over itself: the map from
    /// still water to the surface keeps its orientation everywhere.
    #[test]
    fn a_wind_sea_is_as_high_as_its_wind_and_does_not_fold() {
        for (wind, significant) in [(5.0, 0.535), (10.0, 2.14), (15.0, 4.82)] {
            let sea = Sea::from_wind(0.0, wind, 0.0);
            // Four standard deviations of the surface.
            let n = 4000;
            let mean_square: f32 = (0..n)
                .map(|i| {
                    let h = sea
                        .displacement(i as f32 * 13.7, (i * 31 % 977) as f32 * 9.1, 0.0)
                        .y;
                    h * h
                })
                .sum::<f32>()
                / n as f32;
            let measured = 4.0 * mean_square.sqrt();
            assert!(
                (measured - significant).abs() < significant * 0.12,
                "{wind} m/s: significant height {measured}, expected {significant}"
            );
            assert!(sea.sharpness() <= 1.0);
            let mut least = f32::MAX;
            for i in 0..3000 {
                let (x, z) = (i as f32 * 1.9, (i * 17 % 251) as f32 * 2.3);
                let e = 0.05;
                let at = |x: f32, z: f32| {
                    let d = sea.displacement(x, z, 3.0);
                    Vec2::new(x + d.x, z + d.z)
                };
                let (a, b) = (at(x + e, z) - at(x - e, z), at(x, z + e) - at(x, z - e));
                least = least.min((a.x * b.y - a.y * b.x) / (4.0 * e * e));
            }
            assert!(
                least > 0.0,
                "{wind} m/s: the surface folds (jacobian {least})"
            );
        }
    }

    /// The packing a shader reads: direction, wave number, amplitude; sway, angular speed.
    #[test]
    fn a_sea_packs_its_waves_for_a_shader() {
        let sea = Sea::still(0.0).with_wave(
            Wave::new(0.0, std::f32::consts::TAU, 0.5)
                .with_steepness(0.4)
                .with_speed(2.0),
        );
        let p = sea.packed();
        assert_eq!(p[0], [1.0, 0.0, 1.0, 0.5]);
        assert_eq!(p[1], [0.4, 2.0, 0.4, 0.0]);
        assert_eq!(p[2], [0.0; 4]);
        assert_eq!(Sea::still(3.0).height(5.0, 5.0, 1.0), 3.0);
        assert_eq!(Sea::still(3.0).normal(5.0, 5.0, 1.0), Vec3::Y);
        // Seventeen waves: the last is left out.
        let mut full = Sea::still(0.0);
        for i in 0..17 {
            full = full.with_wave(Wave::new(i as f32, 10.0, 0.1));
        }
        assert_eq!(full.len(), MAX_WAVES);
    }
}
