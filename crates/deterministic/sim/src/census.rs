//! Which of the rarer back-references exist anywhere, noted once inside a
//! removal (#402). Our engine's bookkeeping, not game behaviour: it only
//! lets a walk of the object table that would find nothing be skipped.
//!
//! The first walk of every removal, the drop of the object as a held
//! target ([`crate::combat::held::holders_drop`]), also notes whether any
//! object at all is an aircraft, or holds a recorded heading pad, a spawn
//! controller, a planted bomb, a charger list, a dropper, put-aside
//! override slots, an attack-move memory, or an *eaten* behaviour
//! (current, queued, or suspended). A later walk of the same removal that
//! looks only at such objects is skipped when the census says none exists.
//! Such a reference is made only at a few places: an object's creation
//! (an object's kind never changes), recording a heading pad, a spawn
//! controller's, a bomb's planting, a charger's registration, a drop, a
//! grinder-fate assignment during mind-control release, and the put-back
//! of a removed object for a read. Each of them forgets the census, so the
//! walks after it run as before. Aircraft state as a whole is not noted:
//! it is made on demand, on objects of other kinds too, so a walk of it is
//! never skipped; only aircraft hold an aircraft destination
//! (`Held::Aircraft`), whereas any object whose aircraft state records a
//! heading pad is noted separately (`Held::HeadingPad`). The census lives
//! only inside one removal (or inside one drop of a held target at a
//! killing hit or a departure from the map): it is empty between actions,
//! and neither saved nor hashed.

use crate::rules::{Behaviour, Kind};
use crate::world::{Object, World};

/// Whether any object holds a reference of each kind (see the module).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Census {
    aircraft: bool,
    heading_pad: bool,
    spawners: bool,
    bombs: bool,
    chargers: bool,
    dropped: bool,
    aside: bool,
    attack_move: bool,
    eaten: bool,
}

/// The kinds of reference the census notes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Held {
    /// An object of the aircraft kind (its destination object).
    Aircraft,
    /// A recorded heading pad (`AirState::heading_pad`).
    HeadingPad,
    /// A spawn controller (its clear request, pending and controller
    /// targets).
    Spawner,
    /// A planted bomb (its planter).
    Bomb,
    /// A non-empty charger list.
    Chargers,
    /// A dropper.
    Dropped,
    /// Put-aside target or destination slots (`Behaviours::aside`).
    Aside,
    /// An attack-move memory (`Object::attack_move`).
    AttackMove,
    /// Current, queued, or suspended `Behaviour::Eaten` (bound for a
    /// recycler, or revertible to it).
    Eaten,
}

/// Whether object `o` holds a reference of kind `h`.
fn holds(o: &Object, h: Held) -> bool {
    match h {
        Held::Aircraft => o.kind == Kind::Aircraft,
        Held::HeadingPad => o.air.as_ref().is_some_and(|a| a.heading_pad.is_some()),
        Held::Spawner => o.spawn.is_some(),
        Held::Bomb => o.combat.bomb.is_some(),
        Held::Chargers => !o.combat.chargers.is_empty(),
        Held::Dropped => o.lift.dropper.is_some(),
        Held::Aside => o.beh.aside.is_some(),
        Held::AttackMove => o.attack_move.is_some(),
        Held::Eaten => {
            o.beh.current == Some(Behaviour::Eaten)
                || o.beh.queued == Some(Behaviour::Eaten)
                || o.beh.suspended == Some(Behaviour::Eaten)
        }
    }
}

impl Census {
    /// Notes object `o`.
    pub(crate) fn add(&mut self, o: &Object) {
        self.aircraft |= holds(o, Held::Aircraft);
        self.heading_pad |= holds(o, Held::HeadingPad);
        self.spawners |= holds(o, Held::Spawner);
        self.bombs |= holds(o, Held::Bomb);
        self.chargers |= holds(o, Held::Chargers);
        self.dropped |= holds(o, Held::Dropped);
        self.aside |= holds(o, Held::Aside);
        self.attack_move |= holds(o, Held::AttackMove);
        self.eaten |= holds(o, Held::Eaten);
    }

    fn has(self, h: Held) -> bool {
        match h {
            Held::Aircraft => self.aircraft,
            Held::HeadingPad => self.heading_pad,
            Held::Spawner => self.spawners,
            Held::Bomb => self.bombs,
            Held::Chargers => self.chargers,
            Held::Dropped => self.dropped,
            Held::Aside => self.aside,
            Held::AttackMove => self.attack_move,
            Held::Eaten => self.eaten,
        }
    }
}

/// Forgets the census: a reference of one of its kinds may have been made,
/// or the action it was taken for has ended.
pub(crate) fn forget(w: &mut World) {
    w.census = None;
}

