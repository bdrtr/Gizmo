//! Sprites: loaded images, and the pass that draws [`Sprite`](crate::components::Sprite) quads with them.
//!
//! The engine's first 2D path (`docs/CAPABILITY_GAPS.md` §A1). It is deliberately the same shape
//! as [`crate::text`]: a library of GPU resources handed out as small ids, a per-frame instance
//! list a draw loop fills through [`SpriteRenderer::queue`](crate::sprite::SpriteRenderer::queue), and one shared host-side pass
//! (`gizmo::systems::render::record_sprites`) that both the game and `gizmo-studio` call.
//!
//! # Corners on the CPU
//!
//! Each instance carries its four corners **already in clip space**. The caller hands
//! [`SpriteRenderer::queue`](crate::sprite::SpriteRenderer::queue) a view-projection, and the game path hands it the *unjittered* one:
//! sprites are drawn after TAA, and the scene uniforms' `view_proj` carries TAA's sub-pixel jitter,
//! so a sprite projected by the shader would shimmer by exactly that much — invisible on a 3D
//! label, obvious on pixel art. It also means the shader needs no scene uniforms at all.
//!
//! # Order
//!
//! Lower `layer` first; then, for world sprites, back to front by clip-space depth; then entity
//! order. The sort is stable and keyed on values the world decides, so the same world draws the
//! same picture. Consecutive sprites that share an image become one draw call.
//!
//! # What it does not do
//!
//! - **Sheets and mipmaps.** A [`SpriteFilter::Linear`](crate::sprite::SpriteFilter::Linear) image has mipmaps, so a large image drawn small
//!   does not alias, built weighted by alpha and in linear light so a soft edge does not go dark. A part of
//!   one — a tile, a frame of a sheet — is drawn from its own texels: its edges are pulled in to their
//!   centres, at the level sampled (`keep_within_part`), so the cell beside it does not show along them.
//!   The mipmaps themselves mix cells that do not start on a multiple of their own size; for those, give
//!   the sheet [`SpriteFilter::Nearest`](crate::sprite::SpriteFilter::Nearest), which has none, or pack
//!   it with [`SpriteRenderer::load_atlas`](crate::sprite::SpriteRenderer::load_atlas), which pads.
//! - **World sprites are pre-tonemap.** They are drawn into the HDR target with the scene and so
//!   are exposed and bloomed with it — right for a card standing in a lit level. **Screen**
//!   sprites are not: they go onto the final image after the post chain (`crate::overlay`), so a
//!   HUD colour reaches the screen as authored.
//! - **Packing is asked for.** One image is one texture and one bind group, so loaded apart they cost a draw
//!   call per change of image. [`SpriteRenderer::load_atlas`](crate::sprite::SpriteRenderer::load_atlas) packs a set into one.

use gizmo_math::{Mat4, Vec2, Vec3, Vec4};

use crate::components::{Sprite, SpriteFill, SpriteSpace};

/// A loaded image, as a [`Sprite`] refers to it.
///
/// Opaque on purpose, like [`FontId`](crate::text::FontId): it is an index, and only meaningful
/// for the [`SpriteRenderer`] that handed it out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SpriteImageId(pub(crate) u32);

impl SpriteImageId {
    /// An id no renderer hands out, the `n`th of them — for building a sprite scene where there is
    /// no renderer to load images into: a game's headless `--test`, a unit test of game logic.
    ///
    /// A sprite or tilemap naming one draws nothing ([`SpriteRenderer::queue`] skips an unknown
    /// image), so a scene built with placeholders and later rendered is blank where they are, not
    /// wrong. Distinct `n` give distinct ids, counted down from the top of the range so they cannot
    /// meet an id a renderer issued (those count up from 0). Without this a 2D game could not build
    /// its scene headlessly at all: `load_sprite_rgba` needs a GPU, and the id had no other way in.
    #[must_use]
    pub const fn placeholder(n: u32) -> Self {
        Self(u32::MAX - 1 - n)
    }

    /// An image a scene names and this run has not found yet: what a `Sprite` or `Tilemap` read from
    /// a scene file holds until the renderer resolves its name (`sprite_sync`). It draws nothing.
    pub const UNRESOLVED: SpriteImageId = SpriteImageId(u32::MAX);
}

/// How an image is sampled between texels.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
#[non_exhaustive]
pub enum SpriteFilter {
    /// Bilinear, with mipmaps — smooth when scaled, up or down. Photographs, painted art, UI.
    #[default]
    Linear,
    /// Nearest texel, no mipmaps — hard edges when scaled. Pixel art.
    Nearest,
}

/// Why an image could not be loaded.
#[derive(Debug)]
#[non_exhaustive]
pub enum SpriteError {
    /// A width or height of zero.
    Empty,
    /// Larger than the device can hold in one texture.
    TooLarge {
        /// The image's width.
        width: u32,
        /// The image's height.
        height: u32,
        /// The device's `max_texture_dimension_2d`.
        max: u32,
    },
    /// The pixel buffer is not `width × height × 4` bytes.
    WrongLength {
        /// `width × height × 4`.
        expected: usize,
        /// What was passed.
        actual: usize,
    },
    /// The bytes are not an image format this engine can decode.
    ///
    /// Carries no decoder type, for the reason [`crate::text::FontError::Invalid`] gives.
    Invalid,
    /// The file could not be read.
    Io(std::io::Error),
}

impl std::fmt::Display for SpriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "the image has no pixels"),
            Self::TooLarge { width, height, max } => {
                write!(
                    f,
                    "a {width}×{height} image exceeds the device's {max}-texel limit"
                )
            }
            Self::WrongLength { expected, actual } => {
                write!(f, "expected {expected} bytes of RGBA8, got {actual}")
            }
            Self::Invalid => write!(f, "not a decodable image"),
            Self::Io(e) => write!(f, "could not read the image file: {e}"),
        }
    }
}

impl std::error::Error for SpriteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

/// No clip: the whole window and far past it.
const NO_CLIP: [f32; 4] = [-1.0e9, -1.0e9, 1.0e9, 1.0e9];

/// One sprite quad, as the shader reads it. Mirrors `SpriteInstance` in `shaders/sprite.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct SpriteInstance {
    /// Clip-space corners: top-left, top-right, bottom-left, bottom-right of the image.
    corners: [[f32; 4]; 4],
    /// `(u0, v0, u1, v1)` — `u0, v0` at the top-left corner. Flips are already applied, except to a
    /// repeated image's, whose `repeat` runs backwards instead.
    uv: [f32; 4],
    color: [f32; 4],
    /// The top-left corner in world space, `w` = 1 for a lit sprite (`Sprite::lit`); then the edges
    /// to the top-right and bottom-left corners. Zero for a screen sprite. `world_u`'s `w` = 1 for a
    /// smoothly filtered image, whose repeats blend into each other.
    world_origin: [f32; 4],
    world_u: [f32; 4],
    world_v: [f32; 4],
    /// A screen sprite's clip, window pixels `[x0, y0, x1, y1]` — the box of the UI node that clips it
    /// ([`SpriteRenderer::set_clip`]) — and its corner radii (top left, top right, bottom right, bottom left).
    /// No clip: far past the window, radii zero.
    clip_rect: [f32; 4],
    clip_radii: [f32; 4],
    /// `Sprite::flash`: a colour and how much of it.
    flash: [f32; 4],
    /// `SpriteFill::Tile`: where in the pattern the top-left and the bottom-right corners are, counted
    /// in repeats. All zero: not repeated.
    repeat: [f32; 4],
}

impl SpriteInstance {
    const ATTRS: [wgpu::VertexAttribute; 13] = [
        wgpu::VertexAttribute {
            offset: 0,
            shader_location: 0,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 16,
            shader_location: 1,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 32,
            shader_location: 2,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 48,
            shader_location: 3,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 64,
            shader_location: 4,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 80,
            shader_location: 5,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 96,
            shader_location: 6,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 112,
            shader_location: 7,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 128,
            shader_location: 8,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 144,
            shader_location: 9,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 160,
            shader_location: 10,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 176,
            shader_location: 11,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 192,
            shader_location: 12,
            format: wgpu::VertexFormat::Float32x4,
        },
    ];

    fn desc<'a>() -> wgpu::VertexBufferLayout<'a> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRS,
        }
    }
}

/// A sprite waiting for this frame's sort.
#[derive(Debug, Clone, Copy)]
struct Queued {
    image: u32,
    layer: i32,
    /// A screen sprite's overlay layer — the UI layer (`ZIndex`) of the node it is the image of, 0
    /// for one on no node ([`SpriteRenderer::set_overlay_layer`]).
    overlay: i32,
    /// Clip-space depth of the anchor; larger is farther. Zero for screen sprites.
    depth: f32,
    /// Queue order — the last tie-break, so equal keys keep the order the world gave them.
    seq: u32,
    instance: SpriteInstance,
}

/// A contiguous instance range drawn with one image.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Run {
    image: u32,
    /// The overlay layer its sprites are drawn in (screen runs; 0 for world ones).
    overlay: i32,
    start: u32,
    end: u32,
}

struct Image {
    bind_group: wgpu::BindGroup,
    /// Its colours, and how they are sampled — kept to bind again with a normal map.
    view: wgpu::TextureView,
    filter: SpriteFilter,
    size: [u32; 2],
    /// The name a scene saves it by, `None` for pixels loaded without one.
    name: Option<ImageName>,
}

/// What a loaded image is called: a path — a file's, or the name bytes were loaded under (as an
/// embedded texture is named) — and how it is sampled, which makes it another image. What a scene
/// saves a [`Sprite`]'s or a [`Tilemap`](crate::components::Tilemap)'s image as.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ImageName {
    /// The path, real or not.
    pub path: String,
    /// How it is sampled.
    pub filter: SpriteFilter,
    /// The normal map its lit sprites are shaded with, by path — the same size and layout as the
    /// image, tangent-space (red right, green up, blue out of the picture). `None`: flat.
    #[serde(default)]
    pub normal_map: Option<String>,
}

impl ImageName {
    /// The image at `path`, sampled by `filter`, with no normal map.
    #[must_use]
    pub fn new(path: &str, filter: SpriteFilter) -> Self {
        Self {
            path: path.to_string(),
            filter,
            normal_map: None,
        }
    }
}

/// Occluder edges a lit sprite's shader reads, at most this many a frame.
pub const MAX_OCCLUDER_EDGES: usize = 256;
/// Occluders whose own inside is told apart (a pixel inside one is not in its shadow), at most this
/// many a frame.
pub const MAX_OCCLUDERS: usize = 32;

/// This frame's [`LightOccluder2D`](crate::components::LightOccluder2D)s as the sprite shader reads
/// them: each edge in the world's XY plane, and which occluder it belongs to (its index; the top
/// bit set when the occluder is closed, so a pixel can be inside it). Built with [`add`](Self::add).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OccluderEdges {
    edges: Vec<[f32; 4]>,
    ids: Vec<u32>,
    occluders: usize,
}

impl OccluderEdges {
    /// Adds one occluder's edges (`LightOccluder2D::world_edges`). Whether it fitted: past
    /// [`MAX_OCCLUDERS`] or [`MAX_OCCLUDER_EDGES`] it casts nothing.
    pub fn add(&mut self, edges: &[[f32; 4]], closed: bool) -> bool {
        if self.occluders >= MAX_OCCLUDERS || self.edges.len() + edges.len() > MAX_OCCLUDER_EDGES {
            return false;
        }
        let id = self.occluders as u32 | if closed { 1 << 31 } else { 0 };
        self.edges.extend_from_slice(edges);
        self.ids.extend(std::iter::repeat_n(id, edges.len()));
        self.occluders += 1;
        true
    }

