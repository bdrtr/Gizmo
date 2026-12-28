use crate::app::App;
use crate::bundles::{CameraBundle, RigidBodyBundle};
use crate::core::input::Input;
use crate::core::world::World;
use crate::core::Bundle;
use crate::math::{Vec3, Vec4};
use crate::physics::components::{Collider, Transform};
use crate::physics::world::PhysicsWorld;
use crate::renderer::asset::AssetManager;
use crate::renderer::components::{Camera, Material, MeshRenderer};
use crate::renderer::Renderer;
use crate::systems;
use gizmo_core::Entity;
use std::f32::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq)]
/// The state a `SimpleApp` scene carries between frames: where the fly camera is and how fast
/// it moves.
pub struct SimpleSceneState {
    /// Fly speed in metres per second.
    pub camera_speed: f32,
    /// Pitch in radians.
    pub camera_pitch: f32,
    /// Yaw in radians.
    pub camera_yaw: f32,
    /// Camera position in world space.
    pub camera_pos: Vec3,
}

impl Default for SimpleSceneState {
    /// Where [`with_simple_scene`](SimpleAppExt::with_simple_scene) starts the fly camera:
    /// 2 m up, 5 m back, looking down −Z, at 15 m/s.
    fn default() -> Self {
        Self {
            camera_speed: 15.0,
            camera_pitch: 0.0,
            camera_yaw: 0.0,
            camera_pos: Vec3::new(0.0, 2.0, 5.0),
        }
    }
}

