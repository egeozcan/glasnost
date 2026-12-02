//! Which of the peer's descriptions a browser attempt takes ([`crate::rtc`],
//! M9 N7): one offer (the answering end) or one answer (the offering end).
//! Setting a description is a promise; this is the bookkeeping around it,
//! kept apart from `web-sys` so that it builds and tests natively too.
//! Our own netcode; no spec applies.

/// The peer's description at one end of an attempt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Described {
    /// One was taken: its promise may still be pending (#502).
    taken: bool,
    set: bool,
}

impl Described {
    /// The peer's offer or answer came: whether to set it. Only the first
    /// is, and it counts as taken at once, before its promise resolves, so
    /// a duplicate that comes meanwhile is refused instead of failing in
    /// the browser and ending the attempt (#502).
    pub fn take(&mut self) -> bool {
        !std::mem::replace(&mut self.taken, true)
    }

    /// The description is set: the peer's candidates may go in.
    pub fn set(&mut self) {
        self.set = true;
    }

    /// Whether the description is set.
    pub fn is_set(&self) -> bool {
        self.set
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #502: a second offer or answer that comes while the first is still
    /// being set (its promise pending) is not taken: setting it would fail
    /// in the browser and end a good attempt.
    #[test]
    fn a_second_description_is_refused_while_the_first_is_being_set() {
        let mut d = Described::default();
        assert!(d.take(), "the first is taken");
        assert!(!d.is_set(), "and not set until its promise resolves");
        assert!(!d.take(), "a second, before the first is set, is refused");
        d.set();
        assert!(d.is_set());
        assert!(!d.take(), "and after it is set, too");
    }
}
