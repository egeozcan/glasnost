//! The corridor of S-0212 (claims 13, 13a, 13b and 14): sectors and their
//! connections, derived from the regions; the coarse search that picks a
//! chain of sectors at each level; and the retry after a failed cell search
//! inside a corridor.
//!
//! Sectors are derived data, rebuilt with the regions ([`crate::regions`]),
//! never saved. Enabled bridge links ([`crate::bridges`]) add their
//! connections; the coarse end cells of bridge cells are
//! [`crate::path`]'s.

use std::collections::BTreeSet;
use std::sync::Arc;

use glasnost_map::CellXY;
use glasnost_num::{F32, F64};
use glasnost_rules::sim::MovementZone;

use crate::occupancy::{self, Outcome};
use crate::passability::{self, Answer, category};
use crate::regions::{Dsu, STEPS};
use crate::rules::Kind;
use crate::world::{HouseId, ObjectId, World};

/// No sector.
pub const NONE: u32 = u32::MAX; // nocite: a marker of our own for "no sector", not behaviour

/// The levels of sectors (S-0212 Constants, corridor levels).
// spec: S-0212 Constants (corridor levels: 3)
pub const LEVELS: usize = 3;

/// The block size of level `l` (S-0212 Terms: 2^(L+1) cells).
pub fn block_size(l: usize) -> i32 {
    // spec: S-0212 Terms (block of level L: 2^(L+1) × 2^(L+1) cells)
    2 << l
}

/// The sectors of one level.
#[derive(Clone, Debug, Default)]
pub struct SectorLevel {
    /// The sector of each cell, by dense cell index ([`NONE`]: none).
    pub of_cell: Vec<u32>,
    /// The parent of each sector (the sector of the next level that holds
    /// it; [`NONE`] at the top level).
    pub parent: Vec<u32>,
    /// The category of each sector (its region's).
    pub category: Vec<u8>,
    /// The origin of each sector's block.
    pub block: Vec<CellXY>,
    /// The first cell of each sector in row order (smallest y, then
    /// smallest x): its seed block's cell (S-0212 F5).
    pub first: Vec<CellXY>,
    /// The connections of each sector: (other sector, diagonal), ordered by
    /// the other sector, whose number follows its first cell (claim 12a).
    pub conns: Vec<Vec<(u32, bool)>>,
}

impl SectorLevel {
    /// The sector of a cell.
    pub fn sector(&self, w: &World, c: CellXY) -> u32 {
        w.cells
            .idx(c)
            .and_then(|i| self.of_cell.get(i).copied())
            .unwrap_or(NONE)
    }

    /// The sector of dense cell index `i`, or [`NONE`].
    #[inline]
    pub fn sector_at(&self, i: usize) -> u32 {
        self.of_cell.get(i).copied().unwrap_or(NONE)
    }
}

/// The sectors of every level (derived from the regions).
#[derive(Clone, Debug, Default)]
pub struct Sectors {
    /// Levels 0 (finest) to 2.
    pub levels: Vec<SectorLevel>,
}

fn level_of(w: &World, c: CellXY) -> i32 {
    w.cells.cell(c).map_or(0, |x| i32::from(x.level))
}

fn block_of(c: CellXY, b: i32) -> (i32, i32) {
    // The block size is a power of two, so the floored division is a shift
    // (our tooling for speed, M8 C4 part 6).
    debug_assert!(b > 0 && b.count_ones() == 1);
    let k = b.trailing_zeros();
    (c.x >> k, c.y >> k)
}

/// Builds the sectors and connections of S-0212 claim 13b from the regions.
pub fn build(w: &World) -> Sectors {
    let region = &w.regions.region;
    // Cells of a region, row by row (increasing y, then x): sectors are
    // numbered in the order of their first cells (claim 12a).
    let cells: Vec<(CellXY, usize)> = w
        .cells
        .grid
        .iter()
        .filter_map(|(c, _)| w.cells.idx(c).map(|i| (c, i)))
        // spec: S-0212 claim 13b (off-map cells belong to no sector)
        .filter(|&(_, i)| region.get(i).is_some_and(|&r| r != u32::MAX))
        .collect();
    // CellGrid::iter promises this order, and neither filter changes it.
    debug_assert!(cells.iter().is_sorted_by_key(|(c, _)| (c.y, c.x)));
    let n = w.cells.grid.len();
    // Each legal cell's level and usable-area answer, by dense index, and
    // each listed cell's neighbours' dense indices in step order, asked once
    // for the three levels (our tooling for speed, M8 C4 part 6).
    let mut level = vec![0; n];
    let mut usable = vec![false; n];
    for (c, _) in w.cells.grid.iter() {
        if let Some(i) = w.cells.idx(c) {
            level[i] = level_of(w, c);
            usable[i] = w.cells.usable(c);
        }
    }
    let around: Vec<[Option<usize>; STEPS.len()]> = cells
        .iter()
        .map(|&(c, _)| STEPS.map(|(dx, dy)| w.cells.idx(CellXY::new(c.x + dx, c.y + dy))))
        .collect();
    let mut levels: Vec<SectorLevel> = Vec::with_capacity(LEVELS);
    for l in 0..LEVELS {
        let b = block_size(l);
        let mut dsu = Dsu::new(n);
        for (&(c, i), around) in cells.iter().zip(&around) {
            for (&(dx, dy), &j) in STEPS.iter().zip(around) {
                let Some(j) = j else { continue };
                let nc = CellXY::new(c.x + dx, c.y + dy);
                // spec: S-0212 claim 13b (one region, one block, neighbours at most 1 level apart; no join across 2 or 3 levels)
                if region[j] == region[i]
                    && block_of(c, b) == block_of(nc, b)
                    && (level[i] - level[j]).abs() <= 1
                {
                    dsu.union(i as u32, j as u32);
                }
            }
        }
        let mut lv = SectorLevel {
            of_cell: vec![NONE; n],
            ..Default::default()
        };
        // A root's sector is the count of roots met before it (by root, in a
        // table rather than a map: our tooling for speed, M8 C4 part 6).
        let mut label = vec![NONE; n];
        for &(c, i) in &cells {
            let root = dsu.find(i as u32) as usize;
            let next = lv.category.len() as u32;
            if label[root] == NONE {
                label[root] = next;
            }
            let id = label[root];
            if id == next {
                // spec: S-0212 claim 13b (a sector's category is its region's)
                lv.category.push(w.cells.category[i]);
                let (bx, by) = block_of(c, b);
                lv.block.push(CellXY::new(bx * b, by * b));
                // spec: S-0212 F5 (a sector's seed block holds its first cell in row order)
                lv.first.push(c);
            }
            lv.of_cell[i] = id;
        }
        // Connections: true while some qualifying pair is not a diagonal pair
        // across a block's left or right edge.
        // Each pair of sectors met with its flag, merged below (a list rather
        // than a map: our tooling for speed, M8 C4 part 6).
        let mut met: Vec<(u32, u32, bool)> = Vec::with_capacity(cells.len());
        for (&(c, i), around) in cells.iter().zip(&around) {
            let s = lv.of_cell[i];
            if !usable[i] {
                continue;
            }
            for (d, (&(dx, dy), &j)) in STEPS.iter().zip(around).enumerate() {
                let Some(j) = j else { continue };
                let nc = CellXY::new(c.x + dx, c.y + dy);
                let t = lv.of_cell[j];
                // spec: S-0212 claim 13b (connected: neighbouring cells, both inside the usable area, at most 1 level apart, whatever the categories)
                if t == NONE || t == s || !usable[j] || (level[i] - level[j]).abs() > 1 {
                    continue;
                }
                // spec: S-0212 claim 13b (a diagonal pair whose cells lie in different block columns crosses a left or right edge on the slant)
                let slant = d % 2 == 1 && block_of(c, b).0 != block_of(nc, b).0;
                // A repeat of the last pair met adds nothing to the merge.
                if met.last() != Some(&(s, t, !slant)) {
                    met.push((s, t, !slant));
                }
            }
        }
        // spec: S-0212 claim 13b (an enabled link adds straight connections at every level, with no height or usable-area condition)
        for link in w.cells.links.iter().filter(|x| x.enabled) {
            for (a, b) in link_pairs(w, link) {
                let s = lv.sector(w, a);
                let t = lv.sector(w, b);
                if s == NONE || t == NONE || s == t {
                    continue;
                }
                // spec: S-0212 claim 13b (two sectors share at most one connection: joined by a link, it is straight)
                met.push((s, t, true));
                met.push((t, s, true));
            }
        }
        lv.conns = merge_met(lv.category.len(), met);
        levels.push(lv);
    }
    // spec: S-0212 claim 13b (each sector lies inside one sector of the next level, its parent)
    for l in 0..LEVELS - 1 {
        let mut parent = vec![NONE; levels[l].category.len()];
        for &(_, i) in &cells {
            let s = levels[l].of_cell[i];
            parent[s as usize] = levels[l + 1].of_cell[i];
        }
        levels[l].parent = parent;
    }
    levels[LEVELS - 1].parent = vec![NONE; levels[LEVELS - 1].category.len()];
    Sectors { levels }
}

