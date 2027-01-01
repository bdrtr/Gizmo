// G-Buffer geometry pass.
// Writes opaque lit surfaces to the G-buffer's targets; unlit/skybox objects are discarded here
// and drawn in a subsequent forward pass.
//
// What the surface is comes from the engine's material (`gizmo::material`), or, composed with
// `CUSTOM_SURFACE`, from a game's `material_surface` (`custom_material::SurfaceMaterial`): the same
// shader around it, so a game's surface is written to the G-buffer exactly as the engine's own is.

// The scene block is the one `common.wgsl` declares, all of it: a partial copy here stopped at
// `num_lights`, and the scene's rain (`wetness`) lies past it.
#import gizmo::common::{project, SceneUniforms, instance_keeps, dielectric_f0, BAKED_SURFACE, fog_exempt, pack_tint_hue}
#ifdef COMPACT
#import gizmo::compact::{CompactInstance, compact_color, compact_model}
#endif
#ifdef RAIN_MAP
#import gizmo::common::{rain_exposure}
#endif
#import gizmo::surface::{Surface, tangent_frame, handedness_under, sway_reach, wind_sway, surface_lobes, clip_height, clipped_away, clip_cap, rain_on, rain_ripples, ripple_footprint, water_normal, wet_surface, wet_darkening, wet_roughness, Beads, bead_density, rain_beads, bead_normal, bead_roughness, beaded}
#ifdef CUSTOM_SURFACE
#import gizmo::surface::{SurfaceInput}
#import gizmo::custom_surface::{material_surface}
#else
#import gizmo::material::{evaluate_surface, evaluate_relief, relief_at, surface_uv, baked_light, base_colour}
#endif

fn inverse_transpose_3x3(m: mat3x3<f32>) -> mat3x3<f32> {
    let cross01 = cross(m[0], m[1]);
    let cross12 = cross(m[1], m[2]);
    let cross20 = cross(m[2], m[0]);
    let inv_det = 1.0 / dot(m[2], cross01);
    return mat3x3<f32>(cross12 * inv_det, cross20 * inv_det, cross01 * inv_det);
}

struct SkeletonData {
    joints: array<mat4x4<f32>, 128>,
};

