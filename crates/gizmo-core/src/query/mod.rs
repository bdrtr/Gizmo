//! Reading and writing components: [`Query`], its filters, and its iterators.
//!
//! A query names the components it touches and the engine derives from that both which
//! entities match and which other systems it can run beside. Access is checked, so two
//! aliasing `&mut` views of the same component cannot be built in safe code.
//!
//! Filters (`With`, `Without`, `Changed`, `Added`) narrow the match without contributing
//! data. Note which ones are per-ROW rather than per-archetype: the chunked iterators cannot
//! serve those and reject them up front.
use crate::archetype::Archetype;
use crate::component_key::ComponentKey;
use crate::world::World;
use std::marker::PhantomData;

mod default_filters;
mod fetch;
mod iter;

pub use access::{QueryCombinations, QueryCombinationsMut, QueryLookup};
pub use default_filters::DefaultQueryFilters;
pub use fetch::{FetchComponent, Mut};
pub use iter::{QueryChunksIter, QueryIter};

/// Why [`Query::single`] / [`Query::single_mut`] found no one answer.
///
/// Both cases are ordinary game states rather than bugs — the player has not spawned yet, or a
/// second camera was added for split screen — so they come back as a value instead of a panic,
/// and a system decides what each one means.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuerySingleError {
    /// Nothing matched.
    NoEntities,
    /// More than one entity matched; `single` will not pick one for you.
    MultipleEntities,
}

impl std::fmt::Display for QuerySingleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoEntities => f.write_str("the query matched no entity"),
            Self::MultipleEntities => f.write_str("the query matched more than one entity"),
        }
    }
}

impl std::error::Error for QuerySingleError {}

// =========================================================================
// SEALED FETCH
// =========================================================================
//
// `FetchComponent` is the shared half of `&T`, `&mut T` and `Option<..>` and stays sealed: it is how
// this crate writes those three, not something a term written elsewhere needs. That term implements
// `WorldQuery` itself, an `unsafe trait` whose contract is the one that keeps a query sound.
#[doc(hidden)]
pub mod sealed {
    pub trait SealedFetch {}
}

// =========================================================================
// WORLD QUERY TRAIT
// =========================================================================

/// One operand — or a tuple of operands — of a [`Query`].
///
/// Implemented for `&T`, `&mut T`, `Option<..>`, [`Entity`](crate::entity::Entity), the filters
/// ([`With`], [`Without`], [`Changed`], [`Added`], [`Or`]) and for tuples of 2 to 12 of those, and by
/// [`query_data!`](crate::query_data) for a named struct of terms. A term this crate does not ship —
/// Bevy's `Has<T>`, a fetch over a storage of your own — is an `unsafe impl` of it; `tests/downstream_query.rs`
/// writes `Has<T>`. Its accessors are `unsafe` and speak in raw pointers: the trait is the query
/// machinery's own interface, opened as Bevy opens its `WorldQuery`, with the contract below.
///
/// Matching happens in two stages, and the split is the thing to understand before touching an
/// impl:
///
/// 1. [`matches_archetype`](WorldQuery::matches_archetype) — coarse, per archetype, evaluated
///    once when the query is built. Selects which archetypes are visited at all.
/// 2. [`filter_row`](WorldQuery::filter_row) — fine, per row, evaluated on every visited row.
///
/// Stage 1 is allowed to be *wider* than the truth and stage 2 narrows it. Components stored in
/// a `SparseSet` live outside archetypes, so their stage 1 answers `true` everywhere and the
/// real test happens in stage 2. [`has_row_filter`](WorldQuery::has_row_filter) reports whether
/// stage 2 carries any meaning for this query, which is what lets chunk iteration reject the
/// queries it cannot honour.
///
/// # Safety
///
/// A query is sound because of what an impl promises here, and the scheduler, the aliasing check and
/// every iterator take it at its word:
///
/// 1. **[`check_aliasing`](WorldQuery::check_aliasing) declares everything the term touches**: every
///    component whose value or ticks it reads, as a read, and every one it writes or hands out
///    mutably, as a write — through [`declare_access`], which panics on a combination that would alias.
///    The scheduler batches systems by this list; anything missing can be written by another system
///    while this one reads it.
/// 2. **`fetch_raw`, `get_item`, `filter_row` and `get_slice` touch nothing else**, and only in the mode
///    declared: no write to what was declared a read, no `&mut` to what was not declared a write. A
///    fetch addresses only `world` and `arch` as they are while the query borrows them (`'w`), and an
///    item or slice lives no longer than `'w`.
/// 3. **A fetch serves every row it is offered.** When `fetch_raw` returns `Some` for an archetype,
///    `get_item` and `filter_row` must be sound for every row below the archetype's length — rows of
///    one archetype may be visited in any order, and on different threads at once — and `get_slice`
///    for the whole length. `matches_archetype` may admit more archetypes than the term matches, never
///    fewer; the rows of a wrongly admitted one must still be safe to visit.
/// 4. **`StaticType` belongs to this term.** Queries with the same `StaticType` share one cached
///    archetype list, so two terms naming it must answer `matches_archetype` alike: name `Self`, or a
///    type of your own, never a component another term keys on.
/// 5. **Two items of one query for different rows never alias.** Whatever `get_item` hands out for one
///    row must be disjoint from what it hands out for another, since a query yields them together.
pub unsafe trait WorldQuery {
    /// A `'static` stand-in used as the cache key for this query's archetype-match list
    /// (see `World::query_cached`). The query machinery never constructs a value of it — only
    /// `TypeId::of::<Self::StaticType>()` is ever taken — so it is free to name an ordinary
    /// data-carrying type, and for `&T`/`&mut T` it names the component `T` itself.
    /// Queries that map to the same `StaticType` share one cache entry, so they must have
    /// identical `matches_archetype` behaviour; `&T` and `&mut T` deliberately collapse to the
    /// same key because their archetype predicates are identical.
    type StaticType: 'static;
    /// Per-archetype resolved access: the raw pointers (or, for sparse storage, the address of
    /// the sparse set) that `get_item`/`filter_row`/`get_slice` index into. Produced once per
    /// archetype by [`fetch_raw`](WorldQuery::fetch_raw).
    ///
    /// `Copy` is required because the same fetch is handed to every row of the archetype and is
    /// copied into each worker task of a parallel iteration. It holds no borrow of its own: it
    /// is valid only while the `&'w World` it was derived from is still borrowed and the
    /// archetype has not been structurally modified. Its lifetime may be shortened
    /// ([`Query::lookup`] does): one `'w` must be laid out, and mean, as any other.
    type Fetch<'w>: Copy;
    /// What one row yields: `&'w T` for `&T`, [`Mut<'w, T>`](Mut) for `&mut T`, and `()` for
    /// every filter — `With`/`Without`/`Changed`/`Added`/`Or` decide membership but carry no
    /// data. For a tuple, the tuple of the operands' items; filter operands still occupy their
    /// `()` slot in it.
    type Item<'w>;
    /// What one *whole archetype* yields in chunk iteration: `&'w [T]` for `&T`, `&'w mut [T]`
    /// for `&mut T`, `()` for filters. Only Table storage is contiguous — for a `SparseSet`
    /// component [`get_slice`](WorldQuery::get_slice) panics rather than fabricating a slice.
    type Slice<'w>;

