//! Immediate-mode overlay UI runtime for the windowed app.
//!
//! Two halves, because a frame has two: [`EguiContext`](crate::egui_ctx::EguiContext) runs the UI on the game's side of the frame
//! — the `egui` runtime and the `egui_winit` platform integration, both of which need the window —
//! and [`EguiPainter`](crate::egui_ctx::EguiPainter) paints what it produced, holding the `egui_wgpu` renderer and nothing of the
//! window. [`EguiContext::end_frame`](crate::egui_ctx::EguiContext::end_frame) is the hand-over: it applies the frame's platform output
//! (cursor, clipboard, IME) and tessellates, and the [`EguiFrame`](crate::egui_ctx::EguiFrame) it returns is everything the
//! painter needs. So the paint can run wherever the draw runs.
//!
//! It is a generic egui integration with no editor-specific knowledge, so it backs both lightweight
//! in-game HUDs (the `set_ui` hook) and the full in-engine editor (the `editor` feature, layered on
//! top).
//!
//! This module is only compiled with the `egui` feature.

use egui::Context;
use egui_wgpu::{Renderer, ScreenDescriptor};
use egui_winit::State;
use winit::event::WindowEvent;
use winit::window::Window;

/// The game's side of the overlay UI: the `egui` runtime and the window-input integration.
pub struct EguiContext {
    /// The shared `egui` context driving the immediate-mode UI.
    pub context: Context,
    /// `egui_winit` platform state translating window events into egui input.
    pub state: State,
    /// What the last frame asked of the cursor — see [`EguiCursor`].
    pub(crate) cursor: EguiCursor,
}

/// What a frame of the overlay UI asks of the cursor. The app decides the window's cursor, not
/// `egui_winit`: it shows egui's while the pointer is over egui (a window, a panel, a drag that
/// began on one) and the game's elsewhere (`App::apply_cursor`).
///
/// `egui_winit` sets the cursor only when the icon it is handed changes and forgets what it set
/// when the pointer leaves the window, so letting it apply egui's icon while the game applies its
/// own would leave whichever wrote last: the game's crosshair over an egui panel whose icon had not
/// changed, egui's arrow over the game after the pointer came back into the window.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub(crate) enum EguiCursor {
    /// The pointer is not over egui: the game's cursor shows.
    #[default]
    Free,
    /// Over egui: its icon.
    Icon(egui::CursorIcon),
    /// Over egui, which drew its own cursor image: `egui_winit` applies that one.
    Image,
}

/// `egui_winit`'s `translate_cursor` (private there): an egui icon as the window's; `None` hides
/// the cursor (`CursorIcon::None`).
pub(crate) fn winit_cursor(icon: egui::CursorIcon) -> Option<winit::window::CursorIcon> {
    use egui::CursorIcon as E;
    use winit::window::CursorIcon as W;
    Some(match icon {
        E::None => return None,
        E::Alias => W::Alias,
        E::AllScroll => W::AllScroll,
        E::Cell => W::Cell,
        E::ContextMenu => W::ContextMenu,
        E::Copy => W::Copy,
        E::Crosshair => W::Crosshair,
        E::Default => W::Default,
        E::Grab => W::Grab,
        E::Grabbing => W::Grabbing,
        E::Help => W::Help,
        E::Move => W::Move,
        E::NoDrop => W::NoDrop,
        E::NotAllowed => W::NotAllowed,
        E::PointingHand => W::Pointer,
        E::Progress => W::Progress,
        E::ResizeHorizontal => W::EwResize,
        E::ResizeNeSw => W::NeswResize,
        E::ResizeNwSe => W::NwseResize,
        E::ResizeVertical => W::NsResize,
        E::ResizeEast => W::EResize,
        E::ResizeSouthEast => W::SeResize,
        E::ResizeSouth => W::SResize,
        E::ResizeSouthWest => W::SwResize,
        E::ResizeWest => W::WResize,
        E::ResizeNorthWest => W::NwResize,
        E::ResizeNorth => W::NResize,
        E::ResizeNorthEast => W::NeResize,
        E::ResizeColumn => W::ColResize,
        E::ResizeRow => W::RowResize,
        E::Text => W::Text,
        E::VerticalText => W::VerticalText,
        E::Wait => W::Wait,
        E::ZoomIn => W::ZoomIn,
        E::ZoomOut => W::ZoomOut,
    })
}

