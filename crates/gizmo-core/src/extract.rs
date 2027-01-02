//! **Extraction:** keeping a second [`World`] a copy of the parts of another one that something —
//! a renderer — reads, so that something can work on the copy while the original moves on.
//!
//! An [`Extractor`] is told which component and resource types to copy, and each
//! [`run`](Extractor::run) brings the copy up to date with what changed since the last one:
//!
//! - **Entities keep their handles.** An entity is created in the copy with the original's id
//!   *and* generation ([`World::spawn_at`]), so an `Entity` read from either world names the same
//!   thing, and a cache keyed by `Entity` on the reading side keeps working across frames.
//! - **Only what changed is copied.** A component is cloned when the original was written since
//!   the last run (`Changed<T>`, with the run's own reference tick, not a system's), so a frame
//!   that moved ten of ten thousand entities copies ten values.
//! - **Removals and despawns follow.** A component taken off an entity is taken off its copy; an
//!   entity despawned is despawned in the copy, and an id recycled in the same frame arrives as
//!   the new generation with the old one gone. A [`World::clear_entities`] on the original clears
//!   the copy and copies everything again.
//! - **Resources are copied whole** when they were written since the last run (a resource keeps
//!   the tick of its last write, see [`World::resource_change_tick`]), and removed from the copy
//!   when the original has none.
//! - **Asset maps** ([`Assets<T>`](crate::asset::Assets)) are copied entry by entry: an asset
//!   added or handed out mutably since the last run is cloned, one removed or collected is removed,
//!   so a `Handle<T>` copied onto an entity resolves in the copy as it does in the original.
//! - **Anything else** is a step of your own, `FnMut(&World, &mut World)`, run in order after the
//!   copies.
//!
//! The copy owns no entities of its own: an id belongs to the original, and one the copy spawned
//! for itself would be taken back by the original's next spawn of that id (see
//! [`World::spawn_at`]). State the reading side keeps belongs in its resources.
//!
//! A value written *in the copy* stays there until the original writes that component again —
//! a copy is refreshed, not rebuilt. Work that changes what the game sees (an animation clock, a
//! particle emitter's timer) belongs in the original, before the run.
//!
//! ```
//! use gizmo_core::prelude::*;
//! use gizmo_core::extract::Extractor;
//!
//! #[derive(Clone, PartialEq, Debug)]
//! struct Position(f32);
//! gizmo_core::impl_component!(Position);
//!
//! let mut game = World::new();
//! let mut render = World::new();
//! let mut extractor = Extractor::new();
//! extractor.component::<Position>();
//!
//! let ball = game.spawn_bundle((Position(1.0),));
//! extractor.run(&mut game, &mut render);
//! assert_eq!(render.get::<Position>(ball), Some(&Position(1.0)));
//!
//! game.despawn(ball);
//! extractor.run(&mut game, &mut render);
//! assert!(!render.is_alive(ball));
//! ```

use crate::asset::Assets;
use crate::component::Component;
use crate::entity::Entity;
use crate::query::{Changed, Query};
use crate::world::World;
use std::sync::{Arc, Mutex, Weak};

/// Entities a hook on the original world recorded, for the next run to act on. The hook holds it
/// weakly, so an extractor that is dropped leaves hooks that do nothing rather than lists that grow.
type Log = Arc<Mutex<Vec<Entity>>>;

fn push(log: &Weak<Mutex<Vec<Entity>>>, entity: Entity) {
    if let Some(log) = log.upgrade() {
        log.lock().unwrap_or_else(|e| e.into_inner()).push(entity);
    }
}

fn drain(log: &Log) -> Vec<Entity> {
    std::mem::take(&mut *log.lock().unwrap_or_else(|e| e.into_inner()))
}

/// One kind of thing an [`Extractor`] copies.
trait Step: Send {
    /// Registers what this step needs to hear about on the original world. Called once, on the
    /// first run.
    fn attach(&mut self, _main: &mut World) {}
    /// The original was cleared: forget what was copied, so the next `run` copies everything.
    fn reset(&mut self) {}
    /// Brings `render` up to date with `main`.
    fn run(&mut self, main: &World, render: &mut World);
    /// What this step copies, as [`Extractor::copies`] reports it; `None` for a step of your own.
    fn copies(&self) -> Option<Copied> {
        None
    }
}

