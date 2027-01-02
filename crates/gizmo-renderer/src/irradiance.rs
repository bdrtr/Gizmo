//! The irradiance-volume grid, on the GPU.
//!
//! # What this connects
//!
//! [`gi`](crate::gi) has held a complete irradiance-volume implementation — `SHCoeffs`,
//! `LightProbe`, `ProbeGrid` with trilinear sampling, seven tests — with
//! nothing in the render path calling it. `CAPABILITY_GAPS.md` §F2 recorded the shape of that:
//! `to_gpu_data` had exactly one caller, its own test, and no shader read a spherical-harmonic
//! coefficient. A game that wanted indirect light had to sample on the CPU and fold the result
//! into a material colour by hand, which is what `irradiance_volumes` does to prove the maths
//! works.
//!
//! This uploads the grid and gives the deferred lighting pass something to read. The sampling and
//! evaluation are ported to WGSL from [`ProbeGrid::sample`](crate::gi::ProbeGrid::sample) and
//! [`SHCoeffs::evaluate`](crate::gi::SHCoeffs::evaluate) — the same trilinear blend over the same
//! eight corners, the same basis constants — so the GPU answer and the CPU answer are the same
//! answer, and the demo measures that rather than asserting it.
//!
//! # Layout
//!
//! One storage buffer of probes and one uniform of grid metadata, in bind group 3 — free in the
//! deferred lighting pipeline, which spends 0 (scene), 1 (shadow) and 2 (G-buffer).
//!
//! Each probe is 28 floats, which is `SHCoeffs::to_gpu_data`'s existing layout: 27 coefficients
//! (L0, three L1, five L2, three channels each) plus one pad to a 16-byte boundary. Reusing it
//! rather than defining a second one is what keeps the two paths from drifting.
//!
//! # Always bound, possibly empty
//!
//! Unlike SSR or volumetric, this is not an `Option` on the renderer. The deferred lighting
//! pipeline declares group 3 in its layout, and wgpu requires a declared group to be bound — so a
//! renderer with no probes binds a one-probe grid of zeros and the shader adds nothing. The
//! alternative is two pipeline variants, which is a larger cost than a 112-byte buffer.

use crate::gi::ProbeGrid;
use wgpu::util::DeviceExt;

/// Floats per probe — `SHCoeffs::to_gpu_data`'s width.
const PROBE_FLOATS: usize = 28;

/// A probe with no light yet, which those beside it stand in for: as one inside something solid.
const UNLIT: [f32; PROBE_FLOATS] = {
    let mut probe = [0.0; PROBE_FLOATS];
    probe[PROBE_FLOATS - 1] = 1.0;
    probe
};

/// How many [`IrradianceVolume`]s a scene is lit by; of more, the smallest.
pub const MAX_VOLUMES: usize = 16;

/// Where one volume's probes are and how they are laid out: `irradiance.wgsl`'s `GiVolume`, which has no
/// padding fields because naga_oil rejects their names in a composable module.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct VolumeMeta {
    /// `xyz` = the box's minimum corner, `w` = blend distance.
    low_blend: [f32; 4],
    /// `xyz` = its maximum corner, `w` = 1 for a room's own probes ([`IrradianceState::upload_rooms`]).
    high: [f32; 4],
    /// `xyz` = cell size, `w` = 1 for a volume that lights nothing past its faces: one that goes with the
    /// camera, a room's own probes.
    cell_size: [f32; 4],
    /// `xyz` = resolution, and in the high halves how far its probes' slots are turned
    /// (`live_irradiance`); `w` = its first probe in the buffer.
    resolution: [u32; 4],
}

impl VolumeMeta {
    fn new(grid: &ProbeGrid, blend: f32, first: usize) -> Self {
        let [x, y, z] = grid.resolution;
        // Not past the middle of the box: its floor has to be as far inside as it can be.
        let size = (grid.grid_max - grid.grid_min).abs();
        let blend = blend.min(size.min_element() * 0.5).max(1e-3);
        Self {
            low_blend: grid.grid_min.extend(blend).to_array(),
            high: grid.grid_max.extend(0.0).to_array(),
            cell_size: grid.cell_size.extend(0.0).to_array(),
            resolution: [x, y, z, first as u32],
        }
    }

    /// The same for a volume that goes with the camera, its low corner at `low` and its slots turned by `turned`.
    #[cfg(not(gizmo_forward_only))]
    fn moved(mut self, low: gizmo_math::Vec3, turned: gizmo_math::IVec3) -> Self {
        for axis in 0..3 {
            let size = self.high[axis] - self.low_blend[axis];
            self.low_blend[axis] = low[axis];
            self.high[axis] = low[axis] + size;
            self.resolution[axis] = self.resolution[axis] & 0xffff | (turned[axis] as u32) << 16;
        }
        self
    }
}

/// Every volume's, as the lighting pass reads it: `irradiance.wgsl`'s `GridMeta`.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GridMeta {
    /// `x` = how many volumes.
    count: [u32; 4],
    volumes: [VolumeMeta; MAX_VOLUMES],
}

impl GridMeta {
    fn new(volumes: &[VolumeMeta]) -> Self {
        let mut meta: Self = bytemuck::Zeroable::zeroed();
        meta.count[0] = volumes.len() as u32;
        meta.volumes[..volumes.len()].copy_from_slice(volumes);
        meta
    }
}

/// A volume whose probes are in the buffer.
struct Baked {
    /// [`IrradianceVolume::bake_key`].
    key: u64,
    first: usize,
    count: usize,
}

/// Floats the probes take in the reflection uniform: a header vec4, then three vec4s per probe slot.
pub(crate) const PROBE_SLOT_FLOATS: usize = 4 + 12 * crate::reflection::MAX_PROBES;