    /// # Safety
    /// The archetype must be valid and the returned fetch pointer must stay valid for the whole lifetime of the archetype.
    unsafe fn fetch_raw<'w>(
        world: &'w World,
        arch: &Archetype,
        system_tick: u32,
    ) -> Option<Self::Fetch<'w>>;

    /// Appends this query's component access to `types` as `(TypeId, is_mut)` pairs, and
    /// **panics** if the accumulated set would be unsound.
    ///
    /// Unsound means: the same `TypeId` appears twice with at least one of the two mutable,
    /// which would hand out two `&mut T` — or a `&mut T` next to a `&T` — for the same row.
    /// So `(&mut A, &mut A)` and `(&A, &mut A)` panic, while `(&A, &A)` and `(&mut A, &mut B)`
    /// are fine. The panic happens when the query is *constructed*, not when it is iterated.
    /// This cannot be a compile-time check because `TypeId` equality is not comparable in a
    /// const context.
    ///
    /// Filters must declare their access too, even though they yield no data:
    /// `Changed<T>`/`Added<T>` declare a *read* of `T` (they read the same `ComponentTicks`
    /// that `&mut T` writes), and `Or` forwards both operands. `With`/`Without` declare
    /// nothing — they touch no component memory. The same pairs are consumed by the system
    /// scheduler to classify a system as a reader or writer of each component.
    fn check_aliasing(types: &mut Vec<(ComponentKey, bool)>);

    /// Coarse, per-archetype admission test. Evaluated once for every archetype when the query
    /// is built; only archetypes answering `true` are ever visited, and an archetype rejected
    /// here can never be recovered by a row filter.
    ///
    /// It may be deliberately WIDER than the real predicate, and for `SparseSet`-stored
    /// components it is: their data lives outside archetypes, so those impls answer `true` for
    /// every archetype and leave the actual membership test to
    /// [`filter_row`](WorldQuery::filter_row). It must never be narrower than the truth.
    fn matches_archetype(arch: &Archetype) -> bool;

    /// # Safety
    /// The `row` value must be smaller than the archetype's element count.
    unsafe fn get_item<'w>(fetch: Self::Fetch<'w>, row: usize, entity_id: u32) -> Self::Item<'w>;

    /// # Safety
    /// A valid fetch and a `row` within the archetype's bounds must be supplied.
    unsafe fn filter_row<'w>(
        fetch: Self::Fetch<'w>,
        row: usize,
        entity_id: u32,
        system_tick: u32,
    ) -> bool;

    /// # Safety
    /// The `len` value must not exceed the archetype's element count.
    unsafe fn get_slice<'w>(fetch: Self::Fetch<'w>, len: usize) -> Self::Slice<'w>;

    /// Does this query REQUIRE per-row (`filter_row`) narrowing — that is, is
    /// `matches_archetype` deliberately WIDE and the real test in `filter_row`?
    /// `true` for SparseSet `With`/`Without` (matches is true on every archetype) and for
    /// `Changed`/`Added`/`Or` (per-row by their nature). Since `iter_chunks` returns the
    /// archetype's ENTIRE contiguous slice it CANNOT HONOUR these filters → it rejects such
    /// queries (see [`Query::iter_chunks`]). `false` for Table `With`/`Without`
    /// (matches_archetype suffices) → chunk iteration with them is safe.
    fn has_row_filter() -> bool {
        false
    }

    /// Does this query opt out of the world's [`DefaultQueryFilters`]?
    ///
    /// `false` for everything except [`IgnoreDefaultFilters`], and a tuple answers `true` if any
    /// of its operands does. Defaulted, so a query operand that has never heard of default filters
    /// keeps the safe answer — which is the direction a default has to fail in.
    fn ignores_default_filters() -> bool {
        false
    }
}

// =========================================================================
// NAMED QUERY DATA
// =========================================================================

