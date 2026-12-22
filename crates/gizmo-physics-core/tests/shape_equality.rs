//! Shapes that hold shared data — a mesh, a hull, a height field — are equal to their clones
//! without being read, and still compared in full when they are not the same allocation.

use gizmo_math::Vec3;
use gizmo_physics_core::Collider;

fn quad(lift: f32) -> (Vec<Vec3>, Vec<u32>) {
    (
        vec![
            Vec3::new(0.0, lift, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, 1.0),
        ],
        vec![0, 1, 2, 0, 2, 3],
    )
}

#[test]
fn a_shape_equals_its_clone_and_a_twin_built_apart_and_not_another() {
    let (v, i) = quad(0.0);
    let mesh = Collider::trimesh(v.clone(), i.clone());
    assert_eq!(mesh, mesh.clone(), "a clone shares the data");
    assert_eq!(
        mesh,
        Collider::trimesh(v, i),
        "a twin has its own, the same"
    );
    let (v, i) = quad(0.25);
    assert_ne!(mesh, Collider::trimesh(v, i), "one vertex differs");

    let points = [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z];
    let hull = Collider::convex_hull(&points);
    assert_eq!(hull, hull.clone());
    assert_eq!(hull, Collider::convex_hull(&points));
    assert_ne!(
        hull,
        Collider::convex_hull(&[Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z * 2.0])
    );

    let field = Collider::heightfield(vec![0.0, 0.0, 0.0, 1.0], 2, 2, Vec3::ONE);
    assert_eq!(field, field.clone());
    assert_eq!(
        field,
        Collider::heightfield(vec![0.0, 0.0, 0.0, 1.0], 2, 2, Vec3::ONE)
    );
    assert_ne!(
        field,
        Collider::heightfield(vec![0.0, 0.0, 0.0, 2.0], 2, 2, Vec3::ONE)
    );
    // The same heights, and a friction the other lacks: not the same field.
    assert_ne!(
        field,
        field.clone().with_heightfield_friction(vec![0.5; 4]),
        "the friction is part of the field"
    );
}
