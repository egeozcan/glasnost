//! The tunable Deathmatch plan (design: own AI). It builds as the baseline
//! does (power, barracks, then the vehicle factory) and cycles through the
//! types each line can train, so the army stays mixed. Its knobs set how
//! much is held for last call, whether the vehicle line is paid first,
//! whether the army gathers at home before the bell, and how it fights
//! after the bell. Every input is public (the clock, what the house sees)
//! or the house's own.
//!
//! The default knobs ([`Knobs::DEFAULT`]) were chosen with our Deathmatch
//! tournament (`glasnost-headless dm-tournament`) against the baseline in
//! free-for-alls of eight, six and four and in duels.

use std::collections::BTreeMap;

use glasnost_map::CellXY;
use glasnost_sim::deathmatch::{self as dm, Boost};
use glasnost_sim::econ::{TypeRef, power, production};
use glasnost_sim::orders::Order;
use glasnost_sim::rules::{Behaviour, FactoryKind, Kind};
use glasnost_sim::world::{HouseId, Object, ObjectId, Target, World};

use crate::scripted::{self, Plan, Role, Script, ThinkInput, dist2, idle};

/// How the army fights once the truce ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tactic {
    /// Every idle unit goes for the seen enemy nearest itself (the
    /// baseline's hunt).
    Hunt,
    /// Every idle unit goes for the seen enemy nearest the army's centre.
    Together,
    /// Hold the ground round home and strike only what comes onto it,
    /// until the house is clearly the strongest, a set time has passed or
    /// overtime starts; then as [`Tactic::Together`]. In a free-for-all
    /// the rivals wear each other down first.
    Patient(Patience),
}

/// When a patient army leaves home.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Patience {
    /// Strike when the army's seen worth reaches this many tenths of the
    /// strongest rival's.
    pub ratio: i64,
    /// Strike anyway this many seconds after the bell (0: not before
    /// overtime).
    pub hold: i32,
    /// The radius of the ground held round home, in cells.
    pub radius: i64,
}

/// The plan's knobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Knobs {
    /// Credits held back until last call, in thousandths of the purse.
    pub reserve: i32,
    /// Pay the vehicle line first: the barracks trains only with the
    /// credits the vehicle line cannot use before the bell, and last call
    /// overdrives vehicles.
    pub vehicles_first: bool,
    /// Gather the army at home before the bell.
    pub gather: bool,
    /// After-bell fighting.
    pub tactic: Tactic,
}

impl Knobs {
    /// The tuned plan.
    // nocite: design: own AI (tournament-tuned: a fifth held for last call as docs/game/deathmatch.md asks, and the patient defence)
    pub const DEFAULT: Knobs = Knobs {
        reserve: 200,
        vehicles_first: false,
        gather: false,
        tactic: Tactic::Patient(Patience {
            ratio: 20,
            hold: 180,
            radius: 2,
        }),
    };
}

pub(super) fn think_input(
    w: &World,
    h: HouseId,
    seed: u32,
    k: &Knobs,
    input: ThinkInput,
) -> Vec<Order> {
    if !scripted::thinks_at(h, w.tick) {
        return Vec::new();
    }
    let script = Script::new(h, Plan::default());
    script.begin_standalone_think(input);
    let out = think_body(w, h, seed, k, &script);
    script.end_think();
    out
}

