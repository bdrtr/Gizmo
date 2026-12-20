//! Wearing a bake: the half of [`lightmap`](crate::lightmap) a game needs when it **runs** — on
//! the desktop and in the browser alike — as against baking, which is a desktop job.
//!
//! [`wear_baked`] puts the lightmaps a bake kept by name ([`KeptLightmaps`], read from the game's
//! assets) back on the level the game has just built. It was in the baking module, which does not
//! exist on `wasm32`, so a game ported to the browser did not compile, and with the call removed
//! came up without its baked light (Fenerci, 2026-12-20).

use gizmo_core::{Entity, World};
use gizmo_renderer::components::{LightmapReceiver, MaterialDesc};
pub use gizmo_renderer::lightmap_bake::{KeptLightmap, KeptLightmaps};

// `gizmo::lightmap::wear_baked` is there on every target that renders — the browser too, where the
// rest of that module is not. Checked where it cannot be forgotten: by the compiler, on each target.
const _: fn(&mut World, &KeptLightmaps) -> usize = crate::lightmap::wear_baked;

/// Puts a kept bake back on a world: every entity whose
/// [`EntityName`](gizmo_core::component::EntityName) is in `baked` and that has a `MaterialDesc`
/// gets its [`LightmapReceiver`] (at the resolution it was baked at, so its second UV set is laid
/// out the same) and its material's lightmap and intensity. Returns how many. Compare
/// [`KeptLightmaps::stamp`] first: these are the lightmaps of the level that was baked.
pub fn wear_baked(world: &mut World, baked: &KeptLightmaps) -> usize {
    let wearers: Vec<(Entity, KeptLightmap)> = world
        .query::<(Entity, &gizmo_core::component::EntityName, &MaterialDesc)>()
        .iter()
        .filter_map(|(entity, name, _)| Some((entity, baked.receivers.get(&name.0)?.clone())))
        .collect();
    for (entity, lightmap) in &wearers {
        if let Some(mut desc) = world.query_mut::<&mut MaterialDesc>().get_mut(*entity) {
            desc.maps = desc
                .maps
                .clone()
                .with_lightmap(lightmap.file.clone(), lightmap.intensity);
        }
        world.add_component(
            *entity,
            LightmapReceiver::new(lightmap.width, lightmap.height),
        );
    }
    wearers.len()
}
