//! The procedural mesh builders (the Tier 3 round-2 split of the god file).
//! Every builder is an inherent method on `AssetManager`; the `impl` blocks are kept per category
//! in the submodules.

mod cuboid;
/// Extrusion and sweeping: one machine, and the 2-D outlines it eats.
pub mod extrude;
mod flat;
pub mod ribbon;
mod round;
mod terrain;

#[cfg(test)]
mod winding_tests {
    //! A procedural mesh's triangle winding and its declared surface normals must AGREE: the
    //! geometric (right-hand) normal must point the same way as the declared outward normal
    //! (dot > 0). Otherwise, in a Ccw + back-cull pipeline (see pipeline.rs:579-580,
    //! deferred.rs:336-337), the faces count as back faces and are culled → the shape renders
    //! inside-out or invisible. (That is the bug this test caught.)
    //!
    //! It works on the pure `*_data` functions — no GPU device needed.

    use crate::asset::AssetManager;
    use crate::gpu_types::Vertex;
    use gizmo_math::Vec3;

    /// Checks the winding and normal validity of a non-indexed triangle list.
    fn assert_outward(name: &str, verts: &[Vertex]) {
        assert!(
            !verts.is_empty() && verts.len().is_multiple_of(3),
            "{name}: vertex sayısı pozitif ve 3'ün katı olmalı, {}",
            verts.len()
        );
        let mut checked = 0usize;
        for tri in verts.as_chunks::<3>().0 {
            for v in tri {
                let n = Vec3::from(v.normal);
                assert!(
                    n.is_finite() && (n.length() - 1.0).abs() < 1e-3,
                    "{name}: normal birim/sonlu değil: {:?}",
                    v.normal
                );
            }
            let p0 = Vec3::from(tri[0].position);
            let p1 = Vec3::from(tri[1].position);
            let p2 = Vec3::from(tri[2].position);
            let geo = (p1 - p0).cross(p2 - p0);
            // Dejenere üçgenleri (ör. kapsül yarıküre kutupları) atla.
            if geo.length() < 1e-9 {
                continue;
            }
            let n_avg =
                Vec3::from(tri[0].normal) + Vec3::from(tri[1].normal) + Vec3::from(tri[2].normal);
            let d = geo.normalize().dot(n_avg.normalize());
            assert!(
                d > 0.0,
                "{name}: üçgen sarımı declared normal'in TERSİNE (geo·n={d} ≤ 0) → \
                 Ccw+Back-cull'da içi-dışına culllanır. p0={p0:?} p1={p1:?} p2={p2:?}"
            );
            checked += 1;
        }
        assert!(checked > 0, "{name}: dejenere olmayan üçgen yok");
    }

    #[test]
    fn plane_winding_faces_up() {
        assert_outward("plane", &AssetManager::plane_data(2.0));
    }

    /// The subdivided plane has to face the same way as the four-vertex one at every cell —
    /// a grid built with one triangle wound the other way loses half its surface to the cull,
    /// and a displaced ocean is exactly where that would read as "the waves have holes".
    #[test]
    fn subdivided_plane_winding_faces_up() {
        for segments in [1, 2, 5, 16] {
            let v = AssetManager::plane_subdivided_data(2.0, segments);
            assert_eq!(
                v.len(),
                (segments * segments * 6) as usize,
                "{segments}² cells should be {} vertices",
                segments * segments * 6
            );
            assert_outward(&format!("plane_subdivided({segments})"), &v);
        }
    }

    /// `segments = 1` must reproduce `plane_data` — same corners, same UVs, same order.
    ///
    /// Not a stylistic wish: the two are documented as interchangeable, and the one-cell case is
    /// the only place that claim can be checked exactly rather than by eye.
    #[test]
    fn one_segment_is_the_plain_plane() {
        let plain = AssetManager::plane_data(4.0);
        let one = AssetManager::plane_subdivided_data(4.0, 1);
        assert_eq!(one.len(), plain.len());
        for (a, b) in plain.iter().zip(&one) {
            assert_eq!(a.position, b.position, "corner order differs");
            assert_eq!(a.tex_coords, b.tex_coords, "UVs differ");
            assert_eq!(a.normal, b.normal);
        }
        // And zero is clamped to one rather than producing an empty mesh.
        assert_eq!(
            AssetManager::plane_subdivided_data(4.0, 0).len(),
            plain.len()
        );
    }

