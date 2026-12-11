//! A mesh made with `MeshData::compact` is drawn as the same mesh in full is, to the byte, by every
//! pipeline the engine draws meshes with.

use super::instance_set_render_tests::{compare, picture, renderer};
use super::WireframeConfig;
use crate::bundles::{CameraBundle, DirectionalLightBundle};
use crate::core::World;
use crate::math::{Quat, Vec3, Vec4};
use crate::physics::components::{GlobalTransform, Transform};
use crate::renderer::asset::AssetManager;
use crate::renderer::components::{
    BlendMode, Camera, Decal, Material, MaterialType, Mesh, MeshData, MeshRenderer,
    PlanarReflection, PostProcess,
};
use crate::renderer::custom_material::{CustomMaterial, CustomPipelineOptions, MaterialId};
use crate::renderer::gpu_types::{CompactVertex, GpuVertex, Vertex};
use crate::renderer::pipeline::{MeshPipeline, READS_COMPACT};
use crate::renderer::Renderer;
use gizmo_core::Entity;

/// A ball of a metre, each of its corners coloured its own way, its triangles made of shared vertices.
fn ball() -> MeshData {
    let corners = MeshData::sphere(1.0, 12, 16);
    let mut places = std::collections::HashMap::new();
    let mut vertices: Vec<CompactVertex> = Vec::new();
    let indices: Vec<u32> = corners
        .vertices()
        .iter()
        .map(|corner| {
            let at = Vec3::from(corner.position);
            let colour = (at * 0.4 + Vec3::splat(0.6)).extend(1.0);
            let vertex = CompactVertex::new(at, corner.normal.into()).with_color(colour);
            *places
                .entry(bytemuck::bytes_of(&vertex).to_vec())
                .or_insert_with(|| {
                    vertices.push(vertex);
                    vertices.len() as u32 - 1
                })
        })
        .collect();
    MeshData::compact(vertices).with_indices(indices)
}

/// The same mesh, its vertices in full.
fn in_full(data: &MeshData) -> MeshData {
    MeshData::changing(data.vertices().into_owned()).with_indices(data.indices().unwrap())
}

/// `ball`, drawn with `material`, over a floor it shadows, with a sun and a camera. None: no ball.
fn scene(
    renderer: &Renderer,
    ball: Option<&MeshData>,
    material: impl FnOnce(Material) -> Material,
) -> (World, Option<Entity>) {
    let mut world = World::new();
    let mut time = crate::core::time::Time::new();
    time.update(1.0 / 60.0);
    world.insert_resource(time);
    let mut assets = AssetManager::new();
    let texture = assets.create_white_texture(
        &renderer.device,
        &renderer.queue,
        &renderer.scene.texture_bind_group_layout,
    );
    let mut add = |mesh: Mesh, material: Material, at: Transform| {
        world.spawn_bundle((
            at,
            GlobalTransform::default(),
            mesh,
            material,
            MeshRenderer::new(),
        ))
    };
    add(
        AssetManager::create_cube(&renderer.device),
        Material::new(texture.clone()).with_pbr(Vec4::new(0.8, 0.8, 0.8, 1.0), 0.5, 0.0),
        Transform::new(Vec3::new(0.0, -2.0, -5.0)).with_scale(Vec3::new(6.0, 0.2, 4.0)),
    );
    let entity = ball.map(|ball| {
        let mesh = assets.mesh_from_data(&renderer.device, ball).unwrap();
        assert_eq!(
            mesh.compact,
            READS_COMPACT && ball.compact_vertices().is_some()
        );
        let turned = Transform::new(Vec3::new(0.3, 0.1, -4.0))
            .with_rotation(Quat::from_rotation_z(0.4))
            .with_scale(Vec3::new(1.2, 0.9, 1.0));
        add(mesh, material(Material::new(texture.clone())), turned)
    });
    world.spawn_bundle(DirectionalLightBundle::default());
    world.spawn_bundle(CameraBundle {
        position: Vec3::ZERO,
        yaw: -std::f32::consts::FRAC_PI_2,
        primary: true,
        ..Default::default()
    });
    (world, entity)
}

/// What else of the frame a material is drawn under: each sends it through other pipelines.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Under {
    Nothing,
    /// Screen-space reflections: what is baked-lit is drawn with its part of the G-buffer beside it.
    Reflections,
    /// A decal: what is baked-lit is in the G-buffer.
    ADecal,
    /// Lines over every triangle.
    Wireframe,
    /// Motion blur, the ball moved since the last frame.
    Motion,
    /// A mirror of its own.
    AMirror,
}

