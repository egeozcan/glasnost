//! A local order held across a save or a seek must be charged, broadcast
//! and journaled exactly once. Synthetic rules and gameplay code (#632).

use std::sync::Arc;

use glasnost_ai::{fixture, game::Game, gameplay::Program};
use glasnost_rules::{de, jsonc};
use glasnost_sim::mod_actions::{ModTarget, order, status};
use glasnost_sim::mod_options::{Entry, ModOptions, Value};
use glasnost_sim::orders;
use glasnost_sim::rules::{Kind, SimRules};
use glasnost_sim::save::Replay;
use glasnost_sim::world::HouseId;

#[test]
fn pending_local_action_survives_load_seek_and_replay() {
    let mut r = fixture::ruleset();
    let defs = jsonc::parse(
        r#"{
        "actions": [{
            "id":"call","label":"Call","kind":"ability","target":"self",
            "actors":[{"kind":"vehicle","type":"MASON"}],
            "cost":{"credits":30},"charges":2,"cooldown_ticks":8,"effect":"custom"
        }]
    }"#,
    )
    .unwrap();
    r.sim.general.mod_actions = Some(de::from_node(&defs).unwrap());
    let rules = Arc::new(SimRules::new(&r, "local-action"));
    let scripts = [Program::compile(
        r#"local e = game.events[1]
        if e.action_id == "call" and e.target_kind == "self"
            and e.source_id == e.target_id and e.source.id == e.source_id then
            house.add_credits(e.house, game.options.reward)
        end"#,
        &["mod_action"],
        None,
        false,
    )
    .unwrap()];
    let mut setup = fixture::setup(632);
    for player in &mut setup.houses {
        player.ai = false;
    }
    let mut game = Game::new(
        rules.clone(),
        &fixture::map(),
        "local",
        fixture::catalogue(),
        setup,
    )
    .unwrap();
    let reward = |n| {
        ModOptions::new(vec![Entry {
            mod_id: "call".into(),
            key: "reward".into(),
            value: Value::Int(n),
        }])
        .unwrap()
    };
    game.set_mod_options(reward(5)).unwrap();
    game.set_gameplay_scripts(&scripts).unwrap();
    while orders::blocked(&game.world) {
        assert!(game.outcome().is_none());
        game.step();
    }
    let h = HouseId(0);
    let index = rules.index_of(Kind::Vehicle, "MASON").unwrap();
    let source = game
        .world
        .objects
        .values()
        .find(|o| o.owner == Some(h) && o.kind == Kind::Vehicle && o.type_index == index)
        .unwrap()
        .id;
    let credits = game.world.houses[0].credits;
    let action = order(0, Some(source), ModTarget::SelfActor);
    assert!(!game.issue(HouseId(1), action.clone()));
    assert!(!game.issue(h, order(0, Some(source), ModTarget::Unit(source))));
    assert!(game.issue(h, action.clone()));
    assert!(!game.issue(h, action.clone()));
    assert_eq!(game.replay().orders.len(), 1);
    let (save, hash) = game.save_and_state_hash();
    assert!(Game::load(&save, rules.clone(), fixture::catalogue()).is_err());
    let replay = Replay::from_bytes(&game.replay().to_bytes()).unwrap();
    assert_eq!(replay.mod_options, reward(5));
    let mut incompatible = replay.clone();
    incompatible.mod_options = reward(6);
    assert!(
        game.restore_checkpoint(&game.checkpoint(), &incompatible, 1)
            .is_err()
    );
    assert!(
        Game::run_replay_with_scripts(
            &incompatible,
            rules.clone(),
            &fixture::map(),
            fixture::catalogue(),
            None,
            &scripts,
            |_| {},
        )
        .is_err()
    );
    let mut boundary = Game::run_replay_with_scripts(
        &replay,
        rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        None,
        &scripts,
        |_| {},
    )
    .unwrap();
    assert!(
        game.restore_checkpoint(&game.checkpoint(), &replay, 0)
            .is_err()
    );
    let mut wrong = replay.clone();
    wrong.orders[0].1 = HouseId(1);
    assert!(
        game.restore_checkpoint(&game.checkpoint(), &wrong, 1)
            .is_err()
    );
    let mut loaded =
        Game::load_with_scripts(&save, rules.clone(), fixture::catalogue(), None, &scripts)
            .unwrap();
    let mut sought = game
        .restore_checkpoint(&game.checkpoint(), game.replay(), 1)
        .unwrap();
    for g in [&mut game, &mut loaded, &mut sought, &mut boundary] {
        assert_eq!(g.state_hash(), hash);
        assert!(g.save() == save);
        g.step();
        assert!(g.gameplay_faults().next().is_none());
        assert_eq!(g.world.houses[0].credits, credits - 25);
        assert_eq!(status(&g.world, h, 0, Some(source)).charges, Some(1));
        assert!(!g.issue(h, action.clone()));
        g.step();
        assert_eq!(g.replay().orders.len(), 1);
    }
    assert!(
        game.save() == loaded.save()
            && loaded.save() == sought.save()
            && sought.save() == boundary.save()
    );
    let replay = Replay::from_bytes(&game.replay().to_bytes()).unwrap();
    let played = Game::run_replay_with_scripts(
        &replay,
        rules,
        &fixture::map(),
        fixture::catalogue(),
        None,
        &scripts,
        |_| {},
    )
    .unwrap();
    assert_eq!(game.state_hash(), played.state_hash());
}

