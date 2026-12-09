//! Light flotation for fleets: hulls that ride a swell without being simulated, and the change to
//! full physics when one sinks.
//!
//! A strategy game moves its ships itself — a navigation agent, a fixed simulation step — and
//! wants fifty of them on the screen, so each hull cannot be a rigid body in a
//! [`FluidZone`](gizmo_physics_rigid::world::FluidZone). An [`Afloat`] hull is kinematic: every
//! frame [`afloat_system`] reads the swell under its bow, its stern and both sides at that moment
//! and sets the hull's height, pitch and roll from them, keeping the heading the game gave it. It
//! costs a few sines a hull, holds no state, and the same position and time always give the same
//! pose.
//!
//! When a ship goes down the game calls [`begin_sinking`]: the hull becomes a dynamic box in the
//! world's water, floating at first as its [`SinkSpec`] says, and a [`Sinking`] component lets the
//! water in at a point toward the bow over its flood time — [`sinking_system`], every physics step
//! — until it weighs more than the water it displaces and goes down, by the head. The fluid zone's
//! own buoyancy and drag do the rest: it lists, slows, and sinks at the pace the water allows.

use gizmo_core::component::{Component, IsDeleted};
use gizmo_core::entity::Entity;
use gizmo_core::query::Without;
use gizmo_core::world::World;
use gizmo_math::{Quat, Vec3};
use gizmo_physics_core::{Collider, Transform};
use gizmo_physics_rigid::components::{RigidBody, Velocity};
use gizmo_physics_rigid::world::PhysicsWorld;

/// A swell: a main train of waves and a smaller cross train, the sum of two sines.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Swell {
    /// The main train's amplitude, metres; the cross train's is half of it.
    pub height: f32,
    /// Crest to crest, metres.
    pub length: f32,
    /// Seconds between crests passing a point.
    pub period: f32,
    /// Which way the main train travels, radians about +Y from +X.
    pub heading: f32,
}

impl Swell {
    /// A swell of `height` metres, `length` metres crest to crest, a crest every `period` seconds,
    /// travelling toward +X.
    #[must_use]
    pub fn new(height: f32, length: f32, period: f32) -> Self {
        Self {
            height,
            length,
            period,
            heading: 0.0,
        }
    }

    /// The same swell travelling at `heading` radians about +Y from +X.
    #[must_use]
    pub fn with_heading(mut self, heading: f32) -> Self {
        self.heading = heading;
        self
    }

    /// How far above the still water the surface stands at `(x, z)` at `time` seconds.
    #[must_use]
    pub fn surface(&self, x: f32, z: f32, time: f32) -> f32 {
        let tau = std::f32::consts::TAU;
        let k = tau / self.length.max(1e-3);
        let w = tau / self.period.max(1e-3);
        let (s, c) = self.heading.sin_cos();
        let along = x * c + z * s;
        // The cross train: shorter, faster, turned 0.6 rad off the main one.
        let (s2, c2) = (self.heading + 0.6).sin_cos();
        let across = x * c2 + z * s2;
        self.height * (k * along - w * time).sin()
            + 0.5 * self.height * (1.6 * k * across - 1.3 * w * time + 1.0).sin()
    }
}

impl Default for Swell {
    /// A light sea: 0.25 m, 14 m crest to crest, every 5 s.
    fn default() -> Self {
        Self::new(0.25, 14.0, 5.0)
    }
}

/// A hull that rides the swell — see the [module](self).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Afloat {
    /// The still water's height, metres.
    pub water_y: f32,
    /// How far below the waterline the hull's origin sits, metres (negative: above it).
    pub draft: f32,
    /// Bow to stern, metres: where the swell is read fore and aft.
    pub length: f32,
    /// Side to side, metres: where it is read port and starboard.
    pub beam: f32,
    /// The most it pitches or rolls, radians.
    pub max_tilt: f32,
    /// The sea it rides.
    pub swell: Swell,
}

impl Afloat {
    /// A hull `length` by `beam` metres on still water at `water_y`, its origin on the waterline,
    /// on the default [`Swell`], tilting at most 12°.
    #[must_use]
    pub fn new(water_y: f32, length: f32, beam: f32) -> Self {
        Self {
            water_y,
            draft: 0.0,
            length,
            beam,
            max_tilt: 12f32.to_radians(),
            swell: Swell::default(),
        }
    }

