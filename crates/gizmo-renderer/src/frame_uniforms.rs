//! What goes into the per-frame uniform blocks, filled in one place.
//!
//! # Why this exists
//!
//! [`SceneUniforms`] is eighteen fields wide and [`PostProcessUniforms`] sixteen, and until this
//! module every draw loop filled them as an exhaustive struct literal of its own: the engine's
//! `default_render_pass`, `gizmo-studio`'s `execute_render_pipeline`, the renderer's own initial
//! buffers, and three demos with custom render callbacks. Six literals, one layout.
//!
//! An exhaustive literal looks like the safe option — leave a field out and it does not compile —
//! but the check it gives you is *"was every field filled?"*, and every one of them passed that.
//! The question worth asking is *"which field differs, and why?"*, and nothing was asking it:
//!
//! - **`PostProcessUniforms::cam_near`/`cam_far`** exist because DoF linearises depth with them,
//!   and a hardcoded 0.1/1000 miscalibrates the circle of confusion for any other far plane —
//!   that is what their comment in `gpu_types.rs` says. Five of the six sites hardcoded
//!   `0.1`/`2000.0` anyway. Only the engine path passed the real camera, so the editor viewport's
//!   DoF was miscalibrated for exactly the cameras the field was added for.
//! - **`SceneUniforms::cascade_params.x`** is documented in `common.wgsl` as the camera's z-near.
//!   Studio sent `cam_near`; the engine sent a literal `0.1`. They have disagreed for as long as
//!   both paths existed and nothing noticed, because *no shader reads `.x` today* — the drift was
//!   real and its cost was zero, which is the only reason it survived.
//! - **`SceneUniforms::exposure`** is likewise dead (`deferred_lighting.wgsl` says so in a comment:
//!   kept for layout stability, exposure is applied once in the post composite). The engine sent
//!   the camera's, studio sent `1.0`.
//!
//! Two dead fields drifting is not the problem. The problem is that a *live* field would have
//! drifted the same way and been just as invisible, and that the next field added to either block
//! has six literals to reach and no compiler complaint if it reaches five.
//!
//! So the derived work — the inverse view-projection, the packed `cascade_params` slots, the `w`
//! flags, the padding, the shadow-map texel size — happens here once, and the two paths' remaining
//! differences are values passed to one constructor. The ratchet test at the bottom of this file
//! keeps it that way: it scans the workspace rather than naming the files it knows about, so a
//! seventh call site is a test failure the day it is written.
//!
//! # What it does not do
//!
//! It does not merge the two render paths, and it does not decide that the values they pass *ought*
//! to agree. Studio still sends identity cascade matrices when the scene has no shadow-casting
//! light, still leaves point shadows off because its pass list records no cube, and still drives
//! exposure from the editor's slider instead of the camera. Those are choices, and after this they
//! read as choices — arguments at a call site with a reason next to them — instead of as two
//! literals nobody put side by side.

use crate::csm::{CASCADE_COUNT, SHADOW_MAP_RES};
use crate::gpu_types::{LightData, PostProcessUniforms, SceneUniforms};
use bytemuck::Zeroable;
use gizmo_math::{Mat4, Vec3};

/// Length of the shader's fixed light array, and therefore of [`SceneUniforms::lights`].
///
/// The shaders declare `lights: array<LightData, MAX_LIGHTS>` by hand — six of them do, and
/// `common.wgsl` is the source the rest compose in — so anything that builds the array on the CPU
/// must agree with them. That agreement is not left to care: `shader_contract`'s
/// `every_scene_uniform_declaration_matches_the_bytes_rust_uploads` parses every WGSL declaration
/// and compares field offsets *and* total span against this struct, so a raise that misses a
/// shader fails a test with the offending file named.
///
/// # Why 256
///
/// It was 10 (arbitrary ten survived), then 32 once selection was ranked and frustum-culled, and
/// both of those numbers were limited by the same thing: the lighting loop ran over **every** light
/// in the frame, per fragment, so the cap was a frame-time budget in disguise.
///
/// Clustering removed that link ([`crate::clustered`]). A fragment now loops over its own cluster's
/// list, bounded by
/// [`MAX_LIGHTS_PER_CLUSTER`](crate::clustered::MAX_LIGHTS_PER_CLUSTER) = 128 whatever the scene
/// holds, so what this constant limits is only how many lights a *frame* may carry, and the costs
/// are linear and small: 17 KiB of the scene block (20 720 bytes total, against a 64 KiB
/// uniform-binding floor everywhere WebGPU runs) and 0.1–0.8 ms of CPU assignment depending on how
/// many lights are actually in view.
///
/// Why not more: the light array lives in the *uniform* block, 64 bytes a light and 4 more for its
/// shadow's entry, so the hard ceiling is `(65536 - 3440) / 68` = 913 lights, and past a few hundred
/// the honest move is to put the array in a storage buffer rather than to inch this number toward a
/// cliff. 256 is a round number well inside the limit that no hand-lit scene is going to reach.
pub const MAX_LIGHTS: usize = 256;

/// The active camera, as *both* uniform blocks need it.
///
/// One struct rather than two because the scene block and the post block disagreeing about which
/// camera they describe is a bug with no symptom until someone turns DoF on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraFrame {
    /// The view-projection actually used to rasterise this frame — **jittered**, when TAA is on.
    /// The unjittered matrix is TAA's business and does not belong in the scene block.
    pub view_proj: Mat4,
    /// World-space camera position.
    pub position: Vec3,
    /// Normalised world-space forward, used for view-depth cascade selection.
    pub forward: Vec3,
    /// Near plane. Feeds `cascade_params.x` and the DoF depth linearisation.
    pub near: f32,
    /// Far plane. Feeds the DoF depth linearisation.
    pub far: f32,
    /// The single exposure knob, applied once over the composited HDR in the post pass.
    pub exposure: f32,
}

impl Default for CameraFrame {
    /// The fallback both render paths already used when the world contains no camera: an identity
    /// view at the origin looking down -Z, 0.1..2000, neutral exposure.
    fn default() -> Self {
        Self {
            view_proj: Mat4::IDENTITY,
            position: Vec3::ZERO,
            forward: Vec3::new(0.0, 0.0, -1.0),
            near: 0.1,
            far: 2000.0,
            exposure: 1.0,
        }
    }
}

/// The directional light the scene is lit and shadowed by.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SunFrame {
    /// Direction the sun points along, normalised.
    pub direction: Vec3,
    /// rgb = colour, w = intensity.
    pub color: [f32; 4],
    /// Whether the scene actually has a sun. Reaches the shaders as `sun_direction.w`, which gates
    /// the whole sun branch *and* the cascade lookup — a scene with no sun that claims one pays for
    /// a shadow sample against cascades built around a placeholder down-vector.
    pub present: bool,
    /// The sun's angular radius in radians — its shadows' softness; see
    /// `DirectionalLight::angular_radius`. Reaches the shaders as `tan()` of it in
    /// `camera_forward.w`, a slot that was free.
    pub angular_radius: f32,
    /// How far, in metres, contact shadows look toward the sun — see
    /// `DirectionalLight::contact_shadow_length`. 0 = off. Reaches the shaders as
    /// `cluster_depth.z`, a slot that was free.
    pub contact_shadow_length: f32,
}

impl Default for SunFrame {
    fn default() -> Self {
        Self {
            direction: Vec3::new(0.0, -1.0, 0.0),
            color: [1.0, 1.0, 1.0, 0.0],
            present: false,
            angular_radius: 0.0,
            contact_shadow_length: 0.0,
        }
    }
}

/// Everything the shadow lookups read out of the scene block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowFrame {
    /// World → light clip space per cascade, in shadow-array layer order.
    pub cascade_view_projs: [Mat4; CASCADE_COUNT],
    /// Far distance along the camera forward for cascades 0..3; `w` is the far edge of the covered
    /// range, which is what the shaders fade the shadow term out over.
    pub cascade_splits: [f32; CASCADE_COUNT],
    /// The local lights' shadows: which light casts through which layers, and each layer's
    /// projection. A path that does not draw the layers must leave this empty — the lookup would
    /// read whatever they held when last drawn.
    pub local: crate::local_shadows::LocalShadows,
    /// `ShadowSettings::depth_bias` and `normal_offset`, the multipliers on every lookup's bias.
    pub bias_scale: [f32; 2],
    /// `ShadowSettings::resolution`: the cascades' texels a side, which the soft-shadow filter steps by.
    pub resolution: u32,
    /// The part of each cascade's map its pass draws, as `uv` (`csm::CascadeFootprint::uv`).
    pub cascade_drawn: [[f32; 4]; CASCADE_COUNT],
}

impl Default for ShadowFrame {
    fn default() -> Self {
        Self {
            cascade_view_projs: [Mat4::IDENTITY; CASCADE_COUNT],
            // The splits the renderer's initial buffer has always carried; overwritten by the
            // cascade helper on the first real frame.
            cascade_splits: [1.0, 10.0, 50.0, 500.0],
            local: crate::local_shadows::LocalShadows::default(),
            bias_scale: [1.0, 1.0],
            resolution: SHADOW_MAP_RES,
            cascade_drawn: [[0.0, 0.0, 1.0, 1.0]; CASCADE_COUNT],
        }
    }
}

