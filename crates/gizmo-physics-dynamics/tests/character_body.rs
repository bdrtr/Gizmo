//! A character with a kinematic `RigidBody` is in the physics world: bodies bounce off it and
//! queries see it, and it walks, falls and jumps exactly as one without.

#![cfg(feature = "ecs")]

use gizmo_core::entity::Entity;
use gizmo_core::world::World;
use gizmo_math::Vec3;
use gizmo_physics_core::components::CharacterController;
use gizmo_physics_core::raycast::Ray;
use gizmo_physics_core::{BodyHandle, Collider, Transform};
use gizmo_physics_rigid::components::{RigidBody, Velocity};
use gizmo_physics_rigid::world::{PhysicsWorld, QueryFilter};

const DT: f32 = 1.0 / 60.0;

fn level() -> World {
    let mut world = World::new();
    world.insert_resource(PhysicsWorld::new().with_gravity(Vec3::new(0.0, -9.81, 0.0)));
    let ground = world.spawn();
    world.add_component(ground, Transform::new(Vec3::new(0.0, -0.5, 0.0)));
    world.add_component(ground, Collider::box_collider(Vec3::new(20.0, 0.5, 20.0)));
    let wall = world.spawn();
    world.add_component(wall, Transform::new(Vec3::new(6.0, 1.0, 0.0)));
    world.add_component(wall, Collider::box_collider(Vec3::new(0.5, 1.0, 4.0)));
    world
}

fn character(world: &mut World, at: Vec3, body: bool) -> Entity {
    let e = world.spawn();
    world.add_component(e, Transform::new(at));
    world.add_component(e, CharacterController::default());
    world.add_component(e, Velocity::default());
    world.add_component(e, Collider::capsule(0.3, 0.4));
    if body {
        world.add_component(e, RigidBody::new_kinematic());
    }
    e
}

fn step(world: &mut World) {
    gizmo_physics_dynamics::character_controller_system(world, DT);
    gizmo_physics_rigid::system::physics_step_system(world, DT);
    world.apply_commands();
}

fn at(world: &World, e: Entity) -> Vec3 {
    world.query::<&Transform>().get(e).unwrap().position
}

/// Where a character is after each step of a script: fall, walk into the wall, jump.
fn play(body: bool) -> Vec<Vec3> {
    let mut world = level();
    let c = character(&mut world, Vec3::new(0.0, 2.0, 0.0), body);
    let mut path = Vec::new();
    for frame in 0..360 {
        {
            let mut q = world.query_mut::<&mut CharacterController>();
            let mut kcc = q.get_mut(c).unwrap();
            kcc.target_velocity = if frame >= 60 {
                Vec3::new(3.0, 0.0, 0.0)
            } else {
                Vec3::ZERO
            };
            if frame == 90 {
                kcc.jump_buffer_timer = 0.1;
            }
        }
        step(&mut world);
        path.push(at(&world, c));
    }
    path
}

#[test]
fn a_character_with_a_body_moves_as_one_without() {
    let (bare, bodied) = (play(false), play(true));
    let worst = bare
        .iter()
        .zip(&bodied)
        .map(|(a, b)| (*a - *b).length())
        .fold(0.0f32, f32::max);
    let last = bodied.last().unwrap();
    // To the bit: the body is carried where the controller went, and writes nothing back to it.
    assert!(
        bare == bodied,
        "the two paths part by {worst} m; ends {last:?} / {:?}",
        bare.last().unwrap()
    );
    // And the script did something: landed, walked to the wall (face at 5.5, radius 0.3), jumped.
    assert!((last.x - 5.2).abs() < 0.05, "{last:?}");
    let peak = bodied[90..150].iter().fold(0.0f32, |m, p| m.max(p.y));
    assert!(peak > 1.5, "no jump: peak {peak}");
}