/// One thing an [`Extractor`] copies, named by [`std::any::type_name`] — see [`Extractor::copies`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Copied {
    /// A component type, `component::<T>()`.
    Component(&'static str),
    /// A resource type, `resource::<T>()`.
    Resource(&'static str),
    /// The asset type of an `Assets<T>` map, `assets::<T>()`.
    Assets(&'static str),
}

struct ComponentStep<T: Component> {
    /// The original's tick at the last run: a value written after it is newer. 0 copies everything.
    last: u32,
    removed: Log,
    /// What the copy is given of a value: its clone, unless the reader needs less.
    copy: fn(&T) -> T,
}

impl<T: Component> Step for ComponentStep<T> {
    fn copies(&self) -> Option<Copied> {
        Some(Copied::Component(std::any::type_name::<T>()))
    }

    fn attach(&mut self, main: &mut World) {
        let log = Arc::downgrade(&self.removed);
        main.register_on_remove::<T>(move |_, entity| push(&log, entity));
    }

    fn reset(&mut self) {
        self.last = 0;
        drain(&self.removed);
    }

    fn run(&mut self, main: &World, render: &mut World) {
        for entity in drain(&self.removed) {
            // A despawn is the extractor's own list; a component put back on the same frame is
            // newer than `last` and is copied below.
            if !main.is_alive(entity) || main.get::<T>(entity).is_some() {
                continue;
            }
            if render.is_alive(entity) {
                render.remove_component::<T>(entity);
            }
        }
        // What the copy already has is written over where it stands, in one look-up; adding it again
        // asks for the component's info and hooks each time, for every moving node of every frame.
        // Where a hook on the copy hears the write, it is added as before.
        let mut added: Vec<(Entity, T)> = Vec::new();
        {
            let heard = render.hears_overwrites::<T>();
            let changed = Query::<(Entity, &T), Changed<T>>::new_since(main, self.last);
            let query = changed;
            let mut changed: Vec<(Entity, &T)> = Vec::new();
            query.par_extend_into(&mut changed, |row| row);
            let (render, copy) = (&*render, self.copy);
            // Written over where the copy has it; who the copy has not, answered.
            let write = |changed: &[(Entity, &T)]| {
                // SAFETY: `render` is this function's alone (`&mut`), no other query of it is open, and no
                // entity is in two parts of the list: no row is reached twice.
                let mut held = unsafe { render.query_unchecked::<&mut T>() };
                let mut held = held.lookup();
                let mut added = Vec::new();
                for &(entity, value) in changed {
                    match held.get_mut(entity).filter(|_| !heard) {
                        Some(mut slot) => *slot = copy(value),
                        None => added.push((entity, copy(value))),
                    }
                }
                added
            };
            /// How many a thread takes at a time: of a crowd's world matrices, a tenth of a millisecond.
            #[cfg(not(target_arch = "wasm32"))]
            const SOME: usize = 2048;
            #[cfg(not(target_arch = "wasm32"))]
            if changed.len() > 2 * SOME {
                use rayon::prelude::*;
                let parts: Vec<_> = changed.par_chunks(SOME).map(write).collect();
                added.extend(parts.into_iter().flatten());
            } else {
                added = write(&changed);
            }
            #[cfg(target_arch = "wasm32")]
            {
                added = write(&changed);
            }
        }
        for (entity, value) in added {
            render.spawn_at(entity);
            render.add_component(entity, value);
        }
        self.last = main.tick;
    }
}

struct ResourceStep<T> {
    /// The original's tick at the last run: a resource written after it is copied again.
    last: u32,
    _marker: std::marker::PhantomData<fn() -> T>,
}

impl<T: Clone + Send + Sync + 'static> Step for ResourceStep<T> {
    fn copies(&self) -> Option<Copied> {
        Some(Copied::Resource(std::any::type_name::<T>()))
    }

    fn reset(&mut self) {
        self.last = 0;
    }

    fn run(&mut self, main: &World, render: &mut World) {
        let value = main.get_resource::<T>().and_then(|r| {
            let stale = r.change_tick() > self.last || render.resource_change_tick::<T>().is_none();
            stale.then(|| (*r).clone())
        });
        match value {
            Some(value) => render.insert_resource(value),
            None if main.resource_change_tick::<T>().is_none() => {
                render.remove_resource::<T>();
            }
            None => {}
        }
        self.last = main.tick;
    }
}

struct AssetsStep<T> {
    /// The original map's identity and revision at the last run; `None` copies everything.
    seen: Option<(u64, u64)>,
    _marker: std::marker::PhantomData<fn() -> T>,
}

impl<T: Clone + Send + Sync + 'static> Step for AssetsStep<T> {
    fn copies(&self) -> Option<Copied> {
        Some(Copied::Assets(std::any::type_name::<T>()))
    }

    fn reset(&mut self) {
        self.seen = None;
    }

    fn run(&mut self, main: &World, render: &mut World) {
        let Some(original) = main.get_resource::<Assets<T>>() else {
            render.remove_resource::<Assets<T>>();
            self.seen = None;
            return;
        };
        if render.resource_change_tick::<Assets<T>>().is_none() {
            render.insert_resource(Assets::<T>::new());
            self.seen = None;
        }
        let Some(mut copy) = render.get_resource_mut::<Assets<T>>() else {
            // Only a guard held on the copy's map stops this; the next run catches up.
            return;
        };
        let since = match self.seen {
            Some((identity, revision)) if identity == original.identity() => {
                if original.last_removal() > revision {
                    copy.retain_ids(|id| original.contains_id(id));
                }
                revision
            }
            // A first run, or the original's map was replaced by another: start over.
            _ => {
                copy.retain_ids(|_| false);
                0
            }
        };
        for (id, asset) in original.changed_since(since) {
            copy.insert_id(id, asset.clone());
        }
        self.seen = Some((original.identity(), original.revision()));
    }
}