struct InstanceData {
    model_matrix_0: vec4<f32>,
    model_matrix_1: vec4<f32>,
    model_matrix_2: vec4<f32>,
    model_matrix_3: vec4<f32>,
    albedo_color:   vec4<f32>,
    pbr:            vec4<f32>,  // x=roughness, y=metallic, z=unlit_flag
    // Mirrors `gpu_types::InstanceRaw`. `emissive` is read here (RT5); `ambient` only by
    // `baked_lit.wgsl`, but every shader indexing this buffer must declare both or its element
    // stride is wrong.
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

struct VertexInput {
    @location(0) position:      vec3<f32>,
    // RGBA: the alpha is a baked-lit cut-out's (`fs_baked`), as `baked_lit.wgsl` reads it.
    @location(1) color:         vec4<f32>,
    @location(2) normal:        vec3<f32>,
    @location(3) tex_coords:    vec2<f32>,
    @location(4) joint_indices: vec4<u32>,
    @location(5) joint_weights: vec4<f32>,
    @location(6) tangent:       vec4<f32>,
    @location(7) lightmap_uv:   vec2<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    // RGBA: the alpha reaches a game's surface (`SurfaceInput::vertex_alpha`).
    @location(0) color:         vec4<f32>,
    @location(1) normal:        vec3<f32>,
    // xy: the material's UV; zw: the lightmap's (`Vertex::lightmap_uv`), in one location.
    @location(2) tex_coords:    vec4<f32>,
    @location(3) world_position: vec3<f32>,
    @location(4) inst_albedo:   vec4<f32>,
    @location(5) inst_pbr:      vec4<f32>,
    @location(6) world_tangent:  vec4<f32>,
    @location(7) motion_now:     vec4<f32>,
    @location(8) motion_before:  vec4<f32>,
    // `Material::emissive`, per instance — what game code sets with `with_emissive`.
    @location(9) inst_emissive:  vec4<f32>,  // w = F0, < 0: receives no shadows
    @location(10) bitangent:     vec3<f32>,
    // `Material::clear_coat_roughness`.
    // x: `Material::clear_coat_roughness`; y: the instance's cut-out and LOD crossfade
    // (`instance_keeps`). One location for both: the G-buffer's fragment stage has the front-facing
    // flag besides, and a desktop device gives sixteen.
    // x = clear coat roughness, y = the cut-out and LOD fade (`instance_keeps`), z = `Material::porosity`.
    @location(11) inst_coat_keep: vec3<f32>,
    // What only one route reads, by the instance's route (`inst.pbr.z`). A baked-lit surface's
    // (`fs_baked`): the instance's ambient in `xyz`, the vertex's alpha in `w`. A PBR surface's (`fs_main`):
    // the vertex's position in the model's own space, before skinning, in `xyz` — where the rain's beads
    // are laid out (`rain_beads`), so that they ride with what they landed on. Shared because the fragment
    // stage has no location left: fifteen and the front-facing flag are a desktop device's sixteen.
    @location(12) route_extra: vec4<f32>,
    // `Material::specular_tint`, from `1 − optics.xyz`.
    @location(13) inst_tint: vec3<f32>,
    // x: where the base colour is (`InstanceRaw::texture.x`, `gizmo::material::base_colour`); y: the height it
    // is cut above, bit-cast (`MeshRenderer::clip_above`, `clip_height`) — no location is left for it.
    // x = the texture layer, y = the bits of the height it is cut above, z = 1 when the fog of war leaves it
    // alone (RT2's `.w` negative, `common.wgsl`'s `fog_exempt`).
    @location(14) @interpolate(flat) base_layer: vec3<u32>,
};

@group(0) @binding(0) var<uniform> scene: SceneUniforms;
#ifdef RAIN_MAP
// The sun's array, for its rain map layer (`rain_exposure`): the shadow group, which this pass binds.
@group(#{SUN_SHADOW_GROUP}) @binding(#{SUN_SHADOW_TEXTURE_BINDING}) var t_shadow: texture_depth_2d_array;
@group(#{SUN_SHADOW_GROUP}) @binding(#{SUN_SHADOW_SAMPLER_BINDING}) var s_shadow: sampler_comparison;
#endif

// The scene's rain on a fragment (`rain_on`), kept off what is under cover where there is a rain map —
// looked up only on what faces up enough to take rain at all.
fn rain_at(world_position: vec3<f32>, normal: vec3<f32>, porosity: f32) -> vec3<f32> {
    let up = normalize(normal).y;
    var exposure = 1.0;
#ifdef RAIN_MAP
    if (scene.wetness.x > 0.0 && up > 0.2) {
        exposure = rain_exposure(t_shadow, s_shadow, i32(#{RAIN_LAYER}), scene.rain_view_proj, scene.rain_params, world_position);
    }
#endif
    return rain_on(scene.wetness, world_position, up, exposure, porosity);
}
@group(3) @binding(0) var<uniform> skeleton: SkeletonData;
// A crowd model's joints are its model's baked poses (`InstanceRaw::skin`, `gizmo_renderer::crowd`):
// two rows of them, blended. Every other instance's are its skeleton's own.
// Columns, four to a matrix, as in `shader.wgsl`: an Adreno 618 read a `mat4x4` array in a storage buffer wrongly.
@group(3) @binding(1) var<storage, read> baked_poses: array<vec4<f32>>;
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
@group(4) @binding(0) var<storage, read> instances: array<InstanceData>;
#ifdef COMPACT
@group(4) @binding(1) var<storage, read> compact: array<CompactInstance>;
// What `index` draws: the view's instance, or a set's; of a compact set's copies, what they share with the
// copy's own place and colour (`gizmo::compact`).
fn instance_at(index: u32) -> InstanceData {
    if (arrayLength(&compact) < 2u) {
        return instances[index];
    }
    var inst = instances[0];
    let one = compact[index];
    let model = mat4x4<f32>(inst.model_matrix_0, inst.model_matrix_1, inst.model_matrix_2, inst.model_matrix_3)
        * compact_model(one);
    inst.model_matrix_0 = model[0];
    inst.model_matrix_1 = model[1];
    inst.model_matrix_2 = model[2];
    inst.model_matrix_3 = model[3];
    inst.albedo_color = vec4<f32>(inst.albedo_color.rgb * compact_color(one), inst.albedo_color.a);
    return inst;
}
#endif

// Motion (`crate::motion`): this and last frame's UNJITTERED view-projections, and the model each
// instance was drawn with last frame, in instance order. The velocity target is the difference
// between the two projections of the same skinned point — object and camera motion together.
struct Motion {
    view_proj: mat4x4<f32>,
    prev_view_proj: mat4x4<f32>,
    // x = 1 when `previous_models` holds this frame's instances' last models. 0 when nothing reads
    // the velocity and they were neither kept nor uploaded: the object half is then the current
    // model, and the velocity is the camera's motion alone — still a number, never the projection
    // of a zero matrix.
    objects: vec4<f32>,
};
@group(5) @binding(0) var<uniform> motion: Motion;
@group(5) @binding(1) var<storage, read> previous_models: array<mat4x4<f32>>;

@vertex
fn vs_main(@builtin(instance_index) instance_idx: u32, input: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.color     = input.color;
#ifdef CUSTOM_SURFACE
    // What group 1 means is the game's, so the material's UV transform is not applied here: a
    // surface that wants it calls `gizmo::material::standard_surface`, which does.
    out.tex_coords = vec4<f32>(input.tex_coords, input.lightmap_uv);
#else
    out.tex_coords = vec4<f32>(surface_uv(input.tex_coords), input.lightmap_uv);
#endif

#ifdef COMPACT
    let inst  = instance_at(instance_idx);
#else
    let inst  = instances[instance_idx];
#endif
    let model = mat4x4<f32>(
        inst.model_matrix_0, inst.model_matrix_1,
        inst.model_matrix_2, inst.model_matrix_3,
    );

    var skin_mat = mat4x4<f32>(
        vec4<f32>(1.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 1.0, 0.0, 0.0),
        vec4<f32>(0.0, 0.0, 1.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 1.0),
    );
    if (input.joint_weights.x + input.joint_weights.y + input.joint_weights.z + input.joint_weights.w > 0.0) {
        skin_mat =
            input.joint_weights.x * skin_joint(inst.skin, input.joint_indices.x) +
            input.joint_weights.y * skin_joint(inst.skin, input.joint_indices.y) +
            input.joint_weights.z * skin_joint(inst.skin, input.joint_indices.z) +
            input.joint_weights.w * skin_joint(inst.skin, input.joint_indices.w);
    }

    let skinned_pos  = skin_mat * vec4<f32>(input.position, 1.0);
    let rest_pos     = model    * vec4<f32>(skinned_pos.xyz, 1.0);
    // What sways is carried by the wind from where it rests (`wind_sway`), as far as the instance's
    // sway times the vertex's weight — its colour's alpha.
    let reach = sway_reach(inst.texture) * input.color.a;
    var sway_normal = vec3<f32>(0.0, 1.0, 0.0);
    var world_pos = rest_pos;
    if (reach > 0.0) {
        sway_normal = inverse_transpose_3x3(mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz)) * (inverse_transpose_3x3(mat3x3<f32>(skin_mat[0].xyz, skin_mat[1].xyz, skin_mat[2].xyz)) * input.normal);
        world_pos = vec4<f32>(rest_pos.xyz + wind_sway(rest_pos.xyz, sway_normal, reach, scene.wind.xyz, scene.cascade_params.z), 1.0);
    }
    out.world_position = world_pos.xyz;

    // Normal skin uzayında inverse-transpose ile taşınır (non-uniform bone scale/shear
    // doğru; rigid/uniform'da no-op çünkü fragment'ta normalize edilir). Tangent ise
    // bir yön olarak doğrudan matrisle taşınır (inverse-transpose DEĞİL).
    let skin_normal_mat = inverse_transpose_3x3(mat3x3<f32>(skin_mat[0].xyz, skin_mat[1].xyz, skin_mat[2].xyz));
    let skinned_normal = skin_normal_mat * input.normal;
    let normal_mat     = inverse_transpose_3x3(mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz));

    // Tangent bir yüzey YÖNÜdür → düz model 3x3 ile taşınır, inverse-transpose DEĞİL.
    // skin yarısı (skin_mat) zaten düz; model yarısı da düz olmalı.
    let skinned_tangent = skin_mat * vec4<f32>(input.tangent.xyz, 0.0);
    let model_mat3 = mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz);
    // Turned over for a mirrored instance (`handedness_under`); the lighting pass reads it from here.
    let handedness = handedness_under(input.tangent.w, model_mat3 * mat3x3<f32>(skin_mat[0].xyz, skin_mat[1].xyz, skin_mat[2].xyz));
    let frame = tangent_frame(normal_mat * skinned_normal, model_mat3 * skinned_tangent.xyz, handedness);
    out.normal = frame.N;
    out.world_tangent = vec4<f32>(frame.T, handedness);
    out.bitangent = frame.B;

    out.inst_albedo = inst.albedo_color;
    out.inst_pbr    = inst.pbr;
    out.inst_emissive = inst.emissive;
    out.inst_coat_keep = vec3<f32>(inst.ambient.zw, 1.0 - inst.texture.y);
    out.inst_tint = vec3<f32>(1.0) - inst.optics.xyz;
    out.base_layer = vec3<u32>(u32(inst.texture.x), bitcast<u32>(clip_height(inst.texture)), u32(fog_exempt(inst.texture)));
    out.route_extra = select(vec4<f32>(input.position, 0.0), vec4<f32>(inst.ambient.rgb, input.color.a), inst.pbr.z > 0.5);
    out.clip_position = project(scene.view_proj, scene.camera_pos.xyz, world_pos.xyz);
    out.motion_now    = motion.view_proj * world_pos;
    // `select` takes no matrices.
    var before_model = model;
    if (motion.objects.x > 0.5) {
        before_model = previous_models[instance_idx];
    }
    var before = before_model * vec4<f32>(skinned_pos.xyz, 1.0);
    if (reach > 0.0) {
        // Where the wind had it a frame ago.
        before = vec4<f32>(before.xyz + wind_sway(before.xyz, sway_normal, reach, scene.wind.xyz, scene.cascade_params.z - scene.wind.w), 1.0);
    }
    out.motion_before = motion.prev_view_proj * before;
    return out;
}

// G-Buffer output — 36 bytes per sample in WebGPU's accounting (Rgba8UnormSrgb counts 8, not 4:
// the old note here added these up to 28), past the default 32, so the native device asks for more
// (`native_device_limits`):
//   RT0  albedo_metallic  Rgba8Unorm   — rgb=albedo,  a=metallic
//   RT1  normal_roughness Rgba16Float  — rgb=normal,  a=roughness
//   RT2  world_position   Rgba16Float  — rgb=pos,     a=written-flag + packed subsurface/anisotropy
//   RT3  world_tangent    Rgba16Float  — rgb=tangent, a=handedness + packed clear-coat
//   RT4  velocity         Rgba16Float  — xy = screen-UV motion since last frame (`crate::motion`),
//                                        zw = the specular tint's hue, `1 −` red and blue over luminance,
//                                        and the sun the relief keeps off (`pack_tint_hue`)
//   RT5  emissive         Rgba16Float  — emitted light, added unlit after lighting; a = F0 × the tint's
//                                        luminance, negative for no shadows (48 bytes in all)
struct GBufferOut {
    @location(0) albedo_metallic:  vec4<f32>,
    @location(1) normal_roughness: vec4<f32>,
    @location(2) world_position:   vec4<f32>,
    @location(3) world_tangent:    vec4<f32>,
    // RT4: screen-UV distance moved since last frame (x right, y down).
    @location(4) velocity:         vec4<f32>,
    // RT5: emitted light, linear HDR.
    @location(5) emissive:         vec4<f32>,
};

// Towards the viewer from `world_position`, and towards the sun: what the surface's relief is looked at and lit
// by (`SurfaceInput::to_viewer`, `to_sun`).
fn to_viewer(world_position: vec3<f32>) -> vec3<f32> {
    // An orthographic projection leaves `w` at 1: every ray runs the way the camera looks.
    let parallel = scene.view_proj[0].w == 0.0 && scene.view_proj[1].w == 0.0 && scene.view_proj[2].w == 0.0;
    return select(scene.camera_pos.xyz - world_position, -scene.camera_forward.xyz, parallel);
}

fn to_sun() -> vec3<f32> {
    return select(vec3<f32>(0.0), -scene.sun_direction.xyz, scene.sun_direction.w > 0.5);
}

// What the material is at this fragment: the engine's own, or the game's `material_surface`.
fn fragment_surface(in: VertexOutput, front: bool) -> Surface {
#ifdef CUSTOM_SURFACE
    var input: SurfaceInput;
    input.world_position = in.world_position;
    input.uv = in.tex_coords.xy;
    input.vertex_color = in.color.rgb;
    input.vertex_alpha = in.color.a;
    input.N = in.normal;
    input.T = in.world_tangent.xyz;
    input.B = in.bitangent;
    input.albedo = in.inst_albedo;
    input.roughness = in.inst_pbr.x;
    input.metallic = in.inst_pbr.y;
    input.emissive = in.inst_emissive.xyz;
    input.front_facing = front;
    input.base_layer = in.base_layer.x;
    input.frag_coord = in.clip_position;
    input.time = scene.cascade_params.z;
    input.camera_position = scene.camera_pos.xyz;
    input.behind_distance = -1.0;
    input.to_viewer = to_viewer(in.world_position);
    input.to_sun = to_sun();
    return material_surface(input);
#else
    return evaluate_relief(
        relief_at(in.tex_coords.xy, in.world_position, in.normal, to_viewer(in.world_position), to_sun()),
        in.base_layer.x, in.normal, in.world_tangent.xyz, in.bitangent, in.color.rgb, in.inst_albedo, in.inst_pbr, in.inst_emissive.xyz,
    );
#endif
}

// The depth prepass of a draw that discards: a cut-out, or a LOD crossfade. The plain prepass has no
// fragment stage, which is right for everything else and wrong here: it writes depth over the holes,
// and what stands behind them then fails the depth test in the G-buffer pass. A game's surface always
// takes this one, since only its own code knows whether it cuts.
@fragment
fn fs_prepass(in: VertexOutput, @builtin(front_facing) front: bool) {
    if (clipped_away(in.world_position.y, bitcast<f32>(in.base_layer.y))) { discard; }
    let surface = fragment_surface(in, front);
    if (surface.alpha_cutoff > 0.0 && surface.alpha < surface.alpha_cutoff) { discard; }
    if (!instance_keeps(in.inst_coat_keep.y, surface.alpha, in.clip_position.xy)) { discard; }
}

// How a surface drawn forward moved — unlit, baked-lit — which writes depth and no G-buffer: RT4's `xy`
// alone (its pipeline writes nothing else, so the tint's hue in `zw` stays the surface's behind it,
// which no forward surface reads), where the forward draw left the frame's depth. TAA reprojects by
// it and motion blur smears along it; without it both read the motion of what stands behind.
@fragment
fn fs_motion(in: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if (clipped_away(in.world_position.y, bitcast<f32>(in.base_layer.y))) { discard; }
    let surface = fragment_surface(in, front);
    if (surface.alpha_cutoff > 0.0 && surface.alpha < surface.alpha_cutoff) { discard; }
    if (!instance_keeps(in.inst_coat_keep.y, surface.alpha, in.clip_position.xy)) { discard; }
    let now_ndc    = in.motion_now.xy / in.motion_now.w;
    let before_ndc = in.motion_before.xy / in.motion_before.w;
    return vec4<f32>((now_ndc - before_ndc) * vec2<f32>(0.5, -0.5), 0.0, 0.0);
}

// A baked-lit surface on the deferred path (`MaterialType::BakedLit`, opaque): what `baked_lit.wgsl`
// draws, kept in its parts for the lighting pass to finish (`deferred_lighting.wgsl`, `BAKED_SURFACE`)
// — and so that what reads the G-buffer sees it: a reflection in the screen's space, a decal.
//
//   RT0  the base colour (`Material::albedo` × the texture), no metal
//   RT1  the normal, the material's roughness
//   RT2  the position, `.w` = `BAKED_SURFACE`
//   RT3  the baked light: the vertex colour, times the lightmap where there is one
//   RT4  the velocity, a white tint
//   RT5  ambient × base + emissive — the part no shadow touches — and the F0 with its shadow sign
//
// The lighting pass makes `baked × base × (1 − share + share × sun) + RT5` of it, `baked_lit.wgsl`'s
// `(lit + ambient) × base + emissive`.
#ifndef CUSTOM_SURFACE
@fragment
fn fs_baked(in: VertexOutput, @builtin(front_facing) front: bool) -> GBufferOut {
    // How wide a pixel is on the ground, for the rain's rings — taken before any pixel of the quad discards.
    let ripple_px = ripple_footprint(dpdx(in.world_position), dpdy(in.world_position));
    let tex = base_colour(in.tex_coords.xy, in.base_layer.x);
    let final_alpha = in.route_extra.w * in.inst_albedo.a * tex.a;
    if (!instance_keeps(in.inst_coat_keep.y, final_alpha, in.clip_position.xy)) {
        discard;
    }
    if (clipped_away(in.world_position.y, bitcast<f32>(in.base_layer.y))) { discard; }
    // The scene's rain (`Renderer::wetness`): darker, smoother, and flat in a puddle but for the rings the
    // rain falling leaves on it.
    let rain = rain_at(in.world_position, in.normal, in.inst_coat_keep.z);
    let ripples = rain_ripples(scene.wetness, in.world_position, scene.cascade_params.z, ripple_px, rain);
    let base = in.inst_albedo.rgb * tex.rgb * wet_darkening(rain);
    var baked = in.color.rgb;
    let lightmap = baked_light(in.tex_coords.zw);
    if (lightmap.w > 0.5) {
        baked = baked * lightmap.rgb;
    }
    // No beads: a baked-lit surface is the still, lit-ahead world (see `rain_beads`).
    let N = water_normal(normalize(select(-in.normal, in.normal, front)), rain, ripples);
    let now_ndc    = in.motion_now.xy / in.motion_now.w;
    let before_ndc = in.motion_before.xy / in.motion_before.w;
    let f0 = dielectric_f0(in.inst_emissive.w);

    var out: GBufferOut;
    out.albedo_metallic  = vec4<f32>(base, 0.0);
    out.normal_roughness = vec4<f32>(N, wet_roughness(in.inst_pbr.x, rain, ripples));
    out.world_position   = vec4<f32>(in.world_position - scene.camera_pos.xyz, select(BAKED_SURFACE, -BAKED_SURFACE, in.base_layer.z != 0u));
    // `w`: how much water lies on it, which the lighting pass lights with the sun and the frame's lights.
    out.world_tangent    = vec4<f32>(baked, max(rain.x, rain.y));
    out.velocity         = vec4<f32>((now_ndc - before_ndc) * vec2<f32>(0.5, -0.5), 0.0, 0.0);
    out.emissive         = vec4<f32>(in.route_extra.xyz * base + max(in.inst_emissive.xyz, vec3<f32>(0.0)), select(f0, -f0, in.inst_emissive.w < 0.0));
    return out;
}
#endif

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) front: bool) -> GBufferOut {
    // How the surface and its own coordinates run across neighbouring pixels, for the rain's rings and
    // beads — taken before any pixel of the quad discards.
    let world_dx = dpdx(in.world_position);
    let world_dy = dpdy(in.world_position);
    let local_dx = dpdx(in.route_extra.xyz);
    let local_dy = dpdy(in.route_extra.xyz);
    let ripple_px = ripple_footprint(world_dx, world_dy);
    // Skip unlit / skybox objects — they are drawn in a forward pass
    if (in.inst_pbr.z > 0.5) { discard; }

    // The scene's rain (`Renderer::wetness`), on the engine's surface and on a game's alike.
    let rain = rain_at(in.world_position, in.normal, in.inst_coat_keep.z);
    let ripples = rain_ripples(scene.wetness, in.world_position, scene.cascade_params.z, ripple_px, rain);
    let beads = rain_beads(in.route_extra.xyz, bead_density(scene.wetness, normalize(in.normal).y, rain.z), max(length(world_dx), length(world_dy)));
    let clip = bitcast<f32>(in.base_layer.y);
    if (clipped_away(in.world_position.y, clip)) { discard; }
    let surface = clip_cap(beaded(wet_surface(fragment_surface(in, front), rain, ripples), beads, local_dx, local_dy, world_dx, world_dy), front, clip);
    // glTF AlphaMode::Mask cutout: hard per-texel discard at alphaCutoff.
    // cutoff == 0 → no cutout (Opaque / Blend materials), so this is a no-op for them.
    if (surface.alpha_cutoff > 0.0 && surface.alpha < surface.alpha_cutoff) { discard; }
    if (!instance_keeps(in.inst_coat_keep.y, surface.alpha, in.clip_position.xy)) { discard; }

    // **Baked light** (`MaterialMaps::lightmap`): what lands on the surface from everything static,
    // so its diffuse share is light the surface gives back now — emitted, in RT5 — and the lighting
    // pass must not add the ambient and the irradiance volume on top. It is told so by the
    // roughness's sign: roughness is never below 0.05, so a negative one is free to mean "lightmapped".
#ifdef CUSTOM_SURFACE
    let baked = vec4<f32>(0.0);
#else
    let baked = baked_light(in.tex_coords.zw);
#endif
    // Under a height map what is seen is a point past the mesh (`Surface::beyond`), and it is that point
    // the last frame's camera saw somewhere. On this frame's ray it is the same pixel.
    let past = -normalize(to_viewer(in.world_position)) * surface.beyond;
    return lit_gbuffer(
        surface, front, in.world_tangent, in.inst_pbr, in.inst_coat_keep.x, baked, in.world_position,
        in.base_layer.z != 0u, in.motion_now, in.motion_before + motion.prev_view_proj * vec4<f32>(past, 0.0), in.inst_tint, in.inst_emissive.w,
    );
}