fn think_body(w: &World, h: HouseId, seed: u32, k: &Knobs, script: &Script) -> Vec<Order> {
    if !dm::preparing(w) {
        return match k.tactic {
            Tactic::Hunt => super::baseline::hunt(w, script),
            Tactic::Together => together(w, script, None),
            Tactic::Patient(p) => patient(w, h, script, p),
        };
    }
    let Some(seat) = dm::commander(w, h) else {
        return Vec::new();
    };
    let own = script.own(w);
    if let Some(&builder) = own.iter().find(|&&id| {
        w.obj(id)
            .is_some_and(|o| scripted::deploys_into_yard(w, o.kind, o.type_index))
    }) {
        return super::baseline::deploy_order(w, h, builder)
            .into_iter()
            .collect();
    }
    let mut out = Vec::new();
    let me = &w.houses[usize::from(h.0)];
    let lines = || w.econ.lines.lines.iter().filter(|l| l.house == h);
    let mut cash = me.credits
        - lines()
            .filter_map(|l| l.item.as_ref())
            .map(|i| i.owed)
            .sum::<i32>();
    build(w, h, script, &own, &mut cash, &mut out);

    // A line is only useful if an affordable unit can get out in time.
    let can_train = |t: TypeRef, cash: i32, boost: Option<Boost>| {
        let steps = 1 + i32::from(boost.is_some_and(|b| b.kind() == t.kind));
        script.startable(w, t)
            && (1..=cash).contains(&production::price(w, h, t))
            && !scripted::spent_alone(w, t)
            && dm::in_roster(w, t)
            && w.tick
                + production::period(w, h, t) * (production::STEPS / steps)
                + scripted::THINK_PERIOD
                < dm::BELL
    };
    let candidates = |kind: Kind, cash: i32, boost: Option<Boost>| -> Vec<TypeRef> {
        me.econ
            .tech
            .taken_up
            .iter()
            .copied()
            .filter(|&t| t.kind == kind && can_train(t, cash, boost))
            .collect()
    };
    // Cycle through the line's types, so the army stays mixed.
    let next = |kind: Kind, cash: i32, boost: Option<Boost>| {
        let c = candidates(kind, cash, boost);
        let n = own
            .iter()
            .filter_map(|&id| w.obj(id))
            .filter(|o| o.kind == kind && o.on_map)
            .count();
        (!c.is_empty()).then(|| c[(n + seed as usize) % c.len()])
    };
    let queued = |kind: Kind| lines().any(|l| l.item.as_ref().is_some_and(|i| i.t.kind == kind));
    let order = if k.vehicles_first {
        [Boost::Vehicles, Boost::Infantry]
    } else {
        [Boost::Infantry, Boost::Vehicles]
    };
    let mut boost = seat.boost;
    if w.tick >= dm::LAST_CALL && boost.is_none() {
        boost = order.into_iter().find(|&b| {
            lines()
                .filter_map(|l| l.item.as_ref())
                .any(|i| i.t.kind == b.kind() && i.running() && !i.waiting)
                || !candidates(b.kind(), cash, Some(b)).is_empty()
        });
        if let Some(pick) = boost {
            out.push(Order::Overdrive(pick));
        }
    }
    if w.tick < dm::LAST_CALL {
        cash -= dm::BUDGET * k.reserve / 1000; // nocite: per mille
    }
    // What the vehicle line can still turn into units before the bell,
    // beyond the unit it has under way.
    let vehicle_need = || -> i32 {
        let Some(t) = next(Kind::Vehicle, i32::MAX, boost) else {
            return 0;
        };
        let steps = 1 + i32::from(boost == Some(Boost::Vehicles));
        let each = (production::period(w, h, t) * production::STEPS / steps).max(1);
        let left = (dm::BELL - w.tick - scripted::THINK_PERIOD).max(0);
        (left / each - i32::from(queued(Kind::Vehicle))).max(0) * production::price(w, h, t)
    };
    for kind in order.map(Boost::kind) {
        if queued(kind) {
            continue;
        }
        let Some(t) = next(kind, cash, boost) else {
            continue;
        };
        if k.vehicles_first
            && kind == Kind::Infantry
            && cash - production::price(w, h, t) < vehicle_need()
        {
            continue;
        }
        cash -= production::price(w, h, t);
        out.push(Order::Build { what: t });
    }
    if k.gather {
        out.extend(gather(w, h, script));
    }
    out
}

/// The building line: power (again whenever power runs low), barracks,
/// then the vehicle factory; a role not offered yet waits on another's
/// prerequisite. A finished building is placed, or cancelled when it has
/// nowhere to go.
fn build(
    w: &World,
    h: HouseId,
    script: &Script,
    own: &[ObjectId],
    cash: &mut i32,
    out: &mut Vec<Order>,
) {
    if let Some(item) = w
        .econ
        .lines
        .lines
        .iter()
        .filter(|l| l.house == h)
        .filter_map(|l| l.item.as_ref())
        .find(|i| i.t.kind == Kind::Building)
    {
        if item.done() {
            out.push(match script.place_cell(w, item.t) {
                Some(c) => Order::Place {
                    what: item.t,
                    cell: Some(c),
                },
                None => Order::CancelAll { what: item.t },
            });
        }
        return;
    }
    let has = |role| {
        own.iter().filter_map(|&id| w.obj(id)).any(|o| {
            o.on_map
                && o.kind == Kind::Building
                && scripted::role_of(
                    w,
                    TypeRef {
                        kind: o.kind,
                        index: o.type_index,
                    },
                ) == Some(role)
        })
    };
    let roles = [
        Role::Power,
        Role::Factory(FactoryKind::Infantry),
        Role::Factory(FactoryKind::Vehicle),
    ];
    for role in roles {
        if has(role) && (role != Role::Power || !power::low_power(w, h)) {
            continue;
        }
        let offered: Vec<TypeRef> = w.houses[usize::from(h.0)]
            .econ
            .tech
            .taken_up
            .iter()
            .copied()
            .filter(|&t| {
                t.kind == Kind::Building
                    && scripted::role_of(w, t) == Some(role)
                    && script.startable(w, t)
                    && production::price(w, h, t) > 0
                    && script.place_cell(w, t).is_some()
            })
            .collect();
        if offered.is_empty() {
            continue;
        }
        if let Some(t) = offered
            .into_iter()
            .filter(|&t| production::price(w, h, t) <= *cash)
            .min_by_key(|&t| production::price(w, h, t))
        {
            *cash -= production::price(w, h, t);
            out.push(Order::Build { what: t });
        }
        return;
    }
}