/// The connections of `n` sectors from the pairs met, each (sector, other
/// sector, whether that pair was straight): by sector, ordered by the other
/// sector, one each, straight when any of its pairs was.
fn merge_met(n: usize, met: Vec<(u32, u32, bool)>) -> Vec<Vec<(u32, bool)>> {
    // Bucketed by sector (counted, then placed), each bucket sorted alone.
    let mut start: Vec<usize> = vec![0; n + 1];
    for &(s, _, _) in &met {
        start[s as usize + 1] += 1;
    }
    for s in 0..n {
        start[s + 1] += start[s];
    }
    let mut at = start.clone();
    let mut by = vec![(0u32, false); met.len()];
    for (s, t, st) in met {
        by[at[s as usize]] = (t, st);
        at[s as usize] += 1;
    }
    (0..n)
        .map(|s| {
            let bucket = &mut by[start[s]..start[s + 1]];
            bucket.sort_unstable();
            // Merged in place, then copied out at its size.
            let mut k = 0;
            for r in 0..bucket.len() {
                let (t, st) = bucket[r];
                if k > 0 && bucket[k - 1].0 == t {
                    bucket[k - 1].1 |= st;
                } else {
                    bucket[k] = (t, st);
                    k += 1;
                }
            }
            // spec: S-0212 claim 13b (diagonal when every such pair crosses on the slant, straight otherwise)
            bucket[..k].iter().map(|&(t, st)| (t, !st)).collect()
        })
        .collect()
}

/// The two side displacements of S-0212 claim 13b's table for the place
/// *i* of the first end's tile in its bridge or wooden-bridge role.
// nocite: the array length is the claim's two sides, not a behavioural number
pub fn side_displacements(i: i32) -> Option<[(i32, i32); 2]> {
    // spec: S-0212 claim 13b (table: 0, 1, 6 to 10 map north then south; 3, 4, 11 to 15 map east then west; 2, 5 map north-west then south-east)
    match i {
        0 | 1 | 6..=10 => Some([(0, -1), (0, 1)]),
        3 | 4 | 11..=15 => Some([(1, 0), (-1, 0)]),
        2 | 5 => Some([(-1, -1), (1, 1)]),
        _ => None,
    }
}

/// The cell pairs whose sectors an enabled bridge link connects (S-0212
/// claim 13b): its two end cells, and for each of the two sides the two end
/// cells moved by the same displacement, which the place of the first end's
/// tile in its bridge role alone decides. A first end whose tile is in
/// neither role adds no side pairs (the claim gives side cells only by that
/// tile).
fn link_pairs(w: &World, l: &crate::cells::BridgeLink) -> Vec<(CellXY, CellXY)> {
    // spec: S-0212 claim 13b (the sectors of the two end cells)
    let mut out = vec![(l.first, l.second)];
    let place = match (w.cells.cell(l.first), w.catalogue.as_ref()) {
        (Some(c), Some(cat)) => glasnost_map::bridges::role_index(&cat.roles, c.tile),
        _ => None,
    };
    if let Some(sides) = place.and_then(side_displacements) {
        let by = |c: CellXY, (dx, dy): (i32, i32)| CellXY::new(c.x + dx, c.y + dy);
        for d in sides {
            // spec: S-0212 claim 13b (each side: the first end plus its displacement to the second end plus the same displacement, exact integer cells)
            out.push((by(l.first, d), by(l.second, d)));
        }
    }
    out
}

/// Connections closed by the retries of one path computation, per level,
/// as unordered sector pairs.
pub type Closed = [BTreeSet<(u32, u32)>; LEVELS];