/// Environment/debug state that is a property of the renderer rather than of the scene.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EnvironmentFrame {
    /// Active environment preset, and the one being blended towards.
    pub preset: u32,
    /// Second preset of the blend pair.
    pub preset_2: u32,
    /// 0 = fully `preset`, 1 = fully `preset_2`.
    pub blend_t: f32,
    /// Debug shading mode (0 = normal shading).
    pub shading_mode: u32,
    /// The rendered camera's background, linear RGB (`Camera::clear_color`); `None` is
    /// [`DEFAULT_BACKGROUND`].
    pub clear_color: Option<[f32; 3]>,
    /// The colour a wireframe is drawn in (`WireframeConfig::color`); `None` keeps the lit
    /// colour.
    pub wireframe_color: Option<[f32; 3]>,
    /// The scene's fog (`Renderer::fog`); `None` keeps the environment preset's.
    pub fog: Option<Fog>,
    /// The height the fog starts at, for the picture in a level mirror: it is drawn from the eye's image
    /// under the mirror, and between the two there is no air — the mirror's own fog is what lies between
    /// it and the eye. `None`: fog all the way from the camera.
    pub fog_floor: Option<f32>,
    /// The sky that lights the scene (`Renderer::sky`); `None` keeps the environment preset's.
    pub sky: Option<Sky>,
    /// Rain on the scene (`Renderer::wetness`); `None` is dry.
    pub wetness: Option<Wetness>,
    /// Rain falling (`Renderer::rainfall`), which ripples the water [`wetness`](Self::wetness) leaves
    /// standing; `None`: none falls, and the water is still.
    pub rainfall: Option<crate::rain::Rainfall>,
    /// The rain map this frame drew (`crate::rain_map`): its matrix and its resolution. `None`: no map,
    /// and the rain falls everywhere it falls.
    pub rain_map: Option<(Mat4, u32)>,
    /// The wind (`Renderer::set_wind`); `None`: still air, and nothing sways.
    pub wind: Option<Wind>,
    /// Seconds since the last frame: where what sways was then, for its motion vector.
    pub since_last_frame: f32,
}

/// The wind over the scene — `Renderer::set_wind`: what moves a surface that sways
/// ([`MeshRenderer::sway`](crate::components::MeshRenderer::sway)) — a sail, a flag, a leaf.
///
/// It is drawn, not simulated: each vertex of a swaying surface is carried out along its normal
/// and a little down the wind by ripples that run down the wind at its pace, as far as the
/// surface's sway times the vertex's weight (its colour's alpha: 0 is pinned — a sail's edge on
/// its yard, a leaf's stem). The same in every pass, so its shadow sways with it and its motion
/// vector is its own. Lit surfaces only (`Pbr` and a game's `CustomSurface`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Wind {
    /// Where it blows toward, radians about +Y from +X (toward +Z at a quarter turn): a
    /// [`Wave`](gizmo_math::Wave)'s heading, a [`Sea::from_wind`](gizmo_math::Sea::from_wind)'s.
    pub heading: f32,
    /// Metres a second. A surface sways its full reach at 10 m/s, in proportion below, and a
    /// quarter more at most above.
    pub speed: f32,
    /// How gusty it is, 0 … 1: the share by which its strength rises and falls as gusts tens of
    /// metres long pass.
    pub gusts: f32,
}

impl Wind {
    /// A wind toward `heading` at `speed` m/s, a third of it in gusts.
    #[must_use]
    pub fn new(heading: f32, speed: f32) -> Self {
        Self {
            heading,
            speed: speed.max(0.0),
            gusts: 0.35,
        }
    }

    /// The same wind, `gusts` (0 … 1) of its strength coming and going.
    #[must_use]
    pub fn with_gusts(mut self, gusts: f32) -> Self {
        self.gusts = gusts.clamp(0.0, 1.0);
        self
    }

    /// As the shaders read it: its velocity along world X and Z, and its gusts.
    #[must_use]
    pub fn uniform(&self) -> [f32; 3] {
        let (s, c) = self.heading.sin_cos();
        [c * self.speed, s * self.speed, self.gusts]
    }

    /// The most a surface of `sway` metres is carried from its place, whatever the wind: what its
    /// box is widened by for culling (`surface.wgsl`'s `wind_sway` is bounded by it).
    #[must_use]
    pub fn reach(sway: f32) -> f32 {
        2.0 * sway.max(0.0)
    }
}

/// How a [`Fog`] thickens with distance.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum FogMode {
    /// `1 - e^(-τ)`, where `τ` is the thickness passed through, thinning with height. What a real
    /// haze does, and what the presets do.
    #[default]
    Exponential,
    /// `1 - e^(-τ²)`: nearly clear close up, then closing in fast.
    ExponentialSquared,
    /// A straight ramp from `start` metres to [`Fog::density`], which here is the distance at which it
    /// is solid. Takes no account of height. See [`Fog::linear`].
    Linear {
        /// Where the ramp starts, in metres.
        start: f32,
    },
}

/// One environment preset's fog: colour, density and height falloff. The base height is −5 m for all of
/// them.
fn preset_fog(preset: u32) -> ([f32; 3], f32, f32) {
    match preset {
        // Sunset Gold
        0 => ([0.85, 0.38, 0.15], 0.025, 0.08),
        // Studio Neutral
        1 => ([0.2, 0.22, 0.25], 0.008, 0.04),
        // Midnight Neon
        2 => ([0.12, 0.02, 0.25], 0.035, 0.12),
        // Daylight
        _ => ([0.5, 0.6, 0.7], 0.015, 0.05),
    }
}

/// The fog a frame stands in, as `height_fog` in `common.wgsl` reads it: rgb + density, then height
/// falloff, base height, mode (0 exponential, 1 squared, 2 linear) and where a linear ramp starts — in
/// the other modes, how much of the fog's thinning is before the camera ([`above_floor`]), 1. A
/// hand-set [`Fog`] replaces the preset's outright.
///
/// Settled here, once a frame, because the answer is the same for every fragment and a phone pays for a
/// fragment shader's branches whether or not it takes them.
fn frame_fog(preset: u32, preset_2: u32, blend_t: f32, fog: Option<Fog>) -> ([f32; 4], [f32; 4]) {
    if let Some(f) = fog {
        let (mode, start) = match f.mode {
            FogMode::Exponential => (0.0, 1.0),
            FogMode::ExponentialSquared => (1.0, 1.0),
            FogMode::Linear { start } => (2.0, start),
        };
        let [r, g, b] = f.color;
        return (
            [r, g, b, f.density.max(0.0)],
            [f.height_falloff.max(0.0), f.base_height, mode, start],
        );
    }
    let (mut color, mut density, mut falloff) = preset_fog(preset);
    if blend_t > 0.001 {
        let mix = |a: f32, b: f32| a * (1.0 - blend_t) + b * blend_t;
        let (color_2, density_2, falloff_2) = preset_fog(preset_2);
        color = [
            mix(color[0], color_2[0]),
            mix(color[1], color_2[1]),
            mix(color[2], color_2[2]),
        ];
        density = mix(density, density_2);
        falloff = mix(falloff, falloff_2);
    }
    (
        [color[0], color[1], color[2], density],
        [falloff, -5.0, 0.0, 1.0],
    )
}

/// The fog of a view from `eye`, `floor` metres up and more of it only: what `height_fog` starts its
/// integral along a ray at. The part of the ray under the floor climbs to it whatever its slope, so what
/// the fog has thinned by there is one number for the frame, and the shader does nothing more.
///
/// The eye's image under a sea is as deep as the eye is high, where a fog that thins with height is
/// thickest: from sixty metres up Karayel's island stood in the water as a white paper cut-out
/// (2026-12-25), and the higher the camera the whiter.
fn above_floor(
    (mut fog, mut shape): ([f32; 4], [f32; 4]),
    eye: f32,
    floor: Option<f32>,
) -> ([f32; 4], [f32; 4]) {
    let thins = shape[0] * (floor.unwrap_or(eye) - eye).max(0.0);
    if shape[2] > 1.5 || thins <= 0.0 {
        return (fog, shape);
    }
    if thins > 60.0 {
        // Past what a float holds, and past seeing anything in the mirror from up there.
        fog[3] = 0.0;
        shape[0] = 0.0;
    } else {
        shape[3] = (-thins).exp();
    }
    (fog, shape)
}

/// What fills the frame where nothing is drawn when the camera asks for nothing else
/// (`Camera::clear_color`), linear RGB: a dark grey, on every path.
///
/// The deferred path drew this and the forward-only path a light blue (0.4, 0.6, 0.9) until
/// 2026-11-11, which `Camera::clear_color`'s docs wrote down as each path's own: a game with no
/// background of its own was dark on the desktop and sky blue in a browser and on a phone, and the
/// low-alpha lines of a grid material all but vanished against the blue.
pub const DEFAULT_BACKGROUND: [f32; 3] = [0.05, 0.05, 0.05];

