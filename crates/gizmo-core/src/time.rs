//! Frame timing: [`Time`], the variable render clock, and [`PhysicsTime`], the fixed-step
//! accumulator that drives the simulation.
//!
//! Neither type reads the system clock — [`unix_time`], the wall clock, is the one function here
//! that does. Both are *fed* a delta measured by the caller
//! ([`Time::update`], [`PhysicsTime::accumulate`]), which is what makes a recorded or
//! replayed frame sequence reproduce the same stepping as the original run.
//!
//! The two types do not know about each other either: `accumulate` banks whatever delta it
//! is handed, and whether that is [`Time::dt`] — already multiplied by `time_scale` and
//! capped at `max_dt` — or an independently measured one is the caller's choice, not
//! something decided here.

/// A moment of the monotonic clock, on every target: `std`'s on the desktop and a phone, the
/// browser's (`web_time`) on wasm, where `std::time::Instant::now` panics. What engine code that
/// times its own work (the frame profiler's scopes) reads the clock with.
#[cfg(not(target_arch = "wasm32"))]
pub use std::time::Instant;
/// A moment of the monotonic clock, on every target: `std`'s on the desktop and a phone, the
/// browser's (`web_time`) on wasm, where `std::time::Instant::now` panics. What engine code that
/// times its own work (the frame profiler's scopes) reads the clock with.
#[cfg(target_arch = "wasm32")]
pub use web_time::Instant;

/// Wall-clock time: seconds since the Unix epoch, fractional — for what happens while a game is
/// closed (crops that grew, energy that refilled), a daily reward, a timestamp in a save.
///
/// [`Time`] is the frame clock and starts at zero every run; this is the calendar. On the web it
/// comes from the browser (`std::time::SystemTime::now` panics on `wasm32-unknown-unknown`, so a
/// game calling it directly works natively and crashes in the browser). A clock set before 1970
/// reads 0. Not monotonic — the user can change the system clock — so clamp differences you
/// compute from it.
///
/// ```
/// let then = gizmo_core::time::unix_time();
/// let now = gizmo_core::time::unix_time();
/// assert!(now >= then && then > 1.7e9); // after 2023
/// ```
#[must_use]
pub fn unix_time() -> f64 {
    #[cfg(target_arch = "wasm32")]
    let now = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH);
    #[cfg(not(target_arch = "wasm32"))]
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.map_or(0.0, |d| d.as_secs_f64())
}

/// Engine-wide time management.
///
/// # Usage
/// ```
/// use gizmo_core::time::Time;
///
/// let mut time = Time::new();
///
/// // At the start of every frame:
/// time.update(1.0 / 60.0);
///
/// assert_eq!(time.frame(), 1);
/// assert!((time.dt() - 1.0 / 60.0).abs() < 1e-6);
/// assert!((time.raw_dt() - 1.0 / 60.0).abs() < 1e-6);
///
/// // The time scale scales dt and does NOT affect raw_dt.
/// time.set_time_scale(0.5); // slow motion
/// time.update(1.0 / 60.0);
/// assert!((time.dt() - 0.5 / 60.0).abs() < 1e-6);
/// assert!((time.raw_dt() - 1.0 / 60.0).abs() < 1e-6);
///
/// time.set_time_scale(0.0); // pause: dt goes to zero, the frame counter keeps running
/// time.update(1.0 / 60.0);
/// assert_eq!(time.dt(), 0.0);
/// assert_eq!(time.frame(), 3);
///
/// // A long stall (spike) is clamped — so physics does not explode in a single frame.
/// time.set_time_scale(1.0);
/// time.update(5.0);
/// assert!(time.dt() <= 0.05 + 1e-6, "dt max_dt'ye clamp'lenmeli");
/// assert!((time.raw_dt() - 5.0).abs() < 1e-6, "raw_dt clamp'lenmez");
/// ```
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Time {
    /// Clamped delta time (seconds). `time_scale` applied.
    dt: f32,
    /// Raw delta time — clamp and scale not applied.
    raw_dt: f32,
    /// How long the frame took on the wall clock, capped by nothing (seconds).
    #[serde(default)]
    measured_dt: f32,
    /// Total elapsed time (seconds, at f64 precision).
    elapsed: f64,
    /// Frame counter.
    frame_count: u64,
    /// Time scale. 1.0 = normal, 0.5 = slow motion, 0.0 = pause.
    time_scale: f32,
    /// Maximum dt cap (seconds). Default: 1/20 = 50ms.
    max_dt: f32,
    /// Held still from outside the game — an editor's ⏸. See [`Time::set_paused`].
    #[serde(default)]
    paused: bool,
}

