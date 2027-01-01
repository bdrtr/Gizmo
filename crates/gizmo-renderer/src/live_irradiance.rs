//! The half of a **live** [`IrradianceVolume`] that is not its probes: what each probe sees of the scene, kept as
//! surfaces, and lit again by the frame's own lights a part of the probes a frame.
//!
//! A bake draws the lit scene round each probe and keeps the light. That is six frames' worth of drawing a probe,
//! so it is done once, and a sun that moves or a lamp that goes out leaves it as it was. What is dear in it is the
//! drawing: every triangle round the probe, and the shadow maps to light them by. So a live volume draws a probe's
//! surroundings once and keeps **what is there** — a colour, a normal, a distance and its own light for each of
//! [`FACE`]² directions of a cube's six faces — and lights that: a texel is a few hundred instructions, whatever
//! the scene is made of. Each surface is lit by the sun, through a shadow map of the volume's own, since the
//! camera's cascades hold what the camera looks at and not what is behind it; by every light of the frame, through
//! their own maps; by the sky; and by the probes themselves as the last round left them, which makes each round
//! another bounce.
//!
//! The drawing is the game path's (`gizmo`'s `systems::render::live`), as a bake's is. A few probes a frame are
//! drawn again in turn, so a door that opens is seen in time; with a volume that goes with the camera, those its
//! move brought in come first.

use crate::irradiance::IrradianceVolume;
use gizmo_math::{IVec3, Mat4, Vec3};
use wgpu::util::DeviceExt;

/// Surfaces a side of each of a probe's six faces.
pub const FACE: u32 = 16;
/// Pixels a side of the picture a face is drawn as: sixteen of them to a surface.
pub const VIEW: u32 = FACE * 4;
/// Texels a side of the volumes' map of the sun.
pub const SUN_MAP: u32 = 1024;
/// Surfaces a probe has.
const TEXELS: u32 = 6 * FACE * FACE;
/// Probes lit in one pass.
const ROWS: usize = 256;
/// A share of the probes lit each frame, and the least of them.
const ROUND: usize = 4;
const LEAST: usize = 64;
/// How often the sun's map is drawn while the sun is still, in frames: what stands in its light moves.
const SUN_EVERY: u32 = 4;
/// The probes round the camera that are drawn again every other turn.
const NEAR: usize = 16;
/// How many bounces a volume just filled is given before it is first seen.
const FIRST_BOUNCES: usize = 3;
const LIT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// A probe to light: `Row` in `live_gather.wgsl` and `live_light.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Row {
    /// Where it is, and its place among its volume's surfaces.
    place: [f32; 4],
    /// Its place among the probes the lighting reads, and how much of the new light it takes.
    probe: [f32; 4],
    /// The volume's ambient.
    ambient: [f32; 4],
    spare: [f32; 4],
}

/// A face's draw: `face_job` in `live_gather.wgsl`.
const JOB: u64 = 256;
/// Faces whose jobs one buffer holds: a whole volume's are drawn in the frame it appears.
const JOBS: u64 = 6 * 64;

/// One live volume: where its probes stand now, and which of them have been drawn and lit.
struct Live {
    volume: IrradianceVolume,
    /// [`IrradianceVolume::bake_key`].
    key: u64,
    /// Its place among the scene's volumes, and its first probe among theirs.
    index: usize,
    first: usize,
    /// The grid cell its first corner is at: 0 for one that stays.
    origin: IVec3,
    /// For each probe's slot, the cell it was drawn at, and whether it has been lit since.
    drawn: Vec<Option<IVec3>>,
    lit: Vec<bool>,
    /// The next to be lit, and to be drawn again.
    turn: usize,
    again: usize,
    filled: bool,
    surfaces: wgpu::Buffer,
    /// For lighting them; made when there is a sun's map to go with them.
    group: Option<wgpu::BindGroup>,
}

