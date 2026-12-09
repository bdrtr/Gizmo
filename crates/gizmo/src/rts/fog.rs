//! A player's [`SightGrid`] drawn as the renderer's fog of war.
//!
//! The grid is game state in `gizmo-rts`, which a server builds with no renderer; [`FogOfWar`] is
//! what the frame reads. This is the one place the two meet, so neither crate knows the other.

use gizmo_rts::SightGrid;

use crate::renderer::fog_of_war::FogOfWar;

/// Makes `fog` show what `player` knows in `sight`: its rectangle the grid's, one texel a cell —
/// `shades[0]` unexplored, `shades[1]` explored, `shades[2]` visible (255 is full sight; 0 / 110 /
/// 255 is a usual choice) — and its [`version`](FogOfWar::version) bumped only when a texel or the
/// shape changed, so the upload is skipped otherwise. Returns whether it changed.
///
/// Call it after each sight update, on the [`FogOfWar`] resource. Darkness, the edge past the grid
/// and the haze stay as the game set them.
///
/// # Panics
/// If `player` is not below [`SightGrid::players`].
pub fn sight_to_fog_of_war(
    sight: &SightGrid,
    player: usize,
    shades: [u8; 3],
    fog: &mut FogOfWar,
) -> bool {
    let (origin, size) = (sight.origin().to_array(), sight.size().to_array());
    let shaped = fog.origin != origin
        || fog.size != size
        || fog.width != sight.width()
        || fog.height != sight.depth();
    fog.origin = origin;
    fog.size = size;
    fog.width = sight.width();
    fog.height = sight.depth();
    let changed = sight.write_texels(player, shades, &mut fog.texels) || shaped;
    if changed {
        fog.version = fog.version.wrapping_add(1);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Vec2;
    use gizmo_rts::SightSource;

    #[test]
    fn the_fog_takes_the_grids_shape_and_moves_its_version_only_on_a_change() {
        let mut sight = SightGrid::new(Vec2::new(-8.0, 2.0), 2.0, 8, 4, 2).unwrap();
        let mut fog = FogOfWar::new([0.0, 0.0], [1.0, 1.0], 1, 1);
        assert!(
            sight_to_fog_of_war(&sight, 0, [0, 110, 255], &mut fog),
            "a new shape"
        );
        assert_eq!(
            (fog.origin, fog.size, fog.width, fog.height),
            ([-8.0, 2.0], [16.0, 8.0], 8, 4)
        );
        assert_eq!(fog.texels, vec![0; 32], "nothing seen yet");
        let v = fog.version;
        assert!(!sight_to_fog_of_war(&sight, 0, [0, 110, 255], &mut fog));
        assert_eq!(fog.version, v, "unchanged: no upload");
        sight.update(0, [SightSource::new(Vec2::new(-3.0, 5.0), 0.5)]);
        assert!(sight_to_fog_of_war(&sight, 0, [0, 110, 255], &mut fog));
        assert_eq!(fog.version, v + 1);
        assert_eq!(fog.texels[8 + 2], 255, "cell (2, 1) row by row along x");
        assert!(
            sight_to_fog_of_war(&sight, 1, [0, 110, 255], &mut fog),
            "another player's cells"
        );
        assert!(fog.texels.iter().all(|&t| t == 0), "player 1 saw nothing");
    }
}