/// Height fog, set by hand rather than by the environment preset — `Renderer::fog`.
///
/// The deferred pass integrates it along each view ray: `density` is how thick it is at
/// `base_height`, thinning by `exp(-height_falloff · h)` above it. The presets' numbers, for scale:
/// density 0.008–0.035, falloff 0.04–0.12, base −5 m. Applies to geometry; the empty background
/// is `Camera::clear_color` or [`DEFAULT_BACKGROUND`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Fog {
    /// Linear RGB the fog fades toward.
    pub color: [f32; 3],
    /// How the fog thickens with distance. See [`FogMode`].
    pub mode: FogMode,
    /// Thickness at `base_height`, per metre. 0 = no fog at all.
    pub density: f32,
    /// How fast it thins with height, per metre. 0 = the same at every height.
    pub height_falloff: f32,
    /// The height (metres) `density` is measured at.
    pub base_height: f32,
    /// Mixed in the display encoding, after the tone mapping, as three.js fogs a material
    /// ([`in_display_space`](Self::in_display_space)); `false`, the default: in the scene's light, before it.
    pub display: bool,
}

impl Fog {
    /// Fog of `color` and `density`, thinning by 0.05 per metre above −5 m (the default preset's
    /// shape).
    pub fn new(color: [f32; 3], density: f32) -> Self {
        Self {
            color,
            mode: FogMode::Exponential,
            density: density.max(0.0),
            height_falloff: 0.05,
            base_height: -5.0,
            display: false,
        }
    }

    /// A fog with no height to it, clear out to `start` metres and solid from `end`.
    pub fn linear(color: [f32; 3], start: f32, end: f32) -> Self {
        let start = start.max(0.0);
        Self {
            mode: FogMode::Linear { start },
            ..Self::new(color, end.max(start + 0.001))
        }
    }

    /// The same fog, closing in as the square of its thickness: clear for longer, then quickly. `density`
    /// keeps its meaning.
    pub fn squared(mut self) -> Self {
        self.mode = FogMode::ExponentialSquared;
        self
    }

    /// The same fog, mixed as three.js mixes its `Fog` / `FogExp2`: after the tone mapping and the display encoding,
    /// toward the fog colour's linear value (`fog_fragment` follows `colorspace_fragment`). Far geometry keeps its own
    /// darkness much longer than a fog in the scene's light lets it — a dark forest at the horizon stays dark green
    /// where the light-space mix turns it a pale grey-green. The composite mixes it, once a pixel, where the tone
    /// mapping is done: the draws stand in no fog, and the composite finds each pixel's distance from the depth, as
    /// the fog of war finds its ground. Any curve, look-up or exposure. What blends over a surface (a pane, a
    /// particle) takes the fog of the surface behind it, which writes the depth.
    ///
    /// Until 2026-11-30 each draw mapped its colour as the composite would, mixed there and mapped back: a phone
    /// paid that per fragment, overdraw included — 4.4 ms of Aevum's 17.4 ms lit pass on an Adreno 618 — and it
    /// worked only with a curve it could undo.
    #[must_use]
    pub fn in_display_space(mut self) -> Self {
        self.display = true;
        self
    }

    /// The same fog, thinning by `falloff` per metre above `base_height`.
    pub fn with_height(mut self, falloff: f32, base_height: f32) -> Self {
        self.height_falloff = falloff.max(0.0);
        self.base_height = base_height;
        self
    }
}

/// The sky that lights the scene, set by hand rather than by the environment preset —
/// `Renderer::sky`.
///
/// A gradient over directions: `zenith` straight up, `horizon` level, `ground` straight down,
/// blended by the square root of the elevation, so most of the sky is near the horizon colour, as
/// a real one is. It replaces the preset's sky everywhere the scene is lit by its surroundings:
/// the ambient light every surface gets (from the gradient around its normal) and what a shiny
/// one reflects (the gradient along its mirror direction, softened toward the average as it gets
/// rougher) — on both draw paths. Reflection probes, where present, still win inside their boxes.
/// It is the background only when asked to be ([`background`](Self::background), which an
/// [`atmosphere`](Self::atmosphere) is from the start): otherwise pair it with
/// `Camera::clear_color` (the horizon colour, usually), and with [`Fog`] of the same colour if far
/// things should fade into it.
///
/// The presets, for scale: their skies run 0.05–1.0 per channel at intensity 1.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Sky {
    /// Linear RGB straight up.
    pub zenith: [f32; 3],
    /// Linear RGB at the horizon.
    pub horizon: [f32; 3],
    /// Linear RGB straight down — the light bounced off the ground.
    pub ground: [f32; 3],
    /// Multiplies all three. 0 = no light from the surroundings at all.
    pub intensity: f32,
    /// Drawn behind the scene too, where nothing else is — with the sun's disc when the scene has a
    /// sun — instead of the camera's clear colour. `false` by default: the sky lit the scene and was
    /// never seen, so a game matched `Camera::clear_color` to it by hand, and a sky that changes
    /// across the dome (an [`atmosphere`](Self::atmosphere)) had nowhere to show.
    pub background: bool,
    /// An atmosphere's haze (turbidity), or negative for a gradient — see
    /// [`atmosphere`](Self::atmosphere).
    haze: f32,
    /// The clouds over an atmosphere ([`with_clouds`](Self::with_clouds)); `None`: a clear sky.
    clouds: Option<Clouds>,
    /// How bright its stars are ([`with_stars`](Self::with_stars)); 0: none.
    stars: f32,
    /// The moon the scene's sun is drawn as ([`with_moon`](Self::with_moon)); `None`: the sun's disc.
    moon: Option<Moon>,
}

/// A moon in a [`Sky`] — [`Sky::with_moon`]: its face, with its seas, lit as far as its phase has it.
///
/// It stands where the scene's sun does (the `DirectionalLight` with `LightRole::Sun`), which at night is
/// the moon's light: what it lights, the shadows it throws and its glitter on the water all come from
/// where it is seen.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Moon {
    /// 0 new, 0.25 first quarter (its right half lit), 0.5 full, 0.75 last quarter, 1 new again.
    pub phase: f32,
    /// How far across it is from its middle to its edge, radians. The real one's is 0.0045, a quarter of
    /// a degree: nine pixels across in a 1080-line picture sixty degrees high. Films draw it larger.
    pub radius: f32,
    /// Multiplies how bright its face is, over the scene's sun's own colour and intensity.
    pub brightness: f32,
}

impl Moon {
    /// The real moon at `phase` (0 new, 0.5 full, 1 new again).
    #[must_use]
    pub fn new(phase: f32) -> Self {
        Self {
            phase: phase.rem_euclid(1.0),
            radius: 0.0045,
            brightness: 1.0,
        }
    }

    /// The same moon, `times` as large.
    #[must_use]
    pub fn with_size(mut self, times: f32) -> Self {
        self.radius = (0.0045 * times).clamp(0.0005, 0.5);
        self
    }

    /// The same moon, its face `brightness` times as bright.
    #[must_use]
    pub fn with_brightness(mut self, brightness: f32) -> Self {
        self.brightness = brightness.max(0.0);
        self
    }
}

/// Clouds over a [`Sky::atmosphere`] — [`Sky::with_clouds`]: a layer of broken cloud, lit by the
/// scene's sun as it reaches them (white at noon, burning along their edges at sunset) and by the
/// sky above, drifting on a wind of their own. Part of the sky: what is seen behind the scene, what
/// water and every glossy surface reflect, what the dome lights by.
///
/// On the desktop they are heaps of cloud a kilometre and more tall ([`clouds`](crate::clouds)) that shade
/// the ground, the water and the lit air under them. The forward-only path draws one flat layer, with
/// no shadow.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Clouds {
    /// The share of the sky they fill, 0 (none) to 1 (overcast, nearly).
    pub cover: f32,
    /// Where they drift toward, radians about +Y from +X (toward +Z at a quarter turn).
    pub heading: f32,
    /// How fast, metres a second.
    pub speed: f32,
    /// How much of the sun the thickest of them keep off what is under them, 0 (none) to 1 (nearly
    /// all).
    pub shadow: f32,
    /// Lightning in them this frame: toward where (radians, as [`heading`](Self::heading)) and how
    /// bright, 0 for none — see [`flashing`](Self::flashing).
    pub flash: [f32; 2],
}

impl Clouds {
    /// Clouds over `cover` of the sky, drifting toward +X at eight metres a second.
    #[must_use]
    pub fn new(cover: f32) -> Self {
        Self {
            cover: cover.clamp(0.0, 1.0),
            heading: 0.0,
            speed: 8.0,
            shadow: 0.75,
            flash: [0.0; 2],
        }
    }

