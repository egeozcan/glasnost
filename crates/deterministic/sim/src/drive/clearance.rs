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

type XY = (i32, i32);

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
    // design: C7-P7. Check the first step from the current cell.
    // spec: S-0208 table P, S-0212 Terms and claim 22 (eight neighbours)
    o.walk.is_some()
        || (o.kind == Kind::Vehicle
            && (0..8).any(|d| {
                w.cells.list(neighbour(from, d), o.layer).iter().any(|&p| {
                    w.obj(p)
                        .is_some_and(|b| b.walk.is_some() || b.hover.is_some())
                })
            }))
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
        return o.kind == Kind::Vehicle && corner_blocked(w, o, from, next, layer);
    }
    if o.walk.is_some() {
        crate::walk::no_clear_approach(w, id, next, layer)
    } else if o.hover.is_some() {
        hover_blocker(w, o, next).is_some()
    } else {
        o.drive.is_some()
            && w.rules()
                .unit(o.kind, o.type_index)
                .is_some_and(|u| !u.train)
            && blocker(w, id, d, None).is_some()
    }
}

// design: C7-P7. Even a later diagonal between clear cells can be
// impassable. Check the two flanking cells for a parked unit at the
// shared corner, or a detour can alternate between two blocked exits.
fn corner_blocked(w: &World, o: &Object, a: CellXY, b: CellXY, layer: Layer) -> bool {
    if a.x == b.x || a.y == b.y {
        return false;
    }
    // spec: S-0204 claim 3, S-0208 table P, S-0210 claims 1 and 2.
    let corner = (a.x.max(b.x) * 256, a.y.max(b.y) * 256);
    for cell in [CellXY::new(a.x, b.y), CellXY::new(b.x, a.y)] {
        for &peer in w.cells.list(cell, layer) {
            let Some(p) = w.obj(peer) else { continue };
            if (p.walk.is_none() && p.hover.is_none()) || p.dest.is_some() || p.id == o.id {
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

/// A pre-existing stack or a hover stopped off centre must be able to
/// separate. While inside the allowance the move can only open the gap.
fn separates(proposed: impl Iterator<Item = XY>, pos: Pos, gap: u32) -> bool {
    // design: C7-P7, S-0009 claim 46 and S-0503 claims 6 and 7.
    // Cap the squared distance at the clearance radius, so a return
    // into the footprint later in the same step also fails the test.
    let mut distances = proposed.map(|(x, y)| {
        let dx = x.abs_diff(pos.x).min(gap);
        let dy = y.abs_diff(pos.y).min(gap);
        (dx * dx + dy * dy).min(gap * gap)
    });
    let Some(start) = distances.next() else {
        return false;
    };
    if start == gap * gap {
        return false;
    }
    let mut last = start;
    for next in distances {
        if next < last {
            return false;
        }
        last = next;
    }
    last > start
}

/// The first mover has priority until its remaining path clears ours.
/// A standing walker may be on the way to a different position in the
/// same cell. The cell test alone does not catch that crossing.
fn intersects(
    w: &World,
    o: &Object,
    first: CellXY,
    proposed: impl Iterator<Item = XY> + Clone,
) -> Option<ObjectId> {
    let walking = o.kind == Kind::Infantry;
    let own = if walking { WALKER } else { VEHICLE };
    let bounds = proposed
        .clone()
        .fold((o.pos.x, o.pos.x, o.pos.y, o.pos.y), |b, p| {
            (b.0.min(p.0), b.1.max(p.0), b.2.min(p.1), b.3.max(p.1))
        });
    let crusher = !walking && occupancy::is_crusher(w, o.id);
    // design: C7-P7. An ordinary track stays within one cell of its first
    // step. Another track can reach two cells from its current cell.
    // spec: S-0207 claim 7 and tables T1, T2 (one or two steps)
    const REACH: i32 = 3;
    for y in first.y - REACH..=first.y + REACH {
        for x in first.x - REACH..=first.x + REACH {
            for &peer in w.cells.list(CellXY::new(x, y), o.layer) {
                if peer == o.id {
                    continue;
                }
                let Some(b) = w.obj(peer) else { continue };
                // spec: S-0209 claim 5 (VP17 and VP25), S-0210 claims 1 and 2
                if !matches!(b.kind, Kind::Vehicle | Kind::Infantry)
                    || (o.beh.seen() == Some(Behaviour::Enter)
                        && o.dest == Some(Target::Object(peer)))
                    || (crusher && occupancy::crushable_by(w, o.id, peer))
                {
                    continue;
                }
                let foot = b.kind == Kind::Infantry;
                let gap = own + if foot { WALKER } else { VEHICLE };
                let near = |(bx, by): XY| {
                    if bx.abs_diff(bx.clamp(bounds.0, bounds.1)) >= gap
                        || by.abs_diff(by.clamp(bounds.2, bounds.3)) >= gap
                    {
                        return false;
                    }
                    proposed.clone().any(|(ax, ay)| {
                        let dx = ax.abs_diff(bx);
                        let dy = ay.abs_diff(by);
                        dx < gap && dy < gap && dx * dx + dy * dy < gap * gap
                    })
                };
                if let Some(tr) = b.drive.as_ref().and_then(|state| state.track.as_ref()) {
                    if samples(b.pos, &tr.view(), tr.next as usize, tr.target).any(&near) {
                        return Some(peer);
                    }
                } else if let Some(point) = b.hover.as_ref().and_then(|h| h.point) {
                    if heading(b.pos, point, HOVER_STRIDE).any(&near) {
                        return Some(peer);
                    }
                } else if let Some(point) = b.walk.as_ref().and_then(|s| s.target) {
                    if heading(b.pos, point, FOOT_STRIDE).any(&near) {
                        return Some(peer);
                    }
                } else if (b.walk.is_some()
                    || b.hover.is_some()
                    || ((walking || o.hover.is_some()) && b.drive.is_some()))
                    && near((b.pos.x, b.pos.y))
                    && !separates(proposed.clone(), b.pos, gap)
                {
                    return Some(peer);
                }
            }
        }
    }
    None
}

/// Wait out a normal crossing without discarding the route. A vehicle
/// that remains in the way (e.g. power loss) gets the usual re-path.
pub(crate) fn wait_for_clearance(w: &mut World, id: ObjectId) {
    // design: C7-P7. Use the existing blockage timer of S-0212 claim 22.
    let tick = w.tick;
    let delay = w.rules().general.blockage_delay;
    if let Some(o) = w.obj_mut(id)
        && tick.wrapping_sub(*o.path.blocked_since.get_or_insert(tick)) >= delay
    {
        super::blocked_step(w, id);
    } else {
        super::wait(w, id);
    }
}
