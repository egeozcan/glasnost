//! Deterministic object table with O(1) dense lookup by [`ObjectId`].
//! Overflow IDs and out-of-order inserts without a vacant slot use an
//! ordered map with O(log n) lookup until dense keys can be merged in bulk.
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

use crate::rules::Kind;
use crate::world::{Object, ObjectId};

/// Sentinel slot index in `index_of` marking an absent object ID.
// nocite: design: perf (ObjectStore absent-slot sentinel)
const ABSENT: u32 = u32::MAX;

/// A dense ID temporarily kept in the ordered map until a bulk merge.
// nocite: design: perf (distinct from ABSENT and all valid dense slot numbers)
const STAGED: u32 = ABSENT - 1;

/// Exclusive ID limit for the O(1) dense index table. IDs at or above the
/// limit use the ordered overflow map. At most 4 MiB of entries are
/// initialized in `index_of`, whose reserved capacity can be larger.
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

/// Deterministic object map keyed by [`ObjectId`] in ascending key order.
#[derive(Clone, Default)]
pub struct ObjectStore {
    /// Dense lookup: a slot index in `slots`/`keys`, [`STAGED`] or [`ABSENT`].
    index_of: Vec<u32>,
    /// Keys of dense slots in strictly ascending [`ObjectId`] order (`keys.len() == slots.len()`).
    keys: Vec<ObjectId>,
    /// Dense object storage aligned with `keys`; `None` is a dead slot.
    slots: Vec<Option<Object>>,
    /// Bitset over `slots`: bit `i` is set iff `slots[i].is_some()`.
    live_bits: Vec<u64>,
    /// Bitset over `slots`: bit `i` is set iff `slots[i]` holds a non-terrain object.
    non_terrain_bits: Vec<u64>,
    /// Number of live objects in `slots`.
    dense_len: usize,
    /// Overflow IDs and older keys with no available dense slot. A temporary
    /// restoration (S-0203 claim 13) can come and go without moving survivors.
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
            non_terrain_bits: Vec::with_capacity(words),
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
        if words > self.non_terrain_bits.capacity() {
            self.non_terrain_bits
                .reserve(words - self.non_terrain_bits.len());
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

    /// Looks up an object by ID in O(1) for dense slots.
    #[inline]
    pub fn get(&self, id: &ObjectId) -> Option<&Object> {
        if let Some(&slot) = self.index_of.get(id.0 as usize) {
            if slot == ABSENT {
                return None;
            }
            if slot == STAGED {
                return self.overflow.get(id);
            }
            return self.slots[slot as usize].as_ref();
        }
        if !self.overflow.is_empty() {
            return self.overflow.get(id);
        }
        None
    }

    /// Looks up a mutable reference to an object by ID in O(1) for dense slots.
    #[inline]
    pub fn get_mut(&mut self, id: &ObjectId) -> Option<&mut Object> {
        if let Some(&slot) = self.index_of.get(id.0 as usize) {
            if slot == ABSENT {
                return None;
            }
            if slot == STAGED {
                return self.overflow.get_mut(id);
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
        if let Some(&slot) = self.index_of.get(idx) {
            match slot {
                ABSENT => {}
                STAGED => return self.overflow.insert(id, value),
                _ => {
                    let s = slot as usize;
                    let nt = value.kind != Kind::Terrain;
                    let old = self.slots[s].replace(value);
                    self.set_non_terrain_bit(s, nt);
                    return old;
                }
            }
        }
        // The usual case: IDs are allocated in increasing order.
        if self.keys.last().is_none_or(|&last| last < id) {
            self.push_dense_monotonic(id, value);
            return None;
        }
        // Reuse a matching or neighbouring hole without moving live objects.
        let slot = match self.keys.binary_search(&id) {
            Ok(slot) => slot,
            Err(pos) if pos > 0 && self.slots[pos - 1].is_none() => pos - 1,
            Err(pos) if self.slots[pos].is_none() => pos,
            Err(_) => {
                self.index_of[idx] = STAGED;
                return self.overflow.insert(id, value);
            }
        };
        debug_assert!(self.slots[slot].is_none());
        let nt = value.kind != Kind::Terrain;
        self.keys[slot] = id;
        self.slots[slot] = Some(value);
        self.set_live_bit(slot);
        self.set_non_terrain_bit(slot, nt);
        self.index_of[idx] = slot as u32;
        self.dense_len += 1;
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
        self.index_of[idx] = ABSENT;
        if slot == STAGED {
            return self.overflow.remove(id);
        }
        let slot = slot as usize;
        self.live_bits[slot >> WORD_SHIFT] &= !(1u64 << (slot & WORD_MASK));
        self.non_terrain_bits[slot >> WORD_SHIFT] &= !(1u64 << (slot & WORD_MASK));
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
        self.non_terrain_bits.clear();
        self.dense_len = 0;
        self.overflow.clear();
    }

    /// Retains only entries for which `f(&id, &mut obj)` returns `true`,
    /// visiting entries in ascending [`ObjectId`] order.
    pub fn retain<F>(&mut self, mut f: F)
    where
        F: FnMut(&ObjectId, &mut Object) -> bool,
    {
        self.merge_staged();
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
                    self.non_terrain_bits[word_idx] &= !(1u64 << tz);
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
            inner: self.range(..),
            remaining: self.len(),
        }
    }

    /// Iterates `(&ObjectId, &mut Object)` pairs in ascending [`ObjectId`] order.
    pub fn iter_mut(&mut self) -> IterMut<'_> {
        self.merge_staged();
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
        Keys { inner: self.iter() }
    }

    /// Iterates live `&Object` values in ascending [`ObjectId`] order.
    pub fn values(&self) -> Values<'_> {
        Values { inner: self.iter() }
    }

