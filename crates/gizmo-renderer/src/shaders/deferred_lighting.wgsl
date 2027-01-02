// Deferred lighting pass — fullscreen triangle.
// Reads G-buffers, reconstructs surface data, computes PBR + CSM shadows → HDR output.
//
// SceneUniforms, LightData, compute_direct_lighting and inverse_mat4 are shared from
// common.wgsl; the anisotropic/clear-coat/env-BRDF lobes from pbr_ext.wgsl. Both are composed
// in by load_shader_composed (naga_oil). Only binding-dependent deferred code lives below: the
// fullscreen pass, the procedural environment/IBL and contact shadows. The shadow lookups — the
// sun's and the local lights' — are common.wgsl's, handed the textures, so the forward shader takes
// the same ones.
#import gizmo::common::{SceneUniforms, clouds_over, cloud_shadow, LightData, dielectric_f0, light_falloff, compute_direct_lighting, compute_sphere_lighting, compute_tube_lighting, compute_rect_lighting, rotate_by_quat, spot_cone, spot_cookie_uv, light_contact_length, gizmo_cluster_index, scene_environment, apply_fog, local_shadow_layer, local_shadow_visibility, light_source_radius, receiver_axes, sun_shadow_visibility, shadow_distance_fade, BAKED_SUN_SHARE, is_baked_surface, ReceiverAxes, unpack_tint_hue, unpack_relief_sun}
#import gizmo::fog::height_fog
#import gizmo::surface::{WATER_F0}
#import gizmo::pbr_ext::{approximate_env_brdf, compute_direct_lighting_anisotropic, subsurface_ambient, anisotropic_reflection, coat_env_attenuation, coat_env_specular, layer_clear_coat, subsurface_light}

// Irradiance volumes: group 3. See `irradiance.wgsl` and `gizmo_renderer::irradiance`.
#import gizmo::irradiance::{gi_sample, gi_room}
#import gizmo::reflection_probes::{probe_environment, environment_irradiance, indoors}

@group(0) @binding(0) var<uniform> scene: SceneUniforms;
// The clouds (`gizmo_renderer::clouds`), and the sampler they are read with.
@group(0) @binding(4) var s_clouds: sampler;
@group(0) @binding(5) var t_clouds: texture_cube_array<f32>;


// Clustered light lists (gizmo-renderer/src/clustered.rs). On the GLOBAL group because the web
// forward pipeline has no fifth bind group to spare — see `pipeline::layouts`.
@group(0) @binding(1)
var<storage, read> cluster_table: array<vec2<u32>>;
@group(0) @binding(2)
var<storage, read> cluster_light_indices: array<u32>;
@group(1) @binding(0) var t_shadow: texture_depth_2d_array;
@group(1) @binding(1) var s_shadow: sampler_comparison;
// The local lights' shadows (`gizmo_renderer::local_shadows`), a layer or six a light.
@group(1) @binding(2) var t_local_shadow: texture_depth_2d_array;
// Light cookies (`gizmo_renderer::cookies`): a spot's params.w = layer + 1.
@group(1) @binding(3) var t_cookie: texture_2d_array<f32>;
@group(1) @binding(4) var s_cookie: sampler;

@group(2) @binding(0) var t_albedo_metallic:  texture_2d<f32>;
@group(2) @binding(1) var t_normal_roughness: texture_2d<f32>;
@group(2) @binding(2) var t_position_rel_camera:   texture_2d<f32>;
@group(2) @binding(3) var s_gbuf: sampler;
@group(2) @binding(4) var t_world_tangent:    texture_2d<f32>;
@group(2) @binding(5) var t_emissive_gbuf:    texture_2d<f32>;
// RT4: the motion vector in `xy`, and in `zw` the specular tint's hue (see `gbuffer.wgsl`).
@group(2) @binding(6) var t_velocity_gbuf:    texture_2d<f32>;
// The frame's depth (`Renderer::depth_texture_view`), for the contact-shadow march: f32 where the
// G-buffer's position is f16 — a millimetre at a metre from the camera, 4 mm at 5 m, as coarse as
// the things the march is there to find.
@group(2) @binding(7) var t_depth: texture_depth_2d;
// `ssao_blur.wgsl`'s, at half resolution: the point (camera-relative) in `xyz`, its ambient occlusion in `w`,
// below zero where nothing was drawn. And its strength in `x`: 0 where there is none, and it is not read.
@group(2) @binding(8) var t_ao: texture_2d<f32>;
@group(2) @binding(9) var<uniform> ao_params: vec4<f32>;

// Reflection probes: `gizmo::reflection_probes` (group 3 here, after the irradiance volume's two
// bindings — `REFLECTION_GROUP` is set to 3 for this shader).

// Fullscreen triangle — no vertex buffer needed.
@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    );
    return vec4<f32>(pos[vi], 0.0, 1.0);
}

fn select_cascade(view_depth: f32) -> u32 {
    if (view_depth < scene.cascade_splits.x) { return 0u; }
    if (view_depth < scene.cascade_splits.y) { return 1u; }
    if (view_depth < scene.cascade_splits.z) { return 2u; }
    return 3u;
}

