//! [`MeshInstances`] — many copies of one mesh, drawn by one entity.

use gizmo_math::{Mat4, Quat, Vec3, Vec4};
use half::f16;
use std::borrow::Cow;
use std::sync::Arc;

/// One copy in a [`MeshInstances`]: where it is, in its entity's space, and the colour its
/// material's albedo is multiplied by.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MeshInstance {
    /// Instance → entity. The copy is drawn at the entity's `GlobalTransform` times this.
    pub transform: Mat4,
    /// Multiplies the material's albedo, alpha included. White leaves the material as it is.
    pub color: Vec4,
}

impl MeshInstance {
    /// A copy at `transform`, in the material's own colour.
    pub fn new(transform: Mat4) -> Self {
        Self {
            transform,
            color: Vec4::ONE,
        }
    }

    /// The same copy with its albedo multiplied by `color`.
    #[must_use]
    pub fn with_color(mut self, color: Vec4) -> Self {
        self.color = color;
        self
    }
}

/// A [`MeshInstance`] in 32 bytes instead of 80, and 32 instead of 176 on the graphics card, for sets of
/// millions of copies ([`MeshInstances::compact`]): a copy that is scaled, turned and moved, opaque as
/// its material is.
///
/// Its place is kept as it is given. Its scale and its colour are 16-bit floats: to a two-thousandth of
/// what they are, and from 0.00006 to 65504. Its rotation is right to a ten-thousandth of a degree or
/// two.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CompactInstance {
    translation: [f32; 3],
    /// A unit quaternion's parts, as fractions of `i16::MAX`.
    rotation: [i16; 4],
    /// 16-bit floats' bits, as the colour's.
    scale: [u16; 3],
    color: [u16; 3],
}

impl CompactInstance {
    /// A copy `scale`d, turned by `rotation`, a unit quaternion, and moved by `translation`, in the
    /// material's own colour.
    pub fn new(scale: Vec3, rotation: Quat, translation: Vec3) -> Self {
        let part = |part: f32| (part.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
        Self {
            translation: translation.to_array(),
            rotation: rotation.to_array().map(part),
            scale: scale.to_array().map(|s| f16::from_f32(s).to_bits()),
            color: [f16::ONE.to_bits(); 3],
        }
    }

    /// The same copy with its material's albedo multiplied by `color`.
    #[must_use]
    pub fn with_color(mut self, color: Vec3) -> Self {
        self.color = color.to_array().map(|c| f16::from_f32(c).to_bits());
        self
    }

    /// The same copy moved to `translation`.
    #[must_use]
    pub fn at(mut self, translation: Vec3) -> Self {
        self.translation = translation.to_array();
        self
    }

    /// How it is scaled along each axis, as it is kept.
    pub fn scale(&self) -> Vec3 {
        Vec3::from_array(self.scale.map(|s| f16::from_bits(s).to_f32()))
    }

    /// How it is turned, as it is kept.
    pub fn rotation(&self) -> Quat {
        Quat::from_array(self.rotation.map(|r| f32::from(r) / f32::from(i16::MAX))).normalize()
    }

    /// Where it is, in its entity's space.
    pub fn translation(&self) -> Vec3 {
        Vec3::from_array(self.translation)
    }

    /// What it multiplies its material's albedo by, as it is kept.
    pub fn color(&self) -> Vec3 {
        Vec3::from_array(self.color.map(|c| f16::from_bits(c).to_f32()))
    }

    /// Instance → entity, as [`MeshInstance::transform`].
    pub fn transform(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale(), self.rotation(), self.translation())
    }
}

impl From<CompactInstance> for MeshInstance {
    fn from(copy: CompactInstance) -> Self {
        MeshInstance::new(copy.transform()).with_color(copy.color().extend(1.0))
    }
}

/// A round shape a set's copies can be drawn as ([`MeshInstances::with_impostor`]), in each copy's own
/// space: what the set's mesh is made of triangles to stand for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Impostor {
    /// The sphere of radius 1 about the copy's centre:
    /// [`MeshData::sphere`](crate::components::MeshData::sphere)`(1.0, ..)`.
    Sphere,
    /// The capped cylinder of radius 1 about the copy's y axis, from y = −1 to 1:
    /// [`MeshData::cylinder`](crate::components::MeshData::cylinder)`(1.0, 2.0, ..)`.
    Cylinder,
}

