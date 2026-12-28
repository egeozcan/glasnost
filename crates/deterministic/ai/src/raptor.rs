//! Raptor plays the free pack. With a lone construction vehicle, train
//! infantry while the yard works on the first refinery. With escorts,
//! protect the expanding economy and assemble infantry and artillery.
//! Scouts split up until one sees a base. The column attacks together.
//!
//! The plan uses roles, weapon ranges and prices from the sidebar. The only
//! enemy list comes from `Script::seen_enemies`. Start waypoints are
//! public. Their occupants have to be discovered.

use std::collections::BTreeMap;
use std::sync::Arc;

use glasnost_map::{CellXY, Map};
use glasnost_sim::combat::{range, weapon};
use glasnost_sim::econ::{TypeRef, production, sell, shroud, tech};
use glasnost_sim::orders::{self, Order};
use glasnost_sim::probe::{Phase, Probe};
use glasnost_sim::rules::{Behaviour, FactoryKind, Kind};
use glasnost_sim::structures::engineer;
use glasnost_sim::targeting::Action;
use glasnost_sim::world::{AiDifficulty, HouseId, ObjectId, Target, World};
use serde::{Deserialize, Serialize};

use crate::brain::{Brain, EASY_EVERY};
use crate::scripted::{self, Role, Script, can_attack, dist2, idle, role_of};
use crate::scripts::{AiScript, Schedule, View};
use crate::{special, tech_buildings, vanguard};

/// Stable script id in setups, replays and saves.
pub const ID: u8 = 4; // nocite: design: own AI (Raptor)

const BARRACKS: Role = Role::Factory(FactoryKind::Infantry); // nocite: own build plan
const FACTORY: Role = Role::Factory(FactoryKind::Vehicle); // nocite: own build plan
const RESERVE: i32 = 500; // nocite: design: own AI (Raptor), credits for repairs and reinforcements
const SEARCH_STEP: i32 = 6; // nocite: design: own AI (Raptor), cells between search points
const MUSTER_UNTIL: i32 = 10_650; // nocite: design: own AI (Raptor), time to field artillery and a screen
const CELL: i32 = 256; // spec: S-0204 claim 2 (leptons per cell)

/// Choose once from our own starting force. Losing an escort later
/// should not switch the build order halfway through a game.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Opening {
    Infantry,
    CombinedArms,
}

impl Opening {
    fn scout(self, w: &World, id: ObjectId) -> bool {
        if self == Self::Infantry {
            return true;
        }
        let Some(o) = w.obj(id) else { return false };
        let t = tech::type_of(o);
        // nocite: design: own AI (Raptor), keep expensive units in the column
        (o.kind == Kind::Infantry && production::cost_field(w, t) < 290)
            || (w.tick >= MUSTER_UNTIL && !crate::siege::naval(w, t))
    }
}

/// One house's attack plan. A scout keeps the waypoint it was sent to
/// even if another scout clears a different waypoint first.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Raptor {
    base: Brain,
    opening: Opening,
    scouts: BTreeMap<ObjectId, CellXY>,
    /// Where to look for the rest of a partially explored base, and when
    /// we last saw a building there. Never look up a lost contact by id.
    last_site: Option<(CellXY, i32)>,
}

impl Raptor {
    /// Starts with the house's own base and the map's public start cells.
    pub fn start(w: &World, map: &Map, house: HouseId) -> Self {
        let base = Brain::new(w, map, house);
        let opening = if base.script().own(w).len() > 1 {
            Opening::CombinedArms
        } else {
            Opening::Infantry
        };
        Self {
            base,
            opening,
            scouts: BTreeMap::new(),
            last_site: None,
        }
    }

    /// Base state for the per-house game diagnostics.
    pub fn base(&self) -> &Brain {
        &self.base
    }

