//! Extra clearance for intersecting ground paths (our design, C7 part 7).
//! S-0209 claim 1 reserves the destination cells of each track. Two
//! diagonals can cross without sharing any of those cells. Also a faster
//! vehicle can catch one whose first cell has already been released.
//!
//! The unit that committed first has priority. Check only what remains
//! of its track, so the space behind it opens again as it moves. Nothing
//! extra needs to be saved, hashed, released on death or rebuilt on load.

use glasnost_map::CellXY;

use super::{Points, neighbour};
use crate::occupancy;
use crate::rules::{Behaviour, Kind};
use crate::structures::bunker::{self, BunkerTrack};
use crate::tracks;
use crate::world::{Layer, Object, ObjectId, Pos, Target, World};

// design: C7-P7. Allow a quarter cell for a vehicle, half that for a
// walker. Account for the intervening arc on each side of the check.
// spec: S-0204 claim 3 (128 leptons), S-0207 table T1 (each ordinary
// interval is under 14 leptons, hence at most 21 to a sample).
const VEHICLE: u32 = 64 + 24;
// spec: S-0208 table P (128 between adjacent side positions). Leave
// room for two walkers to use different positions in the same cell.
const WALKER: u32 = 32 + 8;
// spec: S-0208 table P, S-0207 table T1. Sample walkers more closely
// so they can pass a standing unit on the way to the opposite corner.
const FOOT_STRIDE: u32 = 10;
// spec: S-0207 table T1, S-0503 claims 5 and 7 (two point intervals)
const HOVER_STRIDE: u32 = 28;
// spec: S-0207 table T1 (three intervals between samples, as above)
const STRIDE: usize = 3;
// design: C7-P7. An ordinary track stays within one cell of its first
// step. Another track can reach two cells from its current cell.
// spec: S-0207 claim 7 and tables T1, T2 (one or two steps)
const REACH: i32 = 3;
// nocite: stack capacity for materialized clearance samples (heading at FOOT_STRIDE produces at most 53 points)
const SAMPLE_CAP: usize = 53;

type XY = (i32, i32);
type Bounds = (i32, i32, i32, i32);

fn include(b: Bounds, (x, y): XY) -> Bounds {
    (b.0.min(x), b.1.max(x), b.2.min(y), b.3.max(y))
}

/// Materialize samples once, retaining the exact sequence and extrema
/// even if an unusual track exceeds the inline capacity.
fn collect_samples<'a>(
    mut iter: impl Iterator<Item = XY>,
    buf: &'a mut [XY; SAMPLE_CAP],
    heap: &'a mut Vec<XY>,
) -> Option<(&'a [XY], Bounds)> {
    let (x, y) = iter.next()?;
    let mut bounds = (x, x, y, y);
    buf[0] = (x, y);
    let mut len = 1;
    heap.clear();
    for pt in iter {
        bounds = include(bounds, pt);
        if len < SAMPLE_CAP {
            buf[len] = pt;
            len += 1;
        } else {
            if heap.is_empty() {
                heap.reserve(SAMPLE_CAP + 1);
                heap.extend_from_slice(buf);
            }
            heap.push(pt);
        }
    }
    let points = if heap.is_empty() {
        &buf[..len]
    } else {
        heap.as_slice()
    };
    Some((points, bounds))
}

fn line_aabb(a: Pos, b: Pos) -> Bounds {
    (a.x.min(b.x), a.x.max(b.x), a.y.min(b.y), a.y.max(b.y))
}

/// A conservative box for the remaining track, including any progress
/// between points. If an offset cannot be represented, leave the original
/// sample iterator to determine which offsets are actually needed.
fn track_aabb(start: Pos, points: &Points, next: usize, target: XY) -> Option<Bounds> {
    let mut bounds = include((start.x, start.x, start.y, start.y), target);
    let mut add = |i| {
        let (x, y, _) = points.get(i);
        bounds = include(bounds, (target.0.checked_add(x)?, target.1.checked_add(y)?));
        Some(())
    };
    if next < points.len() {
        add(next)?;
    }
    // spec: S-0207 T1 and T2 (each axis is monotone except the bow of E,
    // whose extremum is at the midpoint, also after rotation or reflection).
    // S-0417 T1 and S-0606 T1 and T2 are monotone on both axes.
    let middle = points.len() / 2;
    if next < middle {
        add(middle)?;
    }
    Some(bounds)
}

