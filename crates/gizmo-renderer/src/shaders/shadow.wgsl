// Depth into the shadow maps: the sun's cascades and a point light's six faces.
//
// Plain, it is a vertex stage alone: what a surface is does not move where it is. With `CUT_OUT` it
// has a fragment stage too, which discards where the surface is not — a cut-out's holes, a LOD
// crossfade's dither, and, composed with `CUSTOM_SURFACE`, wherever a game's surface says it is cut.
// Without it a cut-out cast its whole quad (2026-11-11).
//
// Every shadow pipeline has the same groups, so a pass binds the same ones whichever it draws with:
// 0 this pass's light, 1 the material (read only with `CUT_OUT`), 2 the skeleton, 3 the instances.

#ifdef COMPACT
#import gizmo::compact::{CompactInstance, compact_color, compact_model}
#endif
#import gizmo::surface::{sway_reach, wind_sway}
#ifdef CUT_OUT
#import gizmo::common::{instance_keeps}
#import gizmo::surface::{Surface, tangent_frame, handedness_under, clip_height, clipped_away}
#ifdef CUSTOM_SURFACE
#import gizmo::surface::{SurfaceInput}
#import gizmo::custom_surface::{material_surface}
#else
#import gizmo::material::{evaluate_surface, surface_uv}
#endif
#endif

// Mirrors `gpu_types::ShadowVsUniform`.
struct ShadowVsUniform {
    light_view_proj: mat4x4<f32>,
    // The frame's camera, for a surface whose cut depends on where it is seen from.
    camera_position: vec4<f32>,
    // x = seconds since the renderer started: the clock `SceneUniforms` carries. yzw = the frame's wind
    // (`SceneUniforms::wind.xyz`), for what sways.
    params: vec4<f32>,
};
@group(0) @binding(0) var<uniform> shadow_vs: ShadowVsUniform;

struct SkeletonData {
    joints: array<mat4x4<f32>, 128>,
};
@group(2) @binding(0) var<uniform> skeleton: SkeletonData;
// A crowd model's joints are its model's baked poses (`InstanceRaw::skin`, `gizmo_renderer::crowd`):
// two rows of them, blended. Every other instance's are its skeleton's own.
// Columns, four to a matrix, as in `shader.wgsl`: an Adreno 618 read a `mat4x4` array in a storage buffer wrongly.
@group(2) @binding(1) var<storage, read> baked_poses: array<vec4<f32>>;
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
    ambient: vec4<f32>,
    emissive: vec4<f32>,
    optics: vec4<f32>,
    // `InstanceRaw::texture`: x = 0, the material's own base colour, or one more than its layer
    // in the texture pool's array (`texture_pool`).
    texture: vec4<f32>,
    // `InstanceRaw::skin`: a crowd model's baked poses (`crowd`); x = 0 for every other instance.
    skin: vec4<f32>,
};
@group(3) @binding(0) var<storage, read> instances: array<InstanceData>;
#ifdef COMPACT
@group(3) @binding(1) var<storage, read> compact: array<CompactInstance>;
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
#ifdef CUT_OUT
    @location(6) tangent: vec4<f32>,
#endif
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
#ifdef CUT_OUT
    // RGBA: the alpha reaches a game's surface (`SurfaceInput::vertex_alpha`).
    @location(0) color: vec4<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tex_coords: vec2<f32>,
    @location(3) world_position: vec3<f32>,
    @location(4) inst_albedo: vec4<f32>,
    @location(5) inst_pbr: vec4<f32>,
    @location(6) tangent: vec3<f32>,
    @location(7) bitangent: vec3<f32>,
    @location(8) inst_emissive: vec3<f32>,
    // The instance's cut-out threshold and LOD crossfade, `instance_keeps`.
    @location(9) inst_keep: f32,
    // Where the base colour is (`InstanceRaw::texture.x`, `gizmo::material::base_colour`).
    @location(10) @interpolate(flat) base_layer: u32,
    // The height it is cut above (`MeshRenderer::clip_above`, `clip_height`): no shadow from what is not drawn.
    @location(11) @interpolate(flat) clip: f32,
#endif
};

fn inverse_transpose_3x3(m: mat3x3<f32>) -> mat3x3<f32> {
    let cross01 = cross(m[0], m[1]);
    let cross12 = cross(m[1], m[2]);
    let cross20 = cross(m[2], m[0]);
    let inv_det = 1.0 / dot(m[2], cross01);
    return mat3x3<f32>(cross12 * inv_det, cross20 * inv_det, cross01 * inv_det);
}