    /// The edges so far.
    #[must_use]
    pub fn len(&self) -> usize {
        self.edges.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.edges.is_empty()
    }
}

/// The light every **lit** sprite ([`Sprite::lit`]) gets before any light reaches it — Godot's
/// `CanvasModulate`. A world resource; white when there is none, so a lit sprite with no light near
/// it looks as an unlit one does and lights only add. A night scene sets it dark.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpriteAmbient(pub Vec3);

/// Loaded images, the sprite pipelines, and this frame's quads.
pub struct SpriteRenderer {
    layout: wgpu::BindGroupLayout,
    /// Group 1 of the world pipeline: the view's scene uniforms and the ambient (`fs_lit`).
    lights_layout: wgpu::BindGroupLayout,
    /// [`SpriteAmbient`], as the shader reads it; `w` = how many occluder edges this frame has.
    ambient: wgpu::Buffer,
    /// This frame's occluder edges in the XY plane, `[a.x, a.y, b.x, b.y]` each, and each one's
    /// occluder — see [`OccluderEdges`].
    occluder_edges: wgpu::Buffer,
    occluder_ids: wgpu::Buffer,
    /// Group 1 over the scene uniforms it was made for (by identity), and a fallback over a
    /// zeroed one — no lights, no sun — until [`set_lighting`](Self::set_lighting) is called.
    lights: (wgpu::Buffer, wgpu::BindGroup),
    linear: wgpu::Sampler,
    nearest: wgpu::Sampler,
    images: Vec<Image>,
    /// A 1×1 flat normal, bound for every image without a normal map; made with the first image.
    flat_normal: Option<wgpu::TextureView>,
    /// Depth-tested against the scene, writing none.
    pipeline_world: wgpu::RenderPipeline,
    /// Screen sprites, drawn onto the FINAL image after tone mapping — see [`crate::overlay`].
    overlay: crate::overlay::OverlayPipelines,
    buffer: wgpu::Buffer,
    capacity: u32,
    world: Vec<Queued>,
    screen: Vec<Queued>,
    runs_world: Vec<Run>,
    runs_screen: Vec<Run>,
    /// The overlay layer the next screen sprites are queued in.
    overlay_layer: i32,
    /// The clip the screen sprites queued next are cut to ([`set_clip`](SpriteRenderer::set_clip)).
    clip: Option<([f32; 4], [f32; 4])>,
}

impl std::fmt::Debug for SpriteRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpriteRenderer")
            .field("images", &self.images.len())
            .field("capacity", &self.capacity)
            .field("queued_world", &self.world.len())
            .field("queued_screen", &self.screen.len())
            .finish()
    }
}

const INITIAL_CAPACITY: u32 = 1024;

