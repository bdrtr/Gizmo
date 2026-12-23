#![warn(missing_docs)]
//! (`missing_docs` is a RATCHET — see the note in `gizmo-math`. This crate is at zero.)
#![deny(clippy::undocumented_unsafe_blocks)]
//! (`undocumented_unsafe_blocks` is a RATCHET: this crate carries no `unsafe` block without a
//! `// SAFETY:` line stating why it is sound, and the lint keeps it that way. Every crate in the
//! workspace except `gizmo-core` is at zero and denies it; `gizmo-core`'s ECS internals are the
//! measured remainder — see docs/ENGINE.md.)
//! **Experimental.** Flexbox UI *layout* and pointer *hit-testing* for the
//! Gizmo ECS — this crate computes geometry and interaction state, and draws
//! nothing at all.
//!
//! `gizmo-ui` builds on [`taffy`] for layout and integrates with the Gizmo ECS.
//! UI elements are entities carrying components such as [`Style`] (layout),
//! [`Node`] (computed geometry), [`BackgroundColor`] and [`Interaction`].
//! Spawn them via the [`NodeBundle`] and [`ButtonBundle`] bundles.
//!
//! [`taffy`] is an **implementation detail**: no taffy type appears in this
//! crate's API. [`Style`] is our own plain-old-data type built from [`Val`]
//! lengths and [`UiRect`]s, and it is translated into a taffy style in exactly
//! one place, inside [`UiContext`]. (Before 0.9 `Style` was a newtype that
//! deref'd to `taffy::style::Style`, and the prelude glob-re-exported taffy's
//! `style` and `geometry` modules; both are gone.)
//!
//! Add `UiPlugin` to an `App` to register the components and run the layout
//! and interaction systems each frame, or call [`register`] to do the same on a
//! bare `World`/`Schedule` without `gizmo-app`. Common types are re-exported
//! from the [`prelude`] module.
//!
//! (`UiPlugin` is behind the non-default `app` feature, so it is deliberately not
//! an intra-doc link here — the link would not resolve in a default `cargo doc`.)
//!
//! # What works
//!
//! Two systems, and they do what their names say:
//!
//! - `ui_layout_system` (`system.rs`) mirrors every entity carrying a [`Style`]
//!   into the layout tree held by [`UiContext`], computes layout for each root
//!   against the current `WindowInfo` size, and writes the result back into
//!   [`Node`] as **absolute** window-pixel `position` + `size` (ancestor offsets
//!   are accumulated; the engine's own locations are parent-relative). Entities
//!   that lose their [`Style`] have their layout node reclaimed.
//! - `ui_interaction_system` (`interaction.rs`) hit-tests the mouse position
//!   from `Input` against each [`Node`]'s half-open `[pos, pos + size)` box and
//!   sets [`Interaction`] to `None` / `Hovered` / `Pressed`.
//!
//! Around them since 2026-11-02: clicks ([`Clicked`]), keyboard and gamepad focus
//! ([`UiNavigation`]), clipping ([`ClipContent`]), layers ([`ZIndex`]), wheel scrolling
//! ([`Scroll`], driven by [`ui_scroll_system`]), a text field ([`TextInput`]) and drags
//! ([`Drag`], captured from press to release — inventory items, title bars) and sliders
//! ([`Slider`], dragged or stepped from the keyboard and gamepad), progress bars
//! ([`ProgressBar`]), on/off switches ([`Toggle`]) and select lists ([`Dropdown`]).
//!
//! The unit tests cover those, the layout write-back, node lifecycle, the [`Style`] → taffy
//! conversion, the hit-test predicate and the interaction state machine. That is the part you
//! can rely on.
//!
//! # What this crate does not do itself — and what now reads it
//!
//! **This crate still emits no vertices and no draw calls.** Its dependencies
//! are `gizmo-core`, `gizmo-math`, `taffy` and (optionally, `app` feature)
//! `gizmo-app` with default features off — no renderer, no `wgpu`. Grepping
//! `src/` for `wgpu`, `vertex`, `draw`, `shader`, `texture`, `font` or `glyph`
//! matches nothing but this paragraph.
//!
//! What changed on 2026-08-24 is that something else reads the output.
//! `gizmo-renderer` gained fonts, a glyph atlas and a `Text` component, and the
//! engine's facade paints what this crate computes: [`BackgroundColor`] becomes
//! a solid quad over the [`Node`]'s box, and a `Text` on the same entity is
//! placed in that box, its anchor choosing which corner. The bridge lives in the
//! facade and not here for a layering reason that will not change: this crate
//! sits **above** `gizmo-app`, so the renderer cannot see a [`Node`].
//!
//! Used standalone — [`register`] on a bare `World`, no engine renderer — this
//! crate is what it always was: geometry and hover state, and the drawing is
//! yours.
//!
//! Concretely still missing:
//!
//! - **No rich text, shaping, bidi or font fallback.** What the engine draws is one
//!   font per label (wrapping at the `Text`'s own `max_width`); a string longer than
//!   its box overflows it unless the box — or one above it — carries [`ClipContent`].
//! - **Layers, but no order within one.** [`ZIndex`] (inherited down the tree) paints and
//!   hit-tests layer by layer since 2026-11-02 — a panel in front hides the labels behind it and
//!   takes the pointer from them. Two overlapping nodes on the *same* layer still both report
//!   `Hovered`, and every background of a layer is painted before its labels.
//! - **Scrolling is the wheel, a scrollbar and a finger.** [`Scroll`]'s thumb is drawn and can be
//!   dragged, a finger on the content scrolls and flings it, and a focus moved by the keys is
//!   scrolled into view. [`Interaction`] itself is
//!   still a per-frame state, not an event stream.
//! - **No CSS Grid.** [`Style`] models the flexbox/block surface only; taffy's
//!   grid algorithm is compiled in but unreachable, because there is no way to
//!   express `display: grid` or a track template. The full list of taffy
//!   properties this crate does not model is in the [`Style`] docs.
//! - A UI entity whose `Parent` is *not* itself a styled UI entity gets no
//!   layout: root selection is "has no `Parent` component", and only styled
//!   parents get their children attached to the layout tree, so such a subtree
//!   is in no root's layout pass and its [`Node`] stays stale. Read from the
//!   code, not measured — no test covers it.
//!
//! # What it is good for, and what to use instead
//!
//! Under `gizmo-engine`, spawn a [`NodeBundle`] or [`ButtonBundle`], give it a
//! [`BackgroundColor`] and hang a `Text` on the same entity: the engine paints
//! both. `demo/src/bin/ui_layout.rs` is a row of buttons doing exactly that,
//! including one whose label is cut at its box's edge by [`ClipContent`].
//!
//! Standalone — [`register`] on a bare `World` with no engine renderer — use
//! this crate when you want box geometry and hover/press state solved for you
//! and you intend to do the drawing yourself: read [`Node`] and
//! [`BackgroundColor`] from your own render pass.
//!
//! For a **debug/editor** overlay — panels, sliders, an immediate-mode inspector
//! — the `egui` integration in `gizmo-engine` is still the shorter path, and it
//! does not go through this crate. What this one gives you that `egui` does not
//! is a UI made of ECS entities: a button is an entity, so it can carry your own
//! components and be driven by your own systems.
//!
//! Note that `gizmo-engine` enables its `ui` feature **by default**, so these
//! types arrive in `gizmo::prelude::*` whether or not you asked for them.
//!
//! # Stability
//!
//! Experimental, in the 0.x sense: expect the component set to change when
//! rendering lands (a `Text` component and a draw-list output are the obvious
//! additions). Nothing here is deprecated and nothing is scheduled for removal —
//! the label is about how much of a UI toolkit this is, not about its lifespan.
/// The UI components themselves: rectangles, styles, anchors — what a widget *is*.
pub mod components;
/// The layout pass: turns the component tree into resolved rectangles (taffy under the hood).
pub mod layout;
/// [`UiScale`]: every layout pixel times one factor.
pub mod scale;
pub use scale::{window_px_per_layout_px, UiScale};
/// Moving and fading boxes: [`UiTransform`], [`UiTween`].
pub mod animate;
pub use animate::{ui_tween_system, UiTransform, UiTween};
/// Bundles that spawn a complete widget in one call.
pub mod bundles;
/// Pointer hit-testing and the hover/press state a widget reads.
pub mod interaction;
/// The scheduled systems that run layout and interaction each frame.
pub mod system;
/// [`text_input::TextInput`] — a field the player types into.
pub mod text_input;
/// On-screen controls for touchscreens — [`VirtualStick`], [`VirtualButton`].
pub mod touch_controls;

