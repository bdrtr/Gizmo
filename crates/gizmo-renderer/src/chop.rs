//! The sea's short waves: a wind sea's spectrum, summed by a Fourier transform every frame.
//!
//! A [`Sea`](gizmo_math::Sea) is up to sixteen waves, which is enough of them for what floats: they
//! are what a hull rides, and the CPU and the GPU agree about each. It is not enough for the eye. Under
//! them the water shader drew eight trains of sines, and eight trains cross in a weave: seen low over
//! the water Karayel's sea was cloth. A real sea has every length at once, each about as steep as the
//! next, running every way about the wind.
//!
//! So the waves under nine metres or so are thousands, drawn into three tiles of 256 × 256 of
//! different sizes ([`TILES`]), whose repeats never line up. They lean the surface and do not move
//! it: nothing that floats need know of them. A tile's mips keep the average of the slope's square,
//! which says how rough the waves a pixel cannot show leave it: a far sea glitters as the near one
//! does.
//!
//! Desktop only, and only once a game has set its water (`Renderer::set_water`): the forward-only
//! path keeps the eight trains.

use bytemuck::{Pod, Zeroable};
use gizmo_math::Vec2;

/// The tiles' edges, metres (`CHOP_TILES` in `water.wgsl`): no two in a simple ratio.
const TILES: [f32; 3] = [61.0, 17.3, 4.9];
/// The wave numbers (radians a metre) their waves lie between.
const BANDS: [f32; 4] = [0.6, 3.0, 12.0, 100.0];
/// Every wave comes round in this long, seconds (`PERIOD` in `chop.wgsl`): the clock is wrapped to it,
/// so that an hour into a game the waves are as smooth as at its start.
const PERIOD: f64 = 512.0;
const SIZE: u32 = 256;
const LAYERS: u32 = TILES.len() as u32;

/// `ChopInputs` in `chop.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct ChopInputs {
    wind: [f32; 4],
    tiles: [f32; 4],
    bands: [f32; 4],
}

struct Built {
    texture: wgpu::Texture,
    inputs: wgpu::Buffer,
    rows: wgpu::ComputePipeline,
    columns: wgpu::ComputePipeline,
    mips: wgpu::ComputePipeline,
    rows_group: wgpu::BindGroup,
    columns_group: wgpu::BindGroup,
    mip_groups: Vec<wgpu::BindGroup>,
}

/// The short waves' tiles and what draws them. See the [module docs](self).
pub(crate) struct Chop {
    pub(crate) layout: wgpu::BindGroupLayout,
    /// The water pipelines' group 5: the tiles, or a still texel until they are drawn.
    pub(crate) group: wgpu::BindGroup,
    sampler: wgpu::Sampler,
    built: Option<Built>,
    drawn: Option<ChopInputs>,
}

fn group_of(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("sea chop"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

fn tiles(device: &wgpu::Device, size: u32, mips: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sea chop"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: LAYERS,
        },
        mip_level_count: mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        // (Copied from by the test.)
        usage: wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn array_view(texture: &wgpu::Texture, mip: Option<u32>) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        base_mip_level: mip.unwrap_or(0),
        mip_level_count: mip.map(|_| 1),
        ..Default::default()
    })
}

