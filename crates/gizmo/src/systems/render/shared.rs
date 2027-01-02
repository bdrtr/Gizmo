//! Per-frame render *setup* shared between the two render paths.
//!
//! The engine has two renderers: the game's DEFERRED path (`default_render_pass`
//! → `passes.rs`, full G-buffer + SSAO/SSR/SSGI/TAA) and the studio's FORWARD
//! editor path (`gizmo-studio::execute_render_pipeline`, plus grid/gizmo/collider
//! overlays). The passes genuinely differ and stay separate, but the per-frame
//! *setup* that feeds them — light collection, shadow cascades, batching and
//! frustum culling — is the same, and it used to be copy-pasted between the two
//! files. Every fix to that setup then had to be applied twice, and whenever it
//! wasn't the two renderers silently diverged (the "derive cascade splits from
//! the camera" and "cull shadow casters against the light frustum, not the camera
//! frustum" fixes both had to be duplicated). This module single-sources it.

use crate::core::World;
use crate::math::{Vec3, Vec4};
use crate::renderer::components::{DirectionalLight, LightRole, PointLight, RectLight, SpotLight};
use crate::renderer::gpu_types::LightData;
use crate::renderer::local_shadows::{LocalShadowCaster, LocalShadows};
use crate::renderer::MAX_LIGHTS;
use gizmo_core::Entity;
use gizmo_physics_core::components::{GlobalTransform, Transform};

/// The authored look of the camera the game renders from, or `None` if it carries none.
///
/// **One function because "which camera is graded" must have one answer.** The look is a
/// [`PostProcess`](crate::renderer::components::PostProcess) component on a camera, and both hosts
/// need it: the game's frame grades what it draws, and the editor's viewport has to preview the
/// same grade or its picture is a lie about the shipped one. Two implementations of "primary, else
/// the first" is exactly the kind of duplication this module exists to end — the cascade-split and
/// shadow-culling fixes both had to be applied twice before it did.
///
/// The rule is the same one `default_render_pass` picks its matrices with, and the same one the
/// audio listener follows: the camera flagged `primary`, falling back to the first camera in the
/// world so the answer never depends on ECS iteration order.
///
/// Note that the editor's own viewport camera is deliberately **not** consulted. What is being
/// previewed is the scene's look, not the look of the tool looking at it.
pub fn active_camera_grade(world: &World) -> Option<crate::renderer::components::PostProcess> {
    camera_grade(world, crate::renderer::components::active_camera(world)?)
}

/// [`active_camera_grade`] for a given camera — what each view of a split screen is graded by.
pub fn camera_grade(
    world: &World,
    camera: Entity,
) -> Option<crate::renderer::components::PostProcess> {
    world
        .query::<&crate::renderer::components::PostProcess>()
        .get(camera)
        .copied()
}

/// Point + spot + sun lights collected from the world for one frame, ready to be
/// dropped into `SceneUniforms`.
pub struct SceneLights {
    /// The [`MAX_LIGHTS`] most important point/spot lights for this frame, nearest first
    /// (see [`collect_scene_lights`] for what "most important" means and why the order matters).
    pub lights: [LightData; MAX_LIGHTS],
    /// How many entries of `lights` are live this frame; the rest are stale and must not be
    /// read.
    pub num_lights: u32,
    /// How many of the live lights a baked-lit surface takes direct light from — those not
    /// `in_bake`. They are the first this many of `lights`, in rank order, so that every cluster's list
    /// (ascending indices) starts with them and a baked-lit surface's loop stops at the first that is
    /// not one of them.
    pub unbaked_lights: u32,
    /// Direction the sun points along (normalized). Default down-vector when the
    /// scene has no `LightRole::Sun`.
    pub sun_dir: Vec3,
    /// Sun colour in rgb, intensity in w. `w == 0` means "no sun" — the deferred
    /// lighting shader keys off this exactly like the old inline code did.
    pub sun_col: Vec4,
    /// Whether the scene actually contains a `LightRole::Sun`. The studio forward
    /// shader signals "sun present" through `sun_direction.w` (1.0 vs 0.0); this
    /// carries that bit so the studio path stays behaviourally identical.
    pub has_sun: bool,
    /// The sun's angular radius, radians — its shadows' softness (0 with no sun).
    pub sun_angular_radius: f32,
    /// The sun's contact-shadow length, metres (0 = off, and with no sun).
    pub sun_contact_shadow_length: f32,
    /// The lights in `lights` that cast shadows (`casts_shadows`), as `(slot, what it casts over)`
    /// in rank order — what [`LocalShadows::plan`] lays the frame's shadow layers out from.
    pub shadow_casters: Vec<(usize, LocalShadowCaster)>,
    /// The lights in `lights` that look for contact shadows toward them, as `(slot, metres)`.
    pub contact_shadows: Vec<(usize, f32)>,
}

/// One light that *could* go in the frame's array, with the key that decides whether it does.
struct Candidate {
    data: LightData,
    /// What it casts a shadow over, if it casts one.
    shadow: Option<LocalShadowCaster>,
    /// How far toward it each pixel looks for a contact shadow, metres; 0 for none.
    contact: f32,
    /// Distance from the camera to the light's sphere of influence — `0.0` when the camera is
    /// inside it. Ascending: the lights whose light actually reaches the viewer come first.
    surface_dist: f32,
    /// How far this light throws, as a tie-break among the many that all score `0.0` above.
    /// Descending: between two lights around the camera, the brighter/larger one matters more.
    reach: f32,
    /// Final tie-break, and the reason the selection is stable: entity id is a property of the
    /// world, not of iteration order.
    entity_id: u32,
    /// The light's `in_bake`: a baked-lit surface already holds its direct light.
    in_bake: bool,
}

/// The smallest sphere around what a spot light reaches: the points within `radius` of `position`
/// and within `outer_angle` of `direction` — a cone capped by a sphere. Its middle lies on the axis,
/// `radius / (2 cos θ)` from the light, and that is its radius too: it holds the light itself, the cap's
/// tip and the rim where the cap meets the cone, and so all of it. Smaller than the light's own sphere
/// below 60°, and nothing behind the light — a car's headlights do not reach the road behind the car,
/// and the clusters there need not list them. Wider, it is the light's own sphere.
#[must_use]
pub fn spot_bounds(position: Vec3, direction: Vec3, radius: f32, outer_angle: f32) -> (Vec3, f32) {
    let c = outer_angle.cos();
    let direction = direction.normalize_or_zero();
    if c <= 0.5 || direction == Vec3::ZERO || !radius.is_finite() {
        return (position, radius);
    }
    let r = radius / (2.0 * c);
    (position + direction * r, r)
}

/// Collect the scene's dynamic lights (point + spot, capped at [`MAX_LIGHTS`]) and the sun.
///
/// Each light's world transform prefers a synced `GlobalTransform` (so a parented
/// light follows its parent, matching how meshes are placed) and falls back to the
/// light's own `Transform` when it has none — the same robustness the camera path
/// uses. Previously the game path queried `(&Light, &GlobalTransform)` (dropping
/// any light without a global) while the studio path read the raw `Transform`
/// (ignoring parenting); this unifies both onto the correct-and-robust rule.
///
/// # Which lights survive the cap, and why it is not "the first ten"
///
/// The shader array holds [`MAX_LIGHTS`] — the constant, deliberately not a number written here:
/// it has been 10, then 32, then 256 within one week, and this line said "32" for a day after the
/// last of those. It used to be
/// filled in ECS iteration order, `break`-ing on the first light that did not fit, which had three
/// consequences, all visible:
///
/// 1. **Distance did not enter into it.** A light 500 units behind the camera took a slot from one
///    lighting the wall in front of it.
/// 2. **Point lights starved spot lights.** Points were collected in their own loop first, so a
///    full array of points anywhere in the level meant no spotlight was lit at all — and the studio's
///    "cast shadows from the first light" rule then followed that arbitrary choice.
/// 3. **The chosen set changed as the world changed shape.** Archetype iteration order is stable
///    only while the archetype set is: spawning, despawning or adding a component reorders it, so
///    which lights were live could change from frame to frame with the scene standing still.
///    That reads as flicker, and it is the reason this is ranked rather than merely capped.
///
/// So every light is now scored against the camera and the best [`MAX_LIGHTS`] win, points and
/// spots competing in one pool. The score is the distance from `cam_pos` to the light's **sphere
/// of influence** (`radius`), which is exact rather than a heuristic: every lighting shader
/// windows attenuation with `clamp(1 - (d/r)^4, 0, 1)`, so a light contributes precisely nothing
/// past its radius. Lights reaching the camera all score `0.0` and are then ordered by
/// `intensity * radius`, and any remaining tie by entity id — which is what makes the selection a
/// pure function of the world state, and therefore the same on every frame that state is.
///
/// Lights whose sphere of influence does not reach the **camera frustum** are dropped before the
/// ranking runs: nothing they light is on screen, so a slot spent on one is a slot taken from a
/// light that is. `Frustum::intersects_sphere` is a plane test that errs toward keeping (a sphere
/// straddling a plane counts as inside), which is the direction a cull must err in. For a spot
/// light the sphere is the one around its cone (`spot_bounds`): a headlight pointing away from the
/// view is not a candidate, and the clusters behind it do not list it.
///
/// The jitter TAA adds to `view_proj` is sub-pixel and cannot decide this test, so the frame's own
/// matrix is used rather than plumbing an unjittered one through.
pub fn collect_scene_lights(
    world: &World,
    cam_pos: Vec3,
    view_proj: gizmo_math::Mat4,
    cookies: &crate::renderer::cookies::CookieTable,
) -> SceneLights {
    let children = world.query::<&gizmo_core::component::Children>();
    let unseen = (
        super::hidden::collect_hidden(world, &children),
        super::hidden::collect_dissolving(world, &children, None),
    );
    collect_view_lights(world, cam_pos, view_proj, cookies, unseen)
}

