//! The update order and the turn pass (S-0203 claims 2 to 4, 10 and 11).

use std::collections::BTreeMap;

use serde::ser::SerializeStruct;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::world::ObjectId;

/// Sentinel written into `order` for deferred removal during a turn pass,
/// compacted away in [`UpdateOrder::end_pass`].
// nocite: design: perf (UpdateOrder deferred tombstone sentinel during a turn pass)
const TOMBSTONE: ObjectId = ObjectId(u32::MAX);

/// Exclusive ID limit for the O(1) dense `pos_by_id` table. IDs at or above
/// the limit use `pos_overflow`. At most 4 MiB of entries are initialized in
/// the dense vector, whose reserved capacity can be larger.
// nocite: design: perf (UpdateOrder dense index bound, 1 << 19 u64 entries = 4 MiB)
const DENSE_LIMIT: u32 = 1 << 19;

/// Bit shift placing the 32-bit generation tag in the upper half of each
/// `pos_by_id` entry (`(gen << 32) | pos`).
// nocite: design: perf (u64 bit layout: high 32 bits = generation, low 32 bits = slot index)
const GEN_SHIFT: u32 = 32;

/// The sequence in which objects take their turns, and the state of a turn
/// pass in progress.
#[derive(Clone, Debug, Default)]
pub struct UpdateOrder {
    /// Objects in play, in the order of entering play (S-0203 claim 3).
    /// Edit this vector directly only between passes. During a pass use
    /// `enter` and `leave` so the cursor, pending skips and index stay in sync.
    pub order: Vec<ObjectId>,
    /// Index of the current object during a turn pass.
    cur: Option<u32>,
    /// The current object left play during its turn.
    cur_gone: bool,
    /// Counting removals during the current turn (S-0203 claim 10).
    skips: u32,
    /// A turn pass is running.
    in_pass: bool,
    /// Derived O(1) index: `pos_by_id[id.0]` packs `((gen as u64) << 32) | (pos as u64)`.
    /// A tag of `0` or any tag `!= index_gen` means absent.
    pos_by_id: Vec<u64>,
    /// Derived O(log n) overflow index for IDs `>= DENSE_LIMIT`.
    pos_overflow: BTreeMap<ObjectId, u32>,
    /// Active generation tag for `pos_by_id` (`0` = invalid/never activated).
    index_gen: u32,
    /// Whether `pos_by_id`/`pos_overflow` is populated and synced with `order`.
    indexed: bool,
    /// Exact sequence indexed by the position tables. Compare contiguous
    /// slices at pass start instead of looking up each ID in the overflow tree.
    indexed_order: Vec<ObjectId>,
    /// Number of [`TOMBSTONE`] slots currently in `order` during a turn pass.
    dead_count: usize,
    /// Whether `order` contains duplicate IDs from direct edits or ID reuse.
    has_dups: bool,
    /// Whether `order` holds a live entry equal to [`TOMBSTONE`] (`ObjectId(u32::MAX)`).
    has_max_id: bool,
    /// Immediate removal is needed only while duplicates or a real
    /// `TOMBSTONE` ID are present in an active pass.
    immediate_mode: bool,
}

/// Wire representation matching the five serialized fields of [`UpdateOrder`].
#[derive(Deserialize)]
#[serde(rename = "UpdateOrder")]
struct UpdateOrderRepr {
    order: Vec<ObjectId>,
    cur: Option<u32>,
    cur_gone: bool,
    skips: u32,
    in_pass: bool,
}

impl Serialize for UpdateOrder {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        // nocite: design: serde wire format (UpdateOrder has 5 serialized fields)
        let mut state = serializer.serialize_struct("UpdateOrder", 5)?;
        if self.dead_count == 0 {
            state.serialize_field("order", &self.order)?;
            state.serialize_field("cur", &self.cur)?;
        } else {
            let mut live = Vec::with_capacity(self.order.len().saturating_sub(self.dead_count));
            live.extend(self.live_iter());
            let logical_cur = self.logical_cur();
            state.serialize_field("order", &live)?;
            state.serialize_field("cur", &logical_cur)?;
        }
        state.serialize_field("cur_gone", &self.cur_gone)?;
        state.serialize_field("skips", &self.skips)?;
        state.serialize_field("in_pass", &self.in_pass)?;
        state.end()
    }
}

impl<'de> Deserialize<'de> for UpdateOrder {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let repr = UpdateOrderRepr::deserialize(deserializer)?;
        let mut u = Self {
            order: repr.order,
            cur: repr.cur,
            cur_gone: repr.cur_gone,
            skips: repr.skips,
            in_pass: repr.in_pass,
            ..Self::default()
        };
        u.rebuild_index();
        Ok(u)
    }
}

impl PartialEq for UpdateOrder {
    fn eq(&self, other: &Self) -> bool {
        if self.cur_gone != other.cur_gone
            || self.skips != other.skips
            || self.in_pass != other.in_pass
        {
            return false;
        }
        if self.dead_count == 0 && other.dead_count == 0 {
            return self.cur == other.cur && self.order == other.order;
        }
        self.logical_cur() == other.logical_cur() && self.live_iter().eq(other.live_iter())
    }
}

impl Eq for UpdateOrder {}

