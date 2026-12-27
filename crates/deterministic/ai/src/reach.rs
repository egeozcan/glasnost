//! A cheap first sift before S-0307's range test, for the AI loops that
//! ask it of one unit against many seen enemies (#541, #544).
//!
//! [`Reach::of`] uses the longest weapon range to sift distant targets.
//! Preserve that AI decision even when a shorter negative range wraps
//! positive with the air bonus (S-0307 F1). Engaged Raptor contacts
//! bypass this sift and are scored by the exact range test.

use std::cell::OnceCell;

use glasnost_map::CellXY;
use glasnost_num::F64;
use glasnost_num::geom::isqrt;
use glasnost_sim::combat::data::SLOTS;
use glasnost_sim::combat::{check, range, veterancy, weapon};
use glasnost_sim::rules::Kind;
use glasnost_sim::structures::{bunker, garrison};
use glasnost_sim::world::{ObjectId, Pos, Target, World};

/// The magnitude past which a range, a bonus or a distance takes no bound.
// nocite: design: perf (#541) a sanity limit: no wrap can happen below it
const BIG: i64 = 1 << 24;

/// The magnitude past which a cell count (a foundation side, the occupy or
/// bunker bonus) takes no bound.
// nocite: design: perf (#541) a sanity limit: no wrap can happen below it
const CELLS: i64 = 1 << 12;

/// The largest whole elevation cap a bound is taken for.
// nocite: design: perf (#541) a sanity limit: E₂ stays far below 2³¹
const CAP: i128 = 4096;

/// One unit's bound, or none (every target may be in range).
pub(crate) struct Reach(Option<Bound>);

struct Bound {
    /// The unit's reference point (S-0204 claim 4).
    at: Pos,
    /// The plain height level of the cell of `at`.
    level: i32,
    /// An upper bound on R of S-0307 F1 with any of the unit's weapons.
    rr: i64,
    /// An upper bound on |E₂| of S-0307 F2, or `None` when the elevation
    /// increment is 0 (E₁ = E₂ = 0).
    e2: Option<i64>,
}

/// The plain height level of a cell, 0 off the map.
fn plain_level(w: &World, c: CellXY) -> i32 {
    w.cells.cell(c).map_or(0, |cell| i32::from(cell.level))
}

/// A lower bound on ⌊r(n)⌋ of S-0204 claim 5, both forms: the table root
/// keeps 14 significant digits of n (S-0204 F1), so it falls short of
/// ⌊√n⌋ by less than √n / 8192 + 2. Never above `root_floor`, and not
/// decreasing in `n`.
pub(crate) fn root_lower(n: u64) -> i64 {
    let s = isqrt(u128::from(n)) as i64;
    // nocite: design: perf (#541) a margin of √n / 1024 + 4 over the table root's error
    s - s / 1024 - 4
}

/// Upper bound on the S-0307 F2 elevation bonus for a target at `target_level`,
/// returning `None` when the intermediate sum could wrap `2^31` (caller must
/// treat the target as conservatively reachable).
fn elevation_bound(b: &Bound, target_level: i32) -> Option<i64> {
    let Some(e2) = b.e2 else {
        return Some(0);
    };
    // spec: S-0307 F2 (Δh = max(0, λ_A − λ_T)); Terms (an elevation level is at most the height level plus 4, and at least the height level)
    let dh = (b.level + 4 - target_level).max(0);
    // spec: S-0307 F2 (a height level is 104 leptons)
    let h = 104 * i64::from(dh);
    // spec: S-0307 F2 (σ = w(E₂² + (104 Δh)²): no wrap below 2³¹)
    if e2 * e2 + h * h >= 1 << 31 {
        return None;
    }
    // E₁ = ⌊r(σ)⌋ ≤ √σ + 1 ≤ |E₂| + h + 1 (to nearest, n may round up by one part in 2²³).
    // nocite: design: perf (#541) a margin of 2 over that bound
    Some(e2 + h + 2)
}

