//! **Fog of war**: a map over the ground plane of how much of the world a player sees, which darkens
//! what stands on it — terrain, trees, and whatever else the game does not exempt — in one place, at the
//! end of the frame.
//!
//! A strategy game keeps a grid: unexplored, explored, in sight. [`FogOfWar`] is that grid as the frame
//! reads it — one byte a cell, 255 in full sight, over a rectangle of the XZ plane — and the composite
//! pass, which has the depth buffer, finds the ground position of every pixel and multiplies its colour by
//! `mix(floor, 1, sight)`, the cell's value filtered between cells. How dark is a property of where a surface
//! is, so a building placed a second ago is darkened exactly as the ground under it.
//!
//! # What it leaves alone
//!
//! Whether it is darkened at all is the object's: [`MeshRenderer::fog_of_war`](crate::components::MeshRenderer::fog_of_war),
//! `true` by default. A three.js strategy game darkens the materials it patches — the ground, what grows on
//! it — and leaves its water, buildings, units and resources as lit as they are; an object with the flag off
//! is that. The flag reaches the composite as the HDR target's alpha, the pixel's **weight**: the lighting
//! pass writes 1 or 0 from the G-buffer (RT2's `.w` is negative under an exempt surface), every forward draw
//! blends its own in by the blend constant (`with_fog_weight`), what adds light keeps it, and TAA resolves it
//! with the colour. A pane that blends over the ground is exempt over the share of the pixel it covers.
//!
//! A GPU particle is darkened by the sight **where it is**, at its centre, whatever ground is behind it: a seen
//! chimney's smoke against unexplored ground is as lit as the chimney. It takes the share it covers out of the
//! weight and darkens its own light, by what the frame's tone curve and exposure will make of it (an automatic
//! exposure and a colour table are not reckoned with, so in partial sight it is a shade off under those).
//!
//! # Applied as a three.js material patch is
//!
//! The multiply is on the **display-encoded** colour, after the tone curve — where a three.js game that
//! patches `gl_FragColor` before `#include <dithering_fragment>` applies it, which is how a game ported
//! from one gets the same shade. Past the rectangle the sight eases to full over [`FogOfWar::edge`]
//! (scenery around a map is in daylight, without a seam at its border), and a [`FogOfWar::haze`] can fade
//! that scenery toward a colour with distance from the map.
//!
//! # Where it comes from
//!
//! The game's update keeps a [`FogOfWar`] **resource** in its world; the frame's preparation
//! ([`sync_fog_of_war`]) sends its texels to the GPU when its [`version`](FogOfWar::version) moved and its
//! shape every frame. No resource, no fog of war.
//!
//! Both composites draw it: the desktop's and the forward-only one — every browser's and phone's frame —
//! which reads the same depth buffer.

use gizmo_core::World;

/// A player's sight over the ground — see the [module docs](self).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FogOfWar {
    /// The world `(x, z)` of the grid's first cell's corner.
    pub origin: [f32; 2],
    /// How much of the world the grid covers, `(x, z)`.
    pub size: [f32; 2],
    /// Cells across `x`.
    pub width: u32,
    /// Cells across `z`.
    pub height: u32,
    /// One byte a cell, row by row along `x`: 0 nothing seen, 255 in full sight.
    pub texels: Vec<u8>,
    /// What an unseen cell's colour is multiplied by. 0.05 by default.
    pub floor: f32,
    /// Past the grid, the distance over which sight eases from the edge cell's to full, `[start, end]` in
    /// world units. `[0.5, 7.0]` by default.
    pub edge: [f32; 2],
    /// Outside the grid, the colour scenery fades toward (rgb, as display values) and how far at most
    /// (`a`), reached `haze_range[1]` units from the grid's edge. `a` 0, the default, is none.
    pub haze: [f32; 4],
    /// See [`haze`](Self::haze).
    pub haze_range: [f32; 2],
    /// Whether the edge of sight is drawn smooth. `false`, the default, blends each place between the four cells
    /// around it, and an edge that goes slantwise shows the cells' steps; `true` between sixteen, by a cubic
    /// B-spline, and it is a soft line, about a cell wider. A lone cell is then fainter: 4/9 of its value at its
    /// middle.
    pub smooth: bool,
    /// Bumped by the game whenever [`texels`](Self::texels) change: the upload is skipped while it stands.
    pub version: u64,
}

