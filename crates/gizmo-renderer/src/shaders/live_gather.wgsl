// A live irradiance volume (`gizmo_renderer::live_irradiance`), the two compute ends of it: what a probe sees
// of the scene put away as surfaces, and a probe's light worked out from those surfaces once they are lit
// (`live_light.wgsl`).

const FACE: u32 = 16u;
const TEXELS: u32 = 1536u;

fn face_dir(face: u32, uv: vec2<f32>) -> vec3<f32> {
    let sc = uv.x * 2.0 - 1.0;
    let tc = uv.y * 2.0 - 1.0;
    switch face {
        case 0u: { return normalize(vec3<f32>(1.0, -tc, -sc)); }
        case 1u: { return normalize(vec3<f32>(-1.0, -tc, sc)); }
        case 2u: { return normalize(vec3<f32>(sc, 1.0, tc)); }
        case 3u: { return normalize(vec3<f32>(sc, -1.0, -tc)); }
        case 4u: { return normalize(vec3<f32>(sc, -tc, 1.0)); }
        default: { return normalize(vec3<f32>(-sc, -tc, -1.0)); }
    }
}

// ── A face's G-buffer into its surfaces ─────────────────────────────────────────────────────────
@group(0) @binding(0) var t_albedo: texture_2d<f32>;
@group(0) @binding(1) var t_normal: texture_2d<f32>;
// Relative to the probe, `w` as `gbuffer.wgsl` packs it.
@group(0) @binding(2) var t_position: texture_2d<f32>;
@group(0) @binding(3) var t_tangent: texture_2d<f32>;
@group(0) @binding(4) var t_emissive: texture_2d<f32>;
@group(0) @binding(5) var t_depth: texture_depth_2d;
// The same view's depth with the back faces of one-sided surfaces drawn too.
@group(0) @binding(6) var t_backs: texture_depth_2d;
// Four words a texel: albedo (24 bits), how much of it is the back of something (7), whether shadows fall on
// it (1); its normal, octahedral; and its distance (0: nothing there) and own light, as halves.
@group(0) @binding(7) var<storage, read_write> surfaces: array<vec4<u32>>;
// x = the surfaces' first texel, y = the face.
@group(0) @binding(8) var<uniform> face_job: vec4<u32>;

