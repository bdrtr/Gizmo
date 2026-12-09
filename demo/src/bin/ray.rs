//! # Ray — bir hat, dört istasyon, on altı vagon
//!
//! Doğudan batıya bir ana hat; ortasından kuzeye, doğusundan güneye birer kol. Dört ucunda dört
//! istasyon. On altı atlı vagon, dörder dörder dört istasyon çifti arasında mekik yapar: vardığı
//! istasyondan öbürüne döner. Hatlar tek: aynı kolda karşı yönden gelen vagon, öbürü geçene kadar
//! kendi ucunda bekler (blok sinyali); aynı yöne gidenler araya mesafe koyarak birbirini izler;
//! kavşakta ikinci gelen bekler. **M** basılınca vagonlar "geçebilir" olur (oyunun Makas
//! teknolojisi): karşı yönden gelenler birbirini beklemez.
//!
//! Hepsi `gizmo::rts::rail`: `RailNetwork` (ray hücreleri, düğümler — makas, kavşak, hat sonu — ve
//! aralarındaki parçalar, en kısa yol) ve `RailTraffic` (rota, bütün rotanın yönüyle birlikte bir
//! kerede ayrılması, izleme mesafesi).
//!
//! | girdi | iş |
//! |---|---|
//! | **M** | makas: vagonlar karşı yönden gelenleri beklemesin / beklesin |
//! | **K** | kuzey kolunun ortasından bir parça ray sök / geri koy |
//! | **R** | baştan |
//!
//! `ray --test` pencere açmaz: 180 saniye oynar, iki kez makassız ve bir kez makaslı. Her adımda
//! her vagon rayda mı, hareket eden iki vagon birbirine ne kadar yaklaştı, karşı yönden gelen iki
//! makassız vagon aynı hat parçasına girdi mi; sonunda her vagonun kaç sefer yaptığı (kilitlenme
//! yok: her biri en az iki), makasın sefer sayısını artırdığı ve iki koşunun bit bit aynı olduğu.
//!
//! ## Motorda bulunan eksikler (bu oyunu yazarken)
//!
//! - **Ray diye bir şey yoktu.** Yol ağı (`Graph`) bağlılığı ve en kısa yolu biliyordu, ama ray
//!   üstünde yalnız rayda giden, birbirine çarpmayan taşıtlar yoktu. **Düzeltildi:**
//!   `RailNetwork` (ızgaraya döşenen ray, düğümler ve parçalar) ve `RailTraffic` (blok sinyali:
//!   rotanın kalanı yönüyle bir kerede ayrılır; karşı yön bekler, aynı yön mesafeyle izler;
//!   `set_passes` ile karşı yönden gelenler birbirini beklemez).

use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::components::{Text, TextAnchor};
use gizmo::renderer::text::FontId;
use gizmo::rts::rail::Cell;
use gizmo::rts::{Going, RailNetwork, RailTraffic};
use gizmo::simple::{sync_transforms, SimpleAppExt, SimpleSceneState};

/// Hücre 2 m (oyunun ızgarası). İstasyonlar: batı, doğu, kuzey, güney.
const CELL: f32 = 2.0;
const STATIONS: [Cell; 4] = [(-20, 0), (20, 0), (0, 15), (10, -12)];
/// Vagon çiftleri (istasyon sırasıyla) ve her çiftte kaç vagon.
const PAIRS: [(usize, usize); 4] = [(0, 1), (0, 2), (1, 3), (2, 3)];
const PER_PAIR: u32 = 4;
/// Atlı Vagon rayda 7 m/sn (tasarım belgesi); aralarında 4 m.
const SPEED: f32 = 7.0;
const GAP: f32 = 4.0;
/// Kuzey kolundan sökülen parça.
const BREAK: Cell = (0, 8);
const DT: f32 = 0.05;

fn network() -> RailNetwork {
    let mut net = RailNetwork::new(Vec2::ZERO, CELL);
    net.lay_all((-20..=20).map(|x| (x, 0)));
    net.lay_all((1..=15).map(|z| (0, z)));
    net.lay_all((-12..=-1).map(|z| (10, z)));
    net
}

