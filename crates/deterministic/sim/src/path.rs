//! Pathfinding (S-0212), behind the [`Pathfinder`] interface.
//!
//! [`S0212`] implements the specified parts of S-0212: the reachability
//! gate (claim 6), the cell search with its costs, estimate, recording and
//! limits and order among equal entries (claims 7 to 12a, F1, F2), a
//! blocked destination (claim 15), the flattening of right-angle turns
//! (claim 17), the shortening of early detours (claim 18), congestion marks
//! (claim 19), path storage and retry delays (claims 20, 21), failures
//! (claim 23), destination substitution (claim 24) and the nearby-cell
//! search (claim 25), over (cell, search layer) pairs. The corridor (claims
//! 13 to 14, the estimate E of claim 24) is in [`crate::corridor`]; the
//! searches of a path computation with it are `corridor_search`'s.

use std::collections::{BTreeMap, BTreeSet};

use glasnost_map::CellXY;
use glasnost_num::geom::{root_floor, table_root};
use glasnost_num::{F32, F64, Rounding};
use glasnost_rules::sim::{LocomotionClass, MovementZone};
use serde::{Deserialize, Serialize};

use crate::corridor;
use crate::occupancy::{self, Outcome};
use crate::regions::{self, Reach, STEPS};
use crate::rules::{Behaviour, Kind, Locomotor};
use crate::world::{Layer, Object, ObjectId, Pos, Target, World};

/// A unit's stored path and its timers (S-0212 claims 20 to 22).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathState {
    /// Stored step directions, first step first (at most 24).
    pub steps: Vec<u8>,
    /// Tick at which the retry delay is over.
    pub retry_at: i32,
    /// Tick at which the current blockage began, if any.
    pub blocked_since: Option<i32>,
    /// A walker's destination when its current blockage began
    /// (`blocked_since`). A blockage met under another destination starts
    /// the blockage delay afresh (S-0209 claim 10, r60), also when the
    /// destination was written without reaching the locomotor. An
    /// assignment of the same destination restarts it at the assignment
    /// itself (r76, [`destination_changed`]).
    #[serde(default)]
    pub blocked_for: Option<Target>,
    /// The destination the stored path was computed for.
    pub for_goal: Option<CellXY>,
    /// A walker's destination at the failed search that ended its movement
    /// in progress while it kept that destination (S-0212 claim 23, the
    /// sentence after its table; S-0417 claim 17, *No path*). Cleared when
    /// a destination reaches the locomotor or a path is found.
    #[serde(default)]
    pub failed_for: Option<Target>,
    /// The destination the unit held when its running retry delay started
    /// ([`start_delay`]). For the driving and walk locomotors the delay
    /// ends once the destination is no longer this one (S-0212 claim 21,
    /// [`waits`]); none: the delay is tied to no destination and runs
    /// until its tick.
    #[serde(default)]
    pub retry_for: Option<Target>,
    /// The unit gives way in a deadlock with no way round
    /// (`quirks.deadlock_no_yield` off; our design, C7 part 5); none
    /// otherwise.
    #[serde(default)]
    pub yielding: Option<Yield>,
    /// The destination a walker's move is held for (our design, C7 part 6
    /// hold, `quirks.jammed_move_dropped` off): it waits for the retry delay
    /// and is not given that destination again at the end of its update
    /// (S-0215 claim 22). Cleared by an assignment and by a path found.
    #[serde(default)]
    pub held_for: Option<Target>,
}

/// A unit giving way in a deadlock with no way round (our design, C7 part
/// 5, yield): it is sent to a free cell off the other side's way, waits
/// there and then resumes its order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Yield {
    /// The destination of the order it resumes.
    pub resume: Target,
    /// The units it gives way to.
    pub to: Vec<ObjectId>,
    /// The tick it began to give way.
    pub since: i32,
}

/// Search mode (S-0212 Terms).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// 0: a fresh path.
    Fresh,
    /// 1: a re-path after a moving blocker.
    Blocked,
    /// 2: a re-path after the blockage delay.
    Avoid,
}

/// The result of a path computation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Search {
    /// A path was stored.
    Found,
    /// The gate of claim 6 failed.
    GateFailed,
    /// The search failed.
    SearchFailed,
}

/// A search request handed to a pathfinder.
#[derive(Clone, Debug)]
pub struct Request {
    /// The moving unit.
    pub unit: ObjectId,
    /// Start cell.
    pub from: CellXY,
    /// Destination cell.
    pub to: CellXY,
    /// Search mode.
    pub mode: Mode,
    /// Cells carrying the congestion mark during this search (claim 19).
    pub congested: BTreeSet<CellXY>,
    /// Cells this search does not enter: the cells of stalled moving units,
    /// with `quirks.path_through_stalled_blockers` off (our design, C7 part
    /// 4, [`stalled_cells`]); empty otherwise. A search with such cells is
    /// also held to [`DETOUR_EXPANSIONS`].
    pub avoided: BTreeSet<CellXY>,
}

/// A pathfinder: finds the steps from one cell to another for a unit. The
/// simulation calls it through [`compute`]; implementations must be
/// deterministic.
pub trait Pathfinder {
    /// The steps of a path, or `None` when the search fails.
    fn find(&self, w: &World, req: &Request) -> Option<Vec<u8>>;
}

/// The cell search of S-0212, over the whole map (a path computation adds
/// the corridor, [`compute`]).
pub struct S0212;

/// Which pathfinder a game uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PathfinderChoice {
    /// S-0212.
    #[default]
    S0212,
}

/// The stored path length (S-0212 claim 20).
// spec: S-0212 Constants (stored path length 24 steps)
pub const STORED: usize = 24;

/// The direction term ε(d) of S-0212 table T4.
fn epsilon(d: usize) -> F64 {
    // spec: S-0212 table T4 (the single-precision values nearest these decimals)
    crate::consts::EPSILON[d % 8]
}

/// The base cost b(v) of S-0212 claim 8 and table T2, using precomputed
/// dense cell metadata for `blocker_chain`.
#[inline]
#[allow(clippy::too_many_arguments)]
fn base_cost_indexed(
    w: &World,
    req: &Request,
    v: Outcome,
    cell: CellXY,
    c_idx: usize,
    layer: Layer,
    train: bool,
    cell_info: &[CellInfo],
) -> i64 {
    if train {
        // spec: S-0212 claim 8 (a train: every outcome but blocked costs 1)
        return 1;
    }
    // spec: S-0212 table T2 (base step cost by entry outcome)
    match v {
        Outcome::Clear | Outcome::ClosedFriendlyGate => 1,
        Outcome::CloakedBlocker => 1000,
        Outcome::FriendlyObstacle => 60,
        Outcome::EnemyObstacle => 20,
        Outcome::StationaryFriendly => 8,
        Outcome::Blocked => 0,
        Outcome::MovingBlocker => match req.mode {
            // spec: S-0212 claim 8 (moving blocker: mode 2 1000, mode 1 4, mode 0 the blocker chain)
            Mode::Avoid => 1000,
            Mode::Blocked => 4,
            Mode::Fresh => blocker_chain_indexed(w, cell, c_idx, layer, cell_info),
        },
    }
}

/// Current speed for the heading cell and remaining stored steps.
#[inline]
fn has_speed(o: &Object) -> bool {
    // spec: S-0212 claims 8 and 19
    o.drive.as_ref().is_some_and(|d| d.track.is_some())
        || o.walk.as_ref().is_some_and(|s| s.target.is_some())
        // spec: S-0503 claim 14 (a hovering vehicle's current speed is not zero while ρ ≠ 0; Q-0691 answered)
        || o.hover.as_ref().is_some_and(|h| !h.rho.eq_num(F64::ZERO))
}

/// Where a unit is heading (S-0212 claim 8).
fn heading_cell(w: &World, id: ObjectId) -> Option<CellXY> {
    let o = w.obj(id)?;
    heading_from(w, o, has_speed(o))
}

#[inline]
fn heading_from(w: &World, o: &Object, moving: bool) -> Option<CellXY> {
    let here = o.pos.cell();
    if moving {
        // spec: S-0212 claim 8 (speed not zero: one step in the 8-direction of its body facing)
        let d = glasnost_num::geom::eight_direction(o.body.value(w.tick));
        let (dx, dy) = STEPS[usize::from(d)];
        Some(CellXY::new(here.x + dx, here.y + dy))
    } else {
        // spec: S-0212 claim 8 (zero speed: the cell of its first stored step; none when the path is empty)
        o.path.steps.first().map(|&d| {
            let (dx, dy) = STEPS[usize::from(d % 8)];
            CellXY::new(here.x + dx, here.y + dy)
        })
    }
}

/// The blocker chain of S-0212 claim 8 (mode 0 moving blocker cost), using
/// dense indices and `cell_info` with a single `w.obj` lookup per hop.
fn blocker_chain_indexed(
    w: &World,
    first: CellXY,
    first_idx: usize,
    first_layer: Layer,
    cell_info: &[CellInfo],
) -> i64 {
    let mut c_idx = Some(first_idx);
    let mut layer = first_layer;
    let _ = first;
    // spec: S-0212 claim 8 (a chain of at most 10 cells)
    for i in 1..=10 {
        let Some(ci) = c_idx else {
            return 1;
        };
        let li = usize::from(layer == Layer::Deck);
        let Some(&oid) = w.cells.lists[ci][li].first() else {
            // spec: S-0212 claim 8 (last cell holds no object: 1)
            return 1;
        };
        let Some(o) = w.obj(oid) else { return 1 };
        if !o.kind.is_mobile() {
            // spec: S-0212 claim 8 (its object is not a unit: 4)
            return 4;
        }
        match heading_from(w, o, has_speed(o)) {
            // spec: S-0212 claim 8 (a unit heading nowhere ends the chain as an empty cell: 1)
            None => return 1,
            Some(next) => {
                if i == 10 {
                    // spec: S-0212 claim 8 (i = 10 and still heading on: 4)
                    return 4;
                }
                let next_idx = w.cells.idx(next);
                // spec: S-0212 claim 8 (a further bridge cell is read on its deck when the unit heading into it is on a deck or stands at least 3 levels higher)
                layer = if let Some(ni) = next_idx
                    && (cell_info[ni].flags & FLAG_DECK) != 0
                {
                    let o_lv = w
                        .cells
                        .idx(o.pos.cell())
                        .map_or(0, |oi| i32::from(cell_info[oi].level));
                    let higher = o_lv - i32::from(cell_info[ni].level) >= 3;
                    if o.layer == Layer::Deck || higher {
                        Layer::Deck
                    } else {
                        Layer::Ground
                    }
                } else {
                    Layer::Ground
                };
                c_idx = next_idx;
            }
        }
    }
    1
}

/// A cell's height level (0 off the map).
fn level(w: &World, c: CellXY) -> i32 {
    w.cells.cell(c).map_or(0, |x| i32::from(x.level))
}

/// Whether a cell is a bridge cell: it carries a high bridge's deck
/// (S-0212 Terms; S-0211 claim 15).
fn is_bridge(w: &World, c: CellXY) -> bool {
    w.cells.idx(c).is_some_and(|i| w.cells.deck[i])
}

/// The height level of a search pair: the cell's, plus 4 on a deck (S-0212
/// Terms, *search layer*).
fn pair_level(w: &World, c: CellXY, l: Layer) -> i32 {
    // spec: S-0212 Terms (the deck layer sits 4 height levels above the cell's height level)
    level(w, c) + if l == Layer::Deck { 4 } else { 0 }
}

/// The search layer a step onto `c` from a pair at level `from_level` is
/// on (S-0212 claim 7).
fn candidate_layer(w: &World, from_level: i32, c: CellXY) -> Layer {
    // spec: S-0212 claim 7 (onto a bridge cell: its ground when within 1 level of the pair being expanded, its deck otherwise)
    if is_bridge(w, c) && (from_level - level(w, c)).abs() > 1 {
        Layer::Deck
    } else {
        Layer::Ground
    }
}

/// Whether the height rule of S-0212 claim 10 allows a step from the pair
/// at cell `f` (its deck when `deck`) to the neighbouring cell `t`. The
/// rule compares `t`'s height level with `f`'s, which for a deck pair is
/// the level of the ground under the deck; the layer of `t` entered is
/// claim 7's ([`candidate_layer`]).
pub(crate) fn height_ok(w: &World, f: CellXY, deck: bool, t: CellXY) -> bool {
    let (Some(cf), Some(ct)) = (w.cells.cell(f), w.cells.cell(t)) else {
        return false;
    };
    // spec: S-0212 claim 10 (Δ = level(T) − level(F), F's ground level even when the pair is its deck)
    let delta = i32::from(ct.level) - i32::from(cf.level);
    let deck = deck && is_bridge(w, f);
    let marked = w.cells.deck_entry_at(t);
    match delta {
        // spec: S-0212 claim 10 (Δ = 0: a ground pair; from a deck pair only onto a bridge cell with the deck-entry mark)
        0 => !deck || marked,
        1 | -1 => {
            let lower = if delta > 0 { cf } else { ct };
            // spec: S-0212 claim 10 (Δ = ±1: the lower of the two cells is a slope, from a ground pair and from a deck pair alike, no mark needed)
            let slope = lower.slope != 0;
            // spec: S-0212 Edge cases (`quirks.deck_side_step_ground_level` off: from a deck pair, Δ = ±1 onto a cell that is not a bridge cell is refused)
            let side_step =
                !deck || is_bridge(w, t) || w.rules().quirks.deck_side_step_ground_level;
            slope && side_step
        }
        // spec: S-0212 claim 10 (Δ = +4: off a deck onto ground at deck level; nothing is asked of T)
        4 => deck,
        // spec: S-0212 claim 10 (Δ = −4: onto a bridge cell with the deck-entry mark, from either layer of F)
        -4 => marked,
        // spec: S-0212 claim 10 (2, 3, 5 or more levels, either sign: never)
        _ => false,
    }
}

/// The entry outcome a unit gets for stepping from `from` into `to`, with
/// the height rule (S-0212 claim 10; S-0209 claims 4 and 5). `reference`
/// is the height level the step starts at (the unit's reference height
/// level for a unit's own step, the expanded pair's level in a search): it
/// gives the search layers of both cells (S-0212 claim 7) and the cell
/// layer the entry outcome reads (S-0209 Terms).
pub fn step_outcome(w: &World, id: ObjectId, from: CellXY, to: CellXY, reference: i32) -> Outcome {
    occupancy::Mover::of(w, id).map_or(Outcome::Blocked, |m| {
        step_outcome_of(w, &m, from, to, reference)
    })
}

/// [`step_outcome`] for a mover read once (a search reads it once for all
/// its steps).
pub fn step_outcome_of(
    w: &World,
    m: &occupancy::Mover<'_>,
    from: CellXY,
    to: CellXY,
    reference: i32,
) -> Outcome {
    // spec: S-0212 Terms (a pair 4 levels above its bridge cell is on the deck)
    let from_deck = is_bridge(w, from) && reference - level(w, from) >= 4;
    // spec: S-0212 claim 7 (the height rule of claim 10 is part of the entry outcome)
    if !height_ok(w, from, from_deck, to) {
        return Outcome::Blocked;
    }
    // spec: S-0211 Terms (a unit inside the usable area may not step outside it)
    if w.cells.usable(from) && !w.cells.usable(to) {
        return Outcome::Blocked;
    }
    match m.o.kind {
        Kind::Infantry => occupancy::infantry_outcome_of(w, m, to, reference),
        // spec: S-0209 claim 14 (an aircraft gets clear everywhere in skirmish games)
        Kind::Aircraft => Outcome::Clear,
        _ => occupancy::vehicle_outcome_of(w, m, to, reference),
    }
}

/// Fast-path [`step_outcome_of`] when dense indices `from_idx`, `to_idx`,
/// cached cell levels, flags, and `quick_ground` summaries are resolved in the
/// cell search.
#[inline]
#[allow(clippy::too_many_arguments)]
fn step_outcome_indexed(
    w: &World,
    m: &occupancy::Mover<'_>,
    from_flags: u8,
    from_level: i8,
    to: CellXY,
    to_idx: usize,
    to_flags: u8,
    to_level: i8,
    to_quick: u8,
    reference: i32,
) -> Outcome {
    // spec: S-0212 Terms (a pair 4 levels above its bridge cell is on the deck)
    let from_deck = (from_flags & FLAG_DECK) != 0 && reference - i32::from(from_level) >= 4;
    // spec: S-0212 claim 10 (height rule, using precomputed dense level & slope flags)
    let delta = i32::from(to_level) - i32::from(from_level);
    let ok = match delta {
        0 => !from_deck || (to_flags & FLAG_DECK_ENTRY) != 0,
        1 | -1 => {
            let lower_slope = if delta > 0 {
                (from_flags & FLAG_SLOPE) != 0
            } else {
                (to_flags & FLAG_SLOPE) != 0
            };
            lower_slope
                && (!from_deck
                    || (to_flags & FLAG_DECK) != 0
                    || w.rules().quirks.deck_side_step_ground_level)
        }
        // spec: S-0212 claim 10 (Δ = +4 off deck, Δ = −4 onto marked bridge)
        4 => from_deck,
        -4 => (to_flags & FLAG_DECK_ENTRY) != 0,
        _ => false,
    };
    if !ok {
        return Outcome::Blocked;
    }
    // spec: S-0211 Terms (a unit inside the usable area may not step outside it)
    if (from_flags & FLAG_USABLE) != 0 && (to_flags & FLAG_USABLE) == 0 {
        return Outcome::Blocked;
    }
    // Fast path for empty, non-deck, non-wall/non-crate ground cells (the vast
    // majority of A* expansions): avoids touching `lists` (3 MB), `occ` (5.7 MB),
    // and `grid.cells` (1 MB).
    // nocite: low 4 bits of quick_ground are 0 iff ground cell is empty/non-deck/non-wall/land<16
    if (to_quick & 0x0F) == 0 && m.entry.fast_ground_ok {
        // nocite: land index packed in high 4 bits of quick_ground
        return m.fast_ground_outcome(to_quick >> 4);
    }
    // Even for occupied ground cells, if neither QUICK_SPECIAL nor QUICK_DECK
    // is set, the outcome functions can skip `layers_for_idx`, `grid.cells` (1 MB),
    // overlay checks, and `enterable_by_class_cell`.
    // nocite: QUICK_SPECIAL | QUICK_DECK mask check; land packed in high 4 bits
    let plain_ground_land =
        ((to_quick & (QUICK_SPECIAL | QUICK_DECK)) == 0).then_some(to_quick >> 4);
    match m.o.kind {
        Kind::Infantry => {
            occupancy::infantry_outcome_at(w, m, to, to_idx, reference, plain_ground_land)
        }
        // spec: S-0209 claim 14 (an aircraft gets clear everywhere in skirmish games)
        Kind::Aircraft => Outcome::Clear,
        _ => occupancy::vehicle_outcome_at(w, m, to, to_idx, reference, plain_ground_land),
    }
}

/// Static cache of step costs `trunc₂₄(b + ε(d))` for `b` in `1..=16` and
/// `d` in `0..8`, indexed by `Rounding` mode so `counted_search` never
/// recomputes 128 soft-float operations per search call.
// nocite: small-b cache table covering 8 directions and b in 1..=16
fn small_costs_table(mode: Rounding) -> &'static [[F32; 8]; 16] {
    use std::sync::OnceLock;
    // nocite: one table per Rounding variant (TowardZero, Nearest)
    static TABLES: [OnceLock<[[F32; 8]; 16]>; 2] = [OnceLock::new(), OnceLock::new()];
    let idx = match mode {
        Rounding::TowardZero => 0,
        Rounding::Nearest => 1,
    };
    TABLES[idx].get_or_init(|| {
        // spec: S-0212 F1 (c = trunc₂₄(b × τ + ε(d)))
        // nocite: small-b cache table covering common base_cost * tau values (1..=16)
        std::array::from_fn(|bi| {
            let b = (bi + 1) as i64;
            std::array::from_fn(|d| t24(F64::from_i64(b, mode).add(epsilon(d), mode), mode))
        })
    })
}

/// Compact 8-byte search node payload (`g`, `pred`), separated from the 2-byte
/// `seen` stamp array so neighbor seen-checks pack 32 cells per cache line.
#[derive(Clone, Copy, Debug, Default)]
struct NodeData {
    g: F32,
    /// `(pred_pair << 3) | pred_dir`.
    pred: u32,
}

/// Compact 8-byte per-cell search summary combining flags, height level,
/// empty-ground fast-path metadata, and level-0 sector index in a single
/// 64-bit load (avoids separate 256 KB `of_cell` cache misses during A*).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CellInfo {
    flags: u8,
    level: i8,
    quick: u8,
    _pad: u8,
    sec0: u32,
}

/// Compact 1-bit-per-sector membership set for the level-0 corridor (~1 KB in
/// L1 cache instead of 32 KB `u32` stamps), cleared in O(chain.len()).
#[derive(Debug, Default)]
struct SectorBits {
    bits: Vec<u64>,
    set_words: Vec<u32>,
}

impl SectorBits {
    fn set_chain(&mut self, len: usize, chain: &[u32]) {
        for &w in &self.set_words {
            self.bits[w as usize] = 0;
        }
        self.set_words.clear();
        // nocite: 64-bit word count for `len` bits
        let words = (len + 63) >> 6;
        if self.bits.len() < words {
            self.bits.resize(words, 0);
        }
        for &s in chain {
            let si = s as usize;
            if si < len {
                // nocite: 64-bit word index and bit position
                let wi = si >> 6;
                // nocite: 64-bit bit position mask (`si & 63`)
                let mask = 1u64 << (si & 63);
                if self.bits[wi] == 0 {
                    self.set_words.push(wi as u32);
                }
                self.bits[wi] |= mask;
            }
        }
    }

    #[inline]
    fn contains(&self, sector: u32) -> bool {
        let si = sector as usize;
        // nocite: 64-bit word index and bit position
        let wi = si >> 6;
        // nocite: 64-bit bit position mask (`si & 63`)
        wi < self.bits.len() && ((self.bits[wi] >> (si & 63)) & 1) != 0
    }
}

/// SoA 4-ary min-heap on packed `key = (f << 32) | seq`: stores 4 child keys
/// in 32 contiguous bytes (half a cache line) and avoids touching `hs` when
/// `quirks.path_no_reopen` is enabled.
#[derive(Debug, Default)]
struct MinHeap4 {
    keys: Vec<u64>,
    pairs: Vec<u32>,
    hs: Vec<F32>,
}

impl MinHeap4 {
    #[inline]
    fn clear(&mut self) {
        self.keys.clear();
        self.pairs.clear();
        self.hs.clear();
    }

    #[inline]
    fn push_fast(&mut self, f: u32, seq: u32, pair: usize) {
        // nocite: bit-packing (f, seq) into a single u64 min-heap key
        let key = (u64::from(f) << 32) | u64::from(seq);
        let pair = pair as u32;
        let mut i = self.keys.len();
        self.keys.push(key);
        self.pairs.push(pair);
        while i > 0 {
            // nocite: 4-ary heap parent index `(i - 1) >> 2`
            let p = (i - 1) >> 2;
            let pk = self.keys[p];
            if pk <= key {
                break;
            }
            self.keys[i] = pk;
            self.pairs[i] = self.pairs[p];
            i = p;
        }
        self.keys[i] = key;
        self.pairs[i] = pair;
    }

    #[inline]
    fn pop_fast(&mut self) -> Option<u32> {
        let last_key = self.keys.pop()?;
        let last_pair = self.pairs.pop()?;
        if self.keys.is_empty() {
            return Some(last_pair);
        }
        let top_pair = self.pairs[0];
        let n = self.keys.len();
        let mut i: usize = 0;
        loop {
            // nocite: 4-ary heap first child `(i << 2) + 1`
            let c0 = (i << 2) + 1;
            if c0 >= n {
                break;
            }
            let end = (c0 + 4).min(n); // nocite: 4-ary branching factor
            let mut best = c0;
            let mut best_key = self.keys[c0];
            let mut j = c0 + 1;
            while j < end {
                let k = self.keys[j];
                if k < best_key {
                    best_key = k;
                    best = j;
                }
                j += 1;
            }
            if last_key <= best_key {
                break;
            }
            self.keys[i] = best_key;
            self.pairs[i] = self.pairs[best];
            i = best;
        }
        self.keys[i] = last_key;
        self.pairs[i] = last_pair;
        Some(top_pair)
    }

    #[inline]
    fn push_with_h(&mut self, f: u32, seq: u32, pair: usize, h: F32) {
        // nocite: bit-packing (f, seq) into a single u64 min-heap key
        let key = (u64::from(f) << 32) | u64::from(seq);
        let pair = pair as u32;
        let mut i = self.keys.len();
        self.keys.push(key);
        self.pairs.push(pair);
        self.hs.push(h);
        while i > 0 {
            // nocite: 4-ary heap parent index `(i - 1) >> 2`
            let p = (i - 1) >> 2;
            let pk = self.keys[p];
            if pk <= key {
                break;
            }
            self.keys[i] = pk;
            self.pairs[i] = self.pairs[p];
            self.hs[i] = self.hs[p];
            i = p;
        }
        self.keys[i] = key;
        self.pairs[i] = pair;
        self.hs[i] = h;
    }