/// A named query term: a struct of the terms a query asks for, so several systems can share one, and
/// `hero.health` reads better than `.2`. What Bevy's `#[derive(QueryData)]` does, with the item's name
/// written out because a declarative macro cannot make one up.
///
/// ```
/// use gizmo_core::prelude::*;
/// use gizmo_core::query_data;
/// # #[derive(Clone)] pub struct Position(f32);
/// # #[derive(Clone)] pub struct Health(i32);
/// # #[derive(Clone)] pub struct Shield;
/// # gizmo_core::impl_component!(Position, Health, Shield);
///
/// query_data! {
///     /// What the damage system needs of a target.
///     pub mut struct Target -> TargetItem {
///         pub entity: Entity,
///         pub position: &'static Position,
///         pub health: &'static mut Health,
///         pub shield: Option<&'static Shield>,
///     }
/// }
///
/// fn hurt(mut targets: Query<Target>) {
///     for mut target in &mut targets {
///         if target.shield.is_none() && target.position.0 > 0.0 {
///             target.health.0 -= 1;
///         }
///     }
/// }
/// ```
///
/// Without `mut` the struct is read-only, so it works with [`World::query`](crate::world::World::query)
/// and `&self` iteration, and a `&'static mut` term in it does not compile:
///
/// ```compile_fail
/// # use gizmo_core::query_data;
/// # #[derive(Clone)] struct Health(i32);
/// # gizmo_core::impl_component!(Health);
/// query_data! {
///     struct Sneaky -> SneakyItem {
///         health: &'static mut Health,
///     }
/// }
/// ```
///
/// Everything goes through the tuple of its fields: which rows match, what aliases, what the scheduler
/// is told. So it is as safe as writing the tuple, which is why the macro's `unsafe impl` needs no
/// promise from its caller. It takes up to eleven terms.
#[macro_export]
macro_rules! query_data {
    (
        $(#[$meta:meta])*
        $vis:vis struct $name:ident -> $item:ident {
            $( $(#[$fmeta:meta])* $fvis:vis $field:ident : $term:ty ),+ $(,)?
        }
    ) => {
        $crate::query_data!(@common [$(#[$meta])*] $vis $name $item { $( [$(#[$fmeta])*] $fvis $field : $term ),+ });
        // SAFETY: every term is `ReadOnlyQuery` — the `const` below fails to compile otherwise — and
        // the struct is the tuple of them.
        unsafe impl $crate::query::ReadOnlyQuery for $name {}
        const _: fn() = || {
            fn every_term_is_read_only<T: $crate::query::ReadOnlyQuery>() {}
            $( every_term_is_read_only::<$term>(); )+
        };
    };
    (
        $(#[$meta:meta])*
        $vis:vis mut struct $name:ident -> $item:ident {
            $( $(#[$fmeta:meta])* $fvis:vis $field:ident : $term:ty ),+ $(,)?
        }
    ) => {
        $crate::query_data!(@common [$(#[$meta])*] $vis $name $item { $( [$(#[$fmeta])*] $fvis $field : $term ),+ });
    };
    (@common [$($meta:tt)*] $vis:vis $name:ident $item:ident {
        $( [$($fmeta:tt)*] $fvis:vis $field:ident : $term:ty ),+
    }) => {
        $($meta)*
        $vis struct $name;

        /// What one row of the query of the same name yields.
        $vis struct $item<'w> {
            $( $($fmeta)* $fvis $field: <$term as $crate::query::WorldQuery>::Item<'w>, )+
        }

        impl $crate::query::QueryData for $name {}

        // SAFETY: every method is the tuple of the fields' own, so the struct keeps exactly the
        // promises its terms keep; the item only renames the tuple's.
        unsafe impl $crate::query::WorldQuery for $name {
            type StaticType = <($($term,)+ ()) as $crate::query::WorldQuery>::StaticType;
            type Fetch<'w> = <($($term,)+ ()) as $crate::query::WorldQuery>::Fetch<'w>;
            type Item<'w> = $item<'w>;
            type Slice<'w> = <($($term,)+ ()) as $crate::query::WorldQuery>::Slice<'w>;

            unsafe fn fetch_raw<'w>(
                world: &'w $crate::world::World,
                arch: &$crate::archetype::Archetype,
                tick: u32,
            ) -> ::std::option::Option<Self::Fetch<'w>> {
                // SAFETY: the same contract as this method's, passed on to the tuple of the fields.
                unsafe { <($($term,)+ ()) as $crate::query::WorldQuery>::fetch_raw(world, arch, tick) }
            }
            fn check_aliasing(types: &mut ::std::vec::Vec<($crate::component_key::ComponentKey, bool)>) {
                <($($term,)+ ()) as $crate::query::WorldQuery>::check_aliasing(types)
            }
            fn matches_archetype(arch: &$crate::archetype::Archetype) -> bool {
                <($($term,)+ ()) as $crate::query::WorldQuery>::matches_archetype(arch)
            }
            unsafe fn get_item<'w>(fetch: Self::Fetch<'w>, row: usize, entity_id: u32) -> Self::Item<'w> {
                // SAFETY: as `fetch_raw`.
                let ($($field,)+ _) = unsafe { <($($term,)+ ()) as $crate::query::WorldQuery>::get_item(fetch, row, entity_id) };
                $item { $($field,)+ }
            }
            unsafe fn filter_row<'w>(fetch: Self::Fetch<'w>, row: usize, entity_id: u32, tick: u32) -> bool {
                // SAFETY: as `fetch_raw`.
                unsafe { <($($term,)+ ()) as $crate::query::WorldQuery>::filter_row(fetch, row, entity_id, tick) }
            }
            unsafe fn get_slice<'w>(fetch: Self::Fetch<'w>, len: usize) -> Self::Slice<'w> {
                // SAFETY: as `fetch_raw`.
                unsafe { <($($term,)+ ()) as $crate::query::WorldQuery>::get_slice(fetch, len) }
            }
            fn has_row_filter() -> bool {
                <($($term,)+ ()) as $crate::query::WorldQuery>::has_row_filter()
            }
            fn ignores_default_filters() -> bool {
                <($($term,)+ ()) as $crate::query::WorldQuery>::ignores_default_filters()
            }
        }
    };
}

// =========================================================================
// READ-ONLY QUERY MARKER
// =========================================================================
//
// Marks queries that yield ONLY shared (`&T`) access — never `&mut T`. Such a query
// is sound to construct and iterate from a shared `&World`: any number can coexist
// because no `&mut T` ever escapes. `&mut T` is deliberately NOT `ReadOnlyQuery`.
//
// This is what makes the safe entry points sound:
// - [`World::query`](crate::world::World::query) bounds `Q: ReadOnlyQuery`, so a
//   mutable query can never be built from `&World` in safe code (the dual-`Mut` UB).
// - [`Query`] gates its `&self` accessors (`iter`/`get`/`iter_chunks`/`par_for_each`)
//   behind `ReadOnlyQuery`; mutable access goes through the `&mut self` variants, so
//   two live `&mut T` to the same storage are impossible without `unsafe`.
//
// `unsafe`: an impl on a `Mut`-bearing query would reopen the hole.
/// Marker for queries that yield **only** shared access — `&T` and the data-less filters,
/// never `&mut T`.
///
/// This is the bound that makes the shared entry points sound. Because no `&mut T` can escape
/// such a query, any number of them may coexist over the same `&World`. Accordingly:
///
/// - [`World::query`](crate::world::World::query) requires it, so a mutable query cannot be
///   built from a shared borrow in safe code;
/// - [`Query`] gates its `&self` accessors (`iter`, `get`, `iter_chunks`, `par_for_each`)
///   behind it, so mutable access has to go through the `&mut self` variants.
///
/// `&mut T` is pointedly *not* an implementor. A tuple implements it only when every element
/// does, and `Or<A, B>` only when both operands do.
///
/// # Safety
///
/// The impl promises that no item and no slice of the term gives mutable access to anything, and that
/// its [`check_aliasing`](WorldQuery::check_aliasing) declares no write: implementing it for a
/// `Mut`-bearing term would reopen exactly the aliasing hole it exists to close.
pub unsafe trait ReadOnlyQuery: WorldQuery {}

/// What a [`Query`] hands out per row, its first parameter: `&T`, `&mut T`, `Option<&T>`,
/// [`Entity`](crate::entity::Entity), `()` for nothing, and tuples of those.
///
/// A filter is not one of these, which is what keeps the item free of `()`: `Query<&T, With<U>>` yields
/// `&T`. A term written elsewhere implements it beside [`WorldQuery`].
///
/// ```compile_fail,E0277
/// # use gizmo_core::prelude::*;
/// # #[derive(Clone)] struct A;
/// # gizmo_core::impl_component!(A);
/// # #[derive(Clone)] struct B;
/// # gizmo_core::impl_component!(B);
/// # let world = World::new();
/// let _ = world.query::<(&A, With<B>)>(); // a filter belongs in `query_filtered::<&A, With<B>>()`
/// ```
pub trait QueryData: WorldQuery {}

/// What narrows a [`Query`] without handing anything out, its second parameter: [`With`], [`Without`],
/// [`Changed`], [`Added`], [`Or`], `()` for nothing, and tuples of those, which must all hold.
///
/// A term written elsewhere implements it beside [`ReadOnlyQuery`].
pub trait QueryFilter: ReadOnlyQuery {}

impl<T0: FetchComponent> QueryData for T0 where T0::Component: crate::component::Component {}
impl<C: FetchComponent> QueryData for Option<C> where C::Component: crate::component::Component {}
impl QueryData for crate::entity::Entity {}
impl QueryFilter for IgnoreDefaultFilters {}
impl<T1: ReadOnlyQuery, T2: ReadOnlyQuery> QueryFilter for Or<T1, T2> {}

// =========================================================================
// QUERY STRUCT
// =========================================================================

/// A resolved view over every entity whose components satisfy `Q`.
///
/// Constructed by [`World::query`](crate::world::World::query) (shared, `Q: ReadOnlyQuery`),
/// [`World::query_mut`](crate::world::World::query_mut) (exclusive) or
/// [`World::query_unchecked`](crate::world::World::query_unchecked) (`unsafe`, for systems that
/// only hold a `&World`). Construction runs [`WorldQuery::check_aliasing`] — which **panics**
/// on a `Q` that would alias, e.g. `(&mut A, &mut A)` — and resolves the set of matching
/// archetypes once. That set is a snapshot; the query borrows the world for `'w`, so no
/// archetype can appear, vanish or be reordered while it is alive.
///
/// Which accessors exist depends on `Q`. The `&mut self` family (`iter_mut`, `get_mut`,
/// `iter_chunks_mut`, `par_for_each_mut`) is available for every `Q` and ties each result to
/// the exclusive borrow of the query, so two live mutable views cannot be obtained from one
/// query. The `&self` family (`iter`, `get`, `iter_chunks`, `par_for_each`, `contains`,
/// `entities`) additionally requires `Q: ReadOnlyQuery`. Together those two rules are what
/// makes duplicate `&mut T` unreachable without `unsafe`.
///
/// # Iteration order
///
/// The sequential accessors — `iter`, `iter_mut`, `iter_chunks`, `iter_chunks_mut`,
/// `entities` — visit archetypes in ascending archetype index and, within an archetype, rows
/// in ascending row order. That much is *reproducible*: an identical sequence of world
/// operations produces an identical visit order, so repeated runs of the same simulation see
/// rows in the same order.
///
/// `par_for_each`/`par_for_each_mut` promise no order at all. They hand the archetype list, and
/// each archetype's rows, to a work-stealing pool; visit order is whatever the pool decides and
/// varies between runs. Only use them for work whose result does not depend on order.
///
/// Even where the order is defined it is not *meaningful*. It is neither spawn order nor
/// entity-id order, and it is not stable across edits to the world: despawning an entity or
/// adding/removing a component relocates rows by swap-remove, and archetype indices themselves
/// get renumbered when empty archetypes are collected. Never treat the order as a sort.
pub struct Query<'w, D: QueryData, F: QueryFilter = ()> {
    world: &'w World,
    /// What `Changed` and `Added` compare against: for a system's parameter, the tick that system last
    /// ran at, so each system sees each write once. Otherwise the world's [`change_ref_tick`](World::change_ref_tick).
    ref_tick: u32,
    /// The archetypes the query walks, worked out the first time it walks them ([`matching`](Self::matching)).
    /// A query asked only for one entity — `world.query::<&T>().get(e)`, the commonest use outside
    /// systems — never lists them: [`get`](Self::get) tests that entity's own archetype. Building the
    /// list scanned every archetype in the world and allocated, per query; a game reading a few
    /// components of a few hundred entities a frame spent most of its frame doing that (Aevum's view
    /// sync, 2026-11-29: 30 µs a unit on a desktop, ×6 on a phone). The list itself is the world's, shared
    /// by every query of the same type until an archetype is created or removed.
    matching_archetypes: std::sync::OnceLock<std::sync::Arc<[usize]>>,
    /// Whether the world's [`DefaultQueryFilters`](crate::query::DefaultQueryFilters) narrow it: a
    /// system's parameter ([`new_for_system`](Self::new_for_system)).
    default_filtered: bool,
    _marker: PhantomData<(D, F)>,
}

// =========================================================================
// ALIASING & IMPLS
// =========================================================================

/// Mutable aliasing check — if there are two mutable accesses to the same `TypeId` it is **UB**.
///
/// # Invariant
/// More than one mutable access (`&mut T`) to the same component type within a single query
/// is **strictly forbidden**. A use such as `Query<(&mut Position, &mut Position)>` panics at
/// run time. This check cannot be done at compile-time because Rust's type system cannot
/// compare `TypeId` equality in a const-context.
///
/// # Safe Usage
/// - `Query<(&Position, &mut Velocity)>` → ✅ (different types)
/// - `Query<(&mut Position, &mut Velocity)>` → ✅ (different types)
/// - `Query<(&mut Position, &mut Position)>` → ❌ PANIC!
/// - `Query<(&Position, &Position)>` → ✅ (both immutable — aliasing safe)
///
/// This is what a [`WorldQuery::check_aliasing`] calls for each component it touches, and what one
/// written outside this crate calls too.
///
/// # Panics
/// If `types` already holds `key` and either access is mutable.
#[inline]
pub fn declare_access(tid: ComponentKey, is_mut: bool, types: &mut Vec<(ComponentKey, bool)>) {
    for &(existing_tid, existing_mut) in types.iter() {
        if existing_tid == tid && (existing_mut || is_mut) {
            panic!(
                "Query aliasing UB detected! Component {:?} is accessed mutably more than once \
                 in the same query. This would cause undefined behavior. \
                 Use separate queries for components of the same type that need independent mutable access.",
                tid
            );
        }
    }
    types.push((tid, is_mut));
}

/// Archetype-level match shared by every component-keyed filter. SparseSet storage is
/// stored outside archetypes, so `matches_archetype` is intentionally WIDE there (every
/// archetype; the real per-row test lives in `filter_row`). For Table storage it matches
/// on presence: `want_present` is `true` for `With`/`Changed`/`Added`/`&T`, `false` for
/// `Without`. Centralizing this kills the copy-pasted `if sparse {true} else {has}` that
/// diverged across impls (the round-1/2 sibling-divergence bug class).
#[inline]
fn arch_matches<T: crate::component::Component>(arch: &Archetype, want_present: bool) -> bool {
    if T::storage_type() == crate::component::StorageType::SparseSet {
        true
    } else {
        arch.has_component(ComponentKey::of::<T>()) == want_present
    }
}

/// Generates the `WorldQuery` impl for a change-detection filter (`Changed`/`Added`).
/// They differ ONLY in which `ComponentTicks` field they read, so they share one body —
/// adding a new tick filter can't forget `check_aliasing` (the data-race guard) or
/// `has_row_filter` (the iter_chunks guard).
macro_rules! impl_tick_filter {
    ($(#[$meta:meta])* $name:ident, $field:ident) => {
        $(#[$meta])*
        pub struct $name<T>(PhantomData<T>);

        // Tick filters carry no data (`Item = ()`) → read-only.
        // SAFETY: the item is `()`, and `check_aliasing` declares a read.
        unsafe impl<T: crate::component::Component> ReadOnlyQuery for $name<T> {}
        impl<T: crate::component::Component> QueryFilter for $name<T> {}
        // SAFETY: reads `T`'s ticks — a column's for this archetype or the world's sparse set — and
        // declares that read; matches where `T` can be; `StaticType` is the filter itself.
        unsafe impl<T: crate::component::Component> WorldQuery for $name<T> {
            type StaticType = $name<T>;
            // (table ticks ptr, or the sparse set ptr for SparseSet storage)
            type Fetch<'w> = (
                *const crate::archetype::ComponentTicks,
                Option<*const crate::archetype::sparse_set::ComponentSparseSet>,
            );
            type Item<'w> = ();
            type Slice<'w> = ();

            unsafe fn fetch_raw<'w>(world: &'w World, arch: &Archetype, _tick: u32) -> Option<Self::Fetch<'w>> {
                if T::storage_type() == crate::component::StorageType::SparseSet {
                    let set = world.sparse_sets.get(&ComponentKey::of::<T>())?;
                    Some((std::ptr::null(), Some(set as *const _)))
                } else {
                    let col = arch.get_column(ComponentKey::of::<T>())?;
                    Some((col.ticks_ptr(), None))
                }
            }

            fn check_aliasing(types: &mut Vec<(ComponentKey, bool)>) {
                // Tick filters READ T's ComponentTicks — the same memory `&mut T` writes in
                // deref_mut. Declare a READ so the scheduler can't co-batch a `&mut T` writer
                // (unsynchronized read+write = data race).
                declare_access(ComponentKey::of::<T>(), false, types);
            }

            fn matches_archetype(arch: &Archetype) -> bool {
                arch_matches::<T>(arch, true)
            }

            unsafe fn filter_row<'w>(fetch: Self::Fetch<'w>, row: usize, entity_id: u32, tick: u32) -> bool {
                // `tick` = change_ref_tick (last run); rows stamped after it match.
                if let Some(set_ptr) = fetch.1 {
                    (*set_ptr).ticks_for(entity_id).is_some_and(|t| t.$field > tick)
                } else {
                    (*fetch.0.add(row)).$field > tick
                }
            }

            unsafe fn get_item<'w>(_f: Self::Fetch<'w>, _r: usize, _e: u32) -> Self::Item<'w> {}
            unsafe fn get_slice<'w>(_f: Self::Fetch<'w>, _l: usize) -> Self::Slice<'w> {}

            fn has_row_filter() -> bool {
                true // the tick test lives entirely in filter_row
            }
        }
    };
}

