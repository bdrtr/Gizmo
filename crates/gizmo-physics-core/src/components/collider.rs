use gizmo_math::{Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use super::{CollisionLayer, CompoundShape, PhysicsMaterial, Transform};

/// The collision geometry attached to a body, together with the surface response and
/// the filtering rules that apply to it.
///
/// Everything is metres, in the collider's own frame, whose origin is the body's
/// [`Transform`] origin — **not** its centre of mass. `Transform::scale` is not applied
/// to collider geometry anywhere in `gizmo-physics-core` or `gizmo-physics-rigid`, so
/// resizing means building a new shape, not scaling the entity.
///
/// The struct is `#[non_exhaustive]` — see [`Collider::from_shape`] for how to build one
/// from outside this crate. [`Default`] is a 0.5 m sphere with the default material and
/// layer and `is_trigger = false`; it is a placeholder to spread with `..`, not a
/// recommendation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Collider {
    /// The geometry, in the collider's local frame.
    ///
    /// Nothing re-derives from this behind your back. In particular a rigid body's
    /// inertia tensor and centre of mass come from an explicit
    /// `RigidBody::update_inertia_from_collider` call in `gizmo-physics-rigid` (made at
    /// construction time by its callers), so swapping the shape at runtime leaves those
    /// stale until you call it again.
    pub shape: ColliderShape,
    /// Report overlaps, but never push anything.
    ///
    /// A pair where *either* side sets this is diverted in the rigid-body pipeline: it
    /// emits `TriggerEvent`s (`Started` / `Persisting` / `Ended`) and no contact
    /// manifold is built, so the solver never sees it. Layer filtering still applies
    /// first — a trigger is not exempt from `collision_layer`.
    pub is_trigger: bool,
    /// Friction, restitution and density for this collider's surface.
    ///
    /// A contact never uses one collider's material on its own: the pair is folded
    /// through [`PhysicsMaterial::combine`], where the friction and restitution
    /// [`CombineMode`](crate::components::CombineMode)s of *both* materials are resolved
    /// against each other (density is averaged unconditionally). So a slippery collider
    /// does not by itself make a slippery contact.
    pub material: PhysicsMaterial,
    /// Which layer this collider sits on, and which layers it is willing to touch — see
    /// [`CollisionLayer`] for the filtering rule and
    /// [`CollisionLayer::can_collide_with`] for the test itself.
    ///
    /// A [`Collider`] built by any of this type's constructors gets
    /// [`CollisionLayer::default`] — layer 0, mask `u32::MAX` — so filtering is opt-in:
    /// until you call [`Collider::with_layer`], this field excludes nothing.
    pub collision_layer: CollisionLayer,
    /// Makes this a **one-way** surface — a platform you jump up through and land on — that
    /// only stops bodies arriving from the side this direction points to. In the collider's own
    /// frame, so it turns with the body; `Some(Vec3::Y)` is the usual platform. `None` (the
    /// default) is an ordinary solid. See [`Collider::one_way`].
    #[serde(default)]
    pub one_way: Option<Vec3>,
}

impl Default for Collider {
    fn default() -> Self {
        Self {
            shape: ColliderShape::Sphere(SphereShape { radius: 0.5 }),
            is_trigger: false,
            material: PhysicsMaterial::default(),
            collision_layer: CollisionLayer::default(),
            one_way: None,
        }
    }
}

/// Axis-aligned bounds of a vertex list, in its own space. Empty gives a degenerate box at the
/// origin rather than the inverted infinities a bare fold would leave, because an inverted AABB
/// silently overlaps nothing in the broadphase.
fn local_bounds(vertices: &[Vec3]) -> gizmo_math::Aabb {
    if vertices.is_empty() {
        return gizmo_math::Aabb::new(Vec3::ZERO, Vec3::ZERO);
    }
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for v in vertices {
        min = min.min(*v);
        max = max.max(*v);
    }
    gizmo_math::Aabb::new(min, max)
}

impl Collider {
    /// Build a collider from a raw [`ColliderShape`], using the default
    /// material and collision layer with `is_trigger = false`.
    ///
    /// This is the canonical constructor for turning a bare shape into a
    /// [`Collider`]: the struct is `#[non_exhaustive]`, so it cannot be built
    /// with a struct literal from outside this crate. Combine with the
    /// `with_*` builder methods to override defaults.
    pub fn from_shape(shape: ColliderShape) -> Self {
        Self {
            shape,
            ..Default::default()
        }
    }

    /// Calculate AABB for this collider at given transform.
    ///
    /// `position` / `rotation` are the body's [`Transform`] placement — the collider's
    /// local origin, not its centre of mass — and the returned box is world-space. Scale
    /// is not a parameter and is never applied.
    ///
    /// The box is **conservative**: it always contains the shape, but it is not guaranteed
    /// to be the tightest such box — a rotated [`ColliderShape::TriMesh`] in particular is
    /// bounded through the corners of its cached local box (see [`TriMeshShape::local_aabb`])
    /// rather than through its triangles. That is the safe direction for a broadphase — too
    /// big loses time, too small loses contacts.
    ///
    /// Degenerate cases, none of which panic:
    /// - a [`ColliderShape::Plane`] is not actually unbounded here; it reports a
    ///   ±10 000 m cube centred on `position`, which is finite and so, unlike an
    ///   `INFINITY` bound, still participates in min/max folds and overlap tests;
    /// - an empty [`ColliderShape::TriMesh`] gives a single point at `position` (a warn
    ///   is logged), because an inverted `(+inf, -inf)` box would silently overlap
    ///   nothing at all;
    /// - an empty [`ColliderShape::ConvexHull`] or [`ColliderShape::Compound`] *does*
    ///   return that inverted box, and logs a warning — check before feeding it onward.
    pub fn compute_aabb(&self, position: Vec3, rotation: Quat) -> gizmo_math::Aabb {
        self.shape.bounds(position, rotation)
    }

    /// A half-space bounded by the plane `dot(x, normal) == distance`, with `normal`
    /// pointing out of the solid side.
    ///
    /// Both arguments are consumed in **world space**: the plane paths in this crate do
    /// not apply the body's position or rotation to them (see [`PlaneShape`]), so a
    /// plane collider does not follow its entity's [`Transform`].
    ///
    /// Pass a unit-length `normal` — nothing normalizes it, and `distance` is then
    /// metres along it from the world origin.
    pub fn plane(normal: Vec3, distance: f32) -> Self {
        Self {
            shape: ColliderShape::Plane(PlaneShape { normal, distance }),
            ..Default::default()
        }
    }

    /// A sphere of `radius` metres centred on the collider's local origin.
    ///
    /// The cheapest shape in every phase, and its AABB does not depend on the body's
    /// orientation. `radius` is not validated; zero or negative collapses the shape
    /// rather than erroring.
    pub fn sphere(radius: f32) -> Self {
        Self {
            shape: ColliderShape::Sphere(SphereShape { radius }),
            ..Default::default()
        }
    }

    /// A box centred on the collider's local origin, given as **half**-extents in metres
    /// — the full size is `2 * half_extents`.
    ///
    /// Box–box and box–plane contacts have dedicated analytic paths rather than going
    /// through GJK/EPA, so this is the shape to prefer for crates, walls and floors.
    pub fn box_collider(half_extents: Vec3) -> Self {
        Self {
            shape: ColliderShape::Box(BoxShape { half_extents }),
            ..Default::default()
        }
    }

    /// One collider made of several, each placed at a [`Transform`] relative to the body — a
    /// maze board's floor tiles and walls, a table's top and legs. Only each part's *shape* is
    /// taken; material, trigger flag and layer are the compound's own (set them on the result).
    ///
    /// Writing the `Compound` variant by hand meant boxing every shape; and the other route,
    /// child entities with colliders, folds them in from their transforms every frame. As with
    /// [`offset_box`](Self::offset_box), a moving body's centre of mass comes from the parts'
    /// positions.
    ///
    /// ```
    /// # use gizmo_physics_core::{Collider, Transform};
    /// # use gizmo_math::Vec3;
    /// let table = Collider::compound([
    ///     (Transform::new(Vec3::new(0.0, 1.0, 0.0)), Collider::box_collider(Vec3::new(1.0, 0.05, 0.6))),
    ///     (Transform::new(Vec3::new(0.9, 0.5, 0.5)), Collider::box_collider(Vec3::new(0.05, 0.5, 0.05))),
    /// ]);
    /// let aabb = table.compute_aabb(Vec3::ZERO, gizmo_math::Quat::IDENTITY);
    /// assert!((aabb.max.y - 1.05).abs() < 1e-5 && aabb.min.y.abs() < 1e-5);
    /// ```
    pub fn compound(parts: impl IntoIterator<Item = (Transform, Collider)>) -> Self {
        Self {
            shape: ColliderShape::Compound(
                parts
                    .into_iter()
                    .map(|(t, c)| (t, Box::new(c.shape)))
                    .collect(),
            ),
            ..Default::default()
        }
    }

    /// A box whose centre sits `offset` metres from the collider's local origin, built as
    /// a one-part [`ColliderShape::Compound`].
    ///
    /// Use it when the body's origin has to stay where it is — a wheel hub, a mesh pivot
    /// at the feet — and the collider belongs somewhere else. `offset` rotates with the
    /// body.
    ///
    /// The offset is not free: `RigidBody::update_inertia_from_collider` in
    /// `gizmo-physics-rigid` derives a compound's centre of mass from its parts'
    /// positions, so a single offset part moves the body's centre of mass to `offset`.
    /// That is usually what you want, and it is why an offset box is not the same thing
    /// as moving the entity.
    pub fn offset_box(offset: Vec3, half_extents: Vec3) -> Self {
        Self {
            shape: ColliderShape::Compound(
                vec![(
                    Transform::new(offset),
                    Box::new(ColliderShape::Box(BoxShape { half_extents })),
                )]
                .into(),
            ),
            ..Default::default()
        }
    }

    /// A capsule along the collider's local **+Y** axis, centred on the local origin.
    ///
    /// `half_height` is the half-length of the *cylindrical* section only, so the total
    /// length is `2 * (half_height + radius)` metres. `half_height == 0.0` degenerates to
    /// a sphere of `radius` rather than to nothing.
    ///
    /// The +Y convention is baked in: to lay a capsule on its side, rotate the body.
    pub fn capsule(radius: f32, half_height: f32) -> Self {
        Self {
            shape: ColliderShape::Capsule(CapsuleShape {
                radius,
                half_height,
            }),
            ..Default::default()
        }
    }

    /// A solid cylinder along the collider's local **+Y** axis, centred on the local origin.
    ///
    /// `half_height` is half the *whole* cylinder, so the total height is `2 * half_height`
    /// metres — unlike [`Collider::capsule`], where the same argument excludes the caps. A
    /// wheel of diameter 0.7 m and width 0.25 m is `Collider::cylinder(0.35, 0.125)` laid on
    /// its side by rotating the body.
    ///
    /// The +Y convention is baked in, as it is for the capsule: to lay a cylinder down, rotate
    /// the body rather than looking for an axis parameter.
    pub fn cylinder(radius: f32, half_height: f32) -> Self {
        Self {
            shape: ColliderShape::Cylinder(CylinderShape {
                radius,
                half_height,
            }),
            ..Default::default()
        }
    }

    /// A solid cone along the collider's local **+Y** axis: base at `-half_height`, apex at
    /// `+half_height`.
    ///
    /// `half_height` is half the *whole* cone, as for [`Collider::cylinder`] — a traffic cone
    /// 0.7 m tall on a 0.2 m base is `Collider::cone(0.2, 0.35)`. To point it downwards, rotate
    /// the body; there is no axis parameter, by the same convention as the capsule and cylinder.
    ///
    /// See [`ConeShape`] for what its support function does differently from the cylinder's, and
    /// for the note on the centre of mass.
    pub fn cone(radius: f32, half_height: f32) -> Self {
        Self {
            shape: ColliderShape::Cone(ConeShape {
                radius,
                half_height,
            }),
            ..Default::default()
        }
    }

    /// A terrain heightfield: `rows * cols` samples on a lattice centred on the collider's local
    /// origin.
    ///
    /// `heights` is row-major (`heights[row * cols + col]`, `col` along X, `row` along Z) in
    /// units of `scale.y`; `scale` is (cell size in X, height multiplier, cell size in Z). The
    /// footprint is therefore `(cols-1)·scale.x` by `(rows-1)·scale.z`, centred on the origin —
    /// place the terrain by moving the body, not by offsetting the samples.
    ///
    /// Inconsistent input does not panic and does not guess: a sample count that disagrees with
    /// `rows * cols`, or a lattice too small to make a single cell, logs a warning and yields a
    /// field that **collides with nothing**. That is the same choice the rest of this file makes
    /// for degenerate geometry, and the warning is what keeps it from being silent.
    ///
    /// The shape is for static bodies. Nothing stops you attaching it to a dynamic one, but its
    /// inertia falls back to a unit box and its own motion is not what the per-cell dispatch is
    /// written for.
    pub fn heightfield(heights: Vec<f32>, rows: u32, cols: u32, scale: Vec3) -> Self {
        let usable = rows >= 2 && cols >= 2 && heights.len() == (rows as usize) * (cols as usize);
        if !usable {
            tracing::warn!(
                rows,
                cols,
                samples = heights.len(),
                "heightfield needs at least a 2x2 lattice and one sample per node; \
                 this one collides with nothing"
            );
        }
        let (heights, rows, cols) = if usable {
            (heights, rows, cols)
        } else {
            (Vec::new(), 0, 0)
        };
        let mut shape = HeightfieldShape {
            heights: std::sync::Arc::new(heights),
            rows,
            cols,
            scale,
            local_aabb: gizmo_math::Aabb::new(Vec3::ZERO, Vec3::ZERO),
            friction: None,
        };
        shape.local_aabb = shape.measure_local_aabb();
        Self {
            shape: ColliderShape::Heightfield(shape),
            ..Default::default()
        }
    }