impl SpriteRenderer {
    /// Builds the samplers, the image layout and both pipelines. No image is loaded.
    #[must_use]
    pub fn new(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
    ) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Sprite Image Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                // The normal map lit sprites are shaded with (`fs_lit`); flat for an image without one.
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let sampler = |label: &str, filter: wgpu::FilterMode| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                mag_filter: filter,
                min_filter: filter,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                // Clamp: a sheet cell sampled at its edge must not bleed in the opposite edge of
                // the image, which is what repeat does at u = 1.
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                ..Default::default()
            })
        };
        let linear = sampler("Sprite Sampler (linear)", wgpu::FilterMode::Linear);
        let nearest = sampler("Sprite Sampler (nearest)", wgpu::FilterMode::Nearest);
        let uniform = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let lights_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Sprite Lights Layout"),
            entries: &[uniform(0), uniform(1), uniform(2), uniform(3)],
        });
        let ambient = wgpu::util::DeviceExt::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Sprite Ambient"),
                contents: bytemuck::cast_slice(&[1.0f32, 1.0, 1.0, 0.0]),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            },
        );
        let zeroed = |label: &str, size: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let occluder_edges = zeroed("Sprite Occluder Edges", MAX_OCCLUDER_EDGES * 16);
        let occluder_ids = zeroed("Sprite Occluder Ids", MAX_OCCLUDER_EDGES * 4);
        let no_lights = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Sprite Scene (none)"),
            size: std::mem::size_of::<crate::gpu_types::SceneUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: false,
        });
        let lights = (
            no_lights.clone(),
            Self::lights_group(
                device,
                &lights_layout,
                [&no_lights, &ambient, &occluder_edges, &occluder_ids],
            ),
        );
        let (pipeline_world, overlay) =
            Self::build_pipelines(device, &layout, &lights_layout, color_format, depth_format);
        let buffer = Self::instance_buffer(device, INITIAL_CAPACITY);
        Self {
            layout,
            lights_layout,
            ambient,
            occluder_edges,
            occluder_ids,
            lights,
            linear,
            nearest,
            images: Vec::new(),
            flat_normal: None,
            pipeline_world,
            overlay,
            buffer,
            capacity: INITIAL_CAPACITY,
            world: Vec::new(),
            screen: Vec::new(),
            runs_world: Vec::new(),
            runs_screen: Vec::new(),
            overlay_layer: 0,
            clip: None,
        }
    }

    fn instance_buffer(device: &wgpu::Device, capacity: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Sprite Instance Buffer"),
            size: u64::from(capacity) * std::mem::size_of::<SpriteInstance>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Shared by [`new`](Self::new) and [`rebuild_pipelines`](Self::rebuild_pipelines) so a hot
    /// reload cannot build them differently.
    fn build_pipelines(
        device: &wgpu::Device,
        image_layout: &wgpu::BindGroupLayout,
        lights_layout: &wgpu::BindGroupLayout,
        color_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
    ) -> (wgpu::RenderPipeline, crate::overlay::OverlayPipelines) {
        #[cfg(not(gizmo_forward_only))]
        let shader = crate::pipeline::load_shader_composed(
            device,
            "demo/assets/shaders/sprite.wgsl",
            include_str!("../shaders/sprite.wgsl"),
            "Sprite Shader",
        );
        #[cfg(gizmo_forward_only)]
        let shader = crate::pipeline::load_shader_composed_web(
            device,
            include_str!("../shaders/sprite.wgsl"),
            "Sprite Shader",
        );

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Sprite Pipeline Layout"),
            bind_group_layouts: &[Some(image_layout)],
            immediate_size: 0,
        });
        // The world pipeline's: the image, and the lights `fs_lit` reads.
        let lit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Sprite Pipeline Layout (lit)"),
            bind_group_layouts: &[Some(image_layout), Some(lights_layout)],
            immediate_size: 0,
        });

        let make = |label: &str, depth_compare: wgpu::CompareFunction| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&lit_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(SpriteInstance::desc())],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_lit"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    // A mirrored sprite — `flip_x`, or a negative scale on the entity — reverses
                    // the winding, and a mirrored sprite is still meant to be seen.
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    // Never written: sprites are alpha-blended and ordered by the sort, and a
                    // sprite that wrote depth would cut its transparent corners out of whatever
                    // is painted behind it later.
                    depth_write_enabled: Some(false),
                    depth_compare: Some(depth_compare),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let world = make("Sprite Pipeline (world)", wgpu::CompareFunction::LessEqual);
        let overlay = crate::overlay::OverlayPipelines::new(
            "Sprite Pipeline (overlay)",
            shader.clone(),
            layout.clone(),
            SpriteInstance::desc,
            ("fs_main", "fs_main_encoded"),
        );
        (world, overlay)
    }

    /// Recompiles `sprite.wgsl` and rebuilds both pipelines, keeping every loaded image.
    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
    ) {
        let (world, overlay) = Self::build_pipelines(
            device,
            &self.layout,
            &self.lights_layout,
            color_format,
            depth_format,
        );
        self.pipeline_world = world;
        self.overlay = overlay;
    }

    /// Uploads `width × height` RGBA8 pixels (sRGB, straight alpha, rows top to bottom).
    ///
    /// # Errors
    ///
    /// [`SpriteError::Empty`], [`SpriteError::WrongLength`] or [`SpriteError::TooLarge`].
    pub fn load_rgba(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rgba: &[u8],
        width: u32,
        height: u32,
        filter: SpriteFilter,
    ) -> Result<SpriteImageId, SpriteError> {
        if width == 0 || height == 0 {
            return Err(SpriteError::Empty);
        }
        let max = device.limits().max_texture_dimension_2d;
        if width > max || height > max {
            return Err(SpriteError::TooLarge { width, height, max });
        }
        let expected = width as usize * height as usize * 4;
        if rgba.len() != expected {
            return Err(SpriteError::WrongLength {
                expected,
                actual: rgba.len(),
            });
        }
        let id = u32::try_from(self.images.len()).map_err(|_| SpriteError::TooLarge {
            width,
            height,
            max,
        })?;

        let view = Self::upload_texture(
            device,
            queue,
            rgba,
            width,
            height,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            filter,
        );
        let normal = self.flat_normal(device, queue);
        let bind_group = self.bind(device, &view, &normal, filter);
        self.images.push(Image {
            bind_group,
            view,
            filter,
            size: [width, height],
            name: None,
        });
        Ok(SpriteImageId(id))
    }

    /// Replaces the pixels of a loaded image with as many RGBA8 pixels as it was loaded with (sRGB,
    /// straight alpha, top row first) — a minimap, a canvas painted at runtime. Its id, sampling and
    /// normal map stay, so every sprite drawn from it shows the new pixels from the next frame on,
    /// at the cost of one texture write: no texture, view or bind group is made.
    ///
    /// # Errors
    ///
    /// [`SpriteError::Empty`] for an id this renderer did not hand out, [`SpriteError::WrongLength`]
    /// when `rgba` is not the image's own size.
    pub fn update_rgba(
        &mut self,
        queue: &wgpu::Queue,
        image: SpriteImageId,
        rgba: &[u8],
    ) -> Result<(), SpriteError> {
        let Some(img) = self.images.get(image.0 as usize) else {
            return Err(SpriteError::Empty);
        };
        let [width, height] = img.size;
        let expected = width as usize * height as usize * 4;
        if rgba.len() != expected {
            return Err(SpriteError::WrongLength {
                expected,
                actual: rgba.len(),
            });
        }
        let levels = match img.filter {
            SpriteFilter::Linear => mip_chain(rgba, width, height),
            SpriteFilter::Nearest => Vec::new(),
        };
        let texture = img.view.texture();
        let write = |level: u32, data: &[u8], w: u32, h: u32| {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: level,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
        };
        write(0, rgba, width, height);
        for (i, level) in levels.iter().enumerate() {
            write(i as u32 + 1, &level.rgba, level.width, level.height);
        }
        Ok(())
    }

    /// Uploads `width × height` RGBA8 pixels as a texture of `format`, its mips made where `filter`
    /// samples between them.
    fn upload_texture(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rgba: &[u8],
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        filter: SpriteFilter,
    ) -> wgpu::TextureView {
        let levels = match filter {
            SpriteFilter::Linear => mip_chain(rgba, width, height),
            SpriteFilter::Nearest => Vec::new(),
        };
        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Sprite Image"),
            size: extent,
            mip_level_count: 1 + levels.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let write = |level: u32, data: &[u8], w: u32, h: u32| {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
        };
        write(0, rgba, width, height);
        for (i, level) in levels.iter().enumerate() {
            write(i as u32 + 1, &level.rgba, level.width, level.height);
        }
        texture.create_view(&wgpu::TextureViewDescriptor::default())
    }

    /// The flat normal every image without a normal map is bound with, made the first time it is asked for.
    fn flat_normal(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
        self.flat_normal
            .get_or_insert_with(|| {
                Self::upload_texture(
                    device,
                    queue,
                    &[128, 128, 255, 255],
                    1,
                    1,
                    wgpu::TextureFormat::Rgba8Unorm,
                    SpriteFilter::Nearest,
                )
            })
            .clone()
    }

    /// An image's bind group: its colours, its sampler, its normal map.
    fn bind(
        &self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
        normal: &wgpu::TextureView,
        filter: SpriteFilter,
    ) -> wgpu::BindGroup {
        let sampler = match filter {
            SpriteFilter::Linear => &self.linear,
            SpriteFilter::Nearest => &self.nearest,
        };
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Sprite Image Bind Group"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(normal),
                },
            ],
        })
    }

    /// Gives `image` a normal map — `width × height` RGBA8 pixels, **linear**, tangent-space (red
    /// right, green up, blue out of the picture), laid out as the image is — which its lit sprites
    /// ([`Sprite::lit`]) are shaded with, so a brick wall's bricks catch the torch on their edges.
    ///
    /// # Errors
    ///
    /// As [`load_rgba`](Self::load_rgba) for the pixels; [`SpriteError::Empty`] for an id this
    /// renderer did not hand out.
    pub fn set_normal_map_rgba(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: SpriteImageId,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(), SpriteError> {
        if width == 0 || height == 0 {
            return Err(SpriteError::Empty);
        }
        let expected = width as usize * height as usize * 4;
        if rgba.len() != expected {
            return Err(SpriteError::WrongLength {
                expected,
                actual: rgba.len(),
            });
        }
        let Some(filter) = self.images.get(image.0 as usize).map(|i| i.filter) else {
            return Err(SpriteError::Empty);
        };
        let normal = Self::upload_texture(
            device,
            queue,
            rgba,
            width,
            height,
            wgpu::TextureFormat::Rgba8Unorm,
            filter,
        );
        let view = self.images[image.0 as usize].view.clone();
        let bind_group = self.bind(device, &view, &normal, filter);
        self.images[image.0 as usize].bind_group = bind_group;
        Ok(())
    }

    /// [`set_normal_map_rgba`](Self::set_normal_map_rgba) from an encoded image (PNG, …).
    ///
    /// # Errors
    ///
    /// [`SpriteError::Invalid`] if the bytes do not decode; otherwise as `set_normal_map_rgba`.
    pub fn set_normal_map_encoded(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: SpriteImageId,
        bytes: &[u8],
    ) -> Result<(), SpriteError> {
        let img = image::load_from_memory(bytes)
            .map_err(|_| SpriteError::Invalid)?
            .to_rgba8();
        let (w, h) = img.dimensions();
        self.set_normal_map_rgba(device, queue, image, img.as_raw(), w, h)
    }

    /// Names an image already loaded — what an atlas packed from named images is called once it is
    /// (`Renderer::load_sprite_atlas_named`).
    pub(crate) fn name_image(&mut self, image: SpriteImageId, name: ImageName) {
        if let Some(i) = self.images.get_mut(image.0 as usize) {
            i.name = Some(name);
        }
    }

    /// The image loaded under `name`, if one is.
    #[must_use]
    pub fn by_name(&self, name: &ImageName) -> Option<SpriteImageId> {
        self.images
            .iter()
            .position(|i| i.name.as_ref() == Some(name))
            .map(|i| SpriteImageId(i as u32))
    }

    /// The name an image was loaded under, `None` for pixels loaded without one or an id from
    /// elsewhere.
    #[must_use]
    pub fn name_of(&self, image: SpriteImageId) -> Option<&ImageName> {
        self.images.get(image.0 as usize)?.name.as_ref()
    }

    /// Decodes `bytes` and loads them as the image called `name`; a name already loaded is that
    /// image again.
    ///
    /// # Errors
    ///
    /// As [`load_encoded`](Self::load_encoded).
    pub fn load_named(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        name: &ImageName,
        bytes: &[u8],
    ) -> Result<SpriteImageId, SpriteError> {
        if let Some(id) = self.by_name(name) {
            return Ok(id);
        }
        let id = self.load_encoded(device, queue, bytes, name.filter)?;
        if let Some(image) = self.images.get_mut(id.0 as usize) {
            image.name = Some(name.clone());
        }
        Ok(id)
    }

    /// Packs `images` into one texture and uploads it, so sprites drawn from them share a draw call however
    /// they are ordered. Each comes back as a [`SpriteRegion`] to draw with
    /// [`Sprite::from_region`](crate::components::Sprite::from_region), in the order given.
    ///
    /// Each image's edge is repeated into a margin around it, so neither filtering nor the first mipmaps reach
    /// its neighbour.
    ///
    /// # Errors
    ///
    /// As [`load_rgba`](Self::load_rgba), and [`SpriteError::TooLarge`] if they do not fit one texture.
    pub fn load_atlas(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        images: &[AtlasImage<'_>],
        filter: SpriteFilter,
    ) -> Result<Vec<SpriteRegion>, SpriteError> {
        for image in images {
            if image.width == 0 || image.height == 0 {
                return Err(SpriteError::Empty);
            }
            let expected = image.width as usize * image.height as usize * 4;
            if image.rgba.len() != expected {
                return Err(SpriteError::WrongLength {
                    expected,
                    actual: image.rgba.len(),
                });
            }
        }
        let sizes: Vec<[u32; 2]> = images.iter().map(|i| [i.width, i.height]).collect();
        let max = device.limits().max_texture_dimension_2d;
        let Some(packed) = pack_atlas(&sizes, max) else {
            let widest = sizes.iter().map(|s| s[0]).max().unwrap_or(0);
            let tallest = sizes.iter().map(|s| s[1]).max().unwrap_or(0);
            return Err(SpriteError::TooLarge {
                width: widest,
                height: tallest,
                max,
            });
        };
        let rgba = compose_atlas(images, &packed);
        let image = self.load_rgba(device, queue, &rgba, packed.width, packed.height, filter)?;
        Ok(packed.regions(&sizes, image))
    }

    /// Decodes an encoded image (PNG, JPEG, WebP, …) and uploads it.
    ///
    /// # Errors
    ///
    /// [`SpriteError::Invalid`] if the bytes do not decode; otherwise as
    /// [`load_rgba`](Self::load_rgba).
    pub fn load_encoded(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bytes: &[u8],
        filter: SpriteFilter,
    ) -> Result<SpriteImageId, SpriteError> {
        let img = image::load_from_memory(bytes)
            .map_err(|_| SpriteError::Invalid)?
            .to_rgba8();
        let (w, h) = img.dimensions();
        self.load_rgba(device, queue, img.as_raw(), w, h, filter)
    }

    /// The size in pixels of a loaded image, or `None` for an id this renderer did not hand out.
    #[must_use]
    pub fn image_size(&self, id: SpriteImageId) -> Option<[u32; 2]> {
        self.images.get(id.0 as usize).map(|i| i.size)
    }

    /// Drops last frame's quads. Call once per frame before any [`queue`](Self::queue).
    pub fn begin_frame(&mut self) {
        self.world.clear();
        self.screen.clear();
        self.runs_world.clear();
        self.runs_screen.clear();
        self.overlay_layer = 0;
        self.clip = None;
    }

    /// What the screen sprites queued next are cut to: the rectangle `[min, max]` in window pixels with its
    /// corners rounded by `radii` (top left, top right, bottom right, bottom left; zero for square) — a UI
    /// node's image inside a node that clips (`ClipContent`, a scrolled list), with CSS's `border-radius` when
    /// it has one. `None` cuts nothing. World sprites ignore it. [`begin_frame`](Self::begin_frame) resets it.
    pub fn set_clip(&mut self, clip: Option<([Vec2; 2], Vec4)>) {
        self.clip =
            clip.map(|([lo, hi], r)| ([lo.x, lo.y, hi.x, hi.y], r.max(Vec4::ZERO).to_array()));
    }

    /// The overlay layer the screen sprites queued next are drawn in: a UI node's layer (its
    /// `ZIndex`) for the image of a node, which then sits over that layer's backgrounds and under
    /// its labels — an icon on a button of a raised panel, not under the panel. 0, the default, is
    /// where a screen sprite on no node always went. [`begin_frame`](Self::begin_frame) resets it.
    pub fn set_overlay_layer(&mut self, layer: i32) {
        self.overlay_layer = layer;
    }

    /// Adds one sprite to this frame.
    ///
    /// `model` is the entity's world matrix and is ignored in screen space; `view_proj` is the
    /// camera's (unjittered — see the module docs); `screen_size` is the target in pixels.
    ///
    /// A sprite with an unknown image, a non-positive size, a fully transparent tint, or a
    /// non-finite corner contributes nothing.
    pub fn queue(&mut self, sprite: &Sprite, model: Mat4, view_proj: Mat4, screen_size: Vec2) {
        let Some(image) = self.images.get(sprite.image.0 as usize) else {
            return;
        };
        let (filter, size) = (image.filter, image.size);
        let Some((mut instance, depth)) = place(sprite, model, view_proj, screen_size) else {
            return;
        };
        let linear = filter == SpriteFilter::Linear;
        let world = sprite.space.needs_world_transform();
        if let (false, Some((rect, radii))) = (world, self.clip) {
            instance.clip_rect = rect;
            instance.clip_radii = radii;
        }
        let list = if world {
            &mut self.world
        } else {
            &mut self.screen
        };
        let overlay = if world { 0 } else { self.overlay_layer };
        let mut push = |instance| {
            let seq = list.len() as u32;
            list.push(Queued {
                image: sprite.image.0,
                layer: sprite.layer,
                overlay,
                depth,
                seq,
                instance,
            });
        };
        match sprite.fill {
            SpriteFill::Slice { border, scale } => {
                slices(
                    sprite,
                    &instance,
                    border,
                    scale,
                    size,
                    |mut piece, outer| {
                        if linear {
                            // Only the frame's outside has a neighbour to keep out: inside, one piece
                            // goes on where the next begins.
                            let mut kept = piece.uv;
                            keep_within_part(&mut kept, &piece.corners, screen_size, size);
                            for ((uv, kept), outer) in piece.uv.iter_mut().zip(kept).zip(outer) {
                                if outer {
                                    *uv = kept;
                                }
                            }
                        }
                        push(piece);
                    },
                );
            }
            // The shader keeps each repeat within the part.
            SpriteFill::Tile { .. } => {
                instance.world_u[3] = if linear { 1.0 } else { 0.0 };
                push(instance);
            }
            SpriteFill::Stretch => {
                if linear {
                    keep_within_part(&mut instance.uv, &instance.corners, screen_size, size);
                }
                push(instance);
            }
        }
    }

    /// Sorts this frame's quads, uploads them, and groups them into draws.
    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        sort_world(&mut self.world);
        sort_screen(&mut self.screen);
        let total = self.world.len() + self.screen.len();
        if total == 0 {
            return;
        }
        let needed = u32::try_from(total).unwrap_or(u32::MAX);
        if needed > self.capacity {
            let mut capacity = self.capacity.max(1);
            while capacity < needed {
                capacity = capacity.saturating_mul(2);
            }
            self.buffer = Self::instance_buffer(device, capacity);
            self.capacity = capacity;
        }
        let instances: Vec<SpriteInstance> = self
            .world
            .iter()
            .chain(self.screen.iter())
            .map(|q| q.instance)
            .collect();
        queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&instances));
        self.runs_world = runs(&self.world, 0);
        self.runs_screen = runs(&self.screen, self.world.len() as u32);
    }

    /// Draws this frame's **world** sprites, depth-tested, into the HDR pass.
    ///
    /// Screen sprites are not drawn here: they go onto the final image after tone mapping,
    /// through `crate::overlay`. The pass needs a depth attachment, and [`upload`](Self::upload)
    /// must have run this frame.
    pub fn render<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        if self.runs_world.is_empty() {
            return;
        }
        pass.set_vertex_buffer(0, self.buffer.slice(..));
        pass.set_pipeline(&self.pipeline_world);
        pass.set_bind_group(1, &self.lights.1, &[]);
        self.draw_runs(pass, &self.runs_world);
    }

    /// What lit sprites are lit by this view: `scene` — the view's scene uniforms, the buffer its 3D
    /// passes read the lights, the sun and the camera from — the ambient ([`SpriteAmbient`]) and the
    /// occluders that shade them ([`OccluderEdges`]).
    pub fn set_lighting(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &wgpu::Buffer,
        ambient: Vec3,
        occluders: &OccluderEdges,
    ) {
        let count = occluders.edges.len().min(MAX_OCCLUDER_EDGES);
        queue.write_buffer(
            &self.ambient,
            0,
            bytemuck::cast_slice(&[ambient.x, ambient.y, ambient.z, count as f32]),
        );
        if count > 0 {
            queue.write_buffer(
                &self.occluder_edges,
                0,
                bytemuck::cast_slice(&occluders.edges[..count]),
            );
            let mut ids = occluders.ids[..count].to_vec();
            ids.resize(count.next_multiple_of(4), 0);
            queue.write_buffer(&self.occluder_ids, 0, bytemuck::cast_slice(&ids));
        }
        if self.lights.0 != *scene {
            self.lights = (
                scene.clone(),
                Self::lights_group(
                    device,
                    &self.lights_layout,
                    [
                        scene,
                        &self.ambient,
                        &self.occluder_edges,
                        &self.occluder_ids,
                    ],
                ),
            );
        }
    }

    fn lights_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        buffers: [&wgpu::Buffer; 4],
    ) -> wgpu::BindGroup {
        let entries: Vec<wgpu::BindGroupEntry<'_>> = buffers
            .iter()
            .enumerate()
            .map(|(i, b)| wgpu::BindGroupEntry {
                binding: i as u32,
                resource: b.as_entire_binding(),
            })
            .collect();
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Sprite Lights"),
            layout,
            entries: &entries,
        })
    }

    fn draw_runs(&self, pass: &mut wgpu::RenderPass<'_>, list: &[Run]) {
        for run in list {
            pass.set_bind_group(0, &self.images[run.image as usize].bind_group, &[]);
            pass.draw(0..6, run.start..run.end);
        }
    }

    /// Whether this frame has screen sprites for the overlay.
    pub(crate) fn has_overlay(&self) -> bool {
        !self.runs_screen.is_empty()
    }

    /// The overlay layers this frame's screen sprites are in, ascending.
    pub(crate) fn overlay_layers(&self) -> Vec<i32> {
        let mut out: Vec<i32> = self.runs_screen.iter().map(|r| r.overlay).collect();
        out.dedup();
        out
    }

    /// Draws one overlay layer's screen sprites onto the final image — [`crate::overlay`]'s middle
    /// step of that layer.
    pub(crate) fn render_overlay(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        layer: i32,
    ) {
        let runs: Vec<Run> = self
            .runs_screen
            .iter()
            .filter(|r| r.overlay == layer)
            .cloned()
            .collect();
        if runs.is_empty() {
            return;
        }
        pass.set_pipeline(&self.overlay.get(device, format));
        pass.set_vertex_buffer(0, self.buffer.slice(..));
        self.draw_runs(pass, &runs);
    }

    /// This frame's quad counts, `(world, screen)`.
    #[must_use]
    pub fn queued(&self) -> (usize, usize) {
        (self.world.len(), self.screen.len())
    }

    /// How many draw calls this frame costs, `(world, screen)` — one per run of consecutive
    /// sprites sharing an image, after the sort.
    #[must_use]
    pub fn draw_calls(&self) -> (usize, usize) {
        (self.runs_world.len(), self.runs_screen.len())
    }
}