    /// The same clouds lit from inside by lightning toward `heading`, `strength` bright (about 1 for a
    /// near stroke, in the scene's light units). For a frame at a time: a game hands the sky a flash
    /// that flickers and dies. The sky, the water and what else mirrors the clouds show it; what it
    /// throws on the scene is a light of the game's own. The clouds are not drawn again for it. On
    /// the forward-only path the sky and the water show it, and no other surface mirrors it: those read the
    /// sky from a cube that is not drawn again for a flash.
    #[must_use]
    pub fn flashing(mut self, heading: f32, strength: f32) -> Self {
        self.flash = [heading, strength.max(0.0)];
        self
    }

    /// The same clouds keeping `shadow` of the sun off what is under them (0 – 1).
    #[must_use]
    pub fn with_shadow(mut self, shadow: f32) -> Self {
        self.shadow = shadow.clamp(0.0, 1.0);
        self
    }

    /// The same clouds drifting toward `heading` at `speed` m/s.
    #[must_use]
    pub fn drifting(mut self, heading: f32, speed: f32) -> Self {
        self.heading = heading;
        self.speed = speed.max(0.0);
        self
    }

    /// As the shaders read them at `elapsed` seconds: the cover in the fraction and the heading in
    /// the whole part (256ths of a turn) of one number, and how far they have drifted, in the
    /// layer's heights.
    #[must_use]
    pub fn uniform(&self, elapsed: f32) -> [f32; 2] {
        let turn = (self.heading / std::f32::consts::TAU).rem_euclid(1.0);
        let step = (turn * 256.0).round().rem_euclid(256.0);
        [
            step + self.cover.clamp(0.0, 0.995),
            self.speed * elapsed / 2500.0,
        ]
    }
}

impl Sky {
    /// A sky of three colours, at intensity 1.
    pub fn gradient(zenith: [f32; 3], horizon: [f32; 3], ground: [f32; 3]) -> Self {
        Self {
            zenith,
            horizon,
            ground,
            intensity: 1.0,
            background: false,
            haze: -1.0,
            clouds: None,
            stars: 0.0,
            moon: None,
        }
    }

    /// The sky an atmosphere makes of the scene's sun: sunlight scattered by air (blue overhead,
    /// pale toward the horizon, where the path through it is long) and by haze (the bright glow
    /// round the sun), reddening as the sun goes down and its light crosses more air. It follows
    /// the scene's sun — the `DirectionalLight` with `LightRole::Sun` — wherever that stands; with
    /// no sun it is a night's dark dome. Drawn [behind the scene](Self::background) from the
    /// start.
    ///
    /// `haze` is the air's turbidity: `2` a clear day, `4` an ordinary one, `8` and more a white,
    /// milky sky. `ground` is what lies under the horizon (the sea's colour, a land's), which the
    /// dome fades into below it and which lights surfaces from underneath.
    ///
    /// The model is Preetham, Shirley and Smits' analytic daylight (1999) in its single-scattering
    /// form — Rayleigh and Mie extinction over the relative air mass, their two phase functions —
    /// evaluated per direction in the shaders (`common.wgsl`'s `atmosphere_sky`): no table, no
    /// texture, and the same function lights, reflects and is the background.
    pub fn atmosphere(haze: f32, ground: [f32; 3]) -> Self {
        Self {
            zenith: [1.0; 3],
            horizon: [0.0; 3],
            ground,
            intensity: 1.0,
            background: true,
            haze: haze.clamp(1.0, 20.0),
            clouds: None,
            stars: 0.0,
            moon: None,
        }
    }

    /// The same sky with `clouds` over it. An [`atmosphere`](Self::atmosphere)'s only: a hand-set
    /// gradient has no sun's light to light them by, and keeps none.
    #[must_use]
    pub fn with_clouds(mut self, clouds: Clouds) -> Self {
        self.clouds = Some(clouds);
        self
    }

    /// The same sky with stars in it, `brightness` bright (1 for a clear, dark night), and the Milky Way
    /// across them: seen where the sky is drawn [behind the scene](Self::background), under its clouds,
    /// and dimmed toward the horizon. They light nothing. Their brightness is their own, whatever the
    /// sky's [`intensity`](Self::intensity).
    ///
    /// They come out as the scene's sun goes down, from three degrees under the horizon to twelve. Under a
    /// [`moon`](Self::with_moon), or with no sun in the scene, they are out.
    #[must_use]
    pub fn with_stars(mut self, brightness: f32) -> Self {
        self.stars = brightness.max(0.0);
        self
    }

    /// The same sky with the scene's sun drawn as `moon`: a night's sky, whose light is the moon's.
    #[must_use]
    pub fn with_moon(mut self, moon: Moon) -> Self {
        self.moon = Some(moon);
        self
    }

    /// The stars and the moon as `sky_background.wgsl` reads them (`SceneUniforms::night`).
    pub(crate) fn night(&self) -> [f32; 4] {
        let [phase, radius, brightness] = self.moon.map_or([0.0; 3], |m| {
            [1.0 + m.phase.rem_euclid(1.0), m.radius, m.brightness]
        });
        [self.stars, phase, radius, brightness]
    }

    /// An atmosphere's haze and the clouds over it; `None` for any other sky, or a cover of none.
    pub(crate) fn clouds_over_air(&self) -> Option<(f32, Clouds)> {
        self.clouds
            .filter(|c| self.haze >= 0.0 && c.cover > 0.0)
            .map(|c| (self.haze, c))
    }

    /// The same sky, drawn behind the scene or not — see [`background`](Self::background).
    pub fn with_background(mut self, background: bool) -> Self {
        self.background = background;
        self
    }

    /// The same atmosphere tinted: each channel of it multiplied (white, the default, leaves it
    /// as the air makes it). A gradient's colours are its own.
    pub fn with_tint(mut self, tint: [f32; 3]) -> Self {
        if self.haze >= 0.0 {
            self.zenith = tint;
        }
        self
    }

    /// Whether this is an [`atmosphere`](Self::atmosphere).
    pub fn is_atmosphere(&self) -> bool {
        self.haze >= 0.0
    }

    /// The same colour from every direction — flat ambient light.
    pub fn uniform(color: [f32; 3]) -> Self {
        Self::gradient(color, color, color)
    }

    /// The same sky, brighter or dimmer.
    pub fn with_intensity(mut self, intensity: f32) -> Self {
        self.intensity = intensity.max(0.0);
        self
    }
}

/// Rain on the scene: how wet its surfaces are — `Renderer::wetness`.
///
/// Water darkens what it soaks into and smooths it, and where it stands it is a flat mirror. Only what
/// faces up takes it — a road, a roof, the bonnet of a car — so a wall stays near dry; puddles stand
/// only on the flat. Glass and water surfaces are left alone, and so are unlit ones. Read by every lit
/// and baked-lit draw on both paths (`gizmo::surface::rain_on`); the reflections are screen-space
/// reflections' (`SsrState`), so on the forward-only path a puddle reflects the sky and the probes.
///
/// What is under cover stays dry: the scene's depth from straight above around the camera
/// (`crate::rain_map`) keeps the rain off whatever something lies over — a bridge's deck, a roof, a parked
/// car — on the forward-only path too, unless the game says not to (`ShadowSettings::draws_rain_map`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Wetness {
    /// 0 dry … 1 soaked: how dark and smooth an up-facing surface is. Soaked, its colour is 0.6 of
    /// what it was dry and its roughness at most 0.2.
    pub level: f32,
    /// 0 … 1: how much of the flat ground stands under water, as a fraction of it (to about 1 %).
    /// A puddle is mirror-smooth (roughness 0.03), flat whatever the normal map says, and as dark as
    /// soaked ground. Puddles grow with [`level`](Self::level) too: none on dry ground.
    pub puddles: f32,
    /// A puddle's size, in metres across. 4 by default.
    pub puddle_size: f32,
}

impl Wetness {
    /// Surfaces this wet (`level`, 0 … 1), with no puddles.
    pub fn new(level: f32) -> Self {
        Self {
            level: level.clamp(0.0, 1.0),
            puddles: 0.0,
            puddle_size: 4.0,
        }
    }

    /// The same, with this much of the flat ground under water (0 … 1).
    pub fn with_puddles(mut self, puddles: f32) -> Self {
        self.puddles = puddles.clamp(0.0, 1.0);
        self
    }

    /// The same, with puddles this size, in metres across.
    pub fn with_puddle_size(mut self, metres: f32) -> Self {
        self.puddle_size = metres.max(0.01);
        self
    }

    /// As the scene uniform holds it: x = level, y = puddles, z = 1 / puddle size, w = the rings rain falling
    /// leaves on its water, per square metre per second (`Rainfall::ripples`, 0 while none falls).
    pub(crate) fn uniform(self, ripples: f32) -> [f32; 4] {
        [
            self.level.clamp(0.0, 1.0),
            self.puddles.clamp(0.0, 1.0),
            1.0 / self.puddle_size.max(0.01),
            ripples.max(0.0),
        ]
    }
}

