//! Parent/child links between entities, as an extension trait on `World`.
//!
//! The hierarchy is two plain components (a parent link and a child list) kept consistent by
//! [`HierarchyExt`]; there is no separate tree structure. Writing those components directly
//! bypasses the bookkeeping and can leave a parent whose children do not point back.
use crate::component::{Children, Parent};
use crate::entity::Entity;
use crate::world::World;

/// Extends `World` with hierarchy manipulation methods.
pub trait HierarchyExt {
    /// Despawns an entity and all of its descendants recursively.
    fn despawn_recursive(&mut self, entity: Entity);

    /// Adds a child to a parent entity, updating both `Parent` and `Children` components.
    fn add_child(&mut self, parent: Entity, child: Entity);

    /// Removes a child from a parent entity.
    fn remove_child(&mut self, parent: Entity, child: Entity);

    /// Returns `true` if `ancestor` is an ancestor of `descendant` (walking up the
    /// `Parent` chain). Cycle-safe: stops if the existing chain already loops.
    /// Use before reparenting to reject links that would create a hierarchy cycle.
    fn is_ancestor(&self, ancestor: Entity, descendant: Entity) -> bool;

    /// Every entity reachable from `root` down the [`Children`] links, `root` itself first,
    /// then breadth-first — **cycle-safe and duplicate-free**.
    ///
    /// This exists because the same child-list descent kept being written by hand, and a sweep
    /// on 2026-08-25 found **six** copies of it in the engine crates with no visited set at all:
    /// two inside per-frame work (`gizmo-physics-rigid`'s compound-collider gather and
    /// `gizmo-animation`'s target resolve), three in `gizmo-studio` (delete cascade, GC cascade,
    /// selection highlight) and one recursive in `gizmo-editor`'s hierarchy panel. Having one
    /// guarded walker is the point: the next person to need this should not have to remember the
    /// guard.
    ///
    /// **The six did not fail the same way**, so no single symptom describes them — and the
    /// difference is not cosmetic, because it decides what a test for one of them can assert.
    /// The three `gizmo-studio` copies walked an index cursor along a vector they never drained,
    /// so a cycle grew it until the process was killed. The two per-frame walks pop before they
    /// push: on the simple cycle A→B→C→A their stack holds ONE id for the whole infinite run,
    /// so *the stack* is flat. Whether MEMORY is flat is a separate question, answered by the
    /// loop body rather than by the walk — `gizmo-physics-rigid`'s `compound_shapes` appends a
    /// sub-shape per visit, and `gizmo-animation`'s body queues a boxed `CommandQueue` closure
    /// per name-matched visit against a queue nothing drains until the schedule flushes, which
    /// a walk that never returns never reaches. Measured 2026-08-31 on the animation walk with
    /// its guard removed, ten seconds each: a cycle containing a track-named entity peaked at
    /// **523 MB and climbing**; the same cycle built out of nameless entities peaked at
    /// **5.4 MB, flat**. The first version of this paragraph called both walks flat-memory and
    /// was wrong about that one.
    ///
    /// A seventh site is not a walk of ours at all: `gizmo-ui` mirrored each `Children` list
    /// into its layout engine verbatim, and the recursion that then blew the stack was taffy's,
    /// inside `compute_layout`. It is guarded where it mirrors, not by calling this.
    ///
    /// **The two recursive sites do not fail alike either**, which is the other thing the first
    /// version flattened. Both were run with their guard removed on 2026-08-31, capped at 1 GB:
    /// the `gizmo-ui`/taffy one printed `fatal runtime error: stack overflow, aborting` and
    /// died on SIGABRT, the textbook case; the `gizmo-editor` panel never overflowed anything —
    /// egui allocates per recursion level (a fresh `CollapsingState` id, an indented `Ui`,
    /// shapes) far faster than it consumes stack, so it was killed by the allocator past 1 GB.
    /// Both end the process without unwinding. Only one of them is a stack overflow.
    ///
    /// **A cycle is reachable.** `add_child` refuses to build one, but `Children` and [`Parent`]
    /// are ordinary components that `add_component` writes directly, and scene loading writes a
    /// file's parent edges verbatim with no cycle rejection anywhere on that path.
    ///
    /// Duplicate-free matters separately from termination: a *diamond* — the same child id in
    /// two lists — terminates on its own but is visited twice, which double-counts a delete
    /// cascade and adds the same child collider to a compound body twice.
    ///
    /// A child that has died is left out.
    fn descendants_inclusive(&self, root: Entity) -> Vec<Entity>;
}