/// The sprite's instance and its sort depth, or `None` if it draws nothing.
///
/// Pure arithmetic, so the placement — the part with the sign errors — is testable without a GPU.
fn place(
    sprite: &Sprite,
    model: Mat4,
    view_proj: Mat4,
    screen_size: Vec2,
) -> Option<(SpriteInstance, f32)> {
    if !(sprite.size.x > 0.0 && sprite.size.y > 0.0) || sprite.color.w <= 0.0 {
        return None;
    }
    // Image-space corners, (0, 0) the top-left: TL, TR, BL, BR — the order the shader expects.
    const CORNERS: [Vec2; 4] = [
        Vec2::new(0.0, 0.0),
        Vec2::new(1.0, 0.0),
        Vec2::new(0.0, 1.0),
        Vec2::new(1.0, 1.0),
    ];
    let mut corners = [[0.0f32; 4]; 4];
    let mut plane = [[0.0f32; 4]; 3];
    // A corner's offset from the anchor in image space (y down), turned clockwise as seen.
    let (sin, cos) = if sprite.rotation == 0.0 {
        (0.0, 1.0)
    } else {
        sprite.rotation.sin_cos()
    };
    let offset = |c: Vec2| {
        let o = (c - sprite.anchor) * sprite.size;
        Vec2::new(o.x * cos - o.y * sin, o.x * sin + o.y * cos)
    };
    let depth = match sprite.space {
        SpriteSpace::World => {
            let mvp = view_proj * model;
            let mut world = [Vec3::ZERO; 4];
            for ((out, c), w) in corners.iter_mut().zip(CORNERS).zip(world.iter_mut()) {
                // Image y grows down; the entity's local y grows up. This is the one flip.
                let local = offset(c) * Vec2::new(1.0, -1.0);
                *out = (mvp * Vec4::new(local.x, local.y, 0.0, 1.0)).to_array();
                *w = model.transform_point3(Vec3::new(local.x, local.y, 0.0));
            }
            // Where a lit sprite is, for its lights: a corner and the edges to its neighbours.
            plane = [
                world[0]
                    .extend(if sprite.lit { 1.0 } else { 0.0 })
                    .to_array(),
                (world[1] - world[0]).extend(0.0).to_array(),
                (world[2] - world[0]).extend(0.0).to_array(),
            ];
            let anchor = mvp * Vec4::new(0.0, 0.0, 0.0, 1.0);
            // NDC depth grows with distance under both of the engine's projections, so one key
            // serves perspective AND orthographic — where clip `w` is a constant 1 and would sort
            // nothing. Behind the camera counts as farthest; the clipper discards it anyway.
            if anchor.w > 0.0 {
                anchor.z / anchor.w
            } else {
                f32::INFINITY
            }
        }
        SpriteSpace::Screen { position } => {
            let size = Vec2::new(screen_size.x.max(1.0), screen_size.y.max(1.0));
            for (out, c) in corners.iter_mut().zip(CORNERS) {
                let px = position + offset(c);
                *out = [
                    px.x / size.x * 2.0 - 1.0,
                    1.0 - px.y / size.y * 2.0,
                    0.0,
                    1.0,
                ];
            }
            0.0
        }
    };
    if !corners.iter().flatten().all(|v| v.is_finite()) {
        return None;
    }
    let mut repeat = [0.0; 4];
    if let SpriteFill::Tile { size, offset } = sprite.fill {
        let (from, count) = (-offset / size, sprite.size / size);
        if !(size.x > 0.0 && size.y > 0.0 && from.is_finite() && count.is_finite()) {
            return None;
        }
        // A pattern scrolled for an hour is where it was a repeat ago: small numbers stay exact.
        let from = from - from.floor();
        let to = from + count;
        repeat = [from.x, from.y, to.x, to.y];
    }
    let [mut u0, mut v0, mut u1, mut v1] = sprite.uv_rect;
    let tiled = matches!(sprite.fill, SpriteFill::Tile { .. });
    // A repeated image is mirrored with its pattern, not each repeat in its place.
    match (tiled, sprite.flip_x) {
        (true, true) => repeat.swap(0, 2),
        (false, true) => std::mem::swap(&mut u0, &mut u1),
        _ => {}
    }
    match (tiled, sprite.flip_y) {
        (true, true) => repeat.swap(1, 3),
        (false, true) => std::mem::swap(&mut v0, &mut v1),
        _ => {}
    }
    let [world_origin, world_u, world_v] = plane;
    Some((
        SpriteInstance {
            corners,
            uv: [u0, v0, u1, v1],
            color: sprite.color.to_array(),
            world_origin,
            world_u,
            world_v,
            clip_rect: NO_CLIP,
            clip_radii: [0.0; 4],
            flash: sprite.flash.to_array(),
            repeat,
        },
        depth,
    ))
}

/// The nine pieces of a sliced sprite ([`SpriteFill::Slice`]) cut out of `whole`, the instance
/// [`place`] made of it; a piece with no area is left out. With each goes which of its edges — in the
/// order of `uv` — are the frame's outside.
///
/// Cut from the placed corners rather than placed one by one, so turning, perspective and the plane a
/// lit sprite is lit on are the whole sprite's. Linear in clip space before the divide, so exact.
fn slices(
    sprite: &Sprite,
    whole: &SpriteInstance,
    border: [f32; 4],
    scale: f32,
    image: [u32; 2],
    mut each: impl FnMut(SpriteInstance, [bool; 4]),
) {
    let [u0, v0, u1, v1] = sprite.uv_rect;
    let texels = Vec2::new(
        (u1 - u0).abs() * image[0] as f32,
        (v1 - v0).abs() * image[1] as f32,
    );
    let [left, top, right, bottom] = border.map(|b| if b > 0.0 { b } else { 0.0 });
    // Never more frame than the picture has.
    let fit = |a: f32, b: f32, most: f32| {
        let k = if a + b > most { most / (a + b) } else { 1.0 };
        (a * k, b * k)
    };
    let (left, right) = fit(left, right, texels.x);
    let (top, bottom) = fit(top, bottom, texels.y);
    let scale = if scale > 0.0 { scale } else { 0.0 };
    // One factor for all four sides: a corner keeps its shape.
    let shrink = (sprite.size.x / ((left + right) * scale))
        .min(sprite.size.y / ((top + bottom) * scale))
        .min(1.0);
    let px = scale * if shrink.is_finite() { shrink } else { 1.0 };
    // The cuts along one axis, as fractions of the quad and of the image's part; a mirrored
    // sprite's instance already runs backwards in the image, so its two sides change places.
    let cuts = |a: f32, b: f32, size: f32, texels: f32, flip: bool| {
        let (a, b) = if flip { (b, a) } else { (a, b) };
        (
            [0.0, a * px / size, 1.0 - b * px / size, 1.0],
            [0.0, a / texels, 1.0 - b / texels, 1.0],
        )
    };
    let (xs, us) = cuts(left, right, sprite.size.x, texels.x, sprite.flip_x);
    let (ys, vs) = cuts(top, bottom, sprite.size.y, texels.y, sprite.flip_y);
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let [tl, tr, bl, _] = whole.corners.map(Vec4::from_array);
    let (right_edge, down_edge) = (tr - tl, bl - tl);
    let (plane_u, plane_v) = (
        Vec4::from_array(whole.world_u),
        Vec4::from_array(whole.world_v),
    );
    for j in 0..3 {
        for i in 0..3 {
            let (x0, x1, y0, y1) = (xs[i], xs[i + 1], ys[j], ys[j + 1]);
            if !(x1 - x0 > 1e-6 && y1 - y0 > 1e-6) {
                continue;
            }
            let at = |x: f32, y: f32| (tl + right_edge * x + down_edge * y).to_array();
            let origin = Vec4::from_array(whole.world_origin) + plane_u * x0 + plane_v * y0;
            let piece = SpriteInstance {
                corners: [at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1)],
                uv: [
                    mix(whole.uv[0], whole.uv[2], us[i]),
                    mix(whole.uv[1], whole.uv[3], vs[j]),
                    mix(whole.uv[0], whole.uv[2], us[i + 1]),
                    mix(whole.uv[1], whole.uv[3], vs[j + 1]),
                ],
                world_origin: origin.to_array(),
                world_u: (plane_u * (x1 - x0)).to_array(),
                world_v: (plane_v * (y1 - y0)).to_array(),
                ..*whole
            };
            each(
                piece,
                [x0 <= 1e-6, y0 <= 1e-6, x1 >= 1.0 - 1e-6, y1 >= 1.0 - 1e-6],
            );
        }
    }
}

