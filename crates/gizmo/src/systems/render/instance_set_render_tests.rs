//! A [`MeshInstances`] set draws the picture its copies would draw as an entity each, in one draw;
//! follows what changes about it, in the game world and in a copy of it; and lets go of what it
//! uploaded when it is no longer a set.

use super::{default_render_pass, draw_frame, prepare_frame};
use crate::bundles::{CameraBundle, DirectionalLightBundle};
use crate::core::World;
use crate::math::{Mat4, Quat, Vec3, Vec4};
use crate::physics::components::{GlobalTransform, Transform};
use crate::renderer::asset::AssetManager;
use crate::renderer::components::{
    CompactInstance, Material, Mesh, MeshInstance, MeshInstances, MeshRenderer, RenderStats,
};
use crate::renderer::Renderer;
use gizmo_core::Entity;

pub(super) const SIZE: u32 = 128;

/// Nine copies in a grid, each turned and coloured its own way: where they stand from their
/// entity, as scale, rotation and offset.
fn copies() -> Vec<(Vec3, Quat, Vec3, Vec4)> {
    (0..9)
        .map(|i| {
            let (x, y) = ((i % 3) as f32 - 1.0, (i / 3) as f32 - 1.0);
            (
                Vec3::splat(0.6),
                Quat::from_rotation_y(i as f32 * 0.4) * Quat::from_rotation_x(0.3),
                Vec3::new(x * 1.6, y * 1.6, 0.0),
                Vec4::new(0.3 + 0.07 * i as f32, 0.9 - 0.08 * i as f32, 0.5, 1.0),
            )
        })
        .collect()
}

/// How the copies are drawn in [`scene`].
#[derive(Clone, Copy, PartialEq)]
enum As {
    /// An entity each, its colour its material's.
    Entities,
    /// One entity with a [`MeshInstances`], its material white.
    Set,
}

/// A world with the camera, a sun casting onto a floor, and `copies` standing at `at`. Returns the
/// world and the set's entity (the floor's, drawn as entities).
fn scene(
    renderer: &Renderer,
    copies: &[(Vec3, Quat, Vec3, Vec4)],
    at: Vec3,
    drawn: As,
) -> (World, Entity) {
    let mut world = World::new();
    let mut time = crate::core::time::Time::new();
    time.update(1.0 / 60.0);
    world.insert_resource(time);
    let mut assets = AssetManager::new();
    let tex = assets.create_white_texture(
        &renderer.device,
        &renderer.queue,
        &renderer.scene.texture_bind_group_layout,
    );
    let cube: Mesh = AssetManager::create_cube(&renderer.device);
    let material = |albedo: Vec4| Material::new(tex.clone()).with_pbr(albedo, 0.5, 0.0);

    let floor = world.spawn_bundle((
        Transform::new(at + Vec3::new(0.0, -2.6, 0.0)).with_scale(Vec3::new(8.0, 0.2, 4.0)),
        GlobalTransform::default(),
        cube.clone(),
        material(Vec4::new(0.8, 0.8, 0.8, 1.0)),
        MeshRenderer::new(),
    ));
    let set = match drawn {
        As::Entities => {
            for &(scale, rotation, offset, colour) in copies {
                let mut transform = Transform::new(at + offset);
                transform.rotation = rotation;
                transform.scale = scale;
                world.spawn_bundle((
                    transform,
                    GlobalTransform::default(),
                    cube.clone(),
                    material(colour),
                    MeshRenderer::new(),
                ));
            }
            floor
        }
        As::Set => world.spawn_bundle((
            Transform::new(at),
            GlobalTransform::default(),
            cube.clone(),
            material(Vec4::ONE),
            MeshRenderer::new(),
            set_of(copies),
        )),
    };
    world.spawn_bundle(DirectionalLightBundle::default());
    world.spawn_bundle(CameraBundle {
        position: Vec3::ZERO,
        yaw: -std::f32::consts::FRAC_PI_2,
        primary: true,
        ..Default::default()
    });
    (world, set)
}

/// `copies` as a set's instances.
fn set_of(copies: &[(Vec3, Quat, Vec3, Vec4)]) -> MeshInstances {
    MeshInstances::new(
        copies
            .iter()
            .map(|&(scale, rotation, offset, colour)| {
                MeshInstance::new(Mat4::from_scale_rotation_translation(
                    scale, rotation, offset,
                ))
                .with_color(colour)
            })
            .collect::<Vec<_>>(),
    )
}