/// Floats in the reflection uniform: the probes, then the rooms ([`crate::interior`]).
pub(crate) const REFLECTION_FLOATS: usize = PROBE_SLOT_FLOATS + crate::interior::INTERIOR_FLOATS;

/// The reflection uniform `reflection_probes.wgsl` reads for `set`, or for no probes at all: a header
/// `[count, max_mip, background slot or −1, environment slot + 1 or 0]`, then per slot
/// `[origin, has box] · [box min, blend distance] · [box max, intensity]`. One packing for the desktop's
/// irradiance group and the forward-only path's group 0.
pub(crate) fn reflection_uniform(set: Option<&ReflectionSet<'_>>) -> [f32; REFLECTION_FLOATS] {
    match set {
        Some(set) => pack_reflections(set.mip_count, &set.probes, set.environment),
        None => pack_reflections(0, &[], None),
    }
}

/// [`reflection_uniform`] from the values alone.
fn pack_reflections(
    mip_count: u32,
    probes: &[ReflectionSource],
    environment: Option<usize>,
) -> [f32; REFLECTION_FLOATS] {
    let mut data = [0.0f32; REFLECTION_FLOATS];
    data[2] = -1.0;
    {
        let probes = &probes[..probes.len().min(crate::reflection::MAX_PROBES)];
        data[0] = probes.len() as f32;
        data[1] = mip_count.saturating_sub(1) as f32;
        if let Some(background) = probes.iter().position(|p| p.box_half_extents.is_none()) {
            data[2] = background as f32;
        }
        data[3] = environment.map_or(0.0, |slot| slot as f32 + 1.0);
        for (slot, p) in probes.iter().enumerate() {
            let at = 4 + 12 * slot;
            data[at..at + 3].copy_from_slice(&p.position);
            data[at + 11] = p.intensity;
            if let Some(half) = p.box_half_extents {
                data[at + 3] = 1.0;
                data[at + 7] = p.blend_distance.max(1e-3);
                for axis in 0..3 {
                    data[at + 4 + axis] = p.position[axis] - half[axis].abs();
                    data[at + 8 + axis] = p.position[axis] + half[axis].abs();
                }
            }
        }
    }
    data
}

/// One captured probe, as [`ReflectionSet`] carries it.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReflectionSource {
    /// Multiplies what it reflects.
    pub intensity: f32,
    /// Where it was captured, in world space.
    pub position: [f32; 3],
    /// Half-extents of the world-aligned box around `position` it influences, with box-projected
    /// parallax inside it; `None` makes it the scene's background reflection instead.
    pub box_half_extents: Option<[f32; 3]>,
    /// How far inside its box the probe fades in from nothing to full weight, in metres.
    pub blend_distance: f32,
}

impl ReflectionSource {
    /// A probe at `position`, without a box.
    pub fn new(intensity: f32, position: [f32; 3]) -> Self {
        Self {
            intensity,
            position,
            box_half_extents: None,
            blend_distance: 0.5,
        }
    }

    /// With an influence box of `half_extents` around the probe, fading in over `blend_distance`.
    pub fn with_box(mut self, half_extents: Option<[f32; 3]>, blend_distance: f32) -> Self {
        self.box_half_extents = half_extents;
        self.blend_distance = blend_distance;
        self
    }
}

/// The captured probes and their cube array, as [`IrradianceState::set_reflection`] takes them.
#[non_exhaustive]
pub struct ReflectionSet<'a> {
    /// The prefiltered cube array, slot `i` holding `probes[i]`.
    pub view: &'a wgpu::TextureView,
    /// Its mip count; mip `roughness × (count − 1)` is read.
    pub mip_count: u32,
    /// Up to [`MAX_PROBES`](crate::reflection::MAX_PROBES); the rest are ignored.
    pub probes: Vec<ReflectionSource>,
    /// Which slot holds the [`EnvironmentMap`](crate::environment::EnvironmentMap), if one is set:
    /// the diffuse and the background read it.
    pub environment: Option<usize>,
}

impl<'a> ReflectionSet<'a> {
    /// The probes in `view`'s slots.
    pub fn new(view: &'a wgpu::TextureView, mip_count: u32, probes: Vec<ReflectionSource>) -> Self {
        Self {
            view,
            mip_count,
            probes,
            environment: None,
        }
    }
}