/// The draw's side of the overlay UI: the `egui_wgpu` renderer that paints an [`EguiFrame`] over
/// the engine's frame, and the textures it holds — the font atlas, and the editor's viewports.
pub struct EguiPainter {
    /// `egui_wgpu` renderer that paints the tessellated UI into a wgpu pass.
    pub renderer: Renderer,
    /// Number of frames painted so far (used for debug labels).
    pub frame_count: usize,
    /// The last frame's paint jobs and scale, for [`paint_again`](Self::paint_again).
    last: Option<(Vec<egui::ClippedPrimitive>, f32)>,
}

/// One UI frame, ready to paint: what [`EguiContext::end_frame`] hands to [`EguiPainter`].
///
/// It owns the frame's texture deltas, and egui hands each of those over **once**: a frame that is
/// not painted must still go through [`EguiPainter::absorb`], or the font atlas it carries never
/// reaches the GPU.
pub struct EguiFrame {
    paint_jobs: Vec<egui::ClippedPrimitive>,
    textures_delta: egui::TexturesDelta,
    pixels_per_point: f32,
}

impl Drop for EguiFrame {
    /// Only while unwinding: a draw that panics drops the frame it was going to paint, and
    /// `TexturesDelta`'s own drop is a `debug_assert!` that the deltas were applied — a second
    /// panic during the first, which aborts the process on the render thread before the panic can
    /// reach the loop's sync point (and its crash dialog). Outside a panic the assert stands: a
    /// frame dropped unpainted and unabsorbed is the bug it exists for.
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.textures_delta.clear();
        }
    }
}

/// The overlay's fonts: egui's own, with its monospace face behind the proportional ones, which have no
/// arrows or geometric shapes (`→ ▼ ● ▸` drew as empty boxes), and with the `bundled-font` feature the
/// engine's faces behind those, for the lira sign and the rest of what Noto Sans has.
fn overlay_fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    let monospace = fonts.families[&egui::FontFamily::Monospace].clone();
    let proportional = fonts
        .families
        .get_mut(&egui::FontFamily::Proportional)
        .expect("egui's own families");
    for face in monospace {
        if !proportional.contains(&face) {
            proportional.push(face);
        }
    }
    #[cfg(feature = "bundled-font")]
    {
        use gizmo_renderer::text::bundled;
        for (name, bytes) in [
            ("noto-sans", bundled::NOTO_SANS),
            ("noto-sans-symbols", bundled::NOTO_SANS_SYMBOLS),
        ] {
            let data = egui::FontData::from_static(bytes);
            fonts.font_data.insert(name.to_owned(), data.into());
            for family in fonts.families.values_mut() {
                family.push(name.to_owned());
            }
        }
    }
    fonts
}

impl EguiContext {
    /// Creates a new egui context for the given `wgpu` device, surface format and window, applying
    /// the default dark theme, with the painter that draws it.
    pub fn new(
        device: &wgpu::Device,
        output_format: wgpu::TextureFormat,
        window: &Window,
        sample_count: u32,
    ) -> (Self, EguiPainter) {
        let context = Context::default();

        context.set_fonts(overlay_fonts());

        let viewport_id = context.viewport_id();
        let state = State::new(
            context.clone(),
            viewport_id,
            window,
            Some(window.scale_factor() as f32),
            None, // theme (egui-winit 0.34)
            None, // max_texture_side
        );

        let renderer = Renderer::new(
            device,
            output_format,
            egui_wgpu::RendererOptions {
                msaa_samples: sample_count,
                depth_stencil_format: None,
                dithering: true,
                predictable_texture_filtering: false,
            },
        );

        let ctx = Self {
            context,
            state,
            cursor: EguiCursor::Free,
        };
        ctx.apply_theme();
        (
            ctx,
            EguiPainter {
                renderer,
                frame_count: 0,
                last: None,
            },
        )
    }

