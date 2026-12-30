//! `sin`, `exp`, `atan2` and their kin with **the same bits on every operating system**.
//!
//! Rust's `f32::sin` asks the platform's C library, and glibc and the Windows runtime differ in the
//! last bit for some arguments. Addition, multiplication, division and `sqrt` are exact by IEEE 754
//! and need nothing. So these few functions were all that kept two machines from simulating one
//! match alike: in a rollback game between Linux and Windows a body parted from itself in the last
//! bit, and a second later a punch landed on one side only.
//!
//! The physics crates use these for everything a step reads (a test holds them to it). A game whose
//! peers simulate the same rules should too, in the rules; what is only drawn has no need of them.
//!
//! What stays the caller's: the same build on both sides, for the same processor family — glam's
//! SIMD sums in a different order on x86-64, on ARM and without SIMD.

use crate::{Quat, Vec3};

/// The sine of `x` radians.
#[inline]
#[must_use]
pub fn sin(x: f32) -> f32 {
    libm::sinf(x)
}

/// The cosine of `x` radians.
#[inline]
#[must_use]
pub fn cos(x: f32) -> f32 {
    libm::cosf(x)
}

/// The sine and the cosine of `x` radians.
#[inline]
#[must_use]
pub fn sin_cos(x: f32) -> (f32, f32) {
    libm::sincosf(x)
}

/// The tangent of `x` radians.
#[inline]
#[must_use]
pub fn tan(x: f32) -> f32 {
    libm::tanf(x)
}

/// The arc cosine of `x`; NaN outside `[-1, 1]`.
#[inline]
#[must_use]
pub fn acos(x: f32) -> f32 {
    libm::acosf(x)
}

/// The arc tangent of `x`.
#[inline]
#[must_use]
pub fn atan(x: f32) -> f32 {
    libm::atanf(x)
}

/// The angle of the point `(x, y)`, as `y.atan2(x)`.
#[inline]
#[must_use]
pub fn atan2(y: f32, x: f32) -> f32 {
    libm::atan2f(y, x)
}

/// `e` to the power of `x`.
#[inline]
#[must_use]
pub fn exp(x: f32) -> f32 {
    libm::expf(x)
}

/// The natural logarithm of `x`.
#[inline]
#[must_use]
pub fn ln(x: f32) -> f32 {
    libm::logf(x)
}

/// `x` to the power of `y`.
#[inline]
#[must_use]
pub fn powf(x: f32, y: f32) -> f32 {
    libm::powf(x, y)
}

/// The cube root of `x`.
#[inline]
#[must_use]
pub fn cbrt(x: f32) -> f32 {
    libm::cbrtf(x)
}

/// The length of `(x, y)`.
#[inline]
#[must_use]
pub fn hypot(x: f32, y: f32) -> f32 {
    libm::hypotf(x, y)
}

/// [`Quat::from_axis_angle`]; `axis` is of unit length.
#[inline]
#[must_use]
pub fn from_axis_angle(axis: Vec3, angle: f32) -> Quat {
    let (s, c) = sin_cos(angle * 0.5);
    Quat::from_xyzw(axis.x * s, axis.y * s, axis.z * s, c)
}

/// [`Quat::from_scaled_axis`]: about `v`, by its length.
#[inline]
#[must_use]
pub fn from_scaled_axis(v: Vec3) -> Quat {
    let length = v.length();
    if length == 0.0 {
        Quat::IDENTITY
    } else {
        from_axis_angle(v / length, length)
    }
}

/// [`Quat::to_axis_angle`]: the axis is `X` where there is no turn.
#[inline]
#[must_use]
pub fn to_axis_angle(q: Quat) -> (Vec3, f32) {
    let v = Vec3::new(q.x, q.y, q.z);
    let length = v.length();
    if length >= 1.0e-8 {
        (v / length, 2.0 * atan2(length, q.w))
    } else {
        (Vec3::X, 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples() -> impl Iterator<Item = f32> {
        (0..4000).map(|i| (i as f32 - 2000.0) * 0.003_7)
    }

    /// The bits themselves: whatever runs this test, on whatever system, has these. A change of
    /// `libm`'s that moves one breaks matches between two builds and should be known.
    #[test]
    fn the_bits_are_the_same_everywhere() {
        // FNV-1a over every result, so that one number stands for all of them.
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut eat = |x: f32| {
            for b in x.to_bits().to_le_bytes() {
                h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
            }
        };
        for x in samples() {
            for r in [
                sin(x),
                cos(x),
                tan(x),
                atan(x),
                exp(x),
                atan2(x, 1.3),
                acos(x / 7.5),
                ln(x.abs() + 0.01),
                powf(x.abs() + 0.01, 1.7),
                hypot(x, 0.7),
                cbrt(x),
            ] {
                eat(r);
            }
        }
        assert_eq!(h, 0xcd443b6a75426cba, "{h:#018x}");
    }

    /// They are the functions they are named after.
    #[test]
    fn they_agree_with_the_platform_to_the_last_bits() {
        let near = |a: f32, b: f32| (a - b).abs() <= 3.0e-7 * b.abs().max(1.0);
        for x in samples() {
            assert!(near(sin(x), x.sin()) && near(cos(x), x.cos()), "{x}");
            assert!(near(exp(x), x.exp()) && near(atan(x), x.atan()), "{x}");
            assert!(near(atan2(x, -1.3), x.atan2(-1.3)), "{x}");
            assert!(near(powf(x.abs(), 1.7), x.abs().powf(1.7)), "{x}");
            let axis = Vec3::new(x, 0.4, -0.2);
            let (a, b) = (from_scaled_axis(axis), Quat::from_scaled_axis(axis));
            assert!(a.abs_diff_eq(b, 1e-6), "{x}: {a} {b}");
            let (a, b) = (to_axis_angle(b), b.to_axis_angle());
            assert!(a.0.abs_diff_eq(b.0, 1e-5) && near(a.1, b.1), "{x}");
        }
        assert_eq!(from_scaled_axis(Vec3::ZERO), Quat::IDENTITY);
        assert_eq!(to_axis_angle(Quat::IDENTITY), (Vec3::X, 0.0));
    }
}
