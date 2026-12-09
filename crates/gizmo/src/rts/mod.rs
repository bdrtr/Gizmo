//! A strategy game's selection, control groups, orders and building placement.
//!
//! The rules are the [`gizmo_rts`] crate's, re-exported here whole: pure functions of what is on
//! screen and what was pressed, with no window or GPU. This module is the half that touches the
//! engine (with the `render`, `physics` and `ui` features):
//!
//! - [`rts_frame`] reads [`Input`](crate::core::input::Input) and the camera, runs
//!   [`RtsController`] on every [`Selectable`] entity, and returns the frame's [`RtsFrame`] — the
//!   orders the player gave and the building they put down. The game turns those into its own
//!   commands; nothing here moves a unit.
//! - [`rts_overlays`] draws what the player needs to see: a ring under each selected entity, a
//!   [`HealthBar`] over it, the box being dragged and the ghost of a building being placed. An
//!   entity hidden by `IsHidden` (itself or an ancestor) gets neither, and [`rts_frame`] does not
//!   let it be clicked or boxed: what a player cannot see, the player cannot pick.
//! - [`sight_to_fog_of_war`] (with `render`) draws one player's [`SightGrid`] as the renderer's
//!   fog of war.
//! - The minimap ([`minimap_spawn`], [`minimap_paint`], [`minimap_input`], [`minimap_show`]): a
//!   [`MinimapCanvas`] the game paints, shown as a UI node, the camera's view outlined on it
//!   ([`camera_footprint`]), a click on it a world point to look at or order to — and not a click on
//!   the world.
//!
//! ```no_run
//! # use gizmo::prelude::*;
//! # use gizmo::rts::{rts_frame, rts_overlays, rts_setup, OrderKind};
//! # fn frame(world: &mut World, dt: f32) {
//! // Once, after the world is built:
//! rts_setup(world);
//! // Every frame, before the game's own update:
//! let frame = rts_frame(world, dt);
//! for order in &frame.orders {
//!     // e.g. Smart at the ground: walk there; Smart at a tree: gather it.
//! }
//! rts_overlays(world);
//! # }
//! ```

pub use gizmo_rts::*;

#[cfg(feature = "render")]
mod fog;
#[cfg(feature = "render")]
pub use fog::sight_to_fog_of_war;

#[cfg(all(feature = "render", feature = "physics", feature = "ui"))]
mod frame;
#[cfg(all(feature = "render", feature = "physics", feature = "ui"))]
mod minimap_widget;
#[cfg(all(feature = "render", feature = "physics", feature = "ui"))]
mod overlay;

#[cfg(all(feature = "render", feature = "physics", feature = "ui"))]
pub use frame::{ground_under_cursor, rts_frame, rts_setup, under_pointer, RtsBindings, RtsTouch};
#[cfg(all(feature = "render", feature = "physics", feature = "ui"))]
pub use minimap_widget::{
    camera_footprint, minimap_image, minimap_input, minimap_paint, minimap_place, minimap_show,
    minimap_spawn, Minimap, MinimapPointer,
};
#[cfg(all(feature = "render", feature = "physics", feature = "ui"))]
pub use overlay::{rts_overlays, BarMode, HealthBar, RingColour, RtsStyle};
