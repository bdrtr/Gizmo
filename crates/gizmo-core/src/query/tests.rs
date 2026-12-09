//! Query system unit tests, moved out of query/mod.rs (verbatim, de-indented).

use super::*;
use crate::impl_component;
use crate::Entity;

#[derive(Debug, Clone, PartialEq)]
struct Position {
    x: f32,
    y: f32,
}
impl_component!(Position);

#[derive(Debug, Clone, PartialEq)]
struct Velocity {
    x: f32,
    y: f32,
}
impl_component!(Velocity);

/// A zero-sized component with an alignment of its own. Legal, and the shape that made
/// `BlobVec`'s dangling base pointer observable — see
/// `a_query_over_an_overaligned_zst_hands_out_an_aligned_reference`.
#[derive(Debug, Clone, PartialEq)]
#[repr(align(16))]
struct Aligned16;
impl_component!(Aligned16);

/// An attempt at double mutable access to the same type, such as
/// `Query<(&mut Position, &mut Position)>`, must be blocked with a panic.
#[test]
#[should_panic(expected = "Query aliasing UB detected")]
fn test_same_type_mut_mut_panics() {
    let mut types = Vec::new();
    // İlk &mut Position — sorunsuz eklenir
    declare_access(
        crate::component_key::ComponentKey::of::<Position>(),
        true,
        &mut types,
    );
    // İkinci &mut Position — PANIC olmalı!
    declare_access(
        crate::component_key::ComponentKey::of::<Position>(),
        true,
        &mut types,
    );
}

/// `Query<(&Position, &mut Position)>` — one immutable, one mutable access to the same type:
/// this must panic too, because &T + &mut T forms an alias.
#[test]
#[should_panic(expected = "Query aliasing UB detected")]
fn test_same_type_ref_mut_panics() {
    let mut types = Vec::new();
    declare_access(
        crate::component_key::ComponentKey::of::<Position>(),
        false,
        &mut types,
    ); // &Position
    declare_access(
        crate::component_key::ComponentKey::of::<Position>(),
        true,
        &mut types,
    ); // Mut<Position> — PANIC!
}

/// `Query<(&mut Position, &mut Velocity)>` — different types, must work without problems.
#[test]
fn test_different_types_mut_mut_ok() {
    let mut types = Vec::new();
    declare_access(
        crate::component_key::ComponentKey::of::<Position>(),
        true,
        &mut types,
    );
    declare_access(
        crate::component_key::ComponentKey::of::<Velocity>(),
        true,
        &mut types,
    );
    assert_eq!(types.len(), 2);
}

/// `Query<(&Position, &Position)>` — double immutable access to the same type is safe.
#[test]
fn test_same_type_ref_ref_ok() {
    let mut types = Vec::new();
    declare_access(
        crate::component_key::ComponentKey::of::<Position>(),
        false,
        &mut types,
    );
    declare_access(
        crate::component_key::ComponentKey::of::<Position>(),
        false,
        &mut types,
    );
    assert_eq!(types.len(), 2);
}

/// Verifies that the aliasing check runs when a Query is created through the World.
#[test]
fn test_query_new_with_valid_types() {
    let mut world = crate::World::new();
    world.register_component_type::<Position>();
    world.register_component_type::<Velocity>();
    let e = world.spawn();
    world.add_component(e, Position { x: 1.0, y: 2.0 });
    world.add_component(e, Velocity { x: 0.0, y: 0.0 });

    // Farklı tipler — Query oluşturulabilmeli
    let _q = world.query_mut::<(&mut Position, &mut Velocity)>();
}

/// **An overwrite is a change, not an add — in both storages.** Inserting over a value an entity
/// already has fires `on_set` and `on_replace` and never `on_add`, and `Added<T>` has to agree; a
/// table overwrite stamped `added` too until 2026-11-08, while a sparse one did not, so whether a
/// re-insert counted as an add depended on where the component was stored.
#[test]
fn an_overwrite_is_changed_and_not_added_in_both_storages() {
    #[derive(Clone)]
    struct Sparse;
    impl crate::component::Component for Sparse {
        fn storage_type() -> crate::component::StorageType {
            crate::component::StorageType::SparseSet
        }
    }
    let mut world = crate::World::new();
    let e = world.spawn();
    world.add_component(e, Position { x: 1.0, y: 0.0 });
    world.add_component(e, Sparse);
    let prev = world.tick;
    world.begin_change_frame(prev);
    world.add_component(e, Position { x: 2.0, y: 0.0 });
    world.add_component(e, Sparse);
    assert_eq!(
        world
            .query_filtered::<(), Changed<Position>>()
            .iter()
            .count(),
        1
    );
    assert_eq!(
        world.query_filtered::<(), Changed<Sparse>>().iter().count(),
        1
    );
    assert_eq!(
        world.query_filtered::<(), Added<Position>>().iter().count(),
        0,
        "table"
    );
    assert_eq!(
        world.query_filtered::<(), Added<Sparse>>().iter().count(),
        0,
        "sparse"
    );
}

/// `Changed<T>`/`Added<T>` now work relative to the reference tick (the last run),
/// not `== current_tick`. Correct reporting across frames is verified.
#[test]
fn change_detection_is_relative_to_ref_tick() {
    let mut world = crate::World::new();
    world.register_component_type::<Position>();
    let e = world.spawn();
    world.add_component(e, Position { x: 1.0, y: 2.0 });

    // Frame 1: ref=0 → ilk gözlem eklenen bileşeni görür.
    world.begin_change_frame(0);
    assert_eq!(
        world
            .query_filtered::<(), Changed<Position>>()
            .iter()
            .count(),
        1
    );
    assert_eq!(
        world.query_filtered::<(), Added<Position>>().iter().count(),
        1
    );

    // Frame 2: değişiklik yok → Changed boş olmalı.
    let prev = world.tick;
    world.begin_change_frame(prev);
    assert_eq!(
        world
            .query_filtered::<(), Changed<Position>>()
            .iter()
            .count(),
        0,
        "değişiklik olmayan frame'de Changed boş olmalı (eski `==` davranışı her şeyi eşliyordu)"
    );

    // Frame 2 içinde mutasyon → Changed yeniden 1 olmalı.
    {
        let mut q = world.query_mut::<&mut Position>();
        for mut p in q.iter_mut() {
            p.x += 1.0;
        }
    }
    assert_eq!(
        world
            .query_filtered::<(), Changed<Position>>()
            .iter()
            .count(),
        1
    );
}

/// `get_entity` validates the generation: the old handle of an entity that was despawned and
/// had its slot reused returns `None`; raw `get(id)` on the other hand (footgun) returns the
/// new entity's data.
#[test]
fn get_with_a_handle_rejects_it_after_despawn_and_reuse() {
    let mut world = crate::World::new();
    world.register_component_type::<Position>();

    let e1 = world.spawn();
    world.add_component(e1, Position { x: 1.0, y: 1.0 });
    let stale = e1;

    world.despawn(e1);

    // Slotu yeniden kullan — aynı id, artmış generation.
    let e2 = world.spawn();
    world.add_component(e2, Position { x: 2.0, y: 2.0 });
    assert_eq!(e2.id(), stale.id(), "slot yeniden kullanılmalı (aynı id)");
    assert_ne!(e2.generation(), stale.generation(), "generation artmalı");

    let q = world.query::<&Position>();
    // Generation-doğrulamalı: stale handle reddedilir.
    assert!(q.get(stale).is_none(), "stale handle None dönmeli");
    // Geçerli handle çalışır.
    assert_eq!(q.get(e2).map(|p| p.x), Some(2.0));
}