fn aabb_disjoint(a: Bounds, b: Bounds, gap: u32) -> bool {
    let gap = i64::from(gap);
    i64::from(b.1) + gap <= i64::from(a.0)
        || i64::from(a.1) + gap <= i64::from(b.0)
        || i64::from(b.3) + gap <= i64::from(a.2)
        || i64::from(a.3) + gap <= i64::from(b.2)
}

/// The start, sampled track points and exact end. An in-flight track starts
/// at the current position, including any progress between table points.
fn samples(
    start: Pos,
    points: &Points,
    next: usize,
    target: XY,
) -> impl Iterator<Item = XY> + Clone + '_ {
    std::iter::once((start.x, start.y))
        .chain((next..points.len()).step_by(STRIDE).map(move |i| {
            let (x, y, _) = points.get(i);
            (target.0 + x, target.1 + y)
        }))
        .chain(std::iter::once(target))
}

/// Walkers and hovers head for one point at a time. Sample from the
/// actual position, which can differ from the last cell centre.
fn heading(start: Pos, end: Pos, stride: u32) -> impl Iterator<Item = XY> + Clone {
    // design: C7-P7. At most 10 per axis on foot and 28 for a hover,
    // within the sampling allowance. Bound work for a malformed target.
    // spec: S-0208 claims 3 and 6, S-0503 claims 5 and 7 (adjacent cell),
    // S-0204 claim 3 (256 per cell), S-0207 table T1 (point spacing).
    let steps = start
        .x
        .abs_diff(end.x)
        .max(start.y.abs_diff(end.y))
        .min(2 * 256)
        .div_ceil(stride)
        .max(1);
    (0..=steps).map(move |i| {
        let lerp = |a: i32, b: i32| {
            let d = i64::from(b) - i64::from(a);
            (i64::from(a) + d * i64::from(i) / i64::from(steps)) as i32
        };
        (lerp(start.x, end.x), lerp(start.y, end.y))
    })
}

/// Check the ordinary straight, diagonal or turning track before claiming it.
pub(super) fn blocker(w: &World, id: ObjectId, d: u8, e: Option<u8>) -> Option<ObjectId> {
    let o = w.obj(id)?;
    let first = neighbour(o.pos.cell(), d);
    let (shape, two) = tracks::shape(d, e);
    let end = if let Some(e) = e.filter(|_| two) {
        neighbour(first, e)
    } else {
        first
    };
    let target = Pos::centre(end, 0);
    let points = Points::Shape(shape);
    intersects(
        w,
        o,
        first,
        samples(o.pos, &points, 0, (target.x, target.y)),
    )
}

/// The doorway can be claimed after the foundation was cleared, while
/// the entering vehicle was turning. It may already hold its own claim
/// there when entering from the south-east.
pub(crate) fn bunker_entry_blocked(w: &World, id: ObjectId, row: u8, target: Pos) -> bool {
    // design: C7-P7, S-0606 claim 6 and table T1, S-0209 claim 1.
    let Some(o) = w.obj(id) else { return true };
    let door = target.cell();
    let own = super::held_claims(w, id).contains(&(door, o.layer));
    if w.cells.occ(door, o.layer).is_some_and(|occ| {
        occ.vehicles > u8::from(own)
            || occ
                .marks
                .iter()
                .flatten()
                .any(|m| matches!(m.by, crate::cells::Marker::Infantry(..)))
    }) {
        return true;
    }
    let points = Points::Owned(bunker::track_points(BunkerTrack::Entry(row)));
    intersects(w, o, door, samples(o.pos, &points, 0, (target.x, target.y))).is_some()
}

