use super::super::*;
use crate::renderer::pipeline::MeshPipeline;

pub fn record_deferred_geometry(
    encoder: &mut wgpu::CommandEncoder,
    // `mut` for the GPU timer's marks between the passes (`gpu.prepass`, `gpu.gbuffer`).
    renderer: &mut Renderer,
    world: &World,
    draw_items: &[DrawItem],
    uploaded_instances: u32,
    cam_pos: gizmo_math::Vec3,
    // Where the opaque baked-lit surfaces are drawn this view (`DrawItem::in_gbuffer`).
    baked: BakedRoute,
) {
    // A view drawn as lines only (`Renderer::wire_only`) puts nothing into the G-buffer: its passes
    // still clear their targets, so the lighting shades only the sky, and the forward pass draws the
    // lines (`passes::forward`).
    let draw_items: &[DrawItem] = if renderer.wire_only { &[] } else { draw_items };

    // ── Z-Prepass (Depth Only) ────────────────────────────────────────────────
    if let Some(ref def) = renderer.deferred {
        z_prepass(
            encoder,
            renderer,
            def,
            draw_items,
            uploaded_instances,
            baked,
            &renderer.depth_texture_view,
            false,
        );
    }
    if renderer.deferred.is_some() {
        renderer.gpu_mark(encoder, "gpu.prepass");
    }

    // The sets whose impostors are culled (`gizmo_renderer::impostor_cull`): drawn in two steps, the
    // copies that showed the last time with everything else, and after a test against the depth that
    // left, those that show and were not drawn.
    #[cfg(not(gizmo_forward_only))]
    let culled: Vec<&batching::Cull> = match renderer.cull_impostors {
        true => (draw_items.iter())
            .filter_map(|item| item.culled(baked, uploaded_instances))
            .collect(),
        false => Vec::new(),
    };
    #[cfg(not(gizmo_forward_only))]
    let culling = (!culled.is_empty())
        .then_some(renderer.impostor_cull.as_ref())
        .flatten()
        .is_some();
    #[cfg(gizmo_forward_only)]
    let culling = false;
    #[cfg(not(gizmo_forward_only))]
    if let (true, Some(cull)) = (culling, renderer.impostor_cull.as_ref()) {
        cull.first(encoder, renderer.scene.view_bind_group(), &culled);
        renderer.gpu_mark(encoder, "gpu.cull");
    }

    // ── G-buffer pass (PBR geometry → albedo / normal / world-position) ─────
    if let Some(ref def) = renderer.deferred {
        let step = culling.then_some(CullStep::First);
        gbuffer_pass(
            encoder,
            renderer,
            def,
            (draw_items, uploaded_instances),
            baked,
            step,
        );
    }
    if renderer.deferred.is_some() {
        renderer.gpu_mark(encoder, "gpu.gbuffer");
    }
    #[cfg(not(gizmo_forward_only))]
    if let (true, Some(cull)) = (culling, renderer.impostor_cull.as_mut()) {
        let view = (
            renderer.scene.view_bind_group(),
            &renderer.depth_texture_view,
        );
        cull.second(&renderer.device, encoder, view, &culled);
        renderer.gpu_mark(encoder, "gpu.cull.second");
        if let Some(ref def) = renderer.deferred {
            let step = Some(CullStep::Second);
            gbuffer_pass(
                encoder,
                renderer,
                def,
                (draw_items, uploaded_instances),
                baked,
                step,
            );
        }
        renderer.gpu_mark(encoder, "gpu.gbuffer.second");
    }

    decal_pass(encoder, renderer, world, cam_pos);

    // The ambient occlusion of what the G-buffer holds, which the lighting multiplies by.
    if renderer.ssao.as_ref().is_some_and(|s| s.enabled) {
        renderer.gpu_mark(encoder, "gpu.decals");
        super::record_ssao(encoder, renderer);
        renderer.gpu_mark(encoder, "gpu.ssao");
    }

    // The live irradiance volumes' probes, lit by the lights the view is about to be.
    #[cfg(not(gizmo_forward_only))]
    if let Some(def) = renderer.deferred.as_mut() {
        let (device, queue) = (&renderer.device, &renderer.queue);
        (def.irradiance).record_live_light(device, queue, encoder, &renderer.scene);
        renderer.gpu_mark(encoder, "gpu.irradiance");
    }

    // ── Deferred lighting pass (G-buffers → HDR) ──────────────────────────
    if let Some(ref def) = renderer.deferred {
        lighting_pass(encoder, renderer, def);
    }
}