/// Generates the `WorldQuery` impl for a presence filter (`With`/`Without`). They differ
/// ONLY by the `$present` polarity, so one body guarantees they stay in lockstep — the
/// sparse per-row check, `matches_archetype`, and `has_row_filter` can't diverge.
macro_rules! impl_presence_filter {
    ($(#[$meta:meta])* $name:ident, $present:expr) => {
        $(#[$meta])*
        pub struct $name<T>(PhantomData<T>);

        // SAFETY: presence filters carry no data (`Item = ()`) and declare nothing.
        unsafe impl<T: crate::component::Component> ReadOnlyQuery for $name<T> {}
        impl<T: crate::component::Component> QueryFilter for $name<T> {}
        // SAFETY: reads only whether an archetype has `T`'s column or the sparse set holds the
        // entity — no component memory, so nothing to declare; `StaticType` is the filter itself.
        unsafe impl<T: crate::component::Component> WorldQuery for $name<T> {
            type StaticType = $name<T>;
            // (is_sparse, sparse set ptr). Table storage is always `(false, None)`.
            type Fetch<'w> = (
                bool,
                Option<*const crate::archetype::sparse_set::ComponentSparseSet>,
            );
            type Item<'w> = ();
            type Slice<'w> = ();

            unsafe fn fetch_raw<'w>(world: &'w World, _arch: &Archetype, _tick: u32) -> Option<Self::Fetch<'w>> {
                if T::storage_type() == crate::component::StorageType::SparseSet {
                    Some((true, world.sparse_sets.get(&ComponentKey::of::<T>()).map(|s| s as *const _)))
                } else {
                    Some((false, None))
                }
            }

            fn check_aliasing(_types: &mut Vec<(ComponentKey, bool)>) {}

            fn matches_archetype(arch: &Archetype) -> bool {
                arch_matches::<T>(arch, $present)
            }

            unsafe fn filter_row<'w>(fetch: Self::Fetch<'w>, _row: usize, entity_id: u32, _tick: u32) -> bool {
                // Table: matches_archetype already selected by presence → always true.
                // Sparse: matches_archetype is wide → test actual presence per row.
                match fetch {
                    (false, _) => true,
                    (true, Some(set_ptr)) => (*set_ptr).contains(entity_id) == $present,
                    (true, None) => !$present, // no sparse set yet → nobody has the component
                }
            }

            unsafe fn get_item<'w>(_f: Self::Fetch<'w>, _r: usize, _e: u32) -> Self::Item<'w> {}
            unsafe fn get_slice<'w>(_f: Self::Fetch<'w>, _l: usize) -> Self::Slice<'w> {}

            fn has_row_filter() -> bool {
                // Sparse needs the per-row presence test; table is archetype-level only.
                T::storage_type() == crate::component::StorageType::SparseSet
            }
        }
    };
}

