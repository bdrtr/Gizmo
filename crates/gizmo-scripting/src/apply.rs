//! Applying a script's commands to the world.
//!
//! What a script asks for is queued ([`CommandQueue`](crate::CommandQueue)) and applied here, at
//! a point of the frame the host chooses
//! ([`ScriptEngine::flush_commands`](crate::ScriptEngine::flush_commands)).
//! What this crate cannot apply itself — scenes, dialogue, races, the camera, sounds, colours,
//! vehicles — is handed back to the host.

use crate::commands::ScriptCommand;
use gizmo_core::Entity;
use gizmo_core::World;
use tracing::trace;

/// Runs `edit` on the `T` of entity `id`, and returns the entity it edited. A command for an entity
/// that is gone, or that has no `T`, is dropped — the second said so at trace level.
fn edit<T: gizmo_core::component::Component>(
    world: &mut World,
    id: u32,
    command: &str,
    edit: impl FnOnce(&mut T),
) -> Option<Entity> {
    let entity = world.entity(id)?;
    let mut components = world.query_mut::<&mut T>();
    let Some(mut component) = components.get_mut(entity) else {
        trace!(
            entity = %entity,
            command,
            component = std::any::type_name::<T>(),
            "[Scripting] hedefte bileşen yok, komut atlandı"
        );
        return None;
    };
    edit(&mut component);
    Some(entity)
}

/// Adds `component` to entity `id`; a command for an entity that is gone is dropped, at trace
/// level.
fn add_to<T: gizmo_core::component::Component>(
    world: &mut World,
    id: u32,
    command: &str,
    component: T,
) {
    match world.entity(id) {
        Some(e) => world.add_component(e, component),
        None => trace!(entity = %id, command, "[Scripting] entity bulunamadı, komut atlandı"),
    }
}

/// `ApplyForce` and `ApplyImpulse`: adds `delta(mass)` to the linear velocity of a body with a
/// mass, giving it a `Velocity` first when it has none so the push is not lost, and wakes it.
fn add_velocity(
    world: &mut World,
    id: u32,
    command: &str,
    delta: impl FnOnce(f32) -> gizmo_math::Vec3,
) {
    use gizmo_physics_rigid::components::{RigidBody, Velocity};
    let Some(id) = world.entity(id) else { return };
    let Some(mass) = world.query::<&RigidBody>().get(id).map(|rb| rb.mass) else {
        trace!(entity = %id, command, "[Scripting] hedefte RigidBody yok, yok sayıldı");
        return;
    };
    if mass > 0.0 {
        let delta = delta(mass);
        if world.query::<&Velocity>().get(id).is_none() {
            if let Some(e) = world.live(id) {
                world.add_component(e, Velocity::new(gizmo_math::Vec3::ZERO));
            }
        }
        {
            let mut velocities = world.query_mut::<&mut Velocity>();
            if let Some(mut v) = velocities.get_mut(id) {
                v.linear += delta;
            }
        }
        wake_after_velocity_write(world, id);
    }
}

/// `AddRigidBody`: the body, and a `Velocity` so it can move.
fn add_rigid_body(world: &mut World, id: u32, mass: f32, use_gravity: bool) {
    let Some(id) = world.entity(id) else { return };
    let Some(e) = world.live(id) else {
        trace!(entity = %id, "[Scripting] AddRigidBody: entity bulunamadı, komut atlandı");
        return;
    };
    world.add_component(
        e,
        gizmo_physics_rigid::components::RigidBody::new(mass, use_gravity),
    );
    if world
        .query::<&gizmo_physics_rigid::components::Velocity>()
        .get(id)
        .is_none()
    {
        world.add_component(
            e,
            gizmo_physics_rigid::components::Velocity::new(gizmo_math::Vec3::ZERO),
        );
    }
}

