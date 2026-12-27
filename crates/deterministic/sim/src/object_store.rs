//! Deterministic O(1) object table keyed by [`ObjectId`].
//!
//! Replaces `BTreeMap<ObjectId, Object>` in [`crate::world::World`] while
//! preserving exact ascending [`ObjectId`] iteration order, a
//! `BTreeMap`-compatible API, and byte-for-byte identical serde map encoding.

use std::collections::BTreeMap;
use std::fmt;
use std::iter::FusedIterator;
use std::ops::{Bound, Index, RangeBounds};

use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::world::{Object, ObjectId};

/// Sentinel slot index in `index_of` marking an absent object ID.
// nocite: design: perf (ObjectStore absent-slot sentinel)
const ABSENT: u32 = u32::MAX;

/// Maximum `ObjectId` stored in the O(1) dense index table; larger IDs
/// (for instance from synthetic tests or hostile saves) fall back to the
/// ordered overflow map so `index_of` stays bounded (~4 MiB max).
// nocite: design: perf (ObjectStore dense index bound, 1 << 20 entries)
const DENSE_LIMIT: u32 = 1 << 20;

/// Minimum slot-table length before dead-slot compaction runs.
// nocite: design: perf (ObjectStore compaction minimum slot threshold)
const COMPACT_MIN_SLOTS: usize = 256;

/// Compaction divisor: compact when `dense_len * COMPACT_RATIO < slots.len()`.
// nocite: design: perf (ObjectStore compaction load factor)
const COMPACT_RATIO: usize = 2;

/// Maximum bytes speculatively pre-allocated from an untrusted size hint
/// (1 MiB).
// nocite: design: input validation (caps speculative pre-allocation from untrusted save headers)
const MAX_PREALLOC_BYTES: usize = 1 << 20;

/// Maximum dense entries speculatively pre-allocated from a size hint,
/// bounded so dense storage stays within [`MAX_PREALLOC_BYTES`].
// nocite: design: input validation (derives entry cap from byte budget)
const MAX_PREALLOC: usize = MAX_PREALLOC_BYTES
    / (std::mem::size_of::<Option<Object>>() + std::mem::size_of::<ObjectId>() + 1);

/// Bit-shift for `live_bits` `u64` word addressing (`1 << 6 == 64`).
// nocite: design: perf (64-bit word shift for live_bits)
const WORD_SHIFT: usize = 6;

/// Bit mask within a `u64` word (`64 - 1`).
// nocite: design: perf (64-bit word mask for live_bits)
const WORD_MASK: usize = 63;

/// Deterministic O(1) object map keyed by [`ObjectId`] in ascending key order.
#[derive(Clone, Default)]
pub struct ObjectStore {
    /// Dense lookup: `index_of[id.0]` is the slot index in `slots`/`keys`, or [`ABSENT`].
    index_of: Vec<u32>,
    /// Keys of dense slots in strictly ascending [`ObjectId`] order (`keys.len() == slots.len()`).
    keys: Vec<ObjectId>,
    /// Dense object storage aligned with `keys`; `None` is a dead slot.
    slots: Vec<Option<Object>>,
    /// Bitset over `slots`: bit `i` is set iff `slots[i].is_some()`.
    live_bits: Vec<u64>,
    /// Number of live objects in `slots`.
    dense_len: usize,
    /// Ordered fallback for IDs `>= DENSE_LIMIT`. Empty in normal play.
    overflow: BTreeMap<ObjectId, Object>,
}

impl ObjectStore {
    /// Creates an empty object store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an empty object store with dense slot capacity for `cap` objects.
    pub fn with_capacity(cap: usize) -> Self {
        let words = cap.div_ceil(u64::BITS as usize);
        Self {
            index_of: Vec::new(),
            keys: Vec::with_capacity(cap),
            slots: Vec::with_capacity(cap),
            live_bits: Vec::with_capacity(words),
            dense_len: 0,
            overflow: BTreeMap::new(),
        }
    }

    fn reserve_dense(&mut self, additional: usize) {
        let target = self.slots.len().saturating_add(additional);
        self.keys.reserve(additional);
        self.slots.reserve(additional);
        let words = target.div_ceil(u64::BITS as usize);
        if words > self.live_bits.capacity() {
            self.live_bits.reserve(words - self.live_bits.len());
        }
    }

    /// Number of live objects in the store.
    #[inline]
    pub fn len(&self) -> usize {
        self.dense_len + self.overflow.len()
    }

