use crate::systems::transform::{world_matrix, world_position};
use gizmo_audio::{AudioListener, AudioManager, AudioSource};
use gizmo_core::Entity;
use gizmo_core::World;
use gizmo_math::Vec3;
#[cfg(feature = "physics")]
use gizmo_physics_rigid::components::Velocity;

/// How fast `entity` moves, for the Doppler shift: its `Velocity`, or that of what it is mounted on
/// (an engine that is a car's child moves as the car), or at rest without one. That component is the
/// physics', so a build without the `physics` feature hears no Doppler.
#[cfg(feature = "physics")]
fn velocity(world: &World, entity: Entity) -> Vec3 {
    mover(world, entity)
        .and_then(|e| world.get::<Velocity>(e).map(|v| v.linear))
        .unwrap_or(Vec3::ZERO)
}

/// The nearest of `entity` and what is above it that has a `Velocity`: the body it goes with.
#[cfg(feature = "physics")]
fn mover(world: &World, entity: Entity) -> Option<Entity> {
    /// Past it the chain is taken for a cycle.
    const MOST: usize = 1024;
    let above = |e: &Entity| {
        world
            .get::<gizmo_core::component::Parent>(*e)
            .map(|parent| parent.0)
    };
    std::iter::successors(Some(entity), above)
        .take(MOST)
        .find(|e| world.get::<Velocity>(*e).is_some())
}
#[cfg(not(feature = "physics"))]
fn velocity(_world: &World, _entity: Entity) -> Vec3 {
    Vec3::ZERO
}

/// Should this 3D source be auto-started this frame? `true` only for 3D sources that have not
/// yet been auto-started (`!has_played`) and have no live sink.
///
/// The `has_played` latch is CRITICAL: when a one-shot sound finishes the system sets
/// `_internal_sink_id` back to `None`; without this latch the guard re-triggers the next frame →
/// infinite repetition.
fn should_autostart(source: &AudioSource) -> bool {
    source.is_3d && !source.has_played && source._internal_sink_id.is_none()
}

/// Where the game is listening from: the primary camera's position, its velocity (for Doppler)
/// and its right vector (for the two ears).
///
/// Pulled out of [`audio_spatial_system`] so that the script command path can ask the same
/// question — an `audio::play_3d` from a script has to place its sound against the same listener the
/// spatial system will update it against, or the sound jumps on its second frame.
#[derive(Debug, Clone, Copy)]
pub struct Listener {
    /// Where the listener is, in world space.
    pub position: Vec3,
    /// How fast it is moving — the Doppler shift's other half.
    pub velocity: Vec3,
    /// Its right vector, which is what separates the ears.
    pub right: Vec3,
}

impl Default for Listener {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            velocity: Vec3::ZERO,
            right: Vec3::new(1.0, 0.0, 0.0),
        }
    }
}

impl Listener {
    /// Half the distance between a pair of human ears, in metres.
    const EAR_DISTANCE: f32 = 0.2;

    /// The two ear positions rodio's spatial player wants, left first.
    pub fn ears(&self) -> ([f32; 3], [f32; 3]) {
        let offset = self.right * (Self::EAR_DISTANCE / 2.0);
        let left = self.position - offset;
        let right = self.position + offset;
        ([left.x, left.y, left.z], [right.x, right.y, right.z])
    }

    /// How much higher a sound at `at`, moving with `velocity`, is heard than it is:
    /// f' = f · (c + listener's speed toward it) / (c − its speed toward the listener), within an
    /// octave either way.
    fn doppler(&self, at: Vec3, velocity: Vec3) -> f32 {
        /// In air, m/s.
        const SOUND: f32 = 343.0;
        let away = at - self.position;
        let distance = away.length();
        if distance <= 0.1 {
            return 1.0;
        }
        let toward = away / distance;
        ((SOUND + self.velocity.dot(toward)) / (SOUND + velocity.dot(toward)).max(1.0))
            .clamp(0.5, 2.0)
    }
}

/// Finds the primary camera and reads the listener off it. Falls back to a listener at the origin
/// facing +X when there is no primary camera — a scene with no camera has no listening position,
/// and silence is a worse answer than a sound placed at the origin.
///
/// # The right vector is the camera's
///
/// The ears are square to the camera's world rotation — its aim ([`Camera::right`](gizmo_renderer::Camera::right),
/// the axis [`Camera::view`](gizmo_renderer::Camera::view) builds the view from), through its parents.
///
/// This was once two sources: the view came from yaw/pitch fields on the `Camera` while the ears
/// read `Transform.rotation`, which the tree wrote with two other conventions. Measured
/// 2026-08-23 with `demo/src/bin/spatial_audio.rs`: under the simple scene a sound at the
/// camera's right came out **nearer the left ear**. The ears then moved to the yaw/pitch fields;
/// since 2026-11-15 the rotation is the aim and the fields are gone, so there is one answer.
///
/// **The ears are on the camera the frame is drawn from** — [`active_camera`](gizmo_renderer::components::active_camera),
/// the renderer's own rule. The listener used to look for the first camera marked `primary` by
/// itself, which is a different answer twice over: a world with no camera marked has its frame
/// drawn from its first camera and its sound heard at the origin, and a camera drawing into a
/// texture (`CameraTarget`) can be marked `primary` and found first — a security monitor hearing
/// for the player.
///
/// # An `AudioListener` moves them
///
/// An entity with an [`AudioListener`] — a third-person game's character — is where the ears are
/// and how fast they move; they stay turned as the camera is, so the screen's right is still the
/// right ear. Until 2026-12-20 the ears were always the camera's: in a third-person game the
/// character stood at a fire and heard it from where the camera hung, five metres back (Fenerci).
///
/// With several of them this is the first; [`listeners`] has them all.
pub fn listener(world: &World) -> Listener {
    listeners(world)[0]
}

/// Everywhere the game is listening from, never empty: every entity with an [`AudioListener`] in
/// the order they were spawned, or the camera's when there is none ([`listener`]).
///
/// Several are a split screen's players, each with ears of their own. A split screen's cameras are not
/// listeners by themselves, since a minimap or a rear-view mirror is such a camera too: put an
/// [`AudioListener`] on each player's character or on each player's camera.
///
/// Each is turned as a camera is: one alone as the frame's, several each as the view nearest to it,
/// no two sharing one while there are enough — a chase camera hangs behind its own character. With no
/// camera they turn as their entities do.
pub fn listeners(world: &World) -> Vec<Listener> {
    // Where an entity is and how it is turned through its parents, this frame — a camera on a
    // car's child hears from the car.
    let placed = |entity: Entity| {
        let matrix = world_matrix(world, entity)?;
        let (_, rotation, at) = matrix.to_scale_rotation_translation();
        Some((entity, at, rotation))
    };
    let cameras = world.query::<(Entity, &gizmo_renderer::Camera)>();
    let active = gizmo_renderer::components::active_camera(world)
        .filter(|camera| cameras.get(*camera).is_some())
        .and_then(placed);
    let mut carriers: Vec<Entity> = world
        .query::<(Entity, &AudioListener)>()
        .iter()
        .map(|(entity, _)| entity)
        .collect();
    carriers.sort_by_key(|entity| entity.id());
    let ears: Vec<(Entity, Vec3, gizmo_math::Quat)> =
        carriers.into_iter().filter_map(placed).collect();
    if ears.is_empty() {
        return vec![
            active.map_or_else(Listener::default, |(camera, at, rotation)| Listener {
                position: at,
                velocity: velocity(world, camera),
                right: gizmo_renderer::Camera::right(rotation),
            }),
        ];
    }
    let mut views: Vec<(Entity, Vec3, gizmo_math::Quat)> = active.into_iter().collect();
    if ears.len() > 1 {
        let textures = world.query::<&gizmo_renderer::components::CameraTarget>();
        views.extend(
            cameras
                .iter()
                .filter(|(entity, camera)| {
                    camera.viewport.is_some()
                        && textures.get(*entity).is_none()
                        && active.is_none_or(|(first, ..)| first != *entity)
                })
                .filter_map(|(entity, _)| placed(entity)),
        );
    }
    let views = views_of(&ears, &views);
    ears.iter()
        .zip(views)
        .map(|(&(entity, at, rotation), view)| Listener {
            position: at,
            velocity: velocity(world, entity),
            right: view.map_or(rotation * Vec3::X, gizmo_renderer::Camera::right),
        })
        .collect()
}

