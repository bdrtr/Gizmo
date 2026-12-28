// One quad per sprite, from an instance buffer. No vertex buffer: the CPU has already put the four
// corners in clip space (with the UNJITTERED view-projection, so a sprite drawn after TAA does not
// shimmer by the jitter), and this shader only picks one.
//
// The corners are in image order — top-left, top-right, bottom-left, bottom-right — so the corner
// index alone says where in the image a vertex samples; flipping is already folded into `uv`.
//
// A LIT world sprite (`Sprite::lit`) also carries its plane in world space — a corner and the two
// edges from it — and `fs_lit`, the world pipeline's entry, lights it with the scene's own lights:
// the view's `SceneUniforms` (the same ranked array, sun and camera the 3D passes read), the same
// falloff and cone (`gizmo::common`), the Lambert 1/PI a matte surface gets, over an ambient that is
// white unless the game darkens it (`SpriteAmbient`), shaded by the `LightOccluder2D`s between it and
// each point or spot light in the world's XY plane. An unlit sprite, and every screen sprite, is
// drawn in its own colours, by either entry. Group 1 is read by `fs_lit` alone, so the overlay's
// pipelines, which draw screen sprites with `fs_main`, do not carry it.

#import gizmo::common::{SceneUniforms, light_falloff, spot_cone}

@group(1) @binding(0)
var<uniform> scene: SceneUniforms;
// rgb = `SpriteAmbient`, w = how many occluder edges this frame has.
@group(1) @binding(1)
var<uniform> sprite_ambient: vec4<f32>;
// `LightOccluder2D` edges in the world's XY plane, (a.x, a.y, b.x, b.y); each one's occluder index,
// its top bit set when that occluder is closed. Four ids to a vec4.
@group(1) @binding(2)
var<uniform> occluder_edges: array<vec4<f32>, 256>;
@group(1) @binding(3)
var<uniform> occluder_ids: array<vec4<u32>, 64>;

fn occluder_id(i: u32) -> u32 {
    return occluder_ids[i / 4u][i % 4u];
}

