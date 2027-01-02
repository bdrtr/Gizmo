//! A material's textures held in a quarter of the memory: BC7, made on the GPU when they are loaded.
//!
//! An RGBA8 texture is four bytes a texel, and a game's textures are most of what it holds on the GPU —
//! in the game it was measured on, 941 MB of 1 413. Every desktop GPU reads BC7 directly, one byte a texel, filtered like
//! any other texture and faster for being smaller. [`BlockCompressor::compress`] takes a texture as it was
//! uploaded and mipmapped and gives one of the same levels in BC7; the first is then let go.
//!
//! Every block is written in BC7's mode 6 (`block_compress.wgsl`): a line through its sixteen colours, alpha
//! with them, sixteen steps along it. A block of two colours and what lies between them, which is most of any
//! picture, comes back within a step or two of 255; one of three unrelated hues does not, and only there is
//! it worse than the slow encoders, which try the modes that split a block.
//!
//! A normal map's two first channels are held each on its own instead (BC5, [`Texels::Normals`]): through a block
//! of stones' edges a single line comes back some degrees off, which a highlight shows.
//!
//! And where the GPU's memory is filling ([`GpuMemory`]), a texture loaded is held at a half or a quarter of its
//! size a side: what a card too small for a game had instead was the allocation that fails, which ends it.
//!
//! What stays as it was uploaded: a texture under [`FEWEST`] texels, which would save nothing; one whose sides
//! are not whole blocks; what a game writes while it runs; the texture pool's arrays; and everything on a
//! device without BC — a phone's, a browser's.

use crate::gpu_memory::GpuMemory;
use wgpu::util::DeviceExt;

/// What a texture's texels are, and so how they are best held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Texels {
    /// Colours, or data a channel each: BC7.
    Colours,
    /// A tangent-space normal map: its two first channels in BC5, the third worked out of them where it is
    /// read (`unpack_normal` in `material.wgsl`). Nothing but a material's normal slot can read it.
    Normals,
    /// To be read exactly as they are: not compressed.
    Exact,
}

/// Fewer texels than this (256²) are not worth compressing: 340 kB with their mips.
const FEWEST: u32 = 256 * 256;

/// A texture is not made smaller than this a side for want of memory.
const LEAST: u32 = 256;

/// Bytes of a block of either kind, four texels a side.
pub(crate) const BLOCK: u32 = 16;

/// What the shader is told of a level: `Params` in `block_compress.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    size: [u32; 2],
    row: u32,
    first: u32,
    srgb: u32,
    _pad: [u32; 3],
}

/// Makes textures of blocks of RGBA8 ones on a device that reads them. A clone is the same one.
#[derive(Clone)]
pub(crate) struct BlockCompressor {
    colours: wgpu::ComputePipeline,
    normals: wgpu::ComputePipeline,
    /// Where the levels that are not seen are kept, if the textures are held by those that are.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) levels: Option<crate::texture_levels::TextureLevels>,
}

