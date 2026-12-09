//! Navigation on water: the grid's surfaces (land, ford, shallows, deep water), who crosses which
//! (`Travel`), the shore, and boats among boats — routes, flow fields and the navigation system.

use gizmo_ai::flow::FlowField;
use gizmo_ai::pathfinding::GridPos;
use gizmo_ai::{ai_navigation_system, Mover, NavAgent, NavGrid, Surface, Travel};
use gizmo_core::{Entity, World};
use gizmo_math::Vec3;
use gizmo_physics_core::Transform;
use gizmo_physics_rigid::components::Velocity;

const LAND: Mover = Mover::land(None);
const BOAT: Mover = Mover::new(Travel::ShallowDraught, None);
const SHIP: Mover = Mover::new(Travel::DeepDraught, None);

/// A coast, 1 m cells, 80 × 40 round the origin: land for x < 0, a band of shallows 4 m wide, then
/// deep sea — with an island in it, x 14–20, z −4–4, ringed by a metre of shallows.
fn coast() -> NavGrid {
    let mut g = NavGrid::centred_on(1.0, 80, 40, Vec3::ZERO);
    g.needs_rebuild = false;
    for x in 0..40 {
        for z in -20..20 {
            let at = Vec3::new(x as f32 + 0.5, 0.0, z as f32 + 0.5);
            let island = (14..20).contains(&x) && (-4..4).contains(&z);
            let island_shallows = (13..21).contains(&x) && (-5..5).contains(&z);
            let surface = if island {
                Surface::Land
            } else if x < 4 || island_shallows {
                Surface::Shallow
            } else {
                Surface::Deep
            };
            g.set_surface_world(at, surface);
        }
    }
    g
}

fn surfaces(g: &NavGrid, route: &[Vec3]) -> Vec<Surface> {
    route.iter().map(|p| g.surface_at_world(*p)).collect()
}

#[test]
fn each_travel_keeps_to_its_own_ground() {
    let g = coast();
    let (inland, shallows, sea, beyond) = (
        Vec3::new(-10.5, 0.0, 0.5),
        Vec3::new(1.5, 0.0, 0.5),
        Vec3::new(8.5, 0.0, 0.5),
        Vec3::new(30.5, 0.0, 0.5),
    );
    assert!(
        g.find_path_as(inland, Vec3::new(-30.5, 0.0, 10.5), LAND)
            .is_some(),
        "on land, a soldier walks"
    );
    assert!(
        g.find_path_as(inland, shallows, LAND).is_none(),
        "a soldier does not walk into the sea"
    );
    assert!(
        g.find_path(inland, shallows).is_none(),
        "the plain query is a soldier's"
    );
    assert!(
        g.find_path_as(shallows, beyond, BOAT).is_some(),
        "a boat sails out of the shallows"
    );
    assert!(
        g.find_path_as(sea, inland, BOAT).is_none(),
        "and never onto land"
    );
    assert!(
        g.find_path_as(sea, shallows, SHIP).is_none(),
        "a deep-draught ship stays out of the shallows"
    );
    let round = g
        .find_smooth_path_as(sea, beyond, SHIP)
        .expect("round the island");
    let mut line = vec![sea];
    line.extend(&round);
    // Every quarter metre of the route the ship sails, not just its corners, is deep water.
    for w in line.windows(2) {
        for k in 0..=8 {
            let p = w[0] + (w[1] - w[0]) * (k as f32 / 8.0);
            assert_eq!(
                g.surface_at_world(p),
                Surface::Deep,
                "at {p:?} on {round:?}"
            );
        }
    }
    assert!(
        round.iter().any(|p| p.z.abs() > 5.0),
        "it goes round, not through: {round:?}"
    );
}