fn pair(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

/// The entry cost κ of a sector's category (S-0212 table T3).
fn kappa(cat: u8) -> i64 {
    // spec: S-0212 table T3 (open 1, crushable 0, wall-like 0, beach 1, water 1, partial obstacle 0, blocked 1, off-map 1)
    match cat {
        category::CRUSHABLE | category::WALL_LIKE | category::PARTIAL => 0,
        _ => 1,
    }
}

/// A pending route of the coarse search packed as `(cost << 32) | seq`
/// for single-instruction 4-ary min-heap ordering (claim 12a).
#[derive(Debug, Default)]
struct RouteHeap4 {
    data: Vec<u64>,
}

impl RouteHeap4 {
    #[inline]
    fn clear(&mut self) {
        self.data.clear();
    }

    #[inline]
    fn len(&self) -> usize {
        self.data.len()
    }

    #[inline]
    fn push(&mut self, cost: u32, seq: u32) {
        // nocite: bit-packing (cost, seq) into a single u64 min-heap key
        let item = (u64::from(cost) << 32) | u64::from(seq);
        let mut i = self.data.len();
        self.data.push(item);
        while i > 0 {
            // nocite: 4-ary heap parent index `(i - 1) >> 2`
            let p = (i - 1) >> 2;
            if self.data[p] <= item {
                break;
            }
            self.data[i] = self.data[p];
            i = p;
        }
        self.data[i] = item;
    }

    #[inline]
    fn pop(&mut self) -> Option<(u32, u32)> {
        let last = self.data.pop()?;
        if self.data.is_empty() {
            // nocite: unpacking (cost, seq) from u64 key
            return Some(((last >> 32) as u32, last as u32));
        }
        let top = self.data[0];
        let n = self.data.len();
        let mut i: usize = 0;
        loop {
            // nocite: 4-ary heap first child `(i << 2) + 1`
            let c0 = (i << 2) + 1;
            if c0 >= n {
                break;
            }
            // nocite: 4-ary heap branching factor
            let end = (c0 + 4).min(n);
            let mut best = c0;
            let mut best_key = self.data[c0];
            let mut j = c0 + 1;
            while j < end {
                let k = self.data[j];
                if k < best_key {
                    best_key = k;
                    best = j;
                }
                j += 1;
            }
            if last <= best_key {
                break;
            }
            self.data[i] = self.data[best];
            i = best;
        }
        self.data[i] = last;
        // nocite: unpacking (cost, seq) from u64 key
        Some(((top >> 32) as u32, top as u32))
    }
}

/// The threat a coarse search reads (S-0212 claim 16a, F5 and F7): the
/// moving unit's owner, whose records are read, and its threat
/// coefficient, which exceeds the binary64 value nearest 0.00001.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Threat {
    /// The house whose threat records are read.
    pub house: HouseId,
    /// The threat coefficient *k*.
    pub k: F64,
}

/// The threat a coarse search of unit `id` reads, or `None` when the
/// threat term is not used (S-0212 claim 13 and F7: *k* must exceed the
/// binary64 value nearest 0.00001).
pub fn threat_of(w: &World, id: ObjectId) -> Option<Threat> {
    let o = w.obj(id)?;
    let k = w.rules().unit(o.kind, o.type_index)?.threat_avoidance;
    // spec: S-0212 F7 and claim 13 (the threat term only when k exceeds the binary64 value nearest 0.00001; no unit is a team member, so k is its type's field)
    if !k.gt(crate::consts::THREAT_COEFFICIENT_MIN) {
        return None;
    }
    // spec: S-0212 claim 16a (the records read are always those of the moving unit's owner)
    Some(Threat { house: o.owner?, k })
}

/// The coarse threat *t*(*q*, *s*, *L*) of house `h` for the step from
/// sector `q` to sector `s` of level `l` (S-0212 F5).
fn coarse_threat(w: &World, lv: &SectorLevel, l: usize, q: u32, s: u32, h: HouseId) -> i64 {
    let rec = |b: crate::threat::Block| i64::from(crate::threat::record(w, h, b));
    match l {
        // spec: S-0212 F5 (level 0: t = 0 always)
        0 => 0,
        // spec: S-0212 F5 (level 1: the record of the threat block holding the entered sector, which is its block; q plays no part)
        1 => rec(crate::threat::block_of(lv.block[s as usize])),
        _ => {
            let seed = |x: u32| crate::threat::block_of(lv.first[x as usize]);
            let (qb, sb) = (seed(q), seed(s));
            // spec: S-0212 F5 (level 2: the same seed block, that block's record)
            if qb == sb {
                return rec(qb);
            }
            // spec: S-0212 F5 (d from the signs of the differences of the seed blocks' coordinates, y growing to the south)
            let (dx, dy) = ((sb.0 - qb.0).signum(), (sb.1 - qb.1).signum());
            // The smallest record of the quarters of the 8 × 8 block at
            // `origin` on its side towards (dx, dy).
            let side = |origin: CellXY, dx: i32, dy: i32| {
                let o = crate::threat::block_of(origin);
                // spec: S-0212 F5 (the quarters of an 8 × 8 block are threat blocks: north-west, north-east, south-west, south-east; the table's quarters on the side towards d)
                [(0, 0), (1, 0), (0, 1), (1, 1)]
                    .into_iter()
                    .filter(|&(ox, oy)| {
                        (dx == 0 || (ox == 1) == (dx > 0)) && (dy == 0 || (oy == 1) == (dy > 0))
                    })
                    .map(|(ox, oy)| rec((o.0 + ox, o.1 + oy)))
                    .min()
                    .unwrap_or(0)
            };
            // spec: S-0212 F5 (a: q's quarters towards d; b: s's quarters towards the opposite direction; t = ⌊(a + b) / 2⌋)
            let a = side(lv.block[q as usize], dx, dy);
            let b = side(lv.block[s as usize], -dx, -dy);
            // spec: S-0212 F5 (t = ⌊(a + b) / 2⌋)
            (a + b).div_euclid(2)
        }
    }
}

/// A reusable set of sector indices, cleared in constant time between
/// searches except when the generation wraps. Never saved or hashed.
#[derive(Debug, Default)]
pub(crate) struct SectorMarks {
    stamp: u32,
    seen: Vec<u32>,
}

impl SectorMarks {
    fn begin(&mut self, len: usize) {
        if self.seen.len() < len {
            self.seen.resize(len, 0);
        }
        if self.stamp == u32::MAX {
            // Clear even the tail retained from a larger level.
            self.seen.fill(0);
            self.stamp = 0;
        }
        self.stamp += 1;
    }

    pub(crate) fn set_chain(&mut self, len: usize, chain: &[u32]) {
        self.begin(len);
        for &s in chain {
            if let Some(slot) = self.seen[..len].get_mut(s as usize) {
                *slot = self.stamp;
            }
        }
    }

    pub(crate) fn contains(&self, sector: u32) -> bool {
        self.seen.get(sector as usize).copied() == Some(self.stamp)
    }
}

/// Reusable per-level working memory for [`coarse_level`].
#[derive(Debug, Default)]
struct LevelScratch {
    reached: SectorMarks,
    recorded: Vec<F32>,
    routes: Vec<(u32, u32)>,
    heap: RouteHeap4,
}

impl LevelScratch {
    fn begin(&mut self, len: usize) {
        self.reached.begin(len);
        if self.recorded.len() < len {
            self.recorded.resize(len, F32::ZERO);
        }
        self.routes.clear();
        self.heap.clear();
    }
}

/// Key for memoizing exact coarse corridor searches when no connections are
/// closed (invalidated whenever `threat.records_gen`, `regions.gen`, the
/// `Sectors` identity, or coarse rules flags change).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CoarseKey {
    zone: u8,
    threat_house: u8,
    start_sec: u32,
    dest_sec: u32,
    threat_k: u64,
}

