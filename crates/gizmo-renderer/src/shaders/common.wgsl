#define_import_path gizmo::common

// Shared shader library, composed into other shaders by `load_shader_composed`
// (naga_oil `#import gizmo::common::{...}`). This is the SINGLE source of truth for the
// scene uniform layout and the core BRDF, replacing the hand-copied duplicates that used
// to live in 20+ shaders and silently drift apart. Only put things here that are pure
// (no reference to a module-scope binding like `scene`): structs, constants, and helper
// functions that take everything they need as parameters.

const PI: f32 = 3.1415926535;
const INV_PI: f32 = 0.31830988618; // 1 / PI — Lambert diffuse normalization

// One dynamic light. Encoding (matches gpu_types::LightData on the CPU):
//   position.xyz = world pos,        position.w = intensity
//   color.rgb    = colour,           color.a    = radius
//   direction.xyz= spot/dir axis,    direction.w= inner cutoff cos
//   params.x     = outer cutoff cos, params.y   = light type (0=point,1=spot,2=dir,3=rect)
//   (rect: direction = orientation quaternion, params.zw = half width, half height)
//   (spot: params.w = cookie layer + 1, 0 = no cookie)
//   params.z     = source radius (metres; 0 = a point — see compute_sphere_lighting)
//   params.w     = tube length along direction.xyz (point lights only; see compute_tube_lighting)
struct LightData {
    position:  vec4<f32>,
    color:     vec4<f32>,
    direction: vec4<f32>,
    params:    vec4<f32>,
};

// One layer of the local shadow array (`gizmo_renderer::local_shadows`, gpu_types::LocalShadowLayerRaw):
// the matrix it was drawn through, and params = (near, far, a texel's width per metre of depth,
// 1 / resolution).
struct LocalShadowLayer {
    view_proj: mat4x4<f32>,
    params:    vec4<f32>,
};

// `view_proj * world`, by way of `eye` (the camera): the matrix takes the world's origin to the camera,
// and a kilometre out the terms it cancels round to centimetres of depth, a different error at each
// vertex, through which a surface shows millimetres behind another. Taken from the eye, what differs
// between vertices is small numbers; the eye's own error is the same for them all. Every pass that
// draws or tests a scene's depth goes through here, so that they agree.
fn project(view_proj: mat4x4<f32>, eye: vec3<f32>, world: vec3<f32>) -> vec4<f32> {
    return view_proj * vec4<f32>(world - eye, 0.0) + view_proj * vec4<f32>(eye, 1.0);
}

// Global per-frame scene uniform. MUST stay byte-compatible with
// gpu_types::SceneUniforms on the CPU side.
struct SceneUniforms {
    view_proj:       mat4x4<f32>,
    camera_pos:      vec4<f32>,
    sun_direction:   vec4<f32>,   // xyz = sun dir, w = sun-present flag (1/0)
    sun_color:       vec4<f32>,   // rgb = colour, w = intensity
    lights:          array<LightData, 256>,
    light_view_proj: array<mat4x4<f32>, 4>,
    cascade_splits:  vec4<f32>,
    camera_forward:  vec4<f32>,
    cascade_params:  vec4<f32>,   // x=znear, y=1/shadowRes, z=time, w unused
    num_lights: u32,
    exposure: f32,
    // `WireframeConfig::color`, RGBA8; alpha 0 = none. Read by the WIREFRAME build of shader.wgsl.
    wireframe_color: u32,
    _pre_align_pad: u32,
    // The background: `Camera::clear_color`, or `frame_uniforms::DEFAULT_BACKGROUND`.
    clear_color: vec3<f32>,
    environment_blend_t: f32,
    environment_preset: u32,
    // Padding (`point_shadows_enabled` until 2026-11-11).
    // How many of the first `lights` a baked-lit surface takes direct light from (not `in_bake`).
    unbaked_lights: u32,
    // Named without a trailing digit: naga_oil reserves the `_<number>` suffix for naga's
    // WGSL writeback name-mangling and rejects composable-module identifiers that use it.
    // Only the byte layout must match gpu_types::SceneUniforms.environment_preset_2.
    environment_preset_b: u32,
    shading_mode: u32,
    // inverse(view_proj), computed once per frame on the CPU (gpu_types::SceneUniforms).
    // Fullscreen passes that unproject NDC→world read this instead of calling inverse_mat4
    // per fragment. Appended at the tail so all prior field offsets stay byte-compatible.
    inv_view_proj: mat4x4<f32>,
    // Clustered light culling (gizmo-renderer/src/clustered.rs). dims = (x, y, z, 0) tiles/slices;
    // depth = (z_scale, z_bias, 0, 0) for slice = floor(log(view_depth) * z_scale + z_bias).
    cluster_dims:  vec4<u32>,
    cluster_depth: vec4<f32>,
    // The frame's fog, a hand-set one or the preset's (`frame_uniforms::frame_fog`): rgb = colour,
    // a = density; shape = height falloff, base height, `FogMode` (0, 1, 2), a linear ramp's start.
    fog: vec4<f32>,
    fog_shape: vec4<f32>,
    // `ShadowSettings`: x = depth-bias multiplier, y = normal-offset multiplier.
    shadow_bias: vec4<f32>,
    // `Renderer::sky`: rgb = colour straight up / at the horizon / straight down; zenith.a =
    // intensity (< 0 = the preset's sky).
    sky_zenith: vec4<f32>,
    sky_horizon: vec4<f32>,
    sky_ground: vec4<f32>,
    // `Renderer::wetness`: x = level, y = puddles, z = 1 / puddle size (m); zeros = dry. Read through
    // `gizmo::surface::rain_on`.
    wetness: vec4<f32>,
    // The rain map (`gizmo_renderer::rain_map`): its matrix, and x = 1 while there is one, y = a texel's
    // width in its coordinates, z = the bias in its depth. Read through `rain_exposure`.
    rain_view_proj: mat4x4<f32>,
    rain_params: vec4<f32>,
    // The local lights' shadow layers, and each light slot's entry in them, four to a row:
    // `local_shadow_layer` reads an entry. See `gizmo_renderer::local_shadows`.
    local_shadow_layers: array<LocalShadowLayer, 32>,
    light_shadows: array<vec4<u32>, 64>,
    // `Renderer::set_wind`: xy = the wind's velocity along world X and Z (m/s), z = its gusts, w = the
    // seconds since the last frame. Zeros = still air. Read through `gizmo::surface::wind_sway`.
    wind: vec4<f32>,
    // The clouds in their cubes (`gizmo_renderer::clouds`), which `clouds_over` and `cloud_shadow` read.
    // `cloud_moved`: how far the eye has come over them since the cube shown was drawn (xy, metres), and
    // since the next one was (zw). `cloud_state`: xy = how far they have drifted, in tiles, z = how far
    // the next cube has taken over, w = 0: no cubes, and `scene_environment` works the clouds out flat;
    // else one more than the cube shown.
    cloud_moved: vec4<f32>,
    cloud_state: vec4<f32>,
    // `Sky::with_stars`, `Sky::with_moon`: x = the stars' brightness, y = one more than the moon's phase
    // (0 = no moon), z = its radius (radians), w = its brightness.
    night: vec4<f32>,
    // The part of each cascade's map its pass drew, as uv: xy = its first corner, zw = its last. For a lookup
    // of a place the view does not show (`sun_over` in `water.wgsl`); the others fall in it.
    cascade_drawn: array<vec4<f32>, 4>,
};

// Depth bias in METRES, for every shadow lookup that is a surface's: the cascades' and the local
// lights'. Calibrated to reproduce what the old NDC constants were worth at the depth range they were
// chosen under: 0.0004 NDC over a ~105 m cascade is 4.2 cm, and the 0.00004 floor is 4.2 mm.
const SHADOW_BIAS_METRES: f32 = 0.042;
const SHADOW_BIAS_METRES_MIN: f32 = 0.0042;

// Set on a light's `light_shadows` entry when its shadow is six layers, a cube around it
// (`local_shadows::LOCAL_SHADOW_CUBE`).
const LOCAL_SHADOW_CUBE: u32 = 0x80000000u;

// A light's `light_shadows` entry: its first layer + 1 in the low byte (0: it casts no map), the cube
// flag above, and between them its contact-shadow length in millimetres (`local_shadows::
// CONTACT_SHADOW_SHIFT`).
const LOCAL_SHADOW_FIRST_MASK: u32 = 0xFFu;

// How far toward its light a pixel looks for a contact shadow, metres; 0 for none.
fn light_contact_length(entry: u32) -> f32 {
    return f32((entry >> 8u) & 0xFFFFu) * 0.001;
}

// The local shadow layer a light's shadow is looked up in for a point `from_light` away from it, or
// -1 for a light that casts none. `entry` is the light's `light_shadows` slot. A cube's face is the
// axis `from_light` is longest along, numbered +X, −X, +Y, −Y, +Z, −Z as the CPU lays them out.
fn local_shadow_layer(entry: u32, from_light: vec3<f32>) -> i32 {
    if ((entry & LOCAL_SHADOW_FIRST_MASK) == 0u) {
        return -1;
    }
    let first = i32(entry & LOCAL_SHADOW_FIRST_MASK) - 1;
    if ((entry & LOCAL_SHADOW_CUBE) == 0u) {
        return first;
    }
    let a = abs(from_light);
    if (a.x >= a.y && a.x >= a.z) {
        return first + select(1, 0, from_light.x >= 0.0);
    }
    if (a.y >= a.z) {
        return first + select(3, 2, from_light.y >= 0.0);
    }
    return first + select(5, 4, from_light.z >= 0.0);
}

// The widest a local light's penumbra is drawn, each side, in its layer's texels: 5 cm at 1 m from a
// cube face, 50 cm at 10 m.
const MAX_PENUMBRA_TEXELS: f32 = 48.0;

// Two directions along the surface a shadow falls on, for `shadow_grade`: the pixel's own
// neighbours (`dx`, `dy`: the screen-space derivatives of its world position), which lie on its
// geometry — where they agree with its normal `n` to within 75°; at an edge, where a neighbour is
// another surface, the plane square to `n`. Not `n`'s plane always: a normal map tilts `n` off the
// geometry, and a filter that follows it climbs out of the surface — 13 105 pixels of a floor shadowed
// themselves under an 80 cm sphere with its normal map tilting it 0.9 rad.
//
// Two vectors rather than a `mat2x3`: the forward-only path (a browser's, a phone's) takes no matrix
// that is not square, after one crashed an Adreno 618's Vulkan compiler (`baked_lit.wgsl`, 2026-11-12;
// `no_web_shader_holds_a_matrix_that_is_not_square`), and this is what that path's sun shadow reads.
struct ReceiverAxes {
    u: vec3<f32>,
    v: vec3<f32>,
};

fn receiver_axes(dx: vec3<f32>, dy: vec3<f32>, n: vec3<f32>) -> ReceiverAxes {
    let g = cross(dx, dy);
    let len = length(g);
    if (len > 1e-12 && abs(dot(g / len, n)) > 0.26) {
        return ReceiverAxes(normalize(dx), normalize(dy));
    }
    let side = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.y) > 0.9);
    let t1 = normalize(cross(n, side));
    return ReceiverAxes(t1, cross(n, t1));
}

