//! Radiation fields (S-0525): the field a radiation-weapon detonation
//! leaves, the radiation it spreads over the cells around its centre, its
//! decay and end (row 13 of the tick, S-0203), the hit it deals to mobile
//! units standing in it (in the unit's own turn), and the light it casts.
//!
//! Cell radiation is a running sum of doubles (S-0525 F1 to F3, F5): every
//! floating-point operation is formed in the order the formulas name, with
//! the engine's soft double and its rounding mode (S-0205). No site takes a
//! scenario random draw (S-0525 claim 12).

use std::collections::BTreeMap;

use glasnost_map::{CellXY, Footprint, Theater};
use glasnost_num::geom::root_floor;
use glasnost_num::{F64, Rounding};
use serde::{Deserialize, Serialize};

use crate::combat::damage::{self, Hit};
use crate::combat::data::WeaponId;
use crate::combat::veterancy::type_combat;
use crate::rules::Kind;
use crate::world::{ObjectId, World};

/// The light source of a field (S-0525 claims 13 to 15, F7).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldLight {
    /// The current intensity, ‰.
    pub intensity: i32,
    /// The intensity drop of one light step, Δ*I* (F2).
    pub step: i32,
    /// The tint at the field's making or latest top-up, ‰ per channel.
    pub tint_start: [i32; 3], // spec: S-0525 F7 (three tint channels)
    /// The current tint, ‰ per channel.
    pub tint: [i32; 3], // spec: S-0525 F7 (three tint channels)
}

/// One radiation field (S-0525 Terms).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Field {
    /// The centre cell.
    pub centre: CellXY,
    /// The spread *s*, whole cells (claim 1); negative bad data reaches no
    /// cell.
    pub spread: i32,
    /// The level *L* set at the making or the latest top-up.
    pub level: i32,
    /// The duration *N*, ticks.
    pub duration: i32,
    /// The time left *T*, ticks.
    pub left: i32,
    /// The tick the level-decay timer last started.
    pub level_start: i32,
    /// The tick the light-fading timer last started.
    pub light_start: i32,
    /// The level steps *n*<sub>L</sub> (F2).
    pub level_steps: i32,
    /// The decay steps taken since the making or the latest top-up.
    pub steps_taken: i32,
    /// The reach *R*, leptons (F1), fixed at the making: a top-up keeps the
    /// spread and the light's radius (claim 4).
    pub reach: i32,
    /// The light.
    pub light: FieldLight,
}

/// The light of a field as the map view draws it (claim 13): the centre
/// point's cell, the radius in leptons, the intensity and the tint, in ‰.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LightSource {
    /// The centre cell.
    pub centre: CellXY,
    /// The light radius (leptons); a field of negative spread lights no
    /// cell (Edge cases).
    pub radius: i32,
    /// The intensity, ‰.
    pub intensity: i32,
    /// The tint, ‰ per channel.
    pub tint: [i32; 3], // spec: S-0525 F7 (three tint channels)
}

/// All radiation of a game.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RadWorld {
    /// The fields in creation order (row 13 updates the most recently
    /// created first, S-0203).
    pub fields: Vec<Field>,
    /// The cell radiation *C*; a cell not listed holds 0.
    pub cells: BTreeMap<CellXY, F64>,
}

fn big(n: i64, mode: Rounding) -> F64 {
    F64::from_i64(n, mode)
}

fn zero() -> F64 {
    F64::ZERO
}

/// Clamp before conversion in capped matches. The common conversion alone
/// wraps large finite values, including an otherwise positive damage amount.
fn truncate(w: &World, v: F64) -> i32 {
    if w.object_cap_active() {
        let mode = w.rules().mode;
        v.max(big(i64::from(i32::MIN), mode))
            .min(big(i64::from(i32::MAX), mode))
            .to_i32_common()
    } else {
        v.to_i32_common()
    }
}

/// F4 and F7 divide *after* multiplying. Keep the product wide until then
/// in capped matches. Legacy fields use a signed, wrapping product.
fn scaled(capped: bool, value: i32, left: i32, duration: i32) -> i32 {
    if capped {
        (i64::from(value) * i64::from(left))
            .checked_div(i64::from(duration))
            .unwrap_or(0)
            .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    } else {
        value.wrapping_mul(left).checked_div(duration).unwrap_or(0)
    }
}

