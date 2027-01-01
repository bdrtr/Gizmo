use bytemuck::{Pod, Zeroable};
use gizmo_math::{Vec3, Vec4};

/// A vertex as the engine builds, imports and keeps one on the CPU: every attribute at full
/// precision, 104 bytes. What the GPU is handed is [`GpuVertex`], the same vertex packed to 60
/// bytes ([`pack_vertices`]) — every mesh's buffer holds those.
///
/// A mesh that carries no skin or no tangents has them all the same: absent source attributes are
/// normalised at import (see [`Default`]), so a shader may always read all eight. Until 2026-12-11 this
/// was the one layout there was, since a mesh with two possible strides can be bound to the wrong
/// pipeline. There is a second now, [`CompactVertex`], for a mesh of millions of vertices made in code
/// that asks for it; which pipeline draws which is said in one place
/// ([`MeshPipeline`](crate::pipeline::MeshPipeline)).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct Vertex {
    /// Position in the mesh's own (model) space.
    pub position: [f32; 3],
    /// Vertex colour, **RGBA**.
    ///
    /// The alpha is a real channel, not padding: a decal or skid-mark layer authored with a
    /// soft edge carries that edge here, and `baked_lit.wgsl` multiplies it into the fragment
    /// alpha (see [`crate::components::MaterialType::BakedLit`]). Shaders that have no use
    /// for it declare `@location(1) color: vec3<f32>` and read only the RGB — a vertex format
    /// may supply more components than the shader consumes.
    ///
    /// The attribute is ALWAYS present. A
    /// source file that carries no colours is normalised to opaque white **at import** (see
    /// [`Default`] and the glTF loader), which is the only place that knows the attribute was
    /// absent. Downstream code must therefore take this value at face value: `[0,0,0,1]`
    /// means "authored black", not "missing".
    pub color: [f32; 4],
    /// Model-space normal, expected to be unit length.
    pub normal: [f32; 3],
    /// The first UV set. Every map of the material is read at these, the lightmap excepted.
    pub tex_coords: [f32; 2],
    /// Up to four skin joints influencing this vertex, as indices into the skin's joint palette.
    /// Unskinned meshes carry zeroes here and zero weights, which the vertex shader's
    /// weighted sum turns into the identity.
    pub joint_indices: [u32; 4],
    /// The weights matching [`Vertex::joint_indices`], expected to sum to 1 for a skinned vertex
    /// and to 0 for an unskinned one.
    pub joint_weights: [f32; 4],
    /// Model-space tangent, `w` carrying the bitangent's handedness (±1) as glTF defines it.
    /// Normal mapping needs the sign: mirrored UV islands flip it, and taking it as +1 turns
    /// their normals inside out.
    pub tangent: [f32; 4],
    /// The second UV set: where on the material's **lightmap** this vertex reads its baked light
    /// ([`MaterialMaps::lightmap`](crate::components::MaterialMaps::lightmap)). A lightmap lays
    /// every surface out once, without overlap, so it cannot share the first set, which tiles and
    /// mirrors; glTF's `TEXCOORD_1`. Zero, and unread, on a mesh drawn without a lightmap.
    pub lightmap_uv: [f32; 2],
}

impl Default for Vertex {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            // Opaque white: the neutral element of every multiply the colour feeds, and the
            // value an importer must leave behind when the source has no colour attribute.
            color: [1.0; 4],
            normal: [0.0, 1.0, 0.0],
            tex_coords: [0.0; 2],
            joint_indices: [0; 4],
            joint_weights: [0.0; 4],
            tangent: [1.0, 0.0, 0.0, 1.0],
            lightmap_uv: [0.0; 2],
        }
    }
}

/// A [`Vertex`] as the GPU has it, packed to 60 bytes from 104 ([`GpuVertex::from`],
/// [`pack_vertices`]): the layout of every mesh's buffer but a
/// [compact](crate::components::MeshData::compact) one's ([`CompactVertex`]).
///
/// Each attribute in the narrowest format that still holds what it carries, and every one arrives
/// in the shader as the `f32`/`u32` vector it always was — wgpu converts on fetch — so no shader
/// changed for it:
///
/// | attribute | format | why that one |
/// |---|---|---|
/// | position | `Float32x3` | the one that places triangles; nothing coarser |
/// | colour | `Float16x4` | half floats keep a value above 1 and the dark end's precision (a linear colour decoded from sRGB is mostly small numbers) |
/// | normal | `Snorm16x4` | a unit vector: 1/32767 a step |
/// | first UV | `Float32x2` | tiles and mirrors far outside 0–1 |
/// | joints | `Uint8x4` | a skin has at most 128 (`SkeletonData::joints`) |
/// | weights | `Unorm8x4` | rounded to sum to exactly 255, so a skinned vertex's weights still sum to 1 |
/// | tangent | `Snorm16x4` | a unit vector and a ±1 |
/// | lightmap UV | `Float32x2` | as the first set |
///
/// Measured before it existed, the city of `nfsu2-gizmo` drawn from its first 48 bytes instead of
/// 104: the forward pass 6.2 → 5.1 ms on a Radeon 780M and 3.1 → 2.7 ms on an RTX 3050 — a mesh's
/// vertices are read once per vertex the GPU shades, and on an integrated GPU through the memory
/// the CPU is using.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct GpuVertex {
    /// [`Vertex::position`].
    pub position: [f32; 3],
    /// [`Vertex::color`], as half floats (the bits).
    pub color: [u16; 4],
    /// [`Vertex::normal`], snorm16; the fourth is zero.
    pub normal: [i16; 4],
    /// [`Vertex::tex_coords`].
    pub tex_coords: [f32; 2],
    /// [`Vertex::joint_indices`], each below 256.
    pub joint_indices: [u8; 4],
    /// [`Vertex::joint_weights`], unorm8, summing to 255 where they summed to 1.
    pub joint_weights: [u8; 4],
    /// [`Vertex::tangent`], snorm16.
    pub tangent: [i16; 4],
    /// [`Vertex::lightmap_uv`].
    pub lightmap_uv: [f32; 2],
}

/// A value in −1…1 as a snorm16: what `Snorm16x4` turns back into `max(v / 32767, −1)`.
fn snorm16(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

/// Skin weights as unorm8 that sum to exactly what the floats did: each rounded, and the rounding's
/// remainder given to the largest, so a skinned vertex's weights sum to 255 — 1.0 in the shader —
/// rather than to 254 or 256, which would shrink or swell it. Weights that summed to zero stay zero.
fn unorm8_weights(w: [f32; 4]) -> [u8; 4] {
    let target = (w.iter().map(|x| x.clamp(0.0, 1.0)).sum::<f32>() * 255.0)
        .round()
        .clamp(0.0, 255.0) as i32;
    let mut q = w.map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as i32);
    let largest = (0..4).max_by(|&a, &b| w[a].total_cmp(&w[b])).unwrap_or(0);
    q[largest] = (q[largest] + target - q.iter().sum::<i32>()).clamp(0, 255);
    q.map(|x| x as u8)
}

impl From<&Vertex> for GpuVertex {
    fn from(v: &Vertex) -> Self {
        let half = |x: f32| half::f16::from_f32(x).to_bits();
        debug_assert!(
            v.joint_indices.iter().all(|&j| j < 256),
            "a joint index past 255: {:?}",
            v.joint_indices
        );
        Self {
            position: v.position,
            color: v.color.map(half),
            normal: [
                snorm16(v.normal[0]),
                snorm16(v.normal[1]),
                snorm16(v.normal[2]),
                0,
            ],
            tex_coords: v.tex_coords,
            joint_indices: v.joint_indices.map(|j| j.min(255) as u8),
            joint_weights: unorm8_weights(v.joint_weights),
            tangent: v.tangent.map(snorm16),
            lightmap_uv: v.lightmap_uv,
        }
    }
}

/// Every vertex packed for the GPU ([`GpuVertex`]): what a mesh's vertex buffer holds.
#[must_use]
pub fn pack_vertices(vertices: &[Vertex]) -> Vec<GpuVertex> {
    vertices.iter().map(GpuVertex::from).collect()
}

impl GpuVertex {
    /// One attribute per field, at locations 0..=7 — the locations every engine shader and a custom
    /// material's declare.
    ///
    /// Offsets are taken from `offset_of!` rather than written out: a hand-maintained running sum
    /// is one slip away from a pipeline that reads normals out of the tex-coords.
    const ATTRIBUTES: [wgpu::VertexAttribute; 8] = [
        wgpu::VertexAttribute {
            offset: std::mem::offset_of!(GpuVertex, position) as u64,
            shader_location: 0,
            format: wgpu::VertexFormat::Float32x3,
        },
        wgpu::VertexAttribute {
            offset: std::mem::offset_of!(GpuVertex, color) as u64,
            shader_location: 1,
            format: wgpu::VertexFormat::Float16x4,
        },
        wgpu::VertexAttribute {
            offset: std::mem::offset_of!(GpuVertex, normal) as u64,
            shader_location: 2,
            format: wgpu::VertexFormat::Snorm16x4,
        },
        wgpu::VertexAttribute {
            offset: std::mem::offset_of!(GpuVertex, tex_coords) as u64,
            shader_location: 3,
            format: wgpu::VertexFormat::Float32x2,
        },
        wgpu::VertexAttribute {
            offset: std::mem::offset_of!(GpuVertex, joint_indices) as u64,
            shader_location: 4,
            format: wgpu::VertexFormat::Uint8x4,
        },
        wgpu::VertexAttribute {
            offset: std::mem::offset_of!(GpuVertex, joint_weights) as u64,
            shader_location: 5,
            format: wgpu::VertexFormat::Unorm8x4,
        },
        wgpu::VertexAttribute {
            offset: std::mem::offset_of!(GpuVertex, tangent) as u64,
            shader_location: 6,
            format: wgpu::VertexFormat::Snorm16x4,
        },
        wgpu::VertexAttribute {
            offset: std::mem::offset_of!(GpuVertex, lightmap_uv) as u64,
            shader_location: 7,
            format: wgpu::VertexFormat::Float32x2,
        },
    ];

    /// This layout as wgpu describes it: the stride and the attributes.
    pub fn desc<'a>() -> wgpu::VertexBufferLayout<'a> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<GpuVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBUTES,
        }
    }
}

/// A vertex in 28 bytes: its place, its colour and its normal, each as a [`GpuVertex`] has it, to the
/// bit. For a mesh of millions of vertices that no picture is laid on and no skeleton moves
/// ([`MeshData::compact`](crate::components::MeshData::compact)), which keeps them so on the CPU too,
/// where a [`Vertex`] takes 104.
///
/// The attributes it has no room for are what [`Vertex::default`] has.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct CompactVertex {
    position: [f32; 3],
    color: [u16; 4],
    normal: [i16; 4],
}

