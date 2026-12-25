//! An atmosphere's clouds, with height to them: a layer of cumulus marched through once per direction
//! into a cube, which every pass that shows the sky or reflects it reads.
//!
//! [`Sky::with_clouds`](crate::frame_uniforms::Sky::with_clouds) drew them flat, a noise worked out at
//! every pixel of the sky and again at every pixel that mirrored it: nearly two milliseconds of
//! Karayel's 1080p frame for a picture with no underside and no shadow. A cloud a kilometre and a
//! half up looks the same from anywhere a frame can reach, and changes slowly. So the march is done
//! for a 128th of the sky's directions a frame (one block of texels of every sixteen by eight,
//! `clouds.wgsl`), and a frame's cost does not grow with its size, nor with how often it looks at the
//! sky.
//!
//! There are two cubes: one is shown while the next is drawn, all of it from one moment, and then fades
//! in. Between, the shaders move what is shown by how far the eye and the clouds have gone since
//! (`clouds_over` in `common.wgsl`). Where the sky jumps — the first frame, a cut, a sun or a cover set
//! anew — all of it is drawn at once.
//!
//! No sky is seen in a cube's downward face. It holds how much of the sun comes through the clouds
//! to the ground, over one tile of them ([`TILE`]) in the clouds' own coordinates: surfaces, water
//! and the lit air multiply their sun by it (`cloud_shadow` in `common.wgsl`). Both ride on group 0's
//! environment slot, which the desktop's shaders did not read: no pass has a texture more.
//!
//! Desktop only: the forward-only path has its environment in that slot, and draws the clouds flat into it.

use bytemuck::{Pod, Zeroable};

use crate::frame_uniforms::SceneFrame;
use crate::gpu_types::SceneUniforms;

/// The cube's edge, texels: about two pixels of a 1080p frame to one.
const SIZE: u32 = 1024;
/// The tile the clouds repeat over, metres (`CLOUD_TILE` in `common.wgsl`).
const TILE: f64 = 24_000.0;
/// The height a cloud is taken to be at when the eye has moved under it, metres (`CLOUD_MIDDLE` in
/// `common.wgsl`).
pub(crate) const MIDDLE: f32 = 1800.0;
/// How far the shape noise reaches before it repeats, metres (`CLOUD_TILE / SHAPE_TILES`).
const SHAPE_PERIOD: f64 = 4_000.0;
/// How fast the clouds' shapes turn over, metres of their noise a second.
const TURNOVER: f64 = 0.9;
const SHAPE_SIZE: u32 = 128;
const WEATHER_SIZE: u32 = 512;
/// How many frames draw the whole sky once.
const SLICES: u32 = 128;
/// And how many it then fades in over.
const FADE: u32 = 32;

/// `CloudInputs` in `clouds.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct CloudInputs {
    eye: [f32; 4],
    sun: [f32; 4],
    tint: [f32; 4],
    drift: [f32; 4],
    params: [u32; 4],
}

impl CloudInputs {
    /// What `frame`'s clouds are drawn from; `None` with no clouds in its sky.
    fn of(frame: &SceneFrame) -> Option<Self> {
        let sky = frame.environment.sky?;
        let (haze, clouds) = sky.clouds_over_air()?;
        let (drift, turned) = clouds.drifted(f64::from(frame.elapsed_time));
        let eye = frame.camera.position;
        let sun = frame.sun.direction;
        Some(Self {
            eye: [eye.x, eye.y, eye.z, clouds.cover],
            sun: [sun.x, sun.y, sun.z, f32::from(u8::from(frame.sun.present))],
            tint: [sky.zenith[0], sky.zenith[1], sky.zenith[2], haze],
            drift: [drift[0], drift[1], clouds.shadow, turned],
            params: [SIZE, 0, 0, 0],
        })
    }

    /// Whether the sky drawn from `before` is another sky than this one's, not a moment of the same:
    /// drawing it a sixteenth at a time would show both at once.
    fn jumped(&self, before: &Self) -> bool {
        let apart = |a: &[f32], b: &[f32]| {
            a.iter()
                .zip(b)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max)
        };
        // (The drift wraps round its tile: across the wrap it is where it was.)
        let drifted = |i: usize| {
            let d = (self.drift[i] - before.drift[i]).abs();
            d.min(TILE as f32 - d)
        };
        apart(&self.eye[..3], &before.eye[..3]) > 120.0
            || (self.eye[3] - before.eye[3]).abs() > 0.02
            || apart(&self.sun, &before.sun) > 0.02
            || apart(&self.tint, &before.tint) > 0.05
            || drifted(0).max(drifted(1)) > 120.0
            || (self.drift[2] - before.drift[2]).abs() > 0.05
    }
}

