// SceneUniforms, LightData and the core BRDF (D_GGX/V_SmithJointGGX/F_Schlick/
// compute_direct_lighting) come from gizmo::common, composed by load_shader_composed
// (native) / load_shader_composed_web (web), and what a material is comes from gizmo::material,
// shared with the G-buffer — or, composed with `CUSTOM_SURFACE`, from a game's `material_surface`
// (`custom_material::SurfaceMaterial`), lit here as the engine's own would be. The forward shader diverges from the deferred
// path only in bind-group layout: WebGPU caps groups at 4, so the CSM shadow group is
// dropped on web. That divergence is expressed at the SOURCE via the shadow defs (`SUN_SHADOWS`,
// `LOCAL_LIGHT_MAPS`, with the group and binding each is read from) and `@group(#{SKELETON_GROUP})` / `@group(#{INSTANCE_GROUP})`
// (3/4 native, 2/3 web) — never by grepping naga's reformatted output.
// Three tiers on the forward-only path, where a phone pays for code whether or not a draw takes it.
// None of the defs: a plain opaque surface, which is most of a frame. `DETAILS` adds what a draw has to
// ask for: a back face lit as one, cut-outs, LOD crossfades, its own reflectance. `LOBES` adds anisotropy,
// clear coat and subsurface. The desktop path has them all, always. Measured on an Adreno 618 whose big
// draw is one floor, twenty readings each: 103 fps on the plain tier, 89 with the details compiled in and
// nothing taking them, 84 when the floor does (and about 97 for the plain tier in that sitting). See
// `SceneState::lit_pipeline`.
#ifdef DETAILS
#import gizmo::common::{dielectric_f0, instance_keeps}
#endif
#ifdef RAIN_MAP
#import gizmo::common::{rain_exposure}
#endif
#import gizmo::common::{project, SceneUniforms, compute_direct_lighting, scene_environment, apply_fog}
#ifdef CLOUD_CUBES
#import gizmo::common::{clouds_over, cloud_shadow}
#endif
#ifdef COMPACT
#import gizmo::compact::{CompactInstance, compact_color, compact_model}
#endif
#import gizmo::fog::height_fog
// The local lights, in tiers on the forward-only path as the material is (`LightShape`): their loop only
// while a scene has one, a sized source's and a rectangle's lighting only while it has one of those. Not
// taken is not free there: on an Adreno 618 the rectangle's, tube's and sphere's branches cost a lit floor
// about 4.8 ms under one plain point light that took none of them (2026-11-13).
#ifdef LOCAL_LIGHTS
#import gizmo::common::{light_falloff, spot_cone, spot_cookie_uv, gizmo_cluster_index}
#endif
// The decals, on the forward-only path: projected over the surface before it is lit (`decaled`), read
// from their half of the cluster lists. In the decal redraw's pipelines alone (`DecalRedraw`), which draw
// a surface a second time under a decal's rectangle on the screen: in every lit pipeline while a frame
// had a decal, the code cost an Adreno 618 about 5 ms over all the lit pixels, decals or none.
#ifdef DECALS
#ifndef LOCAL_LIGHTS
#import gizmo::common::{gizmo_cluster_index}
#endif
#endif
#ifdef SIZED_LIGHTS
#import gizmo::common::{compute_sphere_lighting, compute_tube_lighting}
#endif
#ifdef RECT_LIGHTS
#import gizmo::common::{compute_rect_lighting, rotate_by_quat}
#endif
#ifdef SUN_SHADOWS
#ifdef SUN_SHADOW_PER_VERTEX
#import gizmo::common::{sun_shadow_coord, sun_shadow_lean, sun_shadow_tap, shadow_distance_fade}
#else
#import gizmo::common::{receiver_axes, sun_shadow_visibility, shadow_distance_fade}
#endif
#endif
#ifdef LOCAL_LIGHT_MAPS
#ifdef LOCAL_SHADOW_TAP
#import gizmo::common::{local_shadow_layer, local_shadow_tap}
#else
#import gizmo::common::{local_shadow_layer, local_shadow_visibility, light_source_radius}
#endif
#endif
#import gizmo::pbr_ext::{approximate_env_brdf}
#ifdef LOBES
#import gizmo::pbr_ext::{compute_direct_lighting_anisotropic, subsurface_ambient, anisotropic_reflection, coat_env_attenuation, coat_env_specular, layer_clear_coat, subsurface_light}
#endif
#import gizmo::surface::{Surface, tangent_frame, handedness_under, sway_reach, wind_sway, clip_height, clipped_away, clip_cap, rain_on, rain_ripples, ripple_footprint, wet_surface, Beads, bead_density, rain_beads, beaded}
#ifdef CUSTOM_SURFACE
#import gizmo::surface::{SurfaceInput}
#import gizmo::custom_surface::{material_surface}
#else
#import gizmo::material::{evaluate_relief, relief_at, surface_uv, baked_light}
#endif
#ifdef LOBES
#import gizmo::surface::{surface_lobes}
#endif
#ifdef PROBES
#import gizmo::reflection_probes::{probe_environment, environment_irradiance}
#endif
#ifdef ROOMS
#import gizmo::reflection_probes::{indoors}
#endif
#ifdef PROBE_BACKGROUND
#import gizmo::reflection_probes::{probe_background}
#endif
#ifdef PROBE_BOXES
#import gizmo::reflection_probes::{probe_boxes}
#endif
#ifdef IRRADIANCE
#import gizmo::irradiance::{gi_sample, gi_room}
#endif

// Inverse of a 3x3 matrix for correct normal transformation under non-uniform scale
fn inverse_transpose_3x3(m: mat3x3<f32>) -> mat3x3<f32> {
    let cross01 = cross(m[0], m[1]);
    let cross12 = cross(m[1], m[2]);
    let cross20 = cross(m[2], m[0]);
    let inv_det = 1.0 / dot(m[2], cross01);

    return mat3x3<f32>(
        cross12 * inv_det,
        cross20 * inv_det,
        cross01 * inv_det
    );
}

@group(0) @binding(0)
var<uniform> scene: SceneUniforms;

// Clustered light lists (gizmo-renderer/src/clustered.rs). On the GLOBAL group because the web
// forward pipeline has no fifth bind group to spare — see `pipeline::layouts`.
@group(0) @binding(1)
var<storage, read> cluster_table: array<vec2<u32>>;
@group(0) @binding(2)
var<storage, read> cluster_light_indices: array<u32>;

#ifdef WIREFRAME
// This draw's `WireframeColor`; alpha 0 means it has none. Group 5 because the wireframe pipeline
// has no reflection probes. Native only: the web has no line mode, and no group to spare.
@group(5) @binding(0)
var<uniform> wire_color: vec4<f32>;
#endif

