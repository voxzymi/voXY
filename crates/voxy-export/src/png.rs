//! PNG sequence output: one straight-alpha RGBA8 PNG per frame.
//!
//! Each frame is written to a hidden temporary file in the output folder
//! and renamed into place only once it is complete, so a cancel, a crash or
//! a full disk never leaves a half-written frame under a real frame name.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use image::ImageEncoder;
use image::codecs::png::PngEncoder;
use voxy_render::RgbaImage;

use crate::error::write_error;
use crate::job::FrameSink;
use crate::naming::NamePattern;
use crate::{ExportError, FrameRange};

/// Where and how a PNG sequence is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PngSettings {
    pub folder: PathBuf,
    /// File name pattern, see [`NamePattern`].
    pub pattern: String,
    /// The number in the first file's name; later files count up from it.
    pub start_number: u64,
    /// Replace files that already exist. Off by default.
    pub overwrite: bool,
}

/// Largest start number, so that numbers stay well inside `u64` and the
/// file names stay readable.
pub const MAX_START_NUMBER: u64 = 9_999_999_999;

/// A PNG sequence being written.
#[derive(Debug)]
pub struct PngSequence {
    folder: PathBuf,
    pattern: NamePattern,
    start_number: u64,
    overwrite: bool,
    /// The temporary file of the frame being written, removed on failure.
    temp: Option<PathBuf>,
    /// Test hook: fail with this error kind after writing part of frame
    /// `fail_at.0`.
    #[cfg(test)]
    fail_at: Option<(u64, io::ErrorKind)>,
}

impl PngSequence {
    /// Checks `settings` for a sequence of `frames.len()` frames: the folder
    /// exists and is writable, the pattern is valid, and (unless overwriting
    /// is on) no file would be replaced.
    pub fn prepare(settings: &PngSettings, frames: FrameRange) -> Result<Self, ExportError> {
        let pattern = NamePattern::parse(&settings.pattern, "png")?;
        if settings.start_number > MAX_START_NUMBER {
            return Err(ExportError::Invalid(format!(
                "The start number must be at most {MAX_START_NUMBER}."
            )));
        }
        check_folder(&settings.folder)?;
        let seq = PngSequence {
            folder: settings.folder.clone(),
            pattern,
            start_number: settings.start_number,
            overwrite: settings.overwrite,
            temp: None,
            #[cfg(test)]
            fail_at: None,
        };
        if !seq.overwrite {
            let mut count = 0u64;
            let mut first = None;
            for i in 0..frames.len() {
                let path = seq.path(i);
                if fs::symlink_metadata(&path).is_ok() {
                    count += 1;
                    first.get_or_insert_with(|| seq.file_name(i));
                }
            }
            if let Some(first) = first {
                return Err(ExportError::WouldOverwrite { count, first });
            }
        }
        Ok(seq)
    }

    /// The file name of the frame at position `index` in the range.
    pub fn file_name(&self, index: u64) -> String {
        self.pattern.file_name(self.start_number + index)
    }

    /// The full path of the frame at position `index` in the range.
    pub fn path(&self, index: u64) -> PathBuf {
        self.folder.join(self.file_name(index))
    }

    fn temp_path(&self, index: u64) -> PathBuf {
        self.folder
            .join(format!(".{}.voxy-partial", self.file_name(index)))
    }

    #[allow(clippy::unused_self, reason = "self carries a test-only failure hook")]
    fn encode(&self, file: File, index: u64, image: &RgbaImage) -> io::Result<()> {
        let mut out = BufWriter::new(file);
        #[cfg(test)]
        if let Some((at, kind)) = self.fail_at
            && at == index
        {
            out.write_all(b"\x89PNG partial")?;
            out.flush()?;
            return Err(io::Error::from(kind));
        }
        #[cfg(not(test))]
        let _ = index;
        PngEncoder::new(&mut out)
            .write_image(
                &image.pixels,
                image.width,
                image.height,
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| match e {
                image::ImageError::IoError(e) => e,
                other => io::Error::other(other.to_string()),
            })?;
        out.flush()?;
        out.into_inner().map_err(io::IntoInnerError::into_error)?;
        Ok(())
    }
}

impl FrameSink for PngSequence {
    fn write(&mut self, index: u64, image: &RgbaImage) -> Result<(), ExportError> {
        let target = self.path(index);
        let temp = self.temp_path(index);
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temp)
            .map_err(|e| write_error(&target, &e))?;
        self.temp = Some(temp.clone());
        self.encode(file, index, image)
            .map_err(|e| write_error(&target, &e))?;
        if !self.overwrite && fs::symlink_metadata(&target).is_ok() {
            // Something created the file after the check at the start.
            return Err(ExportError::WouldOverwrite {
                count: 1,
                first: self.file_name(index),
            });
        }
        fs::rename(&temp, &target).map_err(|e| write_error(&target, &e))?;
        self.temp = None;
        Ok(())
    }

    fn abort(&mut self) {
        if let Some(temp) = self.temp.take() {
            let _ = fs::remove_file(temp);
        }
    }
}

