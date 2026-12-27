//! The own AI and the special attacks of S-0519 (PLAN §4.7): bomb planters
//! go for the costliest enemy they may attack that carries no bomb;
//! engineers with a disarm weapon go for an own object that carries a bomb
//! the house sees; suicide units are thrown at the nearest enemy; infantry
//! with explosive charges are sent at the nearest enemy building the cursor
//! offers sabotage on; air-strike designators call their aircraft onto the
//! costliest enemy building. A planter or disarmer passes over a target
//! another own unit of its role is already sent at.
//!
//! It reads only what a person in the house's seat sees (the enemy objects
//! on cells the house has explored, the bombs the house sees) and gives its
//! orders through `orders::issue`. It draws no random value. The counters
//! [`Uses::bombs`], [`Uses::disarms`], [`Uses::suicides`],
//! [`Uses::sabotages`] and [`Uses::strikes`] count the orders it gave.

use glasnost_sim::bomb;
use glasnost_sim::combat::veterancy::actual_cost;
use glasnost_sim::combat::weapon;
use glasnost_sim::orders::Order;
use glasnost_sim::rules::{Behaviour, Kind};
use glasnost_sim::strike;
use glasnost_sim::targeting::{self, Action};
use glasnost_sim::world::{ObjectId, Target, World};

use crate::scripted::{self, Script, dist2};
use crate::special::{Special, click_if};

/// What a unit's primary weapon does that this module cares about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Plant,
    Disarm,
    Suicide,
    Designate,
    Charge,
}

fn role(w: &World, id: ObjectId) -> Option<Role> {
    if strike::designator(w, id) {
        return Some(Role::Designate);
    }
    if w.obj(id).is_some_and(|o| o.kind == Kind::Infantry)
        && glasnost_sim::combat::veterancy::type_combat(w, id).is_some()
        && w.rules()
            .unit(Kind::Infantry, w.obj(id)?.type_index)
            .is_some_and(|u| u.raw.c4.unwrap_or(false))
    {
        return Some(Role::Charge);
    }
    let wp = weapon::slot_weapon(w, id, 0)?;
    let r = w.rules();
    if r.combat.weapon(wp).suicide {
        return Some(Role::Suicide);
    }
    let h = r.combat.warhead_of(wp)?;
    if h.ivan_bomb {
        Some(Role::Plant)
    } else if h.bomb_disarm {
        Some(Role::Disarm)
    } else {
        None
    }
}

fn attack(id: ObjectId, e: ObjectId) -> Order {
    Order::Behaviour {
        actor: id,
        behaviour: Behaviour::Attack,
        attack_move: false,
        target: Some(Target::Object(e)),
        dest: None,
    }
}

