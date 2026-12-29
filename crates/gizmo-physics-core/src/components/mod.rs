//! The ECS components that describe an entity's physical makeup.
//!
//! Shape, surface and filtering ([`collider`], [`physics_material`], [`collision_layer`]),
//! placement ([`transform`]), and the gameplay-side controllers that ride on top of them
//! ([`character`], [`fighter`], [`hitbox`]). Everything here is plain data: the systems that
//! read and advance these components live in the crates that depend on this one, not here.

/// Tunables for kinematic character movement: speeds, slope and step limits, jump-feel
/// timers, and swimming.
pub mod character;
/// Collision geometry: the [`Collider`] component plus the shape variants it can hold.
pub mod collider;
/// Layer/mask bitfield filtering — which bodies are eligible to collide at all. Layer ids
/// address bits of a `u32` mask, so only layers 0–31 are usable.
pub mod collision_layer;
/// The parts of a compound collider, and what finds the few of them a query is near.
pub mod compound;
/// Fighting-game state measured in frames rather than seconds: health, block/crouch, the
/// active move and its frame data, hitstop/hitstun counters.
/// Requires the `ecs` feature: `FighterController` owns a `gizmo_core` input buffer.
#[cfg(feature = "ecs")]
pub mod fighter;
pub mod fluid;
/// Combat volumes ([`Hitbox`]/[`Hurtbox`]) carried in addition to the physics [`Collider`].
pub mod hitbox;
/// Contact surface response (friction, restitution) and the [`CombineMode`] rules that mix
/// the two materials meeting in a contact.
pub mod physics_material;
/// Placement: [`Transform`], [`GlobalTransform`] and the serialized
/// [`TransformData`](transform::TransformData) — the `gizmo-transform` crate's, at the path they had
/// when they were defined here.
pub mod transform {
    pub use gizmo_transform::{GlobalTransform, Transform, TransformData};
}

pub use character::CharacterController;
pub use collider::{
    BoxShape, CapsuleShape, Collider, ColliderShape, ConeShape, ConvexHullShape, CylinderShape,
    HeightfieldShape, PlaneShape, SphereShape, TriMeshShape,
};
pub use collision_layer::CollisionLayer;
pub use compound::{CompoundPart, CompoundShape};
#[cfg(feature = "ecs")]
pub use fighter::FighterController;
pub use fluid::FluidSimulation;
#[cfg(feature = "ecs")]
pub use hitbox::HitEvent;
pub use hitbox::{hit_volumes_overlap, Hitbox, Hurtbox};
pub use physics_material::{CombineMode, PhysicsMaterial};
pub use transform::{GlobalTransform, Transform};
pub mod gpu_physics_link;
pub use gpu_physics_link::GpuPhysicsLink;