// What lights and is reflected by a surface: `scene_environment` along `dir`, as in `shader.wgsl`.
fn get_procedural_environment(dir: vec3<f32>, roughness: f32) -> vec3<f32> {
    let sky = scene_environment(
        dir, roughness, scene.sky_zenith, scene.sky_horizon.rgb, scene.sky_ground.rgb, scene.environment_preset,
        scene.environment_preset_b, scene.environment_blend_t, scene.sun_direction,
    );
    return clouds_over(sky, dir, roughness, t_clouds, s_clouds, scene.cloud_moved, scene.cloud_state, scene.sky_zenith.a,
        vec2<f32>(scene.sky_horizon.w, scene.sky_ground.w));
}

// The anisotropic GGX, clear-coat and env-BRDF lobes now live in gizmo::pbr_ext (imported at
// the top). inverse_mat4 / compute_direct_lighting come from gizmo::common. Only the
// binding-dependent procedural environment and contact shadows remain deferred-local.

// The point the depth buffer holds at `pixel`, camera-relative, or w = 0 where nothing was drawn or
// `pixel` is off the frame (a load there returns whatever the driver likes).
fn depth_point(pixel: vec2<i32>, dims: vec2<f32>) -> vec4<f32> {
    if (any(pixel < vec2<i32>(0)) || any(vec2<f32>(pixel) >= dims)) {
        return vec4<f32>(0.0);
    }
    let d = textureLoad(t_depth, pixel, 0);
    if (d >= 1.0) {
        return vec4<f32>(0.0);
    }
    let uv = (vec2<f32>(pixel) + 0.5) / dims;
    let h = scene.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    return vec4<f32>(h.xyz / h.w - scene.camera_pos.xyz, 1.0);
}

// **Contact shadows**: a short march from the surface toward the sun, `length` metres
// (`cluster_depth.z`; 0 = off), in screen space and against the depth buffer. Where the march
// crosses into a pixel and where it leaves it, it is compared with the surface the depth buffer holds
// there: if that surface is nearer the camera than the march — by more than the receiver's own
// surface runs across a pixel, and by less than a `thickness` that would mean an unrelated object far
// in front — something small sits between this pixel and the sun. That is what the shadow map misses:
// anything shorter than its bias or finer than its texels. Leaving the frame, or crossing sky, sees
// nothing.
//
// Pixel by pixel, at the crossings: a pixel holds one depth, and the march is lowest over it where it
// enters (or nearest it, where it leaves), so that is where a thin thing is found. Sampled at a
// pixel's width apart the march had already risen 2.9 mm by its first sample under a 15° sun at a
// centimetre a pixel, and a 2 mm step cast nothing. The first `CONTACT_CROSSINGS` pixels are crossed
// so; a march longer than that on screen goes on in `CONTACT_STRIDES` even strides, where it is high
// enough above the receiver that only something as tall as a pixel is wide can stop it.
//
// Everything is read from the depth buffer, the receiver's own point included. The march read the
// f16 G-buffer, started a centimetre off the surface and wanted a 5 mm gap, in steps of a sixteenth
// of its length: nothing under about 2 cm cast a contact shadow.
const CONTACT_CROSSINGS: i32 = 32;
const CONTACT_STRIDES: i32 = 16;