impl CompactVertex {
    /// A white vertex at `position`, in the mesh's own space, with this `normal`, a unit vector.
    pub fn new(position: Vec3, normal: Vec3) -> Self {
        Self {
            position: position.to_array(),
            color: [half::f16::ONE.to_bits(); 4],
            normal: normal.extend(0.0).to_array().map(snorm16),
        }
    }

    /// The same vertex, coloured.
    #[must_use]
    pub fn with_color(mut self, color: Vec4) -> Self {
        self.color = color.to_array().map(|c| half::f16::from_f32(c).to_bits());
        self
    }

    /// Where it is, in the mesh's own space.
    pub fn position(&self) -> Vec3 {
        Vec3::from_array(self.position)
    }

    /// Its normal, as it is kept: to a thirty-thousandth.
    pub fn normal(&self) -> Vec3 {
        Vec4::from_array(self.normal.map(|n| (f32::from(n) / 32767.0).max(-1.0))).truncate()
    }

    /// Its colour, as it is kept: to a two-thousandth of what it is.
    pub fn color(&self) -> Vec4 {
        Vec4::from_array(self.color.map(|c| half::f16::from_bits(c).to_f32()))
    }

    /// This layout as wgpu describes it: these vertices in the first buffer, and in the second one
    /// [`GpuVertex`] of [`Vertex::default`], which a stride of nothing reads again for every vertex, for
    /// the attributes these do not have. A shader reads all eight, as of a full mesh.
    // (Not on the forward-only path, whose pipelines read full vertices alone: `READS_COMPACT`.)
    #[cfg_attr(gizmo_forward_only, allow(dead_code))]
    pub(crate) fn desc<'a>() -> [wgpu::VertexBufferLayout<'a>; 2] {
        const OWN: [wgpu::VertexAttribute; 3] = {
            let [position, color, normal, ..] = GpuVertex::ATTRIBUTES;
            [position, color, normal]
        };
        const OTHERS: [wgpu::VertexAttribute; 5] = {
            let [_, _, _, others @ ..] = GpuVertex::ATTRIBUTES;
            others
        };
        // The fields these have are a `GpuVertex`'s first ones, at the same places.
        const _: () = assert!(
            std::mem::offset_of!(CompactVertex, color) == std::mem::offset_of!(GpuVertex, color)
                && std::mem::offset_of!(CompactVertex, normal)
                    == std::mem::offset_of!(GpuVertex, normal)
        );
        let layout = |stride, attributes| wgpu::VertexBufferLayout {
            array_stride: stride,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes,
        };
        [
            layout(std::mem::size_of::<Self>() as u64, &OWN[..]),
            layout(0, &OTHERS[..]),
        ]
    }
}

impl From<&Vertex> for CompactVertex {
    fn from(v: &Vertex) -> Self {
        Self::new(v.position.into(), v.normal.into()).with_color(v.color.into())
    }
}

impl From<&CompactVertex> for Vertex {
    fn from(v: &CompactVertex) -> Self {
        Self {
            position: v.position,
            color: v.color().to_array(),
            normal: v.normal().to_array(),
            ..Self::default()
        }
    }
}

/// One punctual light as the shaders read it: point, spot and directional in a single 64-byte
/// record, discriminated by `params.y`.
///
/// One record type rather than three arrays, because [`SceneUniforms::lights`] is a fixed-length
/// array the shader walks linearly — three kinds in three arrays would mean three loops and three
/// counts. Unused slots are [`LightData::default`], and only the first
/// [`SceneUniforms::num_lights`] are read.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct LightData {
    /// `xyz` = world position, `w` = intensity.
    pub position: [f32; 4],
    /// `rgb` = linear colour, `a` = radius (the distance the falloff reaches zero at).
    pub color: [f32; 4],
    /// `xyz` = direction the light points (spot/directional) or a tube light's axis (point with
    /// `params.w > 0`), `w` = cosine of the inner cone angle. Cosines rather than angles because
    /// the shader compares them against a dot product.
    pub direction: [f32; 4],
    /// `x` = cosine of the outer cone angle, `y` = the light type (0 = point, 1 = spot,
    /// 2 = directional, 3 = rectangle), `z` = source radius (point/spot, 0 = a point), `w` = tube
    /// length (point) or cookie layer + 1 (spot, 0 = none). A rectangle carries its orientation quaternion in `direction` and its half
    /// width and half height in `zw`.
    pub params: [f32; 4],
}

/// Pack the anisotropy/clear-coat/subsurface triple into the one spare `InstanceRaw` slot.
///
/// Private on purpose: [`InstanceRaw::new`] is the only producer, because `gbuffer.wgsl`'s decoder
/// is the only consumer and the two must agree digit for digit. When this was a helper each render
/// path called for itself, they stopped agreeing — see the constructor's docs.
///
/// Two decimal digits per field, not three, and that is a correctness bound rather than taste. An
/// `f32` holds integers exactly only up to 2^24 = 16 777 216 — eight digits, and not even all of
/// those. Three fields of three digits needs nine, and past the limit the step exceeds 1, so the
/// low field rounds *into* its neighbour: with the old layout, anisotropy 1.0 (clamped to 999) and
/// any subsurface ≥ 0.16 rounded 999 up to 1000 and carried, reading back as anisotropy **0.0**
/// with a phantom clear_coat. Which is precisely the overflow the `.min()` clamps were added to
/// stop — f32 rounding simply reintroduced it further up the range, where the endpoint test was
/// not looking.
///
/// Six digits caps the packed value at 999 999, seventeen times under the limit, and the round
/// trip is exact for every combination at the 1 % resolution the subsurface field always had.
fn pack_pbr_params(anisotropy: f32, clear_coat: f32, subsurface: f32) -> f32 {
    (anisotropy * 100.0).floor().min(99.0)
        + 100.0 * (clear_coat * 100.0).floor().min(99.0)
        + 10_000.0 * (subsurface * 100.0).floor().min(99.0)
}

impl Default for LightData {
    /// An unlit slot: zero intensity, zero radius, pointing down.
    ///
    /// The array is fixed-length and `SceneUniforms::num_lights` says how much of it is live, so
    /// the tail is never read — but it is uploaded, and a light array padded with garbage is one
    /// shader bug away from being visible.
    fn default() -> Self {
        Self {
            position: [0.0; 4],
            color: [0.0; 4],
            direction: [0.0, -1.0, 0.0, 0.0],
            params: [0.0; 4],
        }
    }
}

/// Every knob the post-process chain reads, in one uniform block.
///
/// The whole chain shares one block rather than one per effect: the passes run back to back over
/// the same target, and a per-pass block would be four more bind groups to keep in step for no
/// gain. An effect is switched off by zeroing its own scalar, not by skipping the upload.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct PostProcessUniforms {
    /// How much of the bloom blur is added back over the frame. 0 = no bloom.
    pub bloom_intensity: f32,
    /// The luminance a texel must exceed to contribute to bloom.
    pub bloom_threshold: f32,
    /// Linear exposure multiplier applied before tone mapping.
    pub exposure: f32,
    /// Per-channel radial UV offset, in screen fractions. 0 = no aberration.
    pub chromatic_aberration: f32,
    /// How dark the frame's corners get. 0 = no vignette.
    pub vignette_intensity: f32,
    /// Strength of the animated grain. 0 = none.
    pub film_grain_intensity: f32,
    /// Depth of field: the distance, in metres, that is perfectly in focus.
    pub dof_focus_dist: f32,
    /// Depth of field: how far either side of [`Self::dof_focus_dist`] still counts as sharp.
    pub dof_focus_range: f32,
    /// Depth of field: the maximum blur radius, in texels, reached outside that range.
    pub dof_blur_size: f32,
    // Active camera near/far, so DoF depth linearization matches the real projection
    // instead of hardcoded 0.1/1000 (miscalibrated CoC for any other far plane).
    /// The active camera's near plane.
    pub cam_near: f32,
    /// The active camera's far plane.
    pub cam_far: f32,
    // ── Su-altı atmosferi (kamera bir fluid zone içindeyken) ──
    /// 0 = the camera is in air (no effect), 1 = the camera is underwater → depth-based fog is
    /// applied.
    pub underwater: f32,
    /// The underwater fog colour (sea blue-green) plus its density. In WGSL it lines up as a
    /// single `fog: vec4` (rgb + a=density) at offset 48, 16-byte aligned.
    pub fog_r: f32,
    /// Green channel of that fog colour.
    pub fog_g: f32,
    /// Blue channel of that fog colour.
    pub fog_b: f32,
    /// How quickly the underwater fog closes in with distance.
    pub fog_density: f32,

    // ── Tone mapping ──
    /// Which curve maps HDR to display range. See [`TonemapCurve`].
    ///
    /// A float rather than a `u32` because the block's other 16 fields are floats and WGSL would
    /// pad a lone integer into its own 16-byte slot; the shader compares it against small
    /// constants, which f32 represents exactly.
    pub tonemap_curve: f32,
    /// White point for the curves that take one ([`TonemapCurve::ReinhardExtended`]). Ignored by
    /// the others.
    pub tonemap_white_point: f32,
    /// 1 = add half a step of noise before the 8-bit output (`Renderer::deband_dither`), so smooth
    /// dark gradients do not show as bands. Was the first word of `_tonemap_pad`.
    pub deband_dither: f32,
    /// How far below the threshold bloom starts, as a share of it (`Renderer::bloom_softness`).
    pub bloom_softness: f32,

    // ── Camera motion blur ──
    /// The shutter fraction, [`PostProcess::motion_blur`](crate::components::PostProcess::motion_blur).
    /// 0 skips the blur entirely.
    pub motion_blur: f32,
    /// The longest smear, as a fraction of the screen — a teleport or a cut would otherwise blur
    /// the whole frame into one streak.
    pub motion_blur_max: f32,
    /// Depth of field through a lens: the blur radius in texels at infinity with this focus, from
    /// [`PostProcess::dof_lens_factor`](crate::components::PostProcess::dof_lens_factor). 0 uses the
    /// focus band instead.
    pub dof_lens: f32,
    /// Depth of field: farther than this counts as this far, in metres, so a sky stays as blurred as
    /// the distance a scene ends at. 0 = no limit.
    pub dof_max_depth: f32,
    /// Maps this frame's clip space to the last frame's: `previous_view_proj · inverse(view_proj)`,
    /// both unjittered. Identity — no motion — when there is no last frame.
    pub reproject: [[f32; 4]; 4],
    /// 1 = bloom replaces light rather than adding it (`Renderer::bloom_energy_conserving`).
    pub bloom_energy_conserving: f32,
    /// The colour look-up table's `[mode, min_ev, max_ev]` (`LutDomain::params`); mode 0 is none. See
    /// [`crate::color_lut`].
    pub color_lut: [f32; 3],
    /// How an out-of-focus point spreads (`PostProcess::dof_blur`, [`crate::components::DofBlur`]): `x` 0 a
    /// bokeh of `y` blades (0 = round) turned by `z` radians, 1 a gaussian. `w`: the most
    /// luminance a pixel brings to the bloom, 0 = no limit (`Renderer::bloom_glint_limit`).
    pub dof_shape: [f32; 4],
    /// The frame's clip space → world, jittered as its depth buffer was drawn: what the composite finds
    /// a pixel's ground position with for the fog of war.
    pub inv_view_proj: [[f32; 4]; 4],
    /// The fog of war (`crate::fog_of_war::FogOfWar::uniforms`): rect, shape (`w` 1 = on), haze, haze
    /// range. All zero, the default, is none.
    pub fog_of_war: [[f32; 4]; 4],
    /// A fog in the display encoding (`Fog::in_display_space`), which the composite mixes after its tone mapping
    /// from each pixel's depth: rgb + density, as the scene's `fog` is; zeros = none.
    pub display_fog: [f32; 4],
    /// Its shape, as the scene's `fog_shape` is.
    pub display_fog_shape: [f32; 4],
    /// The camera's position, `w` 1 while there is a fog in the display encoding.
    pub display_fog_camera: [f32; 4],
}

