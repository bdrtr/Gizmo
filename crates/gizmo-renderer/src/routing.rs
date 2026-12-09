//! What a [`MaterialType`] means to a draw loop, decided once.
//!
//! # Why this exists
//!
//! The engine has two draw loops — `gizmo::systems::render::batching::collect_draw_items` and
//! `gizmo-studio`'s `execute_render_pipeline` — and each decided independently what every material
//! type means. Both did it with a `match … { _ => 0.0 }`, and that wildcard is where capabilities
//! went to die: a variant nobody remembered fell through to deferred PBR silently, in whichever
//! path had not been taught about it.
//!
//! It had already happened twice, in opposite directions, and neither showed up as an error:
//!
//! - **`BakedLit`** was routed by the engine path (instance flag 1.0, its own forward pipeline) and
//!   fell through studio's wildcard to 0.0 — deferred PBR — so a baked-lit level rendered one way
//!   in the game and another in the editor.
//! - **`Grid`** was routed by studio (`is_grid`, its own pipeline) and had no arm at all in the
//!   engine path.
//!
//! `MaterialType` is `#[non_exhaustive]`, so a downstream crate is *obliged* to write a wildcard —
//! which is exactly why the decision cannot live downstream. Inside this crate an exhaustive match
//! is legal, so a tenth variant becomes a compile error **here**, once, instead of two silent
//! misroutes out there.
//!
//! # What it does not do
//!
//! It does not merge the two paths, and it should not: the deferred G-buffer path and the editor's
//! forward path genuinely differ, that difference is the part with no automated coverage, and a
//! change there is gated on human-eye A/B. What is single-sourced here is only the *semantics* —
//! what a material type is — not what either path does about it. Both divergences named above are
//! still divergences after this; the difference is that they are now visible as two call sites
//! reading different fields of one answer, rather than two matches nobody compared.

use crate::components::MaterialType;

/// Everything a draw loop needs to decide from a material's type alone.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Routing {
    /// The value written into `InstanceRaw`'s shading slot.
    ///
    /// `2.0` skybox, `1.0` "not deferred PBR", `0.0` deferred PBR. Read by the forward shader to
    /// branch, and by anything inspecting the instance buffer generically.
    pub instance_flag: f32,
    /// The type is exactly [`MaterialType::Unlit`].
    ///
    /// Not the same question as [`Self::skips_deferred`], though the two shared a name in the two
    /// loops before this existed — one path called its routing category `unlit` and the other
    /// called its type test `is_unlit`, which is precisely the kind of collision that hides a
    /// divergence.
    pub unlit_material: bool,
    /// Lighting is baked into the vertex colour: forward, but still casts into the cascades.
    pub baked_lit: bool,
    /// The procedural atmospheric gradient, which ignores the mesh.
    pub is_skybox: bool,
    /// The editor's reference grid.
    pub is_grid: bool,
    /// A painted backdrop, camera-locked or placed. Mirrors [`crate::backdrop::is_backdrop`].
    pub is_backdrop: bool,
    /// The Gerstner water surface: `water.wgsl` and the water pipeline.
    ///
    /// Forward-only for a reason the other forward types do not share. Water displaces its own
    /// vertices in the vertex shader, so the G-buffer — filled by a shader that does not — would
    /// record the flat plane's depth and normals while the visible surface is somewhere else. It
    /// is not that the fragment shader writes the wrong thing; it is that the *geometry* differs
    /// between the two passes.
    pub is_water: bool,
    /// The game's own material, and which one.
    ///
    /// `Some(id)` means the draw loop must fetch the pipeline from
    /// [`MaterialRegistry`](crate::custom_material::MaterialRegistry) rather than choosing one of
    /// the engine's. Every other field is still filled in, because a custom material is still
    /// forward, still not a skybox, still not a grid — the id says *which* pipeline, not *whether*
    /// the rest of the routing applies.
    pub custom: Option<crate::custom_material::MaterialId>,
    /// The game's own surface, and which one: lit, so routed as [`MaterialType::Pbr`] is — through the
    /// G-buffer where there is one — with every lit pipeline fetched from the registry's
    /// [`SurfaceMaterial`](crate::custom_material::SurfaceMaterial) instead of the engine's.
    pub surface: Option<crate::custom_material::SurfaceId>,
    /// Drawn forward rather than through the G-buffer.
    ///
    /// Skybox, baked-lit, backdrop, unlit and water all skip the deferred path. They part company
    /// in the **shadow** pass, where baked-lit casts and the others do not — so this flag is not a
    /// licence to treat them alike beyond pass selection.
    pub skips_deferred: bool,
}

