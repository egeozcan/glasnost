//! The own AI and the genetic mutator (S-0611; PLAN §4.7).
//!
//! A launch turns the infantry it kills into infantry of the launching
//! house (S-0611 claims 3, 4, 7 to 9: the conversion animation's owner is
//! the launching house), and it kills any infantry in its reach, the
//! house's own and its allies' included (claim 4: every listed infantry of
//! any house). So the house loses each own infantry unit in the reach but
//! gets a made unit for it, its allies lose theirs, and each enemy unit
//! becomes a made unit of the house. A person fires a ready mutator where
//! the enemy gain clearly outweighs the own and allied loss, even with some
//! of its own infantry inside, and at the best such target it sees.
//!
//! - The building that gives the mutator is built by the brain's
//!   superweapon step, like every other kind it fires
//!   ([`crate::brain::Brain`], `build_superweapon`).
//! - [`mutate_cell`] picks the target cell: among the seen enemy infantry
//!   cells, the one where gain less loss is largest, with the gain at least
//!   [`OUTWEIGH`] times the loss. Gain: each seen enemy infantry unit in
//!   the reach, its value and the made unit's. Loss: each own infantry
//!   unit, its value less the made unit's; each allied one, its value; in
//!   explosion mode also what the blast is expected to destroy of the
//!   house's and its allies' other objects (S-0611 claim 3: 10 000 hit
//!   points). The reach is what a person reads off the cursor and the map:
//!   in cell mode the effect block, each cell in its swept layer (S-0513 F1
//!   and claim 4); in explosion mode the blast's radius around the cell
//!   centre, in the one layer it hits (S-0303 claims 3 and 4: infantry on a
//!   bridge deck is out of reach of a blast beside or beneath it).
//!   Until M7b AI round 3 any own infantry in the reach vetoed the launch.
//! - Weapons whose warhead has the mutating death kind need no rule of
//!   their own: the brain sends them like any weapon.
//!
//! It reads only what a person in the house's seat sees and draws no random
//! value. The numbers are tuning of our own opponent, not game behaviour.

use std::collections::BTreeMap;

use glasnost_map::CellXY;
use glasnost_sim::rules::Kind;
use glasnost_sim::world::{HouseId, Layer, Object, World};

use crate::scripted::Script;

/// The group size the lane reports the mutator's aim against (the aim
/// itself goes by value).
pub const MIN_GROUP: usize = 3; // nocite: tuning of our own opponent

/// How many times the loss the gain must be for a launch.
pub const OUTWEIGH: i64 = 2; // nocite: tuning of our own opponent (a clear gain, as a person judges it)

/// The blast amount of an explosion-mode launch.
const BLAST: i32 = 10_000; // spec: S-0611 claim 3 (one area hit of 10 000 hit points)

/// What a launch at `c` reaches, as a person reads it off the aiming
/// cursor and the map.
enum Reach {
    /// Cell mode: the effect block, each cell in its swept layer (S-0611
    /// claim 4, S-0513 F1 and claim 4).
    Block(Vec<(CellXY, Vec<Layer>)>),
    /// Explosion mode: the objects of one cell layer within the blast's
    /// radius of the cell centre (S-0611 claim 3, S-0303 claims 3 and 4).
    Blast {
        x: i64,
        y: i64,
        r: i64,
        layer: Layer,
    },
}

impl Reach {
    fn of(w: &World, c: CellXY) -> Reach {
        let m = &w.rules().superweapons.mutation;
        if !m.explosion {
            return Reach::Block(
                glasnost_sim::superweapons::block(w, c)
                    .into_iter()
                    .map(|(_, x)| (x, glasnost_sim::superweapons::swept_layers(w, x)))
                    .collect(),
            );
        }
        let r = m
            .explosion_warhead
            .map_or(0, |h| glasnost_sim::combat::area::radii(w, h).0);
        // spec: S-0611 F1 (the mutation point: the cell centre, lifted onto the deck on a high-bridge cell)
        // spec: S-0303 claim 4 (a detonation on a bridge deck hits only deck objects, else only ground layers)
        let layer = if w.high_bridge(c) {
            Layer::Deck
        } else {
            Layer::Ground
        };
        Reach::Blast {
            x: i64::from(c.x) * 256 + 128, // spec: S-0611 F1
            y: i64::from(c.y) * 256 + 128, // spec: S-0611 F1
            r: i64::from(r),
            layer,
        }
    }

