//! Creating the global uniform buffer and the shadow texture/view resources.

use crate::frame_uniforms::SceneFrame;
use crate::gpu_types::SceneUniforms;
use wgpu::util::DeviceExt;

pub(super) fn build_global_uniforms(device: &wgpu::Device) -> wgpu::Buffer {
    // Contents are overwritten every frame before first use; what matters here is that the buffer
    // is the right size and holds a coherent block rather than whatever the driver hands back.
    let initial_uniforms = SceneUniforms::new(&SceneFrame::default());
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Global Uniform Buffer"),
        contents: bytemuck::cast_slice(&[initial_uniforms]),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    })
}

/// The sun's cascades, `res`² a layer: a texel until a frame draws them, then `SHADOW_MAP_RES`
/// (`SceneState::ensure_sun_shadow_maps`). They were 3072² × 4 from the start until 2026-11-12, 144 MiB
/// that a scene with no sun — and every game in a browser or on a phone, which drew none — held for
/// nothing.
pub(super) fn build_shadow_resources(
    device: &wgpu::Device,
    res: u32,
    rain: bool,
) -> (
    wgpu::Texture,
    wgpu::TextureView,
    [wgpu::TextureView; 4],
    Option<wgpu::TextureView>,
    wgpu::Sampler,
) {
    // A layer a cascade drawn (`CASCADES_DRAWN`: one on the forward-only path), and the rain map's on the
    // desktop while there is one (`csm::shadow_array_layers`).
    let layers = crate::csm::shadow_array_layers(rain) as u32;
    let shadow_depth_texture = device.create_texture(&wgpu::TextureDescriptor {
        size: wgpu::Extent3d {
            width: res,
            height: res,
            depth_or_array_layers: layers,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        label: Some("shadow_csm_texture"),
        view_formats: &[],
    });

    let shadow_texture_view = shadow_depth_texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("shadow_csm_array_view"),
        format: None,
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        usage: None,
        aspect: wgpu::TextureAspect::All,
        base_mip_level: 0,
        mip_level_count: None,
        base_array_layer: 0,
        array_layer_count: None,
    });

    let shadow_cascade_layer_views = std::array::from_fn(|i| {
        shadow_depth_texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some(&format!("shadow_cascade_layer_{i}")),
            format: None,
            dimension: Some(wgpu::TextureViewDimension::D2),
            usage: None,
            aspect: wgpu::TextureAspect::DepthOnly,
            base_mip_level: 0,
            mip_level_count: None,
            // The cascades past those drawn have no layer of their own, and no pass draws into them.
            base_array_layer: (i as u32).min(layers - 1),
            array_layer_count: Some(1),
        })
    });

    // The rain map's layer (`csm::RAIN_LAYER`), when the array has one. None otherwise — not a view of
    // a cascade's layer, which a rain pass would draw over.
    let rain_layer_view = (layers as usize > crate::csm::RAIN_LAYER).then(|| {
        shadow_depth_texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("shadow_rain_layer"),
            format: None,
            dimension: Some(wgpu::TextureViewDimension::D2),
            usage: None,
            aspect: wgpu::TextureAspect::DepthOnly,
            base_mip_level: 0,
            mip_level_count: None,
            base_array_layer: crate::csm::RAIN_LAYER as u32,
            array_layer_count: Some(1),
        })
    });

    let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        compare: Some(wgpu::CompareFunction::LessEqual),
        ..Default::default()
    });

    (
        shadow_depth_texture,
        shadow_texture_view,
        shadow_cascade_layer_views,
        rain_layer_view,
        shadow_sampler,
    )
}
