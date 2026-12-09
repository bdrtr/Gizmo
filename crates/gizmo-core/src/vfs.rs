//! Asset files read the same way on the desktop and in the browser.
//!
//! A game reads its assets through [`read`] (and asks [`exists`] / [`list`]) instead of `std::fs`.
//! On the desktop that is the file system — after anything [mounted](mount_pack), so a pack can
//! also override loose files there. In the browser (`wasm32`) there is no file system: the page
//! fetches the game's assets as one pack (`assets.pak`, built by [`write_pack`]) before the game
//! starts and mounts it, and every read is answered from memory.
//!
//! The engine's own path-taking loaders (fonts, sprite images, glTF and its buffers, sounds) read
//! through here too, so a path that works on the desktop works in the browser.
//!
//! A game's own files — saves, settings, logs — go through [`write`](fn@write) and [`remove`]: on the desktop the
//! file system; in the browser memory, made to outlast the page by a persistence hook ([`set_persist`]) that
//! the web entry installs over the browser's storage (`gizmo::app::web::mount_user_files`), after
//! loading what an earlier visit stored. Reads stay synchronous everywhere.
//!
//! Paths are the ones a game already uses: relative to the working directory (`assets/models/a.glb`),
//! `/`-separated; `./` and `\` are normalised away.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

/// A pack file starts with this.
pub const PACK_MAGIC: &[u8; 6] = b"GZPK1\n";

static MOUNTED: RwLock<BTreeMap<String, Arc<[u8]>>> = RwLock::new(BTreeMap::new());

/// A change to a game's own files, for a persistence hook ([`set_persist`]).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Change {
    /// The file at the path (normalised) now holds these bytes.
    Write(String, Arc<[u8]>),
    /// The file at the path is gone.
    Remove(String),
}

type Persist = Box<dyn Fn(Change) + Send + Sync>;
static PERSIST: RwLock<Option<Persist>> = RwLock::new(None);

/// Installs what makes [`write`](fn@write) and [`remove`] outlast the page where there is no file system (the
/// browser): it is handed every change, after memory already holds it.
pub fn set_persist(hook: impl Fn(Change) + Send + Sync + 'static) {
    *PERSIST.write().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(hook));
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn persist(change: Change) {
    if let Some(h) = PERSIST.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        h(change);
    }
}

/// Writes a game's own file: on the desktop atomically (to `<path>.tmp`, then renamed over it, its folder
/// made first), in the browser into memory and handed to the persistence hook.
pub fn write(path: impl AsRef<std::path::Path>, data: impl Into<Arc<[u8]>>) -> std::io::Result<()> {
    let data: Arc<[u8]> = data.into();
    #[cfg(not(target_arch = "wasm32"))]
    {
        let p = path.as_ref();
        if let Some(dir) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let mut tmp = p.as_os_str().to_owned();
        tmp.push(".tmp");
        std::fs::write(&tmp, &data)?;
        std::fs::rename(&tmp, p)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let k = key(&path.as_ref().to_string_lossy());
        MOUNTED
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(k.clone(), data.clone());
        persist(Change::Write(k, data));
        Ok(())
    }
}

/// Removes a game's own file (and, in the browser, tells the persistence hook). A file that is not there
/// is not an error.
pub fn remove(path: impl AsRef<std::path::Path>) -> std::io::Result<()> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        match std::fs::remove_file(path.as_ref()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let k = key(&path.as_ref().to_string_lossy());
        if MOUNTED
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&k)
            .is_some()
        {
            persist(Change::Remove(k));
        }
        Ok(())
    }
}

/// A path in the form the mount keys use: `/`-separated, without `./` or a leading `/`.
fn key(path: &str) -> String {
    let p = path.replace('\\', "/");
    let mut out: Vec<&str> = Vec::new();
    for part in p.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    out.join("/")
}

/// Why a pack would not mount.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PackError {
    /// It does not start with [`PACK_MAGIC`].
    NotAPack,
    /// It ends inside an entry.
    Truncated,
    /// An entry's path is not UTF-8.
    BadPath,
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            PackError::NotAPack => "not an asset pack",
            PackError::Truncated => "the asset pack is cut short",
            PackError::BadPath => "an asset pack path is not UTF-8",
        })
    }
}

impl std::error::Error for PackError {}

