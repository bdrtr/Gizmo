// One quad per glyph, from an instance buffer. No vertex buffer: the six corners are a constant
// table indexed by `vertex_index`, so a glyph costs 160 bytes of instance and nothing else (the last six
// `vec4`s carry a styled UI box: its size, radius, border, border colour, gradient and clip).
//
// The two spaces share this shader and are told apart by `origin.w`: negative means the rect is
// already in clip space (screen text, positioned on the CPU where the window size is known), and
// non-negative means the rect is a local offset in world units around `origin.xyz`, turned to face
// the camera here.
#import gizmo::common::{project, SceneUniforms}

@group(0) @binding(0)
var<uniform> scene: SceneUniforms;

@group(1) @binding(0)
var atlas: texture_2d<f32>;
@group(1) @binding(1)
var atlas_sampler: sampler;

// The frame behind the overlay, blurred, for a styled box with a backdrop (`crate::ui_backdrop`).
@group(2) @binding(0)
var backdrop: texture_2d<f32>;
@group(2) @binding(1)
var backdrop_sampler: sampler;

// Where the overlay is drawn: the output itself (scale 1, offsets 0: what every overlay pass binds), or a
// text shadow's place in the shadows' atlas (`crate::ui_shadow`), a box of the output moved by whole pixels.
// `scale` and `offset` take a screen quad's clip position there; `shift` takes a pixel there back to the
// output's, which is what the clips, the rounded corners and a gradient's box are measured in.
struct Canvas {
    scale: vec2<f32>,
    offset: vec2<f32>,
    shift: vec2<f32>,
    pad: vec2<f32>,
};
@group(2) @binding(2)
var<uniform> canvas: Canvas;

// This fragment's place on the output, in window pixels.
fn at(in: VertexOutput) -> vec2<f32> {
    return in.clip.xy + canvas.shift;
}