    /// Iterates live `&mut Object` values in ascending [`ObjectId`] order.
    pub fn values_mut(&mut self) -> ValuesMut<'_> {
        ValuesMut {
            inner: self.iter_mut(),
        }
    }

    /// Iterates live non-terrain `&Object` values in ascending [`ObjectId`]
    /// order, skipping `Kind::Terrain` slots in O(1) via `non_terrain_bits`.
    pub fn non_terrain_values(&self) -> NonTerrainValues<'_> {
        NonTerrainValues {
            keys: &self.keys,
            slots: &self.slots,
            bits: BitIter::new(&self.non_terrain_bits, 0, self.slots.len()),
            interleaved: self.has_staged(),
            overflow: self.overflow.iter(),
        }
    }

    /// Iterates live non-terrain `&mut Object` values in ascending [`ObjectId`]
    /// order, skipping `Kind::Terrain` slots in O(1) via `non_terrain_bits`.
    pub fn non_terrain_values_mut(&mut self) -> NonTerrainValuesMut<'_> {
        self.merge_staged();
        let end = self.slots.len();
        NonTerrainValuesMut {
            slots: &mut self.slots,
            base: 0,
            bits: BitIter::new(&self.non_terrain_bits, 0, end),
            overflow: self.overflow.values_mut(),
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
            interleaved: self.has_staged(),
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

    #[inline]
    fn set_non_terrain_bit(&mut self, slot: usize, non_terrain: bool) {
        let word = slot >> WORD_SHIFT;
        if word >= self.non_terrain_bits.len() {
            self.non_terrain_bits.resize(word + 1, 0);
        }
        let mask = 1u64 << (slot & WORD_MASK);
        if non_terrain {
            self.non_terrain_bits[word] |= mask;
        } else {
            self.non_terrain_bits[word] &= !mask;
        }
    }

    fn rebuild_non_terrain_bits(&mut self) {
        let words = self.slots.len().div_ceil(u64::BITS as usize);
        self.non_terrain_bits.clear();
        self.non_terrain_bits.resize(words, 0);
        for (i, slot) in self.slots.iter().enumerate() {
            if slot.as_ref().is_some_and(|o| o.kind != Kind::Terrain) {
                self.non_terrain_bits[i >> WORD_SHIFT] |= 1u64 << (i & WORD_MASK);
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
        self.rebuild_non_terrain_bits();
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
        let nt = value.kind != Kind::Terrain;
        self.keys.push(id);
        self.slots.push(Some(value));
        self.set_live_bit(slot);
        self.set_non_terrain_bit(slot, nt);
        self.index_of[idx] = slot as u32;
        self.dense_len += 1;
    }

    fn has_staged(&self) -> bool {
        self.overflow
            .first_key_value()
            .is_some_and(|(id, _)| id.0 < DENSE_LIMIT)
    }

    /// Merge all staged IDs in one backwards walk. Compact first so every
    /// source is live and every moved object has an empty destination.
    fn merge_staged(&mut self) {
        if !self.has_staged() {
            return;
        }
        let high = self.overflow.split_off(&ObjectId(DENSE_LIMIT));
        let staged = std::mem::replace(&mut self.overflow, high);
        if self.dense_len != self.slots.len() {
            self.compact();
        }
        let mut read = self.dense_len;
        self.dense_len += staged.len();
        self.keys.resize(self.dense_len, ObjectId(0));
        self.slots.resize_with(self.dense_len, || None);
        let mut write = self.dense_len;
        for (id, value) in staged.into_iter().rev() {
            while read > 0 && self.keys[read - 1] > id {
                read -= 1;
                write -= 1;
                let key = self.keys[read];
                self.keys[write] = key;
                self.slots[write] = self.slots[read].take();
                self.index_of[key.0 as usize] = write as u32;
            }
            write -= 1;
            self.keys[write] = id;
            self.slots[write] = Some(value);
            self.index_of[id.0 as usize] = write as u32;
        }
        debug_assert_eq!(write, read);
        self.fill_live_bits(self.dense_len);
        self.rebuild_non_terrain_bits();
    }

    /// Ordered sources append directly. Unsorted entries use the same
    /// distinct-key staging as individual inserts, with one merge at the end.
    fn extend_results<E>(
        &mut self,
        entries: impl Iterator<Item = Result<(ObjectId, Object), E>>,
        hint: usize,
    ) -> Result<(), E> {
        let mut reserve = hint.min(MAX_PREALLOC);
        for entry in entries {
            let (id, value) = entry?;
            if reserve > 0 && id.0 < DENSE_LIMIT {
                self.reserve_dense(reserve);
                reserve = 0;
            }
            self.insert(id, value);
        }
        self.merge_staged();
        Ok(())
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
                let mut store = ObjectStore::new();
                let hint = access.size_hint().unwrap_or(0);
                let entries = std::iter::from_fn(|| access.next_entry().transpose());
                store.extend_results(entries, hint)?;
                Ok(store)
            }
        }

        deserializer.deserialize_map(StoreVisitor)
    }
}

