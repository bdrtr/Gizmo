//! [`SaveData`](crate::save::SaveData) — what a game keeps between runs: settings, best scores, progress.
//!
//! Every game in `demo/` lost its best score and its menu settings when it closed; the engine had
//! a scene format (a level) and the editor's own preferences, and nothing for a *game* to keep.
//!
//! ```no_run
//! use gizmo_app::save::SaveData;
//!
//! let mut save = SaveData::open("kristal_avcisi");
//! let best: u32 = save.get("best").unwrap_or(0);
//! save.set("best", &best.max(12)).unwrap();
//! save.save().unwrap();
//! ```
//!
//! **Where it lives:** on the desktop, `<data dir>/<game>/save.json` (`~/.local/share` on Linux,
//! `%APPDATA%` on Windows, `~/Library/Application Support` on macOS); on Android,
//! `<the app's own storage>/<game>/save.json`; in the browser, `localStorage` under `gizmo:<game>`.
//!
//! **What it promises:**
//! - **A write never leaves a half-written file.** It goes to `save.json.tmp`, then is renamed over
//!   the old one — a rename is atomic, so a crash or a power cut mid-save leaves the previous save.
//! - **A file it cannot read is moved aside, never overwritten.** A corrupt or hand-broken save is
//!   renamed to `save.json.bad` (then `.bad.1`, …) and the game starts empty, so the next save
//!   does not destroy a player's progress that someone could still recover.
//! - **It need not hold up a frame.** A save waits for the disk — 6 ms on a fast one, and a frame is 16 —
//!   so a game that saves while it is played calls
//!   [`save_in_background`](crate::save::SaveData::save_in_background): the last write is waited for when the
//!   `SaveData` is dropped, and one that failed is told by
//!   [`take_failure`](crate::save::SaveData::take_failure).
//! - Values are anything `serde` can write: numbers, strings, `Vec`s, your own structs.
//!
//! **A shape that changes between releases** is kept with its version
//! ([`set_versioned`](crate::save::SaveData::set_versioned)): reading it back
//! ([`get_versioned`](crate::save::SaveData::get_versioned)) tells a value of this version from one written by
//! another release — handed over as it is, to convert ([`migrate`](crate::save::SaveData::migrate)) or to leave
//! alone — where [`get`](crate::save::SaveData::get) would read a struct whose fields changed as `None`, the
//! same as no save at all, and the next write would bury it.
//!
//! ```
//! use gizmo_app::save::{SaveData, Versioned};
//!
//! let mut save = SaveData::in_memory();
//! save.set_versioned("progress", 1, &[true, false]).unwrap();
//! // This release keeps progress as a count.
//! let lit: Option<u32> = save.migrate("progress", 2, |from, old| match from {
//!     1 => Some(old.as_array()?.iter().filter(|b| b.as_bool() == Some(true)).count() as u32),
//!     _ => None,
//! });
//! assert_eq!(lit, Some(1));
//! assert!(matches!(save.get_versioned::<u32>("progress", 2), Versioned::Current(1)));
//! ```

use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

use serde::{de::DeserializeOwned, Serialize};

/// Why a [`SaveData`] operation failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum SaveError {
    /// The file or directory could not be written.
    Io(std::io::Error),
    /// The value cannot be stored as JSON (a map with non-string keys, a float that is NaN).
    Value(String),
    /// The browser's storage refused the write (quota, private mode).
    Storage(String),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "save file: {e}"),
            Self::Value(e) => write!(f, "value cannot be saved: {e}"),
            Self::Storage(e) => write!(f, "browser storage: {e}"),
        }
    }
}

impl std::error::Error for SaveError {}

#[derive(Debug, Clone)]
enum Location {
    #[cfg(not(target_arch = "wasm32"))]
    File(PathBuf),
    #[cfg(target_arch = "wasm32")]
    Browser(String),
    Memory,
}

/// The JSON a saved value is kept as — what [`Versioned::Other`] hands over to convert.
pub use serde_json::Value;

