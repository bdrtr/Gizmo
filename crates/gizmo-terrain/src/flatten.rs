//! Levelling the ground under a building: [`Flatten`] and [`HeightField::flatten`].

use gizmo_math::Vec2;

use crate::{HeightField, SampleRegion};

/// What height a footprint is levelled to.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Level {
    /// The mean of the samples the footprint levels — the ground's own height there, so as little
    /// earth moves as can.
    Mean,
    /// This height, in metres: a building that has to stand where another already does, a wall
    /// that runs at one height.
    Height(f32),
}

/// A building's footprint to level: an axis-aligned rectangle, the height it goes to, and the width
/// of the band around it over which the ground slopes back to where it was.
///
/// **Axis-aligned** because a strategy game places buildings on its grid, square to it, and an
/// axis-aligned rectangle covers whole cells: the samples levelled are exactly those of the cells
/// the footprint touches, so every point of it is level to the float. A rotated one would level
/// the cells its corners cross as well — a larger, jagged patch — and nothing needs it yet.
///
/// ```
/// use gizmo_math::Vec2;
/// use gizmo_terrain::{Flatten, HeightField, Level, TerrainGrid};
///
/// let grid = TerrainGrid::spanning(64.0, 64.0, 2.0).unwrap();
/// let mut field = HeightField::from_fn(grid, |p| 0.2 * p.x).unwrap(); // a slope
/// let done = field
///     .flatten(&Flatten::footprint(Vec2::new(10.0, 4.0), Vec2::new(8.0, 6.0)).falloff(6.0))
///     .expect("the footprint is on the field");
/// assert_eq!(field.height_at(12.5, 5.0), done.level); // level, to the float
/// assert!((done.level - 2.0).abs() < 1e-5); // the slope's mean under it
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flatten {
    /// The footprint's centre, `(x, z)` in the field's frame.
    pub centre: Vec2,
    /// Its size, metres along X and Z.
    pub size: Vec2,
    /// The height it goes to.
    pub level: Level,
    /// The band around it, metres: the ground within this distance of the levelled samples blends
    /// from the level back to its own height. 0 leaves a step.
    pub falloff: f32,
}

impl Flatten {
    /// A footprint `size` metres across centred on `centre`, levelled to its [`Level::Mean`], with
    /// no falloff band.
    #[must_use]
    pub fn footprint(centre: Vec2, size: Vec2) -> Self {
        Self {
            centre,
            size,
            level: Level::Mean,
            falloff: 0.0,
        }
    }

    /// Levelled to `level` instead.
    #[must_use]
    pub fn to(mut self, level: Level) -> Self {
        self.level = level;
        self
    }

    /// With a falloff band `metres` wide.
    #[must_use]
    pub fn falloff(mut self, metres: f32) -> Self {
        self.falloff = metres.max(0.0);
        self
    }
}

/// What [`HeightField::flatten`] did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flattened {
    /// The height the footprint is at now — where the building stands.
    pub level: f32,
    /// The samples levelled and pinned: every corner of every cell the footprint touches.
    pub footprint: SampleRegion,
    /// Every sample that may have changed, the band included: what to rebuild.
    pub changed: SampleRegion,
    /// How many samples of the footprint another footprint had pinned at another height — a building
    /// placed against a neighbour standing at another level, whose edge this one moved. 0 when the
    /// game's placement keeps footprints apart, or levels neighbours alike.
    pub moved_pinned: usize,
}