fn contact_shadow(pixel: vec2<i32>, l: vec3<f32>, reach: f32) -> f32 {
    var length = reach;
    if (length <= 0.0) {
        return 1.0;
    }
    let dims = vec2<f32>(textureDimensions(t_depth));
    let fwd = scene.camera_forward.xyz;
    let here = depth_point(pixel, dims);
    if (here.w == 0.0) {
        return 1.0;
    }
    let z0 = dot(here.xyz, fwd);
    // How far the receiver's depth runs across a pixel: the smaller side of each axis, so an edge
    // beside this pixel does not count as its slope. Inside a pixel the march is at most half a pixel
    // from its centre each way, where its own surface is that much nearer.
    var slope = 0.0;
    for (var axis = 0; axis < 2; axis = axis + 1) {
        let o = select(vec2<i32>(0, 1), vec2<i32>(1, 0), axis == 0);
        let a = depth_point(pixel + o, dims);
        let b = depth_point(pixel - o, dims);
        var run = 1e9;
        if (a.w > 0.0) {
            run = min(run, abs(dot(a.xyz, fwd) - z0));
        }
        if (b.w > 0.0) {
            run = min(run, abs(dot(b.xyz, fwd) - z0));
        }
        if (run < 1e8) {
            slope += run;
        }
    }
    let tolerance = slope + 1e-4 * z0;
    let thickness = max(length * 0.5, 0.05);
    let world = here.xyz + scene.camera_pos.xyz;
    let start = scene.view_proj * vec4<f32>(world, 1.0);
    var end = scene.view_proj * vec4<f32>(world + l * length, 1.0);
    // A march toward the camera's plane stops short of it.
    let w_min = max(start.w * 0.05, 1e-3);
    if (end.w < w_min) {
        length *= (start.w - w_min) / max(start.w - end.w, 1e-6);
        end = scene.view_proj * vec4<f32>(world + l * length, 1.0);
    }
    // Screen positions in pixels (a pixel's centre at +0.5), and the march as s ∈ [0, 1] along them.
    let from_px = vec2<f32>(start.x / start.w * 0.5 + 0.5, 0.5 - start.y / start.w * 0.5) * dims;
    let to_px = vec2<f32>(end.x / end.w * 0.5 + 0.5, 0.5 - end.y / end.w * 0.5) * dims;
    let span = to_px - from_px;
    // Screen s to the march's own t: 1/w runs linearly across the screen.
    let w_s = start.w;
    let w_e = end.w;

    // Amanatides–Woo across the pixels the march crosses, from this pixel's centre.
    let dir = sign(span);
    let inv = vec2<f32>(
        select(1e9, 1.0 / abs(span.x), abs(span.x) > 1e-6),
        select(1e9, 1.0 / abs(span.y), abs(span.y) > 1e-6),
    );
    var cell = pixel;
    var next = inv * 0.5; // a pixel's centre is half a pixel from each side
    var s_in = 0.0;
    for (var n = 0; n < CONTACT_CROSSINGS; n = n + 1) {
        if (next.x < next.y) {
            s_in = next.x;
            cell.x += i32(dir.x);
            next.x += inv.x;
        } else {
            s_in = next.y;
            cell.y += i32(dir.y);
            next.y += inv.y;
        }
        if (s_in >= 1.0) {
            return 1.0;
        }
        if (any(cell < vec2<i32>(0)) || any(vec2<f32>(cell) >= dims)) {
            return 1.0;
        }
        let s_out = min(min(next.x, next.y), 1.0);
        let stored = depth_point(cell, dims);
        if (stored.w == 0.0) {
            continue; // sky
        }
        let t_in = s_in * w_s / ((1.0 - s_in) * w_e + s_in * w_s);
        let t_out = s_out * w_s / ((1.0 - s_out) * w_e + s_out * w_s);
        let ray_depth = max(dot(here.xyz + l * (length * t_in), fwd), dot(here.xyz + l * (length * t_out), fwd));
        let gap = ray_depth - dot(stored.xyz, fwd);
        if (gap > tolerance && gap < thickness) {
            return 0.0;
        }
    }
    // The rest of a march longer than that on screen, in even strides.
    let s_from = s_in;
    for (var k = 1; k <= CONTACT_STRIDES; k = k + 1) {
        let s = s_from + (1.0 - s_from) * f32(k) / f32(CONTACT_STRIDES);
        let at_px = from_px + span * s;
        let at = vec2<i32>(floor(at_px));
        if (any(at < vec2<i32>(0)) || any(vec2<f32>(at) >= dims)) {
            return 1.0;
        }
        let stored = depth_point(at, dims);
        if (stored.w == 0.0) {
            continue;
        }
        let t = s * w_s / ((1.0 - s) * w_e + s * w_s);
        let gap = dot(here.xyz + l * (length * t), fwd) - dot(stored.xyz, fwd);
        if (gap > tolerance && gap < thickness) {
            return 0.0;
        }
    }
    return 1.0;
}

fn compute_height_fog(world_pos: vec3<f32>, camera_pos: vec3<f32>) -> vec4<f32> {
    return height_fog(world_pos, camera_pos, scene.fog, scene.fog_shape);
}