impl CoarseKey {
    #[inline]
    fn new(zone: MovementZone, start_sec: u32, dest_sec: u32, threat: Option<Threat>) -> Self {
        let (threat_house, threat_k) = match threat {
            // nocite: sentinel u8::MAX denotes no threat term
            None => (u8::MAX, 0u64),
            Some(th) => (th.house.0, th.k.0),
        };
        Self {
            zone: zone as u8,
            threat_house,
            start_sec,
            dest_sec,
            threat_k,
        }
    }

    #[inline]
    fn slot(self, mask: usize) -> usize {
        // nocite: deterministic multiplicative mixing for direct-mapped derived cache
        let mut h = u64::from(self.start_sec).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ u64::from(self.dest_sec).wrapping_mul(0xbf58_476d_1ce4_e5b9)
            ^ self.threat_k.wrapping_mul(0x94d0_49bb_1331_11eb)
            ^ (u64::from(self.zone) << 8)
            ^ u64::from(self.threat_house);
        // nocite: avalanche shift
        h ^= h >> 32;
        (h as usize) & mask
    }
}

/// Direct-mapped derived cache of exact coarse corridor results (full 3-level
/// chains and level-2 chains) valid within one `(regions_rev, secs_ptr,
/// rules_flags)` geometry epoch, with per-entry house threat generation so
/// `threat == None` entries persist across unit movement and each house's
/// entries only invalidate when that house's own threat records change.
/// Never saved, hashed, or iterated.
#[derive(Debug, Default)]
struct CoarseCache {
    epoch: (u64, usize, u8),
    stamp: u32,
    full_stamp: Vec<u32>,
    full_tgen: Vec<u64>,
    full_key: Vec<CoarseKey>,
    full_val: Vec<Result<Arc<Chains>, CoarseFail>>,
    l2_stamp: Vec<u32>,
    l2_tgen: Vec<u64>,
    l2_key: Vec<CoarseKey>,
    l2_val: Vec<Option<Arc<[u32]>>>,
}

// nocite: direct-mapped derived cache capacities (powers of two)
const COARSE_FULL_CAP: usize = 2048;
// nocite: direct-mapped derived cache capacities (powers of two)
const COARSE_L2_CAP: usize = 512;

impl CoarseCache {
    fn sync(&mut self, epoch: (u64, usize, u8)) {
        if self.full_stamp.is_empty() {
            let empty_key = CoarseKey {
                zone: 0,
                threat_house: u8::MAX,
                start_sec: NONE,
                dest_sec: NONE,
                threat_k: 0,
            };
            self.full_stamp = vec![0; COARSE_FULL_CAP];
            self.full_tgen = vec![0; COARSE_FULL_CAP];
            self.full_key = vec![empty_key; COARSE_FULL_CAP];
            self.full_val = vec![Err(CoarseFail::NoChain); COARSE_FULL_CAP];
            self.l2_stamp = vec![0; COARSE_L2_CAP];
            self.l2_tgen = vec![0; COARSE_L2_CAP];
            self.l2_key = vec![empty_key; COARSE_L2_CAP];
            self.l2_val = vec![None; COARSE_L2_CAP];
            self.epoch = epoch;
            self.stamp = 1;
            return;
        }
        if self.epoch != epoch {
            self.epoch = epoch;
            if self.stamp == u32::MAX {
                self.full_stamp.fill(0);
                self.l2_stamp.fill(0);
                self.stamp = 0;
            }
            self.stamp += 1;
        }
    }

    #[inline]
    fn get_full(&self, key: CoarseKey, tgen: u64) -> Option<&Result<Arc<Chains>, CoarseFail>> {
        let i = key.slot(COARSE_FULL_CAP - 1);
        (self.full_stamp[i] == self.stamp && self.full_tgen[i] == tgen && self.full_key[i] == key)
            .then(|| &self.full_val[i])
    }

    #[inline]
    fn put_full(&mut self, key: CoarseKey, tgen: u64, val: Result<Arc<Chains>, CoarseFail>) {
        let i = key.slot(COARSE_FULL_CAP - 1);
        self.full_stamp[i] = self.stamp;
        self.full_tgen[i] = tgen;
        self.full_key[i] = key;
        self.full_val[i] = val;
    }

    #[inline]
    fn get_l2(&self, key: CoarseKey, tgen: u64) -> Option<&Option<Arc<[u32]>>> {
        let i = key.slot(COARSE_L2_CAP - 1);
        (self.l2_stamp[i] == self.stamp && self.l2_tgen[i] == tgen && self.l2_key[i] == key)
            .then(|| &self.l2_val[i])
    }

    #[inline]
    fn put_l2(&mut self, key: CoarseKey, tgen: u64, val: Option<Arc<[u32]>>) {
        let i = key.slot(COARSE_L2_CAP - 1);
        self.l2_stamp[i] = self.stamp;
        self.l2_tgen[i] = tgen;
        self.l2_key[i] = key;
        self.l2_val[i] = val;
    }
}

/// Reusable working memory of [`coarse_why`], held in
/// [`crate::path::SearchScratch`]. Not game state: every level starts from a
/// fresh generation stamp.
#[derive(Debug, Default)]
pub(crate) struct CoarseScratch {
    level: LevelScratch,
    upper: SectorMarks,
    cache: CoarseCache,
}

/// Precomputed 8-bit bitmask of sector categories with `zone_table(zone, cat) == Answer::Yes`.
#[inline]
fn zone_cat_mask(zone: MovementZone) -> u8 {
    let mut mask = 0u8;
    // nocite: 8-bit mask covering passability category codes 0..8
    for cat in 0u8..8 {
        if passability::zone_table(zone, cat) == Answer::Yes {
            mask |= 1u8 << cat;
        }
    }
    mask
}

/// Whether sector `x` is allowed at this coarse level given precomputed
/// `zone_mask` and optional upper-level corridor membership `upper`.
#[inline]
fn sector_allowed(lv: &SectorLevel, x: u32, zone_mask: u8, upper: Option<&SectorMarks>) -> bool {
    let cat = lv.category[x as usize];
    // spec: S-0212 claim 13 (on a corridor only with zone answer yes; below level 2 only with the parent on the corridor above, or crushable)
    ((zone_mask >> cat) & 1) != 0
        && match upper {
            None => true,
            Some(up) => up.contains(lv.parent[x as usize]) || cat == category::CRUSHABLE,
        }
}

