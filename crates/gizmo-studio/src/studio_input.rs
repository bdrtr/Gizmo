//! Studio input — viewport raycasting and rubber-band selection.
//!
//! This file is responsible for:
//! 1. Clicking scene objects with the mouse ray (raycast / OBB selection)
//! 2. Multi-selection with a rubber band (box)
//! 3. Building the camera ray
//!
//! The selection flow:
//! ```text
//! scene_view.rs  →  do_raycast = true
//! systems/input.rs → build_ray() → handle_studio_input()
//! studio_input.rs  → perform_raycast() → state.select_exclusive()
//! update.rs        → draws the OBB highlight
//! ```

use gizmo::editor::EditorState;
use gizmo::math::{Ray, Vec3};
use gizmo::prelude::*;

// ═══════════════════════════════════════════════════════════════
// ANA GİRİŞ NOKTASI
// ═══════════════════════════════════════════════════════════════

/// Called every frame; carries out raycast and rubber-band selection.
pub fn handle_studio_input(
    world: &mut World,
    state: &mut EditorState,
    ray: Ray,
    player_id: Entity,
    do_raycast: bool,
    ctrl_pressed: bool,
) {
    if do_raycast {
        perform_raycast(world, state, ray, player_id, ctrl_pressed);
    }

    if let Some((start, end)) = state.selection.rubber_band_request.take() {
        perform_rubber_band_selection(world, state, start, end, player_id, ctrl_pressed);
    }
}

// ═══════════════════════════════════════════════════════════════
// RAYCAST SEÇİMİ
// ═══════════════════════════════════════════════════════════════

/// Does a hit on `id` belong to the editor's own furniture — the grid — rather than to the scene?
///
/// Decided on what a click selects, the entity's selection root (`find_selection_root`), by the
/// engine's one rule for tooling (`gizmo::core::component::is_editor_only`). It was a list of names
/// here: a scene's own entity called "Directional Light" could not be clicked, a renamed sun could,
/// and a light's icon, which is furniture under a scene light, was refused rather than selecting
/// the light it stands for. Now the icon selects its light, as a camera's handle selects its camera.
fn is_editor_entity(world: &World, id: Entity) -> bool {
    let root = find_selection_root(world, id);
    let marked = world
        .query::<&gizmo::core::component::EditorOnly>()
        .get(root)
        .is_some();
    let names = world.query::<&gizmo::core::component::EntityName>();
    gizmo::core::component::is_editor_only(marked, names.get(root).map(|n| n.0.as_str()))
}

/// Clicks the nearest object in the scene along the mouse ray.
/// Works with an OBB (oriented bounding box) test.
fn perform_raycast(
    world: &mut World,
    state: &mut EditorState,
    ray: Ray,
    player_id: Entity,
    ctrl_pressed: bool,
) {
    state.do_raycast = false;

    let hit = find_closest_hit(world, &ray, player_id);

    match hit {
        Some(hit_id) => {
            // Parent zincirini yukarı takip et → root entity'yi bul (Blender davranışı)
            let root_id = find_selection_root(world, hit_id);

            let name = world
                .query::<&gizmo::core::component::EntityName>()
                .get(root_id)
                .map(|n| n.0.clone())
                .unwrap_or_else(|| format!("Entity {}", root_id));
            state.log_info(&format!("Seçildi: {}", name));

            if let Some(entity) = world.live(root_id) {
                if ctrl_pressed {
                    state.toggle_selection(entity);
                } else {
                    state.select_exclusive(entity);
                }
            }
        }
        None => {
            state.log_info("Boşluğa tıklandı, seçim temizlendi.");
            state.clear_selection();
        }
    }
}

/// Finds an entity's topmost selectable ancestor (its root).
/// For glTF models it walks from the mesh child up to the glTF root.
/// A depth limit of 32 levels guards against an infinite loop.
fn find_selection_root(world: &World, start_id: Entity) -> Entity {
    let parents = world.query::<&gizmo::core::component::Parent>();
    let mut current = start_id;

    for _ in 0..32 {
        match parents.get(current) {
            Some(parent) if world.is_alive(parent.0) => current = parent.0,
            _ => break, // Root'a ulaştık
        }
    }

    current
}

