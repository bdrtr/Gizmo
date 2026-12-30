//! Auto-despawn LIFECYCLE components + system.
//!
//! Temporary-entity cleanup like "delete after N seconds" and "delete when it falls below the
//! kill-plane" repeats in ALMOST every game — the demos do it by hand every frame by keeping a
//! `Vec<Entity>`, checking time/position and writing a `despawn` loop. Add one component, run
//! [`LifetimePlugin`], let the engine delete (just like [`Spin`](crate::systems::spin)).
//!
//! ```
//! use gizmo::prelude::*;
//! use gizmo::core::system::System;
//! use gizmo::systems::lifetime::LifetimeSystem;
//!
//! let mut world = World::new();
//!
//! let spark = world.spawn();
//! world.add_component(spark, Transform::new(Vec3::ZERO));
//! world.add_component(spark, DespawnAfter::secs(2.0));
//!
//! let ball = world.spawn();
//! world.add_component(ball, Transform::new(Vec3::new(0.0, -100.0, 0.0)));
//! world.add_component(ball, DespawnBelowY::new(-60.0));
//!
//! // In an application `app.add_plugin(LifetimePlugin)` runs this every frame. It is an exclusive
//! // system — the whole world, alone — so by hand it is `run_mut`, and it despawns there and then.
//! let mut sys = LifetimeSystem;
//! sys.run_mut(&mut world, 1.0);
//! assert!(world.is_alive(spark), "after 1 s the spark is still alive");
//! assert!(!world.is_alive(ball), "the ball below the threshold must be despawned at once");
//!
//! sys.run_mut(&mut world, 1.5); // 2.5 s in all, past 2.0
//! assert!(!world.is_alive(spark), "the expired spark must be despawned");
//! ```

use crate::systems::transform::world_position;
use gizmo_core::world::World;
use gizmo_core::Entity;

/// Automatically despawns the entity after `remaining` seconds. Every frame the system
/// decreases `remaining` by `dt`; when it is ≤ 0 the entity is deleted. (For bullet trails,
/// sparks, confetti, a temporary sound/effect source…)
///
/// # Inert without [`LifetimePlugin`]
///
/// The system that reads this component ships with [`LifetimePlugin`], and that plugin is **not
/// on by default**. Without it the component attaches, nothing reads it and the entity never
/// dies. Since 2026-11-02 the engine **warns** once when that happens ([`warn_if_inert`], from
/// `default_render_pass`); before, nothing did and entities simply accumulated.
///
/// Measured 2026-08-23 while building `demo/src/bin/delayed_commands.rs`: the same scene run
/// with and without the plugin grew 5 → 10 → 15 live entities in one case and drained correctly
/// in the other. It was caught only because that demo ran a hand-built delay queue beside the
/// engine's and could see the two diverge.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct DespawnAfter {
    /// Remaining lifetime (seconds). Can be changed at runtime (e.g. extend the lifetime).
    pub remaining: f32,
}

impl DespawnAfter {
    /// Component that will despawn after `secs` seconds.
    pub fn secs(secs: f32) -> Self {
        Self { remaining: secs }
    }
}

gizmo_core::impl_component!(DespawnAfter);

/// Automatically despawns once the entity's world-y position drops BELOW `y` (kill-plane).
/// Use it instead of hand-tracking cannonballs falling into a chasm/the void, or scattered
/// debris.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct DespawnBelowY {
    /// An entity that drops below this y value is deleted.
    pub y: f32,
}

impl DespawnBelowY {
    /// Component that will despawn once it drops below `y`.
    pub fn new(y: f32) -> Self {
        Self { y }
    }
}

gizmo_core::impl_component!(DespawnBelowY);

/// Despawns entities whose time has run out ([`DespawnAfter`]) or that have crossed the
/// kill-plane ([`DespawnBelowY`]). [`LifetimePlugin`] adds this to the schedule.
///
/// An **exclusive system** ([`System::takes_world_mut`](gizmo_core::system::System::takes_world_mut)):
/// it runs alone with the whole world and despawns there and then. Until 2026-11-16 no scheduled
/// system could hold `&mut World`, so this one reached its components through two `unsafe`
/// `query_unchecked` views and queued its despawns as commands — and did nothing at all in a world
/// without a `CommandQueue`. By hand: [`run_mut`](gizmo_core::system::System::run_mut).
pub struct LifetimeSystem;