/// Default max dt: 50ms (20 FPS minimum).
const DEFAULT_MAX_DT: f32 = 1.0 / 20.0;

impl Time {
    /// Creates a clock sitting at frame 0, with `time_scale = 1.0` and the default 50 ms
    /// `max_dt` cap (equivalently, a 20 FPS floor on the simulated step).
    ///
    /// `dt`, `raw_dt` and `elapsed` all start at exactly zero. That is a deliberate value,
    /// not a placeholder: a system that runs before the first [`Time::update`] sees *no*
    /// time passing rather than a guessed frame duration, so it advances nothing instead of
    /// integrating a fabricated step.
    pub fn new() -> Self {
        Self {
            dt: 0.0,
            raw_dt: 0.0,
            measured_dt: 0.0,
            elapsed: 0.0,
            frame_count: 0,
            time_scale: 1.0,
            max_dt: DEFAULT_MAX_DT,
            paused: false,
        }
    }

    /// Takes the raw dt, applies clamp + scale and updates all time values.
    /// Must be called once at the start of every frame.
    pub fn update(&mut self, raw_dt: f32) {
        self.raw_dt = raw_dt.max(0.0); // Negatif dt'yi engelle
        self.measured_dt = self.raw_dt;
        let scale = if self.paused { 0.0 } else { self.time_scale };
        self.dt = (self.raw_dt * scale).min(self.max_dt);
        self.elapsed += self.dt as f64;
        self.frame_count += 1;
    }

    // ──── Getter'lar ────

    /// Clamped and scaled delta time (seconds).
    /// Systems such as physics, movement and animation should use this.
    #[inline]
    pub fn dt(&self) -> f32 {
        self.dt
    }

    /// The delta [`update`](Self::update) was given — neither scaled nor held by `max_dt`, so it
    /// goes on through a pause: what interface animation runs on.
    ///
    /// The windowed loop hands `update` at most 50 ms, so after a stall this is not how long the
    /// frame took. That is [`measured_dt`](Self::measured_dt).
    #[inline]
    pub fn raw_dt(&self) -> f32 {
        self.raw_dt
    }

    /// How long the frame really took on the wall clock, in seconds, capped by nothing — what a
    /// frame-rate counter divides by. Never advance a game by it: one stall would be one leap.
    ///
    /// It is `raw_dt` unless the loop said otherwise with
    /// [`set_measured_dt`](Self::set_measured_dt), as the windowed one does every frame.
    #[inline]
    pub fn measured_dt(&self) -> f32 {
        self.measured_dt
    }

    /// Total elapsed time (seconds, at f64 precision).
    /// Retains its precision even in long sessions.
    #[inline]
    pub fn elapsed(&self) -> f64 {
        self.elapsed
    }

    /// Total frame count.
    #[inline]
    pub fn frame(&self) -> u64 {
        self.frame_count
    }

    /// Current time scale.
    #[inline]
    pub fn time_scale(&self) -> f32 {
        self.time_scale
    }

    /// Current FPS: one over [`measured_dt`](Self::measured_dt), 0.0 when that is zero.
    ///
    /// This frame's alone, so it jumps about; a counter people read averages it over a while.
    #[inline]
    pub fn fps(&self) -> f32 {
        if self.measured_dt > 0.0 {
            1.0 / self.measured_dt
        } else {
            0.0
        }
    }

    // ──── Setter'lar ────

    /// Says how long this frame really took, for a loop that hands [`update`](Self::update) a
    /// capped delta. Called after `update`, which sets it to what it was given. Nothing but
    /// [`measured_dt`](Self::measured_dt) and [`fps`](Self::fps) changes.
    pub fn set_measured_dt(&mut self, seconds: f32) {
        self.measured_dt = seconds.max(0.0);
    }

    /// Sets the time scale. 0.0 = stop, 0.5 = slow motion, 1.0 = normal, 2.0 = fast.
    pub fn set_time_scale(&mut self, scale: f32) {
        self.time_scale = scale.max(0.0);
    }