    /// The same heightfield, with its ground's dynamic friction at each sample (row-major, one per
    /// height) — grip that changes over the terrain: the gravel of a road, the grass beside it.
    /// [`dynamic_friction_at`](Self::dynamic_friction_at) reads it; a wheel asks that where it
    /// touches. Rigid-body contacts still use the collider's one material.
    ///
    /// A list of another length than the heights, or on a collider that is not a heightfield, is
    /// left out with a warning — the collider keeps its material's friction everywhere.
    #[must_use]
    pub fn with_heightfield_friction(mut self, friction: Vec<f32>) -> Self {
        match &mut self.shape {
            ColliderShape::Heightfield(field) if friction.len() == field.heights.len() => {
                field.friction = Some(std::sync::Arc::new(friction));
            }
            ColliderShape::Heightfield(field) => tracing::warn!(
                samples = field.heights.len(),
                friction = friction.len(),
                "heightfield friction needs one value per height sample; left out"
            ),
            _ => {
                tracing::warn!("with_heightfield_friction on a collider that is not a heightfield")
            }
        }
        self
    }

    /// The dynamic friction of this collider's surface at a point in the world, the collider
    /// standing at `transform`: its material's — except on a heightfield that carries friction per
    /// sample ([`with_heightfield_friction`](Self::with_heightfield_friction)), where it is the
    /// ground's at that point.
    #[must_use]
    pub fn dynamic_friction_at(&self, transform: &Transform, point: Vec3) -> f32 {
        if let ColliderShape::Heightfield(field) = &self.shape {
            let local = transform.rotation.inverse() * (point - transform.position);
            if let Some(friction) = field.friction_at(local) {
                return friction;
            }
        }
        self.material.dynamic_friction
    }

    /// The convex hull of `points`, computed now via [`crate::quickhull`].
    ///
    /// `points` are in the collider's local frame (metres) and need no ordering: interior
    /// points are discarded, so only hull vertices survive into the shape. Fewer than four
    /// points — or a degenerate, near-coplanar set — produces a shape with the points but
    /// **no faces**, which GJK/EPA still works with, while [`crate::raycast::Raycast`]
    /// falls back to a bounding-box approximation of it.
    ///
    /// Quickhull here deliberately uses ordered containers, so a given input produces the
    /// same vertex and face ordering on every run of the same build. As everywhere in
    /// this engine, that is a same-platform guarantee only.
    ///
    /// The hull is built once, here, and stored behind `Arc`s, so cloning the resulting
    /// [`Collider`] afterwards does not copy the geometry.
    pub fn convex_hull(points: &[Vec3]) -> Self {
        let hull = crate::quickhull::compute_convex_hull(points);
        Self {
            shape: ColliderShape::ConvexHull(ConvexHullShape {
                vertices: std::sync::Arc::new(hull.vertices),
                faces: std::sync::Arc::new(hull.faces),
            }),
            ..Default::default()
        }
    }

    /// A **static triangle mesh** collider: terrain, a track surface, a level's geometry.
    ///
    /// Takes the mesh by value because building the BVH **reorders the indices** — the tree's
    /// `first_tri_index` addresses that reordered array, so the two must travel together and a
    /// caller keeping its own copy would be keeping the wrong one.
    ///
    /// The mesh is the one shape that is genuinely *concave*, which is the whole reason it exists
    /// as a shape rather than as a convex hull. See [`crate::narrowphase::NarrowPhase`]: a pair
    /// involving one is dispatched per-triangle, not through GJK over the whole thing.
    ///
    /// Meant for **static** bodies. There is no inertia tensor for an arbitrary mesh here, and a
    /// dynamic one would be asking the solver a question this shape cannot answer.
    ///
    /// A failed BVH build (an index past the end, a mesh past `u32::MAX` triangles) leaves an
    /// empty tree and logs it. That degrades to "collides with nothing" rather than to a panic or,
    /// worse, a silent O(n) scan nobody notices until the frame budget is gone.
    pub fn trimesh(vertices: Vec<Vec3>, mut indices: Vec<u32>) -> Self {
        let bvh = crate::bvh::BvhTree::build(&vertices, &mut indices).unwrap_or_else(|e| {
            tracing::warn!(
                error = %e,
                vertex_count = vertices.len(),
                index_count = indices.len(),
                "TriMesh collider BVH build failed; this mesh will collide with nothing"
            );
            crate::bvh::BvhTree::default()
        });
        let local_aabb = local_bounds(&vertices);
        let ridges = mesh_ridges(&vertices, &indices);
        Self {
            shape: ColliderShape::TriMesh(TriMeshShape {
                vertices: std::sync::Arc::new(vertices),
                indices: std::sync::Arc::new(indices),
                bvh: std::sync::Arc::new(bvh),
                local_aabb,
                ridges: std::sync::Arc::new(ridges),
            }),
            ..Default::default()
        }
    }

    /// Sets [`Collider::is_trigger`] in a builder chain — see that field for what a
    /// trigger pair does instead of colliding. Takes the flag as an argument rather than
    /// asserting it, so a caller can forward a config value without branching.
    pub fn with_trigger(mut self, is_trigger: bool) -> Self {
        self.is_trigger = is_trigger;
        self
    }

    /// Replaces the whole [`PhysicsMaterial`] — including `density` and both
    /// [`CombineMode`](crate::components::CombineMode)s, which the narrower
    /// [`Collider::with_restitution`] / [`Collider::with_friction`] shortcuts leave
    /// alone. Call this first if you mean to combine the two.
    ///
    /// Unlike those shortcuts, nothing is clamped here: the material is stored verbatim.
    pub fn with_material(mut self, material: PhysicsMaterial) -> Self {
        self.material = material;
        self
    }

    /// The surface this collider presents once the entity's own `PhysicsMaterial` **component**
    /// is taken into account: the component, when there is one, wins over
    /// [`material`](Self::material).
    ///
    /// The one rule both ECS→physics bridges apply — `gizmo-physics-rigid`'s step, which builds
    /// what the contact solver sees, and `gizmo-physics-dynamics`' wheel fallback — so a body
    /// cannot have one surface for collisions and another for tyres.
    ///
    /// It exists because the component used to be inert. `PhysicsMaterial` is an ECS component,
    /// `world.add_component(ground, PhysicsMaterial::ASPHALT)` compiles, and nothing read it: the
    /// solver and the wheels both took `Collider::material`, which a `Collider::trimesh` leaves at
    /// the default (dynamic friction 0.5). Measured downstream: every tyre then held
    /// 0.5 / 0.65 = 77 % of its asphalt grip, and a car's lateral limit read 0.62 g instead of
    /// 0.84 g — with the asphalt component sitting on the road the whole time.
    #[must_use]
    pub fn material_with(&self, component: Option<&PhysicsMaterial>) -> PhysicsMaterial {
        component.copied().unwrap_or(self.material)
    }

    /// Bounciness (restitution) shortcut — set it on one line without building a full material.
    /// E.g.: `Collider::sphere(0.5).with_restitution(0.9)` (a ball that bounces many times).
    pub fn with_restitution(mut self, restitution: f32) -> Self {
        self.material.restitution = restitution.clamp(0.0, 1.0);
        self
    }

    /// Friction shortcut (static = dynamic = `friction`).
    pub fn with_friction(mut self, friction: f32) -> Self {
        let f = friction.max(0.0);
        self.material.static_friction = f;
        self.material.dynamic_friction = f;
        self
    }

    // Backwards compatibility wrappers
    /// Back-compatibility alias for [`Collider::box_collider`], kept for older call
    /// sites. The name is historical and misleading: the shape is an oriented box that
    /// rotates with the body, not an axis-aligned one.
    pub fn aabb(half_extents: Vec3) -> Self {
        Self::box_collider(half_extents)
    }

    /// Back-compatibility alias for [`Collider::sphere`], identical in every respect.
    pub fn new_sphere(radius: f32) -> Self {
        Self::sphere(radius)
    }

    /// Back-compatibility alias for [`Collider::box_collider`] with the extents spread
    /// over three arguments. `x`, `y`, `z` are **half**-extents, so this is a box of full
    /// size `2x × 2y × 2z` — the name reads like full dimensions and is not.
    pub fn new_aabb(x: f32, y: f32, z: f32) -> Self {
        Self::box_collider(Vec3::new(x, y, z))
    }

    // ── 2-D shapes ──────────────────────────────────────────────────────────────────────────
    //
    // The engine does 2-D physics as 3-D shapes confined to the XY plane
    // (`RigidBody::planar_xy` in `gizmo-physics-rigid`): one solver, one determinism contract,
    // and 2-D bodies that collide with 3-D ones for free. What a 2-D game was missing was not a
    // solver but the *shapes* — a ramp, a triangle, a hilly ground line — which these build from
    // points in the plane. Each one is centred on z = 0 and `depth` thick along Z.

    /// A circle of `radius` in the XY plane — a sphere, which on a body locked to the plane
    /// behaves as a disc. Named for the 2-D author looking for it.
    pub fn circle_2d(radius: f32) -> Self {
        Self::sphere(radius)
    }

    /// A `size.x × size.y` rectangle in the XY plane, centred on the origin, `depth` thick.
    pub fn rect_2d(size: Vec2, depth: f32) -> Self {
        Self::box_collider((size * 0.5).abs().extend(Self::half_depth(depth)))
    }

    /// A convex polygon in the XY plane — a ramp, a wedge, a triangle — extruded `depth` along Z.
    ///
    /// The points are in the collider's local frame, in any order. A non-convex outline collides
    /// as its **convex hull** (an L collides as the hull stretched around it): for a concave solid,
    /// build it from several polygons, or use [`polyline_2d`](Self::polyline_2d) for static
    /// ground. Fewer than three distinct points, or points all on one line, have no area and give
    /// a thin sliver rather than nothing; give the polygon an area.
    ///
    /// Collides through GJK/EPA, like every [`ConvexHull`](ColliderShape::ConvexHull). A body
    /// using it computes its inertia with `RigidBody::update_inertia_from_collider` like any
    /// other shape.
    pub fn polygon_2d(points: &[Vec2], depth: f32) -> Self {
        let hz = Self::half_depth(depth);
        let prism: Vec<Vec3> = points
            .iter()
            .flat_map(|p| [p.extend(-hz), p.extend(hz)])
            .collect();
        Self::convex_hull(&prism)
    }

    /// A **static** chain of segments through `points` in the XY plane — hilly ground, a slope, a
    /// cave ceiling — extruded `depth` along Z into a strip of quads.
    ///
    /// The chain is open: it does not close back to the first point, and it is a surface, not a
    /// solid — a body can be on either side of it. Built as a [`trimesh`](Self::trimesh), which
    /// is meant for static bodies. Fewer than two points build a mesh with no triangles, which
    /// collides with nothing.
    pub fn polyline_2d(points: &[Vec2], depth: f32) -> Self {
        let hz = Self::half_depth(depth);
        let vertices: Vec<Vec3> = points
            .iter()
            .flat_map(|p| [p.extend(-hz), p.extend(hz)])
            .collect();
        let mut indices = Vec::with_capacity(points.len().saturating_sub(1) * 6);
        for i in 0..points.len().saturating_sub(1) as u32 {
            let (a0, a1, b0, b1) = (2 * i, 2 * i + 1, 2 * i + 2, 2 * i + 3);
            indices.extend_from_slice(&[a0, b0, b1, a0, b1, a1]);
        }
        Self::trimesh(vertices, indices)
    }

    fn half_depth(depth: f32) -> f32 {
        if depth.is_finite() {
            (depth.abs() * 0.5).max(1e-3)
        } else {
            0.5
        }
    }

    /// Back-compatibility alias for [`Collider::capsule`]; same local +Y axis and the
    /// same cylinder-only `half_height`.
    pub fn new_capsule(radius: f32, half_height: f32) -> Self {
        Self::capsule(radius, half_height)
    }

    /// Replaces both halves of [`Collider::collision_layer`] — the layer this collider
    /// is on *and* its acceptance mask. To change only one, build the [`CollisionLayer`]
    /// yourself; the default `CollisionLayer::new(n)` accepts every layer.
    pub fn with_layer(mut self, layer: CollisionLayer) -> Self {
        self.collision_layer = layer;
        self
    }

    /// Makes this collider a one-way surface that stops only bodies on the `up` side of it
    /// (collider-local, normalised here) — the classic jump-through platform.
    ///
    /// The rule, applied to each contact pair in the pipeline: a contact is kept only when its
    /// normal points out of the platform within 60° of `up`, **and** the other body is not
    /// moving into the `up` direction relative to the platform faster than 0.1 m/s. So a body
    /// rising from below passes through, a body falling onto it from above lands, and one that
    /// stops rising while still inside falls through rather than being popped onto the top.
    /// Everything else about the contact (material, layers, events) is unchanged. A zero or
    /// non-finite `up` leaves the collider solid.
    pub fn one_way(mut self, up: Vec3) -> Self {
        let up = up.normalize_or_zero();
        self.one_way = (up != Vec3::ZERO).then_some(up);
        self
    }

    /// Whether a contact of this one-way collider (as body **A**, normal pointing from A to the
    /// other body B) should be kept. `world_up` is the one-way direction already in world space;
    /// `rel_vel_b` is B's velocity minus A's. Here, beside the field, so the rule has one home.
    #[must_use]
    pub fn one_way_keeps(world_up: Vec3, normal_a_to_b: Vec3, rel_vel_b: Vec3) -> bool {
        normal_a_to_b.dot(world_up) >= 0.5 && rel_vel_b.dot(world_up) <= 0.1
    }