/// `clouds`' drift and turnover, for the sky and for the scene block.
impl crate::frame_uniforms::Clouds {
    /// How far they have gone at `elapsed` seconds, metres along X and Z within a tile, and how far
    /// their shapes have turned over.
    fn drifted(&self, elapsed: f64) -> ([f32; 2], f32) {
        let gone = f64::from(self.speed) * elapsed;
        let heading = f64::from(self.heading);
        (
            [
                (heading.cos() * gone).rem_euclid(TILE) as f32,
                (heading.sin() * gone).rem_euclid(TILE) as f32,
            ],
            (TURNOVER * elapsed).rem_euclid(SHAPE_PERIOD) as f32,
        )
    }
}

struct Built {
    view: wgpu::TextureView,
    inputs: wgpu::Buffer,
    pipeline: wgpu::ComputePipeline,
    group: wgpu::BindGroup,
}

/// One of the two cubes, as it was drawn.
#[derive(Clone, Copy, Debug)]
struct Drawn {
    inputs: CloudInputs,
    /// Where the eye was over the clouds, metres ([`eye_over`]).
    over: [f64; 2],
}

impl Drawn {
    fn of(frame: &SceneFrame) -> Option<Self> {
        Some(Self {
            inputs: CloudInputs::of(frame)?,
            over: eye_over(frame)?,
        })
    }
}

/// Where `frame`'s eye is over its sky's clouds, metres along X and Z: its place less how far they have
/// drifted, not wrapped round their tile. `None` with no clouds.
pub fn eye_over(frame: &SceneFrame) -> Option<[f64; 2]> {
    let (_, clouds) = frame.environment.sky?.clouds_over_air()?;
    let gone = f64::from(clouds.speed) * f64::from(frame.elapsed_time);
    let heading = f64::from(clouds.heading);
    let eye = frame.camera.position;
    Some([
        f64::from(eye.x) - heading.cos() * gone,
        f64::from(eye.z) - heading.sin() * gone,
    ])
}

/// The clouds' cubes and what draws them. See the [module docs](self).
#[derive(Default)]
pub struct CloudDome {
    /// Made the first time a sky has clouds: a hundred megabytes, which no other scene pays.
    built: Option<Built>,
    /// The two cubes; `None`: not drawn.
    cubes: [Option<Drawn>; 2],
    /// Which one is shown. The other is being drawn, or taking over from it.
    shown: usize,
    /// Frames into drawing the other ([`SLICES`]) and fading to it ([`FADE`]).
    step: u32,
    /// The last frame's sky, which this one's has jumped from or not.
    last: Option<CloudInputs>,
    /// Whether this frame has drawn its share.
    fresh: bool,
}

impl CloudDome {
    /// The cubes, once there are some: group 0's environment slot on the desktop.
    pub(crate) fn view(&self) -> Option<&wgpu::TextureView> {
        self.built.as_ref().map(|b| &b.view)
    }

    /// Starts a frame: the first of its views to come draws the frame's share of the sky.
    pub fn begin_frame(&mut self) {
        self.fresh = false;
    }

    /// What this frame draws, moved on by one: which cube, from what, and which slice of it (`None`:
    /// all). Nothing while one cube fades to the other.
    fn advance(&mut self, now: Drawn) -> Option<(usize, CloudInputs, Option<u32>)> {
        let jumped = self.last.is_none_or(|last| now.inputs.jumped(&last));
        self.last = Some(now.inputs);
        if jumped || self.cubes[self.shown].is_none() {
            self.cubes = [Some(now), None];
            (self.shown, self.step) = (0, 0);
            return Some((0, now.inputs, None));
        }
        let next = 1 - self.shown;
        if self.step == 0 {
            // (All its slices are drawn from here: what is shown is one moment's sky.)
            self.cubes[next] = Some(now);
        }
        let slice = self.step;
        self.step += 1;
        if slice < SLICES {
            return self.cubes[next].map(|cube| (next, cube.inputs, Some(slice)));
        }
        if self.step == SLICES + FADE {
            (self.shown, self.step) = (next, 0);
        }
        None
    }