/// Mounts a pack: every file in it becomes readable at its path, over the file system and over
/// anything mounted before. Returns how many files it held.
///
/// The format: [`PACK_MAGIC`], then per file a little-endian `u32` path length, the path (UTF-8),
/// a little-endian `u64` data length and the data.
pub fn mount_pack(bytes: &[u8]) -> Result<usize, PackError> {
    let rest = bytes
        .strip_prefix(PACK_MAGIC.as_slice())
        .ok_or(PackError::NotAPack)?;
    let mut files = Vec::new();
    let mut at = 0usize;
    let take = |at: &mut usize, n: usize| -> Result<&[u8], PackError> {
        let end = at
            .checked_add(n)
            .filter(|e| *e <= rest.len())
            .ok_or(PackError::Truncated)?;
        let s = &rest[*at..end];
        *at = end;
        Ok(s)
    };
    while at < rest.len() {
        let n = u32::from_le_bytes(take(&mut at, 4)?.try_into().expect("four bytes")) as usize;
        let path = std::str::from_utf8(take(&mut at, n)?)
            .map_err(|_| PackError::BadPath)?
            .to_string();
        let len = u64::from_le_bytes(take(&mut at, 8)?.try_into().expect("eight bytes"));
        let len = usize::try_from(len).map_err(|_| PackError::Truncated)?;
        let data: Arc<[u8]> = take(&mut at, len)?.into();
        files.push((key(&path), data));
    }
    let n = files.len();
    let mut m = MOUNTED.write().unwrap_or_else(|e| e.into_inner());
    m.extend(files);
    Ok(n)
}

/// Mounts one file from memory at `path` (a test, or a file a game made at run time).
pub fn mount_file(path: &str, data: impl Into<Arc<[u8]>>) {
    MOUNTED
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key(path), data.into());
}

/// Forgets everything mounted.
pub fn unmount_all() {
    MOUNTED.write().unwrap_or_else(|e| e.into_inner()).clear();
}

fn mounted(path: &str) -> Option<Arc<[u8]>> {
    MOUNTED
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key(path))
        .cloned()
}

/// A file's bytes: mounted, or (on the desktop) from the file system.
pub fn read(path: impl AsRef<std::path::Path>) -> std::io::Result<Arc<[u8]>> {
    let p = path.as_ref().to_string_lossy();
    if let Some(b) = mounted(&p) {
        return Ok(b);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::fs::read(path.as_ref()).map(Into::into)
    }
    #[cfg(target_arch = "wasm32")]
    {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{p}: not in the mounted assets"),
        ))
    }
}

/// The first `n` bytes of a file (fewer if it is shorter) — a header, without reading the rest from disk.
pub fn read_head(path: impl AsRef<std::path::Path>, n: usize) -> std::io::Result<Vec<u8>> {
    let p = path.as_ref();
    if let Some(b) = mounted(&p.to_string_lossy()) {
        return Ok(b[..n.min(b.len())].to_vec());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::io::Read;
        let mut head = Vec::with_capacity(n);
        std::fs::File::open(p)?
            .take(n as u64)
            .read_to_end(&mut head)?;
        Ok(head)
    }
    #[cfg(target_arch = "wasm32")]
    {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{}: not in the mounted files", p.display()),
        ))
    }
}