    /// Whether the store holds no objects.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.dense_len == 0 && self.overflow.is_empty()
    }

    /// Whether `id` is present in the store.
    #[inline]
    pub fn contains_key(&self, id: &ObjectId) -> bool {
        if let Some(&slot) = self.index_of.get(id.0 as usize) {
            return slot != ABSENT;
        }
        if !self.overflow.is_empty() {
            return self.overflow.contains_key(id);
        }
        false
    }

    /// Looks up an object by ID in O(1).
    #[inline]
    pub fn get(&self, id: &ObjectId) -> Option<&Object> {
        if let Some(&slot) = self.index_of.get(id.0 as usize) {
            if slot == ABSENT {
                return None;
            }
            return self.slots[slot as usize].as_ref();
        }
        if !self.overflow.is_empty() {
            return self.overflow.get(id);
        }
        None
    }

    /// Looks up a mutable reference to an object by ID in O(1).
    #[inline]
    pub fn get_mut(&mut self, id: &ObjectId) -> Option<&mut Object> {
        if let Some(&slot) = self.index_of.get(id.0 as usize) {
            if slot == ABSENT {
                return None;
            }
            return self.slots[slot as usize].as_mut();
        }
        if !self.overflow.is_empty() {
            return self.overflow.get_mut(id);
        }
        None
    }

    /// Inserts an object under `id`, returning any previous object stored at `id`.
    pub fn insert(&mut self, id: ObjectId, value: Object) -> Option<Object> {
        if id.0 >= DENSE_LIMIT {
            return self.overflow.insert(id, value);
        }
        let idx = id.0 as usize;
        if let Some(&slot) = self.index_of.get(idx)
            && slot != ABSENT
        {
            return self.slots[slot as usize].replace(value);
        }
        if idx >= self.index_of.len() {
            self.index_of.resize(idx + 1, ABSENT);
        }
        // Fast path: strictly increasing ObjectId (monotonic append).
        if self.keys.last().is_none_or(|&last| last < id) {
            let slot = self.slots.len();
            self.keys.push(id);
            self.slots.push(Some(value));
            self.set_live_bit(slot);
            self.index_of[idx] = slot as u32;
            self.dense_len += 1;
            return None;
        }
        // Out-of-order re-insert: preserve strictly ascending key order.
        match self.keys.binary_search(&id) {
            Ok(slot) => {
                debug_assert!(self.slots[slot].is_none());
                self.slots[slot] = Some(value);
                self.set_live_bit(slot);
                self.index_of[idx] = slot as u32;
                self.dense_len += 1;
            }
            Err(pos) => {
                if pos > 0 && self.slots[pos - 1].is_none() {
                    let slot = pos - 1;
                    self.keys[slot] = id;
                    self.slots[slot] = Some(value);
                    self.set_live_bit(slot);
                    self.index_of[idx] = slot as u32;
                    self.dense_len += 1;
                } else if pos < self.slots.len() && self.slots[pos].is_none() {
                    self.keys[pos] = id;
                    self.slots[pos] = Some(value);
                    self.set_live_bit(pos);
                    self.index_of[idx] = pos as u32;
                    self.dense_len += 1;
                } else {
                    self.keys.insert(pos, id);
                    self.slots.insert(pos, Some(value));
                    self.dense_len += 1;
                    for j in pos..self.slots.len() {
                        if self.slots[j].is_some() {
                            self.index_of[self.keys[j].0 as usize] = j as u32;
                        }
                    }
                    self.rebuild_live_bits();
                }
            }
        }
        None
    }

    /// Removes `id` from the store, returning the removed object if present.
    pub fn remove(&mut self, id: &ObjectId) -> Option<Object> {
        if id.0 >= DENSE_LIMIT {
            return self.overflow.remove(id);
        }
        let idx = id.0 as usize;
        let slot = *self.index_of.get(idx)?;
        if slot == ABSENT {
            return None;
        }
        let slot = slot as usize;
        self.index_of[idx] = ABSENT;
        self.live_bits[slot >> WORD_SHIFT] &= !(1u64 << (slot & WORD_MASK));
        let val = self.slots[slot].take();
        self.dense_len -= 1;
        self.maybe_compact();
        val
    }

    /// Removes all objects from the store.
    pub fn clear(&mut self) {
        self.index_of.clear();
        self.keys.clear();
        self.slots.clear();
        self.live_bits.clear();
        self.dense_len = 0;
        self.overflow.clear();
    }

    /// Retains only entries for which `f(&id, &mut obj)` returns `true`,
    /// visiting entries in ascending [`ObjectId`] order.
    pub fn retain<F>(&mut self, mut f: F)
    where
        F: FnMut(&ObjectId, &mut Object) -> bool,
    {
        for word_idx in 0..self.live_bits.len() {
            let mut word = self.live_bits[word_idx];
            while word != 0 {
                let tz = word.trailing_zeros() as usize;
                word &= word - 1;
                let slot = (word_idx << WORD_SHIFT) | tz;
                let key = self.keys[slot];
                let keep = f(&key, self.slots[slot].as_mut().expect("live bit set"));
                if !keep {
                    self.slots[slot] = None;
                    self.live_bits[word_idx] &= !(1u64 << tz);
                    self.index_of[key.0 as usize] = ABSENT;
                    self.dense_len -= 1;
                }
            }
        }
        if !self.overflow.is_empty() {
            self.overflow.retain(f);
        }
        self.maybe_compact();
    }

    /// Iterates `(&ObjectId, &Object)` pairs in ascending [`ObjectId`] order.
    pub fn iter(&self) -> Iter<'_> {
        Iter {
            keys: &self.keys,
            slots: &self.slots,
            bits: BitIter::new(&self.live_bits, 0, self.slots.len()),
            remaining: self.len(),
            overflow: self.overflow.iter(),
        }
    }

    /// Iterates `(&ObjectId, &mut Object)` pairs in ascending [`ObjectId`] order.
    pub fn iter_mut(&mut self) -> IterMut<'_> {
        let remaining = self.len();
        let end = self.slots.len();
        IterMut {
            keys: &self.keys,
            slots: &mut self.slots,
            base: 0,
            bits: BitIter::new(&self.live_bits, 0, end),
            remaining,
            overflow: self.overflow.iter_mut(),
        }
    }

    /// Iterates live `&ObjectId` keys in ascending order.
    pub fn keys(&self) -> Keys<'_> {
        Keys {
            keys: &self.keys,
            bits: BitIter::new(&self.live_bits, 0, self.slots.len()),
            remaining: self.len(),
            overflow: self.overflow.keys(),
        }
    }

    /// Iterates live `&Object` values in ascending [`ObjectId`] order.
    pub fn values(&self) -> Values<'_> {
        Values {
            slots: &self.slots,
            bits: BitIter::new(&self.live_bits, 0, self.slots.len()),
            remaining: self.len(),
            overflow: self.overflow.values(),
        }
    }

    /// Iterates live `&mut Object` values in ascending [`ObjectId`] order.
    pub fn values_mut(&mut self) -> ValuesMut<'_> {
        ValuesMut {
            inner: self.iter_mut(),
        }
    }

    /// Iterates `(&ObjectId, &Object)` pairs whose keys fall within `range`,
    /// in ascending [`ObjectId`] order.
    ///
    /// # Panics
    ///
    /// Panics if range `start > end`, or if `start == end` and both bounds are
    /// [`Bound::Excluded`].
    pub fn range<R>(&self, range: R) -> Range<'_>
    where
        R: RangeBounds<ObjectId>,
    {
        let start_bound = range.start_bound().cloned();
        let end_bound = range.end_bound().cloned();
        match (start_bound, end_bound) {
            (Bound::Excluded(s), Bound::Excluded(e)) if s == e => {
                panic!("range start and end are equal and excluded in ObjectStore");
            }
            (Bound::Included(s) | Bound::Excluded(s), Bound::Included(e) | Bound::Excluded(e))
                if s > e =>
            {
                panic!("range start is greater than range end in ObjectStore");
            }
            _ => {}
        }
        let overflow = self.overflow.range((start_bound, end_bound));
        let start_slot = match start_bound {
            Bound::Unbounded => 0,
            Bound::Included(k) => self.keys.partition_point(|&x| x < k),
            Bound::Excluded(k) => self.keys.partition_point(|&x| x <= k),
        };
        let end_slot = match end_bound {
            Bound::Unbounded => self.keys.len(),
            Bound::Included(k) => self.keys.partition_point(|&x| x <= k),
            Bound::Excluded(k) => self.keys.partition_point(|&x| x < k),
        };
        let end_slot = end_slot.max(start_slot);
        Range {
            keys: &self.keys,
            slots: &self.slots,
            bits: BitIter::new(&self.live_bits, start_slot, end_slot),
            overflow,
        }
    }

    #[inline]
    fn set_live_bit(&mut self, slot: usize) {
        let word = slot >> WORD_SHIFT;
        if word >= self.live_bits.len() {
            self.live_bits.resize(word + 1, 0);
        }
        self.live_bits[word] |= 1u64 << (slot & WORD_MASK);
    }

    fn rebuild_live_bits(&mut self) {
        let words = (self.slots.len() + WORD_MASK) >> WORD_SHIFT;
        self.live_bits.clear();
        self.live_bits.resize(words, 0);
        for (i, slot) in self.slots.iter().enumerate() {
            if slot.is_some() {
                self.live_bits[i >> WORD_SHIFT] |= 1u64 << (i & WORD_MASK);
            }
        }
    }

    #[inline]
    fn maybe_compact(&mut self) {
        if self.slots.len() >= COMPACT_MIN_SLOTS
            && self.dense_len * COMPACT_RATIO < self.slots.len()
        {
            self.compact();
        }
    }

    fn compact(&mut self) {
        let mut write: usize = 0;
        for word_idx in 0..self.live_bits.len() {
            let mut word = self.live_bits[word_idx];
            while word != 0 {
                let tz = word.trailing_zeros() as usize;
                word &= word - 1;
                let read = (word_idx << WORD_SHIFT) | tz;
                let key = self.keys[read];
                if write != read {
                    let obj = self.slots[read].take();
                    self.keys[write] = key;
                    self.slots[write] = obj;
                    self.index_of[key.0 as usize] = write as u32;
                }
                write += 1;
            }
        }
        debug_assert_eq!(write, self.dense_len);
        self.keys.truncate(write);
        self.slots.truncate(write);
        self.fill_live_bits(write);
    }

    fn fill_live_bits(&mut self, count: usize) {
        let full_words = count >> WORD_SHIFT;
        let rem_bits = count & WORD_MASK;
        let words = full_words + usize::from(rem_bits > 0);
        self.live_bits.clear();
        self.live_bits.resize(words, !0u64);
        if rem_bits > 0 {
            self.live_bits[full_words] = (1u64 << rem_bits) - 1;
        }
    }

    fn push_dense_monotonic(&mut self, id: ObjectId, value: Object) {
        debug_assert!(id.0 < DENSE_LIMIT);
        debug_assert!(self.keys.last().is_none_or(|&last| last < id));
        let idx = id.0 as usize;
        if idx >= self.index_of.len() {
            self.index_of.resize(idx + 1, ABSENT);
        }
        let slot = self.slots.len();
        self.keys.push(id);
        self.slots.push(Some(value));
        self.set_live_bit(slot);
        self.index_of[idx] = slot as u32;
        self.dense_len += 1;
    }

    fn drain_dense_to_entries(&mut self) -> Vec<(ObjectId, usize, Object)> {
        let mut entries = Vec::with_capacity(self.keys.len() + 1);
        let mut seq: usize = 0;
        for (ek, ev) in self.keys.drain(..).zip(self.slots.drain(..)) {
            if let Some(obj) = ev {
                entries.push((ek, seq, obj));
                seq += 1;
            }
        }
        self.index_of.clear();
        self.live_bits.clear();
        self.dense_len = 0;
        entries
    }

    fn finish_dense_from_entries(&mut self, mut entries: Vec<(ObjectId, usize, Object)>) {
        if entries.is_empty() {
            return;
        }
        entries.sort_unstable_by_key(|&(id, seq, _)| (id, seq));
        let max_id = entries.last().expect("checked non-empty").0.0 as usize;
        let mut unique_count: usize = 0;
        let mut prev: Option<ObjectId> = None;
        for &(id, _, _) in &entries {
            if prev != Some(id) {
                unique_count += 1;
                prev = Some(id);
            }
        }
        self.index_of.clear();
        self.index_of.resize(max_id + 1, ABSENT);
        self.keys.clear();
        self.slots.clear();
        self.keys.reserve(unique_count);
        self.slots.reserve(unique_count);
        let mut iter = entries.into_iter().peekable();
        while let Some((id, _seq, obj)) = iter.next() {
            // Keep only the last arrival (highest seq) for duplicate keys.
            if iter.peek().is_some_and(|&(next_id, _, _)| next_id == id) {
                continue;
            }
            let slot = self.slots.len();
            self.keys.push(id);
            self.slots.push(Some(obj));
            self.index_of[id.0 as usize] = slot as u32;
        }
        self.dense_len = self.slots.len();
        debug_assert_eq!(self.dense_len, unique_count);
        self.fill_live_bits(self.dense_len);
    }
}

