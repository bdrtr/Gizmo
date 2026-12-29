//! The engine's layered ground: painted texture layers on a [`HeightField`], drawn as a surface the
//! engine lights.
//!
//! The field and its paint are the game's, in memory ([`gizmo_terrain`]); this is the drawing half:
//!
//! - [`GroundSurface`] describes the look — the layers (up to [`MAX_GROUND_LAYERS`]), how large a
//!   texture is in the world, which layers are read triplanar, varied, or laid by height — and
//!   [`Renderer::add_ground_surface`](crate::Renderer::add_ground_surface) registers it in one call.
//! - [`ground_material`] is the [`MaterialDesc`] that draws a mesh with it: the surface and its
//!   textures, one per layer, in layer order.
//! - [`ground_mesh`] is the mesh ([`ground_mesh_changing`] for a ground edited in play): the field's triangles — the ones its `height_at` and its
//!   collider are — with the paint's weights in the vertex colour.
//!
//! ```no_run
//! # fn setup(renderer: &mut gizmo_renderer::Renderer) -> Result<(), Box<dyn std::error::Error>> {
//! use gizmo_math::Vec2;
//! use gizmo_renderer::ground::{ground_material, ground_mesh, GroundLayer, GroundNormals, GroundSurface};
//! use gizmo_terrain::{Brush, GroundPaint, HeightField, TerrainGrid};
//!
//! let look = GroundSurface::new([GroundLayer::new(0.95), GroundLayer::new(0.9), GroundLayer::new(0.8).triplanar()]);
//! let surface = renderer.add_ground_surface("ground", &look)?;
//! let material = ground_material(surface, ["grass.jpg", "dirt.jpg", "rock.jpg"]);
//!
//! let grid = TerrainGrid::spanning(160.0, 160.0, 2.0)?;
//! let field = HeightField::from_fn(grid, |p| 4.0 * (p.x * 0.05).sin())?;
//! let mut paint = GroundPaint::new(grid, 3)?;
//! paint.brush(1, &Brush::path(vec![Vec2::new(-80.0, 0.0), Vec2::new(80.0, 10.0)], 3.0));
//! let mesh = ground_mesh(&field, Some(&paint), GroundNormals::Smooth);
//! // spawn `mesh`, `material`, a `MeshRenderer` and `field.collider()` on one entity.
//! # Ok(()) }
//! ```

use gizmo_math::Vec3;
use gizmo_terrain::{GroundPaint, HeightField, MAX_GROUND_LAYERS};

use crate::components::{MaterialDesc, MaterialMaps, MaterialType, MeshData};
use crate::custom_material::{SurfaceError, SurfaceId};
use crate::gpu_types::Vertex;

/// The template [`GroundSurface::wgsl`] fills in.
const TEMPLATE: &str = include_str!("shaders/ground.wgsl");

/// One layer of a [`GroundSurface`]: how it is read and how rough it is. Its texture is the
/// material's surface texture of the same index ([`ground_material`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroundLayer {
    /// Its roughness, `0..=1`.
    pub roughness: f32,
    /// Read from the sides as well as from above, by the slope: for rock and cliffs. A triplanar
    /// layer is read at one scale; the others at two.
    pub triplanar: bool,
    /// Wide light and dark patches over it, if any.
    pub variation: Option<Variation>,
}

impl GroundLayer {
    /// A layer of this roughness, read from above at two scales, with no variation.
    #[must_use]
    pub fn new(roughness: f32) -> Self {
        Self {
            roughness,
            triplanar: false,
            variation: None,
        }
    }

    /// Read triplanar instead: from the sides as well, by the slope.
    #[must_use]
    pub fn triplanar(mut self) -> Self {
        self.triplanar = true;
        self
    }

    /// With wide light and dark patches.
    #[must_use]
    pub fn with_variation(mut self, variation: Variation) -> Self {
        self.variation = Some(variation);
        self
    }
}

/// Wide, slow patches over a layer — grass that is lusher here and drier there — from another
/// layer's texture read very large: its brightness from 0.25 to 0.65 (as encoded) takes the layer
/// from `dark` to `light` times its own colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Variation {
    /// The layer whose texture is read for the patches.
    pub source: u32,
    /// How many times larger than the ground's tile it is read: 0.031 is one repeat every 32 tiles.
    pub scale: f32,
    /// The darkest the layer gets, a multiplier.
    pub dark: f32,
    /// The lightest.
    pub light: f32,
}

