#define_import_path gizmo::irradiance

// Irradiance volumes, sampled on the GPU.
//
// A direct port of `gi::ProbeGrid::sample` + `gi::SHCoeffs::evaluate`: the same trilinear blend
// over the same eight corners, the same basis constants, the same clamp to non-negative. That is
// deliberate and load-bearing — `irradiance_volumes` measures the CPU path's answers, and this has
// to reproduce them or the two paths are two features.

// No padding fields, because there is nowhere to put one: naga_oil rejects identifiers that would
// need substitution under naga's writeback rules, and both `_pad0` and `pad0` are such — the
// composer says "Composable module identifiers must not require substitution".
//
// So the fourth component of each `vec4` carries a real value instead of a pad. Only vec4s,
// and the alignment falls out rather than being arranged.
struct GiVolume {
    // xyz = the box's minimum corner, w = how far inside its faces it blends with what is there besides it.
    low_blend: vec4<f32>,
    // xyz = its maximum corner, w unused.
    high: vec4<f32>,
    // xyz = cell size, w unused.
    cell_size: vec4<f32>,
    // xyz = resolution, w = its first probe.
    resolution: vec4<u32>,
};

struct GridMeta {
    // x = how many volumes; the rest unused.
    count: vec4<u32>,
    // `irradiance::MAX_VOLUMES` places, the smallest first: `gi_sample` takes them in this order.
    volumes: array<GiVolume, 16>,
};