impl SimpleSceneState {
    /// Advances the built-in fly camera by one frame: look, then move.
    ///
    /// Extracted from the update closure so it can be tested at all — a closure inside
    /// `set_update` needs a window, a renderer and an event loop to reach, which is why the
    /// engine's own camera was the last mover in the workspace nothing had ever asserted on.
    ///
    /// **Looking** is the right mouse button dragging, in pixels; **moving** is
    /// [`Input::move_axis`] (WASD *and* the left stick) horizontally, with Q/E for the vertical
    /// axis the stick has no counterpart for. The total is clamped to unit length rather than
    /// normalised: for keys the two are identical, and a normalise would push a half-tilted
    /// stick back up to full speed, which is the one thing a stick expresses and a key cannot.
    pub fn fly_step(&mut self, input: &Input, dt: f32) {
        if input.is_mouse_button_pressed(1) {
            let delta = input.mouse_delta();
            self.camera_yaw -= delta.0 * 0.005;
            self.camera_pitch -= delta.1 * 0.005;
            self.camera_pitch = self.camera_pitch.clamp(-PI / 2.0 + 0.1, PI / 2.0 - 0.1);
        }

        let fx = self.camera_yaw.cos() * self.camera_pitch.cos();
        let fy = self.camera_pitch.sin();
        let fz = self.camera_yaw.sin() * self.camera_pitch.cos();
        let forward = Vec3::new(fx, fy, fz).normalize();
        let right = forward.cross(Vec3::new(0.0, 1.0, 0.0)).normalize();
        let up = Vec3::new(0.0, 1.0, 0.0);

        let speed = if input.is_key_pressed(crate::winit::keyboard::KeyCode::ShiftLeft as u32) {
            self.camera_speed * 3.0
        } else {
            self.camera_speed
        };

        let (mx, my) = input.move_axis();
        let mut cam_move = right * mx + forward * my;
        if input.is_key_pressed(crate::winit::keyboard::KeyCode::KeyE as u32) {
            cam_move += up;
        }
        if input.is_key_pressed(crate::winit::keyboard::KeyCode::KeyQ as u32) {
            cam_move -= up;
        }

        let len = cam_move.length();
        if len > 1.0 {
            cam_move /= len;
        }
        self.camera_pos += cam_move * speed * dt;
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
/// Serialisable camera settings — the same numbers as [`SimpleSceneState`] plus the two
/// post-process knobs, in a form a scene or a settings file can hold.
pub struct CameraSettings {
    /// Fly speed in metres per second.
    pub speed: f32,
    /// Pitch in radians.
    pub pitch: f32,
    /// Yaw in radians.
    pub yaw: f32,
    /// Camera position in world space.
    pub pos: Vec3,
    /// Exposure applied at tone-mapping; 1.0 leaves the HDR scene as rendered.
    pub exposure: f32,
    /// How much bloom is mixed back in, 0 for none.
    pub bloom_intensity: f32,
}

impl Default for CameraSettings {
    fn default() -> Self {
        Self {
            speed: 15.0,
            pitch: 0.0,
            yaw: 0.0,
            pos: Vec3::new(0.0, 2.0, 5.0),
            exposure: 1.0,
            bloom_intensity: 0.05,
        }
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
/// The lighting a `SimpleApp` scene runs with: two presets and the blend between them, which is
/// what makes a time-of-day sweep a single number.
pub struct LightingSettings {
    /// The preset being blended *from*.
    pub preset: u32,
    /// The preset being blended *to*.
    pub preset_2: u32,
    /// Where between the two the scene currently sits, 0 → `preset`, 1 → `preset_2`.
    pub blend_t: f32,
    /// Whether `blend_t` advances on its own.
    pub auto_cycle: bool,
    /// How fast the sun rotates, in radians per second.
    pub rotation_speed: f32,
    /// The directional light's intensity multiplier.
    pub direct_intensity: f32,
}

impl Default for LightingSettings {
    fn default() -> Self {
        Self {
            preset: 0,
            preset_2: 1,
            blend_t: 0.0,
            auto_cycle: false,
            rotation_speed: 1.0,
            direct_intensity: 4.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[non_exhaustive]
/// What the demo camera is doing.
pub enum CameraState {
    /// Circling the scene on its own.
    Orbiting,
    /// Parked; neither input nor the orbit moves it.
    Stationary,
    /// Driven by the player's input — the default.
    #[default]
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[non_exhaustive]
/// Whether the scene is being played or edited.
pub enum EditorState {
    /// Running: physics steps and scripts execute.
    #[default]
    PlayMode,
    /// Being edited: the simulation is stopped and entities can be moved freely.
    EditMode,
    /// Play mode, held still — the world keeps its state and nothing advances.
    Paused,
}

/// The handle a `with_simple_scene` setup closure builds its scene through.
///
/// Every `spawn_*` on it creates the mesh, the material and the physics body together, so a demo
/// scene is a list of calls rather than a bundle assembly.
pub struct SceneBuilder<'a> {
    /// The world being populated.
    pub world: &'a mut World,
    /// The live renderer, for creating meshes and textures — and, since it is `&mut`, for
    /// registering things that live on it.
    ///
    /// Mutable because a scene may need to *add* to the renderer, not only read from it:
    /// [`Renderer::custom_materials`](gizmo_renderer::Renderer::custom_materials) is registered
    /// here, and a `&Renderer` made the registry reachable only from `set_render`, i.e. from
    /// inside the frame loop, one frame after the entities that use it were spawned.
    pub renderer: &'a mut Renderer,
    /// The asset manager the created meshes and textures are registered with.
    pub asset_manager: &'a mut AssetManager,
}

impl<'a> SceneBuilder<'a> {
    /// Spawns a coloured cube with a matching box collider.
    pub fn spawn_cube(&mut self, position: Vec3, size: f32, color: Vec3) {
        let mesh = AssetManager::create_cube(&self.renderer.device);
        let tex = self.asset_manager.create_white_texture(
            &self.renderer.device,
            &self.renderer.queue,
            &self.renderer.scene.texture_bind_group_layout,
        );
        let mat = Material::new(tex).with_pbr(Vec4::new(color.x, color.y, color.z, 1.0), 1.0, 0.0);

        // Gizmo cube is from -1.0 to 1.0 (size 2.0).
        // To get a cube of `size`, we scale by `size / 2.0`.
        let half_extents = size / 2.0;

        let ent = self.world.spawn();
        self.world.add_component(
            ent,
            Transform::new(position).with_scale(Vec3::splat(half_extents)),
        );
        self.world
            .add_component(ent, crate::physics::components::GlobalTransform::default());
        self.world.add_component(ent, mesh);
        self.world.add_component(ent, mat);
        self.world.add_component(ent, MeshRenderer::new());
        self.world.add_bundle(
            ent,
            RigidBodyBundle::dynamic(10.0)
                .with_collider(Collider::box_collider(Vec3::splat(half_extents))),
        );
    }

    /// Spawns a coloured sphere with a matching sphere collider.
    pub fn spawn_sphere(&mut self, position: Vec3, radius: f32, color: Vec3) {
        let mesh = AssetManager::create_sphere(&self.renderer.device, radius, 32, 32);
        let tex = self.asset_manager.create_white_texture(
            &self.renderer.device,
            &self.renderer.queue,
            &self.renderer.scene.texture_bind_group_layout,
        );
        let mat = Material::new(tex).with_pbr(Vec4::new(color.x, color.y, color.z, 1.0), 1.0, 0.0);

        let ent = self.world.spawn();
        self.world.add_component(
            ent,
            Transform::new(position), // Mesh is created with exactly the given radius
        );
        self.world
            .add_component(ent, crate::physics::components::GlobalTransform::default());
        self.world.add_component(ent, mesh);
        self.world.add_component(ent, mat);
        self.world.add_component(ent, MeshRenderer::new());
        self.world.add_bundle(
            ent,
            RigidBodyBundle::dynamic(10.0).with_collider(Collider::sphere(radius)),
        );
    }

    /// Spawns a cube with the default checker texture, and returns its entity.
    pub fn spawn_textured_cube(
        &mut self,
        position: Vec3,
        size: f32,
    ) -> crate::core::entity::Entity {
        let mesh = AssetManager::create_cube(&self.renderer.device);
        let tex = self.asset_manager.create_uv_debug_texture(
            &self.renderer.device,
            &self.renderer.queue,
            &self.renderer.scene.texture_bind_group_layout,
        );
        let mat = Material::new(tex).with_pbr(Vec4::new(0.5, 0.5, 0.5, 1.0), 0.6, 0.0);

        let half_extents = size / 2.0;
        let ent = self.world.spawn();
        self.world.add_component(
            ent,
            Transform::new(position).with_scale(Vec3::splat(half_extents)),
        );
        self.world
            .add_component(ent, crate::physics::components::GlobalTransform::default());
        self.world.add_component(ent, mesh);
        self.world.add_component(ent, mat);
        self.world.add_component(ent, MeshRenderer::new());
        self.world.add_bundle(
            ent,
            RigidBodyBundle::dynamic(10.0)
                .with_collider(Collider::box_collider(Vec3::splat(half_extents))),
        );
        ent
    }

    /// Spawns a textured sphere, and returns its entity.
    pub fn spawn_textured_sphere(
        &mut self,
        position: Vec3,
        radius: f32,
    ) -> crate::core::entity::Entity {
        let mesh = AssetManager::create_sphere(&self.renderer.device, radius, 32, 32);
        let tex = self.asset_manager.create_uv_debug_texture(
            &self.renderer.device,
            &self.renderer.queue,
            &self.renderer.scene.texture_bind_group_layout,
        );
        let mat = Material::new(tex).with_pbr(Vec4::new(0.5, 0.5, 0.5, 1.0), 0.6, 0.0);

        let ent = self.world.spawn();
        self.world.add_component(ent, Transform::new(position));
        self.world
            .add_component(ent, crate::physics::components::GlobalTransform::default());
        self.world.add_component(ent, mesh);
        self.world.add_component(ent, mat);
        self.world.add_component(ent, MeshRenderer::new());
        self.world.add_bundle(
            ent,
            RigidBodyBundle::dynamic(10.0).with_collider(Collider::sphere(radius)),
        );
        ent
    }

    /// Spawns a textured cylinder, and returns its entity.
    pub fn spawn_textured_cylinder(
        &mut self,
        position: Vec3,
        radius: f32,
        height: f32,
    ) -> crate::core::entity::Entity {
        let mesh = AssetManager::create_cylinder(&self.renderer.device, radius, height, 32);
        let tex = self.asset_manager.create_uv_debug_texture(
            &self.renderer.device,
            &self.renderer.queue,
            &self.renderer.scene.texture_bind_group_layout,
        );
        let mat = Material::new(tex).with_pbr(Vec4::new(0.5, 0.5, 0.5, 1.0), 0.6, 0.0);
        let ent = self.world.spawn();
        self.world.add_component(ent, Transform::new(position));
        self.world
            .add_component(ent, crate::physics::components::GlobalTransform::default());
        self.world.add_component(ent, mesh);
        self.world.add_component(ent, mat);
        self.world.add_component(ent, MeshRenderer::new());
        // `Collider::cylinder` landed 2026-08-17 and this call site was not updated with it — a
        // cylinder mesh wearing a sphere rolls in every direction and rests a radius too high.
        self.world.add_bundle(
            ent,
            RigidBodyBundle::dynamic(10.0).with_collider(Collider::cylinder(radius, height / 2.0)),
        );
        ent
    }

    /// Spawns a textured cone, and returns its entity.
    pub fn spawn_textured_cone(
        &mut self,
        position: Vec3,
        radius: f32,
        height: f32,
    ) -> crate::core::entity::Entity {
        let mesh = AssetManager::create_cone(&self.renderer.device, radius, height, 32);
        let tex = self.asset_manager.create_uv_debug_texture(
            &self.renderer.device,
            &self.renderer.queue,
            &self.renderer.scene.texture_bind_group_layout,
        );
        let mat = Material::new(tex).with_pbr(Vec4::new(0.5, 0.5, 0.5, 1.0), 0.6, 0.0);
        let ent = self.world.spawn();
        self.world.add_component(ent, Transform::new(position));
        self.world
            .add_component(ent, crate::physics::components::GlobalTransform::default());
        self.world.add_component(ent, mesh);
        self.world.add_component(ent, mat);
        self.world.add_component(ent, MeshRenderer::new());
        // The real cone, not a sphere. `create_cone`'s mesh has its base at `-height/2` and its
        // apex at `+height/2`, which is exactly `ConeShape`'s convention, so the collider is the
        // silhouette rather than something near it.
        self.world.add_bundle(
            ent,
            RigidBodyBundle::dynamic(10.0).with_collider(Collider::cone(radius, height / 2.0)),
        );
        ent
    }

    /// Spawns a textured torus, and returns its entity.
    pub fn spawn_textured_torus(
        &mut self,
        position: Vec3,
        radius: f32,
        tube_radius: f32,
    ) -> crate::core::entity::Entity {
        let mesh = AssetManager::create_torus(&self.renderer.device, radius, tube_radius, 32, 16);
        let tex = self.asset_manager.create_uv_debug_texture(
            &self.renderer.device,
            &self.renderer.queue,
            &self.renderer.scene.texture_bind_group_layout,
        );
        let mat = Material::new(tex).with_pbr(Vec4::new(0.5, 0.5, 0.5, 1.0), 0.6, 0.0);
        let ent = self.world.spawn();
        self.world.add_component(ent, Transform::new(position));
        self.world
            .add_component(ent, crate::physics::components::GlobalTransform::default());
        self.world.add_component(ent, mesh);
        self.world.add_component(ent, mat);
        self.world.add_component(ent, MeshRenderer::new());
        self.world.add_bundle(
            ent,
            RigidBodyBundle::dynamic(10.0).with_collider(Collider::sphere(radius + tube_radius)),
        ); // approximation
        ent
    }

    /// Spawns a textured capsule, and returns its entity.
    pub fn spawn_textured_capsule(
        &mut self,
        position: Vec3,
        radius: f32,
        depth: f32,
    ) -> crate::core::entity::Entity {
        let mesh = AssetManager::create_capsule(&self.renderer.device, radius, depth, 16, 32);
        let tex = self.asset_manager.create_uv_debug_texture(
            &self.renderer.device,
            &self.renderer.queue,
            &self.renderer.scene.texture_bind_group_layout,
        );
        let mat = Material::new(tex).with_pbr(Vec4::new(0.5, 0.5, 0.5, 1.0), 0.6, 0.0);
        let ent = self.world.spawn();
        self.world.add_component(ent, Transform::new(position));
        self.world
            .add_component(ent, crate::physics::components::GlobalTransform::default());
        self.world.add_component(ent, mesh);
        self.world.add_component(ent, mat);
        self.world.add_component(ent, MeshRenderer::new());
        self.world.add_bundle(
            ent,
            RigidBodyBundle::dynamic(10.0).with_collider(Collider::sphere(radius)),
        );
        ent
    }

    /// Spawns a textured tetrahedron, and returns its entity.
    pub fn spawn_textured_tetrahedron(
        &mut self,
        position: Vec3,
        size: f32,
    ) -> crate::core::entity::Entity {
        let mesh = AssetManager::create_tetrahedron(&self.renderer.device, size);
        let tex = self.asset_manager.create_uv_debug_texture(
            &self.renderer.device,
            &self.renderer.queue,
            &self.renderer.scene.texture_bind_group_layout,
        );
        let mat = Material::new(tex).with_pbr(Vec4::new(0.5, 0.5, 0.5, 1.0), 0.6, 0.0);
        let ent = self.world.spawn();
        self.world.add_component(ent, Transform::new(position));
        self.world
            .add_component(ent, crate::physics::components::GlobalTransform::default());
        self.world.add_component(ent, mesh);
        self.world.add_component(ent, mat);
        self.world.add_component(ent, MeshRenderer::new());
        self.world.add_bundle(
            ent,
            RigidBodyBundle::dynamic(10.0).with_collider(Collider::sphere(size)),
        );
        ent
    }

    /// Spawns a textured truncated cone, and returns its entity.
    pub fn spawn_textured_conical_frustum(
        &mut self,
        position: Vec3,
        radius_bottom: f32,
        radius_top: f32,
        height: f32,
    ) -> crate::core::entity::Entity {
        let mesh = AssetManager::create_conical_frustum(
            &self.renderer.device,
            radius_bottom,
            radius_top,
            height,
            32,
        );
        let tex = self.asset_manager.create_uv_debug_texture(
            &self.renderer.device,
            &self.renderer.queue,
            &self.renderer.scene.texture_bind_group_layout,
        );
        let mat = Material::new(tex).with_pbr(Vec4::new(0.5, 0.5, 0.5, 1.0), 0.6, 0.0);
        let ent = self.world.spawn();
        self.world.add_component(ent, Transform::new(position));
        self.world
            .add_component(ent, crate::physics::components::GlobalTransform::default());
        self.world.add_component(ent, mesh);
        self.world.add_component(ent, mat);
        self.world.add_component(ent, MeshRenderer::new());
        self.world.add_bundle(
            ent,
            RigidBodyBundle::dynamic(10.0)
                .with_collider(Collider::sphere(radius_bottom.max(radius_top))),
        );
        ent
    }

    /// Extrudes a convex 2-D outline into a textured solid, and returns its entity.
    ///
    /// The geometry is a [`MeshData`](crate::renderer::components::MeshData), which a scene saves, and
    /// the body collides as the solid's own convex hull.
    pub fn spawn_textured_convex_extrusion(
        &mut self,
        position: Vec3,
        points: &[[f32; 2]],
        depth: f32,
    ) -> crate::core::entity::Entity {
        let mesh = crate::renderer::components::MeshData::convex_extrusion(points, depth);
        let collider = convex_extrusion_collider(points, depth);
        let tex = self.asset_manager.create_uv_debug_texture(
            &self.renderer.device,
            &self.renderer.queue,
            &self.renderer.scene.texture_bind_group_layout,
        );
        let mat = Material::new(tex).with_pbr(Vec4::new(0.5, 0.5, 0.5, 1.0), 0.6, 0.0);
        let ent = self.world.spawn();
        self.world.add_component(ent, Transform::new(position));
        self.world
            .add_component(ent, crate::physics::components::GlobalTransform::default());
        self.world.add_component(ent, mesh);
        self.world.add_component(ent, mat);
        self.world.add_component(ent, MeshRenderer::new());
        self.world
            .add_bundle(ent, RigidBodyBundle::dynamic(10.0).with_collider(collider));
        ent
    }

    /// Extrudes a ring — an outer outline with an inner one cut out — into a textured solid.
    ///
    /// The geometry is a [`MeshData`](crate::renderer::components::MeshData), which a scene saves, and
    /// the body collides as its slices: one convex hull each, so the hole stays a hole. The two
    /// outlines pair point for point and must have as many points each.
    pub fn spawn_textured_ring_extrusion(
        &mut self,
        position: Vec3,
        inner_points: &[[f32; 2]],
        outer_points: &[[f32; 2]],
        depth: f32,
    ) -> crate::core::entity::Entity {
        let mesh = crate::renderer::components::MeshData::ring_extrusion(
            inner_points,
            outer_points,
            depth,
        );
        let collider = ring_extrusion_collider(inner_points, outer_points, depth);
        let tex = self.asset_manager.create_uv_debug_texture(
            &self.renderer.device,
            &self.renderer.queue,
            &self.renderer.scene.texture_bind_group_layout,
        );
        let mat = Material::new(tex).with_pbr(Vec4::new(0.5, 0.5, 0.5, 1.0), 0.6, 0.0);
        let ent = self.world.spawn();
        self.world.add_component(ent, Transform::new(position));
        self.world
            .add_component(ent, crate::physics::components::GlobalTransform::default());
        self.world.add_component(ent, mesh);
        self.world.add_component(ent, mat);
        self.world.add_component(ent, MeshRenderer::new());
        self.world
            .add_bundle(ent, RigidBodyBundle::dynamic(10.0).with_collider(collider));
        ent
    }

    /// Spawns a static ground disc of `radius` metres, with a collider to match.
    pub fn spawn_ground(&mut self, radius: f32) {
        let mesh = AssetManager::create_plane(&self.renderer.device, radius * 2.0);
        let tex = self.asset_manager.create_white_texture(
            &self.renderer.device,
            &self.renderer.queue,
            &self.renderer.scene.texture_bind_group_layout,
        );
        let mat = Material::new(tex).with_pbr(Vec4::new(0.2, 0.2, 0.2, 1.0), 0.9, 0.0);

        let ent = self.world.spawn();
        self.world
            .add_component(ent, Transform::new(Vec3::new(0.0, 0.0, 0.0)));
        self.world
            .add_component(ent, crate::physics::components::GlobalTransform::default());
        self.world.add_component(ent, mesh);
        self.world.add_component(ent, mat);
        self.world.add_component(ent, MeshRenderer::new());
        self.world.add_bundle(
            ent,
            RigidBodyBundle::static_body()
                .with_collider(Collider::plane(Vec3::new(0.0, 1.0, 0.0), 0.0)),
        );
    }

    /// Spawns a point light at `position`, with the demo defaults.
    pub fn spawn_point_light(&mut self, position: Vec3) {
        let light_ent = self.world.spawn();
        let bundle = crate::bundles::PointLightBundle {
            position,
            color: Vec3::new(1.0, 1.0, 1.0),
            intensity: 20.0,
            ..Default::default()
        };

        bundle.apply(self.world, light_ent);
    }

    /// Spawns the scene's camera at `pos` looking at `look_at`, and records it in `state`.
    pub fn spawn_camera(&mut self, state: &mut SimpleSceneState, pos: Vec3, look_at: Vec3) {
        let look_dir = (look_at - pos).normalize_or_zero();
        state.camera_pos = pos;
        if look_dir != Vec3::ZERO {
            state.camera_yaw = look_dir.z.atan2(look_dir.x);
            state.camera_pitch = look_dir.y.asin();
        }

        let camera_ent = self.world.spawn();
        let bundle = CameraBundle {
            position: state.camera_pos,
            yaw: state.camera_yaw,
            pitch: state.camera_pitch,
            ..Default::default()
        };

        bundle.apply(self.world, camera_ent);
    }
}

/// Everything the simple scene does every frame, as a callable function.
///
/// [`SimpleAppExt::with_simple_scene`] installs this as its update hook. It is public because
/// [`App::set_update`](crate::app::App::set_update) **replaces** that hook rather than chaining
/// onto it: a game that needs its own exclusive `&mut World` pass — which a scheduled system can
/// never have — would otherwise silently lose all four jobs below. Call this at the top of your
/// own hook to keep them.
///
/// [`App::add_update_hook`](crate::app::App::add_update_hook) is the direct answer to the same
/// problem and needs no call to this function; what the loss actually costs, job by job, is
/// measured under `set_update`'s own docs and in the `update_hooks` demo.
///
/// ```no_run
/// # use gizmo::prelude::*;
/// # use gizmo::simple::{simple_scene_update, SimpleAppExt, SimpleSceneState};
/// # fn my_exclusive_work(_: &mut gizmo::core::World) {}
/// # let app = App::<SimpleSceneState>::new("x", 1, 1).with_simple_scene(|_, _| {});
/// app.set_update(|world, state, dt, input| {
///     simple_scene_update(world, state, dt, input);
///     my_exclusive_work(world);
/// })
/// # ;
/// ```
///
/// The four jobs, in order:
///
///   1. turn mouse/WASD into a camera pose ([`SimpleSceneState::fly_step`]);
///   2. write that pose onto **the scene's camera** — see below;
///   3. step the CPU physics in whole steps of the world's substeps, about 1/60 s each (see below);
///   4. run `TransformSyncSystem` then `TransformPropagateSystem`.
///
/// # Which camera step 2 writes to
///
/// Exactly the one the frame renders from, resolved through
/// [`active_camera`](crate::renderer::components::active_camera) — the camera flagged `primary`,
/// falling back to the first when none is.
///
/// It did not always. Until 2026-08-23 this loop wrote the pose to **every** entity matching
/// `(Transform, Camera)` with no filter at all, so a scene holding a second camera had it stomped
/// once per frame and could not keep its own pose. Measured while building
/// `demo/src/bin/render_to_texture.rs`: a camera spawned at `(0, 7.0, 0.2)` with pitch −1.15 read
/// back as `yaw −1.57 pitch −0.21 T(0, 1.4, 6.5)` at draw time — the *first* camera's pose. Using
/// the same rule as the renderer is what makes "the camera the player flies" and "the camera the
/// frame is drawn from" the same sentence.
pub fn simple_scene_update(
    world: &mut crate::core::World,
    state: &mut SimpleSceneState,
    dt: f32,
    input: &Input,
) {
    state.fly_step(input, dt);

    // The renderer's own rule, not a second copy of it: whichever camera `active_camera` names is
    // the one the fly controls.
    let target = crate::renderer::components::active_camera(world);
    if let Some(target) = target {
        // The aim is the rotation. (This wrote `R_y(π/2 − yaw)` here — the mirror image of the aim —
        // next to the yaw/pitch fields the renderer read instead, so nothing showed it.)
        let mut q = world.query_mut::<&mut Transform>();
        if let Some(mut trans) = q.get_mut(target) {
            trans.position = state.camera_pos;
            trans.rotation = Camera::rotation_from(state.camera_yaw, state.camera_pitch);
        }
    }

    // A `PhysicsPlugin` steps physics on the fixed schedule: stepping it here as well ran it twice a
    // frame (see `PhysicsSteppedBySchedule`).
    if world
        .get_resource::<crate::plugins::PhysicsSteppedBySchedule>()
        .is_none()
    {
        SceneStepper::advance(world, dt);
    }

    sync_transforms(world);
}

/// The physics driver of [`simple_scene_update`]: a [`FixedPhysics`] whose step is the whole number
/// of the world's substeps nearest 1/60 s (4 at the default 240 Hz, 1 at 60, 2 at 90), kept in the
/// world between frames and rebuilt when the world's rate changes.
///
/// It sliced the frame into pieces of up to 16 ms instead, which a world's substeps do not divide:
/// a 60 fps frame became a 16 ms call and a 0.67 ms one — at 240 Hz three substeps and one, at
/// 60 Hz none and one. Each call clears the forces written for it and puts a kinematic body on its
/// target, so a force written once a frame acted for three substeps of four, a moving platform
/// stood still for one, and on a 60 Hz world the first call moved nothing at all. And nothing was
/// drawn between steps; through `FixedPhysics` the bodies are ([`InterpolationHistory`]).
///
/// [`InterpolationHistory`]: crate::systems::interpolation::InterpolationHistory
struct SceneStepper {
    /// The world rate the driver was built for; `None` when there was no world.
    rate: Option<u32>,
    physics: FixedPhysics,
}

impl SceneStepper {
    /// The tick the simple scene steps physics at, in hertz — the app's own fixed tick.
    const TICK_HZ: f32 = 60.0;

    /// Spends `dt` of frame time (at most 0.1 s of it) in the driver's whole steps.
    fn advance(world: &mut crate::core::World, dt: f32) {
        let rate = world
            .get_resource::<PhysicsWorld>()
            .map(|p| p.substep_rate());
        let mut stepper = match world.remove_resource::<SceneStepper>() {
            Some(stepper) if stepper.rate == rate => stepper,
            _ => {
                let physics = match world.get_resource::<PhysicsWorld>() {
                    Some(p) => {
                        let k = (p.substep_rate() as f32 / Self::TICK_HZ).round().max(1.0) as u32;
                        FixedPhysics::for_world(&p, k)
                    }
                    None => FixedPhysics::new(Self::TICK_HZ as u32),
                };
                SceneStepper { rate, physics }
            }
        };
        stepper.physics.advance(world, dt.min(0.1));
        world.insert_resource(stepper);
    }
}

/// A game's `--test`, run: the engine's warnings and errors are printed while it plays, and the
/// process exits with the verdict — non-zero when `test` fails, **or when the engine logged an
/// error while it ran**.
///
/// A windowed app installs the engine's console subscriber when it starts (`App::new`); a headless
/// test starts before any app does, so nothing listened and an engine error went nowhere:
/// `golf --test` hit "Heightfield reached GJK support_point" on every physics step its ball rolled
/// near the ground, passed, and nobody saw it until the window logged it (2026-11-10). An error
/// during an autopilot run is a defect whatever the run's own checks say, so it fails the run;
/// warnings are printed and do not. `scripts/game-tests.py` runs every game this way.
///
/// ```no_run
/// # fn self_test() -> bool { true }
/// if std::env::args().any(|a| a == "--test") {
///     gizmo::simple::run_self_test(self_test);
/// }
/// ```
pub fn run_self_test(test: impl FnOnce() -> bool) -> ! {
    crate::core::logger::install_console_subscriber();
    let passed = test();
    match crate::core::logger::errors_logged() {
        Some(errors) if errors > 0 => {
            eprintln!("{errors} engine error(s) logged during the test (above) — the test fails");
            std::process::exit(1);
        }
        _ => std::process::exit(if passed { 0 } else { 1 }),
    }
}

/// Sets the content of the [`Text`](crate::renderer::components::Text) on entity `id` —
/// **only if it differs**, so a HUD written every frame is laid out again only when it changes.
/// Returns whether it changed. Nothing happens to an entity without a `Text`.
///
/// Sixteen of the demos carried this same function, which is the reason it is here.
pub fn set_text(world: &mut World, id: Entity, content: &str) -> bool {
    let mut texts = world.query_mut::<&mut crate::renderer::components::Text>();
    match texts.get_mut(id) {
        Some(mut t) if t.content != content => {
            t.content = content.to_string();
            true
        }
        _ => false,
    }
}

/// Copies physics poses into `Transform`s and propagates them down the hierarchy into
/// `GlobalTransform` — the last job of [`simple_scene_update`], on its own.
///
/// A hook that replaces `simple_scene_update` and steps physics itself (with [`FixedPhysics`],
/// say) calls this once a frame after the step, or every sprite and mesh is drawn where it stood
/// a frame ago — or, for a body spawned this frame, at the origin.
pub fn sync_transforms(world: &mut crate::core::World) {
    use crate::core::system::System;
    // Neither system reads its `dt`.
    systems::transform::TransformSyncSystem.run(world, 0.0);
    systems::transform::propagate_transforms(world);
}

/// Runs `f`, adding its time to the world's [`FrameProfiler`](crate::core::profiler::FrameProfiler)
/// as `name` when the world has one; costs one clock read otherwise.
fn timed(
    world: &mut crate::core::World,
    name: &'static str,
    f: impl FnOnce(&mut crate::core::World),
) {
    let start = gizmo_core::time::Instant::now();
    f(world);
    if let Some(mut profiler) = world.get_resource_mut::<crate::core::profiler::FrameProfiler>() {
        profiler.record_scope(name, start.elapsed());
    }
}

/// A fixed-step physics driver for a game that runs its own update hook — one that owns its
/// camera, and so cannot use [`simple_scene_update`], which also flies the camera with WASD and
/// the mouse.
///
/// Every step advances the simulation by exactly [`step`](Self::step) seconds whatever the frame
/// rate, so the same shot lands in the same place on every machine. Until this existed, a game
/// that needed the fixed step wrote the accumulator itself (`kule_yikici`'s `FIXED_DT`/`MAX_STEPS`,
/// `docs/CAPABILITY_GAPS.md` §C9). `simple_scene_update` steps physics through one too.
///
/// # A step is whole substeps of the world
///
/// Each step hands the [`PhysicsWorld`] one step of time, and the world spends it in its own
/// substeps ([`PhysicsWorld::substep_rate`], 240 Hz by default). The step has to be a whole number
/// of them: [`for_world`](Self::for_world) makes one that is, from the world it will drive. A
/// driver made with [`new`](Self::new) or [`with_step`](Self::with_step) is checked against the
/// world on its first `advance`, and a step that does not fit — `new(100)` on a 240 Hz world runs
/// 2, 3, 2, … substeps a step; `new(480)` runs none every other step — is logged as an error, once,
/// with the rates that would ([`substeps_per_tick`](crate::systems::substeps_per_tick)). It still
/// steps: see `TickCheck` in `systems::physics` for why it reports rather than refuses.
///
/// The game owns the value — in its state or a resource — rather than the world holding one,
/// because the windowed runtime already feeds a [`PhysicsTime`](crate::core::time::PhysicsTime)
/// resource for its fixed schedule, and two drivers spending one accumulator would each see half
/// the time.
///
/// ```no_run
/// # use gizmo::prelude::*;
/// # use gizmo::simple::{FixedPhysics, SimpleAppExt, SimpleSceneState, sync_transforms};
/// # let app = App::<SimpleSceneState>::new("x", 1, 1).with_simple_scene(|_, _| {});
/// let mut physics = FixedPhysics::new(120); // 2 substeps of the default 240 Hz world
/// app.set_update(move |world, _state, dt, _input| {
///     // …game logic that sets velocities…
///     physics.advance(world, dt);
///     sync_transforms(world);
/// })
/// # ;
/// ```
///
/// # When a frame takes too long
///
/// At most [`max_steps`](Self::with_max_steps) steps run per call (8 by default). When a frame
/// hits that ceiling the rest of the debt is **dropped**, not carried: a stall — a breakpoint, a
/// window drag — then costs one slow frame instead of a run of them, each slower than the last
/// as it tries to catch up. The game falls behind wall-clock instead, which for a game is the
/// right failure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FixedPhysics {
    step: f32,
    max_steps: u32,
    accumulator: f32,
    /// Whether it has said that a `PhysicsPlugin` steps the same world (it says so once).
    warned_double: bool,
    /// The step and world rate last checked against each other ([`crate::systems::substeps_per_tick`]).
    tick: systems::physics::TickCheck,
}

impl FixedPhysics {
    /// The per-call step ceiling [`new`](Self::new) starts with.
    pub const DEFAULT_MAX_STEPS: u32 = 8;

    /// A driver that steps `hz` times per simulated second. `hz` of 0 is taken as 1.
    ///
    /// `hz` has to divide the world's substep rate (at the default 240 Hz: 240, 120, 80, 60, 48,
    /// 40, 30, …); the first [`advance`](Self::advance) checks it. [`for_world`](Self::for_world)
    /// cannot get it wrong.
    #[must_use]
    pub fn new(hz: u32) -> Self {
        Self::with_step(1.0 / hz.max(1) as f32)
    }

    /// A driver whose step is `substeps` of `world`'s substeps — `k / world.substep_rate()` seconds,
    /// so every step runs exactly `k` of them, at whatever rate the world was built. 1 steps the
    /// game once per substep; at the default 240 Hz, 4 is a 60 Hz step. `substeps` of 0 is taken
    /// as 1.
    #[must_use]
    pub fn for_world(world: &PhysicsWorld, substeps: u32) -> Self {
        Self::with_step(substeps.max(1) as f32 * world.substep_dt())
    }

    /// A driver with an explicit step length in seconds — for a step that is not `1/hz` of an
    /// integer, or one already stored as seconds. Non-positive or non-finite values become 1/60.
    #[must_use]
    pub fn with_step(step: f32) -> Self {
        let step = if step.is_finite() && step > 0.0 {
            step
        } else {
            1.0 / 60.0
        };
        Self {
            step,
            max_steps: Self::DEFAULT_MAX_STEPS,
            accumulator: 0.0,
            warned_double: false,
            tick: systems::physics::TickCheck::default(),
        }
    }

    /// Replaces the per-call step ceiling — see the type's docs. 0 is taken as 1.
    #[must_use]
    pub fn with_max_steps(mut self, max_steps: u32) -> Self {
        self.max_steps = max_steps.max(1);
        self
    }

    /// Spends `dt` seconds of frame time in whole steps of physics, and returns how many ran.
    ///
    /// The first call on a world checks the step against the world's substeps (see the type's
    /// docs), and so does the first after the world is replaced by one at another rate.
    ///
    /// Time short of a full step is kept for the next call; a negative or non-finite `dt` adds
    /// nothing. This steps physics only — call [`sync_transforms`] afterwards to make the result
    /// visible.
    ///
    /// Each step runs the gameplay controllers first, in the order `GameplayPhysicsPlugin` runs
    /// them — vehicles, characters, the fight clock, hit detection — and then the rigid step
    /// they feed. They did not run here at all, so a car on this driver sat still with its
    /// throttle down. Do not also add `GameplayPhysicsPlugin`: that is a second driver of the same
    /// controllers, as `PhysicsPlugin` is of the rigid step.
    ///
    /// A [`KinematicTarget`](crate::physics::components::KinematicTarget) is reached across the
    /// call's steps, not in the first: a target set once a frame is cut into one piece per step
    /// (position along the line, rotation along the short arc), so a body the game moves every
    /// frame moves at the speed it asked for. It used to make the whole move in the first step and
    /// stand still for the rest — at 240 Hz and 60 fps, four times too fast in jerks, which threw
    /// a ball off a board just starting to tilt (`labirent`). The target itself is left as it was.
    ///
    /// A kinematic body **moved outside the step** — its `Transform` written by an animation or the
    /// game — is carried there by the step as if to a target (`RigidBody::pose_driven`), and is cut
    /// across the call's steps the same way: its `Transform` is put on the step's share of the way
    /// before each step, from where the last step left it.
    pub fn advance(&mut self, world: &mut crate::core::World, dt: f32) -> u32 {
        use crate::physics::components::KinematicTarget;
        if world
            .get_resource::<crate::plugins::PhysicsSteppedBySchedule>()
            .is_some()
            && !self.warned_double
        {
            self.warned_double = true;
            tracing::warn!(
                "[Physics] FixedPhysics::advance on a world a PhysicsPlugin already steps: the rigid step runs twice a frame. Use one of the two."
            );
        }
        if let Some(physics) = world.get_resource::<PhysicsWorld>() {
            self.tick.check(&physics, self.step, "FixedPhysics");
        }
        let steps = self.plan(dt);
        // Each driven body's pose now and where the caller wants it after the last step.
        let driven: Vec<(Entity, Transform, KinematicTarget)> = if steps > 1 {
            let transforms = world.query::<&Transform>();
            world
                .query::<(Entity, &KinematicTarget)>()
                .iter()
                .filter_map(|(entity, t)| transforms.get(entity).map(|from| (entity, *from, *t)))
                .collect()
        } else {
            Vec::new()
        };
        // Each kinematic body moved outside the step since the last one: where that step left it, and
        // where it was moved to.
        let moved: Vec<(Entity, Transform, Transform)> = if steps > 1 {
            world
                .get_resource::<crate::physics::world::PhysicsWorld>()
                .map_or_else(Vec::new, |physics| {
                    let targeted = world.query::<&KinematicTarget>();
                    world
                        .query::<(Entity, &crate::physics::RigidBody, &Transform)>()
                        .iter()
                        .filter(|(entity, body, _)| {
                            body.is_kinematic() && targeted.get(*entity).is_none()
                        })
                        .filter_map(|(entity, _, now)| {
                            let last = physics.last_pose(entity.id(), entity.generation())?;
                            (last.position != now.position || last.rotation != now.rotation)
                                .then_some((entity, last, *now))
                        })
                        .collect()
                })
        } else {
            Vec::new()
        };
        // Bodies drawn between the steps (`systems::interpolation`): the poses either side of each.
        if world
            .get_resource::<crate::systems::interpolation::InterpolationHistory>()
            .is_none()
        {
            world.insert_resource(crate::systems::interpolation::InterpolationHistory::default());
        }
        for step in 0..steps {
            if let Some(mut history) =
                world.get_resource_mut::<crate::systems::interpolation::InterpolationHistory>()
            {
                history.begin_step(world);
            }
            if !moved.is_empty() {
                let f = (step + 1) as f32 / steps as f32;
                let mut transforms = world.query_mut::<&mut Transform>();
                for (id, from, goal) in &moved {
                    if let Some(mut t) = transforms.get_mut(*id) {
                        if step + 1 == steps {
                            t.position = goal.position;
                            t.rotation = goal.rotation;
                        } else {
                            t.position = from.position.lerp(goal.position, f);
                            t.rotation = from.rotation.slerp(goal.rotation, f);
                        }
                    }
                }
            }
            if !driven.is_empty() {
                let f = (step + 1) as f32 / steps as f32;
                let mut targets = world.query_mut::<&mut KinematicTarget>();
                for (id, from, goal) in &driven {
                    if let Some(mut t) = targets.get_mut(*id) {
                        *t = if step + 1 == steps {
                            *goal
                        } else {
                            KinematicTarget::new(
                                from.position.lerp(goal.position, f),
                                from.rotation.slerp(goal.rotation, f),
                            )
                        };
                    }
                }
            }
            // Each part timed into the world's `FrameProfiler` when there is one, a scope per step:
            // `physics.vehicles`, `physics.characters`, `physics.step`, `physics.history`.
            // With `physics` alone too: see `physics` in this crate's Cargo.toml.
            {
                timed(world, "physics.vehicles", |world| {
                    gizmo_physics_dynamics::vehicle_controller_system(world, self.step);
                    gizmo_physics_dynamics::wheel_visual_system(world, self.step);
                    gizmo_physics_dynamics::boat_controller_system(world, self.step);
                    gizmo_physics_dynamics::sinking_system(world, self.step);
                });
                timed(world, "physics.characters", |world| {
                    gizmo_physics_dynamics::character_controller_system(world, self.step);
                    gizmo_physics_dynamics::fighter_frame_system(world, self.step);
                    gizmo_physics_dynamics::hit_detection_system(world, self.step);
                });
            }
            timed(world, "physics.step", |world| {
                systems::cpu_physics_step_system(world, self.step)
            });
            timed(world, "physics.history", |world| {
                if let Some(mut history) =
                    world.get_resource_mut::<crate::systems::interpolation::InterpolationHistory>()
                {
                    history.end_step(world);
                }
            });
        }
        let alpha = self.accumulator / self.step;
        if let Some(mut history) =
            world.get_resource_mut::<crate::systems::interpolation::InterpolationHistory>()
        {
            history.set_alpha(alpha);
        }
        steps
    }

    /// The bookkeeping half of [`advance`](Self::advance), without a world: adds `dt`, takes the
    /// whole steps out, applies the ceiling.
    fn plan(&mut self, dt: f32) -> u32 {
        if dt.is_finite() && dt > 0.0 {
            self.accumulator += dt;
        }
        let mut steps = 0;
        while self.accumulator >= self.step && steps < self.max_steps {
            self.accumulator -= self.step;
            steps += 1;
        }
        if steps == self.max_steps {
            self.accumulator = 0.0;
        }
        steps
    }

    /// The step length, in seconds.
    #[must_use]
    pub fn step(&self) -> f32 {
        self.step
    }

    /// How far the simulation is into the next step, `0.0..1.0` — the coefficient for
    /// `lerp(previous_pose, current_pose, alpha)` if the game keeps previous poses to blend.
    #[must_use]
    pub fn alpha(&self) -> f32 {
        (self.accumulator / self.step).clamp(0.0, 1.0)
    }

    /// Forgets the time owed — for a pause, or a level restart, where the time that passed
    /// should not be simulated afterwards.
    pub fn reset(&mut self) {
        self.accumulator = 0.0;
    }
}

impl Default for FixedPhysics {
    /// 60 steps per second.
    fn default() -> Self {
        Self::new(60)
    }
}

/// Plays a `SimpleApp` game's own update hook frame by frame, with no window, GPU or event loop —
/// what a game's headless `--test` mode runs on.
///
/// Build the game's scene into a plain [`World`] (meshes and materials need no GPU to exist as
/// components; [`HeadlessFrames::font`] gives HUD text a real font), hand the world over, and
/// call [`frame`](Self::frame) with the same `update` function the game gives
/// [`replace_update`](crate::app::App::replace_update):
///
/// ```no_run
/// # use gizmo::prelude::*;
/// # use gizmo::core::input::Input;
/// # use gizmo::simple::{HeadlessFrames, SimpleSceneState};
/// # struct Game { won: bool }
/// # fn setup(world: &mut World, _font: gizmo::renderer::text::FontId) -> Game { Game { won: false } }
/// # fn update(world: &mut World, _s: &mut SimpleSceneState, _dt: f32, _input: &Input) {}
/// let mut world = World::new();
/// let game = setup(&mut world, HeadlessFrames::font());
/// world.insert_resource(game);
/// let mut run = HeadlessFrames::new(world);
/// while run.elapsed < 60.0 && !run.world.get_resource::<Game>().is_some_and(|g| g.won) {
///     run.frame(1.0 / 60.0, update);
/// }
/// ```
///
/// Each frame does what the windowed loop does around the hook: the hook runs with the frame's
/// `dt` and an [`Input`] in which nothing is held, then the deferred commands it (and the systems
/// it drove) queued are applied. That last part is the reason this exists rather than a loop in
/// every game: the first headless test written that way left it out, and a building whose blocks
/// shattered on screen reported none — they were latched broken and never despawned, because
/// fracture despawns through the command queue (2026-11-04, `vinc`).
///
/// Plugins the game adds go in with [`add_plugin`](Self::add_plugin): their fixed-step systems
/// run as many times as the frame's time owes and their per-frame systems once, before the hook —
/// the windowed loop's order. After the hook it advances the clocks the draw path would (tweens,
/// typewriters, camera shakes, the screen fade) and ends the frame's debug lines, as
/// [`prepare_frame`](crate::systems::render::prepare_frame) does. The event queues turn over at the
/// frame's start, as in the windowed loop (`run_fixed_and_update`): what a frame sends, the next
/// reads. What it does **not** do: load assets or draw.
#[non_exhaustive]
pub struct HeadlessFrames {
    /// The game's world. Read its resources between frames to see how the game is going.
    pub world: World,
    /// The scene state handed to the hook, as `with_simple_scene` would start it.
    pub state: SimpleSceneState,
    /// The input handed to the hook: nothing pressed, unless the caller writes into it —
    /// `run.input.on_key_pressed(KeyCode::KeyW as u32)` before a frame holds W from then on, and
    /// is "just pressed" on that one frame, as in the windowed loop.
    pub input: Input,
    /// Frames played.
    pub frames: u64,
    /// Seconds played: the sum of every `dt` given to [`frame`](Self::frame).
    pub elapsed: f32,
    schedule: crate::core::system::Schedule,
    update_schedule: crate::core::system::Schedule,
}

impl crate::app::AppLike for HeadlessFrames {
    fn parts_mut(&mut self) -> crate::app::plugin::AppParts<'_> {
        crate::app::plugin::AppParts {
            world: &mut self.world,
            schedule: &mut self.schedule,
            update_schedule: &mut self.update_schedule,
        }
    }
}

impl HeadlessFrames {
    /// Takes over a world that already holds the game's scene and resources, and adds what
    /// [`with_simple_scene`](SimpleAppExt::with_simple_scene) adds after a game's setup: a
    /// physics world with Earth gravity unless the game made its own, an empty `Gizmos`, and an
    /// asset manager. A game that relied on the scene's physics world and was played without it
    /// simply never moved (`labirent`, the second game this was written for).
    #[must_use]
    pub fn new(mut world: World) -> Self {
        insert_scene_defaults(&mut world, AssetManager::new());
        Self {
            world,
            state: SimpleSceneState::default(),
            input: Input::default(),
            frames: 0,
            elapsed: 0.0,
            schedule: crate::core::system::Schedule::new(),
            update_schedule: crate::core::system::Schedule::new(),
        }
    }

    /// Builds a plugin into this run, as `App::add_plugin` would — the game's `LifetimePlugin`,
    /// say, without which nothing a `DespawnAfter` marks is ever removed.
    #[must_use]
    pub fn add_plugin(mut self, plugin: impl crate::app::Plugin) -> Self {
        plugin.build(&mut self);
        self
    }

    /// Plays one frame of `dt` seconds: the plugins' fixed steps and per-frame systems, then
    /// `update`, then the deferred commands.
    pub fn frame(
        &mut self,
        dt: f32,
        update: impl FnOnce(&mut World, &mut SimpleSceneState, f32, &Input),
    ) {
        // What the windowed loop does before its schedules: the input as a resource for systems
        // that read it (`UiPlugin`'s do, and stop the frame without it), and the clock.
        self.world.insert_resource(self.input.clone());
        let sim_dt = crate::app::frame::advance_time(&mut self.world, dt);
        crate::app::frame::run_fixed_and_update(
            &mut self.world,
            &mut self.schedule,
            &mut self.update_schedule,
            sim_dt,
            dt,
        );
        update(&mut self.world, &mut self.state, dt, &self.input);
        self.world.apply_commands();
        // What the draw path advances once a frame and game logic waits on: tweens, typewriters,
        // the screen fade (`zindan` takes the stairs when its fade has gone dark).
        crate::systems::render::advance_frame_clocks(&mut self.world);
        // The game's sounds, as `RenderWorld::prepare` runs them in a window.
        #[cfg(all(feature = "audio", feature = "physics"))]
        crate::systems::audio::game_audio_frame(&mut self.world);
        // And the frame's debug lines end, as `prepare_frame` ends them before a draw: a line drawn
        // every frame is one line, not one more per frame for the whole run.
        crate::systems::render::end_debug_line_frame(&mut self.world);
        // The windowed loop ends a frame by turning this frame's edges into history: a key pressed
        // between two frames is "just pressed" for one frame, then only held.
        self.input.begin_frame();
        self.frames += 1;
        self.elapsed += dt;
    }

    /// A font for HUD text, loaded without a renderer: the engine's built-in synthetic face.
    /// Text spawned with it is a real `Text` component; it is simply never drawn.
    #[must_use]
    pub fn font() -> crate::renderer::text::FontId {
        crate::renderer::text::FontLibrary::new()
            .load(crate::renderer::text::synthetic::synthetic_face())
            .expect("the built-in synthetic face always parses")
    }
}

/// How long one [`GpuFrames::frame`] took, by part.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct GpuFrameTimes {
    /// The game's part: input, clock, fixed steps and update systems, the update hook, the
    /// deferred commands and asset loading — what the windowed loop does before its sync point.
    pub game: std::time::Duration,
    /// The sync point: the render stage taking what the draw needs from the world (extraction,
    /// culling, batching, uploads).
    pub prepare: std::time::Duration,
    /// Recording the draw and submitting it.
    pub record: std::time::Duration,
    /// Waiting for the GPU to finish the frame.
    pub gpu: std::time::Duration,
}

impl GpuFrameTimes {
    /// The whole frame.
    #[must_use]
    pub fn total(&self) -> std::time::Duration {
        self.game + self.prepare + self.record + self.gpu
    }
}

/// Why [`GpuFrames::new`] made nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum GpuFramesError {
    /// No GPU adapter at all.
    NoAdapter,
    /// Only a software one (llvmpipe, WARP): what it measures is not what a player's GPU does.
    /// [`GpuFrames::on_any_adapter`] draws on it.
    SoftwareAdapter,
}

impl std::fmt::Display for GpuFramesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GpuFramesError::NoAdapter => write!(f, "no GPU adapter"),
            GpuFramesError::SoftwareAdapter => write!(
                f,
                "only a software GPU adapter, which measures nothing a player sees"
            ),
        }
    }
}

