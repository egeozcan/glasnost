//! What the objects on the map give the path search of S-0212 beyond the
//! cell lists: the corridor exemption of buildings' exemption rectangles
//! and of aircraft (claim 13), kept as counts so that sources add up, and
//! each house's threat records (claim 16a).
//!
//! Every hook here acts only on an object it tracks: one put on the map
//! through [`crate::econ::events::entered_map`]. An object that never
//! entered the map (a production item, a passenger created inside) has no
//! track, and its removal changes nothing.

use std::collections::BTreeMap;

use glasnost_map::CellXY;
use serde::{Deserialize, Serialize};

use crate::rules::Kind;
use crate::world::{HouseId, ObjectId, World};

/// A threat block: (⌊x/4⌋, ⌊y/4⌋) of its cells (S-0212 Terms).
pub type Block = (i32, i32);

/// The threat block of cell `c` (S-0212 Terms).
pub fn block_of(c: CellXY) -> Block {
    // spec: S-0212 Terms and Constants (threat block of cell (x, y): (⌊x/4⌋, ⌊y/4⌋), 4 × 4 cells)
    (c.x.div_euclid(4), c.y.div_euclid(4))
}

/// What one object on the map has given (S-0212 claim 13).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    /// A building's exemption rectangle, top-left and bottom-right cells
    /// inclusive, as given at its placement (`None`: a wall type, or not a
    /// building).
    pub rect: Option<(CellXY, CellXY)>,
    /// An aircraft's recorded cell (claims 13 and 16a): the cell it was
    /// placed on the ground in or last landed in; `None` for one placed in
    /// the air that has not landed yet.
    pub cell: Option<CellXY>,
    /// The threat amount last added for the object (claim 16a): one figure
    /// for every recording house, which a rebuild leaves as it is.
    pub amount: i32,
    /// The threat block it was last added at.
    pub block: Block,
}

/// The state of this module.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreatWorld {
    /// How many buildings' exemption rectangles hold each cell (only cells
    /// with a count above 0).
    pub rects: BTreeMap<CellXY, u16>,
    /// How many aircraft give the exemption around each cell (only cells
    /// with a count above 0): the cell's eight neighbours are exempt.
    pub aircraft: BTreeMap<CellXY, u16>,
    /// The tracked objects.
    pub tracks: BTreeMap<ObjectId, Track>,
    /// Each house's threat records, by house index and threat block (only
    /// blocks with a record above 0).
    pub records: Vec<BTreeMap<Block, i32>>,
    /// Derived generation counter bumped whenever `rects` or `aircraft`
    /// changes, for the corridor-exemption cache. Never saved or hashed;
    /// ignored by state equality.
    #[serde(skip)]
    pub(crate) exempt_gen: DerivedGen,
    /// Derived per-house generation counters bumped whenever that house's
    /// threat `records` change, for exact coarse corridor cache invalidation.
    /// Never saved or hashed; ignored by state equality.
    #[serde(skip)]
    pub(crate) records_gen: PerHouseGen,
    /// Derived dense mirror of `records` (`houses * side * side`) for O(1)
    /// threat reads in coarse corridor search. Rebuilt lazily on first read
    /// after clone/deserialize; never saved or hashed.
    #[serde(skip)]
    dense: std::cell::RefCell<DenseThreat>,
}

/// Dense mirror of [`ThreatWorld::records`] over `(0..side, 0..side)` per house.
#[derive(Debug, Default)]
struct DenseThreat {
    ready: bool,
    side: i32,
    houses: usize,
    data: Vec<i32>,
}

impl Clone for DenseThreat {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for DenseThreat {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for DenseThreat {}

impl DenseThreat {
    fn ensure(&mut self, records: &[BTreeMap<Block, i32>], houses: usize, side: i32) {
        if self.ready && self.side == side && self.houses == houses {
            return;
        }
        self.ready = true;
        self.side = side;
        self.houses = houses;
        let stride = (side.max(0) as usize) * (side.max(0) as usize);
        self.data.clear();
        self.data.resize(houses * stride, 0);
        for (hi, map) in records.iter().take(houses).enumerate() {
            let base = hi * stride;
            for (&(bx, by), &val) in map {
                if bx >= 0 && by >= 0 && bx < side && by < side {
                    self.data[base + (by as usize) * (side as usize) + (bx as usize)] = val;
                }
            }
        }
    }