/// Check a hover's next heading before it consumes a step.
pub(crate) fn hover_blocker(w: &World, o: &Object, cell: CellXY) -> Option<ObjectId> {
    hover_step(w, o, Pos::centre(cell, 0))
}

/// A turn or a step taken on retained speed can overshoot the heading
/// point. Check where the hover would actually travel.
pub(crate) fn hover_step(w: &World, o: &Object, end: Pos) -> Option<ObjectId> {
    intersects(w, o, end.cell(), heading(o.pos, end, HOVER_STRIDE))
}

/// Check the actual standing point before the walker reserves it.
pub(crate) fn walk_blocker(w: &World, o: &Object, target: Pos) -> Option<ObjectId> {
    foot_path(w, o, o.pos, target)
}

pub(crate) fn foot_path(w: &World, o: &Object, start: Pos, target: Pos) -> Option<ObjectId> {
    intersects(w, o, target.cell(), heading(start, target, FOOT_STRIDE))
}

/// Only standing positions can obstruct a clear exit indefinitely.
/// Ordinary vehicle queues keep their existing detour and yield rules.
pub(crate) fn check_exits(w: &World, id: ObjectId, from: CellXY, mode: crate::path::Mode) -> bool {
    if w.rules().quirks.crossing_tracks_unchecked || mode != crate::path::Mode::Avoid {
        return false;
    }
    let Some(o) = w.obj(id) else { return false };
    if o.pos.cell() != from {
        return false;
    }
    // design: C7-P7. Check the first step from the current cell. Hovers can
    // stop off centre and are also blocked by stationary drive/ship vehicles,
    // and an off-centre hover two cells away can obstruct a neighbour step.
    // spec: S-0208 table P, S-0212 Terms and claim 22 (eight neighbours)
    if o.walk.is_some() || o.hover.is_some() {
        return true;
    }
    if !non_train_vehicle(w, o) {
        return false;
    }
    // design: C7-P7. A standing off-centre hover two cells away can lie
    // within 2 * VEHICLE leptons of a neighbour cell's centre.
    // spec: S-0204 claim 3 (256 leptons a cell), S-0503 claim 7
    const EXIT_SCAN: i32 = 2;
    let side = i32::from(w.cells.footprint().coordinate_side());
    let xs = (from.x - EXIT_SCAN).max(0)..=(from.x + EXIT_SCAN).min(side - 1);
    let ys = (from.y - EXIT_SCAN).max(0)..=(from.y + EXIT_SCAN).min(side - 1);
    ys.flat_map(move |y| xs.clone().map(move |x| CellXY::new(x, y)))
        .any(|c| {
            w.cells.list(c, o.layer).iter().any(|&p| {
                p != id
                    && w.obj(p)
                        .is_some_and(|b| b.walk.is_some() || b.hover.is_some())
            })
        })
}

/// A detour may start with a straight step even when a longer curve
/// would be blocked. On foot any reachable standing position works.
pub(crate) fn blocked_detour(
    w: &World,
    id: ObjectId,
    from: CellXY,
    d: u8,
    next: CellXY,
    layer: Layer,
) -> bool {
    let Some(o) = w.obj(id) else { return false };
    if from != o.pos.cell() {
        return non_train_vehicle(w, o)
            && (corner_blocked(w, o, from, next, layer) || centre_blocked(w, o, next, layer));
    }
    if o.walk.is_some() {
        crate::walk::no_clear_approach(w, id, next, layer)
    } else if o.hover.is_some() {
        hover_blocker(w, o, next).is_some()
    } else {
        o.drive.is_some() && non_train_vehicle(w, o) && blocker(w, id, d, None).is_some()
    }
}

fn non_train_vehicle(w: &World, o: &Object) -> bool {
    o.kind == Kind::Vehicle
        && w.rules()
            .unit(o.kind, o.type_index)
            .is_some_and(|u| !u.train)
}

fn enter_target(o: &Object) -> Option<ObjectId> {
    match (o.beh.seen(), o.dest) {
        (Some(Behaviour::Enter), Some(Target::Object(target))) => Some(target),
        _ => None,
    }
}

