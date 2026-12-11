//! # Yol — tepelerde bir patika, bir taş yol ve bir köprü
//!
//! Engebeli bir arazi, ortasından bir dere vadisi geçiyor. Bir patika tepeleri aşıyor, bir taş yol
//! vadiye inip çıkıyor, bir köprü vadiyi düz bir güverteyle geçiyor. Hepsi tek bir makineden
//! (`MeshData::ribbon`): noktalardan geçen yumuşak bir eğri, her metrede araziye oturan bir kesit,
//! kenarlarında zemine inen etekler, boyuna kendi ölçüsünde tekrar eden doku koordinatları.
//! Sovereignty'nin yolları, rayları ve köprüleri için (yol haritası faz 2, madde #14).
//!
//! | girdi | iş |
//! |---|---|
//! | **sol tık** | patikaya bir nokta daha ekle |
//! | **R** | baştan |
//!
//! `yol --test` pencere açmaz: üç şeridi kurar; patikanın ve taş yolun her üst köşesinin, çizilen
//! arazinin tam üstünde (`AssetManager::terrain_height_at` + kaldırma) durduğunu, eteklerin dibinin
//! hep zeminin altında kaldığını (arada boşluk yok), köprü güvertesinin düz ve vadinin üstünde
//! olduğunu, dokunun boyuna tekrar ettiğini ölçer.
//!
//! ## Motorda bulunan eksikler (bu oyunu yazarken)
//!
//! - **Bir eğri boyunca araziye oturan şerit yoktu.** **Eklendi:** `ribbon_data` /
//!   `MeshData::ribbon` (`Ribbon`: genişlik, kesit aralığı, kaldırma, etek, doku boyu).
//! - **Arazinin çizilen yüksekliği okunamıyordu.** Bir yükseklik alanının fizik tarafı ışınla
//!   sorgulanıyordu; çizim için, fizik dünyası olmadan, aynı üçgenlerin yüksekliği yoktu.
//!   **Eklendi:** `AssetManager::terrain_height_at`, `terrain_triangles` ile aynı köşegen.

use gizmo::core::input::Input;
use gizmo::prelude::*;
use gizmo::renderer::asset::primitives::ribbon::Ribbon;
use gizmo::renderer::asset::AssetManager;
use gizmo::renderer::components::MeshData;
use gizmo::simple::{sync_transforms, SimpleAppExt, SimpleSceneState};

const SAMPLES: u32 = 81;
const SIZE: f32 = 120.0;
const MAX_HEIGHT: f32 = 10.0;
/// The bridge crosses the valley along x = BRIDGE_X, from z = -BRIDGE_HALF to +BRIDGE_HALF.
const BRIDGE_X: f32 = 30.0;
const BRIDGE_HALF: f32 = 12.0;

fn heights() -> Vec<f32> {
    let n = SAMPLES as usize;
    (0..n * n)
        .map(|i| {
            let (col, row) = (i % n, i / n);
            let x = -SIZE / 2.0 + col as f32 / (n - 1) as f32 * SIZE;
            let z = -SIZE / 2.0 + row as f32 / (n - 1) as f32 * SIZE;
            // Rolling hills, and a valley along z = 0.
            let hills = 0.5 + (x * 0.07).sin() * 0.18 + (z * 0.05 + 0.7).cos() * 0.14;
            let valley = (-(z * z) / 60.0).exp() * 0.45;
            (hills - valley).clamp(0.0, 1.0)
        })
        .collect()
}

struct Land {
    heights: Vec<f32>,
}

impl Land {
    fn at(&self, x: f32, z: f32) -> f32 {
        AssetManager::terrain_height_at(
            &self.heights,
            SAMPLES,
            SAMPLES,
            SIZE,
            SIZE,
            MAX_HEIGHT,
            x,
            z,
        )
    }

    fn deck(&self) -> f32 {
        // Level with the higher bank, so it never dips into either.
        self.at(BRIDGE_X, -BRIDGE_HALF)
            .max(self.at(BRIDGE_X, BRIDGE_HALF))
            + 0.3
    }
}

fn track_points() -> Vec<Vec2> {
    vec![
        Vec2::new(-50.0, -40.0),
        Vec2::new(-30.0, -20.0),
        Vec2::new(-35.0, 10.0),
        Vec2::new(-10.0, 35.0),
        Vec2::new(20.0, 45.0),
    ]
}

