// `Renderer::sky` behind the scene (`Sky::background`): a fullscreen triangle at the far plane, so it
// lands only where nothing was drawn — the sky that lights and is reflected, seen. With the sun's disc
// or its moon's, when the scene has a sun, and its stars.
#import gizmo::common::{SceneUniforms, scene_environment, clouded_sky, cloud_field, air_mass}
#ifdef CLOUD_CUBES
#import gizmo::common::{clouds_over}
#else
#import gizmo::common::{flat_lightning}
#endif

@group(0) @binding(0) var<uniform> scene: SceneUniforms;
#ifdef CLOUD_CUBES
// The clouds (`gizmo_renderer::clouds`), and the sampler they are read with.
@group(0) @binding(4) var s_clouds: sampler;
@group(0) @binding(5) var t_clouds: texture_cube_array<f32>;
#endif

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    let ndc = uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    var out: VertexOut;
    out.position = vec4<f32>(ndc, 1.0, 1.0);
    out.ndc = ndc;
    return out;
}

fn star_mix(seed: u32) -> u32 {
    var h = (seed ^ (seed >> 15u)) * 0x2C1B3C6Du;
    h = (h ^ (h >> 12u)) * 0x297A2D39u;
    return h ^ (h >> 15u);
}

// Four numbers from 0 to 1 for a star's cell. (Integers: one answer on every GPU, as `cloud_hash`.)
fn star_hash(cell: vec3<u32>) -> vec4<f32> {
    let x = star_mix(cell.x * 0x9E3779B1u + cell.y * 0x85EBCA77u + cell.z * 0xC2B2AE3Du);
    let y = star_mix(x);
    let z = star_mix(y);
    return vec4<f32>(vec4<u32>(x, y, z, star_mix(z)) >> vec4<u32>(8u)) * (1.0 / 16777216.0);
}

// The stars of one lattice along `dir`: a cube's faces cut into `cells` × `cells`, a star to a cell.
// Each is a point, spread over the pixels about it (`pixel` radians across), so that it neither blinks
// under the frame's jitter nor swells in a small picture. Of `share` of the cells; `faint` is the
// faintest star's light, and there are as many brighter than each as the real sky has (ten times fewer
// for every two and a half times brighter, nearly).
fn star_layer(dir: vec3<f32>, cells: f32, share: f32, faint: f32, pixel: f32, time: f32) -> vec3<f32> {
    let a = abs(dir);
    var face = 0u;
    var major = dir.x;
    var uv = dir.yz;
    if (a.y >= a.x && a.y >= a.z) {
        face = 2u;
        major = dir.y;
        uv = dir.zx;
    } else if (a.z >= a.x) {
        face = 4u;
        major = dir.z;
        uv = dir.xy;
    }
    face += u32(major < 0.0);
    // (By angle, not by the cube's own measure, which would crowd them into its corners.)
    let at = (atan(uv / abs(major)) * 1.2732395 * 0.5 + 0.5) * cells;
    let cell = clamp(floor(at), vec2<f32>(0.0), vec2<f32>(cells - 1.0));
    let h = star_hash(vec3<u32>(vec2<u32>(cell), face + 8u * u32(cells)));
    let more = star_hash(vec3<u32>(vec2<u32>(cell) + 4096u, face + 8u * u32(cells)));
    if (more.x > share) {
        return vec3<f32>(0.0);
    }
    // Where it stands: clear of its cell's edges, over which it would be cut.
    let spot = tan(((cell + 0.15 + 0.7 * h.xy) / cells * 2.0 - 1.0) * 0.7853982);
    var star = vec3<f32>(sign(major), spot);
    if (face >= 4u) {
        star = vec3<f32>(spot, sign(major));
    } else if (face >= 2u) {
        star = vec3<f32>(spot.y, sign(major), spot.x);
    }
    let off = (dir - normalize(star)) / pixel;
    let light = min(faint * pow(max(h.z, 1.0e-5), -0.8), 2.5) * exp(-1.4 * dot(off, off));
    // Low stars flicker through more air.
    let flicker = 1.0 + 0.35 * (1.0 - dir.y) * sin(time * (5.0 + 6.0 * h.w) + 40.0 * more.y);
    let hue = mix(vec3<f32>(1.0, 0.78, 0.56), vec3<f32>(0.68, 0.82, 1.0), smoothstep(0.0, 0.7, more.z));
    return hue * light * flicker;
}

