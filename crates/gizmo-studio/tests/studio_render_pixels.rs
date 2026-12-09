//! The editor's render path, judged by the pixels it produces.
//!
//! # Why this file exists
//!
//! The engine's deferred path has seventeen golden tests that read the framebuffer back and assert
//! on it (`gizmo::systems::render::golden_render_tests`). The editor's forward path — six hundred
//! lines, the one a person is looking at all day — had **none**. Its sibling
//! `render_parity.rs` covers the shared *setup* precisely because setup is a pure function; pass
//! recording is not, so it stayed unobserved.
//!
//! What that cost: the editor viewport shipped for months rendering one gamma step too dark (the
//! egui sample-view bug, see `gizmo_app::editor_runtime`), and before that spent a month crashing
//! on startup. Neither is subtle in a screenshot. Both were invisible to a test suite that never
//! looked at a pixel.
//!
//! # What was supposedly in the way
//!
//! It was recorded that these tests need `StudioState` to be made headless-constructible first.
//! That turned out not to be true — the struct is scalars and one `Option`, with no GPU handle in
//! it — and the pipeline reaches for exactly three world resources, all optional. The entry point
//! took a headless renderer on the first attempt. The blocker was never measured, only assumed;
//! this is the third such note found in this codebase and the third that did not survive contact.
//!
//! # Scope
//!
//! Coarse assertions on purpose. A golden image would pin the editor's look, and the editor's look
//! is meant to change; these pin the properties whose loss means *broken*, which is the class of
//! bug that actually shipped: nothing drawn, everything one colour, the lit thing indistinguishable
//! from the void behind it.

use gizmo::core::World;
use gizmo::math::{Vec3, Vec4};
use gizmo::prelude::*;
use gizmo::renderer::asset::AssetManager;
use gizmo::renderer::components::MeshRenderer;
use gizmo::renderer::Renderer;
use gizmo_studio::render_pipeline::execute_render_pipeline;
use gizmo_studio::StudioState;

/// Serialises the GPU work in this binary.
///
/// Not belt-and-braces: `gizmo_renderer::test_gpu` records the measurement — four live wgpu
/// devices bring this driver down with a SIGSEGV (no panic, no test name, the whole binary dies),
/// two are fine. Cargo runs a binary's tests in parallel, and each test here builds a device, so
/// the guard is held for the whole body rather than just around device creation: the same doc
/// records that narrowing it to creation was tried and did not work. `gizmo`'s own lock is
/// `#[cfg(test)]`-private to that crate, so this binary needs its own.
static GPU_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A renderer on **the one device this test binary owns**.
///
/// Each test still needs its own `Renderer` — it carries TAA/GI history between frames and these
/// tests are "one frame from a clean state" — but not its own device. Creating one per test is
/// what `docs/ENGINE.md` measured as the residual GPU flake, and this binary was making six.
async fn shared_device_renderer(width: u32, height: u32) -> Renderer {
    use std::sync::OnceLock;
    static DEVICE: OnceLock<(wgpu::Device, wgpu::Queue)> = OnceLock::new();
    // Every caller holds `gpu_lock()` for its whole body, so this cannot race.
    if DEVICE.get().is_none() {
        let _ = DEVICE.set(Renderer::headless_device().await);
    }
    let (device, queue) = DEVICE.get().expect("device just initialised");
    Renderer::new_headless_with_device(device.clone(), queue.clone(), width, height, None)
}

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    // A test that panicked while holding it poisoned it; that says nothing about the GPU.
    let guard = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    hold_machine_gpu_lock();
    guard
}

/// Takes the **machine-wide** GPU test lock on first use and holds it until this process exits.
///
/// The `Mutex` in `gpu_lock` serialises GPU tests *within* one test binary. It cannot see another
/// process, and `cargo test` never needed it to — it runs test binaries one after another. A
/// runner that runs binaries side by side (`scripts/test-parallel.py`, or any other) would put two
/// binaries' devices on the driver at once, which is the concurrency the measurements in
/// `gizmo-renderer`'s `test_gpu` show this driver does not survive.
///
/// So the first GPU test of a binary `flock`s one shared file and the lock is never released:
/// statics are not dropped, and the OS frees the lock when the process ends. That keeps today's
/// guarantee exactly — one test binary's devices alive at a time, machine-wide — while every
/// binary that never touches the GPU, and every CPU test inside one that does, runs freely.
/// **The same file name is used in `gizmo-renderer/src/test_gpu.rs`, `gizmo/src/test_gpu.rs`,
/// `gizmo-studio/tests/studio_render_pixels.rs` and `gizmo-physics-soft/tests/gpu_step.rs`; one
/// name, or it serialises nothing.** Best effort: if the file cannot be opened or locked, the test
/// runs unlocked, as before.
fn hold_machine_gpu_lock() {
    static HELD: std::sync::OnceLock<Option<std::fs::File>> = std::sync::OnceLock::new();
    HELD.get_or_init(|| {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(std::env::temp_dir().join("gizmo-gpu-tests.lock"))
            .ok()?;
        file.lock().ok()?;
        Some(file)
    });
}

const W: u32 = 128;
const H: u32 = 128;
const BPP: u32 = 4;

/// A frame rendered by the editor's pipeline, as RGBA8 rows.
struct Frame {
    pixels: Vec<u8>,
    /// True when the surface format put blue first, so the accessors can hide it.
    bgra: bool,
}

impl Frame {
    fn at(&self, x: u32, y: u32) -> (u8, u8, u8) {
        let i = ((y * W + x) * BPP) as usize;
        let (a, b, c) = (self.pixels[i], self.pixels[i + 1], self.pixels[i + 2]);
        if self.bgra {
            (c, b, a)
        } else {
            (a, b, c)
        }
    }

    fn luma(&self, x: u32, y: u32) -> f32 {
        let (r, g, b) = self.at(x, y);
        0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)
    }

    /// How many distinct colours the frame contains — one means the pipeline drew nothing but a
    /// clear, which every "the editor is black" report has looked like.
    fn distinct_colours(&self) -> usize {
        let mut seen = std::collections::HashSet::new();
        for px in self.pixels.as_chunks::<{ BPP as usize }>().0.iter() {
            seen.insert([px[0], px[1], px[2]]);
        }
        seen.len()
    }
}

/// Builds a minimal editor scene and runs the real pipeline over it.
///
/// `game_camera` is deliberately an id no entity has: the editor culls against the game camera, and
/// with none in the scene that falls back to the drawn camera (see `viewpoint::culling_frustum`).
/// It also suppresses the game-frustum wire box, which would otherwise draw lines across the frame
/// this test measures.
fn render_scene(albedo: Vec4) -> Option<Frame> {
    if !pollster::block_on(Renderer::headless_adapter_available()) {
        eprintln!("skipping: no GPU adapter (the editor pipeline needs a real one)");
        return None;
    }
    if pollster::block_on(Renderer::headless_adapter_is_software()) {
        eprintln!(
            "skipping: software adapter — it compiles these pipelines and cannot finish them"
        );
        return None;
    }

    pollster::block_on(async {
        let mut renderer = shared_device_renderer(W, H).await;
        let mut asset_manager = AssetManager::new();
        let mut world = World::new();

        let tex = asset_manager.create_white_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
        );

        // A cube at the origin, spanning -1..1, turned so that three faces are visible.
        //
        // The rotation is load-bearing for `the_cube_is_shaded_rather_than_filled_with_one_colour`:
        // an axis-aligned cube seen head-on from -X shows exactly one face, one normal, and
        // therefore one shade — measured at 153.6..153.6, which is correct output and reads
        // exactly like broken lighting. The first version of that test failed on this and the
        // renderer was not at fault.
        let cube = world.spawn();
        world.add_component(
            cube,
            Transform::new(Vec3::ZERO).with_rotation(gizmo::math::Quat::from_axis_angle(
                Vec3::new(1.0, 1.0, 0.0).normalize(),
                0.7,
            )),
        );
        // Deliberately NO `GlobalTransform`: the pipeline must backfill it, exactly as the
        // engine's golden tests require of the game path. Without the backfill this cube is not
        // drawn at all — measured: centre 44.0 against a background of 34.0, i.e. pure background.
        world.add_component(cube, AssetManager::create_cube(&renderer.device));
        world.add_component(cube, Material::new(tex).with_pbr(albedo, 0.6, 0.0));
        world.add_component(cube, MeshRenderer::new());

        // The editor camera, on -X looking toward +X (yaw 0 → front = +X).
        let cam = world.spawn();
        world.add_component(
            cam,
            Transform::new(Vec3::new(-6.0, 0.0, 0.0))
                .with_rotation(gizmo::renderer::components::Camera::rotation_from(0.0, 0.0)),
        );
        world.add_component(cam, GlobalTransform::default());
        world.add_component(
            cam,
            gizmo::renderer::components::Camera::new(
                std::f32::consts::FRAC_PI_4,
                0.1,
                1000.0,
                true,
            ),
        );

        // A sun, so the cube is lit rather than ambient-only.
        world.spawn_bundle(gizmo::prelude::DirectionalLightBundle::default());

        let state = StudioState {
            current_fps: 60.0,
            actual_dt: 1.0 / 60.0,
            editor_camera: cam,
            game_camera: Entity::new(4242, 0),
            do_raycast: false,
            play: gizmo::systems::PlayLoop::new(),
            asset_watcher: None,
            gc_timer: 0.0,
            autosave_timer: 0.0,
            visible_entity_count: 0,
            draw_call_count: 0,
            session: None,
            game: None,
        };

        let format = renderer.config.format;
        let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("studio-pixel-target"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: renderer.output_view_formats(),
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });

        execute_render_pipeline(&mut world, &state, &mut encoder, &view, &mut renderer, 0.0);

        // W * BPP = 512, already 256-aligned.
        let staging = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("studio-pixel-readback"),
            size: u64::from(W * H * BPP),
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
                    bytes_per_row: Some(W * BPP),
                    rows_per_image: Some(H),
                },
            },
            wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
        renderer.queue.submit(std::iter::once(encoder.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = renderer.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv().expect("readback channel").expect("readback");
        let pixels = slice
            .get_mapped_range()
            // wgpu 30 made this fallible; the range is the whole buffer the test just mapped.
            .expect("a just-mapped buffer's full range is always valid")
            .to_vec();
        staging.unmap();

        Some(Frame {
            pixels,
            bgra: matches!(format.remove_srgb_suffix(), wgpu::TextureFormat::Bgra8Unorm),
        })
    })
}

/// The floor: the editor draws something, and the something is a lit cube against a background.
///
/// This is the assertion the month-long startup crash and the gamma bug would both have tripped —
/// the first by never producing a frame, the second by flattening the difference this measures.
#[test]
fn the_editor_draws_a_lit_cube_against_its_background() {
    let _gpu = gpu_lock();
    let Some(frame) = render_scene(Vec4::new(0.85, 0.85, 0.85, 1.0)) else {
        return;
    };

    let centre = frame.luma(W / 2, H / 2);
    let corner = frame.luma(3, 3);

    assert!(
        frame.distinct_colours() > 4,
        "the frame has {} distinct colours — the pipeline recorded a clear and little else",
        frame.distinct_colours()
    );
    assert!(
        centre > corner + 12.0,
        "the cube at the centre ({centre:.1}) is not brighter than the background ({corner:.1}); \
         a bright cube that does not stand out means it was not drawn, or was not lit"
    );
    assert!(
        centre < 254.0,
        "the centre is clipped at {centre:.1} — the frame is blown out, not shaded"
    );
}

/// The cube's own shading varies across its faces.
///
/// A single flat value over the whole silhouette is what "the sun reaches the uniform but nothing
/// is lit" looks like, and it is indistinguishable from correct output at one sample point — which
/// is why the ambient-only viewport went unnoticed for so long.
#[test]
fn the_cube_is_shaded_rather_than_filled_with_one_colour() {
    let _gpu = gpu_lock();
    let Some(frame) = render_scene(Vec4::new(0.85, 0.85, 0.85, 1.0)) else {
        return;
    };

    // Samples inside the silhouette: the cube spans -1..1 six units from a 45° camera, so it
    // covers roughly the middle third of a 128 px frame.
    let mut lo = f32::MAX;
    let mut hi = f32::MIN;
    for y in (H / 2 - 12)..(H / 2 + 12) {
        for x in (W / 2 - 12)..(W / 2 + 12) {
            let l = frame.luma(x, y);
            lo = lo.min(l);
            hi = hi.max(l);
        }
    }
    assert!(
        hi - lo > 3.0,
        "the cube is a single flat value ({lo:.1}..{hi:.1}) — lighting is not reaching the surface"
    );
}

/// Two materials that differ only in albedo must not render the same.
///
/// The engine path has this test (`two_different_dark_materials_do_not_render_identically`); the
/// editor path is the one where instance packing was last changed, and it had nothing.
#[test]
fn albedo_reaches_the_editors_pixels() {
    let _gpu = gpu_lock();
    let Some(bright) = render_scene(Vec4::new(0.9, 0.9, 0.9, 1.0)) else {
        return;
    };
    let Some(dark) = render_scene(Vec4::new(0.1, 0.1, 0.1, 1.0)) else {
        return;
    };

    let b = bright.luma(W / 2, H / 2);
    let d = dark.luma(W / 2, H / 2);
    assert!(
        b > d + 20.0,
        "a 0.9 albedo cube ({b:.1}) is not meaningfully brighter than a 0.1 one ({d:.1}) — the \
         editor's instance data is not carrying the material through"
    );
}