/// Pulls the edges of a **part** of a smoothly filtered image — a tile of a tileset, a frame of a
/// sheet — in to the centres of its outermost texels, so that the part is drawn from itself alone.
///
/// A bilinear sample taken at a part's edge is half the texel inside it and half the one outside:
/// the next tile of the tileset, the next frame of the sheet. Drawn larger than it is or at its own
/// size, every tile had a line of its neighbour along each edge — a map filled with one green tile
/// from a set of four showed red and blue on 1.6 % of the screen, in lines the length of the map
/// (Kazma, 2026-12-22). Half a texel in, the sample at the very edge is that texel and nothing
/// else. Drawn smaller, a mipmap is sampled and its texels are that many times as wide, so the
/// edge comes in by half of one of *those* (cells that start on a multiple of their size, as a
/// grid's do, are not mixed by the mipmaps themselves until they are one texel each).
///
/// An edge that is the image's own edge is left where it is: there is nothing beyond it, and the
/// sampler clamps. A part is never narrowed by more than half.
fn keep_within_part(uv: &mut [f32; 4], corners: &[[f32; 4]; 4], screen: Vec2, size: [u32; 2]) {
    let (width, height) = (size[0] as f32, size[1] as f32);
    if !(width > 0.0 && height > 0.0) {
        return;
    }
    // The quad's sides in pixels, top-left to top-right and to bottom-left.
    let pixel = |c: &[f32; 4]| {
        let w = if c[3].abs() > 1e-6 { c[3] } else { 1.0 };
        Vec2::new(c[0] / w * screen.x * 0.5, c[1] / w * screen.y * 0.5)
    };
    let across = (pixel(&corners[1]) - pixel(&corners[0])).length();
    let down = (pixel(&corners[2]) - pixel(&corners[0])).length();
    let [u0, v0, u1, v1] = uv;
    let (texels_u, texels_v) = ((*u1 - *u0).abs() * width, (*v1 - *v0).abs() * height);
    // Texels to a pixel along the tighter side; above one, the mipmap whose texels are the next
    // power of two as wide is among those sampled.
    let per_pixel = |texels: f32, pixels: f32| {
        if pixels > 1e-6 {
            texels / pixels
        } else {
            1.0
        }
    };
    let shrink = per_pixel(texels_u, across).max(per_pixel(texels_v, down));
    let texel = if shrink.is_finite() && shrink > 1.0 {
        2f32.powf(shrink.log2().ceil())
    } else {
        1.0
    };
    let pull = |a: &mut f32, b: &mut f32, extent: f32, texels: f32| {
        let by = (0.5 * texel).min(texels * 0.25) / extent;
        // Flipped, the larger coordinate comes first.
        let (low, high) = if *a <= *b { (a, b) } else { (b, a) };
        if *low > 1e-6 {
            *low += by;
        }
        if *high < 1.0 - 1e-6 {
            *high -= by;
        }
    };
    pull(u0, u1, width, texels_u);
    pull(v0, v1, height, texels_v);
}

/// Layer, then far to near, then queue order.
fn sort_world(list: &mut [Queued]) {
    list.sort_by(|a, b| {
        a.layer
            .cmp(&b.layer)
            .then(b.depth.total_cmp(&a.depth))
            .then(a.seq.cmp(&b.seq))
    });
}

/// Layer, then queue order.
fn sort_screen(list: &mut [Queued]) {
    list.sort_by(|a, b| {
        a.overlay
            .cmp(&b.overlay)
            .then(a.layer.cmp(&b.layer))
            .then(a.seq.cmp(&b.seq))
    });
}

/// Consecutive same-image stretches of a sorted list, offset by `base` into the buffer.
fn runs(list: &[Queued], base: u32) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    for (i, q) in list.iter().enumerate() {
        let i = base + i as u32;
        match out.last_mut() {
            Some(run) if run.image == q.image && run.overlay == q.overlay => run.end = i + 1,
            _ => out.push(Run {
                image: q.image,
                overlay: q.overlay,
                start: i,
                end: i + 1,
            }),
        }
    }
    out
}

/// One image for [`SpriteRenderer::load_atlas`]: straight-alpha sRGB RGBA8, rows top to bottom.
#[derive(Debug, Clone, Copy)]
pub struct AtlasImage<'a> {
    /// `width × height × 4` bytes.
    pub rgba: &'a [u8],
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
}

/// Where an image ended up in an atlas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpriteRegion {
    /// The atlas.
    pub image: SpriteImageId,
    /// The part of it holding this image, for [`Sprite::uv_rect`](crate::components::Sprite::uv_rect).
    pub uv_rect: [f32; 4],
    /// The image's own size in pixels.
    pub size: [u32; 2],
}

/// Margin around each image in an atlas: its edge repeated, enough for filtering and for the mipmaps down to
/// a quarter of the size.
const ATLAS_MARGIN: u32 = 4;

/// A packing: the texture's size and the top-left of each image, margin excluded.
#[derive(Debug, PartialEq)]
struct PackedAtlas {
    width: u32,
    height: u32,
    at: Vec<[u32; 2]>,
}

impl PackedAtlas {
    fn regions(&self, sizes: &[[u32; 2]], image: SpriteImageId) -> Vec<SpriteRegion> {
        let (w, h) = (self.width as f32, self.height as f32);
        self.at
            .iter()
            .zip(sizes)
            .map(|(&[x, y], &size)| SpriteRegion {
                image,
                uv_rect: [
                    x as f32 / w,
                    y as f32 / h,
                    (x + size[0]) as f32 / w,
                    (y + size[1]) as f32 / h,
                ],
                size,
            })
            .collect()
    }
}

/// Packs `sizes` into shelves, tallest first, in the smallest power-of-two square-ish texture they fit, up to
/// `max` a side. `None` if they do not fit.
fn pack_atlas(sizes: &[[u32; 2]], max: u32) -> Option<PackedAtlas> {
    let cell = |s: [u32; 2]| [s[0] + 2 * ATLAS_MARGIN, s[1] + 2 * ATLAS_MARGIN];
    let area: u64 = sizes
        .iter()
        .map(|&s| u64::from(cell(s)[0]) * u64::from(cell(s)[1]))
        .sum();
    let widest = sizes.iter().map(|&s| cell(s)[0]).max().unwrap_or(1);
    let mut width = ((area as f64).sqrt().ceil() as u32)
        .max(widest)
        .next_power_of_two();
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse((sizes[i][1], sizes[i][0])));
    while width <= max {
        let (mut x, mut y, mut shelf) = (0, 0, 0);
        let mut at = vec![[0, 0]; sizes.len()];
        for &i in &order {
            let [w, h] = cell(sizes[i]);
            if x + w > width {
                (x, y) = (0, y + shelf);
                shelf = 0;
            }
            at[i] = [x + ATLAS_MARGIN, y + ATLAS_MARGIN];
            x += w;
            shelf = shelf.max(h);
        }
        let height = (y + shelf).max(1).next_power_of_two();
        if height <= max {
            return Some(PackedAtlas { width, height, at });
        }
        width = width.checked_mul(2)?;
    }
    None
}

/// Draws the images into the packed texture, each edge repeated into its margin. The margin is the same image,
/// so its colour and alpha are what filtering at the edge should find.
fn compose_atlas(images: &[AtlasImage<'_>], packed: &PackedAtlas) -> Vec<u8> {
    let stride = packed.width as usize * 4;
    let mut out = vec![0u8; stride * packed.height as usize];
    for (image, &[x, y]) in images.iter().zip(&packed.at) {
        let (w, h) = (image.width as i64, image.height as i64);
        let m = i64::from(ATLAS_MARGIN);
        for dy in -m..h + m {
            for dx in -m..w + m {
                let from = (dy.clamp(0, h - 1) * w + dx.clamp(0, w - 1)) as usize * 4;
                let to_x = (i64::from(x) + dx) as usize;
                let to_y = (i64::from(y) + dy) as usize;
                let to = to_y * stride + to_x * 4;
                out[to..to + 4].copy_from_slice(&image.rgba[from..from + 4]);
            }
        }
    }
    out
}

/// One level of a mip chain.
struct MipLevel {
    rgba: Vec<u8>,
    width: u32,
    height: u32,
}

fn srgb_to_linear(c: u8) -> f32 {
    let c = f32::from(c) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0 + 0.5) as u8
}

/// The two conversions as tables: a mip chain is made whenever a game writes an image's pixels, every frame
/// for a minimap that turns, and `powf` per channel was most of it.
struct SrgbTables {
    linear: [f32; 256],
    /// The least linear value that is written as each byte.
    from: [f32; 256],
    /// The byte each of these many equal steps of linear light begins with.
    guess: [u8; SrgbTables::STEPS + 1],
}

impl SrgbTables {
    const STEPS: usize = 4096;

    fn get() -> &'static Self {
        static TABLES: std::sync::LazyLock<SrgbTables> = std::sync::LazyLock::new(|| SrgbTables {
            linear: std::array::from_fn(|c| srgb_to_linear(c as u8)),
            from: std::array::from_fn(|c| {
                let s = (c as f32 - 0.5) / 255.0;
                if s <= 0.04045 {
                    s / 12.92
                } else {
                    ((s + 0.055) / 1.055).powf(2.4)
                }
            }),
            guess: std::array::from_fn(|i| linear_to_srgb(i as f32 / SrgbTables::STEPS as f32)),
        });
        &TABLES
    }

    /// [`linear_to_srgb`].
    fn encode(&self, c: f32) -> u8 {
        let c = c.clamp(0.0, 1.0);
        let mut byte = self.guess[(c * Self::STEPS as f32) as usize];
        while byte < 255 && c >= self.from[usize::from(byte) + 1] {
            byte += 1;
        }
        byte
    }
}

