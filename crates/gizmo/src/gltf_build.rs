//! Building a glTF scene's nodes into entities: what [`Commands::spawn_gltf`] does with a file it
//! has just loaded, and what [`build_requested_gltf_models`] does for a `GltfModel` placed by name.
//! Render-only — a model's meshes need nothing from the physics feature — which is why it is not in
//! `spawner` (render *and* physics).
//!
//! [`Commands::spawn_gltf`]: crate::spawner::Commands::spawn_gltf

use gizmo_core::component::IsHidden;
use gizmo_core::{Entity, EntityName, World};
use gizmo_math::{Quat, Vec3};
use gizmo_physics_core::Transform;
use gizmo_renderer::components::{Material, MeshRenderer};
use gizmo_renderer::gltf_model::{BuildOverFrames, GltfModel};
use gizmo_renderer::Renderer;
use std::sync::Arc;

/// The joints of a model's first skin — the one its root's `Skeleton` is — by glTF node index:
/// which nodes are bones, and which bone each is.
pub(crate) struct Joints(std::collections::HashMap<usize, usize>);

impl Joints {
    pub(crate) fn of(skins: &[gizmo_renderer::SkeletonHierarchy]) -> Self {
        Self(
            skins
                .first()
                .map(|s| {
                    s.joints
                        .iter()
                        .enumerate()
                        .map(|(bone, j)| (j.node_index, bone))
                        .collect()
                })
                .unwrap_or_default(),
        )
    }
}

/// Where a node sits in its model: the model's root, and the nearest bone above it with the
/// transform from that bone to the node's parent, if there is a bone above it.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    pub(crate) root: Entity,
    pub(crate) bone: Option<(usize, gizmo_math::Mat4)>,
}

/// Whether `node` and everything under it are bones and nothing else — no mesh, no other node (a
/// socket a game finds by name). Such a chain is posed by the skeleton, not by entities: an entity
/// for each of its nodes would never move, and would cost every frame's transform propagation and
/// render extraction all the same (a villager's 20 bones, 600 villagers: 12 000 idle entities).
fn bare_bones(node: &gizmo_renderer::asset::GltfNodeData, joints: &Joints) -> bool {
    joints.0.contains_key(&node.index)
        && node.primitives.is_empty()
        && node.children.iter().all(|c| bare_bones(c, joints))
}

/// `node` and everything under it.
pub(crate) fn spawn_gltf_node_flat(
    world: &mut World,
    node: &gizmo_renderer::asset::GltfNodeData,
    parent_id: Entity,
    place: Place,
    joints: &Joints,
    default_mat: Material,
    attach_colliders: bool,
    skeletons: &[gizmo_renderer::components::Skeleton],
) {
    let Some((entity, below)) = spawn_one_node(
        world,
        node,
        parent_id,
        place,
        joints,
        &default_mat,
        attach_colliders,
        skeletons,
    ) else {
        return;
    };
    for child_node in &node.children {
        spawn_gltf_node_flat(
            world,
            child_node,
            entity,
            below,
            joints,
            default_mat.clone(),
            attach_colliders,
            skeletons,
        );
    }
}

