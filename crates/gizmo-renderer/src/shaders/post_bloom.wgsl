// The bloom and the lens flare, for both post composites (`post_process::post_shader_source` puts this in
// front of either): their passes, and what a composite adds of them. They read `t_source`, `s_source` and
// `params`, which the composite's own file and `post_common.wgsl` declare.

// ============================
// Bloom: a chain of levels, each half the size of the one above (`post_process::BloomChain`)
// ============================
// Down the chain the frame's bright part is filtered into ever smaller levels; up it, each level takes
// the one below it in, spread by a tent, in the share `Renderer::bloom_scatter` gives (the up pass's
// blend). The first level, half the frame's size, is the bloom the composite adds: the bright part
// blurred at every scale at once, wide or tight as the scatter has it — the bloom of Unreal's and of Call
// of Duty: Advanced Warfare's (Jimenez, "Next Generation Post Processing", 2014).

// The share of a colour that blooms: all of it past the luminance `threshold`, none under `soft_threshold`.
fn bright_past(color: vec3<f32>, threshold: f32, soft_threshold: f32) -> vec3<f32> {
    let luminance = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
    let knee = max(luminance - soft_threshold, 0.0) / (threshold - soft_threshold + 0.0001);
    return color * clamp(knee * knee, 0.0, 1.0);
}

// The luminance under which nothing blooms: `Renderer::bloom_softness` of the threshold under it.
fn soft_threshold() -> f32 {
    return params.bloom_threshold * (1.0 - params.tonemap.w);
}

// What of `color`, the frame's, blooms.
fn bright_part(color: vec3<f32>) -> vec3<f32> {
    return bright_past(color, params.bloom_threshold, soft_threshold());
}

// Which of a tap goes into a level: what of it blooms (`bright_past`), from the frame; all of it, from a
// level, which is a bright part already.
struct Taken {
    bright_only: bool,
    threshold: f32,
    soft_threshold: f32,
    glint: f32,
};

// `c`, no brighter than `Renderer::bloom_glint_limit` (`params.dof_shape.w`, 0 = as it is), its hue kept. A
// glint a pixel wide — a chandelier's crystal, polished metal — is thousands of times brighter than what
// surrounds it for the one frame the jitter and a moving camera put it there, and the chain spread it as a
// flash of light over a third of the picture.
fn held(c: vec3<f32>, limit: f32) -> vec3<f32> {
    if (limit <= 0.0) {
        return c;
    }
    return c * min(1.0, limit / max(dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)), 1e-4));
}

// A bilinear tap of `t_source`, between four of its texels: what of it is `taken`.
fn bloom_tap(uv: vec2<f32>, taken: Taken) -> vec3<f32> {
    let c = textureSampleLevel(t_source, s_source, uv, 0.0).rgb;
    if (taken.bright_only) {
        return bright_past(held(c, taken.glint), taken.threshold, taken.soft_threshold);
    }
    return c;
}

// Jimenez's 13 taps around `uv`, weighed: the 4×4 box in the middle 0.5, the four 2×2 boxes round it 0.125
// each — a 6×6 footprint whose weights add to one, so a level holds the light of the one above it.
//
// Written out, and not a loop over an array of them: the array was kept in memory, and the first level took
// 0.38 ms of a 1080p frame on an RTX 3050 where the same taps summed as they come take 0.05.
fn filter13(uv: vec2<f32>, taken: Taken) -> vec3<f32> {
    let t = 1.0 / vec2<f32>(textureDimensions(t_source));
    var sum = bloom_tap(uv + t * vec2<f32>(-2.0, -2.0), taken) * 0.03125;
    sum += bloom_tap(uv + t * vec2<f32>(0.0, -2.0), taken) * 0.0625;
    sum += bloom_tap(uv + t * vec2<f32>(2.0, -2.0), taken) * 0.03125;
    sum += bloom_tap(uv + t * vec2<f32>(-1.0, -1.0), taken) * 0.125;
    sum += bloom_tap(uv + t * vec2<f32>(1.0, -1.0), taken) * 0.125;
    sum += bloom_tap(uv + t * vec2<f32>(-2.0, 0.0), taken) * 0.0625;
    sum += bloom_tap(uv, taken) * 0.125;
    sum += bloom_tap(uv + t * vec2<f32>(2.0, 0.0), taken) * 0.0625;
    sum += bloom_tap(uv + t * vec2<f32>(-1.0, 1.0), taken) * 0.125;
    sum += bloom_tap(uv + t * vec2<f32>(1.0, 1.0), taken) * 0.125;
    sum += bloom_tap(uv + t * vec2<f32>(-2.0, 2.0), taken) * 0.03125;
    sum += bloom_tap(uv + t * vec2<f32>(0.0, 2.0), taken) * 0.0625;
    sum += bloom_tap(uv + t * vec2<f32>(2.0, 2.0), taken) * 0.03125;
    return sum;
}

