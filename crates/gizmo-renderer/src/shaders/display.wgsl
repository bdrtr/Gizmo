// From the frame's light to what is shown (`#import gizmo::display`): the tone curves, the display encoding and the
// fog of war's darkening, which is done in that encoding. On its own so a draw that has to know what the composite
// will make of its colour reads the same functions; the post composites have it in front of themselves
// (`post_process::post_shader_source`).
#define_import_path gizmo::display

fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

// The ACES fit three.js ships as `ACESFilmicToneMapping` (Stephen Hill's), its `exposure / 0.6`
// included. The matrices are GLSL's `mat3(col, col, col)` as three writes them, so WGSL takes them as
// they are.
fn aces_fitted_tonemap(x: vec3<f32>) -> vec3<f32> {
    let input = mat3x3<f32>(
        vec3<f32>(0.59719, 0.07600, 0.02840),
        vec3<f32>(0.35458, 0.90834, 0.13383),
        vec3<f32>(0.04823, 0.01566, 0.83777),
    );
    let output = mat3x3<f32>(
        vec3<f32>(1.60475, -0.10208, -0.00327),
        vec3<f32>(-0.53108, 1.10813, -0.07276),
        vec3<f32>(-0.07367, -0.00605, 1.07602),
    );
    let v = input * (x / 0.6);
    let a = v * (v + 0.0245786) - 0.000090537;
    let b = v * (0.983729 * v + 0.4329510) + 0.238081;
    return clamp(output * (a / b), vec3<f32>(0.0), vec3<f32>(1.0));
}

// AgX's sigmoid, as a sixth-order polynomial on the log-encoded value (Wrensch's fit, mean error
// below 1e-3 against the reference look-up).
fn agx_contrast(x: vec3<f32>) -> vec3<f32> {
    let x2 = x * x;
    let x4 = x2 * x2;
    return 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x - 0.00232;
}

// AgX: inset into its working space, log2-encode over [-12.47, 4.03] EV, apply the sigmoid,
// outset, and return linear (the swapchain's sRGB encode follows).
fn agx_tonemap(x: vec3<f32>) -> vec3<f32> {
    let inset = mat3x3<f32>(
        vec3<f32>(0.842479062253094, 0.0423282422610123, 0.0423756549057051),
        vec3<f32>(0.0784335999999992, 0.878468636469772, 0.0784336),
        vec3<f32>(0.0792237451477643, 0.0791661274605434, 0.879142973793104),
    );
    let outset = mat3x3<f32>(
        vec3<f32>(1.19687900512017, -0.0528968517574562, -0.0529716355144438),
        vec3<f32>(-0.0980208811401368, 1.15190312990417, -0.0980434501171241),
        vec3<f32>(-0.0990297440797205, -0.0989611768448433, 1.15107367264116),
    );
    let min_ev = -12.47393;
    let max_ev = 4.026069;
    var c = inset * max(x, vec3<f32>(1e-10));
    c = clamp(log2(c), vec3<f32>(min_ev), vec3<f32>(max_ev));
    c = (c - min_ev) / (max_ev - min_ev);
    c = agx_contrast(c);
    c = outset * c;
    return pow(max(c, vec3<f32>(0.0)), vec3<f32>(2.2));
}

// Khronos PBR Neutral: identity below the knee (0.76), a hyperbolic shoulder above it, and a
// little desaturation of what it compresses.
fn pbr_neutral_tonemap(x: vec3<f32>) -> vec3<f32> {
    let start = 0.8 - 0.04;
    let desaturation = 0.15;
    let lowest = min(x.r, min(x.g, x.b));
    let offset = select(0.04, lowest - 6.25 * lowest * lowest, lowest < 0.08);
    var c = x - offset;
    let peak = max(c.r, max(c.g, c.b));
    if (peak < start) {
        return c;
    }
    let d = 1.0 - start;
    let new_peak = 1.0 - d * d / (peak + d - start);
    c = c * (new_peak / peak);
    let g = 1.0 - 1.0 / (desaturation * (peak - new_peak) + 1.0);
    return mix(c, vec3<f32>(new_peak), g);
}