    fn manage_base(&self, w: &World, level: AiDifficulty, army: &[ObjectId], out: &mut Vec<Order>) {
        let s = self.base.script();
        let own = s.own(w);
        // A vehicle unable to deploy here needs to move first. Giving
        // both orders in one tick would discard the move.
        self.base.find_deploy_spot(w, out);
        s.deploy_base(w, &own, out);
        self.base.rebuild_yard(w, out);

        let harvesters = s.of_role(w, Role::Harvester);
        let economy = Economy {
            miners: harvesters.len(),
            refineries: s.of_role(w, Role::Refinery).len(),
            barracks: s.of_role(w, BARRACKS).len(),
            factories: s.of_role(w, FACTORY).len(),
        };
        s.send_harvesters(w, &harvesters, economy.refineries > 0, out);
        let credits = w.houses[usize::from(s.house.0)].credits;
        if level != AiDifficulty::Easy && credits >= RESERVE {
            for &id in own.iter() {
                if w.obj(id)
                    .is_some_and(|o| o.kind == Kind::Building && !o.econ.building.repairing)
                    && sell::repairable(w, id)
                {
                    out.push(Order::Repair { actor: id });
                }
            }
        }
        produce(s, w, level, self.opening, &economy, army, out);
    }

    /// Send one scout to each unexplored start, longest trip first.
    /// Return the staging point for the rest of the army while we wait.
    fn assign_scouts(&mut self, w: &World, army: &[ObjectId], home: CellXY) -> Option<CellXY> {
        if self.last_site.is_some() {
            self.scouts.clear();
            return None;
        }
        let s = self.base.script();
        let sites = s.enemy_starts(w);
        let open: Vec<_> = sites
            .iter()
            .copied()
            .filter(|&c| !shroud::explored(w, s.house, c))
            .collect();
        self.scouts
            .retain(|id, goal| army.contains(id) && open.contains(goal));
        for &goal in open.iter().rev() {
            if !self.scouts.values().any(|&c| c == goal)
                && let Some(&id) = army.iter().find(|&&id| {
                    !self.scouts.contains_key(&id) && idle(w, id) && self.opening.scout(w, id)
                })
            {
                self.scouts.insert(id, goal);
            }
        }
        let ready = match self.opening {
            Opening::Infantry => open.is_empty() || w.tick >= scripted::OPENING,
            Opening::CombinedArms => sites.is_empty() || w.tick >= MUSTER_UNTIL,
        };
        if ready {
            return None;
        }
        // Keep the column together just beyond the base. Marching to
        // the centre too early splits it on opposite shores of a lake.
        let n = sites.len() as i32;
        // nocite: design: own AI (Raptor), a quarter of the way to the mean start
        Some(CellXY::new(
            (home.x * 3 + sites.iter().map(|c| c.x).sum::<i32>() / n) / 4,
            (home.y * 3 + sites.iter().map(|c| c.y).sum::<i32>() / n) / 4,
        ))
    }

    /// Sweep either side of the last building for the rest of the base
    /// before sending the column all the way to another start.
    fn sweep(&mut self, w: &World, main: Option<&Contact>) -> Vec<CellXY> {
        if let Some(target) = main {
            self.last_site = Some((target.cell, w.tick));
            return Vec::new();
        }
        let mut points = Vec::new();
        // nocite: design: own AI (Raptor), radius and patience of a local sweep
        if let Some((c, when)) = self.last_site
            && w.tick - when < 900
        {
            for dy in (-12..=12).step_by(4) {
                for dx in (-12..=12).step_by(4) {
                    let at = CellXY::new(c.x + dx, c.y + dy);
                    if w.cells.usable(at) && !shroud::explored(w, self.house(), at) {
                        points.push(at);
                    }
                }
            }
            points.sort_by_key(|&at| dist2(c, at));
        }
        if points.is_empty() {
            self.last_site = None;
        }
        points
    }