/// What a versioned key holds — [`SaveData::get_versioned`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Versioned<T> {
    /// Nothing under the key.
    Missing,
    /// A value written at the version asked for.
    Current(T),
    /// A value written at another version — an older release's, or a newer one's — as it was
    /// stored. Still in the save: it is replaced only when the game writes the key again. One
    /// stored with plain [`SaveData::set`] counts as version 0.
    Other {
        /// The version it was written at.
        version: u32,
        /// The value as stored.
        raw: Value,
    },
    /// Written at the version asked for, and not the type asked for: edited by hand, or two
    /// shapes released under one version number.
    Unreadable {
        /// The value as stored.
        raw: Value,
        /// Why it did not read.
        error: String,
    },
}

/// The writes under way behind the game's back ([`SaveData::save_in_background`]), shared by a save and
/// its clones: they are one file's.
#[derive(Debug, Default)]
struct Background {
    state: std::sync::Mutex<Writing>,
    idle: std::sync::Condvar,
}

#[derive(Debug, Default)]
struct Writing {
    /// What is to be written next; a newer save takes an older one's place.
    #[cfg(not(target_arch = "wasm32"))]
    next: Option<String>,
    /// A thread is writing.
    running: bool,
    failure: Option<SaveError>,
}

impl Background {
    fn state(&self) -> std::sync::MutexGuard<'_, Writing> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Returns once nothing is being written.
    fn wait(&self) {
        let mut state = self.state();
        while state.running {
            state = self
                .idle
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// Writes what is next until there is nothing.
    #[cfg(not(target_arch = "wasm32"))]
    fn work(&self, path: &Path) {
        loop {
            let text = {
                let mut state = self.state();
                let Some(text) = state.next.take() else {
                    state.running = false;
                    self.idle.notify_all();
                    return;
                };
                text
            };
            // (A later write that succeeds holds all that the failed one would have.)
            let failure = write_file(path, &text).err();
            self.state().failure = failure;
        }
    }
}

/// A game's saved values — see the [module docs](self).
#[derive(Debug, Clone)]
pub struct SaveData {
    values: BTreeMap<String, serde_json::Value>,
    location: Location,
    background: std::sync::Arc<Background>,
}

/// Waits for what is being written in the background, so that the last save is not lost with the game.
impl Drop for SaveData {
    fn drop(&mut self) {
        self.background.wait();
    }
}

/// `game` as one safe path segment / storage key: letters, digits, `-` and `_`; anything else
/// becomes `_`. An empty name is `game`.
fn segment(game: &str) -> String {
    let s: String = game
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() {
        "game".into()
    } else {
        s
    }
}

/// Where the platform keeps an application's files.
#[cfg(not(target_arch = "wasm32"))]
fn data_dir() -> Option<PathBuf> {
    // An Android app may write to no folder but its own, which only its activity knows; there is no
    // home for `dirs` to find.
    #[cfg(all(target_os = "android", feature = "window"))]
    if let Some(dir) = crate::android::app().and_then(|app| app.internal_data_path()) {
        return Some(dir);
    }
    dirs::data_dir()
}

impl SaveData {
    /// The save for `game` in the platform's place for it, loaded if it exists — see the
    /// [module docs](self) for where, and for what happens to a file that cannot be read.
    #[must_use]
    pub fn open(game: &str) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let dir = data_dir().unwrap_or_else(|| PathBuf::from("."));
            Self::at(dir.join(segment(game)).join("save.json"))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let key = format!("gizmo:{}", segment(game));
            let values = web_storage()
                .and_then(|s| s.get_item(&key).ok().flatten())
                .and_then(|text| match serde_json::from_str(&text) {
                    Ok(v) => Some(v),
                    Err(e) => {
                        tracing::warn!(key, error = %e, "[Save] stored data could not be read; starting empty");
                        None
                    }
                })
                .unwrap_or_default();
            Self {
                values,
                location: Location::Browser(key),
                background: Default::default(),
            }
        }
    }

