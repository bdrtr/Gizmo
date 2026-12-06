#![deny(clippy::undocumented_unsafe_blocks)]
//! (`undocumented_unsafe_blocks` is a RATCHET: this crate carries no `unsafe` block, and the lint
//! keeps any future one honest — see docs/ENGINE.md.)
#![warn(missing_docs)]
//! (`missing_docs` is a RATCHET, not a suggestion: CI runs with `-D warnings`, so every public
//! item here carries a doc comment. This crate is Stage A; its documented surface is part of that.)

//! Ground a game owns in memory: its heights, the footprints levelled for its buildings, and the
//! layers painted on it — with no window and no GPU.
//!
//! A strategy game keeps its simulation on the ground: sight from higher ground, a bonus for
//! attacking downhill, a building that needs a level site. That simulation runs on a server with no
//! renderer, so the ground cannot live in the renderer; and it must be the ground the player sees,
//! so the renderer must draw this, not its own copy. This crate is the one copy, over
//! [`gizmo_math`] and [`gizmo_physics_core`] (for the collider, without its ECS) only:
//!
//! - [`TerrainGrid`]: where the samples are — `cols × rows`, a cell apart, centred on the field's
//!   origin, each cell two triangles along one diagonal ([`TerrainGrid::cell_corners`]).
//! - [`HeightField`]: heights in metres on a grid. [`height_at`](HeightField::height_at) is the
//!   plane of the drawn triangle, [`triangles`](HeightField::triangles) what is drawn,
//!   [`collider`](HeightField::collider) a heightfield split the same way: three views of one
//!   surface, which agree to the float.
//! - [`Flatten`]: a building's footprint levelled exactly, with a smooth band back to the ground
//!   around it ([`HeightField::flatten`]), reporting the [`SampleRegion`] it changed.
//! - [`GroundPaint`]: up to [`MAX_GROUND_LAYERS`] layer weights per sample, summing to one, painted
//!   with a [`Brush`] or by a rule.
//!
//! Drawing it is the renderer's: `gizmo_renderer::ground` turns a field and its paint into the
//! vertices of the engine's layered ground surface, and the facade re-exports both halves as
//! `gizmo::terrain`.
//!
//! **What an edit costs to redraw** (measured 2026-12-06, release, `zemin --test` and its window):
//! a 160 m × 160 m field at 2 m (81 × 81 samples) levels a footprint in ~2 µs, builds its painted,
//! smooth-shaded vertices in ~0.9 ms and its collider in ~3 µs; uploading the mesh, welded, takes
//! ~5 ms more. At 1 m (161 × 161): ~5 µs, ~3.5–4 ms and ~20 µs, and ~32 ms to upload welded (~11 ms
//! unwelded, `MeshData::changing`). So a field that size at 2 m is rebuilt whole after an edit; at
//! 1 m, or larger, a game draws it in pieces and rebuilds the pieces a [`SampleRegion`] touches.

mod error;
mod flatten;
mod grid;
mod height;
mod paint;

pub use error::TerrainError;
pub use flatten::{Flatten, Flattened, Level};
pub use grid::{SampleRegion, TerrainGrid};
pub use height::HeightField;
pub use paint::{Brush, BrushShape, GroundPaint, MAX_GROUND_LAYERS};
