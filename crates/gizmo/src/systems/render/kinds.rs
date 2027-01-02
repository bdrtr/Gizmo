//! What a crowd's meshes share, kept: ten thousand fish of five pieces are fifty thousand entities and five
//! kinds of thing. Reading each one's own `Mesh`, `Material` and `MeshRenderer` every frame — some hundreds
//! of bytes, apart from one another, and the same as its neighbour's — was most of a crowd's collection. An
//! entity here remembers its [`Kind`] by number, for as long as none of the three is written; where it stands
//! and how it is posed are read every time.

use super::batching::{BatchData, BatchKey};
use super::kept::Shape;
use crate::renderer::components::{CoarserLevel, Material, Mesh, MeshRenderer};
use gizmo_core::Entity;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// Everything about one of a crowd's meshes that is not where it stands or how it is posed.
pub(super) struct Kind {
    /// Its batch's key, drawn by its mesh's own triangles.
    pub(super) key: BatchKey,
    pub(super) shape: Shape,
    /// `kept::levels`.
    pub(super) levels: Arc<[CoarserLevel]>,
    /// The batch it goes to by each of `levels` it has been drawn by (`CoarserLevel::first_index`; `None`, its
    /// own triangles): the slot, and the serial of what was in it.
    slots: Vec<(Option<u32>, u32, u64)>,
}

impl Kind {
    pub(super) fn new(key: BatchKey, shape: Shape, levels: Arc<[CoarserLevel]>) -> Self {
        Self {
            key,
            shape,
            levels,
            slots: Vec::new(),
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.key == other.key
            && self.shape.same(&other.shape)
            && Arc::ptr_eq(&self.levels, &other.levels)
    }

    fn digest(&self) -> u64 {
        let mut hasher = rustc_hash::FxHasher::default();
        self.key.hash(&mut hasher);
        self.shape.digest(&mut hasher);
        hasher.finish()
    }

    /// The batch it goes to by `level`, if that batch is still there.
    pub(super) fn slot(&self, level: Option<u32>, batches: &[BatchData]) -> Option<u32> {
        let &(_, slot, serial) = self.slots.iter().find(|s| s.0 == level)?;
        let there = batches.get(slot as usize);
        there.is_some_and(|b| b.serial == serial).then_some(slot)
    }
}

/// An entity of no known kind: one written since the last collection, or never seen.
const NONE: u32 = u32::MAX;
/// And one that was not written again by the next. Only then is its kind looked up: a material written every
/// frame would be looked up every frame.
const WAITING: u32 = u32::MAX - 1;

#[derive(Clone, Copy)]
struct Entry {
    generation: u32,
    kind: u32,
}

/// The kinds of one world's crowds, and which each entity is of.
#[derive(Default)]
pub(super) struct Kinds {
    /// As `KeptScene`'s.
    world: Option<u64>,
    since: u32,
    shading_mode: u32,
    /// By entity id.
    of: Vec<Entry>,
    kinds: Vec<Kind>,
    by_digest: rustc_hash::FxHashMap<u64, u32>,
}

impl Kinds {
    /// Readies them for a collection of `world`: forgets what was written since the last one.
    pub(super) fn begin(&mut self, world: &gizmo_core::World, shading_mode: u32) {
        use gizmo_core::query::{Changed, Or};
        // (Kinds no entity is of any more are not told from the rest; let go all at once when they must be many.)
        let many = self.kinds.len() > self.of.len() + 1024;
        if self.world != Some(world.id()) || self.shading_mode != shading_mode || many {
            *self = Self {
                world: Some(world.id()),
                shading_mode,
                ..Self::default()
            };
        }
        if !self.of.is_empty() {
            let written = world.query_since::<Entity, Or<
                Changed<Mesh>,
                Or<Changed<Material>, Changed<MeshRenderer>>,
            >>(self.since);
            for entity in written.iter() {
                if let Some(entry) = self.of.get_mut(entity.id() as usize) {
                    entry.kind = NONE;
                }
            }
        }
        self.since = world.tick.wrapping_sub(1);
    }

    /// `entity`'s, if it is known.
    #[inline]
    pub(super) fn get(&self, entity: Entity) -> Option<&Kind> {
        let entry = self.of.get(entity.id() as usize)?;
        if entry.generation != entity.generation() {
            return None;
        }
        self.kinds.get(entry.kind as usize)
    }

    /// `entity` was drawn and its kind was not known, or is another now: finds it, or waits a collection to
    /// see whether it stays what it is.
    pub(super) fn settle(&mut self, entity: Entity, kind: impl FnOnce() -> Kind) {
        let id = entity.id() as usize;
        if self.of.len() <= id {
            let nobody = Entry {
                generation: 0,
                kind: NONE,
            };
            self.of.resize(id + 1, nobody);
        }
        let generation = entity.generation();
        let fresh = self.of[id].generation != generation || self.of[id].kind == NONE;
        let kind = match fresh {
            true => WAITING,
            false => self.number(kind()),
        };
        self.of[id] = Entry { generation, kind };
    }

    fn number(&mut self, kind: Kind) -> u32 {
        let digest = kind.digest();
        if let Some(&n) = self.by_digest.get(&digest) {
            if self.kinds[n as usize].same(&kind) {
                return n;
            }
        }
        let n = self.kinds.len() as u32;
        self.by_digest.insert(digest, n);
        self.kinds.push(kind);
        n
    }

    #[cfg(test)]
    pub(super) fn known(&self) -> (usize, usize) {
        let known = (self.of.iter()).filter(|e| (e.kind as usize) < self.kinds.len());
        (self.kinds.len(), known.count())
    }

    /// Notes that what is of `entity`'s kind goes, by `level`, to the batch in `slot`, of `serial`.
    pub(super) fn note_slot(&mut self, entity: Entity, level: Option<u32>, slot: u32, serial: u64) {
        let Some(entry) = self.of.get(entity.id() as usize) else {
            return;
        };
        if entry.generation != entity.generation() {
            return;
        }
        if let Some(kind) = self.kinds.get_mut(entry.kind as usize) {
            kind.slots.retain(|s| s.0 != level);
            kind.slots.push((level, slot, serial));
        }
    }
}
