//! **A render world**: the picture drawn from a copy of the game world, kept by extraction.
//!
//! [`RenderWorld`] owns a second [`World`] and the [`Extractor`] that keeps it a copy of what the
//! draw reads ([`render_extractor`]). A frame is the game path's three steps with the copy in the
//! middle: [`prepare_frame`](super::prepare_frame) on the game world — everything a frame writes
//! that the game can see —, the extractor bringing the copy up to date, [`draw_frame`](super::draw_frame)
//! on the copy, and the draw's cost published back to the game world. The draw is handed only the
//! copy, so whatever it does, the game world is not in reach — which is what lets it run while the
//! game goes on. As a [`RenderStage`](gizmo_app::RenderStage) it is split exactly there.
//!
//! What the copy holds is decided in one place, [`render_extractor`], and held to the draw by a test
//! that reads the draw path's source: every component and resource the draw names is copied, or is
//! listed with the reason it need not be.

use super::{draw_frame, prepare_frame, publish_render_stats, Laps};
use crate::core::World;
use crate::renderer::Renderer;
use gizmo_core::extract::Extractor;

/// A copy of the game world that the picture is drawn from.
///
/// It owns a second [`World`] and the [`Extractor`] that keeps it a copy of what the draw reads
/// ([`render_extractor`]). [`frame`](Self::frame) is the game path's three steps with the copy in
/// the middle: [`prepare_frame`](super::prepare_frame) on the game world, the extractor bringing
/// the copy up to date, [`draw_frame`](super::draw_frame) on the copy, and the draw's cost published
/// back to the game world. The draw is handed only the copy, so the game world is out of its reach
/// — which is what lets it run while the game goes on.
///
/// It is a [`RenderStage`](gizmo_app::RenderStage): `prepare` is the first two steps, `draw` the
/// third, and what the draw cost is published at the next `prepare`, the first moment the game
/// world is in reach again after it.
///
/// ```no_run
/// use gizmo::prelude::*;
/// use gizmo::systems::render::RenderWorld;
///
/// App::<()>::new("Demo", 1280, 720)
///     .set_render_stage(RenderWorld::new())
///     .run()
///     .expect("the application failed to run");
/// ```
///
/// **What a game adds to the frame** goes on the stage, in the half of the frame it belongs to:
/// [`with_settings`](Self::with_settings) sets the renderer from the game's state at the sync point
/// (a bloom strength the game keeps in a resource, a pass switched off), and
/// [`with_pass`](Self::with_pass) draws a pass of the game's own over the finished frame, on the
/// draw's side. Neither needs a render hook of its own, so the frame still draws on the render
/// thread:
///
/// ```no_run
/// use gizmo::prelude::*;
/// use gizmo::systems::render::RenderWorld;
///
/// #[derive(Clone, Copy)]
/// struct Glow(f32);
///
/// App::<()>::new("Demo", 1280, 720)
///     .set_render_stage(RenderWorld::new().with_settings(|game, renderer| {
///         renderer.ssr = None;
///         if let Some(glow) = game.get_resource::<Glow>() {
///             renderer.bloom_intensity = glow.0;
///         }
///     }))
///     .run()
///     .expect("the application failed to run");
/// ```
///
/// A host that draws the copy itself calls [`frame`](Self::frame), or [`extract`](Self::extract)
/// and a draw of [`world`](Self::world).
pub struct RenderWorld {
    world: World,
    extractor: Extractor,
    /// What the game sets on the renderer at each sync point, in the order added.
    settings: Vec<Box<dyn Settings>>,
    /// The game's own passes, drawn over the frame in the order added.
    passes: Vec<Box<dyn Pass>>,
    /// Where the bodies physics moves are drawn this frame, between their steps
    /// (`systems::interpolation`): worked out from the game world at the sync point, written into
    /// the copy for the draw and taken back out after it.
    #[cfg(feature = "physics")]
    interpolated: Vec<(gizmo_core::Entity, crate::math::Mat4)>,
    _cache: ClearsCache,
}