struct CustomStep<F>(F);

impl<F: FnMut(&World, &mut World) + Send> Step for CustomStep<F> {
    fn run(&mut self, main: &World, render: &mut World) {
        (self.0)(main, render)
    }
}

/// Keeps one world a copy of the chosen parts of another — see the [module](self) for what it
/// copies, when, and what it does not.
///
/// An extractor serves **one** original world: the first [`run`](Self::run) registers a despawn
/// hook and a removal hook per component type on it, and later runs read what those recorded.
#[derive(Default)]
pub struct Extractor {
    steps: Vec<Box<dyn Step>>,
    /// Steps that have registered their hooks; the rest attach on the next run.
    attached: usize,
    despawned: Log,
    hooked: bool,
    /// The original's [`World::reset_epoch`] at the last run; a different one means it was cleared.
    epoch: Option<u64>,
}

impl std::fmt::Debug for Extractor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Extractor")
            .field("steps", &self.steps.len())
            .field("epoch", &self.epoch)
            .finish()
    }
}

impl Extractor {
    /// An extractor that copies nothing yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Copies `T` on every entity that has it, as it changes, and takes it off the copy when it is
    /// removed.
    pub fn component<T: Component>(&mut self) -> &mut Self {
        self.component_as::<T>(T::clone)
    }

    /// [`component`](Self::component), with `copy` making the value the copy holds instead of a
    /// clone: for a component that carries more than the reading side reads. A skeleton's poses are
    /// two vectors of matrices that its draw never looks at, the GPU having them already; cloned for
    /// every mesh of 240 characters they were half of a frame's preparation.
    pub fn component_as<T: Component>(&mut self, copy: fn(&T) -> T) -> &mut Self {
        self.steps.push(Box::new(ComponentStep::<T> {
            last: 0,
            removed: Log::default(),
            copy,
        }));
        self
    }