    /// Volume in cubic metres, used for buoyancy and for weighting the parts of a
    /// compound when its mass is distributed.
    ///
    /// Exact for the primitives (sphere, box, capsule as cylinder + one full sphere).
    /// **Exact** for a [`ColliderShape::ConvexHull`], from its faces (zero for a flat, degenerate
    /// one), and for a [`ColliderShape::Compound`] the sum of its parts' (overlaps counted twice).
    /// **Approximate** for [`ColliderShape::TriMesh`] and [`ColliderShape::Heightfield`]: half the
    /// volume of the unrotated local AABB — static surfaces with no interior.
    ///
    /// Until 2026-11-23 a hull and a compound were the half-AABB too. A box-shaped hull read half
    /// its volume, so it displaced half its water and its compound neighbours took the wrong share
    /// of a body's mass; the ten hulls of a broken 1 m³ crate read 1.126 m³ between them, more than
    /// the crate.
    ///
    /// A [`ColliderShape::Plane`] returns `f32::MAX`, not `INFINITY` — a finite sentinel,
    /// deliberately chosen so downstream arithmetic stays defined where `INFINITY` would
    /// have produced a `NaN` (`INFINITY * 0.0`). It is not a measurement; a half-space
    /// has no finite volume.
    pub fn volume(&self) -> f32 {
        match &self.shape {
            ColliderShape::Sphere(s) => (4.0 / 3.0) * std::f32::consts::PI * s.radius.powi(3),
            ColliderShape::Box(b) => 8.0 * b.half_extents.x * b.half_extents.y * b.half_extents.z,
            ColliderShape::Capsule(c) => {
                let cylinder_vol = std::f32::consts::PI * c.radius.powi(2) * (c.half_height * 2.0);
                let sphere_vol = (4.0 / 3.0) * std::f32::consts::PI * c.radius.powi(3);
                cylinder_vol + sphere_vol
            }
            ColliderShape::Cylinder(c) => {
                std::f32::consts::PI * c.radius.powi(2) * (c.half_height * 2.0)
            }
            ColliderShape::Cone(c) => {
                // A third of the cylinder that bounds it.
                std::f32::consts::PI * c.radius.powi(2) * (c.half_height * 2.0) / 3.0
            }
            ColliderShape::Plane(_) => f32::MAX, // Safe value instead of INFINITY for inertia calculations
            ColliderShape::ConvexHull(h) => {
                // Tetrahedra from an interior point (the vertices' mean) to each outward face.
                let Some(&first) = h.vertices.first() else {
                    return 0.0;
                };
                let inside = h
                    .vertices
                    .iter()
                    .fold(Vec3::ZERO, |sum, &v| sum + (v - first))
                    / h.vertices.len() as f32
                    + first;
                let six = h.faces.iter().fold(0.0f32, |sum, &[a, b, c]| {
                    let corner =
                        |i: u32| h.vertices.get(i as usize).copied().unwrap_or(inside) - inside;
                    sum + corner(a).dot(corner(b).cross(corner(c)))
                });
                six.abs() / 6.0
            }
            ColliderShape::Compound(parts) => parts
                .iter()
                .map(|(_, part)| Collider::from_shape((**part).clone()).volume())
                .sum(),
            ColliderShape::TriMesh(_) | ColliderShape::Heightfield(_) => {
                let aabb = self.compute_aabb(Vec3::ZERO, Quat::IDENTITY);
                let e = aabb.max - aabb.min;
                e.x * e.y * e.z * 0.5 // Approximate volume from AABB
            }
        }
    }

    /// Half the shape's extent along the collider's local **Y** axis, in metres.
    ///
    /// Orientation is not a parameter and is not accounted for, so this is the *unrotated*
    /// half-height: a body lying on its side still reports its upright figure. It is what
    /// the buoyancy path uses to estimate how deep a body is submerged, where the
    /// approximation is tolerable; it may not be elsewhere.
    ///
    /// For the primitives the shape is centred on the local origin, so `y ± extents_y()`
    /// brackets it. For [`ColliderShape::TriMesh`], [`ColliderShape::ConvexHull`] and
    /// [`ColliderShape::Compound`] this is half the local AABB's Y span, which need not be
    /// centred on the origin — an offset compound's true top and bottom are not
    /// symmetric about it.
    ///
    /// A [`ColliderShape::Plane`] reports `0.0`: no thickness. Note that the same shape
    /// reports `f32::MAX` from [`Collider::volume`] — the two functions do not treat a
    /// half-space the same way.
    pub fn extents_y(&self) -> f32 {
        match &self.shape {
            ColliderShape::Sphere(s) => s.radius,
            ColliderShape::Box(b) => b.half_extents.y,
            ColliderShape::Capsule(c) => c.half_height + c.radius,
            ColliderShape::Cylinder(c) => c.half_height,
            ColliderShape::Cone(c) => c.half_height,
            ColliderShape::Plane(_) => 0.0,
            ColliderShape::TriMesh(_)
            | ColliderShape::Heightfield(_)
            | ColliderShape::ConvexHull(_)
            | ColliderShape::Compound(_) => {
                let aabb = self.compute_aabb(Vec3::ZERO, Quat::IDENTITY);
                (aabb.max.y - aabb.min.y) * 0.5
            }
        }
    }
}

/// `a == b`, asking first whether they are one allocation. A shape cloned from another shares its
/// data — that is what makes a collider cheap to copy — so the copy the physics world keeps of an
/// unchanged collider is equal to it without a vertex being read. Comparing a level's mesh with
/// itself used to read all of it.
fn shared_or_equal<T: PartialEq>(a: &std::sync::Arc<T>, b: &std::sync::Arc<T>) -> bool {
    std::sync::Arc::ptr_eq(a, b) || **a == **b
}

// The three shapes that hold shared data compare it through `shared_or_equal`. Each names every
// field in a pattern, so a field added later does not compile until it is compared here.

impl PartialEq for TriMeshShape {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            vertices,
            indices,
            bvh,
            local_aabb,
            ridges,
        } = self;
        *local_aabb == other.local_aabb
            && shared_or_equal(vertices, &other.vertices)
            && shared_or_equal(indices, &other.indices)
            && shared_or_equal(bvh, &other.bvh)
            && shared_or_equal(ridges, &other.ridges)
    }
}