/// The editor casts shadows onto the world, not just into a shadow map.
///
/// `record_studio_shadow_passes` renders four cascades every frame; nothing checked that a single
/// pixel of the result reaches the screen. It nearly went down as broken during the viewport
/// investigation: forcing `shadow_visibility = 1.0` in the forward shader changed the sampled
/// pixel by zero, which reads like a dead shadow path. It was not — the sample was on a lit face.
/// The scene below puts the question where it can be answered.
///
/// Measured on this path: shadowed ground luma 172.7 against 223.8 lit, and the shadow is warm
/// (195,168,153) because what survives it is the hemisphere ambient, which is warm by design. The
/// threshold sits at 0.90 — far above "no shadow" (1.0) and far below what was measured.
#[test]
fn the_editor_casts_a_shadow_onto_the_ground() {
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available()) {
        eprintln!("skipping: no GPU adapter");
        return;
    }
    if pollster::block_on(Renderer::headless_adapter_is_software()) {
        eprintln!("skipping: software adapter");
        return;
    }

    const S: u32 = 256;
    let frame = pollster::block_on(async {
        let mut renderer = shared_device_renderer(S, S).await;
        let mut am = AssetManager::new();
        let mut world = World::new();
        let tex = am.create_white_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
        );

        // A wide, rough, near-white floor two units down: one normal everywhere, so the only thing
        // that can make part of it darker than the rest is a shadow.
        let ground = world.spawn();
        world.add_component(ground, Transform::new(Vec3::new(0.0, -2.0, 0.0)));
        world.add_component(ground, AssetManager::create_plane(&renderer.device, 40.0));
        world.add_component(
            ground,
            Material::new(tex.clone()).with_pbr(Vec4::new(0.8, 0.8, 0.8, 1.0), 0.9, 0.0),
        );
        world.add_component(ground, MeshRenderer::new());

        let cube = world.spawn();
        world.add_component(cube, Transform::new(Vec3::ZERO));
        world.add_component(cube, AssetManager::create_cube(&renderer.device));
        world.add_component(
            cube,
            Material::new(tex).with_pbr(Vec4::new(0.9, 0.25, 0.25, 1.0), 0.6, 0.0),
        );
        world.add_component(cube, MeshRenderer::new());

        let cam = world.spawn();
        world.add_component(
            cam,
            Transform::new(Vec3::new(0.0, 10.0, 10.0)).with_rotation(
                gizmo::renderer::components::Camera::rotation_from(
                    -std::f32::consts::FRAC_PI_2,
                    -0.6,
                ),
            ),
        );
        world.add_component(
            cam,
            gizmo::renderer::components::Camera::new(
                std::f32::consts::FRAC_PI_4,
                0.1,
                1000.0,
                true,
            ),
        );

        // Tilted so the shadow lands beside the cube rather than under it, where the cube's own
        // pixels would be measured instead.
        world.spawn_bundle(gizmo::prelude::DirectionalLightBundle {
            rotation: gizmo::math::Quat::from_rotation_z(-0.9)
                * gizmo::math::Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
            ..Default::default()
        });

        let state = StudioState {
            current_fps: 60.0,
            actual_dt: 1.0 / 60.0,
            editor_camera: cam,
            game_camera: Entity::new(4242, 0),
            do_raycast: false,
            play: gizmo::systems::PlayLoop::new(),
            asset_watcher: None,
            gc_timer: 0.0,
            autosave_timer: 0.0,
            visible_entity_count: 0,
            draw_call_count: 0,
            session: None,
            game: None,
        };

        let format = renderer.config.format;
        let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("studio-shadow-target"),
            size: wgpu::Extent3d {
                width: S,
                height: S,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: renderer.output_view_formats(),
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc = renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        execute_render_pipeline(&mut world, &state, &mut enc, &view, &mut renderer, 0.0);

        // S * 4 = 1024, already 256-aligned.
        let staging = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("studio-shadow-readback"),
            size: u64::from(S * S * BPP),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        enc.copy_texture_to_buffer(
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
                    bytes_per_row: Some(S * BPP),
                    rows_per_image: Some(S),
                },
            },
            wgpu::Extent3d {
                width: S,
                height: S,
                depth_or_array_layers: 1,
            },
        );
        renderer.queue.submit(std::iter::once(enc.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = renderer.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv().expect("readback channel").expect("readback");
        let pixels = slice
            .get_mapped_range()
            // wgpu 30 made this fallible; the range is the whole buffer the test just mapped.
            .expect("a just-mapped buffer's full range is always valid")
            .to_vec();
        staging.unmap();
        (
            pixels,
            matches!(format.remove_srgb_suffix(), wgpu::TextureFormat::Bgra8Unorm),
        )
    });

    let (pixels, bgra) = frame;
    let luma = |x: u32, y: u32| {
        let i = ((y * S + x) * BPP) as usize;
        let (a, b, c) = (pixels[i], pixels[i + 1], pixels[i + 2]);
        let (r, g, bl) = if bgra { (c, b, a) } else { (a, b, c) };
        0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(bl)
    };

    let shadow = luma(75, 215);
    let lit = luma(200, 215);
    assert!(
        lit > 150.0,
        "the control patch is not lit ground ({lit:.1}) — the scene framing moved and this test is          measuring something else"
    );
    assert!(
        shadow < lit * 0.90,
        "no shadow on the ground: the shadowed patch ({shadow:.1}) is not meaningfully darker than          the lit one ({lit:.1}). The editor records four cascades every frame; this is the only          check that any of it reaches a pixel"
    );
}

/// Render one studio frame with the Game panel either visible or hidden, and read both targets.
///
/// `game_view_visible` is a real input now: the studio only renders the separate game-camera pass
/// for a panel that is actually on screen, and this is what lets both halves of that be tested —
/// the picture when it is shown, and the absence of the work when it is not.
fn render_scene_and_game_targets(game_view_visible: bool) -> (Vec<u8>, Vec<u8>) {
    render_with_shading(game_view_visible, 0)
}

/// Render one studio frame at a given toolbar shading mode, and read both targets.
fn render_with_shading(game_view_visible: bool, shading_mode: u32) -> (Vec<u8>, Vec<u8>) {
    render_with_editor(game_view_visible, |ed| ed.shading_mode = shading_mode)
}

/// Render one studio frame with the editor state tweaked, and read both targets.
fn render_with_editor(
    game_view_visible: bool,
    tweak: impl FnOnce(&mut gizmo::editor::EditorState),
) -> (Vec<u8>, Vec<u8>) {
    render_with_world(game_view_visible, tweak, |_| {})
}

/// [`render_with_editor`], with the world tweaked too, after the cube, the two cameras and the
/// sun are in it.
fn render_with_world(
    game_view_visible: bool,
    tweak: impl FnOnce(&mut gizmo::editor::EditorState),
    tweak_world: impl FnOnce(&mut World),
) -> (Vec<u8>, Vec<u8>) {
    pollster::block_on(async {
        let mut renderer = shared_device_renderer(W, H).await;
        let mut am = AssetManager::new();
        let mut world = World::new();
        let tex = am.create_white_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
        );

        // Both cameras must be able to see the cube.
        //
        // The obvious setup — point them in opposite directions — proves nothing here, and finding
        // out why is worth the comment: the editor culls against the **game** camera even in edit
        // mode (deliberately, so you can watch what the game would drop). A cube behind the game
        // camera is therefore culled out of the batch list altogether and missing from *both*
        // pictures, which makes them identical for a reason that has nothing to do with the defect
        // under test. So: same direction, very different distance.
        let cube = world.spawn();
        world.add_component(cube, Transform::new(Vec3::new(0.0, 0.0, 0.0)));
        world.add_component(cube, AssetManager::create_cube(&renderer.device));
        world.add_component(
            cube,
            Material::new(tex).with_pbr(Vec4::new(0.9, 0.2, 0.2, 1.0), 0.6, 0.0),
        );
        world.add_component(cube, MeshRenderer::new());

        // Editor camera: looking AT the cube from -X.
        let editor_cam = world.spawn();
        world.add_component(
            editor_cam,
            Transform::new(Vec3::new(-6.0, 0.0, 0.0))
                .with_rotation(gizmo::renderer::components::Camera::rotation_from(0.0, 0.0)),
        );
        world.add_component(
            editor_cam,
            gizmo::renderer::components::Camera::new(
                std::f32::consts::FRAC_PI_4,
                0.1,
                1000.0,
                true,
            ),
        );

        // Game camera: same direction, four times further back, so the cube it sees is a
        // fraction of the size — a difference no shared render can produce.
        let game_cam = world.spawn();
        world.add_component(
            game_cam,
            Transform::new(Vec3::new(-25.0, 0.0, 0.0))
                .with_rotation(gizmo::renderer::components::Camera::rotation_from(0.0, 0.0)),
        );
        world.add_component(
            game_cam,
            gizmo::renderer::components::Camera::new(
                std::f32::consts::FRAC_PI_4,
                0.1,
                1000.0,
                false,
            ),
        );

        let sun = world.spawn_bundle(gizmo::prelude::DirectionalLightBundle::default());
        // Out of both cameras' view. A directional light's position lights nothing, and at the origin
        // its icon (`render_pipeline::furniture`) sits on the cube every test here reads.
        if let Some(mut t) = world.query_mut::<&mut Transform>().get_mut(sun) {
            t.position = Vec3::new(0.0, 40.0, 0.0);
        }
        tweak_world(&mut world);

        let make_target = |label: &str, device: &wgpu::Device, format: wgpu::TextureFormat| {
            let t = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: W,
                    height: H,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &if format.is_srgb() {
                    vec![format.remove_srgb_suffix()]
                } else {
                    Vec::new()
                },
            });
            let v = t.create_view(&wgpu::TextureViewDescriptor::default());
            (t, v)
        };
        let format = renderer.config.format;
        let (scene_tex, scene_view) = make_target("scene-rtt", &renderer.device, format);
        let (game_tex, game_view) = make_target("game-rtt", &renderer.device, format);

        world.insert_resource(gizmo::renderer::components::EditorRenderTarget(
            gizmo::renderer::components::RenderTarget {
                view: std::sync::Arc::new(scene_view),
                width: W,
                height: H,
            },
        ));
        world.insert_resource(gizmo::renderer::components::GameRenderTarget(
            gizmo::renderer::components::RenderTarget {
                view: std::sync::Arc::new(game_view),
                width: W,
                height: H,
            },
        ));

        // The panel's own answer, which the pipeline reads through `EditorState`. Without one in
        // the world the studio takes the hidden path and never renders the game camera at all.
        let mut ed = gizmo::editor::EditorState::default();
        ed.game_view_visible = game_view_visible;
        tweak(&mut ed);
        world.insert_resource(ed);

        let state = StudioState {
            current_fps: 60.0,
            actual_dt: 1.0 / 60.0,
            editor_camera: editor_cam,
            game_camera: game_cam,
            do_raycast: false,
            play: gizmo::systems::PlayLoop::new(),
            asset_watcher: None,
            gc_timer: 0.0,
            autosave_timer: 0.0,
            visible_entity_count: 0,
            draw_call_count: 0,
            session: None,
            game: None,
        };

        // A throwaway swapchain-ish view: with an EditorRenderTarget present the pipeline clears
        // this and draws into the target instead.
        let (_scratch_tex, scratch_view) = make_target("scratch", &renderer.device, format);
        let mut enc = renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        execute_render_pipeline(
            &mut world,
            &state,
            &mut enc,
            &scratch_view,
            &mut renderer,
            0.0,
        );

        let read = |tex: &wgpu::Texture, enc: &mut wgpu::CommandEncoder, device: &wgpu::Device| {
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: u64::from(W * H * BPP),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            enc.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &buf,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(W * BPP),
                        rows_per_image: Some(H),
                    },
                },
                wgpu::Extent3d {
                    width: W,
                    height: H,
                    depth_or_array_layers: 1,
                },
            );
            buf
        };
        let scene_buf = read(&scene_tex, &mut enc, &renderer.device);
        let game_buf = read(&game_tex, &mut enc, &renderer.device);
        renderer.queue.submit(std::iter::once(enc.finish()));

        let fetch = |buf: &wgpu::Buffer, device: &wgpu::Device| {
            let slice = buf.slice(..);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            let _ = device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            });
            rx.recv().expect("channel").expect("map");
            let v = slice
                .get_mapped_range()
                // wgpu 30 made this fallible; the range is the whole buffer the test just mapped.
                .expect("a just-mapped buffer's full range is always valid")
                .to_vec();
            buf.unmap();
            v
        };
        (
            fetch(&scene_buf, &renderer.device),
            fetch(&game_buf, &renderer.device),
        )
    })
}

/// How many bytes of the two targets differ. Counted rather than compared with `assert_ne!`,
/// because a failure there prints two 64 KB byte arrays into the log and buries its own message.
fn target_difference(scene_px: &[u8], game_px: &[u8]) -> usize {
    scene_px
        .iter()
        .zip(game_px.iter())
        .filter(|(a, b)| a != b)
        .count()
}

/// The Game panel shows the game camera, not a copy of the scene view.
///
/// # The defect this guards
///
/// Studio used to make one scene render per frame and post-process it into both targets, so the
/// Game tab was a byte-identical copy of the Scene tab — editor camera, gizmos, grid and all —
/// precisely while you were editing, which is when a game preview is worth having. Measured before
/// the fix: 0 of 65536 bytes differed.
///
/// # The trap in fixing it, which this test also pins
///
/// The obvious fix — write the game camera's uniforms mid-frame and record a second pass into the
/// same encoder — does not work, and fails in a way that looks like nothing happened at all:
/// `Queue::write_buffer` is ordered against **submissions**, not against commands. Every write
/// made before a submit applies to every pass in it, so the second write reached the first render
/// too and both panels showed the game camera. The fix is a submission boundary: the game view is
/// drawn into its own encoder and submitted before the editor's uniforms are written back.
///
/// # Why the cameras point the same way
///
/// Pointing them in opposite directions proves nothing here: the editor culls against the **game**
/// camera even in edit mode (deliberately — it lets you watch what the game would drop), so a cube
/// behind the game camera is culled out of the batch list and missing from both pictures. Same
/// direction, four times the distance, is a difference no shared render can fake.
#[test]
fn the_game_view_shows_the_game_camera_not_the_editor_camera() {
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available()) {
        return;
    }
    if pollster::block_on(Renderer::headless_adapter_is_software()) {
        return;
    }
    let (scene_px, game_px) = render_scene_and_game_targets(true);
    let differing = target_difference(&scene_px, &game_px);
    assert!(
        differing > scene_px.len() / 100,
        "the game target is byte-identical to the scene target ({differing} of {} bytes differ): \
         two cameras pointed in opposite directions produced the same picture, because only one \
         render happened",
        scene_px.len()
    );
}

/// **The Game panel is the game's own picture**, drawn through the game path
/// (`gizmo::systems::render::draw_camera_into`), and the HUD is the plainest part of it to see:
/// the game draws its UI over every frame, and the editor's own forward path draws none.
///
/// Until 2026-11-22 the Game panel was that forward path from the game camera — no deferred
/// lighting, no screen-space effects, no TAA, no HUD — and in play mode a copy of the Scene
/// panel. Measured with this test against the old path: the box's colour was nowhere in the Game
/// panel.
#[test]
fn the_game_view_draws_what_the_game_draws_hud_included() {
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available()) {
        return;
    }
    if pollster::block_on(Renderer::headless_adapter_is_software()) {
        return;
    }
    // A pure-blue HUD box over the panel's middle, above everything.
    let (scene_px, game_px) = render_with_world(
        true,
        |_| {},
        |world| {
            world.spawn_bundle((
                gizmo::ui::Node {
                    position: gizmo::math::Vec2::new(W as f32 * 0.25, H as f32 * 0.25),
                    size: gizmo::math::Vec2::new(W as f32 * 0.5, H as f32 * 0.5),
                    visible: true,
                    ..Default::default()
                },
                gizmo::ui::BackgroundColor(Vec4::new(0.0, 0.0, 1.0, 1.0)),
                gizmo::ui::ZIndex(1000),
            ));
        },
    );
    // Whatever the target's channel order (RGBA or BGRA), a pure blue is one of the two outer
    // channels high and the other two low.
    let blue = |px: &[u8]| {
        px.as_chunks::<{ BPP as usize }>()
            .0
            .iter()
            .filter(|p| p[1] < 40 && ((p[2] > 200 && p[0] < 40) || (p[0] > 200 && p[2] < 40)))
            .count()
    };
    let in_game = blue(&game_px);
    let box_px = (W as usize / 2) * (H as usize / 2);
    assert!(
        in_game > box_px * 9 / 10,
        "the HUD box is not in the Game panel ({in_game} of its {box_px} pixels): the panel is not \
         the game path's picture"
    );
    // The scene's red cube is no help to the count: it is lit, not pure, and under the box.
    let _ = scene_px;
}

