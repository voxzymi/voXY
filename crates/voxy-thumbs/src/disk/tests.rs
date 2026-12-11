#![allow(clippy::unwrap_used)]

use std::time::{Duration, SystemTime};

use super::*;

fn thumb(seed: u8, side: u32) -> Thumb {
    // Noisy pixels so PNG compression cannot shrink files to nothing.
    let mut state = u32::from(seed).wrapping_mul(2_654_435_761) | 1;
    let pixels = (0..side * side * 4)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect();
    Thumb {
        width: side,
        height: side,
        pixels,
        approximate: false,
    }
}

#[test]
fn round_trip_and_atomic_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut cache = DiskCache::open(dir.path(), 10 << 20).unwrap().unwrap();
    let t = thumb(1, 8);
    cache.put(ThumbKey(42), &t).unwrap();
    assert_eq!(cache.get(ThumbKey(42)), Some(t));
    assert_eq!(cache.get(ThumbKey(43)), None);
    let path = cache.path_of(ThumbKey(42));
    assert!(path.ends_with(format!(
        "{}/{}.png",
        &ThumbKey(42).hex()[..2],
        ThumbKey(42).hex()
    )));
    // No temporary files left behind.
    let shard = path.parent().unwrap();
    for e in std::fs::read_dir(shard).unwrap() {
        let name = e.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.contains(".tmp"), "{name}");
    }
}

#[test]
fn bound_and_eviction_to_ninety_percent() {
    let dir = tempfile::tempdir().unwrap();
    let one = {
        let mut probe = DiskCache::open(&dir.path().join("probe"), 1 << 30)
            .unwrap()
            .unwrap();
        probe.put(ThumbKey(0), &thumb(0, 16)).unwrap();
        probe.used()
    };
    let limit = one * 10;
    let mut cache = DiskCache::open(dir.path(), limit).unwrap().unwrap();
    let base = SystemTime::now() - Duration::from_secs(1000);
    for i in 0..10u8 {
        cache.put(ThumbKey(u128::from(i)), &thumb(i, 16)).unwrap();
        // Distinct, increasing access times.
        cache
            .entries
            .get_mut(&ThumbKey(u128::from(i)))
            .unwrap()
            .accessed = base + Duration::from_secs(u64::from(i));
    }
    assert!(cache.used() <= limit);
    // Touch key 0: it becomes the newest.
    assert!(cache.get(ThumbKey(0)).is_some());
    cache.put(ThumbKey(100), &thumb(100, 16)).unwrap();
    assert!(cache.used() <= limit / 10 * 9, "{} > 90%", cache.used());
    assert!(cache.contains(ThumbKey(0)), "recently read survives");
    assert!(!cache.contains(ThumbKey(1)), "oldest evicted first");
    assert!(!cache.path_of(ThumbKey(1)).exists());
    assert!(cache.contains(ThumbKey(100)));
}

#[test]
fn reopen_scans_existing_files_and_cleans_up() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut cache = DiskCache::open(dir.path(), 10 << 20).unwrap().unwrap();
        cache.put(ThumbKey(7), &thumb(7, 8)).unwrap();
        cache.put(ThumbKey(8), &thumb(8, 8)).unwrap();
    }
    let old = dir.path().join("v0");
    std::fs::create_dir_all(old.join("ab")).unwrap();
    std::fs::write(old.join("ab/x.png"), b"old").unwrap();
    let other = dir.path().join("notes");
    std::fs::create_dir_all(&other).unwrap();
    let stray = dir
        .path()
        .join(CACHE_FORMAT)
        .join("00")
        .join("junk.png.tmp-1-1");
    std::fs::create_dir_all(stray.parent().unwrap()).unwrap();
    std::fs::write(&stray, b"half").unwrap();

    let mut cache = DiskCache::open(dir.path(), 10 << 20).unwrap().unwrap();
    assert_eq!(cache.len(), 2);
    assert!(cache.used() > 0);
    assert!(cache.get(ThumbKey(7)).is_some());
    assert!(!old.exists(), "older format folder deleted");
    assert!(other.exists(), "unrelated folders kept");
    assert!(!stray.exists(), "temporary file deleted");
    cache.clear().unwrap();
    assert!(cache.is_empty());
    assert_eq!(cache.used(), 0);
    assert_eq!(cache.get(ThumbKey(7)), None);
}

#[test]
fn corrupt_file_is_a_miss_and_is_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let mut cache = DiskCache::open(dir.path(), 10 << 20).unwrap().unwrap();
    cache.put(ThumbKey(5), &thumb(5, 8)).unwrap();
    let path = cache.path_of(ThumbKey(5));
    std::fs::write(&path, b"not a png").unwrap();
    assert_eq!(cache.get(ThumbKey(5)), None);
    assert!(!path.exists());
    assert!(!cache.contains(ThumbKey(5)));
    assert_eq!(cache.used(), 0);
}