/// Which curve maps HDR to the display range.
///
/// ACES was the only one, hard-coded in `post_process.wgsl`, which is what `CAPABILITY_GAPS.md`
/// §B recorded as "1 curve + exposure" against a table of seven. These are the six that differ
/// from each other in ways a game would choose between; the value is what
/// [`PostProcessUniforms::tonemap_curve`] carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u32)]
pub enum TonemapCurve {
    /// No curve: clamp to `[0, 1]`. Everything above white clips flat.
    ///
    /// Useful for checking what the curve is doing rather than for shipping — a frame that looks
    /// right here and wrong under a curve is a frame that was never in HDR.
    None = 0,
    /// `x / (1 + x)`. Never clips, desaturates highlights, and pulls midtones down noticeably.
    Reinhard = 1,
    /// Reinhard with a white point: `x(1 + x/W²) / (1 + x)`. Reaches exactly 1 at `W`, so
    /// highlights keep their separation instead of asymptoting.
    ReinhardExtended = 2,
    /// The ACES filmic approximation. **The default**, and what every existing scene was authored
    /// against.
    #[default]
    Aces = 3,
    /// AgX (Troy Sobotka's, in Benjamin Wrensch's polynomial fit): a log encode, a sigmoid and a
    /// mild inset, so saturated highlights roll toward white the way film does instead of
    /// skewing hue the way per-channel curves do. Flatter and less contrasty than ACES.
    AgX = 4,
    /// Khronos PBR Neutral: leaves everything below about 0.76 untouched — a material's base colour
    /// reads as authored — and compresses only the highlights, desaturating them a little.
    PbrNeutral = 5,
    /// Reinhard on luminance, the colour scaled to match: bright saturated light keeps its hue, where
    /// [`Self::Reinhard`] channel by channel washes it towards white.
    ReinhardLuminance = 6,
    /// The ACES fit three.js draws as `ACESFilmicToneMapping` (Stephen Hill's: an input matrix, a
    /// rational RRT/ODT fit, an output matrix), with its `exposure / 0.6` inside: a frame lit as a
    /// three.js scene is, at the same [`Camera::exposure`](crate::components::Camera::exposure) as
    /// its `toneMappingExposure`, comes out as three.js shows it. Less contrasty and less saturated
    /// in the highlights than [`Self::Aces`], Krzysztof Narkowicz's single-curve fit.
    AcesFitted = 7,
}

impl TonemapCurve {
    /// The value to write into [`PostProcessUniforms::tonemap_curve`].
    #[must_use]
    pub fn as_f32(self) -> f32 {
        self as u32 as f32
    }
}

/// Uniform block for one shadow pass: a sun cascade or a point light's cube face. `shadow.wgsl`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct ShadowVsUniform {
    /// World → clip space for the cascade being rendered.
    pub light_view_proj: [[f32; 4]; 4],
    /// The frame's camera, `w` unused: what a game's surface is handed as
    /// `SurfaceInput::camera_position` when its shadow is cut where it is.
    pub camera_position: [f32; 4],
    /// `x`: the frame's clock, `SceneUniforms::cascade_params.z`'s, which a surface that cuts itself
    /// by time reads; `yzw`: the frame's wind ([`Wind::uniform`](crate::frame_uniforms::Wind::uniform)),
    /// by which a surface that sways is moved in this pass as it is in the frame.
    pub params: [f32; 4],
}

impl ShadowVsUniform {
    /// This pass's light, seen from `camera_position` at `elapsed_time` seconds: a cut-out's shadow is
    /// cut where the frame shows it cut.
    #[must_use]
    pub fn new(
        light_view_proj: [[f32; 4]; 4],
        camera_position: [f32; 3],
        elapsed_time: f32,
    ) -> Self {
        let [x, y, z] = camera_position;
        Self {
            light_view_proj,
            camera_position: [x, y, z, 1.0],
            params: [elapsed_time, 0.0, 0.0, 0.0],
        }
    }

    /// The same pass under the frame's `wind` ([`Wind::uniform`](crate::frame_uniforms::Wind::uniform)):
    /// a surface that sways casts the shadow of where it has swayed to.
    #[must_use]
    pub fn with_wind(mut self, wind: [f32; 3]) -> Self {
        [self.params[1], self.params[2], self.params[3]] = wind;
        self
    }
}

/// The per-frame uniform block every shader binds at group 0 — camera, sun, lights, cascades and
/// the environment state.
///
/// Its byte layout is a contract with the WGSL side, and the padding fields below are load-bearing
/// rather than decorative. Two tests hold the two halves of that contract: the size assertion in
/// this file's `tests`, and `crate::shader_contract`, which parses the shaders and compares
/// naga's computed offsets against `offset_of!` here. A field added anywhere but the tail moves
/// every field after it, in every shader — including the ones that declare only a partial copy of
/// this struct.
///
/// Build it through [`crate::frame_uniforms`] rather than field by field: several fields are
/// derived (the cluster grid, the inverse view-projection) and a second derivation is a second
/// answer.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct SceneUniforms {
    /// The camera's world → clip matrix.
    pub view_proj: [[f32; 4]; 4],
    /// `xyz` = camera world position, `w` unused.
    pub camera_pos: [f32; 4],
    /// `xyz` = direction TO the sun (normalised), `w` = 1 when there is a sun at all — the flag
    /// the shadow and sun-lighting branches test.
    pub sun_direction: [f32; 4],
    /// `rgb` = the sun's linear colour × intensity, `a` unused.
    pub sun_color: [f32; 4],
    /// The punctual lights, of which the first [`Self::num_lights`] are live.
    pub lights: [LightData; crate::frame_uniforms::MAX_LIGHTS],
    /// Directional CSM: world → light clip space per cascade (same order as shadow array layers).
    pub light_view_proj: [[[f32; 4]; 4]; 4],
    /// Far distance (along `camera_forward`) for cascades 0..3. `w` is therefore the far edge
    /// of the LAST cascade — the whole range the shadow maps cover, `min(camera far,
    /// csm::SHADOW_DISTANCE)` — which is what the shaders fade the shadow term out over. (It
    /// was documented as "always camera far plane"; it never was, and the shadow fade depends
    /// on it not being.)
    pub cascade_splits: [f32; 4],
    /// xyz = normalized camera forward in world space (for view-depth cascade selection).
    pub camera_forward: [f32; 4],
    /// x = camera z_near, y = 1 / shadow map resolution (PCF texel size),
    /// z = elapsed time in seconds (fluid caustics/wave animation), w unused.
    pub cascade_params: [f32; 4],
    /// How many entries of [`Self::lights`] are live; the rest are zeroed defaults.
    pub num_lights: u32,
    /// Linear exposure multiplier, for the forward path that tone-maps in place.
    pub exposure: f32,
    /// Explicit padding, to keep the fields below at the offsets the shaders declare.
    /// `WireframeConfig::color` as RGBA8 (red in the low byte); alpha 0 = none, the wireframe
    /// keeps the lit colour. Read only by the wireframe pipeline. Was the first word of
    /// `_pre_align_pad`.
    pub wireframe_color: u32,
    /// Padding.
    pub _pre_align_pad: u32,
    /// Explicit padding, as above.
    /// The camera's background (`Camera::clear_color`), linear RGB; a negative red channel means
    /// "none" and the deferred pass keeps its own. Was `_align_pad: [u32; 3]` — same size and
    /// alignment, so no offset moved.
    pub clear_color: [f32; 3],
    /// How far between the two environment presets: 0 = fully [`Self::environment_preset`],
    /// 1 = fully [`Self::environment_preset_2`].
    pub environment_blend_t: f32,
    /// The active sky/environment preset.
    pub environment_preset: u32,
    /// How many of the first [`Self::lights`] a baked-lit surface takes direct light from: those not
    /// `in_bake` (`PointLight::in_bake`), ranked first so that a cluster's list starts with them. The
    /// slot was padding (`point_shadows_enabled` until 2026-11-11), so no offset moved.
    pub unbaked_lights: u32,
    /// The preset being blended towards. Called `environment_preset_b` on the WGSL side — only
    /// the offset has to agree, not the name.
    pub environment_preset_2: u32,
    /// Debug shading mode: 0 = shade normally, 1 = show world normals, 2 = show albedo.
    ///
    /// The forward and deferred shaders MUST number these identically. They did not once: the
    /// studio's toolbar wrote this uniform every frame while rendering forward, and the forward
    /// shader had no branch for it, so the Normals and Albedo chips produced output byte-identical
    /// to Lit.
    pub shading_mode: u32,
    /// inverse(view_proj), computed once per frame on the CPU so fullscreen passes that
    /// unproject NDC→world (volumetric, particle soft-depth) read it instead of recomputing a
    /// full 4×4 inverse per fragment. Appended at the 16-byte-aligned tail (`464 + 64·MAX_LIGHTS`) so every
    /// existing field offset — and the partial SceneUniforms copies in other shaders — is
    /// unaffected.
    pub inv_view_proj: [[f32; 4]; 4],
    /// Cluster grid dimensions `(x, y, z, 0)` — see [`crate::clustered`].
    ///
    /// The shader needs these to turn a fragment's screen position and view depth into the same
    /// cluster index the CPU assignment used. They are *derived*, not plumbed: the grid is
    /// [`ClusterGrid::default()`](crate::clustered::ClusterGrid::default) on both sides, which is
    /// the one place it may come from — two sources for this number is two different grids.
    pub cluster_dims: [u32; 4],
    /// `[z_scale, z_bias, 0, 0]` for `slice = floor(log(view_depth) * z_scale + z_bias)`, from
    /// [`clustered::depth_params`](crate::clustered::depth_params) over the camera's own near/far.
    pub cluster_depth: [f32; 4],
    /// The frame's fog, `Renderer::fog` or the environment preset's, already settled:
    /// rgb = colour, a = density. Appended at the tail so no earlier offset moved.
    pub fog: [f32; 4],
    /// x = height falloff, y = base height (metres), z = `FogMode` (0 exponential, 1 squared,
    /// 2 linear), w = where a linear ramp starts.
    pub fog_shape: [f32; 4],
    /// `ShadowSettings`: x = depth-bias multiplier, y = normal-offset multiplier; zw unused.
    pub shadow_bias: [f32; 4],
    /// `Renderer::sky`: rgb = the colour straight up, a = intensity; a < 0 = no override, the
    /// environment preset's sky lights the scene.
    pub sky_zenith: [f32; 4],
    /// rgb = the colour at the horizon; a = where lightning is in the clouds (`Clouds::flashing`), radians.
    pub sky_horizon: [f32; 4],
    /// rgb = the colour straight down; a = how bright that lightning is, 0 for none.
    pub sky_ground: [f32; 4],
    /// `Renderer::wetness`: x = level, y = puddles, z = 1 / puddle size (m), w = rings a square metre a second
    /// on its water (`Rainfall::ripples`, while `Renderer::rainfall` falls); zeros = dry.
    pub wetness: [f32; 4],
    /// The rain map's world → clip matrix (`crate::rain_map`), its layer the sun array's past the cascades.
    pub rain_view_proj: [[f32; 4]; 4],
    /// [`RainMap::params`](crate::rain_map::RainMap::params): x = 1 while there is a map, y = a texel's
    /// width in its coordinates, z = the bias in its depth; zeros = no map, the rain falls everywhere.
    pub rain_params: [f32; 4],
    /// The local lights' shadow layers ([`crate::local_shadows`]): what each was drawn through, and
    /// its depth range. The first `ShadowFrame::local.layers().len()` are live.
    pub local_shadow_layers: [LocalShadowLayerRaw; crate::local_shadows::MAX_LOCAL_SHADOW_LAYERS],
    /// Each light slot's shadow, as [`LocalShadows::entry`](crate::local_shadows::LocalShadows::entry)
    /// gives it: 0 = none, else its first layer + 1, with `LOCAL_SHADOW_CUBE` set for six layers.
    /// Four slots to a row — a uniform array's elements sit 16 bytes apart.
    pub light_shadows: [[u32; 4]; crate::frame_uniforms::MAX_LIGHTS / 4],
    /// `Renderer::set_wind`: xy = the wind's velocity along world X and Z (m/s), z = how gusty it
    /// is, w = seconds since the last frame (where a swaying surface was then, for its motion
    /// vector). Zeros: still air. Read through `gizmo::surface::wind_sway`.
    pub wind: [f32; 4],
    /// How far the eye has come over the sky's clouds, metres along X and Z, since the cube of them
    /// shown was drawn (xy) and since the next one was (zw).
    /// See [`CloudDome::mark`](crate::clouds::CloudDome::mark).
    pub cloud_moved: [f32; 4],
    /// xy = how far the clouds have drifted, in tiles; z = how far the next cube has taken over from the
    /// one shown; w = one more than the cube shown, 0 with none: the shaders work the clouds out.
    pub cloud_state: [f32; 4],
    /// `Sky::with_stars` and `Sky::with_moon`: x = the stars' brightness, y = one more than the moon's
    /// phase (0 = no moon, the sun's disc), z = its radius (radians), w = its brightness.
    pub night: [f32; 4],
    /// The part of each cascade's map its pass drew, as `uv`: its first corner, then its last
    /// (`csm::cascade_footprints`). For a lookup of a place the view does not show; the others fall in it.
    pub cascade_drawn: [[f32; 4]; 4],
    // Total: 3 440 + 68·MAX_LIGHTS bytes (20 848 at MAX_LIGHTS = 256). The 64 KiB uniform floor
    // caps this layout at 913 lights — checked by `frame_uniforms`'s
    // `the_scene_block_fits_the_uniform_binding_floor_…`.
}