// design: C7-P7. Even a later diagonal between clear cells can be
// impassable. Check the two flanking cells for a parked unit at the
// shared corner, or a detour can alternate between two blocked exits.
fn corner_blocked(w: &World, o: &Object, a: CellXY, b: CellXY, layer: Layer) -> bool {
    if a.x == b.x || a.y == b.y {
        return false;
    }
    let entering = enter_target(o);
    // spec: S-0204 claim 3, S-0208 table P, S-0210 claims 1 and 2.
    let corner = (a.x.max(b.x) * 256, a.y.max(b.y) * 256);
    for cell in [CellXY::new(a.x, b.y), CellXY::new(b.x, a.y)] {
        for &peer in w.cells.list(cell, layer) {
            if Some(peer) == entering {
                continue;
            }
            let Some(p) = w.obj(peer) else { continue };
            let standing =
                p.walk.is_some() || p.hover.is_some() || (o.hover.is_some() && p.drive.is_some());
            if !standing || p.dest.is_some() || p.id == o.id {
                continue;
            }
            let gap = VEHICLE + if p.walk.is_some() { WALKER } else { VEHICLE };
            let dx = p.pos.x.abs_diff(corner.0);
            let dy = p.pos.y.abs_diff(corner.1);
            if dx < gap
                && dy < gap
                && dx * dx + dy * dy < gap * gap
                && !(occupancy::is_crusher(w, o.id) && occupancy::crushable_by(w, o.id, peer))
            {
                return true;
            }
        }
    }
    false
}

// design: C7-P7. A standing off-centre hover or walker in a neighbour of
// `cell` can lie within clearance of `cell`'s centre itself, obstructing
// every approach into `cell` (straight and diagonal alike).
pub(crate) fn cell_centre_blocked(w: &World, id: ObjectId, cell: CellXY, layer: Layer) -> bool {
    let Some(o) = w.obj(id) else { return false };
    non_train_vehicle(w, o) && centre_blocked(w, o, cell, layer)
}

fn centre_blocked(w: &World, o: &Object, cell: CellXY, layer: Layer) -> bool {
    let entering = enter_target(o);
    let centre = Pos::centre(cell, 0);
    // spec: S-0212 Terms (eight compass neighbours around a cell).
    for d in 0..8 {
        for &peer in w.cells.list(neighbour(cell, d), layer) {
            if Some(peer) == entering {
                continue;
            }
            let Some(p) = w.obj(peer) else { continue };
            let standing =
                p.walk.is_some() || p.hover.is_some() || (o.hover.is_some() && p.drive.is_some());
            if !standing || p.dest.is_some() || p.id == o.id {
                continue;
            }
            let gap = VEHICLE + if p.walk.is_some() { WALKER } else { VEHICLE };
            let dx = p.pos.x.abs_diff(centre.x);
            let dy = p.pos.y.abs_diff(centre.y);
            if dx < gap
                && dy < gap
                && dx * dx + dy * dy < gap * gap
                && !(occupancy::is_crusher(w, o.id) && occupancy::crushable_by(w, o.id, peer))
            {
                return true;
            }
        }
    }
    false
}

/// A pre-existing stack or a hover stopped off centre must be able to
/// separate. While inside the allowance the move can only open the gap.
fn separates(proposed: &[XY], pos: Pos, gap: u32) -> bool {
    // design: C7-P7, S-0009 claim 46 and S-0503 claims 6 and 7.
    // Cap the squared distance at the clearance radius, so a return
    // into the footprint later in the same step also fails the test.
    let Some((&first, rest)) = proposed.split_first() else {
        return false;
    };
    let dist2 = |(x, y): XY| {
        let dx = x.abs_diff(pos.x).min(gap);
        let dy = y.abs_diff(pos.y).min(gap);
        (dx * dx + dy * dy).min(gap * gap)
    };
    let start = dist2(first);
    if start == gap * gap {
        return false;
    }
    let mut last = start;
    for &pt in rest {
        let next = dist2(pt);
        if next < last {
            return false;
        }
        last = next;
    }
    last > start
}

