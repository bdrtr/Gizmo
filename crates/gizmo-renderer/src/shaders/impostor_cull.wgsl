// Which of a compact set's impostors a frame draws (`crate::impostor_cull`): in two steps, so that none
// that shows is left out, and the copies behind others cost no more than their test.
//
// The first step: the copies seen the last time, still in view, are copied to the front of `culled`,
// and drawn. Then the depth they and the rest of the frame left is made into a pyramid
// (`depth_pyramid.wgsl`), each texel the farthest of the four below it. The second: every copy is
// tested against it, and marked seen or not for the next time; one seen that the first did not draw is
// copied after them, and drawn.
//
// A copy is hidden where the nearest depth of its shape, what its quad is drawn at (`gbuffer.wgsl`'s
// `nearest_depth`), is farther than the farthest depth drawn anywhere its shape could cover. Whatever
// the marks say, a copy that shows is drawn by one step or the other; they only say which.
//
// Each step is three dispatches: `*_mark` decides which copies it draws, and counts them a workgroup at
// a time; `*_count` (one workgroup) sums the counts up, into where each workgroup's copies go; `*_write`
// writes them there. So the copies drawn are in their own order, as the set has them, and the picture
// is the same every time: counted in one by one, as the GPU happened to run them, where two copies are
// at the same depth the one drawn first would show, now one and now the other.

#import gizmo::common::{SceneUniforms}
#import gizmo::compact::{CompactInstance, compact_model}

@group(0) @binding(0) var<uniform> scene: SceneUniforms;

struct InstanceData {
    model_matrix_0: vec4<f32>,
    model_matrix_1: vec4<f32>,
    model_matrix_2: vec4<f32>,
    model_matrix_3: vec4<f32>,
    albedo_color:   vec4<f32>,
    pbr:            vec4<f32>,
    ambient: vec4<f32>,
    emissive: vec4<f32>,
    optics: vec4<f32>,
    texture: vec4<f32>,
    skin: vec4<f32>,
};

// A draw's arguments, as `draw_indirect` reads them: four vertices, and the copies counted.
struct Draw {
    vertex_count: u32,
    instance_count: u32,
    first_vertex: u32,
    first_instance: u32,
};

struct Draws {
    first: Draw,
    second: Draw,
};

struct Set {
    // How many copies it has.
    count: u32,
    // 1 where they are cylinders, 0 where they are spheres (`Impostor`).
    cylinder: u32,
};

// The set's own instance, whose model every copy's is applied to; its copies.
@group(1) @binding(0) var<storage, read> instances: array<InstanceData>;
@group(1) @binding(1) var<storage, read> copies: array<CompactInstance>;
// What the frame draws of them: those of the first step, then those of the second, and past them one
// not drawn.
@group(1) @binding(2) var<storage, read_write> culled: array<CompactInstance>;
// A copy's marks: `SEEN`, `FIRST`, `SECOND`.
@group(1) @binding(3) var<storage, read_write> marks: array<u32>;
@group(1) @binding(4) var<storage, read_write> draws: Draws;
@group(1) @binding(5) var<uniform> of_set: Set;
// Each workgroup's count of the copies a step draws (`*_mark`), then where in `culled` they go
// (`*_count`).
@group(1) @binding(6) var<storage, read_write> counts: array<u32>;

// Seen the last time its set was culled.
const SEEN: u32 = 1u;
// Drawn by this frame's first step.
const FIRST: u32 = 2u;
// Drawn by its second.
const SECOND: u32 = 4u;

// What depth was drawn, as a pyramid: level 0 half the frame's size, each texel the farthest depth of
// the (up to) four below it.
@group(2) @binding(0) var pyramid: texture_2d<f32>;
// x, y: the frame's size in pixels; z: the pyramid's levels.
@group(2) @binding(1) var<uniform> frame: vec4<u32>;

const GROUP: u32 = 256u;

// The copy a thread tests: dispatches are two-dimensional, past 65535 groups.
fn copy_of(id: vec3<u32>, groups: vec3<u32>) -> u32 {
    return id.x + id.y * groups.x * GROUP;
}

// Its workgroup, counted as its copies are.
fn group_of(id: vec3<u32>, groups: vec3<u32>) -> u32 {
    return id.x + id.y * groups.x;
}

// How many workgroups the set's copies take.
fn group_count() -> u32 {
    return (of_set.count + GROUP - 1u) / GROUP;
}

// As `gbuffer.wgsl`'s.
fn reach_of(a: vec3<f32>, b: vec3<f32>, c: vec3<f32>) -> f32 {
    let ab = abs(dot(a, b));
    let bc = abs(dot(b, c));
    let ca = abs(dot(c, a));
    return sqrt(max(max(dot(a, a) + ab + ca, dot(b, b) + ab + bc), dot(c, c) + bc + ca));
}