    /// Holds the clock still, or lets it go: while paused `dt` is zero and `elapsed` stands, and
    /// `raw_dt` and the frame counter go on, as with a zero [`time_scale`](Self::set_time_scale).
    ///
    /// A pause separate from the time scale, because it is held from outside the game — an
    /// editor's ⏸ — and the game's own scale must come back as the game left it. Takes effect at
    /// once: the frame it is set in reads a zero `dt` from then on, so nothing that runs after the
    /// pause button advances by the frame it was pressed in.
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        if paused {
            self.dt = 0.0;
        }
    }

    /// Whether [`set_paused`](Self::set_paused) is holding the clock still.
    #[inline]
    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Sets the maximum dt cap (seconds).
    pub fn set_max_dt(&mut self, max: f32) {
        self.max_dt = max.max(0.001); // En az ~1ms
    }
}

impl Default for Time {
    fn default() -> Self {
        Self::new()
    }
}

// ═══════════════════════════════════════════════════════════════════════
//  PhysicsTime — Sabit zaman adımlı fizik zamanlayıcı
//
//  Fizik motoru sabit dt'de çalışır (varsayılan 1/60s = 16.67ms).
//  Render frame'leri değişken hızda çalışırken, fizik her zaman aynı
//  dt ile güncellenir → determinizm + kararlılık.
//
//  Kullanım:
//    Frame başında `accumulate(render_dt)` çağrılır.
//    `should_step()` true döndüğü sürece fizik adımları çalıştırılır.
//    `consume_step()` ile accumulator azaltılır.
//    `alpha()` render interpolasyonu için hazır bekler — motor onu HARCAMIYOR, bkz. `alpha()`.
// ═══════════════════════════════════════════════════════════════════════
/// Fixed-timestep accumulator for the physics clock.
///
/// The render loop runs at whatever rate the machine manages; the solver must not. Per frame
/// the caller adds the elapsed render time with [`PhysicsTime::accumulate`], runs one physics
/// step for each [`PhysicsTime::should_step`] / [`PhysicsTime::consume_step`] pair, then calls
/// [`PhysicsTime::compute_alpha`] once before rendering:
///
/// ```text
/// accumulate(dt); while should_step() { step_physics(fixed_dt()); consume_step(); } compute_alpha();
/// ```
///
/// Every step advances the simulation by exactly [`PhysicsTime::fixed_dt`] seconds no matter
/// what the frame rate did, which is the property the determinism and stability guarantees
/// rest on. Leftover time below one step stays in the accumulator and surfaces as
/// [`PhysicsTime::alpha`], which is **offered for** render interpolation rather than spent on
/// it — see that method for what the engine does and does not do with it.
///
/// The accumulator is capped at 8 x `fixed_dt`, so however long a stall lasts (a breakpoint,
/// a swap-in, a stuttering frame) at most 8 steps are ever queued. Time past the cap is
/// **dropped**, not deferred: the simulation falls behind wall-clock rather than entering a
/// spiral of death where each catch-up frame costs more than it recovers.
///
/// **Which ceiling actually governs depends on who feeds this, and on the windowed path it is not
/// this one.** Measured 2026-08-19:
///
/// - The **windowed** runtime hands in [`Time::dt`], which is clamped to `max_dt` (0.05 s by
///   default) *after* `time_scale` — so `set_time_scale(100.0)` cannot push past it either. At the
///   default 60 Hz that is **2 steps** from a clamped frame and 3 with a leftover already banked,
///   never 8: the cap sits at 0.1333 s and nothing can hand in more than 0.0667 s counting the
///   leftover. (Two, not the three the arithmetic suggests, because `3 x fixed_dt` is 0.050000004
///   in f32 — a hair over the clamp.) The 8 is dead code on that path, and the number a reader
///   should reason about is `Time::max_dt`.
/// - The **headless** runtime used to pass the raw wall-clock delta straight in — it never
///   inserted a `Time` at all — which made this cap the only one there was, and the only place it
///   fired. That asymmetry was itself the defect: a headless game had no clock, so
///   `set_time_scale` did nothing there either. Since both runtimes go through
///   `gizmo_app::frame::advance_time`, headless is clamped the same way and this cap is no longer
///   reachable there.
/// - What is left, and it is live: above ~140 Hz the cap shrinks below the windowed clamp
///   (`8/hz < 0.05`) — at 240 Hz a stalled 0.05 s frame wants 12 steps and gets 8 — and **any
///   embedder feeding [`PhysicsTime::accumulate`] itself** can hand in whatever it likes. This is
///   public API; the clamp above it is a runtime's courtesy, not a guarantee. When it does fire,
///   the time past it is gone, which is what the `warn!` in `accumulate` reports.
///
/// The three ceilings in this engine are easy to confuse and only one of them is doing anything at
/// a time: this one, `gizmo::systems::PlayLoop::MAX_STEPS` (16, and likewise unreachable from its
/// two drivers — they hand it the same clamped delta), and `PhysicsWorld`'s `MAX_SUBSTEPS` (64,
/// which bounds work per frame but not debt, since that accumulator is never clamped).
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct PhysicsTime {
    /// Fixed physics timestep (seconds). Default: 1/60.
    fixed_dt: f32,
    /// Accumulated time — time not yet spent as a physics step.
    accumulator: f32,
    /// Maximum accumulation limit (spiral of death protection).
    max_accumulator: f32,
    /// Total physics step count.
    step_count: u64,
    /// Total physics time (at f64 precision).
    physics_elapsed: f64,
    /// Interpolation coefficient: between 0.0..1.0.
    /// Used during rendering for `lerp(prev_state, curr_state, alpha)`.
    alpha: f32,
}

