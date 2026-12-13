// Frame generation: the last drawn frame moved on by `ahead` of its motion (`frame_generation.rs`).

struct WarpParams {
    // Where this frame's clip space was last frame: the sky's motion.
    reproject: mat4x4<f32>,
    // How far ahead, in frames.
    ahead: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
};

@group(0) @binding(0) var t_color: texture_2d<f32>;      // the kept picture, before the interface
@group(0) @binding(1) var s_color: sampler;              // bilinear, clamped
@group(0) @binding(2) var t_velocity: texture_2d<f32>;   // screen UV, now − before (`gbuffer.wgsl`)
@group(0) @binding(3) var t_depth: texture_depth_2d;
@group(0) @binding(4) var<uniform> params: WarpParams;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    var p = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4(p[vi], 0.0, 1.0);
}

// How far the content at `uv` moved on screen last frame, in UV: the G-buffer's velocity on a surface,
// the camera's reprojection on the sky.
fn motion(uv: vec2<f32>) -> vec2<f32> {
    let depth_dims = vec2<f32>(textureDimensions(t_depth));
    let d = vec2<i32>(clamp(uv * depth_dims, vec2<f32>(0.0), depth_dims - 1.0));
    let depth = textureLoad(t_depth, d, 0);
    if (depth < 1.0) {
        let dims = vec2<f32>(textureDimensions(t_velocity));
        let p = vec2<i32>(clamp(uv * dims, vec2<f32>(0.0), dims - 1.0));
        return textureLoad(t_velocity, p, 0).xy;
    }
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let before = params.reproject * vec4<f32>(ndc, depth, 1.0);
    if (before.w <= 1e-6) {
        return vec2<f32>(0.0);
    }
    return (ndc - before.xy / before.w) * vec2<f32>(0.5, -0.5);
}

@fragment
fn fs_warp(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = frag_coord.xy / vec2<f32>(textureDimensions(t_color));
    // The place whose content moves here: q + ahead · motion(q) = uv. Back along the motion here, then
    // corrected twice by the motion where that lands.
    var q = uv - params.ahead * motion(uv);
    q = uv - params.ahead * motion(q);
    q = uv - params.ahead * motion(q);
    return textureSampleLevel(t_color, s_color, q, 0.0);
}
