//! Pure-safe random-access LRU paged disk reader.
//!
//! Provides bounded-memory random reads over arbitrarily large files without
//! any `unsafe` code, mirroring the paged disk design proven in Rabbit-Markdown.

use crate::error::IoError;
use lru::LruCache;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Fixed disk page size (64 KiB).
pub const DISK_PAGE_SIZE: usize = 64 * 1024;
/// Default cached disk pages (128 pages = 8 MiB ceiling).
const DEFAULT_CACHE_PAGES: usize = 128;

/// Thread-safe, pure-safe paged random-access reader with bounded LRU cache.
#[derive(Debug)]
pub struct PagedFile {
    path: PathBuf,
    len: u64,
    file: Mutex<File>,
    cache: Mutex<LruCache<u64, Arc<[u8]>>>,
}

impl PagedFile {
    /// Open a file for bounded-memory paged random access.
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
        let cap = NonZeroUsize::new(DEFAULT_CACHE_PAGES).unwrap_or(NonZeroUsize::MIN);
        Ok(Self {
            path: path.to_path_buf(),
            len: meta.len(),
            file: Mutex::new(file),
            cache: Mutex::new(LruCache::new(cap)),
        })
    }

    /// Total byte length of the underlying file.
    #[must_use]
    pub const fn len(&self) -> u64 {
        self.len
    }

    /// Returns `true` if the file has length 0.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Original file path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Read exact bytes starting at `offset` into `dst`.
    pub fn read_exact_at(&self, offset: u64, dst: &mut [u8]) -> Result<(), IoError> {
        let end = offset.saturating_add(dst.len() as u64);
        if end > self.len {
            return Err(IoError::Generic(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                format!("read {offset}..{end} exceeds file length {}", self.len),
            )));
        }
        let mut written = 0usize;
        while written < dst.len() {
            let cur = offset + written as u64;
            let page_idx = cur / DISK_PAGE_SIZE as u64;
            let page_off = (cur % DISK_PAGE_SIZE as u64) as usize;
            let page = self.load_page(page_idx)?;
            let avail = page.len().saturating_sub(page_off);
            let take = avail.min(dst.len() - written);
            if take == 0 {
                return Err(IoError::Generic(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "short page read",
                )));
            }
            dst[written..written + take].copy_from_slice(&page[page_off..page_off + take]);
            written += take;
        }
        Ok(())
    }

    /// Read up to `max_bytes` from the tail of the file (useful for PDF trailer / `startxref`).
    pub fn read_tail(&self, max_bytes: usize) -> Result<(u64, Vec<u8>), IoError> {
        let take = (max_bytes as u64).min(self.len) as usize;
        let start = self.len - take as u64;
        let mut buf = vec![0u8; take];
        self.read_exact_at(start, &mut buf)?;
        Ok((start, buf))
    }

    /// Read the complete file into memory (used when materializing small/safe fallback views).
    pub fn read_all(&self) -> Result<Vec<u8>, IoError> {
        let len = usize::try_from(self.len).map_err(|_| IoError::InvalidFile {
            path: self.path.clone(),
            reason: "file too large for heap buffer".to_owned(),
        })?;
        let mut buf = vec![0u8; len];
        let mut file = self
            .file
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        file.seek(SeekFrom::Start(0))
            .and_then(|_| file.read_exact(&mut buf))
            .map_err(|source| IoError::Fs {
                path: self.path.clone(),
                source,
            })?;
        Ok(buf)
    }

    fn load_page(&self, page_idx: u64) -> Result<Arc<[u8]>, IoError> {
        {
            let mut cache = self
                .cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(hit) = cache.get(&page_idx) {
                return Ok(Arc::clone(hit));
            }
        }

        let start = page_idx * DISK_PAGE_SIZE as u64;
        let to_read = (self.len.saturating_sub(start)).min(DISK_PAGE_SIZE as u64) as usize;
        let mut buf = vec![0u8; to_read];
        {
            let mut file = self
                .file
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            file.seek(SeekFrom::Start(start))
                .and_then(|_| file.read_exact(&mut buf))
                .map_err(|source| IoError::Fs {
                    path: self.path.clone(),
                    source,
                })?;
        }
        let arc: Arc<[u8]> = Arc::from(buf);
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cache.put(page_idx, Arc::clone(&arc));
        Ok(arc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn paged_file_reads_across_page_boundaries_and_tail() {
        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        let data: Vec<u8> = (0..(DISK_PAGE_SIZE * 2 + 1234))
            .map(|i| (i % 251) as u8)
            .collect();
        tmp.write_all(&data).unwrap();
        tmp.flush().unwrap();

        let paged = PagedFile::open(tmp.path()).unwrap();
        assert_eq!(paged.len(), data.len() as u64);

        let mut slice = vec![0u8; 4096];
        let off = (DISK_PAGE_SIZE - 500) as u64;
        paged.read_exact_at(off, &mut slice).unwrap();
        assert_eq!(&slice, &data[off as usize..off as usize + 4096]);

        let (tail_off, tail) = paged.read_tail(512).unwrap();
        assert_eq!(tail_off as usize, data.len() - 512);
        assert_eq!(&tail, &data[data.len() - 512..]);
    }
}