impl FogOfWar {
    /// A grid of `width × height` cells over `size` from `origin`, all in full sight.
    #[must_use]
    pub fn new(origin: [f32; 2], size: [f32; 2], width: u32, height: u32) -> Self {
        Self {
            origin,
            size,
            width,
            height,
            texels: vec![255; (width * height) as usize],
            floor: 0.05,
            edge: [0.5, 7.0],
            haze: [0.0; 4],
            haze_range: [6.0, 90.0],
            smooth: false,
            version: 0,
        }
    }

    /// The uniform words the composite reads: `rect` (origin, then 1 / size), `shape` (floor, edge start,
    /// edge end, 1 = on), `haze` (rgb, strength) and `haze_range` (start, end, 1 = smooth, 0).
    #[must_use]
    pub fn uniforms(&self) -> [[f32; 4]; 4] {
        [
            [
                self.origin[0],
                self.origin[1],
                1.0 / self.size[0].max(1e-6),
                1.0 / self.size[1].max(1e-6),
            ],
            [self.floor, self.edge[0], self.edge[1], 1.0],
            self.haze,
            [
                self.haze_range[0],
                self.haze_range[1],
                f32::from(u8::from(self.smooth)),
                0.0,
            ],
        ]
    }
}

/// Sends the world's [`FogOfWar`] to the renderer: its texels when they changed, its shape every frame;
/// none in the world takes it away.
pub fn sync_fog_of_war(world: &World, renderer: &mut crate::Renderer) {
    let Some(fog) = world.get_resource::<FogOfWar>() else {
        renderer.fog_of_war = None;
        return;
    };
    let stale = renderer
        .fog_of_war
        .as_ref()
        .is_none_or(|s| s.version != fog.version || s.width != fog.width || s.height != fog.height);
    if stale {
        renderer.set_fog_of_war_texels(fog.width, fog.height, &fog.texels);
    }
    renderer.fog_of_war = Some(FogOfWarState {
        uniforms: fog.uniforms(),
        version: fog.version,
        width: fog.width,
        height: fog.height,
    });
}

/// What the renderer keeps of the last [`FogOfWar`] it was sent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FogOfWarState {
    /// [`FogOfWar::uniforms`].
    pub uniforms: [[f32; 4]; 4],
    /// The version whose texels are on the GPU.
    pub version: u64,
    /// Their width.
    pub width: u32,
    /// Their height.
    pub height: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_uniforms_carry_the_rectangle_as_its_inverse_size() {
        let mut f = FogOfWar::new([0.0, 0.0], [128.0, 64.0], 128, 64);
        f.haze = [0.5, 0.6, 0.7, 0.3];
        let u = f.uniforms();
        assert_eq!(u[0], [0.0, 0.0, 1.0 / 128.0, 1.0 / 64.0]);
        assert_eq!(
            u[1],
            [0.05, 0.5, 7.0, 1.0],
            "on, with the default floor and edge"
        );
        assert_eq!(u[2], [0.5, 0.6, 0.7, 0.3]);
        assert_eq!(u[3], [6.0, 90.0, 0.0, 0.0]);
        f.smooth = true;
        assert_eq!(f.uniforms()[3], [6.0, 90.0, 1.0, 0.0]);
        assert_eq!(f.texels.len(), 128 * 64);
        assert!(
            f.texels.iter().all(|&t| t == 255),
            "a new grid is all in sight"
        );
    }
}