    /// Copies the resource `T` whole when it was written since the last run (or the copy has none),
    /// and removes it from the copy while the original has none.
    ///
    /// A write is an insertion or a mutable dereference of `ResMut<T>` / a write guard, so a
    /// resource the game only reads is cloned once; one it touches every frame is cloned every
    /// frame.
    pub fn resource<T: Clone + Send + Sync + 'static>(&mut self) -> &mut Self {
        self.steps.push(Box::new(ResourceStep::<T> {
            last: 0,
            _marker: std::marker::PhantomData,
        }));
        self
    }

    /// Keeps the copy's [`Assets<T>`] holding what the original's holds, under the same ids, so a
    /// `Handle<T>` copied onto an entity (`component::<Handle<T>>()`) resolves in the copy.
    ///
    /// Incremental: an entry added, inserted or taken with [`Assets::get_mut`] since the last run is
    /// cloned; one removed or collected is removed. A map that replaced the original's is copied
    /// whole. The copy's map mirrors the original's: an entry the reading side stores in it itself
    /// is removed the next time the original loses one.
    pub fn assets<T: Clone + Send + Sync + 'static>(&mut self) -> &mut Self {
        self.steps.push(Box::new(AssetsStep::<T> {
            seen: None,
            _marker: std::marker::PhantomData,
        }));
        self
    }

    /// What this extractor copies, in the order it was told — the component, resource and asset
    /// types, not the steps of your own. For a check that a copy holds what its reader needs.
    pub fn copies(&self) -> Vec<Copied> {
        self.steps.iter().filter_map(|step| step.copies()).collect()
    }

    /// A step of your own, run on every run after the steps added before it.
    pub fn step(&mut self, step: impl FnMut(&World, &mut World) + Send + 'static) -> &mut Self {
        self.steps.push(Box::new(CustomStep(step)));
        self
    }

    /// Brings `render` up to date with `main`: despawns first, then each step in the order it was
    /// added.
    ///
    /// Moves `main`'s change tick on by one afterwards, so that a write made after this run —
    /// even with no schedule run in between to advance the tick — is newer than what it copied.
    ///
    /// **And `render`'s**, so that a reader of the copy asking what changed since its last look
    /// (`World::query_since`, kept one short of the tick) sees what this run brought and nothing
    /// older. Nothing runs a schedule on a copy, so until 2026-11-24 its tick stood at 1 for ever,
    /// every such question answered "everything", and the draw's per-object cache
    /// (`systems/render/kept.rs` in the facade) was thrown away and rebuilt every frame: ten
    /// thousand still cubes walked the whole way, 1.2 million times in 120 frames, none of them kept.
    pub fn run(&mut self, main: &mut World, render: &mut World) {
        if !self.hooked {
            let log = Arc::downgrade(&self.despawned);
            main.register_despawn_hook(move |_, entity| push(&log, entity));
            self.hooked = true;
        }
        for step in &mut self.steps[self.attached..] {
            step.attach(main);
        }
        self.attached = self.steps.len();

        let epoch = main.reset_epoch();
        if self.epoch.is_some_and(|seen| seen != epoch) {
            render.clear_entities();
            drain(&self.despawned);
            for step in &mut self.steps {
                step.reset();
            }
        }
        self.epoch = Some(epoch);

        // (A dead one, or one the copy never had, is passed over.)
        render.despawn_together(&drain(&self.despawned));
        for step in &mut self.steps {
            step.run(main, render);
        }
        main.advance_change_tick();
        render.advance_change_tick();
    }
}

