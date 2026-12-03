//! A bounded queue of messages for the browser's link to a relay
//! ([`crate::socket`]): what arrived and is not read yet, and what is sent
//! while the socket opens. A page that stops running (a background tab, a
//! long stall) would otherwise let them grow without end in the module's
//! memory, which never shrinks (#558). The relay's link is reliable and in
//! order, so a message cannot be dropped: a queue over its bound is
//! emptied and the link closes with a reason, as a lost connection.
//! design: perf (#558)

use std::collections::VecDeque;

/// Messages arrived and not read yet, at most: far more than a stall of a
/// few frames gathers.
// design: perf (#558)
pub const INBOX_MESSAGES: usize = 16 * 1024;

/// Bytes arrived and not read yet, at most: 512 of the largest messages.
// design: perf (#558)
pub const INBOX_BYTES: usize = 32 * 1024 * 1024;

/// Messages sent while the socket opens, at most (the lobby's few).
// design: perf (#558)
pub const WAITING_MESSAGES: usize = 1024;

/// Bytes sent while the socket opens, at most.
// design: perf (#558)
pub const WAITING_BYTES: usize = 4 * 1024 * 1024;

/// The reason the link gives when what arrived overflows its inbox.
pub const INBOX_FULL: &str = "too many messages arrived unread (the page stopped running)";

/// The reason the link gives when what waits for the socket overflows.
pub const WAITING_FULL: &str = "too many messages waited for the relay's connection to open";

/// A queue of messages bounded in count and bytes.
#[derive(Debug)]
pub struct Bounded {
    items: VecDeque<Vec<u8>>,
    bytes: usize,
    max_items: usize,
    max_bytes: usize,
}

impl Bounded {
    /// An empty queue holding at most `max_items` messages and
    /// `max_bytes` bytes.
    pub const fn new(max_items: usize, max_bytes: usize) -> Self {
        Self {
            items: VecDeque::new(),
            bytes: 0,
            max_items,
            max_bytes,
        }
    }

    /// Adds `b` at the back. A message over either bound empties the queue
    /// and gives `false`: the link must close.
    #[must_use]
    pub fn push(&mut self, b: Vec<u8>) -> bool {
        let bytes = self.bytes.saturating_add(b.len());
        if self.items.len() >= self.max_items || bytes > self.max_bytes {
            self.items = VecDeque::new();
            self.bytes = 0;
            return false;
        }
        self.bytes = bytes;
        self.items.push_back(b);
        true
    }

    /// Takes the oldest message.
    pub fn pop(&mut self) -> Option<Vec<u8>> {
        let b = self.items.pop_front()?;
        self.bytes -= b.len();
        Some(b)
    }

    /// Takes every message, oldest first.
    pub fn take_all(&mut self) -> VecDeque<Vec<u8>> {
        self.bytes = 0;
        std::mem::take(&mut self.items)
    }

    /// The messages held.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The bytes held.
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #558: below its bounds the queue keeps every message in order; the
    /// message that would pass either bound empties it and asks the link
    /// to close.
    // design: perf (#558)
    #[test]
    fn a_queue_over_its_bound_empties_and_asks_to_close() {
        let mut q = Bounded::new(4, 100);
        for i in 0..4u8 {
            assert!(q.push(vec![i; 10]));
        }
        assert_eq!((q.len(), q.bytes()), (4, 40));
        assert_eq!(q.pop(), Some(vec![0; 10]));
        assert_eq!((q.len(), q.bytes()), (3, 30));
        assert!(q.push(vec![4; 10]));
        // A fifth message passes the count.
        assert!(!q.push(vec![5; 1]));
        assert!(q.is_empty());
        assert_eq!(q.bytes(), 0);

        // Bytes: 100 fit, 101 do not.
        let mut q = Bounded::new(4, 100);
        assert!(q.push(vec![0; 60]));
        assert!(q.push(vec![1; 40]));
        assert_eq!(q.bytes(), 100);
        assert_eq!(q.pop(), Some(vec![0; 60]));
        assert!(q.push(vec![2; 60]));
        assert!(!q.push(vec![3; 1]));
        assert_eq!((q.len(), q.bytes()), (0, 0));
    }

    /// #558: a page that reads nothing while messages keep coming holds at
    /// most the inbox's bounds, then closes; the largest messages reach the
    /// byte bound first.
    // design: perf (#558)
    #[test]
    fn an_unread_inbox_stays_bounded() {
        let mut q = Bounded::new(INBOX_MESSAGES, INBOX_BYTES);
        let mut taken = 0;
        while q.push(vec![0; 600]) {
            taken += 1;
            assert!(q.len() <= INBOX_MESSAGES && q.bytes() <= INBOX_BYTES);
        }
        assert_eq!(taken, INBOX_MESSAGES);
        let mut q = Bounded::new(INBOX_MESSAGES, INBOX_BYTES);
        let mut taken = 0;
        while q.push(vec![0; 64 * 1024]) {
            taken += 1;
        }
        assert_eq!(taken, 512);
        let mut q = Bounded::new(WAITING_MESSAGES, WAITING_BYTES);
        let mut taken = 0;
        while q.push(vec![0; 100]) {
            taken += 1;
        }
        assert_eq!(taken, WAITING_MESSAGES);
    }

    /// Taking every message keeps their order and empties the count.
    #[test]
    fn take_all_keeps_the_order() {
        let mut q = Bounded::new(8, 100);
        for i in 0..3u8 {
            assert!(q.push(vec![i]));
        }
        let all: Vec<Vec<u8>> = q.take_all().into_iter().collect();
        assert_eq!(all, [vec![0], vec![1], vec![2]]);
        assert_eq!((q.len(), q.bytes()), (0, 0));
    }
}
