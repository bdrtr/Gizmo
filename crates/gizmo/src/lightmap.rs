//! Baking a scene's lightmaps from its [`World`] in one call: [`bake_lightmaps`].
//!
//! ```ignore
//! world.add_component(floor, LightmapReceiver::new(256, 256));
//! let bake = LightmapBake::new().with_sky(Sky::uniform([0.3, 0.35, 0.4]));
//! let baked = gizmo::lightmap::bake_lightmaps(&mut world, bake, "assets/lightmaps")?;
//! ```
//!
//! The engine's lightmapper ([`gizmo_renderer::lightmap_bake`]) does the tracing; this takes the
//! scene to it. See [`bake_lightmaps`] for what it reads and what it writes.

use std::path::{Path, PathBuf};

use gizmo_core::{Entity, World};
use gizmo_math::{Mat4, Vec3};
use gizmo_physics_core::components::GlobalTransform;
use gizmo_renderer::components::{
    DirectionalLight, LightmapReceiver, Material, MaterialDesc, Mesh, MeshData, MeshRenderer,
    PointLight, ShadowCasting, SpotLight,
};
use gizmo_renderer::lightmap_bake::{BakeLight, BakeMesh, LightmapBake, LightmapError};
use gizmo_renderer::lightmap_uv::{UnwrapError, UnwrapSettings};

/// Why [`bake_lightmaps`] stopped. Nothing in the world is changed when it does.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum BakeWorldError {
    /// The bake itself — a receiver with no second UV set the bake could lay out, a file that would
    /// not write.
    Bake(LightmapError),
    /// A receiver whose mesh the asset loader has not loaded yet — or not yet with the second UV set
    /// it lays out for a receiver (`AssetManager::receiver_mesh`, the frame after the
    /// `LightmapReceiver` is added). Run a frame and bake again.
    NotLoaded {
        /// The receiver.
        entity: Entity,
    },
    /// A receiver made from `MeshData` with no second UV set, which the bake lays out
    /// ([`gizmo_renderer::lightmap_uv::unwrap`]), could not be laid out.
    CannotUnwrap {
        /// The receiver.
        entity: Entity,
        /// Why.
        reason: UnwrapError,
    },
}

impl std::fmt::Display for BakeWorldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bake(e) => e.fmt(f),
            Self::NotLoaded { entity } => write!(
                f,
                "entity {}'s mesh is not loaded with its lightmap UVs yet: the asset loader lays them out on the next frame",
                entity.id()
            ),
            Self::CannotUnwrap { entity, reason } => write!(f, "entity {}'s second UV set could not be laid out: {reason}", entity.id()),
        }
    }
}

impl std::error::Error for BakeWorldError {}

impl From<LightmapError> for BakeWorldError {
    fn from(e: LightmapError) -> Self {
        Self::Bake(e)
    }
}

/// One receiver [`bake_lightmaps`] baked: the entity, the picture it wrote, and the intensity it
/// set beside it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct BakedReceiver {
    /// The entity with the [`LightmapReceiver`].
    pub entity: Entity,
    /// The PNG written, now the material's `maps.lightmap`.
    pub path: PathBuf,
    /// The material's `maps.lightmap_intensity`: the 8-bit image's scale.
    pub intensity: f32,
}