/// One frame's worth of scene state, in the terms the caller has it.
///
/// Build it with `..Default::default()` and fill what you actually know: a caller that has no sun,
/// no lights and no cascades says so by leaving them alone, rather than by hand-zeroing a ten-entry
/// light array — which is what the demos were doing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneFrame {
    /// Where the camera is and what it can see.
    pub camera: CameraFrame,
    /// The scene's sun, if it has one.
    pub sun: SunFrame,
    /// Point + spot lights, `num_lights` of them live.
    pub lights: [LightData; MAX_LIGHTS],
    /// How many entries of [`Self::lights`] are live.
    pub num_lights: u32,
    /// How many of the first live [`Self::lights`] a baked-lit surface takes direct light from — those
    /// not `in_bake` (`SceneUniforms::unbaked_lights`).
    pub unbaked_lights: u32,
    /// The shadow cascades and their settings.
    pub shadows: ShadowFrame,
    /// The sky preset, the blend towards the next one, and the debug shading mode.
    pub environment: EnvironmentFrame,
    /// Seconds since start, driving fluid caustics and the SSGI sample rotation. Left at zero this
    /// is not "no animation" but *frozen* animation — both paths shipped that bug once.
    pub elapsed_time: f32,
}

impl Default for SceneFrame {
    fn default() -> Self {
        Self {
            camera: CameraFrame::default(),
            sun: SunFrame::default(),
            lights: [LightData::default(); MAX_LIGHTS],
            num_lights: 0,
            unbaked_lights: 0,
            shadows: ShadowFrame::default(),
            environment: EnvironmentFrame::default(),
            elapsed_time: 0.0,
        }
    }
}

impl SceneUniforms {
    /// Lay one frame out for the GPU.
    ///
    /// Everything derived is derived here: the `w` flags, the inverse view-projection that the
    /// fullscreen unprojecting passes read instead of computing per fragment, the four
    /// `cascade_params` slots, and the padding that keeps the block's offsets where every shader's
    /// partial copy of the struct expects them.
    #[must_use]
    pub fn new(frame: &SceneFrame) -> Self {
        let SceneFrame {
            camera,
            sun,
            lights,
            num_lights,
            unbaked_lights,
            shadows,
            environment,
            elapsed_time,
        } = frame;

        let flash = (environment.sky.and_then(|s| s.clouds_over_air()))
            .map_or([0.0; 2], |(_, clouds)| clouds.flash);
        // A fog in the display encoding is the composite's (`PostProcessUniforms::with_display_fog`): the draws stand in
        // none, an exponential fog of no density.
        let (fog, fog_shape) = match environment.fog {
            Some(f) if f.display => ([f.color[0], f.color[1], f.color[2], 0.0], [0.0; 4]),
            fog => above_floor(
                frame_fog(
                    environment.preset,
                    environment.preset_2,
                    environment.blend_t,
                    fog,
                ),
                camera.position.y,
                environment.fog_floor,
            ),
        };
        Self {
            view_proj: camera.view_proj.to_cols_array_2d(),
            camera_pos: camera.position.extend(1.0).to_array(),
            // w = "sun present". Hardcoding 1.0 here left the deferred shader evaluating the sun
            // branch plus a full cascade lookup in a scene with no sun.
            sun_direction: sun
                .direction
                .extend(if sun.present { 1.0 } else { 0.0 })
                .to_array(),
            sun_color: sun.color,
            lights: *lights,
            light_view_proj: shadows.cascade_view_projs.map(|m| m.to_cols_array_2d()),
            cascade_splits: shadows.cascade_splits,
            // w = tan(sun angular radius): the soft-shadow size `sun_shadow_visibility` reads; 0 = a
            // sun with no size, filtered 3×3. The slot was unused padding.
            camera_forward: camera
                .forward
                .extend(sun.angular_radius.max(0.0).tan())
                .to_array(),
            cascade_params: [
                camera.near,
                1.0 / shadows.resolution.max(1) as f32,
                *elapsed_time,
                0.0,
            ],
            num_lights: *num_lights,
            // Derived here rather than plumbed: the grid is the one `ClusterGrid::default()` both
            // sides use, and the depth mapping comes from the camera's own near/far, which this
            // block already carries. Nothing upstream has to know clustering exists.
            cluster_dims: {
                let g = crate::clustered::ClusterGrid::default();
                [g.x, g.y, g.z, 0]
            },
            cluster_depth: {
                let g = crate::clustered::ClusterGrid::default();
                let [scale, bias] = crate::clustered::depth_params(g, camera.near, camera.far);
                // z = contact-shadow length (metres, 0 = off): a free slot, read by the deferred
                // lighting pass's `contact_shadow`.
                [scale, bias, sun.contact_shadow_length.max(0.0), 0.0]
            },
            fog,
            fog_shape,
            shadow_bias: [shadows.bias_scale[0], shadows.bias_scale[1], 0.0, 0.0],
            sky_zenith: environment.sky.map_or([0.0, 0.0, 0.0, -1.0], |s| {
                [s.zenith[0], s.zenith[1], s.zenith[2], s.intensity.max(0.0)]
            }),
            // An atmosphere says so in the horizon's red, which no colour holds: `−1 − haze`
            // (`scene_environment` takes the three colours as they are, and reads it there).
            sky_horizon: environment.sky.map_or([0.0; 4], |s| {
                if s.haze >= 0.0 {
                    // (its clouds in the green and blue, which an atmosphere has no use for)
                    let [packed, drift] = s.clouds.map_or([0.0; 2], |c| c.uniform(*elapsed_time));
                    [-1.0 - s.haze, packed, drift, flash[0]]
                } else {
                    [s.horizon[0], s.horizon[1], s.horizon[2], 0.0]
                }
            }),
            sky_ground: environment.sky.map_or([0.0; 4], |s| {
                [s.ground[0], s.ground[1], s.ground[2], flash[1]]
            }),
            wetness: {
                // (The rain rings a sea or a lake whether or not it has wetted the ground.)
                let ripples = environment.rainfall.map_or(0.0, |r| r.ripples);
                environment
                    .wetness
                    .map_or([0.0, 0.0, 0.0, ripples.max(0.0)], |w| w.uniform(ripples))
            },
            rain_view_proj: environment
                .rain_map
                .map_or(Mat4::IDENTITY, |(m, _)| m)
                .to_cols_array_2d(),
            rain_params: environment
                .rain_map
                .map_or([0.0; 4], |(_, res)| crate::rain_map::RainMap::params(res)),
            wind: environment.wind.map_or([0.0; 4], |w| {
                let [x, z, gusts] = w.uniform();
                [x, z, gusts, environment.since_last_frame.max(0.0)]
            }),
            cloud_moved: [0.0; 4],
            cloud_state: [0.0; 4],
            night: environment.sky.map_or([0.0; 4], |s| s.night()),
            cascade_drawn: shadows.cascade_drawn,
            // Read by nothing today — the post composite owns exposure and `deferred_lighting.wgsl`
            // says as much next to the field it no longer reads. Fed from the camera in both paths
            // regardless, so a shader that starts reading it does not find two different answers.
            exposure: camera.exposure,
            wireframe_color: environment.wireframe_color.map_or(0, |[r, g, b]| {
                let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
                byte(r) | (byte(g) << 8) | (byte(b) << 16) | (255 << 24)
            }),
            _pre_align_pad: 0,
            clear_color: environment.clear_color.unwrap_or(DEFAULT_BACKGROUND),
            environment_blend_t: environment.blend_t,
            environment_preset: environment.preset,
            unbaked_lights: (*unbaked_lights).min(*num_lights),
            environment_preset_2: environment.preset_2,
            shading_mode: environment.shading_mode,
            inv_view_proj: camera.view_proj.inverse().to_cols_array_2d(),
            local_shadow_layers: {
                let mut raw = [crate::gpu_types::LocalShadowLayerRaw::zeroed();
                    crate::local_shadows::MAX_LOCAL_SHADOW_LAYERS];
                for (slot, layer) in raw.iter_mut().zip(shadows.local.layers()) {
                    *slot = layer.into();
                }
                raw
            },
            light_shadows: {
                let mut rows = [[0u32; 4]; MAX_LIGHTS / 4];
                for (row, entries) in rows
                    .iter_mut()
                    .zip(shadows.local.entries().as_chunks::<4>().0)
                {
                    *row = *entries;
                }
                rows
            },
        }
    }
}

/// The fog a camera inside a fluid volume sees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UnderwaterFog {
    /// Linear rgb.
    pub color: [f32; 3],
    /// How quickly the underwater fog closes in with distance.
    pub density: f32,
}