fn duration_for(w: &World, level: i32) -> i32 {
    let multiple = w.rules().combat.general.radiation.duration_multiple;
    if w.object_cap_active() {
        level.saturating_mul(multiple)
    } else {
        level.wrapping_mul(multiple)
    }
}

fn difference(capped: bool, a: i32, b: i32) -> i32 {
    if capped {
        a.saturating_sub(b)
    } else {
        a.wrapping_sub(b)
    }
}

/// Stores a cell's radiation, dropping the entry at 0.
fn store(cells: &mut BTreeMap<CellXY, F64>, c: CellXY, v: F64) {
    if v.eq_num(zero()) {
        cells.remove(&c);
    } else {
        cells.insert(c, v);
    }
}

/// *C* ← *C* + *c* (F1).
fn add_to(cells: &mut BTreeMap<CellXY, F64>, c: CellXY, amount: F64, mode: Rounding) {
    if amount.eq_num(zero()) {
        return;
    }
    let cur = cells.get(&c).copied().unwrap_or(zero());
    store(cells, c, cur.add(amount, mode));
}

/// *C* ← max(0, *C* − *a*) (F3, F5).
fn take_from(cells: &mut BTreeMap<CellXY, F64>, c: CellXY, amount: F64, mode: Rounding) {
    let Some(cur) = cells.get(&c).copied() else {
        return;
    };
    let v = cur.sub(amount, mode);
    // spec: S-0525 claim 5 (a cell's radiation that would fall below 0 becomes 0)
    store(cells, c, if v.lt(zero()) { zero() } else { v });
}

/// Maximum total square cells visited in one decay pass, counting overlaps.
// nocite: design: bound radiation maintenance across all scripted fields
pub const MAX_SCRIPTED_RAD_CELLS: usize = 16_384;

/// Clip each column of the F1 square to the legal map diamond. Counting
/// and visiting use the same intervals, in the original x-then-y order.
fn columns(
    fp: Footprint,
    centre: CellXY,
    spread: i32,
) -> impl Iterator<Item = (i32, std::ops::RangeInclusive<i32>)> + Clone {
    let (width, height) = (i64::from(fp.width), i64::from(fp.height));
    let end = i64::from(fp.coordinate_side()) - 1;
    let s = i64::from(spread);
    let bounds = |v: i32| ((i64::from(v) - s).max(0), (i64::from(v) + s).min(end));
    let (x0, x1) = bounds(centre.x);
    let (y0, y1) = bounds(centre.y);
    (x0..=x1).filter_map(move |x| {
        // spec: S-0009 claim 1 (W < x + y ≤ W + 2H and −W < x − y < W)
        let lo = y0.max(width + 1 - x).max(x - width + 1);
        let hi = y1.min(width + 2 * height - x).min(x + width - 1); // spec: S-0009 claim 1
        (lo <= hi).then_some((x as i32, lo as i32..=hi as i32))
    })
}

fn square(w: &World, centre: CellXY, spread: i32) -> impl Iterator<Item = CellXY> + Clone + use<> {
    columns(*w.cells.footprint(), centre, spread)
        .flat_map(|(x, ys)| ys.map(move |y| CellXY::new(x, y)))
}

/// Charge even an empty or negative-spread field one slot for its timers.
fn footprint_cost(fp: Footprint, centre: CellXY, spread: i32) -> usize {
    columns(fp, centre, spread)
        .map(|(_, ys)| (ys.end() - ys.start() + 1) as usize)
        .sum::<usize>()
        .max(1)
}

/// Charge the same clipped squares at admission and on restore. An existing
/// centre keeps its original spread on top-up (claim 4).
pub(crate) fn fields_fit(w: &World, additional: usize) -> bool {
    let fp = *w.cells.footprint();
    let Some(remaining) = MAX_SCRIPTED_RAD_CELLS.checked_sub(additional) else {
        return false;
    };
    w.radiation
        .fields
        .iter()
        .try_fold(remaining, |left, f| {
            left.checked_sub(footprint_cost(fp, f.centre, f.spread))
        })
        .is_some()
}

