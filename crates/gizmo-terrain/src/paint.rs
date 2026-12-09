//! Painted ground: how much of each ground layer — grass, dirt, rock, road — is at each sample.

use gizmo_math::Vec2;

use crate::flatten::smoothstep;
use crate::{SampleRegion, TerrainError, TerrainGrid};

/// The most layers a [`GroundPaint`] holds: what one vertex carries to the engine's ground surface
/// (`gizmo_renderer::ground`) — four weights in its colour, the first layer being what they leave.
pub const MAX_GROUND_LAYERS: u32 = 5;

/// How much of each ground layer lies at each sample of a [`TerrainGrid`]: weights that **sum to
/// one** at every sample, layer 0 everywhere to begin with.
///
/// The renderer draws them blended across each triangle (`gizmo_renderer::ground::ground_vertices`
/// puts them in the vertices); [`weight_at`](Self::weight_at) reads them between samples the same
/// way, so a simulation can ask what the ground is under a unit — a road's bonus, a field's crop —
/// with no renderer.
///
/// Painted with a [`Brush`] (a circle, or a path such as a road), or by a rule over the whole field
/// ([`paint_with`](Self::paint_with): by slope, by height). Each paints one layer in by a fraction
/// `a` at a sample: `w ← (1 − a)·w + a·e`, where `e` is all of that layer. That is "add the layer's
/// weight, then normalise", and it keeps the sum at one without a second pass.
#[derive(Clone, Debug, PartialEq)]
pub struct GroundPaint {
    grid: TerrainGrid,
    layers: u32,
    weights: Vec<f32>,
}

impl GroundPaint {
    /// `layers` ground layers over `grid`, all of it layer 0.
    ///
    /// # Errors
    ///
    /// [`TerrainError::Layers`] for no layer or more than [`MAX_GROUND_LAYERS`].
    pub fn new(grid: TerrainGrid, layers: u32) -> Result<Self, TerrainError> {
        if layers == 0 || layers > MAX_GROUND_LAYERS {
            return Err(TerrainError::Layers {
                requested: layers,
                max: MAX_GROUND_LAYERS,
            });
        }
        let mut weights = vec![0.0; grid.sample_count() * layers as usize];
        weights
            .iter_mut()
            .step_by(layers as usize)
            .for_each(|w| *w = 1.0);
        Ok(Self {
            grid,
            layers,
            weights,
        })
    }

    /// The grid the weights are on.
    #[must_use]
    pub fn grid(&self) -> &TerrainGrid {
        &self.grid
    }

    /// How many layers.
    #[must_use]
    pub fn layers(&self) -> u32 {
        self.layers
    }

    /// The weights of sample `(col, row)`, one per layer, summing to one.
    ///
    /// # Panics
    ///
    /// When the sample is off the grid.
    #[must_use]
    pub fn weights(&self, col: u32, row: u32) -> &[f32] {
        let i = self.grid.index(col, row) * self.layers as usize;
        &self.weights[i..i + self.layers as usize]
    }

    /// The weight of `layer` at `(x, z)` (field frame), between samples as the ground's triangles
    /// blend it — what is drawn there.
    ///
    /// # Panics
    ///
    /// When `layer` is not one of the paint's.
    #[must_use]
    pub fn weight_at(&self, x: f32, z: f32, layer: u32) -> f32 {
        self.check(layer);
        let (cols, n) = (self.grid.cols() as usize, self.layers as usize);
        self.grid.interpolate(x, z, |c, r| {
            self.weights[(r as usize * cols + c as usize) * n + layer as usize]
        })
    }

    /// Sets sample `(col, row)`'s weights to `weights` (one per layer; missing ones are 0), scaled
    /// to sum to one. Weights that are all zero, negative or not numbers make the sample layer 0.
    ///
    /// # Panics
    ///
    /// When the sample is off the grid.
    pub fn set_weights(&mut self, col: u32, row: u32, weights: &[f32]) {
        let n = self.layers as usize;
        let clean = |w: f32| if w.is_finite() { w.max(0.0) } else { 0.0 };
        let sum: f32 = weights.iter().take(n).map(|&w| clean(w)).sum();
        let i = self.grid.index(col, row) * n;
        let sample = &mut self.weights[i..i + n];
        for (k, w) in sample.iter_mut().enumerate() {
            *w = if sum > 0.0 {
                clean(weights.get(k).copied().unwrap_or(0.0)) / sum
            } else if k == 0 {
                1.0
            } else {
                0.0
            };
        }
    }

