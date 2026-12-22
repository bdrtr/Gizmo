//! A body at rest on, beside or in a collider that changes shape — without either of them moving.
//!
//! Two bodies at rest are not looked at: the contact they had is kept as it was. A collider can
//! change with nothing moving, though — a tile dug out of a level's grid, a wall that grows — and
//! the sleeper was never asked again. A boulder slept on in the air over the tile dug from under
//! it (Kazma, 2026-12-22): the level's collider was another shape, but its bounds still reached
//! the boulder, so the pair stayed where it was. (Taken away whole, or moved, the support had
//! always woken what stood on it: that ends the pair.)

use gizmo_core::{Entity, World};
use gizmo_math::Vec3;
use gizmo_physics_core::{Collider, Transform};
use gizmo_physics_rigid::components::{RigidBody, Velocity};
use gizmo_physics_rigid::system::physics_step_system;
use gizmo_physics_rigid::world::PhysicsWorld;

const STEP: f32 = 1.0 / 60.0;

fn world() -> World {
    let mut world = World::new();
    world.insert_resource(PhysicsWorld::new().with_gravity(Vec3::new(0.0, -10.0, 0.0)));
    world
}

fn fixed(world: &mut World, at: Vec3, collider: Collider) -> Entity {
    world.spawn_bundle((
        Transform::new(at),
        RigidBody::new_static(),
        Velocity::default(),
        collider,
    ))
}

fn ball(world: &mut World, at: Vec3, radius: f32) -> Entity {
    let collider = Collider::sphere(radius);
    let mut body = RigidBody::new(5.0, true);
    body.update_inertia_from_collider(&collider);
    world.spawn_bundle((Transform::new(at), body, Velocity::default(), collider))
}

/// Slabs two metres wide and one thick, their tops at y = 0.5, centred on each `x`.
fn slabs(xs: &[f32]) -> Collider {
    Collider::compound(xs.iter().map(|&x| {
        (
            Transform::new(Vec3::new(x, 0.0, 0.0)),
            Collider::box_collider(Vec3::new(1.0, 0.5, 1.0)),
        )
    }))
}

fn step(world: &World, frames: usize) {
    for _ in 0..frames {
        physics_step_system(world, STEP);
    }
}

fn at(world: &World, body: Entity) -> Vec3 {
    world
        .query::<&Transform>()
        .get(body)
        .map_or(Vec3::NAN, |t| t.position)
}

fn asleep(world: &World, body: Entity) -> bool {
    world
        .query::<&RigidBody>()
        .get(body)
        .is_some_and(|b| b.is_sleeping)
}

fn reshape(world: &mut World, body: Entity, collider: Collider) {
    let mut colliders = world.query_mut::<&mut Collider>();
    *colliders.get_mut(body).expect("the body has a collider") = collider;
}

/// **The slab is taken from under one sleeper and not the other.** One collider, two slabs, a
/// ball asleep on each. The collider becomes the left slab and one far to the right — so its
/// bounds still span the right ball, which is what kept the pair from being looked at. The right
/// ball falls to the floor below; the left one, held as before, never wakes.
#[test]
fn a_sleeper_falls_when_its_part_of_a_collider_goes_and_one_still_held_sleeps_on() {
    let mut world = world();
    fixed(
        &mut world,
        Vec3::new(0.0, -10.0, 0.0),
        Collider::box_collider(Vec3::new(40.0, 0.5, 5.0)),
    );
    let ground = fixed(&mut world, Vec3::ZERO, slabs(&[-3.0, 3.0]));
    let held = ball(&mut world, Vec3::new(-3.0, 1.0, 0.0), 0.5);
    let dropped = ball(&mut world, Vec3::new(3.0, 1.0, 0.0), 0.5);
    step(&world, 240);
    assert!(
        asleep(&world, held) && asleep(&world, dropped),
        "the test's premise: both balls are asleep on their slabs after four seconds"
    );
    assert!((at(&world, dropped).y - 1.0).abs() < 0.01);

    reshape(&mut world, ground, slabs(&[-3.0, 12.0]));
    let mut held_woke = false;
    for _ in 0..180 {
        step(&world, 1);
        held_woke |= !asleep(&world, held);
    }
    let fell_to = at(&world, dropped).y;
    assert!(
        (fell_to + 9.0).abs() < 0.05,
        "the ball whose slab went is at y = {fell_to:.2}; the floor would hold it at -9"
    );
    assert!(
        !held_woke && (at(&world, held).y - 1.0).abs() < 0.01,
        "the ball whose slab stayed was woken (or moved, to y = {:.3})",
        at(&world, held).y
    );
}

/// **A collider that grows into a sleeper wakes it.** A ball asleep on a floor; a wall, a body of
/// its own standing well away, is given a shape that reaches the ball. Two bodies at rest are not
/// solved, so without the wake the ball lay inside the wall for good.
#[test]
fn a_collider_that_grows_into_a_sleeper_pushes_it_out() {
    let mut world = world();
    fixed(
        &mut world,
        Vec3::new(0.0, -0.5, 0.0),
        Collider::box_collider(Vec3::new(40.0, 0.5, 5.0)),
    );
    let wall = fixed(
        &mut world,
        Vec3::new(5.0, 0.5, 0.0),
        Collider::box_collider(Vec3::new(0.5, 0.5, 1.0)),
    );
    let sleeper = ball(&mut world, Vec3::new(0.0, 0.5, 0.0), 0.5);
    step(&world, 240);
    assert!(
        asleep(&world, sleeper),
        "the test's premise: the ball sleeps"
    );

    // The wall now reaches from x = 0.1 to 5.5: 0.4 m into the ball.
    reshape(
        &mut world,
        wall,
        Collider::offset_box(Vec3::new(-2.2, 0.0, 0.0), Vec3::new(2.7, 0.5, 1.0)),
    );
    step(&world, 120);
    let x = at(&world, sleeper).x;
    assert!(
        x < -0.35,
        "the ball is at x = {x:.3}, still inside a wall whose face is at 0.1"
    );
}

/// **A sleeper whose own collider changes wakes.** A ball of half a metre asleep on a floor is
/// made one of twenty centimetres: it comes down onto the floor rather than sleeping on where its
/// old surface was. Asleep again, it is made one of sixty: it rises out of the floor rather than
/// sleeping on inside it — it touched the floor before and touches it now, so nothing but its own
/// change says it should wake.
#[test]
fn a_sleeper_given_another_shape_comes_to_rest_in_it() {
    let mut world = world();
    fixed(
        &mut world,
        Vec3::new(0.0, -0.5, 0.0),
        Collider::box_collider(Vec3::new(40.0, 0.5, 5.0)),
    );
    let sleeper = ball(&mut world, Vec3::new(0.0, 0.5, 0.0), 0.5);
    step(&world, 240);
    assert!(
        asleep(&world, sleeper),
        "the test's premise: the ball sleeps"
    );

    reshape(&mut world, sleeper, Collider::sphere(0.2));
    step(&world, 120);
    let y = at(&world, sleeper).y;
    assert!(
        (y - 0.2).abs() < 0.02,
        "a ball of 0.2 m is at y = {y:.3}, not on the floor"
    );

    step(&world, 240);
    assert!(
        asleep(&world, sleeper),
        "the test's premise: it sleeps again"
    );
    reshape(&mut world, sleeper, Collider::sphere(0.6));
    step(&world, 180);
    let y = at(&world, sleeper).y;
    assert!(
        (y - 0.6).abs() < 0.03,
        "a ball of 0.6 m is at y = {y:.3}: 0.2 would be asleep inside the floor"
    );
}