    /// Applies the editor's visual design.
    ///
    /// The design itself lives in `gizmo_editor::theme`, which implements the
    /// `Gizmo Editor Prototype` mockup — palette, geometry and type scale, with the reasoning for
    /// each. It used to be forty lines of literals here; a theme spread through a constructor is
    /// one nobody can read as a whole, and this one had drifted into a different look entirely
    /// (rounded, cool grey, touch-sized) from the design it was meant to be.
    pub fn apply_theme(&self) {
        // The design belongs to the editor, so it lives in `gizmo_editor::theme` — which is also
        // the only place both consumers can see it: this call site, and the editor's own widgets,
        // which reach for the palette directly. `gizmo-editor` sits below `gizmo-app`, so the
        // reverse arrangement would have been a dependency cycle.
        //
        // Without the editor feature this is a plain egui overlay for a game, and imposing the
        // editor's chrome on it would be wrong.
        #[cfg(feature = "editor")]
        gizmo_editor::theme::apply(&self.context);
    }

    /// Forwards a window event to egui; returns `true` if egui consumed it.
    pub fn handle_event(&mut self, window: &Window, event: &WindowEvent) -> bool {
        let response = self.state.on_window_event(window, event);
        response.consumed
    }

    /// Runs one egui frame, invoking `ui_fn` to build the UI, and returns the
    /// resulting [`egui::FullOutput`] to be closed by [`Self::end_frame`].
    pub fn run<F>(&mut self, window: &Window, ui_fn: F) -> egui::FullOutput
    where
        F: FnOnce(&Context),
    {
        let raw_input = self.state.take_egui_input(window);
        self.context.begin_pass(raw_input);
        ui_fn(&self.context);
        self.context.end_pass()
    }

    /// Closes a UI frame from [`Self::run`]: applies its platform output (cursor shape, clipboard,
    /// IME — as true for a frame that is never painted as for one that is) and tessellates it.
    ///
    /// The cursor is the app's to set (see `EguiCursor`): `egui_winit` is handed the arrow every frame,
    /// which it sets once (and again when the pointer comes back into the window, before the app
    /// does), unless egui drew a cursor image of its own while the pointer is over it.
    pub fn end_frame(&mut self, window: &Window, mut full_output: egui::FullOutput) -> EguiFrame {
        let over = self.context.is_pointer_over_egui() || self.context.egui_is_using_pointer();
        let output = &mut full_output.platform_output;
        self.cursor = match (over, output.cursor_image.is_some()) {
            (false, _) => EguiCursor::Free,
            (true, false) => EguiCursor::Icon(output.cursor_icon),
            (true, true) => EguiCursor::Image,
        };
        if self.cursor != EguiCursor::Image {
            output.cursor_icon = egui::CursorIcon::Default;
            output.cursor_image = None;
        }
        self.state
            .handle_platform_output(window, std::mem::take(&mut full_output.platform_output));
        let pixels_per_point = window.scale_factor() as f32;
        let paint_jobs = self
            .context
            .tessellate(std::mem::take(&mut full_output.shapes), pixels_per_point);
        // The deltas move into the frame, which owns them from here on.
        let textures_delta = std::mem::take(&mut full_output.textures_delta);
        EguiFrame {
            paint_jobs,
            textures_delta,
            pixels_per_point,
        }
    }
}

