// The sea's short waves (`gizmo_renderer::chop`): a wind sea's spectrum between about nine metres and
// six centimetres, thousands of waves, summed by a Fourier transform into three square tiles.
//
// `rows` works a tile's spectrum out at this moment and transforms it along X, a row to a workgroup;
// `columns` along Z, and writes the tile; `mips` averages it down. A texel holds the surface's slope
// (xy), the slope's square (z), whose average over a mip less the square of the average slope is what
// a pixel cannot resolve, and how sharp the crests are pulled together (w).

struct ChopInputs {
    // xy = the wind's heading, z = the time, seconds, within PERIOD.
    wind: vec4<f32>,
    // The tiles' edges, metres (`TILES` in `chop.rs`, and in `water.wgsl`).
    tiles: vec4<f32>,
    // The wave numbers a tile's waves lie between: tile i has [i, i + 1].
    bands: vec4<f32>,
};

@group(0) @binding(0) var<uniform> inputs: ChopInputs;
@group(0) @binding(1) var<storage, read_write> half_way: array<vec4<f32>>;
@group(0) @binding(2) var tiles_out: texture_storage_2d_array<rgba16float, write>;

@group(1) @binding(0) var finer: texture_2d_array<f32>;
@group(1) @binding(1) var coarser: texture_storage_2d_array<rgba16float, write>;

const N: u32 = 256u;
const TAU: f32 = 6.2831853;
// Every wave comes round to where it was in this long (`PERIOD` in `chop.rs`).
const PERIOD: f32 = 512.0;
// The saturated range of a wind sea: its height spectrum is this over k⁴, as steep at every length.
const SATURATION: f32 = 0.0068;

// Two complex numbers a point: the slope along X and along Z as one, and the crests' pull.
var<workgroup> line: array<vec4<f32>, 512>;

fn times(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x);
}

// Two numbers from a bell of variance ½, the same ones for a mode every time.
fn bell(mode: vec2<i32>, tile: u32) -> vec2<f32> {
    var h = u32(mode.x + 512) * 0x9E3779B1u + u32(mode.y + 512) * 0x85EBCA77u + tile * 0xC2B2AE3Du;
    h = (h ^ (h >> 15u)) * 0x2C1B3C6Du;
    h = (h ^ (h >> 12u)) * 0x297A2D39u;
    h = h ^ (h >> 15u);
    let g = (h * 0x2C1B3C6Du) ^ (h >> 9u);
    let u = (f32(h >> 8u) + 0.5) / 16777216.0;
    let v = f32(g >> 8u) / 16777216.0;
    return sqrt(-log(u)) * vec2<f32>(cos(TAU * v), sin(TAU * v));
}

// The height of the wave of one mode, running the way of its wave vector, at time 0.
fn at_rest(mode: vec2<i32>, tile: u32) -> vec2<f32> {
    let dk = TAU / inputs.tiles[tile];
    let k = vec2<f32>(mode) * dk;
    let size = length(k);
    if (size < inputs.bands[tile] || size >= inputs.bands[tile + 1u]) {
        return vec2<f32>(0.0);
    }
    // Down the wind, the shorter the wider; the shortest run nearly every way.
    let along = max(dot(k, inputs.wind.xy) / size, 0.0);
    let every_way = mix(0.08, 0.6, clamp(log2(size) / 6.0, 0.0, 1.0));
    let spread = mix(along * along * (2.0 / 3.14159265), 1.0 / TAU, every_way);
    // Come in over the longest octave, where the sea's own waves leave off.
    let come_in = smoothstep(inputs.bands.x, inputs.bands.x * 2.0, size);
    let power = SATURATION * come_in * spread / (size * size * size * size) * dk * dk;
    return bell(mode, tile) * sqrt(0.5 * power);
}

fn spectrum(mode: vec2<i32>, tile: u32) -> vec4<f32> {
    let k = vec2<f32>(mode) * (TAU / inputs.tiles[tile]);
    let size = length(k);
    if (size < inputs.bands[tile] || size >= inputs.bands[tile + 1u]) {
        return vec4<f32>(0.0);
    }
    // Gravity's waves, and at a few centimetres the skin's.
    let pace = sqrt(9.81 * size + 7.3e-5 * size * size * size);
    let turns = round(pace * PERIOD / TAU);
    let phase = TAU * fract(turns * (inputs.wind.z / PERIOD));
    let turn = vec2<f32>(cos(phase), -sin(phase));
    let back = at_rest(-mode, tile);
    let h = times(at_rest(mode, tile), turn) + times(vec2<f32>(back.x, -back.y), vec2<f32>(turn.x, -turn.y));
    // (i·kx·h) + i·(i·kz·h): two real fields in one transform.
    return vec4<f32>(times(vec2<f32>(-k.y, k.x), h), size * h);
}

// `line`, transformed: eight halvings, each invocation two of a halving's 128 butterflies.
fn transform(who: u32) {
    var from_at = 0u;
    var to_at = N;
    for (var span = 1u; span < N; span *= 2u) {
        for (var half = 0u; half < 2u; half += 1u) {
            let j = who + half * 64u;
            let k = j % span;
            let angle = 0.5 * TAU * f32(k) / f32(span);
            let w = vec2<f32>(cos(angle), sin(angle));
            let a = line[from_at + j];
            let b = line[from_at + j + N / 2u];
            let turned = vec4<f32>(times(b.xy, w), times(b.zw, w));
            let at = to_at + (j / span) * span * 2u + k;
            line[at] = a + turned;
            line[at + span] = a - turned;
        }
        workgroupBarrier();
        let was = from_at;
        from_at = to_at;
        to_at = was;
    }
}

fn mode_of(i: u32) -> i32 {
    return select(i32(i) - i32(N), i32(i), i < N / 2u);
}

// (Eight halvings end where they began: in the line's first half.)
@compute @workgroup_size(64)
fn rows(@builtin(local_invocation_index) who: u32, @builtin(workgroup_id) group: vec3<u32>) {
    for (var i = who; i < N; i += 64u) {
        line[i] = spectrum(vec2<i32>(mode_of(i), mode_of(group.x)), group.y);
    }
    workgroupBarrier();
    transform(who);
    for (var i = who; i < N; i += 64u) {
        half_way[(group.y * N + group.x) * N + i] = line[i];
    }
}

@compute @workgroup_size(64)
fn columns(@builtin(local_invocation_index) who: u32, @builtin(workgroup_id) group: vec3<u32>) {
    for (var i = who; i < N; i += 64u) {
        line[i] = half_way[(group.y * N + i) * N + group.x];
    }
    workgroupBarrier();
    transform(who);
    for (var i = who; i < N; i += 64u) {
        let slope = line[i].xy;
        textureStore(tiles_out, vec2<u32>(group.x, i), group.y, vec4<f32>(slope, dot(slope, slope), line[i].z));
    }
}

@compute @workgroup_size(8, 8)
fn mips(@builtin(global_invocation_id) at: vec3<u32>) {
    if (any(at.xy >= textureDimensions(coarser))) {
        return;
    }
    let p = vec2<i32>(at.xy) * 2;
    var sum = textureLoad(finer, p, at.z, 0);
    sum += textureLoad(finer, p + vec2<i32>(1, 0), at.z, 0);
    sum += textureLoad(finer, p + vec2<i32>(0, 1), at.z, 0);
    sum += textureLoad(finer, p + vec2<i32>(1, 1), at.z, 0);
    textureStore(coarser, at.xy, at.z, sum * 0.25);
}