/// Draws the entity's `Mesh` once per [`MeshInstance`], with its `Material` and `MeshRenderer`, as
/// one draw — for the thousands of things that are the same shape: atoms, trees, rocks, crowds of
/// props.
///
/// An entity per copy costs every frame what an entity costs — the draw collection walks it, culls
/// it and writes its instance, and the render world copies it — and at a hundred thousand copies that
/// walk is the frame. A set is walked as one thing: its instances are written to a buffer of their
/// own when the set is made, and again only when the set, the entity's transform, its mesh, its
/// material or its `MeshRenderer` change. A frame that changes none of them does nothing per copy.
///
/// What a set gives up for that, against an entity per copy:
/// - It is culled as a whole, by the box around all of its copies: in view, every copy is drawn.
/// - A blended material's copies are drawn in the set's order, not sorted back to front.
/// - Its copies have no motion of their own for TAA and motion blur: the velocity they write is the
///   camera's. A set that moves every frame is better as entities.
/// - It is drawn with the mesh's full detail (no second LOD level), and not as a backdrop, a sky or a
///   mirror.
///
/// The list is shared ([`Arc`]): cloning the component, as the render world does when it changes, does
/// not copy it. To change a set, replace the component, or [`set`](Self::set) its list.
///
/// A scene saves a set as its list: each copy's transform and colour, in order, and its
/// [impostor](Self::with_impostor) if it has one. A compact one's too, which is a set of
/// [`MeshInstance`]s when it is loaded.
///
/// Millions of copies are better [`compact`](Self::compact): less than a fifth of the memory on the
/// graphics card, written there as they are. Spheres and cylinders — a molecule's atoms and bonds — are
/// better drawn as what they stand for ([`with_impostor`](Self::with_impostor)): round to the pixel, at
/// four vertices a copy.
///
/// ```ignore
/// let rows = (0..100).map(|i| MeshInstance::new(Mat4::from_translation(Vec3::X * i as f32)));
/// world.add_component(entity, MeshInstances::new(rows.collect::<Vec<_>>()));
/// ```
#[derive(Clone, Debug, Default)]
pub struct MeshInstances {
    copies: Copies,
    impostor: Option<Impostor>,
    occlusion_culling: bool,
}

#[derive(Clone, Debug)]
enum Copies {
    Full(Arc<[MeshInstance]>),
    Compact(Arc<[CompactInstance]>),
}

impl Default for Copies {
    fn default() -> Self {
        Copies::Full(Arc::default())
    }
}

impl MeshInstances {
    /// A set of these copies.
    pub fn new(instances: impl Into<Arc<[MeshInstance]>>) -> Self {
        Self {
            copies: Copies::Full(instances.into()),
            impostor: None,
            occlusion_culling: false,
        }
    }

    /// A set of these copies, kept and drawn in 32 bytes each ([`CompactInstance`]).
    ///
    /// The engine's own shaders for lit, unlit and baked-lit materials read them as they are, and a
    /// game's surface through them; for a game's own material, a water or a grid the copies are written
    /// out as [`MeshInstance`]s are, and take as much.
    pub fn compact(instances: impl Into<Arc<[CompactInstance]>>) -> Self {
        Self {
            copies: Copies::Compact(instances.into()),
            impostor: None,
            occlusion_culling: false,
        }
    }

    /// The copies: the list itself, or one made of a [`compact`](Self::compact) set's.
    pub fn instances(&self) -> Cow<'_, [MeshInstance]> {
        match &self.copies {
            Copies::Full(copies) => Cow::Borrowed(copies),
            Copies::Compact(copies) => copies.iter().map(|&copy| copy.into()).collect(),
        }
    }

    /// The copies of a [`compact`](Self::compact) set.
    pub fn compact_instances(&self) -> Option<&[CompactInstance]> {
        match &self.copies {
            Copies::Full(_) => None,
            Copies::Compact(copies) => Some(copies),
        }
    }

    /// Replaces the copies, drawn as they were.
    pub fn set(&mut self, instances: impl Into<Arc<[MeshInstance]>>) {
        self.copies = Copies::Full(instances.into());
    }

    /// How many copies there are.
    pub fn len(&self) -> usize {
        match &self.copies {
            Copies::Full(copies) => copies.len(),
            Copies::Compact(copies) => copies.len(),
        }
    }

    /// Whether there are none: the entity then draws nothing.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The same set, its copies drawn as `impostor` where they are drawn into the G-buffer: a quad a
    /// copy, each of its pixels the shape where that pixel's ray meets it, writing its own depth. Round
    /// to the pixel however near a copy is, and four vertices a copy however fine it looks.
    ///
    /// The entity's mesh is still what is drawn wherever an impostor is not: into the shadow maps, on the
    /// forward-only path, as a wireframe, and where the material is not lit, opaque and the engine's
    /// (`Pbr`, not seen through, baked-lit or a game's surface) or the `MeshRenderer` cuts it
    /// (`clip_above`). So the mesh should be the shape — `MeshData::sphere(1.0, ..)` or
    /// `MeshData::cylinder(1.0, 2.0, ..)` — and can be as coarse as its shadow allows.
    ///
    /// The copies are drawn once, as [`Material::drawn_once`](crate::components::Material::drawn_once)
    /// has it: a depth prepass would work every pixel out twice. Of the material, all that the G-buffer
    /// holds is read — its maps at the mesh's coordinates, a normal map with the copy's x axis for its
    /// tangent — but not the rain on it (`Renderer::wetness`) or a lightmap. A copy the eye is inside of,
    /// or within a cylinder's radius of one of its ends, is not drawn.
    #[must_use]
    pub fn with_impostor(mut self, impostor: Impostor) -> Self {
        self.impostor = Some(impostor);
        self
    }

    /// What its copies are drawn as where they can be, if not as its mesh
    /// ([`with_impostor`](Self::with_impostor)).
    pub fn impostor(&self) -> Option<Impostor> {
        self.impostor
    }

    /// The same set, its impostors tested on the GPU each frame against the depth drawn, and only those
    /// that show drawn ([`crate::impostor_cull`]): for a set most of whose copies are hidden behind
    /// others, as a molecule's atoms are drawn space-filling, where it draws a fraction of them in half
    /// the time or less. Where most show — balls and sticks, with the space between them — the test
    /// costs more than it spares: it reads every copy twice a frame, and writes those drawn again.
    ///
    /// What is drawn is the same either way. It is for a [`compact`](Self::compact) set of two copies
    /// or more [drawn as an impostor](Self::with_impostor), on the full path, on a device that can
    /// start an indirect draw past instance 0 (`INDIRECT_FIRST_INSTANCE`); elsewhere, and where
    /// `Renderer::cull_impostors` is off, every copy is drawn. Not to be confused with an
    /// [`Occluder`](crate::components::Occluder), which hides whole objects behind a game's walls on
    /// the CPU.
    #[must_use]
    pub fn with_occlusion_culling(mut self) -> Self {
        self.occlusion_culling = true;
        self
    }

    /// Whether its impostors are culled where they are hidden ([`with_occlusion_culling`](Self::with_occlusion_culling)).
    pub fn occlusion_culling(&self) -> bool {
        self.occlusion_culling
    }
}