/// **Editor furniture is the Scene panel's alone**: an `EditorOnly` object (a light icon, the
/// grid, the gizmo handles) is drawn where the scene is edited and nowhere the game is shown.
///
/// Written ahead of moving the Scene panel onto the game path (2026-11-22), whose draw leaves
/// `EditorOnly` out everywhere: nothing tested that the viewport shows its furniture at all.
#[test]
fn editor_furniture_is_in_the_scene_panel_and_not_the_game_panel() {
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available()) {
        return;
    }
    if pollster::block_on(Renderer::headless_adapter_is_software()) {
        return;
    }
    // A bright green unlit cube above the scene's red one, in view of both cameras: the helper's
    // cube's mesh and material, recoloured.
    let (scene_px, game_px) = render_with_world(
        true,
        |_| {},
        |world| {
            let mesh = world
                .query::<&gizmo::renderer::components::Mesh>()
                .iter()
                .next()
                .cloned()
                .expect("the helper's cube");
            let mat = world
                .query::<&Material>()
                .iter()
                .next()
                .cloned()
                .expect("the helper's cube's material");
            let icon = world.spawn();
            world.add_component(
                icon,
                Transform::new(Vec3::new(0.0, 1.6, 0.0)).with_scale(Vec3::splat(0.4)),
            );
            world.add_component(icon, mesh);
            world.add_component(icon, mat.with_unlit(Vec4::new(0.0, 4.0, 0.0, 1.0)));
            world.add_component(icon, MeshRenderer::new());
            world.add_component(icon, gizmo::core::component::EditorOnly);
        },
    );
    let green = |px: &[u8]| {
        px.as_chunks::<{ BPP as usize }>()
            .0
            .iter()
            .filter(|p| p[1] > 200 && p[0] < 80 && p[2] < 80)
            .count()
    };
    let (in_scene, in_game) = (green(&scene_px), green(&game_px));
    assert!(
        in_scene > 20,
        "the furniture is not in the Scene panel ({in_scene} pixels)"
    );
    assert_eq!(
        in_game, 0,
        "the furniture is in the Game panel ({in_game} pixels)"
    );
}

/// **The selection's box is the Scene panel's alone**: the orange box round a selected entity is
/// drawn where the scene is edited and not in the game's picture.
///
/// It was written into the game's `Gizmos` by the studio's update, with the game's `depth_test`
/// switched off to keep it on top, and the game path draws the game's lines into the Game panel too:
/// the editor's box (and the cameras' and lights' icons) showed in the game's own view. It is the
/// editor's own lines now (`EditorLines`, `render_pipeline::furniture`).
#[test]
fn the_selection_box_is_in_the_scene_panel_and_not_the_game_panel() {
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available()) {
        return;
    }
    if pollster::block_on(Renderer::headless_adapter_is_software()) {
        return;
    }
    // The world's tweak runs before the editor's state is made: the cube's id goes from one to the
    // other through a cell.
    let render = |select: bool| {
        let cube = std::cell::Cell::new(None);
        render_with_world(
            true,
            |ed| {
                if let (true, Some(id)) = (select, cube.get()) {
                    ed.select_exclusive(id);
                }
            },
            |world| {
                let id = world
                    .query::<(Entity, &gizmo::renderer::components::Mesh)>()
                    .iter()
                    .next()
                    .map(|(e, _)| e)
                    .expect("the helper's cube");
                world.add_component(id, GlobalTransform::default());
                cube.set(Some(id));
            },
        )
    };
    let (scene_on, game_on) = render(true);
    let (scene_off, game_off) = render(false);
    let changed_scene = target_difference(&scene_on, &scene_off);
    let changed_game = target_difference(&game_on, &game_off);
    assert!(
        changed_scene > 50,
        "the selection box is not in the Scene panel ({changed_scene} bytes changed)"
    );
    assert_eq!(
        changed_game, 0,
        "the selection box is in the Game panel ({changed_game} bytes changed)"
    );
}

/// **The collider overlay draws**: with `show_colliders` on, a collider's outline is in the Scene
/// panel, and with it off it is not. Written with the furniture test above, for the same move:
/// nothing tested that the overlay reaches the viewport.
///
/// The outline is the editor's own lines (`EditorLines`), which the render pipeline makes from the
/// switch each frame and the game path draws into the Scene panel alone. Until 2026-11-22 the
/// studio's update wrote them into the game's `Gizmos`; this test then had to do what the update
/// did.
#[test]
fn the_collider_overlay_shows_when_asked_for() {
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available()) {
        return;
    }
    if pollster::block_on(Renderer::headless_adapter_is_software()) {
        return;
    }
    let collider = |world: &mut World| {
        world.spawn_bundle((
            Transform::new(Vec3::new(0.0, 0.0, 0.0)),
            GlobalTransform::default(),
            gizmo::physics::Collider::box_collider(Vec3::splat(2.0)),
        ));
    };
    let (on, _) = render_with_world(false, |ed| ed.show_colliders = true, collider);
    let (off, _) = render_with_world(false, |ed| ed.show_colliders = false, collider);
    let differing = target_difference(&on, &off);
    assert!(
        differing > on.len() / 200,
        "the overlay changed {differing} of {} bytes: the collider's outline is not drawn",
        on.len()
    );
}

/// The other half: a Game panel nobody is looking at costs nothing.
///
/// In the default layout Scene and Game are tabs of the same leaf, so at most one is ever on
/// screen — and the studio used to render the game camera as a full extra scene pass every frame
/// regardless, which measured as roughly 40% of the frame (2.6-3.0 ms down to 1.65-1.69 ms on this
/// machine). With the panel hidden that pass must not happen: the game target is not touched, and
/// still holds the zeros it was made with. (While the panels had a renderer of their own, a hidden
/// panel got a copy of the Scene panel's picture, and this test compared the two.)
///
/// This is the assertion that stops the gate being quietly inverted or dropped. Without it, a gate
/// that never fires would leave the test above green and the saving gone.
#[test]
fn a_hidden_game_panel_does_not_pay_for_a_second_render() {
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available()) {
        return;
    }
    if pollster::block_on(Renderer::headless_adapter_is_software()) {
        return;
    }
    let (_, game_px) = render_scene_and_game_targets(false);
    let drawn = game_px.iter().filter(|&&b| b != 0).count();
    assert_eq!(
        drawn, 0,
        "{drawn} bytes of the game target were drawn with the panel hidden — the game camera's \
         pass ran for a panel nobody is looking at"
    );
}

/// The "show grid" preference actually hides the grid.
///
/// It was a checkbox that wrote a value to disk and was read by nobody: the grid draw was gated on
/// play mode alone. Nothing pinned the grid at all, in either direction — `cargo test` could not
/// tell a viewport with a grid from one without.
///
/// Two renders of the same world, differing only in that one flag, compared over the whole frame.
/// A count rather than an eyeball: the grid is thin lines over a dark clear, so a threshold picked
/// from a single sample point would be luck.
#[test]
fn the_show_grid_preference_hides_the_grid() {
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available()) {
        eprintln!("skipping: no GPU adapter");
        return;
    }
    if pollster::block_on(Renderer::headless_adapter_is_software()) {
        eprintln!("skipping: software adapter");
        return;
    }

    let with_grid = render_grid_scene(true).expect("first render");
    let without = render_grid_scene(false).expect("second render");

    let differing = with_grid
        .iter()
        .zip(without.iter())
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        differing > 200,
        "turning the grid off changed only {differing} bytes — the preference is not reaching the \
         grid draw"
    );

    // And the direction: the grid ADDS light lines over a dark clear, so the frame with it is the
    // brighter one. Without this the test would also pass if the flag inverted.
    let sum = |px: &[u8]| {
        px.as_chunks::<4>()
            .0
            .iter()
            .map(|c| u64::from(c[0]) + u64::from(c[1]) + u64::from(c[2]))
            .sum::<u64>()
    };
    assert!(
        sum(&with_grid) > sum(&without),
        "the frame WITH the grid is not brighter than the one without — the flag is inverted"
    );
}

/// A scene that is nothing but the editor grid, rendered with `show_grid` set either way.
fn render_grid_scene(show_grid: bool) -> Option<Vec<u8>> {
    pollster::block_on(async {
        let mut renderer = shared_device_renderer(W, H).await;
        let mut am = AssetManager::new();
        let mut world = World::new();
        let tex = am.create_white_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
        );

        // The grid, exactly as `gizmo_studio::setup` builds it.
        let grid = world.spawn();
        world.add_component(grid, Transform::new(Vec3::ZERO));
        world.add_component(
            grid,
            AssetManager::create_editor_grid_mesh(&renderer.device, 500.0),
        );
        let mut grid_mat = Material::new(tex);
        grid_mat.albedo = Vec4::ONE;
        grid_mat.material_type = gizmo::renderer::components::MaterialType::Grid;
        world.add_component(grid, grid_mat);
        world.add_component(grid, MeshRenderer::new());

        // Looking down at the grid from above, so it fills the frame.
        let cam = world.spawn();
        world.add_component(
            cam,
            Transform::new(Vec3::new(0.0, 6.0, 6.0)).with_rotation(
                gizmo::renderer::components::Camera::rotation_from(
                    -std::f32::consts::FRAC_PI_2,
                    -0.7,
                ),
            ),
        );
        world.add_component(
            cam,
            gizmo::renderer::components::Camera::new(
                std::f32::consts::FRAC_PI_4,
                0.1,
                1000.0,
                true,
            ),
        );
        world.spawn_bundle(gizmo::prelude::DirectionalLightBundle::default());

        let mut ed = gizmo::editor::EditorState::default();
        ed.prefs.show_grid = show_grid;
        world.insert_resource(ed);

        let state = StudioState {
            current_fps: 60.0,
            actual_dt: 1.0 / 60.0,
            editor_camera: cam,
            game_camera: Entity::new(4242, 0),
            do_raycast: false,
            play: gizmo::systems::PlayLoop::new(),
            asset_watcher: None,
            gc_timer: 0.0,
            autosave_timer: 0.0,
            visible_entity_count: 0,
            draw_call_count: 0,
            session: None,
            game: None,
        };

        let format = renderer.config.format;
        let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("grid-target"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: renderer.output_view_formats(),
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc = renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        execute_render_pipeline(&mut world, &state, &mut enc, &view, &mut renderer, 0.0);

        let staging = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grid-readback"),
            size: u64::from(W * H * BPP),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        enc.copy_texture_to_buffer(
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
                    bytes_per_row: Some(W * BPP),
                    rows_per_image: Some(H),
                },
            },
            wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
        renderer.queue.submit(std::iter::once(enc.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = renderer.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv().expect("readback channel").expect("readback");
        let pixels = slice
            .get_mapped_range()
            // wgpu 30 made this fallible; the range is the whole buffer the test just mapped.
            .expect("a just-mapped buffer's full range is always valid")
            .to_vec();
        staging.unmap();
        Some(pixels)
    })
}

/// `ShadowCasting::Off` removes the shadow and keeps the object; `Only` does the reverse.
///
/// The engine decided shadow casting from the *material* — unlit, skybox and grid were excluded and
/// everything else cast — so two objects sharing a material could not differ. This is the per-object
/// answer, and the three states are only meaningful if each one changes the picture in its own way,
/// which is what the three renders below compare.
#[test]
fn per_object_shadow_casting_controls_the_shadow_and_the_object() {
    use gizmo::renderer::components::ShadowCasting;

    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available()) {
        eprintln!("skipping: no GPU adapter");
        return;
    }
    if pollster::block_on(Renderer::headless_adapter_is_software()) {
        eprintln!("skipping: software adapter");
        return;
    }

    let on = shadow_scene(ShadowCasting::On).expect("On");
    let off = shadow_scene(ShadowCasting::Off).expect("Off");
    let only = shadow_scene(ShadowCasting::Only).expect("Only");

    // Sample points established by the existing shadow test: (75,215) sits in the cast shadow,
    // (200,215) on lit ground, and the cube covers the centre.
    let at = |px: &[u8], x: u32, y: u32| {
        let i = ((y * 256 + x) * BPP) as usize;
        let (a, b, c) = (px[i], px[i + 1], px[i + 2]);
        let (r, g, bl) = (c, b, a); // this surface is BGRA; the exact channel order is irrelevant
                                    // to a luma comparison, but keep it consistent
        0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(bl)
    };

    let shadow_on = at(&on, 75, 215);
    let lit_on = at(&on, 200, 215);
    assert!(
        shadow_on < lit_on * 0.90,
        "the control render has no shadow to remove"
    );

    // Off: that patch is now lit like the rest of the floor.
    let shadow_off = at(&off, 75, 215);
    assert!(
        shadow_off > shadow_on * 1.10,
        "ShadowCasting::Off did not remove the shadow ({shadow_on:.1} → {shadow_off:.1})"
    );

    // Only: the shadow is back, and the cube itself is gone from the picture.
    let shadow_only = at(&only, 75, 215);
    assert!(
        shadow_only < lit_on * 0.90,
        "ShadowCasting::Only lost the shadow ({shadow_only:.1})"
    );
    // Counted, not sampled: a single point is a guess about where the cube landed, and the first
    // version of this assertion guessed wrong — it picked a spot that was floor in both renders and
    // reported "Only still drew the cube" from two identical background pixels.
    let cube_pixels_changed = on
        .as_chunks::<{ BPP as usize }>()
        .0
        .iter()
        .zip(only.as_chunks::<{ BPP as usize }>().0.iter())
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        cube_pixels_changed > 200,
        "ShadowCasting::Only changed only {cube_pixels_changed} pixels — the cube is still being \
         drawn into the camera's picture"
    );
}

/// **A plane casts a shadow in the editor viewport, as in the game.** The viewport's shadow pass drew
/// every mesh by its back faces, as the game's did, and a plane facing the sun has none: it cast
/// nothing. The same plane drawn casting and not casting differs now by its shadow on the ground.
#[test]
fn an_open_mesh_casts_a_shadow_in_the_viewport() {
    use gizmo::renderer::components::ShadowCasting;
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return;
    }
    let casting = shadow_scene_of(ShadowCasting::On, true).expect("On");
    let not_casting = shadow_scene_of(ShadowCasting::Off, true).expect("Off");
    let luma = |p: &[u8]| (u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])) / 3;
    let shadowed = casting
        .chunks(BPP as usize)
        .zip(not_casting.chunks(BPP as usize))
        .filter(|(a, b)| luma(a) + 20 < luma(b))
        .count();
    assert!(
        shadowed > 1000,
        "a plane facing the sun shadows {shadowed} pixels of the ground"
    );
}

/// **A cut-out casts the shadow of what it keeps, in the editor viewport as in the game.** The
/// viewport's shadow pass had no fragment stage either, so a cut-out cast its whole quad. A plane cut
/// out everywhere (alpha 0.3 under a 0.5 threshold) casts nothing now, and one kept everywhere casts as
/// the plain plane does, through the stage that cuts: 1368 pixels each.
#[test]
fn a_cut_out_casts_what_it_keeps_in_the_viewport() {
    use gizmo::renderer::components::ShadowCasting;
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return;
    }
    let luma = |p: &[u8]| (u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])) / 3;
    // The plane casting and not casting: the two frames differ by its shadow alone.
    let shadowed = |adjust: fn(Material) -> Material| {
        let on = shadow_scene_with(ShadowCasting::On, true, adjust).expect("On");
        let off = shadow_scene_with(ShadowCasting::Off, true, adjust).expect("Off");
        on.chunks(BPP as usize)
            .zip(off.chunks(BPP as usize))
            .filter(|(a, b)| luma(a) + 20 < luma(b))
            .count()
    };
    let whole = shadowed(|m| m);
    // Kept at 0.8, between the threshold and 1. The viewport drew such texels blended while writing
    // depth until `an_opaque_cut_out_is_drawn_solid_in_the_viewport` held, so this count changed from
    // run to run (4 in 25 read 2786): the ground or the clear colour showed through, by which batch a
    // hash map gave first.
    let kept = shadowed(|m| {
        m.with_pbr(Vec4::new(0.9, 0.25, 0.25, 0.8), 0.6, 0.0)
            .with_transparent(false)
            .with_alpha_cutoff(0.5)
    });
    // `with_pbr` makes an alpha under 1 transparent; a cut-out is opaque, cut.
    let cut = shadowed(|m| {
        m.with_pbr(Vec4::new(0.9, 0.25, 0.25, 0.3), 0.6, 0.0)
            .with_transparent(false)
            .with_alpha_cutoff(0.5)
    });
    assert!(
        whole > 1000,
        "the plane shadows {whole} pixels of the ground"
    );
    assert_eq!(
        kept, whole,
        "a cut-out kept everywhere casts {kept} against the plane's {whole}"
    );
    assert_eq!(
        cut, 0,
        "a cut-out cut away everywhere casts {cut} shadow pixels"
    );
}