impl PhysicsTime {
    /// Creates a new PhysicsTime. `hz` = physics update rate (e.g. 60, 120, 240).
    pub fn new(hz: u32) -> Self {
        let fixed_dt = 1.0 / hz as f32;
        Self {
            fixed_dt,
            accumulator: 0.0,
            max_accumulator: fixed_dt * 8.0, // En fazla 8 fizik adımı birikebilir
            step_count: 0,
            physics_elapsed: 0.0,
            alpha: 0.0,
        }
    }

    /// Adds the render frame dt to the accumulator.
    /// Called once at the start of every frame.
    ///
    /// Time past `max_accumulator` is dropped, and **says so**: it used to vanish in silence, so a
    /// headless server ticking slower than the cap (the one path that reaches it — see the type's
    /// docs) fell behind wall-clock with nothing anywhere to read. The log fires only on the branch
    /// that loses time, so a frame that fits costs nothing.
    pub fn accumulate(&mut self, render_dt: f32) {
        self.accumulator += render_dt;
        // Spiral of death koruması
        if self.accumulator > self.max_accumulator {
            tracing::warn!(
                dropped_s = self.accumulator - self.max_accumulator,
                max_accumulator_s = self.max_accumulator,
                fixed_dt_s = self.fixed_dt,
                "[PhysicsTime] accumulator hit its cap — simulated time dropped, the simulation is                  now behind wall-clock"
            );
            self.accumulator = self.max_accumulator;
        }
    }

    /// Has enough time accumulated for one physics step?
    #[inline]
    pub fn should_step(&self) -> bool {
        self.accumulator >= self.fixed_dt
    }

    /// "Consumes" one physics step — subtracts fixed_dt from the accumulator.
    /// Called after every physics step.
    pub fn consume_step(&mut self) {
        self.accumulator -= self.fixed_dt;
        self.step_count += 1;
        self.physics_elapsed += self.fixed_dt as f64;
    }

    /// Computes the interpolation alpha — `accumulator / fixed_dt`, the fraction of a step that
    /// has accumulated but not been simulated.
    ///
    /// Called after all physics steps are finished, before rendering.
    /// `gizmo_app::frame::run_fixed_and_update` does this for a windowed game; a hand-written
    /// loop does it itself. See [`PhysicsTime::alpha`] for who reads the result — measured,
    /// nothing in this engine does.
    pub fn compute_alpha(&mut self) {
        self.alpha = self.accumulator / self.fixed_dt;
    }

    // ──── Getter'lar ────

    /// Fixed physics dt (seconds).
    #[inline]
    pub fn fixed_dt(&self) -> f32 {
        self.fixed_dt
    }