impl BlockCompressor {
    /// `None` where the device does not read BC7.
    pub(crate) fn new(device: &wgpu::Device) -> Option<Self> {
        if !device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
        {
            return None;
        }
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("block_compress"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/block_compress.wgsl").into()),
        });
        let pipeline = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("block_compress"),
                layout: None,
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        Some(Self {
            colours: pipeline("main"),
            normals: pipeline("normals"),
            #[cfg(not(target_arch = "wasm32"))]
            levels: None,
        })
    }

    /// Whether a texture of this size is compressed.
    pub(crate) fn takes(width: u32, height: u32) -> bool {
        width.saturating_mul(height) >= FEWEST
            && width.is_multiple_of(4)
            && height.is_multiple_of(4)
    }

    /// `texture`, RGBA8 with every level written by the time `encoder` gets here, as a texture of blocks with the same
    /// levels and layers and colour space; `None` where it is better left as it is.
    pub(crate) fn compress(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        texels: Texels,
        label: &str,
    ) -> Option<wgpu::Texture> {
        use wgpu::TextureFormat as F;
        let (srgb, format, pipeline) = match (texture.format(), texels) {
            (F::Rgba8Unorm, Texels::Colours) => (0, F::Bc7RgbaUnorm, &self.colours),
            (F::Rgba8UnormSrgb, Texels::Colours) => (1, F::Bc7RgbaUnormSrgb, &self.colours),
            (F::Rgba8Unorm, Texels::Normals) => (0, F::Bc5RgUnorm, &self.normals),
            _ => return None,
        };
        let size = texture.size();
        if !Self::takes(size.width, size.height) {
            return None;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let kept = (self.levels.as_ref()).filter(|_| size.depth_or_array_layers == 1);
        #[cfg(target_arch = "wasm32")]
        let kept: Option<()> = None;
        // Where the GPU's memory is filling, the largest levels are left out: a softer picture, not none.
        let memory = GpuMemory::of(device).filter(|_| kept.is_none());
        let dropped = memory.map_or(0, |m| levels_to_drop(m, size.width, size.height));
        if dropped > 0 {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(
                    memory = ?memory,
                    "the GPU's memory is filling: textures loaded from here on are held smaller"
                );
            });
        }
        let size = wgpu::Extent3d {
            width: size.width >> dropped,
            height: size.height >> dropped,
            ..size
        };
        let mips = texture.mip_level_count() - dropped;
        // (A row of a copy is 256 bytes or a multiple: sixteen blocks.)
        let levels: Vec<Level> = (0..mips)
            .scan(0, |first, mip| {
                let (width, height) = ((size.width >> mip).max(1), (size.height >> mip).max(1));
                let (across, down) = (width.div_ceil(4), height.div_ceil(4));
                let row = across.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT / BLOCK);
                let level = Level {
                    mip,
                    size: [width, height],
                    blocks: [across, down],
                    row,
                    first: *first,
                };
                *first += row * down;
                Some(level)
            })
            .collect();
        let total: u32 = levels.iter().map(|l| l.row * l.blocks[1]).sum();
        let layout = pipeline.get_bind_group_layout(0);
        let blocks = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("block_compress"),
            size: u64::from(total) * u64::from(BLOCK),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let made = |encoder: &mut wgpu::CommandEncoder, layer: u32| {
            let groups: Vec<wgpu::BindGroup> = levels
                .iter()
                .map(|level| {
                    let from = (dropped + level.mip, layer);
                    self.level_group(device, &layout, texture, from, level, &blocks, srgb)
                })
                .collect();
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("block_compress"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            for (level, group) in levels.iter().zip(&groups) {
                pass.set_bind_group(0, group, &[]);
                let [across, down] = level.blocks;
                pass.dispatch_workgroups(across.div_ceil(8), down.div_ceil(8), 1);
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((kept, least)) = kept.and_then(|k| Some((k, k.least_of(&levels)?))) {
            let what = (format, label, label == crate::material_pack::ORM_LABEL);
            made(encoder, 0);
            return Some(kept.take(device, encoder, &blocks, (&levels, least), what));
        }
        let out = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size,
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for layer in 0..size.depth_or_array_layers {
            made(encoder, layer);
            for level in &levels {
                encoder.copy_buffer_to_texture(
                    wgpu::TexelCopyBufferInfo {
                        buffer: &blocks,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: u64::from(level.first) * u64::from(BLOCK),
                            bytes_per_row: Some(level.row * BLOCK),
                            rows_per_image: None,
                        },
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &out,
                        mip_level: level.mip,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: layer,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::Extent3d {
                        width: level.blocks[0] * 4,
                        height: level.blocks[1] * 4,
                        depth_or_array_layers: 1,
                    },
                );
            }
        }
        Some(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn level_group(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        texture: &wgpu::Texture,
        (mip, layer): (u32, u32),
        level: &Level,
        blocks: &wgpu::Buffer,
        srgb: u32,
    ) -> wgpu::BindGroup {
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_mip_level: mip,
            mip_level_count: Some(1),
            base_array_layer: layer,
            array_layer_count: Some(1),
            ..Default::default()
        });
        let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("block_compress_params"),
            contents: bytemuck::bytes_of(&Params {
                size: level.size,
                row: level.row,
                first: level.first,
                srgb,
                _pad: [0; 3],
            }),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("block_compress"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: blocks.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params.as_entire_binding(),
                },
            ],
        })
    }
}

