#![deny(clippy::undocumented_unsafe_blocks)]
//! (`undocumented_unsafe_blocks` is a RATCHET: this crate carries no `unsafe` block, and the lint
//! keeps any future one honest — see docs/ENGINE.md.)
#![warn(missing_docs)]
//! (`missing_docs` is a RATCHET, not a suggestion: CI runs with `-D warnings`, so every public
//! item here carries a doc comment. This crate is Stage A; its documented surface is part of that.)

//! The shared skeleton of a real-time strategy game: selecting units, storing control groups,
//! giving orders and placing buildings.
//!
//! Every strategy game needs these, and none of them is about drawing: they are rules over where
//! things are on the screen and what the player pressed. So this crate is pure logic over
//! [`gizmo_math`] and [`gizmo_core`] — no window, renderer or camera — and every rule is tested
//! without a GPU. The facade's `gizmo::rts` is the other half: it reads `Input` and the camera,
//! feeds [`RtsController`] each frame and draws selection rings, health bars and the box.
//!
//! - [`gesture`]: one press of the select button as a click, a double click or a box.
//! - [`selection`]: [`Selectable`], the [`Selection`] resource, and the picking rules.
//! - [`groups`]: the ten [`ControlGroups`].
//! - [`order`]: [`OrderRequest`] — what the player pointed at, before the game decides what it
//!   means — and the [`ArmedCommand`] a command button sets.
//! - [`placement`]: the [`PlacementGrid`] of free and taken cells, footprints that snap to it, and
//!   lines of pieces laid by a drag (walls, fences, roads).
//! - [`spatial`]: the [`PointGrid`] — "the nearest enemy within 10 m" without a physics body.
//! - [`formation`]: a group ordered as one — each member's slot, front rank first, and the group's
//!   pace.
//! - [`graph`]: networks of places — the [`Graph`] of roads or rails: what is connected to what,
//!   and the shortest line.
//! - [`rail`]: track on the grid and the wagons on it — the [`RailNetwork`]'s switches and
//!   stretches, and [`RailTraffic`]: routes, block signalling, wagons that never meet head on.
//! - [`sight`]: what each player sees — the [`SightGrid`] of unexplored, explored and visible
//!   cells under a fog of war, fed the players' eyes each sight update.
//! - [`minimap`]: the minimap as pixels — the [`MinimapArea`] between a rectangle of the ground and
//!   a canvas, both ways, and the [`MinimapCanvas`] painted in layers: the ground, who holds what,
//!   the fog, icons and the camera's view.
//! - [`controller`]: [`RtsController`], all of the above as one function of one frame.
//!
//! The engine does not decide what an order *does*. A right click is an [`OrderKind::Smart`]
//! order at a target; the game turns it into "gather", "attack" or "move", through its own
//! commands. That is also where a deterministic simulation draws its line: these types are
//! input, never simulation state.

pub mod controller;
pub mod formation;
pub mod gesture;
pub mod graph;
pub mod groups;
pub mod minimap;
pub mod order;
pub mod placement;
pub mod rail;
pub mod selection;
pub mod sight;
pub mod spatial;
pub mod touch;

pub use controller::{RtsController, RtsFrame, RtsInput, RtsState};
pub use gesture::{Gesture, PointerGesture};
pub use graph::Graph;
pub use groups::{ControlGroups, GROUP_COUNT};
pub use minimap::{CellLayout, MinimapArea, MinimapCanvas, MinimapView};
pub use order::{ArmedCommand, OrderKind, OrderRequest, OrderTarget};
pub use placement::{
    line_cells, CellRect, Footing, LineConfirmed, PlacementConfirmed, PlacementGrid, Placing,
};
pub use rail::{Going, RailNetwork, RailTraffic};
pub use selection::{Candidate, SelectMode, Selectable, Selection};
pub use sight::{SightGrid, SightRelief, SightSource, SightState};
pub use spatial::PointGrid;
pub use touch::{Finger, TouchFrame, TouchGesture, TouchGestures, Trace};

/// The common types, for `use gizmo_rts::prelude::*`.
pub mod prelude {
    pub use crate::{
        ArmedCommand, Candidate, ControlGroups, Footing, OrderKind, OrderRequest, OrderTarget,
        PlacementConfirmed, PlacementGrid, Placing, RtsController, RtsFrame, RtsInput, RtsState,
        SelectMode, Selectable, Selection,
    };
}
