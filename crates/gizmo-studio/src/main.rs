//! Gizmo Studio's entry point: the editor on its own ([`gizmo_studio::run`] with no game). Run it
//! with `cargo run -p gizmo-studio` — or `cargo run -p gizmo-studio -- level.scene` to open a scene; the `editor`, `scene`, `audio` and `scripting` engine features
//! are enabled by default. A game opens the same editor on itself from a binary of its own — see
//! `gizmo_studio::app`.

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    gizmo::core::logger::init_tracing();
    // `gizmo-studio path/to/level.scene` opens that scene.
    let scene = gizmo_studio::app::scene_argument(std::env::args().skip(1));
    gizmo_studio::run_opening(None, scene).expect("uygulama çalıştırılamadı");
}