impl Live {
    /// Puts the next `faces` of its probes to be drawn again in `captures`: a probe near `eye` and one of the whole
    /// grid in turn, so a door beside the camera is seen to open sooner than one across the hall.
    fn draw_again(
        &mut self,
        volume: usize,
        eye: Vec3,
        faces: usize,
        captures: &mut Vec<LiveCapture>,
    ) {
        let count = self.drawn.len();
        let mut near: Vec<(f32, usize)> = (0..count)
            .map(|slot| (self.place(self.cell_of(slot)).distance_squared(eye), slot))
            .collect();
        if count > NEAR {
            near.select_nth_unstable_by(NEAR, |a, b| a.0.total_cmp(&b.0));
            near.truncate(NEAR);
        }
        near.sort_unstable_by_key(|n| n.1);
        for _ in 0..faces.min(count * 6) {
            let (turn, face) = (self.again / 6, self.again % 6);
            self.again += 1;
            let slot = match turn % 2 {
                0 => near[turn / 2 % near.len()].1,
                _ => turn / 2 % count,
            };
            captures.push(LiveCapture {
                volume,
                slot,
                position: self.place(self.cell_of(slot)),
                first_face: face,
                faces: 1,
            });
        }
    }

    fn cell(&self) -> Vec3 {
        let r = self.volume.resolution;
        (self.volume.max - self.volume.min) / Vec3::new(r[0] as f32, r[1] as f32, r[2] as f32)
    }

    fn resolution(&self) -> IVec3 {
        IVec3::from_array(self.volume.resolution.map(|r| r as i32))
    }

    /// The box's low corner, where it is now.
    fn low(&self) -> Vec3 {
        match self.volume.follows_camera {
            true => self.origin.as_vec3() * self.cell(),
            false => self.volume.min,
        }
    }

    /// The cell the probe in `slot` is to be drawn at. A volume that moves keeps the probes it still holds where
    /// they are in the buffer: a cell's slot is its place modulo the grid.
    fn cell_of(&self, slot: usize) -> IVec3 {
        let r = self.resolution();
        let slot = slot as i32;
        let at = IVec3::new(slot % r.x, slot / r.x % r.y, slot / (r.x * r.y));
        self.origin + (at - self.origin).rem_euclid(r)
    }

    fn place(&self, cell: IVec3) -> Vec3 {
        self.low() + ((cell - self.origin).as_vec3() + Vec3::splat(0.5)) * self.cell()
    }
}

/// A probe to draw the surroundings of: its [`faces`](Self::faces) from `position`, each handed to
/// [`DeferredState::record_live_face`](crate::deferred::DeferredState::record_live_face).
#[derive(Clone, Copy, Debug)]
pub struct LiveCapture {
    volume: usize,
    slot: usize,
    /// Where from.
    pub position: Vec3,
    first_face: usize,
    faces: usize,
}

impl LiveCapture {
    /// Which of its six faces.
    pub fn faces(&self) -> std::ops::Range<usize> {
        self.first_face..self.first_face + self.faces
    }
}

/// What a frame is to draw for its live volumes.
#[derive(Default)]
#[non_exhaustive]
pub struct LiveWork {
    /// The probes, the nearest first.
    pub captures: Vec<LiveCapture>,
    /// The sun's map, world to clip, if it is to be drawn.
    pub sun: Option<Mat4>,
}

/// The volumes' surfaces, and what lights them.
pub(crate) struct LiveIrradiance {
    volumes: Vec<Live>,
    gather: Option<Gather>,
    light: Option<Light>,
    sun: wgpu::TextureView,
    sun_uniform: wgpu::Buffer,
    /// The direction the map in hand was drawn along, and the frames since.
    sun_drawn: Option<(Vec3, Vec3)>,
    since: u32,
    faces: u64,
    /// Whether this frame's probes have been lit: its first view does.
    done: bool,
}

struct Gather {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    jobs: wgpu::Buffer,
}

struct Light {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    project: wgpu::ComputePipeline,
    project_layout: wgpu::BindGroupLayout,
    atlas: wgpu::TextureView,
    rows: wgpu::Buffer,
    /// Passes of [`ROWS`] the buffer has room for.
    room: usize,
}

/// The G-buffer of a face just drawn, its depth, and its depth with every back face drawn too.
pub(crate) struct FaceViews<'a> {
    pub albedo: &'a wgpu::TextureView,
    pub normal: &'a wgpu::TextureView,
    pub position: &'a wgpu::TextureView,
    pub tangent: &'a wgpu::TextureView,
    pub emissive: &'a wgpu::TextureView,
    pub depth: &'a wgpu::TextureView,
    pub backs: &'a wgpu::TextureView,
}