#[test]
fn a_river_is_waded_at_its_ford_and_sailed_through_it() {
    // A river 4 m wide across the map along z = 0, with a ford at x 10–12.
    let mut g = NavGrid::centred_on(1.0, 60, 30, Vec3::ZERO);
    g.needs_rebuild = false;
    for x in -30..30 {
        for z in -2..2 {
            let surface = if (10..12).contains(&x) {
                Surface::Ford
            } else {
                Surface::Shallow
            };
            g.set_surface_world(Vec3::new(x as f32 + 0.5, 0.0, z as f32 + 0.5), surface);
        }
    }
    let walk = g
        .find_path_as(Vec3::new(0.5, 0.0, -10.5), Vec3::new(0.5, 0.0, 10.5), LAND)
        .expect("over the ford");
    assert!(
        surfaces(&g, &walk).contains(&Surface::Ford),
        "it crosses at the ford"
    );
    assert!(
        !surfaces(&g, &walk).contains(&Surface::Shallow),
        "and nowhere else"
    );
    let sail = g
        .find_path_as(Vec3::new(-25.5, 0.0, 0.5), Vec3::new(25.5, 0.0, 0.5), BOAT)
        .expect("up the river");
    assert!(
        surfaces(&g, &sail).iter().all(|s| s.is_water()),
        "on the water all the way"
    );
    assert!(
        g.find_path_as(Vec3::new(-25.5, 0.0, 0.5), Vec3::new(25.5, 0.0, 0.5), SHIP)
            .is_none(),
        "no river for a galleon"
    );
}

#[test]
fn the_shore_is_land_beside_the_water_and_a_boat_lands_there() {
    let g = coast();
    let cell = |x: f32, z: f32| g.world_to_grid(Vec3::new(x, 0.0, z));
    assert!(g.is_shore(cell(-0.5, 0.5)), "the last metre of land");
    assert!(!g.is_shore(cell(-2.5, 0.5)), "inland");
    assert!(!g.is_shore(cell(0.5, 0.5)), "the water itself");
    assert!(g.is_shore(cell(14.5, 0.5)), "the island's edge too");
    assert_eq!(
        g.nearest_shore(Vec3::new(-6.5, 0.0, 3.5), 10),
        Some(cell(-0.5, 3.5))
    );

    // A transport sent to put soldiers ashore near a point inland: the water next to the shore.
    let (water, shore) = g
        .landing_near(Vec3::new(-6.5, 0.0, 3.5), Travel::ShallowDraught, 10)
        .expect("a landing");
    assert_eq!(shore, cell(-0.5, 3.5));
    assert_eq!(water, cell(0.5, 3.5));
    assert!(g.walkable_as(water, BOAT) && g.walkable_as(shore, LAND));
    // A galleon cannot come that close: the coast's shallows keep it off.
    assert_eq!(
        g.landing_near(Vec3::new(-6.5, 0.0, 3.5), Travel::DeepDraught, 10),
        None
    );
    assert_eq!(
        g.nearest_shore(Vec3::new(-30.5, 0.0, 0.5), 5),
        None,
        "too far inland to look"
    );
}

#[test]
fn boats_share_a_flow_field_over_the_water() {
    let g = coast();
    let goal = Vec3::new(30.5, 0.0, 0.5);
    let field = FlowField::build_as(&g, goal, SHIP).expect("deep water");
    assert!(
        field.cost_at(GridPos::new(48, 0, 20)).is_some(),
        "the sea reaches it"
    );
    assert!(
        field
            .cost_at(g.world_to_grid(Vec3::new(1.5, 0.0, 0.5)))
            .is_none(),
        "the shallows do not, for a galleon"
    );
    let route = field
        .route(&g, Vec3::new(8.5, 0.0, 0.5), goal)
        .expect("a route");
    assert!(
        surfaces(&g, &route).iter().all(|s| *s == Surface::Deep),
        "{route:?}"
    );
    assert!(
        FlowField::build_as(&g, goal, LAND).is_none(),
        "no field for soldiers to the open sea"
    );
}

fn spawn(world: &mut World, at: Vec3, agent: NavAgent) -> Entity {
    let e = world.spawn();
    world.add_component(e, Transform::new(at));
    world.add_component(e, Velocity::default());
    world.add_component(e, agent);
    e
}