impl Variation {
    /// Patches from `source`'s texture, 32 tiles across, from 0.75 to 1.2 of the layer's colour.
    #[must_use]
    pub fn from_layer(source: u32) -> Self {
        Self {
            source,
            scale: 0.031,
            dark: 0.75,
            light: 1.2,
        }
    }
}

/// One layer laid over others by height, in the shader, between two heights in metres: sand on a
/// shore (full below the water line, none a metre above), snow on peaks (`full_at` above
/// `none_at`). Smooth between the two; the layers it replaces give it their weight.
#[derive(Clone, Debug, PartialEq)]
pub struct HeightCover {
    /// The layer laid.
    pub layer: u32,
    /// Where it is all that is left of the layers it replaces.
    pub full_at: f32,
    /// Where it is none of it.
    pub none_at: f32,
    /// The layers it covers; the others (rock under a beach) show through.
    pub replaces: Vec<u32>,
}

/// How a painted ground looks: its layers, in texture order, and how they are read. Registered with
/// [`Renderer::add_ground_surface`](crate::Renderer::add_ground_surface).
#[derive(Clone, Debug, PartialEq)]
pub struct GroundSurface {
    /// The layers, `1..=MAX_GROUND_LAYERS` of them. Layer `i` is texture `i` and paint layer `i`.
    pub layers: Vec<GroundLayer>,
    /// How many metres of the world one texture covers.
    pub tile: f32,
    /// The second scale each non-triplanar layer is read at, against visible tiling: 0.23 is about
    /// four times larger.
    pub far_scale: f32,
    /// How much of the second scale is mixed in, `0..=1`.
    pub far_mix: f32,
    /// A layer laid by height, if any.
    pub cover: Option<HeightCover>,
}

/// Why a [`GroundSurface`] could not be registered.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum GroundError {
    /// No layer, or more than [`MAX_GROUND_LAYERS`].
    Layers(usize),
    /// A [`Variation`] or [`HeightCover`] names a layer the ground does not have.
    NoSuchLayer(u32),
    /// A number that is not finite, or a tile that is not positive.
    Setting(&'static str),
    /// The shader did not compose — the engine's error, which the tests are there to catch.
    Surface(SurfaceError),
}

impl std::fmt::Display for GroundError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Layers(n) => write!(
                f,
                "a ground has 1 to {MAX_GROUND_LAYERS} layers; this one has {n}"
            ),
            Self::NoSuchLayer(layer) => write!(
                f,
                "a ground setting names layer {layer}, which the ground does not have"
            ),
            Self::Setting(what) => write!(f, "the ground's {what} is not a usable number"),
            Self::Surface(e) => write!(f, "the ground surface: {e}"),
        }
    }
}

impl std::error::Error for GroundError {}

impl From<SurfaceError> for GroundError {
    fn from(e: SurfaceError) -> Self {
        Self::Surface(e)
    }
}

impl GroundSurface {
    /// These layers, a texture every 4 m, the second scale 0.23 mixed in at 0.35, nothing laid by
    /// height — `dunya`'s measured settings.
    #[must_use]
    pub fn new(layers: impl IntoIterator<Item = GroundLayer>) -> Self {
        Self {
            layers: layers.into_iter().collect(),
            tile: 4.0,
            far_scale: 0.23,
            far_mix: 0.35,
            cover: None,
        }
    }

    /// With one texture covering `metres`.
    #[must_use]
    pub fn with_tile(mut self, metres: f32) -> Self {
        self.tile = metres;
        self
    }

    /// With `cover` laid by height.
    #[must_use]
    pub fn with_cover(mut self, cover: HeightCover) -> Self {
        self.cover = Some(cover);
        self
    }