const _: () = assert!(
    crate::frame_uniforms::MAX_LIGHTS.is_multiple_of(4),
    "light_shadows packs four slots to a row"
);

/// One local shadow layer as the shaders read it — `common.wgsl`'s `LocalShadowLayer`, built from a
/// [`LocalShadowLayer`](crate::local_shadows::LocalShadowLayer).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct LocalShadowLayerRaw {
    /// World → the layer's clip space.
    pub view_proj: [[f32; 4]; 4],
    /// x = the near plane, y = the far plane (metres), z = a texel's width per metre of depth,
    /// w = 1 / the layer's resolution.
    pub params: [f32; 4],
}

impl From<&crate::local_shadows::LocalShadowLayer> for LocalShadowLayerRaw {
    fn from(layer: &crate::local_shadows::LocalShadowLayer) -> Self {
        Self {
            view_proj: layer.view_proj.to_cols_array_2d(),
            params: [
                layer.near,
                layer.far,
                layer.texel_per_metre,
                1.0 / crate::local_shadows::LOCAL_SHADOW_RES as f32,
            ],
        }
    }
}

/// `InstanceRaw::texture.w`'s flag for an object cut above a height ([`InstanceRaw::with_clip`]).
pub const INSTANCE_CLIPPED: u32 = 1;
/// `InstanceRaw::texture.w`'s flag for an object the fog of war leaves alone ([`InstanceRaw::with_fog_of_war`]).
pub const INSTANCE_FOG_EXEMPT: u32 = 2;
/// `InstanceRaw::texture.w`'s two flags: the bits above them are the instance's sway
/// ([`InstanceRaw::with_sway`]).
const INSTANCE_FLAGS: u32 = INSTANCE_CLIPPED | INSTANCE_FOG_EXEMPT;
/// What one step of an instance's sway is, in metres: `surface.wgsl`'s `sway_reach` reads it back.
pub const SWAY_STEP: f32 = 0.005;

/// One draw's per-instance record: its transform and the material values that do not live in a
/// bind group.
///
/// Instancing is why the split exists — everything here can differ between two instances sharing
/// one material bind group. Build it with [`InstanceRaw::new`], never field by field: the
/// anisotropy/clear-coat/subsurface slot is packed, and assembling it at a call site is how the
/// engine and the studio came to pack it two incompatible ways.
///
/// Every shader that indexes `array<InstanceRaw>` must declare all ten `vec4`s (the model's four,
/// then `albedo_color`, `pbr`, `ambient`, `emissive`, `optics`, `texture`), or `instances[i]` reads
/// the wrong offsets for every `i > 0`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct InstanceRaw {
    /// Model → world for this instance.
    pub model: [[f32; 4]; 4],
    /// The base colour tint, multiplied into the albedo map. `a` carries alpha.
    pub albedo_color: [f32; 4],
    /// Perceptual roughness, 0 = mirror, 1 = fully diffuse.
    pub roughness: f32,
    /// Metalness, 0 = dielectric, 1 = metal.
    pub metallic: f32,
    /// Which shading route this instance takes: 0 = deferred PBR, 1 = unlit / baked-lit,
    /// 2 = skybox.
    pub unlit: f32,
    /// The anisotropy/clear-coat/subsurface triple, packed into one f32 — the `.w` of the
    /// shader's `pbr` vec4. Called `_padding` until 2026-08-15, which is part of how two render
    /// paths came to pack it two different ways: a slot named "padding" reads as a slot nobody
    /// has to get right. Written only by [`InstanceRaw::new`].
    pub packed_pbr_params: f32,
    /// xyz = ambient light reaching this surface regardless of the sun (linear, added to the
    /// baked/vertex term BEFORE the albedo multiply, so it tints with the surface); w unused.
    ///
    /// Zero by default — the shading is then bit-for-bit what it was before this field
    /// existed. Only `baked_lit.wgsl` reads it today; it rides `InstanceRaw` rather than the
    /// per-material uniform because it comes from the `Material` COMPONENT, and two entities
    /// can share one material bind group while carrying different components.
    pub ambient: [f32; 4],
    /// xyz = self-emission (linear), added AFTER the albedo/texture multiply so a black
    /// surface can still glow — the same relationship glTF's `emissiveFactor` has to base
    /// colour. w unused. Zero by default.
    pub emissive: [f32; 4],
    /// How the surface treats light passing it, stored as what it takes away so that zero bytes are
    /// none, as every knob in this record is: xyz = `1 −`
    /// [`Material::specular_tint`](crate::components::Material::specular_tint), a non-metal's F0
    /// colour; w = `0xFFFFFF −` a glass's
    /// [`Material::volume_transmittance`](crate::components::Material::volume_transmittance) at 8 bits a
    /// channel, `r·65536 + g·256 + b`, exact in an f32. See [`InstanceRaw::with_lit_extras_of`].
    ///
    /// Its own slot since 2026-11-08: every other one a lit instance has was taken, and the glass
    /// volume had been packed into the route flag. A custom shader that declares the instance struct
    /// has to declare this too; `CustomMaterial::from_wgsl` says so if it does not.
    pub optics: [f32; 4],
    /// Where the base colour is: x = 0 for the material's own texture (group 1, binding 0), or one
    /// more than its layer in the texture pool's array (binding 8) for a material made from a
    /// [`TexturePool`](crate::texture_pool::TexturePool) — see [`InstanceRaw::with_texture_of`].
    /// y = `1 −` [`Material::porosity`](crate::components::Material::porosity), what of the rain it sheds,
    /// so that zero is the porous default ([`InstanceRaw::with_lit_extras_of`]). z = the world height it is cut
    /// above. w = flags, a small whole number: 1 when it is cut
    /// ([`MeshRenderer::clip_above`](crate::components::MeshRenderer::clip_above), [`InstanceRaw::with_clip`]),
    /// 2 when the fog of war leaves it alone
    /// ([`MeshRenderer::fog_of_war`](crate::components::MeshRenderer::fog_of_war),
    /// [`InstanceRaw::with_fog_of_war`]); zero, nothing cut and darkened like the rest, by default.
    ///
    /// Per instance because materials from one pool share one bind group, and with it one batch:
    /// which of the array's pictures an object shows is the one thing about its material the bind
    /// group cannot say. Added 2026-11-18, with the pool; a custom shader that declares the
    /// instance struct declares this too (`CustomMaterial::from_wgsl` says so).
    pub texture: [f32; 4],
    /// Where a crowd model's joints are ([`crate::crowd`]): x = 1 + the row of its model's baked
    /// poses it shows, y = 1 + the row it blends toward, z = how far, w = joints a row. x = 0 (the
    /// default) for every other instance: a skinned one reads its skeleton's own joints. Added
    /// 2026-12-01; a custom shader that declares the instance struct declares this too.
    pub skin: [f32; 4],
}

