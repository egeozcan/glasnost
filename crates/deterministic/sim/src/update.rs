//! The update order and the turn pass (S-0203 claims 2 to 4, 10 and 11).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::world::ObjectId;

/// Sentinel slot index in `pos_by_id` marking an object not in the update order.
// nocite: design: perf (UpdateOrder absent-slot sentinel)
const ABSENT: u32 = u32::MAX;

/// Sentinel written into `order` for deferred removal during a turn pass,
/// compacted away in [`UpdateOrder::end_pass`].
// nocite: design: perf (UpdateOrder deferred tombstone sentinel during a turn pass)
const TOMBSTONE: ObjectId = ObjectId(u32::MAX);

/// Maximum `ObjectId` stored in the O(1) dense `pos_by_id` table; larger IDs
/// fall back to `pos_overflow` so the derived index stays bounded (~4 MiB max).
// nocite: design: perf (UpdateOrder dense index bound, 1 << 20 entries)
const DENSE_LIMIT: u32 = 1 << 20;

/// The sequence in which objects take their turns, and the state of a turn
/// pass in progress.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UpdateOrder {
    /// Objects in play, in the order of entering play (S-0203 claim 3).
    pub order: Vec<ObjectId>,
    /// Index of the current object during a turn pass.
    cur: Option<u32>,
    /// The current object left play during its turn.
    cur_gone: bool,
    /// Counting removals during the current turn (S-0203 claim 10).
    skips: u32,
    /// A turn pass is running.
    in_pass: bool,
    /// Derived O(1) index: `pos_by_id[id.0]` is the slot index in `order`, or [`ABSENT`].
    #[serde(skip)]
    pos_by_id: Vec<u32>,
    /// Derived overflow index for IDs `>= DENSE_LIMIT`. Empty in normal play.
    #[serde(skip)]
    pos_overflow: BTreeMap<ObjectId, u32>,
    /// Whether `pos_by_id`/`pos_overflow` is populated and synced with `order`.
    #[serde(skip)]
    indexed: bool,
    /// Length of `order` when the index was last updated.
    #[serde(skip)]
    indexed_len: usize,
    /// Number of [`TOMBSTONE`] slots currently in `order` during a turn pass.
    #[serde(skip)]
    dead_count: usize,
    /// Whether `order` contains duplicate IDs (only possible if external code
    /// pushed duplicates into `pub order` between passes).
    #[serde(skip)]
    has_dups: bool,
    /// Whether `order` holds a live entry equal to [`TOMBSTONE`] (`ObjectId(u32::MAX)`).
    #[serde(skip)]
    has_max_id: bool,
}

impl PartialEq for UpdateOrder {
    fn eq(&self, other: &Self) -> bool {
        self.order == other.order
            && self.cur == other.cur
            && self.cur_gone == other.cur_gone
            && self.skips == other.skips
            && self.in_pass == other.in_pass
    }
}

impl Eq for UpdateOrder {}

impl UpdateOrder {
    #[inline]
    fn raw_pos(&self, id: ObjectId) -> Option<u32> {
        if let Some(&p) = self.pos_by_id.get(id.0 as usize) {
            return (p != ABSENT).then_some(p);
        }
        if !self.pos_overflow.is_empty() {
            return self.pos_overflow.get(&id).copied();
        }
        None
    }

    #[inline]
    fn set_pos(&mut self, id: ObjectId, pos: u32) {
        if id.0 < DENSE_LIMIT {
            let idx = id.0 as usize;
            if idx >= self.pos_by_id.len() {
                self.pos_by_id.resize(idx + 1, ABSENT);
            }
            self.pos_by_id[idx] = pos;
        } else {
            self.pos_overflow.insert(id, pos);
        }
    }

    #[inline]
    fn clear_pos(&mut self, id: ObjectId) {
        if id.0 < DENSE_LIMIT {
            if let Some(slot) = self.pos_by_id.get_mut(id.0 as usize) {
                *slot = ABSENT;
            }
        } else {
            self.pos_overflow.remove(&id);
        }
    }

    /// Checks whether the derived index still matches `self.order` element-for-element.
    /// Catches both deserialization (`!self.indexed`) and direct edits to `pub order`
    /// between ticks.
    fn index_matches_order(&self) -> bool {
        if !self.indexed || self.has_dups || self.indexed_len != self.order.len() {
            return false;
        }
        for (i, &id) in self.order.iter().enumerate() {
            if self.raw_pos(id) != Some(i as u32) {
                return false;
            }
        }
        true
    }

