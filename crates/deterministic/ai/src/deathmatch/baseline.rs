//! The first Deathmatch plan, kept as it shipped. All memory needed for the plan is public
//! (clock, last-call intelligence) or the house's own base and queues.
//! As in skirmish, even placement and the opening deploy go through orders.

use glasnost_map::CellXY;
use glasnost_sim::deathmatch::{self as dm, Boost};
use glasnost_sim::econ::{TypeRef, deploy, placement, power, production};
use glasnost_sim::orders::Order;
use glasnost_sim::rules::{Behaviour, FactoryKind, Kind};
use glasnost_sim::world::{HouseId, ObjectId, Target, World};

use crate::scripted::{self, Plan, Role, Script, ThinkInput, dist2, idle};

pub(crate) fn think_input(w: &World, h: HouseId, seed: u32, input: ThinkInput) -> Vec<Order> {
    if !scripted::thinks_at(h, w.tick) {
        return Vec::new();
    }
    let script = Script::new(h, Plan::default());
    script.begin_standalone_think(input);
    let out = think_body(w, h, seed, &script);
    script.end_think();
    out
}

fn think_body(w: &World, h: HouseId, seed: u32, script: &Script) -> Vec<Order> {
    if !dm::preparing(w) {
        return hunt(w, script);
    }
    let Some(seat) = dm::commander(w, h) else {
        return Vec::new();
    };
    let own = script.own(w);
    let mut out = Vec::new();
    if let Some(&builder) = own.iter().find(|&&id| {
        w.obj(id)
            .is_some_and(|o| scripted::deploys_into_yard(w, o.kind, o.type_index))
    }) {
        return deploy_order(w, h, builder).into_iter().collect();
    }
    let me = &w.houses[usize::from(h.0)];
    let available = |t: TypeRef| script.startable(w, t) && production::price(w, h, t) > 0;
    let lines = || w.econ.lines.lines.iter().filter(|l| l.house == h);
    let mut cash = me.credits
        - lines()
            .filter_map(|l| l.item.as_ref())
            .map(|i| i.owed)
            .sum::<i32>();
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
    let inf = Role::Factory(FactoryKind::Infantry);
    let veh = Role::Factory(FactoryKind::Vehicle);
    // nocite: own Deathmatch plans, barracks first, vehicles first, or mixed
    let plan = seed.wrapping_add(u32::from(h.0)) % 3;
    let factories = if plan == 1 { [veh, inf] } else { [inf, veh] };
    if let Some(item) = lines()
        .filter_map(|l| l.item.as_ref())
        .find(|i| i.t.kind == Kind::Building)
    {
        if item.done() {
            if let Some(c) = script.place_cell(w, item.t) {
                out.push(Order::Place {
                    what: item.t,
                    cell: Some(c),
                });
            } else {
                out.push(Order::CancelAll { what: item.t });
            }
        }
    } else {
        for role in [Role::Power, factories[0], factories[1]] {
            if has(role) && (role != Role::Power || !power::low_power(w, h)) {
                continue;
            }
            if let Some(t) = me
                .econ
                .tech
                .taken_up
                .iter()
                .copied()
                .filter(|&t| {
                    t.kind == Kind::Building
                        && scripted::role_of(w, t) == Some(role)
                        && available(t)
                        && production::price(w, h, t) <= cash
                        && script.place_cell(w, t).is_some()
                })
                .min_by_key(|&t| production::price(w, h, t))
            {
                cash -= production::price(w, h, t);
                out.push(Order::Build { what: t });
                break;
            }
        }
    }

    // A line is only useful if an affordable unit can get out in time.
    let can_train = |t: TypeRef, cash: i32, boost: Option<Boost>| {
        let steps = 1 + i32::from(boost.is_some_and(|b| b.kind() == t.kind));
        available(t)
            && production::price(w, h, t) <= cash
            && !scripted::spent_alone(w, t)
            && dm::in_roster(w, t)
            && w.tick
                + production::period(w, h, t) * (production::STEPS / steps)
                + scripted::THINK_PERIOD
                < dm::BELL
    };
    let mut boost = seat.boost;
    if w.tick >= dm::LAST_CALL && boost.is_none() {
        let mut infantry = 0;
        let mut vehicles = 0;
        for (i, _) in w
            .houses
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != usize::from(h.0))
        {
            if let Some(s) = dm::commander(w, HouseId(i as u8)) {
                infantry += s.snapshot.infantry;
                vehicles += s.snapshot.vehicles;
            }
        }
        let options = if infantry >= vehicles {
            [Boost::Vehicles, Boost::Infantry]
        } else {
            [Boost::Infantry, Boost::Vehicles]
        };
        boost = options.into_iter().find(|&pick| {
            lines()
                .filter_map(|l| l.item.as_ref())
                .any(|i| i.t.kind == pick.kind() && i.running() && !i.waiting)
                || me
                    .econ
                    .tech
                    .taken_up
                    .iter()
                    .any(|&t| t.kind == pick.kind() && can_train(t, cash, Some(pick)))
        });
        if let Some(pick) = boost {
            out.push(Order::Overdrive(pick));
        }
    }
    // nocite: keep one fifth back for last call rather than locking up every credit
    if w.tick < dm::LAST_CALL {
        cash -= dm::BUDGET / 5;
    }
    let prefer = boost.unwrap_or(if plan == 1 {
        Boost::Vehicles
    } else {
        Boost::Infantry
    });
    let kinds = if prefer == Boost::Vehicles {
        [Kind::Vehicle, Kind::Infantry]
    } else {
        [Kind::Infantry, Kind::Vehicle]
    };
    for kind in kinds {
        if lines().any(|l| l.item.as_ref().is_some_and(|i| i.t.kind == kind)) {
            continue;
        }
        let n = own
            .iter()
            .filter_map(|&id| w.obj(id))
            .filter(|o| o.kind == kind && o.on_map)
            .count();
        let candidates: Vec<_> = me
            .econ
            .tech
            .taken_up
            .iter()
            .copied()
            .filter(|&t| t.kind == kind && can_train(t, cash, boost))
            .collect();
        if candidates.is_empty() {
            continue;
        }
        // nocite: the two specialist plans spend more of their early cash on one line
        if w.tick < dm::LAST_CALL && plan != 2 && kind != prefer.kind() && n >= 3 {
            continue;
        }
        let t = candidates[(n + plan as usize) % candidates.len()];
        cash -= production::price(w, h, t);
        out.push(Order::Build { what: t });
    }
    out
}