impl InstanceRaw {
    /// Builds the per-instance record from the values a
    /// [`Material`](crate::components::Material) contributes to a draw.
    ///
    /// This is the single place those values become GPU bytes. It takes the values rather
    /// than the `Material` itself for two reasons: the game (`gizmo`) and studio
    /// (`gizmo-studio`) render paths both build instances and have drifted before, and a
    /// `Material` owns a `wgpu::BindGroup`, so taking one would put this mapping out of reach
    /// of any test that does not open a GPU adapter.
    ///
    /// The anisotropy/clear-coat/subsurface triple is packed into one f32 slot **here**, by
    /// `pack_pbr_params`, rather than by the caller. It was the caller's job until the two
    /// paths were compared: the engine packed two decimal digits per field and studio still
    /// packed three, which is the layout the engine abandoned because it overflows `f32`'s
    /// exact-integer range. `gbuffer.wgsl` decodes the two-digit layout, so studio's instances
    /// would have decoded as a different material entirely — inert only because the editor's
    /// forward pipeline never reaches that shader. A value with one producer and one consumer
    /// should not be assembled at the call site.
    ///
    /// `unlit` is the shading-route flag (0 = deferred PBR, 1 = unlit/baked-lit, 2 = skybox).
    ///
    /// `ambient` and `emissive` are floored at zero here, not only in the `Material` builders:
    /// the fields on `Material` are `pub`, so a builder-side clamp is not an enforcement
    /// point. Light that subtracts is always a mistake, and it would drive the shader's
    /// `lit + ambient` negative. (`f32::max` also drops NaN, which would otherwise poison the
    /// whole fragment.)
    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub fn new(
        model: [[f32; 4]; 4],
        albedo_color: [f32; 4],
        roughness: f32,
        metallic: f32,
        unlit: f32,
        anisotropy: f32,
        clear_coat: f32,
        subsurface: f32,
        ambient: [f32; 3],
        emissive: [f32; 3],
    ) -> Self {
        Self {
            model,
            albedo_color,
            roughness,
            metallic,
            unlit,
            packed_pbr_params: pack_pbr_params(anisotropy, clear_coat, subsurface),
            ambient: [
                ambient[0].max(0.0),
                ambient[1].max(0.0),
                ambient[2].max(0.0),
                0.0,
            ],
            emissive: [
                emissive[0].max(0.0),
                emissive[1].max(0.0),
                emissive[2].max(0.0),
                0.0,
            ],
            optics: [0.0; 4],
            texture: [0.0; 4],
            skin: [0.0; 4],
        }
    }

    /// Carry where `material`'s base colour is: a layer of its texture pool's array, or (zero) its
    /// own texture. See [`InstanceRaw::texture`].
    #[must_use]
    #[inline]
    pub fn with_texture_of(mut self, material: &crate::components::Material) -> Self {
        self.texture[0] = material
            .pool
            .as_ref()
            .map_or(0.0, |slot| (slot.layer() + 1) as f32);
        self
    }

    /// Cut the instance away above a world height (`texture.zw`) — see
    /// [`MeshRenderer::clip_above`](crate::components::MeshRenderer::clip_above). `None` leaves it whole.
    #[must_use]
    #[inline]
    pub fn with_clip(mut self, above: Option<f32>) -> Self {
        let flags = self.texture[3] as u32 & !INSTANCE_CLIPPED;
        (self.texture[2], self.texture[3]) = match above {
            Some(h) => (h, (flags | INSTANCE_CLIPPED) as f32),
            None => (0.0, flags as f32),
        };
        self
    }

    /// Carry [`MeshRenderer::sway`](crate::components::MeshRenderer::sway) in `texture.w`, above its
    /// two flag bits: metres in steps of [`SWAY_STEP`], to 2 047 of them (ten metres), which with
    /// the flags is a whole number an `f32` holds exactly.
    #[must_use]
    #[inline]
    pub fn with_sway(mut self, metres: f32) -> Self {
        let flags = self.texture[3] as u32 & INSTANCE_FLAGS;
        let steps = (metres.max(0.0) / SWAY_STEP).round().min(2047.0) as u32;
        self.texture[3] = (flags | (steps << 2)) as f32;
        self
    }

    /// Carry [`MeshRenderer::fog_of_war`](crate::components::MeshRenderer::fog_of_war) in `texture.w`'s flags:
    /// `false` sets [`INSTANCE_FOG_EXEMPT`], which the G-buffer turns into a negative RT2 `.w` for the lighting
    /// pass to read.
    #[must_use]
    #[inline]
    pub fn with_fog_of_war(mut self, darkened: bool) -> Self {
        let flags = self.texture[3] as u32 & !INSTANCE_FOG_EXEMPT;
        self.texture[3] = (if darkened {
            flags
        } else {
            flags | INSTANCE_FOG_EXEMPT
        }) as f32;
        self
    }

    /// Carry a cut-out threshold in the slot `ambient.w` has always reserved.
    ///
    /// A separate step rather than an eleventh constructor argument: every caller that has no
    /// cut-outs — which is most of them — keeps the call it already had, and the field it lands
    /// in was padding, so the stride and every shader that indexes this buffer are untouched.
    /// See [`Material::alpha_cutoff`](crate::components::Material::alpha_cutoff).
    #[must_use]
    #[inline]
    pub fn with_alpha_cutoff(mut self, cutoff: f32) -> Self {
        self.ambient[3] = cutoff.clamp(0.0, 1.0);
        self
    }

    /// Carry a LOD crossfade in `ambient.w`, on top of the cut-out threshold there: negative, the whole
    /// part says which pixels this level keeps and the fraction is the threshold (`instance_keeps` in
    /// `common.wgsl`). `None` leaves the slot as it is, so an instance with no fade is unchanged.
    #[must_use]
    #[inline]
    pub fn with_lod_fade(mut self, fade: Option<crate::components::LodFade>) -> Self {
        if let Some(fade) = fade {
            let edge = (fade.edge * 256.0).round().clamp(1.0, 255.0);
            let whole = if fade.below { edge } else { edge + 256.0 };
            self.ambient[3] = -(whole + self.ambient[3].clamp(0.0, 0.999));
        }
        self
    }

    /// Carry [`MeshRenderer::receives_shadows`](crate::components::MeshRenderer::receives_shadows)
    /// in the sign of `emissive.w`: negative means "no shadow falls on this". The magnitude is
    /// [`with_reflectance`](Self::with_reflectance)'s and survives this call.
    ///
    /// The G-buffer copies the whole value to RT5's alpha for the lighting pass; the forward
    /// shader reads it directly. A half float keeps a sign and a magnitude down to well below any
    /// reflectance a material can ask for, so no new render target was needed for either.
    #[must_use]
    #[inline]
    pub fn with_shadow_receiving(mut self, receives: bool) -> Self {
        let w = self.emissive[3].abs();
        self.emissive[3] = if receives {
            w
        } else if w == 0.0 {
            // A zero has no sign a shader can rely on: spell out the default it stands for.
            -crate::components::DIELECTRIC_REFLECTANCE
        } else {
            -w
        };
        self
    }

    /// Carry what only a PBR material has in `ambient.xyz`: [`transmission`] and [`thickness`] for one
    /// that [draws as glass], and [`clear_coat_roughness`] for one with a coat. Only baked-lit reads
    /// `ambient` as light, so the slot is free on the path these are read on. And, for every material,
    /// what of the rain it sheds in `texture.y`: `1 −` [`porosity`].
    ///
    /// [`transmission`]: crate::components::Material::transmission
    /// [`thickness`]: crate::components::Material::thickness
    /// [draws as glass]: crate::components::Material::is_transmissive
    /// [`clear_coat_roughness`]: crate::components::Material::clear_coat_roughness
    /// [`porosity`]: crate::components::Material::porosity
    #[must_use]
    #[inline]
    pub fn with_lit_extras_of(mut self, material: &crate::components::Material) -> Self {
        self.texture[1] = 1.0 - material.porosity.clamp(0.0, 1.0);
        if material.is_transmissive() {
            self.ambient[0] = material.transmission;
            self.ambient[1] = material.thickness;
            self.optics[3] = (0xFF_FFFF - pack_volume(material.volume_transmittance())) as f32;
        }
        if material.material_type == crate::components::MaterialType::Pbr {
            let t = material.specular_tint;
            self.optics[0] = 1.0 - t.x;
            self.optics[1] = 1.0 - t.y;
            self.optics[2] = 1.0 - t.z;
        }
        if material.material_type == crate::components::MaterialType::Pbr
            && material.clear_coat > 0.0
        {
            self.ambient[2] = material.clear_coat_roughness;
        }
        self
    }

    /// Carry [`Material::reflectance`](crate::components::Material::reflectance) in the magnitude
    /// of `emissive.w`, keeping the sign [`with_shadow_receiving`](Self::with_shadow_receiving)
    /// put there.
    ///
    /// [`new`](Self::new) leaves it at zero, which every shader reads as
    /// [`DIELECTRIC_REFLECTANCE`](crate::components::DIELECTRIC_REFLECTANCE) (`dielectric_f0` in
    /// `common.wgsl`), so an instance that says nothing is still all zero bytes there.
    #[must_use]
    #[inline]
    pub fn with_reflectance(mut self, reflectance: f32) -> Self {
        let r = reflectance.clamp(crate::components::MIN_REFLECTANCE, 1.0);
        self.emissive[3] = if self.emissive[3] < 0.0 { -r } else { r };
        self
    }
}

/// A colour at 8 bits a channel, red highest: what `shader.wgsl`'s `volume_transmittance` unpacks.
fn pack_volume(t: gizmo_math::Vec3) -> u32 {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (byte(t.x) << 16) | (byte(t.y) << 8) | byte(t.z)
}

/// Per-material scalar parameters that accompany the textured-PBR bind group
/// (group 1, binding 6).  These carry the glTF factors that modulate the
/// sampled auxiliary maps so that an absent map falls back to the scalar value:
///
/// * `emissive` = emissiveFactor (× KHR_materials_emissive_strength) — multiplied
///   by the (white-default) emissive map, so absent map + zero factor = no emission.
/// * `normal_scale` = glTF normalTexture.scale — scales the tangent-space XY of the
///   (flat-default) normal map, so absent map = unperturbed geometric normal.
/// * `occlusion_strength` = glTF occlusionTexture.strength — lerps the (white-default)
///   AO map toward 1.0, so absent map = no occlusion.
/// * `uv` = KHR_texture_transform (offset / rotation / scale) applied to the UV
///   before every map is sampled; identity when the extension is absent.
///
/// std140 layout: four 16-byte vec4 slots → 64 bytes total.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct MaterialParams {
    /// xyz = emissive factor (linear), w = normal-map scale.
    pub emissive_and_normal_scale: [f32; 4],
    /// x = occlusion (AO) strength; y = UV rotation (radians); zw = UV offset.
    pub occlusion_uv_rot_offset: [f32; 4],
    /// xy = UV scale; z = alpha cutoff (glTF `AlphaMode::Mask`; 0.0 = no cutout,
    /// the g-buffer hard-`discard`s texels with `alpha < cutoff`); w = the lightmap's strength,
    /// 0 when the material has no lightmap ([`with_lightmap`](Self::with_lightmap)).
    pub uv_scale: [f32; 4],
    /// x = how deep the height map's black lies under its white, metres; 0 when the material has none
    /// ([`with_relief`](Self::with_relief)). yzw unused.
    pub relief: [f32; 4],
}