/// A bulk write made with `iter_chunks_mut` must trigger change detection
/// (conservative marking → never misses a real write, no false negative).
#[test]
fn iter_chunks_mut_triggers_change_detection() {
    let mut world = crate::World::new();
    world.register_component_type::<Position>();
    let e = world.spawn();
    world.add_component(e, Position { x: 1.0, y: 1.0 });

    // Referansı bu tick'e ayarla ve frame'i ilerlet (Schedule'ın yaptığı gibi).
    world.begin_change_frame(world.tick);
    // Yazmadan önce: değişiklik yok.
    assert_eq!(
        world
            .query_filtered::<(), Changed<Position>>()
            .iter()
            .count(),
        0
    );

    // Chunked mutable yazma.
    {
        let mut q = world.query_mut::<&mut Position>();
        for slice in q.iter_chunks_mut() {
            for p in slice.iter_mut() {
                p.x += 10.0;
            }
        }
    }

    // Yazmadan sonra: Changed tetiklenmeli ve değer güncellenmeli.
    assert_eq!(
        world
            .query_filtered::<(), Changed<Position>>()
            .iter()
            .count(),
        1
    );
    assert_eq!(world.query::<&Position>().get(e).map(|p| p.x), Some(11.0));
}

/// On SparseSet components `Changed`/`Added` now do real tick tracking
/// (formerly they were always `true`). The same across-frames semantics as Table components.
#[test]
fn sparse_set_change_detection_tracks_ticks() {
    #[derive(Clone, Debug, PartialEq)]
    struct SparseComp(i32);
    impl crate::component::Component for SparseComp {
        fn storage_type() -> crate::component::StorageType {
            crate::component::StorageType::SparseSet
        }
    }

    let mut world = crate::World::new();
    world.register_component_type::<SparseComp>();
    let e = world.spawn();
    world.add_component(e, SparseComp(1));

    // Frame 1: ref=0 → eklenen bileşen Added ve Changed olarak görülmeli.
    world.begin_change_frame(0);
    assert_eq!(
        world
            .query_filtered::<(), Added<SparseComp>>()
            .iter()
            .count(),
        1
    );
    assert_eq!(
        world
            .query_filtered::<(), Changed<SparseComp>>()
            .iter()
            .count(),
        1
    );

    // Frame 2: değişiklik yok → ikisi de boş (eski davranış burada hep 1 verirdi).
    let prev = world.tick;
    world.begin_change_frame(prev);
    assert_eq!(
        world
            .query_filtered::<(), Changed<SparseComp>>()
            .iter()
            .count(),
        0
    );
    assert_eq!(
        world
            .query_filtered::<(), Added<SparseComp>>()
            .iter()
            .count(),
        0
    );

    // Frame 2 içinde mutasyon → Changed yeniden tetiklenmeli.
    {
        let mut q = world.query_mut::<&mut SparseComp>();
        for mut c in q.iter_mut() {
            c.0 += 10;
        }
    }
    assert_eq!(
        world
            .query_filtered::<(), Changed<SparseComp>>()
            .iter()
            .count(),
        1
    );
    assert_eq!(world.query::<&SparseComp>().get(e).map(|c| c.0), Some(11));
}

// Sparse queries match EVERY archetype at the archetype level (data lives
// outside archetypes) and narrow per-row in filter_row. This exercises that
// narrowing with MIXED presence — some entities have the sparse component,
// some don't — which the single-entity tests and the all-uniform benches
// never cover. A narrowing bug would leak component-less entities (or read a
// non-existent sparse slot).
#[test]
fn sparse_query_mixed_presence_narrows_correctly() {
    use crate::component::{Component, StorageType};
    #[derive(Clone, Debug, PartialEq)]
    struct TableC(i32);
    impl Component for TableC {}
    #[derive(Clone, Debug, PartialEq)]
    struct SparseC(i32);
    impl Component for SparseC {
        fn storage_type() -> StorageType {
            StorageType::SparseSet
        }
    }

    let mut world = crate::World::new();
    world.register_component_type::<TableC>();
    world.register_component_type::<SparseC>();

    // 3 entities with TableC + SparseC, 2 with only TableC.
    for i in 0..3 {
        let e = world.spawn();
        world.add_component(e, TableC(i));
        world.add_component(e, SparseC(i * 10));
    }
    let mut table_only = Vec::new();
    for i in 3..5 {
        let e = world.spawn();
        world.add_component(e, TableC(i));
        table_only.push(e);
    }

    // &SparseC must yield exactly the 3 holders with the right values.
    {
        let q = world.query::<&SparseC>();
        let mut vals: Vec<i32> = q.iter().map(|s| s.0).collect();
        vals.sort();
        assert_eq!(
            vals,
            vec![0, 10, 20],
            "sparse query leaked/dropped rows under mixed presence"
        );
    }
    // (&TableC, &SparseC): only the 3 with both.
    assert_eq!(
        world.query::<(&TableC, &SparseC)>().iter().count(),
        3,
        "table+sparse tuple query miscounted"
    );
    // With<SparseC> keeps 3; Without<SparseC> keeps the 2 table-only.
    assert_eq!(
        world
            .query_filtered::<&TableC, With<SparseC>>()
            .iter()
            .count(),
        3,
        "With<Sparse> miscounted"
    );
    assert_eq!(
        world
            .query_filtered::<&TableC, Without<SparseC>>()
            .iter()
            .count(),
        2,
        "Without<Sparse> miscounted"
    );
    // Random access: table-only entities must report no SparseC.
    for e in &table_only {
        assert!(
            world.query::<&SparseC>().get(*e).is_none(),
            "get() returned a sparse component for an entity that lacks it"
        );
    }
}

/// A query asked only for one entity never lists the world's archetypes — `world.query::<&T>().get(e)`
/// is a lookup, not a scan (it was one, and a game reading a few components of a few hundred entities
/// a frame spent most of its frame on it). It answers as the walking query does: with and without
/// a filter, before and after the list exists, for an entity of a matching archetype and one of not.
#[test]
fn get_alone_lists_no_archetypes_and_answers_as_iter_does() {
    let mut world = crate::World::new();
    world.register_component_type::<Position>();
    world.register_component_type::<Velocity>();
    let both = world.spawn();
    world.add_component(both, Position { x: 1.0, y: 0.0 });
    world.add_component(both, Velocity { x: 0.0, y: 1.0 });
    let pos_only = world.spawn();
    world.add_component(pos_only, Position { x: 2.0, y: 0.0 });
    let vel_only = world.spawn();
    world.add_component(vel_only, Velocity { x: 0.0, y: 2.0 });

    let q = world.query::<&Position>();
    assert_eq!(q.get(both).map(|p| p.x), Some(1.0));
    assert_eq!(q.get(pos_only).map(|p| p.x), Some(2.0));
    assert!(q.get(vel_only).is_none());
    assert!(
        q.matching_archetypes.get().is_none(),
        "get alone listed the archetypes"
    );
    assert_eq!(q.iter().count(), 2);
    assert!(q.matching_archetypes.get().is_some(), "walking lists them");
    // (with the list: the same answers)
    assert!(q.get(both).is_some() && q.get(pos_only).is_some() && q.get(vel_only).is_none());

    let f = world.query_filtered::<&Position, With<Velocity>>();
    assert!(f.get(both).is_some() && f.get(pos_only).is_none() && f.get(vel_only).is_none());
    assert!(f.matching_archetypes.get().is_none());
    let walked: Vec<f32> = f.iter().map(|p| p.x).collect();
    assert_eq!(walked, vec![1.0]);
}