fn road_points() -> Vec<Vec2> {
    vec![
        Vec2::new(-45.0, 45.0),
        Vec2::new(-15.0, 15.0),
        Vec2::new(5.0, -5.0),
        Vec2::new(10.0, -40.0),
    ]
}

fn bridge_points() -> Vec<Vec2> {
    vec![
        Vec2::new(BRIDGE_X, -BRIDGE_HALF),
        Vec2::new(BRIDGE_X, BRIDGE_HALF),
    ]
}

/// The three ribbons: the track, the stone road, the bridge's deck.
fn ribbons(land: &Land, track: &[Vec2]) -> [MeshData; 3] {
    let ground = |x: f32, z: f32| land.at(x, z);
    let deck = land.deck();
    [
        MeshData::ribbon(
            track,
            &Ribbon {
                repeat: 2.4,
                ..Ribbon::new(2.4)
            },
            &ground,
        ),
        MeshData::ribbon(
            &road_points(),
            &Ribbon {
                repeat: 1.6,
                ..Ribbon::new(3.4)
            },
            &ground,
        ),
        MeshData::ribbon(
            &bridge_points(),
            &Ribbon {
                skirt: 0.6,
                lift: 0.0,
                ..Ribbon::new(3.6)
            },
            &|_, _| deck,
        ),
    ]
}

/// `--test`: the ribbons lie on the ground as drawn, with no gap under their edges; the deck is
/// level and above the valley; the texture repeats along.
fn self_test() -> bool {
    let land = Land { heights: heights() };
    let [track, road, bridge] = ribbons(&land, &track_points());
    let lift = Ribbon::new(1.0).lift;
    // Every top corner on the ground as drawn, lifted.
    let worst_off = [&track, &road]
        .iter()
        .flat_map(|m| m.vertices().into_owned())
        .filter(|v| v.normal[1] > 0.3)
        .map(|v| (v.position[1] - land.at(v.position[0], v.position[2]) - lift).abs())
        .fold(0.0f32, f32::max);
    // Every skirt's foot (a skirt vertex below its edge) under the ground: no gap to see through.
    let feet_above = [&track, &road]
        .iter()
        .flat_map(|m| m.vertices().into_owned())
        .filter(|v| v.normal[1].abs() < 0.3)
        .map(|v| v.position)
        .filter(|[x, y, z]| *y < land.at(*x, *z) + lift - 0.05)
        .filter(|[x, y, z]| *y > land.at(*x, *z))
        .count();
    let deck = land.deck();
    let deck_top: Vec<f32> = bridge
        .vertices()
        .iter()
        .filter(|v| v.normal[1] > 0.3)
        .map(|v| v.position[1])
        .collect();
    let level = deck_top.iter().all(|y| (y - deck).abs() < 1e-4);
    let above_valley = deck > land.at(BRIDGE_X, 0.0) + 2.0;
    let v_max = road
        .vertices()
        .iter()
        .map(|v| v.tex_coords[1])
        .fold(0.0, f32::max);
    let road_len: f32 =
        gizmo::renderer::asset::primitives::ribbon::centre_line(&road_points(), 1.0)
            .windows(2)
            .map(|w| w[0].distance(w[1]))
            .sum();
    let repeats = (v_max - road_len / 1.6).abs() < 0.05;
    let ok = worst_off < 1e-3
        && feet_above == 0
        && level
        && above_valley
        && repeats
        && !track.vertices().is_empty();
    println!(
        "yol --test: patika {} köşe, taş yol {} köşe, köprü {} köşe; üst yüz zeminden en çok {:.4} m sapıyor; zeminin üstünde kalan etek dibi {feet_above}; güverte {:.2} m (vadi {:.2} m), düz {level}; taş yol {road_len:.1} m, doku {v_max:.2} kez → {}",
        track.vertices().len(),
        road.vertices().len(),
        bridge.vertices().len(),
        worst_off,
        deck,
        land.at(BRIDGE_X, 0.0),
        if ok { "tamam" } else { "BAŞARISIZ" }
    );
    ok
}

struct Game {
    land: Land,
    track: Vec<Vec2>,
    roads: Vec<Entity>,
}