impl EguiPainter {
    /// Paints the overlay UI on top of the already-rendered engine frame.
    // Oyun Çizildikten SONRA bu fonksiyon ekrana Overlay UI çizdirecek!
    pub fn paint(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        // Width and height of `view` in physical pixels — see the note on the screen descriptor.
        target_size: [u32; 2],
        mut frame: EguiFrame,
    ) {
        self.frame_count += 1;

        // Dokuları Yükle (Fontlar, Pencereler vs)
        // egui 0.36 turned each entry into a LIST of deltas for one texture: a font atlas that
        // grows in several regions in one frame now arrives as several partial updates instead of
        // one. Uploading only the first would leave the rest of the atlas stale — glyphs that
        // render as blank boxes a frame later.
        for (id, image_deltas) in &frame.textures_delta.set {
            for image_delta in image_deltas {
                self.renderer
                    .update_texture(device, queue, *id, image_delta);
            }
        }

        // The size comes from the TARGET, not from the window.
        //
        // These are the same number until the moment they are not: winit can hand us a redraw with
        // an already-updated `inner_size()` before the `Resized` event that reconfigures the
        // surface has been processed. egui then emits a scissor for the new size against a texture
        // still sized for the old one, and wgpu rejects the whole command encoder:
        //
        //   Scissor Rect { w: 1904, h: 1028 } is not contained in the render target (948, 1028)
        //
        // which is a hard crash on any window resize — a tiling WM rearranging the desktop is
        // enough. A screen descriptor describes the surface being painted, so it has to be read
        // from that surface.
        let jobs = std::mem::take(&mut frame.paint_jobs);
        self.draw_jobs(
            device,
            queue,
            encoder,
            view,
            target_size,
            &jobs,
            frame.pixels_per_point,
        );
        self.last = Some((jobs, frame.pixels_per_point));

        // Eski dokuları sil — çizimden SONRA: bu karenin paint job'ları hâlâ o dokulara bakıyor.
        for id in &frame.textures_delta.free {
            self.renderer.free_texture(id);
        }

        // Applied, so say so. `TexturesDelta`'s `Drop` is a `debug_assert!` that the delta was
        // handled, and this function handled it by reference — the struct still held both lists,
        // so every debug frame that carried one died here with "Dropped TexturesDelta with 1
        // unapplied deltas". Release builds did not panic and did not need to: the assert is the
        // only thing that fires. That is the worse half of it, because egui emits each delta
        // exactly ONCE — see `absorb`, which exists for the same reason.
        frame.textures_delta.clear();
    }

