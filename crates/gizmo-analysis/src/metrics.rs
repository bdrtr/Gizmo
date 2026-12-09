//! The metric store — counter, gauge and sample series.
//!
//! Each metric keeps its last `capacity` values in a ring buffer, over which full statistics
//! (min/max/mean/std-dev/p50/p95/p99) can be computed. That is the basis for analysing "the
//! smallest detail" as a time series: name any measurement, record it, and read trends and spikes
//! out of its history.

use std::collections::BTreeMap;
use std::collections::HashSet;
use std::collections::VecDeque;

/// A metric's kind — what decides how it is interpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricKind {
    /// A monotonically increasing total; each frame's *delta* is what gets sampled.
    Counter,
    /// An instantaneous value (entity count, memory, temperature, …).
    Gauge,
    /// A measurement or timing sample (ms, iterations, …) — for statistics.
    Sample,
}

impl MetricKind {
    /// The kind's name as it appears in exports (`"counter"`, `"gauge"`, `"sample"`).
    pub fn as_str(&self) -> &'static str {
        match self {
            MetricKind::Counter => "counter",
            MetricKind::Gauge => "gauge",
            MetricKind::Sample => "sample",
        }
    }
}

/// The summary statistics computed over one metric's history.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stats {
    /// How many values the statistics were computed over — the ring's length, not the number of
    /// times the metric was ever written.
    pub count: usize,
    /// The most recent value.
    pub last: f64,
    /// The smallest value in the ring.
    pub min: f64,
    /// The largest value in the ring.
    pub max: f64,
    /// The arithmetic mean.
    pub mean: f64,
    /// The population standard deviation (divided by `count`, not `count - 1`).
    pub stddev: f64,
    /// The median.
    pub p50: f64,
    /// The 95th percentile — where a frame-time series shows its hitches.
    pub p95: f64,
    /// The 99th percentile.
    pub p99: f64,
}

impl Stats {
    /// The zero statistics, for an empty series.
    pub fn empty() -> Self {
        Stats {
            count: 0,
            last: 0.0,
            min: 0.0,
            max: 0.0,
            mean: 0.0,
            stddev: 0.0,
            p50: 0.0,
            p95: 0.0,
            p99: 0.0,
        }
    }
}

/// A single named metric series (a ring buffer).
#[derive(Debug, Clone)]
pub struct MetricSeries {
    /// How this series is interpreted, fixed when it was first written. A later write of a
    /// different kind warns once rather than reinterpreting the history.
    pub kind: MetricKind,
    ring: VecDeque<f64>,
    capacity: usize,
    /// The cumulative total of a Counter (used to compute the delta).
    total: f64,
    /// The raw total added to a Counter during the last frame (for measuring the delta).
    accum_this_frame: f64,
}

impl MetricSeries {
    fn new(kind: MetricKind, capacity: usize) -> Self {
        MetricSeries {
            kind,
            ring: VecDeque::with_capacity(capacity.min(1024)),
            capacity: capacity.max(1),
            total: 0.0,
            accum_this_frame: 0.0,
        }
    }

    fn push_ring(&mut self, v: f64) {
        // `while … >=`, not `if … ==`: the capacity can be lowered at run time
        // ([`MetricStore::set_capacity`]), and an equality test on a ring that is already longer
        // than its new capacity never fires — the series would grow without bound from then on.
        while self.ring.len() >= self.capacity {
            self.ring.pop_front();
        }
        self.ring.push_back(v);
    }

    /// Resize the ring, dropping the oldest values if it no longer fits.
    fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity.max(1);
        while self.ring.len() > self.capacity {
            self.ring.pop_front();
        }
    }

    /// Accumulate over this frame (Counter). `end_frame` writes the delta into the ring.
    fn add(&mut self, delta: f64) {
        self.accum_this_frame += delta;
        self.total += delta;
    }

    /// Write an instantaneous value (Gauge/Sample). It goes straight into the ring.
    fn set(&mut self, v: f64) {
        self.push_ring(v);
    }

    /// End of frame: write the Counter's delta for this frame into the ring and reset the
    /// accumulator.
    fn end_frame(&mut self) {
        if self.kind == MetricKind::Counter {
            self.push_ring(self.accum_this_frame);
            self.accum_this_frame = 0.0;
        }
    }

    /// The cumulative total (meaningful for a Counter only).
    pub fn total(&self) -> f64 {
        self.total
    }

    /// The last recorded value (the newest element of the ring).
    pub fn last(&self) -> f64 {
        self.ring.back().copied().unwrap_or(0.0)
    }

    /// The raw values in the ring (oldest to newest).
    pub fn values(&self) -> impl Iterator<Item = f64> + '_ {
        self.ring.iter().copied()
    }

    /// How many values the ring currently holds — at most its capacity.
    pub fn len(&self) -> usize {
        self.ring.len()
    }

    /// Has this series recorded anything yet?
    pub fn is_empty(&self) -> bool {
        self.ring.is_empty()
    }

    /// Full statistics over the ring.
    pub fn stats(&self) -> Stats {
        let n = self.ring.len();
        if n == 0 {
            return Stats::empty();
        }
        let mut sorted: Vec<f64> = self.ring.iter().copied().collect();
        // NaN'ları sona iterek toplam sıralama; NaN üretmeyiz ama savunmacı olalım.
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

        let sum: f64 = sorted.iter().sum();
        let mean = sum / n as f64;
        let var = sorted.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / n as f64;

        Stats {
            count: n,
            last: self.last(),
            min: sorted[0],
            max: sorted[n - 1],
            mean,
            stddev: var.sqrt(),
            p50: percentile(&sorted, 0.50),
            p95: percentile(&sorted, 0.95),
            p99: percentile(&sorted, 0.99),
        }
    }
}