    /// The save at an explicit `path`, loaded if it exists. For tests, and for a game that keeps
    /// its own save slots.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn at(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let values = match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(e) => {
                    let aside = move_aside(&path);
                    tracing::warn!(
                        path = %path.display(),
                        moved_to = ?aside,
                        error = %e,
                        "[Save] the save could not be read; it was moved aside and the game starts empty"
                    );
                    BTreeMap::new()
                }
            },
            Err(_) => BTreeMap::new(),
        };
        Self {
            values,
            location: Location::File(path),
            background: Default::default(),
        }
    }

    /// A save that is never written anywhere — `save` succeeds and does nothing.
    #[must_use]
    pub fn in_memory() -> Self {
        Self {
            values: BTreeMap::new(),
            location: Location::Memory,
            background: Default::default(),
        }
    }

    /// The value under `key`, if there is one of type `T`. A value of another shape reads as
    /// `None` (a save from an older version of the game, say), not as an error.
    #[must_use]
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        self.values
            .get(key)
            .and_then(|v| serde_json::from_value(v.clone()).ok())
    }

    /// Stores `value` under `key`, replacing what was there. Kept in memory until
    /// [`save`](Self::save).
    ///
    /// # Errors
    ///
    /// [`SaveError::Value`] when `value` cannot be written as JSON.
    pub fn set<T: Serialize + ?Sized>(&mut self, key: &str, value: &T) -> Result<(), SaveError> {
        let v = serde_json::to_value(value).map_err(|e| SaveError::Value(e.to_string()))?;
        self.values.insert(key.to_string(), v);
        Ok(())
    }

    /// Stores `value` under `key` with the `version` of its shape — bump it when the type's
    /// fields change, and [`get_versioned`](Self::get_versioned) will tell the old saves from the
    /// new. Kept as `{"version": n, "value": …}`.
    ///
    /// # Errors
    ///
    /// [`SaveError::Value`] when `value` cannot be written as JSON.
    pub fn set_versioned<T: Serialize + ?Sized>(
        &mut self,
        key: &str,
        version: u32,
        value: &T,
    ) -> Result<(), SaveError> {
        let value = serde_json::to_value(value).map_err(|e| SaveError::Value(e.to_string()))?;
        let mut stamped = serde_json::Map::new();
        stamped.insert("version".into(), version.into());
        stamped.insert("value".into(), value);
        self.values.insert(key.to_string(), Value::Object(stamped));
        Ok(())
    }

    /// The version the value under `key` was written at: 0 for one stored with plain
    /// [`set`](Self::set), `None` when there is nothing.
    #[must_use]
    pub fn version_of(&self, key: &str) -> Option<u32> {
        self.values.get(key).map(|v| unstamp(v).0)
    }

    /// What `key` holds, for a game that reads `version` of it: its value, another version's
    /// (as stored, and left in the save), nothing, or something that does not read — see
    /// [`Versioned`].
    #[must_use]
    pub fn get_versioned<T: DeserializeOwned>(&self, key: &str, version: u32) -> Versioned<T> {
        let Some(stored) = self.values.get(key) else {
            return Versioned::Missing;
        };
        let (found, raw) = unstamp(stored);
        if found != version {
            return Versioned::Other {
                version: found,
                raw: raw.clone(),
            };
        }
        match serde_json::from_value(raw.clone()) {
            Ok(value) => Versioned::Current(value),
            Err(e) => Versioned::Unreadable {
                raw: raw.clone(),
                error: e.to_string(),
            },
        }
    }

    /// The value under `key` at `version`, converting one written at another: `convert` is given
    /// that version and the value as stored, and what it returns is kept at `version` (in memory
    /// until [`save`](Self::save)). When `convert` returns `None` — a version it does not know, a
    /// newer release's — nothing is changed and this is `None`, as it is for a missing or
    /// unreadable value: a save this release cannot read is never thrown away by reading it.
    pub fn migrate<T: Serialize + DeserializeOwned>(
        &mut self,
        key: &str,
        version: u32,
        convert: impl FnOnce(u32, &Value) -> Option<T>,
    ) -> Option<T> {
        match self.get_versioned::<T>(key, version) {
            Versioned::Current(value) => Some(value),
            Versioned::Other { version: from, raw } => {
                let value = convert(from, &raw)?;
                self.set_versioned(key, version, &value).ok()?;
                Some(value)
            }
            Versioned::Missing | Versioned::Unreadable { .. } => None,
        }
    }

    /// Removes `key`; whether it was there.
    pub fn remove(&mut self, key: &str) -> bool {
        self.values.remove(key).is_some()
    }

    /// Whether `key` holds anything.
    #[must_use]
    pub fn contains(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }

    /// Writes everything to where it came from — atomically on the desktop (see the
    /// [module docs](self)).
    ///
    /// # Errors
    ///
    /// [`SaveError::Io`] when the directory or file cannot be written, [`SaveError::Storage`] when
    /// the browser refuses.
    pub fn save(&self) -> Result<(), SaveError> {
        let text = serde_json::to_string_pretty(&self.values)
            .map_err(|e| SaveError::Value(e.to_string()))?;
        match &self.location {
            #[cfg(not(target_arch = "wasm32"))]
            Location::File(path) => {
                // (After one in the background: it is older, and would land on top.)
                self.background.wait();
                write_file(path, &text)
            }
            #[cfg(target_arch = "wasm32")]
            Location::Browser(key) => web_storage()
                .ok_or_else(|| SaveError::Storage("no localStorage".into()))?
                .set_item(key, &text)
                .map_err(|e| SaveError::Storage(format!("{e:?}"))),
            Location::Memory => Ok(()),
        }
    }

    /// [`save`](Self::save), without waiting for the disk: what the values are now is written by a thread
    /// of its own, as atomically. For a save made while the game is played.
    ///
    /// Saves made faster than the disk takes them are not queued: the newest is written. Dropping the
    /// `SaveData` waits for the last one, and [`flush`](Self::flush) does so before that; a process that ends
    /// without either (`std::process::exit`, a kill) may lose it, and still has the save before it whole.
    ///
    /// In the browser, where storage does not wait, it is [`save`](Self::save).
    ///
    /// # Errors
    ///
    /// [`SaveError::Value`]. A write that fails is told by [`take_failure`](Self::take_failure).
    pub fn save_in_background(&self) -> Result<(), SaveError> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Location::File(path) = &self.location {
            let text = serde_json::to_string_pretty(&self.values)
                .map_err(|e| SaveError::Value(e.to_string()))?;
            let mut state = self.background.state();
            state.next = Some(text);
            if state.running {
                return Ok(());
            }
            state.running = true;
            drop(state);
            let (background, to) = (self.background.clone(), path.clone());
            let spawned = std::thread::Builder::new()
                .name("gizmo-save".into())
                .spawn(move || background.work(&to));
            if spawned.is_err() {
                // No thread to be had: written here.
                self.background.work(path);
            }
            return Ok(());
        }
        match self.save() {
            Err(e @ SaveError::Value(_)) => return Err(e),
            Err(e) => self.background.state().failure = Some(e),
            Ok(()) => {}
        }
        Ok(())
    }

    /// Why the last background write failed, once; `None` when it did not, or is still under way.
    #[must_use]
    pub fn take_failure(&self) -> Option<SaveError> {
        self.background.state().failure.take()
    }

    /// Waits until what [`save_in_background`](Self::save_in_background) was given is written.
    ///
    /// # Errors
    ///
    /// What [`take_failure`](Self::take_failure) would tell.
    pub fn flush(&self) -> Result<(), SaveError> {
        self.background.wait();
        self.take_failure().map_or(Ok(()), Err)
    }

    /// The file this save lives in, on the desktop.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match &self.location {
            Location::File(p) => Some(p),
            Location::Memory => None,
        }
    }
}