/// What a live irradiance volume's probe sees (`gizmo_renderer::live_irradiance`): the G-buffer and its depth,
/// and the depth with every surface's back faces drawn too.
#[cfg(not(gizmo_forward_only))]
pub(in crate::systems::render) fn record_surfaces(
    encoder: &mut wgpu::CommandEncoder,
    renderer: &Renderer,
    mut draw_items: Vec<DrawItem>,
    uploaded_instances: u32,
    baked: BakedRoute,
) {
    let Some(def) = renderer.deferred.as_ref() else {
        return;
    };
    record_backs(encoder, renderer, &draw_items, uploaded_instances, baked);
    // So few pixels are shaded that laying the depth first costs more than it saves.
    for item in &mut draw_items {
        item.drawn_once |= item.in_gbuffer(baked) && !item.baked_lit && item.surface.is_none();
    }
    let depth = &renderer.depth_texture_view;
    z_prepass(
        encoder,
        renderer,
        def,
        &draw_items,
        uploaded_instances,
        baked,
        depth,
        false,
    );
    let drawn = (&draw_items[..], uploaded_instances);
    gbuffer_pass(encoder, renderer, def, drawn, baked, None);
}

/// The live irradiance volumes' map of the sun: what casts a shadow, by both faces, as the view — the sun's —
/// has it.
#[cfg(not(gizmo_forward_only))]
pub(in crate::systems::render) fn record_live_sun(
    encoder: &mut wgpu::CommandEncoder,
    renderer: &Renderer,
    draw_items: &[DrawItem],
    uploaded_instances: u32,
    baked: BakedRoute,
) {
    let target = renderer.irradiance().and_then(|i| i.live_sun_target());
    let (Some(target), Some(def)) = (target, renderer.deferred.as_ref()) else {
        return;
    };
    let casters: Vec<DrawItem> = (draw_items.iter())
        .filter(|item| item.casts_shadows)
        .cloned()
        .collect();
    z_prepass(
        encoder,
        renderer,
        def,
        &casters,
        uploaded_instances,
        baked,
        target,
        true,
    );
}

