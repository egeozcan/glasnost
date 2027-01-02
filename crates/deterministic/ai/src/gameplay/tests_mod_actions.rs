//! Synthetic action broadcasts at the gameplay script boundary (design #632).

use super::*;
use crate::{fixture, game::Game};
use glasnost_rules::mod_actions::{
    Action, ActionKind, Actor, ActorKind, Cost, Effect, ModActions, Relation, Resource, TargetKind,
};
use glasnost_sim::econ::{placement, shroud};
use glasnost_sim::mod_actions::{ModTarget, order, resource};
use glasnost_sim::rules::{Kind, SimRules};
use glasnost_sim::world::HouseId;
use glasnost_sim::{objects, orders, testkit};

const PLAYER: HouseId = HouseId(0); // nocite: synthetic issuer
const SEED: u32 = 632; // nocite: synthetic skirmish seed

// nocite: design #632 synthetic actions, holders and balances
fn rules() -> Arc<SimRules> {
    let mut r = fixture::ruleset();
    let action = |id: &str, target, effect| Action {
        id: id.into(),
        label: id.into(),
        tooltip: None,
        icon: None,
        hotkey: None,
        choice_only: false,
        kind: ActionKind::Ability,
        actors: vec![],
        requires: vec![],
        exclusive_group: None,
        cost: None,
        cooldown_ticks: 0,
        charges: None,
        target,
        relation: None,
        range: None,
        effect,
    };
    let mut pulse = action("pulse", TargetKind::None, Effect::Custom);
    pulse.cost = Some(Cost::Resource {
        id: "tokens".into(),
        amount: 3,
    });
    let scan = action("scan", TargetKind::Cell, Effect::Reveal { radius: 2 });
    let mut echo = action("echo", TargetKind::SelfActor, Effect::Custom);
    echo.actors.push(Actor {
        kind: ActorKind::Vehicle,
        type_name: "CART".into(),
    });
    let mut link = action("link", TargetKind::Unit, Effect::Custom);
    link.actors = vec![
        echo.actors[0].clone(),
        Actor {
            kind: ActorKind::Building,
            type_name: "YARD".into(),
        },
    ];
    link.range = Some(12);
    link.relation = Some(Relation::Own);
    r.sim.general.mod_actions = Some(ModActions {
        xp_per_kill: None,
        actions: vec![pulse, scan, echo, link],
        resources: vec![Resource {
            id: "tokens".into(),
            label: "Tokens".into(),
            initial: 30,
            cap: 30,
            per_enemy_kill: 0,
        }],
    });
    Arc::new(SimRules::new(&r, "synthetic-mod-action-events"))
}

fn opening(network: bool) -> Game {
    let mut setup = fixture::setup(SEED);
    setup.houses[0].ai = false;
    setup.skirmish.network = network;
    Game::new(
        rules(),
        &fixture::map(),
        "duel",
        fixture::catalogue(),
        setup,
    )
    .unwrap()
}

fn game(network: bool, programs: &[Program]) -> Game {
    let mut g = opening(network);
    if network {
        g.install_room_scripts(None, programs).unwrap();
    } else {
        g.set_gameplay_scripts(programs).unwrap();
    }
    // spec: S-0213 claim 1, S-0201 claim 14. Include the opening in replays.
    while orders::blocked(&g.world) {
        assert!(g.outcome().is_none());
        g.step();
    }
    g
}

// spec: S-0213 claim 1. Isolate a single order phase without running AI.
fn order_world() -> World {
    let mut w = opening(false).world;
    w.tick = w.orders_blocked_through + 1;
    w
}

fn listener(src: &str) -> Program {
    Program::compile(src, &["mod_action"], None, false).unwrap()
}

