// The clouds of an atmosphere (`gizmo_renderer::clouds`): a layer with height to it, marched through
// once per direction into a cube the frame reads its clouds from.
//
// `shape` and `weather` make the noises, once. `dome` marches a 128th of the sky's
// directions a frame (all of them when `everything`): the light the clouds send along each, and how much of the sky
// behind they hide. The cube's −Y face, which no sky is seen in, holds what of the sun comes through
// them to the ground (`cloud_shadow` in `common.wgsl` reads it): one tile of cloud, in the clouds' own
// coordinates, so it drifts without being drawn again.
#import gizmo::common::{cloud_light, CLOUD_BASE, CLOUD_TILE}

struct CloudInputs {
    // Where the sky is seen from; w = the cover.
    eye: vec4<f32>,
    // The way the sun shines; w = whether there is one.
    sun: vec4<f32>,
    // The atmosphere's tint; w = its haze.
    tint: vec4<f32>,
    // xy = how far the clouds have drifted (m), z = how much of the sun they keep off the ground,
    // w = how far their shapes have turned over (m).
    drift: vec4<f32>,
    // x = the cube's edge, y = which block of every sixteen by eight, z = 1: every one, w = which cube.
    params: vec4<u32>,
};

@group(0) @binding(0) var<uniform> inputs: CloudInputs;
@group(0) @binding(1) var dome_out: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(2) var t_shape: texture_3d<f32>;
@group(0) @binding(3) var t_weather: texture_2d<f32>;
@group(0) @binding(4) var s_tile: sampler;

@group(1) @binding(0) var shape_out: texture_storage_3d<rgba8unorm, write>;
@group(1) @binding(1) var weather_out: texture_storage_2d<rgba8unorm, write>;

const EARTH: f32 = 6371000.0;
// The layer's height from its base (`CLOUD_BASE`) to the tallest tops.
const CLOUD_DEPTH: f32 = 1500.0;
// Tiles of the shape noise to a tile of weather, and of its detail to one of the shape.
const SHAPE_TILES: f32 = 6.0;
const DETAIL_TILES: f32 = 3.0;
// What a metre of the thickest cloud takes from a ray.
const EXTINCTION: f32 = 0.028;

// ── The noises: every one repeats over its tile. On whole numbers (`cloud_hash` in `common.wgsl`). ──

fn hash3(cell: vec3<i32>, period: i32, salt: u32) -> vec3<f32> {
    let c = vec3<u32>(((cell % period) + period) % period);
    var h = c.x * 0x9E3779B1u + c.y * 0x85EBCA77u + c.z * 0xC2B2AE3Du + salt * 0x27D4EB2Fu;
    h = (h ^ (h >> 15u)) * 0x2C1B3C6Du;
    h = (h ^ (h >> 12u)) * 0x297A2D39u;
    h = h ^ (h >> 15u);
    let k = (h * 0x2C1B3C6Du) ^ (h >> 9u);
    let m = (k * 0x297A2D39u) ^ (k >> 11u);
    return vec3<f32>(f32(h >> 8u), f32(k >> 8u), f32(m >> 8u)) * (1.0 / 16777216.0);
}

// Gradient noise, about −1 … 1.
fn perlin(p: vec3<f32>, period: i32, salt: u32) -> f32 {
    let i = floor(p);
    let f = p - i;
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    var sum = 0.0;
    for (var n = 0; n < 8; n += 1) {
        let o = vec3<f32>(f32(n & 1), f32((n >> 1u) & 1), f32((n >> 2u) & 1));
        let g = hash3(vec3<i32>(i + o), period, salt) * 2.0 - 1.0;
        let w = mix(1.0 - u, u, o);
        sum += w.x * w.y * w.z * dot(g, f - o);
    }
    return sum * 1.4;
}

// Round cells: 1 at a cell's point, 0 a cell away.
fn cells(p: vec3<f32>, period: i32, salt: u32) -> f32 {
    let i = floor(p);
    let f = p - i;
    var nearest = 1.0;
    for (var x = -1; x <= 1; x += 1) {
        for (var y = -1; y <= 1; y += 1) {
            for (var z = -1; z <= 1; z += 1) {
                let o = vec3<f32>(f32(x), f32(y), f32(z));
                let to = o + hash3(vec3<i32>(i + o), period, salt) - f;
                nearest = min(nearest, dot(to, to));
            }
        }
    }
    return 1.0 - sqrt(nearest);
}