// How a surface's depth runs across a shadow map: d(ndc z)/d(uv) of its plane, from `a` and `b` —
// two points along it (`receiver_axes`, a step apart), projected into the map as (uv, ndc z) and taken
// from `here`, the point itself; zero where the plane is edge-on to the light (nothing of it is lit
// there). Not capped: across a plane the extrapolation is exact at any angle. A cap at 80° stood here,
// written in terms of the gradient itself so that it never capped anything; made to cap, it shadowed a
// flat floor wherever a light grazed it past 80° — 76 pixels under an 80 cm sphere 72° off the floor's
// normal.
//
// The caller projects the two points: this took the map's matrix and projected them itself until
// 2026-11-12, and an Adreno 618's Vulkan compiler dereferenced a null pointer building any pipeline in
// which the shadow lookup handed it the matrix it had been handed (found on a phone by taking the lookup
// apart a piece at a time; `no_web_shader_hands_on_a_matrix_parameter` holds every web shader to it).
fn shadow_grade(a: vec3<f32>, b: vec3<f32>) -> vec2<f32> {
    let det = a.x * b.y - a.y * b.x;
    if (abs(det) < 1e-14) {
        return vec2<f32>(0.0);
    }
    return vec2<f32>(a.z * b.y - b.z * a.y, b.z * a.x - a.z * b.x) / det;
}

// A clip-space point as a layer's (uv, ndc z).
fn layer_point(clip: vec4<f32>) -> vec3<f32> {
    let p = clip.xyz / clip.w;
    return vec3<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5, p.z);
}

// The radius of a light's source, metres — what softens its shadow (`local_shadow_visibility`): a
// point's or a spot's `source_radius`; for a tube, its thickness and half its length averaged (its
// penumbra is long along the tube and narrow across it, and one disc stands in for both); for a
// rectangle, the geometric mean of its half extents. 0 for a point source.
fn light_source_radius(light: LightData) -> f32 {
    let kind = u32(light.params.y);
    if (kind == 3u) {
        return sqrt(max(light.params.z * light.params.w, 0.0));
    }
    // A point light's params.w is its tube length; a spot's is its cookie.
    if (kind == 0u && light.params.w > 0.0) {
        return 0.5 * (light.params.z + 0.5 * light.params.w);
    }
    if (kind <= 1u) {
        return max(light.params.z, 0.0);
    }
    return 0.0;
}

// The forward-only path's local shadow (a browser's, a phone's; `LOCAL_SHADOW_TAP`): `local_shadow_visibility`'s
// lookup — pushed off the surface and biased alike — read with one tap, which the comparison sampler's
// linear filter makes a 2×2 one. `view_proj` and `params` are the layer's (`LocalShadowLayer`), `index` its
// layer in `t`. 1 outside the layer.
//
// The layer's matrix comes in as a parameter of its own and goes no further: an Adreno 618's compiler
// crashed on a matrix in a struct that is not square, and on a matrix parameter handed on to another
// function (`no_web_shader_hands_on_a_matrix_parameter`).
fn local_shadow_tap(
    t: texture_depth_2d_array,
    s: sampler_comparison,
    view_proj: mat4x4<f32>,
    params: vec4<f32>,
    index: i32,
    world_pos: vec3<f32>,
    n: vec3<f32>,
    to_light: vec3<f32>,
    bias: vec2<f32>,
) -> f32 {
    let near = params.x;
    let far = params.y;
    let depth = max((view_proj * vec4<f32>(world_pos, 1.0)).w, near);
    let clip = view_proj * vec4<f32>(world_pos + n * (depth * params.z * 2.0 * bias.y), 1.0);
    if (clip.w <= near) {
        return 1.0;
    }
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z > 1.0) {
        return 1.0;
    }
    let ndc_per_metre = near * far / max((far - near) * clip.w * clip.w, 1e-12);
    let slope = 1.0 - clamp(dot(n, normalize(to_light)), 0.0, 1.0);
    let reference = ndc.z - max(SHADOW_BIAS_METRES * slope, SHADOW_BIAS_METRES_MIN) * ndc_per_metre * bias.x;
    return textureSampleCompareLevel(t, s, uv, index, reference);
}

// How much of a local light reaches `world_pos` past its shadow: 1 lit, 0 shadowed, filtered between.
// `t`/`s` are the local shadow array and the comparison sampler, `layer` the layer `index` names, `n`
// the surface normal, `axes` two directions along its geometry (`receiver_axes`), `to_light` the
// vector from the surface to the light, `bias` = `scene.shadow_bias.xy` (the depth-bias and
// normal-offset multipliers) and `source_radius` the light's (`light_source_radius`).
//
// The same two biases the cascades take, in the same units: pushed off the surface by two texels'
// width at this distance, and compared past it by a slope-scaled depth bias in metres — turned into
// this layer's NDC at this depth, which is the step a perspective map needs and an orthographic one
// does not (a fixed NDC bias would grow with the square of the distance from the light).
//
// A point source's edge is filtered over 3×3 texels. A source with a size softens it as the sun's
// angular radius softens the sun's — percentage-closer soft shadows: the blockers between the surface
// and the light are found, and the edge is filtered as wide as the penumbra a disc of that radius
// throws past them, so a shadow is sharp where its caster touches and soft away from it.
fn local_shadow_visibility(
    t: texture_depth_2d_array,
    s: sampler_comparison,
    layer: LocalShadowLayer,
    index: i32,
    world_pos: vec3<f32>,
    n: vec3<f32>,
    axes: ReceiverAxes,
    to_light: vec3<f32>,
    bias: vec2<f32>,
    source_radius: f32,
) -> f32 {
    let near = layer.params.x;
    let far = layer.params.y;
    // Depth along the layer's axis is a perspective clip's w.
    let depth = max((layer.view_proj * vec4<f32>(world_pos, 1.0)).w, near);
    let offset = n * (depth * layer.params.z * 2.0 * bias.y);
    let clip = layer.view_proj * vec4<f32>(world_pos + offset, 1.0);
    if (clip.w <= near) {
        return 1.0;
    }
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z > 1.0) {
        return 1.0;
    }
    // d(ndc z)/d(depth) for a [0, 1] perspective: near·far / ((far − near)·depth²).
    let ndc_per_metre = near * far / max((far - near) * clip.w * clip.w, 1e-12);
    let slope = 1.0 - clamp(dot(n, normalize(to_light)), 0.0, 1.0);
    let reference = ndc.z - max(SHADOW_BIAS_METRES * slope, SHADOW_BIAS_METRES_MIN) * ndc_per_metre * bias.x;
    let texel = layer.params.w;
    if (source_radius <= 0.0) {
        var lit = 0.0;
        for (var x = -1; x <= 1; x++) {
            for (var y = -1; y <= 1; y++) {
                lit += textureSampleCompareLevel(t, s, uv + vec2<f32>(f32(x), f32(y)) * texel, index, reference);
            }
        }
        return lit / 9.0;
    }
    // The layer spans `span`·z metres at depth z (span = 2·tan of its half-angle), so `m` metres at
    // the receiver's depth are m / (span·z) of its uv.
    let span = layer.params.z / layer.params.w;
    let z_receiver = clip.w;
    // **The receiver's plane** (Isidoro's receiver-plane depth bias): a tap far from the centre is
    // compared against where the surface is there, not where it is here. Across a penumbra dozens
    // of texels wide, a floor at a slant from the light climbs further than any fixed bias, and the
    // filter shadowed the floor with the floor — everywhere past the angle where it outran the bias.
    // Two points a texel along the surface, projected, give how its depth runs across the layer.
    let grade_at = world_pos + offset;
    let grade_step = depth * layer.params.z;
    let grade_here = vec3<f32>(uv, ndc.z);
    let grade = shadow_grade(
        layer_point(layer.view_proj * vec4<f32>(grade_at + axes.u * grade_step, 1.0)) - grade_here,
        layer_point(layer.view_proj * vec4<f32>(grade_at + axes.v * grade_step, 1.0)) - grade_here,
    );
    // **Blockers**: where the disc's light to this point can be stopped — at a third of the way
    // from the light, the disc seen from here is twice its radius across — searched on a 5×5 grid,
    // as far out as the widest penumbra the filter below draws: a point at a penumbra's outer edge
    // finds its blockers that far away, and a narrower search left it lit.
    let search = clamp(2.0 * source_radius / (span * z_receiver), 1.5 * texel, MAX_PENUMBRA_TEXELS * texel);
    let size = vec2<f32>(textureDimensions(t));
    var blockers = 0.0;
    var blocker_ndc = 0.0;
    for (var x = -2; x <= 2; x++) {
        for (var y = -2; y <= 2; y++) {
            let step = vec2<f32>(f32(x), f32(y)) * (search * 0.5);
            let p = clamp(uv + step, vec2<f32>(0.0), vec2<f32>(1.0));
            let stored = textureLoad(t, vec2<i32>(min(p * size, size - 1.0)), index, 0);
            if (stored < reference + dot(grade, step)) {
                blockers += 1.0;
                blocker_ndc += stored;
            }
        }
    }
    if (blockers < 0.5) {
        return 1.0;
    }
    // Their mean depth, linear: a [0, 1] perspective's NDC is near·far / (far − ndc·(far − near)).
    let z_blocker = near * far / max(far - (blocker_ndc / blockers) * (far - near), 1e-6);
    // **The penumbra** a disc of `source_radius` throws past them, each side: R·(z_r − z_b)/z_b.
    let radius = clamp(
        source_radius * max(z_receiver - z_blocker, 0.0) / (max(z_blocker, near) * span * z_receiver),
        texel,
        MAX_PENUMBRA_TEXELS * texel,
    );
    // Twenty-five taps that far apart would band, so the grid turns by a per-texel angle — banding
    // becomes fine noise, which TAA averages away, as in the sun's filter.
    let angle = fract(sin(dot(floor(uv / texel), vec2<f32>(12.9898, 78.233))) * 43758.5453) * 6.2831853;
    let turn = mat2x2<f32>(cos(angle), sin(angle), -sin(angle), cos(angle));
    var lit = 0.0;
    for (var x = -2; x <= 2; x++) {
        for (var y = -2; y <= 2; y++) {
            let offset_uv = turn * (vec2<f32>(f32(x), f32(y)) * (radius * 0.5));
            lit += textureSampleCompareLevel(t, s, uv + offset_uv, index, reference + dot(grade, offset_uv));
        }
    }
    return lit / 25.0;
}