/// The second frame of `ball` drawn so; of nothing, without one.
fn drawn(
    renderer: &mut Renderer,
    ball: Option<&MeshData>,
    under: Under,
    material: impl FnOnce(Material) -> Material,
) -> Vec<u8> {
    let (mut world, entity) = scene(renderer, ball, material);
    renderer.ssr = None;
    match under {
        Under::Nothing => {}
        Under::Reflections => renderer.enable_ssr(),
        Under::ADecal => {
            let material = world.query::<&Material>().iter().next().unwrap().clone();
            let decal = Decal::new(material.bind_group, Vec4::ONE);
            let far = Transform::new(Vec3::new(0.0, -40.0, 0.0));
            world.spawn_bundle((far, GlobalTransform::default(), decal));
        }
        Under::Wireframe => world.insert_resource(WireframeConfig {
            global: true,
            color: None,
        }),
        Under::Motion => {
            let cameras = world.query::<(Entity, &Camera)>();
            let camera = cameras.iter().next().unwrap().0;
            drop(cameras);
            let mut grade = PostProcess::default();
            grade.film_grain = 0.0;
            grade.motion_blur = 1.0;
            world.add_component(camera, grade);
        }
        Under::AMirror => {
            if let Some(entity) = entity {
                world.add_component(entity, PlanarReflection::new().facing(Vec3::Z, 1.0));
            }
        }
    }
    picture(renderer, &mut world);
    if let (Under::Motion, Some(entity)) = (under, entity) {
        let mut at = world.query_mut::<&mut Transform>();
        at.get_mut(entity).unwrap().position.x += 0.4;
    }
    picture(renderer, &mut world)
}

