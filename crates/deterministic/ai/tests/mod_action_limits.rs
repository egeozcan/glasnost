//! Live opening and snapshot limits for standard skirmishes with actions (#632).

use std::sync::Arc;

use glasnost_ai::{fixture, game::Game};
use glasnost_rules::{de, jsonc};
use glasnost_sim::gameplay::MAX_WORLD_OBJECTS;
use glasnost_sim::load::LoadError;
use glasnost_sim::rules::{Kind, SimRules};
use glasnost_sim::{save::SaveError, testkit};

// spec: S-0402 claim 19, S-0506 claim 1 and S-0611 F5. Each CART, MASON
// and GUNNER creates 15 workers with 16 docked aircraft apiece. Only the
// vehicle is on the map, but all 1 + 15 * (1 + 16) = 256 objects are live.
fn rules(actions: bool) -> Arc<SimRules> {
    let mut r = fixture::ruleset();
    for name in ["CART", "MASON", "GUNNER"] {
        let group = &mut r.sim.vehicles.get_mut(name).unwrap().econ;
        group.enslaves = Some("WALKER".into());
        group.slaves_number = Some(15);
    }
    let walker = r.sim.infantry.get_mut("WALKER").unwrap();
    walker.combat.spawns = Some("ROCKET".into());
    walker.combat.spawns_number = Some(16);

    // spec: S-0009 claim 45. A single eligible type makes the budget and
    // the random purchase exactly one GUNNER per player at unit_count = 1.
    walker.allowed_to_start_in_multiplayer = Some(false);
    for (name, unit) in &mut r.sim.vehicles {
        unit.allowed_to_start_in_multiplayer = Some(name == "GUNNER");
    }
    if actions {
        let defs = jsonc::parse(
            r#"{"actions":[{"id":"scan","label":"Scan","kind":"ability",
                "target":"cell","effect":{"reveal":{"radius":1}}}]}"#,
        )
        .unwrap();
        r.sim.general.mod_actions = Some(de::from_node(&defs).unwrap());
    }
    Arc::new(SimRules::new(&r, "opening-limit"))
}

#[derive(Clone, Copy, Debug)]
enum LastPlacement {
    Map,
    Base,
    Random,
}

// spec: S-0009 claims 38, 43, 45 and 46. Sixteen vehicles fill the world.
// For either starting path, leave the last two placements to the players.
fn opening(rules: Arc<SimRules>, last: LastPlacement, extra: bool) -> Result<Game, LoadError> {
    let mut setup = fixture::setup(632);
    for house in &mut setup.houses {
        house.ai = false;
    }
    setup.skirmish.short_game = Some(false);
    setup.bases = matches!(last, LastPlacement::Base);
    setup.unit_count = i32::from(matches!(last, LastPlacement::Random));
    let carts = if matches!(last, LastPlacement::Map) {
        16
    } else {
        14
    };
    let mut map = fixture::map();
    let mut unit = testkit::map().objects.units.remove(0);
    unit.placed.type_name = b"CART".to_vec();
    unit.placed.owner = b"Alpha".to_vec();
    if extra {
        // Put the singleton first so the final nested set is one slot short.
        let mut buggy = unit.clone();
        buggy.placed.type_name = b"BUGGY".to_vec();
        buggy.placed.cell = fixture::at(0, 0);
        map.objects.units.push(buggy);
    }
    for i in 0..carts {
        unit.placed.cell = fixture::at(i - 8, -4);
        map.objects.units.push(unit.clone());
    }
    Game::new(rules, &map, "opening", fixture::catalogue(), setup)
}

#[test]
fn nested_map_base_and_random_placements_must_fit_the_live_limit() {
    let actions = rules(true);
    for (last, vehicle, count) in [
        (LastPlacement::Map, "CART", 16),
        (LastPlacement::Base, "MASON", 2),
        (LastPlacement::Random, "GUNNER", 2),
    ] {
        let game = opening(actions.clone(), last, false).unwrap();
        assert!(game.world.mod_actions.is_some());
        assert_eq!(game.world.objects.len(), MAX_WORLD_OBJECTS, "{last:?}");
        let index = actions.index_of(Kind::Vehicle, vehicle).unwrap();
        let placed = game.world.objects.values().filter(|o| o.on_map);
        assert_eq!(
            placed
                .filter(|o| o.kind == Kind::Vehicle && o.type_index == index)
                .count(),
            count,
            "{last:?}"
        );
        assert!(
            matches!(opening(actions.clone(), last, true),
                Err(LoadError::ModActions(message)) if message.contains("object budget")),
            "{last:?}"
        );
    }
}

#[test]
fn snapshots_enforce_the_live_limit_only_with_actions() {
    let mut game = opening(rules(true), LastPlacement::Map, false).unwrap();
    let (save, hash) = game.save_and_state_hash();
    assert_eq!(game.restore_snapshot(&save).unwrap().state_hash(), hash);

    // Use normal creation and placement to keep the extra object's ID,
    // ownership and cell valid while bypassing the opening preflight.
    let next = game.world.next_id;
    let id = testkit::spawn(
        &mut game.world,
        Kind::Vehicle,
        "BUGGY",
        0,
        fixture::at(0, 0),
        0,
    );
    assert_eq!(id.0, next);
    assert_eq!(game.world.next_id, next + 1);
    assert_eq!(game.world.objects.len(), MAX_WORLD_OBJECTS + 1);
    let restored = game.restore_snapshot(&game.save());
    assert!(
        matches!(restored, Err(SaveError::Format(message)) if message.contains("action object limit"))
    );
    drop(game);

    let legacy = opening(rules(false), LastPlacement::Map, true).unwrap();
    assert!(legacy.world.mod_actions.is_none());
    assert_eq!(legacy.world.objects.len(), MAX_WORLD_OBJECTS + 1);
    let (save, hash) = legacy.save_and_state_hash();
    assert_eq!(legacy.restore_snapshot(&save).unwrap().state_hash(), hash);
}