impl FromIterator<(ObjectId, Object)> for ObjectStore {
    fn from_iter<T: IntoIterator<Item = (ObjectId, Object)>>(iter: T) -> Self {
        let mut store = Self::new();
        store.extend(iter);
        store
    }
}

impl Extend<(ObjectId, Object)> for ObjectStore {
    fn extend<T: IntoIterator<Item = (ObjectId, Object)>>(&mut self, iter: T) {
        let iter = iter.into_iter();
        let hint = iter.size_hint().0;
        self.extend_results(iter.map(Ok::<_, std::convert::Infallible>), hint)
            .expect("an infallible iterator");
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

    fn into_iter(mut self) -> Self::IntoIter {
        self.merge_staged();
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
    fn peek_front(&mut self) -> Option<usize> {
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
        Some((self.lo_word << WORD_SHIFT) | self.front_word.trailing_zeros() as usize)
    }

    #[inline]
    fn next_front(&mut self) -> Option<usize> {
        let idx = self.peek_front()?;
        self.front_word &= self.front_word - 1;
        Some(idx)
    }

    #[inline]
    fn peek_back(&mut self) -> Option<usize> {
        if self.lo_word > self.hi_word {
            return None;
        }
        while self.lo_word < self.hi_word && self.back_word == 0 {
            self.hi_word -= 1;
            if self.hi_word > self.lo_word {
                self.back_word = self.live_bits[self.hi_word];
            }
        }
        let word = if self.lo_word == self.hi_word {
            self.front_word
        } else {
            self.back_word
        };
        if word == 0 {
            self.lo_word = self.hi_word + 1;
            return None;
        }
        Some((self.hi_word << WORD_SHIFT) | (WORD_MASK - word.leading_zeros() as usize))
    }

    #[inline]
    fn next_back(&mut self) -> Option<usize> {
        let idx = self.peek_back()?;
        let word = if self.lo_word == self.hi_word {
            &mut self.front_word
        } else {
            &mut self.back_word
        };
        *word &= !(1u64 << (idx & WORD_MASK));
        Some(idx)
    }
}

/// Iterator over `(&ObjectId, &Object)` entries of an [`ObjectStore`] in
/// ascending [`ObjectId`] order.
#[derive(Clone)]
pub struct Iter<'a> {
    inner: Range<'a>,
    remaining: usize,
}

impl<'a> Iterator for Iter<'a> {
    type Item = (&'a ObjectId, &'a Object);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let item = self.inner.next()?;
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
        let item = self.inner.next_back()?;
        self.remaining -= 1;
        Some(item)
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
    inner: Iter<'a>,
}

impl<'a> Iterator for Keys<'a> {
    type Item = &'a ObjectId;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.inner.next().map(|(k, _)| k)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl DoubleEndedIterator for Keys<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        self.inner.next_back().map(|(k, _)| k)
    }
}