/// The shadow scenario from `the_editor_casts_a_shadow_onto_the_ground`, with the cube's casting
/// mode as a parameter. Returns the frame as raw bytes.
fn shadow_scene(mode: gizmo::renderer::components::ShadowCasting) -> Option<Vec<u8>> {
    shadow_scene_of(mode, false)
}

/// [`shadow_scene`], with a plane facing up in the cube's place when `plane`.
fn shadow_scene_of(
    mode: gizmo::renderer::components::ShadowCasting,
    plane: bool,
) -> Option<Vec<u8>> {
    shadow_scene_with(mode, plane, |m| m)
}

/// [`shadow_scene_of`], the caster's material changed by `adjust`.
fn shadow_scene_with(
    mode: gizmo::renderer::components::ShadowCasting,
    plane: bool,
    adjust: fn(Material) -> Material,
) -> Option<Vec<u8>> {
    const S: u32 = 256;
    Some(pollster::block_on(async {
        let mut renderer = shared_device_renderer(S, S).await;
        let mut am = AssetManager::new();
        let mut world = World::new();
        let tex = am.create_white_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
        );

        let ground = world.spawn();
        world.add_component(ground, Transform::new(Vec3::new(0.0, -2.0, 0.0)));
        world.add_component(ground, AssetManager::create_plane(&renderer.device, 40.0));
        world.add_component(
            ground,
            Material::new(tex.clone()).with_pbr(Vec4::new(0.8, 0.8, 0.8, 1.0), 0.9, 0.0),
        );
        world.add_component(ground, MeshRenderer::new());

        let cube = world.spawn();
        world.add_component(cube, Transform::new(Vec3::ZERO));
        world.add_component(
            cube,
            if plane {
                AssetManager::create_plane(&renderer.device, 2.0)
            } else {
                AssetManager::create_cube(&renderer.device)
            },
        );
        world.add_component(
            cube,
            adjust(Material::new(tex).with_pbr(Vec4::new(0.9, 0.25, 0.25, 1.0), 0.6, 0.0)),
        );
        world.add_component(cube, MeshRenderer::new().with_shadows(mode));

        let cam = world.spawn();
        world.add_component(
            cam,
            Transform::new(Vec3::new(0.0, 10.0, 10.0)).with_rotation(
                gizmo::renderer::components::Camera::rotation_from(
                    -std::f32::consts::FRAC_PI_2,
                    -0.6,
                ),
            ),
        );
        world.add_component(
            cam,
            gizmo::renderer::components::Camera::new(
                std::f32::consts::FRAC_PI_4,
                0.1,
                1000.0,
                true,
            ),
        );
        world.spawn_bundle(gizmo::prelude::DirectionalLightBundle {
            rotation: gizmo::math::Quat::from_rotation_z(-0.9)
                * gizmo::math::Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
            ..Default::default()
        });

        viewport_frame(&mut world, &mut renderer, cam, S)
    }))
}

/// The editor viewport's frame of `world`, through `cam`, `size` pixels square: one call of the
/// studio's whole render pipeline, read back.
fn viewport_frame(world: &mut World, renderer: &mut Renderer, cam: Entity, size: u32) -> Vec<u8> {
    let state = StudioState {
        current_fps: 60.0,
        actual_dt: 1.0 / 60.0,
        editor_camera: cam,
        game_camera: Entity::new(4242, 0),
        do_raycast: false,
        play: gizmo::systems::PlayLoop::new(),
        asset_watcher: None,
        gc_timer: 0.0,
        autosave_timer: 0.0,
        visible_entity_count: 0,
        draw_call_count: 0,
        session: None,
        game: None,
    };

    let format = renderer.config.format;
    let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("viewport-frame-target"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: renderer.output_view_formats(),
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut enc = renderer
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    execute_render_pipeline(world, &state, &mut enc, &view, renderer, 0.0);

    let staging = renderer.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(size * size * BPP),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    enc.copy_texture_to_buffer(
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
                bytes_per_row: Some(size * BPP),
                rows_per_image: Some(size),
            },
        },
        wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
    );
    renderer.queue.submit(std::iter::once(enc.finish()));

    let slice = staging.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let _ = renderer.device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    });
    rx.recv().expect("channel").expect("map");
    let px = slice
        .get_mapped_range()
        // wgpu 30 made this fallible; the range is the whole buffer the test just mapped.
        .expect("a just-mapped buffer's full range is always valid")
        .to_vec();
    staging.unmap();
    px
}

/// A floor under a sun `angular_radius` wide, and a cube 2 m up that casts and is not drawn, seen from
/// straight above its shadow in the editor viewport — the cube there or not.
fn sun_viewport(angular_radius: f32, cube: bool) -> Vec<u8> {
    use gizmo::renderer::components::{DirectionalLight, LightRole, ShadowCasting};
    const S: u32 = 128;
    pollster::block_on(async {
        let mut renderer = shared_device_renderer(S, S).await;
        let mut am = AssetManager::new();
        let mut world = World::new();
        let tex = am.create_white_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
        );
        let ground = world.spawn();
        world.add_component(ground, Transform::new(Vec3::ZERO));
        world.add_component(ground, AssetManager::create_plane(&renderer.device, 40.0));
        world.add_component(
            ground,
            Material::new(tex.clone()).with_pbr(Vec4::new(0.8, 0.8, 0.8, 1.0), 0.9, 0.0),
        );
        world.add_component(ground, MeshRenderer::new());
        if cube {
            let e = world.spawn();
            world.add_component(
                e,
                Transform::new(Vec3::new(0.0, 2.0, 0.0)).with_scale(Vec3::splat(0.6)),
            );
            world.add_component(e, AssetManager::create_cube(&renderer.device));
            world.add_component(
                e,
                Material::new(tex).with_pbr(Vec4::new(0.9, 0.25, 0.25, 1.0), 0.6, 0.0),
            );
            world.add_component(e, MeshRenderer::new().with_shadows(ShadowCasting::Only));
        }
        let sun = world.spawn();
        let aim = Vec3::new(0.3, -1.0, 0.2).normalize();
        world.add_component(
            sun,
            Transform::new(Vec3::ZERO)
                .with_rotation(gizmo::math::Quat::from_rotation_arc(Vec3::NEG_Z, aim)),
        );
        world.add_component(
            sun,
            DirectionalLight::new(Vec3::ONE, 3.0, LightRole::Sun)
                .with_angular_radius(angular_radius),
        );
        // The shadow falls about (0.6, 0, 0.4).
        let cam = world.spawn();
        world.add_component(
            cam,
            Transform::new(Vec3::new(0.6, 5.0, 0.4)).with_rotation(
                gizmo::renderer::components::Camera::rotation_from(
                    -std::f32::consts::FRAC_PI_2,
                    0.002 - std::f32::consts::FRAC_PI_2,
                ),
            ),
        );
        world.add_component(
            cam,
            gizmo::renderer::components::Camera::new(
                std::f32::consts::FRAC_PI_4,
                0.1,
                1000.0,
                true,
            ),
        );
        viewport_frame(&mut world, &mut renderer, cam, S)
    })
}

/// **The editor's viewport softens the sun's shadow by the sun's size.** Its shader filtered the
/// sun's shadow 3×3 whatever the sun's size, so a soft sun cast a sharp shadow in the editor and a soft
/// one in the game; it takes the game's lookup (`sun_shadow_visibility`) since 2026-11-11. A cube 2 m
/// over the ground, seen from above: its shadow's penumbra is 371 pixels with no size, 925 under a sun
/// 0.05 rad wide and 1576 under one 0.1 rad wide.
#[test]
#[ignore = "requires a GPU adapter"]
fn the_editor_softens_the_sun_by_its_size() {
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return;
    }
    // The pixels the cube's shadow darkens by between 15 % and 80 % of the deepest it darkens any.
    let penumbra = |radius: f32| {
        let (with, without) = (sun_viewport(radius, true), sun_viewport(radius, false));
        let luma =
            |f: &[u8], i: usize| (f[i * 4] as i32 + f[i * 4 + 1] as i32 + f[i * 4 + 2] as i32) / 3;
        let dark: Vec<i32> = (0..with.len() / 4)
            .map(|i| (luma(&without, i) - luma(&with, i)).max(0))
            .collect();
        let deepest = *dark.iter().max().unwrap_or(&0);
        dark.iter()
            .filter(|&&d| d * 100 > deepest * 15 && d * 100 <= deepest * 80)
            .count()
    };
    let (sharp, soft, softer) = (penumbra(0.0), penumbra(0.05), penumbra(0.1));
    assert!(
        soft > sharp * 2 && softer * 2 > soft * 3,
        "the editor's penumbra {sharp} → {soft} → {softer} as the sun grows"
    );
}

/// A floor under a spot, a point or a rectangle light 4 m up, and a cube 2 m up that casts and is
/// not drawn, seen in the editor viewport: the light casting (`casts_shadows`) or not, the cube there
/// or not. The frame, and the shadow passes it recorded (`RenderStats::shadow_passes`).
fn local_light_viewport(kind: u8, casts: bool, cube: bool) -> (Vec<u8>, u32) {
    const S: u32 = 128;
    pollster::block_on(async {
        let mut renderer = shared_device_renderer(S, S).await;
        let mut am = AssetManager::new();
        let mut world = World::new();
        let tex = am.create_white_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
        );
        let ground = world.spawn();
        world.add_component(ground, Transform::new(Vec3::ZERO));
        world.add_component(ground, AssetManager::create_plane(&renderer.device, 40.0));
        world.add_component(
            ground,
            Material::new(tex.clone()).with_pbr(Vec4::new(0.8, 0.8, 0.8, 1.0), 0.9, 0.0),
        );
        world.add_component(ground, MeshRenderer::new());
        if cube {
            let e = world.spawn();
            world.add_component(
                e,
                Transform::new(Vec3::new(0.0, 2.0, 0.0)).with_scale(Vec3::splat(0.5)),
            );
            world.add_component(e, AssetManager::create_cube(&renderer.device));
            world.add_component(
                e,
                Material::new(tex).with_pbr(Vec4::new(0.9, 0.25, 0.25, 1.0), 0.6, 0.0),
            );
            world.add_component(
                e,
                MeshRenderer::new().with_shadows(gizmo::renderer::components::ShadowCasting::Only),
            );
        }
        let light = world.spawn();
        let down = gizmo::math::Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        world.add_component(
            light,
            Transform::new(Vec3::new(0.3, 4.0, 0.2)).with_rotation(down),
        );
        match kind {
            0 => world.add_component(
                light,
                PointLight {
                    casts_shadows: casts,
                    ..PointLight::new(Vec3::ONE, 60.0, 30.0)
                },
            ),
            1 => world.add_component(
                light,
                gizmo::renderer::components::SpotLight {
                    casts_shadows: casts,
                    ..gizmo::renderer::components::SpotLight::new(Vec3::ONE, 60.0, 30.0, 0.8, 1.0)
                },
            ),
            // 2 cm across: a point's size, so its shadow can be held to the point's and the spot's. A
            // larger panel softens its edge (`a_light_with_a_size_casts_a_soft_shadow`): 20 cm read 783
            // pixels here against the point's 886.
            _ => world.add_component(
                light,
                gizmo::renderer::components::RectLight {
                    casts_shadows: casts,
                    ..gizmo::renderer::components::RectLight::new(Vec3::ONE, 60.0, 30.0, 0.02, 0.02)
                },
            ),
        }
        let cam = world.spawn();
        world.add_component(
            cam,
            Transform::new(Vec3::new(0.0, 8.0, 8.0)).with_rotation(
                gizmo::renderer::components::Camera::rotation_from(
                    -std::f32::consts::FRAC_PI_2,
                    -0.8,
                ),
            ),
        );
        world.add_component(
            cam,
            gizmo::renderer::components::Camera::new(
                std::f32::consts::FRAC_PI_4,
                0.1,
                1000.0,
                true,
            ),
        );
        let frame = viewport_frame(&mut world, &mut renderer, cam, S);
        (
            frame,
            renderer
                .render_stats
                .expect("the viewport records its stats")
                .shadow_passes,
        )
    })
}

/// **The editor's viewport draws a local light's shadow.** It drew none: the one point light that
/// could cast did so only through the deferred pass, and the viewport — the forward shader — never
/// looked. A point, a spot and a rectangle light over a floor, a cube between: the shadow darkens
/// 886, 877 and 880 pixels of the floor by 20 or more, alike for the three (one cube, one light
/// position, a point-sized panel), and none when the light does not cast; with the forward shader's
/// lookup ignored, 0.
/// The viewport records the shadow passes the game would: six for the point and the rectangle
/// light, one for the spot, and none at all when it does not cast — no sun, so no cascades either,
/// where the editor drew four fitted to its first light until 2026-11-11, which nothing read.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_local_light_casts_in_the_viewport() {
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return;
    }
    let luma = |p: &[u8]| (p[0] as i32 + p[1] as i32 + p[2] as i32) / 3;
    let shadow = |kind: u8, casts: bool| {
        let (with, passes) = local_light_viewport(kind, casts, true);
        let (without, _) = local_light_viewport(kind, casts, false);
        let pixels = with
            .chunks(BPP as usize)
            .zip(without.chunks(BPP as usize))
            .filter(|(a, b)| luma(a) + 20 < luma(b))
            .count();
        (pixels, passes)
    };
    let mut counts = Vec::new();
    for (kind, layers) in [(0, 6), (1, 1), (2, 6)] {
        assert_eq!(
            shadow(kind, false),
            (0, 0),
            "light {kind} casts without asking to"
        );
        let (cast, passes) = shadow(kind, true);
        assert!(
            cast > 200,
            "light {kind} casts {cast} shadow pixels in the viewport"
        );
        assert_eq!(passes, layers, "light {kind}'s shadow passes");
        counts.push(cast);
    }
    let (min, max) = (*counts.iter().min().unwrap(), *counts.iter().max().unwrap());
    assert!(
        max - min <= max / 50,
        "point, spot and rectangle cast alike: {counts:?}"
    );
}

/// Mean RGB over a square of the frame.
fn mean_rgb(px: &[u8], x0: usize, y0: usize, size: usize) -> (f32, f32, f32) {
    let (mut r, mut g, mut b) = (0u64, 0u64, 0u64);
    for y in y0..y0 + size {
        for x in x0..x0 + size {
            let i = (y * W as usize + x) * 4;
            r += px[i] as u64;
            g += px[i + 1] as u64;
            b += px[i + 2] as u64;
        }
    }
    let n = (size * size) as f32;
    (r as f32 / n, g as f32 / n, b as f32 / n)
}