/// Lets go of what the thread that drew has kept on the graphics card, with the stage that drew it.
///
/// It is kept in the thread, and a main thread's is let go of as the process ends. On Windows the driver's
/// own threads have been stopped by then: every program that had drawn on its main thread — a game's
/// `--test`, a picture taken without a window — ended with an access violation in NVIDIA's
/// (`nvoglv64.dll`, 2026-12-29), its exit code with it.
struct ClearsCache;

impl Drop for ClearsCache {
    fn drop(&mut self) {
        super::batching::clear_render_cache();
    }
}

/// A [`RenderWorld::with_settings`] closure: the game world to read, the renderer to set.
trait Settings: FnMut(&World, &mut Renderer) + gizmo_app::ConditionalSend {}
impl<F: FnMut(&World, &mut Renderer) + gizmo_app::ConditionalSend> Settings for F {}

/// A [`RenderWorld::with_pass`] closure: the copy, and what the frame was drawn with.
trait Pass:
    FnMut(&World, &mut wgpu::CommandEncoder, &wgpu::TextureView, &mut Renderer)
    + gizmo_app::ConditionalSend
{
}
impl<F> Pass for F where
    F: FnMut(&World, &mut wgpu::CommandEncoder, &wgpu::TextureView, &mut Renderer)
        + gizmo_app::ConditionalSend
{
}

impl Default for RenderWorld {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for RenderWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderWorld")
            .field("extractor", &self.extractor)
            .field("settings", &self.settings.len())
            .field("passes", &self.passes.len())
            .finish_non_exhaustive()
    }
}

impl RenderWorld {
    /// An empty copy, kept by [`render_extractor`].
    pub fn new() -> Self {
        Self {
            _cache: ClearsCache,
            world: World::new(),
            extractor: render_extractor(),
            settings: Vec::new(),
            passes: Vec::new(),
            #[cfg(feature = "physics")]
            interpolated: Vec::new(),
        }
    }

    /// Runs `settings` at every sync point, with the game world to read and the renderer to set:
    /// **where a game sets the renderer from its own state** — a bloom strength or a fog preset it
    /// keeps in a resource, a pass it switches off, a buffer of its own it fills from the game.
    ///
    /// It runs before the frame is prepared and copied, so what it sets is what this frame is
    /// prepared and drawn with; after what the last draw cost is published, so it can read that
    /// ([`RenderStats`](crate::renderer::components::RenderStats)). Several run in the order added.
    ///
    /// The game world is handed over read-only: the sync point is where neither the update nor the
    /// draw runs, so what the game does belongs in its update, and what the renderer needs of it
    /// is read here. A setting that keeps state of its own (the last value it uploaded, say) keeps
    /// it in the closure.
    #[must_use]
    pub fn with_settings(
        mut self,
        settings: impl FnMut(&World, &mut Renderer) + gizmo_app::ConditionalSend + 'static,
    ) -> Self {
        self.settings.push(Box::new(settings));
        self
    }

    /// Draws `pass` after the frame, into the same encoder and target: **a pass of the game's own
    /// over the finished picture**, HUD included — scan lines, a debug view, geometry the engine
    /// does not draw. It runs on the draw's side (the render thread, by default) and is handed the
    /// copy the frame was drawn from, not the game world; a type of the game's own it reads is
    /// copied by adding it to [`extractor_mut`](Self::extractor_mut). Several run in the order
    /// added.
    ///
    /// Under split screen the views are submitted inside the draw and `encoder` holds the HUD, so
    /// a pass recorded here still lands over all of them.
    #[must_use]
    pub fn with_pass(
        mut self,
        pass: impl FnMut(&World, &mut wgpu::CommandEncoder, &wgpu::TextureView, &mut Renderer)
            + gizmo_app::ConditionalSend
            + 'static,
    ) -> Self {
        self.passes.push(Box::new(pass));
        self
    }

