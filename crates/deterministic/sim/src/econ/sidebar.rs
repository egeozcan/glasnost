//! Sidebar behaviour (S-0411) that is a rule for every player house in our
//! engine: the orders the interface gives by itself (claim 9, the automatic
//! release; claim 2 with S-0404 claim 9, the automatic cancels), the left
//! and right click tables (claims 4 and 5) as pure functions that both the
//! viewer and our AI use, the icon states (claims 3, 7 and 8) and the
//! legality of production orders (claims 4 and 6, S-0404 claim 10, S-0407
//! claim 13), which `crate::orders::issue` applies. The drawing is the
//! interface's.

use std::collections::BTreeMap;

use super::TypeRef;
use super::production::{self, Hold, Item, LineKind};
use super::tech::{self, Answer};
use crate::orders::Order;
use crate::rules::Kind;
use crate::world::{HouseId, Object, World};

/// A mouse button on a build icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    /// Left click (claim 4).
    Left,
    /// Right click (claim 5).
    Right,
}

/// What a click on a build icon does (claims 4 and 5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClickOutcome {
    /// The order to issue.
    Order(Order),
    /// No order: placement mode starts (claim 4, row 4).
    PlacementMode,
    /// No order: the busy-line refusal (claim 4, row 6; a refusal sound).
    Refused,
    /// No order and nothing else.
    Nothing,
}

/// The icon's item: the line's item when it is of the icon's type (Terms).
fn icon_item(w: &World, house: HouseId, t: TypeRef) -> Option<Item> {
    production::line_of(w, house, t)
        .and_then(|l| l.item.clone())
        .filter(|i| i.t == t)
}

fn is_building_line(w: &World, t: TypeRef) -> bool {
    matches!(
        production::line_kind(w, t),
        Some(LineKind::Building | LineKind::Defence)
    )
}

fn line_has_item(w: &World, house: HouseId, t: TypeRef) -> bool {
    production::line_of(w, house, t).is_some_and(|l| l.item.is_some())
}

/// Try acquisitions first for a quick positive answer. A miss still needs
/// the complete object list. Cheap checks may run twice per building, but
/// never search the acquisition list from inside the world walk.
fn any_house_building(w: &World, house: HouseId, mut matches: impl FnMut(&Object) -> bool) -> bool {
    let acquired = w
        .houses
        .get(usize::from(house.0))
        .into_iter()
        .flat_map(|h| &h.econ.acquired)
        .filter_map(|&id| w.obj(id));
    acquired
        .chain(w.objects.values())
        .any(|b| b.kind == Kind::Building && b.owner == Some(house) && matches(b))
}

/// Whether some factory building of the house could make the type without
/// the tech-tree rule, switched on or not (claim 4, rows 1 and 3); for an
/// aircraft with `quirks.done_aircraft_click_cancels`, only buildings with
/// a free dock count.
fn any_factory(w: &World, house: HouseId, t: TypeRef) -> bool {
    let docks = t.kind == Kind::Aircraft && w.rules().quirks.done_aircraft_click_cancels;
    let mut contacts = None;
    any_house_building(w, house, |b| {
        if !tech::could_make(w, b, t) {
            return false;
        }
        // spec: S-0411 Edge cases (quirks.done_aircraft_click_cancels: an aircraft counts only buildings with a free dock)
        if !docks {
            return true;
        }
        // Count contacts once per click, only on finding an eligible factory.
        let held = contacts.get_or_insert_with(|| {
            let mut counts = BTreeMap::new();
            // spec: S-0501 claim 23 (all aircraft contacts, including reservations)
            for o in w.objects.values() {
                if o.kind == Kind::Aircraft
                    && let Some(id) = o.contact
                {
                    *counts.entry(id).or_insert(0u32) += 1;
                }
            }
            counts
        });
        // spec: S-0404 Terms (the same free-dock test as production::dock_free)
        let count = held.get(&b.id).copied().unwrap_or_default();
        count == 0 || count < super::release::contact_places(w, b.id)
    })
}

