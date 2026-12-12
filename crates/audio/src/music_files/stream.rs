//! Native music reads. Start on the pick's pass and read ahead by one
//! small window, never past the mounted member. The mixer runs on the
//! frame thread, not in the device callback.

use glasnost_fmt::wav::{WavInfo, WavSource};
use glasnost_vfs::source::FileSource;

use super::{HEAD_LEN, Load};

/// One voice's window into a picked file. Clones have independent cursors.
#[derive(Clone, Debug)]
pub struct TrackStream {
    file: FileSource,
    offset: u64,
    len: usize,
    start: usize,
    window: Vec<u8>,
}

/// A read failure is retryable, unlike an unsupported WAVE file.
#[derive(Debug)]
pub enum Failure {
    /// The picked file could not be read.
    Read,
    /// Not a playable sound.
    Format,
}

impl From<glasnost_fmt::Error> for Failure {
    fn from(_: glasnost_fmt::Error) -> Self {
        Self::Format
    }
}

pub(super) fn open(file: FileSource, offset: u64, len: usize) -> Result<Load, Failure> {
    file.check_range(offset, len).map_err(|_| Failure::Read)?;
    let mut stream = TrackStream {
        file,
        offset,
        len,
        start: 0,
        window: Vec::new(),
    };
    // spec: S-0703 claims 8a and 10 (the same header and frames present
    // as a whole-file read, even for a short data chunk or a long header)
    let info = WavInfo::parse_from(&mut stream)?;
    if info.frames(len) == 0 {
        return Err(Failure::Format);
    }
    Ok(Load::Stream(info, stream))
}

impl WavSource for TrackStream {
    type Error = Failure;

    fn file_len(&self) -> usize {
        self.len
    }

    fn bytes(&mut self, offset: usize, len: usize) -> Result<&[u8], Failure> {
        // design: perf (#562) a 64 KiB window holds even the largest IMA
        // block (a u16 size). Refill from the start of a straddling chunk.
        let size = HEAD_LEN as usize;
        if offset > self.len || len > size.min(self.len - offset) {
            return Err(Failure::Format);
        }
        if offset < self.start || offset + len > self.start + self.window.len() {
            self.window.resize(size.min(self.len - offset), 0);
            self.file
                .read_into(self.offset + offset as u64, &mut self.window)
                .map_err(|_| {
                    // A short read can overwrite part of the old window.
                    self.window.clear();
                    Failure::Read
                })?;
            self.start = offset;
        }
        let at = offset - self.start;
        Ok(&self.window[at..at + len])
    }
}