#[test]
fn a_ball_bounces_off_a_character_with_a_body() {
    let run = |body: bool| {
        let mut world = level();
        let c = character(&mut world, Vec3::new(0.0, 0.7, 0.0), body);
        let ball = world.spawn();
        world.add_component(ball, Transform::new(Vec3::new(-3.0, 1.0, 0.0)));
        world.add_component(ball, RigidBody::new(0.3, false));
        world.add_component(ball, Velocity::new(Vec3::new(8.0, 0.0, 0.0)));
        world.add_component(ball, Collider::sphere(0.1));
        let mut furthest = f32::MIN;
        for _ in 0..60 {
            step(&mut world);
            furthest = furthest.max(at(&world, ball).x);
        }
        (furthest, at(&world, c))
    };
    let (through, _) = run(false);
    assert!(through > 2.0, "with no body the ball flies on: {through}");
    let (stopped, stood) = run(true);
    assert!(
        stopped < 0.0,
        "the ball went through the character: x {stopped}"
    );
    assert!(
        stood.x.abs() < 1e-3 && stood.z.abs() < 1e-3,
        "the character was moved: {stood:?}"
    );
}

#[test]
fn queries_see_a_character_with_a_body_unless_told_not_to() {
    let mut world = level();
    let c = character(&mut world, Vec3::new(0.0, 0.7, 0.0), true);
    let bare = character(&mut world, Vec3::new(0.0, 0.7, 3.0), false);
    for _ in 0..3 {
        step(&mut world);
    }
    let pw = world.get_resource::<PhysicsWorld>().unwrap();
    let ray = Ray::new(Vec3::new(-4.0, 0.7, 0.0), Vec3::X);
    let hit = pw
        .raycast_filtered(&ray, 20.0, QueryFilter::default())
        .expect("a hit");
    assert_eq!(
        hit.entity,
        BodyHandle::from_id(c.id()),
        "the character is the first thing hit"
    );
    assert!((hit.distance - 3.7).abs() < 0.02, "{}", hit.distance);
    let me = [BodyHandle::from_id(c.id())];
    let past = pw
        .raycast_filtered(&ray, 20.0, QueryFilter::default().excluding(&me))
        .expect("the wall behind");
    assert!((past.distance - 9.5).abs() < 0.02, "{}", past.distance);
    // One without a body is not in the world, as before.
    let ray = Ray::new(Vec3::new(-4.0, 0.7, 3.0), Vec3::X);
    let hit = pw
        .raycast_filtered(&ray, 20.0, QueryFilter::default())
        .expect("the wall");
    assert_ne!(hit.entity, BodyHandle::from_id(bare.id()));
}

/// A character with a body pushes a crate as one without does: a light one at walking pace, never
/// flung by the body walking into it; a heavy one not at all.
#[test]
fn a_character_with_a_body_pushes_crates_as_one_without() {
    let run = |mass: f32, body: bool| {
        let mut world = level();
        let c = character(&mut world, Vec3::new(0.0, 0.7, 6.0), body);
        world
            .query_mut::<&mut CharacterController>()
            .get_mut(c)
            .unwrap()
            .target_velocity = Vec3::new(3.0, 0.0, 0.0);
        let crate_ = world.spawn();
        world.add_component(crate_, Transform::new(Vec3::new(2.0, 0.5, 6.0)));
        world.add_component(crate_, RigidBody::new(mass, true));
        world.add_component(crate_, Velocity::default());
        world.add_component(crate_, Collider::box_collider(Vec3::splat(0.5)));
        let mut peak = 0.0f32;
        for _ in 0..180 {
            step(&mut world);
            peak = peak.max(world.query::<&Velocity>().get(crate_).unwrap().linear.x);
        }
        (at(&world, c).x, at(&world, crate_).x, peak)
    };
    for mass in [10.0, 500.0] {
        let (bare, bodied) = (run(mass, false), run(mass, true));
        assert!(
            (bare.0 - bodied.0).abs() < 0.1 && (bare.1 - bodied.1).abs() < 0.1,
            "{mass} kg: without a body {bare:?}, with one {bodied:?}"
        );
        assert!(
            bodied.2 <= 3.05,
            "{mass} kg: the crate reached {} m/s",
            bodied.2
        );
    }
    assert!(run(10.0, true).1 > 8.0, "the light crate was not pushed");
    assert!(
        (run(500.0, true).1 - 2.0).abs() < 0.05,
        "the heavy crate moved"
    );
}

