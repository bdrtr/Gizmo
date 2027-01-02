use super::super::*;
use crate::math::frustum::CasterSpace;
use crate::renderer::csm::CascadeFootprint;
use crate::renderer::pipeline::MeshPipeline;

/// What a draw casts with: a game's surface its own pipeline, anything else the engine's, by whether
/// it is drawn by its front faces alone (`front_faces`: its mesh closes, and the pass is the sun's) and
/// whether it cuts (a cut-out, a LOD crossfade). `None`: nothing it can cast with, which is a surface
/// where there is no shadow pass. The volumetric veil draws through it too (`passes::forward`).
pub(super) fn caster_pipeline<'a>(
    renderer: &'a Renderer,
    item: &DrawItem,
    front_faces: bool,
) -> Option<&'a MeshPipeline> {
    match item.surface {
        // A surface that never cuts casts as a plain solid does: no fragment stage to run.
        Some(id) => {
            let surface = renderer.custom_materials.surface(id)?;
            if surface.is_solid() {
                Some(
                    renderer
                        .scene
                        .shadow_pipeline_for(front_faces, item.discards),
                )
            } else {
                surface.shadow_pipeline(front_faces)
            }
        }
        None => Some(
            renderer
                .scene
                .shadow_pipeline_for(front_faces, item.discards),
        ),
    }
}

/// Binds what every shadow pipeline reads per draw — the material for a cut-out's fragment stage,
/// the skeleton — and the pipeline, through `plan`, which records each only when it changes.
///
/// A solid caster's pipeline has no fragment stage, and its vertex stage reads no material: its group
/// 1 is there for the layout alone, so every solid caster of the pass binds the same one, `solid` (the
/// first solid caster's). Bound each its own, a car's two dozen parts — one material each — were two
/// dozen draws in every cascade, which runs of casters sharing everything else would draw as one
/// (`PassPlan`'s multi-draws).
pub(super) fn bind_caster<'a>(
    plan: &mut super::plan::PassPlan<'a>,
    renderer: &'a Renderer,
    item: &'a DrawItem,
    pipeline: &'a MeshPipeline,
    solid: &mut Option<&'a wgpu::BindGroup>,
) {
    plan.set_pipeline(pipeline);
    let skeleton = item
        .skeleton_bind_group
        .as_ref()
        .unwrap_or(&renderer.scene.dummy_skeleton_bind_group);
    let cuts = item.discards
        || item.surface.is_some_and(|id| {
            renderer
                .custom_materials
                .surface(id)
                .is_some_and(|s| !s.is_solid())
        });
    let material = if cuts {
        item.bind_group.as_ref()
    } else {
        *solid.get_or_insert(item.bind_group.as_ref())
    };
    plan.set_bind_group(1, material);
    plan.set_bind_group(2, skeleton.as_ref());
}

/// What a depth pass stands for: the light, in a shadow map, or the rain, in the rain map. Glass is the
/// difference — it lets the light through and stops the rain. The rain map drew none of it until
/// 2026-11-20, and a car's cabin under its windows took the rain as if it had no roof: its parcel shelf
/// soaked to a mirror and beaded, behind the rear window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stops {
    Light,
    Rain,
}

/// Whether `item` is drawn into a depth pass that `stops` it: its own flag, then its material's say — the
/// same answer for the cascades and every local light's layer, and for the rain map but for glass.
fn casts_into_shadow_maps(renderer: &Renderer, item: &DrawItem, stops: Stops) -> bool {
    // Per-object opt-out, on top of the material rules: `MeshRenderer::shadows`. A flag the editor
    // obeys and the game ignores would make the viewport lie about the build.
    if !item.casts_shadows {
        return false;
    }
    // A game's surface casts as `Pbr` does — the branches below — unless its id has nothing behind
    // it, which draws nothing, its shadow included.
    if item
        .surface
        .is_some_and(|id| renderer.custom_materials.surface(id).is_none())
    {
        return false;
    }
    // A custom material routes as `unlit` — that is what keeps it out of the deferred path — but
    // "skips the G-buffer" is not "is not solid". The shadow pass writes depth only and does not
    // care how a fragment would have shaded, so the material itself decides, through
    // `CustomMaterial::casts_shadows`. Without this arm the flag would be a field that reads `true`
    // and does nothing, which is the exact defect `CAPABILITY_GAPS.md` §D keeps a list of.
    match item.custom.map(|id| {
        renderer
            .custom_materials
            .get(id)
            .is_some_and(|c| c.casts_shadows)
    }) {
        Some(cast) => cast,
        // Baked-lit geometry casts. It is `unlit` in the sense of skipping the deferred path, but it
        // is a solid world and a world that does not occlude the sun has no shadows in it at all. What
        // is transparent lets the light through, and not the rain.
        None => {
            !((item.unlit && !item.baked_lit) || (item.is_transparent && stops == Stops::Light))
        }
    }
}