// Whether the segment p→q crosses the segment a→b, its end q excluded and its start barely past p
// (a pixel on an outline is not shadowed by that outline).
fn segments_cross(p: vec2<f32>, q: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> bool {
    let d1 = q - p;
    let d2 = b - a;
    let den = d1.x * d2.y - d1.y * d2.x;
    if (abs(den) < 1.0e-8) {
        return false;
    }
    let ap = a - p;
    let t = (ap.x * d2.y - ap.y * d2.x) / den;
    let u = (ap.x * d1.y - ap.y * d1.x) / den;
    return t > 1.0e-4 && t < 1.0 && u >= 0.0 && u <= 1.0;
}

// Which closed occluders `p` is inside, one bit each: the even-odd count of their edges a ray to +x
// crosses. A pixel inside an occluder is not in that occluder's own shadow.
fn inside_occluders(p: vec2<f32>, count: u32) -> u32 {
    var mask = 0u;
    for (var i = 0u; i < count; i++) {
        let id = occluder_id(i);
        if ((id & 0x80000000u) == 0u) {
            continue;
        }
        let e = occluder_edges[i];
        if ((e.y > p.y) != (e.w > p.y)) {
            let x = e.x + (p.y - e.y) / (e.w - e.y) * (e.z - e.x);
            if (x > p.x) {
                mask = mask ^ (1u << (id & 31u));
            }
        }
    }
    return mask;
}

// Whether an occluder stands between `p` and a light at `light`, both in the XY plane — those `p`
// is inside left out.
fn occluded(p: vec2<f32>, light: vec2<f32>, count: u32, inside: u32) -> bool {
    for (var i = 0u; i < count; i++) {
        let id = occluder_id(i);
        if ((inside & (1u << (id & 31u))) != 0u && (id & 0x80000000u) != 0u) {
            continue;
        }
        let e = occluder_edges[i];
        if (segments_cross(p, light, e.xy, e.zw)) {
            return true;
        }
    }
    return false;
}

@group(0) @binding(0)
var image: texture_2d<f32>;
@group(0) @binding(1)
var image_sampler: sampler;
// The image's normal map (`set_sprite_normal_map`): tangent-space, linear — red right, green up,
// blue out of the picture. A flat 1×1 for an image without one.
@group(0) @binding(2)
var normal_map: texture_2d<f32>;

struct SpriteInstance {
    @location(0) top_left: vec4<f32>,
    @location(1) top_right: vec4<f32>,
    @location(2) bottom_left: vec4<f32>,
    @location(3) bottom_right: vec4<f32>,
    // (u0, v0, u1, v1): u0/v0 at the top-left corner, u1/v1 at the bottom-right.
    @location(4) uv: vec4<f32>,
    @location(5) color: vec4<f32>,
    // The top-left corner in world space, `w` = 1 for a lit sprite; the edges to the top-right and
    // bottom-left corners. Zero for a screen sprite.
    @location(6) world_origin: vec4<f32>,
    @location(7) world_u: vec4<f32>,
    @location(8) world_v: vec4<f32>,
    // A screen sprite's clip, window pixels (x0, y0, x1, y1), and its corner radii: the UI node that clips it.
    @location(9) clip_rect: vec4<f32>,
    @location(10) clip_radii: vec4<f32>,
    // `Sprite::flash`: a colour laid over the image, `w` how much of it.
    @location(11) flash: vec4<f32>,
    // `SpriteFill::Tile`: the top-left and the bottom-right corner in the pattern, counted in repeats
    // of the image's part `uv`. All zero when the image is not repeated.
    @location(12) repeat: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) world: vec3<f32>,
    @location(3) normal: vec3<f32>,
    @location(4) lit: f32,
    // The picture's right and up in the world, a flip already folded in: the normal map's frame.
    @location(5) tangent: vec3<f32>,
    @location(6) bitangent: vec3<f32>,
    @location(7) @interpolate(flat) clip_rect: vec4<f32>,
    @location(8) @interpolate(flat) clip_radii: vec4<f32>,
    @location(9) @interpolate(flat) flash: vec4<f32>,
    // The part of the image that repeats, and whether it does: 0 not, 1 with hard texels, 2 smoothly.
    @location(10) @interpolate(flat) part: vec4<f32>,
    @location(11) @interpolate(flat) tiling: f32,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: SpriteInstance) -> VertexOutput {
    // Two triangles over corners 0 1 2 / 2 1 3. Culling is off, so the winding is documentation;
    // a mirrored sprite (negative scale) is still a sprite.
    var order = array<u32, 6>(0u, 1u, 2u, 2u, 1u, 3u);
    let k = order[vi];
    var corners = array<vec4<f32>, 4>(inst.top_left, inst.top_right, inst.bottom_left, inst.bottom_right);
    let c = vec2<f32>(f32(k & 1u), f32(k >> 1u));

    var out: VertexOutput;
    out.clip = corners[k];
    // Of a repeated image, `uv` counts repeats.
    let tiled = inst.repeat.x != inst.repeat.z;
    let span = select(inst.uv, inst.repeat, tiled);
    out.uv = mix(span.xy, span.zw, c);
    out.part = inst.uv;
    out.tiling = select(0.0, 1.0 + inst.world_u.w, tiled);
    out.flash = inst.flash;
    out.color = inst.color;
    out.world = inst.world_origin.xyz + inst.world_u.xyz * c.x + inst.world_v.xyz * c.y;
    out.normal = cross(inst.world_u.xyz, inst.world_v.xyz);
    out.lit = inst.world_origin.w;
    // `world_u` runs right along the image and `world_v` down it; a flipped sprite has its uv
    // reversed, and its normal map's right or up with it.
    let flip = vec2<f32>(select(1.0, -1.0, span.z < span.x), select(1.0, -1.0, span.w < span.y));
    out.clip_rect = inst.clip_rect;
    out.clip_radii = inst.clip_radii;
    out.tangent = inst.world_u.xyz * flip.x;
    out.bitangent = -inst.world_v.xyz * flip.y;
    return out;
}

// A repeated image at `t` repeats into its pattern; `dx` and `dy` are how `t` changes to the next pixel.
//
// Each repeat is sampled from its own texels: no closer to the part's edge than the centre of the
// outermost texel of the level sampled, so the sheet's next cell does not show in the seams. Under a
// smooth filter the half texel left at each edge fades into the opposite edge's, as a repeating
// sampler blends them — which could not be asked for a part of an image.
fn repeated(tex: texture_2d<f32>, t: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, part: vec4<f32>, tiling: f32) -> vec4<f32> {
    let span = part.zw - part.xy;
    let gx = dx * span;
    let gy = dy * span;
    let texels = vec2<f32>(textureDimensions(tex));
    let blended = tiling > 1.5;
    var wide = 1.0;
    if (blended) {
        wide = exp2(ceil(log2(max(max(length(gx * texels), length(gy * texels)), 1.0))));
    }
    let rim = min(0.5 * wide / texels, abs(span) * 0.25);
    let p = fract(t) * span;
    let q = clamp(p, rim, span - rim);
    let near = textureSampleGrad(tex, image_sampler, part.xy + q, gx, gy);
    let w = clamp(max(rim - p, p - (span - rim)) / (2.0 * rim), vec2<f32>(0.0), vec2<f32>(0.5));
    if (!blended || max(w.x, w.y) <= 0.0) {
        return near;
    }
    let o = select(rim, span - rim, p < span * 0.5);
    let across = textureSampleGrad(tex, image_sampler, part.xy + vec2<f32>(o.x, q.y), gx, gy);
    let below = textureSampleGrad(tex, image_sampler, part.xy + vec2<f32>(q.x, o.y), gx, gy);
    let corner = textureSampleGrad(tex, image_sampler, part.xy + o, gx, gy);
    return mix(mix(near, across, w.x), mix(below, corner, w.x), w.y);
}

