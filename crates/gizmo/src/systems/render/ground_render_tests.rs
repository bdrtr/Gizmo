//! The engine's layered ground (`gizmo_renderer::ground`) drawn: what a vertex's paint says is what
//! reaches the frame, every layer of five — the fifth through the vertex colour's alpha, which a
//! surface was not handed before the ground needed it (`SurfaceInput::vertex_alpha`).

use super::default_render_pass;
use crate::bundles::{CameraBundle, DirectionalLightBundle};
use crate::core::World;
use crate::math::Vec3;
use crate::physics::components::{GlobalTransform, Transform};
use crate::renderer::asset::AssetManager;
use crate::renderer::components::{Mesh, MeshRenderer};
use crate::renderer::ground::{
    ground_material, ground_vertices, GroundLayer, GroundNormals, GroundSurface,
};
use crate::renderer::Renderer;
use gizmo_terrain::{GroundPaint, HeightField, TerrainGrid};

const SIZE: u32 = 128;

/// A flat 8 m ground painted all `layer`, seen from above: the G-buffer's albedo at the middle of the
/// frame, or the frame there where there is no G-buffer (the forward-only path).
async fn ground_painted(
    renderer: &mut Renderer,
    assets: &mut AssetManager,
    textures: &[String],
    layer: u32,
) -> ([u8; 4], bool) {
    let surface = renderer
        .add_ground_surface(
            "ground",
            &GroundSurface::new([
                GroundLayer::new(0.9),
                GroundLayer::new(0.9),
                GroundLayer::new(0.9).triplanar(),
                GroundLayer::new(0.9),
                GroundLayer::new(0.9),
            ]),
        )
        .expect("the ground composes");
    let grid = TerrainGrid::spanning(8.0, 8.0, 1.0).unwrap();
    let field = HeightField::flat(grid, 0.0);
    let mut paint = GroundPaint::new(grid, 5).unwrap();
    paint.fill(layer);
    let desc = ground_material(surface, textures.iter().cloned());
    let bind_group = assets.load_material(
        &renderer.device,
        &renderer.queue,
        &renderer.scene.texture_bind_group_layout,
        None,
        &desc.maps,
    );

    let mut world = World::new();
    let ground = world.spawn();
    world.add_component(ground, Transform::new(Vec3::ZERO));
    world.add_component(ground, GlobalTransform::default());
    world.add_component(
        ground,
        Mesh::from_vertices(
            &renderer.device,
            &ground_vertices(&field, Some(&paint), GroundNormals::Smooth),
            "ground",
        ),
    );
    world.add_component(ground, desc.into_material(bind_group));
    world.add_component(ground, MeshRenderer::new());
    world.spawn_bundle(CameraBundle {
        position: Vec3::new(0.0, 5.0, 0.0),
        yaw: -std::f32::consts::FRAC_PI_2,
        pitch: -1.55,
        ..Default::default()
    });
    world.spawn_bundle(DirectionalLightBundle::default());

    let frame = render(renderer, &mut world);
    let middle = ((SIZE / 2 * SIZE + SIZE / 2) * 4) as usize;
    match renderer.deferred.as_ref() {
        Some(deferred) => {
            let albedo =
                super::frame_split_tests::texture_bytes(renderer, &deferred.albedo_metallic_tex);
            (albedo[middle..middle + 4].try_into().unwrap(), true)
        }
        None => (frame[middle..middle + 4].try_into().unwrap(), false),
    }
}

fn render(renderer: &mut Renderer, world: &mut World) -> Vec<u8> {
    let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ground-frame"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: renderer.config.format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: renderer.output_view_formats(),
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = renderer
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    default_render_pass(world, &mut encoder, &view, renderer);
    renderer.queue.submit(Some(encoder.finish()));
    super::frame_split_tests::texture_bytes(renderer, &target)
}

/// **Each layer of five reaches the frame where it is painted**: a ground painted all one layer is
/// that layer's colour in the G-buffer, to the rounding of an sRGB byte — layer 0 as what the four
/// channels leave, 1 to 3 through red, green and blue, and 4 through the alpha.
#[test]
#[ignore = "requires a GPU adapter"]
fn each_painted_layer_is_drawn() {
    let _gpu = crate::test_gpu::gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return;
    }
    let dir = std::env::temp_dir().join(format!("gizmo-ground-layers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let colours: [[u8; 3]; 5] = [
        [230, 20, 20],
        [20, 230, 20],
        [20, 20, 230],
        [230, 230, 20],
        [230, 20, 230],
    ];
    let textures: Vec<String> = colours
        .iter()
        .enumerate()
        .map(|(i, rgb)| {
            let path = dir.join(format!("layer{i}.png"));
            image::RgbaImage::from_pixel(8, 8, image::Rgba([rgb[0], rgb[1], rgb[2], 255]))
                .save(&path)
                .expect("png");
            path.to_string_lossy().into_owned()
        })
        .collect();
    pollster::block_on(async {
        let mut renderer = crate::test_gpu::headless_renderer(SIZE, SIZE).await;
        renderer.taa = None;
        let mut assets = AssetManager::new();
        for (layer, want) in colours.iter().enumerate() {
            let (got, gbuffer) =
                ground_painted(&mut renderer, &mut assets, &textures, layer as u32).await;
            if gbuffer {
                for (g, w) in got.iter().zip(want) {
                    assert!(g.abs_diff(*w) <= 2, "layer {layer}: the G-buffer holds {got:?} where the ground is painted {want:?}");
                }
            } else {
                // Lit, so not the colour itself: its strongest channels are the layer's.
                let strong = |c: &[u8]| (0..3).filter(|&i| c[i] > 128).collect::<Vec<_>>();
                assert_eq!(
                    strong(&got),
                    strong(want),
                    "layer {layer}: the frame shows {got:?} where the ground is painted {want:?}"
                );
            }
        }
    });
    let _ = std::fs::remove_dir_all(&dir);
}