pub(super) fn deploy_order(w: &World, h: HouseId, actor: ObjectId) -> Option<Order> {
    let o = w.obj(actor)?;
    if !idle(w, actor) {
        return None;
    }
    let yard = deploy::deploys_into(w, o.kind, o.type_index)?;
    let size = placement::place_type(w, yard).size;
    let here = o.pos.cell();
    let fits = |c| deploy::fits(w, actor, yard, deploy::anchor(c, size));
    let goes = crate::brain::reach_test(w, actor);
    let site = |c| w.cells.usable(c) && goes(c) && fits(c);
    // As in the standard brain, idle includes the last cells of a move.
    // Let the builder arrive without restarting that path or its turn.
    if matches!(o.dest, Some(Target::Cell(c)) if site(c)) {
        return None;
    }
    if fits(here) {
        return Some(Order::Deploy { actor });
    }
    // nocite: search the original Deathmatch staging square for a clear foundation
    let home = dm::commander(w, h)?.home?;
    let at = (-dm::RADIUS..=dm::RADIUS)
        .flat_map(|x| (-dm::RADIUS..=dm::RADIUS).map(move |y| CellXY::new(home.x + x, home.y + y)))
        .filter(|&c| site(c))
        .min_by_key(|&c| dist2(c, here))?;
    Some(Order::Behaviour {
        actor,
        behaviour: Behaviour::Move,
        attack_move: false,
        target: None,
        dest: Some(Target::Cell(at)),
    })
}

pub(super) fn hunt(w: &World, script: &Script) -> Vec<Order> {
    let targets = script.seen_enemies_where(w, |o| dm::fighter(w, o));
    let mut out = Vec::new();
    let mut near = std::collections::BTreeMap::new();
    for &actor in script.own(w).iter() {
        let Some(o) = w.obj(actor) else { continue };
        if !dm::fighter(w, o) || !idle(w, actor) {
            continue;
        }
        let at = o.pos.cell();
        let region = script.reach_region(w, actor);
        // `targets` is in `ObjectId` order, so pruning with `d >= best_d`
        // preserves `min_by_key`'s exact first-in-order tie-breaking.
        let mut best: Option<(i64, CellXY)> = None;
        for &(id, p) in &targets {
            let d = dist2(at, p);
            if best.is_some_and(|(bd, _)| d >= bd) {
                continue;
            }
            if scripted::can_attack(w, actor, id) && script.reaches(w, actor, region, id, p) {
                best = Some((d, p));
            }
        }
        if let Some((_, c)) = best {
            let c = script.reachable(w, actor, c, near.entry(c).or_default());
            out.push(Order::Behaviour {
                actor,
                behaviour: Behaviour::Move,
                attack_move: true,
                target: None,
                dest: Some(Target::Cell(c)),
            });
        }
    }
    out
}