/// Whether peer `b` blocks the materialized trajectory `proposed` (with
/// bounding box `bounds`) of mover `o`.
fn peer_blocks(
    o: &Object,
    walking: bool,
    own: u32,
    proposed: &[XY],
    bounds: Bounds,
    b: &Object,
) -> bool {
    let foot = b.kind == Kind::Infantry;
    let gap = own + if foot { WALKER } else { VEHICLE };
    let gap2 = gap * gap;
    let near = |(bx, by): XY| {
        if bx.abs_diff(bx.clamp(bounds.0, bounds.1)) >= gap
            || by.abs_diff(by.clamp(bounds.2, bounds.3)) >= gap
        {
            return false;
        }
        proposed.iter().any(|&(ax, ay)| {
            let dx = ax.abs_diff(bx);
            let dy = ay.abs_diff(by);
            dx < gap && dy < gap && dx * dx + dy * dy < gap2
        })
    };
    if let Some(tr) = b.drive.as_ref().and_then(|state| state.track.as_ref()) {
        let points = tr.view();
        let next = tr.next as usize;
        !track_aabb(b.pos, &points, next, tr.target)
            .is_some_and(|peer| aabb_disjoint(bounds, peer, gap))
            && samples(b.pos, &points, next, tr.target).any(near)
    } else if let Some(point) = b.hover.as_ref().and_then(|h| h.point) {
        !aabb_disjoint(bounds, line_aabb(b.pos, point), gap)
            && heading(b.pos, point, HOVER_STRIDE).any(near)
    } else if let Some(point) = b.walk.as_ref().and_then(|s| s.target) {
        !aabb_disjoint(bounds, line_aabb(b.pos, point), gap)
            && heading(b.pos, point, FOOT_STRIDE).any(near)
    } else {
        (b.walk.is_some()
            || b.hover.is_some()
            || ((walking || o.hover.is_some()) && b.drive.is_some()))
            && near((b.pos.x, b.pos.y))
            && !separates(proposed, b.pos, gap)
    }
}

/// Eligible neighbours in row, cell and listing order. Both one-off
/// checks and repeated walker checks stop at the first blocker.
fn peers<'a>(
    w: &'a World,
    o: &'a Object,
    first: CellXY,
) -> impl Iterator<Item = &'a Object> + Clone + 'a {
    let crusher = o.kind != Kind::Infantry && occupancy::is_crusher(w, o.id);
    let enter_target = enter_target(o);
    let side = i32::from(w.cells.footprint().coordinate_side());
    let xs = (first.x - REACH).max(0)..=(first.x + REACH).min(side - 1);
    let ys = (first.y - REACH).max(0)..=(first.y + REACH).min(side - 1);
    ys.flat_map(move |y| xs.clone().map(move |x| CellXY::new(x, y)))
        .flat_map(move |c| w.cells.list(c, o.layer))
        .filter_map(move |&peer| {
            if peer == o.id || enter_target == Some(peer) {
                return None;
            }
            let b = w.obj(peer)?;
            // spec: S-0209 claim 5 (VP17 and VP25), S-0210 claims 1 and 2
            (matches!(b.kind, Kind::Vehicle | Kind::Infantry)
                && !(crusher && occupancy::crushable_by(w, o.id, peer)))
            .then_some(b)
        })
}