impl Reach {
    /// The bound of unit `id` in the world as it stands.
    pub(crate) fn of(w: &World, id: ObjectId) -> Reach {
        Reach(bound(w, id))
    }

    /// Whether object `t` passes the longest-range sift (see module docs).
    pub(crate) fn may(&self, w: &World, t: ObjectId) -> bool {
        let Some(b) = &self.0 else { return true };
        let Some(o) = w.obj(t) else { return true };
        // spec: S-0307 claim 7 (M_T's x and y are the target's reference point)
        let m = w.reference_point(t);
        // spec: S-0307 claim 8 (a) (S moves at most to its cell's centre: under one cell's width, 256 leptons, on each axis)
        let gap = |a: i32, b: i32| ((i64::from(a) - i64::from(b)).abs() - 256).max(0);
        let (gx, gy) = (gap(b.at.x, m.x), gap(b.at.y, m.y));
        if gx > BIG || gy > BIG {
            return true;
        }
        let Some(e) = elevation_bound(b, plain_level(w, m.cell())) else {
            return true;
        };
        let (fw, fh) = (i64::from(o.foundation.0), i64::from(o.foundation.1));
        let beta = if o.kind == Kind::Building {
            if fw.abs() > CELLS || fh.abs() > CELLS {
                return true;
            }
            // spec: S-0307 claim 9 and Constants (β = 64 (W + H) for a building target)
            (64 * (fw + fh)).max(0)
        } else {
            0
        };
        // spec: S-0307 claim 9 (out when ⌊r⌋ > R + E₁ + β, not arcing; when the planar ⌊r⌋ > R + E₂, arcing; the 3-D distance is never below the planar one)
        root_lower((gx * gx + gy * gy) as u64) <= b.rr + e + beta
    }

    /// Exact [`Reach::may`] test against a precomputed [`TargetEntry`],
    /// avoiding repeated `w.obj` / `reference_point` / `plain_level` lookups.
    fn may_entry(&self, entry: &TargetEntry) -> bool {
        let Some(b) = &self.0 else { return true };
        // spec: S-0307 claim 8 (a) (S moves at most to its cell's centre: under one cell's width, 256 leptons, on each axis)
        let gap = |a: i64, c: i64| ((a - c).abs() - 256).max(0);
        let (gx, gy) = (
            gap(i64::from(b.at.x), entry.mx),
            gap(i64::from(b.at.y), entry.my),
        );
        if gx > BIG || gy > BIG {
            return true;
        }
        let Some(e) = elevation_bound(b, entry.level) else {
            return true;
        };
        root_lower((gx * gx + gy * gy) as u64) <= b.rr + e + entry.beta
    }
}

/// Combined `approach::in_range(w, id, Target::Object(e)) && scripted::can_attack(w, id, e)`
/// running `weapon::would_use` once instead of twice.
// spec: S-0308 claims 3 and 14 (same weapon), S-0307 claims 2–9 and 14 (range), S-0301 claim 9 (lasting firing check)
pub(crate) fn in_range_and_can_attack(w: &World, id: ObjectId, e: ObjectId) -> bool {
    let t = Some(Target::Object(e));
    let (slot, wp) = weapon::would_use(w, id, t);
    wp.is_some()
        && range::in_range(w, id, wp, t, None)
        && !matches!(
            check::check_lasting(w, id, t, slot),
            check::Answer::Illegal | check::Answer::Impossible
        )
}

/// One precomputed target record inside [`TargetReach`].
struct TargetEntry {
    idx: usize,
    id: ObjectId,
    cell: CellXY,
    mx: i64,
    my: i64,
    level: i32,
    beta: i64,
}

/// Conservatively yields every target for which [`Reach::may`] returns `true`.
/// Only bounded queries need the spatial index, shared across attackers.
pub(crate) struct TargetReach<'a> {
    world: &'a World,
    targets: &'a [(ObjectId, CellXY)],
    spatial: OnceCell<SpatialIndex>,
}