impl Index<&ObjectId> for ObjectStore {
    type Output = Object;

    #[inline]
    fn index(&self, id: &ObjectId) -> &Object {
        self.get(id).expect("no entry found for key")
    }
}

impl PartialEq for ObjectStore {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl Eq for ObjectStore {}

impl fmt::Debug for ObjectStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl Serialize for ObjectStore {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut map = serializer.serialize_map(Some(self.len()))?;
        for (k, v) in self.iter() {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for ObjectStore {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct StoreVisitor;

        impl<'de> Visitor<'de> for StoreVisitor {
            type Value = ObjectStore;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a map of ObjectId to Object")
            }

            fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let prealloc = access.size_hint().unwrap_or(0).min(MAX_PREALLOC);
                let mut store = ObjectStore::new();
                let mut reserved_dense = false;
                while let Some((k, v)) = access.next_entry::<ObjectId, Object>()? {
                    if k.0 >= DENSE_LIMIT {
                        store.overflow.insert(k, v);
                    } else if store.keys.last().is_none_or(|&last| last < k) {
                        if !reserved_dense {
                            if prealloc > 0 {
                                store.reserve_dense(prealloc);
                            }
                            reserved_dense = true;
                        }
                        store.push_dense_monotonic(k, v);
                    } else {
                        let mut entries = store.drain_dense_to_entries();
                        let mut seq = entries.len();
                        entries.push((k, seq, v));
                        seq += 1;
                        while let Some((rk, rv)) = access.next_entry::<ObjectId, Object>()? {
                            if rk.0 >= DENSE_LIMIT {
                                store.overflow.insert(rk, rv);
                            } else {
                                entries.push((rk, seq, rv));
                                seq += 1;
                            }
                        }
                        store.finish_dense_from_entries(entries);
                        return Ok(store);
                    }
                }
                Ok(store)
            }
        }

        deserializer.deserialize_map(StoreVisitor)
    }
}

impl FromIterator<(ObjectId, Object)> for ObjectStore {
    fn from_iter<T: IntoIterator<Item = (ObjectId, Object)>>(iter: T) -> Self {
        let mut iter = iter.into_iter();
        let (lower, _) = iter.size_hint();
        let prealloc = lower.min(MAX_PREALLOC);
        let mut store = Self::new();
        let mut reserved_dense = false;
        let mut out_of_order = None;
        for (k, v) in iter.by_ref() {
            if k.0 >= DENSE_LIMIT {
                store.overflow.insert(k, v);
            } else if store.keys.last().is_none_or(|&last| last < k) {
                if !reserved_dense {
                    if prealloc > 0 {
                        store.reserve_dense(prealloc);
                    }
                    reserved_dense = true;
                }
                store.push_dense_monotonic(k, v);
            } else {
                out_of_order = Some((k, v));
                break;
            }
        }
        if let Some((k, v)) = out_of_order {
            let mut entries = store.drain_dense_to_entries();
            let mut seq = entries.len();
            entries.push((k, seq, v));
            seq += 1;
            for (rk, rv) in iter {
                if rk.0 >= DENSE_LIMIT {
                    store.overflow.insert(rk, rv);
                } else {
                    entries.push((rk, seq, rv));
                    seq += 1;
                }
            }
            store.finish_dense_from_entries(entries);
        }
        store
    }
}

impl Extend<(ObjectId, Object)> for ObjectStore {
    fn extend<T: IntoIterator<Item = (ObjectId, Object)>>(&mut self, iter: T) {
        for (k, v) in iter {
            self.insert(k, v);
        }
    }
}

impl<'a> IntoIterator for &'a ObjectStore {
    type Item = (&'a ObjectId, &'a Object);
    type IntoIter = Iter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> IntoIterator for &'a mut ObjectStore {
    type Item = (&'a ObjectId, &'a mut Object);
    type IntoIter = IterMut<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

impl IntoIterator for ObjectStore {
    type Item = (ObjectId, Object);
    type IntoIter = IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        let remaining = self.len();
        IntoIter {
            dense: self.keys.into_iter().zip(self.slots),
            overflow: self.overflow.into_iter(),
            remaining,
        }
    }
}

/// Double-ended iterator over set bit indices in `[start, end)` of `live_bits`.
#[derive(Clone)]
struct BitIter<'a> {
    live_bits: &'a [u64],
    lo_word: usize,
    hi_word: usize,
    front_word: u64,
    back_word: u64,
}

impl<'a> BitIter<'a> {
    #[inline]
    fn new(live_bits: &'a [u64], start: usize, end: usize) -> Self {
        if start >= end {
            return Self {
                live_bits,
                lo_word: 1,
                hi_word: 0,
                front_word: 0,
                back_word: 0,
            };
        }
        let lo = start >> WORD_SHIFT;
        let last = end - 1;
        let hi = last >> WORD_SHIFT;
        let lo_mask = !0u64 << (start & WORD_MASK);
        let hi_mask = !0u64 >> (WORD_MASK - (last & WORD_MASK));
        if lo == hi {
            Self {
                live_bits,
                lo_word: lo,
                hi_word: hi,
                front_word: live_bits[lo] & lo_mask & hi_mask,
                back_word: 0,
            }
        } else {
            Self {
                live_bits,
                lo_word: lo,
                hi_word: hi,
                front_word: live_bits[lo] & lo_mask,
                back_word: live_bits[hi] & hi_mask,
            }
        }
    }