/// Where the copies stand, in front of the camera.
const AT: Vec3 = Vec3::new(0.0, 0.0, -7.0);

/// What changes between two draws of one world besides the world: off, so two draws compare.
fn quiet(renderer: &mut Renderer) {
    renderer.taa = None;
    renderer.ssgi = None;
    renderer.ssr = None;
    renderer.shadow_settings = renderer.shadow_settings.with_fit_to_scene(false);
}

/// Draws into a `SIZE` square with `draw` and reads it back.
fn frame(
    renderer: &mut Renderer,
    draw: impl FnOnce(&mut wgpu::CommandEncoder, &wgpu::TextureView, &mut Renderer),
) -> Vec<u8> {
    let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("instance_set_test_target"),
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
    draw(&mut encoder, &view, renderer);
    let staging = renderer.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("instance_set_test_readback"),
        size: u64::from(SIZE * SIZE * 4),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: Some(SIZE),
            },
        },
        wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
    );
    renderer.queue.submit(Some(encoder.finish()));
    let slice = staging.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |v| {
        let _ = tx.send(v);
    });
    let _ = renderer.device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    });
    rx.recv().expect("mapped").expect("mapped");
    let data = slice
        .get_mapped_range()
        .expect("a just-mapped buffer's full range is always valid");
    data.to_vec()
}

/// `world` drawn the way a game draws it.
pub(super) fn picture(renderer: &mut Renderer, world: &mut World) -> Vec<u8> {
    // The forward-only path draws its first frame without the sun's shadow, while it builds the
    // pipelines that read it: what is compared is the frame after.
    #[cfg(gizmo_forward_only)]
    {
        frame(renderer, |e, v, r| default_render_pass(world, e, v, r));
        super::golden_render_tests::wait_for_forward_pipelines(renderer);
    }
    frame(renderer, |e, v, r| default_render_pass(world, e, v, r))
}

/// The largest difference between two pictures, of 255, and how many pixels differ by more than 3.
pub(super) fn compare(a: &[u8], b: &[u8]) -> (u8, usize) {
    let worst = a
        .iter()
        .zip(b)
        .map(|(x, y)| x.abs_diff(*y))
        .max()
        .unwrap_or(0);
    let pixels = a
        .chunks(4)
        .zip(b.chunks(4))
        .filter(|(x, y)| x.iter().zip(*y).any(|(p, q)| p.abs_diff(*q) > 3))
        .count();
    (worst, pixels)
}

/// Asserts two pictures are the same to within rounding: a set's matrices are the entity's times
/// the copy's, where an entity's is made whole, so a last bit may differ.
#[track_caller]
fn assert_same(a: &[u8], b: &[u8], what: &str) {
    let (worst, pixels) = compare(a, b);
    assert!(
        pixels <= 2,
        "{what}: {pixels} pixels differ by more than 3 of 255 (by up to {worst})"
    );
}

/// A renderer for these tests, or `None` where they cannot run: no adapter, or a software one —
/// `windows-latest` reports WARP, on which a test that draws and reads frames back does not finish
/// (`Renderer::headless_adapter_is_software`; these four held the Windows job past its 45 minutes).
pub(super) fn renderer() -> Option<Renderer> {
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return None;
    }
    let mut renderer = pollster::block_on(crate::test_gpu::headless_renderer(SIZE, SIZE));
    quiet(&mut renderer);
    Some(renderer)
}

/// **A set draws what its copies would as entities, in one draw.** Nine cubes, turned and coloured
/// each its own way, over a floor they shadow: as nine entities, and as one entity's set, the same
/// picture — and a picture with the cubes in it. The set is one draw of its nine instances, beside
/// the floor's, and as many triangles.
#[test]
fn a_set_draws_what_its_copies_would_as_entities_in_one_draw() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut draw = |copies: &[_], drawn| {
        let (mut world, _) = scene(&renderer, copies, AT, drawn);
        let picture = picture(&mut renderer, &mut world);
        let stats = *world
            .get_resource::<RenderStats>()
            .expect("the game path publishes RenderStats");
        (picture, stats)
    };
    let (entities, entity_stats) = draw(&copies(), As::Entities);
    let (set, set_stats) = draw(&copies(), As::Set);
    assert_same(&entities, &set, "the set and its copies as entities");

    let (none, _) = draw(&[], As::Entities);
    let (_, shown) = compare(&none, &set);
    assert!(shown > 500, "the set drew {shown} pixels: hardly anything");

    // The floor, then the set: two draws of ten instances. As entities the ten share a batch.
    assert_eq!(
        (set_stats.draw_calls, set_stats.instances),
        (2, 10),
        "the floor's draw and the set's"
    );
    assert_eq!(entity_stats.instances, 10);
    assert_eq!(set_stats.triangles, entity_stats.triangles);
}