    /// The same, its origin `draft` metres below the waterline.
    #[must_use]
    pub fn with_draft(mut self, draft: f32) -> Self {
        self.draft = draft;
        self
    }

    /// The same on `swell`.
    #[must_use]
    pub fn with_swell(mut self, swell: Swell) -> Self {
        self.swell = swell;
        self
    }

    /// The same, tilting at most `radians`.
    #[must_use]
    pub fn with_max_tilt(mut self, radians: f32) -> Self {
        self.max_tilt = radians;
        self
    }

    /// Where a hull at `position` facing as `rotation` does (forward −Z; only its heading counts)
    /// rides at `time`: its position with the height set, and its rotation — the heading kept,
    /// pitched to the slope between bow and stern and rolled to the one between its sides.
    #[must_use]
    pub fn pose(&self, position: Vec3, rotation: Quat, time: f32) -> (Vec3, Quat) {
        let ahead = rotation * Vec3::NEG_Z;
        let forward = Vec3::new(ahead.x, 0.0, ahead.z)
            .try_normalize()
            .unwrap_or(Vec3::NEG_Z);
        let right = Vec3::new(-forward.z, 0.0, forward.x);
        let at = |p: Vec3| self.swell.surface(p.x, p.z, time);
        let (half_length, half_beam) = (self.length * 0.5, self.beam * 0.5);
        let (bow, stern) = (
            at(position + forward * half_length),
            at(position - forward * half_length),
        );
        let (starboard, port) = (
            at(position + right * half_beam),
            at(position - right * half_beam),
        );
        let heave = (bow + stern + starboard + port + at(position)) / 5.0;
        let limit = self.max_tilt.max(0.0);
        let pitch = (bow - stern)
            .atan2(self.length.max(1e-3))
            .clamp(-limit, limit);
        let roll = (starboard - port)
            .atan2(self.beam.max(1e-3))
            .clamp(-limit, limit);
        let yaw = (-forward.x).atan2(-forward.z);
        let rotation =
            Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch) * Quat::from_rotation_z(roll);
        (
            Vec3::new(position.x, self.water_y - self.draft + heave, position.z),
            rotation,
        )
    }
}

impl Component for Afloat {}

/// Sets every [`Afloat`] hull's height and tilt for `time` seconds — see the [module](self). Call
/// it once a frame, after the game has moved its ships and before they are drawn.
pub fn afloat_system(world: &mut World, time: f32) {
    let mut hulls = world.query_mut::<(&mut Transform, &Afloat)>();
    for (mut t, afloat) in hulls.iter_mut() {
        let (position, rotation) = afloat.pose(t.position, t.rotation, time);
        t.position = position;
        t.rotation = rotation;
    }
}

/// How a hull goes down: what it weighs first, how much water it takes in, how fast, and where.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct SinkSpec {
    /// The hull's own weight as a share of the water it would displace whole: below 1 it floats
    /// at first (0.45: a little under half its depth).
    pub hull: f32,
    /// The water it takes in by the end, as the same share: `hull + flood` above 1 sinks it.
    pub flood: f32,
    /// Seconds the water takes to come in.
    pub flood_time: f32,
    /// Where the water collects, in the hull's own frame, as a share of its half extents: toward
    /// the bow and low (forward −Z) sends it down by the head.
    pub flood_point: Vec3,
    /// A turn to start it listing, radians a second about its own axes.
    pub kick: Vec3,
}

impl Default for SinkSpec {
    /// Floats at 0.45, takes in its own displacement over 6 s at the bow, a slow roll to starboard.
    fn default() -> Self {
        Self {
            hull: 0.45,
            flood: 1.0,
            flood_time: 6.0,
            flood_point: Vec3::new(0.0, -0.5, -0.7),
            kick: Vec3::new(0.0, 0.0, -0.15),
        }
    }
}

/// A hull taking in water — see [`begin_sinking`].
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Sinking {
    /// Seconds since it began.
    pub elapsed: f32,
    /// Seconds the water takes to come in.
    pub flood_time: f32,
    /// Kilograms of water it holds by the end.
    pub flood_mass: f32,
    /// Where that water collects, in the hull's own frame, metres.
    pub flood_point: Vec3,
}