// How much of a local light reaches a point in the air past its shadow — the volumetric march's
// lookup, which `local_shadow_visibility` is not: the air has no normal to push it along and no
// plane to compare a filter against. One bilinear comparison (the march's jitter and TAA smooth
// what is left), compared past the stored depth by `bias_metres` turned into this layer's NDC at
// this depth, as the surface lookup turns its own: a march step that lands on a surface must not
// shadow that surface's own air.
fn local_shadow_in_air(
    t: texture_depth_2d_array,
    s: sampler_comparison,
    layer: LocalShadowLayer,
    index: i32,
    point: vec3<f32>,
    bias_metres: f32,
) -> f32 {
    let near = layer.params.x;
    let far = layer.params.y;
    let clip = layer.view_proj * vec4<f32>(point, 1.0);
    if (clip.w <= near) {
        return 1.0;
    }
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z > 1.0) {
        return 1.0;
    }
    let ndc_per_metre = near * far / max((far - near) * clip.w * clip.w, 1e-12);
    return textureSampleCompareLevel(t, s, uv, index, ndc.z - bias_metres * ndc_per_metre);
}

// How much of a baked-lit surface's light the sun is taken to be responsible for: the share its
// shadow darkens. The rest is the sky and the bounce, already in the baked light. One copy, read by
// `baked_lit.wgsl` (the forward path) and `deferred_lighting.wgsl` (the deferred one's `BAKED_SURFACE`
// pixels), so the two draw the same surface the same.
const BAKED_SUN_SHARE: f32 = 0.45;

// RT2's `.w` for a baked-lit surface in the G-buffer (`gbuffer.wgsl`'s `fs_baked`): written (≥ 0.5),
// and above anything a lit surface packs there (`0.5 + 0.49·anisotropy + floor(100·subsurface)`, at
// most 100.99), so every reader of RT2 can tell it apart — the lighting pass finishes it as baked-lit
// does, SSAO and SSGI leave it alone (its baked light has its occlusion and its bounce in it). Read
// as "above 150".
const BAKED_SURFACE: f32 = 200.5;

// Whether RT2's `.w` says a baked-lit surface (`BAKED_SURFACE`).
fn is_baked_surface(position_w: f32) -> bool {
    return abs(position_w) > 150.0;
}

// **RT2's `.w` is negative where the fog of war leaves the surface alone** (`MeshRenderer::fog_of_war`
// false, `fog_exempt`): the sign is the one bit of it nothing else used. Every reader of what `.w` packs
// — written or not, baked-lit, subsurface and anisotropy — reads its magnitude; the lighting pass reads
// the sign, and hands it on as the HDR target's alpha (`fog_weight`).
fn fog_exempt(texture: vec4<f32>) -> bool {
    // `InstanceRaw::texture.w`'s flags: 1 cut, 2 exempt from the fog of war (`INSTANCE_FOG_EXEMPT`).
    return (u32(texture.w) & 2u) != 0u;
}

// Mirror of `csm::SHADOW_FADE_FRACTION` / `csm::shadow_distance_fade`. Past the last cascade there is
// no shadow data, so the term snaps to "fully lit"; without a fade that snap is a hard line across
// the world at `cascade_splits.w`. See csm.rs for the reasoning and the cost of the alternative;
// `shader_shadow_fade_matches_the_rust_mirror` pins the constant. One copy, here: the deferred and
// baked-lit shaders each had their own, and the forward one none — its shadows ended in that line.
const SHADOW_FADE_FRACTION: f32 = 0.15;

fn shadow_distance_fade(view_depth: f32, shadow_far: f32) -> f32 {
    let far = max(shadow_far, 1e-4);
    let band = max(far * SHADOW_FADE_FRACTION, 1e-4);
    return 1.0 - smoothstep(far - band, far, view_depth);
}

// The widest the sun's penumbra is drawn, each side, in its cascade's texels — 28 cm in the nearest
// cascade at the default 100 m of shadow distance, 3.8 m in the last.
const MAX_SUN_PENUMBRA_TEXELS: f32 = 64.0;

// The forward-only path's sun shadow (a browser's, a phone's; `SUN_SHADOW_PER_VERTEX`): one cascade over
// the whole shadow distance (`csm::CASCADES_DRAWN`), read at a coordinate worked out per vertex, one tap.
// On an Adreno 618 the desktop's lookup — a cascade chosen per pixel out of four, filtered 3×3 — took a
// game from 105 fps to 39 (2026-11-12).
//
// Where `world_pos` falls in the cascade `light_vp`: (uv, depth, depth per metre). Orthographic, so it
// interpolates across a triangle exactly.
fn sun_shadow_coord(light_vp: mat4x4<f32>, world_pos: vec3<f32>) -> vec4<f32> {
    let sz = length(vec3<f32>(light_vp[0][2], light_vp[1][2], light_vp[2][2]));
    return vec4<f32>(layer_point(light_vp * vec4<f32>(world_pos, 1.0)), sz);
}

// How far, in the cascade's (uv, depth), a point moves pushed off its surface along `n` by `normal_offset`
// × 2 of the cascade's texels — added to `sun_shadow_coord` per vertex, and taken off twice per fragment
// where the back of a double-sided surface is seen, which is pushed the other way.
fn sun_shadow_lean(light_vp: mat4x4<f32>, texel: f32, normal_offset: f32, n: vec3<f32>) -> vec3<f32> {
    let sx = length(vec3<f32>(light_vp[0][0], light_vp[1][0], light_vp[2][0]));
    let world_texel = 2.0 * texel / max(sx, 1e-6);
    let push = (light_vp * vec4<f32>(n * (world_texel * 2.0 * normal_offset), 0.0)).xyz;
    return vec3<f32>(push.x * 0.5, -push.y * 0.5, push.z);
}

// How much sun reaches a point at `coord` (`sun_shadow_coord`) in layer 0 of `t`: one tap, which the
// comparison sampler's linear filter makes a 2×2 one, against the depth less the slope-scaled bias the
// desktop's lookup takes. 1 outside the cascade.
fn sun_shadow_tap(t: texture_depth_2d_array, s: sampler_comparison, coord: vec4<f32>, n: vec3<f32>, to_sun: vec3<f32>, bias: f32) -> f32 {
    if (coord.x < 0.0 || coord.x > 1.0 || coord.y < 0.0 || coord.y > 1.0 || coord.z > 1.0) {
        return 1.0;
    }
    let slope = 1.0 - clamp(dot(n, to_sun), 0.0, 1.0);
    let reference = coord.z - max(SHADOW_BIAS_METRES * slope, SHADOW_BIAS_METRES_MIN) * coord.w * bias;
    return textureSampleCompareLevel(t, s, coord.xy, 0, reference);
}

// How much of the sun reaches `world_pos` past cascade `cascade` (its matrix `light_vp`, its texel
// `texel` of uv): 1 lit, 0 shadowed, filtered between. `n` is the surface normal, `axes` two
// directions along its geometry (`receiver_axes`), `to_sun` the unit vector toward the sun, `bias` =
// `scene.shadow_bias.xy` and `tan_sun` the tangent of the sun's angular radius
// (`DirectionalLight::angular_radius`; `scene.camera_forward.w`).
//
// One lookup for every lit path. The forward shader filtered 3×3 whatever the sun's size, so glass,
// the editor viewport and every transparent surface took a sharp shadow where the G-buffer took a soft
// one, and it ignored `ShadowSettings::normal_offset`.
//
// The biases are the local lights' in an orthographic frame: two cascade texels along the normal, and
// a slope-scaled depth bias in metres through the cascade's NDC-z per metre (row 2 of its matrix). A
// sun with no size is filtered over 3×3 texels. One with a size softens as a disc of that angular
// radius does — percentage-closer soft shadows: the blockers up the light's way are found and the
// edge is filtered as wide as the penumbra they throw, `d·tan θ` each side, d the gap between them
// and the surface, each tap against the receiver's own plane.
fn sun_shadow_visibility(
    t: texture_depth_2d_array,
    s: sampler_comparison,
    light_vp: mat4x4<f32>,
    cascade: i32,
    texel: f32,
    world_pos: vec3<f32>,
    n: vec3<f32>,
    axes: ReceiverAxes,
    to_sun: vec3<f32>,
    bias: vec2<f32>,
    tan_sun: f32,
) -> f32 {
    // Row 0 of the cascade's linear part is NDC-x per metre, row 2 NDC-z per metre: the cascade is an
    // orthographic projection of a rotated view, so these are row lengths, not single entries.
    let sx = length(vec3<f32>(light_vp[0][0], light_vp[1][0], light_vp[2][0]));
    let sz = length(vec3<f32>(light_vp[0][2], light_vp[1][2], light_vp[2][2]));
    let world_texel = 2.0 * texel / max(sx, 1e-6);
    let at = world_pos + n * (world_texel * 2.0 * bias.y);
    let here = layer_point(light_vp * vec4<f32>(at, 1.0));
    let uv = here.xy;
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || here.z > 1.0) {
        return 1.0;
    }
    let slope = 1.0 - clamp(dot(n, to_sun), 0.0, 1.0);
    let reference = here.z - max(SHADOW_BIAS_METRES * slope, SHADOW_BIAS_METRES_MIN) * sz * bias.x;
    if (tan_sun <= 0.0) {
        var lit = 0.0;
        for (var x = -1; x <= 1; x++) {
            for (var y = -1; y <= 1; y++) {
                lit += textureSampleCompareLevel(t, s, uv + vec2<f32>(f32(x), f32(y)) * texel, cascade, reference);
            }
        }
        return lit / 9.0;
    }
    let uv_per_metre = sx * 0.5;
    let metres_per_ndc = 1.0 / max(sz, 1e-8);
    let grade = shadow_grade(
        layer_point(light_vp * vec4<f32>(at + axes.u * world_texel, 1.0)) - here,
        layer_point(light_vp * vec4<f32>(at + axes.v * world_texel, 1.0)) - here,
    );
    // **Blockers**: anywhere up the light's way, to the cascade's near plane — the reach its casters
    // are fitted to, `here.z` of NDC away — so the sun seen from here is that far × tan θ wide each
    // side, as far as the widest penumbra drawn.
    let search = clamp(here.z * metres_per_ndc * tan_sun * uv_per_metre, 1.5 * texel, MAX_SUN_PENUMBRA_TEXELS * texel);
    let size = vec2<f32>(textureDimensions(t));
    var blockers = 0.0;
    var blocker_ndc = 0.0;
    for (var x = -2; x <= 2; x++) {
        for (var y = -2; y <= 2; y++) {
            let step = vec2<f32>(f32(x), f32(y)) * (search * 0.5);
            let p = clamp(uv + step, vec2<f32>(0.0), vec2<f32>(1.0));
            let stored = textureLoad(t, vec2<i32>(min(p * size, size - 1.0)), cascade, 0);
            if (stored < reference + dot(grade, step)) {
                blockers += 1.0;
                blocker_ndc += stored;
            }
        }
    }
    if (blockers < 0.5) {
        return 1.0;
    }
    // **The penumbra** the sun's disc throws past them, each side: the gap (metres — the cascade's
    // depth is linear) times tan θ.
    let gap = max(here.z - blocker_ndc / blockers, 0.0) * metres_per_ndc;
    let radius = clamp(gap * tan_sun * uv_per_metre, texel, MAX_SUN_PENUMBRA_TEXELS * texel);
    // Twenty-five taps that far apart would band, so the grid turns by a per-texel angle — banding
    // becomes fine noise, which TAA averages away.
    let angle = fract(sin(dot(floor(uv / texel), vec2<f32>(12.9898, 78.233))) * 43758.5453) * 6.2831853;
    let turn = mat2x2<f32>(cos(angle), sin(angle), -sin(angle), cos(angle));
    var lit = 0.0;
    for (var x = -2; x <= 2; x++) {
        for (var y = -2; y <= 2; y++) {
            let offset_uv = turn * (vec2<f32>(f32(x), f32(y)) * (radius * 0.5));
            lit += textureSampleCompareLevel(t, s, uv + offset_uv, cascade, reference + dot(grade, offset_uv));
        }
    }
    return lit / 25.0;
}