/// How many of a `width` × `height` texture's largest levels to leave out, as much of `memory` taken as is: none
/// until half of it is, one until three quarters, then two. The quarter left is for what cannot be made
/// smaller: the frame's own targets, the meshes. Never below [`LEAST`] a side, nor out of whole blocks.
fn levels_to_drop(memory: GpuMemory, width: u32, height: u32) -> u32 {
    let share = memory.used as f64 / memory.budget.max(1) as f64;
    let wanted = match share {
        s if s < 0.5 => 0,
        s if s < 0.75 => 1,
        _ => 2,
    };
    let holds = |n: &u32| {
        let (w, h) = (width >> n, height >> n);
        w.min(h) >= LEAST && (w << n, h << n) == (width, height) && w % 4 == 0 && h % 4 == 0
    };
    (1..=wanted).rev().find(holds).unwrap_or(0)
}

/// One level of a texture being compressed.
#[derive(Clone, Copy)]
pub(crate) struct Level {
    pub mip: u32,
    /// In texels.
    pub size: [u32; 2],
    /// In blocks, the last ones partly outside the level.
    pub blocks: [u32; 2],
    /// Blocks from one row to the next in the buffer, and the level's first.
    pub row: u32,
    pub first: u32,
}

#[cfg(all(test, not(gizmo_forward_only)))]
pub(crate) mod tests {
    use super::*;
    use crate::asset::AssetManager;