/// Sweeps the ray against every object in the scene and returns the id of the nearest hit.
fn find_closest_hit(world: &World, ray: &Ray, player_id: Entity) -> Option<Entity> {
    let mut closest_t = f32::MAX;
    let mut hit_entity = None;

    let global_transforms = world.query::<&gizmo::physics::components::GlobalTransform>();
    let colliders = world.query::<&Collider>();
    let meshes = crate::drawn_mesh::DrawnMeshes::new(world);
    let is_hidden = world.query::<&gizmo::core::component::IsHidden>();

    for (entity, t) in world.query::<(Entity, &Transform)>().iter() {
        // Filtreleme: Kamera, gizli, editör objeleri
        if entity == player_id || is_hidden.get(entity).is_some() || is_editor_entity(world, entity)
        {
            continue;
        }

        // Objenin OBB bilgilerini topla
        let obb = match compute_entity_obb(entity, t, &meshes, &colliders, &global_transforms) {
            Some(obb) => obb,
            None => continue, // Hacmi olmayan objeleri atla
        };

        // Işın testi
        if let Some(hit_t) = ray.intersect_obb(obb.center, obb.half_extents, obb.rotation) {
            if hit_t > 0.0 && hit_t < closest_t {
                closest_t = hit_t;
                hit_entity = Some(entity);
            }
        }
    }

    hit_entity
}

/// Bir entity'nin OBB (Oriented Bounding Box) bilgilerini hesaplar.
struct ObbInfo {
    center: Vec3,
    half_extents: Vec3,
    rotation: gizmo::math::Quat,
}

fn compute_entity_obb(
    id: Entity,
    local_transform: &Transform,
    meshes: &crate::drawn_mesh::DrawnMeshes<'_>,
    colliders: &gizmo::core::Query<'_, &Collider>,
    global_transforms: &gizmo::core::Query<'_, &gizmo::physics::components::GlobalTransform>,
) -> Option<ObbInfo> {
    let mut extents;
    let mut local_offset = Vec3::ZERO;

    if let Some(mesh) = meshes.get(id) {
        let (min, max) = (mesh.bounds.min, mesh.bounds.max);
        extents = Vec3::new(
            (max.x - min.x).abs() * 0.5,
            (max.y - min.y).abs() * 0.5,
            (max.z - min.z).abs() * 0.5,
        );
        local_offset = Vec3::new(
            (max.x + min.x) * 0.5,
            (max.y + min.y) * 0.5,
            (max.z + min.z) * 0.5,
        );
        // Çok ince mesh'ler için minimum tıklanabilir alan
        extents = extents.max(Vec3::splat(0.1));
    } else {
        let col = colliders.get(id)?;
        let aabb = col.compute_aabb(Vec3::ZERO, gizmo::math::Quat::IDENTITY);
        extents = Vec3::new(
            aabb.half_extents().x,
            aabb.half_extents().y,
            aabb.half_extents().z,
        );
    }

    // Global transform üzerinden pozisyon, rotasyon, scale al
    let (g_pos, g_rot, g_scale) = if let Some(gt) = global_transforms.get(id) {
        gizmo::renderer::decompose_mat4(gt.matrix)
    } else {
        (
            local_transform.position,
            local_transform.rotation,
            local_transform.scale,
        )
    };

    // Renderer: model = global_transform * center_offset
    // center_offset'i OBB merkezine ekle (visual mesh ile aynı pozisyon)
    let mesh_center_offset = meshes
        .get(id)
        .map(|m| m.center_offset)
        .unwrap_or(Vec3::ZERO);
    let total_local_offset = local_offset + mesh_center_offset;

    Some(ObbInfo {
        center: g_pos + (g_rot * (total_local_offset * g_scale)),
        half_extents: Vec3::new(
            extents.x * g_scale.x,
            extents.y * g_scale.y,
            extents.z * g_scale.z,
        ),
        rotation: g_rot,
    })
}

// ═══════════════════════════════════════════════════════════════
// RUBBER BAND (KUTU) SEÇİMİ
// ═══════════════════════════════════════════════════════════════