/// Bakes the lightmap of every entity with a [`LightmapReceiver`], writes each into `dir` as a PNG,
/// and sets its material to draw it ([`MaterialMaps::lightmap`](gizmo_renderer::components::MaterialMaps::lightmap)
/// and its intensity, on the `Material` and on the `MaterialDesc`, whichever it has).
///
/// `bake` brings the sky, the settings and any lights only the bake has
/// ([`BakeLight::baked_only`]); the world adds the rest:
///
/// * **What blocks and bounces light:** every mesh that is drawn and casts — a [`Mesh`] with a
///   [`MeshRenderer`] whose shadows are not `Off`, and not hidden — in its material's albedo and
///   emissive (a glowing material is an area light). Under the `physics` feature a body that moves
///   (a `RigidBody` that is not static) is left out: its shadow would stay baked where it was. The
///   material's textures are not read; its constant colour is.
/// * **The lights:** every `DirectionalLight`, `PointLight` and `SpotLight`, placed by their
///   transforms. They are in the scene at run time, so their direct light is added there, every
///   frame — the bake takes only their **bounces**.
/// * **The receivers:** a receiver's mesh needs its second UV set (`Vertex::lightmap_uv`). One made in
///   code (`MeshData`) without one is given one ([`MeshData::with_lightmap_uvs`], at the receiver's
///   resolution) and its `MeshData` replaced, so the loader uploads it again with the UVs. One drawn
///   from a `MeshSource` without one (a file with no `TEXCOORD_1`, a primitive) is laid out by the
///   asset loader the frame after its `LightmapReceiver` is added (`AssetManager::receiver_mesh`);
///   baked before that, or before its mesh is loaded at all, it is [`BakeWorldError::NotLoaded`].
///   Its lightmap is `lightmap_<entity>_<hash>.png` — the hash of the picture, so a bake that changes the light is a
///   new file the renderer loads rather than the one it has cached.
///
/// Placement is where each entity is now, through its parents (`gizmo::systems::world_matrix`), so a
/// scene baked before its first frame is where it will be drawn.
pub fn bake_lightmaps(
    world: &mut World,
    mut bake: LightmapBake,
    dir: impl AsRef<Path>,
) -> Result<Vec<BakedReceiver>, BakeWorldError> {
    let dir = dir.as_ref();
    // What the receivers are laid out at: their size in the world, now.
    crate::systems::sync_lightmap_layout_scales(world);
    let mut receivers = Vec::new();
    let mut unwrapped: Vec<(Entity, MeshData)> = Vec::new();
    {
        // Where it is now, through its parents: a scene baked before its first frame has propagated
        // no `GlobalTransform` yet. An entity with no `Transform` is placed by its `GlobalTransform`.
        let matrix = |e: Entity| -> Option<Mat4> {
            crate::systems::world_matrix(world, e)
                .or_else(|| world.query::<&GlobalTransform>().get(e).map(|g| g.matrix))
        };
        let materials = world.query::<&Material>();
        let descs = world.query::<&MaterialDesc>();
        let hidden = world.query::<&gizmo_core::component::IsHidden>();
        let receiving = world.query::<&LightmapReceiver>();
        let mesh_data = world.query::<&MeshData>();
        let sources = world.query::<&gizmo_core::component::MeshSource>();
        #[cfg(feature = "physics")]
        let bodies = world.query::<&gizmo_physics_rigid::components::RigidBody>();
        let mut meshes: Vec<(Entity, Mesh, MeshRenderer)> = world
            .query::<(Entity, &Mesh, &MeshRenderer)>()
            .iter()
            .map(|(e, m, r)| (e, m.clone(), r.clone()))
            .collect();
        // Entity order, so the bake — and the files it writes — are the same on every run.
        meshes.sort_by_key(|(e, _, _)| e.id());
        for (entity, mesh, renderer) in meshes {
            if renderer.shadows == ShadowCasting::Off || hidden.get(entity).is_some() {
                continue;
            }
            #[cfg(feature = "physics")]
            if bodies.get(entity).is_some_and(|b| !b.is_static()) {
                continue;
            }
            let Some(at) = matrix(entity) else { continue };
            let (albedo, emissive) = match (materials.get(entity), descs.get(entity)) {
                (Some(m), _) => (m.albedo.truncate(), m.emissive),
                (None, Some(d)) => (d.albedo.truncate(), d.emissive),
                (None, None) => (Vec3::splat(0.8), Vec3::ZERO),
            };
            let mut baked = BakeMesh::from_mesh(&mesh, at);
            // Not laid out yet, or laid out at another size than the receiver's now (scaled since):
            // the loader lays it out again on the next frame.
            if let (Some(r), Some(src)) = (receiving.get(entity), sources.get(entity)) {
                let wanted = gizmo_renderer::asset::AssetManager::receiver_key(
                    &src.0,
                    r.width.min(r.height),
                    r.layout_scale,
                );
                let stale = mesh.source.contains("#lightmap_uv:") && mesh.source != wanted;
                if mesh_data.get(entity).is_none() && (mesh.cpu_lightmap.is_none() || stale) {
                    return Err(BakeWorldError::NotLoaded { entity });
                }
            }
            if let Some(r) = receiving.get(entity) {
                // Made in code with no second UV set: laid out here, baked onto, and given back to
                // the entity once the bake has worked, so the loader uploads it with the UVs.
                if mesh.cpu_lightmap.is_none() {
                    if let Some(data) = mesh_data.get(entity).filter(|d| !d.has_lightmap_uvs()) {
                        let settings =
                            UnwrapSettings::default().with_resolution(r.width.min(r.height));
                        let laid_out = data
                            .with_lightmap_uvs(&settings)
                            .map_err(|reason| BakeWorldError::CannotUnwrap { entity, reason })?;
                        baked = BakeMesh::new(laid_out.vertices().to_vec(), at);
                        unwrapped.push((entity, laid_out));
                    }
                }
                baked = baked.receiving(r.width, r.height);
            }
            let baked = baked.with_albedo(albedo).with_emissive(emissive);
            let id = bake.add_mesh(baked);
            if receiving.get(entity).is_some() {
                receivers.push((entity, id));
            }
        }

        // A receiver with no mesh at all has not been loaded: baking without it would leave it out
        // and say nothing.
        if let Some((entity, _)) =
            world
                .query::<(Entity, &LightmapReceiver)>()
                .iter()
                .find(|(e, _)| {
                    !receivers.iter().any(|(r, _)| r == e)
                        && world.query::<&Mesh>().get(*e).is_none()
                })
        {
            return Err(BakeWorldError::NotLoaded { entity });
        }

        let place = |e: Entity| matrix(e).map(|m| m.to_scale_rotation_translation());
        for (e, light) in world.query::<(Entity, &DirectionalLight)>().iter() {
            if let Some((_, rotation, _)) = place(e) {
                bake.add_light(BakeLight::from_directional(light, rotation * Vec3::NEG_Z));
            }
        }
        for (e, light) in world.query::<(Entity, &PointLight)>().iter() {
            if let Some((_, _, position)) = place(e) {
                bake.add_light(BakeLight::from_point(light, position));
            }
        }
        for (e, light) in world.query::<(Entity, &SpotLight)>().iter() {
            if let Some((_, rotation, position)) = place(e) {
                bake.add_light(BakeLight::from_spot(
                    light,
                    position,
                    rotation * Vec3::NEG_Z,
                ));
            }
        }
    }

    let baked = bake.run()?;
    // Every file first, the world after: a bake that cannot write leaves the scene as it was.
    std::fs::create_dir_all(dir)
        .map_err(|e| LightmapError::Write(format!("{}: {e}", dir.display())))?;
    let mut out = Vec::with_capacity(receivers.len());
    for (entity, id) in receivers {
        let Some(map) = baked.get(id) else { continue };
        let (bytes, _) = map.to_rgba8();
        let path = dir.join(format!(
            "lightmap_{}_{:016x}.png",
            entity.id(),
            fnv1a(&bytes)
        ));
        let intensity = map.save_png(&path)?;
        out.push(BakedReceiver {
            entity,
            path,
            intensity,
        });
    }
    for (entity, data) in unwrapped {
        world.add_component(entity, data);
    }
    for b in &out {
        let name = b.path.to_string_lossy().into_owned();
        if let Some(mut m) = world.query_mut::<&mut Material>().get_mut(b.entity) {
            m.maps.lightmap = Some(name.clone());
            m.maps.lightmap_intensity = b.intensity;
        }
        if let Some(mut d) = world.query_mut::<&mut MaterialDesc>().get_mut(b.entity) {
            d.maps.lightmap = Some(name);
            d.maps.lightmap_intensity = b.intensity;
        }
    }
    Ok(out)
}