impl std::error::Error for GpuFramesError {}

/// The windowed loop's frame — the game's part, then the draw — with no window: the scene built
/// by the same setup [`with_simple_scene`](SimpleAppExt::with_simple_scene) takes, drawn by the
/// same render stage, into a texture nobody sees. For measuring a game's frame, draw included,
/// without putting a window on anyone's screen (a benchmark, a stress scene on CI):
///
/// ```no_run
/// # use gizmo::prelude::*;
/// # use gizmo::core::input::Input;
/// # use gizmo::simple::{GpuFrames, SimpleSceneState};
/// # fn update(world: &mut World, _s: &mut SimpleSceneState, _dt: f32, _input: &Input) {}
/// let mut run = GpuFrames::new(1600, 900, |scene, _state| {
///     // what the game's `with_simple_scene` closure does
/// })
/// .expect("a hardware GPU");
/// let times = run.frame(1.0 / 60.0, update);
/// println!("{:?}", times.total());
/// ```
///
/// Unlike the window, the draw is not on a render thread and not overlapped with the next
/// frame's update: a frame here costs the sum of its parts, the window's at most that. Nothing is
/// presented, so no display's vsync paces it. The overlay UI (egui) is not drawn.
///
/// `GIZMO_SCREENSHOT` (with `_FRAME`, `_COUNT`, `_EXIT`) writes frames to PNG files as it does for a
/// window, so a game's look can be checked without one; `_EXIT=1` puts an `AppExit` in the world
/// after the last, for the caller's loop to stop on.
#[non_exhaustive]
pub struct GpuFrames {
    /// The game's world.
    pub world: World,
    /// The scene state handed to the hook.
    pub state: SimpleSceneState,
    /// The input handed to the hook: nothing pressed unless the caller writes into it.
    pub input: Input,
    /// Frames played.
    pub frames: u64,
    /// Seconds played: the sum of every `dt` given to [`frame`](Self::frame).
    pub elapsed: f32,
    schedule: crate::core::system::Schedule,
    update_schedule: crate::core::system::Schedule,
    renderer: Renderer,
    stage: systems::render::RenderWorld,
    target: wgpu::Texture,
    view: wgpu::TextureView,
    screenshot: Option<gizmo_renderer::capture::CaptureRequest>,
}