/// `node` and its primitives, without its children: its entity, and the place they go. `None` for a
/// chain of bare bones, which becomes no entities.
fn spawn_one_node(
    world: &mut World,
    node: &gizmo_renderer::asset::GltfNodeData,
    parent_id: Entity,
    place: Place,
    joints: &Joints,
    default_mat: &Material,
    attach_colliders: bool,
    skeletons: &[gizmo_renderer::components::Skeleton],
) -> Option<(Entity, Place)> {
    use gizmo_core::component::{Children, Parent};
    // A chain of bare bones becomes no entities: the skeleton poses it.
    if bare_bones(node, joints) {
        return None;
    }
    // A mesh hung on a bone without being skinned to it — a helmet on the head, a cape on the
    // chest, a sword in a hand — follows that bone's animated pose: the bone entities the file's
    // nodes become are not posed (the skeleton is), so parented to one it would stay where the
    // bind pose left it while the body moved. It hangs from the model's root instead, its place
    // written each frame by `BoneAttachmentSystem` from the bone's pose and its offset from it.
    let local = {
        let r = Quat::from_xyzw(
            node.rotation[0],
            node.rotation[1],
            node.rotation[2],
            node.rotation[3],
        );
        let r = if r.is_nan() || r.length() < 0.0001 {
            Quat::IDENTITY
        } else {
            r.normalize()
        };
        gizmo_math::Mat4::from_scale_rotation_translation(
            Vec3::from(node.scale),
            r,
            Vec3::from(node.translation),
        )
    };
    let on_bone = place
        .bone
        .filter(|_| !node.primitives.is_empty() && node.skin_index.is_none());
    let parent_id = if on_bone.is_some() {
        place.root
    } else {
        parent_id
    };
    let entity = world.spawn();
    let name = node.name.clone().unwrap_or_else(|| "GLTF_Node".to_string());
    world.add_component(entity, EntityName(name));
    if let Some(parent) = world.live(parent_id) {
        world.add_component(entity, Parent(parent));
    }
    world.add_component(entity, Children(Vec::new()));

    {
        let mut ch_store = world.query_mut::<&mut Children>();
        // Safe to push since entity just spawned and didn't trigger any complex re-borrow updates
        if let Some(mut parent_ch) = ch_store.get_mut(parent_id) {
            parent_ch.0.push(entity);
        }
    }

    let raw_rot = Quat::from_xyzw(
        node.rotation[0],
        node.rotation[1],
        node.rotation[2],
        node.rotation[3],
    );
    let rot = if raw_rot.is_nan() || raw_rot.length() < 0.0001 {
        Quat::IDENTITY
    } else {
        raw_rot.normalize()
    };

    let mut t = Transform::new(Vec3::new(
        node.translation[0],
        node.translation[1],
        node.translation[2],
    ))
    .with_rotation(rot)
    .with_scale(Vec3::new(node.scale[0], node.scale[1], node.scale[2]));
    t.update_local_matrix();

    if node.skin_index.is_some() || node.name.as_deref() == Some("Armature") {
        t = Transform::default();
        t.update_local_matrix();
    }

    world.add_component(entity, t);
    world.add_component(
        entity,
        gizmo_physics_core::components::GlobalTransform::default(),
    );
    if let Some((bone, above)) = on_bone {
        world.add_component(
            entity,
            gizmo_renderer::components::BoneAttachment {
                bone_index: bone,
                offset: above * local,
            },
        );
    }
    // What the node's children inherit: a bone of their own, or the way down from the one above.
    let below = match joints.0.get(&node.index) {
        Some(&bone) => Place {
            root: place.root,
            bone: Some((bone, gizmo_math::Mat4::IDENTITY)),
        },
        None => Place {
            root: place.root,
            bone: place.bone.map(|(b, above)| (b, above * local)),
        },
    };

    // Per-node/per-primitive → iç-döngü/özyineleme detayı, bu yüzden trace! (bir glTF yüzlerce
    // node içerebilir; aggregate özet çağıran `spawn_gltf`'in info! satırında verilir).
    tracing::trace!(
        entity = entity.id(),
        name = ?node.name,
        primitives = node.primitives.len(),
        children = node.children.len(),
        "glTF node spawn'lanıyor"
    );
    let mut newly_added_prims = Vec::new();
    for primitive in node.primitives.iter() {
        let mesh = &primitive.mesh;
        tracing::trace!(
            source = %mesh.source,
            bounds_min = ?mesh.bounds.min,
            bounds_max = ?mesh.bounds.max,
            "glTF primitive spawn'lanıyor"
        );
        let prim = world.spawn();
        // Named after its material: how a game finds a built model's parts (the surface it tints
        // with a player's colour, say).
        if let Some(name) = &primitive.material_name {
            world.add_component(prim, EntityName(name.clone()));
        }
        let mut prim_t = Transform::new(Vec3::ZERO);
        prim_t.update_local_matrix();
        world.add_component(prim, prim_t);
        world.add_component(
            prim,
            gizmo_physics_core::components::GlobalTransform::default(),
        );
        world.add_component(prim, Parent(entity));
        world.add_component(prim, Children(Vec::new()));

        newly_added_prims.push(prim);

        world.add_component(prim, mesh.clone());
        // The mesh's cache key (`gltf_mesh_<file>_<node>_p<n>`) as its source, so a scene saves the
        // model and the loader reads the file again when it opens. Without it a saved model
        // reopened with no geometry at all.
        world.add_component(prim, gizmo_core::component::MeshSource(mesh.source.clone()));
        world.add_component(
            prim,
            primitive
                .material
                .clone()
                .unwrap_or_else(|| default_mat.clone()),
        );
        world.add_component(prim, MeshRenderer::new());

        if let Some(skin_idx) = node.skin_index {
            if skin_idx < skeletons.len() {
                world.add_component(prim, skeletons[skin_idx].clone());
            }
        }

        if attach_colliders {
            let extents = (mesh.bounds.max - mesh.bounds.min) / 2.0;
            let center_offset = (mesh.bounds.max + mesh.bounds.min) / 2.0;
            let cx = extents.x.max(0.01);
            let cy = extents.y.max(0.01);
            let cz = extents.z.max(0.01);

            // Eğer merkeze tam oturmuyorsa Compound(offset_box) kullanarak hizala
            if center_offset.length_squared() > 0.0001 {
                world.add_component(
                    prim,
                    gizmo_physics_core::Collider::offset_box(
                        center_offset.into(),
                        gizmo_math::Vec3::new(cx, cy, cz),
                    ),
                );
            } else {
                world.add_component(prim, gizmo_physics_core::Collider::new_aabb(cx, cy, cz));
            }
        }
    }

    // Pulling query_mut OUTSIDE the loop avoiding multiple overlapping mutable queries
    if !newly_added_prims.is_empty() {
        {
            let mut ch_store = world.query_mut::<&mut Children>();
            if let Some(mut parent_ch) = ch_store.get_mut(entity) {
                parent_ch.0.extend(newly_added_prims);
            }
        }
    }

    Some((entity, below))
}

