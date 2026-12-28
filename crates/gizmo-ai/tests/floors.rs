//! Agents on a `NavMesh`: up the stairs to the next floor after somebody, round by the other door
//! when the near one shuts, and not pushed by who walks overhead.

use gizmo_ai::navmesh::{shape_triangles, NavMesh, NavMeshSettings};
use gizmo_ai::{ai_navigation_system, NavAgent};
use gizmo_core::{Entity, World};
use gizmo_math::{Quat, Vec3};
use gizmo_physics_core::components::CharacterController;
use gizmo_physics_core::{BodyHandle, Collider, Transform};
use gizmo_physics_dynamics::character::update_character;
use gizmo_physics_rigid::components::Velocity;

const DT: f32 = 1.0 / 60.0;

/// Boxes `(centre, half extents)`.
type Boxes = Vec<(Vec3, Vec3)>;

fn mesh(boxes: &Boxes) -> NavMesh {
    let mut triangles = Vec::new();
    for (at, half) in boxes {
        let shape = Collider::box_collider(*half).shape;
        shape_triangles(&shape, *at, Quat::IDENTITY, &mut triangles);
    }
    NavMesh::build(&triangles, &NavMeshSettings::default()).unwrap()
}

/// Three floors, three metres apart, each joined to the next by a flight of fifteen steps: the
/// first runs up along +X at z = 5, the second back along −X at z = −5.
fn three_floors() -> Boxes {
    let slab = |y: f32, x0: f32, x1: f32, z0: f32, z1: f32| {
        (
            Vec3::new((x0 + x1) * 0.5, y - 0.1, (z0 + z1) * 0.5),
            Vec3::new((x1 - x0) * 0.5, 0.1, (z1 - z0) * 0.5),
        )
    };
    let mut boxes = vec![
        slab(0.0, -8.0, 8.0, -7.0, 7.0),
        // The middle floor, open over the first flight; the top one, over the second.
        slab(3.0, -8.0, 8.0, -7.0, 4.0),
        slab(3.0, 3.0, 8.0, 4.0, 7.0),
        slab(6.0, -8.0, 8.0, -4.0, 7.0),
        slab(6.0, -8.0, -3.0, -7.0, -4.0),
    ];
    for i in 0..15 {
        let (rise, run) = ((i + 1) as f32 * 0.2, i as f32 * 0.4);
        boxes.push(slab(rise, -3.0 + run, -2.6 + run, 4.0, 6.0));
        boxes.push(slab(3.0 + rise, 2.6 - run, 3.0 - run, -6.0, -4.0));
    }
    boxes
}

fn agent(world: &mut World, at: Vec3, target: Option<Vec3>) -> Entity {
    let entity = world.spawn();
    world.add_component(entity, Transform::new(at));
    world.add_component(entity, Velocity::default());
    let mut agent = NavAgent::new(3.0, 20.0, 0.3);
    if let Some(target) = target {
        agent.set_target(target);
    }
    world.add_component(entity, agent);
    entity
}

/// One step of navigation and of moving by velocity alone.
fn step(world: &mut World) {
    ai_navigation_system(world, DT);
    let moves: Vec<(Entity, Vec3)> = world
        .query::<(Entity, &Velocity)>()
        .iter()
        .map(|(e, v)| (e, v.linear))
        .collect();
    let mut transforms = world.query_mut::<&mut Transform>();
    for (entity, velocity) in moves {
        if let Some(mut t) = transforms.get_mut(entity) {
            t.position += velocity * DT;
        }
    }
}

fn at(world: &World, entity: Entity) -> Vec3 {
    world.get::<Transform>(entity).unwrap().position
}

/// The hunted runs up two floors; the hunter, sent after it, comes up both flights.
#[test]
fn a_hunter_follows_up_two_floors() {
    let mut world = World::new();
    world.insert_resource(mesh(&three_floors()));
    let hunter = agent(&mut world, Vec3::new(-6.0, 0.0, -3.0), None);
    let hunted = agent(
        &mut world,
        Vec3::new(-2.0, 0.0, 0.0),
        Some(Vec3::new(0.0, 6.0, 4.0)),
    );
    let mut nearest = f32::MAX;
    let mut worst_step = 0.0f32;
    for _ in 0..(40.0 / DT) as usize {
        let prey = at(&world, hunted);
        world
            .query_mut::<&mut NavAgent>()
            .get_mut(hunter)
            .unwrap()
            .target = Some(prey);
        let before = at(&world, hunter);
        step(&mut world);
        let after = at(&world, hunter);
        worst_step = worst_step.max((after.y - before.y).abs());
        nearest = nearest.min(after.distance(prey));
        // Its feet are on a floor, a flight or between two steps (never more than one, 0.35 m, off).
        let floor = world
            .get_resource::<NavMesh>()
            .unwrap()
            .floor_under(after)
            .unwrap_or(after.y);
        assert!((after.y - floor).abs() < 0.36, "{after:?} over {floor}");
    }
    assert!(at(&world, hunted).y > 5.9, "{:?}", at(&world, hunted));
    assert!(at(&world, hunter).y > 5.9 && nearest < 1.2, "{nearest}");
    assert!(worst_step < 0.07, "jumped {worst_step} m in a step");
}

