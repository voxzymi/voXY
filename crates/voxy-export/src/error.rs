//! Export errors, worded for the person exporting.

use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    /// A setting is out of range or malformed; the text says which.
    #[error("{0}")]
    Invalid(String),
    #[error("The output folder {} does not exist.", .0.display())]
    FolderMissing(PathBuf),
    #[error("{} is not a folder.", .0.display())]
    NotAFolder(PathBuf),
    #[error("Cannot write to {}: {reason}. Choose another folder.", path.display())]
    Unwritable { path: PathBuf, reason: String },
    #[error(
        "{count} file(s) would be replaced, starting with {first}. \
         Turn on “Replace existing files”, or choose another folder or name."
    )]
    WouldOverwrite { count: u64, first: String },
    #[error(
        "The disk is full while writing {}. Free some space or choose another \
         folder; the frames written so far are kept.",
        .0.display()
    )]
    DiskFull(PathBuf),
    #[error("Could not write {}: {reason}", path.display())]
    Write { path: PathBuf, reason: String },
    #[error("The composition to export no longer exists.")]
    NoComposition,
    #[error(
        "The output size {width}×{height} is larger than this GPU allows \
         ({max} pixels per side). Choose a smaller size."
    )]
    TooLarge { width: u32, height: u32, max: u32 },
    #[error("Frame {frame} could not be rendered: {reason}")]
    Render { frame: i64, reason: String },
    #[error("Frame {frame} could not be exported: {reason}")]
    Video { frame: i64, reason: String },
    #[error("The export stopped unexpectedly: {0}")]
    Crashed(String),
}

/// Turns an I/O error while writing `path` into the message the user sees.
/// A full disk and a read-only or forbidden folder get their own wording.
pub fn write_error(path: &Path, err: &io::Error) -> ExportError {
    match err.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            ExportError::DiskFull(path.to_path_buf())
        }
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            ExportError::Unwritable {
                path: path.parent().unwrap_or(path).to_path_buf(),
                reason: match err.kind() {
                    io::ErrorKind::ReadOnlyFilesystem => "the disk is read-only".to_owned(),
                    _ => "permission denied".to_owned(),
                },
            }
        }
        _ => ExportError::Write {
            path: path.to_path_buf(),
            reason: err.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn io_errors_get_clear_messages() {
        let p = Path::new("/out/f_00001.png");
        let full = write_error(p, &io::Error::from(io::ErrorKind::StorageFull));
        assert!(matches!(full, ExportError::DiskFull(_)));
        assert!(full.to_string().contains("disk is full"));
        let quota = write_error(p, &io::Error::from(io::ErrorKind::QuotaExceeded));
        assert!(matches!(quota, ExportError::DiskFull(_)));
        let denied = write_error(p, &io::Error::from(io::ErrorKind::PermissionDenied));
        assert!(
            matches!(&denied, ExportError::Unwritable { path, .. } if path == Path::new("/out"))
        );
        assert!(denied.to_string().contains("permission denied"));
        let ro = write_error(p, &io::Error::from(io::ErrorKind::ReadOnlyFilesystem));
        assert!(ro.to_string().contains("read-only"));
        let other = write_error(p, &io::Error::other("boom"));
        assert!(other.to_string().contains("boom"));
    }
}
