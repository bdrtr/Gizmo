//! Frame-delayed, double-buffered event queues: [`Events<T>`] plus the [`EventReader`] and
//! [`EventWriter`] system parameters.
//!
//! One queue per event type, held as a world resource. Sends land in a write buffer; reads
//! come from the buffer that was the write buffer *last* frame. An event is therefore never
//! visible during the frame that produced it, and it is discarded by the second
//! [`Events::update`] after it was sent — a one-frame readable window, no more.
//!
//! Reading is non-destructive and there is no per-reader cursor: every reader of a type sees
//! the same whole batch, in send order, however many times it looks. The flip side is that a
//! system which does not run on a given frame misses that frame's events permanently instead
//! of catching up later.
//!
//! **Who rotates them:** a queue registered with [`World::init_events`] (which `add_event` on an
//! app or a plugin calls) is rotated by [`World::update_events`], and every frame driver calls that
//! once a frame, first thing — `gizmo_app::frame::run_fixed_and_update`, which the windowed app,
//! the headless app and `HeadlessFrames` all go through. A queue merely inserted as a resource is
//! rotated by nobody: it never becomes readable, while its write buffer grows without bound.

use crate::system::{AccessInfo, Res, ResMut, SystemParam, SystemParamFetchError};
use crate::world::World;

/// Gizmo ECS Event System — double-buffered event queue.
///
/// When `update()` is called each frame, the previous frame's events are discarded and the
/// current frame's events are moved into the "previous" position. Thanks to this:
/// - Writers (`send`) always write to the `current` buffer.
/// - Readers (`iter`) always read from the `previous` buffer (non-destructive).
/// - More than one system can read the same events independently.
///
/// # Usage
/// ```
/// use gizmo_core::prelude::*;
/// struct CollisionEvent(u32);
///
/// // Registration: `app.add_event::<CollisionEvent>()` on an app or a plugin does this, and the
/// // app's frame rotates it. On a world alone, the frame is yours:
/// let mut world = World::new();
/// world.init_events::<CollisionEvent>();
///
/// // Sending an event (from any system):
/// world.get_resource_mut::<Events<CollisionEvent>>().unwrap().send(CollisionEvent(7));
///
/// // Not readable yet in the frame it was sent:
/// assert_eq!(world.get_resource::<Events<CollisionEvent>>().unwrap().len(), 0);
///
/// // The frame's rotation — every queue the world knows, once:
/// world.update_events();
///
/// // Reading events (any system, non-destructive — every reader sees the same batch):
/// let events = world.get_resource::<Events<CollisionEvent>>().unwrap();
/// assert_eq!(events.iter().map(|e| e.0).collect::<Vec<_>>(), vec![7]);
/// assert_eq!(events.iter().count(), 1);
/// ```
pub struct Events<T> {
    /// The events written in this frame.
    current: Vec<T>,
    /// The readable events left over from the previous frame.
    previous: Vec<T>,
}

impl<T> Events<T> {
    /// Creates a queue with both buffers empty and nothing pre-allocated.
    ///
    /// A brand-new queue reads as empty even right after a burst of [`send`](Self::send):
    /// reads come from the *previous* buffer, so the first events become visible only after
    /// the first [`update`](Self::update). `T` needs no bounds here — only storing the queue
    /// as a world resource requires `T: Send + Sync + 'static`.
    pub fn new() -> Self {
        Self {
            current: Vec::new(),
            previous: Vec::new(),
        }
    }

    /// Sends a new event (writes into the current frame's buffer).
    #[inline]
    pub fn send(&mut self, event: T) {
        self.current.push(event);
    }

    /// Backward compatibility — same as `send()`.
    #[inline]
    pub fn push(&mut self, event: T) {
        self.send(event);
    }

    /// End of frame: clears the previous frame's events, moves the current frame into the
    /// previous position.
    ///
    /// This method must be called **once** a frame — [`World::update_events`] does it for every
    /// registered queue, and the app's frame calls that. Calling it a second time in one frame
    /// throws away the batch no reader has seen yet.
    pub fn update(&mut self) {
        self.previous.clear();
        std::mem::swap(&mut self.current, &mut self.previous);
    }