/// `text` in place of what is at `path`, whole or not at all.
#[cfg(not(target_arch = "wasm32"))]
fn write_file(path: &Path, text: &str) -> Result<(), SaveError> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(SaveError::Io)?;
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = std::fs::File::create(&tmp).map_err(SaveError::Io)?;
        f.write_all(text.as_bytes()).map_err(SaveError::Io)?;
        f.sync_all().map_err(SaveError::Io)?;
    }
    std::fs::rename(&tmp, path).map_err(SaveError::Io)
}

/// A stored value's version and the value itself: `{"version": n, "value": v}` as
/// [`SaveData::set_versioned`] writes it, anything else as version 0 of itself.
fn unstamp(stored: &Value) -> (u32, &Value) {
    if let Some(map) = stored.as_object() {
        if map.len() == 2 {
            if let (Some(version), Some(value)) = (
                map.get("version")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok()),
                map.get("value"),
            ) {
                return (version, value);
            }
        }
    }
    (0, stored)
}

/// Renames an unreadable save out of the way — `save.json.bad`, or `.bad.1`, `.bad.2`, … if
/// those exist — and returns where it went.
#[cfg(not(target_arch = "wasm32"))]
fn move_aside(path: &Path) -> Option<PathBuf> {
    let base = path.with_extension("json.bad");
    let target = std::iter::once(base.clone())
        .chain((1..1000).map(|i| PathBuf::from(format!("{}.{i}", base.display()))))
        .find(|p| !p.exists())?;
    std::fs::rename(path, &target).ok().map(|()| target)
}