// SAFETY: `&T`/`&mut T` read or write `T`'s column (or sparse set) at the row asked and nothing else,
// and declare it with the mutability `FetchComponent::IS_MUT` gives; one row's item is that row's slot.
unsafe impl<T0: FetchComponent> WorldQuery for T0
where
    T0::Component: crate::component::Component,
{
    type StaticType = T0::Component;
    type Fetch<'w> = T0::Fetch<'w>;
    type Item<'w> = T0::Item<'w>;
    type Slice<'w> = T0::Slice<'w>;

    unsafe fn fetch_raw<'w>(
        world: &'w World,
        arch: &Archetype,
        tick: u32,
    ) -> Option<Self::Fetch<'w>> {
        T0::fetch_raw(world, arch, tick)
    }
    fn check_aliasing(types: &mut Vec<(ComponentKey, bool)>) {
        declare_access(ComponentKey::of::<T0::Component>(), T0::IS_MUT, types);
    }
    fn matches_archetype(arch: &Archetype) -> bool {
        arch_matches::<T0::Component>(arch, true)
    }

    unsafe fn get_item<'w>(fetch: Self::Fetch<'w>, row: usize, entity_id: u32) -> Self::Item<'w> {
        T0::get_item(fetch, row, entity_id)
    }

    unsafe fn filter_row<'w>(
        fetch: Self::Fetch<'w>,
        _row: usize,
        entity_id: u32,
        _tick: u32,
    ) -> bool {
        // SparseSet bileşenleri için `matches_archetype` her arketipte `true` döndüğünden
        // satır-başı varlık kontrolü ŞART (yoksa get_item sparse set'i sınır-dışı indeksler).
        // Table depolamada `contains_entity` daima `true`.
        T0::contains_entity(fetch, entity_id)
    }

    unsafe fn get_slice<'w>(fetch: Self::Fetch<'w>, len: usize) -> Self::Slice<'w> {
        T0::get_slice(fetch, len)
    }
}

