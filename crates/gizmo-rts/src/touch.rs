//! What fingers on a touch screen meant, for a strategy game: a tap, a tap held in place, a held
//! finger dragging a box, one finger dragging the view, two pinching it.
//!
//! A mouse has two buttons and a wheel; a finger has only where and how long. So the same finger
//! means different things by distance and time: down and up in place quickly is a [`Tap`]
//! (twice, close in time and place, a double tap); held still past [`TouchGestures::hold_s`] and
//! lifted is a [`Hold`]; held and then moved draws a [`Box`]; moved before the hold time drags the
//! view ([`TouchFrame::pan`]). A second finger makes the touch a pinch ([`TouchFrame::pinch`],
//! [`TouchFrame::two_pan`]) and nothing else until every finger is up — a pinch that ends with one
//! finger lifted first does not then select. [`TouchFrame::trace`] follows the one finger down from
//! where it started, whatever it is becoming: what a building's ghost or a road being drawn follows.
//!
//! Pure: fed the fingers each frame ([`Finger`]), it reads no device, so every rule is tested here.
//!
//! [`Tap`]: TouchGesture::Tap
//! [`Hold`]: TouchGesture::Hold
//! [`Box`]: TouchGesture::Box

use gizmo_math::Vec2;

/// A finger this frame, in window pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Finger {
    /// The platform's id for it, the same while it is down.
    pub id: u64,
    /// Where it is.
    pub at: Vec2,
    /// It came down this frame.
    pub started: bool,
    /// It lifted this frame (and `at` is where).
    pub ended: bool,
}

/// A finished touch, reported on the frame its finger lifts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TouchGesture {
    /// Down and up in place before the hold time.
    Tap {
        /// Where, window pixels.
        at: Vec2,
        /// It followed another tap quickly and close by.
        double: bool,
    },
    /// Held in place past the hold time, and lifted there.
    Hold {
        /// Where, window pixels.
        at: Vec2,
    },
    /// Held in place, then dragged: the rectangle between where it was held and where it lifted.
    Box {
        /// Top-left corner, window pixels.
        min: Vec2,
        /// Bottom-right corner.
        max: Vec2,
    },
}

/// The one finger down, from where it came down to where it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trace {
    /// Where it came down.
    pub from: Vec2,
    /// Where it is.
    pub at: Vec2,
    /// This is its first frame.
    pub started: bool,
    /// This is its last frame: it lifted at `at`.
    pub lifted: bool,
}

/// What the fingers did this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchFrame {
    /// A touch that ended this frame, and what it was.
    pub gesture: Option<TouchGesture>,
    /// A held finger dragging a box: the box so far, `(min, max)`, for drawing it.
    pub boxing: Option<(Vec2, Vec2)>,
    /// One finger dragging the view: how far it moved this frame, pixels.
    pub pan: Vec2,
    /// Two fingers: the distance between them now over a frame ago — above 1 spreading (zoom in),
    /// below 1 pinching; 1 without two fingers.
    pub pinch: f32,
    /// Two fingers: how far they moved together this frame, pixels.
    pub two_pan: Vec2,
    /// The one finger down, while it is the only one this touch has had.
    pub trace: Option<Trace>,
}