// The frame's local lights on a surface — the clustered loop the lit path shades with, taken out so that the
// water on a baked-lit surface (its branch above) is lit by the same lights, the same way. Only the lights
// before `light_limit` in the frame's array: a baked-lit surface takes direct light from the first
// `scene.unbaked_lights` alone, and every cluster's list is ascending, so the loop stops at the first past it.
fn local_lighting(
    world_pos: vec3<f32>,
    iuv: vec2<i32>,
    N: vec3<f32>,
    V: vec3<f32>,
    T: vec3<f32>,
    B: vec3<f32>,
    albedo: vec3<f32>,
    min_roughness: f32,
    metallic: f32,
    f0: vec3<f32>,
    anisotropy: f32,
    clear_coat: f32,
    coat_roughness: f32,
    subsurface: f32,
    receives_shadows: bool,
    surface_axes: ReceiverAxes,
    light_limit: u32,
) -> vec3<f32> {
    var total = vec3<f32>(0.0);
    let cluster = gizmo_cluster_index(scene.view_proj, scene.camera_pos.xyz, scene.camera_forward.xyz, scene.cluster_dims, scene.cluster_depth, world_pos);
    let cluster_range = cluster_table[cluster];
    for (var ci = 0u; ci < cluster_range.y; ci++) {
        let i = cluster_light_indices[cluster_range.x + ci];
        if (i >= light_limit) {
            break;
        }
        let light      = scene.lights[i];
        let light_type = u32(light.params.y);
        let intensity  = light.position.w;
        var L: vec3<f32>;
        var atten: f32 = 1.0;
        // What of the light reaches the surface from the light's side, whichever face that is: what
        // goes through the surface is weighed by it (`subsurface_light`), as the sun's is.
        var through: f32 = 1.0;
        // The range falloff alone, without the inverse square — what a rectangle light takes.
        var window: f32 = 1.0;
        // A spot's cookie colour (white = none).
        var cookie = vec3<f32>(1.0);

        if (light_type == 2u) {
            L = normalize(-light.direction.xyz);
        } else {
            let to_light = light.position.xyz - world_pos;
            // Every point of its source behind the surface: each of the functions below gives exactly
            // nothing for it, so its shadow and its shape are not worked out. (A coat and what goes through
            // the surface are weighed on their own.)
            if (subsurface <= 0.0 && clear_coat <= 0.0) {
                var reach = light.params.z;
                if (light_type == 3u) {
                    reach = length(light.params.zw);
                } else if (light_type == 0u) {
                    reach += light.params.w * 0.5;
                }
                if (dot(N, to_light) + reach < 0.0) {
                    continue;
                }
            }
            L = normalize(to_light);
            let falloff = light_falloff(length(to_light), light.color.a);
            atten = falloff.x;
            window = falloff.y;

            if (light_type == 3u) {
                // A rectangle lights one side: nothing behind it, for the anisotropic and
                // clear-coat terms below as much as for its own.
                let emit = rotate_by_quat(light.direction, vec3<f32>(0.0, 0.0, -1.0));
                if (dot(-L, emit) <= 0.0) {
                    atten = 0.0;
                    window = 0.0;
                }
            } else if (light_type == 1u) {
                atten *= spot_cone(light, -L);
            }
            // Past its reach, or outside its cone, it gives nothing here: no cookie to read, no shadow to
            // look up. A rectangle is lit by its window alone.
            if (select(atten, window, light_type == 3u) <= 0.0) {
                continue;
            }
            if (light_type == 1u && light.params.w > 0.0) {
                cookie = textureSampleLevel(
                    t_cookie, s_cookie, spot_cookie_uv(light, world_pos), i32(light.params.w) - 1, 0.0
                ).rgb;
            }
            // The light's shadow, if it casts one (`gizmo_renderer::local_shadows`) and lights this
            // point at all. On `window` as well as `atten`: a rectangle light is shaded from the
            // window alone.
            through = atten;
            let shadow_layer = local_shadow_layer(scene.light_shadows[i / 4u][i % 4u], world_pos - light.position.xyz);
            if (receives_shadows && shadow_layer >= 0 && max(atten, window) > 0.0) {
                let lit = local_shadow_visibility(
                    t_local_shadow, s_shadow, scene.local_shadow_layers[shadow_layer], shadow_layer,
                    world_pos, N, surface_axes, light.position.xyz - world_pos, scene.shadow_bias.xy, light_source_radius(light),
                );
                atten *= lit;
                window *= lit;
                if (subsurface > 0.0 && through > 0.0) {
                    // A step toward the light, off the surface's own depth in the map: as for the sun.
                    through *= local_shadow_visibility(
                        t_local_shadow, s_shadow, scene.local_shadow_layers[shadow_layer], shadow_layer,
                        world_pos, L, surface_axes, light.position.xyz - world_pos, scene.shadow_bias.xy, light_source_radius(light),
                    );
                }
            }
        }
        // Contact shadows toward this light (`contact_shadow_length`), as the sun's: what its map's bias
        // and texels lose, and a shadow at all for a light that casts no map. Never past the light: a
        // march beyond it would find what stands behind it.
        let contact = light_contact_length(scene.light_shadows[i / 4u][i % 4u]);
        if (receives_shadows && contact > 0.0 && max(atten, window) > 0.0) {
            var reach = contact;
            if (light_type != 2u) {
                reach = min(contact, length(light.position.xyz - world_pos));
            }
            let lit = contact_shadow(iuv, L, reach);
            atten *= lit;
            window *= lit;
        }

        let light_rgb = light.color.rgb * cookie;
        var light_color_contrib = vec3<f32>(0.0);
        if (light_type == 3u) {
            // A rectangle light.
            light_color_contrib = compute_rect_lighting(
                N, V, light.position.xyz - world_pos, light.direction, light.params.z, light.params.w,
                albedo, min_roughness, metallic, f0, light_rgb, intensity, window
            );
        } else if (anisotropy > 0.0) {
            light_color_contrib = compute_direct_lighting_anisotropic(
                N, V, L, T, B, albedo, min_roughness, metallic, anisotropy, f0,
                light_rgb, intensity, atten
            );
        } else if (light_type == 0u && light.params.w > 0.0) {
            // A tube light.
            light_color_contrib = compute_tube_lighting(
                N, V, light.position.xyz - world_pos, light.direction.xyz, light.params.w, light.params.z,
                albedo, min_roughness, metallic, f0, light_rgb, intensity, atten
            );
        } else if (light_type != 2u && light.params.z > 0.0) {
            // A sphere-sourced point or spot light.
            light_color_contrib = compute_sphere_lighting(
                N, V, light.position.xyz - world_pos, light.params.z, albedo, min_roughness, metallic, f0,
                light_rgb, intensity, atten
            );
        } else {
            light_color_contrib = compute_direct_lighting(
                N, V, L, albedo, min_roughness, metallic, f0,
                light_rgb, intensity, atten
            );
        }

        if (clear_coat > 0.0) {
            light_color_contrib = layer_clear_coat(light_color_contrib, N, V, L, light_rgb, intensity, atten, clear_coat, coat_roughness);
        }
        // What goes through the surface: a lamp behind a sail, a candle in a paper lantern. (A
        // rectangle light as a point at its middle.)
        if (subsurface > 0.0 && through > 0.0) {
            light_color_contrib += subsurface_light(N, V, L, albedo, metallic, subsurface) * light_rgb * intensity * through;
        }

        total += light_color_contrib;
    }
    return total;
}