/// A game's own shader, which shows a vertex's colour and the attributes a compact one leaves out.
const SHOWS_ATTRIBUTES: &str = r#"
#import gizmo::common::{SceneUniforms}
@group(0) @binding(0) var<uniform> scene: SceneUniforms;
struct InstanceRaw {
    m0: vec4<f32>, m1: vec4<f32>, m2: vec4<f32>, m3: vec4<f32>,
    albedo_color: vec4<f32>, pbr: vec4<f32>, ambient: vec4<f32>, emissive: vec4<f32>,
    optics: vec4<f32>, texture: vec4<f32>, skin: vec4<f32>,
};
@group(#{INSTANCE_GROUP}) @binding(0) var<storage, read> instances: array<InstanceRaw>;
struct VIn {
    @location(0) position: vec3<f32>, @location(1) color: vec4<f32>,
    @location(2) normal: vec3<f32>, @location(3) tex_coords: vec2<f32>,
    @location(4) joint_indices: vec4<u32>, @location(5) joint_weights: vec4<f32>,
    @location(6) tangent: vec4<f32>, @location(7) lightmap_uv: vec2<f32>,
};
struct VOut { @builtin(position) clip_position: vec4<f32>, @location(0) shown: vec3<f32> };
@vertex
fn vs_main(@builtin(instance_index) idx: u32, in: VIn) -> VOut {
    let i = instances[idx];
    let model = mat4x4<f32>(i.m0, i.m1, i.m2, i.m3);
    var out: VOut;
    out.clip_position = scene.view_proj * model * vec4<f32>(in.position, 1.0);
    let tangent = all(in.tangent == vec4<f32>(1.0, 0.0, 0.0, 1.0));
    let no_uv = all(in.tex_coords == vec2<f32>(0.0)) && all(in.lightmap_uv == vec2<f32>(0.0));
    let no_skin = all(in.joint_indices == vec4<u32>(0u)) && all(in.joint_weights == vec4<f32>(0.0));
    out.shown = in.color.rgb * select(0.0, 1.0, tangent && no_uv && no_skin);
    return out;
}
@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> { return vec4<f32>(in.shown, 1.0); }
"#;

/// **A compact mesh is the picture its vertices in full are, to the byte**, whatever draws it: lit,
/// two-sided, cut out, coated, seen through in each way of blending, its nearest layer alone, glass,
/// unlit, over everything, baked-lit by each of its three routes, water, a grid, a backdrop, a mirror, a
/// game's surface and a game's own shader; in lines, and blurred as it moves. And there is a ball in each
/// picture.
#[test]
fn a_compact_mesh_is_drawn_as_the_same_mesh_in_full() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let surface = renderer
        .add_surface_material(
            "striped",
            "#import gizmo::surface::{Surface, SurfaceInput}\n\
             #import gizmo::material::{standard_surface}\n\
             fn material_surface(input: SurfaceInput) -> Surface {\n\
                 var surface = standard_surface(input);\n\
                 surface.roughness = 0.3;\n\
                 return surface;\n\
             }\n",
        )
        .expect("composes");
    let own = CustomMaterial::from_wgsl(
        &renderer.device,
        &renderer.scene,
        "shows attributes",
        SHOWS_ATTRIBUTES,
        CustomPipelineOptions::default(),
    );
    let own = renderer.custom_materials.register(own);

    let lit = |m: Material| m.with_pbr(Vec4::ONE, 0.5, 0.0);
    let half = |m: Material| m.with_pbr(Vec4::new(1.0, 1.0, 1.0, 0.5), 0.5, 0.0);
    let is = |kind| {
        move |mut m: Material| {
            m.material_type = kind;
            m
        }
    };
    type Made<'a> = Box<dyn Fn(Material) -> Material + 'a>;
    let mut kinds: Vec<(String, Under, Made)> = Vec::new();
    let mut kind = |what: &str, under, made: Made<'static>| {
        kinds.push((format!("{what}, under {under:?}"), under, made));
    };
    for under in [
        Under::Nothing,
        Under::Reflections,
        Under::ADecal,
        Under::Wireframe,
        Under::Motion,
        Under::AMirror,
    ] {
        kind("lit", under, Box::new(lit));
        kind("unlit", under, Box::new(|m| m.with_unlit(Vec4::ONE)));
        let baked = |m: Material| m.with_baked_lit(Vec4::ONE);
        kind("baked-lit", under, Box::new(baked));
        let both_sides = move |m| baked(m).with_double_sided(true);
        kind("baked-lit, two-sided", under, Box::new(both_sides));
    }
    let plainly = Under::Nothing;
    kind(
        "two-sided",
        plainly,
        Box::new(move |m| lit(m).with_double_sided(true)),
    );
    kind(
        "cut out",
        plainly,
        Box::new(move |m| lit(m).with_alpha_cutoff(0.5)),
    );
    kind(
        "coated",
        plainly,
        Box::new(move |m| lit(m).with_clear_coat(1.0)),
    );
    for mode in [
        BlendMode::Alpha,
        BlendMode::Additive,
        BlendMode::Multiply,
        BlendMode::Premultiplied,
    ] {
        let through = move |m: Material| m.with_transparent(true).with_blend_mode(mode);
        let what = |how: &str| format!("{how}, blended {mode:?}");
        kind(&what("lit"), plainly, Box::new(move |m| through(half(m))));
        let unlit = |m: Material| m.with_unlit(Vec4::new(1.0, 1.0, 1.0, 0.5));
        kind(
            &what("unlit"),
            plainly,
            Box::new(move |m| through(unlit(m))),
        );
        let on_top = move |m| through(unlit(m)).with_on_top(true);
        kind(&what("over everything"), plainly, Box::new(on_top));
    }
    kind(
        "baked-lit, seen through",
        plainly,
        Box::new(|m| {
            m.with_baked_lit(Vec4::new(1.0, 1.0, 1.0, 0.5))
                .with_transparent(true)
        }),
    );
    kind(
        "its nearest layer",
        plainly,
        Box::new(move |m| half(m).with_transparent(true).with_single_layer(true)),
    );
    kind(
        "glass",
        plainly,
        Box::new(move |m| lit(m).with_transmission(0.8)),
    );
    kind(
        "water",
        plainly,
        Box::new(|m| m.with_water(Vec4::new(0.2, 0.5, 0.8, 0.9))),
    );
    kind(
        "water, a mirror",
        Under::AMirror,
        Box::new(|m| m.with_water(Vec4::ONE)),
    );
    kind(
        "a backdrop",
        plainly,
        Box::new(|m| m.with_backdrop_placed(Vec4::ONE)),
    );
    kind("a grid", plainly, Box::new(is(MaterialType::Grid)));
    kind(
        "a game's shader",
        plainly,
        Box::new(is(MaterialType::Custom(own))),
    );
    let surfaced = move |m| is(MaterialType::CustomSurface(surface))(lit(m));
    kind("a game's surface", plainly, Box::new(surfaced));
    let through = move |m| surfaced(half(m)).with_transparent(true);
    kind("a game's surface, seen through", plainly, Box::new(through));
    let glass = move |m| surfaced(m).with_transmission(0.8);
    kind("a game's surface, glass", plainly, Box::new(glass));

    let compact = ball();
    let full = in_full(&compact);
    for (what, under, made) in &kinds {
        let full = drawn(&mut renderer, Some(&full), *under, made);
        let small = drawn(&mut renderer, Some(&compact), *under, made);
        let (worst, off) = compare(&full, &small);
        assert_eq!((worst, off), (0, 0), "{what}");
        let none = drawn(&mut renderer, None, *under, made);
        let (_, shown) = compare(&none, &small);
        assert!(shown > 300, "{what}: {shown} pixels of a ball");
    }
}