/// An optional component: `Option<&T>` / `Option<&mut T>` matches **every** entity the rest of
/// the query matches, and yields `Some` for the ones that carry `T` and `None` for the rest.
///
/// ```
/// # use gizmo_core::prelude::*;
/// # #[derive(Clone)] struct Health(u32);
/// # gizmo_core::impl_component!(Health);
/// # #[derive(Clone)] struct Shield(u32);
/// # gizmo_core::impl_component!(Shield);
/// let mut world = World::new();
/// world.spawn_bundle((Health(10),));
/// world.spawn_bundle((Health(10), Shield(5)));
/// let q = world.query::<(&Health, Option<&Shield>)>();
/// let shields: Vec<Option<u32>> = q.iter().map(|(_, s)| s.map(|s| s.0)).collect();
/// assert_eq!(shields.len(), 2);
/// assert!(shields.contains(&None) && shields.contains(&Some(5)));
/// ```
///
/// Without it, "the bonus if there is one" took two queries and a join by entity id, or a
/// `query::<&T>()` beside the query — which a scheduled system cannot do at all, since it holds
/// only its parameters. `gizmo-ui`'s interaction system is the first engine code that wanted it.
///
/// **The access is declared whether or not any entity has `T`**: a row that does is really read
/// (or written), so the scheduler must treat `Option<&mut T>` exactly as a `&mut T` writer —
/// and the aliasing check rejects `(&mut T, Option<&T>)` like `(&mut T, &T)`. Over `SparseSet`
/// storage the column is not contiguous per archetype, so chunk iteration refuses it (as it
/// refuses the sparse filters); over `Table` storage a chunk is the whole column or `None`.
// SAFETY: as `F`, declared the same, over the archetypes where `F` may be absent; `StaticType` is
// `Option<..>`, distinct from `F`'s because the predicate is.
unsafe impl<F: FetchComponent> WorldQuery for Option<F>
where
    F::Component: crate::component::Component,
{
    // Not `F::Component`: that key belongs to `&T`, whose archetype predicate is narrower, and
    // two queries sharing a cache key must share the predicate.
    type StaticType = Option<F::Component>;
    type Fetch<'w> = Option<F::Fetch<'w>>;
    type Item<'w> = Option<F::Item<'w>>;
    type Slice<'w> = Option<F::Slice<'w>>;

    unsafe fn fetch_raw<'w>(
        world: &'w World,
        arch: &Archetype,
        tick: u32,
    ) -> Option<Self::Fetch<'w>> {
        // Always admitted; the inner `None` is "this archetype has no such column".
        Some(F::fetch_raw(world, arch, tick))
    }
    fn check_aliasing(types: &mut Vec<(ComponentKey, bool)>) {
        declare_access(ComponentKey::of::<F::Component>(), F::IS_MUT, types);
    }
    fn matches_archetype(_arch: &Archetype) -> bool {
        true
    }
    unsafe fn get_item<'w>(fetch: Self::Fetch<'w>, row: usize, entity_id: u32) -> Self::Item<'w> {
        match fetch {
            // `contains_entity` is the per-row presence test a sparse set needs (a table column
            // that exists holds every row of its archetype, and answers `true`).
            Some(f) if F::contains_entity(f, entity_id) => Some(F::get_item(f, row, entity_id)),
            _ => None,
        }
    }
    unsafe fn filter_row<'w>(
        _fetch: Self::Fetch<'w>,
        _row: usize,
        _entity_id: u32,
        _tick: u32,
    ) -> bool {
        true
    }
    unsafe fn get_slice<'w>(fetch: Self::Fetch<'w>, len: usize) -> Self::Slice<'w> {
        fetch.map(|f| F::get_slice(f, len))
    }
    fn has_row_filter() -> bool {
        // A sparse column is per entity, not per archetype: there is no slice to hand out.
        <F::Component as crate::component::Component>::storage_type()
            == crate::component::StorageType::SparseSet
    }
}
// SAFETY: yields `Option<&T>` and declares a read.
unsafe impl<T: crate::component::Component> ReadOnlyQuery for Option<&T> {}

// SAFETY: `&T` yields shared access only and declares a read. `&mut T` (also a `FetchComponent`) is
// pointedly excluded: no `ReadOnlyQuery` impl exists for it.
unsafe impl<T: crate::component::Component> ReadOnlyQuery for &T {}

/// Query operand that switches the world's [`DefaultQueryFilters`] **off** for this query.
///
/// A system query is filtered by default — that is the whole point of the mechanism (see
/// [`DefaultQueryFilters`] for where it applies and where it deliberately does not). The system
/// that manages the filtered entities has to see them, and this is how it says so:
///
/// ```ignore
/// fn re_enable(mut q: Query<&mut Health, (With<Disabled>, IgnoreDefaultFilters)>) { /* … */ }
/// ```
///
/// It is in the **signature**, not in a comment or a builder call, so a reader of the system knows
/// its view differs from every other system's without leaving the line. It narrows nothing on its
/// own: `IgnoreDefaultFilters` alone widens the query and matches everything the operands allow.
///
/// All or nothing — it turns off *every* registered filter for this query, not one of them. See
/// [`DefaultQueryFilters`] for why.
pub struct IgnoreDefaultFilters(PhantomData<()>);