impl PartialEq for HeightfieldShape {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            heights,
            rows,
            cols,
            scale,
            local_aabb,
            friction,
        } = self;
        *rows == other.rows
            && *cols == other.cols
            && *scale == other.scale
            && *local_aabb == other.local_aabb
            && shared_or_equal(heights, &other.heights)
            && match (friction, &other.friction) {
                (Some(a), Some(b)) => shared_or_equal(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

impl PartialEq for ConvexHullShape {
    fn eq(&self, other: &Self) -> bool {
        let Self { vertices, faces } = self;
        shared_or_equal(vertices, &other.vertices) && shared_or_equal(faces, &other.faces)
    }
}

/// The geometry of a [`Collider`], in the collider's local frame (metres).
///
/// Not every variant travels the same road through the narrowphase. Sphere–sphere,
/// sphere–plane, box–plane and box–box have dedicated analytic paths; every other pair —
/// `Capsule`, `Cylinder` and `ConvexHull` included — goes through the generic support-point and
/// GJK/EPA routes (the module table on [`crate::narrowphase`] lists them). `TriMesh` is
/// dispatched per triangle, because the GJK fallback would collide against its convex hull
/// instead of the mesh. `Plane` and `Compound` are handled entirely by dedicated paths, and
/// reaching [`Gjk::support_point`](crate::gjk::Gjk::support_point) with either is a contract
/// violation — see [`Gjk`](crate::gjk::Gjk) for what that costs.
///
/// Which variant you pick therefore decides more than the silhouette: see
/// [`Collider::trimesh`] for the one shape that is genuinely concave, and
/// [`Collider::volume`] for which variants only approximate their own mass.
// NOT `#[non_exhaustive]`: the engine's own crates (gizmo-physics-rigid) match
// this exhaustively to compute inertia / AABB / narrowphase dispatch. Adding a
// new collider shape is inherently a breaking change (it needs solver support),
// so a major version bump is appropriate — and exhaustive matching lets the
// compiler flag every site that must handle the new shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ColliderShape {
    /// A sphere about the local origin — the only variant with no orientation of its own,
    /// so the body's rotation cancels out of its geometry. See [`Collider::sphere`].
    Sphere(SphereShape),
    /// A box that turns with the body — an oriented box, despite what the
    /// [`Collider::aabb`] alias name suggests.
    Box(BoxShape),
    /// A capsule whose axis is the local +Y direction; rotate the body to lay it down.
    Capsule(CapsuleShape),
    /// A solid cylinder about the local +Y axis — flat circular ends, unlike [`Capsule`]'s
    /// rounded ones. See [`Collider::cylinder`].
    ///
    /// [`Capsule`]: ColliderShape::Capsule
    Cylinder(CylinderShape),
    /// A solid cone about the local +Y axis: circular base at `-half_height`, apex at
    /// `+half_height`. See [`Collider::cone`].
    ///
    /// Convex, so it rides the same GJK/EPA route as the cylinder — but its support function is
    /// **not** the cylinder's with a shrinking radius, because a cone's extreme point in any
    /// direction is either the apex or a point on the base rim, never in between. See
    /// [`ConeShape`].
    Cone(ConeShape),
    /// An infinite half-space — see [`PlaneShape`] for the frame its two fields live in.
    /// Its AABB is a large finite box, not an unbounded one.
    Plane(PlaneShape),
    /// A static triangle mesh — the only variant whose own geometry may be concave,
    /// which is why it is dispatched per triangle through its BVH instead of as one
    /// solid. Meant for static bodies; there is no real inertia tensor for it. Build
    /// with [`Collider::trimesh`].
    TriMesh(TriMeshShape),
    /// A convex polyhedron, handled by GJK/EPA over its vertices. Build with
    /// [`Collider::convex_hull`], which discards interior points.
    ConvexHull(ConvexHullShape),
    /// A regular grid of heights — terrain. Concave like [`TriMesh`], and dispatched per
    /// **cell** for the same reason, but its geometry is arithmetic rather than a tree: the
    /// samples are on a lattice, so which cells a shape overlaps is a division, not a query.
    /// Build with [`Collider::heightfield`].
    ///
    /// [`TriMesh`]: ColliderShape::TriMesh
    Heightfield(HeightfieldShape),
    /// Several sub-shapes, each placed by a [`Transform`] relative to the *parent
    /// collider's* origin.
    ///
    /// Only `position` and `rotation` of that transform are read — `scale` is ignored,
    /// as it is everywhere else in collision. The narrowphase and AABB paths recurse
    /// into each part rather than treating the union as one solid, so a compound is
    /// never reduced to its convex hull; parts are free to overlap, and where they do,
    /// each of them can contribute its own contacts.
    ///
    /// The parts are a [`CompoundShape`], made from a list with `.into()`: with more than a few of
    /// them, a query looks only at those it is near.
    Compound(CompoundShape),
}

/// A scale given in one frame, as the scale along the axes of a frame rotated by `rotation` inside
/// it: how long each of the inner frame's unit axes comes out once the outer scale is applied.
///
/// Exact when the scale is uniform or the axes line up with it (a quarter turn included); a
/// non-uniform scale under a rotation that does not line up would shear the shape, which no shape
/// here can hold, and this is the nearest box-shaped reading of it.
#[must_use]
pub fn scale_along(scale: Vec3, rotation: Quat) -> Vec3 {
    Vec3::new(
        (scale * (rotation * Vec3::X)).length(),
        (scale * (rotation * Vec3::Y)).length(),
        (scale * (rotation * Vec3::Z)).length(),
    )
}

impl ColliderShape {
    /// [`Collider::compute_aabb`], of the shape alone.
    pub(crate) fn bounds(&self, position: Vec3, rotation: Quat) -> gizmo_math::Aabb {
        match self {
            ColliderShape::Sphere(s) => {
                let radius_vec = Vec3::splat(s.radius);
                gizmo_math::Aabb::from_center_half_extents(position, radius_vec)
            }
            ColliderShape::Box(b) => {
                // Rotate the half extents to get world-space AABB
                let corners = [
                    Vec3::new(b.half_extents.x, b.half_extents.y, b.half_extents.z),
                    Vec3::new(-b.half_extents.x, b.half_extents.y, b.half_extents.z),
                    Vec3::new(b.half_extents.x, -b.half_extents.y, b.half_extents.z),
                    Vec3::new(b.half_extents.x, b.half_extents.y, -b.half_extents.z),
                    Vec3::new(-b.half_extents.x, -b.half_extents.y, b.half_extents.z),
                    Vec3::new(-b.half_extents.x, b.half_extents.y, -b.half_extents.z),
                    Vec3::new(b.half_extents.x, -b.half_extents.y, -b.half_extents.z),
                    Vec3::new(-b.half_extents.x, -b.half_extents.y, -b.half_extents.z),
                ];

                let mut min = Vec3::splat(f32::INFINITY);
                let mut max = Vec3::splat(f32::NEG_INFINITY);

                for corner in &corners {
                    let rotated = rotation * (*corner);
                    let world_pos = position + rotated;
                    min = min.min(world_pos);
                    max = max.max(world_pos);
                }

                gizmo_math::Aabb::new(min, max)
            }
            ColliderShape::Capsule(c) => {
                let axis = rotation * Vec3::Y;
                let half_height_vec = axis * c.half_height;
                let radius_vec = Vec3::splat(c.radius);
                let extent = half_height_vec.abs() + radius_vec;
                gizmo_math::Aabb::from_center_half_extents(position, extent)
            }
            ColliderShape::Cylinder(c) => {
                // Exact analytically, and conservative numerically: when the axis lands on a
                // world axis, `sqrt(1 - a_i²)` sits on a square-root singularity, so a
                // quaternion's last bits of error (ε ≈ 6e-8) come out as ≈ r·sqrt(2ε) — measured
                // at 1.2e-4 m for a 0.35 m wheel laid on its side. It always errs LARGER, which
                // is the direction a broadphase bound is allowed to err in.
                //
                // Exact, not the capsule's bound with a different radius. A capsule's caps are
                // spheres, so its extent on every axis grows by the full radius; a cylinder's
                // are discs, and a disc perpendicular to axis `a` only reaches
                // `r·sqrt(1 - a_i²)` along world axis `i` — zero along the axis itself. Using
                // the capsule formula here would inflate an upright cylinder's box by its
                // radius top and bottom, which is a broadphase false positive on every body
                // standing on top of another.
                let axis = rotation * Vec3::Y;
                let extent = Vec3::new(
                    (c.half_height * axis.x).abs()
                        + c.radius * (1.0 - axis.x * axis.x).max(0.0).sqrt(),
                    (c.half_height * axis.y).abs()
                        + c.radius * (1.0 - axis.y * axis.y).max(0.0).sqrt(),
                    (c.half_height * axis.z).abs()
                        + c.radius * (1.0 - axis.z * axis.z).max(0.0).sqrt(),
                );
                gizmo_math::Aabb::from_center_half_extents(position, extent)
            }
            ColliderShape::Cone(c) => {
                // Exact, and NOT the cylinder's box: a cone is an apex plus a base disc, so its
                // extent is the union of a point and a disc rather than of two discs. Treating it
                // as a cylinder would inflate the box by the full radius at the apex end — a
                // broadphase false positive on everything standing above a cone, and on a scene
                // of traffic cones that is every pair.
                //
                // The disc term is the cylinder's, and carries the same measured wrinkle: when
                // the axis lands on a world axis `sqrt(1 - a_i²)` sits on a square-root
                // singularity, so a quaternion's last bits come out as ≈ r·sqrt(2ε). It errs
                // outwards, which is the direction a bound may err in.
                let axis = rotation * Vec3::Y;
                let apex = position + axis * c.half_height;
                let base_center = position - axis * c.half_height;
                let disc = Vec3::new(
                    c.radius * (1.0 - axis.x * axis.x).max(0.0).sqrt(),
                    c.radius * (1.0 - axis.y * axis.y).max(0.0).sqrt(),
                    c.radius * (1.0 - axis.z * axis.z).max(0.0).sqrt(),
                );
                gizmo_math::Aabb {
                    min: apex.min(base_center - disc).into(),
                    max: apex.max(base_center + disc).into(),
                }
            }
            ColliderShape::Plane(_) => {
                // Infinite plane - use a very large AABB
                let large = 10000.0;
                gizmo_math::Aabb::new(position - Vec3::splat(large), position + Vec3::splat(large))
            }
            ColliderShape::Heightfield(hf) => {
                // The cached local box through its eight corners, exactly as the triangle mesh
                // does it: exact for an axis-aligned rotation, a conservative superset otherwise,
                // and independent of how many samples the field holds.
                let (lo, hi) = (hf.local_aabb.min, hf.local_aabb.max);
                let mut min = Vec3::splat(f32::INFINITY);
                let mut max = Vec3::splat(f32::NEG_INFINITY);
                for i in 0..8 {
                    let corner = Vec3::new(
                        if i & 1 == 0 { lo.x } else { hi.x },
                        if i & 2 == 0 { lo.y } else { hi.y },
                        if i & 4 == 0 { lo.z } else { hi.z },
                    );
                    let world = position + rotation * corner;
                    min = min.min(world);
                    max = max.max(world);
                }
                gizmo_math::Aabb::new(min, max)
            }
            ColliderShape::TriMesh(tm) => {
                if tm.vertices.is_empty() {
                    // Was an inverted (+inf, -inf) box, which this file already recorded as
                    // "silently breaks broadphase overlap tests". A degenerate box at the body's
                    // position overlaps nothing either, and does it without poisoning a min/max
                    // fold somewhere upstream.
                    tracing::warn!("TriMesh collider has no vertices; its AABB is a point");
                    return gizmo_math::Aabb::new(position, position);
                }
                // Eight corners of the box measured when the collider was built, rather than
                // every vertex transformed — see `TriMeshShape::local_aabb`. Exact for an
                // axis-aligned rotation and a conservative superset otherwise, which is what a
                // broadphase bound is allowed to be.
                let (lo, hi) = (Vec3::from(tm.local_aabb.min), Vec3::from(tm.local_aabb.max));
                let mut min = Vec3::splat(f32::INFINITY);
                let mut max = Vec3::splat(f32::NEG_INFINITY);
                for i in 0..8 {
                    let corner = Vec3::new(
                        if i & 1 == 0 { lo.x } else { hi.x },
                        if i & 2 == 0 { lo.y } else { hi.y },
                        if i & 4 == 0 { lo.z } else { hi.z },
                    );
                    let p = position + rotation * corner;
                    min = min.min(p);
                    max = max.max(p);
                }
                gizmo_math::Aabb::new(min, max)
            }
            ColliderShape::ConvexHull(ch) => {
                if ch.vertices.is_empty() {
                    tracing::warn!(
                        "ConvexHull collider has no vertices; computed AABB is degenerate (inverted)"
                    );
                }
                let mut min = Vec3::splat(f32::INFINITY);
                let mut max = Vec3::splat(f32::NEG_INFINITY);
                for v in ch.vertices.iter() {
                    let world_pos = position + rotation * (*v);
                    min = min.min(world_pos);
                    max = max.max(world_pos);
                }
                gizmo_math::Aabb::new(min, max)
            }
            ColliderShape::Compound(shapes) => {
                if shapes.is_empty() {
                    tracing::warn!(
                        "Compound collider has no sub-shapes; computed AABB is degenerate (inverted)"
                    );
                }
                let mut min = Vec3::splat(f32::INFINITY);
                let mut max = Vec3::splat(f32::NEG_INFINITY);
                // Of many parts, the eight corners of what holds them all, as a mesh's: exact for an
                // unturned collider and a little wide for a turned one.
                if let Some(whole) = shapes.kept_bounds() {
                    for corner in whole.corners() {
                        let world = position + rotation * Vec3::from(corner);
                        min = min.min(world);
                        max = max.max(world);
                    }
                    return gizmo_math::Aabb::new(min, max);
                }
                for (local_t, sub_shape) in shapes {
                    let sub_aabb = sub_shape.bounds(
                        position + rotation.mul_vec3(local_t.position),
                        rotation * local_t.rotation,
                    );
                    min = min.min(sub_aabb.min.into());
                    max = max.max(sub_aabb.max.into());
                }
                gizmo_math::Aabb::new(min, max)
            }
        }
    }

    /// Half the shape's thinnest width, or less: how far another body may get into it before the
    /// shortest way out is its far side. The same however the shape is turned.
    ///
    /// Exact for a sphere, a box, a capsule and a cylinder. For a cone and a hull it is the radius
    /// of a sphere that fits inside (a hull's: the least distance from its vertices' centre to a
    /// face), which is never more than half the thinnest width: an under-estimate, the side that
    /// makes a pair count as fast sooner, never later. A plane, a mesh and a height field are
    /// surfaces, as thin as a wall can be: zero. A compound, its thinnest part's; scale ignored, as
    /// everywhere in collision.
    ///
    /// The smallest half-extent of the shape's world bounds stood in for this, and a turned thin
    /// wall's bounds are as thick as it is wide: a CCD ball shot at a wall tilted a few degrees was
    /// judged slow against it, met it only overlapping past its middle, and was pushed out of the
    /// far side (2026-11-25).
    pub fn half_thickness(&self) -> f32 {
        match self {
            ColliderShape::Sphere(s) => s.radius,
            ColliderShape::Box(b) => b.half_extents.min_element(),
            ColliderShape::Capsule(c) => c.radius,
            ColliderShape::Cylinder(c) => c.radius.min(c.half_height),
            ColliderShape::Cone(c) => {
                // The inscribed sphere of a cone of base radius r and height h: r·h / (r + √(r² + h²)).
                let (r, h) = (c.radius, 2.0 * c.half_height);
                let slant = (r * r + h * h).sqrt();
                if r + slant > 0.0 {
                    r * h / (r + slant)
                } else {
                    0.0
                }
            }
            ColliderShape::ConvexHull(hull) => {
                let n = hull.vertices.len();
                if n == 0 || hull.faces.is_empty() {
                    return 0.0;
                }
                let centre = hull.vertices.iter().copied().sum::<Vec3>() / n as f32;
                let thinnest = hull
                    .faces
                    .iter()
                    .filter_map(|f| {
                        let [a, b, c] = f.map(|i| hull.vertices.get(i as usize).copied());
                        let (a, b, c) = (a?, b?, c?);
                        let normal = (b - a).cross(c - a).try_normalize()?;
                        Some((a - centre).dot(normal).abs())
                    })
                    .fold(f32::INFINITY, f32::min);
                // No face with an area: a flat hull.
                if thinnest.is_finite() {
                    thinnest
                } else {
                    0.0
                }
            }
            ColliderShape::Plane(_) | ColliderShape::TriMesh(_) | ColliderShape::Heightfield(_) => {
                0.0
            }
            ColliderShape::Compound(parts) => {
                let thinnest = parts
                    .iter()
                    .map(|(_, s)| s.half_thickness())
                    .fold(f32::INFINITY, f32::min);
                if thinnest.is_finite() {
                    thinnest
                } else {
                    0.0
                }
            }
        }
    }

    /// This shape scaled by `scale` along its own axes — what a collider under a scaled parent
    /// becomes (`gizmo-physics-rigid` composes a child's collider with its ancestors' scale, never
    /// with the entity's own, which is its mesh's).
    ///
    /// A box and every hull, mesh and height field scale exactly, a non-uniform scale included. A
    /// round shape keeps its roundness: a sphere's radius takes the largest of the three, and the
    /// radius of a capsule, cylinder or cone the larger across its axis while its height takes the
    /// scale along it. A plane stays a plane through the scaled point it passed through. A compound
    /// scales its parts' places, and each part along its own axes ([`scale_along`]). A sign is
    /// dropped: a mirrored shape is the same shape.
    #[must_use]
    pub fn scaled(&self, scale: Vec3) -> ColliderShape {
        let s = scale.abs();
        if s == Vec3::ONE {
            return self.clone();
        }
        let round = |radius: f32, half_height: f32| (radius * s.x.max(s.z), half_height * s.y);
        match self {
            ColliderShape::Sphere(sphere) => ColliderShape::Sphere(SphereShape {
                radius: sphere.radius * s.max_element(),
            }),
            ColliderShape::Box(b) => ColliderShape::Box(BoxShape {
                half_extents: b.half_extents * s,
            }),
            ColliderShape::Capsule(c) => {
                let (radius, half_height) = round(c.radius, c.half_height);
                ColliderShape::Capsule(CapsuleShape {
                    radius,
                    half_height,
                })
            }
            ColliderShape::Cylinder(c) => {
                let (radius, half_height) = round(c.radius, c.half_height);
                ColliderShape::Cylinder(CylinderShape {
                    radius,
                    half_height,
                })
            }
            ColliderShape::Cone(c) => {
                let (radius, half_height) = round(c.radius, c.half_height);
                ColliderShape::Cone(ConeShape {
                    radius,
                    half_height,
                })
            }
            ColliderShape::Plane(plane) => {
                // The plane through the scaled image of its closest point to the origin, with the
                // normal a scale carries a plane's normal to (the inverse scale, renormalised).
                let safe = s.max(Vec3::splat(1e-6));
                let normal = (plane.normal / safe).normalize_or(plane.normal);
                let point = plane.normal * plane.distance * s;
                ColliderShape::Plane(PlaneShape {
                    normal,
                    distance: normal.dot(point),
                })
            }
            ColliderShape::TriMesh(mesh) => {
                let vertices = mesh.vertices.iter().map(|v| *v * s).collect();
                Collider::trimesh(vertices, mesh.indices.to_vec()).shape
            }
            ColliderShape::ConvexHull(hull) => {
                let vertices: Vec<Vec3> = hull.vertices.iter().map(|v| *v * s).collect();
                Collider::convex_hull(&vertices).shape
            }
            ColliderShape::Heightfield(field) => {
                Collider::heightfield(
                    field.heights.to_vec(),
                    field.rows,
                    field.cols,
                    field.scale * s,
                )
                .shape
            }
            ColliderShape::Compound(parts) => ColliderShape::Compound(
                parts
                    .iter()
                    .map(|(t, shape)| {
                        let mut placed = *t;
                        placed.position = t.position * s;
                        (placed, Box::new(shape.scaled(scale_along(s, t.rotation))))
                    })
                    .collect(),
            ),
        }
    }
}

/// A sphere centred on the collider's local origin. See [`Collider::sphere`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SphereShape {
    /// Radius in metres. Not validated at construction or on deserialize: zero and
    /// negative values are stored as given and yield a degenerate shape rather than an
    /// error.
    pub radius: f32,
}

/// A box centred on the collider's local origin, oriented by the body's rotation.
/// See [`Collider::box_collider`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BoxShape {
    /// Half the box's size on each local axis, in metres — the box spans
    /// `-half_extents ..= +half_extents`, so its full size is twice this.
    pub half_extents: Vec3,
}

/// A capsule aligned with the collider's local +Y axis, centred on the local origin.
/// See [`Collider::capsule`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CapsuleShape {
    /// Radius of the cylinder and of the two hemispherical caps, in metres. The caps are
    /// not extra geometry you can shape independently — this one number rounds both ends.
    pub radius: f32,
    /// Distance in metres from the local origin to either cap-sphere centre — that is, half
    /// the cylindrical section, caps excluded; see [`Collider::capsule`] for the total
    /// length. Not validated at construction or on deserialize.
    pub half_height: f32, // Height of cylindrical part (not including hemispheres)
}

/// A solid cylinder about the collider's local **+Y** axis, centred on the local origin.
/// See [`Collider::cylinder`].
///
/// The difference from [`CapsuleShape`] is the ends: flat discs rather than hemispheres. That
/// is what makes it the shape for a wheel, a barrel or a column — a capsule of the same
/// dimensions rocks on its rounded end where a cylinder stands, and rolls where a cylinder
/// pivots on its rim.
///
/// It is convex, so it goes through the generic GJK/EPA route rather than an analytic one.
/// Worth knowing about the rim: GJK finds the support point of the *exact* cylinder (the
/// circular edge included), so a cylinder resting on its flat end produces contacts spread
/// around that edge rather than a single point — which is what holds it upright.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CylinderShape {
    /// Radius of the circular cross-section, in metres. Not validated at construction or on
    /// deserialize: zero and negative values are stored as given and yield a degenerate shape
    /// rather than an error, exactly as the other primitives do.
    pub radius: f32,
    /// Half the cylinder's length along local Y, in metres — it spans `-half_height ..=
    /// +half_height`, so its total height is twice this. Note that this is *not* the same
    /// convention as [`CapsuleShape::half_height`], which excludes the caps: a cylinder's
    /// half-height is its whole half-height.
    pub half_height: f32,
}