/// Every level below the top, each a 2×2 average of the last. Colour is averaged weighted by alpha, or a
/// transparent neighbour's colour, usually black, would darken a soft edge; and in linear light, or a shrunken
/// checker would come out too dark.
fn mip_chain(rgba: &[u8], width: u32, height: u32) -> Vec<MipLevel> {
    let tables = SrgbTables::get();
    let mut levels: Vec<MipLevel> = Vec::new();
    let (mut w, mut h) = (width, height);
    while w > 1 || h > 1 {
        let source: &[u8] = levels.last().map_or(rgba, |l| &l.rgba);
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut out = Vec::with_capacity(nw as usize * nh as usize * 4);
        for y in 0..nh {
            for x in 0..nw {
                let texel = |sx: u32, sy: u32| {
                    let i = (sy.min(h - 1) as usize * w as usize + sx.min(w - 1) as usize) * 4;
                    [source[i], source[i + 1], source[i + 2], source[i + 3]]
                };
                // Four alike are their own average, as most of a painted picture's are.
                let first = texel(x * 2, y * 2);
                if first == texel(x * 2 + 1, y * 2)
                    && first == texel(x * 2, y * 2 + 1)
                    && first == texel(x * 2 + 1, y * 2 + 1)
                {
                    out.extend(first);
                    continue;
                }
                let (mut sum, mut alpha) = ([0.0f32; 3], 0.0f32);
                let (mut sum_plain, mut samples) = ([0.0f32; 3], 0.0f32);
                for sy in [y * 2, y * 2 + 1] {
                    for sx in [x * 2, x * 2 + 1] {
                        let t = texel(sx, sy);
                        let a = f32::from(t[3]) / 255.0;
                        for c in 0..3 {
                            let v = tables.linear[usize::from(t[c])];
                            sum[c] += v * a;
                            sum_plain[c] += v;
                        }
                        alpha += a;
                        samples += 1.0;
                    }
                }
                for c in 0..3 {
                    // Wholly transparent: nothing weights it, so keep what is there for the next level's edge.
                    let v = if alpha > 0.0 {
                        sum[c] / alpha
                    } else {
                        sum_plain[c] / samples
                    };
                    out.push(tables.encode(v));
                }
                out.push((alpha / samples * 255.0 + 0.5) as u8);
            }
        }
        levels.push(MipLevel {
            rgba: out,
            width: nw,
            height: nh,
        });
        (w, h) = (nw, nh);
    }
    levels
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_math::{Quat, Vec3};

    /// The chain goes down to one pixel, odd sizes included, and each level is the size it says.
    #[test]
    fn a_mip_chain_goes_down_to_one_pixel() {
        let rgba = vec![255u8; 5 * 3 * 4];
        let levels = mip_chain(&rgba, 5, 3);
        let sizes: Vec<[u32; 2]> = levels.iter().map(|l| [l.width, l.height]).collect();
        assert_eq!(sizes, [[2, 1], [1, 1]]);
        for l in &levels {
            assert_eq!(l.rgba.len(), (l.width * l.height * 4) as usize);
        }
        assert!(mip_chain(&[1, 2, 3, 4], 1, 1).is_empty());
    }

    /// The tables write what the formula does, but for a value on the line between two bytes; and every
    /// byte comes back as itself, so four texels alike may be copied.
    #[test]
    fn the_srgb_tables_are_the_formula() {
        let tables = SrgbTables::get();
        let mut off = 0;
        for i in 0..=1_000_000 {
            let c = i as f32 / 1_000_000.0;
            let (a, b) = (tables.encode(c), linear_to_srgb(c));
            assert!(a.abs_diff(b) <= 1, "{c}: {a} {b}");
            off += u32::from(a != b);
        }
        assert!(off < 20, "{off} of a million");
        for c in 0..=255 {
            assert_eq!(tables.encode(srgb_to_linear(c)), c);
        }
        assert_eq!((tables.encode(-1.0), tables.encode(2.0)), (0, 255));
    }

    /// What writing an image's pixels costs in mips: `cargo test --release -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement"]
    fn what_a_mip_chain_costs() {
        let noise = |i: u32| (i.wrapping_mul(2_654_435_761) >> 24) as u8;
        for (what, flat) in [("flat", 16u32), ("noise", 1)] {
            let rgba: Vec<u8> = (0..256 * 256u32)
                .flat_map(|i| {
                    let cell = i / 256 / flat * 256 + i % 256 / flat;
                    [noise(cell), noise(cell + 7), noise(cell + 99), 255]
                })
                .collect();
            let start = std::time::Instant::now();
            for _ in 0..200 {
                std::hint::black_box(mip_chain(std::hint::black_box(&rgba), 256, 256));
            }
            println!("{what}: {:?}", start.elapsed() / 200);
        }
    }

    /// **A soft edge does not go dark.** Red beside transparent black is half-transparent red, not half-dark
    /// red, which is what plain averaging gives and what draws as a dark halo around every shrunken cut-out.
    #[test]
    fn a_transparent_neighbour_does_not_darken_the_colour() {
        let rgba = [255, 0, 0, 255, 0, 0, 0, 0];
        let level = &mip_chain(&rgba, 2, 1)[0];
        assert_eq!(&level.rgba[..3], &[255, 0, 0], "the colour survives");
        assert!(
            (i32::from(level.rgba[3]) - 128).abs() <= 1,
            "alpha {}",
            level.rgba[3]
        );
    }

    /// **Averaging is in linear light.** A black and white checker shrinks to what looks like its average,
    /// 188 in sRGB, not the 128 that averaging the encoded numbers gives.
    #[test]
    fn a_checker_shrinks_to_its_real_brightness() {
        let rgba = [0, 0, 0, 255, 255, 255, 255, 255];
        let level = &mip_chain(&rgba, 2, 1)[0];
        assert!(
            (i32::from(level.rgba[0]) - 188).abs() <= 1,
            "{}",
            level.rgba[0]
        );
    }

    fn overlap(a: ([u32; 2], [u32; 2]), b: ([u32; 2], [u32; 2])) -> bool {
        let m = ATLAS_MARGIN;
        let (ax, ay, aw, ah) = (a.0[0], a.0[1], a.1[0] + 2 * m, a.1[1] + 2 * m);
        let (bx, by, bw, bh) = (b.0[0], b.0[1], b.1[0] + 2 * m, b.1[1] + 2 * m);
        ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah
    }

    /// Nothing overlaps, margins included, everything is inside, across a spread of sizes.
    #[test]
    fn an_atlas_packs_without_overlap() {
        let sizes: Vec<[u32; 2]> = (0..40)
            .map(|i| [8 + (i * 37) % 90, 8 + (i * 53) % 70])
            .collect();
        let packed = pack_atlas(&sizes, 4096).expect("fits");
        assert!(packed.width.is_power_of_two() && packed.height.is_power_of_two());
        for (i, (&at, &size)) in packed.at.iter().zip(&sizes).enumerate() {
            assert!(at[0] >= ATLAS_MARGIN && at[1] >= ATLAS_MARGIN, "{i}");
            assert!(at[0] + size[0] + ATLAS_MARGIN <= packed.width, "{i}");
            assert!(at[1] + size[1] + ATLAS_MARGIN <= packed.height, "{i}");
            for (j, (&other_at, &other_size)) in packed.at.iter().zip(&sizes).enumerate().take(i) {
                assert!(!overlap((at, size), (other_at, other_size)), "{i} and {j}");
            }
        }
        assert_eq!(pack_atlas(&[[5000, 5000]], 4096), None);
        assert_eq!(
            pack_atlas(&[[3000, 3000], [3000, 3000], [3000, 3000]], 4096),
            None
        );
    }

    /// Each image lands where its region says, and its edge is repeated into the margin.
    #[test]
    fn composing_puts_each_image_where_its_region_says() {
        let red = [255u8, 0, 0, 255].repeat(4);
        let blue = [0u8, 0, 255, 255].repeat(9);
        let images = [
            AtlasImage {
                rgba: &red,
                width: 2,
                height: 2,
            },
            AtlasImage {
                rgba: &blue,
                width: 3,
                height: 3,
            },
        ];
        let sizes = [[2, 2], [3, 3]];
        let packed = pack_atlas(&sizes, 256).unwrap();
        let rgba = compose_atlas(&images, &packed);
        let at = |x: u32, y: u32| {
            let i = (y * packed.width + x) as usize * 4;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        let [rx, ry] = packed.at[0];
        let [bx, by] = packed.at[1];
        assert_eq!(at(rx, ry), [255, 0, 0, 255]);
        assert_eq!(at(rx + 1, ry + 1), [255, 0, 0, 255]);
        assert_eq!(at(bx + 2, by + 2), [0, 0, 255, 255]);
        assert_eq!(
            at(rx - ATLAS_MARGIN, ry - ATLAS_MARGIN),
            [255, 0, 0, 255],
            "the margin repeats the edge"
        );
        assert_eq!(at(bx + 2 + ATLAS_MARGIN, by), [0, 0, 255, 255]);

        let regions = packed.regions(&sizes, SpriteImageId(7));
        assert_eq!(regions[0].image, SpriteImageId(7));
        assert_eq!(regions[1].size, [3, 3]);
        let u = regions[0].uv_rect;
        assert_eq!(u[0], rx as f32 / packed.width as f32);
        assert_eq!(u[3], (ry + 2) as f32 / packed.height as f32);
    }

    #[test]
    fn placeholders_are_distinct_and_far_from_issued_ids() {
        assert_ne!(SpriteImageId::placeholder(0), SpriteImageId::placeholder(1));
        assert!(SpriteImageId::placeholder(1000) > SpriteImageId(1_000_000));
    }

    const SCREEN: Vec2 = Vec2::new(200.0, 100.0);

    fn ndc_to_px(c: [f32; 4]) -> Vec2 {
        Vec2::new(
            (c[0] / c[3] + 1.0) * 0.5 * SCREEN.x,
            (1.0 - c[1] / c[3]) * 0.5 * SCREEN.y,
        )
    }

    /// Screen sprites land in pixels where the arithmetic says, with y flipped exactly once.
    #[test]
    fn a_screen_sprite_covers_its_pixel_box() {
        let s = Sprite::screen(
            SpriteImageId(0),
            Vec2::new(20.0, 10.0),
            Vec2::new(50.0, 30.0),
        );
        let (inst, depth) = place(&s, Mat4::IDENTITY, Mat4::IDENTITY, SCREEN).unwrap();
        assert_eq!(depth, 0.0);
        let px: Vec<Vec2> = inst.corners.iter().map(|&c| ndc_to_px(c)).collect();
        assert!(
            (px[0] - Vec2::new(50.0, 30.0)).length() < 1e-4,
            "top-left {:?}",
            px[0]
        );
        assert!(
            (px[1] - Vec2::new(70.0, 30.0)).length() < 1e-4,
            "top-right {:?}",
            px[1]
        );
        assert!(
            (px[2] - Vec2::new(50.0, 40.0)).length() < 1e-4,
            "bottom-left {:?}",
            px[2]
        );
        assert!(
            (px[3] - Vec2::new(70.0, 40.0)).length() < 1e-4,
            "bottom-right {:?}",
            px[3]
        );
        // In NDC the top must be ABOVE the bottom — the assertion a missing flip fails.
        assert!(inst.corners[0][1] > inst.corners[2][1]);
    }

    /// **A tile mirrored and turned still covers its own cell**, whichever of the eight ways it
    /// sits, and one quarter turn clockwise takes the image's top-left corner to the cell's
    /// top-right. (Turned about its top-left corner, where an upright tile hangs, it would land in
    /// the neighbouring cell.)
    #[test]
    fn a_turned_tile_covers_its_cell() {
        use crate::components::{TileTransform, Tilemap};
        let mut map = Tilemap::new(SpriteImageId(0), 1, 1, 2, 2, Vec2::new(2.0, 2.0));
        map.set(1, 1, Some(0));
        // Cell (1, 1) of 2 × 2 tiles: x 2..4, y −4..−2 in the map's plane.
        let corners_of = |map: &Tilemap| {
            let (offset, tile) = map.tile_sprites().next().unwrap();
            let model = Mat4::from_translation(offset.extend(0.0));
            let (inst, _) = place(&tile, model, Mat4::IDENTITY, SCREEN).unwrap();
            inst.corners.map(|c| Vec2::new(c[0], c[1]))
        };
        for n in 0..8 {
            map.set_transform(1, 1, TileTransform::variant(n));
            let c = corners_of(&map);
            let lo = c.iter().fold(Vec2::splat(f32::MAX), |a, b| a.min(*b));
            let hi = c.iter().fold(Vec2::splat(f32::MIN), |a, b| a.max(*b));
            assert!(
                (lo - Vec2::new(2.0, -4.0)).length() < 1e-4
                    && (hi - Vec2::new(4.0, -2.0)).length() < 1e-4,
                "variant {n} left its cell: {lo:?}..{hi:?}"
            );
        }
        map.set_transform(1, 1, TileTransform::turned(1));
        let c = corners_of(&map);
        assert!(
            (c[0] - Vec2::new(4.0, -2.0)).length() < 1e-4,
            "top-left went to {:?}",
            c[0]
        );
        assert!((c[1] - Vec2::new(4.0, -4.0)).length() < 1e-4, "{:?}", c[1]);
    }

    /// `rotation` is CSS's `rotate` about the anchor: a 40 × 4 line anchored at its left middle and
    /// turned a quarter points DOWN the screen (clockwise as seen), its start still at the anchor; a world
    /// sprite turns the same way as seen from in front, in its own plane.
    #[test]
    fn rotation_turns_the_quad_clockwise_about_its_anchor() {
        let line = Sprite::screen(
            SpriteImageId(0),
            Vec2::new(40.0, 4.0),
            Vec2::new(100.0, 100.0),
        )
        .with_anchor(Vec2::new(0.0, 0.5))
        .with_rotation(std::f32::consts::FRAC_PI_2);
        let (inst, _) = place(&line, Mat4::IDENTITY, Mat4::IDENTITY, SCREEN).unwrap();
        let px: Vec<Vec2> = inst.corners.iter().map(|&c| ndc_to_px(c)).collect();
        // Top-left / top-right (image space) are now on the right of the line, 2 px off its axis.
        assert!(
            (px[0] - Vec2::new(102.0, 100.0)).length() < 1e-3,
            "top-left {:?}",
            px[0]
        );
        assert!(
            (px[1] - Vec2::new(102.0, 140.0)).length() < 1e-3,
            "top-right {:?}",
            px[1]
        );
        assert!(
            (px[2] - Vec2::new(98.0, 100.0)).length() < 1e-3,
            "bottom-left {:?}",
            px[2]
        );
        assert!(
            (px[3] - Vec2::new(98.0, 140.0)).length() < 1e-3,
            "bottom-right {:?}",
            px[3]
        );
        // Unturned, the same sprite is where it was.
        let (flat, _) = place(
            &line.clone().with_rotation(0.0),
            Mat4::IDENTITY,
            Mat4::IDENTITY,
            SCREEN,
        )
        .unwrap();
        assert!((ndc_to_px(flat.corners[1]) - Vec2::new(140.0, 98.0)).length() < 1e-3);
        // A world sprite, seen from +Z: its top-right corner turns from (1, 1) to (1, −1).
        let card = Sprite::world(SpriteImageId(0), Vec2::new(2.0, 2.0))
            .with_rotation(std::f32::consts::FRAC_PI_2);
        let (inst, _) = place(&card, Mat4::IDENTITY, Mat4::IDENTITY, SCREEN).unwrap();
        let tr = Vec2::new(inst.corners[1][0], inst.corners[1][1]);
        assert!((tr - Vec2::new(1.0, -1.0)).length() < 1e-5, "{tr:?}");
        assert!(
            inst.world_u[1] < -1.9,
            "the image's right runs down the world: {:?}",
            inst.world_u
        );
    }

    /// The anchor moves the box by its fraction of the size, on each axis separately.
    #[test]
    fn the_anchor_is_a_fraction_of_the_size_per_axis() {
        let s = Sprite::screen(
            SpriteImageId(0),
            Vec2::new(20.0, 10.0),
            Vec2::new(50.0, 30.0),
        )
        .with_anchor(Vec2::new(0.5, 1.0));
        let (inst, _) = place(&s, Mat4::IDENTITY, Mat4::IDENTITY, SCREEN).unwrap();
        // Centred horizontally (10 px left), standing on the point (10 px up).
        assert!((ndc_to_px(inst.corners[0]) - Vec2::new(40.0, 20.0)).length() < 1e-4);
    }

    /// A world sprite lies in the entity's XY plane with its image top at +Y, and follows the
    /// entity's translation, rotation and scale.
    #[test]
    fn a_world_sprite_follows_the_entity_transform_with_y_up() {
        let s = Sprite::world(SpriteImageId(0), Vec2::new(2.0, 4.0));
        let model = Mat4::from_scale_rotation_translation(
            Vec3::new(3.0, 1.0, 1.0),
            Quat::IDENTITY,
            Vec3::new(10.0, 0.0, -5.0),
        );
        let (inst, _) = place(&s, model, Mat4::IDENTITY, SCREEN).unwrap();
        let p = |i: usize| Vec3::new(inst.corners[i][0], inst.corners[i][1], inst.corners[i][2]);
        // Centred: the 2×4 quad spans x ±1 (×3 scale = ±3) and y ±2, on the z = −5 plane.
        assert!(
            (p(0) - Vec3::new(7.0, 2.0, -5.0)).length() < 1e-5,
            "top-left {}",
            p(0)
        );
        assert!(
            (p(3) - Vec3::new(13.0, -2.0, -5.0)).length() < 1e-5,
            "bottom-right {}",
            p(3)
        );

        // A quarter turn about Z takes the image's top (+Y) to −X.
        let turned = Mat4::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let (inst, _) = place(
            &s.with_anchor(Vec2::new(0.5, 0.0)),
            turned,
            Mat4::IDENTITY,
            SCREEN,
        )
        .unwrap();
        let mid_top = (Vec4::from(inst.corners[0]) + Vec4::from(inst.corners[1])) * 0.5;
        assert!(
            mid_top.truncate().length() < 1e-5,
            "the anchored top edge stays on the origin"
        );
        let mid_bottom = (Vec4::from(inst.corners[2]) + Vec4::from(inst.corners[3])) * 0.5;
        assert!(
            (mid_bottom.x - 4.0).abs() < 1e-5,
            "the bottom swings to +X: {mid_bottom}"
        );
    }

    /// Depth is a usable sort key under an orthographic camera, where clip `w` is constant.
    #[test]
    fn orthographic_depth_still_orders_sprites_by_distance() {
        let proj = Mat4::orthographic_rh(-10.0, 10.0, -10.0, 10.0, 0.1, 100.0);
        let view = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO, Vec3::Y);
        let vp = proj * view;
        let s = Sprite::world(SpriteImageId(0), Vec2::ONE);
        let at = |z: f32| {
            place(
                &s,
                Mat4::from_translation(Vec3::new(0.0, 0.0, z)),
                vp,
                SCREEN,
            )
            .unwrap()
            .1
        };
        assert!(
            at(-3.0) > at(0.0) && at(0.0) > at(2.0),
            "farther must sort larger"
        );
    }

    /// The corners of a quad `pixels` across and down on a 1000 × 1000 screen.
    fn quad(pixels: f32) -> [[f32; 4]; 4] {
        let ndc = pixels / 1000.0 * 2.0;
        [
            [0.0, 0.0, 0.0, 1.0],
            [ndc, 0.0, 0.0, 1.0],
            [0.0, -ndc, 0.0, 1.0],
            [ndc, -ndc, 0.0, 1.0],
        ]
    }

    /// The share of a bilinear sample at `u` (in texels of a level whose texels are `texel` wide)
    /// that comes from outside the texels `from..to`.
    fn outside(u: f32, from: f32, to: f32, texel: f32) -> f32 {
        // The two texels the sample blends: the ones whose centres bracket it.
        let at = u / texel - 0.5;
        let (left, share) = (at.floor(), at - at.floor());
        let inside = |i: f32| (i + 0.5) * texel > from && (i + 0.5) * texel < to;
        (if inside(left) { 0.0 } else { 1.0 - share })
            + (if inside(left + 1.0) { 0.0 } else { share })
    }

    /// **A tile is drawn from its own texels.** The second cell of a 4 × 4 tileset of 64-texel
    /// cells, drawn larger than it is and smaller: at every pixel centre along the quad, none of
    /// the bilinear sample comes from the cells beside it — at the mipmap level that size
    /// samples. Left as the cell's own rectangle, the samples at both edges are part neighbour.
    /// (Drawn at exactly its own size, or a whole power of two smaller, on whole pixels it never
    /// was: every sample is then a texel's centre. The sizes here are none of those.)
    #[test]
    fn a_part_of_a_filtered_image_is_sampled_from_within_itself() {
        const SCREEN: Vec2 = Vec2::new(1000.0, 1000.0);
        let cell = [0.25, 0.25, 0.5, 0.5];
        // The third and fourth are sampled from the mipmap of four-texel texels: half a texel of
        // the image itself is not enough there, and at 30 pixels it shows.
        for (pixels, level_texel) in [
            (96.0, 1.0),
            (70.0, 1.0),
            (20.0, 4.0),
            (30.0, 4.0),
            (40.0, 2.0),
        ] {
            let leak = |uv: [f32; 4]| {
                (0..pixels as u32)
                    .map(|i| {
                        // The texture coordinate at the centre of pixel `i`, in level-0 texels.
                        let t = (i as f32 + 0.5) / pixels;
                        let u = (uv[0] + (uv[2] - uv[0]) * t) * 256.0;
                        outside(u, 64.0, 128.0, level_texel)
                    })
                    .fold(0.0f32, f32::max)
            };
            assert!(
                leak(cell) > 0.02,
                "the test's premise: at {pixels} px the bare cell takes {} of its edge from a neighbour",
                leak(cell)
            );
            let mut kept = cell;
            keep_within_part(&mut kept, &quad(pixels), SCREEN, [256, 256]);
            assert!(
                leak(kept) < 1e-4,
                "at {pixels} px the neighbours still give {} of an edge sample: {kept:?}",
                leak(kept)
            );
            // Not narrowed more than that takes: a texel of the level sampled at most, each side.
            assert!(
                kept[0] - cell[0] <= level_texel / 256.0 + 1e-6 && kept[0] > cell[0],
                "at {pixels} px the left edge came in by {} texels",
                (kept[0] - cell[0]) * 256.0
            );
        }
    }

    /// The whole image is left as it is, an edge on the image's border stays there, a flipped
    /// part is pulled in the right way round, and a part of a texel or two is not narrowed away.
    #[test]
    fn only_edges_with_a_neighbour_beyond_them_are_pulled_in() {
        const SCREEN: Vec2 = Vec2::new(1000.0, 1000.0);
        let mut whole = [0.0, 0.0, 1.0, 1.0];
        keep_within_part(&mut whole, &quad(64.0), SCREEN, [256, 256]);
        assert_eq!(whole, [0.0, 0.0, 1.0, 1.0]);

        // The top-left cell: its left and top edges are the image's.
        let mut corner = [0.0, 0.0, 0.25, 0.25];
        keep_within_part(&mut corner, &quad(64.0), SCREEN, [256, 256]);
        assert_eq!(&corner[..2], &[0.0, 0.0]);
        assert!(
            (corner[2] - (0.25 - 0.5 / 256.0)).abs() < 1e-6,
            "{corner:?}"
        );

        // Flipped left to right: u runs from the cell's right edge to its left.
        let mut flipped = [0.5, 0.25, 0.25, 0.5];
        keep_within_part(&mut flipped, &quad(64.0), SCREEN, [256, 256]);
        assert!(
            flipped[0] < 0.5 && flipped[2] > 0.25 && flipped[0] > flipped[2],
            "{flipped:?}"
        );

        // A part one texel wide keeps half of itself.
        let mut sliver = [0.25, 0.25, 0.25 + 1.0 / 256.0, 0.5];
        keep_within_part(&mut sliver, &quad(64.0), SCREEN, [256, 256]);
        assert!(
            (sliver[2] - sliver[0]) * 256.0 >= 0.5 - 1e-4,
            "a texel-wide part was narrowed to {} texels",
            (sliver[2] - sliver[0]) * 256.0
        );
    }

    #[test]
    fn flips_swap_the_uv_edges_and_leave_the_corners_alone() {
        let s = Sprite::screen(SpriteImageId(0), Vec2::ONE, Vec2::ZERO)
            .with_uv_rect([0.1, 0.2, 0.3, 0.4]);
        let (plain, _) = place(&s, Mat4::IDENTITY, Mat4::IDENTITY, SCREEN).unwrap();
        let (flipped, _) = place(
            &s.with_flip(true, true),
            Mat4::IDENTITY,
            Mat4::IDENTITY,
            SCREEN,
        )
        .unwrap();
        assert_eq!(plain.uv, [0.1, 0.2, 0.3, 0.4]);
        assert_eq!(flipped.uv, [0.3, 0.4, 0.1, 0.2]);
        assert_eq!(plain.corners, flipped.corners);
    }

    /// A pattern starts at the quad's corner, moves with its offset, is counted in repeats, and a
    /// mirrored one runs backwards over the same part of the image.
    #[test]
    fn a_tiled_sprite_counts_its_repeats() {
        let s = Sprite::screen(SpriteImageId(0), Vec2::new(100.0, 40.0), Vec2::ZERO)
            .with_uv_rect([0.0, 0.0, 0.5, 1.0])
            .tiled(Vec2::new(20.0, 16.0), Vec2::ZERO);
        let of = |s: &Sprite| place(s, Mat4::IDENTITY, Mat4::IDENTITY, SCREEN).unwrap().0;
        assert_eq!(of(&s).repeat, [0.0, 0.0, 5.0, 2.5]);
        assert_eq!(of(&s).uv, s.uv_rect);
        // Five right is a quarter of a repeat: the corner shows what was that far left of it.
        let moved = s
            .clone()
            .tiled(Vec2::new(20.0, 16.0), Vec2::new(5.0 + 20.0 * 1000.0, 0.0));
        assert!((of(&moved).repeat[0] - 0.75).abs() < 1e-3);
        assert!((of(&moved).repeat[2] - 5.75).abs() < 1e-3);
        let flipped = of(&s.clone().with_flip(true, false));
        assert_eq!(flipped.repeat, [5.0, 0.0, 0.0, 2.5]);
        assert_eq!(flipped.uv, s.uv_rect);
        let none = s.tiled(Vec2::ZERO, Vec2::ZERO);
        assert!(place(&none, Mat4::IDENTITY, Mat4::IDENTITY, SCREEN).is_none());
        let plain = Sprite::screen(SpriteImageId(0), Vec2::ONE, Vec2::ZERO);
        assert_eq!(of(&plain).repeat, [0.0; 4]);
    }

    fn cut(s: &Sprite, image: [u32; 2]) -> Vec<(SpriteInstance, [bool; 4])> {
        let SpriteFill::Slice { border, scale } = s.fill else {
            panic!("not sliced")
        };
        let (whole, _) = place(s, Mat4::IDENTITY, Mat4::IDENTITY, SCREEN).unwrap();
        let mut out = Vec::new();
        slices(s, &whole, border, scale, image, |p, o| out.push((p, o)));
        out
    }

    /// A frame's corners are the image's corners at the scale asked for; a box too small for them has
    /// them smaller; a mirrored one has its sides changed over; an edge of no width is no piece.
    #[test]
    fn a_sliced_sprites_corners_keep_their_size() {
        let s = Sprite::screen(
            SpriteImageId(0),
            Vec2::new(200.0, 100.0),
            Vec2::new(10.0, 20.0),
        )
        .sliced([4.0, 6.0, 8.0, 2.0], 3.0);
        let close = |a: Vec2, b: Vec2| (a - b).length() < 1e-2;
        let nine = cut(&s, [32, 32]);
        assert_eq!(nine.len(), 9);
        let (first, outer) = &nine[0];
        assert_eq!(*outer, [true, true, false, false]);
        assert!(close(ndc_to_px(first.corners[0]), Vec2::new(10.0, 20.0)));
        assert!(close(ndc_to_px(first.corners[3]), Vec2::new(22.0, 38.0)));
        assert_eq!(first.uv, [0.0, 0.0, 4.0 / 32.0, 6.0 / 32.0]);
        let (last, _) = &nine[8];
        assert!(close(ndc_to_px(last.corners[0]), Vec2::new(186.0, 114.0)));
        assert!(close(ndc_to_px(last.corners[3]), Vec2::new(210.0, 120.0)));

        // Half as tall as its frame needs: every side is halved, not only the tall ones.
        let mut small = s.clone();
        small.size.y = 12.0;
        let nine = cut(&small, [32, 32]);
        assert!(close(
            ndc_to_px(nine[0].0.corners[3]),
            Vec2::new(16.0, 29.0)
        ));

        // Mirrored, the 8-pixel side is on the left, and is drawn from the image's right edge in.
        let mirrored = cut(&s.clone().with_flip(true, false), [32, 32]);
        let first = &mirrored[0].0;
        assert!(close(ndc_to_px(first.corners[3]), Vec2::new(34.0, 38.0)));
        assert_eq!((first.uv[0], first.uv[2]), (1.0, 0.75));

        let sides = s.sliced([4.0, 0.0, 4.0, 0.0], 1.0);
        assert_eq!(cut(&sides, [32, 32]).len(), 3);
    }

    #[test]
    fn degenerate_sprites_draw_nothing() {
        let base = Sprite::world(SpriteImageId(0), Vec2::ONE);
        let mut zero = base.clone();
        zero.size = Vec2::new(0.0, 1.0);
        let mut nan = base.clone();
        nan.size = Vec2::new(f32::NAN, 1.0);
        let clear = base.clone().with_color(Vec4::new(1.0, 1.0, 1.0, 0.0));
        let broken = Mat4::from_translation(Vec3::new(f32::INFINITY, 0.0, 0.0));
        for (label, s, m) in [
            ("zero size", &zero, Mat4::IDENTITY),
            ("NaN size", &nan, Mat4::IDENTITY),
            ("transparent", &clear, Mat4::IDENTITY),
            ("infinite transform", &base, broken),
        ] {
            assert!(
                place(s, m, Mat4::IDENTITY, SCREEN).is_none(),
                "{label} drew something"
            );
        }
    }

    fn q(image: u32, layer: i32, depth: f32, seq: u32) -> Queued {
        Queued {
            image,
            layer,
            overlay: 0,
            depth,
            seq,
            instance: SpriteInstance::default_zeroed(),
        }
    }

    impl SpriteInstance {
        fn default_zeroed() -> Self {
            bytemuck::Zeroable::zeroed()
        }
    }

    /// Layer beats depth, depth goes far to near, and equal keys keep queue order.
    #[test]
    fn world_sort_is_layer_then_far_to_near_then_queue_order() {
        let mut list = vec![
            q(0, 1, 0.9, 0),
            q(1, 0, 0.2, 1),
            q(2, 0, 0.8, 2),
            q(3, 0, 0.2, 3),
        ];
        sort_world(&mut list);
        let order: Vec<u32> = list.iter().map(|q| q.image).collect();
        assert_eq!(order, vec![2, 1, 3, 0]);
    }

    #[test]
    fn screen_sort_ignores_depth() {
        let mut list = vec![q(0, 2, 0.0, 0), q(1, -1, 0.0, 1), q(2, 2, 0.0, 2)];
        sort_screen(&mut list);
        let order: Vec<u32> = list.iter().map(|q| q.image).collect();
        assert_eq!(order, vec![1, 0, 2]);
    }

    /// Consecutive same-image sprites share a draw; an interleaved image splits them, because the
    /// paint order is the sort's and batching must not reorder it.
    #[test]
    fn runs_merge_neighbours_and_never_reorder() {
        let list = vec![
            q(5, 0, 0.0, 0),
            q(5, 0, 0.0, 1),
            q(7, 0, 0.0, 2),
            q(5, 0, 0.0, 3),
        ];
        assert_eq!(
            runs(&list, 10),
            vec![
                Run {
                    image: 5,
                    overlay: 0,
                    start: 10,
                    end: 12
                },
                Run {
                    image: 7,
                    overlay: 0,
                    start: 12,
                    end: 13
                },
                Run {
                    image: 5,
                    overlay: 0,
                    start: 13,
                    end: 14
                },
            ]
        );
        assert!(runs(&[], 0).is_empty());
    }

    /// A scene saved before images had normal maps reads as flat; one with a map keeps it.
    #[test]
    fn an_image_name_carries_its_normal_map_and_an_old_one_reads_flat() {
        let old: ImageName =
            ron::from_str(r#"(path: "wall.png", filter: Linear)"#).expect("an old name reads");
        assert_eq!(old, ImageName::new("wall.png", SpriteFilter::Linear));
        let mapped = ImageName {
            normal_map: Some("wall_n.png".into()),
            ..old.clone()
        };
        let back: ImageName = ron::from_str(&ron::to_string(&mapped).unwrap()).unwrap();
        assert_eq!(back.normal_map.as_deref(), Some("wall_n.png"));
        assert_ne!(back, old, "with a normal map, another image");
    }

    #[test]
    fn the_instance_is_the_thirteen_vec4s_the_shader_reads() {
        assert_eq!(std::mem::size_of::<SpriteInstance>(), 208);
        assert_eq!(std::mem::offset_of!(SpriteInstance, uv), 64);
        assert_eq!(std::mem::offset_of!(SpriteInstance, color), 80);
        assert_eq!(std::mem::offset_of!(SpriteInstance, world_origin), 96);
        assert_eq!(std::mem::offset_of!(SpriteInstance, world_u), 112);
        assert_eq!(std::mem::offset_of!(SpriteInstance, world_v), 128);
        assert_eq!(std::mem::offset_of!(SpriteInstance, clip_rect), 144);
        assert_eq!(std::mem::offset_of!(SpriteInstance, clip_radii), 160);
        assert_eq!(std::mem::offset_of!(SpriteInstance, flash), 176);
        assert_eq!(std::mem::offset_of!(SpriteInstance, repeat), 192);
        // The vertex layout says the same, attribute by attribute.
        for (i, attr) in SpriteInstance::ATTRS.iter().enumerate() {
            assert_eq!(
                (attr.offset, attr.shader_location),
                (16 * i as u64, i as u32)
            );
        }
    }
}
