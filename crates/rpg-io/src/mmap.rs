//! Strictly isolated read-only memory mapping for multi-gigabyte PDF files.
//!
//! This module contains the **sole** `#[allow(unsafe_code)]` block in the
//! entire RPG workspace. See `docs/adr/0001-hybrid-io-and-unsafe-boundary.md`.

use crate::error::IoError;
use memmap2::{Mmap, MmapOptions};
use std::fs::File;
use std::path::Path;

/// Read-only OS-mapped file view backed by `memmap2::Mmap`.
#[derive(Debug)]
pub struct MappedFile {
    mmap: Mmap,
    len: u64,
}

impl MappedFile {
    /// Open a regular, non-empty file as a read-only memory mapping.
    pub fn open(path: &Path) -> Result<Self, IoError> {
        let file = File::open(path).map_err(|source| IoError::Fs {
            path: path.to_path_buf(),
            source,
        })?;
        let meta = file.metadata().map_err(|source| IoError::Fs {
            path: path.to_path_buf(),
            source,
        })?;
        if !meta.is_file() {
            return Err(IoError::InvalidFile {
                path: path.to_path_buf(),
                reason: "not a regular file".to_owned(),
            });
        }
        let len = meta.len();
        if len == 0 {
            return Err(IoError::InvalidFile {
                path: path.to_path_buf(),
                reason: "file is empty".to_owned(),
            });
        }
        if usize::try_from(len).is_err() {
            return Err(IoError::InvalidFile {
                path: path.to_path_buf(),
                reason: "file exceeds addressable virtual memory on this architecture".to_owned(),
            });
        }

        // SAFETY:
        // 1. `file` is verified above to be a regular, non-empty file whose size fits `usize`.
        // 2. The mapping is strictly read-only (`MmapOptions::map`), never mutated through
        //    this handle, and owned exclusively inside `MappedFile` (shared via `Arc`).
        // 3. Callers that need immunity to external file truncation (e.g. network shares or
        //    mutable paths) can select `OpenPolicy::SafePaged` or `OpenPolicy::ForceMemory`.
        #[allow(unsafe_code)]
        let mmap =
            unsafe { MmapOptions::new().len(len as usize).map(&file) }.map_err(|source| {
                IoError::Fs {
                    path: path.to_path_buf(),
                    source,
                }
            })?;

        Ok(Self { mmap, len })
    }

    /// File length in bytes.
    #[must_use]
    pub const fn len(&self) -> u64 {
        self.len
    }

    /// Whether the mapped view is empty (always `false` after [`Self::open`]).
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl AsRef<[u8]> for MappedFile {
    fn as_ref(&self) -> &[u8] {
        &self.mmap
    }
}