// The stars and the Milky Way along `dir`, a pixel being `pixel` radians across.
fn stars(dir: vec3<f32>, pixel: f32, time: f32) -> vec3<f32> {
    if (dir.y <= 0.0) {
        return vec3<f32>(0.0);
    }
    // The galaxy's plane: how far `dir` is off it, and where along it.
    let pole = vec3<f32>(0.55, 0.35, -0.7583);
    let east = vec3<f32>(0.0, 0.90796, 0.41907);
    let along = vec3<f32>(0.83519, -0.23049, 0.49939);
    let off = dot(dir, pole);
    let band = exp(-off * off * 24.0);
    let p = vec2<f32>(dot(dir, east), dot(dir, along)) * 3.0 + vec2<f32>(off, -off) * 7.0;
    let patches = cloud_field(p + 20.0, 4);
    // Dust in front of its middle.
    let dust = smoothstep(0.42, 0.68, cloud_field(p * 1.7 + 51.0, 4)) * exp(-off * off * 160.0);
    var light = vec3<f32>(0.62, 0.68, 0.85) * (0.011 * band * (0.15 + 1.3 * patches * patches) * (1.0 - 0.75 * dust));
    // A small picture's pixel holds more sky: its stars dim with it, but by less, or there would be none.
    let spread = clamp(0.001 / pixel, 0.25, 2.0);
    light += star_layer(dir, 40.0, 1.0, 0.012, pixel, time) * spread;
    light += star_layer(dir, 120.0, 0.12 + 0.6 * band * (1.0 - 0.7 * dust), 0.005, pixel, time) * spread;
    // Through more air toward the horizon, and none under it.
    return light * exp(-0.22 * air_mass(dir.y)) * smoothstep(0.0, 0.04, dir.y);
}