/// **A compact set draws what the full one does**: in every kind of material the engine has a shader
/// for that draws a set — lit, seen through, unlit, baked-lit, and a water, whose shader does not read
/// compact copies and is given full ones — nine copies longer one way than the others, and one alone,
/// of a mesh off its middle, under an entity that is itself moved, turned and scaled.
#[test]
fn a_compact_set_draws_what_the_full_one_does() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let sticks: Vec<_> = copies()
        .into_iter()
        .map(|(_, rotation, offset, colour)| (Vec3::new(0.2, 0.7, 0.35), rotation, offset, colour))
        .collect();
    let compact: Vec<CompactInstance> = sticks
        .iter()
        .map(|&(scale, rotation, offset, colour)| {
            CompactInstance::new(scale, rotation, offset).with_color(colour.truncate())
        })
        .collect();
    type Made = fn(Material) -> Material;
    let kinds: [(&str, Made); 5] = [
        ("lit", |m| m.with_pbr(Vec4::ONE, 0.5, 0.0)),
        ("seen through", |m| {
            m.with_pbr(Vec4::new(1.0, 1.0, 1.0, 0.5), 0.5, 0.0)
                .with_transparent(true)
        }),
        ("unlit", |m| m.with_unlit(Vec4::ONE)),
        ("baked-lit", |m| m.with_baked_lit(Vec4::ONE)),
        ("water", |m| m.with_water(Vec4::new(0.2, 0.5, 0.8, 0.9))),
    ];
    for (kind, made) in kinds {
        for count in [9, 1] {
            let mut draw = |set: Option<MeshInstances>| {
                let (mut world, entity) = scene(&renderer, &sticks[..1], AT, As::Set);
                let is_there = set.is_some();
                world.add_component(entity, set.unwrap_or_default());
                let mut mesh = world.query::<&Mesh>().get(entity).unwrap().clone();
                mesh.center_offset = Vec3::new(0.4, -0.2, 0.1);
                world.add_component(entity, mesh);
                let material = world.query::<&Material>().get(entity).unwrap().clone();
                world.add_component(entity, made(material));
                let mut turned = Transform::new(AT + Vec3::new(0.2, 0.1, 0.0));
                turned.rotation = Quat::from_rotation_z(0.4);
                turned.scale = Vec3::new(1.1, 0.9, 1.0);
                world.add_component(entity, turned);
                let picture = picture(&mut renderer, &mut world);
                let drawn = world.get_resource::<RenderStats>().unwrap().instances;
                assert_eq!(
                    drawn as usize,
                    1 + if is_there { count } else { 0 },
                    "{kind}"
                );
                picture
            };
            let full = draw(Some(set_of(&sticks[..count])));
            let set = MeshInstances::compact(compact[..count].to_vec());
            let kept = draw(Some(MeshInstances::new(set.instances().into_owned())));
            let small = draw(Some(set));
            // Where the shader puts them is where they are kept to be; and that is off by what 16-bit
            // numbers are, a few pixels at the edges.
            assert_same(&kept, &small, &format!("{count} {kind}"));
            let (_, off) = compare(&full, &small);
            assert!(off < 60, "{count} {kind}: {off} pixels are other ones");
            let (_, shown) = compare(&draw(None), &small);
            assert!(shown > 40 * count, "{count} {kind}: {shown} pixels");
        }
    }
}