impl Chop {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sea chop"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            // (A sea is seen aslant: without it the far half of one is all roughness.)
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let layout = crate::pipeline::layouts::chop_layout(device);
        let still = array_view(&tiles(device, 1, 1), None);
        Self {
            group: group_of(device, &layout, &still, &sampler),
            layout,
            sampler,
            built: None,
            drawn: None,
        }
    }

    /// Draws the waves as a `wind` has them at `elapsed` seconds, unless they are drawn already.
    pub(crate) fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        wind: Vec2,
        elapsed: f32,
    ) {
        let time = f64::from(elapsed).rem_euclid(PERIOD) as f32;
        let inputs = ChopInputs {
            wind: [wind.x, wind.y, time, 0.0],
            tiles: [TILES[0], TILES[1], TILES[2], 0.0],
            bands: BANDS,
        };
        if self.drawn == Some(inputs) {
            return;
        }
        self.drawn = Some(inputs);
        let built = self.built.get_or_insert_with(|| {
            let built = Built::new(device);
            let view = array_view(&built.texture, None);
            self.group = group_of(device, &self.layout, &view, &self.sampler);
            built
        });
        queue.write_buffer(&built.inputs, 0, bytemuck::bytes_of(&inputs));
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("sea chop"),
            timestamp_writes: None,
        });
        for (pipeline, group) in [
            (&built.rows, &built.rows_group),
            (&built.columns, &built.columns_group),
        ] {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(SIZE, LAYERS, 1);
        }
        pass.set_pipeline(&built.mips);
        for (mip, group) in (1u32..).zip(&built.mip_groups) {
            let across = (SIZE >> mip).div_ceil(8);
            pass.set_bind_group(1, group, &[]);
            pass.dispatch_workgroups(across, across, LAYERS);
        }
    }
}

impl Built {
    fn new(device: &wgpu::Device) -> Self {
        let module = crate::pipeline::load_shader_composed(
            device,
            "demo/assets/shaders/chop.wgsl",
            include_str!("shaders/chop.wgsl"),
            "chop",
        );
        let levels = SIZE.ilog2() + 1;
        let texture = tiles(device, SIZE, levels);
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let inputs = buffer(
            "sea chop inputs",
            std::mem::size_of::<ChopInputs>() as u64,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let half_way = buffer(
            "sea chop half way",
            u64::from(SIZE * SIZE * LAYERS) * 16,
            wgpu::BufferUsages::STORAGE,
        );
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
        let group = |pipeline: &wgpu::ComputePipeline,
                     index,
                     resources: &[(u32, wgpu::BindingResource)]| {
            let entries: Vec<_> = resources
                .iter()
                .map(|(binding, resource)| wgpu::BindGroupEntry {
                    binding: *binding,
                    resource: resource.clone(),
                })
                .collect();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sea chop"),
                layout: &pipeline.get_bind_group_layout(index),
                entries: &entries,
            })
        };
        let (rows, columns, mips) = (pipeline("rows"), pipeline("columns"), pipeline("mips"));
        let level: Vec<_> = (0..levels).map(|m| array_view(&texture, Some(m))).collect();
        let rows_group = group(
            &rows,
            0,
            &[
                (0, inputs.as_entire_binding()),
                (1, half_way.as_entire_binding()),
            ],
        );
        let columns_group = group(
            &columns,
            0,
            &[
                (1, half_way.as_entire_binding()),
                (2, wgpu::BindingResource::TextureView(&level[0])),
            ],
        );
        let mip_groups = level
            .windows(2)
            .map(|pair| {
                group(
                    &mips,
                    1,
                    &[
                        (0, wgpu::BindingResource::TextureView(&pair[0])),
                        (1, wgpu::BindingResource::TextureView(&pair[1])),
                    ],
                )
            })
            .collect();
        Self {
            texture,
            inputs,
            rows,
            columns,
            mips,
            rows_group,
            columns_group,
            mip_groups,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn half(bits: u16) -> f64 {
        let sign = if bits >> 15 == 1 { -1.0 } else { 1.0 };
        let (exponent, rest) = (i32::from(bits >> 10 & 31), f64::from(bits & 1023) / 1024.0);
        sign * if exponent == 0 {
            rest * 2f64.powi(-14)
        } else {
            (1.0 + rest) * 2f64.powi(exponent - 15)
        }
    }

    /// One mip of one tile, a row after another.
    fn read(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        chop: &Chop,
        tile: u32,
        mip: u32,
    ) -> Vec<[f64; 4]> {
        let size = SIZE >> mip;
        let stride = (size * 8).next_multiple_of(256);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("chop read back"),
            size: u64::from(stride * size),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &chop.built.as_ref().expect("drawn").texture,
                mip_level: mip,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: tile,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, |r| r.expect("mapped"));
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("polled");
        let bytes: Vec<u8> = buffer
            .slice(..)
            .get_mapped_range()
            .expect("mapped")
            .to_vec();
        (0..size * size)
            .map(|i| {
                let at = ((i / size) * stride + (i % size) * 8) as usize;
                std::array::from_fn(|c| {
                    half(u16::from_le_bytes([
                        bytes[at + c * 2],
                        bytes[at + c * 2 + 1],
                    ]))
                })
            })
            .collect()
    }