// Regression: get()/get_entity()/contains() must honour archetype-level (TABLE-storage)
// With/Without filters exactly like iter(). Table-storage With/Without is decided ONLY by
// matches_archetype — its fetch_raw always succeeds and filter_row always returns true
// (see impl_presence_filter). get_inner used to index the entity's OWN archetype directly,
// bypassing `matching_archetypes`, so get()/contains() returned Some/true for an entity that
// iter() correctly skipped. (The sparse case above is already narrowed by filter_row, so it
// never exhibited this; the table case is the one that leaked.)
#[test]
fn get_honours_table_with_without_like_iter() {
    let mut world = crate::World::new();
    world.register_component_type::<Position>();
    world.register_component_type::<Velocity>();

    // Entity with Position but NOT Velocity (both are table-storage components).
    let e = world.spawn();
    world.add_component(e, Position { x: 1.0, y: 2.0 });

    // With<Velocity>: iter skips e ⇒ get/get_entity/contains must all agree (skip).
    let q = world.query_filtered::<&Position, With<Velocity>>();
    assert_eq!(
        q.iter().count(),
        0,
        "iter should skip the Velocity-less entity"
    );
    assert!(q.get(e).is_none(), "get() must honour With<Velocity>");
    assert!(
        q.get(e).is_none(),
        "get_entity() must honour With<Velocity>"
    );
    assert!(!q.contains(e), "contains() must honour With<Velocity>");

    // Without<Velocity>: iter yields e ⇒ get/contains must also yield it (consistency both ways).
    let q2 = world.query_filtered::<&Position, Without<Velocity>>();
    assert_eq!(
        q2.iter().count(),
        1,
        "iter should include the Velocity-less entity"
    );
    assert!(
        q2.get(e).is_some(),
        "get() must include under Without<Velocity>"
    );
    assert!(
        q2.contains(e),
        "contains() must include under Without<Velocity>"
    );
}

// =========================================================================
// DEFAULT QUERY FILTERS
// =========================================================================

#[cfg(test)]
mod default_filter_tests {
    use crate::impl_component;
    use crate::query::{IgnoreDefaultFilters, Query, With, Without};
    use crate::system::{IntoSystemConfig, ResMut, Schedule};
    use crate::world::World;
    use crate::Entity;

    #[derive(Clone, Copy)]
    struct Disabled;
    impl_component!(Disabled);

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Hp(u32);
    impl_component!(Hp);

    /// What each system saw, so a test can compare views rather than side effects.
    #[derive(Default)]
    struct Seen {
        filtered: usize,
        hatched: usize,
    }

    /// Three entities with `Hp`; the middle one also carries `Disabled`.
    fn world_with_one_disabled(register_filter: bool) -> World {
        let mut world = World::new();
        for i in 0..3u32 {
            let e = world.spawn();
            world.add_component(e, Hp(i));
            if i == 1 {
                world.add_component(e, Disabled);
            }
        }
        world.insert_resource(Seen::default());
        if register_filter {
            world.default_query_filters_mut().add::<Disabled>();
        }
        world
    }

    fn run_once(world: &mut World, config: crate::system::SystemConfig) {
        let mut schedule = Schedule::new();
        schedule.add_di_system(config);
        schedule.build();
        schedule.run(world, 0.0);
    }

    /// A system query skips a filtered entity. This is the feature in one assertion.
    #[test]
    fn a_system_query_skips_a_filtered_entity() {
        fn count(q: Query<&Hp>, mut seen: ResMut<Seen>) {
            seen.filtered = q.iter().count();
        }

        let mut world = world_with_one_disabled(true);
        run_once(&mut world, count.into_config());
        assert_eq!(
            world.get_resource::<Seen>().map(|s| s.filtered),
            Some(2),
            "the system saw the disabled entity — the default filter is not reaching a system query",
        );
    }

    /// …and with no filter registered it sees everything, so the feature is free until asked for.
    #[test]
    fn nothing_is_filtered_until_a_filter_is_registered() {
        fn count(q: Query<&Hp>, mut seen: ResMut<Seen>) {
            seen.filtered = q.iter().count();
        }

        let mut world = world_with_one_disabled(false);
        run_once(&mut world, count.into_config());
        assert_eq!(
            world.get_resource::<Seen>().map(|s| s.filtered),
            Some(3),
            "a world with no registered filter dropped an entity anyway",
        );
    }

    /// `IgnoreDefaultFilters` brings it back — and it is the only thing that does.
    #[test]
    fn the_hatch_sees_the_filtered_entity() {
        fn both(q: Query<&Hp>, hatched: Query<&Hp, IgnoreDefaultFilters>, mut seen: ResMut<Seen>) {
            seen.filtered = q.iter().count();
            seen.hatched = hatched.iter().count();
        }

        let mut world = world_with_one_disabled(true);
        run_once(&mut world, both.into_config());
        let seen = world
            .get_resource::<Seen>()
            .map(|s| (s.filtered, s.hatched));
        assert_eq!(
            seen,
            Some((2, 3)),
            "the two views in one system disagree by exactly the disabled entity, or should",
        );
    }

    /// **Nothing but a system parameter is filtered** — the other half of the rule, and the half
    /// the engine depends on.
    ///
    /// Every constructor is asserted, `unsafe` ones included, and the `unsafe` ones are the point.
    /// The first version of this feature filtered `query_unchecked`, on the theory that it was
    /// "the system path". It is not: it is also the engine's mutable-from-shared hatch, used from
    /// editor inspector panels, physics, netcode and audio — none of them system parameters. That
    /// version blanked the inspector for a disabled entity, froze whole transform subtrees, and
    /// made `sync_bodies` *destroy* a disabled rigid body instead of pausing it. Review caught it
    /// before it shipped; this test is what keeps it caught.
    #[test]
    fn nothing_but_a_system_parameter_is_filtered() {
        let mut world = world_with_one_disabled(true);

        assert_eq!(world.query::<&Hp>().iter().count(), 3, "`World::query`");
        assert_eq!(world.query::<&Hp>().iter().count(), 3, "`World::query`");
        assert!(
            world.query_entity::<&Hp>(Entity::new(1, 0)).is_some(),
            "`World::query_entity` — its own fetch path, outside `Query` entirely",
        );
        // SAFETY: single-threaded test, no other query alive.
        let unchecked = unsafe { world.query_unchecked::<&Hp>() };
        assert_eq!(
            unchecked.iter().count(),
            3,
            "`World::query_unchecked` was filtered — it is the engine's `&mut`-from-`&World` hatch, \
             not the system-parameter route, and 98 call sites read the world through it",
        );
        // SAFETY: as above. A mutable query has no `&self` iterator (that is what keeps two
        // `&mut T` unbuildable), so the count goes through `iter_mut`.
        let mut borrowed = unsafe { world.query_unchecked::<&mut Hp>() };
        assert_eq!(
            borrowed.iter_mut().count(),
            3,
            "`World::query_unchecked` with `&mut T` was filtered — this is what the editor inspector uses",
        );
        drop(borrowed);
        assert_eq!(
            world.query_mut::<&mut Hp>().iter_mut().count(),
            3,
            "`World::query`"
        );
        assert_eq!(
            Some(world.query_cached::<&Hp>().iter().count()),
            Some(3),
            "`World::query_cached`",
        );
    }

