//! Unified PDF byte backing selecting automatically between heap snapshot,
//! read-only memory map (for multi-gigabyte files), and pure-safe paged disk.

use crate::atomic::FileStamp;
use crate::error::IoError;
use crate::mmap::MappedFile;
use crate::paged::PagedFile;
use rpg_model::ResourceLimits;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Caller policy controlling how a PDF file is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OpenPolicy {
    /// Load files `<= limits.mmap_threshold_bytes` into heap RAM; use audited
    /// read-only mmap above that threshold on 64-bit platforms.
    #[default]
    Auto,
    /// Always copy into heap memory.
    ForceMemory,
    /// Prefer read-only memory mapping regardless of file size.
    ForceMmap,
    /// Never invoke `mmap`; use pure-safe paged disk IO.
    SafePaged,
}

/// Active storage mode chosen when opening a PDF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackingMode {
    /// Immutable heap byte buffer.
    Memory,
    /// Zero-copy read-only OS memory map.
    Mmap,
    /// Pure-safe LRU paged file handle.
    SafePaged,
}

/// Contiguous byte backing compatible with `hayro_syntax::PdfData` (`Arc<dyn AsRef<[u8]> + Send + Sync>`).
#[derive(Debug)]
pub enum SharedSlice {
    /// Owned heap buffer.
    Memory(Vec<u8>),
    /// Zero-copy read-only memory mapping.
    Mapped(MappedFile),
}

impl AsRef<[u8]> for SharedSlice {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Memory(v) => v.as_slice(),
            Self::Mapped(m) => m.as_ref(),
        }
    }
}

/// Cheaply cloneable contiguous slice wrapper for zero-copy PDF parsers.
#[derive(Debug, Clone)]
pub struct SharedBytes(Arc<SharedSlice>);

impl SharedBytes {
    /// Create from an owned byte vector.
    #[must_use]
    pub fn from_vec(bytes: Vec<u8>) -> Self {
        Self(Arc::new(SharedSlice::Memory(bytes)))
    }

    /// Expose the inner `Arc<SharedSlice>` for zero-copy conversion into `PdfData`.
    #[must_use]
    pub fn into_arc(self) -> Arc<SharedSlice> {
        self.0
    }

    /// Underlying byte slice.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_ref().as_ref()
    }
}

impl AsRef<[u8]> for SharedBytes {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

#[derive(Debug, Clone)]
enum Storage {
    Shared(SharedBytes, BackingMode),
    Paged(Arc<PagedFile>),
}

/// Immutable, cloneable backing for an opened PDF file or in-memory buffer.
#[derive(Debug, Clone)]
pub struct PdfBacking {
    storage: Storage,
    len: u64,
    path: Option<PathBuf>,
    stamp: Option<FileStamp>,
}

impl PdfBacking {
    /// Open a PDF file from disk according to `policy` and `limits`.
    pub fn open(path: &Path, policy: OpenPolicy, limits: &ResourceLimits) -> Result<Self, IoError> {
        let meta = fs::metadata(path).map_err(|source| IoError::Fs {
            path: path.to_path_buf(),
            source,
        })?;
        if !meta.is_file() {
            return Err(IoError::InvalidFile {
                path: path.to_path_buf(),
                reason: "path is not a regular file".to_owned(),
            });
        }
        let len = meta.len();
        if len == 0 {
            return Err(IoError::InvalidFile {
                path: path.to_path_buf(),
                reason: "PDF file is empty".to_owned(),
            });
        }
        let stamp = FileStamp::from_metadata(&meta);
        let use_mmap = match policy {
            OpenPolicy::Auto => {
                cfg!(target_pointer_width = "64") && len > limits.mmap_threshold_bytes
            }
            OpenPolicy::ForceMmap => cfg!(target_pointer_width = "64"),
            OpenPolicy::ForceMemory | OpenPolicy::SafePaged => false,
        };

        let storage = if policy == OpenPolicy::SafePaged {
            Storage::Paged(Arc::new(PagedFile::open(path)?))
        } else if use_mmap {
            let mapped = MappedFile::open(path)?;
            Storage::Shared(
                SharedBytes(Arc::new(SharedSlice::Mapped(mapped))),
                BackingMode::Mmap,
            )
        } else {
            let bytes = fs::read(path).map_err(|source| IoError::Fs {
                path: path.to_path_buf(),
                source,
            })?;
            Storage::Shared(SharedBytes::from_vec(bytes), BackingMode::Memory)
        };

        Ok(Self {
            storage,
            len,
            path: Some(path.to_path_buf()),
            stamp: Some(stamp),
        })
    }

