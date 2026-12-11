//! What a thumbnail shows ([`ThumbSpec`]) and the cache key of its pixels
//! ([`ThumbKey`], design note §8).
//!
//! The key covers every input that changes the picture: the source file's
//! fingerprint (content hash, size, modification time), the composition and
//! every composition it nests, the effects and plugins they use, the working
//! space, the size bucket, the time and the renderer version. Any change
//! gives a new key; old cache files simply age out. Undoing an edit gives
//! the old key back, so the old file is found again.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use voxy_core::{
    Asset, AssetId, AssetKind, CompId, Composition, Document, EffectTypeId, LayerKind, Time, Value,
};

use crate::fnv::Fnv128;

/// Bumped whenever the key layout changes. Disk files live under a folder
/// named after [`crate::disk::CACHE_FORMAT`], which is separate.
pub const KEY_VERSION: u32 = 1;

/// Number of hover-scrub positions across an item's duration (§6, Q5).
pub const SCRUB_POSITIONS: u8 = 16;

/// What a thumbnail is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ThumbSource {
    /// Footage: a still image or a video.
    Asset(AssetId),
    /// A composition, rendered through the normal pipeline.
    Comp(CompId),
}

/// Which moment of the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ThumbTime {
    /// The grid picture: the work-area start for a composition (Q3), a
    /// little way into a video (Q2), the image itself for a still.
    Poster,
    /// An exact time (the info header's current time).
    At(Time),
    /// One of [`SCRUB_POSITIONS`] positions across the duration (hover
    /// scrub, §6).
    Scrub(u8),
}

/// Long edge of a thumbnail in physical pixels (§3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SizeBucket {
    Small,
    Medium,
    Large,
}

impl SizeBucket {
    pub const ALL: [SizeBucket; 3] = [SizeBucket::Small, SizeBucket::Medium, SizeBucket::Large];

    pub fn long_edge(self) -> u32 {
        match self {
            SizeBucket::Small => 96,
            SizeBucket::Medium => 192,
            SizeBucket::Large => 320,
        }
    }

    /// The smallest bucket at least `physical_px` long (the largest when
    /// none is).
    pub fn for_pixels(physical_px: f32) -> SizeBucket {
        SizeBucket::ALL
            .into_iter()
            .find(|b| b.long_edge() as f32 >= physical_px)
            .unwrap_or(SizeBucket::Large)
    }

    /// Output size for a `width` × `height` source, long edge fitted to the
    /// bucket, never zero.
    pub fn fit(self, width: u32, height: u32) -> (u32, u32) {
        let long = width.max(height).max(1);
        let s = f64::from(self.long_edge()) / f64::from(long);
        let d = |v: u32| ((f64::from(v) * s).round() as u32).max(1);
        (d(width), d(height))
    }

    /// The render scale that fits a `width` × `height` source.
    pub fn scale(self, width: u32, height: u32) -> f64 {
        f64::from(self.long_edge()) / f64::from(width.max(height).max(1))
    }

    fn tag(self) -> u8 {
        match self {
            SizeBucket::Small => 0,
            SizeBucket::Medium => 1,
            SizeBucket::Large => 2,
        }
    }
}

/// One thumbnail request: source, moment and size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ThumbSpec {
    pub source: ThumbSource,
    pub time: ThumbTime,
    pub size: SizeBucket,
}

impl ThumbSpec {
    pub fn poster(source: ThumbSource, size: SizeBucket) -> Self {
        ThumbSpec {
            source,
            time: ThumbTime::Poster,
            size,
        }
    }
}

/// 128-bit cache key of a thumbnail's pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ThumbKey(pub u128);

impl ThumbKey {
    /// 32 lowercase hex digits.
    pub fn hex(self) -> String {
        format!("{:032x}", self.0)
    }
}

impl std::fmt::Display for ThumbKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

/// Size and modification time of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileStamp {
    pub size: u64,
    /// Nanoseconds since the Unix epoch (0 when unknown or earlier).
    pub modified_ns: u128,
}

impl FileStamp {
    pub fn from_metadata(m: &std::fs::Metadata) -> FileStamp {
        let modified_ns = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        FileStamp {
            size: m.len(),
            modified_ns,
        }
    }

    /// Stats `path`; `None` when it is not a readable file.
    pub fn of(path: &Path) -> Option<FileStamp> {
        let m = std::fs::metadata(path).ok()?;
        m.is_file().then(|| FileStamp::from_metadata(&m))
    }
}