struct Line {
    net: RailNetwork,
    traffic: RailTraffic,
    /// Her vagonun gideceği istasyon (çiftin öbürü) ve yaptığı sefer.
    heading_to: Vec<usize>,
    trips: Vec<u32>,
    passes: bool,
}

impl Line {
    fn new(passes: bool) -> Self {
        let net = network();
        let mut traffic = RailTraffic::new(GAP);
        let mut heading_to = Vec::new();
        for (p, &(a, b)) in PAIRS.iter().enumerate() {
            for k in 0..PER_PAIR {
                let id = p as u32 * PER_PAIR + k;
                // Çiftin yarısı bir uçtan, yarısı öbüründen.
                let (from, to) = if k % 2 == 0 { (a, b) } else { (b, a) };
                traffic.add(&net, id, STATIONS[from], SPEED);
                traffic.set_passes(id, passes);
                heading_to.push(to);
            }
        }
        let trips = vec![0; heading_to.len()];
        let mut line = Line {
            net,
            traffic,
            heading_to,
            trips,
            passes,
        };
        for id in 0..line.heading_to.len() as u32 {
            let to = STATIONS[line.heading_to[id as usize]];
            line.traffic.send(&line.net, id, to);
        }
        line
    }

    /// Bir adım: vagonlar ilerler; varan öbür istasyona gönderilir.
    fn step(&mut self) {
        self.traffic.step(&self.net, DT);
        for id in 0..self.heading_to.len() as u32 {
            let here = self.traffic.cell(&self.net, id);
            if self.traffic.going(id) == Some(Going::Idle)
                && here == Some(STATIONS[self.heading_to[id as usize]])
            {
                self.trips[id as usize] += 1;
                let (a, b) = PAIRS[(id / PER_PAIR) as usize];
                let next = if self.heading_to[id as usize] == a {
                    b
                } else {
                    a
                };
                self.heading_to[id as usize] = next;
                self.traffic.send(&self.net, id, STATIONS[next]);
            }
        }
    }

    fn set_passes(&mut self, passes: bool) {
        self.passes = passes;
        for id in 0..self.heading_to.len() as u32 {
            self.traffic.set_passes(id, passes);
        }
    }
}

/// Bir koşunun ölçtükleri.
#[derive(Debug, PartialEq)]
struct Run {
    trips: Vec<u32>,
    /// Raydan çıkan adım (vagonun durduğu hücrede ray yok ya da iki hücre merkezi arasında değil).
    derailed: usize,
    /// Hareket eden, geçemeyen iki vagonun en yakın arası (istasyon peronu dışında).
    closest: f32,
    /// Adım başına ortalama süre, mikro saniye (karşılaştırılmaz).
    step_us: f64,
}

fn play(passes: bool, seconds: f32) -> (Run, RailTraffic) {
    let mut line = Line::new(passes);
    let (mut derailed, mut closest) = (0usize, f32::MAX);
    let steps = (seconds / DT) as u32;
    let mut spent = std::time::Duration::ZERO;
    for _ in 0..steps {
        let t0 = std::time::Instant::now();
        line.step();
        spent += t0.elapsed();
        let ids: Vec<u32> = line.traffic.ids().collect();
        let at: Vec<(Vec3, bool)> = ids
            .iter()
            .map(|&id| {
                let p = line.traffic.position(&line.net, id).unwrap();
                let platform = line.traffic.going(id) != Some(Going::Moving)
                    || STATIONS
                        .iter()
                        .any(|&s| line.net.centre_of(s).distance(p) < GAP);
                (p, platform)
            })
            .collect();
        for &(p, _) in &at {
            // Rayda: hücresinde ray var ve iki ızgara çizgisinden birinin üstünde.
            let c = line.net.cell_at(p);
            let centre = line.net.centre_of(c);
            if !line.net.has(c) || ((p.x - centre.x).abs() > 1e-3 && (p.z - centre.z).abs() > 1e-3)
            {
                derailed += 1;
            }
        }
        if !passes {
            for i in 0..at.len() {
                for j in i + 1..at.len() {
                    if !at[i].1 && !at[j].1 {
                        closest = closest.min(at[i].0.distance(at[j].0));
                    }
                }
            }
        }
    }
    let step_us = spent.as_secs_f64() * 1e6 / f64::from(steps);
    (
        Run {
            trips: line.trips,
            derailed,
            closest,
            step_us,
        },
        line.traffic,
    )
}