// What the G-buffer holds of a lit surface at a fragment, packed as the lighting pass and every other
// reader unpack it: `fs_main`'s, and an impostor's (`fs_sphere`, `fs_cylinder`). `world_tangent`'s `w`
// is the handedness; `coat_roughness` `Material::clear_coat_roughness`; `baked` the lightmap's light
// (`baked_light`), `w` > 0.5 where there is one; `f0_packed` the instance's F0 with its shadow sign
// (`InstanceRaw::emissive.w`).
fn lit_gbuffer(
    surface: Surface,
    front: bool,
    world_tangent: vec4<f32>,
    inst_pbr: vec4<f32>,
    coat_roughness: f32,
    baked: vec4<f32>,
    world_position: vec3<f32>,
    fog_exempt: bool,
    motion_now: vec4<f32>,
    motion_before: vec4<f32>,
    inst_tint: vec3<f32>,
    f0_packed: f32,
) -> GBufferOut {
    let albedo = surface.albedo;
    let metallic = surface.metallic;
    // A back face is lit as what it is, with the normal towards the viewer. It carried the front's
    // until 2026-11-07, so the inside of a double-sided cube was lit from the outside.
    let N = select(-surface.N, surface.N, front);
    let T = normalize(world_tangent.xyz);
    let roughness = surface.roughness;
    let emissive = surface.emissive;
    let lobes = surface_lobes(inst_pbr);
    let anisotropy_raw = lobes.x;
    let clear_coat_raw = lobes.y;
    let subsurface_raw = lobes.z;

    // `select`, not `sign`: `sign(0.0)` is 0, which would zero the clear-coat magnitude as well as
    // the handedness for any mesh whose tangent w is 0. The decoder already resolves 0 to +1
    // (`tangent_sample.w >= 0.0`); this makes the encoder agree, instead of leaving the two ends
    // with different ideas about the same edge case.
    let handedness = select(-1.0, 1.0, world_tangent.w >= 0.0);
    // Two numbers and a sign in one half float, as an integer it holds exactly (up to 2048): 32 steps
    // of coat, 32 of its roughness from the hard lacquer up, and 1 so that nothing is still signed.
    let coat_steps = round(clear_coat_raw * 31.0);
    let coat_rough_steps = round(clamp((coat_roughness - 0.08) / 0.92, 0.0, 1.0) * 31.0);
    let packed_tangent_w = handedness * (1.0 + coat_steps * 32.0 + coat_rough_steps);
    let lightmapped = baked.w > 0.5;

    var out: GBufferOut;
    out.albedo_metallic  = vec4<f32>(albedo, metallic);
    out.normal_roughness = vec4<f32>(N, select(roughness, -roughness, lightmapped));
    // **Stored relative to the camera, not in absolute world coordinates.** The four G-buffer
    // targets share a 32-byte-per-sample budget (4 + 8 + 8 + 8 = 28), so this one cannot be
    // Rgba32Float — but the budget is about the *bytes*, not about what goes in them. Absolute
    // coordinates in f16 quantise to 6 cm at 100 m from the origin, 50 cm at 1 km and a full
    // metre at 2 km, against a nearest-cascade shadow texel of 4.3 mm; a city-sized level was
    // therefore sampling its shadows from a position rounded to the nearest half-metre. Storing
    // the offset from the camera keeps the same 8 bytes and the values stay view-scale, where f16
    // is good to centimetres anywhere in the world. Every reader adds `camera_pos` back.
    // **`floor` before packing, or the two values are not separable.** `.w` carries subsurface in
    // its integer part and anisotropy in its fraction, and the decoder recovers them with
    // `floor(w)/100` and `frac(w)`. That only works if `100·subsurface` is already an integer.
    // It usually is not, and then subsurface's own fraction lands in anisotropy's slot: measured,
    // subsurface 0.234 with anisotropy **0** decoded as **0.82**, and with anisotropy **1** as
    // **0**, i.e. exactly inverted. Rounding the integer part here costs the 1 % of subsurface
    // resolution the `/100` decode was always going to quantise away anyway, and makes the
    // fraction mean only what it is supposed to.
    let packed_ss_aniso = (0.5 + 0.49 * anisotropy_raw) + floor(100.0 * subsurface_raw);
    out.world_position   = vec4<f32>(world_position - scene.camera_pos.xyz, select(packed_ss_aniso, -packed_ss_aniso, fog_exempt));
    out.world_tangent    = vec4<f32>(T, packed_tangent_w);
    let now_ndc    = motion_now.xy / motion_now.w;
    let before_ndc = motion_before.xy / motion_before.w;
    // `Material::specular_tint` has three numbers and the G-buffer two free channels: its luminance goes
    // into the F0 below and its hue into RT4's `zw`, red and blue over the luminance, as `1 −` that so
    // that a target nothing wrote reads white. The lighting pass puts green back from the luminance.
    let tint = max(inst_tint, vec3<f32>(0.0));
    let tint_luminance = max(dot(tint, vec3<f32>(0.2126, 0.7152, 0.0722)), 1e-4);
    let hue = tint / tint_luminance;
    out.velocity   = vec4<f32>((now_ndc - before_ndc) * vec2<f32>(0.5, -0.5), pack_tint_hue(hue.rb, surface.sun_shade));
    // .w: the F0 (`Material::reflectance`) times the tint's luminance, negative when
    // `MeshRenderer::receives_shadows == false`. The lighting pass reads both; see `dielectric_f0`.
    let f0 = dielectric_f0(f0_packed) * tint_luminance;
    let baked_diffuse = albedo * baked.rgb * (1.0 - metallic);
    out.emissive   = vec4<f32>(max(emissive, vec3<f32>(0.0)) + baked_diffuse, select(f0, -f0, f0_packed < 0.0));
    return out;
}

