//! Bounded on-disk thumbnail cache (design note §8).
//!
//! - Shared by all projects, in the OS cache folder ([`cache_dir_with`]).
//! - `v1/<2 hex>/<32 hex>.png`: 8-bit sRGB PNG, straight alpha. A format
//!   change uses a new `vN` folder and deletes the old ones.
//! - Writes go to a temporary file that is then renamed, so a crash never
//!   leaves a half-written thumbnail under a real name.
//! - Bounded in bytes: after a write that crosses the bound, the oldest
//!   accessed files are deleted until the total is under 90% of it. A read
//!   hit touches the file's modification time, which is the access time.
//! - A file that fails to decode is a miss and is deleted.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use crate::Thumb;
use crate::key::ThumbKey;

/// Name of the folder for the current file format.
pub const CACHE_FORMAT: &str = "v1";

/// Operating systems with different cache locations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheOs {
    Linux,
    Mac,
    Windows,
}

impl CacheOs {
    pub fn current() -> CacheOs {
        if cfg!(windows) {
            CacheOs::Windows
        } else if cfg!(target_os = "macos") {
            CacheOs::Mac
        } else {
            CacheOs::Linux
        }
    }
}

/// voXY's thumbnail cache folder on `os`, from environment lookups, or
/// `None` when the needed variable is missing or not absolute.
pub fn cache_dir_with(os: CacheOs, env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let absolute = |v: Option<OsString>| v.map(PathBuf::from).filter(|p| p.is_absolute());
    let dir = match os {
        CacheOs::Windows => absolute(env("LOCALAPPDATA"))?.join("voXY").join("Cache"),
        CacheOs::Mac => absolute(env("HOME"))?
            .join("Library")
            .join("Caches")
            .join("voXY"),
        CacheOs::Linux => absolute(env("XDG_CACHE_HOME"))
            .or_else(|| absolute(env("HOME")).map(|h| h.join(".cache")))?
            .join("voXY"),
    };
    Some(dir.join("thumbnails"))
}