/// The house's fighters.
fn army(w: &World, script: &Script) -> Vec<ObjectId> {
    script
        .own(w)
        .iter()
        .copied()
        .filter(|&id| w.obj(id).is_some_and(|o| dm::fighter(w, o)))
        .collect()
}

fn centre(w: &World, ids: &[ObjectId]) -> Option<CellXY> {
    if ids.is_empty() {
        return None;
    }
    let (mut x, mut y) = (0i64, 0i64);
    for &id in ids {
        let c = w.obj(id).map(|o| o.pos.cell())?;
        x += i64::from(c.x);
        y += i64::from(c.y);
    }
    let n = ids.len() as i64;
    Some(CellXY::new((x / n) as i32, (y / n) as i32))
}

/// Before the bell, idle fighters walk to the cells round home so the
/// army starts together.
fn gather(w: &World, h: HouseId, script: &Script) -> Vec<Order> {
    let Some(home) = dm::commander(w, h).and_then(|c| c.home) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for id in army(w, script) {
        let Some(o) = w.obj(id) else { continue };
        // nocite: design: own AI (within four cells of home counts as gathered)
        if !idle(w, id) || dist2(o.pos.cell(), home) <= 16 {
            continue;
        }
        let goes = crate::brain::reach_test(w, id);
        // nocite: design: own AI (the square of cells round home the army stands on)
        let spot = (-3..=3)
            .flat_map(|x| (-3..=3).map(move |y| CellXY::new(home.x + x, home.y + y)))
            .filter(|&c| w.cells.usable(c) && goes(c) && dm::staging_cell(w, h, c))
            .min_by_key(|&c| (dist2(c, o.pos.cell()), c.x, c.y));
        if let Some(c) = spot {
            out.push(Order::Behaviour {
                actor: id,
                behaviour: Behaviour::Move,
                attack_move: false,
                target: None,
                dest: Some(Target::Cell(c)),
            });
        }
    }
    out
}

/// A moving fighter turns on an enemy at under half the way to its goal
/// (distances squared: a quarter).
// nocite: design: own AI (tournament-tuned)
const TURN_FOR: i64 = 4;
/// A holding fighter with nothing to strike goes back once beyond half the
/// held radius (squared: a quarter) ...
// nocite: design: own AI (tournament-tuned)
const BACK_BEYOND: i64 = 4;
/// ... and never for the last four cells (squared).
// nocite: design: own AI (tournament-tuned)
const BACK_LEAST: i64 = 16;

/// Every idle fighter attack-moves on the seen enemy fighter nearest the
/// army's centre. With `held` (a centre and a radius), only on one inside
/// that ground, and a fighter with none to strike that has strayed beyond
/// half of it goes back.
fn together(w: &World, script: &Script, held: Option<(CellXY, i64)>) -> Vec<Order> {
    let ours = army(w, script);
    if ours.is_empty() {
        return Vec::new();
    }
    let targets = script.seen_enemies_where(w, |o| dm::fighter(w, o));
    together_with(w, script, ours, targets, held)
}

