//! What the player has selected, and the rules that change it.
//!
//! [`Selection`] is the one record of what is selected — a resource, ordered, without
//! duplicates. There is deliberately no `Selected` marker component as well: two records of the
//! same fact drift apart, and every reader would have to know which one wins.
//!
//! The rules work on [`Candidate`]s — selectable things already projected to the screen — so they
//! are plain functions of positions, testable without a window or a camera. The facade's
//! `gizmo::rts` builds the candidates from the world each frame.

use gizmo_core::Entity;
use gizmo_math::Vec2;

/// Makes an entity selectable. Saved with a scene.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Selectable {
    /// What it is, in the game's own numbering: a double click selects everything on screen with
    /// the same `kind`.
    pub kind: u32,
    /// Radius around its position that a click hits, metres.
    pub radius: f32,
    /// Height of its centre above its position, metres: where the click is aimed and where an
    /// overlay (a health bar) sits.
    pub height: f32,
    /// Whether a dragged box takes it. A game's own units: yes; buildings and other players'
    /// units: usually no, so a box over a base picks the army and not the walls.
    pub box_select: bool,
}
gizmo_core::impl_component!(Selectable);

impl Selectable {
    /// A unit of `kind`, box-selectable, with a click radius and a centre height in metres.
    pub fn unit(kind: u32, radius: f32, height: f32) -> Self {
        Self {
            kind,
            radius,
            height,
            box_select: true,
        }
    }

    /// Something a click selects but a box does not (a building, someone else's unit).
    pub fn click_only(kind: u32, radius: f32, height: f32) -> Self {
        Self {
            kind,
            radius,
            height,
            box_select: false,
        }
    }
}

/// A selectable thing as the screen sees it this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    /// The selectable entity.
    pub entity: Entity,
    /// Its centre, window pixels.
    pub screen: Vec2,
    /// Its click radius, pixels.
    pub radius_px: f32,
    /// [`Selectable::kind`].
    pub kind: u32,
    /// [`Selectable::box_select`].
    pub box_select: bool,
}

/// How a gesture combines with what is already selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SelectMode {
    /// The new set replaces the old one.
    Replace,
    /// The new set joins the old one (a box with Shift held).
    Add,
    /// Each new entity flips in or out (a click with Shift held).
    Toggle,
}

/// The selection (a resource): ordered by when each entity joined, no duplicates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    entities: Vec<Entity>,
}

impl Selection {
    /// The selected entities, in the order they joined.
    pub fn entities(&self) -> &[Entity] {
        &self.entities
    }

    /// Whether `entity` is selected.
    pub fn contains(&self, entity: Entity) -> bool {
        self.entities.contains(&entity)
    }

    /// How many are selected.
    pub fn len(&self) -> usize {
        self.entities.len()
    }

    /// Whether nothing is selected.
    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    /// Selects nothing.
    pub fn clear(&mut self) {
        self.entities.clear();
    }

    /// Applies `picked` by `mode`. Returns whether the selection changed.
    pub fn apply(&mut self, picked: &[Entity], mode: SelectMode) -> bool {
        let before = self.entities.clone();
        match mode {
            SelectMode::Replace => {
                self.entities.clear();
                self.push_unique(picked);
            }
            SelectMode::Add => self.push_unique(picked),
            SelectMode::Toggle => {
                for &e in picked {
                    if let Some(i) = self.entities.iter().position(|&s| s == e) {
                        self.entities.remove(i);
                    } else {
                        self.entities.push(e);
                    }
                }
            }
        }
        self.entities != before
    }

    /// Drops every entity `keep` says no to (dead, changed hands). Returns how many went.
    pub fn retain(&mut self, mut keep: impl FnMut(Entity) -> bool) -> usize {
        let before = self.entities.len();
        self.entities.retain(|&e| keep(e));
        before - self.entities.len()
    }

    fn push_unique(&mut self, picked: &[Entity]) {
        for &e in picked {
            if !self.entities.contains(&e) {
                self.entities.push(e);
            }
        }
    }
}

