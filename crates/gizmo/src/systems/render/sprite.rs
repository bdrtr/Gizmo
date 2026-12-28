//! The world-reading half of sprites, shared by both draw paths.
//!
//! In the facade for the reason [`super::text`] is: [`Sprite`] and the
//! [`SpriteRenderer`](gizmo_renderer::sprite::SpriteRenderer) live in `gizmo-renderer`, and
//! `GlobalTransform` — where a world sprite *is* — lives in `gizmo-physics-core`. Being `pub` is
//! the point: `gizmo-studio` calls this rather than keeping a copy, so the editor viewport and the
//! game cannot disagree about where a sprite sits or which one is in front.

use gizmo_core::Entity;
use gizmo_math::{Mat4, Vec2};

use crate::core::World;
use crate::renderer::components::{Sprite, Tilemap};
use crate::renderer::Renderer;

/// Places, sorts and draws this frame's [`Sprite`]s.
///
/// `view_proj` must be the **unjittered** view-projection: sprites are drawn after TAA, so the
/// jittered matrix the scene uniforms carry would make them shimmer — see `gizmo_renderer::sprite`.
///
/// World sprites are drawn here, after TAA and before [`record_text`](super::record_text), into
/// the HDR target against the main depth buffer: a sprite behind a wall is hidden by it. Screen
/// sprites are only queued here; `Renderer::run_post_processing` draws them onto the final image
/// after tone mapping, under screen text, so a HUD keeps its authored colours.
///
/// [`Tilemap`]s are queued here too, one world sprite per tile, so a map sorts on its layer and
/// batches into one draw call per run like any other sprites of one image.
///
/// An entity hidden by `IsHidden` — on itself or on an ancestor — is skipped, exactly as a mesh
/// is. A world sprite with no `GlobalTransform` is skipped too: at the origin it would look placed
/// and be wrong.
///
/// # What a `Node` on the same entity does
///
/// A screen sprite beside a `gizmo-ui` [`Node`](crate::ui::Node) is the node's **image**, as a
/// `Text` there is its label: it fills the box inside the node's padding and border, whatever
/// position and size it authored, and is not drawn while the node is hidden (`Node::visible`). An
/// icon on a button, a portrait in a panel, a minimap — laid out with the rest of the UI, the size
/// the layout gives it. Its anchor still says which point of the quad is that box's matching point,
/// so the default centre and a top-left anchor both fill the box exactly. It is painted in its
/// node's layer (`ZIndex`), over that layer's backgrounds and under its labels
/// ([`TextRenderer::set_layer`]), so an icon sits on its button and under the button's hotkey letter
/// however high the button's panel is raised; and it fades with the node's `UiTransform` opacity. A
/// screen sprite on no node is in layer 0.
///
/// [`TextRenderer::set_layer`]: gizmo_renderer::text::TextRenderer::set_layer
pub fn record_sprites(
    encoder: &mut wgpu::CommandEncoder,
    renderer: &mut Renderer,
    world: &World,
    view_proj: Mat4,
) {
    let sprites = world.query::<&Sprite>();
    let tilemaps = world.query::<&Tilemap>();
    if sprites.is_empty() && tilemaps.is_empty() {
        if let Some(s) = renderer.sprites.as_mut() {
            // Last frame's runs must not survive into a frame that has none.
            s.begin_frame();
        }
        return;
    }
    let hidden =
        super::hidden::collect_hidden(world, &world.query::<&gizmo_core::component::Children>());
    let transforms = world.query::<&crate::prelude::GlobalTransform>();
    let screen = Vec2::new(renderer.config.width as f32, renderer.config.height as f32);

    let ambient = world
        .get_resource::<gizmo_renderer::sprite::SpriteAmbient>()
        .map_or(gizmo_math::Vec3::ONE, |a| a.0);
    // The occluders that shade lit sprites, placed in the world; the first that do not fit cast nothing.
    let mut occluders = gizmo_renderer::sprite::OccluderEdges::default();
    let mut dropped = 0;
    for (entity, occluder) in world
        .query::<(Entity, &crate::renderer::components::LightOccluder2D)>()
        .iter()
    {
        if hidden.contains(&entity) {
            continue;
        }
        let Some(t) = transforms.get(entity) else {
            continue;
        };
        if !occluders.add(&occluder.world_edges(t.matrix), occluder.closed) {
            dropped += 1;
        }
    }
    if dropped > 0 {
        tracing::debug!(
            dropped,
            "[Sprites] occluders past the frame's limit cast no shadow"
        );
    }
    let Renderer {
        sprites: pass_state,
        queue,
        device,
        post,
        depth_texture_view,
        scene,
        ..
    } = renderer;
    let Some(state) = pass_state.as_mut() else {
        return;
    };
    // Lit sprites read this view's lights — its scene uniforms, written before this pass.
    state.set_lighting(
        device,
        queue,
        scene.view_uniform_buffer(),
        ambient,
        &occluders,
    );

    state.begin_frame();
    let lookups = super::text::TextLookups::new(world);
    for (entity, sprite) in world.query::<(Entity, &Sprite)>().iter() {
        if hidden.contains(&entity) {
            continue;
        }
        if let Some((at, size)) = ui_image_box(world, entity, sprite) {
            if size.x > 0.0 && size.y > 0.0 {
                let mut placed = sprite.clone();
                placed.size = size;
                placed.space = crate::renderer::components::SpriteSpace::Screen {
                    position: at + size * placed.anchor,
                };
                // In its node's layer, and faded with it, as the node's label is.
                placed.color.w *= lookups.opacity(entity);
                state.set_overlay_layer(lookups.layer(entity));
                // Cut to the node that clips it — a scrolled list, a rounded box (`overflow: hidden`).
                state.set_clip(lookups.clip_shape(entity));
                state.queue(&placed, Mat4::IDENTITY, view_proj, screen);
                state.set_clip(None);
                state.set_overlay_layer(0);
            }
            continue;
        }
        let model = if sprite.space.needs_world_transform() {
            let Some(t) = transforms.get(entity) else {
                continue;
            };
            t.matrix
        } else {
            // A screen sprite on no node keeps its own `ZIndex` too, as a screen `Text` does: a window
            // drawn with sprites over the HUD's labels covers them.
            state.set_overlay_layer(lookups.layer(entity));
            Mat4::IDENTITY
        };
        state.queue(sprite, model, view_proj, screen);
        state.set_overlay_layer(0);
    }
    // A tilemap is a run of world sprites sharing one image: queued here, it is sorted and
    // batched with them, so a whole map is one draw call on both draw paths.
    for (entity, map) in world.query::<(Entity, &Tilemap)>().iter() {
        if hidden.contains(&entity) {
            continue;
        }
        let Some(t) = transforms.get(entity) else {
            continue;
        };
        // Only the cells this camera can see: a level far larger than the screen costs what is
        // on screen. Conservative — a view that cannot bound the map gets all of it.
        let cells = map.visible_cells(view_proj * t.matrix);
        for (offset, tile) in map.tile_sprites_in(cells) {
            let model = t.matrix * Mat4::from_translation(offset.extend(0.0));
            state.queue(&tile, model, view_proj, screen);
        }
    }
    state.upload(device, queue);
    // Screen sprites are drawn later, onto the final image, by the overlay in
    // `Renderer::run_post_processing`. This pass is only for world sprites.
    if state.queued().0 == 0 {
        return;
    }

    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Sprite Pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &post.hdr_texture_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: depth_texture_view,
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
    state.render(&mut pass);
}

/// The box a screen sprite on a UI node fills — the node's content box — or `None` when it is not
/// on a node (or is a world sprite, which a node does not place). A hidden node gives an empty box.
#[cfg(feature = "ui")]
fn ui_image_box(world: &World, entity: Entity, sprite: &Sprite) -> Option<(Vec2, Vec2)> {
    if sprite.space.needs_world_transform() {
        return None;
    }
    let node = world.query::<&crate::ui::Node>().get(entity).copied()?;
    if !node.visible {
        return Some((Vec2::ZERO, Vec2::ZERO));
    }
    Some((node.content_position(), node.content_size()))
}

#[cfg(not(feature = "ui"))]
fn ui_image_box(_world: &World, _entity: Entity, _sprite: &Sprite) -> Option<(Vec2, Vec2)> {
    None
}