    #[inline]
    fn get(&self, h: usize, bx: i32, by: i32) -> Option<i32> {
        if self.ready && h < self.houses && bx >= 0 && by >= 0 && bx < self.side && by < self.side {
            let side = self.side as usize;
            Some(self.data[h * side * side + (by as usize) * side + (bx as usize)])
        } else {
            None
        }
    }

    #[inline]
    fn set(&mut self, h: usize, bx: i32, by: i32, val: i32) {
        if self.ready && h < self.houses && bx >= 0 && by >= 0 && bx < self.side && by < self.side {
            let side = self.side as usize;
            self.data[h * side * side + (by as usize) * side + (bx as usize)] = val;
        }
    }

    fn clear_house(&mut self, h: usize) {
        if self.ready && h < self.houses {
            let stride = (self.side as usize) * (self.side as usize);
            let base = h * stride;
            self.data[base..base + stride].fill(0);
        }
    }
}

/// Derived cache invalidation counter ignored by state equality.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DerivedGen(pub(crate) u64);

impl PartialEq for DerivedGen {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for DerivedGen {}

/// Per-house derived cache invalidation counters for [`ThreatWorld::records`].
/// Heap-backed so `World` stays compact on the stack. Never saved or hashed;
/// ignored by state equality.
#[derive(Clone, Debug, Default)]
pub(crate) struct PerHouseGen {
    per: Vec<u64>,
}

impl PartialEq for PerHouseGen {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for PerHouseGen {}

impl PerHouseGen {
    #[inline]
    pub(crate) fn get(&self, h: HouseId) -> u64 {
        // nocite: default 1 so 0 is reserved for `threat == None`
        self.per.get(usize::from(h.0)).copied().unwrap_or(1)
    }

