// Screen-Space Ambient Occlusion.
// Reads world-space normals and positions from the G-buffer, samples a
// hemisphere oriented along the surface normal, and outputs an AO factor — in `w`, with the point it is the
// factor of (camera-relative) in `xyz`, for the two passes that keep to one surface: they read a texel
// whole where they read a factor from here and its point from the G-buffer, a texture four times the size.

// SceneUniforms shared from gizmo::common (composed by load_shader_composed). SSAO binds
// the global uniform (scene.global_bind_group) and reads only view_proj / camera_pos.
#import gizmo::common::{SceneUniforms}

struct SsaoKernel {
    samples: array<vec4<f32>, 64>,
    // x = sampling radius (metres), y = depth bias — `SsaoState::set_shape`. z = how many of the
    // samples to take — `SsaoState::set_quality`.
    shape: vec4<f32>,
};

@group(0) @binding(0) var<uniform> scene: SceneUniforms;

@group(1) @binding(0) var t_normal:   texture_2d<f32>;
@group(1) @binding(1) var t_position_rel_camera: texture_2d<f32>;
@group(1) @binding(2) var t_noise:    texture_2d<f32>;
@group(1) @binding(3) var s_gbuf:     sampler;
@group(1) @binding(4) var s_noise:    sampler;
@group(1) @binding(5) var<uniform>   kernel: SsaoKernel;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    var pos = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4(pos[vi], 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let iuv = vec2<i32>(i32(frag_coord.x) * 2, i32(frag_coord.y) * 2);

    let pos_samp = textureLoad(t_position_rel_camera, iuv, 0);
    // Sky or unlit: fully lit. A baked-lit surface (`.w` above 150, `common.wgsl`'s `BAKED_SURFACE`)
    // too — the lighting leaves it alone, its baked light has its occlusion — so its texels cost nothing
    // here; it still occludes the surfaces round it.
    // (`w` below zero: nothing was drawn here.)
    if (abs(pos_samp.w) < 0.5) { return vec4(0.0, 0.0, 0.0, -1.0); }
    if (abs(pos_samp.w) > 150.0) { return vec4(pos_samp.xyz, 1.0); }

    // The G-buffer stores position relative to the camera (see gbuffer.wgsl). Everything below
    // — the kernel offset, the `view_proj` projection, the distance comparisons — is world-space
    // maths, so it goes back into world space here. This shader binds that target as `t_position_rel_camera`
    // rather than `t_position_rel_camera`, which is how it, and `taa.wgsl`, were missed when the
    // convention changed.
    let world_pos = pos_samp.xyz + scene.camera_pos.xyz;
    let N = normalize(textureLoad(t_normal, iuv, 0).xyz);

    let dims = vec2<f32>(textureDimensions(t_position_rel_camera));

    // Tile the 4×4 noise texture across the screen for random hemisphere rotation
    let noise_uv  = (frag_coord.xy * 2.0) / 4.0;
    let rnd_vec   = normalize(textureSample(t_noise, s_noise, noise_uv).xyz * 2.0 - 1.0);

    // Gram-Schmidt: build TBN aligned with the world-space surface normal
    let T   = normalize(rnd_vec - N * dot(rnd_vec, N));
    let B   = cross(N, T);
    let TBN = mat3x3<f32>(T, B, N);

    let radius = kernel.shape.x; // world-space sampling radius (metres)
    let bias   = kernel.shape.y; // prevent self-occlusion

    var occlusion = 0.0;
    // Samples that landed somewhere this pixel can be compared with. One off the screen or in the
    // sky says nothing, and counting it as "not occluded" lit every edge of the frame.
    var taken = 0.0;
    let sample_count = u32(kernel.shape.z);
    for (var i = 0u; i < sample_count; i++) {
        // Transform kernel sample from tangent space to world space
        let w_samp = world_pos + TBN * kernel.samples[i].xyz * radius;

        // Project world-space sample to screen
        let clip = scene.view_proj * vec4(w_samp, 1.0);
        if (clip.w <= 0.001) { continue; }
        let ndc = clip.xyz / clip.w;
        let suv = vec2(ndc.x * 0.5 + 0.5, ndc.y * -0.5 + 0.5);
        if (any(suv < vec2(0.0)) || any(suv > vec2(1.0))) { continue; }

        // Look up the actual geometry at that screen position
        let siuv     = vec2<i32>(i32(suv.x * dims.x), i32(suv.y * dims.y));
        let occ_samp = textureLoad(t_position_rel_camera, siuv, 0);
        if (abs(occ_samp.w) < 0.5) { continue; }
        taken += 1.0;

        // Compare camera distances to detect occlusion. `occ_samp` is camera-relative, so its
        // own length already *is* the camera distance — subtracting the camera again would count
        // it twice.
        let occ_pos  = occ_samp.xyz + scene.camera_pos.xyz;
        let occ_dist = length(occ_samp.xyz);
        let s_dist   = length(w_samp       - scene.camera_pos.xyz);

        // Range falloff: an occluder within the radius counts whole, one past twice the radius not at
        // all. It was `smoothstep(0, 1, radius / distance)`, whose tail never ends — an occluder 2 m
        // away still counted 16 % at the default 0.5 m — so every near object laid a faint halo on
        // whatever was far behind it, and the blur spread that halo onto the object's own edge.
        let range = 1.0 - smoothstep(radius, 2.0 * radius, length(world_pos - occ_pos));
        // In front of the sample, and above this surface's plane. Without the second a flat floor
        // occludes itself: the position read back is the nearest pixel's, not the exact point, and
        // near the horizon that is enough to put the floor in front of a sample lying on it.
        if (occ_dist <= s_dist - bias && dot(occ_pos - world_pos, N) > bias) {
            occlusion += range;
        }
    }

    let ao = 1.0 - (occlusion / max(taken, 1.0));
    return vec4(pos_samp.xyz, ao);
}