impl gizmo_core::system::System for LifetimeSystem {
    fn access_info(&self) -> gizmo_core::system::AccessInfo {
        let mut info = gizmo_core::system::AccessInfo::new();
        info.is_exclusive = true;
        info
    }

    fn run(&mut self, _world: &World, _dt: f32) {
        panic!("LifetimeSystem despawns with `&mut World`: run it through a schedule, or call `run_mut`");
    }

    fn takes_world_mut(&self) -> bool {
        true
    }

    #[tracing::instrument(skip_all, level = "trace", name = "lifetime")]
    fn run_mut(&mut self, world: &mut World, dt: f32) {
        // ── DespawnAfter: the clock runs down; what reaches zero goes. ──
        let mut doomed: Vec<Entity> = Vec::new();
        for (entity, mut d) in world.query_mut::<(Entity, &mut DespawnAfter)>().iter_mut() {
            d.remaining -= dt;
            if d.remaining <= 0.0 {
                doomed.push(entity);
            }
        }
        let despawned_after = doomed.len();

        // ── DespawnBelowY: below the kill-plane goes. ──
        doomed.extend(
            world
                .query::<(Entity, &DespawnBelowY)>()
                .iter()
                .filter(|(e, below)| world_position(world, *e).is_some_and(|at| at.y < below.y))
                .map(|(e, _)| e),
        );
        let despawned_below_y = doomed.len() - despawned_after;

        for entity in doomed {
            world.despawn(entity);
        }
        if despawned_after > 0 || despawned_below_y > 0 {
            tracing::debug!(
                despawned_after,
                despawned_below_y,
                "LifetimeSystem: despawned what ran out of time or fell"
            );
        }
    }
}

/// Adds [`LifetimeSystem`] to the application's schedule → entities with a [`DespawnAfter`] /
/// [`DespawnBelowY`] component are deleted automatically.
pub struct LifetimePlugin;

impl crate::app::Plugin for LifetimePlugin {
    fn build(&self, app: &mut dyn crate::app::AppLike) {
        let app = app.parts_mut();
        app.schedule.add_di_system(
            gizmo_core::system::SystemConfig::new(Box::new(LifetimeSystem)).label("lifetime"),
        );
        app.world.insert_resource(LifetimeActive);
    }
}

/// Marks a world whose lifetime components are read — inserted by [`LifetimePlugin`]. A custom
/// loop that runs [`LifetimeSystem`] itself should insert it too, or [`warn_if_inert`] will say
/// the components are inert.
#[derive(Debug, Clone, Copy, Default)]
pub struct LifetimeActive;

/// Whether `world` holds a [`DespawnAfter`] or [`DespawnBelowY`] that nothing will ever read: one
/// is attached and [`LifetimeActive`] is absent.
pub fn lifetime_components_are_inert(world: &World) -> bool {
    if world.get_resource::<LifetimeActive>().is_some() {
        return false;
    }
    let any = |found: Option<bool>| found.unwrap_or(false);
    any(Some(!world.query::<&DespawnAfter>().is_empty()))
        || any(Some(!world.query::<&DespawnBelowY>().is_empty()))
}