// 28 floats per probe: 27 coefficients (L0, 3×L1, 5×L2, three channels each) + whether it was
// baked inside something solid (1). Flat
// rather than a struct of vec3s because WGSL would pad every vec3 to 16 bytes and the Rust side
// packs them at 12.
@group(#{REFLECTION_GROUP}) @binding(0) var<storage, read> gi_probes: array<f32>;
@group(#{REFLECTION_GROUP}) @binding(1) var<uniform> gi_meta: GridMeta;

fn gi_l0(i: u32) -> vec3<f32> {
    let b = i * 28u;
    return vec3<f32>(gi_probes[b], gi_probes[b + 1u], gi_probes[b + 2u]);
}
fn gi_l1(i: u32, k: u32) -> vec3<f32> {
    let b = i * 28u + 3u + k * 3u;
    return vec3<f32>(gi_probes[b], gi_probes[b + 1u], gi_probes[b + 2u]);
}
fn gi_l2(i: u32, k: u32) -> vec3<f32> {
    let b = i * 28u + 12u + k * 3u;
    return vec3<f32>(gi_probes[b], gi_probes[b + 1u], gi_probes[b + 2u]);
}

// One probe's nine coefficient vectors, evaluated in `direction`.
fn gi_evaluate(i: u32, direction: vec3<f32>) -> vec3<f32> {
    let d = normalize(direction);

    let y0 = 0.282095;
    let y1_neg1 = 0.488603 * d.y;
    let y1_0 = 0.488603 * d.z;
    let y1_pos1 = 0.488603 * d.x;
    let y2_neg2 = 1.092548 * d.x * d.y;
    let y2_neg1 = 1.092548 * d.y * d.z;
    let y2_0 = 0.315392 * (3.0 * d.z * d.z - 1.0);
    let y2_pos1 = 1.092548 * d.x * d.z;
    let y2_pos2 = 0.546274 * (d.x * d.x - d.y * d.y);

    var r = gi_l0(i) * y0;
    r += gi_l1(i, 0u) * y1_neg1;
    r += gi_l1(i, 1u) * y1_0;
    r += gi_l1(i, 2u) * y1_pos1;
    r += gi_l2(i, 0u) * y2_neg2;
    r += gi_l2(i, 1u) * y2_neg1;
    r += gi_l2(i, 2u) * y2_0;
    r += gi_l2(i, 3u) * y2_pos1;
    r += gi_l2(i, 4u) * y2_pos2;

    // No negative light — the same clamp the CPU path ends with.
    return max(r, vec3<f32>(0.0));
}

fn gi_index(size: vec4<u32>, x: u32, y: u32, z: u32) -> u32 {
    let i = z * size.y * size.x + y * size.x + x;
    return size.w + min(i, size.x * size.y * size.z - 1u);
}

// The share of a cell's corner probe that counts: none of one baked inside something solid.
fn gi_open(size: vec4<u32>, corner: vec3<u32>) -> f32 {
    return 1.0 - gi_probes[gi_index(size, corner.x, corner.y, corner.z) * 28u + 27u];
}

// Trilinear blend of the eight surrounding probes, evaluated in `normal`.
//
// Evaluating each corner and then blending the *results* is not what the CPU path does — it blends
// the coefficients and evaluates once. For a linear operator the two agree, and SH evaluation is
// linear in the coefficients, so this is the same number with less arithmetic in the shader.
fn gi_volume(v: u32, world_pos: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    let size = gi_meta.volumes[v].resolution;
    let local = world_pos - gi_meta.volumes[v].low_blend.xyz;
    let f = max(local / gi_meta.volumes[v].cell_size.xyz - vec3<f32>(0.5), vec3<f32>(0.0));

    // `resolution - 2` is the last cell's low corner. `max(res, 2) - 2` rather than a saturating
    // subtract: a one-probe axis would wrap to a huge u32 and index out of the buffer.
    let hi = max(size.xyz, vec3<u32>(2u)) - vec3<u32>(2u);
    let i0 = min(vec3<u32>(u32(f.x), u32(f.y), u32(f.z)), hi);
    let t = clamp(f - vec3<f32>(f32(i0.x), f32(i0.y), f32(i0.z)), vec3<f32>(0.0), vec3<f32>(1.0));

    let c000 = gi_evaluate(gi_index(size, i0.x, i0.y, i0.z), normal);
    let c100 = gi_evaluate(gi_index(size, i0.x + 1u, i0.y, i0.z), normal);
    let c010 = gi_evaluate(gi_index(size, i0.x, i0.y + 1u, i0.z), normal);
    let c110 = gi_evaluate(gi_index(size, i0.x + 1u, i0.y + 1u, i0.z), normal);
    let c001 = gi_evaluate(gi_index(size, i0.x, i0.y, i0.z + 1u), normal);
    let c101 = gi_evaluate(gi_index(size, i0.x + 1u, i0.y, i0.z + 1u), normal);
    let c011 = gi_evaluate(gi_index(size, i0.x, i0.y + 1u, i0.z + 1u), normal);
    let c111 = gi_evaluate(gi_index(size, i0.x + 1u, i0.y + 1u, i0.z + 1u), normal);

    // With a corner in a wall, the blend of the others by what each had; of a cell all in one, as it is.
    var open: array<f32, 8>;
    var all_open = 0.0;
    for (var k = 0u; k < 8u; k++) {
        open[k] = gi_open(size, i0 + vec3<u32>(k & 1u, (k >> 1u) & 1u, k >> 2u));
        all_open += open[k];
    }
    if (all_open < 7.5) {
        let light = array<vec3<f32>, 8>(c000, c100, c010, c110, c001, c101, c011, c111);
        var sum = vec3<f32>(0.0);
        var total = 0.0;
        for (var k = 0u; k < 8u; k++) {
            let far = vec3<f32>(vec3<u32>(k & 1u, (k >> 1u) & 1u, k >> 2u));
            // (never quite none: a place right at a buried probe takes the open ones all the same)
            let share = max(mix(1.0 - t, t, far), vec3<f32>(1e-3));
            let weight = share.x * share.y * share.z * open[k];
            sum += light[k] * weight;
            total += weight;
        }
        if (total > 0.0) {
            return sum / total;
        }
    }

    let c00 = mix(c000, c100, t.x);
    let c01 = mix(c001, c101, t.x);
    let c10 = mix(c010, c110, t.x);
    let c11 = mix(c011, c111, t.x);
    let c0 = mix(c00, c10, t.y);
    let c1 = mix(c01, c11, t.y);
    return mix(c0, c1, t.z);
}

// The light at a place: of the volumes it is in, the smallest first, each over what the ones before it left,
// and fading out over its blend distance towards its faces; in none, of the nearest. One volume lights
// everything, as far from it as may be.
fn gi_sample(world_pos: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    let count = gi_meta.count.x;
    if (count == 0u) {
        return vec3<f32>(0.0);
    }
    if (count == 1u) {
        return gi_volume(0u, world_pos, normal);
    }
    var light = vec3<f32>(0.0);
    var left = 1.0;
    var nearest = 1e30;
    for (var v = 0u; v < count; v++) {
        let blend = gi_meta.volumes[v].low_blend.w;
        // A room's walls and floor lie on its box's faces: asked of the place their face looks into, they
        // are as far inside as a thing standing there.
        let place = world_pos + normal * blend;
        let below = place - gi_meta.volumes[v].low_blend.xyz;
        let above = gi_meta.volumes[v].high.xyz - place;
        let depth = min(below, above);
        let inside = min(depth.x, min(depth.y, depth.z));
        if (inside > 0.0) {
            let weight = left * min(inside / blend, 1.0);
            light += weight * gi_volume(v, world_pos, normal);
            left -= weight;
            if (left <= 0.0) {
                return light;
            }
        }
        nearest = min(nearest, length(max(-depth, vec3<f32>(0.0))));
    }
    if (left < 1.0) {
        return light / (1.0 - left);
    }
    var total = 0.0;
    for (var v = 0u; v < count; v++) {
        let blend = gi_meta.volumes[v].low_blend.w;
        let place = world_pos + normal * blend;
        let depth = min(place - gi_meta.volumes[v].low_blend.xyz, gi_meta.volumes[v].high.xyz - place);
        let weight = 1.0 - (length(max(-depth, vec3<f32>(0.0))) - nearest) / blend;
        if (weight > 0.0) {
            light += weight * gi_volume(v, world_pos, normal);
            total += weight;
        }
    }
    return light / max(total, 1e-4);
}