/// Decide what a material type means. Exhaustive on purpose — see the module docs.
#[must_use]
pub fn route(material_type: MaterialType) -> Routing {
    // No `_` arm. Adding a variant to `MaterialType` must fail to compile here, which is the whole
    // point of the module: one compile error beats two silent misroutes.
    // Which registered material, if any. Pulled out first because it is the only arm that carries
    // data, and threading an `Option` through the six-tuple below would make every other arm say
    // `None` for no reason.
    let custom = match material_type {
        MaterialType::Custom(id) => Some(id),
        _ => None,
    };
    let surface = match material_type {
        MaterialType::CustomSurface(id) => Some(id),
        _ => None,
    };

    // A single-variant test, like `custom` above and unlike the six flags below, several of which
    // more than one variant sets. Exhaustiveness — the property this module exists for — is carried
    // by the tuple match below; a tenth variant still fails to compile there, and whoever fixes it
    // is standing in this function.
    let is_water = matches!(material_type, MaterialType::Water);

    let (instance_flag, unlit_material, baked_lit, is_skybox, is_grid, is_backdrop) =
        match material_type {
            MaterialType::Pbr => (0.0, false, false, false, false, false),
            // `1.0` is the shared "not deferred PBR" flag, for the same reason `Custom` carries
            // it: a loop that reads only the flag keeps water out of the G-buffer even before it
            // learns the water pipeline exists. It was `0.0` until 2026-08-24, which is precisely
            // how the water route stayed dead — routed as PBR, shaded as PBR, and the pipeline it
            // was named for compiled every run and was never bound.
            MaterialType::Water => (1.0, false, false, false, false, false),
            MaterialType::Unlit => (1.0, true, false, false, false, false),
            MaterialType::BakedLit => (1.0, false, true, false, false, false),
            MaterialType::Skybox => (2.0, false, false, true, false, false),
            MaterialType::Backdrop | MaterialType::BackdropPlaced => {
                (1.0, false, false, false, false, true)
            }
            // Forward, through `grid.wgsl`, in both paths since 2026-11-02. It was 0.0 — deferred
            // PBR — which is how the game drew a grid material as a plain opaque plane while the
            // editor drew the grid (`CAPABILITY_GAPS` §D3).
            MaterialType::Grid => (1.0, false, false, false, true, false),
            // A registered material: forward, and nothing else the engine recognises. `1.0` is the
            // "not deferred PBR" flag every other forward type carries, so a loop that only reads
            // the flag routes it correctly even before it learns about the registry.
            MaterialType::Custom(_) => (1.0, false, false, false, false, false),
            // A surface the game describes and the engine lights: `Pbr`'s answer, through the
            // G-buffer, with its own pipelines (`surface` above says which).
            MaterialType::CustomSurface(_) => (0.0, false, false, false, false, false),
        };

    Routing {
        instance_flag,
        unlit_material,
        baked_lit,
        is_skybox,
        is_grid,
        is_backdrop,
        is_water,
        custom,
        surface,
        skips_deferred: is_skybox
            || is_grid
            || baked_lit
            || is_backdrop
            || unlit_material
            || is_water
            || custom.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two divergences that motivated this module, pinned as facts.
    ///
    /// `BakedLit` must not read as deferred PBR: studio's wildcard gave it 0.0 while the engine
    /// path gave it 1.0, so the same level shaded differently in the editor and in the game.
    #[test]
    fn baked_lit_is_not_deferred_pbr() {
        let r = route(MaterialType::BakedLit);
        assert_eq!(
            r.instance_flag, 1.0,
            "BakedLit fell through a wildcard to 0.0 in one path"
        );
        assert!(r.baked_lit);
        assert!(r.skips_deferred);
        assert!(
            !r.unlit_material,
            "baked-lit casts shadows; unlit does not — not the same flag"
        );
    }

    /// `Grid` was known to studio and invisible to the engine path; it is forward in both now, so
    /// the game draws the grid rather than an opaque plane.
    #[test]
    fn grid_is_named_rather_than_defaulted() {
        let r = route(MaterialType::Grid);
        assert!(r.is_grid);
        assert!(
            r.skips_deferred,
            "a grid is drawn by grid.wgsl, not through the G-buffer"
        );
        assert_eq!(r.instance_flag, 1.0, "the shared 'not deferred PBR' flag");
    }

    /// Every variant answers, and the answers stay distinguishable.
    #[test]
    fn every_variant_has_an_answer() {
        let all = [
            MaterialType::Pbr,
            MaterialType::Unlit,
            MaterialType::BakedLit,
            MaterialType::Skybox,
            MaterialType::Backdrop,
            MaterialType::BackdropPlaced,
            MaterialType::Water,
            MaterialType::Grid,
            MaterialType::Custom(crate::custom_material::MaterialId(0)),
            MaterialType::CustomSurface(crate::custom_material::SurfaceId(0)),
        ];
        for t in all {
            let r = route(t);
            assert!(
                (0.0..=2.0).contains(&r.instance_flag),
                "{t:?} produced an instance flag outside the shader's three cases"
            );
            assert_eq!(
                r.is_backdrop,
                crate::backdrop::is_backdrop(t),
                "{t:?}: routing and backdrop::is_backdrop disagree"
            );
        }
    }

    /// A registered material routes forward, and says which one it is.
    ///
    /// `custom` is what the draw loop reads to fetch a pipeline from the registry; every other
    /// field still has to be filled in, because a custom material is still not a skybox and still
    /// not a grid. `skips_deferred` is the one that matters: a custom shader writes a colour, not
    /// four G-buffer targets, so routing it through the deferred path would feed the lighting
    /// pass garbage.
    #[test]
    fn a_custom_material_routes_forward_and_carries_its_id() {
        let id = crate::custom_material::MaterialId(3);
        let r = route(MaterialType::Custom(id));
        assert_eq!(r.custom, Some(id));
        assert!(r.skips_deferred, "a custom shader cannot fill the G-buffer");
        assert_eq!(r.instance_flag, 1.0, "the shared 'not deferred PBR' flag");
        assert!(!r.is_skybox && !r.is_grid && !r.is_backdrop && !r.baked_lit);
        // Not `unlit`: that flag means exactly `MaterialType::Unlit`, and the shadow pass reads it.
        // A custom material decides shadows for itself through `CustomMaterial::casts_shadows`.
        assert!(!r.unlit_material);
    }

    /// A game's surface routes as `Pbr` does — through the G-buffer, lit, casting shadows — and says
    /// which surface it is; it is not a `custom` pipeline, which the draw loops send forward.
    #[test]
    fn a_custom_surface_routes_as_pbr_and_carries_its_id() {
        let id = crate::custom_material::SurfaceId(2);
        let r = route(MaterialType::CustomSurface(id));
        assert_eq!(r.surface, Some(id));
        assert_eq!(
            r.custom, None,
            "a surface is not a pipeline of the game's own"
        );
        assert!(
            !r.skips_deferred,
            "a surface fills the G-buffer as the engine's material does"
        );
        assert_eq!(r.instance_flag, 0.0, "the G-buffer discards anything else");
        assert_eq!(
            Routing { surface: None, ..r },
            route(MaterialType::Pbr),
            "otherwise exactly Pbr's answer"
        );
        assert_eq!(route(MaterialType::Pbr).surface, None);
        assert_eq!(
            route(MaterialType::Custom(crate::custom_material::MaterialId(2))).surface,
            None
        );
    }

    /// Every built-in still answers `None`, so `custom` cannot be read as "has a routing".
    #[test]
    fn a_built_in_material_carries_no_custom_id() {
        for t in [
            MaterialType::Pbr,
            MaterialType::Unlit,
            MaterialType::BakedLit,
            MaterialType::Skybox,
            MaterialType::Backdrop,
            MaterialType::BackdropPlaced,
            MaterialType::Water,
            MaterialType::Grid,
        ] {
            assert_eq!(
                route(t).custom,
                None,
                "{t:?} claimed to be a custom material"
            );
        }
    }

    /// Water names its own pipeline, and it is the only variant that does.
    ///
    /// The route was written and then routed as PBR: `Water` returned exactly `Pbr`'s answer, so
    /// `water.wgsl` compiled every run and no pass ever bound it. This test is the fact that
    /// stopped being true — and `is_water` is deliberately not `unlit_material`, because the
    /// shadow pass reads that one and water is not a lamp.
    #[test]
    fn water_routes_to_its_own_forward_pipeline() {
        let r = route(MaterialType::Water);
        assert!(r.is_water);
        assert!(
            r.skips_deferred,
            "water displaces its vertices in its own vertex shader; a G-buffer filled by a shader \
             that does not would record the flat plane"
        );
        assert_eq!(r.instance_flag, 1.0, "the shared 'not deferred PBR' flag");
        assert_ne!(
            route(MaterialType::Pbr),
            r,
            "Water answered exactly what Pbr answered"
        );
        assert!(!r.unlit_material && !r.baked_lit && !r.is_skybox && !r.is_grid && !r.is_backdrop);
        assert_eq!(r.custom, None);
    }

    /// And nothing else claims to be water.
    #[test]
    fn only_water_is_water() {
        for t in [
            MaterialType::Pbr,
            MaterialType::Unlit,
            MaterialType::BakedLit,
            MaterialType::Skybox,
            MaterialType::Backdrop,
            MaterialType::BackdropPlaced,
            MaterialType::Grid,
            MaterialType::Custom(crate::custom_material::MaterialId(0)),
        ] {
            assert!(!route(t).is_water, "{t:?} routed to the water pipeline");
        }
    }

    /// The forward group and the shadow-casting group are not the same group.
    #[test]
    fn skipping_deferred_does_not_mean_skipping_shadows() {
        assert!(route(MaterialType::BakedLit).skips_deferred);
        assert!(route(MaterialType::Unlit).skips_deferred);
        assert_ne!(
            route(MaterialType::BakedLit).baked_lit,
            route(MaterialType::Unlit).baked_lit,
            "these two share skips_deferred and part company in the shadow pass"
        );
    }
}

/// Whether a single-sided opaque draw on the forward-only path needs the `DETAILS` tier of the lit shader
/// rather than the plain one: a cut-out, a LOD crossfade, a reflectance other than the default, a specular
/// tint, or a debug
/// view ([`SceneUniforms::shading_mode`](crate::gpu_types::SceneUniforms::shading_mode)) being on. See
/// [`SceneState::lit_pipeline`](crate::pipeline::SceneState::lit_pipeline). A threshold a hand-built
/// [`MaterialParams`](crate::gpu_types::MaterialParams) carries has to be on
/// [`Material::alpha_cutoff`](crate::components::Material::alpha_cutoff) too, or this cannot see it.
#[must_use]
pub fn needs_details(
    alpha_cutoff: f32,
    faded: bool,
    reflectance: f32,
    specular_tint: [f32; 3],
    shading_mode: u32,
) -> bool {
    alpha_cutoff > 0.0
        || faded
        || reflectance != crate::components::DIELECTRIC_REFLECTANCE
        || specular_tint != [1.0; 3]
        || shading_mode != 0
}

#[cfg(test)]
mod details_tests {
    use super::needs_details;
    use crate::components::DIELECTRIC_REFLECTANCE as D;
    const W: [f32; 3] = [1.0; 3];

    /// A plain surface is the one case that stays plain, and each reason alone moves it.
    #[test]
    fn only_a_plain_surface_stays_on_the_plain_tier() {
        assert!(!needs_details(0.0, false, D, W, 0));
        assert!(needs_details(0.5, false, D, W, 0), "a cut-out");
        assert!(needs_details(0.0, true, D, W, 0), "a LOD crossfade");
        assert!(needs_details(0.0, false, 0.16, W, 0), "its own reflectance");
        assert!(needs_details(0.0, false, D, W, 1), "a debug view");
        assert!(
            needs_details(0.0, false, D, [1.0, 0.5, 0.5], 0),
            "a specular tint"
        );
    }
}