/// X-sorted reference points, height levels and building radii.
struct SpatialIndex {
    entries: Vec<TargetEntry>,
    unbounded: Vec<(usize, ObjectId, CellXY)>,
    max_coord: i64,
    max_beta: i64,
    min_level: i32,
}

impl SpatialIndex {
    /// Builds the spatial index for `targets` (preserving each item's original
    /// slice index `idx` for score-table lookups).
    fn new(w: &World, targets: &[(ObjectId, CellXY)]) -> Self {
        let mut entries = Vec::with_capacity(targets.len());
        let mut unbounded = Vec::new();
        let mut max_coord = 0i64;
        let mut max_beta = 0i64;
        let mut min_level = i32::MAX;
        for (idx, &(id, cell)) in targets.iter().enumerate() {
            let Some(o) = w.obj(id) else {
                // Missing objects return `true` from `Reach::may`.
                unbounded.push((idx, id, cell));
                continue;
            };
            let mut m = o.pos;
            let beta = if o.kind == Kind::Building {
                let (fw, fh) = (i64::from(o.foundation.0), i64::from(o.foundation.1));
                if fw.abs() > CELLS || fh.abs() > CELLS {
                    unbounded.push((idx, id, cell));
                    continue;
                }
                // Indexing also visits targets that a linear scan might skip.
                // Match release arithmetic even at the coordinate limits.
                // spec: S-0204 claim 4 (building reference point)
                m.x = m.x.wrapping_add(128 * (o.foundation.0 - 1));
                // spec: S-0204 claim 4 (building reference point, y axis)
                m.y = m.y.wrapping_add(128 * (o.foundation.1 - 1));
                // spec: S-0307 claim 9 and Constants (β = 64 (W + H) for a building target)
                (64 * (fw + fh)).max(0)
            } else {
                0
            };
            let (mx, my) = (i64::from(m.x), i64::from(m.y));
            max_coord = max_coord.max(mx.abs()).max(my.abs());
            let level = plain_level(w, m.cell());
            max_beta = max_beta.max(beta);
            min_level = min_level.min(level);
            entries.push(TargetEntry {
                idx,
                id,
                cell,
                mx,
                my,
                level,
                beta,
            });
        }
        entries.sort_unstable_by_key(|e| (e.mx, e.idx));
        Self {
            entries,
            unbounded,
            max_coord,
            max_beta,
            min_level,
        }
    }

    /// Returns the conservative `entries` sub-slice that can pass `reach.may`.
    fn x_slice(&self, b: &Bound) -> &[TargetEntry] {
        if self.entries.is_empty() {
            return &[];
        }
        let bx = i64::from(b.at.x);
        let by = i64::from(b.at.y);
        // `may_entry` accepts a large difference on *either* axis, even
        // outside the x window. If any span could be that large, evaluate
        // it for every entry, including nearby pairs at large coordinates.
        if self.max_coord + bx.abs().max(by.abs()) > BIG {
            return &self.entries;
        }
        let Some(e_max) = elevation_bound(b, self.min_level) else {
            return &self.entries;
        };
        let limit = (b.rr + e_max + self.max_beta).max(0);
        // Conservative lepton span over `root_lower`'s error and the 256-lepton
        // cell-centre shift in `Reach::may`.
        // nocite: design: perf (conservative x-window bound matching `Reach::may`)
        let x_span = limit + limit / 512 + 256 + 16;
        if x_span > BIG {
            return &self.entries;
        }
        let lo = self.entries.partition_point(|e| e.mx < bx - x_span);
        let hi = self.entries.partition_point(|e| e.mx <= bx + x_span);
        &self.entries[lo..hi]
    }
}

impl<'a> TargetReach<'a> {
    pub(crate) fn new(world: &'a World, targets: &'a [(ObjectId, CellXY)]) -> Self {
        Self {
            world,
            targets,
            spatial: OnceCell::new(),
        }
    }