    fn command(&mut self, w: &World, level: AiDifficulty, army: &[ObjectId], out: &mut Vec<Order>) {
        let Some(home) = self.base.script().home(w) else {
            return;
        };
        let enemies = contacts(self.base.script(), w);
        let main = enemies
            .iter()
            .filter(|e| e.building)
            .min_by_key(|e| (priority(e.role), dist2(home, e.cell), e.id));
        let mut search = Search {
            sweep: self.sweep(w, main),
            rally: self.assign_scouts(w, army, home),
            ..Search::default()
        };
        let forming = self.opening == Opening::CombinedArms && w.tick < MUSTER_UNTIL;
        // nocite: design: own AI (Raptor), guard the approach from the scouted base
        let guard = main
            .map(|e| CellXY::new((home.x * 5 + e.cell.x) / 6, (home.y * 5 + e.cell.y) / 6))
            .or(search.rally);

        for &id in army {
            let Some(o) = w.obj(id) else { continue };
            let ready = idle(w, id);
            let close = local_target(w, id, &enemies, level, self.opening, home);
            let scout = self.scouts.get(&id).copied();
            if forming && close.is_none() && scout.is_none() {
                // nocite: design: own AI (Raptor), spread out around the rally point
                if ready
                    && let Some(point) = guard
                    && dist2(o.pos.cell(), point) > 5 * 5
                {
                    let c = self.base.script().reachable(w, id, point, &mut search.near);
                    out.push(advance(id, c));
                }
                continue;
            }
            let target = close.or_else(|| main.map(|e| e.id).filter(|&e| can_attack(w, id, e)));
            if let Some(e) = target {
                if o.target != Some(Target::Object(e)) || ready {
                    out.push(Order::Behaviour {
                        actor: id,
                        behaviour: Behaviour::Attack,
                        attack_move: false,
                        target: Some(Target::Object(e)),
                        dest: None,
                    });
                }
                continue;
            }

            if ready
                && let Some(c) = search.goal(self.base.script(), w, id, scout, &enemies)
                && dist2(o.pos.cell(), c) > 1
            {
                out.push(advance(id, c));
            }
        }
    }
}

fn advance(actor: ObjectId, c: CellXY) -> Order {
    Order::Behaviour {
        actor,
        behaviour: Behaviour::Move,
        attack_move: true,
        target: None,
        dest: Some(Target::Cell(c)),
    }
}

/// One think's sightings. Role and health are read only after the
/// shared shroud, alliance, cloak and disguise checks.
struct Contact {
    id: ObjectId,
    cell: CellXY,
    role: Option<Role>,
    building: bool,
    health: i32,
}

fn contacts(s: &Script, w: &World) -> Vec<Contact> {
    s.seen_enemies(w)
        .iter()
        .copied()
        .filter_map(|(id, cell)| {
            let o = w.obj(id)?;
            Some(Contact {
                id,
                cell,
                role: role_of(w, tech::type_of(o)),
                building: o.kind == Kind::Building,
                health: o.health,
            })
        })
        .collect()
}

// nocite: design: own AI (Raptor), break production before the economy
fn priority(role: Option<Role>) -> u8 {
    match role {
        Some(BARRACKS) => 0,
        Some(Role::Yard) => 1,
        Some(FACTORY) => 2,
        Some(Role::Power) => 3,
        Some(Role::Refinery) => 4,
        _ => 5,
    }
}

