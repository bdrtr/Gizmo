// The frame's depth as a pyramid, for `impostor_cull.wgsl`'s test of what is hidden: level 0 half the
// frame's size, each texel of a level the farthest depth of the (up to) four below it. The far end of the
// depth is 1, so the farthest is the largest.

@group(0) @binding(0) var depth_below: texture_depth_2d;
@group(0) @binding(1) var level_below: texture_2d<f32>;
@group(0) @binding(2) var level: texture_storage_2d<r32float, write>;

// Level 0, from the frame's depth: each texel the farthest of the four pixels below it (of one or two
// at an odd edge).
@compute @workgroup_size(8, 8)
fn depth_pyramid(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(level);
    if (any(id.xy >= size)) {
        return;
    }
    let below = vec2<i32>(textureDimensions(depth_below)) - 1;
    let at = vec2<i32>(id.xy) * 2;
    let farthest = max(
        max(textureLoad(depth_below, min(at, below), 0), textureLoad(depth_below, min(at + vec2<i32>(1, 0), below), 0)),
        max(textureLoad(depth_below, min(at + vec2<i32>(0, 1), below), 0), textureLoad(depth_below, min(at + 1, below), 0)),
    );
    textureStore(level, vec2<i32>(id.xy), vec4<f32>(farthest, 0.0, 0.0, 0.0));
}

// A level from the one below.
@compute @workgroup_size(8, 8)
fn pyramid_level(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(level);
    if (any(id.xy >= size)) {
        return;
    }
    let below = vec2<i32>(textureDimensions(level_below)) - 1;
    let at = vec2<i32>(id.xy) * 2;
    let farthest = max(
        max(textureLoad(level_below, min(at, below), 0).r, textureLoad(level_below, min(at + vec2<i32>(1, 0), below), 0).r),
        max(textureLoad(level_below, min(at + vec2<i32>(0, 1), below), 0).r, textureLoad(level_below, min(at + 1, below), 0).r),
    );
    textureStore(level, vec2<i32>(id.xy), vec4<f32>(farthest, 0.0, 0.0, 0.0));
}