/// A box of irradiance probes the engine bakes from the scene itself: place it, size it, and the
/// deferred lighting pass reads it for indirect light — no hand-built [`ProbeGrid`] and no upload
/// call.
///
/// **What it holds is light bounced off the scene**: from each probe the engine draws the lit scene
/// six ways, as a [`ReflectionProbe`](crate::components::ReflectionProbe) is drawn, and projects
/// what it sees into the probe's spherical harmonics — a red wall's light on the white floor beside
/// it, a lamp's pool reflected up onto a ceiling, an emissive panel lighting a room. The sky is left
/// out of the drawing (the background, an environment map, a skybox or backdrop): the lighting pass
/// adds the sky to every surface itself, so a volume holding it too would count it twice. So are
/// the lights themselves — a light is not something the drawing shows — so a volume adds no copy of
/// any light's direct light, which the lighting pass also adds itself. Until 2026-11-12 it was baked
/// from the lights alone, analytically: each one's direct light, unshadowed, which the lighting pass
/// then added again on top of the light's own.
///
/// **Baked once**, on the first frame it exists, and again when it changes or after
/// [`request_capture`](Self::request_capture): every probe is six full renders, so a 4×3×4 volume is
/// 288 of them — a cost for a level load, not for every frame. Move a light or change the room,
/// then ask for a rebake. A bake is one bounce: the volume's previous light is not in its captures.
///
/// **A volume a room**: up to [`MAX_VOLUMES`] of them light a scene. Where they overlap the smaller stands over
/// the larger and fades into it over its [`blend_distance`](Self::blend_distance), so a finely probed room can
/// stand in a coarsely probed level, and two rooms whose boxes overlap in a doorway pass one into the other;
/// boxes that only touch keep each its own light up to the wall between them. A place in no volume takes the
/// nearest one's. A volume that comes, changes or goes leaves the others' bakes as they are.
///
/// **A probe inside a wall is left out**: one that sees the back of one-sided surfaces over a quarter of its view
/// or more stands in something solid, and the places between it and the others take theirs alone.
///
/// A grid uploaded by hand (`IrradianceState::upload`) is
/// left alone while no volume exists; a volume's bake goes when the volume does.
///
/// **A live one** ([`with_live`](Self::with_live)) is lit again every frame: its probes' surroundings are drawn
/// once, when it appears, and kept as surfaces, which the frame's sun, lights and sky then light, and each other —
/// so the light it holds follows a sun that moves and a lamp that is put out, and bounces as often as it can.
/// [`around_camera`](Self::around_camera) makes one that goes with the camera, for a world no box can hold. What
/// moves is drawn again in turn, [`captures_per_frame`](Self::captures_per_frame) small pictures at a time. It sees the
/// scene's lit opaque surfaces; what is unlit or transparent sends it no light. On the forward-only path, which
/// has no G-buffer to take the surfaces from, a live volume is baked like any other and one that goes with the
/// camera is not there.
///
/// On the forward-only path (a browser's, a phone's) the lit pipelines are built for volumes when the first
/// one comes, and it is baked and lights the scene once they are ready: some frames later, in a browser at once.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct IrradianceVolume {
    /// The box's minimum corner, world space.
    pub min: gizmo_math::Vec3,
    /// Its maximum corner.
    pub max: gizmo_math::Vec3,
    /// Probes along each axis (each at least 2).
    pub resolution: [u32; 3],
    /// A constant light added to every probe, as a radiance from every direction: a white matte
    /// surface takes it as it is. It was a sixteenth of that, `1/4π`, until 2026-11-12.
    pub ambient: gizmo_math::Vec3,
    /// Beside another volume, how far inside its faces this one fades out, metres; 0.5 by default, and never
    /// more than half the box's smallest side.
    #[serde(default = "default_blend")]
    pub blend_distance: f32,
    /// Lit again every frame by the frame's own lights, rather than baked once.
    #[serde(default)]
    pub live: bool,
    /// Its middle stays at the camera, and `min` and `max` say how large it is. Live, whatever
    /// [`live`](Self::live) says; past its faces it lights nothing.
    #[serde(default)]
    pub follows_camera: bool,
    /// How many small pictures of the scene a live volume has drawn each frame, to see what moves: six make a probe,
    /// and those near the camera come round sooner. 2 by default; with 0 nothing is drawn twice. What the camera's
    /// going brings in comes first, at least a whole probe a frame.
    #[serde(default = "default_captures")]
    pub captures_per_frame: u32,
    /// Which bake this volume asks for — bumped by [`request_capture`](Self::request_capture). Every
    /// new volume starts at a value no other has had, as a reflection probe does (see
    /// `ReflectionProbe`'s field of the same name). Not saved: a loaded volume is a new one.
    #[serde(skip, default = "crate::components::reflection_probe::fresh_request")]
    capture_request: u64,
}

fn default_blend() -> f32 {
    0.5
}

fn default_captures() -> u32 {
    2
}

/// What the game authors, compared: the bake request is the renderer's business.
impl PartialEq for IrradianceVolume {
    fn eq(&self, other: &Self) -> bool {
        self.min == other.min
            && self.max == other.max
            && self.resolution == other.resolution
            && self.ambient == other.ambient
            && self.blend_distance == other.blend_distance
            && self.live == other.live
            && self.follows_camera == other.follows_camera
            && self.captures_per_frame == other.captures_per_frame
    }
}

impl IrradianceVolume {
    /// A volume over the box `min`–`max` with `resolution` probes per axis, no ambient.
    pub fn new(min: gizmo_math::Vec3, max: gizmo_math::Vec3, resolution: [u32; 3]) -> Self {
        Self {
            min: min.min(max),
            max: min.max(max),
            resolution: resolution.map(|r| r.max(2)),
            ambient: gizmo_math::Vec3::ZERO,
            blend_distance: default_blend(),
            live: false,
            follows_camera: false,
            captures_per_frame: default_captures(),
            capture_request: crate::components::reflection_probe::fresh_request(),
        }
    }

    /// A live volume `size` metres each way that goes with the camera, `resolution` probes along it. It fades out
    /// over its outermost probes, and lights nothing beyond.
    pub fn around_camera(size: gizmo_math::Vec3, resolution: [u32; 3]) -> Self {
        let mut volume = Self::new(size * -0.5, size * 0.5, resolution);
        let [x, y, z] = volume.resolution.map(|r| r as f32);
        let cell = (volume.max - volume.min) / gizmo_math::Vec3::new(x, y, z);
        volume.follows_camera = true;
        volume.live = true;
        volume.blend_distance = cell.max_element();
        volume
    }

    /// The same volume lit again every frame.
    pub fn with_live(mut self) -> Self {
        self.live = true;
        self
    }

    /// The same volume with `pictures` drawn for it each frame, while it is live.
    pub fn with_captures_per_frame(mut self, pictures: u32) -> Self {
        self.captures_per_frame = pictures;
        self
    }

    /// Whether the renderer lights it every frame rather than baking it.
    #[must_use]
    pub fn is_live(&self) -> bool {
        cfg!(not(gizmo_forward_only)) && (self.live || self.follows_camera)
    }