pub use bundles::*;
pub use components::*;
use gizmo_core::system::{IntoSystemConfig, Schedule};
use gizmo_core::world::World;
pub use interaction::{
    layer_with, pointer_over_ui, ui_cursor_system, ui_double_click_system, ui_drag_system,
    ui_drop_system, ui_dropdown_system, ui_layer, ui_scroll_system, ui_slider_system,
    ui_toggle_system, ui_tooltip_system, UiNavigation,
};
pub use layout::*;
pub use text_input::{
    text_input_lines_system, text_input_pointer_system, text_input_scroll_system,
    text_input_system, CaretHit, EditKeys, FieldLayout, FieldMetrics, TextCaretClock, TextInput,
};
pub use touch_controls::{touch_controls_system, VirtualButton, VirtualStick};

/// Registers the UI components + [`UiContext`] resource and schedules the layout
/// and interaction systems on a [`World`]/[`Schedule`] directly.
///
/// This is the **dependency-light** entry point — it needs only `gizmo-core`, so
/// `gizmo-ui` works as a pure ECS-UI layer without `gizmo-app`. The `app`-feature
/// `UiPlugin` (feature `app`) is a thin wrapper over this.
pub fn register(world: &mut World, schedule: &mut Schedule) {
    world.register_component_type::<Style>();
    world.register_component_type::<Node>();
    world.register_component_type::<Interaction>();
    world.register_component_type::<Clicked>();
    world.register_component_type::<DoubleClicked>();
    world.register_component_type::<ClipContent>();
    world.register_component_type::<SidewaysKeys>();
    world.register_component_type::<ZIndex>();
    world.register_component_type::<Scroll>();
    world.register_component_type::<Drag>();
    world.register_component_type::<DropTarget>();
    world.register_component_type::<Tooltip>();
    world.register_component_type::<UiTransform>();
    world.register_component_type::<UiTween>();
    world.register_component_type::<Slider>();
    world.register_component_type::<ProgressBar>();
    world.register_component_type::<Toggle>();
    world.register_component_type::<Dropdown>();
    world.register_component_type::<VirtualStick>();
    world.register_component_type::<VirtualButton>();
    world.register_component_type::<text_input::TextInput>();
    world.register_component_type::<BackgroundColor>();
    world.register_component_type::<BorderColor>();
    world.register_component_type::<BorderRadius>();
    world.register_component_type::<BackgroundGradient>();
    world.register_component_type::<BoxShadow>();
    world.register_component_type::<ContentSize>();
    world.register_component_type::<BackdropBlur>();
    world.register_component_type::<UiRoot>();
    world.register_component_type::<SafeAreaRoot>();
    world.register_component_type::<UiCursor>();
    world.register_component_type::<Outline>();
    world.register_component_type::<BorderStyle>();
    world.register_component_type::<BorderArc>();

    world.insert_resource(UiContext::new());
    world.insert_resource(text_input::TextCaretClock::default());
    // Keyboard/gamepad navigation, off until a menu turns it on.
    let _ = world.get_resource_mut_or_default::<interaction::UiNavigation>();
    // What the cursor looks like over the UI, for the window (see `UiCursor`).
    let _ = world.get_resource_mut_or_default::<gizmo_core::window::HoverCursor>();
    // Ensure a WindowInfo exists so `ui_layout_system`'s `Res<WindowInfo>` always
    // resolves (a missing resource would skip the whole system). Under gizmo-app the
    // resize handler keeps this up to date; standalone users can set it directly.
    let _ = world.get_resource_mut_or_default::<gizmo_core::window::WindowInfo>();

    schedule.add_di_system(
        interaction::ui_scroll_system
            .into_config()
            .label("ui_scroll"),
    );
    schedule.add_di_system(
        system::ui_content_system
            .into_config()
            .label("ui_content")
            .before("ui_layout"),
    );
    schedule.add_di_system(
        animate::ui_tween_system
            .into_config()
            .label("ui_tween")
            .before("ui_layout"),
    );
    schedule.add_di_system(
        system::ui_layout_system
            .into_config()
            .label("ui_layout")
            .after("ui_scroll"),
    );
    schedule.add_di_system(
        interaction::ui_interaction_system
            .into_config()
            .label("ui_interaction")
            .after("ui_layout"),
    );
    schedule.add_di_system(
        interaction::ui_cursor_system
            .into_config()
            .label("ui_cursor")
            .after("ui_layout"),
    );
    schedule.add_di_system(
        touch_controls::touch_controls_system
            .into_config()
            .label("ui_touch_controls")
            .after("ui_layout"),
    );
    schedule.add_di_system(
        interaction::ui_dropdown_system
            .into_config()
            .label("ui_dropdown")
            .after("ui_interaction"),
    );
    schedule.add_di_system(
        interaction::ui_toggle_system
            .into_config()
            .label("ui_toggle")
            .after("ui_interaction"),
    );
    schedule.add_di_system(
        interaction::ui_double_click_system
            .into_config()
            .label("ui_double_click")
            .after("ui_interaction"),
    );
    schedule.add_di_system(
        interaction::ui_slider_system
            .into_config()
            .label("ui_slider")
            .after("ui_interaction"),
    );
    schedule.add_di_system(
        interaction::ui_drag_system
            .into_config()
            .label("ui_drag")
            .after("ui_interaction"),
    );
    schedule.add_di_system(
        interaction::ui_tooltip_system
            .into_config()
            .label("ui_tooltip")
            .after("ui_interaction"),
    );
    schedule.add_di_system(
        interaction::ui_drop_system
            .into_config()
            .label("ui_drop")
            .after("ui_drag"),
    );
    schedule.add_di_system(
        text_input::text_input_system
            .into_config()
            .label("ui_text_input")
            .after("ui_interaction"),
    );
    schedule.add_di_system(
        text_input::text_input_pointer_system
            .into_config()
            .label("ui_text_input_pointer")
            .after("ui_text_input"),
    );
    schedule.add_di_system(
        text_input::text_input_lines_system
            .into_config()
            .label("ui_text_input_lines")
            .after("ui_text_input_pointer"),
    );
    schedule.add_di_system(
        text_input::text_input_scroll_system
            .into_config()
            .label("ui_text_input_scroll")
            .after("ui_text_input_lines"),
    );
}