    #[inline]
    fn next_front(&mut self) -> Option<usize> {
        if self.lo_word > self.hi_word {
            return None;
        }
        while self.front_word == 0 {
            if self.lo_word == self.hi_word {
                self.lo_word = self.hi_word + 1;
                return None;
            }
            self.lo_word += 1;
            self.front_word = if self.lo_word == self.hi_word {
                self.back_word
            } else {
                self.live_bits[self.lo_word]
            };
        }
        let tz = self.front_word.trailing_zeros() as usize;
        self.front_word &= self.front_word - 1;
        Some((self.lo_word << WORD_SHIFT) | tz)
    }

    #[inline]
    fn next_back(&mut self) -> Option<usize> {
        if self.lo_word > self.hi_word {
            return None;
        }
        if self.lo_word == self.hi_word {
            if self.front_word == 0 {
                self.lo_word = self.hi_word + 1;
                return None;
            }
            let bit = WORD_MASK - self.front_word.leading_zeros() as usize;
            self.front_word &= !(1u64 << bit);
            return Some((self.lo_word << WORD_SHIFT) | bit);
        }
        while self.back_word == 0 {
            self.hi_word -= 1;
            if self.lo_word == self.hi_word {
                if self.front_word == 0 {
                    self.lo_word = self.hi_word + 1;
                    return None;
                }
                let bit = WORD_MASK - self.front_word.leading_zeros() as usize;
                self.front_word &= !(1u64 << bit);
                return Some((self.lo_word << WORD_SHIFT) | bit);
            }
            self.back_word = self.live_bits[self.hi_word];
        }
        let bit = WORD_MASK - self.back_word.leading_zeros() as usize;
        self.back_word &= !(1u64 << bit);
        Some((self.hi_word << WORD_SHIFT) | bit)
    }
}

/// Iterator over `(&ObjectId, &Object)` entries of an [`ObjectStore`] in
/// ascending [`ObjectId`] order.
#[derive(Clone)]
pub struct Iter<'a> {
    keys: &'a [ObjectId],
    slots: &'a [Option<Object>],
    bits: BitIter<'a>,
    remaining: usize,
    overflow: std::collections::btree_map::Iter<'a, ObjectId, Object>,
}

impl<'a> Iterator for Iter<'a> {
    type Item = (&'a ObjectId, &'a Object);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if let Some(idx) = self.bits.next_front() {
            self.remaining -= 1;
            return Some((&self.keys[idx], self.slots[idx].as_ref()?));
        }
        let item = self.overflow.next()?;
        self.remaining -= 1;
        Some(item)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl DoubleEndedIterator for Iter<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        if let Some(item) = self.overflow.next_back() {
            self.remaining -= 1;
            return Some(item);
        }
        let idx = self.bits.next_back()?;
        self.remaining -= 1;
        Some((&self.keys[idx], self.slots[idx].as_ref()?))
    }
}

impl ExactSizeIterator for Iter<'_> {}
impl FusedIterator for Iter<'_> {}

/// Mutable iterator over `(&ObjectId, &mut Object)` entries of an
/// [`ObjectStore`] in ascending [`ObjectId`] order.
pub struct IterMut<'a> {
    keys: &'a [ObjectId],
    slots: &'a mut [Option<Object>],
    base: usize,
    bits: BitIter<'a>,
    remaining: usize,
    overflow: std::collections::btree_map::IterMut<'a, ObjectId, Object>,
}

impl<'a> Iterator for IterMut<'a> {
    type Item = (&'a ObjectId, &'a mut Object);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if let Some(idx) = self.bits.next_front() {
            self.remaining -= 1;
            let rel = idx - self.base;
            let rest = std::mem::take(&mut self.slots);
            let (_, tail) = rest.split_at_mut(rel);
            let (slot, after) = tail.split_first_mut()?;
            self.slots = after;
            self.base = idx + 1;
            return Some((&self.keys[idx], slot.as_mut()?));
        }
        let item = self.overflow.next()?;
        self.remaining -= 1;
        Some(item)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl DoubleEndedIterator for IterMut<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        if let Some(item) = self.overflow.next_back() {
            self.remaining -= 1;
            return Some(item);
        }
        let idx = self.bits.next_back()?;
        self.remaining -= 1;
        let rel = idx - self.base;
        let rest = std::mem::take(&mut self.slots);
        let (before, tail) = rest.split_at_mut(rel);
        let (slot, _) = tail.split_first_mut()?;
        self.slots = before;
        Some((&self.keys[idx], slot.as_mut()?))
    }
}

impl ExactSizeIterator for IterMut<'_> {}
impl FusedIterator for IterMut<'_> {}

/// Iterator over `&ObjectId` keys of an [`ObjectStore`] in ascending order.
#[derive(Clone)]
pub struct Keys<'a> {
    keys: &'a [ObjectId],
    bits: BitIter<'a>,
    remaining: usize,
    overflow: std::collections::btree_map::Keys<'a, ObjectId, Object>,
}

impl<'a> Iterator for Keys<'a> {
    type Item = &'a ObjectId;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if let Some(idx) = self.bits.next_front() {
            self.remaining -= 1;
            return Some(&self.keys[idx]);
        }
        let item = self.overflow.next()?;
        self.remaining -= 1;
        Some(item)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl DoubleEndedIterator for Keys<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        if let Some(item) = self.overflow.next_back() {
            self.remaining -= 1;
            return Some(item);
        }
        let idx = self.bits.next_back()?;
        self.remaining -= 1;
        Some(&self.keys[idx])
    }
}

impl ExactSizeIterator for Keys<'_> {}
impl FusedIterator for Keys<'_> {}

/// Iterator over `&Object` values of an [`ObjectStore`] in ascending
/// [`ObjectId`] order.
#[derive(Clone)]
pub struct Values<'a> {
    slots: &'a [Option<Object>],
    bits: BitIter<'a>,
    remaining: usize,
    overflow: std::collections::btree_map::Values<'a, ObjectId, Object>,
}

impl<'a> Iterator for Values<'a> {
    type Item = &'a Object;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if let Some(idx) = self.bits.next_front() {
            self.remaining -= 1;
            return self.slots[idx].as_ref();
        }
        let item = self.overflow.next()?;
        self.remaining -= 1;
        Some(item)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl DoubleEndedIterator for Values<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        if let Some(item) = self.overflow.next_back() {
            self.remaining -= 1;
            return Some(item);
        }
        let idx = self.bits.next_back()?;
        self.remaining -= 1;
        self.slots[idx].as_ref()
    }
}

impl ExactSizeIterator for Values<'_> {}
impl FusedIterator for Values<'_> {}

/// Mutable iterator over `&mut Object` values of an [`ObjectStore`] in
/// ascending [`ObjectId`] order.
pub struct ValuesMut<'a> {
    inner: IterMut<'a>,
}

impl<'a> Iterator for ValuesMut<'a> {
    type Item = &'a mut Object;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.inner.next().map(|(_, v)| v)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl DoubleEndedIterator for ValuesMut<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        self.inner.next_back().map(|(_, v)| v)
    }
}

impl ExactSizeIterator for ValuesMut<'_> {}
impl FusedIterator for ValuesMut<'_> {}

/// Range iterator over `(&ObjectId, &Object)` entries of an [`ObjectStore`]
/// in ascending [`ObjectId`] order.
#[derive(Clone)]
pub struct Range<'a> {
    keys: &'a [ObjectId],
    slots: &'a [Option<Object>],
    bits: BitIter<'a>,
    overflow: std::collections::btree_map::Range<'a, ObjectId, Object>,
}

