//! What a live [`IrradianceVolume`](crate::renderer::irradiance::IrradianceVolume) has drawn for it each frame:
//! its probes' surroundings and its map of the sun (`gizmo_renderer::live_irradiance`, which lights them).

use super::*;
use crate::renderer::live_irradiance::{LiveWork, VIEW};

/// Draws what the live volumes ask for this frame, each view in a submission of its own.
pub(super) fn refresh(world: &World, renderer: &mut Renderer) {
    if (renderer.irradiance()).is_none_or(|i| i.live_sun_target().is_none()) {
        return;
    }
    let camera = crate::renderer::components::active_camera(world);
    let eye = camera_world_position(world, camera);
    let lights = shared::sun_of(world, eye);
    let queue = renderer.queue.clone();
    let Some(irradiance) = renderer.irradiance_mut() else {
        return;
    };
    let LiveWork { captures, sun, .. } = irradiance.begin_live_frame(&queue, eye, lights);
    if captures.is_empty() && sun.is_none() {
        return;
    }
    let taa = renderer.taa.take();
    let ssgi = renderer.ssgi.take();
    let history = renderer.previous_view_proj.take();
    if let (Some(view_proj), Some(along)) = (sun, lights) {
        draw_sun(world, renderer, view_proj, along);
    }
    if !captures.is_empty() {
        renderer.with_view_targets((VIEW, VIEW), |renderer| {
            let size = renderer.depth_texture_view.texture().size();
            let device = renderer.device.clone();
            if let Some(irradiance) = renderer.irradiance_mut() {
                irradiance.begin_live_faces(&device, size);
            }
            for capture in &captures {
                for face in capture.faces() {
                    let (forward, up) = crate::renderer::reflection::face_basis(face);
                    let view = fixed(capture.position, forward, up, None, Shows::Surfaces);
                    let mut encoder = draw(world, renderer, view);
                    if let Some(def) = renderer.deferred.as_mut() {
                        def.record_live_face(&device, &queue, &mut encoder, capture, face);
                    }
                    queue.submit(std::iter::once(encoder.finish()));
                }
            }
            if let Some(irradiance) = renderer.irradiance_mut() {
                irradiance.end_live_faces();
            }
        });
    }
    renderer.taa = taa;
    renderer.ssgi = ssgi;
    renderer.previous_view_proj = history;
    renderer.skip_sky = false;
}

/// The volumes' map of the sun, at the frame's own size for what its height decides: which level a mesh is drawn by.
fn draw_sun(world: &World, renderer: &mut Renderer, view_proj: Mat4, along: Vec3) {
    let middle = view_proj.inverse().project_point3(Vec3::new(0.0, 0.0, 0.0));
    let up = match along.y.abs() > 0.99 {
        true => Vec3::X,
        false => Vec3::Y,
    };
    let view = Mat4::look_at_rh(middle, middle + along, up);
    let projection = view_proj * view.inverse();
    let view = fixed(middle, along, up, Some(projection), Shows::Sun);
    let encoder = draw(world, renderer, view);
    renderer.queue.submit(std::iter::once(encoder.finish()));
}

fn fixed(
    position: Vec3,
    forward: Vec3,
    up: Vec3,
    projection: Option<Mat4>,
    shows: Shows,
) -> FixedView {
    FixedView {
        position,
        forward,
        up,
        near: 0.05,
        far: 1000.0,
        projection: projection.map(|p| (p, std::f32::consts::FRAC_PI_2)),
        aspect: 1.0,
        shows,
        floor: None,
    }
}

fn draw(world: &World, renderer: &mut Renderer, view: FixedView) -> wgpu::CommandEncoder {
    let mut encoder = renderer
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("live_irradiance"),
        });
    // Nothing is written through it: these views stop at the G-buffer.
    let hdr = renderer.post.hdr_texture_view.clone();
    draw_camera_view(
        world,
        &mut encoder,
        &hdr,
        renderer,
        None,
        false,
        None,
        false,
        Some(view),
    );
    encoder
}