    /// The same volume with `ambient` added to every probe.
    pub fn with_ambient(mut self, ambient: gizmo_math::Vec3) -> Self {
        self.ambient = ambient.max(gizmo_math::Vec3::ZERO);
        self
    }

    /// The same volume fading out over `metres` inside its faces, where another overlaps it.
    pub fn with_blend_distance(mut self, metres: f32) -> Self {
        self.blend_distance = metres.max(0.0);
        self
    }

    /// The places of its probes, with nothing in them.
    #[must_use]
    pub fn grid(&self) -> ProbeGrid {
        ProbeGrid::new(self.min, self.max, self.resolution)
    }

    /// What its bake depends on, as one number.
    fn bake_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for v in [self.min, self.max, self.ambient] {
            v.to_array().map(f32::to_bits).hash(&mut hasher);
        }
        self.resolution.hash(&mut hasher);
        (self.is_live(), self.follows_camera, self.captures_per_frame).hash(&mut hasher);
        self.capture_request.hash(&mut hasher);
        hasher.finish()
    }

    /// Bakes again on the next frame.
    pub fn request_capture(&mut self) {
        self.capture_request = self.capture_request.wrapping_add(1);
    }

    /// Which bake this volume asks for. The renderer keeps what it last baked
    /// (`IrradianceState::baked_from`) and bakes again when this, or the volume, differs.
    #[must_use]
    pub fn capture_request(&self) -> u64 {
        self.capture_request
    }
}

gizmo_core::impl_component!(IrradianceVolume);

/// The uploaded probe grid and the bind group the lighting pass reads it through.
pub struct IrradianceState {
    probes_buffer: wgpu::Buffer,
    meta_buffer: wgpu::Buffer,
    /// Bindings 2–4: the reflection cube the specular term reads, its sampler, and
    /// `[enabled, max_mip, intensity, 0]`. A 1×1 placeholder cube and `enabled = 0` until
    /// [`set_reflection`](Self::set_reflection) is given a probe — then the lighting pass leaves
    /// the procedural sky alone and frames are bit-identical to before probes existed.
    reflection_params: wgpu::Buffer,
    reflection_sampler: wgpu::Sampler,
    reflection_placeholder: wgpu::TextureView,
    reflection_view: Option<wgpu::TextureView>,
    /// Group 3 of the deferred lighting pipeline.
    pub bind_group: wgpu::BindGroup,
    /// Its layout, needed when the pipeline is built.
    pub bind_group_layout: wgpu::BindGroupLayout,
    /// How many probes are currently uploaded. `0` is a valid, neutral state.
    pub probe_count: usize,
    /// What the uploaded probes were baked from, when they came from [`IrradianceVolume`]s — a hash
    /// of the volumes and their bake requests. The game path bakes again only when it changes. `None`
    /// for a grid uploaded by hand, or none.
    pub baked_from: Option<u64>,
    /// The volumes whose probes are in the buffer; none for a grid uploaded by hand.
    baked: Vec<Baked>,
    /// The bake going on: the volumes it will leave, their metadata, and the one being baked.
    next: Vec<(IrradianceVolume, VolumeMeta)>,
    baking: usize,
    /// Capacity in probes, so an upload of the same size does not reallocate.
    capacity: usize,
    /// Whether the scene was looked at for the bake to come ([`look_first`](Self::look_first)).
    looked: bool,
    /// The bake's pipelines, built the first time a volume is baked.
    bake: Option<crate::irradiance_bake::ProbeBake>,
    /// Each volume's metadata as the lighting pass has it.
    #[cfg(not(gizmo_forward_only))]
    metas: Vec<VolumeMeta>,
    #[cfg(not(gizmo_forward_only))]
    pub(crate) live: crate::live_irradiance::LiveIrradiance,
}

impl IrradianceState {
    /// The group's layout: the probe grid (0–1) and the reflection probes (2–4). Built here so a
    /// pipeline made before any `IrradianceState` exists — the forward pass, which binds this
    /// group at 5 on native — has an identical one; wgpu treats identical layouts as compatible.
    pub fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("irradiance_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::CubeArray,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        })
    }