/// The order a click on the icon of type `t` gives (claims 4 and 5). The
/// extra hold order of claim 5 after a pending new-build click in the same
/// cycle is the interface's to add, since the simulation does not see
/// pending clicks.
pub fn click(w: &World, house: HouseId, t: TypeRef, button: Click, shift: bool) -> ClickOutcome {
    let item = icon_item(w, house, t);
    let unit = !is_building_line(w, t);
    match button {
        Click::Left => {
            if let Some(i) = &item {
                if i.done() {
                    // spec: S-0411 claim 4 rows 1 to 4 (a done item: cancel without a factory, else place or placement mode)
                    return if !any_factory(w, house, t) {
                        ClickOutcome::Order(Order::Cancel { what: t })
                    } else if unit {
                        ClickOutcome::Order(Order::Place {
                            what: t,
                            cell: None,
                        })
                    } else {
                        ClickOutcome::PlacementMode
                    };
                }
                if i.hold != Hold::None {
                    // spec: S-0411 claim 4 row 5 (a held item: a build order that resumes it)
                    return ClickOutcome::Order(Order::Build { what: t });
                }
            }
            if !unit && line_has_item(w, house, t) {
                // spec: S-0411 claim 4 row 6 (a building or defence whose line has an item: refused)
                return ClickOutcome::Refused;
            }
            if tech::refused_at_issue(w, house, t) {
                // spec: S-0411 claim 4 row 7 (at its build limit: no order) and S-0407 claim 16 *At issue* (that row is claim 16's test made at issue, with the line's copies then; the click gives no order and plays no sound)
                return ClickOutcome::Nothing;
            }
            // spec: S-0411 claim 4 last row (a build order that starts or queues)
            ClickOutcome::Order(Order::Build { what: t })
        }
        Click::Right => {
            let queued = production::line_of(w, house, t).is_some_and(|l| l.queue.contains(&t));
            let cancel = if shift {
                Order::CancelAll { what: t }
            } else {
                Order::Cancel { what: t }
            };
            match &item {
                // spec: S-0411 claim 5 (running or waiting for money: a hold order)
                Some(i) if i.running() => ClickOutcome::Order(Order::Hold { what: t }),
                // spec: S-0411 claim 5 (on hold or done: cancel; with Shift, cancel-all)
                Some(_) => ClickOutcome::Order(cancel),
                // spec: S-0411 claim 5 (only queued copies: cancel; with Shift, cancel-all)
                None if queued => ClickOutcome::Order(cancel),
                None => ClickOutcome::Nothing,
            }
        }
    }
}

/// The legality of a production order when it is issued (S-0404 claim 10,
/// S-0411 claims 4 and 6, S-0407 claim 13), for every house alike
/// (S-0213 claim 3). Orders other than build orders and place orders with a
/// cell have no legality rule of their own.
pub fn legal(w: &World, house: HouseId, order: &Order) -> bool {
    match *order {
        Order::Build { what } => {
            // spec: S-0407 claim 13 (a build order names a type offered to the house)
            if !tech::offered(w, house, what) {
                return false;
            }
            let answer = tech::answer(w, house, what);
            // spec: S-0407 Edge cases (quirks.stale_offer_orderable off: refused when the answer is refused)
            if !w.rules().quirks.stale_offer_orderable && answer == Answer::Refused {
                return false;
            }
            // spec: S-0411 claim 4 Legality (the resume of the held item from its own icon is exempt from the limit and busy-line tests)
            if icon_item(w, house, what).is_some_and(|i| i.hold != Hold::None && !i.done()) {
                return true;
            }
            // spec: S-0407 claim 13 (not at limit when issued, and claim 16's test does not refuse it then)
            if tech::refused_at_issue(w, house, what) {
                return false;
            }
            // spec: S-0411 claim 6 (a building or defence line with an item takes no starting or queuing build order)
            !(is_building_line(w, what) && line_has_item(w, house, what))
        }
        Order::Place {
            what,
            cell: Some(c),
        } => {
            // spec: S-0404 claim 10 (a place order with a cell: adjacency and explored ground, S-0406 claim 6)
            super::placement::place_legal(w, house, what, c)
        }
        _ => true,
    }
}

