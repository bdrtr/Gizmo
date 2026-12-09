//! What can be wrong with a field a game asks for.

use gizmo_math::Vec2;

/// Why a [`TerrainGrid`](crate::TerrainGrid), [`HeightField`](crate::HeightField) or
/// [`GroundPaint`](crate::GroundPaint) could not be made.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum TerrainError {
    /// Fewer than two samples along an axis: no cell to draw or stand on.
    TooFewSamples {
        /// Samples along X.
        cols: u32,
        /// Samples along Z.
        rows: u32,
    },
    /// A cell that is not a positive, finite size.
    CellSize {
        /// The size asked for, metres along X and Z.
        cell: Vec2,
    },
    /// Samples handed in that do not fill the grid, one per sample.
    SampleCount {
        /// `cols · rows` (times the layers, for paint).
        expected: usize,
        /// How many came.
        got: usize,
    },
    /// A height that is not a finite number.
    NotFinite {
        /// The first sample that is not.
        index: usize,
    },
    /// A paint with no layer, or more than the ground's vertices carry.
    Layers {
        /// How many were asked for.
        requested: u32,
        /// The most there can be: [`MAX_GROUND_LAYERS`](crate::MAX_GROUND_LAYERS).
        max: u32,
    },
}

impl std::fmt::Display for TerrainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooFewSamples { cols, rows } => {
                write!(f, "a terrain needs at least 2×2 samples to have a cell; this one has {cols}×{rows}")
            }
            Self::CellSize { cell } => write!(
                f,
                "a terrain's cells must be a positive, finite size; asked for {cell}"
            ),
            Self::SampleCount { expected, got } => write!(
                f,
                "the terrain needs {expected} samples and was given {got}"
            ),
            Self::NotFinite { index } => write!(f, "terrain sample {index} is not a finite height"),
            Self::Layers { requested, max } => write!(
                f,
                "ground paint has 1 to {max} layers; asked for {requested}"
            ),
        }
    }
}

impl std::error::Error for TerrainError {}