/// Box multi-selection — draws a rectangle in screen coordinates and selects what is inside
/// it.
fn perform_rubber_band_selection(
    world: &mut World,
    state: &mut EditorState,
    start: gizmo::math::Vec2,
    end: gizmo::math::Vec2,
    player_id: Entity,
    ctrl_pressed: bool,
) {
    let (view_mat, proj_mat, scene_rect) =
        match (state.camera.view, state.camera.proj, state.scene_view_rect) {
            (Some(v), Some(p), Some(r)) => (v, p, r),
            _ => return,
        };

    let vp_mat = proj_mat * view_mat;
    let rect_left = scene_rect.min.x;
    let rect_top = scene_rect.min.y;
    let rect_width = scene_rect.max.x - rect_left;
    let rect_height = scene_rect.max.y - rect_top;

    let (min_x, max_x) = (start.x.min(end.x), start.x.max(end.x));
    let (min_y, max_y) = (start.y.min(end.y), start.y.max(end.y));

    if !ctrl_pressed {
        state.selection.entities.clear();
    }

    let global_transforms = world.query::<&gizmo::physics::components::GlobalTransform>();
    let is_hidden = world.query::<&gizmo::core::component::IsHidden>();
    let colliders = world.query::<&Collider>();
    let meshes = crate::drawn_mesh::DrawnMeshes::new(world);

    for (id, t) in world.query::<(Entity, &Transform)>().iter() {
        if id == player_id || is_hidden.get(id).is_some() || is_editor_entity(world, id) {
            continue;
        }

        // Hacmi olmayanları atla
        if colliders.get(id).is_none() && meshes.get(id).is_none() {
            continue;
        }

        // Global pozisyon hesapla
        let (g_pos, g_rot, g_scale) = if let Some(gt) = global_transforms.get(id) {
            gizmo::renderer::decompose_mat4(gt.matrix)
        } else {
            (t.position, t.rotation, t.scale)
        };

        let mut local_offset = Vec3::ZERO;
        if let Some(mesh) = meshes.get(id) {
            let (min, max) = (mesh.bounds.min, mesh.bounds.max);
            local_offset = Vec3::new(
                (max.x + min.x) * 0.5,
                (max.y + min.y) * 0.5,
                (max.z + min.z) * 0.5,
            );
            // Renderer ile aynı: center_offset'i ekle
            local_offset += mesh.center_offset;
        }

        let center = g_pos + (g_rot * (local_offset * g_scale));

        // World → Screen dönüşümü
        let clip = vp_mat * gizmo::math::Vec4::new(center.x, center.y, center.z, 1.0);
        if clip.w <= 0.0 {
            continue; // Kamera arkasında
        }

        let ndc = gizmo::math::Vec3::new(clip.x, clip.y, clip.z) / clip.w;
        let screen_x = ((ndc.x + 1.0) / 2.0) * rect_width + rect_left;
        let screen_y = ((1.0 - ndc.y) / 2.0) * rect_height + rect_top;

        if screen_x >= min_x && screen_x <= max_x && screen_y >= min_y && screen_y <= max_y {
            // Child mesh yerine root entity'yi seç (raycast ile aynı davranış)
            let root_id = find_selection_root(world, id);
            if let Some(entity) = world.live(root_id) {
                state.selection.entities.insert(entity);
            }
        }
    }
}

// ═══════════════════════════════════════════════════════════════
// KAMERA IŞINI OLUŞTURMA
// ═══════════════════════════════════════════════════════════════

/// Builds the camera ray from NDC coordinates.
/// `ndc_x`, `ndc_y` are screen coordinates normalised into -1..1.
pub fn build_ray(
    world: &World,
    player_id: Entity,
    ndc_x: f32,
    ndc_y: f32,
    aspect: f32,
    _wh: f32,
) -> Option<Ray> {
    let transforms = world.query::<&Transform>();
    let cameras = world.query::<&gizmo::renderer::components::Camera>();

    let cam_t = transforms.get(player_id)?;
    let cam = cameras.get(player_id)?;

    let view = gizmo::renderer::components::Camera::view(cam_t.position, cam_t.rotation);
    let proj = cam.get_projection(aspect);
    let inv_vp = (proj * view).inverse();

    // WGPU: Z=0 yakın düzlem, Z=1 uzak düzlem. Ray::from_ndc kanonik guard'lı
    // yolu kullanır: tekil VP-inverse veya dejenere (far==near) yön ham
    // .normalize() ile NaN üretmek yerine güvenli varsayılana düşer.
    Some(Ray::from_ndc(gizmo::math::Vec2::new(ndc_x, ndc_y), inv_vp))
}

#[cfg(test)]
mod tests {
    // Real production functions exercised against a HEADLESS World (no GPU, no
    // window). Transform / Camera / Collider are plain-data components, so we can
    // spawn entities and drive the actual picking/selection logic. Private helpers
    // (`find_selection_root`, `is_editor_entity`, `compute_entity_obb`) are reachable
    // because this module is a descendant of the one that defines them.
    use super::{
        build_ray, compute_entity_obb, find_selection_root, is_editor_entity,
        perform_rubber_band_selection,
    };
    use gizmo::core::component::{EntityName, Parent};
    use gizmo::core::Entity;
    use gizmo::math::{Quat, Vec3};
    use gizmo::physics::components::{GlobalTransform, Transform};
    use gizmo::physics::Collider;
    use gizmo::prelude::World;
    use gizmo::renderer::components::Camera;

    const FRAC_PI_2: f32 = std::f32::consts::FRAC_PI_2;

    fn make_camera() -> Camera {
        Camera::new(90.0_f32.to_radians(), 0.1, 100.0, true)
    }

    fn spawn_camera(world: &mut World, pos: Vec3, yaw: f32, pitch: f32) -> Entity {
        let e = world.spawn();
        world.add_component(
            e,
            Transform::new(pos).with_rotation(Camera::rotation_from(yaw, pitch)),
        );
        world.add_component(e, make_camera());
        e
    }