/// Wakes the body a script just wrote a velocity to.
///
/// Required, not defensive. `PhysicsWorld::sync_bodies` **drops** a velocity written to a sleeping
/// dynamic body, because storing one makes a stale impulse: nothing reads it while the body
/// sleeps, and whatever wakes the body later applies it in full. `RigidBody::wake_up`'s own doc
/// states the contract — change a velocity, wake the body — and these four commands were the
/// scripting half of the engine ignoring it. A script that pushed a settled crate saw nothing
/// happen, and then saw the crate leap when something unrelated disturbed the stack.
///
/// Called after the `Velocity` borrow is released, because this takes its own on `RigidBody`.
fn wake_after_velocity_write(world: &mut World, id: Entity) {
    let mut rbs = world.query_mut::<&mut gizmo_physics_rigid::components::RigidBody>();
    if let Some(mut rb) = rbs.get_mut(id) {
        rb.wake_up();
    }
}

/// Applies one command to the World, or hands it back (`Some`) when it is not this crate's to
/// apply: the scene, dialogue, race, camera and vehicle commands, which the host flushing them
/// applies. A command for an entity that is gone is dropped.
/// The rotation that turns an entity's front, `−Z`, along `direction`, `+Y` kept up and no roll —
/// how a camera and a light are aimed (`Camera::front` is `rotation * −Z`, and so is a light's
/// direction). `None` for a zero or non-finite direction, which has no angle.
///
/// Straight up or down, `+Y` cannot be up; the top of the view is then toward `−Z` looking down and
/// `+Z` looking up, which is where the renderer's `Camera::looking_at` puts it (it keeps the yaw of
/// `−Z`). The facade's tests hold the two to each other.
fn facing(direction: gizmo_math::Vec3) -> Option<gizmo_math::Quat> {
    use gizmo_math::{Quat, Vec3};
    let forward = direction.normalize_or_zero();
    if forward == Vec3::ZERO || !forward.is_finite() {
        return None;
    }
    let up = if forward.cross(Vec3::Y).length_squared() < 1e-8 {
        Vec3::Z * forward.y.signum()
    } else {
        Vec3::Y
    };
    // `look_to_rh` is the VIEW rotation — world into the eye's frame; the entity's is its inverse.
    Some(Quat::look_to_rh(forward, up).inverse())
}