/// Whether the cascades draw what their part of the map meets, wherever it stands on the way from the light: what
/// they drew until 2027-01-02, for a test to draw beside.
#[cfg(test)]
pub(in super::super) static EVERY_CASTER: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The sun's cascades as a frame draws them (`SceneSetup`).
#[derive(Clone, Copy)]
pub struct Cascades<'a> {
    pub view_projs: &'a [Mat4; crate::renderer::CASCADE_COUNT],
    /// The part of each one's map that can be read.
    pub footprints: &'a [CascadeFootprint; crate::renderer::CASCADE_COUNT],
    /// Where what shadows each one's part of the view is, where that is known.
    pub casters: &'a [Option<CasterSpace>; crate::renderer::CASCADE_COUNT],
}

/// One depth pass into `target`, through the shadow pass group `light`, drawing the casters whose
/// chunks meet `view_proj`'s frustum (`gizmo_renderer::shadow_culling`), and only into `footprint` of the
/// map where there is one: what can be read of a cascade (`csm::cascade_footprints`). Returns the instances
/// it drew.
///
/// `cascade`: which of the sun's it is, if one, and where what it is read for can be shadowed from. Into any other, a local light's layer or the rain map, every
/// caster is drawn by both faces — a light can be inside a solid, which its front faces alone would let it
/// shine out of. The sun's cascades draw a closed
/// mesh by its front faces, what the light meets first (`pipelines::build_shadow_pipelines`).
#[allow(clippy::too_many_arguments)]
fn record_caster_pass(
    encoder: &mut wgpu::CommandEncoder,
    renderer: &Renderer,
    draw_items: &[DrawItem],
    uploaded_instances: u32,
    label: &str,
    target: &wgpu::TextureView,
    light: &wgpu::BindGroup,
    view_proj: Mat4,
    footprint: Option<CascadeFootprint>,
    cascade: Option<(usize, Option<&CasterSpace>)>,
    stops: Stops,
    clear: bool,
) -> u32 {
    let (cascade, casters) = cascade.unzip();
    #[cfg(test)]
    let casters = casters.filter(|_| !EVERY_CASTER.load(std::sync::atomic::Ordering::Relaxed));
    let casters = casters.flatten();
    let frustum = crate::math::Frustum::from_matrix(&footprint.map_or(view_proj, |part| {
        part.narrowed(view_proj, renderer.scene.shadow_depth_texture.width())
    }));
    let mut drawn = 0;
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: target,
            depth_ops: Some(wgpu::Operations {
                load: if clear {
                    wgpu::LoadOp::Clear(1.0)
                } else {
                    wgpu::LoadOp::Load
                },
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    if let Some(part) = footprint {
        if part.width == 0 || part.height == 0 {
            return 0;
        }
        pass.set_scissor_rect(part.x, part.y, part.width, part.height);
    }
    // Every shadow pipeline has the same groups: the light's matrix, the material (read by a
    // cut-out), the skeleton and the instances.
    pass.set_bind_group(0, light, &[]);
    pass.set_bind_group(3, renderer.scene.view_instance_bind_group(), &[]);
    // Through a plan: a run of casters sharing a pipeline, a material and a buffer is one multi-draw.
    let mut plan = super::plan::PassPlan::default()
        .with_instances(3, renderer.scene.view_instance_bind_group());
    let mut solid = None;
    // What this pass's frustum meets of each batch, the nearest to the light first
    // (`shadow_culling::nearest_first`).
    let depth = gizmo_renderer::shadow_culling::depth_from(&view_proj);
    let mut draws = Vec::new();
    for item in draw_items {
        if !casts_into_shadow_maps(renderer, item, stops) {
            continue;
        }
        let Some(pipeline) = caster_pipeline(renderer, item, item.closed && cascade.is_some())
        else {
            continue;
        };
        // The runs of this batch's instances — camera-visible ones (region A) and off-screen
        // casters (region B) alike — that this pass's frustum meets, each a draw. Through
        // `record_draw`, which binds the index buffer: the point light's cube drew `0..vertex_count`
        // unindexed until 2026-11-11, so an indexed mesh — every primitive and import — cast its
        // deduplicated corners taken three at a time, a plane its first triangle and nothing of the
        // second.
        let runs = gizmo_renderer::shadow_culling::visible_runs(
            &item.shadow_chunks,
            |b| frustum.intersects_aabb(*b) && casters.is_none_or(|of| of.may_shadow(*b)),
            item.instance_limit(uploaded_instances),
            &depth,
        );
        draws.extend(runs.map(|(near, range)| (near, (item, pipeline, range))));
    }
    gizmo_renderer::shadow_culling::nearest_first(&mut draws);
    for (_, (item, pipeline, range)) in draws {
        bind_caster(&mut plan, renderer, item, pipeline, &mut solid);
        drawn += range.end - range.start;
        item.plan_shadow_draw(&mut plan, range, cascade);
    }
    plan.replay(&mut pass, renderer);
    drawn
}

/// The rain map (`gizmo_renderer::rain_map`): the scene's depth from straight above, `view_proj`'s, into
/// the sun array's layer past the cascades, through its pass group (`SceneState::rain_map`, written
/// before). `cleared`: whether [`record_shadow_passes`] cleared the whole array this frame, the rain's
/// layer with it; if not, the pass clears its layer itself. Every caster by both faces, as a local light's layer: a bridge's deck is often a sheet, and
/// one face of it would let the rain through. And glass, which casts no shadow but keeps the rain off what
/// is under it ([`Stops::Rain`]). Returns the instances it drew: none while the array has no
/// layer for it (`SceneState::shadow_rain_layer_view`).
pub fn record_rain_map(
    encoder: &mut wgpu::CommandEncoder,
    renderer: &Renderer,
    draw_items: &[DrawItem],
    uploaded_instances: u32,
    view_proj: Mat4,
    cleared: bool,
) -> u32 {
    let Some(target) = renderer.scene.shadow_rain_layer_view.as_ref() else {
        return 0;
    };
    record_caster_pass(
        encoder,
        renderer,
        draw_items,
        uploaded_instances,
        "Rain Map Pass",
        target,
        &renderer.scene.rain_map.bind_group,
        view_proj,
        None,
        None,
        Stops::Rain,
        !cleared,
    )
}

/// Clears every layer of the sun's shadow array — the cascades and the rain map's — in one pass, where
/// the device can (`wgpu::Features::MULTIVIEW`), and says whether it did. A pass of a cascade clearing
/// its own layer clears a part of the texture, which a driver need not do as a fast clear: Mesa's
/// RADV does not, and wrote every texel of the four layers instead — 0.65 ms of a wet drive's 0.9 of
/// shadow maps in `nfsu2-gizmo` (1080p, AMD 780M, 2026-11-21), where the cars drawn into them took 0.25.
/// One pass over all of them is a clear of the whole texture.
fn clear_sun_layers(encoder: &mut wgpu::CommandEncoder, renderer: &Renderer) -> bool {
    let layers = renderer.scene.shadow_depth_texture.depth_or_array_layers();
    let Some(mask) = std::num::NonZeroU32::new(
        1u32.checked_shl(layers).map_or(u32::MAX, |b| b - 1),
    )
    .filter(|_| {
        renderer
            .device
            .features()
            .contains(wgpu::Features::MULTIVIEW)
            && layers > 1
            && layers <= renderer.device.limits().max_multiview_view_count
    }) else {
        return false;
    };
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Shadow Array Clear"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &renderer.scene.shadow_texture_view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: Some(mask),
    });
    true
}