impl<'a> Iterator for Range<'a> {
    type Item = (&'a ObjectId, &'a Object);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if let Some(idx) = self.bits.next_front() {
            return Some((&self.keys[idx], self.slots[idx].as_ref()?));
        }
        self.overflow.next()
    }
}

impl DoubleEndedIterator for Range<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        if let Some(item) = self.overflow.next_back() {
            return Some(item);
        }
        let idx = self.bits.next_back()?;
        Some((&self.keys[idx], self.slots[idx].as_ref()?))
    }
}

impl FusedIterator for Range<'_> {}

/// Owning iterator over `(ObjectId, Object)` entries of an [`ObjectStore`] in
/// ascending [`ObjectId`] order.
pub struct IntoIter {
    dense: std::iter::Zip<std::vec::IntoIter<ObjectId>, std::vec::IntoIter<Option<Object>>>,
    overflow: std::collections::btree_map::IntoIter<ObjectId, Object>,
    remaining: usize,
}

impl Iterator for IntoIter {
    type Item = (ObjectId, Object);

    fn next(&mut self) -> Option<Self::Item> {
        for (k, v) in self.dense.by_ref() {
            if let Some(o) = v {
                self.remaining -= 1;
                return Some((k, o));
            }
        }
        let item = self.overflow.next()?;
        self.remaining -= 1;
        Some(item)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl DoubleEndedIterator for IntoIter {
    fn next_back(&mut self) -> Option<Self::Item> {
        if let Some(item) = self.overflow.next_back() {
            self.remaining -= 1;
            return Some(item);
        }
        while let Some((k, v)) = self.dense.next_back() {
            if let Some(o) = v {
                self.remaining -= 1;
                return Some((k, o));
            }
        }
        None
    }
}

impl ExactSizeIterator for IntoIter {}
impl FusedIterator for IntoIter {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Kind;
    use crate::testkit;

    fn sample_object(id: ObjectId) -> Object {
        let mut w = testkit::game_with(&testkit::ruleset(), 20, 1);
        let spawned = testkit::spawn(
            &mut w,
            Kind::Infantry,
            "WALKER",
            0,
            testkit::mid(20, 0, 0),
            0,
        );
        let mut o = w.objects.remove(&spawned).unwrap();
        o.id = id;
        o
    }

    #[test]
    fn btreemap_parity_across_inserts_removes_compaction_and_overflow() {
        let template = sample_object(ObjectId(0));
        let make = |n: u32| {
            let mut o = template.clone();
            o.id = ObjectId(n);
            o.health = (n % 500) as i32;
            o
        };

        let mut store = ObjectStore::new();
        let mut map = BTreeMap::new();

        // Monotonic inserts past COMPACT_MIN_SLOTS.
        for i in 1..=400u32 {
            assert_eq!(
                store.insert(ObjectId(i), make(i)),
                map.insert(ObjectId(i), make(i))
            );
        }
        assert_eq!(store.len(), map.len());
        assert!(store.iter().eq(map.iter()));

        // Overwrite existing key.
        let mut edited = make(42);
        edited.health = 777;
        assert_eq!(
            store.insert(ObjectId(42), edited.clone()),
            map.insert(ObjectId(42), edited)
        );
        assert_eq!(store.get(&ObjectId(42)), map.get(&ObjectId(42)));

        // Remove >50% to trigger compaction.
        for i in (1..=350u32).filter(|x| !x.is_multiple_of(3)) {
            assert_eq!(store.remove(&ObjectId(i)), map.remove(&ObjectId(i)));
        }
        assert_eq!(store.len(), map.len());
        assert!(store.iter().eq(map.iter()));
        assert!(store.keys().eq(map.keys()));
        assert!(store.values().eq(map.values()));

        // Out-of-order re-inserts (both hitting compacted gaps and dead slots).
        for i in [5u32, 100, 101, 2, 349, 1, 200] {
            assert_eq!(
                store.insert(ObjectId(i), make(i)),
                map.insert(ObjectId(i), make(i))
            );
        }
        // Remove and immediately re-insert (lift.rs / leftover.rs pattern).
        let removed = store.remove(&ObjectId(200)).unwrap();
        map.remove(&ObjectId(200));
        assert!(store.insert(ObjectId(200), removed.clone()).is_none());
        map.insert(ObjectId(200), removed);

        // Overflow IDs (>= DENSE_LIMIT).
        for i in [DENSE_LIMIT, DENSE_LIMIT + 7, u32::MAX - 1] {
            assert_eq!(
                store.insert(ObjectId(i), make(i)),
                map.insert(ObjectId(i), make(i))
            );
        }

        // Exact parity on all iterators (forward, reverse, interleaved double-ended), range queries, values_mut, iter_mut, and serde bytes!
        assert_eq!(store.len(), map.len());
        assert!(store.iter().eq(map.iter()));
        assert!(store.iter().rev().eq(map.iter().rev()));
        assert!(store.keys().eq(map.keys()));
        assert!(store.keys().rev().eq(map.keys().rev()));
        assert!(store.values().eq(map.values()));
        assert!(store.values().rev().eq(map.values().rev()));
        assert!(store.range(ObjectId(50)..).eq(map.range(ObjectId(50)..)));
        assert!(
            store
                .range(ObjectId(50)..)
                .rev()
                .eq(map.range(ObjectId(50)..).rev())
        );
        assert!(
            store
                .range(ObjectId(50)..ObjectId(200))
                .eq(map.range(ObjectId(50)..ObjectId(200)))
        );
        assert!(
            store
                .range(ObjectId(50)..ObjectId(200))
                .rev()
                .eq(map.range(ObjectId(50)..ObjectId(200)).rev())
        );
        assert!(
            store
                .range((
                    Bound::Excluded(ObjectId(100)),
                    Bound::Included(ObjectId(DENSE_LIMIT))
                ))
                .eq(map.range((
                    Bound::Excluded(ObjectId(100)),
                    Bound::Included(ObjectId(DENSE_LIMIT))
                )))
        );
        assert!(store.range(..ObjectId(1)).eq(map.range(..ObjectId(1))));
        assert!(
            store
                .range(ObjectId(DENSE_LIMIT)..)
                .eq(map.range(ObjectId(DENSE_LIMIT)..))
        );

        // Interleaved next / next_back on Iter, IterMut, ValuesMut, Range.
        {
            let mut si = store.iter();
            let mut mi = map.iter();
            let mut step = 0usize;
            loop {
                assert_eq!(si.len(), mi.len());
                let (a, b) = if step.is_multiple_of(2) {
                    (si.next(), mi.next())
                } else {
                    (si.next_back(), mi.next_back())
                };
                assert_eq!(a, b);
                if a.is_none() {
                    break;
                }
                step += 1;
            }
        }
        {
            let mut si = store.values_mut();
            let mut mi = map.values_mut();
            let mut step = 0usize;
            loop {
                assert_eq!(si.len(), mi.len());
                let (a, b) = if step.is_multiple_of(2) {
                    (si.next(), mi.next())
                } else {
                    (si.next_back(), mi.next_back())
                };
                match (a, b) {
                    (Some(x), Some(y)) => {
                        x.health += (step as i32) % 5;
                        y.health += (step as i32) % 5;
                    }
                    (None, None) => break,
                    _ => panic!("iterator length mismatch"),
                }
                step += 1;
            }
        }
        assert!(store.iter().eq(map.iter()));

        // Postcard bytes MUST be 100% bit-identical to BTreeMap<ObjectId, Object>!
        let store_bytes = postcard::to_allocvec(&store).unwrap();
        let map_bytes = postcard::to_allocvec(&map).unwrap();
        assert_eq!(store_bytes, map_bytes);

        // Round-trip deserialize from BTreeMap bytes produces equal ObjectStore.
        let decoded: ObjectStore = postcard::from_bytes(&map_bytes).unwrap();
        assert_eq!(decoded, store);
        assert_eq!(postcard::to_allocvec(&decoded).unwrap(), map_bytes);

        // Mutate via values_mut & iter_mut in ascending order.
        for o in store.values_mut() {
            o.health += 1;
        }
        for o in map.values_mut() {
            o.health += 1;
        }
        assert!(store.iter().eq(map.iter()));

        for (&k, o) in store.iter_mut() {
            o.health += (k.0 % 7) as i32;
        }
        for (&k, o) in map.iter_mut() {
            o.health += (k.0 % 7) as i32;
        }
        assert!(store.iter().eq(map.iter()));

        // retain parity.
        store.retain(|k, _| k.0.is_multiple_of(2));
        map.retain(|k, _| k.0.is_multiple_of(2));
        assert_eq!(store.len(), map.len());
        assert!(store.iter().eq(map.iter()));

        // IntoIterator parity.
        let store_vec: Vec<_> = store.into_iter().collect();
        let map_vec: Vec<_> = map.into_iter().collect();
        assert_eq!(store_vec, map_vec);
    }

    fn assert_interleaved_eq<I, J, T>(mut a: I, mut b: J, pattern: &[bool])
    where
        I: DoubleEndedIterator<Item = T>,
        J: DoubleEndedIterator<Item = T>,
        T: PartialEq + fmt::Debug,
    {
        let mut step: usize = 0;
        loop {
            let front = pattern[step % pattern.len()];
            let (x, y) = if front {
                (a.next(), b.next())
            } else {
                (a.next_back(), b.next_back())
            };
            assert_eq!(x, y, "mismatch at step {step} (front={front})");
            if x.is_none() {
                break;
            }
            step += 1;
        }
        assert_eq!(a.next(), None);
        assert_eq!(a.next_back(), None);
    }

    fn assert_interleaved_exact_eq<I, J, T>(mut a: I, mut b: J, pattern: &[bool])
    where
        I: DoubleEndedIterator<Item = T> + ExactSizeIterator,
        J: DoubleEndedIterator<Item = T> + ExactSizeIterator,
        T: PartialEq + fmt::Debug,
    {
        let mut step: usize = 0;
        loop {
            assert_eq!(a.len(), b.len(), "len mismatch at step {step}");
            let front = pattern[step % pattern.len()];
            let (x, y) = if front {
                (a.next(), b.next())
            } else {
                (a.next_back(), b.next_back())
            };
            assert_eq!(x, y, "mismatch at step {step} (front={front})");
            if x.is_none() {
                break;
            }
            step += 1;
        }
        assert_eq!(a.len(), 0);
        assert_eq!(a.next(), None);
        assert_eq!(a.next_back(), None);
    }

    #[test]
    fn interleaved_double_ended_parity_word_and_overflow_boundaries() {
        let template = sample_object(ObjectId(0));
        let make = |n: u32| {
            let mut o = template.clone();
            o.id = ObjectId(n);
            o.health = (n % 997) as i32;
            o
        };

        let mut store = ObjectStore::new();
        let mut map = BTreeMap::new();

        // Populate 500 dense slots plus DENSE_LIMIT - 1, then overflow entries
        // starting right at DENSE_LIMIT.
        for i in 0..500u32 {
            store.insert(ObjectId(i), make(i));
            map.insert(ObjectId(i), make(i));
        }
        for i in [DENSE_LIMIT - 1, DENSE_LIMIT, DENSE_LIMIT + 1, u32::MAX] {
            store.insert(ObjectId(i), make(i));
            map.insert(ObjectId(i), make(i));
        }

        // Punch a >128-slot dead gap (covering two completely empty u64 words:
        // word 3 = slots 192..256 and word 4 = slots 256..320) plus scattered
        // neighbors around word boundaries 63/64 and 127/128, while keeping
        // dense_len * 2 >= slots.len() so compaction does not collapse the gap.
        for i in 129..=319u32 {
            assert_eq!(store.remove(&ObjectId(i)), map.remove(&ObjectId(i)));
        }
        for i in [62u32, 65, 126] {
            assert_eq!(store.remove(&ObjectId(i)), map.remove(&ObjectId(i)));
        }

        // Verify the internal bitset layout actually exercises the target edges.
        assert_eq!(store.slots.len(), 501);
        assert_eq!(store.live_bits[3], 0);
        assert_eq!(store.live_bits[4], 0);
        assert!(store.slots[63].is_some());
        assert!(store.slots[64].is_some());
        assert!(store.slots[127].is_some());
        assert!(store.slots[128].is_some());
        assert!(store.slots[320].is_some());
        assert_eq!(store.keys[500], ObjectId(DENSE_LIMIT - 1));
        assert!(store.overflow.contains_key(&ObjectId(DENSE_LIMIT)));

        let patterns: &[&[bool]] = &[
            &[true, false],
            &[true, true, true, false],
            &[false, false, false, true],
            &[true, false, false, true, true],
        ];

        for &pattern in patterns {
            assert_interleaved_exact_eq(store.iter(), map.iter(), pattern);
            assert_interleaved_exact_eq(store.keys(), map.keys(), pattern);
            assert_interleaved_exact_eq(store.values(), map.values(), pattern);

            // Range across full span, single word, word boundary, empty gap,
            // across-empty-gap, dense/overflow boundary, excluded bounds, and empty ranges.
            assert_interleaved_eq(store.range(..), map.range(..), pattern);
            assert_interleaved_eq(
                store.range(ObjectId(64)..=ObjectId(127)),
                map.range(ObjectId(64)..=ObjectId(127)),
                pattern,
            );
            assert_interleaved_eq(
                store.range(ObjectId(63)..=ObjectId(128)),
                map.range(ObjectId(63)..=ObjectId(128)),
                pattern,
            );
            assert_interleaved_eq(
                store.range(ObjectId(130)..ObjectId(315)),
                map.range(ObjectId(130)..ObjectId(315)),
                pattern,
            );
            assert_interleaved_eq(
                store.range(ObjectId(127)..=ObjectId(321)),
                map.range(ObjectId(127)..=ObjectId(321)),
                pattern,
            );
            assert_interleaved_eq(
                store.range(ObjectId(495)..=ObjectId(DENSE_LIMIT + 1)),
                map.range(ObjectId(495)..=ObjectId(DENSE_LIMIT + 1)),
                pattern,
            );
            assert_interleaved_eq(
                store.range((
                    Bound::Excluded(ObjectId(63)),
                    Bound::Excluded(ObjectId(DENSE_LIMIT)),
                )),
                map.range((
                    Bound::Excluded(ObjectId(63)),
                    Bound::Excluded(ObjectId(DENSE_LIMIT)),
                )),
                pattern,
            );
            assert_interleaved_eq(
                store.range(ObjectId(DENSE_LIMIT)..),
                map.range(ObjectId(DENSE_LIMIT)..),
                pattern,
            );
            assert_interleaved_eq(
                store.range(ObjectId(64)..ObjectId(64)),
                map.range(ObjectId(64)..ObjectId(64)),
                pattern,
            );
            assert_interleaved_eq(
                store.range((Bound::Excluded(ObjectId(64)), Bound::Included(ObjectId(64)))),
                map.range((Bound::Excluded(ObjectId(64)), Bound::Included(ObjectId(64)))),
                pattern,
            );
            assert_interleaved_eq(
                store.range((Bound::Excluded(ObjectId(63)), Bound::Excluded(ObjectId(64)))),
                map.range((Bound::Excluded(ObjectId(63)), Bound::Excluded(ObjectId(64)))),
                pattern,
            );

            // Genuine interleaved next / next_back on IterMut with mutations.
            {
                let mut si = store.iter_mut();
                let mut mi = map.iter_mut();
                let mut step: usize = 0;
                loop {
                    assert_eq!(si.len(), mi.len());
                    let front = pattern[step % pattern.len()];
                    let (a, b) = if front {
                        (si.next(), mi.next())
                    } else {
                        (si.next_back(), mi.next_back())
                    };
                    match (a, b) {
                        (Some((sk, sv)), Some((mk, mv))) => {
                            assert_eq!(sk, mk);
                            assert_eq!(sv, mv);
                            let delta = ((step % 13) as i32) + 1;
                            sv.health += delta;
                            mv.health += delta;
                        }
                        (None, None) => break,
                        _ => panic!("IterMut length mismatch at step {step}"),
                    }
                    step += 1;
                }
                assert_eq!(si.len(), 0);
                assert!(si.next().is_none());
                assert!(si.next_back().is_none());
            }
            assert!(store.iter().eq(map.iter()));

            // Genuine interleaved next / next_back on ValuesMut with mutations.
            {
                let mut si = store.values_mut();
                let mut mi = map.values_mut();
                let mut step: usize = 0;
                loop {
                    assert_eq!(si.len(), mi.len());
                    let front = pattern[step % pattern.len()];
                    let (a, b) = if front {
                        (si.next(), mi.next())
                    } else {
                        (si.next_back(), mi.next_back())
                    };
                    match (a, b) {
                        (Some(sv), Some(mv)) => {
                            assert_eq!(sv, mv);
                            let delta = ((step % 11) as i32) + 1;
                            sv.health += delta;
                            mv.health += delta;
                        }
                        (None, None) => break,
                        _ => panic!("ValuesMut length mismatch at step {step}"),
                    }
                    step += 1;
                }
                assert_eq!(si.len(), 0);
                assert!(si.next().is_none());
                assert!(si.next_back().is_none());
            }
            assert!(store.iter().eq(map.iter()));
        }
    }

    #[test]
    #[should_panic(expected = "range start is greater than range end")]
    fn range_inverted_bounds_panics_empty() {
        let store = ObjectStore::new();
        let _ = store.range(ObjectId(5)..ObjectId(2));
    }

    #[test]
    #[should_panic(expected = "range start and end are equal and excluded")]
    fn range_double_excluded_equal_panics_empty() {
        let store = ObjectStore::new();
        let _ = store.range((Bound::Excluded(ObjectId(5)), Bound::Excluded(ObjectId(5))));
    }

    #[test]
    #[should_panic(expected = "range start is greater than range end")]
    fn range_inverted_bounds_panics_dense_only() {
        let mut store = ObjectStore::new();
        store.insert(ObjectId(3), sample_object(ObjectId(3)));
        let _ = store.range(ObjectId(5)..ObjectId(2));
    }

    #[test]
    #[should_panic(expected = "range start and end are equal and excluded")]
    fn range_double_excluded_equal_panics_dense_only() {
        let mut store = ObjectStore::new();
        store.insert(ObjectId(5), sample_object(ObjectId(5)));
        let _ = store.range((Bound::Excluded(ObjectId(5)), Bound::Excluded(ObjectId(5))));
    }

    #[test]
    #[should_panic(expected = "range start is greater than range end")]
    fn range_inverted_bounds_panics_overflow_only() {
        let mut store = ObjectStore::new();
        store.insert(ObjectId(DENSE_LIMIT), sample_object(ObjectId(DENSE_LIMIT)));
        let _ = store.range(ObjectId(5)..ObjectId(2));
    }

    #[test]
    #[should_panic(expected = "range start and end are equal and excluded")]
    fn range_double_excluded_equal_panics_overflow_only() {
        let mut store = ObjectStore::new();
        store.insert(ObjectId(DENSE_LIMIT), sample_object(ObjectId(DENSE_LIMIT)));
        let _ = store.range((Bound::Excluded(ObjectId(5)), Bound::Excluded(ObjectId(5))));
    }

    #[test]
    #[should_panic(expected = "range start is greater than range end")]
    fn range_inverted_bounds_panics_mixed() {
        let mut store = ObjectStore::new();
        store.insert(ObjectId(3), sample_object(ObjectId(3)));
        store.insert(ObjectId(DENSE_LIMIT), sample_object(ObjectId(DENSE_LIMIT)));
        let _ = store.range(ObjectId(5)..ObjectId(2));
    }

    #[test]
    #[should_panic(expected = "range start and end are equal and excluded")]
    fn range_double_excluded_equal_panics_mixed() {
        let mut store = ObjectStore::new();
        store.insert(ObjectId(5), sample_object(ObjectId(5)));
        store.insert(ObjectId(DENSE_LIMIT), sample_object(ObjectId(DENSE_LIMIT)));
        let _ = store.range((Bound::Excluded(ObjectId(5)), Bound::Excluded(ObjectId(5))));
    }

    struct RawMap<'a>(&'a [(ObjectId, Object)]);

    impl Serialize for RawMap<'_> {
        fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
        where
            S: Serializer,
        {
            let mut map = serializer.serialize_map(Some(self.0.len()))?;
            for (k, v) in self.0 {
                map.serialize_entry(k, v)?;
            }
            map.end()
        }
    }