fn native_game(network: bool) -> Game {
    let mut r = fixture::ruleset();
    let defs = jsonc::parse(
        r#"{
        "actions":[{"id":"scan","label":"Scan","kind":"ability","target":"cell",
                    "cost":{"credits":10},"effect":{"reveal":{"radius":1}}}]
    }"#,
    )
    .unwrap();
    r.sim.general.mod_actions = Some(de::from_node(&defs).unwrap());
    let rules = Arc::new(SimRules::new(&r, "native"));
    let mut setup = fixture::setup(632);
    setup.skirmish.network = network;
    for player in &mut setup.houses {
        player.ai = false;
    }
    let map = fixture::map();
    let mut game = Game::new(rules.clone(), &map, "native", fixture::catalogue(), setup).unwrap();
    while orders::blocked(&game.world) {
        assert!(game.outcome().is_none());
        game.step();
    }
    game
}

// spec: S-0213 claims 1–3. Script-free diagnostics load both modes,
// including a network match with actions but no lobby options.
#[test]
fn diagnostics_check_pending_native_room_actions_without_options() {
    let mut game = native_game(true);
    let load = |g: &Game| Game::load(&g.save(), g.world.rules_arc(), fixture::catalogue());
    assert!(game.issue(
        HouseId(0),
        order(0, None, ModTarget::Cell(fixture::at(0, 0)))
    ));
    assert_eq!(load(&game).unwrap().state_hash(), game.state_hash());
    game.world.houses[0].pending.clear();
    assert!(load(&game).is_err());
}

// spec: S-0213 claims 1–3. One house issues before the save and another
// after it, both on the same tick. The replay still ends before execution.
#[test]
fn native_action_replay_finishes_the_pending_prefix_and_checks_its_setup() {
    use glasnost_sim::{save, tick};
    let mut game = native_game(false);
    let rules = game.world.rules_arc();
    let map = fixture::map();
    let load = |bytes: &[u8]| Game::load(bytes, rules.clone(), fixture::catalogue());
    let mut stripped = load(&game.save()).unwrap();
    stripped.world.econ.end.active = false;
    stripped.world.mod_actions = None;
    stripped.world.upgrades = None;
    assert!(load(&stripped.save()).is_err());
    assert!(game.restore_snapshot(&stripped.save()).is_err());
    let action = order(0, None, ModTarget::Cell(fixture::at(0, 0)));
    assert!(game.issue(HouseId(1), action.clone()));
    let checkpoint = game.checkpoint();
    let mut forged = load(&game.save()).unwrap();
    forged.world.houses[1].pending.clear();
    assert!(load(&forged.save()).is_err());
    assert!(load(&checkpoint).is_err());
    assert!(game.issue(HouseId(0), action));
    let journal = game.replay();
    let mut prefix = game
        .restore_checkpoint(&checkpoint, journal, 1)
        .unwrap()
        .world;
    assert!(game.restore_checkpoint(&checkpoint, journal, 2).is_err());
    let mut continued = prefix.clone();
    journal.run_on(&mut prefix, journal.ticks, |_| {});
    let mut played = journal
        .run(rules.clone(), &map, fixture::catalogue(), |_| {})
        .unwrap();
    let mut ai =
        Game::run_replay(journal, rules.clone(), &map, fixture::catalogue(), |_| {}).unwrap();
    assert_eq!(ai.state_hash(), game.state_hash());
    assert_eq!(save::state_hash(&prefix), save::state_hash(&game.world));
    assert_eq!(save::state_hash(&played), save::state_hash(&game.world));
    journal.run_on(&mut continued, journal.ticks + 1, |_| {});
    game.step();
    ai.step();
    tick::step(&mut played);
    tick::step(&mut prefix);
    assert_eq!(ai.state_hash(), game.state_hash());
    for w in [played, prefix, continued] {
        assert_eq!(save::state_hash(&w), save::state_hash(&game.world));
    }
}