/// At the first v2 mutation keep the oldest fields that fit. If any are
/// refused, rebuild the running sum from the retained fields only: visiting
/// every discarded square could itself take unbounded work.
pub(crate) fn limit_running_fields(w: &mut World) {
    let fp = *w.cells.footprint();
    let mut remaining = MAX_SCRIPTED_RAD_CELLS;
    let before = w.radiation.fields.len();
    w.radiation.fields.retain(|f| {
        let cost = footprint_cost(fp, f.centre, f.spread);
        if cost > remaining {
            return false;
        }
        remaining -= cost;
        true
    });
    if before == w.radiation.fields.len() {
        return;
    }
    let mode = w.rules().mode;
    w.radiation.cells.clear();
    for f in &w.radiation.fields {
        for c in square(w, f.centre, f.spread) {
            let mut amount = contribution(w, f.centre, f.reach, f.level, c);
            if f.level_steps != 0 && f.steps_taken != 0 {
                // spec: S-0525 F3 (each decay removed c / n_L)
                let removed = step_amount(amount, f.level_steps, mode)
                    .mul(big(i64::from(f.steps_taken), mode), mode);
                amount = amount.sub(removed, mode).max(zero());
            }
            add_to(&mut w.radiation.cells, c, amount, mode);
        }
    }
}

/// The ground height at the centre point of a cell (F1).
fn ground(w: &World, c: CellXY) -> i32 {
    // spec: S-0525 F1 (h, the ground height at the cell's centre point, S-0204)
    let centre = |v: i32| v.wrapping_mul(256).wrapping_add(128);
    w.surface_at(centre(c.x), centre(c.y))
}

/// The contribution of F1 of a field (centre, reach *R*, level *L*) to the
/// cell `c`.
fn contribution(w: &World, centre: CellXY, reach: i32, level: i32, c: CellXY) -> F64 {
    let r = w.rules();
    let mode = r.mode;
    // spec: S-0525 F1 (n = |P − P₀|², P the centre points with their ground heights)
    let dx = i64::from(c.x) - i64::from(centre.x);
    let dy = i64::from(c.y) - i64::from(centre.y);
    let dz = i64::from(ground(w, c)) - i64::from(ground(w, centre));
    // spec: S-0525 F1 (256 leptons per cell, squared distance)
    let sides = [dx * 256, dy * 256, dz];
    let n = if w.object_cap_active() {
        sides.into_iter().fold(0u64, |sum, d| {
            sum.saturating_add(d.unsigned_abs().saturating_pow(2)) // spec: S-0525 F1
        })
    } else {
        sides.into_iter().fold(0u64, |sum, d| {
            sum.wrapping_add(d.unsigned_abs().wrapping_pow(2)) // spec: S-0525 F1
        })
    };
    // spec: S-0525 F1 (d = ⌊√ₜ(n)⌋, the table square root of S-0204 F1)
    let d = root_floor(n, r.quirks.table_root_distance, mode) as i64;
    let big_r = i64::from(reach);
    // spec: S-0525 F1 (c = ((R − d)/R) × L when d ≤ R, else 0; the quotient first, then the product)
    if d > big_r || big_r == 0 {
        return zero();
    }
    big(big_r - d, mode)
        .div(big(big_r, mode), mode)
        .mul(big(i64::from(level), mode), mode)
}

/// The field level of F4's integer form (claim 7): ⌊*L*·*T*/*N*⌋, 0 for
/// *N* < 1.
pub fn field_level(f: &Field) -> i32 {
    // spec: S-0525 claim 7 and F4 (trunc(T × L / N) in 32-bit integers; 0 when N < 1)
    if f.duration < 1 {
        return 0;
    }
    scaled(false, f.level, f.left, f.duration)
}

/// The field level of the field centred on a cell, if there is one
/// (S-0215 claim 31: only a field centred on the unit's cell counts).
pub fn centre_field_level(w: &World, c: CellXY) -> Option<i32> {
    w.radiation.fields.iter().find(|f| f.centre == c).map(|f| {
        if w.object_cap_active() && f.duration > 0 {
            scaled(true, f.level, f.left, f.duration)
        } else {
            field_level(f)
        }
    })
}

