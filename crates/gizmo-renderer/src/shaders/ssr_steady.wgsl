// Holds the reflections steady from frame to frame (`SsrState::steady`): what the march and the glossy
// resolve made of this frame, blended into what they made of the frames before.
//
// TAA cannot do this for them. It finds a pixel's past by its surface's motion, and what a floor shows does
// not move with the floor: a lamp in it slides along as the camera walks. Its history was so another part of
// the floor's, clipped to this frame's few samples every frame, and a lamp one ray finds and the next misses
// blinked for as long as the camera moved.
//
// A flat mirror's image stands still behind it, as far past the surface as the thing is before it. So the
// pixel's past is where that image was on screen: the point `distance + travelled` along the view ray.

#import gizmo::common::{decode_octahedral}

struct Steady {
    // This frame's clip space → world, without TAA's jitter: a still camera then reads its history at the
    // texel itself and never resamples it.
    inv_view_proj: mat4x4<f32>,
    last_view_proj: mat4x4<f32>,
    last_inv_view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    last_camera: vec4<f32>,   // w = 1 while there is a history
    share: vec4<f32>,         // x = how much of this frame goes in
};

@group(0) @binding(0) var t_now: texture_2d<f32>;       // rgb = the reflection, a = the lobe's width
@group(0) @binding(1) var t_geometry: texture_2d<f32>;  // x = distance, yz = folded normal
@group(0) @binding(2) var t_hits: texture_2d<f32>;      // x = how far the ray went, y = how bright what it found is
@group(0) @binding(3) var t_history: texture_2d<f32>;   // rgb = this pass's last, a = the surface's distance then
@group(0) @binding(4) var s_linear: sampler;
@group(0) @binding(5) var<uniform> steady: Steady;

// How many of its neighbourhood's spreads the history may lie from the mean, and that share of its brightness.
const SPREADS: f32 = 3.0;
const SLACK: f32 = 0.25;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    var pos = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4(pos[vi], 0.0, 1.0);
}

// A reflection may be negative (`ssr.wgsl`): the sign is kept.
fn compress(c: vec3<f32>) -> vec3<f32> {
    return c / (1.0 + max(abs(c.r), max(abs(c.g), abs(c.b))));
}
fn expand(c: vec3<f32>) -> vec3<f32> {
    return c / max(1.0 - max(abs(c.r), max(abs(c.g), abs(c.b))), 1e-3);
}

fn ray_through(uv: vec2<f32>, inv_view_proj: mat4x4<f32>, eye: vec3<f32>) -> vec3<f32> {
    let p = inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.5, 1.0);
    return normalize(p.xyz / p.w - eye);
}

@fragment
fn fs_main(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let here = vec2<i32>(frag_coord.xy);
    let dim = vec2<f32>(textureDimensions(t_now));
    let last = vec2<i32>(dim) - vec2<i32>(1);
    let now = textureLoad(t_now, here, 0);
    let geometry = textureLoad(t_geometry, here, 0);
    let distance = geometry.x;
    if (distance <= 0.0 || now.a <= 0.0) {
        return vec4<f32>(now.rgb, 0.0);
    }

    // How far off what shows here is: the rays about the pixel, as wide as its lobe, each counted by how
    // bright what it found is — of a lamp and the dark wall behind it, it is the lamp that is seen to move.
    let reach = clamp(now.a * 0.25, 1.0, 8.0);
    var travelled = 0.0;
    var counted = 0.0;
    var mean = vec3<f32>(0.0);
    var square = vec3<f32>(0.0);
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let step = vec2<f32>(f32(dx), f32(dy));
            let hit = textureLoad(t_hits, clamp(here + vec2<i32>(round(step * reach)), vec2<i32>(0), last), 0);
            let w = hit.y + 0.01;
            travelled += min(hit.x, 1000.0) * w;
            counted += w;
            let c = compress(textureLoad(t_now, clamp(here + vec2<i32>(dx, dy) * 2, vec2<i32>(0), last), 0).rgb);
            mean += c / 9.0;
            square += c * c / 9.0;
        }
    }
    travelled /= counted;
    if (steady.last_camera.w < 0.5) {
        return vec4<f32>(now.rgb, distance);
    }

    let uv = frag_coord.xy / dim;
    let eye = steady.camera.xyz;
    let ray = ray_through(uv, steady.inv_view_proj, eye);
    let was = steady.last_view_proj * vec4<f32>(eye + ray * (distance + travelled), 1.0);
    if (was.w <= 0.0) {
        return vec4<f32>(now.rgb, distance);
    }
    let was_uv = vec2<f32>(was.x / was.w * 0.5 + 0.5, 0.5 - was.y / was.w * 0.5);
    if (any(was_uv < vec2<f32>(0.0)) || any(was_uv > vec2<f32>(1.0))) {
        return vec4<f32>(now.rgb, distance);
    }
    let history = textureSampleLevel(t_history, s_linear, was_uv, 0.0);
    // The image was seen there in the same mirror: the surface there then lies in this one's plane.
    let normal = decode_octahedral(geometry.yz);
    let then = steady.last_camera.xyz + ray_through(was_uv, steady.last_inv_view_proj, steady.last_camera.xyz) * history.a;
    if (history.a <= 0.0 || abs(dot(then - (eye + ray * distance), normal)) > 0.02 * distance + 0.03) {
        return vec4<f32>(now.rgb, distance);
    }
    let spread = sqrt(max(square - mean * mean, vec3<f32>(0.0))) * SPREADS + abs(mean) * SLACK + 0.01;
    let kept = clamp(compress(history.rgb), mean - spread, mean + spread);
    return vec4<f32>(expand(mix(kept, compress(now.rgb), steady.share.x)), distance);
}
