//! Which of a compact set's impostors a frame draws: those that show, as the GPU finds them.
//!
//! A set of millions of copies drawn as impostors ([`MeshInstances::with_impostor`]) can be, seen
//! whole, mostly copies behind others: a virus's capsid, its atoms drawn space-filling, shows the
//! outside of its near wall. What drawing one of those costs is not its pixels, which the early depth
//! test drops before they are shaded, but the launching of its quad: an instance, four vertices and
//! their sums, the same for a copy that shows and one that does not. So, for a set that asks for it
//! ([`MeshInstances::with_occlusion_culling`]), the copies are tested first, and only those that show
//! are drawn: in `gizmol`, that virus 14.6 → 7.8 ms of an RTX 3050 laptop's a frame. Where most copies
//! show — the same atoms as balls and sticks — it costs more than it spares (10.2 → 17), and a set
//! does not ask.
//!
//! **In two steps, so that nothing that shows is left out.** The test is against the depth drawn, and
//! a frame's depth is not known until it is drawn. So, as GPU-driven renderers do it:
//!
//! 1. [`first`](crate::impostor_cull::ImpostorCulling::first): the copies that showed the last time the set was culled, and
//!    are in view, are copied to the front of the set's `culled` buffer and drawn into the G-buffer,
//!    with everything else.
//! 2. The frame's depth is made into a pyramid, each texel the farthest of the four below it
//!    (`depth_pyramid.wgsl`).
//! 3. [`second`](crate::impostor_cull::ImpostorCulling::second): every copy is tested against the pyramid: its shape's
//!    nearest depth, what its quad is drawn at, against the farthest depth anywhere it could cover.
//!    Each is marked as showing or not, for the next time; one that shows and was not drawn in step 1
//!    is copied after those and drawn, in a second G-buffer pass.
//!
//! A copy that shows is drawn by one step or the other, whatever the marks say: they decide only how
//! much of the drawing the second step is left. A camera that turns fast, a set uploaded again (its
//! marks start clear), a view drawn after another of the same set: each draws more in the second step,
//! and the same picture but where two copies are at the same depth, and the one drawn first shows.
//!
//! **The copies drawn are in the set's order.** Each step decides which copies it draws, and counts
//! them a workgroup at a time; one workgroup sums the counts up into where each workgroup's copies go;
//! and they are written there, in order. Counted in one at a time, as the GPU happened to run them, the
//! copies would be drawn in another order each time — and where two of them are at the same depth, as
//! where packed atoms meet, now one would show and now the other: not the same picture twice.
//!
//! The draws are indirect, their counts written by the GPU, and the second starts past the first's
//! copies: on a device with `INDIRECT_FIRST_INSTANCE` ([`Renderer::multi_draw`](crate::renderer::Renderer)).
//! Without it, where [`Renderer::cull_impostors`](crate::renderer::Renderer) is off, or for a set
//! that is not compact, every copy is drawn as it was.
//!
//! [`MeshInstances::with_impostor`]: crate::components::MeshInstances::with_impostor
//! [`MeshInstances::with_occlusion_culling`]: crate::components::MeshInstances::with_occlusion_culling

use crate::components::CompactInstance;
use crate::descriptors::{buffer_entry, compute_pipeline, texture_2d_entry, texture_entry};
use crate::pipeline::SceneState;
use wgpu::util::DeviceExt;
use wgpu::{BufferBindingType as BufferType, ShaderStages as Stages};

/// Copies a workgroup of the culling tests (`impostor_cull.wgsl`'s `GROUP`).
const GROUP: u32 = 256;

/// A draw's arguments, as `draw_indirect` reads them, each step's: four vertices a copy, and none until
/// the GPU counts them.
const NONE_DRAWN: [u32; 8] = [4, 0, 0, 0, 4, 0, 0, 0];

/// The pipelines that cull a set's impostors and make the depth pyramid they are tested against; and
/// the pyramid, at the last size it was made for.
pub struct ImpostorCulling {
    set_layout: wgpu::BindGroupLayout,
    pyramid_layout: wgpu::BindGroupLayout,
    /// The first step's `mark`, `count` and `write` (`impostor_cull.wgsl`).
    first: [wgpu::ComputePipeline; 3],
    /// The second's.
    second: [wgpu::ComputePipeline; 3],
    depth_layout: wgpu::BindGroupLayout,
    level_layout: wgpu::BindGroupLayout,
    from_depth: wgpu::ComputePipeline,
    from_level: wgpu::ComputePipeline,
    pyramid: Option<Pyramid>,
}

