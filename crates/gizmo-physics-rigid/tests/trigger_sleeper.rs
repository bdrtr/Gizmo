//! A trigger and the body that falls asleep in it.
//!
//! `PhysicsWorld::trigger_events` reports `Persisting` for as long as an overlap lasts. The
//! narrow phase is what reported it, and two bodies at rest are not looked at — so a crate asleep
//! on a pressure plate went unreported from the step it slept, with no `Ended` either. A game
//! holding a gate open "while the plate reports something on it" saw the plate let go
//! (Kazma, 2026-12-23: the boulder pushed onto the plate slept there and the gate came down).

use gizmo_core::{Entity, World};
use gizmo_math::Vec3;
use gizmo_physics_core::{BodyHandle, Collider, CollisionEventType, Transform};
use gizmo_physics_rigid::components::{RigidBody, Velocity};
use gizmo_physics_rigid::system::physics_step_system;
use gizmo_physics_rigid::world::PhysicsWorld;

const STEP: f32 = 1.0 / 60.0;

/// A floor, a plate lying on it (a trigger 0.3 m tall) and a ball dropped onto the plate.
fn scene() -> (World, Entity, Entity) {
    let mut world = World::new();
    world.insert_resource(PhysicsWorld::new().with_gravity(Vec3::new(0.0, -10.0, 0.0)));
    world.spawn_bundle((
        Transform::new(Vec3::new(0.0, -0.5, 0.0)),
        RigidBody::new_static(),
        Velocity::default(),
        Collider::box_collider(Vec3::new(5.0, 0.5, 5.0)),
    ));
    let plate = world.spawn_bundle((
        Transform::new(Vec3::new(0.0, 0.15, 0.0)),
        RigidBody::new_static(),
        Velocity::default(),
        Collider::box_collider(Vec3::new(0.4, 0.15, 0.4)).with_trigger(true),
    ));
    let collider = Collider::sphere(0.45);
    let mut body = RigidBody::new(60.0, true);
    body.update_inertia_from_collider(&collider);
    let ball = world.spawn_bundle((
        Transform::new(Vec3::new(0.0, 0.6, 0.0)),
        body,
        Velocity::default(),
        collider,
    ));
    (world, plate, ball)
}

/// What the plate reported about the ball in the last step, if anything.
fn reported(world: &World, plate: Entity, ball: Entity) -> Vec<CollisionEventType> {
    let physics = world
        .get_resource::<PhysicsWorld>()
        .expect("a physics world");
    physics
        .trigger_events()
        .iter()
        .filter(|e| {
            e.trigger_entity == BodyHandle::from_id(plate.id())
                && e.other_entity == BodyHandle::from_id(ball.id())
        })
        .map(|e| e.event_type)
        .collect()
}

fn asleep(world: &World, body: Entity) -> bool {
    world
        .query::<&RigidBody>()
        .get(body)
        .is_some_and(|b| b.is_sleeping)
}

/// The ball lands on the plate, sleeps there, and is reported in every step all the while —
/// `Started` once, then `Persisting` — and `Ended` only when it is taken away.
#[test]
fn a_body_asleep_in_a_trigger_is_still_reported() {
    let (mut world, plate, ball) = scene();
    let (mut started, mut slept_at, mut silent) = (0, None, Vec::new());
    let mut entered = false;
    for frame in 0..600 {
        physics_step_system(&world, STEP);
        let events = reported(&world, plate, ball);
        started += events
            .iter()
            .filter(|e| **e == CollisionEventType::Started)
            .count();
        entered |= !events.is_empty();
        assert!(
            !events.contains(&CollisionEventType::Ended),
            "the plate let go of the ball at frame {frame}"
        );
        if asleep(&world, ball) {
            slept_at.get_or_insert(frame);
        }
        // Once in, never unreported.
        if entered && events.is_empty() {
            silent.push(frame);
        }
    }
    let slept_at = slept_at.expect("the ball never slept: the test shows nothing");
    assert!(slept_at < 500, "slept only at frame {slept_at}");
    assert_eq!(started, 1, "one entry is one `Started`");
    assert!(
        silent.is_empty(),
        "asleep from frame {slept_at}, the ball went unreported in {} steps (first at frame {})",
        silent.len(),
        silent[0]
    );
    // Each step says it once: the report is the step's, not piled up.
    assert_eq!(
        reported(&world, plate, ball),
        vec![CollisionEventType::Persisting]
    );

    // Taken off the plate: `Ended`, once, and then nothing.
    if let Some(mut t) = world.query_mut::<&mut Transform>().get_mut(ball) {
        t.position = Vec3::new(3.0, 0.45, 0.0);
    }
    let mut ended = 0;
    for _ in 0..30 {
        physics_step_system(&world, STEP);
        let events = reported(&world, plate, ball);
        ended += events
            .iter()
            .filter(|e| **e == CollisionEventType::Ended)
            .count();
        assert!(!events.contains(&CollisionEventType::Persisting));
    }
    assert_eq!(ended, 1, "leaving is one `Ended`");
}