// The moon's face along `dir`: rgb = how bright it is (its seas darker), a = how much of the pixel it fills.
fn moon_face(dir: vec3<f32>, to_moon: vec3<f32>, phase: f32, radius: f32, pixel: f32) -> vec4<f32> {
    let right = normalize(cross(to_moon, vec3<f32>(1.0e-4, 1.0, 0.0)));
    let up = cross(right, to_moon);
    let p = vec2<f32>(dot(dir, right), dot(dir, up)) / radius;
    let r = length(p);
    let soft = pixel / radius;
    let fill = (1.0 - smoothstep(1.0 - 0.5 * soft, 1.0 + 0.5 * soft, r)) * step(0.0, dot(dir, to_moon));
    if (fill <= 0.0) {
        return vec4<f32>(0.0);
    }
    let q = p / max(r, 1.0);
    let z = sqrt(max(1.0 - dot(q, q), 0.0));
    // The sun goes round it: behind it when new, behind the eye when full.
    let turn = phase * 6.2831853;
    let lit = smoothstep(0.0, 0.1 + soft, q.x * sin(turn) - z * cos(turn));
    // Its seas, mostly on the left and above, as from the north; and a finer mottling.
    var sea = 0.0;
    sea = max(sea, 1.0 - smoothstep(0.20, 0.42, length((q - vec2<f32>(-0.32, 0.42)) * vec2<f32>(0.9, 1.0))));
    sea = max(sea, 1.0 - smoothstep(0.24, 0.55, length((q - vec2<f32>(-0.58, 0.02)) * vec2<f32>(1.3, 0.8))));
    sea = max(sea, 1.0 - smoothstep(0.12, 0.27, length(q - vec2<f32>(0.22, 0.40))));
    sea = max(sea, 1.0 - smoothstep(0.14, 0.32, length(q - vec2<f32>(0.42, 0.12))));
    sea = max(sea, 1.0 - smoothstep(0.08, 0.20, length(q - vec2<f32>(0.76, 0.24))));
    sea = max(sea, 0.8 - smoothstep(0.10, 0.35, length(q - vec2<f32>(-0.22, -0.34))));
    let mottle = cloud_field(q * 5.0 + 9.0, 4);
    let ground = (1.0 - 0.5 * clamp(sea + 0.5 * (mottle - 0.5), 0.0, 1.0)) * (0.8 + 0.4 * mottle);
    // The dark part by the Earth's light: hardly.
    return vec4<f32>(vec3<f32>(ground * (lit + 0.004)), fill);
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // The pixel's line of sight: the direction the view-projection puts at this x and y, turned to look
    // the way the camera does. Solved from its rows, x, y and w, without their translation. Not from
    // the camera to the far plane: a mirror's capture is drawn through an oblique near plane
    // (`planar::oblique_projection`), under which the far plane is somewhere else altogether — the
    // capture's sky came out as the ground's colour, and the water that reflected by it dark and flat.
    // Nor, as until 2026-12-25, through two points of the line by `inv_view_proj`: they lie centimetres
    // before a camera which may be a kilometre from the origin, and in 32 bits the sky then stood a
    // pixel or two aside, by another amount under each frame's jitter — it shook
    // (`the_sky_stands_still_far_from_the_origin`).
    let m = scene.view_proj;
    let right = vec3<f32>(m[0].x, m[1].x, m[2].x);
    let up = vec3<f32>(m[0].y, m[1].y, m[2].y);
    let depth = vec3<f32>(m[0].w, m[1].w, m[2].w);
    var dir = normalize(in.ndc.x * cross(up, depth) + in.ndc.y * cross(depth, right) + cross(right, up));
    if (dot(dir, scene.camera_forward.xyz) < 0.0) {
        dir = -dir;
    }
    var colour = scene_environment(
        dir, 0.0, scene.sky_zenith, scene.sky_horizon.rgb, scene.sky_ground.rgb, scene.environment_preset,
        scene.environment_preset_b, scene.environment_blend_t, scene.sun_direction,
    );
    // The disc: half a degree across, its edge a little soft, in the sun's own colour (which the game
    // sets, reddened as it likes) and bright enough to bloom. Not under the horizon.
    let to_sun = normalize(-scene.sun_direction.xyz);
    let toward = dot(dir, to_sun);
    let risen = scene.sun_direction.w * smoothstep(-0.01, 0.01, dir.y);
    // A pixel's width in radians. (Out of the branches: a derivative.)
    let pixel = max(length(dpdx(dir)), length(dpdy(dir)));
    var night = vec3<f32>(0.0);
    if (scene.night.x > 0.0) {
        // Out as the sun goes down; the moon does not put them out.
        let dark = select(1.0 - smoothstep(-0.2, -0.05, to_sun.y) * scene.sun_direction.w, 1.0, scene.night.y > 0.0);
        if (dark > 0.0) {
            night = stars(dir, pixel, scene.cascade_params.z) * scene.night.x * dark;
        }
    }
    if (scene.night.y > 0.0) {
        let moon = moon_face(dir, to_sun, scene.night.y - 1.0, scene.night.z, pixel);
        let face = scene.sun_color.rgb * (scene.sun_color.w * scene.night.w * 4.0);
        // (The stars behind it are hidden by its dark part too.)
        night = mix(night, moon.rgb * face, moon.a * risen);
    } else {
        night += scene.sun_color.rgb * (scene.sun_color.w * smoothstep(0.99990, 0.99996, toward) * risen * 12.0);
    }
    // Flat clouds are in the sky's colour already: what of the night they let through.
    if (scene.sky_horizon.r < 0.0 && scene.sky_horizon.b >= 0.0 && (scene.night.x > 0.0 || scene.night.y > 0.0)) {
        night *= clouded_sky(vec3<f32>(1.0), dir, 0.0, scene.sky_horizon.g, scene.sky_horizon.b, to_sun, vec3<f32>(0.0), vec3<f32>(0.0)).r;
    }
    colour += night;
#ifdef CLOUD_CUBES
    // (Over the disc: a cloud before the sun hides it.)
    colour = clouds_over(colour, dir, 0.0, t_clouds, s_clouds, scene.cloud_moved, scene.cloud_state, scene.sky_zenith.a,
        vec2<f32>(scene.sky_horizon.w, scene.sky_ground.w));
#else
    colour += flat_lightning(dir, scene.sky_horizon, scene.sky_ground.w);
#endif
    return vec4<f32>(colour, 1.0);
}