/// A solid cone about the local **+Y** axis: a circular base at `-half_height` and an apex at
/// `+half_height`.
///
/// Convex, so it goes through GJK/EPA — but the support function is the one thing that must not be
/// copied from the cylinder. A cylinder's radial and axial extremes are independent (pick the far
/// side of the rim, then pick an end); a cone's are not, because its radius shrinks to nothing at
/// the apex. Its support point is always **either the apex or a point on the base rim**, whichever
/// is further along the direction — see `Gjk::cone_support`. Choosing radially and axially the way
/// a cylinder does would describe a cylinder, and the shape would balance on a flat top that is
/// not there.
///
/// **The local origin is the geometric midpoint, not the centre of mass.** A solid cone's centroid
/// sits a quarter of the way up from its base, i.e. at `y = -half_height / 2` here, and the engine
/// leaves [`RigidBody::center_of_mass`](../../../gizmo_physics_rigid/components/struct.RigidBody.html#structfield.center_of_mass)
/// alone for every primitive shape — so the inertia tensor is computed **about the origin** to
/// match, rather than about the centroid. That is self-consistent and is the same simplification
/// the box, sphere and capsule already make (for them the two points coincide, which is why it has
/// never had to be said). A body that should topple about its true balance point can set
/// `center_of_mass` to `(0, -half_height / 2, 0)` itself; the tensor then wants the centroid form,
/// `I_xz = (3/20)·m·r² + (3/80)·m·H²`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ConeShape {
    /// Radius of the circular base, in metres. Not validated, exactly as the other primitives are
    /// not: zero and negative values are stored as given and yield a degenerate shape.
    pub radius: f32,
    /// Half the cone's total height along local Y, in metres — the base sits at `-half_height`
    /// and the apex at `+half_height`, so the whole height is twice this. The same convention as
    /// [`CylinderShape::half_height`], and deliberately not [`CapsuleShape::half_height`]'s.
    pub half_height: f32,
}

/// An infinite half-space: everything with `dot(x, normal) < distance` is inside.
///
/// Both fields are **world**-space and are read as-is by the plane paths in
/// [`crate::narrowphase`] and [`crate::raycast`] — the owning body's position and
/// rotation are not applied to them, so moving or turning the entity does not move the
/// surface. Build one with [`Collider::plane`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlaneShape {
    /// Outward direction of the solid half-space. Assumed unit length: nothing normalizes
    /// it, and a non-unit normal rescales both the meaning of `distance` and the
    /// penetration depths reported for contacts against this plane.
    pub normal: Vec3,
    /// Signed offset of the plane from the world origin along `normal`, in metres — the
    /// plane is `dot(x, normal) == distance`. A ground plane at y = 0 is `normal = +Y`,
    /// `distance = 0.0`; raising the ground to y = 2 means `distance = 2.0`.
    pub distance: f32,
}

/// An indexed triangle mesh with a BVH over it — the one collider shape that is allowed
/// to be concave. Build it with [`Collider::trimesh`], which is the only way to get the
/// four fields into a consistent state.
///
/// `vertices`, `indices` and `bvh` are a package: the tree addresses `indices`, `indices`
/// addresses `vertices`, and the build **reorders** `indices` in place. Constructing this
/// struct by hand from a mesh and a separately-built tree is how you get a mesh that
/// collides against the wrong triangles.
///
/// Everything is stored behind `Arc`, so cloning a mesh collider shares the geometry
/// rather than copying it. Serialization keeps only `vertices` and `indices`; the tree
/// and the cached bounds are rebuilt on load.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(into = "TriMeshShapeData", from = "TriMeshShapeData")]
pub struct TriMeshShape {
    /// Mesh vertices in the collider's local frame, in metres. Positions only — no
    /// normals, no UVs; this is collision geometry, not a renderable mesh.
    pub vertices: std::sync::Arc<Vec<Vec3>>,
    /// Triangle corners, three consecutive entries per triangle, indexing `vertices`.
    ///
    /// **Not in the order you passed in.** The BVH build permutes whole triangles so
    /// each leaf owns a contiguous run, and `bvh`'s leaf ranges are offsets into *this*
    /// array. Any index `>= vertices.len()` makes the build fail rather than panic
    /// later, and a length that is not a multiple of three rounds down — the trailing
    /// one or two entries are left out of the tree.
    pub indices: std::sync::Arc<Vec<u32>>,
    /// Bounding-volume hierarchy over the triangles, never stored in a scene file and
    /// rebuilt from `vertices`/`indices` when the shape is deserialized.
    ///
    /// An **empty** tree is the failure state, and the two consumers disagree about what
    /// it means: mesh contact generation queries the tree and so finds nothing at all —
    /// the mesh collides with nothing — while [`crate::raycast::Raycast`] and
    /// [`Gjk::support_point`](crate::gjk::Gjk::support_point) notice the empty tree and
    /// fall back to a linear scan over every triangle or vertex, staying correct but
    /// losing the acceleration. A mesh that raycasts fine yet nothing lands on is the
    /// signature of a failed build.
    #[serde(skip)]
    pub bvh: std::sync::Arc<crate::bvh::BvhTree>,
    /// The mesh's bounds in its own space, measured once when the collider is built.
    ///
    /// [`Collider::compute_aabb`] used to fold over every vertex, transforming each one. The
    /// broadphase asks for that AABB several times per body per substep — the vehicle alone asks
    /// four times per wheel per step — so a static mesh with real triangle counts spent the frame
    /// budget re-deriving a number that cannot change. With the local box cached, the world AABB
    /// is eight corners rotated, whatever the mesh.
    #[serde(skip)]
    pub local_aabb: gizmo_math::Aabb,
    /// For each triangle (in `indices` order), what each of its edges is: two bits per edge,
    /// edge `i` being the one opposite the triangle's corner `i` — [`EDGE_FLAT`](Self::EDGE_FLAT),
    /// or a fold of more than 5° towards the side the triangle's winding faces away from
    /// ([`EDGE_RIDGE_FRONT`](Self::EDGE_RIDGE_FRONT): an edge that stands out on the front) or
    /// towards it ([`EDGE_RIDGE_BACK`](Self::EDGE_RIDGE_BACK)). An edge with no triangle across it
    /// is [`EDGE_OPEN`](Self::EDGE_OPEN), and one with more than one is flat. Measured once when the collider is built, from positions,
    /// so triangles that share a corner by value rather than by index still meet; rebuilt on load.
    ///
    /// Contact generation needs it to tell a ridge, whose own normal a body may rest along, from
    /// a seam the surface goes on past, where only the face's normal is right (see the
    /// narrowphase's terrain contact). Empty means "nothing known": every edge flat.
    #[serde(skip)]
    pub ridges: std::sync::Arc<Vec<u8>>,
}

impl TriMeshShape {
    /// An edge that is flat, or shared by more than two triangles.
    pub const EDGE_FLAT: u8 = 0;
    /// An edge folding away from the front (the side the winding's normal points to): convex
    /// seen from the front.
    pub const EDGE_RIDGE_FRONT: u8 = 1;
    /// An edge folding towards the front: convex seen from the back.
    pub const EDGE_RIDGE_BACK: u8 = 2;
    /// An edge with no triangle across it: the mesh's border, the top of a wall one sheet thick.
    pub const EDGE_OPEN: u8 = 3;

    /// What edge `edge` (opposite corner `edge`) of triangle `tri` is — one of the `EDGE_*`
    /// values.
    pub fn edge_kind(&self, tri: usize, edge: usize) -> u8 {
        self.ridges
            .get(tri)
            .map_or(Self::EDGE_FLAT, |f| (f >> (2 * edge)) & 3)
    }
}

/// [`TriMeshShape::ridges`] for a mesh.
fn mesh_ridges(vertices: &[Vec3], indices: &[u32]) -> Vec<u8> {
    let tris = indices.len() / 3;
    let corner = |t: usize, k: usize| vertices.get(indices[t * 3 + k] as usize).copied();
    let key = |v: Vec3| [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()];
    // Each edge, by its two corners' positions in a fixed order, to the triangles that have it.
    let mut edges: std::collections::HashMap<([u32; 3], [u32; 3]), Vec<(usize, usize)>> =
        std::collections::HashMap::new();
    for t in 0..tris {
        let (Some(a), Some(b), Some(c)) = (corner(t, 0), corner(t, 1), corner(t, 2)) else {
            continue;
        };
        for (edge, (p, q)) in [(b, c), (c, a), (a, b)].into_iter().enumerate() {
            let (kp, kq) = (key(p), key(q));
            edges
                .entry(if kp <= kq { (kp, kq) } else { (kq, kp) })
                .or_default()
                .push((t, edge));
        }
    }
    let cos_fold = gizmo_math::portable::cos(5f32.to_radians());
    let mut out = vec![0u8; tris];
    for owners in edges.values() {
        if let &[(t, e)] = owners.as_slice() {
            out[t] |= TriMeshShape::EDGE_OPEN << (2 * e);
            continue;
        }
        let &[(t, e), (u, f)] = owners.as_slice() else {
            continue;
        };
        for ((me, my_edge), (other, other_edge)) in [((t, e), (u, f)), ((u, f), (t, e))] {
            let (Some(a), Some(b), Some(c)) = (corner(me, 0), corner(me, 1), corner(me, 2)) else {
                continue;
            };
            let Some(n) = (b - a).cross(c - a).try_normalize() else {
                continue;
            };
            let Some(across) = corner(other, other_edge) else {
                continue;
            };
            let start = [a, b, c][(my_edge + 1) % 3];
            let end = [a, b, c][(my_edge + 2) % 3];
            let Some(m) = (end - start).cross(across - start).try_normalize() else {
                continue;
            };
            let m = if m.dot(n) < 0.0 { -m } else { m };
            if n.dot(m) >= cos_fold {
                continue;
            }
            let side = n.dot(across - start);
            let kind = if side < 0.0 {
                TriMeshShape::EDGE_RIDGE_FRONT
            } else {
                TriMeshShape::EDGE_RIDGE_BACK
            };
            out[me] |= kind << (2 * my_edge);
        }
    }
    out
}

/// A regular grid of height samples — the shape for terrain.
///
/// The samples sit on a lattice in the collider's local XZ plane, **centred on the local
/// origin**, and `heights` is row-major: `heights[row * cols + col]`, with `col` running along
/// X and `row` along Z. A sample's world-local position is
/// `((col - (cols-1)/2)·scale.x, height·scale.y, (row - (rows-1)/2)·scale.z)`, so `scale` is
/// (cell size in X, height multiplier, cell size in Z) and the field's footprint is
/// `(cols-1)·scale.x` by `(rows-1)·scale.z`.
///
/// Each cell — four neighbouring samples — is two triangles, which is what the narrowphase and
/// the raycast test against. That is what makes the shape genuinely concave: a valley is a set
/// of cells, not a dent in a convex hull, so a body sitting in one rests on its floor instead of
/// on a lid across the top. [`Collider::trimesh`] can express the same surface; what a
/// heightfield buys is that finding the candidate cells is arithmetic on the query's bounds
/// rather than a tree traversal, and that the data is one float per sample.
///
/// Meant for **static** bodies, like [`TriMeshShape`]: there is no meaningful inertia tensor for
/// terrain, and [`crate::gjk::Gjk::support_point`] rejects it the way it rejects a plane — a
/// concave shape has no support function, and reaching one would silently collide against the
/// hull of the terrain.
///
/// Build it with [`Collider::heightfield`], which is what keeps the four fields consistent.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(into = "HeightfieldShapeData", from = "HeightfieldShapeData")]
pub struct HeightfieldShape {
    /// Height samples, row-major, `rows * cols` of them, in units of `scale.y`.
    pub heights: std::sync::Arc<Vec<f32>>,
    /// Number of samples along Z. A field with fewer than two rows has no cells and collides
    /// with nothing.
    pub rows: u32,
    /// Number of samples along X. As with `rows`, fewer than two means no cells.
    pub cols: u32,
    /// Cell size in X, height multiplier, cell size in Z.
    ///
    /// The Y component is a multiplier rather than a size because heights are data: a field of
    /// samples in `0..=1` becomes a 30 m mountain with `scale.y = 30.0` and nothing else changes.
    pub scale: Vec3,
    /// The field's bounds in its own space, measured when the collider is built.
    ///
    /// Cached for the same reason [`TriMeshShape::local_aabb`] is: the broadphase asks for a
    /// body's AABB several times per substep, and folding over every sample to answer would make
    /// terrain the most expensive static body in the scene. Never stored in a scene file;
    /// recomputed on deserialize.
    #[serde(skip)]
    pub local_aabb: gizmo_math::Aabb,
    /// The ground's dynamic friction at each sample, row-major like `heights` — or `None`: the
    /// collider's material everywhere. Set with [`Collider::with_heightfield_friction`].
    ///
    /// A terrain is one collider and had one grip: gravel, grass and rock painted on it drove the
    /// same. This is where the surface says otherwise — read by
    /// [`Collider::dynamic_friction_at`], which a wheel asks where it touches.
    pub friction: Option<std::sync::Arc<Vec<f32>>>,
}

impl HeightfieldShape {
    /// The dynamic friction at a point of the field's own frame (`y` is not read), blended between
    /// the four samples around it; `None` where the field carries none. Outside the field it is
    /// the nearest edge's.
    #[must_use]
    pub fn friction_at(&self, local: Vec3) -> Option<f32> {
        let friction = self.friction.as_ref()?;
        if self.rows < 2 || self.cols < 2 || self.scale.x <= 0.0 || self.scale.z <= 0.0 {
            return None;
        }
        let at = |v: f32, size: f32, n: u32| {
            (v / size + (n - 1) as f32 * 0.5).clamp(0.0, (n - 1) as f32)
        };
        let (c, r) = (
            at(local.x, self.scale.x, self.cols),
            at(local.z, self.scale.z, self.rows),
        );
        let (c0, r0) = (
            (c.floor() as u32).min(self.cols - 2),
            (r.floor() as u32).min(self.rows - 2),
        );
        let (tc, tr) = (c - c0 as f32, r - r0 as f32);
        let sample = |row: u32, col: u32| {
            friction
                .get((row as usize) * (self.cols as usize) + col as usize)
                .copied()
        };
        let near = sample(r0, c0)? * (1.0 - tc) + sample(r0, c0 + 1)? * tc;
        let far = sample(r0 + 1, c0)? * (1.0 - tc) + sample(r0 + 1, c0 + 1)? * tc;
        Some(near * (1.0 - tr) + far * tr)
    }

    /// The height at one sample, already multiplied by `scale.y`. Out-of-range indices give
    /// `0.0` rather than panicking — this is read on hot paths over data that may come from a
    /// file.
    pub fn height_at(&self, row: u32, col: u32) -> f32 {
        if row >= self.rows || col >= self.cols {
            return 0.0;
        }
        self.heights
            .get((row as usize) * (self.cols as usize) + col as usize)
            .copied()
            .unwrap_or(0.0)
            * self.scale.y
    }

    /// A sample's position in the collider's local frame.
    pub fn sample_position(&self, row: u32, col: u32) -> Vec3 {
        Vec3::new(
            (col as f32 - (self.cols.max(1) - 1) as f32 * 0.5) * self.scale.x,
            self.height_at(row, col),
            (row as f32 - (self.rows.max(1) - 1) as f32 * 0.5) * self.scale.z,
        )
    }

