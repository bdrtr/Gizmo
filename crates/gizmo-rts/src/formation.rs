//! A group ordered somewhere as one: where each member stands when it gets there, and how fast the
//! group goes.
//!
//! A strategy game sends a selection to a point and expects a body of troops to arrive, not a
//! heap: the fighters in front, the archers behind them, in rows facing the way they marched, and
//! nobody racing ahead of the slowest. [`slots`] gives each member its place — rank by rank, front
//! to back, rows centred on the point — and [`pace`] the group's speed. Within a rank the members
//! furthest along the way take the front rows and each row is filled left to right as they stand:
//! whoever arrives first goes deepest, and no two cross — a member standing at its slot is never in
//! the way of one still coming. The game sends each member to its slot with the group's pace (in
//! Gizmo, `NavAgent::set_target_in_group(slot, goal, Some(pace))`, so the whole group routes off
//! one flow field).
//!
//! Deterministic: members are placed by rank, then by where they stand, ties by key.

use gizmo_math::{Vec2, Vec3};

/// One member of a group: its key, where it is, its rank (0 marches in front), its top speed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Member<K> {
    /// The game's own key for it.
    pub key: K,
    /// Where it stands now.
    pub at: Vec3,
    /// Front to back: 0 in front (melee), higher ranks behind (ranged, then the rest).
    pub rank: u8,
    /// Its top speed, metres a second.
    pub speed: f32,
}

/// Where each member stands: rows facing `facing` (on the ground, any length), the group centred
/// on `centre`, members `spacing` metres apart. Rank 0 takes the front rows, and each rank starts
/// a new row; a row is as wide as the group would be square (about √n), so a large group is a
/// broad block, not a line.
pub fn slots<K: Copy + Ord>(
    members: &[Member<K>],
    centre: Vec3,
    facing: Vec2,
    spacing: f32,
) -> Vec<(K, Vec3)> {
    if members.is_empty() {
        return Vec::new();
    }
    let forward = facing.try_normalize().unwrap_or(Vec2::Y);
    let right = Vec2::new(forward.y, -forward.x);
    let width = ((members.len() as f32).sqrt().ceil() as usize).max(1);
    let along = |m: &Member<K>| Vec2::new(m.at.x - centre.x, m.at.z - centre.z).dot(forward);
    let aside = |m: &Member<K>| Vec2::new(m.at.x - centre.x, m.at.z - centre.z).dot(right);
    // By rank, then furthest along the way first (ties by key).
    let mut ordered: Vec<&Member<K>> = members.iter().collect();
    ordered.sort_by(|a, b| {
        a.rank
            .cmp(&b.rank)
            .then(along(b).total_cmp(&along(a)))
            .then(a.key.cmp(&b.key))
    });
    // Rows: each rank fills rows of `width`, a new rank starts a new row; a row's members then
    // left to right as they stand.
    let mut rows: Vec<Vec<&Member<K>>> = Vec::new();
    let mut last_rank = None;
    for m in ordered {
        if last_rank != Some(m.rank) || rows.last().is_some_and(|r| r.len() == width) {
            rows.push(Vec::new());
        }
        rows.last_mut().expect("pushed above").push(m);
        last_rank = Some(m.rank);
    }
    for row in &mut rows {
        row.sort_by(|a, b| aside(a).total_cmp(&aside(b)).then(a.key.cmp(&b.key)));
    }
    let depth = rows.len() as f32;
    let mut out = Vec::with_capacity(members.len());
    for (r, row) in rows.iter().enumerate() {
        // Row 0 in front: `+forward` of the centre by half the block's depth.
        let ahead = ((depth - 1.0) * 0.5 - r as f32) * spacing;
        for (c, m) in row.iter().enumerate() {
            let key = m.key;
            let across = (c as f32 - (row.len() as f32 - 1.0) * 0.5) * spacing;
            let p = forward * ahead + right * across;
            out.push((key, Vec3::new(centre.x + p.x, centre.y, centre.z + p.y)));
        }
    }
    out
}

