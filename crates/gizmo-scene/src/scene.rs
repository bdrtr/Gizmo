use crate::error::SceneError;
use gizmo_core::component::{MaterialSource, MeshSource};
use gizmo_core::Entity;
use gizmo_core::{EntityName, World};
use serde::{Deserialize, Serialize};
use std::fs;

use gizmo_core::component::{Children, Parent};
use std::collections::HashMap;

/// Format version written into every scene and prefab file.
///
/// A scene file is data a user authored and expects to keep working. Until this existed
/// there was no way to tell a file apart from one written by a different engine version, so
/// any change to a component's serde shape silently broke every scene ever saved — a RON
/// parse error with nothing to branch on. The repository's own `perfect_car.scene` and one
/// shipped prefab were already unloadable relics of earlier formats, which is what that costs in
/// practice — both are gone from the assets now: the scene is a test fixture
/// (`tests/fixtures/legacy_reflection.scene`, the file that proves
/// [`SceneError::LegacyComponentEncoding`] fires),
/// and the binary prefab is deleted.
///
/// | version | meaning |
/// |---|---|
/// | `0` | pre-versioning. Files written before this field existed; `serde(default)` maps them here. |
/// | `1` | `version` itself. |
/// | `2` | current. A camera's aim is its `Transform`'s rotation; the `yaw`/`pitch` its `Camera` carried are turned into that rotation on load ([`migrate_camera_aim`]). |
///
/// Bump this when the on-disk shape changes, and add the migration to
/// [`SceneData::migrate`].
pub const CURRENT_SCENE_VERSION: u32 = 2;

/// Full scene data — all entities together with their components.
#[derive(Debug, Serialize, Deserialize, Clone)]
#[non_exhaustive]
pub struct SceneData {
    /// Format version — see [`CURRENT_SCENE_VERSION`]. Missing in pre-versioning files,
    /// which `serde(default)` reads as `0`.
    #[serde(default)]
    pub version: u32,
    /// One record per saved entity. [`SceneData::save`] emits them in ascending entity-id
    /// order — that is what `World::iter_alive_entities` yields — which is *not* the same as
    /// parents-before-children.
    ///
    /// Nothing on load depends on the order: it is deliberately two-pass (spawn everything,
    /// *then* wire [`EntityData::parent_id`]), so a child may legally appear before its parent
    /// and a hand-written file may list entities in any order at all.
    ///
    /// [`SceneData::serialize_entities`] omits entities that would carry nothing at all, plus
    /// the studio's own scaffolding. The one deliberate exception is a bare group/pivot node
    /// holding only a [`Children`] list: it is kept, because its children name it through
    /// their `parent_id` and dropping it detaches the subtree on reload.
    pub entities: Vec<EntityData>,
    /// Physics joints, copied verbatim out of the
    /// [`PhysicsWorld`](gizmo_physics_rigid::world::PhysicsWorld) resource.
    ///
    /// They live in that resource rather than on entities, which is why they cannot ride along
    /// inside [`entities`](Self::entities) and get their own list. Endpoints are stored as
    /// save-time entity ids and re-resolved through the load's id map; a joint whose two bodies
    /// are not both present in the file is dropped with a warning, and if the target world has
    /// no `PhysicsWorld` resource the entire list is discarded silently.
    ///
    /// `serde(default)`: scene files written before joints were persisted omit the field and
    /// load as an empty list instead of failing to parse.
    #[serde(default)]
    pub joints: Vec<gizmo_physics_rigid::joints::Joint>,
}

impl Default for SceneData {
    fn default() -> Self {
        Self {
            version: CURRENT_SCENE_VERSION,
            entities: Vec::new(),
            joints: Vec::new(),
        }
    }
}

/// How this layer asks about asset identity, without knowing what an asset is.
///
/// `gizmo-scene` sits *below* `gizmo-renderer`, so it cannot reach the `AssetManager` that owns
/// the path↔UUID registry — and inverting that dependency to get two lookups would be the wrong
/// trade. The caller passes an implementation instead; the facade has one for `AssetManager`.
///
/// Both methods return `None` freely: an unscanned registry, an asset with no `.meta` sidecar, or
/// an identity that no longer exists are all ordinary answers, and every caller here treats
/// "don't know" as "leave the path alone".
pub trait AssetIdentity {
    /// The UUID registered for `path`, as a string, if the registry knows one.
    fn uuid_for_path(&self, path: &str) -> Option<String>;
    /// The **current** path of the asset with this UUID, if the registry knows it.
    fn path_for_uuid(&self, uuid: &str) -> Option<String>;
}

/// A resolver that knows nothing — what [`SceneData::save`] and [`SceneData::load_into`] use.
///
/// It exists so the identity-aware and identity-blind paths are the same code with a different
/// resolver, rather than two code paths that can drift.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoAssetIdentity;

impl AssetIdentity for NoAssetIdentity {
    fn uuid_for_path(&self, _path: &str) -> Option<String> {
        None
    }
    fn path_for_uuid(&self, _uuid: &str) -> Option<String> {
        None
    }
}

impl SceneData {
    /// Write every alive entity in `world` to `file_path`, without recording asset identity.
    ///
    /// See [`save_with_identity`](Self::save_with_identity) for the version that also writes the
    /// UUID fallback, and [`AssetIdentity`] for why the resolver is the caller's to supply.
    ///
    /// # Errors
    ///
    /// The same as [`save_with_identity`](Self::save_with_identity).
    pub fn save(
        world: &World,
        file_path: &str,
        registry: &gizmo_core::registry::ComponentRegistry,
    ) -> Result<(), SceneError> {
        Self::save_with_identity(world, file_path, registry, &NoAssetIdentity)
    }

    /// Load `file_path` into `world`, without consulting asset identity.
    ///
    /// See [`load_into_with_identity`](Self::load_into_with_identity).
    ///
    /// # Errors
    ///
    /// The same as [`load_into_with_identity`](Self::load_into_with_identity).
    pub fn load_into(
        file_path: &str,
        world: &mut World,
        registry: &gizmo_core::registry::ComponentRegistry,
    ) -> Result<(), SceneError> {
        Self::load_into_with_identity(file_path, world, registry, &NoAssetIdentity)
    }

    /// Record the identity of every asset this scene references, where `identity` knows one.
    ///
    /// Run before writing. Paths are left exactly as they are — this only *adds* what a later load
    /// can fall back on, so the file stays readable and a scene whose assets never move is
    /// unaffected by all of this.
    ///
    /// Returns how many references gained an identity, which is the number a caller can log or
    /// assert on. Re-stamping is idempotent for an unchanged tree.
    pub fn stamp_asset_identity(&mut self, identity: &dyn AssetIdentity) -> usize {
        stamp_entity_assets(&mut self.entities, identity)
    }
}

/// The stamping itself, over a plain slice, so a [`SceneData`] and a [`PrefabData`] cannot
/// disagree about what an identity stamp is.
///
/// They did: prefabs were saved and loaded with no identity at all, so an asset that moved broke
/// every prefab referencing it while a scene referencing the same file repaired itself.
fn stamp_entity_assets(entities: &mut [EntityData], identity: &dyn AssetIdentity) -> usize {
    {
        let mut stamped = 0;
        for entity in entities {
            if let Some(source) = entity.mesh_source.as_deref() {
                // A glTF sub-mesh key is not a path — it is `gltf_mesh_<path>_<node>_p<n>` — so
                // asking the registry about it directly answers `None` and the reference gets no
                // identity at all. That was the whole of the sub-mesh gap: the FILE has a UUID,
                // and nothing looked it up. Stamp against the path inside the key.
                let path = gizmo_core::component::MeshSource::split_gltf_key(source)
                    .map_or(source, |(path, _)| path);
                if let Some(uuid) = identity.uuid_for_path(path) {
                    if entity.mesh_uuid.as_deref() != Some(uuid.as_str()) {
                        stamped += 1;
                    }
                    entity.mesh_uuid = Some(uuid);
                }
            }
            if let Some(material) = entity.material_source.as_mut() {
                if let Some(path) = material.texture_source.as_deref() {
                    if let Some(uuid) = identity.uuid_for_path(path) {
                        if material.texture_uuid.as_deref() != Some(uuid.as_str()) {
                            stamped += 1;
                        }
                        material.texture_uuid = Some(uuid);
                    }
                }
            }
        }
        stamped
    }
}

impl SceneData {
    /// Point every stale asset path at where that asset is *now*, using the recorded identity.
    ///
    /// Run after reading, before instantiating. For each reference that carries a UUID the registry
    /// knows, the registry's path wins — it was built by scanning the live tree, so a disagreement
    /// means the file moved and the scene's path is the stale half.
    ///
    /// What this does **not** repair, and it is worth being exact about it rather than promising
    /// robustness: the `.meta` sidecar is named after its asset file, so a rename or move that
    /// leaves the sidecar behind orphans the identity, and this has nothing to work from (a later
    /// import mints a *new* UUID for the new name). What it does repair is the case that actually
    /// happens — a file or a whole folder MOVED with its sidecar, which is what dragging a folder
    /// or `git mv` does, and which a path reference cannot survive.
    ///
    /// Returns how many references were repointed.
    pub fn repair_asset_paths(&mut self, identity: &dyn AssetIdentity) -> usize {
        repair_entity_assets(&mut self.entities, identity)
    }
}

/// The repair itself, over a plain slice — see [`stamp_entity_assets`] for why it is not a method.
fn repair_entity_assets(entities: &mut [EntityData], identity: &dyn AssetIdentity) -> usize {
    {
        let mut repaired = 0;
        for entity in entities {
            if let Some(uuid) = entity.mesh_uuid.clone() {
                if let Some(current) = identity.path_for_uuid(&uuid) {
                    // For a glTF sub-mesh the repair is a REWRITE, not a replacement: the key
                    // names a mesh inside the file, and overwriting it with the file's path would
                    // turn "the Body mesh in car.glb" into "car.glb", which the loader reads as an
                    // OBJ path and fails to load. The suffix — the sub-asset's own name — is what
                    // has to survive, which is exactly the fileID half of an identity pair.
                    let repointed = entity
                        .mesh_source
                        .as_deref()
                        .and_then(|source| {
                            gizmo_core::component::MeshSource::gltf_key_with_path(source, &current)
                        })
                        .unwrap_or(current);
                    if entity.mesh_source.as_deref() != Some(repointed.as_str()) {
                        entity.mesh_source = Some(repointed);
                        repaired += 1;
                    }
                }
            }
            if let Some(material) = entity.material_source.as_mut() {
                if let Some(uuid) = material.texture_uuid.clone() {
                    if let Some(current) = identity.path_for_uuid(&uuid) {
                        if material.texture_source.as_deref() != Some(current.as_str()) {
                            material.texture_source = Some(current);
                            repaired += 1;
                        }
                    }
                }
            }
        }
        repaired
    }
}

impl PrefabData {
    /// Record the identity of every asset this prefab references — the same stamp
    /// [`SceneData::stamp_asset_identity`] writes, and for the same reason.
    ///
    /// A prefab is the *reusable* unit: one moved model breaks every instance of it in every
    /// scene, which is the case identity exists for, and it was the one case that did not get it.
    pub fn stamp_asset_identity(&mut self, identity: &dyn AssetIdentity) -> usize {
        stamp_entity_assets(&mut self.entities, identity)
    }

    /// Point every stale asset path at where that asset is *now* — see
    /// [`SceneData::repair_asset_paths`] for exactly what is and is not repairable.
    pub fn repair_asset_paths(&mut self, identity: &dyn AssetIdentity) -> usize {
        repair_entity_assets(&mut self.entities, identity)
    }
}

impl SceneData {
    /// Parse a scene out of a RON **string** — the in-memory counterpart of
    /// [`load_into`](Self::load_into), for a level that is embedded in the binary, fetched
    /// over the network or hand-written in a test rather than read off disk.
    ///
    /// Pair it with [`instantiate_entities`](Self::instantiate_entities) to spawn the result;
    /// that is the whole "declarative level, no `load_level()`" workflow, minus the file.
    ///
    /// Like `load_into` — and unlike a bare parse — this runs [`migrate`](Self::migrate), so a
    /// string written by a newer engine is rejected instead of silently losing the fields this
    /// build cannot see, and a pre-versioning string is brought up to
    /// [`CURRENT_SCENE_VERSION`]. Nothing is spawned and no `World` is touched.
    ///
    /// # Errors
    /// [`SceneError::Parse`] if the string is not valid scene RON, and
    /// [`SceneError::UnsupportedVersion`] if it declares a newer format version.
    ///
    /// ```
    /// use gizmo_scene::SceneData;
    ///
    /// let scene = SceneData::from_ron_str("(version: 1, entities: [])")?;
    /// assert_eq!(scene.entities.len(), 0);
    ///
    /// // A scene from a newer engine is refused rather than silently truncated.
    /// assert!(SceneData::from_ron_str("(version: 99, entities: [])").is_err());
    /// # Ok::<(), gizmo_scene::SceneError>(())
    /// ```
    pub fn from_ron_str(ron_str: &str) -> Result<Self, SceneError> {
        let mut scene: SceneData = ron::from_str(ron_str)?;
        // No path to name — `migrate`'s `source` is only ever used for the error message and
        // the log line, so say plainly where this one came from.
        scene.migrate("<RON string>")?;
        Ok(scene)
    }

    /// Encode this scene as a RON string — what [`save`](Self::save) writes, without the file.
    ///
    /// The same pretty-printed formatting a saved `.scene` file gets, so a string produced
    /// here can be written out later and loaded by [`load_into`](Self::load_into) unchanged.
    ///
    /// Note it encodes `self` verbatim: [`version`](Self::version) is whatever the value in
    /// this struct is, not necessarily [`CURRENT_SCENE_VERSION`]. `save` builds a fresh
    /// [`SceneData`] and always stamps the current version; a `SceneData` you assembled by
    /// hand is your own business.
    ///
    /// # Errors
    /// [`SceneError::Serialize`] if RON encoding fails — in practice a component whose
    /// `Serialize` impl fails.
    pub fn to_ron_string(&self) -> Result<String, SceneError> {
        Ok(ron::ser::to_string_pretty(
            self,
            ron::ser::PrettyConfig::default(),
        )?)
    }

    /// Bring a freshly parsed scene up to [`CURRENT_SCENE_VERSION`].
    ///
    /// Returns an error for a file from a *newer* engine: the fields this build does not
    /// know about are already lost by the time parsing succeeded, so loading it would
    /// silently discard the user's data. Failing loudly is the kinder outcome.
    pub fn migrate(&mut self, source: &str) -> Result<(), SceneError> {
        if self.version > CURRENT_SCENE_VERSION {
            return Err(SceneError::UnsupportedVersion {
                path: source.to_string(),
                found: self.version,
                supported: CURRENT_SCENE_VERSION,
            });
        }
        if self.version < CURRENT_SCENE_VERSION {
            tracing::info!(
                path = %source,
                from = self.version,
                to = CURRENT_SCENE_VERSION,
                "[Scene] eski sürüm sahne dosyası geçirildi (migrate)",
            );
            // 0 → 1 is a pure field addition: `version` itself. Nothing to rewrite.
            // 1 → 2: a camera's aim moved from its yaw/pitch fields into its rotation.
            if self.version < 2 {
                migrate_camera_aim(&mut self.entities);
            }
            self.version = CURRENT_SCENE_VERSION;
        }
        Ok(())
    }
}

impl PrefabData {
    /// [`SceneData::migrate`] for a prefab: the same numbering and the same transforms, and the
    /// same refusal of a file from a newer engine. Prefab loading did not migrate at all until
    /// 2026-11-15 — harmless while every bump was a field addition, and wrong the first time one
    /// was not (a camera prefab would have lost its aim).
    ///
    /// # Errors
    /// [`SceneError::UnsupportedVersion`] for a prefab newer than this build.
    pub fn migrate(&mut self, source: &str) -> Result<(), SceneError> {
        if self.version > CURRENT_SCENE_VERSION {
            return Err(SceneError::UnsupportedVersion {
                path: source.to_string(),
                found: self.version,
                supported: CURRENT_SCENE_VERSION,
            });
        }
        if self.version < 2 {
            migrate_camera_aim(&mut self.entities);
        }
        self.version = CURRENT_SCENE_VERSION;
        Ok(())
    }
}