    // ── build_ray ──────────────────────────────────────────────────────────

    /// Center-of-screen ray must originate a finite point and aim exactly along the
    /// camera's forward vector — the invariant the whole picking pipeline relies on.
    #[test]
    fn build_ray_center_points_along_camera_forward() {
        let mut world = World::new();
        // yaw=-PI/2 → forward ≈ (0,0,-1) per Camera::forward_from.
        let cam_id = spawn_camera(&mut world, Vec3::new(2.0, 3.0, 4.0), -FRAC_PI_2, 0.0);

        let ray = build_ray(&world, cam_id, 0.0, 0.0, 1.0, 1.0).expect("ray built");
        assert!(
            ray.is_valid(),
            "ray direction must be unit-length and finite"
        );
        assert!(ray.origin.is_finite());

        let forward = Camera::forward_from(-FRAC_PI_2, 0.0);
        let d = ray.direction;
        assert!(
            (d.x - forward.x).abs() < 1e-3,
            "dir.x={} fwd.x={}",
            d.x,
            forward.x
        );
        assert!(
            (d.y - forward.y).abs() < 1e-3,
            "dir.y={} fwd.y={}",
            d.y,
            forward.y
        );
        assert!(
            (d.z - forward.z).abs() < 1e-3,
            "dir.z={} fwd.z={}",
            d.z,
            forward.z
        );
    }

    /// Screen top vs bottom must tilt the ray up vs down (NDC +Y is up in WGPU),
    /// and screen right vs left must tilt along the camera's right axis. These
    /// monotonic invariants catch a flipped/ swapped unproject axis.
    #[test]
    fn build_ray_screen_edges_tilt_monotonically() {
        let mut world = World::new();
        let cam_id = spawn_camera(&mut world, Vec3::ZERO, -FRAC_PI_2, 0.0);

        let up = build_ray(&world, cam_id, 0.0, 0.5, 1.0, 1.0)
            .unwrap()
            .direction;
        let down = build_ray(&world, cam_id, 0.0, -0.5, 1.0, 1.0)
            .unwrap()
            .direction;
        assert!(
            up.y > down.y,
            "top-of-screen ray must aim higher: {} vs {}",
            up.y,
            down.y
        );

        // For yaw=-PI/2 the camera-right axis is +X, so screen-right tilts +X.
        let right = build_ray(&world, cam_id, 0.5, 0.0, 1.0, 1.0)
            .unwrap()
            .direction;
        let left = build_ray(&world, cam_id, -0.5, 0.0, 1.0, 1.0)
            .unwrap()
            .direction;
        assert!(
            right.x > left.x,
            "screen-right ray must aim +X: {} vs {}",
            right.x,
            left.x
        );
    }

    /// build_ray short-circuits to None when the entity lacks a Camera OR a Transform
    /// (both `?` early-returns), instead of fabricating a bogus ray.
    #[test]
    fn build_ray_none_without_camera_or_transform() {
        let mut world = World::new();

        let no_cam = world.spawn();
        world.add_component(no_cam, Transform::new(Vec3::ZERO));
        assert!(build_ray(&world, no_cam, 0.0, 0.0, 1.0, 1.0).is_none());

        let no_tf = world.spawn();
        world.add_component(no_tf, make_camera());
        assert!(build_ray(&world, no_tf, 0.0, 0.0, 1.0, 1.0).is_none());

        // Entirely unknown id.
        assert!(build_ray(&world, Entity::new(987_654, 0), 0.0, 0.0, 1.0, 1.0).is_none());
    }

    // ── find_selection_root (Blender-style parent walk) ─────────────────────

    #[test]
    fn find_selection_root_walks_to_topmost_ancestor() {
        let mut world = World::new();
        let a = world.spawn(); // root
        let b = world.spawn();
        let c = world.spawn();
        world.add_component(b, Parent(a));
        world.add_component(c, Parent(b));

        // A root resolves to itself.
        assert_eq!(find_selection_root(&world, a), a);
        // A direct child resolves to its parent.
        assert_eq!(find_selection_root(&world, b), a);
        // A grandchild walks the whole chain up to the root.
        assert_eq!(find_selection_root(&world, c), a);
    }

    /// A pathological Parent cycle must NOT hang: the 32-level cap bounds the walk.
    /// The test completing at all proves termination; the result is one of the two.
    #[test]
    fn find_selection_root_cycle_is_bounded_no_hang() {
        let mut world = World::new();
        let a = world.spawn();
        let b = world.spawn();
        world.add_component(a, Parent(b));
        world.add_component(b, Parent(a));

        let root = find_selection_root(&world, a);
        assert!(root == a || root == b);
    }

    // ── is_editor_entity (what a click may not select) ─────────────────────

