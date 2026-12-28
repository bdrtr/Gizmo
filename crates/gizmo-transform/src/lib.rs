#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Transform components: an entity's authored local placement, and the world matrix
//! composed from it.
//!
//! [`Transform`] holds position/rotation/scale plus a cached `S·R·T` matrix and is the
//! transform the rigid-body integrator advances each step. [`GlobalTransform`] holds the
//! world matrix a hierarchy-propagation pass composes from those locals. [`TransformData`]
//! is only the serialized form of `Transform` — the cached matrix is derived data and is
//! rebuilt on load rather than persisted.
//!
//! A crate of its own so that what only needs to know where a thing is — a tween, a sound, a
//! picture — does not build collision detection for it. `gizmo-physics-core` re-exports all three
//! types at the paths they had when they were defined there.

#[cfg(feature = "reflect")]
use bevy_reflect::Reflect;
use gizmo_math::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

/// Serialized form of [`Transform`]: the three authored fields, without the derived matrix.
///
/// [`Transform`] is declared `#[serde(from = "TransformData")]`, so every deserialization
/// lands here first and then goes through `From<TransformData>`, which rebuilds
/// [`Transform::local_matrix`] from scale/rotation/translation. That is why a scene file
/// never has to store — or be trusted about — the matrix. Serializing a `Transform` skips
/// the matrix as well, so both types have the same field set on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "reflect", derive(Reflect))]
pub struct TransformData {
    /// Copied verbatim into [`Transform::position`] (metres). The conversion neither
    /// validates nor rescales it.
    pub position: Vec3,
    /// Copied verbatim into [`Transform::rotation`]. It is *not* renormalised on the way
    /// in, so a non-unit quaternion in the source data reaches the rebuilt matrix and skews
    /// it.
    pub rotation: Quat,
    /// Copied verbatim into [`Transform::scale`]. A zero component is accepted and leaves
    /// the rebuilt matrix singular.
    pub scale: Vec3,
}

/// An entity's local placement, together with a cached local-to-parent matrix.
///
/// # Cache invariant
///
/// [`local_matrix`](Self::local_matrix) is derived from `position`/`rotation`/`scale` and is
/// refreshed only by the methods on this type ([`set_position`](Self::set_position),
/// [`with_scale`](Self::with_scale), [`translate`](Self::translate), …). Those three fields
/// are public, so writing one directly leaves the matrix stale until
/// [`update_local_matrix`](Self::update_local_matrix) runs — and
/// [`world_matrix`](Self::world_matrix) reads the cache, not the fields.
///
/// # Determinism
///
/// `position` and `rotation` are part of the simulation state the rigid-body world mixes
/// into its state hash bit-for-bit (via `f32::to_bits`) to detect replay/rollback desync;
/// `scale` and the cached matrix are not. As everywhere in this engine, that guarantee is
/// same-platform only — cross-platform bit-exactness is out of scope.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "reflect", derive(Reflect))]
#[serde(from = "TransformData")]
pub struct Transform {
    /// Translation in metres, expressed in the parent's space when the entity is parented
    /// and in world space otherwise.
    pub position: Vec3,
    /// Orientation, expected to be a unit quaternion. The `rotate_*` helpers multiply onto
    /// it without renormalising, so a long chain of incremental rotations drifts off unit
    /// length; renormalise yourself if that matters.
    pub rotation: Quat,
    /// Per-axis multipliers (dimensionless), applied before rotation and translation.
    /// Non-uniform and negative values are stored as given.
    ///
    /// The physics crates do not feed `scale` into collision or solver math — a body's
    /// extents come from its `Collider` shape — so scaling a
    /// transform does not resize the collider that moves with it.
    pub scale: Vec3,
    /// Cached local-to-parent matrix: `Mat4::from_scale_rotation_translation(scale,
    /// rotation, position)` as of the last refresh.
    ///
    /// Excluded from serialization and from `reflect` because it is derived — a load
    /// rebuilds it from the other three fields (see [`TransformData`]) instead of restoring
    /// stored bytes.
    #[serde(skip)]
    #[cfg_attr(feature = "reflect", reflect(ignore))]
    pub local_matrix: Mat4,
}

impl From<TransformData> for Transform {
    fn from(data: TransformData) -> Self {
        let mut t = Self {
            position: data.position,
            rotation: data.rotation,
            scale: data.scale,
            local_matrix: Mat4::IDENTITY,
        };
        t.update_local_matrix();
        t
    }
}

impl Default for Transform {
    fn default() -> Self {
        Self::new(Vec3::ZERO)
    }
}

