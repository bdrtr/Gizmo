//! Long work that can stop between its parts, for where there is no other thread to do it on.
//!
//! An import is written once, as an `async fn` that calls [`Pace::rest`] between its parts. A thread runs
//! it through with [`at_once`]; a frame gives it a slice of time with [`slice`] and comes back to it in the
//! next. There is no executor and nothing is waited for: the only thing that suspends is `rest`, and in a browser
//! an image the browser is decoding (`super::web_image`), which is looked at again each frame.

use std::future::Future;
use std::pin::{pin, Pin};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use gizmo_core::time::Instant;

/// When the work is to stop for now; the default never does.
#[derive(Clone, Default)]
pub(crate) struct Pace {
    until: Option<Arc<Mutex<Instant>>>,
    /// Whether it is come back to, so that it may wait for what is done elsewhere.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    waits: bool,
}

impl Pace {
    /// One that [`slice`] winds.
    pub(crate) fn sliced() -> Self {
        Self {
            until: Some(Arc::new(Mutex::new(Instant::now()))),
            waits: true,
        }
    }

    /// One for work the browser's own executor runs: it goes on without a stop, but may wait.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn waiting() -> Self {
        Self {
            until: None,
            waits: true,
        }
    }

    /// Whether the work may wait for what is done elsewhere: a browser's thread.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn waits(&self) -> bool {
        self.waits
    }

    /// Whether it never stops, so that parts may be worked on side by side.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn is_through(&self) -> bool {
        self.until.is_none()
    }

    /// Between two parts: goes on while there is time left, and stops until the next slice when not.
    pub(crate) async fn rest(&self) {
        let Some(until) = &self.until else { return };
        let over = Instant::now() >= *until.lock().unwrap_or_else(|e| e.into_inner());
        let mut rested = !over;
        std::future::poll_fn(|_| {
            if std::mem::replace(&mut rested, true) {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
    }
}

/// `work` to its end. It is to be paced by [`Pace::default`], which never stops.
pub(crate) fn at_once<T>(work: impl Future<Output = T>) -> T {
    match pin!(work).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(done) => done,
        Poll::Pending => unreachable!("work with no pace does not stop"),
    }
}

/// `work`, paced by `pace`, for `budget` and to the end of the part it is in by then. What it makes, once
/// it is through; it is not to be called again after that.
pub(crate) fn slice<T, F: Future<Output = T> + ?Sized>(
    work: Pin<&mut F>,
    pace: &Pace,
    budget: Duration,
) -> Option<T> {
    if let Some(until) = &pace.until {
        *until.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now() + budget;
    }
    match work.poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(done) => Some(done),
        Poll::Pending => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn count_to(n: u32, pace: Pace) -> u32 {
        for _ in 0..n {
            pace.rest().await;
        }
        n
    }

    /// With no time at all a slice still does a part, so the work ends; with plenty it is one slice.
    #[test]
    fn work_stops_when_its_time_is_up_and_never_for_good() {
        let slices = |budget| {
            let pace = Pace::sliced();
            let mut work = pin!(count_to(5, pace.clone()));
            let mut slices = 1;
            while slice(work.as_mut(), &pace, budget).is_none() {
                slices += 1;
            }
            slices
        };
        assert_eq!(slices(Duration::ZERO), 6);
        assert_eq!(slices(Duration::from_secs(60)), 1);
        assert_eq!(at_once(count_to(5, Pace::default())), 5);
    }
}