/// A model being built a part a frame ([`BuildOverFrames`]): on its root until the last part is in.
#[derive(Clone)]
struct GltfBuilding {
    scene: Arc<gizmo_renderer::asset::loaders::GltfSceneAsset>,
    joints: Arc<Joints>,
    default_mat: Material,
    /// The nodes still to build, the next one last: the way to it down the file's tree (its root's
    /// index, then a child's at each level), and where it hangs.
    left: Vec<(Vec<u32>, Entity, Place)>,
    /// The root was hidden by the build, which shows it again.
    hid: bool,
}

gizmo_core::impl_component!(GltfBuilding);

impl GltfBuilding {
    /// Builds nodes until at least `entities` entities are made; whether that was the last of them.
    fn step(&mut self, world: &mut World, entities: usize) -> bool {
        let mut made = 0;
        while made < entities.max(1) {
            let Some((way, parent, place)) = self.left.pop() else {
                return true;
            };
            let mut nodes = &self.scene.roots;
            for &down in &way[..way.len() - 1] {
                nodes = &nodes[down as usize].children;
            }
            let node = &nodes[way[way.len() - 1] as usize];
            // (What the game took away from a model half built takes what hung from it along.)
            if !world.is_alive(parent) {
                continue;
            }
            let Some((entity, below)) = spawn_one_node(
                world,
                node,
                parent,
                place,
                &self.joints,
                &self.default_mat,
                false,
                &[],
            ) else {
                continue;
            };
            made += 1 + node.primitives.len();
            // Last child first: they are taken from the end, and built in the file's order.
            for child in (0..node.children.len() as u32).rev() {
                let mut way = way.clone();
                way.push(child);
                self.left.push((way, entity, below));
            }
        }
        self.left.is_empty()
    }
}