// The relative air mass toward `cos_zenith` (Kasten and Young, 1989): 1 straight up, about 38 at the
// horizon — how much more air a ray crosses the lower it runs.
fn air_mass(cos_zenith: f32) -> f32 {
    let c = clamp(cos_zenith, 0.0, 1.0);
    let degrees = acos(c) * 57.29578;
    return 1.0 / (c + 0.50572 * pow(96.07995 - degrees, -1.6364));
}

// A noise for the clouds: value noise, 0 … 1, and five octaves of it.
// A lattice point's value, 0 … 1: `p` is whole numbers.
fn cloud_hash(p: vec2<f32>) -> f32 {
    // On whole numbers, as whole numbers. It was `fract(sin…)`'s cousin on floats — `fract(p · 0.1031)`
    // and two more products — and a lattice point is asked for by the four cells round it, each
    // with its own expression (`i`, `i + (1, 0)`, …): a compiler free to reorder each its own way
    // gave one point two values, and the hash turns a last bit's difference into any difference.
    // The cells round such a point did not meet: a sharp-edged square of cloud, or of foam, standing
    // in a soft field (seen in Karayel's sky, 2026-12-25, on an NVIDIA driver; the same arithmetic
    // on a CPU has no such point). Integer arithmetic has one answer.
    let cell = vec2<u32>(vec2<i32>(p));
    var h = cell.x * 0x9E3779B1u + cell.y * 0x85EBCA77u;
    h = (h ^ (h >> 15u)) * 0x2C1B3C6Du;
    h = h ^ (h >> 13u);
    return f32(h >> 8u) * (1.0 / 16777216.0);
}

fn cloud_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(cloud_hash(i), cloud_hash(i + vec2<f32>(1.0, 0.0)), u.x),
        mix(cloud_hash(i + vec2<f32>(0.0, 1.0)), cloud_hash(i + vec2<f32>(1.0, 1.0)), u.x),
        u.y,
    );
}

// `octaves` of it, each half the last and turned a little, so that the lattice shows in none.
fn cloud_field(p: vec2<f32>, octaves: i32) -> f32 {
    var sum = 0.0;
    var weight = 0.5;
    var total = 0.0;
    var q = p;
    for (var i = 0; i < octaves; i += 1) {
        sum += weight * cloud_noise(q);
        total += weight;
        q = vec2<f32>(q.x * 1.6 - q.y * 1.2, q.x * 1.2 + q.y * 1.6) + 17.3;
        weight *= 0.5;
    }
    return sum / total;
}

// How much cloud lies along `d` (up-facing, unit): a layer of broken cloud overhead, drawn toward the
// horizon as a layer over a round world is — crowded there, never stretched to a point. `cover` is the
// share of the sky it fills, `drift` how far it has moved along `heading`, in the layer's own measure.
// `fine`: with the wisps at its edges, for the cloud that is looked at; without, the body alone, for
// the cloud that only stands in the sun's way.
fn cloud_density(d: vec3<f32>, cover: f32, heading: f32, drift: f32, fine: bool) -> f32 {
    let over = d.xz / (d.y + 0.16);
    let moved = vec2<f32>(cos(heading), sin(heading)) * drift;
    let open_sky = 1.0 - cover;
    if (!fine) {
        return smoothstep(open_sky * 0.62 + 0.12, open_sky * 0.62 + 0.46, cloud_field(over * 1.15 - moved + 3.7, 2));
    }
    let field = cloud_field(over * 1.15 - moved + 3.7, 4);
    // Wisps at the edges: a finer field eats into the body.
    let wisps = cloud_noise(over * 9.0 - moved * 2.3 + 41.0);
    return smoothstep(open_sky * 0.62 + 0.12, open_sky * 0.62 + 0.46, field - 0.09 * wisps);
}

// `Sky::with_clouds` over the atmosphere's `sky` along `d` (`y` up): `packed` is the cover in its
// fraction and the heading the clouds drift on in its whole part (256ths of a turn), `drift` how far
// they have gone. Lit by the sun as it reaches them — reddened, low — brightest where they are thin
// toward it (the silver lining), darker where the cloud toward the sun is thick and underneath where
// they are thick; by the sky from above; and lost into the haze toward the horizon.
fn clouded_sky(
    sky: vec3<f32>, d: vec3<f32>, roughness: f32, packed: f32, drift: f32, to_sun: vec3<f32>,
    sunlight: vec3<f32>, skylight: vec3<f32>,
) -> vec3<f32> {
    let cover = fract(packed);
    if (cover <= 0.0 || d.y <= 0.0) {
        return sky;
    }
    // (`drift` under 0: they are in the cube of clouds, and `clouds_over` lays them on.)
    if (drift < 0.0 && roughness <= 0.6) {
        return sky;
    }
    let heading = floor(packed) * 0.024543693;
    // A surface that sees the sky through a wide cone sees the clouds as their share of it.
    if (roughness > 0.6) {
        let grey = sunlight * 0.55 + skylight * 0.9;
        return mix(sky, grey, cover * 0.55 * smoothstep(0.0, 0.2, d.y));
    }
    let thick = cloud_density(d, cover, heading, drift, true);
    if (thick <= 0.0) {
        return sky;
    }
    // The cloud between here and the sun: the same field a step toward it.
    let toward = normalize(vec3<f32>(to_sun.x, max(to_sun.y, 0.05), to_sun.z));
    let shaded = cloud_density(normalize(d + toward * 0.12), cover, heading, drift, false);
    let lit = exp(-2.4 * shaded) * (1.0 - 0.45 * thick);
    let mu = max(dot(d, to_sun), 0.0);
    let lining = pow(mu, 12.0) * 3.5 * (1.0 - thick * 0.8);
    let colour = sunlight * (0.25 + 1.5 * lit + lining) + skylight * (0.55 + 0.6 * (1.0 - thick));
    // Into the haze toward the horizon, where a cloud is seen through all the air there is.
    let near = smoothstep(0.0, 0.22, d.y);
    return mix(sky, mix(sky, colour, 0.35 + 0.65 * near), thick * smoothstep(0.0, 0.07, d.y));
}

// The clouds of the cube (`gizmo_renderer::clouds`): the height their bases lie at, and the size of the
// tile they repeat over, metres.
const CLOUD_BASE: f32 = 1300.0;
const CLOUD_TILE: f32 = 24000.0;

struct CloudLight {
    sun: vec3<f32>,
    sky: vec3<f32>,
};

// What an atmosphere's clouds are lit by: the sun as the air has left it, and the dome round them. As
// `atmosphere_sky` has both.
fn cloud_light(haze: f32, tint: vec3<f32>, sun: vec4<f32>) -> CloudLight {
    let up = max(normalize(-sun.xyz + vec3<f32>(0.0, 1.0e-5, 0.0)).y, 0.0);
    let beta_r = vec3<f32>(5.8e-6, 13.5e-6, 33.1e-6);
    let beta_m = vec3<f32>(2.0e-6) * max(haze - 1.0, 0.0);
    let mass = air_mass(up);
    let dusk = smoothstep(-0.12, 0.02, normalize(-sun.xyz + vec3<f32>(0.0, 1.0e-5, 0.0)).y) * sun.w;
    let sunlight = exp(-(beta_r * 8400.0 + beta_m * 1250.0) * mass - vec3<f32>(0.012, 0.052, 0.006) * mass) * dusk;
    let gathered = vec3<f32>(1.0) - exp(-(beta_r * 8400.0 + beta_m * 1250.0) * 2.0);
    let fill = (beta_r / (beta_r + beta_m)) * 0.035 * gathered * (0.35 + 0.65 * up) * dusk;
    var light: CloudLight;
    light.sun = sunlight * tint;
    light.sky = (fill * 9.0 + sunlight * 0.045 + vec3<f32>(0.0012, 0.0016, 0.0030)) * 2.4 * tint;
    return light;
}

// Lightning's colour, and how much of a stroke low in the sky toward `heading` (radians) the clouds along
// `dir` show: most about it, and a little everywhere.
const LIGHTNING: vec3<f32> = vec3<f32>(0.62, 0.74, 1.0);

fn lightning_spread(dir: vec3<f32>, heading: f32) -> f32 {
    let stroke = normalize(vec3<f32>(cos(heading), 0.22, sin(heading)));
    let near = max(dot(dir, stroke), 0.0);
    return 0.08 + 0.3 * pow(near, 6.0) + 0.9 * pow(near, 40.0);
}

// What lightning (`Clouds::flashing`) adds along `dir` to the flat clouds of `clouded_sky`, which have no
// cube: their thickness lit from inside. `horizon` is the scene's `sky_horizon`, the stroke's heading in its
// `w`, and `strength` its `sky_ground.w`. Worked out only while a stroke lasts.
fn flat_lightning(dir: vec3<f32>, horizon: vec4<f32>, strength: f32) -> vec3<f32> {
    let cover = fract(horizon.g);
    if (strength <= 0.0 || horizon.r >= 0.0 || horizon.b < 0.0 || cover <= 0.0 || dir.y <= 0.0) {
        return vec3<f32>(0.0);
    }
    let thick = cloud_density(dir, cover, floor(horizon.g) * 0.024543693, horizon.b, true);
    let lit = thick * (0.1 + 0.18 * thick) * smoothstep(0.0, 0.07, dir.y);
    return LIGHTNING * (strength * lightning_spread(dir, horizon.w) * lit);
}

// The height a cloud is taken to be at when the eye has moved under it, metres.
const CLOUD_MIDDLE: f32 = 1800.0;