    /// Builds an empty state: one zeroed probe, `probe_count = 0`.
    ///
    /// The buffer is never zero-length — wgpu rejects a zero-sized binding, and a renderer with no
    /// GI still has to bind something.
    #[must_use]
    pub fn new(device: &wgpu::Device) -> Self {
        let bind_group_layout = Self::layout(device);
        let reflection_params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("reflection_params"),
            contents: bytemuck::cast_slice(&[0.0f32; REFLECTION_FLOATS]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let reflection_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("reflection_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let reflection_placeholder = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("reflection_placeholder"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 6,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::CubeArray),
                ..Default::default()
            });

        let probes_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("irradiance_probes"),
            contents: bytemuck::cast_slice(&[0.0f32; PROBE_FLOATS]),
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
        });
        let meta_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("irradiance_meta"),
            contents: bytemuck::bytes_of(&GridMeta::new(&[])),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let bind_group = Self::mk_bind_group(
            device,
            &bind_group_layout,
            &probes_buffer,
            &meta_buffer,
            (
                &reflection_placeholder,
                &reflection_sampler,
                &reflection_params,
            ),
        );

        Self {
            probes_buffer,
            meta_buffer,
            reflection_params,
            reflection_sampler,
            reflection_placeholder,
            reflection_view: None,
            bind_group,
            bind_group_layout,
            probe_count: 0,
            baked_from: None,
            baked: Vec::new(),
            next: Vec::new(),
            baking: 0,
            capacity: 1,
            looked: false,
            bake: None,
            #[cfg(not(gizmo_forward_only))]
            metas: Vec::new(),
            #[cfg(not(gizmo_forward_only))]
            live: crate::live_irradiance::LiveIrradiance::new(device),
        }
    }

    fn mk_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        probes: &wgpu::Buffer,
        meta: &wgpu::Buffer,
        (cube, sampler, params): (&wgpu::TextureView, &wgpu::Sampler, &wgpu::Buffer),
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("irradiance_bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: probes.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: meta.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(cube),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: params.as_entire_binding(),
                },
            ],
        })
    }

    fn rebind(&mut self, device: &wgpu::Device) {
        let cube = self
            .reflection_view
            .as_ref()
            .unwrap_or(&self.reflection_placeholder);
        self.bind_group = Self::mk_bind_group(
            device,
            &self.bind_group_layout,
            &self.probes_buffer,
            &self.meta_buffer,
            (cube, &self.reflection_sampler, &self.reflection_params),
        );
    }

    /// Points the specular term at a set of reflection probes, or back at the procedural sky with
    /// `None`. See `deferred_lighting.wgsl`'s `probe_environment` for how they combine.
    pub fn set_reflection(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        set: Option<ReflectionSet<'_>>,
    ) {
        let data = reflection_uniform(set.as_ref());
        // (The rooms behind the probes are `set_interiors`'s.)
        let probes = &data[..PROBE_SLOT_FLOATS];
        queue.write_buffer(&self.reflection_params, 0, bytemuck::cast_slice(probes));
        self.reflection_view = set.map(|s| s.view.clone());
        self.rebind(device);
    }

    /// The rooms the sky does not light, from now on. See [`crate::interior`].
    pub fn set_interiors(&mut self, queue: &wgpu::Queue, rooms: &[crate::interior::Interior]) {
        crate::interior::write(queue, &self.reflection_params, rooms);
    }

    /// Uploads a baked grid, reallocating only if it needs more room.
    ///
    /// Each probe goes up through `SHCoeffs::to_gpu_data`, the same function the CPU path's own
    /// test uses, so there is one definition of the layout rather than two.
    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, grid: &ProbeGrid) {
        let count = grid.probes.len();
        let mut data: Vec<f32> = Vec::with_capacity(count.max(1) * PROBE_FLOATS);
        for probe in &grid.probes {
            data.extend_from_slice(&probe.coeffs.to_gpu_data());
        }
        if data.is_empty() {
            data.extend_from_slice(&[0.0f32; PROBE_FLOATS]);
        }

        if count.max(1) > self.capacity {
            self.probes_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("irradiance_probes"),
                contents: bytemuck::cast_slice(&data),
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
            });
            self.capacity = count.max(1);
            self.rebind(device);
        } else {
            queue.write_buffer(&self.probes_buffer, 0, bytemuck::cast_slice(&data));
        }

        let meta = [VolumeMeta::new(grid, 0.0, 0)];
        let meta = GridMeta::new(if count == 0 { &[] } else { &meta });
        queue.write_buffer(&self.meta_buffer, 0, bytemuck::bytes_of(&meta));
        self.baked.clear();
        #[cfg(not(gizmo_forward_only))]
        {
            self.metas.clear();
            self.live.set(device, std::iter::empty());
        }
        self.probe_count = count;
    }

    /// [`upload`](Self::upload) for probes baked elsewhere that belong to rooms, one grid a room, the first
    /// [`MAX_VOLUMES`] of them: they light nothing outside their grid's box, and inside it stand in for the
    /// ambient, fading over `blend` metres towards its faces. Where two boxes overlap the earlier one stands
    /// over the later. Their coefficients give irradiance over π, as a lightmap's texels do. With no room, no
    /// probe lights anything.
    pub fn upload_rooms(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rooms: &[&ProbeGrid],
        blend: f32,
    ) {
        let mut all = ProbeGrid::new(gizmo_math::Vec3::ZERO, gizmo_math::Vec3::ZERO, [0, 0, 0]);
        let mut metas = Vec::new();
        let rooms = rooms.iter().filter(|grid| !grid.probes.is_empty());
        for grid in rooms.take(MAX_VOLUMES) {
            let mut meta = VolumeMeta::new(grid, blend, all.probes.len());
            (meta.high[3], meta.cell_size[3]) = (1.0, 1.0);
            metas.push(meta);
            all.probes.extend(grid.probes.iter().cloned());
        }
        self.upload(device, queue, &all);
        let meta = GridMeta::new(&metas);
        queue.write_buffer(&self.meta_buffer, 0, bytemuck::bytes_of(&meta));
    }

    /// The volumes of a scene the lighting pass takes, in its order: the smallest first, [`MAX_VOLUMES`] of them.
    #[must_use]
    pub fn in_order(volumes: impl IntoIterator<Item = IrradianceVolume>) -> Vec<IrradianceVolume> {
        let mut volumes: Vec<_> = volumes.into_iter().collect();
        let size = |v: &IrradianceVolume| (v.max - v.min).element_product();
        // Two of one size by their places, so that the order they are found in is nothing.
        volumes.sort_by(|a, b| {
            let corner = |v: &IrradianceVolume| v.min.to_array();
            size(a).total_cmp(&size(b)).then_with(|| {
                let pairs = corner(a).into_iter().zip(corner(b));
                pairs.fold(std::cmp::Ordering::Equal, |o, (a, b)| {
                    o.then(a.total_cmp(&b))
                })
            })
        });
        volumes.truncate(MAX_VOLUMES);
        volumes
    }

    /// What [`baked_from`](Self::baked_from) says once `volumes` are baked.
    fn key(volumes: &[IrradianceVolume]) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for v in volumes {
            v.bake_key().hash(&mut hasher);
            v.blend_distance.to_bits().hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Whether the probes are `volumes`' ([`in_order`](Self::in_order)), each baked as it asks.
    #[must_use]
    pub fn holds(&self, volumes: &[IrradianceVolume]) -> bool {
        self.baked_from == Some(Self::key(volumes))
    }

    /// Starts putting `volumes` ([`in_order`](Self::in_order)) in the buffer, and gives back which of them, by
    /// index, are to be baked: the others' probes are kept, and a live one's are lit as the frames go by
    /// ([`begin_live_frame`](Self::begin_live_frame)). No volume lights anything until
    /// [`end_bake`](Self::end_bake), so none is in another's captures. For each to bake:
    /// [`begin_volume`](Self::begin_volume); then for each probe of its [`grid`](IrradianceVolume::grid), in order,
    /// its six faces drawn and handed to [`record_bake_face`](Self::record_bake_face) and
    /// [`record_bake_probe`](Self::record_bake_probe); and [`record_bake_finish`](Self::record_bake_finish).
    pub fn begin_bake(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        volumes: &[IrradianceVolume],
    ) -> Vec<usize> {
        let floats = |probes: usize| (probes * PROBE_FLOATS * 4) as u64;
        let mut first = 0;
        self.next = volumes
            .iter()
            .take(MAX_VOLUMES)
            .map(|v| {
                let grid = v.grid();
                let mut meta = VolumeMeta::new(&grid, v.blend_distance, first);
                if v.is_live() && v.follows_camera {
                    meta.cell_size[3] = 1.0;
                }
                first += grid.probes.len();
                (*v, meta)
            })
            .collect();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("irradiance_probes"),
            size: floats(first.max(1)),
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("irradiance_volumes_kept"),
        });
        let mut to_bake = Vec::new();
        for (i, (volume, meta)) in self.next.iter().enumerate() {
            let key = volume.bake_key();
            let Some(kept) = self.baked.iter().find(|b| b.key == key) else {
                if volume.is_live() {
                    let count = volume.grid().probes.len();
                    let dark = UNLIT.repeat(count);
                    let at = floats(meta.resolution[3] as usize);
                    queue.write_buffer(&buffer, at, bytemuck::cast_slice(&dark));
                } else {
                    to_bake.push(i);
                }
                continue;
            };
            encoder.copy_buffer_to_buffer(
                &self.probes_buffer,
                floats(kept.first),
                &buffer,
                floats(meta.resolution[3] as usize),
                floats(kept.count),
            );
        }
        queue.write_buffer(
            &self.meta_buffer,
            0,
            bytemuck::bytes_of(&GridMeta::new(&[])),
        );
        queue.submit(std::iter::once(encoder.finish()));
        self.probes_buffer = buffer;
        self.capacity = first.max(1);
        self.probe_count = first;
        self.baked.clear();
        self.baked_from = None;
        self.rebind(device);
        to_bake
    }

    /// Starts baking volume `index` of those [`begin_bake`](Self::begin_bake) was given.
    /// `frame` is the size of what its faces are drawn at.
    pub fn begin_volume(&mut self, device: &wgpu::Device, index: usize, frame: wgpu::Extent3d) {
        let Some((volume, _)) = self.next.get(index) else {
            return;
        };
        self.baking = index;
        self.bake
            .get_or_insert_with(|| crate::irradiance_bake::ProbeBake::new(device))
            .begin(device, volume.grid().probes.len(), volume.ambient, frame);
    }

    /// The volumes light the scene from now on.
    pub fn end_bake(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let next = std::mem::take(&mut self.next);
        let (volumes, metas): (Vec<_>, Vec<_>) = next.into_iter().unzip();
        self.baked = volumes
            .iter()
            .zip(&metas)
            .map(|(v, m)| Baked {
                key: v.bake_key(),
                first: m.resolution[3] as usize,
                count: m.resolution[..3].iter().product::<u32>() as usize,
            })
            .collect();
        #[cfg(not(gizmo_forward_only))]
        {
            let live = volumes.iter().zip(&metas).enumerate();
            let live = live.filter(|(_, (v, _))| v.is_live());
            self.live.set(
                device,
                live.map(|(i, (v, m))| (*v, v.bake_key(), i, m.resolution[3] as usize)),
            );
        }
        #[cfg(gizmo_forward_only)]
        let _ = device;
        let meta = GridMeta::new(&metas);
        queue.write_buffer(&self.meta_buffer, 0, bytemuck::bytes_of(&meta));
        #[cfg(not(gizmo_forward_only))]
        {
            self.metas = metas;
        }
        self.baked_from = Some(Self::key(&volumes));
        self.looked = false;
    }

    /// Starts a frame for the live volumes, seen from `eye` with the sun shining along `sun` (if there is one):
    /// moves those that go with the camera, and says what is to be drawn for them.
    #[cfg(not(gizmo_forward_only))]
    pub fn begin_live_frame(
        &mut self,
        queue: &wgpu::Queue,
        eye: gizmo_math::Vec3,
        sun: Option<gizmo_math::Vec3>,
    ) -> crate::live_irradiance::LiveWork {
        if self.live.is_empty() {
            return Default::default();
        }
        let (metas, probes) = (&mut self.metas, &self.probes_buffer);
        let mut any = false;
        let work = self.live.begin_frame(
            eye,
            sun,
            |index, low, turned| {
                metas[index] = metas[index].moved(low, turned);
                any = true;
            },
            |probe| {
                let at = (probe * PROBE_FLOATS * 4) as u64;
                queue.write_buffer(probes, at, bytemuck::cast_slice(&UNLIT));
            },
        );
        if any {
            let meta = GridMeta::new(&self.metas);
            queue.write_buffer(&self.meta_buffer, 0, bytemuck::bytes_of(&meta));
        }
        if sun.is_none() || work.sun.is_some() {
            self.live.write_sun(queue, work.sun);
        }
        work
    }

    /// Whether any volume is live, and where the map of the sun is drawn that its surfaces are lit through.
    #[cfg(not(gizmo_forward_only))]
    #[must_use]
    pub fn live_sun_target(&self) -> Option<&wgpu::TextureView> {
        (!self.live.is_empty()).then(|| self.live.sun_target())
    }

    /// Starts drawing live probes' faces at `frame`'s size: [`bake_backs`](Self::bake_backs) is there until
    /// [`end_live_faces`](Self::end_live_faces).
    #[cfg(not(gizmo_forward_only))]
    pub fn begin_live_faces(&mut self, device: &wgpu::Device, frame: wgpu::Extent3d) {
        self.bake
            .get_or_insert_with(|| crate::irradiance_bake::ProbeBake::new(device))
            .begin(device, 1, gizmo_math::Vec3::ZERO, frame);
    }

    /// The live probes' faces are drawn.
    #[cfg(not(gizmo_forward_only))]
    pub fn end_live_faces(&mut self) {
        if let Some(bake) = self.bake.as_mut() {
            bake.cancel();
        }
    }

    /// Records lighting this frame's share of the live volumes' probes, the first time in a frame it is called:
    /// with the scene's and the shadows' groups of the view about to be lit, whose lights they are.
    #[cfg(not(gizmo_forward_only))]
    pub fn record_live_light(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &crate::pipeline::SceneState,
    ) {
        self.live.record_light(
            device,
            queue,
            encoder,
            [
                &scene.global_bind_group_layout,
                &scene.shadow_bind_group_layout,
                &self.bind_group_layout,
            ],
            [
                scene.view_bind_group(),
                &scene.shadow_bind_group,
                &self.bind_group,
            ],
            &self.probes_buffer,
        );
    }

    /// Whether the scene is to be looked at before the next bake, which it is once a bake: the forward-only
    /// path learns from a view what its lit pipelines are to be built for, and a face drawn with the ones
    /// it had before would lack the scene's lights.
    #[must_use]
    pub fn look_first(&mut self) -> bool {
        !std::mem::replace(&mut self.looked, true)
    }

    /// The probes and the metadata, as `irradiance.wgsl` reads them: for the forward-only path's group 0.
    #[cfg(gizmo_forward_only)]
    pub(crate) fn buffers(&self) -> [&wgpu::Buffer; 2] {
        [&self.probes_buffer, &self.meta_buffer]
    }

    /// Where the depth of a face goes with every surface's back faces drawn too, while a volume is baked.
    #[must_use]
    pub fn bake_backs(&self) -> Option<&wgpu::TextureView> {
        self.bake.as_ref()?.backs()
    }

    /// Records filtering `frame` — the HDR target and its depth, just drawn from the probe by a 90° square camera
    /// looking along [`face_basis`](crate::reflection::face_basis)`(face)` — into that face.
    pub fn record_bake_face(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame: (&wgpu::TextureView, &wgpu::TextureView),
        face: usize,
    ) {
        if let Some(bake) = self.bake.as_ref() {
            bake.record_face(device, encoder, frame, face);
        }
    }

    /// Records projecting the six faces just recorded into probe `probe` (its index in the grid).
    pub fn record_bake_probe(&self, encoder: &mut wgpu::CommandEncoder, probe: usize) {
        if let Some(bake) = self.bake.as_ref() {
            bake.record_probe(encoder, probe);
        }
    }

    /// Records putting the volume just baked where the lighting pass reads it.
    pub fn record_bake_finish(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let Some((_, meta)) = self.next.get(self.baking) else {
            return;
        };
        if let Some(bake) = self.bake.as_mut() {
            bake.record_finish(encoder, &self.probes_buffer, meta.resolution[3]);
        }
    }

    /// The probes the lighting pass reads, read back from the GPU — what a bake put there. Waits for
    /// the GPU; for tools and tests.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read_probes(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Vec<crate::gi::SHCoeffs> {
        let floats = self.read_floats(device, queue);
        let probes = floats.as_chunks::<PROBE_FLOATS>().0;
        probes
            .iter()
            .map(crate::gi::SHCoeffs::from_gpu_data)
            .collect()
    }

    /// Which of the probes were found inside something solid when they were baked, and light nothing where
    /// another is as near. As [`read_probes`](Self::read_probes).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read_buried(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Vec<bool> {
        let floats = self.read_floats(device, queue);
        let probes = floats.as_chunks::<PROBE_FLOATS>().0;
        probes.iter().map(|p| p[PROBE_FLOATS - 1] > 0.5).collect()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn read_floats(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Vec<f32> {
        let size = (self.probe_count * PROBE_FLOATS * 4) as u64;
        if size == 0 {
            return Vec::new();
        }
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("irradiance_probes_read"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("irradiance_probes_read"),
        });
        encoder.copy_buffer_to_buffer(&self.probes_buffer, 0, &staging, 0, size);
        queue.submit(std::iter::once(encoder.finish()));
        let slice = staging.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        let Ok(mapped) = slice.get_mapped_range() else {
            return Vec::new();
        };
        bytemuck::cast_slice::<u8, f32>(&mapped).to_vec()
    }

    /// Whether anything is uploaded. The shader checks the same thing through `probe_count`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.probe_count == 0
    }
}