impl HierarchyExt for World {
    fn despawn_recursive(&mut self, entity: Entity) {
        if self.is_alive(entity) {
            let doomed = leaves_first(self, entity);
            self.despawn_together(&doomed);
        }
    }

    fn add_child(&mut self, parent: Entity, child: Entity) {
        // Refuse a link that would create a `Children` cycle: an entity can't be its
        // own parent, and `child` must not already be an ancestor of `parent`
        // (dragging a node onto its own descendant).
        //
        // This refusal is a courtesy, not a guarantee, and no walker may lean on it: `Parent`
        // and `Children` are ordinary components that `add_component` writes directly, and
        // `SceneData::instantiate_entities` writes a file's parent edges verbatim without
        // passing through here. The three walks this comment used to name as the victims —
        // transform propagation, `despawn_recursive`, scene save — are the wrong list twice
        // over: the first two carry visited sets (the one for `despawn_recursive` is eleven
        // lines above), and the six that genuinely carried none, listed as open work in
        // `docs/ENGINE.md` §3, carry one since 2026-08-30 — three by calling
        // [`HierarchyExt::descendants_inclusive`], three by an inline set of their own.
        // What a cycle costs still depends on who walks it, not on this line: the point of the
        // paragraph is that a walker may not lean on this refusal, and that survives the fix.
        if parent == child || self.is_ancestor(child, parent) {
            return;
        }

        // Remove from old parent first
        if let Some(parent_ptr) =
            self.get_component_ptr(child, crate::component_key::ComponentKey::of::<Parent>())
        {
            // SAFETY: the pointer was keyed by `TypeId::of::<Parent>()`, so it addresses a live
            // `Parent`; the id is copied out immediately, before anything can move the row.
            let old_parent = unsafe { (*(parent_ptr as *const Parent)).0 };
            if old_parent != parent && self.is_alive(old_parent) {
                self.remove_child(old_parent, child);
            }
        }

        // Add Parent component to child
        self.add_component(child, Parent(parent));

        // Add to new parent's Children list
        if let Some(children_ptr) =
            self.get_component_mut_ptr(parent, crate::component_key::ComponentKey::of::<Children>())
        {
            // SAFETY: keyed by `TypeId::of::<Children>()` and obtained from `&mut self`, so this
            // is the only live reference to that component; it is used and dropped inside this
            // block, with no structural change in between.
            let children = unsafe { &mut *(children_ptr as *mut Children) };
            if !children.0.contains(&child) {
                children.0.push(child);
            }
        } else {
            self.add_component(parent, Children(vec![child]));
        }
    }

    fn remove_child(&mut self, parent: Entity, child: Entity) {
        self.remove_component::<Parent>(child);

        if let Some(children_ptr) =
            self.get_component_mut_ptr(parent, crate::component_key::ComponentKey::of::<Children>())
        {
            // SAFETY: as in `add_child` — right type by construction, exclusive by `&mut self`,
            // consumed before any structural change.
            let children = unsafe { &mut *(children_ptr as *mut Children) };
            children.0.retain(|&c| c != child);
        }
    }

    fn descendants_inclusive(&self, root: Entity) -> Vec<Entity> {
        let children = self.query::<&Children>();
        let mut out = vec![root];
        let mut seen = std::collections::HashSet::from([root]);
        let mut i = 0;
        // `out` doubles as the queue: everything already in it has been enqueued exactly once,
        // which is what `seen` enforces. Pushing only unseen ids is what makes a cycle
        // terminate and a diamond visit its shared child once.
        while i < out.len() {
            if let Some(list) = children.get(out[i]) {
                for &child in &list.0 {
                    // A child written in directly can be dead, and its id someone else's by now.
                    if self.is_alive(child) && seen.insert(child) {
                        out.push(child);
                    }
                }
            }
            i += 1;
        }
        out
    }

    fn is_ancestor(&self, ancestor: Entity, descendant: Entity) -> bool {
        let parents = self.query::<&Parent>();
        let mut visited = std::collections::HashSet::new();
        let mut current = descendant;
        // Walk up the Parent chain. `visited` also makes this safe if the existing
        // hierarchy already contains a cycle (stop instead of looping forever).
        while visited.insert(current) {
            match parents.get(current).map(|p| p.0) {
                Some(parent) if !self.is_alive(parent) => return false,
                Some(parent) if parent == ancestor => return true,
                Some(parent) => current = parent,
                None => return false,
            }
        }
        false
    }
}

