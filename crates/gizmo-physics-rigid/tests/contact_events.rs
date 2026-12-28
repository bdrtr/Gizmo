//! A solid contact's events: `Started` when it begins and `Ended` when it ends, and `Persisting` on
//! every substep in between only when the world asks for it (`persisting_contact_events`).

use gizmo_math::Vec3;
use gizmo_physics_core::{BodyHandle, Collider, CollisionEventType, Transform};
use gizmo_physics_rigid::{PhysicsWorld, RigidBody, Velocity};

fn box_over_ground(persisting: bool) -> PhysicsWorld {
    let mut w = PhysicsWorld::new();
    w.persisting_contact_events = persisting;
    w.add_body(
        BodyHandle::from_id(1),
        RigidBody::new_static(),
        Transform::new(Vec3::new(0.0, -0.5, 0.0)),
        Velocity::default(),
        Collider::box_collider(Vec3::new(5.0, 0.5, 5.0)),
    );
    let mut rb = RigidBody::new(1.0, true);
    let col = Collider::box_collider(Vec3::splat(0.25));
    rb.update_inertia_from_collider(&col);
    w.add_body(
        BodyHandle::from_id(2),
        rb,
        Transform::new(Vec3::new(0.0, 0.26, 0.0)),
        Velocity::default(),
        col,
    );
    w
}

/// A box dropped onto the ground from just above it, left to rest for half a second at 240 Hz, then
/// lifted away: every event the pair gave, in order.
fn drop_rest_lift(persisting: bool) -> Vec<CollisionEventType> {
    let mut w = box_over_ground(persisting);
    let mut events = Vec::new();
    for frame in 0..60 {
        if frame == 30 {
            w.rigid_bodies[1].wake_up();
            w.transforms[1].position.y = 3.0;
        }
        w.step(1.0 / 60.0).expect("step");
        events.extend(w.collision_events().iter().map(|e| e.event_type));
    }
    events
}

#[test]
fn a_resting_contact_reports_its_start_and_its_end_and_nothing_between() {
    let events = drop_rest_lift(false);
    assert_eq!(
        events,
        [CollisionEventType::Started, CollisionEventType::Ended],
        "{events:?}"
    );
}

/// With `persisting_contact_events` on, the same contact reports `Persisting` on every substep it
/// lasts awake, as it always did before the flag.
#[test]
fn asked_for_a_contact_going_on_reports_it_every_substep() {
    let events = drop_rest_lift(true);
    assert_eq!(events.first(), Some(&CollisionEventType::Started));
    assert_eq!(events.last(), Some(&CollisionEventType::Ended));
    // Until the box sleeps, a quarter of a second in: a dormant pair is not tested, and says nothing.
    let going_on = events
        .iter()
        .filter(|e| **e == CollisionEventType::Persisting)
        .count();
    assert!(
        going_on >= 40,
        "a contact of about a quarter of a second awake at 240 Hz: {going_on} Persisting events"
    );
    assert!(
        events[1..events.len() - 1]
            .iter()
            .all(|e| *e == CollisionEventType::Persisting),
        "{events:?}"
    );
}

#[test]
fn moving_static_ground_between_steps_ends_a_sleeping_contact_once() {
    let mut world = box_over_ground(false);
    let dt = world.substep_dt();
    for _ in 0..60 {
        world.step(4.0 * dt).unwrap();
    }
    assert!(world.rigid_bodies[1].is_sleeping);
    assert!(world.collision_events().is_empty());

    // Neither body is awake. The first substep must still refresh the tree
    // and reconcile the cache after an external edit to a static transform.
    world.transforms[0].position.y -= 10.0;
    world.step(4.0 * dt).unwrap();
    assert_eq!(world.collision_events().len(), 1);
    assert_eq!(
        world.collision_events()[0].event_type,
        CollisionEventType::Ended
    );
    world.step(4.0 * dt).unwrap();
    assert!(world.collision_events().is_empty());
}