#ifdef TRANSMISSION
// The frame as it stood before any glass was drawn, with its mip chain (`transmission.rs`).
@group(0) @binding(3)
var t_behind: texture_2d<f32>;
// Its depth: how far behind a surface the opaque world is (`SurfaceInput::behind_distance`).
@group(0) @binding(14)
var t_behind_depth: texture_depth_2d;
#endif
// Linear, with linear mips: it reads the frame behind glass, and the environment cube.
@group(0) @binding(4)
var s_behind: sampler;
#ifdef ENV_CUBE
// The environment, mip by roughness (`env_cube`).
@group(0) @binding(5)
var t_environment: texture_cube<f32>;
#endif
#ifdef CLOUD_CUBES
// The clouds (`gizmo_renderer::clouds`).
@group(0) @binding(5)
var t_clouds: texture_cube_array<f32>;
#endif

// The sun's cascades: the shadow group's on the desktop, group 0's on the forward-only path (a
// browser's, a phone's), which has no shadow group and builds its lit pipelines with `SUN_SHADOWS` only
// while the scene has a sun that casts (`SceneState::lit_pipeline`).
#ifdef SUN_SHADOWS
@group(#{SUN_SHADOW_GROUP}) @binding(#{SUN_SHADOW_TEXTURE_BINDING})
var t_shadow: texture_depth_2d_array;

@group(#{SUN_SHADOW_GROUP}) @binding(#{SUN_SHADOW_SAMPLER_BINDING})
var s_shadow: sampler_comparison;
#else
#ifdef RAIN_MAP
// Without a sun, for the rain map's layer of the same array (`gizmo_renderer::rain_map`).
@group(#{SUN_SHADOW_GROUP}) @binding(#{SUN_SHADOW_TEXTURE_BINDING})
var t_shadow: texture_depth_2d_array;

@group(#{SUN_SHADOW_GROUP}) @binding(#{SUN_SHADOW_SAMPLER_BINDING})
var s_shadow: sampler_comparison;
#endif
#endif

#ifdef LOCAL_LIGHT_MAPS
// The local lights' shadows (`gizmo_renderer::local_shadows`), a layer or six a light, and the spots'
// cookies (`gizmo_renderer::cookies`): the shadow group's on the desktop, group 0's on the forward-only
// path, which builds its lit pipelines with them only while a frame draws one
// (`SceneState::set_forward_local_light_maps`).
@group(#{LOCAL_LIGHT_MAP_GROUP}) @binding(#{LOCAL_SHADOW_TEXTURE_BINDING})
var t_local_shadow: texture_depth_2d_array;

@group(#{LOCAL_LIGHT_MAP_GROUP}) @binding(#{COOKIE_TEXTURE_BINDING})
var t_cookie: texture_2d_array<f32>;
@group(#{LOCAL_LIGHT_MAP_GROUP}) @binding(#{COOKIE_SAMPLER_BINDING})
var s_cookie: sampler;

#ifndef SUN_SHADOWS
#ifndef RAIN_MAP
// Their comparison sampler is the sun's, declared above only with the sun's shadow.
@group(#{SUN_SHADOW_GROUP}) @binding(#{SUN_SHADOW_SAMPLER_BINDING})
var s_shadow: sampler_comparison;
#endif
#endif
#endif

#ifdef DECALS
// One decal (`decal::GpuDecal`): world → its box's space, its tint, its texture's layer.
struct GpuDecal {
    inv_model: mat4x4<f32>,
    tint: vec4<f32>,
    layer: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}
// The decals' textures, a layer each (`decal::ForwardDecals`), the decals, and their sampler.
@group(0) @binding(15)
var t_decals: texture_2d_array<f32>;
@group(0) @binding(16)
var<storage, read> decals: array<GpuDecal>;
@group(0) @binding(17)
var s_decals: sampler;

// `decal::NO_DECAL_TEXTURE`: a decal with no texture of its own, its tint its colour.
const NO_DECAL_TEXTURE: u32 = 0xFFFFFFFFu;

// The surface with every decal of its cluster projected over its albedo, in the decals' order — what
// the deferred pass does to the G-buffer's (`decal.wgsl`), and the same projection: down the box's
// Y, its X and Z the texture's u and v, faded out towards a circle's edge, blended by alpha. The
// metallic and everything else are the surface's. `dx`/`dy` are how the position runs across the
// neighbouring pixels: the texture's mip, read inside a loop no derivative may be taken in.
fn decaled(undecaled: Surface, p: vec3<f32>, dx: vec3<f32>, dy: vec3<f32>) -> Surface {
    var surface = undecaled;
    let cluster = gizmo_cluster_index(scene.view_proj, scene.camera_pos.xyz, scene.camera_forward.xyz, scene.cluster_dims, scene.cluster_depth, p);
    let clusters = scene.cluster_dims.x * scene.cluster_dims.y * scene.cluster_dims.z;
    let range = cluster_table[cluster + clusters];
    for (var k = 0u; k < range.y; k++) {
        let decal = decals[cluster_light_indices[range.x + k]];
        let local = (decal.inv_model * vec4<f32>(p, 1.0)).xyz;
        if (any(abs(local) > vec3<f32>(0.5))) {
            continue;
        }
        let uv = local.xz + vec2<f32>(0.5);
        var colour = decal.tint;
        if (decal.layer != NO_DECAL_TEXTURE) {
            let uv_dx = (decal.inv_model * vec4<f32>(dx, 0.0)).xz;
            let uv_dy = (decal.inv_model * vec4<f32>(dy, 0.0)).xz;
            colour *= textureSampleGrad(t_decals, s_decals, uv, i32(decal.layer), uv_dx, uv_dy);
        }
        let alpha = colour.a * (1.0 - smoothstep(0.3, 0.5, distance(uv, vec2<f32>(0.5))));
        surface.albedo = mix(surface.albedo, colour.rgb, clamp(alpha, 0.0, 1.0));
    }
    return surface;
}
#endif

struct SkeletonData {
    joints: array<mat4x4<f32>, 128>, // Maksimum 128 kemik destegi
};
@group(#{SKELETON_GROUP}) @binding(0)
var<uniform> skeleton: SkeletonData;
// A crowd model's joints are its model's baked poses (`InstanceRaw::skin`, `gizmo_renderer::crowd`):
// two rows of them, blended. Every other instance's are its skeleton's own.
// Columns, four to a matrix: an Adreno 618 (driver V@0502) read a `mat4x4` array in a storage
// buffer wrongly, and every crowd character was drawn flattened across the ground.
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

struct InstanceData {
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
var<storage, read> instances: array<InstanceData>;
#ifdef COMPACT
@group(#{INSTANCE_GROUP}) @binding(1)
var<storage, read> compact: array<CompactInstance>;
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

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) normal: vec3<f32>,
    @location(3) tex_coords: vec2<f32>,
    @location(4) joint_indices: vec4<u32>,
    @location(5) joint_weights: vec4<f32>,
    @location(6) tangent: vec4<f32>,
    @location(7) lightmap_uv: vec2<f32>,
};

struct VertexOutput {
    // `@invariant`: the forward-only path's decals draw a surface a second time, `Equal` to the depth
    // its first draw left, through the shader composed with `DECALS` (`DecalRedraw`), and two
    // compositions of one vertex stage must place it alike to the bit.
    @invariant @builtin(position) clip_position: vec4<f32>,
    // RGBA: the alpha reaches a game's surface (`SurfaceInput::vertex_alpha`).
    @location(0) color: vec4<f32>,
    @location(1) normal: vec3<f32>,
    // xy: the material's UV; zw: the lightmap's (`Vertex::lightmap_uv`), in one location — this
    // shader's glass tier uses every location there is.
    @location(2) tex_coords: vec4<f32>,
    @location(3) world_position: vec3<f32>,
    @location(4) inst_albedo: vec4<f32>,
    @location(5) inst_pbr: vec4<f32>,
#ifdef DETAILS
    // The cut-out threshold and a LOD crossfade, carried in the instance's `ambient.w` — the same
    // slot `baked_lit.wgsl` reads it from. See `instance_keeps`.
    @location(6) inst_cutoff: f32,
    // `Material::specular_tint`, from `1 − optics.xyz`.
    @location(13) inst_tint: vec3<f32>,
#endif
    // `Material::emissive` — added unlit, as the deferred path adds RT5.
    @location(7) inst_emissive: vec4<f32>,  // w = F0, < 0: receives no shadows
    @location(8) tangent: vec3<f32>,
    @location(9) bitangent: vec3<f32>,
#ifdef TRANSMISSION
    @location(10) inst_glass: vec2<f32>,  // Material::transmission, Material::thickness
#endif
    // Flat, for integers an interpolated float would not hold: x = `Material::volume_transmittance`,
    // packed in `optics.w` (read by the glass tier alone, zero elsewhere); y = where the base colour
    // is (`InstanceRaw::texture.x`, `gizmo::material::base_colour`); z = what of the rain it sheds,
    // `1 − Material::porosity` in 255ths (`texture.y`); w = the height it is cut above, bit-cast
    // (`MeshRenderer::clip_above`, `clip_height`). One location for all four — the glass tier uses every
    // other one there is, and WebGL2 allows fifteen.
    @location(12) @interpolate(flat) inst_flat: vec4<u32>,
#ifdef LOBES
    @location(11) inst_coat_roughness: f32,  // Material::clear_coat_roughness
#endif
#ifdef SUN_SHADOWS
#ifdef SUN_SHADOW_PER_VERTEX
    // Where the sun's one cascade sees this point pushed off its front (`sun_shadow_coord`,
    // `sun_shadow_lean`). One location: the glass tier uses every other one there is.
    @location(14) sun_shadow: vec4<f32>,
#endif
#endif
#ifndef SUN_SHADOW_PER_VERTEX
    // The vertex's position in the model's own space, before skinning: where the rain's beads are laid
    // out (`rain_beads`), so that they ride with what they landed on. Location 14, which only the phone
    // path's per-vertex sun shadow takes — and there a bead is under a pixel anyway.
    @location(14) surface_local: vec3<f32>,
#endif
};

@vertex
fn vs_main(@builtin(instance_index) instance_idx: u32, input: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.color = input.color;
#ifdef CUSTOM_SURFACE
    // What group 1 means is the game's: see `gbuffer.wgsl`.
    out.tex_coords = vec4<f32>(input.tex_coords, input.lightmap_uv);
#else
    out.tex_coords = vec4<f32>(surface_uv(input.tex_coords), input.lightmap_uv);
#endif
    
#ifdef COMPACT
    let inst = instance_at(instance_idx);
#else
    let inst = instances[instance_idx];
#endif
    let model = mat4x4<f32>(
        inst.model_matrix_0,
        inst.model_matrix_1,
        inst.model_matrix_2,
        inst.model_matrix_3,
    );

    // Skinning Matrix (Skeletal Animation)
    // Eger joint_weights'in tamami 0 ise iskelet yok demektir, kimligi (Identity) koru.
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

    // Objenin Vertex'ini dünya evrenine taşı (Model space -> Skin space -> World space)
    let skinned_pos = skin_mat * vec4<f32>(input.position, 1.0);
    let rest_pos = model * vec4<f32>(skinned_pos.xyz, 1.0);
    // What sways is carried by the wind from where it rests, as the G-buffer's vertex stage carries it.
    let reach = sway_reach(inst.texture) * input.color.a;
    var world_pos = rest_pos;
    if (reach > 0.0) {
        let sway_normal = inverse_transpose_3x3(mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz)) * (inverse_transpose_3x3(mat3x3<f32>(skin_mat[0].xyz, skin_mat[1].xyz, skin_mat[2].xyz)) * input.normal);
        world_pos = vec4<f32>(rest_pos.xyz + wind_sway(rest_pos.xyz, sway_normal, reach, scene.wind.xyz, scene.cascade_params.z), 1.0);
    }
    out.world_position = world_pos.xyz;
#ifndef SUN_SHADOW_PER_VERTEX
    out.surface_local = input.position;
#endif
    
    // Obje veya animasyon döndürüldüğünde ışık da tepki versin (Non-uniform scale desteği ile).
    // Normaller skin uzayında da inverse-transpose ile taşınmalı — aksi halde non-uniform
    // bone scale/shear'da normal kayar. Rigid/uniform bone'da bu no-op'tur (fragment'ta
    // normalize edildiğinden ölçek zaten yok olur), yani yalnız bug-vakasını düzeltir.
    let skin_normal_mat = inverse_transpose_3x3(mat3x3<f32>(skin_mat[0].xyz, skin_mat[1].xyz, skin_mat[2].xyz));
    let skinned_normal = skin_normal_mat * input.normal;
    let normal_matrix = inverse_transpose_3x3(mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz));
    let world_normal = normal_matrix * skinned_normal;
    // A tangent is a direction on the surface, so it goes through the plain matrices, not the
    // inverse transpose.
    let skinned_tangent = skin_mat * vec4<f32>(input.tangent.xyz, 0.0);
    let model_mat3 = mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz);
    // Turned over for a mirrored instance (`handedness_under`).
    let handedness = handedness_under(input.tangent.w, model_mat3 * mat3x3<f32>(skin_mat[0].xyz, skin_mat[1].xyz, skin_mat[2].xyz));
    let frame = tangent_frame(world_normal, model_mat3 * skinned_tangent.xyz, handedness);
    out.normal = frame.N;
    out.tangent = frame.T;
    out.bitangent = frame.B;
    
    out.inst_albedo = inst.albedo_color;
    out.inst_pbr = inst.pbr;
#ifdef DETAILS
    out.inst_cutoff = inst.ambient.w;
    out.inst_tint = vec3<f32>(1.0) - inst.optics.xyz;
#endif
    out.inst_emissive = inst.emissive;
#ifdef TRANSMISSION
    out.inst_glass = inst.ambient.xy;
    out.inst_flat = vec4<u32>(0xFFFFFFu - u32(inst.optics.w), u32(inst.texture.x), u32(round(clamp(inst.texture.y, 0.0, 1.0) * 255.0)), bitcast<u32>(clip_height(inst.texture)));
#else
    out.inst_flat = vec4<u32>(0u, u32(inst.texture.x), u32(round(clamp(inst.texture.y, 0.0, 1.0) * 255.0)), bitcast<u32>(clip_height(inst.texture)));
#endif
#ifdef LOBES
    out.inst_coat_roughness = inst.ambient.z;
#endif

#ifdef SUN_SHADOWS
#ifdef SUN_SHADOW_PER_VERTEX
    out.sun_shadow = sun_shadow_coord(scene.light_view_proj[0], world_pos.xyz)
        + vec4<f32>(sun_shadow_lean(scene.light_view_proj[0], scene.cascade_params.y, scene.shadow_bias.y, frame.N), 0.0);
#endif
#endif

    // Kameraya yansıt
    out.clip_position = project(scene.view_proj, scene.camera_pos.xyz, world_pos.xyz);
    
    return out;
}

fn select_cascade(view_depth: f32) -> u32 {
    if (view_depth < scene.cascade_splits.x) { return 0u; }
    if (view_depth < scene.cascade_splits.y) { return 1u; }
    if (view_depth < scene.cascade_splits.z) { return 2u; }
    return 3u;
}

// D_GGX / V_SmithJointGGX / F_Schlick / compute_direct_lighting are imported from
// gizmo::common (see the #import at the top). Only forward-specific code stays local.

// What lights and is reflected by a surface: `scene_environment` along `dir`. On the forward-only path
// it was drawn into a cube once, mip by roughness (`env_cube`), because working it out here at every
// fragment was most of a phone's frame.
#ifdef ENV_CUBE
fn get_procedural_environment(dir: vec3<f32>, roughness: f32) -> vec3<f32> {
    let lod = clamp(roughness, 0.0, 1.0) * f32(textureNumLevels(t_environment) - 1u);
    return textureSampleLevel(t_environment, s_behind, dir, lod).rgb;
}
#else
fn get_procedural_environment(dir: vec3<f32>, roughness: f32) -> vec3<f32> {
    let sky = scene_environment(
        dir, roughness, scene.sky_zenith, scene.sky_horizon.rgb, scene.sky_ground.rgb, scene.environment_preset,
        scene.environment_preset_b, scene.environment_blend_t, scene.sun_direction,
    );
#ifdef CLOUD_CUBES
    return clouds_over(sky, dir, roughness, t_clouds, s_behind, scene.cloud_moved, scene.cloud_state, scene.sky_zenith.a,
        vec2<f32>(scene.sky_horizon.w, scene.sky_ground.w));
#else
    return sky;
#endif
}
#endif

#ifdef TRANSMISSION
// How far the opaque world behind `world_position` is along the view ray, from the depth the frame
// had before any glass was drawn; a very large number where only sky is behind.
fn behind_distance(pixel: vec2<f32>, world_position: vec3<f32>) -> f32 {
    let dims = vec2<f32>(textureDimensions(t_behind_depth));
    let p = clamp(vec2<i32>(pixel), vec2<i32>(0), vec2<i32>(dims) - vec2<i32>(1));
    let d = textureLoad(t_behind_depth, p, 0);
    if (d >= 1.0) {
        return 1.0e6;
    }
    let uv = (vec2<f32>(p) + 0.5) / dims;
    let h = scene.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    return max(distance(h.xyz / h.w, world_position), 0.0);
}
#endif

// What the material is at this fragment: the engine's own, or the game's `material_surface`.
// The scene's rain on this fragment (`Renderer::wetness`); none on glass, which water runs off.
fn rain_here(in: VertexOutput) -> vec3<f32> {
#ifdef TRANSMISSION
    if (in.inst_glass.x > 0.0) {
        return vec3<f32>(0.0);
    }
#endif
    let up = normalize(in.normal).y;
    var exposure = 1.0;
#ifdef RAIN_MAP
    // Kept off what is under cover (`rain_exposure`), on what faces up enough to take rain at all.
    if (scene.wetness.x > 0.0 && up > 0.2) {
        exposure = rain_exposure(t_shadow, s_shadow, i32(#{RAIN_LAYER}), scene.rain_view_proj, scene.rain_params, in.world_position);
    }
#endif
    return rain_on(scene.wetness, in.world_position, up, exposure, 1.0 - f32(in.inst_flat.z) / 255.0);
}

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

fn fragment_surface(in: VertexOutput, front: bool) -> Surface {
#ifdef CUSTOM_SURFACE
    var input: SurfaceInput;
    input.world_position = in.world_position;
    input.uv = in.tex_coords.xy;
    input.vertex_color = in.color.rgb;
    input.vertex_alpha = in.color.a;
    input.N = in.normal;
    input.T = in.tangent;
    input.B = in.bitangent;
    input.albedo = in.inst_albedo;
    input.roughness = in.inst_pbr.x;
    input.metallic = in.inst_pbr.y;
    input.emissive = in.inst_emissive.xyz;
    input.front_facing = front;
    input.base_layer = in.inst_flat.y;
    input.frag_coord = in.clip_position;
    input.time = scene.cascade_params.z;
    input.camera_position = scene.camera_pos.xyz;
#ifdef TRANSMISSION
    input.behind_distance = behind_distance(in.clip_position.xy, in.world_position);
#else
    input.behind_distance = -1.0;
#endif
    input.to_viewer = to_viewer(in.world_position);
    input.to_sun = to_sun();
    return material_surface(input);
#else
    return evaluate_relief(
        relief_at(in.tex_coords.xy, in.world_position, in.normal, to_viewer(in.world_position), to_sun()),
        in.inst_flat.y, in.normal, in.tangent, in.bitangent, in.color.rgb, in.inst_albedo, in.inst_pbr, in.inst_emissive.xyz,
    );
#endif
}

// Nothing but the depth: what a blended draw that shows its nearest layer alone draws first
// (`Material::single_layer`). Its pipeline writes no colour.
@fragment
fn fs_depth() {}

#ifdef DETAILS
// One entry point per blend mode, because fog means something different under each. Fog stands
// between the camera and the surface, so what reaches the screen is less of the surface and, where
// the blend lets a colour through, some of the fog. An alpha or opaque draw fades to the fog's colour.
// An additive one only fades out: adding the fog's colour would light the fog up where it stands. A
// multiplied one fades to white, which multiplies by one. A premultiplied one does both by its alpha.
const FOG_MIX: u32 = 0u;
const FOG_ADDITIVE: u32 = 1u;
const FOG_MULTIPLY: u32 = 2u;
const FOG_PREMULTIPLIED: u32 = 3u;

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return shade(in, front, FOG_MIX);
}

@fragment
fn fs_additive(in: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return shade(in, front, FOG_ADDITIVE);
}

@fragment
fn fs_multiply(in: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return shade(in, front, FOG_MULTIPLY);
}

@fragment
fn fs_premultiplied(in: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return shade(in, front, FOG_PREMULTIPLIED);
}

fn shade(in: VertexOutput, front: bool, fog_kind: u32) -> vec4<f32> {
#else
@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return shade(in);
}

fn shade(in: VertexOutput) -> vec4<f32> {
#endif
    // How the surface and its own coordinates run across neighbouring pixels, for the rain's rings on the
    // water (`rain_ripples`) and its beads (`rain_beads`) — taken first, before any pixel of the quad
    // discards.
    let world_dx = dpdx(in.world_position);
    let world_dy = dpdy(in.world_position);
    let ripple_px = ripple_footprint(world_dx, world_dy);
#ifndef SUN_SHADOW_PER_VERTEX
    let local_dx = dpdx(in.surface_local);
    let local_dy = dpdy(in.surface_local);
#endif
#ifdef SUN_SHADOWS
#ifndef SUN_SHADOW_PER_VERTEX
    // How the surface runs across neighbouring pixels, for the soft shadows (`receiver_axes`) —
    // taken first, before any pixel of the quad discards.
    let pos_dx = dpdx(in.world_position);
    let pos_dy = dpdy(in.world_position);
#endif
#endif
    // A lightmap's light (`baked_light`), sampled here with the derivatives above: further down — after the
    // shadow loops and the cut-outs — the browser's WGSL compiler (Tint) holds the sample to be in
    // non-uniform control flow and refuses the whole lit shader (every forward pipeline invalid: a page
    // that never drew a frame). Naga accepts it, so only a browser showed it.
#ifdef CUSTOM_SURFACE
    let baked = vec4<f32>(0.0);
#else
    let baked = baked_light(in.tex_coords.zw);
#endif
    // (`RAIN`: the forward-only path leaves the rain's terms out of a dry scene — `SceneState::set_forward_rain`)
#ifdef RAIN
    let rain = rain_here(in);
    let ripples = rain_ripples(scene.wetness, in.world_position, scene.cascade_params.z, ripple_px, rain);
#else
    let rain = vec3<f32>(0.0);
    let ripples = vec3<f32>(0.0);
#endif
#ifdef DETAILS
    // Cut away above `MeshRenderer::clip_above`, the inside of the cut capped (`clip_cap`). A clipped draw is
    // double-sided, so it is always on this tier.
    let clip = bitcast<f32>(in.inst_flat.w);
    if (clipped_away(in.world_position.y, clip)) {
        discard;
    }
#ifdef RAIN
    let wet = wet_surface(clip_cap(fragment_surface(in, front), front, clip), rain, ripples);
#else
    let wet = clip_cap(fragment_surface(in, front), front, clip);
#endif
#else
    // The plain tier draws front faces only. A game's surface is never built on it: only its own code
    // knows whether it cuts (`SurfaceMaterial`).
#ifdef RAIN
    let wet = wet_surface(fragment_surface(in, true), rain, ripples);
#else
    let wet = fragment_surface(in, true);
#endif
#endif
#ifdef SUN_SHADOW_PER_VERTEX
    let undecaled = wet;
#else
    // The rain's beads on a sealed surface.
    let beads = rain_beads(in.surface_local, bead_density(scene.wetness, normalize(in.normal).y, rain.z), max(length(world_dx), length(world_dy)));
    let undecaled = beaded(wet, beads, local_dx, local_dy, world_dx, world_dy);
#endif
#ifdef DECALS
    let surface = decaled(undecaled, in.world_position, world_dx, world_dy);
#else
    let surface = undecaled;
#endif
#ifdef WIREFRAME
    // `WireframeConfig::color`: one flat colour for every line, readable on any material. Alpha 0
    // means none was asked for, and the lines keep the lit colour below.
    if (wire_color.a > 0.0) {
        return vec4<f32>(wire_color.rgb, 1.0);
    }
    if ((scene.wireframe_color >> 24u) != 0u) {
        return unpack4x8unorm(scene.wireframe_color);
    }
#endif
    
#ifdef DETAILS
    let final_alpha = surface.alpha;
    // **Two thresholds, and they are different questions.** The 0.01 is a floor: a fully
    // transparent texel has nothing to contribute and shading it is waste. The material's own
    // `alpha_cutoff` is a cut-out — foliage on a quad, a pierced fence — and it says where the
    // surface simply is not. The forward path read only the floor until 2026-08-22, so a cut-out
    // material shaded here faded instead of cutting, while the same material through the G-buffer
    // or baked-lit path cut correctly. Found while building `demo/src/bin/transparency_3d.rs`.
#ifndef TRANSMISSION
    if (final_alpha < 0.01) {
        discard;
    }
#endif
    if (!instance_keeps(in.inst_cutoff, final_alpha, in.clip_position.xy)) {
        discard;
    }
    if (surface.alpha_cutoff > 0.0 && final_alpha < surface.alpha_cutoff) {
        discard;
    }

    // A back face, which a double-sided or transparent draw shows, is lit as what it is: the normal
    // points at the viewer. The G-buffer does the same.
    let N = select(-surface.N, surface.N, front);
#else
    let N = surface.N;
#endif
    let base_color = surface.base_color;
    let metallic = surface.metallic;
#ifdef TRANSMISSION
    // Light that goes through does not also scatter: the diffuse gets what is left. A metal lets
    // nothing through.
    let glass = in.inst_glass.x * (1.0 - metallic);
    // A surface over a volume (`Surface::absorption`): what comes through is dimmed by the depth of
    // the volume behind it, and the volume's own colour scatters where the light does not reach
    // through. A thin pane (no absorption) lets all of it through, tinted by its colour.
    let volume = any(surface.absorption > vec3<f32>(0.0));
    var through = vec3<f32>(1.0);
    if (volume) {
        through = exp(-surface.absorption * min(behind_distance(in.clip_position.xy, in.world_position), 1.0e3));
    }
    let albedo = surface.albedo * (vec3<f32>(1.0) - glass * through);
#else
    let albedo = surface.albedo;
#endif

    // Editor debug views, matching `deferred_lighting.wgsl`'s numbering exactly — the studio's
    // toolbar sets one uniform and must not mean two different things depending on which path
    // happens to run.
    //
    // These modes were reachable ONLY from the deferred pass, and the studio renders forward: the
    // toolbar wrote `shading_mode` every frame into a uniform this shader never read, so the
    // Normals and Albedo chips produced output byte-identical to Lit. Measured before this, at
    // 128x128: 0 of 65536 bytes differed for either.
    //
    // Placed here, before the lighting work, because that work is exactly what these views exist
    // to bypass. `shading_mode` is 0 for every non-studio caller, so the normal path pays one
    // comparison. A phone's plain surface does not even pay that: batching sends everything to the
    // `DETAILS` tier while a debug view is on.
#ifdef DETAILS
    if (scene.shading_mode == 1u) {
        return vec4<f32>(N * 0.5 + vec3<f32>(0.5), 1.0);
    }
    if (scene.shading_mode == 2u) {
        return vec4<f32>(base_color, 1.0);
    }
#endif

    // --- The sun's shadow: `sun_shadow_visibility` in `common.wgsl`, as the deferred pass takes it —
    // softened by the sun's size, faded out over the end of the covered range, pushed off the surface by
    // `ShadowSettings::normal_offset`. This path filtered 3×3 whatever the sun's size, ended its shadows
    // in a line at the covered range's edge and ignored the normal offset's multiplier, until
    // 2026-11-11. (Contact shadows stay the deferred pass's: they march the G-buffer, which a forward
    // draw has none of.)
    var shadow_visibility = 1.0;
#ifdef SUN_SHADOWS
#ifdef SUN_SHADOW_PER_VERTEX
    // The forward-only path's: one cascade, a coordinate from the vertices, one tap (`sun_shadow_tap`).
    let view_depth = dot(in.world_position - scene.camera_pos.xyz, scene.camera_forward.xyz);
    let shadow_fade = shadow_distance_fade(view_depth, scene.cascade_splits.w);
    if (scene.sun_direction.w > 0.5 && shadow_fade > 0.0 && in.inst_emissive.w >= 0.0) {
        var coord = in.sun_shadow;
#ifdef DETAILS
        // The back of a double-sided surface, which only this tier draws, is pushed off the other way:
        // the front's push there shadowed the back of a panel the sun shone straight on (84 against the
        // front's 194, 2026-11-12).
        if (!front) {
            let lean = sun_shadow_lean(scene.light_view_proj[0], scene.cascade_params.y, scene.shadow_bias.y, normalize(in.normal));
            coord -= vec4<f32>(2.0 * lean, 0.0);
        }
#endif
        shadow_visibility = mix(
            1.0,
            sun_shadow_tap(t_shadow, s_shadow, coord, N, normalize(-scene.sun_direction.xyz), scene.shadow_bias.x),
            shadow_fade,
        );
    }
#else
    // How the surface runs across neighbouring pixels — its geometry's plane, which the soft shadows
    // filter along (`receiver_axes`).
    let surface_axes = receiver_axes(pos_dx, pos_dy, N);
    let view_depth = dot(in.world_position - scene.camera_pos.xyz, scene.camera_forward.xyz);
    let shadow_fade = shadow_distance_fade(view_depth, scene.cascade_splits.w);
    // `inst_emissive.w < 0` is `MeshRenderer::receives_shadows == false`.
    if (scene.sun_direction.w > 0.5 && shadow_fade > 0.0 && in.inst_emissive.w >= 0.0) {
        let ci = select_cascade(view_depth);
        shadow_visibility = mix(
            1.0,
            sun_shadow_visibility(
                t_shadow, s_shadow, scene.light_view_proj[ci], i32(ci), scene.cascade_params.y, in.world_position, N,
                surface_axes, normalize(-scene.sun_direction.xyz), scene.shadow_bias.xy, scene.camera_forward.w,
            ),
            shadow_fade,
        );
    }
#endif
#endif

    // What the surface's own height map keeps off it (`Surface::sun_shade`).
    shadow_visibility *= 1.0 - surface.sun_shade;

#ifdef CLOUD_CUBES
    // The clouds' shadow, over the cascades' and past where they end.
    var cloud_light = 1.0;
    if (scene.sun_direction.w > 0.5 && in.inst_emissive.w >= 0.0) {
        cloud_light = cloud_shadow(in.world_position, normalize(-scene.sun_direction.xyz), t_clouds, s_behind, scene.cloud_state);
        shadow_visibility *= cloud_light;
    }
#endif

    // An unlit or sky flag only reaches this shader through the wireframe pipeline, which draws every
    // kind of surface with it. The plain tier's pipeline draws `MaterialType::Pbr` alone.
#ifdef DETAILS
    // Eger bu obje 'unlit' ise isiklari es gec
    if (in.inst_pbr.z > 1.5) {
        let view_dir = normalize(in.world_position - scene.camera_pos.xyz);
        let sky_y = view_dir.y;
        
        let sky_color = vec3<f32>(0.08, 0.28, 0.58);
        let horizon_color = vec3<f32>(0.65, 0.75, 0.85);
        let ground_color = vec3<f32>(0.15, 0.15, 0.18);

        var final_bg: vec3<f32>;
        if (sky_y > 0.0) {
            final_bg = mix(horizon_color, sky_color, sky_y);
        } else {
            final_bg = mix(horizon_color, ground_color, -sky_y);
        }
        return vec4<f32>(final_bg, 1.0);
    } else if (in.inst_pbr.z > 0.5) {
        return vec4<f32>(base_color, final_alpha);
    }
#endif

    let min_roughness = surface.roughness;
#ifdef LOBES
    // Anisotropy, clear coat and subsurface are this variant's alone: on a phone their branches cost
    // as much as if they were always taken (20 fps against 43 on an Adreno 618 with a cube and a
    // floor), so on the forward-only path only a material that uses them pays for them. See
    // `SceneState::lit_pipeline`.
    let lobes = surface_lobes(in.inst_pbr);
    let anisotropy = lobes.x;
    let clear_coat = lobes.y;
    let coat_roughness = max(in.inst_coat_roughness, 0.08);
    let subsurface = lobes.z;
    let T = normalize(in.tangent);
    let B = normalize(in.bitangent);
#endif
    let view_dir = normalize(scene.camera_pos.xyz - in.world_position);
#ifdef DETAILS
    let f0 = mix(min(vec3<f32>(dielectric_f0(in.inst_emissive.w)) * in.inst_tint, vec3<f32>(1.0)), surface.albedo, metallic);
#else
    let f0 = mix(vec3<f32>(0.04), surface.albedo, metallic);
#endif
    let NdV = max(dot(N, view_dir), 0.001);
    
    // The deferred shader's environment terms, so a surface gets the same light on either path.
    let ambient_base = vec3<f32>(0.02, 0.02, 0.025);
    var irradiance = get_procedural_environment(N, 1.0);
#ifdef PROBES
    irradiance = environment_irradiance(N, irradiance);
#endif
    irradiance += ambient_base;
#ifdef ROOMS
    irradiance = indoors(in.world_position, irradiance);
#endif
    var ambient = albedo * irradiance * (1.0 - metallic);
    // A lightmap's light (`MaterialMaps::lightmap`) stands in for the ambient and, below, the
    // irradiance volume — as `deferred_lighting.wgsl` does with what `gbuffer.wgsl` hands it.
    // (`baked` is sampled at the top of `shade`, before any branch: see there)
    if (baked.w > 0.5) {
        ambient = albedo * baked.rgb * (1.0 - metallic);
    }
#ifdef LOBES
    if (subsurface > 0.0) {
        ambient = subsurface_ambient(ambient, subsurface, albedo);
    }
#endif

    var R = reflect(-view_dir, N);
#ifdef LOBES
    if (anisotropy > 0.0) {
        R = anisotropic_reflection(R, N, T, anisotropy, min_roughness);
    }
#endif
    // With reflection probes in the scene the environment is theirs (native: group 5, the irradiance
    // volume's, decided per pixel by `probe_environment`; forward-only: group 0, decided when the
    // pipelines are built, so a background probe stands in for the sky without the sky being sampled).
#ifdef PROBE_BACKGROUND
    var env_color = probe_background(R, min_roughness);
#else
    var env_color = get_procedural_environment(normalize(mix(R, N, min_roughness)), min_roughness);
#ifdef ROOMS
    env_color = indoors(in.world_position, env_color);
#endif
#endif
#ifdef PROBES
    env_color = probe_environment(R, in.world_position, min_roughness, env_color);
#endif
#ifdef PROBE_BOXES
    env_color = probe_boxes(R, in.world_position, min_roughness, env_color);
#endif
    let env_brdf = approximate_env_brdf(NdV, min_roughness);
    var specular_ibl = env_color * (f0 * env_brdf.x + env_brdf.y);

#ifdef LOBES
    if (clear_coat > 0.0) {
        let coat_atten_env = coat_env_attenuation(NdV, clear_coat);
        ambient *= coat_atten_env;
        specular_ibl *= coat_atten_env;
#ifdef PROBE_BACKGROUND
        var coat_env = probe_background(reflect(-view_dir, N), coat_roughness);
#else
        var coat_env = get_procedural_environment(normalize(mix(reflect(-view_dir, N), N, coat_roughness)), coat_roughness);
#ifdef ROOMS
        coat_env = indoors(in.world_position, coat_env);
#endif
#endif
#ifdef PROBES
        coat_env = probe_environment(reflect(-view_dir, N), in.world_position, coat_roughness, coat_env);
#endif
#ifdef PROBE_BOXES
        coat_env = probe_boxes(reflect(-view_dir, N), in.world_position, coat_roughness, coat_env);
#endif
        specular_ibl += coat_env_specular(coat_env, NdV, coat_roughness) * clear_coat;
    }
#endif

    var total_lighting = vec3<f32>(0.0);

    if (scene.sun_direction.w > 0.5) { 
        let L = normalize(-scene.sun_direction.xyz);
        var sun_light = compute_direct_lighting(
            N, view_dir, L, albedo, min_roughness, metallic, f0,
            scene.sun_color.rgb, scene.sun_color.w, shadow_visibility
        );
#ifdef LOBES
        if (anisotropy > 0.0) {
            sun_light = compute_direct_lighting_anisotropic(
                N, view_dir, L, T, B, albedo, min_roughness, metallic, anisotropy, f0,
                scene.sun_color.rgb, scene.sun_color.w, shadow_visibility
            );
        }
        if (clear_coat > 0.0) {
            sun_light = layer_clear_coat(sun_light, N, view_dir, L, scene.sun_color.rgb, scene.sun_color.w, shadow_visibility, clear_coat, coat_roughness);
        }
        if (subsurface > 0.0) {
            // The light that goes through a surface is shadowed a step toward the sun from it, off
            // the surface's own depth in the map: as the deferred pass takes it (`deferred_lighting.wgsl`).
            var through_visibility = 1.0;
#ifdef SUN_SHADOWS
            if (shadow_fade > 0.0 && in.inst_emissive.w >= 0.0) {
#ifdef SUN_SHADOW_PER_VERTEX
                // The vertices' coordinate is pushed off the front along its normal: taken back, and
                // pushed toward the sun instead — which in the cascade is depth alone.
                let through_coord = in.sun_shadow + vec4<f32>(
                    sun_shadow_lean(scene.light_view_proj[0], scene.cascade_params.y, scene.shadow_bias.y, L)
                        - sun_shadow_lean(scene.light_view_proj[0], scene.cascade_params.y, scene.shadow_bias.y, normalize(in.normal)),
                    0.0,
                );
                through_visibility = mix(1.0, sun_shadow_tap(t_shadow, s_shadow, through_coord, L, L, scene.shadow_bias.x), shadow_fade);
#else
                let through_cascade = select_cascade(view_depth);
                through_visibility = mix(
                    1.0,
                    sun_shadow_visibility(
                        t_shadow, s_shadow, scene.light_view_proj[through_cascade], i32(through_cascade), scene.cascade_params.y, in.world_position, L,
                        surface_axes, L, scene.shadow_bias.xy, scene.camera_forward.w,
                    ),
                    shadow_fade,
                );
#endif
            }
#endif
            sun_light += subsurface_light(N, view_dir, L, albedo, metallic, subsurface) * scene.sun_color.rgb * scene.sun_color.w * through_visibility;
        }
#endif
        total_lighting += sun_light;
    }

#ifdef LOCAL_LIGHTS
    // Clustered: only this fragment's cluster's lights. `i` is still the index into `scene.lights`
    // so the body is unchanged from when it looped over every light.
    let cluster = gizmo_cluster_index(scene.view_proj, scene.camera_pos.xyz, scene.camera_forward.xyz, scene.cluster_dims, scene.cluster_depth, in.world_position);
    let cluster_range = cluster_table[cluster];
    for (var ci = 0u; ci < cluster_range.y; ci++) {
        let i = cluster_light_indices[cluster_range.x + ci];
        let light = scene.lights[i];
        let light_type = u32(light.params.y);
        let intensity = light.position.w;
        var L: vec3<f32>;
        var attenuation: f32 = 1.0;
        // What of the light reaches the surface from the light's side: what goes through the surface
        // is weighed by it, as the deferred pass has it (`local_lighting`).
        var through: f32 = 1.0;
        var window: f32 = 1.0;
        var cookie = vec3<f32>(1.0);
        if (light_type == 2u) {
            L = normalize(-light.direction.xyz);
            attenuation = 1.0;
        } else {
            let to_light = light.position.xyz - in.world_position;
            L = normalize(to_light);
            // The deferred pass's falloff, from the one function: see `light_falloff`.
            let falloff = light_falloff(length(to_light), light.color.a);
            attenuation = falloff.x;
            window = falloff.y;
            if (light_type == 1u) {
                attenuation *= spot_cone(light, -L);
#ifdef LOCAL_LIGHT_MAPS
                if (light.params.w > 0.0) {
                    cookie = textureSampleLevel(
                        t_cookie, s_cookie, spot_cookie_uv(light, in.world_position), i32(light.params.w) - 1, 0.0
                    ).rgb;
                }
#endif
            }
            through = attenuation;
#ifdef RECT_LIGHTS
            // A rectangle lights one side (`compute_rect_lighting` gates its own light).
            if (light_type == 3u && dot(-L, rotate_by_quat(light.direction, vec3<f32>(0.0, 0.0, -1.0))) <= 0.0) {
                through = 0.0;
            }
#endif
#ifdef LOCAL_LIGHT_MAPS
            // The light's shadow, as the deferred pass takes it: see `local_shadow_visibility` — or, on the
            // forward-only path, with one tap (`local_shadow_tap`).
            // `inst_emissive.w < 0` is `MeshRenderer::receives_shadows == false`.
            let shadow_layer = local_shadow_layer(scene.light_shadows[i / 4u][i % 4u], in.world_position - light.position.xyz);
            if (in.inst_emissive.w >= 0.0 && shadow_layer >= 0 && max(attenuation, window) > 0.0) {
#ifdef LOCAL_SHADOW_TAP
                let lit = local_shadow_tap(
                    t_local_shadow, s_shadow, scene.local_shadow_layers[shadow_layer].view_proj,
                    scene.local_shadow_layers[shadow_layer].params, shadow_layer, in.world_position, N, to_light,
                    scene.shadow_bias.xy,
                );
#else
                let lit = local_shadow_visibility(
                    t_local_shadow, s_shadow, scene.local_shadow_layers[shadow_layer], shadow_layer,
                    in.world_position, N, surface_axes, to_light, scene.shadow_bias.xy, light_source_radius(light),
                );
#endif
                attenuation *= lit;
                window *= lit;
#ifdef LOBES
                if (subsurface > 0.0 && through > 0.0) {
                    // A step toward the light, off the surface's own depth in the map: as for the sun.
#ifdef LOCAL_SHADOW_TAP
                    through *= local_shadow_tap(
                        t_local_shadow, s_shadow, scene.local_shadow_layers[shadow_layer].view_proj,
                        scene.local_shadow_layers[shadow_layer].params, shadow_layer, in.world_position, L, to_light,
                        scene.shadow_bias.xy,
                    );
#else
                    through *= local_shadow_visibility(
                        t_local_shadow, s_shadow, scene.local_shadow_layers[shadow_layer], shadow_layer,
                        in.world_position, L, surface_axes, to_light, scene.shadow_bias.xy, light_source_radius(light),
                    );
#endif
                }
#endif
            }
#endif
        }
        let light_rgb = light.color.rgb * cookie;
        var light_color_contrib = vec3<f32>(0.0);
#ifdef RECT_LIGHTS
        if (light_type == 3u) {
            // A rectangle light (`compute_rect_lighting`; one-sided, so it gates itself).
            light_color_contrib = compute_rect_lighting(
                N, view_dir, light.position.xyz - in.world_position, light.direction, light.params.z,
                light.params.w, albedo, min_roughness, metallic, f0, light_rgb, intensity, window
            );
        } else
#endif
#ifdef LOBES
        if (anisotropy > 0.0) {
            light_color_contrib = compute_direct_lighting_anisotropic(
                N, view_dir, L, T, B, albedo, min_roughness, metallic, anisotropy, f0,
                light_rgb, intensity, attenuation
            );
        } else
#endif
#ifdef SIZED_LIGHTS
        if (light_type == 0u && light.params.w > 0.0) {
            // A tube light (`compute_tube_lighting`).
            light_color_contrib = compute_tube_lighting(
                N, view_dir, light.position.xyz - in.world_position, light.direction.xyz, light.params.w,
                light.params.z, albedo, min_roughness, metallic, f0, light_rgb, intensity, attenuation
            );
        } else if (light_type != 2u && light.params.z > 0.0) {
            // A sphere-sourced point or spot light (`compute_sphere_lighting`).
            light_color_contrib = compute_sphere_lighting(
                N, view_dir, light.position.xyz - in.world_position, light.params.z, albedo,
                min_roughness, metallic, f0, light_rgb, intensity, attenuation
            );
        } else
#endif
        {
            light_color_contrib = compute_direct_lighting(
                N, view_dir, L, albedo, min_roughness, metallic, f0,
                light_rgb, intensity, attenuation
            );
        }
#ifdef LOBES
        if (clear_coat > 0.0) {
            light_color_contrib = layer_clear_coat(light_color_contrib, N, view_dir, L, light_rgb, intensity, attenuation, clear_coat, coat_roughness);
        }
        // What goes through the surface: a lamp behind a sail, a candle in a paper lantern.
        if (subsurface > 0.0 && through > 0.0) {
            light_color_contrib += subsurface_light(N, view_dir, L, albedo, metallic, subsurface) * light_rgb * intensity * through;
        }
#endif
        total_lighting += light_color_contrib;
    }
#endif
    
    var indirect = vec3<f32>(0.0);
#ifdef IRRADIANCE
    // The baked probe grid, as the deferred shader adds it.
    let room = gi_room(in.world_position, N);
    indirect = gi_sample(in.world_position, N) * albedo * (1.0 - metallic * room);
    ambient *= 1.0 - select(room, 0.0, baked.w > 0.5);
#endif
    if (baked.w > 0.5) {
        indirect = vec3<f32>(0.0);
    }
    var final_color = ambient + indirect + total_lighting + specular_ibl + surface.emissive;

    // We render to an Rgba16Float HDR buffer. Tone mapping is handled in post_process.wgsl.
    
#ifdef TRANSMISSION
    let alpha = 1.0;
#else
#ifdef DETAILS
    let alpha = final_alpha;
#endif
#endif
    let fog = height_fog(in.world_position, scene.camera_pos.xyz, scene.fog, scene.fog_shape);
#ifdef DETAILS
    if (fog_kind == FOG_ADDITIVE) {
        final_color *= 1.0 - fog.a;
    } else if (fog_kind == FOG_MULTIPLY) {
        final_color = mix(final_color, vec3<f32>(1.0), fog.a);
    } else if (fog_kind == FOG_PREMULTIPLIED) {
        final_color = final_color * (1.0 - fog.a) + fog.rgb * fog.a * alpha;
    } else {
        final_color = apply_fog(final_color, fog);
    }
#else
    final_color = apply_fog(final_color, fog);
#endif

#ifdef TRANSMISSION
    // After the fog: the frame behind has its own up to that surface.
    let tint = select(surface.albedo, through, volume);
    final_color += transmitted_light(in.world_position, N, view_dir, NdV, tint, f0, surface.roughness, dielectric_f0(in.inst_emissive.w), in.inst_glass.y) * glass * volume_transmittance(in.inst_flat.x);
#endif

#ifdef DETAILS
    return vec4<f32>(final_color, alpha);
#else
    return vec4<f32>(final_color, 1.0);
#endif
}

#ifdef TRANSMISSION
// What comes through: the frame behind, where the bent ray leaves the surface, as blurred as the
// surface is rough, tinted by it, less what the surface reflected on the way in.
// How much of the light behind comes through the glass's thickness, a channel at a time
// (`Material::volume_transmittance`), from its 8 bits a channel.
fn volume_transmittance(packed: u32) -> vec3<f32> {
    return vec3<f32>(f32((packed >> 16u) & 255u), f32((packed >> 8u) & 255u), f32(packed & 255u)) / 255.0;
}

fn transmitted_light(
    world_position: vec3<f32>,
    N: vec3<f32>,
    view_dir: vec3<f32>,
    NdV: f32,
    tint: vec3<f32>,
    f0: vec3<f32>,
    roughness: f32,
    dielectric: f32,
    thickness: f32,
) -> vec3<f32> {
    // F0 back to the index of refraction it came from.
    let root = sqrt(min(dielectric, 0.99));
    let ior = (1.0 + root) / (1.0 - root);
    // `refract` gives zero for total internal reflection, which leaves the ray where it entered.
    let exit = world_position + refract(-view_dir, N, 1.0 / ior) * thickness;
    let clip = scene.view_proj * vec4<f32>(exit, 1.0);
    let ndc = clip.xy / max(clip.w, 0.0001);
    let uv = clamp(vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5), vec2<f32>(0.0), vec2<f32>(1.0));
    // `surface.roughness` is floored at 0.05 for the highlight's sake; a polished pane reads level 0.
    // The blur grows with roughness squared, as a share of the picture's height.
    let blur = max(roughness - 0.05, 0.0);
    let lod = log2(max(blur * blur * f32(textureDimensions(t_behind).y), 1.0));
    let behind = textureSampleLevel(t_behind, s_behind, uv, lod).rgb;
    let fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - NdV, 5.0);
    return behind * tint * (vec3<f32>(1.0) - fresnel);
}
#endif
