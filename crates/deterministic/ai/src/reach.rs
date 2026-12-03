//! A cheap first sift before S-0307's range test, for the AI loops that
//! ask it of one unit against many seen enemies (#541, #544).
//!
//! [`Reach::of`] takes, once per unit, an upper bound on the range limit
//! the test can compare against with any weapon the unit holds, and
//! [`Reach::may`] answers `false` only when the target stands so far from
//! the unit that the test must fail with every one of them. It never
//! answers `false` where the full test passes; where a bound cannot be
//! taken safely (an unlimited weapon, magnitudes that could wrap, an
//! elevation rule that could grow without bound) it answers `true` and
//! the full test decides, as before.

use glasnost_map::CellXY;
use glasnost_num::F64;
use glasnost_num::geom::isqrt;
use glasnost_sim::combat::data::SLOTS;
use glasnost_sim::combat::{range, veterancy, weapon};
use glasnost_sim::rules::Kind;
use glasnost_sim::structures::{bunker, garrison};
use glasnost_sim::world::{ObjectId, Pos, World};

/// The magnitude past which a range, a bonus or a distance takes no bound.
// design: perf (#541) a sanity limit: no wrap can happen below it
const BIG: i64 = 1 << 24;

/// The magnitude past which a cell count (a foundation side, the occupy or
/// bunker bonus) takes no bound.
// design: perf (#541) a sanity limit: no wrap can happen below it
const CELLS: i64 = 1 << 12;

/// The largest whole elevation cap a bound is taken for.
// design: perf (#541) a sanity limit: E₂ stays far below 2³¹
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
    // design: perf (#541) a margin of √n / 1024 + 4 over the table root's error
    s - s / 1024 - 4
}

impl Reach {
    /// The bound of unit `id` in the world as it stands.
    pub(crate) fn of(w: &World, id: ObjectId) -> Reach {
        Reach(bound(w, id))
    }

    /// Whether S-0307's range test of the unit against object `t`, with the
    /// weapon it would choose, may pass; `false` only when it cannot.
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
        let e = match b.e2 {
            None => 0,
            Some(e2) => {
                // spec: S-0307 F2 (Δh = max(0, λ_A − λ_T)); Terms (an elevation level is at most the height level plus 4, and at least the height level)
                let dh = (b.level + 4 - plain_level(w, m.cell())).max(0);
                // spec: S-0307 F2 (a height level is 104 leptons)
                let h = 104 * i64::from(dh);
                // spec: S-0307 F2 (σ = w(E₂² + (104 Δh)²): no wrap below 2³¹)
                if e2 * e2 + h * h >= 1 << 31 {
                    return true;
                }
                // E₁ = ⌊r(σ)⌋ ≤ √σ + 1 ≤ |E₂| + h + 1 (to nearest, n may round up by one part in 2²³).
                e2 + h + 2
            }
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
                                    let full = glasnost_sim::approach::in_range(
                                        &w,
                                        a,
                                        Target::Object(t),
                                    );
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
}
