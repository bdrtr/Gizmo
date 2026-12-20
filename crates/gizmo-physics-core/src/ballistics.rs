//! Where to throw: the launch velocity that lands a projectile on a point under gravity.
//!
//! An enemy that lobs a stone, a turret, a grenade's preview arc all ask the same question — "at
//! what velocity does this leave my hand to come down *there*?" — and each game solved the
//! quadratic itself (Fenerci's slinger was the one that asked the engine). Two forms: at a given
//! speed ([`launch_velocity`](crate::ballistics::launch_velocity), which has no answer beyond the speed's range), and in a given time
//! ([`launch_velocity_in`](crate::ballistics::launch_velocity_in), which always has one).
//!
//! Gravity is a magnitude along −Y, as `PhysicsWorld`'s default is. The answers are the exact
//! parabola; a fixed-step integrator follows it to within half a step of gravity (at 60 Hz, about
//! 8 cm low after a second of flight), and a body with damping falls shorter still.

use gizmo_math::Vec3;

/// Which of the two arcs that reach a target at one speed: the flat fast one or the tall slow one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Arc {
    /// The direct shot: least time in the air.
    #[default]
    Low,
    /// The lob: over a wall, and longer to see coming.
    High,
}

/// The velocity that takes a projectile from `from` to `to` when it leaves at `speed` (m/s) under
/// `gravity` (m/s², a magnitude, down). `None` when `to` is out of that speed's reach — or `speed`
/// or `gravity` is not positive.
///
/// ```
/// use gizmo_math::Vec3;
/// use gizmo_physics_core::ballistics::{launch_velocity, Arc};
///
/// let (from, to) = (Vec3::new(0.0, 1.5, 0.0), Vec3::new(10.0, 0.0, 0.0));
/// let v = launch_velocity(from, to, 14.0, 9.81, Arc::Low).unwrap();
/// assert!((v.length() - 14.0).abs() < 1e-3);
/// // Where it is when it has covered the ground between them.
/// let t = 10.0 / v.x;
/// let y = from.y + v.y * t - 0.5 * 9.81 * t * t;
/// assert!(y.abs() < 1e-3);
/// assert!(launch_velocity(from, to, 5.0, 9.81, Arc::Low).is_none()); // too far for 5 m/s
/// ```
#[must_use]
pub fn launch_velocity(from: Vec3, to: Vec3, speed: f32, gravity: f32, arc: Arc) -> Option<Vec3> {
    if !(speed > 0.0 && gravity > 0.0) {
        return None;
    }
    let flat = Vec3::new(to.x - from.x, 0.0, to.z - from.z);
    let d = flat.length();
    let h = to.y - from.y;
    let v2 = speed * speed;
    if d < 1.0e-4 {
        // Straight up or down: up only as high as the speed climbs.
        return (h <= 0.0 || v2 >= 2.0 * gravity * h).then(|| Vec3::Y * speed * h.signum());
    }
    let under = v2 * v2 - gravity * (gravity * d * d + 2.0 * h * v2);
    if under < 0.0 {
        return None;
    }
    let root = under.sqrt();
    let tan = match arc {
        Arc::Low => (v2 - root) / (gravity * d),
        Arc::High => (v2 + root) / (gravity * d),
    };
    let cos = 1.0 / (1.0 + tan * tan).sqrt();
    Some(flat / d * (speed * cos) + Vec3::Y * (speed * cos * tan))
}

/// The velocity that takes a projectile from `from` to `to` in exactly `seconds` under `gravity`
/// (m/s², a magnitude, down). Always an answer: a short time is a fast flat throw, a long one a
/// lob. `seconds` is taken as at least a millisecond.
///
/// ```
/// use gizmo_math::Vec3;
/// use gizmo_physics_core::ballistics::launch_velocity_in;
///
/// let v = launch_velocity_in(Vec3::ZERO, Vec3::new(6.0, 2.0, 8.0), 1.5, 9.81);
/// let landed = v * 1.5 - Vec3::Y * (0.5 * 9.81 * 1.5 * 1.5);
/// assert!((landed - Vec3::new(6.0, 2.0, 8.0)).length() < 1e-3);
/// ```
#[must_use]
pub fn launch_velocity_in(from: Vec3, to: Vec3, seconds: f32, gravity: f32) -> Vec3 {
    let t = seconds.max(1.0e-3);
    (to - from) / t + Vec3::Y * (0.5 * gravity * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where a projectile is `t` seconds after leaving `from` at `v`.
    fn at(from: Vec3, v: Vec3, t: f32, gravity: f32) -> Vec3 {
        from + v * t - Vec3::Y * (0.5 * gravity * t * t)
    }

    /// Both arcs land on the target — uphill, downhill, off-axis — at the speed asked for, the
    /// high one later; a target past the speed's range, or straight up past its climb, has none.
    #[test]
    fn both_arcs_land_on_the_target_at_the_speed_asked_for() {
        let g = 9.81;
        let from = Vec3::new(1.0, 5.0, -2.0);
        for to in [
            Vec3::new(9.0, 0.0, 4.0),
            Vec3::new(-6.0, 8.0, -3.0),
            Vec3::new(1.0, 5.0, 10.0),
        ] {
            let mut times = Vec::new();
            for arc in [Arc::Low, Arc::High] {
                let v = launch_velocity(from, to, 16.0, g, arc).expect("in range");
                assert!(
                    (v.length() - 16.0).abs() < 1e-3,
                    "{arc:?}: speed {}",
                    v.length()
                );
                let flat = Vec3::new(to.x - from.x, 0.0, to.z - from.z).length();
                let t = flat / Vec3::new(v.x, 0.0, v.z).length();
                assert!(
                    (at(from, v, t, g) - to).length() < 1e-2,
                    "{arc:?} to {to:?} lands at {:?}",
                    at(from, v, t, g)
                );
                times.push(t);
            }
            assert!(times[1] > times[0], "the lob is the slower one: {times:?}");
        }
        assert!(launch_velocity(from, Vec3::new(60.0, 5.0, -2.0), 16.0, g, Arc::Low).is_none());
        assert!(launch_velocity(from, from + Vec3::Y * 20.0, 16.0, g, Arc::Low).is_none());
        assert_eq!(
            launch_velocity(from, from + Vec3::Y * 5.0, 16.0, g, Arc::Low),
            Some(Vec3::Y * 16.0)
        );
        assert!(launch_velocity(from, Vec3::ZERO, 0.0, g, Arc::Low).is_none());
    }

    /// A throw timed to land lands then, whatever the time.
    #[test]
    fn a_timed_throw_lands_on_time() {
        let (from, to) = (Vec3::new(0.0, 1.5, 0.0), Vec3::new(-7.0, 4.0, 3.0));
        for t in [0.4, 1.0, 2.5] {
            let v = launch_velocity_in(from, to, t, 9.81);
            assert!((at(from, v, t, 9.81) - to).length() < 1e-3, "{t} s");
        }
    }
}