impl Default for TouchFrame {
    fn default() -> Self {
        Self {
            gesture: None,
            boxing: None,
            pan: Vec2::ZERO,
            pinch: 1.0,
            two_pan: Vec2::ZERO,
            trace: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Idle,
    /// One finger down, not moved past the slop, not yet held.
    Pressed {
        id: u64,
        from: Vec2,
        since: f64,
    },
    /// One finger dragging the view.
    Panning {
        id: u64,
        from: Vec2,
        last: Vec2,
    },
    /// One finger held in place past the hold time.
    Held {
        id: u64,
        from: Vec2,
    },
    /// A held finger that moved: a box.
    Boxing {
        id: u64,
        from: Vec2,
    },
    /// Two or more fingers have been down: a pinch, until every finger is up.
    Many,
}

/// Turns fingers into [`TouchFrame`]s. Keep one across frames.
#[derive(Clone, Debug)]
pub struct TouchGestures {
    /// Pixels a finger may move and still be a tap or a hold.
    pub slop_px: f32,
    /// Seconds a finger held in place takes to become a hold.
    pub hold_s: f64,
    /// Seconds within which a second tap is a double tap.
    pub double_s: f64,
    /// Pixels within which a second tap is a double tap.
    pub double_px: f32,
    state: State,
    last_tap: Option<(Vec2, f64)>,
    /// Where each finger down was last frame, for the pinch.
    last: Vec<(u64, Vec2)>,
}

impl Default for TouchGestures {
    /// 12 px of slop, a hold after 0.3 s, a double tap within 0.35 s and 40 px: a phone's finger in
    /// window pixels of a phone-sized frame.
    fn default() -> Self {
        Self {
            slop_px: 12.0,
            hold_s: 0.3,
            double_s: 0.35,
            double_px: 40.0,
            state: State::Idle,
            last_tap: None,
            last: Vec::new(),
        }
    }
}

impl TouchGestures {
    /// The same rules for a display of `density` window pixels per logical one: the distances
    /// scaled by it, so a finger's slop is the same size on every screen.
    #[must_use]
    pub fn for_density(density: f32) -> Self {
        let d = Self::default();
        let k = if density.is_finite() && density > 0.0 {
            density
        } else {
            1.0
        };
        Self {
            slop_px: d.slop_px * k,
            double_px: d.double_px * k,
            ..d
        }
    }

    /// Whether a touch is in progress.
    #[must_use]
    pub fn active(&self) -> bool {
        self.state != State::Idle
    }

    /// Forgets the touch in progress: what it was becoming is not reported.
    pub fn cancel(&mut self) {
        if self.state != State::Idle {
            self.state = State::Many;
        }
    }

    /// One frame: the fingers down (and those that lifted this frame), `now` seconds into the game.
    pub fn update(&mut self, fingers: &[Finger], now: f64) -> TouchFrame {
        let mut frame = TouchFrame::default();
        let down: Vec<&Finger> = fingers.iter().filter(|f| !f.ended).collect();

        // Two fingers: the pinch and the pan, from where each was a frame ago.
        if down.len() >= 2 {
            self.state = State::Many;
            let was = |f: &Finger| {
                self.last
                    .iter()
                    .find(|(id, _)| *id == f.id)
                    .map_or(f.at, |(_, p)| *p)
            };
            let (a, b) = (down[0], down[1]);
            let (now_d, before_d) = (a.at.distance(b.at), was(a).distance(was(b)));
            if before_d > 1.0 && now_d > 0.0 {
                frame.pinch = now_d / before_d;
            }
            frame.two_pan = ((a.at - was(a)) + (b.at - was(b))) / 2.0;
        }
        self.last = down.iter().map(|f| (f.id, f.at)).collect();

        match self.state {
            State::Idle => {
                if let [f] = fingers {
                    if f.started {
                        self.state = State::Pressed {
                            id: f.id,
                            from: f.at,
                            since: now,
                        };
                        frame.trace = Some(Trace {
                            from: f.at,
                            at: f.at,
                            started: true,
                            lifted: f.ended,
                        });
                        if f.ended {
                            // (down and up in one frame: a tap)
                            self.state = State::Idle;
                            frame.gesture = Some(self.tap(f.at, now));
                        }
                    }
                }
            }
            State::Pressed { id, from, since } => match fingers.iter().find(|f| f.id == id) {
                Some(f) => {
                    frame.trace = Some(Trace {
                        from,
                        at: f.at,
                        started: false,
                        lifted: f.ended,
                    });
                    let moved = f.at.distance(from) > self.slop_px;
                    if f.ended {
                        self.state = State::Idle;
                        frame.gesture = Some(if now - since >= self.hold_s {
                            TouchGesture::Hold { at: from }
                        } else {
                            self.tap(from, now)
                        });
                    } else if moved {
                        frame.pan = f.at - from;
                        self.state = State::Panning {
                            id,
                            from,
                            last: f.at,
                        };
                    } else if now - since >= self.hold_s {
                        self.state = State::Held { id, from };
                    }
                }
                None => self.state = State::Idle,
            },
            State::Panning { id, from, last } => match fingers.iter().find(|f| f.id == id) {
                Some(f) => {
                    frame.trace = Some(Trace {
                        from,
                        at: f.at,
                        started: false,
                        lifted: f.ended,
                    });
                    frame.pan = f.at - last;
                    self.state = if f.ended {
                        State::Idle
                    } else {
                        State::Panning {
                            id,
                            from,
                            last: f.at,
                        }
                    };
                }
                None => self.state = State::Idle,
            },
            State::Held { id, from } => match fingers.iter().find(|f| f.id == id) {
                Some(f) => {
                    frame.trace = Some(Trace {
                        from,
                        at: f.at,
                        started: false,
                        lifted: f.ended,
                    });
                    let moved = f.at.distance(from) > self.slop_px;
                    if f.ended {
                        self.state = State::Idle;
                        frame.gesture = Some(if moved {
                            boxed(from, f.at)
                        } else {
                            TouchGesture::Hold { at: from }
                        });
                    } else if moved {
                        self.state = State::Boxing { id, from };
                        frame.boxing = Some(corners(from, f.at));
                    }
                }
                None => self.state = State::Idle,
            },
            State::Boxing { id, from } => match fingers.iter().find(|f| f.id == id) {
                Some(f) => {
                    frame.trace = Some(Trace {
                        from,
                        at: f.at,
                        started: false,
                        lifted: f.ended,
                    });
                    if f.ended {
                        self.state = State::Idle;
                        frame.gesture = Some(boxed(from, f.at));
                    } else {
                        frame.boxing = Some(corners(from, f.at));
                    }
                }
                None => self.state = State::Idle,
            },
            State::Many => {
                if down.is_empty() {
                    self.state = State::Idle;
                }
            }
        }
        frame
    }

    /// A tap at `at`: double if it follows the last one closely.
    fn tap(&mut self, at: Vec2, now: f64) -> TouchGesture {
        let double = self
            .last_tap
            .is_some_and(|(p, t)| now - t <= self.double_s && p.distance(at) <= self.double_px);
        self.last_tap = if double { None } else { Some((at, now)) };
        TouchGesture::Tap { at, double }
    }
}

fn corners(a: Vec2, b: Vec2) -> (Vec2, Vec2) {
    (a.min(b), a.max(b))
}

fn boxed(a: Vec2, b: Vec2) -> TouchGesture {
    let (min, max) = corners(a, b);
    TouchGesture::Box { min, max }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn down(id: u64, x: f32, y: f32) -> Finger {
        Finger {
            id,
            at: Vec2::new(x, y),
            started: true,
            ended: false,
        }
    }
    fn at(id: u64, x: f32, y: f32) -> Finger {
        Finger {
            id,
            at: Vec2::new(x, y),
            started: false,
            ended: false,
        }
    }
    fn up(id: u64, x: f32, y: f32) -> Finger {
        Finger {
            id,
            at: Vec2::new(x, y),
            started: false,
            ended: true,
        }
    }

    #[test]
    fn down_and_up_in_place_is_a_tap_and_twice_a_double_tap() {
        let mut g = TouchGestures::default();
        assert_eq!(g.update(&[down(1, 100.0, 100.0)], 0.0).gesture, None);
        assert_eq!(
            g.update(&[up(1, 103.0, 101.0)], 0.1).gesture,
            Some(TouchGesture::Tap {
                at: Vec2::new(100.0, 100.0),
                double: false
            })
        );
        g.update(&[down(2, 110.0, 105.0)], 0.25);
        assert_eq!(
            g.update(&[up(2, 110.0, 105.0)], 0.3).gesture,
            Some(TouchGesture::Tap {
                at: Vec2::new(110.0, 105.0),
                double: true
            })
        );
        // A third is a first again; one far away is not a double.
        g.update(&[down(3, 400.0, 100.0)], 0.4);
        assert_eq!(
            g.update(&[up(3, 400.0, 100.0)], 0.45).gesture,
            Some(TouchGesture::Tap {
                at: Vec2::new(400.0, 100.0),
                double: false
            })
        );
        g.update(&[down(4, 100.0, 100.0)], 0.5);
        assert!(matches!(
            g.update(&[up(4, 100.0, 100.0)], 0.55).gesture,
            Some(TouchGesture::Tap { double: false, .. })
        ));
    }

    #[test]
    fn a_finger_that_moves_drags_the_view_and_selects_nothing() {
        let mut g = TouchGestures::default();
        g.update(&[down(1, 100.0, 100.0)], 0.0);
        assert_eq!(
            g.update(&[at(1, 130.0, 100.0)], 0.05).pan,
            Vec2::new(30.0, 0.0)
        );
        assert_eq!(
            g.update(&[at(1, 140.0, 90.0)], 0.1).pan,
            Vec2::new(10.0, -10.0)
        );
        // Held still a long time while dragging is still a drag, never a box.
        assert_eq!(g.update(&[at(1, 140.0, 90.0)], 1.0).boxing, None);
        let last = g.update(&[up(1, 150.0, 90.0)], 1.1);
        assert_eq!((last.pan, last.gesture), (Vec2::new(10.0, 0.0), None));
        assert!(!g.active());
    }

    #[test]
    fn held_in_place_is_a_hold_and_held_then_dragged_a_box() {
        let mut g = TouchGestures::default();
        g.update(&[down(1, 100.0, 100.0)], 0.0);
        g.update(&[at(1, 101.0, 100.0)], 0.35);
        assert_eq!(
            g.update(&[up(1, 101.0, 100.0)], 0.4).gesture,
            Some(TouchGesture::Hold {
                at: Vec2::new(100.0, 100.0)
            })
        );

        g.update(&[down(2, 200.0, 200.0)], 1.0);
        g.update(&[at(2, 200.0, 200.0)], 1.31);
        let dragging = g.update(&[at(2, 120.0, 260.0)], 1.4);
        assert_eq!(
            (dragging.boxing, dragging.pan),
            (
                Some((Vec2::new(120.0, 200.0), Vec2::new(200.0, 260.0))),
                Vec2::ZERO
            ),
            "a box, not a pan"
        );
        assert_eq!(
            g.update(&[up(2, 100.0, 300.0)], 1.5).gesture,
            Some(TouchGesture::Box {
                min: Vec2::new(100.0, 200.0),
                max: Vec2::new(200.0, 300.0)
            })
        );
    }

    #[test]
    fn two_fingers_pinch_and_pan_and_end_in_nothing() {
        let mut g = TouchGestures::default();
        g.update(&[down(1, 100.0, 100.0)], 0.0);
        let both = g.update(&[at(1, 100.0, 100.0), down(2, 200.0, 100.0)], 0.05);
        assert_eq!((both.pinch, both.trace), (1.0, None));
        let spread = g.update(&[at(1, 90.0, 100.0), at(2, 240.0, 100.0)], 0.1);
        assert!((spread.pinch - 1.5).abs() < 1e-5, "{}", spread.pinch);
        assert_eq!(spread.two_pan, Vec2::new(15.0, 0.0));
        // One lifted, then the other: no tap, no hold, whatever the time.
        assert_eq!(
            g.update(&[up(2, 240.0, 100.0), at(1, 90.0, 100.0)], 0.2)
                .gesture,
            None
        );
        assert_eq!(g.update(&[at(1, 90.0, 100.0)], 1.0).gesture, None);
        assert_eq!(g.update(&[up(1, 90.0, 100.0)], 1.1).gesture, None);
        assert!(!g.active());
    }

    #[test]
    fn the_trace_follows_the_one_finger_from_where_it_came_down() {
        let mut g = TouchGestures::default();
        assert_eq!(
            g.update(&[down(1, 10.0, 10.0)], 0.0).trace,
            Some(Trace {
                from: Vec2::splat(10.0),
                at: Vec2::splat(10.0),
                started: true,
                lifted: false
            })
        );
        assert_eq!(
            g.update(&[at(1, 60.0, 10.0)], 0.1).trace,
            Some(Trace {
                from: Vec2::splat(10.0),
                at: Vec2::new(60.0, 10.0),
                started: false,
                lifted: false
            })
        );
        assert_eq!(
            g.update(&[up(1, 70.0, 10.0)], 0.2).trace,
            Some(Trace {
                from: Vec2::splat(10.0),
                at: Vec2::new(70.0, 10.0),
                started: false,
                lifted: true
            })
        );
        assert_eq!(g.update(&[], 0.3).trace, None);
    }

    #[test]
    fn a_denser_screen_has_a_wider_slop() {
        let g = TouchGestures::for_density(2.0);
        assert_eq!((g.slop_px, g.double_px), (24.0, 80.0));
    }
}