/// Entities a view leaves out, and those it draws a share of (`hidden::of_view`).
pub(super) type Unseen = (
    std::collections::HashSet<Entity>,
    std::collections::HashMap<Entity, crate::renderer::components::LodFade>,
);

/// The way the scene's sun shines, seen from `eye` (what is hidden there does not); `None` without one.
#[cfg(not(gizmo_forward_only))]
pub(super) fn sun_of(world: &World, eye: Vec3) -> Option<Vec3> {
    let (hidden, dissolving) = super::hidden::of_view(world, None, None, eye);
    let view = LightView {
        frustum: gizmo_math::Frustum::from_matrix(&gizmo_math::Mat4::IDENTITY),
        cam_pos: eye,
        globals: world.query::<&GlobalTransform>(),
        locals: world.query::<&Transform>(),
        hidden,
        dissolving,
    };
    let sun = find_sun(world, &view);
    (sun.present && sun.col.w > 0.0).then_some(sun.dir)
}

/// [`collect_scene_lights`] for a view with its own hidden set.
fn collect_view_lights(
    world: &World,
    cam_pos: Vec3,
    view_proj: gizmo_math::Mat4,
    cookies: &crate::renderer::cookies::CookieTable,
    (hidden, dissolving): Unseen,
) -> SceneLights {
    let view = LightView {
        frustum: gizmo_math::Frustum::from_matrix(&view_proj),
        cam_pos,
        globals: world.query::<&GlobalTransform>(),
        locals: world.query::<&Transform>(),
        // Hidden is a full hide for a light as for a mesh (`hidden::collect_hidden`, the same set
        // both draw loops use, an ancestor's hide included). Lights were not asked: a hidden lamp
        // went on lighting the room from nothing, and so did a deleted one — the editor's delete
        // hides what it deletes and the entity lives on until the next collection.
        hidden,
        dissolving,
    };

    // Every light in the scene, not just the first MAX_LIGHTS: the cap is applied by the ranking
    // below, and a `break` here is what used to make the choice arbitrary. One allocation per
    // frame for the whole light set — if a scene ever makes that measurable, the shape to reach
    // for is a fixed top-N insertion, not a smaller cap.
    let mut candidates: Vec<Candidate> = Vec::new();
    point_lights(world, &view, &mut candidates);
    spot_lights(world, &view, cookies, &mut candidates);
    rect_lights(world, &view, &mut candidates);
    fill_lights(world, &view, &mut candidates);

    let packed = pack(rank(candidates));
    let sun = find_sun(world, &view);

    SceneLights {
        lights: packed.lights,
        num_lights: packed.num_lights,
        unbaked_lights: packed.unbaked_lights,
        sun_dir: sun.dir,
        sun_col: sun.col,
        has_sun: sun.present,
        sun_angular_radius: sun.angular_radius,
        sun_contact_shadow_length: sun.contact_shadow_length,
        shadow_casters: packed.shadow_casters,
        contact_shadows: packed.contact_shadows,
    }
}

/// What the light collection reads of the frame: the camera's frustum and position, and every
/// entity's transform.
struct LightView<'w> {
    frustum: gizmo_math::Frustum,
    cam_pos: Vec3,
    globals: gizmo_core::Query<'w, &'w GlobalTransform>,
    locals: gizmo_core::Query<'w, &'w Transform>,
    /// The entities not drawn this frame, which do not light it either.
    hidden: std::collections::HashSet<Entity>,
    /// Those in a `DrawDistance`'s crossfade, which light it by their share.
    dissolving: std::collections::HashMap<Entity, crate::renderer::components::LodFade>,
}

impl LightView<'_> {
    /// `intensity` of `e`'s light, less what it loses in a `DrawDistance`'s crossfade.
    fn lit(&self, e: Entity, intensity: f32) -> f32 {
        intensity * self.dissolving.get(&e).map_or(1.0, |fade| fade.share())
    }

    /// (position, rotation) in world space, GlobalTransform-preferred, Transform-fallback; `None`
    /// for a light that is hidden, which lights nothing.
    fn world_tf(&self, e: Entity) -> Option<(Vec3, gizmo_math::Quat)> {
        if self.hidden.contains(&e) {
            return None;
        }
        self.globals
            .get(e)
            .map(|g| {
                let (_, rot, pos) = g.matrix.to_scale_rotation_translation();
                (pos, rot)
            })
            .or_else(|| self.locals.get(e).map(|t| (t.position, t.rotation)))
    }

    /// Distance from the camera to a light's sphere of influence, and how far the light throws.
    /// Non-finite input (a NaN transform, a deserialized garbage intensity) must not be allowed to
    /// win a slot, so it sorts last instead of poisoning the comparison.
    /// `None` → this light cannot affect the frame and is not a candidate at all.
    fn score(&self, pos: Vec3, intensity: f32, radius: f32) -> Option<(f32, f32)> {
        if !pos.is_finite() || !intensity.is_finite() || !radius.is_finite() {
            // Sorts last rather than being dropped: a NaN light is a scene bug, and silently
            // losing it hides that, while letting it win a slot would poison the frame.
            return Some((f32::MAX, 0.0));
        }
        if !self.frustum.intersects_sphere(pos, radius.max(0.0)) {
            return None;
        }
        Some((
            (self.cam_pos.distance(pos) - radius).max(0.0),
            intensity * radius,
        ))
    }
}

/// The point lights that reach the frame, into `out`.
fn point_lights(world: &World, view: &LightView, out: &mut Vec<Candidate>) {
    let q = world.query::<(Entity, &PointLight)>();
    for (e, light) in q.iter() {
        let Some((pos, rot)) = view.world_tf(e) else {
            continue;
        };
        let Some((surface_dist, reach)) = view.score(pos, light.intensity, light.radius) else {
            continue;
        };
        // A tube light's axis is the entity's local X; a point light had no use for
        // `direction`, so it carries the axis (only read when params.w > 0).
        let axis = rot.mul_vec3(Vec3::X).normalize_or_zero();
        out.push(Candidate {
            data: LightData {
                position: [pos.x, pos.y, pos.z, view.lit(e, light.intensity)],
                color: [light.color.x, light.color.y, light.color.z, light.radius],
                direction: if light.source_length > 0.0 {
                    [axis.x, axis.y, axis.z, 0.0]
                } else {
                    [0.0, -1.0, 0.0, 0.0]
                },
                // params.y = 0 → PointLight; params.z = source radius, params.w = tube length
                // (both 0 = a point).
                params: [
                    0.0,
                    0.0,
                    light.source_radius.max(0.0),
                    light.source_length.max(0.0),
                ],
            },
            shadow: light.casts_shadows.then_some(LocalShadowCaster::Omni {
                position: pos,
                radius: light.radius,
            }),
            contact: light.contact_shadow_length,
            surface_dist,
            reach,
            entity_id: e.id(),
            in_bake: light.in_bake,
        });
    }
}