impl Default for PostProcessUniforms {
    /// The renderer's own neutral look — the values its initial buffer has always carried. A caller
    /// that wants a different look overrides the knobs it cares about and inherits the rest, so a
    /// knob added later reaches every site without an edit.
    fn default() -> Self {
        Self {
            bloom_intensity: crate::post_process::DEFAULT_BLOOM_INTENSITY,
            // Below 1.0 on purpose: catches highlights, not just clipped pixels.
            bloom_threshold: 0.85,
            // Raised above 1.0 because ACES tone mapping otherwise reads flat.
            exposure: 1.15,
            // Off by default — the ghosting it adds is unpleasant in a fast-moving scene.
            chromatic_aberration: 0.0,
            vignette_intensity: 0.25,
            // Low: the grain hash is static, so a strong grain reads as a fixed pattern.
            film_grain_intensity: 0.012,
            dof_focus_dist: 15.0,
            dof_focus_range: 25.0,
            // Zero blur: thin lines (editor gizmos, debug draws) wash out before geometry does.
            dof_blur_size: 0.0,
            cam_near: 0.1,
            cam_far: 2000.0,
            underwater: 0.0,
            fog_r: 0.0,
            fog_g: 0.0,
            fog_b: 0.0,
            fog_density: 0.0,
            // ACES, which is what the shader hard-coded and what every existing scene was
            // authored against. Changing this default would restyle every game built on the
            // engine, silently.
            tonemap_curve: crate::gpu_types::TonemapCurve::Aces.as_f32(),
            tonemap_white_point: 4.0,
            deband_dither: 0.0,
            bloom_softness: 0.3,
            // Off: a still frame is the picture every scene was authored against.
            motion_blur: 0.0,
            motion_blur_max: 0.05,
            dof_lens: 0.0,
            dof_max_depth: 0.0,
            reproject: gizmo_math::Mat4::IDENTITY.to_cols_array_2d(),
            bloom_energy_conserving: 0.0,
            color_lut: [0.0; 3],
            // A round bokeh: what depth of field always drew.
            dof_shape: [0.0; 4],
            inv_view_proj: gizmo_math::Mat4::IDENTITY.to_cols_array_2d(),
            // No fog of war.
            fog_of_war: [[0.0; 4]; 4],
            // No fog in the display encoding.
            display_fog: [0.0; 4],
            display_fog_shape: [0.0; 4],
            display_fog_camera: [0.0; 4],
        }
    }
}

impl PostProcessUniforms {
    /// Take the depth-linearisation pair from the active camera.
    ///
    /// DoF converts the depth buffer back to view distance with these; a site that hardcodes
    /// `0.1`/`2000.0` while its camera says otherwise focuses at the wrong distance — subtly for a
    /// near far plane, wildly for a far one. Five of the six call sites did.
    ///
    /// Exposure is deliberately *not* taken here even though [`CameraFrame`] carries it: the editor
    /// and the demos drive exposure from their own UI state, and making that an explicit assignment
    /// at those sites is the point. The engine sets it from the same camera, one line away.
    #[must_use]
    pub fn with_camera(mut self, camera: &CameraFrame) -> Self {
        self.cam_near = camera.near;
        self.cam_far = camera.far;
        self
    }

    /// The fog of war the renderer was sent (`crate::fog_of_war`), seen through `view_proj` — the matrix the
    /// frame's depth buffer was drawn with; `None` = none.
    #[must_use]
    pub fn with_fog_of_war(
        mut self,
        fog: Option<&crate::fog_of_war::FogOfWarState>,
        view_proj: gizmo_math::Mat4,
    ) -> Self {
        self.inv_view_proj = view_proj.inverse().to_cols_array_2d();
        self.fog_of_war = fog.map_or([[0.0; 4]; 4], |f| f.uniforms);
        self
    }

    /// The fog the composite mixes after its tone mapping, from each pixel's depth, seen from `camera`: `fog` when
    /// it is in the display encoding ([`Fog::in_display_space`]), none otherwise — a fog in the scene's light is the
    /// draws'. Its depth is read through [`with_fog_of_war`](Self::with_fog_of_war)'s matrix.
    #[must_use]
    pub fn with_display_fog(mut self, fog: Option<Fog>, camera: Vec3) -> Self {
        match fog.filter(|f| f.display) {
            Some(f) => {
                (self.display_fog, self.display_fog_shape) = frame_fog(0, 0, 0.0, Some(f));
                self.display_fog_camera = camera.extend(1.0).to_array();
            }
            None => {
                self.display_fog = [0.0; 4];
                self.display_fog_shape = [0.0; 4];
                self.display_fog_camera = [0.0; 4];
            }
        }
        self
    }