/// Repeated foot paths to one cell. Cache the first peers inline. Probe
/// the rest in listing order and only store them if a second path needs
/// them, so even a clear first path through a crowd needs no peer buffer.
pub(crate) fn walk_blockers<'a>(
    w: &'a World,
    o: &'a Object,
    cell: CellXY,
) -> impl FnMut(Pos, Pos) -> Option<ObjectId> + 'a {
    let mut cached = [None; 8]; // nocite: inline peer capacity, not a limit
    let mut overflow = Vec::new();
    let mut rest = peers(w, o, cell).fuse();
    let mut probed = false;
    move |start, target| {
        let mut slots = cached.iter_mut();
        let mut probe = None;
        let mut tail = 0;
        let replay = std::iter::from_fn(|| {
            if let Some(slot) = slots.next() {
                if slot.is_none() {
                    *slot = rest.next();
                }
                return *slot;
            }
            if !probed {
                // Leave rest at the first peer beyond the inline prefix.
                probe = Some(rest.clone());
                probed = true;
            }
            if let Some(cursor) = &mut probe {
                return cursor.next();
            }
            if tail == overflow.len() {
                overflow.push(rest.next()?);
            }
            let peer = overflow[tail];
            tail += 1;
            Some(peer)
        });
        first_blocker(o, heading(start, target, FOOT_STRIDE), replay)
    }
}

/// The first mover has priority until its remaining path clears ours.
/// A standing walker may be on the way to a different position in the
/// same cell. The cell test alone does not catch that crossing.
fn intersects(
    w: &World,
    o: &Object,
    first: CellXY,
    proposed: impl Iterator<Item = XY>,
) -> Option<ObjectId> {
    first_blocker(o, proposed, peers(w, o, first))
}

fn first_blocker<'a>(
    o: &Object,
    proposed: impl Iterator<Item = XY>,
    mut peers: impl Iterator<Item = &'a Object>,
) -> Option<ObjectId> {
    let first = peers.next()?;
    let mut buf = [(0, 0); SAMPLE_CAP];
    let mut heap = Vec::new();
    let (proposed, bounds) = collect_samples(proposed, &mut buf, &mut heap)?;
    let walking = o.kind == Kind::Infantry;
    let own = if walking { WALKER } else { VEHICLE };
    std::iter::once(first)
        .chain(peers)
        .find(|b| peer_blocks(o, walking, own, proposed, bounds, b))
        .map(|b| b.id)
}

/// A worker may walk into its miner's cell. Its remaining step then
/// crosses the start of every possible detour, even before the worker
/// reaches the cell. Let it finish that step before searching again.
fn worker_entering(w: &World, id: ObjectId) -> bool {
    // design: C7-P7, S-0208 claim 4, S-0209 row WP2, S-0402 claim 14.
    let Some(o) = w.obj(id) else { return false };
    let Some(group) = &o.econ.group else {
        return false;
    };
    let here = o.pos.cell();
    group.members.iter().filter_map(|m| w.obj(m.id?)).any(|p| {
        p.on_map
            && p.layer == o.layer
            && p.walk.as_ref().is_some_and(|walk| {
                // design: C7-P7, S-0203 claims 10 and 12. The worker's turn
                // may precede or follow the miner's. A stalled worker must
                // still allow the usual re-path.
                walk.target.is_some_and(|t| t.cell() == here)
                    && walk.moved_tick.is_some_and(|t| w.tick.wrapping_sub(t) <= 1)
            })
    })
}