    /// Invokes `f(idx, id, cell)` on every target that passes `reach.may`.
    pub(crate) fn for_each_candidate(
        &self,
        reach: &Reach,
        mut f: impl FnMut(usize, ObjectId, CellXY),
    ) {
        let Some(bound) = &reach.0 else {
            for (idx, &(id, cell)) in self.targets.iter().enumerate() {
                f(idx, id, cell);
            }
            return;
        };
        let index = self
            .spatial
            .get_or_init(|| SpatialIndex::new(self.world, self.targets));
        for e in index.x_slice(bound) {
            if reach.may_entry(e) {
                f(e.idx, e.id, e.cell);
            }
        }
        for &(idx, id, cell) in &index.unbounded {
            f(idx, id, cell);
        }
    }

    /// Short-circuit the exact test in the original target slice order.
    pub(crate) fn any_candidate(
        &self,
        reach: &Reach,
        scratch: &mut Vec<(usize, ObjectId)>,
        mut pred: impl FnMut(ObjectId) -> bool,
    ) -> bool {
        // nocite: design: spatial order must not expose later targets to
        // exact tests (including height arithmetic) after the first match.
        if reach.0.is_none() {
            return self.targets.iter().any(|&(id, _)| pred(id));
        }
        scratch.clear();
        self.for_each_candidate(reach, |idx, id, _| scratch.push((idx, id)));
        scratch.sort_unstable_by_key(|&(idx, _)| idx);
        scratch.iter().any(|&(_, id)| pred(id))
    }
}