    /// Rebuilds the derived O(1) index from `self.order`.
    fn rebuild_index(&mut self) {
        self.pos_by_id.fill(ABSENT);
        self.pos_overflow.clear();
        self.has_dups = false;
        if !self.in_pass {
            self.has_max_id = false;
        }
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
        self.indexed = true;
        self.indexed_len = self.order.len();
    }

    /// Compacts deferred tombstones in `self.order` during a pass, updating
    /// `self.cur` and the derived index. Only called if the pathological
    /// `ObjectId(u32::MAX)` collides with [`TOMBSTONE`] mid-pass.
    fn compact_in_pass(&mut self) {
        if self.dead_count == 0 {
            return;
        }
        let mut new_cur = self.cur;
        let mut write: usize = 0;
        for read in 0..self.order.len() {
            if self.cur == Some(read as u32) {
                new_cur = Some(write as u32);
            }
            let id = self.order[read];
            if id == TOMBSTONE {
                continue;
            }
            self.order[write] = id;
            write += 1;
        }
        if self.cur == Some(self.order.len() as u32) {
            new_cur = Some(write as u32);
        }
        self.order.truncate(write);
        self.dead_count = 0;
        self.cur = new_cur;
        self.rebuild_index();
    }

    /// Immediate `Vec::remove` fallback during a pass when [`TOMBSTONE`]
    /// (`ObjectId(u32::MAX)`) is present as a real object ID.
    fn leave_fallback_in_pass(&mut self, id: ObjectId, removal_skip: bool) {
        self.compact_in_pass();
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

    /// Returns the position of `id` in the update order in O(1) during a turn
    /// pass (preserving exact relative ordering between any two live objects).
    #[inline]
    pub fn position(&self, id: ObjectId) -> Option<usize> {
        if self.in_pass {
            debug_assert!(self.indexed);
            return self.raw_pos(id).map(|p| p as usize);
        }
        if self.indexed
            && !self.has_dups
            && self.indexed_len == self.order.len()
            && let Some(p) = self.raw_pos(id)
            && self.order.get(p as usize) == Some(&id)
        {
            return Some(p as usize);
        }
        self.order.iter().position(|&o| o == id)
    }

    /// Whether an object is in play.
    #[inline]
    pub fn contains(&self, id: ObjectId) -> bool {
        self.position(id).is_some()
    }

    /// An object enters play: it goes to the end of the order (S-0203
    /// claim 3), and takes a turn later in a running pass (claim 4).
    pub fn enter(&mut self, id: ObjectId) {
        // spec: S-0203 claim 3 (appending; an object that enters again goes to the end)
        if self.in_pass {
            debug_assert!(self.indexed);
            if self.raw_pos(id).is_some() {
                return;
            }
            if id == TOMBSTONE && self.dead_count > 0 {
                self.compact_in_pass();
            }
            let slot = self.order.len() as u32;
            self.order.push(id);
            if id == TOMBSTONE {
                self.has_max_id = true;
            }
            self.set_pos(id, slot);
            self.indexed_len = self.order.len();
            return;
        }
        if !self.indexed {
            if self.order.is_empty() {
                self.indexed = true;
                self.indexed_len = 0;
            } else {
                self.rebuild_index();
            }
        } else if self.indexed_len != self.order.len() {
            self.rebuild_index();
        }
        if let Some(p) = self.raw_pos(id) {
            if self.order.get(p as usize) == Some(&id) {
                return;
            }
            self.rebuild_index();
            if self.raw_pos(id).is_some() {
                return;
            }
        }
        let slot = self.order.len() as u32;
        self.order.push(id);
        if id == TOMBSTONE {
            self.has_max_id = true;
        }
        self.set_pos(id, slot);
        self.indexed_len = self.order.len();
    }

    /// An object with a number never used before enters play: as
    /// [`UpdateOrder::enter`], without the search for an earlier entry.
    pub fn enter_new(&mut self, id: ObjectId) {
        debug_assert!(!self.contains(id));
        // spec: S-0203 claim 3 (appending)
        if self.in_pass {
            debug_assert!(self.indexed);
            if id == TOMBSTONE && self.dead_count > 0 {
                self.compact_in_pass();
            }
            let slot = self.order.len() as u32;
            self.order.push(id);
            if id == TOMBSTONE {
                self.has_max_id = true;
            }
            self.set_pos(id, slot);
            self.indexed_len = self.order.len();
            return;
        }
        let slot = self.order.len() as u32;
        self.order.push(id);
        if id == TOMBSTONE {
            self.has_max_id = true;
        }
        if self.indexed && self.indexed_len == slot as usize {
            self.set_pos(id, slot);
            self.indexed_len = self.order.len();
        } else if !self.indexed && slot == 0 {
            self.set_pos(id, 0);
            self.indexed = true;
            self.indexed_len = 1;
        } else {
            self.indexed = false;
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
            let p = if self.indexed
                && !self.has_dups
                && self.indexed_len == self.order.len()
                && let Some(pos) = self.raw_pos(id)
                && self.order.get(pos as usize) == Some(&id)
            {
                pos as usize
            } else {
                let Some(pos) = self.order.iter().position(|&o| o == id) else {
                    return;
                };
                pos
            };
            self.order.remove(p);
            self.indexed = false;
            return;
        }
        debug_assert!(self.indexed);
        if self.has_max_id || id == TOMBSTONE {
            self.has_max_id = true;
            self.leave_fallback_in_pass(id, removal_skip);
            return;
        }
        // The current object leaving in its own turn is the common case
        // (an ended animation): O(1) lookup via pos_by_id either way.
        let Some(p_u32) = self.raw_pos(id) else {
            return;
        };
        let p = p_u32 as usize;
        self.order[p] = TOMBSTONE;
        self.dead_count += 1;
        if self.has_dups {
            let next = self.order[p + 1..]
                .iter()
                .position(|&x| x == id)
                .map(|off| (p + 1 + off) as u32);
            match next {
                Some(np) => self.set_pos(id, np),
                None => self.clear_pos(id),
            }
        } else {
            self.clear_pos(id);
        }
        if let Some(cur) = self.cur {
            let cur_idx = cur as usize;
            // spec: S-0203 claim 10 (a removal counts when the object is the current one or stands before it; once the current one has left, its slot is tombstoned so every object that stood after it has raw index > cur_idx and costs nobody a turn)
            if p <= cur_idx {
                if removal_skip {
                    self.skips += 1;
                }
                if p == cur_idx {
                    self.cur_gone = true;
                }
            }
        }
    }

    /// Starts a turn pass.
    pub fn begin_pass(&mut self) {
        if !self.index_matches_order() {
            self.rebuild_index();
        }
        self.in_pass = true;
        self.cur = None;
        self.cur_gone = false;
        self.skips = 0;
        self.dead_count = 0;
    }

    /// The next object to take its turn, applying the skips that the last
    /// turn's counting removals caused (S-0203 claim 10). `None` ends the
    /// pass.
    pub fn next_turn(&mut self) -> Option<ObjectId> {
        let mut i = match self.cur {
            None => 0,
            Some(c) if self.has_max_id && self.cur_gone => c as usize,
            Some(c) => (c as usize) + 1,
        };
        // spec: S-0203 claim 10 (k counting removals make the k live objects directly after miss their turns)
        let mut to_skip = self.skips;
        self.skips = 0;
        self.cur_gone = false;
        while i < self.order.len() {
            let id = self.order[i];
            if !self.has_max_id && id == TOMBSTONE {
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

    /// Ends a turn pass, compacting any deferred tombstones once.
    pub fn end_pass(&mut self) {
        if self.dead_count > 0 {
            let mut write: usize = 0;
            for read in 0..self.order.len() {
                let id = self.order[read];
                if id == TOMBSTONE {
                    continue;
                }
                if write != read {
                    self.order[write] = id;
                    if !self.has_dups || self.raw_pos(id) == Some(read as u32) {
                        self.set_pos(id, write as u32);
                    }
                }
                write += 1;
            }
            self.order.truncate(write);
            self.dead_count = 0;
            self.indexed_len = self.order.len();
            if self.has_dups {
                self.rebuild_index();
            }
        }
        self.in_pass = false;
        self.cur = None;
        self.cur_gone = false;
        self.skips = 0;
        if self.has_max_id {
            self.has_max_id = self.order.contains(&TOMBSTONE);
        }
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
    #[derive(Clone, Default)]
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
                } else if round % 13 == 7 {
                    let bytes = postcard::to_allocvec(&fast).unwrap();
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
                loop {
                    let f = fast.next_turn();
                    let s = slow.next_turn();
                    assert_eq!(f, s, "round {round} skip={skip}");
                    let Some(cur_id) = f else { break };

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
                }
                fast.end_pass();
                slow.end_pass();
                assert_eq!(
                    fast.order, slow.order,
                    "post-pass round {round} skip={skip}"
                );
                assert!(fast.is_consistent());
            }
        }
    }
}