impl Default for MaterialParams {
    fn default() -> Self {
        // Neutral material: no emission, unit normal scale, unit AO strength,
        // identity UV transform (zero offset, zero rotation, unit scale).
        Self {
            emissive_and_normal_scale: [0.0, 0.0, 0.0, 1.0],
            occlusion_uv_rot_offset: [1.0, 0.0, 0.0, 0.0],
            uv_scale: [1.0, 1.0, 0.0, 0.0],
            relief: [0.0; 4],
        }
    }
}

impl MaterialParams {
    /// With a lightmap of this strength: what the lightmap holds is multiplied by it and replaces
    /// the surface's ambient and baked-volume light. 0 is no lightmap.
    #[must_use]
    pub fn with_lightmap(mut self, strength: f32) -> Self {
        self.uv_scale[3] = strength.max(0.0);
        self
    }

    /// With a height map this many metres deep. 0 is none.
    #[must_use]
    pub fn with_relief(mut self, depth: f32) -> Self {
        self.relief[0] = depth.max(0.0);
        self
    }

    /// Packs the glTF factors into the first three `vec4` slots the shader reads, in the order
    /// documented on the fields.
    pub fn new(
        emissive: [f32; 3],
        normal_scale: f32,
        occlusion_strength: f32,
        uv: UvTransform,
        alpha_cutoff: f32,
    ) -> Self {
        Self {
            emissive_and_normal_scale: [emissive[0], emissive[1], emissive[2], normal_scale],
            occlusion_uv_rot_offset: [occlusion_strength, uv.rotation, uv.offset[0], uv.offset[1]],
            uv_scale: [uv.scale[0], uv.scale[1], alpha_cutoff, 0.0],
            relief: [0.0; 4],
        }
    }
}

/// A UV-coordinate transform from `KHR_texture_transform` (offset, rotation in
/// radians, scale). The renderer applies one transform per material (derived
/// from the base-colour texture) to every map's sampled UV — see
/// `asset::loaders`. Its [`Default`] is the identity (no transform).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct UvTransform {
    /// UV translation, applied after the rotation and scale.
    pub offset: [f32; 2],
    /// UV rotation in radians, about the origin.
    pub rotation: f32,
    /// UV scale, applied first.
    pub scale: [f32; 2],
}

impl Default for UvTransform {
    fn default() -> Self {
        Self {
            offset: [0.0, 0.0],
            rotation: 0.0,
            scale: [1.0, 1.0],
        }
    }
}

impl UvTransform {
    /// True when this transform leaves UVs unchanged (identity).
    pub fn is_identity(&self) -> bool {
        self.offset == [0.0, 0.0] && self.rotation == 0.0 && self.scale == [1.0, 1.0]
    }
}

#[cfg(test)]
mod tonemap_default_tests {
    /// **A glass's volume reaches the shader as a colour at 8 bits a channel.** Light through its
    /// thickness keeps `color ^ (thickness / distance)`; packed into `optics.w` and unpacked as
    /// `shader.wgsl`'s `volume_transmittance` does.
    #[test]
    fn a_glass_volume_packs_into_the_route_flag_and_back() {
        use crate::components::MaterialDesc;
        use gizmo_math::Vec3;
        let once = MaterialDesc::new()
            .with_thickness(0.5)
            .with_attenuation(Vec3::new(0.25, 1.0, 0.5), 0.5);
        assert_eq!(
            once.volume_transmittance(),
            Vec3::new(0.25, 1.0, 0.5),
            "through its own distance, the colour"
        );
        let twice = once.clone().with_thickness(1.0).volume_transmittance();
        assert!(
            (twice - Vec3::new(0.0625, 1.0, 0.25)).abs().max_element() < 1e-6,
            "twice as far, squared: {twice}"
        );
        assert_eq!(
            once.clone()
                .with_attenuation(Vec3::new(0.25, 1.0, 0.5), 0.0)
                .volume_transmittance(),
            Vec3::ONE
        );
        assert_eq!(
            once.clone().with_thickness(0.0).volume_transmittance(),
            Vec3::ONE,
            "a thin pane has no volume"
        );

        let packed = super::pack_volume(Vec3::new(0.25, 1.0, 0.5));
        let back = (packed as f32) as u32;
        assert_eq!(back, packed, "exact in an f32");
        let unpacked =
            [(back >> 16) & 255, (back >> 8) & 255, back & 255].map(|v| v as f32 / 255.0);
        for (got, want) in unpacked.iter().zip([0.25, 1.0, 0.5]) {
            assert!((got - want).abs() <= 0.5 / 255.0 + 1e-6, "{unpacked:?}");
        }
        assert_eq!(
            super::pack_volume(Vec3::ONE),
            0xFF_FFFF,
            "white, so `optics.w` stores 0 for no volume"
        );
    }

    use super::*;

    /// **Upgrading must not restyle a game.** ACES was hard-coded in `post_process.wgsl`; making
    /// the curve selectable is only safe while the default is still ACES, in every place a
    /// default is produced.
    ///
    /// Three places, because they are three separate defaults and any one of them drifting would
    /// change what an existing scene renders with nothing failing to compile.
    #[test]
    fn every_default_is_still_aces() {
        assert_eq!(TonemapCurve::default(), TonemapCurve::Aces);
        assert_eq!(TonemapCurve::Aces.as_f32(), 3.0);
        assert_eq!(
            PostProcessUniforms::default().tonemap_curve,
            TonemapCurve::Aces.as_f32(),
            "the uniform block's default curve is no longer ACES"
        );
    }

    /// The shader selects on `< 0.5`, `< 1.5`, `< 2.5`, else ACES — so the discriminants have to
    /// be 0, 1, 2, 3 and no others. A reordering that kept them distinct would still misroute.
    #[test]
    fn the_discriminants_are_the_ones_the_shader_branches_on() {
        assert_eq!(TonemapCurve::None.as_f32(), 0.0);
        assert_eq!(TonemapCurve::Reinhard.as_f32(), 1.0);
        assert_eq!(TonemapCurve::ReinhardExtended.as_f32(), 2.0);
        assert_eq!(TonemapCurve::Aces.as_f32(), 3.0);
    }