/// The bound of unit `id` (see [`Reach`]).
fn bound(w: &World, id: ObjectId) -> Option<Bound> {
    let r = w.rules();
    let g = &r.combat.general;
    let o = w.obj(id)?;
    let tc = veterancy::type_combat(w, id)?;
    // spec: S-0308 claim 3 (the weapon chosen is that of one of the slots; slot_weapon answers every slot the choice can name)
    let mut longest: Option<i64> = None;
    for i in 0..SLOTS {
        if let Some(wp) = weapon::slot_weapon(w, id, i) {
            let x = r.combat.weapon(wp).range;
            // spec: S-0307 claim 2 (R₀ = −512 passes for every target)
            if x == range::UNLIMITED {
                return None;
            }
            longest = Some(longest.map_or(i64::from(x), |m| m.max(i64::from(x))));
        }
    }
    let longest = longest?;
    let air = i64::from(tc.air_range_bonus);
    if longest.abs() > BIG || air.abs() > BIG {
        return None;
    }
    // spec: S-0307 F1 (R_b = R₀ + a · [target airborne])
    let air = air.max(0);
    let mut rr = if garrison::garrisoned(w, id) {
        let (fw, fh) = (i64::from(o.foundation.0), i64::from(o.foundation.1));
        let occupy = i64::from(g.occupy_weapon_range);
        if fw.abs() > CELLS || fh.abs() > CELLS || occupy.abs() > CELLS {
            return None;
        }
        // spec: S-0307 claim 4 (a garrisoned building: 256 × (⌊min(W, H) / 2⌋ + G), with or without the air bonus)
        256 * (fw.min(fh) / 2 + occupy) + air
    } else {
        longest + air
    };
    if bunker::bunkered(w, id) && o.kind != Kind::Building {
        let k = i64::from(g.bunker_range_bonus);
        if k.abs() > CELLS {
            return None;
        }
        // spec: S-0307 claim 5 (R = R_b + 256 B_k for a bunkered firer that is not a building)
        rr += 256 * k.max(0);
    }
    // spec: S-0307 F2 and Edge cases (elevation increment 0: E₁ = E₂ = 0)
    let e2 = if g.elevation_increment == 0 {
        None
    } else {
        // A negative increment or bonus could make f′ unbounded below: no bound.
        if g.elevation_increment < 0 || !g.elevation_bonus.ge(F64::ZERO) {
            return None;
        }
        // spec: S-0307 Edge cases (quirks.negative_elevation_cap: the cap as it is; off: max(0, c) in F2)
        let cap = if r.quirks.negative_elevation_cap {
            g.elevation_cap
        } else {
            g.elevation_cap.max(F64::ZERO)
        };
        // spec: S-0307 F2 (f = k × bonus ≥ 0, f′ = min(f, c): |t| ≤ |trunc(c)|, or E₂ = 0 for NaN)
        let t = cap.trunc_i128()?;
        if t.abs() > CAP {
            return None;
        }
        // spec: S-0307 F2 (E₂ = w(256 t))
        Some(256 * t.unsigned_abs() as i64)
    };
    let at = w.reference_point(id);
    Some(Bound {
        at,
        level: plain_level(w, at.cell()),
        rr,
        e2,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_num::Rounding;
    use glasnost_num::geom::root_floor;
    use glasnost_rules::schema::Ruleset;
    use glasnost_rules::sim::{Decimal, ProjectileType, WeaponType};
    use glasnost_sim::testkit::{self, spawn};
    use glasnost_sim::world::Target;

    /// The lower bound never passes the root, in either form and rounding.
    #[test]
    fn the_root_lower_bound_is_never_above_the_root() {
        let mut n: u64 = 0;
        // nocite: test data of our own (a sweep of squared distances)
        while n < 1 << 44 {
            for m in [n, n + 1, n.saturating_sub(1)] {
                for table in [false, true] {
                    for mode in [Rounding::TowardZero, Rounding::Nearest] {
                        let r = root_floor(m, table, mode) as i64;
                        assert!(root_lower(m) <= r, "{m} {table} {mode:?}");
                    }
                }
            }
            n = n + 1 + n / 97;
        }
    }

    fn d(s: &str) -> Decimal {
        Decimal(s.into())
    }

    /// The combat ruleset with a test weapon of `range` cells on the cart
    /// (a projectile subject to elevation, arcing or not), an air bonus of
    /// one cell, and the elevation rule `(increment, bonus, cap)`.
    fn ruleset(range: &str, arcing: bool, elevation: (i32, &str, &str)) -> Ruleset {
        let mut r = testkit::combat_ruleset();
        r.sim.weapons.insert(
            "Probe".into(),
            WeaponType {
                damage: Some(10),
                rof: Some(50),
                range: Some(d(range)),
                speed: Some(50),
                projectile: Some("Line".into()),
                warhead: Some("SA".into()),
                ..Default::default()
            },
        );
        r.sim.projectiles.insert(
            "Line".into(),
            ProjectileType {
                subject_to_elevation: Some(true),
                arcing: Some(arcing),
                ..Default::default()
            },
        );
        let cart = r.sim.vehicles.get_mut("CART").unwrap();
        cart.primary = Some("Probe".into());
        cart.combat.air_range_bonus = Some(d("1"));
        let (inc, bonus, cap) = elevation;
        r.sim.general.elevation_increment = Some(inc);
        r.sim.general.elevation_increment_bonus = Some(d(bonus));
        r.sim.general.elevation_bonus_cap = Some(d(cap));
        r
    }

    /// Across the edge of the range, lepton by lepton in several
    /// directions, against a vehicle on the ground, one in the air and a
    /// building, with the firer on a plateau or not, and with or without
    /// elevation and arcing: wherever the range test passes, the sift
    /// passes too; and it does sift far targets.
    // spec: S-0307 claims 2 to 9 and F1, F2 (the range test the sift bounds)
    #[test]
    fn the_sift_never_refuses_a_target_in_range() {
        const N: i32 = 48;
        let (mut checked, mut passed, mut sifted) = (0, 0, 0);
        // nocite: test data of our own (ranges and elevation rules)
        for range in ["4", "6.5"] {
            for arcing in [false, true] {
                for elevation in [(0, "1", "0"), (1, "0.5", "1.0"), (2, "1", "3")] {
                    for plateau in [0i8, 4] {
                        let r = ruleset(range, arcing, elevation);
                        let mut w = testkit::game_with(&r, N, 1);
                        let mid = testkit::mid(N, 0, 0);
                        w.cells.grid.get_mut(mid).unwrap().level = plateau;
                        let a = spawn(&mut w, Kind::Vehicle, "CART", 0, mid, 0);
                        let p = w.obj(a).unwrap().pos;
                        let z = w.surface_at(p.x, p.y);
                        w.obj_mut(a).unwrap().pos = Pos::new(p.x, p.y, z);
                        let sift = Reach::of(&w, a);
                        for (kind, name, air) in [
                            (Kind::Vehicle, "BUGGY", false),
                            (Kind::Vehicle, "BUGGY", true),
                            (Kind::Building, "TOWER", false),
                        ] {
                            for (ux, uy) in [(1, 0), (0, -1), (3, 2), (-1, -1)] {
                                let mut w = w.clone();
                                let t = spawn(&mut w, kind, name, 1, testkit::mid(N, 1, 1), 0);
                                // nocite: test data of our own (steps of 23 leptons out to 14 cells)
                                for s in 0..160 {
                                    let k = s * 23;
                                    let (x, y) = (p.x + ux * k, p.y + uy * k);
                                    let z = if air { 300 } else { 0 };
                                    w.obj_mut(t).unwrap().pos = Pos::new(x, y, z);
                                    let full =
                                        glasnost_sim::approach::in_range(&w, a, Target::Object(t));
                                    let may = sift.may(&w, t);
                                    assert!(
                                        !full || may,
                                        "{range} {arcing} {elevation:?} {plateau} {name} {air} ({ux}, {uy}) {k}"
                                    );
                                    checked += 1;
                                    passed += usize::from(full);
                                    sifted += usize::from(!may);
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(
            passed > 0 && sifted > checked / 4,
            "{checked} {passed} {sifted}"
        );
    }

    // spec: S-0204 claim 4 (building reference point)
    #[test]
    fn indexing_an_unused_building_wraps_reference_coordinates() {
        let mut w = testkit::game_with(&ruleset("2", false, (0, "0", "0")), 32, 1);
        let c = testkit::mid(32, 0, 0);
        let t = spawn(&mut w, Kind::Building, "TOWER", 1, c, 0);
        let o = w.obj_mut(t).unwrap();
        o.pos = Pos::new(i32::MAX, 0, 0);
        o.foundation = (2, 1);
        let cell = o.pos.cell();
        let targets = [(t, cell)];
        let index = SpatialIndex::new(&w, &targets);
        assert_eq!(index.entries[0].mx, i64::from(i32::MAX.wrapping_add(128)));
    }

    // spec: S-0307 claims 7–9 (reference points and range comparison)
    #[test]
    fn index_uses_coordinate_differences_even_outside_the_window() {
        let mut w = testkit::game_with(&ruleset("2", false, (0, "0", "0")), 32, 1);
        let mid = testkit::mid(32, 0, 0);
        let a = spawn(&mut w, Kind::Vehicle, "CART", 0, mid, 0);
        let t = spawn(&mut w, Kind::Vehicle, "BUGGY", 1, mid, 0);
        let big = BIG as i32;
        for sign in [-1, 1] {
            for (ax, ay, tx, ty, want) in [
                (-big, 0, big, 0, true),
                (0, -big, big, big, true),
                (0, 0, big + 256, 0, false),
                (0, 0, big + 257, 0, true),
                (big + 1, 0, big + 2, 0, true),
                (big + 1, 0, big + 4096, 0, false),
            ] {
                w.obj_mut(a).unwrap().pos = Pos::new(sign * ax, sign * ay, 0);
                w.obj_mut(t).unwrap().pos = Pos::new(sign * tx, sign * ty, 0);
                let c = w.obj(t).unwrap().pos.cell();
                let reach = Reach::of(&w, a);
                let targets = [(t, c)];
                let index = TargetReach::new(&w, &targets);
                let mut got = Vec::new();
                index.for_each_candidate(&reach, |idx, id, cell| got.push((idx, id, cell)));
                assert_eq!(reach.may(&w, t), want);
                assert_eq!(got, if want { vec![(0, t, c)] } else { vec![] });
                assert_eq!(index.any_candidate(&reach, &mut Vec::new(), |_| true), want);
            }
        }
    }

    // nocite: design: deployers test the seen list in its original order.
    #[test]
    fn any_candidate_stops_at_first_match_in_input_order() {
        let r = ruleset("5", false, (1, "0.5", "2.0"));
        let mut w = testkit::game_with(&r, 32, 1);
        let east = testkit::mid(32, 1, 0);
        let west = testkit::mid(32, -1, 0);
        let first = spawn(&mut w, Kind::Vehicle, "BUGGY", 1, east, 0);
        let second = spawn(&mut w, Kind::Vehicle, "BUGGY", 1, west, 0);
        let cart = spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(32, 0, 0), 0);
        let targets = [(first, east), (second, west)];
        let index = TargetReach::new(&w, &targets);
        let mut scratch = Vec::new();
        assert!(index.any_candidate(&Reach(None), &mut scratch, |id| {
            assert_eq!(id, first);
            true
        }));
        assert_eq!(scratch.capacity(), 0);
        let mut visited = Vec::new();
        index.for_each_candidate(&Reach(None), |i, id, cell| visited.push((i, id, cell)));
        assert_eq!(visited, [(0, first, east), (1, second, west)]);
        assert!(index.spatial.get().is_none());

        // spec: S-0307 claims 7–9. Both targets pass a bounded sift,
        // but the western one comes first only in the spatial index.
        let reach = Reach::of(&w, cart);
        assert!(reach.0.is_some());
        assert!(reach.may(&w, first) && reach.may(&w, second));
        assert!(index.any_candidate(&reach, &mut scratch, |id| {
            assert_eq!(id, first);
            true
        }));
        assert_eq!(scratch.len(), 2);
        assert!(index.spatial.get().is_some());
    }

    /// `TargetReach` yields the exact same candidate set as `Reach::may`, and
    /// `in_range_and_can_attack` matches `approach::in_range && scripted::can_attack`.
    // spec: S-0308 claims 3 and 14, S-0307 claims 2–9 and 14, S-0301 claim 9
    #[test]
    fn target_reach_index_matches_linear_may_and_combined_attack() {
        let r = ruleset("5", false, (1, "0.5", "2.0"));
        let mut w = testkit::game_with(&r, 32, 1);
        let a = spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(32, 0, 0), 0);
        let mut targets = Vec::new();
        // nocite: test data of our own (ring of enemy units and buildings around attacker)
        for dy in [-12, -5, -2, 0, 3, 7, 13] {
            for dx in [-11, -4, 0, 2, 6, 12] {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let c = testkit::mid(32, dx, dy);
                let (kind, name) = if (dx + dy).rem_euclid(3) == 0 {
                    (Kind::Building, "TOWER")
                } else {
                    (Kind::Vehicle, "BUGGY")
                };
                let id = spawn(&mut w, kind, name, 1, c, 0);
                targets.push((id, c));
            }
        }
        let reach = Reach::of(&w, a);
        let index = TargetReach::new(&w, &targets);
        let mut indexed: Vec<ObjectId> = Vec::new();
        index.for_each_candidate(&reach, |_, id, _| indexed.push(id));
        indexed.sort();
        let mut linear: Vec<ObjectId> = targets
            .iter()
            .copied()
            .filter(|&(id, _)| reach.may(&w, id))
            .map(|(id, _)| id)
            .collect();
        linear.sort();
        assert_eq!(indexed, linear);
        assert!(!indexed.is_empty() && indexed.len() < targets.len());
        for &(id, _) in &targets {
            let want = glasnost_sim::approach::in_range(&w, a, Target::Object(id))
                && crate::scripted::can_attack(&w, a, id);
            assert_eq!(in_range_and_can_attack(&w, a, id), want, "{id:?}");
        }
    }
}