    /// Everything the extruder builds is checked by the same rule as every hand-written builder.
    ///
    /// It is the check that matters most here, because the extruder's winding is *derived* — from
    /// the outline's, through ear clipping, and then reversed once for the back cap. Three places
    /// to get a sign wrong, and each one produces a solid that looks fine from one side.
    #[test]
    fn extrusions_and_sweeps_wind_outward() {
        use crate::asset::primitives::extrude::{extrude_data, outline, sweep_data};

        for (name, points) in [
            ("rectangle", outline::rectangle(2.0, 1.0)),
            ("pentagon", outline::circle(1.0, 5)),
            ("circle-24", outline::circle(1.0, 24)),
            ("stadium", outline::stadium(0.4, 1.2, 8)),
            // Concave: the cap triangles here are the ones a fan would get wrong, and a wrong one
            // is also wound wrong.
            ("star", outline::star(1.0, 0.4, 5)),
        ] {
            let v = extrude_data(&points, 1.0).unwrap_or_else(|| panic!("{name} did not extrude"));
            assert_outward(&format!("extrude({name})"), &v);
            // And wound the other way — the extruder normalises, so the result must be identical
            // in orientation rather than inside-out.
            let reversed: Vec<_> = points.iter().rev().copied().collect();
            let v = extrude_data(&reversed, 1.0).expect("reversed outline extrudes");
            assert_outward(&format!("extrude({name} reversed)"), &v);
        }

        for (name, profile) in [
            ("circle", outline::circle(0.25, 12)),
            ("rectangle", outline::rectangle(0.4, 0.3)),
            ("star", outline::star(0.4, 0.15, 5)),
        ] {
            let v = sweep_data(&profile, 1.0, 16).unwrap_or_else(|| panic!("{name} did not sweep"));
            assert_outward(&format!("sweep({name})"), &v);
            let reversed: Vec<_> = profile.iter().rev().copied().collect();
            let v = sweep_data(&reversed, 1.0, 16).expect("reversed profile sweeps");
            assert_outward(&format!("sweep({name} reversed)"), &v);
        }
    }

    #[test]
    fn circle_winding_faces_up() {
        assert_outward("circle", &AssetManager::circle_data(1.0, 16));
    }

    #[test]
    fn sphere_winding_is_outward() {
        for &(stacks, slices) in &[(3, 3), (8, 12), (16, 24)] {
            assert_outward(
                &format!("sphere({stacks},{slices})"),
                &AssetManager::sphere_data(1.5, stacks, slices),
            );
        }
    }

    #[test]
    fn sphere_has_no_degenerate_triangles() {
        // Kutup dejenereleri kaldırıldı: hiçbir üçgenin iki köşesi çakışmamalı.
        let v = AssetManager::sphere_data(1.0, 8, 12);
        for tri in v.as_chunks::<3>().0 {
            let geo = (Vec3::from(tri[1].position) - Vec3::from(tri[0].position))
                .cross(Vec3::from(tri[2].position) - Vec3::from(tri[0].position));
            assert!(geo.length() > 1e-9, "sphere dejenere üçgen üretti");
        }
    }

    #[test]
    fn cylinder_winding_is_outward() {
        assert_outward("cylinder", &AssetManager::cylinder_data(1.0, 2.0, 16));
    }

    #[test]
    fn cone_winding_is_outward() {
        assert_outward("cone", &AssetManager::cone_data(1.0, 2.0, 16));
    }

    #[test]
    fn capsule_winding_is_outward() {
        assert_outward("capsule", &AssetManager::capsule_data(0.5, 1.0, 8, 12));
    }

    #[test]
    fn tetrahedron_winding_is_outward() {
        assert_outward("tetrahedron", &AssetManager::tetrahedron_data(1.0));
    }

    #[test]
    fn conical_frustum_winding_is_outward() {
        assert_outward(
            "conical_frustum",
            &AssetManager::conical_frustum_data(1.0, 0.5, 2.0, 16),
        );
    }
}

#[cfg(test)]
mod geometry_tests {
    //! Metric invariants for the procedural `*_data` generators: vertices must sit
    //! on the parametric surface (right radius / height / extent) and analytic
    //! normals must be unit-length and point outward. Pure CPU — no GPU device.

    use crate::asset::AssetManager;
    use gizmo_math::Vec3;

    /// The height read off the terrain is the height of the triangle drawn there: at every
    /// vertex, and in the middle of each triangle of a bumpy patch.
    #[test]
    fn terrain_height_at_is_the_drawn_surface() {
        let (cols, rows) = (5u32, 4u32);
        let heights: Vec<f32> = (0..cols * rows)
            .map(|i| ((i * 37 % 11) as f32) / 10.0)
            .collect();
        let tris = AssetManager::terrain_triangles(&heights, cols, rows, 8.0, 6.0, 3.0);
        for t in tris.chunks(3) {
            let p: Vec<Vec3> = t.iter().map(|v| Vec3::from(v.position)).collect();
            let mid = (p[0] + p[1] + p[2]) / 3.0;
            for q in [p[0], p[1], p[2], mid] {
                let h =
                    AssetManager::terrain_height_at(&heights, cols, rows, 8.0, 6.0, 3.0, q.x, q.z);
                assert!(
                    (h - q.y).abs() < 1e-4,
                    "at ({}, {}): {h} against the drawn {}",
                    q.x,
                    q.z,
                    q.y
                );
            }
        }
    }

