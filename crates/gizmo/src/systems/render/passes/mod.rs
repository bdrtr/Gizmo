//! Render-pass recorders extracted from `default_render_pass` (Tier 3 round-2: mega-fn
//! split, then one-file-per-pass). Every recorder is side-effect-only: it records commands
//! into the encoder and returns nothing. Splitting the former 931-line `passes.rs` into one
//! file per pass keeps the render path navigable — pure moves, no behaviour change.

mod forward;
mod geometry;
pub(crate) mod plan;
mod screen_space;
mod shadow;
mod ssao;
mod taa;

pub(super) use self::forward::record_forward_and_fluid;
pub(super) use self::geometry::{record_backs, record_deferred_geometry};
#[cfg(not(gizmo_forward_only))]
pub(super) use self::geometry::{record_live_sun, record_surfaces};
pub(super) use self::screen_space::record_screen_space_effects;
#[cfg(test)]
pub(super) use self::shadow::EVERY_CASTER;
pub(super) use self::shadow::{record_rain_map, record_shadow_passes, Cascades};
pub(super) use self::ssao::record_ssao;
pub(super) use self::taa::{advance_taa, record_debug_lines, record_taa};
