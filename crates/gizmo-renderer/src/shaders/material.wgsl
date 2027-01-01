#define_import_path gizmo::material

// The engine's own material: its bind group (group 1), as `AssetManager::material` fills
// it, and the instance's values, turned into a `gizmo::surface::Surface`. The G-buffer and the
// forward shader both come here, so a map or a material knob cannot work on one path and not on the
// other. `shader.wgsl` read only the base colour for as long as both existed, which is how normal
// maps never reached a browser. A game's own surface can start from it with `standard_surface`.

#import gizmo::surface::{Surface, SurfaceInput}

// Per-material scalar params (group 1, binding 6). Mirrors `gpu_types::MaterialParams`.
struct MaterialParams {
    // xyz = emissive factor (linear), w = normal-map scale.
    emissive_and_normal_scale: vec4<f32>,
    // x = occlusion (AO) strength; y = UV rotation (radians); zw = UV offset.
    occlusion_uv_rot_offset: vec4<f32>,
    // xy = UV scale; z = alpha cutoff (glTF Mask; 0 = no cutout); w = lightmap strength (0 = none).
    uv_scale: vec4<f32>,
    // x = how deep the height map's black lies under its white, metres (0 = no height map).
    relief: vec4<f32>,
};

@group(1) @binding(0) var t_diffuse:  texture_2d<f32>;
@group(1) @binding(1) var s_diffuse:  sampler;
@group(1) @binding(2) var t_normal:   texture_2d<f32>;
// r=occlusion, g=roughness, b=metallic: glTF's ORM, and a=height (`relief_at`). The group has no occlusion texture of its own —
// WebGPU's 16 textures a stage had one left on the forward-only path — and a material's occlusion map
// is drawn into this one's red, its height map into the alpha (`material_pack.rs`).
@group(1) @binding(3) var t_mr:       texture_2d<f32>;
@group(1) @binding(4) var t_emissive: texture_2d<f32>;
// The surface's own textures, one per layer (`MaterialMaps::surface`): what a custom surface or a
// shader graph samples beyond the engine's maps. Colours, read from sRGB as a base colour is.
@group(1) @binding(5) var t_surface:  texture_2d_array<f32>;
@group(1) @binding(6) var<uniform> material: MaterialParams;
@group(1) @binding(7) var t_lightmap: texture_2d<f32>; // baked light, linear, at the second UV set
// The texture pool's array (`texture_pool`): a pooled material's base colour is one of its layers.
@group(1) @binding(8) var t_pool: texture_2d_array<f32>;

// The base colour at `uv`: the material's own texture, or, for `layer` above zero, layer `layer - 1`
// of its texture pool's array (`InstanceRaw::texture`). Both are sampled and one chosen: a branch on
// a per-instance value would put the sample in non-uniform control flow, where implicit derivatives
// are not allowed, and the one not wanted is a 1×1 placeholder — the material's own slot holds one
// in a pooled material, the pool's in any other.
fn base_colour(uv: vec2<f32>, layer: u32) -> vec4<f32> {
    let own = textureSample(t_diffuse, s_diffuse, uv);
    let pooled = textureSample(t_pool, s_diffuse, uv, i32(max(layer, 1u) - 1u));
    return select(own, pooled, layer > 0u);
}

// The material's baked light where its lightmap puts `lightmap_uv` (the vertex's second UV set,
// untransformed): rgb the light, times the material's strength, and `w` 1 when the material has a
// lightmap at all. With one, that light stands in for the ambient and the irradiance volume — both
// paths do the same with it (`gbuffer.wgsl` and `deferred_lighting.wgsl`, `shader.wgsl`).
//
// Sampled whatever the strength, and the result chosen after (`base_colour`'s rule): a sample after a
// return on the material's strength is in non-uniform control flow to the browser's WGSL compiler
// (Tint), which then refuses the whole lit shader — every forward pipeline of a page invalid, a game
// that never drew a frame. A material without a lightmap has a 1×1 placeholder bound there.
fn baked_light(lightmap_uv: vec2<f32>) -> vec4<f32> {
    let strength = material.uv_scale.w;
    let light = textureSample(t_lightmap, s_diffuse, lightmap_uv).rgb * strength;
    return select(vec4<f32>(light, 1.0), vec4<f32>(0.0), strength <= 0.0);
}

