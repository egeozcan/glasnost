//! Starting units (S-0009 claims 45 and 46): each house's base unit and the
//! units bought with its budget, placed around its base cell while the map
//! loads, with their draws in the order claim 46 gives.

use glasnost_map::CellXY;
use glasnost_num::geom::root_floor;

use crate::objects;
use crate::regions::STEPS;
use crate::rules::{Behaviour, Kind};
use crate::walk;
use crate::world::{GameSetup, HouseId, HouseRole, Layer, ObjectId, Pos, World};

/// Failed placements after which a house stops buying (S-0009 claim 45).
const FAILURE_LIMIT: u32 = 20; // spec: S-0009 Constants (starting-unit failure limit)

/// Purchases in a row that do not lower the budget after which our engine
/// stops a house's buying (S-0009 Edge cases: a limit of our engine).
const NON_FALLING_LIMIT: u32 = 1000; // spec: S-0009 Constants (purchases without a fall in the budget)

/// The largest radius of the placement search (S-0009 claim 46).
const LAST_RADIUS: i32 = 31; // spec: S-0009 Constants (placement search radii: first radius … 31)

/// The first radius of a budget unit's placement search (S-0009 claim 46).
const UNIT_RADIUS: i32 = 4; // spec: S-0009 Constants (first radius 4 for budget units)

/// The first radius of a base unit's search when its direct placement
/// fails (S-0009 claim 46).
const BASE_RADIUS: i32 = 1; // spec: S-0009 Constants (first radius 1 for a base unit)

/// The tech level of the neutral and special houses (S-0009 Terms).
const NON_PLAYER_TECH: i32 = 1; // spec: S-0009 Constants (tech level of the neutral and special houses)

/// The displacement direction threshold of the second pass (S-0009 claim
/// 46).
const TOWARDS_HIGHER: i32 = 50; // spec: S-0009 Constants (displacement direction threshold 50)

/// The nearest ground occupant's distance δ of an object (S-0009 Formulas,
/// *Nearest ground occupant*): ⌊r(a² + b²)⌋ with (a, b) its reference
/// point's place within its own cell, measured to the cell corner; the
/// height plays no part.
fn corner_distance(w: &World, id: ObjectId) -> u64 {
    let p = w.reference_point(id);
    // spec: S-0009 Formulas (a = X mod 256, b = Y mod 256, least non-negative residues)
    let a = u64::from(p.x.rem_euclid(256).unsigned_abs());
    let b = u64::from(p.y.rem_euclid(256).unsigned_abs()); // spec: S-0009 Formulas (b = Y mod 256)
    let q = w.rules().quirks;
    // spec: S-0009 Formulas (δ = ⌊r(a² + b²)⌋, r the table square root of S-0204 F1)
    root_floor(a * a + b * b, q.table_root_distance, w.rules().mode)
}

/// Whether a cell accepts a starting unit (S-0009 claim 46): it is usable
/// (the height-aware test) and has no ground occupant, or the unit is
/// infantry and the cell's nearest ground occupant is infantry. Ground
/// occupants are the infantry units, vehicles, aircraft and buildings of
/// the cell's ground layer (deck objects never count); the nearest is the
/// one with the smallest distance to the cell corner. Ties: the occupant
/// that came into the cell last wins among infantry, vehicles and aircraft,
/// any of them wins over a building, and between buildings the first come
/// wins, which is the ground list's order (S-0209 claim 13) with a strict
/// comparison. With `quirks.starting_infantry_share_centre` off an infantry
/// unit also needs a standing position by S-0208 claim 3 for class centre
/// (no flag row, and not all three side positions taken); testing takes no
/// draw.
fn accepts(w: &World, c: CellXY, infantry: bool) -> bool {
    if !w.cells.usable(c) {
        return false;
    }
    let mut nearest: Option<(u64, Kind)> = None;
    // spec: S-0009 claim 46 and Terms (ground occupants: infantry, vehicles, aircraft and buildings on the ground layer)
    for &id in w.cells.list(c, Layer::Ground) {
        let Some(o) = w.obj(id) else { continue };
        if !matches!(
            o.kind,
            Kind::Infantry | Kind::Vehicle | Kind::Aircraft | Kind::Building
        ) {
            continue;
        }
        let d = corner_distance(w, id);
        // spec: S-0009 claim 46 (ties: the later of infantry, vehicles and aircraft, these before buildings, the earlier building; the list's order)
        if nearest.is_none_or(|(b, _)| d < b) {
            nearest = Some((d, o.kind));
        }
    }
    // spec: S-0009 claim 46 (no ground occupant, or an infantry unit whose nearest ground occupant is infantry)
    let ok = match nearest {
        None => true,
        Some((_, k)) => infantry && k == Kind::Infantry,
    };
    if !ok || !infantry || w.rules().quirks.starting_infantry_share_centre {
        return ok;
    }
    // spec: S-0009 Edge cases (switch off: S-0208 claim 3 must give a position: no flag row, and a side position free)
    !crate::occupancy::no_position_by_flags(w, c, Layer::Ground)
        && w.cells
            .occ(c, Layer::Ground)
            .is_some_and(|r| crate::cells::position::SIDES.iter().any(|&p| !r.taken(p)))
}