// The curve `curve` selects: see `TonemapCurve` on the Rust side, whose numbering this is. ACES is 3
// because it is the default and changing the default would restyle every scene built on the engine.
// The desktop passes `params.tonemap.x`; the reduced composite passes a pipeline constant, so a phone
// compiles one curve and pays for no branch.
fn tonemap_curve(x: vec3<f32>, curve: f32, white_point: f32) -> vec3<f32> {
    let white = max(white_point, 0.0001);

    if (curve < 0.5) {
        // None: clamp. Everything above white clips flat, which is what makes it useful for
        // checking whether a frame was ever really in HDR.
        return clamp(x, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    if (curve < 1.5) {
        // Reinhard: never clips, and pulls midtones down noticeably.
        return x / (1.0 + x);
    }
    if (curve < 2.5) {
        // Reinhard with a white point: reaches exactly 1.0 at `white`, so highlights keep their
        // separation instead of asymptoting together.
        return clamp((x * (1.0 + x / (white * white))) / (1.0 + x), vec3<f32>(0.0), vec3<f32>(1.0));
    }
    if (curve < 3.5) {
        return aces_tonemap(x);
    }
    if (curve < 4.5) {
        return clamp(agx_tonemap(x), vec3<f32>(0.0), vec3<f32>(1.0));
    }
    if (curve < 5.5) {
        return clamp(pbr_neutral_tonemap(x), vec3<f32>(0.0), vec3<f32>(1.0));
    }
    if (curve > 6.5) {
        return aces_fitted_tonemap(x);
    }
    // Reinhard on luminance. The hue holds, so a channel can pass 1 and clip where the others have not.
    let luminance = dot(x, vec3<f32>(0.2126, 0.7152, 0.0722));
    return clamp(x / (1.0 + luminance), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let lo = c * 12.92;
    let hi = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(hi, lo, c <= vec3<f32>(0.0031308));
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

// The grid's value over `cell`, a place in it (0 to 1), and at its edge from outside: between four cells, or
// (`FogOfWar::smooth`, fw[3].z) by a cubic B-spline over sixteen, in four taps, which draws a line of cells going
// slantwise as a line where the four draw its steps.
fn fog_of_war_seen(cells: texture_2d<f32>, linear: sampler, fw: mat4x4<f32>, cell: vec2<f32>) -> f32 {
    let within = clamp(cell, vec2<f32>(0.0), vec2<f32>(1.0));
    if (fw[3].z < 0.5) {
        return textureSampleLevel(cells, linear, within, 0.0).r;
    }
    let size = vec2<f32>(textureDimensions(cells));
    let at = within * size - 0.5;
    let f = fract(at);
    let g = 1.0 - f;
    // The four cells' weights along each axis, taken two and two: a tap between two cells is both.
    let w1 = (4.0 - 6.0 * f * f + 3.0 * f * f * f) / 6.0;
    let w3 = f * f * f / 6.0;
    let near = g * g * g / 6.0 + w1;
    let far = 1.0 - near;
    let first = floor(at) + 0.5;
    let low = vec2<f32>(0.5) / size;
    let high = 1.0 - low;
    let a = clamp((first - 1.0 + w1 / near) / size, low, high);
    let b = clamp((first + 1.0 + w3 / far) / size, low, high);
    return near.y * (near.x * textureSampleLevel(cells, linear, a, 0.0).r
            + far.x * textureSampleLevel(cells, linear, vec2<f32>(b.x, a.y), 0.0).r)
        + far.y * (near.x * textureSampleLevel(cells, linear, vec2<f32>(a.x, b.y), 0.0).r
            + far.x * textureSampleLevel(cells, linear, b, 0.0).r);
}

// What the fog of war (`crate::fog_of_war`, its uniforms `fw`) does at a place on the ground: x, what a colour is
// multiplied by; y, how far it goes to the haze first. `cell` is the place over the grid, 0 to 1 inside it, and
// `seen` the grid's value there, or at its edge from outside, whence it eases to full sight.
fn fog_of_war_shade(fw: mat4x4<f32>, cell: vec2<f32>, seen: f32) -> vec2<f32> {
    let past = max(-cell, cell - 1.0) / fw[0].zw;
    let beyond = max(max(past.x, past.y), 0.0);
    let sight = mix(seen, 1.0, smoothstep(fw[1].y, fw[1].z, beyond));
    return vec2<f32>(mix(fw[1].x, 1.0, sight), fw[2].a * smoothstep(fw[3].x, fw[3].y, beyond));
}

// A display-encoded colour under it, whose haze is `haze` (`fw[2].rgb`). Not the whole of `fw`: handed on by value
// from `fog_of_war_light` too, it crashed an Adreno 618's driver as the particles' pipeline was made, which every
// game's renderer makes.
fn fog_of_war_shaded(haze: vec3<f32>, encoded: vec3<f32>, shade: vec2<f32>) -> vec3<f32> {
    return mix(encoded, haze, shade.y) * shade.x;
}

// The light the tone curve `curve` shows, after `exposure`, as `light` under the fog of war: for a draw the
// composite does not darken. The curves have no inverse worth writing out, so it is closed in on: each step
// goes half the way in the logarithm, which lands on a toe that is a square and halves what is left where the
// curve is straight. A colour table or an automatic exposure is not in it.
fn fog_of_war_light(
    light: vec3<f32>, haze: vec3<f32>, shade: vec2<f32>, exposure: f32, curve: f32, white: f32,
) -> vec3<f32> {
    if (shade.x > 0.9999 && shade.y < 0.0001) {
        return light;
    }
    let dim = vec3<f32>(1e-5);
    let scale = max(exposure, 1e-4);
    var x = max(light * scale, dim);
    let shown = linear_to_srgb(max(tonemap_curve(x, curve, white), vec3<f32>(0.0)));
    let wanted = max(srgb_to_linear(fog_of_war_shaded(haze, shown, shade)), dim);
    for (var i = 0; i < 6; i++) {
        x *= sqrt(wanted / max(tonemap_curve(x, curve, white), dim));
    }
    return x / scale;
}
