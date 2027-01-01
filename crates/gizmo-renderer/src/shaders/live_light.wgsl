// What the surfaces a live irradiance volume's probes see send back (`gizmo_renderer::live_irradiance`), lit by
// the frame's own sun, lights and sky: a probe a row, a surface a texel. The groups are the deferred lighting
// pass's but for the G-buffer, whose place the surfaces take.

#import gizmo::common::{SceneUniforms, LightData, clouds_over, cloud_shadow, light_falloff, compute_direct_lighting, compute_sphere_lighting, compute_tube_lighting, compute_rect_lighting, rotate_by_quat, spot_cone, spot_cookie_uv, scene_environment, local_shadow_layer, local_shadow_visibility, light_source_radius, receiver_axes}
#import gizmo::irradiance::{gi_sample}
#import gizmo::reflection_probes::{environment_irradiance, indoors}

@group(0) @binding(0) var<uniform> scene: SceneUniforms;
@group(0) @binding(4) var s_clouds: sampler;
@group(0) @binding(5) var t_clouds: texture_cube_array<f32>;

@group(1) @binding(1) var s_shadow: sampler_comparison;
@group(1) @binding(2) var t_local_shadow: texture_depth_2d_array;
@group(1) @binding(3) var t_cookie: texture_2d_array<f32>;
@group(1) @binding(4) var s_cookie: sampler;

struct Row {
    place: vec4<f32>,
    probe: vec4<f32>,
    ambient: vec4<f32>,
    spare: vec4<f32>,
};

struct Sun {
    // World to the sun's map.
    view_proj: mat4x4<f32>,
    // x = 1 while there is a map, y = a texel's width in metres.
    params: vec4<f32>,
};

@group(2) @binding(0) var<storage, read> surfaces: array<vec4<u32>>;
@group(2) @binding(1) var<storage, read> rows: array<Row>;
@group(2) @binding(2) var t_sun: texture_depth_2d;
@group(2) @binding(3) var<uniform> sun: Sun;

const FACE: u32 = 16u;
const TEXELS: u32 = 1536u;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    var pos = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4<f32>(pos[vi], 0.0, 1.0);
}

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

fn from_octahedral(p: vec2<f32>) -> vec3<f32> {
    var n = vec3<f32>(p, 1.0 - abs(p.x) - abs(p.y));
    let t = max(-n.z, 0.0);
    n = vec3<f32>(n.xy + select(vec2<f32>(t), vec2<f32>(-t), n.xy >= vec2<f32>(0.0)), n.z);
    return normalize(n);
}

// How much of the sun reaches a place: the volume's own map, which holds what is out of the camera's sight as
// its cascades do not. Lit past its edge.
fn sun_reaches(world_pos: vec3<f32>, n: vec3<f32>, to_sun: vec3<f32>) -> f32 {
    if (sun.params.x < 0.5) {
        return 1.0;
    }
    // A texel and a half off the surface, and as far again towards the sun where it grazes.
    let off = world_pos + (n + to_sun) * (1.5 * sun.params.y);
    let clip = sun.view_proj * vec4<f32>(off, 1.0);
    let uv = vec2<f32>(clip.x * 0.5 + 0.5, 0.5 - clip.y * 0.5);
    if (any(uv <= vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0)) || clip.z <= 0.0 || clip.z >= 1.0) {
        return 1.0;
    }
    return textureSampleCompareLevel(t_sun, s_shadow, uv, clip.z);
}

