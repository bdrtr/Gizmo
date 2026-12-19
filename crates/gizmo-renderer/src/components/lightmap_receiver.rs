//! [`LightmapReceiver`] — marks a static mesh as given a lightmap when the scene is baked.

/// This entity's mesh is given a lightmap of `width × height` texels, laid out by its second UV
/// set (`Vertex::lightmap_uv`), when the scene is baked (`gizmo::lightmap::bake_lightmaps`). The
/// bake writes the picture and sets the material's
/// [`MaterialMaps::lightmap`](crate::components::MaterialMaps::lightmap) to it, so the component is
/// what a scene keeps and the map is what it draws.
///
/// The second UV set is laid out at the entity's world scale ([`layout_scale`](Self::layout_scale)),
/// so a texel is the same size on every face of a stretched primitive: a floor that is a unit cube
/// scaled 40 × 1 × 40 gives its top what the top's size asks for, not one sixth of the picture.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LightmapReceiver {
    /// Texels across.
    pub width: u32,
    /// Texels down.
    pub height: u32,
    /// The entity's world scale, which its second UV set is laid out at (the size of each face, as
    /// drawn, decides its share of the picture). Written by the engine from the entity's transform
    /// every frame (`gizmo::systems::sync_lightmap_layout_scales`), and the mesh laid out again when
    /// it changes; not saved, `[1, 1, 1]` until written. Until 2026-12-20 the layout was the source
    /// mesh's alone, so every box built from a scaled `standard_cube` gave its six faces equal
    /// squares: a 40 m floor's top got one ninth of its lightmap and its 1 m sides as much each,
    /// stretched forty to one (Fenerci).
    #[serde(skip, default = "unit_scale")]
    pub layout_scale: [f32; 3],
}

/// No stretch: what [`LightmapReceiver::layout_scale`] is until the engine has written it.
fn unit_scale() -> [f32; 3] {
    [1.0; 3]
}

impl LightmapReceiver {
    /// A `width × height` lightmap.
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            layout_scale: unit_scale(),
        }
    }
}

impl Default for LightmapReceiver {
    /// 128 × 128.
    fn default() -> Self {
        Self::new(128, 128)
    }
}

gizmo_core::impl_component!(LightmapReceiver);