/// A cell's radiation *C* as the hit reads it.
pub fn cell_radiation(w: &World, c: CellXY) -> F64 {
    w.radiation.cells.get(&c).copied().unwrap_or(zero())
}

/// The exposure level ℓ of a cell (F6): trunc(min(*C*, *C*<sub>max</sub>)).
pub fn exposure(w: &World, c: CellXY) -> i32 {
    let r = w.rules();
    let mode = r.mode;
    let cap = big(i64::from(r.combat.general.radiation.level_max), mode);
    let cur = cell_radiation(w, c);
    // spec: S-0525 F6 (the comparison is exact; ℓ = trunc(min(C, C_max)))
    truncate(w, if cur.gt(cap) { cap } else { cur })
}

/// The light of a field made or topped up for level `level` (F7, claims 13
/// to 15).
fn make_light(w: &World, level: i32, duration: i32) -> FieldLight {
    let r = w.rules();
    let mode = r.mode;
    let g = &r.combat.general.radiation;
    let cap = big(2000, mode); // spec: S-0525 Constants (light cap 2000 ‰)
    let capped = w.object_cap_active();
    let light = |v: F64| {
        let v = if capped { v.max(cap.negated()) } else { v };
        v.min(cap).to_i32_common()
    };
    // spec: S-0525 F7 (I = trunc(min(L × k_I, 2000)), one rounded multiplication)
    let intensity = light(big(i64::from(level), mode).mul(g.light_factor, mode));
    let mut colour = g.colour;
    if capped {
        // spec: S-0525 Import mapping (RadColor is a byte triple before the snow override)
        colour = colour.map(|k| k.clamp(0, 255));
    }
    if w.theater == Theater::Snow {
        // spec: S-0525 claim 15 (on a snow-theater map the red and blue channels are −128 before the conversion)
        colour[0] = -128;
        colour[2] = -128; // spec: S-0525 F1 (squared lepton differences)
    }
    let mut tint = [0; 3]; // spec: S-0525 claim 15 (snow: red and blue −128)
    for (t, k) in tint.iter_mut().zip(colour) {
        // spec: S-0525 F7 (q_c = trunc(1000 × κ_c / 255), toward zero)
        let q = scaled(capped, 1000, k, 255);
        // spec: S-0525 F7 (t_c = trunc(min(q_c × k_T, 2000)); legacy has an upper cap only)
        *t = light(big(i64::from(q), mode).mul(g.tint_factor, mode));
    }
    // spec: S-0525 F2 (n_I = trunc(N / D_I); ΔI = trunc(I / n_I), 0 for a divisor of 0, claim 16)
    let steps = duration.checked_div(g.light_delay).unwrap_or(0);
    let step = intensity.checked_div(steps).unwrap_or(0);
    FieldLight {
        intensity,
        step,
        tint_start: tint,
        tint,
    }
}

/// The level steps of a duration (F2, claim 16: a divisor of 0 gives 0).
fn level_steps(w: &World, duration: i32) -> i32 {
    // spec: S-0525 F2 (n_L = trunc(N / D_L)) and claim 16 (a level delay of 0: n_L = 0)
    duration
        .checked_div(w.rules().combat.general.radiation.level_delay)
        .unwrap_or(0)
}

/// What a decay step takes from a cell: *c*/*n*<sub>L</sub> (F3).
fn step_amount(c: F64, steps: i32, mode: Rounding) -> F64 {
    // spec: S-0525 F3 (the quotient c / n_L with n_L converted exactly)
    c.div(big(i64::from(steps), mode), mode)
}