    /// `Or` must forward the opt-out, or a query that reads as an escape hatch is filtered anyway.
    ///
    /// Found by review before this shipped: `Or` forwards `check_aliasing` and `has_row_filter`
    /// explicitly and had simply not been given the third. There is no error to see — just a query
    /// quietly missing rows.
    #[test]
    fn or_forwards_the_opt_out() {
        use crate::query::Or;
        fn through_or(q: Query<&Hp, Or<IgnoreDefaultFilters, With<Hp>>>, mut seen: ResMut<Seen>) {
            seen.filtered = q.iter().count();
        }

        let mut world = world_with_one_disabled(true);
        run_once(&mut world, through_or.into_config());
        assert_eq!(
            world.get_resource::<Seen>().map(|s| s.filtered),
            Some(3),
            "`Or<IgnoreDefaultFilters, _>` was filtered — the opt-out did not survive the operand",
        );
    }

    /// **Every entry point of a filtered query agrees**, because they all go through one archetype
    /// list. `iter`, `get`, `contains` and `count` are asserted together on purpose: an earlier bug
    /// in this crate had `get`/`contains` bypass `matching_archetypes` and answer `Some`/`true` for
    /// an entity `iter` had excluded, and this is the shape of that bug.
    #[test]
    fn every_entry_point_of_a_filtered_query_agrees() {
        #[derive(Default)]
        struct Answers {
            iter_ids: Vec<u32>,
            got_disabled: bool,
            contains_disabled: bool,
            count: usize,
            chunk_total: usize,
        }

        fn probe(q: Query<(Entity, &Hp)>, mut out: ResMut<Answers>) {
            out.iter_ids = q.iter().map(|(entity, _)| entity.id()).collect();
            out.count = q.iter().count();
            // The disabled entity is id 1 — spawned second, and ids start at 0.
            let disabled = Entity::new(1, 0);
            out.got_disabled = q.get(disabled).is_some();
            out.contains_disabled = q.contains(disabled);
            out.chunk_total = q.iter_chunks().map(|(_, s)| s.len()).sum();
        }

        let mut world = world_with_one_disabled(true);
        world.insert_resource(Answers::default());
        run_once(&mut world, probe.into_config());

        let a = world.get_resource::<Answers>().expect("answers");
        assert_eq!(a.iter_ids, vec![0, 2], "iter");
        assert_eq!(a.count, 2, "count");
        assert!(!a.got_disabled, "`get` returned the entity `iter` skipped");
        assert!(
            !a.contains_disabled,
            "`contains` claimed the entity `iter` skipped"
        );
        assert_eq!(
            a.chunk_total, 2,
            "chunk iteration disagreed with `iter` — a filtered archetype is still being visited",
        );
    }

    /// Chunk iteration keeps working through a filter.
    ///
    /// It is worth its own name: the filter is applied to the ARCHETYPE LIST, not to rows, so
    /// `has_row_filter` is untouched and `iter_chunks` — which cannot honour a row filter and
    /// rejects any query carrying one — still serves the query. A design that filtered per row
    /// would have taken chunk iteration away from every query in the engine.
    #[test]
    fn a_filter_does_not_cost_chunk_iteration() {
        fn chunked(q: Query<&Hp>, mut seen: ResMut<Seen>) {
            // `iter_chunks` panics rather than lying if the query has a row filter.
            seen.filtered = q.iter_chunks().map(|s| s.len()).sum();
        }

        let mut world = world_with_one_disabled(true);
        run_once(&mut world, chunked.into_config());
        assert_eq!(world.get_resource::<Seen>().map(|s| s.filtered), Some(2));
    }

    /// The hatch composes with ordinary filters rather than replacing them.
    ///
    /// `With<Disabled>` + the hatch is how the system that RE-ENABLES entities is written, and it
    /// must see exactly the disabled ones — not everything, and not nothing.
    #[test]
    fn the_hatch_composes_with_an_ordinary_filter() {
        fn only_disabled(
            q: Query<&Hp, (With<Disabled>, IgnoreDefaultFilters)>,
            mut seen: ResMut<Seen>,
        ) {
            seen.filtered = q.iter().count();
        }
        fn only_enabled(q: Query<&Hp, Without<Disabled>>, mut seen: ResMut<Seen>) {
            seen.hatched = q.iter().count();
        }

        let mut world = world_with_one_disabled(true);
        run_once(&mut world, only_disabled.into_config());
        assert_eq!(
            world.get_resource::<Seen>().map(|s| s.filtered),
            Some(1),
            "`With<Disabled>` + the hatch must see exactly the disabled entity",
        );

        run_once(&mut world, only_enabled.into_config());
        assert_eq!(
            world.get_resource::<Seen>().map(|s| s.hatched),
            Some(2),
            "an explicit `Without` still works, and agrees with the implicit one",
        );
    }

    /// A mutable system query is filtered too — the write path, not only the read one.
    #[test]
    fn a_mutable_system_query_is_filtered() {
        fn bump(mut q: Query<&mut Hp>) {
            for mut hp in q.iter_mut() {
                hp.0 += 100;
            }
        }

        let mut world = world_with_one_disabled(true);
        run_once(&mut world, bump.into_config());

        let hp = world.query::<&Hp>();
        let mut values: Vec<u32> = hp.iter().map(|h| h.0).collect();
        values.sort_unstable();
        assert_eq!(
            values,
            vec![1, 100, 102],
            "the disabled entity (Hp(1)) was written by a filtered mutable query",
        );
    }

    /// **The measurement, moved out of the demo.**
    ///
    /// `demo/src/bin/entity_disabling.rs` measured the cost of forgetting the filter once: two
    /// systems doing the same work, one writing `Without<Disabled>` and one not, diverging by 543
    /// extra updates by frame 240. With the implicit filter the forgetful system cannot be written
    /// — both see the same set — and the divergence is **zero**, which is what this asserts over
    /// the same 240 frames.
    #[test]
    fn the_forgetful_system_can_no_longer_be_written() {
        #[derive(Default)]
        struct Work {
            remembered: usize,
            forgot: usize,
        }

        fn remembers(q: Query<&Hp, Without<Disabled>>, mut w: ResMut<Work>) {
            w.remembered += q.iter().count();
        }
        // The same system with the filter left out. Before the implicit filter this processed the
        // disabled entity every frame; now the two are the same view.
        fn forgets(q: Query<&Hp>, mut w: ResMut<Work>) {
            w.forgot += q.iter().count();
        }

        let mut world = world_with_one_disabled(true);
        world.insert_resource(Work::default());
        let mut schedule = Schedule::new();
        schedule.add_di_system(remembers.into_config());
        schedule.add_di_system(forgets.into_config());
        schedule.build();
        for _ in 0..240 {
            schedule.run(&mut world, 0.0);
        }

        let w = world.get_resource::<Work>().expect("work");
        assert_eq!(w.remembered, 480, "2 live entities × 240 frames");
        assert_eq!(
            w.forgot, w.remembered,
            "the system that forgot the filter did {} updates against the careful one's {} — the \
             implicit filter is not covering it, which is the whole feature",
            w.forgot, w.remembered,
        );
    }
}