// As `gbuffer.wgsl`'s: what a copy's quad is drawn at, and no pixel of it is nearer.
fn nearest_depth(a: vec3<f32>, b: vec3<f32>, reach: f32) -> f32 {
    let eye = scene.camera_pos.xyz;
    let forward = normalize(scene.camera_forward.xyz);
    let nearest = min(dot(a - eye, forward), dot(b - eye, forward)) - reach;
    let ahead = nearest - reach * 0.001 - abs(nearest) * 1e-5;
    let clip = scene.view_proj * vec4<f32>(eye + forward * ahead, 1.0);
    return select(0.0, max(clip.z / clip.w, 0.0), clip.w > 0.0);
}

// The segment a copy's shape lies within `reach` of, as `gbuffer.wgsl`'s `impostor_vertex` has it.
struct Shape {
    a: vec3<f32>,
    b: vec3<f32>,
    reach: f32,
};

fn shape_of(index: u32) -> Shape {
    let own = instances[0];
    let model = mat4x4<f32>(own.model_matrix_0, own.model_matrix_1, own.model_matrix_2, own.model_matrix_3)
        * compact_model(copies[index]);
    let m = mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz);
    let centre = model[3].xyz;
    if (of_set.cylinder != 0u) {
        return Shape(centre - m[1], centre + m[1], reach_of(m[0], m[2], vec3<f32>(0.0)));
    }
    return Shape(centre, centre, reach_of(m[0], m[1], m[2]));
}

// Whether the shape is within the view's six planes, the rows of its matrix summed: the ball about it
// wholly outside one of them, it is not.
fn in_view(shape: Shape) -> bool {
    let centre = (shape.a + shape.b) * 0.5;
    let radius = length(shape.b - shape.a) * 0.5 + shape.reach;
    let m = transpose(scene.view_proj);
    // left, right, bottom, top, near (depth from 0), far
    let planes = array<vec4<f32>, 6>(m[3] + m[0], m[3] - m[0], m[3] + m[1], m[3] - m[1], m[2], m[3] - m[2]);
    for (var i = 0; i < 6; i++) {
        let p = planes[i];
        if (dot(p.xyz, centre) + p.w < -radius * length(p.xyz)) {
            return false;
        }
    }
    return true;
}

// Whether all that the shape could cover is behind what is drawn: its nearest depth farther than the
// farthest in each pyramid texel under the box about its two ends' balls. Not where any corner of the
// box is not in front of the eye.
fn hidden(shape: Shape) -> bool {
    let box_low = min(shape.a, shape.b) - shape.reach;
    let box_high = max(shape.a, shape.b) + shape.reach;
    var low = vec2<f32>(3.0e38);
    var high = vec2<f32>(-3.0e38);
    for (var corner = 0u; corner < 8u; corner++) {
        let side = vec3<f32>(f32(corner & 1u), f32((corner >> 1u) & 1u), f32(corner >> 2u));
        let clip = scene.view_proj * vec4<f32>(mix(box_low, box_high, side), 1.0);
        if (clip.w <= 1e-6) {
            return false;
        }
        let ndc = clip.xy / clip.w;
        low = min(low, ndc);
        high = max(high, ndc);
    }
    let size = vec2<f32>(frame.xy);
    // The pixels whose centres the box covers, and some: from the top left, as the frame's are.
    let top_left = vec2<f32>(low.x, -high.y) * 0.5 + 0.5;
    let bottom_right = vec2<f32>(high.x, -low.y) * 0.5 + 0.5;
    let start = vec2<u32>(clamp(floor(top_left * size), vec2<f32>(0.0), size - 1.0));
    let end = vec2<u32>(clamp(floor(bottom_right * size), vec2<f32>(0.0), size - 1.0));
    // The finest level whose texels are at least half as wide as what is covered, which spans three of
    // them at most each way: a texel of level `step - 1` is `1 << step` pixels wide.
    let wide = max(end.x - start.x, end.y - start.y) + 1u;
    let step = select(firstLeadingBit(wide - 1u), 1u, wide < 3u);
    if (step > frame.z) {
        return false;
    }
    let level = i32(step) - 1;
    let a = start >> vec2<u32>(step);
    let b = end >> vec2<u32>(step);
    var farthest = 0.0;
    for (var y = a.y; y <= b.y; y++) {
        for (var x = a.x; x <= b.x; x++) {
            farthest = max(farthest, textureLoad(pyramid, vec2<u32>(x, y), level).r);
        }
    }
    return nearest_depth(shape.a, shape.b, shape.reach) > farthest;
}