/// How the view each of `ears` looks through is turned: the nearest pair first, each view given
/// once; when the views run out, the nearest one again (players sharing a screen).
fn views_of(
    ears: &[(Entity, Vec3, gizmo_math::Quat)],
    views: &[(Entity, Vec3, gizmo_math::Quat)],
) -> Vec<Option<gizmo_math::Quat>> {
    let mut pairs: Vec<(f32, usize, usize)> = (0..ears.len())
        .flat_map(|e| (0..views.len()).map(move |v| (e, v)))
        .map(|(e, v)| (ears[e].1.distance_squared(views[v].1), e, v))
        .collect();
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut given = vec![None; ears.len()];
    let mut taken = vec![false; views.len()];
    for &(_, e, v) in &pairs {
        if given[e].is_none() && !taken[v] {
            given[e] = Some(views[v].2);
            taken[v] = true;
        }
    }
    for &(_, e, v) in &pairs {
        given[e].get_or_insert(views[v].2);
    }
    given
}

/// The ears a sound at `at` is heard with: the listener's, or with [several](listeners) one pair that
/// hears it as they do together. What [`AudioManager::play_3d`] wants for a sound the game starts.
pub fn ears_toward(world: &World, at: Vec3) -> ([f32; 3], [f32; 3]) {
    Hearing::of(&listeners(world), at, Vec3::ZERO).ears
}

/// One sound as all the listeners hear it.
///
/// There is one pair of speakers for all of them. A sound is as loud as for the listener nearest to
/// it; its side and its pitch are each listener's, weighed by how near they are. So a player's own
/// engine is theirs alone, and a car that passes from one player to the other does not jump: at the
/// halfway point, where the nearest changes, both weigh the same.
struct Hearing {
    ears: ([f32; 3], [f32; 3]),
    /// The Doppler shift.
    pitch: f32,
}

impl Hearing {
    /// `listeners` is not empty.
    fn of(listeners: &[Listener], at: Vec3, velocity: Vec3) -> Self {
        if let [one] = listeners {
            return Self {
                ears: one.ears(),
                pitch: one.doppler(at, velocity),
            };
        }
        let nearest = listeners
            .iter()
            .min_by(|a, b| a.position.distance(at).total_cmp(&b.position.distance(at)))
            .copied()
            .unwrap_or_default();
        let (mut side, mut pitch) = (0.0, 0.0);
        for (listener, share) in listeners.iter().zip(shares(listeners, at)) {
            let toward = (at - listener.position).normalize_or_zero();
            side += share * listener.right.dot(toward);
            pitch += share * listener.doppler(at, velocity);
        }
        let toward = (at - nearest.position).normalize_or_zero();
        let mut ears = nearest;
        if toward != Vec3::ZERO {
            // Ears as far away as the nearest's, turned until the sound is at that side of them.
            let side = side.clamp(-1.0, 1.0);
            let across = toward.any_orthonormal_vector();
            ears.right = toward * side + across * (1.0 - side * side).sqrt();
        }
        Self {
            ears: ears.ears(),
            pitch,
        }
    }
}

/// How much of what is heard at `at` is each listener's; together 1. Twice as far is a sixteenth.
fn shares(listeners: &[Listener], at: Vec3) -> Vec<f32> {
    // Nearer than this one is as near as can be.
    const NEAR: f32 = 0.5;
    let far = |l: &Listener| l.position.distance(at).max(NEAR);
    let nearest = listeners.iter().map(far).fold(f32::INFINITY, f32::min);
    let weights: Vec<f32> = listeners
        .iter()
        .map(|l| (nearest / far(l)).powi(4))
        .collect();
    let all: f32 = weights.iter().sum();
    weights.into_iter().map(|w| w / all).collect()
}

/// How far `at` is from the listener nearest to it.
fn nearest_distance(listeners: &[Listener], at: Vec3) -> f32 {
    listeners
        .iter()
        .map(|l| l.position.distance(at))
        .fold(f32::INFINITY, f32::min)
}

/// Everything audio does in one frame of a running game.
///
/// **This is what nothing called.** `AudioManager` was constructed in exactly three places in the
/// tree — two demos and a wasm demo — and in none of the engine's own hosts, so an `AudioSource`
/// placed in the editor, saved into a scene and carried into an exported game was read by a
/// system that returns on its first line without that resource. The component was addable, the
/// inspector drew it, the scene format saved it, and it could not make a sound.
///
/// Called from [`PlayLoop::step`](crate::systems::PlayLoop::step), so audio belongs to the
/// *running* game: the editor at rest does not open a device and does not play a scene's ambience
/// over the person editing it.
///
/// The two halves are split by what they need, not by what they do: opening the device, resolving
/// the sounds a scene names and starting its **flat** sources need neither a camera nor a
/// transform and live in [`gizmo_audio::host`], so a render-less build still has them; the
/// spatial half reads a `Camera` and a `Transform` and is this module.
pub fn audio_frame(world: &mut World, dt: f32) {
    gizmo_audio::host::host_frame(world);
    audio_spatial_system(world, dt);
}

/// Advanced 3D Spatial Audio and Doppler Effect System
///
/// This system runs every frame and:
/// 1. Sends the 3D positions of all objects with an `AudioSource` component to the audio engine.
/// 2. Applies distance-based sound attenuation (Distance Attenuation).
/// 3. Computes the Doppler Effect (Pitch Shift) taking velocities (`Velocity`, with the
///    `physics` feature) into account.
///
/// **Runs with a game's frame** ([`game_audio_frame`]: a `SimpleApp` window, a
/// [`HeadlessFrames`](crate::simple::HeadlessFrames) or [`GpuFrames`](crate::simple::GpuFrames) run,
/// and [`PlayLoop::step`](crate::systems::PlayLoop::step)) wherever the world has an
/// `AudioManager`; with none it does nothing. Not with the editor's frame: a stopped editor keeps its
/// manager, and would play the edited scene's ambience. Until 2026-12-20 it was opt-in, and an
/// `AudioSource` a `SimpleApp` game added made no sound until the game called this itself
/// (Fenerci). Calling it again in the same frame changes nothing: a source starts once, and its
/// place and pitch are written again with the same values.
pub fn audio_spatial_system(world: &mut World, _dt: f32) {
    spatial(world);
}

/// A game's sounds for this frame — [`audio_spatial_system`] — as a `SimpleApp` window, a
/// [`HeadlessFrames`](crate::simple::HeadlessFrames) run and a
/// [`GpuFrames`](crate::simple::GpuFrames) run each call it once a frame, after the game's update.
pub fn game_audio_frame(world: &mut World) {
    spatial(world);
}

/// The space the listener is in: with the ears inside a [`ReverbZone`](gizmo_audio::ReverbZone)
/// the mix's reverb is that zone's, its wet part scaled by how far in they are; on leaving the
/// last zone it is taken off. The zone heard is kept in
/// [`ActiveReverbZone`](gizmo_audio::ActiveReverbZone). With no zone heard now or last frame the
/// reverb is not touched, so a game that sets it by hand keeps it. The mix has one reverb: with
/// [several listeners](listeners) a zone is heard as much as they are in it on average.
fn reverb_zones(world: &mut World) {
    use gizmo_audio::{ActiveReverbZone, ReverbZone};
    let ears = listeners(world);
    let heard: Option<(u32, gizmo_audio::reverb::Reverb)> = {
        let zones = world.query::<(Entity, &ReverbZone)>();
        zones
            .iter()
            .filter_map(|(entity, zone)| {
                let (_, rotation, at) =
                    world_matrix(world, entity)?.to_scale_rotation_translation();
                let inside = |l: &Listener| {
                    let local = rotation.inverse() * (l.position - at);
                    zone.weight(local.to_array())
                };
                let weight = ears.iter().map(inside).sum::<f32>() / ears.len() as f32;
                (weight > 0.0).then_some((entity.id(), zone.reverb, weight))
            })
            .max_by(|a, b| a.2.total_cmp(&b.2))
            .map(|(id, mut reverb, weight)| {
                reverb.wet *= weight;
                (id, reverb)
            })
    };
    let was = world
        .get_resource::<ActiveReverbZone>()
        .map_or(ActiveReverbZone(None), |a| *a);
    if heard.is_none() && was.0.is_none() {
        return;
    }
    if let Some(mut audio) = world.get_resource_mut::<AudioManager>() {
        audio.set_reverb(heard.map(|(_, reverb)| reverb));
    }
    world.insert_resource(ActiveReverbZone(heard.map(|(id, _)| id)));
}