/// Nearby defenders take precedence over a building. Concentrate fire
/// on a wounded defender already in range before chasing another.
/// With an escort, reinforcements near home intercept incoming raids.
/// Hard also does this during an infantry rush.
fn local_target(
    w: &World,
    id: ObjectId,
    enemies: &[Contact],
    level: AiDifficulty,
    opening: Opening,
    home: CellXY,
) -> Option<ObjectId> {
    let at = w.obj(id)?.pos.cell();
    let reach = crate::reach::Reach::of(w, id);
    // nocite: design: own AI (Raptor), interception and engagement radii
    let defend = (level == AiDifficulty::Hard
        || (opening == Opening::CombinedArms && level == AiDifficulty::Normal))
        && dist2(at, home) <= 20 * 20;
    // nocite: design: own AI (Raptor), artillery can support a wider front
    let radius = if opening == Opening::CombinedArms {
        12
    } else {
        9
    };
    let mut best: Option<(u8, bool, i32, i64, ObjectId)> = None;
    for e in enemies {
        let d = dist2(at, e.cell);
        // nocite: design: own AI (Raptor), close on defenders just outside rifle range
        let engage = e.role == Some(Role::Army)
            && (d <= radius * radius || (defend && dist2(home, e.cell) <= 14 * 14));
        // nocite: design: own AI (Raptor), prefer the army, then barracks and income
        let rank = match e.role {
            Some(Role::Army) => 0,
            Some(Role::Harvester) => 2,
            other => 1 + priority(other),
        };
        // Fast lower-bound prune by rank alone before calling `reach.may`.
        if best.is_some_and(|b| rank > b.0) {
            continue;
        }
        if !engage && !reach.may(w, e.id) {
            continue;
        }
        // Every remaining contact might be in range. An engaged contact
        // is scored by its exact range even when it could be chased.
        let lb = (rank, false, e.health, d, e.id);
        if best.is_some_and(|b| lb >= b) {
            continue;
        }
        let target = Some(Target::Object(e.id));
        // spec: S-0308 claims 3 and 14 (same slot for range and firing checks)
        let (slot, weapon) = weapon::would_use(w, id, target);
        if weapon.is_none() {
            continue;
        }
        // spec: S-0307 claims 2–9 and 14 (range of the chosen weapon)
        let in_range = range::in_range(w, id, weapon, target, None);
        if !(in_range || engage) {
            continue;
        }
        let key = (
            rank,
            !in_range,
            if in_range { e.health } else { 0 },
            d,
            e.id,
        );
        if best.is_some_and(|b| key >= b) {
            continue;
        }
        // spec: S-0301 claim 9 (lasting firing check)
        if matches!(
            glasnost_sim::combat::check::check_lasting(w, id, target, slot),
            glasnost_sim::combat::check::Answer::Illegal
                | glasnost_sim::combat::check::Answer::Impossible
        ) {
            continue;
        }
        best = Some(key);
    }
    best.map(|(_, _, _, _, id)| id)
}

/// Search goals shared by the column this think. Each soldier gets
/// a different patch of shroud. Generate the full grid only if needed.
#[derive(Default)]
struct Search {
    sweep: Vec<CellXY>,
    rally: Option<CellXY>,
    near: BTreeMap<(u8, u32), CellXY>,
    grid: Option<Vec<CellXY>>,
}

impl Search {
    fn goal(
        &mut self,
        s: &Script,
        w: &World,
        id: ObjectId,
        scout: Option<CellXY>,
        enemies: &[Contact],
    ) -> Option<CellXY> {
        let at = w.obj(id)?.pos.cell();
        let reaches = crate::brain::reach_test(w, id);
        if let Some(k) = self.sweep.iter().position(|&c| reaches(c)) {
            return Some(self.sweep.remove(k));
        }
        if let Some(c) = scout {
            return Some(c);
        }
        if let Some(point) = self.rally {
            let c = s.reachable(w, id, point, &mut self.near);
            // nocite: design: own AI (Raptor), leave room for the formation
            return (dist2(at, c) > 4 * 4).then_some(c);
        }
        let mut best_enemy: Option<(i64, ObjectId, CellXY)> = None;
        for e in enemies {
            let d = dist2(e.cell, at);
            if best_enemy.is_some_and(|(bd, bid, _)| (d, e.id) >= (bd, bid)) {
                continue;
            }
            if can_attack(w, id, e.id) {
                best_enemy = Some((d, e.id, e.cell));
            }
        }
        if let Some((_, _, cell)) = best_enemy {
            return Some(cell);
        }
        let cells = self.grid.get_or_insert_with(|| {
            scripted::search_grid(w, SEARCH_STEP)
                .into_iter()
                .filter(|&c| w.cells.usable(c) && !shroud::explored(w, s.house, c))
                .collect()
        });
        // Prune by running `best_d` before calling `reaches(c)`; strict `<`
        // preserves `min_by_key`'s first-index tie-breaking and exact
        // `swap_remove(index)` order.
        let mut best_cell: Option<(i64, usize)> = None;
        for (idx, &c) in cells.iter().enumerate() {
            let d = dist2(at, c);
            if best_cell.is_some_and(|(bd, _)| d >= bd) {
                continue;
            }
            if reaches(c) {
                best_cell = Some((d, idx));
            }
        }
        let (_, index) = best_cell?;
        Some(cells.swap_remove(index))
    }
}