fn cells_fbm(p: vec3<f32>, period: i32, salt: u32) -> f32 {
    return cells(p, period, salt) * 0.625 + cells(p * 2.0, period * 2, salt) * 0.25
        + cells(p * 4.0, period * 4, salt) * 0.125;
}

fn perlin_fbm(p: vec3<f32>, period: i32, salt: u32) -> f32 {
    return perlin(p, period, salt) * 0.55 + perlin(p * 2.0, period * 2, salt) * 0.28
        + perlin(p * 4.0, period * 4, salt) * 0.17;
}

// Red: the clouds' body, billows with a slow noise joining them. Green: finer billows, their edges.
@compute @workgroup_size(4, 4, 4)
fn shape(@builtin(global_invocation_id) at: vec3<u32>) {
    let size = textureDimensions(shape_out);
    if (any(at >= size)) {
        return;
    }
    let p = (vec3<f32>(at) + 0.5) / vec3<f32>(size);
    let billows = cells_fbm(p * 4.0, 4, 1u);
    let joined = clamp(perlin_fbm(p * 4.0, 4, 2u) * 0.9 + 0.5, 0.0, 1.0);
    let body = clamp(joined * 0.55 + billows * 0.75 - 0.12, 0.0, 1.0);
    let edges = cells_fbm(p * 8.0, 8, 3u);
    textureStore(shape_out, at, vec4<f32>(body, edges, 0.0, 1.0));
}

// Red: how readily cloud stands over a place, spread evenly over 0 … 1, so that a cover of `c` is
// the places above `1 − c`. Green: how tall it grows there.
@compute @workgroup_size(8, 8)
fn weather(@builtin(global_invocation_id) at: vec3<u32>) {
    let size = textureDimensions(weather_out);
    if (any(at.xy >= size)) {
        return;
    }
    let p = (vec2<f32>(at.xy) + 0.5) / vec2<f32>(size);
    let f = perlin(vec3<f32>(p * 7.0, 0.5), 7, 4u) * 0.6 + perlin(vec3<f32>(p * 14.0, 0.5), 14, 5u) * 0.4
        + perlin(vec3<f32>(p * 28.0, 0.5), 28, 6u) * 0.2;
    // (The noise's values lie as a bell; the logistic curve is that bell's sum, nearly.)
    let even = 1.0 / (1.0 + exp(-f * 9.0));
    let tall = clamp(perlin(vec3<f32>(p * 9.0, 0.5), 9, 7u) * 0.9 + 0.5, 0.0, 1.0);
    textureStore(weather_out, at.xy, vec4<f32>(even, tall, 0.0, 1.0));
}

// ── The cloud ──

fn remap(v: f32, from_low: f32, from_high: f32) -> f32 {
    return clamp((v - from_low) / max(from_high - from_low, 1.0e-4), 0.0, 1.0);
}

// The weather over `q` (the clouds' own horizontal place, metres).
fn weather_over(q: vec2<f32>) -> vec2<f32> {
    return textureSampleLevel(t_weather, s_tile, q / CLOUD_TILE, 0.0).rg;
}

// How thick the cloud is, 0 … 1, at `q` under the weather `place`, `h` up (0 its base, 1 the tallest
// top). `fine`: with its edges eaten into; 0 = its body alone.
fn density(place: vec2<f32>, q: vec2<f32>, h: f32, fine: f32) -> f32 {
    if (h <= 0.0 || h >= 1.0) {
        return 0.0;
    }
    let cover = inputs.eye.w;
    // How deep into the cloudy places this one is.
    let grown = clamp((place.r - (1.0 - cover)) * 3.2 + 0.12 * cover, 0.0, 1.0);
    if (grown <= 0.0) {
        return 0.0;
    }
    // Flat underneath; above, the taller the more of it there is.
    let top = mix(0.22, 1.0, grown * (0.35 + 0.65 * place.g));
    if (h >= top) {
        return 0.0;
    }
    let round = smoothstep(0.0, 0.08, h) * (1.0 - smoothstep(top * 0.45, top, h));
    let p = vec3<f32>(q.x, h * CLOUD_DEPTH + inputs.drift.w, q.y) * (SHAPE_TILES / CLOUD_TILE);
    let body = textureSampleLevel(t_shape, s_tile, p, 0.0).r;
    var d = remap(body * round, 1.0 - 0.80 * sqrt(grown), 0.95);
    if (fine > 0.0 && d > 0.0) {
        var edge = textureSampleLevel(t_shape, s_tile, p * DETAIL_TILES + 0.37, 0.0).g;
        if (fine > 0.6) {
            // (Near enough overhead to see it: the billows' own billows.)
            edge = mix(edge, textureSampleLevel(t_shape, s_tile, p * DETAIL_TILES * 3.7 + 0.11, 0.0).g, (fine - 0.6) * 0.8);
        }
        d = remap(d, (1.0 - edge) * 0.62 * fine, 0.85);
    }
    return d;
}