/// The same way as a `CharacterController`, moved by the character step over the same boxes.
#[test]
fn a_character_is_walked_up_the_stairs() {
    let boxes = three_floors();
    let mut world = World::new();
    world.insert_resource(mesh(&boxes));
    let bodies: Vec<(BodyHandle, Transform, Collider)> = boxes
        .iter()
        .enumerate()
        .map(|(i, (at, half))| {
            (
                BodyHandle::from_id(100 + i as u32),
                Transform::new(*at),
                Collider::box_collider(*half),
            )
        })
        .collect();
    let goal = Vec3::new(0.0, 6.0, 4.0);
    let walker = agent(&mut world, Vec3::new(-6.0, 0.9, -3.0), Some(goal));
    let collider = Collider::capsule(0.3, 0.6);
    world.add_component(walker, collider.clone());
    world.add_component(walker, CharacterController::default());
    for _ in 0..(30.0 / DT) as usize {
        ai_navigation_system(&world, DT);
        let mut t = *world.get::<Transform>(walker).unwrap();
        let mut v = *world.get::<Velocity>(walker).unwrap();
        let mut c = world.get::<CharacterController>(walker).unwrap().clone();
        let handle = BodyHandle::from_id(walker.id());
        update_character(handle, &mut c, &mut t, &mut v, &collider, &bodies, None, DT);
        world.add_component(walker, t);
        world.add_component(walker, v);
        world.add_component(walker, c);
    }
    let end = at(&world, walker);
    assert!(end.distance(goal + Vec3::Y * 0.9) < 0.5, "{end:?}");
    let agent = world.get::<NavAgent>(walker).unwrap();
    assert_eq!(agent.target, None, "arrived");
    let still = world.get::<CharacterController>(walker).unwrap();
    assert_eq!(still.target_velocity, Vec3::ZERO);
}

/// Two rooms with a near door and a far one. The near one shuts in the walker's face: in the same
/// step it has the other way; with both shut there is none, and it says so and stands.
#[test]
fn a_shut_door_is_walked_round_at_once() {
    let wall = |x0: f32, x1: f32| {
        (
            Vec3::new((x0 + x1) * 0.5, 1.5, 0.0),
            Vec3::new((x1 - x0) * 0.5, 1.5, 0.1),
        )
    };
    let boxes = vec![
        (Vec3::new(0.0, -0.1, 0.0), Vec3::new(10.0, 0.1, 5.0)),
        wall(-10.0, -0.7),
        wall(0.7, 7.0),
        wall(8.4, 10.0),
    ];
    let mut mesh = mesh(&boxes);
    let door = |x: f32| {
        (
            Vec3::new(x - 0.7, 0.0, -0.05),
            Vec3::new(x + 0.7, 2.0, 0.05),
        )
    };
    let near = mesh.add_door(door(0.0).0, door(0.0).1);
    let far = mesh.add_door(door(7.7).0, door(7.7).1);
    let goal = Vec3::new(0.0, 0.0, 3.0);
    let length = |mesh: &NavMesh| {
        let path = mesh.find_path(Vec3::new(0.0, 0.0, -3.0), goal)?;
        Some(path.windows(2).map(|p| p[0].distance(p[1])).sum::<f32>())
    };
    assert!((length(&mesh).unwrap() - 6.0).abs() < 0.1);

    let mut world = World::new();
    world.insert_resource(mesh);
    let walker = agent(&mut world, Vec3::new(0.0, 0.0, -3.0), Some(goal));
    for _ in 0..30 {
        step(&mut world);
    }
    let set = |world: &mut World, door: usize, open: bool| {
        let mut mesh = world.get_resource_mut::<NavMesh>().unwrap();
        mesh.set_door_open(door, open);
    };
    set(&mut world, near, false);
    step(&mut world);
    let way: Vec3 = *world
        .get::<NavAgent>(walker)
        .unwrap()
        .current_waypoint()
        .unwrap();
    let mut crossed = None;
    for _ in 0..(12.0 / DT) as usize {
        let before = at(&world, walker);
        step(&mut world);
        let after = at(&world, walker);
        if before.z < 0.0 && after.z >= 0.0 {
            crossed = Some(after.x);
        }
    }
    assert!(
        crossed.is_some_and(|x| x > 7.0 && x < 8.4),
        "{crossed:?} {way:?}"
    );
    assert!(at(&world, walker).distance(goal) < 0.5);

    // Shut in: no way back, until a door opens.
    set(&mut world, far, false);
    let home = Vec3::new(0.0, 0.0, -3.0);
    let send = |world: &mut World| {
        let mut agents = world.query_mut::<&mut NavAgent>();
        agents.get_mut(walker).unwrap().set_target(home);
    };
    send(&mut world);
    for _ in 0..120 {
        step(&mut world);
    }
    assert!(world.get::<NavAgent>(walker).unwrap().route_failed());
    assert!(at(&world, walker).z > 2.0);
    set(&mut world, near, true);
    for _ in 0..(5.0 / DT) as usize {
        step(&mut world);
    }
    assert!(at(&world, walker).distance(home) < 0.5);
}

/// Somebody walking overhead is not somebody in the way.
#[test]
fn a_floor_apart_agents_do_not_push() {
    let slab = |y: f32| (Vec3::new(0.0, y - 0.1, 0.0), Vec3::new(8.0, 0.1, 8.0));
    let run = |other: Option<f32>| {
        let mut world = World::new();
        world.insert_resource(mesh(&vec![slab(0.0), slab(2.4)]));
        let one = agent(
            &mut world,
            Vec3::new(-4.0, 0.0, 0.0),
            Some(Vec3::new(4.0, 0.0, 0.0)),
        );
        if let Some(y) = other {
            agent(
                &mut world,
                Vec3::new(4.0, y, 0.0),
                Some(Vec3::new(-4.0, y, 0.0)),
            );
        }
        let mut aside = 0.0f32;
        for _ in 0..150 {
            step(&mut world);
            aside = aside.max(at(&world, one).z.abs());
        }
        aside
    };
    assert!(run(Some(0.0)) > 0.05, "on one floor they step aside");
    assert_eq!(run(Some(2.4)), run(None));
}