    fn holds(&self, o: &Object) -> bool {
        match self {
            Reach::Block(cells) => {
                let c = o.pos.cell();
                cells
                    .iter()
                    .any(|(x, layers)| *x == c && layers.contains(&o.layer))
            }
            Reach::Blast { x, y, r, layer } => {
                let (dx, dy) = (i64::from(o.pos.x) - x, i64::from(o.pos.y) - y);
                o.layer == *layer && dx * dx + dy * dy <= r * r
            }
        }
    }
}

/// The value of the unit a conversion makes for the house: the made type
/// of the conversion animation (S-0611 claims 8 and 9, F4), 0 when it
/// makes none.
fn made_value(w: &World) -> i64 {
    let r = w.rules();
    let m = &r.superweapons.mutation;
    let i = m
        .anim
        .and_then(|a| r.animations.get(a as usize))
        .map_or(-1, |a| a.make_infantry);
    // spec: S-0611 F4 (the made type is entry i when 0 ≤ i < n; otherwise nothing is created)
    usize::try_from(i)
        .ok()
        .and_then(|i| m.made.get(i).copied())
        .flatten()
        .map_or(0, |t| {
            i64::from(
                glasnost_sim::econ::production::cost_field(
                    w,
                    glasnost_sim::econ::TypeRef {
                        kind: Kind::Infantry,
                        index: t,
                    },
                )
                .max(1),
            )
        })
}

/// Magnitude past which explosion-mode radius or coordinates skip x-range
/// pruning (never risks integer wrap).
// nocite: design: perf (conservative spatial-filter bound)
const BLAST_BIG: i64 = 1 << 24;

/// Collects friendly live objects, using the original membership predicate
/// when the roster cannot provide one disjoint slice per friendly house.
fn friendly_objects<'w>(
    script: &Script,
    w: &'w World,
    friendly: impl Fn(HouseId) -> bool,
    mut keep: impl FnMut(&Object) -> bool,
) -> Vec<&'w Object> {
    if let Some(roster) = script.allied_roster(w) {
        let house = script.house;
        let me = &w.houses[usize::from(house.0)];
        let allies = me.allies.iter().copied().filter(|&h| h != house);
        let mut out = Vec::new();
        for h in std::iter::once(house).chain(allies) {
            if let Some(ids) = roster.own_slice(h) {
                for &id in ids {
                    if let Some(o) = w.obj(id)
                        && keep(o)
                    {
                        out.push(o);
                    }
                }
            }
        }
        return out;
    }
    w.objects
        .values()
        .filter(|o| o.on_map && o.health > 0 && o.owner.is_some_and(&friendly) && keep(o))
        .collect()
}