/// FNV-1a, 64 bits: names a picture by its contents.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

pub use gizmo_renderer::lightmap_bake::{KeptLightmap, KeptLightmaps};

/// What a bake wrote, by name: each of `baked`'s receivers that has an
/// [`EntityName`](gizmo_core::component::EntityName), with its picture, intensity and resolution,
/// under `stamp` — whatever the game uses to tell what the bake was of. Save it beside the pictures
/// ([`KeptLightmaps::save`]) and the level wears them the next run ([`wear_baked`]).
///
/// A receiver with no name, and the second of two with one name, is left out and said: nothing
/// could find it again.
#[must_use]
pub fn keep_baked(world: &World, baked: &[BakedReceiver], stamp: &str) -> KeptLightmaps {
    let names = world.query::<&gizmo_core::component::EntityName>();
    let receivers = world.query::<&LightmapReceiver>();
    let mut kept = KeptLightmaps {
        stamp: stamp.to_string(),
        ..Default::default()
    };
    for b in baked {
        let (Some(name), Some(receiver)) = (names.get(b.entity), receivers.get(b.entity)) else {
            tracing::warn!(
                entity = b.entity.id(),
                "[Lightmap] a baked receiver has no EntityName; its lightmap is not kept by name"
            );
            continue;
        };
        let entry = KeptLightmap {
            file: b.path.to_string_lossy().into_owned(),
            intensity: b.intensity,
            width: receiver.width,
            height: receiver.height,
        };
        if kept.receivers.insert(name.0.clone(), entry).is_some() {
            tracing::warn!(name = %name.0, "[Lightmap] two baked receivers share a name; one lightmap is kept for both");
        }
    }
    kept
}