impl LiveIrradiance {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        Self {
            volumes: Vec::new(),
            gather: None,
            light: None,
            sun: depth_target(device, "live_irradiance_sun", 1),
            sun_uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("live_irradiance_sun"),
                size: 80,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            sun_drawn: None,
            since: 0,
            faces: 0,
            done: true,
        }
    }

    /// The live ones of the scene's volumes from now on, each with its bake key, place and first probe: one that
    /// was there stays as it was.
    pub(crate) fn set(
        &mut self,
        device: &wgpu::Device,
        volumes: impl Iterator<Item = (IrradianceVolume, u64, usize, usize)>,
    ) {
        let mut before = std::mem::take(&mut self.volumes);
        for (volume, key, index, first) in volumes {
            if let Some(at) = before.iter().position(|l| l.key == key) {
                let mut live = before.swap_remove(at);
                (live.index, live.first) = (index, first);
                self.volumes.push(live);
                continue;
            }
            let count = volume.resolution.iter().product::<u32>() as usize;
            self.volumes.push(Live {
                volume,
                key,
                index,
                first,
                origin: IVec3::ZERO,
                drawn: vec![None; count],
                lit: vec![false; count],
                turn: 0,
                again: 0,
                filled: false,
                surfaces: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("live_irradiance_surfaces"),
                    size: count as u64 * u64::from(TEXELS) * 16,
                    usage: wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                }),
                group: None,
            });
        }
        if !self.volumes.is_empty() && self.sun.texture().width() != SUN_MAP {
            self.sun = depth_target(device, "live_irradiance_sun", SUN_MAP);
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.volumes.is_empty()
    }

    /// Starts a frame seen from `eye` with the sun shining along `sun`: moves the volumes that go with the
    /// camera, and says what is to be drawn. `moved` is told each volume's index, low corner and how far its
    /// slots are turned; `gone` each probe that is now of a place it was not drawn at.
    pub(crate) fn begin_frame(
        &mut self,
        eye: Vec3,
        sun: Option<Vec3>,
        mut moved: impl FnMut(usize, Vec3, IVec3),
        mut gone: impl FnMut(usize),
    ) -> LiveWork {
        self.done = false;
        let mut captures = Vec::new();
        for (at, live) in self.volumes.iter_mut().enumerate() {
            if live.volume.follows_camera {
                let middle = (live.volume.max - live.volume.min) * 0.5;
                let wanted = (eye - middle) / live.cell();
                // (not until the camera is well into the next cell: one going to and fro over an edge would
                // have a side drawn again at every step)
                let off = (wanted - live.origin.as_vec3()).abs().max_element();
                if off > 0.75 || !live.filled {
                    let origin = wanted.round().as_ivec3();
                    live.origin = origin;
                    moved(live.index, live.low(), origin.rem_euclid(live.resolution()));
                }
            }
            let mut wanted = Vec::new();
            for slot in 0..live.drawn.len() {
                let cell = live.cell_of(slot);
                if live.drawn[slot] == Some(cell) {
                    continue;
                }
                if live.drawn[slot].take().is_some() {
                    gone(live.first + slot);
                }
                live.lit[slot] = false;
                wanted.push((slot, live.place(cell)));
            }
            wanted.sort_by(|a, b| {
                let far = |p: &Vec3| p.distance_squared(eye);
                far(&a.1).total_cmp(&far(&b.1))
            });
            // All of them in the frame it appears, as a bake is; later one a frame, or more where more are drawn.
            let budget = live.volume.captures_per_frame as usize;
            if live.filled {
                wanted.truncate(budget.div_ceil(6).max(1));
            }
            let settled = live.filled && wanted.is_empty();
            for (slot, position) in wanted {
                live.drawn[slot] = Some(live.cell_of(slot));
                captures.push(LiveCapture {
                    volume: at,
                    slot,
                    position,
                    first_face: 0,
                    faces: 6,
                });
            }
            if settled && budget > 0 {
                live.draw_again(at, eye, budget, &mut captures);
            }
        }
        self.since += 1;
        let sun = sun.and_then(|along| self.sun_view(along));
        LiveWork { captures, sun }
    }

    /// The sun's map, if it is to be drawn again: over every volume, from far enough back that what stands
    /// between them and the sun is in it.
    fn sun_view(&mut self, along: Vec3) -> Option<Mat4> {
        let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for live in &self.volumes {
            low = low.min(live.low());
            high = high.max(live.low() + (live.volume.max - live.volume.min));
        }
        if self.volumes.is_empty() {
            return None;
        }
        let along = along.normalize_or(Vec3::NEG_Y);
        let middle = (low + high) * 0.5;
        let still = self
            .sun_drawn
            .is_some_and(|(a, m)| a.dot(along) > 0.999_999 && m == middle);
        if still && self.since < SUN_EVERY {
            return None;
        }
        self.since = 0;
        self.sun_drawn = Some((along, middle));
        // What a probe sees lies past its volume: as far again each way.
        let reach = (high - low).length();
        let up = if along.y.abs() > 0.99 {
            Vec3::X
        } else {
            Vec3::Y
        };
        let back = reach.max(100.0) * 2.0;
        let view = Mat4::look_at_rh(middle - along * back, middle, up);
        Some(Mat4::orthographic_rh(-reach, reach, -reach, reach, 0.0, back + reach) * view)
    }

    /// Where the sun's map is drawn.
    pub(crate) fn sun_target(&self) -> &wgpu::TextureView {
        &self.sun
    }

    /// The sun's map is drawn by `view_proj`, or there is none (`None`): no sun.
    pub(crate) fn write_sun(&mut self, queue: &wgpu::Queue, view_proj: Option<Mat4>) {
        let mut data = [0.0f32; 20];
        if let Some(m) = view_proj {
            data[..16].copy_from_slice(&m.to_cols_array());
            data[16] = 1.0;
            // (an orthographic projection's scale across is 1 over its half width)
            data[17] = 2.0 / (m.row(0).truncate().length() * SUN_MAP as f32);
        } else {
            self.sun_drawn = None;
        }
        queue.write_buffer(&self.sun_uniform, 0, bytemuck::cast_slice(&data));
    }

    /// Records putting `face` of `capture`, just drawn into `views`, among its volume's surfaces.
    pub(crate) fn record_face(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        views: &FaceViews<'_>,
        capture: &LiveCapture,
        face: usize,
    ) {
        let gather = self.gather.get_or_insert_with(|| Gather::new(device));
        let Some(live) = self.volumes.get(capture.volume) else {
            return;
        };
        // (each face is a submission of its own, so a job is read before its place comes round again)
        let job = self.faces % JOBS * JOB;
        self.faces += 1;
        let words = [capture.slot as u32 * TEXELS, face as u32, 0, 0];
        queue.write_buffer(&gather.jobs, job, bytemuck::cast_slice(&words));
        let view = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("live_irradiance_gather"),
            layout: &gather.layout,
            entries: &[
                view(0, views.albedo),
                view(1, views.normal),
                view(2, views.position),
                view(3, views.tangent),
                view(4, views.emissive),
                view(5, views.depth),
                view(6, views.backs),
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: live.surfaces.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &gather.jobs,
                        offset: job,
                        size: wgpu::BufferSize::new(16),
                    }),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("live_irradiance_gather"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&gather.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(FACE / 8, FACE / 8, 1);
    }

    /// Records lighting this frame's share of the probes into `probes`, once a frame. `layouts` and `groups` are
    /// the scene's, the shadows' and the irradiance's, as the deferred lighting pass has them.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_light(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        layouts: [&wgpu::BindGroupLayout; 3],
        [scene, shadow, irradiance]: [&wgpu::BindGroup; 3],
        probes: &wgpu::Buffer,
    ) {
        if std::mem::replace(&mut self.done, true) || self.volumes.is_empty() {
            return;
        }
        // Each pass is one volume's, over its own surfaces.
        let mut rows: Vec<Row> = Vec::new();
        let mut passes: Vec<(usize, usize)> = Vec::new();
        for (at, live) in self.volumes.iter_mut().enumerate() {
            let chosen = live.rows_to_light();
            for some in chosen.chunks(ROWS) {
                passes.push((at, some.len()));
                rows.extend_from_slice(some);
                rows.resize(passes.len() * ROWS, bytemuck::Zeroable::zeroed());
            }
        }
        if passes.is_empty() {
            return;
        }
        let light = self
            .light
            .get_or_insert_with(|| Light::new(device, layouts));
        if light.room < passes.len() {
            light.rows = Light::rows(device, passes.len());
            light.room = passes.len();
            for live in &mut self.volumes {
                live.group = None;
            }
        }
        queue.write_buffer(&light.rows, 0, bytemuck::cast_slice(&rows));
        let project = light.project_group(device, probes);
        for (n, &(at, count)) in passes.iter().enumerate() {
            let offset = (n * ROWS * std::mem::size_of::<Row>()) as u32;
            let live = &mut self.volumes[at];
            let group = live.group.get_or_insert_with(|| {
                light.surfaces_group(device, &live.surfaces, &self.sun, &self.sun_uniform)
            });
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("live_irradiance_light"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &light.atlas,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&light.pipeline);
                pass.set_scissor_rect(0, 0, TEXELS, count as u32);
                pass.set_bind_group(0, scene, &[]);
                pass.set_bind_group(1, shadow, &[]);
                pass.set_bind_group(2, &*group, &[offset]);
                pass.set_bind_group(3, irradiance, &[]);
                pass.draw(0..3, 0..1);
            }
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("live_irradiance_project"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&light.project);
            pass.set_bind_group(0, &project, &[offset]);
            pass.dispatch_workgroups(count as u32, 1, 1);
        }
    }
}

