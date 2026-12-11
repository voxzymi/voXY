#![allow(clippy::unwrap_used)]

use super::*;

fn parse(json: &str) -> ThumbSettings {
    serde_json::from_str(json).unwrap()
}

#[test]
fn defaults_follow_the_design_note() {
    let d = ThumbSettings::default();
    assert!(d.enabled && d.hover_scrub && d.include_openfx);
    assert_eq!((d.memory_mb, d.disk_mb), (128, 512));
    assert_eq!(
        parse("{}"),
        d,
        "a missing section or keys give the defaults"
    );
    assert_eq!(JOB_TIME_LIMIT, Duration::from_secs(2));
}

#[test]
fn out_of_range_numbers_are_clamped_when_loaded() {
    let s = parse(r#"{"memory_mb": 1, "disk_mb": 100000}"#);
    assert_eq!((s.memory_mb, s.disk_mb), (MIN_MEMORY_MB, MAX_DISK_MB));
    let s = parse(r#"{"memory_mb": 99999, "disk_mb": -5}"#);
    assert_eq!((s.memory_mb, s.disk_mb), (MAX_MEMORY_MB, 0));
    // Edges are kept as they are; 0 disk is "no disk cache".
    let s = parse(r#"{"memory_mb": 32, "disk_mb": 0}"#);
    assert_eq!((s.memory_mb, s.disk_mb), (32, 0));
}

#[test]
fn a_bad_value_only_resets_itself() {
    let s =
        parse(r#"{"enabled": "yes", "memory_mb": "lots", "disk_mb": 64, "hover_scrub": false}"#);
    assert!(s.enabled, "wrong type: default");
    assert_eq!(s.memory_mb, DEFAULT_MEMORY_MB);
    assert_eq!(s.disk_mb, 64, "the good keys are kept");
    assert!(!s.hover_scrub);
}

#[test]
fn unknown_keys_are_ignored() {
    let s = parse(r#"{"future_option": 3, "disk_mb": 256}"#);
    assert_eq!(s.disk_mb, 256);
}

#[test]
fn clamping_in_memory_values_and_conversion_to_prefs() {
    let s = ThumbSettings {
        enabled: false,
        hover_scrub: false,
        include_openfx: false,
        memory_mb: 5,
        disk_mb: 1_000_000,
    };
    assert_eq!(s.clamped().memory_mb, MIN_MEMORY_MB);
    let dir = PathBuf::from("/cache/thumbnails");
    let p = s.to_prefs(Some(dir.clone()));
    assert!(!p.enabled && !p.hover_scrub && !p.include_openfx);
    assert_eq!(p.memory_bytes, u64::from(MIN_MEMORY_MB) << 20);
    assert_eq!(p.disk_bytes, u64::from(MAX_DISK_MB) << 20);
    assert_eq!(p.cache_dir, Some(dir));

    let p = ThumbSettings::default().to_prefs(None);
    assert!(p.enabled);
    assert_eq!((p.memory_bytes, p.disk_bytes), (128 << 20, 512 << 20));
    assert_eq!(p.cache_dir, None);
}

#[test]
fn the_default_settings_make_the_default_service_prefs() {
    let dir = Some(PathBuf::from("/x"));
    let from_settings = ThumbSettings::default().to_prefs(dir.clone());
    let plain = ThumbPrefs {
        cache_dir: dir,
        ..ThumbPrefs::default()
    };
    assert_eq!(from_settings, plain);
}

#[test]
fn byte_counts_read_well() {
    assert_eq!(format_bytes(0), "0 bytes");
    assert_eq!(format_bytes(1536), "1.5 KB");
    assert_eq!(format_bytes(5 << 20), "5.0 MB");
    assert_eq!(format_bytes(3 << 30), "3.00 GB");
}