struct GlyphInstance {
    // Screen: the quad in NDC. World: the quad in world units, relative to `origin`, y up.
    @location(0) rect: vec4<f32>,
    // The glyph's box in the atlas: (u0, v0, u1, v1).
    @location(1) uv: vec4<f32>,
    @location(2) color: vec4<f32>,
    // World: xyz = the anchor in world space, w >= 0. Screen: w < 0, and x = 1 for a styled box, 2 for
    // a box's shadow (`TextRenderer::queue_box` / `queue_shadow`), 3 for a glyph filled with a gradient; a styled box's y is 1 when its
    // gradient runs left to right, its z its opacity when it shows the blurred backdrop under its fill
    // (0 when it does not).
    @location(3) origin: vec4<f32>,
    // A styled box: size in pixels, corner radius, border width. A shadow: quad size, radius, blur.
    @location(4) style: vec4<f32>,
    @location(5) border: vec4<f32>,
    // A styled box's fill at the bottom (or right) edge; `color` is the top (or left).
    @location(6) color2: vec4<f32>,
    // A styled box's or shadow's clip in window pixels (x0, y0, x1, y1).
    @location(7) clip_rect: vec4<f32>,
    // A styled box's or shadow's corner radii (top left, top right, bottom right, bottom left) and a box's
    // border widths (left, top, right, bottom), pixels.
    @location(8) radii: vec4<f32>,
    @location(9) borders: vec4<f32>,
    // The clip's corner radii (top left, top right, bottom right, bottom left), pixels: a rounded clip —
    // `clip_rect` the rectangle they round — for every kind of quad, glyphs too. Zero: no rounding.
    @location(10) clip_radii: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    // Where in the quad, 0..1 from the top-left; and the box's style, mode in `kind`.
    @location(2) local: vec2<f32>,
    @location(3) @interpolate(flat) style: vec4<f32>,
    @location(4) @interpolate(flat) border: vec4<f32>,
    @location(5) @interpolate(flat) color2: vec4<f32>,
    // x = the mode (`kind`); y = which way a styled box's gradient runs (`axis`: top to bottom 0, left to
    // right 1, out from a point 2); z = its opacity when it shows the blurred backdrop under its fill
    // (`frosted`, 0: it does not). One location for the three: WebGL2 counts them.
    @location(6) @interpolate(flat) modes: vec3<f32>,
    @location(7) @interpolate(flat) clip_radii: vec4<f32>,
    // Where on the screen it is (0..1, y down).
    @location(9) screen_uv: vec2<f32>,
    @location(10) @interpolate(flat) clip_rect: vec4<f32>,
    @location(11) @interpolate(flat) radii: vec4<f32>,
    @location(12) @interpolate(flat) borders: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: GlyphInstance) -> VertexOutput {
    // Two triangles, wound counter-clockwise. Culling is off for this pipeline, so the winding is
    // documentation rather than load-bearing — but a quad whose diagonal is wrong shows up as half
    // a glyph, which is worth not having to diagnose.
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let c = corners[vi];

    var out: VertexOutput;
    // `|origin.w| == 2`: a glyph on its side, a quarter turn clockwise. The box is already the turned
    // one, so the texture runs the other way: u down the screen, v across it.
    let turned = abs(inst.origin.w) > 1.5;
    out.uv = select(mix(inst.uv.xy, inst.uv.zw, c), mix(inst.uv.xy, inst.uv.zw, c.yx), turned);
    // The colours in the display encoding, once a vertex: every mix below is a page's, in that encoding, and
    // the overlay's output is encoded — so the fragment works in it throughout and converts at most once
    // (`fs_main`, for a linear target). It converted each colour per pixel, back and forth: up to nine
    // vector `pow`s a pixel of a panel, which cost a phone 6.6 ms of HUD (Aevum, Adreno 618, 2026-11-30).
    out.color = vec4<f32>(linear_to_srgb(inst.color.rgb), inst.color.a);
    out.local = c;
    out.style = inst.style;
    out.border = vec4<f32>(linear_to_srgb(inst.border.rgb), inst.border.a);
    out.color2 = vec4<f32>(linear_to_srgb(inst.color2.rgb), inst.color2.a);
    out.modes.x = select(0.0, inst.origin.x, inst.origin.w < 0.0);
    out.modes.y = select(0.0, inst.origin.y, inst.origin.w < 0.0);
    out.clip_radii = inst.clip_radii;
    // (a radial gradient's centre is in `uv`, which the vertex above spread over the quad unchanged)
    out.clip_rect = inst.clip_rect;
    out.radii = inst.radii;
    out.borders = inst.borders;
    out.modes.z = select(0.0, inst.origin.z, inst.origin.w < 0.0 && inst.origin.x > 0.5 && inst.origin.x < 1.5);
    let p = mix(inst.rect.xy, inst.rect.zw, c);

    out.screen_uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    if (inst.origin.w < 0.0) {
        out.clip = vec4<f32>(p * canvas.scale + canvas.offset, 0.0, 1.0);
    } else {
        // A screen-aligned basis from the camera's forward vector. The engine's camera is a
        // yaw/pitch camera and never rolls, so `cross(forward, world_up)` IS the camera's right
        // vector rather than an approximation of it — and the label stays upright, which is what a
        // reader wants even when a rolled camera would say otherwise.
        let fwd = normalize(scene.camera_forward.xyz);
        var right = cross(fwd, vec3<f32>(0.0, 1.0, 0.0));
        // Looking straight up or straight down leaves that cross product at zero. Falling back to
        // world X keeps the label facing *somewhere*; without this it collapses to a point.
        if (length(right) < 1e-4) {
            right = vec3<f32>(1.0, 0.0, 0.0);
        }
        right = normalize(right);
        let up = normalize(cross(right, fwd));
        let world = inst.origin.xyz + right * p.x + up * p.y;
        out.clip = project(scene.view_proj, scene.camera_pos.xyz, world);
    }
    return out;
}