// nocite: design #632 API and hash compatibility
#[test]
fn subscriptions_infer_v2_and_preserve_unsubscribed_v2_identity() {
    let p = listener("");
    assert!(p.subscribes_mod_action());
    assert_eq!(p.api_version(), API_VERSION);
    assert!(Program::compile("", &["mod_action", "mod_action"], None, false).is_err());
    let v1 = ProgramOptions {
        api_version: Some(VERSION),
        ..Default::default()
    };
    assert!(Program::compile_with("", &["mod_action"], None, false, v1).is_err());
    let mut names = vec!["start"];
    names.extend(EventKind::ALL.map(EventKind::name));
    assert_eq!(names.len(), 18);
    Program::compile("", &names, None, false).unwrap();
    names.push("start");
    assert!(
        Program::compile("", &names, None, false)
            .unwrap_err()
            .contains("18")
    );

    // Freeze the old frame independently of EventKind::ALL and EventKind::V2.
    let old = Program::compile("", &["victory"], None, false).unwrap();
    assert!(!old.subscribes_mod_action());
    let mut hash = Sha256::new();
    hash.update(b"glasnost-gameplay\0");
    hash.update(1_i32.to_le_bytes());
    hash.update([0; 6]); // start, units, four v1 subscriptions
    hash.update(0_u32.to_le_bytes());
    hash.update((API.len() as u32).to_le_bytes());
    hash.update(API);
    hash.update(b"\0v2\0");
    hash.update(2_i32.to_le_bytes());
    hash.update([0; 3]); // v2 flags
    hash.update([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]); // victory
    hash.update((EXT_API.len() as u32).to_le_bytes());
    hash.update(EXT_API);
    let expected: [u8; 32] = hash.finalize().into();
    assert_eq!(old.digest(), &expected);
    let both = Program::compile("", &["victory", "mod_action"], None, false).unwrap();
    assert_ne!(both.digest(), old.digest());
    assert_eq!(
        both.digest(),
        Program::compile("", &["mod_action", "victory"], None, false)
            .unwrap()
            .digest()
    );
    // nocite: design: #634 hud: true changes digest while hud: false preserves exact v2+mod_action digest.
    let with_hud = Program::compile_with(
        "",
        &["victory", "mod_action"],
        None,
        false,
        ProgramOptions {
            hud: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(with_hud.hud());
    assert_ne!(with_hud.digest(), both.digest());
    let mut g = opening(false);
    assert!(g.set_gameplay_scripts(&[old]).is_err());
    g.set_gameplay_scripts(&[p]).unwrap();
}

// spec: S-0213, S-0203 order phase. Broadcast, fault and payment semantics are design #632.
#[test]
fn custom_cost_follows_active_union_across_faults_room_restore_and_replay() {
    let programs = [
        listener(
            "if game.events[1].action_id == 'pulse' then game.notify('rollback') missing() end",
        ),
        listener(
            r#"
            local e = game.events[1]
            if #game.events ~= 1 or e.kind ~= "mod_action" or e.house ~= 0
                or e.source_id or e.target_kind ~= "none" or e.target_id or e.x or e.y
                then missing() end
            if e.action_id == "unrelated" then game.notify("unrelated") end
            memory.seen = (memory.seen or 0) + 1
            if memory.seen == 3 then missing() end
            memory.draw = game.rand()
            game.notify("received")
        "#,
        ),
        // Keep collecting other events even after all action subscribers fault.
        Program::compile("", &["entered"], None, false).unwrap(),
        Program::compile("", &["victory"], None, false).unwrap(),
    ];
    for network in [false, true] {
        let mut host = game(network, &programs);
        let mut peer = game(network, &programs);
        for (tick, balance) in [(1, 27), (2, 24), (3, 21), (4, 21)] {
            for g in [&mut host, &mut peer] {
                assert!(g.issue(PLAYER, order(0, None, ModTarget::None)));
                g.step();
                assert_eq!(resource(&g.world, PLAYER, "tokens"), Some(balance));
                if tick < 3 {
                    assert_eq!(g.gameplay_notices(), ["received"]);
                    assert_eq!(g.gameplay_faults().count(), 1);
                } else {
                    assert!(g.gameplay_notices().is_empty());
                    assert_eq!(g.gameplay_faults().count(), 2);
                }
            }
            assert_eq!(host.state_hash(), peer.state_hash());
            let bytes = host.save();
            peer = if network {
                peer.restore_room(&bytes, fixture::catalogue()).unwrap()
            } else {
                Game::load_with_scripts(&bytes, rules(), fixture::catalogue(), None, &programs)
                    .unwrap()
            };
            assert_eq!(peer.save(), bytes);
        }
        let replayed = Game::run_replay_with_scripts(
            host.replay(),
            rules(),
            &fixture::map(),
            fixture::catalogue(),
            None,
            &programs,
            |_| {},
        )
        .unwrap();
        assert_eq!(replayed.state_hash(), host.state_hash());
    }
}

// nocite: design #632 start faults precede collection. Native effects remain independent.
#[test]
fn start_failure_disarms_custom_but_native_effect_still_commits() {
    let programs = [Program::compile("missing()", &["start", "mod_action"], None, false).unwrap()];
    let mut g = game(false, &programs);
    assert_eq!(g.gameplay_faults().next().unwrap().1, 0);
    assert!(g.issue(PLAYER, order(0, None, ModTarget::None)));
    g.step();
    assert_eq!(resource(&g.world, PLAYER, "tokens"), Some(30));
    let cell = fixture::at(0, 0);
    assert!(!shroud::explored(&g.world, PLAYER, cell));
    assert!(g.issue(PLAYER, order(1, None, ModTarget::Cell(cell))));
    g.step();
    // spec: S-0409 reveal the target cell.
    assert!(shroud::explored(&g.world, PLAYER, cell));
}

// nocite: design #632 snapshot IDs and the event table confer no authority.
#[test]
fn copied_source_id_cannot_authorize_a_write() {
    let mut w = order_world();
    let cart = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, fixture::at(0, 0), 0);
    let before = w.obj(cart).unwrap().health;
    let mut scripts = Scripts::new(&[listener(
        r#"
        local e = game.events[1]
        unit.set_health(e.source, 1)
        unit.set_health({id = e.source_id}, 1)
        "#,
    )])
    .unwrap();
    scripts.before_tick(&mut w, SEED, &Default::default());
    assert!(orders::issue(
        &mut w,
        PLAYER,
        order(2, Some(cart), ModTarget::SelfActor)
    ));
    orders::apply_pending(&mut w);
    w.tick += 1;
    scripts.after_tick(&mut w, SEED, &Default::default());
    assert_eq!(scripts.faults().next(), Some((1, w.tick, Fault::Target)));
    assert_eq!(w.obj(cart).unwrap().health, before);
}

// spec: S-0213, S-0203 order phase. The snapshot and handle contract is design #632.
#[test]
fn target_snapshots_survive_removal_and_live_handles_share_authority() {
    let first = listener(
        r#"
        local e = game.events[1]
        if e.action_id == "link" and e.target_building then
            if e.source ~= game.unit_by_id(e.source_id) or
                e.target_building ~= game.building_by_id(e.target_id) then missing() end
            building.despawn(e.target_building)
            unit.despawn(e.source)
        end
    "#,
    );
    let cell = fixture::at(0, 0);
    let building_cell = fixture::at(4, 0);
    let mut w = order_world();
    let cart = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, cell, 0);
    let ty = w.rules().index_of(Kind::Building, "YARD").unwrap();
    let yard = objects::create(&mut w, Kind::Building, ty, Some(PLAYER));
    placement::put_instant(&mut w, yard, building_cell);
    shroud::crate_reveal(&mut w, PLAYER);
    let second = listener(&format!(
        r#"
        local e = game.events[1]
        if #game.events ~= 1 or e.house ~= 0 or e.kind ~= "mod_action" then missing() end
        memory.count = (memory.count or 0) + 1
        if memory.count == 1 then
            if e.action_id ~= "scan" or e.target_kind ~= "cell" or e.source_id or e.target_id
                or e.x ~= {x} or e.y ~= {y} then missing() end
        elseif memory.count == 2 then
            if e.action_id ~= "echo" or e.target_kind ~= "self" or e.source_id ~= {u}
                or e.target_id ~= {u} or e.source ~= e.target or e.source.id ~= {u}
                or e.x ~= {x} or e.y ~= {y} then missing() end
            unit.set_armour(e.target, 115)
        elseif memory.count == 3 then
            if e.action_id ~= "link" or e.target_kind ~= "unit" or e.source_building.id ~= {b}
                or e.source_id ~= {b} or e.target_id ~= {u} or e.target.armour ~= 115
                or e.target.id ~= {u} or e.x ~= {x} or e.y ~= {y} then missing() end
        else
            if e.action_id ~= "link" or e.target_kind ~= "unit" or e.source_id ~= {u}
                or e.target_id ~= {b} or e.x ~= {bx} or e.y ~= {by}
                or e.source or e.source_building or e.target or e.target_building then missing() end
        end
    "#,
        x = cell.x,
        y = cell.y,
        bx = building_cell.x,
        by = building_cell.y,
        u = cart.0,
        b = yard.0
    ));
    let mut scripts = Scripts::new(&[first, second]).unwrap();
    for action in [
        order(1, None, ModTarget::Cell(cell)),
        order(2, Some(cart), ModTarget::SelfActor),
        order(3, Some(yard), ModTarget::Unit(cart)),
        order(3, Some(cart), ModTarget::Unit(yard)),
    ] {
        assert!(orders::issue(&mut w, PLAYER, action));
        scripts.before_tick(&mut w, SEED, &Default::default());
        orders::apply_pending(&mut w);
        w.tick += 1;
        scripts.after_tick(&mut w, SEED, &Default::default());
        assert_eq!(scripts.faults().next(), None);
    }
    assert_eq!(scripts.activations(), [4, 4]);
    assert!(w.obj(cart).is_none() && w.obj(yard).is_none());
}