// One pixel's step along the surface in `axis`'s direction (as `dpdx`/`dpdy` give it), from the
// neighbour on that side or the one on the other — whichever lies more nearly in the plane square to
// `n`, the surface's normal: on a solid's edge, the one on the same face. A neighbour off the image or
// unwritten is not taken; with neither, zero (`receiver_axes` then takes `n`'s plane).
fn surface_step(at: vec2<i32>, axis: vec2<i32>, here: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let size = vec2<i32>(textureDimensions(t_position_rel_camera));
    let ahead = at + axis;
    let behind = at - axis;
    let a = textureLoad(t_position_rel_camera, clamp(ahead, vec2<i32>(0), size - 1), 0);
    let b = textureLoad(t_position_rel_camera, clamp(behind, vec2<i32>(0), size - 1), 0);
    let a_ok = all(ahead >= vec2<i32>(0)) && all(ahead < size) && abs(a.w) >= 0.5;
    let b_ok = all(behind >= vec2<i32>(0)) && all(behind < size) && abs(b.w) >= 0.5;
    let da = a.xyz - here;
    let db = here - b.xyz;
    // (how far each leaves the plane: |cos| of its angle to the normal)
    let off_a = abs(dot(da, n)) / max(length(da) * length(n), 1e-20);
    let off_b = abs(dot(db, n)) / max(length(db) * length(n), 1e-20);
    if (a_ok && (!b_ok || off_a <= off_b)) {
        return da;
    }
    if (b_ok) {
        return db;
    }
    return vec3<f32>(0.0);
}

// How far off this pixel's plane, as a fraction of its camera distance, a texel of the ambient occlusion
// may lie and still be on its surface; and how far from its point. As in `ssao_blur.wgsl`.
const AO_SAME_SURFACE: f32 = 0.05;
const AO_NEARBY: f32 = 0.25;

// How much of the ambient occlusion leaves of the light of `here` (camera-relative), whose surface faces
// `normal`: from the four half-resolution texels around `at_pixel`, bilinearly — but only from those on its
// own surface: a plain bilinear fetch took a near object's occlusion onto the far pixels at its edge.
fn ambient_occlusion(at_pixel: vec2<f32>, here: vec3<f32>, normal: vec3<f32>) -> f32 {
    if (ao_params.x <= 0.0) {
        return 1.0;
    }
    let far = length(here);
    let tolerance = far * AO_SAME_SURFACE;
    let reach = far * AO_NEARBY;
    // Texel `h` holds the AO computed at full-resolution pixel `2h`: this pixel's place among them.
    let at = at_pixel * 0.5 - vec2(0.25);
    let base = vec2<i32>(floor(at));
    let f = at - floor(at);
    let half_last = vec2<i32>(textureDimensions(t_ao)) - vec2<i32>(1);
    var sum = 0.0;
    var weight = 0.0;
    var nearest_ao = 1.0;
    var nearest_gap = 1e30;
    for (var j = 0; j < 4; j++) {
        let o = vec2<i32>(j & 1, j >> 1);
        let h = clamp(base + o, vec2<i32>(0), half_last);
        let p = textureLoad(t_ao, h, 0);
        // (Nothing drawn there: no occlusion.)
        if (p.w < 0.0) {
            continue;
        }
        let apart = length(p.xyz - here);
        if (apart < nearest_gap) {
            nearest_gap = apart;
            nearest_ao = p.w;
        }
        if (abs(dot(p.xyz - here, normal)) <= tolerance && apart <= reach) {
            let w = select(1.0 - f.x, f.x, o.x == 1) * select(1.0 - f.y, f.y, o.y == 1);
            sum += p.w * w;
            weight += w;
        }
    }
    // None of the four on this surface (a sliver thinner than a texel): the closest in space.
    return mix(1.0, select(nearest_ao, sum / weight, weight > 1e-4), ao_params.x);
}