/// Logs one warning, once per world, when [`lifetime_components_are_inert`]: entities carrying
/// `DespawnAfter` / `DespawnBelowY` would otherwise pile up in silence — measured 5 → 10 → 15 in
/// `delayed_commands`. Called by `default_render_pass` every frame; costs a resource lookup once
/// it has warned.
pub fn warn_if_inert(world: &mut World) {
    #[derive(Clone, Copy)]
    struct Warned;
    if world.get_resource::<Warned>().is_some() || !lifetime_components_are_inert(world) {
        return;
    }
    world.insert_resource(Warned);
    tracing::warn!(
        "[Lifetime] an entity carries DespawnAfter / DespawnBelowY, but LifetimePlugin is not \
         installed: nothing will despawn it. Add `.add_plugin(LifetimePlugin)` to the app."
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_core::system::System;
    use gizmo_math::Vec3;
    use gizmo_physics_core::Transform;

    /// No `CommandQueue`: the system despawns with the world it is handed, and needs none.
    fn world_with_commands() -> World {
        World::new()
    }

    /// A lifetime component with nothing to read it is reported; with the plugin's marker, or with
    /// no such component, it is not.
    #[test]
    fn an_unread_lifetime_component_is_reported() {
        let mut world = world_with_commands();
        assert!(
            !lifetime_components_are_inert(&world),
            "no component, nothing to report"
        );
        let e = world.spawn();
        world.add_component(e, DespawnAfter::secs(1.0));
        assert!(
            lifetime_components_are_inert(&world),
            "attached and nothing reads it"
        );
        world.insert_resource(LifetimeActive);
        assert!(
            !lifetime_components_are_inert(&world),
            "the plugin's marker says it is read"
        );
        world.remove_resource::<LifetimeActive>();
        world.despawn(e);
        let b = world.spawn();
        world.add_component(b, DespawnBelowY::new(-10.0));
        assert!(
            lifetime_components_are_inert(&world),
            "the kill-plane counts too"
        );
    }

    /// Installing the plugin is what silences the warning: it must leave its marker behind.
    #[test]
    fn the_plugin_marks_the_world() {
        let app = crate::app::headless::App::<()>::new("lifetime", 1, 1).add_plugin(LifetimePlugin);
        assert!(app.world.get_resource::<LifetimeActive>().is_some());
    }

    /// **Through the plugin, in a schedule**: the app loop runs it as the exclusive system it is, and
    /// an entity whose time is up is gone the frame after.
    #[test]
    fn the_plugin_despawns_through_the_schedule() {
        let gone = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = gone.clone();
        let frames = std::sync::atomic::AtomicU32::new(0);
        let result = crate::app::headless::App::<gizmo_core::Entity>::new("lifetime", 1, 1)
            .add_plugin(LifetimePlugin)
            .set_setup(|world| {
                let e = world.spawn();
                world.add_component(e, DespawnAfter::secs(0.0));
                e
            })
            .set_update(move |world, &mut e, _| {
                let n = frames.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if !world.is_alive(e) || n > 1000 {
                    seen.store(!world.is_alive(e), std::sync::atomic::Ordering::SeqCst);
                    world.insert_resource(gizmo_core::window::AppExit);
                }
            })
            .run();
        assert!(result.is_ok());
        assert!(
            gone.load(std::sync::atomic::Ordering::SeqCst),
            "the plugin's system never despawned it"
        );
    }

    /// The plane is in the world: what hangs a metre under a balloon at 50 m has not fallen below it,
    /// and what stands on a sunken deck has.
    #[test]
    fn the_kill_plane_is_the_worlds_for_a_child() {
        use gizmo_core::hierarchy::HierarchyExt;
        let mut world = world_with_commands();
        let [basket, crew] = [(50.0, -1.0), (-30.0, 1.0)].map(|(parent, child)| {
            let up = world.spawn_bundle((Transform::new(Vec3::Y * parent),));
            let on = world.spawn_bundle((Transform::new(Vec3::Y * child), DespawnBelowY::new(0.0)));
            world.add_child(up, on);
            on
        });
        LifetimeSystem.run_mut(&mut world, 0.1);
        assert!(world.is_alive(basket) && !world.is_alive(crew));
    }

    #[test]
    fn despawn_after_removes_entity_when_timer_elapses() {
        let mut world = world_with_commands();
        let e = world.spawn();
        world.add_component(e, Transform::new(Vec3::ZERO));
        world.add_component(e, DespawnAfter::secs(0.1));

        let mut sys = LifetimeSystem;

        // 0.05 s: henüz canlı.
        sys.run_mut(&mut world, 0.05);
        assert!(world.is_alive(e), "0.05s'de hâlâ canlı olmalı");

        // +0.1 s → toplam 0.15 > 0.1: silinmeli.
        sys.run_mut(&mut world, 0.1);
        assert!(!world.is_alive(e), "süre dolunca despawn edilmeli");
    }

    #[test]
    fn despawn_below_y_removes_fallen_entity() {
        let mut world = world_with_commands();

        let above = world.spawn();
        world.add_component(above, Transform::new(Vec3::new(0.0, 5.0, 0.0)));
        world.add_component(above, DespawnBelowY::new(-60.0));

        let fallen = world.spawn();
        world.add_component(fallen, Transform::new(Vec3::new(0.0, -100.0, 0.0)));
        world.add_component(fallen, DespawnBelowY::new(-60.0));

        let mut sys = LifetimeSystem;
        sys.run_mut(&mut world, 0.016);

        assert!(world.is_alive(above), "eşiğin üstündeki korunmalı");
        assert!(!world.is_alive(fallen), "eşiğin altındaki silinmeli");
    }
}