/// The placement search of S-0009 claim 46 around `b` with first radius
/// `r0`, with its draws: the start element, then for each radius the draw
/// k = R(0, 7), the eight first-pass candidates and the eight second-pass
/// candidates with four draws each. Returns the accepting cell. This is the
/// rank order of claim 46 (rank 0 for b; with q = 17·(r − r₀), ρ(r) at
/// q + 1, F(r, j) at q + 2 + j, G(r, j) at q + 10 + j): the draws taken are
/// those of every rank up to the accepting candidate's.
fn search(w: &mut World, b: CellXY, r0: i32, id: ObjectId) -> Option<CellXY> {
    let q = w.rules().quirks;
    let infantry = w.obj(id)?.kind == Kind::Infantry;
    // design: C7-P7. Keep the candidate order and draws of S-0009 claim 46.
    let fits =
        |w: &World, c| accepts(w, c, infantry) && crate::passability::ground_placement_ok(w, id, c);
    // spec: S-0009 claim 46 (the start element: b itself, no draw)
    if fits(w, b) {
        return Some(b);
    }
    let fp = *w.cells.footprint();
    // spec: S-0009 Formulas (clamp(v) = min(max(v, 1), W + H − 1))
    let clamp = |v: i32| v.max(1).min(fp.width + fp.height - 1);
    for r in r0..=LAST_RADIUS {
        // spec: S-0009 claim 46 and Constants (radius-start draw: one draw k = R(0, 7) per radius reached)
        let k = w.rng.ranged(0, 7, q.ranged_draw_half_span);
        let mut first = [CellXY::new(0, 0); 8]; // spec: S-0009 Constants (8 candidates per pass)
        for (j, f) in first.iter_mut().enumerate() {
            // spec: S-0009 claim 46 (b moved r cells along step direction (k + j) mod 8, clamped)
            let (sx, sy) = STEPS[((k as usize) + j) % 8];
            *f = CellXY::new(clamp(b.x + r * sx), clamp(b.y + r * sy));
        }
        for &c in &first {
            // spec: S-0009 claim 46 (a candidate equal to b other than the start element never takes the unit)
            if c != b && fits(w, c) {
                return Some(c);
            }
        }
        for &f in &first {
            // spec: S-0009 claim 46 (four draws: a_x = R(0, 1), p_x, a_y = R(0, 1), p_y)
            let ax = w.rng.ranged(0, 1, q.ranged_draw_half_span);
            let px = w.rng.percent();
            let ay = w.rng.ranged(0, 1, q.ranged_draw_half_span);
            let py = w.rng.percent();
            // spec: S-0009 Formulas (towards higher values when the percent draw is below 50)
            let x = clamp(if px < TOWARDS_HIGHER {
                f.x + ax
            } else {
                f.x - ax
            });
            let y = clamp(if py < TOWARDS_HIGHER {
                f.y + ay
            } else {
                f.y - ay
            });
            let c = CellXY::new(x, y);
            if c != b && fits(w, c) {
                return Some(c);
            }
        }
    }
    None
}

/// The standing position a starting unit takes on the cell that accepted
/// it (S-0009 claim 46): the centre with
/// `quirks.starting_infantry_share_centre`, with no draw; with the switch
/// off an infantry unit takes one draw R(0, 3) and the first free position
/// of that row of S-0208 table O (S-0009 Edge cases).
fn standing_position(w: &mut World, c: CellXY, infantry: bool) -> u8 {
    let centre = crate::cells::position::CENTRE;
    if !infantry || w.rules().quirks.starting_infantry_share_centre {
        // spec: S-0009 claim 46 (quirks.starting_infantry_share_centre: the centre position, no draw)
        return centre;
    }
    let q = w.rules().quirks;
    // spec: S-0009 Edge cases (switch off: the draw R(0, 3) of S-0208 claim 3, once, on the accepting cell)
    let k = w.rng.ranged(0, 3, q.ranged_draw_half_span);
    crate::occupancy::first_free(w, c, Layer::Ground, walk::row_for(centre, k)).unwrap_or(centre)
}