/// `--test`: 180 saniye, makassız iki kez ve makaslı bir kez.
fn self_test() -> bool {
    const SECONDS: f32 = 180.0;
    let (a, traffic_a) = play(false, SECONDS);
    let (b, traffic_b) = play(false, SECONDS);
    let (fast, _) = play(true, SECONDS);
    let same = a.trips == b.trips && traffic_a == traffic_b;
    let (total, total_fast) = (a.trips.iter().sum::<u32>(), fast.trips.iter().sum::<u32>());
    let fewest = a.trips.iter().min().copied().unwrap_or(0);
    let ok = a.derailed == 0
        && fast.derailed == 0
        && a.closest >= 3.0
        && fewest >= 2
        && total_fast > total
        && same;
    println!(
        "ray --test: {} vagon, 180 sn; raydan çıkan adım {} (makaslı {}); hareket eden iki vagonun en yakın arası {:.2} m (mesafe {GAP} m); sefer {total} (en az {fewest}), makasla {total_fast}; iki koşu {}; adım başına {:.1} µs → {}",
        a.trips.len(),
        a.derailed,
        fast.derailed,
        a.closest,
        if same { "aynı" } else { "FARKLI" },
        a.step_us,
        if ok { "tamam" } else { "BAŞARISIZ" }
    );
    ok
}

struct Game {
    line: Line,
    wagons: Vec<Entity>,
    hud: Entity,
    broken: bool,
}

fn main() {
    if std::env::args().any(|a| a == "--test") {
        gizmo::simple::run_self_test(self_test);
    }
    App::<SimpleSceneState>::new("Gizmo Engine - Ray", 1280, 720)
        .with_simple_scene(|scene, _state| {
            let font = load_font(scene.renderer);
            scene.world.spawn_bundle((
                Transform::new(Vec3::ZERO)
                    .with_rotation(Quat::from_rotation_y(0.5) * Quat::from_rotation_x(-1.1)),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::new(1.0, 0.95, 0.88), 1.8, LightRole::Sun),
            ));
            scene.world.spawn_bundle(CameraBundle {
                position: Vec3::new(0.0, 70.0, 45.0),
                yaw: -std::f32::consts::FRAC_PI_2,
                pitch: -1.0,
                primary: true,
                ..Default::default()
            });
            spawn_box(
                scene.world,
                Vec3::new(0.0, -0.1, 0.0),
                Vec3::new(60.0, 0.05, 45.0),
                "#6B8E3D",
            );
            let line = Line::new(false);
            spawn_track(scene.world, &line.net);
            let wagons = spawn_wagons(scene.world, &line);
            let hud = scene.world.spawn_bundle((Text::pinned(
                "",
                font,
                22.0,
                TextAnchor::TopLeft,
                Vec2::new(16.0, 16.0),
            ),));
            scene.world.insert_resource(Game {
                line,
                wagons,
                hud,
                broken: false,
            });
        })
        .replace_update(update)
        .run()
        .expect("uygulama çalıştırılamadı");
}

#[derive(Clone, Copy)]
struct TrackPiece;
gizmo::core::impl_component!(TrackPiece);

fn spawn_box(world: &mut World, at: Vec3, half: Vec3, colour: &str) -> Entity {
    world.spawn_bundle((
        Transform::new(at).with_scale(half),
        GlobalTransform::default(),
        MeshSource("standard_cube".into()),
        MaterialDesc::new().with_pbr(Color::srgb_hex(colour).to_vec4(), 0.8, 0.0),
        MeshRenderer::new(),
    ))
}