/// A linearly interpolated percentile over a sorted slice. `q ∈ [0,1]`.
fn percentile(sorted: &[f64], q: f64) -> f64 {
    let n = sorted.len();
    if n == 0 {
        return 0.0;
    }
    if n == 1 {
        return sorted[0];
    }
    let rank = q.clamp(0.0, 1.0) * (n - 1) as f64;
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    if lo == hi {
        sorted[lo]
    } else {
        let frac = rank - lo as f64;
        sorted[lo] * (1.0 - frac) + sorted[hi] * frac
    }
}

/// The central store of named metrics.
#[derive(Debug, Clone)]
pub struct MetricStore {
    series: BTreeMap<String, MetricSeries>,
    capacity: usize,
    /// Names that already emitted a kind-collision warning (warn once, not every frame).
    warned: HashSet<String>,
}

impl MetricStore {
    /// A store whose series each keep `capacity` values. A capacity of 0 is raised to 1, so a
    /// series always has room for the value that would otherwise be dropped on arrival.
    pub fn new(capacity: usize) -> Self {
        MetricStore {
            series: BTreeMap::new(),
            capacity: capacity.max(1),
            warned: HashSet::new(),
        }
    }

    /// Change how many values each series keeps, from now on and retroactively.
    ///
    /// Lowering it drops the oldest values immediately, so the memory a lowered history promises
    /// is released rather than merely stopping the growth. Raising it keeps what is already there
    /// and lets the rings fill further. `0` is raised to `1`, as in [`MetricStore::new`].
    ///
    /// This exists because [`AnalysisConfig::metric_history`](crate::AnalysisConfig::metric_history) is documented as live: it was read
    /// exactly once, when the store was constructed, so turning it up mid-run did nothing.
    pub fn set_capacity(&mut self, capacity: usize) {
        let capacity = capacity.max(1);
        if capacity == self.capacity {
            return;
        }
        self.capacity = capacity;
        for series in self.series.values_mut() {
            series.set_capacity(capacity);
        }
    }

    /// How many values each series keeps.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Return the mutable series for `name`, creating it with `kind` on first use.
    ///
    /// The **first** kind registered for a name wins. Instrumenting the same name with a
    /// different kind (e.g. `gauge("x")` then `counter_add("x")`) previously reused the
    /// existing series while ignoring the requested kind, silently corrupting it (a
    /// counter delta pushed onto a gauge ring, or a gauge write that `end_frame` never
    /// flushes). We now keep the original kind, drop the mismatched write, and warn once.
    fn entry(&mut self, name: &str, kind: MetricKind) -> Option<&mut MetricSeries> {
        // `kind` is Copy, so this read-borrow ends immediately — no alloc on the hot path
        // where the name already exists with the matching kind (steady state).
        match self.series.get(name).map(|s| s.kind) {
            Some(existing) if existing == kind => self.series.get_mut(name),
            Some(existing) => {
                if self.warned.insert(name.to_string()) {
                    Self::warn_kind_collision(name, existing, kind);
                }
                None
            }
            None => {
                let cap = self.capacity;
                Some(
                    self.series
                        .entry(name.to_string())
                        .or_insert_with(|| MetricSeries::new(kind, cap)),
                )
            }
        }
    }

    #[cfg_attr(not(feature = "trace"), allow(unused_variables))]
    fn warn_kind_collision(name: &str, existing: MetricKind, requested: MetricKind) {
        #[cfg(feature = "trace")]
        tracing::warn!(
            metric = name,
            existing = existing.as_str(),
            requested = requested.as_str(),
            "metrik kind çakışması: ilk kayıtlı kind korunuyor, uyumsuz yazım düşürülüyor"
        );
    }

    /// Add to a Counter (accumulating into this frame's delta).
    pub fn counter_add(&mut self, name: &str, delta: f64) {
        if let Some(s) = self.entry(name, MetricKind::Counter) {
            s.add(delta);
        }
    }

