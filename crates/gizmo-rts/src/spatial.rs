//! Where things are, for game logic: "the nearest enemy within 10 m", "the units in this circle" —
//! without a physics body.
//!
//! The physics broadphase answers those questions for bodies (`gizmo_physics_core`'s
//! `SpatialHash`), and a strategy game's units are not bodies: they walk on a navigation grid and
//! never collide. A [`PointGrid`] holds plain points, each with the game's own key, bucketed in
//! square cells on the ground (XZ). Rebuild it once a step from where things stand, then ask it.
//!
//! **Deterministic.** A query visits the cells it overlaps in a fixed order and breaks every tie by
//! key, so the same points give the same answer on every machine — what a lockstep or replayed
//! simulation needs. Give it keys the game owns (a simulation id), not `Entity`: entity numbers
//! differ between processes.

use std::collections::HashMap;

use gizmo_math::{Vec2, Vec3};

/// Points on the ground, each with a key, bucketed in cells `cell` metres wide.
#[derive(Clone, Debug)]
pub struct PointGrid<K> {
    cell: f32,
    buckets: HashMap<(i32, i32), Vec<(K, Vec2)>>,
    len: usize,
}

impl<K: Copy + Ord> PointGrid<K> {
    /// An empty grid of cells `cell` metres wide (at least a centimetre). About the radius most
    /// queries ask for is a good width: a query then visits a few cells, each holding a few points.
    pub fn new(cell: f32) -> Self {
        Self {
            cell: cell.max(0.01),
            buckets: HashMap::new(),
            len: 0,
        }
    }

    /// The cells' width, metres.
    pub fn cell(&self) -> f32 {
        self.cell
    }

    /// How many points it holds.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Forgets every point (keeping the memory, for a rebuild).
    pub fn clear(&mut self) {
        for bucket in self.buckets.values_mut() {
            bucket.clear();
        }
        self.len = 0;
    }

    /// Adds `key` at `at` (its height is ignored).
    pub fn insert(&mut self, key: K, at: Vec3) {
        let p = Vec2::new(at.x, at.z);
        self.buckets.entry(self.key(p)).or_default().push((key, p));
        self.len += 1;
    }

    /// Replaces every point with `points`.
    pub fn rebuild(&mut self, points: impl IntoIterator<Item = (K, Vec3)>) {
        self.clear();
        for (key, at) in points {
            self.insert(key, at);
        }
    }

    /// Every point within `radius` of `centre` (on the ground), with its distance, in key order.
    pub fn within(&self, centre: Vec3, radius: f32) -> Vec<(K, f32)> {
        let mut found = Vec::new();
        self.visit(centre, radius, |key, d| found.push((key, d)));
        found.sort_by_key(|f| f.0);
        found
    }

    /// The point nearest `centre` within `radius` that `wanted` accepts, with its distance; ties by
    /// key.
    pub fn nearest(
        &self,
        centre: Vec3,
        radius: f32,
        mut wanted: impl FnMut(K) -> bool,
    ) -> Option<(K, f32)> {
        let mut best: Option<(K, f32)> = None;
        self.visit(centre, radius, |key, d| {
            let better = best.is_none_or(|(bk, bd)| d < bd || (d == bd && key < bk));
            if better && wanted(key) {
                best = Some((key, d));
            }
        });
        best
    }

    /// Calls `f` with every point within `radius` of `centre` and its distance, cell by cell in a
    /// fixed order.
    fn visit(&self, centre: Vec3, radius: f32, mut f: impl FnMut(K, f32)) {
        if radius < 0.0 || self.len == 0 {
            return;
        }
        let c = Vec2::new(centre.x, centre.z);
        let (lo, hi) = (
            self.key(c - Vec2::splat(radius)),
            self.key(c + Vec2::splat(radius)),
        );
        let r2 = radius * radius;
        for x in lo.0..=hi.0 {
            for z in lo.1..=hi.1 {
                let Some(bucket) = self.buckets.get(&(x, z)) else {
                    continue;
                };
                for &(key, p) in bucket {
                    let d2 = p.distance_squared(c);
                    if d2 <= r2 {
                        f(key, d2.sqrt());
                    }
                }
            }
        }
    }

    fn key(&self, p: Vec2) -> (i32, i32) {
        (
            (p.x / self.cell).floor() as i32,
            (p.y / self.cell).floor() as i32,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> PointGrid<u32> {
        let mut g = PointGrid::new(4.0);
        g.rebuild([
            (3, Vec3::new(0.0, 0.0, 0.0)),
            (1, Vec3::new(5.0, 9.0, 0.0)),
            (2, Vec3::new(-3.0, 0.0, 4.0)),
            (7, Vec3::new(30.0, 0.0, 30.0)),
        ]);
        g
    }

    #[test]
    fn within_finds_the_points_in_the_circle_in_key_order() {
        let found: Vec<u32> = grid()
            .within(Vec3::ZERO, 6.0)
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        assert_eq!(
            found,
            [1, 2, 3],
            "the far one is left out; height does not count"
        );
    }

    #[test]
    fn nearest_takes_the_closest_the_filter_accepts() {
        let g = grid();
        assert_eq!(
            g.nearest(Vec3::new(4.0, 0.0, 0.0), 10.0, |_| true)
                .map(|(k, _)| k),
            Some(1)
        );
        assert_eq!(
            g.nearest(Vec3::new(4.0, 0.0, 0.0), 10.0, |k| k != 1)
                .map(|(k, _)| k),
            Some(3)
        );
        assert_eq!(
            g.nearest(Vec3::new(4.0, 0.0, 0.0), 0.5, |_| true),
            None,
            "nothing that near"
        );
    }

    #[test]
    fn a_tie_goes_to_the_smaller_key_whatever_the_order_of_insertion() {
        let mut g = PointGrid::new(2.0);
        g.rebuild([
            (9, Vec3::new(1.0, 0.0, 0.0)),
            (4, Vec3::new(-1.0, 0.0, 0.0)),
        ]);
        assert_eq!(
            g.nearest(Vec3::ZERO, 5.0, |_| true).map(|(k, _)| k),
            Some(4)
        );
        g.rebuild([
            (4, Vec3::new(-1.0, 0.0, 0.0)),
            (9, Vec3::new(1.0, 0.0, 0.0)),
        ]);
        assert_eq!(
            g.nearest(Vec3::ZERO, 5.0, |_| true).map(|(k, _)| k),
            Some(4)
        );
    }

    /// The roadmap's measure: 600 units, each asking for its nearest enemy within 10 m, as one step
    /// would. Printed, not asserted (a test's time depends on the machine); the release bench is
    /// `spatial_bench`.
    #[test]
    fn six_hundred_units_each_find_their_nearest_enemy() {
        let units: Vec<(u32, Vec3)> = (0..600u32)
            .map(|i| {
                (
                    i,
                    Vec3::new((i % 30) as f32 * 3.0, 0.0, (i / 30) as f32 * 3.0),
                )
            })
            .collect();
        let mut g = PointGrid::new(10.0);
        g.rebuild(units.iter().copied());
        let enemy = |a: u32, b: u32| (a % 2) != (b % 2);
        let found = units
            .iter()
            .filter(|&&(me, at)| g.nearest(at, 10.0, |k| enemy(me, k)).is_some())
            .count();
        assert_eq!(found, 600, "every unit has an enemy beside it");
    }
}