impl ExactSizeIterator for Keys<'_> {}
impl FusedIterator for Keys<'_> {}

/// Iterator over `&Object` values of an [`ObjectStore`] in ascending
/// [`ObjectId`] order.
#[derive(Clone)]
pub struct Values<'a> {
    inner: Iter<'a>,
}

impl<'a> Iterator for Values<'a> {
    type Item = &'a Object;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.inner.next().map(|(_, v)| v)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl DoubleEndedIterator for Values<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        self.inner.next_back().map(|(_, v)| v)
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
    interleaved: bool,
    overflow: std::collections::btree_map::Range<'a, ObjectId, Object>,
}

impl<'a> Iterator for Range<'a> {
    type Item = (&'a ObjectId, &'a Object);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        // The usual case is a pure concatenation. For staged IDs peek at
        // the map cursor (cloning a Range never clones an object).
        if self.interleaved
            && let Some((id, _)) = self.overflow.clone().next()
            && self
                .bits
                .peek_front()
                .is_none_or(|idx| *id < self.keys[idx])
        {
            return self.overflow.next();
        }
        if let Some(idx) = self.bits.next_front() {
            return Some((&self.keys[idx], self.slots[idx].as_ref()?));
        }
        self.overflow.next()
    }
}

impl DoubleEndedIterator for Range<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        if (!self.interleaved
            || self.overflow.clone().next_back().is_some_and(|(id, _)| {
                self.bits.peek_back().is_none_or(|idx| *id > self.keys[idx])
            }))
            && let Some(item) = self.overflow.next_back()
        {
            return Some(item);
        }
        let idx = self.bits.next_back()?;
        Some((&self.keys[idx], self.slots[idx].as_ref()?))
    }
}

impl FusedIterator for Range<'_> {}

/// Iterator over non-terrain `&Object` values of an [`ObjectStore`] in
/// ascending [`ObjectId`] order.
#[derive(Clone)]
pub struct NonTerrainValues<'a> {
    keys: &'a [ObjectId],
    slots: &'a [Option<Object>],
    bits: BitIter<'a>,
    interleaved: bool,
    overflow: std::collections::btree_map::Iter<'a, ObjectId, Object>,
}

impl<'a> Iterator for NonTerrainValues<'a> {
    type Item = &'a Object;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.interleaved
                && let Some((id, _)) = self.overflow.clone().next()
                && self
                    .bits
                    .peek_front()
                    .is_none_or(|idx| *id < self.keys[idx])
            {
                let (_, v) = self.overflow.next()?;
                if v.kind != Kind::Terrain {
                    return Some(v);
                }
                continue;
            }
            if let Some(idx) = self.bits.next_front() {
                return self.slots[idx].as_ref();
            }
            let (_, v) = self.overflow.next()?;
            if v.kind != Kind::Terrain {
                return Some(v);
            }
        }
    }
}

impl FusedIterator for NonTerrainValues<'_> {}

/// Mutable iterator over non-terrain `&mut Object` values of an [`ObjectStore`]
/// in ascending [`ObjectId`] order.
pub struct NonTerrainValuesMut<'a> {
    slots: &'a mut [Option<Object>],
    base: usize,
    bits: BitIter<'a>,
    overflow: std::collections::btree_map::ValuesMut<'a, ObjectId, Object>,
}

impl<'a> Iterator for NonTerrainValuesMut<'a> {
    type Item = &'a mut Object;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if let Some(idx) = self.bits.next_front() {
            let rel = idx - self.base;
            let rest = std::mem::take(&mut self.slots);
            let (_, tail) = rest.split_at_mut(rel);
            let (slot, after) = tail.split_first_mut()?;
            self.slots = after;
            self.base = idx + 1;
            return slot.as_mut();
        }
        self.overflow.by_ref().find(|v| v.kind != Kind::Terrain)
    }
}

