//! Asset files read the same way on the desktop and in the browser.
//!
//! A game reads its assets through [`read`] (and asks [`exists`] / [`list`]) instead of `std::fs`.
//! On the desktop that is the file system — after anything [mounted](mount_pack), so a pack can
//! also override loose files there. In the browser (`wasm32`) there is no file system: the page
//! fetches the game's assets as one pack (`assets.pak`, built by [`write_pack`]) before the game
//! starts and mounts it, and every read is answered from it.
//!
//! A pack need not be held in memory: [`mount_pack_file`] and [`mount_pack_source`] list what it holds and read
//! a file's bytes when they are asked for.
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

/// A mounted file: its bytes, or where in a pack they are.
#[derive(Clone)]
enum Stored {
    Held(Arc<[u8]>),
    Packed {
        pack: Arc<dyn PackSource>,
        at: u64,
        len: u64,
    },
}

impl Stored {
    /// The first `n` bytes, or all of them if there are fewer.
    fn head(&self, n: usize) -> std::io::Result<Vec<u8>> {
        match self {
            Stored::Held(b) => Ok(b[..n.min(b.len())].to_vec()),
            Stored::Packed { pack, at, len } => {
                let n = usize::try_from(*len).map_or(n, |len| n.min(len));
                let mut bytes = vec![0; n];
                pack.read_at(&mut bytes, *at)?;
                Ok(bytes)
            }
        }
    }

    fn bytes(self) -> std::io::Result<Arc<[u8]>> {
        match self {
            Stored::Held(b) => Ok(b),
            packed => packed.head(usize::MAX).map(Into::into),
        }
    }
}

static MOUNTED: RwLock<BTreeMap<String, Stored>> = RwLock::new(BTreeMap::new());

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
            .insert(k.clone(), Stored::Held(data.clone()));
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
    /// It could not be opened or read.
    Io(std::io::ErrorKind),
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PackError::NotAPack => f.write_str("not an asset pack"),
            PackError::Truncated => f.write_str("the asset pack is cut short"),
            PackError::BadPath => f.write_str("an asset pack path is not UTF-8"),
            PackError::Io(kind) => write!(f, "the asset pack could not be read: {kind}"),
        }
    }
}

impl std::error::Error for PackError {}

/// Where a mounted pack's bytes are, when they are not held here ([`mount_pack_source`]): read a file at a
/// time, as each is asked for.
pub trait PackSource: Send + Sync {
    /// How many bytes the pack is.
    fn size(&self) -> u64;

    /// Fills `into` with the bytes from `at` on, or fails. Asked from any thread, several at once.
    fn read_at(&self, into: &mut [u8], at: u64) -> std::io::Result<()>;
}

impl PackSource for &[u8] {
    fn size(&self) -> u64 {
        self.len() as u64
    }

    fn read_at(&self, into: &mut [u8], at: u64) -> std::io::Result<()> {
        let part = usize::try_from(at)
            .ok()
            .and_then(|at| self.get(at..at.checked_add(into.len())?))
            .ok_or(std::io::ErrorKind::UnexpectedEof)?;
        into.copy_from_slice(part);
        Ok(())
    }
}

/// A stretch of an open file.
#[cfg(any(unix, windows))]
struct FilePart {
    file: std::fs::File,
    at: u64,
    size: u64,
}

#[cfg(any(unix, windows))]
impl PackSource for FilePart {
    fn size(&self) -> u64 {
        self.size
    }

