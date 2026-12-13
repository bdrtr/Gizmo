// Temporal Anti-Aliasing
//
// Two entry points:
//   fs_resolve — blend jittered current frame with clamped history → taa output
//   fs_blit    — copy taa output → hdr texture (so post-process is unchanged)

struct TaaParams {
    jitter:         vec2<f32>,   // current frame subpixel offset (NDC)
    alpha:          f32,         // 1 = no history to keep (first frame, after a reset)
    _pad:           f32,
};

@group(0) @binding(0) var<uniform> params:     TaaParams;
@group(0) @binding(1) var t_current:  texture_2d<f32>;  // jittered current HDR frame
@group(0) @binding(2) var t_history:  texture_2d<f32>;  // previous TAA output
@group(0) @binding(3) var t_position_rel_camera: texture_2d<f32>;  // world-position G-buffer
@group(0) @binding(4) var s_linear:   sampler;          // bilinear — for history
@group(0) @binding(5) var s_nearest:  sampler;          // nearest — for current / position
// Where each pixel's surface was last frame, in screen UV: now − before, camera and object motion
// together (`gbuffer.wgsl`, `crate::motion`).
@group(0) @binding(6) var t_velocity: texture_2d<f32>;

// Shared fullscreen-triangle vertex shader
@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    var p = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4(p[vi], 0.0, 1.0);
}

// ── Resolve pass ──────────────────────────────────────────────────────────────
@fragment
fn fs_resolve(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let dims     = vec2<f32>(textureDimensions(t_current));
    let iuv      = vec2<i32>(i32(frag_coord.x), i32(frag_coord.y));
    let uv       = frag_coord.xy / dims;

    // ── This frame, un-jittered: each pixel rebuilt from the 3×3 around it ────────
    // The jittered projection moved the picture by +jitter in NDC (half that in UV, y flipped), so the
    // texel at q holds what belongs at q − jitter. Read at uv + jitter through the bilinear sampler —
    // as it was until 2026-12-13 — the frame was blended half a pixel each way every frame, and a scene
    // under TAA kept 82 % of its detail still and 67 % sliding (`taa_keeps_a_panning_scene_sharp`).
    // Each neighbour's sample is instead weighed by how far the place it holds is from this pixel's
    // centre (a Gaussian close to Blackman-Harris, as Karis 2014), in the space the resolve filters in
    // (`compress`, below). The same 3×3 gives the neighbourhood the history is clipped to.
    let last = vec2<i32>(textureDimensions(t_current)) - vec2<i32>(1);
    let jitter_px = params.jitter * vec2<f32>(0.5, -0.5) * dims;
    var filtered = vec3<f32>(0.0);
    var filtered_a = 0.0;
    var weights = 0.0;
    var m1 = vec3<f32>(0.0);
    var m2 = vec3<f32>(0.0);
    // The alpha — the fog of war's weight (`with_fog_weight`), which the composite reads after this — is
    // resolved as the colour is, so that the edge between a surface the fog darkens and one it leaves alone
    // does not flicker with the jitter.
    var c_min = vec4<f32>(1e30);
    var c_max = vec4<f32>(-1e30);
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            // Clamped: a load past the edge reads zero, which would keep black in range here.
            let s = textureLoad(t_current, clamp(iuv + vec2(dx, dy), vec2<i32>(0), last), 0);
            let n = vec4<f32>(compress(s.rgb), s.a);
            let d = vec2<f32>(f32(dx), f32(dy)) - jitter_px;
            let w = exp(-2.29 * dot(d, d));
            filtered += n.rgb * w;
            filtered_a += n.a * w;
            weights += w;
            m1 += n.rgb;
            m2 += n.rgb * n.rgb;
            c_min = min(c_min, n);
            c_max = max(c_max, n);
        }
    }
    let current = filtered / weights;
    let current_a = filtered_a / weights;

    // ── Reproject: where this pixel's surface was last frame ──────────────────
    // The velocity is that of the surface the jittered raster found here, between two unjittered
    // projections of it; the jitter offsets of "where it is" and "where it was" cancel, so the history
    // is read at uv − velocity. It reprojected through the previous view-projection alone until
    // 2026-11-14, which knows the camera's motion and not an object's: a piece sliding across the
    // chess board left a dark ghost where it had been (`taa_does_not_trail_a_moving_object`).
    //
    // The velocity is the nearest surface's in the 3×3 around this pixel: where a moving object has
    // just uncovered the floor, the floor pixel takes the object's motion and reads its history from
    // behind where the object came from — the floor — instead of from its own place, which last frame
    // was the object (a bright band trailing a moving piece).
    var history_uv = uv; // fallback: no surface here or around (the sky)
    var nearest = 1e30;
    for (var vy = -1; vy <= 1; vy++) {
        for (var vx = -1; vx <= 1; vx++) {
            let at = clamp(iuv + vec2(vx, vy), vec2<i32>(0), last);
            let p = textureLoad(t_position_rel_camera, at, 0);
            let d = dot(p.xyz, p.xyz);
            if (abs(p.w) >= 0.5 && d < nearest) {
                nearest = d;
                history_uv = uv - textureLoad(t_velocity, at, 0).xy;
            }
        }
    }

    // ── Sample history ────────────────────────────────────────────────────────
    // Through a Catmull-Rom filter: a moving camera reads the history between pixels every frame, and
    // the bilinear read it had until 2026-12-13 blurred it a little each time, the blur adding up.
    let history_sample = sample_catmull_rom(history_uv, dims);
    var history = compress(max(history_sample.rgb, vec3<f32>(0.0)));

    // ── Clip the history to the neighbourhood (prevents ghosting) ──────────────
    // Clamped and blended with each colour over one plus its brightness (Karis 2014, `compress`), and
    // expanded back after: in linear light a lamp a pixel wide, many times brighter than what surrounds
    // it, which the jitter puts in one frame and leaves out of the next, swung the box from wall to lamp
    // and back, and the history with it — a frame without the lamp took its history down — so small
    // bright lights blinked as the camera moved (`nfsu2-gizmo`'s night city, MOTOR-NOTLARI #27;
    // `taa_holds_small_bright_lights_steady_under_a_moving_camera`).
    //
    // The box is the neighbourhood's spread about its mean, within its least and most (variance
    // clipping, Salvi 2016), and a history outside it is moved toward the box's centre until it is in
    // (Playdead 2016) rather than clamped channel by channel, which shifts its hue.
    let mean = m1 / 9.0;
    let spread = sqrt(max(m2 / 9.0 - mean * mean, vec3<f32>(0.0)));
    let lo = max(c_min.rgb, mean - CLIP_GAMMA * spread);
    let hi = min(c_max.rgb, mean + CLIP_GAMMA * spread);
    history = clip_to_box(history, lo, hi);
    let history_alpha = clamp(history_sample.a, c_min.a, c_max.a);

    // ── Temporal blend ────────────────────────────────────────────────────────
    // How much of this frame goes in follows how far the point moved: a still pixel keeps more of its
    // history (1/20), so the jitter cycle's edge samples average out instead of showing through as a
    // shimmer (at 1/10 an edge kept about an eighth of the cycle's swing); a moving one takes up to
    // 1/5, so it does not trail. `params.alpha` is 1 when there is no history to keep.
    let moved = length((history_uv - uv) * dims);
    let weight = select(mix(0.05, 0.2, clamp(moved * 0.5, 0.0, 1.0)), 1.0, params.alpha >= 1.0);
    let resolved = expand(mix(history, current, weight));
    return vec4(resolved, mix(history_alpha, current_a, weight));
}

