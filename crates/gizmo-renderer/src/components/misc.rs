use gizmo_math::Vec3;

/// A terrain surface generated from a greyscale heightmap image.
///
/// The component holds the *recipe*, not the mesh: the path and the three extents are what a scene
/// file stores, and the mesh is rebuilt from them on load. That is why it is `Serialize` while
/// [`Mesh`](super::mesh::Mesh), which owns GPU buffers, is not.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Terrain {
    /// Path to the heightmap image. Its red channel is read as the height, 0 → black, 1 → white.
    pub heightmap_path: String,
    /// The terrain's size along X, in metres.
    pub width: f32,
    /// Its size along Z, in metres.
    pub depth: f32,
    /// What a fully white texel means, in metres above the terrain's origin.
    pub max_height: f32,
}

impl Terrain {
    /// A terrain of the given size, sampled from `heightmap_path`.
    ///
    /// # Panics
    ///
    /// If any of the three extents is zero or negative — a degenerate terrain is a usage error,
    /// and it would otherwise surface as an invisible or infinitely-tall mesh much later.
    pub fn new(heightmap_path: String, width: f32, depth: f32, max_height: f32) -> Self {
        assert!(
            width > 0.0,
            "Kullanım hatası: Terrain width sıfırdan büyük olmalıdır."
        );
        assert!(
            depth > 0.0,
            "Kullanım hatası: Terrain depth sıfırdan büyük olmalıdır."
        );
        assert!(
            max_height > 0.0,
            "Kullanım hatası: Terrain max_height sıfırdan büyük olmalıdır."
        );
        Self {
            heightmap_path,
            width,
            depth,
            max_height,
        }
    }
}

/// Several meshes for one entity, chosen by distance — a level-of-detail group.
///
/// Attach it alongside the entity's own [`Mesh`](super::mesh::Mesh); the group **overrides** that
/// mesh rather than competing with it. See [`LodGroup::pick`], which is the single place both
/// render paths ask which mesh to draw.
#[derive(Clone)]
pub struct LodGroup {
    /// The levels, finest first — [`LodGroup::new`] sorts them by [`LodLevel::max_distance`].
    pub levels: Vec<LodLevel>,
    /// How wide the band around each level's far edge is, in metres, over which it dissolves into the
    /// next, or into nothing after the last. 0 is a hard switch. A band is narrowed to fit between its
    /// neighbours. See [`Self::with_crossfade`].
    pub crossfade: f32,
}

/// How much of a level a frame draws while it crossfades. The two levels of a band split the pixels
/// between them by a screen-space pattern, so no pixel gets both or neither, and nothing needs blending.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LodFade {
    /// The share of the pixels on one side of the pattern, in `(0, 1)`.
    pub edge: f32,
    /// Whether this level is the share below [`Self::edge`], or the rest.
    pub below: bool,
}

impl LodFade {
    /// The share of the pixels it keeps, in `(0, 1)`.
    #[must_use]
    pub fn share(&self) -> f32 {
        if self.below {
            self.edge
        } else {
            1.0 - self.edge
        }
    }
}

/// One level of a [`LodGroup`]: a mesh, and the distance out to which it is used.
#[derive(Clone)]
pub struct LodLevel {
    /// The mesh drawn while the camera is within [`Self::max_distance`].
    pub mesh: super::mesh::Mesh,
    /// The far edge of this level's band, in metres. The band is closed at the top: a camera
    /// exactly this far away still gets this level.
    pub max_distance: f32,
}

impl LodLevel {
    /// A level drawn out to `max_distance` metres.
    ///
    /// # Panics
    ///
    /// If `max_distance` is negative — such a level can never be selected, so it is a silent
    /// invisibility bug rather than a configuration.
    pub fn new(mesh: super::mesh::Mesh, max_distance: f32) -> Self {
        assert!(
            max_distance >= 0.0,
            "Kullanım hatası: LodLevel max_distance negatif olamaz."
        );
        Self { mesh, max_distance }
    }
}

impl LodGroup {
    /// A group over `levels`, sorted into ascending distance order.
    ///
    /// The sort is done here so the selection can stop at the first level that covers a distance,
    /// and so a caller listing its levels coarsest-first still gets correct behaviour.
    ///
    /// # Panics
    ///
    /// If `levels` is empty — an empty group culls at every distance, which reads as the entity
    /// having vanished.
    pub fn new(levels: Vec<LodLevel>) -> Self {
        assert!(
            !levels.is_empty(),
            "Kullanım hatası: LodGroup en az 1 LodLevel içermelidir (Boş liste görünmezlik hatalarına yol açar)."
        );
        let mut levels = levels;
        levels.sort_by(|a, b| a.max_distance.total_cmp(&b.max_distance));
        Self {
            levels,
            crossfade: 0.0,
        }
    }

    /// Builder: dissolve between levels over a band this wide (metres) instead of switching, so a level
    /// change does not pop. Both levels are drawn while in the band. Past the last level's band the
    /// entity is gone, as without this, having faded out instead of vanishing.
    #[must_use]
    pub fn with_crossfade(mut self, metres: f32) -> Self {
        self.crossfade = metres.max(0.0);
        self
    }

