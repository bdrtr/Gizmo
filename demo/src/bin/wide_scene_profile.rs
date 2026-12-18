//! Geniş sahnede PhysicsWorld::step maliyeti (mimalloc, ECS ve çizim hariç).
//!
//! Kutular zeminde beşerli sütunlar halinde temasla başlar ve uykuya geçer.
//! Adım süreleri, aşama dağılımı ve uyku oranı raporlanır. Aynı sahnenin farklı
//! iş parçacığı sayılarındaki son durumları hash üzerinden karşılaştırılabilir.
//!
//! Çalıştır: `cargo run --release -p demo --bin wide_scene_profile -- [yan] [frame] [--active] [--persisting] [--workers N]`
//!   --active = 10 ısınma adımını ölçmeden geçir ve her adımdan önce kutuları uyandır.
//!   --persisting = devam eden temaslar için her alt adımda olay üret.
//!   --workers N = yerel platformda fizik adımını N iş parçacıklı ayrı havuzda çalıştır.
//! Örnek: `RAYON_NUM_THREADS=8 target/release/wide_scene_profile 20 120 --active`
//!   yan   = grid kenar uzunluğu (yan×yan×kat kutu); varsayılan 20 (→ 20×20×5=2000)
//!   frame = simüle edilecek frame sayısı; varsayılan 300

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use gizmo::math::Vec3;
use gizmo::physics::components::{Collider, RigidBody, Transform, Velocity};
use gizmo::physics::world::PhysicsWorld;
use gizmo::physics::BodyHandle;
use std::time::Instant;

// Aşama sürelerini aynı adıma bağlı tut. Paralel adaların süreleri örtüştüğü
// için burada yalnızca ardışık dünya aşamalarını kullanıyoruz.
struct StepTiming {
    elapsed: f32,
    broad: f32,
    narrow: f32,
    solver: f32,
    integration: f32,
    island_build: f32,
    island_solve: f32,
    island_writeback: f32,
}

fn report_slow_steps(sorted: &[StepTiming]) {
    if sorted.len() < 20 {
        return;
    }
    let (rest, slow) = sorted.split_at(sorted.len() - sorted.len().div_ceil(20));
    println!("\n--- Adım başına ortalama (ms) | en yavaş %5 ve kalan adımlar ---");
    println!(
        "Grup           Adım    Toplam   Broadphase   Narrowphase   Çözücü   Entegrasyon   Diğer"
    );
    let mean = |steps: &[StepTiming], field: fn(&StepTiming) -> f32| {
        steps.iter().map(field).sum::<f32>() / steps.len() as f32
    };
    let groups = [("En yavaş", slow), ("Kalan", rest)];
    for (label, steps) in groups {
        let total = mean(steps, |s| s.elapsed);
        let broad = mean(steps, |s| s.broad);
        let narrow = mean(steps, |s| s.narrow);
        let solver = mean(steps, |s| s.solver);
        let integration = mean(steps, |s| s.integration);
        let other = total - broad - narrow - solver - integration;
        println!("{label:<12} {:>6} {total:9.3} {broad:12.3} {narrow:13.3} {solver:8.3} {integration:13.3} {other:7.3}", steps.len());
    }
    println!("\n--- Çözücü duvar süresi (ms/adım) ---");
    println!("Grup                 Adalar   Ada çözümü   Geri yazım   Diğer");
    for (label, steps) in groups {
        let build = mean(steps, |s| s.island_build);
        let solve = mean(steps, |s| s.island_solve);
        let writeback = mean(steps, |s| s.island_writeback);
        let other = mean(steps, |s| s.solver) - build - solve - writeback;
        println!("Ada {label:<12} {build:10.3} {solve:12.3} {writeback:12.3} {other:7.3}");
    }
}