    /// The surface's WGSL: `fn material_surface` for these settings, as
    /// [`Renderer::add_ground_surface`](crate::Renderer::add_ground_surface) composes it.
    ///
    /// # Errors
    ///
    /// When a setting is out of range: see [`GroundError`].
    pub fn wgsl(&self) -> Result<String, GroundError> {
        let n = self.layers.len();
        if n == 0 || n > MAX_GROUND_LAYERS as usize {
            return Err(GroundError::Layers(n));
        }
        let layer = |l: u32| {
            if (l as usize) < n {
                Ok(l)
            } else {
                Err(GroundError::NoSuchLayer(l))
            }
        };
        let number = |v: f32, what| {
            if v.is_finite() {
                Ok(v)
            } else {
                Err(GroundError::Setting(what))
            }
        };
        if !(self.tile > 0.0 && self.tile.is_finite()) {
            return Err(GroundError::Setting("tile"));
        }
        let settings = format!(
            "const TILE: f32 = {:?};\nconst FAR: f32 = {:?};\nconst FAR_MIX: f32 = {:?};",
            self.tile,
            number(self.far_scale, "far scale")?,
            number(self.far_mix, "far mix")?.clamp(0.0, 1.0),
        );

        let mut cover = String::new();
        if let Some(c) = &self.cover {
            let laid = layer(c.layer)?;
            let (full, none) = (
                number(c.full_at, "cover's full height")?,
                number(c.none_at, "cover's none height")?,
            );
            if full == none {
                return Err(GroundError::Setting("cover's heights, which are equal"));
            }
            cover.push_str(&format!(
                "let c = cover(p.y, {none:?}, {full:?});\n    var moved = 0.0;\n"
            ));
            for &r in &c.replaces {
                let r = layer(r)?;
                if r != laid {
                    cover.push_str(&format!(
                        "    moved += w[{r}] * c;\n    w[{r}] = w[{r}] * (1.0 - c);\n"
                    ));
                }
            }
            cover.push_str(&format!("    w[{laid}] += moved;"));
        }

        let mut layers = String::new();
        for (i, l) in self.layers.iter().enumerate() {
            let read = if l.triplanar {
                format!("triplanar({i}, planes)")
            } else {
                format!("two_scales({i}, uv, dx, dy)")
            };
            let varied = match l.variation {
                Some(v) => format!(
                    " * variation({}, uv, dx, dy, {:?}, {:?}, {:?})",
                    layer(v.source)?,
                    number(v.scale, "variation's scale")?,
                    number(v.dark, "variation's dark")?,
                    number(v.light, "variation's light")?,
                ),
                None => String::new(),
            };
            let roughness = number(l.roughness, "roughness")?.clamp(0.0, 1.0);
            layers.push_str(&format!(
                "if (w[{i}] > SEEN) {{\n        colour += {read}{varied} * w[{i}];\n    }}\n    rough += {roughness:?} * w[{i}];\n    total += w[{i}];\n    "
            ));
        }

        Ok(TEMPLATE
            .replace("// @settings", &settings)
            .replace("// @cover", &cover)
            .replace("// @layers", &layers))
    }
}

/// The material that draws a mesh with the ground `surface` ([`Renderer::add_ground_surface`](crate::Renderer::add_ground_surface)'s
/// id): white, metal-free, its textures one per layer in layer order — what the shader reads as the
/// array at binding 5. They are drawn at the size of the largest, so give them one size; colours,
/// read as sRGB.
#[must_use]
pub fn ground_material<S: Into<String>>(
    surface: SurfaceId,
    textures: impl IntoIterator<Item = S>,
) -> MaterialDesc {
    let mut material = MaterialDesc::new()
        .with_pbr(gizmo_math::Vec4::ONE, 0.9, 0.0)
        .with_maps(MaterialMaps::default().with_surface(textures));
    material.material_type = MaterialType::CustomSurface(surface);
    material
}

/// How a ground mesh is lit across its triangles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GroundNormals {
    /// Each triangle by its own normal: a faceted, low-poly ground.
    Faceted,
    /// Each sample by the slope around it ([`HeightField::sample_normal`]), blended across the
    /// triangles: smooth ground. Its vertices are shared, one a sample.
    Smooth,
}

/// The paint's weights as the ground surface reads them from a vertex colour: layers 1 to 4 in red,
/// green, blue and alpha; layer 0 is what they leave.
#[must_use]
pub fn paint_colour(weights: &[f32]) -> [f32; 4] {
    let at = |i: usize| weights.get(i).copied().unwrap_or(0.0);
    [at(1), at(2), at(3), at(4)]
}

