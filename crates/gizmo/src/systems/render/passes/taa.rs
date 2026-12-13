use super::super::*;

/// TAA's resolve — this frame against its history, into the history's other texture — and the blit of
/// what it made back into the HDR target. Then [`record_debug_lines`], and [`advance_taa`] once the
/// view's last pass that writes the HDR target before the post chain has been recorded.
pub fn record_taa(encoder: &mut wgpu::CommandEncoder, renderer: &Renderer) {
    // ── TAA resolve: blend jittered HDR with clamped history ─────────────────
    if let Some(ref taa) = renderer.taa {
        if taa.enabled {
            let (resolve_bg, output_view) = taa.current_resolve_inputs_output();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("TAA Resolve Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: output_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&taa.resolve_pipeline);
            pass.set_bind_group(0, resolve_bg, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    // ── TAA blit: copy stabilized history output back into HDR texture ───────
    if let Some(ref taa) = renderer.taa {
        if taa.enabled {
            let blit_bg = taa.current_blit_bg();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("TAA Blit Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &renderer.post.hdr_texture_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&taa.blit_pipeline);
            pass.set_bind_group(0, &taa.empty_bg, &[]);
            pass.set_bind_group(1, blit_bg, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

/// The frame's debug lines into the HDR target, when `debug_lines`.
///
/// A capture — a reflection probe's face, a mirror's view — passes `false`: debug lines are an
/// overlay on the camera's picture, not something in the scene, and drawn into a capture they would
/// stay baked into the probe's cube until its next recapture. (Before the draw read the lines
/// without clearing them, the first draw of a frame consumed them, so a capture took the lines and
/// the main view lost them; neither was meant.)
pub fn record_debug_lines(
    encoder: &mut wgpu::CommandEncoder,
    renderer: &mut Renderer,
    world: &World,
    debug_lines: bool,
) {
    // Render Gizmos AFTER TAA to avoid ghosting/washing out dynamic overlays. What the frame's
    // preparation took from the game's `Gizmos` (`GizmoFrame`): the draw reads it and leaves the
    // game's lines alone — ending their frame is `prepare_frame`'s.
    // An editor's view draws the editor's own lines over them (`EditorLines`), and no other view does.
    let frame = world
        .get_resource::<crate::renderer::GizmoFrame>()
        .filter(|_| debug_lines);
    let editor = world
        .get_resource::<crate::renderer::EditorLines>()
        .filter(|_| debug_lines && renderer.draws_editor_furniture);
    let mut joined;
    let lines = match (frame.as_deref(), editor.as_deref()) {
        (Some(frame), None) => Some(frame.gizmos()),
        (None, Some(editor)) => Some(&editor.0),
        (Some(frame), Some(editor)) => {
            // Over the game's, with the editor's depth setting: its selection boxes and icons are
            // drawn on top, and the game's own `depth_test` is the game's, untouched, in every view
            // that is not the editor's.
            joined = frame.gizmos().joined(&editor.0);
            joined.depth_test = editor.0.depth_test;
            Some(&joined)
        }
        (None, None) => None,
    };
    if let Some(gizmos) = lines {
        if let Some(debug_renderer) = &mut renderer.debug_renderer {
            debug_renderer.update(&renderer.device, &renderer.queue, gizmos);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Gizmo Render Pass (Post-TAA)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &renderer.post.hdr_texture_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load, // Keep TAA-stabilized geometry scene
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &renderer.depth_texture_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            debug_renderer.render(
                &mut pass,
                renderer.scene.view_bind_group(),
                gizmos.depth_test,
            );
        }
    }
}

/// Advances TAA's ping-pong and frame counter, after its resolve ([`record_taa`]): what it wrote becomes
/// the history the next frame reads, and the output the post chain reads while it upscales.
pub fn advance_taa(renderer: &mut Renderer) {
    if let Some(ref mut taa) = renderer.taa {
        if taa.enabled {
            taa.advance_frame();
        }
    }
}