// Signed distance from `p` (y down) to a box of half-size `b` centred on the origin, each corner rounded by
// its own radius — `r` top left, top right, bottom right, bottom left: negative inside.
fn sd_round_box(p: vec2<f32>, b: vec2<f32>, r4: vec4<f32>) -> f32 {
    let r = select(select(r4.w, r4.z, p.x > 0.0), select(r4.x, r4.y, p.x > 0.0), p.y < 0.0);
    let q = abs(p) - b + vec2<f32>(r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// Blink's `SelectBestDashGap`: the gap that fits whole dashes round a closed path of `len`, nearest the nominal one.
fn best_dash_gap(len: f32, dash: f32, gap: f32) -> f32 {
    let lo = floor(len / (dash + gap));
    let hi = lo + 1.0;
    let lo_gap = (len - lo * dash) / max(lo, 1.0);
    let hi_gap = (len - hi * dash) / hi;
    return select(hi_gap, lo_gap, hi_gap <= 0.0 || abs(lo_gap - gap) < abs(hi_gap - gap));
}

// How much of a dashed border (CSS's `border-style: dashed`) is drawn at `p`, the box `half` round its centre,
// corners `r4` (tl, tr, br, bl), border `w` wide: dashes `3w` long (`2w` from 3 pixels up) with gaps of `2w`
// (`w`), the gap fitted to the border's centre line, a dash starting where the top edge leaves its corner and the
// path running clockwise round the corners — antialiased along it.
fn dash_mask(p: vec2<f32>, half: vec2<f32>, r4: vec4<f32>, w: f32) -> f32 {
    // (straight edges measured from the box's edge, as a browser lays its dashes on pixel boundaries; the corners'
    // arcs along the border's middle)
    let r = min(r4, vec4<f32>(min(half.x, half.y)));
    let rc = max(r - vec4<f32>(w * 0.5), vec4<f32>(0.0));
    let q = 1.5707963;
    let top = max(2.0 * half.x - r.x - r.y, 0.0);
    let right = max(2.0 * half.y - r.y - r.z, 0.0);
    let bottom = max(2.0 * half.x - r.z - r.w, 0.0);
    let left = max(2.0 * half.y - r.w - r.x, 0.0);
    let s_tr = top;
    let s_right = s_tr + q * rc.y;
    let s_br = s_right + right;
    let s_bottom = s_br + q * rc.z;
    let s_bl = s_bottom + bottom;
    let s_left = s_bl + q * rc.w;
    let s_tl = s_left + left;
    let total = s_tl + q * rc.x;
    // (an arc's angle measured clockwise on the screen: right 0, down π/2, left π, up 3π/2)
    var s = 0.0;
    if (p.x < -half.x + r.x && p.y < -half.y + r.x && r.x > 0.0) {
        let a = atan2(p.y - (-half.y + r.x), p.x - (-half.x + r.x));
        s = s_tl + (select(a, a + 6.2831853, a < 0.0) - 3.1415927) * rc.x;
    } else if (p.x > half.x - r.y && p.y < -half.y + r.y && r.y > 0.0) {
        let a = atan2(p.y - (-half.y + r.y), p.x - (half.x - r.y));
        s = s_tr + (a + q) * rc.y;
    } else if (p.x > half.x - r.z && p.y > half.y - r.z && r.z > 0.0) {
        let a = atan2(p.y - (half.y - r.z), p.x - (half.x - r.z));
        s = s_br + a * rc.z;
    } else if (p.x < -half.x + r.w && p.y > half.y - r.w && r.w > 0.0) {
        let a = atan2(p.y - (half.y - r.w), p.x - (-half.x + r.w));
        s = s_bl + (a - q) * rc.w;
    } else {
        let d = vec4<f32>(abs(p.y + half.y), abs(p.x - half.x), abs(p.y - half.y), abs(p.x + half.x));
        let m = min(min(d.x, d.y), min(d.z, d.w));
        if (m == d.x) {
            s = p.x - (-half.x + r.x);
        } else if (m == d.y) {
            s = s_right + p.y - (-half.y + r.y);
        } else if (m == d.z) {
            s = s_bottom + (half.x - r.z) - p.x;
        } else {
            s = s_left + (half.y - r.w) - p.y;
        }
    }
    let dash = w * select(3.0, 2.0, w >= 3.0);
    let gap0 = w * select(2.0, 1.0, w >= 3.0);
    // (too short for dashes: solid, as Blink draws it)
    if (total <= dash * 2.0) {
        return 1.0;
    }
    let period = dash + best_dash_gap(total, dash, gap0);
    let t = s - floor(s / period) * period;
    return clamp(min(t, dash - t) + 0.5, 0.0, 1.0);
}

// How much of a border cut to an arc is drawn at `p` (the box `half` round its centre, border `w` wide): the first
// `turn` of it clockwise from the top centre, both ends rounded — a circle's stroke with `stroke-linecap: round`,
// the caps centred on the middle of the border.
fn arc_mask(p: vec2<f32>, half: vec2<f32>, w: f32, turn: f32) -> f32 {
    if (turn <= 0.0) {
        return 0.0;
    }
    let tau = 6.28318531;
    let t = fract(atan2(p.x, -p.y) / tau + 1.0);
    let len = tau * max(length(p), 1e-3);
    var m = clamp(min(t, turn - t) * len + 0.5, 0.0, 1.0);
    let rc = max(min(half.x, half.y) - w * 0.5, 0.0);
    let a = vec2<f32>(0.0, -rc);
    let b = vec2<f32>(sin(turn * tau), -cos(turn * tau)) * rc;
    let cap = max(clamp(w * 0.5 - length(p - a) + 0.5, 0.0, 1.0), clamp(w * 0.5 - length(p - b) + 0.5, 0.0, 1.0));
    return max(m, cap);
}

// A styled box: the fill's vertical gradient, the border painted over it inside the edge, rounded
// corners, antialiased over a pixel. `style.z` 1: the border is dashed; `style.w` 1 + t: only the first t of
// the border's turn is drawn (`arc_mask`).
fn styled_box(in: VertexOutput) -> vec4<f32> {
    let size = in.style.xy;
    let p = (in.local - vec2<f32>(0.5)) * size;
    let d = sd_round_box(p, size * 0.5, in.radii);
    let coverage = clamp(0.5 - d, 0.0, 1.0);
    // Down, across, or (`axis` 2) out from a point (`uv`, fractions of the box) to the farthest corner, in an
    // ellipse of the box's shape — CSS's `radial-gradient(ellipse at …)`, whose farthest-corner ellipse has
    // the farthest side's proportions, grown by √2 to reach the corner.
    var along = select(in.local.y, in.local.x, in.modes.y > 0.5 && in.modes.y < 1.5);
    // (`axis` 3: along an angle — CSS's `linear-gradient(<angle>)`, y down: the direction is (sin a, -cos a),
    // the gradient line as long as the box across it, `uv.x` the angle in radians)
    if (in.modes.y > 2.5) {
        let dir = vec2<f32>(sin(in.uv.x), -cos(in.uv.x));
        let len = max(abs(size.x * dir.x) + abs(size.y * dir.y), 1e-3);
        along = clamp(dot(p, dir) / len + 0.5, 0.0, 1.0);
    } else if (in.modes.y > 1.5) {
        let c = in.uv * size;
        let far = max(max(c, size - c), vec2<f32>(1e-3)) * 1.41421356;
        along = clamp(length((in.local * size - c) / far), 0.0, 1.0);
    }
    // (mixed as a page mixes a gradient: in the display encoding, the colours premultiplied by their alpha)
    let a = mix(in.color.a, in.color2.a, along);
    let pre = mix(in.color.rgb * in.color.a, in.color2.rgb * in.color2.a, along);
    var fill = vec4<f32>(pre / max(a, 1e-5), a);
    // Frosted: the blurred frame first, the fill over it — the box is then opaque inside its edge.
    // With no backdrop this frame (the stand-in's texel is transparent: an output that cannot be copied
    // from) it is drawn as a plain box.
    if (in.modes.z > 0.0) {
        let behind = textureSampleLevel(backdrop, backdrop_sampler, in.screen_uv, 0.0);
        if (behind.a > 0.5) {
            // (mixed as the page mixes it, in the display encoding)
            fill = vec4<f32>(mix(linear_to_srgb(behind.rgb), fill.rgb, fill.a), 1.0);
        }
    }
    var c = fill;
    // The border: what is outside the inner edge — the box less each side's width, its corners rounded by what
    // is left of the outer ones past the wider of their two sides (CSS's inner border edge).
    let w = in.borders;
    if (max(max(w.x, w.y), max(w.z, w.w)) > 0.0) {
        let inner_half = max((size - vec2<f32>(w.x + w.z, w.y + w.w)) * 0.5, vec2<f32>(0.0));
        let inner_centre = vec2<f32>(w.x - w.z, w.y - w.w) * 0.5;
        let inner_r = max(in.radii - vec4<f32>(max(w.x, w.y), max(w.z, w.y), max(w.z, w.w), max(w.x, w.w)), vec4<f32>(0.0));
        let d_in = sd_round_box(p - inner_centre, inner_half, inner_r);
        var in_border = clamp(d_in + 0.5, 0.0, 1.0) * in.border.a;
        if (in.style.z > 0.5) {
            in_border = in_border * dash_mask(p, size * 0.5, in.radii, max(max(w.x, w.y), max(w.z, w.w)));
        }
        if (in.style.w >= 1.0) {
            in_border = in_border * arc_mask(p, size * 0.5, max(max(w.x, w.y), max(w.z, w.w)), in.style.w - 1.0);
        }
        let a = in_border + fill.a * (1.0 - in_border);
        // (over the fill as the page paints it: in the display encoding, premultiplied)
        c = vec4<f32>((in.border.rgb * in_border + fill.rgb * fill.a * (1.0 - in_border)) / max(a, 1e-5), a);
    }
    // A frosted box fades as a whole, its border with it.
    if (in.modes.z > 0.0) {
        c.a = c.a * in.modes.z;
    }
    return vec4<f32>(c.rgb, c.a * coverage);
}

// A box's shadow: the rounded box (the quad less the blur all round), its edge faded over the blur.
fn box_shadow(in: VertexOutput) -> vec4<f32> {
    let size = in.style.xy;
    let blur = in.style.w;
    let d = sd_round_box((in.local - vec2<f32>(0.5)) * size, size * 0.5 - vec2<f32>(blur), in.radii);
    return vec4<f32>(in.color.rgb, in.color.a * (1.0 - smoothstep(-blur, blur, d)));
}

// A glyph filled with a gradient down its text's box (`Text::gradient`): `color` at the top, `color2` at the
// bottom and, when `style.w` is set, `border` at `style.z` between; the box is `style.xy`, window pixels.
// Mixed in the display encoding, as a page mixes a gradient.
fn gradient_glyph(in: VertexOutput) -> vec4<f32> {
    let coverage = textureSampleLevel(atlas, atlas_sampler, in.uv, 0.0).r;
    let t = clamp((at(in).y - in.style.x) / max(in.style.y - in.style.x, 1e-3), 0.0, 1.0);
    var a = in.color;
    var b = in.color2;
    var u = t;
    if (in.style.w > 0.5) {
        let m = in.style.z;
        if (t < m) {
            b = in.border;
            u = t / max(m, 1e-5);
        } else {
            a = in.border;
            u = (t - m) / max(1.0 - m, 1e-5);
        }
    }
    let rgb = mix(a.rgb, b.rgb, u);
    return vec4<f32>(rgb, mix(a.a, b.a, u) * coverage);
}

// How much of this pixel the rounded clip lets through (`TextRenderer::set_round_clip`): 1 inside, 0 outside,
// antialiased over the edge; 1 when there is none.
fn round_clip(in: VertexOutput) -> f32 {
    if (max(max(in.clip_radii.x, in.clip_radii.y), max(in.clip_radii.z, in.clip_radii.w)) <= 0.0) {
        return 1.0;
    }
    let lo = in.clip_rect.xy;
    let hi = in.clip_rect.zw;
    let half = max((hi - lo) * 0.5, vec2<f32>(0.0));
    let r = min(in.clip_radii, vec4<f32>(min(half.x, half.y)));
    let d = sd_round_box(at(in) - (lo + hi) * 0.5, half, r);
    return clamp(0.5 - d, 0.0, 1.0);
}

fn shade(in: VertexOutput) -> vec4<f32> {
    let c = shade_unclipped(in);
    return vec4<f32>(c.rgb, c.a * round_clip(in));
}

fn shade_unclipped(in: VertexOutput) -> vec4<f32> {
    // The atlas is single-channel coverage, not colour: it says how much of this pixel the glyph
    // covers, and the text's own colour says what to paint there. Sampled first, before the branches
    // on this vertex's mode: after a return on a per-vertex value the browser's WGSL compiler (Tint)
    // holds an implicit-derivative sample to be in non-uniform control flow and refuses the whole
    // shader — no text, no UI box on any web page. Naga accepts it, so only a browser showed it.
    let coverage = textureSample(atlas, atlas_sampler, in.uv).r;
    if (in.modes.x > 2.5) {
        return gradient_glyph(in);
    }
    // Cut to the clipping node's box (`TextRenderer::set_clip`).
    if (in.modes.x > 0.5 && outside_clip(in)) {
        discard;
    }
    if (in.modes.x > 1.5) {
        return box_shadow(in);
    }
    if (in.modes.x > 0.5) {
        return styled_box(in);
    }
    return vec4<f32>(in.color.rgb, in.color.a * coverage);
}

// The entry for a linear target (the scene's HDR frame; an sRGB output, which encodes in hardware): `shade`
// works in the display encoding, so its colour is decoded, once.
@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let c = shade(in);
    return vec4<f32>(srgb_to_linear(c.rgb), c.a);
}

// The overlay's entry for a target that is NOT sRGB (`fs_main_encoded`): the post chain's output there is
// already encoded, and `shade`'s colour is too.
fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let lo = c * 12.92;
    let hi = 1.055 * pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(hi, lo, c <= vec3<f32>(0.0031308));
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((max(c, vec3<f32>(0.0)) + 0.055) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

@fragment
fn fs_main_encoded(in: VertexOutput) -> @location(0) vec4<f32> {
    return shade(in);
}

// The overlay's two big kinds of quad, each with a pipeline of its own (`TextRenderer::draw_overlay` draws a
// run of them with it): the same arithmetic as `shade` takes for them, without the rest of `shade` — the atlas
// read, the other kinds' branches. A panel's shadow covers more of the screen than the panel, and in the one
// shader it paid for everything a glyph and a styled box need: a third of a phone's HUD (Adreno 618, Aevum,
// 2026-12-02).

fn outside_clip(in: VertexOutput) -> bool {
    let p = at(in);
    return p.x < in.clip_rect.x || p.y < in.clip_rect.y || p.x >= in.clip_rect.z || p.y >= in.clip_rect.w;
}

fn shade_shadow(in: VertexOutput) -> vec4<f32> {
    if (outside_clip(in)) {
        discard;
    }
    let c = box_shadow(in);
    return vec4<f32>(c.rgb, c.a * round_clip(in));
}

fn shade_box(in: VertexOutput) -> vec4<f32> {
    if (outside_clip(in)) {
        discard;
    }
    let c = styled_box(in);
    return vec4<f32>(c.rgb, c.a * round_clip(in));
}

@fragment
fn fs_shadow(in: VertexOutput) -> @location(0) vec4<f32> {
    let c = shade_shadow(in);
    return vec4<f32>(srgb_to_linear(c.rgb), c.a);
}

@fragment
fn fs_shadow_encoded(in: VertexOutput) -> @location(0) vec4<f32> {
    return shade_shadow(in);
}

@fragment
fn fs_box(in: VertexOutput) -> @location(0) vec4<f32> {
    let c = shade_box(in);
    return vec4<f32>(srgb_to_linear(c.rgb), c.a);
}

@fragment
fn fs_box_encoded(in: VertexOutput) -> @location(0) vec4<f32> {
    return shade_box(in);
}