    /// How many cells the field has in each direction: `(cols - 1, rows - 1)`, or `(0, 0)` when
    /// there are not enough samples to make one.
    pub fn cell_counts(&self) -> (u32, u32) {
        (self.cols.saturating_sub(1), self.rows.saturating_sub(1))
    }

    /// The two triangles of one cell, in the collider's local frame, wound counter-clockwise
    /// seen from +Y so that their geometric normals point up.
    ///
    /// The diagonal is fixed (`(row, col)`–`(row+1, col+1)`) rather than chosen per cell. A
    /// chosen diagonal would follow the terrain better on a saddle; a fixed one means the
    /// surface a raycast hits and the surface a contact resolves against are the same triangle
    /// pair, which matters more.
    pub fn cell_triangles(&self, row: u32, col: u32) -> [[Vec3; 3]; 2] {
        let p00 = self.sample_position(row, col);
        let p01 = self.sample_position(row, col + 1);
        let p10 = self.sample_position(row + 1, col);
        let p11 = self.sample_position(row + 1, col + 1);
        [[p00, p10, p11], [p00, p11, p01]]
    }

    /// The range of cells overlapping an XZ box in the field's own frame, clamped to what
    /// exists: `(col_start, col_end, row_start, row_end)`, ends exclusive. Empty when the box
    /// misses the field entirely.
    pub fn cell_range(&self, min: Vec3, max: Vec3) -> (u32, u32, u32, u32) {
        let (cells_x, cells_z) = self.cell_counts();
        if cells_x == 0 || cells_z == 0 || self.scale.x <= 0.0 || self.scale.z <= 0.0 {
            return (0, 0, 0, 0);
        }
        let half_x = cells_x as f32 * 0.5 * self.scale.x;
        let half_z = cells_z as f32 * 0.5 * self.scale.z;
        let to_cell = |v: f32, half: f32, size: f32| (v + half) / size;
        let c0 = to_cell(min.x, half_x, self.scale.x).floor();
        let c1 = to_cell(max.x, half_x, self.scale.x).ceil();
        let r0 = to_cell(min.z, half_z, self.scale.z).floor();
        let r1 = to_cell(max.z, half_z, self.scale.z).ceil();
        if c1 < 0.0 || r1 < 0.0 || c0 > cells_x as f32 || r0 > cells_z as f32 {
            return (0, 0, 0, 0);
        }
        (
            c0.max(0.0) as u32,
            (c1.max(0.0) as u32).min(cells_x),
            r0.max(0.0) as u32,
            (r1.max(0.0) as u32).min(cells_z),
        )
    }

    /// The field's bounds in its own space, from the sample extremes.
    fn measure_local_aabb(&self) -> gizmo_math::Aabb {
        if self.rows == 0 || self.cols == 0 {
            return gizmo_math::Aabb::new(Vec3::ZERO, Vec3::ZERO);
        }
        let (mut lo_y, mut hi_y) = (f32::INFINITY, f32::NEG_INFINITY);
        for h in self.heights.iter() {
            let y = h * self.scale.y;
            lo_y = lo_y.min(y);
            hi_y = hi_y.max(y);
        }
        if !lo_y.is_finite() || !hi_y.is_finite() {
            lo_y = 0.0;
            hi_y = 0.0;
        }
        let half_x = (self.cols.max(1) - 1) as f32 * 0.5 * self.scale.x;
        let half_z = (self.rows.max(1) - 1) as f32 * 0.5 * self.scale.z;
        gizmo_math::Aabb::new(
            Vec3::new(-half_x, lo_y, -half_z),
            Vec3::new(half_x, hi_y, half_z),
        )
    }
}

/// What a heightfield is in a scene file: the samples, the lattice size and the scale. The
/// bounds are measured again on load, the way the triangle mesh's tree is rebuilt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct HeightfieldShapeData {
    heights: Vec<f32>,
    rows: u32,
    cols: u32,
    scale: Vec3,
    /// Absent from a file written before the field could carry it, and from one that has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    friction: Option<Vec<f32>>,
}

impl From<HeightfieldShapeData> for HeightfieldShape {
    fn from(data: HeightfieldShapeData) -> Self {
        let mut shape = HeightfieldShape {
            heights: std::sync::Arc::new(data.heights),
            rows: data.rows,
            cols: data.cols,
            scale: data.scale,
            local_aabb: gizmo_math::Aabb::new(Vec3::ZERO, Vec3::ZERO),
            friction: data.friction.map(std::sync::Arc::new),
        };
        if shape.heights.len() != (shape.rows as usize) * (shape.cols as usize) {
            tracing::warn!(
                rows = shape.rows,
                cols = shape.cols,
                samples = shape.heights.len(),
                "heightfield sample count does not match its lattice; it will collide with nothing"
            );
            shape.rows = 0;
            shape.cols = 0;
            shape.heights = std::sync::Arc::new(Vec::new());
        }
        shape.local_aabb = shape.measure_local_aabb();
        shape
    }
}

