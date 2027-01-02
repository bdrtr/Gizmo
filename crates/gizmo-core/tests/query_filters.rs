//! Regression (audit round 2, 2026-06-29): per-row filtering must be honored by the
//! `Or` combinator and rejected (not silently ignored) by `iter_chunks`.
//!
//! Pattern (A) sibling-divergence: every WorldQuery impl narrows at two levels —
//! `matches_archetype` (archetype) + `filter_row` (per-row). Operands whose
//! `matches_archetype` is intentionally WIDE (sparse `With`/`Without`, `Changed`/`Added`)
//! do the real test in `filter_row`. `Or` widened `matches_archetype` (T1||T2) but stubbed
//! `filter_row` to `true`, so it matched entities with NEITHER component. `iter_chunks`
//! returned whole contiguous archetype slices and never called `filter_row`, silently
//! ignoring those filters.

use gizmo_core::component::Parent;
use gizmo_core::component::{Component, StorageType};
use gizmo_core::query::Changed;
use gizmo_core::{Entity, Or, With, Without, World};

#[derive(Clone)]
struct Marker(u32);
impl Component for Marker {}

#[derive(Clone)]
struct SparseA;
impl Component for SparseA {
    fn storage_type() -> StorageType {
        StorageType::SparseSet
    }
}
#[derive(Clone)]
struct SparseB;
impl Component for SparseB {
    fn storage_type() -> StorageType {
        StorageType::SparseSet
    }
}

#[derive(Clone)]
struct TableA;
impl Component for TableA {}
#[derive(Clone)]
struct TableB;
impl Component for TableB {}

#[test]
fn or_with_sparse_operands_matches_either_never_neither() {
    let mut world = World::new();
    let a = world.spawn();
    world.add_component(a, Marker(1));
    world.add_component(a, SparseA);
    let b = world.spawn();
    world.add_component(b, Marker(2));
    world.add_component(b, SparseB);
    let _c = {
        let c = world.spawn();
        world.add_component(c, Marker(3)); // has NEITHER tag
        c
    };

    let mut got: Vec<u32> = world
        .query_filtered::<&Marker, Or<With<SparseA>, With<SparseB>>>()
        .iter()
        .map(|m| m.0)
        .collect();
    got.sort();
    assert_eq!(
        got,
        vec![1, 2],
        "Or<With<sparse>,With<sparse>> must match entities with A or B, never the one with neither"
    );
}

#[test]
fn or_with_without_sparse_mixed() {
    let mut world = World::new();
    // a: A & B | b: B only | c: neither | d: A only
    let a = world.spawn();
    world.add_component(a, Marker(1));
    world.add_component(a, SparseA);
    world.add_component(a, SparseB);
    let b = world.spawn();
    world.add_component(b, Marker(2));
    world.add_component(b, SparseB);
    let c = world.spawn();
    world.add_component(c, Marker(3));
    let d = world.spawn();
    world.add_component(d, Marker(4));
    world.add_component(d, SparseA);

    // has A  OR  lacks B  → a(hasA), c(lacksB), d(hasA). b is excluded (no A, has B).
    let mut got: Vec<u32> = world
        .query_filtered::<&Marker, Or<With<SparseA>, Without<SparseB>>>()
        .iter()
        .map(|m| m.0)
        .collect();
    got.sort();
    assert_eq!(got, vec![1, 3, 4]);
}

#[test]
fn or_with_table_operands_still_works() {
    let mut world = World::new();
    let a = world.spawn();
    world.add_component(a, Marker(1));
    world.add_component(a, TableA);
    let b = world.spawn();
    world.add_component(b, Marker(2));
    world.add_component(b, TableB);
    let c = world.spawn();
    world.add_component(c, Marker(3));

    let mut got: Vec<u32> = world
        .query_filtered::<&Marker, Or<With<TableA>, With<TableB>>>()
        .iter()
        .map(|m| m.0)
        .collect();
    got.sort();
    assert_eq!(
        got,
        vec![1, 2],
        "the common Or<With<table>,...> case must still work"
    );
    let _ = c;
}