    #[inline]
    pub(crate) fn bump(&mut self, hi: usize) {
        if self.per.len() <= hi {
            self.per.resize(hi + 1, 1);
        }
        let next = self.per[hi].wrapping_add(1);
        self.per[hi] = if next == 0 { 1 } else { next };
    }
}

fn add(m: &mut BTreeMap<CellXY, u16>, version: &mut DerivedGen, c: CellXY) {
    let n = m.entry(c).or_insert(0);
    if *n == 0 {
        version.0 = version.0.wrapping_add(1);
    }
    *n = n.saturating_add(1);
}

fn sub(m: &mut BTreeMap<CellXY, u16>, version: &mut DerivedGen, c: CellXY) {
    if let Some(n) = m.get_mut(&c) {
        *n = n.saturating_sub(1);
        if *n == 0 {
            m.remove(&c);
            version.0 = version.0.wrapping_add(1);
        }
    }
}

fn rect_cells((a, b): (CellXY, CellXY)) -> impl Iterator<Item = CellXY> {
    (a.y..=b.y).flat_map(move |y| (a.x..=b.x).map(move |x| CellXY::new(x, y)))
}

/// The exemption rectangle of building `id` (S-0212 Terms), or `None` for a
/// wall type.
fn exemption_rect(w: &World, id: ObjectId) -> Option<(CellXY, CellXY)> {
    let o = w.obj(id)?;
    let p = crate::econ::placement::place_type(w, o.type_index);
    // spec: S-0212 claim 13 (a wall type becomes its wall overlay with no building placed: it has no exemption rectangle)
    if p.wall {
        return None;
    }
    let tl = o.pos.cell();
    let (fw, fh) = p.size;
    // spec: S-0212 Terms (exemption rectangle: the foundation rectangle w × h grown by one cell on every side, from one lower in x and y than its top-left cell; the 8-cell 3 × 3 word's full rectangle; a zero-size foundation covers its own cell and the cells one lower in x, in y and in both)
    Some((
        CellXY::new(tl.x - 1, tl.y - 1),
        CellXY::new(tl.x + fw, tl.y + fh),
    ))
}

/// Whether an aircraft is placed on the ground, for its recorded cell
/// (S-0212 claim 16a).
fn placed_on_ground(w: &World, id: ObjectId) -> bool {
    w.obj(id)
        .and_then(|o| o.air.as_ref())
        .is_some_and(|a| a.ground)
}

/// An object entered the map ([`crate::econ::events::entered_map`]).
pub fn entered(w: &mut World, id: ObjectId) {
    let Some(o) = w.obj(id) else { return };
    let (kind, cell) = (o.kind, o.pos.cell());
    if !matches!(
        kind,
        Kind::Building | Kind::Vehicle | Kind::Infantry | Kind::Aircraft
    ) || w.threat.tracks.contains_key(&id)
    {
        return;
    }
    let mut t = Track::default();
    match kind {
        Kind::Building => {
            t.rect = exemption_rect(w, id);
            if let Some(r) = t.rect {
                // spec: S-0212 claim 13 (every building gives the exemption to its rectangle from the moment it is put on the map, whatever its owner, gates included; sources add up)
                for c in rect_cells(r) {
                    add(&mut w.threat.rects, &mut w.threat.exempt_gen, c);
                }
            }
        }
        Kind::Aircraft => {
            // spec: S-0212 claim 16a (placed on the ground, an aircraft is recorded in that cell; placed in the air it has none) and quirks.aircraft_threat_stays_put (off: recorded in its placement cell)
            if placed_on_ground(w, id) || !w.rules().quirks.aircraft_threat_stays_put {
                t.cell = Some(cell);
            }
            // spec: S-0212 claim 13 (an aircraft gives the exemption around the cell where it is placed on the map)
            add(&mut w.threat.aircraft, &mut w.threat.exempt_gen, cell);
        }
        _ => {}
    }
    // spec: S-0212 claim 16a (a building's block holds its top-left foundation cell; a vehicle's or infantry unit's its recorded cell; an aircraft's amount is added at the block of its placement cell)
    t.block = block_of(cell);
    t.amount = amount(w, id);
    let owner = w.obj(id).and_then(|o| o.owner);
    // spec: S-0212 claim 16a (placed on the map: its current amount is added at its block)
    spread_into(w, recorders(w, owner).as_slice(), t.block, t.amount, 1);
    w.threat.tracks.insert(id, t);
}

/// An object is about to leave the map
/// ([`crate::econ::events::leaving_map`]).
pub fn leaving(w: &mut World, id: ObjectId) {
    let Some(t) = w.threat.tracks.remove(&id) else {
        return;
    };
    if let Some(r) = t.rect {
        // spec: S-0212 claim 13 (when a building leaves the map the exemption is taken away from its rectangle, a to-tile type's included: the lead's fix of 2026-10-24, no switch)
        for c in rect_cells(r) {
            sub(&mut w.threat.rects, &mut w.threat.exempt_gen, c);
        }
    }
    if w.obj(id).is_some_and(|o| o.kind == Kind::Aircraft) {
        // spec: S-0212 claim 13 (leaving the map: the exemption is taken away around the recorded cell, or around the cell whose coordinates are both 0 for one that never had one; quirks.aircraft_threat_stays_put)
        sub(
            &mut w.threat.aircraft,
            &mut w.threat.exempt_gen,
            t.cell.unwrap_or(CellXY::new(0, 0)),
        );
    }
    let owner = w.obj(id).and_then(|o| o.owner);
    // spec: S-0212 claim 16a (leaving the map: the amount last added is taken away where it was added; an aircraft's by its own rule)
    let at = removal_block(w, id, &t);
    spread_into(w, recorders(w, owner).as_slice(), at, t.amount, -1);
}

/// An aircraft landed in the cell it stands in (S-0501 claim 7).
pub fn landed(w: &mut World, id: ObjectId) {
    let Some(cell) = w.obj(id).map(|o| o.pos.cell()) else {
        return;
    };
    let Some(t) = w.threat.tracks.get_mut(&id) else {
        return;
    };
    let old = t.cell.replace(cell);
    // spec: S-0212 claim 13 (at a landing the exemption moves from around the recorded cell to around the landing cell; an aircraft placed in the air has none at its first landing, so the exemption round its placement cell stays)
    if let Some(r) = old {
        sub(&mut w.threat.aircraft, &mut w.threat.exempt_gen, r);
    }
    add(&mut w.threat.aircraft, &mut w.threat.exempt_gen, cell);
    // spec: S-0212 claim 16a (a landing changes no record) and quirks.aircraft_threat_stays_put (off: its amount moves to the landing cell's block as a vehicle's does)
    if !w.rules().quirks.aircraft_threat_stays_put {
        moved_to(w, id, block_of(cell));
    }
}

/// A vehicle or infantry unit was listed in cell `c` (S-0212 claims 13
/// and 16a: its recorded cell): when `c` lies in another threat block, its
/// amount moves there.
pub fn relisted(w: &mut World, id: ObjectId, c: CellXY) {
    let Some(o) = w.obj(id) else { return };
    if !matches!(o.kind, Kind::Vehicle | Kind::Infantry) {
        return;
    }
    moved_to(w, id, block_of(c));
}

/// The amount of tracked object `id` moves to block `b`, if that is not
/// where it was last added.
fn moved_to(w: &mut World, id: ObjectId, b: Block) {
    let Some(t) = w.threat.tracks.get(&id).cloned() else {
        return;
    };
    // spec: S-0212 claim 16a (moving within one threat block changes nothing)
    if t.block == b {
        return;
    }
    let owner = w.obj(id).and_then(|o| o.owner);
    let houses = recorders(w, owner);
    // spec: S-0212 claim 16a (recorded in a cell of another block: the amount last added is taken away at the old block, and its current amount is added at the new)
    spread_into(w, houses.as_slice(), t.block, t.amount, -1);
    let a = amount(w, id);
    spread_into(w, houses.as_slice(), b, a, 1);
    if let Some(t) = w.threat.tracks.get_mut(&id) {
        t.block = b;
        t.amount = a;
    }
}

/// The owner of tracked object `id` changed from `old` (S-0212 claim 16a).
pub fn owner_changed(w: &mut World, id: ObjectId, old: Option<HouseId>) {
    let Some(t) = w.threat.tracks.get(&id).cloned() else {
        return;
    };
    let new = w.obj(id).and_then(|o| o.owner);
    let at = removal_block(w, id, &t);
    // spec: S-0212 claim 16a (an owner change: the amount last added is taken away from the houses that record the old owner's objects, and the current amount added to those that record the new owner's; an aircraft's at the block of its recorded cell, or of the cell whose coordinates are both 0)
    spread_into(w, recorders(w, old).as_slice(), at, t.amount, -1);
    let a = amount(w, id);
    spread_into(w, recorders(w, new).as_slice(), at, a, 1);
    if let Some(t) = w.threat.tracks.get_mut(&id) {
        t.amount = a;
        t.block = at;
    }
}

/// A building's occupants changed: an infantry unit entered it as an
/// occupant, or occupants left it or were killed (S-0212 claim 16a).
pub fn refigure(w: &mut World, b: ObjectId) {
    let Some(t) = w.threat.tracks.get(&b).cloned() else {
        return;
    };
    let owner = w.obj(b).and_then(|o| o.owner);
    let houses = recorders(w, owner);
    // spec: S-0212 claim 16a (an occupant entering, leaving or killed: the building's amount last added is taken away and its current amount added, at its block)
    spread_into(w, houses.as_slice(), t.block, t.amount, -1);
    let a = amount(w, b);
    spread_into(w, houses.as_slice(), t.block, a, 1);
    if let Some(t) = w.threat.tracks.get_mut(&b) {
        t.amount = a;
    }
}

/// Whether house `h` counts as computer-controlled in a rebuild (S-0212
/// claim 16a).
fn computer_controlled(w: &World, h: HouseId) -> bool {
    w.houses.get(usize::from(h.0)).is_some_and(|house| {
        // spec: S-0212 claim 16a (an AI house counts as computer-controlled here, decided at the delegated sign-off of 2026-10-25)
        !house.human || house.econ.setup.ai
    })
}

/// Rebuilds house `h`'s threat records after it made or broke an alliance
/// (S-0212 claim 16a).
pub fn rebuild(w: &mut World, h: HouseId) {
    let q = w.rules().quirks;
    let computer = computer_controlled(w, h);
    let mut adds: Vec<(Block, i32)> = Vec::new();
    for (&id, t) in &w.threat.tracks {
        let Some(o) = w.obj(id) else { continue };
        // spec: S-0212 claim 16a (filled again from every object on the map that is not destroyed and whose current amount is above 0)
        if crate::combat::damage::dead(o) {
            continue;
        }
        let a = amount(w, id);
        if a <= 0 {
            continue;
        }
        let own = o.owner == Some(h);
        let allied = w.allied(Some(h), o.owner);
        let counts = if !q.threat_rebuild_counts_friends {
            // spec: S-0212 Edge cases (quirks.threat_rebuild_counts_friends off: the house's own objects and those of houses it allies are left out)
            !own && !allied
        } else if o.kind == Kind::Building {
            // spec: S-0212 claim 16a (every building counts, whoever owns it; quirks.threat_rebuild_counts_friends)
            true
        } else {
            // spec: S-0212 claim 16a (a unit not the house's own: when the house is human-controlled and does not ally its owner, and always when it is computer-controlled)
            !own && (computer || !allied)
        };
        if !counts {
            continue;
        }
        let at = if o.kind == Kind::Aircraft && q.aircraft_threat_stays_put {
            // spec: S-0212 claim 16a (in a rebuild an aircraft counts at the block of its recorded cell; one with none is skipped; quirks.aircraft_threat_stays_put)
            match t.cell {
                Some(c) => block_of(c),
                None => continue,
            }
        } else {
            t.block
        };
        adds.push((at, a));
    }
    if let Some(r) = records_mut(w, h) {
        // spec: S-0212 claim 16a (the records are set to 0, then filled again)
        r.clear();
    }
    w.threat.records_gen.bump(usize::from(h.0));
    w.threat.dense.get_mut().clear_house(usize::from(h.0));
    for (at, a) in adds {
        spread_into(w, &[h], at, a, 1);
    }
}

/// Stack-allocated list of recording houses (avoids per-step `Vec` allocation
/// in `moved_to`).
struct Recorders {
    buf: [HouseId; 16], // nocite: stack capacity covering standard player/AI house counts
    len: usize,
    overflow: Vec<HouseId>,
}

impl Recorders {
    fn as_slice(&self) -> &[HouseId] {
        if !self.overflow.is_empty() {
            &self.overflow
        } else {
            &self.buf[..self.len]
        }
    }
}

/// The houses whose records hold the objects of `owner`: every house other
/// than it that does not ally it, by the recording house's own side
/// (S-0212 claim 16a).
fn recorders(w: &World, owner: Option<HouseId>) -> Recorders {
    let mut out = Recorders {
        buf: [HouseId(0); 16], // nocite: stack buffer initialization
        len: 0,
        overflow: Vec::new(),
    };
    let Some(o) = owner else {
        return out;
    };
    for i in 0..w.houses.len() {
        let r = HouseId(i as u8);
        // spec: S-0212 claim 16a (every house other than its owner that does not ally its owner; the recording house's own side of the relation decides)
        if r != o && !w.allied(Some(r), Some(o)) {
            if !out.overflow.is_empty() {
                out.overflow.push(r);
            } else if out.len < out.buf.len() {
                out.buf[out.len] = r;
                out.len += 1;
            } else {
                out.overflow.extend_from_slice(&out.buf);
                out.overflow.push(r);
            }
        }
    }
    out
}

/// The block an object's amount is taken away at (S-0212 claim 16a): where
/// it was added, except for an aircraft with
/// `quirks.aircraft_threat_stays_put` on, at the block of its recorded
/// cell or of the cell whose coordinates are both 0.
fn removal_block(w: &World, id: ObjectId, t: &Track) -> Block {
    if w.obj(id).is_some_and(|o| o.kind == Kind::Aircraft)
        && w.rules().quirks.aircraft_threat_stays_put
    {
        // spec: S-0212 claim 16a (an aircraft's amount is taken away at the block of its recorded cell, or of the cell whose two coordinates are both 0 when it has never had one)
        return block_of(t.cell.unwrap_or(CellXY::new(0, 0)));
    }
    t.block
}

/// The current threat amount of object `id` (S-0212 claim 16a).
pub fn amount(w: &World, id: ObjectId) -> i32 {
    let Some(o) = w.obj(id) else { return 0 };
    let field =
        |x: ObjectId| crate::combat::veterancy::type_combat(w, x).map_or(0, |c| c.threat_posed);
    let a = if o.kind == Kind::Building {
        let n = crate::structures::garrison::count(w, id);
        if n > 0 {
            // spec: S-0212 claim 16a (a building with at least one occupant: the number of occupants × the per-occupant threat)
            n.saturating_mul(w.rules().combat.general.record_threat_per_occupant)
        } else if let Some(v) = crate::structures::bunker::occupant(w, id) {
            // spec: S-0212 claim 16a (a building with no occupant that holds a bunkered vehicle: the threat field of that vehicle's type)
            field(v)
        } else {
            // spec: S-0212 claim 16a (any other building: the threat field of its own type)
            field(id)
        }
    } else {
        // spec: S-0212 claim 16a (a vehicle, infantry unit or aircraft: the threat field of its own type)
        field(id)
    };
    if w.rules().quirks.negative_threat_field {
        a
    } else {
        // spec: S-0212 Edge cases (quirks.negative_threat_field off: a negative threat field is read as 0)
        a.max(0)
    }
}

/// The number of threat blocks along each axis of the map's coordinate
/// square (S-0009 claim 2): every block holding one of its cells.
fn blocks_per_side(w: &World) -> i32 {
    let side = i32::from(w.cells.footprint().coordinate_side());
    // spec: S-0212 Terms (threat blocks of 4 × 4 cells: ⌈side / 4⌉ along each axis)
    (side + 3).div_euclid(4)
}

fn records_mut(w: &mut World, h: HouseId) -> Option<&mut BTreeMap<Block, i32>> {
    let n = w.houses.len();
    if w.threat.records.len() < n {
        w.threat.records.resize(n, BTreeMap::new());
    }
    w.threat.records.get_mut(usize::from(h.0))
}

/// Adds (`sign` 1) or takes away (`sign` −1) amount `a` spread over the
/// 3 × 3 blocks round block `b` in the records of `houses` (S-0212 claim
/// 16a), each record floored at 0. Records exist only for the map's
/// blocks: a spread reaching past the map's edge changes nothing there.
fn spread_into(w: &mut World, houses: &[HouseId], b: Block, a: i32, sign: i32) {
    if a == 0 || houses.is_empty() {
        return;
    }
    let side = blocks_per_side(w);
    let n_houses = w.houses.len();
    if w.threat.records.len() < n_houses {
        w.threat.records.resize(n_houses, BTreeMap::new());
    }
    let dense = w.threat.dense.get_mut();
    if dense.ready && (dense.side != side || dense.houses != n_houses) {
        dense.ready = false;
    }
    for &h in houses {
        let hi = usize::from(h.0);
        let Some(r) = w.threat.records.get_mut(hi) else {
            continue;
        };
        let mut house_changed = false;
        for dy in -1..=1 {
            for dx in -1..=1 {
                let at = (b.0 + dx, b.1 + dy);
                if at.0 < 0 || at.1 < 0 || at.0 >= side || at.1 >= side {
                    continue;
                }
                // spec: S-0212 claim 16a (a in its block, ⌊a/2⌋ in the four sharing an edge, ⌊a/4⌋ in the four diagonal ones)
                let v = match dx.abs() + dy.abs() {
                    0 => a,
                    1 => a.div_euclid(2),
                    _ => a.div_euclid(4),
                };
                let delta = v.saturating_mul(sign);
                if delta == 0 {
                    continue;
                }
                if delta < 0 {
                    if let Some(e) = r.get_mut(&at) {
                        let prev = *e;
                        // spec: S-0212 claim 16a (taking away subtracts the same three amounts; a record that would fall below 0 becomes 0)
                        let next = prev.saturating_add(delta).max(0);
                        if next != prev {
                            house_changed = true;
                            if next == 0 {
                                r.remove(&at);
                            } else {
                                *e = next;
                            }
                            dense.set(hi, at.0, at.1, next);
                        }
                    }
                } else {
                    let e = r.entry(at).or_insert(0);
                    let prev = *e;
                    // spec: S-0212 claim 16a (taking away subtracts the same three amounts; a record that would fall below 0 becomes 0)
                    let next = prev.saturating_add(delta).max(0);
                    if next != prev {
                        house_changed = true;
                    }
                    *e = next;
                    if next == 0 {
                        r.remove(&at);
                    }
                    dense.set(hi, at.0, at.1, next);
                }
            }
        }
        if house_changed {
            w.threat.records_gen.bump(hi);
        }
    }
}

/// House `h`'s threat record for block `b` (S-0212 claim 16a).
pub fn record(w: &World, h: HouseId, b: Block) -> i32 {
    let hi = usize::from(h.0);
    let side = blocks_per_side(w);
    if hi < w.houses.len() && b.0 >= 0 && b.1 >= 0 && b.0 < side && b.1 < side {
        let mut dense = w.threat.dense.borrow_mut();
        dense.ensure(&w.threat.records, w.houses.len(), side);
        if let Some(v) = dense.get(hi, b.0, b.1) {
            return v;
        }
    }
    w.threat
        .records
        .get(hi)
        .and_then(|r| r.get(&b).copied())
        .unwrap_or(0)
}

/// The threat value of cell `c` for house `h` (S-0212 Terms).
pub fn value(w: &World, h: HouseId, c: CellXY) -> i32 {
    record(w, h, block_of(c))
}

/// Whether cell `c` lies in the exemption rectangle of a building on the
/// map (S-0212 claim 13).
pub fn in_rect(w: &World, c: CellXY) -> bool {
    w.threat.rects.contains_key(&c)
}

/// Whether an aircraft gives the exemption around cell `c` (S-0212 claim
/// 13): `c`'s neighbours are exempt.
pub fn aircraft_around(w: &World, c: CellXY) -> bool {
    w.threat.aircraft.contains_key(&c)
}