    /// The block stays 16-byte aligned after the tone-mapping pair and the motion-blur vec4 +
    /// matrix, or every field the shader reads after `fog` shifts.
    #[test]
    fn the_block_is_still_a_whole_number_of_vec4s() {
        assert_eq!(std::mem::size_of::<PostProcessUniforms>() % 16, 0);
        assert_eq!(std::mem::size_of::<PostProcessUniforms>(), 368);
        assert_eq!(
            std::mem::offset_of!(PostProcessUniforms, reproject),
            96,
            "the matrix must start on a vec4 boundary"
        );
        assert_eq!(
            std::mem::offset_of!(PostProcessUniforms, inv_view_proj),
            192
        );
        assert_eq!(std::mem::offset_of!(PostProcessUniforms, fog_of_war), 256);
        // `particle_render.wgsl` reads these by their place, in fours.
        assert_eq!(std::mem::offset_of!(PostProcessUniforms, exposure), 8);
        assert_eq!(std::mem::offset_of!(PostProcessUniforms, tonemap_curve), 64);
        assert_eq!(
            std::mem::offset_of!(PostProcessUniforms, tonemap_white_point),
            68
        );
        assert_eq!(std::mem::offset_of!(PostProcessUniforms, display_fog), 320);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // These sizes are the Rust half of the GPU layout: bytemuck::Pod requires no interior or
    // trailing padding, and a size that moves means every shader indexing the buffer reads
    // shifted memory. It is only half — this test never opens a `.wgsl` file, and used to claim
    // it was "a contract with the WGSL side" while checking nothing on that side. The other half
    // is `crate::shader_contract`, which parses the shaders and compares their field offsets to
    // `offset_of!` on these structs. Keep both: this one fails first and reads clearly, that one
    // says which shader disagreed.
    /// A compact vertex is a packed one's first 28 bytes, to the bit, and the rest of what a shader
    /// reads of it is the default vertex's.
    #[test]
    fn a_compact_vertex_is_the_start_of_a_packed_one() {
        assert_eq!(std::mem::size_of::<CompactVertex>(), 28);
        let vertex = Vertex {
            position: [1.5, -2.0, 1.0e-3],
            color: [0.2, 0.7, 1.4, 0.5],
            normal: [0.6, -0.8, 0.0],
            ..Vertex::default()
        };
        let packed = GpuVertex::from(&vertex);
        let compact = CompactVertex::from(&vertex);
        assert_eq!(
            bytemuck::bytes_of(&compact),
            &bytemuck::bytes_of(&packed)[..28]
        );
        let back = Vertex::from(&compact);
        assert_eq!(GpuVertex::from(&back), packed, "read back, the same bits");
        let [own, others] = CompactVertex::desc();
        assert_eq!((own.array_stride, others.array_stride), (28, 0));
        let mut locations: Vec<u32> = (own.attributes.iter())
            .chain(others.attributes)
            .map(|a| a.shader_location)
            .collect();
        locations.sort_unstable();
        assert_eq!(locations, (0..8).collect::<Vec<_>>());
        let default = GpuVertex::from(&Vertex::default());
        for attribute in others.attributes {
            let full = GpuVertex::ATTRIBUTES[attribute.shader_location as usize];
            assert_eq!(*attribute, full, "read from a whole default vertex");
            let end = (full.offset + full.format.size()) as usize;
            assert!(end <= std::mem::size_of_val(&default));
        }
    }

    #[test]
    fn gpu_struct_sizes_match_the_shader_layout() {
        // 96 (was 92) since the vertex colour became RGBA; 104 since the lightmap's UV set.
        assert_eq!(std::mem::size_of::<Vertex>(), 104, "Vertex stride");
        assert_eq!(std::mem::size_of::<LightData>(), 64, "LightData = 4×vec4");
        // 128 (was 96) since `ambient` + `emissive` joined it, 144 with `optics`, 160 with `texture`.
        // EVERY shader that indexes `array<InstanceRaw>` must declare the same eleven vec4s or
        // `instances[i]` reads the wrong offsets for i > 0 — see
        // `every_instance_shader_declares_the_full_struct`.
        assert_eq!(std::mem::size_of::<InstanceRaw>(), 176, "InstanceRaw");
        assert_eq!(
            std::mem::size_of::<MaterialParams>(),
            64,
            "MaterialParams = 4×vec4"
        );
        assert_eq!(
            std::mem::size_of::<LocalShadowLayerRaw>(),
            80,
            "LocalShadowLayerRaw = mat4 + vec4"
        );
        // The fixed part is 3 440 bytes since the cascades' drawn parts, 2026-12-29 (3 376 before; 3 360 until the stars and the moon, 2026-12-28; 3 328 until the clouds' cubes, 2026-12-25; 3 312 before `wind`; 3 328 with `display_fog`, 2026-11-28 to 2026-11-30; 560 until `fog` / `fog_shape` and `shadow_bias` were
        // appended, 2026-11-02; 608 until the three `sky_*` rows, 2026-11-03; 656 until the local
        // shadow layers, 2026-11-11; 3 216 until `wetness`, 3 232 until the rain map, 2026-11-19); each light slot is 64 bytes of `LightData` and 4 of
        // `light_shadows`. Expressed against MAX_LIGHTS so raising the light ceiling does not
        // require editing three literals in three files (and so that forgetting one is not how the
        // layout drifts).
        assert_eq!(
            std::mem::size_of::<SceneUniforms>(),
            3440 + crate::frame_uniforms::MAX_LIGHTS * 68,
            "SceneUniforms total"
        );
    }

    /// An instance's sway rides `texture.w` above the two flags, in 5 mm steps the shader reads back
    /// (`surface.wgsl`'s `sway_reach`: `f32(u32(w) >> 2) * 0.005`), and neither disturbs the other.
    #[test]
    fn an_instance_s_sway_rides_above_its_flags() {
        let reach = |i: &InstanceRaw| ((i.texture[3] as u32) >> 2) as f32 * SWAY_STEP;
        let flags = |i: &InstanceRaw| i.texture[3] as u32 & 3;
        let plain = InstanceRaw::new(
            [[0.0; 4]; 4],
            [1.0; 4],
            0.5,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            [0.0; 3],
            [0.0; 3],
        );
        assert_eq!((reach(&plain), flags(&plain)), (0.0, 0));
        for metres in [0.0, 0.005, 0.08, 0.3, 1.0, 10.0] {
            let swaying = plain
                .with_clip(Some(2.5))
                .with_sway(metres)
                .with_fog_of_war(false);
            assert!(
                (reach(&swaying) - metres).abs() < SWAY_STEP * 0.51,
                "{metres} m rode as {}",
                reach(&swaying)
            );
            assert_eq!(flags(&swaying), INSTANCE_CLIPPED | INSTANCE_FOG_EXEMPT);
            assert_eq!(swaying.texture[2], 2.5, "the cut's height is kept");
            // Set again, and with the flags changed after: neither is lost.
            let again = swaying.with_sway(metres).with_clip(None);
            assert!((reach(&again) - metres).abs() < SWAY_STEP * 0.51);
            assert_eq!(flags(&again), INSTANCE_FOG_EXEMPT);
        }
        assert_eq!(
            reach(&plain.with_sway(1.0e6)),
            2047.0 * SWAY_STEP,
            "held to its ten metres"
        );
        assert_eq!(reach(&plain.with_sway(-1.0)), 0.0);
    }

    #[test]
    fn vertex_desc_offsets_are_packed_and_in_bounds() {
        let d = GpuVertex::desc();
        assert_eq!(d.array_stride as usize, std::mem::size_of::<GpuVertex>());
        assert_eq!(
            std::mem::size_of::<GpuVertex>(),
            60,
            "the packed vertex is 60 bytes"
        );

        // Offsets strictly increase, shader locations run 0..=7, everything fits.
        let mut prev: Option<u64> = None;
        for (i, a) in d.attributes.iter().enumerate() {
            assert_eq!(a.shader_location, i as u32, "attribute {i} shader_location");
            assert!(
                a.offset + a.format.size() <= d.array_stride,
                "attribute {i} runs past the stride"
            );
            if let Some(p) = prev {
                assert!(a.offset > p, "attribute {i} offset must increase");
            }
            prev = Some(a.offset);
        }
        // The attributes tile the stride exactly: no gap that a field could fall into unseen,
        // no overlap that would read one field as another.
        let covered: u64 = d.attributes.iter().map(|a| a.format.size()).sum();
        assert_eq!(
            covered, d.array_stride,
            "the attributes cover the vertex, byte for byte"
        );
    }

    /// A vertex comes back from its packing as itself, to the precision each format keeps: the
    /// position and both UV sets exactly, the colour to a half float (above 1 too), the normal and
    /// the tangent to 1/32767, the joints exactly, and the weights to 1/255 — summing to exactly
    /// 255, so a skinned vertex is neither shrunk nor swollen.
    #[test]
    fn a_vertex_survives_its_packing() {
        let v = Vertex {
            position: [1.25, -3.5, 1.0e4],
            color: [0.0021, 0.5, 3.75, 0.25],
            normal: [0.267_261_24, -0.534_522_5, 0.801_783_7],
            tex_coords: [-17.375, 2048.5],
            joint_indices: [0, 7, 127, 3],
            joint_weights: [0.333, 0.333, 0.334, 0.0],
            tangent: [0.0, 1.0, 0.0, -1.0],
            lightmap_uv: [0.125, 0.9375],
        };
        let g = GpuVertex::from(&v);
        assert_eq!(g.position, v.position);
        assert_eq!(g.tex_coords, v.tex_coords);
        assert_eq!(g.lightmap_uv, v.lightmap_uv);
        for (half, f) in g.color.iter().zip(v.color) {
            let back = half::f16::from_bits(*half).to_f32();
            assert!(
                (back - f).abs() <= f.abs() * 1.0e-3,
                "colour {f} came back as {back}"
            );
        }
        let snorm = |x: i16| (f32::from(x) / 32767.0).max(-1.0);
        for i in 0..3 {
            assert!(
                (snorm(g.normal[i]) - v.normal[i]).abs() < 1.0e-4,
                "normal {i}"
            );
        }
        assert_eq!(
            g.tangent.map(snorm),
            [0.0, 1.0, 0.0, -1.0],
            "the handedness stays exactly ±1"
        );
        assert_eq!(g.joint_indices, [0, 7, 127, 3]);
        assert_eq!(
            g.joint_weights.iter().map(|&w| u32::from(w)).sum::<u32>(),
            255,
            "{:?}",
            g.joint_weights
        );
        for i in 0..4 {
            assert!(
                (f32::from(g.joint_weights[i]) / 255.0 - v.joint_weights[i]).abs() <= 1.5 / 255.0,
                "weight {i}"
            );
        }
        // An unskinned vertex keeps zero weights — the identity in the shader.
        assert_eq!(GpuVertex::from(&Vertex::default()).joint_weights, [0; 4]);
    }

    // The Material lighting knobs are useless if they land in the wrong slot, and the wrong
    // slot is invisible: the shader would read a neighbouring field and quietly shade with it.
    #[test]
    fn instance_new_puts_the_material_knobs_in_their_own_slots() {
        let model = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [7.0, 8.0, 9.0, 1.0],
        ];
        let i = InstanceRaw::new(
            model,
            [0.1, 0.2, 0.3, 0.4],
            0.5,
            0.6,
            1.0,
            // Distinct per field so a swapped pair cannot pass the packed round trip below.
            0.77,
            0.055,
            0.33,
            [0.01, 0.02, 0.03],
            [4.0, 5.0, 6.0],
        );
        assert_eq!(i.model, model);
        assert_eq!(i.albedo_color, [0.1, 0.2, 0.3, 0.4]);
        assert_eq!(i.roughness, 0.5);
        assert_eq!(i.metallic, 0.6);
        assert_eq!(i.unlit, 1.0);
        assert_eq!(
            i.packed_pbr_params,
            pack_pbr_params(0.77, 0.055, 0.33),
            "the constructor packs the triple; no call site may assemble this slot"
        );
        // Distinct values on both sides so a swapped pair cannot pass.
        assert_eq!(
            i.ambient,
            [0.01, 0.02, 0.03, 0.0],
            "ambient must not pick up emissive"
        );
        assert_eq!(
            i.emissive,
            [4.0, 5.0, 6.0, 0.0],
            "emissive must not pick up ambient"
        );
    }

    /// The cut-out threshold rides in `ambient.w`, and it is a *separate* step so that a caller
    /// with no cut-outs keeps the constructor call it already had. Two things are locked here:
    /// that it lands in the padding slot rather than disturbing the ambient colour, and that it
    /// is clamped — a threshold above 1.0 would discard every texel and blank the surface, which
    /// looks exactly like the mesh not being drawn.
    /// `texture.w` holds two flags, and setting either keeps the other: a cut object left alone by the fog of
    /// war is 3, and taking its cut away leaves 2.
    #[test]
    fn the_clip_and_fog_flags_share_texture_w_without_clearing_each_other() {
        let base = InstanceRaw::new(
            [[0.0; 4]; 4],
            [1.0; 4],
            0.5,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            [0.0; 3],
            [0.0; 3],
        );
        assert_eq!(base.texture[3], 0.0, "nothing cut, darkened, by default");
        let both = base.with_fog_of_war(false).with_clip(Some(2.5));
        assert_eq!(
            (both.texture[2], both.texture[3]),
            (2.5, (INSTANCE_CLIPPED | INSTANCE_FOG_EXEMPT) as f32)
        );
        assert_eq!(both.with_clip(None).texture[3], INSTANCE_FOG_EXEMPT as f32);
        assert_eq!(
            both.with_fog_of_war(true).texture[3],
            INSTANCE_CLIPPED as f32
        );
    }

    #[test]
    fn an_alpha_cutoff_rides_in_the_ambient_padding_and_is_clamped() {
        let base = InstanceRaw::new(
            [[0.0; 4]; 4],
            [1.0; 4],
            0.5,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            [0.01, 0.02, 0.03],
            [0.04, 0.05, 0.06],
        );
        assert_eq!(base.ambient[3], 0.0, "no cut-out unless asked");

        let cut = base.with_alpha_cutoff(0.5);
        assert_eq!(cut.ambient[3], 0.5);
        assert_eq!(
            [cut.ambient[0], cut.ambient[1], cut.ambient[2]],
            [0.01, 0.02, 0.03],
            "the ambient colour is not disturbed"
        );
        assert_eq!(cut.emissive, base.emissive, "nor is emissive");

        assert_eq!(base.with_alpha_cutoff(9.0).ambient[3], 1.0, "clamped above");
        assert_eq!(
            base.with_alpha_cutoff(-1.0).ambient[3],
            0.0,
            "clamped below"
        );
    }