#[test]
fn read_hit_touches_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut cache = DiskCache::open(dir.path(), 10 << 20).unwrap().unwrap();
    cache.put(ThumbKey(9), &thumb(9, 8)).unwrap();
    let path = cache.path_of(ThumbKey(9));
    let old = SystemTime::now() - Duration::from_hours(1);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert!(cache.get(ThumbKey(9)).is_some());
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    assert!(modified > old + Duration::from_mins(30));
}

#[test]
fn zero_bound_means_no_disk_cache() {
    let dir = tempfile::tempdir().unwrap();
    assert!(DiskCache::open(dir.path(), 0).unwrap().is_none());
    assert!(!dir.path().join(CACHE_FORMAT).exists());
}

#[test]
fn cache_dir_per_os() {
    use std::ffi::OsString;
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |k: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| OsString::from(*v))
        }
    };
    if cfg!(windows) {
        let e = env(&[("LOCALAPPDATA", r"C:\Users\a\AppData\Local")]);
        assert_eq!(
            cache_dir_with(CacheOs::Windows, &e).unwrap(),
            PathBuf::from(r"C:\Users\a\AppData\Local\voXY\Cache\thumbnails")
        );
        return;
    }
    let e = env(&[("XDG_CACHE_HOME", "/xdg"), ("HOME", "/home/a")]);
    assert_eq!(
        cache_dir_with(CacheOs::Linux, &e).unwrap(),
        PathBuf::from("/xdg/voXY/thumbnails")
    );
    let e = env(&[("XDG_CACHE_HOME", "relative"), ("HOME", "/home/a")]);
    assert_eq!(
        cache_dir_with(CacheOs::Linux, &e).unwrap(),
        PathBuf::from("/home/a/.cache/voXY/thumbnails")
    );
    let e = env(&[("HOME", "/Users/a")]);
    assert_eq!(
        cache_dir_with(CacheOs::Mac, &e).unwrap(),
        PathBuf::from("/Users/a/Library/Caches/voXY/thumbnails")
    );
    let e = env(&[]);
    assert_eq!(cache_dir_with(CacheOs::Linux, &e), None);
    assert_eq!(cache_dir_with(CacheOs::Windows, &e), None);
}

#[test]
fn clear_returns_what_it_removed_and_tolerates_a_missing_folder() {
    let dir = tempfile::tempdir().unwrap();
    let mut cache = DiskCache::open(dir.path(), 10 << 20).unwrap().unwrap();
    cache.put(ThumbKey(1), &thumb(1, 8)).unwrap();
    cache.put(ThumbKey(2), &thumb(2, 8)).unwrap();
    let used = cache.used();
    assert_eq!(
        cache.clear().unwrap(),
        CacheUsage {
            files: 2,
            bytes: used
        }
    );
    assert_eq!(cache.used(), 0);
    assert_eq!(scan_usage(dir.path()), CacheUsage::default());
    // The cache still works afterwards.
    cache.put(ThumbKey(3), &thumb(3, 8)).unwrap();
    assert!(cache.get(ThumbKey(3)).is_some());
    // Someone deleted the folder behind our back.
    std::fs::remove_dir_all(cache.root()).unwrap();
    assert_eq!(cache.clear().unwrap().files, 1);
    assert!(cache.root().is_dir());
}

#[test]
fn clear_dir_removes_only_version_folders() {
    let dir = tempfile::tempdir().unwrap();
    let mut cache = DiskCache::open(dir.path(), 10 << 20).unwrap().unwrap();
    cache.put(ThumbKey(7), &thumb(7, 8)).unwrap();
    let used = cache.used();
    // An old format and a folder that is not ours.
    let old = dir.path().join("v0").join("ab");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("x.png"), b"old").unwrap();
    std::fs::create_dir_all(dir.path().join("keep-me")).unwrap();
    std::fs::write(dir.path().join("note.txt"), b"mine").unwrap();

    let usage = scan_usage(dir.path());
    assert_eq!(usage.files, 2);
    assert_eq!(usage.bytes, used + 3);
    assert_eq!(clear_dir(dir.path()).unwrap(), usage);
    assert_eq!(scan_usage(dir.path()), CacheUsage::default());
    assert!(!dir.path().join("v1").exists() && !dir.path().join("v0").exists());
    assert!(dir.path().join("keep-me").is_dir());
    assert!(dir.path().join("note.txt").is_file());
    // A folder that does not exist is fine.
    assert_eq!(
        clear_dir(&dir.path().join("nope")).unwrap(),
        CacheUsage::default()
    );
}