/// How a scene writes a set: its list, as every scene did before a set could be drawn as an impostor, or
/// its list and its impostor.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum Saved<'a> {
    List(Cow<'a, [MeshInstance]>),
    Drawn {
        copies: Cow<'a, [MeshInstance]>,
        impostor: Impostor,
        /// Only where it is set, so that a scene without it reads and writes as it did.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        occlusion_culling: bool,
    },
}

/// The list read straight from the shared slice, not copied first, unless the set is compact.
impl serde::Serialize for MeshInstances {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let copies = self.instances();
        match self.impostor {
            None => Saved::List(copies),
            Some(impostor) => Saved::Drawn {
                copies,
                impostor,
                occlusion_culling: self.occlusion_culling,
            },
        }
        .serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for MeshInstances {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (copies, impostor, occlusion_culling) = match Saved::deserialize(deserializer)? {
            Saved::List(copies) => (copies, None, false),
            Saved::Drawn {
                copies,
                impostor,
                occlusion_culling,
            } => (copies, Some(impostor), occlusion_culling),
        };
        Ok(Self {
            copies: Copies::Full(copies.into_owned().into()),
            impostor,
            occlusion_culling,
        })
    }
}

gizmo_core::impl_component!(MeshInstances);

#[cfg(test)]
mod tests {
    use super::*;

    /// A compact copy is the full one to within what it says it keeps, and 32 bytes.
    #[test]
    fn a_compact_copy_is_where_the_full_one_is() {
        assert_eq!(std::mem::size_of::<CompactInstance>(), 32);
        for k in 0..200 {
            let k = k as f32;
            let scale = Vec3::new(0.1 + k * 0.03, 1.7, 40.0 - k * 0.19);
            let axis = Vec3::new(k.sin(), (k * 1.7).cos(), 0.3).normalize();
            let rotation = Quat::from_axis_angle(axis, k * 0.37);
            let place = Vec3::new(k * 11.3, -731.25, 0.001 * k);
            let color = Vec3::new(0.8, k / 200.0, 3.5);
            let copy = CompactInstance::new(scale, rotation, place).with_color(color);
            assert_eq!(copy.translation(), place);
            let of = |v: Vec3| v.length() / 2000.0;
            assert!((copy.scale() - scale).length() < of(scale), "{scale}");
            assert!((copy.color() - color).length() < of(color), "{color}");
            // A corner of it, as far off as its size and its turn are.
            let full = Mat4::from_scale_rotation_translation(scale, rotation, place);
            let kept = MeshInstance::from(copy).transform;
            let off = full.transform_point3(Vec3::ONE) - kept.transform_point3(Vec3::ONE);
            assert!(off.length() < of(scale) + 1e-3, "{k}: {off}");
            assert_eq!(copy.at(Vec3::X).translation(), Vec3::X);
        }
    }

    /// Either kind of set says what its copies are, and how many.
    #[test]
    fn a_compact_set_gives_its_copies_as_full_ones() {
        let one = CompactInstance::new(Vec3::splat(2.0), Quat::IDENTITY, Vec3::Y);
        let set = MeshInstances::compact(vec![one, one.at(Vec3::X)]);
        assert_eq!((set.len(), set.is_empty()), (2, false));
        assert_eq!(set.compact_instances().map(<[_]>::len), Some(2));
        let full = MeshInstances::new(set.instances().into_owned());
        assert_eq!(full.instances(), set.instances());
        assert!(full.compact_instances().is_none());
        assert_eq!(set.instances()[1].transform.w_axis.truncate(), Vec3::X);
        assert!(MeshInstances::default().is_empty());
    }
}