    /// The extractor, to copy a type of the game's own that a pass of its own reads — a component
    /// a custom render hook queries in the copy.
    pub fn extractor_mut(&mut self) -> &mut Extractor {
        &mut self.extractor
    }

    /// The copy as the last frame left it.
    pub fn world(&self) -> &World {
        &self.world
    }

    /// Brings the copy up to date with `game` — after [`prepare_frame`](super::prepare_frame), for
    /// a host that draws the copy itself.
    pub fn extract(&mut self, game: &mut World) {
        self.extractor.run(game, &mut self.world);
    }

    /// One frame: set the renderer up ([`with_settings`](Self::with_settings)), prepare `game`, copy
    /// it, draw the copy into `view` with the game's passes ([`with_pass`](Self::with_pass)),
    /// publish what the draw cost to `game`. The copy's counterpart of
    /// [`default_render_pass`](super::default_render_pass); split screen included, as there.
    pub fn frame(
        &mut self,
        game: &mut World,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        renderer: &mut Renderer,
    ) {
        self.set_up(game, renderer);
        self.draw_copy(encoder, view, renderer);
        publish_render_stats(game, renderer);
    }

    /// The sync point's part after the last draw's cost is published: the game's settings, the
    /// preparation, the copy.
    fn set_up(&mut self, game: &mut World, renderer: &mut Renderer) {
        for settings in &mut self.settings {
            settings(game, renderer);
        }
        prepare_frame(game, renderer);
        let mut laps = Laps::start();
        self.extract(game);
        laps.lap(game, "render.copy");
        #[cfg(feature = "physics")]
        {
            self.interpolated = crate::systems::interpolation::render_overrides(game);
            laps.lap(game, "render.interpolate");
        }
    }

    /// The draw: the frame from the copy, then the game's passes over it.
    fn draw_copy(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        renderer: &mut Renderer,
    ) {
        // The bodies between their steps, in the copy for this draw only: the copy keeps a value until
        // the game writes it again, so it goes back out after.
        #[cfg(feature = "physics")]
        let replaced =
            crate::systems::interpolation::apply_overrides(&mut self.world, &self.interpolated);
        draw_frame(&self.world, encoder, view, renderer);
        for pass in &mut self.passes {
            pass(&self.world, encoder, view, renderer);
        }
        #[cfg(feature = "physics")]
        crate::systems::interpolation::restore(&mut self.world, &replaced);
    }
}

impl gizmo_app::RenderStage for RenderWorld {
    /// What the last draw cost goes to the game world first — this is the first moment it is in
    /// reach since that draw — then the game's settings run, and the game world is prepared and
    /// copied.
    fn prepare(&mut self, game: &mut World, renderer: &mut Renderer) {
        // A game's sounds go with its frame (the editor prepares its own way, and stays quiet at rest).
        #[cfg(feature = "audio")]
        crate::systems::audio::game_audio_frame(game);
        publish_render_stats(game, renderer);
        self.set_up(game, renderer);
    }

    fn undrawn(&self) -> fn(&mut World) {
        super::undrawn_frame
    }

    fn ahead(&self) -> fn(&mut World) {
        super::transforms_ahead
    }

    fn draw(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        renderer: &mut Renderer,
    ) {
        self.draw_copy(encoder, view, renderer);
    }
}