    /// Draws this frame's share of `frame`'s clouds, if it has some and no view before drew it. True
    /// when the cubes were made for it: group 0 is to be built again.
    pub(crate) fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        frame: &SceneFrame,
    ) -> bool {
        if cfg!(gizmo_forward_only) || self.fresh {
            return false;
        }
        let Some(now) = Drawn::of(frame) else {
            self.cubes = [None; 2];
            self.last = None;
            return false;
        };
        self.fresh = true;
        let made = self.built.is_none();
        let work = self.advance(now);
        let built = self
            .built
            .get_or_insert_with(|| Built::new(device, encoder));
        let Some((cube, mut inputs, slice)) = work else {
            return made;
        };
        inputs.params = [
            SIZE,
            slice.unwrap_or(0),
            u32::from(slice.is_none()),
            cube as u32,
        ];
        queue.write_buffer(&built.inputs, 0, bytemuck::bytes_of(&inputs));
        let blocks = SIZE / 8;
        let (across, down) = if slice.is_none() {
            (blocks, blocks)
        } else {
            (blocks / 16, blocks / 8)
        };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("clouds"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&built.pipeline);
        pass.set_bind_group(0, &built.group, &[]);
        pass.dispatch_workgroups(across, down, 6);
        made
    }

    /// Tells the shaders, in `uniforms`, which cube `frame`'s clouds are in and how far they and the eye
    /// have gone since it was drawn. With none drawn they are left to be worked out flat.
    pub fn mark(&self, uniforms: &mut SceneUniforms, frame: &SceneFrame) {
        let (Some(shown), Some(now)) = (self.cubes[self.shown], Drawn::of(frame)) else {
            return;
        };
        let since = |cube: Drawn| {
            [
                (now.over[0] - cube.over[0]) as f32,
                (now.over[1] - cube.over[1]) as f32,
            ]
        };
        let next = self.cubes[1 - self.shown].map_or([0.0; 2], since);
        let shown = since(shown);
        uniforms.cloud_moved = [shown[0], shown[1], next[0], next[1]];
        uniforms.cloud_state = [
            now.inputs.drift[0] / TILE as f32,
            now.inputs.drift[1] / TILE as f32,
            self.step.saturating_sub(SLICES) as f32 / FADE as f32,
            (self.shown + 1) as f32,
        ];
        // (Under 0: `clouded_sky` leaves them to the cubes.)
        uniforms.sky_horizon[2] = -1.0;
    }
}