/// The ground's mesh: `field`'s triangles ([`HeightField::triangles`]: the surface its `height_at`
/// and its collider are), in the field's own frame — centred on its origin — with `paint`'s weights
/// in the vertex colours ([`paint_colour`]; all layer 0 without paint) and the UV the position in
/// metres (`x`, `z`), which the ground surface does not read.
///
/// # Panics
///
/// When `paint` is on another grid than `field`.
#[must_use]
pub fn ground_vertices(
    field: &HeightField,
    paint: Option<&GroundPaint>,
    normals: GroundNormals,
) -> Vec<Vertex> {
    let grid = field.grid();
    same_grid(field, paint);
    let mut out = Vec::with_capacity((grid.cols() as usize - 1) * (grid.rows() as usize - 1) * 6);
    for row in 0..grid.rows() - 1 {
        for col in 0..grid.cols() - 1 {
            for tri in grid.cell_corners(col, row) {
                let p = tri.map(|(c, r)| field.position(c, r));
                let face = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or(Vec3::Y);
                for &(c, r) in &tri {
                    let normal = match normals {
                        GroundNormals::Faceted => face,
                        GroundNormals::Smooth => field.sample_normal(c, r),
                    };
                    out.push(corner(field, paint, (c, r), normal));
                }
            }
        }
    }
    out
}

/// The vertex of a sample.
fn corner(
    field: &HeightField,
    paint: Option<&GroundPaint>,
    (col, row): (u32, u32),
    normal: Vec3,
) -> Vertex {
    let p = field.position(col, row);
    Vertex {
        position: p.to_array(),
        color: paint.map_or([0.0; 4], |paint| paint_colour(paint.weights(col, row))),
        normal: normal.to_array(),
        tex_coords: [p.x, p.z],
        ..Default::default()
    }
}

fn same_grid(field: &HeightField, paint: Option<&GroundPaint>) {
    if let Some(p) = paint {
        assert_eq!(
            p.grid(),
            field.grid(),
            "the paint is on another grid than the field"
        );
    }
}

/// The ground's mesh to draw: [`ground_vertices`]' triangles, a [`Smooth`](GroundNormals::Smooth) one's with a
/// vertex a sample and [indices](MeshData::with_indices), where the list has six. Analysed on upload like any
/// mesh that stays, with a coarser one for far away; a ground changed while the game runs is better as
/// [`ground_mesh_changing`].
///
/// # Panics
///
/// When `paint` is on another grid than `field`.
#[must_use]
pub fn ground_mesh(
    field: &HeightField,
    paint: Option<&GroundPaint>,
    normals: GroundNormals,
) -> MeshData {
    match normals {
        GroundNormals::Faceted => MeshData::new(ground_vertices(field, paint, normals)),
        GroundNormals::Smooth => {
            let (vertices, indices) = shared(field, paint);
            MeshData::new(vertices).with_indices(indices)
        }
    }
}

/// [`ground_mesh`] for a ground dug, raised or painted while the game runs, made again after each edit: drawn the
/// same, but uploaded as given ([`MeshData::changing`]), without the coarser one far away.
///
/// Measured 2026-12-29, 160 m × 160 m at a sample a metre on an RTX 3050 laptop, made and uploaded: 2.3 ms, where
/// [`ground_mesh`] takes 15 and the triangle list 26.
///
/// # Panics
///
/// When `paint` is on another grid than `field`.
#[must_use]
pub fn ground_mesh_changing(
    field: &HeightField,
    paint: Option<&GroundPaint>,
    normals: GroundNormals,
) -> MeshData {
    match normals {
        GroundNormals::Faceted => MeshData::changing(ground_vertices(field, paint, normals)),
        GroundNormals::Smooth => {
            let (vertices, indices) = shared(field, paint);
            MeshData::changing(vertices).with_indices(indices)
        }
    }
}

/// A smooth ground's vertices, one a sample row by row, and its triangles' corners among them.
fn shared(field: &HeightField, paint: Option<&GroundPaint>) -> (Vec<Vertex>, Vec<u32>) {
    same_grid(field, paint);
    let grid = field.grid();
    let (cols, rows) = (grid.cols(), grid.rows());
    let vertices = (0..rows)
        .flat_map(|row| (0..cols).map(move |col| (col, row)))
        .map(|(col, row)| corner(field, paint, (col, row), field.sample_normal(col, row)))
        .collect();
    let mut indices = Vec::with_capacity((cols as usize - 1) * (rows as usize - 1) * 6);
    for row in 0..rows - 1 {
        for col in 0..cols - 1 {
            for tri in grid.cell_corners(col, row) {
                indices.extend(tri.map(|(c, r)| r * cols + c));
            }
        }
    }
    (vertices, indices)
}