// How many of the neighbourhood's spreads about its mean the history may lie from it.
const CLIP_GAMMA: f32 = 1.25;

// `p` moved toward the middle of the box `lo`–`hi` until it is inside it; itself when it is.
fn clip_to_box(p: vec3<f32>, lo: vec3<f32>, hi: vec3<f32>) -> vec3<f32> {
    let centre = 0.5 * (hi + lo);
    let half_size = 0.5 * (hi - lo) + vec3<f32>(1e-5);
    let v = p - centre;
    let a = abs(v / half_size);
    let most = max(a.x, max(a.y, a.z));
    return select(p, centre + v / most, most > 1.0);
}

// The history at `uv` through a Catmull-Rom filter, in five bilinear reads (the corners left out,
// their weights tiny): sharp where a bilinear read is soft.
fn sample_catmull_rom(uv: vec2<f32>, dims: vec2<f32>) -> vec4<f32> {
    let at = uv * dims;
    let t1 = floor(at - 0.5) + 0.5;
    let f = at - t1;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let t0 = (t1 - 1.0) / dims;
    let t3 = (t1 + 2.0) / dims;
    let t12 = (t1 + w2 / w12) / dims;
    var sum = textureSampleLevel(t_history, s_linear, vec2(t12.x, t0.y), 0.0) * (w12.x * w0.y);
    sum += textureSampleLevel(t_history, s_linear, vec2(t0.x, t12.y), 0.0) * (w0.x * w12.y);
    sum += textureSampleLevel(t_history, s_linear, t12, 0.0) * (w12.x * w12.y);
    sum += textureSampleLevel(t_history, s_linear, vec2(t3.x, t12.y), 0.0) * (w3.x * w12.y);
    sum += textureSampleLevel(t_history, s_linear, vec2(t12.x, t3.y), 0.0) * (w12.x * w3.y);
    let total = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
    return sum / total;
}

// A colour over one plus its brightest channel, and back: what the resolve clamps and blends in, so that a
// light weighs no more than a bright surface does.
fn compress(c: vec3<f32>) -> vec3<f32> {
    return c / (1.0 + max(c.r, max(c.g, c.b)));
}
fn expand(c: vec3<f32>) -> vec3<f32> {
    return c / max(1.0 - max(c.r, max(c.g, c.b)), 1e-4);
}

// ── Blit pass: copy TAA output back into the HDR texture ─────────────────────
@group(1) @binding(0) var t_taa_out: texture_2d<f32>;
@group(1) @binding(1) var s_blit:    sampler;

@fragment
fn fs_blit(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let iuv = vec2<i32>(i32(frag_coord.x), i32(frag_coord.y));
    return textureLoad(t_taa_out, iuv, 0);
}
