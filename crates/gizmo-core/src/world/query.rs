use super::World;

impl World {
    // ==========================================================
    // ERGONOMİK SORGULAR (QUERY API)
    // ==========================================================

    /// The component types whose presence hides an entity from every **system** query.
    ///
    /// Empty until a game registers one:
    ///
    /// ```
    /// # use gizmo_core::world::World;
    /// # #[derive(Clone, Copy)] pub struct Disabled;
    /// # gizmo_core::impl_component!(Disabled);
    /// let mut world = World::new();
    /// world.default_query_filters_mut().add::<Disabled>();
    /// ```
    ///
    /// Read [`DefaultQueryFilters`](crate::query::DefaultQueryFilters) before registering one: the
    /// filter applies to queries a **system** receives as a parameter and not to the queries on
    /// this type, and that line is the whole of the design.
    #[must_use]
    pub fn default_query_filters(&self) -> &crate::query::DefaultQueryFilters {
        &self.default_query_filters
    }

    /// Mutable access to [`default_query_filters`](Self::default_query_filters).
    pub fn default_query_filters_mut(&mut self) -> &mut crate::query::DefaultQueryFilters {
        &mut self.default_query_filters
    }

    /// Creates a read-only [`Query`](crate::query::Query) (shared component access).
    ///
    /// Because it is bounded by `Q: ReadOnlyQuery`, this entry point CANNOT PRODUCE `&mut T` —
    /// as many as you like can be created from `&self`, all of them may be alive at the same
    /// time, and none of them is UB. For mutable access use [`World::query_mut`] (requires
    /// `&mut World`; safe) or — for systems inside the parallel scheduler —
    /// [`World::query_unchecked`] (`unsafe`).
    ///
    /// This distinction makes the dual-`Mut` aliasing UB, which is the audit's "single weakest
    /// point", **UNREACHABLE from safe code**: a mutable query from `&World` is obtained only
    /// with `unsafe`.
    ///
    /// # Examples
    /// Shared reads compose freely:
    /// ```
    /// use gizmo_core::prelude::*;
    /// #[derive(Clone)]
    /// struct Position { x: f32 }
    /// gizmo_core::impl_component!(Position);
    ///
    /// let mut world = World::new();
    /// world.register_component_type::<Position>();
    /// let e = world.spawn();
    /// world.add_component(e, Position { x: 1.0 });
    ///
    /// let r1 = world.query::<&Position>();
    /// let r2 = world.query::<&Position>(); // any number may coexist
    /// assert_eq!(r1.get(e).unwrap().x, 1.0);
    /// assert_eq!(r2.get(e).unwrap().x, 1.0);
    /// ```
    ///
    /// A *mutable* query can NOT be built through `query` — `&mut T` is not
    /// [`ReadOnlyQuery`](crate::query::ReadOnlyQuery), so the dual-`Mut` UB is unreachable
    /// from safe code (use [`World::query_mut`] instead):
    /// ```compile_fail
    /// use gizmo_core::prelude::*;
    /// #[derive(Clone)]
    /// struct Position { x: f32 }
    /// gizmo_core::impl_component!(Position);
    ///
    /// let world = World::new();
    /// // error[E0277]: `&mut Position: ReadOnlyQuery` is not satisfied
    /// let _q = world.query::<&mut Position>();
    /// ```
    pub fn query<'w, D: crate::query::QueryData + crate::query::ReadOnlyQuery>(
        &'w self,
    ) -> crate::query::Query<'w, D> {
        crate::query::Query::new(self)
    }

    /// [`query`](Self::query) with a filter: `world.query_filtered::<&Enemy, With<Boss>>()`.
    pub fn query_filtered<'w, D, F>(&'w self) -> crate::query::Query<'w, D, F>
    where
        D: crate::query::QueryData + crate::query::ReadOnlyQuery,
        F: crate::query::QueryFilter,
    {
        crate::query::Query::new(self)
    }

    /// A read-only query whose `Changed` and `Added` filters mean **"since tick `since`"** — what a
    /// system's own query does with the tick it last ran at, for a pass that runs outside any
    /// schedule (a render pass, a sync step) and keeps its own.
    ///
    /// The pattern a schedule uses, and the one to copy: query with the tick kept last time (`0`
    /// the first time: everything), then keep `self.tick.wrapping_sub(1)` — one short of where
    /// the tick stands, so that what is written later in this same tick is news next time. The
    /// pass's own writes are then seen once more, which costs a comparison. Default query filters
    /// are not applied, as by the render side's extraction, which reads this way too.
    pub fn query_since<'w, D, F>(&'w self, since: u32) -> crate::query::Query<'w, D, F>
    where
        D: crate::query::QueryData + crate::query::ReadOnlyQuery,
        F: crate::query::QueryFilter,
    {
        crate::query::Query::new_since(self, since)
    }

    /// Creates a mutable [`Query`](crate::query::Query). Because it takes `&mut self` the
    /// returned query borrows the World EXCLUSIVELY → a second (mutable OR read) query cannot
    /// compile at the same time. This is the safe way that makes two live `Mut` queries
    /// aliasing the same memory impossible at the type level.
    ///
    /// It is the preferred mutable entry point for application code that has exclusive access
    /// to the World (game loop, editor, exclusive systems).
    ///
    /// # Examples
    /// ```
    /// use gizmo_core::prelude::*;
    /// #[derive(Clone)]
    /// struct Position { x: f32 }
    /// gizmo_core::impl_component!(Position);
    ///
    /// let mut world = World::new();
    /// world.register_component_type::<Position>();
    /// let e = world.spawn();
    /// world.add_component(e, Position { x: 1.0 });
    ///
    /// {
    ///     let mut q = world.query_mut::<&mut Position>();
    ///     for mut p in q.iter_mut() { p.x += 1.0; }
    /// }
    /// assert_eq!(world.query::<&Position>().get(e).unwrap().x, 2.0);
    /// ```
    ///
    /// Two simultaneous mutable queries can't exist — each ties up `&mut World`, so the
    /// dual-`Mut` aliasing is rejected at compile time:
    /// ```compile_fail
    /// use gizmo_core::prelude::*;
    /// #[derive(Clone)]
    /// struct Position { x: f32 }
    /// gizmo_core::impl_component!(Position);
    ///
    /// let mut world = World::new();
    /// let q1 = world.query_mut::<&mut Position>();
    /// let q2 = world.query_mut::<&mut Position>(); // second &mut World — E0499
    /// let _ = (q1, q2);
    /// ```
    ///
    /// Likewise, two live mutable views from ONE query can't coexist (`get_mut` borrows the
    /// query exclusively):
    /// ```compile_fail
    /// use gizmo_core::prelude::*;
    /// #[derive(Clone)]
    /// struct Position { x: f32 }
    /// gizmo_core::impl_component!(Position);
    ///
    /// let mut world = World::new();
    /// world.register_component_type::<Position>();
    /// let mut q = world.query_mut::<&mut Position>();
    /// let a = q.get_mut(0);
    /// let b = q.get_mut(0); // second &mut borrow of `q` — E0499
    /// let _ = (a, b);
    /// ```
    ///
    /// The shared accessors (`iter`/`get`/…) are gated to read-only queries, so a mutable
    /// query can't hand out an aliasable shared iterator either — use `iter_mut`:
    /// ```compile_fail
    /// use gizmo_core::prelude::*;
    /// #[derive(Clone)]
    /// struct Position { x: f32 }
    /// gizmo_core::impl_component!(Position);
    ///
    /// let mut world = World::new();
    /// let q = world.query_mut::<&mut Position>();
    /// let _it = q.iter(); // `iter` requires `Q: ReadOnlyQuery`; &mut Position isn't — E0599
    /// ```
    pub fn query_mut<'w, D: crate::query::QueryData>(&'w mut self) -> crate::query::Query<'w, D> {
        crate::query::Query::new(self)
    }

    /// [`query_mut`](Self::query_mut) with a filter.
    pub fn query_filtered_mut<'w, D, F>(&'w mut self) -> crate::query::Query<'w, D, F>
    where
        D: crate::query::QueryData,
        F: crate::query::QueryFilter,
    {
        crate::query::Query::new(self)
    }

    /// The ESCAPE HATCH that creates a mutable query from `&World`. For systems inside the
    /// parallel scheduler (`System::run(&World)`) — they have no `&mut World`, but their
    /// disjoint accesses are validated at scheduling time by `AccessInfo`/`is_compatible_with`.
    ///
    /// # Safety
    /// For as long as this query is alive, the caller must GUARANTEE that NO other query that
    /// touches the SAME components mutably (on this World, on this or another thread) is
    /// alive. In the engine this guarantee comes from:
    /// - in parallel batches every system's `AccessInfo` is grouped via `is_compatible_with`
    ///   so that they do not conflict (disjoint component access), and
    /// - `is_exclusive` systems run on their own.
    ///
    /// If this contract is violated two `&mut T` aliases are formed → undefined behaviour. If
    /// you have exclusive access, use the safe [`World::query_mut`] instead.
    pub unsafe fn query_unchecked<'w, D: crate::query::QueryData>(
        &'w self,
    ) -> crate::query::Query<'w, D> {
        crate::query::Query::new(self)
    }

    /// [`query_unchecked`](Self::query_unchecked) with a filter.
    ///
    /// # Safety
    /// The same contract as [`query_unchecked`](Self::query_unchecked).
    pub unsafe fn query_filtered_unchecked<'w, D, F>(&'w self) -> crate::query::Query<'w, D, F>
    where
        D: crate::query::QueryData,
        F: crate::query::QueryFilter,
    {
        crate::query::Query::new(self)
    }

    /// [`query`](Self::query) with its archetype list worked out up front. Every query reads that list from the
    /// world's cache (shared since 2026-12-01, `&World` queries included), so this differs only in when.
    pub fn query_cached<'w, D: crate::query::QueryData>(
        &'w mut self,
    ) -> crate::query::Query<'w, D> {
        crate::query::Query::new_cached(self)
    }

    /// `None` for a dead `entity`, even after its id went to someone else.
    ///
    /// # Panics
    ///
    /// Panics if `Q` asks for two mutable accesses to the same component (e.g.
    /// `(&mut T, &mut T)`) or mixes a mutable with a shared access — producing two `&mut T` for
    /// the same row would be UB. Exactly the same rule as [`World::query_mut`].
    pub fn query_entity_mut<'w, Q: crate::query::QueryData>(
        &'w mut self,
        entity: crate::entity::Entity,
    ) -> Option<Q::Item<'w>> {
        let entity_id = entity.id();
        // Bu, iteratör kuran yollarla (`Query::new`/`new_cached`, `SystemParam`) aynı aliasing
        // kapısıdır. Burada ATLANMASI, `(&mut T, &mut T)`'nin tek bir satır için iki canlı
        // `&mut T` döndürmesi demekti — %100 safe koddan UB. `Q::get_item` her iki terimi de
        // aynı `fetch`'ten türettiği için tip sistemi bunu kendi başına yakalayamaz.
        let mut used_types = Vec::new();
        <Q as crate::query::WorldQuery>::check_aliasing(&mut used_types);

        let loc = self.entity_location(entity_id);
        if !loc.is_valid() {
            return None;
        }
        let arch = &self.archetype_index.archetypes[loc.archetype_id as usize];
        if arch.entities()[loc.row as usize] != entity || !Q::matches_archetype(arch) {
            return None;
        }
        // SAFETY: the archetype is the entity's own and was just checked to match `Q`, so the
        // fetch is well formed and `loc.row` is a live row in it. The fetch borrows `self` for
        // the returned item's lifetime.
        unsafe {
            let fetch = Q::fetch_raw(self, arch, self.tick)?;
            if !Q::filter_row(fetch, loc.row as usize, entity_id, self.change_ref_tick) {
                return None;
            }
            Some(Q::get_item(fetch, loc.row as usize, entity_id))
        }
    }

    /// Lets you run a read-only `Query` on a single entity and get the result immediately.
    ///
    /// Bounded by `Q: ReadOnlyQuery` (it cannot return a mutable result from a shared `&self`);
    /// for mutable single access see [`World::query_entity_mut`] (`&mut self`).
    ///
    /// `None` for a dead `entity`, even after its id went to someone else.
    pub fn query_entity<'w, Q: crate::query::QueryData + crate::query::ReadOnlyQuery>(
        &'w self,
        entity: crate::entity::Entity,
    ) -> Option<Q::Item<'w>> {
        let entity_id = entity.id();
        // `Q: ReadOnlyQuery` zaten `&mut T`'yi dışlıyor, yani burada gerçek bir aliasing
        // riski yok. Yine de kapıyı `query_entity_mut` ile simetrik tutuyoruz: ileride
        // ReadOnlyQuery'ye iç-mutability taşıyan bir terim eklenirse bu satır onu yakalar
        // ve iki tekil-erişim yolunun davranışı ayrışmaz.
        let mut used_types = Vec::new();
        <Q as crate::query::WorldQuery>::check_aliasing(&mut used_types);

        let loc = self.entity_location(entity_id);
        if !loc.is_valid() {
            return None;
        }
        let arch = &self.archetype_index.archetypes[loc.archetype_id as usize];
        if arch.entities()[loc.row as usize] != entity || !Q::matches_archetype(arch) {
            return None;
        }
        // SAFETY: as in the read-only counterpart above — the entity's own archetype, matched
        // against `Q`, and `loc.row` live in it.
        unsafe {
            let fetch = Q::fetch_raw(self, arch, self.tick)?;
            if !Q::filter_row(fetch, loc.row as usize, entity_id, self.change_ref_tick) {
                return None;
            }
            Some(Q::get_item(fetch, loc.row as usize, entity_id))
        }
    }
}

