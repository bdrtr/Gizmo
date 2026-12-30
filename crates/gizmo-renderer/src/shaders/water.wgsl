enable dual_source_blending;
// (For `fs_inside` under `INSIDE_BLENDS`; the first line, as naga_oil takes a directive nowhere else. A module
// that does not use it is composed without it.)
// SceneUniforms from gizmo::common. Elapsed time is `cascade_params.z` — this file read it from
// `camera_pos.w` until 2026-08-24, which is a slot `frame_uniforms.rs` fills with a constant 1.0
// and `gpu_types.rs` documents as unused. Nothing caught it because no pass had ever bound this
// pipeline: the waves were frozen at t = 1.0 in a shader nobody was drawing.
// No shadow group; skeleton/instance from #{SKELETON_GROUP}/#{INSTANCE_GROUP} (3/4 native, 2/3 web).
#import gizmo::common::{project, SceneUniforms, apply_fog, scene_environment, D_GGX, V_SmithJointGGX}
#ifdef CLOUD_CUBES
#import gizmo::common::{clouds_over, cloud_shadow}
#else
#import gizmo::common::{flat_lightning}
#endif
#ifdef SUN_SHADOWS
#ifdef SUN_SHADOW_PER_VERTEX
#import gizmo::common::{sun_shadow_coord, sun_shadow_tap, shadow_distance_fade}
#else
#import gizmo::common::{sun_shadow_visibility, receiver_axes, shadow_distance_fade}
#endif
#endif
#import gizmo::fog::height_fog
#import gizmo::surface::{rain_ripples}
#ifdef RAIN_MAP
#import gizmo::common::{rain_exposure}
#endif

@group(0) @binding(0)
var<uniform> scene: SceneUniforms;

// The frame's water (`gizmo_renderer::water`, `Renderer::set_water`): the waves — two rows each,
// `(direction.x, direction.z, k, amplitude)` and `(sway, angular speed, steepness, 0)`, as
// `Sea::packed` lays them out — and what the water is like.
struct WaterUniforms {
    waves: array<vec4<f32>, 32>,
    // x = how many waves, y = the still water's height, z = ripple strength, w = foam amount.
    shape: vec4<f32>,
    // rgb = the colour deep water scatters back, a = how far the scene behind is bent.
    deep: vec4<f32>,
    // rgb = the colour of lit and shallow water, a = roughness at the camera.
    shallow: vec4<f32>,
    // rgb = the foam's colour, a = the sea's greatest height.
    foam: vec4<f32>,
    // rgb = absorption per metre, a = the depth surf reaches to (`Water::surf`; 0 = none).
    absorb: vec4<f32>,
    // The wake (`Renderer::set_wake`): the circle that holds it (x, z, radius) and how many patches
    // it has; then the patches, each x, z, radius, strength.
    wake_bounds: vec4<f32>,
    wakes: array<vec4<f32>, 64>,
    // The sea's lees (`Sea::packed_lees`): four of `(centre.x, centre.z, radius, edge)` — a radius of
    // 0 is none — their four swells, and four of `(downwind.x, downwind.z, weather swell, 0)`;
    // the first of these has in its w whether surf is only about the lees (`Water::surf_in_lees`).
    lees: array<vec4<f32>, 4>,
    lee_swell: vec4<f32>,
    lee_faces: array<vec4<f32>, 4>,
    // x = how much of the sea's sharpest crests break (`Water::whitecaps`), y = how steep the open sea
    // is (its slopes' spread), zw = the wind's heading.
    crests: vec4<f32>,
    // How sharp each wave pulls the crests, now and 0.9, 2.0 and 3.4 seconds ago (`crest_turns`): two
    // rows a wave, to be laid on the sine and the cosine of its phase. Zeros for a wave too short to break.
    crest_turns: array<vec4<f32>, 32>,
    // The waves ships make (`Renderer::set_ship_waves`): how many ships, then fourteen rows a ship
    // (`ShipWaves::rows`) — `(speed, length, strength, points)`, the circle that holds its waves
    // `(x, z, radius)` with how far astern they reach, and its track, `(x, z, metres astern)` a point. y = 1 while the short waves are in their tiles (`chop_tiles`).
    ship_count: vec4<f32>,
    ships: array<vec4<f32>, 56>,
    // The water from inside (`Water::inside`): the light it scatters, a = the net of light's strength;
    // what a metre of it takes, a = the shafts' strength.
    inside: vec4<f32>,
    extinction: vec4<f32>,
    // x = how open to the sky the water is (1 less `Underwater::roof`).
    open: vec4<f32>,
};
@group(0) @binding(18)
var<uniform> water: WaterUniforms;

// The frame behind the surface and its depth (`transmission.rs`), captured while a blended water
// surface is in view; and the sampler they are read with.
@group(0) @binding(3)
var t_behind: texture_2d<f32>;
@group(0) @binding(4)
var s_behind: sampler;
@group(0) @binding(14)
var t_behind_depth: texture_depth_2d;
#ifdef CLOUD_CUBES
// The clouds (`gizmo_renderer::clouds`): the desktop's. The forward-only path has the environment's
// cube in this slot, which nothing here reads.
@group(0) @binding(5)
var t_clouds: texture_cube_array<f32>;
#endif

#ifdef CHOP_TILES
// The sea's short waves (`gizmo_renderer::chop`), in three tiles: slope, the slope's square, how sharp
// the crests are.
@group(5) @binding(0)
var t_chop: texture_2d_array<f32>;
@group(5) @binding(1)
var s_chop: sampler;
#endif

