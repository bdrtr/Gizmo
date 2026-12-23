//! A body moving into a character pushes it out of the way.
//!
//! The controller stops a character at what it walks into; what walks into the character was
//! nobody's to answer, and a kinematic wall slid straight through one standing in its path.

#![cfg(feature = "ecs")]

use gizmo_core::entity::Entity;
use gizmo_core::world::World;
use gizmo_math::{Quat, Vec3};
use gizmo_physics_core::components::CharacterController;
use gizmo_physics_core::{Collider, Transform};
use gizmo_physics_rigid::components::{KinematicTarget, RigidBody, Velocity};
use gizmo_physics_rigid::world::PhysicsWorld;

const DT: f32 = 1.0 / 60.0;
const RADIUS: f32 = 0.3;
const WALL_HALF: Vec3 = Vec3::new(0.3, 1.0, 1.5);

fn level() -> World {
    let mut world = World::new();
    world.insert_resource(PhysicsWorld::new().with_gravity(Vec3::new(0.0, -9.81, 0.0)));
    let ground = world.spawn();
    world.add_component(ground, Transform::new(Vec3::new(0.0, -0.5, 0.0)));
    world.add_component(ground, Collider::box_collider(Vec3::new(20.0, 0.5, 20.0)));
    world
}

fn character(world: &mut World, at: Vec3) -> Entity {
    let e = world.spawn();
    world.add_component(e, Transform::new(at));
    world.add_component(e, CharacterController::default());
    world.add_component(e, Velocity::default());
    world.add_component(e, Collider::capsule(RADIUS, 0.4));
    e
}

fn wall(world: &mut World, at: Vec3) -> Entity {
    let e = world.spawn();
    world.add_component(e, Transform::new(at));
    world.add_component(e, RigidBody::new_kinematic());
    world.add_component(e, Velocity::default());
    world.add_component(e, Collider::box_collider(WALL_HALF));
    world.add_component(e, KinematicTarget::new(at, Quat::IDENTITY));
    e
}

fn x(world: &World, e: Entity) -> f32 {
    world.query::<&Transform>().get(e).unwrap().position.x
}

/// A wall sliding +x at `speed` for `seconds` from x = −3; the character stands at the origin.
/// Returns where each ended, and how deep the wall's leading face got into the character.
fn slide(speed: f32, seconds: f32) -> (f32, f32, f32) {
    let mut world = level();
    let c = character(&mut world, Vec3::new(0.0, 0.7, 0.0));
    let w = wall(&mut world, Vec3::new(-3.0, 1.0, 0.0));
    let mut deepest = 0.0f32;
    for i in 0..(seconds / DT) as usize {
        let target = Vec3::new(-3.0 + speed * (i + 1) as f32 * DT, 1.0, 0.0);
        world
            .query_mut::<&mut KinematicTarget>()
            .get_mut(w)
            .unwrap()
            .position = target;
        gizmo_physics_dynamics::character_controller_system(&world, DT);
        gizmo_physics_rigid::system::physics_step_system(&world, DT);
        world.apply_commands();
        // The wall's leading face past the character's near side.
        deepest = deepest.max(x(&world, w) + WALL_HALF.x - (x(&world, c) - RADIUS));
    }
    (x(&world, c), x(&world, w), deepest)
}

#[test]
fn a_wall_sliding_into_a_character_pushes_it_along() {
    let (character, wall, deepest) = slide(1.5, 4.0);
    // The wall went from −3 to +3: through where the character stood.
    assert!((wall - 3.0).abs() < 0.05, "the wall is at {wall}");
    assert!(
        character > wall + WALL_HALF.x + RADIUS - 0.08,
        "the wall (x {wall:.2}) went through the character (x {character:.2})"
    );
    // Never more than a step of the wall's travel inside it.
    assert!(
        deepest < 0.08,
        "the wall was {deepest:.3} m into the character"
    );
}

#[test]
fn a_wall_that_stops_short_moves_nothing() {
    let (character, wall, _) = slide(1.5, 1.0);
    assert!(wall < -1.0, "the wall is at {wall}");
    assert!(character.abs() < 1e-4, "the character moved to {character}");
}