// `sky` along `dir` with the cubes' clouds over it, as a surface `roughness` rough sees them. Past the
// roughness where a surface sees too much sky at once to tell a cloud, `scene_environment` has their
// share of it already. `moved` and `state` are the scene's `cloud_moved` and `cloud_state`; `flash` is
// lightning in them (`Clouds::flashing`): toward where, and how bright.
fn clouds_over(
    sky: vec3<f32>, dir: vec3<f32>, roughness: f32, clouds: texture_cube_array<f32>, s: sampler, moved: vec4<f32>,
    state: vec4<f32>, intensity: f32, flash: vec2<f32>,
) -> vec3<f32> {
    if (state.w == 0.0 || roughness > 0.6 || dir.y <= 0.0) {
        return sky;
    }
    // Where the eye was when each cube was drawn, what is seen along `dir` now stood a little aside.
    let shown = i32(state.w) - 1;
    let lean = dir.y / CLOUD_MIDDLE;
    var cloud = textureSampleLevel(clouds, s, dir + vec3<f32>(moved.x, 0.0, moved.y) * lean, shown, 0.0);
    if (state.z > 0.0) {
        let next = textureSampleLevel(clouds, s, dir + vec3<f32>(moved.z, 0.0, moved.w) * lean, 1 - shown, 0.0);
        cloud = mix(cloud, next, state.z);
    }
    var lit = cloud.rgb * intensity;
    if (flash.y > 0.0) {
        // From inside: brightest about the stroke, low in the sky, and over all of it a little. The
        // cloud's own light and shade tell its heaps apart by it too.
        lit += LIGHTNING * (flash.y * lightning_spread(dir, flash.x) * (0.25 * cloud.a + 1.5 * dot(cloud.rgb, vec3<f32>(0.33))));
    }
    return sky * (1.0 - cloud.a) + lit;
}

// How much of the sun the clouds let through to `p`: 1 where none is in its way.
fn cloud_shadow(
    p: vec3<f32>, to_sun: vec3<f32>, clouds: texture_cube_array<f32>, s: sampler, state: vec4<f32>,
) -> f32 {
    if (state.w == 0.0) {
        return 1.0;
    }
    let rise = max(CLOUD_BASE - p.y, 0.0);
    let q = fract((p.xz + to_sun.xz * (rise / max(to_sun.y, 0.05))) / CLOUD_TILE - state.xy);
    let inset = 1.0 - 2.0 / f32(textureDimensions(clouds).x);
    let at = (q * 2.0 - 1.0) * inset;
    return textureSampleLevel(clouds, s, vec3<f32>(at.x, -1.0, at.y), i32(state.w) - 1, 0.0).r;
}

// `Sky::atmosphere` along `dir`: sunlight scattered once by air (Rayleigh) and by haze (Mie) on its
// way to the eye, after Preetham, Shirley and Smits (1999). `haze` is the turbidity, `tint` multiplies
// the result, `ground` is what lies under the horizon, `sun` the frame's `sun_direction` (the way the
// sun shines; `w` whether there is one). `roughness` widens the cone a surface sees it through: the
// haze's glow round the sun spreads and the dome evens out. Pure.
//
// In the scene's light units, the range the presets' skies run in: a fraction of one overhead, about
// one at a day's horizon, several times that in the glow beside a low sun.
fn atmosphere_sky(
    dir: vec3<f32>, roughness: f32, haze: f32, tint: vec3<f32>, ground: vec3<f32>, sun: vec4<f32>, clouds: vec2<f32>,
) -> vec3<f32> {
    let up = vec3<f32>(0.0, 1.0, 0.0);
    let to_sun = normalize(-sun.xyz + vec3<f32>(0.0, 1.0e-5, 0.0));
    let r = clamp(roughness, 0.0, 1.0);
    // A rough surface sees a wide cone: lean the direction toward the zenith and the horizon's band
    // into the dome's average.
    let d = normalize(mix(dir, vec3<f32>(dir.x, abs(dir.y) * 0.5 + 0.5, dir.z), r * 0.75));
    let y = d.y;

    // Scattering per metre at sea level, by channel (680, 550, 440 nm): air, and haze by turbidity.
    let beta_r = vec3<f32>(5.8e-6, 13.5e-6, 33.1e-6);
    let beta_m = vec3<f32>(2.0e-6, 2.0e-6, 2.0e-6) * max(haze - 1.0, 0.0);
    // Path lengths: the scale heights of air (8.4 km) and haze (1.25 km) times the air mass.
    let view_mass = air_mass(max(y, 0.0));
    let sun_mass = air_mass(max(to_sun.y, 0.0));
    let tau_view = beta_r * 8400.0 * view_mass + beta_m * 1250.0 * view_mass;
    let tau_sun = beta_r * 8400.0 * sun_mass + beta_m * 1250.0 * sun_mass;
    // Sunlight where it enters the view ray, reddened by the air it has crossed; nothing after the
    // sun is well under the horizon.
    let dusk = smoothstep(-0.12, 0.02, to_sun.y) * sun.w;
    // Ozone takes the yellow-green out of a long path (the Chappuis band): what keeps a low sun's
    // light from going olive and turns the twilight zenith blue.
    let ozone = vec3<f32>(0.012, 0.052, 0.006) * sun_mass;
    let sunlight = exp(-tau_sun - ozone) * dusk;

    let mu = dot(d, to_sun);
    let phase_r = 0.0596831 * (1.0 + mu * mu);
    // Henyey–Greenstein, forward-peaked; a rough surface sees the peak spread.
    let g = 0.85 * (1.0 - 0.7 * r);
    let phase_m = 0.0795775 * (1.0 - g * g) / pow(1.0 + g * g - 2.0 * g * mu, 1.5);
    let scattered = (beta_r * phase_r + beta_m * phase_m * 0.35) / (beta_r + beta_m);
    // What the view ray gathers: all of it once the air along it is thick.
    let gathered = vec3<f32>(1.0) - exp(-tau_view);
    // Light scattered more than once fills in away from the sun: a share of the gathered light with
    // no direction to it, bluer.
    let fill = (beta_r / (beta_r + beta_m)) * 0.035 * gathered * (0.35 + 0.65 * max(to_sun.y, 0.0)) * dusk;
    // (What is scattered far down a long ray is itself dimmed on its way here: the horizon keeps its
    // colour and does not go to white.)
    var sky = (sunlight * scattered * gathered * exp(-tau_view * 0.10) * 16.0 + fill * 9.0);
    // The night's own light, so a moonless dome is dark and not black.
    sky += vec3<f32>(0.0012, 0.0016, 0.0030) * (1.0 - dusk) * (0.4 + 0.6 * y);
    sky *= tint;
    // Clouds, if the sky has any (`Sky::with_clouds`), lit by the same sun and the same dome.
    sky = clouded_sky(sky, d, r, clouds.x, clouds.y, to_sun, sunlight * tint, (fill * 9.0 + vec3<f32>(0.0012, 0.0016, 0.0030)) * 2.4 * tint);

    // Under the horizon: the ground (the sea), lit by the dome above it, taking over within a few degrees.
    let below = smoothstep(0.0, -0.06 - 0.5 * r, dir.y);
    let ground_lit = ground * (sunlight * 0.9 * max(to_sun.y, 0.0) + (fill * 9.0 + vec3<f32>(0.0012, 0.0016, 0.0030)) * 2.0);
    return mix(sky, ground_lit, below);
}

// `Renderer::sky` along `dir`: the gradient, softened toward the hemisphere's average as
// `roughness` grows (a rough surface sees a wide cone of it). Pure: the colours come in.
fn sky_gradient(dir: vec3<f32>, zenith: vec3<f32>, horizon: vec3<f32>, ground: vec3<f32>, roughness: f32) -> vec3<f32> {
    let y = clamp(dir.y, -1.0, 1.0);
    let sharp = select(
        mix(horizon, ground, sqrt(max(-y, 0.0))),
        mix(horizon, zenith, sqrt(max(y, 0.0))),
        y >= 0.0,
    );
    let soft = mix(mix(ground, horizon, 0.5), mix(horizon, zenith, 0.5), y * 0.5 + 0.5);
    return mix(sharp, soft, clamp(roughness, 0.0, 1.0));
}

fn single_preset_environment(preset: u32, dir: vec3<f32>, roughness: f32, sun_dir: vec3<f32>, sun_dot: f32, zenith: f32, horizon_blend: f32) -> vec3<f32> {
    // Preset 0: Sunset Gold
    if (preset == 0u) {
        let sky_color = mix(vec3<f32>(0.05, 0.02, 0.08), vec3<f32>(0.1, 0.05, 0.15), max(zenith, 0.0));
        let horizon_color = vec3<f32>(0.9, 0.35, 0.1);
        let base_sky = mix(horizon_color, sky_color, pow(max(zenith, 0.0), 0.5));
        
        let sun_power = mix(4096.0, 16.0, roughness);
        let sun_glow = pow(sun_dot, sun_power) * vec3<f32>(20.0, 12.0, 3.0) * mix(1.0, 0.1, roughness);
        
        let rim_dir = normalize(vec3<f32>(-0.8, 0.3, -0.5));
        let rim_dot = max(dot(dir, rim_dir), 0.0);
        let rim_glow = pow(rim_dot, mix(256.0, 8.0, roughness)) * vec3<f32>(0.2, 0.3, 0.6) * mix(1.0, 0.15, roughness);
        
        let ground_color = vec3<f32>(0.12, 0.05, 0.03);
        
        let sky_val = base_sky * 0.5 + sun_glow * 0.4 + rim_glow;
        let ground_val = mix(ground_color, horizon_color * 0.3, pow(1.0 + clamp(zenith, -1.0, 0.0), 4.0)) + sun_glow * 0.1;
        return mix(ground_val, sky_val, horizon_blend);
    }
    
    // Preset 1: Studio Neutral
    if (preset == 1u) {
        let sky_color = vec3<f32>(0.1, 0.12, 0.15);
        let horizon_color = vec3<f32>(0.4, 0.42, 0.45);
        let base_sky = mix(horizon_color, sky_color, max(zenith, 0.0));
        
        let key_dir = normalize(vec3<f32>(0.6, 0.8, 0.5));
        let key_dot = max(dot(dir, key_dir), 0.0);
        let key_glow = pow(key_dot, mix(1024.0, 12.0, roughness)) * vec3<f32>(6.0, 5.8, 5.5) * mix(1.0, 0.2, roughness);
        
        let fill_dir = normalize(vec3<f32>(-0.8, 0.2, -0.6));
        let fill_dot = max(dot(dir, fill_dir), 0.0);
        let fill_glow = pow(fill_dot, mix(512.0, 8.0, roughness)) * vec3<f32>(1.5, 1.8, 2.5) * mix(1.0, 0.15, roughness);
        
        let rim_dir = normalize(vec3<f32>(0.0, 0.1, -1.0));
        let rim_dot = max(dot(dir, rim_dir), 0.0);
        let rim_glow = pow(rim_dot, mix(2048.0, 16.0, roughness)) * vec3<f32>(3.0, 2.5, 1.8) * mix(1.0, 0.2, roughness);
        
        let ground_color = vec3<f32>(0.03, 0.03, 0.035);
        
        let sky_val = base_sky * 0.3 + key_glow * 0.4 + fill_glow * 0.2 + rim_glow * 0.3;
        let ground_val = mix(ground_color, horizon_color * 0.15, pow(1.0 + clamp(zenith, -1.0, 0.0), 4.0)) + key_glow * 0.1;
        return mix(ground_val, sky_val, horizon_blend);
    }
    
    // Preset 2: Midnight Neon
    if (preset == 2u) {
        let sky_color = vec3<f32>(0.005, 0.005, 0.02);
        let horizon_color = vec3<f32>(0.01, 0.01, 0.03);
        let base_sky = mix(horizon_color, sky_color, max(zenith, 0.0));
        
        let neon1_dir = normalize(vec3<f32>(0.7, 0.2, 0.5));
        let neon1_dot = max(dot(dir, neon1_dir), 0.0);
        let neon1_glow = pow(neon1_dot, mix(2048.0, 8.0, roughness)) * vec3<f32>(18.0, 0.0, 12.0) * mix(1.0, 0.15, roughness);
        
        let neon2_dir = normalize(vec3<f32>(-0.7, 0.3, -0.5));
        let neon2_dot = max(dot(dir, neon2_dir), 0.0);
        let neon2_glow = pow(neon2_dot, mix(1024.0, 6.0, roughness)) * vec3<f32>(0.0, 14.0, 18.0) * mix(1.0, 0.12, roughness);
        
        let top_dir = vec3<f32>(0.0, 1.0, 0.0);
        let top_glow = pow(max(dot(dir, top_dir), 0.0), 3.0) * vec3<f32>(0.4, 0.0, 0.8);
        
        let ground_color = vec3<f32>(0.005, 0.005, 0.008);
        
        let sky_val = base_sky * 0.2 + neon1_glow + neon2_glow + top_glow * 0.15;
        let ground_val = mix(ground_color, horizon_color * 0.2, pow(1.0 + clamp(zenith, -1.0, 0.0), 4.0)) + (neon1_glow + neon2_glow) * 0.05;
        return mix(ground_val, sky_val, horizon_blend);
    }
    
    // Default Preset 3: Classic Daylight
    let sky_color = mix(vec3<f32>(0.5, 0.65, 1.0), vec3<f32>(0.05, 0.2, 0.6), max(zenith, 0.0));
    let base_sky = sky_color;
    
    let sun_power = mix(2048.0, 16.0, roughness);
    let sun_glow = pow(sun_dot, sun_power) * vec3<f32>(15.0, 12.0, 8.0) * mix(1.0, 0.2, roughness);
    
    let horizon_glow = pow(1.0 - max(zenith, 0.0), 4.0) * vec3<f32>(1.0, 0.6, 0.3) * max(dot(dir, sun_dir) * 0.5 + 0.5, 0.0);
    
    let ground_color = vec3<f32>(0.05, 0.05, 0.05);
    
    let sky_val = base_sky * 0.8 + sun_glow * 0.05 + horizon_glow;
    let ground_val = mix(ground_color, horizon_glow * 0.2, pow(1.0 + clamp(zenith, -1.0, 0.0), 4.0)) + sun_glow * 0.1;
    return mix(ground_val, sky_val, horizon_blend);
}

