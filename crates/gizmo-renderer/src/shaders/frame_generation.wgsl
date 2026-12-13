// Frame generation (`frame_generation.rs`): what a drawn frame keeps of its motion (`fs_pack`), the
// frame ahead of it (`fs_ahead`), and the frame between it and the one before (`fs_between`).

// ---- Keeping a frame's motion -----------------------------------------------------------------

struct PackParams {
    // Where this frame's clip space was last frame: the sky's motion, which the G-buffer has none of.
    reproject: mat4x4<f32>,
};

@group(0) @binding(0) var p_velocity: texture_2d<f32>;   // screen UV, now − before (`gbuffer.wgsl`)
@group(0) @binding(1) var p_depth: texture_depth_2d;
@group(0) @binding(2) var<uniform> pack: PackParams;

struct Packed {
    @location(0) motion: vec4<f32>,
    @location(1) depth: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    var p = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4(p[vi], 0.0, 1.0);
}

// The motion of each scene pixel — the G-buffer's velocity on a surface, the camera's reprojection
// on the sky — and its depth, copied out of the G-buffer the next frame writes over.
@fragment
fn fs_pack(@builtin(position) frag_coord: vec4<f32>) -> Packed {
    let dims = vec2<f32>(textureDimensions(p_depth));
    let uv = frag_coord.xy / dims;
    let depth = textureLoad(p_depth, vec2<i32>(frag_coord.xy), 0);
    var motion = vec2<f32>(0.0);
    if (depth < 1.0) {
        let v_dims = vec2<f32>(textureDimensions(p_velocity));
        let v = vec2<i32>(clamp(uv * v_dims, vec2<f32>(0.0), v_dims - 1.0));
        motion = textureLoad(p_velocity, v, 0).xy;
    } else {
        let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
        let before = pack.reproject * vec4<f32>(ndc, depth, 1.0);
        if (before.w > 1e-6) {
            motion = (ndc - before.xy / before.w) * vec2<f32>(0.5, -0.5);
        }
    }
    var out: Packed;
    out.motion = vec4<f32>(motion, 0.0, 0.0);
    out.depth = vec4<f32>(depth, 0.0, 0.0, 0.0);
    return out;
}

// ---- Making a frame -------------------------------------------------------------------------------

struct WarpParams {
    // Ahead: how far past the last frame, in frames. Between: how far from the frame before to the
    // last one.
    t: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
};

@group(0) @binding(0) var t_color: texture_2d<f32>;      // the last frame's picture, before the UI
@group(0) @binding(1) var s_color: sampler;              // bilinear, clamped
@group(0) @binding(2) var t_motion: texture_2d<f32>;     // its motion (`fs_pack`)
@group(0) @binding(3) var t_depth: texture_2d<f32>;      // its depth
@group(0) @binding(4) var<uniform> params: WarpParams;
@group(0) @binding(5) var t_color_before: texture_2d<f32>;  // the frame before's, for `fs_between`
@group(0) @binding(6) var t_motion_before: texture_2d<f32>;
@group(0) @binding(7) var t_depth_before: texture_2d<f32>;

fn texel(t: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    let dims = vec2<f32>(textureDimensions(t));
    return textureLoad(t, vec2<i32>(clamp(uv * dims, vec2<f32>(0.0), dims - 1.0)), 0);
}

@fragment
fn fs_ahead(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = frag_coord.xy / vec2<f32>(textureDimensions(t_color));
    // The place whose content moves here: q + t · motion(q) = uv. Back along the motion here, then
    // corrected twice by the motion where that lands.
    var q = uv - params.t * texel(t_motion, uv).xy;
    q = uv - params.t * texel(t_motion, q).xy;
    q = uv - params.t * texel(t_motion, q).xy;
    return textureSampleLevel(t_color, s_color, q, 0.0);
}

// The frame `t` of the way from the frame before to the last one. Two places may hold what is here:
// in the last frame, the point its motion brought through here (`q − (1 − t) · motion(q) = uv`); in
// the frame before, the point its motion — the one it came with, carried on — takes through here
// (`r + t · motion_before(r) = uv`). Each is found by going along the motion three times and kept
// only if it does lead here; of two, the nearer is in front, and two at one depth are one surface,
// blended by how far along the gap is. What moved out from behind something is in only one of them.
@fragment
fn fs_between(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let dims = vec2<f32>(textureDimensions(t_color));
    let uv = frag_coord.xy / dims;
    let back = 1.0 - params.t;
    var q = uv + back * texel(t_motion, uv).xy;
    q = uv + back * texel(t_motion, q).xy;
    q = uv + back * texel(t_motion, q).xy;
    var r = uv - params.t * texel(t_motion_before, uv).xy;
    r = uv - params.t * texel(t_motion_before, r).xy;
    r = uv - params.t * texel(t_motion_before, r).xy;
    // Within a pixel and a half of here.
    let reach = 1.5 / dims;
    let q_lands = all(abs(q - back * texel(t_motion, q).xy - uv) <= reach)
        && all(q >= vec2<f32>(0.0)) && all(q <= vec2<f32>(1.0));
    let r_lands = all(abs(r + params.t * texel(t_motion_before, r).xy - uv) <= reach)
        && all(r >= vec2<f32>(0.0)) && all(r <= vec2<f32>(1.0));
    let last = textureSampleLevel(t_color, s_color, q, 0.0);
    let before = textureSampleLevel(t_color_before, s_color, r, 0.0);
    if (q_lands && r_lands) {
        let dq = texel(t_depth, q).x;
        let dr = texel(t_depth_before, r).x;
        // One surface: the depths within a hundredth of what is left to the far plane.
        let same = abs(dq - dr) <= 0.01 * (1.0 - min(dq, dr)) + 1e-6;
        if (same) {
            return mix(before, last, params.t);
        }
        return select(before, last, dq < dr);
    }
    if (r_lands) {
        return before;
    }
    // The last frame's, whether it lands or not: it is the one that is true when neither does.
    return last;
}