// The frame's lights on a matte surface: `deferred_lighting.wgsl`'s `local_lighting` without what depends on
// where it is seen from. Over every light and not a cluster's, which are of what the camera sees.
fn lamps(world_pos: vec3<f32>, N: vec3<f32>, albedo: vec3<f32>, shadowed: bool) -> vec3<f32> {
    var total = vec3<f32>(0.0);
    let none = vec3<f32>(0.0);
    let axes = receiver_axes(none, none, N);
    for (var i = 0u; i < scene.num_lights; i++) {
        let light = scene.lights[i];
        let kind = u32(light.params.y);
        let to_light = light.position.xyz - world_pos;
        var L = normalize(-light.direction.xyz);
        var atten = 1.0;
        var window = 1.0;
        var colour = light.color.rgb;
        if (kind != 2u) {
            L = normalize(to_light);
            let falloff = light_falloff(length(to_light), light.color.a);
            atten = falloff.x;
            window = falloff.y;
            if (kind == 3u) {
                if (dot(-L, rotate_by_quat(light.direction, vec3<f32>(0.0, 0.0, -1.0))) <= 0.0) {
                    window = 0.0;
                }
                atten = window;
            } else if (kind == 1u) {
                atten *= spot_cone(light, -L);
            }
            if (atten <= 0.0) {
                continue;
            }
            if (kind == 1u && light.params.w > 0.0) {
                colour *= textureSampleLevel(t_cookie, s_cookie, spot_cookie_uv(light, world_pos), i32(light.params.w) - 1, 0.0).rgb;
            }
            let layer = local_shadow_layer(scene.light_shadows[i / 4u][i % 4u], -to_light);
            if (shadowed && layer >= 0) {
                let lit = local_shadow_visibility(
                    t_local_shadow, s_shadow, scene.local_shadow_layers[layer], layer, world_pos, N, axes, to_light,
                    scene.shadow_bias.xy, light_source_radius(light),
                );
                atten *= lit;
                window *= lit;
            }
        }
        let strength = light.position.w;
        if (kind == 3u) {
            total += compute_rect_lighting(N, N, to_light, light.direction, light.params.z, light.params.w, albedo, 1.0, 0.0, none, colour, strength, window);
        } else if (kind == 0u && light.params.w > 0.0) {
            total += compute_tube_lighting(N, N, to_light, light.direction.xyz, light.params.w, light.params.z, albedo, 1.0, 0.0, none, colour, strength, atten);
        } else if (kind != 2u && light.params.z > 0.0) {
            total += compute_sphere_lighting(N, N, to_light, light.params.z, albedo, 1.0, 0.0, none, colour, strength, atten);
        } else {
            total += compute_direct_lighting(N, N, L, albedo, 1.0, 0.0, none, colour, strength, atten);
        }
    }
    return total;
}

@fragment
fn fs_main(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let k = u32(at.x);
    let row = rows[u32(at.y)];
    let s = surfaces[u32(row.place.w) * TEXELS + k];
    let back = f32((s.x >> 24u) & 127u) / 127.0;
    let near = unpack2x16float(s.z);
    if (near.x <= 0.0) {
        return vec4<f32>(0.0, 0.0, 0.0, back);
    }
    let albedo = vec3<f32>(vec3<u32>(s.x, s.x >> 8u, s.x >> 16u) & vec3<u32>(255u)) / 255.0;
    let N = from_octahedral(unpack2x16snorm(s.y));
    let shadowed = (s.x & 0x80000000u) == 0u;
    let texel = k % (FACE * FACE);
    let uv = (vec2<f32>(vec2<u32>(texel % FACE, texel / FACE)) + 0.5) / f32(FACE);
    let world_pos = row.place.xyz + face_dir(k / (FACE * FACE), uv) * near.x;

    var light = vec3<f32>(near.y, unpack2x16float(s.w));
    if (any(albedo > vec3<f32>(0.0))) {
        // The sky, as the lighting pass takes it.
        let sky = clouds_over(
            scene_environment(
                N, 1.0, scene.sky_zenith, scene.sky_horizon.rgb, scene.sky_ground.rgb, scene.environment_preset,
                scene.environment_preset_b, scene.environment_blend_t, scene.sun_direction,
            ),
            N, 1.0, t_clouds, s_clouds, scene.cloud_moved, scene.cloud_state, scene.sky_zenith.a,
            vec2<f32>(scene.sky_horizon.w, scene.sky_ground.w),
        );
        light += albedo * indoors(world_pos, environment_irradiance(N, sky) + vec3<f32>(0.02, 0.02, 0.025));
        // What the other surfaces sent here the last time round: every bounce after the first.
        light += albedo * gi_sample(world_pos, N);
        if (scene.sun_direction.w > 0.5) {
            let to_sun = normalize(-scene.sun_direction.xyz);
            if (dot(N, to_sun) > 0.0) {
                var reaches = 1.0;
                if (shadowed) {
                    reaches = sun_reaches(world_pos, N, to_sun) * cloud_shadow(world_pos, to_sun, t_clouds, s_clouds, scene.cloud_state);
                }
                light += compute_direct_lighting(N, N, to_sun, albedo, 1.0, 0.0, vec3<f32>(0.0), scene.sun_color.rgb, scene.sun_color.w, reaches);
            }
        }
        light += lamps(world_pos, N, albedo, shadowed);
    }
    return vec4<f32>(clamp(light, vec3<f32>(0.0), vec3<f32>(60000.0)), back);
}