fn octahedral(n: vec3<f32>) -> vec2<f32> {
    let p = n.xy / max(abs(n.x) + abs(n.y) + abs(n.z), 1e-6);
    if (n.z >= 0.0) {
        return p;
    }
    return (1.0 - abs(p.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
}

@compute @workgroup_size(8, 8)
fn cs_gather(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(t_albedo);
    let taps = max(size / FACE, vec2<u32>(1u));
    var albedo = vec3<f32>(0.0);
    var emitted = vec3<f32>(0.0);
    var far = 0.0;
    var seen = 0.0;
    var back = 0.0;
    var unshadowed = 0.0;
    // A capture's picture is the cube's face mirrored left to right (`irradiance_bake.wgsl`).
    let first = vec2<u32>((FACE - 1u - id.x) * taps.x, id.y * taps.y);
    for (var j = 0u; j < taps.y; j++) {
        for (var i = 0u; i < taps.x; i++) {
            let at = first + vec2<u32>(i, j);
            // By the distance along the view, the near plane at 5 cm, as `irradiance_bake.wgsl` has it.
            let shown = 0.05 / max(1.0 - textureLoad(t_depth, at, 0), 1e-6);
            let any = 0.05 / max(1.0 - textureLoad(t_backs, at, 0), 1e-6);
            back += select(0.0, 1.0, any < shown * 0.98);
            let p = textureLoad(t_position, at, 0);
            if (abs(p.w) < 0.5) {
                continue;
            }
            let base = textureLoad(t_albedo, at, 0).rgb;
            let own = textureLoad(t_emissive, at, 0);
            seen += 1.0;
            far += length(p.xyz);
            unshadowed += select(0.0, 1.0, own.w < 0.0);
            if (abs(p.w) > 150.0) {
                // A baked-lit surface: the light it was baked with, which no light of the frame changes.
                emitted += own.rgb + textureLoad(t_tangent, at, 0).rgb * base;
            } else {
                emitted += own.rgb;
                albedo += base;
            }
        }
    }
    let count = f32(taps.x * taps.y);
    let out = face_job.x + face_job.y * FACE * FACE + id.y * FACE + id.x;
    let inside = u32(round(back / count * 127.0)) << 24u;
    if (seen == 0.0) {
        surfaces[out] = vec4<u32>(inside, 0u, 0u, 0u);
        return;
    }
    // Where it is and which way it faces are one pixel's, the one nearest the middle distance: between a pole
    // and the wall behind it there is nothing.
    far /= seen;
    var best = 1e30;
    var nearest = 1e30;
    var farthest = 0.0;
    var point = vec3<f32>(0.0);
    var normal = vec3<f32>(0.0, 1.0, 0.0);
    for (var j = 0u; j < taps.y; j++) {
        for (var i = 0u; i < taps.x; i++) {
            let at = first + vec2<u32>(i, j);
            let p = textureLoad(t_position, at, 0);
            let d = length(p.xyz);
            if (abs(p.w) < 0.5) {
                continue;
            }
            nearest = min(nearest, d);
            farthest = max(farthest, d);
            if (abs(d - far) < best) {
                best = abs(d - far);
                point = p.xyz;
                normal = textureLoad(t_normal, at, 0).xyz;
            }
        }
    }
    normal = normalize(normal);
    // Its distance is where the middle of the texel looks at that pixel's plane, and not the pixel's own: of a
    // floor seen aslant the two are far apart, and the one would put it under itself, in its own shadow.
    let middle = face_dir(face_job.y, (vec2<f32>(id.xy) + 0.5) / f32(FACE));
    let facing = dot(middle, normal);
    var distance = length(point);
    if (facing < -1e-3) {
        distance = clamp(dot(point, normal) / facing, nearest, farthest);
    }
    let colour = vec3<u32>(round(clamp(albedo / count, vec3<f32>(0.0), vec3<f32>(1.0)) * 255.0));
    let light = clamp(emitted / count, vec3<f32>(0.0), vec3<f32>(60000.0));
    surfaces[out] = vec4<u32>(
        colour.r | (colour.g << 8u) | (colour.b << 16u) | inside | select(0u, 0x80000000u, unshadowed > 0.5 * seen),
        pack2x16snorm(octahedral(normal)),
        pack2x16float(vec2<f32>(min(distance, 60000.0), light.r)),
        pack2x16float(light.gb),
    );
}

// ── The lit surfaces into the probes ────────────────────────────────────────────────────────────
struct Row {
    // xyz = where the probe is, w = its place among the surfaces.
    place: vec4<f32>,
    // x = its place among the probes the lighting reads, y = how much of the new light it takes.
    probe: vec4<f32>,
    // xyz = the volume's ambient, a radiance.
    ambient: vec4<f32>,
    spare: vec4<f32>,
};

// A probe a row, its texels along it: rgb = the light the surface there sends, a = how much of it is a back.
@group(0) @binding(9) var t_lit: texture_2d<f32>;
@group(0) @binding(10) var<storage, read> rows: array<Row>;
// Every probe's 28 floats, laid out as `SHCoeffs::to_gpu_data`.
@group(0) @binding(11) var<storage, read_write> probes: array<f32>;

const THREADS: u32 = 64u;
var<workgroup> partial: array<array<vec3<f32>, 9>, 64>;
var<workgroup> partial_back: array<f32, 64>;

// As `irradiance_bake.wgsl`'s `cs_project`, a probe a workgroup.
@compute @workgroup_size(64)
fn cs_project(@builtin(local_invocation_index) t: u32, @builtin(workgroup_id) group: vec3<u32>) {
    var c: array<vec3<f32>, 9>;
    var back = 0.0;
    for (var i = t; i < TEXELS; i += THREADS) {
        let k = i % (FACE * FACE);
        let uv = (vec2<f32>(vec2<u32>(k % FACE, k / FACE)) + 0.5) / f32(FACE);
        let st = uv * 2.0 - 1.0;
        let d = face_dir(i / (FACE * FACE), uv);
        let w = 4.0 / f32(FACE * FACE) / pow(1.0 + dot(st, st), 1.5);
        let texel = textureLoad(t_lit, vec2<u32>(i, group.x), 0);
        let radiance = texel.rgb * w;
        back += texel.a * w;
        c[0] += radiance * 0.282095;
        c[1] += radiance * (0.488603 * d.y);
        c[2] += radiance * (0.488603 * d.z);
        c[3] += radiance * (0.488603 * d.x);
        c[4] += radiance * (1.092548 * d.x * d.y);
        c[5] += radiance * (1.092548 * d.y * d.z);
        c[6] += radiance * (0.315392 * (3.0 * d.z * d.z - 1.0));
        c[7] += radiance * (1.092548 * d.x * d.z);
        c[8] += radiance * (0.546274 * (d.x * d.x - d.y * d.y));
    }
    partial[t] = c;
    partial_back[t] = back;
    workgroupBarrier();
    if (t != 0u) {
        return;
    }
    var sum: array<vec3<f32>, 9>;
    var backs = 0.0;
    for (var j = 0u; j < THREADS; j++) {
        backs += partial_back[j];
        for (var k = 0u; k < 9u; k++) {
            sum[k] += partial[j][k];
        }
    }
    let row = rows[group.x];
    sum[0] += row.ambient.xyz * 3.5449077;
    let base = u32(row.probe.x) * 28u;
    let taken = row.probe.y;
    if (taken <= 0.0) {
        return;
    }
    for (var k = 0u; k < 9u; k++) {
        var band = 1.0;
        if (k >= 4u) {
            band = 0.25;
        } else if (k >= 1u) {
            band = 2.0 / 3.0;
        }
        let at = base + k * 3u;
        let before = vec3<f32>(probes[at], probes[at + 1u], probes[at + 2u]);
        // (A first light takes nothing of what was there, whatever it was.)
        let now = select(mix(before, sum[k] * band, taken), sum[k] * band, taken >= 1.0);
        probes[at] = now.x;
        probes[at + 1u] = now.y;
        probes[at + 2u] = now.z;
    }
    probes[base + 27u] = select(0.0, 1.0, backs > 3.14159265);
}
