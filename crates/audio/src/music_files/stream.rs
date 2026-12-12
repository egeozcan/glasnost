//! Native music reads. Start on the pick's pass and read ahead by one
//! small window, never past the mounted member. The mixer runs on the
//! frame thread, not in the device callback.

use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::task::Poll;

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
    ahead: Option<Box<ReadAhead>>,
}

/// One outstanding batch per loading voice. Dropping the voice disconnects
/// the worker without waiting for a file lock or a read.
type Batch = (usize, Vec<i16>);
type Request = (usize, Sender<Batch>);

#[derive(Debug)]
struct ReadAhead {
    requests: Sender<Request>,
    first: usize,
    result: Receiver<Batch>,
}

impl ReadAhead {
    fn request(requests: Sender<Request>, first: usize) -> Self {
        let (tx, result) = mpsc::channel();
        let _ = requests.send((first, tx));
        Self {
            requests,
            first,
            result,
        }
    }
}

impl Clone for ReadAhead {
    fn clone(&self) -> Self {
        Self::request(self.requests.clone(), self.first)
    }
}

impl TrackStream {
    /// Return the next chunk index, or None on a decode error. A pending
    /// batch leaves the playback position and the interpolation pair intact.
    pub(crate) fn decode(
        &mut self,
        info: &WavInfo,
        k: usize,
        out: &mut Vec<i16>,
    ) -> Poll<Option<usize>> {
        let Some(ahead) = self.ahead.as_mut() else {
            return Poll::Ready(info.decode_from(self, k, out).ok().map(|()| k + 1));
        };
        debug_assert_eq!(k, ahead.first);
        match ahead.result.try_recv() {
            Ok((next, samples)) => {
                out.extend_from_slice(&samples);
                if next < info.chunks(self.len) {
                    **ahead = ReadAhead::request(ahead.requests.clone(), next);
                }
                Poll::Ready(Some(next))
            }
            Err(TryRecvError::Empty) => Poll::Pending,
            Err(TryRecvError::Disconnected) => Poll::Ready(None),
        }
    }

    /// Run on the loading track's existing worker. Only that worker ever
    /// takes the file lock shared with the map loader. Keep one batch ready
    /// beyond the mixer's current one, ending on a complete PCM or IMA chunk.
    pub(super) fn serve(mut self, info: WavInfo, deliver: impl FnOnce(Load)) {
        let (tx, rx) = mpsc::channel();
        let voice = Self {
            file: self.file.clone(),
            window: Vec::new(),
            ahead: Some(Box::new(ReadAhead::request(tx, 0))),
            ..self
        };
        let chunks = info.chunks(self.len);
        let mut initial = Some((deliver, voice));
        for (first, reply) in rx {
            let mut samples = Vec::new();
            let mut next = first;
            while next < chunks && samples.len() < 16 * 1024 {
                let before = samples.len();
                if info.decode_from(&mut self, next, &mut samples).is_err() {
                    samples.truncate(before);
                    next = chunks;
                    break;
                }
                next += 1;
            }
            let _ = reply.send((next, samples));
            if let Some((send, voice)) = initial.take() {
                send(Load::Stream(info, voice));
            }
        }
    }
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
        ahead: None,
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