/// **A set larger than WebGPU's default buffer is drawn.** Nine cubes and enough of no size that
/// their instances are more than 256 MB, the default limit of a buffer and of a binding: the picture
/// of the nine. Writing them was a validation error, which ends the program, until the device asked
/// for the buffers its adapter has.
#[test]
fn a_set_past_the_default_buffer_size_is_drawn() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let each = std::mem::size_of::<crate::renderer::gpu_types::InstanceRaw>();
    let count = (256 << 20) / each + 1_000;
    let limits = renderer.device.limits();
    let largest = limits
        .max_buffer_size
        .min(limits.max_storage_buffer_binding_size);
    if largest < (count * each) as u64 {
        eprintln!("skipping: the adapter's buffers hold {largest} bytes");
        return;
    }
    let (mut few, _) = scene(&renderer, &copies(), AT, As::Set);
    let few = picture(&mut renderer, &mut few);
    let mut many = copies();
    let nothing = (Vec3::ZERO, Quat::IDENTITY, Vec3::ZERO, Vec4::ONE);
    many.resize(count, nothing);
    let (mut many, _) = scene(&renderer, &many, AT, As::Set);
    let many = picture(&mut renderer, &mut many);
    assert_same(&few, &many, "nine copies, and nine among many of no size");
}

/// **A set follows what changes about it.** Its list replaced, its entity moved, its material's
/// colour changed, it hidden: each frame the picture of the copies as entities, the same way. Then
/// the component taken away: the entity draws its mesh once, as any entity, and the set it was is
/// let go.
#[test]
fn a_set_follows_what_changes_about_it() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let as_entities = |renderer: &mut Renderer, copies: &[_], at: Vec3| {
        let (mut world, _) = scene(renderer, copies, at, As::Entities);
        picture(renderer, &mut world)
    };
    let (mut world, set) = scene(&renderer, &copies(), AT, As::Set);
    let first = picture(&mut renderer, &mut world);

    // Four of the nine.
    world.add_component(set, set_of(&copies()[..4]));
    let four = picture(&mut renderer, &mut world);
    assert_same(
        &four,
        &as_entities(&mut renderer, &copies()[..4], AT),
        "the set's list replaced",
    );
    assert!(
        compare(&first, &four).1 > 100,
        "the list's change did not show"
    );

    // Its entity moved.
    let moved = AT + Vec3::new(1.0, 0.5, 0.0);
    world
        .query_mut::<&mut Transform>()
        .get_mut(set)
        .expect("the set's entity has a transform")
        .position = moved;
    let at_moved = picture(&mut renderer, &mut world);
    // The floor moves with the entities' scene, not with the set: compare without it.
    let (mut expected, _) = scene(&renderer, &copies()[..4], moved, As::Entities);
    let floor = expected
        .query::<(Entity, &Transform)>()
        .iter()
        .find(|(_, t)| t.scale.x > 7.0)
        .map(|(e, _)| e)
        .expect("the scene has a floor");
    expected
        .query_mut::<&mut Transform>()
        .get_mut(floor)
        .unwrap()
        .position = AT + Vec3::new(0.0, -2.6, 0.0);
    assert_same(
        &at_moved,
        &picture(&mut renderer, &mut expected),
        "the set's entity moved",
    );

    // Hidden: nothing of it drawn.
    world.add_component(set, gizmo_core::component::IsHidden);
    let hidden = picture(&mut renderer, &mut world);
    let (mut bare, _) = scene(&renderer, &[], AT, As::Entities);
    assert_same(
        &hidden,
        &picture(&mut renderer, &mut bare),
        "the set hidden",
    );
    world.remove_component::<gizmo_core::component::IsHidden>(set);

    // No longer a set: the entity's own mesh, once, where it stands.
    world.remove_component::<MeshInstances>(set);
    picture(&mut renderer, &mut world);
    let stats = *world.get_resource::<RenderStats>().unwrap();
    assert_eq!(
        stats.instances, 2,
        "the floor and the entity, drawn as any entity"
    );
}