/// S-0411 claim 2 with S-0404 claim 9, in the house update of a recheck of
/// every player house (`crate::econ::tech::house_update`): for each type the
/// recheck removed from the taken-up set (its icon goes with it), a cancel
/// order when it is its line's item, then a cancel-all order when the house
/// has a line of its kind. The orders are applied at the tick's order
/// boundary (S-0203 claim 7). The types come in tab order and, within a
/// tab, in icon order (S-0411 claim 13).
pub fn removal_orders(w: &mut World, house: HouseId, removed: &[TypeRef]) {
    // spec: S-0404 claim 9 (for every player house; the non-player houses never build)
    if !production::player(w, house) {
        return;
    }
    // spec: S-0411 claim 13 (the types in the order the recheck gives: tab, then icon order; each type's orders before the next type's)
    for &t in removed {
        let line = production::line_of(w, house, t);
        let item = line.is_some_and(|l| l.item.as_ref().is_some_and(|i| i.t == t));
        let exists = line.is_some();
        // spec: S-0411 claim 2 (the cancel order first, then the cancel-all order)
        if item {
            crate::orders::issue(w, house, Order::Cancel { what: t });
        }
        if exists {
            crate::orders::issue(w, house, Order::CancelAll { what: t });
        }
    }
}

/// S-0411 claim 9: the automatic place order of a unit item that became
/// done, issued in the tick after the done tick, for every player house
/// (`quirks.release_order_once`; off: in every tick while it waits).
pub fn release_orders(w: &mut World, house: HouseId) {
    if !production::player(w, house) {
        return;
    }
    let tick = w.tick;
    let once = w.rules().quirks.release_order_once;
    let due: Vec<TypeRef> = w
        .econ
        .lines
        .lines
        .iter()
        .filter(|l| l.house == house && l.kind.unit())
        .filter_map(|l| l.item.as_ref())
        .filter(|i| {
            // spec: S-0411 claim 9 (in tick n + 1 for an item done in tick n; quirks.release_order_once)
            i.done_tick
                .is_some_and(|d| if once { tick == d + 1 } else { tick > d })
        })
        .map(|i| i.t)
        .collect();
    for t in due {
        crate::orders::issue(
            w,
            house,
            Order::Place {
                what: t,
                cell: None,
            },
        );
    }
}

/// The queue count an icon shows (claim 7): the copies of its type in its
/// line, shown only while at least one copy is queued.
pub fn queue_count(w: &World, house: HouseId, t: TypeRef) -> Option<i32> {
    let l = production::line_of(w, house, t)?;
    let q = l.queue.iter().filter(|&&x| x == t).count() as i32;
    // spec: S-0411 Formulas (shown count = q + i, shown exactly when q ≥ 1)
    (q >= 1).then(|| q + i32::from(l.item.as_ref().is_some_and(|i| i.t == t)))
}

/// The state display of the icon that holds its line's item (claim 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IconState {
    /// The clock stage, progress + 1 (1 to 55).
    pub stage: i32,
    /// The *ready* label.
    pub ready: bool,
    /// The *on hold* label.
    pub on_hold: bool,
}

/// The state display of an icon, when its line's item is of its type
/// (claim 8).
pub fn icon_state(w: &World, house: HouseId, t: TypeRef) -> Option<IconState> {
    let i = icon_item(w, house, t)?;
    Some(IconState {
        // spec: S-0411 Formulas (clock stage = progress + 1)
        stage: i.progress + 1,
        ready: i.done(),
        on_hold: i.hold != Hold::None && !i.done(),
    })
}

/// Whether an icon is drawn darkened (claim 3): never the icon of its
/// line's item; otherwise a building or defence whose line has an item, a
/// type no switched-on factory building could make, or a type at limit.
pub fn darkened(w: &World, house: HouseId, t: TypeRef) -> bool {
    if icon_item(w, house, t).is_some() {
        return false;
    }
    // spec: S-0411 claim 3 (the three causes of a darkened icon)
    if is_building_line(w, t) && line_has_item(w, house, t) {
        return true;
    }
    // spec: S-0411 claim 3 (at limit, or the build-limit answer refuses every factory building)
    if tech::limit_answer(w, house, t, true) != Answer::Allowed {
        return true;
    }
    // spec: S-0411 claim 3 (no switched-on factory building could make the type with the full tech-tree condition left out, the build-limit test already checked above)
    !any_house_building(w, house, |b| {
        !b.econ.building.switched_off && tech::could_make(w, b, t)
    })
}