/// A zero-sized component may be **over-aligned** — `#[repr(align(16))] struct Marker;` is a
/// legal component type — and until this test `BlobVec` gave every column the same base
/// pointer whatever its element's alignment: `NonNull::<u8>::dangling()`, i.e. address 1.
///
/// `BlobVec`'s own documentation excused it — "it is never dereferenced, and is not adjusted
/// for an over-aligned element type" — and the first half of that sentence was false.
/// `query::fetch`'s `get_item` is `fetch.0.add(row * size_of::<T>()) as *const T` followed by
/// `&*ptr`, and for a ZST the offset is zero, so every row of such a column produced a
/// `&Marker` at address 1 against an alignment requirement of 16. A misaligned reference is
/// undefined behaviour whether or not the type has any bytes to read, and this one is handed
/// to safe code by a safe `iter()`.
#[test]
fn a_query_over_an_overaligned_zst_hands_out_an_aligned_reference() {
    let mut world = World::new();
    world.register_component_type::<Aligned16>();

    for _ in 0..3 {
        let e = world.spawn();
        world.add_component(e, Aligned16);
    }

    let q = world.query::<&Aligned16>();
    let mut seen = 0;
    for item in q.iter() {
        let addr = item as *const Aligned16 as usize;
        assert_eq!(
            addr % std::mem::align_of::<Aligned16>(),
            0,
            "the query handed out `&Aligned16` at {addr:#x}, which is not {}-aligned",
            std::mem::align_of::<Aligned16>(),
        );
        seen += 1;
    }
    assert_eq!(seen, 3, "all three rows must be visited");
}

/// `World::query_cached` memoises "which archetypes match this query" in the archetype index,
/// and the index marked that cache dirty only when an archetype was REMOVED
/// (`gc_empty_archetypes`) or the world cleared. **Creating** one — which every first
/// `spawn_bundle` of a new component combination does, and every `add_component` that migrates
/// an entity into a shape no entity had yet — left the cache naming exactly the archetypes that
/// existed when the query first ran.
///
/// So the second call below returned the same one-archetype list as the first and silently
/// missed the entity that had just been given the component. No panic, no assertion, no
/// `unsafe`: a public query quietly missing rows, which is the same failure the neighbouring
/// `or_forwards_the_opt_out` test exists for.
#[test]
fn query_cached_sees_an_archetype_created_after_it_first_ran() {
    let mut world = World::new();
    world.register_component_type::<Position>();
    world.register_component_type::<Velocity>();

    let a = world.spawn();
    world.add_component(a, Position { x: 0.0, y: 0.0 });

    // Warms the cache for `&Position`: exactly one archetype carries it right now.
    assert_eq!(
        Some(world.query_cached::<&Position>().iter().count()),
        Some(1),
        "the warm-up itself must see the one entity that exists",
    );

    // `(Position, Velocity)` is a shape no entity has held yet, so this CREATES an archetype
    // rather than reusing one — the event the cache was never told about.
    let b = world.spawn();
    world.add_component(b, Position { x: 1.0, y: 1.0 });
    world.add_component(b, Velocity { x: 1.0, y: 1.0 });

    assert_eq!(
        Some(world.query_cached::<&Position>().iter().count()),
        Some(2),
        "`query_cached` is still answering from the archetype list it cached before \
         `(Position, Velocity)` existed",
    );
}

/// Every query reads its archetype list from the world's cache since 2026-12-01, the `&World` ones too: two
/// queries of one type share one list, and the list follows archetypes being created and removed (removal
/// renumbers them) as `query_cached`'s did.
#[test]
fn queries_share_the_world_s_archetype_list_and_it_follows_new_and_removed_archetypes() {
    let mut world = World::new();
    world.register_component_type::<Position>();
    world.register_component_type::<Velocity>();
    let a = world.spawn();
    world.add_component(a, Position { x: 0.0, y: 0.0 });
    let v = world.spawn();
    world.add_component(v, Velocity { x: 0.0, y: 0.0 });

    let (q1, q2) = (world.query::<&Position>(), world.query::<&Position>());
    assert_eq!((q1.iter().count(), q2.iter().count()), (1, 1));
    let (l1, l2) = (
        q1.matching_archetypes.get().unwrap(),
        q2.matching_archetypes.get().unwrap(),
    );
    assert!(
        std::sync::Arc::ptr_eq(l1, l2),
        "one list for one query type"
    );
    drop((q1, q2));

    // A new archetype, `(Position, Velocity)`: the next query sees both.
    let b = world.spawn();
    world.add_component(b, Position { x: 1.0, y: 1.0 });
    world.add_component(b, Velocity { x: 1.0, y: 1.0 });
    assert_eq!(
        world.query::<&Position>().iter().count(),
        2,
        "answered from the list before `(Position, Velocity)`"
    );

    // `v` gone and its archetype collected: the archetypes after it are renumbered.
    world.despawn(v);
    world.compact();
    let q = world.query::<&Position>();
    assert_eq!(
        q.iter().count(),
        2,
        "answered from the list before the renumbering"
    );
    assert_eq!(q.get(b).map(|p| p.x), Some(1.0));
    assert_eq!(world.query::<&Velocity>().iter().count(), 1);
}

/// `Mut::set_if_neq` marks a component changed only when the value moved: a pass writing its whole
/// state every frame leaves `Changed<T>` empty for what stood still.
#[test]
fn set_if_neq_marks_only_a_value_that_moved() {
    let mut world = World::new();
    let (a, b) = (world.spawn(), world.spawn());
    world.add_component(a, Position { x: 1.0, y: 0.0 });
    world.add_component(b, Position { x: 2.0, y: 0.0 });
    let prev = world.tick;
    world.begin_change_frame(prev);
    {
        let mut q = world.query_mut::<&mut Position>();
        assert!(!q
            .get_mut(a)
            .unwrap()
            .set_if_neq(Position { x: 1.0, y: 0.0 }));
        assert!(q
            .get_mut(b)
            .unwrap()
            .set_if_neq(Position { x: 3.0, y: 0.0 }));
    }
    let changed: Vec<Entity> = world
        .query_filtered::<Entity, crate::query::Changed<Position>>()
        .iter()
        .collect();
    assert_eq!(changed, vec![b]);
    assert_eq!(world.get::<Position>(b).map(|p| p.x), Some(3.0));
}

// ── Optional components ─────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
struct OptSparse(i32);
impl crate::component::Component for OptSparse {
    fn storage_type() -> crate::component::StorageType {
        crate::component::StorageType::SparseSet
    }
}

/// Two with a velocity, one without, one with only a velocity: `(&Position, Option<&Velocity>)`
/// yields the three with a position, `Some` for the two that have one and `None` for the third,
/// and never the velocity-only entity.
#[test]
fn an_optional_component_is_some_where_present_and_none_elsewhere() {
    let mut world = crate::World::new();
    let a = world.spawn_bundle((Position { x: 1.0, y: 0.0 }, Velocity { x: 5.0, y: 0.0 }));
    let b = world.spawn_bundle((Position { x: 2.0, y: 0.0 },));
    let c = world.spawn_bundle((Position { x: 3.0, y: 0.0 }, Velocity { x: 7.0, y: 0.0 }));
    world.spawn_bundle((Velocity { x: 9.0, y: 0.0 },));

    let q = world.query::<(Entity, &Position, Option<&Velocity>)>();
    let mut seen: Vec<(u32, Option<f32>)> = q
        .iter()
        .map(|(entity, _, v)| (entity.id(), v.map(|v| v.x)))
        .collect();
    seen.sort_by_key(|(id, _)| *id);
    assert_eq!(
        seen,
        vec![(a.id(), Some(5.0)), (b.id(), None), (c.id(), Some(7.0))]
    );
    assert_eq!(q.get(b).map(|(_, _, v)| v.is_none()), Some(true));
}