/// What the house has in operation at the start of this think.
struct Economy {
    miners: usize,
    refineries: usize,
    barracks: usize,
    factories: usize,
}

/// All three lines pay from one balance. Keep money for the first
/// refinery, including the amount still owed on work in progress.
fn produce(
    s: &Script,
    w: &World,
    level: AiDifficulty,
    opening: Opening,
    economy: &Economy,
    army: &[ObjectId],
    out: &mut Vec<Order>,
) {
    use production::LineKind;
    let h = s.house;
    let lines = || w.econ.lines.lines.iter().filter(|l| l.house == h);
    let free = |kind| !lines().any(|l| l.kind == kind && (l.item.is_some() || !l.queue.is_empty()));
    let mut budget = w.houses[usize::from(h.0)].credits;
    for item in lines().filter_map(|l| l.item.as_ref()) {
        budget = budget.saturating_sub(item.owed);
    }
    if free(LineKind::Building)
        && let Some(what) = next_building(s, w, level, opening, economy)
    {
        budget = budget.saturating_sub(production::price(w, h, what));
        out.push(Order::Build { what });
    }
    // With starting forces, fund the miners first. A small screen
    // suffices until ore is coming in from several harvesters.
    let engineer = if opening == Opening::CombinedArms {
        claim_income(s, w, out)
    } else {
        None
    };
    // Leave room in the budget for the first few long-range guns.
    // Ships cannot join the column on land.
    // nocite: design: own AI (Raptor), field three mobile guns
    let supported = opening == Opening::CombinedArms
        && army
            .iter()
            .filter_map(|&id| w.obj(id))
            .filter(|o| long_range(w, tech::type_of(o)))
            .nth(2)
            .is_some();
    // nocite: design: own AI (Raptor), initial screen and troop replacement
    let train = opening == Opening::Infantry
        || engineer.is_some()
        || (army.len() < 6 && budget > 800)
        || (economy.miners >= 3 && (budget > 100 || army.len() < 9 || supported));
    if train
        && economy.barracks > 0
        && free(LineKind::Infantry)
        && let Some(what) = engineer.or_else(|| soldier(s, w, opening, army))
    {
        let left = budget.saturating_sub(production::price(w, h, what));
        if economy.refineries > 0 || left >= RESERVE {
            budget = left;
            out.push(Order::Build { what });
        }
    }

    // The vehicle factory backs up the column when we can afford it.
    // Replace lost harvesters first. Leave the line to a replacement
    // construction vehicle if the yard was just destroyed.
    if economy.factories == 0
        || !free(LineKind::Ground)
        || out
            .iter()
            .any(|o| matches!(o, Order::Build { what } if what.kind == Kind::Vehicle))
    {
        return;
    }
    // nocite: design: own AI (Raptor), sustain the two production lines
    let need_miner = economy.miners
        < if opening == Opening::CombinedArms {
            4
        } else {
            1
        };
    let role = if need_miner {
        Role::Harvester
    } else {
        Role::Army
    };
    let Some(what) = s
        .candidates(w, role)
        .iter()
        .copied()
        .filter(|&t| t.kind == Kind::Vehicle && !crate::siege::naval(w, t) && s.startable(w, t))
        .max_by_key(|&t| primary_range(w, t))
    else {
        return;
    };
    // nocite: design: own AI (Raptor), buy artillery behind an infantry screen
    let reinforce = match opening {
        Opening::Infantry => budget.saturating_sub(production::price(w, h, what)) >= RESERVE,
        Opening::CombinedArms => {
            budget > 3000
                || (long_range(w, what) && (!supported || budget > RESERVE || army.len() > 18))
        }
    };
    if need_miner || reinforce {
        out.push(Order::Build { what });
    }
}