    /// What an entity draws this frame: [`Self::pick`] with the crossfade, so one level with no fade, or
    /// the two sides of a band. Empty past the last level. An entity with no group draws its own mesh.
    pub fn pick_faded<'a>(
        group: Option<&'a Self>,
        own_mesh: &'a super::mesh::Mesh,
        distance: f32,
    ) -> [Option<(&'a super::mesh::Mesh, Option<LodFade>)>; 2] {
        let Some(group) = group else {
            return [Some((own_mesh, None)), None];
        };
        // The levels' distances are read where they are: copied into a list first, they were an
        // allocation per object with a group, every collection.
        let levels = &group.levels;
        Self::faded_levels_by(
            levels.len(),
            |i| levels[i].max_distance,
            group.crossfade,
            distance,
        )
        .map(|side| side.map(|(level, fade)| (&group.levels[level].mesh, fade)))
    }

    /// [`Self::pick_faded`] over bare bounds, testable without a GPU.
    /// The distances over which [`pick_faded`](Self::pick_faded) answers what it answers at
    /// `distance`, when that is one level drawn whole: beyond the first number and up to the second.
    /// `None` in a crossfade and past the last level.
    #[must_use]
    pub fn steady_span(&self, distance: f32) -> Option<(f32, f32)> {
        let levels = &self.levels;
        Self::steady_span_by(
            levels.len(),
            |i| levels[i].max_distance,
            self.crossfade,
            distance,
        )
    }

    fn steady_span_by(
        len: usize,
        bound: impl Fn(usize) -> f32,
        crossfade: f32,
        distance: f32,
    ) -> Option<(f32, f32)> {
        let half = |i| Self::half_band(len, &bound, crossfade, i);
        let level = (0..len).find(|&i| distance <= bound(i) + half(i))?;
        let to = match half(level) {
            half if half > 0.0 => bound(level) - half,
            _ => bound(level) + half(level),
        };
        let from = (0..level)
            .map(|i| bound(i) + half(i))
            .fold(f32::NEG_INFINITY, f32::max);
        (distance <= to).then_some((from, to))
    }

    /// Half the width of the crossfade around level `i`'s far edge.
    fn half_band(len: usize, bound: impl Fn(usize) -> f32, crossfade: f32, i: usize) -> f32 {
        let below = if i == 0 {
            f32::INFINITY
        } else {
            bound(i) - bound(i - 1)
        };
        let above = if i + 1 < len {
            bound(i + 1) - bound(i)
        } else {
            f32::INFINITY
        };
        (crossfade * 0.5).min(below * 0.5).min(above * 0.5)
    }

    #[cfg(test)]
    fn faded_levels(
        bounds: &[f32],
        crossfade: f32,
        distance: f32,
    ) -> [Option<(usize, Option<LodFade>)>; 2] {
        Self::faded_levels_by(bounds.len(), |i| bounds[i], crossfade, distance)
    }

    /// [`Self::pick_faded`] over `len` levels whose far bounds `bound` gives.
    fn faded_levels_by(
        len: usize,
        bound: impl Fn(usize) -> f32,
        crossfade: f32,
        distance: f32,
    ) -> [Option<(usize, Option<LodFade>)>; 2] {
        // A band stays between its neighbours: half of it reaches no further than halfway to either.
        let half_band = |i| Self::half_band(len, &bound, crossfade, i);
        let Some(level) = (0..len).find(|&i| distance <= bound(i) + half_band(i)) else {
            return [None, None];
        };
        let half = half_band(level);
        if half <= 0.0 || distance <= bound(level) - half {
            return [Some((level, None)), None];
        }
        // Across the band the outgoing level's share falls from all of the pixels to none.
        let through = (distance - (bound(level) - half)) / (2.0 * half);
        let edge = (1.0 - through).clamp(1.0 / 256.0, 255.0 / 256.0);
        let next = (level + 1 < len).then_some((level + 1, Some(LodFade { edge, below: false })));
        [Some((level, Some(LodFade { edge, below: true }))), next]
    }

    /// The mesh for `distance`, or `None` past the last level (cull).
    pub fn select_mesh(&self, distance: f32) -> Option<&super::mesh::Mesh> {
        self.select_level(distance).map(|i| &self.levels[i].mesh)
    }

    /// Which mesh an entity draws this frame: the LOD level for `distance` if it has a group,
    /// its own [`Mesh`](super::mesh::Mesh) if it does not, and `None` — cull — past the last
    /// level.
    ///
    /// Both render paths ask this question and each answered it inline, in eight lines that had
    /// to agree on all three cases: that a group **overrides** the entity's own mesh rather than
    /// competing with it, and that running off the end of the levels means "do not draw" rather
    /// than "draw the coarsest". They did agree, which is the good case and not a durable one —
    /// `LodGroup` was honoured only by the editor for a long time, so the engine's copy of this
    /// is younger than the feature.
    ///
    /// Takes the distance rather than the positions: the two paths reach the entity's world
    /// translation by different routes (a `GlobalTransform` here, the assembled model matrix
    /// there) and that part is genuinely theirs.
    pub fn pick<'a>(
        group: Option<&'a Self>,
        own_mesh: &'a super::mesh::Mesh,
        distance: f32,
    ) -> Option<&'a super::mesh::Mesh> {
        match group {
            Some(lod) => lod.select_mesh(distance),
            None => Some(own_mesh),
        }
    }

    /// Which level a distance falls in, or `None` past the last one.
    ///
    /// The policy on its own, separated from the mesh it picks. A [`super::mesh::Mesh`] owns
    /// `wgpu::Buffer`s and cannot be built without a device, so [`Self::select_mesh`] is not
    /// testable off a GPU — and this decision is worth testing, because the engine's own render
    /// pass now depends on it: the bounds decide what is drawn, and the `None` decides what is
    /// not drawn at all.
    #[must_use]
    pub fn select_level(&self, distance: f32) -> Option<usize> {
        Self::level_for(self.levels.iter().map(|l| l.max_distance), distance)
    }

    /// [`Self::select_level`] over bare bounds, so it can be tested without a GPU.
    ///
    /// The bounds are ascending — [`Self::new`] sorts them — so the first one the distance is
    /// within is the finest level that still covers it.
    fn level_for(bounds: impl Iterator<Item = f32>, distance: f32) -> Option<usize> {
        bounds
            .enumerate()
            .find(|(_, bound)| distance <= *bound)
            .map(|(i, _)| i)
    }
}

