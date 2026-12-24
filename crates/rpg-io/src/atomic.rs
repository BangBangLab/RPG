//! Crash-safe atomic file writes with external-modification conflict checks.

use crate::backing::PdfBacking;
use crate::error::IoError;
use std::fs::{self, Metadata};
use std::io::Write;
use std::path::Path;
use std::time::UNIX_EPOCH;
use tempfile::NamedTempFile;

/// Lightweight file state fingerprint used to detect concurrent external edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    /// File length in bytes.
    pub len: u64,
    /// Last-modified timestamp in nanoseconds since Unix epoch (when supported).
    pub modified_ns: Option<u128>,
}

impl FileStamp {
    /// Construct from already-fetched file metadata.
    #[must_use]
    pub fn from_metadata(meta: &Metadata) -> Self {
        let modified_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos());
        Self {
            len: meta.len(),
            modified_ns,
        }
    }

    /// Read stamp from disk, returning `None` if the path does not exist.
    #[must_use]
    pub fn read(path: &Path) -> Option<Self> {
        fs::metadata(path).ok().map(|m| Self::from_metadata(&m))
    }
}

/// Atomically write content to `path` via a same-directory temporary file + `sync_all`.
///
/// If `expected` is `Some(stamp)`, checks that the current on-disk file still matches
/// before replacing it.
pub fn atomic_write(
    path: &Path,
    expected: Option<FileStamp>,
    write_fn: impl FnOnce(&mut dyn Write) -> Result<(), IoError>,
) -> Result<FileStamp, IoError> {
    if let Some(expected_stamp) = expected {
        let current = FileStamp::read(path);
        if current != Some(expected_stamp) {
            return Err(IoError::ExternalModification(path.to_path_buf()));
        }
    }

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        fs::create_dir_all(parent).map_err(|source| IoError::Fs {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let mut tmp = NamedTempFile::new_in(parent).map_err(|source| IoError::Fs {
        path: parent.to_path_buf(),
        source,
    })?;
    write_fn(tmp.as_file_mut())?;
    tmp.as_file_mut().flush()?;
    tmp.as_file_mut().sync_all()?;

    let persisted = tmp.persist(path).map_err(|e| IoError::Fs {
        path: path.to_path_buf(),
        source: e.error,
    })?;
    let meta = persisted.metadata().map_err(|source| IoError::Fs {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(FileStamp::from_metadata(&meta))
}

/// Atomically materialize an incremental PDF save by streaming `base` in 1 MiB
/// chunks and appending `incremental_tail` without duplicating `base` in heap RAM.
pub fn atomic_append_copy(
    base: &PdfBacking,
    dst: &Path,
    expected: Option<FileStamp>,
    incremental_tail: &[u8],
) -> Result<FileStamp, IoError> {
    atomic_write(dst, expected, |out| {
        base.stream_to(out)?;
        out.write_all(incremental_tail)?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_detects_external_modification() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("doc.pdf");
        let stamp1 = atomic_write(&target, None, |w| {
            w.write_all(b"%PDF-1.7\nhello\n%%EOF\n")?;
            Ok(())
        })
        .unwrap();

        // Mutate externally
        fs::write(&target, b"%PDF-1.7\nchanged externally!!\n%%EOF\n").unwrap();

        let err = atomic_write(&target, Some(stamp1), |w| {
            w.write_all(b"overwrite")?;
            Ok(())
        });
        assert!(matches!(err, Err(IoError::ExternalModification(_))));
    }
}