/// Muffles every 3D [`AudioSource`] that has a wall or a closed door between it and the listener.
///
/// A resource: insert it and the engine casts rays from the ears to each playing source, through the
/// physics world, and lets a source through the less the more bodies are in the way
/// ([`AudioManager::set_occlusion`]). Opening a door — moving its collider out of the way — opens the
/// sound with it. Without the resource a sound is heard through walls as in the open.
///
/// - What blocks is a solid collider: not a trigger, not a character, not the source's own body, and
///   on a layer in [`mask`](Self::mask). A body counts once however often the ray enters it: a whole
///   building in one collider is one wall.
/// - A source is a disc, not a point: half behind a door frame, it is half muffled.
/// - A sound is not led around corners: from beside an open door it is as muffled as through the wall.
///
/// A sound the game started itself ([`AudioManager::play_3d`]) is not followed; [`between`](Self::between)
/// gives what to pass to `set_occlusion` for it.
#[cfg(feature = "physics")]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoundOcclusion {
    /// How much of a sound one wall keeps back, 0 … 1; a second takes the same share of the rest.
    pub per_wall: f32,
    /// The collision layers that stop sound.
    pub mask: u32,
    /// Seconds a sound takes from open to fully muffled and back, so that a door closes on it
    /// rather than cutting it.
    pub fade_secs: f32,
}

#[cfg(feature = "physics")]
impl Default for SoundOcclusion {
    fn default() -> Self {
        Self {
            per_wall: 0.6,
            mask: u32::MAX,
            fade_secs: 0.25,
        }
    }
}

#[cfg(feature = "physics")]
impl SoundOcclusion {
    /// Walls past this many change nothing one can hear.
    const MOST_WALLS: usize = 4;
    /// Half the width of a source, in metres.
    const SOURCE_RADIUS: f32 = 0.3;

    /// How much of a sound at `source` is kept from an ear at `ear`, 0 … 1; `own` is the body the
    /// sound comes from, if it has one.
    pub fn between(&self, world: &World, ear: Vec3, source: Vec3, own: Option<Entity>) -> f32 {
        use gizmo_physics_core::raycast::Ray;
        use gizmo_physics_core::BodyHandle;
        use gizmo_physics_rigid::world::{PhysicsWorld, QueryFilter};
        let Some(physics) = world.get_resource::<PhysicsWorld>() else {
            return 0.0;
        };
        let characters = world.query::<&gizmo_physics_core::components::CharacterController>();
        // Up to the disc, not into what the source is mounted on.
        let reach = ear.distance(source) - Self::SOURCE_RADIUS;
        if reach <= 0.0 {
            return 0.0;
        }
        let ahead = (source - ear).normalize_or_zero();
        let (aside, up) = ahead.any_orthonormal_pair();
        let r = Self::SOURCE_RADIUS;
        let points = [Vec3::ZERO, aside * r, -aside * r, up * r, -up * r];
        let open: f32 = points
            .iter()
            .map(|offset| {
                let ray = Ray::new(ear, (source + *offset - ear).normalize_or_zero());
                let mut passed: Vec<BodyHandle> =
                    own.iter().map(|e| BodyHandle::from_id(e.id())).collect();
                let mut walls = 0;
                while walls < Self::MOST_WALLS {
                    let filter = QueryFilter::default()
                        .with_mask(self.mask)
                        .excluding(&passed);
                    let Some(hit) = physics.raycast_filtered(&ray, reach, filter) else {
                        break;
                    };
                    let body = hit.entity;
                    passed.push(body);
                    let character = world
                        .entity(body.id())
                        .is_some_and(|e| characters.contains(e));
                    walls += usize::from(!character);
                }
                (1.0 - self.per_wall.clamp(0.0, 1.0)).powi(walls as i32)
            })
            .sum();
        1.0 - open / points.len() as f32
    }
}

/// Measures and writes what muffles each playing source ([`SoundOcclusion`]).
#[cfg(feature = "physics")]
fn occlude(world: &mut World) {
    let Some(rule) = world.get_resource::<SoundOcclusion>().map(|r| *r) else {
        return;
    };
    let ears = listeners(world);
    let playing: Vec<(u64, f32)> = {
        let sources = world.query::<(Entity, &AudioSource)>();
        sources
            .iter()
            .filter_map(|(entity, source)| {
                let sink = source._internal_sink_id?;
                let at = world_position(world, entity)?;
                let own = mover(world, entity).unwrap_or(entity);
                // Past its reach it is silent anyway.
                if !source.is_3d || nearest_distance(&ears, at) >= source.max_distance {
                    return None;
                }
                let kept = ears
                    .iter()
                    .zip(shares(&ears, at))
                    // A hundredth of a sound is not worth its rays.
                    .filter(|(_, share)| *share > 0.01)
                    .map(|(l, share)| share * rule.between(world, l.position, at, Some(own)))
                    .sum();
                Some((sink, kept))
            })
            .collect()
    };
    let dt = world
        .get_resource::<gizmo_core::time::Time>()
        .map_or(1.0 / 60.0, |t| t.raw_dt());
    let Some(mut audio) = world.get_resource_mut::<AudioManager>() else {
        return;
    };
    let step = if rule.fade_secs > 0.0 {
        dt / rule.fade_secs
    } else {
        1.0
    };
    for (sink, wanted) in playing {
        let now = audio.mixer().sink_occlusion(sink);
        audio.set_occlusion(sink, now + (wanted - now).clamp(-step, step));
    }
}

/// How many 3D [`AudioSource`]s are heard one by one; the rest are a murmur.
///
/// A resource: insert it and only the [`count`](Self::count) loudest where the listener stands are heard
/// each for itself. The others fade out, and [`murmur`](Self::murmur) — a loop the game has loaded, of many
/// voices together — is heard in their place: from where they are, as loud as they are together. Two hundred
/// voices each at its own place are no more to an ear than a noise, and cost what two hundred do.
///
/// A sound that comes near rises out of the murmur, and one going away sinks into it, over
/// [`fade_secs`](Self::fade_secs). A one-shot that is not heard still runs its time.
/// Sounds the game starts itself ([`AudioManager::play_3d`]) are not counted.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundLimit {
    /// How many are heard one by one: 32.
    pub count: usize,
    /// The loop heard for the rest, by its loaded name; `None`, and they are silent.
    pub murmur: Option<String>,
    /// The murmur's volume when what it stands for is as loud as can be.
    pub murmur_volume: f32,
    /// The bus it plays on, by name; empty for the default one.
    pub murmur_bus: String,
    /// Seconds from heard to not, and back.
    pub fade_secs: f32,
}

impl Default for SoundLimit {
    fn default() -> Self {
        Self {
            count: 32,
            murmur: None,
            murmur_volume: 0.6,
            murmur_bus: String::new(),
            fade_secs: 0.4,
        }
    }
}

impl SoundLimit {
    /// The default, with `murmur` for those not heard one by one.
    #[must_use]
    pub fn with_murmur(murmur: &str) -> Self {
        Self {
            murmur: Some(murmur.to_owned()),
            ..Self::default()
        }
    }
}

/// What [`SoundLimit`] has made of the sounds so far.
#[derive(Default)]
struct Heard {
    /// How much of each source is heard for itself, 0 to 1.
    share: std::collections::HashMap<Entity, f32>,
    murmur: Option<u64>,
    /// The murmur's volume and place now.
    level: f32,
    at: Vec3,
}