/// The next part of every model that is built over frames. Whether anything was built.
fn step_building(world: &mut World) -> bool {
    let building: Vec<(Entity, usize)> = {
        let pace = world.query::<&BuildOverFrames>();
        world
            .query::<(Entity, &GltfBuilding)>()
            .iter()
            // (The pace taken off half way: the rest at once.)
            .map(|(e, _)| (e, pace.get(e).map_or(usize::MAX, |p| p.entities as usize)))
            .collect()
    };
    for &(root, entities) in &building {
        let taken = (world.query_mut::<&mut GltfBuilding>().get_mut(root)).map(|mut b| {
            let left = std::mem::take(&mut b.left);
            GltfBuilding { left, ..b.clone() }
        });
        let Some(mut work) = taken else { continue };
        if work.step(world, entities) {
            world.remove_component::<GltfBuilding>(root);
            world.remove_component::<BuildOverFrames>(root);
            if work.hid {
                world.remove_component::<IsHidden>(root);
            }
        } else {
            world.add_component(root, work);
        }
    }
    // A pace with nothing to pace — a model that had its nodes already, or whose file would not load —
    // is taken off: the resolver waits for as long as it is there.
    let idle: Vec<Entity> = {
        let working = world.query::<&GltfBuilding>();
        world
            .query::<(Entity, &GltfModel, &BuildOverFrames)>()
            .iter()
            .filter(|(e, m, _)| {
                working.get(*e).is_none()
                    && !gizmo_renderer::asset::preload::on_its_way(world, &m.path)
            })
            .map(|(e, ..)| e)
            .collect()
    };
    for root in idle {
        world.remove_component::<BuildOverFrames>(root);
    }
    !building.is_empty()
}

/// Builds every glTF model asked for by name: a root carrying a
/// [`GltfModel`](gizmo_renderer::gltf_model::GltfModel) and nothing under it gets the file's nodes,
/// meshes and materials as its descendants, exactly as [`Commands::spawn_gltf`](crate::spawner::Commands::spawn_gltf) would have made
/// them, its own `Transform` kept. What follows in the same frame,
/// [`resolve_gltf_models`](gizmo_renderer::gltf_model::resolve_gltf_models), then gives it its
/// skeletons and its clips — to the [`AnimationPlayer`](gizmo_renderer::components::AnimationPlayer)
/// already on the root if the game put one there, so a clip chosen before the model was built is
/// the one it starts in.
///
/// This is how code that holds only the [`World`] — a game's update, a chunk being loaded — places
/// a model: the file is imported once per path and every later instance is built from the cache,
/// each with its own skeleton. A file that will not load is warned about and the root is left
/// empty (and marked, so it is not tried every frame).
///
/// A root with a [`BuildOverFrames`] gets its nodes a part a frame, hidden until it has them all.
pub(crate) fn build_requested_gltf_models(world: &mut World, renderer: &Renderer) {
    let placed = place_requested_models(world, renderer);
    if step_building(world) || placed {
        // Placed this frame: the new nodes' world matrices from their root's, before anything draws
        // them — otherwise a model's first frame is drawn at the origin.
        crate::systems::render::ensure_global_transforms(world);
    }
}

