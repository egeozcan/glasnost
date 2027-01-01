//! The line-of-fire walk (S-0306 claim 22), used by the range test
//! (S-0307 claim 11), invisible projectiles (S-0306 claim 9) and flight
//! (S-0306 T1).

use glasnost_map::CellXY;

use crate::combat::data::ProjectileRules;
use crate::world::{HouseId, Pos, World};

/// The elevation level of a cell (S-0307 Terms): its height level, plus 4
/// for a cell with the elevation-deck mark (a high-bridge overlay's own
/// cell, not the other cells of its bridge marking).
pub fn elevation_level(w: &World, c: CellXY) -> i32 {
    let level = w.cells.cell(c).map_or(0, |cell| i32::from(cell.level));
    // spec: S-0307 Terms (elevation level: height level plus 4 for a cell with the elevation-deck mark)
    level + if w.cells.elevation_deck(c) { 4 } else { 0 }
}

/// The plain height level of a cell.
fn height_level(w: &World, c: CellXY) -> i32 {
    w.cells.cell(c).map_or(0, |cell| i32::from(cell.level))
}

/// Whether the cell holds a wall overlay, and the overlay's registration
/// index.
pub fn wall_overlay(w: &World, c: CellXY) -> Option<u8> {
    let o = w.cells.cell(c)?.overlay;
    // spec: S-0009 claim 12 (the value 255 means no overlay, not an index into the overlay type list)
    crate::walls::is_wall(w, o).then_some(o)
}

/// Whether one sample cell blocks (S-0306 claim 22), with `prev` the
/// previous sample's cell and `x1`, `x2` the walk's end cells.
#[allow(clippy::too_many_arguments)]
pub fn sample_blocks(
    w: &World,
    p: &ProjectileRules,
    house: Option<HouseId>,
    cell: CellXY,
    prev: CellXY,
    x1: CellXY,
    x2: CellXY,
) -> bool {
    if p.cliffs {
        let e = elevation_level(w, cell);
        // spec: S-0306 claim 22 (a cliff: at least 4 above the previous sample's cell and strictly above the start cell's)
        if e >= elevation_level(w, prev) + 4 && e > elevation_level(w, x1) {
            return true;
        }
    }
    if p.walls
        && cell != x2
        && wall_overlay(w, cell).is_some()
        // spec: S-0306 claim 22 (a wall: the start cell's height level not above the end cell's)
        && height_level(w, x1) <= height_level(w, x2)
    {
        let transparent = w.rules().combat.general.allied_wall_transparency
            && w.cells
                .idx(cell)
                .and_then(|i| w.cells.wall_owner[i])
                .is_some_and(|owner| w.allied(Some(owner), house));
        // spec: S-0306 claim 22 (an allied wall does not block while allied wall transparency is on)
        if !transparent {
            return true;
        }
    }
    false
}

/// The walk from `a` to `b`: the first blocked sample's cell, if any.
pub fn walk(
    w: &World,
    p: &ProjectileRules,
    house: Option<HouseId>,
    a: Pos,
    b: Pos,
) -> Option<CellXY> {
    if !p.cliffs && !p.walls {
        return None;
    }
    let (ca, cb) = (a.cell(), b.cell());
    samples(w, a, b).find_map(|(c, prev)| sample_blocks(w, p, house, c, prev, ca, cb).then_some(c))
}

/// Intersect the original sample indices with the map's coordinate square.
/// Only capped differences are wide enough to guarantee a non-wrapping line.
fn clipped_indices(a: Pos, dx: i64, dy: i64, n: i64, side: u16) -> std::ops::Range<i64> {
    // spec: S-0009 claim 2, S-0204 claim 2 (cell zero includes −255 … 255)
    let (low, high) = (-256, i64::from(side) * 256);
    let mut indices = 0..n;
    for (origin, step) in [(i64::from(a.x), dx), (i64::from(a.y), dy)] {
        // spec: S-0306 claim 22 (low < origin + i × step < high)
        let (near, far) = if step > 0 {
            (low - origin, high - origin)
        } else if step < 0 {
            (origin - high, origin - low)
        } else if low < origin && origin < high {
            continue;
        } else {
            return 0..0;
        };
        // Both limits are exclusive. Floor division also handles a start
        // inside the square, where the near boundary is behind the shot.
        // spec: S-0306 claim 22
        indices.start = indices.start.max(near.div_euclid(step.abs()) + 1);
        indices.end = indices.end.min((far - 1).div_euclid(step.abs()) + 1);
    }
    if indices.is_empty() || side == 0 {
        return 0..0;
    }
    // spec: S-0306 claim 22, S-0009 claim 7 (negative levels). The first
    // sample beyond the square can rise to zero from a negative level.
    // All subsequent samples have both elevations zero and no wall.
    if indices.end < n {
        indices.end += 1;
    }
    indices
}