fn together_with(
    w: &World,
    script: &Script,
    ours: Vec<ObjectId>,
    targets: Vec<(ObjectId, CellXY)>,
    held: Option<(CellXY, i64)>,
) -> Vec<Order> {
    let Some(mid) = centre(w, &ours) else {
        return Vec::new();
    };
    let from = held.map_or(mid, |(c, _)| c);
    // A busy army may never evaluate the caller-supplied radius. Keep
    // that calculation lazy, and retain the original order for turns.
    let in_zone = std::cell::LazyCell::new(|| match held {
        Some((at, r)) => targets
            .into_iter()
            .filter(|&(_, c)| dist2(at, c) <= r * r)
            .collect(),
        None => targets,
    });
    let mut idle_targets = None;
    let mut out = Vec::new();
    let mut near = BTreeMap::new();
    let go = |actor, c| Order::Behaviour {
        actor,
        behaviour: Behaviour::Move,
        attack_move: true,
        target: None,
        dest: Some(Target::Cell(c)),
    };
    for actor in ours {
        let Some(o) = w.obj(actor) else { continue };
        let here = o.pos.cell();
        let region = script.reach_region(w, actor);
        if !idle(w, actor) {
            // An attack-move on a cell far past a closer enemy turns on it,
            // so two armies do not walk past each other.
            if let Some(Target::Cell(dest)) = o.dest
                && o.target.is_none()
                && o.beh.current == Some(Behaviour::Move)
            {
                // Use the same subtraction direction as idle(), including
                // when a saved displacement is exactly i32::MIN.
                let limit = dist2(dest, here);
                let mut best: Option<((i64, i32, i32), CellXY)> = None;
                for &(id, p) in in_zone.iter() {
                    let d = dist2(here, p);
                    if d * TURN_FOR >= limit {
                        continue;
                    }
                    let key = (d, p.x, p.y);
                    // `in_zone` is in `ObjectId` order, so strict `<` preserves
                    // `min_by_key`'s first-in-order tie-breaking.
                    if best.is_some_and(|(bk, _)| key >= bk) {
                        continue;
                    }
                    if scripted::can_attack(w, actor, id) && script.reaches(w, actor, region, id, p)
                    {
                        best = Some((key, p));
                    }
                }
                if let Some((_, c)) = best {
                    let c = script.reachable(w, actor, c, near.entry(c).or_default());
                    out.push(go(actor, c));
                }
            }
            continue;
        }
        // Preserve the original order for moving units. Only idle units
        // need the centre-distance ordering, with object ID breaking ties.
        let sorted = idle_targets.get_or_insert_with(|| {
            let mut targets = (*in_zone).clone();
            targets.sort_unstable_by_key(|&(id, p)| (dist2(from, p), p.x, p.y, id));
            targets
        });
        if let Some(&(_, c)) = sorted.iter().find(|&&(id, c)| {
            scripted::can_attack(w, actor, id) && script.reaches(w, actor, region, id, c)
        }) {
            let c = script.reachable(w, actor, c, near.entry(c).or_default());
            out.push(go(actor, c));
        } else if let Some((home, r)) = held
            && dist2(here, home) > (r * r / BACK_BEYOND).max(BACK_LEAST)
        {
            let c = script.reachable(w, actor, home, near.entry(home).or_default());
            out.push(go(actor, c));
        }
    }
    out
}

/// The seen worth of a fighter: its type's cost scaled by its health.
fn worth(w: &World, o: &Object) -> i64 {
    let max = w
        .rules()
        .unit(o.kind, o.type_index)
        .map_or(1, |u| u.strength.max(1));
    i64::from(production::cost_field(
        w,
        TypeRef {
            kind: o.kind,
            index: o.type_index,
        },
    )) * i64::from(o.health)
        / i64::from(max)
}

fn patient(w: &World, h: HouseId, script: &Script, p: Patience) -> Vec<Order> {
    let ours = army(w, script);
    if ours.is_empty() {
        return Vec::new();
    }
    let mine: i64 = ours
        .iter()
        .filter_map(|&id| w.obj(id))
        .map(|o| worth(w, o))
        .sum();
    let targets = script.seen_enemies_where(w, |o| dm::fighter(w, o));
    let mut rivals: BTreeMap<u8, i64> = BTreeMap::new();
    for &(id, _) in &targets {
        if let Some(o) = w.obj(id)
            && let Some(owner) = o.owner
        {
            *rivals.entry(owner.0).or_default() += worth(w, o);
        }
    }
    let strongest = rivals.values().copied().max().unwrap_or(0);
    let late = p.hold > 0 && w.tick >= dm::BELL + p.hold * dm::SECOND;
    if mine * 10 >= strongest * p.ratio // nocite: the ratio is in tenths
        || late || w.tick >= dm::OVERTIME
    {
        return together_with(w, script, ours, targets, None);
    }
    let held = dm::commander(w, h)
        .and_then(|c| c.home)
        .map(|home| (home, p.radius));
    together_with(w, script, ours, targets, held)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_sim::testkit::{game_with, spawn};

    #[test]
    fn busy_army_skips_unused_radius_and_empty_turn_search() {
        let mut w = game_with(&crate::fixture::ruleset(), 32, 1);
        let at = CellXY::new(30, 32);
        let actor = spawn(&mut w, Kind::Infantry, "WALKER", 0, at, 0);
        let enemy = spawn(&mut w, Kind::Infantry, "WALKER", 1, at, 0);
        let script = Script::new(HouseId(0), crate::fixture::plan());
        let o = w.obj_mut(actor).unwrap();
        o.beh.current = Some(Behaviour::Attack);
        o.target = Some(Target::Object(enemy));
        assert!(
            together_with(
                &w,
                &script,
                vec![actor],
                vec![(enemy, at)],
                Some((at, i64::MAX))
            )
            .is_empty()
        );
        let o = w.obj_mut(actor).unwrap();
        o.beh.current = Some(Behaviour::Move);
        o.target = None;
        o.dest = Some(Target::Cell(CellXY::new(i32::MIN + at.x, at.y)));
        assert!(together_with(&w, &script, vec![actor], vec![], None).is_empty());
    }
}
