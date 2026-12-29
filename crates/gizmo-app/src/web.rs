//! The browser's side of loading a game. A desktop game reads its `assets/` folder from disk; in the
//! browser the page serves the same folder as one pack (`gizmo_core::vfs::write_pack`), and the
//! game's entry point awaits [`mount_pack_from`] before it starts — after that every
//! `gizmo_core::vfs::read`, and every engine loader that takes a path, answers from it.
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

/// Lets the game's sound start at the player's first click, tap or key.
///
/// A browser starts an `AudioContext` made before the page was touched suspended (its autoplay policy), and
/// only that context's `resume()` after a touch starts it: a later touch alone does not. The engine opens
/// its output at startup through rodio and cpal, which keep the context to themselves and call `resume()`
/// once, at that start — so in a browser no game made with the engine ever made a sound (2026-12-06:
/// the context stayed `suspended` through clicks and keys, and `resume()` from the page started it).
///
/// This does what Emscripten's and Unity's web builds do: each context is remembered as it is used (its
/// `resume` and `createBuffer`, which cpal calls from the start — the constructor cannot be wrapped,
/// wasm-bindgen's glue holds the original), and every click, tap and key —
/// in the capture phase, before the game sees it — resumes those still suspended. It stays after the
/// first: a phone's browser can suspend a context again (a call, another app's sound). Idempotent;
/// [`App::new`](crate::App::new) installs it.
pub fn resume_audio_on_gesture() {
    const SCRIPT: &str = r#"
        if (!globalThis.__gizmoAudioContexts) {
            const live = (globalThis.__gizmoAudioContexts = new Set());
            // (on the prototypes, not the constructor: wasm-bindgen's glue took `AudioContext` when it loaded)
            for (const C of [globalThis.BaseAudioContext, globalThis.AudioContext, globalThis.webkitAudioContext]) {
                const proto = C && C.prototype;
                for (const name of ["resume", "createBuffer"]) {
                    if (!proto || !Object.prototype.hasOwnProperty.call(proto, name)) continue;
                    const f = proto[name];
                    proto[name] = function (...args) {
                        live.add(this);
                        return f.apply(this, args);
                    };
                }
            }
            const wake = () => {
                for (const c of live) {
                    if (c.state === "closed") live.delete(c);
                    else if (c.state === "suspended") c.resume().catch(() => {});
                }
            };
            for (const e of ["pointerdown", "pointerup", "touchend", "keydown", "click"]) {
                globalThis.addEventListener(e, wake, { capture: true, passive: true });
            }
        }
    "#;
    if let Err(e) = js_sys::Function::new_no_args(SCRIPT).call0(&wasm_bindgen::JsValue::NULL) {
        tracing::warn!("[web] sound will not start on a click: {e:?}");
    }
}

/// Fetches `url` (relative to the page) and returns its bytes.
pub async fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    Ok(fetch(url).await?.to_vec())
}

/// Fetches `url`; its bytes stay the browser's.
async fn fetch(url: &str) -> Result<js_sys::Uint8Array, String> {
    let window = web_sys::window().ok_or("no window")?;
    let resp = wasm_bindgen_futures::JsFuture::from(window.fetch_with_str(url))
        .await
        .map_err(|e| format!("{url}: {e:?}"))?;
    let resp: web_sys::Response = resp
        .dyn_into()
        .map_err(|_| format!("{url}: not a response"))?;
    if !resp.ok() {
        return Err(format!("{url}: HTTP {}", resp.status()));
    }
    let buf = wasm_bindgen_futures::JsFuture::from(
        resp.array_buffer().map_err(|e| format!("{url}: {e:?}"))?,
    )
    .await
    .map_err(|e| format!("{url}: {e:?}"))?;
    Ok(js_sys::Uint8Array::new(&buf))
}

/// Fetches an asset pack and mounts it (`gizmo_core::vfs::mount_pack_source`); how many files it held.
///
/// The pack stays in the browser's memory, once: a file is copied into the game's when it is asked for. The
/// game's memory only grows, so a pack that had been through it kept its room for as long as the page was open.
pub async fn mount_pack_from(url: &str) -> Result<usize, String> {
    let bytes = fetch(url).await?;
    let size = u64::from(bytes.length());
    let id = NEXT_PACK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    PACKS.with_borrow_mut(|packs| packs.insert(id, bytes));
    gizmo_core::vfs::mount_pack_source(FetchedPack { id, size }).map_err(|e| format!("{url}: {e}"))
}

static NEXT_PACK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

thread_local! {
    /// The packs' bytes, by [`FetchedPack::id`]: a JavaScript value is its thread's own, and what `vfs` holds
    /// must be `Send`.
    static PACKS: std::cell::RefCell<std::collections::HashMap<u32, js_sys::Uint8Array>> =
        std::cell::RefCell::default();
}

struct FetchedPack {
    id: u32,
    size: u64,
}

impl gizmo_core::vfs::PackSource for FetchedPack {
    fn size(&self) -> u64 {
        self.size
    }