/// The frame's shadow maps: one depth pass per cascade when `cascades` holds their matrices
/// (`SceneSetup::draws_cascades` — the frame has a sun), then one per local shadow layer the frame
/// planned (`SceneSetup::local_shadows`), each matrix already written to its pass's buffer. A frame
/// with no sun and no light that casts records none. Returns the passes recorded and the instances
/// they drew between them.
pub fn record_shadow_passes(
    encoder: &mut wgpu::CommandEncoder,
    renderer: &Renderer,
    draw_items: &[DrawItem],
    uploaded_instances: u32,
    cascades: Option<Cascades<'_>>,
    local_layers: &[gizmo_renderer::local_shadows::LocalShadowLayer],
) -> (u32, u32, bool) {
    let (mut passes, mut drawn) = (0, 0);
    // The whole array at once where it can be, before any cascade draws into it (`clear_sun_layers`).
    let cleared = cascades.is_some() && clear_sun_layers(encoder, renderer);
    // The footprints are in texels of maps the size the settings ask for.
    let fits =
        renderer.scene.shadow_depth_texture.width() == renderer.shadow_settings.resolution.max(1);
    // As many as this path draws (`CASCADES_DRAWN`: one on the forward-only path).
    for (i, of) in (cascades.into_iter())
        .flat_map(|of| (0..crate::renderer::csm::CASCADES_DRAWN).map(move |i| (i, of)))
    {
        drawn += record_caster_pass(
            encoder,
            renderer,
            draw_items,
            uploaded_instances,
            "Shadow Pass",
            &renderer.scene.shadow_cascade_layer_views[i],
            renderer.scene.view_shadow_pass_bind_group(i),
            of.view_projs[i],
            fits.then_some(of.footprints[i]),
            Some((i, of.casters[i].as_ref())),
            Stops::Light,
            !cleared,
        );
        passes += 1;
    }
    let local_layers = &local_layers[..local_layers
        .len()
        .min(renderer.scene.local_shadow_maps.layers())];
    for (i, layer) in local_layers.iter().enumerate() {
        drawn += record_caster_pass(
            encoder,
            renderer,
            draw_items,
            uploaded_instances,
            "Local Shadow Pass",
            &renderer.scene.local_shadow_maps.layer_views[i],
            renderer.scene.view_local_shadow_pass_bind_group(i),
            layer.view_proj,
            None,
            None,
            Stops::Light,
            true,
        );
        passes += 1;
    }
    (passes, drawn, cleared)
}
