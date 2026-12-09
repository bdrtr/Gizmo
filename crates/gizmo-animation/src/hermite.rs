//! Cubic-Hermite spline evaluation — the single keyframe-sampling primitive
//! shared by **both** of this crate's animation subsystems:
//!
//! * the name-based transform-track player ([`crate::clip`] / [`crate::player`]
//!   / [`crate::system`]), which animates entity `Transform`s, and
//! * the GPU-skinning skeletal sampler ([`crate::skeletal::sample`]), which
//!   produces per-bone TRS for the renderer.
//!
//! Those two systems are intentionally separate (see [`crate::skeletal`]), but
//! they must interpolate keyframes *identically*. Keeping one implementation
//! here is what stops them from silently diverging — the skeletal path used to
//! carry its own copy and fell behind on scale/cubic support.
//!
//! Follows the glTF Appendix C convention: `m0` / `m1` are the in/out tangents
//! **already scaled by the segment duration** (`tangent_per_second * dt`). Each
//! caller applies that scaling before calling in, because the two subsystems
//! store their segment duration differently.

use std::ops::{Add, Mul};

use gizmo_math::{Quat, Vec3, Vec4};

/// The cubic-Hermite basis for any value that adds and scales — `f32`, `Vec2`, `Vec3`, `Vec4`.
/// `m0` / `m1` are the already-scaled in/out tangents.
///
/// Used only by the value channels (`Keyframes::Scalar` … `Keyframes::Vector4`). The transform
/// channels keep [`hermite_vec3`] / [`hermite_quat`], which go through a `Vec4`: the same
/// arithmetic in a different association, and a translation or scale track's samples must stay
/// bit-identical to what they were (the determinism contract).
pub(crate) fn hermite<T>(p0: T, m0: T, p1: T, m1: T, t: f32) -> T
where
    T: Copy + Add<Output = T> + Mul<f32, Output = T>,
{
    let t2 = t * t;
    let t3 = t2 * t;
    let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    let h10 = t3 - 2.0 * t2 + t;
    let h01 = -2.0 * t3 + 3.0 * t2;
    let h11 = t3 - t2;
    p0 * h00 + m0 * h10 + p1 * h01 + m1 * h11
}

/// Scalar cubic-Hermite basis applied to a [`Vec4`] (also reused for [`Vec3`]
/// via a zero `w`). `m0` / `m1` are the already-scaled in/out tangents.
pub(crate) fn hermite_vec4(p0: Vec4, m0: Vec4, p1: Vec4, m1: Vec4, t: f32) -> Vec4 {
    let t2 = t * t;
    let t3 = t2 * t;
    let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    let h10 = t3 - 2.0 * t2 + t;
    let h01 = -2.0 * t3 + 3.0 * t2;
    let h11 = t3 - t2;
    p0 * h00 + m0 * h10 + p1 * h01 + m1 * h11
}

/// Cubic-Hermite interpolation for a [`Vec3`]. `m0` / `m1` are already-scaled
/// in/out tangents.
pub(crate) fn hermite_vec3(p0: Vec3, m0: Vec3, p1: Vec3, m1: Vec3, t: f32) -> Vec3 {
    let out = hermite_vec4(
        Vec4::new(p0.x, p0.y, p0.z, 0.0),
        Vec4::new(m0.x, m0.y, m0.z, 0.0),
        Vec4::new(p1.x, p1.y, p1.z, 0.0),
        Vec4::new(m1.x, m1.y, m1.z, 0.0),
        t,
    );
    Vec3::new(out.x, out.y, out.z)
}

