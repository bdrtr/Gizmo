// SceneUniforms from gizmo::common. No shadow group (unlit doesn't sample shadows);
// skeleton/instance group indices come from #{SKELETON_GROUP}/#{INSTANCE_GROUP} (3/4 native,
// 2/3 web) so the 4-bind-group WebGPU schema works without text surgery.
#import gizmo::common::{project, SceneUniforms}
#ifdef COMPACT
#import gizmo::compact::{CompactInstance, compact_color, compact_model}
#endif
// `KEEPS`: this draw may discard, for a cut-out or a LOD crossfade. Apart, because a shader that can
// discard costs a phone's depth optimisations whether or not it does.
#ifdef KEEPS
#import gizmo::common::{instance_keeps}
#import gizmo::surface::{clip_height, clipped_away}
#endif

@group(0) @binding(0)
var<uniform> scene: SceneUniforms;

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
#ifdef COMPACT
@group(#{INSTANCE_GROUP}) @binding(1)
var<storage, read> compact: array<CompactInstance>;
// What `index` draws: the view's instance, or a set's; of a compact set's copies, what they share with the
// copy's own place and colour (`gizmo::compact`).
fn instance_at(index: u32) -> InstanceRaw {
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
    // RGBA: an unlit surface takes the vertex colour's alpha too (a soft-edged glow pad, a fading
    // trail), as three.js's `MeshBasicMaterial` with vertex colours does.
    @location(1) color: vec4<f32>,
    @location(2) normal: vec3<f32>,
    @location(3) tex_coords: vec2<f32>,
    @location(4) joint_indices: vec4<u32>,
    @location(5) joint_weights: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) tex_coords: vec2<f32>,
    @location(2) inst_albedo: vec4<f32>,
    // Where the base colour is (`InstanceRaw::texture.x`, `base_colour`).
    @location(4) @interpolate(flat) base_layer: u32,
#ifdef KEEPS
    @location(3) inst_keep: f32,
    // The fragment's height and the height it is cut above (`MeshRenderer::clip_above`).
    @location(5) world_y: f32,
    @location(6) @interpolate(flat) clip: f32,
#endif
};

@vertex
fn vs_main(@builtin(instance_index) instance_idx: u32, input: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.color = input.color;
    out.tex_coords = input.tex_coords;
    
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
    out.inst_albedo = inst.albedo_color;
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

    let skinned_pos = skin_mat * vec4<f32>(input.position, 1.0);
    let world_pos = model * vec4<f32>(skinned_pos.xyz, 1.0);
    
    out.inst_albedo = inst.albedo_color;
    out.base_layer = u32(inst.texture.x);
    out.clip_position = project(scene.view_proj, scene.camera_pos.xyz, world_pos.xyz);
#ifdef KEEPS
    out.inst_keep = inst.ambient.w;
    out.world_y = world_pos.y;
    out.clip = clip_height(inst.texture);
#endif
    
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let tex_color = base_colour(in.tex_coords, in.base_layer);
#ifdef KEEPS
    if (!instance_keeps(in.inst_keep, tex_color.a * in.inst_albedo.a, in.clip_position.xy)) {
        discard;
    }
    if (clipped_away(in.world_y, in.clip)) {
        discard;
    }
#endif
    let base_color = in.inst_albedo.rgb * tex_color.rgb;
    
    var v_color = in.color;
    // No colour at all (all zeros) is white and opaque; black RGB is white as it always was here.
    if (length(v_color.rgb) < 0.0001) {
        v_color = vec4<f32>(1.0, 1.0, 1.0, select(v_color.a, 1.0, v_color.a < 0.0001));
    }
    // Düz rengini doğrudan döndür (Işıklandırma devre dışı)
    let final_color = v_color.rgb * base_color;
    return vec4<f32>(final_color, in.inst_albedo.a * tex_color.a * v_color.a);
}