    /// Paints the last painted frame's UI again, over `view`: a generated frame's
    /// (`Renderer::generate_frame`), which shows the same moment of the UI as the frame it follows.
    /// Uploads nothing — the textures are the last frame's. Nothing when no frame was painted yet.
    pub fn paint_again(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        target_size: [u32; 2],
    ) {
        let Some((jobs, pixels_per_point)) = self.last.take() else {
            return;
        };
        self.draw_jobs(
            device,
            queue,
            encoder,
            view,
            target_size,
            &jobs,
            pixels_per_point,
        );
        self.last = Some((jobs, pixels_per_point));
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_jobs(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        target_size: [u32; 2],
        jobs: &[egui::ClippedPrimitive],
        pixels_per_point: f32,
    ) {
        let screen_descriptor = ScreenDescriptor {
            size_in_pixels: target_size,
            pixels_per_point,
        };

        self.renderer
            .update_buffers(device, queue, encoder, jobs, &screen_descriptor);

        // -- EGUI ÇİZİCİSİNİ AKTİFLEŞTİR: Motorun Pass'inin Üzerine Ek Çizim Yapar --
        {
            let mut render_pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(&format!("Egui Render Pass #{}", self.frame_count)),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load, // Önceki çizimleri SİLME, ÜZERİNE Bindir!
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                // egui-wgpu 0.34's `render` wants a `RenderPass<'static>`.
                .forget_lifetime();

            self.renderer
                .render(&mut render_pass, jobs, &screen_descriptor);
        }
    }

    /// Take a frame that will never be painted: apply its texture deltas, drop the rest.
    ///
    /// The renderer skips a frame whenever the swapchain image cannot be acquired — an outdated
    /// surface, a resize in flight, a timeout — and the first frame of a freshly mapped window is
    /// the common case, not the rare one. But the egui frame for it has already run, and egui
    /// hands over each texture delta **once**: whoever holds that output owns the only copy of,
    /// say, the font atlas upload. Dropping it costs the atlas for the rest of the run (glyphs
    /// then paint as blank boxes) and, in a debug build, kills the process on epaint's assert.
    ///
    /// So the pixels are what a skipped frame skips — not the uploads.
    pub fn absorb(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, mut frame: EguiFrame) {
        for (id, image_deltas) in &frame.textures_delta.set {
            for image_delta in image_deltas {
                self.renderer
                    .update_texture(device, queue, *id, image_delta);
            }
        }
        // Nothing was painted this frame, so unlike `paint` there is no paint job left holding a
        // reference and the free list can go immediately.
        for id in &frame.textures_delta.free {
            self.renderer.free_texture(id);
        }
        frame.textures_delta.clear();
    }
}

#[cfg(test)]
mod screen_descriptor_tests {
    /// Source with its comments removed.
    ///
    /// A positive `contains` over raw source is satisfied by a **comment**, and every assertion that
    /// uses one exists because a line was deleted or made inert — the two states a comment cannot tell
    /// apart. Audited 2026-08-18 by commenting the guarded line out: four such tests across the
    /// workspace stayed green, this one among them.
    ///
    /// `//` preceded by `:` is left alone so a `https://` inside a string is not mistaken for the
    /// start of a comment. A trailing comment that *contains* the pattern is cut, which is the point.
    fn code_only(src: &str) -> String {
        src.lines()
            .map(|line| {
                let mut end = line.len();
                let bytes = line.as_bytes();
                let mut i = 0;
                while i + 1 < bytes.len() {
                    if bytes[i] == b'/' && bytes[i + 1] == b'/' && (i == 0 || bytes[i - 1] != b':')
                    {
                        end = i;
                        break;
                    }
                    i += 1;
                }
                &line[..end]
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// egui's screen descriptor must be sized from the render target, never from the window.
    ///
    /// The two agree until a resize, and then they do not: winit can deliver a redraw whose
    /// `inner_size()` is already the new size while the surface is still configured for the old
    /// one. egui emits a scissor for the new size, wgpu rejects the command encoder, and the editor
    /// dies —
    ///
    ///   Scissor Rect { w: 1904, h: 1028 } is not contained in the render target (948, 1028)
    ///
    /// — which is what a tiling window manager rearranging the desktop did to it. There is no unit
    /// test for "resize the window", so this pins the shape of the fix instead: the descriptor
    /// reads `target_size`, and the call site fills it from the acquired backbuffer.
    #[test]
    fn the_descriptor_is_sized_from_the_target_not_the_window() {
        let src = include_str!("egui_ctx.rs");
        // Comments cut as well as the test module: without that, replacing the assignment with
        // `size_in_pixels: [1, 1]` and leaving the old line as a comment kept this test green,
        // and the crash it documents was reachable underneath it. Measured 2026-08-18.
        let code = code_only(src.split("#[cfg(test)]").next().unwrap_or(""));
        assert!(
            code.contains("size_in_pixels: target_size"),
            "the screen descriptor must take the target's size"
        );
        assert!(
            !code.contains("size_in_pixels: [window.inner_size()"),
            "the window's size is not the target's size on the frame a resize lands"
        );

        let call_site = include_str!("windowed/event.rs");
        assert!(
            call_site.contains("[output.texture.width(), output.texture.height()]"),
            "the caller must measure the backbuffer it just acquired, not the window"
        );
    }
}

#[cfg(test)]
mod egui_frame_ownership_tests {
    /// Every egui frame the loop starts has to reach something that applies its texture deltas:
    /// [`super::EguiPainter::paint`] when the frame is painted, [`super::EguiPainter::absorb`] when the
    /// swapchain image could not be acquired and it is not.
    ///
    /// egui hands each delta over exactly **once**, so a dropped `FullOutput` is not a dropped
    /// frame — it is a font atlas that never reaches the GPU and never comes back. Debug builds
    /// said so and took the process with them (`TexturesDelta`'s `Drop` is a `debug_assert!`):
    /// measured, `cargo run -p demo --bin advanced_physics` died about a second after launch with
    /// "Dropped TexturesDelta with 1 unapplied deltas", because the first frame of a freshly
    /// mapped window is a skipped frame. Release builds did not panic and were worse off for it:
    /// the same loss is silent there, and the glyphs paint as blank boxes for the rest of the run.
    ///
    /// There is no unit test for "the surface went outdated" — the panic needs a real swapchain —
    /// so these pin the shape of the fix instead.
    #[test]
    fn the_skipped_frame_still_absorbs_its_egui_output() {
        let src = include_str!("windowed/event.rs");
        let skip = src
            .find("match at_the_display(|| acquire_backbuffer(renderer)) {")
            .expect("the frame loop still skips through acquire_backbuffer");
        let epilogue_end = src[skip..]
            .find("};")
            .expect("the skip epilogue is a block")
            + skip;
        let epilogue = &src[skip..epilogue_end];

        assert!(
            epilogue.contains(".absorb("),
            "the frame that is not painted still owns this frame's texture deltas — hand them \
             over before returning, or the atlas is gone and debug builds die on the assert"
        );
    }

    /// A draw that panics drops the egui frame it was going to paint. Unwinding through it must not
    /// panic a second time on epaint's "unapplied deltas" assert — that aborts the process, on the
    /// render thread, before the panic reaches the sync point. Reaching the assertion below is the
    /// test: an abort takes the whole test binary with it.
    #[test]
    fn a_frame_dropped_by_a_panic_is_not_a_second_panic() {
        let caught = std::panic::catch_unwind(|| {
            let mut textures_delta = egui::TexturesDelta::default();
            textures_delta.free.insert(egui::TextureId::Managed(7));
            let _frame = super::EguiFrame {
                paint_jobs: Vec::new(),
                textures_delta,
                pixels_per_point: 1.0,
            };
            panic!("the draw failed");
        });
        assert!(caught.is_err());
    }

    #[test]
    fn an_egui_frame_taken_by_value_is_cleared_before_it_drops() {
        let src = include_str!("egui_ctx.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or("");

        let takes_by_value = code.matches("mut frame: EguiFrame").count();
        let clears = code.matches("frame.textures_delta.clear();").count();
        assert_eq!(
            takes_by_value, clears,
            "every function that takes an EguiFrame by value ends up dropping it, and dropping an \
             unhandled TexturesDelta is the assert that killed the demos: clear it once its \
             contents have been applied"
        );
        assert!(
            clears >= 2,
            "both the painted and the unpainted path clear it"
        );
    }
}

#[cfg(test)]
mod font_tests {
    /// Those of `text` that the overlay's fonts draw as the empty box of a missing character, in either family.
    fn boxes(text: impl Iterator<Item = char>) -> Vec<char> {
        let context = egui::Context::default();
        context.set_fonts(super::overlay_fonts());
        let mut out = context.run_ui(egui::RawInput::default(), |_| {});
        out.textures_delta.clear();
        let families = [
            egui::FontId::proportional(14.0),
            egui::FontId::monospace(14.0),
        ];
        // By the picture each is laid out with: `has_glyph` says no of some that are drawn.
        context.fonts_mut(|fonts| {
            let mut picture = |font: &egui::FontId, c: char| {
                let laid = fonts.layout_no_wrap(c.to_string(), font.clone(), egui::Color32::WHITE);
                let uv = laid.rows[0].glyphs[0].uv_rect;
                (uv.min, uv.max)
            };
            let none = families.clone().map(|font| picture(&font, '\u{10FFFD}'));
            text.filter(|&c| (0..families.len()).any(|i| picture(&families[i], c) == none[i]))
                .collect()
        })
    }

    #[test]
    fn the_overlay_draws_turkish_and_arrows() {
        let text = "abcçdefgğhıijklmnoöprsştuüvyzABCÇDEFGĞHIİJKLMNOÖPRSŞTUÜVYZâîûÂÎÛ€“”‘’…–—•×°±≤≥→←↑↓↔▲▼▶●■◆✔✖⚠★";
        assert_eq!(String::from_iter(boxes(text.chars())), "");
        assert_eq!(
            boxes("a\u{10FFFC}".chars()),
            ['\u{10FFFC}'],
            "and says so of one it cannot"
        );
    }

    #[cfg(feature = "bundled-font")]
    #[test]
    fn with_the_engines_faces_it_draws_the_lira_sign() {
        assert_eq!(String::from_iter(boxes("₺₿⅓".chars())), "");
    }

    /// Every character of the editor's own lines is one its fonts have.
    #[test]
    fn the_editor_writes_nothing_its_fonts_cannot_draw() {
        fn lines(dir: &std::path::Path, out: &mut std::collections::BTreeSet<char>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return; // (the crate on its own, without the editor's sources beside it)
            };
            for path in entries.map(|e| e.expect("a file").path()) {
                if path.is_dir() {
                    lines(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).expect("a source file");
                    let code = text.lines().filter_map(|l| l.split("//").next());
                    // (joiners and variation selectors are no picture of their own)
                    out.extend(
                        code.flat_map(str::chars)
                            .filter(|&c| !c.is_ascii() && c != '\u{200D}' && c != '\u{FE0F}'),
                    );
                }
            }
        }
        let mut used = std::collections::BTreeSet::new();
        for editor in ["gizmo-editor", "gizmo-studio"] {
            let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
            lines(&crates.join(editor).join("src"), &mut used);
        }
        assert_eq!(String::from_iter(boxes(used.into_iter())), "");
    }
}