/// Everything a [`LodGroup`] is but its GPU meshes — what a scene saves one as: each level's mesh
/// by the key that builds it again (`Mesh::source`: a primitive with its parameters, a glTF sub-mesh,
/// an OBJ file) and the distance it reaches, and the crossfade. Kept by [`sync_lod_groups`].
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LodGroupDesc {
    /// The levels, nearest first.
    pub levels: Vec<LodLevelDesc>,
    /// See [`LodGroup::crossfade`].
    pub crossfade: f32,
}

/// One level of a [`LodGroupDesc`].
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LodLevelDesc {
    /// The key its mesh is built from.
    pub mesh: String,
    /// See [`LodLevel::max_distance`].
    pub max_distance: f32,
}

/// Keeps every [`LodGroup`] and its [`LodGroupDesc`] together: the description follows the live
/// group, and a description with no group (a scene just opened) gets one, its meshes built from their
/// keys. A group with a level no key builds — a mesh made from points straight onto the GPU — is not
/// described, and the editor names it at a save as it names such a mesh.
pub fn sync_lod_groups(world: &mut gizmo_core::World, renderer: &crate::Renderer) {
    use gizmo_core::Entity;
    let describes =
        |group: &LodGroup, desc: Option<&LodGroupDesc>| -> Option<Option<LodGroupDesc>> {
            let same = desc.is_some_and(|d| {
                d.crossfade == group.crossfade
                    && d.levels.len() == group.levels.len()
                    && d.levels
                        .iter()
                        .zip(&group.levels)
                        .all(|(a, b)| a.mesh == b.mesh.source && a.max_distance == b.max_distance)
            });
            if same {
                return None;
            }
            if !group
                .levels
                .iter()
                .all(|l| crate::asset::AssetManager::rebuilds_mesh(&l.mesh.source))
            {
                return Some(None);
            }
            Some(Some(LodGroupDesc {
                levels: group
                    .levels
                    .iter()
                    .map(|l| LodLevelDesc {
                        mesh: l.mesh.source.clone(),
                        max_distance: l.max_distance,
                    })
                    .collect(),
                crossfade: group.crossfade,
            }))
        };
    let (missing, stale): (
        Vec<(Entity, LodGroupDesc)>,
        Vec<(Entity, Option<LodGroupDesc>)>,
    ) = {
        let groups = world.query::<&LodGroup>();
        let descs = world.query::<&LodGroupDesc>();
        let missing = world
            .query::<(Entity, &LodGroupDesc)>()
            .iter()
            .filter(|(e, _)| groups.get(*e).is_none())
            .map(|(e, d)| (e, d.clone()))
            .collect();
        let stale = world
            .query::<(Entity, &LodGroup)>()
            .iter()
            .filter_map(|(e, g)| describes(g, descs.get(e)).map(|d| (e, d)))
            .collect();
        (missing, stale)
    };
    for (entity, desc) in missing {
        let mut assets = renderer
            .asset_manager
            .write()
            .unwrap_or_else(|p| p.into_inner());
        let levels = desc
            .levels
            .iter()
            .map(|l| {
                LodLevel::new(
                    assets.mesh_from_source(
                        &renderer.device,
                        &renderer.queue,
                        &renderer.scene.texture_bind_group_layout,
                        &l.mesh,
                    ),
                    l.max_distance,
                )
            })
            .collect();
        drop(assets);
        world.add_component(entity, LodGroup::new(levels).with_crossfade(desc.crossfade));
    }
    for (entity, desc) in stale {
        match desc {
            Some(desc) => world.add_component(entity, desc),
            None => {
                tracing::debug!(
                    entity = entity.id(),
                    "[LodGroup] a level's mesh has no key that builds it; not described"
                );
                world.remove_component::<LodGroupDesc>(entity);
            }
        }
    }
}

