// The height fog (`#import gizmo::fog::height_fog`), on its own so the post composites can put it in front of
// themselves too (`post_process::post_shader_source`): the scene's draws and the composite's fog in the display
// encoding read one function.
#define_import_path gizmo::fog

// The height fog at a surface: rgb is its colour, a how much of the surface it covers. `fog` and
// `fog_shape` are what `frame_uniforms::frame_fog` settled on for this frame. Every shader that draws
// the world goes through this, so a surface stands in the same fog on any path.
//
// It decides nothing per fragment, on purpose: which fog and which `FogMode` are the same for the whole
// frame, and a phone pays for a branch here whether or not it is taken. Two `if`s for the mode, neither
// of them taken, cost an Adreno 618 filling the screen 6 fps of 62. See `frame_fog`.
//
// Measure before making this smaller. An exponential-only copy for the plain tier, with the camera's
// `exp` worked out once a frame, has strictly less to do and read 85 fps on that phone against this
// function's 103, by two ways of counting and for no reason found.
fn height_fog(world_pos: vec3<f32>, camera_pos: vec3<f32>, fog: vec4<f32>, fog_shape: vec4<f32>) -> vec4<f32> {
    let view_vec = world_pos - camera_pos;
    let dist = length(view_vec);
    let view_dir = view_vec / max(dist, 0.0001);
    let density = fog.a;
    let falloff = fog_shape.x;

    // Volumetric analytical scattering (height-decay fog integration): `(1 - e^(-rate·dist)) / rate`
    // (`fog_shape.w` is that 1, and less in a level mirror's capture: `frame_uniforms::above_floor`)
    // along the ray. Its limit is `dist` whenever the rate is ~0: a level ray, or fog that does not thin
    // with height at all (`Fog::height_falloff == 0`), which the division would turn to NaN.
    let rate = falloff * view_dir.y;
    let level = abs(rate) < 0.000001;
    let along_ray = select((fog_shape.w - exp(-rate * dist)) / select(rate, 1.0, level), dist, level);
    // Past 64 the exponential below is 1 in an f32 anyway, and an infinity would turn to NaN in the `mix`.
    let thickness = min(density * exp(-falloff * (camera_pos.y - fog_shape.y)) * along_ray, 64.0);

    // `FogMode`: `fog_shape.z` is 0, 1 or 2, so each of these is 1 in its own mode and 0 in the others.
    let squared = 1.0 - abs(fog_shape.z - 1.0);
    let linear = max(fog_shape.z - 1.0, 0.0);
    let exponential = 1.0 - clamp(exp(-thickness * mix(1.0, thickness, squared)), 0.0, 1.0);
    let ramp = clamp((dist - fog_shape.w) / max(density - fog_shape.w, 0.001), 0.0, 1.0);
    return vec4<f32>(fog.rgb, mix(exponential, ramp, linear));
}