    /// Makes every sample all `layer`.
    ///
    /// # Panics
    ///
    /// When `layer` is not one of the paint's.
    pub fn fill(&mut self, layer: u32) {
        self.check(layer);
        let n = self.layers as usize;
        for (i, w) in self.weights.iter_mut().enumerate() {
            *w = if i % n == layer as usize { 1.0 } else { 0.0 };
        }
    }

    /// Paints `layer` in with `brush`: at a sample `d` metres from the brush's shape, by the brush's
    /// [`amount`](Brush::amount) at `d`. A sample the brush does not reach (`d ≥ radius`) is not
    /// written. Returns the samples it may have changed, `None` if it reached none.
    ///
    /// # Panics
    ///
    /// When `layer` is not one of the paint's.
    pub fn brush(&mut self, layer: u32, brush: &Brush) -> Option<SampleRegion> {
        self.check(layer);
        let (lo, hi) = brush.bounds()?;
        let region = self.grid.samples_in(lo, hi)?;
        for (c, r) in region.samples() {
            let a = brush.amount(self.grid.sample_xz(c, r));
            if a > 0.0 {
                self.paint_sample(c, r, layer, a);
            }
        }
        Some(region)
    }

    /// Paints `layer` in by `amount(x, z)` at every sample — clamped to `0..=1`, 0 leaving the sample
    /// as it is: rock on slopes, sand below a height, snow above one. The whole field may change.
    ///
    /// # Panics
    ///
    /// When `layer` is not one of the paint's.
    pub fn paint_with(&mut self, layer: u32, mut amount: impl FnMut(Vec2) -> f32) -> SampleRegion {
        self.check(layer);
        for (c, r) in self.grid.all().samples() {
            let a = amount(self.grid.sample_xz(c, r));
            let a = if a.is_finite() {
                a.clamp(0.0, 1.0)
            } else {
                0.0
            };
            if a > 0.0 {
                self.paint_sample(c, r, layer, a);
            }
        }
        self.grid.all()
    }

    fn paint_sample(&mut self, col: u32, row: u32, layer: u32, a: f32) {
        let n = self.layers as usize;
        let i = self.grid.index(col, row) * n;
        for (k, w) in self.weights[i..i + n].iter_mut().enumerate() {
            *w = (1.0 - a) * *w + if k == layer as usize { a } else { 0.0 };
        }
    }

    fn check(&self, layer: u32) {
        assert!(
            layer < self.layers,
            "ground layer {layer} of a paint with {} layers",
            self.layers
        );
    }
}

/// The shape a [`Brush`] paints around.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum BrushShape {
    /// Around one point.
    Circle(Vec2),
    /// Along a line through these points, each segment straight: a road, a river bank, a field's
    /// edge. Painted once along its whole length, so its joints are no darker than its middle.
    Path(Vec<Vec2>),
}

/// A soft brush: full strength out to `hardness · radius` from its shape, fading smoothly to nothing
/// at `radius`.
#[derive(Clone, Debug, PartialEq)]
pub struct Brush {
    /// Where it paints.
    pub shape: BrushShape,
    /// How far from the shape it reaches, metres.
    pub radius: f32,
    /// The part of the radius painted at full strength, `0..=1`: 0 fades from the middle, 1 is a hard
    /// edge.
    pub hardness: f32,
    /// How much of the layer it paints in at full strength, `0..=1`: 1 makes it all that layer.
    pub strength: f32,
}

impl Brush {
    /// A brush `radius` metres around `centre`, half hard, at full strength.
    #[must_use]
    pub fn circle(centre: Vec2, radius: f32) -> Self {
        Self {
            shape: BrushShape::Circle(centre),
            radius,
            hardness: 0.5,
            strength: 1.0,
        }
    }

    /// A brush `radius` metres either side of the line through `points`, half hard, at full strength.
    #[must_use]
    pub fn path(points: impl Into<Vec<Vec2>>, radius: f32) -> Self {
        Self {
            shape: BrushShape::Path(points.into()),
            radius,
            hardness: 0.5,
            strength: 1.0,
        }
    }