impl crate::app::AppLike for GpuFrames {
    fn parts_mut(&mut self) -> crate::app::plugin::AppParts<'_> {
        crate::app::plugin::AppParts {
            world: &mut self.world,
            schedule: &mut self.schedule,
            update_schedule: &mut self.update_schedule,
        }
    }
}

impl GpuFrames {
    /// A renderer of `width` × `height` on the machine's hardware GPU, and the scene `setup`
    /// builds on it, as the windowed app builds it: the world holds the window's size, the GPU's
    /// creation side (`GpuContext`) and a cvar registry before `setup` runs, and the simple
    /// scene's defaults after.
    pub fn new(
        width: u32,
        height: u32,
        setup: impl FnOnce(&mut SceneBuilder, &mut SimpleSceneState),
    ) -> Result<Self, GpuFramesError> {
        if !pollster::block_on(Renderer::headless_adapter_available()) {
            return Err(GpuFramesError::NoAdapter);
        }
        if pollster::block_on(Renderer::headless_adapter_is_software()) {
            return Err(GpuFramesError::SoftwareAdapter);
        }
        Self::on_any_adapter(width, height, setup)
    }

    /// The same, drawn by whatever adapter there is, a software one (lavapipe, WARP) too: for
    /// frames that are looked at, not timed — a picture made on a server or a cluster's node with
    /// no GPU. The picture is the GPU's but for rounding; a frame takes a good part of a second
    /// instead of milliseconds.
    pub fn on_any_adapter(
        width: u32,
        height: u32,
        setup: impl FnOnce(&mut SceneBuilder, &mut SimpleSceneState),
    ) -> Result<Self, GpuFramesError> {
        if !pollster::block_on(Renderer::headless_adapter_available()) {
            return Err(GpuFramesError::NoAdapter);
        }
        let renderer = pollster::block_on(Renderer::new_headless(width, height, None));
        Ok(Self::drawn_by(renderer, width, height, setup))
    }

    /// Another scene on a renderer that has drawn one ([`into_renderer`](Self::into_renderer)): its
    /// frames are those of a new renderer, without the wait for one
    /// ([`Renderer::begin_scene`]). For many pictures one after another.
    pub fn on_renderer(
        mut renderer: Renderer,
        width: u32,
        height: u32,
        setup: impl FnOnce(&mut SceneBuilder, &mut SimpleSceneState),
    ) -> Self {
        renderer.begin_scene(width, height);
        Self::drawn_by(renderer, width, height, setup)
    }

    /// The renderer, the scene done with: for the next one ([`on_renderer`](Self::on_renderer)).
    #[must_use]
    pub fn into_renderer(self) -> Renderer {
        self.renderer
    }

    fn drawn_by(
        mut renderer: Renderer,
        width: u32,
        height: u32,
        setup: impl FnOnce(&mut SceneBuilder, &mut SimpleSceneState),
    ) -> Self {
        let mut world = World::new();
        world.insert_resource(gizmo_core::cvar::CVarRegistry::new());
        world.insert_resource(gizmo_core::window::WindowInfo {
            width: width as f32,
            height: height as f32,
        });
        world.insert_resource(renderer.gpu_context());
        // The simple scene's defaults, as `with_simple_scene` sets them before the game's setup.
        renderer.gpu_physics = None;
        renderer.ssr = None;
        renderer.ssgi = None;
        let mut state = SimpleSceneState::default();
        let mut asset_manager = AssetManager::new();
        {
            let mut builder = SceneBuilder {
                world: &mut world,
                renderer: &mut renderer,
                asset_manager: &mut asset_manager,
            };
            setup(&mut builder, &mut state);
        }
        insert_scene_defaults(&mut world, asset_manager);
        let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gpu-frames-target"),
            size: wgpu::Extent3d {
                width: renderer.config.width,
                height: renderer.config.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: renderer.config.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: renderer.output_view_formats(),
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            world,
            state,
            input: Input::default(),
            frames: 0,
            elapsed: 0.0,
            schedule: crate::core::system::Schedule::new(),
            update_schedule: crate::core::system::Schedule::new(),
            renderer,
            stage: systems::render::RenderWorld::new(),
            target,
            view,
            screenshot: gizmo_renderer::capture::CaptureRequest::from_env(),
        }
    }

    /// Builds a plugin into this run, as `App::add_plugin` would.
    #[must_use]
    pub fn add_plugin(mut self, plugin: impl crate::app::Plugin) -> Self {
        plugin.build(&mut self);
        self
    }

    /// Runs `settings` before every frame is prepared, with the world to read and the renderer to set:
    /// [`RenderWorld::with_settings`](systems::render::RenderWorld::with_settings), as the windowed app's
    /// own stage has it.
    #[must_use]
    pub fn with_settings(
        mut self,
        settings: impl FnMut(&World, &mut Renderer) + gizmo_app::ConditionalSend + 'static,
    ) -> Self {
        self.stage = self.stage.with_settings(settings);
        self
    }