/// Puts a created starting unit on cell `c` at standing position `p`, with
/// body facing 0, at the terrain's height there, in the guard behaviour;
/// a vehicle of a visceroid type takes its draw R(0, 29) (S-0009 claim 46).
fn put(w: &mut World, id: ObjectId, c: CellXY, p: u8) {
    let stale = w.rules().quirks.stale_suspended_revert; // spec: S-0215 Edge cases (quirks.stale_suspended_revert)
    let Some(kind) = w.obj(id).map(|o| o.kind) else {
        return;
    };
    let (u, v) = if kind == Kind::Infantry {
        walk::standing_point(p)
    } else {
        // spec: S-0009 claim 46 (the centre of the cell)
        (128, 128)
    };
    let (x, y) = (256 * c.x + u, 256 * c.y + v); // spec: S-0204 claim 3 (a position within the cell)
    let pos = Pos::new(x, y, w.surface_at(x, y));
    let t = w.tick;
    let player = w.obj(id).and_then(|o| o.owner).is_some_and(|h| {
        let h = &w.houses[usize::from(h.0)];
        h.role == HouseRole::Player && h.human
    });
    // spec: S-0009 claim 45 (a player house's starting units start in guard, human or AI; the neutral and special houses' in area guard, as a test-only computer-controlled player house's, glossary: not human-controlled)
    let b = if player {
        Behaviour::Guard
    } else {
        Behaviour::AreaGuard
    };
    if let Some(o) = w.obj_mut(id) {
        o.beh.force(b, t, stale);
    }
    // spec: S-0009 claim 46 (body facing 0)
    objects::place(w, id, pos, 0);
    objects::visceroid_draw(w, id);
}

/// Gives every house its starting units (S-0009 claims 45 and 46). `bases`
/// holds each house's base cell. Draws in house order; after the last
/// house one ranged draw over 0 … 65535 whose value has no effect, unless
/// the step stops early.
pub fn give(
    w: &mut World,
    bases: &[Option<CellXY>],
    setup: &GameSetup,
) -> Result<(), crate::load::LoadError> {
    give_with_budget(w, bases, setup, &mut Default::default())
}