    /// Interpolation coefficient (0.0 .. 1.0): `render_pos = lerp(prev_pos, curr_pos, alpha)`.
    ///
    /// **The engine does that lerp since 2026-11-14** (`gizmo::systems::interpolation`): the
    /// facade's `PhysicsPlugin` keeps every moving body's pose before and after each fixed step and
    /// draws it this far between them, for the draw alone. It drew the pose the last step left
    /// behind, unchanged, until then — nothing kept a previous `Transform` to blend from.
    ///
    /// **What not doing it cost, measured** (see this module's tests): at 60 Hz physics on a 60 Hz
    /// display nothing at all — every pose is drawn exactly once and this stays `0.0`. At 144 Hz
    /// each pose is held for two or three frames in a 3,2,3,2,3,2,2… pattern, so a body moving at
    /// a constant speed appears to advance by different amounts on neighbouring frames. And
    /// `alpha * fixed_dt` is how stale the drawn pose is: up to a full 16.7 ms at 60 Hz, which
    /// for something moving at 10 m/s is 16.7 cm, sawtoothing sixty times a second.
    ///
    /// Not to be confused with `PhysicsWorld::render_alpha` in `gizmo-physics-rigid`, which is
    /// the residue of that crate's **own** 240 Hz sub-step accumulator. Use this one when the
    /// fixed step is driven from here (the `App`/`PlayLoop` path, where consecutive poses are
    /// `fixed_dt` apart); use that one when you drive `PhysicsWorld::step` directly with a
    /// variable delta.
    #[inline]
    pub fn alpha(&self) -> f32 {
        self.alpha
    }

    /// Total physics step count.
    #[inline]
    pub fn step_count(&self) -> u64 {
        self.step_count
    }

    /// Total physics time (at f64 precision).
    #[inline]
    pub fn physics_elapsed(&self) -> f64 {
        self.physics_elapsed
    }

    /// Time accumulated and not yet spent as a step — what a simulation saved part way through a
    /// step carries into the next frame.
    #[inline]
    pub fn accumulator(&self) -> f32 {
        self.accumulator
    }

    /// Puts back time owed — a saved simulation's [`accumulator`](Self::accumulator), on reopening
    /// it. Held to `0..` the eight steps a clock ever carries.
    pub fn set_accumulator(&mut self, seconds: f32) {
        self.accumulator = if seconds.is_finite() {
            seconds.clamp(0.0, self.max_accumulator)
        } else {
            0.0
        };
    }

    // ──── Setter'lar ────

    /// Changes the physics rate (Hz). Caution: accumulated time is not reset.
    pub fn set_hz(&mut self, hz: u32) {
        self.fixed_dt = 1.0 / hz.max(1) as f32;
        self.max_accumulator = self.fixed_dt * 8.0;
    }

    /// Changes the step itself, in seconds — for a step that is not a whole number of hertz (the GPU
    /// bodies take theirs from `update_params`). Kept at a tenth of a millisecond or more, so the
    /// accumulator always drains: a zero step would owe infinitely many. Caution: accumulated time is
    /// not reset.
    pub fn set_fixed_dt(&mut self, fixed_dt: f32) {
        self.fixed_dt = fixed_dt.max(1e-4);
        self.max_accumulator = self.fixed_dt * 8.0;
    }
}