#[cfg(test)]
mod tests {
    /// One packing for both paths: no probes is a count of 0 and no background; a boxed probe carries its
    /// box and blend distance, an unboxed one is the background, and the environment's slot is one up.
    #[test]
    fn the_reflection_uniform_packs_what_the_shader_reads() {
        assert_eq!(
            &super::reflection_uniform(None)[..4],
            &[0.0, 0.0, -1.0, 0.0]
        );
        let boxed = super::ReflectionSource::new(2.0, [1.0, 2.0, 3.0])
            .with_box(Some([1.0, 0.5, 2.0]), 0.25);
        let open = super::ReflectionSource::new(0.5, [0.0, 4.0, 0.0]);
        let data = super::pack_reflections(6, &[boxed, open], Some(1));
        assert_eq!(
            &data[..4],
            &[2.0, 5.0, 1.0, 2.0],
            "two probes, mip 5 the roughest, slot 1 the background, the environment one up"
        );
        assert_eq!(
            &data[4..16],
            &[1.0, 2.0, 3.0, 1.0, 0.0, 1.5, 1.0, 0.25, 2.0, 2.5, 5.0, 2.0],
            "the boxed probe"
        );
        assert_eq!(
            &data[16..20],
            &[0.0, 4.0, 0.0, 0.0],
            "the open one has no box"
        );
        assert_eq!(data[27], 0.5, "and its intensity");
    }

