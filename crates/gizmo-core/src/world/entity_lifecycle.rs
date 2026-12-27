use super::{Entities, World};
use crate::archetype::EntityLocation;
use crate::component_key::ComponentKey;
use crate::entity::Entity;

/// Why [`World::clone_entity`] made nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CloneEntityError {
    /// The source id has no row: despawned, never spawned, or reserved and not yet flushed.
    NoSuchEntity(u32),
    /// The source carries this component, defined at runtime with drop glue and no clone glue — a
    /// copy of its bytes would be a second owner of what it owns.
    NotCloneable(ComponentKey),
}

impl std::fmt::Display for CloneEntityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSuchEntity(id) => write!(f, "entity {id} has no row to clone"),
            Self::NotCloneable(key) => write!(
                f,
                "{key:?} has drop glue and no clone glue, so it cannot be cloned"
            ),
        }
    }
}

impl std::error::Error for CloneEntityError {}

impl World {
    /// Allocates an entity id and materialises it immediately, so the returned handle is
    /// usable for `add_component` on the very next line.
    ///
    /// The new entity has no components and lives in the empty archetype. Ids of despawned
    /// entities are recycled FIFO — the id freed longest ago comes back first — and each
    /// recycle bumps the generation, so old handles to that id stop being
    /// [`World::is_alive`].
    ///
    /// # Panics
    /// If the [`Entities`] resource has been removed from the world, or if the id space
    /// (`u32::MAX` ids ever allocated) is exhausted.
    pub fn spawn(&mut self) -> Entity {
        let entity = {
            let entities = self
                .get_resource::<Entities>()
                .expect("Entities resource not initialized");
            entities.reserve_entity()
        };

        self.flush_spawn(entity);
        entity
    }

    /// Spawns an entity with exactly this handle — id and generation — for a world that mirrors
    /// another world's entities ([`crate::extract::Extractor`]). Whatever else holds the id here,
    /// a stale generation of it or an entity this world spawned for itself, is despawned first:
    /// in a mirror the id belongs to the world being mirrored. Does nothing when `entity` is
    /// already alive here.
    ///
    /// A world that is mirrored into should not also [`spawn`](Self::spawn) its own entities:
    /// its allocator hands out the ids the original has not used yet, and the original's next
    /// spawn takes them back through this function.
    ///
    /// # Panics
    /// For [`Entity::INVALID`], or if the [`Entities`] resource has been removed from the world.
    pub fn spawn_at(&mut self, entity: Entity) {
        if self.is_alive(entity) && self.entity_location(entity.id()).is_valid() {
            return;
        }
        let reserve = |world: &World| {
            world
                .get_resource::<Entities>()
                .expect("Entities resource not initialized")
                .reserve_exact(entity)
        };
        if let Err(occupant) = reserve(self) {
            assert!(
                occupant.id() != u32::MAX,
                "spawn_at: Entity::INVALID cannot be spawned"
            );
            if self.is_alive(occupant) {
                self.despawn(occupant);
            }
            if let Err(occupant) = reserve(self) {
                // Reserved but never flushed (a `Commands::spawn` still in its queue): free it.
                self.get_resource::<Entities>()
                    .expect("Entities resource not initialized")
                    .free(occupant);
                reserve(self).expect("spawn_at: the id is free after its occupant was released");
            }
        }
        self.flush_spawn(entity);
    }

    /// Spawns a `Bundle` in one go — creates the entity and adds all of its
    /// components.
    ///
    /// ```
    /// # use gizmo_core::prelude::*;
    /// # #[derive(Clone)] struct Health(u32);
    /// # gizmo_core::impl_component!(Health);
    /// # let mut world = World::new();
    /// // Any `Bundle` will do: a tuple of components, or a named bundle struct from the
    /// // layers above, such as `MeshBundle`.
    /// let player = world.spawn_bundle((EntityName("Player".to_string()), Health(100)));
    ///
    /// assert_eq!(
    ///     world.query::<&EntityName>().get(player).unwrap().0.as_str(),
    ///     "Player"
    /// );
    /// assert_eq!(world.query::<&Health>().get(player).unwrap().0, 100);
    /// ```
    pub fn spawn_bundle<B: crate::component::Bundle>(&mut self, bundle: B) -> Entity {
        let entity = self.spawn();
        bundle.apply(self, entity);
        entity
    }

    /// Gives storage to an id that was already reserved from [`Entities`]: appends it as a
    /// new row of the empty archetype and records its `EntityLocation`. This is the second
    /// half of [`World::spawn`], exposed so a deferred spawn can hand out the id from
    /// `&World` and commit the storage later under `&mut World`.
    ///
    /// Call it exactly once per reserved id. A second call for the same id pushes another row
    /// into the empty archetype and overwrites the recorded location, orphaning the first —
    /// that is still the caller's to avoid, and it is a `debug_assert` here rather than a
    /// silent corruption.
    ///
    /// **A flush for an id that is no longer alive is a no-op, since 2026-08-31.** That is not
    /// a contract the caller can be asked to keep: `Commands::spawn` hands the handle out the
    /// moment it reserves the id, and despawning it before the queue is applied is ordinary
    /// use. The queued flush then ran anyway and appended a row for a dead id — and because
    /// `despawn` returned that id to the allocator, the very next `spawn` took it back and
    /// appended a SECOND row, leaving the empty archetype listing one id twice with only the
    /// later row recorded. Measured before the fix: `entity 0 at archetype 0 row 0, location
    /// says archetype 0 row 1`.
    ///
    /// Anything reachable from an entity in that state reads or writes the wrong row, and it is
    /// also the reason `World::compact` cannot yet truncate `entity_locations`: an entity
    /// listed in an archetype with no matching location is exactly what truncation must not
    /// find. See `docs/ENGINE.md` §3.
    pub fn flush_spawn(&mut self, entity: Entity) {
        if !self.is_alive(entity) {
            tracing::debug!(
                entity = entity.id(),
                "flush_spawn: id was freed between its reservation and this flush; skipped"
            );
            return;
        }
        debug_assert!(
            !self.entity_location(entity.id()).is_valid(),
            "flush_spawn called twice for entity {}: the first row it was given is now \
             orphaned, listed in the archetype with nothing pointing at it",
            entity.id()
        );

        // Yeni entity'yi boş archetype'a kaydet
        self.archetype_index.on_spawn(entity);

        // Entity location tracking — boş archetype (id=0), row = entity'nin sırası
        let eid = entity.id();
        let loc_idx = eid as usize;
        let row = self.archetype_index.archetypes[0].len() as u32 - 1;

        if loc_idx >= self.entity_locations.len() {
            self.entity_locations
                .resize(loc_idx + 1, EntityLocation::INVALID);
        }
        self.set_location(
            loc_idx,
            EntityLocation {
                archetype_id: 0,
                row,
            },
        );
        tracing::trace!(entity = eid, row, "spawn: entity placed in empty archetype");
    }

    // Eski A3 bridge ve rebuild metodları silindi (Archetype artık authoritative).