/// The toolbar's four shading chips each draw a different picture.
///
/// # The defect this guards
///
/// Three of the four did nothing at all. The chips write `EditorState::shading_mode`, which the
/// studio forwards into the scene uniform — but the modes were implemented only in
/// `deferred_lighting.wgsl`, and the studio's viewport renders **forward**, through `shader.wgsl`,
/// which never read the field. Measured before the fix, at this resolution: Normals, Albedo and
/// Wire were each **0 of 65536 bytes** different from Lit.
///
/// "Wire" was doubly broken: `deferred_lighting.wgsl` reads mode 3 as Roughness/Metallic, so even
/// on the path where the uniform mattered, the chip labelled Wire meant something else. It is a
/// pipeline, not a shading term — and `renderer.scene.core.wireframe`, built from the same
/// shader with `PolygonMode::Line`, had existed unselected by anything in the workspace.
///
/// All six pairs are compared, not just each against Lit: two chips that both "work" by producing
/// the same picture are still one broken chip.
#[test]
fn every_shading_mode_draws_a_different_picture() {
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available()) {
        return;
    }
    if pollster::block_on(Renderer::headless_adapter_is_software()) {
        return;
    }

    const NAMES: [&str; 4] = ["Lit", "Normals", "Albedo", "Wire"];
    let shots: Vec<Vec<u8>> = (0u32..4).map(|m| render_with_shading(false, m).0).collect();
    let total = shots[0].len();

    for a in 0..4 {
        for b in (a + 1)..4 {
            let differing = target_difference(&shots[a], &shots[b]);
            assert!(
                differing > total / 100,
                "{} and {} render the same picture ({differing} of {total} bytes differ) — one of \
                 those two toolbar chips does nothing",
                NAMES[a],
                NAMES[b],
            );
        }
    }
}

/// Wire draws edges, so the middle of a face is empty.
///
/// The pairwise test above only says the four pictures differ; this says the fourth one is a
/// *wireframe*. The centre of the cube sits on a face, and under `PolygonMode::Line` that face is
/// not filled — so the centre reads as background, while under Lit it reads as the cube.
#[test]
fn the_wire_mode_leaves_the_middle_of_a_face_empty() {
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available()) {
        return;
    }
    if pollster::block_on(Renderer::headless_adapter_is_software()) {
        return;
    }

    let lit = render_with_shading(false, 0).0;
    let wire = render_with_shading(false, 3).0;

    // The top-left corner is empty in every mode: that is the pass's clear colour.
    let bg = mean_rgb(&lit, 0, 0, 8);
    let dist = |c: (f32, f32, f32)| {
        ((c.0 - bg.0).powi(2) + (c.1 - bg.1).powi(2) + (c.2 - bg.2).powi(2)).sqrt()
    };

    let centre = (W as usize / 2 - 8, H as usize / 2 - 8);
    let lit_centre = dist(mean_rgb(&lit, centre.0, centre.1, 16));
    let wire_centre = dist(mean_rgb(&wire, centre.0, centre.1, 16));

    assert!(
        lit_centre > 20.0,
        "the filled render has nothing at the centre of the frame ({lit_centre:.1} from the \
         background) — the fixture stopped putting a cube there and this test measures nothing"
    );
    assert!(
        wire_centre < lit_centre / 2.0,
        "the centre of the face is as solid in Wire as in Lit (Wire {wire_centre:.1} vs Lit \
         {lit_centre:.1} from the background) — the wireframe pipeline is not being selected"
    );
}

/// **A decal placed in the editor is visible in the editor.**
///
/// It was not. A decal blends into the deferred G-buffer's albedo target, and the editor draws
/// forward and fills no G-buffer, so the decal pass had nothing to read and nothing to write into:
/// the author saw an empty floor and the shipped game showed the splatter. `render_parity.rs`
/// recorded that as "real and unfixed". It was fixed with a forward decal pass; since 2026-11-22 the
/// editor's viewport draws through the engine's own deferred path, decals included, and this is the
/// measurement that says they arrive.
#[test]
fn a_decal_is_visible_in_the_editor_viewport() {
    let _gpu = gpu_lock();
    let (Some(with), Some(without)) = (render_decal_frame(true), render_decal_frame(false)) else {
        return;
    };

    let changed = with
        .as_chunks::<4>()
        .0
        .iter()
        .zip(without.as_chunks::<4>().0.iter())
        .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 8))
        .count();

    assert!(
        changed >= 100,
        "placing a decal changed {changed} of {} pixels in the editor's own pipeline — it is \
         still only visible once the game runs",
        (W * H) as usize
    );
}

/// The editor's pipeline over a floor, with or without a decal projected onto it.
fn render_decal_frame(with_decal: bool) -> Option<Vec<u8>> {
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return None;
    }

    pollster::block_on(async {
        let mut renderer = shared_device_renderer(W, H).await;
        let mut asset_manager = AssetManager::new();
        let mut world = World::new();
        let tex = asset_manager.create_white_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
        );

        // A wide floor, so the projector has a surface under it.
        let floor = world.spawn();
        world.add_component(
            floor,
            Transform::new(Vec3::new(0.0, -1.2, 0.0)).with_scale(Vec3::new(20.0, 0.2, 20.0)),
        );
        world.add_component(floor, GlobalTransform::default());
        world.add_component(floor, AssetManager::create_cube(&renderer.device));
        world.add_component(
            floor,
            Material::new(tex.clone()).with_pbr(Vec4::new(0.8, 0.8, 0.8, 1.0), 0.9, 0.0),
        );
        world.add_component(floor, MeshRenderer::new());

        if with_decal {
            let d = world.spawn();
            world.add_component(
                d,
                Transform::new(Vec3::new(0.0, -1.1, 0.0)).with_scale(Vec3::splat(3.0)),
            );
            world.add_component(d, GlobalTransform::default());
            world.add_component(
                d,
                gizmo::renderer::components::Decal::new(tex.clone(), Vec4::new(1.0, 0.0, 0.0, 1.0)),
            );
        }

        let cam = world.spawn();
        world.add_component(
            cam,
            Transform::new(Vec3::new(-5.0, 2.0, 0.0)).with_rotation(
                gizmo::renderer::components::Camera::rotation_from(0.0, -0.35),
            ),
        );
        world.add_component(cam, GlobalTransform::default());
        world.add_component(
            cam,
            gizmo::renderer::components::Camera::new(
                std::f32::consts::FRAC_PI_4,
                0.1,
                1000.0,
                true,
            ),
        );
        world.spawn_bundle(gizmo::prelude::DirectionalLightBundle::default());

        let state = StudioState {
            current_fps: 60.0,
            actual_dt: 1.0 / 60.0,
            editor_camera: cam,
            game_camera: Entity::new(4242, 0),
            do_raycast: false,
            play: gizmo::systems::PlayLoop::new(),
            asset_watcher: None,
            gc_timer: 0.0,
            autosave_timer: 0.0,
            visible_entity_count: 0,
            draw_call_count: 0,
            session: None,
            game: None,
        };

        let format = renderer.config.format;
        let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("studio-decal-target"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: renderer.output_view_formats(),
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        execute_render_pipeline(&mut world, &state, &mut encoder, &view, &mut renderer, 0.0);

        let staging = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("studio-decal-readback"),
            size: u64::from(W * H * BPP),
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
                    bytes_per_row: Some(W * BPP),
                    rows_per_image: Some(H),
                },
            },
            wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
        renderer.queue.submit(std::iter::once(encoder.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = renderer.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv().expect("readback channel").expect("readback");
        let pixels = slice
            .get_mapped_range()
            .expect("a just-mapped buffer's full range is always valid")
            .to_vec();
        staging.unmap();
        Some(pixels)
    })
}

/// The editor draws water with the water pipeline, not as flat colour.
///
/// This viewport shaded water as ordinary PBR until 2026-08-24 — by accident, because
/// `route(MaterialType::Water)` returned exactly `route(Pbr)`'s answer, so nothing here had to
/// know what water was. Wiring the game path changed the answer, and that made this loop's silence
/// dangerous rather than merely different: water's instance flag became `1.0`, which `shader.wgsl`
/// reads as "skip the lights and return the albedo", so leaving the opaque pass to draw it would
/// have turned the editor's ocean into a flat rectangle.
///
/// The assertion that actually separates the two is **time**, not brightness. A frame that merely
/// "changed" proves nothing here — flat-unlit is not PBR either, so it changes too, and measured
/// on the wrong statistic the failing state passes: with the water pass removed, the frame's
/// brightness σ was 8.99 against 11.62 wired, because post-processing and the editor grid put
/// variation in both. Displacement is the one thing only `water.wgsl` does, and it is driven by
/// elapsed time — so the same scene rendered two seconds apart must differ, and does not when the
/// pass is gone.
#[test]
fn the_editor_draws_water_with_the_water_pipeline() {
    let _gpu = gpu_lock();
    let (Some(water_t0), Some(pbr_t0)) = (
        render_water_frame(true, 0.0),
        render_water_frame(false, 0.0),
    ) else {
        return;
    };
    let (Some(water_t2), Some(pbr_t2)) = (
        render_water_frame(true, 2.0),
        render_water_frame(false, 2.0),
    ) else {
        return;
    };
    let total = (W * H) as usize;

    // Measured 11 474/16 384.
    let routed = differing_pixels(&water_t0, &pbr_t0);
    assert!(
        routed >= 4000,
        "the same surface as water and as PBR differs in {routed} of {total} pixels (measured \
         11 474) — this viewport is shading water through `shader.wgsl` again"
    );

    // The control for the assertion below: elapsed time must move NOTHING in this scene by
    // itself. If it does, the water comparison is measuring the clock rather than the waves.
    let pbr_drift = differing_pixels(&pbr_t0, &pbr_t2);
    assert_eq!(
        pbr_drift, 0,
        "two seconds moved {pbr_drift} pixels of a scene with no water in it — something other \
         than the displacement reads the clock, so the next assertion proves nothing"
    );

    // Measured 4 633/16 384, and exactly 0 with the water pass removed.
    let moved = differing_pixels(&water_t0, &water_t2);
    assert!(
        moved >= 1500,
        "two seconds of elapsed time moved {moved} of {total} pixels of the editor's water \
         (measured 4 633) — the surface is not being displaced, so it is not the water pipeline \
         drawing it"
    );
}

/// Pixels whose R, G or B differ by more than 8 between two RGBA8 frames.
fn differing_pixels(a: &[u8], b: &[u8]) -> usize {
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0.iter())
        .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 8))
        .count()
}

/// The editor's pipeline over a tessellated plane, shaded as water or as PBR, at a given elapsed
/// time.
///
/// The plane is subdivided because the displacement is per vertex; on the four-vertex
/// `create_plane` the whole surface is a quad with four moving corners. Both materials carry the
/// same albedo, roughness and metallic, so the pipeline is the only difference.
fn render_water_frame(water: bool, elapsed: f32) -> Option<Vec<u8>> {
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return None;
    }

    pollster::block_on(async {
        let mut renderer = shared_device_renderer(W, H).await;
        let mut asset_manager = AssetManager::new();
        let mut world = World::new();
        let tex = asset_manager.create_white_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
        );

        // The clock the shader reads. `execute_render_pipeline`'s last parameter is
        // `_light_time` and genuinely unused — elapsed time comes from this resource — and it is
        // advanced in whole `Time::update` steps because `max_dt` caps a single one at 50 ms, so
        // asking for two seconds in one call would silently give 0.05.
        let mut time = gizmo::core::time::Time::new();
        while (time.elapsed() as f32) < elapsed {
            time.update(0.05);
        }
        world.insert_resource(time);

        let albedo = Vec4::new(0.10, 0.35, 0.50, 1.0);
        let surface = world.spawn();
        world.add_component(surface, Transform::new(Vec3::ZERO));
        world.add_component(surface, GlobalTransform::default());
        world.add_component(
            surface,
            AssetManager::create_plane_subdivided(&renderer.device, 60.0, 48),
        );
        world.add_component(
            surface,
            if water {
                Material::new(tex.clone()).with_water(albedo)
            } else {
                // The numbers `with_water` sets, written out.
                Material::new(tex.clone()).with_pbr(albedo, 0.05, 0.0)
            },
        );
        world.add_component(surface, MeshRenderer::new());

        let cam = world.spawn();
        world.add_component(
            cam,
            Transform::new(Vec3::new(0.0, 3.0, 16.0)).with_rotation(
                gizmo::renderer::components::Camera::rotation_from(
                    -std::f32::consts::FRAC_PI_2,
                    -0.22,
                ),
            ),
        );
        world.add_component(cam, GlobalTransform::default());
        world.add_component(
            cam,
            gizmo::renderer::components::Camera::new(
                std::f32::consts::FRAC_PI_4,
                0.1,
                1000.0,
                true,
            ),
        );
        world.spawn_bundle(gizmo::prelude::DirectionalLightBundle::default());

        let state = StudioState {
            current_fps: 60.0,
            actual_dt: 1.0 / 60.0,
            editor_camera: cam,
            game_camera: Entity::new(4242, 0),
            do_raycast: false,
            play: gizmo::systems::PlayLoop::new(),
            asset_watcher: None,
            gc_timer: 0.0,
            autosave_timer: 0.0,
            visible_entity_count: 0,
            draw_call_count: 0,
            session: None,
            game: None,
        };

        let format = renderer.config.format;
        let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("studio-water-target"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: renderer.output_view_formats(),
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        execute_render_pipeline(
            &mut world,
            &state,
            &mut encoder,
            &view,
            &mut renderer,
            elapsed,
        );

        let staging = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("studio-water-readback"),
            size: u64::from(W * H * BPP),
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
                    bytes_per_row: Some(W * BPP),
                    rows_per_image: Some(H),
                },
            },
            wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
        renderer.queue.submit(std::iter::once(encoder.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = renderer.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv().expect("readback channel").expect("readback");
        let pixels = slice
            .get_mapped_range()
            .expect("a just-mapped buffer's full range is always valid")
            .to_vec();
        staging.unmap();
        Some(pixels)
    })
}

/// A cut-out material cuts in the editor viewport, not only in the game.
///
/// `Material::alpha_cutoff` says where a surface simply *is not* — foliage on a quad, a pierced
/// fence — and its contract is that the discard happens per texel while the draw stays in the
/// opaque pass. The game path has honoured it since 2026-08-22. This viewport never learnt it:
/// `render_parity`'s capability inventory reported `alpha_cutoff` as **game-path-only** and that
/// assertion has been the workspace's one standing red ever since.
///
/// The fixture makes the answer binary rather than a matter of degree. The texture is white, so
/// the shader's `final_alpha` is just the albedo's alpha; with alpha 0.3 and a cutoff of 0.5 every
/// texel is under the threshold, so a viewport that honours the cutoff draws **nothing** and one
/// that ignores it draws the whole quad at 30 % opacity.
#[test]
fn a_cut_out_material_cuts_in_the_editor_viewport() {
    let _gpu = gpu_lock();
    let (Some(faded), Some(cut), Some(empty)) = (
        render_cutout_frame(Some(0.0)),
        render_cutout_frame(Some(0.5)),
        render_cutout_frame(None),
    ) else {
        return;
    };

    // The quad is there to begin with — otherwise "it vanished" proves nothing.
    let drawn = differing_pixels(&empty, &faded);
    assert!(
        drawn >= 500,
        "a 30 %-opaque quad changed {drawn} of {} pixels against an empty scene — the fixture is \
         not drawing it",
        (W * H) as usize
    );

    let leftover = differing_pixels(&empty, &cut);
    assert_eq!(
        leftover, 0,
        "a material with `alpha_cutoff = 0.5` and alpha 0.3 left {leftover} pixels in the editor \
         viewport — every texel is under the threshold, so all of them should have been \
         discarded. This viewport is ignoring `alpha_cutoff`, which is what `render_parity`'s \
         inventory has been reporting.",
    );
}