/// A detonation of `weapon` at `cell` leaves radiation there (S-0525
/// claims 1 and 2). Does nothing for a weapon of radiation level 0 or less.
pub fn detonation(w: &mut World, weapon: WeaponId, cell: CellXY) {
    let rules = w.rules_arc();
    let level = rules.combat.weapon(weapon).rad_level;
    if level <= 0 {
        // spec: S-0525 Import mapping (a radiation level of 0 or less leaves no radiation)
        return;
    }
    // spec: S-0525 claim 1 (s = trunc of the warhead's cell spread)
    let spread = rules
        .combat
        .warhead_of(weapon)
        .map_or(0, |h| truncate(w, h.spread));
    // spec: S-0525 claim 2 (a detonation on the centre cell of a live field adds to it, whatever spread it has; otherwise a new field)
    if let Some(i) = w.radiation.fields.iter().position(|f| f.centre == cell) {
        top_up(w, i, level);
    } else if !w.object_cap_active()
        || fields_fit(w, footprint_cost(*w.cells.footprint(), cell, spread))
    {
        make(w, cell, spread, level);
    }
}

/// Makes a new field (claim 2).
fn make(w: &mut World, cell: CellXY, spread: i32, level: i32) {
    let rules = w.rules_arc();
    let mode = rules.mode;
    let reach = if w.object_cap_active() {
        // spec: S-0525 F1 (R = 256 s + 128)
        (i64::from(spread) * 256 + 128).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    } else {
        // spec: S-0525 F1 (legacy reach wraps)
        spread.wrapping_mul(256).wrapping_add(128)
    };
    let duration = duration_for(w, level);
    let f = Field {
        centre: cell,
        spread,
        level,
        duration,
        left: duration,
        level_start: w.tick,
        light_start: w.tick,
        level_steps: level_steps(w, duration),
        steps_taken: 0,
        reach,
        light: make_light(w, level, duration),
    };
    // spec: S-0525 claim 3 (the contribution of F1 is added to every cell the field reaches)
    for c in square(w, cell, spread) {
        let amount = contribution(w, cell, reach, level, c);
        add_to(&mut w.radiation.cells, c, amount, mode);
    }
    w.radiation.fields.push(f);
}

/// Adds radiation of level `added` to the field `i` (claim 4).
fn top_up(w: &mut World, i: usize, added: i32) {
    let rules = w.rules_arc();
    let g = &rules.combat.general.radiation;
    let mode = rules.mode;
    let f = w.radiation.fields[i].clone();
    // spec: S-0525 claim 4 and F4 (L′ = trunc(L × T / N) + L_w in floating point: L and T converted, the product, then the quotient)
    let current = if f.duration < 1 {
        0
    } else {
        let remaining = big(i64::from(f.level), mode)
            .mul(big(i64::from(f.left), mode), mode)
            .div(big(i64::from(f.duration), mode), mode);
        truncate(w, remaining)
    };
    let capped = w.object_cap_active();
    let level = if capped {
        current.saturating_add(added)
    } else {
        current.wrapping_add(added)
    };
    let cells = square(w, f.centre, f.spread);
    // spec: S-0525 claim 4 and claim 16 (the old field's remaining radiation is taken from every cell of its square; with no level steps nothing is removed)
    if f.level_steps != 0 {
        let steps = f.level_steps;
        let times = if rules.quirks.radiation_add_overdraw {
            // spec: S-0525 F5 (r = (c / n_L) × (⌊T / D_L⌋ + 1): one decay step more than remains when ρ ≥ σ; quirks.radiation_add_overdraw)
            let remaining = f.left.checked_div(g.level_delay).unwrap_or(0);
            if capped {
                remaining.saturating_add(1)
            } else {
                remaining.wrapping_add(1)
            }
        } else {
            // spec: S-0525 F5 (the field's own remaining contribution, c × (1 − k / n_L); quirks.radiation_add_overdraw off)
            difference(capped, steps, f.steps_taken).max(0)
        };
        for c in cells.clone() {
            let amount = contribution(w, f.centre, f.reach, f.level, c);
            let r = step_amount(amount, steps, mode).mul(big(i64::from(times), mode), mode);
            take_from(&mut w.radiation.cells, c, r, mode);
        }
    }
    // spec: S-0525 claim 4 (N′ = T′ = L′ × M; both timers start again now; the steps are recomputed for N′; the spread and light radius unchanged)
    let duration = duration_for(w, level);
    let nf = Field {
        level,
        duration,
        left: duration,
        level_start: w.tick,
        light_start: w.tick,
        level_steps: level_steps(w, duration),
        steps_taken: 0,
        // spec: S-0525 claim 4 (its light set afresh from L′ with its old radius)
        light: make_light(w, level, duration),
        ..f
    };
    // spec: S-0525 claim 4 (it then adds the contribution of L′ over its old reach)
    for c in cells {
        let amount = contribution(w, nf.centre, nf.reach, nf.level, c);
        add_to(&mut w.radiation.cells, c, amount, mode);
    }
    w.radiation.fields[i] = nf;
}

