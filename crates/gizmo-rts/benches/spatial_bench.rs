//! The roadmap's measure of [`gizmo_rts::PointGrid`]: one step of a 600-unit battle — the grid
//! rebuilt from where the units stand, then every unit asking for its nearest enemy within 10 m.
//! `cargo bench -p gizmo-rts --bench spatial_bench`.

use criterion::{criterion_group, criterion_main, Criterion};
use gizmo_math::Vec3;
use gizmo_rts::PointGrid;

fn one_step(c: &mut Criterion) {
    // Two armies of 300 interleaved on a 3 m lattice, 90 × 60 m.
    let units: Vec<(u32, Vec3)> = (0..600u32)
        .map(|i| {
            (
                i,
                Vec3::new((i % 30) as f32 * 3.0, 0.0, (i / 30) as f32 * 3.0),
            )
        })
        .collect();
    let mut grid = PointGrid::new(10.0);
    c.bench_function("600 units: rebuild + nearest enemy within 10 m each", |b| {
        b.iter(|| {
            grid.rebuild(units.iter().copied());
            let mut found = 0;
            for &(me, at) in &units {
                if grid.nearest(at, 10.0, |k| k % 2 != me % 2).is_some() {
                    found += 1;
                }
            }
            std::hint::black_box(found)
        })
    });
}

criterion_group!(benches, one_step);
criterion_main!(benches);