// ── Impostors (`MeshInstances::with_impostor`) ────────────────────────────────────────────────────────
// A set's copies drawn as the round shape their mesh stands for — the sphere of radius 1, or the capped
// cylinder of radius 1 from y = −1 to 1 — through each copy's model, every pixel of it worked out from
// the ray through it rather than from triangles: a quad a copy, across what the eye can see of it, and
// each of its fragments the shape where that pixel's ray meets it, writing its own depth. Four vertices a
// copy, whatever its size on the screen, and round to the pixel. The quad's vertex stage reads no vertex
// buffer, and gives the fragments only where they are and which copy they are of: they read the rest
// from the copy themselves (`impostor_copy`).
#ifndef CUSTOM_SURFACE

struct ImpostorOutput {
    @builtin(position) clip_position: vec4<f32>,
    // Where the ray through the pixel crosses the quad.
    @location(0) world_position: vec3<f32>,
    // The copy, whose fragments read the rest of it themselves (`impostor_copy`). Its vertices could hand
    // it on, but what they hand on is what costs most where copies are a pixel or two, four vertices'
    // worth for each; and a pixel behind what is drawn already reads nothing (`fs_sphere`).
    @location(1) @interpolate(flat) copy: u32,
};

// The copy at `index` of what is drawn: the view's instance, or a set's.
fn impostor_instance(index: u32) -> InstanceData {
#ifdef COMPACT
    return instance_at(index);
#else
    return instances[index];
#endif
}

