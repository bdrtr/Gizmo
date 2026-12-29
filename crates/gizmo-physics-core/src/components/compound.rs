//! [`CompoundShape`]: the parts of a compound collider, and the tree that finds the few of them a query
//! is near.

use super::collider::ColliderShape;
use super::Transform;
use crate::raycast::{Ray, Raycast};
use gizmo_math::{Aabb, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// One part of a compound: where it is in the collider's own space, and its shape.
pub type CompoundPart = (Transform, Box<ColliderShape>);

/// The parts of a [`ColliderShape::Compound`]. Made from a list of them (`parts.into()`, or `collect`),
/// read as a slice, and not changed afterwards: a tree over their bounds goes with them. Cloning shares
/// both; a scene file holds the list alone.
///
/// Every ray, sweep and contact used to look at every part. A floor of 490 boxes as one collider cost
/// each character that walked on it 0.07 ms a step, wherever on it that character was.
#[derive(Clone, Serialize, Deserialize)]
#[serde(into = "Vec<CompoundPart>", from = "Vec<CompoundPart>")]
pub struct CompoundShape(Arc<Inner>);

struct Inner {
    parts: Vec<CompoundPart>,
    /// Bounds in the collider's space, root first; empty for a compound of few parts, which are all
    /// looked at.
    nodes: Vec<Node>,
    /// The parts' numbers, each leaf's side by side.
    order: Vec<u32>,
    /// Parts looked at whatever is asked: a plane, whose bounds are not where it ends, and any whose
    /// bounds are not a box.
    everywhere: Vec<u32>,
}

struct Node {
    bounds: Aabb,
    /// A leaf's run in `order`; for a node with children, `count` is 0 and they are at `first` and
    /// `first + 1`.
    first: u32,
    count: u32,
}

/// Up to so many parts are looked at one by one.
const FEW: usize = 8;
const LEAF: usize = 4;

/// How far off a part may be and still have something to say to a contact: twice what a contact may be
/// apart by, and what a compound far from the origin is rounded by.
const REACH: f32 = 0.02;

impl CompoundShape {
    /// The parts whose bounds a ray meets, in the order they were given: all that can be hit, and some
    /// that are not. `at` and `turn` place the compound.
    pub(crate) fn along(&self, ray: &Ray, at: Vec3, turn: Quat) -> Candidates<'_> {
        if self.0.nodes.is_empty() {
            return self.all();
        }
        let back = turn.conjugate();
        let own = Ray {
            origin: back * (ray.origin - at),
            direction: back * ray.direction,
        };
        self.found(|bounds| Raycast::ray_aabb(&own, &bounds.expand(REACH)).is_some())
    }

    /// The parts near `shape`, which is at `at_other` and moves by `way` as the compound sees it, in the
    /// order they were given.
    pub(crate) fn near(
        &self,
        at: Vec3,
        turn: Quat,
        shape: &ColliderShape,
        at_other: Vec3,
        turn_other: Quat,
        way: Vec3,
    ) -> Candidates<'_> {
        if self.0.nodes.is_empty() || matches!(shape, ColliderShape::Plane(_)) {
            return self.all();
        }
        let back = turn.conjugate();
        let start = shape.bounds(back * (at_other - at), back * turn_other);
        let way = gizmo_math::Vec3A::from(back * way);
        let swept = start
            .merge(Aabb::new(start.min + way, start.max + way))
            .expand(REACH);
        if !is_box(swept) {
            return self.all();
        }
        self.found(|bounds| bounds.intersects(swept))
    }

    /// The compound's bounds in its own space, kept for one of many parts.
    pub(crate) fn kept_bounds(&self) -> Option<Aabb> {
        (self.0.everywhere.is_empty())
            .then(|| self.0.nodes.first().map(|n| n.bounds))
            .flatten()
    }

    fn all(&self) -> Candidates<'_> {
        Candidates {
            parts: &self.0.parts,
            found: None,
            next: 0,
        }
    }

    fn found(&self, meets: impl Fn(Aabb) -> bool) -> Candidates<'_> {
        let mut found = self.0.everywhere.clone();
        let mut open = vec![0u32];
        while let Some(i) = open.pop() {
            let node = &self.0.nodes[i as usize];
            if !meets(node.bounds) {
                continue;
            }
            if node.count == 0 {
                open.extend([node.first, node.first + 1]);
            } else {
                let run = node.first as usize..(node.first + node.count) as usize;
                found.extend_from_slice(&self.0.order[run]);
            }
        }
        // (As they were given: of two parts that say the same, the first is the one heard.)
        found.sort_unstable();
        Candidates {
            parts: &self.0.parts,
            found: Some(found),
            next: 0,
        }
    }
}