impl Sinking {
    /// Kilograms of water it holds now.
    #[must_use]
    pub fn flooded(&self) -> f32 {
        self.flood_mass * (self.elapsed / self.flood_time.max(1e-3)).clamp(0.0, 1.0)
    }
}

impl Component for Sinking {}

/// Hands the hull `entity` — `half_extents` its box, in its own frame — to the world's water to
/// sink as `spec` says: it stops riding the swell ([`Afloat`] is taken off) and becomes a dynamic
/// box (its own collider, body and velocity) with a [`Sinking`] that floods it. The water's density
/// is read under the hull's keel: `false`, and nothing changes, when that is in no fluid zone.
pub fn begin_sinking(
    world: &mut World,
    entity: Entity,
    half_extents: Vec3,
    spec: SinkSpec,
) -> bool {
    let Some(t) = world.get::<Transform>(entity).copied() else {
        return false;
    };
    // Read at its keel: a hull floating high has its origin above the waterline.
    let keel = t.position - Vec3::Y * half_extents.y;
    let Some(density) = world
        .get_resource::<PhysicsWorld>()
        .and_then(|p| p.water_at(keel).map(|w| w.density))
    else {
        return false;
    };
    let collider = Collider::box_collider(half_extents);
    let displaced = collider.volume() * density;
    let mut body = RigidBody::new(displaced * spec.hull.max(0.01), true);
    body.update_inertia_from_collider(&collider);
    world.remove_component::<Afloat>(entity);
    world.add_component(entity, collider);
    world.add_component(entity, body);
    world.add_component(
        entity,
        Velocity::new(Vec3::ZERO).with_angular(t.rotation * spec.kick),
    );
    world.add_component(
        entity,
        Sinking {
            elapsed: 0.0,
            flood_time: spec.flood_time,
            flood_mass: displaced * spec.flood.max(0.0),
            flood_point: spec.flood_point * half_extents,
        },
    );
    true
}

