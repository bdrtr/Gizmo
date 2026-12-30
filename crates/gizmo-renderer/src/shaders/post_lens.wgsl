// What the camera's lens and shutter do to the frame, and the water it is under, for both post composites
// (`post_process::post_shader_source` puts this in front of either): the chromatic aberration, the depth of
// field, the camera's motion blur and the underwater fog. They read `t_source`, `s_source`, `t_depth` and
// `params`, which the composite's own file and `post_common.wgsl` declare.

const DOF_TAPS: i32 = 24;
const DOF_SEARCH_TAPS: i32 = 12;

// Depth of field at this distance: x = blur radius in texels, y = its share of the largest. From the
// focus band, or through a lens (`PostProcess::with_lens`). `params.motion.w` is the farthest a
// distance may count as, for a sky that has none of its own.
fn dof_radius_at(distance: f32) -> vec2<f32> {
    if (params.dof_blur_size <= 0.0) {
        return vec2<f32>(0.0);
    }
    let d = select(distance, min(distance, params.motion.w), params.motion.w > 0.0);
    if (params.motion.z > 0.0) {
        let radius = min(params.motion.z * abs(d - params.dof_focus_dist) / max(d, 0.001), params.dof_blur_size);
        return vec2<f32>(radius, radius / params.dof_blur_size);
    }
    let coc = clamp(abs(d - params.dof_focus_dist) / params.dof_focus_range, 0.0, 1.0);
    return vec2<f32>(coc * params.dof_blur_size, coc);
}

// How far along the view `depth` is. glam's `perspective_rh` writes a depth of 0 to 1, so d = 0 is the near
// plane and d = 1 the far one.
fn view_distance(depth: f32) -> f32 {
    let n = params.cam_near;
    let f = params.cam_far;
    return (n * f) / (f - depth * (f - n));
}

// The frame at `uv`, its red and blue drawn apart towards the edges.
fn aberrated(uv: vec2<f32>) -> vec3<f32> {
    let center_dist = distance(uv, vec2<f32>(0.5, 0.5));
    let ca_offset = params.chromatic_aberration * center_dist * 0.05;
    let r = textureSampleLevel(t_source, s_source, uv + vec2<f32>(ca_offset, 0.0), 0.0).r;
    let g = textureSampleLevel(t_source, s_source, uv, 0.0).g;
    let b = textureSampleLevel(t_source, s_source, uv - vec2<f32>(ca_offset, 0.0), 0.0).b;
    return vec3<f32>(r, g, b);
}

// How far, in the frame's UV, the camera's own motion moved what is at `uv` since the last frame.
fn camera_velocity(uv: vec2<f32>, depth: f32) -> vec2<f32> {
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let prev_clip = params.reproject * vec4<f32>(ndc, depth, 1.0);
    if (prev_clip.w <= 1e-6) {
        return vec2<f32>(0.0);
    }
    let prev_ndc = prev_clip.xy / prev_clip.w;
    return (ndc - prev_ndc) * vec2<f32>(0.5, -0.5);
}

// The frame averaged along `along`, centred on `uv`; `base`, the pixel's own, where that is under half a texel.
fn smeared(uv: vec2<f32>, base: vec3<f32>, along: vec2<f32>) -> vec3<f32> {
    var velocity = along;
    let len = length(velocity);
    let max_len = params.motion.y;
    if (len > max_len) {
        velocity = velocity * (max_len / len);
    }
    if (length(velocity * vec2<f32>(textureDimensions(t_source))) < 0.5) {
        return base;
    }
    let samples = 12;
    var sum = vec3<f32>(0.0);
    for (var i = 0; i < samples; i = i + 1) {
        let t = (f32(i) + 0.5) / f32(samples) - 0.5;
        sum += textureSampleLevel(t_source, s_source, uv - velocity * t, 0.0).rgb;
    }
    return sum / f32(samples);
}

