#define_import_path gizmo::reflection_probes

// Reflection probes, shared by the deferred lighting pass and the forward (transparent) pass. On the
// desktop the bind group is the irradiance volume's (bindings 0–1 are its grid; 2–4 are these), bound
// at `REFLECTION_GROUP`: 3 in the deferred pass, 5 in the forward one. On the forward-only path, which
// has no group to spare, they are group 0's bindings 6–8 (`pipeline::shaders::web_render_defs`).
// Up to four captures of
// the scene in one prefiltered cube array, slot i = probe i. Header = [count, max_mip, background
// slot or −1, environment map's slot + 1 or 0]; per slot: origin = [position, has box], box_min = [min, blend distance],
// box_max = [max, intensity]. With no probes `probe_environment` returns the sky it is given,
// unchanged — frames are bit-identical to before probes existed.
struct ProbeSlot {
    origin: vec4<f32>,
    box_min: vec4<f32>,
    box_max: vec4<f32>,
};
// A room the sky does not light (`interior.rs`): its axes, each with the centre's distance along it.
struct Room {
    axis_x: vec4<f32>,
    axis_y: vec4<f32>,
    axis_z: vec4<f32>,
    // [half extents, blend distance]
    size: vec4<f32>,
    ambient: vec4<f32>,
};
struct Reflections {
    header: vec4<f32>,
    probes: array<ProbeSlot, 4>,
    // `[count, 0, 0, 0]`.
    room_header: vec4<f32>,
    rooms: array<Room, 4>,
};
@group(#{REFLECTION_GROUP}) @binding(#{REFLECTION_TEXTURE_BINDING}) var t_reflection: texture_cube_array<f32>;
@group(#{REFLECTION_GROUP}) @binding(#{REFLECTION_SAMPLER_BINDING}) var s_reflection: sampler;
@group(#{REFLECTION_GROUP}) @binding(#{REFLECTION_UNIFORM_BINDING}) var<uniform> reflections: Reflections;

// Box-projected parallax for slot `i`: trace the reflected ray from the surface to the box's far
// wall, and look the cube up toward where it lands as seen from the probe.
fn box_projected(i: u32, r: vec3<f32>, world_pos: vec3<f32>) -> vec3<f32> {
    let p = reflections.probes[i];
    let safe_r = select(r, vec3<f32>(1e-6), abs(r) < vec3<f32>(1e-6));
    let to_hi = (p.box_max.xyz - world_pos) / safe_r;
    let to_lo = (p.box_min.xyz - world_pos) / safe_r;
    let far = max(to_hi, to_lo);
    let dist = min(min(far.x, far.y), far.z);
    return world_pos + r * dist - p.origin.xyz;
}

// The sky's light at `world_pos`, or the room's where a room stands around it. With no rooms it is the
// light it is given, unchanged.
fn indoors(world_pos: vec3<f32>, light: vec3<f32>) -> vec3<f32> {
    var out = light;
    let count = u32(reflections.room_header.x);
    for (var i = 0u; i < count; i = i + 1u) {
        let room = reflections.rooms[i];
        let p = vec3<f32>(
            dot(room.axis_x.xyz, world_pos) - room.axis_x.w,
            dot(room.axis_y.xyz, world_pos) - room.axis_y.w,
            dot(room.axis_z.xyz, world_pos) - room.axis_z.w,
        );
        let d = room.size.xyz - abs(p);
        out = mix(out, room.ambient.rgb, clamp(min(min(d.x, d.y), d.z) / room.size.w, 0.0, 1.0));
    }
    return out;
}

// The reflected environment along `r` at `world_pos`, for a surface of `roughness`.
//
// Boxed probes are LOCAL: each weighs in only inside its box, fading in over its blend distance
// from the walls, through box-projected parallax. Their weights are normalised when they overlap
// past 1 (a doorway between two rooms is a blend of both). Whatever weight the boxes leave over
// is filled by the BACKGROUND — the first probe without a box, looked up by direction, or the
// procedural `sky` if there is none.
//
// Which of those a scene has is the same for a whole frame, and the forward-only path decides it when
// it builds its pipelines instead: `PROBE_BACKGROUND` reads `probe_background` in place of the sky, so
// the sky is never worked out, and `PROBE_BOXES` adds `probe_boxes`, so a scene without boxes runs no
// loop (`SceneState::set_forward_reflections`). A phone pays per fragment for a branch it never takes.
fn probe_environment(r: vec3<f32>, world_pos: vec3<f32>, roughness: f32, sky: vec3<f32>) -> vec3<f32> {
    let count = u32(reflections.header.x);
    if (count == 0u) {
        return sky;
    }
    var background = sky;
    if (i32(reflections.header.z) >= 0) {
        background = probe_background(r, roughness);
    }
    return probe_boxes(r, world_pos, roughness, background);
}

// The background probe along `r`. Only for a scene that has one (`header.z` ≥ 0).
fn probe_background(r: vec3<f32>, roughness: f32) -> vec3<f32> {
    let bg = i32(reflections.header.z);
    return textureSampleLevel(t_reflection, s_reflection, r, bg, roughness * reflections.header.y).rgb
        * reflections.probes[bg].box_max.w;
}

// The boxed probes along `r` at `world_pos`, over `under` where they leave weight.
fn probe_boxes(r: vec3<f32>, world_pos: vec3<f32>, roughness: f32, under: vec3<f32>) -> vec3<f32> {
    let count = u32(reflections.header.x);
    let lod = roughness * reflections.header.y;
    var local = vec3<f32>(0.0);
    var weight = 0.0;
    for (var i = 0u; i < count; i = i + 1u) {
        let p = reflections.probes[i];
        if (p.origin.w > 0.5) {
            let d = min(world_pos - p.box_min.xyz, p.box_max.xyz - world_pos);
            let inside = min(min(d.x, d.y), d.z);
            if (inside > 0.0) {
                let w = clamp(inside / p.box_min.w, 0.0, 1.0);
                let dir = box_projected(i, r, world_pos);
                local += textureSampleLevel(t_reflection, s_reflection, dir, i, lod).rgb * p.box_max.w * w;
                weight += w;
            }
        }
    }
    if (weight > 1.0) {
        local = local / weight;
        weight = 1.0;
    }
    return local + under * (1.0 - weight);
}

// The diffuse from an `EnvironmentMap`, along the normal: the blurriest mip of its slot. Otherwise the
// sky it is given.
fn environment_irradiance(n: vec3<f32>, sky: vec3<f32>) -> vec3<f32> {
    let slot = i32(reflections.header.w) - 1;
    if (slot < 0) {
        return sky;
    }
    return textureSampleLevel(t_reflection, s_reflection, n, slot, reflections.header.y).rgb
        * reflections.probes[slot].box_max.w;
}

// What an `EnvironmentMap` shows along a view ray, sharp.
fn environment_background(direction: vec3<f32>) -> vec3<f32> {
    let slot = i32(reflections.header.w) - 1;
    if (slot < 0) {
        discard;
    }
    return textureSampleLevel(t_reflection, s_reflection, direction, slot, 0.0).rgb
        * reflections.probes[slot].box_max.w;
}