#[test]
#[should_panic(expected = "per-row-filtered")]
fn iter_chunks_rejects_sparse_filtered_query() {
    let mut world = World::new();
    let a = world.spawn();
    world.add_component(a, Marker(1));
    world.add_component(a, SparseA);
    let q = world.query_filtered::<&Marker, With<SparseA>>();
    let _ = q.iter_chunks().count(); // must panic, not silently ignore the filter
}

#[test]
fn iter_chunks_works_on_plain_data_and_table_filter() {
    let mut world = World::new();
    for i in 0..3 {
        let e = world.spawn();
        world.add_component(e, Marker(i));
    }
    // plain data query → fast path
    let q = world.query::<&Marker>();
    let total: usize = q.iter_chunks().map(|s| s.len()).sum();
    assert_eq!(total, 3);

    // table With is archetype-level (no per-row filter) → chunks allowed
    let mut w2 = World::new();
    let a = w2.spawn();
    w2.add_component(a, Marker(1));
    w2.add_component(a, TableA);
    let b = w2.spawn();
    w2.add_component(b, Marker(2)); // no TableA → different archetype
    let q2 = w2.query_filtered::<&Marker, With<TableA>>();
    let total2: usize = q2.iter_chunks().map(|s| s.len()).sum();
    assert_eq!(
        total2, 1,
        "table With selects the archetype; chunks yields only it"
    );
}

#[derive(Clone, Debug, PartialEq)]
struct Load(u32);
#[derive(Clone)]
struct Marked;
gizmo_core::impl_component!(Load, Marked);

/// Three thousand entities of three archetypes, the last of them without a `Load`.
fn loads(world: &mut World) -> Vec<Entity> {
    (0..3000)
        .map(|i| {
            let e = world.spawn();
            match i % 3 {
                0 => world.add_component(e, Load(i)),
                1 => {
                    world.add_component(e, Load(i));
                    world.add_component(e, Marked);
                }
                _ => world.add_component(e, Marked),
            }
            e
        })
        .collect()
}

/// A lookup finds what `get_mut` does whatever archetype comes after which, marks what it writes, and knows a
/// dead entity from the one that took its slot.
#[test]
fn a_lookup_finds_what_get_mut_does() {
    let mut world = World::new();
    let all = loads(&mut world);
    world.despawn(all[0]);
    let heir = world.spawn();
    world.add_component(heir, Load(7));
    let asked: Vec<Entity> = all.iter().copied().chain([heir]).collect();

    let mut query = world.query_mut::<&mut Load>();
    let one_by_one: Vec<_> = asked
        .iter()
        .map(|e| query.get_mut(*e).map(|l| l.0))
        .collect();
    let mut lookup = query.lookup();
    let found: Vec<_> = asked
        .iter()
        .map(|e| lookup.get_mut(*e).map(|l| l.0))
        .collect();
    assert_eq!(found, one_by_one);
    assert_eq!(found[0], None, "the dead one");
    assert_eq!(found[2], None, "one with no Load");
    assert_eq!(found.last(), Some(&Some(7)));

    let since = world.tick;
    world.begin_change_frame(since);
    let mut query = world.query_mut::<&mut Load>();
    let mut lookup = query.lookup();
    lookup.get_mut(all[4]).unwrap().0 = 1;
    let _ = lookup.get_mut(all[3]).unwrap().0;
    let changed = world.query_since::<Entity, Changed<Load>>(since);
    assert_eq!(changed.iter().collect::<Vec<_>>(), [all[4]]);
}

/// Every core at once makes the list one of them would, in its order, after what was there.
#[test]
fn rows_gathered_by_every_core_are_in_order() {
    let mut world = World::new();
    let heir = loads(&mut world)[0];
    let query = world.query_filtered::<(Entity, &Load, Option<&Marked>), Without<Parent>>();
    let row = |(e, load, marked): (Entity, &Load, Option<&Marked>)| (e, load.0, marked.is_some());
    let mut out = vec![(heir, 9, true)];
    query.par_extend_into(&mut out, row);
    assert_eq!(out.len(), 2001);
    assert_eq!(out[1..], query.iter().map(row).collect::<Vec<_>>());
}

#[test]
#[should_panic(expected = "per-row-filtered")]
fn rows_filtered_one_by_one_are_not_gathered_by_every_core() {
    let world = World::new();
    world
        .query_filtered::<&Load, Changed<Load>>()
        .par_extend_into(&mut Vec::new(), |load| load.0);
}