/// Version 1 → 2: the aim of every saved camera moves from the `yaw`/`pitch` fields its `Camera`
/// carried into its `Transform`'s rotation, which is where a camera's aim has lived since
/// 2026-11-15 (`gizmo_renderer::Camera`). Before, the rotation was ignored, so it is replaced, not
/// composed with.
///
/// The old aim was in **world** space whatever the hierarchy; the rotation is local, so a camera
/// under a parent gets `parent_world⁻¹ · aim` — it looks where it looked. The rotation is
/// `Camera::rotation_from(yaw, pitch)`, written out here because this crate does not depend on the
/// renderer (`R_y(−yaw − π/2) · R_x(pitch)`; a test in the facade holds the two equal). The
/// `yaw`/`pitch` left in the camera's own text are ignored on load and gone at the next save.
pub fn migrate_camera_aim(entities: &mut [EntityData]) {
    use gizmo_math::Quat;
    use gizmo_physics_core::components::Transform;
    let transform_of = |e: &EntityData| -> Option<Transform> {
        ron::from_str(e.components.get("Transform")?).ok()
    };
    let by_id: HashMap<u32, usize> = entities
        .iter()
        .enumerate()
        .map(|(i, e)| (e.original_id, i))
        .collect();
    let world_rotation = |mut index: Option<usize>| -> Quat {
        let mut rotation = Quat::IDENTITY;
        for _ in 0..1024 {
            let Some(i) = index else { break };
            if let Some(t) = transform_of(&entities[i]) {
                rotation = t.rotation * rotation;
            }
            index = entities[i].parent_id.and_then(|p| by_id.get(&p).copied());
        }
        rotation
    };
    let mut aims = Vec::new();
    for (i, e) in entities.iter().enumerate() {
        let Some(camera) = e.components.get("Camera") else {
            continue;
        };
        let Ok(ron::Value::Map(fields)) = ron::from_str::<ron::Value>(camera) else {
            continue;
        };
        let angle = |name: &str| match fields.get(&ron::Value::String(name.to_string())) {
            Some(ron::Value::Number(n)) => Some(n.into_f64() as f32),
            _ => None,
        };
        let (Some(yaw), Some(pitch)) = (angle("yaw"), angle("pitch")) else {
            continue;
        };
        let pitch = pitch.clamp(
            -std::f32::consts::FRAC_PI_2 + 0.001,
            std::f32::consts::FRAC_PI_2 - 0.001,
        );
        let aim = Quat::from_rotation_y(-yaw - std::f32::consts::FRAC_PI_2)
            * Quat::from_rotation_x(pitch);
        let parent = e.parent_id.and_then(|p| by_id.get(&p).copied());
        aims.push((i, (world_rotation(parent).inverse() * aim).normalize()));
    }
    for (i, rotation) in aims {
        let mut t = transform_of(&entities[i]).unwrap_or_default();
        t.rotation = rotation;
        match ron::to_string(&t) {
            Ok(text) => {
                entities[i].components.insert("Transform".to_string(), text);
            }
            Err(e) => tracing::warn!(error = %e, "[Scene] kameranın dönüşü yazılamadı"),
        }
    }
}

/// What a reference to an entity outside the saved set becomes — see
/// `gizmo_core::entity::references`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outside {
    /// Nothing: the data goes to another world (a file, the editor's ▶, a prefab asset), where
    /// that entity is not, so the reference reads as `Entity::INVALID`.
    Nothing,
    /// The same entity: the data is copied within this world, where it still is.
    SameWorld,
}

/// Prefab data — like [`SceneData`] but anchored to a root entity.
#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[non_exhaustive]
pub struct PrefabData {
    /// Format version — see [`CURRENT_SCENE_VERSION`]. Shares the scene numbering.
    #[serde(default)]
    pub version: u32,
    /// The subtree's root, expressed as its save-time id — an [`EntityData::original_id`]
    /// inside this same file, never a live world id.
    ///
    /// [`SceneData::load_prefab`] looks it up in the load's id map to return the freshly
    /// spawned root, which is the handle the caller then moves or reparents. So that lookup
    /// can always succeed, [`SceneData::save_prefab`] re-adds a record for the root whenever
    /// the skip-filter dropped it. It also clears the root's `parent_id`, so a prefab is
    /// self-contained and instantiable under any host entity.
    pub root_id: u32,
    /// The root plus its transitive [`Children`], collected breadth-first from
    /// [`root_id`](Self::root_id) — a prefab is one subtree, not a whole scene.
    ///
    /// The walk carries a visited set: without it a `Children` cycle grew the work list
    /// without bound, and a child shared by two parents on a diamond hierarchy was emitted
    /// twice under the same `original_id`, which leaks a duplicate entity on reload.
    pub entities: Vec<EntityData>,
    /// Only the joints with *both* endpoints inside this subtree.
    ///
    /// A joint anchoring the prefab to a body outside it is intentionally dropped: the file has
    /// no way to name that outside body once the prefab is instantiated into a different world.
    ///
    /// `serde(default)`, like [`SceneData::joints`], so pre-joints prefabs still parse.
    #[serde(default)]
    pub joints: Vec<gizmo_physics_rigid::joints::Joint>,
}

/// Serializable data for a single entity.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct EntityData {
    /// The entity's id at save time, used as a key *within this file only*.
    ///
    /// Load spawns brand-new entities and builds an `original_id → new id` map;
    /// [`parent_id`](Self::parent_id), [`PrefabData::root_id`] and every joint endpoint are
    /// resolved through it. The value is never reinstated as a live world id, which is what
    /// lets two scenes be loaded into one world without collisions.
    ///
    /// It must be unique within a file. Two records sharing one `original_id` collide in that
    /// map and one of the spawned entities is stranded — the reason `save_prefab`'s subtree
    /// walk de-duplicates.
    pub original_id: u32,
    /// The entity's [`EntityName`], or `None` for an unnamed entity.
    ///
    /// A name is a label, not an identity: nothing enforces uniqueness, and
    /// [`SceneData::find_entity_by_name`] just returns the first match.
    ///
    /// Two name shapes are reserved and never written to disk — anything starting with
    /// `"Editor "`, and `"Highlight Box"`. Those are the studio's transient scaffolding
    /// (camera, gizmos, selection outline) and are filtered out at save.
    pub name: Option<String>,
    /// Asset key for the [`MeshSource`] component, stored verbatim — nothing validates it here.
    ///
    /// It is resolved much later and elsewhere, by `gizmo-renderer`'s asset-loading system:
    /// built-in primitives (`"standard_cube"`, `"inverted_cube"`, `"plane"`, `"sphere"`,
    /// `"sprite_quad"`), a `"gltf_mesh_<file>.glb…"` key into the glTF cache, an `"obj:<path>"`
    /// prefix, or otherwise a bare path loaded as OBJ. There is no rejection step: a key that
    /// matches none of the special forms is simply handed to the OBJ loader as a path, so a
    /// bad key surfaces at GPU upload time — an `error!` line plus an empty mesh — rather than
    /// at scene load, and in a headless build it stays inert data.
    ///
    /// An entity handed a GPU `Mesh` directly is given a `MeshSource` by the renderer's
    /// `mesh_sync` whenever the mesh's own name is a key that builds it again: a primitive with its
    /// parameters (`sphere_0.5_20_20`, what the spawner helpers and `create_sphere` name it), a glTF
    /// sub-mesh, an OBJ file (since 2026-11-13). A mesh made from points in code — an extrusion, a
    /// `MeshData` — has no such key and saves with `mesh_source: None`: the game makes it again.
    pub mesh_source: Option<String>,
    /// Stable identity of the asset [`mesh_source`](Self::mesh_source) names, when one is known —
    /// the UUID from its `.meta` sidecar, as a string.
    ///
    /// **The path is authoritative; this is the fallback.** A scene stays readable and
    /// hand-editable because it still names its mesh by path, and identity only speaks up when the
    /// path has gone stale: `SceneData::repair_asset_paths` replaces the path when the registry
    /// reports a *different* current location for the same UUID. So a texture or mesh that MOVED
    /// (carrying its sidecar, which is what dragging a folder or `git mv` does) keeps working, and
    /// nothing changes for a scene whose assets sat still.
    ///
    /// A `String` rather than a `Uuid`: the type would put the `uuid` crate on a Stage A public
    /// surface for no gain here — this layer never does arithmetic on it, it only carries it to a
    /// resolver (docs/ENGINE.md §4).
    ///
    /// `serde(default)`: every scene written before 2026-08-17 loads unchanged, with `None`.
    #[serde(default)]
    pub mesh_uuid: Option<String>,
    /// The entity's [`MaterialSource`], inlined rather than referenced by name so that a scene
    /// file is self-contained — colours and roughness survive without an external material
    /// library alongside it.
    ///
    /// `None` means the load attaches no `MaterialSource`, so the renderer never builds the
    /// GPU `Material` (and its companion `MeshRenderer`) for this entity. The same asymmetry as
    /// [`mesh_source`](Self::mesh_source) applies: a material created directly as a GPU
    /// `Material` has no `MaterialSource` to save.
    pub material_source: Option<MaterialData>,
    /// Save-time id of this entity's parent — an [`original_id`](Self::original_id) inside the
    /// same file, never a live world id. `serde(default)`; omitted or `None` means a root.
    ///
    /// This is the *only* hierarchy edge on disk. [`Children`] is deliberately not serialized;
    /// load rebuilds every `Children` list from these edges, so the two directions cannot drift
    /// apart in a saved file.
    ///
    /// When the id names an entity absent from this batch — a child of an editor-only parent
    /// that the save filtered out, say — load falls back to the `root_parent` argument of
    /// [`SceneData::instantiate_entities`] rather than leaving a dangling parent id. With no
    /// `root_parent` the entity becomes a root.
    #[serde(default)]
    pub parent_id: Option<u32>,
    /// Registered component name → that component's value as a RON string, e.g.
    /// `"Transform" → "(position:(0.0,-0.5,0.0),rotation:(…),scale:(…))"`.
    ///
    /// A `BTreeMap` on purpose: sorted iteration makes the emitted file stable, so re-saving an
    /// unchanged scene produces no spurious diff. `serde(default)` lets a hand-written entity
    /// omit the field entirely.
    ///
    /// The values are opaque to this module — produced and consumed by the crate's serde
    /// bridge, which routes through `bevy_reflect` under the `reflect` feature and plain
    /// `serde` otherwise, with both encodings landing in this same map.
    ///
    /// Keys are matched against the [`SceneRegistry`](crate::SceneRegistry) handed to load. A
    /// name the registry does not know is skipped and the entity loads without it — the common
    /// case being scripting's `Script`, which `gizmo-scene` deliberately does not register.
    /// Renaming a registration is consequently a breaking change to every scene ever saved.
    #[serde(default)]
    pub components: std::collections::BTreeMap<String, String>,
}

/// Serializable material data.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct MaterialData {
    /// Base colour tint as linear RGBA `[r, g, b, a]`, nominally `0.0..=1.0` — nothing on this
    /// path clamps it.
    ///
    /// It is a *tint*, not a replacement: the shader multiplies it component-wise with the
    /// sampled [`texture_source`](Self::texture_source), so `[1, 1, 1, 1]` means "texture as
    /// authored" and an untextured material gets the default white texture and shows this
    /// colour directly.
    ///
    /// The alpha channel is the only transparency information a scene file carries —
    /// `MaterialData` has no explicit transparent flag, and the renderer's asset loader leaves
    /// the GPU `Material`'s `is_transparent` at its `false` default. Whether `a < 1.0` actually
    /// renders as transparent therefore depends on the renderer inferring it from alpha, which
    /// the facade's batcher does (below `0.99`) and the studio's does not.
    pub albedo: [f32; 4],
    /// PBR roughness, `0.0` mirror-smooth to `1.0` fully diffuse.
    ///
    /// Copied straight into the GPU `Material` with **no clamping** on this path — unlike the
    /// `Material::with_pbr` builder, which does clamp. A scene file can therefore carry an
    /// out-of-range value into the shader. Ignored whenever [`unlit`](Self::unlit) selects a
    /// non-PBR material type.
    pub roughness: f32,
    /// PBR metalness, `0.0` dielectric to `1.0` metal; values in between are physically
    /// meaningless and normally only appear at texture-blend boundaries.
    ///
    /// Same caveats as [`roughness`](Self::roughness): unclamped here, and unused once
    /// [`unlit`](Self::unlit) picks a non-PBR type.
    pub metallic: f32,
    /// Shading-path selector — despite the name and the `f32` type, **not** a boolean and not a
    /// blend factor. The renderer's asset loader reads it with thresholds:
    ///
    /// | value | resulting `MaterialType` |
    /// |---|---|
    /// | `> 1.5` (i.e. `2.0`) | `Skybox` |
    /// | `> 0.5` (i.e. `1.0`) | `Unlit` |
    /// | otherwise (`0.0`) | `Pbr` |
    ///
    /// The three magic numbers are the same encoding the per-instance GPU field uses, which is
    /// why this is a float rather than an enum.
    ///
    /// `MaterialType::BakedLit`, `Backdrop`, `Water` and `Grid` have **no representation here**, and
    /// nothing derives a `MaterialSource` back from a GPU `Material`, so a material given one
    /// of those types in code leaves no trace in a scene file. Anything relying on them must
    /// be rebuilt by code after the scene loads.
    pub unlit: f32,
    /// Path to the albedo texture, resolved by the renderer's `AssetManager`, or `None` for an
    /// untextured material.
    ///
    /// `None` binds a built-in 1×1 white texture, so [`albedo`](Self::albedo) passes through
    /// unmodified. A path that fails to load falls back to that same white texture and logs a
    /// warning — a missing texture degrades the look but never fails the scene load.
    pub texture_source: Option<String>,
    /// Stable identity of the texture [`texture_source`](Self::texture_source) names — the same
    /// path-authoritative, identity-as-fallback rule as [`EntityData::mesh_uuid`], for the same
    /// reasons.
    #[serde(default)]
    pub texture_uuid: Option<String>,
}

impl SceneData {
    /// Write every alive entity in `world`, plus the physics joints, to `file_path`.
    ///
    /// The on-disk encoding is **RON**. Missing parent directories are created; a failure to
    /// create them is only logged, because the write immediately afterwards reports the real
    /// error with more context.
    ///
    /// `registry` decides which dynamic components are captured at all. A component type it
    /// does not know is not an error — it is simply absent from the file. Pass the same
    /// registry the matching load will use, or the round trip quietly loses state.
    ///
    /// Joints are read from the [`PhysicsWorld`](gizmo_physics_rigid::world::PhysicsWorld)
    /// resource; a world without that resource saves none. Editor scaffolding and empty
    /// entities are filtered out — see [`serialize_entities`](Self::serialize_entities) for
    /// exactly what is dropped.
    ///
    /// # Errors
    /// [`SceneError::Serialize`] if RON encoding fails, [`SceneError::Io`] if the file cannot
    /// be written.
    #[tracing::instrument(skip_all, name = "scene_save", fields(path = %file_path))]
    /// [`save`](Self::save), and additionally record each asset's identity so a later load can
    /// find an asset that has **moved** (see [`SceneData::stamp_asset_identity`]).
    ///
    /// Paths are written exactly as before; this only adds the fallback. `save` is this function
    /// with [`NoAssetIdentity`], so there is one code path rather than two that can drift.
    pub fn save_with_identity(
        world: &World,
        file_path: &str,
        registry: &gizmo_core::registry::ComponentRegistry,
        identity: &dyn AssetIdentity,
    ) -> Result<(), SceneError> {
        if let Some(parent) = std::path::Path::new(file_path).parent() {
            // Non-fatal here: `fs::write` below surfaces the real failure if the directory
            // is genuinely unusable. Log it so that later write error has a root cause.
            if let Err(e) = fs::create_dir_all(parent) {
                tracing::warn!(
                    dir = %parent.display(),
                    error = %e,
                    "[Scene] sahne dizini oluşturulamadı (kayıt yine de denenecek)",
                );
            }
        }
        let entities_data = Self::serialize_entities(
            world,
            world.iter_alive_entities().into_iter().collect(),
            registry,
        );

        let mut joints = Vec::new();
        if let Ok(physics_world) =
            world.try_get_resource::<gizmo_physics_rigid::world::PhysicsWorld>()
        {
            joints = physics_world.joints.clone();
        }

        let mut scene = SceneData {
            version: CURRENT_SCENE_VERSION,
            entities: entities_data,
            joints,
        };
        let stamped = scene.stamp_asset_identity(identity);
        if stamped > 0 {
            tracing::debug!(stamped, "[Scene] varlık kimlikleri sahneye işlendi");
        }

        let string_data = ron::ser::to_string_pretty(&scene, ron::ser::PrettyConfig::default())
            .map_err(|e| {
                tracing::error!(
                    error = %e,
                    entity_count = scene.entities.len(),
                    "[Scene] sahne RON serileştirmesi başarısız",
                );
                e
            })?;
        let byte_len = string_data.len();

        fs::write(file_path, string_data).map_err(|e| {
            tracing::error!(
                path = %file_path,
                error = %e,
                bytes = byte_len,
                "[Scene] sahne dosyaya yazılamadı",
            );
            e
        })?;

        tracing::info!(
            path = %file_path,
            entity_count = scene.entities.len(),
            joint_count = scene.joints.len(),
            bytes = byte_len,
            "[Scene] Sahne kaydedildi",
        );
        Ok(())
    }