    #[inline]
    fn pop_with_h(&mut self) -> Option<(u32, u32, F32)> {
        let last_key = self.keys.pop()?;
        let last_pair = self.pairs.pop()?;
        let last_h = self.hs.pop()?;
        if self.keys.is_empty() {
            // nocite: unpacking f from high 32 bits of key
            return Some(((last_key >> 32) as u32, last_pair, last_h));
        }
        let top_key = self.keys[0];
        let top_pair = self.pairs[0];
        let top_h = self.hs[0];
        let n = self.keys.len();
        let mut i: usize = 0;
        loop {
            // nocite: 4-ary heap first child `(i << 2) + 1`
            let c0 = (i << 2) + 1;
            if c0 >= n {
                break;
            }
            let end = (c0 + 4).min(n); // nocite: 4-ary branching factor
            let mut best = c0;
            let mut best_key = self.keys[c0];
            let mut j = c0 + 1;
            while j < end {
                let k = self.keys[j];
                if k < best_key {
                    best_key = k;
                    best = j;
                }
                j += 1;
            }
            if last_key <= best_key {
                break;
            }
            self.keys[i] = best_key;
            self.pairs[i] = self.pairs[best];
            self.hs[i] = self.hs[best];
            i = best;
        }
        self.keys[i] = last_key;
        self.pairs[i] = last_pair;
        self.hs[i] = last_h;
        // nocite: unpacking f from high 32 bits of key
        Some(((top_key >> 32) as u32, top_pair, top_h))
    }
}

/// Reusable working memory of the cell search, indexed by search pair
/// (`c_idx` for ground, `n_cells + c_idx` for deck so ground cells sit
/// contiguously for cache locality).
/// Not game state: a search starts from a fresh stamp, so nothing carries
/// over from one search to the next.
///
/// Also maintains the incremental corridor-exemption & cell-flag cache
/// across searches, and on corridor retries caches step entry outcomes per
/// search pair and direction in nibble-packed `u32` words (our tooling for
/// speed, M8 C4 part 5). Nothing here is saved or hashed.
#[derive(Debug, Default)]
pub struct SearchScratch {
    stamp: u16,
    /// 2-byte per-pair seen stamp (128 KB for 65,536 ground cells = 32 cells/cache line).
    seen: Vec<u16>,
    /// 2-byte per-pair closed stamp (only touched when `!quirks.path_no_reopen`).
    closed: Vec<u16>,
    /// Compact 8-byte per-pair `(g, pred)` payload, only touched for recorded/expanded pairs.
    nodes: Vec<NodeData>,
    /// Reusable 4-ary priority queue for cell search.
    heap: MinHeap4,
    /// Membership of the level-0 corridor in this search (1-bit L1 bitset).
    corridor_on: SectorBits,
    /// Reusable coarse-search working memory ([`corridor::coarse_why`]),
    /// heap-boxed so `World` stays compact on debug test stacks.
    pub(crate) coarse: Box<corridor::CoarseScratch>,
    /// The current path computation's stamp; 0 before the first.
    computation: u32,
    /// Whether outcome caching is active (enabled lazily on retry #2+).
    open: bool,
    /// Persistent incremental cache of cell legality, usability, deck/slope/level,
    /// empty-ground fast-path summary, and [`corridor::exempt`] across searches.
    exempt_cache: Box<ExemptCache>,
    /// Per-pair `(computation_stamp, packed_outcomes)` where nibble `d` (bits
    /// `4*d..4*d+4`) holds `0` for uncached or `1..=8` for `Outcome`.
    outcomes: Vec<(u32, u32)>,
}

/// Packed bit flags in [`ExemptCache::cell_flags`].
// nocite: bitmask constants for derived per-cell search flags
const FLAG_LEGAL: u8 = 1;
// nocite: bitmask constants for derived per-cell search flags
const FLAG_USABLE: u8 = 2;
// nocite: bitmask constants for derived per-cell search flags
const FLAG_EXEMPT: u8 = 4;
// nocite: bitmask constants for derived per-cell search flags
const FLAG_DECK: u8 = 8;
// nocite: bitmask constants for derived per-cell search flags
const FLAG_SLOPE: u8 = 16;
// nocite: bitmask constants for derived per-cell search flags
const FLAG_DECK_ENTRY: u8 = 32;

/// Packed bit flags in [`ExemptCache::quick_ground`] (low 4 bits = slow-path
/// reasons; high 4 bits = `cell.land`).
// nocite: bitmask constants for derived per-cell ground fast-path summary
const QUICK_LIST: u8 = 1;
// nocite: bitmask constants for derived per-cell ground fast-path summary
const QUICK_OCC: u8 = 2;
// nocite: bitmask constants for derived per-cell ground fast-path summary
const QUICK_SPECIAL: u8 = 4;
// nocite: bitmask constants for derived per-cell ground fast-path summary
const QUICK_DECK: u8 = 8;

/// Incremental per-cell cache of legality, usability, deck/slope/level,
/// empty-ground fast-path summary, and [`corridor::exempt`] sources. Never
/// saved or hashed.
#[derive(Debug)]
struct ExemptCache {
    len: usize,
    threat_gen: u64,
    grid_cursor: u64,
    regions_rev: u64,
    /// 256-bit mask of overlay indices with `wall == true`.
    wall_mask: [u64; 4], // nocite: 256-bit bitset for u8 overlay indices (4 * 64)
    /// 256-bit mask of overlay indices with `wall == true || crate_ == true`.
    special_ov_mask: [u64; 4], // nocite: 256-bit bitset for u8 overlay indices (4 * 64)
    has_wall_types: bool,
    /// Whether dense cell `i` holds any listed Vehicle, Infantry or Terrain.
    obj_has: Vec<u8>,
    /// Count (0..=8) of neighbours of cell `i` with `obj_has == 1`.
    obj_around: Vec<u8>,
    /// Whether dense cell `i` lies in any building exemption rect.
    rect: Vec<u8>,
    /// Count of neighbours of cell `i` present in `ThreatWorld::aircraft`.
    air_around: Vec<u8>,
    /// Whether dense cell `i` currently holds a wall overlay.
    wall_has: Vec<u8>,
    /// Count (0..=8) of neighbours of cell `i` with `wall_has == 1`.
    wall_around: Vec<u8>,
    /// Packed 4-byte `(flags, level, quick_ground)` per dense cell index.
    cell_info: Vec<CellInfo>,
    /// Reusable buffer for draining `CellGrid` dirty cell indices.
    grid_dirty: Vec<u32>,
}

impl Default for ExemptCache {
    fn default() -> Self {
        Self {
            len: 0,
            threat_gen: u64::MAX,
            grid_cursor: 0,
            regions_rev: u64::MAX,
            wall_mask: [0; 4], // nocite: 256-bit bitset for u8 overlay indices
            special_ov_mask: [0; 4], // nocite: 256-bit bitset for u8 overlay indices
            has_wall_types: false,
            obj_has: Vec::new(),
            obj_around: Vec::new(),
            rect: Vec::new(),
            air_around: Vec::new(),
            wall_has: Vec::new(),
            wall_around: Vec::new(),
            cell_info: Vec::new(),
            grid_dirty: Vec::new(),
        }
    }
}

impl ExemptCache {
    #[inline]
    fn is_wall_overlay(&self, ov: u8) -> bool {
        if !self.has_wall_types || ov == glasnost_map::NO_OVERLAY {
            return false;
        }
        let b = usize::from(ov);
        // nocite: 64-bit word index and bit shift into wall_mask
        (self.wall_mask[b >> 6] >> (b & 63)) & 1 != 0
    }

    #[inline]
    fn is_special_overlay(&self, ov: u8) -> bool {
        if ov == glasnost_map::NO_OVERLAY {
            return false;
        }
        let b = usize::from(ov);
        // nocite: 64-bit word index and bit shift into special_ov_mask
        (self.special_ov_mask[b >> 6] >> (b & 63)) & 1 != 0
    }

    #[inline]
    fn compute_quick_cell(&self, w: &World, cell: &glasnost_map::Cell, i: usize) -> u8 {
        let mut q = 0u8;
        if !w.cells.lists[i][0].is_empty() {
            q |= QUICK_LIST;
        }
        let occ = &w.cells.occ[i][0];
        if !occ.empty() || occ.house.is_some() {
            q |= QUICK_OCC;
        }
        // nocite: land index packed in high 4 bits (0..16); land >= 16 takes slow path
        if cell.land >= 16 || self.is_special_overlay(cell.overlay) {
            q |= QUICK_SPECIAL;
        } else {
            q |= cell.land << 4;
        }
        if w.cells.deck[i] {
            q |= QUICK_DECK;
        }
        q
    }

    #[inline]
    fn refresh_cell_dyn(&mut self, w: &World, i: usize) {
        let info = &mut self.cell_info[i];
        let mut fl = info.flags & !(FLAG_DECK | FLAG_DECK_ENTRY);
        if w.cells.deck[i] {
            fl |= FLAG_DECK;
            if w.cells.deck_entry[i] {
                fl |= FLAG_DECK_ENTRY;
            }
        }
        info.flags = fl;
        let mut q = info.quick & !(QUICK_LIST | QUICK_OCC | QUICK_DECK);
        if !w.cells.lists[i][0].is_empty() {
            q |= QUICK_LIST;
        }
        let occ = &w.cells.occ[i][0];
        if !occ.empty() || occ.house.is_some() {
            q |= QUICK_OCC;
        }
        if w.cells.deck[i] {
            q |= QUICK_DECK;
        }
        info.quick = q;
    }

    #[inline]
    fn cell_has_exempt_obj(w: &World, i: usize) -> u8 {
        let lists = &w.cells.lists[i];
        for list in lists {
            for &id in list {
                if w.obj(id).is_some_and(|x| {
                    matches!(x.kind, Kind::Vehicle | Kind::Infantry | Kind::Terrain)
                }) {
                    return 1;
                }
            }
        }
        0
    }

    #[inline]
    fn refresh_exempt_bit(&mut self, i: usize) {
        if (self.rect[i] | self.obj_around[i] | self.air_around[i] | self.wall_around[i]) != 0 {
            self.cell_info[i].flags |= FLAG_EXEMPT;
        } else {
            self.cell_info[i].flags &= !FLAG_EXEMPT;
        }
    }

    #[inline]
    fn adjust_obj_neighbors(&mut self, grid: &glasnost_map::CellGrid, idx: usize, delta: i8) {
        let side = grid.side();
        let x = (idx % side) as i32;
        let y = (idx / side) as i32;
        for &(dx, dy) in &STEPS {
            if let Some(ni) = grid.index(CellXY::new(x + dx, y + dy)) {
                if delta > 0 {
                    self.obj_around[ni] = self.obj_around[ni].saturating_add(1);
                    self.cell_info[ni].flags |= FLAG_EXEMPT;
                } else {
                    self.obj_around[ni] = self.obj_around[ni].saturating_sub(1);
                    if self.obj_around[ni] == 0 {
                        self.refresh_exempt_bit(ni);
                    }
                }
            }
        }
    }

    #[inline]
    fn adjust_wall_neighbors(&mut self, grid: &glasnost_map::CellGrid, idx: usize, delta: i8) {
        let side = grid.side();
        let x = (idx % side) as i32;
        let y = (idx / side) as i32;
        for &(dx, dy) in &STEPS {
            if let Some(ni) = grid.index(CellXY::new(x + dx, y + dy)) {
                if delta > 0 {
                    self.wall_around[ni] = self.wall_around[ni].saturating_add(1);
                    self.cell_info[ni].flags |= FLAG_EXEMPT;
                } else {
                    self.wall_around[ni] = self.wall_around[ni].saturating_sub(1);
                    if self.wall_around[ni] == 0 {
                        self.refresh_exempt_bit(ni);
                    }
                }
            }
        }
    }

    fn sync(&mut self, w: &World) {
        let n = w.cells.grid.len();
        let mut dirty = w.cells.list_dirty.borrow_mut();
        let mut refresh_all_exempt = false;
        let mut rebuild_grid = false;
        if self.len != n || dirty.reset {
            self.len = n;
            self.threat_gen = u64::MAX;
            self.grid_cursor = 0;
            // (the sectors kept in `cell_info` go with it below)
            self.regions_rev = u64::MAX;
            self.wall_mask = [0; 4]; // nocite: 256-bit bitset for u8 overlay indices
            self.special_ov_mask = [0; 4]; // nocite: 256-bit bitset for u8 overlay indices
            self.has_wall_types = false;
            for (idx, ov) in w.rules().overlays.iter().enumerate() {
                // nocite: u8 overlay indices 0..256 packed into 4 x u64
                if idx < 256 {
                    if ov.wall {
                        self.wall_mask[idx >> 6] |= 1u64 << (idx & 63); // nocite: 64-bit word index and bit shift
                        self.special_ov_mask[idx >> 6] |= 1u64 << (idx & 63);
                        self.has_wall_types = true;
                    } else if ov.crate_ {
                        self.special_ov_mask[idx >> 6] |= 1u64 << (idx & 63); // nocite: 64-bit word index and bit shift
                    }
                }
            }
            self.obj_has.clear();
            self.obj_has.resize(n, 0);
            self.obj_around.clear();
            self.obj_around.resize(n, 0);
            self.rect.clear();
            self.rect.resize(n, 0);
            self.air_around.clear();
            self.air_around.resize(n, 0);
            self.wall_has.clear();
            self.wall_has.resize(n, 0);
            self.wall_around.clear();
            self.wall_around.resize(n, 0);
            self.cell_info.clear();
            self.cell_info.resize(n, CellInfo::default());
            for i in 0..n {
                if !w.cells.lists[i][0].is_empty() || !w.cells.lists[i][1].is_empty() {
                    let has = Self::cell_has_exempt_obj(w, i);
                    if has != 0 {
                        self.obj_has[i] = 1;
                        self.adjust_obj_neighbors(&w.cells.grid, i, 1);
                    }
                }
            }
            dirty.init(n);
            refresh_all_exempt = true;
            rebuild_grid = true;
        } else if !dirty.cells.is_empty() {
            let cells = std::mem::take(&mut dirty.cells);
            for idx_u32 in cells {
                let i = idx_u32 as usize;
                dirty.marks[i] = 0;
                self.refresh_cell_dyn(w, i);
                let now = Self::cell_has_exempt_obj(w, i);
                let prev = self.obj_has[i];
                if now != prev {
                    self.obj_has[i] = now;
                    self.adjust_obj_neighbors(&w.cells.grid, i, if now != 0 { 1 } else { -1 });
                }
            }
        }
        drop(dirty);

        if self.threat_gen != w.threat.exempt_gen.0 {
            self.threat_gen = w.threat.exempt_gen.0;
            self.rect.fill(0);
            for &c in w.threat.rects.keys() {
                if let Some(i) = w.cells.idx(c) {
                    self.rect[i] = 1;
                }
            }
            self.air_around.fill(0);
            for &ac in w.threat.aircraft.keys() {
                for &(dx, dy) in &STEPS {
                    if let Some(ni) = w.cells.idx(CellXY::new(ac.x + dx, ac.y + dy)) {
                        self.air_around[ni] = self.air_around[ni].saturating_add(1);
                    }
                }
            }
            refresh_all_exempt = true;
        }

        self.grid_dirty.clear();
        let grid_all = w
            .cells
            .grid
            .dirty_since(&mut self.grid_cursor, &mut self.grid_dirty)
            || rebuild_grid;
        if grid_all {
            let grid = &w.cells.grid;
            let fp = grid.footprint();
            let side = grid.side();
            let cells = grid.cells();
            self.wall_has.fill(0);
            self.wall_around.fill(0);
            for (i, cell) in cells.iter().enumerate() {
                let c = CellXY::new((i % side) as i32, (i / side) as i32);
                if fp.is_legal(c) {
                    let mut fl = FLAG_LEGAL;
                    if fp.is_usable(c, i32::from(cell.level), cell.slope != 0) {
                        fl |= FLAG_USABLE;
                    }
                    if cell.slope != 0 {
                        fl |= FLAG_SLOPE;
                    }
                    if w.cells.deck[i] {
                        fl |= FLAG_DECK;
                        if w.cells.deck_entry[i] {
                            fl |= FLAG_DECK_ENTRY;
                        }
                    }
                    let quick = self.compute_quick_cell(w, cell, i);
                    let exempt = self.cell_info[i].flags & FLAG_EXEMPT;
                    self.cell_info[i] = CellInfo {
                        flags: exempt | fl,
                        level: cell.level,
                        quick,
                        _pad: 0,
                        sec0: self.cell_info[i].sec0,
                    };
                    if self.is_wall_overlay(cell.overlay) {
                        self.wall_has[i] = 1;
                        self.adjust_wall_neighbors(grid, i, 1);
                    }
                } else {
                    self.cell_info[i] = CellInfo {
                        flags: 0,
                        level: cell.level,
                        quick: QUICK_SPECIAL,
                        _pad: 0,
                        sec0: self.cell_info[i].sec0,
                    };
                }
            }
            refresh_all_exempt = true;
        } else if !self.grid_dirty.is_empty() {
            let grid = &w.cells.grid;
            let fp = grid.footprint();
            let side = grid.side();
            let cells = grid.cells();
            let dirty_cells = std::mem::take(&mut self.grid_dirty);
            for idx_u32 in dirty_cells {
                let i = idx_u32 as usize;
                let cell = &cells[i];
                let c = CellXY::new((i % side) as i32, (i / side) as i32);
                let mut fl = self.cell_info[i].flags & !(FLAG_USABLE | FLAG_SLOPE);
                if fp.is_usable(c, i32::from(cell.level), cell.slope != 0) {
                    fl |= FLAG_USABLE;
                }
                if cell.slope != 0 {
                    fl |= FLAG_SLOPE;
                }
                let quick = self.compute_quick_cell(w, cell, i);
                self.cell_info[i] = CellInfo {
                    flags: fl,
                    level: cell.level,
                    quick,
                    _pad: 0,
                    sec0: self.cell_info[i].sec0,
                };
                if self.has_wall_types {
                    let now = u8::from(self.is_wall_overlay(cell.overlay));
                    let prev = self.wall_has[i];
                    if now != prev {
                        self.wall_has[i] = now;
                        self.adjust_wall_neighbors(grid, i, if now != 0 { 1 } else { -1 });
                    }
                }
            }
        }

        if refresh_all_exempt {
            for i in 0..n {
                self.refresh_exempt_bit(i);
            }
        }
    }
}

/// A copy of the world starts with empty working memory: nothing in it is
/// read before a search or computation starts it afresh.
impl Clone for SearchScratch {
    fn clone(&self) -> Self {
        Self::default()
    }
}

#[inline]
fn encode_outcome(v: Outcome) -> u32 {
    // nocite: nibble encoding 1..=8 (0 reserved for uncached)
    match v {
        Outcome::Clear => 1,
        Outcome::CloakedBlocker => 2,
        Outcome::MovingBlocker => 3,
        Outcome::ClosedFriendlyGate => 4,
        Outcome::FriendlyObstacle => 5,
        Outcome::EnemyObstacle => 6,
        Outcome::StationaryFriendly => 7,
        Outcome::Blocked => 8,
    }
}

#[inline]
fn decode_outcome(nibble: u32) -> Outcome {
    // nocite: decoding nibble 1..=8 back to Outcome
    match nibble {
        1 => Outcome::Clear,
        2 => Outcome::CloakedBlocker,
        3 => Outcome::MovingBlocker,
        4 => Outcome::ClosedFriendlyGate,
        5 => Outcome::FriendlyObstacle,
        6 => Outcome::EnemyObstacle,
        7 => Outcome::StationaryFriendly,
        _ => Outcome::Blocked,
    }
}

impl SearchScratch {
    fn begin(&mut self, len: usize, need_closed: bool) {
        if self.seen.len() != len || self.stamp == u16::MAX {
            self.stamp = 0;
            self.seen.clear();
            self.seen.resize(len, 0);
            self.nodes.resize(len, NodeData::default());
            if !self.closed.is_empty() {
                self.closed.fill(0);
            }
        }
        if need_closed && self.closed.len() != len {
            self.closed.clear();
            self.closed.resize(len, 0);
        }
        self.stamp += 1;
    }

    /// Starts outcome caching for retries within a path computation.
    fn begin_computation(&mut self, cells: usize) {
        // spec: S-0212 Terms (two search layers per cell: ground and deck)
        let pairs = 2 * cells;
        if self.outcomes.len() != pairs || self.computation == u32::MAX {
            self.computation = 0;
            self.outcomes = vec![(0, 0); pairs];
        }
        self.computation += 1;
        self.open = true;
    }

    /// Ends the current path computation: until the next begins, every
    /// question is asked afresh and nothing is kept.
    fn end_computation(&mut self) {
        self.open = false;
    }
}

#[inline]
fn cached_outcome(
    open: bool,
    computation: u32,
    outcomes: &mut [(u32, u32)],
    pair: usize,
    d: usize,
    ask: impl FnOnce() -> Outcome,
) -> Outcome {
    if !open {
        return ask();
    }
    let Some(slot) = outcomes.get_mut(pair) else {
        return ask();
    };
    if slot.0 != computation {
        *slot = (computation, 0);
    }
    // nocite: 4-bit nibble shift for direction d in 0..8
    let shift = (d as u32) << 2;
    // nocite: 4-bit nibble mask
    let nib = (slot.1 >> shift) & 0xF;
    if nib != 0 {
        return decode_outcome(nib);
    }
    let v = ask();
    slot.1 |= encode_outcome(v) << shift;
    v
}

/// An entry of the search's pending set: ordered by f, then by recording.
/// Packed into 16 bytes with a single `u64` ordering key.
/// trunc24 of a double (S-0212 F1: storing in single precision).
#[inline]
fn t24(x: F64, mode: Rounding) -> F32 {
    x.to_f32(mode)
}

impl Pathfinder for S0212 {
    fn find(&self, w: &World, req: &Request) -> Option<Vec<u8>> {
        let mut progress = req.from;
        search(w, req, None, &mut progress)
    }
}

/// An owned membership table for a level-0 corridor (S-0212 claim 13).
///
/// Kept for callers of the public constructor and fields. The simulation's
/// searches instead borrow a corridor and reuse [`SearchScratch`] for its
/// membership table.
pub struct CorridorFilter<'a> {
    /// The level-0 sectors.
    pub level0: &'a corridor::SectorLevel,
    /// The level-0 corridor, from the start's sector to the destination's.
    pub chain: &'a [u32],
    /// Whether each level-0 sector is on the corridor.
    pub on: Vec<bool>,
}

impl<'a> CorridorFilter<'a> {
    /// The filter of a level-0 corridor.
    pub fn new(level0: &'a corridor::SectorLevel, chain: &'a [u32]) -> Self {
        let mut on = vec![false; level0.category.len()];
        for &s in chain {
            if let Some(x) = on.get_mut(s as usize) {
                *x = true;
            }
        }
        Self { level0, chain, on }
    }
}

/// A level-0 corridor reference backed by [`SearchScratch::corridor_on`].
struct CorridorView<'a> {
    level0: &'a corridor::SectorLevel,
    chain: &'a [u32],
}

/// The cell search of S-0212 claims 7 to 12 and 15, inside a corridor when
/// `corr` is given (claim 13). `progress` receives the search's progress
/// cell (claim 13). With the movement trace on, its size is noted.
fn search(
    w: &World,
    req: &Request,
    corr: Option<&CorridorView<'_>>,
    progress: &mut CellXY,
) -> Option<Vec<u8>> {
    let mut size = SearchSize::default();
    let found = counted_search(w, req, corr, progress, &mut size);
    crate::trace::cell_search(w, || crate::trace::CellSearch {
        corridor: corr.is_some(),
        expansions: size.expansions,
        recorded: size.recorded,
        found: found.as_ref().map(|p| p.len() as u32),
        cost_bits: found.as_ref().and(size.cost_bits),
    });
    found
}

/// The size of a cell search, for the movement trace.
#[derive(Default)]
struct SearchSize {
    expansions: u32,
    recorded: u32,
    cost_bits: Option<u32>,
}