// KHR_texture_transform: scale, then rotate, then translate the UV (matrix = translation * rotation
// * scale, per the extension's reference). For the VERTEX stage: it is linear, so it interpolates
// exactly, and a sine and a cosine per fragment took a phone from 69 fps to 44 together with the
// tangent basis below.
fn surface_uv(uv: vec2<f32>) -> vec2<f32> {
    let offset = material.occlusion_uv_rot_offset.zw;
    let rot = material.occlusion_uv_rot_offset.y;
    let s = uv * material.uv_scale.xy;
    let c = cos(rot);
    let sn = sin(rot);
    let rotated = vec2<f32>(c * s.x - sn * s.y, sn * s.x + c * s.y);
    return rotated + offset;
}

// A normal map's texel as the normal it stands for, not of unit length. One held in two channels (BC5) reads
// zero in the third, which no tangent-space normal does: it is what is left of the unit.
fn unpack_normal(texel: vec4<f32>) -> vec3<f32> {
    let n = texel.xyz * 2.0 - 1.0;
    return vec3<f32>(n.xy, select(n.z, sqrt(max(1.0 - dot(n.xy, n.xy), 0.0)), texel.z <= 0.0));
}

// Where the eye meets a surface with a height map (`MaterialMaps::height`), and what its maps are read by.
struct Relief {
    uv: vec2<f32>,
    // How the mesh's own coordinate runs across the neighbouring pixels: `uv` jumps from crest to hollow,
    // and a mip level taken from a jump is the smallest one — a line of grey along every edge.
    dx: vec2<f32>,
    dy: vec2<f32>,
    // Whether `uv` is anywhere but where the mesh put it.
    moved: bool,
    // `Surface::sun_shade` and `Surface::beyond`.
    sun_shade: f32,
    beyond: f32,
};

// A surface seen where its mesh is: no height map asked.
fn no_relief(uv: vec2<f32>) -> Relief {
    return Relief(uv, vec2<f32>(0.0), vec2<f32>(0.0), false, 0.0, 0.0);
}

// How far under the mesh the surface lies at `uv`: 0 at it, 1 at the height map's black.
fn sunk_at(uv: vec2<f32>, level: f32) -> f32 {
    return 1.0 - textureSampleLevel(t_mr, s_diffuse, uv, level).a;
}