fn spawn_track(world: &mut World, net: &RailNetwork) {
    let cells: Vec<Cell> = net.cells().collect();
    for c in cells {
        let colour = if STATIONS.contains(&c) {
            "#8D6E63"
        } else if net.is_node(c) {
            "#5D4037"
        } else {
            "#A1887F"
        };
        let half = if STATIONS.contains(&c) {
            Vec3::new(1.6, 0.15, 1.6)
        } else {
            Vec3::new(0.9, 0.05, 0.9)
        };
        let e = spawn_box(world, net.centre_of(c), half, colour);
        world.add_component(e, TrackPiece);
    }
}

fn spawn_wagons(world: &mut World, line: &Line) -> Vec<Entity> {
    let colours = ["#C62828", "#1565C0", "#F9A825", "#2E7D32"];
    line.traffic
        .ids()
        .map(|id| {
            spawn_box(
                world,
                line.traffic.position(&line.net, id).unwrap(),
                Vec3::new(0.6, 0.5, 1.4),
                colours[(id / PER_PAIR) as usize],
            )
        })
        .collect()
}

fn update(world: &mut World, _state: &mut SimpleSceneState, dt: f32, input: &Input) {
    let Some(mut game) = world.remove_resource::<Game>() else {
        return;
    };
    if input.is_key_just_pressed(KeyCode::KeyM as u32) {
        let passes = !game.line.passes;
        game.line.set_passes(passes);
    }
    if input.is_key_just_pressed(KeyCode::KeyK as u32) {
        if game.broken {
            game.line.net.lay(BREAK);
        } else {
            game.line.net.lift(BREAK);
        }
        game.broken = !game.broken;
        let pieces: Vec<Entity> = world
            .query::<(Entity, &TrackPiece)>()
            .iter()
            .map(|(e, _)| e)
            .collect();
        for e in pieces {
            if let Some(e) = world.live(e) {
                world.despawn(e);
            }
        }
        spawn_track(world, &game.line.net);
    }
    if input.is_key_just_pressed(KeyCode::KeyR as u32) {
        let passes = game.line.passes;
        game.line = Line::new(passes);
        game.broken = false;
    }
    let steps = ((dt / DT).round() as u32).clamp(1, 4);
    for _ in 0..steps {
        game.line.step();
    }
    for (id, &e) in game.wagons.iter().enumerate() {
        let (Some(p), Some(h)) = (
            game.line.traffic.position(&game.line.net, id as u32),
            game.line.traffic.heading(&game.line.net, id as u32),
        ) else {
            continue;
        };
        if let Some(mut t) = world.query_mut::<&mut Transform>().get_mut(e) {
            t.position = p + Vec3::Y * 0.6;
            t.rotation = Quat::from_rotation_y(h.x.atan2(h.z));
        }
    }
    sync_transforms(world);
    let total: u32 = game.line.trips.iter().sum();
    let waiting = game
        .line
        .traffic
        .ids()
        .filter(|&id| game.line.traffic.going(id) == Some(Going::Waiting))
        .count();
    let text = format!(
        "sefer {total}   bekleyen {waiting}   makas {}   kuzey kolu {}\nM: makas   K: ray sök/koy   R: baştan",
        if game.line.passes { "var" } else { "yok" },
        if game.broken { "kesik" } else { "açık" }
    );
    if let Some(mut t) = world.query_mut::<&mut Text>().get_mut(game.hud) {
        if t.content != text {
            t.content = text;
        }
    }
    world.insert_resource(game);
}

fn load_font(renderer: &mut gizmo::renderer::Renderer) -> FontId {
    renderer.load_system_font().unwrap_or_else(|_| {
        renderer
            .load_font(gizmo::renderer::text::synthetic::synthetic_face())
            .expect("sentetik yüz her zaman ayrıştırılır")
    })
}