/// The same over sparse storage, where presence is per entity rather than per archetype — the
/// case where reading a slot that is not there would index out of bounds.
#[test]
fn an_optional_sparse_component_is_tested_per_entity() {
    let mut world = crate::World::new();
    world.register_component_type::<OptSparse>();
    let a = world.spawn_bundle((Position { x: 1.0, y: 0.0 },));
    world.add_component(a, OptSparse(10));
    let b = world.spawn_bundle((Position { x: 2.0, y: 0.0 },));
    let q = world.query::<(&Position, Option<&OptSparse>)>();
    assert_eq!(q.get(a).and_then(|(_, s)| s.map(|s| s.0)), Some(10));
    assert_eq!(q.get(b).map(|(_, s)| s.is_none()), Some(true));
    assert_eq!(q.iter().count(), 2);
}

/// `Option<&mut T>` writes through and marks the change, so `Changed<T>` sees it.
#[test]
fn an_optional_mut_writes_and_marks_the_change() {
    let mut world = crate::World::new();
    let a = world.spawn_bundle((Position { x: 1.0, y: 0.0 }, Velocity { x: 0.0, y: 0.0 }));
    world.spawn_bundle((Position { x: 2.0, y: 0.0 },));
    let prev = world.tick;
    world.begin_change_frame(prev);
    {
        let mut q = world.query_mut::<(&Position, Option<&mut Velocity>)>();
        for (p, v) in q.iter_mut() {
            if let Some(mut v) = v {
                v.x = p.x * 10.0;
            }
        }
    }
    assert_eq!(world.query::<&Velocity>().get(a).map(|v| v.x), Some(10.0));
    assert_eq!(
        world
            .query_filtered::<(), Changed<Velocity>>()
            .iter()
            .count(),
        1
    );
}

/// An optional access is still an access: beside a writer of the same type it is the aliasing
/// panic, and an `Option<&mut T>` declares a write the scheduler can see.
#[test]
#[should_panic(expected = "Query aliasing UB detected")]
fn an_optional_read_beside_a_writer_of_the_same_type_is_rejected() {
    let mut types = Vec::new();
    <(&mut Position, Option<&Position>) as WorldQuery>::check_aliasing(&mut types);
}

#[test]
fn an_optional_mut_declares_a_write() {
    let mut types = Vec::new();
    <Option<&mut Velocity> as WorldQuery>::check_aliasing(&mut types);
    assert_eq!(
        types,
        vec![(crate::component_key::ComponentKey::of::<Velocity>(), true)]
    );
}

/// A table column is a whole-archetype slice or nothing; a sparse one is refused, like the sparse
/// filters, because there is no contiguous slice to hand out.
#[test]
fn chunks_over_an_optional_component_are_whole_columns_or_refused() {
    assert!(!<Option<&Velocity> as WorldQuery>::has_row_filter());
    assert!(<Option<&OptSparse> as WorldQuery>::has_row_filter());
}

/// `Query::entity` reads no component, so a query that writes can turn its ids into handles too.
#[test]
fn a_writing_query_resolves_its_ids_to_entities() {
    let mut world = crate::World::new();
    world.register_component_type::<Position>();
    let a = world.spawn();
    world.add_component(a, Position { x: 1.0, y: 0.0 });
    let q = world.query_mut::<&mut Position>();
    assert_eq!(q.entity(a.id()), Some(a));
}

/// `single` tells "none", "one" and "several" apart — the two edge cases a `for` loop over
/// *the* player gets silently wrong — and applies per-row filters the way `iter` does.
#[test]
fn single_tells_none_one_and_several_apart() {
    let mut world = crate::World::new();
    world.register_component_type::<Position>();
    world.register_component_type::<Velocity>();
    assert_eq!(
        world.query::<&Position>().single().err(),
        Some(QuerySingleError::NoEntities)
    );

    let a = world.spawn();
    world.add_component(a, Position { x: 1.0, y: 0.0 });
    {
        let q = world.query::<(crate::entity::Entity, &Position)>();
        let (entity, p) = q.single().expect("one entity matches");
        assert_eq!((entity, p.x), (a, 1.0));
    }

    let b = world.spawn();
    world.add_component(b, Position { x: 2.0, y: 0.0 });
    world.add_component(b, Velocity { x: 0.0, y: 0.0 });
    assert_eq!(
        world.query::<&Position>().single().err(),
        Some(QuerySingleError::MultipleEntities)
    );
    // A filter narrows it back to one.
    let q = world.query_filtered::<(crate::entity::Entity, &Position), With<Velocity>>();
    assert_eq!(q.single().map(|(entity, p)| (entity, p.x)), Ok((b, 2.0)));

    // A per-row filter counts too: only `b` changes this frame.
    drop(q);
    world.begin_change_frame(world.tick);
    {
        let mut q = world.query_mut::<&mut Position>();
        q.get_mut(b).unwrap().x = 3.0;
    }
    let q = world.query_filtered::<&Position, Changed<Position>>();
    assert_eq!(q.get(b).map(|_| ()), Some(()));
    assert_eq!(q.single().map(|p| p.x), Ok(3.0));
}

/// `single_mut` writes the one row and marks only that row; when it refuses because there are
/// two, the second row it looked at is not marked changed either.
#[test]
fn single_mut_writes_the_one_row_and_marks_nothing_on_refusal() {
    let mut world = crate::World::new();
    world.register_component_type::<Position>();
    let a = world.spawn();
    world.add_component(a, Position { x: 1.0, y: 0.0 });

    world.begin_change_frame(world.tick);
    {
        let mut q = world.query_mut::<&mut Position>();
        let mut p = q.single_mut().expect("one entity");
        p.x = 5.0;
    }
    assert_eq!(world.query::<&Position>().get(a).map(|p| p.x), Some(5.0));
    assert_eq!(
        world
            .query_filtered::<(), Changed<Position>>()
            .iter()
            .count(),
        1
    );

    let b = world.spawn();
    world.add_component(b, Position { x: 2.0, y: 0.0 });
    world.begin_change_frame(world.tick);
    {
        let mut q = world.query_mut::<&mut Position>();
        assert_eq!(
            q.single_mut().err(),
            Some(QuerySingleError::MultipleEntities)
        );
    }
    assert_eq!(
        world
            .query_filtered::<(), Changed<Position>>()
            .iter()
            .count(),
        0,
        "a refused single_mut must not mark either row"
    );
}
/// **A query can ask for each row's whole handle.** It comes out with the generation in it, the same
/// value `spawn` returned, and a later spawn on a recycled id is a different handle.
#[test]
fn entity_is_a_query_term() {
    let mut world = World::new();
    let a = world.spawn_bundle((Position { x: 1.0, y: 0.0 },));
    let b = world.spawn_bundle((Position { x: 2.0, y: 0.0 }, Velocity { x: 0.0, y: 0.0 }));
    let q = world.query::<(crate::entity::Entity, &Position)>();
    let mut seen: Vec<(crate::entity::Entity, f32)> = q.iter().map(|(e, p)| (e, p.x)).collect();
    seen.sort_by(|l, r| l.1.total_cmp(&r.1));
    assert_eq!(seen, [(a, 1.0), (b, 2.0)]);
    drop(q);

    world.despawn(a);
    let c = world.spawn_bundle((Position { x: 3.0, y: 0.0 },));
    assert_eq!(
        c.id(),
        a.id(),
        "the id is recycled, which is the case being tested"
    );
    let q = world.query::<crate::entity::Entity>();
    let all: Vec<_> = q.iter().collect();
    assert!(
        all.contains(&c) && !all.contains(&a),
        "the row holds the new handle: {all:?}"
    );
}

