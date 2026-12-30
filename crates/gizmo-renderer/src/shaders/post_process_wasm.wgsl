// ============================================================
// Gizmo Engine — the reduced post composite, for the browser and a phone
// ============================================================

struct FullscreenVertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) vertex_index: u32) -> FullscreenVertexOutput {
    var out: FullscreenVertexOutput;
    let x = f32(i32(vertex_index) / 2) * 4.0 - 1.0;
    let y = f32(i32(vertex_index) % 2) * 4.0 - 1.0;
    out.position = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    return out;
}

@group(0) @binding(0) var t_source: texture_2d<f32>;
@group(0) @binding(1) var s_source: sampler;

// `PostProcessParams`, `params` (group 2), the tone curves, the vignette and the dither are in
// `post_common.wgsl`, which `post_process::post_shader_source` puts in front of this file, so this
// composite gives a pixel the colour the desktop's does. What it leaves out needs a pass or a
// texture this path does not have: the motion blur of what moves (the camera's own it has).
// `adapted_exposure` and `local_exposure` are put in front with the rest (`ReducedExposure`), and do nothing
// until the game asks for them (`Renderer::set_auto_exposure`, `set_local_exposure`). The fog of war it applies, from the scene's depth; the bloom and the lens flare
// (`post_bloom.wgsl`) where the game asked for them (`Renderer::forward_only_bloom`).

/// `Renderer::tonemap_curve`, `Renderer::deband_dither`, and whether there is any vignette or film grain
/// at all, set when the pipeline is built and built again when they change
/// (`post_process::sync_composite`): constants, so a phone compiles one curve and nothing it is not using.
/// How strong a vignette or a grain is stays in `params`.
override TONEMAP_CURVE: f32 = 3.0;
override DEBAND_DITHER: bool = false;
override VIGNETTE: bool = false;
override FILM_GRAIN: bool = false;
/// Whether the lens has a chromatic aberration, a depth of field, and the shutter a motion blur
/// (`post_lens.wgsl`).
override ABERRATION: bool = false;
override DEPTH_OF_FIELD: bool = false;
override MOTION_BLUR: bool = false;
/// Whether the bloom and the lens flare are drawn.
override BLOOM: bool = false;
/// The colour look-up table's mode (`LutDomain::params`), 0 for none: what it is, its range stays a
/// parameter.
override COLOR_LUT: f32 = 0.0;

/// Whether the image has to be sRGB-encoded here, set when the pipeline is built from the surface's
/// format. A browser's canvas offers no `*-srgb` format, so on the web the surface is `bgra8unorm`
/// and the hardware encodes nothing: the linear colour went to the screen as it was, and every
/// game in the browser was darker than on the desktop. Measured on `pinbol`'s table (`#1B4F72`):
/// (1, 22, 63) in headless Chrome before, (41, 89, 125) with this on — and (40, 89, 125) in the
/// Android APK, whose Vulkan surface is sRGB and leaves this off.
override ENCODE_SRGB: bool = false;


@fragment
fn fs_composite(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let hdr = textureSample(t_source, s_source, in.uv);
    var hdr_color = hdr.rgb;
    if (ABERRATION) {
        hdr_color = aberrated(in.uv);
    }
    // The depth, where anything reads it: a phone fetches it for nothing else.
    var depth = 1.0;
    let fogged = params.display_fog_camera.w > 0.5 || params.fog_of_war[1].w > 0.5 || params.underwater > 0.5;
    if (fogged || DEPTH_OF_FIELD || MOTION_BLUR) {
        let dims = vec2<i32>(textureDimensions(t_depth, 0));
        depth = textureLoad(t_depth, min(vec2<i32>(in.uv * vec2<f32>(dims)), dims - vec2<i32>(1)), 0);
    }
    // The camera's motion alone: this path keeps no velocity of what moves in front of it.
    if (MOTION_BLUR) {
        hdr_color = smeared(in.uv, hdr_color, camera_velocity(in.uv, depth) * params.motion.x);
    }
    if (DEPTH_OF_FIELD) {
        hdr_color = depth_of_field(hdr_color, in.uv, view_distance(depth));
    }
    if (BLOOM) {
        hdr_color = bloomed(hdr_color, in.uv);
    }
    let exposure = params.exposure * adapted_exposure();
    hdr_color = local_exposure(hdr_color, in.uv, exposure);
    var color = display_mapping(
        hdr_color * exposure, COLOR_LUT, params.bloom_and_lut.z, params.bloom_and_lut.w, TONEMAP_CURVE,
        params.tonemap.y,
    );
    // A fog in the display encoding, then the fog of war, as the desktop's composite applies them: where the
    // depth says the surface is (three.js fogs a material before a strategy game's patch darkens it).
    if (fogged) {
        color = display_fog(color, in.uv, depth);
        color = underwater_fog(color, view_distance(depth));
        if (params.fog_of_war[1].w > 0.5) {
            color = fog_of_war(color, in.uv, depth, hdr.a);
        }
    }
    if (VIGNETTE) {
        color *= vignette(in.uv, params.vignette_intensity);
    }
    if (FILM_GRAIN) {
        let noise = hash12(in.position.xy) - 0.5;
        color += color * noise * params.film_grain_intensity;
    }
    if (DEBAND_DITHER) {
        color = deband(color, in.position.xy);
    }
    // An sRGB surface encodes on write; any other gets it done here.
    if (ENCODE_SRGB) {
        return vec4<f32>(linear_to_srgb(color), 1.0);
    }
    return vec4<f32>(color, 1.0);
}