    /// Plays one frame of `dt` seconds and draws it: the plugins' fixed steps and per-frame
    /// systems, `update`, the deferred commands and the assets that finished loading; then the
    /// render stage's sync point and its draw, submitted and waited for. Returns how long each
    /// part took.
    pub fn frame(
        &mut self,
        dt: f32,
        update: impl FnOnce(&mut World, &mut SimpleSceneState, f32, &Input),
    ) -> GpuFrameTimes {
        use gizmo_app::RenderStage;
        let began = gizmo_core::time::Instant::now();
        self.world.insert_resource(self.input.clone());
        let sim_dt = crate::app::frame::advance_time(&mut self.world, dt);
        crate::app::frame::run_fixed_and_update(
            &mut self.world,
            &mut self.schedule,
            &mut self.update_schedule,
            sim_dt,
            dt,
        );
        update(&mut self.world, &mut self.state, dt, &self.input);
        self.world.apply_commands();
        // The assets that finished loading, as the windowed loop's `run_asset_loading`.
        if let Some(gpu) = self
            .world
            .get_resource::<gizmo_renderer::GpuContext>()
            .map(|g| g.clone())
        {
            if let Some(mut assets) = self.world.remove_resource::<AssetManager>() {
                gpu.run_asset_loading(&mut self.world, &mut assets);
                self.world.insert_resource(assets);
            }
        }
        let synced = gizmo_core::time::Instant::now();
        self.stage.prepare(&mut self.world, &mut self.renderer);
        let prepared = gizmo_core::time::Instant::now();
        let mut encoder =
            self.renderer
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("gpu-frames"),
                });
        self.stage
            .draw(&mut encoder, &self.view, &mut self.renderer);
        // (What `draw` does not see: wgpu checks and translates every command here, then hands them over.)
        let drawn = gizmo_core::time::Instant::now();
        let commands = encoder.finish();
        let finished = gizmo_core::time::Instant::now();
        self.renderer.queue.submit(std::iter::once(commands));
        let recorded = gizmo_core::time::Instant::now();
        self.renderer
            .draw_laps
            .push(("frame.finish", finished - drawn));
        self.renderer
            .draw_laps
            .push(("frame.submit", recorded - finished));
        let _ = self.renderer.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        let done = gizmo_core::time::Instant::now();
        // The forward-only path builds what a frame first asks for (the sun's shadow, the rain) off the
        // frame, which a window draws on without. Here the next frame has it: a picture of a few frames
        // showed a scene with no shadows.
        #[cfg(gizmo_forward_only)]
        while self.renderer.scene.forward_pipelines_building() {
            std::thread::sleep(std::time::Duration::from_millis(2));
            gizmo_renderer::pipeline::poll_forward_pipelines(&mut self.renderer);
        }
        if let Some(request) = &self.screenshot {
            if let Some(path) = request.path_for(self.frames) {
                match gizmo_renderer::capture::texture_to_png(
                    &self.renderer.device,
                    &self.renderer.queue,
                    &self.target,
                    &path,
                ) {
                    Ok(()) => {
                        tracing::info!(path = %path.display(), frame = self.frames, "[GpuFrames] frame written")
                    }
                    Err(error) => {
                        tracing::error!(path = %path.display(), ?error, "[GpuFrames] the frame could not be written")
                    }
                }
                if request.exit_after && request.is_last(self.frames) {
                    self.world.insert_resource(gizmo_core::window::AppExit);
                }
            }
        }
        self.input.begin_frame();
        if let Some(mut profiler) = self
            .world
            .get_resource_mut::<gizmo_core::profiler::FrameProfiler>()
        {
            profiler.end_frame();
        }
        self.frames += 1;
        self.elapsed += dt;
        GpuFrameTimes {
            game: synced - began,
            prepare: prepared - synced,
            record: recorded - prepared,
            gpu: done - recorded,
        }
    }

    /// The last frame drawn, read back: `width × height` pixels of 4 bytes, row after row from
    /// the top, in the target's format (RGBA, sRGB, unless the renderer chose otherwise). Waits for
    /// the GPU, which only a computer can: in a browser, [`read_back`](Self::read_back).
    #[must_use]
    pub fn capture(&self) -> Vec<u8> {
        pollster::block_on(self.read_back())
    }

    /// [`capture`](Self::capture) to be awaited. A browser answers a read only once the page's
    /// script has given it back its turn, so a page cannot wait for the pixels, only await them; on
    /// a computer they are read by the time this returns, and the future is done when first asked.
    /// Empty if the GPU could not give them.
    pub fn read_back(&self) -> impl std::future::Future<Output = Vec<u8>> + use<> {
        use std::sync::{Arc, Mutex, PoisonError};
        use std::task::{Poll, Waker};
        let (w, h) = (self.target.width(), self.target.height());
        // A copy's rows are padded to 256 bytes.
        let padded = (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let staging = self.renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gpu-frames-readback"),
            size: u64::from(padded * h),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder =
            self.renderer
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("gpu-frames-capture"),
                });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.renderer.queue.submit(Some(encoder.finish()));
        // Whether the buffer was mapped, once the GPU says; and who to wake then.
        let answer: Arc<Mutex<(Option<bool>, Option<Waker>)>> = Arc::default();
        let told = Arc::clone(&answer);
        staging
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |mapped| {
                let mut told = told.lock().unwrap_or_else(PoisonError::into_inner);
                told.0 = Some(mapped.is_ok());
                if let Some(waker) = told.1.take() {
                    waker.wake();
                }
            });
        // A computer's GPU answers here; a browser's after this returns, as nothing waits there.
        let _ = self.renderer.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        std::future::poll_fn(move |cx| {
            let mut answer = answer.lock().unwrap_or_else(PoisonError::into_inner);
            match answer.0 {
                None => {
                    answer.1 = Some(cx.waker().clone());
                    Poll::Pending
                }
                Some(false) => Poll::Ready(Vec::new()),
                Some(true) => {
                    let data = staging
                        .slice(..)
                        .get_mapped_range()
                        .expect("a just-mapped buffer's full range is always valid");
                    Poll::Ready(
                        data.chunks(padded as usize)
                            .flat_map(|row| row[..(w * 4) as usize].iter().copied())
                            .collect(),
                    )
                }
            }
        })
    }
}

/// Adds [`with_simple_scene`](SimpleAppExt::with_simple_scene) to an `App<SimpleSceneState>`.
pub trait SimpleAppExt {
    /// Installs a setup closure that builds the scene through a [`SceneBuilder`], and wires the
    /// fly camera, the physics world and the default lighting around it.
    fn with_simple_scene<F>(self, setup_fn: F) -> Self
    where
        F: FnOnce(&mut SceneBuilder, &mut SimpleSceneState) + 'static;
}

/// What [`SimpleAppExt::with_simple_scene`] adds to the world once the game's setup has run:
/// the asset manager, and — **unless the setup inserted its own** — a `PhysicsWorld` with Earth
/// gravity and an empty [`Gizmos`](crate::renderer::Gizmos) for the frame's debug lines.
///
/// Without `Gizmos` a game's `get_resource_mut::<Gizmos>()` found nothing and its
/// `draw_line` calls went nowhere, with no word said: the crane's rope in `vinc` was simply not
/// there (`docs/CAPABILITY_GAPS.md` §C16q). Nothing draws into it on its own, so an empty one
/// changes no picture.
///
/// The physics world used to be inserted unconditionally, after the setup, so a game that set
/// its own gravity there had it silently replaced — found writing `lobut`
/// (`docs/CAPABILITY_GAPS.md` §C11). The default one is marked as such
/// ([`DefaultPhysicsWorld`](crate::plugins::DefaultPhysicsWorld)): a `PhysicsPlugin` added after it
/// (a `HeadlessFrames` run) builds its own in its place, where it keeps a world the game made.
fn insert_scene_defaults(world: &mut crate::core::World, asset_manager: AssetManager) {
    if world.get_resource::<PhysicsWorld>().is_none() {
        world.insert_resource(PhysicsWorld::new().with_gravity(Vec3::new(0.0, -9.81, 0.0)));
        world.insert_resource(crate::plugins::DefaultPhysicsWorld);
    }
    if world.get_resource::<crate::renderer::Gizmos>().is_none() {
        world.insert_resource(crate::renderer::Gizmos::default());
    }
    world.insert_resource(asset_manager);
}

impl SimpleAppExt for App<SimpleSceneState> {
    fn with_simple_scene<F>(self, setup_fn: F) -> Self
    where
        F: FnOnce(&mut SceneBuilder, &mut SimpleSceneState) + 'static,
    {
        self.set_setup(move |world, renderer| {
            let mut asset_manager = AssetManager::new();
            // The simple scene's defaults, set ONCE, before the game's setup — so a game that
            // wants one of them back turns it on there. They used to be forced off in the render
            // closure every frame, which also switched off the GPU particle system and so made
            // `ParticleEmitter` do nothing in every `SimpleApp` game; the particle system is now
            // free when idle and stays on. The fluid is not here either: none is built until a
            // scene has one (`Renderer::fluid_or_build`), and taking it away here took a
            // `FluidSimulation`'s water away with it.
            renderer.gpu_physics = None;
            renderer.ssr = None;
            renderer.ssgi = None;

            let mut state = SimpleSceneState::default();

            let mut builder = SceneBuilder {
                world,
                renderer,
                asset_manager: &mut asset_manager,
            };

            setup_fn(&mut builder, &mut state);

            insert_scene_defaults(world, asset_manager);
            state
        })
        .set_update(simple_scene_update)
        // Drawn from a copy of the game world (`RenderWorld`): the draw is handed only the copy.
        .set_render_stage(systems::render::RenderWorld::new())
    }
}

/// The convex hull of a convex outline extruded along Y by `depth`, centred: the shape
/// [`MeshData::convex_extrusion`](crate::renderer::components::MeshData::convex_extrusion) draws.
fn convex_extrusion_collider(points: &[[f32; 2]], depth: f32) -> Collider {
    let h = depth / 2.0;
    let corners: Vec<Vec3> = points
        .iter()
        .flat_map(|p| [Vec3::new(p[0], -h, p[1]), Vec3::new(p[0], h, p[1])])
        .collect();
    Collider::convex_hull(&corners)
}

/// A ring extruded along Y by `depth` as one convex hull per slice — the slice from `inner[i]`,
/// `outer[i]` to the next pair — so a body can pass through its hole. Outlines that do not pair
/// point for point give the outer outline's hull: what the ring would be with its hole filled.
fn ring_extrusion_collider(inner: &[[f32; 2]], outer: &[[f32; 2]], depth: f32) -> Collider {
    if inner.len() != outer.len() || outer.len() < 3 {
        return convex_extrusion_collider(outer, depth);
    }
    let h = depth / 2.0;
    let n = outer.len();
    Collider::compound((0..n).map(|i| {
        let j = (i + 1) % n;
        let corners: Vec<Vec3> = [outer[i], outer[j], inner[i], inner[j]]
            .iter()
            .flat_map(|p| [Vec3::new(p[0], -h, p[1]), Vec3::new(p[0], h, p[1])])
            .collect();
        (Transform::default(), Collider::convex_hull(&corners))
    }))
}

#[cfg(test)]
mod gpu_frames_tests {
    use super::*;

    /// **A frame is drawn with no window**: a red cube before the camera is red in the middle of
    /// the picture and not at its corner, and every frame reports its parts. Skipped without a
    /// hardware GPU, as every GPU test is.
    #[test]
    fn gpu_frames_draw_the_scene_with_no_window() {
        let _gpu = crate::test_gpu::gpu_lock();
        let Ok(mut run) = GpuFrames::new(160, 90, |scene, state| {
            scene.spawn_camera(state, Vec3::new(0.0, 1.5, 5.0), Vec3::ZERO);
            scene.spawn_cube(Vec3::ZERO, 2.0, Vec3::new(0.9, 0.1, 0.1));
        }) else {
            return;
        };
        let mut last = GpuFrameTimes::default();
        for _ in 0..3 {
            last = run.frame(1.0 / 60.0, |_, _, _, _| {});
        }
        assert_eq!(run.frames, 3);
        assert!(
            last.total() > std::time::Duration::ZERO && last.gpu > std::time::Duration::ZERO,
            "{last:?}"
        );
        let pixels = run.capture();
        assert_eq!(pixels.len(), 160 * 90 * 4);
        let at = |x: usize, y: usize| {
            let i = (y * 160 + x) * 4;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        };
        let (middle, corner) = (at(80, 45), at(2, 2));
        assert!(
            middle[0] > middle[1].saturating_add(40) && middle[0] > middle[2].saturating_add(40),
            "the cube is red: {middle:?}"
        );
        assert_ne!(middle, corner, "the cube is not the background");
    }

    /// **A game's sounds go with its drawn frame**: the stage a `SimpleApp` window draws with
    /// (`RenderWorld`) starts a sound the game placed in the world, the game calling nothing.
    #[cfg(feature = "audio")]
    #[test]
    fn a_drawn_frame_plays_the_sounds_placed_in_the_world() {
        use crate::audio::{AudioManager, AudioSource};
        let _gpu = crate::test_gpu::gpu_lock();
        let Ok(mut run) = GpuFrames::new(32, 32, |scene, state| {
            scene.spawn_camera(state, Vec3::new(0.0, 1.5, 5.0), Vec3::ZERO);
            let (mut audio, _mix) = AudioManager::offline(2, 44_100);
            audio.load_samples("hum", &[0.5; 4410], 44_100);
            scene.world.insert_resource(audio);
            scene.world.spawn_bundle((
                Transform::new(Vec3::ZERO),
                AudioSource::new("hum").with_loop(true),
            ));
        }) else {
            return;
        };
        run.frame(1.0 / 60.0, |_, _, _, _| {});
        let started = run
            .world
            .query::<&AudioSource>()
            .iter()
            .all(|s| s.has_played && s._internal_sink_id.is_some());
        assert!(started, "the source was not started by the drawn frame");
    }

    /// **A renderer goes on to another scene as a new one would begin it**: after another scene, at
    /// another size and at its own, the same pixels after every frame — nothing of the last in the
    /// anti-aliasing's history, nor in where things were.
    #[test]
    fn a_second_scene_on_a_renderer_is_the_one_a_new_renderer_draws() {
        let _gpu = crate::test_gpu::gpu_lock();
        let cube = |scene: &mut SceneBuilder, state: &mut SimpleSceneState| {
            scene.spawn_camera(state, Vec3::new(0.0, 1.5, 5.0), Vec3::ZERO);
            scene.spawn_cube(Vec3::ZERO, 2.0, Vec3::new(0.9, 0.1, 0.1));
        };
        let two = |scene: &mut SceneBuilder, state: &mut SimpleSceneState| {
            scene.spawn_camera(state, Vec3::new(3.0, 0.5, 4.0), Vec3::ZERO);
            scene.spawn_cube(Vec3::new(1.0, 0.0, 0.0), 1.0, Vec3::new(0.1, 0.2, 0.9));
            scene.spawn_cube(Vec3::new(-1.0, 0.5, 0.0), 1.5, Vec3::new(0.1, 0.9, 0.2));
        };
        let draw = |run: &mut GpuFrames| -> Vec<Vec<u8>> {
            let mut frame = |_| {
                run.frame(1.0 / 60.0, |_, _, _, _| {});
                run.capture()
            };
            (0..5).map(&mut frame).collect()
        };
        let Ok(mut run) = GpuFrames::new(160, 90, cube) else {
            return;
        };
        let first = draw(&mut run);
        for (width, height) in [(200, 120), (160, 90)] {
            let mut other = GpuFrames::on_renderer(run.into_renderer(), width, height, two);
            assert_eq!(draw(&mut other)[0].len(), (width * height * 4) as usize);
            run = GpuFrames::on_renderer(other.into_renderer(), 160, 90, cube);
            for (k, (again, new)) in draw(&mut run).iter().zip(&first).enumerate() {
                let off = again.iter().zip(new).filter(|(a, b)| a != b).count();
                assert_eq!(off, 0, "frame {k} after one of {width}x{height}");
            }
        }
    }
}