impl Transform {
    /// Places the transform at `position` (metres) with identity rotation and unit scale.
    ///
    /// The matrix cache is built before returning, so the value handed back is never in the
    /// stale state described on the type.
    pub fn new(position: Vec3) -> Self {
        let mut t = Self {
            position,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            local_matrix: Mat4::IDENTITY,
        };
        t.update_local_matrix();
        t
    }

    /// Moves the transform to `position` (metres) and refreshes the matrix cache. Builder
    /// counterpart of [`set_position`](Self::set_position).
    pub fn with_position(mut self, position: Vec3) -> Self {
        self.position = position;
        self.update_local_matrix();
        self
    }

    /// Sets the per-axis scale and refreshes the matrix cache.
    ///
    /// Every builder call rebuilds the matrix from all three fields rather than
    /// post-multiplying onto it, so chaining these in a different order gives the same
    /// result.
    pub fn with_scale(mut self, scale: Vec3) -> Self {
        self.scale = scale;
        self.update_local_matrix();
        self
    }

    /// Replaces the orientation — it does *not* compose with the current one, unlike
    /// [`rotate_y`](Self::rotate_y) — and refreshes the matrix cache.
    pub fn with_rotation(mut self, rotation: Quat) -> Self {
        self.rotation = rotation;
        self.update_local_matrix();
        self
    }

    /// Teleports the transform to `pos` (metres, same frame as
    /// [`position`](Self::position)) and refreshes the matrix cache. Prefer this over
    /// assigning the field, which leaves the cache stale.
    pub fn set_position(&mut self, pos: Vec3) {
        self.position = pos;
        self.update_local_matrix();
    }

    /// Overwrites the orientation with `rot` and refreshes the matrix cache. `rot` is stored
    /// exactly as given — no normalisation happens here.
    pub fn set_rotation(&mut self, rot: Quat) {
        self.rotation = rot;
        self.update_local_matrix();
    }

    /// Overwrites the per-axis scale and refreshes the matrix cache. A zero component is
    /// accepted and makes the cached matrix singular.
    pub fn set_scale(&mut self, scale: Vec3) {
        self.scale = scale;
        self.update_local_matrix();
    }

    /// Rotates around the X axis (radians).
    #[inline]
    pub fn rotate_x(&mut self, angle: f32) {
        self.rotation *= Quat::from_rotation_x(angle);
        self.update_local_matrix();
    }

    /// Rotates around the Y axis (radians).
    #[inline]
    pub fn rotate_y(&mut self, angle: f32) {
        self.rotation *= Quat::from_rotation_y(angle);
        self.update_local_matrix();
    }

    /// Rotates around the Z axis (radians).
    #[inline]
    pub fn rotate_z(&mut self, angle: f32) {
        self.rotation *= Quat::from_rotation_z(angle);
        self.update_local_matrix();
    }

    /// Adds a delta to the current position.
    #[inline]
    pub fn translate(&mut self, delta: Vec3) {
        self.position += delta;
        self.update_local_matrix();
    }

    /// The direction this transform faces.
    ///
    /// Right-handed, **−Z forward** — the same convention the renderer uses everywhere
    /// (`Mat4::look_at_rh`, `Vec3::NEG_Z`), so this agrees with what a camera built from the same
    /// rotation would see.
    #[inline]
    #[must_use]
    pub fn forward(&self) -> Vec3 {
        self.rotation * Vec3::NEG_Z
    }

    /// The local **right** axis: [`forward`](Self::forward) crossed with local up.
    #[inline]
    #[must_use]
    pub fn right(&self) -> Vec3 {
        self.rotation * Vec3::X
    }

    /// The local **up** axis.
    #[inline]
    #[must_use]
    pub fn up(&self) -> Vec3 {
        self.rotation * Vec3::Y
    }

    /// The rotation that would aim [`forward`](Self::forward) at `target` from this transform's
    /// current position, with `up` deciding the roll.
    ///
    /// Returns the rotation rather than applying it, so it can be blended — aiming a turret over
    /// several frames is `rotation.lerp(t.looking_at(…), w)`, which is what the caller usually
    /// wants and what applying it directly would take away.
    ///
    /// Two degenerate inputs are answered rather than producing a `NaN` pose: a target on top of
    /// the position, and an `up` parallel to the view direction, both return the current rotation
    /// unchanged. `look_at_rh` builds a *view* matrix — the transform that moves the world in
    /// front of an eye — so the object's own rotation is its inverse.
    #[must_use]
    pub fn looking_at(&self, target: Vec3, up: Vec3) -> Quat {
        let offset = target - self.position;
        if offset.length_squared() < 1e-12 || up.length_squared() < 1e-12 {
            return self.rotation;
        }
        // Parallel `up` makes the view basis degenerate; keep the current pose instead of a NaN.
        if offset.normalize().cross(up.normalize()).length_squared() < 1e-12 {
            return self.rotation;
        }
        Quat::from_mat4(&Mat4::look_at_rh(self.position, target, up)).inverse()
    }