/// **An entity made from asset handles is drawn in the editor viewport.** `MeshBundle` — the engine's
/// documented way to spawn a mesh — puts a `Handle<Mesh>` and a `Handle<Material>` on the entity,
/// with the mesh and the material in `Assets`; the game's draw has always looked them up there. The
/// viewport's own loop asked for `Mesh` and `Material` components only, so a bundle's cube was in the
/// game and not in the editor at all. The same cube made from components is the reference: the two
/// frames must be the same picture.
#[test]
fn an_entity_made_from_asset_handles_is_drawn_in_the_editor_viewport() {
    use gizmo::core::asset::Assets;
    let _gpu = gpu_lock();
    let red = |tex: &std::sync::Arc<wgpu::BindGroup>| {
        Material::new(tex.clone()).with_pbr(Vec4::new(0.9, 0.1, 0.1, 1.0), 0.5, 0.0)
    };
    let (Some(empty), Some(components), Some(handles)) = (
        render_one_light_frame(|_, _, _| {}),
        render_one_light_frame(|world, renderer, tex| {
            let e = world.spawn();
            world.add_component(e, Transform::new(Vec3::ZERO));
            world.add_component(e, GlobalTransform::default());
            world.add_component(e, AssetManager::create_cube(&renderer.device));
            world.add_component(e, red(tex));
            world.add_component(e, MeshRenderer::new());
        }),
        render_one_light_frame(|world, renderer, tex| {
            let mut meshes = Assets::<Mesh>::new();
            let mut materials = Assets::<Material>::new();
            let bundle = gizmo::prelude::MeshBundle::new(
                meshes.add(AssetManager::create_cube(&renderer.device)),
                materials.add(red(tex)),
            );
            world.insert_resource(meshes);
            world.insert_resource(materials);
            world.spawn_bundle(bundle);
        }),
    ) else {
        return;
    };
    let drawn = differing_pixels(&empty, &components);
    assert!(
        drawn >= 500,
        "the reference cube changed only {drawn} pixels — the fixture draws nothing"
    );
    let missing = differing_pixels(&components, &handles);
    assert_eq!(
        missing, 0,
        "the cube made from asset handles differs from the same cube made from components in {missing} \
         of {drawn} pixels — the viewport is not drawing `Handle<Mesh>` + `Handle<Material>` entities"
    );
}

/// **Glass in the editor is glass.** The viewport has its own draw loop, and a loop that did not know
/// about the copy of the frame would draw a clear pane as a white wall or as nothing.
#[test]
fn glass_shows_what_is_behind_it_in_the_editor_viewport() {
    let _gpu = gpu_lock();
    let (Some(solid), Some(clear), Some(cyan)) = (
        render_pane_frame(|m| m, |_, _| {}),
        render_pane_frame(|m| m.with_transmission(1.0), |_, _| {}),
        render_pane_frame(
            |m| {
                m.with_transmission(1.0)
                    .with_pbr(Vec4::new(0.0, 1.0, 1.0, 1.0), 0.0, 0.0)
            },
            |_, _| {},
        ),
    ) else {
        return;
    };
    let red_at_centre = |frame: &[u8]| {
        let p = &frame[((H as usize / 2) * W as usize + W as usize / 2) * BPP as usize..][..3];
        i32::from(p[0]) - i32::from(p[1])
    };
    let (solid, clear, cyan) = (
        red_at_centre(&solid),
        red_at_centre(&clear),
        red_at_centre(&cyan),
    );
    eprintln!("red at the centre: solid {solid}, clear {clear}, cyan {cyan}");
    // Black only because the viewport honours `Renderer::sky` and `Renderer::fog`, which it ignored
    // until this test.
    assert!(solid < 10, "an opaque pane hides the cube: {solid}");
    assert!(clear > 100, "clear glass shows it: {clear}");
    assert!(cyan < 10, "a cyan pane stops red: {cyan}");
}

/// **A LOD crossfade dissolves in the viewport too.** The pane is one level with its far edge at the
/// camera's distance, so it is halfway through fading out, and the red cube shows through half of it.
#[test]
fn a_lod_crossfade_dissolves_in_the_editor_viewport() {
    use gizmo::renderer::components::{LodGroup, LodLevel};
    let _gpu = gpu_lock();
    let red = |frame: &[u8]| {
        let mut sum = 0i32;
        for y in 56..72usize {
            for x in 56..72usize {
                let p = &frame[(y * W as usize + x) * BPP as usize..][..3];
                sum += i32::from(p[0]) - i32::from(p[1]);
            }
        }
        sum / 256
    };
    let (Some(solid), Some(clear), Some(fading)) = (
        render_pane_frame(|m| m, |_, _| {}),
        render_pane_frame(|m| m.with_transmission(1.0), |_, _| {}),
        render_pane_frame(
            |m| m,
            |world, pane| {
                let mesh = world
                    .get::<gizmo::renderer::components::Mesh>(pane)
                    .expect("the pane has a mesh")
                    .clone();
                world.add_component(
                    pane,
                    LodGroup::new(vec![LodLevel::new(mesh, 6.0)]).with_crossfade(4.0),
                );
            },
        ),
    ) else {
        return;
    };
    let (solid, clear, fading) = (red(&solid), red(&clear), red(&fading));
    eprintln!("red through the pane: solid {solid}, clear {clear}, halfway out {fading}");
    assert!(
        solid < 10 && fading > solid + 30 && fading < clear - 30,
        "solid {solid}, clear {clear}, halfway out {fading}"
    );
}

/// **A wireframe asked for per entity shows in the viewport**, in its own colour, as it does in the game.
#[test]
fn an_entitys_wireframe_shows_in_the_editor_viewport() {
    use gizmo::renderer::components::{Wireframe, WireframeColor};
    let _gpu = gpu_lock();
    let green = |frame: &[u8]| {
        frame
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| {
                i32::from(p[1]) > i32::from(p[0]) + 60 && i32::from(p[1]) > i32::from(p[2]) + 60
            })
            .count()
    };
    let (Some(plain), Some(lined)) = (
        render_pane_frame(|m| m, |_, _| {}),
        render_pane_frame(
            |m| m,
            |world, pane| {
                world.add_component(pane, Wireframe);
                world.add_component(pane, WireframeColor([0.0, 1.0, 0.0]));
            },
        ),
    ) else {
        return;
    };
    let (plain, lined) = (green(&plain), green(&lined));
    assert_eq!(plain, 0);
    assert!(lined > 50, "the pane's diagonal is green: {lined} pixels");
}

/// **An environment map stands behind the scene in the viewport too**, seen here through clear glass, in
/// a corner the cube does not reach.
#[test]
fn an_environment_map_shows_in_the_editor_viewport() {
    use gizmo::renderer::environment::EnvironmentMap;
    let _gpu = gpu_lock();
    let green = |f: &[u8]| i32::from(f[(8 * W as usize + 8) * BPP as usize + 1]);
    let map =
        EnvironmentMap::from_equirectangular(vec![[0.0, 1.0, 0.0]; 16], 4, 4).with_resolution(16);
    let (Some(without), Some(with)) = (
        render_pane_frame(|m| m.with_transmission(1.0), |_, _| {}),
        render_pane_frame_with(|m| m.with_transmission(1.0), |_, _| {}, Some(map)),
    ) else {
        return;
    };
    let (without, with) = (green(&without), green(&with));
    eprintln!("green in the corner: {without} without, {with} with");
    assert!(with > without + 60, "{without} without, {with} with");
}

/// The editor's pipeline over a red cube with a pane between it and the camera. `tag` gets the pane.
fn render_pane_frame(
    pane: fn(Material) -> Material,
    tag: fn(&mut World, Entity),
) -> Option<Vec<u8>> {
    render_pane_frame_with(pane, tag, None)
}

fn render_pane_frame_with(
    pane: fn(Material) -> Material,
    tag: fn(&mut World, Entity),
    environment: Option<gizmo::renderer::environment::EnvironmentMap>,
) -> Option<Vec<u8>> {
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return None;
    }
    pollster::block_on(async {
        let mut renderer = shared_device_renderer(W, H).await;
        renderer.taa = None;
        // No light, a black sky and no fog, so that all the red there is came through the pane.
        renderer.sky = Some(gizmo::renderer::frame_uniforms::Sky::uniform([
            0.0, 0.0, 0.0,
        ]));
        renderer.fog = Some(gizmo::renderer::frame_uniforms::Fog::new(
            [0.0, 0.0, 0.0],
            0.0,
        ));
        renderer.set_environment_map(environment);
        let mut asset_manager = AssetManager::new();
        let mut world = World::new();
        let tex = asset_manager.create_white_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
        );
        let cube = world.spawn();
        world.add_component(cube, Transform::new(Vec3::new(0.0, 0.0, -3.0)));
        world.add_component(cube, GlobalTransform::default());
        world.add_component(cube, AssetManager::create_cube(&renderer.device));
        world.add_component(
            cube,
            Material::new(tex.clone()).with_unlit(Vec4::new(3.0, 0.0, 0.0, 1.0)),
        );
        world.add_component(cube, MeshRenderer::new());
        let plane = world.spawn();
        world.add_component(
            plane,
            Transform::new(Vec3::ZERO).with_scale(Vec3::new(6.0, 6.0, 0.02)),
        );
        world.add_component(plane, GlobalTransform::default());
        world.add_component(plane, AssetManager::create_cube(&renderer.device));
        world.add_component(
            plane,
            pane(Material::new(tex).with_pbr(Vec4::ONE, 0.0, 0.0)),
        );
        world.add_component(plane, MeshRenderer::new());
        tag(&mut world, plane);

        let cam = world.spawn();
        world.add_component(cam, Transform::new(Vec3::new(0.0, 0.0, 6.0)));
        world.add_component(cam, GlobalTransform::default());
        world.add_component(
            cam,
            gizmo::renderer::components::Camera::new(
                std::f32::consts::FRAC_PI_4,
                0.1,
                1000.0,
                true,
            ),
        );
        let state = StudioState {
            current_fps: 60.0,
            actual_dt: 1.0 / 60.0,
            editor_camera: cam,
            game_camera: Entity::new(4242, 0),
            do_raycast: false,
            play: gizmo::systems::PlayLoop::new(),
            asset_watcher: None,
            gc_timer: 0.0,
            autosave_timer: 0.0,
            visible_entity_count: 0,
            draw_call_count: 0,
            session: None,
            game: None,
        };
        let format = renderer.config.format;
        let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("studio-glass-target"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: renderer.output_view_formats(),
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        execute_render_pipeline(&mut world, &state, &mut encoder, &view, &mut renderer, 0.0);
        let staging = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("studio-glass-readback"),
            size: u64::from(W * H * BPP),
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
                    bytes_per_row: Some(W * BPP),
                    rows_per_image: Some(H),
                },
            },
            wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
        renderer.queue.submit(std::iter::once(encoder.finish()));
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = renderer.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv().expect("readback channel").expect("readback");
        let pixels = slice
            .get_mapped_range()
            .expect("a just-mapped buffer's full range is always valid")
            .to_vec();
        staging.unmap();
        Some(pixels)
    })
}

/// The editor's pipeline over one quad, with a given cut-out threshold.
///
/// `None` spawns no quad at all — the reference the other two are measured against.
fn render_cutout_frame(cutoff: Option<f32>) -> Option<Vec<u8>> {
    render_one_light_frame(|world, renderer, tex| {
        if let Some(cutoff) = cutoff {
            let e = world.spawn();
            world.add_component(
                e,
                Transform::new(Vec3::ZERO).with_scale(Vec3::new(2.0, 2.0, 0.2)),
            );
            world.add_component(e, GlobalTransform::default());
            world.add_component(e, AssetManager::create_cube(&renderer.device));
            world.add_component(
                e,
                Material::new(tex.clone())
                    // Alpha 0.3 and a 0.5 cutoff: every texel under the threshold.
                    .with_pbr(Vec4::new(0.9, 0.2, 0.2, 0.3), 0.5, 0.0)
                    .with_alpha_cutoff(cutoff),
            );
            world.add_component(e, MeshRenderer::new());
        }
    })
}

/// The editor's pipeline over what `spawn` puts in front of a camera at z = 6 looking down −z, lit by
/// one sun, in a white texture's bind group handed to it.
fn render_one_light_frame(
    spawn: impl FnOnce(&mut World, &Renderer, &std::sync::Arc<wgpu::BindGroup>),
) -> Option<Vec<u8>> {
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return None;
    }

    pollster::block_on(async {
        let mut renderer = shared_device_renderer(W, H).await;
        let mut asset_manager = AssetManager::new();
        let mut world = World::new();
        let tex = asset_manager.create_white_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
        );

        spawn(&mut world, &renderer, &tex);

        let cam = world.spawn();
        world.add_component(cam, Transform::new(Vec3::new(0.0, 0.0, 6.0)));
        world.add_component(cam, GlobalTransform::default());
        world.add_component(
            cam,
            gizmo::renderer::components::Camera::new(
                std::f32::consts::FRAC_PI_4,
                0.1,
                1000.0,
                true,
            ),
        );
        world.spawn_bundle(gizmo::prelude::DirectionalLightBundle::default());

        let state = StudioState {
            current_fps: 60.0,
            actual_dt: 1.0 / 60.0,
            editor_camera: cam,
            game_camera: Entity::new(4242, 0),
            do_raycast: false,
            play: gizmo::systems::PlayLoop::new(),
            asset_watcher: None,
            gc_timer: 0.0,
            autosave_timer: 0.0,
            visible_entity_count: 0,
            draw_call_count: 0,
            session: None,
            game: None,
        };

        let format = renderer.config.format;
        let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("studio-cutout-target"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: renderer.output_view_formats(),
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        execute_render_pipeline(&mut world, &state, &mut encoder, &view, &mut renderer, 0.0);

        let staging = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("studio-cutout-readback"),
            size: u64::from(W * H * BPP),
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
                    bytes_per_row: Some(W * BPP),
                    rows_per_image: Some(H),
                },
            },
            wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
        renderer.queue.submit(std::iter::once(encoder.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = renderer.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv().expect("readback channel").expect("readback");
        let pixels = slice
            .get_mapped_range()
            .expect("a just-mapped buffer's full range is always valid")
            .to_vec();
        staging.unmap();
        Some(pixels)
    })
}