    /// Apply the fog of the fluid volume the camera sits in; `None` = the camera is in air.
    #[must_use]
    pub fn with_underwater(mut self, fog: Option<UnderwaterFog>) -> Self {
        match fog {
            Some(f) => {
                self.underwater = 1.0;
                self.fog_r = f.color[0];
                self.fog_g = f.color[1];
                self.fog_b = f.color[2];
                self.fog_density = f.density;
            }
            None => {
                self.underwater = 0.0;
                self.fog_r = 0.0;
                self.fog_g = 0.0;
                self.fog_b = 0.0;
                self.fog_density = 0.0;
            }
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With no fog set by hand a frame stands in its preset's, blended as the sky is, and `height_fog`
    /// is left with arithmetic.
    #[test]
    fn the_fog_is_settled_before_the_shader_sees_it() {
        let sunset = ([0.85, 0.38, 0.15, 0.025], [0.08, -5.0, 0.0, 1.0]);
        assert_eq!(frame_fog(0, 3, 0.0, None), sunset);
        assert_eq!(
            frame_fog(0, 3, 0.0005, None),
            sunset,
            "below the blend's threshold"
        );
        assert_eq!(
            frame_fog(9, 0, 0.0, None).0[3],
            0.015,
            "anything else is daylight"
        );

        let (fog, shape) = frame_fog(0, 1, 0.5, None);
        for (got, want) in fog.iter().zip([0.525, 0.3, 0.2, 0.0165]) {
            assert!((got - want).abs() < 1e-6, "halfway to studio: {fog:?}");
        }
        assert!(
            (shape[0] - 0.06).abs() < 1e-6,
            "halfway to studio: {shape:?}"
        );

        let set = Fog::new([0.1, 0.2, 0.3], 0.5).with_height(0.25, 2.0);
        assert_eq!(
            frame_fog(0, 1, 0.5, Some(set)),
            ([0.1, 0.2, 0.3, 0.5], [0.25, 2.0, 0.0, 1.0]),
            "a hand-set one wins"
        );
        assert_eq!(frame_fog(0, 1, 0.5, Some(set.squared())).1[2], 1.0);
        assert_eq!(
            frame_fog(0, 1, 0.5, Some(Fog::linear([0.0; 3], 4.0, 9.0))).0[3],
            9.0,
            "the ramp's end"
        );
        assert_eq!(
            frame_fog(0, 1, 0.5, Some(Fog::linear([0.0; 3], 4.0, 9.0))).1[2..],
            [2.0, 4.0]
        );

        let src = include_str!("shaders/fog.wgsl");
        let body = &src[src.find("fn height_fog").unwrap()..];
        // The closing brace at the start of a line, whichever line ending the checkout has: Windows' is `\r\n`.
        let body = &body[..body.find("\n}").unwrap()];
        assert!(
            !body.contains("if ("),
            "a phone pays for a branch here whether or not it is taken"
        );
    }

    fn a_camera() -> CameraFrame {
        CameraFrame {
            view_proj: Mat4::perspective_rh(1.0, 1.6, 0.25, 900.0)
                * Mat4::look_at_rh(Vec3::new(3.0, 4.0, 5.0), Vec3::ZERO, Vec3::Y),
            position: Vec3::new(3.0, 4.0, 5.0),
            forward: Vec3::new(0.0, 0.0, -1.0),
            near: 0.25,
            far: 900.0,
            exposure: 1.4,
        }
    }

    /// The four `cascade_params` slots are a packing decision, and every one of them was wrong
    /// somewhere: `.x` was a literal 0.1 in the engine path, `.z` was a literal 0.0 in both (frozen
    /// water), `.w` was 0.0 in studio. Pin what each slot means — `.w` carried the one point light
    /// with a shadow until 2026-11-11, and is unused since every light's shadow has a slot of its own.
    #[test]
    fn cascade_params_slots_carry_what_common_wgsl_says_they_do() {
        let frame = SceneFrame {
            camera: a_camera(),
            elapsed_time: 12.5,
            ..Default::default()
        };
        let u = SceneUniforms::new(&frame);
        assert_eq!(
            u.cascade_params[0], 0.25,
            "x = the camera's z-near, not a literal 0.1"
        );
        assert_eq!(
            u.cascade_params[1],
            1.0 / SHADOW_MAP_RES as f32,
            "y = PCF texel size"
        );
        assert_eq!(
            u.cascade_params[2], 12.5,
            "z = elapsed time; 0.0 here freezes the water"
        );
        assert_eq!(u.cascade_params[3], 0.0, "w = unused");
    }

    /// `sun_direction.w` is a flag, not a component. A scene with no sun that ships `w = 1.0` pays
    /// for the sun branch and a cascade lookup against placeholder matrices.
    #[test]
    fn a_scene_without_a_sun_says_so_in_the_w_component() {
        let dark = SceneUniforms::new(&SceneFrame::default());
        assert_eq!(dark.sun_direction[3], 0.0);

        let lit = SceneUniforms::new(&SceneFrame {
            sun: SunFrame {
                direction: Vec3::new(0.0, -1.0, 0.0),
                color: [1.0; 4],
                present: true,
                angular_radius: 0.0,
                contact_shadow_length: 0.0,
            },
            ..Default::default()
        });
        assert_eq!(lit.sun_direction[3], 1.0);
    }

    /// The inverse is computed here so the volumetric and particle passes can stop inverting a 4×4
    /// per fragment. It must be the inverse of the matrix actually written — the jittered one.
    #[test]
    fn inv_view_proj_inverts_the_matrix_that_was_written() {
        let u = SceneUniforms::new(&SceneFrame {
            camera: a_camera(),
            ..Default::default()
        });
        let vp = Mat4::from_cols_array_2d(&u.view_proj);
        let inv = Mat4::from_cols_array_2d(&u.inv_view_proj);
        let round_trip = vp * inv;
        for (i, col) in Mat4::IDENTITY.to_cols_array().iter().enumerate() {
            assert!(
                (round_trip.to_cols_array()[i] - col).abs() < 1e-3,
                "view_proj * inv_view_proj is not the identity: {round_trip:?}"
            );
        }
    }

    /// Clouds reach the shaders as one number — the cover in its fraction, the heading they drift on
    /// in its whole part — and how far they have drifted; in the horizon's green and blue, which an
    /// atmosphere leaves free, and nowhere for a clear sky or a hand-set one.
    #[test]
    fn clouds_ride_the_atmosphere_s_free_slots() {
        let clouds = Clouds::new(0.4).drifting(std::f32::consts::FRAC_PI_2, 10.0);
        let [packed, drift] = clouds.uniform(250.0);
        assert!((packed.fract() - 0.4).abs() < 1e-4, "the cover: {packed}");
        // A quarter turn is 64 of 256 steps (`common.wgsl` turns a step back into 2π/256 radians).
        assert_eq!(packed.floor(), 64.0);
        assert!(
            (drift - 1.0).abs() < 1e-5,
            "2 500 m at the layer's height is one: {drift}"
        );
        assert_eq!(Clouds::new(7.0).cover, 1.0);
        assert!(
            Clouds::new(1.0).uniform(0.0)[0].fract() > 0.99,
            "overcast is not no cloud"
        );
        assert_eq!(
            Clouds::new(0.5).drifting(-0.1, 1.0).uniform(0.0)[0].floor(),
            252.0
        );
        let horizon = |sky: Sky| {
            SceneUniforms::new(&SceneFrame {
                environment: EnvironmentFrame {
                    sky: Some(sky),
                    ..Default::default()
                },
                elapsed_time: 250.0,
                ..Default::default()
            })
            .sky_horizon
        };
        let air = Sky::atmosphere(3.0, [0.0; 3]);
        assert_eq!(horizon(air), [-4.0, 0.0, 0.0, 0.0], "a clear sky");
        assert_eq!(horizon(air.with_clouds(clouds)), [-4.0, packed, drift, 0.0]);
        let hand_set = Sky::uniform([0.2; 3]).with_clouds(clouds);
        assert_eq!(
            horizon(hand_set),
            [0.2, 0.2, 0.2, 0.0],
            "a gradient keeps none"
        );
    }

    /// The wind reaches the shaders as its velocity along X and Z and its gusts; still air is zeros.
    #[test]
    fn the_wind_is_uploaded_as_its_velocity_and_gusts() {
        let east = Wind::new(0.0, 8.0).with_gusts(0.2).uniform();
        assert!((east[0] - 8.0).abs() < 1e-5 && east[1].abs() < 1e-5 && east[2] == 0.2);
        // A quarter turn about +Y from +X is toward +Z, as a `Wave`'s heading is.
        let south = Wind::new(std::f32::consts::FRAC_PI_2, 5.0).uniform();
        assert!(south[0].abs() < 1e-5 && (south[1] - 5.0).abs() < 1e-5);
        assert_eq!(Wind::new(1.0, -3.0).speed, 0.0, "no wind blows backwards");
        assert_eq!(Wind::new(0.0, 1.0).with_gusts(7.0).gusts, 1.0);
        assert_eq!(Wind::reach(0.25), 0.5);
    }

    /// Padding is part of the layout, not slack: every shader's partial copy of the block indexes
    /// the fields after it by absolute offset.
    #[test]
    fn the_padding_is_zeroed_and_the_block_is_the_size_the_shaders_expect() {
        let u = SceneUniforms::new(&SceneFrame {
            camera: a_camera(),
            ..Default::default()
        });
        assert_eq!(u._pre_align_pad, 0);
        assert_eq!(
            u.wireframe_color, 0,
            "no wireframe colour asked for: alpha 0, the lit colour"
        );
        assert_eq!(
            u.clear_color, DEFAULT_BACKGROUND,
            "no background asked for is the one default"
        );
        // Written against MAX_LIGHTS rather than as literals: the light array is the block's only
        // variable-length part, so `FIXED + MAX_LIGHTS * 64` still fails on any *other* field
        // moving — which is what this guards — without needing a hand-recomputed number every time
        // the light ceiling changes. (It was `1168` / `1104`, correct only at MAX_LIGHTS = 10.)
        const LIGHT_BYTES: usize = std::mem::size_of::<LightData>(); // 4 × vec4 = 64
        assert_eq!(LIGHT_BYTES, 64);
        // And 4 bytes a light of `light_shadows`.
        assert_eq!(
            std::mem::size_of::<SceneUniforms>(),
            3440 + MAX_LIGHTS * (LIGHT_BYTES + 4)
        );
        assert_eq!(
            std::mem::offset_of!(SceneUniforms, inv_view_proj),
            464 + MAX_LIGHTS * LIGHT_BYTES
        );
        assert_eq!(
            std::mem::size_of_val(&u.lights) / std::mem::size_of::<LightData>(),
            MAX_LIGHTS
        );
    }

    /// The scene block must fit a uniform binding, and nothing checked that it did.
    ///
    /// `maxUniformBufferBindingSize` is **64 KiB** everywhere WebGPU runs — that is the
    /// guaranteed floor, and the number `MAX_LIGHTS` has always been argued against. The argument
    /// lived in prose: docs/ENGINE.md works out `(65536 − 3440) / 68 = 913` lights as the hard
    /// ceiling. Nothing computed it, so raising `MAX_LIGHTS` past it would have compiled, passed
    /// every test, and then failed at **run time** on the first machine that enforces the floor —
    /// as a bind-group validation error, which is the least informative place to learn about an
    /// arithmetic mistake made in a header file.
    ///
    /// The same prose was also stale in one place and current in another: the fixed part is 560
    /// bytes (it grew from 528 when `cluster_dims` and `cluster_depth` were appended), and the
    /// document quoted both figures in adjacent paragraphs. A number worth arguing from is a
    /// number worth computing.
    #[test]
    fn the_scene_block_fits_the_uniform_binding_floor_every_webgpu_target_guarantees() {
        /// `maxUniformBufferBindingSize`, the WebGPU-guaranteed minimum.
        const UNIFORM_FLOOR: usize = 65_536;
        // A light's `LightData` and its four bytes of `light_shadows`.
        let per_light = std::mem::size_of::<LightData>() + 4;
        let block = std::mem::size_of::<SceneUniforms>();
        assert!(
            block <= UNIFORM_FLOOR,
            "the scene uniform block is {block} B, past the {UNIFORM_FLOOR} B floor every WebGPU \
             target guarantees — MAX_LIGHTS is {MAX_LIGHTS} and the ceiling is {} for this \
             layout. Past a few hundred lights the answer is a storage buffer, not a bigger \
             uniform.",
            (UNIFORM_FLOOR - (block - MAX_LIGHTS * per_light)) / per_light
        );

        // …and the ceiling the documentation argues from is the one this layout actually has.
        let fixed = block - MAX_LIGHTS * per_light;
        assert_eq!(
            fixed, 3440,
            "the block's fixed part (3360 before the stars and the moon, 2026-12-28; 3328 before the clouds' cubes, 2026-12-25; 3312 before the wind, 2026-12-24; 3328 with the display fog, 2026-11-28 to 2026-11-30, 560 before the fog override, 592 before the shadow bias, 608 \
             before the sky, 656 before the local shadow layers, 3216 before the wetness, 3232 before \
             the rain map)"
        );
        assert_eq!(
            (UNIFORM_FLOOR - fixed) / per_light,
            913,
            "the light ceiling docs/ENGINE.md quotes"
        );
    }

    /// The block carries the frame's local shadows as planned: each light's entry in its slot, each
    /// layer's matrix and depth range — and nothing for a frame that planned none.
    #[test]
    fn the_block_carries_the_local_shadows_as_planned() {
        use crate::local_shadows::{LocalShadowCaster, LocalShadows, LOCAL_SHADOW_CUBE};
        let off = SceneUniforms::new(&SceneFrame::default());
        assert!(
            off.light_shadows.iter().flatten().all(|&e| e == 0),
            "no plan, no light casts"
        );

        let local = LocalShadows::plan([
            (
                5,
                LocalShadowCaster::Spot {
                    position: Vec3::Y,
                    direction: Vec3::NEG_Y,
                    outer_angle: 0.5,
                    radius: 9.0,
                },
            ),
            (
                2,
                LocalShadowCaster::Omni {
                    position: Vec3::X,
                    radius: 7.0,
                },
            ),
        ]);
        let on = SceneUniforms::new(&SceneFrame {
            shadows: ShadowFrame {
                local,
                ..Default::default()
            },
            ..Default::default()
        });
        assert_eq!(
            on.light_shadows[1][1], 1,
            "slot 5 is row 1, column 1: the spot's layer 0"
        );
        assert_eq!(
            on.light_shadows[0][2],
            2 | LOCAL_SHADOW_CUBE,
            "slot 2: the cube from layer 1"
        );
        assert_eq!(
            on.local_shadow_layers[0].view_proj,
            local.layers()[0].view_proj.to_cols_array_2d()
        );
        assert_eq!(
            on.local_shadow_layers[6].params[1], 7.0,
            "the cube's last face reaches as far as its light"
        );
        assert_eq!(
            on.local_shadow_layers[7],
            crate::gpu_types::LocalShadowLayerRaw::zeroed(),
            "past the plan, nothing"
        );
    }

    /// The bug this constructor exists for, as an assertion: the post block's depth pair must be
    /// the camera's, because DoF's circle of confusion is computed from it.
    #[test]
    fn post_process_takes_its_depth_range_from_the_camera() {
        let p = PostProcessUniforms::default().with_camera(&a_camera());
        assert_eq!((p.cam_near, p.cam_far), (0.25, 900.0));
        assert_eq!(
            p.exposure,
            PostProcessUniforms::default().exposure,
            "with_camera must not touch exposure — the editor and the demos own that knob"
        );
    }

    #[test]
    fn underwater_fog_is_all_or_nothing() {
        let dry = PostProcessUniforms::default()
            .with_underwater(Some(UnderwaterFog {
                color: [0.1, 0.3, 0.4],
                density: 0.05,
            }))
            .with_underwater(None);
        assert_eq!(
            (dry.underwater, dry.fog_r, dry.fog_density),
            (0.0, 0.0, 0.0)
        );

        let wet = PostProcessUniforms::default().with_underwater(Some(UnderwaterFog {
            color: [0.1, 0.3, 0.4],
            density: 0.05,
        }));
        assert_eq!(wet.underwater, 1.0);
        assert_eq!([wet.fog_r, wet.fog_g, wet.fog_b], [0.1, 0.3, 0.4]);
        assert_eq!(wet.fog_density, 0.05);
    }

    /// The ratchet.
    ///
    /// Six exhaustive literals is how the two blocks drifted, and adding a seventh is a five-line
    /// copy-paste that no compiler objects to. This walks the workspace's Rust sources and fails on
    /// any hand-filled literal of either block outside this module.
    ///
    /// It **scans** rather than checking a list of known files on purpose: the shader mirror tests
    /// in `gpu_types.rs` are the right idea with the wrong subject list — each names its files by
    /// hand, so a new shader is invisible to the test that exists to police it. A partial literal
    /// (`..Default::default()`) is fine and is the intended escape hatch; what is not fine is a site
    /// that enumerates every field, because that is the one that silently goes stale.
    #[test]
    fn no_hand_filled_uniform_literals_outside_the_constructor() {
        let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .expect("crates/gizmo-renderer sits two levels below the workspace root")
            .to_path_buf();
        if !workspace.join("crates/gizmo-studio").is_dir() {
            // Packaged crate rather than a workspace checkout — the other call sites are not here.
            return;
        }

        let mut sources = Vec::new();
        collect_rs_files(&workspace.join("crates"), &mut sources);
        collect_rs_files(&workspace.join("demo"), &mut sources);
        assert!(
            sources.len() > 100,
            "source walk found only {} files",
            sources.len()
        );

        let this_file = std::path::Path::new(file!()).file_name().unwrap();
        let mut offenders = Vec::new();
        for path in sources {
            if path.file_name() == Some(this_file) {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let lines: Vec<&str> = text.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") || line.contains("struct ") {
                    continue;
                }
                for block in ["SceneUniforms {", "PostProcessUniforms {"] {
                    let Some(at) = line.find(block) else {
                        continue;
                    };
                    // `-> SceneUniforms {` opens a function's body, not a literal, and so does
                    // `-> crate::renderer::PostProcessUniforms {`: an arrow anywhere before it.
                    if line[..at].contains("->") {
                        continue;
                    }
                    // Partial literals are the sanctioned form: `..Default::default()` fills
                    // whatever this site does not name, including fields added tomorrow.
                    // On one line, `Uniforms { a, ..base }`, the same thing.
                    let rest = &line[at..];
                    let one_line = rest.contains(", ..") || rest.contains("{ ..");
                    // Over several lines, a `..` one brace deep: the literal's own fields. Its end
                    // is found by counting braces, not at the first line that starts with `}` —
                    // a field set by `if … {` over lines puts a `} else {` in the middle of it.
                    let mut partial = one_line;
                    let mut depth = 0i32;
                    for (k, l) in lines[i..].iter().enumerate() {
                        if k > 0 && depth == 1 && l.trim_start().starts_with("..") {
                            partial = true;
                            break;
                        }
                        let counted = if k == 0 { rest } else { l };
                        depth += counted.matches('{').count() as i32;
                        depth -= counted.matches('}').count() as i32;
                        if depth <= 0 {
                            break;
                        }
                    }
                    if !partial {
                        offenders.push(format!(
                            "{}:{} — exhaustive `{block}` literal",
                            path.strip_prefix(&workspace).unwrap_or(&path).display(),
                            i + 1
                        ));
                    }
                }
            }
        }

        assert!(
            offenders.is_empty(),
            "hand-filled uniform literals found — build them with `SceneUniforms::new(&SceneFrame \
             {{ .. }})` or `PostProcessUniforms::default()` so a field added later reaches every \
             call site:\n  {}",
            offenders.join("\n  ")
        );
    }

    fn collect_rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n == "target") {
                    continue;
                }
                collect_rs_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// **A level mirror's picture stands in the air over the mirror, not under it.** The shader's
    /// integral with what `above_floor` hands it is the fog summed step by step along the part of the
    /// ray above the floor, for a camera's image under it at any depth.
    #[test]
    fn a_mirror_s_picture_has_no_fog_under_the_mirror() {
        let settings = frame_fog(0, 0, 0.0, Some(Fog::new([0.5; 3], 0.002)));
        assert_eq!(above_floor(settings, 7.0, None), settings);
        assert_eq!(above_floor(settings, 7.0, Some(2.0)), settings);
        for (depth, far, high) in [
            (3.0f32, 200.0f32, 20.0f32),
            (60.0, 900.0, 80.0),
            (400.0, 900.0, 5.0),
        ] {
            let floor = 2.0;
            let eye = floor - depth;
            let (fog, shape) = above_floor(settings, eye, Some(floor));
            let (rise, length) = (depth + high, (far * far + (depth + high).powi(2)).sqrt());
            let rate = shape[0] * rise / length;
            let shaders =
                fog[3] * (-shape[0] * (eye - shape[1])).exp() * (shape[3] - (-rate * length).exp())
                    / rate;
            let steps = 20_000;
            let summed: f32 = (0..steps)
                .map(|i| eye + rise * (i as f32 + 0.5) / steps as f32)
                .filter(|y| *y > floor)
                .map(|y| fog[3] * (-shape[0] * (y - shape[1])).exp() * length / steps as f32)
                .sum();
            assert!(
                (shaders / summed - 1.0).abs() < 0.01,
                "{depth} m under: the shader's {shaders}, the air's {summed}"
            );
        }
        let (fog, shape) = above_floor(settings, -5000.0, Some(0.0));
        assert_eq!((fog[3], shape[0]), (0.0, 0.0));
    }

    /// Lightning is the clouds' alone: a sky without them has none to light.
    #[test]
    fn only_clouds_flash() {
        let told = |sky: Sky| {
            let mut frame = SceneFrame::default();
            frame.environment.sky = Some(sky);
            let u = SceneUniforms::new(&frame);
            [u.sky_horizon[3], u.sky_ground[3]]
        };
        let air = Sky::atmosphere(3.0, [0.02; 3]);
        let lit = Clouds::new(0.8).flashing(1.5, 0.7);
        assert_eq!(told(air.with_clouds(lit)), [1.5, 0.7]);
        assert_eq!(told(air.with_clouds(Clouds::new(0.8))), [0.0; 2]);
        assert_eq!(told(air), [0.0; 2]);
        assert_eq!(told(Sky::uniform([0.1; 3]).with_clouds(lit)), [0.0; 2]);
    }
}