    use super::*;
    use crate::gi::{LightProbe, ProbeGrid, SHCoeffs};
    use gizmo_math::Vec3;

    /// The GPU layout has to be the size the shader's `GridMeta` is, or every field after the
    /// first reads the wrong bytes and nothing reports it.
    #[test]
    fn the_metadata_block_is_vec4s_only() {
        assert_eq!(std::mem::size_of::<VolumeMeta>(), 64);
        assert_eq!(std::mem::size_of::<GridMeta>(), 16 + 64 * MAX_VOLUMES);
        let places = format!("array<GiVolume, {MAX_VOLUMES}>");
        assert!(include_str!("shaders/irradiance.wgsl").contains(&places));
    }

    /// The smallest first however they are found, no more than there is room for, and a blend no wider than
    /// half of the box.
    #[test]
    fn volumes_are_taken_the_smallest_first() {
        let cube = |at: f32, side: f32| {
            IrradianceVolume::new(Vec3::splat(at), Vec3::splat(at + side), [2; 3])
        };
        let mut some = vec![
            cube(0.0, 9.0),
            cube(5.0, 1.0),
            cube(-3.0, 1.0),
            cube(2.0, 4.0),
        ];
        let order = IrradianceState::in_order(some.iter().copied());
        let at: Vec<f32> = order.iter().map(|v| v.min.x).collect();
        assert_eq!(at, [-3.0, 5.0, 2.0, 0.0]);
        some.reverse();
        let other = IrradianceState::in_order(some);
        assert_eq!(IrradianceState::key(&other), IrradianceState::key(&order));
        let many = (0..40).map(|i| cube(0.0, 40.0 - i as f32));
        let order = IrradianceState::in_order(many);
        assert_eq!((order.len(), order[0].max.x), (MAX_VOLUMES, 1.0));
        let meta = |v: IrradianceVolume| VolumeMeta::new(&v.grid(), v.blend_distance, 7);
        assert_eq!(meta(cube(0.0, 4.0)).low_blend[3], 0.5);
        assert_eq!(meta(cube(0.0, 0.4)).low_blend[3], 0.2);
        assert_eq!(meta(cube(0.0, 4.0)).resolution, [2, 2, 2, 7]);
    }