/// The house's icons (claim 2): its taken-up set, the types offered at the
/// last recheck (S-0407 Terms), in tab order and then icon order (S-0004
/// claim 11).
pub fn icons(w: &World, house: HouseId) -> Vec<TypeRef> {
    w.houses
        .get(usize::from(house.0))
        .map(|h| h.econ.tech.icons.iter().flatten().map(|i| i.t).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit;

    // spec: S-0411 claim 4 and Edge cases, S-0404 Terms and S-0501 claim 23
    // (a done aircraft cancels only when all eligible docks are occupied)
    #[test]
    fn done_aircraft_click_counts_contacts_per_factory() {
        let mut r = testkit::combat_ruleset();
        r.globals.quirks.done_aircraft_click_cancels = true;
        let tower = r.sim.buildings.get_mut("TOWER").unwrap();
        tower.factory = Some("aircraft".into());
        tower.owner = Some(vec!["Alphaland".into()]);
        tower.econ.number_of_docks = Some(2);
        r.registries.insert("aircraft".into(), vec!["JET".into()]);
        r.sim.aircraft.insert(
            "JET".into(),
            glasnost_rules::sim::UnitType {
                strength: Some(100),
                owner: Some(vec!["Alphaland".into()]),
                ..Default::default()
            },
        );
        let mut w = testkit::game_with(&r, testkit::SIZE, 1);
        let house = HouseId(0);
        let factory = w.rules().index_of(Kind::Building, "TOWER").unwrap();
        let t = TypeRef {
            kind: Kind::Aircraft,
            index: w.rules().index_of(Kind::Aircraft, "JET").unwrap(),
        };
        let mut pads = Vec::new();
        for _ in 0..32 {
            let id = crate::objects::create(&mut w, Kind::Building, factory, Some(house));
            w.obj_mut(id).unwrap().on_map = true;
            pads.push(id);
        }
        production::build(&mut w, house, t);
        w.econ.lines.lines[0].item.as_mut().unwrap().progress = production::STEPS;
        let mut planes = Vec::new();
        for &pad in &pads {
            for _ in 0..2 {
                let id = crate::objects::create(&mut w, t.kind, t.index, Some(house));
                w.obj_mut(id).unwrap().contact = Some(pad);
                planes.push(id);
            }
            assert!(!production::dock_free(&w, pad));
        }
        // A duplicate acquisition and a missing final factory exercise both walks.
        w.houses[0].econ.acquired = pads;
        let last = w.houses[0].econ.acquired.pop().unwrap();
        let first = w.houses[0].econ.acquired[0];
        w.houses[0].econ.acquired.push(first);
        assert_eq!(
            click(&w, house, t, Click::Left, false),
            ClickOutcome::Order(Order::Cancel { what: t })
        );
        w.obj_mut(planes.pop().unwrap()).unwrap().contact = None;
        w.obj_mut(first).unwrap().contact = Some(last);
        assert!(production::dock_free(&w, last));
        assert_eq!(
            click(&w, house, t, Click::Left, false),
            ClickOutcome::Order(Order::Place {
                what: t,
                cell: None
            })
        );
    }

    // spec: S-0411 claims 3 and 4 (an off factory still counts for clicks,
    // and a factory outside the acquisition list can keep an icon lit)
    #[test]
    fn negative_factory_search_visits_each_list_once() {
        let mut r = testkit::combat_ruleset();
        let tower = r.sim.buildings.get_mut("TOWER").unwrap();
        tower.factory = Some("building".into());
        tower.owner = Some(vec!["Alphaland".into()]);
        let mut w = testkit::game_with(&r, testkit::SIZE, 1);
        let house = HouseId(0);
        let t = TypeRef {
            kind: Kind::Building,
            index: w.rules().index_of(Kind::Building, "TOWER").unwrap(),
        };
        for n in [8, 64, 512] {
            while w.houses[0].econ.acquired.len() < n {
                let id = crate::objects::create(&mut w, Kind::Building, t.index, Some(house));
                let b = w.obj_mut(id).unwrap();
                b.on_map = true;
                b.econ.building.switched_off = true;
                w.houses[0].econ.acquired.push(id);
            }
            let mut visits = 0;
            assert!(!any_house_building(&w, house, |b| {
                visits += 1;
                !b.econ.building.switched_off && tech::could_make(&w, b, t)
            }));
            assert_eq!(visits, 2 * n);
            assert!(darkened(&w, house, t));
            assert!(any_factory(&w, house, t));
        }
        let missing = w.houses[0].econ.acquired.pop().unwrap();
        w.obj_mut(missing).unwrap().econ.building.switched_off = false;
        assert!(!darkened(&w, house, t));
    }
}