/// **A set casts once something is there to cast for.** Drawn under a light that casts nothing, its
/// instances are uploaded in no order for a shadow map; the light made the sun, with nothing about
/// the set changed, they are the copies' picture as entities, shadows and all. Two hundred cubes,
/// more than a shadow map's run holds.
#[test]
fn a_set_drawn_without_shadows_casts_when_the_sun_comes() {
    use crate::renderer::components::{DirectionalLight, LightRole};
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let many: Vec<_> = (0..200)
        .map(|i| {
            // Every seventh place in turn, so that neighbours in the list stand apart.
            let k = i * 7 % 200;
            let place = Vec3::new((k % 20) as f32 - 9.5, (k / 20) as f32 - 4.5, 0.0) * 0.3;
            let colour = Vec4::new(0.9, 0.3 + 0.003 * k as f32, 0.4, 1.0);
            (Vec3::splat(0.2), Quat::IDENTITY, place, colour)
        })
        .collect();
    let light = |world: &mut World, role: LightRole| {
        for (_, mut light) in world
            .query_mut::<(Entity, &mut DirectionalLight)>()
            .iter_mut()
        {
            light.role = role;
        }
    };
    let (mut world, _) = scene(&renderer, &many, AT, As::Set);
    light(&mut world, LightRole::Generic);
    picture(&mut renderer, &mut world);
    // Two frames on, where nothing of the set is news to the collection.
    world.increment_tick();
    world.increment_tick();
    let unshadowed = picture(&mut renderer, &mut world);
    world.increment_tick();
    world.increment_tick();
    light(&mut world, LightRole::Sun);
    let shadowed = picture(&mut renderer, &mut world);

    let (mut entities, _) = scene(&renderer, &many, AT, As::Entities);
    assert_same(
        &shadowed,
        &picture(&mut renderer, &mut entities),
        "the set under the sun",
    );
    light(&mut entities, LightRole::Generic);
    assert_same(
        &unshadowed,
        &picture(&mut renderer, &mut entities),
        "the set with no shadows",
    );
    assert!(
        compare(&unshadowed, &shadowed).1 > 100,
        "the sun casts nothing here"
    );
}

/// **A set is drawn from a copy of the world as from the world.** The render world's extraction
/// copies the component, and a change to it reaches the copy: the copy's pictures are the game's,
/// before and after.
#[test]
fn a_set_reaches_a_copy_of_the_world() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (mut game, set) = scene(&renderer, &copies(), AT, As::Set);
    let mut copy = World::new();
    let mut extractor = super::render_world::render_extractor();
    let mut both = |renderer: &mut Renderer, game: &mut World, copy: &mut World| {
        prepare_frame(game, renderer);
        let original = frame(renderer, |e, v, r| draw_frame(game, e, v, r));
        extractor.run(game, copy);
        let drawn = frame(renderer, |e, v, r| draw_frame(copy, e, v, r));
        (original, drawn)
    };
    let (original, drawn) = both(&mut renderer, &mut game, &mut copy);
    assert_same(&original, &drawn, "the copy of a set");

    game.add_component(set, set_of(&copies()[2..7]));
    let (changed, drawn) = both(&mut renderer, &mut game, &mut copy);
    assert_same(&changed, &drawn, "the copy of a changed set");
    assert!(
        compare(&original, &changed).1 > 100,
        "the change did not show"
    );

    // The list is shared, not copied, into the copy.
    let in_game = game.query::<&MeshInstances>().get(set).unwrap().clone();
    let in_copy = copy
        .query::<(Entity, &MeshInstances)>()
        .iter()
        .map(|(_, s)| s.clone())
        .next()
        .expect("the copy has the set");
    assert!(std::ptr::eq(
        in_game.instances().as_ptr(),
        in_copy.instances().as_ptr()
    ));
}

/// **A set's copies move only with the camera.** Their velocity — for TAA, which reprojects the
/// frames before by it — is the camera's: the view's last models are indexed by the view's
/// instances, not by a set's, so a set's draw reads none of them (`MotionGpu::still_bind_group`).
/// Under TAA, a still camera, frame after frame: the set's picture is its copies' as entities.
#[test]
#[cfg(not(gizmo_forward_only))] // The forward-only path has no TAA.
fn a_sets_copies_move_only_with_the_camera() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(_) = renderer() else {
        return;
    };
    let pictures = |drawn| {
        let mut renderer = pollster::block_on(crate::test_gpu::headless_renderer(SIZE, SIZE));
        renderer.ssgi = None;
        renderer.ssr = None;
        renderer.shadow_settings = renderer.shadow_settings.with_fit_to_scene(false);
        assert!(
            renderer.taa.is_some(),
            "the test is about TAA's reprojection"
        );
        let (mut world, _) = scene(&renderer, &copies(), AT, drawn);
        (0..6)
            .map(|_| picture(&mut renderer, &mut world))
            .last()
            .unwrap()
    };
    assert_same(
        &pictures(As::Entities),
        &pictures(As::Set),
        "the set and its copies, under TAA",
    );
}