    fn read_at(&self, into: &mut [u8], at: u64) -> std::io::Result<()> {
        let at = self.at + at;
        // (at a place of its own each, not from the file's one cursor: threads read side by side)
        #[cfg(unix)]
        {
            std::os::unix::fs::FileExt::read_exact_at(&self.file, into, at)
        }
        #[cfg(windows)]
        {
            let mut done = 0;
            while done < into.len() {
                match std::os::windows::fs::FileExt::seek_read(
                    &self.file,
                    &mut into[done..],
                    at + done as u64,
                ) {
                    Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                    Ok(n) => done += n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        }
    }
}

/// Where each file of a pack is: its key, where its data starts and how long it is. Reads what is between the
/// files and none of the files.
fn pack_index(source: &(impl PackSource + ?Sized)) -> Result<Vec<(String, u64, u64)>, PackError> {
    let size = source.size();
    let mut at = 0u64;
    let mut take = |n: u64| -> Result<u64, PackError> {
        let from = at;
        at = at
            .checked_add(n)
            .filter(|end| *end <= size)
            .ok_or(PackError::Truncated)?;
        Ok(from)
    };
    let read = |into: &mut [u8], from: u64| {
        source
            .read_at(into, from)
            .map_err(|e| PackError::Io(e.kind()))
    };
    let mut magic = [0; PACK_MAGIC.len()];
    let from = take(magic.len() as u64).map_err(|_| PackError::NotAPack)?;
    read(&mut magic, from)?;
    if magic != *PACK_MAGIC {
        return Err(PackError::NotAPack);
    }
    let mut files = Vec::new();
    loop {
        let mut n = [0; 4];
        match take(0)? {
            end if end == size => return Ok(files),
            _ => read(&mut n, take(4)?)?,
        }
        // The path and the data's length, in one read.
        let n = u32::from_le_bytes(n) as usize;
        let from = take(n as u64 + 8)?;
        let mut head = vec![0; n + 8];
        read(&mut head, from)?;
        let (path, len) = head.split_at(n);
        let path = std::str::from_utf8(path).map_err(|_| PackError::BadPath)?;
        let len = u64::from_le_bytes(len.try_into().expect("eight bytes"));
        files.push((key(path), take(len)?, len));
    }
}

fn mount(files: Vec<(String, Stored)>) -> usize {
    let n = files.len();
    MOUNTED
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .extend(files);
    n
}

/// Mounts a pack: every file in it becomes readable at its path, over the file system and over
/// anything mounted before. Returns how many files it held.
///
/// The files are copied and held in memory; [`mount_pack_file`] and [`mount_pack_source`] leave them where they
/// are.
///
/// The format: [`PACK_MAGIC`], then per file a little-endian `u32` path length, the path (UTF-8),
/// a little-endian `u64` data length and the data.
pub fn mount_pack(bytes: &[u8]) -> Result<usize, PackError> {
    let files = pack_index(&bytes)?;
    let held = |(path, at, len): (String, u64, u64)| {
        // (inside `bytes`, as the index found it)
        let data = &bytes[at as usize..(at + len) as usize];
        (path, Stored::Held(data.into()))
    };
    Ok(mount(files.into_iter().map(held).collect()))
}

/// [`mount_pack`] of a pack that stays where it is: what it holds is listed now, and a file's bytes are read from
/// `source` each time it is asked for, so the pack takes no memory but the list. The source is kept until
/// [`unmount_all`].
pub fn mount_pack_source(source: impl PackSource + 'static) -> Result<usize, PackError> {
    let files = pack_index(&source)?;
    let pack: Arc<dyn PackSource> = Arc::new(source);
    let packed = |(path, at, len)| {
        let pack = pack.clone();
        (path, Stored::Packed { pack, at, len })
    };
    Ok(mount(files.into_iter().map(packed).collect()))
}

/// [`mount_pack_source`] of a pack file on disk, which is held open and not in memory. To replace it under a
/// running game, rename the new one over it: written in place, the list no longer fits it.
#[cfg(any(unix, windows))]
pub fn mount_pack_file(path: impl AsRef<std::path::Path>) -> Result<usize, PackError> {
    let open = || {
        let file = std::fs::File::open(path)?;
        let size = file.metadata()?.len();
        Ok((file, size))
    };
    let (file, size) = open().map_err(|e: std::io::Error| PackError::Io(e.kind()))?;
    mount_pack_part(file, 0, size)
}

/// [`mount_pack_file`] of a pack inside a file: the `size` bytes from `at` on (an APK carries its assets so).
#[cfg(any(unix, windows))]
pub fn mount_pack_part(file: std::fs::File, at: u64, size: u64) -> Result<usize, PackError> {
    if at.checked_add(size).is_none() {
        return Err(PackError::Truncated);
    }
    mount_pack_source(FilePart { file, at, size })
}

/// Mounts one file from memory at `path` (a test, or a file a game made at run time).
pub fn mount_file(path: &str, data: impl Into<Arc<[u8]>>) {
    MOUNTED
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key(path), Stored::Held(data.into()));
}

/// Forgets everything mounted.
pub fn unmount_all() {
    MOUNTED.write().unwrap_or_else(|e| e.into_inner()).clear();
}

fn mounted(path: &str) -> Option<Stored> {
    MOUNTED
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key(path))
        .cloned()
}