// What a copy's fragments read of it.
struct ImpostorCopy {
    // From the world into the shape's own space and back: the inverse of the copy's model, transposed —
    // its columns the inverse's rows (`own_way`), and what takes a normal of the shape's own space into
    // the world.
    to_own: mat3x3<f32>,
    centre: vec3<f32>,
    // The copy's model applied to `x`: the tangent a mesh's vertices have by default (`Vertex::default`).
    tangent: vec3<f32>,
    albedo: vec4<f32>,
    pbr: vec4<f32>,
    // `Material::emissive`; w = F0, < 0: receives no shadows.
    emissive: vec4<f32>,
    // xyz: `Material::specular_tint`; w: `Material::clear_coat_roughness`.
    tint_coat: vec4<f32>,
    // x: where the base colour is (`base_colour`); y: 1 when the fog of war leaves it alone.
    flags: vec2<u32>,
};

fn impostor_copy(index: u32) -> ImpostorCopy {
    let inst = impostor_instance(index);
    let m = mat3x3<f32>(inst.model_matrix_0.xyz, inst.model_matrix_1.xyz, inst.model_matrix_2.xyz);
    var copy: ImpostorCopy;
    copy.to_own = inverse_transpose_3x3(m);
    copy.centre = inst.model_matrix_3.xyz;
    copy.tangent = m[0];
    copy.albedo = inst.albedo_color;
    copy.pbr = inst.pbr;
    copy.emissive = inst.emissive;
    copy.tint_coat = vec4<f32>(vec3<f32>(1.0) - inst.optics.xyz, inst.ambient.z);
    copy.flags = vec2<u32>(u32(inst.texture.x), u32(fog_exempt(inst.texture)));
    return copy;
}