impl Special {
    /// Special attacks (S-0519): every idle unit with one of the roles
    /// above is given the order a person would give it.
    pub(crate) fn terror(
        &mut self,
        script: &Script,
        own: &[ObjectId],
        w: &World,
        out: &mut Vec<Order>,
    ) {
        let house = script.house;
        // Lazily computed only if an idle selectable unit of a matching role exists.
        let mut enemies: Option<std::sync::Arc<[(ObjectId, glasnost_map::CellXY)]>> = None;
        let mut enemy_costs: Option<Vec<(i64, bool, ObjectId, glasnost_map::CellXY)>> = None;
        // design: own AI (#26): a target another own unit of the same role is already sent at, or is picked for in this think, is left to it: a carrier is no target for a planting weapon once its bomb is planted (S-0519 claim 3), so every idle planter (and every idle disarmer) went for the same one
        let mut taken: Option<Vec<(Role, ObjectId)>> = None;
        let init_taken = |own: &[ObjectId]| -> Vec<(Role, ObjectId)> {
            own.iter()
                .filter_map(|&id| match w.obj(id)?.target {
                    Some(Target::Object(t)) if !scripted::idle(w, id) => {
                        let r = role(w, id)?;
                        matches!(r, Role::Plant | Role::Disarm).then_some((r, t))
                    }
                    _ => None,
                })
                .collect()
        };
        for &id in own {
            // Check eligibility before resolving weapons, which may follow
            // garrison occupants (spec: S-0308 claim 13).
            if !scripted::idle(w, id) || !targeting::selectable(w, id) {
                continue;
            }
            let Some(r) = role(w, id) else { continue };
            let Some(at) = w.obj(id).map(|o| o.pos.cell()) else {
                continue;
            };
            match r {
                Role::Disarm => {
                    let taken = taken.get_or_insert_with(|| init_taken(own));
                    // The object nearest to the disarmer that carries a bomb the house sees.
                    let mut best: Option<(i64, ObjectId)> = None;
                    for &c in own {
                        if taken.contains(&(Role::Disarm, c)) || !bomb::visible(w, house, c) {
                            continue;
                        }
                        let key = (w.obj(c).map_or(i64::MAX, |o| dist2(o.pos.cell(), at)), c);
                        if best.is_some_and(|b| key >= b) {
                            continue;
                        }
                        if scripted::can_attack(w, id, c)
                            && self.memory.ok(w, id, Target::Object(c))
                        {
                            best = Some(key);
                        }
                    }
                    if let Some((_, c)) = best {
                        out.push(attack(id, c));
                        taken.push((Role::Disarm, c));
                        self.offer_use(crate::special::Use::Disarm, out);
                    }
                }
                Role::Plant | Role::Designate => {
                    let building_only = r == Role::Designate;
                    let enemies = enemies.get_or_insert_with(|| script.seen_enemies(w));
                    let costs = enemy_costs.get_or_insert_with(|| {
                        let mut v: Vec<(i64, bool, ObjectId, glasnost_map::CellXY)> = enemies
                            .iter()
                            .copied()
                            .map(|(e, c)| {
                                (
                                    -i64::from(actual_cost(w, e)),
                                    w.obj(e).is_some_and(|o| o.kind == Kind::Building),
                                    e,
                                    c,
                                )
                            })
                            .collect();
                        v.sort_unstable_by_key(|&(neg_cost, _, e, _)| (neg_cost, e));
                        v
                    });
                    let taken = if building_only {
                        None
                    } else {
                        Some(taken.get_or_insert_with(|| init_taken(own)))
                    };
                    let mut best: Option<(i64, i64, ObjectId)> = None;
                    for &(neg_cost, is_building, e, c) in costs.iter() {
                        if let Some((best_cost, _, _)) = best
                            && neg_cost > best_cost
                        {
                            break;
                        }
                        if building_only && !is_building {
                            continue;
                        }
                        if let Some(ref t) = taken
                            && t.contains(&(Role::Plant, e))
                        {
                            continue;
                        }
                        let key = (neg_cost, dist2(c, at), e);
                        if best.is_some_and(|b| key >= b) {
                            continue;
                        }
                        if scripted::can_attack(w, id, e)
                            && self.memory.ok(w, id, Target::Object(e))
                        {
                            best = Some(key);
                        }
                    }
                    if let Some((_, _, e)) = best {
                        out.push(attack(id, e));
                        if building_only {
                            self.offer_use(crate::special::Use::Strike, out);
                        } else {
                            if let Some(t) = taken {
                                t.push((Role::Plant, e));
                            }
                            self.offer_use(crate::special::Use::Bomb, out);
                        }
                    }
                }
                Role::Suicide => {
                    let enemies = enemies.get_or_insert_with(|| script.seen_enemies(w));
                    let mut best: Option<(i64, ObjectId)> = None;
                    for &(e, c) in enemies.iter() {
                        let key = (dist2(c, at), e);
                        if best.is_some_and(|b| key >= b) {
                            continue;
                        }
                        if scripted::can_attack(w, id, e)
                            && self.memory.ok(w, id, Target::Object(e))
                        {
                            best = Some(key);
                        }
                    }
                    if let Some((_, e)) = best {
                        out.push(attack(id, e));
                        self.offer_use(crate::special::Use::Suicide, out);
                    }
                }
                Role::Charge => {
                    let enemies = enemies.get_or_insert_with(|| script.seen_enemies(w));
                    let mut buildings: Vec<(i64, ObjectId)> = enemies
                        .iter()
                        .filter(|&&(e, _)| {
                            w.obj(e).is_some_and(|o| o.kind == Kind::Building)
                                && self.memory.ok(w, id, Target::Object(e))
                        })
                        .map(|&(e, c)| (dist2(c, at), e))
                        .collect();
                    buildings.sort_unstable();
                    // The first building the cursor offers sabotage on.
                    for (_, b) in buildings {
                        if let Some(orders) = click_if(w, house, id, b, &[Action::Sabotage]) {
                            out.extend(orders);
                            self.offer_use(crate::special::Use::Sabotage, out);
                            break;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_map::CellXY;
    use glasnost_sim::testkit::{self, spawn};
    use glasnost_sim::world::HouseId;

    // spec: S-0519, S-0308 claim 13. A malformed save can list the
    // building itself as its occupant. Looking up its weapon would recurse.
    #[test]
    fn busy_garrison_skips_weapon_lookup() {
        let mut rules = crate::fixture_m7a::base_ruleset();
        let tower = rules.sim.buildings.get_mut("TOWER").unwrap();
        tower.can_be_occupied = Some(true);
        tower.can_occupy_fire = Some(true);
        let mut w = testkit::game_with(&rules, 32, 1);
        let id = spawn(&mut w, Kind::Building, "TOWER", 0, CellXY::new(32, 32), 0);
        let building = w.obj_mut(id).unwrap();
        building.structure.occupants.push(id);
        building.beh.current = Some(Behaviour::Attack);
        building.target = None;
        assert!(glasnost_sim::structures::garrison::fires(&w, id));
        assert!(!scripted::idle(&w, id));

        let script = Script::new(HouseId(0), crate::fixture::plan());
        let mut orders = Vec::new();
        Special::default().terror(&script, &[id], &w, &mut orders);
        assert!(orders.is_empty());
    }
}