/// A file's bytes: mounted, or (on the desktop) from the file system.
pub fn read(path: impl AsRef<std::path::Path>) -> std::io::Result<Arc<[u8]>> {
    let p = path.as_ref().to_string_lossy();
    if let Some(f) = mounted(&p) {
        return f.bytes();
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
    if let Some(f) = mounted(&p.to_string_lossy()) {
        return f.head(n);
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

    /// A pack that stays where it is is listed without its files being read, and a read takes that file's bytes
    /// and no others; from memory the same pack reads the same.
    #[test]
    fn a_pack_left_where_it_is_is_read_a_file_at_a_time() {
        use std::sync::atomic::{AtomicU64, Ordering};
        struct Counted(Vec<u8>, Arc<AtomicU64>);
        impl PackSource for Counted {
            fn size(&self) -> u64 {
                self.0.len() as u64
            }
            fn read_at(&self, into: &mut [u8], at: u64) -> std::io::Result<()> {
                self.1.fetch_add(into.len() as u64, Ordering::Relaxed);
                self.0.as_slice().read_at(into, at)
            }
        }
        let dir = std::env::temp_dir().join(format!("gizmo-vfs-left-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let big: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(dir.join("big.bin"), &big).unwrap();
        std::fs::write(dir.join("empty"), b"").unwrap();
        std::fs::write(dir.join("small.txt"), b"small").unwrap();
        let mut pack = Vec::new();
        assert_eq!(write_pack(&dir, "left", &mut pack).unwrap(), 3);
        let _ = std::fs::remove_dir_all(&dir);

        let read_so_far = Arc::new(AtomicU64::new(0));
        let count = || read_so_far.swap(0, Ordering::Relaxed);
        assert_eq!(
            mount_pack_source(Counted(
                pack[..pack.len() - 1].to_vec(),
                read_so_far.clone()
            )),
            Err(PackError::Truncated)
        );
        assert!(!exists("left/small.txt"), "a refused pack mounts nothing");
        count();
        assert_eq!(
            mount_pack_source(Counted(pack.clone(), read_so_far.clone())),
            Ok(3)
        );
        assert!(count() < 200, "the files were read to list them");
        assert!(exists("left/big.bin"));
        assert_eq!(list("left").len(), 3);
        assert_eq!(count(), 0);
        assert_eq!(&*read("left/small.txt").unwrap(), b"small");
        assert_eq!(count(), 5);
        assert_eq!(read_head("left/big.bin", 9).unwrap(), &big[..9]);
        assert_eq!(read_head("left/small.txt", 9).unwrap(), b"small");
        assert_eq!(count(), 14);
        assert!(read("left/empty").unwrap().is_empty());
        assert_eq!(&*read("left/big.bin").unwrap(), &big[..]);
    }

    /// A pack inside a file on disk, bytes before it and after it: read by several threads at once, each gets
    /// its own file. A file that is not there is an error of its own.
    #[test]
    fn a_pack_in_a_file_is_read_from_several_threads() {
        let dir = std::env::temp_dir().join(format!("gizmo-vfs-file-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("in")).unwrap();
        for i in 0..8u8 {
            std::fs::write(dir.join(format!("in/{i}")), vec![i; 50_000]).unwrap();
        }
        let mut pack = Vec::new();
        write_pack(&dir.join("in"), "onfile", &mut pack).unwrap();
        let whole = dir.join("a.pak");
        std::fs::write(&whole, &pack).unwrap();
        let inside = dir.join("b.apk");
        std::fs::write(&inside, [b"before".as_slice(), &pack, b"after"].concat()).unwrap();

        assert_eq!(
            mount_pack_file(dir.join("none.pak")),
            Err(PackError::Io(std::io::ErrorKind::NotFound))
        );
        let read_all = || {
            std::thread::scope(|s| {
                for i in 0..8u8 {
                    s.spawn(move || {
                        for _ in 0..20 {
                            let b = read(format!("onfile/{i}")).unwrap();
                            assert!(b.len() == 50_000 && b.iter().all(|x| *x == i));
                        }
                    });
                }
            });
        };
        assert_eq!(mount_pack_file(&whole), Ok(8));
        read_all();
        let file = std::fs::File::open(&inside).unwrap();
        assert_eq!(mount_pack_part(file, 6, pack.len() as u64), Ok(8));
        read_all();
        let _ = std::fs::remove_dir_all(&dir);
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
