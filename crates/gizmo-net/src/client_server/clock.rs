//! The server's timeline, as a client can know it: [`ServerClock`].
//!
//! What a server sends is true of a moment on the server — its tick. What a client has is the
//! moment a message happened to arrive, and on a real network the two do not keep step: over a
//! link of 80 ± 15 ms, states the server made 16.7 ms apart arrive anywhere from 0 to 47 ms
//! apart. A client that draws by arrival draws that unevenness. [`SnapshotInterpolator`] asks for
//! "the same clock as the snapshots' times" and nothing gave a client the server's, so `kovala`
//! and Tepiş stamped snapshots with their own clock on arrival: a runner at a steady 7 m/s was
//! drawn moving anywhere from nothing to four steps in a frame, and a ball extrapolated by
//! "time since its last message" jumped 0.58 m where it moves 0.25 (Tepiş, 2026-12-22).
//!
//! The clock listens to when messages arrive and what server time they carry, and answers one
//! question: what is the server's time *now*, on the client's clock — for the fastest way across
//! the link. Stamp snapshots with the server's time and ask the interpolator for
//! [`ServerClock::now`]: jitter then only decides how early a snapshot is in the buffer, not
//! where it is on the timeline.
//!
//! ```
//! use gizmo_net::client_server::clock::ServerClock;
//! use gizmo_net::client_server::interpolation::SnapshotInterpolator;
//!
//! const TICK: f64 = 1.0 / 60.0;
//! let mut clock = ServerClock::new();
//! let mut other = SnapshotInterpolator::new(100.0);
//! let mut local_time = 0.0;
//! # let (server_tick, position, rotation) = (1u32, [0.0f32; 3], [0.0f32, 0.0, 0.0, 1.0]);
//! // A frame: a state the server made at `server_tick` arrives…
//! local_time += 1.0 / 60.0;
//! let server_time = f64::from(server_tick) * TICK;
//! clock.observe(server_time, local_time);
//! other.add_snapshot(server_time, position, rotation);
//! // …and the other player is drawn where it was on the server's timeline.
//! if let Some(now) = clock.now(local_time) {
//!     let _drawn = other.get_interpolated_transform(now);
//! }
//! ```
//!
//! [`SnapshotInterpolator`]: super::interpolation::SnapshotInterpolator

use std::collections::VecDeque;

/// An estimate of the server's time on the client's clock. See the [module](self).
///
/// **What it estimates.** A message stamped `server_time` that arrives at `local_time` says the
/// two clocks are `server_time - local_time` apart, less however long it took to cross. The
/// crossing is never negative, so of the messages heard lately, the one with the largest
/// difference took the least time: that difference is the offset. [`now`](Self::now) is therefore
/// the server time of a message that would arrive this instant by the fastest recent crossing —
/// behind the server's true time by that crossing, which a client cannot know and an interpolator
/// does not need. A message that arrives late is simply older than `now` by its lateness.
///
/// **It does not jump.** The offset closes on a new estimate gradually — a share of the
/// difference each moment ([`settle`](Self::settle)), and never faster than
/// [`max_slew`](Self::max_slew) of the time that passes — so `now` runs a little fast or slow
/// rather than skipping; only a difference larger than [`snap`](Self::snap) (the first message, a
/// server that stalled) is taken at once. With no messages at all it runs on with the local
/// clock.
///
/// **A server that stalled is noticed in a quarter of a second.** Its time stands still while it does,
/// and from then every message is late by as much — while the fast ones from before are in the window
/// for the rest of it. A clock that went by those was ahead of the server until they left, and everyone
/// drawn by it stood at their last state for a second. So when the latest messages (a dozen of them, a
/// quarter second at least) are all later than the window's fastest by more than twice what they differ
/// among themselves, it is the timeline that moved, not the messages that were held up, and what was
/// heard before them is forgotten.
///
/// **A state can be newer than `now`.** While the clock is still closing on a faster crossing
/// than it had settled on, a state that came by that crossing is stamped a little after `now`.
/// `now - server_time` is then negative, and it means what it says: draw the state that far
/// *back* along its velocity. Clamped at zero, a ball stood still for a frame and then jumped two
/// (Tepiş, 2026-12-22).
///
/// Both times are in seconds, on any two clocks that run at the same rate: a tick count times the
/// tick length for the server's, the sum of the frame times for the client's.
#[derive(Debug, Clone)]
pub struct ServerClock {
    /// (`local_time`, `server_time - local_time`) of the messages inside the window.
    heard: VecDeque<(f64, f64)>,
    /// The offset in use: `server = local + offset`. `None` until the first message.
    offset: Option<f64>,
    /// `local_time` of the last message, to slew by the time that passed since.
    last_local: f64,
    /// Seconds of history the fastest crossing is looked for in. Long enough to hold one message
    /// that crossed quickly, short enough to follow a route that got slower. 1 s by default.
    pub window: f64,
    /// Seconds in which the offset closes about two thirds of its distance to a new estimate.
    /// 0.5 s by default: a tick's worth of difference — what frame-quantised arrivals make the
    /// estimate wander by — moves `now` by a few parts in a hundred of real time.
    pub settle: f64,
    /// The most the estimate may gain or lose on the local clock, as a share of the time that
    /// passes, however far it has to go. 0.1 by default: `now` runs between 0.9 and 1.1 times
    /// real time.
    pub max_slew: f64,
    /// A difference between the estimate and the offset in use larger than this, in seconds, is
    /// taken at once. 0.25 s by default.
    pub snap: f64,
}