fn is_box(b: Aabb) -> bool {
    b.min.is_finite() && b.max.is_finite() && b.min.cmple(b.max).all()
}

/// The parts of a compound a query has to look at.
pub(crate) struct Candidates<'a> {
    parts: &'a [CompoundPart],
    /// Their numbers, or `None` for all.
    found: Option<Vec<u32>>,
    next: usize,
}

impl<'a> Iterator for Candidates<'a> {
    type Item = &'a CompoundPart;

    fn next(&mut self) -> Option<Self::Item> {
        let i = match &self.found {
            Some(found) => *found.get(self.next)? as usize,
            None => self.next,
        };
        self.next += 1;
        self.parts.get(i)
    }
}

impl From<Vec<CompoundPart>> for CompoundShape {
    fn from(parts: Vec<CompoundPart>) -> Self {
        let mut inner = Inner {
            parts,
            nodes: Vec::new(),
            order: Vec::new(),
            everywhere: Vec::new(),
        };
        if inner.parts.len() > FEW {
            let bounds: Vec<Aabb> = (inner.parts.iter())
                .map(|(at, shape)| shape.bounds(at.position, at.rotation))
                .collect();
            for (i, (_, shape)) in inner.parts.iter().enumerate() {
                if is_box(bounds[i]) && !holds_a_plane(shape) {
                    inner.order.push(i as u32);
                } else {
                    inner.everywhere.push(i as u32);
                }
            }
            if !inner.order.is_empty() {
                inner.nodes.push(Node {
                    bounds: Aabb::empty(),
                    first: 0,
                    count: inner.order.len() as u32,
                });
                split(&mut inner.nodes, 0, &mut inner.order, &bounds);
            }
        }
        Self(Arc::new(inner))
    }
}

fn holds_a_plane(shape: &ColliderShape) -> bool {
    match shape {
        ColliderShape::Plane(_) => true,
        ColliderShape::Compound(parts) => parts.iter().any(|(_, s)| holds_a_plane(s)),
        _ => false,
    }
}

/// Measures node `at`, and halves it at the middle part along the axis its parts are spread over most.
fn split(nodes: &mut Vec<Node>, at: usize, order: &mut [u32], bounds: &[Aabb]) {
    let (first, count) = (nodes[at].first as usize, nodes[at].count as usize);
    let run = &mut order[first..first + count];
    nodes[at].bounds = run
        .iter()
        .fold(Aabb::empty(), |all, &i| all.merge(bounds[i as usize]));
    if count <= LEAF {
        return;
    }
    let centre = |i: u32| Vec3::from(bounds[i as usize].center());
    let (lo, hi) = run.iter().fold(
        (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
        |(lo, hi), &i| (lo.min(centre(i)), hi.max(centre(i))),
    );
    let spread = hi - lo;
    let axis = if spread.x >= spread.y && spread.x >= spread.z {
        Vec3::X
    } else if spread.y >= spread.z {
        Vec3::Y
    } else {
        Vec3::Z
    };
    // (The number settles a tie: the same parts make the same tree everywhere.)
    run.sort_unstable_by(|&a, &b| {
        (centre(a).dot(axis).total_cmp(&centre(b).dot(axis))).then(a.cmp(&b))
    });
    let half = count / 2;
    let child = nodes.len();
    for (first, count) in [(first, half), (first + half, count - half)] {
        nodes.push(Node {
            bounds: Aabb::empty(),
            first: first as u32,
            count: count as u32,
        });
    }
    nodes[at].first = child as u32;
    nodes[at].count = 0;
    split(nodes, child, order, bounds);
    split(nodes, child + 1, order, bounds);
}

impl From<CompoundShape> for Vec<CompoundPart> {
    fn from(shape: CompoundShape) -> Self {
        match Arc::try_unwrap(shape.0) {
            Ok(inner) => inner.parts,
            Err(shared) => shared.parts.clone(),
        }
    }
}

impl FromIterator<CompoundPart> for CompoundShape {
    fn from_iter<I: IntoIterator<Item = CompoundPart>>(parts: I) -> Self {
        parts.into_iter().collect::<Vec<_>>().into()
    }
}

impl std::ops::Deref for CompoundShape {
    type Target = [CompoundPart];

    fn deref(&self) -> &Self::Target {
        &self.0.parts
    }
}

impl<'a> IntoIterator for &'a CompoundShape {
    type Item = &'a CompoundPart;
    type IntoIter = std::slice::Iter<'a, CompoundPart>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.parts.iter()
    }
}

impl PartialEq for CompoundShape {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.parts == other.0.parts
    }
}

