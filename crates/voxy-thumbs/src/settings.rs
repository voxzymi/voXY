//! The `[thumbnails]` preferences (design note §12), without any UI.
//!
//! [`ThumbSettings`] is what `preferences.toml` stores. Loading is
//! defensive: a missing section or key uses its default, a value of the
//! wrong type uses its default (the other keys are kept), and a number out
//! of range is clamped to the nearest limit. [`ThumbSettings::to_prefs`]
//! turns it into the [`ThumbPrefs`] the service runs on.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize};

use crate::disk::{CacheUsage, clear_dir, scan_usage};
use crate::service::{ThumbPrefs, ThumbService};

pub const DEFAULT_MEMORY_MB: u32 = 128;
pub const MIN_MEMORY_MB: u32 = 32;
pub const MAX_MEMORY_MB: u32 = 1024;
pub const DEFAULT_DISK_MB: u32 = 512;
/// 0 turns the disk cache off.
pub const MIN_DISK_MB: u32 = 0;
pub const MAX_DISK_MB: u32 = 8192;

/// Longest a single thumbnail job waits for a video frame or an OpenFX
/// plugin (design note §3, §11 and Q6). Fixed, not a preference.
pub const JOB_TIME_LIMIT: Duration = Duration::from_secs(2);

/// The `[thumbnails]` section of `preferences.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThumbSettings {
    /// Make thumbnails at all. Off: no work, no threads, painted icons.
    #[serde(deserialize_with = "lenient_bool_true")]
    pub enabled: bool,
    /// Scrub through a video or composition by moving the pointer over its
    /// tile (T6).
    #[serde(deserialize_with = "lenient_bool_true")]
    pub hover_scrub: bool,
    /// Render OpenFX effects in thumbnails (each job limited to
    /// [`JOB_TIME_LIMIT`]).
    #[serde(deserialize_with = "lenient_bool_true")]
    pub include_openfx: bool,
    /// Memory cache size in MB, [`MIN_MEMORY_MB`] to [`MAX_MEMORY_MB`].
    #[serde(deserialize_with = "lenient_memory_mb")]
    pub memory_mb: u32,
    /// Disk cache size in MB, 0 (off) to [`MAX_DISK_MB`].
    #[serde(deserialize_with = "lenient_disk_mb")]
    pub disk_mb: u32,
}

impl Default for ThumbSettings {
    fn default() -> Self {
        ThumbSettings {
            enabled: true,
            hover_scrub: true,
            include_openfx: true,
            memory_mb: DEFAULT_MEMORY_MB,
            disk_mb: DEFAULT_DISK_MB,
        }
    }
}

impl ThumbSettings {
    /// The same settings with every number inside its limits.
    #[must_use]
    pub fn clamped(&self) -> ThumbSettings {
        ThumbSettings {
            memory_mb: self.memory_mb.clamp(MIN_MEMORY_MB, MAX_MEMORY_MB),
            disk_mb: self.disk_mb.clamp(MIN_DISK_MB, MAX_DISK_MB),
            ..self.clone()
        }
    }

    /// What the service runs on. Numbers are clamped first. `cache_dir` is
    /// the thumbnail folder (normally [`crate::default_cache_dir`]); it is
    /// kept even when `disk_mb` is 0, so Clear can still empty files an
    /// earlier session left there.
    #[must_use]
    pub fn to_prefs(&self, cache_dir: Option<PathBuf>) -> ThumbPrefs {
        let s = self.clamped();
        ThumbPrefs {
            enabled: s.enabled,
            memory_bytes: u64::from(s.memory_mb) << 20,
            disk_bytes: u64::from(s.disk_mb) << 20,
            cache_dir,
            hover_scrub: s.hover_scrub,
            include_openfx: s.include_openfx,
            ..ThumbPrefs::default()
        }
    }
}

/// A value of type `T`, or anything else (which is then ignored).
#[derive(Deserialize)]
#[serde(untagged)]
enum Lenient<T> {
    Value(T),
    Other(serde::de::IgnoredAny),
}

fn lenient_bool_true<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(match Lenient::<bool>::deserialize(d)? {
        Lenient::Value(v) => v,
        Lenient::Other(_) => {
            tracing::warn!("ignoring an invalid [thumbnails] switch; using its default");
            true
        }
    })
}

/// A whole number clamped to `min..=max`, or `default` for anything else.
fn lenient_mb<'de, D: Deserializer<'de>>(
    d: D,
    (min, max, default): (u32, u32, u32),
) -> Result<u32, D::Error> {
    Ok(match Lenient::<i64>::deserialize(d)? {
        Lenient::Value(v) => v.clamp(i64::from(min), i64::from(max)) as u32,
        Lenient::Other(_) => {
            tracing::warn!("ignoring an invalid [thumbnails] size; using {default} MB");
            default
        }
    })
}

fn lenient_memory_mb<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    lenient_mb(d, (MIN_MEMORY_MB, MAX_MEMORY_MB, DEFAULT_MEMORY_MB))
}

fn lenient_disk_mb<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    lenient_mb(d, (MIN_DISK_MB, MAX_DISK_MB, DEFAULT_DISK_MB))
}

/// Formats a byte count for the Settings dialog ("12.3 MB").
#[must_use]
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} bytes")
    } else if b < KB * KB {
        format!("{:.1} KB", b / KB)
    } else if b < KB * KB * KB {
        format!("{:.1} MB", b / (KB * KB))
    } else {
        format!("{:.2} GB", b / (KB * KB * KB))
    }
}

/// What the thumbnail files on disk take: through the running service when
/// there is one, else by looking at `cache_dir`. Scans the folder, so call
/// it when the Settings dialog opens or after Clear, not every frame.
#[must_use]
pub fn cache_usage(service: Option<&ThumbService>, cache_dir: Option<&Path>) -> CacheUsage {
    match (service, cache_dir) {
        (Some(s), _) => s.disk_usage(),
        (None, Some(dir)) => scan_usage(dir),
        (None, None) => CacheUsage::default(),
    }
}

/// The Clear Thumbnail Cache action: empties the memory cache and the files
/// on disk through the service when there is one (it also cancels queued
/// work and starts its counters again), else just the files in `cache_dir`.
/// Returns what was removed from disk and a message for the user.
pub fn clear_cache(
    service: Option<&mut ThumbService>,
    cache_dir: Option<&Path>,
) -> Result<(CacheUsage, String), String> {
    let removed = match (service, cache_dir) {
        (Some(s), _) => s.clear(),
        (None, Some(dir)) => clear_dir(dir),
        (None, None) => Ok(CacheUsage::default()),
    }
    .map_err(|e| format!("Could not clear the thumbnail cache: {e}"))?;
    let message = if removed.files == 0 {
        "The thumbnail cache is empty.".to_owned()
    } else {
        format!(
            "Cleared the thumbnail cache: {} thumbnail{}, {}.",
            removed.files,
            if removed.files == 1 { "" } else { "s" },
            format_bytes(removed.bytes)
        )
    };
    Ok((removed, message))
}

#[cfg(test)]
mod tests;