impl Default for ServerClock {
    fn default() -> Self {
        Self::new()
    }
}

impl ServerClock {
    /// A clock that has heard nothing yet.
    pub fn new() -> Self {
        Self {
            heard: VecDeque::new(),
            offset: None,
            last_local: 0.0,
            window: 1.0,
            settle: 0.5,
            max_slew: 0.1,
            snap: 0.25,
        }
    }

    /// A message stamped `server_time` arrived at `local_time`. Call for every message that
    /// carries the server's time, late and out-of-order ones included: a late one costs nothing,
    /// it only fails to be the fastest.
    pub fn observe(&mut self, server_time: f64, local_time: f64) {
        if !server_time.is_finite() || !local_time.is_finite() {
            return;
        }
        self.heard.push_back((local_time, server_time - local_time));
        while self
            .heard
            .front()
            .is_some_and(|&(at, _)| local_time - at > self.window)
        {
            self.heard.pop_front();
        }
        self.forget_before_a_stall(local_time);
        let fastest = self
            .heard
            .iter()
            .map(|&(_, difference)| difference)
            .fold(f64::NEG_INFINITY, f64::max);
        self.offset = Some(match self.offset {
            Some(offset) if (fastest - offset).abs() <= self.snap => {
                let passed = (local_time - self.last_local).max(0.0);
                let share = if self.settle > 0.0 {
                    1.0 - (-passed / self.settle).exp()
                } else {
                    1.0
                };
                let most = self.max_slew * passed;
                offset + ((fastest - offset) * share).clamp(-most, most)
            }
            _ => fastest,
        });
        self.last_local = local_time;
    }