/// The thumbnail cache folder on this machine.
pub fn default_cache_dir() -> Option<PathBuf> {
    cache_dir_with(CacheOs::current(), &|k| std::env::var_os(k))
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    size: u64,
    accessed: SystemTime,
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// The on-disk cache. Not thread-safe by itself; the service keeps it
/// behind a mutex.
#[derive(Debug)]
pub struct DiskCache {
    root: PathBuf,
    limit: u64,
    used: u64,
    entries: HashMap<ThumbKey, Entry>,
}

fn parse_name(name: &str) -> Option<ThumbKey> {
    let hex = name.strip_suffix(".png")?;
    (hex.len() == 32)
        .then(|| u128::from_str_radix(hex, 16).ok())
        .flatten()
        .map(ThumbKey)
}

fn is_version_dir(name: &str) -> bool {
    name.strip_prefix('v')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

impl DiskCache {
    /// Opens (creating it if needed) the cache under `dir` (the
    /// `thumbnails` folder) with a bound of `limit_bytes`. Returns `None`
    /// for a zero bound (no disk cache). Scans existing files, deletes
    /// leftover temporary files and folders of older formats.
    pub fn open(dir: &Path, limit_bytes: u64) -> io::Result<Option<DiskCache>> {
        if limit_bytes == 0 {
            return Ok(None);
        }
        let root = dir.join(CACHE_FORMAT);
        std::fs::create_dir_all(&root)?;
        for e in std::fs::read_dir(dir)?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name != CACHE_FORMAT
                && is_version_dir(&name)
                && e.path().is_dir()
                && let Err(err) = std::fs::remove_dir_all(e.path())
            {
                tracing::warn!("could not remove old thumbnail cache {name}: {err}");
            }
        }
        let mut cache = DiskCache {
            root,
            limit: limit_bytes,
            used: 0,
            entries: HashMap::new(),
        };
        cache.scan();
        cache.evict();
        Ok(Some(cache))
    }

    fn scan(&mut self) {
        let Ok(shards) = std::fs::read_dir(&self.root) else {
            return;
        };
        for shard in shards.flatten() {
            let Ok(files) = std::fs::read_dir(shard.path()) else {
                continue;
            };
            for f in files.flatten() {
                let name = f.file_name().to_string_lossy().into_owned();
                let Ok(meta) = f.metadata() else { continue };
                match parse_name(&name) {
                    Some(key) if meta.is_file() => {
                        let accessed = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                        self.used += meta.len();
                        self.entries.insert(
                            key,
                            Entry {
                                size: meta.len(),
                                accessed,
                            },
                        );
                    }
                    _ if name.contains(".tmp") => {
                        let _ = std::fs::remove_file(f.path());
                    }
                    _ => {}
                }
            }
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// Bytes of thumbnail files on disk.
    pub fn used(&self) -> u64 {
        self.used
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains(&self, key: ThumbKey) -> bool {
        self.entries.contains_key(&key)
    }

    /// Where `key`'s file lives.
    pub fn path_of(&self, key: ThumbKey) -> PathBuf {
        let hex = key.hex();
        self.root.join(&hex[..2]).join(format!("{hex}.png"))
    }

    fn forget(&mut self, key: ThumbKey) {
        if let Some(e) = self.entries.remove(&key) {
            self.used -= e.size;
        }
    }

    /// Reads `key`. A file that does not decode is deleted and is a miss.
    pub fn get(&mut self, key: ThumbKey) -> Option<Thumb> {
        if !self.entries.contains_key(&key) {
            return None;
        }
        let path = self.path_of(key);
        let decoded = std::fs::read(&path).ok().and_then(|bytes| {
            image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).ok()
        });
        let Some(img) = decoded else {
            let _ = std::fs::remove_file(&path);
            self.forget(key);
            return None;
        };
        let now = SystemTime::now();
        let touched = std::fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|f| f.set_modified(now));
        if let Err(e) = touched {
            tracing::debug!("could not touch {}: {e}", path.display());
        }
        if let Some(e) = self.entries.get_mut(&key) {
            e.accessed = now;
        }
        let img = img.into_rgba8();
        Some(Thumb {
            width: img.width(),
            height: img.height(),
            pixels: img.into_raw(),
            approximate: false,
        })
    }

    /// Writes `thumb` under `key` (atomically), then evicts if over the
    /// bound.
    pub fn put(&mut self, key: ThumbKey, thumb: &Thumb) -> io::Result<()> {
        let png = encode_png(thumb)?;
        let path = self.path_of(key);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("png.tmp-{}-{n}", std::process::id()));
        if let Err(e) = std::fs::write(&tmp, &png).and_then(|()| std::fs::rename(&tmp, &path)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        self.forget(key);
        let size = png.len() as u64;
        self.used += size;
        self.entries.insert(
            key,
            Entry {
                size,
                accessed: SystemTime::now(),
            },
        );
        self.evict();
        Ok(())
    }

    /// Deletes oldest-accessed files until under 90% of the bound, if the
    /// bound is crossed.
    fn evict(&mut self) {
        if self.used <= self.limit {
            return;
        }
        let target = self.limit / 10 * 9;
        let mut by_age: Vec<(SystemTime, ThumbKey)> =
            self.entries.iter().map(|(k, e)| (e.accessed, *k)).collect();
        by_age.sort_unstable();
        for (_, key) in by_age {
            if self.used <= target {
                break;
            }
            let _ = std::fs::remove_file(self.path_of(key));
            self.forget(key);
        }
    }

    /// Deletes every cached thumbnail and returns what was removed. A cache
    /// folder that is already gone counts as empty.
    pub fn clear(&mut self) -> io::Result<CacheUsage> {
        let removed = CacheUsage {
            files: self.entries.len() as u64,
            bytes: self.used,
        };
        self.entries.clear();
        self.used = 0;
        match std::fs::remove_dir_all(&self.root) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        std::fs::create_dir_all(&self.root)?;
        Ok(removed)
    }
}

/// How much the thumbnail files under a cache folder take.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheUsage {
    pub files: u64,
    pub bytes: u64,
}

/// The `vN` folders (current and older formats) directly under `dir`.
fn version_dirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    read.flatten()
        .filter(|e| is_version_dir(&e.file_name().to_string_lossy()) && e.path().is_dir())
        .map(|e| e.path())
        .collect()
}

fn usage_of(folder: &Path, total: &mut CacheUsage) {
    let Ok(shards) = std::fs::read_dir(folder) else {
        return;
    };
    for shard in shards.flatten() {
        let Ok(files) = std::fs::read_dir(shard.path()) else {
            continue;
        };
        for f in files.flatten() {
            if let Ok(meta) = f.metadata()
                && meta.is_file()
            {
                total.files += 1;
                total.bytes += meta.len();
            }
        }
    }
}

/// Counts the thumbnail files under the `thumbnails` folder `dir` by
/// looking at the disk (for the Settings dialog when no cache is open).
/// Only `vN` folders are looked at; other things in `dir` are not ours.
pub fn scan_usage(dir: &Path) -> CacheUsage {
    let mut total = CacheUsage::default();
    for folder in version_dirs(dir) {
        usage_of(&folder, &mut total);
    }
    total
}

/// Deletes every thumbnail under the `thumbnails` folder `dir` without
/// opening a cache: the `vN` folders (current and older formats), nothing
/// else. A missing folder is fine. Returns what was removed.
pub fn clear_dir(dir: &Path) -> io::Result<CacheUsage> {
    let mut removed = CacheUsage::default();
    for folder in version_dirs(dir) {
        usage_of(&folder, &mut removed);
        match std::fs::remove_dir_all(&folder) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(removed)
}

fn encode_png(thumb: &Thumb) -> io::Result<Vec<u8>> {
    use image::ImageEncoder;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(
            &thumb.pixels,
            thumb.width,
            thumb.height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(io::Error::other)?;
    Ok(out)
}

#[cfg(test)]
mod tests;