impl std::fmt::Debug for CompoundShape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.parts.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::{BoxShape, Collider, PlaneShape};
    use crate::{Gjk, NarrowPhase};

    /// Numbers that look like chance and are the same every time.
    struct Dice(u32);
    impl Dice {
        fn roll(&mut self, lo: f32, hi: f32) -> f32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            lo + (hi - lo) * ((self.0 >> 8) as f32 / (1 << 24) as f32)
        }
        fn point(&mut self, r: f32) -> Vec3 {
            Vec3::new(self.roll(-r, r), self.roll(-r, r), self.roll(-r, r))
        }
        fn turn(&mut self) -> Quat {
            Quat::from_axis_angle(
                (self.point(1.0) + Vec3::Y * 1.5).normalize(),
                self.roll(-3.0, 3.0),
            )
        }
    }

    /// Two hundred parts of every kind scattered over a room, one of them a plane.
    fn room(dice: &mut Dice) -> CompoundShape {
        (0..200)
            .map(|i| {
                let shape = match i % 4 {
                    _ if i == 77 => ColliderShape::Plane(PlaneShape {
                        normal: Vec3::Y,
                        distance: -9.0,
                    }),
                    0 => Collider::sphere(dice.roll(0.1, 0.8)).shape,
                    1 => Collider::capsule(dice.roll(0.1, 0.4), dice.roll(0.1, 0.8)).shape,
                    _ => ColliderShape::Box(BoxShape {
                        half_extents: Vec3::splat(0.9) + dice.point(0.8),
                    }),
                };
                let at = Transform::new(dice.point(8.0)).with_rotation(dice.turn());
                (at, Box::new(shape))
            })
            .collect()
    }

    /// The same parts, with no tree: every one is looked at.
    fn every_part(shape: &CompoundShape) -> CompoundShape {
        CompoundShape(Arc::new(Inner {
            parts: shape.to_vec(),
            nodes: Vec::new(),
            order: Vec::new(),
            everywhere: Vec::new(),
        }))
    }

    /// **The tree changes what is looked at and nothing that is found**: rays, contacts and sweeps
    /// against it, bit for bit those against every part.
    #[test]
    fn a_tree_finds_what_every_part_finds() {
        let mut dice = Dice(7);
        let tree = room(&mut dice);
        let (all, few) = (
            ColliderShape::Compound(every_part(&tree)),
            ColliderShape::Compound(tree.clone()),
        );
        let (mut hits, mut touches, mut meetings, mut looked) = (0, 0, 0, 0);
        for i in 0..600 {
            let at = Transform::new(dice.point(300.0)).with_rotation(dice.turn());
            let from = at.position + dice.point(12.0);
            let ray = Ray {
                origin: from,
                direction: dice.point(1.0).normalize(),
            };
            let hit = Raycast::ray_shape(&ray, &few, &at);
            assert_eq!(hit, Raycast::ray_shape(&ray, &all, &at), "ray {i}");
            hits += usize::from(hit.is_some());

            let body = if i % 2 == 0 {
                Collider::capsule(0.3, 0.6).shape
            } else {
                Collider::box_collider(Vec3::new(0.3, 0.5, 0.2)).shape
            };
            let (stands, turned) = (at.position + dice.point(9.0), dice.turn());
            looked += tree
                .near(at.position, at.rotation, &body, stands, turned, Vec3::ZERO)
                .count();
            let points = |room: &ColliderShape, first: bool| -> Vec<[f32; 7]> {
                let (a, b) = ((room, at.position, at.rotation), (&body, stands, turned));
                let (a, b) = if first { (a, b) } else { (b, a) };
                NarrowPhase::test_collision_manifold(a.0, a.1, a.2, b.0, b.1, b.2)
                    .iter()
                    .map(|c| {
                        let (p, n) = (c.point, c.normal);
                        [p.x, p.y, p.z, n.x, n.y, n.z, c.penetration]
                    })
                    .collect()
            };
            for first in [true, false] {
                let found = points(&few, first);
                assert_eq!(found, points(&all, first), "contact {i}");
                touches += usize::from(!found.is_empty());
            }
            let way = dice.point(4.0);
            let meeting = |room: &ColliderShape| {
                Gjk::speculative_meeting(
                    &body,
                    stands,
                    turned,
                    way,
                    1.0,
                    room,
                    at.position,
                    at.rotation,
                    Vec3::ZERO,
                    0.0,
                    1.0,
                )
                .map(|(c, gap)| (c.point, c.normal, c.penetration, gap))
            };
            let met = meeting(&few);
            assert_eq!(met, meeting(&all), "sweep {i}");
            meetings += usize::from(met.is_some());
        }
        assert!(
            hits > 100 && touches > 100 && meetings > 100,
            "nothing was asked: {hits} {touches} {meetings}"
        );
        assert!(
            looked < 600 * 20,
            "{} of 200 parts looked at a time",
            looked / 600
        );
    }
}