/// Component-wise cubic-Hermite interpolation for a quaternion, following the
/// glTF convention (interpolate the four components independently, then
/// re-normalize). `m0` / `m1` are already-scaled in/out tangents.
pub(crate) fn hermite_quat(p0: Quat, m0: Quat, p1: Quat, m1: Quat, t: f32) -> Quat {
    let v0 = Vec4::new(p0.x, p0.y, p0.z, p0.w);
    let t0 = Vec4::new(m0.x, m0.y, m0.z, m0.w);
    let v1 = Vec4::new(p1.x, p1.y, p1.z, p1.w);
    let t1 = Vec4::new(m1.x, m1.y, m1.z, m1.w);
    let out = hermite_vec4(v0, t0, v1, t1, t);
    Quat::from_xyzw(out.x, out.y, out.z, out.w).normalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOL: f32 = 1e-5;

    /// The generic basis agrees with the `Vec4` one it mirrors, lane for lane, and works on a bare
    /// `f32`.
    #[test]
    fn generic_hermite_matches_vec4_and_scalar() {
        let (p0, m0, p1, m1) = (
            Vec4::new(1.0, -2.0, 3.0, 0.5),
            Vec4::splat(0.7),
            Vec4::new(-4.0, 5.0, 6.0, -0.5),
            Vec4::splat(-1.3),
        );
        for t in [0.0_f32, 0.2, 0.5, 0.9, 1.0] {
            assert_eq!(hermite(p0, m0, p1, m1, t), hermite_vec4(p0, m0, p1, m1, t));
            assert_eq!(
                hermite(p0.x, m0.x, p1.x, m1.x, t),
                hermite_vec4(p0, m0, p1, m1, t).x
            );
        }
    }

    #[test]
    fn hermite_vec3_flat_tangents_is_smooth_ease() {
        // Zero tangents → smoothstep from p0 to p1. From 0→10 at t=0.25 the
        // Hermite basis gives h01(0.25)*10 = 1.5625 (the value both subsystems'
        // cubic tests pin against).
        let v = hermite_vec3(Vec3::ZERO, Vec3::ZERO, Vec3::splat(10.0), Vec3::ZERO, 0.25);
        assert!((v.x - 1.5625).abs() < TOL, "got {}", v.x);
        assert!((v.y - 1.5625).abs() < TOL && (v.z - 1.5625).abs() < TOL);
    }

    #[test]
    fn hermite_vec3_endpoints_are_exact() {
        let (p0, p1) = (Vec3::new(1.0, 2.0, 3.0), Vec3::new(4.0, 5.0, 6.0));
        let m = Vec3::new(7.0, 8.0, 9.0); // tangents must not perturb the endpoints
        assert!((hermite_vec3(p0, m, p1, m, 0.0) - p0).length() < TOL);
        assert!((hermite_vec3(p0, m, p1, m, 1.0) - p1).length() < TOL);
    }

    #[test]
    fn hermite_vec3_matches_hand_computed_tangent() {
        // p0=1, m0=4 (already scaled), p1=2, m1=0, t=0.5:
        // h00=0.5, h10=0.125, h01=0.5, h11=-0.125 → 0.5*1 + 0.125*4 + 0.5*2 = 2.0
        let v = hermite_vec3(
            Vec3::splat(1.0),
            Vec3::splat(4.0),
            Vec3::splat(2.0),
            Vec3::ZERO,
            0.5,
        );
        assert!((v.x - 2.0).abs() < TOL, "got {}", v.x);
    }

    #[test]
    fn hermite_quat_result_is_normalized() {
        let a = Quat::from_rotation_y(0.3);
        let b = Quat::from_rotation_y(1.2);
        let q = hermite_quat(
            a,
            Quat::from_xyzw(0.1, 0.0, 0.0, 0.0),
            b,
            Quat::default(),
            0.5,
        );
        assert!(
            (q.length() - 1.0).abs() < 1e-4,
            "hermite quat must be unit, got {}",
            q.length()
        );
    }

    #[test]
    fn hermite_vec4_endpoints_ignore_tangents() {
        // At t=0 / t=1 the basis (h10,h11 → 0) must return p0 / p1 exactly, whatever
        // the tangents. This is the property that keeps keyframe values authoritative.
        let p0 = Vec4::new(1.0, -2.0, 3.0, 0.5);
        let p1 = Vec4::new(-4.0, 5.0, 6.0, -0.5);
        let (m0, m1) = (Vec4::splat(9.0), Vec4::splat(-3.0));
        assert!((hermite_vec4(p0, m0, p1, m1, 0.0) - p0).length() < TOL);
        assert!((hermite_vec4(p0, m0, p1, m1, 1.0) - p1).length() < TOL);
    }

    #[test]
    fn hermite_vec3_is_time_reversal_symmetric() {
        // A Hermite segment sampled at t equals the *reversed* segment
        // (p1→p0 with negated tangents) sampled at 1-t. This invariant is what
        // guarantees forward/reverse playback trace the same curve.
        let p0 = Vec3::new(0.0, 1.0, 2.0);
        let p1 = Vec3::new(3.0, -1.0, 0.5);
        let m0 = Vec3::new(2.0, 0.0, -1.0);
        let m1 = Vec3::new(-0.5, 1.5, 0.0);
        for &t in &[0.0_f32, 0.25, 0.5, 0.73, 1.0] {
            let fwd = hermite_vec3(p0, m0, p1, m1, t);
            let rev = hermite_vec3(p1, -m1, p0, -m0, 1.0 - t);
            assert!(
                (fwd - rev).length() < TOL,
                "asymmetry at t={t}: {fwd:?} vs {rev:?}"
            );
        }
    }

    #[test]
    fn hermite_vec3_zero_tangent_smoothstep_is_monotonic() {
        // Zero-tangent Hermite is the classic smoothstep: monotonically increasing
        // from p0 to p1 over [0,1], staying inside [p0, p1] (no overshoot).
        let mut prev = f32::NEG_INFINITY;
        for i in 0..=20 {
            let t = i as f32 / 20.0;
            let v = hermite_vec3(Vec3::ZERO, Vec3::ZERO, Vec3::splat(10.0), Vec3::ZERO, t).x;
            assert!(
                v >= prev - TOL,
                "smoothstep must not decrease: {prev} -> {v} at t={t}"
            );
            assert!(
                (-TOL..=10.0 + TOL).contains(&v),
                "smoothstep must stay in [0,10], got {v}"
            );
            prev = v;
        }
        assert!(
            (prev - 10.0).abs() < TOL,
            "smoothstep must reach the endpoint"
        );
    }
}
