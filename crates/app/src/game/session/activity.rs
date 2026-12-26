//! design: watch mode. A computer has no viewport. Keep a short-lived cue
//! at the place it issued an order, with at most one waiting cue per side.
//! Never track the subsequent position of an enemy object.

use crate::mapview::watch::Sight;
use glasnost_sim::deathmatch::SECOND;
use glasnost_sim::orders::Order;
use glasnost_sim::rules::Behaviour;
use glasnost_sim::world::{HouseId, ObjectId, Pos, Target, World};
use glasnost_ui::watch;

// Our camera's pacing in game time. Keep a legible shot even if different
// squads receive orders every tick. Prefer a recent attack to routine work.
const DWELL: i32 = 2 * SECOND;
const EXPIRE: i32 = 8 * SECOND;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Cue {
    pub where_to: Pos,
    pub actor: Option<ObjectId>,
    pub label: &'static str,
    // A move into unexplored terrain can mark the requested cell. A cue
    // inferred from an object needs sight of that position to draw.
    pub cell_order: bool,
    priority: u8,
    tick: i32,
}

impl Cue {
    fn from_order(w: &World, h: HouseId, order: &Order) -> Option<Self> {
        // spec: S-0213 claims 5, 6, 10, 14 and 20 (the order fields)
        // design: watch mode. These priorities affect presentation alone.
        let (actor, target, label, priority) = match *order {
            Order::FireSuperweapon { cell, .. } => {
                (None, Some(Target::Cell(cell)), "Superweapon", 5)
            }
            Order::Place { cell: Some(c), .. } => (None, Some(Target::Cell(c)), "Build", 3),
            Order::Deploy { actor } => (Some(actor), None, "Deploy", 3),
            // spec: S-0213 claims 12 and 13. Take the position before
            // the building can disappear and read the pre-switch state.
            Order::Sell { actor } => (Some(actor), None, "Sell", 1),
            Order::Repair { actor } => {
                let label = if w.obj(actor)?.econ.building.repairing {
                    "Repair off"
                } else {
                    "Repair"
                };
                (Some(actor), None, label, 1)
            }
            Order::GuardSpot { actor, spot } => (Some(actor), Some(spot), "Rally", 1),
            Order::Behaviour {
                actor,
                behaviour,
                attack_move,
                target,
                dest,
            } => {
                let (label, priority) = match behaviour {
                    _ if attack_move => ("Attack-move", 4),
                    Behaviour::AttackMove => ("Attack-move", 4),
                    Behaviour::Attack | Behaviour::Hunt => ("Attack", 4),
                    Behaviour::Sabotage => ("Sabotage", 4),
                    Behaviour::Capture => ("Capture", 4),
                    Behaviour::Move | Behaviour::QueuedMove => ("Move", 2),
                    Behaviour::Unload => ("Unload", 3),
                    Behaviour::Enter => ("Enter", 2),
                    Behaviour::Retreat => ("Retreat", 2),
                    Behaviour::Repair => ("Repair", 1),
                    Behaviour::Harvest => ("Harvest", 1),
                    Behaviour::AreaGuard | Behaviour::Guard => ("Guard", 1),
                    _ => return None,
                };
                (
                    Some(actor),
                    if attack_move {
                        dest.or(target)
                    } else {
                        target.or(dest)
                    },
                    label,
                    priority,
                )
            }
            _ => return None,
        };
        let actor = actor.filter(|&id| w.obj(id).is_some_and(|o| o.owner == Some(h) && o.on_map));
        let (where_to, cell_order) = match target {
            Some(Target::Cell(c)) if w.cells.cell(c).is_some() => {
                let mut p = Pos::centre(c, 0);
                p.z = w.surface_at(p.x, p.y);
                (p, true)
            }
            Some(Target::Object(id)) if Sight::new(w, h, false).visible(w, id) => {
                (w.reference_point(id), false)
            }
            _ => (w.reference_point(actor?), false),
        };
        Some(Self {
            where_to,
            actor,
            label,
            cell_order,
            priority,
            tick: w.tick,
        })
    }
}

#[derive(Default)]
struct Track {
    current: Option<Cue>,
    waiting: Option<Cue>,
    since: i32,
}

impl Track {
    fn update(&mut self, now: i32, new: Option<Cue>) {
        let recent = |c: &Cue| now.saturating_sub(c.tick) < EXPIRE;
        self.current = self.current.filter(recent);
        self.waiting = self.waiting.filter(recent);
        if let Some(cue) = new {
            if self
                .current
                .is_some_and(|c| c.label == cue.label && c.where_to.cell() == cue.where_to.cell())
            {
                self.current = Some(cue);
                // The latest command confirms the current focus.
                self.waiting = self.waiting.filter(|c| c.priority > cue.priority);
            } else if self.waiting.is_none_or(|c| cue.priority >= c.priority) {
                self.waiting = Some(cue);
            }
        }
        let Some(next) = self.waiting else { return };
        if let Some(cur) = self.current
            && (now.saturating_sub(self.since) < DWELL
                || (next.priority < cur.priority && now.saturating_sub(cur.tick) < DWELL * 2))
        {
            return;
        }
        self.current = self.waiting.take();
        self.since = now;
    }
}

#[derive(Default)]
pub(super) struct Activity(Vec<Track>);

