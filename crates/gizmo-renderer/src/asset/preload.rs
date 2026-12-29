//! Models made ready while the game runs on, and given back when it is done with them.
//!
//! A [`GltfModel`](crate::gltf_model::GltfModel) is imported in the frame that first asks for it: the
//! file read, its images decoded, its meshes and textures sent to the GPU, all before that frame is
//! drawn. For a fish that is nothing; for a level it is a second in which the game stands still. And
//! what was imported stayed imported, so a game that goes from level to level kept every one of them.
//!
//! [`ModelPreloads`], a resource, is for both:
//!
//! ```ignore
//! world.insert_resource(ModelPreloads::default());
//! // Well before the door:
//! world.resource_mut::<ModelPreloads>().request("assets/level_2.glb");
//! // Each frame, at the door:
//! if world.resource::<ModelPreloads>().is_ready("assets/level_2.glb") {
//!     world.spawn_bundle((Transform::default(), GltfModel::new("assets/level_2.glb")));
//! }
//! // Once level 1's entities are despawned:
//! world.resource_mut::<ModelPreloads>().release("assets/level_1.glb");
//! ```
//!
//! The whole import is done on another thread, the upload with it. A `GltfModel` that names a file still
//! on its way waits for it rather than importing it again.
//!
//! A browser has no such thread. There the import takes a little of every frame until it is through
//! ([`ModelPreloads::over_frames`]): an image, a mesh, and back to the game. It takes that much longer, so
//! ask that much sooner.

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gizmo_core::World;

use super::pace::{at_once, slice, Pace};
use super::AssetManager;

/// Where a requested model is ([`ModelPreloads::state`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PreloadState {
    /// Being read, or waiting its turn.
    Loading,
    /// In the cache: a `GltfModel` of it is built without reading the file.
    Ready,
    /// It would not load; the log has why.
    Failed,
}

/// What an import makes: an asset manager holding the one model, or `None` when it failed.
type Made = Option<Box<AssetManager>>;

/// Where a worker leaves it.
type Finished = Arc<Mutex<Option<Made>>>;

/// An import under way.
enum Work {
    /// On a thread of its own.
    Aside(Finished),
    /// A slice of each frame. (The lock is never contended: it makes a resource of the future.)
    Sliced(Mutex<Pin<Box<dyn Future<Output = Made> + Send>>>, Pace),
}

/// What an import takes of a frame where there is no thread for it.
const SLICE: Duration = Duration::from_millis(4);

/// The models a game wants before it needs them, and those it no longer does — a resource. See the
/// [module docs](self).
pub struct ModelPreloads {
    states: HashMap<String, PreloadState>,
    queue: VecDeque<String>,
    /// The one being imported: one at a time, so that a level's files share a core, not take them all.
    working: Option<(String, Work)>,
    releasing: HashSet<String>,
    slice: Option<Duration>,
}

impl Default for ModelPreloads {
    fn default() -> Self {
        Self {
            states: HashMap::new(),
            queue: VecDeque::new(),
            working: None,
            releasing: HashSet::new(),
            slice: cfg!(target_arch = "wasm32").then_some(SLICE),
        }
    }
}

impl ModelPreloads {
    /// Imports in the frames themselves, `budget` of each, and not on a thread. In a browser it is always
    /// so, 4 ms unless this says otherwise; elsewhere it is for seeing what a browser will do.
    ///
    /// The budget is looked at between parts, and a frame can go over it by the longest of them. A browser
    /// decodes a file's large images itself, aside from the frames, where it has WebCodecs' `ImageDecoder` and
    /// the page is served securely; elsewhere an image is one part, and the largest is the longest.
    #[must_use]
    pub fn over_frames(mut self, budget: Duration) -> Self {
        self.slice = Some(budget);
        self
    }

    /// Asks for the model at `path`, as a `GltfModel` would name it. Asking again changes nothing; one
    /// that failed is tried again.
    pub fn request(&mut self, path: impl Into<String>) {
        let path = path.into();
        self.releasing.remove(&path);
        if matches!(
            self.states.get(&path),
            Some(PreloadState::Loading | PreloadState::Ready)
        ) {
            return;
        }
        self.states.insert(path.clone(), PreloadState::Loading);
        self.queue.push_back(path);
    }

    /// Where `path` is, or `None` when it was not asked for or has been released.
    #[must_use]
    pub fn state(&self, path: &str) -> Option<PreloadState> {
        self.states.get(path).copied()
    }

    /// Whether `path` can be placed without a wait.
    #[must_use]
    pub fn is_ready(&self, path: &str) -> bool {
        self.state(path) == Some(PreloadState::Ready)
    }