/// Draws this entity, and everything below it, only while the frame's camera is within a range of
/// distances from it — a whole model's level of detail. A [`LodGroup`] is one mesh's; a model of
/// many meshes (a glTF's island: its ground, its trees, its harbour) had none, and a game that
/// wanted a plain stand-in for it far off chose by hand which of the two to load where. Two
/// entities in one place, the detailed model [`within`](Self::within) a distance and the plain one
/// [`beyond`](Self::beyond) it, are now drawn one at a time.
///
/// It is a full hide, as [`IsHidden`](gizmo_core::component::IsHidden) is, and through the same
/// door: out of its range the entity and its subtree are not drawn, cast no shadow, and their
/// lights light nothing — so each of the two models can carry its own lamps. The frame's
/// preparation keeps it ([`OutOfDrawDistance`]), by the distance from the frame's camera to the
/// entity's origin. Another camera's view — a split screen's second, a texture camera's — goes by its own
/// distance; a mirror draws what its camera does and a probe what the frame's does, but a mirror asked for less ([`PlanarReflection::detail`](crate::components::PlanarReflection::detail)).
///
/// The switch is a hard one, with a band about each edge (three hundredths of it either way) in
/// which the entity stays as it was: a camera idling on the edge does not flick it, and a pair
/// sharing an edge change places at once. With [`Self::with_crossfade`] the two dissolve into each
/// other instead.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DrawDistance {
    /// Drawn from this far, metres. 0: from the camera's own place.
    pub nearest: f32,
    /// Drawn out to this far, metres. Infinity: however far.
    pub farthest: f32,
    /// How wide the band about each edge is, metres, over which the entity dissolves. 0 is a hard
    /// switch. See [`Self::with_crossfade`].
    #[serde(default)]
    pub crossfade: f32,
}

impl DrawDistance {
    /// The share of an edge, either way, within which the entity stays as it was.
    pub const BAND: f32 = 0.03;

    /// Drawn while the camera is within `metres`.
    #[must_use]
    pub fn within(metres: f32) -> Self {
        Self {
            nearest: 0.0,
            farthest: metres.max(0.0),
            crossfade: 0.0,
        }
    }

    /// Drawn while the camera is `metres` away or further.
    #[must_use]
    pub fn beyond(metres: f32) -> Self {
        Self {
            nearest: metres.max(0.0),
            farthest: f32::INFINITY,
            crossfade: 0.0,
        }
    }

    /// Drawn while the camera is between `nearest` and `farthest` metres away.
    #[must_use]
    pub fn between(nearest: f32, farthest: f32) -> Self {
        Self {
            nearest: nearest.max(0.0),
            farthest: farthest.max(nearest.max(0.0)),
            crossfade: 0.0,
        }
    }

    /// Builder: dissolve over a band this wide (metres) about each edge instead of switching, as
    /// [`LodGroup::with_crossfade`] does for one mesh. A pair sharing an edge and a width split the
    /// pixels between them all the way across, so give both the same; their lights share the light
    /// the same way. Both are drawn while in the band. What draws no such pattern — water, a game's
    /// own pipeline, a `MeshInstances` set — changes places in the band's middle.
    #[must_use]
    pub fn with_crossfade(mut self, metres: f32) -> Self {
        self.crossfade = metres.max(0.0);
        self
    }

    /// Half the crossfade's band about `edge`: no further than the edge is from the camera, so an
    /// edge at 0 has none.
    fn half_band(&self, edge: f32) -> f32 {
        (self.crossfade * 0.5).min(edge)
    }

    /// Which of the pixels the entity keeps with the camera `distance` away: `None` where it keeps
    /// them all, or has none to keep ([`Self::shows`]).
    #[must_use]
    pub fn fade(&self, distance: f32) -> Option<LodFade> {
        let at = |edge: f32, below: bool| {
            let half = self.half_band(edge);
            if half <= 0.0 || (distance - edge).abs() >= half {
                return None;
            }
            // What the near one of a pair has left: all at the band's near side, none at its far one.
            let left = 1.0 - (distance - (edge - half)) / (2.0 * half);
            let edge = left.clamp(1.0 / 256.0, 255.0 / 256.0);
            Some(LodFade { edge, below })
        };
        at(self.nearest, false)
            .into_iter()
            .chain(at(self.farthest, true))
            .min_by(|a, b| a.share().total_cmp(&b.share()))
    }

    /// Whether the entity is drawn with the camera `distance` away, having been `shown` or not the
    /// frame before: inside the range less the band it is, outside the range and the band it is
    /// not, and in a band it stays as it was. With a crossfade it is drawn to the far side of that
    /// band, whatever it was.
    #[must_use]
    pub fn shows(&self, distance: f32, shown: bool) -> bool {
        if self.crossfade > 0.0 {
            return distance >= self.nearest - self.half_band(self.nearest)
                && distance <= self.farthest + self.half_band(self.farthest);
        }
        let slack = if shown {
            1.0 + Self::BAND
        } else {
            1.0 - Self::BAND
        };
        let tight = if shown {
            1.0 - Self::BAND
        } else {
            1.0 + Self::BAND
        };
        distance >= self.nearest * tight && distance <= self.farthest * slack
    }
}