    /// With this hardness.
    #[must_use]
    pub fn hardness(mut self, hardness: f32) -> Self {
        self.hardness = hardness;
        self
    }

    /// With this strength.
    #[must_use]
    pub fn strength(mut self, strength: f32) -> Self {
        self.strength = strength;
        self
    }

    /// How far `p` is from the brush's shape, metres.
    #[must_use]
    pub fn distance(&self, p: Vec2) -> f32 {
        match &self.shape {
            BrushShape::Circle(c) => p.distance(*c),
            BrushShape::Path(points) => match points.as_slice() {
                [] => f32::INFINITY,
                [only] => p.distance(*only),
                _ => points
                    .windows(2)
                    .map(|s| distance_to_segment(p, s[0], s[1]))
                    .fold(f32::INFINITY, f32::min),
            },
        }
    }

    /// How much it paints in at `p`, `0..=strength`: the strength out to `hardness · radius`, then
    /// falling by smoothstep to exactly 0 at `radius` and beyond.
    #[must_use]
    pub fn amount(&self, p: Vec2) -> f32 {
        let radius = self.radius;
        let d = self.distance(p);
        // Written so that a NaN radius or distance paints nothing.
        if radius.is_nan() || radius <= 0.0 || d.is_nan() || d >= radius {
            return 0.0;
        }
        let strength = self.strength.clamp(0.0, 1.0);
        let inner = radius * self.hardness.clamp(0.0, 1.0);
        if d <= inner {
            return strength;
        }
        strength * (1.0 - smoothstep((d - inner) / (radius - inner)))
    }

    /// The rectangle `(min, max)` the brush reaches, or `None` for one that reaches nothing.
    fn bounds(&self) -> Option<(Vec2, Vec2)> {
        if !(self.radius > 0.0 && self.radius.is_finite()) {
            return None;
        }
        let points: &[Vec2] = match &self.shape {
            BrushShape::Circle(c) => std::slice::from_ref(c),
            BrushShape::Path(p) => p,
        };
        let (lo, hi) = points
            .iter()
            .fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(lo, hi), p| {
                (lo.min(*p), hi.max(*p))
            });
        (lo.x <= hi.x).then(|| (lo - Vec2::splat(self.radius), hi + Vec2::splat(self.radius)))
    }
}

