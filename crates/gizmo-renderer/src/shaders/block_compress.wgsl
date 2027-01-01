// One level of an RGBA8 texture into blocks. `main`: BC7, every block in mode 6: one line through the sixteen
// colours of it, alpha with them, four bits of index each. `normals`: BC5, a normal map's two first channels,
// each on its own. See `block_compress.rs`.

struct Params {
    // The level's own size in texels.
    size: vec2<u32>,
    // Blocks in a row of the output, and the block its first one is.
    row: u32,
    first: u32,
    // 1 where the texture decodes sRGB on reading: the bytes are what is stored.
    srgb: u32,
}

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> blocks: array<vec4<u32>>;
@group(0) @binding(2) var<uniform> params: Params;

var<private> texels: array<vec4<f32>, 16>;
var<private> indices: array<u32, 16>;

fn weight(i: u32) -> f32 {
    // BC7's four-bit weights are i * 64 / 15, rounded.
    return floor(f32(i) * 64.0 / 15.0 + 0.5);
}

fn stored(c: vec4<f32>) -> vec4<f32> {
    if params.srgb == 0u {
        return c * 255.0;
    }
    let low = c.rgb * 12.92;
    let high = 1.055 * pow(max(c.rgb, vec3<f32>(0.0031308)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return vec4<f32>(select(high, low, c.rgb <= vec3<f32>(0.0031308)), c.a) * 255.0;
}

struct End {
    // Seven bits a channel, and the eighth all four share.
    bits: vec4<u32>,
    low: u32,
}

fn with_low(c: vec4<f32>, low: u32) -> End {
    let q = clamp(floor((c - f32(low)) * 0.5 + 0.5), vec4<f32>(0.0), vec4<f32>(127.0));
    return End(vec4<u32>(q), low);
}

fn value(e: End) -> vec4<f32> {
    return vec4<f32>(e.bits * 2u + e.low);
}

fn nearest_end(c: vec4<f32>, opaque: bool) -> End {
    let odd = with_low(c, 1u);
    if opaque {
        // (255 is odd: an opaque block stays opaque.)
        return odd;
    }
    let even = with_low(c, 0u);
    let a = value(odd) - c;
    let b = value(even) - c;
    if dot(a, a) <= dot(b, b) {
        return odd;
    }
    return even;
}

// Each texel's nearest step between the ends, into `indices`; the sum of what is off, squared.
fn fit(a: vec4<f32>, b: vec4<f32>) -> f32 {
    let along = b - a;
    let long = max(dot(along, along), 1e-6);
    var off = 0.0;
    for (var i = 0u; i < 16u; i++) {
        let at = clamp(dot(texels[i] - a, along) / long, 0.0, 1.0);
        let near = u32(at * 15.0 + 0.5);
        var best = 1e20;
        for (var k = max(near, 1u) - 1u; k <= min(near + 1u, 15u); k++) {
            let w = weight(k);
            let d = floor(((64.0 - w) * a + w * b + 32.0) / 64.0) - texels[i];
            let e = dot(d, d);
            if e < best {
                best = e;
                indices[i] = k;
            }
        }
        off += best;
    }
    return off;
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let count = (params.size + 3u) / 4u;
    if any(id.xy >= count) {
        return;
    }
    var mean = vec4<f32>(0.0);
    var low = vec4<f32>(255.0);
    var high = vec4<f32>(0.0);
    for (var i = 0u; i < 16u; i++) {
        let at = min(id.xy * 4u + vec2<u32>(i % 4u, i / 4u), params.size - 1u);
        let c = floor(stored(textureLoad(source, at, 0)) + 0.5);
        texels[i] = c;
        mean += c / 16.0;
        low = min(low, c);
        high = max(high, c);
    }
    let opaque = low.a >= 254.5;

    // The line the colours lie along: their spread, multiplied by itself until one way is left.
    var spread = mat4x4<f32>();
    for (var i = 0u; i < 16u; i++) {
        let d = texels[i] - mean;
        spread += mat4x4<f32>(d * d.x, d * d.y, d * d.z, d * d.w);
    }
    // (From the channel that varies most: the box's own diagonal can be square to the line.)
    let most = vec4<f32>(spread[0].x, spread[1].y, spread[2].z, spread[3].w);
    var line = spread[0];
    var top = most.x;
    for (var k = 1u; k < 4u; k++) {
        if most[k] > top {
            top = most[k];
            line = spread[k];
        }
    }
    for (var n = 0u; n < 8u; n++) {
        let size = length(line);
        if size < 1e-6 {
            break;
        }
        line = spread * (line / size);
    }
    let size = length(line);
    line = select(vec4<f32>(0.0), line / max(size, 1e-20), size > 1e-6);
    var from_ = 0.0;
    var to = 0.0;
    for (var i = 0u; i < 16u; i++) {
        let at = dot(texels[i] - mean, line);
        from_ = min(from_, at);
        to = max(to, at);
    }

    var a = nearest_end(mean + line * from_, opaque);
    var b = nearest_end(mean + line * to, opaque);
    var off = fit(value(a), value(b));
    var kept = indices;
    // The ends that would serve these indices best, and the indices that serve those ends, while it helps.
    for (var n = 0u; n < 4u && off > 0.0; n++) {
        var aa = 0.0;
        var ab = 0.0;
        var bb = 0.0;
        var ta = vec4<f32>(0.0);
        var tb = vec4<f32>(0.0);
        for (var i = 0u; i < 16u; i++) {
            let w = weight(kept[i]) / 64.0;
            let v = 1.0 - w;
            aa += v * v;
            ab += v * w;
            bb += w * w;
            ta += v * texels[i];
            tb += w * texels[i];
        }
        let d = aa * bb - ab * ab;
        if abs(d) < 1e-4 {
            break;
        }
        let na = nearest_end(clamp((bb * ta - ab * tb) / d, vec4<f32>(0.0), vec4<f32>(255.0)), opaque);
        let nb = nearest_end(clamp((aa * tb - ab * ta) / d, vec4<f32>(0.0), vec4<f32>(255.0)), opaque);
        let e = fit(value(na), value(nb));
        if e >= off {
            break;
        }
        off = e;
        a = na;
        b = nb;
        kept = indices;
    }

    // The first texel's index has its top bit left out: it is 0, or the ends change places.
    if kept[0] >= 8u {
        let c = a;
        a = b;
        b = c;
        for (var i = 0u; i < 16u; i++) {
            kept[i] = 15u - kept[i];
        }
    }

    // Mode 6: six zeros and a one; red, green, blue and alpha, each end seven bits; the two shared
    // low bits; then the indices, three bits and fifteen times four.
    let p = a.bits;
    let q = b.bits;
    var out = vec4<u32>(0u);
    out.x = 64u | (p.r << 7u) | (q.r << 14u) | (p.g << 21u) | (q.g << 28u);
    out.y = (q.g >> 4u) | (p.b << 3u) | (q.b << 10u) | (p.a << 17u) | (q.a << 24u) | (a.low << 31u);
    out.z = b.low | (kept[0] << 1u);
    for (var i = 1u; i < 8u; i++) {
        out.z |= kept[i] << (i * 4u);
    }
    for (var i = 8u; i < 16u; i++) {
        out.w |= kept[i] << ((i - 8u) * 4u);
    }
    blocks[params.first + id.y * params.row + id.x] = out;
}

// One channel of a block (BC4): its greatest and its least, and three bits of index into the eight from one to
// the other.
fn channel(v: array<f32, 16>) -> vec2<u32> {
    var values = v;
    var low = 255.0;
    var high = 0.0;
    for (var i = 0u; i < 16u; i++) {
        low = min(low, values[i]);
        high = max(high, values[i]);
    }
    let a = floor(high + 0.5);
    let b = floor(low + 0.5);
    var out = vec2<u32>(u32(a) | (u32(b) << 8u), 0u);
    if a <= b {
        return out;
    }
    for (var i = 0u; i < 16u; i++) {
        // Steps down from the greatest; the two ends are the indices 0 and 1, what is between them 2 to 7.
        let step = u32(clamp((a - values[i]) / (a - b), 0.0, 1.0) * 7.0 + 0.5);
        var index = step + 1u;
        if step == 0u {
            index = 0u;
        } else if step == 7u {
            index = 1u;
        }
        let at = 16u + i * 3u;
        if at < 32u {
            out.x |= index << at;
            if at > 29u {
                out.y |= index >> (32u - at);
            }
        } else {
            out.y |= index << (at - 32u);
        }
    }
    return out;
}

@compute @workgroup_size(8, 8)
fn normals(@builtin(global_invocation_id) id: vec3<u32>) {
    let count = (params.size + 3u) / 4u;
    if any(id.xy >= count) {
        return;
    }
    var x: array<f32, 16>;
    var y: array<f32, 16>;
    for (var i = 0u; i < 16u; i++) {
        let at = min(id.xy * 4u + vec2<u32>(i % 4u, i / 4u), params.size - 1u);
        // (Of unit length, as the third channel is worked out from: a mipmap's average is shorter.)
        var n = textureLoad(source, at, 0).xyz * 2.0 - 1.0;
        n.z = max(n.z, 0.0);
        n = n / max(length(n), 1e-6);
        x[i] = (n.x * 0.5 + 0.5) * 255.0;
        y[i] = (n.y * 0.5 + 0.5) * 255.0;
    }
    blocks[params.first + id.y * params.row + id.x] = vec4<u32>(channel(x), channel(y));
}