/// The depth pyramid of a frame of one size.
struct Pyramid {
    /// The frame's, in pixels.
    size: (u32, u32),
    /// A view of each level, which its texels are written through and the next level's read through.
    levels: Vec<wgpu::TextureView>,
    /// Each level past the first made from the one below it.
    from_below: Vec<wgpu::BindGroup>,
    /// The whole pyramid, and the frame's size, as the culling's second step reads them.
    tested: wgpu::BindGroup,
}

/// What culling one set takes: where its copies that are drawn are written, its marks, its draws'
/// arguments.
#[derive(Debug)]
pub struct SetCull {
    /// The set's instances' group over the copies drawn in place of all of them: what its draws bind
    /// in the set's own place.
    pub group: wgpu::BindGroup,
    /// The culling's own group: the set's instance, its copies, the copies drawn, the marks, the
    /// arguments, the set's count and shape, each workgroup's count.
    cull: wgpu::BindGroup,
    /// The draws' arguments, as the GPU counts the copies.
    draws: wgpu::Buffer,
    count: u32,
}

impl SetCull {
    /// The arguments of the draw of the copies that showed the last time ([`ImpostorCulling::first`]).
    #[must_use]
    pub fn first_draw(&self) -> (&wgpu::Buffer, u64) {
        (&self.draws, 0)
    }

    /// The arguments of the draw of the copies the second step found ([`ImpostorCulling::second`]).
    #[must_use]
    pub fn second_draw(&self) -> (&wgpu::Buffer, u64) {
        (&self.draws, 16)
    }

    /// How many copies the set has.
    #[must_use]
    pub fn count(&self) -> u32 {
        self.count
    }

    /// How many of its copies each step drew the last time the set was culled, the first's and the
    /// second's, read back from the GPU: for a test or a tool, as it waits for the GPU to finish.
    /// `None` where the read fails.
    pub fn drawn(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<[u32; 2]> {
        let read = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("impostor cull: drawn, read"),
            size: 32,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("impostor cull: drawn, read"),
        });
        encoder.copy_buffer_to_buffer(&self.draws, 0, &read, 0, 32);
        queue.submit(Some(encoder.finish()));
        let slice = read.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv().ok()?.ok()?;
        let draws: [u32; 8] = bytemuck::pod_read_unaligned(&slice.get_mapped_range().ok()?[..]);
        Some([draws[1], draws[5]])
    }
}