/// Send one engineer at a time to the nearest visible neutral source
/// of income. If we have none, return the type to train. A capture is
/// a normal click, subject to the same cursor check as a person's.
fn claim_income(s: &Script, w: &World, out: &mut Vec<Order>) -> Option<TypeRef> {
    // nocite: design: own AI (Raptor), finish investing before the attack
    if w.tick > 8000 {
        return None;
    }
    let home = s.home(w)?;
    // nocite: design: own AI (Raptor), keep engineers close to the base
    let (_, site) = tech_buildings::paying_in_sight(w, s.house)
        .into_iter()
        .filter_map(|id| Some((dist2(home, w.obj(id)?.pos.cell()), id)))
        .filter(|&(d, _)| d <= 40 * 40)
        .min()?;
    if let Some(id) = s
        .own(w)
        .iter()
        .copied()
        .find(|&id| engineer::is_engineer(w, id))
    {
        if idle(w, id)
            && let Some(orders) = special::click_if(w, s.house, id, site, &[Action::Capture])
        {
            out.extend(orders);
        }
        return None;
    }
    special::Special::buildable_infantry(s, w, |u| u.engineer).filter(|&t| s.startable(w, t))
}

/// Pick the first legal, placeable building in the plan. A second
/// barracks before income only pays off when it shortens the basic
/// soldier's build cycle. Some are already at one tick per step.
fn next_building(
    s: &Script,
    w: &World,
    level: AiDifficulty,
    opening: Opening,
    economy: &Economy,
) -> Option<TypeRef> {
    let h = s.house;
    let credits = w.houses[usize::from(h.0)].credits;
    let extra = level != AiDifficulty::Easy && vanguard::multiple_factory_helps(w);
    let choose = |role| {
        s.candidates(w, role)
            .iter()
            .copied()
            .find(|&t| s.startable(w, t) && s.place_cell(w, t).is_some())
    };
    let &Economy {
        refineries,
        barracks,
        factories,
        ..
    } = economy;
    // spec: S-0403 claim 6 (production period with multiple factories)
    let slow = opening == Opening::Infantry
        && extra
        && barracks == 1
        && s.candidates(w, Role::Army)
            .iter()
            .copied()
            .find(|t| t.kind == Kind::Infantry)
            .is_some_and(|t| production::period(w, h, t) > 1);
    // nocite: design: own AI (Raptor), opening and expansion budgets
    let what = match opening {
        Opening::Infantry => [
            (s.power_short(w), Role::Power),
            (barracks == 0 && credits > 4000, BARRACKS),
            (slow && credits > 6000, BARRACKS),
            (refineries == 0, Role::Refinery),
            (barracks == 0 || (extra && barracks < 2), BARRACKS),
            (refineries < 2 && credits > 2400, Role::Refinery),
            (factories == 0 && credits > 2600, FACTORY),
            (refineries < 3 && credits > 3500, Role::Refinery),
        ]
        .into_iter()
        .filter(|&(want, _)| want)
        .find_map(|(_, role)| choose(role)),
        Opening::CombinedArms => [
            (s.power_short(w), Role::Power),
            (refineries == 0, Role::Refinery),
            (barracks == 0, BARRACKS),
            (factories == 0, FACTORY),
            (refineries < 2 && credits > 1300, Role::Refinery),
        ]
        .into_iter()
        .filter(|&(want, _)| want)
        .find_map(|(_, role)| choose(role))
        .or_else(|| radar(s, w))
        .or_else(|| {
            (extra && credits > 1600 && barracks < 2)
                .then(|| choose(BARRACKS))
                .flatten()
        })
        .or_else(|| {
            (extra && credits > 4000 && factories < 2)
                .then(|| choose(FACTORY))
                .flatten()
        }),
    }?;
    Some(if s.power_short_after(w, what) {
        s.plant_type(w).unwrap_or(what)
    } else {
        what
    })
}