impl Default for PhysicsTime {
    fn default() -> Self {
        Self::new(60) // 60 Hz fizik
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pause held from outside the game stops the clock without touching the game's own scale,
    /// takes effect in the frame it is set, and lets go to the scale the game left.
    #[test]
    fn a_pause_stops_the_clock_and_keeps_the_games_scale() {
        let mut time = Time::new();
        time.set_time_scale(0.5);
        time.update(0.02);
        assert!((time.dt() - 0.01).abs() < 1e-6);
        time.set_paused(true);
        assert_eq!(
            time.dt(),
            0.0,
            "the frame the pause is pressed in still advanced"
        );
        let elapsed = time.elapsed();
        time.update(0.02);
        assert_eq!(time.dt(), 0.0);
        assert_eq!(time.elapsed(), elapsed, "elapsed time moved while paused");
        assert!(
            (time.raw_dt() - 0.02).abs() < 1e-6,
            "the wall clock stops with it"
        );
        assert_eq!(time.time_scale(), 0.5);
        time.set_paused(false);
        time.update(0.02);
        assert!(
            (time.dt() - 0.01).abs() < 1e-6,
            "the game's own scale did not come back"
        );
    }

    /// The frame rate is of what the frame took, not of the delta a loop capped for the game: the
    /// windowed one hands over 50 ms at most, and a counter on that never read under 20.
    #[test]
    fn the_frame_rate_is_of_the_measured_frame_not_the_capped_one() {
        let mut time = Time::new();
        time.update(0.05);
        assert!((time.fps() - 20.0).abs() < 1e-3);
        time.set_measured_dt(0.25);
        assert!((time.fps() - 4.0).abs() < 1e-3);
        assert!(
            (time.dt() - 0.05).abs() < 1e-6,
            "the game's step is untouched"
        );
        assert!((time.raw_dt() - 0.05).abs() < 1e-6);
        time.update(0.01);
        assert!((time.fps() - 100.0).abs() < 0.1, "one frame's, not kept");
    }

    #[test]
    fn test_basic_update() {
        let mut time = Time::new();
        time.update(0.016);

        assert!((time.dt() - 0.016).abs() < 0.0001);
        assert!((time.raw_dt() - 0.016).abs() < 0.0001);
        assert!((time.elapsed() - 0.016).abs() < 0.001);
        assert_eq!(time.frame(), 1);
    }

    #[test]
    fn test_dt_clamp() {
        let mut time = Time::new();
        time.update(1.0); // 1 saniye spike

        assert!(time.dt() <= DEFAULT_MAX_DT + 0.0001);
        assert!((time.raw_dt() - 1.0).abs() < 0.0001);
    }

    #[test]
    fn test_negative_dt_clamped_to_zero() {
        let mut time = Time::new();
        time.update(-0.5);

        assert_eq!(time.dt(), 0.0);
        assert_eq!(time.raw_dt(), 0.0);
    }

    #[test]
    fn test_time_scale() {
        let mut time = Time::new();
        time.set_time_scale(0.5);
        time.update(0.016);

        assert!((time.dt() - 0.008).abs() < 0.0001); // 0.016 * 0.5
        assert!((time.raw_dt() - 0.016).abs() < 0.0001);
    }

    #[test]
    fn test_time_scale_zero_is_pause() {
        let mut time = Time::new();
        time.set_time_scale(0.0);
        time.update(0.016);

        assert_eq!(time.dt(), 0.0);
        assert_eq!(time.elapsed(), 0.0);
        assert_eq!(time.frame(), 1); // Frame hâlâ sayılır
    }

    #[test]
    fn test_elapsed_accumulates() {
        let mut time = Time::new();
        for _ in 0..100 {
            time.update(0.01);
        }

        assert!((time.elapsed() - 1.0).abs() < 0.01);
        assert_eq!(time.frame(), 100);
    }

    #[test]
    fn test_fps() {
        let mut time = Time::new();
        time.update(1.0 / 60.0);
        assert!((time.fps() - 60.0).abs() < 1.0);

        time.update(0.0);
        assert_eq!(time.fps(), 0.0); // Division by zero koruması
    }

    #[test]
    fn test_custom_max_dt() {
        let mut time = Time::new();
        time.set_max_dt(1.0 / 10.0); // 100ms
        time.update(0.5);

        assert!((time.dt() - 0.1).abs() < 0.0001); // 100ms cap
    }

    #[test]
    fn test_serde_derive() {
        // serde derive doğru çalışıyor — serialize/deserialize uygulanmış
        let mut time = Time::new();
        time.update(0.016);
        time.update(0.016);

        // Clone ile roundtrip kontrolü (serde_json bağımlılık gerektirmeden)
        let cloned = time;
        assert_eq!(cloned.frame(), time.frame());
        assert!((cloned.elapsed() - time.elapsed()).abs() < 0.001);
    }

    // ─── PhysicsTime Testleri ───

    #[test]
    fn test_physics_time_basic_step() {
        let mut pt = PhysicsTime::new(60);
        assert!(!pt.should_step()); // Henüz birikim yok

        pt.accumulate(1.0 / 60.0); // Tam bir fizik adımı
        assert!(pt.should_step());

        pt.consume_step();
        assert!(!pt.should_step());
        assert_eq!(pt.step_count(), 1);
    }

    #[test]
    fn test_physics_time_multiple_steps() {
        let mut pt = PhysicsTime::new(60);
        let fixed_dt = pt.fixed_dt();
        // 3.5 adıma yetecek birikim (FP hassasiyeti için margin)
        pt.accumulate(fixed_dt * 3.5);

        let mut steps = 0;
        while pt.should_step() {
            pt.consume_step();
            steps += 1;
        }
        assert_eq!(steps, 3);
        assert_eq!(pt.step_count(), 3);
    }

    /// A step of any length, not only a whole number of hertz, and never one that cannot drain: the
    /// GPU bodies take theirs from `update_params`, and a step of zero owed infinitely many.
    #[test]
    fn a_fixed_step_of_any_length_drains_and_a_zero_one_cannot_hang() {
        let steps_in = |pt: &mut PhysicsTime, dt: f32| {
            pt.accumulate(dt);
            let mut n = 0;
            while pt.should_step() {
                pt.consume_step();
                n += 1;
            }
            n
        };
        // Binary fractions, so the arithmetic is exact and the counts are the ones written.
        let mut pt = PhysicsTime::new(60);
        pt.set_fixed_dt(0.25);
        assert_eq!(pt.fixed_dt(), 0.25);
        assert_eq!(steps_in(&mut pt, 0.5), 2);
        assert_eq!(steps_in(&mut pt, 0.125), 0, "less than a step stays owed");
        assert_eq!(steps_in(&mut pt, 0.125), 1);
        pt.set_fixed_dt(0.0);
        assert!(
            pt.fixed_dt() > 0.0,
            "a zero step is raised to one that drains"
        );
        assert!(
            steps_in(&mut pt, 1.0) <= 8,
            "and a long frame still owes at most the eight the cap allows"
        );
    }

    #[test]
    fn test_physics_time_spiral_of_death() {
        let mut pt = PhysicsTime::new(60);
        // 1 saniyelik spike — max 8 adım birikebilir
        pt.accumulate(1.0);

        let mut steps = 0;
        while pt.should_step() {
            pt.consume_step();
            steps += 1;
        }
        assert_eq!(
            steps, 8,
            "spiral guard: a one-second delta must clamp to exactly the 8 steps the cap allows, \
             not merely to at most 8 — `<=` passed for every smaller number too, including the \
             3 the windowed path is really limited to"
        );
    }

    /// **The cap that governs on the windowed path is `Time::max_dt`, not this one.**
    ///
    /// The type's docs promise "however long a stall lasts, at most 8 steps": true, and on the
    /// windowed runtime unreachable, because `Time::update` clamps the delta to 0.05 s before
    /// `PhysicsTime` ever sees it. Three steps, not eight — and the difference matters to anyone
    /// sizing a catch-up budget from the 8.
    #[test]
    fn the_windowed_clamp_and_not_the_cap_is_what_limits_catch_up() {
        let mut time = Time::new();
        time.update(1.0); // a one-second stall: a breakpoint, a window drag
        assert!(
            (time.dt() - 0.05).abs() < 1e-6,
            "Time clamps to max_dt first: {}",
            time.dt()
        );

        let mut pt = PhysicsTime::new(60);
        pt.accumulate(time.dt());
        let mut steps = 0;
        while pt.should_step() {
            pt.consume_step();
            steps += 1;
        }
        assert_eq!(
            steps, 2,
            "0.05 s at 60 Hz is TWO steps, not the three the arithmetic suggests: 3 x fixed_dt is \
             0.050000004 in f32, a hair over the clamp"
        );

        // Three only when a leftover was already banked — and that is the ceiling, since the
        // leftover is always below one step: r + 0.05 < 4 x fixed_dt.
        let mut with_leftover = PhysicsTime::new(60);
        with_leftover.accumulate(0.016);
        with_leftover.accumulate(time.dt());
        let mut leftover_steps = 0;
        while with_leftover.should_step() {
            with_leftover.consume_step();
            leftover_steps += 1;
        }
        assert_eq!(
            leftover_steps, 3,
            "with a leftover banked, three — and never four"
        );

        // Raise the rate and the cap starts governing again: at 240 Hz the same stalled frame
        // wants twelve steps and the accumulator only holds eight.
        let mut fast = PhysicsTime::new(240);
        fast.accumulate(time.dt());
        let mut fast_steps = 0;
        while fast.should_step() {
            fast.consume_step();
            fast_steps += 1;
        }
        assert_eq!(
            fast_steps, 8,
            "8/240 s = 0.0333 s is below the 0.05 s clamp, so above ~140 Hz the cap is live again"
        );
    }

    #[test]
    fn test_physics_time_alpha() {
        let mut pt = PhysicsTime::new(60);
        let fixed_dt = 1.0 / 60.0;

        // 1.5 fizik adımı birikim
        pt.accumulate(fixed_dt * 1.5);
        pt.consume_step(); // 1 adım tüket
        pt.compute_alpha();

        // Kalan 0.5 adım → alpha ≈ 0.5
        assert!(
            (pt.alpha() - 0.5).abs() < 0.01,
            "Alpha ≈ 0.5: {}",
            pt.alpha()
        );
    }

    #[test]
    fn test_physics_time_elapsed() {
        let mut pt = PhysicsTime::new(60);
        for _ in 0..60 {
            pt.accumulate(1.0 / 60.0);
            while pt.should_step() {
                pt.consume_step();
            }
        }
        // 60 adım × 1/60 = 1.0s
        assert!((pt.physics_elapsed() - 1.0).abs() < 0.001);
    }

    #[test]
    fn test_physics_time_set_hz() {
        let mut pt = PhysicsTime::new(60);
        pt.set_hz(120);
        assert!((pt.fixed_dt() - 1.0 / 120.0).abs() < 1e-6);
    }

    /// Drives the accumulator at `render_hz` against a `fixed_hz` step and returns, for each
    /// simulated step, how many rendered frames had passed since the previous one — i.e. how
    /// many frames in a row a renderer that does not interpolate draws the *same* pose.
    fn hold_lengths(render_hz: u32, fixed_hz: u32, frames: u32) -> Vec<u32> {
        let mut pt = PhysicsTime::new(fixed_hz);
        let render_dt = 1.0 / render_hz as f32;
        let mut holds = Vec::new();
        let mut since = 0u32;
        for _ in 0..frames {
            pt.accumulate(render_dt);
            let mut stepped = false;
            while pt.should_step() {
                pt.consume_step();
                stepped = true;
            }
            pt.compute_alpha();
            since += 1;
            if stepped {
                holds.push(since);
                since = 0;
            }
        }
        holds
    }

    /// **What not interpolating costs, as a number.** This is the measurement behind
    /// [`PhysicsTime::alpha`]'s documentation, and the reason that documentation says the engine
    /// does not spend it.
    ///
    /// At 60 Hz physics on a 60 Hz display every pose is drawn exactly once and `alpha` never
    /// leaves 0 — nothing to interpolate, which is why the defect is invisible in the common
    /// case. Off that beat it is not: at 144 Hz each pose is held for **two or three** frames in
    /// an irregular 3,2,3,2,3,2,2… pattern, so the apparent per-frame displacement of a body
    /// moving at a constant speed swings by 50 % between neighbouring frames. That swing is the
    /// stutter; a uniform hold (300 Hz below: always 5) is merely a slideshow and looks smooth.
    #[test]
    fn a_render_rate_off_the_physics_beat_holds_each_pose_for_an_uneven_number_of_frames() {
        let on_beat = hold_lengths(60, 60, 240);
        assert!(
            on_beat.iter().all(|&h| h == 1),
            "60 Hz render against 60 Hz physics must draw every pose exactly once: {on_beat:?}"
        );

        let beating = hold_lengths(144, 60, 240);
        assert!(
            beating.contains(&2) && beating.contains(&3),
            "144 Hz against 60 Hz must alternate 2- and 3-frame holds — that alternation is the \
             stutter interpolation would remove: {beating:?}"
        );
        assert!(
            beating.iter().all(|&h| h == 2 || h == 3),
            "and it must never hold longer than that: {beating:?}"
        );

        let uniform = hold_lengths(300, 60, 240);
        assert!(
            uniform.iter().all(|&h| h == 5),
            "300 Hz is an exact multiple: every pose held for the same 5 frames, no beat: \
             {uniform:?}"
        );
    }

    /// `alpha` is exactly the unsimulated fraction of a step, so `alpha * fixed_dt` is **how
    /// stale the drawn pose is**. On the 144 Hz beat above it climbs to nearly a whole step —
    /// 16.7 ms at 60 Hz, which for a body moving at 10 m/s is 16.7 cm of position, sawtoothing
    /// sixty times a second. Nothing in the engine spends it, so that is what the picture shows.
    #[test]
    fn alpha_is_the_staleness_of_the_pose_the_renderer_draws() {
        let mut pt = PhysicsTime::new(60);
        let render_dt = 1.0 / 144.0;
        let mut worst = 0.0f32;
        for _ in 0..240 {
            pt.accumulate(render_dt);
            while pt.should_step() {
                pt.consume_step();
            }
            pt.compute_alpha();
            assert_eq!(
                pt.alpha(),
                pt.accumulator() / pt.fixed_dt(),
                "alpha is the leftover measured in steps, and nothing else"
            );
            worst = worst.max(pt.alpha() * pt.fixed_dt());
        }
        assert!(
            worst > 0.015,
            "the drawn pose should fall nearly a full 1/60 s step behind at some point on this \
             beat; worst was {worst} s"
        );
    }
}