fn main() {
    let mut active = false;
    let mut persisting = false;
    let mut workers = None;
    let mut sizes = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--active" => active = true,
            "--persisting" => persisting = true,
            "--workers" => {
                assert!(workers.is_none(), "--workers yalnızca bir kez verilebilir");
                workers = Some(
                    args.next()
                        .and_then(|n| n.parse::<std::num::NonZeroUsize>().ok())
                        .expect("--workers için pozitif bir sayı gerekli"),
                );
            }
            _ => sizes.push(arg),
        }
    }
    let mut sizes = sizes.iter();
    let side: usize = sizes
        .next()
        .map_or(20, |s| s.parse().expect("Geçersiz kenar"));
    let frames: usize = sizes
        .next()
        .map_or(300, |s| s.parse().expect("Geçersiz adım sayısı"));
    assert!(sizes.next().is_none(), "Fazla argüman");
    assert!(
        side > 0 && frames > 0,
        "Kenar ve adım sayısı pozitif olmalı"
    );
    let layers = 5;
    let warmup = if active { 10 } else { 0 };
    let mut world = PhysicsWorld::new();
    world.persisting_contact_events = persisting;
    #[cfg(not(target_arch = "wasm32"))]
    world
        .set_worker_count(workers)
        .expect("Fizik havuzu oluşturulamadı");
    #[cfg(target_arch = "wasm32")]
    assert!(
        workers.is_none(),
        "--workers WebAssembly üzerinde kullanılamaz"
    );

    // Zemin (geniş statik kutu).
    let mut ground = RigidBody::new_static();
    ground.wake_up();
    world.add_body(
        BodyHandle::from_id(0),
        ground,
        Transform::new(Vec3::new(0.0, -1.0, 0.0)),
        Velocity::default(),
        Collider::box_collider(Vec3::new(side as f32 * 1.5, 1.0, side as f32 * 1.5)),
    );

    // Geniş yerleşmiş sahne: yan×yan AYRIK sütun (yatay boşluk → her sütun kendi adası),
    // her sütun `layers` kutuluk TAM TEMASLI yığın. Hızla yerleşip uyur → gerçek "büyük
    // sahnede çoğu cisim dinlenmede" durumunu temsil eder (dormant-skip burada kazandırır).
    let half = 0.5f32;
    let spacing = 1.3f32; // > kutu genişliği (1.0) → sütunlar birbirine değmez (ayrı ada)
    let mut id = 1u32;
    for ly in 0..layers {
        for x in 0..side {
            for z in 0..side {
                let px = (x as f32 - side as f32 / 2.0) * spacing;
                let pz = (z as f32 - side as f32 / 2.0) * spacing;
                let py = half + ly as f32 * (2.0 * half); // tam temas, düşüş yok
                let mut rb = RigidBody::new(1.0, true);
                rb.wake_up();
                let col = Collider::box_collider(Vec3::splat(half));
                rb.update_inertia_from_collider(&col);
                world.add_body(
                    BodyHandle::from_id(id),
                    rb,
                    Transform::new(Vec3::new(px, py, pz)),
                    Velocity::default(),
                    col,
                );
                id += 1;
            }
        }
    }

    let body_count = world.transforms.len();
    println!("=== GENİŞ-SAHNE PROFİLİ (mimalloc) ===");
    println!(
        "Cisimler: {body_count} (zemin + {}×{}×{} kutu), frame: {frames}, allocator: mimalloc",
        side, side, layers
    );

    if let Some(n) = workers {
        println!("Fizik havuzu: {n} iş parçacığı");
    }
    println!("Isınma: {warmup} adım | sürekli aktif: {active}");
    let mut events = 0usize;
    let mut dispatch = 0.0;
    let mut manifold = 0.0;
    let mut order = 0.0;
    let mut prepare = 0.0;
    let mut sweep = 0.0;
    let mut relax = 0.0;
    let mut sweeps = 0usize;
    let mut islands = 0usize;

    // Toplam aşama-zamanlama birikimi + frame süreleri.
    let (mut t_broad, mut t_narrow, mut t_solver, mut t_integ) = (0.0f32, 0.0, 0.0, 0.0);
    let mut timings: Vec<StepTiming> = Vec::with_capacity(frames);
    let mut sleep_at: Vec<(usize, usize, usize)> = Vec::new(); // (frame, sleeping, contacts)

    for step in 0..frames + warmup {
        if active {
            for body in &mut world.rigid_bodies {
                if body.is_dynamic() {
                    body.wake_up();
                }
            }
        }
        let fs = Instant::now();
        world.step(1.0 / 60.0).expect("Fizik adımı başarısız");
        let elapsed = fs.elapsed();
        let Some(f) = step.checked_sub(warmup) else {
            continue;
        };
        events += world.collision_events().len();
        let m = &world.metrics;
        timings.push(StepTiming {
            elapsed: elapsed.as_secs_f32() * 1000.0,
            broad: m.broadphase_ms,
            narrow: m.narrowphase_ms,
            solver: m.solver_ms,
            integration: m.integration_ms,
            island_build: m.island_build_ms,
            island_solve: m.island_solve_ms,
            island_writeback: m.island_writeback_ms,
        });
        t_broad += m.broadphase_ms;
        t_narrow += m.narrowphase_ms;
        t_solver += m.solver_ms;
        t_integ += m.integration_ms;
        dispatch += m.narrowphase_dispatch_ms;
        manifold += m.narrowphase_manifold_ms;
        order += m.solver_order_ms;
        prepare += m.solver_prepare_ms;
        sweep += m.solver_sweep_ms;
        relax += m.solver_relax_ms;
        islands += m.island_count;
        sweeps += m.solver_sweeps;

        if f == 5 || f == frames / 4 || f == frames / 2 || f == frames - 1 {
            sleep_at.push((
                f + 1,
                world.metrics.sleeping_count,
                world.metrics.contact_count,
            ));
        }
    }
    let elapsed_sum = |steps: &[StepTiming]| steps.iter().map(|s| s.elapsed).sum::<f32>();
    let total_ms = elapsed_sum(&timings);

    let avg_frame = total_ms / frames as f32;
    let stage_sum = t_broad + t_narrow + t_solver + t_integ;
    let pct = |x: f32| {
        if stage_sum > 0.0 {
            100.0 * x / stage_sum
        } else {
            0.0
        }
    };

    let window = frames.min(10);
    let early = elapsed_sum(&timings[..window]) / window as f32;
    let late = elapsed_sum(&timings[frames - window..]) / window as f32;
    timings.sort_unstable_by(|a, b| a.elapsed.total_cmp(&b.elapsed));
    let percentile = |p: usize| timings[(frames * p).div_ceil(100) - 1].elapsed;

    println!("\n--- Toplam ---");
    println!("Toplam: {total_ms:.1} ms | frame ort: {avg_frame:.3} ms");
    println!("İlk {window} frame ort: {early:.3} ms  →  Son {window} frame ort: {late:.3} ms");
    println!(
        "Fizik adımı: p95 {:.3} ms | p99 {:.3} ms | en uzun {:.3} ms",
        percentile(95),
        percentile(99),
        timings[frames - 1].elapsed
    );
    let median = (timings[(frames - 1) / 2].elapsed + timings[frames / 2].elapsed) * 0.5;
    println!("Medyan fizik adımı: {median:.3} ms");
    println!("Son durum hash: {:016x}", world.state_hash());

    println!("Sürekli temas bildirimi: {persisting} | toplam çarpışma olayı: {events}");
    report_slow_steps(&timings);

    println!("\n--- Aşama dağılımı (tüm frame'ler toplamı) ---");
    println!("  broadphase : {t_broad:8.1} ms ({:4.1}%)", pct(t_broad));
    println!("  narrowphase: {t_narrow:8.1} ms ({:4.1}%)", pct(t_narrow));
    println!("  solver     : {t_solver:8.1} ms ({:4.1}%)", pct(t_solver));
    println!("  integration: {t_integ:8.1} ms ({:4.1}%)", pct(t_integ));

    let mean = |ms: f32| ms / frames as f32;
    println!("\n--- Adım başına ortalama ---");
    println!(
        "Çarpışma testi {:.3} ms | temas kayıtları {:.3} ms",
        mean(dispatch),
        mean(manifold)
    );
    println!(
        "Çözücü {:.3} ms | alt adımlardaki toplam ada {:.1} | toplam iterasyon {:.1}",
        mean(t_solver),
        mean(islands as f32),
        mean(sweeps as f32)
    );
    // Paralel adalarda süreler örtüşür. Toplamları duvar süresini aşabilir.
    println!("Ada süreleri toplamı: sıralama {:.3} ms | hazırlık {:.3} ms | çözüm {:.3} ms | gevşetme {:.3} ms",
        mean(order), mean(prepare), mean(sweep), mean(relax));

    println!("\n--- Uyku ilerlemesi (uyku optimizasyonu doğrulaması) ---");
    for (f, s, c) in &sleep_at {
        println!(
            "  frame {f:4}: uyuyan {s:5}/{} dinamik ({:4.1}%) | temas {c}",
            body_count - 1,
            100.0 * *s as f32 / (body_count - 1) as f32
        );
    }
}