@vertex
fn vs_main(@builtin(instance_index) instance_idx: u32, input: VertexInput) -> VertexOutput {
#ifdef COMPACT
    let inst = instance_at(instance_idx);
#else
    let inst = instances[instance_idx];
#endif
    let model = mat4x4<f32>(inst.model_matrix_0, inst.model_matrix_1, inst.model_matrix_2, inst.model_matrix_3);

    var skin_mat = mat4x4<f32>(
        vec4<f32>(1.0, 0.0, 0.0, 0.0),
        vec4<f32>(0.0, 1.0, 0.0, 0.0),
        vec4<f32>(0.0, 0.0, 1.0, 0.0),
        vec4<f32>(0.0, 0.0, 0.0, 1.0),
    );
    if (input.joint_weights.x + input.joint_weights.y + input.joint_weights.z + input.joint_weights.w > 0.0) {
        skin_mat =
            input.joint_weights.x * skin_joint(inst.skin, input.joint_indices.x) +
            input.joint_weights.y * skin_joint(inst.skin, input.joint_indices.y) +
            input.joint_weights.z * skin_joint(inst.skin, input.joint_indices.z) +
            input.joint_weights.w * skin_joint(inst.skin, input.joint_indices.w);
    }
    let skinned_pos = skin_mat * vec4<f32>(input.position, 1.0);
    let rest_pos = model * vec4<f32>(skinned_pos.xyz, 1.0);
    // What sways casts the shadow of where the wind has carried it: the frame's wind and clock, as the
    // G-buffer's vertex stage reads them from the scene.
    let reach = sway_reach(inst.texture) * input.color.a;
    var world_pos = rest_pos;
    if (reach > 0.0) {
        let sway_normal = inverse_transpose_3x3(mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz)) * (inverse_transpose_3x3(mat3x3<f32>(skin_mat[0].xyz, skin_mat[1].xyz, skin_mat[2].xyz)) * input.normal);
        world_pos = vec4<f32>(rest_pos.xyz + wind_sway(rest_pos.xyz, sway_normal, reach, shadow_vs.params.yzw, shadow_vs.params.x), 1.0);
    }

    var out: VertexOutput;
    out.clip_position = shadow_vs.light_view_proj * world_pos;
#ifdef CUT_OUT
    out.color = input.color;
#ifdef CUSTOM_SURFACE
    out.tex_coords = input.tex_coords;
#else
    out.tex_coords = surface_uv(input.tex_coords);
#endif
    out.world_position = world_pos.xyz;
    let skin_normal_mat = inverse_transpose_3x3(mat3x3<f32>(skin_mat[0].xyz, skin_mat[1].xyz, skin_mat[2].xyz));
    let normal_mat = inverse_transpose_3x3(mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz));
    let skinned_tangent = skin_mat * vec4<f32>(input.tangent.xyz, 0.0);
    let model_mat3 = mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz);
    let handedness = handedness_under(input.tangent.w, model_mat3 * mat3x3<f32>(skin_mat[0].xyz, skin_mat[1].xyz, skin_mat[2].xyz));
    let frame = tangent_frame(normal_mat * (skin_normal_mat * input.normal), model_mat3 * skinned_tangent.xyz, handedness);
    out.normal = frame.N;
    out.tangent = frame.T;
    out.bitangent = frame.B;
    out.inst_albedo = inst.albedo_color;
    out.inst_pbr = inst.pbr;
    out.inst_emissive = inst.emissive.xyz;
    out.inst_keep = inst.ambient.w;
    out.base_layer = u32(inst.texture.x);
    out.clip = clip_height(inst.texture);
#endif
    return out;
}

#ifdef CUT_OUT
// What the material is at this fragment — as `gbuffer.wgsl` and `shader.wgsl` ask it, so a surface
// is cut in its shadow exactly where it is cut in the picture.
fn fragment_surface(in: VertexOutput, front: bool) -> Surface {
#ifdef CUSTOM_SURFACE
    var input: SurfaceInput;
    input.world_position = in.world_position;
    input.uv = in.tex_coords;
    input.vertex_color = in.color.rgb;
    input.vertex_alpha = in.color.a;
    input.N = in.normal;
    input.T = in.tangent;
    input.B = in.bitangent;
    input.albedo = in.inst_albedo;
    input.roughness = in.inst_pbr.x;
    input.metallic = in.inst_pbr.y;
    input.emissive = in.inst_emissive;
    input.front_facing = front;
    input.base_layer = in.base_layer;
    input.frag_coord = in.clip_position;
    input.time = shadow_vs.params.x;
    input.camera_position = shadow_vs.camera_position.xyz;
    input.behind_distance = -1.0;
    // No eye looks through a shadow map: the mesh casts, not its height map.
    input.to_viewer = vec3<f32>(0.0);
    input.to_sun = vec3<f32>(0.0);
    return material_surface(input);
#else
    return evaluate_surface(
        in.tex_coords, in.base_layer, in.normal, in.tangent, in.bitangent, in.color.rgb, in.inst_albedo, in.inst_pbr, in.inst_emissive,
    );
#endif
}

@fragment
fn fs_cut_out(in: VertexOutput, @builtin(front_facing) front: bool) {
    if (clipped_away(in.world_position.y, in.clip)) { discard; }
    let surface = fragment_surface(in, front);
    if (surface.alpha_cutoff > 0.0 && surface.alpha < surface.alpha_cutoff) { discard; }
    if (!instance_keeps(in.inst_keep, surface.alpha, in.clip_position.xy)) { discard; }
}
#endif