/// A character standing inside a body that is not moving is left there: scenery does not pop
/// characters out, only motion pushes.
#[test]
fn a_body_at_rest_pushes_nothing() {
    let mut world = level();
    let c = character(&mut world, Vec3::new(0.0, 0.7, 0.0));
    let _w = wall(&mut world, Vec3::new(0.2, 1.0, 0.0));
    for _ in 0..60 {
        gizmo_physics_dynamics::character_controller_system(&world, DT);
        gizmo_physics_rigid::system::physics_step_system(&world, DT);
        world.apply_commands();
    }
    assert!(x(&world, c).abs() < 1e-3, "pushed to {}", x(&world, c));
}

/// A character pushed against a wall by a moving body is caught in it, and says so; one pushed
/// across open ground never is, and the report goes when the body stops crushing.
#[test]
fn a_character_squeezed_against_a_wall_is_reported_crushed() {
    let crushed_by = |world: &World, c: Entity| {
        world
            .query::<&CharacterController>()
            .get(c)
            .and_then(|k| k.crushed)
    };
    // Open ground: pushed along for four seconds, never caught.
    let mut world = level();
    let c = character(&mut world, Vec3::new(0.0, 0.7, 0.0));
    let w = wall(&mut world, Vec3::new(-3.0, 1.0, 0.0));
    let mut ever = false;
    for i in 0..240 {
        world
            .query_mut::<&mut KinematicTarget>()
            .get_mut(w)
            .unwrap()
            .position = Vec3::new(-3.0 + 1.5 * (i + 1) as f32 * DT, 1.0, 0.0);
        gizmo_physics_dynamics::character_controller_system(&world, DT);
        gizmo_physics_rigid::system::physics_step_system(&world, DT);
        world.apply_commands();
        ever |= crushed_by(&world, c).is_some();
    }
    assert!(
        !ever,
        "a character pushed across open ground was reported crushed"
    );

    // A static wall a metre behind the character: the mover closes the gap.
    let mut world = level();
    let c = character(&mut world, Vec3::new(0.0, 0.7, 0.0));
    let w = wall(&mut world, Vec3::new(-3.0, 1.0, 0.0));
    let stop = world.spawn();
    world.add_component(stop, Transform::new(Vec3::new(1.3, 1.0, 0.0)));
    world.add_component(stop, Collider::box_collider(WALL_HALF));
    let mut caught_at = None;
    for i in 0..240 {
        // Up to x = 0.5: its face 0.2 m short of the wall, less than the character is wide.
        let x = (-3.0 + 1.5 * (i + 1) as f32 * DT).min(0.5);
        world
            .query_mut::<&mut KinematicTarget>()
            .get_mut(w)
            .unwrap()
            .position = Vec3::new(x, 1.0, 0.0);
        gizmo_physics_dynamics::character_controller_system(&world, DT);
        gizmo_physics_rigid::system::physics_step_system(&world, DT);
        world.apply_commands();
        if caught_at.is_none() && crushed_by(&world, c).is_some() {
            caught_at = Some(x);
        }
    }
    let by = crushed_by(&world, c);
    assert!(
        caught_at.is_some(),
        "squeezed against a wall and not reported"
    );
    assert!(
        caught_at.unwrap() > 0.0,
        "reported before the gap closed: mover at {:?}",
        caught_at
    );
    // And it was not pushed into the wall behind it: its far side is at the wall's face.
    let far_side = x(&world, c) + RADIUS;
    assert!(
        far_side <= 1.3 - WALL_HALF.x + 0.05,
        "pushed {:.2} m into the wall behind it",
        far_side - (1.3 - WALL_HALF.x)
    );
    // The mover has stopped (no velocity): nothing is pushing any more.
    assert_eq!(by, None, "still reported once the mover is at rest");
}

/// A flat kinematic slab, `half` thick, driven by a target.
fn slab(world: &mut World, at: Vec3, half: Vec3) -> Entity {
    let e = world.spawn();
    world.add_component(e, Transform::new(at));
    world.add_component(e, RigidBody::new_kinematic());
    world.add_component(e, Velocity::default());
    world.add_component(e, Collider::box_collider(half));
    world.add_component(e, KinematicTarget::new(at, Quat::IDENTITY));
    e
}

fn crushed_by(world: &World, c: Entity) -> Option<gizmo_physics_core::BodyHandle> {
    world
        .query::<&CharacterController>()
        .get(c)
        .and_then(|k| k.crushed)
}