    /// The grid — editor furniture at its root — is never clicked; a scene's light is, by its name
    /// or by its icon, which is furniture under it.
    #[test]
    fn furniture_is_not_clicked_and_a_lights_icon_selects_the_light() {
        use gizmo::core::component::{EditorOnly, Parent};
        let mut world = World::new();
        let named = |world: &mut World, name: &str| {
            let e = world.spawn();
            world.add_component(e, EntityName(name.to_string()));
            e
        };
        let guidelines = named(&mut world, "Editor Guidelines");
        world.add_component(guidelines, EditorOnly);
        let grid = named(&mut world, "Editor Grid");
        world.add_component(grid, EditorOnly);
        world.add_component(grid, Parent(guidelines));
        assert!(
            is_editor_entity(&world, grid),
            "the grid, under the editor's guidelines"
        );
        // The legacy name rule still holds for scenes written before the marker.
        let unmarked = named(&mut world, "Editor Grid");
        assert!(is_editor_entity(&world, unmarked));

        let sun = named(&mut world, "Directional Light");
        assert!(
            !is_editor_entity(&world, sun),
            "a scene light is scene content, whatever it is called"
        );
        let icon = named(&mut world, "Editor Light Icon 1");
        world.add_component(icon, EditorOnly);
        world.add_component(icon, Parent(sun));
        assert!(
            !is_editor_entity(&world, icon),
            "the icon is clicked, and selects its light"
        );
        assert_eq!(find_selection_root(&world, icon), sun);

        let cube = named(&mut world, "Default Cube");
        assert!(!is_editor_entity(&world, cube));
        let anon = world.spawn();
        assert!(!is_editor_entity(&world, anon));
    }

    // ── compute_entity_obb (collider fallback path — no GPU mesh needed) ─────

    fn obb_of(world: &World, id: Entity) -> Option<super::ObbInfo> {
        let transforms = world.query::<&Transform>();
        let meshes = crate::drawn_mesh::DrawnMeshes::new(world);
        let colliders = world.query::<&Collider>();
        let gts = world.query::<&GlobalTransform>();
        let t = transforms.get(id).unwrap();
        compute_entity_obb(id, t, &meshes, &colliders, &gts)
    }

    #[test]
    fn compute_obb_from_box_collider_uses_transform() {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Transform::new(Vec3::new(5.0, 0.0, 0.0)));
        world.add_component(e, Collider::box_collider(Vec3::new(0.5, 0.5, 0.5)));