// The first level, from the frame: its bright part, each tap's, filtered down to half its size.
@fragment
fn fs_bloom_prefilter(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(filter13(in.uv, Taken(true, params.bloom_threshold, soft_threshold(), params.dof_shape.w)), 1.0);
}

// A level from the one above it.
@fragment
fn fs_bloom_down(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(filter13(in.uv, Taken(false, 0.0, 0.0, 0.0)), 1.0);
}

// A level's share of the one below it, `t_source`, spread by a 3×3 tent a texel of it wide: what the up
// pass's blend weighs by the scatter against what the level holds.
@fragment
fn fs_bloom_up(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let t = 1.0 / vec2<f32>(textureDimensions(t_source));
    var sum = textureSampleLevel(t_source, s_source, in.uv, 0.0).rgb * 4.0;
    sum += (textureSampleLevel(t_source, s_source, in.uv + vec2<f32>(t.x, 0.0), 0.0).rgb
        + textureSampleLevel(t_source, s_source, in.uv - vec2<f32>(t.x, 0.0), 0.0).rgb
        + textureSampleLevel(t_source, s_source, in.uv + vec2<f32>(0.0, t.y), 0.0).rgb
        + textureSampleLevel(t_source, s_source, in.uv - vec2<f32>(0.0, t.y), 0.0).rgb) * 2.0;
    sum += textureSampleLevel(t_source, s_source, in.uv + t, 0.0).rgb
        + textureSampleLevel(t_source, s_source, in.uv - t, 0.0).rgb
        + textureSampleLevel(t_source, s_source, in.uv + vec2<f32>(t.x, -t.y), 0.0).rgb
        + textureSampleLevel(t_source, s_source, in.uv + vec2<f32>(-t.x, t.y), 0.0).rgb;
    return vec4<f32>(sum / 16.0, 1.0);
}

// ============================
// Lens flare: ghosts and a halo of what is brightest in the frame (`post_process::LensFlare`)
// ============================
// Unreal's image-based lens flare, after John Chapman's ("Pseudo Lens Flare", 2013): a lens's elements
// reflect a bright light between them, and those reflections land on the image as copies of it about its
// middle — the ghosts — and as a ring, the halo, each blurred by the aperture. What flares is taken from
// the bloom's first level, half the frame's size, texel by texel (`fs_flare_extract`) — a lamp a few
// pixels across keeps its brightness there, where a quarter-size level spread it as thin as a lit window
// — and only then filtered down a chain of its own to a sixteenth (`post_process::BloomChain`), whose last
// level the ghosts and the halo are copies of: soft, as a lens's are.
struct FlareParams {
    intensity: f32,
    threshold: f32,
    halo: f32,
    chromatic: f32,
};
@group(1) @binding(0) var<uniform> flare: FlareParams;