impl ImpostorCulling {
    /// The pipelines, on `scene`'s global layout: the tests read the view's camera where the
    /// impostors' vertices do.
    #[must_use]
    pub fn new(device: &wgpu::Device, scene: &SceneState) -> Self {
        let storage = |binding, read_only| {
            buffer_entry(binding, Stages::COMPUTE, BufferType::Storage { read_only })
        };
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let set_layout = layout(
            "impostor cull set",
            &[
                storage(0, true),
                storage(1, true),
                storage(2, false),
                storage(3, false),
                storage(4, false),
                buffer_entry(5, Stages::COMPUTE, BufferType::Uniform),
                storage(6, false),
            ],
        );
        let pyramid_layout = layout(
            "impostor cull pyramid",
            &[
                texture_2d_entry(0, Stages::COMPUTE, false),
                buffer_entry(1, Stages::COMPUTE, BufferType::Uniform),
            ],
        );
        let level = wgpu::BindGroupLayoutEntry {
            binding: 2,
            visibility: Stages::COMPUTE,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: wgpu::TextureFormat::R32Float,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        };
        let depth = texture_entry(
            0,
            Stages::COMPUTE,
            wgpu::TextureViewDimension::D2,
            wgpu::TextureSampleType::Depth,
        );
        let depth_layout = layout("depth pyramid from depth", &[depth, level]);
        let level_layout = layout(
            "depth pyramid from a level",
            &[texture_2d_entry(1, Stages::COMPUTE, false), level],
        );

        let pipeline_layout = |label, groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let global = &scene.global_bind_group_layout;
        let cull = crate::pipeline::shaders::load_shader_composed(
            device,
            "demo/assets/shaders/impostor_cull.wgsl",
            include_str!("shaders/impostor_cull.wgsl"),
            "impostor cull",
        );
        let first_layout =
            pipeline_layout("impostor cull: first", &[Some(global), Some(&set_layout)]);
        let second_layout = pipeline_layout(
            "impostor cull: second",
            &[Some(global), Some(&set_layout), Some(&pyramid_layout)],
        );
        let pyramid = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("depth pyramid"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/depth_pyramid.wgsl").into()),
        });
        let depth_pipeline_layout =
            pipeline_layout("depth pyramid from depth", &[Some(&depth_layout)]);
        let level_pipeline_layout =
            pipeline_layout("depth pyramid from a level", &[Some(&level_layout)]);
        let steps = |layout, entries: [&str; 3]| {
            entries.map(|entry| compute_pipeline(device, entry, layout, &cull, entry))
        };
        Self {
            first: steps(&first_layout, ["first_mark", "first_count", "first_write"]),
            second: steps(
                &second_layout,
                ["second_mark", "second_count", "second_write"],
            ),
            from_depth: compute_pipeline(
                device,
                "depth pyramid from depth",
                &depth_pipeline_layout,
                &pyramid,
                "depth_pyramid",
            ),
            from_level: compute_pipeline(
                device,
                "depth pyramid from a level",
                &level_pipeline_layout,
                &pyramid,
                "pyramid_level",
            ),
            set_layout,
            pyramid_layout,
            depth_layout,
            level_layout,
            pyramid: None,
        }
    }

    /// What culling a compact set takes: `own`, its instance, and `copies`, its `count` copies, as its
    /// instances' group binds them (`SceneState::instance_group`); `cylinder` where they are drawn as
    /// cylinders, not spheres.
    #[must_use]
    pub fn set(
        &self,
        device: &wgpu::Device,
        scene: &SceneState,
        (own, copies): (&wgpu::Buffer, &wgpu::Buffer),
        count: u32,
        cylinder: bool,
    ) -> SetCull {
        let buffer = |label, size: u64, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let copy = std::mem::size_of::<CompactInstance>() as u64;
        // One past the last copy, never drawn: two or more say the copies are a compact set's.
        let culled = buffer(
            "impostor cull: drawn",
            (u64::from(count) + 1) * copy,
            wgpu::BufferUsages::STORAGE,
        );
        let marks = buffer(
            "impostor cull: marks",
            u64::from(count.max(1)) * 4,
            wgpu::BufferUsages::STORAGE,
        );
        let counts = buffer(
            "impostor cull: counts",
            u64::from(count.div_ceil(GROUP).max(1)) * 4,
            wgpu::BufferUsages::STORAGE,
        );
        let draws = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("impostor cull: draws"),
            contents: bytemuck::cast_slice(&NONE_DRAWN),
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::INDIRECT
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
        });
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("impostor cull: set"),
            contents: bytemuck::cast_slice(&[count, u32::from(cylinder), 0, 0]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let cull = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("impostor cull set"),
            layout: &self.set_layout,
            entries: &[own, copies, &culled, &marks, &draws, &uniform, &counts]
                .iter()
                .enumerate()
                .map(|(binding, buffer)| wgpu::BindGroupEntry {
                    binding: binding as u32,
                    resource: buffer.as_entire_binding(),
                })
                .collect::<Vec<_>>(),
        });
        SetCull {
            group: scene.instance_group(device, own, Some(&culled), "impostor cull: drawn group"),
            cull,
            draws,
            count,
        }
    }

    /// The first step of culling `sets` in the view whose group 0 is `view`: their copies that showed
    /// the last time, and are in view, made ready to be drawn ([`SetCull::first_draw`]).
    pub fn first(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::BindGroup,
        sets: &[&SetCull],
    ) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("impostor cull: first"),
            timestamp_writes: None,
        });
        pass.set_bind_group(0, view, &[]);
        step(&mut pass, &self.first, sets);
    }

    /// The second step, after the first's copies are drawn into `depth`: the pyramid made of it, and
    /// every copy of `sets` tested against it; those that show and were not drawn made ready to be
    /// ([`SetCull::second_draw`]).
    pub fn second(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        (view, depth): (&wgpu::BindGroup, &wgpu::TextureView),
        sets: &[&SetCull],
    ) {
        let size = (depth.texture().width(), depth.texture().height());
        if self.pyramid.as_ref().is_none_or(|p| p.size != size) {
            self.pyramid = Some(self.pyramid(device, size));
        }
        let pyramid = self.pyramid.as_ref().expect("made above");
        let from_depth = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("depth pyramid from depth"),
            layout: &self.depth_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&pyramid.levels[0]),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("impostor cull: second"),
            timestamp_writes: None,
        });
        let texels = |level: usize| {
            let (w, h) = level_size(size, level);
            (w.div_ceil(8), h.div_ceil(8))
        };
        pass.set_pipeline(&self.from_depth);
        pass.set_bind_group(0, &from_depth, &[]);
        let (x, y) = texels(0);
        pass.dispatch_workgroups(x, y, 1);
        pass.set_pipeline(&self.from_level);
        for (below, group) in pyramid.from_below.iter().enumerate() {
            pass.set_bind_group(0, group, &[]);
            let (x, y) = texels(below + 1);
            pass.dispatch_workgroups(x, y, 1);
        }
        pass.set_bind_group(0, view, &[]);
        pass.set_bind_group(2, &pyramid.tested, &[]);
        step(&mut pass, &self.second, sets);
    }

    /// The pyramid of a frame of `size` pixels.
    fn pyramid(&self, device: &wgpu::Device, size: (u32, u32)) -> Pyramid {
        let (width, height) = level_size(size, 0);
        let count = width.max(height).ilog2() + 1;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("depth pyramid"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let levels: Vec<wgpu::TextureView> = (0..count)
            .map(|level| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("depth pyramid level"),
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let from_below = levels
            .windows(2)
            .map(|pair| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("depth pyramid from a level"),
                    layout: &self.level_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&pair[0]),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&pair[1]),
                        },
                    ],
                })
            })
            .collect();
        let frame = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("depth pyramid: frame"),
            contents: bytemuck::cast_slice(&[size.0, size.1, count, 0]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let whole = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let tested = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("impostor cull pyramid"),
            layout: &self.pyramid_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&whole),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: frame.as_entire_binding(),
                },
            ],
        });
        Pyramid {
            size,
            levels,
            from_below,
            tested,
        }
    }
}