// The G-buffer, and the depth of the shape where the pixel's ray meets it.
struct ImpostorGBufferOut {
    @location(0) albedo_metallic:  vec4<f32>,
    @location(1) normal_roughness: vec4<f32>,
    @location(2) world_position:   vec4<f32>,
    @location(3) world_tangent:    vec4<f32>,
    @location(4) velocity:         vec4<f32>,
    @location(5) emissive:         vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

// Whether the view is orthographic: its projection leaves `w` at 1, where a perspective's makes it the
// depth.
fn is_orthographic() -> bool {
    return scene.view_proj[0].w == 0.0 && scene.view_proj[1].w == 0.0 && scene.view_proj[2].w == 0.0;
}

// At most how long the columns `a`, `b` and `c` make a vector of length 1: the square root of the largest
// row sum of their products, Gershgorin's bound on the largest eigenvalue of MᵀM. The longest of them,
// exactly, where they are square to each other, as a turn and a scale make them.
fn reach_of(a: vec3<f32>, b: vec3<f32>, c: vec3<f32>) -> f32 {
    let ab = abs(dot(a, b));
    let bc = abs(dot(b, c));
    let ca = abs(dot(c, a));
    return sqrt(max(max(dot(a, a) + ab + ca, dot(b, b) + ab + bc), dot(c, c) + bc + ca));
}

// The circle around what the eye sees, on the plane `plane` ahead of it along `towards`, of the ball of
// `reach` around `end`: xyz its centre, w its radius; w < 0 where the ball is not wholly in front of
// the eye.
fn seen_ball(end: vec3<f32>, reach: f32, towards: vec3<f32>, plane: f32, ortho: bool) -> vec4<f32> {
    let eye = scene.camera_pos.xyz;
    let to = end - eye;
    let along = dot(to, towards);
    if (ortho) {
        return vec4<f32>(end + towards * (plane - along), reach);
    }
    let far = length(to);
    if (far <= reach || along <= reach) {
        return vec4<f32>(0.0, 0.0, 0.0, -1.0);
    }
    // The cone from the eye that touches the ball is `α` wide around its axis, which is `θ` off the
    // plane's normal: it crosses the plane in an ellipse no farther anywhere from where its axis does
    // than its far end, plane × (tan(θ + α) − tan θ) = plane × sin α / (cos(θ + α) cos θ).
    let sin_a = reach / far;
    let cos_a = sqrt(max(1.0 - sin_a * sin_a, 0.0));
    let cos_t = clamp(along / far, 0.0, 1.0);
    let sin_t = sqrt(max(1.0 - cos_t * cos_t, 0.0));
    let cos_sum = max(cos_t * cos_a - sin_t * sin_a, 1e-4);
    return vec4<f32>(eye + to * (plane / along), plane * sin_a / (cos_sum * cos_t));
}

// A corner of the quad around what the eye can see of a shape that lies within `reach` of the segment
// from `a` to `b` (a ball's two ends are one): `corner` one of (±1, ±1), along the segment and across
// it. The quad holds the circles around what the eye sees of the two ends' balls, and the band between
// them, on a plane square to the eye's line to the segment's middle, where the shape begins along that
// line. Where it lies changes neither what the pixels' rays meet nor how deep it is drawn
// ([`nearest_depth`]). `w` is 0 where the shape is not wholly in front of the eye, and nothing is drawn
// of it.
fn impostor_corner(a: vec3<f32>, b: vec3<f32>, reach: f32, corner: vec2<f32>) -> vec4<f32> {
    let eye = scene.camera_pos.xyz;
    let middle = (a + b) * 0.5;
    let ortho = is_orthographic();
    let towards = select(normalize(middle - eye), normalize(scene.camera_forward.xyz), ortho);
    let front = min(dot(a - eye, towards), dot(b - eye, towards)) - reach;
    // Orthographic, on that plane; in perspective, on the plane 1 ahead, and then moved out along the
    // eye's lines.
    let laid = select(1.0, front, ortho);
    let first = seen_ball(a, reach, towards, laid, ortho);
    let second = seen_ball(b, reach, towards, laid, ortho);
    if (min(first.w, second.w) < 0.0) {
        return vec4<f32>(0.0);
    }
    var along = second.xyz - first.xyz;
    let span = length(along);
    if (span > 1e-6 * (first.w + second.w)) {
        along = along / span;
    } else {
        let other = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(towards.y) > 0.9);
        along = normalize(cross(towards, other));
    }
    let across = cross(towards, along);
    let lengthwise = select(-first.w, span + second.w, corner.x > 0.0);
    let place = first.xyz + along * lengthwise + across * max(first.w, second.w) * corner.y;
    if (ortho) {
        return vec4<f32>(place, 1.0);
    }
    return vec4<f32>(eye + (place - eye) * front, 1.0);
}