#[cfg(test)]
mod tests {
    /// A value written over reaches the copy as news — newer than the copy's last look — and a hook
    /// on the copy still hears it.
    #[test]
    fn a_value_written_over_is_news_in_the_copy_and_its_hooks_hear_it() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for hooked in [false, true] {
            let (mut main, mut render) = (World::new(), World::new());
            let heard = Arc::new(AtomicUsize::new(0));
            if hooked {
                let heard = heard.clone();
                render.register_on_set::<Pos>(move |_, _| {
                    heard.fetch_add(1, Ordering::Relaxed);
                });
            }
            let mut extractor = Extractor::new();
            extractor.component::<Pos>();
            let [a, b] = [1.0, 2.0].map(|x| main.spawn_bundle((Pos(x),)));
            extractor.run(&mut main, &mut render);
            let since = render.tick.wrapping_sub(1);
            *main.query_mut::<&mut Pos>().get_mut(a).unwrap() = Pos(5.0);
            extractor.run(&mut main, &mut render);
            assert_eq!(render.get::<Pos>(a), Some(&Pos(5.0)));
            assert_eq!(render.get::<Pos>(b), Some(&Pos(2.0)));
            let news: Vec<Entity> = render
                .query_since::<Entity, Changed<Pos>>(since)
                .iter()
                .collect();
            assert_eq!(news, vec![a], "hooked: {hooked}");
            assert_eq!(heard.load(Ordering::Relaxed), if hooked { 3 } else { 0 });
        }
    }

    /// `component_as` gives the copy what the reader needs, on the first run and on every write after.
    #[test]
    fn a_component_is_copied_as_the_reader_needs_it() {
        let (mut main, mut render) = (World::new(), World::new());
        let mut extractor = Extractor::new();
        extractor.component_as::<Pos>(|p| Pos(p.0.floor()));
        let e = main.spawn_bundle((Pos(1.5),));
        extractor.run(&mut main, &mut render);
        assert_eq!(render.get::<Pos>(e), Some(&Pos(1.0)));
        *main.query_mut::<&mut Pos>().get_mut(e).unwrap() = Pos(7.9);
        extractor.run(&mut main, &mut render);
        assert_eq!(render.get::<Pos>(e), Some(&Pos(7.0)));
        assert_eq!(main.get::<Pos>(e), Some(&Pos(7.9)));
    }

    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct Pos(f32);
    crate::impl_component!(Pos);

    #[derive(Clone, Debug, PartialEq)]
    struct Tag;
    crate::impl_component!(Tag);

    #[derive(Clone, Debug, PartialEq)]
    struct Secret(u8);
    crate::impl_component!(Secret);

    #[derive(Clone, Debug, PartialEq)]
    struct Fog(f32);

    fn pair() -> (World, World, Extractor) {
        let mut extractor = Extractor::new();
        extractor
            .component::<Pos>()
            .component::<Tag>()
            .resource::<Fog>();
        (World::new(), World::new(), extractor)
    }

    fn pos(world: &World, entity: Entity) -> Option<f32> {
        world.get::<Pos>(entity).map(|p| p.0)
    }

    #[test]
    fn entities_arrive_with_the_same_handle_and_only_the_chosen_components() {
        let (mut game, mut render, mut ex) = pair();
        let _gap = game.spawn();
        let a = game.spawn_bundle((Pos(1.0), Secret(7)));
        let b = game.spawn_bundle((Tag,));
        ex.run(&mut game, &mut render);

        assert_eq!(pos(&render, a), Some(1.0));
        assert!(render.get::<Tag>(b).is_some());
        assert!(
            render.get::<Secret>(a).is_none(),
            "a type nobody asked for was copied"
        );
        // The id the copy has not been told about stays free for the original's next spawn.
        let c = game.spawn_bundle((Pos(3.0),));
        ex.run(&mut game, &mut render);
        assert_eq!(pos(&render, c), Some(3.0));
        assert_eq!(render.query::<&Pos>().iter().count(), 2);
    }

    #[test]
    fn only_what_changed_is_copied() {
        let (mut game, mut render, mut ex) = pair();
        let a = game.spawn_bundle((Pos(1.0),));
        let b = game.spawn_bundle((Pos(2.0),));
        ex.run(&mut game, &mut render);

        // Marks on the copy that a full copy would wipe out.
        render.add_component(a, Pos(-1.0));
        render.add_component(b, Pos(-2.0));
        if let Some(mut p) = game.query_mut::<&mut Pos>().get_mut(b) {
            p.0 = 20.0;
        }
        ex.run(&mut game, &mut render);
        assert_eq!(
            pos(&render, a),
            Some(-1.0),
            "an unchanged component was copied again"
        );
        assert_eq!(pos(&render, b), Some(20.0));
    }

    #[test]
    fn a_write_after_a_run_on_the_same_tick_is_seen_by_the_next_run() {
        let (mut game, mut render, mut ex) = pair();
        let a = game.spawn_bundle((Pos(1.0),));
        ex.run(&mut game, &mut render);
        // No schedule runs in between, so nothing else moves the tick.
        if let Some(mut p) = game.query_mut::<&mut Pos>().get_mut(a) {
            p.0 = 5.0;
        }
        ex.run(&mut game, &mut render);
        assert_eq!(pos(&render, a), Some(5.0));
    }

    #[test]
    fn a_reader_of_the_copy_sees_only_what_the_last_run_brought() {
        let (mut game, mut render, mut ex) = pair();
        let a = game.spawn_bundle((Pos(1.0),));
        let b = game.spawn_bundle((Pos(2.0),));
        ex.run(&mut game, &mut render);
        // A reader of the copy, the way the draw's cache reads it: what changed since its last look,
        // then keep one short of the tick.
        let mut since = 0;
        let mut look = |render: &World| {
            let seen: Vec<Entity> = render
                .query_since::<Entity, Changed<Pos>>(since)
                .iter()
                .collect();
            since = render.tick.wrapping_sub(1);
            seen
        };
        assert_eq!(look(&render).len(), 2, "the first look sees everything");
        ex.run(&mut game, &mut render);
        assert!(
            look(&render).is_empty(),
            "a run that copied nothing still showed changes"
        );
        if let Some(mut p) = game.query_mut::<&mut Pos>().get_mut(b) {
            p.0 = 20.0;
        }
        ex.run(&mut game, &mut render);
        assert_eq!(
            look(&render),
            vec![b],
            "only the component this run copied is news"
        );
        let _ = a;
    }

    #[test]
    fn removals_follow_and_a_component_put_back_survives() {
        let (mut game, mut render, mut ex) = pair();
        let a = game.spawn_bundle((Pos(1.0), Tag));
        let b = game.spawn_bundle((Pos(2.0),));
        ex.run(&mut game, &mut render);

        game.remove_component::<Tag>(a);
        game.remove_component::<Pos>(b);
        game.add_component(b, Pos(9.0));
        ex.run(&mut game, &mut render);
        assert!(render.get::<Tag>(a).is_none());
        assert_eq!(pos(&render, a), Some(1.0));
        assert_eq!(pos(&render, b), Some(9.0));
    }

    #[test]
    fn a_despawn_follows_and_a_recycled_id_arrives_as_its_new_generation() {
        let (mut game, mut render, mut ex) = pair();
        let a = game.spawn_bundle((Pos(1.0),));
        ex.run(&mut game, &mut render);

        game.despawn(a);
        let again = game.spawn_bundle((Pos(4.0),));
        assert_eq!(again.id(), a.id(), "the test needs the id recycled");
        ex.run(&mut game, &mut render);
        assert!(!render.is_alive(a));
        assert!(render.is_alive(again));
        assert_eq!(pos(&render, again), Some(4.0));
        assert_eq!(render.query::<&Pos>().iter().count(), 1);
    }

    #[test]
    fn a_cleared_original_is_copied_again_from_nothing() {
        let (mut game, mut render, mut ex) = pair();
        let a = game.spawn_bundle((Pos(1.0),));
        ex.run(&mut game, &mut render);

        game.clear_entities();
        let b = game.spawn_bundle((Pos(2.0),));
        ex.run(&mut game, &mut render);
        // `b` is `a`'s exact handle after a clear (id 0, generation 0); there must be one of it.
        assert_eq!(a, b);
        assert_eq!(render.query::<&Pos>().iter().count(), 1);
        assert_eq!(pos(&render, b), Some(2.0));
    }

    #[test]
    fn resources_are_copied_and_removed() {
        let (mut game, mut render, mut ex) = pair();
        game.insert_resource(Fog(0.5));
        ex.run(&mut game, &mut render);
        assert_eq!(render.get_resource::<Fog>().map(|f| f.0), Some(0.5));
        game.remove_resource::<Fog>();
        ex.run(&mut game, &mut render);
        assert!(render.get_resource::<Fog>().is_none());
    }

    #[test]
    fn a_step_of_your_own_runs_after_the_copies() {
        let (mut game, mut render, mut ex) = pair();
        ex.step(|main, render| {
            let n = main.query::<&Pos>().iter().count();
            let copied = render.query::<&Pos>().iter().count();
            render.insert_resource((n, copied));
        });
        game.spawn_bundle((Pos(1.0),));
        game.spawn_bundle((Pos(2.0),));
        ex.run(&mut game, &mut render);
        assert_eq!(
            render.get_resource::<(usize, usize)>().map(|r| *r),
            Some((2, 2))
        );
    }

    #[test]
    fn spawn_at_takes_an_id_from_whatever_holds_it() {
        let mut world = World::new();
        let own = world.spawn_bundle((Pos(1.0),));
        let wanted = Entity::new(own.id(), 3);
        world.spawn_at(wanted);
        assert!(world.is_alive(wanted));
        assert!(!world.is_alive(own));
        world.add_component(wanted, Pos(2.0));
        assert_eq!(pos(&world, wanted), Some(2.0));
        // Past the high-water mark: the ids skipped are free for the world's own spawns.
        let far = Entity::new(10, 0);
        world.spawn_at(far);
        let next = world.spawn();
        assert!(next.id() < 10, "a skipped id was not put on the free list");
        assert!(world.is_alive(far));
    }

    /// Counts its clones, so a test can tell a copy that happened from one that did not.
    #[derive(Debug, PartialEq)]
    struct Counted(u32);
    static CLONES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    impl Clone for Counted {
        fn clone(&self) -> Self {
            CLONES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Counted(self.0)
        }
    }

    #[test]
    fn a_resource_is_copied_when_written_and_not_otherwise() {
        let clones = || CLONES.load(std::sync::atomic::Ordering::Relaxed);
        let mut ex = Extractor::new();
        ex.resource::<Counted>();
        let (mut game, mut render) = (World::new(), World::new());
        game.insert_resource(Counted(1));

        ex.run(&mut game, &mut render);
        let after_first = clones();
        for _ in 0..3 {
            // Read, and take a write guard only to read through it: neither is a write.
            assert_eq!(game.get_resource::<Counted>().unwrap().0, 1);
            assert_eq!(game.get_resource_mut::<Counted>().unwrap().0, 1);
            ex.run(&mut game, &mut render);
        }
        assert_eq!(
            clones(),
            after_first,
            "an untouched resource was cloned again"
        );

        game.get_resource_mut::<Counted>().unwrap().0 = 2;
        ex.run(&mut game, &mut render);
        assert_eq!(render.get_resource::<Counted>().map(|c| c.0), Some(2));
        assert_eq!(clones(), after_first + 1);

        // The copy lost it (the reading side removed it): copied again though the original is unchanged.
        render.remove_resource::<Counted>();
        ex.run(&mut game, &mut render);
        assert_eq!(render.get_resource::<Counted>().map(|c| c.0), Some(2));
    }

    #[derive(Clone, Debug, PartialEq)]
    struct Shape(&'static str);

    fn shapes(world: &World) -> Vec<(usize, &'static str)> {
        let assets = world
            .get_resource::<Assets<Shape>>()
            .expect("the copy has the map");
        let mut all: Vec<_> = assets.iter().map(|(id, s)| (id.0, s.0)).collect();
        all.sort();
        all
    }

    #[test]
    fn asset_maps_follow_entry_by_entry_and_handles_resolve_in_the_copy() {
        use crate::asset::Handle;
        let mut ex = Extractor::new();
        ex.component::<Handle<Shape>>().assets::<Shape>();
        let (mut game, mut render) = (World::new(), World::new());
        game.insert_resource(Assets::<Shape>::new());
        let (cube, ball) = {
            let mut assets = game.get_resource_mut::<Assets<Shape>>().unwrap();
            (assets.add(Shape("cube")), assets.add(Shape("ball")))
        };
        let holder = game.spawn_bundle((cube.clone(),));
        ex.run(&mut game, &mut render);

        let copied = render
            .get::<Handle<Shape>>(holder)
            .expect("the handle came across")
            .clone();
        assert_eq!(
            render.get_resource::<Assets<Shape>>().unwrap().get(&copied),
            Some(&Shape("cube"))
        );
        assert_eq!(shapes(&render), shapes(&game));

        // Only the entry taken mutably is cloned again; the rest of the copy is the same values.
        game.get_resource_mut::<Assets<Shape>>()
            .unwrap()
            .get_mut(&ball)
            .unwrap()
            .0 = "sphere";
        ex.run(&mut game, &mut render);
        assert_eq!(
            render.get_resource::<Assets<Shape>>().unwrap().get(&ball),
            Some(&Shape("sphere"))
        );

        // A removal and a collection both reach the copy.
        game.get_resource_mut::<Assets<Shape>>()
            .unwrap()
            .remove(&ball);
        game.despawn(holder);
        drop((cube, copied));
        ex.run(&mut game, &mut render); // the copy's handle goes with its entity...
        game.get_resource_mut::<Assets<Shape>>()
            .unwrap()
            .process_drops(); // ...so the asset is collected
        ex.run(&mut game, &mut render);
        assert_eq!(shapes(&game), vec![]);
        assert_eq!(shapes(&render), vec![]);
    }

    #[test]
    fn a_replaced_asset_map_is_copied_whole_and_a_removed_one_goes() {
        let mut ex = Extractor::new();
        ex.assets::<Shape>();
        let (mut game, mut render) = (World::new(), World::new());
        let mut first = Assets::<Shape>::new();
        let _a = first.add(Shape("a"));
        game.insert_resource(first);
        ex.run(&mut game, &mut render);

        // A new map, with fewer changes behind it than the old one had: nothing in it is older
        // than what the copy has seen, and all of it must still arrive.
        let mut second = Assets::<Shape>::new();
        let _b = second.add(Shape("b"));
        game.insert_resource(second);
        ex.run(&mut game, &mut render);
        assert_eq!(shapes(&render), shapes(&game));
        assert_eq!(shapes(&render).len(), 1);

        game.remove_resource::<Assets<Shape>>();
        ex.run(&mut game, &mut render);
        assert!(render.get_resource::<Assets<Shape>>().is_none());
    }

    #[test]
    fn a_cleared_original_copies_its_assets_again() {
        let mut ex = Extractor::new();
        ex.assets::<Shape>();
        let (mut game, mut render) = (World::new(), World::new());
        game.insert_resource(Assets::<Shape>::new());
        let _a = game
            .get_resource_mut::<Assets<Shape>>()
            .unwrap()
            .add(Shape("a"));
        ex.run(&mut game, &mut render);

        // The reading side lost its map's contents; a cleared original resets the extractor.
        render.insert_resource(Assets::<Shape>::new());
        game.clear_entities();
        ex.run(&mut game, &mut render);
        assert_eq!(shapes(&render), shapes(&game));
    }

    /// Its own counter: tests run in parallel, and a shared one would count another test's clones.
    #[derive(Debug, PartialEq)]
    struct Mesh(u32);
    static MESH_CLONES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    impl Clone for Mesh {
        fn clone(&self) -> Self {
            MESH_CLONES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Mesh(self.0)
        }
    }

    #[test]
    fn an_asset_map_clones_only_the_entries_that_changed() {
        let clones = || MESH_CLONES.load(std::sync::atomic::Ordering::Relaxed);
        let mut ex = Extractor::new();
        ex.assets::<Mesh>();
        let (mut game, mut render) = (World::new(), World::new());
        let mut assets = Assets::<Mesh>::new();
        let handles: Vec<_> = (0..10).map(|n| assets.add(Mesh(n))).collect();
        game.insert_resource(assets);
        ex.run(&mut game, &mut render);
        assert_eq!(clones(), 10);

        ex.run(&mut game, &mut render);
        // The map is written every frame by a collection pass, which changes no entry.
        game.get_resource_mut::<Assets<Mesh>>()
            .unwrap()
            .process_drops();
        ex.run(&mut game, &mut render);
        assert_eq!(clones(), 10, "an unchanged entry was cloned again");

        game.get_resource_mut::<Assets<Mesh>>()
            .unwrap()
            .get_mut(&handles[3])
            .unwrap()
            .0 = 30;
        ex.run(&mut game, &mut render);
        assert_eq!(clones(), 11);
        let copy = render.get_resource::<Assets<Mesh>>().unwrap();
        assert_eq!(copy.get(&handles[3]), Some(&Mesh(30)));
        assert_eq!(copy.len(), 10);
    }

    #[test]
    fn an_extractor_says_what_it_copies() {
        let mut ex = Extractor::new();
        ex.component::<Pos>()
            .resource::<Fog>()
            .assets::<Shape>()
            .step(|_, _| {});
        let names: Vec<Copied> = ex.copies();
        assert_eq!(names.len(), 3, "a step of your own is not a copied type");
        assert!(matches!(names[0], Copied::Component(n) if n.ends_with("::Pos")));
        assert!(matches!(names[1], Copied::Resource(n) if n.ends_with("::Fog")));
        assert!(matches!(names[2], Copied::Assets(n) if n.ends_with("::Shape")));
    }
}