/// `root` and everything under it, each after everything under *it* — the order a subtree is
/// despawned in. Cycle-safe, and without recursion: a chain as long as you like is a longer list, not
/// a deeper stack.
fn leaves_first(world: &World, root: Entity) -> Vec<Entity> {
    let children = world.query::<&Children>();
    let mut seen = std::collections::HashSet::from([root]);
    let mut stack = vec![root];
    let mut out = Vec::new();
    // Parent before child, last child first; read backwards, that is what is wanted.
    while let Some(e) = stack.pop() {
        out.push(e);
        if let Some(list) = children.get(e) {
            let alive = list.0.iter().copied().filter(|c| world.is_alive(*c));
            stack.extend(alive.filter(|c| seen.insert(*c)));
        }
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::World;

    /// **A link to a dead entity stays a link to the dead entity,** whoever gets its id next. The
    /// lists held raw ids, so a `Children` or `Parent` written directly quietly came to mean a
    /// stranger once the id was recycled.
    #[test]
    fn a_stale_link_does_not_reach_the_entity_that_got_its_id() {
        let mut world = World::new();
        let parent = world.spawn();
        let dead = world.spawn();
        world.despawn(dead);
        let stranger = world.spawn();
        assert_eq!(
            stranger.id(),
            dead.id(),
            "the id is recycled, which is the case being tested"
        );

        world.add_component(parent, Children(vec![dead]));
        assert_eq!(
            world.descendants_inclusive(parent),
            vec![parent],
            "the stranger is not under the parent",
        );

        let other = world.spawn();
        world.add_component(other, Parent(dead));
        assert_eq!(
            world.get::<Parent>(other).map(|p| p.0),
            Some(dead),
            "it still names who it named"
        );
        assert!(!world.is_alive(world.get::<Parent>(other).expect("the link").0));

        // Reparenting away from a dead parent leaves the stranger's own list alone.
        let their_child = world.spawn();
        world.add_child(stranger, their_child);
        world.add_child(parent, other);
        assert_eq!(
            world.get::<Children>(stranger).map(|c| c.0.clone()),
            Some(vec![their_child])
        );
        assert_eq!(world.get::<Parent>(other).map(|p| p.0), Some(parent));

        // A recursive despawn does not follow a dead entry into the stranger.
        world.despawn_recursive(parent);
        assert!(
            world.is_alive(stranger),
            "despawn_recursive followed a dead child's id"
        );
    }

    #[test]
    fn test_hierarchy_add_remove() {
        let mut world = World::new();
        let parent = world.spawn();
        let child = world.spawn();

        world.add_child(parent, child);

        // Check if Parent component is added to child
        if let Some(parent_ptr) =
            world.get_component_ptr(child, crate::component_key::ComponentKey::of::<Parent>())
        {
            // SAFETY: test-local — the pointer was looked up by `TypeId::of::<Parent>()`, so the cast matches
            // the bytes, and the world outlives this read.
            let linked = unsafe { (*(parent_ptr as *const Parent)).0 };
            assert_eq!(linked, parent);
        } else {
            panic!("Child missing Parent component");
        }

        // Check if Children component is updated
        if let Some(children_ptr) =
            world.get_component_ptr(parent, crate::component_key::ComponentKey::of::<Children>())
        {
            // SAFETY: test-local — the pointer was looked up by `TypeId::of::<Children>()`, so the cast matches
            // the bytes, and the world outlives this read.
            let children = unsafe { &*(children_ptr as *const Children) };
            assert_eq!(children.0.len(), 1);
            assert_eq!(children.0[0], child);
        } else {
            panic!("Parent missing Children component");
        }

        // Remove child
        world.remove_child(parent, child);

        // Child should not have Parent component anymore
        assert!(world
            .get_component_ptr(child, crate::component_key::ComponentKey::of::<Parent>())
            .is_none());

        // Parent should have empty Children list
        if let Some(children_ptr) =
            world.get_component_ptr(parent, crate::component_key::ComponentKey::of::<Children>())
        {
            // SAFETY: test-local — the pointer was looked up by `TypeId::of::<Children>()`, so the cast matches
            // the bytes, and the world outlives this read.
            let children = unsafe { &*(children_ptr as *const Children) };
            assert_eq!(children.0.len(), 0);
        }
    }

    #[test]
    fn test_despawn_recursive() {
        let mut world = World::new();
        let p1 = world.spawn();
        let c1 = world.spawn();
        let c2 = world.spawn();
        let gc1 = world.spawn();

        world.add_child(p1, c1);
        world.add_child(p1, c2);
        world.add_child(c1, gc1);

        assert_eq!(world.entity_count(), 4);

        // Despawn root
        world.despawn_recursive(p1);

        // Entities should be marked for despawn, process them by calling despawn queue?
        // Wait, despawn is immediate through `entities_to_despawn` loop
        assert_eq!(world.entity_count(), 0);
    }

    #[test]
    fn despawn_recursive_survives_children_cycle() {
        let mut world = World::new();
        let a = world.spawn();
        let b = world.spawn();
        // A `Children` cycle with no matching `Parent` back-edges — reachable from a
        // loaded scene file or direct component edits, where the per-node parent
        // detach can't break the loop. The old recursive walk had no visited set and
        // recursed forever (stack overflow); with the guard it terminates.
        world.add_component(a, Children(vec![b]));
        world.add_component(b, Children(vec![a]));
        assert_eq!(world.entity_count(), 2);

        world.despawn_recursive(a);

        assert_eq!(
            world.entity_count(),
            0,
            "both nodes despawn; no infinite recursion"
        );
    }

    #[test]
    fn add_child_refuses_cycle_creating_reparent() {
        let mut world = World::new();
        let a = world.spawn();
        let b = world.spawn();
        let c = world.spawn();
        world.add_child(a, b); // a -> b
        world.add_child(b, c); // b -> c  (chain a -> b -> c)

        assert!(world.is_ancestor(a, c), "a is an ancestor of c");
        assert!(!world.is_ancestor(c, a));

        // Dragging a under its own descendant c would create a cycle → refused.
        world.add_child(c, a);
        assert!(
            world
                .get_component_ptr(a, crate::component_key::ComponentKey::of::<Parent>())
                .is_none(),
            "cyclic reparent must be refused: a stays a root"
        );
        // Self-parenting is also refused.
        world.add_child(a, a);
        assert!(
            world
                .get_component_ptr(a, crate::component_key::ComponentKey::of::<Parent>())
                .is_none(),
            "self-parent must be refused"
        );

        // A legitimate reparent still works: d -> a -> b -> c.
        let d = world.spawn();
        world.add_child(d, a);
        assert!(
            world.is_ancestor(d, c),
            "valid reparent kept the chain intact"
        );
    }

    /// Runs `f` on a worker thread and fails if it has not finished within `secs`.
    ///
    /// Every guard tested below protects against an UNBOUNDED walk, and an unbounded walk has
    /// no assertion to disagree with: the natural test does not fail, it hangs, and a suite that
    /// hangs covers less than one that goes red — the same argument `CLAUDE.md` makes for
    /// `--no-fail-fast`. The `World` is built inside the closure so nothing has to cross a
    /// thread boundary. A worker left spinning does not keep the harness alive: the process ends
    /// when the main thread is done.
    ///
    /// It bounds the WAIT, not the work. A timeout here means a detached thread is still running
    /// `descendants_inclusive` — which allocates, pushing an id per iteration — for the rest of
    /// the binary. So a red from this helper wants investigating rather than living in the suite
    /// under `--no-fail-fast`; on the ~13 GB machine `CLAUDE.md` describes, leaving one to run is
    /// how a clear failure turns into an allocation abort somewhere unrelated.
    ///
    /// The wall-clock deadline is safe under the Miri job, which runs `hierarchy::tests` by name
    /// with `-Zmiri-disable-isolation` — i.e. against the REAL clock, in an interpreter orders of
    /// magnitude slower than native. Measured 2026-08-30 rather than assumed: the whole filtered
    /// set, all ten tests, takes **4.76 s** under Miri, so each deadline keeps roughly a tenfold
    /// margin and no `#[cfg_attr(miri, ignore)]` is needed to buy it.
    fn within<T: Send + 'static>(secs: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        match rx.recv_timeout(std::time::Duration::from_secs(secs)) {
            Ok(value) => value,
            // Told apart on purpose. `expect` collapses both arms, and the two mean opposite
            // things: `Disconnected` arrives the instant the worker panics — its own message is
            // already on stdout — and reporting that as "looped for ten seconds" sends the next
            // reader hunting a cycle that never existed.
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                panic!("the walk did not terminate within {secs}s — a `Children` cycle looped")
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                panic!("the walk panicked before answering; its own message is above")
            }
        }
    }

    /// `Children` written directly, bypassing `add_child`'s cycle refusal — which is exactly how
    /// a cycle reaches the engine in practice, since scene loading writes a file's parent edges
    /// verbatim.
    fn link(world: &mut World, parent: Entity, children: &[Entity]) {
        world.add_component(parent, Children(children.to_vec()));
    }

    /// The documented order: `root` first, then breadth-first.
    ///
    /// The fixture BRANCHES on purpose. A chain cannot tell the orders apart — breadth-first,
    /// depth-first and any parent-before-child walk all return `[a, b, c]` — so a chain-shaped
    /// test asserting "breadth-first" claims more than it checks, and a rewrite of the walker
    /// into a `stack.pop()` depth-first would pass it. Here a → [b, c] and b → [d]: breadth-first
    /// is `[a, b, c, d]` and depth-first would be `[a, b, d, c]`.
    #[test]
    fn descendants_are_returned_root_first_then_breadth_first() {
        let ids = within(10, || {
            let mut world = World::new();
            let (a, b, c, d) = (world.spawn(), world.spawn(), world.spawn(), world.spawn());
            world.add_child(a, b);
            world.add_child(a, c);
            world.add_child(b, d);
            (world.descendants_inclusive(a), a, b, c, d)
        });
        let (out, a, b, c, d) = ids;
        assert_eq!(
            out,
            vec![a, b, c, d],
            "root, then both siblings, then the grandchild"
        );
    }

    #[test]
    fn an_entity_with_no_children_is_its_own_only_descendant() {
        let (out, a) = within(10, || {
            let mut world = World::new();
            let a = world.spawn();
            (world.descendants_inclusive(a), a)
        });
        // The identity, not just the count: `vec![0]` or somebody else's id would satisfy a
        // length check while making the name of this test false.
        assert_eq!(out, vec![a]);
    }

    /// The guard's reason for existing: without it this call never returns.
    #[test]
    fn a_children_cycle_terminates_instead_of_looping() {
        let out = within(10, || {
            let mut world = World::new();
            let (a, b, c) = (world.spawn(), world.spawn(), world.spawn());
            link(&mut world, a, &[b]);
            link(&mut world, b, &[c]);
            link(&mut world, c, &[a]); // …and back to the root.
            world.descendants_inclusive(a)
        });
        assert_eq!(
            out.len(),
            3,
            "each entity of the cycle is visited exactly once"
        );
    }

    /// A one-entity cycle — the shortest one, and the one `add_child` names explicitly.
    #[test]
    fn a_self_parenting_entity_terminates() {
        let out = within(10, || {
            let mut world = World::new();
            let a = world.spawn();
            link(&mut world, a, &[a]); // its own child
            world.descendants_inclusive(a)
        });
        assert_eq!(
            out.len(),
            1,
            "an entity that is its own child is still one entity"
        );
    }

    /// A DIAMOND terminates on its own, so this is not about hanging: it is about counting.
    /// Visiting the shared child twice double-counts a delete cascade and adds the same child
    /// collider to a compound body twice.
    #[test]
    fn a_diamond_visits_its_shared_child_once() {
        let out = within(10, || {
            let mut world = World::new();
            let (a, b, c, d) = (world.spawn(), world.spawn(), world.spawn(), world.spawn());
            link(&mut world, a, &[b, c]);
            link(&mut world, b, &[d]);
            link(&mut world, c, &[d]); // same child, reachable two ways
            (world.descendants_inclusive(a), d)
        });
        let (out, d) = out;
        assert_eq!(out.len(), 4, "a, b, c, d — d once, not twice");
        assert_eq!(out.iter().filter(|&&id| id == d).count(), 1);
    }

    /// A child written in directly that has since died is left out: its id may be someone else's.
    #[test]
    fn a_dead_child_is_left_out_of_the_descendants() {
        let mut world = World::new();
        let root = world.spawn();
        let dead = world.spawn();
        world.despawn(dead);
        world.add_component(root, Children(vec![dead]));
        assert_eq!(world.descendants_inclusive(root), vec![root]);
    }

    /// A plain `despawn` of a child takes it out of its parent's list. Before, the id stayed —
    /// and once recycled, the parent listed whatever entity got the id next as its child.
    #[test]
    fn despawning_a_child_takes_it_out_of_its_parents_list() {
        let mut world = World::new();
        let parent = world.spawn();
        let a = world.spawn();
        let b = world.spawn();
        world.add_child(parent, a);
        world.add_child(parent, b);
        world.despawn(a);
        let children = world.query::<&Children>().get(parent).map(|c| c.0.clone());
        assert_eq!(children, Some(vec![b]), "only the living child is listed");
        let stranger = world.spawn();
        assert_eq!(
            stranger.id(),
            a.id(),
            "the id is recycled — which is what made the old list lie"
        );
        let children = world.query::<&Children>().get(parent).map(|c| c.0.clone());
        assert_eq!(
            children,
            Some(vec![b]),
            "and the stranger is not the parent's child"
        );
    }

    /// A plain `despawn` of a parent leaves its children alive, as roots: their `Parent` named an
    /// id that a recycled entity would answer to.
    #[test]
    fn despawning_a_parent_makes_its_children_roots() {
        let mut world = World::new();
        let grandparent = world.spawn();
        let parent = world.spawn();
        let child = world.spawn();
        world.add_child(grandparent, parent);
        world.add_child(parent, child);
        world.despawn(parent);
        assert!(
            world.is_alive(child),
            "a plain despawn does not take the children"
        );
        assert!(
            world.query::<&Parent>().get(child).is_none(),
            "the orphan is a root now"
        );
        let listed = world
            .query::<&Children>()
            .get(grandparent)
            .map(|c| c.0.clone());
        assert_eq!(
            listed,
            Some(vec![]),
            "and the grandparent no longer lists the parent"
        );
    }

    /// `despawn_recursive` still takes the whole subtree, now that each despawn also unlinks.
    #[test]
    fn despawn_recursive_still_takes_the_subtree() {
        let mut world = World::new();
        let root = world.spawn();
        let mid = world.spawn();
        let leaf = world.spawn();
        let other = world.spawn();
        world.add_child(root, mid);
        world.add_child(mid, leaf);
        world.despawn_recursive(root);
        assert!(!world.is_alive(root) && !world.is_alive(mid) && !world.is_alive(leaf));
        assert!(world.is_alive(other));
    }

    /// A subtree goes leaves first, each child in its order; a hook still finds an entity's `Parent`,
    /// the surviving parent forgets the root and only it, and a chain deeper than any stack is only long.
    #[test]
    fn a_subtree_goes_leaves_first_and_its_hooks_see_the_parent() {
        use std::sync::{Arc, Mutex};
        let mut world = World::new();
        let [top, stays, root, a, b, leaf] = std::array::from_fn(|_| world.spawn());
        for (parent, child) in [(top, stays), (top, root), (root, a), (root, b), (a, leaf)] {
            world.add_child(parent, child);
        }
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        world.register_despawn_hook(move |world, e| {
            let parent = world.get::<Parent>(e).map(|p| p.0);
            log.lock().unwrap().push((e, parent));
        });
        world.despawn_recursive(root);
        assert_eq!(
            *seen.lock().unwrap(),
            [
                (leaf, Some(a)),
                (a, Some(root)),
                (b, Some(root)),
                (root, Some(top))
            ]
        );
        assert_eq!(world.get::<Children>(top).unwrap().0, [stays]);

        let first = world.spawn();
        let mut last = first;
        // (Miri checks every access: there the chain is only long enough to be one.)
        for _ in 0..if cfg!(miri) { 200 } else { 200_000 } {
            let next = world.spawn();
            world.add_component(next, Parent(last));
            world.add_component(last, Children(vec![next]));
            last = next;
        }
        world.despawn_recursive(first);
        assert!(!world.is_alive(first) && !world.is_alive(last));
        assert_eq!(world.entity_count(), 2);
    }

    /// Despawned together, an entity that is not going loses the link to one that is, both ways.
    #[test]
    fn what_is_not_going_is_unlinked_from_what_is() {
        let mut world = World::new();
        let [top, gone, too, orphan] = std::array::from_fn(|_| world.spawn());
        for (parent, child) in [(top, gone), (gone, too), (gone, orphan)] {
            world.add_child(parent, child);
        }
        world.despawn_together(&[gone, too]);
        assert!(world.get::<Children>(top).unwrap().0.is_empty());
        assert!(world.is_alive(orphan) && world.get::<Parent>(orphan).is_none());
        assert_eq!(world.entity_count(), 2);
    }
}
