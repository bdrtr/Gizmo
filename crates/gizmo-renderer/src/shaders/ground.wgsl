// The engine's layered ground: a surface (`gizmo::surface`) that blends up to five textures by
// weights painted on the vertices. A TEMPLATE, not a shader: `ground::GroundSurface::wgsl` fills in
// the lines that start with `// @` from the game's settings and composes the result as a solid surface
// (`Renderer::add_ground_surface`). Lifted from the `dunya` game's own terrain, where it was measured.
//
// The textures: the material's surface textures (`MaterialMaps::surface`), one array at binding 5 of
// group 1, layer `i` the ground's layer `i`, sRGB. Only bindings 1 and 5 are declared: the engine's
// material is not imported, so the rest of group 1 means nothing here.
//
// The weights: layer 0 is what the paint leaves, `1 − (r + g + b + a)`; layers 1 to 4 are the vertex
// colour's red, green, blue and alpha (`ground::ground_vertices` writes them from a `GroundPaint`).
//
// Each texture covers `TILE` metres of the world, read from above at the fragment's position, so the
// mesh's own UVs are not used. Against tiling, a layer is read at two scales and mixed; a triplanar
// layer (rock) is read from the side too on a steep slope, or a cliff would smear into streaks. A layer
// may be brightened and darkened over a wide area by another layer's texture read very large
// (`Variation`), and one layer may cover others below or above a height (`HeightCover`): sand on a
// shore, snow on a peak.
//
// **Only the layers that show are read.** A pixel usually has one or two; one weighing next to nothing
// is skipped, a triplanar layer's plane that hardly faces the view is skipped. Branches need their
// derivatives taken before them, in uniform control flow, so every read is `textureSampleGrad`. Read
// in full, all five layers at every pixel, this was close to a third of `dunya`'s GPU frame
// (2026-11-16).

#import gizmo::surface::{Surface, SurfaceInput}

@group(1) @binding(1) var s_ground: sampler;
@group(1) @binding(5) var t_ground: texture_2d_array<f32>;

// A layer weighing less than this is not read.
const SEEN: f32 = 0.004;
// A triplanar plane facing less than this much is not read.
const SIDE_SEEN: f32 = 0.02;
// Where the far scale is shifted to, so its repeats do not line up with the near ones.
const FAR_SHIFT: vec2<f32> = vec2<f32>(0.37, 0.71);

// @settings

// A layer at two scales, mixed: detail close up, and the repeat broken far away. `dx`, `dy` are the
// screen derivatives of `uv`.
fn two_scales(layer: i32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec3<f32> {
    let near = textureSampleGrad(t_ground, s_ground, uv, layer, dx, dy).rgb;
    let far = textureSampleGrad(t_ground, s_ground, uv * FAR + FAR_SHIFT, layer, dx * FAR, dy * FAR).rgb;
    return mix(near, far, FAR_MIX);
}

// The three projections of a triplanar read: the planes, and the derivatives of each.
struct Planes {
    top: vec2<f32>,
    top_dx: vec2<f32>,
    top_dy: vec2<f32>,
    side_x: vec2<f32>,
    sx_dx: vec2<f32>,
    sx_dy: vec2<f32>,
    side_z: vec2<f32>,
    sz_dx: vec2<f32>,
    sz_dy: vec2<f32>,
    // How much each plane faces the normal, summing to one: x, y (top), z.
    k: vec3<f32>,
};

// A layer read from above and from the two sides, by how much each faces the normal; a plane that
// hardly faces it is not read.
fn triplanar(layer: i32, p: Planes) -> vec3<f32> {
    var c = vec3<f32>(0.0);
    if (p.k.x > SIDE_SEEN) {
        c += textureSampleGrad(t_ground, s_ground, p.side_x, layer, p.sx_dx, p.sx_dy).rgb * p.k.x;
    }
    if (p.k.y > SIDE_SEEN) {
        c += textureSampleGrad(t_ground, s_ground, p.top, layer, p.top_dx, p.top_dy).rgb * p.k.y;
    }
    if (p.k.z > SIDE_SEEN) {
        c += textureSampleGrad(t_ground, s_ground, p.side_z, layer, p.sz_dx, p.sz_dy).rgb * p.k.z;
    }
    return c;
}

// Wide, slow light and dark patches: `source`'s texture read `scale` times as large, its brightness
// as encoded (the array is decoded, so it is encoded back) from 0.25 to 0.65 taking the layer from
// `dark` to `light` times its colour.
fn variation(source: i32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, scale: f32, dark: f32, light: f32) -> f32 {
    let far = textureSampleGrad(t_ground, s_ground, uv * scale, source, dx * scale, dy * scale).rgb;
    let brightness = dot(pow(far, vec3<f32>(1.0 / 2.2)), vec3<f32>(0.333));
    return mix(dark, light, smoothstep(0.25, 0.65, brightness));
}

// 0 at `none_at`, 1 at `full_at`, smooth between, either way round.
fn cover(y: f32, none_at: f32, full_at: f32) -> f32 {
    let t = clamp((y - none_at) / (full_at - none_at), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn material_surface(input: SurfaceInput) -> Surface {
    let p = input.world_position;
    let n = normalize(input.N);
    // Every derivative first, in uniform control flow: the reads in the branches below use these.
    var planes: Planes;
    planes.top = p.xz / TILE;
    planes.top_dx = dpdx(planes.top);
    planes.top_dy = dpdy(planes.top);
    planes.side_x = p.zy / TILE;
    planes.sx_dx = dpdx(planes.side_x);
    planes.sx_dy = dpdy(planes.side_x);
    planes.side_z = p.xy / TILE;
    planes.sz_dx = dpdx(planes.side_z);
    planes.sz_dy = dpdy(planes.side_z);
    let k = pow(abs(n), vec3<f32>(4.0));
    planes.k = k / (k.x + k.y + k.z);
    let uv = planes.top;
    let dx = planes.top_dx;
    let dy = planes.top_dy;

    // The paint: layer 0 is what the four channels leave.
    let paint = clamp(vec4<f32>(input.vertex_color, input.vertex_alpha), vec4<f32>(0.0), vec4<f32>(1.0));
    var w = array<f32, 5>(max(1.0 - paint.r - paint.g - paint.b - paint.a, 0.0), paint.r, paint.g, paint.b, paint.a);

    // @cover

    var colour = vec3<f32>(0.0);
    var rough = 0.0;
    var total = 0.0;
    // @layers

    let albedo = colour / max(total, 0.001);
    var s: Surface;
    s.base_color = albedo;
    s.albedo = albedo;
    s.alpha = 1.0;
    s.alpha_cutoff = 0.0;
    s.N = n;
    s.roughness = rough / max(total, 0.001);
    s.metallic = 0.0;
    s.emissive = vec3<f32>(0.0);
    return s;
}