pub(crate) fn apply(world: &mut World, cmd: ScriptCommand, dt: f32) -> Option<ScriptCommand> {
    use gizmo_physics_core::components::FighterController;
    use gizmo_physics_core::Transform;
    use gizmo_physics_rigid::components::Velocity;
    match cmd {
        ScriptCommand::SetPosition(id, pos) => {
            edit::<Transform>(world, id, "SetPosition", |t| t.position = pos);
        }
        ScriptCommand::SetRotation(id, rot) => {
            edit::<Transform>(world, id, "SetRotation", |t| t.rotation = rot);
        }
        ScriptCommand::SetScale(id, scale) => {
            edit::<Transform>(world, id, "SetScale", |t| t.scale = scale);
        }
        ScriptCommand::LookAt(id, target) => {
            edit::<Transform>(world, id, "LookAt", |t| match facing(target - t.position) {
                Some(rotation) => t.rotation = rotation,
                None => trace!(
                    entity = %id,
                    "[Scripting] look_at: hedef varlığın kendi yerinde, dönülmedi"
                ),
            });
        }
        ScriptCommand::SetVelocity(id, vel) => {
            if let Some(e) = edit::<Velocity>(world, id, "SetVelocity", |v| v.linear = vel) {
                wake_after_velocity_write(world, e);
            }
        }
        ScriptCommand::SetAngularVelocity(id, ang_vel) => {
            if let Some(e) =
                edit::<Velocity>(world, id, "SetAngularVelocity", |v| v.angular = ang_vel)
            {
                wake_after_velocity_write(world, e);
            }
        }
        ScriptCommand::ApplyForce(id, force) => {
            add_velocity(world, id, "ApplyForce", |mass| force * (1.0 / mass) * dt);
        }
        ScriptCommand::ApplyImpulse(id, impulse) => {
            add_velocity(world, id, "ApplyImpulse", |mass| impulse * (1.0 / mass));
        }
        ScriptCommand::AddRigidBody {
            id,
            mass,
            use_gravity,
        } => add_rigid_body(world, id, mass, use_gravity),
        ScriptCommand::AddBoxCollider { id, hx, hy, hz } => {
            add_to(
                world,
                id,
                "AddBoxCollider",
                gizmo_physics_core::Collider::aabb(gizmo_math::Vec3::new(hx, hy, hz)),
            );
        }
        ScriptCommand::AddSphereCollider { id, radius } => {
            add_to(
                world,
                id,
                "AddSphereCollider",
                gizmo_physics_core::Collider::sphere(radius),
            );
        }
        ScriptCommand::SetColliderMaterial {
            id,
            friction,
            restitution,
        } => {
            edit::<gizmo_physics_core::Collider>(world, id, "SetColliderMaterial", |c| {
                if friction.is_finite() {
                    let f = friction.max(0.0);
                    c.material.static_friction = f;
                    c.material.dynamic_friction = f;
                }
                if restitution.is_finite() {
                    c.material.restitution = restitution.clamp(0.0, 1.0);
                }
            });
        }

        // The three vehicle commands used to be matched here with empty bodies: a script could
        // call them, they queued, and they vanished without a word. Applying them properly
        // needs `VehicleController`, which lives in `gizmo-physics-dynamics` and is not a
        // dependency of this crate — adding one to reach three commands is the wrong trade,
        // and the host that flushes these does have it. So they fall through to `unhandled`
        // like everything else this crate cannot apply itself, and the host is told.
        ScriptCommand::SpawnReserved {
            entity,
            name,
            position,
            prefab,
        } => {
            // Freed between the reservation and now (a `destroy` queued before this
            // flush cannot do it — it comes after in the queue — but a host could).
            if !world.is_alive(entity) {
                return None;
            }
            world.flush_spawn(entity);
            world.add_component(entity, gizmo_core::EntityName::new(&name));
            world.add_component(entity, Transform::new(position));
            if let Some(key) = prefab {
                world.add_component(entity, gizmo_core::PrefabRequest(key));
            }
        }
        ScriptCommand::SetMesh(id, key) => {
            if let Some(e) = world.get_entity(id) {
                world.add_component(e, gizmo_core::component::MeshSource(key));
            } else {
                trace!(entity = %id, "[Scripting] SetMesh: no such entity, skipped");
            }
        }
        ScriptCommand::DestroyEntity(id) => {
            world.despawn_by_id(id);
        }
        ScriptCommand::SetEntityName(id, name) => {
            edit::<gizmo_core::EntityName>(world, id, "SetEntityName", |n| n.0 = name);
        }
        ScriptCommand::PlayAnimation {
            id,
            name,
            blend,
            loop_anim,
        } => {
            edit::<gizmo_animation::skeletal::AnimationPlayer>(
                world,
                id,
                "PlayAnimation",
                |player| {
                    player.play_animation_by_name(&name, blend, loop_anim);
                },
            );
        }
        ScriptCommand::SetAnimationSpeed(id, speed) => {
            edit::<gizmo_animation::skeletal::AnimationPlayer>(
                world,
                id,
                "SetAnimationSpeed",
                |player| player.speed = speed,
            );
        }
        ScriptCommand::AddNavAgent(id) => {
            add_to(
                world,
                id,
                "AddNavAgent",
                gizmo_ai::components::NavAgent::default(),
            );
        }
        ScriptCommand::SetAiTarget(id, target) => {
            edit::<gizmo_ai::components::NavAgent>(world, id, "SetAiTarget", |agent| {
                agent.set_target(target)
            });
        }
        ScriptCommand::ClearAiTarget(id) => {
            // Must clear the TARGET, not just the path — clearing only the path leaves target
            // set, so ai_navigation_system recomputes and keeps going.
            edit::<gizmo_ai::components::NavAgent>(world, id, "ClearAiTarget", |agent| {
                agent.clear_target()
            });
        }
        ScriptCommand::SetFighterMove {
            id,
            name,
            startup,
            active,
            recovery,
            damage,
            hitstun,
            hitstop,
        } => {
            edit::<FighterController>(world, id, "SetFighterMove", |fighter| {
                let mut frame_data = gizmo_physics_core::components::fighter::FrameData::default();
                frame_data.startup = startup;
                frame_data.active = active;
                frame_data.recovery = recovery;
                frame_data.damage = damage;
                frame_data.hitstun = hitstun;
                frame_data.hitstop = hitstop;
                let mut combat_move =
                    gizmo_physics_core::components::fighter::CombatMove::default();
                combat_move.name = name;
                combat_move.frame_data = frame_data;
                // `start_move`, not three assignments: it also forgets who the previous move
                // had already hit, which is what lets the new one connect at all.
                fighter.start_move(combat_move);
            });
        }
        ScriptCommand::SetFighterHealth(id, health) => {
            edit::<FighterController>(world, id, "SetFighterHealth", |fighter| {
                fighter.health = health
            });
        }
        ScriptCommand::ApplyHitstop(id, frames) => {
            edit::<FighterController>(world, id, "ApplyHitstop", |fighter| {
                fighter.apply_hitstop(frames)
            });
        }
        ScriptCommand::ApplyHitstun(id, frames) => {
            edit::<FighterController>(world, id, "ApplyHitstun", |fighter| {
                fighter.apply_hitstun(frames)
            });
        }
        // The scene, dialogue, race and camera commands used to be matched here by an
        // arm whose body was empty and whose comment said they would "already appear in
        // unhandled". They could not: this arm consumed them, so the `other` catch-all
        // below never saw them and the host was never told. Deleting the arm is the whole
        // fix — they now fall through and are returned, which is what the comment claimed.
        other => return Some(other),
    }
    None
}