pub(crate) fn give_with_budget(
    w: &mut World,
    bases: &[Option<CellXY>],
    setup: &GameSetup,
    opening: &mut crate::load::OpeningBudget,
) -> Result<(), crate::load::LoadError> {
    let r = w.rules_arc();
    let q = r.quirks;
    let passive = |w: &World, h: usize| {
        r.countries
            .get(w.houses[h].country as usize)
            .is_none_or(|c| c.passive)
    };
    // spec: S-0009 claim 45 (the budget pool: types allowed to start, owned by the country of a house that is not passive, tech level at most the game's, base units left out)
    // spec: S-0009 claim 45 (a house that the cleanup of claim 28 removed is no longer in the game)
    let live_countries: Vec<u32> = (0..w.houses.len())
        .filter(|&h| !w.houses[h].removed && !passive(w, h))
        .map(|h| w.houses[h].country)
        .collect();
    let mut n: i32 = 0;
    let mut cost: i32 = 0;
    for (kind, list) in [(Kind::Vehicle, &r.vehicles), (Kind::Infantry, &r.infantry)] {
        for (i, u) in list.iter().enumerate() {
            let base = kind == Kind::Vehicle && r.base_units.contains(&(i as u32));
            if u.allowed_to_start
                && u.owners.iter().any(|c| live_countries.contains(c))
                && u.tech_level <= r.game_tech_level
                && !base
            {
                n += 1;
                cost = cost.wrapping_add(u.cost);
            }
        }
    }
    // spec: S-0009 Formulas (n taken as 1 when the pool is empty; B = trunc((trunc(n / 2) + C) / n) × U, wrapping)
    let n = n.max(1);
    let budget = (n / 2) // spec: S-0009 Formulas (trunc(n / 2))
        .wrapping_add(cost)
        .wrapping_div(n)
        .wrapping_mul(setup.unit_count);
    for h in 0..w.houses.len() {
        // spec: S-0009 claim 45 (each house in house order that is not passive receives starting units around its base cell)
        let Some(b) = bases.get(h).copied().flatten() else {
            continue;
        };
        if passive(w, h) {
            continue;
        }
        // spec: S-0009 claim 22 and S-0414 Edge cases (an observer's house takes no starting units)
        if w.houses[h].econ.setup.observer {
            continue;
        }
        let owner = HouseId(h as u8);
        let country = w.houses[h].country;
        // spec: S-0009 Terms (a player's house has the game's tech level; the neutral and special houses 1)
        let tech = if w.houses[h].role == HouseRole::Player {
            r.game_tech_level
        } else {
            NON_PLAYER_TECH
        };
        if setup.bases {
            // spec: S-0009 claim 45 (the first type of the base-unit list whose owner list includes the house's country)
            let Some(&bt) = r
                .base_units
                .iter()
                .find(|&&t| r.vehicles[t as usize].owners.contains(&country))
            else {
                // spec: S-0009 claim 45 (early stop: no base-unit type qualifies)
                return Ok(());
            };
            let id = opening.create(w, Kind::Vehicle, bt, Some(owner))?;
            // spec: S-0009 claim 46 (the base unit goes directly to its base cell's centre; a base cell that is not legal: the search with first radius 1, a departure)
            // design: C7-P7. Two starts can share a cell. In play use
            // the normal candidate checks even for the base unit. The
            // search tries b first, with no draw on success.
            let at = if q.unchecked_unit_placement && w.cells.idx(b).is_some() {
                Some(b)
            } else {
                search(w, b, BASE_RADIUS, id)
            };
            let Some(c) = at else {
                // spec: S-0009 claim 45 (early stop: the base unit cannot be placed; it is removed again) and S-0611 claim 14 (with its creation set: the newest creation, the search creates nothing)
                objects::discard_unplaced(w, id);
                return Ok(());
            };
            put(w, id, c, crate::cells::position::CENTRE);
        }
        // spec: S-0009 claim 45 (the start pools, in registration order: allowed to start, owned by the house's country, tech level at most the house's, base units left out)
        let pool = |kind: Kind| -> Vec<u32> {
            let list = if kind == Kind::Vehicle {
                &r.vehicles
            } else {
                &r.infantry
            };
            list.iter()
                .enumerate()
                .filter(|(i, u)| {
                    u.allowed_to_start
                        && u.owners.contains(&country)
                        && u.tech_level <= tech
                        && !(kind == Kind::Vehicle && r.base_units.contains(&(*i as u32)))
                })
                .map(|(i, _)| i as u32)
                .collect()
        };
        let vehicles = pool(Kind::Vehicle);
        let infantry = pool(Kind::Infantry);
        if budget > 0 && vehicles.is_empty() && infantry.is_empty() {
            // spec: S-0009 claim 45 (early stop: B > 0 and both pools empty)
            return Ok(());
        }
        let mut left = budget;
        let mut failures = 0;
        let mut flat_run = 0;
        // spec: S-0009 claim 45 (buy while R > 0 and fewer than 20 placements have failed)
        while left > 0 && failures < FAILURE_LIMIT && flat_run < NON_FALLING_LIMIT {
            // spec: S-0009 claim 45 (the vehicle pool while R > trunc(B / 3) and it is not empty; the infantry pool otherwise)
            let use_vehicles = (left > budget / 3 && !vehicles.is_empty()) || infantry.is_empty(); // spec: S-0009 Edge cases (an empty infantry pool when infantry is due: the vehicle pool, a departure)
            let (kind, list) = if use_vehicles {
                (Kind::Vehicle, &vehicles)
            } else {
                (Kind::Infantry, &infantry)
            };
            // spec: S-0009 claim 45 (the type: one ranged draw R(0, pool size − 1))
            let i = w
                .rng
                .ranged(0, list.len() as i32 - 1, q.ranged_draw_half_span);
            let t = list[i as usize];
            let id = opening.create(w, kind, t, Some(owner))?;
            // spec: S-0009 claim 46 (every other starting unit: the placement search with first radius 4)
            match search(w, b, UNIT_RADIUS, id) {
                Some(c) => {
                    let p = standing_position(w, c, kind == Kind::Infantry);
                    put(w, id, c, p);
                    let c = r.unit(kind, t).map_or(0, |u| u.cost);
                    // spec: S-0009 Formulas (R falls by the type's cost, wrapping)
                    let next = left.wrapping_sub(c);
                    flat_run = if next < left { 0 } else { flat_run + 1 };
                    left = next;
                }
                None => {
                    // spec: S-0009 claim 45 (a failed placement: the unit is removed, its creation draw stays taken) and S-0611 claim 14 (with its creation set: the newest creation, the search creates nothing)
                    objects::discard_unplaced(w, id);
                    failures += 1;
                }
            }
        }
        if left > 0 {
            // spec: S-0009 claim 45 (a positive budget left is given to the house as credits)
            w.houses[h].credits = w.houses[h].credits.wrapping_add(left);
        }
    }
    // spec: S-0009 claim 20 and Constants (final draw after the starting units: one ranged draw over 0 … 65535 after the last house, its value unused)
    let _ = w.rng.ranged(0, 65535, q.ranged_draw_half_span);
    Ok(())
}