// How deep the nearest point of a shape within `reach` of the segment from `a` to `b` is drawn, 0 where
// that is in front of the near plane: what all of its quad is drawn at. No pixel of the shape is
// nearer, so one behind what is drawn already can be dropped before it is shaded (`fs_sphere`); and
// the near and far planes cut away no more of the quad than of the shape — a camera whose planes hug
// what it sees, a molecule's, cuts away nothing it shows.
fn nearest_depth(a: vec3<f32>, b: vec3<f32>, reach: f32) -> f32 {
    let eye = scene.camera_pos.xyz;
    let forward = normalize(scene.camera_forward.xyz);
    // (a little nearer still, for what rounding takes off a pixel's own: a thousandth of the shape's
    // reach, and a hundred-thousandth of how far away it is, as rounding grows with that. A thousandth
    // of the reach alone was less than it, for a virus's thin sticks seen whole: a GPU that tests each
    // pixel's depth before its shader, as AMD's, Apple's and WARP do, dropped a few that showed.)
    let nearest = min(dot(a - eye, forward), dot(b - eye, forward)) - reach;
    let ahead = nearest - reach * 0.001 - abs(nearest) * 1e-5;
    let clip = scene.view_proj * vec4<f32>(eye + forward * ahead, 1.0);
    return select(0.0, max(clip.z / clip.w, 0.0), clip.w > 0.0);
}

fn impostor_vertex(instance_idx: u32, corner_idx: u32, cylinder: bool) -> ImpostorOutput {
    let inst = impostor_instance(instance_idx);
    let m = mat3x3<f32>(inst.model_matrix_0.xyz, inst.model_matrix_1.xyz, inst.model_matrix_2.xyz);
    let centre = inst.model_matrix_3.xyz;
    // The segment the shape lies around, and how far from it: a ball's, its centre and how far its model
    // carries a unit vector; a cylinder's, its axis and how far the model carries one across it.
    var a = centre;
    var b = centre;
    var reach = reach_of(m[0], m[1], m[2]);
    if (cylinder) {
        a = centre - m[1];
        b = centre + m[1];
        reach = reach_of(m[0], m[2], vec3<f32>(0.0));
    }
    // A strip: (−1, −1), (1, −1), (−1, 1), (1, 1).
    let corner = vec2<f32>(f32(corner_idx & 1u) * 2.0 - 1.0, f32(corner_idx >> 1u) * 2.0 - 1.0);
    let place = impostor_corner(a, b, reach, corner);

    var out: ImpostorOutput;
    var clip = project(scene.view_proj, scene.camera_pos.xyz, place.xyz);
    clip.z = clip.w * nearest_depth(a, b, reach);
    // Not drawn: every corner the same point, past the far plane.
    out.clip_position = select(vec4<f32>(0.0, 0.0, 2.0, 1.0), clip, place.w > 0.5);
    out.world_position = place.xyz;
    out.copy = instance_idx;
    return out;
}

@vertex
fn vs_sphere(@builtin(instance_index) instance_idx: u32, @builtin(vertex_index) corner_idx: u32) -> ImpostorOutput {
    return impostor_vertex(instance_idx, corner_idx, false);
}

@vertex
fn vs_cylinder(@builtin(instance_index) instance_idx: u32, @builtin(vertex_index) corner_idx: u32) -> ImpostorOutput {
    return impostor_vertex(instance_idx, corner_idx, true);
}