/// [`search`], counting its size into `size`.
fn counted_search(
    w: &World,
    req: &Request,
    corr: Option<&CorridorView<'_>>,
    progress: &mut CellXY,
    size: &mut SearchSize,
) -> Option<Vec<u8>> {
    {
        let r = w.rules();
        let q = r.quirks;
        let mode = r.mode;
        let o = w.obj(req.unit)?;
        let u = r.unit(o.kind, o.type_index)?;
        // The mover, read once for every step outcome of the search.
        let mover = occupancy::Mover::of(w, req.unit)?;
        let train = u.train;
        let passive = u.passive && o.kind == Kind::Vehicle;
        let from = req.from;
        let to = req.to;
        let check_exit = crate::drive::clearance::check_exits(w, req.unit, from, req.mode);
        let (from_layer, start_level) = start_pair(w, req.unit, from);
        // spec: S-0212 claim 7 (the destination pair: a bridge cell's deck for every unit that is not an aircraft, else the ground)
        let to_layer = if is_bridge(w, to) && o.kind != Kind::Aircraft {
            Layer::Deck
        } else {
            Layer::Ground
        };
        // spec: S-0212 claim 12 (a found path must contain at least one step: no path when the destination cell is the unit's own cell on the same search layer)
        if from == to && from_layer == to_layer {
            return None;
        }
        let est = |c: CellXY| -> F32 {
            let dx = i64::from(c.x - to.x);
            let dy = i64::from(c.y - to.y);
            // spec: S-0212 F2 (h = r((x − xₜ)² + (y − yₜ)²) in cells, the table root whatever the switch; the search layer does not enter h)
            table_root((dx * dx + dy * dy) as u64, mode)
        };
        let n_cells = w.cells.grid.len();
        let no_reopen = q.path_no_reopen;
        let mut sc_guard = w.scratch.borrow_mut();
        let sc = &mut *sc_guard;
        // spec: S-0212 Terms (a bridge cell is two places for the search: its ground and its deck)
        sc.begin(2 * n_cells, !no_reopen);
        sc.exempt_cache.sync(w);
        if let Some(cf) = corr {
            sc.corridor_on.set_chain(cf.level0.category.len(), cf.chain);
            if sc.exempt_cache.regions_rev != w.regions.rev
                && w.regions
                    .sectors
                    .levels
                    .first()
                    .is_some_and(|lv0| std::ptr::eq(lv0, cf.level0))
            {
                sc.exempt_cache.regions_rev = w.regions.rev;
                let of_cell = &cf.level0.of_cell;
                for (i, info) in sc.exempt_cache.cell_info.iter_mut().enumerate() {
                    info.sec0 = of_cell.get(i).copied().unwrap_or(corridor::NONE);
                }
            }
        }
        let use_cached_sec0 = corr.is_some_and(|cf| {
            sc.exempt_cache.regions_rev == w.regions.rev
                && w.regions
                    .sectors
                    .levels
                    .first()
                    .is_some_and(|lv0| std::ptr::eq(lv0, cf.level0))
        });
        // Ground pairs occupy [0..n_cells] contiguously for L1/L2 cache density;
        // Deck pairs occupy [n_cells..2*n_cells].
        let ix = |c: CellXY, l: Layer| {
            w.cells
                .idx(c)
                .map(|i| if l == Layer::Deck { n_cells + i } else { i })
        };
        let side = w.cells.grid.side();
        // spec: S-0204 Constants (eight neighbour steps)
        let step_offsets: [isize; 8] =
            STEPS.map(|(dx, dy)| (dy as isize) * (side as isize) + (dx as isize));
        let has_avoided = !req.avoided.is_empty();
        let has_congested = !req.congested.is_empty();
        let to_level = pair_level(w, to, to_layer);
        let to_cell_idx = w.cells.idx(to).unwrap_or(usize::MAX);
        let to_pair = ix(to, to_layer);
        let fi = ix(from, from_layer)?;
        // Split disjoint fields of `SearchScratch` once outside the A* loop so
        // LLVM keeps all slice pointers in registers with zero reloads.
        let stamp = sc.stamp;
        let open = sc.open;
        let computation = sc.computation;
        let seen = &mut sc.seen[..];
        let closed = &mut sc.closed[..];
        let nodes = &mut sc.nodes[..];
        let heap = &mut sc.heap;
        let outcomes = &mut sc.outcomes[..];
        let cell_info = &sc.exempt_cache.cell_info[..];
        let corridor_on = &sc.corridor_on;
        heap.clear();
        let mut seq = 0u32;
        seen[fi] = stamp;
        nodes[fi].g = F32::ZERO;
        // spec: S-0212 F1 (recorded-pair margin μ = 1.009, the double nearest)
        let mu = crate::consts::PATH_MARGIN;
        let small_costs = small_costs_table(mode);
        // spec: S-0212 claim 12a (the start pair is recorded first)
        let h_from = est(from);
        let f_from = t24(h_from.to_f64(), mode).0;
        if no_reopen {
            heap.push_fast(f_from, seq, fi);
        } else {
            heap.push_with_h(f_from, seq, fi, h_from);
        }
        let expansions = &mut size.expansions;
        let recorded = &mut size.recorded;
        // spec: S-0212 claim 13 (progress: e₀ is the start cell)
        *progress = from;
        let mut next_sector: usize = 1;
        // spec: S-0212 claim 16 (a train may not enter the three cells behind it, on the ground layer unless the start's search layer lies at least 2 levels above the cell)
        let behind: Vec<(CellXY, Layer)> = if train {
            behind_cells(w, req.unit, from)
                .into_iter()
                .map(|c| {
                    let l = if is_bridge(w, c) && start_level - level(w, c) >= 2 {
                        Layer::Deck
                    } else {
                        Layer::Ground
                    };
                    (c, l)
                })
                .collect()
        } else {
            Vec::new()
        };
        loop {
            // spec: S-0212 claims 12 and 12a (the smallest f; among equal f the pair recorded first)
            let ni = if no_reopen {
                heap.pop_fast()? as usize
            } else {
                let (next_f, next_pair, next_h) = heap.pop_with_h()?;
                let ni = next_pair as usize;
                if closed[ni] == stamp {
                    continue;
                }
                // A stale entry superseded by a cheaper record.
                let cur = if seen[ni] == stamp {
                    nodes[ni].g
                } else {
                    F32::ZERO
                };
                if cur.add_via_f64(next_h, mode).0 != next_f {
                    continue;
                }
                ni
            };
            let (next_idx, next_layer) = if ni >= n_cells {
                (ni - n_cells, Layer::Deck)
            } else {
                (ni, Layer::Ground)
            };
            let next_cell = CellXY::new((next_idx % side) as i32, (next_idx / side) as i32);
            if Some(ni) == to_pair {
                // spec: S-0212 claim 12 (reaching the destination after exactly 10000 expansions fails)
                if q.path_search_10000_failure && *expansions == 10000 {
                    return None;
                }
                size.cost_bits = (seen[ni] == stamp).then_some(nodes[ni].g.0);
                return Some(reconstruct_pairs(seen, nodes, stamp, fi, ni));
            }
            // spec: S-0212 claim 12 (at most 65527 expansions)
            if *expansions >= 65527 {
                return None;
            }
            // design: C7-P4 stalled blockers (a search round stalled units looks near: a bounded detour)
            if has_avoided && *expansions >= DETOUR_EXPANSIONS {
                return None;
            }
            *expansions += 1;
            if !no_reopen {
                closed[ni] = stamp;
            }
            let ge = nodes[ni].g;
            let next_info = cell_info[next_idx];
            let here_level = if ni == fi {
                start_level
            } else {
                // spec: S-0212 Terms (the deck layer sits 4 height levels above the cell's height level)
                i32::from(next_info.level) + if next_layer == Layer::Deck { 4 } else { 0 }
            };
            let interior = next_cell.x > 0
                && next_cell.y > 0
                && (next_cell.x as usize) + 1 < side
                && (next_cell.y as usize) + 1 < side;
            for (d, &(dx, dy)) in STEPS.iter().enumerate() {
                let c = CellXY::new(next_cell.x + dx, next_cell.y + dy);
                let (c_idx, c_info) = if interior {
                    let idx = (next_idx as isize + step_offsets[d]) as usize;
                    let info = cell_info[idx];
                    if (info.flags & FLAG_LEGAL) == 0 {
                        continue;
                    }
                    (idx, info)
                } else {
                    let Some(idx) = w.cells.idx(c) else {
                        continue;
                    };
                    (idx, cell_info[idx])
                };
                // spec: S-0212 claim 7 (onto a bridge cell: its ground when within 1 level of the pair being expanded, its deck otherwise)
                let (cl, ci) = if (c_info.flags & FLAG_DECK) != 0
                    && (here_level - i32::from(c_info.level)).abs() > 1
                {
                    (Layer::Deck, n_cells + c_idx)
                } else {
                    (Layer::Ground, c_idx)
                };
                // spec: S-0212 claim 11 (with quirks.path_no_reopen a recorded pair is never recorded again)
                if no_reopen && seen[ci] == stamp && c_idx != to_cell_idx {
                    continue;
                }
                if train && behind.contains(&(c, cl)) {
                    continue;
                }
                // design: C7-P4 stalled blockers (a stalled unit's cell is not entered, the destination aside)
                if has_avoided && c_idx != to_cell_idx && req.avoided.contains(&c) {
                    continue;
                }
                // A candidate outside the corridor that is not the
                // destination leads nowhere below whatever its outcome.
                if c_idx != to_cell_idx
                    && let Some(cf) = corr
                    && cl == Layer::Ground
                    && (c_info.flags & FLAG_EXEMPT) == 0
                {
                    let sec = if use_cached_sec0 {
                        c_info.sec0
                    } else {
                        cf.level0.sector_at(c_idx)
                    };
                    if !corridor_on.contains(sec) {
                        continue;
                    }
                }
                // spec: S-0209 Terms (reference height level in a path search)
                let v = cached_outcome(open, computation, outcomes, ni, d, || {
                    step_outcome_indexed(
                        w,
                        &mover,
                        next_info.flags,
                        next_info.level,
                        c,
                        c_idx,
                        c_info.flags,
                        c_info.level,
                        c_info.quick,
                        here_level,
                    )
                });
                let detour = check_exit
                    && v == Outcome::Clear
                    && crate::drive::clearance::blocked_detour(
                        w, req.unit, next_cell, d as u8, c, cl,
                    );
                let centre_shut =
                    detour && crate::drive::clearance::cell_centre_blocked(w, req.unit, c, cl);
                if check_exit
                    && !centre_shut
                    && ((next_cell == from && v == Outcome::MovingBlocker) || detour)
                {
                    continue;
                }
                if v == Outcome::Blocked
                    || centre_shut
                    || (check_exit && v == Outcome::StationaryFriendly)
                {
                    // spec: S-0212 claim 15 (a blocked destination is approached from a neighbour whose search layer is within 1 level of the destination's; not for passive vehicles)
                    if c_idx == to_cell_idx && !passive && (here_level - to_level).abs() <= 1 {
                        if next_cell == from {
                            // spec: S-0212 claim 15 (already next to it: a path needs a step, claim 12, so the search fails)
                            return None;
                        }
                        let margin_ok = match to_pair
                            .and_then(|ti| (seen[ti] == stamp).then_some(nodes[ti].g))
                        {
                            None => true,
                            Some(gr) => {
                                // spec: S-0212 F1 (recorded-pair margin: g_r ≥ trunc₅₃(g_e + 1.009))
                                !no_reopen
                                    || gr.to_f64().ge(ge.to_f64().add(mu, Rounding::TowardZero))
                            }
                        };
                        if margin_ok {
                            if *expansions == 10000 && q.path_search_10000_failure {
                                return None;
                            }
                            size.cost_bits = Some(ge.0);
                            return Some(reconstruct_pairs(seen, nodes, stamp, fi, ni));
                        }
                    }
                    continue;
                }
                if c_idx == to_cell_idx
                    && let Some(cf) = corr
                    && cl == Layer::Ground
                    && (c_info.flags & FLAG_EXEMPT) == 0
                {
                    let sec = if use_cached_sec0 {
                        c_info.sec0
                    } else {
                        cf.level0.sector_at(c_idx)
                    };
                    if !corridor_on.contains(sec) {
                        continue;
                    }
                }
                let open_exit = check_exit && next_cell == from && v == Outcome::Clear;
                // spec: S-0212 F1 (c = trunc₂₄(b × τ + ε(d)), τ = 4 on a congestion mark)
                let tau = if has_congested && !open_exit && req.congested.contains(&c) {
                    4
                } else {
                    1
                };
                let b = base_cost_indexed(w, req, v, c, c_idx, cl, train, cell_info) * tau;
                // nocite: small_costs lookup table covers b in 1..=16
                let cost = if (1..=16).contains(&b) {
                    small_costs[(b - 1) as usize][d]
                } else {
                    t24(F64::from_i64(b, mode).add(epsilon(d), mode), mode)
                };
                // spec: S-0212 F1 (g(new) = trunc₂₄(g(current) + c))
                let gn = ge.add_via_f64(cost, mode);
                let fresh = seen[ci] != stamp;
                // spec: S-0212 claim 11 (a pair is recorded once; quirks.path_no_reopen)
                // For non-negative finite F32, unsigned bit order equals numeric order.
                let better = !fresh && !no_reopen && gn.0 < nodes[ci].g.0;
                if !fresh && !better {
                    continue;
                }
                if fresh {
                    *recorded += 1;
                    // spec: S-0212 claim 12 (departure D2: at most 65535 recorded pairs besides the start)
                    if *recorded > 65535 {
                        return None;
                    }
                }
                if better {
                    closed[ci] = 0;
                }
                seen[ci] = stamp;
                nodes[ci] = NodeData {
                    g: gn,
                    // nocite: packing predecessor pair index and 3-bit direction into u32
                    pred: ((ni as u32) << 3) | (d as u32),
                };
                seq += 1;
                // spec: S-0212 F2 (f = trunc₂₄(g + h))
                let h = est(c);
                let f = gn.add_via_f64(h, mode).0;
                // spec: S-0212 claim 12a (pairs recorded in expansion order, an expansion's candidates in generation order)
                if no_reopen {
                    heap.push_fast(f, seq, ci);
                } else {
                    heap.push_with_h(f, seq, ci, h);
                }
                // spec: S-0212 claim 13 (progress: the first recorded candidate in the next corridor sector)
                if let Some(cf) = corr
                    && fresh
                {
                    let sec = if use_cached_sec0 {
                        c_info.sec0
                    } else {
                        cf.level0.sector_at(c_idx)
                    };
                    if cf.chain.get(next_sector).copied() == Some(sec) {
                        next_sector += 1;
                        *progress = c;
                    }
                }
            }
        }
    }
}

/// The start pair of a search from `from` (S-0212 claim 7): its search layer
/// and height level. The start pair is on the deck when the unit is on a
/// bridge deck and is not an aircraft; a train standing on a bridge cell
/// whose world height lies more than 2 levels from that pair's level starts
/// 4 levels higher.
pub fn start_pair(w: &World, id: ObjectId, from: CellXY) -> (Layer, i32) {
    let Some(o) = w.obj(id) else {
        return (Layer::Ground, level(w, from));
    };
    // spec: S-0212 claim 7 (the start pair is on the deck when the unit is on a bridge deck and is not an aircraft)
    let mut layer = if o.layer == Layer::Deck && is_bridge(w, from) && o.kind != Kind::Aircraft {
        Layer::Deck
    } else {
        Layer::Ground
    };
    let h0 = pair_level(w, from, layer);
    let train = w
        .rules()
        .unit(o.kind, o.type_index)
        .is_some_and(|u| u.train);
    // spec: S-0212 claim 7 (a train on a bridge cell: H = H₀ + 4 when |trunc(z / 104) − H₀| > 2; 104 leptons per height level)
    if train && is_bridge(w, from) && (o.pos.z / 104 - h0).abs() > 2 {
        layer = Layer::Deck;
        return (layer, h0 + 4);
    }
    (layer, h0)
}

/// The three neighbours of `from` behind a unit's body facing (S-0212
/// claim 16).
fn behind_cells(w: &World, id: ObjectId, from: CellXY) -> Vec<CellXY> {
    let Some(o) = w.obj(id) else {
        return Vec::new();
    };
    let f8 = i32::from(glasnost_num::geom::eight_direction(o.body.value(w.tick)));
    // spec: S-0212 claim 16 (the step directions d with (d − f₈) mod 8 equal to 3, 4 or 5)
    (0..8)
        .filter(|d| matches!((d - f8).rem_euclid(8), 3..=5))
        .map(|d| {
            let (dx, dy) = STEPS[d as usize];
            CellXY::new(from.x + dx, from.y + dy)
        })
        .collect()
}

fn reconstruct_pairs(
    seen: &[u16],
    nodes: &[NodeData],
    stamp: u16,
    from_pair: usize,
    to_pair: usize,
) -> Vec<u8> {
    let mut steps = Vec::new();
    let mut cur = to_pair;
    while cur != from_pair {
        if seen[cur] != stamp {
            break;
        }
        let pred = nodes[cur].pred;
        // nocite: unpacking 3-bit step direction and predecessor pair index
        steps.push((pred & 7) as u8);
        // nocite: unpacking predecessor pair index (`pred >> 3`)
        cur = (pred >> 3) as usize;
    }
    steps.reverse();
    steps
}

/// The acceptance test of a replacement in [`flatten`].
pub type ReplaceOk<'a> = dyn Fn(&[u8], usize, u8, usize) -> bool + 'a;

/// The flattening of right-angle turns (S-0212 claim 17). `ok(i, d3, j)`
/// tells whether the 2j new steps in direction d3 replacing the V that ends
/// with the first run at step index i are acceptable.
pub fn flatten(steps: &[u8], straight_v: bool, ok: &ReplaceOk<'_>) -> Vec<u8> {
    let mut path: Vec<u8> = steps.to_vec();
    // `fin`: steps before this index are final. `straight_ok`: the run that
    // begins at `fin` is a straight run that may open a V.
    let mut fin: usize = 0;
    let mut straight_ok = false;
    while fin < path.len() {
        // The run starting at fin.
        let d1 = path[fin];
        let mut n = 1;
        while fin + n < path.len() && path[fin + n] == d1 {
            n += 1;
        }
        let second = fin + n;
        if second >= path.len() {
            break;
        }
        let d2 = path[second];
        let mut m = 1;
        while second + m < path.len() && path[second + m] == d2 {
            m += 1;
        }
        let rel = (i32::from(d2) - i32::from(d1)).rem_euclid(8); // spec: S-0212 claim 17 (the turn between runs, in eighths)
        let diagonal = d1 % 2 == 1; // spec: S-0212 Terms (odd steps are diagonal)
        // spec: S-0212 claim 17 (a V: a run then a run at a right angle; diagonal runs always open one)
        let can_open = diagonal || (straight_v && straight_ok);
        // spec: S-0212 claim 17 (a right angle: two eighths either way)
        if !(rel == 2 || rel == 6) || !can_open {
            fin = second;
            straight_ok = false;
            continue;
        }
        // spec: S-0212 claim 17 (d₃ by the pair: diagonal pairs give the straight between; 6 and 0 give 0)
        let d3 = between(d1, d2);
        let mut j = n.min(m);
        while j >= 1 && !ok(&path, second - j, d3, j) {
            j -= 1;
        }
        if j == 0 {
            // spec: S-0212 claim 17 (a V not flattened makes final every step up to the end of its first run)
            fin = second;
            // spec: S-0212 claim 17 (the second run of an unflattened V of straight runs may open a V)
            straight_ok = !diagonal;
            continue;
        }
        let start = second - j;
        let ends_path = second + m == path.len();
        let mut np: Vec<u8> = path[..start].to_vec();
        np.extend(std::iter::repeat_n(d3, 2 * j)); // spec: S-0212 claim 17 (2j new steps)
        np.extend_from_slice(&path[second + j..]);
        path = np;
        // spec: S-0212 claim 17 (the last V judged is the one whose second run ends the path)
        if ends_path {
            break;
        }
        // spec: S-0212 claim 17 (judging resumes at the first new step; the kept steps are final)
        fin = start;
        // spec: S-0212 claim 17 (new straight steps, of a diagonal V or of the pair 6 and 0, may open a V)
        straight_ok = d3.is_multiple_of(2);
    }
    path
}

/// One step of a found path as the detour pass of S-0212 claim 18 reads
/// it: a step in a step direction, or a tunnel step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathStep {
    /// A step in step direction 0 to 7.
    Dir(u8),
    /// A tunnel step from a tunnel entrance to its exit (S-0212 claim 9).
    Tunnel {
        /// The tunnel entrance.
        entrance: CellXY,
        /// The tunnel exit.
        exit: CellXY,
    },
}

/// The acceptance test of a shape in [`shorten`]: `ok(s, shape, limit)`
/// tells whether the steps `shape`, taken from cell `s`, enter only
/// acceptable cells with at most `limit` threatened ones.
pub type ShapeOk<'a> = dyn Fn(CellXY, &[u8], u32) -> bool + 'a;

/// The acceptance test of a stretch in [`shorten_at`]: `ok(cur, starts,
/// first, shape, limit)` is [`ShapeOk`] for the shape taken from
/// `starts[first]`, also given the path as it then stands (`cur`, removed
/// places `None`) and the cell each of its places starts from, so that the
/// test can walk the path before the stretch.
type StretchOk<'a> = dyn Fn(&[Option<PathStep>], &[CellXY], usize, &[u8], u32) -> bool + 'a;

fn step_of(d: u8) -> (i32, i32) {
    STEPS[usize::from(d % 8)] // spec: S-0212 Terms (step directions 0 to 7)
}

fn cheb(a: CellXY, b: CellXY) -> i32 {
    // spec: S-0212 Terms (Chebyshev distance)
    (a.x - b.x).abs().max((a.y - b.y).abs())
}

fn dir_of(dx: i32, dy: i32) -> u8 {
    STEPS
        .iter()
        .position(|&s| s == (dx.signum(), dy.signum()))
        .map_or(0, |d| d as u8)
}

/// The two shapes of S-0212 claim 18 from `s` to `e`, in the order they are
/// tried: diagonal-first (not when the ends lie on one straight line), then
/// straight-first (not when they lie on one diagonal line).
fn shapes(s: CellXY, e: CellXY) -> Vec<Vec<u8>> {
    let (dx, dy) = (e.x - s.x, e.y - s.y);
    let diag = dx.abs().min(dy.abs()) as usize;
    let straight = (dx.abs().max(dy.abs()) as usize) - diag;
    let dd = dir_of(dx, dy);
    let sd = if dx.abs() > dy.abs() {
        dir_of(dx, 0)
    } else {
        dir_of(0, dy)
    };
    let mut v = Vec::new();
    // spec: S-0212 claim 18 (diagonal-first: all diagonal steps, then all straight ones; not tried on a straight line)
    if diag > 0 {
        let mut a = vec![dd; diag];
        a.extend(std::iter::repeat_n(sd, straight));
        v.push(a);
    }
    // spec: S-0212 claim 18 (straight-first: all straight steps, then all diagonal ones; not tried on a diagonal line)
    if straight > 0 {
        let mut b = vec![sd; straight];
        b.extend(std::iter::repeat_n(dd, diag));
        v.push(b);
    }
    v
}

/// Replaces the stretch of `cur` from the earliest place `earliest` to the
/// place `last`, ending on cell `e` (S-0212 claim 18, *the stretch of a
/// trigger*). `starts[i]` is the cell where the step at place i of `cur`
/// starts.
fn replace_stretch(
    cur: &mut [Option<PathStep>],
    starts: &[CellXY],
    earliest: usize,
    last: usize,
    e: CellXY,
    limit: u32,
    ok: &StretchOk<'_>,
) {
    // The steps that are not removed, σ₁ … σₜ, and their distances dᵢ from e.
    let sig: Vec<usize> = (earliest..=last).filter(|&i| cur[i].is_some()).collect();
    if sig.is_empty() {
        // spec: S-0212 claim 18 (every place removed: from e to e, the stretch stays as it is)
        return;
    }
    let d: Vec<i32> = sig.iter().map(|&i| cheb(e, starts[i])).collect();
    // spec: S-0212 claim 18 (σᵢ is a new maximum when dᵢ exceeds every later dⱼ)
    let new_max: Vec<bool> = (0..d.len())
        .map(|i| d[i + 1..].iter().all(|&dj| d[i] > dj))
        .collect();
    let u = (0..d.len()).rev().find(|&i| !new_max[i]);
    // spec: S-0212 claim 18 (with u the last that is not a new maximum and v the last new maximum before it, the stretch begins after σᵥ; else at the earliest place)
    let begin = match u.and_then(|u| (0..u).rev().find(|&i| new_max[i])) {
        Some(v) => sig[v] + 1,
        None => earliest,
    };
    let Some(first) = (begin..=last).find(|&i| cur[i].is_some()) else {
        return;
    };
    let s = starts[first];
    if s == e {
        // spec: S-0212 claim 18 (s and e the same cell: the stretch stays as it is)
        return;
    }
    // spec: S-0212 claim 18 (the diagonal-first shape when acceptable, else the straight-first one; neither: unchanged)
    let Some(shape) = shapes(s, e)
        .into_iter()
        .find(|sh| ok(cur, starts, first, sh, limit))
    else {
        return;
    };
    // spec: S-0212 claim 18 (the new steps take the first places of the stretch, the rest become removed steps)
    for (k, place) in (begin..=last).enumerate() {
        cur[place] = shape.get(k).map(|&d| PathStep::Dir(d));
    }
}

/// The cell where each step of `cur` starts, walking from `start`, and last
/// the cell where the path ends; after a tunnel step the walk goes on from
/// `after_tunnel(entrance, exit)`.
fn start_cells(
    cur: &[Option<PathStep>],
    start: CellXY,
    after_tunnel: &dyn Fn(CellXY, CellXY) -> CellXY,
) -> Vec<CellXY> {
    let mut c = start;
    let mut v = Vec::with_capacity(cur.len());
    for st in cur {
        v.push(c);
        match st {
            Some(PathStep::Dir(d)) => {
                let (dx, dy) = step_of(*d);
                c = CellXY::new(c.x + dx, c.y + dy);
            }
            Some(PathStep::Tunnel { entrance, exit }) => c = after_tunnel(*entrance, *exit),
            None => {}
        }
    }
    v.push(c);
    v
}

/// The shortening of early detours (S-0212 claim 18), on the path as claim
/// 17 has left it, from cell `start`. `mirrored` is
/// `quirks.detour_mirrored_reference`, `tunnel_north` is
/// `quirks.detour_after_tunnel_position`.
pub fn shorten(
    steps: &[PathStep],
    start: CellXY,
    mirrored: bool,
    tunnel_north: bool,
    ok: &ShapeOk<'_>,
) -> Vec<PathStep> {
    shorten_at(
        steps,
        start,
        mirrored,
        tunnel_north,
        &|_, starts, first, shape, limit| ok(starts[first], shape, limit),
    )
}

