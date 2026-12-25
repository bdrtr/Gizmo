// `Renderer::sky` behind the scene (`Sky::background`): a fullscreen triangle at the far plane, so it
// lands only where nothing was drawn — the sky that lights and is reflected, seen. With the sun's disc
// when the scene has a sun.
#import gizmo::common::{SceneUniforms, scene_environment}
#ifdef CLOUD_CUBES
#import gizmo::common::{clouds_over}
#endif

@group(0) @binding(0) var<uniform> scene: SceneUniforms;
#ifdef CLOUD_CUBES
// The clouds (`gizmo_renderer::clouds`), and the sampler they are read with.
@group(0) @binding(4) var s_clouds: sampler;
@group(0) @binding(5) var t_clouds: texture_cube_array<f32>;
#endif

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
    // The pixel's line of sight: the direction the view-projection puts at this x and y, turned to look
    // the way the camera does. Solved from its rows, x, y and w, without their translation. Not from
    // the camera to the far plane: a mirror's capture is drawn through an oblique near plane
    // (`planar::oblique_projection`), under which the far plane is somewhere else altogether — the
    // capture's sky came out as the ground's colour, and the water that reflected by it dark and flat.
    // Nor, as until 2026-12-25, through two points of the line by `inv_view_proj`: they lie centimetres
    // before a camera which may be a kilometre from the origin, and in 32 bits the sky then stood a
    // pixel or two aside, by another amount under each frame's jitter — it shook
    // (`the_sky_stands_still_far_from_the_origin`).
    let m = scene.view_proj;
    let right = vec3<f32>(m[0].x, m[1].x, m[2].x);
    let up = vec3<f32>(m[0].y, m[1].y, m[2].y);
    let depth = vec3<f32>(m[0].w, m[1].w, m[2].w);
    var dir = normalize(in.ndc.x * cross(up, depth) + in.ndc.y * cross(depth, right) + cross(right, up));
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
#ifdef CLOUD_CUBES
    // (Over the disc: a cloud before the sun hides it.)
    colour = clouds_over(colour, dir, 0.0, t_clouds, s_clouds, scene.cloud_moved, scene.cloud_state, scene.sky_zenith.a,
        vec2<f32>(scene.sky_horizon.w, scene.sky_ground.w));
#endif
    return vec4<f32>(colour, 1.0);
}