@fragment
fn fs_main(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = frag_coord.xy;
    let iuv = vec2<i32>(i32(uv.x), i32(uv.y));

    let albedo_metallic  = textureLoad(t_albedo_metallic,  iuv, 0);
    let normal_roughness = textureLoad(t_normal_roughness, iuv, 0);
    let pos_sample       = textureLoad(t_position_rel_camera,   iuv, 0);
    let tangent_sample   = textureLoad(t_world_tangent,    iuv, 0);
    // How the surface runs across neighbouring pixels: its geometry's plane, which a local light's
    // soft shadow filters along (`receiver_axes`). From the neighbours on each side, not `dpdx`/`dpdy`:
    // a quad on a solid's edge spans two of its faces, and the plane those made was neither — at a
    // cube's edges under an 80 cm panel, the filter's far taps fell behind it and the cube shadowed
    // itself (`a_solid_lit_by_a_local_light_does_not_shadow_itself`).
    let pos_dx = surface_step(iuv, vec2<i32>(1, 0), pos_sample.xyz, normal_roughness.xyz);
    let pos_dy = surface_step(iuv, vec2<i32>(0, 1), pos_sample.xyz, normal_roughness.xyz);

    // Unwritten pixels (skipped geometry, unlit objects): the background — the camera's, or the
    // one default every path draws (`frame_uniforms::DEFAULT_BACKGROUND`) — rather than whatever the
    // G-buffer happened to still hold from the previous frame.
    // (RT2's `.w` is negative where the fog of war leaves a surface alone: `common.wgsl`'s `fog_exempt`)
    if (abs(pos_sample.w) < 0.5) {
        return vec4<f32>(scene.clear_color, 1.0);
    }
    // The HDR target's alpha is how much the fog of war darkens this pixel (`fog_of_war`, in the composite):
    // 1, or 0 where it leaves the surface alone. What draws over it later blends its own in.
    let fog_weight = select(1.0, 0.0, pos_sample.w < 0.0);

    // A baked-lit surface (`gbuffer.wgsl`'s `fs_baked`): finished as `baked_lit.wgsl` draws it — its
    // baked light (RT3) times its base (RT0), the sun's share of that darkened by the sun's shadow,
    // plus what no shadow touches (RT5) — and fogged. Of the frame's lights only those its bake does not
    // hold reach it (below), and the rain's reflections. The shadow is baked-lit's own: the cascades, faded at the end of their
    // range, no contact shadows.
    if (is_baked_surface(pos_sample.w)) {
        let baked_pos = pos_sample.xyz + scene.camera_pos.xyz;
        let baked_n = normalize(normal_roughness.xyz);
        let rest = textureLoad(t_emissive_gbuf, iuv, 0);
        var vis = 1.0;
        let baked_depth = dot(baked_pos - scene.camera_pos.xyz, scene.camera_forward.xyz);
        let baked_fade = shadow_distance_fade(baked_depth, scene.cascade_splits.w);
        // RT5's alpha is negative under `MeshRenderer::receives_shadows == false`.
        if (rest.w >= 0.0 && scene.sun_direction.w > 0.5 && baked_fade > 0.0) {
            let ci = select_cascade(baked_depth);
            vis = mix(
                1.0,
                sun_shadow_visibility(
                    t_shadow, s_shadow, scene.light_view_proj[ci], i32(ci), scene.cascade_params.y, baked_pos, baked_n,
                    receiver_axes(pos_dx, pos_dy, baked_n), normalize(-scene.sun_direction.xyz), scene.shadow_bias.xy,
                    scene.camera_forward.w,
                ),
                baked_fade,
            );
        }
        let lit = tangent_sample.rgb * (1.0 - BAKED_SUN_SHARE + BAKED_SUN_SHARE * vis);
        var colour = lit * albedo_metallic.rgb + rest.rgb;
        // The rain on it (RT3's `w`, `fs_baked`'s): the water reflects the sun and the frame's lights, which
        // no bake holds — a reflection depends on where it is seen from. Its roughness is RT1's, the water's.
        let water = tangent_sample.w;
        if (water > 0.0) {
            let V = normalize(scene.camera_pos.xyz - baked_pos);
            let rough = max(abs(normal_roughness.w), 0.05);
            let f0w = vec3<f32>(WATER_F0);
            var glints = vec3<f32>(0.0);
            if (scene.sun_direction.w > 0.5) {
                glints += compute_direct_lighting(
                    baked_n, V, normalize(-scene.sun_direction.xyz), vec3<f32>(0.0), rough, 0.0, f0w,
                    scene.sun_color.rgb, scene.sun_color.w, vis,
                );
            }
            glints += local_lighting(
                baked_pos, iuv, baked_n, V, baked_n, baked_n, vec3<f32>(0.0), rough, 0.0, f0w, 0.0, 0.0, 0.08, 0.0,
                rest.w >= 0.0, receiver_axes(pos_dx, pos_dy, baked_n), 0xffffffffu,
            );
            colour += glints * water;
        }
        // The lights its bake does not hold (not `in_bake`, the first `unbaked_lights`) light it as they
        // light any surface: a car's headlights on a baked street. Its roughness is RT1's, its reflectance
        // RT5's alpha (as `fs_baked` writes them).
        if (scene.unbaked_lights > 0u) {
            let V = normalize(scene.camera_pos.xyz - baked_pos);
            colour += local_lighting(
                baked_pos, iuv, baked_n, V, baked_n, baked_n, albedo_metallic.rgb, max(abs(normal_roughness.w), 0.05), 0.0,
                vec3<f32>(abs(rest.w)), 0.0, 0.0, 0.08, 0.0, rest.w >= 0.0, receiver_axes(pos_dx, pos_dy, baked_n), scene.unbaked_lights,
            );
        }
        let fog = compute_height_fog(baked_pos, scene.camera_pos.xyz);
        return vec4<f32>(apply_fog(colour, fog), fog_weight);
    }

    let albedo    = albedo_metallic.rgb;
    let metallic  = albedo_metallic.a;
    let N         = normalize(normal_roughness.xyz);
    // Negative: the surface has a lightmap (`gbuffer.wgsl`), whose light is already in RT5 — no
    // ambient and no irradiance volume for it here.
    let lightmapped = normal_roughness.a < 0.0;
    let roughness = abs(normal_roughness.a);
    // G-buffer position is camera-relative (see gbuffer.wgsl); put it back in world space.
    let world_pos = pos_sample.xyz + scene.camera_pos.xyz;

    let min_roughness = max(roughness, 0.05);
    let dielectric    = textureLoad(t_emissive_gbuf, iuv, 0).w;
    // `Material::specular_tint`: the hue from RT4, green put back from a luminance of 1; RT5's F0
    // carries the luminance.
    let packed_hue    = textureLoad(t_velocity_gbuf, iuv, 0).zw;
    let hue_rb        = unpack_tint_hue(packed_hue);
    let tint          = vec3<f32>(hue_rb.x, max((1.0 - 0.2126 * hue_rb.x - 0.0722 * hue_rb.y) / 0.7152, 0.0), hue_rb.y);
    let f0            = mix(min(vec3<f32>(dielectric_f0(dielectric)) * tint, vec3<f32>(1.0)), albedo, metallic);

    var raw_tangent = tangent_sample.xyz;
    if (length(raw_tangent) < 0.001) {
        if (abs(N.x) > 0.9) {
            raw_tangent = cross(vec3<f32>(0.0, 1.0, 0.0), N);
        } else {
            raw_tangent = cross(vec3<f32>(1.0, 0.0, 0.0), N);
        }
    }
    let T = normalize(raw_tangent);
    let bitangent_sign = select(-1.0, 1.0, tangent_sample.w >= 0.0); // handedness only; never 0 (a null tangent.w would zero the bitangent)
    // See `gbuffer.wgsl`: 1 + 32 x coat steps + roughness steps.
    let coat_packed = max(round(abs(tangent_sample.w)) - 1.0, 0.0);
    let clear_coat = floor(coat_packed / 32.0) / 31.0;
    let coat_roughness = 0.08 + 0.92 * (coat_packed - 32.0 * floor(coat_packed / 32.0)) / 31.0;

    let B = normalize(cross(N, T) * bitangent_sign);

    let w_val = abs(pos_sample.w);
    let subsurface = floor(w_val) / 100.0;
    let anisotropy = clamp((w_val - floor(w_val) - 0.5) / 0.49, 0.0, 1.0);

    // --- Physically Based IBL (Procedural HDR Environment Maps) ---
    let V = normalize(scene.camera_pos.xyz - world_pos);
    let NdV = max(dot(N, V), 0.001);
    
    // 1. Diffuse IBL (Irradiance)
    let ambient_base = vec3<f32>(0.02, 0.02, 0.025);
    let irradiance = indoors(world_pos, environment_irradiance(N, get_procedural_environment(N, 1.0)) + ambient_base);
    let room = gi_room(world_pos, N);
    var ambient = select(albedo * irradiance * (1.0 - metallic) * (1.0 - room), vec3<f32>(0.0), lightmapped);
    if (subsurface > 0.0) {
        ambient = subsurface_ambient(ambient, subsurface, albedo);
    }
    
    // 2. Specular IBL (Pre-filtered Environment Map with Anisotropic Stretch)
    var R = reflect(-V, N);
    if (anisotropy > 0.0) {
        R = anisotropic_reflection(R, N, T, anisotropy, roughness);
    }
    let R_rough = normalize(mix(R, N, roughness)); 
    // Probes are prefiltered by roughness already, so they take the mirror direction and a mip;
    // the procedural sky takes the bent ray, as it always has.
    let specular_env = probe_environment(R, world_pos, roughness, indoors(world_pos, get_procedural_environment(R_rough, roughness)));
    
    // 3. Environment BRDF (Lazarov Analytical Split-Sum LUT approximation)
    let env_brdf_lut = approximate_env_brdf(NdV, roughness);
    var specular_ibl = specular_env * (f0 * env_brdf_lut.x + env_brdf_lut.y);

    // --- 4. Clear Coat Specular & Attenuation IBL ---
    if (clear_coat > 0.0) {
        let coat_atten_env = coat_env_attenuation(NdV, clear_coat);

        ambient = ambient * coat_atten_env;
        specular_ibl = specular_ibl * coat_atten_env;

        let R_coat = normalize(mix(reflect(-V, N), N, coat_roughness));
        // The coat is a second, nearly smooth layer: it reflects the probes too, at its own roughness.
        let specular_env_coat = probe_environment(reflect(-V, N), world_pos, coat_roughness, indoors(world_pos, get_procedural_environment(R_coat, coat_roughness)));
        specular_ibl += coat_env_specular(specular_env_coat, NdV, coat_roughness) * clear_coat;
    }

    // How the surface runs across neighbouring pixels — its geometry's plane, which the soft shadows
    // filter along (`receiver_axes`).
    let surface_axes = receiver_axes(pos_dx, pos_dy, N);

    // --- The sun's shadow: `sun_shadow_visibility` in `common.wgsl`, as the forward shader takes it.
    var shadow_visibility = 1.0;
    let view_depth = dot(world_pos - scene.camera_pos.xyz, scene.camera_forward.xyz);
    // cascade_splits.w = far edge of the last cascade = the whole covered range.
    let shadow_fade = shadow_distance_fade(view_depth, scene.cascade_splits.w);
    if (scene.sun_direction.w > 0.5 && shadow_fade > 0.0) {
        let ci = select_cascade(view_depth);
        // Walked back to "lit" over the last stretch of the covered range, so the end of the shadow
        // maps is a gradient rather than a line.
        shadow_visibility = mix(
            1.0,
            sun_shadow_visibility(
                t_shadow, s_shadow, scene.light_view_proj[ci], i32(ci), scene.cascade_params.y, world_pos, N,
                surface_axes, normalize(-scene.sun_direction.xyz), scene.shadow_bias.xy, scene.camera_forward.w,
            ),
            shadow_fade,
        );
    }
    if (scene.sun_direction.w > 0.5 && shadow_visibility > 0.0) {
        shadow_visibility = min(shadow_visibility, contact_shadow(iuv, normalize(-scene.sun_direction.xyz), scene.cluster_depth.z));
    }
    // What the surface's own height map keeps off it (`Surface::sun_shade`).
    shadow_visibility *= unpack_relief_sun(packed_hue);
    // The clouds' shadow, over the cascades' and past where they end.
    let cloud_light = select(1.0, cloud_shadow(world_pos, normalize(-scene.sun_direction.xyz), t_clouds, s_clouds, scene.cloud_state), scene.sun_direction.w > 0.5);
    shadow_visibility *= cloud_light;
    // `MeshRenderer::receives_shadows == false` (RT5's alpha is negative): no shadow falls here —
    // not the cascades, not contact shadows, and below, not the point-light cube.
    let receives_shadows = dielectric >= 0.0;
    if (!receives_shadows) {
        shadow_visibility = 1.0;
    }

    var total_lighting = vec3<f32>(0.0);

    // --- Directional Sun ---
    if (scene.sun_direction.w > 0.5) {
        let L = normalize(-scene.sun_direction.xyz);
        var sun_light = vec3<f32>(0.0);
        if (anisotropy > 0.0) {
            sun_light = compute_direct_lighting_anisotropic(
                N, V, L, T, B, albedo, min_roughness, metallic, anisotropy, f0,
                scene.sun_color.rgb, scene.sun_color.w, shadow_visibility
            );
        } else {
            sun_light = compute_direct_lighting(
                N, V, L, albedo, min_roughness, metallic, f0,
                scene.sun_color.rgb, scene.sun_color.w, shadow_visibility
            );
        }

        if (clear_coat > 0.0) {
            sun_light = layer_clear_coat(sun_light, N, V, L, scene.sun_color.rgb, scene.sun_color.w, shadow_visibility, clear_coat, coat_roughness);
        }

        if (subsurface > 0.0) {
            // The light that goes through a surface reaches it from the sun's side, whichever face
            // that is: its shadow is looked up a step toward the sun, off the surface's own depth in the
            // map. (Not along the shading normal, as the surface's own light is: where a sheet is
            // edge-on to the sun a normal map turns that to either side texel by texel, and the sheet
            // came out mottled with its own shadow.) Contact shadows are traced from the near side and
            // say nothing of it.
            var through_visibility = 1.0;
            if (receives_shadows && shadow_fade > 0.0) {
                let through_cascade = select_cascade(view_depth);
                through_visibility = mix(
                    1.0,
                    sun_shadow_visibility(
                        t_shadow, s_shadow, scene.light_view_proj[through_cascade], i32(through_cascade), scene.cascade_params.y, world_pos, L,
                        surface_axes, L, scene.shadow_bias.xy, scene.camera_forward.w,
                    ),
                    shadow_fade,
                );
            }
            sun_light += subsurface_light(N, V, L, albedo, metallic, subsurface) * scene.sun_color.rgb * scene.sun_color.w * through_visibility * select(1.0, cloud_light, receives_shadows);
        }

        total_lighting += sun_light;
    }

    // --- Dynamic Lights (clustered) ---
    //
    // Only the lights assigned to THIS fragment's cluster, instead of every light in the frame.
    // `i` still holds the index into `scene.lights`, so everything below — including the
    // point-shadow caster comparison — reads exactly as it did when this looped over all of them.
    total_lighting += local_lighting(
        world_pos, iuv, N, V, T, B, albedo, min_roughness, metallic, f0, anisotropy, clear_coat, coat_roughness, subsurface,
        receives_shadows, surface_axes, 0xffffffffu,
    );

    // Exposure is NOT applied here anymore — it is a single post-process knob applied over
    // the whole composited HDR (deferred + sky + unlit), so it can't compound or skip the
    // sky/unlit forward objects. scene.exposure is left in the uniform for layout stability.
    // Indirect light from the probe grid, if one is uploaded. `gi_sample` returns black when
    // `probe_count == 0`, which is what a renderer with no baked GI binds — so this line costs a
    // branch and nothing else until a scene actually bakes a grid.
    //
    // Added to `ambient` rather than replacing it: the constant ambient term is what a scene
    // without probes relies on, and taking it away would darken every existing scene the moment
    // this shipped. A scene that bakes GI is expected to lower its own ambient.
    // A room's own probes do replace it (`gi_room`), and as it does they leave metal to its reflections.
    let indirect = select(gi_sample(world_pos, N) * albedo * (1.0 - metallic * room), vec3<f32>(0.0), lightmapped);

    // Emitted light: not lit, not clamped, fogged like the surface it leaves.
    let emitted = textureLoad(t_emissive_gbuf, iuv, 0).rgb;
    var final_color = ambient + indirect + total_lighting + specular_ibl + emitted;

    // Apply volumetric analytical height fog
    let fog = compute_height_fog(world_pos, scene.camera_pos.xyz);
    final_color = apply_fog(final_color, fog);

    // Over everything the surface sends, its fog and its own light too: as the frame was darkened when the
    // occlusion was laid over it.
    let ao = ambient_occlusion(uv, pos_sample.xyz, normalize(normal_roughness.xyz));

    // Shading Mode overrides
    if (scene.shading_mode == 1u) {
        // Normals
        return vec4<f32>((N * 0.5 + 0.5) * ao, 1.0);
    } else if (scene.shading_mode == 2u) {
        // Albedo
        return vec4<f32>(albedo * ao, 1.0);
    } else if (scene.shading_mode == 3u) {
        // Roughness/Metallic
        return vec4<f32>(vec3<f32>(roughness, metallic, 0.0) * ao, 1.0);
    } else if (scene.shading_mode == 4u) {
        // Shadows debug
        return vec4<f32>(vec3<f32>(shadow_visibility * ao), 1.0);
    } else if (scene.shading_mode == 5u) {
        // Tangents View
        return vec4<f32>((T * 0.5 + 0.5) * ao, 1.0);
    } else if (scene.shading_mode == 6u) {
        // Clear Coat View
        return vec4<f32>(vec3<f32>(clear_coat * ao), 1.0);
    }

    return vec4<f32>(final_color * ao, fog_weight);
}