/// [`shorten`] with an acceptance test that is also given the path as it
/// stands before each stretch ([`StretchOk`]).
fn shorten_at(
    steps: &[PathStep],
    start: CellXY,
    mirrored: bool,
    tunnel_north: bool,
    ok: &StretchOk<'_>,
) -> Vec<PathStep> {
    // spec: S-0212 claim 18 (after a tunnel step: as on a new path from the cell north of the entrance, or from the exit with the switch off)
    let after_tunnel = |entrance: CellXY, exit: CellXY| {
        if tunnel_north {
            CellXY::new(entrance.x, entrance.y - 1)
        } else {
            exit
        }
    };
    // spec: S-0212 claim 18 (the first 20 places are examined)
    let n = steps.len().min(20);
    // The path as received decides the legs, references and triggers.
    let recv: Vec<Option<PathStep>> = steps.iter().copied().map(Some).collect();
    let rstarts = start_cells(&recv, start, &after_tunnel);
    let mut cur = recv.clone();
    // State of the pass, reset after a tunnel step.
    let mut seg_start: usize = 0; // place where the current fresh path begins
    let mut leg_first: Vec<usize> = vec![0]; // the first place of each leg
    let mut leg_cell: Vec<CellXY> = vec![start]; // the first cell of each leg
    let mut record = 0i32;
    let mut turned = false;
    let mut q_ref: Option<(CellXY, CellXY)> = None; // (q, p) from the third leg on
    for i in 0..n {
        let PathStep::Dir(dir) = steps[i] else {
            // spec: S-0212 claim 18 (a tunnel step ends every leg and with it the reference distances and records; never part of a stretch)
            seg_start = i + 1;
            let c = rstarts.get(i + 1).copied().unwrap_or(start);
            leg_first = vec![i + 1];
            leg_cell = vec![c];
            record = 0;
            turned = false;
            q_ref = None;
            continue;
        };
        let s = rstarts[i];
        let (dx, dy) = step_of(dir);
        let e = CellXY::new(s.x + dx, s.y + dy);
        // spec: S-0212 claim 18 (a step turns back when it shrinks |x| or |y| of its leg's displacement so far)
        let lc = *leg_cell.last().unwrap_or(&start);
        let (px, py) = (s.x - lc.x, s.y - lc.y);
        let back = (px + dx).abs() < px.abs() || (py + dy).abs() < py.abs();
        if back {
            turned = true;
            leg_first.push(i);
            leg_cell.push(s);
            // spec: S-0212 claim 18 (from the third leg: q the previous leg's first cell; a step's record is the largest of Chebyshev(q, p) and the reference distances of the leg's earlier examined steps)
            if leg_first.len() >= 3 {
                let q = leg_cell[leg_cell.len() - 2];
                q_ref = Some((q, s));
                record = cheb(q, s);
            }
        }
        // spec: S-0212 claim 18 (the reference distance: from the start in the first two legs; from q to the end cell mirrored through p later, quirks.detour_mirrored_reference)
        let reference = match q_ref {
            None => cheb(start_of_seg(&rstarts, seg_start, start), e),
            Some((q, p)) if mirrored => cheb(q, CellXY::new(2 * p.x - e.x, 2 * p.y - e.y)),
            Some((q, _)) => cheb(q, e),
        };
        if reference > record {
            // spec: S-0212 claim 18 (in the first two legs a step's record is the largest of 0 and the earlier steps' reference distances: kept as a running maximum; a step above its record does not trigger)
            record = reference;
            continue;
        }
        // spec: S-0212 claim 18 (the earliest place: the path's first in the first two legs, else the previous leg's first step)
        let earliest = if leg_first.len() >= 3 {
            leg_first[leg_first.len() - 2]
        } else {
            seg_start
        };
        let cstarts = start_cells(&cur, start, &after_tunnel);
        // spec: S-0212 claim 18 (a trigger: the stretch ending on the trigger step's end cell, threat limit 0)
        replace_stretch(&mut cur, &cstarts, earliest, i, e, 0, ok);
    }
    // spec: S-0212 claim 18 (the closing stretch, when a step turned back)
    if turned && n > 0 && n > seg_start {
        let p = *leg_cell.last().unwrap_or(&start);
        let lf = *leg_first.last().unwrap_or(&0);
        let last = n - 1;
        let e = rstarts.get(n).copied().unwrap_or(start);
        let m = (n - lf) as i32;
        // spec: S-0212 claim 18 (replaced when Chebyshev(p, e) < m − 1, from the last leg's first step, threat limit 3)
        if cheb(p, e) < m - 1 {
            let cstarts = start_cells(&cur, start, &after_tunnel);
            replace_stretch(&mut cur, &cstarts, lf, last, e, 3, ok);
        }
    }
    // spec: S-0212 claim 18 (removed steps are dropped when the pass ends)
    cur.into_iter().flatten().collect()
}

fn start_of_seg(starts: &[CellXY], seg: usize, start: CellXY) -> CellXY {
    starts.get(seg).copied().unwrap_or(start)
}

fn between(a: u8, b: u8) -> u8 {
    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
    // spec: S-0212 claim 17 (7,1→0; 1,3→2; 3,5→4; 5,7→6; 0,2→1; 2,4→3; 4,6→5; 6,0→0)
    match (lo, hi) {
        (1, 7) => 0,
        (1, 3) => 2,
        (3, 5) => 4,
        (5, 7) => 6,
        (0, 2) => 1,
        (2, 4) => 3,
        (4, 6) => 5,
        (0, 6) => 0,
        _ => lo,
    }
}

/// The cell a unit's destination names (its heading point's cell).
pub fn goal_cell(w: &World, id: ObjectId) -> Option<CellXY> {
    heading_point(w, id).map(|p| p.cell())
}

/// The heading point (S-0212 Terms): the position of the destination.
pub fn heading_point(w: &World, id: ObjectId) -> Option<Pos> {
    let o = w.obj(id)?;
    match o.dest? {
        Target::Cell(c) => Some(Pos::centre(
            c,
            w.surface_at(256 * c.x + 128, 256 * c.y + 128), // spec: S-0204 claim 3 (the cell centre)
        )),
        // spec: S-0314 claim 18 (a vehicle in depot contact heads for the docking point, not the building's position)
        Target::Object(t) => {
            if w.obj(t).is_some()
                && let Some(p) = crate::hover::taken_object_point(w, id, t)
            {
                // spec: S-0503 claim 20 (r29, Q-3235: a hovering vehicle's searches, S-0212 claims 20 to 23, look for D's cell, not the cell the object is in at the time of the search)
                return Some(p);
            }
            object_point(w, id, t)
        }
    }
}

/// The point object `t` supplies to unit `id`'s locomotion as its
/// destination: a depot's docking point in depot contact (S-0314 claim
/// 18), a bunker's in bunker contact (S-0606 claim 4); for a building and a
/// walking or driving unit, S-0208 claim 27's point ([`crate::lift::lifter_point`]);
/// otherwise the object's position. None when `t` is not in the game.
pub fn object_point(w: &World, id: ObjectId, t: ObjectId) -> Option<Pos> {
    // spec: S-0314 claim 18 (a vehicle in depot contact heads for the docking point, not the building's position)
    // spec: S-0606 claim 4 (a vehicle approaching a bunker heads for the docking point)
    if let Some(p) = crate::depot::heading_point(w, id, t)
        .or_else(|| crate::structures::bunker::heading_point(w, id, t))
    {
        return Some(p);
    }
    let x = w.obj(t)?;
    let ground = matches!(
        crate::lift::current_locomotor(w, id),
        Some(Locomotor::Walk | Locomotor::Drive)
    );
    if x.kind == Kind::Building && ground {
        // spec: S-0208 claim 27 (r82, Q-3317: a building gives an infantry unit's or a vehicle's locomotion S-0506 claim 14's heading point asked for that unit: its docking point by S-0607 claim 7's precedence with the helipad, unit-repair or vehicle-bunker flag, its centre otherwise, the unit-reload flag alone included) and S-0207 claim 29 (r92, Q-3353: a driver takes it at the assignment, and its readings use that installed point, drive::measured_point)
        return Some(crate::lift::lifter_point(w, t, id));
    }
    Some(x.pos)
}

/// The cell a unit's searches look for: a walker's object locomotor point's
/// cell (S-0208 claim 25); a driver's installed point's cell (S-0207 claim
/// 29, [`crate::drive::measured_point`]); else [`goal_cell`].
pub fn search_goal(w: &World, id: ObjectId) -> Option<CellXY> {
    if crate::lift::current_locomotor(w, id) == Some(Locomotor::Drive) {
        // spec: S-0207 claim 29 (r92, Q-3353: every path search of S-0212 claims 20 to 23 of a vehicle with the driving locomotor looks for the cell of the locomotor destination point installed at the last assignment, not of the point the destination would give at the search)
        return crate::drive::measured_point(w, id).map(|p| p.cell());
    }
    // spec: S-0208 claim 25 (r68: a walker's searches for an object destination look for the cell of its locomotor destination, the point of the last assignment)
    crate::walk::object_locomotor_point(w, id)
        .map(|p| p.cell())
        .or_else(|| goal_cell(w, id))
}

/// The locomotor destination (S-0208 Terms).
pub fn locomotor_destination(w: &World, id: ObjectId) -> Option<Pos> {
    let o = w.obj(id)?;
    if !occupancy::in_progress(w, id) && o.dest.is_none() {
        return None;
    }
    heading_point(w, id)
}

/// The simplified movement zone of S-0212 claim 25.
fn simplified(z: MovementZone) -> MovementZone {
    use MovementZone as Z;
    // spec: S-0212 claim 25 (simplified zones: crushing and destroying variants map to their base)
    match z {
        Z::Normal | Z::Crusher | Z::Destroyer | Z::CrusherAll => Z::Normal,
        Z::Amphibious | Z::AmphibiousCrusher | Z::AmphibiousDestroyer => Z::Amphibious,
        Z::Infantry | Z::InfantryDestroyer => Z::Infantry,
        other => other,
    }
}

/// A use of the nearby-cell search (S-0212 table T5).
#[derive(Clone, Copy, Debug)]
pub enum NearbyUse {
    /// Destination substitution (claim 24).
    Substitution {
        /// The unit.
        unit: ObjectId,
    },
    /// A scatter without a threat point (S-0208 claim 13).
    Scatter {
        /// The unit's locomotion class.
        class: Option<LocomotionClass>,
        /// In deck mode.
        deck: bool,
    },
    /// A move or no-move order onto a cell or an object (S-0214 claim 11).
    MoveOrder {
        /// The unit.
        unit: ObjectId,
        /// The click was on an object (its cell is the centre).
        on_object: bool,
        /// A no-move order by a free mover (S-0214 Terms: a unit in the air,
        /// of movement zone subterranean, of a jumpjet infantry type, or an
        /// aircraft).
        free_no_move: bool,
    },
    /// The failed approach-position search of S-0307 claim 17.
    Approach {
        /// The actor.
        unit: ObjectId,
    },
    /// A use whose spec gives every setting itself (S-0402 claims 9, 13
    /// and 18).
    Settings(NearbySettings),
}

/// The settings of a nearby-cell search (S-0212 claim 25) that its user
/// gives in full.
#[derive(Clone, Copy, Debug)]
pub struct NearbySettings {
    /// The locomotion class.
    pub class: Option<LocomotionClass>,
    /// The movement zone.
    pub zone: MovementZone,
    /// The reach region the cells must lie in, if any.
    pub reach: Option<Reach>,
    /// Deck mode.
    pub deck: bool,
    /// The height condition.
    pub height: bool,
    /// The reference cell, if any.
    pub reference: Option<CellXY>,
    /// Bridge cells never qualify.
    pub no_bridges: bool,
    /// The further test: the cell holds no overlay of any kind.
    pub no_overlay: bool,
}

impl NearbySettings {
    /// The settings that S-0212 table T5 gives the idle harvester step-off
    /// (S-0402 claim 13) and the waiting absorber approach (S-0605 claim
    /// 4) for unit `id` around `centre`: the unit's own locomotion class,
    /// *winged* counted as *track*; its type's own movement zone; the reach
    /// region of the centre cell for that zone, read for its deck when the
    /// unit is on a bridge deck; deck mode then; no height condition, no
    /// further test, no reference cell, bridge cells allowed.
    /// The regions must be up to date ([`regions::ensure`]).
    pub fn own_class(w: &World, id: ObjectId, centre: CellXY) -> Option<NearbySettings> {
        let o = w.obj(id)?;
        let u = w.rules().unit(o.kind, o.type_index)?;
        let deck = o.layer == Layer::Deck;
        Some(NearbySettings {
            // spec: S-0212 table T5 (step-off and waiting absorber approach rows: the unit's own locomotion class, winged counted as track)
            class: u.class.map(|k| match k {
                LocomotionClass::Winged => LocomotionClass::Track,
                other => other,
            }),
            // spec: S-0212 table T5 (its own movement zone; the reach region of the centre cell for that zone, read for its deck in deck mode)
            zone: u.zone,
            reach: Some(regions::reach_read(w, centre, u.zone, deck)),
            // spec: S-0212 table T5 (deck mode when the unit is on a bridge deck; no height condition; no further test; no reference cell)
            deck,
            height: false,
            reference: None,
            no_bridges: false,
            no_overlay: false,
        })
    }
}

/// The nearby-cell search (S-0212 claim 25).
/// The regions must be up to date ([`regions::ensure`]).
pub fn nearby(w: &World, centre: CellXY, use_: NearbyUse) -> Option<CellXY> {
    nearby_filtered(w, centre, use_, None)
}

/// A cell test of a nearby-cell search's user.
pub type CellTest<'a> = &'a dyn Fn(&World, CellXY) -> bool;

/// The nearby-cell search (S-0212 claim 25) with a user's own extra test
/// `extra` that a cell must pass to be collected, besides the search's
/// own (S-0402 claim 24's footprint test of a slave-miner site).
pub fn nearby_filtered(
    w: &World,
    centre: CellXY,
    use_: NearbyUse,
    extra: Option<CellTest<'_>>,
) -> Option<CellXY> {
    let q = w.rules().quirks;
    let is_deck = |c: CellXY| w.cells.idx(c).is_some_and(|i| w.cells.deck[i]);
    let (class, zone, reach_ref, deck_mode, height_cond, further, reference, centre_deck) =
        match use_ {
            NearbyUse::Substitution { unit } => {
                let o = w.obj(unit)?;
                let u = w.rules().unit(o.kind, o.type_index)?;
                let z = simplified(u.zone);
                // spec: S-0212 table T5 (substitution: in deck mode when the unit is on a bridge deck)
                let deck = o.layer == Layer::Deck;
                // spec: S-0212 table T5 (the reach region of the unit's cell, read for its deck when the unit is on a bridge deck, claim 4)
                let rr = regions::reach_read(w, o.pos.cell(), z, deck);
                // spec: S-0212 claim 24 (quirks.substitution_centre_ground_level off: the centre's level includes the deck whenever it is a bridge cell, for a unit that is not an aircraft)
                let centre_deck =
                    deck || (!q.substitution_centre_ground_level && o.kind != Kind::Aircraft);
                // spec: S-0212 claim 25 (claim 24 asks for the further test for a subterranean unit whose destination passes it)
                let further = u.zone == MovementZone::Subterranean && burrow_ok(w, centre);
                (
                    u.class,
                    z,
                    Some(rr),
                    deck,
                    true,
                    further,
                    Some(o.pos.cell()),
                    centre_deck,
                )
            }
            NearbyUse::Scatter { class, deck } => {
                // spec: S-0212 table T5 (scatter: zone normal, no reach region, no further test, no reference cell)
                (
                    class,
                    MovementZone::Normal,
                    None,
                    deck,
                    true,
                    false,
                    None,
                    deck,
                )
            }
            NearbyUse::MoveOrder {
                unit,
                on_object,
                free_no_move,
            } => {
                let o = w.obj(unit)?;
                let u = w.rules().unit(o.kind, o.type_index)?;
                // spec: S-0212 table T5 (orders: own zone, subterranean as normal; fly as infantry for a click on an object, and for a click on a cell only under an ion storm, which no topic of M3 starts)
                let z = match u.zone {
                    MovementZone::Subterranean => MovementZone::Normal,
                    MovementZone::Fly if on_object => MovementZone::Infantry,
                    other => other,
                };
                let on_deck = o.layer == Layer::Deck;
                // spec: S-0212 table T5 (the no-move rows: no reach region; the others: that of the unit's cell, read for its deck when the unit is on a bridge deck, for that zone)
                let rr = (!free_no_move).then(|| regions::reach_read(w, o.pos.cell(), z, on_deck));
                // spec: S-0212 table T5 (orders: in deck mode when the centre is a bridge cell)
                let deck = is_deck(centre);
                // spec: S-0212 claim 25 (the no-move rows ask for the further test when the unit is of zone subterranean and below the ground surface: its world height below the ground's at its position, a deck's height counted when it is on one)
                let ground = w.surface_at(o.pos.x, o.pos.y) + if on_deck { 416 } else { 0 }; // spec: S-0207 claim 5 (a bridge deck's height: H + 416)
                let further =
                    free_no_move && u.zone == MovementZone::Subterranean && o.pos.z < ground;
                (u.class, z, rr, deck, true, further, None, deck)
            }
            NearbyUse::Approach { unit } => {
                let o = w.obj(unit)?;
                let u = w.rules().unit(o.kind, o.type_index)?;
                // spec: S-0307 claim 17 (its locomotion class, its own movement zone, its current ground reach region, deck mode off, the height condition on, no further test, no reference cell)
                let rr = regions::reach_read(w, o.pos.cell(), u.zone, false);
                (u.class, u.zone, Some(rr), false, true, false, None, false)
            }
            NearbyUse::Settings(x) => (
                x.class,
                x.zone,
                x.reach,
                x.deck,
                x.height,
                x.no_overlay,
                x.reference,
                x.deck,
            ),
        };
    let centre_level = w.cells.cell(centre).map_or(0, |c| i32::from(c.level))
        + if centre_deck && is_deck(centre) {
            4 // spec: S-0207 claim 9 (a deck counts 4 levels above its cell)
        } else {
            0
        };
    // spec: S-0212 claim 25 (the empty-radius approach-failure row of T5 excludes bridge cells, whatever the locomotion class)
    let no_bridges = match use_ {
        NearbyUse::Approach { .. } => true,
        NearbyUse::Settings(x) => x.no_bridges,
        _ => false,
    };
    let overlay_test = matches!(use_, NearbyUse::Settings(_));
    choose_nearby(w, centre, deck_mode, reference, |c| {
        if no_bridges && is_bridge(w, c) {
            return false;
        }
        // spec: S-0212 claim 25 (the further test, when the user asks for it)
        qualifies(
            w,
            c,
            class,
            zone,
            reach_ref,
            deck_mode,
            height_cond,
            centre_level,
        ) && (!further
            || if overlay_test {
                no_overlay(w, c)
            } else {
                burrow_ok(w, c)
            })
            && extra.is_none_or(|f| f(w, c))
    })
}

/// The collection and choice shared by nearby-cell and start-area searches.
fn choose_nearby(
    w: &World,
    centre: CellXY,
    deck_mode: bool,
    reference: Option<CellXY>,
    accepts: impl Fn(CellXY) -> bool,
) -> Option<CellXY> {
    let fp = w.cells.footprint();
    // spec: S-0212 claim 25 (largest radius 31, or w + h − 1 for smaller maps)
    let max_r = (fp.width + fp.height - 1).min(31);
    // spec: S-0212 claim 25 (the first 24 qualifying cells count toward the
    // cut-off, including cells hidden by screen cover)
    let mut preferred = [centre; 24];
    let (mut collected, mut len) = (0, 0);
    let mut visible = false;
    'rings: for r in 0..=max_r {
        for c in ring_cells(centre, r, w.rules().quirks.nearby_centre_twice) {
            if !accepts(c) {
                continue;
            }
            // spec: S-0212 claim 25 (prefer visible cells, retaining scan
            // order). The first visible one displaces all earlier hidden ones.
            let passes = crate::scatter::screen_cover_passes(w, c);
            if passes && !visible {
                visible = true;
                len = 0;
            }
            if passes || !visible {
                preferred[len] = c;
                len += 1;
            }
            collected += 1;
            if collected == preferred.len() {
                break 'rings;
            }
        }
        // spec: S-0212 claim 25 (a ring with a visible cell, or in deck
        // mode any collected cell, ends the collection)
        if visible || (deck_mode && collected != 0) {
            break;
        }
    }
    let preferred = &preferred[..len];
    if preferred.is_empty() {
        return None;
    }
    match reference {
        Some(rc) => {
            // spec: S-0212 claim 25 (the preferred cell nearest the reference cell; the first collected on ties)
            let mut best: Option<(u64, CellXY)> = None;
            for &c in preferred {
                let dx = i64::from(c.x - rc.x);
                let dy = i64::from(c.y - rc.y);
                let v = u64::from(table_root((dx * dx + dy * dy) as u64, w.rules().mode).0);
                if best.is_none_or(|(b, _)| v < b) {
                    best = Some((v, c));
                }
            }
            best.map(|b| b.1)
        }
        None => {
            // spec: S-0212 claim 25 (no reference cell: the preferred cell at position N mod n)
            let n = preferred.len() as i32;
            preferred.get(w.tick.rem_euclid(n) as usize).copied()
        }
    }
}

/// The further test of S-0402 claim 18's first free-unit search: the
/// cell holds no overlay of any kind (a cell outside the map holds none).
pub(crate) fn no_overlay(w: &World, c: CellXY) -> bool {
    w.cells
        .cell(c)
        .is_none_or(|x| x.overlay == glasnost_map::NO_OVERLAY)
}

/// The further test of the nearby-cell search (S-0212 claim 25): the
/// burrowing test of S-0010 claim 17. Every cell outside the usable area
/// passes; a cell inside it passes when its tile's tileset allows burrowing
/// (a tile number outside the theater's tiles always does), it is flat, it
/// is neither a high-bridge cell nor marked as a bridge's body, and its
/// ground layer holds no building and no terrain object.
pub fn burrow_ok(w: &World, c: CellXY) -> bool {
    // spec: S-0010 claim 17 (every cell outside the playable area passes, by the height-aware test)
    if !w.cells.usable(c) {
        return true;
    }
    let Some(cell) = w.cells.cell(c) else {
        return true;
    };
    // spec: S-0010 claim 17 (the tileset's allow-burrowing flag; a tile number outside 0 … tile count − 1 passes this condition)
    let tileset_ok = w
        .catalogue
        .as_ref()
        .and_then(|cat| {
            usize::try_from(cell.tile)
                .ok()
                .and_then(|t| cat.tiles.get(t))
        })
        .is_none_or(|t| !t.no_burrowing);
    let i = w.cells.idx(c);
    // spec: S-0010 claim 17 (not a high-bridge cell and no bridge-body mark)
    let bridge = i.is_some_and(|i| w.cells.deck[i] || w.cells.bridge_body[i]);
    // spec: S-0010 claim 17 (flat, and no building and no terrain object on the ground layer)
    tileset_ok
        && cell.slope == 0
        && !bridge
        && !w.cells.list(c, Layer::Ground).iter().any(|&x| {
            w.obj(x)
                .is_some_and(|o| matches!(o.kind, Kind::Building | Kind::Terrain))
        })
}

/// Whether a cell qualifies for the nearby-cell search (S-0212 claim 25).
#[allow(clippy::too_many_arguments)]
pub(crate) fn qualifies(
    w: &World,
    c: CellXY,
    class: Option<LocomotionClass>,
    zone: MovementZone,
    reach_ref: Option<Reach>,
    deck_mode: bool,
    height_cond: bool,
    centre_level: i32,
) -> bool {
    // spec: S-0212 claim 25 (inside the usable area)
    if !w.cells.usable(c) {
        return false;
    }
    let deck = w.cells.idx(c).is_some_and(|i| w.cells.deck[i]);
    let level = w.cells.cell(c).map_or(0, |x| i32::from(x.level)) + if deck { 4 } else { 0 }; // spec: S-0207 claim 9 (a deck counts 4 levels above its cell)
    // spec: S-0212 claim 25 (height condition: within 1 level of the centre)
    if height_cond && (level - centre_level).abs() > 1 {
        return false;
    }
    if class == Some(LocomotionClass::Winged) {
        // spec: S-0212 claim 25 (winged: only the area, height and further tests apply)
        return true;
    }
    // spec: S-0212 claim 25 (the cell lies in the user's reach region; a bridge cell read for its deck in deck mode, for its ground otherwise)
    if let Some(rr) = reach_ref
        && regions::reach_read(w, c, zone, deck_mode) != rr
    {
        return false;
    }
    // spec: S-0212 claim 25 (enterable by class, a bridge cell judged as entered on its deck, in deck mode or not: its land type is not consulted)
    if !crate::passability::enterable_by_class(w.rules(), w, c, class, zone, deck) {
        return false;
    }
    // spec: S-0212 claim 25 (the occupancy record is empty as a whole)
    let layer = if deck { Layer::Deck } else { Layer::Ground };
    w.cells.occ(c, layer).is_some_and(|o| o.empty())
}

/// Square rings in the shared scan order of S-0212 claim 25 and S-0309 F2.
pub(crate) fn ring_cells(
    centre: CellXY,
    r: i32,
    centre_twice: bool,
) -> impl Iterator<Item = CellXY> {
    // spec: S-0212 claim 25 (rows by x then y, then columns by y then x,
    // excluding their corners). The row pair for radius zero is the centre twice.
    let rows = (-r..=r).flat_map(move |dx| {
        let x = centre.x + dx;
        [CellXY::new(x, centre.y - r), CellXY::new(x, centre.y + r)]
    });
    let columns = (1 - r..r).flat_map(move |dy| {
        let y = centre.y + dy;
        [CellXY::new(centre.x - r, y), CellXY::new(centre.x + r, y)]
    });
    rows.chain(columns).take(if r == 0 && !centre_twice {
        1
    } else {
        usize::MAX
    })
}

/// The start area's side (S-0009 claim 18: 8 × 8 cells).
const START_AREA: i32 = 8; // spec: S-0009 Constants (random start clear area 8 × 8)

/// Which cells of the map are clear for a start area (S-0009 claim 18), as
/// prefix sums of the cells that are not, so that an 8 × 8 block is tested
/// at once. Built once per start list from the cells as they stand.
pub struct StartAreas {
    side: i32,
    /// Prefix sums over the coordinate square of the cells that are not
    /// clear, (side + 1)² entries.
    blocked: Vec<u32>,
}