    /// Gives `path` back, requested here or not: the engine forgets the file, and its meshes and
    /// textures (and a crowd's baked poses) leave the GPU with the last entity drawn with them.
    pub fn release(&mut self, path: impl Into<String>) {
        let path = path.into();
        self.states.remove(&path);
        self.queue.retain(|p| *p != path);
        self.releasing.insert(path);
    }
}

/// Whether `path` is on its way, so that a `GltfModel` of it should wait.
#[must_use]
pub fn on_its_way(world: &World, path: &str) -> bool {
    world
        .get_resource::<ModelPreloads>()
        .is_some_and(|p| p.state(path) == Some(PreloadState::Loading))
}

/// Takes in what the worker has finished, starts it on the next, and lets go of what was released. Part
/// of every frame the engine prepares, before models are built.
pub fn step_model_preloads(world: &mut World, renderer: &crate::Renderer) {
    let released = step(world, renderer);
    if released.is_empty() {
        return;
    }
    // A crowd's poses were baked from the file, and go with it.
    if let Some(mut bakes) = world.get_resource_mut::<crate::crowd::CrowdBakes>() {
        bakes.0.retain(|path, _| !released.contains(path));
    }
}

/// [`step_model_preloads`], and the files it let go of.
fn step(world: &mut World, renderer: &crate::Renderer) -> HashSet<String> {
    let Some(mut preloads) = world.get_resource_mut::<ModelPreloads>() else {
        return HashSet::new();
    };
    let preloads = &mut *preloads;
    let budget = preloads.slice.unwrap_or(SLICE);
    let finished = match &mut preloads.working {
        Some((_, Work::Aside(slot))) => collect(slot),
        Some((path, Work::Sliced(..))) if preloads.releasing.contains(path) => Some(None),
        Some((_, Work::Sliced(work, pace))) => {
            let work = work
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            slice(work.as_mut(), pace, budget)
        }
        None => None,
    };
    if let Some(made) = finished {
        let path = preloads.working.take().map(|(path, _)| path);
        // (Released while it was being read: what was made is dropped here.)
        if let Some(state) = path.and_then(|path| preloads.states.get_mut(&path)) {
            *state = match made {
                Some(made) => {
                    manager(renderer).absorb(*made);
                    PreloadState::Ready
                }
                None => PreloadState::Failed,
            };
        }
    }
    let released = std::mem::take(&mut preloads.releasing);
    if !released.is_empty() {
        let mut assets = manager(renderer);
        for path in &released {
            assets.release_gltf(path);
        }
        drop(assets);
        give_back();
    }
    if preloads.working.is_none() {
        if let Some(path) = preloads.queue.pop_front() {
            let work = import(renderer, path.clone(), preloads.slice.is_some());
            preloads.working = Some((path, work));
        }
    }
    released
}

/// Returns what a released model leaves free to the system, off the frame's thread. A moment later: the
/// entities that wore the model go in the same frames as it does.
fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let spawned = std::thread::Builder::new()
            .name("gizmo-heap-trim".into())
            .spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(500));
                gizmo_core::heap::trim();
            });
        if let Err(error) = spawned {
            tracing::debug!(%error, "[ModelPreloads] no thread to give memory back on");
        }
    }
}

/// What the worker left in `slot`, or `None` while it is still at it. A worker that panicked leaves
/// nothing and holds the slot no longer: that is a failure, not a wait without end.
fn collect(slot: &Finished) -> Option<Made> {
    // (Asked before looking: a worker leaves its result, then lets go.)
    let alone = Arc::strong_count(slot) == 1;
    let left = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    left.or_else(|| {
        alone.then(|| {
            tracing::warn!("[ModelPreloads] the import died; its model will not load");
            None
        })
    })
}

fn manager(renderer: &crate::Renderer) -> std::sync::RwLockWriteGuard<'_, AssetManager> {
    renderer
        .asset_manager
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Starts importing `path` into a manager of its own, `sliced` or on a thread of its own.
fn import(renderer: &crate::Renderer, path: String, sliced: bool) -> Work {
    let own = manager(renderer).apprentice(&path);
    let (device, queue) = (renderer.device.clone(), renderer.queue.clone());
    let layout = renderer.scene.texture_bind_group_layout.clone();
    if sliced {
        let pace = Pace::sliced();
        let work = make(own, device, queue, layout, path, pace.clone());
        return Work::Sliced(Mutex::new(Box::pin(work)), pace);
    }
    let slot = Finished::default();
    let theirs = slot.clone();
    std::thread::Builder::new()
        .name("gizmo-model-preload".into())
        .spawn(move || {
            let made = at_once(make(own, device, queue, layout, path, Pace::default()));
            *theirs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(made);
            gizmo_core::heap::trim();
        })
        .expect("spawn the model preload thread");
    Work::Aside(slot)
}