/// The group's speed: its slowest member's (0 for an empty group).
pub fn pace<K>(members: &[Member<K>]) -> f32 {
    members
        .iter()
        .map(|m| m.speed)
        .reduce(f32::min)
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group() -> Vec<Member<u32>> {
        let at = |k: u32| Vec3::new(-20.0 - (k / 6) as f32 * 1.5, 0.0, (k % 6) as f32 * 1.5);
        let mut g: Vec<Member<u32>> = (0..12)
            .map(|k| Member {
                key: k,
                at: at(k),
                rank: 0,
                speed: 3.0,
            })
            .collect();
        g.extend((12..18).map(|k| Member {
            key: k,
            at: at(k),
            rank: 1,
            speed: 2.5,
        }));
        g
    }

    /// Within a rank, whoever is furthest along takes the front row, and a row keeps the members'
    /// order across: nobody crosses another's way to its slot.
    #[test]
    fn the_first_to_arrive_goes_deepest_and_nobody_crosses() {
        let facing = Vec2::new(1.0, 0.0);
        let members: Vec<Member<u32>> = (0..4)
            .map(|k| Member {
                key: k,
                at: Vec3::new(
                    -10.0 + k as f32 * 3.0,
                    0.0,
                    if k % 2 == 0 { -1.0 } else { 1.0 },
                ),
                rank: 0,
                speed: 3.0,
            })
            .collect();
        let placed = slots(&members, Vec3::ZERO, facing, 2.0);
        let x = |k: u32| placed.iter().find(|(m, _)| *m == k).unwrap().1.x;
        let z = |k: u32| placed.iter().find(|(m, _)| *m == k).unwrap().1.z;
        assert!(
            x(3) >= x(0),
            "the one furthest along stands no further back"
        );
        // A 2-wide block: keys 3 and 2 (furthest along) in front, 1 and 0 behind; each row in its
        // members' order across (z): the one at z = +1 to the +z side.
        assert!(x(3) > x(1) && x(2) > x(0));
        assert!((z(3) > z(2)) == (members[3].at.z > members[2].at.z));
    }

    #[test]
    fn the_front_rank_stands_ahead_of_the_one_behind() {
        let facing = Vec2::new(1.0, 0.0); // marching along +X
        let placed = slots(&group(), Vec3::new(10.0, 0.0, 5.0), facing, 1.5);
        assert_eq!(placed.len(), 18);
        let x_of = |rank_keys: std::ops::Range<u32>| {
            placed
                .iter()
                .filter(|(k, _)| rank_keys.contains(k))
                .map(|(_, p)| p.x)
                .collect::<Vec<f32>>()
        };
        let front_min = x_of(0..12).into_iter().fold(f32::MAX, f32::min);
        let back_max = x_of(12..18).into_iter().fold(f32::MIN, f32::max);
        assert!(
            front_min > back_max,
            "every front man ahead of every archer: {front_min} vs {back_max}"
        );
    }

    #[test]
    fn members_keep_their_spacing_and_the_block_is_centred() {
        let placed = slots(&group(), Vec3::new(0.0, 0.0, 0.0), Vec2::new(0.0, 1.0), 1.5);
        for (i, (_, a)) in placed.iter().enumerate() {
            for (_, b) in &placed[i + 1..] {
                assert!(a.distance(*b) >= 1.5 - 1e-4, "{a:?} and {b:?} too close");
            }
        }
        let mean = placed
            .iter()
            .map(|(_, p)| *p)
            .fold(Vec3::ZERO, |s, p| s + p)
            / placed.len() as f32;
        assert!(mean.length() < 1.6, "about centred: {mean:?}");
    }

    #[test]
    fn the_pace_is_the_slowest() {
        assert_eq!(pace(&group()), 2.5);
        assert_eq!(pace::<u32>(&[]), 0.0);
    }
}