impl Drop for PngSequence {
    fn drop(&mut self) {
        self.abort();
    }
}

/// The folder exists, is a folder, and a file can be created in it.
pub fn check_folder(folder: &Path) -> Result<(), ExportError> {
    if folder.as_os_str().is_empty() {
        return Err(ExportError::Invalid("Choose an output folder.".to_owned()));
    }
    match fs::metadata(folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(ExportError::FolderMissing(folder.to_path_buf()));
        }
        Err(e) => {
            return Err(ExportError::Unwritable {
                path: folder.to_path_buf(),
                reason: e.to_string(),
            });
        }
        Ok(m) if !m.is_dir() => return Err(ExportError::NotAFolder(folder.to_path_buf())),
        Ok(_) => {}
    }
    let probe = folder.join(format!(".voxy-write-test-{}", std::process::id()));
    match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(f) => {
            drop(f);
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            // A leftover from an earlier crash: the folder is writable
            // enough to have created it.
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(e) => Err(match write_error(&probe, &e) {
            ExportError::Write { reason, .. } => ExportError::Unwritable {
                path: folder.to_path_buf(),
                reason,
            },
            other => other,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(seed: u8) -> RgbaImage {
        RgbaImage {
            width: 3,
            height: 2,
            pixels: (0..24).map(|i| seed.wrapping_add(i)).collect(),
        }
    }

    fn settings(dir: &Path) -> PngSettings {
        PngSettings {
            folder: dir.to_path_buf(),
            pattern: "f_###.png".to_owned(),
            start_number: 1,
            overwrite: false,
        }
    }

    fn range(n: i64) -> FrameRange {
        FrameRange {
            first: 10,
            last: 10 + n - 1,
        }
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn frames_are_written_as_straight_rgba_pngs() {
        let dir = tempfile::tempdir().unwrap();
        let mut seq = PngSequence::prepare(&settings(dir.path()), range(2)).unwrap();
        seq.write(0, &image(0)).unwrap();
        seq.write(1, &image(100)).unwrap();
        seq.finish().unwrap();
        assert_eq!(files(dir.path()), ["f_001.png", "f_002.png"]);
        let back = image::open(dir.path().join("f_002.png")).unwrap();
        assert_eq!(back.color(), image::ColorType::Rgba8);
        assert_eq!(back.into_rgba8().into_raw(), image(100).pixels);
    }

    #[test]
    fn existing_files_are_protected_unless_overwrite_is_on() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("f_002.png"), b"keep me").unwrap();
        fs::write(dir.path().join("f_003.png"), b"keep me").unwrap();
        let e = PngSequence::prepare(&settings(dir.path()), range(3)).unwrap_err();
        assert!(
            matches!(&e, ExportError::WouldOverwrite { count: 2, first } if first == "f_002.png"),
            "{e}"
        );
        // A range that misses them is fine.
        assert!(PngSequence::prepare(&settings(dir.path()), range(1)).is_ok());
        let mut s = settings(dir.path());
        s.overwrite = true;
        let mut seq = PngSequence::prepare(&s, range(3)).unwrap();
        seq.write(1, &image(1)).unwrap();
        assert_ne!(fs::read(dir.path().join("f_002.png")).unwrap(), b"keep me");
    }

    #[test]
    fn folder_problems_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = settings(&dir.path().join("missing"));
        assert!(matches!(
            PngSequence::prepare(&s, range(1)),
            Err(ExportError::FolderMissing(_))
        ));
        let file = dir.path().join("a_file");
        fs::write(&file, b"x").unwrap();
        s.folder = file;
        assert!(matches!(
            PngSequence::prepare(&s, range(1)),
            Err(ExportError::NotAFolder(_))
        ));
        s.folder = PathBuf::new();
        assert!(matches!(
            PngSequence::prepare(&s, range(1)),
            Err(ExportError::Invalid(_))
        ));
        s = settings(dir.path());
        s.start_number = MAX_START_NUMBER + 1;
        assert!(PngSequence::prepare(&s, range(1)).is_err());
        s.start_number = 0;
        s.pattern = "no_hashes".to_owned();
        assert!(PngSequence::prepare(&s, range(1)).is_err());
        // The probe file is cleaned up.
        assert_eq!(files(dir.path()), ["a_file"]);
    }

    #[test]
    fn a_failed_write_leaves_no_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut seq = PngSequence::prepare(&settings(dir.path()), range(3)).unwrap();
        seq.write(0, &image(0)).unwrap();
        seq.fail_at = Some((1, io::ErrorKind::StorageFull));
        let e = seq.write(1, &image(1)).unwrap_err();
        assert!(matches!(e, ExportError::DiskFull(_)), "{e}");
        assert!(e.to_string().contains("f_002.png"));
        seq.abort();
        assert_eq!(files(dir.path()), ["f_001.png"]);
    }
}