// **Parallax occlusion.** The mesh stays flat; the height map says how deep the surface lies under each
// point of it, and the ray from the eye is followed down until it is under that surface: what is seen is
// the texture there. Then from there towards the sun, for the shadow a crest throws into the hollow
// beside it.
//
// How the texture lies on the surface is worked out from the triangle itself — how position and coordinate
// run across a pixel — rather than from the tangents: so the depth is in metres whatever the tiling, the
// UV transform, the instance's scale or a mirrored half, and a mesh without tangents has it too.
//
// A hollow less than a pixel across is nothing to see and costs as much to look for, so the relief lies down
// with distance and past that is not looked for at all.
fn relief_at(uv: vec2<f32>, world_position: vec3<f32>, N: vec3<f32>, to_viewer: vec3<f32>, to_sun: vec3<f32>) -> Relief {
    var out = no_relief(uv);
    // Outside the branch: derivatives are taken where every pixel of the four is.
    out.dx = dpdx(uv);
    out.dy = dpdy(uv);
    let px = dpdx(world_position);
    let py = dpdy(world_position);
    if (material.relief.x > 0.0 && dot(to_viewer, to_viewer) > 0.0) {
        let n = N / max(length(N), 1e-6);
        let view = normalize(to_viewer);
        let facing = dot(n, view);
        // The triangle's plane, times its area under the pixel.
        let plane = cross(px, py);
        let area2 = dot(plane, plane);
        // A pixel's width on the surface, the way it is not stretched by the slant.
        let pixel = sqrt(min(dot(px, px), dot(py, py)));
        let depth = material.relief.x * smoothstep(1.0, 4.0, material.relief.x / max(pixel, 1e-9));
        if (facing > 0.02 && area2 > 0.0 && depth > 0.0) {
            // Which way u and v grow along the surface, and how fast: u = dot(along_u, metres).
            let a = cross(py, plane) / area2;
            let b = cross(plane, px) / area2;
            let along_u = a * out.dx.x + b * out.dy.x;
            let along_v = a * out.dx.y + b * out.dy.y;
            // (At the very edge of a shape the ray would run on for ever: no longer than at 9 degrees.)
            let down = depth / max(facing, 0.15);
            let run = -vec2<f32>(dot(along_u, view), dot(along_v, view)) * down;

            let size = vec2<f32>(textureDimensions(t_mr));
            let sx = out.dx * size;
            let sy = out.dy * size;
            let level = max(0.25 * log2(max(dot(sx, sx) * dot(sy, sy), 1e-12)), 0.0);
            // A step a texel and a half, no more than thirty-two of them.
            let texels = length(run * size) * exp2(-level);
            let steps = clamp(ceil(texels / 1.5), 4.0, 32.0);
            var before = 0.0;
            var at = 0.0;
            for (var i = 0.0; i < steps; i += 1.0) {
                if (at >= sunk_at(uv + run * at, level)) { break; }
                before = at;
                at = min(at + 1.0 / steps, 1.0);
            }
            // Between the last step above the surface and the first under it.
            for (var i = 0; i < 4; i++) {
                let middle = 0.5 * (before + at);
                if (middle >= sunk_at(uv + run * middle, level)) { at = middle; } else { before = middle; }
            }
            out.uv = uv + run * at;
            out.moved = true;
            out.beyond = down * at;

            let sun = to_sun / max(length(to_sun), 1e-6);
            let rise = dot(n, sun);
            if (rise > 0.0 && at > 0.02) {
                let over = vec2<f32>(dot(along_u, sun), dot(along_v, sun)) * (depth / max(rise, 0.15));
                let reach = length(over * size) * exp2(-level) * at;
                let taps = clamp(ceil(reach / 1.5), 4.0, 16.0);
                var shade = 0.0;
                for (var i = 1.0; i < taps; i += 1.0) {
                    let up = at * i / taps;
                    // How far the surface stands over the ray to the sun, against how far off it is: an
                    // edge near by is sharp and a far one soft.
                    let higher = (at - up) - sunk_at(out.uv + over * up, level) - 0.01;
                    shade = max(shade, higher / up * 5.0);
                }
                out.sun_shade = clamp(shade, 0.0, 1.0);
            }
        }
    }
    return out;
}

// The material at a fragment. `uv` is `surface_uv`'s and `N`, `T`, `B` are `tangent_frame`'s,
// interpolated. Where the mesh is: `evaluate_relief` is where its height map puts it.
fn evaluate_surface(
    uv: vec2<f32>,
    base_layer: u32,
    N: vec3<f32>,
    T: vec3<f32>,
    B: vec3<f32>,
    vertex_color: vec3<f32>,
    inst_albedo: vec4<f32>,
    inst_pbr: vec4<f32>,
    inst_emissive: vec3<f32>,
) -> Surface {
    return evaluate_relief(no_relief(uv), base_layer, N, T, B, vertex_color, inst_albedo, inst_pbr, inst_emissive);
}

