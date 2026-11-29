//! Control groups: Ctrl + a digit stores the selection, the digit alone brings it back.

use gizmo_core::Entity;

/// How many groups there are: one per digit key, `0` to `9`.
pub const GROUP_COUNT: usize = 10;

/// The ten control groups (a resource). A group keeps its entities in the order they were stored.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ControlGroups {
    groups: [Vec<Entity>; GROUP_COUNT],
}

impl ControlGroups {
    /// Replaces group `slot` with `entities` (Ctrl + digit). Out-of-range slots are ignored.
    pub fn assign(&mut self, slot: usize, entities: &[Entity]) {
        if let Some(group) = self.groups.get_mut(slot) {
            group.clear();
            group.extend_from_slice(entities);
        }
    }

    /// Adds `entities` to group `slot`, skipping those already in it (Shift + digit).
    pub fn add(&mut self, slot: usize, entities: &[Entity]) {
        if let Some(group) = self.groups.get_mut(slot) {
            for &e in entities {
                if !group.contains(&e) {
                    group.push(e);
                }
            }
        }
    }

    /// The entities in group `slot`; empty for an unused or out-of-range slot.
    pub fn get(&self, slot: usize) -> &[Entity] {
        self.groups.get(slot).map_or(&[], Vec::as_slice)
    }

    /// Drops every entity `keep` says no to from every group (dead, changed hands).
    pub fn retain(&mut self, mut keep: impl FnMut(Entity) -> bool) {
        for group in &mut self.groups {
            group.retain(|&e| keep(e));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_core::World;

    #[test]
    fn assign_add_get_and_retain() {
        let mut world = World::new();
        let e: Vec<Entity> = (0..3).map(|_| world.spawn()).collect();
        let mut groups = ControlGroups::default();
        groups.assign(1, &[e[0], e[1]]);
        groups.add(1, &[e[1], e[2]]);
        assert_eq!(groups.get(1), &[e[0], e[1], e[2]]);
        groups.assign(1, &[e[2]]);
        assert_eq!(groups.get(1), &[e[2]]);
        groups.retain(|x| x != e[2]);
        assert!(groups.get(1).is_empty());
        assert!(groups.get(42).is_empty());
    }
}