/// A file as UTF-8 text.
pub fn read_to_string(path: impl AsRef<std::path::Path>) -> std::io::Result<String> {
    let b = read(path)?;
    String::from_utf8(b.to_vec())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// Whether a file is there (mounted, or on the desktop's file system).
pub fn exists(path: impl AsRef<std::path::Path>) -> bool {
    let p = path.as_ref();
    // (in the browser only what is mounted exists)
    let on_disk = || cfg!(not(target_arch = "wasm32")) && p.is_file();
    mounted(&p.to_string_lossy()).is_some() || on_disk()
}

/// The names of the files directly in `dir` (not its subdirectories), sorted — mounted ones and,
/// on the desktop, the file system's.
pub fn list(dir: impl AsRef<std::path::Path>) -> Vec<String> {
    let d = key(&dir.as_ref().to_string_lossy());
    let prefix = if d.is_empty() {
        String::new()
    } else {
        format!("{d}/")
    };
    let names: std::collections::BTreeSet<String> = MOUNTED
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .keys()
        .filter_map(|k| {
            k.strip_prefix(&prefix)
                .filter(|r| !r.contains('/'))
                .map(str::to_string)
        })
        .collect();
    #[cfg(not(target_arch = "wasm32"))]
    let names = {
        let mut names = names;
        if let Ok(rd) = std::fs::read_dir(dir.as_ref()) {
            for e in rd.flatten() {
                if e.file_type().is_ok_and(|t| t.is_file()) {
                    names.insert(e.file_name().to_string_lossy().to_string());
                }
            }
        }
        names
    };
    names.into_iter().collect()
}

/// Writes a pack of every file under `dir` (recursively), at paths `prefix/<relative path>` —
/// `write_pack("assets", "assets", out)` packs a game's `assets/` folder for the browser.
#[cfg(not(target_arch = "wasm32"))]
pub fn write_pack(
    dir: &std::path::Path,
    prefix: &str,
    out: &mut impl std::io::Write,
) -> std::io::Result<usize> {
    write_pack_where(dir, prefix, out, |_| true)
}

/// [`write_pack`] of only the files `keep` accepts, by their path relative to `dir` (`/`-separated): a game
/// that splits its assets into packs — what its first screen needs, and what can come after it.
#[cfg(not(target_arch = "wasm32"))]
pub fn write_pack_where(
    dir: &std::path::Path,
    prefix: &str,
    out: &mut impl std::io::Write,
    keep: impl Fn(&str) -> bool,
) -> std::io::Result<usize> {
    fn walk(
        d: &std::path::Path,
        rel: &str,
        files: &mut Vec<(String, std::path::PathBuf)>,
    ) -> std::io::Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(d)?.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().to_string();
            let r = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if e.file_type()?.is_dir() {
                walk(&e.path(), &r, files)?;
            } else {
                files.push((r, e.path()));
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(dir, "", &mut files)?;
    files.retain(|(rel, _)| keep(rel));
    out.write_all(PACK_MAGIC)?;
    for (rel, p) in &files {
        let path = key(&format!("{prefix}/{rel}"));
        let data = std::fs::read(p)?;
        out.write_all(&(path.len() as u32).to_le_bytes())?;
        out.write_all(path.as_bytes())?;
        out.write_all(&(data.len() as u64).to_le_bytes())?;
        out.write_all(&data)?;
    }
    Ok(files.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pack written from a folder mounts back: every file reads at its prefixed path (`./` and
    /// `\` normalised), [`list`] names a directory's files, and a cut-short or foreign pack is
    /// refused without mounting anything.
    #[test]
    fn a_pack_round_trips_and_answers_reads() {
        let dir = std::env::temp_dir().join(format!("gizmo-vfs-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), b"alpha").unwrap();
        std::fs::write(dir.join("sub/b.bin"), [0u8, 1, 2, 255]).unwrap();
        let mut pack = Vec::new();
        assert_eq!(write_pack(&dir, "packed", &mut pack).unwrap(), 2);
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(mount_pack(b"nope"), Err(PackError::NotAPack));
        assert_eq!(
            mount_pack(&pack[..pack.len() - 1]),
            Err(PackError::Truncated)
        );
        assert!(!exists("packed/a.txt"), "a refused pack mounts nothing");
        assert_eq!(mount_pack(&pack), Ok(2));
        assert_eq!(&*read("packed/a.txt").unwrap(), b"alpha");
        assert_eq!(&*read("./packed\\sub/b.bin").unwrap(), &[0u8, 1, 2, 255]);
        assert_eq!(read_to_string("packed/a.txt").unwrap(), "alpha");
        assert!(exists("packed/sub/b.bin") && !exists("packed/c.txt"));
        assert_eq!(list("packed"), vec!["a.txt".to_string()]);
        assert_eq!(list("packed/sub"), vec!["b.bin".to_string()]);
        assert!(read("packed/missing").is_err());
        mount_file("made/x.png", vec![7u8]);
        assert_eq!(&*read("made/x.png").unwrap(), &[7u8]);
    }

    /// A folder split into two packs by a filter: each holds its part, and mounted one after the other
    /// they answer for the whole folder — the second adding to the first, not replacing it.
    #[test]
    fn a_folder_split_into_two_packs_mounts_whole() {
        let dir = std::env::temp_dir().join(format!("gizmo-vfs-split-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("music")).unwrap();
        std::fs::write(dir.join("a.txt"), b"alpha").unwrap();
        std::fs::write(dir.join("music/song.ogg"), b"la").unwrap();
        let later = |rel: &str| rel.starts_with("music/");
        let (mut first, mut second) = (Vec::new(), Vec::new());
        assert_eq!(
            write_pack_where(&dir, "split", &mut first, |r| !later(r)).unwrap(),
            1
        );
        assert_eq!(
            write_pack_where(&dir, "split", &mut second, later).unwrap(),
            1
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(mount_pack(&first), Ok(1));
        assert!(exists("split/a.txt") && !exists("split/music/song.ogg"));
        assert_eq!(mount_pack(&second), Ok(1));
        assert_eq!(&*read("split/music/song.ogg").unwrap(), b"la");
        assert_eq!(
            &*read("split/a.txt").unwrap(),
            b"alpha",
            "the second pack replaced the first"
        );
    }

    /// A game's own file is written whole (a crash mid-write leaves the old one: it goes to `.tmp` first),
    /// in a folder made for it, read back, listed and removed; removing it twice is not an error.
    #[test]
    fn a_games_own_file_is_written_read_and_removed() {
        let dir = std::env::temp_dir().join(format!("gizmo-vfs-own-{}", std::process::id()));
        let f = dir.join("saves/slot.sav");
        write(&f, vec![1u8, 2, 3]).unwrap();
        assert_eq!(&*read(&f).unwrap(), &[1u8, 2, 3]);
        assert_eq!(read_head(&f, 2).unwrap(), vec![1u8, 2]);
        assert_eq!(read_head(&f, 9).unwrap(), vec![1u8, 2, 3]);
        assert!(
            !dir.join("saves/slot.sav.tmp").exists(),
            "the temporary file is renamed over it"
        );
        assert_eq!(list(dir.join("saves")), vec!["slot.sav".to_string()]);
        write(&f, vec![9u8]).unwrap();
        assert_eq!(&*read(&f).unwrap(), &[9u8]);
        remove(&f).unwrap();
        remove(&f).unwrap();
        assert!(!exists(&f));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