/// The spot lights whose cone reaches the frame, into `out`.
fn spot_lights(
    world: &World,
    view: &LightView,
    cookies: &crate::renderer::cookies::CookieTable,
    out: &mut Vec<Candidate>,
) {
    let q = world.query::<(Entity, &SpotLight)>();
    for (e, light) in q.iter() {
        let Some((pos, rot)) = view.world_tf(e) else {
            continue;
        };
        let dir = rot.mul_vec3(Vec3::new(0.0, 0.0, -1.0)).normalize();
        // The shaders compare the cone against `dot(-L, spot_dir)` (a cosine), so the
        // cutoffs must be COSINES of the cone angles — every lighting shader documents
        // `w = inner_cutoff_cos`, `params.x = outer_cutoff_cos`. `SpotLight` stores the
        // angles in radians (its ctor clamps inner ≤ outer), so convert here. Passing the
        // raw radians made the cone a hard cut at the wrong angle with no falloff; the
        // studio path used to `.cos()` these itself, the game path never did (its spots
        // were broken) — single-sourcing the fix corrects both.
        // Scored and culled by what its cone reaches (`spot_bounds`), not by its whole sphere.
        let (centre, bound) = spot_bounds(pos, dir, light.radius, light.outer_angle);
        let Some((surface_dist, _)) = view.score(centre, light.intensity, bound) else {
            continue;
        };
        let reach = light.intensity * light.radius;
        out.push(Candidate {
            data: LightData {
                position: [pos.x, pos.y, pos.z, view.lit(e, light.intensity)],
                color: [light.color.x, light.color.y, light.color.z, light.radius],
                direction: [dir.x, dir.y, dir.z, light.inner_angle.cos()],
                // params.y = 1 → SpotLight; params.z = source radius (0 = a point);
                // params.w = cookie layer + 1 (0 = none, or a cookie not resident yet).
                params: [
                    light.outer_angle.cos(),
                    1.0,
                    light.source_radius.max(0.0),
                    light
                        .cookie
                        .as_deref()
                        .and_then(|c| cookies.layer(c))
                        .map_or(0.0, |l| l as f32 + 1.0),
                ],
            },
            shadow: light.casts_shadows.then_some(LocalShadowCaster::Spot {
                position: pos,
                direction: dir,
                outer_angle: light.outer_angle,
                radius: light.radius,
            }),
            contact: light.contact_shadow_length,
            surface_dist,
            reach,
            entity_id: e.id(),
            in_bake: light.in_bake,
        });
    }
}

/// The rect lights that reach the frame, into `out`.
fn rect_lights(world: &World, view: &LightView, out: &mut Vec<Candidate>) {
    let q = world.query::<(Entity, &RectLight)>();
    for (e, light) in q.iter() {
        let Some((pos, rot)) = view.world_tf(e) else {
            continue;
        };
        let Some((surface_dist, reach)) = view.score(pos, light.intensity, light.radius) else {
            continue;
        };
        let rot = rot.normalize();
        out.push(Candidate {
            data: LightData {
                position: [pos.x, pos.y, pos.z, view.lit(e, light.intensity)],
                color: [light.color.x, light.color.y, light.color.z, light.radius],
                // The orientation as a quaternion: the shader rebuilds the rectangle's two
                // axes from it, which one vec4 could not carry as vectors.
                direction: [rot.x, rot.y, rot.z, rot.w],
                // params.y = 3 → RectLight; params.zw = half width, half height.
                params: [
                    0.0,
                    3.0,
                    light.width.max(0.0) * 0.5,
                    light.height.max(0.0) * 0.5,
                ],
            },
            // From its centre, every way: the cube's faces behind the panel are drawn and never
            // looked up, as nothing behind it is lit.
            shadow: light.casts_shadows.then_some(LocalShadowCaster::Omni {
                position: pos,
                radius: light.radius,
            }),
            contact: light.contact_shadow_length,
            surface_dist,
            reach,
            entity_id: e.id(),
            in_bake: light.in_bake,
        });
    }
}

/// Every directional light but the sun, into `out`.
fn fill_lights(world: &World, view: &LightView, out: &mut Vec<Candidate>) {
    // Every directional light but the scene's sun — a fill, a rim, a second sun — lights as the sun
    // does, without its shadow: type 2 in the array, in every cluster (an infinite radius), ranked
    // ahead of everything, since it reaches every pixel. Only the sun was ever read here, so until
    // 2026-11-11 a fill or rim light lit nothing at all. The sun is the first `Sun` in query order,
    // as below.
    let q = world.query::<(Entity, &DirectionalLight)>();
    let mut sun_seen = false;
    for (e, light) in q.iter() {
        // A hidden one is not the sun either: the first SHOWN sun is, here and in `find_sun`.
        if view.hidden.contains(&e) {
            continue;
        }
        if light.role == LightRole::Sun && !sun_seen {
            sun_seen = true;
            continue;
        }
        let Some((_, rot)) = view.world_tf(e) else {
            continue;
        };
        let dir = rot.mul_vec3(Vec3::new(0.0, 0.0, -1.0)).normalize_or_zero();
        if dir == Vec3::ZERO || !light.intensity.is_finite() {
            continue;
        }
        out.push(Candidate {
            data: LightData {
                position: [0.0, 0.0, 0.0, view.lit(e, light.intensity)],
                color: [light.color.x, light.color.y, light.color.z, f32::INFINITY],
                direction: [dir.x, dir.y, dir.z, 0.0],
                // params.y = 2 → directional.
                params: [0.0, 2.0, 0.0, 0.0],
            },
            shadow: None,
            contact: light.contact_shadow_length,
            surface_dist: 0.0,
            reach: f32::MAX,
            entity_id: e.id(),
            in_bake: light.in_bake,
        });
    }
}

/// The candidates in rank order.
fn rank(mut candidates: Vec<Candidate>) -> Vec<Candidate> {
    // Nearest influence first, then the light that throws furthest, then entity id. `total_cmp`
    // rather than `partial_cmp().unwrap()`: the scores are sanitized above, and a total order is
    // what makes this a sort at all.
    candidates.sort_unstable_by(|a, b| {
        a.surface_dist
            .total_cmp(&b.surface_dist)
            .then(b.reach.total_cmp(&a.reach))
            .then(a.entity_id.cmp(&b.entity_id))
    });
    candidates
}

/// The light array the frame uploads, and the shadows the lights in it cast.
struct Packed {
    lights: [LightData; MAX_LIGHTS],
    num_lights: u32,
    unbaked_lights: u32,
    shadow_casters: Vec<(usize, LocalShadowCaster)>,
    contact_shadows: Vec<(usize, f32)>,
}

/// The first `MAX_LIGHTS` of the ranked candidates, into the array the frame uploads.
fn pack(candidates: Vec<Candidate>) -> Packed {
    // The ones that made the cut, those a baked-lit surface takes light from first (`in_bake` false
    // sorts before true, and the sort is stable, so each half keeps its rank).
    // (A light that stands nowhere is not one: the clusters list none, and the volumetric march, which asks
    // every light of a frame of a few, would spread its NaN over the picture.)
    let somewhere = |c: &&Candidate| c.data.position.iter().all(|v| v.is_finite());
    let mut chosen: Vec<&Candidate> = (candidates.iter().filter(somewhere))
        .take(MAX_LIGHTS)
        .collect();
    chosen.sort_by_key(|c| c.in_bake);
    let unbaked_lights = chosen.iter().filter(|c| !c.in_bake).count() as u32;

    let mut lights = [LightData::default(); MAX_LIGHTS];
    let mut num_lights = 0usize;
    // Only lights that made the cut cast: one outside the array is not lit at all, so its shadow
    // would be a map with no light in it.
    let mut shadow_casters = Vec::new();
    let mut contact_shadows = Vec::new();
    for c in chosen {
        if let Some(caster) = c.shadow {
            shadow_casters.push((num_lights, caster));
        }
        if c.contact > 0.0 {
            contact_shadows.push((num_lights, c.contact));
        }
        lights[num_lights] = c.data;
        num_lights += 1;
    }
    Packed {
        lights,
        num_lights: num_lights as u32,
        unbaked_lights,
        shadow_casters,
        contact_shadows,
    }
}

/// The scene's sun, as the frame reads it.
struct Sun {
    dir: Vec3,
    col: Vec4,
    present: bool,
    angular_radius: f32,
    contact_shadow_length: f32,
}