// How far along `dir` from height `y` a shell `height` up is, over a round world.
fn to_shell(y: f32, dir_y: f32, height: f32) -> f32 {
    let r = EARTH + y;
    let b = r * dir_y;
    let c = r * r - (EARTH + height) * (EARTH + height);
    return -b + sqrt(max(b * b - c, 0.0));
}

fn phase(g: f32, mu: f32) -> f32 {
    return (1.0 - g * g) / pow(max(1.0 + g * g - 2.0 * g * mu, 1.0e-4), 1.5);
}

// The clouds along `dir`: rgb what they send this way, a how much of the sky behind they hide.
fn clouds_along(dir: vec3<f32>, grain: f32) -> vec4<f32> {
    let cover = inputs.eye.w;
    let low = max(inputs.eye.y, 0.0);
    if (dir.y <= 0.004 || cover <= 0.0) {
        return vec4<f32>(0.0);
    }
    let start = to_shell(low, dir.y, CLOUD_BASE);
    let end = min(to_shell(low, dir.y, CLOUD_BASE + CLOUD_DEPTH), start + 16000.0);
    // Seen through all the air there is toward the horizon, a cloud is lost in it.
    let through_air = exp(-start / 26000.0);
    if (through_air < 0.02) {
        return vec4<f32>(0.0);
    }
    // Long strides through clear air, short ones in cloud: its edge is found to within a short one.
    let long = (end - start) / mix(44.0, 26.0, smoothstep(0.05, 0.5, dir.y));
    let short = long * 0.25;
    // (Detail finer than the stride would only sparkle.)
    let fine = clamp(1.5 - short / 90.0, 0.0, 1.0);

    let to_sun = normalize(-inputs.sun.xyz + vec3<f32>(0.0, 1.0e-5, 0.0));
    let light = cloud_light(inputs.tint.w, inputs.tint.rgb, inputs.sun);
    let mu = dot(dir, to_sun);
    // Light scattered once, twice and more: each time less of it, through less cloud, less forward.
    var lobes: array<f32, 3>;
    var share = 1.0;
    for (var o = 0; o < 3; o += 1) {
        lobes[o] = share * mix(phase(-0.18 * share, mu), min(phase(0.72 * share, mu), 9.0), 0.55);
        share *= 0.5;
    }
    let toward = normalize(vec3<f32>(to_sun.x, max(to_sun.y, 0.04), to_sun.z));

    var seen = 1.0;
    var sent = vec3<f32>(0.0);
    var t = start + grain * short;
    var inside = false;
    var clear = 0;
    // The light on the cloud, looked for at every other stride in it.
    var lit = vec3<f32>(0.0);
    var stale = true;
    for (var i = 0; i < 110 && t < end; i += 1) {
        let flat = inputs.eye.xz + dir.xz * t - inputs.drift.xy;
        // (Height over a round world, to the second order.)
        let up = low + dir.y * t + dot(dir.xz, dir.xz) * t * t / (2.0 * EARTH);
        let h = (up - CLOUD_BASE) / CLOUD_DEPTH;
        let place = weather_over(flat);
        let d = density(place, flat, h, select(0.0, fine, inside));
        if (!inside) {
            if (d > 0.0) {
                // Into a cloud somewhere in the last stride: back to its start, and on in short ones.
                inside = true;
                clear = 0;
                stale = true;
                t = max(t - long + short, start);
            } else {
                t += long;
            }
            continue;
        }
        t += short;
        if (d <= 0.002) {
            clear += 1;
            inside = clear < 8;
            continue;
        }
        clear = 0;
        if (stale) {
            // The cloud between here and the sun, in four strides each longer than the last.
            var depth = 0.0;
            var reach = 0.0;
            var step = 60.0;
            for (var j = 0; j < 4; j += 1) {
                let at = reach + step * 0.5;
                // (Under the weather here while still near; its own, further.)
                let q = flat + toward.xz * at;
                var over = place;
                if (j > 1) {
                    over = weather_over(q);
                }
                depth += density(over, q, h + toward.y * at / CLOUD_DEPTH, 0.0) * step;
                reach += step;
                step *= 2.2;
            }
            depth *= EXTINCTION;
            var sun = 0.0;
            var thin = 1.0;
            for (var o = 0; o < 3; o += 1) {
                sun += lobes[o] * exp(-depth * thin);
                thin *= 0.35;
            }
            let sky = (0.25 + 0.75 * clamp(h * 1.6, 0.0, 1.0)) * (0.45 + 0.55 * exp(-depth * 0.2));
            lit = light.sun * sun * 1.35 + light.sky * sky;
        }
        stale = !stale;
        let taken = exp(-d * EXTINCTION * short);
        sent += lit * seen * (1.0 - taken);
        seen *= taken;
        if (seen < 0.015) {
            seen = 0.0;
            break;
        }
    }
    let faded = through_air * smoothstep(0.004, 0.05, dir.y);
    return vec4<f32>(sent, 1.0 - seen) * faded;
}