/// Row 13 of the tick (S-0203): the field updates, the most recently
/// created first (S-0525 claims 5, 6 and 14). Takes no draw (claim 12).
pub fn maintenance(w: &mut World) {
    for i in (0..w.radiation.fields.len()).rev() {
        update(w, i);
    }
}

fn update(w: &mut World, i: usize) {
    let rules = w.rules_arc();
    let g = &rules.combat.general.radiation;
    let mode = rules.mode;
    let t = w.tick;
    let mut f = w.radiation.fields[i].clone();
    // spec: S-0525 claim 5 (each field update lowers the time left by 1)
    let capped = w.object_cap_active();
    f.left = difference(capped, f.left, 1);
    // spec: S-0525 claim 5 and F2 (a decay step falls due at the first update with t − t_s ≥ D_L, and restarts the timer)
    if difference(capped, t, f.level_start) >= g.level_delay {
        if f.level_steps != 0 {
            for c in square(w, f.centre, f.spread) {
                let amount = contribution(w, f.centre, f.reach, f.level, c);
                // spec: S-0525 F3 (C ← max(0, C − c / n_L))
                let step = step_amount(amount, f.level_steps, mode);
                take_from(&mut w.radiation.cells, c, step, mode);
            }
        }
        f.level_start = t;
        f.steps_taken = if capped {
            f.steps_taken.saturating_add(1)
        } else {
            f.steps_taken.wrapping_add(1)
        };
    }
    // spec: S-0525 claim 14 and F7 (a light step at the first update with t − t_s ≥ D_I: the intensity drops by ΔI and each tint channel becomes trunc(t_c × T / N), integers)
    if difference(capped, t, f.light_start) >= g.light_delay {
        f.light.intensity = difference(capped, f.light.intensity, f.light.step);
        for (tint, start) in f.light.tint.iter_mut().zip(f.light.tint_start) {
            *tint = scaled(capped, start, f.left, f.duration);
        }
        f.light_start = t;
    }
    // spec: S-0525 claim 6 (a field ends in the update in which its time left reaches 0, after that update's decay step)
    if f.left <= 0 {
        if !rules.quirks.radiation_residue {
            // spec: S-0525 claim 6 and Edge cases (quirks.radiation_residue off: each cell loses what remains of the field's contribution, not below 0)
            let remain = if f.level_steps == 0 {
                None
            } else {
                Some(difference(capped, f.level_steps, f.steps_taken).max(0))
            };
            for c in square(w, f.centre, f.spread) {
                let amount = contribution(w, f.centre, f.reach, f.level, c);
                let r = match remain {
                    None => amount,
                    Some(times) => step_amount(amount, f.level_steps, mode)
                        .mul(big(i64::from(times), mode), mode),
                };
                take_from(&mut w.radiation.cells, c, r, mode);
            }
        }
        w.radiation.fields.remove(i);
    } else {
        w.radiation.fields[i] = f;
    }
}

/// Whether an object is airborne in the sense of S-0525 Terms: on the map
/// and at least 208 leptons above its surface, with the in-the-air answer
/// of S-0501 claim 18 for the two game-wide rocket aircraft types.
fn airborne(w: &World, id: ObjectId) -> bool {
    // spec: S-0525 Terms (airborne: the height test of S-0307; the flight phase for the two game-wide rocket aircraft types, S-0506 claim 22)
    if w.obj(id).is_some_and(|o| o.kind == Kind::Aircraft) {
        crate::combat::weapon::in_air(w, id)
    } else {
        crate::combat::weapon::airborne_by_height(w, id)
    }
}

