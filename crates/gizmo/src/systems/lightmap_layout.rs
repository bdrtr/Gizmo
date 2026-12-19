//! A lightmap receiver's layout scale — see [`sync_lightmap_layout_scales`]. Game-side work done
//! with the frame's clocks; not in `systems/render`, whose source is read as what the draw reads.

use gizmo_core::{Entity, World};

/// Writes each [`LightmapReceiver`](crate::renderer::components::LightmapReceiver)'s
/// `layout_scale` from its entity's world scale (through its parents), where it changed — what the
/// asset loader lays the receiver's second UV set out at, so a texel is the same size on every face
/// of a stretched box. Part of the frame's clocks
/// ([`advance_frame_clocks`](crate::systems::advance_frame_clocks)); a bake runs it first
/// too. An entity with no transform keeps what it has.
pub fn sync_lightmap_layout_scales(world: &mut World) {
    use crate::renderer::components::LightmapReceiver;
    let moved: Vec<(Entity, [f32; 3])> = world
        .query::<(Entity, &LightmapReceiver)>()
        .iter()
        .filter_map(|(entity, receiver)| {
            let (scale, _, _) = crate::systems::transform::world_matrix(world, entity)?
                .to_scale_rotation_translation();
            let scale = scale.abs().to_array();
            let same = scale
                .iter()
                .zip(receiver.layout_scale)
                .all(|(a, b)| (a - b).abs() <= 1e-4 * a.abs().max(1.0));
            (!same).then_some((entity, scale))
        })
        .collect();
    let mut receivers = world.query_mut::<&mut LightmapReceiver>();
    for (entity, scale) in moved {
        if let Some(mut r) = receivers.get_mut(entity) {
            r.layout_scale = scale;
        }
    }
}