    /// Rebuilds the cached matrix from the current fields, composing scale, then rotation,
    /// then translation.
    ///
    /// Idempotent, and the only way to publish direct field writes into
    /// [`local_matrix`](Self::local_matrix) — call it once after mutating the fields in bulk.
    pub fn update_local_matrix(&mut self) {
        self.local_matrix =
            Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.position);
    }

    /// Composes this transform under an optional parent and returns the resulting matrix.
    ///
    /// Exactly **one** level is composed: the parent contributes its own local matrix, so a
    /// grandparent's transform is not folded in. With `None` the local matrix is returned
    /// unchanged. Both inputs are the *cached* matrices, so a stale cache on either
    /// transform propagates straight into the result.
    ///
    /// Deeper hierarchies are the job of the engine's transform-propagation pass, which
    /// writes [`GlobalTransform`] instead of using this method.
    pub fn world_matrix(&self, parent: Option<&Transform>) -> Mat4 {
        match parent {
            Some(p) => p.world_matrix(None) * self.local_matrix,
            None => self.local_matrix,
        }
    }
}

#[cfg(feature = "ecs")]
gizmo_core::impl_component!(Transform);

/// The composed world matrix of an entity, produced by the engine's transform-propagation
/// pass.
///
/// A root entity's world matrix is simply its own [`Transform::local_matrix`]; a child's is
/// `parent_world * child_local`. Because it is a published result rather than a live view, it
/// lags any edit to the local [`Transform`] until that pass runs again.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GlobalTransform {
    /// Local-to-world matrix as of the last propagation, in metres.
    ///
    /// Skipped by serde: a round-tripped `GlobalTransform` comes back as `Mat4::IDENTITY`
    /// (glam's `Default` for `Mat4`) rather than the saved pose, and stays there until
    /// propagation recomputes it from the entity's [`Transform`].
    #[serde(skip)]
    pub matrix: Mat4,
}

impl Default for GlobalTransform {
    fn default() -> Self {
        Self {
            matrix: Mat4::IDENTITY,
        }
    }
}

impl GlobalTransform {
    /// Returns the stored matrix by value.
    ///
    /// Despite the name it computes nothing: if the local [`Transform`] has changed since
    /// the last propagation, this hands back the stale pose.
    pub fn compute_matrix(&self) -> Mat4 {
        self.matrix
    }
}

#[cfg(feature = "ecs")]
gizmo_core::impl_component!(GlobalTransform);