fn distance_to_segment(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_squared();
    let t = if len2 > 0.0 {
        ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + ab * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paint() -> GroundPaint {
        GroundPaint::new(TerrainGrid::spanning(40.0, 40.0, 1.0).unwrap(), 5).unwrap()
    }

    fn sums_to_one(paint: &GroundPaint) {
        for (c, r) in paint.grid().all().samples() {
            let w = paint.weights(c, r);
            let sum: f32 = w.iter().sum();
            assert!((sum - 1.0).abs() < 1e-5, "({c}, {r}) sums to {sum}: {w:?}");
            assert!(
                w.iter().all(|&x| (0.0..=1.0).contains(&x)),
                "({c}, {r}) has a weight off 0..1: {w:?}"
            );
        }
    }

    /// **Weights sum to one** after every way of painting: brushes over each other, a path, a rule, a
    /// sample set by hand.
    #[test]
    fn paint_weights_sum_to_one() {
        let mut p = paint();
        sums_to_one(&p);
        p.brush(1, &Brush::circle(Vec2::new(3.0, -2.0), 6.0));
        p.brush(
            2,
            &Brush::circle(Vec2::new(5.0, 0.0), 4.0)
                .strength(0.6)
                .hardness(0.0),
        );
        p.brush(
            4,
            &Brush::path(
                vec![
                    Vec2::new(-20.0, -3.0),
                    Vec2::new(0.0, 1.0),
                    Vec2::new(18.0, 15.0),
                ],
                2.5,
            ),
        );
        p.paint_with(3, |q| (q.y - 10.0) / 5.0);
        p.set_weights(7, 7, &[3.0, 0.0, 1.0]);
        sums_to_one(&p);
        assert_eq!(p.weights(7, 7), &[0.75, 0.0, 0.25, 0.0, 0.0]);
        p.set_weights(8, 8, &[0.0, -1.0, f32::NAN]);
        assert_eq!(
            p.weights(8, 8),
            &[1.0, 0.0, 0.0, 0.0, 0.0],
            "nothing usable is layer 0"
        );
    }

    /// **A brush outside its radius changes nothing**, to the bit; inside, the reported region holds
    /// every sample it changed, and its middle is all its layer.
    #[test]
    fn a_brush_outside_its_radius_changes_nothing() {
        let mut before = paint();
        before.paint_with(2, |q| 0.5 + 0.4 * (q.x * 0.3).sin());
        let mut p = before.clone();
        let brush = Brush::circle(Vec2::new(-4.5, 7.25), 5.5).hardness(0.3);
        let region = p.brush(1, &brush).expect("on the field");
        for (c, r) in p.grid().all().samples() {
            let d = p.grid().sample_xz(c, r).distance(Vec2::new(-4.5, 7.25));
            let changed = p.weights(c, r) != before.weights(c, r);
            if d >= brush.radius {
                assert!(!changed, "({c}, {r}) is {d} m out and changed");
            }
            if changed {
                assert!(region.contains(c, r));
            }
        }
        let (c, r) = (15, 27); // (-5, 7): inside the hard core
        assert_eq!(p.weights(c, r)[1], 1.0);
        assert_eq!(
            p.brush(1, &Brush::circle(Vec2::new(90.0, 0.0), 3.0)),
            None,
            "off the field"
        );
    }

    /// The brush's amount falls monotonically from the core to nothing at its radius.
    #[test]
    fn a_brush_fades_from_its_core_to_its_radius() {
        let brush = Brush::circle(Vec2::ZERO, 4.0).hardness(0.25).strength(0.8);
        assert_eq!(brush.amount(Vec2::new(0.9, 0.0)), 0.8);
        let mut last = 0.8;
        for i in 0..=40 {
            let a = brush.amount(Vec2::new(1.0 + i as f32 * 0.075, 0.0));
            assert!(a <= last, "rises at {i}");
            last = a;
        }
        assert_eq!(brush.amount(Vec2::new(4.0, 0.0)), 0.0);
        assert_eq!(
            Brush::circle(Vec2::ZERO, 0.0).amount(Vec2::ZERO),
            0.0,
            "a brush of no size paints nothing"
        );
    }

    /// A path paints once along its length: its joint is no stronger than its middle.
    #[test]
    fn a_path_is_painted_once_along_its_length() {
        let mut p = GroundPaint::new(TerrainGrid::spanning(40.0, 40.0, 1.0).unwrap(), 2).unwrap();
        p.brush(
            1,
            &Brush::path(
                vec![
                    Vec2::new(-10.0, 0.0),
                    Vec2::new(0.0, 0.0),
                    Vec2::new(10.0, 0.0),
                ],
                3.0,
            )
            .strength(0.5)
            .hardness(1.0),
        );
        assert_eq!(p.weights(20, 20)[1], 0.5, "the joint");
        assert_eq!(p.weights(15, 20)[1], 0.5, "the middle of a segment");
        assert_eq!(p.weights(34, 20)[1], 0.0, "past its end");
    }

    #[test]
    fn weight_at_blends_as_the_triangles_do() {
        let mut p = GroundPaint::new(TerrainGrid::new(2, 2, Vec2::ONE).unwrap(), 2).unwrap();
        p.set_weights(1, 1, &[0.0, 1.0]);
        // On the diagonal from (0,0) to (1,1), halfway: half of each.
        assert!((p.weight_at(0.0, 0.0, 1) - 0.5).abs() < 1e-6);
        assert_eq!(p.weight_at(-0.5, -0.5, 1), 0.0);
        assert_eq!(p.weight_at(0.5, 0.5, 1), 1.0);
    }

    #[test]
    fn a_paint_has_one_to_five_layers() {
        let grid = TerrainGrid::new(2, 2, Vec2::ONE).unwrap();
        assert_eq!(
            GroundPaint::new(grid, 0),
            Err(TerrainError::Layers {
                requested: 0,
                max: 5
            })
        );
        assert_eq!(
            GroundPaint::new(grid, 6),
            Err(TerrainError::Layers {
                requested: 6,
                max: 5
            })
        );
        let mut p = GroundPaint::new(grid, 3).unwrap();
        p.fill(2);
        assert_eq!(p.weights(1, 0), &[0.0, 0.0, 1.0]);
    }
}