/// Each sample and its predecessor, in walk order.
fn samples(w: &World, a: Pos, b: Pos) -> impl Iterator<Item = (CellXY, CellXY)> {
    let (ca, cb) = (a.cell(), b.cell());
    // spec: S-0306 claim 22 (n = max(|Δcₓ|, |Δc_y|) samples; none when both are in one cell)
    let n = i64::from((cb.x - ca.x).abs().max((cb.y - ca.y).abs()));
    // spec: S-0306 claim 22 (each component of (X₂ − X₁) / n truncated toward zero)
    let step_x = super::projectile::difference(w, b.x, a.x) / n.max(1);
    let step_y = super::projectile::difference(w, b.y, a.y) / n.max(1);
    let indices = if w.object_cap_active() {
        clipped_indices(a, step_x, step_y, n, w.cells.footprint().coordinate_side())
    } else {
        0..n
    };
    let cell_at = move |i: i64| {
        // Only x and y determine the cell. The final casts preserve legacy wrapping.
        let x = (i64::from(a.x) + i * step_x) as i32;
        let y = (i64::from(a.y) + i * step_y) as i32;
        Pos::new(x, y, 0).cell()
    };
    // spec: S-0306 claim 22 (the original i − 1, or X₁ at i = 0)
    let prev = cell_at((indices.start - 1).max(0));
    indices.scan(prev, move |prev, i| {
        let c = cell_at(i);
        Some((c, std::mem::replace(prev, c)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit;

    // spec: S-0306 claim 22, S-0204 claim 2 (entry, predecessor and sample count)
    #[test]
    fn capped_extreme_walk_visits_only_the_map_and_first_exit() {
        let mut w = testkit::game_with(&testkit::ruleset(), 40, 7);
        let middle = Pos::centre(CellXY::new(40, 40), 0);
        let left = Pos::new(i32::MIN, middle.y, 0);
        let right = Pos::new(i32::MAX, middle.y, 0);
        let cell = |x| CellXY::new(x, 40);
        // spec: S-0205 claim 1, S-0306 claim 22 (the legacy difference
        // wraps to one lepton, so the step is zero and no prefix is skipped)
        assert_eq!(
            samples(&w, right, left).nth(1),
            Some((right.cell(), right.cell()))
        );
        w.activate_object_cap();
        // These rays step by exactly one cell. Count the iterator used by
        // walk, including the predecessor pair at the clipped entry.
        for (start, first, prev, count) in [(left, 0, -1, 40), (right, 79, 80, 39)] {
            let mut line = samples(&w, start, middle);
            assert_eq!(line.next(), Some((cell(first), cell(prev))));
            assert_eq!(line.count() + 1, count);
        }
        // Crossing both boundaries from the right samples x = 255 and
        // x = −1 in cell zero, then x = −257 on the first step outside.
        let mut line = samples(&w, right, left);
        assert_eq!(line.nth(80), Some((cell(0), cell(0))));
        assert_eq!(line.next(), Some((cell(-1), cell(0))));
        assert_eq!(line.next(), None);
        let outside = Pos::new(left.x, -256, 0);
        assert_eq!(
            samples(&w, outside, Pos::new(right.x, -255, 0)).next(),
            None
        );
    }

    // spec: S-0306 claim 22, S-0204 claim 2 (clipping preserves the original
    // sample positions and predecessors, including a zero step on either axis)
    #[test]
    fn capped_samples_match_the_unclipped_walk() {
        let mut w = testkit::game_with(&testkit::ruleset(), 8, 7);
        let side = i32::from(w.cells.footprint().coordinate_side());
        let inside = |c: CellXY| (0..side).contains(&c.x) && (0..side).contains(&c.y);
        let points = [-821, -256, -255, 0, 511, side * 256 - 1, side * 256, 5839];
        let positions: Vec<_> = points
            .into_iter()
            .flat_map(|x| points.map(|y| Pos::new(x, y, 0)))
            .collect();
        let legacy = w.clone();
        w.activate_object_cap();
        for &a in &positions {
            for &b in &positions {
                let expected =
                    samples(&legacy, a, b).filter(|&(c, prev)| inside(c) || inside(prev));
                assert!(samples(&w, a, b).eq(expected), "{a:?} to {b:?}");
            }
        }
    }
}