#[cfg(target_arch = "wasm32")]
fn web_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// A fresh directory under the system temp dir, removed on drop.
    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("gizmo-save-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            Self(p)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
    struct Settings {
        volume: u32,
        fullscreen: bool,
    }

    #[test]
    fn values_survive_a_save_and_a_reopen() {
        let dir = Dir::new("roundtrip");
        let path = dir.0.join("nested").join("save.json");
        let mut save = SaveData::at(&path);
        assert_eq!(
            save.get::<u32>("best"),
            None,
            "a missing file is an empty save"
        );
        save.set("best", &42u32).unwrap();
        save.set("name", "Ada").unwrap();
        save.set(
            "settings",
            &Settings {
                volume: 75,
                fullscreen: true,
            },
        )
        .unwrap();
        save.save().unwrap();
        assert!(
            !path.with_extension("json.tmp").exists(),
            "the temporary file was left behind"
        );

        let again = SaveData::at(&path);
        assert_eq!(again.get::<u32>("best"), Some(42));
        assert_eq!(again.get::<String>("name").as_deref(), Some("Ada"));
        assert_eq!(
            again.get::<Settings>("settings"),
            Some(Settings {
                volume: 75,
                fullscreen: true
            })
        );
        assert_eq!(
            again.get::<String>("best"),
            None,
            "a value of another type reads as None"
        );
    }

    /// A save it cannot read is moved aside — twice gives two copies — and never overwritten.
    #[test]
    fn an_unreadable_save_is_moved_aside_not_overwritten() {
        let dir = Dir::new("corrupt");
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = dir.0.join("save.json");
        std::fs::write(&path, "{ this is not json").unwrap();
        let mut save = SaveData::at(&path);
        assert!(!save.contains("anything"));
        let bad = path.with_extension("json.bad");
        assert_eq!(
            std::fs::read_to_string(&bad).unwrap(),
            "{ this is not json",
            "the original is kept"
        );
        save.set("best", &1u32).unwrap();
        save.save().unwrap();
        assert_eq!(
            std::fs::read_to_string(&bad).unwrap(),
            "{ this is not json",
            "a save overwrote it"
        );

        std::fs::write(&path, "also broken").unwrap();
        let _ = SaveData::at(&path);
        assert!(
            PathBuf::from(format!("{}.1", bad.display())).exists(),
            "the second one overwrote the first"
        );
    }

    /// **A save in the background loses nothing**: the newest of a burst is what the file holds once the save
    /// is dropped, one made at once after it lands on top, and a clone writes the same file in turn.
    #[test]
    fn the_newest_background_save_is_in_the_file() {
        let dir = Dir::new("background");
        let path = dir.0.join("save.json");
        for round in 0..20u32 {
            let mut save = SaveData::at(&path);
            for n in 0..10 {
                save.set("n", &(round * 100 + n)).unwrap();
                save.save_in_background().unwrap();
            }
            drop(save);
            let save = SaveData::at(&path);
            assert_eq!(save.get::<u32>("n"), Some(round * 100 + 9));
            save.save_in_background().unwrap();
            let mut other = save.clone();
            other.set("n", &7u32).unwrap();
            other.save().unwrap();
            assert_eq!(SaveData::at(&path).get::<u32>("n"), Some(7));
        }
        assert!(!path.with_extension("json.tmp").exists());
    }

    /// A background write that fails is told, once; and a later one that succeeds takes it back.
    #[test]
    fn a_failed_background_save_is_told() {
        let dir = Dir::new("background-failure");
        std::fs::create_dir_all(&dir.0).unwrap();
        let blocker = dir.0.join("a-file");
        std::fs::write(&blocker, "").unwrap();
        let save = SaveData::at(blocker.join("save.json"));
        save.save_in_background().unwrap();
        assert!(matches!(save.flush(), Err(SaveError::Io(_))));
        assert!(save.take_failure().is_none(), "told once");
        save.save_in_background().unwrap();
        save.background.wait();
        std::fs::remove_file(&blocker).unwrap();
        save.save_in_background().unwrap();
        save.flush().unwrap();
        assert!(save.path().unwrap().exists());
    }

    #[test]
    fn remove_and_in_memory() {
        let mut save = SaveData::in_memory();
        save.set("k", &1).unwrap();
        assert!(save.remove("k") && !save.remove("k"));
        save.save().unwrap();
        assert!(save.path().is_none());
        assert!(
            matches!(save.set("bad", &f32::NAN), Ok(())),
            "NaN becomes null in serde_json, not an error"
        );
    }

    #[test]
    fn a_game_name_is_one_safe_segment() {
        assert_eq!(segment("kristal_avcisi"), "kristal_avcisi");
        assert_eq!(segment("../../etc"), "______etc");
        assert_eq!(segment("My Game!"), "My_Game_");
        assert_eq!(segment(""), "game");
    }

    /// A versioned value comes back as this version's, survives a reopen, and one written at
    /// another version is handed over as stored and stays in the file; a plain value is version 0.
    #[test]
    fn a_versioned_value_tells_its_release() {
        let dir = std::env::temp_dir().join(format!("gizmo-save-versioned-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("save.json");
        let mut save = SaveData::at(&path);
        assert_eq!(save.get_versioned::<u32>("progress", 2), Versioned::Missing);
        save.set_versioned("progress", 2, &7u32).unwrap();
        save.set("old", &3u32).unwrap();
        save.save().unwrap();

        let save = SaveData::at(&path);
        assert_eq!(
            save.get_versioned::<u32>("progress", 2),
            Versioned::Current(7)
        );
        assert_eq!(save.version_of("progress"), Some(2));
        // Read by a release at another version: handed over, not lost.
        let seen = save.get_versioned::<String>("progress", 3);
        assert_eq!(
            seen,
            Versioned::Other {
                version: 2,
                raw: Value::from(7)
            }
        );
        assert!(save.contains("progress"));
        assert_eq!(
            save.get_versioned::<u32>("old", 1),
            Versioned::Other {
                version: 0,
                raw: Value::from(3)
            },
            "a plain value is version 0"
        );
        assert_eq!(save.get_versioned::<u32>("old", 0), Versioned::Current(3));
        // This version's number, another type.
        assert!(matches!(
            save.get_versioned::<String>("progress", 2),
            Versioned::Unreadable { .. }
        ));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// `migrate` converts a value of a version it knows and keeps it at the new one; a version it
    /// does not know is left exactly as it was.
    #[test]
    fn migrate_converts_what_it_knows_and_leaves_the_rest() {
        let mut save = SaveData::in_memory();
        save.set_versioned("progress", 1, &[true, true, false])
            .unwrap();
        let count = |from: u32, old: &Value| match from {
            1 => Some(
                old.as_array()?
                    .iter()
                    .filter(|b| b.as_bool() == Some(true))
                    .count() as u32,
            ),
            _ => None,
        };
        assert_eq!(save.migrate("progress", 2, count), Some(2));
        assert_eq!(
            save.get_versioned::<u32>("progress", 2),
            Versioned::Current(2)
        );
        // Already this version: read, the converter not asked.
        assert_eq!(
            save.migrate("progress", 2, |_, _| -> Option<u32> { unreachable!() }),
            Some(2)
        );

        // A newer release's save: not converted, not touched.
        save.set_versioned("progress", 9, &"from the future")
            .unwrap();
        assert_eq!(save.migrate("progress", 2, count), None);
        assert_eq!(save.version_of("progress"), Some(9));
        assert_eq!(
            save.get::<Value>("progress").unwrap()["value"],
            "from the future"
        );
        assert_eq!(save.migrate::<u32>("nothing", 2, |_, _| Some(1)), None);
    }
}