/// The depth-only prepass: the opaque G-buffer surfaces, and the solid baked-lit ones the forward
/// pass draws, lay their depth in `target`. With `backs` every one of them shows its back faces too.
fn z_prepass(
    encoder: &mut wgpu::CommandEncoder,
    renderer: &Renderer,
    def: &gizmo_renderer::deferred::DeferredState,
    draw_items: &[DrawItem],
    uploaded_instances: u32,
    baked: BakedRoute,
    target: &wgpu::TextureView,
    backs: bool,
) {
    let mut z_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Z-Prepass"),
        color_attachments: &[], // No color targets
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: target,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    z_pass.set_bind_group(0, renderer.scene.view_bind_group(), &[]);
    z_pass.set_bind_group(2, &renderer.scene.shadow_bind_group, &[]);
    z_pass.set_bind_group(4, renderer.scene.view_instance_bind_group(), &[]);
    z_pass.set_bind_group(5, &def.motion.bind_group, &[]);
    // The cull mode is baked into the pipeline, so a double-sided material needs its own.
    // Tracked and set only on change rather than per item: the batches are not sorted by this
    // flag and a scene is overwhelmingly one-sided, so this is a handful of switches at most.
    // Through a plan: it binds what changes only, and draws a run sharing a pipeline, a material
    // and a buffer as one multi-draw.
    let mut plan = super::plan::PassPlan::default()
        .with_instances(4, renderer.scene.view_instance_bind_group())
        .with_motion(5, &def.motion.bind_group, &def.motion.still_bind_group);
    let mut bound: Option<(
        Option<gizmo_renderer::custom_material::SurfaceId>,
        bool,
        bool,
        bool,
    )> = None;
    for item in draw_items {
        // `ShadowCasting::Only`: casts, is not drawn. Checked in the z-prepass as well as the
        // G-buffer below, or the object would still write depth and punch a hole in whatever
        // stands behind it.
        if !item.visible_in_camera {
            continue;
        }
        // A solid baked-lit surface the forward pass draws (`BakedRoute::Forward`, `Reflective`) lays its
        // depth here too, through its own vertex stage (`CorePipelines::baked_lit_depth`), so
        // that the forward pass shades only what is in front of it. It used not to, on the reasoning
        // that shading an overlap again costs less than drawing everything twice; but a city's streets
        // are layer on layer, and a wet one's shading is dear. `nfsu2-gizmo`'s city, 1080p, AMD 780M,
        // 2026-11-21: a street view's forward pass 11.9 → 6.3 ms wet and 8.4 → 4.7 ms dry, for 1.6 ms
        // of prepass; a wet drive's 5.1 → 3.2 ms, for 0.6 ms.
        //
        // A cut-out stays out: laying its depth takes a fragment stage that samples and discards as
        // the forward draw will, and the leaves and fences that cut hide little — the same views
        // spent 0.2 ms more on the prepass and not a hundredth less on the forward pass. One on the
        // G-buffer route writes its depth in the G-buffer pass (`fs_baked`'s pipelines), where the
        // lighting pass shades each pixel once whatever overlaps.
        let baked_depth = item.baked_lit
            && !item.in_gbuffer(baked)
            && !item.is_transparent
            && !item.is_skybox
            && !item.discards
            && item.surface.is_none();
        if !baked_depth
            && (!item.in_gbuffer(baked) || item.baked_lit || item.is_skybox || item.is_transparent)
        {
            continue;
        }
        // Its depth is written with its colour, in the G-buffer pass (`Material::drawn_once`, and a
        // set's impostor).
        if item.drawn_once || item.impostor().is_some() {
            continue;
        }
        let double_sided = item.is_double_sided || backs;
        let key = (item.surface, double_sided, item.discards, baked_depth);
        if bound != Some(key) {
            let pipeline = if baked_depth {
                &renderer.scene.core.baked_lit_depth[usize::from(double_sided)]
            } else {
                match item.surface {
                    // A game's surface cuts where its own code says, so its prepass always has the
                    // fragment stage; an id with nothing behind it draws nothing, here as everywhere.
                    Some(id) => match renderer.custom_materials.surface(id) {
                        // A surface that never cuts leaves the depth a plain solid does.
                        Some(s) if s.is_solid() => plain_prepass(def, item.discards, double_sided),
                        Some(s) => match s.prepass_pipeline(double_sided) {
                            Some(pipeline) => pipeline,
                            None => continue,
                        },
                        None => continue,
                    },
                    None => plain_prepass(def, item.discards, double_sided),
                }
            };
            plan.set_pipeline(pipeline);
            bound = Some(key);
        }
        let skel_bg = item
            .skeleton_bind_group
            .as_ref()
            .unwrap_or(&renderer.scene.dummy_skeleton_bind_group);
        plan.set_bind_group(3, skel_bg.as_ref());
        plan.set_bind_group(1, &item.bind_group);
        // Main pass: camera-visible instances only.
        item.plan_draw(&mut plan, item.camera_instance_range(uploaded_instances));
    }
    plan.replay(&mut z_pass, renderer);
}