        let obb = obb_of(&world, e).expect("collider yields an OBB");
        assert!((obb.center - Vec3::new(5.0, 0.0, 0.0)).length() < 1e-4);
        assert!((obb.half_extents - Vec3::new(0.5, 0.5, 0.5)).length() < 1e-4);
        // No GlobalTransform present → OBB inherits the identity local rotation.
        let dot = obb.rotation.dot(Quat::IDENTITY).abs();
        assert!(
            (dot - 1.0).abs() < 1e-4,
            "rotation should be identity, dot={dot}"
        );
    }

    /// Non-uniform scale must multiply the half-extents component-wise while leaving
    /// the (zero-offset) collider center anchored at the entity position.
    #[test]
    fn compute_obb_scales_half_extents() {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(
            e,
            Transform::new(Vec3::new(5.0, 0.0, 0.0)).with_scale(Vec3::new(2.0, 3.0, 4.0)),
        );
        world.add_component(e, Collider::box_collider(Vec3::new(0.5, 0.5, 0.5)));

        let obb = obb_of(&world, e).unwrap();
        assert!((obb.half_extents - Vec3::new(1.0, 1.5, 2.0)).length() < 1e-4);
        // Center unaffected by scale because the collider offset is zero.
        assert!((obb.center - Vec3::new(5.0, 0.0, 0.0)).length() < 1e-4);
    }

    /// **A mesh held by handle is clicked through its mesh.** `MeshBundle` puts a `Handle<Mesh>` on
    /// the entity and the mesh in `Assets`; the picking OBB is the mesh's bounds — a ±1 cube, so a
    /// half-extent of 1 — as for a mesh held as a component. Until 2026-11-16 such an entity had no
    /// OBB at all: it was not drawn in the viewport and a click went through it.
    #[test]
    fn compute_obb_from_a_mesh_held_by_handle() {
        let instance = gizmo::wgpu::Instance::new(gizmo::wgpu::InstanceDescriptor {
            backends: gizmo::wgpu::Backends::NOOP,
            backend_options: gizmo::wgpu::BackendOptions {
                noop: gizmo::wgpu::NoopBackendOptions {
                    enable: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..gizmo::wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = pollster::block_on(
            instance.request_adapter(&gizmo::wgpu::RequestAdapterOptions::default()),
        )
        .expect("the noop adapter");
        let (device, _queue) =
            pollster::block_on(adapter.request_device(&gizmo::wgpu::DeviceDescriptor::default()))
                .expect("a noop device");

        let mut world = World::new();
        let mut meshes = gizmo::core::asset::Assets::<gizmo::renderer::components::Mesh>::new();
        let handle = meshes.add(gizmo::renderer::asset::AssetManager::create_cube(&device));
        world.insert_resource(meshes);
        let e = world.spawn();
        world.add_component(e, Transform::new(Vec3::new(3.0, 0.0, 0.0)));
        world.add_component(e, handle);

        let obb = obb_of(&world, e).expect("a mesh held by handle yields an OBB");
        assert!(
            (obb.center - Vec3::new(3.0, 0.0, 0.0)).length() < 1e-4,
            "{:?}",
            obb.center
        );
        assert!(
            (obb.half_extents - Vec3::ONE).length() < 1e-4,
            "{:?}",
            obb.half_extents
        );
    }

    #[test]
    fn compute_obb_none_without_mesh_or_collider() {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Transform::new(Vec3::ZERO));
        assert!(obb_of(&world, e).is_none());
    }

    // ── Rubber-band world→screen projection (mirror of
    //    perform_rubber_band_selection). Guards the NDC→pixel mapping, whose Y axis
    //    is FLIPPED (top-left origin). Kept as a formula mirror because the real fn
    //    is welded to World + camera matrices; the arithmetic is the fragile part.
    fn ndc_to_screen(ndc_x: f32, ndc_y: f32, rect: (f32, f32, f32, f32)) -> (f32, f32) {
        let (left, top, width, height) = rect;
        let sx = ((ndc_x + 1.0) / 2.0) * width + left;
        let sy = ((1.0 - ndc_y) / 2.0) * height + top;
        (sx, sy)
    }

    #[test]
    fn rubber_band_projection_center_and_flipped_y() {
        // Scene rect: origin (100,50), size 800x600.
        let rect = (100.0, 50.0, 800.0, 600.0);

        // NDC center → rect center.
        let (cx, cy) = ndc_to_screen(0.0, 0.0, rect);
        assert!((cx - 500.0).abs() < 1e-3);
        assert!((cy - 350.0).abs() < 1e-3);

        // NDC top (+1 y) maps to the TOP pixel row (min y) because y is flipped.
        let (_, top_y) = ndc_to_screen(0.0, 1.0, rect);
        assert!(
            (top_y - 50.0).abs() < 1e-3,
            "top of NDC must map to top pixel: {top_y}"
        );
        // NDC bottom (-1 y) maps to the BOTTOM pixel row.
        let (_, bot_y) = ndc_to_screen(0.0, -1.0, rect);
        assert!(
            (bot_y - 650.0).abs() < 1e-3,
            "bottom of NDC must map to bottom pixel: {bot_y}"
        );

        // NDC left/right map to the rect's left/right edges (x is NOT flipped).
        assert!((ndc_to_screen(-1.0, 0.0, rect).0 - 100.0).abs() < 1e-3);
        assert!((ndc_to_screen(1.0, 0.0, rect).0 - 900.0).abs() < 1e-3);
    }

    // ── perform_rubber_band_selection ──────────────────────────────────────
    //
    // Ninety lines of rules and, until now, no test: which entities the box skips, where their
    // screen point comes from, what happens to things behind the camera, whether ctrl adds or
    // replaces, and whether a hit on a child selects the child or its root. Each is a rule someone
    // can break without any other test noticing, and the picking code right above this has ten.

    /// A camera at the origin looking down -Z, with the editor state a box-select needs: the view
    /// and projection it projects with, and the viewport rect it maps into.
    fn box_select_state(rect_w: f32, rect_h: f32) -> gizmo::editor::EditorState {
        let mut ed = gizmo::editor::EditorState::default();
        let cam = make_camera();
        ed.camera.view = Some(Camera::view(
            Vec3::ZERO,
            Camera::rotation_from(-FRAC_PI_2, 0.0),
        ));
        ed.camera.proj = Some(cam.get_projection(rect_w / rect_h));
        ed.scene_view_rect = Some(gizmo::egui::Rect::from_min_size(
            gizmo::egui::pos2(0.0, 0.0),
            gizmo::egui::vec2(rect_w, rect_h),
        ));
        ed
    }

    /// An entity with a collider (so it has "volume") at `pos`.
    fn spawn_solid(world: &mut World, pos: Vec3) -> u32 {
        let e = world.spawn();
        world.add_component(e, Transform::new(pos));
        world.add_component(e, Collider::box_collider(Vec3::splat(0.5)));
        e.id()
    }

    /// The whole screen selects what is in front of the camera and nothing behind it.
    #[test]
    fn a_box_over_the_whole_screen_takes_what_the_camera_can_see() {
        let mut world = World::new();
        let cam = spawn_camera(&mut world, Vec3::ZERO, -FRAC_PI_2, 0.0);
        let in_front = spawn_solid(&mut world, Vec3::new(0.0, 0.0, -10.0));
        let behind = spawn_solid(&mut world, Vec3::new(0.0, 0.0, 10.0));
        let mut ed = box_select_state(800.0, 600.0);

        perform_rubber_band_selection(
            &mut world,
            &mut ed,
            gizmo::math::Vec2::new(0.0, 0.0),
            gizmo::math::Vec2::new(800.0, 600.0),
            cam,
            false,
        );

        let ids: Vec<u32> = ed.selection.entities.iter().map(|e| e.id()).collect();
        assert!(
            ids.contains(&in_front),
            "the object in front of the camera should be selected"
        );
        assert!(
            !ids.contains(&behind),
            "an object BEHIND the camera projects to a screen point too — `clip.w <= 0` is the \
             only thing keeping it out of the box"
        );
        assert!(
            !ids.contains(&cam.id()),
            "the camera being looked through is never a target"
        );
    }

    /// A box over one half of the screen takes only what falls in that half.
    #[test]
    fn the_box_is_a_screen_rectangle_not_a_select_all() {
        let mut world = World::new();
        let cam = spawn_camera(&mut world, Vec3::ZERO, -FRAC_PI_2, 0.0);
        // yaw=-PI/2 → camera-right is +X, so +X lands on the right half of the screen.
        let right = spawn_solid(&mut world, Vec3::new(4.0, 0.0, -10.0));
        let left = spawn_solid(&mut world, Vec3::new(-4.0, 0.0, -10.0));
        let mut ed = box_select_state(800.0, 600.0);

        // Right half only.
        perform_rubber_band_selection(
            &mut world,
            &mut ed,
            gizmo::math::Vec2::new(400.0, 0.0),
            gizmo::math::Vec2::new(800.0, 600.0),
            cam,
            false,
        );

        let ids: Vec<u32> = ed.selection.entities.iter().map(|e| e.id()).collect();
        assert!(
            ids.contains(&right),
            "the object on the right half should be selected"
        );
        assert!(
            !ids.contains(&left),
            "the object on the left half should not"
        );
    }

    /// The corners may arrive in any order — dragging up-left is the same box as down-right.
    #[test]
    fn the_drag_direction_does_not_change_the_box() {
        let mut world = World::new();
        let cam = spawn_camera(&mut world, Vec3::ZERO, -FRAC_PI_2, 0.0);
        let target = spawn_solid(&mut world, Vec3::new(4.0, 0.0, -10.0));

        let mut forwards = box_select_state(800.0, 600.0);
        perform_rubber_band_selection(
            &mut world,
            &mut forwards,
            gizmo::math::Vec2::new(400.0, 0.0),
            gizmo::math::Vec2::new(800.0, 600.0),
            cam,
            false,
        );
        let mut backwards = box_select_state(800.0, 600.0);
        perform_rubber_band_selection(
            &mut world,
            &mut backwards,
            gizmo::math::Vec2::new(800.0, 600.0),
            gizmo::math::Vec2::new(400.0, 0.0),
            cam,
            false,
        );

        let a: Vec<u32> = forwards.selection.entities.iter().map(|e| e.id()).collect();
        let b: Vec<u32> = backwards
            .selection
            .entities
            .iter()
            .map(|e| e.id())
            .collect();
        assert!(a.contains(&target) && b.contains(&target));
        assert_eq!(
            a.len(),
            b.len(),
            "dragging the other way must select the same set"
        );
    }

    /// Without ctrl the box REPLACES the selection; with ctrl it adds to it.
    #[test]
    fn ctrl_adds_to_the_selection_and_a_plain_drag_replaces_it() {
        let mut world = World::new();
        let cam = spawn_camera(&mut world, Vec3::ZERO, -FRAC_PI_2, 0.0);
        let right = spawn_solid(&mut world, Vec3::new(4.0, 0.0, -10.0));
        let left = spawn_solid(&mut world, Vec3::new(-4.0, 0.0, -10.0));

        let left_half = (
            gizmo::math::Vec2::new(0.0, 0.0),
            gizmo::math::Vec2::new(400.0, 600.0),
        );
        let right_half = (
            gizmo::math::Vec2::new(400.0, 0.0),
            gizmo::math::Vec2::new(800.0, 600.0),
        );

        // Plain drag over the right half, then a plain drag over the left: only the left survives.
        let mut ed = box_select_state(800.0, 600.0);
        perform_rubber_band_selection(&mut world, &mut ed, right_half.0, right_half.1, cam, false);
        perform_rubber_band_selection(&mut world, &mut ed, left_half.0, left_half.1, cam, false);
        let ids: Vec<u32> = ed.selection.entities.iter().map(|e| e.id()).collect();
        assert!(
            ids.contains(&left) && !ids.contains(&right),
            "a plain drag replaces"
        );

        // Same two drags with ctrl on the second: both survive.
        let mut ed = box_select_state(800.0, 600.0);
        perform_rubber_band_selection(&mut world, &mut ed, right_half.0, right_half.1, cam, false);
        perform_rubber_band_selection(&mut world, &mut ed, left_half.0, left_half.1, cam, true);
        let ids: Vec<u32> = ed.selection.entities.iter().map(|e| e.id()).collect();
        assert!(ids.contains(&left) && ids.contains(&right), "ctrl adds");
    }

    /// An entity with neither a collider nor a mesh has no volume to box-select.
    #[test]
    fn things_without_volume_are_not_selectable() {
        let mut world = World::new();
        let cam = spawn_camera(&mut world, Vec3::ZERO, -FRAC_PI_2, 0.0);
        let ghost = world.spawn();
        world.add_component(ghost, Transform::new(Vec3::new(0.0, 0.0, -10.0)));
        let mut ed = box_select_state(800.0, 600.0);

        perform_rubber_band_selection(
            &mut world,
            &mut ed,
            gizmo::math::Vec2::new(0.0, 0.0),
            gizmo::math::Vec2::new(800.0, 600.0),
            cam,
            false,
        );
        assert!(
            !ed.selection.entities.iter().any(|e| e.id() == ghost.id()),
            "a transform with no collider and no mesh is not a thing you can rubber-band"
        );
    }

    /// A hidden entity is not selectable, for the same reason it is not visible.
    #[test]
    fn hidden_entities_stay_out_of_the_box() {
        let mut world = World::new();
        let cam = spawn_camera(&mut world, Vec3::ZERO, -FRAC_PI_2, 0.0);
        let hidden = spawn_solid(&mut world, Vec3::new(0.0, 0.0, -10.0));
        let e = world.get_entity(hidden).unwrap();
        world.add_component(e, gizmo::core::component::IsHidden);
        let mut ed = box_select_state(800.0, 600.0);

        perform_rubber_band_selection(
            &mut world,
            &mut ed,
            gizmo::math::Vec2::new(0.0, 0.0),
            gizmo::math::Vec2::new(800.0, 600.0),
            cam,
            false,
        );
        assert!(
            ed.selection.entities.is_empty(),
            "a hidden entity must not be box-selected"
        );
    }

    /// Boxing a child selects its ROOT — the same rule clicking one follows, so the two ways of
    /// selecting the same object cannot disagree.
    #[test]
    fn boxing_a_child_selects_the_root_it_belongs_to() {
        let mut world = World::new();
        let cam = spawn_camera(&mut world, Vec3::ZERO, -FRAC_PI_2, 0.0);
        let root = spawn_solid(&mut world, Vec3::new(0.0, 0.0, -10.0));
        let child = spawn_solid(&mut world, Vec3::new(0.2, 0.0, -10.0));
        let child_e = world.get_entity(child).unwrap();
        let root_e = world.get_entity(root).unwrap();
        world.add_component(child_e, Parent(root_e));

        let mut ed = box_select_state(800.0, 600.0);
        perform_rubber_band_selection(
            &mut world,
            &mut ed,
            gizmo::math::Vec2::new(0.0, 0.0),
            gizmo::math::Vec2::new(800.0, 600.0),
            cam,
            false,
        );

        let ids: Vec<u32> = ed.selection.entities.iter().map(|e| e.id()).collect();
        assert!(ids.contains(&root), "the root must be in the selection");
        assert!(
            !ids.contains(&child),
            "the child should have resolved to its root, exactly as a click does"
        );
    }

    /// With no camera matrices recorded yet — the first frame, before the viewport has drawn —
    /// the box does nothing rather than projecting through a garbage matrix.
    #[test]
    fn a_box_before_the_viewport_has_a_camera_is_a_no_op() {
        let mut world = World::new();
        let cam = spawn_camera(&mut world, Vec3::ZERO, -FRAC_PI_2, 0.0);
        spawn_solid(&mut world, Vec3::new(0.0, 0.0, -10.0));
        let mut ed = gizmo::editor::EditorState::default(); // no view/proj/rect

        perform_rubber_band_selection(
            &mut world,
            &mut ed,
            gizmo::math::Vec2::new(0.0, 0.0),
            gizmo::math::Vec2::new(800.0, 600.0),
            cam,
            false,
        );
        assert!(ed.selection.entities.is_empty());
    }
}