fn ship(target: Option<Vec3>) -> NavAgent {
    let mut a = NavAgent::new(4.0, 6.0, 1.0)
        .with_travel(Travel::DeepDraught)
        .with_avoidance(3.0, 3.0)
        .with_separation(4.0, 1.5);
    a.target = target;
    a
}

/// Steps the navigation for `seconds`, moving every agent by its velocity, and calls `each` with
/// the world after every frame.
fn sail(world: &mut World, seconds: f32, mut each: impl FnMut(&World)) {
    let dt = 1.0 / 60.0;
    for _ in 0..(seconds / dt) as usize {
        ai_navigation_system(world, dt);
        let moves: Vec<(Entity, Vec3)> = world
            .query::<(Entity, &Velocity)>()
            .iter()
            .map(|(e, v)| (e, v.linear))
            .collect();
        {
            let mut t = world.query_mut::<&mut Transform>();
            for (e, v) in moves {
                t.get_mut(e).unwrap().position += v * dt;
            }
        }
        each(world);
    }
}

fn at(world: &World, e: Entity) -> Vec3 {
    world.query::<&Transform>().get(e).unwrap().position
}

#[test]
fn a_ship_sails_round_the_island_and_never_touches_land() {
    let mut world = World::new();
    world.insert_resource(coast());
    let target = Vec3::new(30.5, 0.0, 0.5);
    let s = spawn(&mut world, Vec3::new(8.5, 0.0, 0.5), ship(Some(target)));
    let mut grounded = Vec::new();
    sail(&mut world, 20.0, |w| {
        let p = at(w, s);
        if !w
            .get_resource::<NavGrid>()
            .unwrap()
            .surface_at_world(p)
            .is_water()
        {
            grounded.push(p);
        }
    });
    assert!(
        grounded.is_empty(),
        "ran aground at {:?}",
        &grounded[..grounded.len().min(3)]
    );
    assert!(
        at(&world, s).distance(target) < 1.5,
        "arrived: {:?}",
        at(&world, s)
    );
}

#[test]
fn ships_on_a_collision_course_pass_each_other() {
    let mut world = World::new();
    world.insert_resource(coast());
    let (west, east) = (Vec3::new(24.5, 0.0, 12.5), Vec3::new(38.5, 0.0, 12.5));
    let a = spawn(&mut world, west, ship(Some(east)));
    let b = spawn(&mut world, east, ship(Some(west)));
    let mut closest = f32::MAX;
    sail(&mut world, 16.0, |w| {
        closest = closest.min(at(w, a).distance(at(w, b)))
    });
    // Two hulls of 3 m: they keep (nearly) their two radii apart.
    assert!(closest > 5.4, "they came within {closest} m");
    assert!(
        at(&world, a).distance(east) < 1.5 && at(&world, b).distance(west) < 1.5,
        "both arrive"
    );
}

#[test]
fn a_ship_by_the_shore_does_not_push_the_soldiers() {
    // A boat moored at the water's edge, its hull reaching 3 m: a soldier standing on the beach a
    // metre from it stays where it stands, and one walking along the beach two metres from it goes
    // straight past. Neither is pushed off nor steers round it: they are not in one element.
    let boat = || {
        NavAgent::new(3.0, 6.0, 1.0)
            .with_travel(Travel::ShallowDraught)
            .with_avoidance(3.0, 3.0)
            .with_separation(4.0, 1.5)
    };
    let moored = Vec3::new(0.5, 0.0, 0.5);

    let mut world = World::new();
    world.insert_resource(coast());
    spawn(&mut world, moored, boat());
    let home = Vec3::new(-0.5, 0.0, 0.5);
    let standing = spawn(&mut world, home, NavAgent::new(3.0, 12.0, 0.4));
    sail(&mut world, 3.0, |_| {});
    assert!(
        at(&world, standing).distance(home) < 0.05,
        "pushed to {:?}",
        at(&world, standing)
    );

    let mut world = World::new();
    world.insert_resource(coast());
    spawn(&mut world, moored, boat());
    let (from, to) = (Vec3::new(-1.5, 0.0, -9.5), Vec3::new(-1.5, 0.0, 9.5));
    let mut walker = NavAgent::new(3.0, 12.0, 0.4);
    walker.target = Some(to);
    let walking = spawn(&mut world, from, walker);
    let mut swerve = 0.0f32;
    sail(&mut world, 10.0, |w| {
        swerve = swerve.max((at(w, walking).x - from.x).abs())
    });
    assert!(
        at(&world, walking).distance(to) < 1.0,
        "the walker arrived: {:?}",
        at(&world, walking)
    );
    assert!(swerve < 0.1, "the walker swerved {swerve} m round the boat");
}