// `color`, the frame's at `at`, `view_dist` away, out of focus as the lens has it.
fn depth_of_field(color: vec3<f32>, at: vec2<f32>, view_dist: f32) -> vec3<f32> {
    if (params.dof_blur_size <= 0.0) {
        return color;
    }
    let dof = dof_radius_at(view_dist);
    var out = color;
    let depth_dims = textureDimensions(t_depth, 0);
    let texel = 1.0 / vec2<f32>(textureDimensions(t_source));
    let last_depth = vec2<i32>(depth_dims) - vec2<i32>(1);
    let tap_scale = vec2<f32>(depth_dims);

    // Something blurred in front of this pixel spreads over it, however sharp this pixel is, so a
    // sharp pixel has to go looking. How far it gathers is the most any such neighbour reaches.
    var gather = dof.x;
    for (var i = 0; i < DOF_SEARCH_TAPS; i++) {
        let t = (f32(i) + 0.5) / f32(DOF_SEARCH_TAPS);
        let angle = f32(i) * 2.399963;
        let reach = sqrt(t) * params.dof_blur_size;
        let uv = clamp(at + vec2<f32>(cos(angle), sin(angle)) * reach * texel, vec2<f32>(0.0), vec2<f32>(1.0));
        let tap_dist = view_distance(textureLoad(t_depth, min(vec2<i32>(uv * tap_scale), last_depth), 0));
        if (tap_dist < view_dist) {
            let tap_radius = dof_radius_at(tap_dist).x;
            if (tap_radius >= reach) {
                gather = max(gather, tap_radius);
            }
        }
    }

    if (gather > 0.01 * params.dof_blur_size) {
        // A disc of taps on the golden angle, so a wide blur does not show as eight copies of the
        // picture. In texels of this frame: these were fractions of a 1920x1080 one, so the blur
        // was narrower the smaller the frame, and wider across than tall on any other shape.
        // The blur's shape (`DofBlur`): a bokeh is the aperture — each tap as heavy as the next, out
        // to a disc or to a polygon of `blades` sides — and a gaussian weighs the near taps most.
        let gaussian = params.dof_shape.x > 0.5;
        let blades = params.dof_shape.y;
        var blurred = vec3<f32>(0.0);
        var kept = 0.0;
        for (var i = 0; i < DOF_TAPS; i++) {
            let t = (f32(i) + 0.5) / f32(DOF_TAPS);
            let angle = f32(i) * 2.399963;
            var reach = sqrt(t) * gather;
            if (!gaussian && blades >= 3.0) {
                // The polygon's radius toward this tap, its corners on the disc: cos(π/n) over the
                // cosine of the angle from the middle of the nearest side.
                let side = 6.2831853 / blades;
                let a = angle - params.dof_shape.z;
                let from_side = a - side * floor(a / side) - side * 0.5;
                reach *= cos(side * 0.5) / cos(from_side);
            }
            let weight = select(1.0, exp(-4.5 * t), gaussian);
            let uv = clamp(at + vec2<f32>(cos(angle), sin(angle)) * reach * texel, vec2<f32>(0.0), vec2<f32>(1.0));
            let tap_dist = view_distance(textureLoad(t_depth, min(vec2<i32>(uv * tap_scale), last_depth), 0));
            let tap_reaches = dof_radius_at(tap_dist).x >= reach;
            if (tap_dist < view_dist) {
                // Something sharper in front stays out unless its own blur reaches this far: a
                // sharp object does not glow onto the blurred background behind it.
                if (!tap_reaches) {
                    continue;
                }
                blurred += textureSampleLevel(t_source, s_source, uv, 0.0).rgb * weight;
            } else if (reach <= dof.x) {
                blurred += textureSampleLevel(t_source, s_source, uv, 0.0).rgb * weight;
            } else {
                // Further than this pixel's own blur, and only here for the sake of what is in
                // front: what is behind stays as sharp as this pixel is.
                blurred += color * weight;
            }
            kept += weight;
        }
        if (kept > 0.0) {
            let amount = max(dof.y, gather / params.dof_blur_size);
            out = mix(color, blurred / kept, min(amount * 4.0, 1.0));
        }
    }
    return out;
}

// `color` through the water between the camera and what is `view_dist` away (Beer-Lambert), while the camera is
// under it.
fn underwater_fog(color: vec3<f32>, view_dist: f32) -> vec3<f32> {
    if (params.underwater > 0.5) {
        let fog_amount = clamp(1.0 - exp(-view_dist * params.fog.a), 0.0, 1.0);
        return mix(color, params.fog.rgb, fog_amount);
    }
    return color;
}
