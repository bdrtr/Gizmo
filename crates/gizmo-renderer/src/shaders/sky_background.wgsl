// `Renderer::sky` behind the scene (`Sky::background`): a fullscreen triangle at the far plane, so it
// lands only where nothing was drawn — the sky that lights and is reflected, seen. With the sun's disc
// when the scene has a sun.
#import gizmo::common::{SceneUniforms, scene_environment}

@group(0) @binding(0) var<uniform> scene: SceneUniforms;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    let ndc = uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    var out: VertexOut;
    out.position = vec4<f32>(ndc, 1.0, 1.0);
    out.ndc = ndc;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // The pixel's line of sight: through two points of it, turned to look the way the camera does.
    // Not from the camera to the far plane: a mirror's capture is drawn through an oblique near plane
    // (`planar::oblique_projection`), under which the far plane is somewhere else altogether — the
    // capture's sky came out as the ground's colour, and the water that reflected by it dark and flat.
    let near_point = scene.inv_view_proj * vec4<f32>(in.ndc, 0.25, 1.0);
    let far_point = scene.inv_view_proj * vec4<f32>(in.ndc, 0.75, 1.0);
    var dir = normalize(far_point.xyz / far_point.w - near_point.xyz / near_point.w);
    if (dot(dir, scene.camera_forward.xyz) < 0.0) {
        dir = -dir;
    }
    var colour = scene_environment(
        dir, 0.0, scene.sky_zenith, scene.sky_horizon.rgb, scene.sky_ground.rgb, scene.environment_preset,
        scene.environment_preset_b, scene.environment_blend_t, scene.sun_direction,
    );
    // The disc: half a degree across, its edge a little soft, in the sun's own colour (which the game
    // sets, reddened as it likes) and bright enough to bloom. Not under the horizon.
    let to_sun = normalize(-scene.sun_direction.xyz);
    let toward = dot(dir, to_sun);
    let disc = smoothstep(0.99990, 0.99996, toward) * scene.sun_direction.w * smoothstep(-0.01, 0.01, dir.y);
    colour += scene.sun_color.rgb * scene.sun_color.w * disc * 12.0;
    return vec4<f32>(colour, 1.0);
}