// What lights and is reflected by a surface along `dir`: `Renderer::sky` when one is set (`zenith.a`, its
// intensity, ≥ 0; < 0 = none), otherwise the presets. The forward and deferred shaders call it per pixel
// with the frame's uniforms, and `env_bake.wgsl` once per texel of the forward-only path's cube. `sun` is
// the frame's `sun_direction` as it is uploaded: the way the sun shines, and in `w` whether there is one.
fn scene_environment(
    dir: vec3<f32>, roughness: f32, zenith: vec4<f32>, horizon: vec3<f32>, ground: vec3<f32>, preset: u32,
    preset_b: u32, blend_t: f32, sun: vec4<f32>,
) -> vec3<f32> {
    if (zenith.a >= 0.0) {
        // `Sky::atmosphere`: its haze in the horizon's red, as `−1 − haze` (`SceneUniforms::new`).
        if (horizon.r < 0.0) {
            // (and its clouds in the horizon's green and blue: `SceneUniforms::new`)
            return atmosphere_sky(dir, roughness, -horizon.r - 1.0, zenith.rgb, ground, sun, horizon.gb) * zenith.a;
        }
        return sky_gradient(dir, zenith.rgb, horizon, ground, roughness) * zenith.a;
    }
    return preset_environment(dir, roughness, preset, preset_b, blend_t, sun);
}

// Towards where a preset's sun stands. The scene's sun when it has one (`sun.w`), so the disc, its glow
// and the shadows agree; otherwise the preset's own, as Studio Neutral's key and Midnight Neon's signs
// are its own: Sunset Gold's eight degrees over the horizon, Classic Daylight's at fifty-three. A scene
// without a sun took the placeholder a missing sun's direction holds, straight down, and stood a
// sunset's sun at the zenith.
fn preset_sun(preset: u32, sun: vec4<f32>) -> vec3<f32> {
    if (sun.w > 0.5) {
        return normalize(-sun.xyz);
    }
    if (preset == 0u) {
        return normalize(vec3<f32>(0.8, 0.14, 0.5));
    }
    return normalize(vec3<f32>(0.4, 0.8, 0.45));
}

// The environment presets along `dir`, `blend_t` of the way from `preset` to `preset_b`: what lights
// a surface and what it reflects, for the deferred and the forward shader alike. Pure: `sun` as
// `scene_environment` takes it, each preset's sun placed by `preset_sun`.
fn preset_environment(dir: vec3<f32>, roughness: f32, preset: u32, preset_b: u32, blend_t: f32, sun: vec4<f32>) -> vec3<f32> {
    let zenith = dir.y;

    // Smooth transition factor at the horizon (zenith = 0.0)
    let horizon_blend = smoothstep(0.0, 1.0, clamp(zenith * 10.0 + 0.5, 0.0, 1.0));

    let sun_a = preset_sun(preset, sun);
    let color1 = single_preset_environment(preset, dir, roughness, sun_a, max(dot(dir, sun_a), 0.0), zenith, horizon_blend);

    if (blend_t > 0.001) {
        let sun_b = preset_sun(preset_b, sun);
        let color2 = single_preset_environment(preset_b, dir, roughness, sun_b, max(dot(dir, sun_b), 0.0), zenith, horizon_blend);
        return mix(color1, color2, blend_t);
    }

    return color1;
}


// The fog over a lit colour, in the scene's light. A fog in the display encoding (`Fog::in_display_space`) is not
// the draws' at all: the composite mixes it, from the depth, after its tone mapping (`post_common.wgsl`'s
// `display_fog`), and the draws see none (`SceneUniforms::new`).
fn apply_fog(color: vec3<f32>, fog: vec4<f32>) -> vec3<f32> {
    return mix(color, fog.rgb, fog.a);
}

// ── Clustered light lookup ───────────────────────────────────────────────────
//
// The cluster a world position belongs to, by the SAME mapping `clustered.rs` assigns lights with:
// screen tile from NDC, depth slice from the log of the view depth. A shader that wants a cluster's
// light list also needs the two storage bindings (group 0, bindings 1 and 2) — they are declared by
// the shaders that light, not here, because a pipeline whose group 0 lacks them must still be able
// to compose this module.
//
// It takes the five fields it reads, not `SceneUniforms`. It took the whole struct by value until
// 2026-11-05, and that struct carries `lights: array<LightData, 256>` — 17 040 bytes copied into
// function-local memory for every fragment. Desktop drivers fold the copy away; Adreno 618's
// (driver V@0502, Chrome 156) did not, and the lit forward shader came out miscompiled: every
// value that depends on a fragment input — varyings, even `@builtin(position).z` — was garbage in
// blocks and speckles, while a constant colour drew clean. It did so with the light loop never
// iterating (no point lights in the scene): the loop only has to be compiled. Measured on the
// phone by bisecting `fs_main`: returning before the loop was clean, everything after it was not,
// and passing these fields instead cleared it.
fn gizmo_cluster_index(
    view_proj: mat4x4<f32>,
    camera_pos: vec3<f32>,
    camera_forward: vec3<f32>,
    dims: vec4<u32>,
    cluster_depth: vec4<f32>,
    world_pos: vec3<f32>,
) -> u32 {
    let clip = view_proj * vec4<f32>(world_pos, 1.0);
    // Behind the camera (w <= 0) has no cluster; clamp into the volume rather than wrap.
    let inv_w = select(1.0 / clip.w, 1.0, abs(clip.w) < 1e-9);
    let uv = clamp(clip.xy * inv_w * 0.5 + vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(0.999999));
    let tile = vec2<u32>(uv * vec2<f32>(f32(dims.x), f32(dims.y)));

    let depth = max(dot(world_pos - camera_pos, camera_forward), 1e-6);
    let raw = log(depth) * cluster_depth.x + cluster_depth.y;
    let slice = min(u32(max(floor(raw), 0.0)), dims.z - 1u);

    return min(tile.x, dims.x - 1u)
         + min(tile.y, dims.y - 1u) * dims.x
         + slice * dims.x * dims.y;
}

// ── Core BRDF (Cook-Torrance / GGX) ──────────────────────────────────────────

fn D_GGX(NoH: f32, roughness: f32) -> f32 {
    let a = roughness * roughness;
    let a2 = a * a;
    let denom = NoH * NoH * (a2 - 1.0) + 1.0;
    return a2 / (PI * denom * denom);
}

fn V_SmithJointGGX(NoV: f32, NoL: f32, roughness: f32) -> f32 {
    let a = roughness * roughness;
    let a2 = a * a;
    let lambdaV = NoL * sqrt(NoV * NoV * (1.0 - a2) + a2);
    let lambdaL = NoV * sqrt(NoL * NoL * (1.0 - a2) + a2);
    return 0.5 / max(lambdaV + lambdaL, 0.0001);
}

// Whether a pixel survives `InstanceRaw.ambient.w`. 0: yes. Positive: the cut-out threshold. Negative:
// a LOD crossfade, `-(n + threshold)`: n up to 255 keeps the share of the pattern below n/256, and
// n + 256 keeps the rest, so the two levels of a band split every pixel between them.
fn instance_keeps(packed: f32, alpha: f32, pixel: vec2<f32>) -> bool {
    if (packed == 0.0) {
        return true;
    }
    var threshold = packed;
    if (packed < 0.0) {
        let whole = floor(-packed);
        threshold = -packed - whole;
        let pattern = fract(52.9829189 * fract(dot(pixel, vec2<f32>(0.06711056, 0.00583715))));
        let below = pattern < whole / 256.0;
        let keep = select(below, pattern >= (whole - 256.0) / 256.0, whole > 256.0);
        if (!keep) {
            return false;
        }
    }
    return alpha >= threshold;
}

// What `InstanceRaw.emissive.w` (and RT5's alpha, its copy) says about a non-metal's F0: the
// magnitude, with 0 standing for "not set". Its sign is `receives_shadows`, tested by the callers.
// How much rain reaches `world_pos` (`Renderer::wetness`): 1 out in the open, 0 under cover. The rain
// map (`gizmo_renderer::rain_map`, `rain_view_proj` and `rain_params` of the scene block) is the scene's
// depth from straight above, in layer `layer` of the sun's array: a fragment that something lies above by
// more than the bias is under cover. 3×3 comparisons on the desktop, so cover's edge is a texel or two soft. With no
// map, and outside it, open sky.
fn rain_exposure(
    t: texture_depth_2d_array,
    s: sampler_comparison,
    layer: i32,
    view_proj: mat4x4<f32>,
    params: vec4<f32>,
    world_pos: vec3<f32>,
) -> f32 {
    if (params.x < 0.5) {
        return 1.0;
    }
    let clip = view_proj * vec4<f32>(world_pos, 1.0);
    let uv = vec2<f32>(clip.x * 0.5 + 0.5, 0.5 - clip.y * 0.5);
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) || clip.z < 0.0 || clip.z > 1.0) {
        return 1.0;
    }
    let depth = clip.z - params.z;