impl HeightField {
    /// Levels `flatten`'s footprint and slopes the ground around it back to its own height.
    ///
    /// - **The footprint** is levelled exactly: every sample of every cell it touches is set to the
    ///   level, so [`height_at`](Self::height_at) anywhere in it returns the level, to the float, and
    ///   so does the collider. Those samples are **pinned**.
    /// - **The band**: a sample not pinned, whose distance `d` from the levelled rectangle is less
    ///   than the falloff, goes to `level + (h − level) · s(d / falloff)`, where `s` is smoothstep:
    ///   nearest the footprint it is the level, at the band's edge its own height, and the blend
    ///   between is monotonic in `d`, with no kink at either end. The steepest the band gets is about
    ///   1.5 × the height moved ÷ the falloff, plus the ground's own slope.
    /// - **Outside the band nothing is written**, so a sample there is the same to the bit.
    ///
    /// A pinned sample is another footprint's: a later band leaves it alone, so a row of buildings
    /// stands level each. A later *footprint* that covers it levels it anyway (it is under the new
    /// building) and counts it in [`Flattened::moved_pinned`] if that moved it.
    ///
    /// `None`, and nothing changed, when the footprint is off the field.
    pub fn flatten(&mut self, flatten: &Flatten) -> Option<Flattened> {
        let half = flatten.size.abs() * 0.5;
        let footprint = self
            .grid
            .samples_around(flatten.centre - half, flatten.centre + half)?;
        let cols = self.grid.cols() as usize;
        let index = |c: u32, r: u32| r as usize * cols + c as usize;

        let level = match flatten.level {
            Level::Height(h) if h.is_finite() => h,
            // A level that is not a number would make every sample of the footprint one.
            Level::Height(_) | Level::Mean => {
                // In f64 and in a fixed order: the same footprint gives the same level, bit for bit.
                let sum: f64 = footprint
                    .samples()
                    .map(|(c, r)| f64::from(self.heights[index(c, r)]))
                    .sum();
                (sum / footprint.sample_count() as f64) as f32
            }
        };
        let mut moved_pinned = 0;
        for (c, r) in footprint.samples() {
            let i = index(c, r);
            if self.pinned[i] && self.heights[i] != level {
                moved_pinned += 1;
            }
            self.heights[i] = level;
            self.pinned[i] = true;
        }

        let mut changed = footprint;
        let falloff = flatten.falloff;
        if falloff > 0.0 && falloff.is_finite() {
            let (lo, hi) = (
                self.grid
                    .sample_xz(footprint.first_col, footprint.first_row),
                self.grid.sample_xz(footprint.last_col, footprint.last_row),
            );
            if let Some(band) = self
                .grid
                .samples_in(lo - Vec2::splat(falloff), hi + Vec2::splat(falloff))
            {
                for (c, r) in band.samples() {
                    let i = index(c, r);
                    if footprint.contains(c, r) || self.pinned[i] {
                        continue;
                    }
                    let p = self.grid.sample_xz(c, r);
                    let d = (p - p.clamp(lo, hi)).length();
                    if d >= falloff {
                        continue;
                    }
                    self.heights[i] = level + (self.heights[i] - level) * smoothstep(d / falloff);
                }
                changed = changed.union(&band);
            }
        }
        Some(Flattened {
            level,
            footprint,
            changed,
            moved_pinned,
        })
    }
}