/// Which cameras see this entity and everything below it: 32 layers, a bit each. On a **camera's** entity
/// it is the layers the camera sees.
///
/// An entity is seen by a camera they share a layer with. An entity without one is seen by every camera,
/// so nothing has to be marked but the exception; a camera without one sees [`Self::DEFAULT`], layer 0.
/// In a split screen each player's own ghost, marker or first-person arms go on a layer of their own,
/// which their camera sees beside layer 0:
///
/// ```
/// # use gizmo_renderer::components::RenderLayers;
/// let ghost = RenderLayers::layer(1);
/// let first_players_camera = RenderLayers::DEFAULT.with(1);
/// assert!(first_players_camera.sees(ghost));
/// assert!(!RenderLayers::DEFAULT.with(2).sees(ghost));
/// ```
///
/// To a camera that does not see it an entity is hidden as [`IsHidden`](gizmo_core::component::IsHidden)
/// hides: with all below it, whatever their own layers, it is not drawn, casts no shadow and lights
/// nothing. A mirror's picture is its camera's; a reflection probe sees what a camera without layers does.
/// Particles and what is painted over the finished picture (UI, text) are every camera's, and
/// so are decals on the forward-only path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RenderLayers(pub u32);

impl RenderLayers {
    /// Layer 0 alone: what a camera without the component sees.
    pub const DEFAULT: Self = Self(1);

    /// Layer `n` alone; none for an `n` past 31.
    #[must_use]
    pub const fn layer(n: u32) -> Self {
        Self(match n {
            0..=31 => 1 << n,
            _ => 0,
        })
    }

    /// These and layer `n`.
    #[must_use]
    pub const fn with(self, n: u32) -> Self {
        Self(self.0 | Self::layer(n).0)
    }

    /// Whether the two share a layer.
    #[must_use]
    pub const fn sees(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}

impl Default for RenderLayers {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// How far things are seen, against what each one's [`DrawDistance`] says: a resource, 1 without one. At 0.5 every
/// edge is half as far from the camera, at 2 twice; a model and its stand-in still change places together.
/// It is a player's "view distance" setting, and it is every view's: a split screen's, a mirror's.
///
/// What has no `DrawDistance` is drawn however far it is, whatever this says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewDistance(pub f32);

impl ViewDistance {
    /// What a distance is multiplied by to be held against a `DrawDistance`: 1 for a share that is no number
    /// or not above zero.
    #[must_use]
    pub fn nearer(self) -> f32 {
        match self.0 {
            s if s.is_finite() && s > 0.0 => 1.0 / s,
            _ => 1.0,
        }
    }
}

impl Default for ViewDistance {
    fn default() -> Self {
        Self(1.0)
    }
}

/// Marks an entity the frame's camera is out of its [`DrawDistance`] of: hidden, with all below it,
/// as an `IsHidden` one is. Kept by the frame's preparation; a game does not set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OutOfDrawDistance;

/// The share of its pixels an entity in its [`DrawDistance`]'s crossfade is drawn with, it and all
/// below it. Kept by the frame's preparation; a game does not set it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrawDistanceFade(pub LodFade);

/// A particle emitter: how fast to spawn, and what each particle starts and ends as. The frame's
/// preparation turns what it owes into particles of the GPU particle system
/// ([`crate::gpu_particles`]), at the emitter entity's own transform; they are simulated and drawn
/// there. (This said it spawned ECS entities, one a particle, until 2026-12-08: it has not for a
/// long time.)
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct ParticleEmitter {
    /// Particles spawned per second. `0` emits only [`burst`](Self::burst)s.
    pub spawn_rate: f32,
    accumulator: f32,
    /// Particles owed all at once on the next frame — see [`burst`](Self::burst). Not saved: a
    /// pending burst is a moment, not a setting.
    #[serde(skip)]
    pending_burst: u32,
    /// Where it was the last frame and how fast it went there (m/s) — see [`path`](Self::path).
    #[serde(skip)]
    was_at: Option<(Vec3, f32)>,
    /// Where particles appear, relative to the emitter entity.
    pub local_offset: Vec3,
    /// The velocity a particle starts with, before randomisation.
    pub initial_velocity: Vec3,
    /// How far the initial velocity is randomised, in m/s: each axis gets up to `±` this much
    /// added, independently. 0 = every particle launches identically. (Absolute, not a fraction of
    /// the velocity — this said "a fraction of itself" until 2026-11-02, which `emit` never did:
    /// with `initial_velocity` zero, a burst flies apart at this speed.)
    pub velocity_randomness: f32,
    /// How long a particle lives, in seconds.
    pub lifespan: f32,
    /// How far that lifespan is randomised, in seconds: up to `±` this much, never below 0.1 s.
    /// 0 = every particle lives exactly [`Self::lifespan`]. (Absolute, not a fraction — see
    /// [`Self::velocity_randomness`].)
    pub lifespan_randomness: f32,
    /// Billboard size at spawn.
    pub size_start: f32,
    /// Billboard size at death; sizes interpolate over the particle's age.
    pub size_end: f32,
    /// Tint at spawn, RGBA.
    pub color_start: gizmo_math::Vec4,
    /// Tint at death: a particle goes from [`color_start`](Self::color_start) to this over its
    /// life. Fading out is done by ending at zero alpha. (This reached nothing until 2026-12-24:
    /// a particle kept its first tint and went in the last fifth of its life, so an emitter's
    /// smoke could not thin as it aged, and one that ended in another colour never got there.)
    pub color_end: gizmo_math::Vec4,
    /// How much of the particle system's gravity pulls its particles: `1` (the default) falls,
    /// `0` floats, below `0` rises — smoke and steam. With the system's drag they climb at
    /// `-gravity_scale × gravity / drag` once it has caught up (with the defaults, 9.81 and 0.8,
    /// `-0.1` climbs at about 1.2 m/s). Every particle fell alike until 2026-12-08, so smoke could
    /// only be thrown up and fall back.
    #[serde(default = "full_gravity")]
    pub gravity_scale: f32,
    /// How much of their light is their own where the system's particles are lit
    /// (`GpuParticleSystem::lit`): `0` (the default) is lit as smoke and dust are, `1` gives off its
    /// colour in the dark, as sparks and embers do. Lit or not was one switch for every particle
    /// there was until 2026-12-30, so a scene had shaded smoke or bright sparks.
    #[serde(default)]
    pub glow: f32,
    /// The texture each particle is drawn with; `None` draws an untextured billboard.
    pub texture_source: Option<String>,
    /// While false the emitter spawns nothing. Existing particles still live out their lifespan.
    pub is_active: bool,
}

impl Default for ParticleEmitter {
    fn default() -> Self {
        Self::new()
    }
}

/// [`ParticleEmitter::gravity_scale`] in a scene saved before it existed: the whole gravity, as
/// every particle had then.
fn full_gravity() -> f32 {
    1.0
}

impl ParticleEmitter {
    /// An emitter with the default fire-like preset: 10 particles a second, rising, fading from
    /// orange to transparent red over two seconds.
    pub fn new() -> Self {
        Self {
            spawn_rate: 10.0,
            accumulator: 0.0,
            pending_burst: 0,
            was_at: None,
            local_offset: Vec3::ZERO,
            initial_velocity: Vec3::new(0.0, 1.0, 0.0),
            velocity_randomness: 0.5,
            lifespan: 2.0,
            lifespan_randomness: 0.5,
            size_start: 0.5,
            size_end: 0.1,
            color_start: gizmo_math::Vec4::new(1.0, 0.5, 0.1, 1.0),
            color_end: gizmo_math::Vec4::new(1.0, 0.2, 0.0, 0.0),
            gravity_scale: 1.0,
            glow: 0.0,
            texture_source: None,
            is_active: true,
        }
    }