// `evaluate_surface` at where the eye meets the surface (`relief_at`).
fn evaluate_relief(
    relief: Relief,
    // `InstanceRaw::texture.x`: where the base colour is (`base_colour`).
    base_layer: u32,
    N: vec3<f32>,
    T: vec3<f32>,
    B: vec3<f32>,
    vertex_color: vec3<f32>,
    inst_albedo: vec4<f32>,
    inst_pbr: vec4<f32>,
    inst_emissive: vec3<f32>,
) -> Surface {
    let uv = relief.uv;
    var tex_color = base_colour(uv, base_layer);
    var normal_texel = textureSample(t_normal, s_diffuse, uv);
    var mr = textureSample(t_mr, s_diffuse, uv);
    var emissive_texel = textureSample(t_emissive, s_diffuse, uv);
    // Read again by the mesh's own derivatives where a height map moved the coordinate (`Relief::dx`).
    // Above, unconditionally, for the reason `baked_light` gives; only a material with a height map
    // pays for both.
    if (relief.moved) {
        if (base_layer > 0u) {
            tex_color = textureSampleGrad(t_pool, s_diffuse, uv, i32(base_layer - 1u), relief.dx, relief.dy);
        } else {
            tex_color = textureSampleGrad(t_diffuse, s_diffuse, uv, relief.dx, relief.dy);
        }
        normal_texel = textureSampleGrad(t_normal, s_diffuse, uv, relief.dx, relief.dy);
        mr = textureSampleGrad(t_mr, s_diffuse, uv, relief.dx, relief.dy);
        emissive_texel = textureSampleGrad(t_emissive, s_diffuse, uv, relief.dx, relief.dy);
    }

    // ── Normal map (tangent-space → world) ────────────────────────────────
    // Flat-default map (0.5,0.5,1.0) → (0,0,1) → geometric normal unchanged.
    let normal_scale = material.emissive_and_normal_scale.w;
    var ts_normal = unpack_normal(normal_texel);
    ts_normal = vec3<f32>(ts_normal.xy * normal_scale, max(ts_normal.z, 1e-4));
    let world_normal = T * ts_normal.x + B * ts_normal.y + N * ts_normal.z;

    // ── Metallic-roughness map (glTF: factor × texture) ───────────────────
    // White-default map → sampled g=b=1 → scalar factors preserved.

    // ── Ambient occlusion (glTF: 1 + strength·(ao-1)), the ORM map's red ──
    // White-default map (r=1) → ao=1 → no darkening. The G-buffer has no channel of its own for AO,
    // so it goes into the albedo, here for both paths.
    let ao_strength = material.occlusion_uv_rot_offset.x;
    let ao = 1.0 + ao_strength * (mr.r - 1.0);

    var surface: Surface;
    surface.base_color = inst_albedo.rgb * tex_color.rgb;
    // Vertex colour, taken at face value — `baked_lit.wgsl`'s rule and its reason: a source with no
    // colours is already opaque white (`gpu_types::Vertex::default`, and import normalises), so
    // rewriting a near-black colour to white only turns a surface painted black white.
    surface.albedo = surface.base_color * vertex_color * ao;
    surface.alpha = inst_albedo.a * tex_color.a;
    surface.alpha_cutoff = material.uv_scale.z;
    // Not `normalize`: a degenerate sum comes out dark, not NaN.
    surface.N = world_normal / max(length(world_normal), 1e-6);
    surface.roughness = clamp(inst_pbr.x * mr.g, 0.05, 1.0);
    surface.metallic = clamp(inst_pbr.y * mr.b, 0.0, 1.0);
    // The material's own (`Material::emissive`, per instance) plus glTF's emissiveFactor × its texture
    // (white-default map × zero factor → nothing).
    surface.emissive = inst_emissive
        + material.emissive_and_normal_scale.xyz * emissive_texel.rgb;
    surface.sun_shade = relief.sun_shade;
    surface.beyond = relief.beyond;
    return surface;
}

// The engine's material at what a game's `material_surface` is handed: what `MaterialType::Pbr`
// would have drawn there, for a surface that changes some of it. The UV transform is worked out here,
// per fragment, since the vertex stage of a custom surface cannot know what group 1 means to it.
fn standard_surface(input: SurfaceInput) -> Surface {
    return evaluate_relief(
        relief_at(surface_uv(input.uv), input.world_position, input.N, input.to_viewer, input.to_sun),
        input.base_layer,
        input.N,
        input.T,
        input.B,
        input.vertex_color,
        input.albedo,
        vec4<f32>(input.roughness, input.metallic, 0.0, 0.0),
        input.emissive,
    );
}