/// A character put somewhere far in one step — a respawn — arrives with no velocity: a ball where
/// it lands is nudged out of it, not launched at the speed of the jump across the level.
#[test]
fn a_teleported_character_does_not_launch_what_it_lands_on() {
    let mut world = level();
    let c = character(&mut world, Vec3::new(-10.0, 0.7, -6.0), true);
    let ball = world.spawn();
    world.add_component(ball, Transform::new(Vec3::new(4.0, 0.2, -6.0)));
    world.add_component(ball, RigidBody::new(0.3, false));
    world.add_component(ball, Velocity::default());
    world.add_component(ball, Collider::sphere(0.2));
    for _ in 0..30 {
        step(&mut world);
    }
    // 13.8 m in one step: onto the ball's side.
    world
        .query_mut::<&mut Transform>()
        .get_mut(c)
        .unwrap()
        .position = Vec3::new(3.8, 0.7, -6.0);
    let mut fastest = 0.0f32;
    for _ in 0..30 {
        step(&mut world);
        fastest = fastest.max(
            world
                .query::<&Velocity>()
                .get(ball)
                .unwrap()
                .linear
                .length(),
        );
    }
    assert!(fastest < 6.0, "the ball was launched at {fastest} m/s");
    assert!(
        (at(&world, c) - Vec3::new(3.8, 0.7, -6.0)).length() < 0.05,
        "{:?}",
        at(&world, c)
    );
}

/// A character's body is where the character is **now**: after it has walked, and after it has
/// been put somewhere, a ray and an overlap find it there and not where it was.
#[test]
fn queries_find_a_character_where_it_has_gone() {
    let mut world = level();
    let c = character(&mut world, Vec3::new(0.0, 0.7, 6.0), true);
    for _ in 0..3 {
        step(&mut world);
    }
    let me = BodyHandle::from_id(c.id());
    let found_at = |world: &World, x: f32, z: f32| {
        let pw = world.get_resource::<PhysicsWorld>().unwrap();
        let ray = Ray::new(Vec3::new(x, 5.0, z), Vec3::NEG_Y);
        let by_ray = pw
            .raycast_filtered(&ray, 10.0, QueryFilter::default())
            .is_some_and(|h| h.entity == me);
        let over = Collider::box_collider(Vec3::new(0.5, 0.5, 0.5)).shape;
        let by_overlap = pw
            .overlap_shape(
                &over,
                Vec3::new(x, 0.7, z),
                gizmo_math::Quat::IDENTITY,
                QueryFilter::default(),
            )
            .contains(&me);
        (by_ray, by_overlap)
    };
    assert_eq!(found_at(&world, 0.0, 6.0), (true, true), "where it started");
    // Walks 3 m along +x.
    world
        .query_mut::<&mut CharacterController>()
        .get_mut(c)
        .unwrap()
        .target_velocity = Vec3::new(3.0, 0.0, 0.0);
    for _ in 0..60 {
        step(&mut world);
    }
    world
        .query_mut::<&mut CharacterController>()
        .get_mut(c)
        .unwrap()
        .target_velocity = Vec3::ZERO;
    for _ in 0..5 {
        step(&mut world);
    }
    let x = at(&world, c).x;
    assert!((x - 3.0).abs() < 0.2, "walked to {x}");
    assert_eq!(found_at(&world, x, 6.0), (true, true), "where it walked to");
    assert_eq!(
        found_at(&world, 0.0, 6.0),
        (false, false),
        "where it walked from"
    );
    // Put somewhere else in one step.
    world
        .query_mut::<&mut Transform>()
        .get_mut(c)
        .unwrap()
        .position = Vec3::new(-8.0, 0.7, -9.0);
    for _ in 0..3 {
        step(&mut world);
    }
    assert_eq!(
        found_at(&world, -8.0, -9.0),
        (true, true),
        "where it was put"
    );
    assert_eq!(
        found_at(&world, x, 6.0),
        (false, false),
        "where it was taken from"
    );
}