impl UpdateOrder {
    #[inline]
    fn live_iter(&self) -> impl Iterator<Item = ObjectId> + '_ {
        let has_tombstones = self.dead_count > 0;
        self.order
            .iter()
            .copied()
            .filter(move |&id| !has_tombstones || id != TOMBSTONE)
    }

    #[inline]
    fn logical_cur(&self) -> Option<u32> {
        if self.dead_count == 0 {
            return self.cur;
        }
        self.cur.map(|c| {
            // A standalone decode may put the cursor past the end. Only
            // removals before it shift it back (S-0203 claim 10).
            let end = (c as usize).min(self.order.len());
            let removed = self.order[..end]
                .iter()
                .filter(|&&id| id == TOMBSTONE)
                .count() as u32;
            c - removed
        })
    }

    #[inline]
    fn raw_pos(&self, id: ObjectId) -> Option<u32> {
        if id.0 < DENSE_LIMIT {
            let entry = *self.pos_by_id.get(id.0 as usize)?;
            let tag = (entry >> GEN_SHIFT) as u32;
            return (tag == self.index_gen && tag != 0).then_some(entry as u32);
        }
        if !self.pos_overflow.is_empty() {
            return self.pos_overflow.get(&id).copied();
        }
        None
    }

    #[inline]
    fn set_pos(&mut self, id: ObjectId, pos: u32) {
        debug_assert!(self.index_gen != 0);
        if id.0 < DENSE_LIMIT {
            let idx = id.0 as usize;
            if idx >= self.pos_by_id.len() {
                self.pos_by_id.resize(idx + 1, 0);
            }
            self.pos_by_id[idx] = (u64::from(self.index_gen) << GEN_SHIFT) | u64::from(pos);
        } else {
            self.pos_overflow.insert(id, pos);
        }
    }

    #[inline]
    fn clear_pos(&mut self, id: ObjectId) {
        if id.0 < DENSE_LIMIT {
            if let Some(slot) = self.pos_by_id.get_mut(id.0 as usize) {
                *slot = 0;
            }
        } else {
            self.pos_overflow.remove(&id);
        }
    }

    /// Resets the dense index in O(1) by advancing the
    /// generation tag (wrapping safely with a full clear only once every 2^32
    /// resets) and clearing any overflow entries.
    #[inline]
    fn reset_index(&mut self) {
        self.index_gen = self.index_gen.wrapping_add(1);
        if self.index_gen == 0 {
            self.pos_by_id.fill(0);
            self.index_gen = 1;
        }
        self.pos_overflow.clear();
        self.indexed = true;
        self.indexed_order.clear();
        self.has_dups = false;
        self.has_max_id = false;
    }

    /// Appends `id` to `order` without updating the derived index.
    #[inline]
    fn append_raw(&mut self, id: ObjectId) {
        self.order.push(id);
        if id == TOMBSTONE {
            self.has_max_id = true;
        }
    }

    /// Appends `id` to `order` and records its slot in the active derived index.
    #[inline]
    fn append_indexed(&mut self, id: ObjectId) {
        let slot = self.order.len() as u32;
        self.append_raw(id);
        self.set_pos(id, slot);
        self.indexed_order.push(id);
    }

    /// Appends `id` during a running turn pass, switching to immediate mode and
    /// compacting tombstones first if `id` collides with [`TOMBSTONE`].
    #[inline]
    fn append_in_pass(&mut self, id: ObjectId) {
        debug_assert!(self.indexed);
        if id == TOMBSTONE {
            self.compact_in_pass();
            self.immediate_mode = true;
        }
        self.append_indexed(id);
    }

    /// Linear even for a pass consisting entirely of overflow IDs.
    fn index_matches_order(&self) -> bool {
        self.indexed && self.indexed_order == self.order
    }

    /// Rebuilds the index in one walk, with logarithmic work per overflow ID.
    fn rebuild_index(&mut self) {
        self.reset_index();
        for i in 0..self.order.len() {
            let id = self.order[i];
            if id == TOMBSTONE {
                self.has_max_id = true;
            }
            if self.raw_pos(id).is_some() {
                self.has_dups = true;
            } else {
                self.set_pos(id, i as u32);
            }
        }
        self.indexed_order.clone_from(&self.order);
        self.immediate_mode = self.in_pass && (self.has_dups || self.has_max_id);
    }

    /// Compacts deferred tombstones in `self.order` during a pass, updating
    /// `self.cur` and the derived index before immediate removal or recovery.
    fn compact_in_pass(&mut self) {
        if self.dead_count == 0 {
            return;
        }
        let new_cur = self.logical_cur();
        let mut write: usize = 0;
        for read in 0..self.order.len() {
            let id = self.order[read];
            if id == TOMBSTONE {
                continue;
            }
            self.order[write] = id;
            write += 1;
        }
        self.order.truncate(write);
        self.dead_count = 0;
        self.cur = new_cur;
        self.rebuild_index();
    }

    // spec: S-0203 claims 3 and 10 (remove the current occurrence first, even
    // when a caller has advanced the cursor before starting a pass)
    fn removal_position(&self, id: ObjectId) -> Option<usize> {
        self.cur
            .map(|c| c as usize)
            .filter(|&p| self.order.get(p) == Some(&id))
            .or_else(|| self.order.iter().position(|&o| o == id))
    }

    /// Immediate `Vec::remove` fallback during a pass when `immediate_mode` is
    /// active (duplicates or [`TOMBSTONE`] present as a real object ID).
    // spec: S-0203 claims 3, 4 and 10
    fn leave_fallback_in_pass(&mut self, id: ObjectId, removal_skip: bool) {
        self.compact_in_pass();
        let Some(p) = self.removal_position(id) else {
            return;
        };
        self.order.remove(p);
        if let Some(cur) = self.cur {
            let cur_idx = cur as usize;
            let current = p == cur_idx && !self.cur_gone;
            if p < cur_idx || current {
                if removal_skip {
                    self.skips += 1;
                }
                if current {
                    self.cur_gone = true;
                } else {
                    self.cur = Some(cur - 1);
                }
            }
        }
        self.rebuild_index();
    }

    /// Check the slot before trusting it, even if an unsupported direct edit
    /// occurred mid-pass. An arbitrary replacement on a cache miss cannot be
    /// detected in constant time, hence the restriction on edits to `order`.
    fn stale_slot(&self, id: ObjectId, pos: Option<u32>) -> bool {
        self.indexed_order.len() != self.order.len()
            || pos.is_some_and(|p| self.order.get(p as usize) != Some(&id))
    }

    fn pass_position(&mut self, id: ObjectId) -> Option<u32> {
        let pos = self.raw_pos(id);
        if !self.stale_slot(id, pos) {
            return pos;
        }
        if self.dead_count > 0 {
            self.compact_in_pass();
        } else {
            self.rebuild_index();
        }
        self.raw_pos(id)
    }

    /// Relative position during a pass costs O(1) for dense IDs and O(log n)
    /// for overflow IDs. Outside a pass, direct edits require a linear scan.
    #[inline]
    pub fn position(&self, id: ObjectId) -> Option<usize> {
        if self.in_pass {
            debug_assert!(self.indexed);
            let pos = self.raw_pos(id);
            if !self.stale_slot(id, pos) {
                return pos.map(|p| p as usize);
            }
            if id == TOMBSTONE && self.dead_count > 0 {
                return None;
            }
        }
        self.order.iter().position(|&o| o == id)
    }

    /// Whether an object is in play.
    #[inline]
    pub fn contains(&self, id: ObjectId) -> bool {
        if self.in_pass {
            return self.position(id).is_some();
        }
        if self.indexed
            && !self.has_dups
            && self.indexed_order.len() == self.order.len()
            && let Some(p) = self.raw_pos(id)
            && self.order.get(p as usize) == Some(&id)
        {
            return true;
        }
        self.order.contains(&id)
    }

    /// An object enters play: it goes to the end of the order (S-0203
    /// claim 3), and takes a turn later in a running pass (claim 4).
    pub fn enter(&mut self, id: ObjectId) {
        // spec: S-0203 claim 3 (appending; an object that enters again goes to the end)
        if self.in_pass {
            debug_assert!(self.indexed);
            if self.pass_position(id).is_some() {
                return;
            }
            self.append_in_pass(id);
            return;
        }
        if self.order.is_empty() {
            self.reset_index();
            self.append_indexed(id);
            return;
        }
        if self.indexed && self.indexed_order.len() == self.order.len() {
            if let Some(p) = self.raw_pos(id) {
                if self.order.get(p as usize) == Some(&id) {
                    return;
                }
                self.indexed = false;
            } else {
                if self.order.contains(&id) {
                    self.indexed = false;
                    return;
                }
                self.append_indexed(id);
                return;
            }
        } else {
            self.indexed = false;
        }
        if self.order.contains(&id) {
            return;
        }
        self.append_raw(id);
    }

    /// Appends a newly created object without a linear search. If the ID
    /// counter wraps, an earlier occurrence keeps its position in the index.
    pub fn enter_new(&mut self, id: ObjectId) {
        // spec: S-0203 claim 3 (appending)
        if self.in_pass {
            if self.pass_position(id).is_some() {
                self.compact_in_pass();
                self.immediate_mode = true;
                self.has_dups = true;
                self.append_raw(id);
                self.indexed_order.push(id);
            } else {
                self.append_in_pass(id);
            }
            return;
        }
        if self.order.is_empty() {
            self.reset_index();
            self.append_indexed(id);
            return;
        }
        if self.indexed
            && self.indexed_order.len() == self.order.len()
            && self.raw_pos(id).is_none()
        {
            self.append_indexed(id);
        } else {
            self.indexed = false;
            self.append_raw(id);
        }
    }

    /// An object leaves play. During a turn pass, a removal of the current
    /// object or of one before it is a counting removal: with
    /// `quirks.update_order_removal_skip` it costs the next object its turn
    /// (S-0203 claim 10). When a destroyed object leaves play is S-0203
    /// claim 6: at the moment of the damage as a rule, later for the
    /// exceptions S-0312 owns (sinking, crashing, exploding or sold
    /// buildings, passengers that get out); the combat code (M4) calls this
    /// at that moment.
    pub fn leave(&mut self, id: ObjectId, removal_skip: bool) {
        if !self.in_pass {
            // spec: S-0203 claim 10 (a removal while the turn pass is not running costs nobody a turn)
            let Some(p) = self.removal_position(id) else {
                return;
            };
            self.order.remove(p);
            self.indexed = false;
            return;
        }
        debug_assert!(self.indexed);
        let Some(p_u32) = self.pass_position(id) else {
            return;
        };
        if self.immediate_mode {
            self.leave_fallback_in_pass(id, removal_skip);
            return;
        }
        // The current object leaving in its own turn is the common case
        // (an ended animation): O(1) lookup for dense IDs.
        let p = p_u32 as usize;
        self.order[p] = TOMBSTONE;
        self.indexed_order[p] = TOMBSTONE;
        self.dead_count += 1;
        self.clear_pos(id);
        if let Some(cur) = self.cur {
            let cur_idx = cur as usize;
            // spec: S-0203 claim 10 (a removal counts when the object is the current one or stands before it; once the current one has left, any object that stood after it costs nobody a turn)
            let current = p == cur_idx && !self.cur_gone;
            if p < cur_idx || current {
                if removal_skip {
                    self.skips += 1;
                }
                if current {
                    self.cur_gone = true;
                }
            }
        }
    }

    /// Starts a turn pass.
    pub fn begin_pass(&mut self) {
        // A restart discards the old cursor, but its removals still stand.
        if self.dead_count > 0 {
            self.end_pass();
        }
        if !self.index_matches_order() {
            self.rebuild_index();
        }
        self.in_pass = true;
        self.cur = None;
        self.cur_gone = false;
        self.skips = 0;
        self.dead_count = 0;
        self.immediate_mode = self.has_dups || self.has_max_id;
    }

    /// The next object to take its turn, applying the skips that the last
    /// turn's counting removals caused (S-0203 claim 10). `None` ends the
    /// pass.
    pub fn next_turn(&mut self) -> Option<ObjectId> {
        let mut i = match self.cur {
            None => 0,
            Some(c) if self.cur_gone => c as usize,
            Some(c) => (c as usize) + 1,
        };
        // spec: S-0203 claim 10 (k counting removals make the k live objects directly after miss their turns)
        let mut to_skip = self.skips;
        self.skips = 0;
        self.cur_gone = false;
        while i < self.order.len() {
            let id = self.order[i];
            if self.dead_count > 0 && id == TOMBSTONE {
                i += 1;
                continue;
            }
            if to_skip > 0 {
                to_skip -= 1;
                i += 1;
                continue;
            }
            self.cur = Some(i as u32);
            return Some(id);
        }
        self.cur = Some(self.order.len() as u32);
        None
    }

    /// Map overflow positions in one tree traversal. Before moving any IDs,
    /// reuse each overflow entry's old slot in the validated snapshot for
    /// its destination. Restore those slots as we consume them, including
    /// the unshifted prefix that compaction will leave untouched.
    fn shift_overflow_positions(&mut self) {
        let mut removed = 0;
        for (read, &id) in self.order.iter().enumerate() {
            if id == TOMBSTONE {
                removed += 1;
            } else if id.0 >= DENSE_LIMIT {
                self.indexed_order[read] = ObjectId((read - removed) as u32);
            }
        }
        for pos in self.pos_overflow.values_mut() {
            let read = *pos as usize;
            *pos = self.indexed_order[read].0;
            self.indexed_order[read] = self.order[read];
        }
    }

    /// Ends a turn pass, compacting any deferred tombstones once.
    pub fn end_pass(&mut self) {
        if self.dead_count > 0 && !self.index_matches_order() {
            // A direct edit also makes the compaction destinations stale.
            self.compact_in_pass();
        }
        if self.dead_count > 0 {
            if !self.pos_overflow.is_empty() {
                self.shift_overflow_positions();
            }
            let mut write: usize = 0;
            for read in 0..self.order.len() {
                let id = self.order[read];
                if id == TOMBSTONE {
                    continue;
                }
                if write != read {
                    self.order[write] = id;
                    self.indexed_order[write] = id;
                    if id.0 < DENSE_LIMIT {
                        self.set_pos(id, write as u32);
                    }
                }
                write += 1;
            }
            self.order.truncate(write);
            self.dead_count = 0;
            self.indexed_order.truncate(write);
        }
        self.in_pass = false;
        self.cur = None;
        self.cur_gone = false;
        self.skips = 0;
        self.immediate_mode = false;
    }

    /// Whether a turn pass is running.
    pub fn in_pass(&self) -> bool {
        self.in_pass
    }

    /// Whether the order is consistent between ticks (not mid-pass).
    pub fn is_consistent(&self) -> bool {
        !self.in_pass
            && self.cur.is_none()
            && !self.cur_gone
            && self.skips == 0
            && self.dead_count == 0
            && !self.immediate_mode
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// A miniature world of firers, targets and projectiles that reproduces
    /// the volleys of S-0203 scenario O8: each firer appends a projectile;
    /// a projectile detonates in its first turn, hits its target and leaves
    /// play; a lethal hit removes the target too.
    #[derive(Default)]
    struct Mini {
        order: UpdateOrder,
        /// projectile → target
        flying: BTreeMap<ObjectId, ObjectId>,
        /// firer → target
        firers: BTreeMap<ObjectId, ObjectId>,
        /// targets with hit points
        hp: BTreeMap<ObjectId, i32>,
        next: u32,
        hits: Vec<(ObjectId, u32)>,
    }

    impl Mini {
        fn tick(&mut self, t: u32, fire: bool) {
            self.order.begin_pass();
            while let Some(id) = self.order.next_turn() {
                if let Some(&target) = self.firers.get(&id) {
                    if fire {
                        self.next += 1;
                        let p = ObjectId(1000 + self.next);
                        self.flying.insert(p, target);
                        self.order.enter(p);
                    }
                } else if let Some(target) = self.flying.remove(&id) {
                    self.hits.push((target, t));
                    let hp = self.hp.entry(target).or_insert(1);
                    *hp -= 1;
                    if *hp <= 0 {
                        self.order.leave(target, true);
                    }
                    self.order.leave(id, true);
                }
            }
            self.order.end_pass();
        }

        fn hit_tick(&self, target: u32) -> Option<u32> {
            self.hits
                .iter()
                .find(|h| h.0 == ObjectId(target))
                .map(|h| h.1)
        }
    }

    fn o8(lethal: bool, firers: u32) -> Mini {
        let mut m = Mini::default();
        // Targets W1 … Wn (IDs 1 …), then firers F1 … Fn (IDs 101 …).
        for i in 1..=firers {
            m.order.enter(ObjectId(i));
            m.hp.insert(ObjectId(i), if lethal && i == 1 { 1 } else { 100 });
        }
        for i in 1..=firers {
            m.order.enter(ObjectId(100 + i));
            m.firers.insert(ObjectId(100 + i), ObjectId(i));
        }
        m.tick(10, true);
        for t in 11..15 {
            m.tick(t, false);
        }
        m
    }

    // spec: S-0203 claim 10 and scenario O8 variant (a) (non-lethal: W1 n, W2 n + 1, W3 n)
    #[test]
    fn o8_non_lethal() {
        let m = o8(false, 3);
        assert_eq!(
            (m.hit_tick(1), m.hit_tick(2), m.hit_tick(3)),
            (Some(10), Some(11), Some(10))
        );
    }

    // spec: S-0203 claim 10 and scenario O8 variant (a) (lethal: W1 n, W2 n + 1, W3 n + 2); S-0203 claim 5 (revision 40: P3, fired in tick n, loses its first turn to removals in n and again in n + 1, so its first turn is in n + 2, the first tick in which no removal costs it the turn) and S-0306 State and ordering (revision 38: n + 1 or later)
    #[test]
    fn o8_lethal() {
        let m = o8(true, 3);
        assert_eq!(
            (m.hit_tick(1), m.hit_tick(2), m.hit_tick(3)),
            (Some(10), Some(11), Some(12))
        );
    }

    // spec: S-0203 claim 10 and scenario O12 (a removal counts although the removed object missed its turn)
    #[test]
    fn o12_removed_after_missed_turn() {
        // Order: W (1), U (2), F1 (101), F2 (102), F3 (103). In tick c, W
        // leaves play in its own turn, so U misses its turn; F1's projectile
        // then destroys U (standing before it): two counting removals.
        let mut o = UpdateOrder::default();
        for id in [1, 2, 101, 102, 103] {
            o.enter(ObjectId(id));
        }
        let mut hits = Vec::new();
        let mut proj: BTreeMap<ObjectId, Option<ObjectId>> = BTreeMap::new();
        for t in 0..3u32 {
            o.begin_pass();
            while let Some(id) = o.next_turn() {
                match id.0 {
                    1 if t == 0 => o.leave(ObjectId(1), true),
                    101..=103 if t == 0 => {
                        let p = ObjectId(id.0 + 100);
                        proj.insert(p, if id.0 == 101 { Some(ObjectId(2)) } else { None });
                        o.enter(p);
                    }
                    201..=203 => {
                        hits.push((id.0, t));
                        if let Some(Some(u)) = proj.get(&id) {
                            o.leave(*u, true);
                        }
                        o.leave(id, true);
                    }
                    _ => {}
                }
            }
            o.end_pass();
        }
        // F1's projectile in tick 0; F2's in tick 1; F3's in tick 2.
        assert_eq!(hits, vec![(201, 0), (202, 1), (203, 2)]);
    }

    // spec: S-0203 claim 10 (a removal of an object that stands after the current one costs nobody a turn: after the current object has left play in its own turn, the object that stood directly after it still stands after it)
    #[test]
    fn current_leaves_then_its_follower_leaves() {
        let mut o = UpdateOrder::default();
        for id in 1..=5 {
            o.enter(ObjectId(id));
        }
        o.begin_pass();
        let mut seen = Vec::new();
        while let Some(id) = o.next_turn() {
            seen.push(id.0);
            if id.0 == 1 {
                // The current object leaves play, then the object directly after it.
                o.leave(ObjectId(1), true);
                o.leave(ObjectId(2), true);
            }
        }
        o.end_pass();
        // One counting removal (object 1): object 3 misses its turn, 4 and 5 act.
        assert_eq!(seen, vec![1, 4, 5]);
    }

    // spec: S-0203 claim 10 (the same two removals in the other order: one counting removal)
    #[test]
    fn follower_leaves_then_the_current_object_leaves() {
        let mut o = UpdateOrder::default();
        for id in 1..=5 {
            o.enter(ObjectId(id));
        }
        o.begin_pass();
        let mut seen = Vec::new();
        while let Some(id) = o.next_turn() {
            seen.push(id.0);
            if id.0 == 1 {
                o.leave(ObjectId(2), true);
                o.leave(ObjectId(1), true);
            }
        }
        o.end_pass();
        assert_eq!(seen, vec![1, 4, 5]);
    }

    // spec: S-0203 claim 10 (after the current object has left play, a removal of an object that stood before it still counts)
    #[test]
    fn current_leaves_then_an_earlier_object_leaves() {
        let mut o = UpdateOrder::default();
        for id in 1..=6 {
            o.enter(ObjectId(id));
        }
        o.begin_pass();
        let mut seen = Vec::new();
        while let Some(id) = o.next_turn() {
            seen.push(id.0);
            if id.0 == 3 {
                o.leave(ObjectId(3), true);
                o.leave(ObjectId(1), true);
            }
        }
        o.end_pass();
        // Two counting removals: objects 4 and 5 miss their turns.
        assert_eq!(seen, vec![1, 2, 3, 6]);
    }

    // spec: S-0203 Edge cases (`quirks.update_order_removal_skip` off: no removal costs a turn)
    #[test]
    fn no_skip_when_off() {
        let mut o = UpdateOrder::default();
        for id in 1..=3 {
            o.enter(ObjectId(id));
        }
        o.begin_pass();
        let mut seen = Vec::new();
        while let Some(id) = o.next_turn() {
            seen.push(id.0);
            if id.0 == 1 {
                o.leave(ObjectId(1), false);
            }
        }
        o.end_pass();
        assert_eq!(seen, vec![1, 2, 3]);
    }

    /// Reference implementation using immediate `Vec::remove` (the pre-tombstone semantics).
    // spec: S-0203 claims 3, 4 and 10
    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename = "UpdateOrder")]
    struct RefOrder {
        order: Vec<ObjectId>,
        cur: Option<u32>,
        cur_gone: bool,
        skips: u32,
        in_pass: bool,
    }

    impl RefOrder {
        fn enter(&mut self, id: ObjectId) {
            if !self.order.contains(&id) {
                self.order.push(id);
            }
        }
        fn leave(&mut self, id: ObjectId, removal_skip: bool) {
            let p = match self.cur {
                Some(c) if self.order.get(c as usize) == Some(&id) => c as usize,
                _ => {
                    let Some(p) = self.order.iter().position(|o| *o == id) else {
                        return;
                    };
                    p
                }
            };
            self.order.remove(p);
            if !self.in_pass {
                return;
            }
            if let Some(cur) = self.cur {
                let cur_idx = cur as usize;
                let current = p == cur_idx && !self.cur_gone;
                if p < cur_idx || current {
                    if removal_skip {
                        self.skips += 1;
                    }
                    if current {
                        self.cur_gone = true;
                    } else {
                        self.cur = Some(cur - 1);
                    }
                }
            }
        }
        fn begin_pass(&mut self) {
            self.in_pass = true;
            self.cur = None;
            self.cur_gone = false;
            self.skips = 0;
        }
        fn next_turn(&mut self) -> Option<ObjectId> {
            let mut i = match self.cur {
                None => 0,
                Some(c) if self.cur_gone => c as usize,
                Some(c) => (c as usize) + 1,
            };
            i += self.skips as usize;
            self.skips = 0;
            self.cur_gone = false;
            if i >= self.order.len() {
                self.cur = Some(self.order.len() as u32);
                return None;
            }
            self.cur = Some(i as u32);
            Some(self.order[i])
        }
        fn end_pass(&mut self) {
            self.in_pass = false;
            self.cur = None;
            self.cur_gone = false;
            self.skips = 0;
        }
    }

    // spec: S-0203 claim 10 (deferred tombstones match immediate Vec::remove across all removal orders, re-entries, skips on/off, duplicates, direct pub-order edits, and ObjectId(u32::MAX))
    #[test]
    fn deferred_tombstones_match_reference_model() {
        let mut rng: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next_u32 = || {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (rng >> 32) as u32
        };

        for skip in [true, false] {
            let mut fast = UpdateOrder::default();
            let mut slow = RefOrder::default();
            let pool: Vec<ObjectId> = (1..=16)
                .map(ObjectId)
                .chain([ObjectId(DENSE_LIMIT + 5), ObjectId(u32::MAX)])
                .collect();

            for round in 0..80u32 {
                // Occasionally mutate `pub order` directly between ticks or round-trip via postcard.
                if round % 17 == 3 && fast.order.len() >= 2 {
                    let last = fast.order.pop().unwrap();
                    fast.order.insert(0, last);
                    let slast = slow.order.pop().unwrap();
                    slow.order.insert(0, slast);
                } else if round % 19 == 5 && !fast.order.is_empty() {
                    let dup = fast.order[0];
                    fast.order.push(dup);
                    slow.order.push(dup);
                } else if round % 11 == 2 && !fast.order.is_empty() {
                    // Same-length in-place replacement in `pub order`.
                    let idx = (next_u32() as usize) % fast.order.len();
                    let replacement = pool[(next_u32() as usize) % pool.len()];
                    fast.order[idx] = replacement;
                    slow.order[idx] = replacement;
                } else if round % 13 == 7 {
                    let bytes = postcard::to_allocvec(&fast).unwrap();
                    let slow_bytes = postcard::to_allocvec(&slow).unwrap();
                    assert_eq!(bytes, slow_bytes, "off-pass wire round {round} skip={skip}");
                    let decoded: UpdateOrder = postcard::from_bytes(&bytes).unwrap();
                    assert_eq!(decoded, fast);
                    assert_eq!(postcard::to_allocvec(&decoded).unwrap(), bytes);
                    fast = decoded;
                }

                // Off-pass enters and leaves.
                for _ in 0..4 {
                    let id = pool[(next_u32() as usize) % pool.len()];
                    if next_u32().is_multiple_of(3) {
                        fast.leave(id, skip);
                        slow.leave(id, skip);
                    } else {
                        fast.enter(id);
                        slow.enter(id);
                    }
                    assert_eq!(fast.order, slow.order);
                }

                fast.begin_pass();
                slow.begin_pass();
                let mut turn_idx: u32 = 0;
                loop {
                    let f = fast.next_turn();
                    let s = slow.next_turn();
                    assert_eq!(f, s, "round {round} skip={skip}");
                    let Some(cur_id) = f else { break };
                    turn_idx += 1;

                    // Verify relative position ordering matches slow model for live objects.
                    for &a in &pool {
                        assert_eq!(fast.contains(a), slow.order.contains(&a));
                        for &b in &pool {
                            if let (Some(fa), Some(fb), Some(sa), Some(sb)) = (
                                fast.position(a),
                                fast.position(b),
                                slow.order.iter().position(|&x| x == a),
                                slow.order.iter().position(|&x| x == b),
                            ) {
                                assert_eq!(fa.cmp(&fb), sa.cmp(&sb));
                            }
                        }
                    }

                    // Perform 0..=3 operations during the turn (including removing cur, before cur, after cur, re-entering).
                    let ops = next_u32() % 4;
                    for _ in 0..ops {
                        let choice = next_u32() % 5;
                        let target = if choice == 0 {
                            cur_id
                        } else {
                            pool[(next_u32() as usize) % pool.len()]
                        };
                        if choice <= 2 {
                            fast.leave(target, skip);
                            slow.leave(target, skip);
                        } else {
                            fast.enter(target);
                            slow.enter(target);
                        }
                    }

                    // Verify mid-pass postcard serialization parity with RefOrder, and
                    // occasionally continue the pass from a deserialized mid-pass copy.
                    let fast_bytes = postcard::to_allocvec(&fast).unwrap();
                    let slow_bytes = postcard::to_allocvec(&slow).unwrap();
                    assert_eq!(
                        fast_bytes, slow_bytes,
                        "mid-pass wire round {round} turn {turn_idx} skip={skip}"
                    );
                    if (round + turn_idx).is_multiple_of(7) {
                        let decoded: UpdateOrder = postcard::from_bytes(&fast_bytes).unwrap();
                        assert_eq!(decoded, fast);
                        assert_eq!(postcard::to_allocvec(&decoded).unwrap(), fast_bytes);
                        fast = decoded;
                    }
                }
                assert_eq!(
                    postcard::to_allocvec(&fast).unwrap(),
                    postcard::to_allocvec(&slow).unwrap(),
                    "end-of-turns wire round {round} skip={skip}"
                );
                fast.end_pass();
                slow.end_pass();
                assert_eq!(
                    fast.order, slow.order,
                    "post-pass round {round} skip={skip}"
                );
                assert_eq!(
                    postcard::to_allocvec(&fast).unwrap(),
                    postcard::to_allocvec(&slow).unwrap(),
                    "post-pass wire round {round} skip={skip}"
                );
                assert!(fast.is_consistent());
            }
        }
    }

    // spec: S-0203 claim 3 (a real maximum ID is live even before begin_pass)
    #[test]
    fn maximum_id_before_pass_matches_reference() {
        let mut fast = UpdateOrder::default();
        let mut slow = RefOrder::default();
        for id in [ObjectId(u32::MAX), ObjectId(1)] {
            fast.enter(id);
            slow.enter(id);
        }
        let bytes = postcard::to_allocvec(&fast).unwrap();
        fast = postcard::from_bytes(&bytes).unwrap();
        assert!(fast.is_consistent());
        assert!(fast.index_matches_order());
        assert_eq!(fast.raw_pos(ObjectId(u32::MAX)), Some(0));
        assert_eq!(fast.raw_pos(ObjectId(1)), Some(1));
        for _ in 0..=slow.order.len() {
            assert_eq!(fast.next_turn(), slow.next_turn());
        }
        assert_eq!(
            postcard::to_allocvec(&fast).unwrap(),
            postcard::to_allocvec(&slow).unwrap()
        );
    }

    // spec: S-0203 claims 3 and 10 (cursor-first removal, no skip before a pass)
    #[test]
    fn duplicate_before_pass_removes_current_occurrence() {
        let mut fast = UpdateOrder::default();
        let mut slow = RefOrder::default();
        fast.order.extend([1, 2, 1, 3].map(ObjectId));
        slow.order.clone_from(&fast.order);
        for _ in 0..3 {
            assert_eq!(fast.next_turn(), slow.next_turn());
        }
        fast.leave(ObjectId(1), true);
        slow.leave(ObjectId(1), true);
        assert_eq!(fast.order, [1, 2, 3].map(ObjectId));
        assert_eq!(
            postcard::to_allocvec(&fast).unwrap(),
            postcard::to_allocvec(&slow).unwrap()
        );
        assert_eq!(fast.next_turn(), slow.next_turn());
    }

    // spec: S-0203 claims 3, 4 and 10 (a new entry appends, retaining the
    // first position and the same counting removals across a save/load)
    #[test]
    fn reused_new_id_matches_reference_and_postcard() {
        for (initial, turns, remove, appended) in [
            (&[1, 2, 3][..], 2, None, &[1][..]),
            (&[1, 2][..], 1, None, &[0, 1][..]),
            (&[1, 2, 3, 4, 5][..], 2, None, &[u32::MAX, 0, 1][..]),
            (&[9, 1, 2, 3][..], 3, Some(9), &[1][..]),
            (&[DENSE_LIMIT, 2, 3][..], 0, None, &[DENSE_LIMIT][..]),
        ] {
            let mut fast = UpdateOrder::default();
            let mut slow = RefOrder::default();
            for &id in initial {
                fast.enter_new(ObjectId(id));
                slow.order.push(ObjectId(id));
            }
            if turns > 0 {
                fast.begin_pass();
                slow.begin_pass();
                for _ in 0..turns {
                    assert_eq!(fast.next_turn(), slow.next_turn());
                }
            }
            if let Some(id) = remove {
                fast.leave(ObjectId(id), true);
                slow.leave(ObjectId(id), true);
            }
            for &id in appended {
                fast.enter_new(ObjectId(id));
                slow.order.push(ObjectId(id));
            }
            if turns == 0 {
                assert!(!fast.indexed);
                fast.begin_pass();
                slow.begin_pass();
            }
            let reused = *slow.order.last().unwrap();
            assert_eq!(fast.position(reused), Some(0));
            let bytes = postcard::to_allocvec(&fast).unwrap();
            assert_eq!(bytes, postcard::to_allocvec(&slow).unwrap());
            let mut loaded: UpdateOrder = postcard::from_bytes(&bytes).unwrap();
            fast.leave(reused, true);
            loaded.leave(reused, true);
            slow.leave(reused, true);
            assert_eq!(
                postcard::to_allocvec(&fast).unwrap(),
                postcard::to_allocvec(&slow).unwrap()
            );
            loop {
                let expected = slow.next_turn();
                assert_eq!(fast.next_turn(), expected);
                assert_eq!(loaded.next_turn(), expected);
                if expected.is_none() {
                    break;
                }
            }
            fast.end_pass();
            loaded.end_pass();
            slow.end_pass();
            assert_eq!(fast, loaded);
            assert_eq!(fast.order, slow.order);
            assert!(fast.index_matches_order());
        }
    }

    // spec: S-0203 claims 3, 4 and 10 (once the collision is gone, later
    // removals can again be deferred without changing the order or skips)
    #[test]
    fn transient_duplicate_or_maximum_resumes_deferred_removal() {
        for extra in [ObjectId(DENSE_LIMIT), ObjectId(u32::MAX)] {
            let mut fast = UpdateOrder::default();
            let mut slow = RefOrder::default();
            // nocite: synthetic overflow IDs for repeated removals
            fast.order
                .extend((DENSE_LIMIT..DENSE_LIMIT + 4096).map(ObjectId));
            slow.order.clone_from(&fast.order);
            fast.begin_pass();
            slow.begin_pass();
            assert_eq!(fast.next_turn(), slow.next_turn());
            fast.enter_new(extra);
            slow.order.push(extra);
            fast.leave(extra, true);
            slow.leave(extra, true);
            let generation = fast.index_gen;
            // nocite: sample several removals within this pass
            for id in (DENSE_LIMIT + 1..DENSE_LIMIT + 9).map(ObjectId) {
                fast.leave(id, true);
                slow.leave(id, true);
                // A missing maximum must not compact the pending removals.
                fast.leave(ObjectId(u32::MAX), true);
                assert_eq!(fast.index_gen, generation);
                assert_eq!(
                    postcard::to_allocvec(&fast).unwrap(),
                    postcard::to_allocvec(&slow).unwrap()
                );
            }
            assert_eq!(fast.next_turn(), slow.next_turn());
            fast.end_pass();
            slow.end_pass();
            assert_eq!(fast.order, slow.order);
            assert!(fast.index_matches_order());
        }
    }

    // spec: S-0203 claims 3 and 10 (an earlier removal shifts the cursor
    // by one even for a standalone order decoded with a cursor past the end)
    #[test]
    fn past_end_cursor_survives_removal_and_postcard() {
        let mut slow = RefOrder {
            order: vec![ObjectId(1), ObjectId(2)],
            cur: Some(5),
            in_pass: true,
            ..RefOrder::default()
        };
        let mut fast: UpdateOrder =
            postcard::from_bytes(&postcard::to_allocvec(&slow).unwrap()).unwrap();
        fast.leave(ObjectId(1), false);
        slow.leave(ObjectId(1), false);
        let bytes = postcard::to_allocvec(&fast).unwrap();
        assert_eq!(bytes, postcard::to_allocvec(&slow).unwrap());
        let mut loaded: UpdateOrder = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(loaded.cur, Some(4));
        for id in [ObjectId(3), ObjectId(4)] {
            fast.enter(id);
            slow.enter(id);
            loaded.enter(id);
        }
        let expected = slow.next_turn();
        assert_eq!(expected, None);
        assert_eq!(fast.next_turn(), expected);
        assert_eq!(loaded.next_turn(), expected);
        assert_eq!(loaded, fast);
    }

    // spec: S-0203 claims 3, 4 and 10 (starting a pass only considers objects still in play)
    #[test]
    fn restart_pass_after_removal_matches_postcard_and_reference() {
        let mut fast = UpdateOrder::default();
        let mut slow = RefOrder::default();
        for id in [ObjectId(1), ObjectId(2), ObjectId(DENSE_LIMIT)] {
            fast.enter(id);
            slow.enter(id);
        }
        fast.begin_pass();
        slow.begin_pass();
        assert_eq!(fast.next_turn(), slow.next_turn());
        fast.leave(ObjectId(1), true);
        slow.leave(ObjectId(1), true);
        let bytes = postcard::to_allocvec(&fast).unwrap();
        assert_eq!(bytes, postcard::to_allocvec(&slow).unwrap());
        let mut loaded: UpdateOrder = postcard::from_bytes(&bytes).unwrap();
        fast.begin_pass();
        loaded.begin_pass();
        slow.begin_pass();
        loop {
            let expected = slow.next_turn();
            assert_eq!(fast.next_turn(), expected);
            assert_eq!(loaded.next_turn(), expected);
            if expected.is_none() {
                break;
            }
        }
        fast.end_pass();
        loaded.end_pass();
        slow.end_pass();
        assert_eq!(fast, loaded);
        assert_eq!(fast.order, slow.order);
    }

    // spec: S-0203 claims 3 and 10 (even an invalid active-pass edit must not delete an unrelated object)
    #[test]
    fn active_pass_stale_slot_recovers_after_swap_or_truncation() {
        for b in [ObjectId(2), ObjectId(DENSE_LIMIT)] {
            let a = ObjectId(1);
            let mut u = UpdateOrder {
                order: vec![a, b],
                ..UpdateOrder::default()
            };
            u.begin_pass();
            u.order.swap(0, 1);
            assert_eq!(u.position(a), Some(1));
            u.leave(a, false);
            assert_eq!(u.next_turn(), Some(b));
            assert_eq!(u.next_turn(), None);
            u.end_pass();
            assert_eq!(u.order, [b]);
            u.enter(a);
            u.begin_pass();
            u.order.truncate(1);
            assert!(!u.contains(a));
            u.leave(a, false);
            u.enter(a);
            assert_eq!(u.next_turn(), Some(b));
            assert_eq!(u.next_turn(), Some(a));
            u.end_pass();
            assert_eq!(u.order, [b, a]);
            assert!(u.index_matches_order());
            u.begin_pass();
            u.leave(b, false);
            u.order.extend([ObjectId(3), ObjectId(4)]);
            u.end_pass();
            assert_eq!(u.order, [a, ObjectId(3), ObjectId(4)]);
            assert!(u.index_matches_order());
        }
    }

    // spec: S-0203 claims 3 and 10 (unchanged overflow passes reuse an exact snapshot,
    // while external edits and deferred removals still update the order)
    #[test]
    fn overflow_passes_validate_in_order_without_rebuilding() {
        let mut u = UpdateOrder::default();
        u.order
            .extend((DENSE_LIMIT..DENSE_LIMIT + 4096).map(ObjectId));
        u.begin_pass();
        u.end_pass();
        let initial = u.index_gen;
        for _ in 0..256 {
            u.begin_pass();
            assert_eq!(u.index_gen, initial);
            assert_eq!(u.next_turn(), Some(ObjectId(DENSE_LIMIT)));
            u.end_pass();
        }
        u.order.swap(0, 100);
        u.begin_pass();
        assert_ne!(u.index_gen, initial);
        assert_eq!(u.position(ObjectId(DENSE_LIMIT)), Some(100));
        u.leave(ObjectId(DENSE_LIMIT + 100), false);
        u.enter(ObjectId(1));
        u.end_pass();
        assert!(u.index_matches_order());
        let after = u.index_gen;
        u.begin_pass();
        assert_eq!(u.index_gen, after);
        assert_eq!(u.position(ObjectId(DENSE_LIMIT)), Some(99));
        assert_eq!(u.position(ObjectId(1)), Some(u.order.len() - 1));
        u.end_pass();
    }

    // spec: S-0203 claims 3 and 10 (low-churn passes preserve all surviving
    // positions, even when the tree and turn order run in opposite directions)
    #[test]
    fn repeated_overflow_head_removals_reuse_the_index() {
        let mut u = UpdateOrder::default();
        u.order
            .extend((DENSE_LIMIT..DENSE_LIMIT + 4096).rev().map(ObjectId));
        u.begin_pass();
        let generation = u.index_gen;
        for _ in 0..16 {
            let head = u.next_turn().unwrap();
            u.leave(head, true);
            u.end_pass();
            assert!(u.index_matches_order());
            u.begin_pass();
            assert_eq!(u.index_gen, generation);
            assert_eq!(u.position(head), None);
            for (p, &id) in u.order.iter().enumerate() {
                assert_eq!(u.position(id), Some(p));
            }
        }
        // A middle gap also leaves an unchanged prefix in the snapshot.
        u.enter_new(ObjectId(1));
        u.leave(u.order[1], false);
        u.end_pass();
        assert!(u.index_matches_order());
        u.begin_pass();
        assert_eq!(u.index_gen, generation);
        assert_eq!(u.position(ObjectId(1)), Some(u.order.len() - 1));
        u.end_pass();
    }

    // spec: S-0203 claims 3, 4 and 10 (emptying the order must clear stale index positions for dense and overflow IDs)
    #[test]
    fn stale_positions_cleared_after_emptying_order() {
        // Exact R1-1 repro with `enter`.
        let mut u = UpdateOrder::default();
        u.enter(ObjectId(1));
        u.leave(ObjectId(1), false);
        u.enter(ObjectId(2));
        u.begin_pass();
        assert_eq!(u.next_turn(), Some(ObjectId(2)));
        u.enter(ObjectId(1));
        assert_eq!(u.next_turn(), Some(ObjectId(1)));
        assert_eq!(u.next_turn(), None);
        u.end_pass();
        assert_eq!(u.order, vec![ObjectId(2), ObjectId(1)]);

        // Exact R1-1 repro with `enter_new`.
        let mut u = UpdateOrder::default();
        u.enter_new(ObjectId(1));
        u.leave(ObjectId(1), false);
        u.enter_new(ObjectId(2));
        u.begin_pass();
        assert_eq!(u.next_turn(), Some(ObjectId(2)));
        u.enter_new(ObjectId(1));
        assert_eq!(u.next_turn(), Some(ObjectId(1)));
        assert_eq!(u.next_turn(), None);
        u.end_pass();
        assert_eq!(u.order, vec![ObjectId(2), ObjectId(1)]);

        // Overflow IDs (>= DENSE_LIMIT) for both `enter` and `enter_new`.
        let hi_a = ObjectId(DENSE_LIMIT + 10);
        let hi_b = ObjectId(DENSE_LIMIT + 20);
        for use_new in [false, true] {
            let mut u = UpdateOrder::default();
            if use_new {
                u.enter_new(hi_a);
                u.leave(hi_a, false);
                u.enter_new(hi_b);
            } else {
                u.enter(hi_a);
                u.leave(hi_a, false);
                u.enter(hi_b);
            }
            u.begin_pass();
            assert_eq!(u.next_turn(), Some(hi_b));
            if use_new {
                u.enter_new(hi_a);
            } else {
                u.enter(hi_a);
            }
            assert_eq!(u.next_turn(), Some(hi_a));
            assert_eq!(u.next_turn(), None);
            u.end_pass();
            assert_eq!(u.order, vec![hi_b, hi_a]);
        }

        // Stale removal must not panic OOB (both dense and overflow IDs).
        for ids in [
            [
                ObjectId(1),
                ObjectId(2),
                ObjectId(3),
                ObjectId(4),
                ObjectId(5),
            ],
            [
                ObjectId(DENSE_LIMIT + 1),
                ObjectId(DENSE_LIMIT + 2),
                ObjectId(DENSE_LIMIT + 3),
                ObjectId(DENSE_LIMIT + 4),
                ObjectId(DENSE_LIMIT + 5),
            ],
        ] {
            let mut u = UpdateOrder::default();
            for &id in &ids[..4] {
                u.enter(id);
            }
            for &id in &ids[..4] {
                u.leave(id, false);
            }
            u.enter(ids[4]);
            u.begin_pass();
            assert_eq!(u.next_turn(), Some(ids[4]));
            // Stale ID previously at slot 3 (> order.len() == 1): must be a no-op.
            u.leave(ids[3], true);
            assert!(!u.contains(ids[3]));
            assert!(u.contains(ids[4]));
            assert_eq!(u.next_turn(), None);
            u.end_pass();
            assert_eq!(u.order, vec![ids[4]]);
        }

        // Postcard round-trip continuation after emptying and starting a pass.
        let mut u = UpdateOrder::default();
        u.enter(ObjectId(1));
        u.leave(ObjectId(1), false);
        u.enter(ObjectId(2));
        u.begin_pass();
        assert_eq!(u.next_turn(), Some(ObjectId(2)));
        let bytes = postcard::to_allocvec(&u).unwrap();
        let mut decoded: UpdateOrder = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, u);
        decoded.enter(ObjectId(1));
        assert_eq!(decoded.next_turn(), Some(ObjectId(1)));
        assert_eq!(decoded.next_turn(), None);
        decoded.end_pass();
        assert_eq!(decoded.order, vec![ObjectId(2), ObjectId(1)]);
        assert!(decoded.is_consistent());
    }

    // spec: S-0203 claim 3 (same-length edits to `pub order` off-pass must not duplicate or misplace entries)
    #[test]
    fn same_length_pub_order_edits_off_pass() {
        // Cached miss after same-length replacement must not duplicate.
        let mut u = UpdateOrder::default();
        u.enter(ObjectId(1));
        u.order[0] = ObjectId(2);
        u.enter(ObjectId(2));
        assert_eq!(u.order, vec![ObjectId(2)]);

        // Cached hit pointing to replaced slot must still append the displaced ID.
        let mut u = UpdateOrder::default();
        u.enter(ObjectId(1));
        u.order[0] = ObjectId(2);
        u.enter(ObjectId(1));
        assert_eq!(u.order, vec![ObjectId(2), ObjectId(1)]);

        // Swapped entries must not duplicate on re-enter.
        let mut u = UpdateOrder::default();
        u.enter(ObjectId(1));
        u.enter(ObjectId(2));
        u.order.swap(0, 1);
        u.enter(ObjectId(1));
        u.enter(ObjectId(2));
        assert_eq!(u.order, vec![ObjectId(2), ObjectId(1)]);

        // Same-length edit introducing a duplicate, followed by off-pass leave removes first occurrence.
        let mut u = UpdateOrder::default();
        u.enter(ObjectId(1));
        u.enter(ObjectId(3));
        u.enter(ObjectId(2));
        u.order[0] = ObjectId(2);
        u.leave(ObjectId(2), false);
        assert_eq!(u.order, vec![ObjectId(3), ObjectId(2)]);
    }

    // spec: S-0203 claims 3, 4 and 10 (duplicate current-occurrence removal matches immediate Vec::remove)
    #[test]
    fn duplicate_current_occurrence_removal() {
        for skip in [true, false] {
            // [1, 2, 1] removing 1 on the second 1 -> [1, 2].
            let mut fast = UpdateOrder::default();
            let mut slow = RefOrder::default();
            for id in [1, 2, 1] {
                fast.order.push(ObjectId(id));
                slow.order.push(ObjectId(id));
            }
            fast.begin_pass();
            slow.begin_pass();
            let mut seen = Vec::new();
            while let Some(id) = fast.next_turn() {
                assert_eq!(Some(id), slow.next_turn());
                seen.push(id);
                if seen.len() == 3 {
                    fast.leave(ObjectId(1), skip);
                    slow.leave(ObjectId(1), skip);
                }
            }
            assert_eq!(slow.next_turn(), None);
            fast.end_pass();
            slow.end_pass();
            assert_eq!(seen, vec![ObjectId(1), ObjectId(2), ObjectId(1)]);
            assert_eq!(fast.order, vec![ObjectId(1), ObjectId(2)]);
            assert_eq!(fast.order, slow.order);

            // [1, 2, 1, 3, 4] removing 1 on the second 1 -> [1, 2, 3, 4] and skips 3 iff skip == true.
            let mut fast = UpdateOrder::default();
            let mut slow = RefOrder::default();
            for id in [1, 2, 1, 3, 4] {
                fast.order.push(ObjectId(id));
                slow.order.push(ObjectId(id));
            }
            fast.begin_pass();
            slow.begin_pass();
            let mut seen = Vec::new();
            while let Some(id) = fast.next_turn() {
                assert_eq!(Some(id), slow.next_turn());
                seen.push(id);
                if seen.len() == 3 {
                    fast.leave(ObjectId(1), skip);
                    slow.leave(ObjectId(1), skip);
                }
            }
            assert_eq!(slow.next_turn(), None);
            fast.end_pass();
            slow.end_pass();
            assert_eq!(
                fast.order,
                vec![ObjectId(1), ObjectId(2), ObjectId(3), ObjectId(4)]
            );
            assert_eq!(fast.order, slow.order);
            let expected_seen = if skip {
                vec![ObjectId(1), ObjectId(2), ObjectId(1), ObjectId(4)]
            } else {
                vec![
                    ObjectId(1),
                    ObjectId(2),
                    ObjectId(1),
                    ObjectId(3),
                    ObjectId(4),
                ]
            };
            assert_eq!(seen, expected_seen);
        }
    }

    // spec: S-0203 claim 10 (mid-pass serialization matches canonical live order and logical cursor)
    #[test]
    fn mid_pass_postcard_matches_reference_order() {
        let scenarios: &[(&str, ObjectId, &[ObjectId])] = &[
            ("before_cur", ObjectId(4), &[ObjectId(1), ObjectId(2)]),
            ("at_cur", ObjectId(3), &[ObjectId(3)]),
            ("after_cur", ObjectId(2), &[ObjectId(4), ObjectId(5)]),
            (
                "at_cur_then_before",
                ObjectId(3),
                &[ObjectId(3), ObjectId(1)],
            ),
            (
                "at_cur_then_after",
                ObjectId(2),
                &[ObjectId(2), ObjectId(3)],
            ),
            (
                "before_and_after_and_at_cur",
                ObjectId(3),
                &[ObjectId(1), ObjectId(5), ObjectId(3)],
            ),
        ];

        for skip in [true, false] {
            for &(label, trigger, removals) in scenarios {
                let mut fast = UpdateOrder::default();
                let mut slow = RefOrder::default();
                for id in 1..=6 {
                    fast.enter(ObjectId(id));
                    slow.enter(ObjectId(id));
                }
                fast.begin_pass();
                slow.begin_pass();

                let mut slow_turns = Vec::new();
                let mut snapshots: Vec<(UpdateOrder, Vec<ObjectId>, &[ObjectId])> = Vec::new();

                while let Some(id) = fast.next_turn() {
                    let sid = slow.next_turn();
                    assert_eq!(Some(id), sid, "{label} skip={skip}");
                    slow_turns.push(id);

                    if id == trigger {
                        for (idx, &rem) in removals.iter().enumerate() {
                            fast.leave(rem, skip);
                            slow.leave(rem, skip);
                            let fast_bytes = postcard::to_allocvec(&fast).unwrap();
                            let slow_bytes = postcard::to_allocvec(&slow).unwrap();
                            assert_eq!(
                                fast_bytes, slow_bytes,
                                "{label} skip={skip} after leave {rem:?}"
                            );
                            let decoded: UpdateOrder = postcard::from_bytes(&fast_bytes).unwrap();
                            assert_eq!(decoded, fast, "{label} skip={skip} decoded eq");
                            assert_eq!(postcard::to_allocvec(&decoded).unwrap(), fast_bytes);
                            snapshots.push((decoded, slow_turns.clone(), &removals[idx + 1..]));
                        }
                    }
                }
                assert_eq!(slow.next_turn(), None, "{label} skip={skip}");
                assert_eq!(
                    postcard::to_allocvec(&fast).unwrap(),
                    postcard::to_allocvec(&slow).unwrap(),
                    "{label} skip={skip} end-of-turns"
                );
                fast.end_pass();
                slow.end_pass();
                assert_eq!(fast.order, slow.order, "{label} skip={skip}");
                assert_eq!(
                    postcard::to_allocvec(&fast).unwrap(),
                    postcard::to_allocvec(&slow).unwrap(),
                    "{label} skip={skip} post-pass"
                );

                // Resume from every mid-pass snapshot (including applying remaining same-turn removals).
                for (mut resumed, mut resumed_turns, rest_removals) in snapshots {
                    for &rem in rest_removals {
                        resumed.leave(rem, skip);
                    }
                    while let Some(id) = resumed.next_turn() {
                        resumed_turns.push(id);
                    }
                    resumed.end_pass();
                    assert_eq!(
                        resumed_turns, slow_turns,
                        "{label} skip={skip} resumed turns"
                    );
                    assert_eq!(
                        resumed.order, slow.order,
                        "{label} skip={skip} resumed order"
                    );
                    assert!(resumed.is_consistent());
                }
            }
        }
    }

    // spec: S-0203 claims 3 and 10 (generation-stamped rebuild stays O(live len) after high-watermark IDs and wraps safely)
    #[test]
    fn sparse_high_watermark_off_pass_churn() {
        let high = ObjectId(1 << 18);
        assert!(high.0 < DENSE_LIMIT);
        let mut u = UpdateOrder::default();
        u.enter(high);
        assert!(u.pos_by_id.len() > high.0 as usize);
        u.leave(high, false);

        let gen_before = u.index_gen;
        for round in 0..2_000u32 {
            let a = ObjectId(1 + (round % 4));
            let b = ObjectId(10 + (round % 4));
            u.enter(a);
            u.enter(b);
            u.leave(a, false);
            u.begin_pass();
            assert_eq!(u.next_turn(), Some(b));
            assert!(!u.contains(high));
            assert!(!u.contains(a));
            assert!(u.contains(b));
            assert_eq!(u.next_turn(), None);
            u.end_pass();
            u.leave(b, false);
        }
        assert!(u.index_gen > gen_before);
        assert!(u.order.is_empty());
        assert!(u.is_consistent());

        // Generation wrap-around clears stale dense entries so tag 1 cannot collide with earlier tag 1.
        let mut u = UpdateOrder::default();
        u.enter(ObjectId(1));
        assert_eq!(u.index_gen, 1);
        u.index_gen = u32::MAX;
        u.leave(ObjectId(1), false);
        u.enter(ObjectId(2));
        assert_eq!(u.index_gen, 1);
        u.begin_pass();
        assert_eq!(u.next_turn(), Some(ObjectId(2)));
        assert!(!u.contains(ObjectId(1)));
        u.enter(ObjectId(1));
        assert_eq!(u.next_turn(), Some(ObjectId(1)));
        assert_eq!(u.next_turn(), None);
        u.end_pass();
        assert_eq!(u.order, vec![ObjectId(2), ObjectId(1)]);
    }
}