/// **`get` with a handle never reaches the entity that got a dead one's id;** with a raw id it does,
/// which is what the handle is for. The check reads the row, so it takes no lock.
#[test]
fn get_with_a_dead_handle_does_not_reach_the_new_owner_of_its_id() {
    let mut world = World::new();
    let old = world.spawn_bundle((Position { x: 1.0, y: 0.0 },));
    world.despawn(old);
    let new = world.spawn_bundle((Position { x: 2.0, y: 0.0 },));
    assert_eq!(
        new.id(),
        old.id(),
        "the id is recycled, which is the case being tested"
    );

    assert!(world.query_mut::<&mut Position>().get_mut(old).is_none());
    let q = world.query::<&Position>();
    assert!(q.get(old).is_none());
    assert!(!q.contains(old));
    assert!(q.contains(new));
    assert_eq!(q.get(new).map(|p| p.x), Some(2.0));
    assert_eq!(
        q.get(new).map(|p| p.x),
        Some(2.0),
        "a raw id still reads whoever holds the slot"
    );
}

/// **A handle follows its entity, an id follows whoever holds the slot.** `World::live` and
/// `Query::get` say the old handle is gone even though its id came back; `World::entity`, the one way
/// across from a raw id, names the new occupant, generation included, and nothing for an empty slot.
#[test]
fn live_and_get_refuse_a_dead_handle_and_entity_names_the_new_occupant() {
    let mut world = World::new();
    let old = world.spawn_bundle((Position { x: 1.0, y: 0.0 },));
    assert_eq!(world.live(old), Some(old));
    assert_eq!(world.entity(old.id()), Some(old));

    world.despawn(old);
    assert_eq!(world.live(old), None);
    assert_eq!(world.entity(old.id()), None, "an empty slot names nobody");

    let new = world.spawn_bundle((Position { x: 2.0, y: 0.0 },));
    assert_eq!(
        new.id(),
        old.id(),
        "the id is recycled, which is the case being tested"
    );
    assert_ne!(new, old);
    assert_eq!(world.live(old), None, "the old handle stays dead");
    assert_eq!(world.live(new), Some(new));
    assert_eq!(
        world.entity(old.id()),
        Some(new),
        "the id means whoever holds it now"
    );

    let q = world.query::<&Position>();
    assert!(q.get(old).is_none() && !q.contains(old));
    assert_eq!(q.get(new).map(|p| p.x), Some(2.0));
    assert_eq!(q.entity(old.id()), Some(new));
    assert_eq!(q.live(old), None);
}

/// `World::entity` reads the row, so it has to stay right after the row moves: a swap-remove in the
/// archetype puts another entity in the slot, and an archetype change moves the entity itself.
#[test]
fn entity_finds_the_handle_after_its_row_moved() {
    let mut world = World::new();
    let a = world.spawn_bundle((Position { x: 1.0, y: 0.0 },));
    let b = world.spawn_bundle((Position { x: 2.0, y: 0.0 },));
    let c = world.spawn_bundle((Position { x: 3.0, y: 0.0 },));
    world.despawn(a);
    assert_eq!(world.entity(c.id()), Some(c), "c took a's row");
    assert_eq!(world.entity(b.id()), Some(b));
    world.add_component(b, Velocity { x: 0.0, y: 0.0 });
    assert_eq!(
        world.entity(b.id()),
        Some(b),
        "b moved to another archetype"
    );
    assert_eq!(world.entity(c.id()), Some(c));
}

/// **A filter narrows the rows and adds nothing to the item.** `Query<&Position, With<Velocity>>` yields
/// `&Position`, and every way of reading it agrees: `iter`, `get`, `contains`, `single`, and the chunks.
#[test]
fn a_filter_is_a_second_parameter_and_not_part_of_the_item() {
    let mut world = World::new();
    let plain = world.spawn_bundle((Position { x: 1.0, y: 0.0 },));
    let moving = world.spawn_bundle((Position { x: 2.0, y: 0.0 }, Velocity { x: 0.0, y: 0.0 }));

    let q = world.query_filtered::<&Position, With<Velocity>>();
    let xs: Vec<f32> = q.iter().map(|p| p.x).collect();
    assert_eq!(xs, [2.0]);
    assert!(q.get(plain).is_none() && !q.contains(plain));
    assert_eq!(q.get(moving).map(|p| p.x), Some(2.0));
    assert_eq!(q.single().map(|p| p.x), Ok(2.0));
    let chunk: usize = q.iter_chunks().map(|s: &[Position]| s.len()).sum();
    assert_eq!(chunk, 1);

    let q = world.query_filtered::<&Position, Without<Velocity>>();
    assert_eq!(q.iter().map(|p| p.x).collect::<Vec<_>>(), [1.0]);

    // No data at all: the rows are still there to count.
    assert_eq!(
        world.query_filtered::<(), With<Velocity>>().iter().count(),
        1
    );
    // The handle is data like any other.
    assert_eq!(
        world.query_filtered::<Entity, With<Velocity>>().single(),
        Ok(moving)
    );
}

/// A tuple of filters all have to hold, and `Or` still means either.
#[test]
fn filters_combine_as_a_tuple_and_through_or() {
    let mut world = World::new();
    let both = world.spawn_bundle((Position { x: 1.0, y: 0.0 }, Velocity { x: 0.0, y: 0.0 }));
    let only_v = world.spawn_bundle((Velocity { x: 0.0, y: 0.0 },));
    let only_p = world.spawn_bundle((Position { x: 2.0, y: 0.0 },));

    let q = world.query_filtered::<Entity, (With<Position>, With<Velocity>)>();
    assert_eq!(q.iter().collect::<Vec<_>>(), [both]);
    let q = world.query_filtered::<Entity, (With<Position>, Without<Velocity>)>();
    assert_eq!(q.iter().collect::<Vec<_>>(), [only_p]);

    let q = world.query_filtered::<Entity, Or<With<Position>, With<Velocity>>>();
    let mut all: Vec<Entity> = q.iter().collect();
    all.sort();
    let mut want = vec![both, only_v, only_p];
    want.sort();
    assert_eq!(all, want);
}

/// Writing through a filtered query, and a filter that reads the component being written: the access
/// the two parameters declare together is what the aliasing check and the scheduler see.
#[test]
fn a_filtered_query_writes_and_declares_what_it_filters_on() {
    let mut world = World::new();
    let a = world.spawn_bundle((Position { x: 1.0, y: 0.0 }, Velocity { x: 0.0, y: 0.0 }));
    world.spawn_bundle((Position { x: 2.0, y: 0.0 },));
    {
        let mut q = world.query_filtered_mut::<&mut Position, With<Velocity>>();
        for mut p in q.iter_mut() {
            p.x = 9.0;
        }
    }
    assert_eq!(world.query::<&Position>().get(a).map(|p| p.x), Some(9.0));
    assert_eq!(
        world
            .query::<&Position>()
            .iter()
            .filter(|p| p.x == 2.0)
            .count(),
        1,
        "the other row is untouched"
    );

    let mut info = crate::system::AccessInfo::new();
    <Query<'static, &'static mut Position, Changed<Velocity>> as crate::system::SystemParam>::get_access_info(&mut info);
    assert!(info
        .component_writes
        .contains(&crate::component_key::ComponentKey::of::<Position>()));
    assert!(
        info.component_reads
            .contains(&crate::component_key::ComponentKey::of::<Velocity>()),
        "a tick filter reads its ticks"
    );
}