// spec: S-0213 claim 16c. Committing a guarding holder issues a point
// internally for the next order boundary, before any new player input.
#[test]
fn routed_points_share_a_save_boundary_with_unexecuted_actions() {
    use glasnost_sim::{orders::Order, rules::Behaviour, save, world::Target};
    let mut game = native_game(false);
    let h = HouseId(0);
    let rules = game.world.rules_arc();
    let mason = rules.index_of(Kind::Vehicle, "MASON").unwrap();
    let actor = game
        .world
        .objects
        .values()
        .find(|o| o.owner == Some(h) && o.kind == Kind::Vehicle && o.type_index == mason)
        .unwrap()
        .id;
    let cell = fixture::at(0, 0);
    assert!(game.issue(
        h,
        Order::RoutePoint {
            actor,
            behaviour: Behaviour::Move,
            attack_move: false,
            target: None,
            dest: Some(Target::Cell(cell)),
            place: Some(Target::Cell(cell)),
        }
    ));
    assert!(game.issue(h, Order::RouteCommit));
    game.step();
    let [routed @ Order::Routed(_)] = &game.world.houses[0].pending[..] else {
        panic!("expected the committed route point");
    };
    let mut forged = game.replay().clone();
    forged.record(game.world.tick, h, routed.clone());
    assert!(
        game.restore_checkpoint(&game.checkpoint(), &forged, 3)
            .is_err()
    );
    let mut prefixes = Vec::new();
    for count in [2, 3] {
        let saved = Game::load(&game.save(), rules.clone(), fixture::catalogue()).unwrap();
        let sought = game
            .restore_checkpoint(&game.checkpoint(), game.replay(), count)
            .unwrap();
        assert_eq!(saved.state_hash(), game.state_hash());
        assert_eq!(sought.state_hash(), game.state_hash());
        prefixes.push(saved.world);
        if count == 2 {
            assert!(game.issue(h, order(0, None, ModTarget::Cell(cell))));
        }
    }
    assert!(
        game.restore_checkpoint(&game.checkpoint(), game.replay(), 2)
            .is_err()
    );
    let played = game
        .replay()
        .run(rules, &fixture::map(), fixture::catalogue(), |_| {})
        .unwrap();
    assert_eq!(save::state_hash(&played), save::state_hash(&game.world));
    for w in &mut prefixes {
        game.replay().run_on(w, game.world.tick, |_| {});
        assert_eq!(save::state_hash(w), save::state_hash(&game.world));
        game.replay().run_on(w, game.world.tick + 1, |_| {});
    }
    game.step();
    for w in prefixes {
        assert_eq!(save::state_hash(&w), save::state_hash(&game.world));
    }
}

// spec: S-0009 claims 38 and 45. An off-map unit is created, then discarded.
// The initial unit placement still has to fit in the same opening budget.
#[test]
fn mod_actions_limit_even_discarded_map_objects_before_starting_units() {
    use glasnost_sim::{gameplay::MAX_WORLD_OBJECTS, load::LoadError, testkit};
    let mut r = fixture::ruleset();
    let defs = jsonc::parse(
        r#"{
        "actions":[{"id":"scan","label":"Scan","kind":"ability","target":"cell",
                    "effect":{"reveal":{"radius":1}}}]
    }"#,
    )
    .unwrap();
    r.sim.general.mod_actions = Some(de::from_node(&defs).unwrap());
    let rules = Arc::new(SimRules::new(&r, "opening-limit"));
    let mut map = fixture::map();
    let mut unit = testkit::map().objects.units.remove(0);
    unit.placed.cell = glasnost_map::CellXY::new(-1, -1);
    map.objects.units = vec![unit; 2 * MAX_WORLD_OBJECTS];
    let load = |rules| {
        Game::new(
            rules,
            &map,
            "discarded",
            fixture::catalogue(),
            fixture::setup(632),
        )
    };
    assert!(
        matches!(load(rules), Err(LoadError::ModActions(message)) if message.contains("object budget"))
    );
    assert!(load(fixture::rules()).is_ok());
}