// What of the sun comes through the clouds to the ground at `q`, where its light crosses their base.
fn sun_through(q: vec2<f32>) -> f32 {
    let to_sun = normalize(-inputs.sun.xyz + vec3<f32>(0.0, 1.0e-5, 0.0));
    // A low sun's light would cross a dozen clouds and leave the whole ground in shade: they are
    // gone through no more aslant than this.
    let slant = to_sun.xz / max(to_sun.y, 0.55);
    var depth = 0.0;
    let stride = CLOUD_DEPTH / 14.0;
    for (var i = 0; i < 14; i += 1) {
        let h = (f32(i) + 0.5) / 14.0;
        let at = q + slant * h * CLOUD_DEPTH;
        depth += density(weather_over(at), at, h, 0.0) * stride;
    }
    // (Not black under the thickest: light scattered forward comes through.)
    let through = 0.08 + 0.92 * exp(-depth * EXTINCTION * 0.35);
    return mix(1.0, through, inputs.drift.z);
}

fn face_direction(face: u32, u: f32, v: f32) -> vec3<f32> {
    switch face {
        case 0u: { return vec3<f32>(1.0, -v, -u); }
        case 1u: { return vec3<f32>(-1.0, -v, u); }
        case 2u: { return vec3<f32>(u, 1.0, v); }
        case 3u: { return vec3<f32>(u, -1.0, -v); }
        case 4u: { return vec3<f32>(u, -v, 1.0); }
        default: { return vec3<f32>(-u, -v, -1.0); }
    }
}

@compute @workgroup_size(8, 8, 1)
fn dome(
    @builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
) {
    let size = inputs.params.x;
    var at = id.xy;
    if (inputs.params.z == 0u) {
        // One block of eight by eight texels of every sixteen by eight blocks. (A block to a workgroup:
        // its rays run side by side through the noises, which costs a third less than scattered ones.)
        let block = group.xy * vec2<u32>(16u, 8u) + vec2<u32>(inputs.params.y & 15u, inputs.params.y >> 4u);
        at = block * 8u + local.xy;
    }
    let face = id.z;
    // The side faces' lower halves are under the horizon.
    if (any(at >= vec2<u32>(size)) || (face != 2u && face != 3u && at.y > size / 2u + 1u)) {
        return;
    }
    let uv = (vec2<f32>(at) + 0.5) / f32(size) * 2.0 - 1.0;
    let ray = face_direction(face, uv.x, uv.y);
    if (face == 3u) {
        // (A texel's border round the tile is the tile's other side: filtering finds no seam.)
        let inset = 1.0 - 2.0 / f32(size);
        let q = (ray.xz / inset * 0.5 + 0.5) * CLOUD_TILE;
        textureStore(dome_out, at, face + inputs.params.w * 6u, vec4<f32>(sun_through(q), 0.0, 0.0, 1.0));
        return;
    }
    // Interleaved gradient noise: neighbours start their strides apart.
    let grain = fract(52.9829189 * fract(dot(vec2<f32>(at), vec2<f32>(0.06711056, 0.00583715))));
    textureStore(dome_out, at, face + inputs.params.w * 6u, clouds_along(normalize(ray), grain));
}