#[cfg(test)]
mod aliasing_gate_tests {
    use crate::Entity;

    use crate::world::World;

    #[derive(Clone, Debug, PartialEq)]
    struct Pos(f32);
    crate::impl_component!(Pos);

    #[derive(Clone, Debug, PartialEq)]
    struct Vel(f32);
    crate::impl_component!(Vel);

    fn world_with_one_entity() -> (World, Entity) {
        let mut w = World::new();
        let e = w.spawn();
        w.add_component(e, Pos(1.0));
        w.add_component(e, Vel(2.0));
        (w, e)
    }

    /// Before this gate existed, `query_entity_mut::<(&mut T, &mut T)>` returned two live
    /// `&mut T` pointing at the same row — undefined behaviour reachable from 100% safe
    /// code, with no panic and no compile error. `Query::new` had always guarded against
    /// this; the single-entity path simply forgot to.
    #[test]
    #[should_panic(expected = "Query aliasing UB detected")]
    fn duplicate_mut_terms_panic_instead_of_producing_two_aliasing_refs() {
        let (mut w, id) = world_with_one_entity();
        let _ = w.query_entity_mut::<(&mut Pos, &mut Pos)>(id);
    }

    /// The mixed case is just as unsound: `&T` and `&mut T` to the same row at once.
    #[test]
    #[should_panic(expected = "Query aliasing UB detected")]
    fn mixing_shared_and_mutable_terms_for_one_component_panics() {
        let (mut w, id) = world_with_one_entity();
        let _ = w.query_entity_mut::<(&mut Pos, &Pos)>(id);
    }