// The eight ghosts: each the bright part scaled about the frame's middle by `w` — a negative scale mirrors
// it through the middle, where a lens's ghosts lie, on the line from the light through the centre — and
// tinted by `rgb`: Unreal's `LensFlareTints` defaults, their alpha folded in.
const GHOSTS = array<vec4<f32>, 8>(
    vec4<f32>(0.60, 0.48, 0.24, -1.00),
    vec4<f32>(0.53, 0.53, 0.32, -0.62),
    vec4<f32>(0.37, 0.37, 0.46, -0.38),
    vec4<f32>(0.20, 0.39, 0.16, -0.22),
    vec4<f32>(0.16, 0.25, 0.31, 0.30),
    vec4<f32>(0.24, 0.27, 0.22, 0.55),
    vec4<f32>(0.22, 0.18, 0.09, 0.85),
    vec4<f32>(0.14, 0.11, 0.11, 1.30),
);

// What of `c` flares: its luminance past `flare.threshold`, its hue kept.
fn flare_part(c: vec3<f32>) -> vec3<f32> {
    let l = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    return c * (max(l - flare.threshold, 0.0) / max(l, 1e-4));
}

// The flare's source, a quarter of the frame's size, from the bloom's first level (`t_source`, half of it):
// each texel the mean of what of the four under it flares, each thresholded before they are averaged.
@fragment
fn fs_flare_extract(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(t_source));
    let base = vec2<i32>(in.position.xy) * 2;
    var sum = vec3<f32>(0.0);
    for (var k = 0; k < 4; k++) {
        let texel = min(base + vec2<i32>(k & 1, k >> 1), size - 1);
        sum += flare_part(textureLoad(t_source, texel, 0).rgb);
    }
    return vec4<f32>(sum * 0.25, 1.0);
}

// The anamorphic streaks (`post_process::LensFlare::streak`): a light drawn out sideways, as an
// anamorphic lens draws it, by Kawase's streak filter ("Frame Buffer Postprocessing Effects in DOUBLE-S.T.E.A.L",
// GDC 2003). Four passes along one way of X over the flare's quarter-size source, each of four taps 0, 1,
// 2 and 3 times `step` texels on, `step` 1, 4, 16 and 64: every distance up to 255 texels is reached by one
// choice of tap in each pass — its digits in base four — with the product of their weights, `attenuation`
// to the power of the distance. So the four passes are a kernel that falls off exactly as that power, and
// normalised pass by pass it keeps the light it spreads. Drawn once each way (`direction`); a symmetric
// pass, taps either side, reaches a distance more ways than one, and beaded the streak. The last pass of
// each way adds `scale` of it, the tint times the strength (halved, the light's own texel being in both).
// The first pass of each way takes only what passes `threshold` more than the flare's source already
// passed (`LensFlare::streak_threshold`): the brightest points streak, a car's lit roof does not.
struct StreakPass {
    step: f32,
    attenuation: f32,
    direction: f32,
    threshold: f32,
    scale: vec4<f32>,
};
@group(1) @binding(0) var<uniform> streak_pass: StreakPass;

@fragment
fn fs_flare_streak(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let texel = 1.0 / f32(textureDimensions(t_source).x);
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    for (var k = 0; k < 4; k++) {
        let w = pow(streak_pass.attenuation, streak_pass.step * f32(k));
        let at = in.uv - vec2<f32>(streak_pass.direction * f32(k) * streak_pass.step * texel, 0.0);
        let c = textureSampleLevel(t_source, s_source, at, 0.0).rgb;
        let l = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
        sum += c * (max(l - streak_pass.threshold, 0.0) / max(l, 1e-4)) * w;
        weight += w;
    }
    return vec4<f32>(sum / weight * streak_pass.scale.rgb, 1.0);
}

