//! Game data that reloads while the game runs: change a balance file, save it, and the game has the
//! new numbers without restarting.
//!
//! [`HotData<T>`] holds the value a game's own loader made from a set of files, and
//! [`poll`](HotData::poll) runs that loader again when the files change. The engine does not know
//! the format: the loader reads, parses and checks the files however the game likes (RON, JSON,
//! several files cross-checked) and returns the value or a message.
//!
//! - **A bad file never takes the game down.** A loader error leaves the last good value in place
//!   and keeps the message ([`error`](HotData::error)) for the game to show; the next good save
//!   clears it.
//! - **A half-written file is not read.** A change is acted on only when the files read the same on
//!   two polls in a row — an editor that writes in two steps, or through a temporary file and a
//!   rename, is seen once, finished.
//! - **Changes are found by polling** each file's length and modification time every
//!   [`interval`](HotData::with_interval) (0.25 s by default). File-system events are faster but
//!   miss exactly the editors above, and polling a few data files costs nothing. In the browser
//!   there are no files to change: [`poll`](HotData::poll) does nothing there.

use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What a [`HotData::poll`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Reload {
    /// The files changed and the loader made a new value; [`HotData::version`] moved.
    Reloaded,
    /// The files changed and the loader refused them; the old value stays. The loader's message.
    Failed(String),
}

/// A file as last seen: enough to tell that it changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
}

type Loader<T> = Box<dyn Fn(&[PathBuf]) -> Result<T, String> + Send + Sync>;

/// A value made from files, made again when they change (usually a resource).
pub struct HotData<T> {
    value: T,
    paths: Vec<PathBuf>,
    loader: Loader<T>,
    seen: Vec<Option<Stamp>>,
    /// Files that changed on the last poll, waiting for one more poll to read the same.
    settling: Option<Vec<Option<Stamp>>>,
    interval: f32,
    since_poll: f32,
    version: u64,
    error: Option<String>,
}

impl<T> std::fmt::Debug for HotData<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HotData")
            .field("paths", &self.paths)
            .field("version", &self.version)
            .field("error", &self.error)
            .finish()
    }
}

impl<T> HotData<T> {
    /// Loads `paths` with `loader`. The first load has to succeed — there is no last good value to
    /// fall back on — so its error is returned as the loader gave it.
    pub fn load<E: Display>(
        paths: impl IntoIterator<Item = impl Into<PathBuf>>,
        loader: impl Fn(&[PathBuf]) -> Result<T, E> + Send + Sync + 'static,
    ) -> Result<Self, E> {
        let paths: Vec<PathBuf> = paths.into_iter().map(Into::into).collect();
        let seen = stamps(&paths);
        let value = loader(&paths)?;
        Ok(Self {
            value,
            seen,
            paths,
            loader: Box::new(move |p| loader(p).map_err(|e| e.to_string())),
            settling: None,
            interval: 0.25,
            since_poll: 0.0,
            version: 0,
            error: None,
        })
    }

    /// How often [`poll`](Self::poll) looks at the files, seconds.
    pub fn with_interval(mut self, seconds: f32) -> Self {
        self.interval = seconds.max(0.0);
        self
    }

    /// The current value: the last one the loader accepted.
    pub fn get(&self) -> &T {
        &self.value
    }

    /// How many times the value has been reloaded; 0 for the first load.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Why the last change was refused, until a good one replaces it.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The files watched.
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Call every frame with the frame's `dt`. Every [`interval`](Self::with_interval) it looks at
    /// the files; a change that reads the same on two looks in a row is loaded.
    pub fn poll(&mut self, dt: f32) -> Option<Reload> {
        if cfg!(target_arch = "wasm32") {
            return None;
        }
        self.since_poll += dt.max(0.0);
        if self.since_poll < self.interval {
            return None;
        }
        self.since_poll = 0.0;
        let now = stamps(&self.paths);
        if now == self.seen {
            self.settling = None;
            return None;
        }
        if self.settling.as_ref() != Some(&now) {
            // Changed since the last look: wait for it to hold still.
            self.settling = Some(now);
            return None;
        }
        self.settling = None;
        self.seen = now;
        Some(self.reload_now())
    }

    /// Runs the loader now, whether or not the files changed.
    pub fn reload_now(&mut self) -> Reload {
        match (self.loader)(&self.paths) {
            Ok(value) => {
                self.value = value;
                self.version += 1;
                self.error = None;
                Reload::Reloaded
            }
            Err(message) => {
                self.error = Some(message.clone());
                Reload::Failed(message)
            }
        }
    }
}

/// Sent when a [`HotData<T>`] resource took new files (an event; see [`poll_resource`]).
pub struct DataReloaded<T> {
    /// The value's [`version`](HotData::version) after the reload.
    pub version: u64,
    _of: std::marker::PhantomData<fn() -> T>,
}

impl<T> Clone for DataReloaded<T> {
    fn clone(&self) -> Self {
        Self {
            version: self.version,
            _of: std::marker::PhantomData,
        }
    }
}

impl<T> std::fmt::Debug for DataReloaded<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataReloaded")
            .field("version", &self.version)
            .finish()
    }
}