#[cfg(test)]
mod tests {
    use crate::{ScriptCommand, ScriptEngine};
    use gizmo_core::World;
    use gizmo_math::{Quat, Vec3};
    use gizmo_physics_core::{Collider, ColliderShape, Transform};
    use gizmo_physics_rigid::components::{RigidBody, Velocity};

    /// Regression: with a RigidBody but no Velocity, ApplyForce must not vanish silently — a
    /// Velocity is created and the acceleration applied.
    #[test]
    fn apply_force_creates_velocity_when_missing() {
        let engine = ScriptEngine::new();
        let mut world = World::new();

        let entity = world.spawn();
        world.add_component(entity, RigidBody::new(2.0, false));
        // Kasıtlı olarak Velocity EKLENMEDİ.
        assert!(world.query::<&Velocity>().get(entity).is_none());

        engine.command_queue().push(ScriptCommand::ApplyForce(
            entity.id(),
            Vec3::new(4.0, 0.0, 0.0),
        ));

        let dt = 0.5_f32;
        engine.flush_commands(&mut world, dt);

        let vels = world.query::<&Velocity>();
        let v = vels
            .get(entity)
            .expect("Velocity ApplyForce tarafından oluşturulmalıydı");
        // accel = force/mass = 4/2 = 2; dv = accel*dt = 2*0.5 = 1.0
        assert!(
            (v.linear.x - 1.0).abs() < 1e-5,
            "x hızı yanlış: {}",
            v.linear.x
        );
    }