impl StartAreas {
    /// The clear cells of `w` as they stand: a legal cell is clear when it
    /// passes the class rule (S-0211 claim 10) for class *track* with
    /// movement zone *normal*, a bridge cell judged on its deck, and its
    /// occupancy record (S-0209), the deck's for a bridge cell, is empty.
    /// Every other cell is clear (S-0009 claim 44).
    pub fn new(w: &World) -> Self {
        let r = w.rules_arc();
        let side = i32::from(w.cells.footprint().coordinate_side());
        let n = (side + 1) as usize;
        let mut blocked = vec![0u32; n * n];
        for y in 0..side {
            let mut row = 0u32;
            for x in 0..side {
                let c = CellXY::new(x, y);
                let clear = match w.cells.idx(c) {
                    None => true,
                    Some(i) => {
                        let deck = w.cells.deck[i];
                        let layer = if deck { Layer::Deck } else { Layer::Ground };
                        // spec: S-0009 claim 18 (clear: the class rule for track, zone normal, a bridge cell on its deck; an empty occupancy record)
                        crate::passability::enterable_by_class(
                            &r,
                            w,
                            c,
                            Some(LocomotionClass::Track),
                            MovementZone::Normal,
                            deck,
                        ) && w.cells.occ(c, layer).is_some_and(|o| o.empty())
                    }
                };
                row += u32::from(!clear);
                let above = blocked[y as usize * n + x as usize + 1];
                blocked[(y as usize + 1) * n + x as usize + 1] = above + row;
            }
        }
        Self { side, blocked }
    }

    fn sum(&self, x: i32, y: i32) -> u32 {
        let n = (self.side + 1) as usize;
        let x = x.clamp(0, self.side) as usize;
        let y = y.clamp(0, self.side) as usize;
        self.blocked[y * n + x]
    }

    /// Whether every cell of the start area with corner `c` is clear: the
    /// cells (x + i, y + j), i, j = 0 … 7 (S-0009 claim 18).
    pub fn clear(&self, c: CellXY) -> bool {
        let (x0, y0) = (c.x, c.y);
        let (x1, y1) = (c.x + START_AREA, c.y + START_AREA);
        let blocked = self.sum(x1, y1) + self.sum(x0, y0) - self.sum(x0, y1) - self.sum(x1, y0);
        blocked == 0
    }
}

/// The start-cell variant of the nearby-cell search (S-0009 claim 18): the
/// rings, scan order, 24-cell limit, visibility test and ring cut-off of
/// S-0212 claim 25 around `centre`, with no reach region, no deck mode, no
/// height condition, no further test and no reference cell. A cell
/// qualifies when it is usable (the height-aware test of S-0009 claim 4)
/// and its start area is clear. The result is the preferred cell at
/// position (t mod n), t the tick number. No draw is taken.
pub fn start_cell(w: &World, areas: &StartAreas, centre: CellXY) -> Option<CellXY> {
    // spec: S-0009 claim 18 (a usable corner, height-aware, and a clear start area)
    choose_nearby(w, centre, false, None, |c| {
        w.cells.usable(c) && areas.clear(c)
    })
}

/// The units considered for claim 19's (i), in listing order: those listed
/// in layer `layer` of the cell ahead `ahead`; when it lists none, the
/// first unit of the 5 × 5 block around it whose locomotion heads to the
/// cell ahead, with the objects listed after it in its cell layer (S-0212
/// claim 19).
fn considered(w: &World, ahead: CellXY, layer: Layer) -> &[ObjectId] {
    let listed = w.cells.list(ahead, layer);
    if !listed.is_empty() {
        return listed;
    }
    // spec: S-0212 claim 19 (H: the cell ahead's height level, plus 4 when its deck was the layer read)
    let h = level(w, ahead) + if layer == Layer::Deck { 4 } else { 0 };
    // spec: S-0212 claim 19 (Q at world height H × 104 leptons); S-0511 F2 (104 leptons a level)
    let z = h * 104;
    // spec: S-0212 claim 19 (the block's rows by increasing y, each by increasing x)
    for y in ahead.y - 2..=ahead.y + 2 {
        for x in ahead.x - 2..=ahead.x + 2 {
            let c = CellXY::new(x, y);
            // spec: S-0212 claim 19 (a bridge cell whose height level differs from H by more than 2 is examined on its deck, every other cell on its ground)
            let l = if is_bridge(w, c) && (level(w, c) - h).abs() > 2 {
                Layer::Deck
            } else {
                Layer::Ground
            };
            let list = w.cells.list(c, l);
            // spec: S-0212 claim 19 (the first unit, in listing order, whose locomotion heads to Q by S-0511 claim 11's test with the cell ahead; an object that is not a unit and the locomotion kinds that test never counts are never found; the blocked unit itself can be)
            if let Some(i) = list
                .iter()
                .position(|&id| crate::bridges::blow::heads_to(w, id, ahead, z))
            {
                // spec: S-0212 claim 19 (it is considered with the objects listed after it in the same cell layer)
                return &list[i..];
            }
        }
    }
    // spec: S-0212 claim 19 (none found: no unit is considered)
    &[]
}

/// The congestion marks of S-0212 claim 19 for a re-path.
fn congestion(w: &World, id: ObjectId, mode: Mode) -> Option<BTreeSet<CellXY>> {
    let o = w.obj(id)?;
    let me = w.rules().unit(o.kind, o.type_index)?;
    let here = o.pos.cell();
    let d = glasnost_num::geom::eight_direction(o.body.value(w.tick));
    let (dx, dy) = STEPS[usize::from(d)];
    let ahead = CellXY::new(here.x + dx, here.y + dy);
    // spec: S-0212 claim 19 (the cell ahead's deck when it is a bridge cell and the blocked unit is on a deck or the height levels of its own cell and of the cell ahead differ by more than 3, either way; its ground otherwise; the search pair's level plays no part)
    let ahead_layer = if is_bridge(w, ahead)
        && (o.layer == Layer::Deck || (level(w, here) - level(w, ahead)).abs() > 3)
    {
        Layer::Deck
    } else {
        Layer::Ground
    };
    let mut counts: BTreeMap<CellXY, u32> = BTreeMap::new();
    let mut from_paths = 0;
    for &oid in considered(w, ahead, ahead_layer) {
        let Some(u) = w.obj(oid) else { continue };
        if !matches!(u.kind, Kind::Vehicle | Kind::Infantry) {
            continue;
        }
        let ut = w.rules().unit(u.kind, u.type_index);
        // spec: S-0212 claim 19 (mode 1: another type, lower speed number, inside the usable area)
        let other_type = u.type_index != o.type_index || u.kind != o.kind;
        let slower = ut.is_some_and(|t| t.speed < me.speed);
        let ok_mode = match mode {
            // spec: S-0212 claim 19 (mode 2: any vehicle or infantry unit)
            Mode::Avoid => true,
            // spec: S-0212 claim 19 (mode 1: another type, lower speed number, inside the usable area)
            _ => other_type && slower && w.cells.usable(u.pos.cell()),
        };
        // spec: S-0212 claim 19 (a vehicle needs two stored steps, an infantry unit three)
        let need = if u.kind == Kind::Vehicle { 2 } else { 3 };
        if !ok_mode || u.path.steps.len() < need {
            continue;
        }
        // spec: S-0212 claim 19 (i: the cells its remaining stored steps lead through, after the cell it moves into)
        let moving = has_speed(u);
        let mut c = heading_from(w, u, moving).unwrap_or(u.pos.cell());
        // A unit at rest moves into the cell of its first stored step, so its
        // remaining steps are the ones after that step (claim 8's heading cell).
        let skip = usize::from(!moving);
        for &s in u.path.steps.iter().skip(skip).take(STORED) {
            let (sx, sy) = STEPS[usize::from(s % 8)]; // spec: S-0212 Terms (step directions 0 to 7)
            c = CellXY::new(c.x + sx, c.y + sy);
            *counts.entry(c).or_insert(0) += 1;
            from_paths += 1;
        }
    }
    if mode == Mode::Blocked && from_paths == 0 {
        // spec: S-0212 claim 19 (mode 1 with no cell from (i): the search runs as mode 0)
        return None;
    }
    let ground_record = w.rules().quirks.path_congestion_ground_record;
    // spec: S-0212 claim 19 (ii: occupied cells of the 5 × 5 block around the cell ahead, but the unit's own)
    for yy in -2..=2 {
        for xx in -2..=2 {
            let c = CellXY::new(ahead.x + xx, ahead.y + yy);
            if c == here {
                continue;
            }
            let record = if !ground_record && is_bridge(w, c) {
                // spec: S-0212 Edge cases (quirks.path_congestion_ground_record off: a bridge cell of the block reads the record of the layer read in the cell ahead)
                ahead_layer
            } else {
                // spec: S-0212 claim 19 (ii: occupied when the occupancy record of its ground layer is not empty as a whole; the deck record is not read)
                Layer::Ground
            };
            if w.cells.occ(c, record).is_some_and(|r| !r.empty()) {
                *counts.entry(c).or_insert(0) += 1;
            }
        }
    }
    // spec: S-0212 claim 19 (iii: the cell ahead itself)
    *counts.entry(ahead).or_insert(0) += 1;
    let toggle = w.rules().quirks.path_congestion_toggle;
    Some(
        counts
            .into_iter()
            // spec: S-0212 claim 19 (marked when exactly one of: marked before, odd count; switch off: count ≥ 1)
            .filter(|&(_, n)| if toggle { n % 2 == 1 } else { n >= 1 })
            .map(|(c, _)| c)
            .collect(),
    )
}

/// The coarse end cell of `c` (S-0212 claim 13b): the cell itself, except
/// for a bridge cell `c` read as on its deck (a start on a deck, a
/// destination that is a bridge cell), whose coarse end cell lies at an end
/// of the bridge on the same lane, by the table of claim 13b.
pub fn coarse_end(w: &World, c: CellXY, deck: bool) -> CellXY {
    if !deck || !is_bridge(w, c) {
        return c;
    }
    // spec: S-0212 claim 13b (the bridge's link: the first in creation order that X lies within 2 cells of)
    match crate::bridges::link_within(w, c, 2) {
        Some(l) => {
            // spec: S-0212 claim 13b (the lane cells: the two end cells moved by X's signed side offset o across the line)
            let o = l.side(c);
            let shift = |e: CellXY| {
                if l.along_x {
                    CellXY::new(e.x, e.y + o)
                } else {
                    CellXY::new(e.x + o, e.y)
                }
            };
            let (lane1, lane2) = (shift(l.first), shift(l.second));
            if l.enabled {
                let d = |e: CellXY| {
                    let (dx, dy) = (i64::from(e.x - c.x), i64::from(e.y - c.y));
                    // spec: S-0212 claim 13b (the table square root of the squared distance in cells, truncated to a whole number)
                    root_floor((dx * dx + dy * dy) as u64, true, w.rules().mode)
                };
                // spec: S-0212 claim 13b (found, enabled: the nearer lane cell; the second end's on equal distances)
                if d(lane1) < d(lane2) { lane1 } else { lane2 }
            } else {
                let y = crate::bridges::first_off_bridge(w, c, l.along_x);
                // spec: S-0212 claim 13b (found, not enabled: the second end's lane cell when Y meets the bridge-end condition, the first end's otherwise)
                if y.is_some_and(|y| crate::bridges::end_condition(w, y)) {
                    lane2
                } else {
                    lane1
                }
            }
        }
        None => {
            let ends = crate::bridges::ends(w, c);
            let inside: Vec<CellXY> = ends
                .iter()
                .flatten()
                .copied()
                .filter(|&e| w.cells.usable(e))
                .collect();
            let dist = |e: CellXY| (e.x - c.x).abs().max((e.y - c.y).abs());
            // spec: S-0212 claim 13b (none found: the nearer bridge end inside the usable area, the first on equal distance; neither: X itself, departure D6)
            let mut best: Option<CellXY> = None;
            for e in inside {
                if best.is_none_or(|b| dist(e) < dist(b)) {
                    best = Some(e);
                }
            }
            best.unwrap_or(c)
        }
    }
}

/// The anchor of the bridge cell `x` for sector `s` (S-0212 F8): the first
/// of x's first bridge end, the two cells beside it across the bridge's
/// axis, x's second bridge end and the two cells beside that, that lies
/// inside the usable area with level-0 sector `s`.
fn anchor(w: &World, x: CellXY, s: u32) -> Option<CellXY> {
    let level0 = w.regions.sectors.levels.first()?;
    // spec: S-0212 F8 (along cell x: east end, south of it, north of it, west end, south, north; along cell y: south end, west, east, north end, west, east)
    let beside: [(i32, i32); 3] = match w.cells.axis(x) {
        crate::cells::Axis::X => [(0, 0), (0, 1), (0, -1)],
        crate::cells::Axis::Y => [(0, 0), (-1, 0), (1, 0)],
        crate::cells::Axis::None => return None,
    };
    crate::bridges::ends(w, x)
        .iter()
        .flatten()
        .flat_map(|e| {
            beside
                .iter()
                .map(move |&(dx, dy)| CellXY::new(e.x + dx, e.y + dy))
        })
        .find(|&c| w.cells.usable(c) && level0.sector(w, c) == s)
}

/// The estimate test of S-0212 claim 24 for adopting `found` in place of
/// the destination `dest`: the coarse estimate E is at most their
/// Chebyshev distance plus 6 cells.
fn estimate_ok(
    w: &World,
    id: ObjectId,
    u: &crate::rules::UnitRules,
    found: CellXY,
    dest: CellXY,
) -> bool {
    // spec: S-0212 claim 24 (E for the unit's own zone; zone normal for a subterranean unit whose destination passes the further test)
    let zone = if u.zone == MovementZone::Subterranean && burrow_ok(w, dest) {
        MovementZone::Normal
    } else {
        u.zone
    };
    let direct = (found.x - dest.x).abs().max((found.y - dest.y).abs());
    // spec: S-0212 claim 24 (adopted when E ≤ Chebyshev distance + 6; not when the coarse search fails)
    coarse_estimate_layers(
        w,
        zone,
        found,
        true,
        dest,
        true,
        // spec: S-0212 claim 24 (Q-1975: the coarse search adds the threat term as a path computation's does: the unit's own coefficient and its owner's records, the zone alone changing for a subterranean unit)
        corridor::threat_of(w, id),
    )
    .is_some_and(|e| e <= direct + 6) // spec: S-0212 Constants (substitution detour allowance 6 cells)
}

/// The coarse estimate E of S-0212 claim 24 and F8 from `found` to `dest`
/// for movement zone `zone`, in cells; `None` when the coarse search fails.
/// The regions must be up to date ([`regions::ensure`]).
pub fn coarse_estimate(w: &World, zone: MovementZone, found: CellXY, dest: CellXY) -> Option<i32> {
    // spec: S-0212 claim 13b (the found cell counts as on a bridge deck when it is a bridge cell)
    coarse_estimate_layers(w, zone, found, true, dest, true, None)
}

/// [`coarse_estimate`] with each end read on its deck (`found_deck`,
/// `dest_deck`) or on the ground: a bridge cell read on the ground is its
/// own coarse end cell (S-0212 claim 13b); `threat` is the threat term of the
/// coarse search (claim 24, `None` for none); the legs of F8 follow the bridge
/// cells as before.
pub fn coarse_estimate_layers(
    w: &World,
    zone: MovementZone,
    found: CellXY,
    found_deck: bool,
    dest: CellXY,
    dest_deck: bool,
    threat: Option<corridor::Threat>,
) -> Option<i32> {
    // spec: S-0212 claim 13b (a bridge cell read as on its deck has its coarse end cell at a bridge end; any other cell is its own)
    let found_end = coarse_end(w, found, found_deck);
    let dest_end = coarse_end(w, dest, dest_deck);
    // spec: S-0212 claim 24 (the coarse search alone, between the coarse end cells; when it fails the cell is not adopted; the threat term of `threat` as in a path computation, F5)
    let chains = corridor::coarse_why_arc(
        w,
        &w.regions.sectors,
        zone,
        found_end,
        dest_end,
        &Default::default(),
        threat,
    )
    .ok()?;
    let chain = &chains[0];
    let n = chain.len() as i32;
    let cheb = |a: CellXY, b: CellXY| (a.x - b.x).abs().max((a.y - b.y).abs());
    let direct = cheb(found, dest);
    let link3 = |c: CellXY| crate::bridges::link_within(w, c, 3); // spec: S-0212 Constants (lane reach for the same-bridge test: 3 cells)
    // spec: S-0212 F8 (both bridge cells of one bridge: the first link within 3 cells is the same for both; E is the Chebyshev distance alone)
    if is_bridge(w, found)
        && is_bridge(w, dest)
        && link3(found).is_some()
        && link3(found) == link3(dest)
    {
        return Some(direct);
    }
    let s = |k: i32| chain.get((k - 1) as usize).copied();
    // A leg: the Chebyshev distance from x to its anchor for the first
    // sector that has one, else to its coarse end cell.
    let leg = |x: CellXY, first: Option<u32>, then: Option<u32>, end: CellXY| -> i32 {
        let a = first
            .and_then(|t| anchor(w, x, t))
            .or_else(|| then.and_then(|t| anchor(w, x, t)))
            .unwrap_or(end);
        cheb(x, a)
    };
    let mut legs = 0;
    if is_bridge(w, dest) {
        // spec: S-0212 F8 (destination leg: its anchor for sₙ₋₁ when n ≥ 4, for sₙ when n < 4; then for sₙ; then its coarse end cell)
        let first = if n >= 4 { s(n - 1) } else { s(n) };
        legs += leg(dest, first, s(n), dest_end);
    }
    if is_bridge(w, found) {
        // spec: S-0212 F8 (found-cell leg: its anchor for s₂ when n ≥ 4, for s₁ when n < 4; then for s₁; then its coarse end cell)
        let first = if n >= 4 { s(2) } else { s(1) };
        legs += leg(found, first, s(1), found_end);
    }
    // spec: S-0212 claim 24 (E = max(Chebyshev distance, 2n − 2 + legs))
    Some(direct.max(2 * n - 2 + legs))
}

/// The cell searches of a fresh path computation with the corridor (S-0212
/// claims 13 and 14) for unit `id` from its cell to `to`, before
/// straightening. The regions must be up to date ([`regions::ensure`]).
pub fn corridor_find(w: &World, id: ObjectId, to: CellXY) -> Option<Vec<u8>> {
    let o = w.obj(id)?;
    let u = w.rules().unit(o.kind, o.type_index)?;
    let from = o.pos.cell();
    let req = Request {
        unit: id,
        from,
        to,
        mode: Mode::Fresh,
        congested: BTreeSet::new(),
        avoided: BTreeSet::new(),
    };
    // spec: S-0212 claim 13 (a jumpjet infantry type uses zone infantry for the coarse search)
    let coarse_zone = if o.kind == Kind::Infantry && u.jumpjet {
        MovementZone::Infantry
    } else {
        u.zone
    };
    corridor_search(
        w,
        &req,
        coarse_zone,
        u.zone,
        // spec: S-0212 claim 13b (the start's coarse end cell when the unit is on a bridge deck; the destination's when it is a bridge cell)
        coarse_end(w, from, o.layer == Layer::Deck),
        coarse_end(w, to, true),
    )
}

/// The searches of one path computation with the corridor (S-0212 claim
/// 13, the table of searches): the coarse search, a cell search inside the
/// corridor, and up to 5 cell searches with retries.
fn corridor_search(
    w: &World,
    req: &Request,
    coarse_zone: MovementZone,
    own_zone: MovementZone,
    start_end: CellXY,
    dest_end: CellXY,
) -> Option<Vec<u8>> {
    // Enable outcome caching lazily only if search #1 fails and a retry runs.
    let found = corridor_searches(w, req, coarse_zone, own_zone, start_end, dest_end);
    w.scratch.borrow_mut().end_computation();
    found
}

/// [`corridor_search`]'s searches.
fn corridor_searches(
    w: &World,
    req: &Request,
    coarse_zone: MovementZone,
    own_zone: MovementZone,
    start_end: CellXY,
    dest_end: CellXY,
) -> Option<Vec<u8>> {
    let secs = &w.regions.sectors;
    let mut closed: corridor::Closed = Default::default();
    let mut progress = req.from;
    let mut searches = 0;
    let mut first = true;
    loop {
        // spec: S-0212 claim 13 and F5 (the coarse search adds the threat term of the unit's owner's records when its coefficient exceeds the binary64 value nearest 0.00001)
        let threat = corridor::threat_of(w, req.unit);
        let chains = match corridor::coarse_why_arc(
            w,
            secs,
            coarse_zone,
            start_end,
            dest_end,
            &closed,
            threat,
        ) {
            Ok(c) => c,
            Err(why) => {
                // spec: S-0212 claim 13 (a first coarse search that fails: one cell search without a corridor, final)
                if first {
                    return search(w, req, None, &mut progress);
                }
                // spec: S-0212 claim 13 and Edge cases (quirks.corridor_retry_no_fallback off: a failed repeated coarse search is followed by one cell search without a corridor, final; a retry is made only after fewer than 5 cell searches, so it is at most the 5th; departure D2's chain-length failure fails the computation whatever the switch)
                if !w.rules().quirks.corridor_retry_no_fallback
                    && why != corridor::CoarseFail::ChainLength
                {
                    return search(w, req, None, &mut progress);
                }
                // spec: S-0212 claim 13 and Edge cases (quirks.corridor_retry_no_fallback on: a repeated coarse search that fails fails the computation)
                return None;
            }
        };
        first = false;
        searches += 1;
        let level0 = secs.levels.first()?;
        let filter = CorridorView {
            level0,
            chain: &chains[0],
        };
        // spec: S-0212 claim 13 (a cell search inside the corridor; a found path is the result)
        if let Some(p) = search(w, req, Some(&filter), &mut progress) {
            return Some(p);
        }
        // spec: S-0212 claim 13 (at most 5 cell searches per path computation)
        if searches >= 5 {
            return None;
        }
        // Enable retry outcome caching once search #1 fails.
        if searches == 1 {
            w.scratch.borrow_mut().begin_computation(w.cells.grid.len());
        }
        let mut abandoned = false;
        // spec: S-0212 claim 13 (the retry table applies at each level; the free part uses the unit's own zone, claim 13a)
        for (l, chain) in chains.iter().enumerate() {
            if !corridor::retry(
                w,
                secs,
                req.unit,
                own_zone,
                l,
                progress,
                chain,
                &mut closed[l],
            ) {
                abandoned = true;
            }
        }
        if abandoned {
            // spec: S-0212 claim 13 (a corridor abandoned at some level: one cell search without a corridor, final, which counts towards the 5)
            return search(w, req, None, &mut progress);
        }
    }
}

/// A path computation for a unit (S-0212 claims 6, 20, 24): the gate,
/// destination substitution, the search, flattening and storage. With the
/// movement trace on, it is recorded ([`crate::trace`]).
pub fn compute(w: &mut World, id: ObjectId, mode: Mode) -> Search {
    compute_at(w, id, mode, None)
}

/// [`compute`] with the search starting at cell `from` instead of the
/// unit's own cell: a train's recomputation as its last stored step begins
/// starts where that step leads (S-0212 claim 20).
pub fn compute_from(w: &mut World, id: ObjectId, mode: Mode, from: CellXY) -> Search {
    compute_at(w, id, mode, Some(from))
}

/// [`compute`] from `start`, else from the unit's cell.
fn compute_at(w: &mut World, id: ObjectId, mode: Mode, start: Option<CellXY>) -> Search {
    if !crate::trace::on(w) {
        return compute_untraced(w, id, mode, start);
    }
    let from = start.or_else(|| w.obj(id).map(|o| o.pos.cell()));
    crate::trace::begin_search(w);
    let result = compute_untraced(w, id, mode, start);
    let noted = crate::trace::pending(w);
    let (steps, to) = match (result, w.obj(id)) {
        (Search::Found, Some(o)) => (o.path.steps.clone(), o.path.for_goal),
        _ => (Vec::new(), None),
    };
    crate::trace::record(w, id, || crate::trace::What::Search {
        asked: mode,
        mode: noted.mode,
        from: from.unwrap_or(CellXY::new(0, 0)),
        goal: noted.goal,
        to,
        congested: noted.congested,
        corridor: noted.corridor,
        searches: noted.searches,
        result,
        steps,
    });
    result
}

/// [`compute`] without the trace, from `start` else the unit's cell.
fn compute_untraced(w: &mut World, id: ObjectId, mode: Mode, start: Option<CellXY>) -> Search {
    let res = compute_tried(w, id, mode, start);
    if res == Search::Found
        && let Some(ob) = w.obj_mut(id)
    {
        // design: C7-P6 hold (a path found ends the hold)
        ob.path.held_for = None;
    }
    res
}

/// [`compute_untraced`]'s computation, with C7 part 4's second try.
fn compute_tried(w: &mut World, id: ObjectId, mode: Mode, start: Option<CellXY>) -> Search {
    let res = compute_once(w, id, mode, start);
    if res == Search::Found || w.rules().quirks.unreachable_move_dropped {
        return res;
    }
    // design: C7-P6 hold (a move held for units in its way keeps its destination: the nearest reachable cell is for a destination the unit cannot reach)
    if res == Search::SearchFailed && holds(w, id) {
        return res;
    }
    // design: C7-P4 nearest reachable cell and S50 (a search for the unit's own cell, S-0207 claim 31's own-cell search, fails by S-0212 claim 12 and not for want of reach: it makes no second try, which would replace a destination the search did not look for)
    if w.obj(id)
        .is_some_and(|o| search_goal(w, id) == Some(o.pos.cell()))
    {
        return res;
    }
    // design: C7-P4 nearest reachable cell (a failed move tries once more towards the nearest cell the unit can stand on in its own reach region; one try, as the new destination is reachable)
    let Some(c) = reachable_near(w, id) else {
        return res;
    };
    if let Some(ob) = w.obj_mut(id) {
        ob.dest = Some(Target::Cell(c));
    }
    compute_once(w, id, mode, start)
}

/// How far round a move's destination [`reachable_near`] looks, in rings.
// nocite: design: C7-P4 nearest reachable cell (our choice: two of the group spread's looks)
pub const NEAR_RADIUS: i32 = 12;