    /// **The tiles hold the sea they are told to.** Each tile's slopes are spread as its band of the
    /// spectrum says, about nothing; its last mip is the average of its first; and the waves run down
    /// the wind, whichever way that is.
    #[test]
    #[ignore = "requires a GPU adapter"]
    fn the_short_waves_are_as_steep_as_a_wind_sea_s_and_run_down_the_wind() {
        let _gpu = crate::test_gpu::gpu_lock();
        let Some((device, queue)) = pollster::block_on(crate::test_gpu::headless_device()) else {
            eprintln!("skipping: no usable GPU adapter");
            return;
        };
        let mut chop = Chop::new(&device);
        let mut draw = |wind: Vec2, at: f32| {
            let mut encoder = device.create_command_encoder(&Default::default());
            chop.update(&device, &queue, &mut encoder, wind, at);
            queue.submit(Some(encoder.finish()));
            (0..LAYERS)
                .map(|t| {
                    let last = read(&device, &queue, &chop, t, SIZE.ilog2())[0];
                    (read(&device, &queue, &chop, t, 0), last)
                })
                .collect::<Vec<_>>()
        };
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        for wind in [Vec2::X, Vec2::new(-0.6, 0.8)] {
            let (then, now) = (draw(wind, 40.0), draw(wind, 40.01));
            for (t, ((before, last), (after, _))) in then.iter().zip(&now).enumerate() {
                // What the band's modes add up to: `SATURATION / k²` for each, over the directions.
                let dk = std::f64::consts::TAU / f64::from(TILES[t]);
                let mut told = 0.0;
                for x in -128i32..128 {
                    for z in -128i32..128 {
                        let k = f64::from(x * x + z * z).sqrt() * dk;
                        if k >= f64::from(BANDS[t]) && k < f64::from(BANDS[t + 1]) {
                            let come = (k / f64::from(BANDS[0]) - 1.0).clamp(0.0, 1.0);
                            told += 0.0068 / std::f64::consts::TAU
                                * come
                                * come
                                * (3.0 - 2.0 * come)
                                * dk
                                * dk
                                / (k * k);
                        }
                    }
                }
                let slopes: Vec<f64> = before.iter().map(|p| p[2]).collect();
                let spread = mean(&slopes);
                assert!(
                    (spread / told - 1.0).abs() < 0.3,
                    "tile {t}: the slopes' variance is {spread}, the spectrum's {told}"
                );
                assert!(
                    (last[2] / spread - 1.0).abs() < 0.02,
                    "tile {t}: its last mip"
                );
                assert!(last[0].abs() + last[1].abs() < 0.02 * spread.sqrt());

                // A wave that runs down the wind falls, at a place, as it climbs down the wind.
                let size = SIZE as usize;
                let run: Vec<f64> = (0..size * size)
                    .map(|i| {
                        let (x, z) = (i % size, i / size);
                        let pull = |x: usize, z: usize| before[(z % size) * size + x % size][3];
                        let down_wind = f64::from(wind.x)
                            * (pull(x + 1, z) - pull(x + size - 1, z))
                            + f64::from(wind.y) * (pull(x, z + 1) - pull(x, z + size - 1));
                        (after[i][3] - before[i][3]) * down_wind
                    })
                    .collect();
                let size_of = mean(&run.iter().map(|r| r.abs()).collect::<Vec<_>>());
                assert!(
                    mean(&run) < -0.2 * size_of,
                    "tile {t}: the waves do not run down the wind {wind}"
                );
            }
        }
    }
}