    fn radial(p: [f32; 3]) -> f32 {
        (p[0] * p[0] + p[2] * p[2]).sqrt()
    }

    #[test]
    fn sphere_vertices_lie_on_the_radius_with_outward_unit_normals() {
        let r = 2.5;
        let verts = AssetManager::sphere_data(r, 12, 20);
        assert!(!verts.is_empty() && verts.len().is_multiple_of(3));
        for v in &verts {
            let p = Vec3::from(v.position);
            assert!(
                (p.length() - r).abs() < 1e-3,
                "vertex off the sphere: {:?}",
                v.position
            );
            let n = Vec3::from(v.normal);
            assert!(
                (n.length() - 1.0).abs() < 1e-3,
                "normal not unit: {:?}",
                v.normal
            );
            // On a sphere the outward normal is the position direction.
            assert!(
                p.normalize().dot(n) > 0.99,
                "normal not outward at {:?}",
                v.position
            );
        }
    }

    #[test]
    fn sphere_clamps_degenerate_resolution() {
        // stacks/slices below 3 are raised to 3, still yielding whole triangles.
        let v = AssetManager::sphere_data(1.0, 0, 0);
        assert!(!v.is_empty() && v.len().is_multiple_of(3));
    }

    #[test]
    fn cylinder_fits_inside_its_radius_and_height_and_has_both_caps() {
        let (r, h) = (1.5, 4.0);
        let half = h / 2.0;
        let verts = AssetManager::cylinder_data(r, h, 24);
        for v in &verts {
            assert!(
                radial(v.position) <= r + 1e-3,
                "outside radius: {:?}",
                v.position
            );
            assert!(
                v.position[1].abs() <= half + 1e-3,
                "outside height: {:?}",
                v.position
            );
        }
        // Both end caps are generated (a vertex touches each extreme y).
        assert!(
            verts.iter().any(|v| (v.position[1] - half).abs() < 1e-4),
            "top cap missing"
        );
        assert!(
            verts.iter().any(|v| (v.position[1] + half).abs() < 1e-4),
            "bottom cap missing"
        );
    }

    #[test]
    fn cone_has_apex_at_top_and_base_within_radius() {
        let (r, h) = (1.0, 3.0);
        let half = h / 2.0;
        let verts = AssetManager::cone_data(r, h, 20);
        // Apex sits on the axis at +half_h.
        assert!(
            verts
                .iter()
                .any(|v| (v.position[1] - half).abs() < 1e-4 && radial(v.position) < 1e-4),
            "apex not found at (0,{half},0)"
        );
        for v in &verts {
            assert!(v.position[1] <= half + 1e-4 && v.position[1] >= -half - 1e-4);
            assert!(radial(v.position) <= r + 1e-3);
        }
    }

    #[test]
    fn capsule_stays_within_radius_and_capped_height() {
        let (r, d) = (0.5, 2.0);
        let max_y = d / 2.0 + r; // hemisphere caps extend r past each tube end
        let verts = AssetManager::capsule_data(r, d, 8, 12);
        assert!(!verts.is_empty());
        for v in &verts {
            assert!(
                v.position[1].abs() <= max_y + 1e-3,
                "capsule too tall: {:?}",
                v.position
            );
            assert!(
                radial(v.position) <= r + 1e-3,
                "capsule too wide: {:?}",
                v.position
            );
        }
    }

    #[test]
    fn plane_and_circle_span_their_declared_extent_in_the_xz_plane() {
        let plane = AssetManager::plane_data(4.0); // spans [−2, 2] in x and z
        for v in &plane {
            assert!(
                v.position[1].abs() < 1e-6,
                "plane not flat: {:?}",
                v.position
            );
            assert!(v.position[0].abs() <= 2.0 + 1e-6 && v.position[2].abs() <= 2.0 + 1e-6);
        }
        assert!(plane.iter().any(|v| (v.position[0] - 2.0).abs() < 1e-6));
        assert!(plane.iter().any(|v| (v.position[0] + 2.0).abs() < 1e-6));

        let circle = AssetManager::circle_data(1.5, 16);
        for v in &circle {
            assert!(
                v.position[1].abs() < 1e-6,
                "circle not flat: {:?}",
                v.position
            );
            assert!(
                radial(v.position) <= 1.5 + 1e-4,
                "circle exceeds radius: {:?}",
                v.position
            );
        }
    }
}