/// The best target cell for the house of `script` and what it is worth:
/// `(cell, gain, loss, enemy infantry reached)`, among the cells where the
/// gain is at least [`OUTWEIGH`] times the loss.
fn best(script: &Script, w: &World) -> Option<(CellXY, i64, i64, usize)> {
    let house = script.house;
    let enemies: Vec<&Object> = script
        .seen_enemies(w)
        .iter()
        .filter_map(|&(id, _)| w.obj(id))
        .filter(|o| o.kind == Kind::Infantry)
        .collect();
    if enemies.is_empty() {
        return None;
    }
    let me = &w.houses[usize::from(house.0)];
    let m = &w.rules().superweapons.mutation;
    let explosion = m.explosion;
    let made = made_value(w);
    let friends = friendly_objects(
        script,
        w,
        |h| h == house || me.allied_with(h),
        |o| o.kind == Kind::Infantry,
    );
    let mut cands: Vec<CellXY> = enemies.iter().map(|o| o.pos.cell()).collect();
    cands.sort_by_key(|c| (c.y, c.x));
    cands.dedup();
    if !explosion {
        // Cell mode: bucket enemies and friends by `(cell, layer)` so each
        // candidate only queries the <= 9 cells of `superweapons::block(w, c)`.
        let mut enemy_cells: BTreeMap<(CellXY, Layer), (usize, i64)> = BTreeMap::new();
        for &o in &enemies {
            let e = enemy_cells.entry((o.pos.cell(), o.layer)).or_default();
            e.0 += 1;
            e.1 += crate::dominator::value(w, o) + made;
        }
        let mut friend_cells: BTreeMap<(CellXY, Layer), i64> = BTreeMap::new();
        for &f in &friends {
            let v = crate::dominator::value(w, f);
            let fl = if f.owner == Some(house) {
                (v - made).max(0)
            } else {
                v
            };
            *friend_cells.entry((f.pos.cell(), f.layer)).or_default() += fl;
        }
        return cands
            .into_iter()
            .filter_map(|c| {
                let mut count: usize = 0;
                let mut gain = 0i64;
                let mut loss = 0i64;
                for (_, x) in glasnost_sim::superweapons::block(w, c) {
                    for l in glasnost_sim::superweapons::swept_layers(w, x) {
                        if let Some(&(n, g)) = enemy_cells.get(&(x, l)) {
                            count += n;
                            gain += g;
                        }
                        if let Some(&fl) = friend_cells.get(&(x, l)) {
                            loss += fl;
                        }
                    }
                }
                (count > 0 && gain >= OUTWEIGH * loss).then_some((c, gain, loss, count))
            })
            .max_by_key(|&(c, gain, loss, _)| (gain - loss, std::cmp::Reverse((c.y, c.x))));
    }

    // Explosion mode: hoist spread radius, `Hit::of`, per-infantry values,
    // x-sorted infantry lists, and spatially indexed friendly non-infantry.
    let r = i64::from(
        m.explosion_warhead
            .map_or(0, |h| glasnost_sim::combat::area::radii(w, h).0),
    );
    let r2 = r * r;
    // The original squared-distance sum can wrap on extreme positions.
    // In that case keep every point for the original predicate on both sides.
    let can_prune = (0..=BLAST_BIG).contains(&r)
        && enemies.iter().chain(&friends).all(|o| {
            i64::from(o.pos.x).abs() <= BLAST_BIG && i64::from(o.pos.y).abs() <= BLAST_BIG
        });
    let mut enemy_pts: Vec<(i64, i64, Layer, i64)> = enemies
        .iter()
        .map(|o| {
            (
                i64::from(o.pos.x),
                i64::from(o.pos.y),
                o.layer,
                crate::dominator::value(w, o) + made,
            )
        })
        .collect();
    enemy_pts.sort_unstable_by_key(|&(x, y, _, _)| (x, y));
    let mut friend_pts: Vec<(i64, i64, Layer, i64)> = friends
        .iter()
        .map(|f| {
            let v = crate::dominator::value(w, f);
            let fl = if f.owner == Some(house) {
                (v - made).max(0)
            } else {
                v
            };
            (i64::from(f.pos.x), i64::from(f.pos.y), f.layer, fl)
        })
        .collect();
    friend_pts.sort_unstable_by_key(|&(x, y, _, _)| (x, y));
    let hit = crate::dominator::Hit::of(w, BLAST, m.explosion_warhead);
    let friendly_blast = hit.map(|_| {
        // The original blast-loss scan used list membership, even when
        // a saved alliance list was not sorted for House::allied_with.
        let non_inf = friendly_objects(
            script,
            w,
            |h| h == house || me.allies.contains(&h),
            // spec: S-0303 claim 4. Hit::on checks the layer before airborne status.
            |o| o.kind != Kind::Terrain && o.kind != Kind::Infantry,
        );
        crate::dominator::BlastIndex::new(w, non_inf.into_iter())
    });

    cands
        .into_iter()
        .filter_map(|c| {
            // spec: S-0611 F1 (the mutation point: the cell centre, lifted onto the deck on a high-bridge cell)
            // spec: S-0303 claim 4 (a detonation on a bridge deck hits only deck objects, else only ground layers)
            let layer = if w.high_bridge(c) {
                Layer::Deck
            } else {
                Layer::Ground
            };
            let cx = i64::from(c.x) * 256 + 128; // spec: S-0611 F1
            let cy = i64::from(c.y) * 256 + 128; // spec: S-0611 F1
            let in_x = can_prune && cx.abs() <= BLAST_BIG && cy.abs() <= BLAST_BIG;
            let e_slice = if in_x {
                let lo = enemy_pts.partition_point(|&(x, _, _, _)| x < cx - r);
                let hi = enemy_pts.partition_point(|&(x, _, _, _)| x <= cx + r);
                &enemy_pts[lo..hi]
            } else {
                &enemy_pts[..]
            };
            let mut count: usize = 0;
            let mut gain = 0i64;
            for &(x, y, l, g) in e_slice {
                if l == layer {
                    let (dx, dy) = (x - cx, y - cy);
                    if dx * dx + dy * dy <= r2 {
                        count += 1;
                        gain += g;
                    }
                }
            }
            if count == 0 {
                return None;
            }
            let f_slice = if in_x {
                let lo = friend_pts.partition_point(|&(x, _, _, _)| x < cx - r);
                let hi = friend_pts.partition_point(|&(x, _, _, _)| x <= cx + r);
                &friend_pts[lo..hi]
            } else {
                &friend_pts[..]
            };
            let mut loss = 0i64;
            for &(x, y, l, fl) in f_slice {
                if l == layer {
                    let (dx, dy) = (x - cx, y - cy);
                    if dx * dx + dy * dy <= r2 {
                        loss += fl;
                    }
                }
            }
            if let (Some(hit), Some(index)) = (hit, friendly_blast.as_ref()) {
                // spec: S-0611 claim 3 (one area hit with the explosion warhead; its reach, falloff and versus are S-0303's and S-0302's) and F1 (centred on the mutation point, lifted by the bridge lift on a high-bridge cell)
                // spec: S-0303 claim 4 (a point on a high-bridge cell more than half a deck above the terrain hits the deck layer only)
                // design: own AI (#34): the estimate reads the blast's own point and layer, not the dominator's ground point
                let blast = crate::dominator::Blast {
                    at: glasnost_sim::superweapons::cell_point(w, c, true),
                    layer,
                };
                index.query(blast, hit.r(), |o| {
                    if let Some(dmg) = hit.on(w, blast, o) {
                        loss += crate::dominator::object_loss(w, o, dmg);
                    }
                });
            }
            (gain >= OUTWEIGH * loss).then_some((c, gain, loss, count))
        })
        .max_by_key(|&(c, gain, loss, _)| (gain - loss, std::cmp::Reverse((c.y, c.x))))
}