/// The extractor that copies everything the draw reads: the components and resources
/// [`draw_frame`](super::draw_frame) and [`draw_viewports`](super::draw_viewports) query, and the
/// mesh and material maps their handles resolve through.
///
/// Held to the draw by `render_world_tests::the_copy_holds_every_type_the_draw_reads`, which reads
/// the draw path's source for the types it names. A type of the game's own that a pass of its own
/// reads is added with [`RenderWorld::extractor_mut`].
pub fn render_extractor() -> Extractor {
    use crate::core::component::{Children, EditorOnly, IsHidden, Parent};
    use crate::renderer::components::{
        Camera, CameraShake, CameraTarget, Decal, DirectionalLight, LodGroup, Material, Mesh,
        MeshRenderer, NoWireframe, Occluder, PlanarReflection, PointLight, PostProcess, RectLight,
        ReflectionProbe, Skeleton, SpotLight, Sprite, Text, Tilemap, Wireframe, WireframeColor,
    };
    use gizmo_core::asset::Handle;
    use gizmo_physics_core::components::{GlobalTransform, Transform};

    let mut extractor = Extractor::new();
    extractor
        // Where things are, and which are drawn at all.
        .component::<Transform>()
        .component::<GlobalTransform>()
        .component::<Children>()
        .component::<Parent>()
        .component::<IsHidden>()
        .component::<crate::renderer::components::OutOfDrawDistance>()
        .component::<crate::renderer::components::DrawDistanceFade>()
        .component::<crate::renderer::components::DrawDistance>()
        .component::<crate::renderer::components::RenderLayers>()
        .component::<EditorOnly>()
        .component::<crate::core::pool::Pooled>()
        // Cameras and what they see through.
        .component::<Camera>()
        .component::<CameraShake>()
        .component::<CameraTarget>()
        .component::<PostProcess>()
        .component::<ReflectionProbe>()
        .component::<PlanarReflection>()
        // Geometry.
        .component::<Mesh>()
        .component::<Material>()
        .component::<MeshRenderer>()
        .component::<crate::renderer::components::MeshInstances>()
        .component::<Handle<Mesh>>()
        .component::<Handle<Material>>()
        .assets::<Mesh>()
        .assets::<Material>()
        // (as it is drawn: its poses are on the GPU already, `Skeleton::drawn`)
        .component_as::<Skeleton>(Skeleton::drawn)
        .component::<LodGroup>()
        .component::<Occluder>()
        .component::<Wireframe>()
        .component::<NoWireframe>()
        .component::<WireframeColor>()
        .component::<Decal>()
        // Light.
        .component::<DirectionalLight>()
        .component::<PointLight>()
        .component::<SpotLight>()
        .component::<RectLight>()
        .component::<crate::renderer::irradiance::IrradianceVolume>()
        // 2D and text.
        .component::<Sprite>()
        .component::<Tilemap>()
        .component::<crate::renderer::components::LightOccluder2D>()
        .component::<Text>()
        .component::<super::Typewriter>()
        .component::<super::LocalizedLabel>()
        // What the frame's preparation handed over, and settings the draw reads.
        .resource::<crate::core::time::Time>()
        .resource::<crate::renderer::crowd::CrowdFrames>()
        .resource::<super::ParticleSpawns>()
        .resource::<crate::renderer::GizmoFrame>()
        // An editor's own lines, which its Scene panel draws over the game's (`EditorLines`).
        .resource::<crate::renderer::EditorLines>()
        .resource::<super::WireframeConfig>()
        .resource::<super::visibility_index::VisibilityIndex>()
        .resource::<crate::renderer::screen_fade::ScreenFade>()
        .resource::<crate::core::window::DisplayScale>()
        .resource::<crate::renderer::components::ViewDistance>()
        // The light every lit sprite starts from (`Sprite::lit`).
        .resource::<crate::renderer::sprite::SpriteAmbient>();
    #[cfg(feature = "physics")]
    extractor.resource::<super::WaterVolumes>();
    #[cfg(feature = "ui")]
    extractor
        .component::<crate::ui::Node>()
        .component::<crate::ui::UiTransform>()
        .component::<crate::ui::ZIndex>()
        .component::<crate::ui::BackgroundColor>()
        .component::<crate::ui::BorderColor>()
        .component::<crate::ui::BorderRadius>()
        .component::<crate::ui::BackgroundGradient>()
        .component::<crate::ui::BoxShadow>()
        .component::<crate::ui::Outline>()
        .component::<crate::ui::BorderStyle>()
        .component::<crate::ui::BorderArc>()
        .component::<crate::ui::BackdropBlur>()
        .component::<crate::ui::ClipContent>()
        .component::<crate::ui::Scroll>()
        .component::<crate::ui::Slider>()
        .component::<crate::ui::VirtualStick>()
        .component::<crate::ui::ProgressBar>()
        .component::<crate::ui::Toggle>()
        .component::<crate::ui::TextInput>()
        .component::<crate::ui::Dropdown>()
        .component::<crate::ui::Tooltip>()
        .resource::<crate::ui::UiScale>()
        .resource::<crate::ui::TextCaretClock>()
        // (the trees' order, from the game world's allocator: `order_ui_roots`)
        .resource::<super::text::UiRoots>();
    extractor
}

