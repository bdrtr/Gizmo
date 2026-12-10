//! `time::` — the frame's clock.
//!
//! ```rhai
//! this.t += time::dt();
//! ```

use crate::call::{add, frame, Outcome};
use rhai::{Module, FLOAT};

/// The `time` module.
pub(crate) fn module() -> Module {
    let mut m = Module::new();
    // Seconds this frame stands for — the same `dt` `on_update` gets in its `ctx`.
    add(&mut m, "dt", || -> Outcome<FLOAT> {
        frame("time::dt", |f| FLOAT::from(f.dt))
    });
    // Seconds since the engine was made, summed from every frame's `dt`.
    add(&mut m, "elapsed", || -> Outcome<FLOAT> {
        frame("time::elapsed", |f| FLOAT::from(f.elapsed))
    });
    // Frames per second: one over how long this frame really took, which `dt` is not after a stall
    // (a host caps it). This frame's alone — a counter averages it, by adding up `1 / fps`.
    add(&mut m, "fps", || -> Outcome<FLOAT> {
        frame("time::fps", |f| FLOAT::from(f.fps))
    });
    m
}

#[cfg(test)]
mod tests {
    use crate::testing::run_reading;
    use gizmo_core::World;

    /// `run_reading` runs one frame of 1/60 s on a fresh engine.
    #[test]
    fn the_clock_reads_the_frame() {
        let world = World::new();
        // `dt` is an `f32` widened to a script's decimal, so near 1/60 rather than equal to it.
        assert_eq!(
            run_reading(&world, "(time::dt() - 1.0 / 60.0).abs() < 1e-6"),
            "true"
        );
        assert_eq!(run_reading(&world, "time::elapsed() == time::dt()"), "true");
        assert_eq!(
            run_reading(&world, "(time::fps() - 60.0).abs() < 0.01"),
            "true"
        );
    }

    /// A host caps the `dt` it plays a slow frame with; the frame rate is still the real one.
    #[test]
    fn the_frame_rate_is_the_clocks_and_not_the_capped_dts() {
        let mut world = World::new();
        let mut time = gizmo_core::time::Time::new();
        time.update(1.0 / 60.0);
        time.set_measured_dt(0.2);
        world.insert_resource(time);
        assert_eq!(
            run_reading(&world, "(time::fps() - 5.0).abs() < 0.01"),
            "true"
        );
        assert_eq!(
            run_reading(&world, "(time::dt() - 1.0 / 60.0).abs() < 1e-6"),
            "true"
        );
    }
}