/// The free pack unlocks mobile artillery at radar. Use the prerequisite
/// group so we can build whichever radar our sidebar actually offers.
fn radar(s: &Script, w: &World) -> Option<TypeRef> {
    let radars = &w.rules().econ.tech.groups[tech::Group::Radar as usize];
    if s.own(w).iter().any(|&id| {
        w.obj(id)
            .is_some_and(|o| o.kind == Kind::Building && radars.contains(&o.type_index))
    }) {
        return None;
    }
    radars
        .iter()
        .map(|&index| TypeRef {
            kind: Kind::Building,
            index,
        })
        .find(|&t| s.startable(w, t) && s.place_cell(w, t).is_some())
}

/// Fill out the column with the cheapest armed infantry. Mix in longer
/// range support for armour and buildings, replacing losses as we go.
fn soldier(s: &Script, w: &World, opening: Opening, army: &[ObjectId]) -> Option<TypeRef> {
    let candidates = s.candidates(w, Role::Army);
    let mut infantry = candidates
        .iter()
        .copied()
        .filter(|&t| t.kind == Kind::Infantry && !scripted::spent_alone(w, t) && s.startable(w, t));
    let rifle = infantry.next()?;
    let support = infantry
        .max_by_key(|&t| primary_range(w, t))
        .filter(|&t| primary_range(w, t) > primary_range(w, rifle))
        .filter(|&t| {
            let count = army
                .iter()
                .filter(|&&id| w.obj(id).is_some_and(|o| tech::type_of(o) == t))
                .count();
            // nocite: design: own AI (Raptor), more support against an armed start
            let group = if opening == Opening::CombinedArms {
                6
            } else {
                8
            };
            count < (army.len() + 1) / group
        });
    Some(support.unwrap_or(rifle))
}

fn long_range(w: &World, t: TypeRef) -> bool {
    // nocite: design: own AI (Raptor), identify mobile artillery by its reach
    primary_range(w, t) > 8 * CELL && !crate::siege::naval(w, t)
}

fn primary_range(w: &World, t: TypeRef) -> i32 {
    let rules = w.rules();
    rules
        .unit(t.kind, t.index)
        .and_then(|u| u.combat.slots[0])
        .map_or(0, |wp| rules.combat.weapon(wp).range)
}

impl Raptor {
    /// Whether this turn runs the plan in addition to placing finished buildings.
    pub(crate) fn acts(schedule: Schedule, level: AiDifficulty) -> bool {
        schedule.thinks
            && (level != AiDifficulty::Easy
                || schedule
                    .tick
                    .div_euclid(scripted::THINK_PERIOD)
                    .rem_euclid(EASY_EVERY)
                    == 0)
    }

    pub(crate) fn think_input<P: Probe>(
        &mut self,
        view: &View<'_>,
        schedule: Schedule,
        level: AiDifficulty,
        input: scripted::ThinkInput,
        p: &mut P,
    ) -> Vec<Order> {
        let w = view.world();
        let act = Self::acts(schedule, level);
        let mut out = Vec::new();
        let s = self.base.script();
        s.begin_think_input(input);
        // Raptor builds no navy, so finished buildings never walk toward ponds.
        s.skip_navy();
        s.place_done(w, act, &mut out);
        if act {
            if p.on() {
                p.mark(Phase::Part("ai:raptor:base"));
            }
            let army = s.of_role(w, Role::Army);
            self.manage_base(w, level, &army, &mut out);
            if p.on() {
                p.mark(Phase::Part("ai:raptor:army"));
            }
            self.command(w, level, &army, &mut out);
            self.base.filter_orders(w, &mut out);
        }
        self.base.script().end_think();
        // spec: S-0213 claim 2 (pending orders, including any already accepted)
        if w.rules().quirks.pending_order_limit {
            let pending = w.houses[usize::from(self.house().0)].pending.len();
            out.truncate(orders::PENDING_LIMIT.saturating_sub(pending));
        }
        out
    }
}