impl Built {
    fn new(device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) -> Self {
        let module = crate::pipeline::load_shader_composed(
            device,
            "demo/assets/shaders/clouds.wgsl",
            include_str!("shaders/clouds.wgsl"),
            "clouds",
        );
        let texture = |label, size: [u32; 3], dimension, format| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: size[2],
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension,
                format,
                usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let (flat, deep) = (wgpu::TextureDimension::D2, wgpu::TextureDimension::D3);
        let cube = texture(
            "cloud cube",
            [SIZE, SIZE, 12],
            flat,
            wgpu::TextureFormat::Rgba16Float,
        );
        let noise = wgpu::TextureFormat::Rgba8Unorm;
        let shape = texture("cloud shapes", [SHAPE_SIZE; 3], deep, noise);
        let weather = texture(
            "cloud weather",
            [WEATHER_SIZE, WEATHER_SIZE, 1],
            flat,
            noise,
        );
        let view = |t: &wgpu::Texture, dimension| {
            t.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(dimension),
                ..Default::default()
            })
        };
        let layers = view(&cube, wgpu::TextureViewDimension::D2Array);
        let shape = view(&shape, wgpu::TextureViewDimension::D3);
        let weather = view(&weather, wgpu::TextureViewDimension::D2);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cloud noise"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let inputs = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cloud inputs"),
            size: std::mem::size_of::<CloudInputs>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let pipeline = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        // The noises, once, ahead of the first sky in the same commands.
        for (entry, binding, out, groups) in [
            ("shape", 0, &shape, [SHAPE_SIZE.div_ceil(4); 3]),
            (
                "weather",
                1,
                &weather,
                [WEATHER_SIZE.div_ceil(8), WEATHER_SIZE.div_ceil(8), 1],
            ),
        ] {
            let make = pipeline(entry);
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(entry),
                layout: &make.get_bind_group_layout(1),
                entries: &[wgpu::BindGroupEntry {
                    binding,
                    resource: wgpu::BindingResource::TextureView(out),
                }],
            });
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(entry),
                timestamp_writes: None,
            });
            pass.set_pipeline(&make);
            pass.set_bind_group(1, &group, &[]);
            pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
        }
        let dome = pipeline("dome");
        let resources = [
            inputs.as_entire_binding(),
            wgpu::BindingResource::TextureView(&layers),
            wgpu::BindingResource::TextureView(&shape),
            wgpu::BindingResource::TextureView(&weather),
            wgpu::BindingResource::Sampler(&sampler),
        ];
        let entries: Vec<_> = (0u32..)
            .zip(resources)
            .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
            .collect();
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("clouds"),
            layout: &dome.get_bind_group_layout(0),
            entries: &entries,
        });
        Self {
            view: view(&cube, wgpu::TextureViewDimension::CubeArray),
            inputs,
            pipeline: dome,
            group,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame_uniforms::{Clouds, EnvironmentFrame, Sky};

    fn under(sky: Sky, elapsed_time: f32) -> SceneFrame {
        SceneFrame {
            environment: EnvironmentFrame {
                sky: Some(sky),
                ..Default::default()
            },
            elapsed_time,
            ..Default::default()
        }
    }

    /// Only an atmosphere with clouds draws any, and a sky is drawn whole when it is another sky, not
    /// when it is the same one a moment on — over the edge of the drift's tile too.
    #[test]
    fn a_sky_is_drawn_whole_only_when_it_jumps() {
        let air = Sky::atmosphere(3.0, [0.02; 3]);
        assert!(CloudInputs::of(&under(air, 0.0)).is_none());
        assert!(CloudInputs::of(&under(air.with_clouds(Clouds::new(0.0)), 0.0)).is_none());
        let hand_set = Sky::uniform([0.2; 3]).with_clouds(Clouds::new(0.5));
        assert!(CloudInputs::of(&under(hand_set, 0.0)).is_none());

        let clouded = |cover: f32, at: f32| {
            let clouds = Clouds::new(cover).drifting(0.0, 10.0);
            CloudInputs::of(&under(air.with_clouds(clouds), at)).expect("clouds")
        };
        let now = clouded(0.5, 100.0);
        assert!(!clouded(0.5, 100.1).jumped(&now), "a moment on");
        assert!(clouded(0.8, 100.0).jumped(&now), "another cover");
        assert!(clouded(0.5, 900.0).jumped(&now), "a quarter of an hour on");
        let (before, after) = (clouded(0.5, 2399.9), clouded(0.5, 2400.1));
        assert!(before.drift[0] > 23_990.0 && after.drift[0] < 10.0);
        assert!(!after.jumped(&before), "round the tile's edge");
    }

    /// Until a cube has been drawn the shaders are told of none, and work the clouds out flat.
    #[test]
    fn a_scene_is_not_told_of_a_cube_that_is_not_drawn() {
        let frame = under(
            Sky::atmosphere(3.0, [0.02; 3]).with_clouds(Clouds::new(0.5).drifting(0.0, 10.0)),
            60.0,
        );
        let flat = SceneUniforms::new(&frame);
        let mut told = SceneUniforms::new(&frame);
        let mut dome = CloudDome::default();
        dome.mark(&mut told, &frame);
        assert_eq!(told.cloud_state, [0.0; 4]);
        assert_eq!(told.sky_horizon, flat.sky_horizon);
        dome.advance(Drawn::of(&frame).expect("clouds"));
        dome.mark(&mut told, &frame);
        assert_eq!(told.cloud_state[3], 1.0);
        assert!(told.sky_horizon[2] < 0.0 && (told.cloud_state[0] - 0.025).abs() < 1e-6);
    }

    /// The first sky is drawn whole. After it every slice of the other cube is drawn once from one
    /// moment, it fades in without a step, and the cubes change places.
    #[test]
    fn the_cubes_take_turns() {
        let sky = Sky::atmosphere(3.0, [0.02; 3]).with_clouds(Clouds::new(0.5).drifting(0.0, 10.0));
        let mut dome = CloudDome::default();
        let mut at = |i: u32| {
            let frame = under(sky, i as f32 / 60.0);
            let work = dome.advance(Drawn::of(&frame).expect("clouds"));
            let mut told = SceneUniforms::new(&frame);
            dome.mark(&mut told, &frame);
            (work, told)
        };
        assert!(matches!(at(0).0, Some((0, _, None))));
        let mut fade = 0.0;
        for i in 0..SLICES + FADE {
            let (work, told) = at(i + 1);
            if i < SLICES {
                let (cube, inputs, slice) = work.expect("a slice");
                assert_eq!((cube, slice), (1, Some(i)));
                assert!((inputs.drift[0] - 10.0 / 60.0).abs() < 1e-4, "one moment");
                assert_eq!(told.cloud_state[2..], [0.0, 1.0]);
            } else {
                assert!(work.is_none());
                let shown = if told.cloud_state[3] == 2.0 {
                    1.0
                } else {
                    told.cloud_state[2]
                };
                assert!(shown > fade && shown - fade < 1.5 / FADE as f32);
                fade = shown;
            }
        }
        assert_eq!(fade, 1.0);
        let (work, told) = at(SLICES + FADE + 1);
        assert!(matches!(work, Some((0, _, Some(0)))));
        // The clouds went on to +X, so the eye went to −X over them.
        let gone = (SLICES + FADE) as f32 / 60.0 * 10.0;
        assert!((told.cloud_moved[0] + gone).abs() < 1e-2, "{gone}");
    }
}