    /// Rebuilds a handle for a raw id from the allocator alone: `Some` carrying the id's
    /// *current* generation whenever the id has ever been allocated and is not on the free
    /// list, `None` otherwise.
    ///
    /// Weaker than [`World::entity`], which additionally demands live archetype storage: an
    /// id reserved through `Commands::spawn` but not yet flushed is `Some` here and `None`
    /// there. Neither can recover the generation an old handle had — a recycled id resolves
    /// to its new occupant.
    ///
    /// # Panics
    /// If the [`Entities`] resource has been removed from the world.
    pub fn get_entity(&self, id: u32) -> Option<Entity> {
        let entities = self
            .get_resource::<Entities>()
            .expect("Entities resource not initialized");
        let state = entities.state.lock().unwrap_or_else(|e| e.into_inner());
        if (id as usize) < state.generations.len() && !state.free_set.contains(&id) {
            return Some(Entity::new(id, state.generations[id as usize]));
        }
        None
    }

    /// The deep-copy (O(1) Prefab Splicing) operation.
    /// Produces N new copies of an existing Entity, fully contiguous, in the archetype table it is in.
    ///
    /// # Errors
    /// [`CloneEntityError::NoSuchEntity`] if `source_id` has no row (despawned, never spawned, or
    /// reserved and not yet flushed); [`CloneEntityError::NotCloneable`] if it carries a component
    /// defined at runtime with drop glue and none to clone with. Nothing is made in either case.
    #[tracing::instrument(skip_all, name = "clone_entity")]
    pub fn clone_entity(
        &mut self,
        source_id: u32,
        count: usize,
    ) -> Result<Vec<Entity>, CloneEntityError> {
        let loc = match self.entity_locations.get(source_id as usize).copied() {
            Some(l) if l.is_valid() => l,
            _ => return Err(CloneEntityError::NoSuchEntity(source_id)),
        };

        let arch_id = loc.archetype_id as usize;
        let row = loc.row as usize;

        // Before anything is reserved: a copy of the bytes of a value that owns something would be
        // two owners, so an uncloneable component refuses the whole clone.
        let uncloneable = self.archetype_index.archetypes[arch_id]
            .component_types()
            .into_iter()
            .chain(
                self.sparse_sets
                    .iter()
                    .filter(|(_, set)| set.contains(source_id))
                    .map(|(&key, _)| key),
            )
            .find(|key| {
                self.component_infos
                    .get(key)
                    .is_some_and(|info| !info.is_cloneable())
            });
        if let Some(key) = uncloneable {
            return Err(CloneEntityError::NotCloneable(key));
        }
        if count == 0 {
            return Ok(Vec::new());
        }

        // Kilitlenmeleri engellemek için önce ID'leri üretelim
        let mut new_entities = Vec::with_capacity(count);

        {
            let entities_res = self
                .get_resource::<Entities>()
                .expect("Entities resource not initialized");
            for _ in 0..count {
                let e = entities_res.reserve_entity();
                new_entities.push(e);
            }
        }

        // Seçilen Archetype içinde kopyalamayı batch halinde yapıyoruz
        let arch = &mut self.archetype_index.archetypes[arch_id];
        let tick = self.tick;
        // SAFETY: `row` is a live row of this archetype (it is the template entity's own), and
        // `new_entities` has exactly `count` freshly reserved ids — `batch_clone_row`'s contract.
        let new_rows = unsafe { arch.batch_clone_row(row, count, &new_entities, tick) };

        // Location güncellemeleri
        for (i, entity) in new_entities.iter().enumerate() {
            let id = entity.id();
            let row = new_rows[i];
            let idx = id as usize;
            if idx >= self.entity_locations.len() {
                self.entity_locations
                    .resize(idx + 1, EntityLocation::INVALID);
            }
            self.set_location(
                idx,
                EntityLocation {
                    archetype_id: arch_id as u32,
                    row,
                },
            );
            self.archetype_index.entity_archetype.insert(id, arch_id);
            // NOT: on_spawn çağırmıyoruz çünkü batch_clone_row zaten entity'yi
            // doğru archetype'a ekledi. on_spawn boş archetype'a (0) tekrar eklerdi.
        }

        // batch_clone_row only cloned archetype (table) columns. Deep-clone the
        // source's SparseSet components into every clone too, otherwise clones
        // silently lack them.
        let sparse_types: Vec<crate::component_key::ComponentKey> =
            self.sparse_sets.keys().copied().collect();
        for tid in sparse_types {
            if let Some(set) = self.sparse_sets.get_mut(&tid) {
                if set.contains(source_id) {
                    for new_id in new_entities.iter().map(|e| e.id()) {
                        set.clone_entry(source_id, new_id, tick);
                    }
                }
            }
        }

        tracing::debug!(
            source = source_id,
            count,
            archetype = arch_id,
            "clone_entity: prefab splice complete"
        );
        // A clone is a first write of everything it carries, and an index kept by hooks has to hear of it.
        if !self.component_hooks.is_empty() {
            let mut heard: Vec<ComponentKey> = self.archetype_index.archetypes[arch_id]
                .sorted_component_types()
                .iter()
                .copied()
                .filter(|t| self.has_hooks(*t))
                .collect();
            heard.extend(
                self.sparse_sets
                    .iter()
                    .filter(|(t, set)| set.contains(source_id) && self.has_hooks(**t))
                    .map(|(t, _)| *t),
            );
            for &entity in &new_entities {
                for &type_id in &heard {
                    self.fire_inserted(type_id, entity);
                }
            }
        }
        Ok(new_entities)
    }