impl AiScript for Raptor {
    fn house(&self) -> HouseId {
        self.base.house()
    }

    fn think<P: Probe>(
        &mut self,
        view: &View<'_>,
        schedule: Schedule,
        level: AiDifficulty,
        own: Option<Arc<[ObjectId]>>,
        p: &mut P,
    ) -> Vec<Order> {
        let input = own.map_or(scripted::ThinkInput::None, scripted::ThinkInput::Own);
        self.think_input(view, schedule, level, input, p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_rules::sim::{Decimal, ProjectileType, WeaponType};
    use glasnost_sim::testkit::{self, spawn};

    #[test]
    fn easy_runs_the_plan_every_third_turn() {
        for (turn, expected) in [(0, true), (1, false), (2, false), (3, true)] {
            let schedule = Schedule::of(HouseId(0), turn * scripted::THINK_PERIOD);
            assert!(Raptor::acts(schedule, AiDifficulty::Hard));
            assert_eq!(Raptor::acts(schedule, AiDifficulty::Easy), expected);
        }
    }

    // spec: S-0307 claims 1–3 and F1, S-0308 claims 3 and 14, S-0301 claim 9
    #[test]
    fn wrapped_secondary_range_wins_only_when_engaged_in_either_order() {
        let mut rules = crate::fixture::ruleset();
        rules.globals.quirks.negative_range_fields = true;
        rules.sim.general.economy.shroud = Some(false);
        let gun = rules.sim.weapons.get_mut("Gun").unwrap();
        gun.range = Some(Decimal("2".into()));
        let secondary = WeaponType {
            range: Some(Decimal("-8388607".into())),
            projectile: Some("Sky".into()),
            ..gun.clone()
        };
        rules.sim.weapons.insert("Secondary".into(), secondary);
        rules.sim.projectiles.insert(
            "Sky".into(),
            ProjectileType {
                aa: Some(true),
                ag: Some(false),
                ..Default::default()
            },
        );
        let unit = rules.sim.vehicles.get_mut("GUNNER").unwrap();
        unit.secondary = Some("Secondary".into());
        unit.combat.air_range_bonus = Some(Decimal("-2".into()));
        let mut w = testkit::game_with(&rules, 32, 1);
        let home = CellXY::new(32, 32);
        let a = spawn(&mut w, Kind::Vehicle, "GUNNER", 0, home, 0);
        let air = spawn(&mut w, Kind::Vehicle, "GUNNER", 1, CellXY::new(40, 32), 0);
        let ground = spawn(&mut w, Kind::Vehicle, "GUNNER", 1, CellXY::new(33, 32), 0);
        let o = w.obj_mut(air).unwrap();
        o.pos.z = 300;
        o.health = 1;
        // nocite: design: Raptor engages infantry-opening contacts within nine cells.
        for (distance, expected) in [(8, air), (10, ground)] {
            w.obj_mut(air).unwrap().pos.x =
                glasnost_sim::world::Pos::centre(CellXY::new(home.x + distance, home.y), 0).x;
            let mut targets = contacts(&Script::new(HouseId(0), crate::fixture::plan()), &w);
            assert_eq!(targets.len(), 2);
            for id in [air, ground] {
                assert_eq!(crate::reach::Reach::of(&w, a).may(&w, id), id == ground);
                assert!(glasnost_sim::approach::in_range(&w, a, Target::Object(id)));
                assert!(can_attack(&w, a, id));
            }
            for _ in 0..2 {
                assert_eq!(
                    local_target(
                        &w,
                        a,
                        &targets,
                        AiDifficulty::Normal,
                        Opening::Infantry,
                        home
                    ),
                    Some(expected)
                );
                targets.reverse();
            }
        }
    }
}
