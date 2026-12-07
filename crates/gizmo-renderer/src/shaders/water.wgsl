// SceneUniforms from gizmo::common. Elapsed time is `cascade_params.z` — this file read it from
// `camera_pos.w` until 2026-08-24, which is a slot `frame_uniforms.rs` fills with a constant 1.0
// and `gpu_types.rs` documents as unused. Nothing caught it because no pass had ever bound this
// pipeline: the waves were frozen at t = 1.0 in a shader nobody was drawing.
// No shadow group; skeleton/instance from #{SKELETON_GROUP}/#{INSTANCE_GROUP} (3/4 native, 2/3 web).
#import gizmo::common::{SceneUniforms, apply_fog}
#import gizmo::fog::height_fog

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
#ifdef PLANAR
    // The clip position again, for the screen coordinate of the reflection; and how much it reflects.
    @location(5) clip: vec4<f32>,
    @location(6) reflectance: f32,
#endif
};

// ── Gerstner dalga: tek dalganın pozisyon ötelemesi + analitik normal katkısı ──────
struct WaveContrib {
    disp: vec3<f32>,
    nrm: vec3<f32>,
};

fn gerstner_wave(
    dir: vec2<f32>,
    wavelength: f32,
    amplitude: f32,
    steepness: f32,
    speed: f32,
    p0: vec2<f32>,
    t: f32,
) -> WaveContrib {
    let d = normalize(dir);
    let w = 6.28318530718 / max(wavelength, 0.001); // 2π/L (dalga sayısı)
    let phi = speed * w;                             // faz hızı
    let theta = w * dot(d, p0) + phi * t;
    let c = cos(theta);
    let s = sin(theta);
    let wa = w * amplitude;
    var out: WaveContrib;
    // Yatay öteleme (steepness·A) sivri tepe/geniş vadi verir; dikey A·sin.
    out.disp = vec3<f32>(steepness * amplitude * d.x * c, amplitude * s, steepness * amplitude * d.y * c);
    // Analitik normal katkısı (GPU Gems Gerstner); taban (0,1,0) çağıranda eklenir.
    out.nrm = vec3<f32>(-d.x * wa * c, -steepness * wa * s, -d.y * wa * c);
    return out;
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

    // ── Gerstner Dalgaları (çoklu-dalga okyanus yüzeyi; sivri tepe + analitik normal) ──
    // ESKİDEN 3 üst-üste sinüs (yalnız dikey) + kaba normal vardı. Gerstner yatay öteleme de
    // yaparak gerçek okyanus tepe/vadi profili verir; normal analitik (ışık doğru kırılır).
    var pos = input.position;
    let time = scene.cascade_params.z;  // x=znear, y=1/shadowRes, z=time, w=point-caster idx+1
    let p0 = pos.xz;

    var nrm = vec3<f32>(0.0, 1.0, 0.0);
    // dir, wavelength, amplitude, steepness, speed — büyükten küçüğe dalga hiyerarşisi.
    let w1 = gerstner_wave(vec2<f32>( 1.0,  0.3), 12.0, 0.40, 0.50, 1.2, p0, time);
    let w2 = gerstner_wave(vec2<f32>(-0.7,  1.0),  7.0, 0.22, 0.55, 1.6, p0, time);
    let w3 = gerstner_wave(vec2<f32>( 0.4, -0.9),  3.5, 0.11, 0.60, 2.1, p0, time);
    let w4 = gerstner_wave(vec2<f32>( 1.0, -0.2),  1.8, 0.05, 0.70, 2.8, p0, time);
    pos += w1.disp + w2.disp + w3.disp + w4.disp;
    nrm += w1.nrm + w2.nrm + w3.nrm + w4.nrm;
    out.normal = normalize(nrm);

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

    let skinned_pos = skin_mat * vec4<f32>(pos, 1.0);
    let world_pos = model * vec4<f32>(skinned_pos.xyz, 1.0);
    let world_normal = (model * vec4<f32>(out.normal, 0.0)).xyz;
    
    out.world_position = world_pos.xyz;
    out.normal = world_normal;
    out.inst_albedo = inst.albedo_color;
    out.base_layer = u32(inst.texture.x);
    
    out.clip_position = scene.view_proj * world_pos;
#ifdef PLANAR
    out.clip = out.clip_position;
    out.reflectance = inst.ambient.x;
#endif
    
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let fog = height_fog(in.world_position, scene.camera_pos.xyz, scene.fog, scene.fog_shape);
#ifdef PLANAR
    // `PlanarReflection` on the water: group 1's texture is the capture, not a material's.
    let tex_color = vec4<f32>(1.0);
#else
    let tex_color = base_colour(in.tex_coords, in.base_layer);
#endif
    let base_color = in.inst_albedo.rgb * tex_color.rgb; // Maviimsi
    
    let N = normalize(in.normal);
    let view_dir = normalize(scene.camera_pos.xyz - in.world_position);
    
    // Su isik yansimasi (Specular - Shininess)
    let L = normalize(-scene.sun_direction.xyz);
    let reflect_dir = reflect(-L, N);
    let spec = pow(max(dot(view_dir, reflect_dir), 0.0), 32.0); // Suyun parlamasi
    
    let sun_col = scene.sun_color.xyz * scene.sun_color.w;
    
    // Physically-inspired water lighting: Diffuse response to sun + ambient light + shiny specular hotspot
    let ambient = vec3<f32>(0.15, 0.2, 0.25);
    let diffuse = max(dot(N, L), 0.0) * sun_col;
    // Fresnel: sığ (grazing) açıda gökyüzü yansıması artar → gerçek su parlaklığı/opaklığı.
    let fresnel = pow(1.0 - max(dot(N, view_dir), 0.0), 5.0);
    let sky_reflect = vec3<f32>(0.45, 0.62, 0.85);
    let water_body = base_color * (ambient + diffuse * 0.6);
#ifdef PLANAR
    // Where this fragment lands on screen, mirrored left to right (see `planar_mirror.wgsl`), pushed
    // by the wave normal so the picture breaks up. Far waves are small on screen and their normals
    // would only sparkle, so the push falls off with distance. Clamped by the sampler at the edge.
    let ndc = in.clip.xy / in.clip.w;
    let ripple = N.xz * 0.12 / (1.0 + in.clip.w * 0.04);
    let uv = vec2<f32>(1.0 - (ndc.x * 0.5 + 0.5), 0.5 - ndc.y * 0.5) + ripple;
    let reflected = textureSample(t_diffuse, s_diffuse, uv).rgb;
    let f = in.reflectance + (1.0 - in.reflectance) * fresnel;
    let lit = mix(water_body, reflected, f) + vec3<f32>(0.7, 0.9, 1.0) * spec * sun_col * 2.0;
    let body_alpha = clamp(in.inst_albedo.a * (0.7 + fresnel * 0.3), 0.0, 1.0);
    // What is reflected is on the surface: the water is opaque as far as it reflects.
    return vec4<f32>(apply_fog(lit, fog), mix(body_alpha, 1.0, f));
#else
    let final_color = water_body + sky_reflect * fresnel * 0.5 + (vec3<f32>(0.7, 0.9, 1.0) * spec * sun_col * 2.0);
    // Grazing açıda su daha yansıtıcı/opak → kenar opaklığı fresnel ile biraz artar.
    let alpha = clamp(in.inst_albedo.a * tex_color.a * (0.7 + fresnel * 0.3), 0.0, 1.0);
    return vec4<f32>(apply_fog(final_color, fog), alpha);
#endif
}
