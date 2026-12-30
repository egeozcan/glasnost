//! Optional house upgrades for a standard skirmish. The rules layer sets
//! the rewards, eligible vehicles and offers. Only the simulation can award
//! XP or spend it. Unit veterancy and the result screen keep their own rules.

use std::collections::{BTreeMap, BTreeSet};

pub use glasnost_rules::sim::{UpgradeEffect as Effect, UpgradeOffer, Upgrades};
use serde::{Deserialize, Serialize};

use crate::deathmatch::Mode;
use crate::econ::{TypeRef, victory};
use crate::orders::{self, Order};
use crate::rules::Kind;
use crate::world::{HouseId, HouseRole, ObjectId, World};

// nocite: design: store sub-step movement in hundredths.
const SCALE: u8 = 100;

#[derive(Clone, Debug)]
pub(crate) struct Catalog {
    pub rules: Upgrades,
    pub tanks: BTreeSet<u32>,
}

/// One player's experience and match-long purchases.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    /// Unspent experience.
    pub xp: u32,
    owned: BTreeSet<Effect>,
}

impl Account {
    /// Whether this upgrade has already been bought.
    pub fn owns(&self, effect: Effect) -> bool {
        self.owned.contains(&effect)
    }
}

/// State carried by skirmish saves with these rules enabled.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Progress {
    accounts: Vec<Account>,
    // The first destruction counts even when nobody gets credit. A sinking
    // ship can remain present for many ticks and suffer another killing hit.
    destroyed: BTreeSet<ObjectId>,
    // Unused hundredths of a movement unit, never whole unused steps.
    carry: BTreeMap<ObjectId, u8>,
}

fn enabled(w: &World) -> bool {
    w.rules().upgrades.is_some() && w.econ.end.active && w.econ.settings.mode == Mode::Standard
}

pub(crate) fn start(w: &mut World) {
    w.upgrades = enabled(w).then(|| {
        Box::new(Progress {
            accounts: vec![Account::default(); w.houses.len()],
            ..Progress::default()
        })
    });
}

/// Rules and purchase priority of an active upgrade game.
pub fn rules(w: &World) -> Option<&Upgrades> {
    w.upgrades.as_ref()?;
    Some(&w.rules().upgrades.as_ref()?.rules)
}

/// The balance and purchases of a house in this match.
pub fn account(w: &World, h: HouseId) -> Option<&Account> {
    w.upgrades.as_ref()?.accounts.get(usize::from(h.0))
}

fn player(w: &World, h: HouseId) -> bool {
    w.houses
        .get(usize::from(h.0))
        .is_some_and(|p| p.role == HouseRole::Player && !p.removed && !p.econ.setup.observer)
}

/// Whether this house still plays and can use the upgrade panel.
pub fn active_for(w: &World, h: HouseId) -> bool {
    w.upgrades.is_some()
        && player(w, h)
        && victory::contender(w, h)
        && !w.houses[usize::from(h.0)].econ.result.doomed
        && !victory::ended(w)
        && !w.econ.end.finished
}

pub(crate) fn destroyed(w: &mut World, victim: ObjectId, scorer: Option<HouseId>) {
    if w.upgrades.is_none() {
        return;
    }
    let Some(o) = w.obj(victim).filter(|o| o.kind.is_mobile()) else {
        return;
    };
    let owner = o.owner;
    if !w.upgrades.as_mut().unwrap().destroyed.insert(victim) {
        return;
    }
    let (Some(h), Some(enemy)) = (scorer, owner) else {
        return;
    };
    // spec: S-0414 claim 22 (the scoring house's view of alliances).
    if h == enemy || !player(w, h) || !player(w, enemy) || w.allied(Some(h), owner) {
        return;
    }
    let xp = w.rules().upgrades.as_ref().unwrap().rules.xp_per_kill;
    let a = &mut w.upgrades.as_mut().unwrap().accounts[usize::from(h.0)];
    a.xp = a.xp.saturating_add(u32::from(xp));
}

pub(crate) fn end_tick(w: &mut World) {
    if let Some(p) = &mut w.upgrades {
        // A lift can briefly reinsert a victim to repeat the death credit.
        // Prune after the whole tick, never during the removal itself.
        p.destroyed.retain(|id| w.objects.contains_key(id));
    }
}

pub(crate) fn forget_carry(w: &mut World, id: ObjectId) {
    if let Some(p) = &mut w.upgrades {
        p.carry.remove(&id);
    }
}

fn offer(w: &World, effect: Effect) -> Option<&UpgradeOffer> {
    rules(w)?.offers.iter().find(|o| o.effect == effect)
}

fn purchase_cost(w: &World, h: HouseId, effect: Effect) -> Option<u32> {
    let a = account(w, h)?;
    let cost = u32::from(offer(w, effect)?.cost);
    (active_for(w, h) && !a.owns(effect) && a.xp >= cost).then_some(cost)
}