// The ray through a fragment, from where it crosses the quad: the eye's line through it, or the view's
// where that is orthographic. Not of length 1.
fn impostor_ray(in: ImpostorOutput) -> vec3<f32> {
    return select(in.world_position - scene.camera_pos.xyz, scene.camera_forward.xyz, is_orthographic());
}

// A direction of the world in the shape's own space.
fn own_way(copy: ImpostorCopy, way: vec3<f32>) -> vec3<f32> {
    return way * copy.to_own;
}

// A point of the world in the shape's own space.
fn own_place(copy: ImpostorCopy, point: vec3<f32>) -> vec3<f32> {
    return own_way(copy, point - copy.centre);
}

// How far round the shape's axis a point of its own space is, as its mesh's `u` has it: from +x towards
// +z, 0 to 1.
fn round_the_axis(own: vec3<f32>) -> f32 {
    let turned = atan2(own.z, own.x) * 0.15915494309189535;
    return select(turned, turned + 1.0, turned < 0.0);
}

// The G-buffer of the shape where the ray from `in`'s pixel meets it, `along` the ray (`impostor_ray`)
// from the quad: `normal` its normal there in its own space, `uv` its mesh's coordinates there.
fn impostor_gbuffer(in: ImpostorOutput, copy: ImpostorCopy, along: f32, normal: vec3<f32>, uv: vec2<f32>) -> ImpostorGBufferOut {
    let hit = in.world_position + impostor_ray(in) * along;
    let clip = scene.view_proj * vec4<f32>(hit, 1.0);
    let depth = clip.z / clip.w;
    // In front of the near plane or past the far one, where a mesh's triangles are cut away.
    if (clip.w <= 0.0 || depth < 0.0 || depth > 1.0) {
        discard;
    }
    // A normal goes by the inverse's transpose.
    let frame = tangent_frame(copy.to_own * normal, copy.tangent, 1.0);
    let surface = evaluate_surface(
        surface_uv(uv), copy.flags.x, frame.N, frame.T, frame.B, vec3<f32>(1.0), copy.albedo, copy.pbr, copy.emissive.xyz,
    );
    if (surface.alpha_cutoff > 0.0 && surface.alpha < surface.alpha_cutoff) {
        discard;
    }
    // A set's copies move with the camera alone (`MeshInstances`): where the ray meets the shape, now and
    // as last frame's camera saw it.
    let written = lit_gbuffer(
        surface, true, vec4<f32>(frame.T, 1.0), copy.pbr, copy.tint_coat.w, vec4<f32>(0.0), hit, copy.flags.y != 0u,
        motion.view_proj * vec4<f32>(hit, 1.0), motion.prev_view_proj * vec4<f32>(hit, 1.0), copy.tint_coat.xyz,
        copy.emissive.w,
    );
    var out: ImpostorGBufferOut;
    out.albedo_metallic = written.albedo_metallic;
    out.normal_roughness = written.normal_roughness;
    out.world_position = written.world_position;
    out.world_tangent = written.world_tangent;
    out.velocity = written.velocity;
    out.emissive = written.emissive;
    out.depth = depth;
    return out;
}

// The sphere of radius 1: where the ray first meets it.
//
// This and `fs_cylinder` write no depth nearer than their quad's (`nearest_depth`), and where the device
// can, the G-buffer's module tells it so (`IMPOSTOR_FRAGMENTS`, `early_depth_test(greater_equal)`): a
// pixel behind what is drawn already is dropped before it is shaded, though they write their depth.
@fragment
fn fs_sphere(in: ImpostorOutput) -> ImpostorGBufferOut {
    let copy = impostor_copy(in.copy);
    let origin = own_place(copy, in.world_position);
    let way = own_way(copy, impostor_ray(in));
    let a = dot(way, way);
    let b = dot(origin, way);
    let c = dot(origin, origin) - 1.0;
    let crossing = b * b - a * c;
    if (crossing < 0.0) {
        discard;
    }
    let along = (-b - sqrt(crossing)) / a;
    let own = origin + way * along;
    // As `MeshData::sphere` lays its coordinates: `u` round the axis, `v` from the top down.
    let uv = vec2<f32>(round_the_axis(own), acos(clamp(own.y, -1.0, 1.0)) * 0.3183098861837907);
    return impostor_gbuffer(in, copy, along, own, uv);
}

// The cylinder of radius 1 from y = −1 to 1, capped: where the ray first meets it, its side or an end —
// the later of where it enters the round tube and where it enters the slab between the ends.
@fragment
fn fs_cylinder(in: ImpostorOutput) -> ImpostorGBufferOut {
    let copy = impostor_copy(in.copy);
    let origin = own_place(copy, in.world_position);
    let way = own_way(copy, impostor_ray(in));
    var enters = -3.0e38;
    var leaves = 3.0e38;
    let a = way.x * way.x + way.z * way.z;
    let b = origin.x * way.x + origin.z * way.z;
    let c = origin.x * origin.x + origin.z * origin.z - 1.0;
    if (a > 1e-12) {
        let crossing = b * b - a * c;
        if (crossing < 0.0) {
            discard;
        }
        let root = sqrt(crossing);
        enters = (-b - root) / a;
        leaves = (-b + root) / a;
    } else if (c > 0.0) {
        // Along the axis, outside the tube.
        discard;
    }
    var at_an_end = false;
    if (abs(way.y) > 1e-12) {
        let bottom = (-1.0 - origin.y) / way.y;
        let top = (1.0 - origin.y) / way.y;
        let slab_enters = min(bottom, top);
        if (slab_enters > enters) {
            enters = slab_enters;
            at_an_end = true;
        }
        leaves = min(leaves, max(bottom, top));
    } else if (abs(origin.y) > 1.0) {
        discard;
    }
    if (enters > leaves) {
        discard;
    }
    let own = origin + way * enters;
    // As `MeshData::cylinder` lays its coordinates: round the side `u`, down it `v`; an end as the disc
    // it is.
    var normal = vec3<f32>(own.x, 0.0, own.z);
    var uv = vec2<f32>(round_the_axis(own), 0.5 - 0.5 * own.y);
    if (at_an_end) {
        normal = vec3<f32>(0.0, -sign(way.y), 0.0);
        uv = vec2<f32>(0.5 + 0.5 * own.x, 0.5 + 0.5 * own.z);
    }
    return impostor_gbuffer(in, copy, enters, normal, uv);
}
#endif