/// Wait out a normal crossing without discarding the route. A vehicle
/// that remains in the way (e.g. power loss) gets the usual re-path.
pub(crate) fn wait_for_clearance(w: &mut World, id: ObjectId) {
    // design: C7-P7. Use the existing blockage timer of S-0212 claim 22.
    let tick = w.tick;
    let delay = w.rules().general.blockage_delay;
    if let Some(o) = w.obj_mut(id)
        && tick.wrapping_sub(*o.path.blocked_since.get_or_insert(tick)) >= delay
        && !worker_entering(w, id)
    {
        super::blocked_step(w, id);
    } else {
        super::wait(w, id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit;

    #[test]
    fn inline_and_overflow_samples_keep_their_order_and_bounds() {
        let mut buf = [(0, 0); SAMPLE_CAP];
        let mut heap = Vec::new();
        assert!(collect_samples(std::iter::empty(), &mut buf, &mut heap).is_none());
        for len in [1, SAMPLE_CAP, SAMPLE_CAP + 1, SAMPLE_CAP + 2, SAMPLE_CAP] {
            let input: Vec<XY> = (0..len as i32).map(|i| (i, -i)).collect();
            let (points, bounds) =
                collect_samples(input.iter().copied(), &mut buf, &mut heap).unwrap();
            assert_eq!(points, input);
            let last = len as i32 - 1;
            assert_eq!(bounds, (0, last, -last, 0));
            assert_eq!(heap.is_empty(), len <= SAMPLE_CAP);
        }
    }

    // spec: S-0207 T1/T2, S-0417 T1 and S-0606 T1/T2. Include every point
    // of every remaining suffix, even the ones between clearance samples.
    #[test]
    fn track_bounds_cover_each_turn_and_its_remaining_suffixes() {
        let check = |points: Points| {
            let start = Pos::new(0, 0, 0);
            let target = (0, 0);
            for next in 0..=points.len() {
                let b = track_aabb(start, &points, next, target).unwrap();
                for i in next..points.len() {
                    let (x, y, _) = points.get(i);
                    assert_eq!(include(b, (x, y)), b, "suffix {next}, point {i}");
                }
            }
        };
        for d in 0..8 {
            for e in (0..8).map(Some).chain([None]) {
                check(Points::Shape(tracks::shape(d, e).0));
            }
        }
        check(Points::Owned(crate::econ::release::exit_track_points()));
        for track in (1..=4)
            .map(BunkerTrack::Entry)
            .chain([BunkerTrack::Release])
        {
            check(Points::Owned(bunker::track_points(track)));
        }
    }

    // spec: S-0208 table P, S-0209 claim 13, C7-P7 (clear first approach in a crowd)
    #[test]
    fn first_foot_path_is_clear_past_twelve_stationary_peers() {
        let mut w = testkit::game_with(&testkit::ruleset(), 20, 7);
        let here = CellXY::new(20, 20);
        let next = CellXY::new(21, 20);
        let id = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, here, 0);
        for x in 18..=23 {
            for y in 18..=19 {
                testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, CellXY::new(x, y), 0);
            }
        }
        let o = w.obj(id).unwrap();
        assert_eq!(peers(&w, o, next).count(), 12);
        let target = Pos::centre(next, 0);
        let upper = Pos::new(target.x + 64, target.y - 64, 0);
        assert_eq!(walk_blockers(&w, o, next)(o.pos, upper), None);
        assert!(!crate::walk::no_clear_approach(&w, id, next, Layer::Ground));
    }

    // spec: S-0209 claim 13 (listing order), S-0208 table P, C7-P7 (first crossing has priority)
    #[test]
    fn lazy_foot_checks_match_single_scans_before_and_after_the_inline_peers() {
        let mut w = testkit::game_with(&testkit::ruleset(), 20, 7);
        let here = CellXY::new(20, 20);
        let next = CellXY::new(21, 20);
        let id = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, here, 0);
        let early = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, CellXY::new(21, 17), 0);
        for x in 18..=23 {
            for y in 18..=19 {
                testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, CellXY::new(x, y), 0);
            }
        }
        let target = Pos::centre(next, 0);
        // Keep the first peer at the edge of the scan, with a path to the
        // upper corner of the target cell. The lower corner misses it.
        let upper = Pos::new(target.x + 64, target.y - 64, 0);
        let lower = Pos::new(target.x + 64, target.y + 64, 0);
        w.obj_mut(early).unwrap().walk.as_mut().unwrap().target = Some(upper);
        // Both centre peers block both routes. The upper route must hit
        // early first, the lower one the more recently listed centre peer.
        let older = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, next, 0);
        let late = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, next, 0);
        assert_eq!(w.cells.list(next, Layer::Ground), &[late, older]);
        let o = w.obj(id).unwrap();
        let mut check = walk_blockers(&w, o, next);
        for (end, expected) in [(upper, early), (lower, late), (lower, late), (upper, early)] {
            assert_eq!(walk_blocker(&w, o, end), Some(expected));
            assert_eq!(check(o.pos, end), Some(expected));
        }
    }
}