/// `3t² − 2t³` on `0..=1`: 0 and 1 at the ends, flat at both, rising in between.
pub(crate) fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TerrainGrid;

    /// Rolling ground, 64 m at 1 m: nothing on it is level by accident.
    fn hills() -> HeightField {
        let grid = TerrainGrid::spanning(64.0, 64.0, 1.0).unwrap();
        HeightField::from_fn(grid, |p| {
            3.0 * (p.x * 0.11).sin() + 2.0 * (p.y * 0.07 + 0.4).cos() + 0.05 * p.x
        })
        .unwrap()
    }

    /// **The footprint is level exactly**: at every point of it, not only on the samples, by the
    /// height the surface is drawn at and by the collider.
    #[test]
    fn flatten_levels_the_footprint_exactly() {
        let mut field = hills();
        let job = Flatten::footprint(Vec2::new(5.3, -7.9), Vec2::new(9.0, 6.5)).falloff(5.0);
        let done = field.flatten(&job).expect("on the field");
        let collider = field.collider();
        for i in 0..=30 {
            for j in 0..=30 {
                let x = job.centre.x - job.size.x / 2.0 + job.size.x * i as f32 / 30.0;
                let z = job.centre.y - job.size.y / 2.0 + job.size.y * j as f32 / 30.0;
                assert_eq!(field.height_at(x, z), done.level, "not level at ({x}, {z})");
                use gizmo_physics_core::raycast::{Ray, Raycast};
                let (d, _) = Raycast::ray_shape(
                    &Ray::new(gizmo_math::Vec3::new(x, 50.0, z), -gizmo_math::Vec3::Y),
                    &collider.shape,
                    &Default::default(),
                )
                .expect("the ray meets the ground");
                assert!(
                    (50.0 - d - done.level).abs() < 1e-3,
                    "the collider is at {} where the ground is at {}",
                    50.0 - d,
                    done.level
                );
            }
        }
        assert!(done.footprint.samples().all(|(c, r)| field.is_pinned(c, r)));
        assert_eq!(done.moved_pinned, 0);
    }

    #[test]
    fn the_mean_level_is_the_mean_of_the_samples_levelled_and_a_height_is_that_height() {
        let before = hills();
        let mut field = before.clone();
        let done = field
            .flatten(&Flatten::footprint(
                Vec2::new(0.0, 0.0),
                Vec2::new(4.0, 4.0),
            ))
            .unwrap();
        let mean = done
            .footprint
            .samples()
            .map(|(c, r)| f64::from(before.height(c, r)))
            .sum::<f64>()
            / done.footprint.sample_count() as f64;
        assert_eq!(done.level, mean as f32);
        let done = field
            .flatten(
                &Flatten::footprint(Vec2::new(20.0, 20.0), Vec2::new(4.0, 4.0))
                    .to(Level::Height(7.25)),
            )
            .unwrap();
        assert_eq!(done.level, 7.25);
        assert_eq!(field.height_at(20.0, 20.0), 7.25);
    }

    /// **Outside the band nothing moves**, to the bit; inside the reported region is everything that
    /// did.
    #[test]
    fn flatten_leaves_the_ground_outside_the_band_untouched() {
        let before = hills();
        let mut field = before.clone();
        let job = Flatten::footprint(Vec2::new(-12.0, 9.0), Vec2::new(6.0, 10.0)).falloff(4.5);
        let done = field.flatten(&job).unwrap();
        let (lo, hi) = (
            field
                .grid()
                .sample_xz(done.footprint.first_col, done.footprint.first_row),
            field
                .grid()
                .sample_xz(done.footprint.last_col, done.footprint.last_row),
        );
        let mut moved = 0;
        for (c, r) in field.grid().all().samples() {
            let p = field.grid().sample_xz(c, r);
            let d = (p - p.clamp(lo, hi)).length();
            if d >= job.falloff {
                assert_eq!(
                    field.height(c, r).to_bits(),
                    before.height(c, r).to_bits(),
                    "({c}, {r}) is {d} m out and moved"
                );
            }
            if field.height(c, r) != before.height(c, r) {
                moved += 1;
                assert!(
                    done.changed.contains(c, r),
                    "({c}, {r}) changed outside the region reported"
                );
            }
        }
        assert!(
            moved > done.footprint.sample_count(),
            "the band moved nothing"
        );
    }

    /// **The falloff is monotonic**: going out from the footprint, sample by sample, the ground
    /// leaves the level and reaches its own height without turning back — the share of the way back
    /// to its own height grows at every step, and so does its distance from the level, on a straight
    /// slope.
    #[test]
    fn the_falloff_is_monotonic() {
        let grid = TerrainGrid::spanning(80.0, 80.0, 0.5).unwrap(); // 161 × 161, the middle is (80, 80)
        let before = HeightField::from_fn(grid, |p| 0.3 * p.x - 0.1 * p.y).unwrap();
        let mut field = before.clone();
        let done = field
            .flatten(&Flatten::footprint(Vec2::ZERO, Vec2::new(10.0, 10.0)).falloff(12.0))
            .unwrap();
        assert_eq!(
            (done.footprint.first_col, done.footprint.last_col),
            (70, 90)
        );
        for (dc, dr) in [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (-1, 1),
            (1, -1),
            (2, 1),
        ] {
            let (mut share, mut from_level) = (0.0f32, 0.0f32);
            for step in 0..40 {
                let (c, r) = (
                    (80 + dc * (10 + step)) as u32,
                    (80 + dr * (10 + step)) as u32,
                );
                if c > 160 || r > 160 {
                    break;
                }
                let (h, old) = (field.height(c, r), before.height(c, r));
                let to_level = (h - done.level).abs();
                assert!(
                    to_level >= from_level,
                    "({dc}, {dr}) step {step}: back towards the level"
                );
                if (old - done.level).abs() > 1e-3 {
                    let s = (h - done.level) / (old - done.level);
                    assert!(
                        (-1e-6..=1.0 + 1e-6).contains(&s) && s >= share - 1e-6,
                        "({dc}, {dr}) step {step}: {s} after {share}"
                    );
                    share = s;
                }
                from_level = to_level;
            }
            assert!(
                (share - 1.0).abs() < 1e-6,
                "({dc}, {dr}): the band's edge is not the old ground"
            );
        }
    }

    /// A second building beside the first leaves it level: its band does not touch pinned samples.
    #[test]
    fn a_neighbours_band_does_not_tilt_a_footprint() {
        let mut field = hills();
        let first = field
            .flatten(&Flatten::footprint(Vec2::new(0.0, 0.0), Vec2::new(6.0, 6.0)).falloff(6.0))
            .unwrap();
        let second = field
            .flatten(&Flatten::footprint(Vec2::new(9.0, 0.0), Vec2::new(6.0, 6.0)).falloff(6.0))
            .unwrap();
        assert_ne!(first.level, second.level);
        assert_eq!(second.moved_pinned, 0);
        for (c, r) in first.footprint.samples() {
            assert_eq!(
                field.height(c, r),
                first.level,
                "the first footprint's ({c}, {r}) moved"
            );
        }
        // One placed over the first's edge moves it, and says so.
        let third = field
            .flatten(
                &Flatten::footprint(Vec2::new(-4.0, 0.0), Vec2::new(4.0, 4.0))
                    .to(Level::Height(first.level + 1.0)),
            )
            .unwrap();
        assert!(third.moved_pinned > 0);
        field.unpin(first.footprint);
        assert!(!field.is_pinned(first.footprint.last_col, first.footprint.last_row));
    }

    #[test]
    fn a_footprint_off_the_field_changes_nothing() {
        let before = hills();
        let mut field = before.clone();
        assert_eq!(
            field.flatten(
                &Flatten::footprint(Vec2::new(500.0, 0.0), Vec2::new(4.0, 4.0)).falloff(3.0)
            ),
            None
        );
        assert_eq!(field, before);
    }

    #[test]
    fn smoothstep_is_flat_at_both_ends_and_rises_between() {
        assert_eq!(
            (
                smoothstep(0.0),
                smoothstep(1.0),
                smoothstep(-1.0),
                smoothstep(2.0)
            ),
            (0.0, 1.0, 0.0, 1.0)
        );
        let mut last = 0.0;
        for i in 1..=100 {
            let s = smoothstep(i as f32 / 100.0);
            assert!(s > last);
            last = s;
        }
    }
}