/// **The editor captures reflection probes too, without its furniture.** A closed room: the wall
/// behind the camera is magenta, a mirror stands in front of the camera, a probe sits between them.
/// Just inside the magenta wall, covering it, is a green slab marked `EditorOnly` — editor
/// furniture, behind the camera, so the viewport can only ever show it through a reflection.
///
/// The mirror must show magenta. Sky would mean the studio never captured the probe (it read the
/// procedural sky before 2026-11-01); green would mean the capture drew the editor's furniture
/// into the probe.
#[test]
#[ignore = "requires a GPU adapter"]
fn the_editor_viewport_reflects_a_probe_captured_without_furniture() {
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return;
    }
    let pixels = pollster::block_on(async {
        let mut renderer = shared_device_renderer(W, H).await;
        renderer.taa = None;
        renderer.ssgi = None;
        renderer.ssr = None;
        // No bloom: since the mip-chain bloom (6bdeb1e1, 2026-11-20) the point light's highlight in the
        // mirror spreads over the whole mirror and whitens the colour this reads — 0.96 with it on.
        renderer.bloom_intensity = 0.0;
        let mut assets = AssetManager::new();
        let mut world = World::new();
        let tex = assets.create_white_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
        );
        let slab = |world: &mut World,
                    pos: Vec3,
                    scale: Vec3,
                    colour: Vec4,
                    roughness: f32,
                    metallic: f32| {
            let e = world.spawn();
            world.add_component(e, Transform::new(pos).with_scale(scale));
            world.add_component(e, GlobalTransform::default());
            world.add_component(e, AssetManager::create_cube(&renderer.device));
            world.add_component(
                e,
                Material::new(tex.clone()).with_pbr(colour, roughness, metallic),
            );
            world.add_component(e, MeshRenderer::new());
            e
        };
        // `create_cube` spans −1..1: scales are half-extents. A closed 10 m room.
        let grey = Vec4::new(0.5, 0.5, 0.5, 1.0);
        for (pos, scale) in [
            (Vec3::new(5.0, 0.0, 0.0), Vec3::new(0.2, 5.2, 5.2)),
            (Vec3::new(-5.0, 0.0, 0.0), Vec3::new(0.2, 5.2, 5.2)),
            (Vec3::new(0.0, 5.0, 0.0), Vec3::new(5.2, 0.2, 5.2)),
            (Vec3::new(0.0, -5.0, 0.0), Vec3::new(5.2, 0.2, 5.2)),
            (Vec3::new(0.0, 0.0, -5.0), Vec3::new(5.2, 5.2, 0.2)),
        ] {
            slab(&mut world, pos, scale, grey, 0.9, 0.0);
        }
        slab(
            &mut world,
            Vec3::new(0.0, 0.0, 5.0),
            Vec3::new(5.2, 5.2, 0.2),
            Vec4::new(0.9, 0.05, 0.9, 1.0),
            0.9,
            0.0,
        );
        let furniture = slab(
            &mut world,
            Vec3::new(0.0, 0.0, 4.6),
            Vec3::new(4.8, 4.8, 0.1),
            Vec4::new(0.05, 0.9, 0.05, 1.0),
            0.9,
            0.0,
        );
        world.add_component(furniture, gizmo::core::component::EditorOnly);
        slab(
            &mut world,
            Vec3::new(0.0, 0.0, -2.0),
            Vec3::splat(0.8),
            Vec4::new(0.95, 0.95, 0.95, 1.0),
            0.05,
            1.0,
        );
        world.spawn_bundle(gizmo::bundles::PointLightBundle {
            position: Vec3::ZERO,
            color: Vec3::ONE,
            intensity: 60.0,
            radius: 30.0,
            casts_shadows: false,
        });
        world.spawn_bundle((
            Transform::new(Vec3::ZERO),
            GlobalTransform::default(),
            gizmo::renderer::components::ReflectionProbe::new(),
        ));
        let cam = world.spawn();
        world.add_component(cam, Transform::new(Vec3::new(0.0, 0.0, 2.0)));
        world.add_component(cam, GlobalTransform::default());
        world.add_component(
            cam,
            gizmo::renderer::components::Camera::new(
                std::f32::consts::FRAC_PI_4,
                0.1,
                1000.0,
                true,
            ),
        );
        let state = StudioState {
            current_fps: 60.0,
            actual_dt: 1.0 / 60.0,
            editor_camera: cam,
            game_camera: Entity::new(4242, 0),
            do_raycast: false,
            play: gizmo::systems::PlayLoop::new(),
            asset_watcher: None,
            gc_timer: 0.0,
            autosave_timer: 0.0,
            visible_entity_count: 0,
            draw_call_count: 0,
            session: None,
            game: None,
        };
        let format = renderer.config.format;
        let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("studio-probe-target"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: renderer.output_view_formats(),
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        execute_render_pipeline(&mut world, &state, &mut encoder, &view, &mut renderer, 0.0);
        let staging = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("studio-probe-readback"),
            size: u64::from(W * H * BPP),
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
                    bytes_per_row: Some(W * BPP),
                    rows_per_image: Some(H),
                },
            },
            wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
        renderer.queue.submit(std::iter::once(encoder.finish()));
        let slice = staging.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = renderer.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        let mut px = slice.get_mapped_range().expect("mapped").to_vec();
        if matches!(format.remove_srgb_suffix(), wgpu::TextureFormat::Bgra8Unorm) {
            for p in px.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
        }
        px
    });
    // The mirror's face, minus its middle (the point light's highlight), as mean magenta excess,
    // (r + b)/2 − g: positive for the magenta wall, negative for the green furniture. The editor
    // exposes and blooms more than the game path, so the wall comes out a pale pink — a margin, not
    // a hue threshold. Measured: 15.33; −14.12 with the furniture captured (the `EditorOnly` skip
    // removed); 1.63 with the studio never capturing. With the bloom off (2026-12-06, the studio now
    // draws through the game path): 113.74, and −113.41 with the furniture captured.
    let (mut magenta, mut n) = (0.0f64, 0.0f64);
    for y in 42..86usize {
        for x in 42..86usize {
            if (54..74).contains(&x) && (54..74).contains(&y) {
                continue;
            }
            let p = &pixels[(y * W as usize + x) * 4..][..3];
            magenta += (p[0] as f64 + p[2] as f64) / 2.0 - p[1] as f64;
            n += 1.0;
        }
    }
    let magenta = magenta / n;
    assert!(
        magenta > 8.0,
        "the editor's mirror has magenta excess {magenta:.2} — negative is the furniture captured \
         into the probe, near zero is the probe never captured",
    );
}

/// The editor viewport blends by `Material::blend_mode`, as the game does
/// (`each_blend_mode_combines_with_what_is_behind_it` in `gizmo`). Its transparent loop used to bind
/// one pipeline for every transparent batch — alpha blending, the lit shader, unlit draws included —
/// so an additive glow authored in the editor showed as a grey alpha panel there and as a glow in
/// the build. A half-transparent unlit grey panel over an unlit blue-grey wall: additive must
/// brighten every channel past the wall, multiply darken every one below it.
#[test]
fn the_editor_blends_by_the_materials_blend_mode() {
    use gizmo::renderer::components::BlendMode;
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return;
    }
    let (Some(wall), Some(add), Some(mul)) = (
        blend_scene(None),
        blend_scene(Some(BlendMode::Additive)),
        blend_scene(Some(BlendMode::Multiply)),
    ) else {
        return;
    };
    let centre = |px: &[u8]| mean_rgb(px, 120, 120, 16);
    let (w, a, m) = (centre(&wall), centre(&add), centre(&mul));
    for (name, wall, add, mul) in [
        ("first", w.0, a.0, m.0),
        ("second", w.1, a.1, m.1),
        ("third", w.2, a.2, m.2),
    ] {
        assert!(
            add > wall + 5.0,
            "additive brightens the {name} channel: {add:.1} over {wall:.1} ({a:?} vs {w:?})"
        );
        assert!(
            mul < wall - 20.0,
            "multiply darkens the {name} channel: {mul:.1} over {wall:.1} ({m:?} vs {w:?})"
        );
    }
}

/// An unlit wall and, unless `mode` is `None`, an unlit half-transparent panel in front of it
/// blending by `mode`, seen head on through the editor camera.
fn blend_scene(mode: Option<gizmo::renderer::components::BlendMode>) -> Option<Vec<u8>> {
    const S: u32 = 256;
    Some(pollster::block_on(async {
        let mut renderer = shared_device_renderer(S, S).await;
        let mut am = AssetManager::new();
        let mut world = World::new();
        let tex = am.create_white_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
        );
        let wall = world.spawn();
        world.add_component(
            wall,
            Transform::new(Vec3::new(0.0, 0.0, -6.0)).with_scale(Vec3::new(20.0, 20.0, 0.1)),
        );
        world.add_component(wall, AssetManager::create_cube(&renderer.device));
        world.add_component(
            wall,
            Material::new(tex.clone()).with_unlit(Vec4::new(0.2, 0.35, 0.6, 1.0)),
        );
        world.add_component(wall, MeshRenderer::new());
        if let Some(mode) = mode {
            let panel = world.spawn();
            world.add_component(
                panel,
                Transform::new(Vec3::new(0.0, 0.0, -3.0)).with_scale(Vec3::new(1.0, 1.0, 0.05)),
            );
            world.add_component(panel, AssetManager::create_cube(&renderer.device));
            world.add_component(
                panel,
                Material::new(tex)
                    .with_unlit(Vec4::new(0.5, 0.5, 0.5, 0.5))
                    .with_blend_mode(mode),
            );
            world.add_component(panel, MeshRenderer::new());
        }
        let cam = world.spawn();
        world.add_component(cam, Transform::new(Vec3::ZERO));
        world.add_component(
            cam,
            gizmo::renderer::components::Camera::new(
                std::f32::consts::FRAC_PI_4,
                0.1,
                1000.0,
                true,
            ),
        );
        let state = StudioState {
            current_fps: 60.0,
            actual_dt: 1.0 / 60.0,
            editor_camera: cam,
            game_camera: Entity::new(4242, 0),
            do_raycast: false,
            play: gizmo::systems::PlayLoop::new(),
            asset_watcher: None,
            gc_timer: 0.0,
            autosave_timer: 0.0,
            visible_entity_count: 0,
            draw_call_count: 0,
            session: None,
            game: None,
        };
        let format = renderer.config.format;
        let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("blend-mode-target"),
            size: wgpu::Extent3d {
                width: S,
                height: S,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: renderer.output_view_formats(),
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc = renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        execute_render_pipeline(&mut world, &state, &mut enc, &view, &mut renderer, 0.0);
        let staging = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(S * S * BPP),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        enc.copy_texture_to_buffer(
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
                    bytes_per_row: Some(S * BPP),
                    rows_per_image: Some(S),
                },
            },
            wgpu::Extent3d {
                width: S,
                height: S,
                depth_or_array_layers: 1,
            },
        );
        renderer.queue.submit(std::iter::once(enc.finish()));
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = renderer.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv().expect("channel").expect("map");
        let px = slice
            .get_mapped_range()
            .expect("a just-mapped buffer's full range is always valid")
            .to_vec();
        staging.unmap();
        px
    }))
}

/// One editor frame of a scene with GPU bodies turned on: a sun and the editor camera on −X looking
/// at the origin, with — when `with_body` — a massless GPU body (it does not fall) at the origin.
fn render_gpu_body_frame(with_body: bool) -> Option<Vec<u8>> {
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return None;
    }
    pollster::block_on(async {
        let mut renderer = shared_device_renderer(W, H).await;
        renderer.enable_gpu_physics();
        if renderer.gpu_physics.is_none() {
            eprintln!("skipping: this renderer has no GPU bodies");
            return None;
        }
        let mut world = World::new();
        if with_body {
            world.spawn_bundle((
                Transform::new(Vec3::ZERO),
                gizmo::physics::RigidBody::new(0.0, false),
                gizmo::physics::Collider::box_collider(Vec3::splat(1.0)),
            ));
        }
        let cam = world.spawn();
        world.add_component(
            cam,
            Transform::new(Vec3::new(-6.0, 0.0, 0.0))
                .with_rotation(gizmo::renderer::components::Camera::rotation_from(0.0, 0.0)),
        );
        world.add_component(cam, GlobalTransform::default());
        world.add_component(
            cam,
            gizmo::renderer::components::Camera::new(
                std::f32::consts::FRAC_PI_4,
                0.1,
                1000.0,
                true,
            ),
        );
        world.spawn_bundle(gizmo::prelude::DirectionalLightBundle::default());
        let state = StudioState {
            current_fps: 60.0,
            actual_dt: 1.0 / 60.0,
            editor_camera: cam,
            game_camera: Entity::new(4242, 0),
            do_raycast: false,
            play: gizmo::systems::PlayLoop::new(),
            asset_watcher: None,
            gc_timer: 0.0,
            autosave_timer: 0.0,
            visible_entity_count: 0,
            draw_call_count: 0,
            session: None,
            game: None,
        };

        let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("studio-gpu-body-target"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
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
        execute_render_pipeline(&mut world, &state, &mut encoder, &view, &mut renderer, 0.0);
        let staging = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("studio-gpu-body-readback"),
            size: u64::from(W * H * BPP),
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
                    bytes_per_row: Some(W * BPP),
                    rows_per_image: Some(H),
                },
            },
            wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
        renderer.queue.submit(std::iter::once(encoder.finish()));
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = renderer.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv().expect("readback channel").expect("readback");
        let pixels = slice
            .get_mapped_range()
            .expect("a just-mapped buffer's full range is always valid")
            .to_vec();
        staging.unmap();
        Some(pixels)
    })
}

/// **A GPU body is drawn in the editor's viewport.** The viewport drew GPU bodies from the count a
/// culling pass leaves — and ran none of its own, so in an editor that had drawn no other view the
/// count was nothing and no GPU body ever showed. The viewport culls against its own camera now, and
/// the game view against the game's.
#[test]
fn a_gpu_body_shows_in_the_editor_viewport() {
    let _gpu = gpu_lock();
    let Some(empty) = render_gpu_body_frame(false) else {
        return;
    };
    let Some(with_body) = render_gpu_body_frame(true) else {
        return;
    };
    let changed = empty
        .chunks(4)
        .zip(with_body.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        changed > 200,
        "a GPU body in front of the editor camera changed {changed} pixels of the viewport"
    );
}

/// Which material the cube in [`render_game_material_frame`] carries.
#[derive(Clone, Copy, PartialEq, Debug)]
enum GameMaterial {
    /// The engine's own PBR — the reference.
    Pbr,
    /// A surface returning `standard_surface(input)`: the engine's material through the hook.
    StandardSurface,
    /// A surface painting the engine's material red.
    RedSurface,
    /// A pipeline of the game's own, flat magenta.
    Custom,
    /// `MaterialType::CustomSurface` with nothing registered under the id.
    DanglingSurface,
    /// `MaterialType::Custom` with nothing registered under the id.
    DanglingCustom,
    /// No cube.
    None,
}

const STANDARD_SURFACE: &str = "#import gizmo::surface::{Surface, SurfaceInput}
#import gizmo::material::{standard_surface}
fn material_surface(input: SurfaceInput) -> Surface { return standard_surface(input); }";

const RED_SURFACE: &str = "#import gizmo::surface::{Surface, SurfaceInput}
#import gizmo::material::{standard_surface}
fn material_surface(input: SurfaceInput) -> Surface {
    var s = standard_surface(input);
    s.albedo = vec3<f32>(0.9, 0.05, 0.05);
    return s;
}";