/// Plugin that registers the UI components and schedules the layout and
/// interaction systems (via [`register`]). Requires the `app` feature.
#[cfg(feature = "app")]
pub struct UiPlugin;

#[cfg(feature = "app")]
impl gizmo_app::Plugin for UiPlugin {
    fn build(&self, app: &mut dyn gizmo_app::AppLike) {
        let app = app.parts_mut();
        // Per-frame, not per fixed step. Layout resolves against the window size and
        // interaction reads the mouse position — both are presentation state refreshed once
        // per rendered frame. On the fixed-timestep schedule these ran `0..N` times per
        // frame depending on the physics accumulator, so with vsync off a hover would
        // register on roughly one frame in ten and a resize could take several frames to
        // reflow. Neither has anything to do with the simulation rate.
        register(&mut *app.world, &mut *app.update_schedule);
    }
}

/// Re-exports of the most commonly used UI types.
///
/// Everything here is defined by this crate. `taffy`'s style and geometry
/// modules used to be glob-re-exported from this prelude, which made a
/// third-party layout engine part of the public API; the POD [`Style`] type
/// replaced them and the globs are gone.
pub mod prelude {
    #[cfg(feature = "app")]
    pub use crate::UiPlugin;
    pub use crate::{
        bundles::{ButtonBundle, NodeBundle},
        components::{
            AlignContent, AlignItems, AlignSelf, BackgroundColor, Clicked, ClipContent, Display,
            DoubleClicked, Drag, Dropdown, FlexDirection, FlexWrap, Interaction, JustifyContent,
            Node, PositionType, ProgressBar, Scroll, Slider, Style, Toggle, UiRect, UiRoot, Val,
            ZIndex,
        },
    };
}