    fn read_at(&self, into: &mut [u8], at: u64) -> std::io::Result<()> {
        let end = at
            .checked_add(into.len() as u64)
            .filter(|end| *end <= self.size)
            .ok_or(std::io::ErrorKind::UnexpectedEof)?;
        PACKS.with_borrow(|packs| {
            let pack = packs.get(&self.id).ok_or_else(|| {
                std::io::Error::other("an asset pack is read on the thread that fetched it")
            })?;
            // (a pack's size came from a `u32`)
            pack.subarray(at as u32, end as u32).copy_to(into);
            Ok(())
        })
    }
}

impl Drop for FetchedPack {
    fn drop(&mut self) {
        let _ = PACKS.try_with(|packs| packs.borrow_mut().remove(&self.id));
    }
}

// ---------- a game's own files: IndexedDB ----------

const STORE: &str = "files";

thread_local! {
    /// The database `mount_user_files` opened, which the persistence hook writes to (the browser has
    /// one thread; the hook itself must be `Send`, so it holds nothing).
    static USER_DB: std::cell::RefCell<Option<web_sys::IdbDatabase>> = const { std::cell::RefCell::new(None) };
}

/// A request's result as a future.
fn done(req: &web_sys::IdbRequest) -> wasm_bindgen_futures::JsFuture {
    let req = req.clone();
    let promise = js_sys::Promise::new(&mut |resolve, reject| {
        let r = req.clone();
        let ok = wasm_bindgen::closure::Closure::once_into_js(move || {
            let _ = resolve.call1(
                &wasm_bindgen::JsValue::NULL,
                &r.result().unwrap_or(wasm_bindgen::JsValue::UNDEFINED),
            );
        });
        let bad = wasm_bindgen::closure::Closure::once_into_js(move || {
            let _ = reject.call1(
                &wasm_bindgen::JsValue::NULL,
                &wasm_bindgen::JsValue::from_str("IndexedDB request failed"),
            );
        });
        req.set_onsuccess(Some(ok.unchecked_ref()));
        req.set_onerror(Some(bad.unchecked_ref()));
    });
    wasm_bindgen_futures::JsFuture::from(promise)
}

/// Loads a game's own files from the browser's IndexedDB database `db` (made on first use) into
/// `gizmo_core::vfs` — what an earlier visit saved — and makes every later `vfs::write` / `vfs::remove`
/// outlast the page (`vfs::set_persist`). Await it before the game starts; how many files it found.
pub async fn mount_user_files(db: &str) -> Result<usize, String> {
    let err = |e: wasm_bindgen::JsValue| format!("IndexedDB: {e:?}");
    let idb = web_sys::window()
        .ok_or("no window")?
        .indexed_db()
        .map_err(err)?
        .ok_or("IndexedDB unavailable")?;
    let open = idb.open_with_u32(db, 1).map_err(err)?;
    let o2 = open.clone();
    let upgrade = wasm_bindgen::closure::Closure::once_into_js(move || {
        if let Ok(db) = o2
            .result()
            .and_then(|d| d.dyn_into::<web_sys::IdbDatabase>())
        {
            if !db.object_store_names().contains(STORE) {
                let _ = db.create_object_store(STORE);
            }
        }
    });
    open.set_onupgradeneeded(Some(upgrade.unchecked_ref()));
    let database: web_sys::IdbDatabase = done(&open)
        .await
        .map_err(err)?
        .dyn_into()
        .map_err(|_| "not a database")?;
    let tx = database.transaction_with_str(STORE).map_err(err)?;
    let store = tx.object_store(STORE).map_err(err)?;
    let keys = done(&store.get_all_keys().map_err(err)?)
        .await
        .map_err(err)?;
    let values = done(&store.get_all().map_err(err)?).await.map_err(err)?;
    let (keys, values) = (js_sys::Array::from(&keys), js_sys::Array::from(&values));
    let mut n = 0;
    for i in 0..keys.length() {
        if let Some(k) = keys.get(i).as_string() {
            gizmo_core::vfs::mount_file(&k, js_sys::Uint8Array::new(&values.get(i)).to_vec());
            n += 1;
        }
    }
    USER_DB.with(|d| *d.borrow_mut() = Some(database));
    gizmo_core::vfs::set_persist(|change| {
        USER_DB.with(|d| {
            let Some(db) = d.borrow().clone() else { return };
            let Ok(tx) =
                db.transaction_with_str_and_mode(STORE, web_sys::IdbTransactionMode::Readwrite)
            else {
                return;
            };
            let Ok(store) = tx.object_store(STORE) else {
                return;
            };
            let r = match change {
                gizmo_core::vfs::Change::Write(path, data) => store.put_with_key(
                    &js_sys::Uint8Array::from(&*data),
                    &wasm_bindgen::JsValue::from_str(&path),
                ),
                gizmo_core::vfs::Change::Remove(path) => {
                    store.delete(&wasm_bindgen::JsValue::from_str(&path))
                }
                _ => return,
            };
            if r.is_err() {
                log::warn!("[web] a game file could not be stored in IndexedDB");
            }
        });
    });
    Ok(n)
}