    #[test]
    fn instance_with_zero_knobs_is_byte_identical_to_the_pre_knob_record() {
        // The bit-identical-defaults promise, checked rather than hoped: a material that sets
        // no knob produces the same first 96 bytes it always did, and the 80 after them are all
        // zero — which is what makes the shader's `(lit + ambient) * base + emissive` collapse back
        // to `lit * base`, `optics` read as a white tint and no volume, `texture` as the
        // material's own base colour, and `skin` as no crowd's baked poses.
        let i = InstanceRaw::new(
            [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            [1.0, 1.0, 1.0, 1.0],
            0.5,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            [0.0; 3],
            [0.0; 3],
        );
        let bytes = bytemuck::bytes_of(&i);
        assert_eq!(
            &bytes[96..],
            &[0u8; 80],
            "unset knobs must be all-zero bytes"
        );
        assert_eq!(std::mem::offset_of!(InstanceRaw, ambient), 96);
        assert_eq!(std::mem::offset_of!(InstanceRaw, emissive), 112);
    }

    // A sign and a magnitude in one float: each write has to leave the other alone, in either
    // order, and a zero (which has no sign a shader can read) must not swallow the flag.
    #[test]
    fn reflectance_and_the_shadow_flag_share_a_slot_without_touching_each_other() {
        let base = InstanceRaw::new(
            [[0.0; 4]; 4],
            [1.0; 4],
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            [0.0; 3],
            [0.0; 3],
        );
        assert_eq!(
            base.emissive[3], 0.0,
            "an instance that says nothing stays zero"
        );
        assert_eq!(base.with_shadow_receiving(true).emissive[3], 0.0);
        let d = crate::components::DIELECTRIC_REFLECTANCE;
        assert_eq!(
            base.with_shadow_receiving(false).emissive[3],
            -d,
            "the flag on the default"
        );
        assert_eq!(base.with_reflectance(0.16).emissive[3], 0.16);
        assert_eq!(
            base.with_reflectance(0.16)
                .with_shadow_receiving(false)
                .emissive[3],
            -0.16
        );
        assert_eq!(
            base.with_shadow_receiving(false)
                .with_reflectance(0.16)
                .emissive[3],
            -0.16
        );
        assert_eq!(
            base.with_shadow_receiving(false)
                .with_reflectance(0.16)
                .with_shadow_receiving(true)
                .emissive[3],
            0.16
        );
        let floor = crate::components::MIN_REFLECTANCE;
        assert_eq!(
            base.with_reflectance(0.0).emissive[3],
            floor,
            "a zero would read as the default"
        );
        assert_eq!(
            base.with_shadow_receiving(false)
                .with_reflectance(0.0)
                .emissive[3],
            -floor
        );
        assert_eq!(base.with_reflectance(5.0).emissive[3], 1.0);
    }

    #[test]
    fn instance_new_floors_negative_and_nan_light() {
        let i = InstanceRaw::new(
            [[0.0; 4]; 4],
            [1.0; 4],
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            [-1.0, f32::NAN, 0.25],
            [f32::NEG_INFINITY, 2.0, f32::NAN],
        );
        assert_eq!(
            i.ambient,
            [0.0, 0.0, 0.25, 0.0],
            "negative/NaN ambient must be floored"
        );
        assert_eq!(
            i.emissive,
            [0.0, 2.0, 0.0, 0.0],
            "negative/NaN emissive must be floored"
        );
    }

    #[test]
    fn vertex_colour_attribute_carries_alpha() {
        // Vertex alpha reaches the GPU or it does not exist. A Float32x3 here is exactly the
        // bug that made decal/skid-mark layers draw as opaque geometry: the alpha was in the
        // Rust struct's neighbourhood but never described to the pipeline.
        let d = GpuVertex::desc();
        let colour = d
            .attributes
            .iter()
            .find(|a| a.shader_location == 1)
            .expect("colour attribute");
        assert_eq!(
            colour.format,
            wgpu::VertexFormat::Float16x4,
            "vertex colour must be RGBA — a three-component format silently drops the alpha channel"
        );
        // The attribute must cover the whole `color` field and nothing else.
        assert_eq!(
            colour.offset as usize,
            std::mem::offset_of!(GpuVertex, color)
        );
        assert_eq!(
            colour.offset as usize + 8,
            std::mem::offset_of!(GpuVertex, normal)
        );
    }

    #[test]
    fn a_default_vertex_is_opaque_white() {
        // The invariant that lets `baked_lit.wgsl` trust `in.color` instead of guessing:
        // "no colour in the source" is normalised to opaque white at import, so a black
        // vertex colour can only ever mean the author asked for black.
        assert_eq!(Vertex::default().color, [1.0, 1.0, 1.0, 1.0]);
    }

    // The instance buffer's element stride used to be policed here, by a hand-written list of ten
    // shader files and a count of `vec4<f32>` occurrences. It now lives in
    // `crate::shader_contract::every_instance_declaration_matches_the_bytes_rust_uploads`, which
    // takes its subjects from the shader directory and its answer from the offsets naga computes —
    // an eleventh shader is covered the day it is added, which a list cannot do.

    #[test]
    fn material_params_new_packs_fields_into_documented_slots() {
        let uv = UvTransform {
            offset: [0.1, 0.2],
            rotation: 0.5,
            scale: [2.0, 3.0],
        };
        let p = MaterialParams::new([1.0, 2.0, 3.0], 0.7, 0.4, uv, 0.25);
        // emissive.xyz + normal_scale
        assert_eq!(p.emissive_and_normal_scale, [1.0, 2.0, 3.0, 0.7]);
        // occlusion, uv.rotation, uv.offset.x, uv.offset.y
        assert_eq!(p.occlusion_uv_rot_offset, [0.4, 0.5, 0.1, 0.2]);
        // uv.scale.xy, alpha_cutoff, reserved 0
        assert_eq!(p.uv_scale, [2.0, 3.0, 0.25, 0.0]);
    }

    #[test]
    fn material_params_default_is_neutral() {
        let d = MaterialParams::default();
        assert_eq!(d.emissive_and_normal_scale, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(d.occlusion_uv_rot_offset, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(d.uv_scale, [1.0, 1.0, 0.0, 0.0]);
        // Default UvTransform folded into MaterialParams::new must reproduce Default.
        let via_new = MaterialParams::new([0.0; 3], 1.0, 1.0, UvTransform::default(), 0.0);
        assert_eq!(
            via_new.emissive_and_normal_scale,
            d.emissive_and_normal_scale
        );
        assert_eq!(via_new.occlusion_uv_rot_offset, d.occlusion_uv_rot_offset);
        assert_eq!(via_new.uv_scale, d.uv_scale);
    }

    #[test]
    fn uv_transform_is_identity_only_for_the_identity() {
        assert!(UvTransform::default().is_identity());
        assert!(!UvTransform {
            offset: [0.1, 0.0],
            ..Default::default()
        }
        .is_identity());
        assert!(!UvTransform {
            rotation: 0.001,
            ..Default::default()
        }
        .is_identity());
        assert!(!UvTransform {
            scale: [1.0, 2.0],
            ..Default::default()
        }
        .is_identity());
        // A non-unit scale of exactly 0 is still "not identity".
        assert!(!UvTransform {
            scale: [0.0, 0.0],
            ..Default::default()
        }
        .is_identity());
    }
}

#[cfg(test)]
mod pbr_pack_tests {
    use super::pack_pbr_params;
    use super::InstanceRaw;

    // Mirror gbuffer.wgsl fs_main's unpack of packed_params (in.inst_pbr.w) exactly.
    fn unpack(w: f32) -> (f32, f32, f32) {
        let subsurface = (w / 10_000.0).floor() / 100.0;
        let rem = w - (w / 10_000.0).floor() * 10_000.0;
        let clear_coat = (rem / 100.0).floor() / 100.0;
        let anisotropy = (rem - (rem / 100.0).floor() * 100.0) / 100.0;
        (anisotropy, clear_coat, subsurface)
    }

    /// The packer is private and the constructor is its only caller, so the round trip that
    /// actually ships is the one through `InstanceRaw::new` — including that the three values
    /// arrive in the right order. A swapped pair here is a material that shades as a different
    /// material, which is what the editor's own copy of this packing was doing.
    #[test]
    fn the_constructor_packs_what_the_shader_decodes() {
        let i = InstanceRaw::new(
            [[0.0; 4]; 4],
            [1.0; 4],
            0.5,
            0.0,
            0.0,
            0.3,
            0.7,
            0.05,
            [0.0; 3],
            [0.0; 3],
        );
        let (aniso, cc, ss) = unpack(i.packed_pbr_params);
        assert!((aniso - 0.3).abs() <= 0.011, "anisotropy {aniso}");
        assert!((cc - 0.7).abs() <= 0.011, "clear_coat {cc}");
        assert!((ss - 0.05).abs() <= 0.011, "subsurface {ss}");
    }

    // Regression: the legal clamped endpoint 1.0 must NOT overflow its 3-digit field into
    // the neighbour. Before the clamp, clear_coat=1.0 packed as floor(1000)*1000
    // which carried into the subsurface field (three-digit layout, since abandoned) → clear_coat read back as 0 and a phantom
    // subsurface≈0.01 appeared. Symmetric for anisotropy=1.0.
    #[test]
    fn endpoint_one_does_not_overflow_into_neighbours() {
        // clear_coat = 1.0, others 0 → clear_coat must survive (~0.999), no phantom subsurface.
        let (aniso, cc, ss) = unpack(pack_pbr_params(0.0, 1.0, 0.0));
        assert!(cc >= 0.99, "clear_coat=1.0 lost (got {cc})");
        assert_eq!(ss, 0.0, "clear_coat=1.0 leaked a phantom subsurface ({ss})");
        assert_eq!(
            aniso, 0.0,
            "clear_coat=1.0 leaked into anisotropy ({aniso})"
        );

        // anisotropy = 1.0 → survives, no leak into clear_coat.
        let (aniso, cc, ss) = unpack(pack_pbr_params(1.0, 0.0, 0.0));
        assert!(aniso >= 0.99, "anisotropy=1.0 lost (got {aniso})");
        assert_eq!(cc, 0.0, "anisotropy=1.0 leaked into clear_coat ({cc})");
        assert_eq!(ss, 0.0, "anisotropy=1.0 leaked into subsurface ({ss})");
    }

    // Ordinary mid-range values round-trip within the decimal-packing resolution.
    #[test]
    fn mid_range_values_round_trip() {
        let (aniso, cc, ss) = unpack(pack_pbr_params(0.3, 0.7, 0.05));
        assert!((aniso - 0.3).abs() <= 0.011, "aniso {aniso}");
        assert!((cc - 0.7).abs() <= 0.011, "clear_coat {cc}");
        assert!((ss - 0.05).abs() <= 0.011, "subsurface {ss}");
    }

    /// The endpoint test above only ever tried subsurface 0, and that is where this hid.
    ///
    /// Every field must survive every combination of the other two, which the old three-digit
    /// layout did not: `anisotropy = 1.0` with `subsurface ≥ 0.16` pushed the packed value past
    /// 2^24, where an f32's step exceeds 1, so the clamped 999 rounded to 1000 and carried into
    /// the clear-coat field. Anisotropy read back as **0.0** — full anisotropy rendering as none.
    /// Swept rather than spot-checked, because a spot check is exactly what missed it.
    #[test]
    fn every_combination_round_trips() {
        for i in 0..=100 {
            for j in (0..=100).step_by(5) {
                for k in (0..=100).step_by(5) {
                    let (a, c, s) = (i as f32 / 100.0, j as f32 / 100.0, k as f32 / 100.0);
                    let (da, dc, ds) = unpack(pack_pbr_params(a, c, s));
                    for (got, want, name) in [
                        (da, a, "anisotropy"),
                        (dc, c, "clear_coat"),
                        (ds, s, "subsurface"),
                    ] {
                        assert!(
                            (got - want).abs() <= 0.011,
                            "{name} {want} came back as {got} (a={a} c={c} s={s}) — a field is \
                             carrying into its neighbour"
                        );
                    }
                }
            }
        }
    }
}