/// The first `LightRole::Sun`; a downward default with no colour when there is none.
fn find_sun(world: &World, view: &LightView) -> Sun {
    let mut sun_dir = Vec3::new(0.0, -1.0, 0.0);
    let mut sun_col = Vec4::new(0.0, 0.0, 0.0, 0.0); // w = 0 → no sun
    let mut has_sun = false;
    let mut sun_angular_radius = 0.0;
    let mut sun_contact_shadow_length = 0.0;
    let q = world.query::<(Entity, &DirectionalLight)>();
    for (e, light) in q.iter() {
        if view.hidden.contains(&e) {
            continue;
        }
        if light.role == LightRole::Sun {
            if let Some((_, rot)) = view.world_tf(e) {
                // Light convention: points along its local -Z.
                sun_dir = rot.mul_vec3(Vec3::new(0.0, 0.0, -1.0)).normalize();
                sun_col = Vec4::new(
                    light.color.x,
                    light.color.y,
                    light.color.z,
                    view.lit(e, light.intensity),
                );
                has_sun = true;
                sun_angular_radius = light.angular_radius;
                sun_contact_shadow_length = light.contact_shadow_length;
            }
            break; // first sun wins
        }
    }
    Sun {
        dir: sun_dir,
        col: sun_col,
        present: has_sun,
        angular_radius: sun_angular_radius,
        contact_shadow_length: sun_contact_shadow_length,
    }
}

/// What the two render paths derive from the world for one frame.
pub struct SceneSetup {
    /// Ready for `SceneUniforms::new`.
    pub frame: crate::renderer::SceneFrame,
    /// The cascade matrices the frame carries, kept as `Mat4` because the shadow pass writes them
    /// to its own per-cascade uniform buffers.
    pub cascade_view_projs: [gizmo_math::Mat4; 4],
    /// The part of each cascade's map this view can read, which is what its pass draws.
    pub cascade_footprints: [crate::renderer::csm::CascadeFootprint; 4],
    /// Where a caster must be to shadow what each cascade is read for, where that is known
    /// (`csm::cascade_casters`): not for an eye in the water.
    pub cascade_casters: [Option<gizmo_math::frustum::CasterSpace>; 4],
    /// The collected lights.
    pub lights: SceneLights,
    /// The local lights' shadow layers, as the frame carries them: the caller draws each layer
    /// through its matrix (and grows the array to hold them,
    /// `SceneState::ensure_local_shadow_layers`). Empty when the inputs said this path draws none.
    pub local_shadows: LocalShadows,
    /// Whether this path draws the sun's cascades (`SceneSetupInputs::sun_shadow_maps`).
    pub sun_shadow_maps: bool,
    /// Which of those lights reach which cluster of the view volume.
    ///
    /// Computed here because this is where the camera and the collected lights are both in hand,
    /// and both render paths need the same answer. **The caller must upload it**
    /// (`renderer.scene.upload_clusters`): the lighting shaders read their light list from these
    /// buffers, so a path that skips the upload lights nothing at all — which is the failure mode
    /// to expect if a new render path appears and forgets.
    pub clusters: crate::renderer::clustered::ClusterAssignment,
}

impl SceneSetup {
    /// Whether this frame draws the sun's cascades: when its path draws them
    /// (`SceneSetupInputs::sun_shadow_maps`) and it has a sun, which is the one thing every lookup of
    /// them asks first. A frame without one drew all four, every caster in each, until 2026-11-11,
    /// and kept off-screen objects for them — as the forward-only path did with a sun, drawing none.
    #[must_use]
    pub fn draws_cascades(&self) -> bool {
        self.sun_shadow_maps && self.frame.sun.present
    }

    /// The view-projection of every shadow map this frame draws, in the order its passes draw
    /// them: the cascades when [`draws_cascades`](Self::draws_cascades), then each local light's
    /// layers. An object off screen inside any of them is kept for the shadow passes.
    #[must_use]
    pub fn shadow_view_projs(&self) -> Vec<gizmo_math::Mat4> {
        let drawn = crate::renderer::csm::CASCADES_DRAWN;
        let cascades: &[gizmo_math::Mat4] = if self.draws_cascades() {
            &self.cascade_view_projs[..drawn]
        } else {
            &[]
        };
        cascades
            .iter()
            .copied()
            .chain(self.local_shadows.layers().iter().map(|l| l.view_proj))
            .collect()
    }
}

/// The per-frame inputs that are *not* the world: the camera, and the handful of decisions each
/// render path makes for itself.
pub struct SceneSetupInputs {
    /// The camera the frame is rendered through.
    pub camera: crate::renderer::CameraFrame,
    /// Viewport aspect and the camera's vertical FOV — the cascade fit needs the frustum, and
    /// [`crate::renderer::CameraFrame`] carries the matrix rather than the angles it came from.
    pub aspect: f32,
    /// The camera's vertical field of view, in radians.
    pub cam_fov: f32,
    /// Sky, ambient and fog — everything lighting the scene that is not a light.
    pub environment: crate::renderer::EnvironmentFrame,
    /// Whether this path draws the sun's cascades. Every path does since 2026-11-12, when the
    /// forward-only one (the browser's and a phone's) took the sun's shadow; off, nothing is fitted
    /// or culled for them.
    pub sun_shadow_maps: bool,
    /// Whether the eye is in the water (`Renderer::eye_in_water`), whose light is looked up outside the
    /// view: the last cascade's map is then drawn whole.
    pub eye_in_water: bool,
    /// Whether this path draws the local lights' layers. The forward-only path does not, and must leave
    /// it off: nothing is planned or culled for maps it never draws, and the lookups would otherwise read
    /// whatever the local layers held when last drawn.
    pub local_shadow_maps: bool,
    /// Time since the scene started, in seconds; what animated shaders advance on.
    pub elapsed_time: f32,
    /// Which cookie name is in which layer — `renderer.light_cookies.table()`.
    pub light_cookies: crate::renderer::cookies::CookieTable,
    /// How far the cascades reach and how they split it — `renderer.shadow_settings`.
    pub shadow_settings: crate::renderer::ShadowSettings,
    /// The box around what the last frame drew — `renderer.scene_extent.last()` — which the cascades
    /// are fitted into when `shadow_settings.fit_to_scene` says so. `None` leaves them the distance.
    pub scene_extent: Option<crate::math::Aabb>,
    /// The spheres round the frame's decals on the forward-only path, which assigns them to the
    /// clusters after the lights (`renderer.scene.forward_decal_spheres`); empty elsewhere.
    pub decals: Vec<crate::renderer::clustered::LightSphere>,
}

/// Build one frame's scene state, for either render path.
///
/// # Why this is one function
///
/// Light collection and the cascade orchestration were single-sourced here after each had been
/// fixed twice; what sat *around* them — the sun-present flag, which light the cascades follow,
/// the identity-matrix fallback, the point-shadow caster index — was still written out twice, in
/// two files, by whoever last touched one of them. That is the same shape of bug in a smaller
/// package: nothing forces the two to be compared, so they diverge in the direction of whichever
/// path someone was debugging.
///
/// Now the only difference between the two callers is the arguments they pass, which is a thing a
/// test can hold side by side — see `gizmo-studio/tests/render_parity.rs`. What deliberately stays
/// out of here is everything downstream: the deferred G-buffer recorder and the editor's forward
/// recorder genuinely differ, and merging those is not the goal.
pub fn collect_scene_setup(world: &World, inputs: &SceneSetupInputs) -> SceneSetup {
    let lights = collect_scene_lights(
        world,
        inputs.camera.position,
        inputs.camera.view_proj,
        &inputs.light_cookies,
    );
    setup_with(inputs, lights)
}

/// [`collect_scene_setup`] for a view with its own hidden set.
pub(super) fn collect_view_setup(
    world: &World,
    inputs: &SceneSetupInputs,
    unseen: Unseen,
) -> SceneSetup {
    let lights = collect_view_lights(
        world,
        inputs.camera.position,
        inputs.camera.view_proj,
        &inputs.light_cookies,
        unseen,
    );
    setup_with(inputs, lights)
}