    /// An emitter that emits `count` particles once, on the next frame, and nothing after — an
    /// explosion, a hit spark, a puff of dust. The default preset otherwise; tune it like any
    /// emitter (`velocity_randomness` is how far they fly apart).
    ///
    /// Before this an emitter could only stream at `spawn_rate`, so a game wanting a burst set a
    /// high rate and switched it off a frame later by hand.
    #[must_use]
    pub fn one_shot(count: u32) -> Self {
        let mut e = Self::new();
        e.spawn_rate = 0.0;
        e.pending_burst = count;
        e
    }

    /// Adds `count` particles to emit all at once on the next frame, on top of the rate. Calling
    /// it again before that frame adds to the burst; a burst only waits for `is_active`.
    pub fn burst(&mut self, count: u32) {
        self.pending_burst = self.pending_burst.saturating_add(count);
    }

    /// [`burst`](Self::burst), as a builder.
    #[must_use]
    pub fn with_burst(mut self, count: u32) -> Self {
        self.burst(count);
        self
    }

    /// The burst owed on the next frame, taken (it is then zero).
    pub fn take_burst(&mut self) -> u32 {
        std::mem::take(&mut self.pending_burst)
    }

    /// Creates a new particle emitter, validating its parameters.
    pub fn with_rate(spawn_rate: f32) -> Self {
        assert!(
            spawn_rate > 0.0,
            "Kullanım hatası: ParticleEmitter spawn_rate sıfırdan büyük olmalıdır."
        );
        Self {
            spawn_rate,
            ..Self::default()
        }
    }

    /// How far the emitter came to `origin` in the `dt` since the last call, which its particles are
    /// laid along: a car's tyre at 250 km/h goes over a metre between two frames, and smoke put out
    /// where the frame found it was a row of puffs.
    ///
    /// Zero on the first call, and for a jump — a car set back on the road, a pooled emitter put
    /// somewhere else: faster than 60 m/s over twice what it did the frame before.
    pub fn path(&mut self, origin: Vec3, dt: f32) -> Vec3 {
        /// m/s: a metre in a 60 fps frame.
        const SUDDEN: f32 = 60.0;
        if dt <= 0.0 {
            return Vec3::ZERO;
        }
        let Some((before, speed)) = self.was_at else {
            // Taken for as fast as can be, so that what is shot off is not a jump.
            self.was_at = Some((origin, f32::INFINITY));
            return Vec3::ZERO;
        };
        let moved = origin - before;
        let now = moved.length() / dt;
        self.was_at = Some((origin, now));
        if now > 2.0 * speed + SUDDEN {
            // The next frame is measured afresh, not against the jump.
            self.was_at = Some((origin, f32::INFINITY));
            return Vec3::ZERO;
        }
        moved
    }

    /// The spawn accumulator: seconds of emission owed but not yet spawned.
    ///
    /// Spawning is fractional — at 10 particles a second a 16 ms frame owes 0.16 of a particle —
    /// and this is where that fraction is kept, so the rate stays right at any frame rate instead
    /// of rounding down to zero every frame.
    pub fn get_accumulator(&self) -> f32 {
        self.accumulator
    }

    /// Adds a frame's worth of time to the spawn accumulator.
    pub fn add_time(&mut self, dt: f32) {
        self.accumulator += dt;
    }