impl Live {
    /// The probes to light this frame: those just drawn, then the next of the round; of a volume just filled,
    /// every one, a few times over.
    fn rows_to_light(&mut self) -> Vec<Row> {
        let count = self.drawn.len();
        let mut chosen: Vec<(usize, f32)> = Vec::new();
        let first = !std::mem::replace(&mut self.filled, true);
        if first {
            for _ in 0..FIRST_BOUNCES {
                chosen.extend((0..count).map(|slot| (slot, 1.0)));
                // (each bounce in passes of its own)
                chosen.resize(chosen.len().next_multiple_of(ROWS), (usize::MAX, 0.0));
            }
            self.lit.fill(true);
        } else {
            for slot in 0..count {
                if self.drawn[slot].is_some() && !self.lit[slot] {
                    self.lit[slot] = true;
                    chosen.push((slot, 1.0));
                }
            }
            for _ in 0..count.min((count / ROUND).max(LEAST)) {
                let slot = self.turn % count;
                self.turn = slot + 1;
                if self.drawn[slot].is_some() {
                    // Half way to the new light at each turn: it comes in steps of a turn, and a whole one shows.
                    chosen.push((slot, 0.5));
                }
            }
        }
        let ambient = self.volume.ambient.extend(0.0).to_array();
        chosen
            .into_iter()
            .map(|(slot, taken)| {
                if slot == usize::MAX {
                    // No probe: the last one again, taking nothing.
                    let place = self.place(self.cell_of(0));
                    return Row {
                        place: place.extend(0.0).to_array(),
                        probe: [self.first as f32, 0.0, 0.0, 0.0],
                        ambient,
                        spare: [0.0; 4],
                    };
                }
                let place = self.place(self.cell_of(slot));
                Row {
                    place: place.extend(slot as f32).to_array(),
                    probe: [(self.first + slot) as f32, taken, 0.0, 0.0],
                    ambient,
                    spare: [0.0; 4],
                }
            })
            .collect()
    }
}