/// Imports `path` into `own`.
async fn make(
    mut own: AssetManager,
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    path: String,
    pace: Pace,
) -> Made {
    match own
        .gltf_scene_paced(&device, &queue, &layout, &path, &pace)
        .await
    {
        Ok(_) => {
            // What was written waits in the queue for the next submission: this one, not a frame's.
            queue.submit(std::iter::empty());
            Some(Box::new(own))
        }
        Err(error) => {
            tracing::warn!(path, %error, "[ModelPreloads] the model would not load");
            None
        }
    }
}

impl AssetManager {
    /// A manager to import `path` with: it finds files, and shares textures already on the GPU, as this
    /// one does, and holds nothing else.
    fn apprentice(&self, path: &str) -> Self {
        let mut own = Self::new();
        own.path_to_uuid = self.path_to_uuid.clone();
        own.uuid_to_path = self.uuid_to_path.clone();
        own.gltf_images = self.gltf_images.clone();
        let file = self.resolve_path_from_meta_source(path);
        for name in [Some(path), file.as_deref().ok()].into_iter().flatten() {
            if let Some(bytes) = self.embedded_assets.get(name) {
                own.embedded_assets.insert(name.to_string(), bytes.clone());
            }
        }
        own
    }

    /// Takes in what `other` imported. What this manager already has under a name stays.
    fn absorb(&mut self, other: Self) {
        fn take<K: Eq + std::hash::Hash, V>(into: &mut HashMap<K, V>, from: HashMap<K, V>) {
            for (key, value) in from {
                into.entry(key).or_insert(value);
            }
        }
        take(&mut self.mesh_cache, other.mesh_cache);
        take(&mut self.texture_cache, other.texture_cache);
        take(&mut self.view_cache, other.view_cache);
        take(&mut self.base_colour_views, other.base_colour_views);
        take(&mut self.material_cache, other.material_cache);
        take(&mut self.gltf_scenes, other.gltf_scenes);
        take(&mut self.gltf_images, other.gltf_images);
    }

    /// Whether the glTF file `path` is held, imported.
    #[must_use]
    pub fn holds_gltf(&self, path: &str) -> bool {
        self.gltf_scenes.contains_key(path)
    }

    /// Forgets the glTF file `path`: its scene, its meshes, its textures. What is still drawn with them
    /// holds them itself, and they leave the GPU when the last of that goes.
    pub fn release_gltf(&mut self, path: &str) {
        self.gltf_scenes.remove(path);
        let Ok(file) = self.resolve_path_from_meta_source(path) else {
            return;
        };
        let key = self.get_uuid(&file).map_or(file, |id| id.to_string());
        let image = super::loaders::gltf_image_key(&key, 0);
        let images = image.trim_end_matches('0');
        let gone: Vec<wgpu::Texture> = self
            .view_cache
            .iter()
            .filter(|((name, _), _)| name.starts_with(images))
            .map(|(_, view)| view.texture().clone())
            .collect();
        if !gone.is_empty() {
            self.view_cache
                .retain(|(name, _), _| !name.starts_with(images));
            // (Another file with the same image keeps the texture; only its being shared is forgotten.)
            self.gltf_images
                .retain(|_, image| !gone.contains(image.view.texture()));
        }
        let meshes = format!("gltf_mesh_{key}_");
        self.mesh_cache.retain(|name, _| !name.contains(&meshes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A worker that dies is a failure, not a wait**: a level's door would stay shut for good.
    #[test]
    fn an_import_that_panics_is_a_failure() {
        let slot = Finished::default();
        let theirs = slot.clone();
        assert!(collect(&slot).is_none(), "still at it");
        let died = std::thread::spawn(move || {
            let _held = theirs;
            panic!("a broken file");
        })
        .join();
        assert!(died.is_err());
        assert!(matches!(collect(&slot), Some(None)));
    }

    /// Released before it came in, a model is no longer waited for; asked for again, it is.
    #[test]
    fn a_released_request_is_forgotten() {
        let mut preloads = ModelPreloads::default();
        preloads.request("a.glb");
        preloads.request("a.glb");
        assert_eq!(preloads.queue.len(), 1, "asked twice, read once");
        preloads.release("a.glb");
        assert_eq!(preloads.state("a.glb"), None);
        assert!(preloads.queue.is_empty());
        preloads.request("a.glb");
        assert_eq!(preloads.state("a.glb"), Some(PreloadState::Loading));
        assert!(preloads.releasing.is_empty());
    }
}