/// The same admission test for the panel, AI, replay and network orders.
pub fn can_buy(w: &World, h: HouseId, effect: Effect) -> bool {
    if orders::blocked(w) || purchase_cost(w, h, effect).is_none() {
        return false;
    }
    let pending = &w.houses[usize::from(h.0)].pending;
    (!w.rules().quirks.pending_order_limit || pending.len() < orders::PENDING_LIMIT)
        && !pending.iter().any(|o| matches!(o, Order::BuyUpgrade(_)))
}

pub(crate) fn buy(w: &mut World, h: HouseId, effect: Effect) {
    // At application the pending list has been drained. Check the house
    // and its funds again, including surrender earlier in the same list.
    if let Some(cost) = purchase_cost(w, h, effect) {
        let a = &mut w.upgrades.as_mut().unwrap().accounts[usize::from(h.0)];
        a.xp -= cost;
        a.owned.insert(effect);
    }
}

fn tank(w: &World, t: TypeRef) -> bool {
    t.kind == Kind::Vehicle
        && w.rules()
            .upgrades
            .as_ref()
            .is_some_and(|u| u.tanks.contains(&t.index))
}

pub(crate) fn discount(w: &World, h: HouseId, t: TypeRef) -> Option<u8> {
    let a = account(w, h)?;
    let effect = if t.kind == Kind::Infantry {
        Effect::InfantryDiscount
    } else if tank(w, t) {
        Effect::TankDiscount
    } else {
        return None;
    };
    if !a.owns(effect) {
        return None;
    }
    Some(offer(w, effect)?.percent)
}

fn speed_percent(w: &World, id: ObjectId) -> Option<u8> {
    w.upgrades.as_ref()?;
    let o = w.obj(id)?;
    if !tank(w, crate::econ::tech::type_of(o)) || !account(w, o.owner?)?.owns(Effect::TankSpeed) {
        return None;
    }
    Some(offer(w, Effect::TankSpeed)?.percent)
}

/// A preview is side-effect free. Hover can reconsider its heading or
/// refuse travel after comparing the proposed distance with its goal.
#[derive(Clone, Copy)]
pub(crate) struct Step {
    pub distance: i32,
    carry: Option<u8>,
}

impl Step {
    pub fn commit(self, w: &mut World, id: ObjectId) -> i32 {
        if let Some(carry) = self.carry
            && let Some(p) = &mut w.upgrades
        {
            if carry == 0 {
                p.carry.remove(&id);
            } else {
                p.carry.insert(id, carry);
            }
        }
        self.distance
    }
}

pub(crate) fn step(w: &World, id: ObjectId, distance: i32) -> Step {
    if distance > 0
        && let Some(percent) = speed_percent(w, id)
    {
        let held = w
            .upgrades
            .as_ref()
            .unwrap()
            .carry
            .get(&id)
            .copied()
            .unwrap_or_default();
        // nocite: design: accumulate hundredths so small integer steps benefit too.
        let bonus = i64::from(distance) * i64::from(percent) + i64::from(held);
        return Step {
            distance: distance.saturating_add((bonus / i64::from(SCALE)) as i32),
            carry: Some((bonus % i64::from(SCALE)) as u8),
        };
    }
    Step {
        distance,
        carry: None,
    }
}