fn depth_target(device: &wgpu::Device, label: &str, size: u32) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn texture_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    sample_type: wgpu::TextureSampleType,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            multisampled: false,
            view_dimension: wgpu::TextureViewDimension::D2,
            sample_type,
        },
        count: None,
    }
}

fn buffer_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    ty: wgpu::BufferBindingType,
    dynamic: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: dynamic,
            min_binding_size: None,
        },
        count: None,
    }
}

const READ: wgpu::BufferBindingType = wgpu::BufferBindingType::Storage { read_only: true };
const WRITE: wgpu::BufferBindingType = wgpu::BufferBindingType::Storage { read_only: false };
const PLAIN: wgpu::TextureSampleType = wgpu::TextureSampleType::Float { filterable: false };

fn compute(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    entry: &str,
) -> wgpu::ComputePipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("live_gather"),
        source: wgpu::ShaderSource::Wgsl(include_str!("shaders/live_gather.wgsl").into()),
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(entry),
        layout: Some(
            &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(entry),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            }),
        ),
        module: &module,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    })
}

impl Gather {
    fn new(device: &wgpu::Device) -> Self {
        let stage = wgpu::ShaderStages::COMPUTE;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("live_irradiance_gather"),
            entries: &[
                texture_entry(0, stage, PLAIN),
                texture_entry(1, stage, PLAIN),
                texture_entry(2, stage, PLAIN),
                texture_entry(3, stage, PLAIN),
                texture_entry(4, stage, PLAIN),
                texture_entry(5, stage, wgpu::TextureSampleType::Depth),
                texture_entry(6, stage, wgpu::TextureSampleType::Depth),
                buffer_entry(7, stage, WRITE, false),
                buffer_entry(8, stage, wgpu::BufferBindingType::Uniform, false),
            ],
        });
        Self {
            pipeline: compute(device, &layout, "cs_gather"),
            layout,
            jobs: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("live_irradiance_jobs"),
                size: JOBS * JOB,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        }
    }
}