    /// The gate must not reject legitimate queries: distinct components are disjoint, so
    /// two `Mut` terms over different types are fine and must still work.
    #[test]
    fn distinct_components_are_still_allowed_and_mutable() {
        let (mut w, id) = world_with_one_entity();
        {
            let (mut p, mut v) = w
                .query_entity_mut::<(&mut Pos, &mut Vel)>(id)
                .expect("entity has both components");
            p.0 = 10.0;
            v.0 = 20.0;
        }
        let (p, v) = w.query_entity::<(&Pos, &Vel)>(id).expect("still there");
        assert_eq!(p.0, 10.0);
        assert_eq!(v.0, 20.0);
    }

    /// The read-only path stays symmetric: repeated shared terms are harmless and allowed.
    #[test]
    fn read_only_path_allows_repeated_shared_terms() {
        let (w, id) = world_with_one_entity();
        let (a, b) = w
            .query_entity::<(&Pos, &Pos)>(id)
            .expect("shared aliasing is fine");
        assert_eq!(a.0, b.0);
    }

    /// The gate runs before the liveness check, so a bad query type is reported even for a
    /// dead id — the panic is about the query being unsound, not about the entity.
    #[test]
    #[should_panic(expected = "Query aliasing UB detected")]
    fn gate_fires_even_for_a_nonexistent_entity() {
        let mut w = World::new();
        let _ = w.query_entity_mut::<(&mut Pos, &mut Pos)>(Entity::new(9999, 0));
    }
}