// The flare's soft source (`t_source`, the last level of its chain, a sixteenth of the frame) at `uv`,
// through a cubic B-spline: four bilinear taps weighted as the spline's sixteen texels are (Sigg and
// Hadwiger, GPU Gems 2, ch. 20). The flare is drawn at four times the source's size, and a bilinear tap
// magnified that much leaves its texels' squares and diamonds in every ghost; the spline leaves a round one.
fn flare_bright(uv: vec2<f32>) -> vec3<f32> {
    let size = vec2<f32>(textureDimensions(t_source));
    let p = uv * size - 0.5;
    let i = floor(p);
    let f = p - i;
    let w0 = (1.0 - f) * (1.0 - f) * (1.0 - f) / 6.0;
    let w1 = (3.0 * f * f * f - 6.0 * f * f + 4.0) / 6.0;
    let w2 = (-3.0 * f * f * f + 3.0 * f * f + 3.0 * f + 1.0) / 6.0;
    let w3 = f * f * f / 6.0;
    let g0 = w0 + w1;
    let g1 = w2 + w3;
    // Where each pair of texels' bilinear tap falls, in texels, and then in UV.
    let x0 = (i - 1.0 + w1 / g0 + 0.5) / size;
    let x1 = (i + 1.0 + w3 / g1 + 0.5) / size;
    return g0.y * (g0.x * flare_tap(vec2<f32>(x0.x, x0.y)) + g1.x * flare_tap(vec2<f32>(x1.x, x0.y)))
        + g1.y * (g0.x * flare_tap(vec2<f32>(x0.x, x1.y)) + g1.x * flare_tap(vec2<f32>(x1.x, x1.y)));
}

// One bilinear tap of the flare's source.
fn flare_tap(at: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(t_source, s_source, at, 0.0).rgb;
}

// How much a ghost sampled at `p` counts: all of it in the middle of the frame, nothing at its edges — no
// ghost of a light outside the frame, and none cut off where the frame ends.
fn flare_window(p: vec2<f32>) -> f32 {
    let d = max(abs(p.x - 0.5), abs(p.y - 0.5)) * 2.0;
    return 1.0 - smoothstep(0.6, 1.0, d);
}

@fragment
fn fs_lens_flare(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    var sum = vec3<f32>(0.0);
    for (var i = 0; i < 8; i++) {
        let g = GHOSTS[i];
        let p = (in.uv - 0.5) * g.w + 0.5;
        sum += flare_bright(p) * g.xyz * flare_window(p);
    }
    // The halo: a ring `flare.halo` of the frame across, round the middle, on the side away from the light,
    // its colours spread apart along the ring's radius (`flare.chromatic`).
    let mirror = vec2<f32>(1.0) - in.uv;
    let towards = vec2<f32>(0.5) - mirror;
    let length_towards = length(towards);
    if (length_towards > 1e-4) {
        let direction = towards / length_towards;
        let at = mirror + direction * flare.halo;
        let w = pow(1.0 - min(length(vec2<f32>(0.5) - at) / 0.7071, 1.0), 5.0);
        let spread = direction * flare.chromatic;
        sum += vec3<f32>(flare_bright(at - spread).r, flare_bright(at).g, flare_bright(at + spread).b) * w;
    }
    return vec4<f32>(sum * flare.intensity, 1.0);
}

// ============================
// What the composite adds
// ============================
@group(1) @binding(0) var t_bloom: texture_2d<f32>;
// The lens flare (`fs_lens_flare`), its strength already in it: black while there is none.
@group(1) @binding(4) var t_flare: texture_2d<f32>;

// `color`, the frame's at `uv`, with the bloom and the flare over it. Added, the default, a bloom can only
// brighten. Conserving, the glow comes out of the light that made it: what was bright gives up its share, and
// the total holds.
fn bloomed(color: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
    let bloom_color = textureSampleLevel(t_bloom, s_bloom, uv, 0.0).rgb;
    var with_bloom = color + bloom_color * params.bloom_intensity;
    if (params.bloom_and_lut.x > 0.5) {
        with_bloom = color + (bloom_color - bright_part(color)) * min(params.bloom_intensity, 1.0);
    }
    return with_bloom + textureSampleLevel(t_flare, s_bloom, uv, 0.0).rgb;
}