/// The expansions a search that keeps off stalled units' cells may make
/// (`quirks.path_through_stalled_blockers` off).
// nocite: design: C7-P4 stalled blockers (our choice: a detour near the stall, a sixteenth of the search limit of S-0212 claim 12)
pub const DETOUR_EXPANSIONS: u32 = 4096;

/// The nearest cell to a moving unit's destination cell that the unit can
/// stand on in its own reach region, for a move whose computation failed
/// (`quirks.unreachable_move_dropped` off; our design, C7 part 4): the
/// first ring round the destination, out to [`NEAR_RADIUS`], with a cell
/// in the map and the usable area, in the unit's reach region, whose entry
/// outcome is clear or a moving blocker and that no other unit of its house
/// has as its destination; of that ring the cell nearest the destination,
/// the first in row order on equal distances. None when the unit is not on
/// a move to a cell, when no ring has such a cell, or when the unit stands
/// as near the destination as that cell. It takes no draw.
pub fn reachable_near(w: &World, id: ObjectId) -> Option<CellXY> {
    let o = w.obj(id)?;
    if o.beh.current != Some(Behaviour::Move) {
        return None;
    }
    let Some(Target::Cell(goal)) = o.dest else {
        return None;
    };
    let u = w.rules().unit(o.kind, o.type_index)?;
    let from = o.pos.cell();
    let own = regions::reach_read(w, from, u.zone, o.layer == Layer::Deck);
    if matches!(own, Reach::OffMap | Reach::None) {
        return None;
    }
    let d2 = |c: CellXY| {
        let dx = i64::from(c.x - goal.x);
        let dy = i64::from(c.y - goal.y);
        dx * dx + dy * dy
    };
    let reference = occupancy::reference_level(w, id);
    let mover = occupancy::Mover::of(w, id)?;
    let taken: BTreeSet<CellXY> = w
        .objects
        .non_terrain_values()
        .filter(|x| x.id != id && x.owner == o.owner)
        .filter_map(|x| match x.dest {
            Some(Target::Cell(c)) => Some(c),
            _ => None,
        })
        .collect();
    for r in 1..=NEAR_RADIUS {
        let mut best: Option<(i64, CellXY)> = None;
        for dy in -r..=r {
            for dx in -r..=r {
                if dx.abs().max(dy.abs()) != r {
                    continue;
                }
                let c = CellXY::new(goal.x + dx, goal.y + dy);
                if w.cells.cell(c).is_none() || !w.cells.usable(c) || taken.contains(&c) {
                    continue;
                }
                if regions::reach_read(w, c, u.zone, true) != own {
                    continue;
                }
                let out = match o.kind {
                    Kind::Infantry => occupancy::infantry_outcome_of(w, &mover, c, reference),
                    _ => occupancy::vehicle_outcome_of(w, &mover, c, reference),
                };
                if !matches!(out, Outcome::Clear | Outcome::MovingBlocker) {
                    continue;
                }
                let d = d2(c);
                if best.is_none_or(|(b, _)| d < b) {
                    best = Some((d, c));
                }
            }
        }
        if let Some((d, c)) = best {
            return (d < d2(from)).then_some(c);
        }
    }
    None
}

/// Whether unit `x` is stalled: a vehicle or infantry unit on the map's
/// ground layer with a destination whose blockage (S-0212 claim 22) has
/// lasted the blockage delay.
fn stalled(w: &World, x: &crate::world::Object) -> bool {
    // design: C7-P4 stalled blockers (stalled: blocked for the blockage delay of S-0212 claim 22, as long as a unit's own wait before mode 2)
    let delay = w.rules().general.blockage_delay;
    x.on_map
        && x.layer == Layer::Ground
        && matches!(x.kind, Kind::Vehicle | Kind::Infantry)
        && x.dest.is_some()
        && x.path
            .blocked_since
            .is_some_and(|b| w.tick.wrapping_sub(b) >= delay)
}

/// The cells a stalled unit `id`'s search keeps off with
/// `quirks.path_through_stalled_blockers` off (our design, C7 part 4): the
/// cells of the other stalled units that wait in a ring. Each stalled unit
/// (`id` among them) waits on the stalled units in the cell it heads for
/// (S-0212 claim 8's heading cell); one that waits on none, or only on units
/// that do not wait in a ring themselves, is in a queue whose head still
/// moves, and is not kept off. What is left after taking such units away
/// until none is left are the units that wait, directly or through others,
/// on units that wait on each other: a deadlock. `id` with no stored path
/// waits on the stalled units round it. Empty unless `id` itself is left,
/// so a stalled unit elsewhere searches as the original does.
pub fn stalled_cells(w: &World, id: ObjectId) -> BTreeSet<CellXY> {
    stalled_ring(w, id)
        .into_iter()
        .filter(|&(u, _)| u != id)
        .map(|(_, c)| c)
        .collect()
}

/// The units of the deadlock [`stalled_cells`] finds for `id`, `id` among
/// them, with their cells; empty unless `id` is in it.
fn stalled_ring(w: &World, id: ObjectId) -> BTreeMap<ObjectId, CellXY> {
    let Some(me) = w.obj(id) else {
        return BTreeMap::new();
    };
    let here = me.pos.cell();
    // The cells `id` waits for, as below.
    let mut mine_buf = [here; 8]; // spec: S-0212 Terms (eight neighbouring step directions)
    let mine: &[CellXY] = match heading_cell(w, id) {
        Some(h) => {
            mine_buf[0] = h;
            &mine_buf[..1]
        }
        None => {
            for (slot, &(dx, dy)) in mine_buf.iter_mut().zip(STEPS.iter()) {
                *slot = CellXY::new(here.x + dx, here.y + dy);
            }
            &mine_buf[..]
        }
    };
    // A listed peer can confirm a hit cheaply. A miss still needs the
    // position scan: a seized hover can retain its heading while unlisted
    // (S-0607 claim 7, S-0502 claim 4, S-0503 claim 14).
    let listed = mine.iter().any(|&cell| {
        let at = |layer| {
            w.cells.list(cell, layer).iter().any(|&u| {
                u != id
                    && w.obj(u)
                        .is_some_and(|x| x.pos.cell() == cell && stalled(w, x))
            })
        };
        at(Layer::Ground) || (is_bridge(w, cell) && at(Layer::Deck))
    });
    let units = w
        .objects
        .iter()
        .filter(|(oid, x)| **oid == id || stalled(w, x))
        .map(|(oid, x)| (*oid, x.pos.cell()));
    // design: C7-P5 tick cost (a unit that waits on no stalled unit is in no deadlock: the graph is not built)
    if !listed && !units.clone().any(|(u, c)| u != id && mine.contains(&c)) {
        return BTreeMap::new();
    }
    let units: BTreeMap<ObjectId, CellXY> = units.collect();
    let mut by_cell: BTreeMap<CellXY, Vec<ObjectId>> = BTreeMap::new();
    for (&u, &c) in &units {
        by_cell.entry(c).or_default().push(u);
    }
    // design: C7-P6 hold (quirks.jammed_move_dropped off: a unit as the hold keeps it, blocked on a move to a cell with no stored path, waits, like `id`, on every neighbour of its cell)
    let hold = !w.rules().quirks.jammed_move_dropped;
    let held = |u: ObjectId| hold && blocked_mover(w, u);
    let waits: BTreeMap<ObjectId, Vec<ObjectId>> = units
        .keys()
        .map(|&u| {
            // The cells it waits for: the one it heads for; for `id` with no
            // stored path (a blocked step discards it before the search),
            // and with the hold for a unit as it keeps one, every neighbour
            // of its cell.
            let cells: Vec<CellXY> = match heading_cell(w, u) {
                Some(h) => vec![h],
                None if u == id || held(u) => STEPS
                    .iter()
                    .map(|&(dx, dy)| CellXY::new(units[&u].x + dx, units[&u].y + dy))
                    .collect(),
                None => Vec::new(),
            };
            let on = cells
                .iter()
                .filter_map(|h| by_cell.get(h))
                .flatten()
                .copied()
                .filter(|&x| x != u)
                .collect();
            (u, on)
        })
        .collect();
    // design: C7-P5 tick cost (the units that wait on none left are taken away one at a time through a count of what each waits on, not by scanning every unit again each round; what is left is the same)
    let mut left: BTreeMap<ObjectId, usize> = waits.iter().map(|(&u, on)| (u, on.len())).collect();
    let mut by: BTreeMap<ObjectId, Vec<ObjectId>> = BTreeMap::new();
    for (&u, on) in &waits {
        for &x in on {
            by.entry(x).or_default().push(u);
        }
    }
    let mut free: Vec<ObjectId> = left
        .iter()
        .filter(|&(_, &n)| n == 0)
        .map(|(&u, _)| u)
        .collect();
    let mut ring: BTreeSet<ObjectId> = units.keys().copied().collect();
    while let Some(x) = free.pop() {
        ring.remove(&x);
        for &u in by.get(&x).into_iter().flatten() {
            if let Some(n) = left.get_mut(&u) {
                *n -= 1;
                if *n == 0 {
                    free.push(u);
                }
            }
        }
    }
    // design: C7-P4 stalled blockers (only a unit in the deadlock, or waiting on it, keeps off it)
    if !ring.contains(&id) {
        return BTreeMap::new();
    }
    ring.iter().map(|&u| (u, units[&u])).collect()
}

/// How far a unit giving way looks for a free cell, in steps.
// nocite: design: C7-P5 yield (our choice: the nearest reachable cell's look of C7-P4)
pub const YIELD_RADIUS: i32 = NEAR_RADIUS;

/// The longest a unit gives way before it resumes its order, in ticks.
// nocite: design: C7-P5 yield (our choice: about a minute of game time, long enough for a group to pass a long passage)
pub const YIELD_WAIT: i32 = 900;

/// The most cells [`shut`] looks at before it gives up.
// nocite: design: C7-P5 yield (our choice: two rooms and a long passage between them, small against a map's open ground)
pub const YIELD_FLOOD: usize = 2048;

/// Whether the cells `wall` names shut `id` off from `goal` (our design, C7
/// part 5): a fill from `id`'s cell and one from `goal`, a step at a time
/// each, in the eight directions through cells of the usable area in
/// `id`'s reach region that are not walls. Some(true) when one of them runs
/// out of cells before they meet, Some(false) when they meet; None when
/// they have looked at [`YIELD_FLOOD`] cells between them, or when `id` is
/// on a deck, outside the usable area or the fills meet a bridge cell (a
/// fill on the ground alone cannot say).
fn shut(
    w: &World,
    id: ObjectId,
    u: &crate::rules::UnitRules,
    wall: &dyn Fn(CellXY) -> bool,
    goal: CellXY,
) -> Option<bool> {
    let o = w.obj(id)?;
    let from = o.pos.cell();
    if o.layer == Layer::Deck || !w.cells.usable(from) {
        return None;
    }
    let own = regions::reach_read(w, from, u.zone, false);
    if matches!(own, Reach::OffMap | Reach::None) {
        return None;
    }
    let mut seen = [BTreeSet::from([from]), BTreeSet::from([goal])];
    let mut front = [vec![from], vec![goal]];
    loop {
        // nocite: design: C7-P5 yield (the fill's two sides, from the unit and from its goal)
        for side in 0..2 {
            let mut next = Vec::new();
            for &c in &front[side] {
                for &(dx, dy) in STEPS.iter() {
                    let n = CellXY::new(c.x + dx, c.y + dy);
                    if seen[1 - side].contains(&n) {
                        return Some(false);
                    }
                    if w.cells.cell(n).is_none()
                        || !w.cells.usable(n)
                        || wall(n)
                        || regions::reach_read(w, n, u.zone, true) != own
                    {
                        continue;
                    }
                    if is_bridge(w, n) {
                        return None;
                    }
                    if seen[side].insert(n) {
                        next.push(n);
                    }
                }
            }
            if next.is_empty() {
                return Some(true);
            }
            if seen[0].len() + seen[1].len() > YIELD_FLOOD {
                return None;
            }
            front[side] = next;
        }
    }
}

/// Whether the deadlock `ring` leaves `id` no way round to `goal` (our
/// design, C7 part 5, yield): whether the cells of the deadlock's units
/// not going `id`'s way ([`goes_with`]) shut it off from `goal`
/// ([`shut`]).
fn shut_in(
    w: &World,
    id: ObjectId,
    u: &crate::rules::UnitRules,
    ring: &BTreeMap<ObjectId, CellXY>,
    goal: CellXY,
) -> bool {
    let Some(h) = heading(w, id) else {
        return false;
    };
    // design: C7-P5 yield (no way round: the deadlock's units not going `id`'s way shut it off from its destination; those going its way move on with it)
    let walls: BTreeSet<CellXY> = ring
        .iter()
        .filter(|&(&x, _)| x != id && !goes_with(w, x, h))
        .map(|(_, &c)| c)
        .collect();
    shut(w, id, u, &|c| walls.contains(&c), goal) == Some(true)
}

/// Whether unit `x` goes the way of the heading `h` (our design, C7 parts 5
/// and 6, yield): its own heading to its destination makes a positive dot
/// product with `h`. Part 5 counted a unit at right angles (a dot product of
/// 0) as going the same way; at a crossing of passages it does not, so of
/// three groups meeting there two would never give way to each other.
fn goes_with(w: &World, x: ObjectId, (hx, hy): (i64, i64)) -> bool {
    // design: C7-P6 three ways (going the same way: a positive dot product of the headings; a unit at right angles crosses the way and is not going with it)
    heading(w, x).is_some_and(|(ax, ay)| ax * hx + ay * hy > 0)
}

/// The straight-line heading of a unit to its destination cell, in cells.
fn heading(w: &World, x: ObjectId) -> Option<(i64, i64)> {
    let o = w.obj(x)?;
    let g = goal_cell(w, x)?;
    let c = o.pos.cell();
    Some((i64::from(g.x - c.x), i64::from(g.y - c.y)))
}

/// Settles the deadlock `ring` (from [`stalled_ring`], `id` among its
/// units) that has no way round, with `quirks.deadlock_no_yield` off (our
/// design, C7 part 5, yield). The unit of the deadlock with the lowest
/// object id that is not already giving way has the right of way. The
/// units in play are the deadlock's and every unit of that unit's house
/// on a move to a cell within [`YIELD_RADIUS`] of a unit of the deadlock;
/// of these, every unit of the deadlock not going that unit's way
/// ([`goes_with`]) and every other one whose heading to its destination
/// points against that unit's (a negative dot product) gives way, the
/// others go with it.
/// A unit that gives way gets the nearest free cell off the way of the
/// units it gives way to (the cells of their paths by the original's
/// search, and their own cells) and saves its order to resume
/// ([`yield_turn`]). None when no unit gives way; otherwise whether `id`
/// itself gives way. It takes no draw.
fn give_way(w: &mut World, id: ObjectId, ring: &BTreeMap<ObjectId, CellXY>) -> Option<bool> {
    let free = |w: &World, x: ObjectId| w.obj(x).is_some_and(|o| o.path.yielding.is_none());
    // design: C7-P5 yield (the right of way: the lowest object id, the oldest unit, of the deadlock's units not already giving way)
    let first = ring.keys().copied().find(|&x| free(w, x))?;
    let (hx, hy) = heading(w, first)?;
    let house = w.obj(first)?.owner;
    let moving = |o: &crate::world::Object| {
        o.on_map
            && o.beh.current == Some(Behaviour::Move)
            && matches!(o.dest, Some(Target::Cell(_)))
    };
    // design: C7-P5 yield (the units in play: the deadlock's, and the moving units of the house with the right of way near it, so a whole group gives way or goes)
    let mut play: BTreeSet<ObjectId> = ring.keys().copied().collect();
    for (&x, o) in &w.objects {
        let c = o.pos.cell();
        if o.owner == house
            && o.path.yielding.is_none()
            && moving(o)
            && ring
                .values()
                .any(|r| (r.x - c.x).abs().max((r.y - c.y).abs()) <= YIELD_RADIUS)
        {
            play.insert(x);
        }
    }
    let mut yielders: Vec<ObjectId> = Vec::new();
    let mut winners: Vec<ObjectId> = Vec::new();
    for &x in &play {
        if !free(w, x) {
            continue;
        }
        // design: C7-P6 three ways (a unit of the deadlock that is not going the way of the unit with the right of way gives way, one at right angles among them; a unit near it but not in it gives way only when heading against it, so one crossing the way elsewhere is not stopped)
        let crosses = if ring.contains_key(&x) {
            !goes_with(w, x, (hx, hy))
        } else {
            heading(w, x).is_some_and(|(ax, ay)| ax * hx + ay * hy < 0)
        };
        let against = x != first
            && w.obj(x).is_some_and(|o| {
                o.beh.current == Some(Behaviour::Move) && matches!(o.dest, Some(Target::Cell(_)))
            })
            && crosses;
        // design: C7-P5 yield (the side that gives way: heading against the unit with the right of way)
        if against {
            yielders.push(x);
        } else {
            winners.push(x);
        }
    }
    if yielders.is_empty() {
        return None;
    }
    // design: C7-P5 yield (the way kept free: the cells of the other side and of their paths by the original's search)
    let mut lane: BTreeSet<CellXY> = BTreeSet::new();
    for &x in &winners {
        let Some(o) = w.obj(x) else { continue };
        let from = o.pos.cell();
        lane.insert(from);
        let Some(to) = goal_cell(w, x) else { continue };
        let req = Request {
            unit: x,
            from,
            to,
            mode: Mode::Fresh,
            congested: BTreeSet::new(),
            avoided: BTreeSet::new(),
        };
        let mut c = from;
        for d in S0212.find(w, &req).unwrap_or_default() {
            let (sx, sy) = STEPS[usize::from(d % 8)]; // spec: S-0212 Terms (step directions 0 to 7)
            c = CellXY::new(c.x + sx, c.y + sy);
            lane.insert(c);
        }
    }
    let walls: BTreeSet<CellXY> = winners
        .iter()
        .filter_map(|&x| w.obj(x).map(|o| o.pos.cell()))
        .collect();
    let mut reserved: BTreeSet<CellXY> = BTreeSet::new();
    let mut gives = false;
    let mut any = false;
    for &y in &yielders {
        let Some(refuge) = refuge(w, y, &lane, &walls, &reserved) else {
            continue;
        };
        reserved.insert(refuge);
        let Some(o) = w.obj(y) else { continue };
        let Some(resume) = o.dest else { continue };
        start_yield(w, y, resume, refuge, &winners);
        gives |= y == id;
        any = true;
    }
    any.then_some(gives)
}

fn start_yield(w: &mut World, id: ObjectId, resume: Target, refuge: CellXY, to: &[ObjectId]) {
    let t = w.tick;
    if let Some(ob) = w.obj_mut(id) {
        ob.path.yielding = Some(Yield {
            resume,
            to: to.to_vec(),
            since: t,
        });
        // design: C7-P5 yield (a unit that gives way is no longer stalled and searches for its free cell at once)
        ob.path.blocked_since = None;
        ob.path.steps.clear();
        ob.path.retry_at = t;
    }
    crate::econ::assign_destination(w, id, Some(Target::Cell(refuge)));
    crate::trace::record(w, id, || crate::trace::What::GaveWay {
        refuge,
        to: to.first().copied(),
    });
}

/// The free cell a unit `y` giving way goes to (our design, C7 part 5,
/// yield): the nearest cell in steps, out to [`YIELD_RADIUS`], reached
/// through cells of its own reach region that hold nothing it may not pass
/// (a moving unit aside) and none of `walls`, that is not on `lane`, not
/// `reserved`, no other unit of its house's destination, and whose entry
/// is clear; the first found in step order. None when there is none.
fn refuge(
    w: &World,
    y: ObjectId,
    lane: &BTreeSet<CellXY>,
    walls: &BTreeSet<CellXY>,
    reserved: &BTreeSet<CellXY>,
) -> Option<CellXY> {
    let o = w.obj(y)?;
    let u = w.rules().unit(o.kind, o.type_index)?;
    let from = o.pos.cell();
    let own = regions::reach_read(w, from, u.zone, o.layer == Layer::Deck);
    if matches!(own, Reach::OffMap | Reach::None) {
        return None;
    }
    let reference = occupancy::reference_level(w, y);
    let mover = occupancy::Mover::of(w, y)?;
    let taken: BTreeSet<CellXY> = w
        .objects
        .non_terrain_values()
        .filter(|p| p.id != y && p.owner == o.owner)
        .filter_map(|p| match p.dest {
            Some(Target::Cell(c)) => Some(c),
            _ => None,
        })
        .collect();
    let hover_margin = o.hover.is_some() && !w.rules().quirks.crossing_tracks_unchecked;
    let touches_lane = |n: CellXY| {
        STEPS
            .iter()
            .any(|&(sx, sy)| lane.contains(&CellXY::new(n.x + sx, n.y + sy)))
    };
    let mut fallback = None;
    let mut seen: BTreeSet<CellXY> = BTreeSet::from([from]);
    let mut frontier = vec![from];
    for _ in 0..YIELD_RADIUS {
        let mut next = Vec::new();
        for &c in &frontier {
            for &(dx, dy) in STEPS.iter() {
                let n = CellXY::new(c.x + dx, c.y + dy);
                if !seen.insert(n) {
                    continue;
                }
                if w.cells.cell(n).is_none()
                    || !w.cells.usable(n)
                    || walls.contains(&n)
                    || regions::reach_read(w, n, u.zone, true) != own
                {
                    continue;
                }
                let out = match o.kind {
                    Kind::Infantry => occupancy::infantry_outcome_of(w, &mover, n, reference),
                    _ => occupancy::vehicle_outcome_of(w, &mover, n, reference),
                };
                match out {
                    Outcome::Clear => {
                        if !lane.contains(&n) && !reserved.contains(&n) && !taken.contains(&n) {
                            // design: C7-P5 / C7-P7, S-0503 claim 7. A hovercraft
                            // arrives without snap up to 104 leptons short of a
                            // cell's centre, which leaves it within 2 * VEHICLE
                            // (176) leptons of an adjacent lane cell's centre.
                            // Prefer a refuge not touching the lane so the winner
                            // can pass clear.
                            if !hover_margin || !touches_lane(n) {
                                return Some(n);
                            }
                            fallback.get_or_insert(n);
                        }
                        next.push(n);
                    }
                    Outcome::MovingBlocker => next.push(n),
                    _ => {}
                }
            }
        }
        frontier = next;
    }
    fallback
}

/// A unit giving way (C7 part 5, yield) resumes its order once every unit
/// it gives way to has no destination, has left the map or has passed it
/// (stands ahead of it on its own heading to its destination), or after
/// [`YIELD_WAIT`] ticks: the saved destination again, with a move started
/// as a move order starts it. Called in each unit's own turn before its
/// movement.
pub fn yield_turn(w: &mut World, id: ObjectId) {
    let Some(o) = w.obj(id) else { return };
    let Some(y) = o.path.yielding.clone() else {
        return;
    };
    if !o.on_map {
        return;
    }
    // design: C7-P5 yield (released when every unit of the other side has arrived, gone or passed it, ahead of it on its own heading, or after the longest wait)
    let here = o.pos.cell();
    let passed = y.to.iter().all(|&x| {
        w.obj(x).is_none_or(|p| {
            let c = p.pos.cell();
            !p.on_map
                || p.dest.is_none()
                || heading(w, x).is_some_and(|(hx, hy)| {
                    i64::from(c.x - here.x) * hx + i64::from(c.y - here.y) * hy > 0
                })
        })
    });
    if !passed && w.tick.wrapping_sub(y.since) < YIELD_WAIT {
        return;
    }
    let stale = w.rules().quirks.stale_suspended_revert; // spec: S-0215 Edge cases (quirks.stale_suspended_revert)
    let t = w.tick;
    if let Some(ob) = w.obj_mut(id) {
        ob.path.yielding = None;
        // spec: S-0213 table T3 (g) (as a move order: a mobile actor forgets its guard spot and queued destinations)
        ob.guard_spot = None;
        ob.queued_dests.clear();
        ob.path.steps.clear();
        ob.beh.queue_and_start_at_once(Behaviour::Move, t, stale);
    }
    crate::econ::assign_destination(w, id, Some(y.resume));
    crate::trace::record(w, id, || crate::trace::What::Resumed);
}

/// An order for `id` ends its giving way (C7 part 5, yield): the order
/// replaces the one it would have resumed.
pub fn order_given(w: &mut World, id: ObjectId) {
    // design: C7-P5 yield (a new order, a stop among them, replaces the order a unit giving way would resume)
    if let Some(ob) = w.obj_mut(id) {
        ob.path.yielding = None;
    }
}

/// The longest a unit holds a move whose search failed for units in its
/// way, counted from the start of its blockage, in ticks.
// nocite: design: C7-P6 hold (our choice: the yield's longest wait, so a unit held behind a group that gives way and passes is not given up before that group has passed)
pub const HOLD_WAIT: i32 = YIELD_WAIT;

/// The longest a unit holds a move whose search failed for units in its
/// way while no unit near it gives way, counted from the start of its
/// blockage, in ticks.
// nocite: design: C7-P6 hold (our choice: about twenty seconds of game time, time for the units in the way to stall and a deadlock's yield to start; a hold that sees no yield start by then gives up as the original does)
pub const HOLD_FIRST: i32 = 300;