// ─────────────────────────────────────────────────────────────────────────────
// Tests — local matrix caching, serde rebuild of the skipped matrix, hierarchy
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    /// The three axes must be orthonormal and match the renderer's right-handed, −Z-forward
    /// convention for every rotation, not just the identity — this is the property that lets a
    /// camera and an object built from the same quaternion agree about "right".
    #[test]
    fn the_direction_axes_are_orthonormal_and_right_handed() {
        for step in 0..12 {
            let yaw = step as f32 / 12.0 * std::f32::consts::TAU;
            let t = Transform::new(Vec3::ZERO)
                .with_rotation(Quat::from_rotation_y(yaw) * Quat::from_rotation_x(0.3));
            let (f, r, u) = (t.forward(), t.right(), t.up());
            for v in [f, r, u] {
                assert!(
                    (v.length() - 1.0).abs() < 1e-4,
                    "axis not unit at yaw {yaw}"
                );
            }
            assert!(
                f.dot(r).abs() < 1e-4,
                "forward/right not square at yaw {yaw}"
            );
            assert!(f.dot(u).abs() < 1e-4, "forward/up not square at yaw {yaw}");
            assert!(r.dot(u).abs() < 1e-4, "right/up not square at yaw {yaw}");
            // Right-handed: right × up = −forward for a −Z-forward basis.
            assert!(
                r.cross(u).dot(-f) > 0.999,
                "basis is left-handed at yaw {yaw}"
            );
        }
    }

    /// `looking_at` must aim `forward` at the target, and must answer the two degenerate inputs
    /// with the current rotation rather than a `NaN` pose.
    #[test]
    fn looking_at_aims_forward_and_survives_degenerate_input() {
        let mut t = Transform::new(Vec3::new(1.0, 2.0, 3.0));
        for target in [
            Vec3::new(5.0, 2.0, 3.0),
            Vec3::new(1.0, 2.0, -4.0),
            Vec3::new(-3.0, 7.0, 0.0),
        ] {
            t.rotation = t.looking_at(target, Vec3::Y);
            let want = (target - t.position).normalize();
            assert!(
                t.forward().dot(want) > 0.999,
                "forward {:?} does not aim at {target:?}",
                t.forward()
            );
        }

        let before = t.rotation;
        assert_eq!(
            t.looking_at(t.position, Vec3::Y),
            before,
            "target on the eye"
        );
        assert_eq!(
            t.looking_at(t.position + Vec3::Y * 4.0, Vec3::Y),
            before,
            "up parallel to view"
        );
        assert_eq!(
            t.looking_at(Vec3::ZERO, Vec3::ZERO),
            before,
            "degenerate up"
        );
    }

    use super::*;

    const EPS: f32 = 1e-5;

    #[test]
    fn local_matrix_matches_scale_rotation_translation() {
        let t = Transform::new(Vec3::new(1.0, 2.0, 3.0))
            .with_rotation(Quat::from_rotation_y(0.5))
            .with_scale(Vec3::splat(2.0));
        let expected = Mat4::from_scale_rotation_translation(
            Vec3::splat(2.0),
            Quat::from_rotation_y(0.5),
            Vec3::new(1.0, 2.0, 3.0),
        );
        let p = Vec3::new(1.0, -0.5, 0.25);
        assert!((t.local_matrix.transform_point3(p) - expected.transform_point3(p)).length() < EPS);
    }

    #[test]
    fn serde_from_data_rebuilds_skipped_matrix() {
        // `local_matrix` is #[serde(skip)]; deserialization goes through
        // `From<TransformData>`, which must rebuild it from S/R/T (not leave IDENTITY).
        let data = TransformData {
            position: Vec3::new(4.0, 5.0, 6.0),
            rotation: Quat::from_rotation_z(0.3),
            scale: Vec3::splat(1.5),
        };
        let t = Transform::from(data);
        let expected =
            Mat4::from_scale_rotation_translation(data.scale, data.rotation, data.position);
        let p = Vec3::new(1.0, 1.0, 1.0);
        assert!(
            (t.local_matrix.transform_point3(p) - expected.transform_point3(p)).length() < EPS,
            "matrix must be rebuilt on deserialize, not left as identity"
        );
        assert_ne!(t.local_matrix, Mat4::IDENTITY);
    }

    #[test]
    fn setters_keep_matrix_in_sync() {
        let mut t = Transform::new(Vec3::ZERO);
        t.set_scale(Vec3::splat(3.0));
        // Scaling by 3 maps (1,1,1) → (3,3,3).
        assert!((t.local_matrix.transform_point3(Vec3::ONE) - Vec3::splat(3.0)).length() < EPS);
        t.set_position(Vec3::new(10.0, 0.0, 0.0));
        assert!(
            (t.local_matrix.transform_point3(Vec3::ZERO) - Vec3::new(10.0, 0.0, 0.0)).length()
                < EPS
        );
    }

    #[test]
    fn world_matrix_composes_parent() {
        let parent = Transform::new(Vec3::new(10.0, 0.0, 0.0));
        let child = Transform::new(Vec3::new(1.0, 0.0, 0.0));
        // Child origin = parent(10) ∘ child(1) = 11 along X.
        let world = child.world_matrix(Some(&parent));
        assert!((world.transform_point3(Vec3::ZERO) - Vec3::new(11.0, 0.0, 0.0)).length() < EPS);
        // No parent → local only.
        let solo = child.world_matrix(None);
        assert!((solo.transform_point3(Vec3::ZERO) - Vec3::new(1.0, 0.0, 0.0)).length() < EPS);
    }

    #[test]
    fn rotate_y_accumulates_onto_rotation() {
        let mut t = Transform::new(Vec3::ZERO);
        t.rotate_y(std::f32::consts::FRAC_PI_2);
        // +90° about Y sends +X to -Z.
        let img = t.local_matrix.transform_vector3(Vec3::X);
        assert!((img - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-4, "{img:?}");
    }

    #[test]
    fn translate_adds_delta() {
        let mut t = Transform::new(Vec3::new(1.0, 1.0, 1.0));
        t.translate(Vec3::new(2.0, 0.0, -1.0));
        assert!((t.position - Vec3::new(3.0, 1.0, 0.0)).length() < EPS);
        // Matrix reflects the moved origin.
        assert!(
            (t.local_matrix.transform_point3(Vec3::ZERO) - Vec3::new(3.0, 1.0, 0.0)).length() < EPS
        );
    }
}