/// Validate the optional state against the resolved rules and its world.
pub(crate) fn validate(w: &World) -> Result<(), String> {
    if enabled(w) != w.upgrades.is_some() {
        return Err("upgrade state does not match the game mode and rules".into());
    }
    if let Some(p) = &w.upgrades {
        if p.accounts.len() != w.houses.len()
            || p.accounts
                .iter()
                .flat_map(|a| &a.owned)
                .any(|&e| offer(w, e).is_none())
        {
            return Err("invalid upgrade accounts".into());
        }
        // A snapshot taken between combat and the next tick can still
        // refer to the mobile unit that left this tick.
        if p.destroyed.iter().any(|&id| {
            !w.obj(id)
                .or_else(|| crate::leftover::object(w, id))
                .is_some_and(|o| o.kind.is_mobile())
        }) {
            return Err("invalid upgrade victim".into());
        }
        if p.carry
            .iter()
            .any(|(&id, &c)| !(1..SCALE).contains(&c) || speed_percent(w, id).is_none())
        {
            return Err("invalid upgrade movement remainder".into());
        }
    }
    for (i, house) in w.houses.iter().enumerate() {
        let mut purchases = house.pending.iter().filter_map(|o| match o {
            Order::BuyUpgrade(e) => Some(*e),
            _ => None,
        });
        if let Some(e) = purchases.next()
            && (purchases.next().is_some() || purchase_cost(w, HouseId(i as u8), e).is_none())
        {
            return Err("invalid pending upgrade".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{mind, save, testkit};
    use glasnost_rules::sim::Locomotor;

    fn game() -> World {
        let mut r = testkit::ruleset();
        r.globals.quirks.crossing_tracks_unchecked = false;
        r.sim.vehicles.get_mut("BUGGY").unwrap().locomotor = Some(Locomotor::Hover);
        r.sim.general.upgrades = Some(Upgrades {
            tanks: vec!["CART".into(), "BUGGY".into()],
            xp_per_kill: 1,
            offers: vec![UpgradeOffer {
                effect: Effect::TankSpeed,
                cost: 1,
                percent: 5,
            }],
        });
        let mut w = testkit::game_with(&r, 32, 7);
        w.econ.end.active = true;
        start(&mut w);
        w
    }

    #[test]
    fn invalid_accounts_victims_and_fractional_steps_are_rejected_on_load() {
        let mut w = game();
        let cart = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(32, 0, 0), 0);
        let invalid = |edit: &dyn Fn(&mut Progress)| {
            let mut copy = w.clone();
            edit(copy.upgrades.as_mut().unwrap());
            assert!(save::load(&save::save(&copy), w.rules_arc(), testkit::catalogue()).is_err());
        };
        invalid(&|p| {
            p.accounts.pop();
        });
        invalid(&|p| {
            p.accounts[0].owned.insert(Effect::InfantryDiscount);
        });
        invalid(&|p| {
            p.destroyed.insert(ObjectId(w.next_id));
        });
        invalid(&|p| {
            p.carry.insert(cart, 5);
        });
        invalid(&|p| {
            p.accounts[0].owned.insert(Effect::TankSpeed);
            p.carry.insert(cart, SCALE);
        });
    }

    #[test]
    fn a_later_enemy_hit_cannot_claim_an_uncredited_or_friendly_death() {
        let mut w = game();
        let killer = HouseId(0);
        for first in [None, Some(HouseId(1))] {
            let victim =
                testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, testkit::mid(32, 0, 0), 0);
            destroyed(&mut w, victim, first);
            end_tick(&mut w);
            destroyed(&mut w, victim, Some(killer));
            assert_eq!(account(&w, killer).unwrap().xp, 0);
            crate::objects::remove(&mut w, victim);
            end_tick(&mut w);
            assert!(w.upgrades.as_ref().unwrap().destroyed.is_empty());
        }
    }

    #[test]
    fn blocked_hover_keeps_its_fraction_until_it_can_advance() {
        let mut w = game();
        w.upgrades.as_mut().unwrap().accounts[0]
            .owned
            .insert(Effect::TankSpeed);
        let id = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 0, testkit::mid(32, 0, 0), 0);
        let blocker = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(32, 0, -1), 0);
        let here = w.obj(id).unwrap().pos;
        let goal = w.obj(blocker).unwrap().pos;
        let one = glasnost_num::F64::from_i64(1, w.rules().mode);
        let hover = w.obj_mut(id).unwrap().hover.as_mut().unwrap();
        hover.point = Some(goal);
        hover.phi = one;
        hover.rho = one;
        // A vehicle entered the committed leg after we chose the heading.
        // Leave just one lepton before the two clearance radii meet.
        w.obj_mut(blocker).unwrap().pos.y = here.y - 177;
        step(&w, id, 19).commit(&mut w, id);
        let mut clear = w.clone();
        crate::objects::remove(&mut clear, blocker);
        assert!(crate::hover::tick(&mut clear, id));
        assert_ne!(clear.upgrades.as_ref().unwrap().carry.get(&id), Some(&95));
        assert!(!crate::hover::tick(&mut w, id));
        assert!(w.obj(id).unwrap().hover.as_ref().unwrap().point.is_none());
        assert_eq!(w.upgrades.as_ref().unwrap().carry[&id], 95);
    }

    #[test]
    fn exact_cumulative_speed_and_fractional_carry_follow_the_current_owner() {
        let mut w = game();
        w.upgrades.as_mut().unwrap().accounts[0]
            .owned
            .insert(Effect::TankSpeed);
        for name in ["CART", "BUGGY"] {
            let id = testkit::spawn(&mut w, Kind::Vehicle, name, 0, testkit::mid(32, 0, 0), 0);
            let mut travel = 0;
            for _ in 0..100 {
                // Refused travel and read-only previews consume no carry.
                let _ = step(&w, id, 11);
                assert_eq!(step(&w, id, 0).commit(&mut w, id), 0);
                travel += step(&w, id, 7).commit(&mut w, id);
            }
            assert_eq!(travel, 735);
            assert!(!w.upgrades.as_ref().unwrap().carry.contains_key(&id));
            assert_eq!(step(&w, id, 19).commit(&mut w, id), 19);
            let mut loaded =
                save::load(&save::save(&w), w.rules_arc(), testkit::catalogue()).unwrap();
            assert_eq!(step(&loaded, id, 1).commit(&mut loaded, id), 2);
            mind::set_owner(&mut w, id, Some(HouseId(1)));
            assert_eq!(step(&w, id, 100).commit(&mut w, id), 100);
            mind::set_owner(&mut w, id, Some(HouseId(0)));
            assert_eq!(step(&w, id, 1).commit(&mut w, id), 1);
            assert_eq!(step(&w, id, 100).commit(&mut w, id), 105);
            crate::objects::remove(&mut w, id);
            assert!(w.upgrades.as_ref().unwrap().carry.is_empty());
            save::load(&save::save(&w), w.rules_arc(), testkit::catalogue()).unwrap();
        }
    }
}