/// Whether only moving units stand in the way of `id`'s move (our design,
/// C7 part 6, hold): a vehicle or infantry unit on the ground layer, on a
/// move to a cell, for which [`shut`] finds the destination cell reached
/// from the unit's cell when only cells holding a building, a terrain
/// object or another object that is not a unit, a unit with no destination
/// (one standing, which will not move off by itself), or a wall overlay,
/// are walls. A unit in a crowd of standing units so gives up as the
/// original does. False when the destination cell itself holds another
/// unit that stands or is blocked (two units that would swap cells), and
/// when the fills cannot say ([`shut`]'s None), so the unit then gives up
/// as the original does.
fn jammed(w: &World, id: ObjectId) -> bool {
    let Some(o) = w.obj(id) else { return false };
    if !o.on_map
        || o.layer != Layer::Ground
        || !matches!(o.kind, Kind::Vehicle | Kind::Infantry)
        || o.beh.current != Some(Behaviour::Move)
    {
        return false;
    }
    let Some(Target::Cell(goal)) = o.dest else {
        return false;
    };
    let r = w.rules();
    let Some(u) = r.unit(o.kind, o.type_index) else {
        return false;
    };
    // design: C7-P6 hold (not when the destination cell itself holds another unit that stands or is blocked: two units that would swap cells, or one whose cell is taken by a unit that will not leave, gain nothing by waiting where there is a way round, and give up as the original does)
    if w.cells.list(goal, Layer::Ground).iter().any(|&x| {
        x != id
            && w.obj(x)
                .is_some_and(|p| p.kind.is_mobile() && (p.dest.is_none() || blocked_mover(w, x)))
    }) {
        return false;
    }
    // design: C7-P6 hold (only moving units in the way: a fill that passes every unit with a destination and stops at buildings, terrain objects, standing units and walls reaches the destination cell)
    let wall = |c: CellXY| {
        w.cells.list(c, Layer::Ground).iter().any(|&x| {
            x != id
                && w.obj(x)
                    .is_some_and(|p| !p.kind.is_mobile() || p.dest.is_none())
        }) || w.cells.cell(c).is_some_and(|cell| {
            cell.overlay != glasnost_map::NO_OVERLAY
                && r.overlays
                    .get(usize::from(cell.overlay))
                    .is_some_and(|v| v.wall)
        })
    };
    shut(w, id, u, &wall, goal) == Some(false)
}

/// Whether unit `x` is on a move to a cell and blocked: its blockage has
/// begun (S-0212 claim 22). Our design, C7 part 6, hold.
fn blocked_mover(w: &World, x: ObjectId) -> bool {
    w.obj(x).is_some_and(|o| {
        o.beh.current == Some(Behaviour::Move)
            && matches!(o.dest, Some(Target::Cell(_)))
            && o.path.blocked_since.is_some()
    })
}

/// Whether `id`'s failed search is held instead of given up (our design,
/// C7 part 6, hold; `quirks.jammed_move_dropped` off): only moving units
/// stand in its way ([`jammed`]), the failure would give the move up
/// ([`search_gives_up`]) and its blockage has not lasted [`HOLD_FIRST`],
/// or, while a unit within [`YIELD_RADIUS`] of it gives way, [`HOLD_WAIT`].
fn holds(w: &World, id: ObjectId) -> bool {
    let Some(o) = w.obj(id) else { return false };
    // design: C7-P6 hold (only a failure that gives the move up: one that does not takes the original's way, the nearest reachable cell of C7-P4 among it)
    if w.rules().quirks.jammed_move_dropped || !search_gives_up(w, id) {
        return false;
    }
    let blocked = o.path.blocked_since.map_or(0, |b| w.tick.wrapping_sub(b));
    // design: C7-P6 hold (held while blocked for less than the first hold; after it, up to the longest hold, only while a unit within the yield's reach gives way, so a unit waiting behind a yield is not given up before the other side has passed, and one in a crowd no yield settles gives up as the original does)
    let here = o.pos.cell();
    let yield_near = || {
        w.objects.non_terrain_values().any(|p| {
            p.path.yielding.is_some() && p.on_map && {
                let c = p.pos.cell();
                (c.x - here.x).abs().max((c.y - here.y).abs()) <= YIELD_RADIUS
            }
        })
    };
    (blocked < HOLD_FIRST || (blocked < HOLD_WAIT && yield_near())) && jammed(w, id)
}

/// One path computation of [`compute_untraced`], from `start` else the
/// unit's cell.
fn compute_once(w: &mut World, id: ObjectId, mode: Mode, start: Option<CellXY>) -> Search {
    let Some(o) = w.obj(id) else {
        return Search::SearchFailed;
    };
    // The unit as the computation begins, which the computation reads.
    let (kind, type_index, pos, layer, owner) = (o.kind, o.type_index, o.pos, o.layer, o.owner);
    let (has_walk, o_dest, seen) = (o.walk.is_some(), o.dest, o.beh.seen());
    let was_stalled = stalled(w, o);
    let Some(mut goal) = search_goal(w, id) else {
        return Search::SearchFailed;
    };
    crate::trace::note(w, |p| p.goal = Some(goal));
    let r = w.rules_arc();
    let Some(u) = r.unit(kind, type_index) else {
        return Search::SearchFailed;
    };
    // spec: S-0212 claim 20 (a train's recomputation starts where the step in progress leads)
    let from = start.unwrap_or_else(|| pos.cell());
    regions::ensure(w);
    let inside = w.cells.usable(from);
    // A unit inside the usable area may not step outside it (S-0211 Terms) and
    // nothing moves the area's edges yet, so a unit has entered the usable
    // area exactly when it stands inside it (S-0212 claim 14).
    let entered = inside;
    // spec: S-0212 claim 14 (the corridor-disabling state: entered, and a train or in retreat; no unit is a loaner or a team member yet)
    let disabling = entered && (u.train || seen == Some(Behaviour::Retreat));
    // spec: S-0212 claim 6 (the gate is skipped for a unit outside the usable area, and in the corridor-disabling state for a legal destination outside it)
    let gate_skipped =
        !inside || (disabling && w.cells.cell(goal).is_some() && !w.cells.usable(goal));
    let on_deck = layer == Layer::Deck;
    // spec: S-0212 claim 6 (the gate compares the reach regions of the unit's cell, read for its deck when the unit is on a bridge deck, and of the destination, read for its deck when it is a bridge cell, for an aircraft as well)
    let gate = |w: &World, goal: CellXY| regions::compare(w, u.zone, from, on_deck, goal, true);
    if !gate_skipped && !gate(w, goal) {
        return Search::GateFailed;
    }
    // spec: S-0212 claim 24 (destination substitution after the gate, not for trains)
    if !u.train {
        let reference = occupancy::reference_level(w, id);
        let out = match kind {
            Kind::Infantry => occupancy::infantry_outcome(w, id, goal, reference),
            _ => occupancy::vehicle_outcome(w, id, goal, reference),
        };
        let holds_building = w
            .cells
            .list(goal, Layer::Ground)
            .iter()
            .any(|&b| w.obj(b).is_some_and(|x| x.kind == Kind::Building));
        let du = {
            let c = Pos::centre(goal, 0);
            let dx = i64::from(pos.x - c.x);
            let dy = i64::from(pos.y - c.y);
            // spec: S-0212 F6a (to the destination centre at world height 0, quirks.substitution_distance_flat_destination)
            let dz = if r.quirks.substitution_distance_flat_destination {
                i64::from(pos.z)
            } else {
                i64::from(pos.z - w.surface_at(c.x, c.y))
            };
            root_floor(
                (dx * dx + dy * dy + dz * dz) as u64,
                r.quirks.table_root_distance,
                r.mode,
            ) as i64
        };
        if out == Outcome::StationaryFriendly && du > i64::from(r.general.close_enough) {
            if let Some(c) = nearby(w, goal, NearbyUse::Substitution { unit: id }) {
                let dx = i64::from(256 * (c.x - goal.x));
                let dy = i64::from(256 * (c.y - goal.y));
                // spec: S-0212 F6b (centre to centre)
                let d = root_floor(
                    (dx * dx + dy * dy) as u64,
                    r.quirks.table_root_distance,
                    r.mode,
                ) as i64;
                // spec: S-0212 claim 24 (adopted when nearer than D_u and the coarse estimate E allows it)
                if d < du && estimate_ok(w, id, u, c, goal) {
                    goal = c;
                }
            }
        } else if out == Outcome::Blocked && holds_building {
            // spec: S-0212 claim 24 (a blocked building cell: the substitute always; none found keeps it, departure D3)
            if let Some(c) = nearby(w, goal, NearbyUse::Substitution { unit: id }) {
                goal = c;
            }
        }
        let walk = has_walk && crate::lift::current_locomotor(w, id) == Some(Locomotor::Walk);
        let searched = search_goal(w, id);
        if walk && searched != Some(goal) {
            // spec: S-0208 claim 26 (r75, Q-3264 and Q-3303: the substitute cell is assigned as the walker's destination, replacing a cell, an object, which it then no longer holds as its destination, or a kept locomotor destination, which the assignment ends; an absorbing building it is to enter included: the contact and a queued or current enter stay) and S-0212 claim 24
            crate::econ::assign_destination(w, id, Some(Target::Cell(goal)));
        } else if !walk
            // spec: S-0212 claim 24 (only an adopted substitute replaces the destination cell) and S-0207 claim 29 (r92: a driver's searched cell is its installed point's, which can differ from its destination cell, as for the exit point of S-0417 claim 5, without any substitution)
            && searched != Some(goal)
            && let Some(Target::Cell(d)) = o_dest
            && d != goal
            && let Some(ob) = w.obj_mut(id)
        {
            // spec: S-0212 claim 24 and departure D3 (the adopted cell replaces the unit's destination cell, so arrival is judged against it)
            ob.dest = Some(Target::Cell(goal));
            // spec: S-0402 claim 10a (A chrono miner: an adopted substitute is a destination given while the miner holds contact, a qualified docking assignment, S-0207 claims 27 and 28)
            crate::refresh::adopted(w, id, o_dest);
        }
    }
    let marks = match mode {
        Mode::Fresh => None,
        _ => congestion(w, id, mode),
    };
    // spec: S-0212 claim 19 (mode 1 runs as mode 0 only when (i) counts no cell; an empty mark set of an even-counted mode-1 search stays mode 1)
    let mode = if mode == Mode::Blocked && marks.is_none() {
        Mode::Fresh
    } else {
        mode
    };
    let congested = marks.unwrap_or_default();
    crate::trace::note(w, |p| {
        p.mode = Some(mode);
        p.congested = congested.iter().copied().collect();
    });
    let req = Request {
        unit: id,
        from,
        to: goal,
        mode,
        congested: congested.clone(),
        avoided: BTreeSet::new(),
    };
    // design: C7-P4 stalled blockers (a stalled unit's computation first looks for a way that keeps off the cells of stalled units in a deadlock, without a corridor, since the corridor reads terrain only; the computation's own searches follow when it finds none)
    let ring = if !r.quirks.path_through_stalled_blockers && was_stalled {
        stalled_ring(w, id)
    } else {
        BTreeMap::new()
    };
    let avoided: BTreeSet<CellXY> = ring
        .iter()
        .filter(|&(&x, _)| x != id)
        .map(|(_, &c)| c)
        .collect();
    let detour = if avoided.is_empty() {
        None
    } else {
        S0212.find(
            w,
            &Request {
                avoided,
                ..req.clone()
            },
        )
    };
    // design: C7-P5 yield (quirks.deadlock_no_yield off: a deadlock with no way round, no detour found, has one side give way; a unit of the side that gives way searches again for its free cell, one of the other side takes the original's searches)
    if detour.is_none()
        && !ring.is_empty()
        && !r.quirks.deadlock_no_yield
        && shut_in(w, id, u, &ring, goal)
        && give_way(w, id, &ring) == Some(true)
    {
        // A yielding hovercraft may already have previewed and reserved its
        // first step inside `start_yield -> assign_destination -> hover::take`.
        // Clear that reservation before `compute_once` so the fresh search
        // does not treat its own yield cell as a moving blocker and so the
        // caller's `refuse` keeps the full un-popped path intact.
        crate::hover::clear_heading_point(w, id);
        return compute_once(w, id, Mode::Fresh, start);
    }
    // spec: S-0212 claim 13b (the coarse end cells: the start's when the unit is on a bridge deck, the destination's when it is a bridge cell)
    let start_end = coarse_end(w, from, on_deck);
    let dest_end = coarse_end(w, goal, true);
    // spec: S-0212 claim 14 (the corridor is used when the unit has entered the usable area, both coarse end cells are inside it, and it is not in the corridor-disabling state)
    let use_corridor =
        entered && w.cells.usable(start_end) && w.cells.usable(dest_end) && !disabling;
    crate::trace::note(w, |p| p.corridor = Some(use_corridor));
    if use_corridor && !gate(w, goal) {
        // spec: S-0212 claim 14 (with the corridor, reach regions that differ, read as in claim 6, fail the computation at once, as a failed search)
        return Search::SearchFailed;
    }
    // spec: S-0212 claim 13 (a jumpjet infantry type uses zone infantry for the coarse search of a path computation)
    let coarse_zone = if kind == Kind::Infantry && u.jumpjet {
        MovementZone::Infantry
    } else {
        u.zone
    };
    let found = match (detour, w.pathfinder) {
        (Some(p), _) => Some(p),
        (None, PathfinderChoice::S0212) if use_corridor => {
            corridor_search(w, &req, coarse_zone, u.zone, start_end, dest_end)
        }
        (None, PathfinderChoice::S0212) => S0212.find(w, &req),
    };
    let Some(steps) = found else {
        return Search::SearchFailed;
    };
    let k = u.threat_avoidance;
    let q = r.quirks;
    // spec: S-0212 claim 16 (quirks.train_exclusion_search_only off: straightening also treats the cells behind a train as not enterable)
    let excluded = if u.train && !q.train_exclusion_search_only {
        behind_cells(w, id, from)
    } else {
        Vec::new()
    };
    // The height level of the start pair (S-0212 claim 7).
    let check_exit = crate::drive::clearance::check_exits(w, id, from, mode);
    let reference = start_pair(w, id, from).1;
    let mode = r.mode;
    // trunc₅₃(t × k) for the threat value t of cell `c` (S-0212 F7): the
    // record of the unit's owner (claim 16a; none without an owner).
    let tk = |c: CellXY| {
        let t = owner.map_or(0, |h| crate::threat::value(w, h, c));
        F64::from_i64(i64::from(t), mode).mul(k, mode)
    };
    // Whether the steps `shape` from cell `s`, whose search pair has height
    // level `lvl`, enter only clear cells without a congestion mark, each
    // passing `threat_ok` (S-0212 claims 17 and 18).
    let mover = std::cell::OnceCell::new();
    let enters_clear = |s: CellXY,
                        lvl: i32,
                        shape: &mut dyn Iterator<Item = u8>,
                        threat_ok: &mut dyn FnMut(CellXY) -> bool|
     -> bool {
        let Some(mv) = mover.get_or_init(|| occupancy::Mover::of(w, id)) else {
            return false;
        };
        let mut prev = s;
        let mut lvl = lvl;
        for d in shape {
            let (sx, sy) = STEPS[usize::from(d % 8)]; // spec: S-0212 Terms (step directions 0 to 7)
            let n = CellXY::new(prev.x + sx, prev.y + sy);
            // spec: S-0212 claims 17 and 18 (every cell entered clear and without a congestion mark)
            if step_outcome_of(w, mv, prev, n, lvl) != Outcome::Clear
                // design: C7-P7. Shortening must keep the same clearance tests.
                || (check_exit
                    && crate::drive::clearance::blocked_detour(w, id, prev, d, n, candidate_layer(w, lvl, n)))
                || congested.contains(&n)
                || excluded.contains(&n)
                || !threat_ok(n)
            {
                return false;
            }
            lvl = pair_level(w, n, candidate_layer(w, lvl, n));
            prev = n;
        }
        true
    };
    let ok = |path: &[u8], start: usize, d3: u8, j: usize| -> bool {
        // The cell where the 2j new steps start, and the height level of its
        // search pair: the path as it now stands walked from the start pair
        // (S-0212 claim 7).
        let mut c = from;
        let mut lvl = reference;
        for &s in &path[..start] {
            let (sx, sy) = STEPS[usize::from(s % 8)]; // spec: S-0212 Terms (step directions 0 to 7)
            c = CellXY::new(c.x + sx, c.y + sy);
            // spec: S-0212 claims 7 and 17 (each step's pair on claim 7's candidate layer from the pair before it)
            lvl = pair_level(w, c, candidate_layer(w, lvl, c));
        }
        // spec: S-0212 claim 17 (every cell the 2j new steps pass through has threat value × k below 1.0, F7, the value read at the cell where the new steps start; quirks.flatten_threat_start_cell off: each cell's own)
        let mut below = |n: CellXY| {
            let at = if q.flatten_threat_start_cell { c } else { n };
            tk(at).lt(crate::consts::ONE)
        };
        // spec: S-0212 claim 17 (2j new steps)
        enters_clear(c, lvl, &mut std::iter::repeat_n(d3, 2 * j), &mut below)
    };
    let steps = flatten(&steps, q.flatten_straight_run_v, &ok);
    // spec: S-0212 claim 18 and F7 (threat counted only when k exceeds the binary64 value nearest 0.00001)
    let counts = k.gt(crate::consts::THREAT_COEFFICIENT_MIN);
    let ok18 =
        |cur: &[Option<PathStep>], starts: &[CellXY], first: usize, shape: &[u8], limit: u32| {
            let s = starts[first];
            // The height level of the search pair the stretch starts from: the
            // path as it now stands walked from the start pair (S-0212 claim 7).
            let mut lvl = reference;
            for (k, st) in cur[..first].iter().enumerate() {
                let n = starts[k + 1];
                match st {
                    // spec: S-0212 claims 7 and 18 (each step's pair on claim 7's candidate layer from the pair before it)
                    Some(PathStep::Dir(_)) => lvl = pair_level(w, n, candidate_layer(w, lvl, n)),
                    // spec: S-0212 claim 18 (after a tunnel step, as on a new path: from the ground)
                    Some(PathStep::Tunnel { .. }) => lvl = level(w, n),
                    None => {}
                }
            }
            let mut n = 0u32;
            let mut within = |c: CellXY| {
                // spec: S-0212 claim 18 (the count of entered cells with threat value × k ≥ the binary64 value nearest 0.01, each cell's own value, stays within the limit)
                if counts && tk(c).ge(crate::consts::THREAT_COUNTED) {
                    n += 1;
                }
                n <= limit
            };
            enters_clear(s, lvl, &mut shape.iter().copied(), &mut within)
        };
    let received: Vec<PathStep> = steps.iter().map(|&d| PathStep::Dir(d)).collect();
    // spec: S-0212 claim 18 (early detours are shortened, after claim 17)
    let steps: Vec<u8> = shorten_at(
        &received,
        from,
        q.detour_mirrored_reference,
        q.detour_after_tunnel_position,
        &ok18,
    )
    .into_iter()
    .filter_map(|p| match p {
        PathStep::Dir(d) => Some(d),
        PathStep::Tunnel { .. } => None,
    })
    .collect();
    if let Some(ob) = w.obj_mut(id) {
        ob.path.steps = steps.into_iter().take(STORED).collect();
        ob.path.for_goal = Some(goal);
        // spec: S-0417 claim 17 (No path: a found path gives the walker movement in progress again)
        ob.path.failed_for = None;
    }
    Search::Found
}

/// The final nearby-cell search of the house-selected destination after
/// give-up (S-0212 claim 23a, table T5) around `centre`. It takes no draw.
pub fn give_up_destination(w: &mut World, id: ObjectId, centre: CellXY) -> Option<CellXY> {
    let ground = w.obj(id)?.pos.cell();
    regions::ensure(w);
    // spec: S-0212 claim 23a and T5 (the reach region of the unit's ground cell for normal)
    let reach = regions::reach_read(w, ground, MovementZone::Normal, false);
    nearby(
        w,
        centre,
        // spec: S-0212 T5 (house-selected destination after give-up: track, normal, never in deck mode, no height condition, no further test, no reference cell)
        NearbyUse::Settings(NearbySettings {
            class: Some(LocomotionClass::Track),
            zone: MovementZone::Normal,
            reach: Some(reach),
            deck: false,
            height: false,
            reference: None,
            no_bridges: false,
            no_overlay: false,
        }),
    )
}

/// Whether a change of the unit's destination ends its running retry
/// delay: for the driving and walk locomotors (S-0212 claim 21). The ship
/// locomotor and every other one keep it (claim 21's carve-outs and the
/// state table, row *destination changes*, low confidence); the hovering
/// locomotor's delay is S-0503's ([`crate::hover`]).
fn ends_at_change(w: &World, id: ObjectId) -> bool {
    // spec: S-0212 claim 21 (for the driving and walk locomotors a running retry delay ends when the destination is changed to a different one or cleared)
    matches!(
        crate::lift::current_locomotor(w, id),
        Some(Locomotor::Drive | Locomotor::Walk)
    )
}

/// Starts the retry delay *R* at tick `t` (S-0212 claim 21), tied to the
/// destination the unit holds now ([`PathState::retry_for`]).
pub fn start_delay(ob: &mut crate::world::Object, t: i32, r: i32) {
    ob.path.retry_at = t.wrapping_add(r);
    ob.path.retry_for = ob.dest;
}

/// Whether a retry delay runs for `id` on this tick (S-0212 claim 21): its
/// tick is not reached and, for the driving and walk locomotors, the unit
/// still holds the destination the delay started with. Reads state only.
pub fn delay_runs(w: &World, id: ObjectId) -> bool {
    let Some(o) = w.obj(id) else { return false };
    if w.tick >= o.path.retry_at {
        return false;
    }
    // spec: S-0212 claim 21 (a destination changed to a different one or cleared ends the delay, a delay started earlier in the same tick included)
    o.path.retry_for.is_none() || o.dest == o.path.retry_for || !ends_at_change(w, id)
}

/// [`delay_runs`], ending a delay that a change of destination has ended
/// (S-0212 claim 21) so that it stays over. Every fresh search and re-path
/// of the driving and walk locomotors asks this before it waits.
pub fn waits(w: &mut World, id: ObjectId) -> bool {
    let runs = delay_runs(w, id);
    let t = w.tick;
    if !runs
        && let Some(ob) = w.obj_mut(id)
        && ob.path.retry_at > t
    {
        // spec: S-0212 claim 21 (the delay ended at the destination's change)
        ob.path.retry_at = t;
    }
    runs
}

/// What a change of `id`'s destination from `before` does to its running
/// delays. The retry delay (S-0212 claim 21 and its state table, row
/// *destination changes*): for the driving and walk locomotors a different
/// destination, or none, ends it, a delay started earlier in the same tick
/// included. For the walk locomotor `given` ends it too when the
/// destination is the one it already holds (r98, Q-2896); the driving
/// locomotor keeps it then (claim 21's Open questions). The other
/// locomotors keep it. The blockage delay of a walker (S-0209 claim 10):
/// `given` (an assignment was made) starts it afresh, the destination the
/// walker already holds included; without `given` only a destination that
/// differs from `before` does. Called with `given` where a destination
/// reaches the locomotor ([`crate::infantry::destination_assigned`]), and
/// without it after a failed search that may keep the destination
/// ([`failed`]); [`waits`] ends the retry delay too for a destination
/// written elsewhere, and the walker's wait compares
/// [`PathState::blocked_for`].
pub fn destination_changed(w: &mut World, id: ObjectId, before: Option<Target>, given: bool) {
    let t = w.tick;
    if !ends_at_change(w, id) {
        return;
    }
    let walker = crate::lift::current_locomotor(w, id) == Some(Locomotor::Walk);
    if walker
        && let Some(ob) = w.obj_mut(id)
        && (given || ob.dest != before)
    {
        // spec: S-0209 claim 10 (r76, Q-2822: a walker given a destination, by an order, a scatter or any other rule, starts the blockage delay afresh at every assignment that is made, whether the destination is a different one or the one it already has, the same cell or the same object; one whose destination is cleared does not wait) and S-0208 claim 6 (the scatter restarts the blockage delay; S-0209 claim 10 r76: a scatter whose cell is already the walker's destination too)
        ob.path.blocked_since = None;
    }
    if let Some(ob) = w.obj_mut(id)
        && (ob.dest != before || (walker && given && ob.dest.is_some()))
        && ob.path.retry_at > t
    {
        // spec: S-0212 claim 21 (a destination changed to a different one or cleared ends a running retry delay for the driving and walk locomotors, a delay started earlier in the same tick included)
        // spec: S-0212 claim 21 (r98, Q-2896: for the walk locomotor the destination it already holds, the same cell or the same object, given by an order, a scatter or any other rule at every assignment S-0209 claim 10 says is made, ends a running retry delay too, a delay started earlier in the same tick included; the other locomotors keep it, Open questions)
        ob.path.retry_at = t;
    }
}

/// The tick a running retry delay of `id` ends at, if one runs
/// ([`delay_runs`]); with [`keep_delay`], for an assignment whose new
/// destination leaves a running delay as it was.
pub fn running_delay(w: &World, id: ObjectId) -> Option<i32> {
    if !delay_runs(w, id) {
        return None;
    }
    w.obj(id).map(|o| o.path.retry_at)
}

/// Puts back a delay [`running_delay`] read before an assignment, now tied
/// to the new destination: a harvester's offer of its docking cell leaves a
/// running delay running (S-0212 claim 21 and its state table, which leave
/// those offers to S-0402 claim 10a; S-0402 claim 10a: the path computation
/// on such an offer waits for a running retry delay like any fresh search).
pub fn keep_delay(w: &mut World, id: ObjectId, held: Option<i32>) {
    let Some(at) = held else { return };
    if let Some(ob) = w.obj_mut(id) {
        // spec: S-0402 claim 10a (an offer of the docking cell waits for a running retry delay) and S-0212 claim 21 (the docking offers left to that claim)
        ob.path.retry_at = at;
        ob.path.retry_for = ob.dest;
    }
}