/// Flat magenta, from the scene and instance groups alone.
const MAGENTA_PIPELINE: &str = "#import gizmo::common::{SceneUniforms}
@group(0) @binding(0) var<uniform> scene: SceneUniforms;
struct InstanceRaw {
    m0: vec4<f32>, m1: vec4<f32>, m2: vec4<f32>, m3: vec4<f32>,
    albedo_color: vec4<f32>, pbr: vec4<f32>, ambient: vec4<f32>, emissive: vec4<f32>, optics: vec4<f32>, texture: vec4<f32>, skin: vec4<f32>,
};
@group(#{INSTANCE_GROUP}) @binding(0) var<storage, read> instances: array<InstanceRaw>;
struct VIn { @location(0) position: vec3<f32> };
@vertex
fn vs_main(@builtin(instance_index) idx: u32, input: VIn) -> @builtin(position) vec4<f32> {
    let i = instances[idx];
    return scene.view_proj * mat4x4<f32>(i.m0, i.m1, i.m2, i.m3) * vec4<f32>(input.position, 1.0);
}
@fragment
fn fs_main() -> @location(0) vec4<f32> { return vec4<f32>(1.0, 0.0, 1.0, 1.0); }";

/// One editor frame of a turned cube with `material`, as [`render_scene`] draws one.
fn render_game_material_frame(material: GameMaterial) -> Option<Vec<u8>> {
    render_cube_frame(
        material,
        |m| m,
        gizmo::renderer::components::ShadowCasting::On,
    )
}

/// [`render_game_material_frame`], with the cube's material changed by `adjust` once it is built and
/// its casting `shadows`.
fn render_cube_frame(
    material: GameMaterial,
    adjust: impl FnOnce(Material) -> Material,
    shadows: gizmo::renderer::components::ShadowCasting,
) -> Option<Vec<u8>> {
    use gizmo::renderer::components::MaterialType;
    use gizmo::renderer::custom_material::{
        CustomMaterial, CustomPipelineOptions, MaterialId, SurfaceId,
    };
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return None;
    }
    pollster::block_on(async {
        let mut renderer = shared_device_renderer(W, H).await;
        let mut asset_manager = AssetManager::new();
        let mut world = World::new();
        let tex = asset_manager.create_white_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
        );
        let standard = renderer
            .add_surface_material("standard", STANDARD_SURFACE)
            .expect("composes");
        let red = renderer
            .add_surface_material("red", RED_SURFACE)
            .expect("composes");
        let magenta = CustomMaterial::from_wgsl(
            &renderer.device,
            &renderer.scene,
            "magenta",
            MAGENTA_PIPELINE,
            CustomPipelineOptions::default(),
        );
        let magenta = renderer.custom_materials.register(magenta);

        if material != GameMaterial::None {
            let cube = world.spawn();
            world.add_component(
                cube,
                Transform::new(Vec3::ZERO).with_rotation(gizmo::math::Quat::from_axis_angle(
                    Vec3::new(1.0, 1.0, 0.0).normalize(),
                    0.7,
                )),
            );
            world.add_component(cube, AssetManager::create_cube(&renderer.device));
            let mut mat = Material::new(tex).with_pbr(Vec4::new(0.8, 0.4, 0.2, 1.0), 0.6, 0.0);
            mat.material_type = match material {
                GameMaterial::Pbr => MaterialType::Pbr,
                GameMaterial::StandardSurface => MaterialType::CustomSurface(standard),
                GameMaterial::RedSurface => MaterialType::CustomSurface(red),
                GameMaterial::Custom => MaterialType::Custom(magenta),
                GameMaterial::DanglingSurface => MaterialType::CustomSurface(SurfaceId(red.0 + 1)),
                GameMaterial::DanglingCustom => MaterialType::Custom(MaterialId(magenta.0 + 1)),
                GameMaterial::None => unreachable!(),
            };
            world.add_component(cube, adjust(mat));
            world.add_component(cube, MeshRenderer::new().with_shadows(shadows));
        }
        let cam = world.spawn();
        world.add_component(
            cam,
            Transform::new(Vec3::new(-6.0, 0.0, 0.0))
                .with_rotation(gizmo::renderer::components::Camera::rotation_from(0.0, 0.0)),
        );
        world.add_component(cam, GlobalTransform::default());
        world.add_component(
            cam,
            gizmo::renderer::components::Camera::new(
                std::f32::consts::FRAC_PI_4,
                0.1,
                1000.0,
                true,
            ),
        );
        world.spawn_bundle(gizmo::prelude::DirectionalLightBundle::default());
        let state = StudioState {
            current_fps: 60.0,
            actual_dt: 1.0 / 60.0,
            editor_camera: cam,
            game_camera: Entity::new(4242, 0),
            do_raycast: false,
            play: gizmo::systems::PlayLoop::new(),
            asset_watcher: None,
            gc_timer: 0.0,
            autosave_timer: 0.0,
            visible_entity_count: 0,
            draw_call_count: 0,
            session: None,
            game: None,
        };
        let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("studio-game-material-target"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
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
        execute_render_pipeline(&mut world, &state, &mut encoder, &view, &mut renderer, 0.0);
        let staging = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("studio-game-material-readback"),
            size: u64::from(W * H * BPP),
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
                    bytes_per_row: Some(W * BPP),
                    rows_per_image: Some(H),
                },
            },
            wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
        renderer.queue.submit(std::iter::once(encoder.finish()));
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = renderer.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv().expect("readback channel").expect("readback");
        let pixels = slice
            .get_mapped_range()
            .expect("a just-mapped buffer's full range is always valid")
            .to_vec();
        staging.unmap();
        Some(pixels)
    })
}

/// **An opaque cut-out is drawn solid in the viewport, as the game's G-buffer draws it.** The
/// viewport's opaque pipeline blended a texel by its alpha while writing its depth, and its opaque
/// batches come out of a hash map in no fixed order: a cut-out kept at 0.8 showed the clear colour or
/// the ground through it by which was drawn first, and identical frames differed by up to 1 577
/// pixels (3 renders of 6). Now the cube at 0.8 draws the frame it draws at 1, every time, lit and
/// unlit.
#[test]
fn an_opaque_cut_out_is_drawn_solid_in_the_viewport() {
    use gizmo::renderer::components::{MaterialType, ShadowCasting};
    let _gpu = gpu_lock();
    let Some(_) = render_game_material_frame(GameMaterial::None) else {
        return;
    };
    // The cube's own material, with its alpha set and cut at 0.5: `with_pbr` would also reset its type.
    fn cut(mut m: Material, alpha: f32) -> Material {
        m.albedo.w = alpha;
        m.with_transparent(false).with_alpha_cutoff(0.5)
    }
    let routes: [(&str, GameMaterial, fn(Material) -> Material); 4] = [
        ("lit", GameMaterial::Pbr, |m| m),
        ("two-sided", GameMaterial::Pbr, |m| {
            m.with_double_sided(true)
        }),
        ("unlit", GameMaterial::Pbr, |mut m| {
            m.material_type = MaterialType::Unlit;
            m
        }),
        ("game-surface", GameMaterial::StandardSurface, |m| m),
    ];
    for (name, material, route) in routes {
        let solid = |m| cut(route(m), 1.0);
        let reference = render_cube_frame(material, solid, ShadowCasting::On).expect("usable");
        let kept = |m| cut(route(m), 0.8);
        for run in 0..3 {
            let frame = render_cube_frame(material, kept, ShadowCasting::On).expect("usable");
            let differing = reference
                .chunks(4)
                .zip(frame.chunks(4))
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(differing, 0, "the {name} cut-out kept at 0.8 drew {differing} pixels unlike it at 1 (render {run})");
        }
    }
}

/// **A shadow-only object is drawn by no loop of the viewport.** Only the single-sided opaque loop
/// and the water's asked; the double-sided, transparent, glass, sky, backdrop and grid loops drew a
/// `ShadowCasting::Only` batch as if it were `On`. Each of three of them, drawn `On` and then `Only`:
/// the second frame is the empty one.
#[test]
fn a_shadow_only_object_is_drawn_by_no_loop_of_the_viewport() {
    use gizmo::renderer::components::ShadowCasting;
    let _gpu = gpu_lock();
    let Some(empty) = render_game_material_frame(GameMaterial::None) else {
        return;
    };
    let differing =
        |a: &[u8], b: &[u8]| a.chunks(4).zip(b.chunks(4)).filter(|(x, y)| x != y).count();
    // Drawn, by more than a step of quantisation. A shadow-only object is a caster: it is in the
    // scene's box the cascades are fitted to, so on the game path the frame's lighting moves a little
    // when one is there (measured 2026-11-22: 1 564 texels, by at most 1/255). Being drawn moves them
    // by far more.
    let drawn = |a: &[u8], b: &[u8]| {
        a.chunks(4)
            .zip(b.chunks(4))
            .filter(|(x, y)| x.iter().zip(*y).any(|(p, q)| p.abs_diff(*q) > 8))
            .count()
    };
    let routes: [(&str, fn(Material) -> Material); 3] = [
        ("double-sided", |m| m.with_double_sided(true)),
        ("transparent", |m| {
            m.with_pbr(Vec4::new(0.8, 0.4, 0.2, 0.6), 0.6, 0.0)
        }),
        ("glass", |m| {
            m.with_pbr(Vec4::new(0.8, 0.4, 0.2, 0.6), 0.6, 0.0)
                .with_transmission(1.0)
        }),
    ];
    for (name, adjust) in routes {
        let on = render_cube_frame(GameMaterial::Pbr, adjust, ShadowCasting::On).expect("usable");
        assert!(
            differing(&empty, &on) > 300,
            "the {name} cube is not drawn at all"
        );
        let only =
            render_cube_frame(GameMaterial::Pbr, adjust, ShadowCasting::Only).expect("usable");
        assert_eq!(
            drawn(&empty, &only),
            0,
            "a shadow-only {name} cube was drawn in the viewport"
        );
    }
}

/// **A game's own materials are drawn in the editor viewport as the game draws them.** The viewport
/// read nothing of `MaterialType::Custom` until 2026-11-11 and drew a game's pipeline with the engine's
/// lit shader, which reads the flag such a material carries as "skip the lights". Now: a surface
/// returning the engine's material draws the same frame as `Pbr`, to the byte; a red surface is red; a
/// game's pipeline draws its own magenta; and an id with nothing behind it draws nothing, of either kind.
#[test]
fn a_games_own_materials_are_drawn_in_the_viewport_as_the_game_draws_them() {
    let _gpu = gpu_lock();
    let Some(pbr) = render_game_material_frame(GameMaterial::Pbr) else {
        return;
    };
    let frame = |m| render_game_material_frame(m).expect("the adapter was usable a moment ago");
    let differing =
        |a: &[u8], b: &[u8]| a.chunks(4).zip(b.chunks(4)).filter(|(x, y)| x != y).count();

    assert_eq!(
        differing(&pbr, &frame(GameMaterial::StandardSurface)),
        0,
        "the engine's material through a surface is not Pbr's frame"
    );
    let red = frame(GameMaterial::RedSurface);
    assert!(
        differing(&pbr, &red) > 300,
        "a red surface changed {} pixels",
        differing(&pbr, &red)
    );
    let middle = ((H / 2 * W + W / 2) * BPP) as usize;
    let [r, g, b] = [red[middle], red[middle + 1], red[middle + 2]];
    assert!(
        r > 2 * g.max(b),
        "the red surface's middle is ({r}, {g}, {b})"
    );

    let custom = frame(GameMaterial::Custom);
    let [r, g, b] = [custom[middle], custom[middle + 1], custom[middle + 2]];
    assert!(
        r > 200 && b > 200 && g < 60,
        "a game's magenta pipeline drew ({r}, {g}, {b}) in the viewport"
    );

    let empty = frame(GameMaterial::None);
    for dangling in [GameMaterial::DanglingSurface, GameMaterial::DanglingCustom] {
        assert_eq!(
            differing(&empty, &frame(dangling)),
            0,
            "{dangling:?} drew something"
        );
    }
}

/// **A game hooked into the studio plays in a world of its own** (`gizmo_studio::pie`). The real
/// studio scene, and a game whose setup puts a frame counter and an entity of its own into the
/// world and whose frame counts and deletes the scene's cube: after ▶ and the render hook (where the
/// setup runs, since it needs the renderer) three frames count three, the game's entity is there and
/// the cube is gone; after ⏹ the cube is back under the same id, and the counter and the game's
/// entity went with the play world. Before, ▶ ran in the edited world and ⏹ wrote a lossy snapshot
/// over it, and a game written in Rust had no way to run its frame in the editor at all.
#[test]
fn a_game_plays_in_a_world_of_its_own() {
    use gizmo::core::component::EntityName;
    use gizmo::editor::EditorState;
    let _gpu = gpu_lock();
    if !pollster::block_on(Renderer::headless_adapter_available())
        || pollster::block_on(Renderer::headless_adapter_is_software())
    {
        eprintln!("skipping: no usable GPU adapter");
        return;
    }
    struct Frames(u32);
    let named = |world: &World, name: &str| {
        let names = world.query::<&EntityName>();
        world
            .iter_alive_entities()
            .into_iter()
            .find(|e| names.get(*e).is_some_and(|n| n.0 == name))
    };
    pollster::block_on(async {
        let mut renderer = shared_device_renderer(W, H).await;
        let mut world = World::new();
        let mut state = gizmo_studio::setup::setup_studio_scene(&mut world, &mut renderer);
        let game = gizmo_studio::StudioGame::new(
            "test",
            |world, _renderer| {
                world.insert_resource(Frames(0));
                let e = world.spawn();
                world.add_component(e, EntityName("Made by the game".into()));
                // The game's own camera, which the Game view should show.
                let camera = world.spawn_bundle(gizmo::prelude::CameraBundle {
                    primary: true,
                    ..Default::default()
                });
                world.add_component(camera, EntityName("The game's camera".into()));
            },
            |world, _dt, _input| {
                if let Some(mut f) = world.get_resource_mut::<Frames>() {
                    f.0 += 1;
                }
                let names = world.query::<&EntityName>();
                let cube = world
                    .iter_alive_entities()
                    .into_iter()
                    .find(|e| names.get(*e).is_some_and(|n| n.0 == "Default Cube"));
                drop(names);
                if let Some(cube) = cube {
                    world.despawn(cube);
                }
            },
        );
        state.game = Some(std::sync::Arc::new(game));
        let cube = named(&world, "Default Cube").expect("the studio's starting scene has its cube");
        let input = gizmo::core::input::Input::new();
        let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pie-target"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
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
        let frame = |world: &mut World, state: &mut StudioState, renderer: &mut Renderer| {
            gizmo_studio::update::update_studio(world, state, 1.0 / 60.0, &input);
            let mut encoder = renderer
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            gizmo_studio::render::render_studio(world, state, &mut encoder, &view, renderer, 0.0);
            renderer.queue.submit(std::iter::once(encoder.finish()));
        };

        world
            .get_resource_mut::<EditorState>()
            .expect("editor")
            .toggle_play();
        frame(&mut world, &mut state, &mut renderer); // ▶: the play world, and the game's setup
        for _ in 0..3 {
            frame(&mut world, &mut state, &mut renderer);
        }
        assert_eq!(
            world.get_resource::<Frames>().map(|f| f.0),
            Some(3),
            "three frames of the game"
        );
        assert!(
            named(&world, "Made by the game").is_some(),
            "the game's own entity"
        );
        assert!(
            named(&world, "Default Cube").is_none(),
            "the game deleted the cube in its world"
        );
        assert_eq!(
            Some(state.game_camera),
            named(&world, "The game's camera"),
            "the Game view shows the game's camera"
        );

        world
            .get_resource_mut::<EditorState>()
            .expect("editor")
            .toggle_play();
        frame(&mut world, &mut state, &mut renderer); // ⏹
        assert_eq!(
            named(&world, "Default Cube"),
            Some(cube),
            "the cube is back, under its own id"
        );
        assert_eq!(
            world
                .get::<EntityName>(state.game_camera)
                .map(|n| n.0.clone())
                .as_deref(),
            Some("Game Camera"),
            "and the Game view the studio's own camera"
        );
        assert!(
            world.get_resource::<Frames>().is_none(),
            "the game's state went with its world"
        );
        assert!(named(&world, "Made by the game").is_none());
    });
}