#[cfg(test)]
mod render_world_tests {
    use super::*;
    use gizmo_core::extract::Copied;
    use std::collections::BTreeSet;

    /// The calls through which code reads the world, whose type arguments name what it reads.
    const READS: &[&str] = &[
        "query",
        "query_filtered",
        "get",
        "get_resource",
        "try_get_resource",
        "get_resource_mut",
        "try_get_resource_mut",
    ];

    /// Words inside a read's type arguments that are not things in the world.
    const NOT_DATA: &[&str] = &[
        "Entity", "With", "Without", "Changed", "Added", "Option", "Vec",
    ];

    /// Read in these files by the frame's **preparation** only, which hands the draw what it needs
    /// of them in another form — each with that form.
    const PREPARED: &[(&str, &str)] = &[
        ("Gizmos", "taken into the `GizmoFrame` resource by `end_debug_line_frame`"),
        ("FrameProfiler", "written by the preparation's laps, on the game world; the draw writes its laps to `Renderer::draw_laps` and the next preparation moves them in"),
        ("ParticleEmitter", "stepped by `step_particle_emitters`; the draw reads `ParticleSpawns`"),
        ("PhysicsWorld", "its fluid zones handed over as `WaterVolumes`"),
        ("LocalizedText", "resolved into `LocalizedLabel` by `resolve_localized_texts`"),
        ("Locale", "read by `resolve_localized_texts`, which records missing keys in the game's locale"),
        ("IkChains", "applied to the `Skeleton`'s drawn pose by `apply_ik_chains_system`; the draw reads the skeleton"),
        ("UnresolvedIkChains", "that pass's own note of chains already warned about"),
        ("FluidSimulation", "handed to the GPU solver as its settings by `fluid_scene_system`; the draw reads the solver"),
        ("FluidInteractor", "handed to the GPU solver as an obstacle by `fluid_scene_system`"),
        ("Velocity", "how fast a `FluidInteractor` moves, read by `fluid_scene_system`"),
        ("RigidBody", "the mass the fluid's lift is worked out from, read by `fluid_scene_system`"),
        ("FluidSceneState", "that pass's own memory of where each interactor was"),
        ("FluidState", "the water's link to the solver, kept by `fluid_scene_system` for a save to read; the draw reads the solver"),
        ("MeasuredFonts", "the faces `publish_text_measure` last installed the UI's text measure over, read on the game world after the draw"),
        ("WindowInfo", "the window's size, read by `text_caret_hit` — the text fields' press test, which the UI's systems run on the game world"),
        ("Entities", "the game world's allocator, its birth numbers handed over as `UiRoots` by `order_ui_roots`; a copy's allocator hands the same ids out in another order"),
    ];

