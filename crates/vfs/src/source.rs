//! Byte sources: the files the user picked, read lazily by range.
//!
//! Reads are asynchronous so the same mounting code runs natively (where
//! [`FileSource`] answers immediately) and in the browser (where a `File`
//! is read with `Blob.slice` and a promise).

use std::future::Future;
use std::io;
use std::pin::Pin;

/// Future returned by [`ByteSource::read_at`].
pub type ReadFuture<'a> = Pin<Box<dyn Future<Output = io::Result<Vec<u8>>> + 'a>>;

/// A native file handle which can travel with a mounted install. Reads
/// themselves still run to completion on the thread that started them.
#[cfg(not(target_arch = "wasm32"))]
pub type SharedSource = std::sync::Arc<dyn ByteSource + Send + Sync>;

/// A file that can be read by byte range.
pub trait ByteSource {
    /// Share a native source with the loading thread, when supported.
    /// Custom, thread-local readers need not implement this.
    #[cfg(not(target_arch = "wasm32"))]
    fn shared(&self) -> Option<SharedSource> {
        None
    }

    /// Length in bytes.
    fn len(&self) -> u64;

    /// Whether the source is empty.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Reads `len` bytes at `offset`. Fails if the range is not wholly
    /// inside the source.
    fn read_at(&self, offset: u64, len: usize) -> ReadFuture<'_>;

    /// A handle for bounded, synchronous music reads, when file-backed.
    /// Other sources keep using the asynchronous read path.
    #[cfg(not(target_arch = "wasm32"))]
    fn native_file(&self) -> Option<FileSource> {
        None
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ByteSource for SharedSource {
    fn shared(&self) -> Option<SharedSource> {
        Some(self.clone())
    }

    fn native_file(&self) -> Option<FileSource> {
        self.as_ref().native_file()
    }

    fn len(&self) -> u64 {
        self.as_ref().len()
    }

    fn read_at(&self, offset: u64, len: usize) -> ReadFuture<'_> {
        self.as_ref().read_at(offset, len)
    }
}

fn out_of_range() -> io::Error {
    io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "read past the end of the source",
    )
}

/// Whether `[offset, offset + len)` lies inside a source of `total` bytes.
pub(crate) fn in_range(total: u64, offset: u64, len: usize) -> bool {
    offset
        .checked_add(len as u64)
        .is_some_and(|end| end <= total)
}

/// A source held in memory (tests, and small files on the web).
#[derive(Clone, Debug, Default)]
pub struct MemSource(pub Vec<u8>);

impl ByteSource for MemSource {
    #[cfg(not(target_arch = "wasm32"))]
    fn shared(&self) -> Option<SharedSource> {
        Some(std::sync::Arc::new(self.clone()))
    }

    fn len(&self) -> u64 {
        self.0.len() as u64
    }

    fn read_at(&self, offset: u64, len: usize) -> ReadFuture<'_> {
        let result = if in_range(self.len(), offset, len) {
            // In range, so the conversion and slice cannot fail.
            let start = offset as usize;
            Ok(self.0[start..start + len].to_vec())
        } else {
            Err(out_of_range())
        };
        Box::pin(std::future::ready(result))
    }
}

/// A file that is listed but must never be read (loose files in the picked
/// folder): it reports its length and fails every read.
#[derive(Clone, Copy, Debug, Default)]
pub struct Unopened(pub u64);

impl ByteSource for Unopened {
    #[cfg(not(target_arch = "wasm32"))]
    fn shared(&self) -> Option<SharedSource> {
        Some(std::sync::Arc::new(*self))
    }

    fn len(&self) -> u64 {
        self.0
    }

    fn read_at(&self, _offset: u64, _len: usize) -> ReadFuture<'_> {
        Box::pin(std::future::ready(Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "loose files are not opened",
        ))))
    }
}

/// A file on the local file system (native builds).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug)]
pub struct FileSource {
    file: std::sync::Arc<std::sync::Mutex<std::fs::File>>,
    len: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileSource {
    /// Opens `path` for reading.
    pub fn open(path: &std::path::Path) -> io::Result<Self> {
        let file = std::fs::File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self {
            file: std::sync::Arc::new(std::sync::Mutex::new(file)),
            len,
        })
    }

    fn lock(&self) -> io::Result<std::sync::MutexGuard<'_, std::fs::File>> {
        self.file
            .lock()
            .map_err(|_| io::Error::other("file lock poisoned"))
    }

    /// Checks that a mounted range still exists before starting a stream.
    pub fn check_range(&self, offset: u64, len: usize) -> io::Result<()> {
        if in_range(self.len.min(self.lock()?.metadata()?.len()), offset, len) {
            Ok(())
        } else {
            Err(out_of_range())
        }
    }

    /// Reads a range into a reusable buffer, sharing the seek lock with
    /// ordinary VFS reads and other streams.
    pub fn read_into(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        use std::io::{Read, Seek, SeekFrom};
        if !in_range(self.len, offset, buf.len()) {
            return Err(out_of_range());
        }
        let mut file = self.lock()?;
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(buf)
    }

    fn read_sync(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        if !in_range(self.len, offset, len) {
            return Err(out_of_range());
        }
        let mut buf = vec![0u8; len];
        self.read_into(offset, &mut buf)?;
        Ok(buf)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ByteSource for FileSource {
    fn shared(&self) -> Option<SharedSource> {
        Some(std::sync::Arc::new(self.clone()))
    }

    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, len: usize) -> ReadFuture<'_> {
        Box::pin(std::future::ready(self.read_sync(offset, len)))
    }

    fn native_file(&self) -> Option<FileSource> {
        Some(self.clone())
    }
}

/// A `File` picked in the browser, read with `Blob.slice`.
#[cfg(target_arch = "wasm32")]
#[derive(Debug)]
pub struct WebFileSource {
    file: web_sys::File,
    len: u64,
}

#[cfg(target_arch = "wasm32")]
impl WebFileSource {
    /// Wraps a picked file.
    pub fn new(file: web_sys::File) -> Self {
        // File sizes are integral and far below 2^53, so this is exact.
        let len = file.size() as u64;
        Self { file, len }
    }
}

#[cfg(target_arch = "wasm32")]
impl ByteSource for WebFileSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, len: usize) -> ReadFuture<'_> {
        Box::pin(async move {
            if !in_range(self.len, offset, len) {
                return Err(out_of_range());
            }
            let js = |e: wasm_bindgen::JsValue| io::Error::other(format!("{e:?}"));
            // Offsets below 2^53 convert to f64 exactly.
            let start = offset as f64;
            let end = (offset + len as u64) as f64;
            let blob = self.file.slice_with_f64_and_f64(start, end).map_err(js)?;
            let buffer = wasm_bindgen_futures::JsFuture::from(blob.array_buffer())
                .await
                .map_err(js)?;
            let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
            if bytes.len() == len {
                Ok(bytes)
            } else {
                Err(out_of_range())
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mem_source_checks_ranges() {
        let s = MemSource(vec![1, 2, 3, 4]);
        assert_eq!(pollster::block_on(s.read_at(1, 2)).unwrap(), vec![2, 3]);
        assert!(pollster::block_on(s.read_at(3, 2)).is_err());
        assert!(pollster::block_on(s.read_at(u64::MAX, 2)).is_err());
    }
}