/// The depth of an irradiance probe's view with every surface's back faces drawn too, beside the view's own:
/// where it is nearer, the probe sees the inside of something (`irradiance_bake.wgsl`).
pub(in crate::systems::render) fn record_backs(
    encoder: &mut wgpu::CommandEncoder,
    renderer: &Renderer,
    draw_items: &[DrawItem],
    uploaded_instances: u32,
    baked: BakedRoute,
) {
    let Some(target) = renderer.irradiance().and_then(|i| i.bake_backs()) else {
        return;
    };
    let Some(def) = renderer.deferred.as_ref() else {
        forward_backs(encoder, renderer, draw_items, uploaded_instances, target);
        return;
    };
    z_prepass(
        encoder,
        renderer,
        def,
        draw_items,
        uploaded_instances,
        baked,
        target,
        true,
    );
}

/// [`record_backs`] on the path with no prepass: the solid lit surfaces through the baked-lit one's
/// depth-only pipeline, which places a vertex as they do — a game's surface that moves its own where it
/// was before. A cut-out is left out, and so hides no probe.
fn forward_backs(
    encoder: &mut wgpu::CommandEncoder,
    renderer: &Renderer,
    draw_items: &[DrawItem],
    uploaded_instances: u32,
    target: &wgpu::TextureView,
) {
    use super::forward::{BG_INSTANCE, BG_SKELETON};
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Irradiance Backs"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: target,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_bind_group(0, renderer.scene.view_bind_group(), &[]);
    pass.set_bind_group(BG_INSTANCE, renderer.scene.view_instance_bind_group(), &[]);
    let mut plan = super::plan::PassPlan::default()
        .with_instances(BG_INSTANCE, renderer.scene.view_instance_bind_group());
    plan.set_pipeline(&renderer.scene.core.baked_lit_depth[1]);
    for item in draw_items {
        if !item.visible_in_camera
            || (item.unlit && !item.baked_lit)
            || item.is_transparent
            || item.is_skybox
            || item.discards
        {
            continue;
        }
        let skeleton = item
            .skeleton_bind_group
            .as_ref()
            .unwrap_or(&renderer.scene.dummy_skeleton_bind_group);
        plan.set_bind_group(BG_SKELETON, skeleton.as_ref());
        plan.set_bind_group(1, &item.bind_group);
        item.plan_draw(&mut plan, item.camera_instance_range(uploaded_instances));
    }
    plan.replay(&mut pass, renderer);
}

/// The prepass pipeline of a surface with no fragment stage of its own: by whether it cuts and
/// whether it shows both faces. Written out twice — for the engine's surfaces and for a game's that
/// never cuts.
fn plain_prepass(
    def: &gizmo_renderer::deferred::DeferredState,
    discards: bool,
    double_sided: bool,
) -> &MeshPipeline {
    match (discards, double_sided) {
        (true, two_sided) => &def.z_prepass_discard_pipelines[usize::from(two_sided)],
        (false, true) => &def.z_prepass_double_sided_pipeline,
        (false, false) => &def.z_prepass_pipeline,
    }
}