/// Puts a kept bake back on a world: every entity whose
/// [`EntityName`](gizmo_core::component::EntityName) is in `baked` and that has a `MaterialDesc`
/// gets its [`LightmapReceiver`] (at the resolution it was baked at, so its second UV set is laid
/// out the same) and its material's lightmap and intensity. Returns how many. Compare
/// [`KeptLightmaps::stamp`] first: these are the lightmaps of the level that was baked.
pub fn wear_baked(world: &mut World, baked: &KeptLightmaps) -> usize {
    let wearers: Vec<(Entity, KeptLightmap)> = world
        .query::<(Entity, &gizmo_core::component::EntityName, &MaterialDesc)>()
        .iter()
        .filter_map(|(entity, name, _)| Some((entity, baked.receivers.get(&name.0)?.clone())))
        .collect();
    for (entity, lightmap) in &wearers {
        if let Some(mut desc) = world.query_mut::<&mut MaterialDesc>().get_mut(*entity) {
            desc.maps = desc
                .maps
                .clone()
                .with_lightmap(lightmap.file.clone(), lightmap.intensity);
        }
        world.add_component(
            *entity,
            LightmapReceiver::new(lightmap.width, lightmap.height),
        );
    }
    wearers.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_physics_core::components::Transform;
    use gizmo_renderer::frame_uniforms::Sky;
    use gizmo_renderer::gpu_types::Vertex;
    use gizmo_renderer::lightmap_bake::BakeSettings;
    use std::sync::Arc;

    struct Gpu {
        device: wgpu::Device,
        queue: std::cell::RefCell<Option<wgpu::Queue>>,
        layout: wgpu::BindGroupLayout,
    }

    /// wgpu's noop backend: buffers and bind groups with no GPU.
    fn gpu() -> Gpu {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::NOOP,
            backend_options: wgpu::BackendOptions {
                noop: wgpu::NoopBackendOptions {
                    enable: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("the noop adapter");
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("a noop device");
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[],
        });
        Gpu {
            device,
            queue: std::cell::RefCell::new(Some(queue)),
            layout,
        }
    }

    impl Gpu {
        fn queue(&self) -> wgpu::Queue {
            self.queue.borrow_mut().take().expect("one queue a test")
        }

        fn material(&self) -> Material {
            Material::new(Arc::new(self.device.create_bind_group(
                &wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &self.layout,
                    entries: &[],
                },
            )))
        }
    }

    /// A floor 8 m across, facing up, its second UV set over the whole of it.
    fn floor(with_uv2: bool) -> Vec<Vertex> {
        let corner = |u: f32, v: f32| Vertex {
            position: [-4.0 + u * 8.0, 0.0, -4.0 + v * 8.0],
            normal: [0.0, 1.0, 0.0],
            tex_coords: [u, v],
            lightmap_uv: if with_uv2 { [u, v] } else { [0.0, 0.0] },
            ..Default::default()
        };
        let (a, b, c, d) = (
            corner(0.0, 0.0),
            corner(0.0, 1.0),
            corner(1.0, 1.0),
            corner(1.0, 0.0),
        );
        vec![a, b, c, a, c, d]
    }

    fn spawn(world: &mut World, gpu: &Gpu, mesh: Mesh, at: Transform) -> Entity {
        world.spawn_bundle((
            at,
            GlobalTransform::default(),
            mesh,
            gpu.material(),
            MeshRenderer::new(),
        ))
    }

    fn bake() -> LightmapBake {
        LightmapBake::new()
            .with_sky(Sky::uniform([1.0, 1.0, 1.0]))
            .with_settings(BakeSettings::default().with_samples(64).with_bounces(0))
    }

    fn texel(path: &Path, x: u32, y: u32, intensity: f32) -> f32 {
        let image = image::open(path).expect("the baked lightmap").to_rgba8();
        f32::from(image.get_pixel(x, y)[0]) / 255.0 * intensity
    }

    /// A floor with a cube standing on it, both spawned this frame (no propagation has run): the
    /// receiver's material now names a PNG in which the floor under the cube is dark and the open
    /// floor has the sky — the cube placed by its `Transform`, as it will be drawn.
    #[test]
    fn a_world_bakes_its_receivers_and_their_materials_draw_the_map() {
        let gpu = gpu();
        let dir = std::env::temp_dir().join(format!("gizmo-lightmap-test-{}", std::process::id()));
        let mut world = World::new();
        let ground = spawn(
            &mut world,
            &gpu,
            Mesh::from_vertices(&gpu.device, &floor(true), "floor"),
            Transform::new(Vec3::ZERO),
        );
        world.add_component(ground, LightmapReceiver::new(32, 32));
        // `create_cube` is ±1: half a metre each way, standing on the floor at (2, 0, 2).
        spawn(
            &mut world,
            &gpu,
            gizmo_renderer::asset::AssetManager::create_cube(&gpu.device),
            Transform::new(Vec3::new(2.0, 0.5, 2.0)).with_scale(Vec3::splat(0.5)),
        );
        let baked = bake_lightmaps(&mut world, bake(), &dir).expect("the bake");
        assert_eq!(baked.len(), 1);
        let b = &baked[0];
        assert_eq!(b.entity, ground);
        let material = world.get::<Material>(ground).unwrap();
        assert_eq!(
            material.maps.lightmap.as_deref(),
            Some(b.path.to_string_lossy().as_ref())
        );
        assert_eq!(material.maps.lightmap_intensity, b.intensity);
        // (2, 2) on the floor is texel (24, 24); the far corner (-4, -4) is texel (0, 0).
        let (under, open) = (
            texel(&b.path, 24, 24, b.intensity),
            texel(&b.path, 0, 0, b.intensity),
        );
        eprintln!("under the cube {under}, open floor {open}");
        assert!(
            under < 0.05,
            "the floor under the cube saw the sky: {under}"
        );
        assert!(open > 0.9, "the open floor lost its sky: {open}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// What is not drawn or does not cast is not in the bake: a hidden cube and one whose shadows are
    /// `Off` leave the floor under them lit.
    #[test]
    fn what_casts_no_shadow_bakes_none() {
        let gpu = gpu();
        let dir =
            std::env::temp_dir().join(format!("gizmo-lightmap-test-nocast-{}", std::process::id()));
        let mut world = World::new();
        let ground = spawn(
            &mut world,
            &gpu,
            Mesh::from_vertices(&gpu.device, &floor(true), "floor"),
            Transform::new(Vec3::ZERO),
        );
        world.add_component(ground, LightmapReceiver::new(32, 32));
        let cube = |world: &mut World, x: f32| {
            spawn(
                world,
                &gpu,
                gizmo_renderer::asset::AssetManager::create_cube(&gpu.device),
                Transform::new(Vec3::new(x, 0.5, 2.0)).with_scale(Vec3::splat(0.5)),
            )
        };
        let hidden = cube(&mut world, 2.0);
        world.add_component(hidden, gizmo_core::component::IsHidden);
        let no_shadow = cube(&mut world, -2.0);
        world.add_component(
            no_shadow,
            MeshRenderer::new().with_shadows(ShadowCasting::Off),
        );
        let b = bake_lightmaps(&mut world, bake(), &dir).unwrap().remove(0);
        for x in [24, 8] {
            let t = texel(&b.path, x, 24, b.intensity);
            assert!(
                t > 0.9,
                "texel ({x}, 24) is shadowed by a cube that casts none: {t}"
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A body that moves would leave its shadow baked where it was: a dynamic cube is left out, a
    /// static one is baked.
    #[cfg(feature = "physics")]
    #[test]
    fn a_moving_body_is_not_baked() {
        use gizmo_physics_rigid::components::RigidBody;
        let gpu = gpu();
        let dir =
            std::env::temp_dir().join(format!("gizmo-lightmap-test-bodies-{}", std::process::id()));
        let mut world = World::new();
        let ground = spawn(
            &mut world,
            &gpu,
            Mesh::from_vertices(&gpu.device, &floor(true), "floor"),
            Transform::new(Vec3::ZERO),
        );
        world.add_component(ground, LightmapReceiver::new(32, 32));
        for (x, body) in [
            (2.0, RigidBody::new(1.0, true)),
            (-2.0, RigidBody::new_static()),
        ] {
            let cube = spawn(
                &mut world,
                &gpu,
                gizmo_renderer::asset::AssetManager::create_cube(&gpu.device),
                Transform::new(Vec3::new(x, 0.5, 2.0)).with_scale(Vec3::splat(0.5)),
            );
            world.add_component(cube, body);
        }
        let b = bake_lightmaps(&mut world, bake(), &dir).unwrap().remove(0);
        let (dynamic, fixed) = (
            texel(&b.path, 24, 24, b.intensity),
            texel(&b.path, 8, 24, b.intensity),
        );
        assert!(
            dynamic > 0.9,
            "the dynamic cube's shadow was baked: {dynamic}"
        );
        assert!(fixed < 0.05, "the static cube's shadow was not: {fixed}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A receiver made in code with no second UV set is laid out by the bake: it bakes, its
    /// `MeshData` is replaced by one with the UVs (for the loader to upload), and the floor beside a
    /// cube on it is lit where the sky reaches and dark under the cube.
    #[test]
    fn a_receiver_made_in_code_is_given_its_uvs() {
        let gpu = gpu();
        let dir =
            std::env::temp_dir().join(format!("gizmo-lightmap-test-unwrap-{}", std::process::id()));
        let mut world = World::new();
        let data = MeshData::new(floor(false));
        let ground = spawn(
            &mut world,
            &gpu,
            Mesh::from_vertices(&gpu.device, &data.vertices(), "floor"),
            Transform::new(Vec3::ZERO),
        );
        world.add_component(ground, data);
        world.add_component(ground, LightmapReceiver::new(32, 32));
        spawn(
            &mut world,
            &gpu,
            gizmo_renderer::asset::AssetManager::create_cube(&gpu.device),
            Transform::new(Vec3::new(0.0, 0.5, 0.0)).with_scale(Vec3::splat(0.5)),
        );
        let b = bake_lightmaps(&mut world, bake(), &dir)
            .expect("the bake lays the floor out")
            .remove(0);
        let laid_out = world.get::<MeshData>(ground).unwrap();
        assert!(
            laid_out.has_lightmap_uvs(),
            "the entity's MeshData was not given the UVs"
        );
        // Where the floor's centre and a corner landed in the lightmap.
        let vertices = laid_out.vertices();
        let at = |p: [f32; 3]| {
            let v = vertices.iter().find(|v| v.position == p).unwrap();
            (
                (v.lightmap_uv[0] * 32.0) as u32,
                (v.lightmap_uv[1] * 32.0) as u32,
            )
        };
        let (cx, cy) = at([-4.0, 0.0, -4.0]);
        let image = image::open(&b.path).unwrap().to_rgba8();
        let corner = f32::from(image.get_pixel(cx.min(31), cy.min(31))[0]) / 255.0 * b.intensity;
        assert!(corner > 0.8, "the floor's open corner is {corner}");
        // The floor's middle is under the cube: dark, somewhere inside the chart.
        let all: Vec<f32> = image
            .pixels()
            .map(|p| f32::from(p[0]) / 255.0 * b.intensity)
            .collect();
        assert!(
            all.iter().any(|&t| t < 0.05),
            "nothing under the cube was dark"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A receiver drawn from a `MeshSource` with no second UV set — a primitive here, a glTF without
    /// `TEXCOORD_1` alike — bakes once the loader has run: before, it is `NotLoaded` (without a mesh,
    /// and with its plain one), after, the loader has laid it out and the bake reads those UVs.
    #[test]
    fn a_receiver_from_a_mesh_source_bakes_after_the_loader_lays_it_out() {
        use gizmo_core::component::MeshSource;
        use gizmo_renderer::asset::AssetManager;
        let gpu = gpu();
        let layout = {
            // The material layout is the renderer's; any layout does for the loader's white texture.
            gpu.device
                .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: None,
                    entries: &[
                        wgpu::BindGroupLayoutEntry {
                            binding: 0,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Texture {
                                multisampled: false,
                                view_dimension: wgpu::TextureViewDimension::D2,
                                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            },
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 1,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                            count: None,
                        },
                    ],
                })
        };
        let dir =
            std::env::temp_dir().join(format!("gizmo-lightmap-test-source-{}", std::process::id()));
        let mut world = World::new();
        let ground = world.spawn_bundle((
            Transform::new(Vec3::ZERO),
            GlobalTransform::default(),
            MeshSource("plane_8".into()),
            gpu.material(),
            MeshRenderer::new(),
            LightmapReceiver::new(32, 32),
        ));
        assert_eq!(
            bake_lightmaps(&mut world, bake(), &dir).unwrap_err(),
            BakeWorldError::NotLoaded { entity: ground },
            "no mesh yet"
        );
        // Its plain mesh, as a scene that had it before it became a receiver would have.
        world.add_component(
            ground,
            gizmo_renderer::asset::AssetManager::create_plane(&gpu.device, 8.0),
        );
        assert_eq!(
            bake_lightmaps(&mut world, bake(), &dir).unwrap_err(),
            BakeWorldError::NotLoaded { entity: ground },
            "plain mesh"
        );

        let mut assets = AssetManager::new();
        let queue = gpu.queue();
        gizmo_renderer::asset_loading::run_asset_loading_system(
            &mut world,
            &gpu.device,
            &queue,
            &layout,
            &mut assets,
        );
        let b = bake_lightmaps(&mut world, bake(), &dir)
            .expect("laid out by the loader")
            .remove(0);
        let image = image::open(&b.path).unwrap().to_rgba8();
        let lit = image
            .pixels()
            .filter(|p| f32::from(p[0]) / 255.0 * b.intensity > 0.9)
            .count();
        assert!(
            lit > 32 * 32 / 4,
            "the plane's chart is not lit: {lit} texels"
        );

        // Stretched since: its layout is the old size's, so the bake waits for the loader to lay it
        // out at the new one, and then reads that.
        world
            .query_mut::<&mut Transform>()
            .get_mut(ground)
            .unwrap()
            .scale = Vec3::new(3.0, 1.0, 1.0);
        assert_eq!(
            bake_lightmaps(&mut world, bake(), &dir).unwrap_err(),
            BakeWorldError::NotLoaded { entity: ground },
            "laid out at its old size"
        );
        gizmo_renderer::asset_loading::run_asset_loading_system(
            &mut world,
            &gpu.device,
            &queue,
            &layout,
            &mut assets,
        );
        assert_eq!(
            world
                .get::<gizmo_renderer::components::Mesh>(ground)
                .unwrap()
                .source,
            AssetManager::receiver_key("plane_8", 32, [3.0, 1.0, 1.0])
        );
        bake_lightmaps(&mut world, bake(), &dir).expect("laid out at its new size");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A bake kept by name is worn again by a level built anew: the named receiver's picture,
    /// intensity and resolution go on the entity of that name; a receiver with no name is not kept,
    /// and an entity whose name was not baked is left alone.
    #[test]
    fn a_kept_bake_is_worn_by_the_entities_of_its_names() {
        use gizmo_core::component::EntityName;
        let mut world = World::new();
        let floor = world.spawn_bundle((
            EntityName("floor".into()),
            MaterialDesc::new(),
            LightmapReceiver::new(64, 32),
        ));
        let nameless = world.spawn_bundle((MaterialDesc::new(), LightmapReceiver::new(16, 16)));
        let baked = [
            BakedReceiver {
                entity: floor,
                path: "maps/a.png".into(),
                intensity: 0.5,
            },
            BakedReceiver {
                entity: nameless,
                path: "maps/b.png".into(),
                intensity: 1.0,
            },
        ];
        let kept = keep_baked(&world, &baked, "level-1");
        assert_eq!(kept.stamp, "level-1");
        assert_eq!(kept.receivers.len(), 1, "{:?}", kept.receivers);
        assert_eq!(
            kept.receivers["floor"],
            KeptLightmap {
                file: "maps/a.png".into(),
                intensity: 0.5,
                width: 64,
                height: 32
            }
        );

        // Another run: the level built again by its code, nothing baked on it.
        let mut again = World::new();
        let floor = again.spawn_bundle((EntityName("floor".into()), MaterialDesc::new()));
        let wall = again.spawn_bundle((EntityName("wall".into()), MaterialDesc::new()));
        assert_eq!(wear_baked(&mut again, &kept), 1);
        let desc = again.get::<MaterialDesc>(floor).unwrap();
        assert_eq!(desc.maps.lightmap.as_deref(), Some("maps/a.png"));
        assert_eq!(desc.maps.lightmap_intensity, 0.5);
        let receiver = again.get::<LightmapReceiver>(floor).unwrap();
        assert_eq!((receiver.width, receiver.height), (64, 32));
        assert!(again.get::<LightmapReceiver>(wall).is_none());
        assert!(again
            .get::<MaterialDesc>(wall)
            .unwrap()
            .maps
            .lightmap
            .is_none());
    }

    /// A receiver's layout scale is its size in the world: its own scale times its parents'.
    #[test]
    fn a_receiver_is_given_its_world_scale_to_be_laid_out_at() {
        let mut world = World::new();
        let parent = world.spawn_bundle((Transform::new(Vec3::ZERO).with_scale(Vec3::splat(2.0)),));
        let floor = world.spawn_bundle((
            Transform::new(Vec3::Y).with_scale(Vec3::new(20.0, 0.5, -20.0)),
            LightmapReceiver::new(64, 64),
        ));
        world.add_component(floor, gizmo_core::component::Parent(parent));
        let loose = world.spawn_bundle((LightmapReceiver::new(16, 16),));
        crate::systems::sync_lightmap_layout_scales(&mut world);
        let at = |e: Entity| world.get::<LightmapReceiver>(e).unwrap().layout_scale;
        let s = at(floor);
        assert!(
            (s[0] - 40.0).abs() < 1e-3 && (s[1] - 1.0).abs() < 1e-3 && (s[2] - 40.0).abs() < 1e-3,
            "{s:?}"
        );
        assert_eq!(at(loose), [1.0; 3], "no transform: unstretched");
    }

    /// A receiver whose mesh has no second UV set stops the bake with the error that says so.
    #[test]
    fn a_receiver_without_a_second_uv_set_is_an_error() {
        let gpu = gpu();
        let mut world = World::new();
        let ground = spawn(
            &mut world,
            &gpu,
            Mesh::from_vertices(&gpu.device, &floor(false), "floor"),
            Transform::new(Vec3::ZERO),
        );
        world.add_component(ground, LightmapReceiver::new(8, 8));
        let err = bake_lightmaps(
            &mut world,
            bake(),
            std::env::temp_dir().join("gizmo-lightmap-unused"),
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                BakeWorldError::Bake(LightmapError::NothingCovered { .. })
            ),
            "{err:?}"
        );
        assert!(world
            .get::<Material>(ground)
            .unwrap()
            .maps
            .lightmap
            .is_none());
    }

    /// The scene's lights are placed by their transforms and only bounce: a point light over a
    /// white wall's foot lights the floor beside it through the wall, not directly.
    #[test]
    fn the_scenes_lights_bake_only_their_bounces() {
        let gpu = gpu();
        let dir =
            std::env::temp_dir().join(format!("gizmo-lightmap-test-lights-{}", std::process::id()));
        let lit = |with_wall: bool| {
            let mut world = World::new();
            let ground = spawn(
                &mut world,
                &gpu,
                Mesh::from_vertices(&gpu.device, &floor(true), "floor"),
                Transform::new(Vec3::ZERO),
            );
            world.add_component(ground, LightmapReceiver::new(16, 16));
            if with_wall {
                spawn(
                    &mut world,
                    &gpu,
                    gizmo_renderer::asset::AssetManager::create_cube(&gpu.device),
                    Transform::new(Vec3::new(0.0, 2.0, 4.5)).with_scale(Vec3::new(4.0, 2.0, 0.5)),
                );
            }
            world.spawn_bundle((
                Transform::new(Vec3::new(0.0, 1.0, 2.5)),
                GlobalTransform::default(),
                PointLight::new(Vec3::ONE, 20.0, 10.0),
            ));
            let bake = LightmapBake::new()
                .with_settings(BakeSettings::default().with_samples(64).with_bounces(1));
            let b = bake_lightmaps(&mut world, bake, &dir).unwrap().remove(0);
            let image = image::open(&b.path).unwrap().to_rgba8();
            image.pixels().map(|p| f32::from(p[0])).sum::<f32>() / 255.0 * b.intensity
                / image.pixels().len() as f32
        };
        let (without, with) = (lit(false), lit(true));
        eprintln!("floor without a wall {without}, with one {with}");
        assert!(
            without < 1e-3,
            "the scene's own light was baked directly: {without}"
        );
        assert!(with > 0.01, "the light did not bounce off the wall: {with}");
        std::fs::remove_dir_all(&dir).ok();
    }
}