#[cfg(test)]
mod extrusion_collider_tests {
    use super::*;
    use crate::math::Quat;
    use crate::physics::components::ColliderShape;

    fn square() -> Vec<[f32; 2]> {
        vec![[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]]
    }

    fn circle(radius: f32, n: usize) -> Vec<[f32; 2]> {
        (0..n)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / n as f32;
                [radius * a.cos(), radius * a.sin()]
            })
            .collect()
    }

    /// **An extrusion collides as itself.** It collided as a unit sphere whatever its outline: a flat
    /// slab 0.2 thick had a 2 m ball for a body. The hull's box is the solid's box.
    #[test]
    fn a_convex_extrusion_collides_as_its_hull() {
        let collider = convex_extrusion_collider(&square(), 0.2);
        assert!(matches!(collider.shape, ColliderShape::ConvexHull(_)));
        let aabb = collider.compute_aabb(Vec3::ZERO, Quat::IDENTITY);
        assert!(
            (Vec3::from(aabb.min) - Vec3::new(-0.5, -0.1, -0.5)).length() < 1e-5,
            "{aabb:?}"
        );
        assert!(
            (Vec3::from(aabb.max) - Vec3::new(0.5, 0.1, 0.5)).length() < 1e-5,
            "{aabb:?}"
        );
    }

    /// **A ring collides as its slices, so its hole is a hole**: one hull per slice, together
    /// spanning the outer outline, none reaching the centre.
    #[test]
    fn a_ring_extrusion_collides_as_its_slices() {
        let (inner, outer) = (circle(0.25, 16), circle(0.5, 16));
        let collider = ring_extrusion_collider(&inner, &outer, 0.2);
        let ColliderShape::Compound(parts) = &collider.shape else {
            panic!("a ring is not one hull")
        };
        assert_eq!(parts.len(), 16);
        let aabb = collider.compute_aabb(Vec3::ZERO, Quat::IDENTITY);
        assert!(
            (aabb.max.x - 0.5).abs() < 1e-5 && (aabb.min.x + 0.5).abs() < 1e-5,
            "{aabb:?}"
        );
        for (_, part) in parts {
            let ColliderShape::ConvexHull(hull) = &**part else {
                panic!("a slice is not a hull")
            };
            let nearest = hull
                .vertices
                .iter()
                .map(|v| Vec3::new(v.x, 0.0, v.z).length())
                .fold(f32::MAX, f32::min);
            assert!(nearest > 0.24, "a slice reaches into the hole: {nearest}");
        }
        // Outlines that do not pair: the outer outline's hull, not a panic.
        let filled = ring_extrusion_collider(&circle(0.25, 8), &outer, 0.2);
        assert!(matches!(filled.shape, ColliderShape::ConvexHull(_)));
    }
}

#[cfg(test)]
mod fly_camera_tests {
    //! The engine's own fly camera — the one every `SimpleApp` gets, and the one nothing had
    //! ever asserted on, because it lived inside an `set_update` closure that needs a window to
    //! reach. [`SimpleSceneState::fly_step`] is that closure's body, and this is what it does.

    use super::*;
    use crate::core::input::{GamepadAxis, GamepadId, MoveKeys};

    fn state() -> SimpleSceneState {
        SimpleSceneState {
            camera_speed: 10.0,
            camera_pitch: 0.0,
            camera_yaw: 0.0,
            camera_pos: Vec3::ZERO,
        }
    }

    /// The defect this camera did NOT have — pinned so it cannot acquire it. Four demos in this
    /// repository did, and each of them was one `if` away from this shape.
    #[test]
    fn a_diagonal_is_not_faster_than_a_straight_push() {
        let mut straight = state();
        let mut input = Input::new();
        input.on_key_pressed(MoveKeys::WASD.forward);
        straight.fly_step(&input, 1.0);

        let mut diagonal = state();
        input.on_key_pressed(MoveKeys::WASD.right);
        diagonal.fly_step(&input, 1.0);

        let (a, b) = (straight.camera_pos.length(), diagonal.camera_pos.length());
        assert!(
            (a - 10.0).abs() < 1e-4,
            "one key should travel speed × dt, got {a}"
        );
        assert!(
            (b - a).abs() < 1e-4,
            "the diagonal travelled {b} against {a} — the 41 % bug"
        );
    }

    /// What a pad buys: the amount, which a key cannot express. Half a tilt is a walk.
    #[test]
    fn the_left_stick_flies_the_camera_and_carries_its_amount() {
        let mut input = Input::new();
        let id = GamepadId::new(0);
        input.on_gamepad_connected(id, "test pad");
        input.on_gamepad_axis(id, GamepadAxis::LeftStickY, 1.0);

        let mut full = state();
        full.fly_step(&input, 1.0);
        assert!(
            full.camera_pos.length() > 9.0,
            "a full stick did not fly the camera: {:?}",
            full.camera_pos
        );

        // Past the 0.15 deadzone, well short of the rim.
        input.on_gamepad_axis(id, GamepadAxis::LeftStickY, 0.5);
        let mut half = state();
        half.fly_step(&input, 1.0);
        assert!(
            half.camera_pos.length() < full.camera_pos.length() * 0.8,
            "half a tilt must walk, not run: {} against {}",
            half.camera_pos.length(),
            full.camera_pos.length()
        );
        assert!(half.camera_pos.length() > 0.1, "…but it must move at all");
    }

    /// The vertical axis has no stick counterpart, so it stays on Q/E — and adding it must not
    /// let the total exceed full speed, nor re-normalise a half-tilted stick back up to it.
    #[test]
    fn the_vertical_axis_neither_exceeds_nor_inflates_the_speed() {
        let mut input = Input::new();
        input.on_key_pressed(MoveKeys::WASD.forward);
        input.on_key_pressed(crate::winit::keyboard::KeyCode::KeyE as u32);
        let mut keys = state();
        keys.fly_step(&input, 1.0);
        assert!(
            (keys.camera_pos.length() - 10.0).abs() < 1e-4,
            "forward + up should still be one speed, got {}",
            keys.camera_pos.length()
        );

        let mut input = Input::new();
        let id = GamepadId::new(0);
        input.on_gamepad_connected(id, "test pad");
        input.on_gamepad_axis(id, GamepadAxis::LeftStickY, 0.5);
        let mut stick = state();
        stick.fly_step(&input, 1.0);
        assert!(
            stick.camera_pos.length() < 9.0,
            "a half-tilted stick was normalised back up to full speed: {}",
            stick.camera_pos.length()
        );
    }

    /// The fly camera writes to the camera the frame renders from, and to no other.
    ///
    /// Before 2026-08-23 this loop had no filter, so a scene holding a second camera had its pose
    /// overwritten once per frame. Reverting the `id != target` guard turns this test red.
    #[test]
    fn the_fly_camera_writes_only_to_the_rendered_camera() {
        use crate::core::World;
        use crate::renderer::components::Camera;

        let mut world = World::new();

        // The scene's camera: marked primary, so `active_camera` names it.
        let primary = world.spawn_bundle((
            Transform::new(Vec3::ZERO),
            Camera::new(1.0, 0.1, 100.0, true),
        ));
        // A second camera with a pose of its own that nothing should touch.
        let other_pose = Vec3::new(0.0, 7.0, 0.2);
        let other = world.spawn_bundle((
            Transform::new(other_pose).with_rotation(Camera::rotation_from(0.0, -1.15)),
            Camera::new(1.0, 0.1, 100.0, false),
        ));

        let mut state = SimpleSceneState {
            camera_speed: 15.0,
            camera_pitch: 0.25,
            camera_yaw: 0.5,
            camera_pos: Vec3::new(3.0, 4.0, 5.0),
        };
        simple_scene_update(&mut world, &mut state, 1.0 / 60.0, &Input::new());

        let read = |entity: crate::core::Entity| {
            let q = world.query::<(Entity, &Transform, &Camera)>();
            q.iter()
                .find(|(id, ..)| (*id).id() == entity.id())
                .map(|(_, t, _)| (t.position, Camera::yaw_pitch_of(t.rotation).1))
                .expect("camera still present")
        };

        let (primary_pos, primary_pitch) = read(primary);
        assert_eq!(
            primary_pos, state.camera_pos,
            "the rendered camera must follow the fly state"
        );
        assert!(
            (primary_pitch - state.camera_pitch).abs() < 1e-5,
            "the rendered camera must take the fly pitch, got {primary_pitch}"
        );

        let (other_pos, other_pitch) = read(other);
        assert_eq!(
            other_pos, other_pose,
            "a second camera must keep its own position, got {other_pos:?}"
        );
        assert!(
            (other_pitch - (-1.15)).abs() < 1e-5,
            "a second camera must keep its own pitch, got {other_pitch}"
        );
    }

    #[test]
    fn nothing_held_does_not_move_the_camera() {
        let mut s = state();
        s.fly_step(&Input::new(), 1.0);
        assert_eq!(s.camera_pos, Vec3::ZERO);
    }

    #[test]
    fn the_right_mouse_button_is_what_looks_around() {
        let mut input = Input::new();
        input.on_mouse_delta(100.0, 0.0);

        let mut ignored = state();
        ignored.fly_step(&input, 1.0);
        assert_eq!(
            ignored.camera_yaw, 0.0,
            "a drag with no button must not turn the camera"
        );

        input.on_mouse_button_pressed(1);
        let mut looked = state();
        looked.fly_step(&input, 1.0);
        assert!(looked.camera_yaw != 0.0, "right-drag must turn the camera");
    }