/// **A body coming down on a character standing under it catches it** — a door closing on the
/// one in its doorway, a press. There is no sideways push to give, and until this was written the
/// body was not counted among the pushers at all: it came down through the character and
/// `crushed` stayed `None` (Kazma's gate, which was to crush the miner under it and did nothing).
#[test]
fn a_body_coming_down_on_a_standing_character_is_reported_crushing() {
    let mut world = level();
    // The capsule is 1.4 m tall: its head is at 1.4.
    let c = character(&mut world, Vec3::new(0.0, 0.7, 0.0));
    let half = Vec3::new(0.5, 0.25, 0.5);
    let press = slab(&mut world, Vec3::new(0.0, 3.0, 0.0), half);
    let (mut caught_at, mut early) = (None, false);
    for i in 0..240 {
        // Down at 1 m/s to 1.2: its underside 0.45 m below the top of the character's head.
        let y = (3.0 - (i + 1) as f32 * DT).max(1.2);
        world
            .query_mut::<&mut KinematicTarget>()
            .get_mut(press)
            .unwrap()
            .position = Vec3::new(0.0, y, 0.0);
        gizmo_physics_dynamics::character_controller_system(&world, DT);
        gizmo_physics_rigid::system::physics_step_system(&world, DT);
        world.apply_commands();
        let underside = y - half.y;
        if crushed_by(&world, c).is_some() {
            early |= underside > 1.4;
            caught_at.get_or_insert(underside);
        }
    }
    assert!(!early, "reported before the body reached the character");
    let caught_at =
        caught_at.expect("a body came down 0.45 m into a standing character unreported");
    assert!(
        (1.2..1.35).contains(&caught_at),
        "reported with the underside at {caught_at:.2} (the head is at 1.40)"
    );
    // It names the body, and stops once the body is at rest: nothing presses any more.
    assert_eq!(crushed_by(&world, c), None, "still reported at rest");
    // The character was not driven into the ground.
    let y = world.query::<&Transform>().get(c).unwrap().position.y;
    assert!((y - 0.7).abs() < 0.02, "the character is at y {y:.3}");
}

/// A lift carries its passenger up in the open, and that is not crushing; into a ceiling it is.
#[test]
fn a_floor_rising_under_a_character_catches_it_only_against_a_ceiling() {
    let ride = |ceiling: bool| {
        let mut world = level();
        let half = Vec3::new(1.0, 0.1, 1.0);
        let lift = slab(&mut world, Vec3::new(0.0, 0.1, 0.0), half);
        // Standing on the lift (its top is at 0.2).
        let c = character(&mut world, Vec3::new(0.0, 0.9, 0.0));
        if ceiling {
            // Its underside at 3.0: the head (1.4 m over the feet) reaches it with the lift's
            // top at 1.6.
            let roof = world.spawn();
            world.add_component(roof, Transform::new(Vec3::new(0.0, 3.25, 0.0)));
            world.add_component(roof, Collider::box_collider(Vec3::new(2.0, 0.25, 2.0)));
        }
        let (mut caught_at, mut by) = (None, None);
        for i in 0..150 {
            // Up at 1 m/s for two seconds, then at rest.
            let top = 0.2 + ((i + 1) as f32 * DT).min(2.0);
            world
                .query_mut::<&mut KinematicTarget>()
                .get_mut(lift)
                .unwrap()
                .position = Vec3::new(0.0, top - half.y, 0.0);
            gizmo_physics_dynamics::character_controller_system(&world, DT);
            gizmo_physics_rigid::system::physics_step_system(&world, DT);
            world.apply_commands();
            if let Some(body) = crushed_by(&world, c) {
                caught_at.get_or_insert(top);
                by = Some(body);
            }
        }
        let feet = world.query::<&Transform>().get(c).unwrap().position.y - 0.7;
        (caught_at, by, feet, lift)
    };
    let (caught, _, feet, _) = ride(false);
    assert_eq!(
        caught, None,
        "a lift in the open reported its passenger crushed"
    );
    assert!(
        (feet - 2.2).abs() < 0.05,
        "the passenger's feet are at {feet:.2}, the lift's top at 2.20"
    );

    let (caught, by, _, lift) = ride(true);
    let caught = caught.expect("carried 0.6 m into a ceiling unreported");
    assert!(
        (1.6..1.8).contains(&caught),
        "reported with the lift's top at {caught:.2} (the head meets the ceiling at 1.60)"
    );
    assert_eq!(by.map(|b| b.id()), Some(lift.id()), "it names the lift");
}