/// The G-buffer pass: the opaque surfaces into albedo, normal, world position, tangent, velocity
/// and emissive.
/// The G-buffer pass: what `draw_items` put into the G-buffer, every one — or where a set's impostors
/// are culled, `step` says which of them: [`CullStep::First`] draws the rest with them, and clears the
/// targets first; [`CullStep::Second`] draws them alone, over what the first drew.
fn gbuffer_pass(
    encoder: &mut wgpu::CommandEncoder,
    renderer: &Renderer,
    def: &gizmo_renderer::deferred::DeferredState,
    (draw_items, uploaded_instances): (&[DrawItem], u32),
    baked: BakedRoute,
    step: Option<CullStep>,
) {
    let load = |clear: wgpu::Color| match step {
        Some(CullStep::Second) => wgpu::LoadOp::Load,
        _ => wgpu::LoadOp::Clear(clear),
    };
    let mut gbuf_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("G-Buffer Pass"),
        color_attachments: &[
            Some(wgpu::RenderPassColorAttachment {
                view: &def.albedo_metallic_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            }),
            Some(wgpu::RenderPassColorAttachment {
                view: &def.normal_roughness_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            }),
            Some(wgpu::RenderPassColorAttachment {
                view: &def.world_position_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    // TRANSPARENT, not BLACK: `.w` is the written flag every reader tests
                    // (`pos_sample.w < 0.5` = no geometry). BLACK's alpha is 1, so every empty
                    // pixel read as a surface at the camera — lit as one, and counted as an
                    // occluder at distance 0 by SSAO.
                    load: load(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            }),
            Some(wgpu::RenderPassColorAttachment {
                view: &def.world_tangent_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            }),
            // RT4: velocity — zero wherever no G-buffer geometry lands (the sky), so the
            // post pass falls back to the camera's own motion there.
            Some(wgpu::RenderPassColorAttachment {
                view: &def.velocity_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            }),
            // RT5: emissive — black where nothing glows.
            Some(wgpu::RenderPassColorAttachment {
                view: &def.emissive_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            }),
        ],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &renderer.depth_texture_view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Load, // Z-Prepass populated this!
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    gbuf_pass.set_bind_group(0, renderer.scene.view_bind_group(), &[]);
    gbuf_pass.set_bind_group(2, &renderer.scene.shadow_bind_group, &[]);
    gbuf_pass.set_bind_group(4, renderer.scene.view_instance_bind_group(), &[]);
    gbuf_pass.set_bind_group(5, &def.motion.bind_group, &[]);
    let mut plan = super::plan::PassPlan::default()
        .with_instances(4, renderer.scene.view_instance_bind_group())
        .with_motion(5, &def.motion.bind_group, &def.motion.still_bind_group);
    let mut bound: Option<(
        Option<gizmo_renderer::custom_material::SurfaceId>,
        bool,
        bool,
        bool,
        Option<gizmo_renderer::components::Impostor>,
    )> = None;
    for item in draw_items {
        if !item.visible_in_camera {
            continue; // ShadowCasting::Only
        }
        if !item.in_gbuffer(baked) || item.is_transparent {
            continue;
        }
        // Its impostors' draw of `step`, where they are culled; the second step draws nothing else.
        let culled = step.and_then(|step| Some((item.culled(baked, uploaded_instances)?, step)));
        if step == Some(CullStep::Second) && culled.is_none() {
            continue;
        }
        let impostor = item.impostor();
        let key = (
            item.surface,
            item.is_double_sided,
            item.baked_lit,
            item.drawn_once,
            impostor,
        );
        if bound != Some(key) {
            let sided = usize::from(item.is_double_sided);
            let pipeline = match (item.surface, impostor) {
                // The engine's G-buffer shader around the game's surface: written as `Pbr` is.
                (Some(id), _) => {
                    let surface = renderer.custom_materials.surface(id);
                    let pipeline = surface.and_then(|s| match item.drawn_once {
                        true => s.gbuffer_once_pipeline(item.is_double_sided),
                        false => s.gbuffer_pipeline(item.is_double_sided),
                    });
                    let Some(pipeline) = pipeline else {
                        continue;
                    };
                    pipeline
                }
                // A set's copies as the round shapes they stand for (`with_impostor`).
                (None, Some(impostor)) => def.gbuffer_impostor_pipeline(impostor),
                // A baked-lit surface, finished by the lighting pass as `baked_lit.wgsl` draws it.
                (None, None) if item.baked_lit => &def.gbuffer_baked_pipelines[sided],
                // Its depth written here, where no prepass laid it (`Material::drawn_once`).
                (None, None) if item.drawn_once => &def.gbuffer_once_pipelines[sided],
                (None, None) if item.is_double_sided => &def.gbuffer_double_sided_pipeline,
                (None, None) => &def.gbuffer_pipeline,
            };
            plan.set_pipeline(pipeline);
            bound = Some(key);
        }
        let skel_bg = item
            .skeleton_bind_group
            .as_ref()
            .unwrap_or(&renderer.scene.dummy_skeleton_bind_group);
        plan.set_bind_group(3, skel_bg.as_ref());
        plan.set_bind_group(1, &item.bind_group);
        // Main pass: camera-visible instances only.
        let instances = item.camera_instance_range(uploaded_instances);
        match impostor {
            Some(_) => item.plan_impostor(&mut plan, instances, culled),
            None => item.plan_draw(&mut plan, instances),
        }
    }
    plan.replay(&mut gbuf_pass, renderer);
}

/// The decal pass: the frame's decals, blended into the G-buffer's albedo.
fn decal_pass(
    encoder: &mut wgpu::CommandEncoder,
    renderer: &Renderer,
    world: &World,
    cam_pos: gizmo_math::Vec3,
) {
    // ── Decal Pass (Blend into G-buffer) ──────────────────────────
    // What to draw comes from the shared collector, so this pass and the editor's forward one
    // cannot disagree about where a decal is — only about which target it lands in.
    let (hidden, _) = super::super::hidden::of_view(
        world,
        renderer.view_camera,
        renderer.capture_detail,
        cam_pos,
    );
    let (decal_uniforms, decal_draws) =
        super::super::decals::collect_decals_but(world, cam_pos, &hidden);
    if let Some(ref decal_state) = renderer.decal {
        if !decal_uniforms.is_empty() {
            renderer.queue.write_buffer(
                &decal_state.uniform_buffer,
                0,
                bytemuck::cast_slice(&decal_uniforms),
            );
        }
    }

    if !decal_draws.is_empty() {
        if let (Some(decal_state), Some(ref def)) = (
            renderer.decal.as_ref().filter(|d| d.enabled),
            &renderer.deferred,
        ) {
            let mut decal_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Decal Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &def.albedo_metallic_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None, // No depth testing needed
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            decal_pass.set_pipeline(&decal_state.pipeline);
            decal_pass.set_bind_group(0, renderer.scene.view_bind_group(), &[]);
            decal_pass.set_bind_group(1, &decal_state.world_pos_bg, &[]);
            decal_pass.set_vertex_buffer(0, decal_state.vertex_buffer.slice(..));

            for (i, bind_group) in decal_draws.iter().enumerate() {
                let offset =
                    (i as wgpu::BufferAddress * gizmo_renderer::decal::DECAL_STRIDE) as u32;
                let bind_group = renderer.material_drawn(bind_group);
                decal_pass.set_bind_group(2, &*bind_group, &[]);
                decal_pass.set_bind_group(3, &decal_state.decal_uniform_bg, &[offset]);
                decal_pass.draw(0..gizmo_renderer::decal::CUBE_VERTICES, 0..1);
            }
        }
    }
}

/// The deferred lighting pass: the G-buffer, lit, into the HDR target.
fn lighting_pass(
    encoder: &mut wgpu::CommandEncoder,
    renderer: &Renderer,
    def: &gizmo_renderer::deferred::DeferredState,
) {
    let mut light_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Deferred Lighting Pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &renderer.post.hdr_texture_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color {
                    r: 0.4,
                    g: 0.6,
                    b: 0.9,
                    a: 1.0,
                }),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    light_pass.set_pipeline(&def.lighting_pipeline);
    light_pass.set_bind_group(0, renderer.scene.view_bind_group(), &[]);
    light_pass.set_bind_group(1, &renderer.scene.shadow_bind_group, &[]);
    let ssao = renderer.ssao.as_ref().filter(|s| s.enabled);
    let gbuffer = ssao.map_or(&def.gbuffer_bind_group, |s| &s.lighting_bind_group);
    light_pass.set_bind_group(2, gbuffer, &[]);
    // Group 3 is always bound because the pipeline layout always declares it; an empty grid
    // is a one-probe buffer of zeros and `gi_sample` returns black for it.
    light_pass.set_bind_group(3, &def.irradiance.bind_group, &[]);
    light_pass.draw(0..3, 0..1);
}