    /// Pitch is clamped just short of vertical: at exactly ±90° the forward/right basis is
    /// degenerate and `right` comes out as a zero vector, which loses the camera's heading.
    #[test]
    fn pitch_cannot_reach_straight_up() {
        let mut input = Input::new();
        input.on_mouse_button_pressed(1);
        input.on_mouse_delta(0.0, -10_000.0);
        let mut s = state();
        s.fly_step(&input, 1.0);
        assert!(
            s.camera_pitch < PI / 2.0,
            "pitch reached {}",
            s.camera_pitch
        );
        assert!(s.camera_pitch > PI / 2.0 - 0.2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Scenes drawn without a window on several threads at once, each from nothing: what two pictures
    /// asked for together are. The Vulkan loader crashed on it while each had an instance of its own.
    #[test]
    #[ignore = "needs a GPU adapter"]
    fn frames_without_a_window_are_drawn_on_several_threads_at_once() {
        for _ in 0..3 {
            std::thread::scope(|scope| {
                let one = || {
                    let mut run = GpuFrames::on_any_adapter(32, 32, |_, _| {}).expect("an adapter");
                    run.frame(1.0 / 60.0, |_, _, _, _| {});
                };
                (0..4).for_each(|_| drop(scope.spawn(one)));
            });
        }
    }

    #[test]
    fn test_camera_settings_default() {
        let settings = CameraSettings::default();
        assert_eq!(settings.speed, 15.0);
        assert_eq!(settings.pitch, 0.0);
        assert_eq!(settings.yaw, 0.0);
        assert_eq!(settings.pos, Vec3::new(0.0, 2.0, 5.0));
        assert_eq!(settings.exposure, 1.0);
        assert_eq!(settings.bloom_intensity, 0.05);
    }

    #[test]
    fn test_lighting_settings_default() {
        let settings = LightingSettings::default();
        assert_eq!(settings.preset, 0);
        assert_eq!(settings.preset_2, 1);
        assert_eq!(settings.blend_t, 0.0);
        assert!(!settings.auto_cycle);
        assert_eq!(settings.rotation_speed, 1.0);
        assert_eq!(settings.direct_intensity, 4.0);
    }

    #[test]
    fn test_camera_state_transitions() {
        let mut state = CameraState::default();
        assert_eq!(state, CameraState::Manual);

        state = CameraState::Orbiting;
        assert_eq!(state, CameraState::Orbiting);

        state = CameraState::Stationary;
        assert_eq!(state, CameraState::Stationary);
    }

    #[test]
    fn test_editor_state_transitions() {
        let mut state = EditorState::default();
        assert_eq!(state, EditorState::PlayMode);

        state = EditorState::EditMode;
        assert_eq!(state, EditorState::EditMode);

        state = EditorState::Paused;
        assert_eq!(state, EditorState::Paused);
    }
}

#[cfg(test)]
mod fixed_physics_tests {
    use super::*;
    use crate::math::Quat;

    /// The step count is fixed by the time spent, not by how it was split into frames: 1 s at
    /// 120 Hz is 120 steps whether it arrives as 60 frames, 144 frames or 37 uneven ones.
    #[test]
    fn the_same_time_takes_the_same_steps_at_any_frame_rate() {
        for frames in [60u32, 144, 240] {
            let mut p = FixedPhysics::new(120);
            let total: u32 = (0..frames).map(|_| p.plan(1.0 / frames as f32)).sum();
            assert!((119..=120).contains(&total), "{frames} fps: {total} steps");
        }
        // Uneven frames that add up to one second.
        let mut p = FixedPhysics::new(100);
        let pattern: [f32; 5] = [0.004, 0.031, 0.017, 0.009, 0.039];
        let mut t = 0.0;
        let mut total = 0;
        while t < 0.999 {
            let dt = pattern[total as usize % pattern.len()].min(1.0 - t);
            t += dt;
            total += p.plan(dt);
        }
        assert!((99..=100).contains(&total), "{total}");
    }

    /// A kinematic body given a new target once a frame moves through the frame's steps evenly.
    ///
    /// `KinematicTarget` reaches its target "in the next step". A frame that runs four steps used
    /// to spend the whole move in the first and stand still for three — the body moved in jerks at
    /// four times the speed asked. Measured in `labirent` (240 Hz physics, 60 fps): a ball at rest
    /// on a board starting to tilt at 0.6 rad/s, 3 m from its axis — a surface rising at 1.8 m/s —
    /// was thrown up at 3.7 m/s.
    #[test]
    fn a_kinematic_target_set_once_a_frame_is_spread_over_the_frames_steps() {
        // One step per substep of the world, at three of its rates: 1, 2 and 4 steps a 60 fps frame.
        for hz in [60, 120, 240] {
            kinematic_target_at(hz);
        }
    }

    fn kinematic_target_at(hz: u32) {
        use crate::physics::components::{KinematicTarget, RigidBody, Velocity};
        let mut world = crate::core::World::new();
        world.insert_resource(
            PhysicsWorld::new()
                .with_gravity(Vec3::new(0.0, -9.81, 0.0))
                .with_substep_rate(hz)
                .expect("in range"),
        );
        let mut plank = RigidBody::new_kinematic();
        plank.ccd_enabled = false;
        let board = world.spawn_bundle((
            Transform::new(Vec3::ZERO),
            plank,
            Velocity::default(),
            Collider::box_collider(Vec3::new(4.0, 0.1, 1.0)),
            KinematicTarget::new(Vec3::ZERO, Quat::IDENTITY),
        ));
        let mut body = RigidBody::new(0.2, true);
        let col = Collider::sphere(0.3);
        body.update_inertia_from_collider(&col);
        let ball = world.spawn_bundle((
            Transform::new(Vec3::new(-3.0, 0.4, 0.0)),
            body,
            Velocity::default(),
            col,
        ));
        let mut physics =
            FixedPhysics::for_world(&world.get_resource::<PhysicsWorld>().unwrap(), 1);
        let frame = 1.0 / 60.0;
        // Settle, then tilt the right edge down at 0.6 rad/s: the ball's side rises.
        for _ in 0..60 {
            physics.advance(&mut world, frame);
        }
        let (mut tilt, mut fastest_up) = (0.0f32, 0.0f32);
        for _ in 0..18 {
            tilt = (tilt + 0.6 * frame).min(0.16);
            if let Some(mut t) = world.query_mut::<&mut KinematicTarget>().get_mut(board) {
                *t = KinematicTarget::new(Vec3::ZERO, Quat::from_rotation_z(-tilt));
            }
            physics.advance(&mut world, frame);
            fastest_up = fastest_up.max(
                world
                    .query::<&Velocity>()
                    .get(ball)
                    .map_or(0.0, |v| v.linear.y),
            );
        }
        let surface = 0.6 * 3.0;
        assert!(
            fastest_up < surface * 1.25,
            "{hz} Hz: a ball on a surface rising at {surface} m/s was thrown up at {fastest_up:.2} m/s"
        );
        let at = world
            .query::<&Transform>()
            .get(board)
            .map(|t| t.rotation)
            .unwrap();
        assert!(
            at.angle_between(Quat::from_rotation_z(-tilt)) < 1e-5,
            "{hz} Hz: the board did not end on its target"
        );
    }

    /// A stall runs the ceiling and then forgets the rest instead of owing it.
    #[test]
    fn a_stall_runs_the_ceiling_and_drops_the_rest() {
        let mut p = FixedPhysics::new(60).with_max_steps(4);
        assert_eq!(p.plan(10.0), 4);
        assert_eq!(p.alpha(), 0.0, "the debt was dropped");
        assert_eq!(p.plan(1.0 / 60.0), 1, "the next ordinary frame is ordinary");
    }

    #[test]
    fn short_frames_bank_their_time_and_bad_input_adds_none() {
        let mut p = FixedPhysics::new(10);
        assert_eq!(p.plan(0.06), 0);
        assert!((p.alpha() - 0.6).abs() < 1e-5);
        assert_eq!(p.plan(f32::NAN), 0);
        assert_eq!(p.plan(-1.0), 0);
        assert_eq!(p.plan(0.05), 1);
        p.reset();
        assert_eq!(p.alpha(), 0.0);
        assert_eq!(FixedPhysics::with_step(0.0).step(), 1.0 / 60.0);
        assert_eq!(FixedPhysics::new(0).step(), 1.0);
    }

    /// A free-falling body in a world at `hz`, with no damping, so each substep adds exactly `g·dt`.
    fn falling_body(hz: u32) -> (crate::core::World, Entity) {
        let mut world = crate::core::World::new();
        world.insert_resource(
            PhysicsWorld::new()
                .with_gravity(Vec3::new(0.0, -9.81, 0.0))
                .with_substep_rate(hz)
                .expect("in range"),
        );
        let mut body = crate::physics::RigidBody::new(1.0, true);
        body.linear_damping = 0.0;
        let id = world.spawn_bundle((
            Transform::new(Vec3::new(0.0, 1000.0, 0.0)),
            body,
            crate::physics::Velocity::default(),
            Collider::sphere(0.5),
        ));
        (world, id)
    }

    /// **`for_world` steps exactly `k` of the world's substeps a step**, at 60, 120 and 240 Hz:
    /// the world holds nothing back after any step, and each step adds `k` substeps' worth of
    /// falling speed — never `k − 1` with the rest carried, never `k + 1`.
    #[test]
    fn for_world_steps_exactly_k_substeps_a_step() {
        for hz in [60, 120, 240] {
            for k in [1, 2, 4] {
                let (mut world, id) = falling_body(hz);
                let substep = world.get_resource::<PhysicsWorld>().unwrap().substep_dt();
                let mut physics =
                    FixedPhysics::for_world(&world.get_resource::<PhysicsWorld>().unwrap(), k);
                assert_eq!(physics.step(), k as f32 * substep);
                let errors = crate::systems::physics::errors_during(|| {
                    let mut before = 0.0f32;
                    for step in 0..240 {
                        assert_eq!(
                            physics.advance(&mut world, physics.step()),
                            1,
                            "{hz} Hz, k = {k}: step {step}"
                        );
                        assert_eq!(
                            world.get_resource::<PhysicsWorld>().unwrap().accumulator,
                            0.0,
                            "{hz} Hz, k = {k}: step {step} left time in the world"
                        );
                        let v = world
                            .query::<&crate::physics::Velocity>()
                            .get(id)
                            .unwrap()
                            .linear
                            .y;
                        let ran = (before - v) / (9.81 * substep);
                        assert!(
                            (ran - k as f32).abs() < 0.01,
                            "{hz} Hz: step {step} ran {ran:.3} substeps, not {k}"
                        );
                        before = v;
                    }
                });
                assert!(errors.is_empty(), "{hz} Hz, k = {k}: {errors:?}");
            }
        }
    }

    /// **`new(hz)` is checked against the world it drives**, on its first step and once: 120 fits a
    /// 240 Hz world; 100 is 2.4 substeps and 480 half of one, and each is logged with the rates that
    /// would fit.
    #[test]
    fn a_step_that_is_not_whole_substeps_is_reported_once() {
        let errors = |hz: u32| {
            let (mut world, _) = falling_body(240);
            let mut physics = FixedPhysics::new(hz);
            crate::systems::physics::errors_during(|| {
                for _ in 0..30 {
                    physics.advance(&mut world, 1.0 / 60.0);
                }
            })
        };
        assert!(errors(120).is_empty());
        let at_100 = errors(100);
        assert_eq!(at_100.len(), 1, "{at_100:?}");
        assert!(
            at_100[0].contains("FixedPhysics")
                && at_100[0].contains("240 Hz")
                && at_100[0].contains("not a whole number"),
            "{}",
            at_100[0]
        );
        let at_480 = errors(480);
        assert_eq!(at_480.len(), 1, "{at_480:?}");
        assert!(
            at_480[0].contains("shorter than one substep"),
            "{}",
            at_480[0]
        );
    }

    /// **The simple scene steps physics in whole substeps, at any world rate**: a 60 fps frame is
    /// one step of the substeps nearest 1/60 s, and the world holds nothing back after it. It cut the
    /// frame into a 16 ms piece and a 0.67 ms one, and on a 60 Hz world the first moved nothing.
    #[test]
    fn the_simple_scene_steps_whole_substeps() {
        for hz in [60, 120, 240] {
            let (mut world, id) = falling_body(hz);
            let mut state = SimpleSceneState::default();
            let input = Input::default();
            let mut before = 0.0f32;
            for frame in 0..120 {
                simple_scene_update(&mut world, &mut state, 1.0 / 60.0, &input);
                assert_eq!(
                    world.get_resource::<PhysicsWorld>().unwrap().accumulator,
                    0.0,
                    "{hz} Hz: frame {frame}"
                );
                let v = world
                    .query::<&crate::physics::Velocity>()
                    .get(id)
                    .unwrap()
                    .linear
                    .y;
                assert!(
                    ((before - v) - 9.81 / 60.0).abs() < 1e-3,
                    "{hz} Hz: frame {frame} gained {} m/s",
                    before - v
                );
                before = v;
            }
        }
    }

    /// The render stage draws and does nothing else: renderer settings forced there every frame
    /// overrode the game's own (and switched particles off for every game). The simple scene's
    /// stage is a bare `RenderWorld` — not `with_scene_render`'s, which switches the heavy passes
    /// off. Source guard — the stage needs a window to run.
    #[test]
    fn the_simple_scene_does_not_override_the_renderer_every_frame() {
        let src = include_str!("simple.rs");
        let stage = src
            .split(".set_render_stage(")
            .nth(1)
            .and_then(|r| r.split('\n').next())
            .expect("the simple scene sets a render stage");
        assert_eq!(
            stage.trim(),
            "systems::render::RenderWorld::new())",
            "the simple scene's stage is no longer a bare copy of the world"
        );
        assert!(
            !src.contains(concat!("renderer.gpu_particles", " = None")),
            "particles are switched off for every simple scene again"
        );
        assert!(
            !src.contains(concat!("renderer.gpu_fluid", " = None")),
            "the fluid is taken away from every simple scene again, and a FluidSimulation with it"
        );
    }

    /// A `PhysicsWorld` the game's setup inserted survives; a world without one gets Earth's.
    #[test]
    fn the_setups_own_physics_world_is_kept() {
        let mut w = crate::core::World::new();
        w.insert_resource(PhysicsWorld::new().with_gravity(Vec3::new(0.0, -1.62, 0.0)));
        super::insert_scene_defaults(&mut w, AssetManager::new());
        let g = w
            .get_resource::<PhysicsWorld>()
            .map(|p| p.integrator.gravity);
        assert_eq!(
            g,
            Some(Vec3::new(0.0, -1.62, 0.0)),
            "the setup's Moon gravity was replaced"
        );

        let mut empty = crate::core::World::new();
        super::insert_scene_defaults(&mut empty, AssetManager::new());
        let g = empty
            .get_resource::<PhysicsWorld>()
            .map(|p| p.integrator.gravity);
        assert_eq!(g, Some(Vec3::new(0.0, -9.81, 0.0)));
        assert!(empty.get_resource::<AssetManager>().is_some());
    }

    /// `set_text` writes only a different content, says whether it did, and ignores an entity
    /// without a `Text`.
    #[test]
    fn set_text_writes_only_a_change() {
        use crate::renderer::components::{Text, TextAnchor};
        let mut w = crate::core::World::new();
        let font = crate::renderer::text::FontLibrary::default()
            .load(crate::renderer::text::synthetic::synthetic_face())
            .expect("the synthetic face parses");
        let e = w.spawn();
        w.add_component(
            e,
            Text::pinned(
                "a",
                font,
                12.0,
                TextAnchor::TopLeft,
                crate::math::Vec2::ZERO,
            ),
        );
        assert!(super::set_text(&mut w, e, "b"));
        assert!(
            !super::set_text(&mut w, e, "b"),
            "the same content is not a change"
        );
        assert_eq!(w.query::<&Text>().get(e).unwrap().content, "b");
        let bare = w.spawn();
        assert!(!super::set_text(&mut w, bare, "x"));
    }

    /// A simple scene has somewhere for debug lines to go, and a setup's own `Gizmos` survives.
    #[test]
    fn a_simple_scene_has_gizmos_and_keeps_the_setups() {
        let mut w = crate::core::World::new();
        super::insert_scene_defaults(&mut w, AssetManager::new());
        let mut g = w
            .get_resource_mut::<crate::renderer::Gizmos>()
            .expect("no Gizmos: draw_line goes nowhere");
        g.draw_line(Vec3::ZERO, Vec3::X, [1.0; 4]);
        assert_eq!(g.lines.len(), 2);
        drop(g);

        let mut own = crate::core::World::new();
        own.insert_resource(crate::renderer::Gizmos {
            depth_test: true,
            ..Default::default()
        });
        super::insert_scene_defaults(&mut own, AssetManager::new());
        assert!(
            own.get_resource::<crate::renderer::Gizmos>()
                .unwrap()
                .depth_test,
            "the setup's Gizmos was replaced"
        );
    }

    /// `advance` actually moves the world: a falling body falls exactly `steps` steps' worth, and
    /// the same total time split two ways leaves it bit-identical.
    #[test]
    fn advance_steps_the_world_independently_of_the_frame_split() {
        fn world_with_ball() -> (crate::core::World, Entity) {
            let mut w = crate::core::World::new();
            // 256 Hz, so a 128 Hz step is two whole substeps: on the default 240 Hz it was 1.875,
            // and the steps ran one or two substeps (`FixedPhysics::advance` now says so).
            w.insert_resource(
                PhysicsWorld::new()
                    .with_gravity(Vec3::new(0.0, -9.81, 0.0))
                    .with_substep_rate(256)
                    .expect("in range"),
            );
            let e = w.spawn_bundle((
                Transform::new(Vec3::new(0.0, 10.0, 0.0)),
                crate::physics::RigidBody::new(1.0, true),
                crate::physics::Velocity::default(),
                crate::physics::Collider::sphere(0.5),
            ));
            (w, e)
        }
        let y = |w: &crate::core::World, id: Entity| {
            w.query::<&Transform>().get(id).unwrap().position.y
        };

        // Powers of two, so the frame times are exact in f32 and both splits owe the same steps.
        let (mut a, ida) = world_with_ball();
        let mut pa = FixedPhysics::new(128);
        let steps_a: u32 = (0..64).map(|_| pa.advance(&mut a, 1.0 / 64.0)).sum();

        let (mut b, idb) = world_with_ball();
        let mut pb = FixedPhysics::new(128);
        let steps_b: u32 = (0..256).map(|_| pb.advance(&mut b, 1.0 / 256.0)).sum();

        assert_eq!((steps_a, steps_b), (128, 128));
        assert!(y(&a, ida) < 9.0, "the ball fell: {}", y(&a, ida));
        assert_eq!(
            y(&a, ida).to_bits(),
            y(&b, idb).to_bits(),
            "same steps, same world"
        );
    }

    /// A character driven by `FixedPhysics` falls and walks with `physics` alone — no
    /// `physics-dynamics`. Its step was behind that feature while the component was not: a game
    /// built with `physics` had a character that stood in the air and never moved, and nothing
    /// said why (Fenerci, 2026-12-19). Run it under the bare set too:
    /// `cargo test -p gizmo-engine --lib --no-default-features --features window,render,physics
    /// fixed_physics_steps_a_character`.
    #[test]
    fn fixed_physics_steps_a_character() {
        use crate::physics::components::CharacterController;
        use crate::physics::world::PhysicsWorld;
        use crate::physics::{Collider, RigidBody, Velocity};
        let mut w = crate::core::World::new();
        w.insert_resource(PhysicsWorld::new().with_gravity(Vec3::new(0.0, -9.81, 0.0)));
        w.spawn_bundle((
            Transform::new(Vec3::new(0.0, -1.0, 0.0)),
            RigidBody::new_static(),
            Velocity::default(),
            Collider::box_collider(Vec3::new(100.0, 1.0, 100.0)),
        ));
        let id = w.spawn_bundle((
            Transform::new(Vec3::new(0.0, 2.0, 0.0)),
            CharacterController {
                target_velocity: Vec3::new(2.0, 0.0, 0.0),
                ..Default::default()
            },
            Velocity::default(),
            Collider::capsule(0.3, 0.5),
        ));
        let mut physics = FixedPhysics::new(60);
        for _ in 0..120 {
            physics.advance(&mut w, 1.0 / 60.0);
        }
        let at = w.query::<&Transform>().get(id).unwrap().position;
        let grounded = w
            .query::<&CharacterController>()
            .get(id)
            .unwrap()
            .is_grounded;
        // Capsule centre at rest: 0.3 + 0.5 above the ground's top (y = 0).
        assert!(
            grounded && (at.y - 0.8).abs() < 0.1,
            "fell to the ground: {at}, grounded {grounded}"
        );
        assert!(at.x > 3.0, "walked +X at 2 m/s for 2 s: x = {}", at.x);
    }

    /// A car driven by `FixedPhysics` moves under its throttle: the vehicle controller runs in
    /// each step, before the rigid step it feeds. It did not run at all — a game on this driver
    /// had cars that sat still with the pedal down.
    #[cfg(feature = "physics-dynamics")]
    #[test]
    fn fixed_physics_drives_a_vehicle() {
        use crate::physics::vehicle::{Axle, VehicleController, Wheel};
        use crate::physics::world::PhysicsWorld;
        use crate::physics::{Collider, RigidBody, Velocity};
        let mut w = crate::core::World::new();
        w.insert_resource(PhysicsWorld::new().with_gravity(Vec3::new(0.0, -9.81, 0.0)));
        w.spawn_bundle((
            Transform::new(Vec3::new(0.0, -1.0, 0.0)),
            RigidBody::new_static(),
            Velocity::default(),
            Collider::box_collider(Vec3::new(100.0, 1.0, 100.0)),
        ));
        let collider = Collider::box_collider(Vec3::new(0.9, 0.3, 2.0));
        let mut body = RigidBody::new(900.0, true);
        body.update_inertia_from_collider(&collider);
        let mut car = VehicleController::new();
        for (x, z, axle, is_left) in [
            (-0.8, -1.4, Axle::Front, true),
            (0.8, -1.4, Axle::Front, false),
            (-0.8, 1.4, Axle::Rear, true),
            (0.8, 1.4, Axle::Rear, false),
        ] {
            car.add_wheel(Wheel {
                attachment_local_pos: Vec3::new(x, 0.0, z),
                axle_type: axle,
                is_left,
                radius: 0.35,
                suspension_rest_length: 0.4,
                suspension_max_travel: 0.3,
                ..Default::default()
            });
        }
        car.throttle_input = 1.0;
        let id = w.spawn_bundle((
            Transform::new(Vec3::new(0.0, 0.6, 0.0)),
            body,
            Velocity::default(),
            collider,
            car,
        ));
        let mut physics = FixedPhysics::new(120);
        for _ in 0..150 {
            physics.advance(&mut w, 1.0 / 60.0);
        }
        let z = w.query::<&Transform>().get(id).unwrap().position.z;
        assert!(z < -0.5, "the throttled car went forward (−Z): z = {z}");
    }
}

#[cfg(test)]
mod headless_frames_tests {
    use super::*;

    #[test]
    fn a_frame_runs_the_hook_with_nothing_pressed_and_applies_what_it_queued() {
        let mut world = World::new();
        let doomed = world.spawn();
        let mut run = HeadlessFrames::new(world);
        let mut seen = None;
        run.frame(0.25, |world, _state, dt, input| {
            seen = Some((dt, input.move_axis()));
            world
                .get_resource::<crate::core::commands::CommandQueue>()
                .expect("every World has a command queue")
                .push(move |w: &mut World| w.despawn(doomed));
        });
        assert_eq!(seen, Some((0.25, (0.0, 0.0))));
        assert!(
            !run.world.is_alive(doomed),
            "the despawn the hook queued was left in the queue"
        );
        run.frame(0.5, |_, _, _, _| {});
        assert_eq!((run.frames, run.elapsed), (2, 0.75));
    }

    #[test]
    fn a_headless_world_gets_the_simple_scenes_defaults_but_keeps_its_own_physics() {
        let run = HeadlessFrames::new(World::new());
        let gravity = run
            .world
            .get_resource::<PhysicsWorld>()
            .map(|p| p.integrator.gravity);
        assert_eq!(gravity, Some(Vec3::new(0.0, -9.81, 0.0)));
        assert!(run
            .world
            .get_resource::<crate::renderer::Gizmos>()
            .is_some());

        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new().with_gravity(Vec3::new(0.0, -1.0, 0.0)));
        let run = HeadlessFrames::new(world);
        let gravity = run
            .world
            .get_resource::<PhysicsWorld>()
            .map(|p| p.integrator.gravity);
        assert_eq!(
            gravity,
            Some(Vec3::new(0.0, -1.0, 0.0)),
            "the game's own physics world was replaced"
        );
    }

    #[test]
    fn a_plugin_added_to_a_headless_run_runs_its_systems() {
        use crate::systems::lifetime::{DespawnAfter, LifetimePlugin};
        let mut world = World::new();
        let spark = world.spawn();
        world.add_component(spark, DespawnAfter::secs(0.05));
        let mut run = HeadlessFrames::new(world).add_plugin(LifetimePlugin);
        for _ in 0..10 {
            run.frame(1.0 / 60.0, |_, _, _, _| {});
        }
        assert!(
            !run.world.is_alive(spark),
            "a DespawnAfter outlived its time under the plugin"
        );
    }

    /// **A `PhysicsPlugin` on a simple scene steps physics once, not twice.** `simple_scene_update`
    /// — the hook `with_simple_scene` installs — stepped physics by the frame's time itself, so a game
    /// written with systems that also added `PhysicsPlugin` had its physics stepped by both: things
    /// fell twice as fast in the window, while its `--test` (which runs the plugin and not the hook)
    /// saw nothing wrong. A ball dropped for one second falls ½·g·t² ≈ 4.9 m either way: with the
    /// hook alone, with the plugin alone, and with both.
    /// **An event a plugin registers reaches its readers, once each.** A writer sends one a frame,
    /// a reader counts what it reads: after N frames it has read N − 1 (the last is still in flight)
    /// — never 0, which is what it read until 2026-11-17, when only the windowed app rotated event
    /// queues and only the ones its own `add_event` named; and never 2N, which a second rotation
    /// would not give either but would lose half.
    #[test]
    fn an_event_a_plugin_registers_reaches_its_readers_in_headless_frames() {
        use crate::core::event::{EventReader, EventWriter};
        use crate::core::system::{IntoSystemChain, Local, ResMut};
        struct Ping(u32);
        #[derive(Default)]
        struct Read(Vec<u32>);
        struct Game;
        impl crate::app::Plugin for Game {
            fn build(&self, app: &mut dyn crate::app::AppLike) {
                fn send(mut out: EventWriter<Ping>, mut n: Local<u32>) {
                    *n += 1;
                    out.send(Ping(*n));
                }
                fn read(pings: EventReader<Ping>, mut read: ResMut<Read>) {
                    read.0.extend(pings.iter().map(|p| p.0));
                }
                app.add_event::<Ping>()
                    .add_event::<Ping>()
                    .insert_resource(Read::default())
                    .add_systems(crate::core::system::Update, (send, read).chain());
            }
        }
        let mut run = HeadlessFrames::new(World::new()).add_plugin(Game);
        for _ in 0..5 {
            run.frame(1.0 / 60.0, |_, _, _, _| {});
        }
        assert_eq!(run.world.get_resource::<Read>().unwrap().0, [1, 2, 3, 4]);
    }

    #[test]
    fn a_physics_plugin_on_a_simple_scene_steps_physics_once() {
        use crate::physics::{Collider, RigidBody, Velocity};
        let fallen = |plugin: bool, hook: bool| {
            let mut world = World::new();
            let ball = world.spawn_bundle((
                Transform::new(Vec3::new(0.0, 100.0, 0.0)),
                RigidBody::new(1.0, true),
                Velocity::default(),
                Collider::sphere(0.2),
            ));
            let mut run = HeadlessFrames::new(world);
            if plugin {
                run = run.add_plugin(crate::plugins::PhysicsPlugin::default());
            }
            for _ in 0..60 {
                if hook {
                    run.frame(1.0 / 60.0, simple_scene_update);
                } else {
                    run.frame(1.0 / 60.0, |_, _, _, _| {});
                }
            }
            100.0
                - run
                    .world
                    .get::<Transform>(ball)
                    .map_or(100.0, |t| t.position.y)
        };
        let (hook, plugin, both) = (fallen(false, true), fallen(true, false), fallen(true, true));
        for (name, d) in [
            ("the hook alone", hook),
            ("the plugin alone", plugin),
            ("both", both),
        ] {
            assert!(
                (d - 4.9).abs() < 0.4,
                "{name}: the ball fell {d:.2} m in a second, not 4.9"
            );
        }
    }

    #[test]
    fn systems_that_read_input_and_time_find_them() {
        let mut run = HeadlessFrames::new(World::new());
        run.frame(0.25, |world, _, _, _| {
            assert!(
                world.get_resource::<Input>().is_some(),
                "no Input resource for systems"
            );
        });
        let time = run
            .world
            .get_resource::<crate::core::time::Time>()
            .map(|t| t.elapsed());
        assert!(
            time.is_some_and(|t| t > 0.0),
            "the clock did not move: {time:?}"
        );
    }

    #[test]
    fn a_screen_fade_finishes_without_drawing() {
        use crate::renderer::screen_fade::ScreenFade;
        let mut world = World::new();
        let mut fade = ScreenFade::default();
        fade.fade_out(0.2);
        world.insert_resource(fade);
        let mut run = HeadlessFrames::new(world);
        for _ in 0..30 {
            run.frame(1.0 / 60.0, |_, _, _, _| {});
        }
        assert!(
            run.world
                .get_resource::<ScreenFade>()
                .is_some_and(|f| f.is_opaque()),
            "a 0.2 s fade had not gone dark in 0.5 s"
        );
    }

    /// A skeletal state machine with no skeleton — every one, headless — runs on the frame clock:
    /// a trigger plays its clip once and the exit-time rule brings the loop back. Until 2026-12-20 the
    /// only thing that moved a machine was the driver that poses a skeleton, so here it stood still
    /// and a game's animation-timed logic (a roll over when its clip is) could not be tested.
    #[test]
    fn a_state_machine_without_a_skeleton_runs_on_the_frame_clock() {
        use crate::renderer::components::{
            AnimationClip, AnimationState, AnimationStateMachine, AnimationTransition,
        };
        let clip = |name: &str, duration: f32| AnimationClip {
            name: name.into(),
            duration,
            translations: vec![],
            rotations: vec![],
            scales: vec![],
            markers: Vec::new(),
        };
        let rule = |from: &str, to: &str, trigger: Option<&str>| AnimationTransition {
            from: from.into(),
            to: to.into(),
            blend_duration: 0.1,
            trigger: trigger.map(Into::into),
            has_exit_time: trigger.is_none(),
        };
        let machine = AnimationStateMachine::new(
            "ground",
            std::sync::Arc::from(vec![clip("Idle", 2.0), clip("Roll", 0.7)]),
            vec![
                AnimationState::clip("ground", 0),
                AnimationState::clip("roll", 1).once(),
            ],
            vec![
                rule("*", "roll", Some("roll")),
                rule("roll", "ground", None),
            ],
        );
        let mut world = World::new();
        let body = world.spawn_bundle((machine,));
        let mut run = HeadlessFrames::new(world);
        let state = |run: &HeadlessFrames| {
            let machines = run.world.query::<&AnimationStateMachine>();
            let m = machines.get(body).expect("the machine");
            (m.current_state.clone(), m.current_time)
        };
        for _ in 0..30 {
            run.frame(1.0 / 60.0, |_, _, _, _| {});
        }
        let (name, time) = state(&run);
        assert_eq!(name, "ground");
        assert!(
            (time - 0.5).abs() < 0.02,
            "half a second of idle, got {time}"
        );

        run.frame(1.0 / 60.0, |world, _, _, _| {
            let mut machines = world.query_mut::<&mut AnimationStateMachine>();
            machines.get_mut(body).expect("the machine").trigger("roll");
        });
        let mut rolled = false;
        for _ in 0..90 {
            run.frame(1.0 / 60.0, |_, _, _, _| {});
            rolled |= state(&run).0 == "roll";
        }
        assert!(rolled, "the trigger never took the machine into the roll");
        assert_eq!(
            state(&run).0,
            "ground",
            "the roll's end never brought the ground back"
        );
    }

    #[test]
    fn a_key_pressed_before_a_frame_is_just_pressed_on_that_frame_only() {
        let mut run = HeadlessFrames::new(World::new());
        let w = crate::prelude::KeyCode::KeyW as u32;
        run.input.on_key_pressed(w);
        let mut seen = Vec::new();
        for _ in 0..3 {
            run.frame(1.0 / 60.0, |_, _, _, input| {
                seen.push((input.is_key_just_pressed(w), input.is_key_pressed(w)))
            });
        }
        assert_eq!(seen, [(true, true), (false, true), (false, true)]);
    }

    /// **A sprite sheet plays in a frame that is not drawn.** A four-frame run at ten frames a
    /// second, played once: half a second of headless frames later it shows its last frame and
    /// says it has finished. The draw alone used to advance it, so here it stood on its first
    /// frame, and a game waiting on `finished` — an explosion to remove, a blow to land — waited
    /// for good in its headless test.
    #[cfg(feature = "render")]
    #[test]
    fn a_sprite_animation_plays_in_headless_frames() {
        use crate::renderer::components::SpriteAnimation;
        let mut world = World::new();
        let once = world.spawn_bundle((SpriteAnimation::new(4, 1, 0, 3, 10.0).once(),));
        let looping = world.spawn_bundle((SpriteAnimation::new(4, 1, 0, 3, 10.0),));
        let mut run = HeadlessFrames::new(world);
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..30 {
            run.frame(1.0 / 60.0, |_, _, _, _| {});
            let animations = run.world.query::<&SpriteAnimation>();
            seen.insert(animations.get(looping).expect("the animation").frame());
        }
        let animations = run.world.query::<&SpriteAnimation>();
        let once = animations.get(once).expect("the animation");
        assert!(
            once.finished() && once.frame() == 3,
            "after half a second a 0.4 s run shows frame {} and has {}finished",
            once.frame(),
            if once.finished() { "" } else { "not " }
        );
        assert_eq!(
            seen.into_iter().collect::<Vec<_>>(),
            [0, 1, 2, 3],
            "the frames a looping run showed in half a second"
        );
    }

    #[test]
    fn the_headless_font_is_a_real_font() {
        let font = HeadlessFrames::font();
        let mut world = World::new();
        let id = world.spawn_bundle((crate::renderer::components::Text::pinned(
            "puan 3",
            font,
            22.0,
            crate::renderer::components::TextAnchor::TopLeft,
            crate::math::Vec2::ZERO,
        ),));
        assert!(set_text(&mut world, id, "puan 4"));
    }

    #[test]
    fn the_default_scene_state_is_where_with_simple_scene_starts() {
        let s = SimpleSceneState::default();
        assert_eq!(
            (s.camera_speed, s.camera_pos),
            (15.0, Vec3::new(0.0, 2.0, 5.0))
        );
    }
}