#[test]
fn persisting_events_keep_each_substeps_solved_points() {
    let touching = || {
        let mut world = box_over_ground(true);
        world.transforms[1].position.y = 0.245;
        world
    };
    let mut frame = touching();
    let mut single = touching();
    let dt = frame.substep_dt();
    for _ in 0..2 {
        frame.step(4.0 * dt).unwrap();
        assert_eq!(frame.collision_events().len(), 4);
        for event in frame.collision_events() {
            single.step(dt).unwrap();
            let [expected] = single.collision_events() else {
                panic!("expected one contact per substep");
            };
            assert_eq!(event.event_type, expected.event_type);
            assert_eq!(event.entity_a, expected.entity_a);
            assert_eq!(event.entity_b, expected.entity_b);
            assert!(event
                .contact_points
                .iter()
                .eq(expected.contact_points.iter()));
        }
    }
}

#[test]
fn start_only_event_tracks_later_solves_until_the_frame_ends() {
    let mut starts = box_over_ground(false);
    let mut all = box_over_ground(true);
    for world in [&mut starts, &mut all] {
        world.transforms[1].position.y = 0.245;
        world.step(4.0 * world.substep_dt()).unwrap();
    }
    let [start] = starts.collision_events() else {
        panic!("expected one start across the four substeps");
    };
    assert_eq!(start.event_type, CollisionEventType::Started);
    let events = all.collision_events();
    assert_eq!(events.len(), 4);
    let last = &events[3].contact_points;
    assert!(!events[0].contact_points.iter().eq(last.iter()));
    assert!(start.contact_points.iter().eq(last.iter()));
    starts.step(starts.substep_dt()).unwrap();
    assert!(starts.collision_events().is_empty());
}

#[test]
fn interleaved_islands_fill_their_own_events_in_pair_order() {
    let mut world = box_over_ground(true);
    world.transforms[1].position.y = 0.25;
    // The first island contains (1,2) and (2,4). The other island's
    // ground contact (1,3) comes between them in the event stream.
    for (id, x, y) in [(3, 2.0, 0.25), (4, 0.0, 0.75)] {
        let collider = Collider::box_collider(Vec3::splat(0.25));
        let mut body = RigidBody::new(1.0, true);
        body.update_inertia_from_collider(&collider);
        world.add_body(
            BodyHandle::from_id(id),
            body,
            Transform::new(Vec3::new(x, y, 0.0)),
            Velocity::default(),
            collider,
        );
    }
    world.step(2.0 * world.substep_dt()).unwrap();
    let events = world.collision_events();
    assert_eq!(events.len(), 6);
    for (step, batch) in events.as_chunks::<3>().0.iter().enumerate() {
        let kind = if step == 0 {
            CollisionEventType::Started
        } else {
            CollisionEventType::Persisting
        };
        for (event, (a, b, x, y)) in
            batch
                .iter()
                .zip([(1, 2, 0.0, 0.0), (1, 3, 2.0, 0.0), (2, 4, 0.0, 0.5)])
        {
            assert_eq!((event.entity_a.id(), event.entity_b.id()), (a, b));
            assert_eq!(event.event_type, kind);
            let points = &event.contact_points;
            assert!(points.iter().any(|p| p.normal_impulse > 0.0));
            assert!(points
                .iter()
                .all(|p| (p.point.x - x).abs() < 0.3 && (p.point.y - y).abs() < 0.01));
        }
    }
}

fn add_touching_box(world: &mut PhysicsWorld, id: u32, x: f32) {
    let collider = Collider::box_collider(Vec3::splat(0.25));
    let mut body = RigidBody::new(1.0, true);
    body.update_inertia_from_collider(&collider);
    world.add_body(
        BodyHandle::from_id(id),
        body,
        Transform::new(Vec3::new(x, 0.245, 0.0)),
        Velocity::default(),
        collider,
    );
}

#[test]
fn a_new_start_keeps_its_points_beside_an_unreported_contact() {
    let run = |persisting| {
        let mut world = box_over_ground(persisting);
        world.transforms[1].position.y = 0.245;
        let dt = world.substep_dt();
        world.step(dt).unwrap();
        add_touching_box(&mut world, 3, 2.0);
        world.step(4.0 * dt).unwrap();
        world
    };
    let starts = run(false);
    let all = run(true);
    let [start] = starts.collision_events() else {
        panic!("only the second box should start touching");
    };
    assert_eq!(start.event_type, CollisionEventType::Started);
    assert_eq!(start.entity_b.id(), 3);
    let last = all.collision_events().last().unwrap();
    assert_eq!(last.entity_b, start.entity_b);
    assert!(!start.contact_points.is_empty());
    assert!(start.contact_points.iter().eq(last.contact_points.iter()));
}