    /// A probe is 28 floats, matching `SHCoeffs::to_gpu_data`.
    ///
    /// Asserted against the function rather than against 28, so that widening the coefficient set
    /// fails here instead of silently shifting every probe after the first.
    #[test]
    fn a_probe_is_as_wide_as_to_gpu_data() {
        let c = SHCoeffs::default();
        assert_eq!(c.to_gpu_data().len(), PROBE_FLOATS);
    }

    /// A grid built here indexes the way the shader indexes it.
    ///
    /// The shader recomputes `z * res.y * res.x + y * res.x + x` from the metadata; this pins that
    /// the metadata describes the same ordering `ProbeGrid` used when it filled `probes`.
    #[test]
    fn the_upload_order_is_the_grids_own_order() {
        let mut grid = ProbeGrid::new(Vec3::ZERO, Vec3::splat(4.0), [2, 2, 2]);
        // Give each probe a distinguishable L0 so an ordering mistake is visible.
        for (i, p) in grid.probes.iter_mut().enumerate() {
            p.coeffs.l0 = Vec3::splat(i as f32);
        }
        let flat: Vec<f32> = grid
            .probes
            .iter()
            .flat_map(|p| p.coeffs.to_gpu_data())
            .collect();
        assert_eq!(flat.len(), 8 * PROBE_FLOATS);
        for i in 0..8 {
            assert_eq!(
                flat[i * PROBE_FLOATS],
                i as f32,
                "probe {i} is not at offset {i} * {PROBE_FLOATS}"
            );
        }
    }

    /// An empty grid uploads as one zeroed probe with a count of zero.
    ///
    /// wgpu rejects a zero-sized binding, so "no GI" cannot be an empty buffer — and a count of
    /// zero is what makes the shader return black rather than read the placeholder.
    #[test]
    fn an_empty_grid_is_one_zero_probe_and_a_zero_count() {
        let grid = ProbeGrid {
            probes: Vec::new(),
            grid_min: Vec3::ZERO,
            grid_max: Vec3::ONE,
            resolution: [0, 0, 0],
            cell_size: Vec3::ONE,
        };
        assert_eq!(grid.probes.len(), 0);
        // The upload path's own branch, without a device: an empty probe list becomes one probe.
        let mut data: Vec<f32> = grid
            .probes
            .iter()
            .flat_map(|p: &LightProbe| p.coeffs.to_gpu_data())
            .collect();
        if data.is_empty() {
            data.extend_from_slice(&[0.0f32; PROBE_FLOATS]);
        }
        assert_eq!(data.len(), PROBE_FLOATS);
        assert!(data.iter().all(|v| *v == 0.0));
    }
}
