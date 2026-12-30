// Lines round what is drawn (`gizmo_renderer::outline`): a pixel is on a line where a surface beside it
// on screen stands nearer to the camera than what is at the pixel, by more than a step. So a line lies on
// what is behind an edge, right at it, and a surface loses nothing of itself to its own outline.
//
// What a pixel's own surface would be at the neighbour is taken from its plane, so a floor seen edge-on,
// metres deeper from one pixel to the next, has no lines across it.

#import gizmo::common::{SceneUniforms, apply_fog}
#import gizmo::fog::height_fog

struct OutlineParams {
    // rgb = the lines' colour, a = how much they cover
    color: vec4<f32>,
    // x = width in pixels, y = the step in metres, z = 1 while `t_lit_depth` holds this view's
    shape: vec4<f32>,
};

@group(0) @binding(0) var<uniform> scene: SceneUniforms;
@group(1) @binding(0) var t_depth: texture_depth_2d;
#ifdef LIT_DEPTH
// The depth as the lit surfaces left it, before the unlit ones: no G-buffer on the forward-only path.
@group(1) @binding(1) var t_lit_depth: texture_depth_2d;
#else
@group(1) @binding(1) var t_position_rel_camera: texture_2d<f32>;
#endif
@group(1) @binding(2) var t_depth_before: texture_depth_2d;
@group(1) @binding(3) var<uniform> params: OutlineParams;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    var pos = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4(pos[vi], 0.0, 1.0);
}

// Nothing is drawn there: infinitely far.
const NOWHERE: f32 = 1e30;

fn inside(at: vec2<i32>) -> vec2<i32> {
    return clamp(at, vec2<i32>(0), vec2<i32>(textureDimensions(t_depth)) - vec2<i32>(1));
}

// The world under a pixel's middle, at `depth`.
fn world_at(at: vec2<i32>, depth: f32) -> vec3<f32> {
    let uv = (vec2<f32>(at) + vec2(0.5)) / vec2<f32>(textureDimensions(t_depth));
    let p = scene.inv_view_proj * vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    return p.xyz / p.w;
}

// How far a depth is in front of the camera, metres. In every projection that keeps planes plane, the
// depth buffer is so too: it, and not the distance, is what changes evenly along a surface on screen.
fn distance_of(depth: f32) -> f32 {
    if (depth >= 1.0) {
        return NOWHERE;
    }
    let p = scene.inv_view_proj * vec4(0.0, 0.0, depth, 1.0);
    // (behind the far plane's vanishing point: a plane that runs on past it)
    if (p.w <= 1e-9) {
        return NOWHERE;
    }
    return dot(p.xyz / p.w - scene.camera_pos.xyz, scene.camera_forward.xyz);
}

// The smaller of two changes: across an edge one of a pixel's two neighbours is on another surface.
fn lesser(a: f32, b: f32) -> f32 {
    return select(b, a, abs(a) < abs(b));
}

// How much of the pixel at `here` is line, and where the nearest surface is that it is round: the line
// stands in the fog of that one, all along an edge behind which others end too.
fn line_at(here: vec2<i32>, layer: bool) -> vec3<f32> {
    let depth = textureLoad(t_depth, inside(here), 0);
    let width = params.shape.x;
    let reach = i32(ceil(width));
    // How its surface runs, in depth a pixel. Nothing runs on from where nothing is drawn.
    var slope = vec2(0.0);
    if (depth < 1.0) {
        let left = textureLoad(t_depth, inside(here + vec2(-1, 0)), 0);
        let right = textureLoad(t_depth, inside(here + vec2(1, 0)), 0);
        let above = textureLoad(t_depth, inside(here + vec2(0, -1)), 0);
        let below = textureLoad(t_depth, inside(here + vec2(0, 1)), 0);
        slope = vec2(lesser(right - depth, depth - left), lesser(below - depth, depth - above));
    }
    var covered = 0.0;
    var nearest = depth;
    var round = here;
    for (var y = -reach; y <= reach; y++) {
        for (var x = -reach; x <= reach; x++) {
            // The last pixel of the width in part: a width between two pixels is between the two.
            let cover = min(width + 1.0 - length(vec2(f32(x), f32(y))), 1.0);
            if (cover <= 0.0 || (x == 0 && y == 0)) {
                continue;
            }
            let at = inside(here + vec2(x, y));
            let near = textureLoad(t_depth, at, 0);
            if (near >= depth || (cover <= covered && near >= nearest)) {
                continue;
            }
            let away = distance_of(near);
            let own = distance_of(depth + dot(slope, vec2(f32(x), f32(y))));
            if (own - away <= params.shape.y) {
                continue;
            }
            if (layer) {
                // Of what blends and still hides what is behind it alone: it is nearer than all there was.
                if (near >= textureLoad(t_depth_before, at, 0)) {
                    continue;
                }
            } else {
                // Of the lit surfaces alone.
#ifdef LIT_DEPTH
                // (what is unlit in front of them changed the depth they left)
                if (params.shape.z > 0.5 && near != textureLoad(t_lit_depth, at, 0)) {
                    continue;
                }
#else
                // (an unlit line or label in front is in no G-buffer)
                let lit = textureLoad(t_position_rel_camera, at, 0);
                let lit_away = dot(lit.xyz, scene.camera_forward.xyz);
                if (abs(lit.w) < 0.5 || abs(lit_away - away) > 0.01 * away) {
                    continue;
                }
#endif
            }
            covered = max(covered, cover);
            if (near < nearest) {
                nearest = near;
                round = at;
            }
        }
    }
    return vec3(covered, vec2<f32>(round));
}

fn drawn(here: vec2<i32>, layer: bool) -> vec4<f32> {
    let found = line_at(here, layer);
    if (found.x <= 0.0) {
        discard;
    }
    // In the fog its surface stands in.
    let at = vec2<i32>(found.yz);
    let world = world_at(at, textureLoad(t_depth, at, 0));
    let fog = height_fog(world, scene.camera_pos.xyz, scene.fog, scene.fog_shape);
    return vec4(apply_fog(params.color.rgb, fog), params.color.a * found.x);
}

@fragment
fn fs_surfaces(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return drawn(vec2<i32>(at.xy), false);
}

@fragment
fn fs_layers(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return drawn(vec2<i32>(at.xy), true);
}