/// The coarse search of one level (S-0212 claim 13, F9): the chain of
/// sectors from `start` to `dest`, or `None`.
#[allow(clippy::too_many_arguments)]
fn coarse_level(
    w: &World,
    lv: &SectorLevel,
    l: usize,
    start: u32,
    dest: u32,
    zone_mask: u8,
    upper: Option<&SectorMarks>,
    closed: &BTreeSet<(u32, u32)>,
    threat: Option<Threat>,
    scratch: &mut LevelScratch,
) -> Option<Vec<u32>> {
    let r = w.rules();
    let mode = r.mode;
    let keep_cost = r.quirks.coarse_limit_records_cost;
    // spec: S-0212 claim 13 (when start and destination lie in the same sector, the corridor is that sector)
    if start == dest {
        return Some(vec![start]);
    }
    scratch.begin(lv.category.len());
    let stamp = scratch.reached.stamp;
    scratch.reached.seen[start as usize] = stamp;
    scratch.recorded[start as usize] = F32::ZERO;
    scratch.routes.push((start, NONE));
    // spec: S-0212 claim 12a (the route to the start's sector is recorded first)
    scratch.heap.push(0, 0);
    let has_closed = !closed.is_empty();
    // nocite: exact IEEE 754 binary32 representation of 1.0 (kappa is 0 or 1)
    const F32_ONE: F32 = F32(0x3f80_0000);
    while let Some((rt_cost, rt_seq)) = scratch.heap.pop() {
        let (s, _) = scratch.routes[rt_seq as usize];
        if s == dest {
            // spec: S-0212 claim 13 (the level's search ends when the pending route taken next is a route to the destination's sector; its chain is the corridor)
            let mut chain = Vec::new();
            let mut k = rt_seq;
            while k != NONE {
                let (sec, pred) = scratch.routes[k as usize];
                chain.push(sec);
                k = pred;
            }
            chain.reverse();
            return Some(chain);
        }
        let cq = F32(rt_cost);
        // spec: S-0212 claim 12a (new routes recorded in the order of the sectors they enter, by first cell)
        for &(t, diagonal) in &lv.conns[s as usize] {
            // spec: S-0212 claim 13 (connections closed by a retry are not used)
            if (has_closed && closed.contains(&pair(s, t)))
                || !sector_allowed(lv, t, zone_mask, upper)
            {
                continue;
            }
            // spec: S-0212 F5 (T = trunc(trunc₅₃(t × k)); 0 when the coefficient test fails, F9)
            let big_t_i64 = threat.map_or(0i64, |th| {
                let tv = coarse_threat(w, lv, l, s, t, th.house);
                if tv == 0 {
                    return 0;
                }
                let tk = F64::from_i64(tv, mode).mul(th.k, mode);
                let whole = tk.trunc_i128().unwrap_or(0);
                i64::try_from(whole).unwrap_or(0)
            });
            // spec: S-0212 F9 (cost(s) = trunc₂₄(trunc₅₃(trunc₅₃(κ + cost(q)) + T) + λ))
            let kv = kappa(lv.category[t as usize]);
            let cost = if big_t_i64 == 0 && !diagonal {
                if kv == 0 {
                    cq
                } else {
                    F32_ONE.add_via_f64(cq, mode)
                }
            } else {
                let mut sum = if kv == 0 {
                    cq.to_f64()
                } else {
                    crate::consts::ONE.add(cq.to_f64(), mode)
                };
                if big_t_i64 != 0 {
                    sum = sum.add(F64::from_i64(big_t_i64, mode), mode);
                }
                if diagonal {
                    sum = sum.add(crate::consts::DIAGONAL_CONNECTION, mode);
                }
                sum.to_f32(mode)
            };
            let ti = t as usize;
            let better = if scratch.reached.seen[ti] != stamp {
                true
            } else {
                // spec: S-0212 F9 (a reached sector takes a new route only when strictly cheaper, an exact comparison)
                // Both `cost` and `recorded[ti]` are non-negative finite F32s.
                cost.0 < scratch.recorded[ti].0
            };
            if !better {
                continue;
            }
            // spec: S-0212 claim 13 (at most 9999 routes pending)
            if scratch.heap.len() >= 9999 {
                // spec: S-0212 claim 13 (a route found at the limit is never pending; quirks.coarse_limit_records_cost)
                if keep_cost {
                    scratch.reached.seen[ti] = stamp;
                    scratch.recorded[ti] = cost;
                }
                continue;
            }
            scratch.reached.seen[ti] = stamp;
            scratch.recorded[ti] = cost;
            let seq = scratch.routes.len() as u32;
            scratch.routes.push((t, rt_seq));
            scratch.heap.push(cost.0, seq);
        }
    }
    None
}

/// The corridor of every level, level 0 first.
pub type Chains = [Vec<u32>; LEVELS];

/// Why a coarse search failed (S-0212 claim 13 and departure D2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoarseFail {
    /// No chain at some level.
    NoChain,
    /// A chosen chain has more than 500 sectors at some level (departure D2).
    ChainLength,
}

/// The coarse search of S-0212 claim 13 at every level, from the top level
/// down, for movement zone `zone`, from cell `start` to cell `dest` (the
/// coarse end cells), with no threat term.
pub fn coarse(
    w: &World,
    secs: &Sectors,
    zone: MovementZone,
    start: CellXY,
    dest: CellXY,
    closed: &Closed,
) -> Option<Chains> {
    coarse_why(w, secs, zone, start, dest, closed, None).ok()
}

/// [`coarse`] with the threat term of `threat` (S-0212 F5), telling a
/// chain-length failure (departure D2) from the others.
pub fn coarse_why(
    w: &World,
    secs: &Sectors,
    zone: MovementZone,
    start: CellXY,
    dest: CellXY,
    closed: &Closed,
    threat: Option<Threat>,
) -> Result<Chains, CoarseFail> {
    coarse_why_arc(w, secs, zone, start, dest, closed, threat).map(|c| (*c).clone())
}

