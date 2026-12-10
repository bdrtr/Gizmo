//! [`MeshInstances`] — many copies of one mesh, drawn by one entity.

use gizmo_math::{Mat4, Vec4};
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
/// A scene saves a set as its list: each copy's transform and colour, in order.
///
/// ```ignore
/// let rows = (0..100).map(|i| MeshInstance::new(Mat4::from_translation(Vec3::X * i as f32)));
/// world.add_component(entity, MeshInstances::new(rows.collect::<Vec<_>>()));
/// ```
#[derive(Clone, Debug, Default)]
pub struct MeshInstances {
    instances: Arc<[MeshInstance]>,
}

impl MeshInstances {
    /// A set of these copies.
    pub fn new(instances: impl Into<Arc<[MeshInstance]>>) -> Self {
        Self {
            instances: instances.into(),
        }
    }

    /// The copies.
    pub fn instances(&self) -> &[MeshInstance] {
        &self.instances
    }

    /// Replaces the copies.
    pub fn set(&mut self, instances: impl Into<Arc<[MeshInstance]>>) {
        self.instances = instances.into();
    }

    /// How many copies there are.
    pub fn len(&self) -> usize {
        self.instances.len()
    }

    /// Whether there are none: the entity then draws nothing.
    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }
}

/// The list, as a sequence of copies: read straight from the shared slice, not copied first.
impl serde::Serialize for MeshInstances {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.instances[..].serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for MeshInstances {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Vec::<MeshInstance>::deserialize(deserializer).map(Self::new)
    }
}

gizmo_core::impl_component!(MeshInstances);
