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
    // xyz = its maximum corner, w = 1 for a room's own probes, which stand in for the ambient (`gi_room`): all
    // the volumes are a room's, or none.
    high: vec4<f32>,
    // xyz = cell size, w = 1 for one that lights nothing past its faces: one that goes with the camera, a room's.
    cell_size: vec4<f32>,
    // xyz = resolution, and in the high halves how far the probes' slots are turned along each axis
    // (`live_irradiance`); w = its first probe.
    resolution: vec4<u32>,
};

struct GridMeta {
    // x = how many volumes; the rest unused.
    count: vec4<u32>,
    // `irradiance::MAX_VOLUMES` places, the smallest first: `gi_sample` takes them in this order.
    volumes: array<GiVolume, 16>,
};

// 28 floats per probe: 27 coefficients (L0, 3×L1, 5×L2, three channels each) + whether it was
// baked inside something solid (1). The Rust side packs the vec3s at 12 bytes, end to end; read here four
// floats at a time, seven to a probe — a float at a time, a pixel's eight probes were 224 reads, and
// half of what a volume cost.
@group(#{REFLECTION_GROUP}) @binding(#{IRRADIANCE_PROBES_BINDING}) var<storage, read> gi_probes: array<vec4<f32>>;
@group(#{REFLECTION_GROUP}) @binding(#{IRRADIANCE_META_BINDING}) var<uniform> gi_meta: GridMeta;

// The nine basis functions in a direction, L0's first.
struct GiBasis {
    low: vec4<f32>,
    mid: vec4<f32>,
    last: f32,
};

fn gi_basis(direction: vec3<f32>) -> GiBasis {
    let d = normalize(direction);
    var y: GiBasis;
    y.low = vec4<f32>(0.282095, 0.488603 * d.y, 0.488603 * d.z, 0.488603 * d.x);
    y.mid = vec4<f32>(
        1.092548 * d.x * d.y,
        1.092548 * d.y * d.z,
        0.315392 * (3.0 * d.z * d.z - 1.0),
        1.092548 * d.x * d.z,
    );
    y.last = 0.546274 * (d.x * d.x - d.y * d.y);
    return y;
}

// One probe's nine coefficient vectors, summed over the basis; w = the share of it that counts, none of
// one baked inside something solid.
fn gi_evaluate(i: u32, y: GiBasis) -> vec4<f32> {
    let b = i * 7u;
    let p0 = gi_probes[b];
    let p1 = gi_probes[b + 1u];
    let p2 = gi_probes[b + 2u];
    let p3 = gi_probes[b + 3u];
    let p4 = gi_probes[b + 4u];
    let p5 = gi_probes[b + 5u];
    let p6 = gi_probes[b + 6u];
    var r = p0.xyz * y.low.x;
    r += vec3<f32>(p0.w, p1.xy) * y.low.y;
    r += vec3<f32>(p1.zw, p2.x) * y.low.z;
    r += p2.yzw * y.low.w;
    r += p3.xyz * y.mid.x;
    r += vec3<f32>(p3.w, p4.xy) * y.mid.y;
    r += vec3<f32>(p4.zw, p5.x) * y.mid.z;
    r += p5.yzw * y.mid.w;
    r += p6.xyz * y.last;
    // No negative light — the same clamp the CPU path ends with.
    return vec4<f32>(max(r, vec3<f32>(0.0)), 1.0 - p6.w);
}

fn gi_index(packed: vec4<u32>, at: vec3<u32>) -> u32 {
    let size = packed.xyz & vec3<u32>(0xffffu);
    let turned = at + (packed.xyz >> vec3<u32>(16u));
    let p = turned - select(vec3<u32>(0u), size, turned >= size);
    return packed.w + (p.z * size.y + p.y) * size.x + p.x;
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
    let hi = max(size.xyz & vec3<u32>(0xffffu), vec3<u32>(2u)) - vec3<u32>(2u);
    let i0 = min(vec3<u32>(u32(f.x), u32(f.y), u32(f.z)), hi);
    let t = clamp(f - vec3<f32>(f32(i0.x), f32(i0.y), f32(i0.z)), vec3<f32>(0.0), vec3<f32>(1.0));

    let y = gi_basis(normal);
    let c000 = gi_evaluate(gi_index(size, i0), y);
    let c100 = gi_evaluate(gi_index(size, i0 + vec3<u32>(1u, 0u, 0u)), y);
    let c010 = gi_evaluate(gi_index(size, i0 + vec3<u32>(0u, 1u, 0u)), y);
    let c110 = gi_evaluate(gi_index(size, i0 + vec3<u32>(1u, 1u, 0u)), y);
    let c001 = gi_evaluate(gi_index(size, i0 + vec3<u32>(0u, 0u, 1u)), y);
    let c101 = gi_evaluate(gi_index(size, i0 + vec3<u32>(1u, 0u, 1u)), y);
    let c011 = gi_evaluate(gi_index(size, i0 + vec3<u32>(0u, 1u, 1u)), y);
    let c111 = gi_evaluate(gi_index(size, i0 + vec3<u32>(1u, 1u, 1u)), y);

    // With a corner in a wall, the blend of the others by what each had; of a cell all in one, as it is.
    let all_open = c000.w + c100.w + c010.w + c110.w + c001.w + c101.w + c011.w + c111.w;
    if (all_open < 7.5) {
        let light = array<vec4<f32>, 8>(c000, c100, c010, c110, c001, c101, c011, c111);
        var sum = vec3<f32>(0.0);
        var total = 0.0;
        for (var k = 0u; k < 8u; k++) {
            let far = vec3<f32>(vec3<u32>(k & 1u, (k >> 1u) & 1u, k >> 2u));
            // (never quite none: a place right at a buried probe takes the open ones all the same)
            let share = max(mix(1.0 - t, t, far), vec3<f32>(1e-3));
            let weight = share.x * share.y * share.z * light[k].w;
            sum += light[k].xyz * weight;
            total += weight;
        }
        if (total > 0.0) {
            return sum / total;
        }
    }

    let c00 = mix(c000.xyz, c100.xyz, t.x);
    let c01 = mix(c001.xyz, c101.xyz, t.x);
    let c10 = mix(c010.xyz, c110.xyz, t.x);
    let c11 = mix(c011.xyz, c111.xyz, t.x);
    let c0 = mix(c00, c10, t.y);
    let c1 = mix(c01, c11, t.y);
    return mix(c0, c1, t.z);
}

// How much of the ambient the rooms' own probes (`IrradianceState::upload_rooms`) stand in for at a place: all
// of it well inside a room, none at its box's faces and outside. 0 with any other volumes. Weighed as
// `gi_sample` weighs them.
fn gi_room(world_pos: vec3<f32>, normal: vec3<f32>) -> f32 {
    let count = gi_meta.count.x;
    if (count == 0u || gi_meta.volumes[0].high.w == 0.0) {
        return 0.0;
    }
    var left = 1.0;
    for (var v = 0u; v < count && left > 0.0; v++) {
        let blend = gi_meta.volumes[v].low_blend.w;
        let place = world_pos + normal * blend;
        let depth = min(place - gi_meta.volumes[v].low_blend.xyz, gi_meta.volumes[v].high.xyz - place);
        left *= 1.0 - clamp(min(depth.x, min(depth.y, depth.z)) / blend, 0.0, 1.0);
    }
    return 1.0 - left;
}

// The light at a place: of the volumes it is in, the smallest first, each over what the ones before it left,
// and fading out over its blend distance towards its faces; in none, of the nearest. One volume lights
// everything, as far from it as may be.
fn gi_sample(world_pos: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    let count = gi_meta.count.x;
    if (count == 0u) {
        return vec3<f32>(0.0);
    }
    if (count == 1u && gi_meta.volumes[0].cell_size.w == 0.0) {
        return gi_volume(0u, world_pos, normal);
    }
    var moving = false;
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
        if (gi_meta.volumes[v].cell_size.w > 0.0) {
            moving = true;
            continue;
        }
        nearest = min(nearest, length(max(-depth, vec3<f32>(0.0))));
    }
    if (left < 1.0 && !moving) {
        return light / (1.0 - left);
    }
    // (What one that goes with the camera leaves is the others', as where it is not; with no others, nobody's.)
    let inside_light = light;
    light = vec3<f32>(0.0);
    var total = 0.0;
    for (var v = 0u; v < count; v++) {
        if (gi_meta.volumes[v].cell_size.w > 0.0) {
            continue;
        }
        let blend = gi_meta.volumes[v].low_blend.w;
        let place = world_pos + normal * blend;
        let depth = min(place - gi_meta.volumes[v].low_blend.xyz, gi_meta.volumes[v].high.xyz - place);
        let weight = 1.0 - (length(max(-depth, vec3<f32>(0.0))) - nearest) / blend;
        if (weight > 0.0) {
            light += weight * gi_volume(v, world_pos, normal);
            total += weight;
        }
    }
    return inside_light + left * light / max(total, 1e-4);
}