// Which of a workgroup's threads keep their copy, a bit each.
var<workgroup> kept: array<atomic<u32>, 8>;
var<workgroup> sums: array<u32, GROUP>;

// Marks in `kept` whether this thread `keep`s its copy, and returns how many of the threads before it
// keep theirs. Every thread of the group calls it.
fn kept_before(keep: bool, local: u32) -> u32 {
    if (local < 8u) {
        atomicStore(&kept[local], 0u);
    }
    workgroupBarrier();
    let word = local / 32u;
    if (keep) {
        atomicOr(&kept[word], 1u << (local % 32u));
    }
    workgroupBarrier();
    var before = countOneBits(atomicLoad(&kept[word]) & ((1u << (local % 32u)) - 1u));
    for (var w = 0u; w < word; w++) {
        before += countOneBits(atomicLoad(&kept[w]));
    }
    return before;
}

// Counts the copies a workgroup's threads `keep` into its entry of `counts`. Every thread of the
// group calls it.
fn count_kept(keep: bool, local: u32, group: u32) {
    let before = kept_before(keep, local);
    if (local == GROUP - 1u && group < group_count()) {
        counts[group] = before + u32(keep);
    }
}

// The sum of `value` over the workgroup's threads up to this one, this one's too. Every thread of the
// group calls it.
fn sum_to(local: u32, value: u32) -> u32 {
    sums[local] = value;
    workgroupBarrier();
    for (var step = 1u; step < GROUP; step <<= 1u) {
        var below = 0u;
        if (local >= step) {
            below = sums[local - step];
        }
        workgroupBarrier();
        sums[local] += below;
        workgroupBarrier();
    }
    return sums[local];
}

// Turns `counts` into where each workgroup's copies go, from `start`, in one workgroup: each thread
// sums a run of them, the runs are summed up, and each thread writes its run's places. Returns how many
// copies there are in all.
fn place_counts(local: u32, start: u32) -> u32 {
    let n = group_count();
    let run = (n + GROUP - 1u) / GROUP;
    let first = min(local * run, n);
    let end = min(first + run, n);
    var sum = 0u;
    for (var g = first; g < end; g++) {
        sum += counts[g];
    }
    var at = start + sum_to(local, sum) - sum;
    for (var g = first; g < end; g++) {
        let count = counts[g];
        counts[g] = at;
        at += count;
    }
    return sums[GROUP - 1u];
}

// Writes the copy of a thread that `keep`s it to its place: its workgroup's, past those of the threads
// before it that keep theirs. Every thread of the group calls it.
fn write_kept(keep: bool, index: u32, local: u32, group: u32) {
    let before = kept_before(keep, local);
    if (keep) {
        culled[counts[group] + before] = copies[index];
    }
}

// The first step's copies: those seen the last time, and in view.
@compute @workgroup_size(256)
fn first_mark(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) local: u32,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let index = copy_of(id, groups);
    var keep = false;
    if (index < of_set.count) {
        let seen = marks[index] & SEEN;
        keep = seen != 0u && in_view(shape_of(index));
        marks[index] = seen | select(0u, FIRST, keep);
    }
    count_kept(keep, local, group_of(group, groups));
}

@compute @workgroup_size(256)
fn first_count(@builtin(local_invocation_index) local: u32) {
    let total = place_counts(local, 0u);
    if (local == 0u) {
        draws.first = Draw(4u, total, 0u, 0u);
    }
}

@compute @workgroup_size(256)
fn first_write(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) local: u32,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let index = copy_of(id, groups);
    let keep = index < of_set.count && (marks[index] & FIRST) != 0u;
    write_kept(keep, index, local, group_of(group, groups));
}

// The second step's: every copy tested against the pyramid, and marked seen or not for the next time;
// those seen that the first did not draw.
@compute @workgroup_size(256)
fn second_mark(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) local: u32,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let index = copy_of(id, groups);
    var keep = false;
    if (index < of_set.count) {
        let shape = shape_of(index);
        let shows = in_view(shape) && !hidden(shape);
        keep = shows && (marks[index] & FIRST) == 0u;
        marks[index] = select(0u, SEEN, shows) | select(0u, SECOND, keep);
    }
    count_kept(keep, local, group_of(group, groups));
}

@compute @workgroup_size(256)
fn second_count(@builtin(local_invocation_index) local: u32) {
    let start = draws.first.instance_count;
    let total = place_counts(local, start);
    if (local == 0u) {
        draws.second = Draw(4u, total, 0u, start);
    }
}

@compute @workgroup_size(256)
fn second_write(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) local: u32,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let index = copy_of(id, groups);
    let keep = index < of_set.count && (marks[index] & SECOND) != 0u;
    write_kept(keep, index, local, group_of(group, groups));
}
