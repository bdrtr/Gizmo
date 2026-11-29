//! Orders as the player gives them, before the game decides what they mean.
//!
//! The engine does not know what "gather" or "build" is. It knows that the player pointed at the
//! ground or at a thing with some units selected, and whether a command from the game's command
//! grid was armed first. The game turns an [`OrderRequest`] into its own commands — a right click
//! on a tree is "gather" for a villager and "move" for a knight.

use gizmo_core::Entity;
use gizmo_math::Vec3;

/// What an order points at.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum OrderTarget {
    /// A point on the ground, world space.
    Ground(Vec3),
    /// A selectable thing under the pointer.
    Entity(Entity),
}

/// What kind of order it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OrderKind {
    /// The context order (a right click): the game reads it from the target.
    Smart,
    /// A command the game armed with [`ArmedCommand`] (from its command grid or a hotkey), then
    /// aimed with a click. The number is the game's own.
    Command(u32),
    /// Stop at once; no target.
    Stop,
}

/// An order for the units that were selected when it was given (an event).
#[derive(Clone, Debug, PartialEq)]
pub struct OrderRequest {
    /// The selection at the moment of the order, in selection order.
    pub units: Vec<Entity>,
    /// What kind of order.
    pub kind: OrderKind,
    /// `None` only for [`OrderKind::Stop`].
    pub target: Option<OrderTarget>,
    /// Shift was held: append to the units' order queue instead of replacing it.
    pub queued: bool,
}

/// A command waiting for its target (a resource): set it when the player presses a command
/// button that needs aiming, and the next left click on the ground or a thing fires it as
/// [`OrderKind::Command`]. A right click or Escape disarms it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArmedCommand(pub Option<u32>);