impl Light {
    fn rows(device: &wgpu::Device, passes: usize) -> wgpu::Buffer {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("live_irradiance_rows"),
            contents: &vec![0u8; passes * ROWS * std::mem::size_of::<Row>()],
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        })
    }

    fn new(
        device: &wgpu::Device,
        [scene, shadow, irradiance]: [&wgpu::BindGroupLayout; 3],
    ) -> Self {
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("live_irradiance_light"),
            entries: &[
                buffer_entry(0, fragment, READ, false),
                buffer_entry(1, fragment, READ, true),
                texture_entry(2, fragment, wgpu::TextureSampleType::Depth),
                buffer_entry(3, fragment, wgpu::BufferBindingType::Uniform, false),
            ],
        });
        let stage = wgpu::ShaderStages::COMPUTE;
        let project_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("live_irradiance_project"),
            entries: &[
                texture_entry(9, stage, PLAIN),
                buffer_entry(10, stage, READ, true),
                buffer_entry(11, stage, WRITE, false),
            ],
        });
        let shader = crate::pipeline::shaders::load_shader_composed_with(
            device,
            "demo/assets/shaders/live_light.wgsl",
            include_str!("shaders/live_light.wgsl"),
            "Live Irradiance Light",
            &[(
                "REFLECTION_GROUP",
                naga_oil::compose::ShaderDefValue::UInt(3),
            )],
        );
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("live_irradiance_light"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("live_irradiance_light"),
                    bind_group_layouts: &[
                        Some(scene),
                        Some(shadow),
                        Some(&layout),
                        Some(irradiance),
                    ],
                    immediate_size: 0,
                }),
            ),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(LIT.into())],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("live_irradiance_lit"),
            size: wgpu::Extent3d {
                width: TEXELS,
                height: ROWS as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: LIT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        Self {
            pipeline,
            layout,
            project: compute(device, &project_layout, "cs_project"),
            project_layout,
            atlas: atlas.create_view(&wgpu::TextureViewDescriptor::default()),
            rows: Self::rows(device, 1),
            room: 1,
        }
    }

    /// A pass's rows, at a dynamic offset.
    fn rows_binding(&self) -> wgpu::BindingResource<'_> {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &self.rows,
            offset: 0,
            size: wgpu::BufferSize::new((ROWS * std::mem::size_of::<Row>()) as u64),
        })
    }

    fn surfaces_group(
        &self,
        device: &wgpu::Device,
        surfaces: &wgpu::Buffer,
        sun: &wgpu::TextureView,
        uniform: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("live_irradiance_light"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: surfaces.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.rows_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(sun),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: uniform.as_entire_binding(),
                },
            ],
        })
    }

    fn project_group(&self, device: &wgpu::Device, probes: &wgpu::Buffer) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("live_irradiance_project"),
            layout: &self.project_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(&self.atlas),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: self.rows_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: probes.as_entire_binding(),
                },
            ],
        })
    }
}