#ifdef SUN_SHADOW_PER_VERTEX
    // One tap on the forward-only path, as its other shadows are, which the sampler makes a 2×2 one.
    return textureSampleCompareLevel(t, s, uv, layer, depth);
#else
    var open = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            open += textureSampleCompareLevel(t, s, uv + vec2<f32>(f32(x), f32(y)) * params.y, layer, depth);
        }
    }
    return open / 9.0;
#endif
}

// A unit vector folded onto an octahedron and flattened to two numbers in [-1, 1] (Cigolle et al.,
// "A Survey of Efficient Representations for Independent Unit Vectors", 2014): a normal in two
// channels, where a target has no room for three.
fn encode_octahedral(n: vec3<f32>) -> vec2<f32> {
    let p = n.xy / (abs(n.x) + abs(n.y) + abs(n.z));
    if (n.z >= 0.0) {
        return p;
    }
    return (vec2<f32>(1.0) - abs(p.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
}

// `encode_octahedral`'s unit vector back.
fn decode_octahedral(e: vec2<f32>) -> vec3<f32> {
    var n = vec3<f32>(e, 1.0 - abs(e.x) - abs(e.y));
    let t = max(-n.z, 0.0);
    n = vec3<f32>(n.xy + select(vec2<f32>(t), vec2<f32>(-t), n.xy >= vec2<f32>(0.0)), n.z);
    return normalize(n);
}

fn dielectric_f0(packed: f32) -> f32 {
    let m = abs(packed);
    return select(m, 0.04, m == 0.0);
}

fn F_Schlick(VoH: f32, f0: vec3<f32>) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow(clamp(1.0 - VoH, 0.0, 1.0), 5.0);
}

// How much of a point or spot light reaches a surface `distance` metres away, given its `radius` of
// influence: the inverse square, windowed to nothing at the radius by `(1 - (d/r)^4)^2`. `x` is that
// attenuation and `y` the window alone. The deferred lighting pass and the forward shader both come here:
// the forward shader divided by `d² + 1` where the deferred pass divides by `d² + 0.01`, so a light a
// metre from a transparent surface, in the editor viewport, in a browser or on a phone gave half of what
// it gave the G-buffer's — 195.5 against 228.5 on a matte floor, where a 5 cm rectangle light, whose
// polygon integral is this inverse square, read 226.8 on both (2026-11-11).
fn light_falloff(distance: f32, radius: f32) -> vec2<f32> {
    let d_over_r = distance / max(radius, 0.001);
    let w = clamp(1.0 - d_over_r * d_over_r * d_over_r * d_over_r, 0.0, 1.0);
    let window = w * w;
    return vec2<f32>(window / (distance * distance + 0.01), window);
}

// Direct PBR lighting for one light. Diffuse carries the Lambert 1/PI so it is
// energy-consistent with the 1/PI already inside D_GGX.
fn compute_direct_lighting(
    N: vec3<f32>,
    V: vec3<f32>,
    L: vec3<f32>,
    albedo: vec3<f32>,
    roughness: f32,
    metallic: f32,
    f0: vec3<f32>,
    light_color: vec3<f32>,
    intensity: f32,
    atten: f32
) -> vec3<f32> {
    let H = normalize(V + L);
    let NoL = max(dot(N, L), 0.0);
    let NoV = max(dot(N, V), 0.001);
    let NoH = max(dot(N, H), 0.0);
    let VoH = max(dot(V, H), 0.0);

    if (NoL <= 0.0) {
        return vec3<f32>(0.0);
    }

    let D = D_GGX(NoH, roughness);
    let Vis = V_SmithJointGGX(NoV, NoL, roughness);
    let F = F_Schlick(VoH, f0);

    let kS = F;
    let kD = (vec3<f32>(1.0) - kS) * (1.0 - metallic);

    let diffuse = kD * albedo * NoL * INV_PI; // Lambert: albedo / PI
    let specular = D * Vis * F * NoL;

    return (diffuse + specular) * light_color * intensity * atten;
}

// A light with a SPHERICAL source of `source_radius` metres, centred `to_light` away. Diffuse
// uses the centre. Specular uses the representative point (Karis, "Real Shading in Unreal Engine
// 4", 2013): the point on the sphere nearest the reflected ray, so a glossy surface shows a highlight
// as big as the sphere's reflection rather than a pinpoint — with the distribution widened to match
// and renormalised by (α / α')², so a bigger source spreads the same energy rather than adding it.
fn compute_sphere_lighting(
    N: vec3<f32>,
    V: vec3<f32>,
    to_light: vec3<f32>,
    source_radius: f32,
    albedo: vec3<f32>,
    roughness: f32,
    metallic: f32,
    f0: vec3<f32>,
    light_color: vec3<f32>,
    intensity: f32,
    atten: f32
) -> vec3<f32> {
    let dist = max(length(to_light), 1e-4);
    let L = to_light / dist;
    let NoL = max(dot(N, L), 0.0);
    let r = reflect(-V, N);
    let center_to_ray = dot(to_light, r) * r - to_light;
    let closest = to_light + center_to_ray * clamp(source_radius / max(length(center_to_ray), 1e-5), 0.0, 1.0);
    let Ls = normalize(closest);
    let NoLs = max(dot(N, Ls), 0.0);
    if (NoL <= 0.0 && NoLs <= 0.0) {
        return vec3<f32>(0.0);
    }
    let H = normalize(V + Ls);
    let NoV = max(dot(N, V), 0.001);
    let NoH = max(dot(N, H), 0.0);
    let VoH = max(dot(V, H), 0.0);
    let alpha = roughness * roughness;
    let alpha_wide = clamp(alpha + source_radius / (2.0 * dist), 0.0, 1.0);
    let norm = (alpha / max(alpha_wide, 1e-4)) * (alpha / max(alpha_wide, 1e-4));

    let D = D_GGX(NoH, roughness) * norm;
    let Vis = V_SmithJointGGX(NoV, NoLs, roughness);
    let F = F_Schlick(VoH, f0);
    let kD = (vec3<f32>(1.0) - F) * (1.0 - metallic);
    let diffuse = kD * albedo * NoL * INV_PI;
    let specular = D * Vis * F * NoLs;
    return (diffuse + specular) * light_color * intensity * atten;
}

// A TUBE light: a segment `tube_length` metres long through `to_light` (the centre, relative to the
// surface) along `axis`, `source_radius` thick (Karis 2013, "tube lights"). Diffuse averages the
// cosine to the two ends. Specular takes the point on the segment nearest the reflected ray, then
// the sphere step around it, and renormalises the lobe once per widened dimension — (α/α'_line) for
// the length, (α/α'_sphere)² for the thickness — so a longer tube spreads its energy rather than
// adding it.
fn compute_tube_lighting(
    N: vec3<f32>,
    V: vec3<f32>,
    to_light: vec3<f32>,
    axis: vec3<f32>,
    tube_length: f32,
    source_radius: f32,
    albedo: vec3<f32>,
    roughness: f32,
    metallic: f32,
    f0: vec3<f32>,
    light_color: vec3<f32>,
    intensity: f32,
    atten: f32
) -> vec3<f32> {
    let half_axis = axis * (tube_length * 0.5);
    let l0 = to_light - half_axis;
    let l1 = to_light + half_axis;
    let dist = max(length(to_light), 1e-4);
    let NoL = clamp(0.5 * (dot(N, l0) / max(length(l0), 1e-4) + dot(N, l1) / max(length(l1), 1e-4)), 0.0, 1.0);

    let r = reflect(-V, N);
    let ld = l1 - l0;
    let r_ld = dot(r, ld);
    let t = clamp((dot(r, l0) * r_ld - dot(l0, ld)) / max(dot(ld, ld) - r_ld * r_ld, 1e-6), 0.0, 1.0);
    let on_line = l0 + ld * t;
    let center_to_ray = dot(on_line, r) * r - on_line;
    let closest = on_line + center_to_ray * clamp(source_radius / max(length(center_to_ray), 1e-5), 0.0, 1.0);
    let Ls = normalize(closest);
    let NoLs = max(dot(N, Ls), 0.0);
    if (NoL <= 0.0 && NoLs <= 0.0) {
        return vec3<f32>(0.0);
    }
    let H = normalize(V + Ls);
    let NoV = max(dot(N, V), 0.001);
    let NoH = max(dot(N, H), 0.0);
    let VoH = max(dot(V, H), 0.0);
    let alpha = roughness * roughness;
    let alpha_line = clamp(alpha + tube_length / (3.0 * dist), 0.0, 1.0);
    let alpha_sphere = clamp(alpha + source_radius / (2.0 * dist), 0.0, 1.0);
    let norm = (alpha / max(alpha_line, 1e-4)) * (alpha / max(alpha_sphere, 1e-4)) * (alpha / max(alpha_sphere, 1e-4));

    let D = D_GGX(NoH, roughness) * norm;
    let Vis = V_SmithJointGGX(NoV, NoLs, roughness);
    let F = F_Schlick(VoH, f0);
    let kD = (vec3<f32>(1.0) - F) * (1.0 - metallic);
    let diffuse = kD * albedo * NoL * INV_PI;
    let specular = D * Vis * F * NoLs;
    return (diffuse + specular) * light_color * intensity * atten;
}

// How much of a spot light's cone reaches along `from_light` (unit, from the light toward the
// point): 1 inside the inner cone, 0 outside the outer, and the square of the linear ramp between.
// One copy for every path a spot lights — the deferred and forward passes each had their own, and
// the volumetric march none, so a spot's air glowed all round it as a bulb's does.
fn spot_cone(light: LightData, from_light: vec3<f32>) -> f32 {
    let cos_a = dot(from_light, normalize(light.direction.xyz));
    let outer = light.params.x;
    let ramp = clamp((cos_a - outer) / max(light.direction.w - outer, 0.001), 0.0, 1.0);
    return ramp * ramp;
}

// Where `world_pos` falls on a spot light's cookie (`gizmo_renderer::cookies`): the outer cone
// fills [0,1]², row 0 at the top. The cone's roll is not packed, so the image's up is world up as
// seen down the cone — world −Z for a cone pointing straight up or down.
fn spot_cookie_uv(light: LightData, world_pos: vec3<f32>) -> vec2<f32> {
    let d = normalize(light.direction.xyz);
    let up_ref = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, -1.0), abs(d.y) > 0.99);
    let right = normalize(cross(d, up_ref));
    let up = cross(right, d);
    let v = world_pos - light.position.xyz;
    let z = max(dot(v, d), 1e-4);
    let c = clamp(light.params.x, 1e-4, 0.9999);
    let tan_outer = sqrt(1.0 - c * c) / c;
    let p = vec2<f32>(dot(v, right), dot(v, up)) / (z * tan_outer);
    return vec2<f32>(0.5 + 0.5 * p.x, 0.5 - 0.5 * p.y);
}