/// Floods every [`Sinking`] hull one step of `dt` seconds: the weight of the water in it, pulling
/// down at its flood point, added to its velocity as the step's impulse.
pub fn sinking_system(world: &World, dt: f32) {
    let gravity = world
        .get_resource::<PhysicsWorld>()
        .map_or(Vec3::new(0.0, -9.81, 0.0), |p| p.integrator.gravity);
    // SAFETY: an exclusive system — the scheduler runs a `fn(&World, f32)` alone, so nothing else
    // holds a view of these components while this one does; `PhysicsWorld` is a resource and was
    // read and released above.
    let mut hulls = unsafe {
        world.query_filtered_unchecked::<(&mut Sinking, &Transform, &mut Velocity, &mut RigidBody), Without<IsDeleted>>()
    };
    for (mut sinking, t, mut velocity, mut body) in hulls.iter_mut() {
        if !body.is_dynamic() {
            continue;
        }
        sinking.elapsed += dt;
        let force = gravity * sinking.flooded();
        if force == Vec3::ZERO {
            continue;
        }
        let torque = (t.rotation * sinking.flood_point).cross(force);
        body.wake_up();
        velocity.linear += force * (body.inv_mass() * dt);
        velocity.angular += body.inv_world_inertia_tensor(t.rotation) * torque * dt;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_physics_rigid::world::{FluidZone, ZoneShape};

    fn sea() -> PhysicsWorld {
        let mut p = PhysicsWorld::new().with_gravity(Vec3::new(0.0, -9.81, 0.0));
        p.fluid_zones.push(FluidZone {
            shape: ZoneShape::Box {
                min: Vec3::new(-50.0, -40.0, -50.0),
                max: Vec3::new(50.0, 0.0, 50.0),
            },
            density: 1000.0,
            linear_drag: 400.0,
            quadratic_drag: 400.0,
            ..Default::default()
        });
        p
    }

    #[test]
    fn a_hull_keeps_its_heading_and_follows_the_swell() {
        let hull = Afloat::new(0.0, 12.0, 4.0).with_draft(0.5);
        let heading = Quat::from_rotation_y(0.8);
        let mut heights = Vec::new();
        for i in 0..100 {
            let time = i as f32 * 0.1;
            let (p, r) = hull.pose(Vec3::new(3.0, 7.0, -2.0), heading, time);
            assert_eq!((p.x, p.z), (3.0, -2.0), "it stays where the game put it");
            let ahead = r * Vec3::NEG_Z;
            let level = Vec3::new(ahead.x, 0.0, ahead.z).normalize();
            assert!(
                level.distance(heading * Vec3::NEG_Z) < 1e-4,
                "the heading kept: {level}"
            );
            let up = r * Vec3::Y;
            assert!(
                up.angle_between(Vec3::Y) <= hull.max_tilt * 1.5 + 1e-4,
                "tilted no more than it may"
            );
            heights.push(p.y);
            // Again from the pose it was given: the same answer (the system runs every frame).
            let (p2, r2) = hull.pose(p, r, time);
            let same = |a: Quat, b: Quat| {
                (a * Vec3::NEG_Z).distance(b * Vec3::NEG_Z) < 1e-5
                    && (a * Vec3::Y).distance(b * Vec3::Y) < 1e-5
            };
            assert!(
                p2.distance(p) < 1e-5 && same(r2, r),
                "a pose read again stays"
            );
        }
        let (lo, hi) = heights
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), &h| (a.min(h), b.max(h)));
        assert!(hi - lo > 0.1, "it rises and falls: {lo}..{hi}");
        assert!(
            lo > -0.5 - 0.4 && hi < -0.5 + 0.4,
            "about its draft below the still water"
        );
    }

    #[test]
    fn a_still_sea_holds_a_hull_level_on_its_draft() {
        let hull = Afloat::new(1.0, 10.0, 3.0)
            .with_draft(0.4)
            .with_swell(Swell::new(0.0, 14.0, 5.0));
        let (p, r) = hull.pose(Vec3::ZERO, Quat::IDENTITY, 3.0);
        assert!((p.y - 0.6).abs() < 1e-6);
        assert!(
            (r * Vec3::Y).distance(Vec3::Y) < 1e-6
                && (r * Vec3::NEG_Z).distance(Vec3::NEG_Z) < 1e-6
        );
    }

    #[test]
    fn the_system_rides_every_hull() {
        let mut world = World::new();
        let hull = Afloat::new(0.0, 10.0, 3.0);
        let e = world.spawn_bundle((Transform::new(Vec3::new(5.0, 3.0, 1.0)), hull));
        afloat_system(&mut world, 2.0);
        let t = *world.get::<Transform>(e).unwrap();
        assert_eq!(
            t.position,
            hull.pose(Vec3::new(5.0, 3.0, 1.0), Quat::IDENTITY, 2.0).0
        );
    }

    #[test]
    fn a_hull_out_of_the_water_does_not_begin_to_sink() {
        let mut world = World::new();
        world.insert_resource(sea());
        let e = world.spawn_bundle((
            Transform::new(Vec3::new(80.0, 0.0, 0.0)),
            Afloat::new(0.0, 10.0, 3.0),
        ));
        assert!(!begin_sinking(
            &mut world,
            e,
            Vec3::new(1.5, 1.0, 5.0),
            SinkSpec::default()
        ));
        assert!(world.get::<Afloat>(e).is_some());
    }

    #[test]
    fn flooding_pulls_down_at_the_bow() {
        let mut world = World::new();
        world.insert_resource(sea());
        let e = world.spawn_bundle((
            Transform::new(Vec3::new(0.0, -0.1, 0.0)),
            Afloat::new(0.0, 10.0, 3.0),
        ));
        let spec = SinkSpec {
            kick: Vec3::ZERO,
            ..SinkSpec::default()
        };
        assert!(begin_sinking(&mut world, e, Vec3::new(1.5, 1.0, 5.0), spec));
        assert!(
            world.get::<Afloat>(e).is_none(),
            "it rides the swell no more"
        );
        for _ in 0..60 {
            sinking_system(&world, 1.0 / 60.0);
        }
        let s = *world.get::<Sinking>(e).unwrap();
        assert!((s.elapsed - 1.0).abs() < 1e-3);
        let v = *world.get::<Velocity>(e).unwrap();
        assert!(v.linear.y < 0.0, "pulled down: {:?}", v.linear);
        // Bow down: forward (−Z) tips toward −Y, a negative turn about +X.
        assert!(v.angular.x < 0.0, "by the head: {:?}", v.angular);
    }
}
