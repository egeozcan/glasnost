//! Synthetic MIX and byte-source fixtures for import tests.

use std::cell::{Cell, RefCell};

use glasnost_vfs::source::{ByteSource, MemSource, ReadFuture};

#[derive(Default)]
pub(crate) struct CountingSource {
    pub(crate) inner: MemSource,
    pub(crate) reads: RefCell<Vec<usize>>,
    pub(crate) reject_byte: Option<u64>,
    pub(crate) reject_len: Option<usize>,
    pub(crate) reject_once_len: Cell<Option<usize>>,
    pub(crate) rejected: Cell<usize>,
}

impl ByteSource for CountingSource {
    fn len(&self) -> u64 {
        self.inner.len()
    }
    fn read_at(&self, offset: u64, len: usize) -> ReadFuture<'_> {
        self.reads.borrow_mut().push(len);
        let reject_once = self.reject_once_len.get() == Some(len);
        if reject_once {
            self.reject_once_len.set(None);
        }
        if reject_once
            || self.reject_len == Some(len)
            || self
                .reject_byte
                .is_some_and(|byte| (offset..offset.saturating_add(len as u64)).contains(&byte))
        {
            self.rejected.set(self.rejected.get() + 1);
            return Box::pin(std::future::ready(Err(std::io::Error::other(
                "injected read failure",
            ))));
        }
        self.inner.read_at(offset, len)
    }
}

impl CountingSource {
    pub(crate) fn reset(&self) {
        self.reads.borrow_mut().clear();
        self.rejected.set(0);
    }

    pub(crate) fn bytes(&self) -> usize {
        self.reads.borrow().iter().sum()
    }
}

/// Synthetic MIX with distinct names that all address the same bytes.
pub(crate) fn overlapping_mix(ids: &[u32], body: &[u8]) -> Vec<u8> {
    // spec: S-0005 claim 8 (signed index order)
    let mut ids = ids.to_vec();
    ids.sort_unstable_by_key(|&id| id as i32);
    let mut data = Vec::new();
    data.extend_from_slice(&0u32.to_le_bytes()); // flagged, plain
    data.extend_from_slice(&u16::try_from(ids.len()).unwrap().to_le_bytes());
    let size = u32::try_from(body.len()).unwrap().to_le_bytes();
    data.extend_from_slice(&size);
    for id in ids {
        data.extend_from_slice(&id.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&size);
    }
    data.extend_from_slice(body);
    data
}