/// Whether the census of the action under way says that no object holds a
/// reference of kind `h`, so that a walk looking only at such objects
/// would find nothing. Without a census: false.
pub(crate) fn none(w: &World, h: Held) -> bool {
    let none = w.census.is_some_and(|c| !c.has(h));
    debug_assert!(
        !none || !w.objects.values().any(|o| holds(o, h)),
        "the census says no object holds {h:?}, but one does"
    );
    none
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::air::AirState;
    use crate::structures::grinder;
    use crate::testkit;
    use crate::world::Target;

    // spec: S-0601 claim 8 and S-0603 claims 14 and 15 (a newly queued
    // entrant loses its destination when the recycler leaves the game)
    #[test]
    fn grinder_fate_forgets_active_census_before_recycler_removal() {
        let mut rules = testkit::combat_ruleset();
        rules.sim.buildings.get_mut("TOWER").unwrap().grinding = Some(true);
        let mut w = testkit::game_with_non_players(&rules, testkit::SIZE, 1);
        // nocite: the neutral house in this synthetic game
        let owner = 2;
        let unit = testkit::spawn(
            &mut w,
            Kind::Infantry,
            "WALKER",
            owner,
            testkit::cell(0, 0),
            0,
        );
        let building = testkit::spawn(
            &mut w,
            Kind::Building,
            "TOWER",
            owner,
            testkit::cell(1, 1),
            0,
        );

        w.census = Some(Census::default());
        assert!(none(&w, Held::Eaten));
        assert!(grinder::grinder_fate(&mut w, unit));
        assert!(w.census.is_none());
        let entrant = w.obj(unit).unwrap();
        assert_eq!(entrant.beh.queued, Some(Behaviour::Eaten));
        assert_eq!(entrant.dest, Some(Target::Object(building)));

        grinder::removing(&mut w, building);
        assert_eq!(w.obj(unit).unwrap().dest, None);
    }

    // spec: S-0215 claim 10 (revert restores a suspended behaviour), S-0309 claim 27 (dropping a held target reverts an override), S-0603 claim 15 (a recycling building leaving the game clears its entrants' destination)
    #[test]
    fn reverted_eaten_behaviour_does_not_violate_census_on_building_removal() {
        let mut w = testkit::game_with(&testkit::combat_ruleset(), testkit::SIZE, 1);
        let vehicle = testkit::spawn(
            &mut w,
            Kind::Vehicle,
            "CART",
            0,
            testkit::mid(testkit::SIZE, 0, 0),
            0,
        );
        let building = testkit::spawn(
            &mut w,
            Kind::Building,
            "TOWER",
            1,
            testkit::mid(testkit::SIZE, 1, 1),
            0,
        );
        let tick = w.tick;
        let stale = w.rules().quirks.stale_suspended_revert;
        let refused_retargets = w.rules().quirks.refused_override_retargets;
        let suspends_queued = w.rules().quirks.override_suspends_queued;
        {
            let o = w.obj_mut(vehicle).unwrap();
            o.beh.force(Behaviour::Eaten, tick, stale);
            o.dest = Some(Target::Object(building));
            o.beh.aside = Some((o.target, o.dest));
            assert!(
                o.beh
                    .override_with(Behaviour::Attack, refused_retargets, suspends_queued),
                "void: override refused"
            );
            o.target = Some(Target::Object(building));
        }
        assert_eq!(
            w.obj(vehicle).unwrap().beh.current,
            Some(Behaviour::Attack),
            "void: not overridden"
        );
        assert_eq!(
            w.obj(vehicle).unwrap().beh.queued,
            None,
            "void: unexpected queued behaviour"
        );
        assert_eq!(
            w.obj(vehicle).unwrap().beh.suspended,
            Some(Behaviour::Eaten),
            "void: Eaten not suspended"
        );

        crate::objects::remove(&mut w, building);

        let v = w.obj(vehicle).unwrap();
        assert_eq!(v.beh.current, Some(Behaviour::Eaten));
        assert_eq!(v.beh.suspended, None);
        assert_eq!(v.dest, None);
        assert_eq!(v.target, None);
    }

    // spec: S-0501 claim 21 (r176, Q-2866: removing the recorded building leaves no pad recorded)
    #[test]
    fn non_aircraft_heading_pad_is_cleared_on_building_removal() {
        let mut w = testkit::game_with(&testkit::combat_ruleset(), testkit::SIZE, 1);
        let vehicle = testkit::spawn(
            &mut w,
            Kind::Vehicle,
            "CART",
            0,
            testkit::mid(testkit::SIZE, 0, 0),
            0,
        );
        let building = testkit::spawn(
            &mut w,
            Kind::Building,
            "TOWER",
            0,
            testkit::mid(testkit::SIZE, 1, 1),
            0,
        );
        assert!(
            !w.objects.values().any(|o| o.kind == Kind::Aircraft),
            "void: aircraft present in world"
        );
        w.obj_mut(vehicle).unwrap().air = Some(AirState {
            heading_pad: Some(building),
            ..Default::default()
        });

        crate::objects::remove(&mut w, building);

        assert_eq!(
            w.obj(vehicle)
                .unwrap()
                .air
                .as_ref()
                .and_then(|a| a.heading_pad),
            None
        );
    }

    // Our engine's bookkeeping (#402): recording a heading pad forgets any
    // active census so a later `heading_pad_gone` in the same removal walks.
    #[test]
    fn record_heading_forgets_active_census() {
        let mut w = testkit::game_with(&testkit::combat_ruleset(), testkit::SIZE, 1);
        let vehicle = testkit::spawn(
            &mut w,
            Kind::Vehicle,
            "CART",
            0,
            testkit::mid(testkit::SIZE, 0, 0),
            0,
        );
        let building = testkit::spawn(
            &mut w,
            Kind::Building,
            "TOWER",
            0,
            testkit::mid(testkit::SIZE, 1, 1),
            0,
        );

        w.census = Some(Census::default());
        crate::air::record_heading(&mut w, vehicle, Some(building));
        assert!(w.census.is_none());
        assert_eq!(
            w.obj(vehicle)
                .unwrap()
                .air
                .as_ref()
                .and_then(|a| a.heading_pad),
            Some(building)
        );

        crate::air::heading_pad_gone(&mut w, building);
        assert_eq!(
            w.obj(vehicle)
                .unwrap()
                .air
                .as_ref()
                .and_then(|a| a.heading_pad),
            None
        );
    }
}