impl FusedIterator for NonTerrainValuesMut<'_> {}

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

    fn assert_lookups(
        store: &mut ObjectStore,
        map: &BTreeMap<ObjectId, Object>,
        ids: impl IntoIterator<Item = u32>,
    ) {
        assert_eq!(store.len(), map.len());
        for id in ids.into_iter().map(ObjectId) {
            assert_eq!(store.contains_key(&id), map.contains_key(&id), "{id:?}");
            assert_eq!(store.get(&id), map.get(&id), "{id:?}");
            assert_eq!(store.get_mut(&id).as_deref(), map.get(&id), "{id:?}");
        }
        assert!(store.iter().eq(map.iter()));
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
        assert!(store.slots.len() < 400);
        assert_lookups(&mut store, &map, 1..=400);
        let moved = ObjectId(399);
        assert_ne!(store.index_of[moved.0 as usize], 398);
        store.get_mut(&moved).unwrap().health += 1;
        map.get_mut(&moved).unwrap().health += 1;
        assert!(store.iter().eq(map.iter()));
        assert!(store.keys().eq(map.keys()));
        assert!(store.values().eq(map.values()));

        // Out-of-order re-inserts (both hitting compacted gaps and dead slots).
        for i in [5u32, 100, 101, 2, 349, 1, 200] {
            assert_eq!(
                store.insert(ObjectId(i), make(i)),
                map.insert(ObjectId(i), make(i))
            );
            assert_lookups(&mut store, &map, 1..=400);
        }
        // Remove and immediately re-insert (lift.rs / leftover.rs pattern).
        let removed = store.remove(&ObjectId(200)).unwrap();
        map.remove(&ObjectId(200));
        assert!(store.insert(ObjectId(200), removed.clone()).is_none());
        map.insert(ObjectId(200), removed);
        assert_lookups(&mut store, &map, 1..=400);

        // Overflow IDs (>= DENSE_LIMIT).
        let overflow = [DENSE_LIMIT, DENSE_LIMIT + 7, u32::MAX - 1];
        for i in overflow {
            assert_eq!(
                store.insert(ObjectId(i), make(i)),
                map.insert(ObjectId(i), make(i))
            );
        }
        assert_lookups(&mut store, &map, (1..=400).chain(overflow));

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
        assert_lookups(&mut store, &map, (1..=400).chain(overflow));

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
    fn duplicate_heavy_inputs_stage_one_object_per_distinct_key() {
        let template = sample_object(ObjectId(0));
        let entries = (0..4096).map(|health| {
            let mut object = template.clone();
            object.id = ObjectId([10, 4, DENSE_LIMIT][health as usize % 3]);
            object.health = health;
            (object.id, object)
        });
        let mut staged = ObjectStore::new();
        for (id, object) in entries.clone() {
            staged.insert(id, object);
            assert_eq!(staged.slots.len(), 1);
            assert!(staged.overflow.len() <= 2);
        }
        let entries: Vec<_> = entries.collect();
        let bytes = postcard::to_allocvec(&RawMap(&entries)).unwrap();
        let decoded: ObjectStore = postcard::from_bytes(&bytes).unwrap();
        let collected: ObjectStore = entries.iter().cloned().collect();
        let map: BTreeMap<_, _> = entries.into_iter().collect();
        for store in [decoded, collected] {
            assert!(store.iter().eq(map.iter()));
            assert_eq!(store.slots.len(), 2);
            assert!(store.slots.capacity() <= MAX_PREALLOC);
            assert_eq!(store.overflow.len(), 1);
        }
    }

    // spec: S-0203 claim 13 (temporary restoration of older keys in creation order)
    #[test]
    fn post_compaction_restorations_do_not_shift_survivors_and_extend_merges_once() {
        let template = sample_object(ObjectId(0));
        let make = |n: u32| {
            let mut o = template.clone();
            o.id = ObjectId(n);
            (o.id, o)
        };
        let mut store: ObjectStore = (0..1024).map(make).collect();
        let mut map: BTreeMap<_, _> = (0..1024).map(make).collect();
        store.retain(|id, _| id.0 % 4 == 3);
        map.retain(|id, _| id.0 % 4 == 3);
        assert_lookups(&mut store, &map, 0..1024);
        assert_eq!(store.slots.len(), 256);
        let survivors = store.keys.clone();
        for n in (0..1024).filter(|n| n % 4 != 3) {
            let (id, object) = make(n);
            assert!(store.insert(id, object).is_none());
            assert_eq!(store.index_of[n as usize], STAGED);
            assert_eq!(store.get(&id).unwrap().id, id);
            assert_eq!(store.remove(&id).unwrap().id, id);
            assert!(store.overflow.is_empty());
        }
        assert_eq!(store.keys, survivors);
        assert_lookups(&mut store, &map, 0..1024);

        // A mixture of holes, staged and overflow IDs exercises both ends
        // of a range before mutation or bulk insertion folds the keys in.
        for n in [0, 10, 318, 1000, DENSE_LIMIT, u32::MAX] {
            let (k, v) = make(n);
            store.insert(k, v.clone());
            map.insert(k, v);
        }
        store.remove(&ObjectId(499));
        map.remove(&ObjectId(499));
        let all_ids = || (0..1024).chain([DENSE_LIMIT, u32::MAX]);
        assert_lookups(&mut store, &map, all_ids());
        let pattern = &[false, true, true, false];
        assert_interleaved_exact_eq(store.iter(), map.iter(), pattern);
        assert_interleaved_exact_eq(store.keys(), map.keys(), pattern);
        assert_interleaved_exact_eq(store.values(), map.values(), pattern);
        let bounds = ObjectId(10)..=ObjectId(1000);
        assert_interleaved_eq(store.range(bounds.clone()), map.range(bounds), pattern);
        assert_eq!(
            postcard::to_allocvec(&store).unwrap(),
            postcard::to_allocvec(&map).unwrap()
        );
        assert_interleaved_exact_eq(store.clone().into_iter(), map.clone().into_iter(), pattern);
        let mut retained = store.clone();
        retained.retain(|_, _| true);
        assert_lookups(&mut retained, &map, all_ids());
        store.extend((0..1024).rev().map(make));
        map.extend((0..1024).rev().map(make));
        assert!(!store.has_staged());
        assert_eq!(store.slots.len(), 1024);
        assert_lookups(&mut store, &map, all_ids());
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

    #[test]
    fn non_terrain_values_matches_filtered_values_across_states() {
        let mut store = ObjectStore::new();
        let make = |n: u32, kind: Kind| {
            let mut o = sample_object(ObjectId(n));
            o.kind = kind;
            o
        };
        // Dense monotonic insertions mixing terrain and non-terrain across multiple 64-bit words.
        // nocite: synthetic test IDs covering >2 bitset words
        for i in 0..160u32 {
            let kind = if i % 3 == 0 {
                Kind::Terrain
            } else {
                Kind::Vehicle
            };
            store.insert(ObjectId(i), make(i, kind));
        }
        // Out-of-order staged dense insertion + overflow entries.
        store.insert(
            ObjectId(DENSE_LIMIT + 1),
            make(DENSE_LIMIT + 1, Kind::Terrain),
        );
        store.insert(
            ObjectId(DENSE_LIMIT + 2),
            make(DENSE_LIMIT + 2, Kind::Infantry),
        );
        store.insert(ObjectId(5), make(5, Kind::Terrain)); // overwrite Vehicle -> Terrain
        store.insert(ObjectId(6), make(6, Kind::Building)); // overwrite Terrain -> Building
        // Remove many entries to trigger compaction and test both before and after.
        for i in (0..120u32).step_by(2) {
            store.remove(&ObjectId(i));
        }
        // Stage an out-of-order dense ID below max key.
        store.insert(ObjectId(4), make(4, Kind::Aircraft));
        store.insert(ObjectId(8), make(8, Kind::Terrain));

        let check_parity = |s: &ObjectStore| {
            let want: Vec<ObjectId> = s
                .values()
                .filter(|o| o.kind != Kind::Terrain)
                .map(|o| o.id)
                .collect();
            let got: Vec<ObjectId> = s.non_terrain_values().map(|o| o.id).collect();
            assert_eq!(got, want, "non_terrain_values mismatch");
        };
        check_parity(&store);

        // Mutate through non_terrain_values_mut and verify exact ID set and health update.
        let mut mut_ids = Vec::new();
        for o in store.non_terrain_values_mut() {
            o.health = 777;
            mut_ids.push(o.id);
        }
        let want_ids: Vec<ObjectId> = store
            .values()
            .filter(|o| o.kind != Kind::Terrain)
            .map(|o| o.id)
            .collect();
        assert_eq!(mut_ids, want_ids);
        for o in store.values() {
            if o.kind == Kind::Terrain {
                assert_ne!(o.health, 777);
            } else {
                assert_eq!(o.health, 777);
            }
        }

        // Round-trip through serde (deserialized store rebuilds non_terrain_bits).
        let bytes = postcard::to_allocvec(&store).unwrap();
        let loaded: ObjectStore = postcard::from_bytes(&bytes).unwrap();
        check_parity(&loaded);
    }
}