fn setup_with(inputs: &SceneSetupInputs, lights: SceneLights) -> SceneSetup {
    // The sun's cascades, fitted whether or not there is a sun — `sun_dir` is the collector's
    // down-vector then — and drawn and read only when there is one (`SceneSetup::draws_cascades`).
    // The editor fitted them to its first light when there was no sun, until 2026-11-11; every
    // lookup asks for the sun first, so nothing ever read them, and a light that should cast now
    // says so itself (`casts_shadows`).
    // As deep as this view sees into what the last frame drew, where the settings fit them to it.
    let seen = inputs
        .scene_extent
        .filter(|_| inputs.shadow_settings.fit_to_scene)
        .and_then(|extent| {
            crate::renderer::seen_depth(
                inputs.camera.view_proj,
                inputs.camera.position,
                inputs.camera.forward,
                extent,
            )
        });
    let cascades = crate::renderer::compute_directional_cascades_with(
        inputs.camera.position,
        inputs.camera.forward,
        inputs.aspect,
        inputs.cam_fov,
        inputs.camera.near,
        inputs.camera.far,
        lights.sun_dir,
        inputs.shadow_settings,
        seen,
    );
    let cascade_view_projs = cascades.view_projs;
    let resolution = inputs.shadow_settings.resolution.max(1);
    let mut cascade_footprints = crate::renderer::csm::cascade_footprints(
        inputs.camera.view_proj,
        inputs.camera.position,
        inputs.camera.forward,
        &cascades,
        resolution,
        lights.sun_angular_radius > 0.0,
    );
    if inputs.eye_in_water {
        cascade_footprints[3] = crate::renderer::csm::CascadeFootprint::whole(resolution);
    }
    let cascade_casters = if inputs.eye_in_water {
        std::array::from_fn(|_| None)
    } else {
        crate::renderer::csm::cascade_casters(
            inputs.camera.view_proj,
            inputs.camera.position,
            inputs.camera.forward,
            lights.sun_dir,
            &cascades,
            resolution,
            lights.sun_angular_radius > 0.0,
            inputs.shadow_settings.normal_offset,
        )
    };

    let local_shadows = if inputs.local_shadow_maps {
        LocalShadows::plan(lights.shadow_casters.iter().copied())
    } else {
        LocalShadows::default()
    }
    .with_contact_shadows(lights.contact_shadows.iter().copied());

    // Cluster assignment over the lights that survived collection. The indices it produces are
    // indices into `lights.lights`, which is exactly what the shader indexes.
    let grid = crate::renderer::clustered::ClusterGrid::default();
    let spheres: Vec<crate::renderer::clustered::LightSphere> = lights.lights
        [..lights.num_lights as usize]
        .iter()
        .map(|l| {
            let at = Vec3::new(l.position[0], l.position[1], l.position[2]);
            // A spot's (type 1) by its cone (`spot_bounds`; `params.x` is the outer cosine).
            let (center, radius) = if l.params[1] == 1.0 {
                spot_bounds(
                    at,
                    Vec3::new(l.direction[0], l.direction[1], l.direction[2]),
                    l.color[3],
                    l.params[0].clamp(-1.0, 1.0).acos(),
                )
            } else {
                (at, l.color[3])
            };
            crate::renderer::clustered::LightSphere { center, radius }
        })
        .collect();
    let cluster_view = crate::renderer::clustered::ClusterView {
        view_proj: inputs.camera.view_proj,
        camera_pos: inputs.camera.position,
        forward: inputs.camera.forward,
        near: inputs.camera.near,
        far: inputs.camera.far,
    };
    // A rectangle (type 3) lights what is before it alone: `direction` is its orientation, and it faces −Z.
    let facing = |i: usize| {
        let l = &lights.lights[i];
        let turned = crate::math::Quat::from_array(l.direction);
        (l.params[1] == 3.0 && turned.is_normalized()).then(|| turned * -Vec3::Z)
    };
    let clusters =
        crate::renderer::clustered::assign_lights_facing(grid, cluster_view, &spheres, facing);
    // The decals' lists after the lights', in the same table (`ClusterAssignment::with_decals`).
    let clusters = if inputs.decals.is_empty() {
        clusters
    } else {
        clusters.with_decals(crate::renderer::clustered::assign_decals(
            grid,
            cluster_view,
            &inputs.decals,
        ))
    };
    if clusters.dropped > 0 {
        tracing::debug!(
            dropped = clusters.dropped,
            "[Render] bir küme dolduğu için ışık ataması düştü"
        );
    }

    SceneSetup {
        clusters,
        frame: crate::renderer::SceneFrame {
            camera: inputs.camera,
            sun: crate::renderer::SunFrame {
                direction: lights.sun_dir,
                color: [
                    lights.sun_col.x,
                    lights.sun_col.y,
                    lights.sun_col.z,
                    lights.sun_col.w,
                ],
                present: lights.has_sun,
                angular_radius: lights.sun_angular_radius,
                contact_shadow_length: lights.sun_contact_shadow_length,
            },
            lights: lights.lights,
            num_lights: lights.num_lights,
            unbaked_lights: lights.unbaked_lights,
            shadows: crate::renderer::ShadowFrame {
                cascade_view_projs,
                // A view that draws no cascades says it has no shadow range, which every lookup reads
                // as "past the shadows, lit" — instead of reading whatever the maps held from the last
                // view that drew them.
                cascade_splits: if inputs.sun_shadow_maps {
                    cascades.splits
                } else {
                    [0.0; 4]
                },
                local: local_shadows,
                bias_scale: [
                    inputs.shadow_settings.depth_bias,
                    inputs.shadow_settings.normal_offset,
                ],
                resolution: inputs.shadow_settings.resolution,
                cascade_drawn: cascade_footprints.map(|part| part.uv(resolution)),
            },
            environment: inputs.environment,
            elapsed_time: inputs.elapsed_time,
        },
        cascade_view_projs,
        cascade_footprints,
        cascade_casters,
        lights,
        local_shadows,
        sun_shadow_maps: inputs.sun_shadow_maps,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::World;
    use crate::renderer::components::{PointLight, SpotLight};
    use gizmo_physics_core::components::GlobalTransform;

    /// A hidden light lights nothing, as a hidden mesh draws nothing — whether it is hidden
    /// itself, through an ancestor (a lamp hidden with its bulb's light under it), or deleted, which
    /// hides. And a hidden sun is not the sun: the next shown one is.
    #[test]
    fn a_hidden_light_lights_nothing() {
        use crate::renderer::components::{DirectionalLight, LightRole};
        use gizmo_core::component::{Children, IsHidden, Parent};
        let mut world = World::new();
        let lamp = world.spawn();
        world.add_component(lamp, Transform::new(Vec3::new(0.0, 0.0, 10.0)));
        let bulb = world.spawn();
        world.add_component(bulb, Transform::new(Vec3::new(0.0, 0.0, 10.0)));
        world.add_component(bulb, PointLight::new(Vec3::ONE, 5.0, 4.0));
        world.add_component(bulb, Parent(lamp));
        world.add_component(lamp, Children(vec![bulb]));
        let lit = |w: &World| {
            collect_scene_lights(w, Vec3::ZERO, wide_view(), &Default::default()).num_lights
        };
        assert_eq!(lit(&world), 1, "premise: the bulb lights");
        world.add_component(lamp, IsHidden);
        assert_eq!(
            lit(&world),
            0,
            "the lamp is hidden, and its bulb went on lighting"
        );
        world.remove_component::<IsHidden>(lamp);
        world.add_component(bulb, IsHidden);
        assert_eq!(lit(&world), 0, "the bulb itself is hidden");

        let first = world.spawn();
        world.add_component(first, Transform::new(Vec3::ZERO));
        world.add_component(
            first,
            DirectionalLight::new(Vec3::new(1.0, 0.0, 0.0), 1.0, LightRole::Sun),
        );
        let second = world.spawn();
        world.add_component(second, Transform::new(Vec3::ZERO));
        world.add_component(
            second,
            DirectionalLight::new(Vec3::new(0.0, 1.0, 0.0), 2.0, LightRole::Sun),
        );
        world.add_component(first, IsHidden);
        let scene = collect_scene_lights(&world, Vec3::ZERO, wide_view(), &Default::default());
        assert!(scene.has_sun);
        assert_eq!(
            scene.sun_col,
            Vec4::new(0.0, 1.0, 0.0, 2.0),
            "the shown sun is the sun"
        );
        assert_eq!(scene.num_lights, 0, "and it is not also a fill light");
    }

    /// A camera at the origin looking down **+Z**, wide and deep enough to contain every light
    /// these tests place. The frustum cull is real, so a test that wants to measure the *ranking*
    /// has to hand it a view that keeps every candidate; `Mat4::IDENTITY` would not (it is the NDC
    /// cube, and would silently cull almost everything here).
    fn wide_view() -> gizmo_math::Mat4 {
        let view = gizmo_math::Mat4::look_at_rh(Vec3::ZERO, Vec3::Z, Vec3::Y);
        let proj =
            gizmo_math::Mat4::perspective_rh(std::f32::consts::FRAC_PI_2, 1.0, 0.1, 20_000.0);
        proj * view
    }

    // Regression: the shaders compare the spotlight cone against `dot(-L, spot_dir)`
    // (a cosine) and every lighting shader documents the cutoffs as cosines, but
    // `SpotLight` stores the cone half-angles in radians. The game render path fed
    // the raw radians (broken cone), and unifying light collection briefly spread
    // that to the studio too; collection must convert the angles to cosines.
    /// A spot's cookie reaches the shader as its layer + 1 in params.w — but only once it is
    /// resident: a name nobody registered (yet) is a plain cone, not layer 0's image.
    #[test]
    fn a_spot_cookie_is_packed_as_its_layer_plus_one() {
        let table = crate::renderer::cookies::CookieTable::from_names(["leaves.png", "window.png"]);
        let pack = |cookie: Option<&str>| {
            let mut world = World::new();
            let e = world.spawn();
            world.add_component(e, Transform::new(Vec3::new(0.0, 0.0, 5.0)));
            let mut spot = SpotLight::new(Vec3::ONE, 7.0, 20.0, 0.3, 0.5);
            spot.cookie = cookie.map(str::to_string);
            world.add_component(e, spot);
            collect_scene_lights(&world, Vec3::ZERO, wide_view(), &table).lights[0].params[3]
        };
        assert_eq!(pack(Some("window.png")), 2.0, "layer 1 → 2");
        assert_eq!(
            pack(Some("leaves.png")),
            1.0,
            "layer 0 → 1, distinct from no cookie"
        );
        assert_eq!(pack(Some("missing.png")), 0.0, "not resident → no cookie");
        assert_eq!(pack(None), 0.0);
    }

    /// A `RectLight` reaches the shader as type 3 with its half extents and its orientation — the
    /// shader rebuilds both axes from that quaternion, so a dropped or unnormalised rotation is a
    /// panel facing the wrong way.
    #[test]
    fn a_rect_light_is_packed_with_its_half_extents_and_orientation() {
        use crate::renderer::components::RectLight;
        let mut world = World::new();
        let e = world.spawn();
        let rot = gizmo_math::Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        world.add_component(
            e,
            Transform::new(Vec3::new(0.0, 1.0, 0.0)).with_rotation(rot),
        );
        world.add_component(e, RectLight::new(Vec3::ONE, 4.0, 10.0, 2.0, 0.5));
        let l = collect_scene_lights(
            &world,
            Vec3::new(0.0, 0.0, 5.0),
            wide_view(),
            &Default::default(),
        );
        assert_eq!(l.num_lights, 1);
        let d = l.lights[0];
        assert_eq!(d.params[1], 3.0, "params.y == 3 marks a rectangle light");
        assert_eq!(
            [d.params[2], d.params[3]],
            [1.0, 0.25],
            "half width, half height"
        );
        let q = gizmo_math::Quat::from_xyzw(
            d.direction[0],
            d.direction[1],
            d.direction[2],
            d.direction[3],
        );
        let emit = q * Vec3::new(0.0, 0.0, -1.0);
        assert!(
            emit.distance(Vec3::new(0.0, -1.0, 0.0)) < 1e-5,
            "the panel faces down: {emit:?}"
        );
        assert!(
            l.shadow_casters.is_empty(),
            "a rectangle light that does not ask casts nothing"
        );
    }

    #[test]
    fn spotlight_cutoffs_are_stored_as_cosines() {
        let mut world = World::new();
        let e = world.spawn();
        // Turned to face the view (+Z): a spot pointing away from it lights nothing on screen, and is
        // not a candidate (`spot_bounds`).
        world.add_component(
            e,
            GlobalTransform {
                matrix: gizmo_math::Mat4::from_rotation_y(std::f32::consts::PI),
            },
        );
        // inner_angle = 0.4 rad, outer_angle = 0.6 rad (radians, ctor clamps inner ≤ outer).
        world.add_component(e, SpotLight::new(Vec3::ONE, 10.0, 30.0, 0.4, 0.6));

        let l = collect_scene_lights(&world, Vec3::ZERO, wide_view(), &Default::default());
        assert_eq!(l.num_lights, 1);
        let spot = l.lights[0];
        assert_eq!(spot.params[1], 1.0, "params.y == 1 marks a spot light");
        assert!(
            (spot.direction[3] - 0.4_f32.cos()).abs() < 1e-5,
            "inner cutoff must be cos(inner_angle), got {}",
            spot.direction[3]
        );
        assert!(
            (spot.params[0] - 0.6_f32.cos()).abs() < 1e-5,
            "outer cutoff must be cos(outer_angle), got {}",
            spot.params[0]
        );
        // Tighter inner cone → larger cosine, so the falloff (inner - outer) is positive.
        assert!(spot.direction[3] > spot.params[0]);
    }

    /// Ranking decides the order, not the light's kind: a spot nearer the camera than a point
    /// comes first, which is the property the old collector could not have (it filled every point
    /// before looking at a single spot). The `Transform`-only fallback still resolves.
    #[test]
    fn the_nearer_light_ranks_first_even_when_it_is_the_spot() {
        let mut world = World::new();
        // A point light 50 units away, carrying a GlobalTransform.
        let p = world.spawn();
        world.add_component(
            p,
            GlobalTransform {
                matrix: gizmo_math::Mat4::from_translation(Vec3::new(0.0, 0.0, 50.0)),
            },
        );
        world.add_component(p, PointLight::new(Vec3::ONE, 5.0, 12.0));
        // A spot light 4 units away with ONLY a Transform → resolves via the fallback.
        let s = world.spawn();
        world.add_component(s, Transform::new(Vec3::new(1.0, 2.0, 3.0)));
        world.add_component(s, SpotLight::new(Vec3::ONE, 7.0, 20.0, 0.3, 0.5));

        let l = collect_scene_lights(&world, Vec3::ZERO, wide_view(), &Default::default());
        assert_eq!(l.num_lights, 2);
        assert_eq!(
            l.lights[0].params[1], 1.0,
            "the nearby spot outranks the distant point"
        );
        assert_eq!(l.lights[1].params[1], 0.0);
        // Spot position came from its Transform (GlobalTransform-less) fallback.
        assert_eq!(l.lights[0].position, [1.0, 2.0, 3.0, 7.0]);
        assert!(l.shadow_casters.is_empty(), "neither light asked to cast");
    }

    /// The setup fits the sun's cascades into the box the last frame drew when the settings ask for it —
    /// as deep as this view sees into it, rounded as `fitted_reach` rounds — and leaves them the distance
    /// when they do not, when there is no box, or when the view does not see it.
    #[test]
    fn the_cascades_fit_into_what_the_last_frame_drew() {
        use crate::renderer::components::{DirectionalLight, LightRole};
        let eye = Vec3::new(0.0, 2.3, 2.3);
        let forward = Vec3::new(0.0, -(0.85f32).sin(), -(0.85f32).cos());
        let view_proj =
            gizmo_math::Mat4::perspective_rh(std::f32::consts::FRAC_PI_4, 0.45, 0.1, 2000.0)
                * gizmo_math::Mat4::look_at_rh(eye, eye + forward, Vec3::Y);
        let table = crate::math::Aabb::new(Vec3::new(-0.7, -0.1, -1.3), Vec3::new(0.7, 0.15, 1.3));
        let inputs = |fit: bool, scene_extent: Option<crate::math::Aabb>| SceneSetupInputs {
            camera: crate::renderer::CameraFrame {
                view_proj,
                position: eye,
                forward,
                near: 0.1,
                far: 2000.0,
                exposure: 1.0,
            },
            aspect: 0.45,
            cam_fov: std::f32::consts::FRAC_PI_4,
            environment: Default::default(),
            sun_shadow_maps: true,
            local_shadow_maps: false,
            eye_in_water: false,
            elapsed_time: 0.0,
            light_cookies: Default::default(),
            shadow_settings: crate::renderer::ShadowSettings::default().with_fit_to_scene(fit),
            scene_extent,
            decals: Vec::new(),
        };
        let mut world = World::new();
        let sun = world.spawn();
        world.add_component(
            sun,
            Transform::new(Vec3::ZERO).with_rotation(gizmo_math::Quat::from_rotation_x(-1.0)),
        );
        world.add_component(sun, DirectionalLight::new(Vec3::ONE, 3.0, LightRole::Sun));
        let reach = |inputs: SceneSetupInputs| {
            collect_scene_setup(&world, &inputs)
                .frame
                .shadows
                .cascade_splits[3]
        };

        let seen = crate::renderer::seen_depth(view_proj, eye, forward, table)
            .expect("the table is in view");
        assert_eq!(
            reach(inputs(true, Some(table))),
            crate::renderer::fitted_reach(seen)
        );
        assert!(
            reach(inputs(true, Some(table))) < 8.0,
            "{}",
            reach(inputs(true, Some(table)))
        );
        assert_eq!(
            reach(inputs(false, Some(table))),
            crate::renderer::SHADOW_DISTANCE
        );
        assert_eq!(reach(inputs(true, None)), crate::renderer::SHADOW_DISTANCE);
        let behind = crate::math::Aabb::new(Vec3::new(-1.0, 0.0, 5.0), Vec3::new(1.0, 1.0, 7.0));
        assert_eq!(
            reach(inputs(true, Some(behind))),
            crate::renderer::SHADOW_DISTANCE
        );
    }

    /// The frame's shadow maps are the sun's cascades only when there is a sun — every lookup of
    /// them asks for one first — and every casting local light's layers whatever the sky.
    #[test]
    fn a_frame_draws_the_cascades_only_under_a_sun() {
        use crate::renderer::components::{DirectionalLight, LightRole};
        let inputs = SceneSetupInputs {
            camera: crate::renderer::CameraFrame {
                view_proj: wide_view(),
                position: Vec3::ZERO,
                forward: Vec3::Z,
                near: 0.1,
                far: 20_000.0,
                exposure: 1.0,
            },
            aspect: 1.0,
            cam_fov: std::f32::consts::FRAC_PI_2,
            environment: Default::default(),
            sun_shadow_maps: true,
            local_shadow_maps: true,
            eye_in_water: false,
            elapsed_time: 0.0,
            light_cookies: Default::default(),
            shadow_settings: Default::default(),
            scene_extent: None,
            decals: Vec::new(),
        };
        let mut world = World::new();
        let spot = world.spawn();
        world.add_component(spot, Transform::new(Vec3::new(0.0, 2.0, 5.0)));
        world.add_component(
            spot,
            SpotLight::new(Vec3::ONE, 7.0, 20.0, 0.3, 0.5).with_shadows(),
        );
        let dark = collect_scene_setup(&world, &inputs);
        assert!(!dark.draws_cascades(), "no sun, no cascades");
        assert_eq!(
            dark.shadow_view_projs(),
            vec![dark.local_shadows.layers()[0].view_proj],
            "the spot's layer alone"
        );

        let sun = world.spawn();
        world.add_component(
            sun,
            Transform::new(Vec3::ZERO).with_rotation(gizmo_math::Quat::from_rotation_x(-1.0)),
        );
        world.add_component(sun, DirectionalLight::new(Vec3::ONE, 3.0, LightRole::Sun));
        let lit = collect_scene_setup(&world, &inputs);
        assert!(lit.draws_cascades());
        let maps = lit.shadow_view_projs();
        // As many cascades as this path draws: four on the desktop, one on the forward-only path
        // (`csm::CASCADES_DRAWN`). This said 4, and panicked on the forward-only path, where no one
        // ran it until 2026-11-23.
        let drawn = crate::renderer::csm::CASCADES_DRAWN;
        assert_eq!(
            maps[..drawn],
            lit.cascade_view_projs[..drawn],
            "the cascades first, in pass order"
        );
        assert_eq!(
            maps[drawn..],
            [lit.local_shadows.layers()[0].view_proj],
            "then the spot's layer"
        );
        // Each pass draws the part of its map the view can read; an eye in the water reads all of
        // the last.
        let whole = |s: &SceneSetup| {
            let part = s.cascade_footprints[3];
            part.width == part.height && part.width == inputs.shadow_settings.resolution
        };
        assert!(!whole(&lit), "{:?}", lit.cascade_footprints[3]);
        let below = collect_scene_setup(
            &world,
            &SceneSetupInputs {
                eye_in_water: true,
                environment: Default::default(),
                light_cookies: Default::default(),
                decals: Vec::new(),
                ..inputs
            },
        );
        assert!(whole(&below), "{:?}", below.cascade_footprints[3]);

        // The forward-only path — the browser's, a phone's — draws the sun's cascades and no local
        // light's layer: it plans none, and keeps no off-screen object for them.
        let phone = collect_scene_setup(
            &world,
            &SceneSetupInputs {
                local_shadow_maps: false,
                light_cookies: Default::default(),
                decals: Vec::new(),
                ..inputs
            },
        );
        assert!(phone.draws_cascades() && phone.local_shadows.layers().is_empty());
        assert_eq!(
            phone.shadow_view_projs(),
            phone.cascade_view_projs[..drawn].to_vec(),
            "the cascades alone"
        );
        // A path that draws neither plans neither, sun or not.
        let none = collect_scene_setup(
            &world,
            &SceneSetupInputs {
                sun_shadow_maps: false,
                local_shadow_maps: false,
                ..inputs
            },
        );
        assert!(!none.draws_cascades() && none.shadow_view_projs().is_empty());
    }

    /// A light casts when it asks to, whatever its kind, and its caster names the slot the ranking
    /// put it in — what the shader looks its shadow up by. A spot casts down its cone, a point and a
    /// rectangle light all around their centre.
    #[test]
    fn the_lights_that_ask_cast_from_the_slots_they_ranked_into() {
        use crate::renderer::components::RectLight;
        let mut world = World::new();
        let far_point = world.spawn();
        world.add_component(far_point, Transform::new(Vec3::new(0.0, 0.0, 40.0)));
        world.add_component(
            far_point,
            PointLight::new(Vec3::ONE, 5.0, 10.0).with_shadows(),
        );
        let near_spot = world.spawn();
        world.add_component(near_spot, Transform::new(Vec3::new(0.0, 1.0, 3.0)));
        world.add_component(
            near_spot,
            SpotLight::new(Vec3::ONE, 7.0, 20.0, 0.3, 0.5).with_shadows(),
        );
        let quiet = world.spawn();
        world.add_component(quiet, Transform::new(Vec3::new(0.0, 0.0, 10.0)));
        world.add_component(quiet, PointLight::new(Vec3::ONE, 5.0, 4.0));
        let panel = world.spawn();
        world.add_component(panel, Transform::new(Vec3::new(2.0, 0.0, 20.0)));
        world.add_component(
            panel,
            RectLight::new(Vec3::ONE, 4.0, 6.0, 1.0, 1.0).with_shadows(),
        );

        let l = collect_scene_lights(&world, Vec3::ZERO, wide_view(), &Default::default());
        assert_eq!(l.num_lights, 4);
        let slot_of = |z: f32| (0..4).find(|&i| l.lights[i].position[2] == z).unwrap();
        assert_eq!(
            l.shadow_casters,
            vec![
                (
                    slot_of(3.0),
                    LocalShadowCaster::Spot {
                        position: Vec3::new(0.0, 1.0, 3.0),
                        direction: Vec3::NEG_Z,
                        outer_angle: 0.5,
                        radius: 20.0
                    }
                ),
                (
                    slot_of(20.0),
                    LocalShadowCaster::Omni {
                        position: Vec3::new(2.0, 0.0, 20.0),
                        radius: 6.0
                    }
                ),
                (
                    slot_of(40.0),
                    LocalShadowCaster::Omni {
                        position: Vec3::new(0.0, 0.0, 40.0),
                        radius: 10.0
                    }
                ),
            ],
            "in rank order, the quiet light left out"
        );
    }

    /// Spawn a point light at `z` with a `Transform`, and return its entity.
    fn point_at(world: &mut World, z: f32) -> gizmo_core::entity::Entity {
        let e = world.spawn();
        world.add_component(e, Transform::new(Vec3::new(0.0, 0.0, z)));
        world.add_component(e, PointLight::new(Vec3::ONE, 5.0, 10.0));
        e
    }

    /// The z coordinates in the frame's light array, in order.
    fn selected_z(l: &SceneLights) -> Vec<f32> {
        l.lights[..l.num_lights as usize]
            .iter()
            .map(|d| d.position[2])
            .collect()
    }

    /// **A spot's bounds hold everything it lights, and nothing behind it.** Points spread through the
    /// capped cone — on the axis, at the rim, on the cap, at the light — lie inside `spot_bounds`' sphere;
    /// a point behind the light does not; and a cone wider than 60° keeps the light's own sphere, which
    /// is then the smaller.
    #[test]
    fn a_spot_s_bounds_hold_its_cone_and_nothing_behind_it() {
        let (at, dir, radius) = (
            Vec3::new(1.0, 2.0, 3.0),
            Vec3::new(0.0, -0.3, -1.0).normalize(),
            45.0,
        );
        for outer in [0.1f32, 0.45, 0.65, 1.0] {
            let (centre, r) = spot_bounds(at, dir, radius, outer);
            assert!(
                r < radius,
                "{outer}: smaller than the light's own sphere: {r}"
            );
            let side = dir.cross(Vec3::Y).normalize();
            for k in 0..=20 {
                let angle = outer * k as f32 / 20.0;
                let ray = gizmo_math::Quat::from_axis_angle(side, angle) * dir;
                for t in [0.0, 0.3, 0.7, 1.0] {
                    let p = at + ray * radius * t;
                    assert!(
                        p.distance(centre) <= r * 1.0001,
                        "{outer}: {p} at {angle} rad, {t} of the reach, is outside"
                    );
                }
            }
            assert!(
                (at - dir).distance(centre) > r,
                "{outer}: a point behind the light is outside"
            );
        }
        assert_eq!(
            spot_bounds(at, dir, radius, 1.1),
            (at, radius),
            "wider than 60°: the light's own sphere"
        );
    }

    /// **The lights a baked-lit surface takes direct light from come first**, in rank order, and the
    /// frame says how many: every cluster's list is ascending, so a baked-lit surface's loop stops at the
    /// first index past them (`SceneUniforms::unbaked_lights`). Three lights, the nearest two in the bake
    /// (a city's lamps) and the furthest not (a car's headlight): the headlight leads the array, the lamps
    /// follow in their own order, and the headlight's shadow is cast from the slot it moved to.
    #[test]
    fn the_lights_outside_the_bake_lead_the_array() {
        let mut world = World::new();
        // Small, so that they rank by distance: the headlight, furthest, last.
        for z in [3.0, 1.0] {
            let e = point_at(&mut world, z);
            world.add_component(e, PointLight::new(Vec3::ONE, 5.0, 0.5).in_bake());
        }
        let headlight = point_at(&mut world, 6.0);
        world.add_component(
            headlight,
            PointLight::new(Vec3::ONE, 5.0, 0.5).with_shadows(),
        );

        let l = collect_scene_lights(&world, Vec3::ZERO, wide_view(), &Default::default());
        assert_eq!(
            selected_z(&l),
            vec![6.0, 1.0, 3.0],
            "the headlight first, then the lamps nearest first"
        );
        assert_eq!(l.unbaked_lights, 1);
        assert_eq!(
            l.shadow_casters
                .iter()
                .map(|(slot, _)| *slot)
                .collect::<Vec<_>>(),
            vec![0],
            "its shadow from its slot"
        );

        // With none in the bake, the order is the rank alone.
        let mut world = World::new();
        for z in [3.0, 1.0, 6.0] {
            let e = point_at(&mut world, z);
            world.add_component(e, PointLight::new(Vec3::ONE, 5.0, 0.5));
        }
        let l = collect_scene_lights(&world, Vec3::ZERO, wide_view(), &Default::default());
        assert_eq!((selected_z(&l), l.unbaked_lights), (vec![1.0, 3.0, 6.0], 3));
    }

    /// The cap drops the *far* lights, not the ones ECS iteration happened to reach last.
    ///
    /// Two more lights than the array holds, spawned far-to-near so iteration order is the exact
    /// opposite of importance: the old collector kept the furthest ones and threw away the light
    /// standing next to the camera. Sized from `MAX_LIGHTS` rather than a literal — this test was
    /// written when the cap was 10 and would have quietly stopped testing the cap when it became
    /// 32.
    #[test]
    fn the_lights_that_lose_a_slot_are_the_distant_ones() {
        let mut world = World::new();
        for i in (1..=MAX_LIGHTS + 2).rev() {
            point_at(&mut world, i as f32 * 100.0);
        }

        let l = collect_scene_lights(&world, Vec3::ZERO, wide_view(), &Default::default());
        assert_eq!(l.num_lights as usize, MAX_LIGHTS, "the array is full");
        assert_eq!(
            selected_z(&l),
            (1..=MAX_LIGHTS)
                .map(|i| i as f32 * 100.0)
                .collect::<Vec<_>>(),
            "the nearest MAX_LIGHTS survive, nearest first"
        );
    }

    /// The same world state must select the same lights however the archetypes are laid out.
    ///
    /// This is the flicker regression. Adding a component moves an entity to another archetype,
    /// which reorders iteration; with a `break`-at-ten collector that silently changed *which*
    /// lights were lit while the scene stood still. Here nothing about the lights changes, so
    /// nothing about the selection may.
    #[test]
    fn the_selection_does_not_depend_on_archetype_order() {
        let mut world = World::new();
        let mut lights = Vec::new();
        for i in 1..=12 {
            lights.push(point_at(&mut world, i as f32 * 10.0));
        }
        let before = collect_scene_lights(&world, Vec3::ZERO, wide_view(), &Default::default());

        // Move three of the winners into a different archetype, leaving them the same lights in
        // the same places. (`GlobalTransform::default()` is the identity, and the collector
        // prefers it — so these three now resolve to the origin. Give each the matrix that
        // reproduces its own position, or the test would be measuring a move, not a reorder.)
        for &e in &[lights[0], lights[4], lights[9]] {
            let z = world.query::<&Transform>().get(e).unwrap().position.z;
            world.add_component(
                e,
                GlobalTransform {
                    matrix: gizmo_math::Mat4::from_translation(Vec3::new(0.0, 0.0, z)),
                },
            );
        }
        let after = collect_scene_lights(&world, Vec3::ZERO, wide_view(), &Default::default());

        assert_eq!(
            selected_z(&before),
            selected_z(&after),
            "same world, same ten lights"
        );
        assert_eq!(before.shadow_casters, after.shadow_casters);
    }

    /// A full array of distant point lights no longer starves a spotlight at the camera.
    ///
    /// The old collector filled the array from its point-light loop and `break`-ed before the spot
    /// loop ran, so this scene lit zero spotlights — and in the studio, whose shadow caster is
    /// "the first light", cast shadows from the furthest point light in the level.
    #[test]
    fn a_near_spot_takes_a_slot_from_a_full_array_of_distant_points() {
        let mut world = World::new();
        for i in 1..=MAX_LIGHTS {
            point_at(&mut world, i as f32 * 100.0);
        }
        let furthest = MAX_LIGHTS as f32 * 100.0;
        let s = world.spawn();
        world.add_component(s, Transform::new(Vec3::new(0.0, 0.0, 2.0)));
        world.add_component(s, SpotLight::new(Vec3::ONE, 7.0, 20.0, 0.3, 0.5));

        let l = collect_scene_lights(&world, Vec3::ZERO, wide_view(), &Default::default());
        assert_eq!(l.num_lights as usize, MAX_LIGHTS);
        assert_eq!(
            l.lights[0].params[1], 1.0,
            "the spot at the camera is lit, and ranks first"
        );
        assert!(
            !selected_z(&l).contains(&furthest),
            "the furthest point light is the one that gives up its slot: {:?}",
            selected_z(&l)
        );
    }

    /// A light whose sphere of influence is entirely off screen does not take a slot.
    ///
    /// The same light, at the same distance, in front of the camera instead of behind it, does —
    /// so this measures the cull and not the ranking. Without it a level's worth of lights behind
    /// the player competed for the frame's ten slots on distance alone, and won.
    #[test]
    fn a_light_that_cannot_reach_the_screen_is_not_a_candidate() {
        let behind = {
            let mut world = World::new();
            point_at(&mut world, -50.0); // camera looks down +Z, so this is behind it
            collect_scene_lights(&world, Vec3::ZERO, wide_view(), &Default::default())
        };
        assert_eq!(
            behind.num_lights, 0,
            "a light behind the camera lights nothing on screen"
        );

        let in_front = {
            let mut world = World::new();
            point_at(&mut world, 50.0);
            collect_scene_lights(&world, Vec3::ZERO, wide_view(), &Default::default())
        };
        assert_eq!(
            in_front.num_lights, 1,
            "the same light in view must be collected"
        );

        // The cull errs toward keeping: a light behind the camera whose radius reaches across it
        // still lights what is in front, so it must survive.
        let straddling = {
            let mut world = World::new();
            let e = world.spawn();
            world.add_component(e, Transform::new(Vec3::new(0.0, 0.0, -2.0)));
            world.add_component(e, PointLight::new(Vec3::ONE, 5.0, 20.0));
            collect_scene_lights(&world, Vec3::ZERO, wide_view(), &Default::default())
        };
        assert_eq!(
            straddling.num_lights, 1,
            "a light just behind the camera with a 20 m radius still lights the scene in front"
        );
    }
}