impl Heard {
    /// Moves every share toward what `rule` gives it. `sources` are those that sound: which, where, and how
    /// loud each is at the ears.
    fn update(&mut self, rule: &SoundLimit, sources: &[(Entity, Vec3, f32)], dt: f32) {
        // What is heard already is a little louder than it is, or two alike change places every frame.
        const KEEPS: f32 = 1.05;
        let mut order: Vec<(f32, usize)> = sources
            .iter()
            .enumerate()
            .map(|(i, (e, _, loud))| {
                let heard = self.share.get(e).is_some_and(|s| *s > 0.5);
                (if heard { loud * KEEPS } else { *loud }, i)
            })
            .collect();
        let last = rule.count.min(order.len());
        if last > 0 && last < order.len() {
            order.select_nth_unstable_by(last, |a, b| b.0.total_cmp(&a.0));
        }
        let step = if rule.fade_secs > 0.0 {
            dt / rule.fade_secs
        } else {
            1.0
        };
        let mut share = std::collections::HashMap::with_capacity(sources.len());
        let (mut power, mut at, mut weight) = (0.0f32, Vec3::ZERO, 0.0f32);
        for (rank, (_, i)) in order.into_iter().enumerate() {
            let (entity, place, loud) = sources[i];
            let wanted = if rank < last { 1.0 } else { 0.0 };
            // A new one is as it is to be: a sound's first moment is what it is known by.
            let now = self
                .share
                .get(&entity)
                .map_or(wanted, |s| s + (wanted - s).clamp(-step, step));
            share.insert(entity, now);
            let lost = loud * (1.0 - now);
            power += lost * lost;
            at += place * lost;
            weight += lost;
        }
        self.share = share;
        // Voices that have nothing to do with each other add up by their power.
        let level = power.sqrt().min(1.0) * rule.murmur_volume;
        self.level += (level - self.level).clamp(-step, step);
        if weight > 0.0 {
            let at = at / weight;
            self.at = match self.murmur {
                Some(_) => self.at + (at - self.at) * (2.0 * dt).min(1.0),
                None => at,
            };
        }
    }

    /// Plays the murmur, where there is one to play.
    fn murmur(&mut self, rule: &SoundLimit, audio: &mut AudioManager, ears: ([f32; 3], [f32; 3])) {
        /// Farther than it is ever put: its loudness is already what the ears get.
        const REACH: f32 = 1.0e6;
        let at = self.at.to_array();
        let playing = self.murmur.filter(|id| audio.is_playing(*id));
        match (playing, &rule.murmur) {
            (Some(id), Some(_)) if self.level > 1e-3 => {
                audio.update_spatial_sink(id, at, ears.0, ears.1, REACH, self.level);
            }
            (Some(id), _) => {
                audio.stop(id);
                self.murmur = None;
            }
            (None, Some(name)) if self.level > 1e-3 && audio.is_loaded(name) => {
                let options = gizmo_audio::PlayOptions::on_bus(&rule.murmur_bus)
                    .looped(true)
                    .volume(self.level)
                    .max_distance(REACH);
                self.murmur = audio.play_3d_with(name, at, ears.0, ears.1, &options).ok();
            }
            (None, _) => self.murmur = None,
        }
    }
}

fn spatial(world: &mut World) {
    let rule = world.get_resource::<SoundLimit>().map(|r| r.clone());
    let mut heard = world.remove_resource::<Heard>();
    if let Some(rule) = rule {
        let mut now = heard.unwrap_or_default();
        limit(world, &rule, &mut now);
        spatial_sources(world, Some(&now));
        let ears = ears_toward(world, now.at);
        if let Some(mut audio) = world.get_resource_mut::<AudioManager>() {
            now.murmur(&rule, &mut audio, ears);
        }
        world.insert_resource(now);
    } else {
        // The rule was taken away: its murmur goes with it.
        if let Some(id) = heard.as_mut().and_then(|h| h.murmur.take()) {
            if let Some(mut audio) = world.get_resource_mut::<AudioManager>() {
                audio.stop(id);
            }
        }
        spatial_sources(world, None);
    }
    #[cfg(feature = "physics")]
    occlude(world);
    // The loops of sources that are gone (a despawned emitter, a cleared scene) stop.
    gizmo_audio::host::stop_orphaned_loops(world);
}

/// Ranks what sounds, or is about to, by how loud it is at the ears.
fn limit(world: &mut World, rule: &SoundLimit, heard: &mut Heard) {
    let ears = listeners(world);
    let dt = world
        .get_resource::<gizmo_core::time::Time>()
        .map_or(1.0 / 60.0, |t| t.raw_dt());
    let sources: Vec<(Entity, Vec3, f32)> = world
        .query::<(Entity, &AudioSource)>()
        .iter()
        .filter(|(_, s)| s.is_3d && (s._internal_sink_id.is_some() || should_autostart(s)))
        .filter_map(|(entity, s)| {
            let at = world_position(world, entity)?;
            // As `spatial_gain` has it at the ears, rodio's own part cancelled.
            let distance = nearest_distance(&ears, at);
            let taper = if s.max_distance > 0.0 {
                (1.0 - distance / s.max_distance).max(0.0)
            } else {
                1.0
            };
            Some((entity, at, taper * s.volume))
        })
        .collect();
    heard.update(rule, &sources, dt);
}

