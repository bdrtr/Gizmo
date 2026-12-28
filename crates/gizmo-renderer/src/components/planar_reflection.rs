//! [`PlanarReflection`] — a flat surface that reflects the scene.

use gizmo_math::{Mat4, Vec3, Vec4};

/// Makes this entity's flat mesh a true reflection of the scene: a mirror, a polished floor, a pool.
///
/// Unlike screen-space reflections it shows what the camera cannot see, because the scene is drawn
/// again from the camera reflected in the plane ([`crate::planar`]). **That is what it costs: one more
/// full draw of the scene per mirror in view**, shadows included, so a game wants one or two. A mirror
/// out of view, or seen from behind, costs nothing that frame.
///
/// Give the entity an [`unlit`](crate::components::Material::with_unlit) material: its colour is what
/// shows where the surface does not reflect, and it keeps the mirror out of the deferred and shadow
/// passes. Or a [`water`](crate::components::Material::with_water) one with [`water`](Self::water): the
/// waves then break the reflection up, and Fresnel decides how much of it shows. (The water's own
/// texture is not read while it reflects; its colour is.) Seen from underwater it has no capture and
/// draws as plain water. Mirrors do not appear in each other, in their own reflection or in a reflection probe, and
/// there is no blur: every mirror is perfectly sharp. Every view captures its own — a split-screen
/// view and a camera drawing into a texture reflect for their own camera, one more scene draw each —
/// and in the editor the surface draws as its plain colour.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PlanarReflection {
    /// The surface's outward normal in the mesh's local space (default +Y, a floor or a pool).
    pub local_normal: Vec3,
    /// The surface's distance from the local origin along that normal (0 for a plane mesh; half its
    /// thickness for a thin box).
    pub local_offset: f32,
    /// How much it reflects head-on, `0..=1`. 1 is a mirror; 0.02 is water or glass, which still
    /// reflects everything at a grazing angle.
    pub reflectance: f32,
    /// A plain capture: the scene drawn again without the passes that work over the finished
    /// picture — ambient occlusion and the volumetric light, a full-screen pass each. What they add
    /// a reflection broken up by waves does not show, and on an open sea they were a fifth of the
    /// frame, spent on the mirror. `false` (the default) is the whole draw, as a looking-glass
    /// wants; [`plain`](Self::plain) asks for this.
    #[serde(default)]
    pub plain: bool,
    /// A capture without shadows: the mirror's view plans no shadow pass of its own — the sun's
    /// four maps and the lights', drawn a second time for the mirror as they are for the frame —
    /// and what it reflects is lit as if nothing stood in the light's way. Under waves that is not
    /// seen; on still water a shadow cast across a beach is missing from the beach's reflection.
    /// `false` (the default) draws them; [`without_shadows`](Self::without_shadows) asks for this.
    #[serde(default)]
    pub shadowless: bool,
    /// How much of the scene's detail the capture keeps, `0.01..=1`: it asks a
    /// [`DrawDistance`](crate::components::DrawDistance) as if everything stood `1 / detail` times as
    /// far off, so the plain stand-ins come in, and what is only drawn near goes, that much sooner in
    /// the reflection than in the frame. At 0.4 a wood whose leaves are drawn within 300 m has them
    /// within 120 m of its reflection. The lights stay the frame's. 1 (the default) reflects what the
    /// frame draws; [`with_detail`](Self::with_detail) sets it.
    #[serde(default = "whole")]
    pub detail: f32,
    /// How large the capture is drawn, `0.1..=1` of the frame's width and of its height: at 0.5 a
    /// quarter of its pixels, in screen targets of that size of its own. Stretched over the surface it
    /// is softer: nothing a sea's waves would show, and seen at once in a looking-glass. 1 (the
    /// default) is the frame's size; [`with_resolution`](Self::with_resolution) sets it.
    #[serde(default = "whole")]
    pub resolution: f32,
}

/// What a mirror saved before it had a `detail` or a `resolution` keeps: all of it.
fn whole() -> f32 {
    1.0
}

impl Default for PlanarReflection {
    fn default() -> Self {
        Self {
            local_normal: Vec3::Y,
            local_offset: 0.0,
            reflectance: 1.0,
            plain: false,
            shadowless: false,
            detail: whole(),
            resolution: whole(),
        }
    }
}

impl PlanarReflection {
    /// A perfect mirror facing local +Y through the local origin.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// For a [`Material::with_water`](crate::components::Material::with_water) surface: facing local
    /// +Y, reflecting 2 % head-on and everything at a grazing angle, as water does.
    #[must_use]
    pub fn water() -> Self {
        Self {
            reflectance: 0.02,
            ..Self::default()
        }
    }

    /// Faces `normal` in local space, `offset` along it from the local origin.
    #[must_use]
    pub fn facing(mut self, normal: Vec3, offset: f32) -> Self {
        self.local_normal = normal;
        self.local_offset = offset;
        self
    }

    /// The same mirror with a [plain](Self::plain) capture: no ambient occlusion and no volumetric
    /// light in what it reflects.
    #[must_use]
    pub fn plain(mut self) -> Self {
        self.plain = true;
        self
    }

    /// The same mirror with a [shadowless](Self::shadowless) capture: no shadow pass is drawn for
    /// its view.
    #[must_use]
    pub fn without_shadows(mut self) -> Self {
        self.shadowless = true;
        self
    }

    /// The same mirror with a capture that keeps [`detail`](Self::detail) of the scene's detail,
    /// clamped to `0.01..=1`.
    #[must_use]
    pub fn with_detail(mut self, detail: f32) -> Self {
        self.detail = detail.clamp(0.01, 1.0);
        self
    }

    /// The same mirror with a capture drawn at [`resolution`](Self::resolution) of the frame's width
    /// and height, clamped to `0.1..=1`.
    #[must_use]
    pub fn with_resolution(mut self, resolution: f32) -> Self {
        self.resolution = resolution.clamp(0.1, 1.0);
        self
    }

    /// Replaces the head-on reflectance, clamped to `0..=1`.
    #[must_use]
    pub fn with_reflectance(mut self, reflectance: f32) -> Self {
        self.reflectance = reflectance.clamp(0.0, 1.0);
        self
    }

    /// The world-space plane as `(normal, d)`, with `normal · p + d > 0` on the reflecting side.
    /// `None` for a degenerate transform or normal.
    #[must_use]
    pub fn world_plane(&self, model: &Mat4) -> Option<Vec4> {
        let local = self.local_normal.try_normalize()?;
        let normal = model
            .inverse()
            .transpose()
            .transform_vector3(local)
            .try_normalize()?;
        let point = model.transform_point3(local * self.local_offset);
        let plane = normal.extend(-normal.dot(point));
        plane.is_finite().then_some(plane)
    }
}

gizmo_core::impl_component!(PlanarReflection);