    /// Non-destructive iterator for reading the previous frame's events.
    /// More than one system can read the same events independently.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.previous.iter()
    }

    /// The readable batch (the previous frame's events), mutably — what [`EventMutator`] hands
    /// out. Readers that run after see the changed values; nothing is added or removed.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.previous.iter_mut()
    }

    /// The number of events in the previous frame.
    #[inline]
    pub fn len(&self) -> usize {
        self.previous.len()
    }

    /// Are there any events in the previous frame?
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.previous.is_empty()
    }

    /// Clears all events (both current and previous).
    pub fn clear(&mut self) {
        self.current.clear();
        self.previous.clear();
    }

    /// Destructive iterator for consuming the events.
    /// **Caution:** This method consumes all the events (the previous frame). If there is more
    /// than one reader, the other readers miss the events. Prefer `iter()` when possible.
    pub fn drain(&mut self) -> std::vec::IntoIter<T> {
        // `mem::take`, not `drain(..).collect()`: same result, one fewer allocation, and
        // clippy's `drain_collect` (1.98) rejects the latter.
        std::mem::take(&mut self.previous).into_iter()
    }
}

impl<T> Default for Events<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// What the world keeps for one registered event queue: its type, and the two things done to every
/// queue without knowing its `T` — emptying it ([`World::clear_entities`]) and rotating it
/// ([`World::update_events`]).
#[derive(Clone, Copy)]
pub(crate) struct EventQueueFns {
    pub(crate) id: std::any::TypeId,
    pub(crate) clear: fn(&World),
    pub(crate) update: fn(&World),
}

impl World {
    /// Makes `T` an event queue of this world: inserts an empty [`Events<T>`] unless one is there,
    /// and records the type, so that [`World::update_events`] rotates the queue and
    /// [`World::clear_entities`] empties it. Returns `true` when `T` was not an event queue of this
    /// world before.
    ///
    /// **Why the record matters:** an event that names an entity — `CollisionEvent`,
    /// `TriggerEvent`, `HitEvent` — outlives it in the queue, and `clear_entities` hands every
    /// handle it destroys back bit-identical to an unrelated entity. A queue it left full would
    /// deliver the old scene's events about the new scene's entities. The resource map cannot say
    /// which of its entries are queues; this is how the world knows. A queue inserted with
    /// `insert_resource` instead is not recorded, and is not emptied.
    ///
    /// Calling this again for the same `T` — two plugins that both need one event type — keeps the
    /// queue and the events in it, and it is still rotated once a frame.
    pub fn init_events<T: Send + Sync + 'static>(&mut self) -> bool {
        if self.get_resource::<Events<T>>().is_none() {
            self.insert_resource(Events::<T>::new());
        }
        let id = std::any::TypeId::of::<Events<T>>();
        if self.event_queues.iter().any(|queue| queue.id == id) {
            return false;
        }
        self.event_queues.push(EventQueueFns {
            id,
            clear: |world| {
                if let Some(mut queue) = world.get_resource_mut::<Events<T>>() {
                    queue.clear();
                }
            },
            update: |world| {
                if let Some(mut queue) = world.get_resource_mut::<Events<T>>() {
                    queue.update();
                }
            },
        });
        true
    }

    /// How many event queues are registered ([`init_events`](Self::init_events)).
    pub fn event_queue_count(&self) -> usize {
        self.event_queues.len()
    }

    /// The frame's rotation of every event queue registered with [`init_events`](Self::init_events):
    /// what was sent last frame becomes readable, what was readable goes. **Once a frame, by the
    /// frame's driver** — `gizmo_app::frame::run_fixed_and_update` calls it first thing, so a game
    /// on any runtime gets it and none gets it twice.
    ///
    /// It used to be the windowed app's alone (`App::add_event` kept the rotations), so an event
    /// type a plugin registered was never rotated, and nothing rotated anything under the headless
    /// app or `HeadlessFrames` — a game's `--test` read no events at all — while the editor's play
    /// loop rotated the physics queues itself, a second time for a game that had also asked for
    /// them (`kurye`, 2026-11-17).
    pub fn update_events(&mut self) {
        for index in 0..self.event_queues.len() {
            let update = self.event_queues[index].update;
            update(self);
        }
    }
}

// ==============================================================
// EventReader
// ==============================================================