// The sun's cascades (the desktop's shadow group, which the water's layout has always held).
#ifdef SUN_SHADOWS
@group(#{SUN_SHADOW_GROUP}) @binding(#{SUN_SHADOW_TEXTURE_BINDING})
var t_shadow: texture_depth_2d_array;
@group(#{SUN_SHADOW_GROUP}) @binding(#{SUN_SHADOW_SAMPLER_BINDING})
var s_shadow: sampler_comparison;
#else
#ifdef RAIN_MAP
// Without a sun, for the rain map's layer of the same array.
@group(#{SUN_SHADOW_GROUP}) @binding(#{SUN_SHADOW_TEXTURE_BINDING})
var t_shadow: texture_depth_2d_array;
@group(#{SUN_SHADOW_GROUP}) @binding(#{SUN_SHADOW_SAMPLER_BINDING})
var s_shadow: sampler_comparison;
#endif
#endif

@group(1) @binding(0)
var t_diffuse: texture_2d<f32>;
@group(1) @binding(1)
var s_diffuse: sampler;
// The texture pool's array (`texture_pool`): a pooled material's base colour is one of its layers.
@group(1) @binding(8)
var t_pool: texture_2d_array<f32>;

// The base colour at `uv`: the material's own texture, or, for `layer` above zero, layer `layer - 1`
// of its texture pool's array (`InstanceRaw::texture`) — `gizmo::material::base_colour`, for a shader
// that declares group 1 itself. Both sampled, one chosen: a branch on a per-instance value would put
// the sample in non-uniform control flow, and the one not wanted is a 1×1 placeholder.
fn base_colour(uv: vec2<f32>, layer: u32) -> vec4<f32> {
    let own = textureSample(t_diffuse, s_diffuse, uv);
    let pooled = textureSample(t_pool, s_diffuse, uv, i32(max(layer, 1u) - 1u));
    return select(own, pooled, layer > 0u);
}

struct SkeletonData {
    joints: array<mat4x4<f32>, 128>, // Maksimum 64 kemik destegi
};
@group(#{SKELETON_GROUP}) @binding(0)
var<uniform> skeleton: SkeletonData;
// A crowd model's joints are its model's baked poses (`InstanceRaw::skin`, `gizmo_renderer::crowd`):
// two rows of them, blended. Every other instance's are its skeleton's own.
// Columns, four to a matrix, as in `shader.wgsl`: an Adreno 618 read a `mat4x4` array in a storage buffer wrongly.
@group(#{SKELETON_GROUP}) @binding(1) var<storage, read> baked_poses: array<vec4<f32>>;
fn baked_pose(i: u32) -> mat4x4<f32> {
    return mat4x4<f32>(baked_poses[i * 4u], baked_poses[i * 4u + 1u], baked_poses[i * 4u + 2u], baked_poses[i * 4u + 3u]);
}
fn skin_joint(skin: vec4<f32>, joint: u32) -> mat4x4<f32> {
    if (skin.x < 0.5) {
        return skeleton.joints[joint];
    }
    let stride = u32(skin.w + 0.5);
    let a = baked_pose((u32(skin.x + 0.5) - 1u) * stride + joint);
    let b = baked_pose((u32(skin.y + 0.5) - 1u) * stride + joint);
    return a * (1.0 - skin.z) + b * skin.z;
}

struct InstanceRaw {
    model_matrix_0: vec4<f32>,
    model_matrix_1: vec4<f32>,
    model_matrix_2: vec4<f32>,
    model_matrix_3: vec4<f32>,
    albedo_color: vec4<f32>,
    pbr: vec4<f32>,
    // Mirrors `gpu_types::InstanceRaw`. Only `baked_lit.wgsl` reads these two, but every
    // shader indexing this buffer must declare them or its element stride is wrong.
    ambient: vec4<f32>,
    emissive: vec4<f32>,
    // `InstanceRaw::optics`: xyz = 1 − specular tint, w = 0xFFFFFF − a glass's volume (8 bits a channel).
    optics: vec4<f32>,
    // `InstanceRaw::texture`: x = 0, the material's own base colour, or one more than its layer
    // in the texture pool's array (`texture_pool`).
    texture: vec4<f32>,
    // `InstanceRaw::skin`: a crowd model's baked poses (`crowd`); x = 0 for every other instance.
    skin: vec4<f32>,
};

@group(#{INSTANCE_GROUP}) @binding(0)
var<storage, read> instances: array<InstanceRaw>;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) color: vec3<f32>,
    @location(2) normal: vec3<f32>,
    @location(3) tex_coords: vec2<f32>,
    @location(4) joint_indices: vec4<u32>,
    @location(5) joint_weights: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tex_coords: vec2<f32>,
    @location(3) world_position: vec3<f32>,
    @location(4) inst_albedo: vec4<f32>,
    // Where the base colour is (`InstanceRaw::texture.x`, `base_colour`).
    @location(7) @interpolate(flat) base_layer: u32,
    // Where this point of the surface rests in still water (world XZ): what the waves are a function of.
    @location(8) rest: vec2<f32>,
    // The sky's light on the water from above (`sky_light`): the same all over, so worked out at the
    // vertices and not three skies a pixel.
    @location(9) sky_light: vec3<f32>,
#ifdef PLANAR
    // The clip position again, for the screen coordinate of the reflection; and how much it reflects.
    @location(5) clip: vec4<f32>,
    @location(6) reflectance: f32,
#endif
};

// ── The sea ─────────────────────────────────────────────────────────────────────────────────
//
// Gerstner waves: the water that rests at `p` sways along each wave's direction and rises by its
// amplitude (`gizmo_math::sea` has the same sums, for what floats).

// How much of the open sea's waves stand over the water resting at `p`: 1 in the open, each lee's
// swell at its heart (`Sea::shelter`).
fn sea_shelter(p: vec2<f32>) -> f32 {
    var share = 1.0;
    for (var i = 0u; i < 4u; i += 1u) {
        let lee = water.lees[i];
        if (lee.z > 0.0) {
            // The side the wind comes from is left more of the sea (`Lee::factor`).
            let face = water.lee_faces[i];
            let from_centre = p - lee.xy;
            let d = length(from_centre);
            let upwind = -dot(from_centre, face.xy) / max(d, 1.0e-3);
            let weather = smoothstep(-0.1, 0.7, upwind) * smoothstep(0.0, 0.4 * lee.z, d)
                * step(0.5, dot(face.xy, face.xy));
            let swell = mix(water.lee_swell[i], face.z, weather);
            share *= swell + (1.0 - swell) * smoothstep(lee.z - lee.w, lee.z, d);
        }
    }
    return share;
}

// How much of its surf the water at `p` has (`Water::surf_in_lees`): all of it, or only within a lee,
// gone an edge's width outside.
fn surf_share(p: vec2<f32>) -> f32 {
    if (water.lee_faces[0].w < 0.5) {
        return 1.0;
    }
    var share = 0.0;
    for (var i = 0u; i < 4u; i += 1u) {
        let lee = water.lees[i];
        if (lee.z > 0.0) {
            share = max(share, 1.0 - smoothstep(lee.z, lee.z + lee.w, length(p - lee.xy)));
        }
    }
    return share;
}

// Where the water resting at `p` is at `t`, as an offset — of the waves a grid of `cell`-metre cells
// can carry (a wave shorter than two cells is left out, one longer than eight is whole; 0: all of them).
fn sea_displacement(p: vec2<f32>, t: f32, cell: f32) -> vec3<f32> {
    var d = vec3<f32>(0.0);
    let n = u32(water.shape.x);
    for (var i = 0u; i < n; i += 1u) {
        let a = water.waves[i * 2u];
        let b = water.waves[i * 2u + 1u];
        let carried = smoothstep(2.0, 8.0, 6.2832 / (a.z * max(cell, 1.0e-4)));
        let theta = a.z * dot(a.xy, p) - b.y * t;
        let c = cos(theta);
        d += carried * vec3<f32>(a.x * b.x * c, a.w * sin(theta), a.y * b.x * c);
    }
    return d * sea_shelter(p);
}

// The surface at the point resting at `p`, for a pixel `footprint` metres across: its slope
// (unnormalised normal), how far its crest is pulled together (the Jacobian of the sway: 1 on
// still water, toward 0 at a sharp crest), and the slope variance of the waves too short for the
// pixel to resolve — which are averaged into roughness, not drawn as sparkle.
struct SeaSurface {
    normal: vec3<f32>,
    jacobian: f32,
    unresolved: f32,
    // How high the chop's crests stand here, 0 … 1, where the breeze is laid on: where they whiten.
    chop: f32,
    // The share of their height the waves have here (`sea_shelter`): 1 on the open sea, a lee's swell
    // inside it.
    shelter: f32,
    // How much foam the breaking crests have left here, 0 … 1 (`Water::whitecaps`).
    broken: f32,
};

// The foam a crest leaves on the water it has passed: what is left of it at `crest_turns`' ages.
const CREST_LEFT: vec4<f32> = vec4<f32>(1.0, 0.78, 0.55, 0.36);

// The short waves at a point: how the surface leans under them, the variance of the slopes the pixel
// cannot show, and how high the longest of them stand (`SeaSurface::chop`).
struct Chop {
    lean: vec2<f32>,
    unresolved: f32,
    crests: f32,
};

#ifdef CHOP_TILES
// Out of the tiles, `strength` of the open sea's. `across` and `down`: `p`'s steps to the next pixels.
fn chop_tiles(p: vec2<f32>, across: vec2<f32>, down: vec2<f32>, strength: f32) -> Chop {
    var out: Chop;
    out.lean = vec2<f32>(0.0);
    out.unresolved = 0.0;
    // The tiles' edges, metres (`TILES` in `chop.rs`).
    var edges = array<f32, 3>(61.0, 17.3, 4.9);
    for (var i = 0; i < 3; i += 1) {
        let per = 1.0 / edges[i];
        let tile = textureSampleGrad(t_chop, s_chop, p * per, i, across * per, down * per);
        out.lean += tile.xy;
        out.unresolved += max(tile.z - dot(tile.xy, tile.xy), 0.0);
        if (i == 0) {
            // A crest is steeper than a trough. (0.1: the spread of these.)
            out.lean *= 1.0 + clamp(tile.w * 2.5, -0.4, 0.8);
            out.crests = 5.0 * tile.w;
        }
    }
    out.lean *= strength;
    out.unresolved *= strength * strength;
    return out;
}
#endif

// Eight trains of sines: what draws them where there are no tiles. `gusts`: how the breeze lies here.
fn chop_trains(p: vec2<f32>, t: f32, footprint: f32, wind: vec2<f32>, gusts: f32, lee: f32) -> Chop {
    var short: Chop;
    // (What bends the crests is wanted only where a train is worked out: see the loop.)
    var warp = vec2<f32>(0.0);
    if (footprint < 4.0) {
        warp = vec2<f32>(value_noise(p * 0.083 + 3.1), value_noise(p * 0.083 + 17.7)) - 0.5;
    }
    var length_m = 5.6;
    for (var j = 0u; j < 8u; j += 1u) {
        // A train too short for the pixel to show is not worked out: all it gives is its share of the
        // roughness, which needs none of its shape. (Its crests' whitecaps, the two longest trains',
        // are gone by a footprint of four metres.) Most of a sea seen from a deck is such pixels, and
        // the trains — a noise and three sines each, eight a pixel — were a quarter of the water's cost.
        let shown = smoothstep(1.5, 7.0, length_m / footprint);
        if (shown <= 0.0 && (j >= 2u || footprint > 4.0)) {
            let unseen = 0.075 * water.shape.z * gusts * (0.5 + 0.5 * lee);
            short.unresolved += unseen * unseen * 0.5;
            length_m *= 0.66;
            continue;
        }
        let ang = (fract(f32(j) * 0.61803 + 0.21) - 0.5) * 2.0 * min(0.8 + 0.11 * f32(j), 1.5);
        let ca = cos(ang);
        let sa = sin(ang);
        let dir = vec2<f32>(wind.x * ca - wind.y * sa, wind.x * sa + wind.y * ca);
        let k = 6.2832 / length_m;
        let pace = sqrt(1.5613 * length_m);
        // Groups some four waves long, running with the train at half its pace, as groups do.
        let group = clamp(2.4 * value_noise((p - dir * (0.5 * pace * t)) / (4.0 * length_m) + f32(j) * 13.7) - 0.35, 0.0, 1.7);
        let theta = k * (dot(dir, p) + dot(warp, vec2<f32>(dir.y, dir.x)) * length_m * 1.8) - k * pace * t + f32(j) * 1.7;
        let st = sin(theta);
        // (The breeze is half kept out of a lee too.)
        let slope = 0.075 * water.shape.z * gusts * (0.5 + 0.5 * lee);
        let lean = slope * group * cos(theta) * (1.0 + 0.8 * st);
        let seen = smoothstep(1.5, 7.0, length_m / footprint);
        short.lean += seen * lean * dir;
        short.unresolved += (1.0 - seen) * slope * slope * 0.5;
        // The two longest trains' crests are the ones that break.
        if (j < 2u) {
            short.crests += 0.5 * group * pow(max(st, 0.0), 3.0);
        }
        length_m *= 0.66;
    }
    return short;
}

fn sea_surface(p: vec2<f32>, t: f32, footprint: f32, across: vec2<f32>, down: vec2<f32>) -> SeaSurface {
    // The surface's tangents, ∂P/∂x = (fxx, sx, fxz) and ∂P/∂z = (fxz, sz, fzz), of the waves the
    // pixel resolves; and the sway's Jacobian of all of them.
    var sx = 0.0;
    var sz = 0.0;
    var fxx = 1.0;
    var fzz = 1.0;
    var fxz = 0.0;
    var jxx = 1.0;
    var jzz = 1.0;
    var jxz = 0.0;
    var unresolved = 0.0;
    // In a lee the waves are their share as high: their slopes and their sway too.
    let lee = sea_shelter(p);
    // How sharp the longer waves' crests are pulled together here, now and at the ages foam is left
    // from, in spreads of this sea's.
    var fold = vec4<f32>(0.0);
    let n = u32(water.shape.x);
    for (var i = 0u; i < n; i += 1u) {
        let a = water.waves[i * 2u];
        let b = water.waves[i * 2u + 1u];
        // A wave fades out of the normal and into the roughness as it gets short for the pixel:
        // whole at seven pixels a wave, gone at a pixel and a half. Smoothly, so that no wave has an
        // edge on the water where it stops (each one's would be a ring round the camera).
        let seen = smoothstep(1.5, 7.0, 6.2832 / (a.z * footprint));
        let theta = a.z * dot(a.xy, p) - b.y * t;
        let s = sin(theta);
        let c = cos(theta);
        let slope = lee * a.z * a.w;
        let pull = (lee * b.z * s) * vec3<f32>(a.x * a.x, a.y * a.y, a.x * a.y);
        jxx -= pull.x;
        jzz -= pull.y;
        jxz -= pull.z;
        if (seen > 0.0) {
            let lean = (seen * slope * c) * a.xy;
            sx += lean.x;
            sz += lean.y;
            fxx -= seen * pull.x;
            fzz -= seen * pull.y;
            fxz -= seen * pull.z;
        }
        unresolved += (1.0 - seen) * slope * slope * 0.5;
        fold += water.crest_turns[i * 2u] * s + water.crest_turns[i * 2u + 1u] * c;
    }
    // The cross product of the two tangents (`Sea::normal_at_rest`).
    var normal = vec3<f32>(sz * fxz - fzz * sx, fzz * fxx - fxz * fxz, fxz * sx - sz * fxx);
    normal = normal / max(normal.y, 0.05);
    // Chop: the short, wind-driven waves under the sea's own trains, in the normal only — a sea of a
    // dozen trains stops at a few metres' length, and the surface close to goes on down. Eight more
    // trains, fanned about the wind, the shorter the wider. Plain sines laid side by side read as
    // corduroy, so each comes in groups — its strength by a slow noise of its own, which runs with it
    // — and its crests bend, its phase pulled about by another; and a crest is steeper than a trough.
    let wind = water.crests.zw;
    // In patches, as a breeze lays them: stronger here, nearly glass there.
    let gusts = 0.35 + 1.3 * value_noise(p * 0.045 + wind * t * 0.4) * value_noise(p * 0.013 - wind * t * 0.1);
    var short: Chop;
#ifdef CHOP_TILES
    if (water.ship_count.y > 0.5) {
        // (The breeze is half kept out of a lee too.)
        short = chop_tiles(p, across, down, water.shape.z * gusts * (0.5 + 0.5 * lee));
    } else {
        short = chop_trains(p, t, footprint, wind, gusts, lee);
    }
#else
    short = chop_trains(p, t, footprint, wind, gusts, lee);
#endif
    normal -= vec3<f32>(short.lean.x, 0.0, short.lean.y);
    unresolved += short.unresolved;
    var out: SeaSurface;
    out.normal = normalize(normal);
    out.jacobian = jxx * jzz - jxz * jxz;
    out.unresolved = unresolved;
    out.chop = short.crests * clamp((gusts - 0.55) * 1.6, 0.0, 1.0) * lee;
    out.shelter = lee;
    out.broken = 0.0;
    if (water.crests.x > 0.0) {
        // The crests that stand out of this sea by so many times its own spread, fewer where the
        // breeze is slack; none on a sea too flat to break, nor in a lee (its slopes are its own).
        let bar = 2.5 - 1.1 * water.crests.x - 0.5 * (clamp(gusts, 0.35, 1.35) - 0.85);
        let sharp = smoothstep(vec4<f32>(bar), vec4<f32>(bar + 1.3), fold) * CREST_LEFT;
        let most = max(max(sharp.x, sharp.y), max(sharp.z, sharp.w)) * smoothstep(0.05, 0.15, water.crests.y * lee);
        if (most > 0.0) {
            // Torn: a crest breaks here and not a stride along it, in tongues drawn out down the wind.
            let along = vec2<f32>(dot(p, wind) * 0.16, dot(p, vec2<f32>(-wind.y, wind.x)) * 0.5);
            let torn = 0.6 * value_noise(along + 23.0) + 0.4 * value_noise(along * 2.7 + 5.0);
            out.broken = most * smoothstep(0.22, 0.72, torn);
        }
    }
    return out;
}

// A cheap value noise, 0..1, for breaking foam up.
fn hash2(p: vec2<f32>) -> f32 {
    // On whole numbers, as whole numbers: see `cloud_hash` in `common.wgsl` — on floats, one lattice
    // point could be given two values by the cells that share it, and those cells did not meet.
    let cell = vec2<u32>(vec2<i32>(p));
    var h = cell.x * 0x9E3779B1u + cell.y * 0x85EBCA77u;
    h = (h ^ (h >> 15u)) * 0x2C1B3C6Du;
    h = h ^ (h >> 13u);
    return f32(h >> 8u) * (1.0 / 16777216.0);
}

fn value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(hash2(i), hash2(i + vec2<f32>(1.0, 0.0)), u.x),
        mix(hash2(i + vec2<f32>(0.0, 1.0)), hash2(i + vec2<f32>(1.0, 1.0)), u.x),
        u.y,
    );
}

fn foam_noise(p: vec2<f32>, t: f32) -> f32 {
    let drift = vec2<f32>(t * 0.21, t * 0.13);
    return 0.55 * value_noise(p * 1.3 + drift) + 0.30 * value_noise(p * 3.7 - drift * 1.7)
        + 0.15 * value_noise(p * 9.1 + drift * 2.3);
}

// Foam's lace: 1 along the walls between the cells of a drifting, jittered grid one unit across,
// falling to 0 toward their middles — the net that white water thins into as its bubbles burst.
fn foam_lace(p: vec2<f32>, t: f32) -> f32 {
    let cell = floor(p);
    let f = fract(p);
    var nearest = 8.0;
    var second = 8.0;
    for (var y = -1; y <= 1; y += 1) {
        for (var x = -1; x <= 1; x += 1) {
            let g = vec2<f32>(f32(x), f32(y));
            let h = vec2<f32>(hash2(cell + g), hash2(cell + g + vec2<f32>(17.0, 6.0)));
            let at = g + 0.5 + 0.38 * sin(t * (0.5 + h.yx) + 6.2831853 * h) - f;
            let d = dot(at, at);
            if (d < nearest) {
                second = nearest;
                nearest = d;
            } else if (d < second) {
                second = d;
            }
        }
    }
    return 1.0 - clamp((sqrt(second) - sqrt(nearest)) * 3.2, 0.0, 1.0);
}

// How white the water is where foam covers `cover` of it (0 … 1): whole where it is thick, and as it
// thins, holes opening at the middles of the lace's cells until only its threads are left. `streaks`
// (0 … 1) tears it unevenly. Not a dimmer sheet: foam is white or it is not there.
fn foam_cover(cover: f32, lace: f32, streaks: f32) -> f32 {
    // (More of the soft streaks than of the lace's threads, and a wide, soft edge: thin foam is a
    // haze of bubbles with a few threads in it, not wire.)
    let body = lace * 0.42 + streaks * 0.58;
    return clamp((body - (1.0 - cover * 1.45)) / 0.75, 0.0, 1.0) * step(0.001, cover);
}

// `foam_cover` of what thinning foam breaks into at the sea's point `rest`: its lace — two sizes of it,
// most of a metre and a hand's breadth, pulled about by a slow noise so that it is no honeycomb; past
// where a pixel of `footprint` metres resolves them, their mean — and the streaks it is drawn out in.
fn torn_foam(cover: f32, rest: vec2<f32>, time: f32, footprint: f32) -> f32 {
    // (The broad ones first: where no more of the fine ones could leave any, they are not worked out.)
    let broad = foam_noise(rest * 0.7, time) * 0.4;
    if (foam_cover(cover, 1.0, broad + 0.6) <= 0.0) {
        return 0.0;
    }
    let streaks = foam_noise(rest * 2.3, time * 1.7) * 0.6 + broad;
    // Where the streaks leave none of it even on a thread, the lace is not worked out: it is the
    // dearest thing here, and most of a crest's foam is so thin.
    if (foam_cover(cover, 1.0, streaks) <= 0.0) {
        return 0.0;
    }
    let resolved = clamp(1.0 - footprint * 0.35, 0.0, 1.0);
    var lace = 0.45;
    if (resolved > 0.0) {
        let pull = vec2<f32>(value_noise(rest * 0.9 + 5.3), value_noise(rest * 0.9 + 41.7)) - 0.5;
        var threads = foam_lace(rest * 1.3 + pull * 1.6, time * 0.7);
        if (threads < 0.7) {
            threads = max(threads, foam_lace(rest * 3.9 + pull * 2.3 + 7.3, time) * 0.7);
        }
        lace = mix(0.45, threads, resolved);
    }
    return foam_cover(cover, lace, streaks);
}

// How far past the surface point `world_position` the opaque world is along the eye's line through
// `pixel`, from the depth the frame had before anything blended was drawn: the water's depth there, as
// the eye sees through it. Negative when that point is in front of the surface (a bent line that landed
// on something nearer); a very large number where only sky is behind, or where nothing was captured.
fn water_depth(pixel: vec2<i32>, world_position: vec3<f32>, view_dir: vec3<f32>) -> f32 {
    let dims = vec2<i32>(textureDimensions(t_behind_depth));
    let p = clamp(pixel, vec2<i32>(0), dims - vec2<i32>(1));
    let d = textureLoad(t_behind_depth, p, 0);
    if (d >= 1.0) {
        return 1.0e6;
    }
    let uv = (vec2<f32>(p) + 0.5) / vec2<f32>(dims);
    let h = scene.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    // `view_dir` runs from the surface to the eye: what is behind the surface is the other way.
    return dot(world_position - h.xyz / h.w, view_dir);
}

// The waves of one end of a hull, of height 1, `astern` metres behind that end and `abeam` metres off
// the track (unsigned): `water.rs`'s `ship_end`, which says what each part is.
fn ship_end(astern: f32, abeam: f32, k0: f32, len: f32, reach: f32) -> f32 {
    let behind = max(astern, 0.0);
    let start = 0.08 * len;
    let off = sqrt(abeam * abeam + 0.25) - 0.5;
    let ahead = smoothstep(-start, 0.0, astern);
    let decay = inverseSqrt(1.0 + behind / (0.5 * len));
    let far = 1.0 - smoothstep(0.6 * reach, reach, astern);
    let width = start + 0.10 * behind;
    let from_edge = (off - 0.3536 * behind) / width;
    let arms = cos(1.5 * k0 * (0.8165 * astern - 0.5774 * off)) * exp(-from_edge * from_edge);
    let across = 0.45 * cos(k0 * astern + 1.0)
        * (1.0 - smoothstep(0.5, 1.0, off / (0.3536 * behind + start)))
        * smoothstep(0.0, 0.5 * len, astern);
    return ahead * decay * far * (arms + across);
}

// The ships' waves at the world point `p` (`Renderer::set_ship_waves`, `ShipWaves::height`): how far
// the surface stands above the sea's own (x), and how much of the bow's wave is breaking (y, 0 … 1).
// A point outside every ship's circle looks at none; `cell` (a vertex's: its ring's cell size, 0 for
// a pixel) leaves out the waves too short for cells that size to carry.
fn ship_waves_at(p: vec2<f32>, cell: f32) -> vec2<f32> {
    var out = vec2<f32>(0.0);
    let ships = u32(water.ship_count.x);
    for (var k = 0u; k < ships; k += 1u) {
        let base = k * 14u;
        let what = water.ships[base];
        let bounds = water.ships[base + 1u];
        if (distance(p, bounds.xy) > bounds.z) {
            continue;
        }
        let speed = what.x;
        let len = what.y;
        let reach = bounds.w;
        let points = u32(what.w);
        // The nearest stretch of the track, and where `p` is by it: metres astern, metres abeam.
        var best = 3.0e38;
        var astern = 0.0;
        var abeam = 0.0;
        for (var i = 0u; i + 1u < points; i += 1u) {
            let a = water.ships[base + 2u + i];
            let b = water.ships[base + 3u + i];
            let stretch = b.z - a.z;
            let dir = (b.xy - a.xy) / stretch;
            let rel = p - a.xy;
            let t = dot(rel, dir);
            let held = clamp(t, 0.0, stretch);
            let off = rel - dir * held;
            let d = dot(off, off);
            if (d < best) {
                best = d;
                // Off either end of the track its line is carried on.
                let free = (i == 0u && t < 0.0) || (i + 2u == points && t > stretch);
                let lateral = dir.x * rel.y - dir.y * rel.x;
                astern = a.z + select(held, t, free);
                abeam = select(sqrt(d), abs(lateral), free);
            }
        }
        let behind = max(astern, 0.0);
        if (astern < -0.08 * len || astern > reach || abeam > 0.3536 * behind + 3.0 * (0.08 * len + 0.10 * behind)) {
            continue;
        }
        let k0 = 9.81 / (speed * speed);
        // (A ring whose cells cannot carry the arms' crests, two thirds of the ship's speed apart, is
        // not moved by them.)
        let carried = select(1.0, smoothstep(2.0, 8.0, 4.189 / (k0 * max(cell, 1.0e-4))), cell > 0.0);
        let amplitude = what.z * min(0.13 * speed * speed / 9.81, 0.9) * smoothstep(0.3, 1.2, speed) * carried;
        let bow = ship_end(astern, abeam, k0, len, reach);
        out.x += amplitude * (bow + 0.6 * ship_end(astern - len, abeam, k0, len, reach));
        // The bow's own wave, where it stands highest and nearest the bow, breaks at speed.
        out.y = max(out.y, clamp((bow - 0.5) * 2.5, 0.0, 1.0) * exp(-behind / (0.6 * len)) * smoothstep(2.0, 4.5, speed));
    }
    return out;
}

// How white the wake is at the world point `p` (`Renderer::set_wake`): the sum of its patches, each
// falling off to nothing at its radius. A pixel outside the circle that holds the wake looks at none.
fn wake_at(p: vec2<f32>) -> vec2<f32> {
    let bounds = water.wake_bounds;
    if (bounds.w < 0.5 || distance(p, bounds.xy) > bounds.z) {
        return vec2<f32>(0.0);
    }
    var white = 0.0;
    var churned = 0.0;
    let n = u32(bounds.w);
    for (var i = 0u; i < n; i += 1u) {
        let w = water.wakes[i];
        var at = w.xy;
        var radius = abs(w.z);
        var strength = w.w;
        // Joined to the patch before it (a negative radius): the nearest point of the band between
        // the two, its width and whiteness between theirs.
        if (w.z < 0.0 && i > 0u) {
            let v = water.wakes[i - 1u];
            let along = w.xy - v.xy;
            let t = clamp(dot(p - v.xy, along) / max(dot(along, along), 1.0e-6), 0.0, 1.0);
            at = v.xy + along * t;
            radius = mix(abs(v.z), radius, t);
            strength = mix(v.w, strength, t);
        }
        let d = distance(p, at) / max(radius, 1.0e-3);
        // The strongest patch here, not their sum: a trail of overlapping patches thins as each of
        // them does, instead of staying whole until the last has gone.
        white = max(white, strength * clamp(1.0 - d * d, 0.0, 1.0));
        // The water a hull has churned stays full of fine bubbles long after its foam has gone, and
        // further out than it: half as wide again, and fading as the square root.
        churned = max(churned, sqrt(strength) * clamp(1.0 - d * d * 0.45, 0.0, 1.0));
    }
    return vec2<f32>(clamp(white, 0.0, 1.0), clamp(churned, 0.0, 1.0));
}

// The sky's light on the water from above: straight up, and — where a sun stands — a third of the way
// up toward it and away from it. A low sun's sky is dark overhead and bright round the horizon, and the
// sea under it is lit by both.
fn sky_light() -> vec3<f32> {
    let up = sky(vec3<f32>(0.0, 1.0, 0.0), 1.0);
    if (scene.sun_direction.w < 0.5) {
        return up;
    }
    let to_sun = -scene.sun_direction.xyz;
    let low = normalize(vec3<f32>(to_sun.x, 0.0, to_sun.z) + vec3<f32>(1.0e-4, 0.0, 0.0)) * 0.87;
    return 0.4 * up + 0.3 * sky(vec3<f32>(low.x, 0.5, low.z), 1.0) + 0.3 * sky(vec3<f32>(-low.x, 0.5, -low.z), 1.0);
}

// The scene's sky along `dir`, `roughness` rough: what the lit shaders light and reflect by.
fn sky(dir: vec3<f32>, roughness: f32) -> vec3<f32> {
    return scene_environment(
        dir, roughness, scene.sky_zenith, scene.sky_horizon.rgb, scene.sky_ground.rgb, scene.environment_preset,
        scene.environment_preset_b, scene.environment_blend_t, scene.sun_direction,
    );
}

// The same sky without its clouds (`Sky::with_clouds`: an atmosphere keeps them in its horizon's green
// and blue): what a mirrored surface lays its capture over, which has the clouds in it already.
fn clear_sky(dir: vec3<f32>, roughness: f32) -> vec3<f32> {
    var horizon = scene.sky_horizon.rgb;
    if (horizon.r < 0.0) {
        horizon = vec3<f32>(horizon.r, 0.0, 0.0);
    }
    return scene_environment(
        dir, roughness, scene.sky_zenith, horizon, scene.sky_ground.rgb, scene.environment_preset,
        scene.environment_preset_b, scene.environment_blend_t, scene.sun_direction,
    );
}

@vertex
fn vs_main(@builtin(instance_index) instance_idx: u32, input: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.color = input.color;
    out.tex_coords = input.tex_coords;

    let inst = instances[instance_idx];
    let model = mat4x4<f32>(
        inst.model_matrix_0,
        inst.model_matrix_1,
        inst.model_matrix_2,
        inst.model_matrix_3,
    );

    var skin_mat = mat4x4<f32>(
        vec4<f32>(1.0, 0.0, 0.0, 0.0),
        vec4<f32>(0.0, 1.0, 0.0, 0.0),
        vec4<f32>(0.0, 0.0, 1.0, 0.0),
        vec4<f32>(0.0, 0.0, 0.0, 1.0)
    );
    if (input.joint_weights.x + input.joint_weights.y + input.joint_weights.z + input.joint_weights.w > 0.0) {
        skin_mat =
            input.joint_weights.x * skin_joint(inst.skin, input.joint_indices.x) +
            input.joint_weights.y * skin_joint(inst.skin, input.joint_indices.y) +
            input.joint_weights.z * skin_joint(inst.skin, input.joint_indices.z) +
            input.joint_weights.w * skin_joint(inst.skin, input.joint_indices.w);
    }

    // The waves are a function of where the water rests in the WORLD: a grid that follows the camera,
    // or two tiles side by side, show one sea. (They were a function of the mesh's own coordinates,
    // and two water tiles did not meet.)
    let skinned_pos = skin_mat * vec4<f32>(input.position, 1.0);
    let rest = model * vec4<f32>(skinned_pos.xyz, 1.0);
    let time = scene.cascade_params.z;  // x=znear, y=1/shadowRes, z=time, w=point-caster idx+1
    // `ocean_grid` writes its ring's cell size in the vertex colour's red, green and blue zero; any
    // other mesh is taken to carry every wave.
    let cell = select(0.0, input.color.r, input.color.g == 0.0 && input.color.b == 0.0);
    var world_pos = rest.xyz + sea_displacement(rest.xz, time, cell);
    // And the waves ships make stand on the sea's own.
    world_pos.y += ship_waves_at(rest.xz, max(cell, 1.0e-4)).x;

    out.rest = rest.xz;
    out.world_position = world_pos;
    out.normal = vec3<f32>(0.0, 1.0, 0.0);
    out.inst_albedo = inst.albedo_color;
    out.base_layer = u32(inst.texture.x);

    out.clip_position = project(scene.view_proj, scene.camera_pos.xyz, world_pos);
#ifdef PLANAR
    out.clip = out.clip_position;
    out.reflectance = inst.ambient.x;
#endif

    out.sky_light = sky_light();
    return out;
}

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let fog = height_fog(in.world_position, scene.camera_pos.xyz, scene.fog, scene.fog_shape);
#ifdef PLANAR
    // `PlanarReflection` on the water: group 1's texture is the capture, not a material's.
    let tex_color = vec4<f32>(1.0);
#else
    let tex_color = base_colour(in.tex_coords, in.base_layer);
#endif
    // The surface's own colour is a tint over the water's: white leaves it as `Water` says.
    let tint = in.inst_albedo.rgb * tex_color.rgb;
    let time = scene.cascade_params.z;

    let to_camera = scene.camera_pos.xyz - in.world_position;
    let dist = length(to_camera);
    let view_dir = to_camera / max(dist, 1.0e-4);
    // A pixel's width on the surface, metres: what decides which waves it can show.
    let footprint = max(length(fwidth(in.rest)), 1.0e-4);
    var surface = sea_surface(in.rest, time, footprint, dpdx(in.rest), dpdy(in.rest));
    // The waves ships make: their slope leans the surface, for as long as a pixel resolves them.
    // Their slope from their height under the neighbouring pixels (the height is one reckoning; its
    // slope by itself would be seven).
    let ship = ship_waves_at(in.rest, 0.0);
    let across = dpdx(in.rest);
    let down = dpdy(in.rest);
    let rise = vec2<f32>(dpdx(ship.x), dpdy(ship.x));
    if (ship.x != 0.0) {
        // (rise = the slope laid along the two steps of the pixel grid: solved back for the slope.)
        let det = across.x * down.y - across.y * down.x;
        let slope = vec2<f32>(rise.x * down.y - rise.y * across.y, rise.y * across.x - rise.x * down.x)
            / select(det, 1.0e-9, abs(det) < 1.0e-9);
        let seen = smoothstep(1.5, 7.0, 4.0 / footprint);
        let flat = surface.normal / max(surface.normal.y, 0.05);
        let lean = clamp(slope, vec2<f32>(-1.0), vec2<f32>(1.0)) * seen;
        surface.normal = normalize(vec3<f32>(flat.x - lean.x, 1.0, flat.z - lean.y));
    }
    // The rings falling rain leaves, as on a puddle (`rain_ripples`), where nothing keeps it off: on the
    // water, so that they ride with it.
    if (scene.wetness.w > 0.0) {
        var open = 1.0;
#ifdef RAIN_MAP
        open = rain_exposure(t_shadow, s_shadow, i32(#{RAIN_LAYER}), scene.rain_view_proj, scene.rain_params, in.world_position);
#endif
        let resting = vec3<f32>(in.rest.x, 0.0, in.rest.y);
        let rings = rain_ripples(scene.wetness, resting, time, footprint, vec3<f32>(0.0, open, 0.0));
        let flat = surface.normal / max(surface.normal.y, 0.05);
        surface.normal = normalize(vec3<f32>(flat.x - rings.x, 1.0, flat.z - rings.y));
        surface.unresolved += rings.z;
    }
    // Seen from below, the surface faces down.
    let N = select(-surface.normal, surface.normal, front);
    let NoV = max(dot(N, view_dir), 1.0e-3);

    // Roughness: the water's own, plus the waves the pixel cannot resolve (their slope variance).
    let rough = clamp(sqrt(water.shallow.a * water.shallow.a + 1.6 * surface.unresolved), 0.03, 1.0);

    let has_sun = scene.sun_direction.w;
    let L = normalize(-scene.sun_direction.xyz);
    // What stands between the sun and this point of the water — a hull, a cliff — shades it.
    var lit_by_sun = 1.0;
#ifdef SUN_SHADOWS
    let view_depth = dot(in.world_position - scene.camera_pos.xyz, scene.camera_forward.xyz);
    let shadow_fade = shadow_distance_fade(view_depth, scene.cascade_splits.w);
#ifdef SUN_SHADOW_PER_VERTEX
    // The forward-only path's one cascade, one tap. The coordinate is worked out here and not at the
    // vertices as the lit shader's is: the sea's cells far off are wider than the shadows on them.
    if (has_sun > 0.5 && shadow_fade > 0.0) {
        let coord = sun_shadow_coord(scene.light_view_proj[0], in.world_position);
        let up = vec3<f32>(0.0, 1.0, 0.0);
        lit_by_sun = mix(1.0, sun_shadow_tap(t_shadow, s_shadow, coord, up, L, scene.shadow_bias.x), shadow_fade);
    }
#else
    if (has_sun > 0.5 && shadow_fade > 0.0) {
        var cascade = 3u;
        if (view_depth < scene.cascade_splits.z) { cascade = 2u; }
        if (view_depth < scene.cascade_splits.y) { cascade = 1u; }
        if (view_depth < scene.cascade_splits.x) { cascade = 0u; }
        // The still surface's plane: the waves' slopes would only make the shadow's edge crawl.
        let flat_n = vec3<f32>(0.0, 1.0, 0.0);
        let axes = receiver_axes(dpdx(in.world_position), dpdy(in.world_position), flat_n);
        lit_by_sun = mix(
            1.0,
            sun_shadow_visibility(
                t_shadow, s_shadow, scene.light_view_proj[cascade], i32(cascade), scene.cascade_params.y,
                in.world_position, flat_n, axes, L, scene.shadow_bias.xy, scene.camera_forward.w,
            ),
            shadow_fade,
        );
    }
#endif
#endif
#ifdef CLOUD_CUBES
    lit_by_sun *= cloud_shadow(in.world_position, L, t_clouds, s_behind, scene.cloud_state);
#endif
    let sun = scene.sun_color.xyz * scene.sun_color.w * has_sun * lit_by_sun;
    let sky_up = in.sky_light;

    let level = water.shape.y;
    let crest = clamp((in.world_position.y - level) / max(water.foam.a, 0.05), -1.0, 1.0);
    let deep = water.deep.rgb * tint;
    let shallow = water.shallow.rgb * tint;
    let sun_in = sun * max(L.y, 0.0);
    var body = deep * (sky_up * 1.1 + sun_in * 0.55);
    // Light through a crest toward the eye, looking into the sun — where the water is thin, high on
    // a wave and on the slope that faces the eye; and the lit colour of the high water.
    let facing = clamp(1.0 - NoV * 2.5, 0.0, 1.0);
    let through = pow(max(dot(view_dir, -L), 0.0), 4.0) * max(crest, 0.0) * (0.35 + 0.65 * facing);
    body += shallow * sun * (0.35 * through + 0.03 * max(crest, 0.0)) + shallow * sky_up * 0.10 * max(crest, 0.0);

    // ── What is behind the surface, bent and absorbed (a blended surface only) ──
    var depth_here = 1.0e6;
    if (in.inst_albedo.a < 0.99 && front) {
        let dims = vec2<f32>(textureDimensions(t_behind_depth));
        let pixel = in.clip_position.xy;
        let straight = water_depth(vec2<i32>(pixel), in.world_position, view_dir);
        depth_here = max(straight, 0.0);
        // Bent by the surface's slope, less with distance and where the water is thin.
        let bend = N.xz * water.deep.a * 28.0 / (1.0 + dist * 0.25) * clamp(depth_here * 0.6, 0.0, 1.0);
        var at = pixel + bend;
        var behind_d = water_depth(vec2<i32>(at), in.world_position, view_dir);
        if (behind_d < 0.0) {
            // The bent line landed on something in front of the water: take the straight one.
            at = pixel;
            behind_d = straight;
        }
        let through_water = max(behind_d, 0.0);
        if (through_water < 1.0e5) {
            let behind = textureSampleLevel(t_behind, s_behind, at / dims, 0.0).rgb;
            let kept = exp(-water.absorb.rgb / max(tint, vec3<f32>(0.05)) * through_water);
            body = behind * kept + body * (vec3<f32>(1.0) - kept);
        }
    }

    // ── What the surface reflects ──
    let fresnel = 0.02 + 0.98 * pow(1.0 - NoV, 5.0);
    var R = reflect(-view_dir, N);
    // A wave's far slope reflects the sea behind it, which is not captured: take the sky just over
    // the horizon there, as the eye does at that distance.
    R.y = abs(R.y) + 0.02;
    R = normalize(R);
#ifdef PLANAR
    // Where this fragment lands on screen, mirrored left to right (see `planar_mirror.wgsl`), pushed
    // by the wave normal so the picture breaks up. Far waves are small on screen and their normals
    // would only sparkle, so the push falls off with distance. Clamped by the sampler at the edge.
    let ndc = in.clip.xy / in.clip.w;
    let ripple = N.xz * 0.12 / (1.0 + in.clip.w * 0.04);
    let mirror_uv = vec2<f32>(1.0 - (ndc.x * 0.5 + 0.5), 0.5 - ndc.y * 0.5) + ripple;
    // The capture is the scene in a flat mirror. That is right for what stands on the water and wrong
    // for the sky: each face of a rough sea reflects the sky from its own direction — bright horizon
    // on the faces turned up to it, dark zenith on the others — and one flat mirror's sky on every
    // face is what made the surface an oiled sheet. So the sky is each face's own (`clear_sky(R)`), and
    // the capture is laid over it only where it shows something that is not the sky it would mirror.
    // The clear sky, on both hands: clouds are in the capture, and come from there as a ship does
    // (worked out per face as well they were worked out twice a pixel, over half the screen — a
    // millisecond of a 1080p frame — and stood in the water twice wherever the two disagreed).
    let captured = textureSample(t_diffuse, s_diffuse, mirror_uv).rgb;
    var flat_r = reflect(-view_dir, vec3<f32>(0.0, 1.0, 0.0));
    flat_r.y = abs(flat_r.y) + 0.02;
    let mirrored_sky = clear_sky(normalize(flat_r), 0.0);
    let apart = captured - mirrored_sky;
    let scale = max(dot(captured, vec3<f32>(0.33)), dot(mirrored_sky, vec3<f32>(0.33))) + 0.02;
    let standing = smoothstep(0.08, 0.3, length(apart) / scale);
    let reflected = mix(clear_sky(R, rough), captured, standing);
    let f = in.reflectance + (1.0 - in.reflectance) * fresnel;
#else
    var reflected = vec3<f32>(0.0);
    // (Seen from below it reflects no sky, and the sky's clouds are the dearest thing here.)
    if (front) {
        reflected = sky(R, rough);
#ifdef CLOUD_CUBES
        reflected = clouds_over(
            reflected, R, rough, t_clouds, s_behind, scene.cloud_moved, scene.cloud_state, scene.sky_zenith.a,
            vec2<f32>(scene.sky_horizon.w, scene.sky_ground.w),
        );
#else
        reflected += flat_lightning(R, scene.sky_horizon, scene.sky_ground.w);
#endif
    }
    let f = fresnel;
#endif

    // The sun's glitter: GGX about the half vector, on the resolved normal.
    let H = normalize(L + view_dir);
    let NoL = max(dot(N, L), 0.0);
    let NoH = max(dot(N, H), 0.0);
    let VoH = max(dot(view_dir, H), 0.0);
    let f_h = 0.02 + 0.98 * pow(1.0 - VoH, 5.0);
    let glitter = sun * (D_GGX(NoH, rough) * V_SmithJointGGX(NoV, NoL, rough) * f_h * NoL);

    var lit = body * (1.0 - f) + reflected * f + glitter;

    // ── Foam: where a crest is pulled sharp, and where the water meets what stands in it ──
    // What breaks it up — two drifting noises — is worked out only where there is foam to break up:
    // over most of a sea there is none, and they were a twelfth of the water's cost.
    let foams = step(0.001, water.shape.w);
    let threshold = mix(0.3, 0.95, water.shape.w);
    let crest_foam = clamp((threshold - surface.jacobian) / 0.32, 0.0, 1.0) * foams;
    // Whitecaps: where the breeze is laid on, the chop's highest crests break.
    let cap_foam = clamp((surface.chop - (1.25 - 0.6 * water.shape.w)) * 4.0, 0.0, 1.0) * foams
        * clamp(1.0 - footprint * 0.25, 0.0, 1.0) * step(water.crests.x, 0.0);
    // A hand's width of it along the eye's line through the water, thinning outward.
    let contact = clamp(1.0 - depth_here / 0.28, 0.0, 1.0) * foams;
    // (The bottom under this point, for surf: worked out here, where every pixel passes, because it
    // is read from what is behind neighbouring pixels.)
    // In a lee the surf is as little as the waves: it reaches to as small a share of its depth as
    // the waves are of their height there (and is as much the fainter, below). It reached as deep
    // in a cove where the sea lies still as on an open beach: a harbour's shallows were a sheet of
    // white from the shore to a metre's depth.
    let quiet = surface.shelter;
    let surf_reach = water.absorb.w * (0.3 + 0.7 * quiet) * surf_share(in.rest);
    // How what is behind the water lies, from its points under neighbouring pixels: its face, turned
    // up. From it, two things.
    let behind_at = in.world_position - view_dir * depth_here;
    var face = cross(dpdx(behind_at), dpdy(behind_at));
    face = face / max(length(face), 1.0e-12) * sign(face.y + 1.0e-9);
    // The depth of the bottom straight under this point of the surface — not along the eye's line,
    // which from low over the water runs a long way under it and meets a shelving bottom far off,
    // nearer the shore, so that a beach seen from the sea wore a band of white many metres wide and
    // the same beach seen from above a narrow one. The bottom is taken flat about where the line
    // meets it.
    let bottom = depth_here * max(dot(face, view_dir), 0.0) / max(face.y, 0.05);
    // A wall standing in the water — a hull, a quay, a pile — is not a bottom coming up, though the
    // eye's line through the water meets it as near: there surf was a white stripe painted along a
    // ship's side. Surf is for a face turned up, a bottom that shelves, and thins to nothing as the
    // face stands upright. (What stands in the water keeps the hand's width of foam above.)
    // And only where that face can be told: at an edge of what is behind — where the bottom's mesh
    // ends under water, at a hull's outline against the deep — the points under neighbouring pixels
    // are metres apart or one of them is nothing, the face they give is no face, and the depth worked
    // out from it was a dotted white line drawn along that edge.
    let told = 1.0 - smoothstep(0.15, 0.4, fwidth(depth_here) / (0.5 * depth_here + 0.5));
    let shelving = smoothstep(0.35, 0.75, face.y) * told;
    // From below the surface is a window and a mirror, and none of what follows. (Here, past the last
    // of what is read from neighbouring pixels.)
    if (!front) {
        return vec4<f32>(surface_from_below(in, surface.normal, view_dir, rough, sun, L), 1.0);
    }
    let surfs = surf_reach > 0.0 && bottom < surf_reach && shelving > 0.0 && water.shape.w > 0.001;
    var breakup = 0.5;
    // (The bow's wave of a ship at speed breaks white: `ship_waves_at`.)
    let bow_foam = ship.y * foams;
    if (crest_foam > 0.0 || contact > 0.0 || surfs || bow_foam > 0.0) {
        breakup = foam_noise(in.rest, time);
    }
    var foam = 0.0;
    if (crest_foam > 0.0 || cap_foam > 0.0) {
        let fine = foam_noise(in.rest * 3.1, time * 1.3);
        foam = crest_foam * (clamp(breakup * 2.6 - 0.7, 0.0, 1.0) * clamp(fine * 2.4 - 0.5, 0.0, 1.0) * clamp(1.0 - footprint * 0.35, 0.0, 1.0)
            + clamp(footprint * 0.35, 0.0, 1.0) * 0.4);
        foam = max(foam, cap_foam * clamp(fine * 2.0 - 0.3, 0.0, 1.0));
    }
    // The crests that broke (`Water::whitecaps`): whole on the crest, lace and threads behind it.
    if (surface.broken > 0.0) {
        foam = max(foam, torn_foam(surface.broken, in.rest, time, footprint));
    }
    foam = max(foam, contact * contact * clamp(breakup * 2.2 - 0.3, 0.0, 1.0));
    foam = max(foam, bow_foam * clamp(breakup * 2.4 - 0.25, 0.0, 1.0));
    // Surf (`Water::surf`): over a bottom that comes up under the surface the water whitens — whole at
    // its edge, where a wave runs out over the sand, thinning into lace out to the depth given — in
    // bands that wash in (their phase runs with the depth, so they lie along the shore). Worked out
    // only over a bottom so near.
    if (surfs) {
        let shoal = (1.0 - bottom / surf_reach) * shelving;
        let wash = 0.5 + 0.5 * sin(bottom / surf_reach * 8.0 + time * 1.1 + breakup * 4.0);
        let edge = clamp(1.0 - bottom / (0.18 * surf_reach), 0.0, 1.0);
        // (more of it along one stretch of a shore than the next)
        let stretch = clamp(0.5 + 1.0 * value_noise(in.rest * 0.05 + 11.0), 0.0, 1.0);
        let whole = clamp(shoal * (0.5 + 0.5 * wash) * stretch + 0.45 * edge * shelving, 0.0, 1.0)
            * (0.45 + 0.55 * quiet);
        foam = max(foam, torn_foam(whole, in.rest, time, footprint));
    }
    // The wake a game laid: whole where it is fresh, thinning into lace and then threads. Two sizes of
    // lace, most of a metre and a hand's breadth; past where a pixel resolves them, their mean. Worked
    // out only where a wake lies: the lace is the dearest thing here, and most of a sea has none.
    let wake = wake_at(in.world_position.xz);
    if (wake.y > 0.0) {
        // Churned water: milky with fine bubbles, the shallow colour lit from above, under the foam
        // and round it.
        let milky = shallow * (sky_up * 1.5 + sun_in * 0.8);
        lit = mix(lit, milky, 0.55 * wake.y * wake.y);
    }
    if (wake.x > 0.0) {
        foam = max(foam, torn_foam(wake.x, in.rest, time, footprint));
    }
    // Foam is a heap of bubbles, not paint: lit by the sky and, where its face is turned to it, by the
    // sun; uneven, brighter where the bubbles are piled; and thin foam lets the water show through.
    // (Worked out only where there is foam: over most of a sea there is none.)
    var bubbles = 0.5;
    if (foam > 0.0) {
        bubbles = foam_noise(in.rest * 11.0, time * 2.3);
    }
    let foam_sun = sun * (0.2 + 0.7 * max(dot(N, L), 0.0));
    let foam_lit = water.foam.rgb * (sky_up * 0.95 + foam_sun) * (0.78 + 0.3 * bubbles);
    let foam_cover_here = clamp(foam, 0.0, 1.0);
    lit = mix(lit, foam_lit, foam_cover_here * (0.55 + 0.45 * foam_cover_here) * (0.85 + 0.15 * bubbles));

    // The surface is drawn whole: what is behind it is already in `body`.
    return vec4<f32>(apply_fog(lit, fog), 1.0);
}

// ── The water from inside (`Water::inside`) ───────────────────────────────────────────────────

// How much of the light from above a metre of depth takes: less than of what is seen along it, since
// what is scattered on the way down still arrives.
fn down_loss() -> vec3<f32> {
    return water.extinction.rgb * 0.22;
}

// The way up to the sun as it stands in the water: bent toward the vertical at the surface, so that
// even a setting sun's light comes down at half a right angle.
fn sun_in_water() -> vec3<f32> {
    let level = -scene.sun_direction.xz / 1.333;
    return vec3<f32>(level.x, sqrt(max(1.0 - dot(level, level), 0.0)), level.y);
}

// The water's own light toward the eye along `dir` where it stands `depth` metres under the surface, in
// two parts, what the sky lights and what the sun does: more from above than from below, and the sun's
// far more from its own side (Henyey–Greenstein, g = 0.7, evened out by what is scattered twice).
fn water_glow(dir: vec3<f32>, sky_up: vec3<f32>) -> vec3<f32> {
    return water.inside.rgb * sky_up * water.open.x * mix(0.35, 1.6, smoothstep(-1.0, 1.0, dir.y));
}

fn water_sunglow(dir: vec3<f32>) -> vec3<f32> {
    if (scene.sun_direction.w < 0.5) {
        return vec3<f32>(0.0);
    }
    let along = dot(dir, sun_in_water());
    let phase = 0.51 / pow(1.49 - 1.4 * along, 1.5);
    let height = max(-scene.sun_direction.y, 0.0);
    return water.inside.rgb * scene.sun_color.xyz * scene.sun_color.w * (0.2 + 0.8 * height) * (0.16 + 0.2 * phase);
}

// The net of light waves throw on what is under them, about 1 on average, at the surface point `p`: how
// much the slopes of half a dozen of them pull neighbouring rays together, which is one over the
// determinant of where the rays land.
fn light_net(p: vec2<f32>, t: f32) -> f32 {
    var xx = 0.0;
    var zz = 0.0;
    var xz = 0.0;
    var len = 0.8;
    for (var i = 0; i < 6; i += 1) {
        let turn = f32(i) * 2.4 + 0.5;
        let d = vec2<f32>(cos(turn), sin(turn));
        let k = 6.2832 / len;
        let s = sin(k * dot(d, p) - sqrt(9.81 * k) * t * 0.6 + f32(i) * 1.7);
        xx += d.x * d.x * s;
        zz += d.y * d.y * s;
        xz += d.x * d.y * s;
        len *= 1.35;
    }
    let det = (1.0 - 0.6 * xx) * (1.0 - 0.6 * zz) - 0.36 * xz * xz;
    return 0.51 / (abs(det) + 0.12);
}

// Whether the sun's shadow map `c` was drawn at `uv`: its pass draws what the view can read of it, and the
// bent sun comes into the water outside the view.
fn drawn_at(uv: vec2<f32>, c: i32) -> bool {
    let part = scene.cascade_drawn[c];
    return all(uv > max(part.xy, vec2<f32>(0.01))) && all(uv < min(part.zw, vec2<f32>(0.99)));
}

// Whether the sun reaches the water's surface at `p`: 0 under a hull.
fn sun_over(p: vec3<f32>) -> f32 {
#ifdef SUN_SHADOWS
#ifndef SUN_SHADOW_PER_VERTEX
    let view_depth = dot(p - scene.camera_pos.xyz, scene.camera_forward.xyz);
    if (view_depth > scene.cascade_splits.w) {
        return 1.0;
    }
    for (var c = 0; c < 4; c += 1) {
        let h = scene.light_view_proj[c] * vec4<f32>(p, 1.0);
        let uv = vec2<f32>(h.x * 0.5 + 0.5, 0.5 - h.y * 0.5);
        if (drawn_at(uv, c) && h.z > 0.0 && h.z < 1.0) {
            return textureSampleCompareLevel(t_shadow, s_shadow, uv, c, h.z - 0.0005);
        }
    }
#endif
#endif
    return 1.0;
}

// How wide a texel of the sun's shadow map `c` is, in metres.
fn sun_texel(c: i32) -> f32 {
#ifdef SUN_SHADOWS
#ifndef SUN_SHADOW_PER_VERTEX
    let m = scene.light_view_proj[c];
    return 2.0 / (f32(textureDimensions(t_shadow).x) * length(vec3<f32>(m[0].x, m[1].x, m[2].x)));
#endif
#endif
    return 0.0;
}

// `sun_over`, for one of the points strewn `soft` metres about: in the coarsest map whose texels
// (`sun_texel`) are no wider than that. Strewn so, neighbouring pixels read a fine map all over, each
// from memory of its own: 4.5 ms of a 1920 × 1080 frame, where the coarse maps say the same in 1.
fn sun_over_soft(p: vec3<f32>, soft: f32, texels: vec4<f32>) -> f32 {
#ifdef SUN_SHADOWS
#ifndef SUN_SHADOW_PER_VERTEX
    let view_depth = dot(p - scene.camera_pos.xyz, scene.camera_forward.xyz);
    if (view_depth > scene.cascade_splits.w) {
        return 1.0;
    }
    for (var c = 3; c > 0; c -= 1) {
        if (texels[c] > soft) {
            continue;
        }
        let h = scene.light_view_proj[c] * vec4<f32>(p, 1.0);
        let uv = vec2<f32>(h.x * 0.5 + 0.5, 0.5 - h.y * 0.5);
        if (drawn_at(uv, c) && h.z > 0.0 && h.z < 1.0) {
            return textureSampleCompareLevel(t_shadow, s_shadow, uv, c, h.z - 0.0005);
        }
    }
#endif
#endif
    return sun_over(p);
}

// Where the frame stands behind `pixel`, by the depth it was captured with; w = 0 where only sky is.
fn behind_point(pixel: vec2<i32>) -> vec4<f32> {
    let dims = vec2<i32>(textureDimensions(t_behind_depth));
    let d = textureLoad(t_behind_depth, clamp(pixel, vec2<i32>(0), dims - 1), 0);
    if (d >= 1.0) {
        return vec4<f32>(0.0);
    }
    let uv = (vec2<f32>(pixel) + 0.5) / vec2<f32>(dims);
    let h = scene.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    return vec4<f32>(h.xyz / h.w, 1.0);
}

// The surface from below: what is over it, bent (Snell), as much as the angle lets through, and past
// the critical angle the water's own light come back off it. `up` is the surface's normal in the air.
fn surface_from_below(in: VertexOutput, up: vec3<f32>, view_dir: vec3<f32>, rough: f32, sun: vec3<f32>, L: vec3<f32>) -> vec3<f32> {
    let ray = -view_dir;
    let c_in = clamp(dot(ray, up), 0.02, 1.0);
    let s2 = 1.777 * (1.0 - c_in * c_in);
    var let_through = 0.0;
    var over = vec3<f32>(0.0);
    if (s2 < 1.0) {
        let c_out = sqrt(1.0 - s2);
        let rs = (1.333 * c_in - c_out) / (1.333 * c_in + c_out);
        let rp = (c_in - 1.333 * c_out) / (c_in + 1.333 * c_out);
        let_through = 1.0 - 0.5 * (rs * rs + rp * rp);
        var T = normalize(1.333 * ray + (c_out - 1.333 * c_in) * up);
        T.y = abs(T.y) + 0.01;
        T = normalize(T);
        over = sky(T, min(rough, 0.35));
#ifdef CLOUD_CUBES
        over = clouds_over(
            over, T, 0.0, t_clouds, s_behind, scene.cloud_moved, scene.cloud_state, scene.sky_zenith.a,
            vec2<f32>(scene.sky_horizon.w, scene.sky_ground.w),
        );
#else
        over += flat_lightning(T, scene.sky_horizon, scene.sky_ground.w);
#endif
        // The sun, broken up by the ripples.
        let near_sun = max(dot(T, L), 0.0);
        over += sun * (6.0 * pow(near_sun, 900.0) + 0.25 * pow(near_sun, 40.0));
        // What stands over the water — a hull, a mast, an island — as the frame has it, where the bent
        // line passes a dozen metres on.
        let at = project(scene.view_proj, scene.camera_pos.xyz, in.world_position + T * 12.0);
        if (at.w > 0.0) {
            let uv = vec2<f32>(at.x, -at.y) / at.w * 0.5 + 0.5;
            if (all(uv > vec2<f32>(0.0)) && all(uv < vec2<f32>(1.0))) {
                let pixel = vec2<i32>(uv * vec2<f32>(textureDimensions(t_behind_depth)));
                let there = behind_point(pixel);
                if (there.w > 0.0 && there.y > in.world_position.y - 0.3) {
                    over = textureLoad(t_behind, pixel, 0).rgb;
                }
            }
        }
    }
    // Looking back down off the surface: the deep, as it is lit there.
    let back = reflect(ray, -up);
    let deep = water_glow(back, in.sky_light) + water_sunglow(back) * water.open.x;
    var lit = mix(deep, over, let_through);
    // Foam from below lets less through, and is lit through.
    let white = wake_at(in.world_position.xz);
    if (white.y > 0.0) {
        let glow = water.shallow.rgb * in.sky_light * 1.5 + water.foam.rgb * (in.sky_light * 0.35 + sun * 0.1) * white.x;
        lit = mix(lit, glow, 0.75 * white.y);
    }
    return lit;
}

struct InsideOutput {
    @builtin(position) position: vec4<f32>,
    // The sea about the eye, as a plane: its height there, and its slope along x and z.
    @location(0) @interpolate(flat) surface: vec3<f32>,
    @location(1) @interpolate(flat) sky_light: vec3<f32>,
};

// The sea's height over the world point `p` (`Sea::height`): of the water that has swayed there.
fn sea_height(p: vec2<f32>, t: f32) -> f32 {
    var rest = p;
    for (var i = 0; i < 4; i += 1) {
        rest = p - sea_displacement(rest, t, 0.0).xz;
    }
    return water.shape.y + sea_displacement(rest, t, 0.0).y + ship_waves_at(rest, 0.0).x;
}

@vertex
fn vs_inside(@builtin(vertex_index) vi: u32) -> InsideOutput {
    var pos = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    var out: InsideOutput;
    out.position = vec4<f32>(pos[vi], 0.0, 1.0);
    let eye = scene.camera_pos.xz;
    let t = scene.cascade_params.z;
    let here = sea_height(eye, t);
    out.surface = vec3<f32>(
        here,
        (sea_height(eye + vec2<f32>(0.25, 0.0), t) - here) * 4.0,
        (sea_height(eye + vec2<f32>(0.0, 0.25), t) - here) * 4.0,
    );
    out.sky_light = sky_light();
    return out;
}

// The sun's shafts in the water, marched ahead of the pass that puts the water before the eye and at half
// its resolution each way: r = how much of the sun comes down to the line of sight, 1 about its mean in
// open water, g = how far the line went, by which `shafts_here` tells whose they are.
@group(1) @binding(9)
var t_shafts: texture_2d<f32>;

#ifdef INSIDE_BLENDS
// The air's light before the frame (`volumetric.wgsl`'s march: a = how far each texel's line went).
@group(1) @binding(10)
var t_air: texture_2d<f32>;

// The march's four texels round `uv` for a line `dist` long: `volumetric_apply.wgsl`, whose pass this is in the
// water's place.
fn air_here(uv: vec2<f32>, dist: f32) -> vec3<f32> {
    let low = vec2<i32>(textureDimensions(t_air));
    let p = uv * vec2<f32>(low) - 0.5;
    let base = vec2<i32>(floor(p));
    let f = p - floor(p);
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    for (var k = 0; k < 4; k += 1) {
        let corner = vec2<i32>(k & 1, k >> 1);
        let texel = textureLoad(t_air, clamp(base + corner, vec2<i32>(0), low - 1), 0);
        let bilinear = select(1.0 - f.x, f.x, corner.x == 1) * select(1.0 - f.y, f.y, corner.y == 1);
        let w = bilinear / (0.01 + abs(texel.a - dist) / max(dist, 0.1));
        sum += texel.rgb * w;
        weight += w;
    }
    return sum / max(weight, 1e-6);
}
#endif

// How far along a line `dist` long the shafts are marched: past it the water has taken them.
fn shaft_reach(dist: f32) -> f32 {
    return min(dist, 1.4 / water.extinction.g);
}

// The sun through the waves, and past what floats on them, at points along the line.
@fragment
fn fs_shafts(in: InsideOutput) -> @location(0) vec2<f32> {
    if (water.extinction.a * scene.sun_direction.w <= 0.0) {
        return vec2<f32>(water.open.x, 0.0);
    }
    let eye = scene.camera_pos.xyz;
    let t = scene.cascade_params.z;
    // The frame's pixel nearest this texel's middle.
    let dims = vec2<f32>(textureDimensions(t_behind_depth));
    let pixel = vec2<i32>(in.position.xy * 2.0);
    let uv = (vec2<f32>(pixel) + 0.5) / dims;
    let far = scene.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 1.0, 1.0);
    let ray = normalize(far.xyz / far.w - eye);
    let there = behind_point(pixel);
    var dist = 1.0e4;
    if (there.w > 0.0) {
        dist = distance(there.xyz, eye);
    }
    // In the open what is shaded still has the light of the water around it; under a roof, none.
    let open = water.open.x;
    let to_sun = sun_in_water();
    let reach = shaft_reach(dist);
    // Every four by four texels ask for 128 points between them, each texel for eight of its own, and
    // `fs_shafts_even` lays them together evenly: none of it is left to see. (Strewn by a noise it showed
    // as a weave in open water, which TAA did not take out; and 32 points were too few for the net's
    // bright threads, which stood in the shafts as ribbons.)
    let texel = vec2<u32>(in.position.xy) & vec2<u32>(3u);
    let order = (texel.x ^ texel.y) * 2u + texel.y;
    let own = f32((order & 3u) * 4u + ((((texel.x ^ texel.y) >> 1u) * 2u) + (texel.y >> 1u)));
    let texels = vec4<f32>(sun_texel(0), sun_texel(1), sun_texel(2), sun_texel(3));
    var sum = 0.0;
    var weights = 0.0;
    for (var i = 0; i < 8; i += 1) {
        let point = f32(i) * 16.0 + own;
        let s = reach * (point + 0.5) / 128.0;
        let p = eye + ray * s;
        let below = max(water.shape.y - p.y, 0.0);
        let entry = p + to_sun * (below / to_sun.y);
        let w = exp(-water.extinction.g * s);
        // What floats on the water shades it with a soft edge, softer the further down.
        let turn = 6.2832 * fract(point * 0.618034);
        // Under a roof what shades it is in the water with it, and the shadow is asked for where it stands.
        let soft = mix(0.25, 0.15 + 0.12 * below, open);
        let asked = mix(p, entry, open);
        let stray = vec2<f32>(cos(turn), sin(turn)) * soft * sqrt(fract((point + 0.5) * 0.754878));
        sum += w * mix(0.25 * open, 1.0, sun_over_soft(asked + vec3<f32>(stray.x, 0.0, stray.y), soft, texels)) * mix(1.0, light_net(entry.xz * 0.42, t * 0.6), 0.75);
        weights += w;
    }
    return vec2<f32>(sum / max(weights, 1.0e-4), dist);
}

// How much a texel of the shafts whose line is `dist` long counts for a line whose own reach is `here`: by
// how near the two are, so that the shafts marched past a wall do not lie on it. (Lengths past the reach
// are one: both lines were marched whole.)
fn shaft_likeness(dist: f32, here: f32) -> f32 {
    return 1.0 / (0.01 + abs(shaft_reach(dist) - here) / max(here, 0.1));
}

// The mean of the four by four texels round this one's far corner: one of each kind `fs_shafts` makes,
// wherever the sixteen begin.
@fragment
fn fs_shafts_even(in: InsideOutput) -> @location(0) vec2<f32> {
    let last = vec2<i32>(textureDimensions(t_shafts)) - 1;
    let pixel = vec2<i32>(in.position.xy);
    let dist = textureLoad(t_shafts, pixel, 0).g;
    let here = shaft_reach(dist);
    var sum = 0.0;
    var weight = 0.0;
    for (var y = -1; y < 3; y += 1) {
        for (var x = -1; x < 3; x += 1) {
            let texel = textureLoad(t_shafts, clamp(pixel + vec2<i32>(x, y), vec2<i32>(0), last), 0).rg;
            let w = shaft_likeness(texel.g, here);
            sum += texel.r * w;
            weight += w;
        }
    }
    return vec2<f32>(sum / weight, dist);
}

// The shafts before the frame's pixel at `at`, whose line is `dist` long: the four texels round it.
fn shafts_here(at: vec2<f32>, dist: f32) -> f32 {
    let last = vec2<i32>(textureDimensions(t_shafts)) - 1;
    // (Each stands for its far corner, half a texel on: `fs_shafts_even`.)
    let p = at * 0.5 - 1.0;
    let base = vec2<i32>(floor(p));
    let f = p - floor(p);
    let here = shaft_reach(dist);
    var sum = 0.0;
    var weight = 0.0;
    for (var k = 0; k < 4; k += 1) {
        let corner = vec2<i32>(k & 1, k >> 1);
        let texel = textureLoad(t_shafts, clamp(base + corner, vec2<i32>(0), last), 0).rg;
        let bilinear = select(1.0 - f.x, f.x, corner.x == 1) * select(1.0 - f.y, f.y, corner.y == 1);
        let w = bilinear * shaft_likeness(texel.g, here);
        sum += texel.r * w;
        weight += w;
    }
    return sum / max(weight, 1.0e-6);
}

// The water over the frame: what it adds, and how much of what stands behind it it lets through — blended
// by the target where the device can take both from one shader, or else laid over a copy of the frame. (A
// frame's copy is a millisecond's quarter at 1080p on a laptop's GPU, for a pixel read back in its own place.)
struct InsideColour {
#ifdef INSIDE_BLENDS
    @location(0) @blend_src(0) added: vec4<f32>,
    @location(0) @blend_src(1) kept: vec4<f32>,
#else
    @location(0) colour: vec4<f32>,
#endif
};

@fragment
fn fs_inside(in: InsideOutput) -> InsideColour {
    let pixel = vec2<i32>(in.position.xy);
    let dims = vec2<f32>(textureDimensions(t_behind_depth));
    let eye = scene.camera_pos.xyz;
    let t = scene.cascade_params.z;
    let uv = in.position.xy / dims;
    let far = scene.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 1.0, 1.0);
    let ray = normalize(far.xyz / far.w - eye);

    // Where this pixel's line starts, on the near plane: over the waves, it is not this pass's.
    let near = scene.cascade_params.x;
    let start = ray * (near / max(dot(ray, scene.camera_forward.xyz), 0.1));
    let under = in.surface.x + dot(in.surface.yz, start.xz) - (eye.y + start.y);
    let there = behind_point(pixel);
    // (as far as the march reports a line to the sky)
    var dist = 1.0e4;
#ifdef INSIDE_BLENDS
    if (there.w > 0.0) {
        dist = distance(there.xyz, eye);
    }
    let air = air_here(uv, dist);
    if (under <= 0.0) {
        return InsideColour(vec4<f32>(air, 1.0), vec4<f32>(1.0));
    }
#else
    if (under <= 0.0) {
        discard;
    }
#endif
    var kept = vec3<f32>(1.0);
    let to_sun = sun_in_water();
    let has_sun = scene.sun_direction.w;
    if (there.w > 0.0) {
        dist = distance(there.xyz, eye);
        // Of the light that fell on it, what the water over it had left; and the net the waves make of it
        // on what is turned up, softer the deeper it falls.
        let deep = max(water.shape.y - there.y, 0.0);
        if (deep > 0.25) {
            kept *= exp(-down_loss() * deep);
            let across = behind_point(pixel + vec2<i32>(1, 0));
            let down = behind_point(pixel + vec2<i32>(0, 1));
            var face = cross(across.xyz - there.xyz, down.xyz - there.xyz);
            face = face / max(length(face), 1.0e-9);
            face *= -sign(dot(face, ray));
            // (a pixel past the edge of what stands here gives no face)
            let same = step(distance(across.xyz, there.xyz) + distance(down.xyz, there.xyz), 0.08 * dist + 0.05);
            let turned = smoothstep(0.0, 0.7, dot(face, to_sun)) * same * across.w * down.w;
            if (turned > 0.0) {
                let entry = there.xyz + to_sun * (deep / to_sun.y);
                let sharp = clamp(deep * 0.7, 0.0, 1.0) * exp(-deep * 0.05) * exp(-dist * 0.03);
                let net = light_net(entry.xz, t) - 1.0;
                kept *= max(1.0 + water.inside.a * has_sun * turned * sharp * net * 0.9 * sun_over(mix(there.xyz + to_sun * 0.3, entry, water.open.x)), 0.15);
            }
        }
    }

    // The water between: what it takes, and its own light, of which the part from further down is less
    // (the integral of both along the line).
    let depth = max(under, 0.0);
    let loss = water.extinction.rgb;
    let rate = loss - down_loss() * ray.y;
    let at_eye = exp(-down_loss() * depth);
    let gathered = loss / rate * at_eye * (vec3<f32>(1.0) - exp(-rate * dist));
    // The sun's part in shafts (`fs_shafts`).
    // In the open what is shaded still has the light of the water around it; under a roof, none.
    let open = water.open.x;
    var shafts = open;
    let strength = water.extinction.a * has_sun;
    if (strength > 0.0) {
        let reach = shaft_reach(dist);
        // (Past what is marched, the shafts have run together.)
        let marched = (1.0 - exp(-loss.g * reach)) / max(1.0 - exp(-loss.g * dist), 1.0e-4);
        shafts = mix(open, shafts_here(in.position.xy, dist), clamp(marched, 0.0, 1.0) * strength);
    }
    kept *= exp(-loss * dist);
    let added = (water_glow(ray, in.sky_light) + water_sunglow(ray) * shafts) * gathered;
    // The waterline: the skin of water drawn up against the glass, a dark edge.
    let skin = clamp(under / (0.05 * near), 0.0, 1.0);
    let dark = mix(0.35, 1.0, skin);
    var out: InsideColour;
#ifdef INSIDE_BLENDS
    out.added = vec4<f32>((air * kept + added) * dark, 1.0);
    out.kept = vec4<f32>(kept * dark, 1.0);
#else
    out.colour = vec4<f32>((textureLoad(t_behind, pixel, 0).rgb * kept + added) * dark, 1.0);
#endif
    return out;
}