/// Shared-chain variant of [`coarse_why`] that avoids cloning cached `Chains`
/// across units searching the same corridor within one threat/region epoch.
pub(crate) fn coarse_why_arc(
    w: &World,
    secs: &Sectors,
    zone: MovementZone,
    start: CellXY,
    dest: CellXY,
    closed: &Closed,
    threat: Option<Threat>,
) -> Result<Arc<Chains>, CoarseFail> {
    if secs.levels.len() < LEVELS {
        return Err(CoarseFail::NoChain);
    }
    let (Some(start_i), Some(dest_i)) = (w.cells.idx(start), w.cells.idx(dest)) else {
        return Err(CoarseFail::NoChain);
    };
    let s0 = secs.levels[0].sector_at(start_i);
    let t0 = secs.levels[0].sector_at(dest_i);
    let s2 = secs.levels[LEVELS - 1].sector_at(start_i);
    let t2 = secs.levels[LEVELS - 1].sector_at(dest_i);
    if s0 == NONE || t0 == NONE || s2 == NONE || t2 == NONE {
        return Err(CoarseFail::NoChain);
    }
    let r = w.rules();
    let rules_flags = u8::from(matches!(r.mode, glasnost_num::Rounding::Nearest))
        | (u8::from(r.quirks.coarse_limit_records_cost) << 1);
    let epoch = (
        w.regions.rev,
        std::ptr::from_ref(secs) as usize,
        rules_flags,
    );
    let tgen = threat.map_or(0, |th| w.threat.records_gen.get(th.house));
    let all_open = closed.iter().all(BTreeSet::is_empty);
    let full_key = CoarseKey::new(zone, s0, t0, threat);
    let l2_key = CoarseKey::new(zone, s2, t2, threat);

    let mut scratch = w.scratch.borrow_mut();
    let cs = &mut scratch.coarse;
    cs.cache.sync(epoch);
    if all_open && let Some(hit) = cs.cache.get_full(full_key, tgen) {
        return hit.clone();
    }

    let zone_mask = zone_cat_mask(zone);
    let mut chains: Chains = Default::default();
    let res: Result<Arc<Chains>, CoarseFail> = (|| {
        for l in (0..LEVELS).rev() {
            let lv = secs.levels.get(l).ok_or(CoarseFail::NoChain)?;
            let s = lv.sector_at(start_i);
            let t = lv.sector_at(dest_i);
            if s == NONE || t == NONE {
                return Err(CoarseFail::NoChain);
            }
            let upper = (l < LEVELS - 1).then_some(&cs.upper);
            let chain = if l == LEVELS - 1 && closed[l].is_empty() {
                if let Some(cached_l2) = cs.cache.get_l2(l2_key, tgen) {
                    match cached_l2 {
                        Some(arc) => arc.to_vec(),
                        None => return Err(CoarseFail::NoChain),
                    }
                } else {
                    let computed = if !sector_allowed(lv, s, zone_mask, None)
                        || !sector_allowed(lv, t, zone_mask, None)
                    {
                        None
                    } else {
                        coarse_level(
                            w,
                            lv,
                            l,
                            s,
                            t,
                            zone_mask,
                            None,
                            &closed[l],
                            threat,
                            &mut cs.level,
                        )
                    };
                    let arc: Option<Arc<[u32]>> = computed.as_deref().map(Arc::from);
                    cs.cache.put_l2(l2_key, tgen, arc);
                    computed.ok_or(CoarseFail::NoChain)?
                }
            } else {
                if !sector_allowed(lv, s, zone_mask, upper)
                    || !sector_allowed(lv, t, zone_mask, upper)
                {
                    return Err(CoarseFail::NoChain);
                }
                coarse_level(
                    w,
                    lv,
                    l,
                    s,
                    t,
                    zone_mask,
                    upper,
                    &closed[l],
                    threat,
                    &mut cs.level,
                )
                .ok_or(CoarseFail::NoChain)?
            };
            // spec: S-0212 Constants and departure D2 (a chain of more than 500 sectors: a failed coarse search)
            if chain.len() > 500 {
                return Err(CoarseFail::ChainLength);
            }
            if l > 0 {
                cs.upper.set_chain(lv.category.len(), &chain);
            }
            chains[l] = chain;
        }
        Ok(Arc::new(chains))
    })();
    if all_open {
        cs.cache.put_full(full_key, tgen, res.clone());
    }
    res
}

/// Whether a ground-layer cell has the corridor exemption (S-0212 claim
/// 13): it lies in the exemption rectangle of a building on the map, or
/// one of its eight neighbours holds a vehicle, an infantry unit, a terrain
/// object or a wall section, on either layer, or is the cell an aircraft
/// gives the exemption around ([`crate::threat`]).
pub fn exempt(w: &World, c: CellXY) -> bool {
    // spec: S-0212 claim 13 (a cell in the exemption rectangle of a building on the map)
    if crate::threat::in_rect(w, c) {
        return true;
    }
    let r = w.rules();
    STEPS.iter().any(|&(dx, dy)| {
        let n = CellXY::new(c.x + dx, c.y + dy);
        // spec: S-0212 claim 13 (an aircraft gives the exemption around its placement cell and its landing cells, not in flight)
        if crate::threat::aircraft_around(w, n) {
            return true;
        }
        let Some(cell) = w.cells.cell(n) else {
            return false;
        };
        // spec: S-0212 claim 13 (a wall section in a neighbour)
        let wall = cell.overlay != glasnost_map::NO_OVERLAY
            && r.overlays
                .get(usize::from(cell.overlay))
                .is_some_and(|o| o.wall);
        wall || [crate::world::Layer::Ground, crate::world::Layer::Deck]
            .iter()
            .flat_map(|&l| w.cells.list(n, l).iter())
            // spec: S-0212 claim 13 (a vehicle, an infantry unit or a terrain object in a neighbour, on its ground or its deck)
            .any(|&o| {
                w.obj(o).is_some_and(|x| {
                    matches!(x.kind, Kind::Vehicle | Kind::Infantry | Kind::Terrain)
                })
            })
    })
}

/// The outcome-or-category condition of S-0212 claim 13a for cell `c`,
/// entered by a step from cell `from`, for a mover read once.
fn free_condition(
    w: &World,
    mover: Option<&occupancy::Mover<'_>>,
    zone: MovementZone,
    from: CellXY,
    c: CellXY,
) -> bool {
    let Some(i) = w.cells.idx(c) else {
        return false;
    };
    // spec: S-0212 claim 13a and Edge cases (quirks.corridor_free_part_ignores_height off: a cell whose entry from the step's start the height rule of claim 10 refuses is not in the free part and does not count for its borders)
    if !w.rules().quirks.corridor_free_part_ignores_height
        && !crate::path::height_ok(w, from, false, c)
    {
        return false;
    }
    let usable = passability::zone_table(zone, w.cells.category[i]) == Answer::Yes;
    let level = level_of(w, c);
    // spec: S-0212 claim 13a (the entry outcome for the unit at the cell's own height level)
    let clear = match mover {
        Some(mv) if mv.o.kind == Kind::Infantry => {
            occupancy::infantry_outcome_of(w, mv, c, level) == Outcome::Clear
        }
        Some(mv) if mv.o.kind == Kind::Aircraft => true,
        Some(mv) => occupancy::vehicle_outcome_of(w, mv, c, level) == Outcome::Clear,
        None => false,
    };
    if w.rules().quirks.corridor_free_part_unusable_cells {
        // spec: S-0212 claim 13a (clear, or a category the unit's own zone cannot use; quirks.corridor_free_part_unusable_cells)
        clear || !usable
    } else {
        // spec: S-0212 claim 13a (switch off: usable and clear)
        clear && usable
    }
}