    /// Turn a chosen set of entity ids into their on-disk records, without touching the
    /// filesystem.
    ///
    /// The caller picks the set and its order: [`save`](Self::save) passes every alive entity,
    /// [`save_prefab`](Self::save_prefab) passes one `Children` subtree. Output follows the
    /// order of `entity_ids`, minus whatever is skipped, so the result is as deterministic as
    /// the input.
    ///
    /// Three things are dropped here, each deliberately:
    ///
    /// - the studio's scaffolding — any entity named `"Editor …"` or `"Highlight Box"`;
    /// - entities that would serialize to nothing (no name, mesh, material, parent or
    ///   registered component), so an empty scene does not accumulate blank records;
    /// - components `registry` does not know — skipped with no counter and no log line — and
    ///   components whose serializer fails, which *are* real data loss and so are counted and
    ///   reported in a single `warn!` at the end.
    ///
    /// A bare group/pivot node — one holding *only* a non-empty [`Children`] list — is the
    /// exception to the second rule and is always kept: its children point back at it through
    /// `parent_id`, and dropping it left them referencing a missing id, detaching the subtree.
    ///
    /// Dynamic components are looked up with the entity's **real generation**. A fixed
    /// `Entity::new(id, 0)` used to fail the liveness check for any entity sitting in a recycled
    /// id slot (despawn → spawn), silently dropping its `Transform`/`RigidBody`/`Collider`
    /// while name, mesh, material and parent — read by raw id — survived. That partial,
    /// near-invisible corruption is what the recycled-id regression test guards.
    #[tracing::instrument(skip_all, name = "serialize_entities")]
    pub fn serialize_entities(
        world: &World,
        entity_ids: Vec<Entity>,
        registry: &gizmo_core::registry::ComponentRegistry,
    ) -> Vec<EntityData> {
        Self::serialize_entities_in(world, entity_ids, registry, Outside::Nothing)
    }

    /// [`serialize_entities`](Self::serialize_entities), with what a reference to an entity
    /// outside `entity_ids` is written as.
    fn serialize_entities_in(
        world: &World,
        entity_ids: Vec<Entity>,
        registry: &gizmo_core::registry::ComponentRegistry,
        outside: Outside,
    ) -> Vec<EntityData> {
        let mut entities_data = Vec::new();
        // Aggregated over all entities: how many dynamic components were written vs. dropped
        // (a drop is silent data loss; `serde_bridge` logs the per-component reason).
        let mut component_count = 0usize;
        let mut dropped_components = 0usize;
        let names = world.query::<&EntityName>();
        let meshes = world.query::<&MeshSource>();
        let materials = world.query::<&MaterialSource>();
        let parents = world.query::<&Parent>();
        let children_store = world.query::<&Children>();
        let editor_only_markers = world.query::<&gizmo_core::component::EditorOnly>();
        let deleted = world.query::<&gizmo_core::component::IsDeleted>();
        // A component's `Entity` fields are references: one to an entity being saved is written,
        // one to anything else — not saved, or a stale handle — as `Entity::INVALID`; for a copy
        // into this same world, one to any live entity is kept (see `Outside`).
        let _references = match outside {
            Outside::Nothing => gizmo_core::entity::references::saving(
                entity_ids.iter().filter_map(|e| world.live(*e)),
            ),
            Outside::SameWorld => {
                gizmo_core::entity::references::saving(world.iter_alive_entities())
            }
        };

        for &id in &entity_ids {
            let name = names.get(id).map(|n| n.0.clone());

            // Gizmo Studio'nun içsel araçlarını kaydetme — karar `gizmo_core`'da, tek yerde.
            if gizmo_core::component::is_editor_only(
                editor_only_markers.get(id).is_some(),
                name.as_deref(),
            ) {
                continue;
            }
            // A soft-deleted entity is gone from the scene: the editor marks a delete and sweeps
            // it a few seconds later, and a save in between wrote it — and, the marker not being
            // scene data, it came back undeleted.
            if deleted.get(id).is_some() {
                continue;
            }

            let mesh_source = meshes.get(id).map(|m| m.0.clone());
            let material_source = materials.get(id).map(|m| MaterialData {
                albedo: m.albedo,
                roughness: m.roughness,
                metallic: m.metallic,
                unlit: m.unlit,
                texture_source: m.texture_source.clone(),
                // Filled by `stamp_asset_identity`, which the caller runs with a resolver: this
                // layer cannot look up an asset's identity, because that registry lives in the
                // renderer, a layer above.
                texture_uuid: None,
            });
            let parent_id = parents
                .get(id)
                .filter(|p| world.is_alive(p.0))
                .map(|p| p.0.id());

            let mut dynamic_components = std::collections::BTreeMap::new();

            // Entity'nin GERÇEK generation'ı ile lookup yap. Sabit `Entity::new(id, 0)`,
            // id slotu yeniden kullanılmış (despawn→spawn, generation ≥ 1) entity'lerde
            // `entity_component_types`'ın `is_alive` generation kontrolünü geçemez →
            // dinamik bileşenler (Transform, RigidBody, Collider…) diske kaydedilirken
            // sessizce kaybolurdu. Name/Mesh/Material/Parent raw-id ile okunduğu için
            // etkilenmez.
            if let Some(entity) = world.live(id) {
                let types = world.entity_component_types(entity);
                for key in types {
                    // A component defined at runtime has no Rust type, so no registration to serialise
                    // it with: it is not saved, and the warning below counts it.
                    let Some(type_id) = key.type_id() else {
                        dropped_components += 1;
                        continue;
                    };
                    if let Some(reg) = registry.get_registration(type_id) {
                        if let Some(ptr) = world.get_component_ptr(entity, type_id) {
                            match crate::serde_bridge::serialize_component(
                                registry, reg, type_id, ptr,
                            ) {
                                Some(string_repr) => {
                                    component_count += 1;
                                    dynamic_components.insert(reg.name.clone(), string_repr);
                                }
                                // serde_bridge already logged the concrete reason.
                                None => dropped_components += 1,
                            }
                        }
                    }
                }
            }

            // Keep a "bare" node that only carries a non-empty `Children` list: it is
            // a structural group/pivot whose presence keeps its subtree attached on
            // reload (children resolve their `parent_id` back to it). Dropping it left
            // the children pointing at a missing id → detached subtree.
            let is_group_node = children_store.get(id).is_some_and(|c| !c.0.is_empty());

            if name.is_some()
                || mesh_source.is_some()
                || material_source.is_some()
                || parent_id.is_some()
                || !dynamic_components.is_empty()
                || is_group_node
            {
                entities_data.push(EntityData {
                    original_id: id.id(),
                    name,
                    mesh_source,
                    mesh_uuid: None,
                    material_source,
                    parent_id,
                    components: dynamic_components,
                });
            }
        }

        // Operation detail (counts), not a lifecycle event: the outer `save`/`save_prefab`
        // emit the single info! line. Warn only when a component was actually dropped.
        if dropped_components > 0 {
            tracing::warn!(
                dropped_components,
                serialized = entities_data.len(),
                "[Scene] bazı bileşenler serialize edilemedi ve kaydedilmedi (veri kaybı)",
            );
        }
        tracing::debug!(
            checked = entity_ids.len(),
            serialized = entities_data.len(),
            component_count,
            dropped_components,
            "[Scene] serialize_entities tamamlandı",
        );
        entities_data
    }