/// A pipeline a game made with `wgpu` reads full vertices: it draws a mesh in full, and where meshes are
/// uploaded compact it leaves a compact one out, rather than draw it as what it is not.
#[test]
fn a_pipeline_of_the_games_own_draws_no_compact_mesh() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let made = CustomMaterial::from_wgsl(
        &renderer.device,
        &renderer.scene,
        "shows attributes",
        SHOWS_ATTRIBUTES,
        CustomPipelineOptions::default(),
    );
    let of_both: &MeshPipeline = &made.pipeline;
    let alone = of_both.for_mesh(&renderer.device, false).unwrap().clone();
    assert_eq!(of_both.draws(true), READS_COMPACT);
    let alone = CustomMaterial::new("the same, as a game has it", alone);
    assert!(alone.pipeline.draws(false) && !alone.pipeline.draws(true));
    let id: MaterialId = renderer.custom_materials.register(alone);
    let own = |mut m: Material| {
        m.material_type = MaterialType::Custom(id);
        // (a custom material casts the engine's shadow, of either mesh)
        m
    };
    let compact = ball();
    let mut shown = |ball: &MeshData| {
        let picture_of = drawn(&mut renderer, Some(ball), Under::Nothing, own);
        // The ball's middle, right of the frame's.
        let at = (60 * super::instance_set_render_tests::SIZE as usize + 70) * 4;
        picture_of[at..at + 3].to_vec()
    };
    let (full, small) = (shown(&in_full(&compact)), shown(&compact));
    assert_eq!(full == small, !READS_COMPACT, "{full:?} and {small:?}");
}

/// What a compact mesh takes: 28 bytes a vertex on the graphics card where the pipelines read it so and
/// a full one's 60 where they do not, its indices as they are, and nothing kept beside them.
#[test]
fn a_compact_mesh_takes_what_it_says() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(renderer) = renderer() else {
        return;
    };
    let data = ball();
    let count = data.vertex_count();
    let mesh_of = |data: &MeshData| {
        AssetManager::new()
            .mesh_from_data(&renderer.device, data)
            .unwrap()
    };
    let (mesh, full) = (mesh_of(&data), mesh_of(&in_full(&data)));
    let each = if READS_COMPACT {
        std::mem::size_of::<CompactVertex>()
    } else {
        std::mem::size_of::<GpuVertex>()
    };
    assert_eq!(std::mem::size_of::<CompactVertex>(), 28);
    assert_eq!(mesh.vbuf.size() as usize, count * each);
    assert_eq!(mesh.compact, READS_COMPACT);
    assert_eq!(mesh.vertex_count, full.vertex_count);
    assert_eq!(mesh.index_count, full.index_count);
    assert_eq!(mesh.index_format, full.index_format);
    assert_eq!(mesh.bounds, full.bounds);
    assert!(mesh.cpu_vertices.is_empty() && !full.cpu_vertices.is_empty());
    assert!(!mesh.closed && mesh.lod_vbufs.is_empty() && mesh.cpu_lightmap.is_none());
    let prepared = mesh_of(&data.prepared());
    assert_eq!(prepared.vbuf.size(), mesh.vbuf.size());
    assert_eq!(
        (prepared.bounds, prepared.compact),
        (mesh.bounds, mesh.compact)
    );
    let flat = vec![CompactVertex::from(&Vertex::default()); 3];
    let flat = mesh_of(&MeshData::compact(flat));
    assert!(flat.ibuf.is_none() && flat.vertex_count == 3);
}