/// Identity of an OpenFX plugin binary, so an update gives new keys.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PluginStamp {
    pub version: String,
    pub binary_modified_ns: u128,
}

/// Everything a key needs besides the spec. The two callbacks keep file
/// system and plugin lookups out of this module (and injectable in tests).
pub struct KeyContext<'a> {
    pub doc: &'a Document,
    /// Directory of the `.voxy` file, for relative asset paths.
    pub project_dir: Option<&'a Path>,
    /// Stamp of a media file; `None` when it is missing.
    pub stamp: &'a dyn Fn(&Path) -> Option<FileStamp>,
    /// Stamp of the plugin behind an external effect; `None` for built-ins.
    pub plugin: &'a dyn Fn(&EffectTypeId) -> Option<PluginStamp>,
}

impl std::fmt::Debug for KeyContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyContext")
            .field("project_dir", &self.project_dir)
            .finish_non_exhaustive()
    }
}

/// Why no key (and so no thumbnail) exists.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    #[error("the item no longer exists")]
    NoSource,
    #[error("media is missing: {}", .0.display())]
    Missing(PathBuf),
    #[error("this kind of item has no thumbnail")]
    Unsupported,
}

/// A key and the source time it was computed for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resolved {
    pub key: ThumbKey,
    /// Composition time, or source time for footage.
    pub time: Time,
    /// Whether the picture may use the nearest keyframe (scrub) instead of
    /// the exact frame.
    pub snap: bool,
}

/// The video poster time (Q2): min(1 s, 10% of the duration); frame 0 for
/// unknown lengths and clips under one frame.
pub fn video_poster_time(asset: &Asset) -> Time {
    let Some(duration) = asset.duration else {
        return Time::ZERO;
    };
    let frame = asset.frame_rate.map_or(Time::ZERO, |r| r.frame_to_time(1));
    if duration <= frame {
        return Time::ZERO;
    }
    Time(Time::from_secs(1).0.min(duration.0 / 10))
}

fn scrub_time(duration: Time, index: u8) -> Time {
    let i = i64::from(index.min(SCRUB_POSITIONS - 1));
    Time(duration.0.max(0) / i64::from(SCRUB_POSITIONS) * i)
}

/// The source time `spec` shows, or `None` when its source is gone.
pub fn resolve_time(doc: &Document, spec: &ThumbSpec) -> Option<Time> {
    match spec.source {
        ThumbSource::Comp(id) => {
            let c = doc.comp(id)?;
            Some(match spec.time {
                ThumbTime::Poster => c.work_area.map_or(Time::ZERO, |w| w.start),
                ThumbTime::At(t) => t,
                ThumbTime::Scrub(i) => scrub_time(c.duration, i),
            })
        }
        ThumbSource::Asset(id) => {
            let a = doc.assets.get(id)?;
            Some(match (a.kind, spec.time) {
                (AssetKind::Video, ThumbTime::Poster) => video_poster_time(a),
                (AssetKind::Video, ThumbTime::At(t)) => t,
                (AssetKind::Video, ThumbTime::Scrub(i)) => {
                    scrub_time(a.duration.unwrap_or(Time::ZERO), i)
                }
                _ => Time::ZERO,
            })
        }
    }
}

/// The cache key of `spec` in `ctx`.
pub fn thumb_key(spec: &ThumbSpec, ctx: &KeyContext<'_>) -> Result<Resolved, KeyError> {
    thumb_key_with(spec, ctx, voxy_render::RENDERER_VERSION)
}

pub(crate) fn thumb_key_with(
    spec: &ThumbSpec,
    ctx: &KeyContext<'_>,
    renderer_version: u32,
) -> Result<Resolved, KeyError> {
    let time = resolve_time(ctx.doc, spec).ok_or(KeyError::NoSource)?;
    let snap = matches!(spec.time, ThumbTime::Scrub(_));
    let mut h = Fnv128::new();
    h.u32(KEY_VERSION);
    h.u32(renderer_version);
    h.u8(spec.size.tag());
    h.i64(time.flicks());
    h.u8(u8::from(snap));
    h.str(&json_string(&ctx.doc.meta.working_space));
    match spec.source {
        ThumbSource::Asset(id) => {
            let asset = ctx.doc.assets.get(id).ok_or(KeyError::NoSource)?;
            if asset.kind == AssetKind::Lut {
                return Err(KeyError::Unsupported);
            }
            let path = asset.resolve(ctx.project_dir);
            let stamp = (ctx.stamp)(&path).ok_or_else(|| KeyError::Missing(path.clone()))?;
            h.u8(b'F');
            write_asset(&mut h, asset, &path, Some(stamp));
        }
        ThumbSource::Comp(id) => {
            ctx.doc.comp(id).ok_or(KeyError::NoSource)?;
            h.u8(b'C');
            h.u64(id.0);
            write_comp_closure(&mut h, ctx, id);
        }
    }
    Ok(Resolved {
        key: ThumbKey(h.finish()),
        time,
        snap,
    })
}