/// Polls the world's [`HotData<T>`] resource (nothing without one). A reload is logged at `info`
/// and sent as [`DataReloaded<T>`], readable next frame; a refused file is logged at `warn` with the
/// loader's message, and the last good value stays.
pub fn poll_resource<T: Send + Sync + 'static>(
    world: &mut gizmo_core::World,
    dt: f32,
) -> Option<Reload> {
    world.init_events::<DataReloaded<T>>();
    let (outcome, version, files) = {
        let mut data = world.get_resource_mut::<HotData<T>>()?;
        let outcome = data.poll(dt)?;
        (
            outcome,
            data.version(),
            data.paths()
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", "),
        )
    };
    match &outcome {
        Reload::Reloaded => {
            tracing::info!(version, files = %files, "data reloaded");
            if let Some(mut events) =
                world.get_resource_mut::<gizmo_core::event::Events<DataReloaded<T>>>()
            {
                events.send(DataReloaded {
                    version,
                    _of: std::marker::PhantomData,
                });
            }
        }
        Reload::Failed(message) => {
            tracing::warn!(files = %files, "data not reloaded, the last good value stays: {message}")
        }
    }
    Some(outcome)
}

fn stamps(paths: &[PathBuf]) -> Vec<Option<Stamp>> {
    paths.iter().map(|p| stamp(p)).collect()
}

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(Stamp {
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// A loader for tests: the file's text as a number.
    fn number(paths: &[PathBuf]) -> Result<i64, String> {
        let text = std::fs::read_to_string(&paths[0]).map_err(|e| e.to_string())?;
        text.trim()
            .parse()
            .map_err(|_| format!("\"{}\" is not a number", text.trim()))
    }

    fn temp_file(name: &str, text: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("gizmo_hot_data_{}_{name}", std::process::id()));
        std::fs::write(&path, text).unwrap();
        path
    }

    /// Writes `text` so the change is visible to a stamp even on a coarse-mtime file system: the
    /// length changes too, and the mtime is set explicitly forward.
    fn rewrite(path: &Path, text: &str, tick: u64) {
        std::fs::write(path, text).unwrap();
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(
            SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + tick),
        )
        .unwrap();
    }

    #[test]
    fn a_change_reloads_once_it_holds_still() {
        let path = temp_file("reload", "1");
        let mut data = HotData::load([&path], number).unwrap().with_interval(0.0);
        assert_eq!((*data.get(), data.version()), (1, 0));
        assert_eq!(data.poll(0.1), None, "nothing changed");

        rewrite(&path, "42", 1);
        assert_eq!(data.poll(0.1), None, "first look: still settling");
        assert_eq!(data.poll(0.1), Some(Reload::Reloaded));
        assert_eq!((*data.get(), data.version()), (42, 1));
        assert_eq!(data.poll(0.1), None, "no change since");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_bad_file_keeps_the_last_good_value_until_fixed() {
        let path = temp_file("bad", "7");
        let mut data = HotData::load([&path], number).unwrap().with_interval(0.0);
        rewrite(&path, "seven", 1);
        data.poll(0.1);
        assert_eq!(
            data.poll(0.1),
            Some(Reload::Failed("\"seven\" is not a number".into()))
        );
        assert_eq!((*data.get(), data.version()), (7, 0), "the old value stays");
        assert_eq!(data.error(), Some("\"seven\" is not a number"));

        rewrite(&path, "8", 2);
        data.poll(0.1);
        assert_eq!(data.poll(0.1), Some(Reload::Reloaded));
        assert_eq!(
            (*data.get(), data.error()),
            (8, None),
            "a good save clears the error"
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_file_still_being_written_is_not_read() {
        let path = temp_file("settle", "1");
        let mut data = HotData::load([&path], number).unwrap().with_interval(0.0);
        rewrite(&path, "12", 1); // first half of a save
        assert_eq!(data.poll(0.1), None);
        rewrite(&path, "123", 2); // the rest, before the next look
        assert_eq!(data.poll(0.1), None, "it changed again: still settling");
        assert_eq!(data.poll(0.1), Some(Reload::Reloaded));
        assert_eq!(*data.get(), 123, "never the half-written 12");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_resource_reload_is_sent_as_an_event() {
        let path = temp_file("event", "3");
        let mut world = gizmo_core::World::new();
        world.insert_resource(HotData::load([&path], number).unwrap().with_interval(0.0));
        rewrite(&path, "30", 1);
        assert_eq!(poll_resource::<i64>(&mut world, 0.1), None);
        assert_eq!(
            poll_resource::<i64>(&mut world, 0.1),
            Some(Reload::Reloaded)
        );
        world.update_events();
        let events = world
            .get_resource::<gizmo_core::event::Events<DataReloaded<i64>>>()
            .unwrap();
        assert_eq!(
            events.iter().map(|e| e.version).collect::<Vec<_>>(),
            vec![1]
        );
        drop(events);
        assert_eq!(*world.get_resource::<HotData<i64>>().unwrap().get(), 30);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn the_interval_spaces_the_looks_and_a_first_load_error_is_returned() {
        let path = temp_file("interval", "1");
        let mut data = HotData::load([&path], number).unwrap().with_interval(1.0);
        rewrite(&path, "22", 1);
        assert_eq!(data.poll(0.4), None);
        assert_eq!(data.poll(0.4), None, "0.8 s: not looked yet");
        assert_eq!(data.poll(0.4), None, "1.2 s: first look, settling");
        assert_eq!(data.poll(1.0), Some(Reload::Reloaded));
        std::fs::remove_file(&path).ok();

        let missing = std::env::temp_dir().join("gizmo_hot_data_does_not_exist");
        assert!(HotData::load([&missing], number).is_err());
    }
}
