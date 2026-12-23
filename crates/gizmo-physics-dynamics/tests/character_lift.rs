//! A character rides a moving kinematic body where it stands on it — not a step behind.
//!
//! The character step runs before the rigid step, and saw every body where the *last* rigid step
//! left it. A lift on its way up had not moved yet when its passenger was set down on it, and
//! moved afterwards: the passenger was a step of the lift's travel inside the deck going up and
//! the same above it going down (4.2 cm at 2.5 m/s and 60 Hz — `kazma`'s lift), and a step behind
//! a platform sliding sideways for as long as it slid.

#![cfg(feature = "ecs")]

use gizmo_core::entity::Entity;
use gizmo_core::world::World;
use gizmo_math::{Quat, Vec3};
use gizmo_physics_core::components::CharacterController;
use gizmo_physics_core::{Collider, Transform};
use gizmo_physics_rigid::components::{KinematicTarget, RigidBody, Velocity};
use gizmo_physics_rigid::world::PhysicsWorld;

const DT: f32 = 1.0 / 60.0;
/// The character: a capsule 1.4 m tall, so its centre is 0.7 above its feet.
const HALF_HEIGHT: f32 = 0.7;
const DECK_HALF: Vec3 = Vec3::new(2.0, 0.1, 2.0);

/// How the deck is moved.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Drive {
    /// A `KinematicTarget` set before every step.
    Target,
    /// A kinematic body with a `Velocity`, integrated by the rigid step.
    Velocity,
    /// Its `Transform` written before every step, as an animation or a script moves one.
    ByHand,
}

fn step(world: &mut World) {
    gizmo_physics_dynamics::character_controller_system(world, DT);
    gizmo_physics_rigid::system::physics_step_system(world, DT);
    world.apply_commands();
}

fn position(world: &World, e: Entity) -> Vec3 {
    world.query::<&Transform>().get(e).unwrap().position
}

/// A deck moving at `velocity` for `seconds` and then standing for half a second more, a
/// character on its middle from the start. Returns, over every step after the first two (the
/// character settling onto the deck): the largest height of its feet over the deck's top, the
/// lowest (negative: inside the deck), how far it strayed sideways from where it stood on the
/// deck — and whether it was grounded on every one of those steps.
fn ride(drive: Drive, velocity: Vec3, seconds: f32) -> (f32, f32, f32, bool) {
    let mut world = World::new();
    world.insert_resource(PhysicsWorld::new().with_gravity(Vec3::new(0.0, -9.81, 0.0)));
    let start = Vec3::new(0.0, -DECK_HALF.y, 0.0);
    let deck = world.spawn();
    world.add_component(deck, Transform::new(start));
    world.add_component(deck, RigidBody::new_kinematic());
    world.add_component(deck, Velocity::default());
    world.add_component(deck, Collider::box_collider(DECK_HALF));
    if drive == Drive::Target {
        world.add_component(deck, KinematicTarget::new(start, Quat::IDENTITY));
    }
    let rider = world.spawn();
    world.add_component(rider, Transform::new(Vec3::new(0.5, HALF_HEIGHT, 0.0)));
    world.add_component(rider, CharacterController::default());
    world.add_component(rider, Velocity::default());
    world.add_component(rider, Collider::capsule(0.3, 0.4));
    // Let it settle on the standing deck first.
    for _ in 0..10 {
        step(&mut world);
    }
    let stood = position(&world, rider) - position(&world, deck);
    let moving = (seconds / DT).round() as usize;
    let (mut above, mut below, mut strayed, mut grounded) = (0.0f32, 0.0f32, 0.0f32, true);
    for i in 0..moving + 30 {
        let goal = start + velocity * ((i + 1).min(moving) as f32 * DT);
        match drive {
            Drive::Target => {
                world
                    .query_mut::<&mut KinematicTarget>()
                    .get_mut(deck)
                    .unwrap()
                    .position = goal;
            }
            Drive::Velocity => {
                world
                    .query_mut::<&mut Velocity>()
                    .get_mut(deck)
                    .unwrap()
                    .linear = if i < moving { velocity } else { Vec3::ZERO };
            }
            Drive::ByHand => {
                world
                    .query_mut::<&mut Transform>()
                    .get_mut(deck)
                    .unwrap()
                    .position = goal;
            }
        }
        step(&mut world);
        let offset = position(&world, rider) - position(&world, deck);
        let gap = offset.y - stood.y;
        above = above.max(gap);
        below = below.min(gap);
        strayed = strayed.max((offset.x - stood.x).abs().max((offset.z - stood.z).abs()));
        grounded &= world
            .query::<&CharacterController>()
            .get(rider)
            .unwrap()
            .is_grounded;
    }
    (above, below, strayed, grounded)
}

/// Going up the passenger's feet stay on the deck — not a step of travel inside it — and going
/// down too, not a step above it; however the deck is moved.
#[test]
fn a_lift_keeps_its_passenger_on_its_deck() {
    for drive in [Drive::Target, Drive::Velocity, Drive::ByHand] {
        for speed in [2.5, -2.5] {
            let (above, below, _, grounded) = ride(drive, Vec3::new(0.0, speed, 0.0), 1.0);
            assert!(
                above < 0.005 && below > -0.005,
                "{drive:?} at {speed} m/s: the feet were between {below:.4} and {above:.4} m \
                 of the deck"
            );
            assert!(grounded, "{drive:?} at {speed} m/s: it left the deck");
        }
    }
}

/// Sliding sideways the passenger stays where it stood on the deck, from the first step of the
/// slide to after it stops — it used to be left a step behind at the start and to catch up at the
/// stop.
#[test]
fn a_sliding_platform_keeps_its_passenger_where_it_stood() {
    for drive in [Drive::Target, Drive::Velocity, Drive::ByHand] {
        let (above, below, strayed, grounded) = ride(drive, Vec3::new(3.0, 0.0, 0.0), 1.0);
        assert!(
            strayed < 0.005,
            "{drive:?}: the passenger slid {strayed:.4} m on the deck"
        );
        assert!(above < 0.005 && below > -0.005 && grounded, "{drive:?}");
    }
}