/// The size of the pyramid's `level` for a frame of `size` pixels: level 0 half the frame, rounded up to
/// a power of two, and each level past it half the one below, as a texture's levels are. So a texel of
/// level `n` is over the pixels `2ⁿ⁺¹` wide from a multiple of that, and every pixel is under one of
/// each level; those past the frame's edge are as far as the edge's (`depth_pyramid.wgsl`).
fn level_size((width, height): (u32, u32), level: usize) -> (u32, u32) {
    let first = |n: u32| n.div_ceil(2).next_power_of_two();
    (
        (first(width) >> level).max(1),
        (first(height) >> level).max(1),
    )
}

/// A step of culling `sets`, its pipelines `mark`, `count` and `write`, in `pass`, whose other groups
/// are bound: each of the three for every set before the next, so that the sets' dispatches can run
/// side by side, and those of one wait only for its last.
fn step(
    pass: &mut wgpu::ComputePass,
    [mark, count, write]: &[wgpu::ComputePipeline; 3],
    sets: &[&SetCull],
) {
    for (pipeline, whole) in [(mark, true), (count, false), (write, true)] {
        pass.set_pipeline(pipeline);
        for set in sets {
            pass.set_bind_group(1, &set.cull, &[]);
            let (x, y) = if whole { groups(set.count) } else { (1, 1) };
            pass.dispatch_workgroups(x, y, 1);
        }
    }
}

/// The workgroups that test `count` copies: past 65535 of them, in rows.
fn groups(count: u32) -> (u32, u32) {
    let groups = count.div_ceil(GROUP);
    let per_row = groups.clamp(1, 65_535);
    (per_row, groups.div_ceil(per_row).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pixel_is_under_a_texel_of_every_level() {
        for size in [
            (1, 1),
            (2, 1),
            (3, 5),
            (1920, 1080),
            (1919, 1081),
            (4097, 3),
        ] {
            let (width, height) = level_size(size, 0);
            let levels = width.max(height).ilog2() + 1;
            for level in 0..levels as usize {
                let (w, h) = level_size(size, level);
                // as the texture's own levels are
                assert_eq!((w, h), ((width >> level).max(1), (height >> level).max(1)));
                // pixel x is under texel x >> (level + 1): `impostor_cull.wgsl`'s `hidden`
                assert!((size.0 - 1) >> (level + 1) < w && (size.1 - 1) >> (level + 1) < h);
            }
            assert_eq!(level_size(size, levels as usize - 1), (1, 1));
        }
    }

    #[test]
    fn every_copy_is_tested_once() {
        for count in [1, 255, 256, 257, 65_535 * 256, 65_535 * 256 + 1, 40_000_000] {
            let (x, y) = groups(count);
            assert!(x <= 65_535);
            // (`copy_of`: x + y × per row; those past `count` return)
            assert!(u64::from(x) * u64::from(y) * u64::from(GROUP) >= u64::from(count));
            assert!(u64::from(x) * u64::from(y - 1) * u64::from(GROUP) < u64::from(count));
        }
    }
}
