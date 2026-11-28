//! The browser's side of loading a game. A desktop game reads its `assets/` folder from disk; in the
//! browser the page serves the same folder as one pack (`gizmo_core::vfs::write_pack`), and the
//! game's entry point awaits [`mount_pack_from`] before it starts — after that every
//! `gizmo_core::vfs::read`, and every engine loader that takes a path, answers from memory.
//!
//! ```ignore
//! #[wasm_bindgen(start)]
//! pub fn start() {
//!     wasm_bindgen_futures::spawn_local(async {
//!         gizmo::app::web::mount_pack_from("assets.pak").await.expect("assets.pak");
//!         my_game::app().run().expect("the game");
//!     });
//! }
//! ```

use wasm_bindgen::JsCast;

/// Fetches `url` (relative to the page) and returns its bytes.
pub async fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    let window = web_sys::window().ok_or("no window")?;
    let resp = wasm_bindgen_futures::JsFuture::from(window.fetch_with_str(url)).await.map_err(|e| format!("{url}: {e:?}"))?;
    let resp: web_sys::Response = resp.dyn_into().map_err(|_| format!("{url}: not a response"))?;
    if !resp.ok() {
        return Err(format!("{url}: HTTP {}", resp.status()));
    }
    let buf = wasm_bindgen_futures::JsFuture::from(resp.array_buffer().map_err(|e| format!("{url}: {e:?}"))?).await.map_err(|e| format!("{url}: {e:?}"))?;
    Ok(js_sys::Uint8Array::new(&buf).to_vec())
}

/// Fetches an asset pack and mounts it (`gizmo_core::vfs::mount_pack`); how many files it held.
pub async fn mount_pack_from(url: &str) -> Result<usize, String> {
    let bytes = fetch_bytes(url).await?;
    gizmo_core::vfs::mount_pack(&bytes).map_err(|e| format!("{url}: {e}"))
}