// SAFETY: yields nothing and declares nothing.
unsafe impl ReadOnlyQuery for IgnoreDefaultFilters {}
// SAFETY: touches nothing at all; it changes which archetypes a system's query is offered, through
// `ignores_default_filters`, not what any row reads.
unsafe impl WorldQuery for IgnoreDefaultFilters {
    type StaticType = IgnoreDefaultFilters;
    type Fetch<'w> = ();
    type Item<'w> = ();
    type Slice<'w> = ();

    unsafe fn fetch_raw<'w>(
        _world: &'w World,
        _arch: &Archetype,
        _tick: u32,
    ) -> Option<Self::Fetch<'w>> {
        Some(())
    }
    fn check_aliasing(_types: &mut Vec<(ComponentKey, bool)>) {}
    fn matches_archetype(_arch: &Archetype) -> bool {
        true
    }
    unsafe fn get_item<'w>(_f: Self::Fetch<'w>, _r: usize, _e: u32) -> Self::Item<'w> {}
    unsafe fn filter_row<'w>(_f: Self::Fetch<'w>, _r: usize, _e: u32, _t: u32) -> bool {
        true
    }
    unsafe fn get_slice<'w>(_f: Self::Fetch<'w>, _l: usize) -> Self::Slice<'w> {}
    /// **False.** It admits every archetype and every row, so chunk iteration can still serve a
    /// query carrying it — the operand changes which archetypes are *offered*, not which rows pass.
    fn has_row_filter() -> bool {
        false
    }
    fn ignores_default_filters() -> bool {
        true
    }
}

// `Entity` as a query term: `Query<(Entity, &Health)>` hands out each row's whole handle, generation
// included. It reads the archetype's own list of rows, so it takes no lock and declares no access:
// which entity a row holds is not a component, and nothing a parallel writer can be changing.
// SAFETY: yields an `Entity` by value.
unsafe impl ReadOnlyQuery for crate::entity::Entity {}
// SAFETY: reads the archetype's entity list, which is no component and which no system writes while
// a query borrows the world; `StaticType` is `Entity`, which no component is.
unsafe impl WorldQuery for crate::entity::Entity {
    type StaticType = crate::entity::Entity;
    type Fetch<'w> = *const crate::entity::Entity;
    type Item<'w> = crate::entity::Entity;
    type Slice<'w> = &'w [crate::entity::Entity];

    unsafe fn fetch_raw<'w>(
        _world: &'w World,
        arch: &Archetype,
        _tick: u32,
    ) -> Option<Self::Fetch<'w>> {
        Some(arch.entities().as_ptr())
    }
    fn check_aliasing(_types: &mut Vec<(ComponentKey, bool)>) {}
    fn matches_archetype(_arch: &Archetype) -> bool {
        true
    }
    unsafe fn get_item<'w>(fetch: Self::Fetch<'w>, row: usize, _e: u32) -> Self::Item<'w> {
        // SAFETY: the caller passes a live row of the archetype `fetch` came from.
        unsafe { *fetch.add(row) }
    }
    unsafe fn filter_row<'w>(_f: Self::Fetch<'w>, _r: usize, _e: u32, _t: u32) -> bool {
        true
    }
    unsafe fn get_slice<'w>(fetch: Self::Fetch<'w>, len: usize) -> Self::Slice<'w> {
        // SAFETY: `fetch` is the start of the archetype's row list and `len` its length.
        unsafe { std::slice::from_raw_parts(fetch, len) }
    }
}

/// How the query finds one row. The public `get` takes only an [`Entity`](crate::entity::Entity),
/// which is checked against the row and so never reaches whoever got a dead entity's id. The raw `u32`
/// is the query's own: [`Query::iter_combinations`] holds ids it scanned a moment ago, under a borrow
/// that keeps them true, and pays for no check.
pub(crate) trait RowKey: Copy {
    /// The slot to look in.
    fn slot(self) -> u32;
    /// Whether this key means the entity at `row` of `arch`, which is where its slot says it lives.
    fn means(self, arch: &Archetype, row: usize) -> bool;
}

impl RowKey for u32 {
    #[inline]
    fn slot(self) -> u32 {
        self
    }
    #[inline]
    fn means(self, _arch: &Archetype, _row: usize) -> bool {
        true
    }
}

impl RowKey for crate::entity::Entity {
    #[inline]
    fn slot(self) -> u32 {
        self.id()
    }
    #[inline]
    fn means(self, arch: &Archetype, row: usize) -> bool {
        arch.entities()[row] == self
    }
}

impl_tick_filter!(
    /// Filter matching only entities whose `T` changed since the system last ran
    /// (`deref_mut` on `&mut T` stamps the change tick). Use as a query operand.
    Changed,
    changed
);

impl_tick_filter!(
    /// Filter matching only entities to which `T` was added since the system last ran.
    Added,
    added
);

macro_rules! impl_query_tuple {
    ($($t:ident),*) => {
        // SAFETY: a tuple is read-only iff EVERY element is read-only, and this asks each.
        unsafe impl<$($t: ReadOnlyQuery),*> ReadOnlyQuery for ($($t,)*) {}
        impl<$($t: QueryData),*> QueryData for ($($t,)*) {}
        impl<$($t: QueryFilter),*> QueryFilter for ($($t,)*) {}
        // SAFETY: every method is its elements' in turn, and `check_aliasing` hands every element the
        // same list, so a component two elements reach is caught by `declare_access`.
        #[allow(non_snake_case, unused_variables, clippy::unused_unit)]
        unsafe impl<$($t: WorldQuery),*> WorldQuery for ($($t,)*) {
            type StaticType = ($($t::StaticType,)*);
            type Fetch<'w> = ($($t::Fetch<'w>,)*);
            type Item<'w> = ($($t::Item<'w>,)*);
            type Slice<'w> = ($($t::Slice<'w>,)*);

            unsafe fn fetch_raw<'w>(world: &'w World, arch: &Archetype, tick: u32) -> Option<Self::Fetch<'w>> {
                Some(($($t::fetch_raw(world, arch, tick)?,)*))
            }
            fn check_aliasing(types: &mut Vec<(ComponentKey, bool)>) {
                $($t::check_aliasing(types);)*
            }
            fn matches_archetype(arch: &Archetype) -> bool {
                $($t::matches_archetype(arch) &&)* true
            }
            unsafe fn get_item<'w>(fetch: Self::Fetch<'w>, row: usize, entity_id: u32) -> Self::Item<'w> {
                let ($($t,)*) = fetch;
                ($($t::get_item($t, row, entity_id),)*)
            }
            unsafe fn filter_row<'w>(fetch: Self::Fetch<'w>, row: usize, entity_id: u32, tick: u32) -> bool {
                let ($($t,)*) = fetch;
                $($t::filter_row($t, row, entity_id, tick) &&)* true
            }
            unsafe fn get_slice<'w>(fetch: Self::Fetch<'w>, len: usize) -> Self::Slice<'w> {
                let ($($t,)*) = fetch;
                ($($t::get_slice($t, len),)*)
            }
            fn has_row_filter() -> bool {
                $($t::has_row_filter() ||)* false
            }
            fn ignores_default_filters() -> bool {
                // OR, not AND: one operand asking to see everything is the whole query asking.
                // The hatch has to be reachable by adding a term, never by removing one.
                $($t::ignores_default_filters() ||)* false
            }
        }
    };
}