// `v` turned by the unit quaternion `q` (xyzw).
fn rotate_by_quat(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let t = 2.0 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

// One edge's share of the vector form factor of a polygon: θ · n̂, with θ the angle between the two
// corner directions and n̂ the normal of the plane through them. `atan2` rather than `acos` keeps
// it stable for the near-parallel edges a distant light has; θ / sin θ → 1 as they close.
fn rect_edge(v1: vec3<f32>, v2: vec3<f32>) -> vec3<f32> {
    let c = cross(v1, v2);
    let s = length(c);
    return c * (atan2(s, dot(v1, v2)) / max(s, 1e-7));
}

// A one-sided rectangular emitter (`RectLight`): centre `to_light` from the surface, oriented by the
// quaternion `orientation`, half extents `half_w` along its local X and `half_h` along its local Y,
// emitting along its local −Z. `window` is the light's range falloff alone — the inverse square is
// in the integral below, not in it.
//
// Diffuse is exact for a Lambertian receiver, before horizon clipping: the cosine-weighted solid
// angle of the rectangle is ½·Σ θ_e n̂_e · N over its edges (Lambert's polygon formula). `intensity`
// is the light's on-axis radiant intensity — the rectangle's radiance is intensity / area — so from
// far away, seen face on, it lights like a point light of the same intensity.
//
// Specular takes the representative point: where the reflected ray meets the light's plane,
// clamped into the rectangle, with the lobe widened across each extent and renormalised so the
// highlight spreads its energy instead of adding to it — the tube light's line step, twice.
fn compute_rect_lighting(
    N: vec3<f32>,
    V: vec3<f32>,
    to_light: vec3<f32>,
    orientation: vec4<f32>,
    half_w: f32,
    half_h: f32,
    albedo: vec3<f32>,
    roughness: f32,
    metallic: f32,
    f0: vec3<f32>,
    light_color: vec3<f32>,
    intensity: f32,
    window: f32
) -> vec3<f32> {
    let right = rotate_by_quat(orientation, vec3<f32>(1.0, 0.0, 0.0));
    let up = rotate_by_quat(orientation, vec3<f32>(0.0, 1.0, 0.0));
    let emit = -normalize(cross(right, up));
    let dist = max(length(to_light), 1e-4);
    // Behind the emitting face: nothing.
    let facing = dot(-to_light, emit) / dist;
    if (facing <= 0.0) {
        return vec3<f32>(0.0);
    }

    let a = right * half_w;
    let b = up * half_h;
    let p0 = normalize(to_light - a - b);
    let p1 = normalize(to_light + a - b);
    let p2 = normalize(to_light + a + b);
    let p3 = normalize(to_light - a + b);
    var form = 0.5 * (rect_edge(p0, p1) + rect_edge(p1, p2) + rect_edge(p2, p3) + rect_edge(p3, p0));
    // The winding's sign depends on which side the surface sees; the vector form factor points at
    // the light either way.
    if (dot(form, to_light) < 0.0) {
        form = -form;
    }
    let diffuse_integral = max(dot(form, N), 0.0);

    let r = reflect(-V, N);
    let denom = dot(r, emit);
    var on_plane: vec3<f32>;
    let t = dot(to_light, emit) / select(denom, -1e-6, abs(denom) < 1e-6);
    if (denom < -1e-6 && t > 0.0) {
        on_plane = r * t;
    } else {
        // The ray never meets the face: walk its in-plane direction far out and clamp back.
        on_plane = to_light + (r - emit * denom) * 1e4;
    }
    let local = on_plane - to_light;
    let closest = to_light + right * clamp(dot(local, right), -half_w, half_w)
                           + up * clamp(dot(local, up), -half_h, half_h);
    let Ls = normalize(closest);
    let NoLs = max(dot(N, Ls), 0.0);
    if (diffuse_integral <= 0.0 && NoLs <= 0.0) {
        return vec3<f32>(0.0);
    }

    let H = normalize(V + Ls);
    let NoV = max(dot(N, V), 0.001);
    let NoH = max(dot(N, H), 0.0);
    let VoH = max(dot(V, H), 0.0);
    let alpha = roughness * roughness;
    let alpha_w = clamp(alpha + (2.0 * half_w) / (3.0 * dist), 0.0, 1.0);
    let alpha_h = clamp(alpha + (2.0 * half_h) / (3.0 * dist), 0.0, 1.0);
    let norm = (alpha / max(alpha_w, 1e-4)) * (alpha / max(alpha_h, 1e-4));

    let D = D_GGX(NoH, roughness) * norm;
    let Vis = V_SmithJointGGX(NoV, NoLs, roughness);
    let F = F_Schlick(VoH, f0);
    let kD = (vec3<f32>(1.0) - F) * (1.0 - metallic);
    let area = max(4.0 * half_w * half_h, 1e-6);
    let diffuse = kD * albedo * INV_PI * (diffuse_integral / area);
    let specular = D * Vis * F * NoLs * facing / (dist * dist + 0.01);
    return (diffuse + specular) * light_color * intensity * window;
}

// Full 4x4 inverse (used for NDC → world unprojection in fullscreen passes).
fn inverse_mat4(m: mat4x4<f32>) -> mat4x4<f32> {
    let n11 = m[0][0]; let n12 = m[1][0]; let n13 = m[2][0]; let n14 = m[3][0];
    let n21 = m[0][1]; let n22 = m[1][1]; let n23 = m[2][1]; let n24 = m[3][1];
    let n31 = m[0][2]; let n32 = m[1][2]; let n33 = m[2][2]; let n34 = m[3][2];
    let n41 = m[0][3]; let n42 = m[1][3]; let n43 = m[2][3]; let n44 = m[3][3];

    let t11 = n23 * n34 * n42 - n24 * n33 * n42 + n24 * n32 * n43 - n22 * n34 * n43 - n23 * n32 * n44 + n22 * n33 * n44;
    let t12 = n14 * n33 * n42 - n13 * n34 * n42 - n14 * n32 * n43 + n12 * n34 * n43 + n13 * n32 * n44 - n12 * n33 * n44;
    let t13 = n13 * n24 * n42 - n14 * n23 * n42 + n14 * n22 * n43 - n12 * n24 * n43 - n13 * n22 * n44 + n12 * n23 * n44;
    let t14 = n14 * n23 * n32 - n13 * n24 * n32 - n14 * n22 * n33 + n12 * n24 * n33 + n13 * n22 * n34 - n12 * n23 * n34;

    let det = n11 * t11 + n21 * t12 + n31 * t13 + n41 * t14;

    if (abs(det) < 1e-6) {
        return mat4x4<f32>(
            vec4<f32>(1.0, 0.0, 0.0, 0.0),
            vec4<f32>(0.0, 1.0, 0.0, 0.0),
            vec4<f32>(0.0, 0.0, 1.0, 0.0),
            vec4<f32>(0.0, 0.0, 0.0, 1.0)
        );
    }

    let idet = 1.0 / det;

    let t21 = n24 * n33 * n41 - n24 * n31 * n43 - n23 * n34 * n41 + n21 * n34 * n43 + n23 * n31 * n44 - n21 * n33 * n44;
    let t22 = n13 * n34 * n41 - n14 * n33 * n41 + n14 * n31 * n43 - n11 * n34 * n43 - n13 * n31 * n44 + n11 * n33 * n44;
    let t23 = n14 * n23 * n41 - n13 * n24 * n41 - n14 * n21 * n43 + n11 * n24 * n43 + n13 * n21 * n44 - n11 * n23 * n44;
    let t24 = n13 * n24 * n31 - n14 * n23 * n31 + n14 * n21 * n33 - n11 * n24 * n33 - n13 * n21 * n34 + n11 * n23 * n34;

    let t31 = n22 * n34 * n41 - n24 * n32 * n41 + n24 * n31 * n42 - n21 * n34 * n42 - n22 * n31 * n44 + n21 * n32 * n44;
    let t32 = n14 * n32 * n41 - n12 * n34 * n41 - n14 * n31 * n42 + n11 * n34 * n42 + n12 * n31 * n44 - n11 * n32 * n44;
    let t33 = n12 * n24 * n41 - n14 * n22 * n41 + n14 * n21 * n42 - n11 * n24 * n42 - n12 * n21 * n44 + n11 * n22 * n44;
    let t34 = n14 * n22 * n31 - n12 * n24 * n31 - n14 * n21 * n32 + n11 * n24 * n32 + n12 * n21 * n34 - n11 * n22 * n34;

    let t41 = n23 * n32 * n41 - n22 * n33 * n41 - n23 * n31 * n42 + n21 * n33 * n42 + n22 * n31 * n43 - n21 * n32 * n43;
    let t42 = n12 * n33 * n41 - n13 * n32 * n41 + n13 * n31 * n42 - n11 * n33 * n42 - n12 * n31 * n43 + n11 * n32 * n43;
    let t43 = n13 * n22 * n41 - n12 * n23 * n41 - n13 * n21 * n42 + n11 * n23 * n42 + n12 * n21 * n43 - n11 * n22 * n43;
    let t44 = n12 * n23 * n31 - n13 * n22 * n31 + n13 * n21 * n32 - n11 * n23 * n32 - n12 * n21 * n33 + n11 * n22 * n33;

    return mat4x4<f32>(
        vec4<f32>(t11 * idet, t21 * idet, t31 * idet, t41 * idet),
        vec4<f32>(t12 * idet, t22 * idet, t32 * idet, t42 * idet),
        vec4<f32>(t13 * idet, t23 * idet, t33 * idet, t43 * idet),
        vec4<f32>(t14 * idet, t24 * idet, t34 * idet, t44 * idet)
    );
}

// ── RT4's `zw` ─────────────────────────────────────────────────────────────────────────────────
// The specular tint's hue, `1 −` its red and its blue over their luminance, and above the red, in steps
// of 5 (the red is between -3.71 and 1), how much of the sun the surface's own relief keeps off it
// (`Surface::sun_shade`) in fifteenths. Zero is a white tint and no shade: a target nothing wrote.
fn pack_tint_hue(hue_rb: vec2<f32>, sun_shade: f32) -> vec2<f32> {
    return vec2<f32>(1.0 - hue_rb.x + 5.0 * round(clamp(sun_shade, 0.0, 1.0) * 15.0), 1.0 - hue_rb.y);
}

// The hue's red and blue out of it.
fn unpack_tint_hue(packed: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(1.0 - (packed.x - 5.0 * floor((packed.x + 3.85) / 5.0)), 1.0 - packed.y);
}

// The sun's share the relief lets through.
fn unpack_relief_sun(packed: vec2<f32>) -> f32 {
    return 1.0 - clamp(floor((packed.x + 3.85) / 5.0) / 15.0, 0.0, 1.0);
}