    /// Takes one particle's worth of time back out of the accumulator, after spawning it.
    pub fn consume_time(&mut self, dt: f32) {
        self.accumulator -= dt;
    }
}

/// An off-screen texture a camera renders into, instead of the window.
///
/// The view is behind an `Arc` because the same target is held by the renderer that writes it and
/// by whatever displays it (the editor's Game panel binds this exact view as an egui texture).
#[derive(Clone)]
pub struct RenderTarget {
    /// The texture view rendered into.
    pub view: std::sync::Arc<wgpu::TextureView>,
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
}

/// The scene view's render target — what the editor's own camera draws into.
///
/// A newtype rather than a bare [`RenderTarget`] so the two editor viewports can be told apart as
/// resources: one world holds both, and they must not be confused.
#[derive(Clone)]
pub struct EditorRenderTarget(pub RenderTarget);

/// The game view's render target — what the scene's own camera draws into while the editor is
/// playing. See [`EditorRenderTarget`] for why this is a newtype.
#[derive(Clone)]
pub struct GameRenderTarget(pub RenderTarget);

/// What the last frame actually cost, published by whichever render path drew it.
///
/// The editor's viewport overlay reads this. It exists because the numbers it shows have to be
/// *measured*: `StudioState::draw_call_count` was a field nothing ever wrote, and an overlay that
/// prints a plausible-looking zero is worse than one that prints nothing.
///
/// Frame time is deliberately absent — that belongs to `gizmo_core::FrameProfiler`, which already
/// measures it for every configuration, editor or not.
// No `Eq`: the sample timestamp is a float. `PartialEq` is enough for the one comparison anyone
// makes of these — "did the frame change" in a test.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RenderStats {
    /// Draw calls recorded for the main pass — one per batch that reached the pass.
    pub draw_calls: u32,
    /// Triangles submitted, counting instances: `Σ (indices / 3) × instances`.
    pub triangles: u32,
    /// Instances uploaded this frame, across all batches.
    pub instances: u32,
    /// Depth passes recorded into shadow maps: the sun's four cascades when there is a sun, and
    /// one per layer of every local light that casts (six for a point light).
    pub shadow_passes: u32,
    /// Instances those passes drew between them. Each pass draws the casters whose chunk of
    /// neighbours meets its frustum (`gizmo_renderer::shadow_culling`), so a lamp lighting a corner
    /// of the level adds that corner, not the level.
    pub shadow_instances: u32,
    /// GPU memory wgpu has allocated, in bytes — `None` when the backend does not report it.
    ///
    /// This is the allocator's view (`Device::generate_allocator_report`), not the driver's total
    /// VRAM: it counts what this process has sub-allocated, which is the number an engine can
    /// actually act on. Labelled accordingly wherever it is shown, because "VRAM" would imply the
    /// card's usage including every other process.
    ///
    /// `None` is a real answer and must stay one: some backends never report, and a zero would
    /// read as "nothing allocated".
    pub gpu_allocated_bytes: Option<u64>,
    /// When the sample above was taken, in seconds of `Time::elapsed`.
    ///
    /// The report walks every live allocation, so it is sampled about once a second rather than
    /// per frame; this is what the sampler compares against.
    pub gpu_sampled_at: f32,
}

/// Which fluid a particle belongs to. Phases interact but do not mix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FluidPhaseType {
    /// The bulk liquid.
    Water,
    /// Aerated surface foam — lighter, and shorter-lived.
    Foam,
    /// A gas bubble inside the liquid, which rises rather than falls.
    Bubble,
}

/// The ECS marker component saying an entity is a fluid particle.
/// In the simulation it can be used together with FluidHandle, FluidPhase and
/// FluidInteractor.
#[derive(Clone)]
pub struct FluidParticle;

/// An ECS entity's link to its particle in the GPU fluid buffer.
#[derive(Clone)]
pub struct FluidHandle {
    /// The particle's index in that buffer.
    pub gpu_index: u32,
}

/// Which [`FluidPhaseType`] a fluid particle entity belongs to.
#[derive(Clone)]
pub struct FluidPhase {
    /// The phase.
    pub phase: FluidPhaseType,
}

/// The volume a [`FluidInteractor`] pushes the fluid out of, centred on the entity.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum FluidShape {
    /// A sphere of this radius, metres.
    Sphere(f32),
    /// An axis-aligned box of these half extents, metres (the entity's rotation is not followed).
    Box(gizmo_math::Vec3),
}

/// Makes an entity part of the scene's fluid: the water is pushed out of its [`shape`](Self::shape),
/// dragged along as it moves, and lifts it back.
///
/// `gizmo`'s frame preparation sends every one to the solver each frame — where it is (its
/// `GlobalTransform`) and how fast it moves (its `Velocity` when it has one, else how far it went
/// since the last frame), so nothing here is kept in step by hand. Until 2026-11-14 the solver's
/// slot and the velocity were fields the game had to fill, and only the `fluid` demo's own draw
/// loop read the component.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FluidInteractor {
    /// What it displaces.
    pub shape: FluidShape,
    /// How strongly the fluid lifts it, as a share of its weight when fully under: 0 sinks as if
    /// the water were not there, 1 floats neutrally, above rises.
    pub buoyancy_factor: f32,
}

impl Default for FluidInteractor {
    /// A half-metre ball that floats neutrally.
    fn default() -> Self {
        Self {
            shape: FluidShape::Sphere(0.5),
            buoyancy_factor: 1.0,
        }
    }
}