/// Whether a failed search of unit `id` gives its move up (S-0212 claim 23
/// row 2): its destination is not within one cell of it, or it is not on a
/// bridge deck while the destination is a bridge cell.
fn search_gives_up(w: &World, id: ObjectId) -> bool {
    let Some(o) = w.obj(id) else { return false };
    let goal = search_goal(w, id);
    let near = goal.is_some_and(|g| {
        let c = o.pos.cell();
        (g.x - c.x).abs().max((g.y - c.y).abs()) <= 1
    });
    // spec: S-0212 claim 23 row 2 (or not on a bridge deck while the destination is a bridge cell)
    let off_deck = o.layer != Layer::Deck && goal.is_some_and(|g| w.high_bridge(g));
    // spec: S-0212 claim 23 row 2 (a unit gives up when its destination is not within one cell of it)
    !near || off_deck
}

enum CloseDrive {
    Retry,
    Settle,
    Yield {
        resume: Target,
        cell: CellXY,
        peer: ObjectId,
    },
}

// design: C7-P7, S-0207 claims 15, 30 and 31, S-0212 claims 22 and 23.
// Only an ordinary cell order can finish nearby. Keep the retry for
// contacts, approaches, attack targets and units already giving way.
fn close_drive(w: &World, o: &crate::world::Object) -> CloseDrive {
    let plain = |p: &crate::world::Object| {
        p.drive.is_some()
            && p.path.yielding.is_none()
            && p.contact.is_none()
            && p.target.is_none()
            && p.beh.queued.is_none()
            && p.queued_dests.is_empty()
    };
    let Some(Target::Cell(goal)) = o.dest else {
        return CloseDrive::Retry;
    };
    if !plain(o) || !crate::drive::give_up_test(w, o.id, true) {
        return CloseDrive::Retry;
    }
    // A guard sent aside by scatter loses its point on failure. Guard
    // never reinstalls the point, leaving a permanent moving blocker.
    if o.beh.current == Some(Behaviour::Guard) {
        return CloseDrive::Settle;
    }
    if o.beh.current != Some(Behaviour::Move) || !stalled(w, o) {
        return CloseDrive::Retry;
    }
    // In a direct exchange the other unit is standing on the destination
    // itself. No detour avoids it. Only one of the pair needs to give way.
    let here = o.pos.cell();
    for &id in w.cells.list(goal, o.layer) {
        let Some(p) = w.obj(id) else { continue };
        if id >= o.id
            || !w.allied(o.owner, p.owner)
            || !plain(p)
            || !stalled(w, p)
            || p.beh.current != Some(Behaviour::Move)
            || p.dest != Some(Target::Cell(here))
        {
            continue;
        }
        let lane = BTreeSet::from([here, goal]);
        if !w.rules().quirks.deadlock_no_yield
            && let Some(cell) = refuge(w, o.id, &lane, &lane, &BTreeSet::new())
        {
            return CloseDrive::Yield {
                resume: Target::Cell(goal),
                cell,
                peer: id,
            };
        }
        // A pocket with no free exit can still settle close enough.
        if o.path
            .blocked_since
            .is_some_and(|t| w.tick.wrapping_sub(t) >= HOLD_FIRST)
        {
            return CloseDrive::Settle;
        }
    }
    CloseDrive::Retry
}

/// What follows a failed path computation (S-0212 claims 21 and 23).
/// `repath`: the computation was a re-path for a blocked step.
pub fn failed(w: &mut World, id: ObjectId, res: Search, repath: bool) {
    let t = w.tick;
    let Some(o) = w.obj(id) else { return };
    let (old_dest, kind) = (o.dest, o.kind);
    let retry_delay = w.rules().general.retry_delay;
    let walker = o.walk.is_some();
    // spec: S-0212 claim 23 (the same clearing ends every failed search of a unit with the driving, ship or hovering locomotor)
    let drive = o.drive.is_some() || o.hover.is_some();
    // spec: S-0207 claim 31 (r103, Q-3373: a fresh search of a driving vehicle, the one a first check makes at once included; a re-path's failure is not covered)
    let driving_fresh = !repath
        && o.drive.is_some()
        && crate::lift::current_locomotor(w, id) == Some(Locomotor::Drive);
    let mut gave_up = false;
    let mut house_given = false;
    match res {
        Search::Found => {}
        Search::GateFailed => {
            // spec: S-0212 claim 23 (gate row: a unit with the driving, ship or walk locomotor has its destination cleared; for the walk locomotor after a fresh search and after a re-path for a moving blocker, and its movement in progress ends in the same movement update)
            // spec: S-0417 claim 17 (No path: a walking unit whose fresh search fails at the gate has its destination cleared in the same movement update)
            if let Some(ob) = w.obj_mut(id) {
                ob.path.steps.clear();
                // spec: S-0212 claim 21 (the delay runs after a fresh search, and after a walker's re-path; for the driving and walk locomotors the clearing below ends it again in the same update, so none remains)
                if !repath || walker {
                    start_delay(ob, t, retry_delay);
                }
                if drive || walker {
                    ob.dest = None;
                }
            }
            if driving_fresh {
                // spec: S-0207 claim 31 (r103, Q-3373: the point is cleared in that update)
                crate::drive::clear_after_failure(w, id);
            }
        }
        Search::SearchFailed => {
            // spec: S-0212 claim 23 row 2 and Departure D5 (guard for a human-controlled owner, AI houses included; the neutral and special houses keep area guard)
            let human = o.owner.is_none_or(|h| w.houses[usize::from(h.0)].human);
            let give_up = if human {
                Behaviour::Guard
            } else {
                Behaviour::AreaGuard
            };
            let gives_up = search_gives_up(w, id);
            // spec: S-0208 claim 25 (r68; r75: for every kind of destination, a cell, an object, or none with a kept locomotor destination; a walker's failed fresh search past the gate, not a re-path of S-0209 claim 10, clears the destination near its locomotor destination)
            let mut near_clear = walker && !repath && crate::walk::cleared_near_point(w, id);
            // design: C7-P7. Resolve a failed last step before losing its point.
            if driving_fresh && !gives_up && !w.rules().quirks.crossing_tracks_unchecked {
                match close_drive(w, o) {
                    CloseDrive::Retry => {}
                    CloseDrive::Settle => near_clear = true,
                    CloseDrive::Yield { resume, cell, peer } => {
                        crate::drive::clear_after_failure(w, id);
                        start_yield(w, id, resume, cell, &[peer]);
                        return;
                    }
                }
            }
            // spec: S-0208 claim 25 (r68; r75 for every kind of destination: where S-0212 claim 23's third row keeps the destination after a fresh search, the walker has no locomotor destination from then on; the effect is the walk locomotor's)
            let point_lost = walker
                && !repath
                && !gives_up
                && !near_clear
                && o.dest.is_some()
                && crate::lift::current_locomotor(w, id) == Some(Locomotor::Walk);
            // design: C7-P6 hold (quirks.jammed_move_dropped off: a move that would be given up while only units stand in its way is kept; the unit stops, counts as blocked from now if it was not, and searches again after the retry delay); not for a walker that claim 25 has cleared
            let held = gives_up && !near_clear && holds(w, id);
            if held {
                if driving_fresh {
                    // spec: S-0207 claim 31 (r103, Q-3373: the point is cleared in that update, whatever the distance; the give-up test of S-0212 claim 23 row 2 and the hold's test read it first)
                    crate::drive::clear_after_failure(w, id);
                }
                if let Some(ob) = w.obj_mut(id) {
                    ob.path.steps.clear();
                    start_delay(ob, t, retry_delay);
                    ob.path.blocked_since = Some(ob.path.blocked_since.unwrap_or(t));
                    if walker {
                        // design: C7-P6 hold (a held walker ends its movement in progress as one that keeps its destination after a failed search does)
                        ob.path.failed_for = ob.dest;
                        // design: C7-P6 hold (a held walker keeps its locomotor destination and waits for the retry delay; S-0215 claim 22's end-of-update assignment, which would end that delay, is not given to it while it holds this destination)
                        ob.path.held_for = ob.dest;
                    }
                }
                crate::trace::record(w, id, || {
                    let after = w.obj(id);
                    crate::trace::What::Failed {
                        result: res,
                        gave_up: false,
                        dest_cleared: false,
                        retry_at: after.map_or(t, |x| x.path.retry_at),
                    }
                });
                return;
            }
            gave_up = gives_up;
            if let Some(ob) = w.obj_mut(id) {
                ob.path.steps.clear();
                // spec: S-0212 claim 23 (the unit stops and the retry delay R starts, which the clearing of its destination below ends again for the driving and walk locomotors, claim 21)
                start_delay(ob, t, retry_delay);
                // spec: S-0207 claim 31 (r103, Q-3373: in S-0212 claim 23's third row, within 1 cell, a driving vehicle keeps its order-level destination after a fresh search and R keeps running; a pending cross-spec change to S-0212 claim 23 named by S-0207 r103) and S-0212 claim 23 (the ship and hovering locomotors and a driving re-path have it cleared)
                if drive && !driving_fresh {
                    ob.dest = None;
                }
                if gives_up {
                    // spec: S-0212 claim 23 row 2 and claim 23a (it gives up: its destination is cleared and it queues guard or area guard only, neither move nor a forced start)
                    ob.dest = None;
                    ob.beh.queue(Some(give_up));
                    // spec: S-0309 claim 7 (giving the move up under S-0212 claim 23 row 2 also drops the actor's target; no limited-scan mark, claim 22)
                    crate::spawn::clear_own_target(ob);
                    ob.combat.burst = 0; // spec: S-0301 claim 4 (a cleared target resets the burst counter)
                }
                if near_clear {
                    // spec: S-0208 claim 25 (r68: the walker loses its destination in the same locomotion)
                    ob.dest = None;
                }
                // spec: S-0208 claim 25 (r89, The blockage delay at a failed search, Q-3329: a re-path of S-0209 claim 10 that fails within one cell keeps the walker's movement in progress, its locomotor destination and its running blockage delay; one that clears the destination has none left to keep)
                if walker && !repath {
                    // spec: S-0417 claim 17 (No path: a failed search that passes the gate ends the walking unit's movement in progress in that update, whether or not it keeps its destination; S-0212 claim 23, the sentence after its table)
                    ob.path.failed_for = ob.dest;
                }
            }
            if driving_fresh {
                // spec: S-0207 claim 31 (r103, Q-3373: the point is cleared in that update, whatever the distance; the give-up test of S-0212 claim 23 row 2 read it first; claim 23a's destination, given below, is an assignment and supplies its own point)
                crate::drive::clear_after_failure(w, id);
            }
            if point_lost {
                crate::walk::locomotor_destination_lost(w, id);
            }
            if gives_up && !human {
                // spec: S-0212 claim 23a (a neutral or special house's unit gets the house-selected destination on the same tick: a nearby-cell result around the house's centre)
                if let Some(c) = crate::seams::give_up_centre(w, id) {
                    let dest = give_up_destination(w, id, c);
                    if let Some(ob) = w.obj_mut(id) {
                        ob.dest = dest.map(Target::Cell);
                        house_given = dest.is_some();
                    }
                }
            }
        }
    }
    // spec: S-0212 claims 21 and 23 (for the driving and walk locomotors the failure's clearing, or the new destination of claim 23a, ends the delay it started: no delay remains after a failed gate or a failure that clears the destination; a walker that keeps its destination, row 3, waits for R)
    // spec: S-0209 claim 10 (r76: only claim 23a's destination is an assignment here; a walker that keeps its destination, row 3, is given none, so its blockage delay runs on) and S-0212 claim 21 (r98: and its retry delay runs on too, unless a later assignment ends it)
    destination_changed(w, id, old_dest, house_given);
    // spec: S-0309 claim 22 (a route failure of a vehicle with the driving locomotor that does not give the move up, the vehicle standing still after it, S-0212 claim 23: a held target not within reach, claim 23, is dropped and the limited-scan mark set; the hovering and ship locomotors' conditions were not examined, Open questions, so they set none here)
    if res != Search::Found
        && !gave_up
        && kind == Kind::Vehicle
        && crate::lift::current_locomotor(w, id) == Some(Locomotor::Drive)
    {
        let held = w.obj(id).and_then(|x| x.target);
        if held.is_some()
            && !crate::combat::acquire::within_reach(w, id, held)
            && let Some(ob) = w.obj_mut(id)
        {
            crate::spawn::clear_own_target(ob);
            ob.combat.burst = 0; // spec: S-0301 claim 4 (a cleared target resets the burst counter)
            ob.combat.limited_scan = true;
        }
    }
    if res != Search::Found {
        crate::trace::record(w, id, || {
            let after = w.obj(id);
            crate::trace::What::Failed {
                result: res,
                gave_up,
                dest_cleared: after.is_none_or(|x| x.dest.is_none()),
                retry_at: after.map_or(t, |x| x.path.retry_at),
            }
        });
    }
    let _ = Locomotor::None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{jump, lift, save, testkit};

    // spec: S-0503 claim 14, S-0212 claims 8 and 19 (body facing or first stored step)
    #[test]
    fn hover_heading_and_remaining_steps_use_numeric_speed_with_claims() {
        let mut r = testkit::ruleset();
        let hover = r.sim.vehicles.get_mut("BUGGY").unwrap();
        hover.locomotor = Some(glasnost_rules::sim::Locomotor::Hover);
        hover.locomotion_class = Some(LocomotionClass::Hover);
        let mut w = testkit::game_with(&r, 20, 7);
        let id = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, CellXY::new(20, 21), 0);
        let peer = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 0, CellXY::new(20, 20), 0);
        let north = CellXY::new(20, 19);
        let east = CellXY::new(21, 20);
        let o = w.obj_mut(peer).unwrap();
        o.hover
            .as_mut()
            .unwrap()
            .claims
            .push((north, Layer::Ground));
        o.path.steps = vec![2, 2]; // spec: S-0204 claim 9 (east)
        for rho in [F64::ZERO, F64::ZERO.negated()] {
            w.obj_mut(peer).unwrap().hover.as_mut().unwrap().rho = rho;
            assert_eq!(heading_cell(&w, peer), Some(east));
            let marks = congestion(&w, id, Mode::Avoid).unwrap();
            assert!(marks.contains(&CellXY::new(22, 20)));
            assert!(!marks.contains(&CellXY::new(23, 20)));
        }
        let speed = F64::from_i64(1, w.rules().mode);
        w.obj_mut(peer).unwrap().hover.as_mut().unwrap().rho = speed;
        assert_eq!(heading_cell(&w, peer), Some(north));
        let marks = congestion(&w, id, Mode::Avoid).unwrap();
        assert!(marks.contains(&CellXY::new(21, 19)));
        assert!(marks.contains(&CellXY::new(22, 19)));
    }

    // spec: S-0607 claims 5, 7, S-0502 claim 4, S-0503 claim 14, S-0212 claims 8, 22
    // C7-P4 uses positions, even when a seized hover no longer has a cell listing.
    #[test]
    fn stalled_ring_avoids_an_unlisted_reciprocal_blocker() {
        let mut r = testkit::combat_ruleset();
        r.globals.quirks.path_through_stalled_blockers = false;
        let hover = r.sim.vehicles.get_mut("BUGGY").unwrap();
        hover.locomotor = Some(glasnost_rules::sim::Locomotor::Hover);
        hover.locomotion_class = Some(LocomotionClass::Hover);
        let wh = r.sim.warheads.get_mut("HE").unwrap();
        wh.is_locomotor = Some(true);
        wh.locomotor = Some("jumpjet".into());
        let mut w = testkit::game_with(&r, 40, 7);
        let here = CellXY::new(45, 39);
        let ahead = CellXY::new(45, 40);
        let lifter = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, CellXY::new(39, 40), 0);
        let blocker = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 0, ahead, 0);
        let since = w.tick - w.rules().general.blockage_delay;
        let speed = F64::from_i64(1, w.rules().mode);
        let o = w.obj_mut(blocker).unwrap();
        o.path.blocked_since = Some(since);
        o.hover.as_mut().unwrap().rho = speed;
        let combat = &w.rules().combat;
        let gun = combat.weapon(combat.weapon_index["Gun"]);
        let warhead = gun.warhead.unwrap();
        lift::seize_hit(
            &mut w,
            Some(lifter),
            Some(Target::Object(blocker)),
            10,
            warhead,
        );
        assert!(lift::seized(&w, blocker));
        for _ in 0..100 {
            jump::tick(&mut w, blocker);
            if w.cells.list(ahead, Layer::Ground).is_empty() {
                break;
            }
        }
        assert!(w.cells.list(ahead, Layer::Ground).is_empty());
        assert_eq!(w.obj(blocker).unwrap().pos.cell(), ahead);
        assert_eq!(heading_cell(&w, blocker), Some(here));
        let id = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, here, 0);
        let o = w.obj_mut(id).unwrap();
        o.dest = Some(Target::Cell(CellXY::new(46, 42)));
        o.path.steps.push(4);
        o.path.blocked_since = Some(since);
        assert_eq!(stalled_cells(&w, id), BTreeSet::from([ahead]));
        let mut loaded = save::load(&save::save(&w), w.rules_arc(), testkit::catalogue()).unwrap();
        assert_eq!(save::state_hash(&w), save::state_hash(&loaded));
        for game in [&mut w, &mut loaded] {
            assert_eq!(compute(game, id, Mode::Avoid), Search::Found);
            assert_eq!(game.obj(id).unwrap().path.steps, [3, 4, 4]);
        }
        assert_eq!(save::state_hash(&w), save::state_hash(&loaded));
    }

    fn flat(steps: &[u8], sv: bool) -> Vec<u8> {
        flatten(steps, sv, &|_, _, _, _| true)
    }

    // spec: S-0212 claim 17 (worked examples a and b, any setting of quirks.flatten_straight_run_v)
    #[test]
    fn examples_a_b() {
        assert_eq!(flat(&[1, 3, 3, 3, 1], true), vec![2, 2, 3, 2, 2]);
        assert_eq!(flat(&[1, 3, 3, 5], true), vec![2, 2, 4, 4]);
        assert_eq!(flat(&[1, 3, 3, 3, 1], false), vec![2, 2, 3, 2, 2]);
        assert_eq!(flat(&[1, 3, 3, 5], false), vec![2, 2, 4, 4]);
    }

    // spec: S-0212 claim 17 (worked examples c to f with quirks.flatten_straight_run_v on, and off)
    #[test]
    fn examples_c_to_f() {
        assert_eq!(
            flat(&[1, 3, 1, 3, 4, 4, 4], true),
            vec![2, 2, 3, 3, 3, 3, 4]
        );
        assert_eq!(flat(&[1, 3, 2, 4, 4, 4], true), vec![3, 3, 3, 3, 3, 3]);
        assert_eq!(flat(&[5, 7, 0], true), vec![6, 0, 0]);
        assert_eq!(flat(&[7, 1, 6], true), vec![0, 0, 0]);
        assert_eq!(
            flat(&[1, 3, 1, 3, 4, 4, 4], false),
            vec![2, 2, 2, 2, 4, 4, 4]
        );
        assert_eq!(flat(&[1, 3, 2, 4, 4, 4], false), vec![2, 2, 2, 4, 4, 4]);
        assert_eq!(flat(&[5, 7, 0], false), vec![6, 6, 0]);
        assert_eq!(flat(&[7, 1, 6], false), vec![0, 0, 6]);
    }

    // spec: S-0212 claim 25 (scan order: row cells by x then y, then column cells by y then x; the centre twice)
    #[test]
    fn ring_order() {
        let c = CellXY::new(10, 10);
        assert!(ring_cells(c, 0, true).eq([c, c]));
        assert!(ring_cells(c, 0, false).eq([c]));
        let r1: Vec<_> = ring_cells(c, 1, true).collect();
        let want = [
            (9, 9),
            (9, 11),
            (10, 9),
            (10, 11),
            (11, 9),
            (11, 11),
            (9, 10),
            (11, 10),
        ];
        assert_eq!(
            r1,
            want.iter()
                .map(|&(x, y)| CellXY::new(x, y))
                .collect::<Vec<_>>()
        );
    }

    // spec: S-0212 claim 25 (screen cover preferences, deck cut-off,
    // first-on-tie and the limit of 24 qualifying cells).
    #[test]
    fn nearby_counts_hidden_cells_but_prefers_visible_ones() {
        let mut w = testkit::game_with(&testkit::ruleset(), 40, 7);
        let c = CellXY::new(40, 40);
        let first = CellXY::new(39, 39);
        let second = CellXY::new(41, 41);
        w.cells.grid.get_mut(second).unwrap().level = 1;
        let accepts = |p| [c, first, second].contains(&p);
        w.tick = 1;
        // The centre fails the cover test. In deck mode that ring still
        // ends the search. Otherwise the next ring has two visible ties.
        assert_eq!(choose_nearby(&w, c, true, None, accepts), Some(c));
        assert_eq!(choose_nearby(&w, c, false, None, accepts), Some(second));
        assert_eq!(choose_nearby(&w, c, false, Some(c), accepts), Some(first));

        // Hide the first of a ring of 32. The 24th qualifying cell still
        // ends the search, leaving 23 visible ones, so tick 23 picks the first.
        w.cells.grid.get_mut(CellXY::new(37, 37)).unwrap().level = 1;
        w.tick = 23;
        let ring = |p: CellXY| (p.x - c.x).abs().max((p.y - c.y).abs()) == 4;
        assert_eq!(
            choose_nearby(&w, c, false, None, ring),
            Some(CellXY::new(36, 44))
        );
    }

    // spec: S-0212 table T4 (direction terms are single-precision values)
    #[test]
    fn epsilons() {
        let e = epsilon(0);
        assert_eq!(e.to_f32(Rounding::TowardZero).to_f64(), e);
    }

    // Derived ExemptCache and step_outcome_indexed agree with uncached
    // corridor::exempt, usable, and step_outcome_of across mutations and clones.
    #[test]
    fn exempt_cache_and_step_outcome_indexed_match_slow_path() {
        let mut w = testkit::game_with(&testkit::combat_ruleset(), 20, 7);
        let mover_id = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 0, CellXY::new(20, 20), 0);
        let other = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 1, CellXY::new(22, 22), 0);
        let bld = testkit::spawn(&mut w, Kind::Building, "TOWER", 0, CellXY::new(24, 24), 0);
        crate::threat::entered(&mut w, bld);

        let verify_all = |world: &World| {
            let mut sc = world.scratch.borrow_mut();
            sc.exempt_cache.sync(world);
            let mover = occupancy::Mover::of(world, mover_id).unwrap();
            let from = CellXY::new(20, 20);
            let fi = world.cells.idx(from).unwrap();
            let f_info = sc.exempt_cache.cell_info[fi];
            let reference = i32::from(f_info.level);
            for (c, cell) in world.cells.grid.iter() {
                let i = world.cells.idx(c).unwrap();
                let info = sc.exempt_cache.cell_info[i];
                assert_eq!(
                    (info.flags & FLAG_EXEMPT) != 0,
                    corridor::exempt(world, c),
                    "exempt mismatch at {c:?}"
                );
                assert_eq!(
                    (info.flags & FLAG_USABLE) != 0,
                    world.cells.usable(c),
                    "usable mismatch at {c:?}"
                );
                assert_eq!(info.level, cell.level, "level mismatch at {c:?}");
                if (c.x - from.x).abs() <= 1 && (c.y - from.y).abs() <= 1 && c != from {
                    let fast = step_outcome_indexed(
                        world,
                        &mover,
                        f_info.flags,
                        f_info.level,
                        c,
                        i,
                        info.flags,
                        info.level,
                        info.quick,
                        reference,
                    );
                    let slow = step_outcome_of(world, &mover, from, c, reference);
                    assert_eq!(fast, slow, "step_outcome mismatch at {c:?}");
                }
            }
        };

        verify_all(&w);
        // Mutate grid cell level/slope and move an occupant via cell list.
        if let Some(cell) = w.cells.grid.get_mut(CellXY::new(21, 20)) {
            cell.level = 1;
            cell.slope = 1;
        }
        w.cells.leave(CellXY::new(22, 22), Layer::Ground, other);
        w.cells
            .enter(CellXY::new(21, 21), Layer::Ground, other, false);
        verify_all(&w);

        // Save/load clone parity (cloned world starts with fresh scratch).
        let cloned = w.clone();
        assert_eq!(w.cells, cloned.cells);
        assert_eq!(w.threat, cloned.threat);
        verify_all(&cloned);
    }

    // spec: S-0212 claim 13 (the corridor's sectors of the cells): when the
    // world's cells are replaced and the regions stay, the cache is built
    // anew, with the sectors it keeps.
    #[test]
    fn replaced_cells_rebuild_the_search_cache() {
        let mut w = testkit::game_with(&testkit::combat_ruleset(), 20, 7);
        let from = CellXY::new(20, 20);
        let id = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 0, from, 0);
        let to = CellXY::new(20, 27);
        let path = corridor_find(&w, id, to);
        assert!(path.is_some());
        // The cells of another copy, where a unit has joined in between.
        let mut other = w.clone();
        assert_eq!(corridor_find(&other, id, to), path);
        let at = CellXY::new(23, 20);
        other.cells.enter(at, Layer::Ground, id, false);
        assert_eq!(corridor_find(&other, id, to), path);
        w.cells = other.cells.clone();
        assert_eq!(corridor_find(&w, id, to), path);
        assert!(corridor::exempt(&w, CellXY::new(24, 21)));
        let sc = w.scratch.borrow();
        let of_cell = &w.regions.sectors.levels[0].of_cell;
        for (info, sector) in sc.exempt_cache.cell_info.iter().zip(of_cell) {
            assert_eq!(info.sec0, *sector);
        }
        for (c, _) in w.cells.grid.iter() {
            let flags = sc.exempt_cache.cell_info[w.cells.idx(c).unwrap()].flags;
            assert_eq!((flags & FLAG_EXEMPT) != 0, corridor::exempt(&w, c), "{c:?}");
        }
    }
}