    /// Drops what was heard before the latest messages, if those say that the server's timeline has
    /// fallen back since: see the type.
    fn forget_before_a_stall(&mut self, local_time: f64) {
        /// The latest messages: so many, over so long.
        const LATEST: usize = 12;
        const SPAN: f64 = 0.25;
        /// A smaller step than this is no more than frames falling between ticks.
        const STEP: f64 = 0.02;
        let bounds = |heard: &mut dyn Iterator<Item = &(f64, f64)>| {
            heard.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &(_, d)| {
                (lo.min(d), hi.max(d))
            })
        };
        let latest = (self.heard.iter().rev())
            .take_while(|&&(at, _)| local_time - at <= SPAN)
            .count()
            .max(LATEST);
        let Some(before) = self.heard.len().checked_sub(latest) else {
            return;
        };
        let (slowest, fastest) = bounds(&mut self.heard.iter().skip(before));
        let (_, was) = bounds(&mut self.heard.iter().take(before));
        if was - fastest > (2.0 * (fastest - slowest)).max(STEP) {
            self.heard.drain(..before);
        }
    }

    /// The server's time at `local_time`, for the fastest recent crossing; `None` until a message
    /// has been heard.
    ///
    /// Give it to [`SnapshotInterpolator::get_interpolated_transform`](super::interpolation::SnapshotInterpolator::get_interpolated_transform)
    /// when the snapshots are stamped with the server's time. `now - server_time` of the state in
    /// hand is how stale it is: how far to carry a ball along its velocity — back, when it is
    /// negative.
    pub fn now(&self, local_time: f64) -> Option<f64> {
        self.offset.map(|offset| local_time + offset)
    }

    /// How much later the slowest message of the window arrived than the fastest, in seconds: the
    /// jitter this clock has seen. 0 until two messages have been heard.
    ///
    /// An interpolation delay has to cover this and the gap between two states, and a lost state
    /// or two on top.
    pub fn spread(&self) -> f64 {
        let (least, most) = self
            .heard
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &(_, d)| {
                (lo.min(d), hi.max(d))
            });
        if most >= least {
            most - least
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_server::interpolation::SnapshotInterpolator;

    const TICK: f64 = 1.0 / 60.0;

    /// A stream of numbers in `0.0..1.0`, the same every run.
    fn rolls(mut seed: u64) -> impl FnMut() -> f64 {
        move || {
            seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = seed;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            (((z ^ (z >> 31)) >> 11) as f64) / (1u64 << 53) as f64
        }
    }

    /// A server that makes a state every tick and a client that draws every frame, with `delay`
    /// deciding how long each state takes to cross. `frame` is given the client's time and what
    /// arrived in it (server time of each state), in the order it arrived.
    fn play(seconds: f64, mut delay: impl FnMut(u32) -> f64, mut frame: impl FnMut(f64, &[f64])) {
        // The client's clock started 123.4 s before the server's, and its frames fall between
        // the server's ticks.
        let ahead = 123.4;
        let ticks = (seconds / TICK) as u32;
        let mut in_flight: Vec<(f64, f64)> = (1..=ticks)
            .map(|tick| {
                let made = f64::from(tick) * TICK;
                (made + delay(tick), made)
            })
            .collect();
        in_flight.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut next = 0;
        let mut frames = 0u32;
        loop {
            frames += 1;
            let server_time = f64::from(frames) * TICK + 0.004;
            if server_time > seconds + 1.0 {
                break;
            }
            let mut arrived = Vec::new();
            while next < in_flight.len() && in_flight[next].0 <= server_time {
                arrived.push(in_flight[next].1);
                next += 1;
            }
            frame(server_time + ahead, &arrived);
        }
    }

    /// Over a jittery link the clock settles on the fastest crossing and then keeps to it: `now`
    /// trails the server's true time by the least the link takes, within a frame, and advances
    /// by a frame every frame.
    #[test]
    fn the_clock_settles_on_the_fastest_crossing_and_runs_evenly() {
        let mut roll = rolls(3);
        // 65–95 ms: 80 ± 15.
        let delay = move |_| 0.065 + 0.030 * roll();
        let mut clock = ServerClock::new();
        let (mut last, mut uneven, mut behind) = (None::<f64>, 0.0f64, Vec::new());
        play(10.0, delay, |local, arrived| {
            for &server_time in arrived {
                clock.observe(server_time, local);
            }
            let Some(now) = clock.now(local) else { return };
            // The server's true time at this instant is `local - 123.4`.
            let true_now = local - 123.4;
            if true_now > 3.0 {
                behind.push(true_now - now);
                if let Some(last) = last {
                    uneven = uneven.max((now - last - TICK).abs());
                }
            }
            last = Some(now);
        });
        let (least, most) = behind.iter().fold((f64::INFINITY, 0.0f64), |(lo, hi), &b| {
            (lo.min(b), hi.max(b))
        });
        assert!(
            least >= 0.065 - 1e-9 && most <= 0.065 + TICK + 0.002,
            "now trails the server by {least:.4}–{most:.4} s; the fastest crossing is 0.065 s"
        );
        assert!(
            uneven <= TICK * 0.05 + 1e-9,
            "now advanced {uneven:.5} s off a frame's length in one frame"
        );
        assert!(
            (0.020..=0.030 + TICK).contains(&clock.spread()),
            "30 ms of jitter was measured as {:.4} s",
            clock.spread()
        );
    }

    /// **Drawn on the server's timeline, a steady runner is steady.** Seven metres a second, a
    /// state every tick, 80 ± 15 ms to cross and one state in twenty lost. Stamped with the
    /// server's time and drawn at the clock's `now`, every frame moves the runner one frame's
    /// worth. Stamped with the moment they arrived — all a client could do without the clock —
    /// the same states draw a runner that lurches.
    #[test]
    fn a_steady_runner_is_drawn_steadily_through_jitter_and_loss() {
        let speed = 7.0;
        let run = |by_server_time: bool| {
            let (mut roll, mut lost) = (rolls(9), rolls(21));
            let delay = move |_| {
                if lost() < 0.05 {
                    f64::INFINITY
                } else {
                    0.065 + 0.030 * roll()
                }
            };
            let mut clock = ServerClock::new();
            let mut runner = SnapshotInterpolator::new(100.0);
            let (mut last, mut worst) = (None::<f32>, 0.0f32);
            play(10.0, delay, |local, arrived| {
                for &server_time in arrived {
                    clock.observe(server_time, local);
                    let x = (server_time * speed) as f32;
                    let stamp = if by_server_time { server_time } else { local };
                    runner.add_snapshot(stamp, [x, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]);
                }
                let at = if by_server_time {
                    clock.now(local)
                } else {
                    Some(local)
                };
                let Some((p, _)) = at.and_then(|t| runner.get_interpolated_transform(t)) else {
                    return;
                };
                if local - 123.4 > 3.0 && local - 123.4 < 9.5 {
                    if let Some(last) = last {
                        let step = p[0] - last;
                        worst = worst.max((step - (speed * TICK) as f32).abs());
                    }
                }
                last = Some(p[0]);
            });
            worst
        };
        let frame = (speed * TICK) as f32;
        let (on_the_timeline, by_arrival) = (run(true), run(false));
        assert!(
            on_the_timeline < frame * 0.06,
            "on the server's timeline a frame's step was off by {on_the_timeline:.4} m of {frame:.4}"
        );
        assert!(
            by_arrival > frame,
            "the test's own premise: by arrival the step is off by {by_arrival:.4} m of {frame:.4}"
        );
    }

    /// The first message sets the clock, a server that stalls for a second is taken at once, a
    /// route that gets slower is followed without a jump, and silence changes nothing.
    #[test]
    fn the_clock_snaps_to_a_stall_and_slews_to_a_slower_route() {
        let mut clock = ServerClock::new();
        assert_eq!(clock.now(5.0), None);
        clock.observe(100.0, 5.0);
        assert_eq!(clock.now(5.0), Some(100.0));
        // Nothing heard: it runs on with the local clock.
        assert_eq!(clock.now(7.5), Some(102.5));

        // A steady 60 Hz for two seconds.
        let (mut local, mut server) = (5.0, 100.0);
        let hear = |clock: &mut ServerClock, local: &mut f64, server: &mut f64, lag: f64| {
            *local += TICK;
            *server += TICK;
            clock.observe(*server - lag, *local);
        };
        for _ in 0..120 {
            hear(&mut clock, &mut local, &mut server, 0.0);
        }
        let before = clock.now(local).expect("heard");
        assert!((before - server).abs() < 1e-9);

        // The route gets 40 ms slower. The old fast messages leave the window after a second;
        // from then the clock gives the 40 ms up a share at a time, never a tenth of a frame in
        // a frame.
        let mut worst_step = 0.0f64;
        let mut last = before;
        for _ in 0..240 {
            hear(&mut clock, &mut local, &mut server, 0.040);
            let now = clock.now(local).expect("heard");
            worst_step = worst_step.max((now - last - TICK).abs());
            last = now;
        }
        assert!(
            worst_step <= TICK * 0.1 + 1e-9,
            "the clock moved {worst_step:.5} s off a frame in one frame while slewing"
        );
        assert!(
            (last - (server - 0.040)).abs() < 0.001,
            "four seconds on, the clock is {:.4} s from the slower route",
            last - (server - 0.040)
        );

        // The server stalls for a second: its time stands still while the client's runs.
        local += 1.0;
        for _ in 0..70 {
            hear(&mut clock, &mut local, &mut server, 0.040);
        }
        let now = clock.now(local).expect("heard");
        assert!(
            (now - (server - 0.040)).abs() < 1e-6,
            "after a stall the clock is {:.3} s off",
            now - (server - 0.040)
        );
    }

    /// **After a server stalls, its clock is its own again in a third of a second**, over a link that
    /// jitters too, and does not run ahead of it for as long as the messages from before are remembered.
    #[test]
    fn a_stall_is_over_soon_after_it_is_over() {
        for stall in [0.4, 1.0, 3.0] {
            let mut roll = rolls(5);
            let mut clock = ServerClock::new();
            let (mut local, mut server) = (5.0, 100.0);
            for _ in 0..180 {
                (local, server) = (local + TICK, server + TICK);
                clock.observe(server - 0.065 - 0.030 * roll(), local);
            }
            local += stall;
            for _ in 0..20 {
                (local, server) = (local + TICK, server + TICK);
                clock.observe(server - 0.065 - 0.030 * roll(), local);
            }
            let ahead = clock.now(local).expect("heard") - (server - 0.065);
            assert!(
                ahead.abs() < 0.02,
                "a third of a second after {stall} s of standing still, the clock is {ahead:.3} s off"
            );
        }
    }

    /// Messages that were only held up — the network stood still for a moment, not the server — change
    /// nothing: they come all at once, each less late than the one before.
    #[test]
    fn a_held_up_network_is_not_a_stall() {
        let mut clock = ServerClock::new();
        let (mut local, mut server) = (5.0, 100.0);
        for _ in 0..120 {
            (local, server) = (local + TICK, server + TICK);
            clock.observe(server - 0.065, local);
        }
        local += 0.5;
        for _ in 0..30 {
            server += TICK;
            clock.observe(server - 0.065, local);
        }
        for _ in 0..60 {
            (local, server) = (local + TICK, server + TICK);
            clock.observe(server - 0.065, local);
            let off = clock.now(local).expect("heard") - (server - 0.065);
            assert!(off.abs() < 1e-6, "the clock moved {off:.4} s");
        }
    }
}