    /// Spawns one entity per bundle and yields their handles in input order.
    ///
    /// All the work happens eagerly, before the iterator is returned — dropping the result
    /// unconsumed still leaves every entity spawned. An empty input spawns nothing.
    ///
    /// Since every bundle has the same Rust type they all land in one archetype: the first
    /// is spawned normally to discover it and the rest are appended straight into its
    /// columns, which is where the win over a loop of [`World::spawn_bundle`] comes from.
    /// A component with hooks takes the per-entity route, so they hear about every entity.
    ///
    /// A bundle carrying a `SparseSet`-storage component cannot use the fast path (there is
    /// no archetype column to write) and transparently falls back to per-entity
    /// [`World::spawn_bundle`] — correct and hook-firing, but without the batching win.
    #[tracing::instrument(skip_all, name = "spawn_batch")]
    pub fn spawn_batch<I>(&mut self, iter: I) -> impl Iterator<Item = Entity>
    where
        I: IntoIterator,
        I::Item: crate::component::Bundle,
    {
        // Fast path below writes each bundle straight into archetype columns via
        // `write_to_archetype`, which has no column for SparseSet-storage
        // components (they live in `sparse_sets`, not the archetype). If the
        // bundle contains any sparse component, fall back to per-entity
        // `spawn_bundle`, which routes every component through `add_component`
        // (sparse-aware). All-table bundles keep the O(1) archetype-reuse path.
        // A component with hooks takes the same route, or they would hear about the first entity only.
        let per_entity = <I::Item as crate::component::Bundle>::get_infos()
            .iter()
            .any(|info| {
                info.storage_type == crate::component::StorageType::SparseSet
                    || self.has_hooks(info.key)
            });
        if per_entity {
            let entities: Vec<Entity> = iter.into_iter().map(|b| self.spawn_bundle(b)).collect();
            tracing::debug!(
                count = entities.len(),
                "spawn_batch: per-entity (sparse component or hooks)"
            );
            return entities.into_iter();
        }

        let mut iter = iter.into_iter();
        let mut entities = Vec::new();

        let first_bundle = match iter.next() {
            Some(b) => b,
            None => return entities.into_iter(),
        };

        let first_entity = self.spawn_bundle(first_bundle);
        entities.push(first_entity);

        // `spawn_bundle` fires `on_add`/`on_set`, and `run_hooks` hands those a `&mut World`
        // that `hooks.rs` documents as free to spawn, despawn and mutate. A hook that despawns
        // the very entity it was handed leaves this batch with nothing to append to: the
        // location reads INVALID, whose `archetype_id` is `u32::MAX`, and the loop below
        // indexed `self.archetype_index.archetypes` with it — "index out of bounds" for any
        // batch of two or more. The read was also raw, so once `compact` learns to truncate
        // the location table it would panic one line earlier instead.
        //
        // Falling back to the per-entity path is the answer this function already gives when
        // it cannot use its fast path (see the sparse-component branch above): correct, and
        // slower only in a case that has already gone strange.
        // The hooks `spawn_bundle` just fired get a `&mut World` and may have done anything to
        // the entity whose archetype this batch is about to reuse. Two shapes matter, and the
        // second is not caught by checking the first:
        //
        //   · it was DESPAWNED. The location reads INVALID, whose `archetype_id` is `u32::MAX`,
        //     and the append loop below indexed `archetypes` with it.
        //   · it was MOVED — an `on_add` that removes the component it was just given migrates
        //     it to a different archetype. That location is perfectly VALID; it just names an
        //     archetype whose columns do not match this bundle, so `write_to_archetype` hit a
        //     missing column and panicked with a message blaming SparseSet storage, which had
        //     nothing to do with it.
        //
        // So the archetype is checked against the bundle rather than merely for existence.
        // Falling back to the per-entity path is what this function already does when it cannot
        // use its fast path, and it is correct for both shapes.
        let loc = self.entity_location(first_entity.id());
        let mut bundle_types: Vec<crate::component_key::ComponentKey> =
            <I::Item as crate::component::Bundle>::get_infos()
                .iter()
                .map(|info| info.key)
                .collect();
        bundle_types.sort();
        let usable = loc.is_valid()
            && self
                .archetype_index
                .archetypes
                .get(loc.archetype_id as usize)
                .is_some_and(|arch| arch.sorted_component_types() == bundle_types);
        if !usable {
            tracing::debug!(
                entity = first_entity.id(),
                "spawn_batch: hooks moved or destroyed the first entity; per-entity fallback"
            );
            for bundle in iter {
                entities.push(self.spawn_bundle(bundle));
            }
            return entities.into_iter();
        }
        let target_arch_id = loc.archetype_id as usize;

        // The staged-row argument below rests on every column being exactly `arch.len()` long on
        // entry, which is the archetype invariant. Checked rather than assumed, the same way
        // `add_bundle`'s same-archetype branch checks it.
        #[cfg(debug_assertions)]
        self.archetype_index.archetypes[target_arch_id].debug_assert_consistent();

        // ONE landing pad for the whole batch, not one per entity — and it can be hoisted out of
        // the loop precisely because the row is staged: `entities.len()` is the number of FULLY
        // written rows at every instant, so `forget_rows_above(arch.len())` is the right recovery
        // wherever the panic landed, with no base to carry. Nothing in the loop hands the world
        // to user code (`write_to_archetype` gets an `&mut Archetype` and this path fires no
        // hooks), which is what makes the hoist sound; if hooks are ever added here it has to
        // move back inside.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for bundle in iter {
                let entity = {
                    let e_res = self
                        .get_resource::<crate::entity::allocator::Entities>()
                        .expect("Entities not init");
                    e_res.reserve_entity()
                };
                let eid = entity.id();

                // Grown BEFORE anything fallible, so nothing after the commit can allocate.
                let loc_idx = eid as usize;
                if loc_idx >= self.entity_locations.len() {
                    self.entity_locations
                        .resize(loc_idx + 1, crate::archetype::EntityLocation::INVALID);
                }

                let new_row = {
                    let arch = &mut self.archetype_index.archetypes[target_arch_id];
                    // THE ROW IS STAGED, NOT PUSHED. `push_entity` first is the exact inverse of
                    // the protocol the migration paths use: it makes the row VISIBLE — every
                    // query bounds itself by `entities.len()` — before any column holds data for
                    // it, so a panic out of `write_to_archetype` left `entities` one longer than
                    // the columns and ordinary iteration read past the end of every one of them.
                    //
                    // `row == arch.len()` is the same value `push_entity` used to return, so each
                    // column still takes `write_to_archetype`'s append branch exactly as before;
                    // the difference is only that `entities` learns about the row last.
                    let row = arch.len() as u32;
                    arch.reserve_row();
                    // SAFETY: the archetype was chosen for this bundle's component set and every
                    // column is `row` long, so the bundle appends to each of them exactly once.
                    unsafe {
                        crate::component::Bundle::write_to_archetype(
                            bundle,
                            arch,
                            row as usize,
                            self.tick,
                        );
                    }
                    // One store into capacity `reserve_row` already bought: this is the instant
                    // the row exists.
                    arch.commit_staged_row(entity);
                    row
                };

                self.set_location(
                    loc_idx,
                    crate::archetype::EntityLocation {
                        archetype_id: target_arch_id as u32,
                        row: new_row,
                    },
                );
                self.archetype_index
                    .entity_archetype
                    .insert(eid, target_arch_id);

                entities.push(entity);
            }
        }));

        if let Err(payload) = outcome {
            let arch = &mut self.archetype_index.archetypes[target_arch_id];
            let committed = arch.len();
            // SAFETY: the staged protocol keeps `entities.len()` equal to the number of fully
            // written rows at every instant, so every column is at least that long.
            unsafe { arch.forget_rows_above(committed) };
            tracing::warn!(
                archetype = target_arch_id,
                "spawn_batch: a `Bundle` impl panicked mid-write; the partial row is abandoned \
                 and its id is not spawned"
            );
            std::panic::resume_unwind(payload);
        }

        // Değişmez: batch sonunda her sütun uzunluğu entity sayısına eşit olmalı.
        #[cfg(debug_assertions)]
        self.archetype_index.archetypes[target_arch_id].debug_assert_consistent();

        tracing::debug!(
            count = entities.len(),
            archetype = target_arch_id,
            "spawn_batch: entities written into shared archetype"
        );
        entities.into_iter()
    }

    /// Destroys every entity and every component, and resets the id allocator so the next
    /// spawn starts again from `Entity(0, gen 0)`.
    ///
    /// **No hooks run.** Not `on_remove`, not `on_replace`, not the despawn hooks — every other
    /// destruction path in this crate runs them and this one does not. That is deliberate: a
    /// teardown is not a sequence of removals, and a hook firing once per component per entity
    /// on a million-entity clear would cost more than the clear. It is written down here
    /// because it cannot be discovered any other way, and because a game that releases an
    /// external resource from `on_remove` — a physics body, a GPU buffer, an audio voice — will
    /// leak every one of them across a level change unless it releases them itself first.
    ///
    /// **Handles are recycled bit for bit**, not merely by id: the generation counter is reset
    /// along with the id counter, so an `Entity` captured before the call can compare equal to
    /// an unrelated entity spawned after it. That is the opposite of what an ordinary `despawn`
    /// guarantees, where the generation bump is what keeps a stale handle dead forever. Anything
    /// holding entity handles across a clear — a queued `Commands` closure, a selection list, a
    /// cache keyed by `Entity` — is holding live-looking pointers to strangers. The world's own
    /// per-entity state is cleared here for exactly this reason: the archetypes, the location
    /// table, the pending-despawn list, every sparse set, the per-entity observers, and — since
    /// 2026-08-31 — **the deferred [`CommandQueue`](crate::commands::CommandQueue)**, which this
    /// paragraph named as a hazard for six days while leaving it full. Those commands are
    /// *discarded*, not applied: applying would run a queued `despawn` and with it the hooks the
    /// paragraph above promises do not run here. To have them applied, call
    /// [`World::apply_commands`] **before** this, while the entities they name still exist.
    ///
    /// **The event queues the world knows about are emptied too** — every type registered with
    /// [`World::init_events`], which `App::add_event` calls. `CollisionEvent`, `TriggerEvent` and
    /// `HitEvent` all carry `Entity` handles, and a queue holding them across a clear has exactly
    /// the problem above: it would deliver the old scene's events about the new scene's entities.
    /// (Until 2026-11-10 this paragraph said it could not be done here, for want of a registry of
    /// which resources are queues; `init_events` is that registry.) Both the readable and the
    /// pending events go. A queue inserted with `insert_resource` is not known to the world and
    /// is still yours to drain — register it instead.
    ///
    /// [`PoolManager`](crate::pool::PoolManager) is the same shape and worse in one way: it is
    /// not a resource at all, so this function could not reach it even if it wanted to, and its
    /// own guard against a stale handle is `World::is_alive` — which a bit-identically recycled
    /// id passes. A pool that survives a clear will hand out entities belonging to the new
    /// scene. Rebuild the pools after a clear.
    pub fn clear_entities(&mut self) {
        // THE TWO CLEARS THAT DESTROY COMPONENTS GO LAST. Reordered 2026-08-31: a component's
        // `Drop` is user code, it may panic, and it unwinds straight out of this function. With
        // the archetypes and the sparse sets cleared FIRST, everything below them was skipped —
        // `entity_locations` still fully populated and pointing into archetypes that had just
        // been emptied, the id allocator never reset, the command queue still holding closures
        // that captured entities that no longer exist.
        //
        // Precisely what moves above them, and why it is not simply "everything infallible":
        // dropping `entity_observers` and clearing the command queue run user code too — both
        // hold boxed closures whose captures have destructors. What separates them is that
        // neither can leave a COLUMN out of step with its entity list, which is the state that
        // is unsafe rather than merely incomplete. So the ordering rule here is by damage, not
        // by fallibility: the two that can desync an archetype run when nothing else is left to
        // skip, and each is internally panic-safe in its own right.
        self.entity_locations.clear();
        self.entities_to_despawn.clear();

        // The world's OTHER per-entity map, and the same omission one turn sharper.
        // `Entities::clear` resets the GENERATIONS as well as the id counter, so the first
        // entity spawned after this call is `Entity(0, gen 0)` — the same 64 bits as the
        // entity 0 just destroyed, not merely the same id. The generation bump is what makes a
        // stale `Entity` key harmless after an ordinary `despawn`; there is no bump here, so
        // the key matches its unrelated successor exactly and that entity's listeners run for
        // it.
        //
        // The whole map goes, outer keys included. Its values are type-erased
        // `HashMap<Entity, Vec<EntityListener<E>>>` behind `Box<dyn Any>`, so pruning a single
        // entity out of them is not expressible without knowing `E` — and after a clear there
        // is no entity left whose listeners could still be wanted. `global_observers` and the
        // component hooks are keyed by TYPE, not by entity, and stay: they describe the world's
        // rules rather than its population.
        self.entity_observers.clear();

        // The deferred command queue is per-entity state too, and the sharpest case of it. A
        // queued closure captured an `Entity` by value; after this call the ids restart at 0 with
        // generation 0, so that handle is not stale-and-harmless, it is bit-identical to the
        // FIRST entity spawned next. Applying it later lands the command on a stranger:
        // `insert` gives a component nobody asked for, `despawn` kills the wrong entity.
        //
        // Cloning first, then dropping the guard, is what lets this run: `CommandQueue::clear`
        // takes `&self`, but holding the resource guard across the call would keep `self`
        // borrowed. The queue is an `Arc`, so the clone is the same queue.
        let queue = self
            .get_resource::<crate::commands::CommandQueue>()
            .map(|q| (*q).clone());
        let dropped_commands = queue.map_or(0, |q| q.clear());

        // The event queues the world knows about (`init_events`). An event naming an entity
        // outlives it in the queue, and the handle comes back bit-identical on the next spawn, so
        // a full queue would deliver the old scene's events about the new scene's entities.
        // Emptying one runs the events' destructors — user code — but cannot desync a column, so
        // it sits here with the command queue, above the two clears that can. By index rather than
        // by iterator: each function takes the world it is a field of.
        for index in 0..self.event_queues.len() {
            let clear = self.event_queues[index].clear;
            clear(self);
        }

        // Entities resource'unu temizle (allocator state)
        if let Some(entities) = self.get_resource::<Entities>() {
            entities.clear();
        }
        // Everything holding an `Entity` across this call is now holding a handle to a stranger,
        // and no per-handle check can notice — the generation reset is what makes them
        // bit-identical. The world's own state is cleared above; this is what a caller's cache
        // compares against. Saturating rather than wrapping: a world that has been cleared
        // 2^64 times has other problems, and silently returning to 0 would make a stale cache
        // look current.
        self.reset_epoch = self.reset_epoch.saturating_add(1);

        // ── LAST: the two clears that destroy components. By this line no table in the world
        //    names a row any more, so an unwind here cannot leave one reachable. Each of the two
        //    is internally panic-safe as well — the archetype index empties EVERY archetype
        //    before it drops anything in any of them, and each sparse set empties its own lookup
        //    arrays before it drops anything — so a destructor that panics leaks what it did not
        //    reach and leaves every length in step.
        self.archetype_index.clear_entities();

        // SparseSet components live outside the archetypes, so clearing the archetypes does not
        // touch them. Until 2026-08-24 this line was missing and the omission was invisible in
        // the obvious way — nothing dangles, nothing panics — because a sparse set is keyed by
        // the RAW entity id: `Entities::clear` restarts ids at 0, so the next entity spawned
        // took id 0 back and inherited the sparse components of whoever held id 0 before. It
        // also made a genuine first attach look like an overwrite, since `add_component`'s
        // sparse branch asks the set whether the entity is already in it.
        for set in self.sparse_sets.values_mut() {
            set.clear();
        }

        tracing::debug!(
            dropped_commands,
            reset_epoch = self.reset_epoch,
            "clear_entities: all entities and archetype rows reset"
        );
    }

    /// Destroys an entity: runs the despawn hooks, then the `on_remove` hooks of every
    /// component it holds, drops its component data (archetype columns *and* sparse sets),
    /// and returns the id to the allocator with a bumped generation — which invalidates
    /// every outstanding handle to it.
    ///
    /// Despawning a dead entity is a silent no-op, so double-despawn does not panic; an id
    /// that was reserved but never flushed is freed without touching storage.
    ///
    /// Only this entity goes. Children keep a now-dangling `Parent`; use
    /// `HierarchyExt::despawn_recursive` to take the subtree with it.
    ///
    /// Re-entrant rather than recursive: a `despawn` issued from inside a hook is appended
    /// to a pending list that the outermost call drains, popping from the back (LIFO).
    ///
    /// The row is swap-removed, so the archetype's **last** row moves into the vacated
    /// slot — survivors keep their data but not their relative iteration order.
    ///
    /// Hook timing differs by storage: for Table components `on_remove` runs *before* the
    /// row is dropped (the value is still readable), for `SparseSet` components *after*.
    /// The order across component types comes from a `HashMap` and is arbitrary — do not
    /// depend on it.
    pub fn despawn(&mut self, entity: Entity) {
        self.entities_to_despawn.push(entity);
        if self.is_despawning {
            return;
        }
        self.is_despawning = true;

        // THE RE-ENTRANCY FLAG IS CLEARED ON EVERY PATH, including an unwind. A component's
        // `Drop` runs inside the loop below and may panic; until 2026-08-31 the flag was cleared
        // only at the end, so one caught panic left it `true` for the life of the world and
        // every later `despawn` became a silent push onto `entities_to_despawn` that nothing
        // drained — entities that the caller had asked to destroy simply staying alive, with no
        // error anywhere. `catch_unwind` rather than a drop guard, for the reason `add_bundle`
        // gives: a guard would have to hold `&mut self` across the loop that also needs it.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.despawn_drain();
        }));
        self.is_despawning = false;
        if let Err(payload) = outcome {
            std::panic::resume_unwind(payload);
        }
    }

    /// Despawns every one of `doomed`, in this order, knowing that they go together: a link between two
    /// of them is not mended one entity at a time. Each `despawn` of a level's 700 nodes searched the
    /// list of the 700 for itself.
    ///
    /// What a hook sees of a doomed entity's [`Children`](crate::component::Children) is those that are
    /// not doomed; its [`Parent`](crate::component::Parent) is still there.
    pub(crate) fn despawn_together(&mut self, doomed: &[Entity]) {
        use crate::component::Children;
        if doomed.len() > 1 {
            let going: std::collections::HashSet<Entity> = doomed.iter().copied().collect();
            let mut lists = self.query_mut::<&mut Children>();
            for &e in doomed {
                if let Some(mut children) = lists.get_mut(e).filter(|c| !c.0.is_empty()) {
                    children.0.retain(|child| !going.contains(child));
                }
            }
        }
        for &e in doomed {
            self.despawn(e);
        }
    }

    /// Removes `e` from its parent's [`Children`](crate::component::Children) and takes the
    /// [`Parent`](crate::component::Parent) link off each of its direct children whose link
    /// names it. Part of every despawn.
    fn unlink_from_hierarchy(&mut self, e: Entity) {
        use crate::component::{Children, Parent};
        // (Looked at before it is written: a list that does not name `e` is not marked as changed.)
        let parent = self.get::<Parent>(e).map(|p| p.0).filter(|p| *p != e);
        let listed = |p: &Entity| self.get::<Children>(*p).is_some_and(|c| c.0.contains(&e));
        if let Some(parent) = parent.filter(listed) {
            let mut q = self.query_mut::<&mut Children>();
            if let Some(mut children) = q.get_mut(parent) {
                children.0.retain(|&c| c != e);
            }
        }
        let children: Vec<Entity> = self
            .get::<Children>(e)
            .map(|c| c.0.clone())
            .unwrap_or_default();
        for child in children {
            let points_here = self.get::<Parent>(child).is_some_and(|p| p.0 == e);
            if points_here && child != e && self.is_alive(child) {
                self.remove_component::<Parent>(child);
            }
        }
    }

    /// The body of [`World::despawn`]'s drain loop, split out so the re-entrancy flag can be
    /// cleared on the unwind path as well as the normal one.
    fn despawn_drain(&mut self) {
        while let Some(e) = self.entities_to_despawn.pop() {
            if !self.is_alive(e) {
                continue;
            }

            let mut hooks = std::mem::take(&mut self.despawn_hooks);
            for hook in &mut hooks {
                hook(self, e);
            }
            self.despawn_hooks.extend(hooks);

            // HIERARCHY LINKS, both ways, before the row goes. A plain `despawn` (not
            // `despawn_recursive`) used to leave the parent's `Children` naming this id and every
            // child's `Parent` naming it too — both raw ids, so once the id was recycled the
            // parent listed a stranger as its child and the orphans hung off it, inheriting its
            // transform. Now the parent forgets it and the direct children become roots.
            self.unlink_from_hierarchy(e);

            let id = e.id();
            // Bounds-safe: an entity RESERVED via `Commands::spawn` (its generation is
            // already in the allocator, so `is_alive` is true) but not yet flushed has
            // NO `entity_locations` slot. A raw index would panic; treat a missing slot
            // as INVALID (mirrors `World::entity`), so we still free the id + clean its
            // sparse sets below without touching non-existent archetype data.
            let loc = self
                .entity_locations
                .get(id as usize)
                .copied()
                .unwrap_or(crate::archetype::EntityLocation::INVALID);

            tracing::trace!(entity = id, archetype = loc.archetype_id, "despawn");

            if loc.is_valid() {
                // Call OnRemove hooks for all currently held components
                let comp_types = {
                    let arch = &self.archetype_index.archetypes[loc.archetype_id as usize];
                    arch.component_types()
                };
                for t in comp_types {
                    self.run_hooks(t, |h, w| {
                        for hook in &mut h.on_remove {
                            hook(w, e);
                        }
                    });
                }

                // Re-fetch the location after the hooks, which `run_hooks` hands a `&mut World`
                // and which are documented as free to spawn, despawn and mutate. This line said
                // "safely" while indexing RAW, which is the one thing that is not safe here: a
                // hook that reaches `clear_entities` empties this vector outright, and the
                // re-fetch then panicked with "index out of bounds" on the entity being
                // despawned. The entry read forty lines up is bounds-checked and carries a
                // comment explaining why; this one — added precisely because state may have
                // changed underneath — was not. Fixed 2026-08-31.
                let loc = self.entity_location(id);
                if loc.is_valid() {
                    // THE ROW IS DETACHED FIRST AND DROPPED LAST, and the statements in
                    // between are the reason the two halves exist as a pair at all.
                    // A component's `Drop` is user code and may panic; by
                    // the time it runs, everything that describes this entity or its neighbour
                    // has to be final, and the survivor's row fixup is not inside the archetype.
                    // Left where it was — after the removal — an unwind stranded the survivor
                    // recording a row the archetype no longer has, which `World::query_entity`
                    // and `get_component_ptr` index with no bound check at all.
                    let detached = self.archetype_index.archetypes[loc.archetype_id as usize]
                        .detach_entity_row(loc.row as usize);
                    if let Some(moved_eid) = detached.moved {
                        // Kayan entity'nin location bilgisini güncelle
                        if let Some(slot) = self.entity_locations.get_mut(moved_eid as usize) {
                            slot.row = loc.row;
                        }
                    }
                    // The same two statements the block below performs, done here as well — not
                    // hoisted out of it. That block also has to run for an entity whose location
                    // was never valid (a `Commands::spawn` id that was never flushed, or one a
                    // hook cleared), which this branch never reaches. Both are idempotent.
                    self.archetype_index.entity_archetype.remove(&id);
                    if let Some(slot) = self.entity_locations.get_mut(id as usize) {
                        *slot = EntityLocation::INVALID;
                    }
                    // SAFETY: the token came from this archetype three statements ago and
                    // nothing has touched it since — the writes above are to `entity_locations`
                    // and `entity_archetype`, neither of which is part of an archetype.
                    unsafe {
                        self.archetype_index.archetypes[loc.archetype_id as usize]
                            .drop_detached_row(detached)
                    };
                }
            }

            // THE ROW IS GONE, SO THE LOCATION MUST GO WITH IT — before any more user code
            // runs, not at the end of the function.
            //
            // The sparse `on_remove` hooks below get a `&mut World`, and until 2026-08-31 they
            // got it while this entity's location still named the row that had just been
            // swap-removed out from under it. That row now belongs to whoever was last in the
            // archetype. A hook that did anything routing through the location — `add_component`
            // is enough — handed that stale row to `move_entity_to`, which moves whoever is
            // sitting in it, and dragged a stranger into the target archetype under this
            // entity's id. (In a debug build `Moved`'s assertion catches that now; in release it
            // was silent.) Clearing both the location and the archetype-map entry here makes the
            // world consistent for the hooks instead: the entity has no row and no location, so
            // every path that asks either question gets the same answer, and `add_component`
            // returns early through `get_add_component_target`'s `None` rather than acting on a
            // row that is not this entity's.
            self.archetype_index.entity_archetype.remove(&id);
            if let Some(slot) = self.entity_locations.get_mut(id as usize) {
                *slot = EntityLocation::INVALID;
            }

            // SparseSet components live outside the archetype, so the swap-remove
            // above never touched them. Remove the entity from every sparse set
            // (firing on_remove) BEFORE the id is freed — otherwise the component
            // leaks and, since sets are keyed by raw id, a reused id inherits the
            // dead entity's stale value.
            let sparse_types: Vec<crate::component_key::ComponentKey> =
                self.sparse_sets.keys().copied().collect();
            for tid in sparse_types {
                let removed = self
                    .sparse_sets
                    .get_mut(&tid)
                    .is_some_and(|set| set.remove(id));
                if removed {
                    self.run_hooks(tid, |h, w| {
                        for hook in &mut h.on_remove {
                            hook(w, e);
                        }
                    });
                }
            }

            // A hook cannot be allowed to put the entity BACK while it is being destroyed.
            // `flush_spawn` on a deferred spawn is enough to do it, and is that function's
            // documented purpose — the entity is still alive here, so its own liveness guard
            // does not fire. The row such a hook adds is orphaned the moment the location is
            // cleared, and orphaned rows are what stop `compact` from truncating the location
            // table (see there, and `docs/ENGINE.md` §3). Release behaviour is unchanged; a
            // debug build now names it at the despawn that caused it.
            debug_assert!(
                !self.entity_location(id).is_valid(),
                "an `on_remove` hook re-listed entity {id} into an archetype while it was being \
                 despawned; that row is about to be orphaned"
            );

            // Per-entity listeners go with the entity. Until 2026-08-31 nothing removed them
            // except `clear_entities` dropping the whole map, because the map's values are
            // per-event-type and `despawn` has no `E` to downcast with. They were harmless —
            // the key carries a generation and `free` below bumps it, so a stale listener can
            // never match a later occupant of the id — but they accumulated for the life of the
            // world in any game that pairs `observe` with destroying things. `EntityObserverMap`
            // records the removal where `E` is still known, the same way `ComponentInfo` records
            // a drop thunk.
            //
            // Before `free`, so the handle here is still the one the listener was filed under.
            for map in self.entity_observers.values_mut() {
                map.remove_entity(e);
            }

            {
                let entities = self
                    .get_resource::<Entities>()
                    .expect("Entities resource not initialized");
                entities.free(e);
            }

            // Cleared above, before the hooks ran. Repeated because a hook may have written a
            // location for this id in between — see the assertion — and a dead entity must not
            // be left with a live-looking one whatever else is wrong.
            self.archetype_index.entity_archetype.remove(&id);
            if let Some(slot) = self.entity_locations.get_mut(id as usize) {
                *slot = EntityLocation::INVALID;
            }
        }
    }

    /// Compacts the gaps in memory and, by deleting the unused (empty) Archetype tables, brings
    /// RAM and system performance back towards their initial defragmented (clean) state.
    /// Calling it on Loading screens or at low-intensity moments is recommended.
    ///
    /// **`SparseSet` storage is compacted too, since 2026-08-31**, and it is the piece most worth
    /// compacting. A sparse set's reverse index is indexed directly by entity id, so it is sized
    /// by the largest id ever inserted rather than by the number of components, and `remove` only
    /// writes a sentinel into it. Until this call learned about it, a world that had spawned a
    /// million entities carrying a sparse component kept that index's four megabytes **per
    /// component type** across every `compact`, and only [`World::clear_entities`] — which
    /// destroys every entity — gave it back. Each set now drops its trailing absent entries and
    /// shrinks all four of its arrays; see
    /// [`ComponentSparseSet::shrink_to_fit`](crate::archetype::sparse_set::ComponentSparseSet::shrink_to_fit).
    ///
    /// What it still does not reclaim: an empty set's `HashMap` entry — after shrinking, such a
    /// set holds no heap at all, so dropping it would buy a slot and would change
    /// `WorldStats::sparse_set_components`.
    ///
    /// **`entity_locations` is cut back past its last valid slot** (since 2026-11-26), as the
    /// sparse index is. It is indexed by entity id at 8 bytes an id and only grows, so a world that
    /// once held a million entities kept 8 MB for them. Every read of it says
    /// [`EntityLocation::INVALID`] past its end and every write past its end of an invalid location
    /// is skipped (`location_at`, `set_location`, `set_location_row`), so what is cut is what reads
    /// the same whether it is there or not: no proof is needed that no entity listed in a row has a
    /// slot past the cut — the invariant an audit failed to establish on 2026-08-31.
    #[tracing::instrument(skip_all, name = "compact")]
    pub fn compact(&mut self) {
        // 1. Önce eski, kullanılmayan boş archetype'ları silelim (GC).
        //    It also RENUMBERS the locations of the archetype it moves down into each freed
        //    slot, and until 2026-09-07 it did so one field at a time over any slot it found —
        //    which turned an orphaned row's `INVALID` location into one that reports valid with
        //    `row == u32::MAX`. See `ArchetypeIndex::gc_empty_archetypes`.
        let removed = self
            .archetype_index
            .gc_empty_archetypes(&mut self.entity_locations);

        // 2. Kalan archetype'ların kapasitelerini minimuma indirelim (Shrink To Fit)
        for arch in &mut self.archetype_index.archetypes {
            arch.shrink_to_fit();
        }

        self.archetype_index.archetypes.shrink_to_fit();

        // 3. World seviyesindeki listeleri daraltalım.
        self.entities_to_despawn.shrink_to_fit();
        // Past the last valid slot every slot is `INVALID`, and reads as it when it is not there.
        let keep = self
            .entity_locations
            .iter()
            .rposition(|l| l.is_valid())
            .map_or(0, |last| last + 1);
        self.entity_locations.truncate(keep);
        self.entity_locations.shrink_to_fit();

        // 4. SparseSet depolaması archetype'ların dışında yaşıyor, o yüzden yukarıdaki hiçbir
        //    adım ona dokunmuyor — ve en büyük iki tahsisten biri orada (öbürü, id başına iki
        //    katı yer tutan `entity_locations`; bkz. yukarıdaki not). Ters indeks entity id ile
        //    indexlendiği için uzunluğu "eklenmiş en büyük id + 1"; `remove` onu kısaltmaz,
        //    yalnız sentinel yazar.
        for set in self.sparse_sets.values_mut() {
            set.shrink_to_fit();
        }

        // 5. THE INVARIANT CHECK: every entity listed in an archetype has a location naming it.
        //
        // The truncation above does not need it (see the doc comment), but an entity whose
        // location does not name its row is corruption all the same — an adversarial sweep on
        // 2026-08-31 constructed it eleven ways, every one now closed — and in a debug build (the
        // whole test suite, the property test, Miri) it is reported here, with its shape named,
        // instead of surfacing later as a wrong component value.
        #[cfg(debug_assertions)]
        for (arch_idx, arch) in self.archetype_index.archetypes.iter().enumerate() {
            for (row, entity) in arch.entities().iter().enumerate() {
                let id = entity.id();
                let loc = self
                    .entity_locations
                    .get(id as usize)
                    .copied()
                    .unwrap_or(crate::archetype::EntityLocation::INVALID);
                debug_assert!(
                    loc.is_valid()
                        && loc.archetype_id as usize == arch_idx
                        && loc.row as usize == row,
                    "compact: entity {id} is listed at archetype {arch_idx} row {row}, but its \
                     location says archetype {} row {}",
                    loc.archetype_id,
                    loc.row
                );
            }
        }

        let entities = self
            .get_resource::<Entities>()
            .expect("Entities resource not initialized");
        let mut state = entities.state.lock().unwrap_or_else(|e| e.into_inner());
        state.generations.shrink_to_fit();
        state.births.shrink_to_fit();
        state.free_ids.shrink_to_fit();
        state.free_set.shrink_to_fit();
        drop(state);

        tracing::debug!(
            removed_archetypes = removed,
            remaining_archetypes = self.archetype_index.archetypes.len(),
            "compact: reclaimed empty archetypes and shrank storage"
        );
    }

    /// Despawns whichever live entity currently occupies id slot `id`, resolving the
    /// generation through [`World::get_entity`]. A free or never-allocated slot is a no-op.
    ///
    /// Because the generation is resolved at call time this cannot target a *specific*
    /// incarnation: if the id was recycled since you obtained it, this kills the new
    /// occupant. Use [`World::despawn`] with a real handle whenever that distinction
    /// matters.
    ///
    /// # Panics
    /// If the [`Entities`] resource has been removed from the world.
    pub fn despawn_by_id(&mut self, id: u32) {
        if let Some(entity) = self.get_entity(id) {
            self.despawn(entity);
        }
    }

    /// `entity` if it is still alive. How to follow a stored handle: unlike looking up its id, this
    /// says `None` once the entity has died, even after its id went to someone else.
    #[must_use]
    pub fn live(&self, entity: Entity) -> Option<Entity> {
        self.is_alive(entity).then_some(entity)
    }

    /// Despawns ALL entities that have the `C` component; returns the number deleted.
    /// It reduces common operations such as "clear this scene/group wholesale" (e.g. every
    /// `LevelEntity` when the level is reloaded) or "delete all the bullets" to a single line —
    /// the developer no longer keeps a `Vec<Entity>` and deletes by hand in a loop. Add a marker
    /// component, call this.
    ///
    /// ```
    /// # use gizmo_core::prelude::*;
    /// # let mut world = World::new();
    /// #[derive(Clone, Copy)] struct Bullet;
    /// gizmo_core::impl_component!(Bullet);
    ///
    /// for _ in 0..3 {
    ///     let b = world.spawn();
    ///     world.add_component(b, Bullet);
    /// }
    /// let survivor = world.spawn(); // Bullet yok → dokunulmaz
    ///
    /// let cleared = world.despawn_all_with::<Bullet>();
    /// assert_eq!(cleared, 3);
    /// assert!(world.is_alive(survivor));
    /// ```
    pub fn despawn_all_with<C: crate::component::Component>(&mut self) -> usize {
        // Önce id'leri topla (query &self ödünç alır), sonra despawn et (&mut self).
        let ids: Vec<u32> = self
            .query::<(Entity, &C)>()
            .iter()
            .map(|(entity, _)| entity.id())
            .collect();
        let n = ids.len();
        for id in ids {
            self.despawn_by_id(id);
        }
        tracing::debug!(
            removed = n,
            component = std::any::type_name::<C>(),
            "despawn_all_with"
        );
        n
    }

    /// An iterator returning all the Entities that are alive (not despawned).
    /// Warning: the Entities mutex lock is held for the duration of the iteration!
    pub fn iter_alive_entities(&self) -> Vec<Entity> {
        let entities = self
            .get_resource::<Entities>()
            .expect("Entities resource not initialized");
        let state = entities.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut alive = Vec::new();
        for id in 0..state.next_entity_id {
            if !state.free_set.contains(&id) {
                alive.push(Entity::new(id, state.generations[id as usize]));
            }
        }
        alive
    }

    /// Generation-checked liveness: `true` only while `entity`'s generation still matches
    /// the allocator's current generation for that id, so a stale handle to a recycled id
    /// correctly reports `false`.
    ///
    /// "Alive" means *the id is allocated*, not that it has storage — an id reserved via
    /// `Commands::spawn` and not yet flushed is already alive here while having no
    /// components and no valid `EntityLocation`. Use [`World::entity_location`] if you need
    /// to know that storage exists.
    ///
    /// An entity with storage is answered from it, with no lock: its location names a row, and the row
    /// holds exactly this handle — id and generation — which the world writes when it gives the entity
    /// storage and takes away (with the location) before the allocator frees the id. Every other handle
    /// — reserved and not yet flushed, stale, never spawned — asks the allocator, whose mutex it takes.
    ///
    /// Until 2026-12-01 every call asked the allocator: a resource lookup (`TypeId` through SipHash), a
    /// read lock on the resource and the allocator's mutex — and every component access goes through
    /// this (`World::get_component_ptr`). It was a third of the transform propagation on a phone
    /// (Aevum on a 192 map, Adreno 618's CPU: 19 % of the main thread).
    ///
    /// # Panics
    /// If the [`Entities`] resource has been removed from the world and the handle has no storage.
    #[inline]
    pub fn is_alive(&self, entity: Entity) -> bool {
        let loc = self.location_at(entity.id() as usize);
        if loc.is_valid()
            && self
                .archetype_index
                .archetypes
                .get(loc.archetype_id as usize)
                .and_then(|arch| arch.entities().get(loc.row as usize))
                == Some(&entity)
        {
            return true;
        }
        self.get_resource::<Entities>()
            .expect("Entities resource not initialized")
            .is_alive(entity)
    }

    /// Returns the keys of all the components on the Entity.
    pub fn entity_component_types(&self, entity: Entity) -> Vec<ComponentKey> {
        if !self.is_alive(entity) {
            return Vec::new();
        }
        let mut types = Vec::new();
        if let Some(&loc) = self.entity_locations.get(entity.id() as usize) {
            if loc.is_valid() {
                let arch = &self.archetype_index.archetypes[loc.archetype_id as usize];
                types = arch.component_types();
            }
        }
        // Include SparseSet components the entity holds — they aren't archetype
        // columns, so callers (reflection, scene save) would otherwise miss them.
        for (tid, set) in &self.sparse_sets {
            if set.contains(entity.id()) {
                types.push(*tid);
            }
        }
        types
    }

    /// The canonical way to turn a raw `u32` id into a live [`Entity`] handle with its
    /// CURRENT generation. Returns `None` if no live entity occupies that id slot.
    ///
    /// Prefer this over fabricating `Entity::new(id, 0)`: the generation-checked APIs
    /// (`is_alive`, `entity_component_types`, `get_entity`, …) reject a gen-0 handle once
    /// the id slot has been recycled (despawn→spawn bumps the generation), which silently
    /// loses data / points at the wrong entity. This was the root of several audit bugs.
    pub fn entity(&self, id: u32) -> Option<Entity> {
        let loc = self.entity_location(id);
        if !loc.is_valid() {
            return None;
        }
        // The row holds the whole handle, so this needs neither the allocator nor its lock.
        self.archetype_index.archetypes[loc.archetype_id as usize]
            .entities()
            .get(loc.row as usize)
            .copied()
    }

    /// Returns the Entity's archetype location — O(1) lookup.
    #[inline]
    pub fn entity_location(&self, entity_id: u32) -> EntityLocation {
        self.location_at(entity_id as usize)
    }

    /// The location in slot `index` — `INVALID` past the end, which is what a slot there held
    /// before [`compact`](Self::compact) cut it.
    #[inline]
    pub(crate) fn location_at(&self, index: usize) -> EntityLocation {
        self.entity_locations
            .get(index)
            .copied()
            .unwrap_or(EntityLocation::INVALID)
    }

    /// Writes slot `index`, growing the list for a valid location; an invalid one past the end is
    /// already what that slot reads as.
    #[inline]
    pub(crate) fn set_location(&mut self, index: usize, location: EntityLocation) {
        if index >= self.entity_locations.len() {
            if !location.is_valid() {
                return;
            }
            self.entity_locations
                .resize(index + 1, EntityLocation::INVALID);
        }
        self.entity_locations[index] = location;
    }

    /// Moves slot `index`'s location to `row` of the same archetype — the entity a swap-remove moved
    /// down. A slot past the end has no location to move.
    #[inline]
    pub(crate) fn set_location_row(&mut self, index: usize, row: u32) {
        if let Some(slot) = self.entity_locations.get_mut(index) {
            slot.row = row;
        }
    }

    /// The total number of living entities
    #[inline]
    pub fn entity_count(&self) -> u32 {
        let entities = self
            .get_resource::<Entities>()
            .expect("Entities resource not initialized");
        let state = entities.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .next_entity_id
            .saturating_sub(state.free_ids.len() as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **`is_alive` answers as the allocator does, whatever has happened to the handle.** An entity with
    /// storage is answered from its row, without the allocator's lock; this plays a seeded run of spawns,
    /// reservations (`Commands::spawn`), flushes, component moves (archetype migration and swap-removal
    /// move rows), despawns and id reuse, and after every step asks both about every handle ever handed
    /// out — the live, the reserved, the stale and the recycled.
    #[test]
    fn is_alive_answers_as_the_allocator_does() {
        #[derive(Clone, Copy)]
        struct A;
        crate::impl_component!(A);
        #[derive(Clone, Copy)]
        struct B;
        crate::impl_component!(B);
        let mut world = World::new();
        let mut handles: Vec<Entity> = Vec::new();
        let mut reserved: Vec<Entity> = Vec::new();
        let mut rng = 0x9e37_79b9_u32;
        let mut next = |n: u32| {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng % n.max(1)
        };
        for step in 0..4000 {
            let pick = |handles: &Vec<Entity>, i: u32| {
                handles.get(i as usize % handles.len().max(1)).copied()
            };
            match next(7) {
                0 | 1 => handles.push(world.spawn()),
                2 => {
                    let e = world
                        .get_resource::<Entities>()
                        .expect("allocator")
                        .reserve_entity();
                    reserved.push(e);
                    handles.push(e);
                }
                3 => {
                    if let Some(e) = reserved.pop() {
                        world.flush_spawn(e);
                    }
                }
                4 => {
                    if let Some(e) = pick(&handles, next(1000)) {
                        if world.is_alive(e) && world.entity_location(e.id()).is_valid() {
                            world.add_component(e, A);
                        }
                    }
                }
                5 => {
                    if let Some(e) = pick(&handles, next(1000)) {
                        if world.is_alive(e) && world.entity_location(e.id()).is_valid() {
                            world.add_component(e, B);
                        }
                    }
                }
                _ => {
                    if let Some(e) = pick(&handles, next(1000)) {
                        world.despawn(e);
                    }
                }
            }
            let allocator = world.get_resource::<Entities>().expect("allocator");
            for &e in &handles {
                assert_eq!(
                    world.is_alive(e),
                    allocator.is_alive(e),
                    "step {step}: {e:?}"
                );
            }
        }
        assert!(
            handles.len() > 1000,
            "the run handed out handles: {}",
            handles.len()
        );
    }

    #[test]
    fn despawn_reserved_but_unflushed_entity_does_not_panic() {
        let mut world = World::new();
        // Reserve an id WITHOUT flushing it (this is what `Commands::spawn` does).
        // `is_alive` is true because the generation is registered in the allocator,
        // but there is no `entity_locations` slot yet — the old raw index panicked.
        let reserved = {
            let entities = world.get_resource::<Entities>().expect("Entities resource");
            entities.reserve_entity()
        };
        assert!(
            world.is_alive(reserved),
            "a reserved entity is considered alive"
        );

        world.despawn(reserved); // must not panic (bounds-safe location lookup)

        assert!(!world.is_alive(reserved), "despawn freed the reserved id");
    }

    #[test]
    fn despawn_all_with_removes_only_tagged() {
        #[derive(Clone, Copy)]
        struct Tag;
        crate::impl_component!(Tag);

        let mut world = World::new();
        let a = world.spawn();
        let b = world.spawn();
        let c = world.spawn();
        world.add_component(a, Tag);
        world.add_component(c, Tag);
        // b has no Tag.

        let removed = world.despawn_all_with::<Tag>();
        assert_eq!(removed, 2, "yalnız 2 tag'li silinmeli");
        assert!(!world.is_alive(a) && !world.is_alive(c), "tag'liler gitti");
        assert!(world.is_alive(b), "tag'siz korunmalı");

        // Boş çağrı 0 döner, panik yok.
        assert_eq!(world.despawn_all_with::<Tag>(), 0);
    }
}