// The image's texel here. The implicit-derivative sample and the derivatives come before the branch:
// both must be in uniform control flow (WGSL's rule, which a browser enforces).
fn texel(tex: texture_2d<f32>, in: VertexOutput) -> vec4<f32> {
    let plain = textureSample(tex, image_sampler, in.uv);
    let dx = dpdx(in.uv);
    let dy = dpdy(in.uv);
    if (in.tiling < 0.5) {
        return plain;
    }
    return repeated(tex, in.uv, dx, dy, in.part, in.tiling);
}

fn flashed(c: vec3<f32>, flash: vec4<f32>) -> vec3<f32> {
    return mix(c, flash.rgb, clamp(flash.w, 0.0, 1.0));
}

const PI: f32 = 3.14159265;

// The world pipeline's entry: an unlit sprite as `fs_main` draws it, a lit one lit — see the top.
@fragment
fn fs_lit(in: VertexOutput) -> @location(0) vec4<f32> {
    let base = texel(image, in) * in.color;
    // Sampled before any branch on the pixel, see `texel`.
    let mapped = texel(normal_map, in).xyz * 2.0 - 1.0;
    if (in.lit < 0.5) {
        return vec4<f32>(flashed(base.rgb, in.flash), base.a);
    }
    // The face toward the camera: a sprite is seen from either side. Then the normal map, in the
    // frame of the picture's right, up and that face.
    var face = normalize(in.normal);
    if (dot(face, scene.camera_pos.xyz - in.world) < 0.0) {
        face = -face;
    }
    let n = normalize(normalize(in.tangent) * mapped.x + normalize(in.bitangent) * mapped.y + face * mapped.z);
    var light = sprite_ambient.rgb;
    if (scene.sun_direction.w > 0.5) {
        let l = normalize(-scene.sun_direction.xyz);
        light += scene.sun_color.rgb * scene.sun_color.w * max(dot(n, l), 0.0) / PI;
    }
    let edges = min(u32(sprite_ambient.w), 256u);
    let inside = inside_occluders(in.world.xy, edges);
    let count = min(scene.num_lights, 256u);
    for (var i = 0u; i < count; i++) {
        let ld = scene.lights[i];
        let kind = u32(ld.params.y + 0.5);
        var l = vec3<f32>(0.0);
        var atten = 1.0;
        if (kind == 2u) {
            l = normalize(-ld.direction.xyz);
        } else if (kind <= 1u) {
            let to_light = ld.position.xyz - in.world;
            let d = length(to_light);
            l = to_light / max(d, 1.0e-4);
            atten = light_falloff(d, ld.color.a).x;
            if (kind == 1u) {
                atten *= spot_cone(ld, -l);
            }
            // 2D shadow: an occluder between this pixel and the light, in the XY plane.
            if (atten > 0.0 && edges > 0u && occluded(in.world.xy, ld.position.xy, edges, inside)) {
                continue;
            }
        } else {
            // A rectangle light's area integral is not here yet; it lights 3D surfaces only.
            continue;
        }
        light += ld.color.rgb * ld.position.w * atten * max(dot(n, l), 0.0) / PI;
    }
    return vec4<f32>(flashed(base.rgb * light, in.flash), base.a);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let c = texel(image, in) * in.color;
    return vec4<f32>(flashed(c.rgb, in.flash), c.a * clipped(in));
}

// How much of this pixel the clip lets through (`SpriteRenderer::set_clip`): 0 outside its rectangle, and
// with radii, its corners rounded and their edge antialiased — CSS's `overflow: hidden` with `border-radius`.
fn clipped(in: VertexOutput) -> f32 {
    let p = in.clip.xy;
    let lo = in.clip_rect.xy;
    let hi = in.clip_rect.zw;
    if (p.x < lo.x || p.y < lo.y || p.x >= hi.x || p.y >= hi.y) {
        return 0.0;
    }
    let r4 = in.clip_radii;
    if (max(max(r4.x, r4.y), max(r4.z, r4.w)) <= 0.0) {
        return 1.0;
    }
    let half = (hi - lo) * 0.5;
    let q = p - (lo + hi) * 0.5;
    let r = min(select(select(r4.w, r4.z, q.x > 0.0), select(r4.x, r4.y, q.x > 0.0), q.y < 0.0), min(half.x, half.y));
    let d2 = abs(q) - half + vec2<f32>(r);
    let d = length(max(d2, vec2<f32>(0.0))) + min(max(d2.x, d2.y), 0.0) - r;
    return clamp(0.5 - d, 0.0, 1.0);
}

// The overlay's entry for a target that is NOT sRGB: the post chain's output there is already
// encoded, so a linear colour written raw would come out too dark. An sRGB target encodes in
// hardware and uses the plain entry.
fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let lo = c * 12.92;
    let hi = 1.055 * pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(hi, lo, c <= vec3<f32>(0.0031308));
}

@fragment
fn fs_main_encoded(in: VertexOutput) -> @location(0) vec4<f32> {
    let c = texel(image, in) * in.color;
    return vec4<f32>(linear_to_srgb(flashed(c.rgb, in.flash)), c.a * clipped(in));
}