/// Builds the models just asked for, or readies them to be built over frames. Whether there were any.
fn place_requested_models(world: &mut World, renderer: &Renderer) -> bool {
    use gizmo_core::component::Children;
    use gizmo_renderer::gltf_model::GltfModelResolved;
    let pending: Vec<(Entity, String)> = {
        let resolved = world.query::<&GltfModelResolved>();
        let children = world.query::<&Children>();
        world
            .query::<(Entity, &GltfModel)>()
            .iter()
            .filter(|(e, m)| {
                resolved.get(*e).is_none()
                    && children.get(*e).is_none_or(|c| c.0.is_empty())
                    && !gizmo_renderer::asset::preload::on_its_way(world, &m.path)
            })
            .map(|(e, m)| (e, m.path.clone()))
            .collect()
    };
    if pending.is_empty() {
        return false;
    }
    let (scenes, default_mat) = {
        let mut assets = renderer
            .asset_manager
            .write()
            .unwrap_or_else(|p| p.into_inner());
        let white = assets.create_white_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.scene.texture_bind_group_layout,
        );
        let scenes: Vec<_> = pending
            .iter()
            .map(|(_, path)| {
                assets.gltf_scene(
                    &renderer.device,
                    &renderer.queue,
                    &renderer.scene.texture_bind_group_layout,
                    path,
                )
            })
            .collect();
        (scenes, Material::new(white))
    };
    for ((root, path), scene) in pending.into_iter().zip(scenes) {
        let scene = match scene {
            Ok(scene) => scene,
            Err(error) => {
                tracing::warn!(path, %error, "[GltfModel] the model's file would not load; nothing built");
                world.add_component(root, GltfModelResolved);
                continue;
            }
        };
        if world.get::<Children>(root).is_none() {
            world.add_component(root, Children(Vec::new()));
        }
        // No skeletons here: the resolver gives each skinned mesh its own, found by its source.
        let joints = Joints::of(&scene.skeletons);
        if world.get::<BuildOverFrames>(root).is_some() {
            let hid = world.get::<IsHidden>(root).is_none();
            if hid {
                world.add_component(root, IsHidden);
            }
            let left = (0..scene.roots.len() as u32)
                .rev()
                .map(|i| (vec![i], root, Place { root, bone: None }))
                .collect();
            let default_mat = default_mat.clone();
            world.add_component(
                root,
                GltfBuilding {
                    scene,
                    joints: Arc::new(joints),
                    default_mat,
                    left,
                    hid,
                },
            );
            continue;
        }
        for node in &scene.roots {
            spawn_gltf_node_flat(
                world,
                node,
                root,
                Place { root, bone: None },
                &joints,
                default_mat.clone(),
                false,
                &[],
            );
        }
        tracing::debug!(path, entity = root.id(), "[GltfModel] built from its file");
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_core::component::Children;
    use gizmo_renderer::asset::GltfNodeData;

    fn node(index: usize, name: &str, children: Vec<GltfNodeData>) -> GltfNodeData {
        GltfNodeData {
            index,
            name: Some(name.to_string()),
            skin_index: None,
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            primitives: Vec::new(),
            children,
        }
    }

    /// **A chain of bare bones becomes no entities**: a leg that is bones and nothing else is posed
    /// by the skeleton and gets none, while an arm that ends in a socket a game finds by name keeps
    /// every node down to it, and the armature above them stays.
    #[test]
    fn a_chain_of_bare_bones_becomes_no_entities() {
        // Armature → hips → (spine → hand → socket), (thigh → shin); all but Armature and socket
        // are joints.
        let arm = node(
            2,
            "spine",
            vec![node(3, "hand", vec![node(4, "socket", Vec::new())])],
        );
        let leg = node(5, "thigh", vec![node(6, "shin", Vec::new())]);
        let tree = node(0, "Armature", vec![node(1, "hips", vec![arm, leg])]);
        let joints = Joints(
            [(1, 0), (2, 1), (3, 2), (5, 3), (6, 4)]
                .into_iter()
                .collect(),
        );
        let mut world = World::new();
        let root = world.spawn();
        world.add_component(root, Children(Vec::new()));
        spawn_gltf_node_flat(
            &mut world,
            &tree,
            root,
            Place { root, bone: None },
            &joints,
            crate::test_gpu::noop_material(),
            false,
            &[],
        );
        let mut names: Vec<String> = world
            .query::<&EntityName>()
            .iter()
            .map(|n| n.0.clone())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["Armature", "hand", "hips", "socket", "spine"],
            "the leg, bones alone, is not there"
        );
    }
}