/// The sources that exist: started, placed and pitched.
fn spatial_sources(world: &mut World, heard: Option<&Heard>) {
    if world.get_resource::<AudioManager>().is_some() {
        reverb_zones(world);
    }
    let audio_opt = world.get_resource_mut::<AudioManager>();
    let mut audio = match audio_opt {
        Some(m) => m,
        None => return,
    };

    audio.update(); // Biten sesleri temizler

    // Kamerayı (Listener/Dinleyici) bul — script komut yolu da aynı fonksiyonu çağırıyor.
    let listeners = listeners(world);

    let source_ids: Vec<Entity> = world
        .query::<(Entity, &AudioSource)>()
        .iter()
        .map(|(entity, _)| entity)
        .collect();
    // SAFETY: exclusive `&mut World`; AudioSource is a distinct component type from the
    // read-only Velocity/Transform queries, so this mutable query never aliases them.
    let mut sources = unsafe { world.query_unchecked::<&mut AudioSource>() };

    // Tüm ses kaynaklarını güncelle
    for id in source_ids {
        let mut source = if let Some(s) = sources.get_mut(id) {
            s.clone()
        } else {
            continue;
        };

        // Through its parents: an engine that is a car's child sounds from the car.
        let Some(at) = world_position(world, id) else {
            continue;
        };

        // What `SoundLimit` leaves of it; the component keeps the volume the game gave it.
        source.volume *= heard.and_then(|h| h.share.get(&id).copied()).unwrap_or(1.0);

        let heard_as = Hearing::of(&listeners, at, velocity(world, id));
        let (left_ear_arr, right_ear_arr) = heard_as.ears;

        // Eğer ses henüz çalmıyorsa ve otomatik başlatılacaksa
        if should_autostart(&source) {
            // Started on the scene's mixer bus, so its first sample is priced by that bus — a
            // muted one included — and not by the default bus it would be moved from.
            let options = gizmo_audio::PlayOptions::on_bus(&source.bus)
                .looped(source.loop_sound)
                .volume(source.volume)
                .pitch(source.pitch)
                .max_distance(source.max_distance);
            let sink_result = audio.play_3d_with(
                &source.sound_name,
                at.to_array(),
                left_ear_arr,
                right_ear_arr,
                &options,
            );
            let sink_id = match sink_result {
                Ok(id) => Some(id),
                Err(e) => {
                    tracing::warn!("3D ses çalınamadı '{}': {}", source.sound_name, e);
                    None
                }
            };
            // Denemeyi bir kez yaptık: hem başarıda hem hatada mandalı kaldır. Böylece
            // biten tek-atış yeniden başlamaz ve eksik/başarısız ses her frame yeniden
            // denenip log'u doldurmaz.
            source._internal_sink_id = sink_id;
            source.has_played = true;
            if let Some(mut s) = sources.get_mut(id) {
                s._internal_sink_id = sink_id;
                s.has_played = true;
            }
        }

        // Eğer ses çalıyorsa güncelle (Mesafe ve Doppler)
        if let Some(sink_id) = source._internal_sink_id {
            if !audio.is_playing(sink_id) {
                if !source.loop_sound {
                    // Tek seferlik ses bittiyse ID'yi temizle
                    if let Some(mut s) = sources.get_mut(id) {
                        s._internal_sink_id = None;
                    }
                }
                continue;
            }

            // 1. Mesafe bazlı Volume
            audio.update_spatial_sink(
                sink_id,
                at.to_array(),
                left_ear_arr,
                right_ear_arr,
                source.max_distance,
                source.volume,
            );

            // 2. Doppler Etkisi (Pitch Shift)
            audio.set_pitch(sink_id, source.pitch * heard_as.pitch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_physics_core::Transform;

    /// **A 3D loop stops with its emitter.** The spatial system walks the sources that exist, and
    /// a looping one whose entity was despawned was never visited again: its sound went on (a
    /// bat's wings after the bat was killed — Kazma, 2026-12-23). Discriminating: without the
    /// sweep at the end of the frame the loop is still at its level.
    #[test]
    fn a_spatial_loop_stops_when_its_emitter_is_despawned() {
        const RATE: u32 = 8_000;
        let (mut audio, mut mix) = AudioManager::offline(2, RATE);
        let tone: Vec<f32> = (0..RATE)
            .map(|i| (std::f32::consts::TAU * 200.0 * i as f32 / RATE as f32).sin() * 0.5)
            .collect();
        audio.load_samples("tone", &tone, RATE);
        let mut world = World::new();
        world.insert_resource(audio);
        let emitter = world.spawn();
        world.add_component(emitter, Transform::new(Vec3::new(2.0, 0.0, 0.0)));
        world.add_component(emitter, AudioSource::new("tone").with_loop(true));
        let mut level = |seconds: f32| {
            let out = mix.pull((RATE as f32 * seconds) as usize);
            (out.iter().map(|s| s * s).sum::<f32>() / out.len().max(1) as f32).sqrt()
        };
        game_audio_frame(&mut world);
        assert!(level(0.2) > 0.05, "the loop plays");
        world.despawn(emitter);
        game_audio_frame(&mut world);
        level(0.05);
        let after = level(0.3);
        assert!(after < 1.0e-4, "despawned, and still heard at {after}");
    }

    /// **A wall between a sound and the ears takes its highs, and a door that opens gives them
    /// back.** A voice at 200 Hz and a hiss at 3 kHz behind it: through a closed door the hiss is
    /// nearly gone and the voice is still there, which is what listening at a door is.
    #[cfg(feature = "physics")]
    #[test]
    fn a_closed_door_muffles_what_is_behind_it() {
        use gizmo_physics_core::Collider;
        use gizmo_physics_rigid::components::RigidBody;
        use gizmo_physics_rigid::world::PhysicsWorld;
        const RATE: u32 = 16_000;
        let (mut audio, mut mix) = AudioManager::offline(2, RATE);
        let mixed: Vec<f32> = (0..RATE)
            .map(|i| {
                let t = std::f32::consts::TAU * i as f32 / RATE as f32;
                (t * 200.0).sin() * 0.3 + (t * 3000.0).sin() * 0.3
            })
            .collect();
        audio.load_samples("voice", &mixed, RATE);
        let mut world = World::new();
        world.insert_resource(audio);
        let emitter = world.spawn();
        world.add_component(emitter, Transform::new(Vec3::new(4.0, 0.0, 0.0)));
        world.add_component(emitter, AudioSource::new("voice").with_loop(true));
        let door = world.spawn();
        let with_door = |x: f32| {
            let mut physics = PhysicsWorld::new();
            physics.add_body(
                gizmo_physics_core::BodyHandle::from_id(door.id()),
                RigidBody::new_static(),
                Transform::new(Vec3::new(2.0, 0.0, x)),
                Velocity::default(),
                Collider::box_collider(Vec3::new(0.05, 2.0, 1.0)),
            );
            physics
        };
        // How loud 200 Hz and 3 kHz are in the left ear, once everything has settled.
        let mut heard = |world: &mut World| {
            for _ in 0..40 {
                game_audio_frame(world);
                mix.pull(RATE as usize / 60);
            }
            let out = mix.pull(RATE as usize / 5);
            let left: Vec<f32> = out.iter().step_by(2).copied().collect();
            [200.0f32, 3000.0].map(|hz| {
                let (mut s, mut c) = (0.0, 0.0);
                for (i, v) in left.iter().enumerate() {
                    let t = std::f32::consts::TAU * hz * i as f32 / RATE as f32;
                    s += v * t.sin();
                    c += v * t.cos();
                }
                (s * s + c * c).sqrt() * 2.0 / left.len() as f32
            })
        };
        world.insert_resource(with_door(0.0));
        let through_everything = heard(&mut world);
        world.insert_resource(SoundOcclusion {
            per_wall: 0.8,
            ..SoundOcclusion::default()
        });
        let closed = heard(&mut world);
        world.insert_resource(with_door(5.0));
        let open = heard(&mut world);
        for (a, b) in open.iter().zip(&through_everything) {
            assert!(
                (a / b - 1.0).abs() < 0.02,
                "{open:?} {through_everything:?}"
            );
        }
        assert!(
            closed[0] > 0.4 * open[0],
            "the voice: {closed:?} of {open:?}"
        );
        assert!(
            closed[1] < 0.06 * open[1],
            "the hiss: {closed:?} of {open:?}"
        );

        // Its own body, a character, and another layer are no wall; a doorway's edge is half of one.
        let rule = SoundOcclusion::default();
        let (ear, at) = (Vec3::ZERO, Vec3::new(4.0, 0.0, 0.0));
        world.insert_resource(with_door(0.0));
        assert!((rule.between(&world, ear, at, None) - 0.6).abs() < 1e-5);
        assert_eq!(rule.between(&world, ear, at, Some(door)), 0.0);
        let other = SoundOcclusion { mask: 2, ..rule };
        assert_eq!(other.between(&world, ear, at, None), 0.0);
        world.insert_resource(with_door(1.0));
        let edge = rule.between(&world, ear, at, None);
        assert!(edge > 0.05 && edge < 0.55, "{edge}");
        world.insert_resource(with_door(0.0));
        world.add_component(
            door,
            gizmo_physics_core::components::CharacterController::default(),
        );
        assert_eq!(rule.between(&world, ear, at, None), 0.0);
    }

    /// **Of two hundred voices the thirty-two nearest are heard, and the rest are a murmur from where they
    /// stand.** The near ones speak at 300 Hz, the far at 500; the murmur is at 900.
    #[test]
    fn a_crowd_is_its_nearest_voices_and_a_murmur() {
        const RATE: u32 = 16_000;
        let (mut audio, mut mix) = AudioManager::offline(2, RATE);
        for (name, hz) in [("near", 300.0f32), ("far", 500.0), ("murmur", 900.0)] {
            let tone: Vec<f32> = (0..RATE)
                .map(|i| (std::f32::consts::TAU * hz * i as f32 / RATE as f32).sin() * 0.02)
                .collect();
            audio.load_samples(name, &tone, RATE);
        }
        let mut world = World::new();
        world.insert_resource(audio);
        // (All in front and to the right; the ears are at the origin, the right one toward +X.)
        let crowd: Vec<Entity> = (0..200)
            .map(|i| {
                let (name, away) = if i < 32 {
                    ("near", 3.0 + i as f32 * 0.05)
                } else {
                    ("far", 12.0 + (i % 40) as f32 * 0.1)
                };
                let e = world.spawn();
                world.add_component(e, Transform::new(Vec3::new(away, 0.0, 0.0)));
                let source = AudioSource::new(name).with_loop(true);
                world.add_component(e, source.with_max_distance(40.0));
                e
            })
            .collect();
        let mut heard = |world: &mut World| {
            for _ in 0..90 {
                game_audio_frame(world);
                mix.pull(RATE as usize / 60);
            }
            let out = mix.pull(RATE as usize / 5);
            [0, 1].map(|ear| {
                let one: Vec<f32> = out.iter().skip(ear).step_by(2).copied().collect();
                [300.0f32, 500.0, 900.0].map(|hz| {
                    let (mut s, mut c) = (0.0, 0.0);
                    for (i, v) in one.iter().enumerate() {
                        let t = std::f32::consts::TAU * hz * i as f32 / RATE as f32;
                        s += v * t.sin();
                        c += v * t.cos();
                    }
                    (s * s + c * c).sqrt() * 2.0 / one.len() as f32
                })
            })
        };
        let all = heard(&mut world)[1];
        assert!(all[0] > 0.01 && all[1] > 0.01 && all[2] < 1e-3, "{all:?}");
        world.insert_resource(SoundLimit::with_murmur("murmur"));
        let [left, right] = heard(&mut world);
        assert!((right[0] / all[0] - 1.0).abs() < 0.05, "{right:?} {all:?}");
        assert!(right[1] < 0.01 * all[1], "{right:?} {all:?}");
        assert!(right[2] > 3e-3 && right[2] > left[2], "{left:?} {right:?}");

        // One of the far comes near: it is heard, in place of the farthest of the near.
        world.add_component(crowd[100], Transform::new(Vec3::new(2.0, 0.0, 0.0)));
        let came = heard(&mut world)[1];
        assert!(came[1] > 5e-3, "{came:?}");
        let count = world.get_resource::<Heard>().map(|h| {
            let whole = h.share.values().filter(|s| **s > 0.99).count();
            (whole, h.share.values().filter(|s| **s < 0.01).count())
        });
        assert_eq!(count, Some((32, 168)));

        // They go, and the murmur with them.
        for e in &crowd[32..] {
            world.despawn(*e);
        }
        assert!(heard(&mut world)[1][2] < 1e-4);
        world.remove_resource::<SoundLimit>();
        assert!((heard(&mut world)[1][0] / all[0] - 1.0).abs() < 0.05);
    }

    /// **The listener is where the frame is drawn from.** With no camera marked `primary` the frame
    /// is drawn from the first camera (`active_camera`), and the listener searched for a primary
    /// alone and stayed at the origin.
    #[test]
    fn the_listener_stands_at_the_camera_the_frame_is_drawn_from() {
        use gizmo_renderer::Camera;
        let mut world = World::new();
        let camera = world.spawn();
        world.add_component(camera, Camera::new(1.0, 0.1, 1000.0, false));
        world.add_component(camera, Transform::new(Vec3::new(5.0, 1.0, -2.0)));
        assert_eq!(
            gizmo_renderer::components::active_camera(&world),
            Some(camera)
        );
        assert_eq!(listener(&world).position, Vec3::new(5.0, 1.0, -2.0));
    }

    /// Regression: the listener's ears used to be square to `Transform.rotation` while the
    /// camera aimed by yaw/pitch fields of its own, and the tree wrote that rotation with two
    /// conventions, neither the camera's: under the simple scene's the ears were **exactly
    /// inverted**, under `FpsLook`'s they sat one behind the other. Since 2026-11-15 the rotation
    /// *is* the aim, so the ears and the view are square by construction; this walks a full turn
    /// of yaw and holds the listener to the camera's right.
    #[test]
    fn the_listener_hears_along_the_camera_s_own_right_vector() {
        use gizmo_renderer::Camera;

        for step in 0..12 {
            let yaw = step as f32 / 12.0 * std::f32::consts::TAU - std::f32::consts::PI;
            let pitch = 0.3 - step as f32 * 0.05;

            let mut world = World::new();
            let entity = world.spawn();
            world.add_component(entity, Camera::new(1.0, 0.1, 1000.0, true));
            world.add_component(
                entity,
                Transform::new(Vec3::new(1.0, 2.0, 3.0))
                    .with_rotation(Camera::rotation_from(yaw, pitch)),
            );

            let heard = listener(&world);
            let want = Camera::right_from(yaw);
            assert!(
                heard.right.dot(want) > 0.999,
                "yaw {yaw:.2}: ears point {:?}, camera's right is {want:?}",
                heard.right
            );

            // And the thing the mirroring actually broke: a sound on the camera's right must be
            // nearer the right ear.
            let (left, right) = heard.ears();
            let probe = heard.position + want * 5.0;
            let d = |ear: [f32; 3]| (probe - Vec3::new(ear[0], ear[1], ear[2])).length();
            assert!(
                d(right) < d(left),
                "yaw {yaw:.2}: a sound on the right was nearer the LEFT ear"
            );
        }
    }

    /// **A sound mounted on something is heard from there, and moves as it does.** A siren on a car's
    /// roof 300 m out, the car coming at 60 m/s and the listener in it: at its place, unshifted; and for
    /// one who stands there, higher. Discriminating: read off its own `Transform` it is at the world's
    /// origin, past its reach, and at rest.
    #[cfg(feature = "physics")]
    #[test]
    fn a_sound_on_a_child_is_heard_from_its_parent() {
        use gizmo_core::hierarchy::HierarchyExt;
        const RATE: u32 = 8_000;
        let heard = |riding: bool| {
            let (mut audio, mut mix) = AudioManager::offline(2, RATE);
            let tone: Vec<f32> = (0..RATE)
                .map(|i| (std::f32::consts::TAU * 200.0 * i as f32 / RATE as f32).sin() * 0.5)
                .collect();
            audio.load_samples("siren", &tone, RATE);
            let mut world = World::new();
            world.insert_resource(audio);
            let car = world.spawn_bundle((
                Transform::new(Vec3::new(300.0, 0.0, 0.0)),
                Velocity::new(Vec3::new(-60.0, 0.0, 0.0)),
            ));
            let siren = world.spawn_bundle((
                Transform::new(Vec3::Y),
                AudioSource::new("siren").with_loop(true),
            ));
            world.add_child(car, siren);
            let ear = world.spawn_bundle((Transform::new(Vec3::Z), AudioListener));
            if riding {
                world.add_child(car, ear);
            } else {
                world.add_component(ear, Transform::new(Vec3::new(290.0, 0.0, 0.0)));
            }
            game_audio_frame(&mut world);
            mix.pull(RATE as usize / 10);
            let out = mix.pull(RATE as usize);
            let left: Vec<f32> = out.iter().step_by(2).copied().collect();
            let rises = left.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0);
            (rises.count(), left.iter().fold(0.0f32, |m, s| m.max(*s)))
        };
        let (hz, loud) = heard(true);
        assert!(loud > 0.2 && hz.abs_diff(200) <= 2, "{hz} Hz at {loud}");
        // c / (c - 60) = 1.21
        let (hz, loud) = heard(false);
        assert!(loud > 0.1 && hz.abs_diff(242) <= 3, "{hz} Hz at {loud}");
    }

    /// A split screen: two players, each with ears, a camera behind each and a minimap over both.
    fn two_players(world: &mut World, apart: f32) -> [Entity; 2] {
        use gizmo_renderer::components::Viewport;
        use gizmo_renderer::Camera;
        let mut camera = |at: Vec3, yaw: f32, pitch: f32, primary: bool, x: f32| {
            let entity = world.spawn();
            let camera = Camera::new(1.0, 0.1, 1000.0, primary);
            world.add_component(
                entity,
                camera.with_viewport(Viewport::new(x, 0.0, 0.5, 1.0)),
            );
            world.add_component(
                entity,
                Transform::new(at).with_rotation(Camera::rotation_from(yaw, pitch)),
            );
        };
        let (a, b) = (Vec3::ZERO, Vec3::new(apart, 0.0, 0.0));
        // The first looks along -Z, the second the other way.
        let quarter = std::f32::consts::FRAC_PI_2;
        for (at, yaw, primary, x) in [(a, -quarter, true, 0.0), (b, quarter, false, 0.5)] {
            let ahead = Camera::rotation_from(yaw, 0.0) * -Vec3::Z;
            camera(at - ahead * 5.0 + Vec3::Y * 2.0, yaw, -0.3, primary, x);
        }
        camera(Vec3::new(0.0, 200.0, 0.0), 1.0, -1.5, false, 0.0);
        [a, b].map(|at| world.spawn_bundle((Transform::new(at), AudioListener)))
    }

    /// **Every player of a split screen has ears.** Two of them, back to back and 300 m apart: a sound
    /// beside the second is as loud as one beside the first, and on the side that player sees it on.
    /// Discriminating: with only the first heard, what is beside the second is past its reach.
    #[test]
    fn a_split_screen_is_heard_from_each_player() {
        const RATE: u32 = 8_000;
        let tone: Vec<f32> = (0..RATE)
            .map(|i| (std::f32::consts::TAU * 200.0 * i as f32 / RATE as f32).sin() * 0.5)
            .collect();
        // Left and right level of a sound at `at`.
        let heard = |at: Vec3| {
            let (mut audio, mut mix) = AudioManager::offline(2, RATE);
            audio.load_samples("tone", &tone, RATE);
            let mut world = World::new();
            world.insert_resource(audio);
            two_players(&mut world, 300.0);
            world.spawn_bundle((Transform::new(at), AudioSource::new("tone").with_loop(true)));
            game_audio_frame(&mut world);
            mix.pull(RATE as usize / 10);
            let out = mix.pull(RATE as usize / 2);
            [0, 1].map(|ear| {
                let one = out.iter().skip(ear).step_by(2);
                (one.map(|s| s * s).sum::<f32>() * 2.0 / out.len() as f32).sqrt()
            })
        };
        let first = heard(Vec3::new(3.0, 0.0, 0.0));
        // To the second's right, which is the world's left.
        let second = heard(Vec3::new(297.0, 0.0, 0.0));
        assert!(first[1] > first[0] && first[1] > 0.05, "{first:?}");
        for ear in [0, 1] {
            assert!(
                (first[ear] - second[ear]).abs() < 0.01,
                "beside the first {first:?}, beside the second {second:?}"
            );
        }
    }

    /// **A sound that goes from one player to the other does not jump.** Neither its side nor its
    /// pitch, where the nearest listener changes and the two hear it on opposite sides and moving
    /// opposite ways.
    #[test]
    fn a_sound_passes_between_two_listeners_without_a_jump() {
        let mut world = World::new();
        two_players(&mut world, 40.0);
        let listeners = listeners(&world);
        let hears = |x: f32| {
            let at = Vec3::new(x, 0.0, 4.0);
            let heard = Hearing::of(&listeners, at, Vec3::new(60.0, 0.0, 0.0));
            let [left, right] = [heard.ears.0, heard.ears.1].map(|e| Vec3::from(e).distance(at));
            (left - right, heard.pitch)
        };
        let mut last = hears(0.0);
        let mut turned = 0.0f32;
        for step in 1..=4000 {
            let now = hears(step as f32 * 0.01);
            assert!(
                (now.0 - last.0).abs() < 0.002 && (now.1 - last.1).abs() < 0.002,
                "at {} m: {last:?} then {now:?}",
                step as f32 * 0.01
            );
            turned = turned.max((now.1 - 1.0).abs());
            last = now;
        }
        assert!(turned > 0.1, "and it is shifted at all: {turned}");
    }

    /// Ears turn as the view of their own player, not as the first camera or the minimap's; players
    /// who share one screen all turn as it does.
    #[test]
    fn each_listener_is_turned_as_its_own_view() {
        use gizmo_renderer::Camera;
        let mut world = World::new();
        // Side by side, each camera nearly as near to the other's player.
        two_players(&mut world, 2.0);
        let rights: Vec<Vec3> = listeners(&world).iter().map(|l| l.right).collect();
        assert!(rights[0].dot(Vec3::X) > 0.999 && rights[1].dot(-Vec3::X) > 0.999);

        let mut world = World::new();
        let camera = world.spawn();
        world.add_component(camera, Camera::new(1.0, 0.1, 1000.0, true));
        world.add_component(
            camera,
            Transform::new(Vec3::Y * 9.0).with_rotation(Camera::rotation_from(0.7, -1.0)),
        );
        for x in [0.0, 4.0, 8.0] {
            world.spawn_bundle((Transform::new(Vec3::X * x), AudioListener));
        }
        let shared = listeners(&world);
        assert_eq!(shared.len(), 3);
        assert!(shared
            .iter()
            .all(|l| l.right.dot(Camera::right_from(0.7)) > 0.999));
    }

    /// A third-person camera hangs behind the character: with an `AudioListener` on the
    /// character, the ears are at the character, still turned as the camera is — a sound on the
    /// screen's right in the right ear — and with no camera, turned as the character is.
    #[test]
    fn an_audio_listener_puts_the_ears_on_its_entity() {
        use gizmo_renderer::Camera;
        let mut world = World::new();
        let camera = world.spawn();
        world.add_component(camera, Camera::new(1.0, 0.1, 1000.0, true));
        world.add_component(
            camera,
            Transform::new(Vec3::new(0.0, 3.0, 5.0))
                .with_rotation(Camera::rotation_from(0.0, -0.3)),
        );
        let hero = world.spawn();
        world.add_component(hero, Transform::new(Vec3::new(0.0, 1.6, 0.0)));
        world.add_component(hero, Velocity::new(Vec3::new(2.0, 0.0, 0.0)));
        assert_eq!(
            listener(&world).position,
            Vec3::new(0.0, 3.0, 5.0),
            "the camera's, without one"
        );

        world.add_component(hero, AudioListener);
        let heard = listener(&world);
        assert_eq!(heard.position, Vec3::new(0.0, 1.6, 0.0));
        assert_eq!(heard.velocity, Vec3::new(2.0, 0.0, 0.0));
        assert!(
            heard.right.dot(Camera::right_from(0.0)) > 0.999,
            "turned as the camera is"
        );

        world.despawn(camera);
        world.add_component(
            hero,
            Transform::new(Vec3::new(0.0, 1.6, 0.0)).with_rotation(
                gizmo_math::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            ),
        );
        let alone = listener(&world);
        assert!(
            alone
                .right
                .distance(gizmo_math::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2) * Vec3::X)
                < 1e-5,
            "with no camera, turned as the character is: {:?}",
            alone.right
        );
    }

    // Regression: a finished one-shot 3D sound used to auto-restart every frame because the
    // guard only checked `_internal_sink_id.is_none() && is_3d`, and finishing the sound
    // cleared the sink id — re-satisfying the guard. `has_played` must latch that off.
    #[test]
    fn finished_one_shot_does_not_restart() {
        let mut s = AudioSource::new("boom"); // is_3d=true, has_played=false, sink=None
        assert!(
            should_autostart(&s),
            "fresh 3D source should auto-start once"
        );

        // Simulate the system starting playback.
        s.has_played = true;
        s._internal_sink_id = Some(42);
        assert!(!should_autostart(&s), "must not restart while playing");

        // One-shot finishes → system clears the sink id.
        s._internal_sink_id = None;
        assert!(
            !should_autostart(&s),
            "finished one-shot must stay stopped (was the infinite-repeat bug)"
        );
    }

    /// Still true, and no longer the whole story: a flat source is not the *spatial* system's to
    /// start — it has no position to update — but it is started, by
    /// `gizmo_audio::host::play_flat_sources`. Until that existed, `is_3d` was a flag that chose
    /// *how* a source played and silently chose *whether* it played at all.
    #[test]
    fn non_3d_source_never_autostarts() {
        let mut s = AudioSource::new("ui_click");
        s.is_3d = false;
        assert!(
            !should_autostart(&s),
            "2D sources are not handled by the spatial system"
        );
    }

    /// The system function itself, which had no test at all — the two above cover
    /// `should_autostart`, its helper.
    ///
    /// Its documented precondition is an `AudioManager` resource, and its first act is to return
    /// when there is none. A game without audio — a headless server, a test, a build with the
    /// feature off — must therefore run it harmlessly rather than panic on the missing resource,
    /// and nothing checked that. Found by the sweep in
    /// `crates/gizmo/tests/unmentioned_api.rs`, which reported the system as mentioned nowhere
    /// and covered by nothing; being opt-in explains the first half and not the second.
    #[test]
    fn the_system_is_inert_without_an_audio_manager() {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Transform::new(Vec3::ZERO));
        world.add_component(e, AudioSource::new("boom"));
        audio_spatial_system(&mut world, 1.0 / 60.0); // must not panic
        assert!(
            !world
                .query::<&AudioSource>()
                .get(e)
                .expect("the source is still there")
                .has_played,
            "with no AudioManager nothing may be started"
        );
    }

    /// The loading rule, without a device — the rule itself lives in `gizmo_audio::host`; this
    /// is the frame's copy of the question, kept because the frame is what calls it.
    #[test]
    fn a_name_the_game_loaded_is_left_alone_and_a_failure_is_not_retried() {
        let named = vec![
            "demo/assets/audio/engine.wav".to_string(),
            "music".to_string(),
            "demo/assets/audio/engine.wav".to_string(), // two sources, one file
            String::new(),                              // the studio adds `AudioSource::new("")`
        ];
        let mut attempted = std::collections::HashSet::new();

        // "music" is already registered by the game; the empty name is not a name.
        let first = gizmo_audio::host::sounds_to_load(&named, |n| n == "music", &attempted);
        assert_eq!(first, vec!["demo/assets/audio/engine.wav".to_string()]);

        // The file is missing → the attempt is latched, and the next frame asks for nothing.
        attempted.insert(first[0].clone());
        assert!(gizmo_audio::host::sounds_to_load(&named, |n| n == "music", &attempted).is_empty());
    }

    /// A world with no `AudioSource` in it must not open an output device, and a machine with no
    /// device must be asked exactly once.
    #[test]
    fn a_world_with_no_sources_never_opens_a_device() {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Transform::new(Vec3::ZERO));

        gizmo_audio::host::ensure_audio_manager(&mut world);

        assert!(
            world.get_resource::<AudioManager>().is_none(),
            "an audio-less scene must not hold the device"
        );
        assert!(
            world
                .get_resource::<gizmo_audio::host::AudioLoadState>()
                .is_none(),
            "and nothing was tried, so there is nothing to remember"
        );
    }

    /// The whole frame runs on a world with audio in it and no device behind it — the case every
    /// CI runner and headless server is in. It must be silent, not fatal, and must not try again.
    #[test]
    fn the_audio_frame_is_inert_when_the_device_cannot_be_opened() {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Transform::new(Vec3::ZERO));
        world.add_component(e, AudioSource::new("demo/assets/audio/engine.wav"));

        audio_frame(&mut world, 1.0 / 60.0); // must not panic, with or without a sound card

        if world.get_resource::<AudioManager>().is_none() {
            // No device on this machine: the failure is latched, so frame two does not re-probe.
            assert!(
                world
                    .get_resource::<gizmo_audio::host::AudioLoadState>()
                    .expect("the attempt is remembered")
                    .device_failed
            );
        }
    }

    /// **End to end, on a real sound card**, which is the only way to prove the thing this fix is
    /// about: a scene-authored source naming a file plays it, without the game loading anything.
    ///
    /// `#[ignore]` for the usual reason — a CI runner has no output device, and
    /// `AudioManager::new` fails there. Run with `cargo test -p gizmo-engine --lib -- --ignored`.
    #[test]
    #[ignore = "needs an audio output device"]
    fn a_scene_authored_source_plays_its_file_with_no_game_code() {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Transform::new(Vec3::ZERO));
        world.add_component(
            e,
            AudioSource::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../demo/assets/audio/engine.wav"
            )),
        );

        audio_frame(&mut world, 1.0 / 60.0);

        let manager = world
            .get_resource::<AudioManager>()
            .expect("a scene with a source opens the device");
        let sources = world.query::<&AudioSource>();
        let source = sources.get(e).unwrap();
        let sink = source
            ._internal_sink_id
            .expect("the source must have been started");
        assert!(manager.is_playing(sink), "and the sink must be live");
    }

    /// ⏹ has to reach the device, because the snapshot it restores cannot.
    #[test]
    #[ignore = "needs an audio output device"]
    fn stopping_the_session_stops_the_sounds() {
        let mut world = World::new();
        let e = world.spawn();
        world.add_component(e, Transform::new(Vec3::ZERO));
        let mut source = AudioSource::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../demo/assets/audio/engine.wav"
        ));
        source.loop_sound = true;
        world.add_component(e, source);

        audio_frame(&mut world, 1.0 / 60.0);

        let sink = world
            .query::<&AudioSource>()
            .get(e)
            .unwrap()
            ._internal_sink_id
            .expect("the looping source was started");
        let mut manager = world.get_resource_mut::<AudioManager>().unwrap();
        assert!(manager.is_playing(sink), "…and is playing before ⏹");
        assert_eq!(manager.stop_all(), 1, "one live sink was stopped");

        // `stop()` is a request to rodio's mixing thread, not a state change on this one: the
        // queue drains over there, so `is_playing` (which asks whether the sink is empty) turns
        // false shortly after rather than instantly. Poll with a ceiling instead of sleeping a
        // fixed guess — a stop that never lands is exactly what this test is for.
        let mut silent = false;
        for _ in 0..100 {
            manager.update();
            if !manager.is_playing(sink) {
                silent = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(silent, "the sound was still playing a second after ⏹");
    }

    /// A sound placed in the world plays with the frame: the game only adds the `AudioSource` and
    /// the `AudioManager`, and calls nothing — headless here, as in a window.
    #[test]
    fn a_sound_placed_in_the_world_plays_without_the_game_calling_anything() {
        let (mut audio, mut mix) = AudioManager::offline(2, 44_100);
        let hum: Vec<f32> = (0..44_100).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        audio.load_samples("hum", &hum, 44_100);
        let mut world = World::new();
        world.insert_resource(audio);
        let source = world.spawn_bundle((
            Transform::new(Vec3::new(1.0, 0.0, 0.0)),
            AudioSource::new("hum").with_loop(true),
        ));
        let mut run = crate::simple::HeadlessFrames::new(world);
        run.frame(1.0 / 60.0, |_, _, _, _| {});
        let started = run
            .world
            .get::<AudioSource>(source)
            .is_some_and(|s| s.has_played && s._internal_sink_id.is_some());
        assert!(started, "the source was not started");
        run.frame(1.0 / 60.0, |_, _, _, _| {});
        let heard = mix.pull(2048).iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(heard > 0.01, "nothing was heard: peak {heard}");
    }

    /// The mix takes a zone's reverb while the ears are inside it, comes up to full over its fade,
    /// and loses it on the way out; where the listener has never been in a zone, a reverb set by
    /// hand is left alone.
    #[test]
    fn a_reverb_zone_is_heard_from_inside_it() {
        use gizmo_audio::reverb::Reverb;
        use gizmo_audio::{ActiveReverbZone, ReverbZone};
        let (audio, _mix) = AudioManager::offline(2, 44_100);
        let mut world = World::new();
        world.insert_resource(audio);
        let ears = world.spawn_bundle((Transform::new(Vec3::new(20.0, 0.0, 0.0)), AudioListener));
        let hall = Reverb::hall();
        let zone = world.spawn_bundle((
            Transform::new(Vec3::ZERO),
            ReverbZone::new([4.0, 3.0, 4.0], hall).with_fade(2.0),
        ));
        let hear_at = |world: &mut World, x: f32| {
            world
                .query_mut::<&mut Transform>()
                .get_mut(ears)
                .unwrap()
                .position = Vec3::new(x, 0.0, 0.0);
            audio_spatial_system(world, 1.0 / 60.0);
            (
                world.get_resource::<AudioManager>().unwrap().reverb(),
                world.get_resource::<ActiveReverbZone>().map(|a| a.0),
            )
        };
        // In the open, and a reverb the game set itself: not touched.
        let by_hand = Reverb::room();
        world
            .get_resource_mut::<AudioManager>()
            .unwrap()
            .set_reverb(Some(by_hand));
        assert_eq!(hear_at(&mut world, 20.0).0, Some(by_hand));
        // A metre in: half way up the two-metre fade.
        let (heard, active) = hear_at(&mut world, 3.0);
        let heard = heard.expect("inside the zone");
        assert_eq!(active, Some(Some(zone.id())));
        assert!((heard.wet - hall.wet * 0.5).abs() < 1e-4, "{}", heard.wet);
        assert_eq!(heard.room, hall.room);
        // Deep inside: all of it.
        assert_eq!(hear_at(&mut world, 0.0).0, Some(hall));
        // Out again: the open air.
        let (heard, active) = hear_at(&mut world, 9.0);
        assert_eq!(heard, None);
        assert_eq!(active, Some(None));
    }
}