/// The effect of a failed cell search inside a corridor on level `l`
/// (S-0212 claims 13 and 13a). Closes connections in `closed`; returns
/// `false` when the corridor is abandoned.
#[allow(clippy::too_many_arguments)]
pub fn retry(
    w: &World,
    secs: &Sectors,
    unit: ObjectId,
    zone: MovementZone,
    l: usize,
    progress: CellXY,
    chain: &[u32],
    closed: &mut BTreeSet<(u32, u32)>,
) -> bool {
    let Some(lv) = secs.levels.get(l) else {
        return false;
    };
    let s = lv.sector(w, progress);
    if s == NONE {
        return false;
    }
    let mover = occupancy::Mover::of(w, unit);
    let b = block_size(l);
    // The free part of S: from the progress cell, by steps inside S through
    // cells that meet the condition.
    let mut free: BTreeSet<CellXY> = BTreeSet::new();
    let mut todo = vec![progress];
    free.insert(progress);
    let mut borders: BTreeSet<u32> = BTreeSet::new();
    while let Some(c) = todo.pop() {
        for (dx, dy) in STEPS {
            let n = CellXY::new(c.x + dx, c.y + dy);
            let t = lv.sector(w, n);
            if t == NONE || !free_condition(w, mover.as_ref(), zone, c, n) {
                continue;
            }
            if t == s {
                // spec: S-0212 claim 13a (the free part: reached from the progress cell by steps inside S)
                if free.insert(n) {
                    todo.push(n);
                }
            } else {
                // spec: S-0212 claim 13a (the free part borders a sector whose cell next to it meets the condition)
                borders.insert(t);
            }
        }
    }
    let split = if w.rules().quirks.corridor_split_probe {
        // spec: S-0212 claim 13a (the probe cell (x + x mod B, y + y mod B); split when it is inside, in S, and the free part does not cover the block)
        let probe = CellXY::new(
            progress.x + progress.x.rem_euclid(b),
            progress.y + progress.y.rem_euclid(b),
        );
        w.cells.usable(probe) && lv.sector(w, probe) == s && (free.len() as i32) < b * b
    } else {
        // spec: S-0212 claim 13a (switch off: split when a cell of S inside the usable area is not in the free part)
        let o = lv.block[s as usize];
        (0..b).any(|dy| {
            (0..b).any(|dx| {
                let c = CellXY::new(o.x + dx, o.y + dy);
                lv.sector(w, c) == s && w.cells.usable(c) && !free.contains(&c)
            })
        })
    };
    if !split {
        // spec: S-0212 claim 13 (whole: close the connections from S to every sector the free part does not border)
        for &(t, _) in &lv.conns[s as usize] {
            if !borders.contains(&t) {
                closed.insert(pair(s, t));
            }
        }
        return true;
    }
    let Some(k) = chain.iter().position(|&x| x == s) else {
        // spec: S-0212 claim 13 (split, S not on the corridor: the corridor is abandoned)
        return false;
    };
    // spec: S-0212 claim 13 (split, fewer than 2 sectors: the corridor is abandoned)
    if chain.len() < 2 {
        return false;
    }
    // spec: S-0212 claim 13 (split: close S to the next corridor sector, or the previous one to S when S is last)
    let (a, c) = if k + 1 < chain.len() {
        (s, chain[k + 1])
    } else {
        (chain[k - 1], s)
    };
    closed.insert(pair(a, c));
    // spec: S-0212 claim 13 (and the earlier of the two to every sector adjacent to both)
    let of = |x: u32| -> BTreeSet<u32> { lv.conns[x as usize].iter().map(|&(t, _)| t).collect() };
    let both: Vec<u32> = of(a).intersection(&of(c)).copied().collect();
    for t in both {
        closed.insert(pair(a, t));
    }
    true
}

#[cfg(test)]
mod build_tests {
    use super::*;
    use crate::testkit;
    use std::collections::BTreeMap;

    // spec: S-0212 claims 7 and 13 (level-0 and upper corridor membership)
    #[test]
    fn sector_marks_forget_stale_chains_across_wrap_and_resize() {
        let mut marks = SectorMarks::default();
        marks.set_chain(8, &[0, 3, 7]);
        marks.stamp = u32::MAX - 1;
        for (len, chain) in [
            (5, &[1, 2][..]),
            (2, &[1, 7][..]), // stale tail and an out-of-level sector
            (10, &[4, 9][..]),
            (0, &[][..]),
        ] {
            marks.set_chain(len, chain);
            let mut fresh = SectorMarks::default();
            fresh.set_chain(len, chain);
            for sector in (0..10).chain([NONE]) {
                assert_eq!(marks.contains(sector), fresh.contains(sector));
            }
        }
    }

    // spec: S-0212 claim 13 (the same coarse chains with or without prior searches)
    #[test]
    fn reused_coarse_search_matches_fresh_levels_across_wrap() {
        let w = testkit::game_with(&testkit::ruleset(), 30, 3);
        let secs = &w.regions.sectors;
        let closed = Closed::default();
        let search =
            |world: &World, a, b| coarse(world, secs, MovementZone::Normal, a, b, &closed).unwrap();
        let a = CellXY::new(21, 30);
        let b = CellXY::new(39, 30);
        let fresh = w.clone();
        let want = search(&fresh, a, b);
        assert!(want.iter().all(|chain| chain.len() > 1));
        {
            let cs = &mut w.scratch.borrow_mut().coarse;
            let n = secs.levels[0].category.len();
            cs.level.begin(n);
            cs.level.reached.seen.fill(1);
            cs.level.reached.stamp = u32::MAX - 1;
            cs.upper.set_chain(n, &[]);
            cs.upper.seen.fill(1);
            cs.upper.stamp = u32::MAX - 1;
        }
        assert_eq!(search(&w, a, b), want);
        assert_eq!(search(&w, b, a), search(&w.clone(), b, a));
        assert_eq!(search(&w, a, b), want);
    }