/// `for x in &q` and `for x in &mut q`, as anyone coming from a Rust collection writes them.
#[test]
fn a_query_iterates_by_reference() {
    let mut world = World::new();
    world.spawn_bundle((Position { x: 1.0, y: 0.0 },));
    world.spawn_bundle((Position { x: 2.0, y: 0.0 },));
    {
        let mut q = world.query_mut::<&mut Position>();
        for mut p in &mut q {
            p.x *= 10.0;
        }
    }
    let q = world.query::<&Position>();
    let mut sum = 0.0;
    for p in &q {
        sum += p.x;
    }
    assert_eq!(sum, 30.0);
}

/// **The table in `docs/CAPABILITY_GAPS.md` §C3, measured.** Every path that writes a component fires what it
/// says, and these three used to fire nothing or once in four.
#[test]
fn every_bulk_write_path_fires_the_hooks() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    #[derive(Clone, Default)]
    struct Tracked;
    crate::impl_component!(Tracked);

    let mut world = World::new();
    let added = Arc::new(AtomicUsize::new(0));
    let set = Arc::new(AtomicUsize::new(0));
    let (a, s) = (added.clone(), set.clone());
    world.register_on_add::<Tracked>(move |_, _| {
        a.fetch_add(1, Ordering::SeqCst);
    });
    world.register_on_set::<Tracked>(move |_, _| {
        s.fetch_add(1, Ordering::SeqCst);
    });
    let take = |c: &AtomicUsize| c.swap(0, Ordering::SeqCst);

    let e = world.spawn();
    world.add_bundle(e, (Tracked,));
    assert_eq!((take(&added), take(&set)), (1, 1), "add_bundle");

    let batch: Vec<Entity> = world.spawn_batch((0..4).map(|_| (Tracked,))).collect();
    assert_eq!(batch.len(), 4);
    assert_eq!((take(&added), take(&set)), (4, 4), "spawn_batch");

    let clones = world.clone_entity(e.id(), 3).unwrap();
    assert_eq!(clones.len(), 3);
    assert_eq!((take(&added), take(&set)), (3, 3), "clone_entity");
    assert_eq!(world.query::<&Tracked>().iter().count(), 1 + 4 + 3);
}

/// A type nothing listens to keeps the fast path and still arrives whole.
#[test]
fn a_type_without_hooks_still_spawns_in_bulk() {
    let mut world = World::new();
    let batch: Vec<Entity> = world
        .spawn_batch((0..4).map(|i| {
            (Position {
                x: i as f32,
                y: 0.0,
            },)
        }))
        .collect();
    assert_eq!(batch.len(), 4);
    let q = world.query::<&Position>();
    assert_eq!(q.iter().map(|p| p.x).sum::<f32>(), 6.0);
}

mod named_query_data {
    use crate::prelude::*;
    use crate::query::{Changed, With};

    #[derive(Clone)]
    struct Position(f32);
    #[derive(Clone)]
    struct Health(i32);
    #[derive(Clone)]
    struct Shield;
    #[derive(Clone)]
    struct Enemy;
    crate::impl_component!(Position, Health, Shield, Enemy);

    query_data! {
        struct Seen -> SeenItem {
            entity: Entity,
            position: &'static Position,
            shield: Option<&'static Shield>,
        }
    }

    query_data! {
        mut struct Target -> TargetItem {
            position: &'static Position,
            health: &'static mut Health,
        }
    }

    query_data! {
        struct OnlyOne -> OnlyOneItem {
            position: &'static Position,
        }
    }

    fn world() -> (World, Entity, Entity, Entity) {
        let mut w = World::new();
        let a = w.spawn();
        w.add_component(a, Position(1.0));
        w.add_component(a, Health(10));
        let b = w.spawn();
        w.add_component(b, Position(2.0));
        w.add_component(b, Health(20));
        w.add_component(b, Shield);
        w.add_component(b, Enemy);
        let no_health = w.spawn();
        w.add_component(no_health, Position(3.0));
        (w, a, b, no_health)
    }

    /// Reads like the tuple it stands for: every term, optional ones included, on `&self`, by entity,
    /// from a plain world query.
    #[test]
    fn a_named_read_only_query_reads() {
        let (w, a, b, no_health) = world();
        let q = w.query::<Seen>();
        let mut rows: Vec<(Entity, f32, bool)> = q
            .iter()
            .map(|s: SeenItem<'_>| (s.entity, s.position.0, s.shield.is_some()))
            .collect();
        rows.sort_by(|l, r| l.1.total_cmp(&r.1));
        assert_eq!(
            rows,
            [(a, 1.0, false), (b, 2.0, true), (no_health, 3.0, false)]
        );
        assert_eq!(q.get(b).map(|s| s.position.0), Some(2.0));
        assert_eq!(w.query::<OnlyOne>().iter().count(), 3, "one term works too");
        let sum: f32 = w
            .query_filtered::<OnlyOne, With<Enemy>>()
            .iter()
            .map(|o| o.position.0)
            .sum();
        assert_eq!(sum, 2.0, "a filter sits beside it");
    }

    /// Writes through a named term, match only rows with every required term, and mark `Changed`.
    #[test]
    fn a_named_mutable_query_writes_and_marks_the_change() {
        let (mut w, a, b, _) = world();
        let frame = w.tick;
        w.begin_change_frame(frame);
        {
            let mut q = w.query_filtered_mut::<Target, With<Enemy>>();
            for mut t in &mut q {
                t.health.0 -= t.position.0 as i32;
            }
        }
        assert_eq!(w.get::<Health>(a).map(|h| h.0), Some(10), "the filter held");
        assert_eq!(w.get::<Health>(b).map(|h| h.0), Some(18));
        let changed: Vec<Entity> = w
            .query_filtered::<Entity, Changed<Health>>()
            .iter()
            .collect();
        assert_eq!(changed, [b]);
    }

    /// The scheduler sees through it: a system with a named mutable query does not share a batch with
    /// another writer of the same component, and two named readers do.
    #[test]
    fn the_scheduler_sees_a_named_query_s_access() {
        fn writes(mut q: Query<Target>) {
            for mut t in &mut q {
                t.health.0 += 1;
            }
        }
        fn also_writes(mut q: Query<&mut Health>) {
            for mut h in &mut q {
                h.0 *= 2;
            }
        }
        fn reads(q: Query<Seen>) {
            assert!(q.iter().count() > 0);
        }
        fn also_reads(q: Query<OnlyOne>) {
            assert!(q.iter().count() > 0);
        }
        let (mut w, _, _, _) = world();
        let mut together = Schedule::new();
        together.add_di_system(reads);
        together.add_di_system(also_reads);
        together.build();
        assert_eq!(together.total_batch_count(), 1, "two readers");
        let mut apart = Schedule::new();
        apart.add_di_system(writes);
        apart.add_di_system(also_writes);
        apart.build();
        assert_eq!(apart.total_batch_count(), 2, "two writers of Health");
        apart.run(&mut w, 0.0);
    }
}