#[test]
fn a_ship_sent_ashore_stops_at_the_water_s_edge() {
    // A target on land is out of a ship's element: its route ends on the nearest water it can be on.
    let mut world = World::new();
    world.insert_resource(coast());
    let s = spawn(
        &mut world,
        Vec3::new(10.5, 0.0, 10.5),
        ship(Some(Vec3::new(3.0, 0.0, 10.5))),
    );
    sail(&mut world, 10.0, |_| {});
    let p = at(&world, s);
    assert_eq!(
        world.get_resource::<NavGrid>().unwrap().surface_at_world(p),
        Surface::Deep,
        "{p:?}"
    );
    assert!(p.x < 6.0, "it came to the edge of the deep water: {p:?}");
}

#[test]
fn a_crowd_at_a_ford_keeps_its_feet_dry_and_boats_in_a_river_keep_off_its_banks() {
    // A river 4 m wide along z = 0, a ford 3 m wide at x 0–3: twelve soldiers in a block cross it,
    // and eight boats sail up the river through it the other way, crowding each other.
    let mut g = NavGrid::centred_on(1.0, 80, 40, Vec3::ZERO);
    g.needs_rebuild = false;
    for x in -40..40 {
        for z in -2..2 {
            let surface = if (0..3).contains(&x) {
                Surface::Ford
            } else {
                Surface::Shallow
            };
            g.set_surface_world(Vec3::new(x as f32 + 0.5, 0.0, z as f32 + 0.5), surface);
        }
    }
    let mut world = World::new();
    world.insert_resource(g);
    for i in 0..12 {
        let (x, z) = ((i % 4) as f32 * 1.2 - 1.0, 8.0 + (i / 4) as f32 * 1.2);
        let mut a = NavAgent::new(3.0, 12.0, 0.4)
            .with_separation(0.8, 1.2)
            .yielding();
        a.target = Some(Vec3::new(x, 0.0, -z));
        spawn(&mut world, Vec3::new(x, 0.0, z), a);
    }
    for i in 0..8 {
        // Yielding, as the soldiers: the first to arrive stands in a river four metres wide.
        let mut a = NavAgent::new(3.5, 8.0, 0.8)
            .with_travel(Travel::ShallowDraught)
            .with_avoidance(0.9, 2.0)
            .with_separation(2.0, 1.2)
            .yielding();
        a.target = Some(Vec3::new(-20.0 - 2.5 * i as f32, 0.0, 0.0));
        spawn(
            &mut world,
            Vec3::new(
                20.0 + 2.0 * (i / 2) as f32,
                0.0,
                if i % 2 == 0 { -1.0 } else { 1.0 },
            ),
            a,
        );
    }
    let mut wrong = 0;
    sail(&mut world, 30.0, |w| {
        let grid = w.get_resource::<NavGrid>().unwrap();
        let ts = w.query::<&Transform>();
        for (e, a) in w.query::<(Entity, &NavAgent)>().iter() {
            if !a
                .travel
                .crosses(grid.surface_at_world(ts.get(e).unwrap().position))
            {
                wrong += 1;
            }
        }
    });
    assert_eq!(wrong, 0, "steps onto ground the agent cannot cross");
    let arrived = world
        .query::<&NavAgent>()
        .iter()
        .filter(|a| a.target.is_none())
        .count();
    assert_eq!(arrived, 20, "everyone got there");
}