    /// The sectors' build as it was before M8 C4 part 6 (maps by root and
    /// by pair of sectors).
    fn build_as_before(w: &World) -> Sectors {
        let region = &w.regions.region;
        // Cells of a region, row by row (increasing y, then x): sectors are
        // numbered in the order of their first cells (claim 12a).
        let mut cells: Vec<(CellXY, usize)> = w
            .cells
            .grid
            .iter()
            .filter_map(|(c, _)| w.cells.idx(c).map(|i| (c, i)))
            .filter(|&(_, i)| region.get(i).is_some_and(|&r| r != u32::MAX))
            .collect();
        cells.sort_by_key(|&(c, _)| (c.y, c.x));
        let n = w.cells.grid.len();
        let mut levels: Vec<SectorLevel> = Vec::with_capacity(LEVELS);
        for l in 0..LEVELS {
            let b = block_size(l);
            let mut dsu = Dsu::new(n);
            for &(c, i) in &cells {
                for (dx, dy) in STEPS {
                    let nc = CellXY::new(c.x + dx, c.y + dy);
                    let Some(j) = w.cells.idx(nc) else { continue };
                    if region[j] == region[i]
                        && block_of(c, b) == block_of(nc, b)
                        && (level_of(w, c) - level_of(w, nc)).abs() <= 1
                    {
                        dsu.union(i as u32, j as u32);
                    }
                }
            }
            let mut lv = SectorLevel {
                of_cell: vec![NONE; n],
                ..Default::default()
            };
            let mut label: BTreeMap<u32, u32> = BTreeMap::new();
            for &(c, i) in &cells {
                let root = dsu.find(i as u32);
                let next = lv.category.len() as u32;
                let id = *label.entry(root).or_insert(next);
                if id == next {
                    lv.category.push(w.cells.category[i]);
                    let (bx, by) = block_of(c, b);
                    lv.block.push(CellXY::new(bx * b, by * b));
                    lv.first.push(c);
                }
                lv.of_cell[i] = id;
            }
            // Connections: true while some qualifying pair is not a diagonal pair
            // across a block's left or right edge.
            let mut straight: BTreeMap<(u32, u32), bool> = BTreeMap::new();
            for &(c, i) in &cells {
                let s = lv.of_cell[i];
                if !w.cells.usable(c) {
                    continue;
                }
                for (d, (dx, dy)) in STEPS.iter().enumerate() {
                    let nc = CellXY::new(c.x + dx, c.y + dy);
                    let Some(j) = w.cells.idx(nc) else { continue };
                    let t = lv.of_cell[j];
                    if t == NONE
                        || t == s
                        || !w.cells.usable(nc)
                        || (level_of(w, c) - level_of(w, nc)).abs() > 1
                    {
                        continue;
                    }
                    let slant = d % 2 == 1 && block_of(c, b).0 != block_of(nc, b).0;
                    *straight.entry((s, t)).or_insert(false) |= !slant;
                }
            }
            for link in w.cells.links.iter().filter(|x| x.enabled) {
                for (a, b) in link_pairs(w, link) {
                    let s = lv.sector(w, a);
                    let t = lv.sector(w, b);
                    if s == NONE || t == NONE || s == t {
                        continue;
                    }
                    straight.insert((s, t), true);
                    straight.insert((t, s), true);
                }
            }
            lv.conns = vec![Vec::new(); lv.category.len()];
            for (&(s, t), &st) in &straight {
                lv.conns[s as usize].push((t, !st));
            }
            levels.push(lv);
        }
        for l in 0..LEVELS - 1 {
            let mut parent = vec![NONE; levels[l].category.len()];
            for &(_, i) in &cells {
                let s = levels[l].of_cell[i];
                parent[s as usize] = levels[l + 1].of_cell[i];
            }
            levels[l].parent = parent;
        }
        levels[LEVELS - 1].parent = vec![NONE; levels[LEVELS - 1].category.len()];
        Sectors { levels }
    }

    /// Our tooling for speed (M8 C4 part 6): over a map of mixed
    /// categories and levels, the sectors and connections (S-0212 claim
    /// 13b) are those the build as it was before gives, level by level.
    #[test]
    fn the_sectors_are_built_as_before() {
        const SIZE: i32 = 30; // nocite: test data of our own
        let mut w = testkit::game_with(&testkit::ruleset(), SIZE, 3);
        // A small generator of our own (test data): mixed categories and levels.
        let mut r: u32 = 12345;
        let mut next = move |m: u32| {
            r = r.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (r >> 16) % m
        };
        let cells: Vec<CellXY> = w.cells.grid.iter().map(|(c, _)| c).collect();
        for c in cells {
            let i = w.cells.idx(c).expect("a legal cell");
            if w.cells.category[i] != category::OFF_MAP {
                w.cells.category[i] = [
                    category::OPEN,
                    category::WATER,
                    category::BLOCKED,
                    category::OPEN,
                ][next(4) as usize];
            }
            if let Some(cell) = w.cells.grid.get_mut(c) {
                cell.level = (next(5) as i8).min(3);
            }
        }
        crate::regions::rebuild(&mut w);
        let want = build_as_before(&w);
        let got = &w.regions.sectors;
        assert_eq!(got.levels.len(), want.levels.len());
        let mut conns = 0;
        for (l, (g, e)) in got.levels.iter().zip(&want.levels).enumerate() {
            assert_eq!(g.of_cell, e.of_cell, "level {l}");
            assert_eq!(g.parent, e.parent, "level {l}");
            assert_eq!(g.category, e.category, "level {l}");
            assert_eq!(g.block, e.block, "level {l}");
            assert_eq!(g.first, e.first, "level {l}");
            assert_eq!(g.conns, e.conns, "level {l}");
            conns += e.conns.iter().map(Vec::len).sum::<usize>();
            assert!(
                e.conns.iter().flatten().any(|c| c.1),
                "level {l}: a diagonal connection"
            );
        }
        assert!(conns > 0);
    }

    /// Derived `CoarseCache` matches uncached `coarse_why` across repeated
    /// no-threat queries, per-house threat mutations, and region rebuilds.
    #[test]
    fn coarse_cache_matches_uncached_across_threat_and_region_changes() {
        const SIZE: i32 = 24; // nocite: synthetic test map size
        let mut w = testkit::game_with(&testkit::ruleset(), SIZE, 7);
        crate::regions::ensure(&mut w);
        let start = CellXY::new(4, 4);
        let dest = CellXY::new(18, 18);
        let empty: Closed = Default::default();
        let zone = MovementZone::Normal;
        let k = F64::from_i64(1, w.rules().mode);
        let th0 = Some(Threat {
            house: HouseId(0),
            k,
        });
        let th1 = Some(Threat {
            house: HouseId(1),
            k,
        });

        let fresh_uncached = |world: &World, threat: Option<Threat>| {
            let copy = world.clone();
            // Cloned world has a fresh empty SearchScratch.
            coarse_why(
                &copy,
                &copy.regions.sectors,
                zone,
                start,
                dest,
                &empty,
                threat,
            )
        };

        // 1. No-threat query caches and matches uncached across repeated calls.
        let a = coarse_why(&w, &w.regions.sectors, zone, start, dest, &empty, None);
        let b = coarse_why(&w, &w.regions.sectors, zone, start, dest, &empty, None);
        assert_eq!(a, b);
        assert_eq!(a, fresh_uncached(&w, None));

        // 2. Per-house threat query caches, then invalidates when threat records mutate.
        let t0_before = coarse_why(&w, &w.regions.sectors, zone, start, dest, &empty, th0);
        let t1_before = coarse_why(&w, &w.regions.sectors, zone, start, dest, &empty, th1);
        assert_eq!(t0_before, fresh_uncached(&w, th0));
        assert_eq!(t1_before, fresh_uncached(&w, th1));

        // Spawn an enemy of house 0 in the middle of the map to change house 0's threat records.
        let enemy = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 1, CellXY::new(11, 11), 0);
        crate::threat::entered(&mut w, enemy);
        let t0_after = coarse_why(&w, &w.regions.sectors, zone, start, dest, &empty, th0);
        let t1_after = coarse_why(&w, &w.regions.sectors, zone, start, dest, &empty, th1);
        assert_eq!(t0_after, fresh_uncached(&w, th0));
        assert_eq!(t1_after, fresh_uncached(&w, th1));

        // 3. Region rebuild invalidates cached corridors even for threat == None.
        let mid = CellXY::new(11, 11);
        if let Some(i) = w.cells.idx(mid) {
            w.cells.category[i] = category::BLOCKED;
        }
        crate::regions::rebuild(&mut w);
        let a_after = coarse_why(&w, &w.regions.sectors, zone, start, dest, &empty, None);
        assert_eq!(a_after, fresh_uncached(&w, None));
    }
}