#[test]
fn event_order_can_differ_from_cache_slot_order() {
    let mut world = box_over_ground(true);
    world.transforms[1].position.y = 3.0;
    add_touching_box(&mut world, 3, 2.0);
    // Pair (1,3) owns the first slot before (1,2) starts touching.
    let dt = world.substep_dt();
    world.step(dt).unwrap();
    assert_eq!(world.collision_events().len(), 1);
    assert_eq!(world.collision_events()[0].entity_b.id(), 3);
    world.transforms[1].position.y = 0.245;
    world.step(2.0 * dt).unwrap();
    assert_eq!(world.collision_events().len(), 4);
    for batch in world.collision_events().as_chunks::<2>().0 {
        for (event, (id, x)) in batch.iter().zip([(2, 0.0), (3, 2.0)]) {
            assert_eq!(event.entity_b.id(), id);
            assert!(!event.contact_points.is_empty());
            assert!(event
                .contact_points
                .iter()
                .all(|p| (p.point.x - x).abs() < 0.3));
        }
    }
}

#[test]
fn sparse_cache_slots_keep_solved_points_off_ended_events() {
    let mut world = box_over_ground(true);
    world.transforms[1].position.y = 0.245;
    add_touching_box(&mut world, 3, 2.0);
    add_touching_box(&mut world, 4, -2.0);
    let dt = world.substep_dt();
    world.step(dt).unwrap();
    assert_eq!(world.collision_events().len(), 3);

    // Only slot 2 remains active. The two ended pairs still have events.
    world.transforms[1].position.y = 3.0;
    world.transforms[2].position.y = 3.0;
    world.step(dt).unwrap();
    let events = world.collision_events();
    assert_eq!(events.len(), 3);
    assert_eq!(events[0].entity_b.id(), 4);
    assert_eq!(events[0].event_type, CollisionEventType::Persisting);
    assert!(!events[0].contact_points.is_empty());
    for event in &events[1..] {
        assert_eq!(event.event_type, CollisionEventType::Ended);
        assert!(event.contact_points.is_empty());
    }
}

#[test]
fn fracture_thresholds_follow_contacts_through_support_ordering() {
    // Row order is floor, top, middle. Pair order puts the top contact
    // first, while support ordering solves the floor contact first.
    // Expected entries are (fractured body ID, collision event index).
    for (floor, top, middle, expected) in [
        (None, None, None, vec![]),
        (Some(0.0), None, Some(f32::MAX), vec![(3, 1)]),
        (None, Some(0.0), None, vec![(1, 0)]),
        (None, Some(0.0), Some(0.0), vec![(2, 1), (1, 0), (2, 0)]),
    ] {
        let mut world = PhysicsWorld::new();
        for (id, y, threshold) in [(3, -0.25, floor), (1, 0.745, top), (2, 0.245, middle)] {
            let collider = Collider::box_collider(Vec3::splat(0.25));
            let mut body = if id == 3 {
                RigidBody::new_static()
            } else {
                RigidBody::new(1.0, true)
            };
            body.update_inertia_from_collider(&collider);
            body.fracture_threshold = threshold;
            world.add_body(
                BodyHandle::from_id(id),
                body,
                Transform::new(Vec3::Y * y),
                Velocity::default(),
                collider,
            );
        }
        world.step(world.substep_dt()).unwrap();
        let events = world.collision_events();
        assert_eq!(events.len(), 2);
        assert_eq!(world.fracture_events.len(), expected.len());
        for (fracture, (id, index)) in world.fracture_events.iter().zip(expected) {
            assert_eq!(fracture.entity.id(), id);
            let strongest = events[index]
                .contact_points
                .iter()
                .max_by(|a, b| a.normal_impulse.total_cmp(&b.normal_impulse))
                .unwrap();
            assert_eq!(fracture.impact_point, strongest.point);
            assert_eq!(fracture.impact_force, strongest.normal_impulse);
        }
    }
}