    /// `view`'s level drawn into RGBA8 of its own colour space and read back: what a shader sees, as bytes.
    pub(crate) fn seen(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        mip: u32,
    ) -> Vec<u8> {
        let size = texture.size();
        let (width, height) = ((size.width >> mip).max(1), (size.height >> mip).max(1));
        let format = match texture.format().is_srgb() {
            true => wgpu::TextureFormat::Rgba8UnormSrgb,
            false => wgpu::TextureFormat::Rgba8Unorm,
        };
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(
                "@group(0) @binding(0) var t: texture_2d<f32>;
                @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                    return vec4<f32>(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
                }
                @fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
                    return textureLoad(t, vec2<i32>(p.xy), 0);
                }"
                .into(),
            ),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&texture.create_view(
                    &wgpu::TextureViewDescriptor {
                        base_mip_level: mip,
                        mip_level_count: Some(1),
                        ..Default::default()
                    },
                )),
            }],
        });
        let row = (width * 4).next_multiple_of(256);
        let back = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let view = target.create_view(&Default::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Default::default(),
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &back,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            target.size(),
        );
        queue.submit(Some(encoder.finish()));
        back.slice(..)
            .map_async(wgpu::MapMode::Read, |r| r.expect("mapped"));
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        let bytes = back.slice(..).get_mapped_range().expect("mapped");
        bytes
            .chunks(row as usize)
            .flat_map(|r| r[..width as usize * 4].to_vec())
            .collect()
    }

    /// How close two pictures are, in decibels: 40 is hard to tell apart, 48 is off by one everywhere.
    fn decibels(a: &[u8], b: &[u8]) -> f64 {
        let off: f64 = (a.iter().zip(b))
            .map(|(a, b)| f64::from(a.abs_diff(*b)).powi(2))
            .sum();
        10.0 * (255.0 * 255.0 * a.len() as f64 / off.max(1e-9)).log10()
    }

    /// How far the normals of two maps are apart, in degrees: on average, and the worst. The second's third
    /// channel is worked out as `unpack_normal` does.
    fn degrees(a: &[u8], b: &[u8]) -> (f32, f32) {
        let normal = |t: &[u8; 4]| {
            let of = |v: u8| f32::from(v) / 127.5 - 1.0;
            let (x, y) = (of(t[0]), of(t[1]));
            let z = match t[2] {
                0 => (1.0 - x * x - y * y).max(0.0).sqrt(),
                z => of(z),
            };
            gizmo_math::Vec3::new(x, y, z).normalize_or_zero()
        };
        let (mut sum, mut worst) = (0.0, 0.0f32);
        let pairs = a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0);
        for (a, b) in pairs {
            let apart = (normal(a) - normal(b)).length().min(2.0);
            let angle = (2.0 * (apart * 0.5).asin()).to_degrees();
            sum += angle;
            worst = worst.max(angle);
        }
        (sum / (a.len() / 4) as f32, worst)
    }

    /// `rgba` uploaded, mipmapped and compressed: each level as uploaded, and in blocks.
    fn both(
        rgba: &[u8],
        (width, height): (u32, u32),
        srgb: bool,
        texels: Texels,
    ) -> Option<Vec<(Vec<u8>, Vec<u8>)>> {
        let (device, queue) = pollster::block_on(crate::test_gpu::headless_native_device())?;
        let compressor = BlockCompressor::new(&device)?;
        let format = match srgb {
            true => wgpu::TextureFormat::Rgba8UnormSrgb,
            false => wgpu::TextureFormat::Rgba8Unorm,
        };
        let (view, mips) = AssetManager::upload_rgba_texture_for_tests(
            &device, &queue, rgba, width, height, format,
        );
        let mut encoder = device.create_command_encoder(&Default::default());
        let held = compressor.compress(&device, &mut encoder, view.texture(), texels, "test")?;
        queue.submit(Some(encoder.finish()));
        assert!(held.format().is_compressed() && held.format().is_srgb() == srgb);
        assert_eq!(held.mip_level_count(), mips);
        Some(
            (0..mips)
                .map(|m| {
                    (
                        seen(&device, &queue, view.texture(), m),
                        seen(&device, &queue, &held, m),
                    )
                })
                .collect(),
        )
    }

    /// Every level of a picture comes back as what it was: shades, an edge between two colours, a grain,
    /// and an alpha that fades. On a texture that is not square, whose last levels are smaller than a block.
    #[test]
    fn a_picture_comes_back_from_its_blocks() {
        let _gpu = crate::test_gpu::gpu_lock();
        let (width, height) = (512u32, 256u32);
        let mut grain = 0x9E37_79B9u32;
        let mut rgba = Vec::new();
        for y in 0..height {
            for x in 0..width {
                grain ^= grain << 13;
                grain ^= grain >> 17;
                grain ^= grain << 5;
                let g = (grain >> 28) as u8;
                rgba.extend(match (x < width / 2, y < height / 2) {
                    (true, true) => [(x / 2) as u8, (y / 2) as u8 + 60, 90, 255],
                    (false, true) if (x + y) / 11 % 2 == 0 => [200, 40, 30, 255],
                    (false, true) => [20, 60, 180, 255],
                    (true, false) => [120 + g, 90 + g, 60 + g, 255],
                    (false, false) => [80, 160, 40, (x - width / 2) as u8],
                });
            }
        }
        for srgb in [false, true] {
            let Some(levels) = both(&rgba, (width, height), srgb, Texels::Colours) else {
                eprintln!("skipping: no adapter that reads BC7");
                return;
            };
            assert_eq!(levels[0].0, rgba, "the picture is uploaded as it is");
            for (mip, (was, is)) in levels.iter().enumerate() {
                let close = decibels(was, is);
                // The picture itself is a step or two of 255 off. In its mipmaps the stripes run into one
                // another, as light where it is sRGB, and what two colours make is then off the line between
                // them; the last few are the whole picture in a handful of blocks, each of many hues.
                let least = match mip {
                    0 => 48.0,
                    1..=3 => 34.0,
                    _ => 18.0,
                };
                assert!(close > least, "level {mip}, sRGB {srgb}: {close:.1} dB");
            }
            // An opaque block stays so, to the last texel: a cut-out's test and a blend both read it.
            let pairs = levels[0].0.as_chunks::<4>().0.iter();
            for (i, (a, b)) in pairs.zip(levels[0].1.as_chunks::<4>().0).enumerate() {
                let fades = i as u32 / width >= height / 2 && i as u32 % width >= width / 2;
                assert!(fades || b[3] == 255, "{a:?} came back {b:?}");
            }
        }
    }

    /// A normal map comes back within three degrees, its slopes running every way at once: what one line through a
    /// block's colours does not hold.
    #[test]
    fn a_normal_map_comes_back_from_its_blocks() {
        let _gpu = crate::test_gpu::gpu_lock();
        let side = 256u32;
        let mut rgba = Vec::new();
        for y in 0..side {
            for x in 0..side {
                let (u, v) = (x as f32 * 0.35, y as f32 * 0.23);
                let n = gizmo_math::Vec3::new(u.sin() * 0.5, (v + u * 0.4).cos() * 0.5, 1.0);
                let n = n.normalize() * 127.5 + 127.5;
                rgba.extend([n.x.round() as u8, n.y.round() as u8, n.z.round() as u8, 255]);
            }
        }
        let held = |texels| both(&rgba, (side, side), false, texels);
        let (Some(levels), Some(line)) = (held(Texels::Normals), held(Texels::Colours)) else {
            eprintln!("skipping: no adapter that reads BC5");
            return;
        };
        for (mip, (was, is)) in levels.iter().enumerate().take(3) {
            let (mean, worst) = degrees(was, is);
            assert!(
                mean < 3.0 && worst < 8.0,
                "level {mip}: {mean}° off, {worst}° at worst"
            );
        }
        let (two, one) = (
            degrees(&levels[0].0, &levels[0].1).0,
            degrees(&line[0].0, &line[0].1).0,
        );
        assert!(
            two * 2.0 < one,
            "{two}° in two channels, {one}° along a line"
        );
    }

    /// A texture is held whole until half the memory is taken, then smaller; not below a side of 256, nor to
    /// sides that are not whole blocks.
    #[test]
    fn textures_are_held_smaller_as_the_memory_fills() {
        let taken = |used| GpuMemory { budget: 1000, used };
        let of = |used| levels_to_drop(taken(used), 2048, 1024);
        assert_eq!(
            [of(0), of(499), of(500), of(749), of(750), of(2000)],
            [0, 0, 1, 1, 2, 2]
        );
        assert_eq!(levels_to_drop(taken(900), 512, 512), 1, "256 is the least");
        assert_eq!(levels_to_drop(taken(900), 256, 4096), 0);
        assert_eq!(
            levels_to_drop(taken(900), 1032, 1032),
            1,
            "258 is not whole blocks"
        );
        assert_eq!(levels_to_drop(taken(900), 1028, 1028), 0, "nor is 514");
        let none = GpuMemory { budget: 0, used: 0 };
        assert_eq!(levels_to_drop(none, 2048, 2048), 0);
    }

    /// The pictures named in `GIZMO_PICTURES` (paths, `:` between): how close each comes back.
    #[test]
    #[ignore = "a measure, of pictures on this machine"]
    fn how_close_these_pictures_come_back() {
        let _gpu = crate::test_gpu::gpu_lock();
        for path in std::env::var("GIZMO_PICTURES")
            .unwrap_or_default()
            .split(':')
        {
            let Ok(picture) = image::open(path) else {
                continue;
            };
            let picture = picture.to_rgba8();
            // (A normal map by its name; then its mean and its worst angle.)
            let texels = match path.contains("normal") {
                true => Texels::Normals,
                false => Texels::Colours,
            };
            if let Some(levels) = both(&picture, picture.dimensions(), false, texels) {
                let of = |m: usize| match texels {
                    Texels::Normals => {
                        let (mean, worst) = degrees(&levels[m].0, &levels[m].1);
                        format!("{mean:.2}°/{worst:.1}°")
                    }
                    _ => format!("{:.1} dB", decibels(&levels[m].0, &levels[m].1)),
                };
                println!("{} {} {}  {path}", of(0), of(1), of(2));
            }
        }
    }
}