// nocite: design #632 reserve actual commits per subscribing script, timer last.
#[test]
fn late_commit_survives_overflow_without_displacing_legacy_events() {
    let programs = [
        Program::compile(
            r#"
                if #game.events ~= 129 or game.dropped ~= 13 or game.events[129].kind ~= "timer"
                    or game.events[128].action_id ~= "pulse" then missing() end
                for i in range(1,127) do
                    if game.events[i].kind ~= "entered" then missing() end
                end
                game.notify("mixed")
            "#,
            &["entered", "mod_action"],
            Some(1),
            false,
        )
        .unwrap(),
        Program::compile(
            r#"
                if #game.events ~= 128 or game.dropped ~= 12 or game.api_version
                    or game.events[128].kind ~= "entered" then missing() end
                game.notify("legacy")
            "#,
            &["entered"],
            None,
            false,
        )
        .unwrap(),
        listener(
            r#"
            if #game.events ~= 1 or game.dropped ~= 0 or game.events[1].action_id ~= "pulse"
                then missing() end
            game.notify("only")
        "#,
        ),
    ];
    let mut w = order_world();
    let mut scripts = Scripts::new(&programs).unwrap();
    scripts.before_tick(&mut w, SEED, &Default::default());
    for i in 0..140 {
        let cell = fixture::at(i % 14 - 7, i / 14 - 5);
        testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, cell, 0);
    }
    assert!(orders::issue(
        &mut w,
        PLAYER,
        order(0, None, ModTarget::None)
    ));
    orders::apply_pending(&mut w);
    w.tick += 1;
    scripts.after_tick(&mut w, SEED, &Default::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(scripts.notices, ["mixed", "legacy", "only"]);
}