    /// Every module of `src` that is there for tests alone, by either way of saying so: where its
    /// attribute starts, and what follows its `mod `.
    fn test_modules(src: &str) -> impl Iterator<Item = (usize, &str)> {
        src.match_indices("#[cfg(").filter_map(move |(at, open)| {
            let (of, rest) = src[at + open.len()..].split_once(")]")?;
            (of == "test" || of.starts_with("all(test,")).then_some(())?;
            let rest = rest.trim_start();
            Some((at, rest.strip_prefix("mod ")?))
        })
    }

    /// Every `.rs` file under `dir`, the files that are test modules as a whole left out, each other
    /// one cut at its first test module (not at a test-only function before the rest of it), and comment
    /// lines dropped: a doc example names what a game
    /// reads, not what the draw path does (`RenderWorld`'s own did, and failed this test).
    fn draw_path_source(dir: &std::path::Path) -> String {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        walk(dir, &mut files);
        let sources: Vec<_> = files
            .iter()
            .map(|f| (f, std::fs::read_to_string(f).unwrap_or_default()))
            .collect();
        let test_files: BTreeSet<String> = sources
            .iter()
            .flat_map(|(_, src)| {
                test_modules(src)
                    .filter_map(|(_, rest)| {
                        let (name, _) = rest.split_once(';')?;
                        name.chars()
                            .all(|c| c.is_alphanumeric() || c == '_')
                            .then(|| name.to_string())
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        sources
            .iter()
            .filter(|(f, _)| {
                f.file_stem()
                    .and_then(|s| s.to_str())
                    .is_none_or(|s| !test_files.contains(s))
            })
            .map(|(_, src)| {
                let inline = test_modules(src).find(|(_, rest)| {
                    let name = rest.trim_start_matches(|c: char| c.is_alphanumeric() || c == '_');
                    name.trim_start().starts_with('{')
                });
                inline.map_or(src.as_str(), |(at, _)| &src[..at])
            })
            .flat_map(|code| {
                code.lines()
                    .filter(|line| !line.trim_start().starts_with("//"))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The capitalised names in the type arguments of every read in `src`.
    fn names_read(src: &str) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        for (at, _) in src.match_indices("::<") {
            let call: String = src[..at]
                .chars()
                .rev()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            if !READS.contains(&call.as_str()) {
                continue;
            }
            let mut depth = 1;
            let args: String = src[at + 3..]
                .chars()
                .take_while(|c| {
                    match c {
                        '<' => depth += 1,
                        '>' => depth -= 1,
                        _ => {}
                    }
                    depth > 0
                })
                .collect();
            for word in args.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
                if word.starts_with(|c: char| c.is_ascii_uppercase()) && !NOT_DATA.contains(&word) {
                    names.insert(word.to_string());
                }
            }
        }
        names
    }

    fn last_segments(type_name: &str) -> impl Iterator<Item = &str> {
        type_name
            .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))
            .filter_map(|path| path.rsplit("::").next())
            .filter(|w| w.starts_with(|c: char| c.is_ascii_uppercase()))
    }

    /// What a render thread will carry across and back: the copy, the renderer that draws it and
    /// the game side's GPU handle. A static assertion — a field that stops one being `Send` fails
    /// to compile here, not in the threaded loop that would first need it.
    #[test]
    fn the_copy_and_the_renderer_can_go_to_another_thread() {
        fn send<T: Send>() {}
        send::<World>();
        send::<RenderWorld>();
        send::<Renderer>();
        send::<crate::renderer::GpuContext>();
    }

    /// **A keyed light reaches the copy on the frame it moved.** The keyed driver writes the game
    /// world during the preparation, before the extract, and only through `Mut` — so the extract's
    /// `Changed<PointLight>` sees it and the copy the draw reads has this frame's intensity, not
    /// last frame's.
    #[test]
    fn animated_light_reaches_the_copy_same_frame() {
        use crate::renderer::components::PointLight;
        use crate::renderer::keyed_animation::{
            AnimationClip, KeyedAnimationPlayer, Keyframes, Track,
        };
        let mut game = World::new();
        let mut time = crate::core::time::Time::new();
        time.update(0.05);
        game.insert_resource(time);
        let mut clip = AnimationClip::default();
        clip.tracks.push(
            Track::property(
                "",
                "PointLight.intensity",
                vec![0.0, 1.0],
                Keyframes::Scalar(vec![0.0, 10.0]),
            )
            .unwrap(),
        );
        let mut player = KeyedAnimationPlayer::new();
        player.play(std::sync::Arc::new(clip));
        let lamp = game.spawn();
        game.add_component(lamp, PointLight::new(gizmo_math::Vec3::ONE, 0.0, 5.0));
        game.add_component(lamp, player);
        let mut copy = World::new();
        let mut extractor = render_extractor();
        for frame in 1..=3 {
            super::super::advance_frame_clocks(&mut game);
            extractor.run(&mut game, &mut copy);
            let drawn = copy
                .get::<PointLight>(lamp)
                .expect("the light is copied")
                .intensity;
            assert!(
                (drawn - frame as f32 * 0.5).abs() < 1.0e-4,
                "frame {frame}: the copy has {drawn}"
            );
        }
    }

    /// A text field typed into on the game's side shows in the copy: its value and its focus, each frame.
    #[test]
    #[cfg(feature = "ui")]
    fn a_text_fields_state_reaches_the_copy() {
        let mut game = World::new();
        let mut copy = World::new();
        let mut extractor = render_extractor();
        let field = game.spawn();
        game.add_component(field, crate::ui::Node::default());
        let mut input = crate::ui::TextInput::new(0);
        input.value = "deneme".into();
        input.set_focused(true);
        game.add_component(field, input);
        extractor.run(&mut game, &mut copy);
        let got = copy
            .get::<crate::ui::TextInput>(field)
            .map(|f| (f.value.clone(), f.is_focused()));
        assert_eq!(got, Some(("deneme".into(), true)));
        game.query_mut::<&mut crate::ui::TextInput>()
            .get_mut(field)
            .unwrap()
            .value
            .push('!');
        extractor.run(&mut game, &mut copy);
        assert_eq!(
            copy.get::<crate::ui::TextInput>(field)
                .map(|f| f.value.clone()),
            Some("deneme!".into())
        );
    }

    /// **The copy holds every type the draw reads.** The draw path's source (`systems/render`,
    /// tests left out) is read for the types named in its `query` / `get` / `get_resource` calls;
    /// each must be copied by [`render_extractor`] or be one the preparation hands over in another
    /// form ([`PREPARED`]). A type the draw starts reading and nobody adds here fails this test
    /// rather than vanishing from every picture drawn from a copy.
    #[test]
    fn the_copy_holds_every_type_the_draw_reads() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/systems/render");
        let read = names_read(&draw_path_source(&dir));
        assert!(
            read.len() > 30,
            "the scan found only {read:?} — it is reading the wrong thing"
        );

        let mut copied = BTreeSet::new();
        for c in render_extractor().copies() {
            let name = match c {
                Copied::Component(n) | Copied::Resource(n) => n,
                Copied::Assets(n) => {
                    copied.insert("Assets".to_string());
                    n
                }
                _ => continue,
            };
            copied.extend(last_segments(name).map(str::to_string));
        }
        let prepared: BTreeSet<String> = PREPARED.iter().map(|(n, _)| n.to_string()).collect();

        let missing: Vec<&String> = read
            .iter()
            .filter(|n| !copied.contains(*n) && !prepared.contains(*n))
            .collect();
        assert!(
            missing.is_empty(),
            "the draw reads these and the render world does not copy them: {missing:?}"
        );
        let stale: Vec<&String> = prepared
            .iter()
            .filter(|n| !read.contains(*n) && !copied.contains(*n))
            .collect();
        assert!(
            stale.is_empty(),
            "PREPARED lists types the draw path no longer names: {stale:?}"
        );
    }
}