fn json_string<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

fn write_asset(h: &mut Fnv128, asset: &Asset, path: &Path, stamp: Option<FileStamp>) {
    h.str(asset.kind.label());
    if let Some(c) = &asset.content_hash {
        h.u8(1);
        h.str(&c.algo);
        h.u64(c.size);
        h.str(&c.digest);
    } else {
        // No content hash yet: the resolved path stands in (§8).
        h.u8(0);
        h.str(&path.to_string_lossy());
    }
    h.option(stamp, |h, s| {
        h.u64(s.size);
        h.u128(s.modified_ns);
    });
    h.option(asset.frame_rate, |h, r| {
        h.u32(r.num());
        h.u32(r.den());
    });
}

/// What a composition reaches: itself, nested compositions, assets and
/// effect types, each in a stable order.
#[derive(Default)]
struct Closure {
    comps: BTreeSet<CompId>,
    assets: BTreeSet<AssetId>,
    effects: BTreeSet<String>,
}

fn collect(doc: &Document, id: CompId, out: &mut Closure) {
    if !out.comps.insert(id) {
        return; // already visited (also stops cycles)
    }
    let Some(comp) = doc.comp(id) else { return };
    for layer in &comp.layers {
        match &layer.kind {
            LayerKind::Image { asset } | LayerKind::Video { asset } => {
                out.assets.insert(*asset);
            }
            LayerKind::Precomp { comp, .. } => collect(doc, *comp, out),
            _ => {}
        }
        for fx in &layer.effects {
            out.effects.insert(fx.type_id.as_str().to_owned());
            for p in &fx.params {
                // Asset parameters (LUT files) are not animatable.
                if let Value::Asset(Some(a)) = p.value_at(Time::ZERO) {
                    out.assets.insert(a);
                }
            }
        }
    }
}

/// Canonical bytes of a composition: its JSON form (ordered maps, exact
/// floats) without the parts that never change the picture (names, folder,
/// viewport preview resolution).
pub(crate) fn canonical_comp_bytes(comp: &Composition) -> Vec<u8> {
    let Ok(mut v) = serde_json::to_value(comp) else {
        return Vec::new();
    };
    if let Some(obj) = v.as_object_mut() {
        obj.remove("name");
        obj.remove("folder");
        obj.remove("preview_resolution");
        if let Some(layers) = obj.get_mut("layers").and_then(|l| l.as_array_mut()) {
            for layer in layers {
                if let Some(l) = layer.as_object_mut() {
                    l.remove("name");
                }
            }
        }
    }
    serde_json::to_vec(&v).unwrap_or_default()
}

fn write_comp_closure(h: &mut Fnv128, ctx: &KeyContext<'_>, root: CompId) {
    let mut closure = Closure::default();
    collect(ctx.doc, root, &mut closure);
    h.u64(closure.comps.len() as u64);
    for id in &closure.comps {
        h.u64(id.0);
        match ctx.doc.comp(*id) {
            Some(c) => h.bytes(&canonical_comp_bytes(c)),
            None => h.u8(0),
        }
    }
    h.u64(closure.assets.len() as u64);
    for id in &closure.assets {
        h.u64(id.0);
        match ctx.doc.assets.get(*id) {
            Some(a) => {
                let path = a.resolve(ctx.project_dir);
                let stamp = (ctx.stamp)(&path);
                h.u8(1);
                write_asset(h, a, &path, stamp);
            }
            None => h.u8(0),
        }
    }
    h.u64(closure.effects.len() as u64);
    for ty in &closure.effects {
        h.str(ty);
        let stamp = (ctx.plugin)(&EffectTypeId::new(ty));
        h.option(stamp.as_ref(), |h, s| {
            h.str(&s.version);
            h.u128(s.binary_modified_ns);
        });
    }
}

#[cfg(test)]
mod tests;