    /// Regression: with a RigidBody but no Velocity, ApplyImpulse must not vanish silently — a
    /// Velocity is created and the delta-v applied.
    #[test]
    fn apply_impulse_creates_velocity_when_missing() {
        let engine = ScriptEngine::new();
        let mut world = World::new();

        let entity = world.spawn();
        world.add_component(entity, RigidBody::new(2.0, false));
        assert!(world.query::<&Velocity>().get(entity).is_none());

        engine.command_queue().push(ScriptCommand::ApplyImpulse(
            entity.id(),
            Vec3::new(6.0, 0.0, 0.0),
        ));

        engine.flush_commands(&mut world, 0.016);

        let vels = world.query::<&Velocity>();
        let v = vels
            .get(entity)
            .expect("Velocity ApplyImpulse tarafından oluşturulmalıydı");
        // dv = impulse/mass = 6/2 = 3.0 (dt'den bağımsız)
        assert!(
            (v.linear.x - 3.0).abs() < 1e-5,
            "x hızı yanlış: {}",
            v.linear.x
        );
    }

    /// The Transform write commands (SetPosition/SetScale/SetRotation) must apply to an
    /// existing Transform.
    #[test]
    fn transform_commands_apply_to_component() {
        let engine = ScriptEngine::new();
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Transform::new(Vec3::ZERO));
        let id = e;

        engine.command_queue().push(ScriptCommand::SetPosition(
            id.id(),
            Vec3::new(1.0, 2.0, 3.0),
        ));
        engine
            .command_queue()
            .push(ScriptCommand::SetScale(id.id(), Vec3::new(2.0, 4.0, 8.0)));
        engine.command_queue().push(ScriptCommand::SetRotation(
            id.id(),
            Quat::from_xyzw(1.0, 0.0, 0.0, 0.0),
        ));
        engine.flush_commands(&mut world, 0.016);

        let transforms = world.query::<&Transform>();
        let t = transforms.get(id).unwrap();
        assert_eq!(t.position, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(t.scale, Vec3::new(2.0, 4.0, 8.0));
        assert!((t.rotation.x - 1.0).abs() < 1e-6 && t.rotation.w.abs() < 1e-6);
    }

    /// SetVelocity/SetAngularVelocity must set an existing Velocity's linear/angular fields.
    #[test]
    fn velocity_commands_apply_to_component() {
        let engine = ScriptEngine::new();
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Velocity::new(Vec3::ZERO));
        let id = e;

        engine.command_queue().push(ScriptCommand::SetVelocity(
            id.id(),
            Vec3::new(3.0, 0.0, -2.0),
        ));
        engine
            .command_queue()
            .push(ScriptCommand::SetAngularVelocity(
                id.id(),
                Vec3::new(0.0, 1.0, 0.0),
            ));
        engine.flush_commands(&mut world, 0.016);

