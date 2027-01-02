//! How near every material is seen, for the textures held by the levels that are
//! ([`Renderer::set_texture_levels`](crate::renderer::Renderer::set_texture_levels)).

use crate::core::entity::Entity;
use crate::math::{Aabb, Frustum, Mat4, Vec3};
use crate::renderer::components::{Material, MaterialType, Mesh, MeshInstances, MeshRenderer};
use crate::renderer::texture_levels::{TextureLevels, ROUND};
use gizmo_core::World;
use std::sync::Arc;

/// Something out of the view counts as this much further off: one level coarser, for the camera to turn to.
const TURNED_AWAY: f32 = 2.0;

/// Says how near this view, `height` pixels tall, sees the materials: of a [`ROUND`]th of the world, another at each
/// frame.
pub(super) fn note(
    world: &World,
    levels: &TextureLevels,
    view_proj: Mat4,
    cam_pos: Vec3,
    height: f32,
) {
    let eye = Eye::new(view_proj, cam_pos, height);
    let turn = levels.turn();
    let mine = |e: Entity| e.id() % ROUND == turn;
    let at = |material: &Material| Arc::as_ptr(&material.bind_group) as usize;
    let walked = world.query::<(
        Entity,
        &Mesh,
        &gizmo_physics_core::components::GlobalTransform,
        &Material,
        &MeshRenderer,
        Option<&MeshInstances>,
    )>();
    levels.note(walked.iter().filter(|w| mine(w.0)).map(
        |(_, mesh, transform, material, _, set)| {
            // A set's copies are not looked at one by one: all of its textures.
            let covers = match set {
                Some(_) => 0.0,
                None => eye.covers(mesh, transform.matrix, material),
            };
            (at(material), covers)
        },
    ));
    // (A mesh and a material by handle: all of its textures too.)
    let Ok(materials) = world.try_get_resource::<gizmo_core::asset::Assets<Material>>() else {
        return;
    };
    let named = world.query::<(Entity, &gizmo_core::asset::Handle<Material>)>();
    levels.note(
        (named.iter())
            .filter(|(e, _)| mine(*e))
            .filter_map(|(_, handle)| Some((at(materials.get(handle)?), 0.0))),
    );
}

/// A view, as far as how large a thing is in it goes.
struct Eye {
    at: Vec3,
    frustum: Frustum,
    /// The clip-space `w` by the world's: the depth, or 1 everywhere for an orthographic view.
    depth: gizmo_math::Vec4,
    /// The cosine between the view's axis and its corner.
    corner: f32,
    /// How many metres a pixel covers a metre off.
    pixel: f32,
}

impl Eye {
    fn new(view_proj: Mat4, at: Vec3, height: f32) -> Self {
        let scale = |row: usize| view_proj.row(row).truncate().length().max(1.0e-6);
        let (x, y) = (1.0 / scale(0), 1.0 / scale(1));
        Self {
            at,
            frustum: Frustum::from_matrix(&view_proj),
            depth: view_proj.row(3),
            corner: 1.0 / (1.0 + x * x + y * y).sqrt(),
            pixel: 2.0 * y / height.max(1.0),
        }
    }

    /// How much of `material`'s textures, whose side is 1, a pixel covers where it covers the least of them: at the
    /// nearest of `mesh`, drawn by `model`.
    fn covers(&self, mesh: &Mesh, model: Mat4, material: &Material) -> f32 {
        // (Water, a game's own surface: what they read their textures by is theirs to say.)
        let by_uv = matches!(
            material.material_type,
            MaterialType::Pbr | MaterialType::Unlit | MaterialType::BakedLit
        );
        if !by_uv || mesh.uv_per_metre <= 0.0 {
            return 0.0;
        }
        let bounds = mesh.bounds.transform(&model);
        let scale = [model.x_axis, model.y_axis, model.z_axis]
            .map(|axis| axis.truncate().length())
            .into_iter()
            .fold(0.0, f32::max);
        let tiled = material.maps.uv_scale.map(f32::abs);
        let laid = mesh.uv_per_metre * tiled[0].min(tiled[1]) / scale.max(1.0e-6);
        laid * self.nearest(bounds) * self.pixel
    }

    /// No further than the nearest of `bounds` is, along the view's axis.
    fn nearest(&self, bounds: Aabb) -> f32 {
        let (low, high) = (Vec3::from(bounds.min), Vec3::from(bounds.max));
        let axis = self.depth.truncate();
        if axis == Vec3::ZERO {
            return 1.0;
        }
        let (centre, half) = ((low + high) * 0.5, (high - low) * 0.5);
        let deep = axis.dot(centre) + self.depth.w - axis.abs().dot(half);
        let off = self.at.distance(self.at.clamp(low, high)) * self.corner;
        match self.frustum.intersects_aabb(bounds) {
            true => deep.max(off),
            false => off * TURNED_AWAY,
        }
    }
}
