//! The ground a game owns: its heights, the footprints levelled for its buildings, the layers
//! painted on it — and, with the `render` feature, the layered surface that draws it.
//!
//! The ground itself is the [`gizmo_terrain`] crate's, re-exported here whole: a [`HeightField`] and
//! a [`GroundPaint`] in memory, with no window or GPU, so a simulation on a server keeps it beside its
//! units. Its [`collider`](HeightField::collider) is a heightfield of the same triangles. The drawing
//! half is `gizmo_renderer::ground`, re-exported here too: [`GroundSurface`] (register it with
//! `Renderer::add_ground_surface`), [`ground_material`] and [`ground_mesh`]
//! ([`ground_mesh_changing`] for one edited in play).
//!
//! ```no_run
//! # use gizmo::prelude::*;
//! # use gizmo::terrain::*;
//! # fn spawn(world: &mut World, surface: gizmo::renderer::custom_material::SurfaceId) -> Result<(), Box<dyn std::error::Error>> {
//! let grid = TerrainGrid::spanning(160.0, 160.0, 2.0)?;
//! let mut field = HeightField::from_fn(grid, |p| 6.0 * (p.x * 0.04).sin() * (p.y * 0.03).cos())?;
//! let house = field.flatten(&Flatten::footprint(Vec2::new(12.0, -8.0), Vec2::new(8.0, 6.0)).falloff(6.0)).expect("on the map");
//! // The house stands at `house.level`; rebuild what `house.changed` touches.
//! let paint = GroundPaint::new(grid, 3)?;
//! world.spawn_bundle((
//!     Transform::new(Vec3::ZERO),
//!     GlobalTransform::default(),
//!     ground_mesh(&field, Some(&paint), GroundNormals::Smooth),
//!     ground_material(surface, ["grass.jpg", "dirt.jpg", "rock.jpg"]),
//!     MeshRenderer::new(),
//!     field.collider(),
//!     gizmo::physics::RigidBody::new_static(),
//! ));
//! # Ok(()) }
//! ```

pub use gizmo_terrain::*;

#[cfg(feature = "render")]
pub use gizmo_renderer::ground::{
    ground_material, ground_mesh, ground_mesh_changing, ground_vertices, paint_colour, GroundError,
    GroundLayer, GroundNormals, GroundSurface, HeightCover, Variation,
};