        let vels = world.query::<&Velocity>();
        let v = vels.get(id).unwrap();
        assert_eq!(v.linear, Vec3::new(3.0, 0.0, -2.0));
        assert_eq!(v.angular, Vec3::new(0.0, 1.0, 0.0));
    }

    /// Applying a force to a zero-mass (static) body must NOT create a Velocity — the
    /// `mass > 0.0` guard is what keeps the acceleration from being infinite.
    #[test]
    fn apply_force_on_zero_mass_creates_no_velocity() {
        let engine = ScriptEngine::new();
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, RigidBody::new(0.0, false));
        let id = e;

        engine.command_queue().push(ScriptCommand::ApplyForce(
            id.id(),
            Vec3::new(100.0, 0.0, 0.0),
        ));
        engine.flush_commands(&mut world, 0.016);

        assert!(
            world.query::<&Velocity>().get(id).is_none(),
            "sıfır kütle için Velocity oluşturulmamalı"
        );
    }

    /// Several forces in one flush must accumulate (superposition).
    #[test]
    fn multiple_forces_accumulate_in_one_flush() {
        let engine = ScriptEngine::new();
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, RigidBody::new(2.0, false));
        world.add_component(e, Velocity::new(Vec3::ZERO));
        let id = e;

        engine
            .command_queue()
            .push(ScriptCommand::ApplyForce(id.id(), Vec3::new(4.0, 0.0, 0.0)));
        engine
            .command_queue()
            .push(ScriptCommand::ApplyForce(id.id(), Vec3::new(0.0, 6.0, 0.0)));
        engine.flush_commands(&mut world, 0.5);

        let vels = world.query::<&Velocity>();
        let v = vels.get(id).unwrap();
        // dv = (F/m)*dt : x = 4/2*0.5 = 1.0 ; y = 6/2*0.5 = 1.5
        assert!((v.linear.x - 1.0).abs() < 1e-5, "x: {}", v.linear.x);
        assert!((v.linear.y - 1.5).abs() < 1e-5, "y: {}", v.linear.y);
    }

    /// AddRigidBody must also create a Velocity, or the body cannot move.
    #[test]
    fn add_rigidbody_also_creates_velocity() {
        let engine = ScriptEngine::new();
        let mut world = World::new();
        let e = world.spawn();
        let id = e;

        engine.command_queue().push(ScriptCommand::AddRigidBody {
            id: id.id(),
            mass: 3.0,
            use_gravity: true,
        });
        engine.flush_commands(&mut world, 0.016);

        let rbs = world.query::<&RigidBody>();
        assert!((rbs.get(id).unwrap().mass - 3.0).abs() < 1e-6);
        drop(rbs);
        assert!(
            world.query::<&Velocity>().get(id).is_some(),
            "AddRigidBody Velocity de eklemeli"
        );
    }

    /// AddBoxCollider/AddSphereCollider must create Collider components of the right shape.
    #[test]
    fn colliders_are_created_with_correct_shape() {
        let engine = ScriptEngine::new();
        let mut world = World::new();
        let e_box = world.spawn();
        let e_sphere = world.spawn();
        let (bid, sid) = (e_box.id(), e_sphere.id());

        engine.command_queue().push(ScriptCommand::AddBoxCollider {
            id: bid,
            hx: 1.0,
            hy: 2.0,
            hz: 3.0,
        });
        engine
            .command_queue()
            .push(ScriptCommand::AddSphereCollider {
                id: sid,
                radius: 4.0,
            });
        engine.flush_commands(&mut world, 0.016);

        let cols = world.query::<&Collider>();
        match &cols.get(e_box).unwrap().shape {
            ColliderShape::Box(b) => assert_eq!(b.half_extents, Vec3::new(1.0, 2.0, 3.0)),
            other => panic!("beklenen Box, gelen {other:?}"),
        }
        match &cols.get(e_sphere).unwrap().shape {
            ColliderShape::Sphere(s) => assert!((s.radius - 4.0).abs() < 1e-6),
            other => panic!("beklenen Sphere, gelen {other:?}"),
        }
    }

    /// A reserved spawn becomes the entity it reserved: named, placed, and carrying its prefab
    /// request when it names one.
    #[test]
    fn a_reserved_spawn_becomes_its_entity() {
        let engine = ScriptEngine::new();
        let mut world = World::new();
        let entity = world
            .get_resource::<gizmo_core::entity::allocator::Entities>()
            .expect("a world has an allocator")
            .reserve_entity();
        engine.command_queue().push(ScriptCommand::SpawnReserved {
            entity,
            name: "hero".into(),
            position: Vec3::new(5.0, 6.0, 7.0),
            prefab: Some("crate.prefab".into()),
        });
        engine.flush_commands(&mut world, 0.016);

        assert_eq!(
            world
                .query::<&gizmo_core::EntityName>()
                .get(entity)
                .map(|n| n.0.clone())
                .as_deref(),
            Some("hero")
        );
        assert_eq!(
            world.query::<&Transform>().get(entity).map(|t| t.position),
            Some(Vec3::new(5.0, 6.0, 7.0))
        );
        assert_eq!(
            world
                .query::<&gizmo_core::PrefabRequest>()
                .get(entity)
                .map(|r| r.0.clone())
                .as_deref(),
            Some("crate.prefab")
        );
    }

    /// DestroyEntity must despawn an existing entity (which is then no longer alive).
    #[test]
    fn destroy_entity_removes_it() {
        let engine = ScriptEngine::new();
        let mut world = World::new();
        let e = world.spawn();
        let id = e.id();
        assert!(world.entity(id).is_some());

        engine
            .command_queue()
            .push(ScriptCommand::DestroyEntity(id));
        engine.flush_commands(&mut world, 0.016);

        assert!(world.entity(id).is_none(), "entity despawn edilmeliydi");
    }

    /// SetEntityName must rename an existing EntityName.
    #[test]
    fn set_entity_name_renames() {
        let engine = ScriptEngine::new();
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, gizmo_core::EntityName::new("old"));
        let id = e;

        engine
            .command_queue()
            .push(ScriptCommand::SetEntityName(id.id(), "new".into()));
        engine.flush_commands(&mut world, 0.016);

        let names = world.query::<&gizmo_core::EntityName>();
        assert_eq!(names.get(id).unwrap().0, "new");
    }

    /// AddNavAgent + SetAiTarget must set the target; ClearAiTarget must clear the target (not
    /// just the path).
    #[test]
    fn nav_agent_target_set_then_cleared() {
        use gizmo_ai::components::NavAgent;
        let engine = ScriptEngine::new();
        let mut world = World::new();
        let e = world.spawn();
        let id = e;

        engine
            .command_queue()
            .push(ScriptCommand::AddNavAgent(id.id()));
        engine.command_queue().push(ScriptCommand::SetAiTarget(
            id.id(),
            Vec3::new(9.0, 0.0, 0.0),
        ));
        engine.flush_commands(&mut world, 0.016);
        {
            let agents = world.query::<&NavAgent>();
            assert_eq!(
                agents.get(id).unwrap().target,
                Some(Vec3::new(9.0, 0.0, 0.0))
            );
        }

        engine
            .command_queue()
            .push(ScriptCommand::ClearAiTarget(id.id()));
        engine.flush_commands(&mut world, 0.016);
        {
            let agents = world.query::<&NavAgent>();
            assert_eq!(
                agents.get(id).unwrap().target,
                None,
                "hedef temizlenmeliydi"
            );
        }
    }

    /// Every command that is not applied must be handed back to the caller — never swallowed
    /// silently.
    ///
    /// **This test used to pin the defect in place.** It was called
    /// `..._but_consumes_savescene_and_vehicle` and asserted that `SaveScene` and the vehicle
    /// commands were *not* returned. Meanwhile the arm that swallowed them said in its comment
    /// that "these will fall through to unhandled anyway" — they could not, because that arm was
    /// itself consuming them. A command a script can queue disappearing without a trace is the
    /// one thing a script author cannot diagnose. The assertion is now the intent: this crate
    /// hands back what it cannot apply.
    /// `entity::look_at` turns the front, `−Z`, at the target and keeps `+Y` up — and straight
    /// down, where `+Y` cannot be up, the top of the view goes to `−Z`. A target on the entity's
    /// own place leaves it as it was.
    #[test]
    fn look_at_turns_the_front_toward_the_target() {
        let engine = ScriptEngine::new();
        let mut world = World::new();
        let eye = world.spawn();
        world.add_component(eye, Transform::new(Vec3::new(0.0, 17.0, 7.0)));
        let below = world.spawn();
        world.add_component(below, Transform::new(Vec3::new(2.0, 10.0, 2.0)));
        let still = world.spawn();
        let turned = Quat::from_rotation_y(0.3);
        world.add_component(
            still,
            Transform::new(Vec3::new(1.0, 1.0, 1.0)).with_rotation(turned),
        );

        let q = engine.command_queue();
        q.push(ScriptCommand::LookAt(eye.id(), Vec3::ZERO));
        q.push(ScriptCommand::LookAt(below.id(), Vec3::new(2.0, 0.0, 2.0)));
        q.push(ScriptCommand::LookAt(still.id(), Vec3::new(1.0, 1.0, 1.0)));
        engine.flush_commands(&mut world, 0.016);

        let rotation = |e| world.query::<&Transform>().get(e).unwrap().rotation;
        let close = |a: Vec3, b: Vec3| (a - b).length() < 1e-5;

        let r = rotation(eye);
        let want = Vec3::new(0.0, -17.0, -7.0).normalize();
        assert!(close(r * Vec3::NEG_Z, want), "front {:?}", r * Vec3::NEG_Z);
        assert!(
            (r * Vec3::X).y.abs() < 1e-5,
            "no roll: right {:?}",
            r * Vec3::X
        );
        assert!((r * Vec3::Y).y > 0.0, "up stays up: {:?}", r * Vec3::Y);

        let r = rotation(below);
        assert!(
            close(r * Vec3::NEG_Z, Vec3::NEG_Y),
            "front {:?}",
            r * Vec3::NEG_Z
        );
        assert!(
            close(r * Vec3::Y, Vec3::NEG_Z),
            "top of the view {:?}",
            r * Vec3::Y
        );

        assert_eq!(rotation(still), turned);
    }

    #[test]
    fn flush_returns_everything_it_cannot_apply_itself() {
        let engine = ScriptEngine::new();
        let mut world = World::new();

        let cq = engine.command_queue();
        cq.push(ScriptCommand::PlaySound("boom".into()));
        cq.push(ScriptCommand::PlaySound3D("bird".into(), Vec3::ZERO));
        cq.push(ScriptCommand::StopSound("music".into()));
        cq.push(ScriptCommand::LoadScene("level.scene".into()));
        cq.push(ScriptCommand::SaveScene("slot.scene".into()));
        cq.push(ScriptCommand::SetVehicleBrake(1, 500.0));

        let unhandled = engine.flush_commands(&mut world, 0.016);

        assert_eq!(
            unhandled.len(),
            6,
            "ses(3) + LoadScene + SaveScene + araç(1) — hepsi dönmeli"
        );
        assert!(unhandled
            .iter()
            .any(|c| matches!(c, ScriptCommand::PlaySound(n) if n == "boom")));
        assert!(unhandled
            .iter()
            .any(|c| matches!(c, ScriptCommand::PlaySound3D(n, _) if n == "bird")));
        assert!(unhandled
            .iter()
            .any(|c| matches!(c, ScriptCommand::StopSound(n) if n == "music")));
        assert!(unhandled
            .iter()
            .any(|c| matches!(c, ScriptCommand::LoadScene(n) if n == "level.scene")));
        assert!(
            unhandled
                .iter()
                .any(|c| matches!(c, ScriptCommand::SaveScene(n) if n == "slot.scene")),
            "SaveScene sessizce yutulmamalı"
        );
        assert!(
            unhandled.iter().any(|c| matches!(c, ScriptCommand::SetVehicleBrake(1, _))),
            "araç komutları sessizce yutulmamalı — bu crate onları uygulayamıyor, ev sahibi uygular"
        );
    }

    /// flush_commands must drain the queue: it is empty after the call.
    #[test]
    fn flush_drains_the_queue() {
        let engine = ScriptEngine::new();
        let mut world = World::new();
        engine.command_queue().push(ScriptCommand::StartRace);
        engine.command_queue().push(ScriptCommand::HideDialogue);
        assert_eq!(engine.command_queue().len(), 2);

        engine.flush_commands(&mut world, 0.016);
        assert!(
            engine.command_queue().is_empty(),
            "flush kuyruğu boşaltmalı"
        );
    }
}