fn spawn_ribbons(world: &mut World, land: &Land, track: &[Vec2]) -> Vec<Entity> {
    let colours = ["#9C7B4F", "#8E8A84", "#6B4A2B"];
    ribbons(land, track)
        .into_iter()
        .zip(colours)
        .map(|(mesh, c)| {
            world.spawn_bundle((
                Transform::new(Vec3::ZERO),
                GlobalTransform::default(),
                mesh,
                MaterialDesc::new().with_pbr(Color::srgb_hex(c).to_vec4(), 0.9, 0.0),
                MeshRenderer::new(),
            ))
        })
        .collect()
}

fn main() {
    if std::env::args().any(|a| a == "--test") {
        gizmo::simple::run_self_test(self_test);
    }
    App::<SimpleSceneState>::new("Gizmo Engine - Yol", 1280, 720)
        .with_simple_scene(|scene, _state| {
            let land = Land { heights: heights() };
            scene.world.spawn_bundle((
                Transform::new(Vec3::ZERO),
                GlobalTransform::default(),
                MeshData::new(AssetManager::terrain_triangles(
                    &land.heights,
                    SAMPLES,
                    SAMPLES,
                    SIZE,
                    SIZE,
                    MAX_HEIGHT,
                )),
                MaterialDesc::new().with_pbr(Color::srgb_hex("#7E8A5A").to_vec4(), 0.95, 0.0),
                MeshRenderer::new(),
            ));
            // The stream at the valley's floor, and the bridge's piers.
            scene.world.spawn_bundle((
                Transform::new(Vec3::new(0.0, land.at(0.0, 0.0) + 0.2, 0.0)).with_scale(Vec3::new(
                    SIZE / 2.0,
                    0.05,
                    2.5,
                )),
                GlobalTransform::default(),
                MeshSource("standard_cube".into()),
                MaterialDesc::new().with_pbr(Color::srgb_hex("#4F7A8C").to_vec4(), 0.2, 0.0),
                MeshRenderer::new(),
            ));
            let deck = land.deck();
            for z in [-6.0, 0.0, 6.0] {
                let foot = land.at(BRIDGE_X, z);
                scene.world.spawn_bundle((
                    Transform::new(Vec3::new(BRIDGE_X, (foot + deck) / 2.0, z))
                        .with_scale(Vec3::new(0.6, (deck - foot) / 2.0, 0.6)),
                    GlobalTransform::default(),
                    MeshSource("standard_cube".into()),
                    MaterialDesc::new().with_pbr(Color::srgb_hex("#B3AA98").to_vec4(), 0.8, 0.0),
                    MeshRenderer::new(),
                ));
            }
            scene.world.spawn_bundle((
                Transform::new(Vec3::ZERO)
                    .with_rotation(Quat::from_rotation_y(0.6) * Quat::from_rotation_x(-0.9)),
                GlobalTransform::default(),
                DirectionalLight::new(Vec3::new(1.0, 0.93, 0.82), 2.0, LightRole::Sun),
            ));
            scene.world.spawn_bundle(CameraBundle {
                position: Vec3::new(0.0, 70.0, 75.0),
                yaw: -std::f32::consts::FRAC_PI_2,
                pitch: -0.75,
                primary: true,
                ..Default::default()
            });
            let track = track_points();
            let roads = spawn_ribbons(scene.world, &land, &track);
            scene.world.insert_resource(Game { land, track, roads });
        })
        .replace_update(update)
        .run()
        .expect("uygulama çalıştırılamadı");
}

fn update(world: &mut World, _state: &mut SimpleSceneState, _dt: f32, input: &Input) {
    let Some(mut game) = world.remove_resource::<Game>() else {
        return;
    };
    let mut rebuild = false;
    if input.is_mouse_button_just_pressed(0) {
        if let Some(p) = gizmo::pointer::cursor_on_plane(world, Vec3::new(0.0, 5.0, 0.0), Vec3::Y) {
            game.track.push(Vec2::new(p.x, p.z));
            rebuild = true;
        }
    }
    if input.is_key_just_pressed(KeyCode::KeyR as u32) {
        game.track = track_points();
        rebuild = true;
    }
    if rebuild {
        for e in game.roads.drain(..) {
            if let Some(e) = world.live(e) {
                world.despawn(e);
            }
        }
        game.roads = spawn_ribbons(world, &game.land, &game.track);
    }
    sync_transforms(world);
    world.insert_resource(game);
}