    /// Was this file written before components became strings?
    ///
    /// Today a component is one RON string per name (`"Transform": "(position:(0,0,0),…)"`).
    /// Older files wrote a nested map keyed by field name, with enums internally tagged
    /// (`"shape": {"type": "Aabb", …}`) — reflection's shape, not serde's. RON itself parses
    /// both happily; it is only the typed deserialize that fails, and it fails pointing at a
    /// column. So the file is re-read as a plain value and the question is asked directly:
    /// **is any component's payload a map instead of a string?**
    ///
    /// A cheap second parse, on a path that has already failed and is about to return an error.
    fn uses_legacy_component_encoding(src: &str) -> bool {
        fn field<'a>(map: &'a ron::Map, name: &str) -> Option<&'a ron::Value> {
            map.iter()
                .find(|(k, _)| matches!(k, ron::Value::String(s) if s == name))
                .map(|(_, v)| v)
        }

        let Ok(ron::Value::Map(root)) = ron::from_str::<ron::Value>(src) else {
            return false;
        };
        let Some(ron::Value::Seq(entities)) = field(&root, "entities") else {
            return false;
        };
        entities.iter().any(|entity| {
            let ron::Value::Map(entity) = entity else {
                return false;
            };
            match field(entity, "components") {
                Some(ron::Value::Map(components)) => components
                    .iter()
                    .any(|(_, payload)| matches!(payload, ron::Value::Map(_))),
                _ => false,
            }
        })
    }

    /// Read a RON scene file and spawn its contents into `world`.
    ///
    /// **Additive** — it never clears `world` first and never reuses the ids stored in the
    /// file. Every entity is freshly spawned and every reference (`parent_id`, joint endpoints)
    /// is rewritten through the resulting id map, which is what makes loading two scenes into
    /// one world safe. A caller wanting "replace the scene" (the editor's Open) despawns the
    /// old entities itself beforehand.
    ///
    /// Joints are appended to the [`PhysicsWorld`](gizmo_physics_rigid::world::PhysicsWorld)
    /// resource, not swapped in. Without that resource they are dropped silently; individual
    /// joints whose two bodies are not both in the file are dropped with a warning, since on a
    /// full scene load that means the file is truncated.
    ///
    /// A component only comes back if `registry` knows its name. Unknown names are collected
    /// and warned about once; a component whose deserializer fails is skipped per entity.
    /// Neither aborts the load — a partially readable scene is preferred to none.
    ///
    /// # Errors
    /// [`SceneError::Io`] if the file cannot be read, [`SceneError::Parse`] if it is not valid
    /// RON, [`SceneError::UnsupportedVersion`] if it was written by a newer engine (see
    /// [`migrate`](Self::migrate)), and [`SceneError::LegacyComponentEncoding`] if it was
    /// written by an older one — that case fails at the parser, before `migrate` can see a
    /// version, so it is detected here.
    #[tracing::instrument(skip_all, name = "scene_load", fields(path = %file_path))]
    /// [`load_into`](Self::load_into), and additionally repoint any asset reference whose path has
    /// gone stale at where that asset is now (see [`SceneData::repair_asset_paths`]).
    ///
    /// `load_into` is this function with [`NoAssetIdentity`].
    pub fn load_into_with_identity(
        file_path: &str,
        world: &mut World,
        registry: &gizmo_core::registry::ComponentRegistry,
        identity: &dyn AssetIdentity,
    ) -> Result<(), SceneError> {
        // (through the virtual file system: a scene in the pack a browser or an APK mounted
        // loads as one on disk does — it read the disk alone until 2026-12-20)
        let string_data = gizmo_core::vfs::read_to_string(file_path).map_err(|e| {
            // `InvalidData` here means the bytes are not UTF-8, which for a text format is not
            // an I/O problem at all — it is a file written by something else. Say which, or the
            // caller shows "I/O error" for a file that is sitting right there and readable.
            if e.kind() == std::io::ErrorKind::InvalidData {
                tracing::error!(
                    path = %file_path,
                    "[Scene] dosya metin değil — sahne/prefab biçimi RON metnidir; bu dosya \
                     başka bir (muhtemelen ikili, eski) biçimde yazılmış",
                );
            } else if e.kind() == std::io::ErrorKind::NotFound {
                // Often a question and not a fault: a game with no save yet asks for one. The caller
                // has the answer, and a self-test that asked did not fail (`run_self_test`).
                tracing::warn!(path = %file_path, "[Scene] sahne dosyası yok");
            } else {
                tracing::error!(path = %file_path, error = %e, "[Scene] sahne dosyası okunamadı");
            }
            e
        })?;

        let mut scene: SceneData = match ron::from_str(&string_data) {
            Ok(scene) => scene,
            Err(e) => {
                // A file from before components were stored as strings fails here, at the
                // parser, *before* `migrate` can read its version — so the version machinery
                // cannot report it and the raw message is a column number. Name it instead.
                if Self::uses_legacy_component_encoding(&string_data) {
                    tracing::error!(
                        path = %file_path,
                        "[Scene] eski (reflection) bileşen biçimi — bu yapı okuyamıyor",
                    );
                    return Err(SceneError::LegacyComponentEncoding {
                        path: file_path.to_string(),
                    });
                }
                tracing::error!(
                    path = %file_path,
                    error = %e,
                    bytes = string_data.len(),
                    "[Scene] sahne RON ayrıştırma (parse) hatası",
                );
                return Err(e.into());
            }
        };

        scene.migrate(file_path)?;

        // Before instantiation, because the ECS components carry only the path: once
        // `MaterialSource`/`MeshSource` exist there is no identity left to repair from.
        let repaired = scene.repair_asset_paths(identity);
        if repaired > 0 {
            tracing::info!(
                repaired,
                path = %file_path,
                "[Scene] taşınmış varlıklar kimlikten yeniden bulundu",
            );
        }

        let entities = scene.entities;
        let entity_count = entities.len();
        tracing::debug!(
            entity_count,
            joint_count = scene.joints.len(),
            "[Scene] sahne dosyası ayrıştırıldı",
        );

        let id_map = Self::instantiate_entities(entities, None, world, registry);

        let joints_added = Self::add_joints(scene.joints, &id_map, world);

        tracing::info!(
            path = %file_path,
            entity_count,
            joints_added,
            "[Scene] Sahne yüklendi",
        );
        Ok(())
    }

    /// Push `joints` into the world's `PhysicsWorld`, their endpoints moved from saved ids to
    /// the new ones through `id_map`. Returns how many were added; one whose bodies are not both
    /// in the map is dropped with a warning, and without a `PhysicsWorld` all of them are.
    fn add_joints(
        joints: Vec<gizmo_physics_rigid::joints::Joint>,
        id_map: &HashMap<u32, Entity>,
        world: &mut World,
    ) -> usize {
        let mut joints_added = 0usize;
        let mut joints_skipped = 0usize;
        if let Ok(mut physics_world) =
            world.try_get_resource_mut::<gizmo_physics_rigid::world::PhysicsWorld>()
        {
            for mut joint in joints {
                if let (Some(&new_a), Some(&new_b)) = (
                    id_map.get(&joint.entity_a.id()),
                    id_map.get(&joint.entity_b.id()),
                ) {
                    joint.entity_a = gizmo_physics_rigid::BodyHandle::from_id(new_a.id());
                    joint.entity_b = gizmo_physics_rigid::BodyHandle::from_id(new_b.id());
                    physics_world.joints.push(joint);
                    joints_added += 1;
                } else {
                    // A joint whose bodies weren't in the saved set is silently lost. On a
                    // full scene load every body should be present, so this signals a
                    // truncated/inconsistent scene rather than an expected optional case.
                    joints_skipped += 1;
                }
            }
        }
        if joints_skipped > 0 {
            tracing::warn!(
                joints_skipped,
                joints_added,
                "[Scene] bazı joint'lerin gövde handle'ları çözülemedi — atlandı (sahne eksik gövde içeriyor)",
            );
        }
        joints_added
    }

    /// A scene of **some** of the world: `entity_ids` (filtered as
    /// [`serialize_entities`](Self::serialize_entities) filters), plus the physics joints whose
    /// two bodies are both among them — what a game saves when its level is part of the world,
    /// not the camera and the HUD along with it. [`to_ron_string`](Self::to_ron_string) turns it
    /// into text, [`instantiate`](Self::instantiate) spawns it back.
    ///
    /// `SceneData` is `#[non_exhaustive]`, so a game could not write the struct itself: building
    /// one meant a `default()` with its fields assigned one by one, and the joints left out
    /// (`atolye` found it).
    pub fn of_entities(
        world: &World,
        entity_ids: Vec<Entity>,
        registry: &gizmo_core::registry::ComponentRegistry,
    ) -> Self {
        let wanted: std::collections::HashSet<u32> = entity_ids.iter().map(|e| e.id()).collect();
        let joints = world
            .try_get_resource::<gizmo_physics_rigid::world::PhysicsWorld>()
            .map(|pw| {
                pw.joints
                    .iter()
                    .filter(|j| {
                        wanted.contains(&j.entity_a.id()) && wanted.contains(&j.entity_b.id())
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        SceneData {
            version: CURRENT_SCENE_VERSION,
            entities: Self::serialize_entities(world, entity_ids, registry),
            joints,
        }
    }

    /// Spawns this scene into `world` — entities, then the joints between them — and returns
    /// the `saved id → new entity id` map. The in-memory counterpart of
    /// [`load_into`](Self::load_into), for a scene from [`from_ron_str`](Self::from_ron_str) or
    /// [`of_entities`](Self::of_entities). It adds to the world; clearing what was there is the
    /// caller's call.
    pub fn instantiate(
        self,
        world: &mut World,
        registry: &gizmo_core::registry::ComponentRegistry,
    ) -> HashMap<u32, Entity> {
        let id_map = Self::instantiate_entities(self.entities, None, world, registry);
        Self::add_joints(self.joints, &id_map, world);
        id_map
    }

    /// Spawn already-parsed [`EntityData`] into `world`, returning the
    /// `saved id → new entity id` map.
    ///
    /// This is the entry point for a scene held in memory rather than on disk: a hand-written
    /// RON level string parsed with [`from_ron_str`](Self::from_ron_str), a procedurally built
    /// `Vec<EntityData>`, an embedded template. Both [`load_into`](Self::load_into) and
    /// [`load_prefab`](Self::load_prefab) are thin wrappers over it, and the returned map is
    /// what they use afterwards to remap joint endpoints and the prefab root.
    ///
    /// Two passes, on purpose: everything is spawned first, then parented. That is why
    /// `entities` need not be topologically sorted — a child may precede its parent.
    ///
    /// `root_parent` is a fallback parent (typically the host to hang a prefab under), applied
    /// to every entity whose `parent_id` is absent *or* unresolvable within this batch. Passing
    /// `None` loads at the world root. The unresolvable case matters: before it fell back here,
    /// an entity naming a parent that had been filtered out of the save was left with a
    /// dangling id and silently orphaned.
    ///
    /// [`Children`] lists are rebuilt from the `parent_id` edges rather than restored — for a
    /// parent inside this batch the list is written wholesale, and for a pre-existing
    /// `root_parent` the new children are appended to whatever it already had.
    ///
    /// Infallible by design: an unknown component name or a failed deserialize is logged and
    /// the entity is spawned without that component.
    #[tracing::instrument(skip_all, name = "instantiate_entities")]
    pub fn instantiate_entities(
        entities: Vec<EntityData>,
        root_parent: Option<Entity>,
        world: &mut World,
        registry: &gizmo_core::registry::ComponentRegistry,
    ) -> HashMap<u32, Entity> {
        Self::instantiate_entities_in(entities, root_parent, world, registry, Outside::Nothing)
    }

    /// [`instantiate_entities`](Self::instantiate_entities), with what a reference to an entity
    /// outside `entities` is read as.
    fn instantiate_entities_in(
        entities: Vec<EntityData>,
        root_parent: Option<Entity>,
        world: &mut World,
        registry: &gizmo_core::registry::ComponentRegistry,
        outside: Outside,
    ) -> HashMap<u32, Entity> {
        // Who a reference outside the batch can still name: in this same world, every entity
        // alive before the batch is spawned.
        let live_before: Vec<Entity> = match outside {
            Outside::Nothing => Vec::new(),
            Outside::SameWorld => world.iter_alive_entities(),
        };
        let requested = entities.len();
        let mut id_map = HashMap::new();

        for data in &entities {
            let root_ent = world.spawn();
            id_map.insert(data.original_id, root_ent);
        }

        let mut children_map: HashMap<Entity, Vec<Entity>> = HashMap::new();
        // Per-load aggregates for the exit summary.
        let mut components_loaded = 0usize;
        let mut components_failed = 0usize;
        let mut unknown_type_names: std::collections::BTreeSet<String> =
            std::collections::BTreeSet::new();
        // A component's `Entity` fields are read as the entities their saved ids became; an id
        // this batch does not hold reads as `Entity::INVALID` — or, for a copy into this same
        // world, as the live entity it names.
        let mut references_map: HashMap<u32, Entity> =
            live_before.into_iter().map(|e| (e.id(), e)).collect();
        references_map.extend(id_map.iter().map(|(&saved, &new)| (saved, new)));
        let references = gizmo_core::entity::references::loading(&references_map);

        for data in entities {
            let entity = id_map[&data.original_id];

            if let Some(n) = data.name {
                world.add_component(entity, EntityName::new(&n));
            }

            for (comp_name, comp_val) in &data.components {
                match registry.get_type_id(comp_name) {
                    Some(type_id) => {
                        if let Some(reg) = registry.get_registration(type_id) {
                            // Recoverable (the rest of the entity/scene still loads), so warn
                            // rather than error — but name the component + entity + reason.
                            if let Err(e) = crate::serde_bridge::deserialize_component(
                                world, entity, registry, reg, type_id, comp_val,
                            ) {
                                components_failed += 1;
                                tracing::warn!(
                                    component = %comp_name,
                                    entity = %entity,
                                    error = %e,
                                    "[Scene] bileşen deserialize edilemedi — entity'ye eklenmedi",
                                );
                            } else {
                                components_loaded += 1;
                            }
                        } else {
                            unknown_type_names.insert(comp_name.clone());
                        }
                    }
                    // Component name is not in the registry: it is silently skipped. Usually
                    // means the layer that owns the type (e.g. scripting's `Script`) wasn't
                    // registered into this registry. Collected + warned once at the end.
                    None => {
                        unknown_type_names.insert(comp_name.clone());
                    }
                }
            }

            if let Some(mesh_src) = data.mesh_source {
                world.add_component(entity, MeshSource(mesh_src));
            }

            if let Some(mat_data) = data.material_source {
                world.add_component(
                    entity,
                    MaterialSource {
                        albedo: mat_data.albedo,
                        roughness: mat_data.roughness,
                        metallic: mat_data.metallic,
                        unlit: mat_data.unlit,
                        texture_source: mat_data.texture_source,
                    },
                );
            }

            // Resolve the parent to a freshly-spawned id. If `parent_id` names an
            // entity that isn't in the saved set (e.g. a prefab whose bare root was
            // filtered out, or a scene child of an editor-only parent), fall back to
            // `root_parent` instead of silently orphaning the entity — previously the
            // `else` fallback was skipped whenever `parent_id` was `Some` but unresolved.
            let resolved_parent = data
                .parent_id
                .and_then(|orig_parent| id_map.get(&orig_parent).copied())
                .or(root_parent);

            if let Some(p_id) = resolved_parent {
                if world.is_alive(p_id) {
                    world.add_component(entity, Parent(p_id));
                    children_map.entry(p_id).or_default().push(entity);
                }
            }
        }

        drop(references);
        for (p_id, mut c_list) in children_map {
            if id_map.values().any(|&new| new == p_id) {
                world.add_component(p_id, Children(c_list));
            } else if world.is_alive(p_id) {
                let p_ent = p_id;
                let existing: Vec<Entity> = world
                    .query::<&Children>()
                    .get(p_id)
                    .map(|c| c.0.clone())
                    .unwrap_or_default();
                let mut merged = existing;
                merged.append(&mut c_list);
                world.add_component(p_ent, Children(merged));
            }
        }

        if !unknown_type_names.is_empty() {
            tracing::warn!(
                distinct_unknown_types = ?unknown_type_names,
                count = unknown_type_names.len(),
                "[Scene] sahnede registry'de OLMAYAN bileşen tipleri atlandı (eksik-tip; ilgili katman register etmemiş olabilir)",
            );
        }
        tracing::debug!(
            spawned = id_map.len(),
            requested,
            components_loaded,
            components_failed,
            "[Scene] instantiate_entities tamamlandı",
        );
        id_map
    }

    /// `root_entity_id` and its subtree as a prefab, in memory: what [`save_prefab`](Self::save_prefab)
    /// writes and [`duplicate`](Self::duplicate) copies.
    fn prefab_data(
        world: &World,
        root_entity_id: Entity,
        registry: &gizmo_core::registry::ComponentRegistry,
        outside: Outside,
    ) -> PrefabData {
        let mut ids_to_save = vec![root_entity_id];
        let mut visited: std::collections::HashSet<Entity> = std::collections::HashSet::new();
        visited.insert(root_entity_id);
        let children_storage = world.query::<&Children>();

        let mut i = 0;
        while i < ids_to_save.len() {
            let current = ids_to_save[i];
            if let Some(children_comp) = children_storage.get(current) {
                for &child in &children_comp.0 {
                    let child_id = child;
                    // A dead child, written in directly, has nothing to save, and its id may be
                    // someone else's by now.
                    if !world.is_alive(child) {
                        continue;
                    }
                    // Guard the BFS with a visited set: a `Children` CYCLE would
                    // otherwise grow `ids_to_save` forever (hang/OOM), and a SHARED
                    // child on a diamond hierarchy would be emitted twice → duplicate
                    // `EntityData { original_id }` → clobbered/leaked entities on reload.
                    if visited.insert(child_id) {
                        ids_to_save.push(child_id);
                    }
                }
            }
            i += 1;
        }

        let mut entities_data =
            Self::serialize_entities_in(world, ids_to_save.clone(), registry, outside);

        // A "bare" root (e.g. an empty group/pivot node carrying only a `Children`
        // component, with no name/mesh/material/dynamic components) is dropped by the
        // skip-filter in `serialize_entities`. Force it back in so the prefab root
        // always exists on reload — otherwise `load_prefab` can't map `root_id`, the
        // root is never spawned, and its whole subtree detaches.
        if !entities_data
            .iter()
            .any(|d| d.original_id == root_entity_id.id())
        {
            entities_data.push(EntityData {
                original_id: root_entity_id.id(),
                name: None,
                mesh_source: None,
                mesh_uuid: None,
                material_source: None,
                parent_id: None,
                components: std::collections::BTreeMap::new(),
            });
        }

        if let Some(root_data) = entities_data
            .iter_mut()
            .find(|d| d.original_id == root_entity_id.id())
        {
            root_data.parent_id = None;
        }

        let mut joints = Vec::new();
        if let Ok(physics_world) =
            world.try_get_resource::<gizmo_physics_rigid::world::PhysicsWorld>()
        {
            for joint in &physics_world.joints {
                if ids_to_save.iter().any(|e| e.id() == joint.entity_a.id())
                    && ids_to_save.iter().any(|e| e.id() == joint.entity_b.id())
                {
                    joints.push(joint.clone());
                }
            }
        }

        PrefabData {
            version: CURRENT_SCENE_VERSION,
            root_id: root_entity_id.id(),
            entities: entities_data,
            joints,
        }
    }

    /// Write `root_entity_id` and its [`Children`] subtree to `file_path` as a RON prefab.
    ///
    /// The subtree is collected breadth-first with a visited set: without it a `Children`
    /// cycle grew the work list without bound (hang, then OOM), and a child shared by two
    /// parents on a diamond hierarchy was emitted twice under one `original_id`, leaking a
    /// duplicate empty entity on reload.
    ///
    /// Two fixups make the result standalone: a record for the root is re-added if the
    /// skip-filter dropped it — that re-added record is bare, carrying not even the root's
    /// name — and the root's `parent_id` is cleared so the prefab can be instantiated under
    /// any host. Joints are written only when *both* endpoints are inside the subtree.
    ///
    /// # Errors
    /// [`SceneError::Serialize`] if RON encoding fails, [`SceneError::Io`] if the file cannot
    /// be written.
    pub fn save_prefab(
        world: &World,
        root_entity_id: Entity,
        file_path: &str,
        registry: &gizmo_core::registry::ComponentRegistry,
    ) -> Result<(), SceneError> {
        Self::save_prefab_with_identity(
            world,
            root_entity_id,
            file_path,
            registry,
            &NoAssetIdentity,
        )
    }

    /// [`save_prefab`](Self::save_prefab), plus the UUID fallback for every asset the subtree
    /// references.
    ///
    /// The scene path has had this since asset identity existed and the prefab path never did, so
    /// a model that moved took every prefab built on it with it — while a scene referencing the
    /// same file repaired itself on load. A prefab is the *reusable* unit, so it is the one that
    /// most needs the fallback.
    ///
    /// # Errors
    /// The same as [`save_prefab`](Self::save_prefab).
    #[tracing::instrument(skip_all, name = "save_prefab", fields(path = %file_path, root = %root_entity_id))]
    pub fn save_prefab_with_identity(
        world: &World,
        root_entity_id: Entity,
        file_path: &str,
        registry: &gizmo_core::registry::ComponentRegistry,
        identity: &dyn AssetIdentity,
    ) -> Result<(), SceneError> {
        if let Some(parent) = std::path::Path::new(file_path).parent() {
            // Non-fatal: `fs::write` below surfaces a genuinely unusable directory.
            if let Err(e) = fs::create_dir_all(parent) {
                tracing::warn!(
                    dir = %parent.display(),
                    error = %e,
                    "[Scene] prefab dizini oluşturulamadı (kayıt yine de denenecek)",
                );
            }
        }

        let mut prefab = Self::prefab_data(world, root_entity_id, registry, Outside::Nothing);
        let stamped = prefab.stamp_asset_identity(identity);
        if stamped > 0 {
            tracing::debug!(stamped, "[Scene] prefab varlık kimlikleri damgalandı");
        }

        let string_data = ron::ser::to_string_pretty(&prefab, ron::ser::PrettyConfig::default())
            .map_err(|e| {
                tracing::error!(
                    error = %e,
                    entity_count = prefab.entities.len(),
                    "[Scene] prefab RON serileştirmesi başarısız",
                );
                e
            })?;
        let byte_len = string_data.len();

        fs::write(file_path, string_data).map_err(|e| {
            tracing::error!(
                path = %file_path,
                error = %e,
                bytes = byte_len,
                "[Scene] prefab dosyaya yazılamadı",
            );
            e
        })?;

        tracing::info!(
            path = %file_path,
            root = %root_entity_id,
            entity_count = prefab.entities.len(),
            joint_count = prefab.joints.len(),
            bytes = byte_len,
            "[Scene] Prefab kaydedildi",
        );
        Ok(())
    }

    /// Instantiate a RON prefab under `parent_entity`, returning the newly spawned root's id.
    ///
    /// `Ok(None)` is a success, not a failure: the subtree was spawned, but the file's
    /// [`PrefabData::root_id`] did not map to any spawned entity, so there is no handle to
    /// return — what a prefab saved before [`save_prefab`](Self::save_prefab) learned to
    /// force-emit a bare group root looks like. Callers that intend to move or reparent the
    /// instance have to handle it.
    ///
    /// Linking the root into `parent_entity`'s [`Children`] is idempotent —
    /// [`instantiate_entities`](Self::instantiate_entities) may already have added it while
    /// resolving `root_parent`, and pushing unconditionally used to list the child twice.
    ///
    /// Like [`load_into`](Self::load_into) it runs the migrations ([`PrefabData::migrate`]), so a
    /// prefab from an older engine is brought up to date and one from a newer engine is refused.
    ///
    /// # Errors
    /// [`SceneError::Io`] if the file cannot be read, [`SceneError::Parse`] if it is not valid
    /// RON, [`SceneError::UnsupportedVersion`] for a prefab newer than this build.
    pub fn load_prefab(
        file_path: &str,
        parent_entity: Option<Entity>,
        world: &mut World,
        registry: &gizmo_core::registry::ComponentRegistry,
    ) -> Result<Option<Entity>, SceneError> {
        Self::load_prefab_with_identity(file_path, parent_entity, world, registry, &NoAssetIdentity)
    }

    /// [`load_prefab`](Self::load_prefab), repointing any stale asset path the file recorded a
    /// UUID for — the prefab half of what
    /// [`load_into_with_identity`](Self::load_into_with_identity) does for a scene.
    ///
    /// A prefab written before this existed carries no UUIDs, so it loads exactly as it did: the
    /// repair only acts on identities that are there.
    ///
    /// # Errors
    /// The same as [`load_prefab`](Self::load_prefab).
    #[tracing::instrument(skip_all, name = "load_prefab", fields(path = %file_path))]
    pub fn load_prefab_with_identity(
        file_path: &str,
        parent_entity: Option<Entity>,
        world: &mut World,
        registry: &gizmo_core::registry::ComponentRegistry,
        identity: &dyn AssetIdentity,
    ) -> Result<Option<Entity>, SceneError> {
        // (through the virtual file system: a scene in the pack a browser or an APK mounted
        // loads as one on disk does — it read the disk alone until 2026-12-20)
        let string_data = gizmo_core::vfs::read_to_string(file_path).map_err(|e| {
            // Same reasoning as `load_into`: not-UTF-8 is a wrong-format report, not an I/O one.
            // The repository shipped exactly such a prefab (`prefab_8.prefab`, binary), and its
            // failure read as "scene file I/O error" for a file that was present and readable.
            if e.kind() == std::io::ErrorKind::InvalidData {
                tracing::error!(
                    path = %file_path,
                    "[Scene] prefab metin değil — bu dosya başka bir (muhtemelen ikili, eski) \
                     biçimde yazılmış",
                );
            } else if e.kind() == std::io::ErrorKind::NotFound {
                // As in `load_into`: the caller has the answer.
                tracing::warn!(path = %file_path, "[Scene] prefab dosyası yok");
            } else {
                tracing::error!(path = %file_path, error = %e, "[Scene] prefab dosyası okunamadı");
            }
            e
        })?;

        let mut prefab: PrefabData = ron::from_str(&string_data).map_err(|e| {
            tracing::error!(
                path = %file_path,
                error = %e,
                bytes = string_data.len(),
                "[Scene] prefab RON ayrıştırma (parse) hatası",
            );
            e
        })?;

        prefab.migrate(file_path)?;
        let repaired = prefab.repair_asset_paths(identity);
        if repaired > 0 {
            tracing::info!(
                path = %file_path,
                repaired,
                "[Scene] prefab varlık yolları taşındıkları yere yönlendirildi",
            );
        }

        let entity_count = prefab.entities.len();
        let new_root_id =
            Self::spawn_prefab(prefab, parent_entity, world, registry, Outside::Nothing);
        tracing::info!(path = %file_path, entity_count, "[Scene] Prefab yüklendi");
        Ok(new_root_id)
    }

    /// Spawns `prefab` under `parent_entity` and returns its new root: what
    /// [`load_prefab`](Self::load_prefab) does with a file and [`duplicate`](Self::duplicate)
    /// with a copy.
    fn spawn_prefab(
        prefab: PrefabData,
        parent_entity: Option<Entity>,
        world: &mut World,
        registry: &gizmo_core::registry::ComponentRegistry,
        outside: Outside,
    ) -> Option<Entity> {
        let saved_root = prefab.root_id;

        let id_map =
            Self::instantiate_entities_in(prefab.entities, parent_entity, world, registry, outside);

        let new_root_id = id_map.get(&saved_root).copied();
        if new_root_id.is_none() {
            tracing::warn!(
                root = saved_root,
                "[Scene] prefab kök id'si instantiate sonrası çözülemedi — kök/alt-ağaç bağlanamayabilir",
            );
        }

        if let (Some(new_r), Some(p_id)) = (new_root_id, parent_entity) {
            if let Some(p_ent) = world.live(p_id) {
                let mut children_list = world
                    .query::<&Children>()
                    .get(p_id)
                    .map(|c| c.0.clone())
                    .unwrap_or_default();
                // Idempotent: `instantiate_entities` may already have linked the root into
                // the parent's Children when it set the root's Parent(p_id). Pushing again
                // duplicated the child. Only add if not already present.
                if let Some(new_root) = world.live(new_r) {
                    if !children_list.contains(&new_root) {
                        children_list.push(new_root);
                        world.add_component(p_ent, Children(children_list));
                    }
                }
            }
        }

        let mut joints_added = 0usize;
        let mut joints_skipped = 0usize;
        if let Ok(mut physics_world) =
            world.try_get_resource_mut::<gizmo_physics_rigid::world::PhysicsWorld>()
        {
            for mut joint in prefab.joints {
                if let (Some(&new_a), Some(&new_b)) = (
                    id_map.get(&joint.entity_a.id()),
                    id_map.get(&joint.entity_b.id()),
                ) {
                    joint.entity_a = gizmo_physics_rigid::BodyHandle::from_id(new_a.id());
                    joint.entity_b = gizmo_physics_rigid::BodyHandle::from_id(new_b.id());
                    physics_world.joints.push(joint);
                    joints_added += 1;
                } else {
                    joints_skipped += 1;
                }
            }
        }
        if joints_skipped > 0 {
            tracing::warn!(
                joints_skipped,
                joints_added,
                "[Scene] bazı prefab joint'lerinin gövde handle'ları çözülemedi — atlandı",
            );
        }

        tracing::debug!(joints_added, "[Scene] prefab joint'leri bağlandı");
        new_root_id
    }

    /// A copy of `root` and its subtree in this same world, unparented — the editor's `Ctrl+D`.
    /// Returns the copy's root, or `None` when nothing was copied.
    ///
    /// A component's `Entity` fields keep meaning what they meant: a reference inside the subtree
    /// names the copy's own entity (a duplicated squad's leader is the copy's leader), and one
    /// outside it names the same entity as the original's (a duplicated turret aims at the same
    /// player). A prefab written to a file cannot do the second — the file goes to other worlds —
    /// so this does not go through one.
    pub fn duplicate(
        world: &mut World,
        root: Entity,
        registry: &gizmo_core::registry::ComponentRegistry,
    ) -> Option<Entity> {
        let root = world.live(root)?;
        let prefab = Self::prefab_data(world, root, registry, Outside::SameWorld);
        Self::spawn_prefab(prefab, None, world, registry, Outside::SameWorld)
    }

    /// Every named entity as `(entity id, name)`.
    ///
    /// Order follows the [`EntityName`] storage — neither sorted nor stable across structural
    /// changes, since adding or removing a component moves the entity between archetypes. Sort
    /// it yourself before displaying or hashing the result.
    ///
    /// Unnamed entities are absent, and names are not unique, so the returned pairs can share a
    /// name.
    pub fn entity_names(world: &World) -> Vec<(Entity, String)> {
        let mut result = Vec::new();
        for (entity, name) in world.query::<(Entity, &EntityName)>().iter() {
            result.push((entity, name.0.clone()));
        }
        result
    }

    /// The first entity whose [`EntityName`] equals `target_name`, or `None`.
    ///
    /// Exact and case-sensitive, and a linear scan over every named entity — fine for an
    /// occasional lookup, wrong for a per-frame query on a large world.
    ///
    /// A name is not an identity: nothing prevents two entities sharing one, and which of them
    /// wins follows the unsorted storage order, so this returns *an* entity with that name
    /// rather than *the* one. Resolve once and keep the id rather than re-looking it up.
    pub fn find_entity_by_name(world: &World, target_name: &str) -> Option<Entity> {
        let names = world.query::<&EntityName>();
        for (entity, _) in world.query::<(Entity, &EntityName)>().iter() {
            if let Some(name) = names.get(entity) {
                if name.0 == target_name {
                    return Some(entity);
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_core::World;
    use gizmo_physics_rigid::joints::data::Joint;

    #[test]
    fn test_prefab_joint_serialization() {
        let mut world = World::new();
        let ent1 = world.spawn();
        let ent2 = world.spawn();

        let joint = Joint::fixed(
            gizmo_physics_rigid::BodyHandle::from_id(ent1.id()),
            gizmo_physics_rigid::BodyHandle::from_id(ent2.id()),
            gizmo_math::Vec3::ZERO,
            gizmo_math::Vec3::ZERO,
        )
        .with_break_force(1000.0, 1000.0);

        let prefab_data = PrefabData {
            version: CURRENT_SCENE_VERSION,
            root_id: ent1.id(),
            entities: vec![],
            joints: vec![joint.clone()],
        };

        let serialized = ron::ser::to_string(&prefab_data).unwrap();
        assert!(serialized.contains("Fixed"));

        let deserialized: PrefabData = ron::from_str(&serialized).unwrap();
        assert_eq!(deserialized.joints.len(), 1);
        assert!(matches!(
            deserialized.joints[0].data,
            gizmo_physics_rigid::joints::data::JointData::Fixed
        ));
    }

    // DEKLARATİF SAHNE (P4): bir geliştiricinin ELLE yazacağı bir RON "level" doğrudan
    // yüklenebilmeli — mevcut round-trip testleri hep önce `save` ile MAKİNE RON'u üretiyor;
    // bu test insan-yazımı akışı kanıtlar + kopyala-yapıştır ŞABLON görevi görür. Level'i
    // `load_level`'daki gibi elle spawn'lamak yerine bir dosyadan yüklemenin declarative yolu.
    #[test]
    fn hand_authored_scene_ron_loads_and_spawns() {
        use gizmo_math::Vec3;
        use gizmo_physics_core::components::Transform;

        // Bir insanın yazdığı declarative sahne (zemin + 2 kutu). Bileşen değerleri RON.
        let ron_scene = r#"(
            entities: [
                (
                    original_id: 1, name: Some("ground"), mesh_source: Some("cube"),
                    material_source: Some((albedo: (0.3, 0.3, 0.3, 1.0), roughness: 0.9, metallic: 0.0, unlit: 0.0, texture_source: None)),
                    parent_id: None,
                    components: { "Transform": "(position:(0.0,-0.5,0.0),rotation:(0.0,0.0,0.0,1.0),scale:(10.0,0.5,10.0))" },
                ),
                (
                    original_id: 2, name: Some("box_a"), mesh_source: Some("cube"), material_source: None, parent_id: None,
                    components: { "Transform": "(position:(-1.0,1.0,0.0),rotation:(0.0,0.0,0.0,1.0),scale:(1.0,1.0,1.0))" },
                ),
                (
                    original_id: 3, name: Some("box_b"), mesh_source: Some("cube"), material_source: None, parent_id: None,
                    components: { "Transform": "(position:(1.0,2.0,0.0),rotation:(0.0,0.0,0.0,1.0),scale:(1.0,1.0,1.0))" },
                ),
            ],
            joints: [],
        )"#;

        let scene: SceneData =
            ron::from_str(ron_scene).expect("el-yazımı sahne RON'u geçerli olmalı");
        let registry = crate::registry::default_scene_registry();
        let mut world = World::new();
        SceneData::instantiate_entities(scene.entities, None, &mut world, &registry);

        // 3 varlık isim + Transform pozisyonlarıyla spawn olmalı (declarative → gerçek entity).
        let names = world.query::<&EntityName>();
        let transforms = world.query::<&Transform>();
        let pos_of = |want: &str| -> Option<Vec3> {
            world
                .iter_alive_entities()
                .into_iter()
                .find(|&id| names.get(id).map(|n| n.0.as_str()) == Some(want))
                .and_then(|id| transforms.get(id).map(|t| t.position))
        };
        assert_eq!(
            pos_of("ground"),
            Some(Vec3::new(0.0, -0.5, 0.0)),
            "ground pozisyonu"
        );
        assert_eq!(
            pos_of("box_a"),
            Some(Vec3::new(-1.0, 1.0, 0.0)),
            "box_a pozisyonu"
        );
        assert_eq!(
            pos_of("box_b"),
            Some(Vec3::new(1.0, 2.0, 0.0)),
            "box_b pozisyonu"
        );
    }

    // Faz 5 — sahne kaydet/yükle GÜVENİLİRLİĞİ: bir dünya kaydedilip TAZE bir dünyaya
    // yüklendiğinde isim + bileşen değerleri + hiyerarşi KORUNMALI (round-trip sadakati).
    #[test]
    fn scene_save_load_roundtrip_preserves_components_and_hierarchy() {
        use gizmo_math::Vec3;
        use gizmo_physics_core::components::Transform;

        // Gerçek registry ile (reflect AÇIK ise reflect serileştirmesi, KAPALI ise serde
        // fallback — her iki yolda da Transform değerleri round-trip'te korunmalı).
        let registry = crate::registry::default_scene_registry();

        // Kaynak dünya: isimli ebeveyn + çocuk, bilinen Transform değerleriyle.
        let mut world = World::new();
        let parent = world.spawn();
        world.add_component(parent, EntityName::new("Parent"));
        world.add_component(parent, Transform::new(Vec3::new(1.0, 2.0, 3.0)));
        let child = world.spawn();
        world.add_component(child, EntityName::new("Child"));
        world.add_component(child, Transform::new(Vec3::new(-4.0, 5.0, -6.0)));
        world.add_component(child, Parent(parent));

        let path = std::env::temp_dir()
            .join("gizmo_scene_roundtrip_test.ron")
            .to_string_lossy()
            .into_owned();
        SceneData::save(&world, &path, &registry).expect("save başarısız");

        // TAZE dünyaya yükle.
        let mut loaded = World::new();
        SceneData::load_into(&path, &mut loaded, &registry).expect("load başarısız");
        let _ = std::fs::remove_file(&path);

        // İsme göre entity bul.
        let find = |w: &World, want: &str| -> Option<Entity> {
            let names = w.query::<&EntityName>();
            w.iter_alive_entities()
                .into_iter()
                .find(|&id| names.get(id).map(|n| n.0.as_str()) == Some(want))
        };

        let p = find(&loaded, "Parent").expect("Parent yüklenmedi");
        let c = find(&loaded, "Child").expect("Child yüklenmedi");

        // Transform değerleri korunmalı.
        {
            let ts = loaded.query::<&Transform>();
            let pt = ts
                .get(p)
                .expect("Parent Transform yok (reflect round-trip bozuk)");
            let ct = ts.get(c).expect("Child Transform yok");
            assert_eq!(
                pt.position,
                Vec3::new(1.0, 2.0, 3.0),
                "Parent pozisyonu round-trip'te bozuldu"
            );
            assert_eq!(
                ct.position,
                Vec3::new(-4.0, 5.0, -6.0),
                "Child pozisyonu round-trip'te bozuldu"
            );
        }

        // Hiyerarşi korunmalı: Child'ın Parent'ı yeni p id'sine çözülmeli.
        {
            let parents = loaded.query::<&Parent>();
            assert_eq!(
                parents.get(c).map(|x| x.0),
                Some(p),
                "ebeveyn-çocuk ilişkisi round-trip'te bozuldu"
            );
        }
    }

    // REGRESYON: "çıplak" bir grup/pivot kök (yalnız `Children`, isim/mesh/dinamik
    // bileşen yok) prefab olarak kaydedilip yüklendiğinde kök + tüm alt-ağaç KORUNMALI.
    // Eski kodda serialize_entities çıplak kökü atlıyor, load_prefab `root_id`'yi
    // haritalayamıyor → kök hiç spawn edilmiyor, çocuklar da öksüz kalıyordu.
    #[test]
    fn prefab_roundtrip_keeps_bare_group_root_and_children() {
        let registry = crate::registry::default_scene_registry();

        let mut world = World::new();
        // Çıplak grup kökü: yalnızca Children (isim/Transform/mesh YOK → skip-filter'e takılır).
        let root = world.spawn();
        let a = world.spawn();
        let b = world.spawn();
        world.add_component(a, EntityName::new("A"));
        world.add_component(a, Parent(root));
        world.add_component(b, EntityName::new("B"));
        world.add_component(b, Parent(root));
        world.add_component(root, Children(vec![a, b]));

        let path = std::env::temp_dir()
            .join("gizmo_prefab_bare_root_test.ron")
            .to_string_lossy()
            .into_owned();
        SceneData::save_prefab(&world, root, &path, &registry).expect("save_prefab başarısız");

        // Taze dünyaya bir host altına yükle.
        let mut loaded = World::new();
        let host = loaded.spawn();
        let new_root = SceneData::load_prefab(&path, Some(host), &mut loaded, &registry)
            .expect("load_prefab başarısız");
        let _ = std::fs::remove_file(&path);

        // Kök round-trip'te var olmalı (fix'ten önce düşüyordu → None).
        let new_root = new_root.expect("prefab kökü reload sonrası var olmalı");

        let find = |w: &World, want: &str| -> Option<Entity> {
            let names = w.query::<&EntityName>();
            w.iter_alive_entities()
                .into_iter()
                .find(|&id| names.get(id).map(|n| n.0.as_str()) == Some(want))
        };
        let a2 = find(&loaded, "A").expect("çocuk A yüklenmedi");
        let b2 = find(&loaded, "B").expect("çocuk B yüklenmedi");

        let parents = loaded.query::<&Parent>();
        assert_eq!(
            parents.get(a2).map(|x| x.0),
            Some(new_root),
            "A prefab köküne bağlı kalmalı (öksüz kalmamalı)"
        );
        assert_eq!(
            parents.get(b2).map(|x| x.0),
            Some(new_root),
            "B prefab köküne bağlı kalmalı"
        );
        assert_eq!(
            parents.get(new_root).map(|x| x.0),
            Some(host),
            "prefab kökü istenen host'a bağlanmalı"
        );
    }

    #[test]
    fn save_prefab_dedups_shared_child_on_diamond_hierarchy() {
        let registry = crate::registry::default_scene_registry();
        let mut world = World::new();
        // Diamond: root -> {A, B}, and BOTH A and B list C as a child.
        let root = world.spawn();
        let a = world.spawn();
        let b = world.spawn();
        let c = world.spawn();
        world.add_component(root, EntityName::new("ROOT"));
        world.add_component(a, EntityName::new("A"));
        world.add_component(b, EntityName::new("B"));
        world.add_component(c, EntityName::new("C"));
        world.add_component(a, Parent(root));
        world.add_component(b, Parent(root));
        world.add_component(c, Parent(a));
        world.add_component(root, Children(vec![a, b]));
        world.add_component(a, Children(vec![c]));
        world.add_component(b, Children(vec![c])); // shared child C (diamond)

        let path = std::env::temp_dir()
            .join("gizmo_prefab_diamond_test.ron")
            .to_string_lossy()
            .into_owned();
        SceneData::save_prefab(&world, root, &path, &registry).expect("save_prefab başarısız");

        let mut loaded = World::new();
        let host = loaded.spawn();
        SceneData::load_prefab(&path, Some(host), &mut loaded, &registry)
            .expect("load_prefab başarısız");
        let _ = std::fs::remove_file(&path);

        let alive = loaded.iter_alive_entities();
        let names = loaded.query::<&EntityName>();
        // Shared child C must be emitted exactly once — the old BFS pushed it twice
        // (via A and via B) → two EntityData with the same original_id → one leaked
        // empty entity on reload.
        let c_count = alive
            .iter()
            .filter(|&&e| names.get(e).map(|n| n.0.as_str()) == Some("C"))
            .count();
        assert_eq!(c_count, 1, "paylaşılan çocuk C tam bir kez görünmeli");
        // host + ROOT + A + B + C = 5 (eski kod 6. bir boş entity sızdırırdı).
        assert_eq!(
            alive.len(),
            5,
            "diamond'da sızan yinelenmiş entity olmamalı"
        );
    }

    #[test]
    fn save_prefab_terminates_on_children_cycle() {
        let registry = crate::registry::default_scene_registry();
        let mut world = World::new();
        let root = world.spawn();
        let x = world.spawn();
        world.add_component(root, EntityName::new("ROOT"));
        world.add_component(x, EntityName::new("X"));
        // `Children` cycle root -> x -> root. The old BFS had no visited set → grew
        // `ids_to_save` forever (hang/OOM). Completing at all is the assertion.
        world.add_component(root, Children(vec![x]));
        world.add_component(x, Children(vec![root]));

        let path = std::env::temp_dir()
            .join("gizmo_prefab_cycle_test.ron")
            .to_string_lossy()
            .into_owned();
        SceneData::save_prefab(&world, root, &path, &registry)
            .expect("save_prefab bir döngüde sonlanmalı");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn save_keeps_bare_group_node_so_subtree_stays_attached() {
        use gizmo_math::Vec3;
        use gizmo_physics_core::components::Transform;

        let registry = crate::registry::default_scene_registry();
        let mut world = World::new();
        // Bare group/pivot node: ONLY a `Children` list (no name/mesh/material/
        // dynamic component). Its child carries real state + a Parent back to it.
        let group = world.spawn();
        let child = world.spawn();
        world.add_component(child, EntityName::new("CHILD"));
        world.add_component(child, Transform::new(Vec3::new(1.0, 2.0, 3.0)));
        world.add_component(child, Parent(group));
        world.add_component(group, Children(vec![child]));

        let path = std::env::temp_dir()
            .join("gizmo_scene_bare_group_test.ron")
            .to_string_lossy()
            .into_owned();
        SceneData::save(&world, &path, &registry).expect("save başarısız");

        let mut loaded = World::new();
        SceneData::load_into(&path, &mut loaded, &registry).expect("load başarısız");
        let _ = std::fs::remove_file(&path);

        // The child must remain parented — the bare group node was kept, so the
        // subtree isn't detached. Old skip-filter dropped it → child.parent_id
        // referenced a missing id → child became a detached root.
        let names = loaded.query::<&EntityName>();
        let child2 = loaded
            .iter_alive_entities()
            .into_iter()
            .find(|e| names.get(*e).map(|n| n.0.as_str()) == Some("CHILD"))
            .expect("çocuk yüklenmedi");
        drop(names);
        let parents = loaded.query::<&Parent>();
        assert!(
            parents.get(child2).is_some(),
            "çocuk, korunan grup node'una bağlı kalmalı (öksüz kalmamalı)"
        );
    }

    // REGRESYON (audit 2026-06-29): id slotu yeniden kullanılmış (despawn→spawn,
    // generation ≥ 1) bir entity'nin dinamik bileşenleri sahne diske kaydedilirken
    // kaybolmamalı. Eski kod `Entity::new(id, 0)` ile lookup yaptığından
    // `entity_component_types`'ın `is_alive` generation kontrolü başarısız olur,
    // boş döner ve Transform sessizce düşerdi. Name/Mesh/Material/Parent raw-id ile
    // okunduğu için hayatta kalırdı → kısmi, sinsi bozulma.
    #[test]
    fn save_preserves_components_for_recycled_id_entity() {
        use gizmo_math::Vec3;
        use gizmo_physics_core::components::Transform;

        let registry = crate::registry::default_scene_registry();
        let mut world = World::new();

        // id 0'ı yak → sonraki spawn onu generation 1 ile geri kullanır.
        let burned = world.spawn();
        let burned_id = burned.id();
        world.despawn(burned);

        let e = world.spawn();
        assert_eq!(e.id(), burned_id, "ön koşul: id yeniden kullanılmalı");
        assert_ne!(
            e.generation(),
            0,
            "ön koşul: recycled entity generation ≥ 1"
        );
        world.add_component(e, EntityName::new("Recycled"));
        world.add_component(e, Transform::new(Vec3::new(7.0, 8.0, 9.0)));

        let path = std::env::temp_dir()
            .join("gizmo_scene_recycled_id_test.ron")
            .to_string_lossy()
            .into_owned();
        SceneData::save(&world, &path, &registry).expect("save başarısız");

        let mut loaded = World::new();
        SceneData::load_into(&path, &mut loaded, &registry).expect("load başarısız");
        let _ = std::fs::remove_file(&path);

        let id = {
            let names = loaded.query::<&EntityName>();
            loaded
                .iter_alive_entities()
                .into_iter()
                .find(|&id| names.get(id).map(|n| n.0.as_str()) == Some("Recycled"))
                .expect("Recycled entity yüklenmedi")
        };
        let ts = loaded.query::<&Transform>();
        let t = ts.get(id).expect(
            "recycled-id entity'nin Transform'ı kaydedilirken DÜŞTÜ (generation-0 lookup bug)",
        );
        assert_eq!(
            t.position,
            Vec3::new(7.0, 8.0, 9.0),
            "Transform değeri korunmadı"
        );
    }

    // ─────────────────────────────────────────────────────────────────────────
    //  Pure (de)serialization: the on-disk data types must survive a RON round
    //  trip losslessly. `encode → decode == identity` is the core save/load
    //  invariant, tested in isolation (no World, no disk).
    // ─────────────────────────────────────────────────────────────────────────

    #[test]
    fn material_data_ron_round_trip_is_lossless() {
        // Both the textured and untextured (`None`) shapes must survive intact.
        for mat in [
            MaterialData {
                albedo: [0.1, 0.2, 0.3, 0.4],
                roughness: 0.55,
                metallic: 0.25,
                unlit: 1.0,
                texture_source: Some("wood/oak.png".to_string()),
                texture_uuid: None,
            },
            MaterialData {
                albedo: [1.0, 1.0, 1.0, 1.0],
                roughness: 0.0,
                metallic: 0.0,
                unlit: 0.0,
                texture_source: None,
                texture_uuid: None,
            },
        ] {
            let encoded = ron::ser::to_string(&mat).expect("MaterialData serialize");
            let decoded: MaterialData = ron::from_str(&encoded).expect("MaterialData deserialize");
            assert_eq!(
                decoded, mat,
                "MaterialData RON round-trip must be bit-faithful"
            );
        }
    }

    #[test]
    fn entity_data_ron_round_trip_is_lossless() {
        let mut components = std::collections::BTreeMap::new();
        components.insert(
            "Transform".to_string(),
            "(position:(1.0,2.0,3.0))".to_string(),
        );
        components.insert("RigidBody".to_string(), "(mass:5.0)".to_string());
        let entity = EntityData {
            original_id: 42,
            name: Some("Crate".to_string()),
            mesh_source: Some("cube".to_string()),
            mesh_uuid: None,
            material_source: Some(MaterialData {
                albedo: [0.2, 0.4, 0.6, 1.0],
                roughness: 0.7,
                metallic: 0.1,
                unlit: 0.0,
                texture_source: None,
                texture_uuid: None,
            }),
            parent_id: Some(7),
            components,
        };
        let encoded = ron::ser::to_string(&entity).expect("EntityData serialize");
        let decoded: EntityData = ron::from_str(&encoded).expect("EntityData deserialize");
        assert_eq!(
            decoded, entity,
            "EntityData RON round-trip must be bit-faithful"
        );
    }

    // Backward-compat: `SceneData.joints` is `#[serde(default)]`, so an OLDER scene file
    // (written before joints existed) that omits the field must still load — as an empty
    // joint list, not a parse error.
    #[test]
    fn scene_data_parses_when_joints_field_is_omitted() {
        let ron = r#"(entities: [])"#;
        let scene: SceneData = ron::from_str(ron).expect("scene without `joints` must parse");
        assert!(
            scene.joints.is_empty(),
            "omitted joints must default to empty"
        );
        assert!(scene.entities.is_empty());
    }

    // `EntityData.parent_id` and `.components` are both `#[serde(default)]`: a hand-authored
    // (or legacy) entity that lists only the required fields must load with `parent_id: None`
    // and an empty component map instead of failing to parse.
    #[test]
    fn entity_data_parses_when_default_fields_are_omitted() {
        let ron =
            r#"(original_id: 9, name: Some("bare"), mesh_source: None, material_source: None)"#;
        let entity: EntityData =
            ron::from_str(ron).expect("entity with omitted defaults must parse");
        assert_eq!(entity.original_id, 9);
        assert_eq!(
            entity.parent_id, None,
            "omitted parent_id must default to None"
        );
        assert!(
            entity.components.is_empty(),
            "omitted components must default to empty"
        );
    }

    // Every joint variant must survive a RON round trip through `PrefabData` with its
    // discriminant AND its distinguishing payload fields intact — the scene format is the
    // authoritative persistence path for joints, so a dropped field silently corrupts a
    // saved constraint.
    #[test]
    fn all_joint_variants_round_trip_through_prefab_ron() {
        use gizmo_math::Vec3;
        use gizmo_physics_rigid::joints::data::{D6Motion, JointData};
        use gizmo_physics_rigid::BodyHandle;

        let h1 = BodyHandle::from_id(1);
        let h2 = BodyHandle::from_id(2);
        let z = Vec3::ZERO;

        // Build one of each, tweaking a distinctive field so we can prove it survives.
        let mut hinge = Joint::hinge(h1, h2, z, z, Vec3::X);
        if let JointData::Hinge(ref mut d) = hinge.data {
            d.use_motor = true;
            d.motor_target_velocity = 3.5;
            d.lower_limit = -1.25;
        }
        let mut ball = Joint::ball_socket(h1, h2, z, z);
        if let JointData::BallSocket(ref mut d) = ball.data {
            d.use_cone_limit = true;
            d.cone_limit_angle = 0.9;
        }
        let mut slider = Joint::slider(h1, h2, z, z, Vec3::Y);
        if let JointData::Slider(ref mut d) = slider.data {
            d.use_spring = true;
            d.spring_stiffness = 250.0;
        }
        let spring = Joint::spring(h1, h2, z, z, 2.0, 100.0, 5.0);
        let rope = Joint::rope(h1, h2, z, z, 5.0);
        let mut d6 = Joint::d6(h1, h2, z, z);
        if let JointData::D6(ref mut d) = d6.data {
            d.linear[0] = D6Motion::Free;
            d.angular[1] = D6Motion::Limited {
                lower: -1.0,
                upper: 1.0,
            };
        }

        let prefab = PrefabData {
            version: CURRENT_SCENE_VERSION,
            root_id: 1,
            entities: vec![],
            joints: vec![hinge, ball, slider, spring, rope, d6],
        };

        let encoded = ron::ser::to_string(&prefab).expect("prefab joints serialize");
        let decoded: PrefabData = ron::from_str(&encoded).expect("prefab joints deserialize");
        assert_eq!(decoded.joints.len(), 6, "all six joints must survive");

        match &decoded.joints[0].data {
            JointData::Hinge(d) => {
                assert!(d.use_motor, "hinge motor flag lost");
                assert_eq!(d.motor_target_velocity, 3.5, "hinge motor target lost");
                assert_eq!(d.lower_limit, -1.25, "hinge limit lost");
            }
            other => panic!("joint 0 should be Hinge, got {other:?}"),
        }
        match &decoded.joints[1].data {
            JointData::BallSocket(d) => {
                assert!(d.use_cone_limit);
                assert_eq!(d.cone_limit_angle, 0.9);
            }
            other => panic!("joint 1 should be BallSocket, got {other:?}"),
        }
        match &decoded.joints[2].data {
            JointData::Slider(d) => {
                assert!(d.use_spring);
                assert_eq!(d.spring_stiffness, 250.0);
            }
            other => panic!("joint 2 should be Slider, got {other:?}"),
        }
        match &decoded.joints[3].data {
            JointData::Spring(d) => {
                assert_eq!(d.rest_length, 2.0);
                assert_eq!(d.stiffness, 100.0);
                assert_eq!(d.damping, 5.0);
            }
            other => panic!("joint 3 should be Spring, got {other:?}"),
        }
        // Rope is sugar for distance(0, len): min stays 0 (only pulls when taut), max = len.
        match &decoded.joints[4].data {
            JointData::Distance(d) => {
                assert_eq!(d.min_length, 0.0, "rope must have zero min (goes slack)");
                assert_eq!(d.max_length, 5.0);
            }
            other => panic!("joint 4 should be Distance, got {other:?}"),
        }
        match &decoded.joints[5].data {
            JointData::D6(d) => {
                assert_eq!(d.linear[0], D6Motion::Free);
                assert_eq!(
                    d.angular[1],
                    D6Motion::Limited {
                        lower: -1.0,
                        upper: 1.0
                    }
                );
                assert_eq!(
                    d.angular[0],
                    D6Motion::Locked,
                    "untouched DOF must stay Locked"
                );
            }
            other => panic!("joint 5 should be D6, got {other:?}"),
        }
    }

    // `break_force`/`break_torque` are load-bearing config and must round-trip, while
    // `is_broken` is `#[serde(skip)]` runtime state that must RESET to `false` on load — a
    // saved scene should never resurrect as already-broken.
    #[test]
    fn joint_break_config_round_trips_but_runtime_broken_flag_resets() {
        use gizmo_math::Vec3;
        use gizmo_physics_rigid::BodyHandle;

        let mut joint = Joint::fixed(
            BodyHandle::from_id(1),
            BodyHandle::from_id(2),
            Vec3::ZERO,
            Vec3::ZERO,
        )
        .with_break_force(321.0, 654.0);
        joint.is_broken = true; // runtime state — must NOT persist.

        let prefab = PrefabData {
            version: CURRENT_SCENE_VERSION,
            root_id: 1,
            entities: vec![],
            joints: vec![joint],
        };
        let encoded = ron::ser::to_string(&prefab).unwrap();
        let decoded: PrefabData = ron::from_str(&encoded).unwrap();

        let j = &decoded.joints[0];
        assert_eq!(j.break_force, 321.0, "break_force must persist");
        assert_eq!(j.break_torque, 654.0, "break_torque must persist");
        assert!(
            !j.is_broken,
            "is_broken is #[serde(skip)] and must reset to false on load"
        );
    }

    // ─────────────────────────────────────────────────────────────────────────
    //  instantiate_entities: id-remapping + parent resolution logic.
    // ─────────────────────────────────────────────────────────────────────────

    // Saved `original_id`s are remapped to freshly-spawned world ids; parent/child links
    // must be re-resolved THROUGH that remap (never left pointing at stale saved ids).
    #[test]
    fn instantiate_entities_remaps_ids_and_rewires_hierarchy() {
        let registry = crate::registry::default_scene_registry();
        let mut world = World::new();

        // Use large original ids that cannot collide with fresh spawn ids (0,1,…),
        // so a successful lookup proves the remap actually happened.
        let entities = vec![
            EntityData {
                original_id: 1000,
                name: Some("P".to_string()),
                mesh_source: None,
                mesh_uuid: None,
                material_source: None,
                parent_id: None,
                components: std::collections::BTreeMap::new(),
            },
            EntityData {
                original_id: 1001,
                name: Some("C".to_string()),
                mesh_source: None,
                mesh_uuid: None,
                material_source: None,
                parent_id: Some(1000),
                components: std::collections::BTreeMap::new(),
            },
        ];

        let id_map = SceneData::instantiate_entities(entities, None, &mut world, &registry);
        let new_p = id_map[&1000];
        let new_c = id_map[&1001];
        assert_ne!(
            new_p.id(),
            1000,
            "original id must be remapped to a fresh world id"
        );
        assert_ne!(new_c.id(), 1001);

        // Child's Parent points at the REMAPPED parent id.
        let parents = world.query::<&Parent>();
        assert_eq!(
            parents.get(new_c).map(|p| p.0),
            Some(new_p),
            "child must be reparented to the remapped parent"
        );
        drop(parents);

        // And the parent's Children list gained the remapped child (back-link built).
        let children = world.query::<&Children>();
        assert!(
            children
                .get(new_p)
                .map(|c| c.0.contains(&new_c))
                .unwrap_or(false),
            "parent's Children must include the remapped child"
        );
    }

    // Documented fallback (scene.rs): when `parent_id` is `Some` but names an entity NOT in
    // the saved set (e.g. a child of a filtered editor-only parent), the entity must attach
    // to `root_parent` instead of being silently orphaned with a dangling parent id.
    #[test]
    fn instantiate_entities_unresolved_parent_falls_back_to_root_parent() {
        let registry = crate::registry::default_scene_registry();
        let mut world = World::new();
        let host = world.spawn();

        let entities = vec![EntityData {
            original_id: 500,
            name: Some("Orphan".to_string()),
            mesh_source: None,
            mesh_uuid: None,
            material_source: None,
            parent_id: Some(9999), // not present in the saved set → unresolvable
            components: std::collections::BTreeMap::new(),
        }];

        let id_map = SceneData::instantiate_entities(entities, Some(host), &mut world, &registry);
        let new = id_map[&500];

        let parents = world.query::<&Parent>();
        assert_eq!(
            parents.get(new).map(|p| p.0),
            Some(host),
            "unresolved parent must fall back to root_parent, not orphan the entity"
        );
    }

    // The editor's own scaffolding entities ("Editor …", "Highlight Box") are transient UI
    // and must never be written into a saved scene.
    #[test]
    fn serialize_entities_skips_editor_and_highlight_nodes() {
        let registry = crate::registry::default_scene_registry();
        let mut world = World::new();
        let editor = world.spawn();
        world.add_component(editor, EntityName::new("Editor Camera"));
        let highlight = world.spawn();
        world.add_component(highlight, EntityName::new("Highlight Box"));
        let player = world.spawn();
        world.add_component(player, EntityName::new("Player"));

        let ids: Vec<Entity> = world.iter_alive_entities().into_iter().collect();
        let data = SceneData::serialize_entities(&world, ids, &registry);
        let names: Vec<String> = data.iter().filter_map(|d| d.name.clone()).collect();

        assert!(
            names.contains(&"Player".to_string()),
            "real entity must be serialized"
        );
        assert!(
            !names
                .iter()
                .any(|n| n == "Editor Camera" || n == "Highlight Box"),
            "editor scaffolding must be filtered out of saves"
        );
    }

    // A real physics component (`Collider`, serde-serialized in every feature config) must
    // survive a full save→load through disk with its shape value intact — end-to-end proof
    // that the serde fallback path in `serde_bridge` preserves component values, not just names.
    #[test]
    fn collider_survives_full_disk_round_trip_with_shape_intact() {
        use gizmo_math::Vec3;
        use gizmo_physics_core::components::{Collider, ColliderShape};

        let registry = crate::registry::default_scene_registry();
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, EntityName::new("Wall"));
        world.add_component(e, Collider::box_collider(Vec3::new(1.5, 2.5, 3.5)));

        let path = std::env::temp_dir()
            .join("gizmo_scene_collider_roundtrip_test.ron")
            .to_string_lossy()
            .into_owned();
        SceneData::save(&world, &path, &registry).expect("save başarısız");

        let mut loaded = World::new();
        SceneData::load_into(&path, &mut loaded, &registry).expect("load başarısız");
        let _ = std::fs::remove_file(&path);

        let id = {
            let names = loaded.query::<&EntityName>();
            loaded
                .iter_alive_entities()
                .into_iter()
                .find(|&id| names.get(id).map(|n| n.0.as_str()) == Some("Wall"))
                .expect("Wall entity yüklenmedi")
        };
        let colliders = loaded.query::<&Collider>();
        let col = colliders.get(id).expect("Collider round-trip'te düştü");
        match &col.shape {
            ColliderShape::Box(b) => {
                assert_eq!(
                    b.half_extents,
                    Vec3::new(1.5, 2.5, 3.5),
                    "box extents bozuldu"
                )
            }
            other => panic!("shape Box olmalı, {other:?} bulundu"),
        }
    }

    // A joint stored in the live `PhysicsWorld` resource must be saved AND, on load into a
    // fresh world, have both of its body handles remapped to the newly-spawned entity ids
    // (never left pointing at the old ids) while its break config is preserved.
    #[test]
    fn scene_joint_round_trips_and_remaps_body_handles() {
        use gizmo_math::Vec3;
        use gizmo_physics_rigid::world::PhysicsWorld;
        use gizmo_physics_rigid::BodyHandle;

        let registry = crate::registry::default_scene_registry();
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        let a = world.spawn();
        world.add_component(a, EntityName::new("BodyA"));
        let b = world.spawn();
        world.add_component(b, EntityName::new("BodyB"));
        {
            let mut pw = world
                .try_get_resource_mut::<PhysicsWorld>()
                .expect("PhysicsWorld resource");
            pw.joints.push(
                Joint::fixed(
                    BodyHandle::from_id(a.id()),
                    BodyHandle::from_id(b.id()),
                    Vec3::ZERO,
                    Vec3::ZERO,
                )
                .with_break_force(123.0, 456.0),
            );
        }

        let path = std::env::temp_dir()
            .join("gizmo_scene_joint_remap_test.ron")
            .to_string_lossy()
            .into_owned();
        SceneData::save(&world, &path, &registry).expect("save başarısız");

        let mut loaded = World::new();
        loaded.insert_resource(PhysicsWorld::new());
        SceneData::load_into(&path, &mut loaded, &registry).expect("load başarısız");
        let _ = std::fs::remove_file(&path);

        let find = |w: &World, want: &str| -> Entity {
            let names = w.query::<&EntityName>();
            w.iter_alive_entities()
                .into_iter()
                .find(|&id| names.get(id).map(|n| n.0.as_str()) == Some(want))
                .unwrap_or_else(|| panic!("{want} yüklenmedi"))
        };
        let new_a = find(&loaded, "BodyA");
        let new_b = find(&loaded, "BodyB");

        let pw = loaded
            .try_get_resource::<PhysicsWorld>()
            .expect("PhysicsWorld resource yüklendi");
        assert_eq!(pw.joints.len(), 1, "joint round-trip'te kayboldu");
        let j = &pw.joints[0];
        assert_eq!(
            j.entity_a.id(),
            new_a.id(),
            "entity_a yeni id'ye remap edilmeli"
        );
        assert_eq!(
            j.entity_b.id(),
            new_b.id(),
            "entity_b yeni id'ye remap edilmeli"
        );
        assert_eq!(j.break_force, 123.0, "break_force korunmalı");
        assert_eq!(j.break_torque, 456.0, "break_torque korunmalı");
    }

    // Error path: loading a path that doesn't exist must surface as `SceneError::Io`
    // (the file read failure), not a panic and not a misclassified parse error.
    #[test]
    fn load_into_missing_file_returns_io_error() {
        let registry = crate::registry::default_scene_registry();
        let mut world = World::new();
        let missing = std::env::temp_dir()
            .join("gizmo_scene_definitely_missing_file_9e3.ron")
            .to_string_lossy()
            .into_owned();
        let _ = std::fs::remove_file(&missing); // ensure absent
        let err = SceneData::load_into(&missing, &mut world, &registry).unwrap_err();
        assert!(
            matches!(err, SceneError::Io(_)),
            "missing file must be an Io error"
        );
    }

    /// A scene (and a prefab) in a mounted pack — the browser's and an APK's only file system —
    /// loads as one on disk does.
    #[test]
    fn a_scene_in_a_mounted_pack_loads() {
        let registry = crate::registry::default_scene_registry();
        let scene = "gizmo-scene-mounted/level.scene";
        gizmo_core::vfs::mount_file(
            scene,
            br#"(version: 1, entities: [(original_id: 1, name: Some("crate"), mesh_source: Some("cube"), material_source: None)])"#
                .to_vec(),
        );
        let mut world = World::new();
        SceneData::load_into(scene, &mut world, &registry).expect("the mounted scene loads");
        let names: Vec<String> = world
            .query::<&EntityName>()
            .iter()
            .map(|n| n.0.clone())
            .collect();
        assert_eq!(names, ["crate"]);

        let prefab = "gizmo-scene-mounted/thing.prefab";
        let text = PrefabData {
            version: CURRENT_SCENE_VERSION,
            root_id: 1,
            joints: Vec::new(),
            entities: SceneData::from_ron_str(
                r#"(version: 1, entities: [(original_id: 1, name: Some("thing"), mesh_source: None, material_source: None)])"#,
            )
            .expect("the scene parses")
            .entities,
        };
        gizmo_core::vfs::mount_file(
            prefab,
            ron::ser::to_string(&text)
                .expect("the prefab writes")
                .into_bytes(),
        );
        let root = SceneData::load_prefab(prefab, None, &mut world, &registry)
            .expect("the mounted prefab loads");
        assert!(root.is_some());
    }

    // Error path: a file that exists but contains garbage RON must surface as
    // `SceneError::Parse`, distinguishing a corrupt scene from a missing one.
    #[test]
    fn load_into_malformed_ron_returns_parse_error() {
        let registry = crate::registry::default_scene_registry();
        let mut world = World::new();
        let path = std::env::temp_dir()
            .join("gizmo_scene_malformed_test.ron")
            .to_string_lossy()
            .into_owned();
        std::fs::write(&path, b"this is not valid ron @@@ {{{").expect("write temp");
        let err = SceneData::load_into(&path, &mut world, &registry).unwrap_err();
        let _ = std::fs::remove_file(&path);
        assert!(
            matches!(err, SceneError::Parse(_)),
            "garbage RON must be a Parse error"
        );
    }

    // Name lookup helpers (the script/editor query surface): exact-match hit, miss returns
    // `None`, and `entity_names` enumerates every named entity.
    #[test]
    fn find_entity_by_name_and_entity_names_enumerate_named_entities() {
        let mut world = World::new();
        let a = world.spawn();
        world.add_component(a, EntityName::new("Alpha"));
        let b = world.spawn();
        world.add_component(b, EntityName::new("Beta"));

        assert_eq!(SceneData::find_entity_by_name(&world, "Beta"), Some(b));
        assert_eq!(SceneData::find_entity_by_name(&world, "Alpha"), Some(a));
        assert_eq!(
            SceneData::find_entity_by_name(&world, "Missing"),
            None,
            "a name with no match must return None"
        );

        let names = SceneData::entity_names(&world);
        assert_eq!(names.len(), 2);
        assert!(names.iter().any(|(id, n)| *id == a && n == "Alpha"));
        assert!(names.iter().any(|(id, n)| *id == b && n == "Beta"));
    }
}

#[cfg(test)]
mod asset_identity_tests {
    use super::{AssetIdentity, EntityData, MaterialData, NoAssetIdentity, SceneData};
    use std::collections::HashMap;

    /// A registry stub: exactly the two lookups the trait names, from a fixed table.
    struct Registry {
        by_path: HashMap<String, String>,
        by_uuid: HashMap<String, String>,
    }

    impl Registry {
        /// `entries` are (current path, uuid) — the shape a scan produces.
        fn new(entries: &[(&str, &str)]) -> Self {
            Self {
                by_path: entries
                    .iter()
                    .map(|(p, u)| (p.to_string(), u.to_string()))
                    .collect(),
                by_uuid: entries
                    .iter()
                    .map(|(p, u)| (u.to_string(), p.to_string()))
                    .collect(),
            }
        }
    }

    impl AssetIdentity for Registry {
        fn uuid_for_path(&self, path: &str) -> Option<String> {
            self.by_path.get(path).cloned()
        }
        fn path_for_uuid(&self, uuid: &str) -> Option<String> {
            self.by_uuid.get(uuid).cloned()
        }
    }

    fn scene_with(mesh: &str, texture: &str) -> SceneData {
        let e = EntityData {
            original_id: 1,
            mesh_source: Some(mesh.to_string()),
            material_source: Some(MaterialData {
                texture_source: Some(texture.to_string()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut scene = SceneData::from_ron_str("(version: 1, entities: [])").expect("empty scene");
        scene.entities.push(e);
        scene
    }

    /// The whole point, in one test: an asset that MOVED is still found.
    ///
    /// Save with the asset at its old path, move the file (the registry now reports the new
    /// location for the same UUID), load — and the scene points at the new path. Without the
    /// identity stamp the reference would be exactly as stale as the path it was written from.
    /// **A soft-deleted entity is not saved.** The editor marks a delete (`IsDeleted`) and sweeps
    /// it seconds later; a save in between wrote the entity, and the marker not being scene data,
    /// it came back undeleted.
    #[test]
    fn a_soft_deleted_entity_is_not_saved() {
        let mut world = gizmo_core::World::new();
        let kept = world.spawn();
        world.add_component(kept, gizmo_core::EntityName::new("kept"));
        let gone = world.spawn();
        world.add_component(gone, gizmo_core::EntityName::new("gone"));
        world.add_component(gone, gizmo_core::component::IsDeleted);
        let registry = crate::registry::default_scene_registry();
        let ids = vec![kept, gone];
        let data = SceneData::serialize_entities(&world, ids, &registry);
        let names: Vec<Option<String>> = data.iter().map(|e| e.name.clone()).collect();
        assert_eq!(names, vec![Some("kept".to_string())]);
    }

    #[test]
    fn a_moved_asset_is_found_again_by_identity() {
        let at_save = Registry::new(&[
            (
                "demo/assets/old/tree.obj",
                "11111111-1111-1111-1111-111111111111",
            ),
            (
                "demo/assets/old/bark.png",
                "22222222-2222-2222-2222-222222222222",
            ),
        ]);
        let mut scene = scene_with("demo/assets/old/tree.obj", "demo/assets/old/bark.png");
        assert_eq!(
            scene.stamp_asset_identity(&at_save),
            2,
            "both references gained an identity"
        );

        // The file moved with its sidecar; a fresh scan reports the new path for the same UUID.
        let at_load = Registry::new(&[
            (
                "demo/assets/props/tree.obj",
                "11111111-1111-1111-1111-111111111111",
            ),
            (
                "demo/assets/props/bark.png",
                "22222222-2222-2222-2222-222222222222",
            ),
        ]);
        assert_eq!(scene.repair_asset_paths(&at_load), 2);
        assert_eq!(
            scene.entities[0].mesh_source.as_deref(),
            Some("demo/assets/props/tree.obj")
        );
        assert_eq!(
            scene.entities[0]
                .material_source
                .as_ref()
                .unwrap()
                .texture_source
                .as_deref(),
            Some("demo/assets/props/bark.png")
        );
    }

    /// The sub-asset half, and the reason it was open: a mesh INSIDE a `.glb` is referred to by
    /// `gltf_mesh_<path>_<node>_p<n>`, which is not a path — so the registry answered `None`, the
    /// reference gained no identity at all, and a moved `.glb` took its meshes with it.
    #[test]
    fn a_mesh_inside_a_moved_gltf_file_is_found_again() {
        let at_save = Registry::new(&[(
            "demo/assets/old/car.glb",
            "33333333-3333-3333-3333-333333333333",
        )]);
        let mut scene = scene_with(
            "gltf_mesh_demo/assets/old/car.glb_Body_p0",
            "demo/assets/old/paint.png",
        );
        assert_eq!(
            scene.stamp_asset_identity(&at_save),
            1,
            "the sub-mesh must gain the FILE's identity; before this it gained none"
        );

        let at_load = Registry::new(&[(
            "demo/assets/vehicles/car.glb",
            "33333333-3333-3333-3333-333333333333",
        )]);
        assert_eq!(scene.repair_asset_paths(&at_load), 1);
        assert_eq!(
            scene.entities[0].mesh_source.as_deref(),
            Some("gltf_mesh_demo/assets/vehicles/car.glb_Body_p0"),
            "the repair must REWRITE the key around the new path — replacing it with the path \
             would turn `the Body mesh in car.glb` into `car.glb`, which the loader reads as an \
             OBJ path and fails to load"
        );
    }

    /// Underscores are the normal case on both sides of the split, which is why the parse is made
    /// at the file extension rather than at a separator.
    #[test]
    fn a_sub_mesh_key_survives_underscores_in_both_halves() {
        let at_save = Registry::new(&[(
            "assets/sports_car.glb",
            "44444444-4444-4444-4444-444444444444",
        )]);
        let mut scene = scene_with(
            "gltf_mesh_assets/sports_car.glb_wheel_front_left_p2",
            "t.png",
        );
        assert_eq!(scene.stamp_asset_identity(&at_save), 1);

        let at_load = Registry::new(&[(
            "assets/cars/sports_car.glb",
            "44444444-4444-4444-4444-444444444444",
        )]);
        scene.repair_asset_paths(&at_load);
        assert_eq!(
            scene.entities[0].mesh_source.as_deref(),
            Some("gltf_mesh_assets/cars/sports_car.glb_wheel_front_left_p2"),
            "the sub-asset name must come through untouched"
        );
    }

    /// `.gltf` as well as `.glb` — the extension is what the split is made at, so both have to be
    /// found, and a `.gltf` key must not be cut at the `.glb` its own extension contains.
    #[test]
    fn a_gltf_key_is_split_at_its_own_extension() {
        let at_save = Registry::new(&[("a/scene.gltf", "55555555-5555-5555-5555-555555555555")]);
        let mut scene = scene_with("gltf_mesh_a/scene.gltf_Mesh_p0", "t.png");
        assert_eq!(scene.stamp_asset_identity(&at_save), 1);
        let at_load = Registry::new(&[("b/scene.gltf", "55555555-5555-5555-5555-555555555555")]);
        scene.repair_asset_paths(&at_load);
        assert_eq!(
            scene.entities[0].mesh_source.as_deref(),
            Some("gltf_mesh_b/scene.gltf_Mesh_p0")
        );
    }

    /// A scene whose assets sat still is byte-identical after a repair pass — the fallback must
    /// not rewrite paths for its own sake.
    #[test]
    fn nothing_moves_when_nothing_moved() {
        let reg = Registry::new(&[(
            "demo/assets/tree.obj",
            "11111111-1111-1111-1111-111111111111",
        )]);
        let mut scene = scene_with("demo/assets/tree.obj", "demo/assets/bark.png");
        scene.stamp_asset_identity(&reg);
        let before = scene.to_ron_string().expect("encode");
        assert_eq!(scene.repair_asset_paths(&reg), 0);
        assert_eq!(scene.to_ron_string().expect("encode"), before);
    }

    /// An unknown identity leaves the path alone. This is the case a game that ships without
    /// sidecars is in on every load, so it must be a no-op and not an error.
    #[test]
    fn an_unknown_identity_leaves_the_path_alone() {
        let mut scene = scene_with("demo/assets/tree.obj", "demo/assets/bark.png");
        scene.entities[0].mesh_uuid = Some("99999999-9999-9999-9999-999999999999".into());
        assert_eq!(scene.repair_asset_paths(&Registry::new(&[])), 0);
        assert_eq!(
            scene.entities[0].mesh_source.as_deref(),
            Some("demo/assets/tree.obj")
        );
        // And the identity-blind resolver is the same no-op, which is what `save`/`load_into` use.
        assert_eq!(scene.repair_asset_paths(&NoAssetIdentity), 0);
        assert_eq!(scene.stamp_asset_identity(&NoAssetIdentity), 0);
    }

    /// **Version 1 → 2: a saved camera keeps looking where it looked.** Its aim was the `yaw`/
    /// `pitch` in its `Camera` text, in world space; it becomes its `Transform`'s rotation —
    /// through its parent's rotation for one under a turned parent — and the rest of the
    /// transform stays.
    #[test]
    fn an_old_camera_s_yaw_and_pitch_become_its_rotation() {
        use gizmo_math::{Quat, Vec3};
        use gizmo_physics_core::components::Transform;
        let old = r#"(version: 1, entities: [
            (original_id: 1, components: {
                "Camera": "(fov:1.0,near:0.1,far:100.0,yaw:0.0,pitch:-0.3,exposure:1.0,primary:true,projection:Perspective)",
                "Transform": "(position:(-7.0,3.0,0.0),rotation:(0.0,0.0,0.0,1.0),scale:(1.0,1.0,1.0))",
            }),
            (original_id: 2, components: {
                "Transform": "(position:(0.0,0.0,0.0),rotation:(0.0,0.38268346,0.0,0.9238795),scale:(1.0,1.0,1.0))",
            }),
            (original_id: 3, parent_id: Some(2), components: {
                "Camera": "(fov:1.0,near:0.1,far:100.0,yaw:2.0,pitch:0.4,exposure:1.0,primary:false)",
            }),
            (original_id: 4, components: {
                "Camera": "(fov:1.0,near:0.1,far:100.0,exposure:1.0,primary:false)",
                "Transform": "(position:(0.0,0.0,0.0),rotation:(0.0,0.0,0.0,1.0),scale:(1.0,1.0,1.0))",
            }),
        ])"#;
        let scene = SceneData::from_ron_str(old).expect("a version-1 scene loads");
        assert_eq!(scene.version, crate::scene::CURRENT_SCENE_VERSION);
        let transform = |id: u32| -> Transform {
            let e = scene.entities.iter().find(|e| e.original_id == id).unwrap();
            ron::from_str(e.components.get("Transform").expect("a transform")).unwrap()
        };
        // `Camera::forward_from` — where the old fields pointed.
        let forward = |yaw: f32, pitch: f32| {
            Vec3::new(
                yaw.cos() * pitch.cos(),
                pitch.sin(),
                yaw.sin() * pitch.cos(),
            )
        };
        let root = transform(1);
        assert_eq!(
            root.position,
            Vec3::new(-7.0, 3.0, 0.0),
            "the position stays"
        );
        assert!(
            (root.rotation * Vec3::NEG_Z - forward(0.0, -0.3)).length() < 1e-5,
            "{:?}",
            root.rotation * Vec3::NEG_Z
        );
        assert!((root.rotation * Vec3::X).y.abs() < 1e-5, "no roll");
        // Under a parent turned 45° about Y: the world aim is what the fields said.
        let parent = transform(2).rotation;
        let child = transform(3).rotation;
        assert!(((parent * child) * Vec3::NEG_Z - forward(2.0, 0.4)).length() < 1e-5);
        // A camera written without the fields keeps its rotation.
        assert_eq!(transform(4).rotation, Quat::IDENTITY);
    }

    /// A scene written before the fields existed loads with `None` and is untouched by both passes.
    #[test]
    fn a_scene_without_the_fields_still_loads() {
        let old = "(version: 1, entities: [(original_id: 7, name: Some(\"Crate\"), \
                   mesh_source: Some(\"demo/assets/tree.obj\"), material_source: None, \
                   parent_id: None, components: {})])";
        let mut scene = SceneData::from_ron_str(old).expect("a pre-identity scene must still load");
        assert_eq!(scene.entities[0].mesh_uuid, None);
        assert_eq!(
            scene.entities[0].mesh_source.as_deref(),
            Some("demo/assets/tree.obj")
        );
        assert_eq!(scene.repair_asset_paths(&Registry::new(&[])), 0);
    }

    /// **A prefab is the reusable unit, and it was the one thing identity did not cover.**
    ///
    /// End to end through the files: save a prefab while the model sits at its old path, move the
    /// model (a fresh scan reports the new path for the same UUID), load the prefab — and the
    /// entity it spawns points at where the model is now. Before `save_prefab` learned to stamp,
    /// the reference was exactly as stale as the path it was written from, so a moved model broke
    /// every prefab built on it while a *scene* referencing the same file repaired itself.
    #[test]
    fn a_prefab_whose_model_moved_is_still_loadable() {
        use gizmo_core::component::MeshSource;
        use gizmo_core::World;

        let registry = gizmo_core::registry::ComponentRegistry::new();
        let mut world = World::new();
        let root = world.spawn();
        world.add_component(root, MeshSource("demo/assets/old/tree.obj".to_string()));

        let at_save = Registry::new(&[(
            "demo/assets/old/tree.obj",
            "33333333-3333-3333-3333-333333333333",
        )]);
        let path =
            std::env::temp_dir().join(format!("gizmo_prefab_id_{}.prefab", std::process::id()));
        let path = path.to_string_lossy().to_string();
        SceneData::save_prefab_with_identity(&world, root, &path, &registry, &at_save)
            .expect("save");

        let written = std::fs::read_to_string(&path).expect("the prefab is on disk");
        assert!(
            written.contains("33333333-3333-3333-3333-333333333333"),
            "the prefab must record what it references, not only where it was: {written}"
        );

        // The model moved with its sidecar.
        let at_load = Registry::new(&[(
            "demo/assets/props/tree.obj",
            "33333333-3333-3333-3333-333333333333",
        )]);
        let mut loaded = World::new();
        let new_root =
            SceneData::load_prefab_with_identity(&path, None, &mut loaded, &registry, &at_load)
                .expect("load")
                .expect("a root came back");
        let _ = std::fs::remove_file(&path);

        let sources = loaded.query::<&MeshSource>();
        assert_eq!(
            sources.get(new_root).map(|m| m.0.clone()).as_deref(),
            Some("demo/assets/props/tree.obj"),
            "the instance must point at where the model is now"
        );
    }

    /// The identity-blind entry points still exist and still behave: a prefab saved without a
    /// resolver records nothing, which is what every prefab in the tree already looks like.
    #[test]
    fn a_prefab_saved_without_a_resolver_records_no_identity() {
        use gizmo_core::component::MeshSource;
        use gizmo_core::World;

        let registry = gizmo_core::registry::ComponentRegistry::new();
        let mut world = World::new();
        let root = world.spawn();
        world.add_component(root, MeshSource("demo/assets/old/tree.obj".to_string()));

        let path =
            std::env::temp_dir().join(format!("gizmo_prefab_noid_{}.prefab", std::process::id()));
        let path = path.to_string_lossy().to_string();
        SceneData::save_prefab(&world, root, &path, &registry).expect("save");
        let written = std::fs::read_to_string(&path).expect("the prefab is on disk");
        let _ = std::fs::remove_file(&path);

        assert!(
            written.contains("demo/assets/old/tree.obj"),
            "the path is written as before"
        );
        assert!(
            !written.contains("mesh_uuid: Some("),
            "no resolver, no identity — `NoAssetIdentity` answers None to everything"
        );
    }
}

#[cfg(test)]
mod of_entities_tests {
    use super::*;
    use gizmo_math::Vec3;
    use gizmo_physics_core::{Collider, Transform};
    use gizmo_physics_rigid::components::{RigidBody, Velocity};
    use gizmo_physics_rigid::joints::Joint;
    use gizmo_physics_rigid::world::PhysicsWorld;
    use gizmo_physics_rigid::BodyHandle;

    fn body(world: &mut World, x: f32) -> Entity {
        let e = world.spawn();
        world.add_component(e, Transform::new(Vec3::new(x, 1.0, 0.0)));
        world.add_component(e, RigidBody::new(1.0, true));
        world.add_component(e, Velocity::default());
        world.add_component(e, Collider::sphere(0.5));
        e
    }

    /// Part of a world round-trips through a RON string — the part's entities, and the joints
    /// between them, re-pointed at the bodies' new ids; a joint reaching outside the part stays
    /// behind.
    #[test]
    fn a_part_of_the_world_round_trips_with_the_joints_inside_it() {
        let registry = crate::registry::default_scene_registry();
        let mut world = World::new();
        world.insert_resource(PhysicsWorld::new());
        let ids: Vec<Entity> = (0..4).map(|i| body(&mut world, i as f32 * 2.0)).collect();
        {
            let mut pw = world.get_resource_mut::<PhysicsWorld>().unwrap();
            let h = |i: usize| BodyHandle::from_id(ids[i].id());
            pw.joints
                .push(Joint::rope(h(0), h(1), Vec3::ZERO, Vec3::ZERO, 2.5));
            pw.joints
                .push(Joint::rope(h(1), h(3), Vec3::ZERO, Vec3::ZERO, 4.5));
        }
        let part = SceneData::of_entities(&world, ids[..3].to_vec(), &registry);
        assert_eq!(part.entities.len(), 3);
        assert_eq!(
            part.joints.len(),
            1,
            "the 1–3 joint reaches outside the part"
        );
        let ron = part.to_ron_string().unwrap();

        let mut fresh = World::new();
        fresh.insert_resource(PhysicsWorld::new());
        let _offset = fresh.spawn(); // so the new ids differ from the saved ones
        let map = SceneData::from_ron_str(&ron)
            .unwrap()
            .instantiate(&mut fresh, &registry);
        assert_eq!(map.len(), 3);
        let xs: Vec<f32> = {
            let ts = fresh.query::<&Transform>();
            let mut v: Vec<f32> = map
                .values()
                .filter_map(|&id| ts.get(id).map(|t| t.position.x))
                .collect();
            v.sort_by(f32::total_cmp);
            v
        };
        assert_eq!(xs, vec![0.0, 2.0, 4.0]);
        let pw = fresh.get_resource::<PhysicsWorld>().unwrap();
        assert_eq!(pw.joints.len(), 1);
        let j = &pw.joints[0];
        assert_eq!(
            (j.entity_a.id(), j.entity_b.id()),
            (map[&ids[0].id()].id(), map[&ids[1].id()].id()),
            "the joint still names the saved ids"
        );
    }
}