impl FluidInteractor {
    /// A ball of `radius` metres.
    #[must_use]
    pub fn sphere(radius: f32) -> Self {
        Self {
            shape: FluidShape::Sphere(radius),
            ..Self::default()
        }
    }

    /// A box of `half_extents` metres.
    #[must_use]
    pub fn cuboid(half_extents: gizmo_math::Vec3) -> Self {
        Self {
            shape: FluidShape::Box(half_extents),
            ..Self::default()
        }
    }

    /// With another buoyancy factor.
    #[must_use]
    pub fn with_buoyancy(mut self, factor: f32) -> Self {
        self.buoyancy_factor = factor;
        self
    }
}

#[cfg(test)]
mod lod_tests {
    use super::*;

    fn pick(bounds: &[f32], distance: f32) -> Option<usize> {
        LodGroup::level_for(bounds.iter().copied(), distance)
    }

    /// Inside a steady span the pick is the one at the distance it was asked for; outside, it is not.
    #[test]
    fn a_steady_span_is_where_the_pick_stays() {
        for (bounds, crossfade) in [
            (&[10.0f32, 30.0][..], 4.0f32),
            (&[10.0, 30.0], 0.0),
            (&[10.0, 12.0], 8.0),
            (&[12.0, 28.0, 1000.0], 1.0),
            (&[5.0], 2.0),
        ] {
            let pick = |d| LodGroup::faded_levels(bounds, crossfade, d);
            let all = || (0..5000).map(|i| i as f32 * 0.01);
            for d in all().step_by(37) {
                let span = LodGroup::steady_span_by(bounds.len(), |i| bounds[i], crossfade, d);
                let whole = matches!(pick(d), [Some((_, None)), None]);
                assert_eq!(span.is_some(), whole, "{bounds:?} {crossfade} at {d}");
                let Some((from, to)) = span else { continue };
                for other in all() {
                    let inside = other > from && other <= to;
                    assert_eq!(inside, pick(other) == pick(d), "{bounds:?}: {d}, {other}");
                }
            }
        }
    }

    /// The band sits around each far edge; inside it the two levels are the two sides of one pattern,
    /// and the outgoing share falls across it. Past the last edge it fades to nothing, then culls.
    #[test]
    fn a_crossfade_splits_the_band_between_two_levels() {
        let at = |d| LodGroup::faded_levels(&[10.0, 30.0], 4.0, d);
        assert_eq!(at(5.0), [Some((0, None)), None], "well inside a level");
        assert_eq!(at(7.9), [Some((0, None)), None], "just before the band");
        let [out, into] = at(10.0);
        let (out, into) = (out.unwrap(), into.unwrap());
        assert_eq!((out.0, into.0), (0, 1));
        let (a, b) = (out.1.unwrap(), into.1.unwrap());
        assert_eq!(
            a.edge, 0.5,
            "halfway through the band, half the pixels each"
        );
        assert_eq!(
            b.edge, a.edge,
            "one pattern, so no pixel gets both or neither"
        );
        assert!(a.below && !b.below);
        let early = at(8.5)[0].unwrap().1.unwrap().edge;
        let late = at(11.5)[0].unwrap().1.unwrap().edge;
        assert!(
            early > 0.5 && late < 0.5,
            "the outgoing share falls: {early} then {late}"
        );
        assert_eq!(at(20.0), [Some((1, None)), None]);
        let [last, none] = at(31.0);
        assert!(
            last.unwrap().1.unwrap().below && none.is_none(),
            "past the last edge there is nothing to dissolve into"
        );
        assert_eq!(at(33.0), [None, None], "and then it is gone");
        // No crossfade is the old rule, closed at the top.
        let hard = |d| LodGroup::faded_levels(&[10.0, 30.0], 0.0, d);
        assert_eq!(hard(10.0), [Some((0, None)), None]);
        assert_eq!(hard(10.1), [Some((1, None)), None]);
        assert_eq!(hard(30.1), [None, None]);
        // A band wider than the gap stops halfway to its neighbour.
        let tight = |d| LodGroup::faded_levels(&[10.0, 12.0], 8.0, d);
        assert_eq!(tight(10.5)[0].unwrap().0, 0);
        assert_eq!(
            tight(11.5)[0].unwrap().0,
            1,
            "past halfway it is the second level's band"
        );
    }

    /// Bands are closed at the top: a distance exactly on a bound belongs to that level, not the
    /// next one.
    #[test]
    fn a_distance_inside_a_band_picks_that_band() {
        let bands = [10.0, 50.0, 200.0];
        assert_eq!(pick(&bands, 0.0), Some(0));
        assert_eq!(pick(&bands, 9.9), Some(0));
        assert_eq!(
            pick(&bands, 10.0),
            Some(0),
            "a bound belongs to its own level"
        );
        assert_eq!(pick(&bands, 10.1), Some(1));
        assert_eq!(pick(&bands, 200.0), Some(2));
    }

    #[test]
    fn past_the_last_band_is_culled_rather_than_drawn_coarsest() {
        assert_eq!(
            pick(&[10.0, 50.0, 200.0], 200.1),
            None,
            "past the last bound the object is culled — drawing the coarsest level instead would \
             make a LOD group a thing that can never disappear"
        );
    }
}