    struct HintedMapDeserializer<'de> {
        entries: &'de [(Vec<u8>, Vec<u8>)],
        hint: Option<usize>,
    }

    struct HintedMapAccess<'de> {
        entries: &'de [(Vec<u8>, Vec<u8>)],
        index: usize,
        hint: Option<usize>,
    }

    impl<'de> MapAccess<'de> for HintedMapAccess<'de> {
        type Error = postcard::Error;

        fn next_key_seed<K>(&mut self, seed: K) -> Result<Option<K::Value>, Self::Error>
        where
            K: serde::de::DeserializeSeed<'de>,
        {
            let Some((k_bytes, _)) = self.entries.get(self.index) else {
                return Ok(None);
            };
            let mut de = postcard::Deserializer::from_bytes(k_bytes);
            seed.deserialize(&mut de).map(Some)
        }

        fn next_value_seed<V>(&mut self, seed: V) -> Result<V::Value, Self::Error>
        where
            V: serde::de::DeserializeSeed<'de>,
        {
            let (_, v_bytes) = &self.entries[self.index];
            self.index += 1;
            let mut de = postcard::Deserializer::from_bytes(v_bytes);
            seed.deserialize(&mut de)
        }

        fn size_hint(&self) -> Option<usize> {
            self.hint
        }
    }

    impl<'de> Deserializer<'de> for HintedMapDeserializer<'de> {
        type Error = postcard::Error;

        fn deserialize_any<V>(self, visitor: V) -> Result<V::Value, Self::Error>
        where
            V: Visitor<'de>,
        {
            self.deserialize_map(visitor)
        }

        fn deserialize_map<V>(self, visitor: V) -> Result<V::Value, Self::Error>
        where
            V: Visitor<'de>,
        {
            visitor.visit_map(HintedMapAccess {
                entries: self.entries,
                index: 0,
                hint: self.hint,
            })
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
            bytes byte_buf option unit unit_struct newtype_struct seq tuple
            tuple_struct struct enum identifier ignored_any
        }
    }

    fn encode_entries(entries: &[(ObjectId, Object)]) -> Vec<(Vec<u8>, Vec<u8>)> {
        entries
            .iter()
            .map(|(k, v)| {
                (
                    postcard::to_allocvec(k).unwrap(),
                    postcard::to_allocvec(v).unwrap(),
                )
            })
            .collect()
    }

    struct InflatedHintIter<I> {
        inner: I,
        fake_lower: usize,
    }

    impl<I: Iterator> Iterator for InflatedHintIter<I> {
        type Item = I::Item;

        fn next(&mut self) -> Option<Self::Item> {
            self.inner.next()
        }

        fn size_hint(&self) -> (usize, Option<usize>) {
            (self.fake_lower, None)
        }
    }

    #[test]
    fn deserialize_prealloc_is_bounded_and_lazy() {
        const {
            assert!(MAX_PREALLOC_BYTES == 1 << 20);
            assert!(MAX_PREALLOC > 0);
        }
        let max_bytes = MAX_PREALLOC
            * (std::mem::size_of::<Option<Object>>() + std::mem::size_of::<ObjectId>())
            + MAX_PREALLOC.div_ceil(u64::BITS as usize) * std::mem::size_of::<u64>();
        assert!(max_bytes <= MAX_PREALLOC_BYTES);

        // Huge untrusted size_hint with 0 entries allocates zero dense capacity.
        let empty = ObjectStore::deserialize(HintedMapDeserializer {
            entries: &[],
            hint: Some(usize::MAX),
        })
        .unwrap();
        assert!(empty.is_empty());
        assert_eq!(empty.slots.capacity(), 0);
        assert_eq!(empty.keys.capacity(), 0);
        assert_eq!(empty.live_bits.capacity(), 0);

        // Huge untrusted size_hint with overflow-only entries allocates zero dense capacity.
        let template = sample_object(ObjectId(0));
        let make = |n: u32| {
            let mut o = template.clone();
            o.id = ObjectId(n);
            o
        };
        let overflow_only = [
            (ObjectId(DENSE_LIMIT), make(DENSE_LIMIT)),
            (ObjectId(DENSE_LIMIT + 1), make(DENSE_LIMIT + 1)),
        ];
        let encoded_ov = encode_entries(&overflow_only);
        let ov_store = ObjectStore::deserialize(HintedMapDeserializer {
            entries: &encoded_ov,
            hint: Some(usize::MAX),
        })
        .unwrap();
        assert_eq!(ov_store.len(), 2);
        assert_eq!(ov_store.slots.capacity(), 0);
        assert_eq!(ov_store.keys.capacity(), 0);
        assert_eq!(ov_store.live_bits.capacity(), 0);

        // Huge untrusted size_hint with one dense entry caps capacity to <= MAX_PREALLOC_BYTES.
        let one_dense = [(ObjectId(7), make(7))];
        let encoded_dense = encode_entries(&one_dense);
        let dense_store = ObjectStore::deserialize(HintedMapDeserializer {
            entries: &encoded_dense,
            hint: Some(usize::MAX),
        })
        .unwrap();
        assert_eq!(dense_store.len(), 1);
        assert!(dense_store.slots.capacity() <= MAX_PREALLOC);
        assert!(
            dense_store.slots.capacity() * std::mem::size_of::<Option<Object>>()
                <= MAX_PREALLOC_BYTES
        );

        // Hostile truncated postcard map header claiming u32::MAX entries fails cleanly.
        let hostile_header: [u8; 5] = [0xff, 0xff, 0xff, 0xff, 0x0f];
        assert!(postcard::from_bytes::<ObjectStore>(&hostile_header).is_err());

        // FromIterator also defers and caps dense pre-allocation.
        let from_ov: ObjectStore = InflatedHintIter {
            inner: overflow_only.into_iter(),
            fake_lower: usize::MAX,
        }
        .collect();
        assert_eq!(from_ov.len(), 2);
        assert_eq!(from_ov.slots.capacity(), 0);
    }

    #[test]
    fn deserialize_descending_and_duplicate_keys_matches_btreemap() {
        let template = sample_object(ObjectId(0));
        let make = |n: u32, health: i32| {
            let mut o = template.clone();
            o.id = ObjectId(n);
            o.health = health;
            o
        };

        // Case 1: Strictly descending dense IDs + duplicate dense & overflow keys
        // interleaved before and after the fallback transition.
        let mut pairs = vec![
            (ObjectId(DENSE_LIMIT + 5), make(DENSE_LIMIT + 5, 10)),
            (ObjectId(10), make(10, 100)),
            (ObjectId(20), make(20, 200)),
            // Triggers out-of-order fallback here (10 <= 20, also duplicates key 10).
            (ObjectId(10), make(10, 101)),
            (ObjectId(DENSE_LIMIT), make(DENSE_LIMIT, 300)),
        ];
        for i in (1..=200u32).rev() {
            pairs.push((ObjectId(i), make(i, (i as i32) * 3)));
        }
        // Later duplicate wins over earlier entries for both dense and overflow keys.
        pairs.push((ObjectId(10), make(10, 999)));
        pairs.push((ObjectId(200), make(200, 888)));
        pairs.push((ObjectId(1), make(1, 777)));
        pairs.push((ObjectId(DENSE_LIMIT - 1), make(DENSE_LIMIT - 1, 555)));
        pairs.push((ObjectId(DENSE_LIMIT + 5), make(DENSE_LIMIT + 5, 444)));
        pairs.push((ObjectId(DENSE_LIMIT - 1), make(DENSE_LIMIT - 1, 556)));

        let bytes = postcard::to_allocvec(&RawMap(&pairs)).unwrap();
        let store: ObjectStore = postcard::from_bytes(&bytes).unwrap();
        let map: BTreeMap<ObjectId, Object> = postcard::from_bytes(&bytes).unwrap();

        assert_eq!(store.len(), map.len());
        assert_eq!(store.dense_len, store.slots.len());
        assert!(store.keys.windows(2).all(|w| w[0] < w[1]));
        assert!(store.iter().eq(map.iter()));
        assert_eq!(store.get(&ObjectId(10)).unwrap().health, 999);
        assert_eq!(store.get(&ObjectId(200)).unwrap().health, 888);
        assert_eq!(store.get(&ObjectId(1)).unwrap().health, 777);
        assert_eq!(store.get(&ObjectId(DENSE_LIMIT - 1)).unwrap().health, 556);
        assert_eq!(store.get(&ObjectId(DENSE_LIMIT + 5)).unwrap().health, 444);
        assert_eq!(
            postcard::to_allocvec(&store).unwrap(),
            postcard::to_allocvec(&map).unwrap()
        );

        // Case 2: Immediate duplicate on the very first dense key.
        let dup_first = vec![
            (ObjectId(42), make(42, 1)),
            (ObjectId(42), make(42, 2)),
            (ObjectId(42), make(42, 3)),
        ];
        let dup_bytes = postcard::to_allocvec(&RawMap(&dup_first)).unwrap();
        let dup_store: ObjectStore = postcard::from_bytes(&dup_bytes).unwrap();
        let dup_map: BTreeMap<ObjectId, Object> = postcard::from_bytes(&dup_bytes).unwrap();
        assert_eq!(dup_store.len(), 1);
        assert!(dup_store.iter().eq(dup_map.iter()));
        assert_eq!(dup_store.get(&ObjectId(42)).unwrap().health, 3);

        // Case 3: FromIterator parity on the same unsorted/duplicate mixed input.
        let collected_store: ObjectStore = pairs.iter().cloned().collect();
        let collected_map: BTreeMap<ObjectId, Object> = pairs.into_iter().collect();
        assert_eq!(collected_store.len(), collected_map.len());
        assert!(collected_store.iter().eq(collected_map.iter()));
        assert_eq!(
            postcard::to_allocvec(&collected_store).unwrap(),
            postcard::to_allocvec(&collected_map).unwrap()
        );
    }
}