    /// Wrap an in-memory PDF byte buffer (e.g., synthetic tests or stdin).
    #[must_use]
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        let len = bytes.len() as u64;
        Self {
            storage: Storage::Shared(SharedBytes::from_vec(bytes), BackingMode::Memory),
            len,
            path: None,
            stamp: None,
        }
    }

    /// Total byte length.
    #[must_use]
    pub const fn len(&self) -> u64 {
        self.len
    }

    /// Returns `true` if length is 0.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Active IO strategy used for this backing.
    #[must_use]
    pub fn mode(&self) -> BackingMode {
        match &self.storage {
            Storage::Shared(_, mode) => *mode,
            Storage::Paged(_) => BackingMode::SafePaged,
        }
    }

    /// Source file path, if opened from disk.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// File metadata stamp recorded when opened from disk.
    #[must_use]
    pub const fn stamp(&self) -> Option<FileStamp> {
        self.stamp
    }

    /// Obtain a zero-copy [`SharedBytes`] handle for `hayro-syntax`.
    /// For `SafePaged` backings, this materializes bytes safely without `mmap`.
    pub fn to_shared_bytes(&self) -> Result<SharedBytes, IoError> {
        match &self.storage {
            Storage::Shared(shared, _) => Ok(shared.clone()),
            Storage::Paged(paged) => Ok(SharedBytes::from_vec(paged.read_all()?)),
        }
    }

    /// Read a byte range without loading the full file into memory.
    pub fn read_exact_at(&self, offset: u64, dst: &mut [u8]) -> Result<(), IoError> {
        let end = offset.saturating_add(dst.len() as u64);
        if end > self.len {
            return Err(IoError::Generic(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "range exceeds backing length",
            )));
        }
        match &self.storage {
            Storage::Shared(shared, _) => {
                let slice = shared.as_bytes();
                let start = offset as usize;
                let stop = end as usize;
                dst.copy_from_slice(&slice[start..stop]);
                Ok(())
            }
            Storage::Paged(paged) => paged.read_exact_at(offset, dst),
        }
    }

    /// Read up to `max_bytes` from the end of the backing.
    pub fn read_tail(&self, max_bytes: usize) -> Result<(u64, Vec<u8>), IoError> {
        let take = (max_bytes as u64).min(self.len) as usize;
        let start = self.len - take as u64;
        let mut buf = vec![0u8; take];
        self.read_exact_at(start, &mut buf)?;
        Ok((start, buf))
    }

    /// Stream the full backing into a writer in bounded chunks (1 MiB buffer),
    /// avoiding extra full-file RAM copies during atomic incremental save.
    pub fn stream_to(&self, writer: &mut dyn Write) -> Result<(), IoError> {
        const CHUNK: usize = 1024 * 1024;
        match &self.storage {
            Storage::Shared(shared, _) => {
                for chunk in shared.as_bytes().chunks(CHUNK) {
                    writer.write_all(chunk)?;
                }
                Ok(())
            }
            Storage::Paged(paged) => {
                let mut buf = vec![0u8; CHUNK];
                let mut off = 0u64;
                while off < self.len {
                    let n = (self.len - off).min(CHUNK as u64) as usize;
                    paged.read_exact_at(off, &mut buf[..n])?;
                    writer.write_all(&buf[..n])?;
                    off += n as u64;
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_policies_yield_identical_bytes() {
        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        let payload = b"%PDF-1.7\n%sample payload for backing modes\n%%EOF\n";
        tmp.write_all(payload).unwrap();
        tmp.flush().unwrap();

        let limits = ResourceLimits::default();
        for (policy, expected_mode) in [
            (OpenPolicy::ForceMemory, BackingMode::Memory),
            (OpenPolicy::SafePaged, BackingMode::SafePaged),
            (OpenPolicy::ForceMmap, BackingMode::Mmap),
        ] {
            let backing = PdfBacking::open(tmp.path(), policy, &limits).unwrap();
            assert_eq!(backing.mode(), expected_mode);
            let shared = backing.to_shared_bytes().unwrap();
            assert_eq!(shared.as_bytes(), payload);
        }
    }
}