impl From<HeightfieldShape> for HeightfieldShapeData {
    fn from(shape: HeightfieldShape) -> Self {
        Self {
            heights: (*shape.heights).clone(),
            rows: shape.rows,
            cols: shape.cols,
            scale: shape.scale,
            friction: shape.friction.map(|f| (*f).clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct TriMeshShapeData {
    vertices: Vec<Vec3>,
    indices: Vec<u32>,
}

impl From<TriMeshShapeData> for TriMeshShape {
    fn from(mut data: TriMeshShapeData) -> Self {
        let bvh = crate::bvh::BvhTree::build(&data.vertices, &mut data.indices).unwrap_or_else(|e| {
            // A failed build (out-of-range index / u32 overflow) previously vanished into
            // `unwrap_or_default()`, leaving an empty BVH so trimesh collision & raycasts
            // silently degrade to a naive O(n) triangle scan. Surface it.
            tracing::warn!(
                error = %e,
                vertex_count = data.vertices.len(),
                index_count = data.indices.len(),
                "TriMesh BVH build failed; falling back to an empty BVH (naive O(n) triangle scan)"
            );
            crate::bvh::BvhTree::default()
        });
        let local_aabb = local_bounds(&data.vertices);
        let ridges = mesh_ridges(&data.vertices, &data.indices);
        Self {
            vertices: std::sync::Arc::new(data.vertices),
            indices: std::sync::Arc::new(data.indices),
            bvh: std::sync::Arc::new(bvh),
            local_aabb,
            ridges: std::sync::Arc::new(ridges),
        }
    }
}

impl From<TriMeshShape> for TriMeshShapeData {
    fn from(shape: TriMeshShape) -> Self {
        Self {
            vertices: (*shape.vertices).clone(),
            indices: (*shape.indices).clone(),
        }
    }
}

/// A convex polyhedron: the hull vertices, plus the triangles that bound them.
///
/// Build it with [`Collider::convex_hull`] rather than by hand — nothing here checks that
/// the vertices are actually in convex position, and GJK/EPA will happily produce contacts
/// for a non-convex vertex set as though it were its own hull.
///
/// Serialization keeps only the vertices; the faces are recomputed by re-running
/// Quickhull on load, which is idempotent for a real hull because re-hulling a hull's own
/// vertices reproduces them.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(into = "ConvexHullShapeData", from = "ConvexHullShapeData")]
pub struct ConvexHullShape {
    /// Hull vertices in the collider's local frame, in metres, with interior points
    /// already discarded by the hull build.
    ///
    /// This is what the narrowphase actually uses: [`crate::gjk`] takes its support point
    /// by scanning every entry, so contact cost grows with the vertex count. Simplify the
    /// point cloud before building, not after.
    pub vertices: std::sync::Arc<Vec<Vec3>>,
    /// Bounding triangles as index triples into `vertices`, wound so the triangle normal
    /// points out of the hull.
    ///
    /// Used only by [`crate::raycast::Raycast`], which needs real triangles to hit;
    /// GJK/EPA ignores them. **Legitimately empty** for a hull built from fewer than four
    /// points or from a degenerate (collinear/coplanar) set — the raycast path detects
    /// that and falls back to the vertices' bounding box, which reports hits on the
    /// corners of a box the hull does not fill.
    pub faces: std::sync::Arc<Vec<[u32; 3]>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ConvexHullShapeData {
    points: Vec<Vec3>, // These are raw points, we rebuild the hull on load
}

impl From<ConvexHullShapeData> for ConvexHullShape {
    fn from(data: ConvexHullShapeData) -> Self {
        let hull = crate::quickhull::compute_convex_hull(&data.points);
        Self {
            vertices: std::sync::Arc::new(hull.vertices),
            faces: std::sync::Arc::new(hull.faces),
        }
    }
}

impl From<ConvexHullShape> for ConvexHullShapeData {
    fn from(shape: ConvexHullShape) -> Self {
        Self {
            points: (*shape.vertices).clone(),
        }
    }
}

#[cfg(feature = "ecs")]
gizmo_core::impl_component!(Collider);

// ─────────────────────────────────────────────────────────────────────────────
// Tests — AABB per shape variant, volume/extent closed forms, serde round-trips
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// A heightfield's grip is its ground's where it carries one — blended between samples, the
    /// nearest edge's outside — and its material's where it does not; other shapes have their
    /// material's everywhere. And it is in the file.
    #[test]
    fn a_heightfield_has_the_grip_of_the_ground_at_a_point() {
        // 3 × 2 samples, 10 m apart: x ∈ {-10, 0, 10}, z ∈ {-5, 5}.
        let plain = Collider::heightfield(vec![0.0; 6], 2, 3, Vec3::new(10.0, 1.0, 10.0));
        let at = Transform::new(Vec3::new(100.0, 0.0, 0.0));
        let material = plain.material.dynamic_friction;
        assert_eq!(
            plain.dynamic_friction_at(&at, Vec3::new(100.0, 0.0, 0.0)),
            material
        );

        let painted = plain
            .clone()
            .with_heightfield_friction(vec![0.2, 0.4, 0.8, 0.2, 0.4, 0.8]);
        let grip = |x: f32, z: f32| painted.dynamic_friction_at(&at, Vec3::new(100.0 + x, 3.0, z));
        assert!((grip(-10.0, -5.0) - 0.2).abs() < 1e-6);
        assert!((grip(0.0, 5.0) - 0.4).abs() < 1e-6);
        assert!((grip(5.0, 0.0) - 0.6).abs() < 1e-6, "between 0.4 and 0.8");
        assert!((grip(40.0, 0.0) - 0.8).abs() < 1e-6, "outside: the edge's");

        // A list of the wrong length is left out; another shape has its material's grip.
        let wrong = plain.clone().with_heightfield_friction(vec![0.1; 5]);
        assert_eq!(wrong.dynamic_friction_at(&at, at.position), material);
        let slab = Collider::box_collider(Vec3::ONE).with_heightfield_friction(vec![0.1]);
        assert_eq!(slab.dynamic_friction_at(&at, at.position), material);

        // Through what a file holds and back, the grip is still there; a field without one writes
        // none (a file from before the field could carry it reads the same way).
        let ColliderShape::Heightfield(field) = &painted.shape else {
            panic!("a heightfield");
        };
        let data = HeightfieldShapeData::from(field.clone());
        assert_eq!(
            data.friction.as_deref(),
            Some(&[0.2, 0.4, 0.8, 0.2, 0.4, 0.8][..])
        );
        assert_eq!(&HeightfieldShape::from(data), field);
        let ColliderShape::Heightfield(bare) = &plain.shape else {
            panic!("a heightfield");
        };
        assert_eq!(HeightfieldShapeData::from(bare.clone()).friction, None);
    }

    /// The thickness a pair is judged fast against is the shape's own, however it is turned, and
    /// never more than half its thinnest width: a box exactly, a hull of the same box at most that
    /// (here exactly, its faces being the box's), a cone at most half its base and half its height.
    #[test]
    fn half_thickness_is_the_shapes_own_and_never_more() {
        let half = Vec3::new(2.0, 0.05, 1.0);
        assert_eq!(Collider::box_collider(half).shape.half_thickness(), 0.05);
        let corners: Vec<Vec3> = (0..8)
            .map(|k| {
                Vec3::new(
                    if k & 1 == 0 { -half.x } else { half.x },
                    if k & 2 == 0 { -half.y } else { half.y },
                    if k & 4 == 0 { -half.z } else { half.z },
                )
            })
            .collect();
        let hull = Collider::convex_hull(&corners).shape.half_thickness();
        assert!(hull <= 0.05 + 1e-6 && hull > 0.049, "a box's hull: {hull}");
        let cone = Collider::cone(0.5, 1.0).shape.half_thickness();
        assert!(cone > 0.0 && cone <= 0.5 && cone <= 1.0, "a cone: {cone}");
        // Inscribed in a cone of base radius 0.5 and height 2: 0.5·2 / (0.5 + √4.25).
        assert!(
            (cone - 1.0 / (0.5 + 4.25f32.sqrt())).abs() < 1e-5,
            "a cone: {cone}"
        );
        assert_eq!(Collider::capsule(0.2, 3.0).shape.half_thickness(), 0.2);
        assert_eq!(Collider::cylinder(0.4, 0.1).shape.half_thickness(), 0.1);
        let wall = Collider::compound(vec![
            (
                crate::components::Transform::new(Vec3::ZERO),
                Collider::box_collider(Vec3::new(1.0, 1.0, 1.0)),
            ),
            (
                crate::components::Transform::new(Vec3::X * 3.0),
                Collider::box_collider(Vec3::new(1.0, 0.02, 1.0)),
            ),
        ]);
        assert_eq!(wall.shape.half_thickness(), 0.02);
    }

    /// Every shape scaled: a box and a hull exactly, a non-uniform scale included; a sphere by its
    /// largest; a capsule's radius across its axis and its height along it; a plane through the
    /// scaled point; a compound's parts placed and turned with it; one is the shape itself.
    #[test]
    fn a_scaled_shape_is_the_shape_its_scale_makes() {
        let aabb = |shape: ColliderShape| {
            let c = Collider {
                shape,
                ..Collider::sphere(1.0)
            };
            let b = c.compute_aabb(Vec3::ZERO, Quat::IDENTITY);
            (Vec3::from(b.min), Vec3::from(b.max))
        };
        let s = Vec3::new(2.0, 3.0, 0.5);
        let close = |a: Vec3, b: Vec3| (a - b).length() < 1e-4;
        let (_, max) = aabb(
            Collider::box_collider(Vec3::new(1.0, 1.0, 2.0))
                .shape
                .scaled(s),
        );
        assert!(close(max, Vec3::new(2.0, 3.0, 1.0)), "box: {max:?}");
        let (_, max) = aabb(
            Collider::convex_hull(&[
                Vec3::new(-1.0, -1.0, -1.0),
                Vec3::new(1.0, -1.0, -1.0),
                Vec3::new(0.0, 1.0, -1.0),
                Vec3::new(0.0, 0.0, 1.0),
            ])
            .shape
            .scaled(s),
        );
        assert!(close(max, Vec3::new(2.0, 3.0, 0.5)), "hull: {max:?}");
        let ColliderShape::Sphere(sp) = Collider::sphere(1.0).shape.scaled(s) else {
            panic!()
        };
        assert_eq!(sp.radius, 3.0, "a sphere by its largest");
        let ColliderShape::Capsule(c) = Collider::capsule(1.0, 2.0).shape.scaled(s) else {
            panic!()
        };
        assert_eq!(
            (c.radius, c.half_height),
            (2.0, 6.0),
            "a capsule: radius across, height along"
        );
        let ColliderShape::Plane(pl) = Collider::plane(Vec3::Y, 1.0).shape.scaled(s) else {
            panic!()
        };
        assert!(
            close(pl.normal, Vec3::Y) && (pl.distance - 3.0).abs() < 1e-5,
            "a floor plane at y = 1 goes to y = 3: {pl:?}"
        );
        // A box turned a quarter about Y in a compound: its X is the outer Z, so it takes 0.5 there.
        let turned = Transform::new(Vec3::new(1.0, 0.0, 0.0))
            .with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2));
        let compound = ColliderShape::Compound(
            vec![(
                turned,
                Box::new(Collider::box_collider(Vec3::new(1.0, 1.0, 1.0)).shape),
            )]
            .into(),
        );
        let ColliderShape::Compound(parts) = compound.scaled(s) else {
            panic!()
        };
        assert!(
            close(parts[0].0.position, Vec3::new(2.0, 0.0, 0.0)),
            "placed: {:?}",
            parts[0].0.position
        );
        let ColliderShape::Box(b) = &*parts[0].1 else {
            panic!()
        };
        assert!(
            close(b.half_extents, Vec3::new(0.5, 3.0, 2.0)),
            "turned with it: {:?}",
            b.half_extents
        );
        let plain = Collider::box_collider(Vec3::ONE).shape;
        assert_eq!(plain.scaled(Vec3::ONE), plain);
        assert_eq!(
            plain.scaled(Vec3::new(-1.0, 1.0, -1.0)),
            plain,
            "a mirror is the same shape"
        );
    }

    /// The cylinder's bound is the shape's, not the capsule's with a smaller radius. An upright
    /// cylinder reaches exactly `half_height` up and down — a capsule of the same numbers
    /// reaches `half_height + radius`, and using that formula here would inflate every wheel's
    /// broadphase box by its own radius at both ends.
    #[test]
    fn an_upright_cylinders_bound_does_not_include_a_cap() {
        let c = Collider::cylinder(0.35, 0.125);
        let aabb = c.compute_aabb(Vec3::ZERO, Quat::IDENTITY);
        assert!(
            (aabb.max.y - 0.125).abs() < 1e-6,
            "top at half_height, got {}",
            aabb.max.y
        );
        assert!((aabb.min.y + 0.125).abs() < 1e-6, "bottom at -half_height");
        assert!(
            (aabb.max.x - 0.35).abs() < 1e-6,
            "radius across, got {}",
            aabb.max.x
        );
    }

    /// Laid on its side the roles swap exactly — that is the wheel orientation, so it is the one
    /// that has to be right.
    #[test]
    fn a_cylinder_on_its_side_swaps_its_extents() {
        let c = Collider::cylinder(0.35, 0.125);
        let lying = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let aabb = c.compute_aabb(Vec3::ZERO, lying);
        // 1e-3, not 1e-6: with the axis on a world axis the radial term is a square root at
        // zero, so the quaternion's rounding shows up amplified — always outwards. See the
        // note on `compute_aabb`.
        assert!(
            (aabb.max.x - 0.125).abs() < 1e-3,
            "half_height along X, got {}",
            aabb.max.x
        );
        assert!(
            (aabb.max.y - 0.35).abs() < 1e-3,
            "radius along Y, got {}",
            aabb.max.y
        );
        assert!(
            (aabb.max.z - 0.35).abs() < 1e-3,
            "radius along Z, got {}",
            aabb.max.z
        );
        assert!(aabb.max.x >= 0.125, "and it errs outwards, never inwards");
    }

    /// The property that matters at every other angle, where there is no obvious closed form to
    /// compare against: the box must CONTAIN the shape. Checked against the same support
    /// function the narrowphase uses, over a spread of directions and orientations — a bound
    /// that is too small loses contacts, which is the failure that does not announce itself.
    #[test]
    fn a_rotated_cylinders_bound_contains_every_support_point() {
        use crate::gjk::Gjk;
        let collider = Collider::cylinder(0.4, 0.9);
        let position = Vec3::new(1.0, -2.0, 0.5);
        for (i, rotation) in [
            Quat::IDENTITY,
            Quat::from_rotation_x(0.7),
            Quat::from_rotation_z(std::f32::consts::FRAC_PI_4),
            Quat::from_euler(gizmo_math::EulerRot::XYZ, 0.3, 1.1, -0.8),
        ]
        .into_iter()
        .enumerate()
        {
            let aabb = collider.compute_aabb(position, rotation);
            for dir in [
                Vec3::X,
                -Vec3::X,
                Vec3::Y,
                -Vec3::Y,
                Vec3::Z,
                -Vec3::Z,
                Vec3::new(1.0, 1.0, 1.0).normalize(),
                Vec3::new(-1.0, 0.4, 0.7).normalize(),
                Vec3::new(0.2, -1.0, 0.3).normalize(),
            ] {
                let support = Gjk::support_point(&collider.shape, position, rotation, dir);
                assert!(
                    support.x >= aabb.min.x - 1e-4
                        && support.x <= aabb.max.x + 1e-4
                        && support.y >= aabb.min.y - 1e-4
                        && support.y <= aabb.max.y + 1e-4
                        && support.z >= aabb.min.z - 1e-4
                        && support.z <= aabb.max.z + 1e-4,
                    "orientation {i}: support {support:?} for {dir:?} is outside {:?}..{:?}",
                    aabb.min,
                    aabb.max
                );
            }
        }
    }

    /// The lattice: where samples sit, what a cell's triangles are, and which cells a box
    /// overlaps. Everything the narrowphase and the raycast do is built on these three, so an
    /// off-by-one here is an off-by-one everywhere.
    #[test]
    fn the_lattice_is_centred_and_its_cells_line_up() {
        // 3×3 samples, 2 m cells → a 4×4 m field from -2 to +2, all at height 1.
        let c = Collider::heightfield(vec![1.0; 9], 3, 3, Vec3::new(2.0, 1.0, 2.0));
        let ColliderShape::Heightfield(hf) = &c.shape else {
            panic!("expected a heightfield")
        };
        assert_eq!(hf.cell_counts(), (2, 2));
        assert_eq!(hf.sample_position(0, 0), Vec3::new(-2.0, 1.0, -2.0));
        assert_eq!(hf.sample_position(2, 2), Vec3::new(2.0, 1.0, 2.0));
        assert_eq!(hf.sample_position(1, 1), Vec3::new(0.0, 1.0, 0.0));

        // A cell is two triangles sharing the (row,col)–(row+1,col+1) diagonal, and both are
        // wound so their geometric normal points up — the surface faces the sky, or every
        // contact normal is inverted.
        for tri in hf.cell_triangles(0, 0) {
            let n = (tri[1] - tri[0]).cross(tri[2] - tri[0]);
            assert!(n.y > 0.0, "triangle {tri:?} faces down (n = {n:?})");
        }

        // A box over the middle sample touches all four cells; one in a corner touches one.
        assert_eq!(
            hf.cell_range(Vec3::new(-0.1, 0.0, -0.1), Vec3::new(0.1, 2.0, 0.1)),
            (0, 2, 0, 2)
        );
        assert_eq!(
            hf.cell_range(Vec3::new(-1.9, 0.0, -1.9), Vec3::new(-1.6, 2.0, -1.6)),
            (0, 1, 0, 1)
        );
        // And a box beside the field touches nothing, rather than clamping onto the edge cell.
        assert_eq!(
            hf.cell_range(Vec3::new(10.0, 0.0, 10.0), Vec3::new(11.0, 1.0, 11.0)),
            (0, 0, 0, 0)
        );
    }

    /// The bounds come from the data, and they are what the broadphase sees.
    #[test]
    fn a_heightfields_bounds_come_from_its_samples() {
        let heights = vec![0.0, 0.0, 0.0, 0.0, 3.0, 0.0, 0.0, 0.0, -1.0];
        let c = Collider::heightfield(heights, 3, 3, Vec3::new(1.0, 2.0, 1.0));
        let aabb = c.compute_aabb(Vec3::ZERO, Quat::IDENTITY);
        assert_eq!(aabb.min.x, -1.0, "footprint is (cols-1)·scale.x wide");
        assert_eq!(aabb.max.x, 1.0);
        assert_eq!(aabb.max.y, 6.0, "the tallest sample times scale.y");
        assert_eq!(aabb.min.y, -2.0, "and the lowest");
    }

    /// Inconsistent data is refused loudly rather than indexed into: a field whose sample count
    /// disagrees with its lattice collides with nothing, and does not panic on the way there.
    #[test]
    fn a_malformed_heightfield_collides_with_nothing() {
        let c = Collider::heightfield(vec![0.0; 5], 3, 3, Vec3::ONE);
        let ColliderShape::Heightfield(hf) = &c.shape else {
            panic!("expected a heightfield")
        };
        assert_eq!(hf.cell_counts(), (0, 0));
        assert_eq!(hf.height_at(0, 0), 0.0, "no sample is in range");
        // A 1×N lattice has no cell either — two samples across are the minimum.
        let thin = Collider::heightfield(vec![0.0, 1.0], 1, 2, Vec3::ONE);
        let ColliderShape::Heightfield(hf) = &thin.shape else {
            panic!("expected a heightfield")
        };
        assert_eq!(hf.cell_counts(), (0, 0));
    }

    /// πr²h, and specifically NOT the capsule's volume — the caps are the difference and mass
    /// is derived from this.
    #[test]
    fn a_cylinders_volume_is_the_analytic_one() {
        let c = Collider::cylinder(2.0, 1.5);
        let expected = std::f32::consts::PI * 4.0 * 3.0;
        assert!((c.volume() - expected).abs() < 1e-3, "got {}", c.volume());
        assert!(
            c.volume() < Collider::capsule(2.0, 1.5).volume(),
            "a capsule of the same numbers is the cylinder plus a sphere"
        );
        assert!((c.extents_y() - 1.5).abs() < 1e-6);
    }

    const EPS: f32 = 1e-4;

    #[test]
    fn sphere_aabb_is_rotation_invariant() {
        let c = Collider::sphere(0.5);
        let pos = Vec3::new(1.0, 2.0, 3.0);
        let a0 = c.compute_aabb(pos, Quat::IDENTITY);
        let a1 = c.compute_aabb(pos, Quat::from_rotation_x(1.3) * Quat::from_rotation_y(0.7));
        // A sphere's AABB cannot depend on orientation.
        assert!((Vec3::from(a0.min) - Vec3::from(a1.min)).length() < EPS);
        assert!((Vec3::from(a0.max) - Vec3::from(a1.max)).length() < EPS);
        assert!((Vec3::from(a0.min) - Vec3::new(0.5, 1.5, 2.5)).length() < EPS);
        assert!((Vec3::from(a0.max) - Vec3::new(1.5, 2.5, 3.5)).length() < EPS);
    }

    #[test]
    fn box_aabb_grows_under_45deg_rotation() {
        let c = Collider::box_collider(Vec3::splat(1.0));
        let rot = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
        let a = c.compute_aabb(Vec3::ZERO, rot);
        let he = Vec3::from(a.half_extents());
        // 45° about Z: the X/Y half-extents grow to √2; Z is unaffected.
        assert!(
            (he.x - std::f32::consts::SQRT_2).abs() < 1e-3,
            "x he {}",
            he.x
        );
        assert!(
            (he.y - std::f32::consts::SQRT_2).abs() < 1e-3,
            "y he {}",
            he.y
        );
        assert!((he.z - 1.0).abs() < 1e-3, "z he {}", he.z);
        // Still centred on the origin (symmetric corners).
        assert!(Vec3::from(a.center()).length() < EPS);
    }

    #[test]
    fn box_aabb_identity_equals_half_extents() {
        let c = Collider::box_collider(Vec3::new(1.0, 2.0, 3.0));
        let a = c.compute_aabb(Vec3::ZERO, Quat::IDENTITY);
        assert!((Vec3::from(a.min) - Vec3::new(-1.0, -2.0, -3.0)).length() < EPS);
        assert!((Vec3::from(a.max) - Vec3::new(1.0, 2.0, 3.0)).length() < EPS);
    }

    #[test]
    fn capsule_aabb_tracks_axis_rotation() {
        let c = Collider::capsule(0.5, 2.0);
        // Upright: half-height along Y, plus the radius on every axis.
        let up = Vec3::from(c.compute_aabb(Vec3::ZERO, Quat::IDENTITY).half_extents());
        assert!((up - Vec3::new(0.5, 2.5, 0.5)).length() < 1e-3, "{up:?}");
        // Rotated 90° about Z → the capsule axis now lies along X.
        let side = Vec3::from(
            c.compute_aabb(
                Vec3::ZERO,
                Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            )
            .half_extents(),
        );
        assert!(
            (side - Vec3::new(2.5, 0.5, 0.5)).length() < 1e-3,
            "{side:?}"
        );
    }

    #[test]
    fn plane_aabb_is_effectively_unbounded() {
        let c = Collider::plane(Vec3::Y, 0.0);
        let a = c.compute_aabb(Vec3::new(3.0, 0.0, 0.0), Quat::IDENTITY);
        assert!(Vec3::from(a.min).x <= 3.0 - 10000.0);
        assert!(Vec3::from(a.max).x >= 3.0 + 10000.0);
    }

    #[test]
    fn compound_offset_box_aabb_centres_on_offset() {
        let c = Collider::offset_box(Vec3::new(5.0, 0.0, 0.0), Vec3::splat(1.0));
        // No parent rotation: the sub-box sits at its local offset.
        let a = c.compute_aabb(Vec3::ZERO, Quat::IDENTITY);
        assert!((Vec3::from(a.center()) - Vec3::new(5.0, 0.0, 0.0)).length() < 1e-3);
        assert!((Vec3::from(a.half_extents()) - Vec3::splat(1.0)).length() < 1e-3);

        // A 90° parent rotation about Z carries the offset from +X to +Y.
        let ar = c.compute_aabb(
            Vec3::ZERO,
            Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
        );
        assert!(
            (Vec3::from(ar.center()) - Vec3::new(0.0, 5.0, 0.0)).length() < 1e-3,
            "offset must rotate with the compound, got {:?}",
            Vec3::from(ar.center())
        );
    }

    #[test]
    fn volume_matches_closed_forms() {
        use std::f32::consts::PI;
        assert!((Collider::sphere(1.0).volume() - (4.0 / 3.0) * PI).abs() < 1e-4);
        // Box: 8 · hx · hy · hz.
        assert!((Collider::box_collider(Vec3::new(1.0, 2.0, 3.0)).volume() - 48.0).abs() < 1e-4);
        // Capsule: cylinder (πr²·2h) + full sphere (4/3 πr³).
        let cap = Collider::capsule(1.0, 2.0).volume();
        let expected = PI * 1.0 * 4.0 + (4.0 / 3.0) * PI;
        assert!((cap - expected).abs() < 1e-3, "cap {cap}");
        // Plane returns a finite sentinel (not INF) so inertia math stays defined.
        assert_eq!(Collider::plane(Vec3::Y, 0.0).volume(), f32::MAX);
    }

    /// A hull's volume is its own, from its faces, and a compound's its parts': until 2026-11-23
    /// both were half the local AABB, so the cube's hull below read 4 and the tetrahedron 0.0833.
    #[test]
    fn a_hulls_and_a_compounds_volume_is_their_own() {
        let corners: Vec<Vec3> = [-1.0f32, 1.0]
            .iter()
            .flat_map(|&x| {
                [-1.0f32, 1.0]
                    .iter()
                    .flat_map(move |&y| [-1.0f32, 1.0].iter().map(move |&z| Vec3::new(x, y, z)))
            })
            .collect();
        let cube = Collider::convex_hull(&corners).volume();
        assert!((cube - 8.0).abs() < 1e-4, "a cube's hull: {cube}");
        let tetra = Collider::convex_hull(&[Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z]).volume();
        assert!(
            (tetra - 1.0 / 6.0).abs() < 1e-5,
            "a corner tetrahedron's hull: {tetra}"
        );
        let flat = Collider::convex_hull(&[Vec3::ZERO, Vec3::X, Vec3::Z, Vec3::new(1.0, 0.0, 1.0)])
            .volume();
        assert_eq!(flat, 0.0, "a flat hull has none");
        let two = Collider::compound(vec![
            (
                Transform::new(Vec3::new(-3.0, 0.0, 0.0)),
                Collider::box_collider(Vec3::ONE),
            ),
            (
                Transform::new(Vec3::new(3.0, 0.0, 0.0)),
                Collider::box_collider(Vec3::ONE),
            ),
        ])
        .volume();
        assert!((two - 16.0).abs() < 1e-4, "two 8 m³ boxes, apart: {two}");
    }

    #[test]
    fn extents_y_per_shape() {
        assert!((Collider::sphere(0.75).extents_y() - 0.75).abs() < EPS);
        assert!((Collider::box_collider(Vec3::new(1.0, 2.0, 3.0)).extents_y() - 2.0).abs() < EPS);
        // Capsule half-height + radius.
        assert!((Collider::capsule(0.5, 2.0).extents_y() - 2.5).abs() < EPS);
        assert_eq!(Collider::plane(Vec3::Y, 0.0).extents_y(), 0.0);
    }

    #[test]
    fn collider_material_shortcuts_clamp() {
        // with_restitution clamps to [0,1]; with_friction clamps to >= 0 and mirrors
        // static == dynamic.
        let c = Collider::sphere(1.0)
            .with_restitution(1.5)
            .with_friction(-2.0);
        assert_eq!(c.material.restitution, 1.0);
        assert_eq!(c.material.static_friction, 0.0);
        assert_eq!(c.material.dynamic_friction, 0.0);
        let c2 = Collider::sphere(1.0).with_restitution(-0.5);
        assert_eq!(c2.material.restitution, 0.0);
    }

    /// `Collider::trimesh` builds a usable tree, and keeps the indices the tree was built
    /// against — the build reorders them, so handing back the caller's original would address the
    /// wrong triangles.
    #[test]
    fn a_trimesh_collider_keeps_the_indices_its_tree_was_built_on() {
        // Two quads far apart, so the builder actually splits and reorders.
        let mut v = Vec::new();
        let mut i = Vec::new();
        for cx in [0.0f32, 50.0] {
            let b = v.len() as u32;
            v.extend([
                Vec3::new(cx - 1.0, 0.0, -1.0),
                Vec3::new(cx + 1.0, 0.0, -1.0),
                Vec3::new(cx + 1.0, 0.0, 1.0),
                Vec3::new(cx - 1.0, 0.0, 1.0),
            ]);
            i.extend([b, b + 1, b + 2, b, b + 2, b + 3]);
        }
        let c = Collider::trimesh(v.clone(), i.clone());
        let ColliderShape::TriMesh(tm) = &c.shape else {
            panic!("not a trimesh")
        };
        assert!(!tm.bvh.nodes.is_empty(), "the tree was built");
        assert_eq!(tm.vertices.len(), v.len());
        assert_eq!(tm.indices.len(), i.len());
        // Every triangle the tree addresses resolves through the indices it kept.
        let mut tris = Vec::new();
        tm.bvh.query_aabb(
            gizmo_math::Aabb::new(Vec3::splat(-100.0), Vec3::splat(100.0)),
            &mut tris,
        );
        assert_eq!(tris.len(), 4, "all four triangles are reachable");
        for t in tris {
            for k in 0..3 {
                let idx = tm.indices[t as usize * 3 + k] as usize;
                assert!(idx < tm.vertices.len(), "index {idx} is past the vertices");
            }
        }
    }

    /// A mesh the BVH cannot be built for collides with nothing, and does not panic.
    #[test]
    fn a_broken_trimesh_degrades_to_an_empty_tree() {
        let v = vec![Vec3::ZERO, Vec3::X, Vec3::Y];
        let c = Collider::trimesh(v, vec![0, 1, 9]); // 9 is past the end
        let ColliderShape::TriMesh(tm) = &c.shape else {
            panic!("not a trimesh")
        };
        assert!(
            tm.bvh.nodes.is_empty(),
            "a failed build leaves an empty tree, not a bad one"
        );
    }

    #[test]
    fn trimesh_serde_roundtrip_rebuilds_bvh() {
        // A single triangle. TriMeshShape uses `#[serde(into/from = TriMeshShapeData)]`
        // with the BVH marked `#[serde(skip)]`, so deserialization must rebuild it.
        let data = TriMeshShapeData {
            vertices: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            indices: vec![0, 1, 2],
        };
        let shape = TriMeshShape::from(data);
        assert_eq!(*shape.vertices, vec![Vec3::ZERO, Vec3::X, Vec3::Y]);
        assert_eq!(*shape.indices, vec![0, 1, 2]);
        assert!(
            !shape.bvh.nodes.is_empty(),
            "BVH is #[serde(skip)] and must be rebuilt on load"
        );

        // Back to the serialized form: geometry is preserved exactly.
        let back = TriMeshShapeData::from(shape);
        assert_eq!(back.vertices, vec![Vec3::ZERO, Vec3::X, Vec3::Y]);
        assert_eq!(back.indices, vec![0, 1, 2]);
    }

    #[test]
    fn convexhull_serde_roundtrip_is_idempotent() {
        // The serialized form keeps only raw points and rebuilds the hull on load.
        // Rebuilding a hull from its OWN vertices must reproduce the same vertex set.
        let corners: Vec<Vec3> = (0..8)
            .map(|i| {
                Vec3::new(
                    if i & 1 == 0 { -1.0 } else { 1.0 },
                    if i & 2 == 0 { -1.0 } else { 1.0 },
                    if i & 4 == 0 { -1.0 } else { 1.0 },
                )
            })
            .collect();
        let hull = crate::quickhull::compute_convex_hull(&corners);
        let shape = ConvexHullShape {
            vertices: std::sync::Arc::new(hull.vertices),
            faces: std::sync::Arc::new(hull.faces),
        };
        assert_eq!(shape.vertices.len(), 8);

        let data = ConvexHullShapeData::from(shape.clone());
        let rebuilt = ConvexHullShape::from(data);
        assert_eq!(
            rebuilt.vertices.len(),
            shape.vertices.len(),
            "rebuilding a hull from its own vertices must be idempotent"
        );
    }

    #[test]
    fn from_shape_uses_defaults() {
        // `from_shape` is the canonical bare-shape constructor for the #[non_exhaustive]
        // struct: default material + layer, not a trigger.
        let c = Collider::from_shape(ColliderShape::Sphere(SphereShape { radius: 2.0 }));
        assert!(!c.is_trigger);
        assert_eq!(c.material, PhysicsMaterial::default());
        assert_eq!(c.collision_layer, CollisionLayer::default());
    }
}

#[cfg(test)]
mod trimesh_aabb_tests {
    use super::*;
    use gizmo_math::Quat;

    /// A tetrahedron with distinct extents on every axis, so a swapped axis cannot pass.
    fn tetra() -> (Vec<Vec3>, Vec<u32>) {
        let v = vec![
            Vec3::new(-1.0, -2.0, -3.0),
            Vec3::new(4.0, -2.0, -3.0),
            Vec3::new(-1.0, 5.0, -3.0),
            Vec3::new(-1.0, -2.0, 6.0),
        ];
        (v, vec![0, 1, 2, 0, 1, 3, 0, 2, 3, 1, 2, 3])
    }

    #[test]
    fn an_unrotated_trimesh_reports_its_own_bounds() {
        let (v, i) = tetra();
        let c = Collider::trimesh(v, i);
        let aabb = c.compute_aabb(Vec3::ZERO, Quat::IDENTITY);
        assert_eq!(aabb.min, Vec3::new(-1.0, -2.0, -3.0).into());
        assert_eq!(aabb.max, Vec3::new(4.0, 5.0, 6.0).into());
    }

    #[test]
    fn translation_moves_the_box_and_nothing_else() {
        let (v, i) = tetra();
        let c = Collider::trimesh(v, i);
        let at = Vec3::new(100.0, -50.0, 7.5);
        let aabb = c.compute_aabb(at, Quat::IDENTITY);
        assert_eq!(aabb.min, (Vec3::new(-1.0, -2.0, -3.0) + at).into());
        assert_eq!(aabb.max, (Vec3::new(4.0, 5.0, 6.0) + at).into());
    }

    /// The contract the cached box has to keep: a broadphase bound may be conservative, but it may
    /// never miss a vertex. Folding the corners of a box is a superset of folding the vertices;
    /// this is what says the superset is a real one and not a shifted box.
    #[test]
    fn a_rotated_box_still_contains_every_vertex() {
        let (v, i) = tetra();
        let c = Collider::trimesh(v.clone(), i);
        for (axis, angle) in [
            (Vec3::Y, 0.7_f32),
            (Vec3::X, -1.2),
            (Vec3::new(1.0, 1.0, 1.0).normalize(), 2.4),
        ] {
            let q = Quat::from_axis_angle(axis, angle);
            let at = Vec3::new(3.0, -4.0, 5.0);
            let aabb = c.compute_aabb(at, q);
            for p in &v {
                let w = at + q * *p;
                assert!(
                    w.x >= aabb.min.x - 1e-4
                        && w.y >= aabb.min.y - 1e-4
                        && w.z >= aabb.min.z - 1e-4
                        && w.x <= aabb.max.x + 1e-4
                        && w.y <= aabb.max.y + 1e-4
                        && w.z <= aabb.max.z + 1e-4,
                    "{w:?} escaped {aabb:?} under {axis:?}/{angle}"
                );
            }
        }
    }

    /// An empty mesh must not produce the inverted box a bare fold leaves, which overlaps nothing.
    #[test]
    fn an_empty_trimesh_is_degenerate_rather_than_inverted() {
        let c = Collider::trimesh(Vec::new(), Vec::new());
        let aabb = c.compute_aabb(Vec3::new(1.0, 2.0, 3.0), Quat::IDENTITY);
        assert!(aabb.min.x <= aabb.max.x && aabb.min.y <= aabb.max.y && aabb.min.z <= aabb.max.z);
    }

    /// The cached box is measured once, so a mesh with a great many vertices costs the same as a
    /// small one. Asserted as a ratio rather than an absolute time: the point is that it stopped
    /// scaling, not how fast the machine is.
    #[test]
    fn the_cost_no_longer_scales_with_the_mesh() {
        let build = |n: u32| {
            let v: Vec<Vec3> = (0..n)
                .map(|k| Vec3::new(k as f32, (k % 7) as f32, (k % 13) as f32))
                .collect();
            let i: Vec<u32> = (0..n.saturating_sub(2))
                .flat_map(|k| [k, k + 1, k + 2])
                .collect();
            Collider::trimesh(v, i)
        };
        let small = build(64);
        let large = build(200_000);
        let q = Quat::from_axis_angle(Vec3::Y, 0.3);

        let time = |c: &Collider| {
            let t = std::time::Instant::now();
            for _ in 0..2_000 {
                std::hint::black_box(c.compute_aabb(Vec3::ZERO, q));
            }
            t.elapsed()
        };
        let (a, b) = (time(&small), time(&large));
        // Generous, because this runs on whatever CI has: before the cache the large mesh was
        // three thousand times the work, so anything under 10x is the difference being measured.
        assert!(
            b.as_nanos() < a.as_nanos().max(1) * 10,
            "200k vertices cost {b:?} against {a:?} for 64 — the AABB is being recomputed"
        );
    }
}