impl_query_tuple!();
impl_query_tuple!(T0, T1);
impl_query_tuple!(T0, T1, T2);
impl_query_tuple!(T0, T1, T2, T3);
impl_query_tuple!(T0, T1, T2, T3, T4);
impl_query_tuple!(T0, T1, T2, T3, T4, T5);
impl_query_tuple!(T0, T1, T2, T3, T4, T5, T6);
impl_query_tuple!(T0, T1, T2, T3, T4, T5, T6, T7);
impl_query_tuple!(T0, T1, T2, T3, T4, T5, T6, T7, T8);
impl_query_tuple!(T0, T1, T2, T3, T4, T5, T6, T7, T8, T9);
impl_query_tuple!(T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10);
impl_query_tuple!(T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11);

// =========================================================================
// ADVANCED QUERY FILTERS
// =========================================================================

impl_presence_filter!(
    /// Filter matching entities that HAVE `T` (without borrowing it). Use as a query operand.
    With,
    true
);

impl_presence_filter!(
    /// Filter matching entities that do NOT have `T`. Use as a query operand.
    Without,
    false
);

/// Filter matching a row accepted by **either** operand. Use as a query operand; like the other
/// filters it yields no data (`Item = ()`).
///
/// An archetype is visited when either operand matches it, but the decision is then repeated
/// per row: an operand may contribute only where its own `matches_archetype` held, and within
/// that, only where its `filter_row` accepts. So `Or<Changed<A>, Changed<B>>` yields the rows
/// where A *or* B actually changed — not every row of every archetype that holds A or B.
///
/// Because the real test is per row, `Or` always reports [`WorldQuery::has_row_filter`], and
/// therefore cannot be used with [`Query::iter_chunks`], which panics on such queries.
///
/// It propagates both operands' component access to [`WorldQuery::check_aliasing`], so a system
/// taking `Or<Changed<A>, Changed<B>>` is correctly recorded as reading both A and B and will
/// not be scheduled in parallel with a writer of either.
///
/// Binary only — nest for more operands: `Or<A, Or<B, C>>`.
pub struct Or<T1, T2>(PhantomData<(T1, T2)>);

// SAFETY: `Or` is itself a no-data filter; it's read-only when both operands are.
unsafe impl<T1: ReadOnlyQuery, T2: ReadOnlyQuery> ReadOnlyQuery for Or<T1, T2> {}
// SAFETY: forwards both operands' fetches, filters and access; it yields no data of its own.
unsafe impl<T1: WorldQuery, T2: WorldQuery> WorldQuery for Or<T1, T2> {
    type StaticType = Or<T1::StaticType, T2::StaticType>;
    // Each operand's fetch (or `None` when that operand doesn't apply to this archetype).
    // `Or` is a FILTER, so it carries no data — but it must keep the operand fetches so
    // it can evaluate their per-row `filter_row` (the part the old `()` Fetch dropped).
    type Fetch<'w> = (Option<T1::Fetch<'w>>, Option<T2::Fetch<'w>>);
    type Item<'w> = ();
    type Slice<'w> = ();

    unsafe fn fetch_raw<'w>(
        world: &'w World,
        arch: &Archetype,
        tick: u32,
    ) -> Option<Self::Fetch<'w>> {
        // Fetch each operand only where it applies; `matches_archetype` gates which
        // operand can contribute, and a `Some` fetch is the per-archetype proof of that.
        let f1 = if T1::matches_archetype(arch) {
            T1::fetch_raw(world, arch, tick)
        } else {
            None
        };
        let f2 = if T2::matches_archetype(arch) {
            T2::fetch_raw(world, arch, tick)
        } else {
            None
        };
        Some((f1, f2))
    }

    fn check_aliasing(types: &mut Vec<(ComponentKey, bool)>) {
        // Propagate operand access — otherwise `Or<Changed<A>, Changed<B>>` would declare
        // NOTHING and the scheduler could race a `Mut` writer (the round-1 bug class).
        T1::check_aliasing(types);
        T2::check_aliasing(types);
    }

    fn matches_archetype(arch: &Archetype) -> bool {
        T1::matches_archetype(arch) || T2::matches_archetype(arch)
    }

    unsafe fn filter_row<'w>(
        fetch: Self::Fetch<'w>,
        row: usize,
        entity_id: u32,
        tick: u32,
    ) -> bool {
        // A row passes `Or` if EITHER applicable operand accepts it. `matches_archetype`
        // alone is not enough: sparse `With` matches every archetype and Changed/Added do
        // their whole test here, so the per-row `filter_row` MUST be consulted.
        let a = fetch
            .0
            .is_some_and(|f| T1::filter_row(f, row, entity_id, tick));
        let b = fetch
            .1
            .is_some_and(|f| T2::filter_row(f, row, entity_id, tick));
        a || b
    }
    unsafe fn get_item<'w>(
        _fetch: Self::Fetch<'w>,
        _row: usize,
        _entity_id: u32,
    ) -> Self::Item<'w> {
    }
    unsafe fn get_slice<'w>(_fetch: Self::Fetch<'w>, _len: usize) -> Self::Slice<'w> {}

    fn has_row_filter() -> bool {
        true
    }

    /// Forwarded like `check_aliasing` and `has_row_filter`, and for a sharper reason: without it
    /// `Or<IgnoreDefaultFilters, With<X>>` compiles, reads as an opt-out, and is filtered anyway —
    /// no error, no panic, just a query quietly missing rows. Found by review 2026-08-24, before
    /// the feature shipped.
    fn ignores_default_filters() -> bool {
        T1::ignores_default_filters() || T2::ignores_default_filters()
    }
}

// `impl Query` access/iteration methods live in `access`; the unit tests in `tests`.
mod access;

#[cfg(test)]
mod tests;