/// System parameter for reading events of type `T` — a shared borrow of the world's
/// [`Events<T>`] resource, held for the duration of the system body.
///
/// Reading is non-destructive and there is no per-reader cursor: every reader of the same
/// `T` sees exactly the previous frame's batch, in send order, however many times it looks.
/// Because it declares a resource *read*, several reader systems may run in the same batch.
/// The flip side of having no cursor is that a system which does not run on a given frame
/// misses that frame's events permanently.
///
/// Only events already rotated into the readable buffer by [`Events::update`] are visible;
/// anything sent during the current frame is not. If nobody ever calls `update`, readers
/// see nothing at all while the send buffer grows without bound.
///
/// Fetching the parameter fails — which panics the system — when no `Events<T>` resource was
/// inserted into the world, or when the same system's parameter list also asks for an
/// [`EventWriter<T>`] of the same `T`: the two borrows exclude each other, and whichever is
/// fetched second is the one that fails.
pub struct EventReader<'w, T: 'static> {
    events: Res<'w, Events<T>>,
}

impl<'w, T: 'static> EventReader<'w, T> {
    /// Returns an iterator for reading the events (the previous frame's events).
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.events.iter()
    }

    /// Number of events in the readable batch (the previous frame's).
    ///
    /// Does not count anything sent during this frame — those sit in the write buffer until
    /// the next [`Events::update`]. Stable for the whole system body, since reading consumes
    /// nothing.
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// `true` when this frame's readable batch is empty.
    ///
    /// Not "no events exist": events written during the current frame land in the *write*
    /// batch and are invisible until the swap, so a reader can see `true` immediately after
    /// another system sent one.
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

// SAFETY: it is a `Res<Events<T>>` and declares exactly that.
unsafe impl<T: 'static> SystemParam for EventReader<'static, T> {
    type Item<'w> = EventReader<'w, T>;
    type State = ();
    fn fetch<'w>(
        world: &'w World,
        _dt: f32,
        _state: &'w mut (),
    ) -> Result<Self::Item<'w>, SystemParamFetchError> {
        let events = Res::<Events<T>>::fetch_stateless(world, _dt)?;
        Ok(EventReader { events })
    }
    fn get_access_info(info: &mut AccessInfo) {
        Res::<'static, Events<T>>::get_access_info(info);
    }
}

// ==============================================================
// EventWriter
// ==============================================================

/// System parameter for sending events of type `T` — an exclusive borrow of the world's
/// [`Events<T>`] resource, held for the duration of the system body.
///
/// Sends land in the write buffer and are invisible to readers until [`Events::update`]
/// rotates the buffers, so an event is never observed in the frame that produced it.
/// Events are appended, so readers see them in the order they were sent.
///
/// Declaring one is a resource *write*, so the scheduler will not put this system in the
/// same batch as any other system taking an `EventReader<T>` or `EventWriter<T>`; the
/// exclusion is per event type — writers of different `T` do not conflict. Asking
/// for `EventWriter<T>` twice — or for a writer and a reader of the same `T` — in one
/// parameter list makes the second fetch fail and panics the system.
///
/// Fetching also fails, and panics, when no `Events<T>` resource was inserted.
pub struct EventWriter<'w, T: 'static> {
    events: ResMut<'w, Events<T>>,
}

impl<'w, T: 'static> EventWriter<'w, T> {
    /// Fires a new event (writes into the current frame's buffer).
    pub fn send(&mut self, event: T) {
        self.events.send(event);
    }

    /// Fires more than one event.
    pub fn send_batch(&mut self, events: impl IntoIterator<Item = T>) {
        for event in events {
            self.events.send(event);
        }
    }
}

// SAFETY: it is a `ResMut<Events<T>>` and declares exactly that.
unsafe impl<T: 'static> SystemParam for EventWriter<'static, T> {
    type Item<'w> = EventWriter<'w, T>;
    type State = ();
    fn fetch<'w>(
        world: &'w World,
        _dt: f32,
        _state: &'w mut (),
    ) -> Result<Self::Item<'w>, SystemParamFetchError> {
        let events = ResMut::<Events<T>>::fetch_stateless(world, _dt)?;
        Ok(EventWriter { events })
    }
    fn get_access_info(info: &mut AccessInfo) {
        ResMut::<'static, Events<T>>::get_access_info(info);
    }
}

// ==============================================================
// EventMutator
// ==============================================================

/// System parameter for **changing** the readable events of type `T` in place — clamping a
/// damage number, tagging a collision, cancelling by marking — before the readers that run after
/// it see them.
///
/// It touches the same batch an [`EventReader<T>`] reads (the previous frame's), and declares a
/// resource *write* of [`Events<T>`], so the scheduler keeps it out of any batch holding a reader
/// or writer of the same `T`. Which side of it a reader lands on is ordering: put the mutator
/// before its readers with `.chain()` or `label` / `after`.
///
/// Fetching fails, and panics the system, when no `Events<T>` resource was inserted, or when the
/// same parameter list also asks for a reader, writer or mutator of the same `T`.
pub struct EventMutator<'w, T: 'static> {
    events: ResMut<'w, Events<T>>,
}