/// The radiation hit of an object's own turn (claims 8 to 11): on a tick
/// that is a multiple of the application delay, an infantry unit, vehicle
/// or aircraft on the map that is not airborne and not immune takes one hit
/// of trunc(ℓ × *k*<sub>L</sub>) from the radiation of its own cell when ℓ
/// is at least 1.
pub fn hit_turn(w: &mut World, id: ObjectId) {
    if w.radiation.cells.is_empty() {
        return;
    }
    let rules = w.rules_arc();
    let g = &rules.combat.general.radiation;
    // spec: S-0525 claim 16 (an application delay of 0: fields damage nothing, tick 0 included) and claim 9 (t mod A = 0; a negative A acts as its absolute value)
    if g.application_delay == 0 || w.tick.checked_rem(g.application_delay) != Some(0) {
        return;
    }
    let Some(o) = w.obj(id) else { return };
    // spec: S-0525 claim 8 (infantry units, vehicles and aircraft on the map; buildings and objects off the map are never hit)
    if !o.on_map || !matches!(o.kind, Kind::Infantry | Kind::Vehicle | Kind::Aircraft) {
        return;
    }
    // spec: S-0525 claim 8 (the immunity test of the type's own flag, applied before any hit is made)
    if type_combat(w, id).is_none_or(|tc| tc.immune_radiation) {
        return;
    }
    if airborne(w, id) {
        return;
    }
    // spec: S-0525 claim 8 (the cell of the object's position, on whatever layer it stands)
    let cell = o.pos.cell();
    let l = exposure(w, cell);
    // spec: S-0525 claim 9 (a hit only when ℓ ≥ 1)
    if l < 1 {
        return;
    }
    // spec: S-0525 Edge cases (radiation-site warhead absent: fields make no hits, a departure)
    let Some(site) = g.site_warhead else { return };
    // spec: S-0525 F6 (the amount trunc(ℓ × k_L), one rounded multiplication)
    let amount = truncate(
        w,
        big(i64::from(l), rules.mode).mul(g.level_factor, rules.mode),
    );
    // spec: S-0525 claim 10 (the radiation-site warhead at distance 0, defences applied, no attacker and no attacking house, the no-escape marker; delivered even when the amount is 0)
    damage::apply(
        w,
        id,
        Hit {
            amount,
            warhead: Some(site),
            distance: 0,
            attacker: None,
            house: None,
            ignore_defences: false,
            no_escape: true,
        },
    );
}

/// The lights of the live fields, in creation order (claim 13): what the
/// map view adds to its cell lights. A field of negative spread has the
/// radius of its reach and lights no cell.
pub fn lights(w: &World) -> Vec<LightSource> {
    w.radiation
        .fields
        .iter()
        .map(|f| LightSource {
            centre: f.centre,
            // spec: S-0525 claim 13 and Edge cases (the light's radius is the field reach; a negative spread lights no cell, a departure)
            radius: if f.spread < 0 { 0 } else { f.reach },
            intensity: f.light.intensity,
            tint: f.light.tint,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipped_columns_match_the_legal_cells_in_legacy_order() {
        for (width, height) in [(1, 5), (10, 6), (6, 10)] {
            let fp = Footprint::new(width, height, [0, 0, width, height]);
            let side = i32::from(fp.coordinate_side());
            for centre in [CellXY::new(1, width), fp.home_default(), CellXY::new(-1, 5)] {
                for spread in [-1, 0, 1, 4, i32::MAX] {
                    let mut expected = Vec::new();
                    for x in 0..side {
                        for y in 0..side {
                            let cell = CellXY::new(x, y);
                            if fp.is_legal(cell)
                                && (x - centre.x).abs() <= spread
                                && (y - centre.y).abs() <= spread
                            {
                                expected.push(cell);
                            }
                        }
                    }
                    let actual = columns(fp, centre, spread)
                        .flat_map(|(x, ys)| ys.map(move |y| CellXY::new(x, y)));
                    assert_eq!(footprint_cost(fp, centre, spread), expected.len().max(1));
                    assert!(actual.eq(expected));
                }
            }
        }
    }
}