impl Activity {
    pub fn observe(&mut self, w: &World) {
        self.0.resize_with(w.houses.len(), Track::default);
        for h in watch::players(w) {
            let i = usize::from(h.0);
            // spec: S-0213 claims 1 and 2. Only admitted orders, latest
            // of equal priority in the deterministic issue order.
            let new = w.houses[i]
                .pending
                .iter()
                .filter_map(|o| Cue::from_order(w, h, o))
                .max_by_key(|c| c.priority);
            self.0[i].update(w.tick, new);
        }
    }

    pub fn current(&self, h: HouseId) -> Option<Cue> {
        self.0.get(usize::from(h.0))?.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_map::CellXY;

    fn cue(tick: i32, x: i32, priority: u8) -> Cue {
        Cue {
            where_to: Pos::centre(CellXY::new(x, 0), 0),
            actor: None,
            label: "Move",
            cell_order: true,
            priority,
            tick,
        }
    }

    #[test]
    fn switching_has_a_minimum_dwell_and_idle_cues_expire() {
        let mut track = Track::default();
        for t in 0..DWELL {
            track.update(t, Some(cue(t, t % 2, 2)));
            assert_eq!(track.current.unwrap().where_to.cell().x, 0);
        }
        track.update(DWELL, None);
        assert_eq!(track.current.unwrap().where_to.cell().x, 1);
        for t in DWELL + 1..=4 * DWELL {
            track.update(t, Some(cue(t, 1, 2)));
        }
        assert_eq!(track.since, DWELL);
        track.update(4 * DWELL + EXPIRE, None);
        assert!(track.current.is_none());
    }

    #[test]
    fn a_recent_attack_outlasts_routine_orders() {
        let mut track = Track::default();
        track.update(1, Some(cue(1, 1, 4)));
        track.update(1 + DWELL, Some(cue(1 + DWELL, 2, 1)));
        assert_eq!(track.current.unwrap().priority, 4);
        track.update(1 + DWELL * 2, None);
        assert_eq!(track.current.unwrap().priority, 1);
    }

    // spec: S-0213 claims 12 and 13. A repair is a switch, and a sale
    // refers to the building where it stood when the order was issued.
    #[test]
    fn watch_building_orders_point_at_the_owning_players_building() {
        use glasnost_sim::{rules::Kind, testkit};
        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        let h = HouseId(0);
        let c = testkit::mid(40, 0, 0);
        let actor = testkit::spawn(&mut w, Kind::Building, "TOWER", 0, c, 0);
        let pos = w.reference_point(actor);
        let repair = Order::Repair { actor };
        let sell = Order::Sell { actor };
        let cue = Cue::from_order(&w, h, &repair).unwrap();
        assert_eq!((cue.label, cue.where_to), ("Repair", pos));
        w.obj_mut(actor).unwrap().econ.building.repairing = true;
        let cue = Cue::from_order(&w, h, &repair).unwrap();
        assert_eq!(cue.label, "Repair off");
        let cue = Cue::from_order(&w, h, &sell).unwrap();
        assert_eq!((cue.label, cue.where_to), ("Sell", pos));
        assert!(Cue::from_order(&w, HouseId(1), &sell).is_none());
        w.houses[0].pending = vec![Order::FireSuperweapon { sw: 0, cell: c }, repair, sell];
        let mut activity = Activity::default();
        activity.observe(&w);
        assert_eq!(activity.current(h).unwrap().label, "Superweapon");
    }

    // spec: S-0213 claims 1, 2 and 6. Only a visible object supplies
    // a position, and the marker never follows it after the order.
    #[test]
    fn attack_uses_the_known_position_at_issue_or_the_issuing_unit() {
        use glasnost_sim::{econ::shroud, rules::Kind, testkit};
        let mut w = testkit::game_with(&testkit::ruleset(), 40, 3);
        let h = HouseId(0);
        let from = testkit::mid(40, -8, 0);
        let to = testkit::mid(40, 8, 0);
        let actor = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, from, 0);
        let enemy = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, to, 0);
        let attack = Order::Behaviour {
            actor,
            behaviour: Behaviour::Attack,
            attack_move: false,
            target: Some(Target::Object(enemy)),
            dest: None,
        };
        let hidden = Cue::from_order(&w, h, &attack).unwrap();
        assert_eq!(hidden.where_to, w.reference_point(actor));
        assert!(!hidden.cell_order);
        let pos = w.reference_point(enemy);
        shroud::area_reveal(&mut w, h, pos, 3);
        w.houses[0].pending = vec![attack, Order::Deploy { actor }];
        let mut activity = Activity::default();
        activity.observe(&w);
        let shot = activity.current(h).unwrap();
        assert_eq!((shot.label, shot.where_to), ("Attack", pos));
        w.obj_mut(enemy).unwrap().pos = Pos::centre(testkit::mid(40, 14, 0), 0);
        assert_ne!(w.reference_point(enemy), pos);
        w.tick += 1;
        w.houses[0].pending.clear();
        activity.observe(&w);
        assert_eq!(activity.current(h), Some(shot));
        let destination = testkit::mid(40, 10, 12);
        let advance = Order::Behaviour {
            actor,
            behaviour: Behaviour::Move,
            attack_move: true,
            target: Some(Target::Object(enemy)),
            dest: Some(Target::Cell(destination)),
        };
        let c = Cue::from_order(&w, h, &advance).unwrap();
        assert_eq!(c.label, "Attack-move");
        assert!(c.cell_order);
        assert_eq!(c.where_to.cell(), destination);
    }
}