impl<'w, T: 'static> EventMutator<'w, T> {
    /// The readable events, mutably, in the order they were sent.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.events.iter_mut()
    }

    /// The readable events, shared.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.events.iter()
    }

    /// Number of readable events.
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// `true` when there is nothing to change.
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

// SAFETY: it is a `ResMut<Events<T>>` and declares exactly that.
unsafe impl<T: 'static> SystemParam for EventMutator<'static, T> {
    type Item<'w> = EventMutator<'w, T>;
    type State = ();
    fn fetch<'w>(
        world: &'w World,
        _dt: f32,
        _state: &'w mut (),
    ) -> Result<Self::Item<'w>, SystemParamFetchError> {
        let events = ResMut::<Events<T>>::fetch_stateless(world, _dt)?;
        Ok(EventMutator { events })
    }
    fn get_access_info(info: &mut AccessInfo) {
        ResMut::<'static, Events<T>>::get_access_info(info);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mutator changes the readable batch in place, and a reader ordered after it sees the
    /// change — the damage clamp this exists for. Its access is a write, so it never shares a
    /// batch with that reader.
    #[test]
    fn a_mutator_changes_what_later_readers_see() {
        use crate::system::{IntoSystemChain, Schedule};
        use std::sync::{Arc, Mutex};
        #[derive(Debug, PartialEq)]
        struct Damage(u32);

        let mut world = World::new();
        let mut events = Events::new();
        events.send(Damage(40));
        events.send(Damage(250));
        events.update();
        world.insert_resource(events);

        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let mut schedule = Schedule::new();
        schedule.add_chain(
            (
                |mut hits: EventMutator<Damage>| {
                    for hit in hits.iter_mut() {
                        hit.0 = hit.0.min(100);
                    }
                },
                move |hits: EventReader<Damage>| {
                    s.lock().unwrap().extend(hits.iter().map(|h| h.0));
                },
            )
                .chain(),
        );
        schedule.run(&mut world, 0.016);
        assert_eq!(
            *seen.lock().unwrap(),
            [40, 100],
            "clamped in place, order kept"
        );
        assert_eq!(
            schedule.legacy_batches.len(),
            2,
            "a writer and a reader of one type never share a batch"
        );
    }

    #[test]
    fn test_send_and_iter() {
        let mut events = Events::new();
        events.send(1);
        events.send(2);
        events.send(3);

        // Henüz update() çağrılmadı — iter() önceki frame (boş)
        assert!(events.iter().next().is_none());
        assert!(events.is_empty());

        // Frame ilerlet
        events.update();

        // Artık eventler okunabilir
        let collected: Vec<&i32> = events.iter().collect();
        assert_eq!(collected, vec![&1, &2, &3]);
        assert_eq!(events.len(), 3);
    }

    #[test]
    fn test_non_destructive_iter() {
        let mut events = Events::new();
        events.send(42);
        events.update();

        // İlk okuma
        assert_eq!(events.iter().next(), Some(&42));
        // İkinci okuma — hâlâ erişilebilir
        assert_eq!(events.iter().next(), Some(&42));
    }

    #[test]
    fn test_double_buffer_isolation() {
        let mut events = Events::new();

        // Frame 1: event gönder
        events.send(1);
        events.update();

        // Frame 2: yeni event gönder + eski eventleri oku
        events.send(2);
        let frame1_events: Vec<&i32> = events.iter().collect();
        assert_eq!(frame1_events, vec![&1]); // Sadece önceki frame

        events.update();

        // Frame 3: frame 2'nin eventleri okunabilir, frame 1'inkiler gitmiş
        let frame2_events: Vec<&i32> = events.iter().collect();
        assert_eq!(frame2_events, vec![&2]);
    }

    #[test]
    fn test_update_clears_previous() {
        let mut events = Events::new();
        events.send(1);
        events.update();
        assert_eq!(events.len(), 1);

        // Yeni frame — eski event temizlenmeli
        events.update();
        assert!(events.is_empty());
        assert_eq!(events.len(), 0);
    }

    #[test]
    fn test_push_backward_compat() {
        let mut events = Events::new();
        events.push(99); // Eski API
        events.update();
        assert_eq!(events.iter().next(), Some(&99));
    }

    #[test]
    fn test_clear() {
        let mut events = Events::new();
        events.send(1);
        events.update();
        events.send(2);

        events.clear();
        assert!(events.is_empty());

        events.update();
        assert!(events.is_empty());
    }

    #[test]
    fn test_drain_consumes() {
        let mut events = Events::new();
        events.send(10);
        events.send(20);
        events.update();

        let drained: Vec<i32> = events.drain().collect();
        assert_eq!(drained, vec![10, 20]);

        // drain sonrası boş
        assert!(events.is_empty());
    }

    #[test]
    fn test_no_static_bound() {
        // 'static bound kaldırıldığını doğrula — kısa ömürlü tipler de çalışır
        struct Ephemeral<'a>(&'a str);
        let mut events = Events::new();
        let msg = String::from("test");
        events.send(Ephemeral(&msg));
        events.update();
        assert_eq!(events.iter().next().unwrap().0, "test");
    }

    /// An event naming an entity.
    struct Hit(crate::Entity);

    /// **A queue the world knows about is emptied by `clear_entities`.** The handle in the queue
    /// comes back bit-identical on the next spawn — that is what `clear_entities` does to
    /// generations — so a queue left full delivers the old scene's event about the new scene's
    /// entity. Both the readable batch and the one still pending go.
    #[test]
    fn a_registered_queue_is_emptied_by_clear_entities() {
        let mut world = World::new();
        assert!(world.init_events::<Hit>(), "a new event type");
        let victim = world.spawn();
        world
            .get_resource_mut::<Events<Hit>>()
            .unwrap()
            .send(Hit(victim));
        world.get_resource_mut::<Events<Hit>>().unwrap().update();
        world
            .get_resource_mut::<Events<Hit>>()
            .unwrap()
            .send(Hit(victim));
        assert_eq!(world.get_resource::<Events<Hit>>().unwrap().len(), 1);

        world.clear_entities();
        let stranger = world.spawn();
        assert_eq!(
            stranger, victim,
            "sanity: the handle is handed back bit for bit"
        );
        assert!(
            world.get_resource::<Events<Hit>>().unwrap().is_empty(),
            "the readable hit survived the clear"
        );
        world.get_resource_mut::<Events<Hit>>().unwrap().update();
        let delivered: Vec<_> = world
            .get_resource::<Events<Hit>>()
            .unwrap()
            .iter()
            .map(|h| h.0)
            .collect();
        assert!(
            delivered.is_empty(),
            "the pending hit about the old entity reached the new one: {delivered:?}"
        );
    }

    /// Registering a type again keeps its queue and the events in it, and says it was known.
    #[test]
    fn registering_an_event_type_twice_keeps_its_queue() {
        let mut world = World::new();
        assert!(world.init_events::<Hit>());
        let e = world.spawn();
        world
            .get_resource_mut::<Events<Hit>>()
            .unwrap()
            .send(Hit(e));
        assert!(
            !world.init_events::<Hit>(),
            "the second registration of one type"
        );
        world.get_resource_mut::<Events<Hit>>().unwrap().update();
        assert_eq!(
            world.get_resource::<Events<Hit>>().unwrap().len(),
            1,
            "the second registration replaced the queue"
        );
        assert_eq!(world.event_queues.len(), 1);
    }

    /// **`update_events` rotates every registered queue once**, a type registered twice included:
    /// an event sent this frame is readable after one rotation and gone after the next.
    #[test]
    fn update_events_rotates_each_registered_queue_once() {
        struct Other(u8);
        let mut world = World::new();
        world.init_events::<Hit>();
        world.init_events::<Other>();
        world.init_events::<Hit>();
        let e = world.spawn();
        world
            .get_resource_mut::<Events<Hit>>()
            .unwrap()
            .send(Hit(e));
        world
            .get_resource_mut::<Events<Other>>()
            .unwrap()
            .send(Other(3));
        world.update_events();
        assert_eq!(
            world.get_resource::<Events<Hit>>().unwrap().len(),
            1,
            "a twice-registered queue rotated twice"
        );
        assert_eq!(
            world
                .get_resource::<Events<Other>>()
                .unwrap()
                .iter()
                .next()
                .map(|o| o.0),
            Some(3)
        );
        world.update_events();
        assert!(world.get_resource::<Events<Hit>>().unwrap().is_empty());
        assert!(world.get_resource::<Events<Other>>().unwrap().is_empty());
    }
}