/// The candidate a click at `at` hits: the nearest whose click radius reaches it.
pub fn pick(candidates: &[Candidate], at: Vec2) -> Option<&Candidate> {
    candidates
        .iter()
        .map(|c| (c, c.screen.distance(at)))
        .filter(|(c, d)| *d <= c.radius_px)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(c, _)| c)
}

/// The box-selectable candidates whose centres lie in the rectangle `min..=max`, in candidate order.
pub fn in_box(candidates: &[Candidate], min: Vec2, max: Vec2) -> Vec<Entity> {
    candidates
        .iter()
        .filter(|c| c.box_select && c.screen.cmpge(min).all() && c.screen.cmple(max).all())
        .map(|c| c.entity)
        .collect()
}

/// Every candidate of `kind` on screen (`view` is the window, `(min, max)` in pixels), in
/// candidate order: what a double click selects.
pub fn same_kind(candidates: &[Candidate], kind: u32, view: (Vec2, Vec2)) -> Vec<Entity> {
    candidates
        .iter()
        .filter(|c| c.kind == kind && c.screen.cmpge(view.0).all() && c.screen.cmple(view.1).all())
        .map(|c| c.entity)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_core::World;

    fn entities(n: usize) -> Vec<Entity> {
        let mut world = World::new();
        (0..n).map(|_| world.spawn()).collect()
    }

    fn candidate(entity: Entity, x: f32, y: f32, kind: u32, box_select: bool) -> Candidate {
        Candidate {
            entity,
            screen: Vec2::new(x, y),
            radius_px: 10.0,
            kind,
            box_select,
        }
    }

    #[test]
    fn a_click_takes_the_nearest_within_reach() {
        let e = entities(2);
        let cands = [
            candidate(e[0], 100.0, 100.0, 1, true),
            candidate(e[1], 108.0, 100.0, 1, true),
        ];
        assert_eq!(
            pick(&cands, Vec2::new(106.0, 100.0)).map(|c| c.entity),
            Some(e[1])
        );
        assert_eq!(pick(&cands, Vec2::new(150.0, 100.0)), None);
    }

    #[test]
    fn a_box_takes_only_box_selectable_centres_inside() {
        let e = entities(3);
        let cands = [
            candidate(e[0], 10.0, 10.0, 1, true),
            candidate(e[1], 20.0, 20.0, 2, false), // a building
            candidate(e[2], 90.0, 90.0, 1, true),  // outside
        ];
        assert_eq!(in_box(&cands, Vec2::ZERO, Vec2::splat(50.0)), vec![e[0]]);
    }

    #[test]
    fn a_double_click_takes_the_same_kind_on_screen() {
        let e = entities(3);
        let cands = [
            candidate(e[0], 10.0, 10.0, 7, true),
            candidate(e[1], 20.0, 20.0, 8, true),
            candidate(e[2], 2000.0, 10.0, 7, true),
        ];
        assert_eq!(
            same_kind(&cands, 7, (Vec2::ZERO, Vec2::new(1280.0, 720.0))),
            vec![e[0]]
        );
    }

    #[test]
    fn modes_replace_add_and_toggle() {
        let e = entities(3);
        let mut s = Selection::default();
        assert!(s.apply(&[e[0], e[1]], SelectMode::Replace));
        assert!(s.apply(&[e[1], e[2]], SelectMode::Add));
        assert_eq!(
            s.entities(),
            &[e[0], e[1], e[2]],
            "no duplicates, join order kept"
        );
        assert!(s.apply(&[e[1]], SelectMode::Toggle));
        assert_eq!(s.entities(), &[e[0], e[2]]);
        assert!(
            !s.apply(&[e[0], e[2]], SelectMode::Add),
            "nothing new: unchanged"
        );
        assert_eq!(s.retain(|x| x != e[0]), 1);
        assert_eq!(s.entities(), &[e[2]]);
    }
}