/// The genetic mutator's target cell for the house of `script`, if a
/// target worth it is seen.
pub(crate) fn mutate_cell(script: &Script, w: &World) -> Option<CellXY> {
    best(script, w).map(|(c, ..)| c)
}

/// The objects in play that a launch at `c` reaches, as a person reads the
/// reach off the cursor: infantry in cell mode, every object of the blast's
/// layer in explosion mode.
pub(crate) fn reached(w: &World, c: CellXY) -> Vec<glasnost_sim::world::ObjectId> {
    let explosion = w.rules().superweapons.mutation.explosion;
    let reach = Reach::of(w, c);
    w.objects
        .values()
        .filter(|o| o.on_map && o.health > 0)
        .filter(|o| explosion || o.kind == Kind::Infantry)
        .filter(|o| reach.holds(o))
        .map(|o| o.id)
        .collect()
}

/// A lane diagnostic of the mutator's aim for `house`: the seen enemy
/// infantry, the most of them one launch reaches with no regard to the
/// house's own, and the best target's gain, loss and enemy infantry
/// reached, if one is worth a launch.
pub fn probe(
    w: &World,
    house: glasnost_sim::world::HouseId,
) -> (usize, usize, Option<(i64, i64, usize)>) {
    let script = Script::new(house, crate::brain::default_plan());
    let enemies: Vec<&Object> = script
        .seen_enemies(w)
        .iter()
        .filter_map(|&(id, _)| w.obj(id))
        .filter(|o| o.kind == Kind::Infantry)
        .collect();
    let mut any = 0;
    for e in &enemies {
        let reach = Reach::of(w, e.pos.cell());
        any = any.max(enemies.iter().filter(|x| reach.holds(x)).count());
    }
    (
        enemies.len(),
        any,
        best(&script, w).map(|(_, g, l, n)| (g, l, n)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_sim::testkit::{self, spawn};
    use glasnost_sim::world::Pos;

    fn explosion() -> (World, Script, CellXY) {
        let mut r = crate::fixture_m7b::ruleset();
        r.globals.quirks.table_root_distance = false;
        r.sim.general.economy.shroud = Some(false);
        let sw = &mut r.sim.general.superweapons;
        sw.mutate_explosion = Some(true);
        sw.mutate_explosion_warhead = Some("PSIONIC".into());
        sw.anim_to_infantry = Some(Vec::new());
        r.sim.warheads.get_mut("PSIONIC").unwrap().percent_at_max =
            Some(glasnost_rules::sim::Decimal("1".into()));
        let mut w = testkit::game_with(&r, 32, 1);
        let c = CellXY::new(32, 32);
        let s = Script::new(HouseId(0), crate::fixture::plan());
        spawn(&mut w, Kind::Infantry, "MADMAN", 1, c, 0);
        assert_eq!(made_value(&w), 0);
        assert_eq!(mutate_cell(&s, &w), Some(c));
        (w, s, c)
    }

    // spec: S-0611 claims 3–4 (infantry within reach), S-0209 Terms (allies)
    #[test]
    fn saved_allies_use_house_membership_and_count_each_infantry_once() {
        let (mut w, s, c) = explosion();
        spawn(&mut w, Kind::Infantry, "MADMAN", 1, c, 0);
        let friend = spawn(&mut w, Kind::Infantry, "MADMAN", 0, c, 0);
        let ally = HouseId(2);
        w.houses.push(w.houses[0].clone());
        w.obj_mut(friend).unwrap().owner = Some(ally);
        let value = crate::dominator::value(&w, w.obj(friend).unwrap());
        for allies in [
            vec![s.house, ally],
            vec![s.house, ally, ally],
            vec![ally, s.house],
        ] {
            w.houses[0].allies = allies;
            let expected = if w.houses[0].allied_with(ally) {
                Some((c, 2 * value, value, 2))
            } else {
                Some((c, 3 * value, 0, 3))
            };
            assert_eq!(best(&s, &w), expected);
            s.begin_think_with_roster(crate::scripted::TickRoster::new(&w));
            assert_eq!(best(&s, &w), expected);
            s.end_think();
        }
    }

    // spec: S-0611 claim 3, S-0303 claim 4
    #[test]
    fn ground_blast_skips_deck_aircraft_before_height_check() {
        let (mut w, s, c) = explosion();
        let jet = spawn(&mut w, Kind::Aircraft, "JET", 0, c, 0);
        let o = w.obj_mut(jet).unwrap();
        o.layer = Layer::Deck;
        o.pos.z = i32::MIN;
        assert_eq!(mutate_cell(&s, &w), Some(c));
    }

    // spec: S-0611 claim 3, S-0303 claim 7
    #[test]
    fn unsorted_saved_allies_still_count_vehicle_blast_loss() {
        let (mut w, s, c) = explosion();
        let ally = HouseId(2);
        w.houses.push(w.houses[0].clone());
        w.houses[0].allies = vec![ally, s.house];
        assert!(!w.houses[0].allied_with(ally));
        let friend = spawn(&mut w, Kind::Vehicle, "GUNNER", 0, c, 0);
        w.obj_mut(friend).unwrap().owner = Some(ally);
        let blast = crate::dominator::Blast::ground(&w, c);
        let warhead = w.rules().superweapons.mutation.explosion_warhead;
        assert!(crate::dominator::blast_value(&w, blast, BLAST, warhead, |o| o.id == friend) > 0);
        assert_eq!(best(&s, &w), None);
        s.begin_think_with_roster(crate::scripted::TickRoster::new(&w));
        assert_eq!(best(&s, &w), None);
        s.end_think();
    }

    // spec: S-0611 claim 3, S-0303 claim 7, S-0204 claim 5
    #[test]
    fn mutator_counts_friendly_damage_after_spatial_root_narrowing() {
        let (mut w, s, c) = explosion();
        let friend = spawn(&mut w, Kind::Vehicle, "GUNNER", 0, CellXY::new(24, 24), 0);
        w.obj_mut(friend).unwrap().pos = Pos::new(1 << 24, 1 << 24, -i32::MAX);
        let blast = crate::dominator::Blast::ground(&w, c);
        let warhead = w.rules().superweapons.mutation.explosion_warhead;
        assert!(glasnost_sim::combat::area::object_distance(&w, blast.at, friend) < 0);
        let loss = crate::dominator::blast_value(&w, blast, BLAST, warhead, |o| o.id == friend);
        assert!(loss > 0);
        assert_eq!(mutate_cell(&s, &w), None);
    }

    // spec: S-0611 claim 3 and F1 (the explosion's reach).
    // Only unchecked builds evaluate the original overflowing squared sum.
    #[cfg(not(debug_assertions))]
    #[test]
    fn mutator_keeps_wrapping_infantry_distances() {
        let (mut w, s, c) = explosion();
        let friend = spawn(&mut w, Kind::Infantry, "MADMAN", 0, CellXY::new(24, 24), 0);
        w.obj_mut(friend).unwrap().pos = Pos::new(i32::MIN, i32::MIN, 0);
        assert!(Reach::of(&w, c).holds(w.obj(friend).unwrap()));
        assert_eq!(mutate_cell(&s, &w), None);
    }
}