    /// Write a Gauge (an instantaneous value).
    pub fn gauge(&mut self, name: &str, value: f64) {
        if let Some(s) = self.entry(name, MetricKind::Gauge) {
            s.set(value);
        }
    }

    /// Records a sample (a measurement).
    pub fn sample(&mut self, name: &str, value: f64) {
        if let Some(s) = self.entry(name, MetricKind::Sample) {
            s.set(value);
        }
    }

    /// End of frame — writes every Counter series' delta into its ring.
    /// Closes the frame for every series: each counter's accumulated delta is written into its
    /// ring and the accumulator reset. Gauges and samples are unaffected.
    pub fn end_frame(&mut self) {
        for s in self.series.values_mut() {
            s.end_frame();
        }
    }

    /// One series by name, for reading its raw ring rather than its statistics.
    pub fn get(&self, name: &str) -> Option<&MetricSeries> {
        self.series.get(name)
    }

    /// Statistics over one metric's history.
    pub fn stats(&self, name: &str) -> Option<Stats> {
        self.series.get(name).map(|s| s.stats())
    }

    /// Every metric name, in a deterministic order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.series.keys().map(|s| s.as_str())
    }

    /// `(name, series)` pairs.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &MetricSeries)> {
        self.series.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// How many distinct metrics have been recorded.
    pub fn len(&self) -> usize {
        self.series.len()
    }

    /// Has anything been recorded at all?
    pub fn is_empty(&self) -> bool {
        self.series.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_and_stats_are_correct() {
        let mut store = MetricStore::new(100);
        for v in [10.0, 20.0, 30.0, 40.0, 50.0] {
            store.sample("t", v);
        }
        let s = store.stats("t").unwrap();
        assert_eq!(s.count, 5);
        assert_eq!(s.min, 10.0);
        assert_eq!(s.max, 50.0);
        assert_eq!(s.mean, 30.0);
        assert_eq!(s.p50, 30.0);
        assert_eq!(s.last, 50.0);
        assert!((s.p95 - 48.0).abs() < 1e-9); // 0.95*(4)=3.8 → 40 + 0.8*10 = 48
    }

    #[test]
    fn kind_collision_keeps_first_kind_and_drops_mismatched_write() {
        // Reusing a name with a different kind must NOT corrupt the first-registered series.
        let mut store = MetricStore::new(100);
        store.gauge("x", 60.0); // registers Gauge, ring = [60]
        store.counter_add("x", 5.0); // mismatched kind → dropped, series untouched
        store.end_frame();

        let s = store.get("x").unwrap();
        assert_eq!(s.kind, MetricKind::Gauge, "first-registered kind must win");
        assert_eq!(
            s.values().collect::<Vec<_>>(),
            vec![60.0],
            "gauge ring must be intact"
        );
        assert_eq!(
            s.total(),
            0.0,
            "counter delta must not leak into the gauge series"
        );
    }

    #[test]
    fn kind_collision_symmetric_counter_then_gauge() {
        let mut store = MetricStore::new(100);
        store.counter_add("y", 3.0);
        store.gauge("y", 999.0); // mismatched → dropped
        store.end_frame();

        let s = store.get("y").unwrap();
        assert_eq!(s.kind, MetricKind::Counter);
        assert_eq!(s.total(), 3.0, "counter total preserved");
        // The dropped gauge write (999.0) must never appear in the ring.
        assert_eq!(s.values().collect::<Vec<_>>(), vec![3.0]);
    }

    #[test]
    fn counter_accumulates_per_frame_delta() {
        let mut store = MetricStore::new(100);
        // Frame 1: iki artış → delta 3
        store.counter_add("spawns", 1.0);
        store.counter_add("spawns", 2.0);
        store.end_frame();
        // Frame 2: bir artış → delta 5
        store.counter_add("spawns", 5.0);
        store.end_frame();

        let s = store.get("spawns").unwrap();
        assert_eq!(s.total(), 8.0);
        let vals: Vec<f64> = s.values().collect();
        assert_eq!(vals, vec![3.0, 5.0]);
    }

    #[test]
    fn ring_buffer_bounds_history() {
        let mut store = MetricStore::new(3);
        for v in 0..10 {
            store.gauge("g", v as f64);
        }
        let s = store.get("g").unwrap();
        assert_eq!(s.len(), 3);
        let vals: Vec<f64> = s.values().collect();
        assert_eq!(vals, vec![7.0, 8.0, 9.0]);
    }

    #[test]
    fn empty_series_returns_empty_stats() {
        let store = MetricStore::new(10);
        assert!(store.stats("missing").is_none());
        assert_eq!(Stats::empty().count, 0);
    }

    #[test]
    fn single_sample_collapses_all_stats() {
        // With one value, every percentile / min / max / mean equals that value and
        // stddev is exactly zero (no interpolation, no division surprises).
        let mut store = MetricStore::new(10);
        store.sample("t", 42.0);
        let s = store.stats("t").unwrap();
        assert_eq!(s.count, 1);
        assert_eq!(s.min, 42.0);
        assert_eq!(s.max, 42.0);
        assert_eq!(s.mean, 42.0);
        assert_eq!(s.last, 42.0);
        assert_eq!(s.p50, 42.0);
        assert_eq!(s.p95, 42.0);
        assert_eq!(s.p99, 42.0);
        assert_eq!(s.stddev, 0.0);
    }

    #[test]
    fn stddev_is_population_standard_deviation() {
        // Textbook set {2,4,4,4,5,5,7,9}: mean 5, population variance 4 → stddev 2.
        let mut store = MetricStore::new(100);
        for v in [2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0] {
            store.sample("d", v);
        }
        let s = store.stats("d").unwrap();
        assert!((s.mean - 5.0).abs() < 1e-12);
        assert!(
            (s.stddev - 2.0).abs() < 1e-12,
            "expected population stddev 2, got {}",
            s.stddev
        );
    }

    #[test]
    fn p99_interpolates_between_ranks() {
        // 1..=100: rank = 0.99*(99) = 98.01 → sorted[98]=99, sorted[99]=100, frac 0.01.
        let mut store = MetricStore::new(200);
        for v in 1..=100 {
            store.sample("p", v as f64);
        }
        let s = store.stats("p").unwrap();
        assert!(
            (s.p99 - 99.01).abs() < 1e-9,
            "p99 interpolation wrong: {}",
            s.p99
        );
        assert!(
            (s.p50 - 50.5).abs() < 1e-9,
            "median of 1..=100 is 50.5, got {}",
            s.p50
        );
    }

    #[test]
    fn metric_kind_as_str_round_trips() {
        assert_eq!(MetricKind::Counter.as_str(), "counter");
        assert_eq!(MetricKind::Gauge.as_str(), "gauge");
        assert_eq!(MetricKind::Sample.as_str(), "sample");
    }

    #[test]
    fn zero_capacity_floors_to_one() {
        // A capacity of 0 would make a ring that can never hold a value; it must be
        // clamped up to 1 so the newest write is always retained.
        let mut store = MetricStore::new(0);
        store.gauge("g", 1.0);
        store.gauge("g", 2.0);
        let s = store.get("g").unwrap();
        assert_eq!(s.len(), 1);
        assert_eq!(
            s.values().collect::<Vec<_>>(),
            vec![2.0],
            "only newest value kept"
        );
    }

    #[test]
    fn names_are_deterministically_sorted() {
        // BTreeMap backing → names() must come out lexicographically sorted, which
        // stable exports depend on.
        let mut store = MetricStore::new(10);
        store.gauge("zeta", 1.0);
        store.gauge("alpha", 1.0);
        store.gauge("mid", 1.0);
        assert_eq!(
            store.names().collect::<Vec<_>>(),
            vec!["alpha", "mid", "zeta"]
        );
    }

    #[test]
    fn counter_empty_frame_pushes_zero_delta() {
        // A frame with no increments must still record a 0 delta so the time-series
        // stays frame-aligned; the cumulative total is unaffected.
        let mut store = MetricStore::new(100);
        store.counter_add("c", 4.0);
        store.end_frame();
        store.end_frame(); // no adds this frame
        let s = store.get("c").unwrap();
        assert_eq!(s.total(), 4.0);
        assert_eq!(s.values().collect::<Vec<_>>(), vec![4.0, 0.0]);
    }

    #[test]
    fn store_and_series_emptiness_transitions() {
        let mut store = MetricStore::new(10);
        assert!(store.is_empty());
        assert_eq!(store.len(), 0);
        assert!(store.get("g").is_none());

        store.gauge("g", 1.0);
        assert!(!store.is_empty());
        assert_eq!(store.len(), 1);
        let s = store.get("g").unwrap();
        assert!(!s.is_empty());
        assert_eq!(s.len(), 1);
        assert_eq!(s.last(), 1.0);
    }

    #[test]
    fn last_is_defined_before_any_write() {
        // A freshly created series (via a mismatched-drop path never runs here) — use
        // an empty store: last() on a missing series is simply absent, and an existing
        // but not-yet-flushed counter reports last() == 0.0 from an empty ring.
        let mut store = MetricStore::new(10);
        store.counter_add("c", 7.0); // accumulated, not yet flushed to the ring
        let s = store.get("c").unwrap();
        assert_eq!(
            s.last(),
            0.0,
            "ring empty until end_frame → last defaults to 0"
        );
        assert_eq!(
            s.total(),
            7.0,
            "but the cumulative total already reflects the add"
        );
    }
}