impl crate::Renderer {
    /// Registers the ground `surface` describes and returns its id, for [`ground_material`]: a solid
    /// surface ([`add_solid_surface_material`](Self::add_solid_surface_material)), which never cuts,
    /// so its shadow and depth prepass skip its function.
    ///
    /// # Errors
    ///
    /// [`GroundError`] for a setting out of range; [`GroundError::Surface`] if the shader does not
    /// compose, which is the engine's bug.
    pub fn add_ground_surface(
        &mut self,
        label: &str,
        surface: &GroundSurface,
    ) -> Result<SurfaceId, GroundError> {
        let wgsl = surface.wgsl()?;
        Ok(self.add_solid_surface_material(label, &wgsl)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_math::Vec2;
    use gizmo_terrain::{Brush, TerrainGrid};

    /// All five layers, every kind: two scales, triplanar, varied, laid by height.
    fn every_kind() -> GroundSurface {
        GroundSurface::new([
            GroundLayer::new(0.95).with_variation(Variation::from_layer(1)),
            GroundLayer::new(0.95),
            GroundLayer::new(0.8).triplanar(),
            GroundLayer::new(0.55),
            GroundLayer::new(0.95),
        ])
        .with_cover(HeightCover {
            layer: 4,
            full_at: 3.8,
            none_at: 4.9,
            replaces: vec![0, 1],
        })
    }

    /// **The ground composes into every shader a surface is drawn with**, on both paths — the
    /// G-buffer, the lit shader and its glass on the desktop; the forward-only tiers — with one layer
    /// and with five, every kind of layer among them.
    #[test]
    fn the_ground_surface_composes_into_every_shader() {
        use crate::pipeline::shaders::{native_render_defs, try_compose_wgsl, web_render_defs};
        use naga_oil::compose::ShaderDefValue::Bool;
        let with =
            |mut defs: std::collections::HashMap<String, naga_oil::compose::ShaderDefValue>,
             extra: &[&str]| {
                defs.insert("CUSTOM_SURFACE".to_string(), Bool(true));
                for def in extra {
                    defs.insert((*def).to_string(), Bool(true));
                }
                defs
            };
        let (gbuffer, lit, shadow) = (
            include_str!("shaders/gbuffer.wgsl"),
            include_str!("shaders/shader.wgsl"),
            include_str!("shaders/shadow.wgsl"),
        );
        for ground in [GroundSurface::new([GroundLayer::new(0.9)]), every_kind()] {
            let wgsl = ground.wgsl().expect("valid settings");
            assert!(
                ["// @settings", "// @cover", "// @layers"]
                    .iter()
                    .all(|m| !wgsl.contains(m)),
                "a marker was left unfilled"
            );
            let cases = [
                (gbuffer, with(native_render_defs(), &[]), "desktop G-buffer"),
                (lit, with(native_render_defs(), &[]), "desktop lit"),
                (
                    lit,
                    with(native_render_defs(), &["TRANSMISSION"]),
                    "desktop glass",
                ),
                (
                    shadow,
                    with(native_render_defs(), &["CUT_OUT"]),
                    "shadow, cut out",
                ),
                (
                    lit,
                    with(web_render_defs(), &["DETAILS"]),
                    "forward-only lit",
                ),
                (
                    lit,
                    with(web_render_defs(), &["DETAILS", "LOBES"]),
                    "forward-only lobes",
                ),
            ];
            for (source, defs, name) in cases {
                let composed = try_compose_wgsl(source, name, defs, Some(&wgsl))
                    .unwrap_or_else(|e| panic!("{name}: {e}\n{wgsl}"));
                assert!(
                    composed.contains("t_ground"),
                    "{name} lost the ground's textures"
                );
            }
        }
    }

    /// Only the layers a ground has are read, each by its kind.
    #[test]
    fn each_layer_is_read_by_its_kind() {
        let wgsl = every_kind().wgsl().unwrap();
        assert!(
            wgsl.contains("triplanar(2, planes)") && wgsl.contains("two_scales(3, uv, dx, dy)")
        );
        assert!(wgsl.contains("variation(1, uv, dx, dy, 0.031, 0.75, 1.2)"));
        assert!(
            wgsl.contains("w[4] += moved")
                && wgsl.contains("w[1] = w[1] * (1.0 - c)")
                && !wgsl.contains("w[2] = w[2] * (1.0 - c)")
        );
        let one = GroundSurface::new([GroundLayer::new(0.9)]).wgsl().unwrap();
        assert!(one.contains("w[0] > SEEN") && !one.contains("w[1] > SEEN"));
    }

    #[test]
    fn a_ground_out_of_range_is_refused() {
        assert_eq!(
            GroundSurface::new(Vec::new()).wgsl(),
            Err(GroundError::Layers(0))
        );
        assert_eq!(
            GroundSurface::new([GroundLayer::new(0.5); 6]).wgsl(),
            Err(GroundError::Layers(6))
        );
        let varied =
            GroundSurface::new([GroundLayer::new(0.5).with_variation(Variation::from_layer(3))]);
        assert_eq!(varied.wgsl(), Err(GroundError::NoSuchLayer(3)));
        let covered = GroundSurface::new([GroundLayer::new(0.5); 2]).with_cover(HeightCover {
            layer: 1,
            full_at: 0.0,
            none_at: 1.0,
            replaces: vec![2],
        });
        assert_eq!(covered.wgsl(), Err(GroundError::NoSuchLayer(2)));
        assert!(matches!(
            GroundSurface::new([GroundLayer::new(0.5)])
                .with_tile(0.0)
                .wgsl(),
            Err(GroundError::Setting(_))
        ));
        assert!(matches!(
            GroundSurface::new([GroundLayer::new(f32::NAN)]).wgsl(),
            Err(GroundError::Setting(_))
        ));
    }

    /// The mesh is the field's surface: every vertex on it, its weights the paint's, and the
    /// layer-0 remainder what the shader computes from the colour.
    #[test]
    fn the_mesh_carries_the_field_and_its_paint() {
        let grid = TerrainGrid::spanning(20.0, 12.0, 2.0).unwrap();
        let field = HeightField::from_fn(grid, |p| (p.x * 0.4).sin() * 2.0 + p.y * 0.1).unwrap();
        let mut paint = GroundPaint::new(grid, 5).unwrap();
        paint.brush(4, &Brush::circle(Vec2::new(3.0, 1.0), 4.0));
        paint.brush(2, &Brush::circle(Vec2::new(-3.0, -1.0), 3.0));
        for normals in [GroundNormals::Faceted, GroundNormals::Smooth] {
            let mesh = ground_vertices(&field, Some(&paint), normals);
            assert_eq!(mesh.len(), 10 * 6 * 6);
            let drawn: Vec<[Vec3; 3]> = field.triangles().collect();
            for (tri, verts) in drawn.iter().zip(mesh.chunks(3)) {
                for (p, v) in tri.iter().zip(verts) {
                    assert_eq!(Vec3::from_array(v.position), *p);
                    assert!(v.normal[1] > 0.0);
                    let w = paint.weights_at_position(v.position);
                    let rest = 1.0 - v.color.iter().sum::<f32>();
                    assert!((rest - w[0]).abs() < 1e-5 && v.color == [w[1], w[2], w[3], w[4]]);
                }
            }
        }
        for normals in [GroundNormals::Faceted, GroundNormals::Smooth] {
            let list = ground_vertices(&field, Some(&paint), normals);
            let still = ground_mesh(&field, Some(&paint), normals);
            let changing = ground_mesh_changing(&field, Some(&paint), normals);
            assert!(!still.is_changing() && changing.is_changing());
            for mesh in [still, changing] {
                let drawn = mesh.triangle_list();
                let bytes = |list: &[Vertex]| bytemuck::cast_slice::<_, u8>(list).to_vec();
                assert!(bytes(&drawn) == bytes(&list), "other triangles");
                let samples = match normals {
                    GroundNormals::Faceted => list.len(),
                    GroundNormals::Smooth => 11 * 7,
                };
                assert_eq!(mesh.vertex_count(), samples);
            }
        }
        let bare = ground_vertices(&field, None, GroundNormals::Faceted);
        assert!(
            bare.iter().all(|v| v.color == [0.0; 4]),
            "no paint is all layer 0"
        );
    }

    trait WeightsAt {
        fn weights_at_position(&self, p: [f32; 3]) -> Vec<f32>;
    }

    impl WeightsAt for GroundPaint {
        fn weights_at_position(&self, p: [f32; 3]) -> Vec<f32> {
            let g = self.grid();
            let col = ((p[0] + g.width() / 2.0) / g.cell().x).round() as u32;
            let row = ((p[2] + g.depth() / 2.0) / g.cell().y).round() as u32;
            self.weights(col, row).to_vec()
        }
    }
}
