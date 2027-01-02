//! Synthetic skirmishes and Lua boundary tests.
use super::observation::observe;
use super::preview::Summary;
use super::vm::{Intent, decide};
use super::*;
use crate::lua_host::{Memory, Scalar};
use crate::{fixture, game::Game, scripts::View};
use glasnost_sim::world::{AiDifficulty, HouseId};

const ME: HouseId = HouseId(0); // nocite: synthetic test player

fn game() -> Game {
    Game::new(
        fixture::rules(),
        &fixture::map(),
        "test",
        fixture::catalogue(),
        fixture::setup(1),
    )
    .unwrap()
}

fn run(source: &str) -> Result<(Vec<Intent>, Memory), Fault> {
    let g = game();
    let (s, _) = observe(&View::new(&g.world, ME), AiDifficulty::Hard);
    decide(
        &Program::compile(source).unwrap(),
        &Summary::new(&fixture::map()),
        &s,
        &Memory::new(),
    )
}

#[test]
fn no_host_or_engine_access() {
    let (_, m) = run(r#"
        memory.safe = not (io or os or load or loadfile or dofile or require or package or debug
            or string or math or coroutine or collectgarbage or print or _orders or _G
            or game.seed or game.world or game.houses or game.map.grid or game.own[1].id)
        memory.label = game.difficulty
        memory.count = #game.own
        memory.cost = 9 // 2
    "#)
    .unwrap();
    assert_eq!(m["safe"], Scalar::Bool(true));
    assert_eq!(m["label"], Scalar::Text("hard".into()));
    assert_eq!(m["cost"], Scalar::Int(4));
    assert!(matches!(m["count"], Scalar::Int(n) if n > 0));
    assert!(matches!(
        run("memory.bad = '1.5' + 1"),
        Err(Fault::Runtime(_))
    ));
    assert!(matches!(
        run("local x = 1\nmissing(x)"),
        Err(Fault::Runtime(Some(2)))
    ));
}

#[test]
fn quotas_and_bad_output_fail_closed() {
    for (s, expected) in [
        (
            "memory.x = 1; order.deploy(game.own[1]); while true do end",
            Fault::Fuel,
        ),
        (
            "local x = 'abcd'; while true do x = x .. x end",
            Fault::Memory,
        ),
        (
            "for i in range(1,65) do order.stop(game.own[1]) end",
            Fault::TooMany,
        ),
        ("memory.loop = memory", Fault::State),
        ("memory[1] = 'x'", Fault::State),
        ("memory = {}", Fault::State),
        (
            "for i in range(1,65) do memory['v' .. i] = true end",
            Fault::State,
        ),
        ("memory.actor = game.own[1]", Fault::State),
        ("memory.text = '\\255'", Fault::State),
        ("order.deploy({id=1})", Fault::Request),
        ("order.deploy(1)", Fault::Request),
        ("order.attack(game.own[1],game.own[1])", Fault::Request),
        ("order.build(game.own[1])", Fault::Request),
        ("order.move(game.own[1], '2', 4)", Fault::Request),
    ] {
        assert_eq!(run(s), Err(expected), "{s}");
    }
}

#[test]
fn restored_seats_obey_the_same_memory_and_map_bounds() {
    let g = game();
    let mut l = Lua::start(&fixture::map(), ME);
    l.memory.insert("key".into(), Scalar::Text("x".repeat(129)));
    assert_eq!(l.restore(None, &g.world), Err(Fault::State));
    l.memory = (0..65)
        .map(|i| (i.to_string(), Scalar::Bool(true)))
        .collect();
    assert_eq!(l.restore(None, &g.world), Err(Fault::State));
    l.memory.clear();
    l.map.water = Some(25);
    l.map.starts = vec![(1, fixture::at(0, 0)); 9];
    assert!(l.restore(None, &g.world).is_err());
}

#[test]
fn custom_programs_require_a_local_regular_skirmish() {
    use glasnost_sim::world::AiSeat;
    let mut setup = fixture::setup(1);
    setup.ai = vec![
        AiSeat {
            script: ID,
            ..AiSeat::DEFAULT
        },
        AiSeat::DEFAULT,
    ];
    let mut viewer = setup.clone();
    viewer.sandbox = true;
    let mut network = setup.clone();
    network.skirmish.network = true;
    glasnost_sim::deathmatch::configure(&mut setup);
    let program = Program::bundled();
    for settings in [viewer, network, setup] {
        let mut g = Game::new(
            fixture::rules(),
            &fixture::map(),
            "test",
            fixture::catalogue(),
            settings,
        )
        .unwrap();
        assert!(g.set_lua_program(&program).is_err());
        // Even the correct digest does not authorize an explicit override.
        assert!(
            Game::load_with_lua(
                &g.save(),
                fixture::rules(),
                fixture::catalogue(),
                Some(&program)
            )
            .is_err()
        );
    }
}

#[test]
fn tide_can_request_deployment_from_a_fresh_snapshot() {
    let (intents, _) = run(include_str!("tide.lua")).unwrap();
    assert!(
        intents.contains(&Intent::Key(0, glasnost_sim::targeting::KeyCommand::Deploy)),
        "{intents:?}"
    );
}

fn match_with_lua(map: &glasnost_map::Map) -> Game {
    let mut setup = fixture::setup(5); // nocite: synthetic skirmish seed
    setup.ai = vec![
        glasnost_sim::world::AiSeat {
            script: ID,
            difficulty: AiDifficulty::Normal,
        },
        glasnost_sim::world::AiSeat::DEFAULT,
    ];
    Game::new(fixture::rules(), map, "test", fixture::catalogue(), setup).unwrap()
}

// spec: S-0213 claims 1–3, S-0214 claim 11, S-0404 and S-0406 (accepted commands).
#[test]
fn tide_builds_and_sends_a_force_using_player_orders() {
    use glasnost_sim::orders::Order;
    use glasnost_sim::rules::Behaviour;
    let mut g = match_with_lua(&fixture::map());
    let mut roles = std::collections::BTreeSet::new();
    let mut accepted = [false; 5];
    for _ in 0..6000 {
        g.step_observing(|w| {
            for order in &w.houses[0].pending {
                match order {
                    Order::Deploy { .. } => accepted[0] = true,
                    Order::Build { .. } => accepted[1] = true,
                    Order::Place { cell: Some(_), .. } => accepted[2] = true,
                    Order::Behaviour {
                        behaviour: Behaviour::Move,
                        attack_move: true,
                        ..
                    } => accepted[3] = true,
                    Order::Behaviour {
                        behaviour: Behaviour::Attack,
                        ..
                    } => accepted[4] = true,
                    _ => {}
                }
            }
        });
        assert_eq!(g.lua_faults().next(), None);
        if g.world.tick % 60 == 0 {
            let (s, _) = observe(&View::new(&g.world, ME), AiDifficulty::Normal);
            roles.extend(s.own.iter().map(|p| p.label.role));
        }
        if accepted.iter().all(|b| *b) && roles.contains("army") && roles.contains("harvester") {
            break;
        }
    }
    assert_eq!(accepted, [true; 5], "{roles:?}");
    for role in ["yard", "power", "refinery", "factory", "harvester", "army"] {
        assert!(roles.contains(role), "missing {role} in {roles:?}");
    }
}

// spec: S-0411 (sidebar), S-0404 (production). A custom faction can
// train a miner even when it has no building where one could unload.
#[test]
fn tide_recruits_an_army_when_the_faction_has_no_refinery() {
    use glasnost_sim::{rules::SimRules, world::AiSeat};
    let mut rules = fixture::ruleset();
    let refinery = rules.sim.buildings.get_mut("REFINERY").unwrap();
    refinery.econ.required_houses = Some(vec!["Betaland".into()]);
    let mut setup = fixture::setup(5);
    setup.ai = vec![
        AiSeat {
            script: ID,
            ..AiSeat::DEFAULT
        },
        AiSeat::DEFAULT,
    ];
    let mut g = Game::new(
        Arc::new(SimRules::new(&rules, "no-refinery")),
        &fixture::map(),
        "test",
        fixture::catalogue(),
        setup,
    )
    .unwrap();
    let mut available = false;
    let mut ordered = false;
    for _ in 0..3000 {
        g.step_observing(|w| {
            if !crate::scripted::thinks_at(ME, w.tick) {
                return;
            }
            let (s, ids) = observe(&View::new(w, ME), AiDifficulty::Normal);
            assert!(!s.icons.iter().any(|i| i.label.role == "refinery"));
            let offered = |role| {
                s.icons
                    .iter()
                    .any(|i| i.label.role == role && i.available && i.price <= s.credits)
            };
            if offered("harvester") && offered("army") {
                available = true;
                ordered = ids.icons.iter().zip(&s.icons).any(|(&what, icon)| {
                    icon.label.role == "army"
                        && w.houses[0].pending.contains(&Order::Build { what })
                });
            }
        });
        assert_eq!(g.lua_faults().next(), None);
        if ordered {
            break;
        }
    }
    assert!(
        available,
        "the faction has a choice of miners and combat units"
    );
    assert!(ordered, "Tide never recruited an available combat unit");
}

// spec: S-0404 and S-0411. Construction and training spend from the
// same balance during production, even when both sidebar icons are lit.
#[test]
fn tide_finishes_its_first_miner_before_spending_the_same_funds_on_a_barracks() {
    use glasnost_sim::{rules::SimRules, world::AiSeat};
    let mut rules = fixture::ruleset();
    let barracks = rules.sim.buildings.get_mut("PARADEGROUND").unwrap();
    barracks.econ.prerequisite = Some(vec!["FOUNDRY".into()]);
    let mut setup = fixture::setup(5);
    // The synthetic power plant, refinery, vehicle factory and one miner.
    setup.skirmish.credits = Some(4600);
    setup.ai = vec![
        AiSeat {
            script: ID,
            ..AiSeat::DEFAULT
        },
        AiSeat::DEFAULT,
    ];
    let mut g = Game::new(
        Arc::new(SimRules::new(&rules, "tight-budget")),
        &fixture::map(),
        "test",
        fixture::catalogue(),
        setup,
    )
    .unwrap();
    let mut had_choice = false;
    let mut miner_arrived = false;
    for _ in 0..6000 {
        if crate::scripted::thinks_at(ME, g.world.tick) {
            let (s, _) = observe(&View::new(&g.world, ME), AiDifficulty::Normal);
            if s.own.iter().any(|p| p.label.role == "harvester") {
                miner_arrived = true;
                break;
            }
            let price = |role| {
                s.icons
                    .iter()
                    .find(|i| i.available && i.state.is_none() && i.label.role == role)
                    .map(|i| i.price)
            };
            if let (Some(miner), Some(barracks)) = (price("harvester"), price("barracks")) {
                had_choice |= s.credits == miner && s.credits >= barracks;
            }
        }
        g.step();
        assert_eq!(g.lua_faults().next(), None);
    }
    assert!(had_choice, "each offer was affordable on its own");
    assert!(
        miner_arrived,
        "the first miner must finish and leave the factory"
    );
}

#[test]
fn tide_spends_stranded_credits_on_affordable_troops() {
    use observation::{Icon, Label, Piece};
    let g = game();
    let (mut s, _) = observe(&View::new(&g.world, ME), AiDifficulty::Normal);
    let label = |kind, role| Label {
        kind,
        role,
        name: String::new(),
    };
    let own = |label| Piece {
        at: fixture::at(0, 0),
        label,
        relation: "own",
        status: Some((100, true)),
    };
    s.own = vec![
        own(label("building", "refinery")),
        own(label("infantry", "army")),
    ];
    let offer = |label, price| Icon {
        label,
        price,
        queued: 0,
        state: None,
        available: true,
    };
    s.icons = vec![
        offer(label("infantry", "army"), 200),
        offer(label("vehicle", "army"), 800),
        offer(label("vehicle", "harvester"), 1000),
    ];
    let recruit = |s: &observation::Snapshot| {
        let (intents, _) = decide(
            &Program::bundled(),
            &Summary::new(&fixture::map()),
            s,
            &Memory::new(),
        )
        .unwrap();
        intents.into_iter().find(|i| matches!(i, Intent::Build(_)))
    };
    s.credits = 1000;
    assert_eq!(recruit(&s), Some(Intent::Build(2)));
    s.credits = 350;
    assert_eq!(recruit(&s), Some(Intent::Build(0)));
    s.icons.pop(); // The preferred vehicle also costs more than we have.
    assert_eq!(recruit(&s), Some(Intent::Build(0)));
    s.credits = 199;
    assert_eq!(recruit(&s), None);
}

// spec: S-0411 claims 4 and 9, S-0404 claim 7. A unit missed its one
// automatic release while its factory was switched off. Tide can retry.
#[test]
fn tide_releases_a_ready_unit_after_the_factory_comes_back() {
    use glasnost_sim::econ::{events, production, sidebar};
    use glasnost_sim::rules::Kind;
    let mut g = match_with_lua(&fixture::map());
    assert!(g.world.rules().quirks.release_order_once);
    let t = (0..4000)
        .find_map(|_| {
            g.step();
            sidebar::icons(&g.world, ME).into_iter().find(|&t| {
                t.kind != Kind::Building
                    && sidebar::icon_state(&g.world, ME, t).is_some_and(|s| s.ready)
            })
        })
        .expect("Tide produced a unit");
    let unit = production::item_object(&g.world, ME, t).unwrap();
    let factory = production::releasing_building(&g.world, ME, t).unwrap();
    let switch = |g: &mut Game, off| {
        g.world.obj_mut(factory).unwrap().econ.building.switched_off = off;
        events::switched(&mut g.world, factory);
    };
    switch(&mut g, true);
    g.step();
    switch(&mut g, false);
    assert_eq!(production::item_object(&g.world, ME, t), Some(unit));
    let mut released = false;
    for _ in 0..30 {
        g.step_observing(|w| {
            released |= w.houses[0].pending.contains(&Order::Place {
                what: t,
                cell: None,
            });
        });
        if released {
            break;
        }
    }
    assert!(released);
    assert!(g.world.obj(unit).unwrap().on_map);
}

// spec: S-0213 table T2, S-0214 (command keys and resource clicks).
#[test]
fn guard_scatter_stop_and_harvest_match_player_input() {
    use glasnost_sim::econ::shroud;
    use glasnost_sim::rules::{Behaviour, Kind};
    use glasnost_sim::targeting::{self, ClickOn, KeyCommand, Modifiers};
    use glasnost_sim::{testkit, world::Pos};
    let mut w = game().world;
    let miner = testkit::spawn(&mut w, Kind::Vehicle, "MINER", 0, fixture::at(-20, 4), 0);
    shroud::area_reveal(&mut w, ME, Pos::centre(fixture::at(-22, 8), 0), 3);
    let (s, ids) = observe(&View::new(&w, ME), AiDifficulty::Normal);
    let p = Program::compile(
        r#"
        for _, u in ipairs(game.own) do
            if u.role == "harvester" then
                order.guard(u)
                order.scatter(u)
                order.stop(u)
                order.harvest(u, game.ore[1])
            end
        end
    "#,
    )
    .unwrap();
    let (intents, _) = decide(&p, &Summary::new(&fixture::map()), &s, &Memory::new()).unwrap();
    let mut player = Vec::new();
    for key in [KeyCommand::Guard, KeyCommand::Scatter, KeyCommand::Stop] {
        player.extend(targeting::key_command(&w, ME, &[miner], key));
    }
    player.extend(
        targeting::click(
            &w,
            ME,
            &[miner],
            ClickOn::Cell(s.ore[0]),
            Modifiers::default(),
        )
        .orders,
    );
    assert_eq!(player.len(), 4);
    assert!(matches!(
        player[3],
        Order::Behaviour {
            behaviour: Behaviour::Harvest,
            ..
        }
    ));
    assert_eq!(orders::translate(&w, ME, &ids, &s.ore, &intents), player);
    assert_eq!(
        run("order.harvest(game.own[1], {x=42,y=42})"),
        Err(Fault::Request)
    );
}

// spec: S-0404 claims 4–6 (payment and refund), S-0411 claims 4–5 and 8 (clicks and clock).
#[test]
fn production_uses_sidebar_gestures_and_the_normal_credit_balance() {
    use glasnost_sim::econ::sidebar::{self, Click, ClickOutcome};
    use glasnost_sim::{orders::issue, tick};

    let mut game = match_with_lua(&fixture::map());
    let starting = game.world.houses[0].credits;
    let item = (0..2000)
        .find_map(|_| {
            game.step();
            sidebar::icons(&game.world, ME).into_iter().find(|&t| {
                sidebar::icon_state(&game.world, ME, t).is_some_and(|s| s.stage > 1 && !s.ready)
            })
        })
        .expect("Tide starts its first building");
    let w = &mut game.world;
    let request = |w: &glasnost_sim::world::World, name: &str| {
        let (s, ids) = observe(&View::new(w, ME), AiDifficulty::Hard);
        let i = ids.icons.iter().position(|&t| t == item).unwrap();
        let program = Program::compile(&format!(
            "game.credits = 999999; order.{name}(game.icons[{}])",
            i + 1
        ))
        .unwrap();
        let (intents, _) =
            decide(&program, &Summary::new(&fixture::map()), &s, &Memory::new()).unwrap();
        orders::translate(w, ME, &ids, &s.ore, &intents)
    };
    assert!(w.houses[0].credits < starting);
    // A right click on a running item can only hold it.
    assert!(request(w, "cancel").is_empty());
    for (name, button) in [
        ("hold", Click::Right),
        ("build", Click::Left),
        ("hold", Click::Right),
        ("cancel", Click::Right),
    ] {
        let ClickOutcome::Order(human) = sidebar::click(w, ME, item, button, false) else {
            panic!("expected a sidebar order for {name}");
        };
        let mut batch = request(w, name);
        assert_eq!(batch, [human]);
        assert!(issue(w, ME, batch.pop().unwrap()));
        tick::step(w);
        let state = sidebar::icon_state(w, ME, item);
        if name == "cancel" {
            assert!(state.is_none());
            assert_eq!(w.houses[0].credits, starting);
        } else {
            assert_eq!(state.unwrap().on_hold, name == "hold");
            assert!(w.houses[0].credits < starting);
        }
    }
}

#[test]
fn program_and_preview_are_replay_inputs_and_memory_survives_load() {
    let mut map = fixture::map();
    map.preview = Some(glasnost_map::Preview {
        width: 1,
        height: 1,
        rgb: vec![6, 12, 160],
    });
    let mut g = match_with_lua(&map);
    let p = Program::compile("memory.turn = (memory.turn or 0) + 1; if memory.turn == 4 then order.deploy(game.own[1]) end").unwrap();
    let other = Program::compile("memory.turn = 0").unwrap();
    g.set_lua_program(&p).unwrap();
    for _ in 0..40 {
        g.step();
    }
    assert!(g.set_lua_program(&p).is_err());
    let (save, hash) = g.save_and_state_hash();
    assert_eq!(g.save(), save);
    assert_eq!(g.state_hash(), hash);
    let load = |pr| Game::load_with_lua(&save, fixture::rules(), fixture::catalogue(), pr);
    assert!(load(None).is_err());
    assert!(load(Some(&other)).is_err());
    let mut loaded = load(Some(&p)).unwrap();
    assert_eq!(loaded.state_hash(), hash);
    for _ in 0..90 {
        g.step();
        loaded.step();
    }
    assert_eq!(loaded.state_hash(), g.state_hash());
    assert_eq!(g.lua_faults().next(), None);
    let replay = |m: &glasnost_map::Map, pr| {
        Game::run_replay_with_lua(
            g.replay(),
            fixture::rules(),
            m,
            fixture::catalogue(),
            pr,
            |_| {},
        )
    };
    assert!(replay(&map, None).is_err());
    assert!(replay(&map, Some(&other)).is_err());
    assert_eq!(replay(&map, Some(&p)).unwrap().state_hash(), g.state_hash());
    map.header = glasnost_map::Header {
        count: 1,
        origin: (0, 0),
        extent: (40, 40),
        pairs: vec![Some([Some(8), Some(9)])],
    };
    assert!(replay(&map, Some(&p)).is_err());
    map.preview = None;
    assert!(replay(&map, Some(&p)).is_err());
}

#[test]
fn failure_discards_the_whole_decision_and_disables_only_one_seat() {
    let mut setup = fixture::setup(5);
    setup.ai = AiDifficulty::ALL[..2]
        .iter()
        .map(|&difficulty| glasnost_sim::world::AiSeat {
            script: ID,
            difficulty,
        })
        .collect();
    let mut g = Game::new(
        fixture::rules(),
        &fixture::map(),
        "test",
        fixture::catalogue(),
        setup,
    )
    .unwrap();
    let program = Program::compile(
        r#"
        memory.n = (memory.n or 0) + 1
        order.deploy(game.own[1])
        if game.difficulty == "easy" then while true do end end
    "#,
    )
    .unwrap();
    g.set_lua_program(&program).unwrap();
    for _ in 0..90 {
        g.step_observing(|w| assert!(w.houses[0].pending.is_empty()));
    }
    assert_eq!(g.lua_faults().collect::<Vec<_>>(), [(ME, Fault::Fuel)]);
    for (i, seat) in g.seats().iter().enumerate() {
        let crate::scripts::ScriptState::Lua(l) = seat.script() else {
            panic!()
        };
        if i == 0 {
            assert!(l.memory.is_empty());
        } else {
            assert_eq!(l.memory["n"], Scalar::Int(6));
        }
    }
    let reloaded = Game::load_with_lua(
        &g.save(),
        fixture::rules(),
        fixture::catalogue(),
        Some(&program),
    )
    .unwrap();
    assert_eq!(g.state_hash(), reloaded.state_hash());
}

// spec: S-0009 claims 24–25 (preview), S-0412 (lobby options).
#[test]
fn the_lua_view_uses_the_picker_and_the_chosen_seat() {
    let mut map = fixture::map();
    map.preview = Some(glasnost_map::Preview {
        width: 2,
        height: 2,
        rgb: vec![0, 65, 123, 80, 125, 70, 32, 30, 30, 200, 205, 208],
    });
    map.header = glasnost_map::Header {
        count: 2,
        origin: (0, 0),
        extent: (40, 40),
        pairs: vec![Some([Some(9), Some(9)]), Some([Some(31), Some(31)])],
    };
    let summary = Summary::new(&map);
    map.waypoints.clear();
    map.cells.get_mut(fixture::at(0, 0)).unwrap().level = 7;
    assert_eq!(summary, Summary::new(&map));
    let mut g = game();
    g.world.econ.settings.credits = Some(1234);
    g.world.econ.settings.redeploy = Some(false);
    g.world.econ.settings.build_off_ally = Some(true);
    let p = Program::compile(r#"
        memory.version = game.version
        memory.difficulty = game.difficulty
        memory.water = game.map.water_percent
        memory.start = game.map.starts[2].x
        memory.first = game.map.starts[1].number
        memory.width = game.map.width
        memory.theater = game.map.theater
        memory.bases = game.bases
        memory.credits = game.credits
        memory.starting = game.starting_credits
        memory.redeploy = game.redeploy
        memory.build_off_ally = game.build_off_ally
        memory.public = not (game.map.waypoints or game.map.spawns or game.map.tiles or game.map.assignments)
    "#).unwrap();
    for level in AiDifficulty::ALL {
        let (s, _) = observe(&View::new(&g.world, ME), level);
        let (_, m) = decide(&p, &summary, &s, &Memory::new()).unwrap();
        assert_eq!(m["version"], Scalar::Int(i64::from(VERSION)));
        assert_eq!(
            m["difficulty"],
            Scalar::Text(level.name().to_ascii_lowercase())
        );
        assert_eq!(m["water"], Scalar::Int(25));
        assert_eq!(m["start"], Scalar::Int(62));
        assert_eq!(m["first"], Scalar::Int(1));
        assert_eq!(m["width"], Scalar::Int(40));
        assert_eq!(m["theater"], Scalar::Text("temperate".into()));
        assert_eq!(m["bases"], Scalar::Bool(true));
        assert_eq!(m["starting"], Scalar::Int(1234));
        assert_eq!(m["redeploy"], Scalar::Bool(false));
        assert_eq!(m["build_off_ally"], Scalar::Bool(true));
        assert_eq!(
            m["credits"],
            Scalar::Int(i64::from(g.world.houses[0].credits))
        );
        assert_eq!(m["public"], Scalar::Bool(true));
    }
}

// spec: S-0409, S-0516 claims 26–37 (shroud, cloak and disguise), S-0214 (clicks).
#[test]
fn private_changes_cannot_affect_inputs_requests_or_later_memory() {
    use glasnost_sim::cloak::{
        CloakState,
        disguise::{Disguise, DisguiseAs},
    };
    use glasnost_sim::econ::{production, shroud, tech};
    use glasnost_sim::rules::Kind;
    use glasnost_sim::testkit;
    use glasnost_sim::world::Pos;

    let mut a = game().world;
    let visible = fixture::at(-15, 0);
    let far = fixture::at(0, 0);
    shroud::area_reveal(&mut a, ME, Pos::centre(visible, 0), 4);
    let mut b = a.clone();
    let hidden = testkit::spawn(&mut b, Kind::Vehicle, "GUNNER", 1, far, 0);
    assert!(!shroud::explored(&b, ME, far));
    let cloaked = testkit::spawn(&mut b, Kind::Vehicle, "GUNNER", 1, visible, 0);
    b.obj_mut(cloaked).unwrap().cloak.state = CloakState::Cloaked;
    let spy = testkit::spawn(&mut b, Kind::Vehicle, "GUNNER", 1, fixture::at(-15, 1), 0);
    b.obj_mut(spy).unwrap().cloak.disguise = Some(Disguise {
        what: Some(DisguiseAs::Vehicle(0)),
        house: Some(ME),
        since: 0,
    });
    b.houses[1].credits = 7;
    b.houses[1].pending.push(glasnost_sim::orders::Order::Cheer);
    b.econ.lines.lines.push(production::Line {
        house: HouseId(1),
        kind: production::LineKind::Ground,
        item: None,
        queue: vec![tech::type_of(b.obj(hidden).unwrap())],
    });
    let ground = b.cells.grid.get_mut(fixture::at(1, 1)).unwrap();
    ground.slope = 1;
    ground.level = 4;
    ground.overlay = 0;
    // The same public actor and target get different engine ids.
    for w in [&mut a, &mut b] {
        testkit::spawn(w, Kind::Vehicle, "GUNNER", 0, fixture::at(-16, -1), 0);
        testkit::spawn(w, Kind::Vehicle, "GUNNER", 1, fixture::at(-14, -1), 0);
    }
    let map = Summary::new(&fixture::map());
    let p = Program::compile(
        r#"
        memory.seen = (memory.seen or 0) + #game.contacts
        if memory.seen > 1 then
            order.attack(game.own[2], game.contacts[1])
        else
            order.attack_move(game.own[2], 40, 40)
        end
    "#,
    )
    .unwrap();
    let (mut ma, mut mb) = (Memory::new(), Memory::new());
    for tick in [0, 15, 30] {
        a.tick = tick;
        b.tick = tick;
        let (left, la) = observe(&View::new(&a, ME), AiDifficulty::Normal);
        let (right, lb) = observe(&View::new(&b, ME), AiDifficulty::Normal);
        assert_ne!(la.contacts, lb.contacts);
        assert_eq!(left.contacts.len(), 1);
        assert_eq!(left, right);
        let x = decide(&p, &map, &left, &ma);
        let y = decide(&p, &map, &right, &mb);
        assert_eq!(x, y);
        let (intents, state) = x.unwrap();
        assert_eq!(intents.len(), 1);
        ma = state;
        mb = y.unwrap().1;
        // Resolution may depend on movement regions or obstacles. Check
        // both sides against their own equivalent player gesture.
        use glasnost_sim::targeting::{self, ClickOn, Modifiers};
        for (w, ids) in [(&a, &la), (&b, &lb)] {
            let on = if tick == 0 {
                ClickOn::Cell(far)
            } else {
                ClickOn::Object(ids.contacts[0])
            };
            let mods = Modifiers {
                attack_move_mode: tick == 0,
                ..Default::default()
            };
            let human = targeting::click(w, ME, &[ids.own[1]], on, mods).orders;
            assert!(!human.is_empty());
            assert_eq!(orders::translate(w, ME, ids, &[], &intents), human);
        }
    }
    b.obj_mut(cloaked).unwrap().cloak.state = CloakState::Uncloaked;
    assert_eq!(
        observe(&View::new(&b, ME), AiDifficulty::Normal)
            .0
            .contacts
            .len(),
        2
    );
}

#[test]
fn cursor_invisible_types_neither_appear_nor_accept_attacks() {
    use glasnost_sim::econ::shroud;
    use glasnost_sim::rules::{Kind, SimRules};
    use glasnost_sim::{testkit, world::Pos};

    // spec: S-0214 claim 35 (d). The cell is fully explored, the object
    // selectable and uncloaked. Only the type's Invisible flag differs.
    for (kind, name) in [(Kind::Vehicle, "TRUCK"), (Kind::Building, "POWERPLANT")] {
        let scenario = |invisible| {
            let mut r = fixture::ruleset();
            if kind == Kind::Building {
                r.sim.buildings.get_mut(name).unwrap().econ.invisible = Some(invisible);
            } else {
                r.sim.vehicles.get_mut(name).unwrap().econ.invisible = Some(invisible);
            }
            let mut w = Game::new(
                Arc::new(SimRules::new(&r, "test")),
                &fixture::map(),
                "test",
                fixture::catalogue(),
                fixture::setup(1),
            )
            .unwrap()
            .world;
            let at = fixture::at(-14, 0);
            shroud::area_reveal(&mut w, ME, Pos::centre(at, 0), 5);
            let gun = testkit::spawn(&mut w, Kind::Vehicle, "GUNNER", 0, fixture::at(-16, 0), 0);
            let (before, _) = observe(&View::new(&w, ME), AiDifficulty::Hard);
            testkit::spawn(&mut w, kind, name, 1, at, 0);
            let (after, ids) = observe(&View::new(&w, ME), AiDifficulty::Hard);
            if invisible {
                assert_eq!(before, after);
                assert!(ids.contacts.is_empty());
            } else {
                assert_eq!(after.contacts.len(), 1);
            }
            let actor = ids.own.iter().position(|&id| id == gun).unwrap();
            (w, ids, actor)
        };
        let (shown, ids, actor) = scenario(false);
        let (hidden, _, _) = scenario(true);
        let attack = [Intent::Attack(actor, 0)];
        assert_eq!(orders::translate(&shown, ME, &ids, &[], &attack).len(), 1);
        // Even a stale handle from the visible world must fail at translation.
        assert!(orders::translate(&hidden, ME, &ids, &[], &attack).is_empty());
    }
}

#[test]
fn only_issued_table_identities_can_act() {
    use glasnost_sim::targeting::KeyCommand;
    let (requests, _) = run(r#"
        local mcv = game.own[1]
        mcv.id, mcv.x, mcv.role, game.credits = 8, 999, "army", 999999
        game.own[1] = nil
        order.deploy(mcv)
    "#)
    .unwrap();
    assert_eq!(requests, [Intent::Key(0, KeyCommand::Deploy)]);
    assert_eq!(
        run("order.deploy({kind=game.own[1].kind, role=game.own[1].role})"),
        Err(Fault::Request)
    );
}

#[test]
fn a_full_battle_still_fits_tides_budget() {
    use observation::{ICONS, Icon, Label, ORE, PIECES, Piece};
    let g = game();
    let (mut s, _) = observe(&View::new(&g.world, ME), AiDifficulty::Hard);
    let at = fixture::at(0, 0);
    let label = Label {
        kind: "vehicle",
        role: "army",
        name: "v".repeat(96),
    };
    let soldier = Piece {
        at,
        label: label.clone(),
        status: Some((100, true)),
        relation: "own",
    };
    s.own = vec![soldier.clone(); PIECES];
    s.contacts = vec![
        Piece {
            relation: "enemy",
            status: None,
            ..soldier
        };
        PIECES
    ];
    s.ore = vec![at; ORE];
    s.icons = vec![
        Icon {
            label,
            price: 1,
            queued: 0,
            state: None,
            available: true
        };
        ICONS
    ];
    let mut memory = Memory::new();
    for _ in 0..3 {
        let (intents, next) = decide(
            &Program::bundled(),
            &Summary::new(&fixture::map()),
            &s,
            &memory,
        )
        .unwrap();
        assert!(intents.len() <= vm::REQUESTS);
        assert!(intents.iter().any(|i| matches!(i, Intent::Attack(..))));
        memory = next;
    }
}

// nocite: synthetic match timeout for the placement tests
fn ready_building(tile: bool) -> Game {
    use glasnost_sim::{econ::sidebar, rules::SimRules, world::AiSeat};
    let mut rules = fixture::ruleset();
    if tile {
        let b = rules.sim.buildings.get_mut("POWERPLANT").unwrap();
        b.foundation = Some([3, 3]);
        b.foundation_refinery = Some(true);
        b.econ.to_tile = Some("PAVING".into());
        b.econ.place_anywhere = Some(true);
        b.econ.adjacent = Some(30);
    }
    let mut setup = fixture::setup(1);
    setup.ai = vec![
        AiSeat {
            script: ID,
            difficulty: AiDifficulty::Hard,
        },
        AiSeat::DEFAULT,
    ];
    let mut g = Game::new(
        Arc::new(SimRules::new(&rules, "test")),
        &fixture::map(),
        "test",
        fixture::catalogue(),
        setup,
    )
    .unwrap();
    for _ in 0..2000 {
        g.step();
        if sidebar::icons(&g.world, ME)
            .into_iter()
            .any(|t| sidebar::icon_state(&g.world, ME, t).is_some_and(|s| s.ready))
        {
            return g;
        }
    }
    panic!("expected a completed building");
}

// spec: S-0406 claims 3–7 (legality and cursor), S-0516 claim 28 (hidden cloak).
#[test]
fn placement_matches_the_first_green_player_preview_even_with_a_hidden_blocker() {
    use glasnost_sim::{cloak::CloakState, econ::placement, orders::Order, rules::Kind, testkit};
    let mut g = ready_building(false);
    let (seen, ids) = observe(&View::new(&g.world, ME), AiDifficulty::Hard);
    let i = seen
        .icons
        .iter()
        .position(|t| t.state.is_some_and(|s| s.ready))
        .unwrap();
    let what = ids.icons[i];
    let base = seen.own[0].at;
    let player = |w: &glasnost_sim::world::World| {
        orders::cursors(base)
            .find_map(|cursor| {
                let at = placement::click_cell(w, what.index, cursor);
                (w.cells.usable(cursor)
                    && placement::place_legal(w, ME, what, at)
                    && placement::cell_test(w, what.index, at, &placement::Test::order(ME)))
                .then_some(at)
            })
            .unwrap()
    };
    let expected = player(&g.world);
    let script = Program::compile("for _, i in ipairs(game.icons) do if i.ready then order.place_near(i, game.own[1]) end end").unwrap();
    let input = |s| decide(&script, &Summary::new(&fixture::map()), s, &Memory::new()).unwrap();
    let (req, state) = input(&seen);
    assert_eq!(req, [Intent::PlaceNear(i, 0)]);
    assert_eq!(
        orders::translate(&g.world, ME, &ids, &[], &req),
        [Order::Place {
            what,
            cell: Some(expected)
        }]
    );
    let blocker = testkit::spawn(&mut g.world, Kind::Vehicle, "GUNNER", 1, expected, 0);
    g.world.obj_mut(blocker).unwrap().cloak.state = CloakState::Cloaked;
    let (changed, after) = observe(&View::new(&g.world, ME), AiDifficulty::Hard);
    assert_eq!(seen, changed);
    assert_eq!(input(&changed), (req.clone(), state));
    let now = player(&g.world);
    assert_ne!(expected, now);
    assert_eq!(
        orders::translate(&g.world, ME, &after, &[], &req),
        [Order::Place {
            what,
            cell: Some(now)
        }]
    );
}

#[test]
fn all_placement_requests_share_one_preview_budget() {
    use glasnost_map::CellXY;
    use glasnost_sim::{econ::shroud, world::Pos};
    let mut g = ready_building(true);
    let w = &mut g.world;
    let (seen, ids) = observe(&View::new(w, ME), AiDifficulty::Hard);
    let i = seen
        .icons
        .iter()
        .position(|t| t.state.is_some_and(|s| s.ready))
        .unwrap();
    // spec: S-0409, S-0406. Leave an explored patch a few rings out
    // so the first green preview takes several attempts to find.
    let yard = seen.own[0].at;
    w.econ.shroud.houses[0].as_mut().unwrap().marks.fill(0);
    let patch = CellXY::new(yard.x + 9, yard.y);
    shroud::area_reveal(w, ME, Pos::centre(patch, 0), 3);
    let clicks = orders::cursors(yard)
        .position(|c| !orders::translate(w, ME, &ids, &[], &[Intent::Place(i, c)]).is_empty())
        .unwrap()
        + 1;
    // The entire decision uses the first 512 previews. Translation
    // happens before any accepted order can change the world.
    let requests = [Intent::PlaceNear(i, 0); vm::REQUESTS];
    let expected = 512 / clicks;
    assert!((1..requests.len()).contains(&expected));
    assert_eq!(
        orders::translate(w, ME, &ids, &[], &requests).len(),
        expected
    );
}

// spec: S-0406 claim 5 (tile exception), S-0409 (exploration).
#[test]
fn even_tiles_need_explored_ground_and_hostile_coordinates_are_refused() {
    use glasnost_map::CellXY;
    use glasnost_sim::econ::{placement, shroud};
    let mut g = ready_building(true);
    let w = &mut g.world;
    let (seen, ids) = observe(&View::new(w, ME), AiDifficulty::Hard);
    let i = seen
        .icons
        .iter()
        .position(|t| t.state.is_some_and(|s| s.ready))
        .unwrap();
    let far = fixture::at(0, 0);
    let t = ids.icons[i];
    assert!(placement::place_type(w, t.index).to_tile);
    assert!(placement::explored(w, ME, t.index, far));
    assert!(!shroud::explored(w, ME, far));
    let extreme = CellXY::new(i32::MIN, i32::MAX);
    let clicks = [
        Intent::Place(i, far),
        Intent::Place(i, extreme),
        Intent::Move(0, extreme, false),
    ];
    assert!(orders::translate(w, ME, &ids, &[], &clicks).is_empty());

    // spec: S-0406 claims 2 and 5, S-0409 T1. Reveal the eight foundation
    // cells, leaving the cutout on the east edge of the rectangle dark.
    let reveal = |w: &mut glasnost_sim::world::World, x, y| {
        let p = glasnost_sim::world::Pos::centre(fixture::at(x, y), 0);
        shroud::area_reveal(w, ME, p, 1);
    };
    for (x, y) in [(-1, 0), (1, -2), (1, 2)] {
        reveal(w, x, y);
    }
    let top = placement::click_cell(w, t.index, far);
    let cells = placement::foundation_cells(w, t.index, top);
    assert_eq!(cells.len(), 8);
    assert!(cells.into_iter().all(|c| shroud::explored(w, ME, c)));
    assert!(!shroud::explored(w, ME, fixture::at(1, 0)));
    assert!(placement::place_legal(w, ME, t, top));
    assert!(placement::cell_test(
        w,
        t.index,
        top,
        &placement::Test::order(ME)
    ));
    let place = [Intent::Place(i, far)];
    assert!(orders::translate(w, ME, &ids, &[], &place).is_empty());
    reveal(w, 1, 0);
    assert_eq!(
        orders::translate(w, ME, &ids, &[], &place),
        [Order::Place {
            what: t,
            cell: Some(top)
        }]
    );
}

#[test]
fn named_mod_ais_run_distinct_programs_per_seat_and_preserve_legacy_hash() {
    use crate::scripts::{MOD_ID_BASE, ScriptState};
    use glasnost_sim::world::AiSeat;

    // 1. Legacy single lua::ID keeps the exact `{rules_hash}:lua:{hex}` format.
    let map = fixture::map();
    let legacy_prog = Program::compile("memory.tag = 'legacy'").unwrap();
    let mut legacy_game = match_with_lua(&map);
    legacy_game.set_lua_program(&legacy_prog).unwrap();
    assert!(
        legacy_game.replay().rules_hash.contains(":lua:")
            && !legacy_game.replay().rules_hash.contains(":luas:"),
        "{}",
        legacy_game.replay().rules_hash
    );

    // 2. Two AI seats running two distinct named Lua programs in the same match.
    let mut setup = fixture::setup(5);
    setup.ai = vec![
        AiSeat {
            script: MOD_ID_BASE,
            difficulty: AiDifficulty::Normal,
        },
        AiSeat {
            script: MOD_ID_BASE + 1,
            difficulty: AiDifficulty::Hard,
        },
    ];
    let rusher = Program::compile(
        "memory.role = 'rusher'; memory.n = (memory.n or 0) + 1; if memory.n == 2 then order.deploy(game.own[1]) end",
    )
    .unwrap();
    let turtle =
        Program::compile("memory.role = 'turtle'; memory.n = (memory.n or 0) + 10").unwrap();
    let other = Program::compile("memory.role = 'other'").unwrap();

    let mut g = Game::new(
        fixture::rules(),
        &map,
        "named-match",
        fixture::catalogue(),
        setup,
    )
    .unwrap();
    // Missing named AI #2 is rejected before touching any seat.
    assert!(
        g.set_lua_programs(None, std::slice::from_ref(&rusher))
            .is_err()
    );

    let named = [rusher.clone(), turtle.clone()];
    g.set_lua_programs(None, &named).unwrap();
    assert!(
        g.replay().rules_hash.contains(":luas:"),
        "{}",
        g.replay().rules_hash
    );
    let opening = Game::new(
        fixture::rules(),
        &map,
        "named-match",
        fixture::catalogue(),
        g.replay().setup.clone(),
    )
    .unwrap();
    let mut opening = opening;
    opening.set_lua_programs(None, &named).unwrap();

    for _ in 0..45 {
        g.step();
    }
    assert_eq!(g.lua_faults().next(), None);
    let mem = |game: &Game, seat: usize| match game.seats()[seat].script() {
        ScriptState::Lua(l) => l.memory.clone(),
        _ => panic!("expected Lua seat {seat}"),
    };
    assert_eq!(mem(&g, 0)["role"], Scalar::Text("rusher".into()));
    assert_eq!(mem(&g, 1)["role"], Scalar::Text("turtle".into()));
    assert_eq!(mem(&g, 0)["n"], Scalar::Int(3));
    assert_eq!(mem(&g, 1)["n"], Scalar::Int(30));

    // Save/load round trip via load_with_all_scripts and restore_snapshot.
    let (save, hash) = g.save_and_state_hash();
    let mut loaded = Game::load_with_all_scripts(
        &save,
        fixture::rules(),
        fixture::catalogue(),
        None,
        &named,
        &[],
    )
    .unwrap();
    assert_eq!(loaded.state_hash(), hash);
    let snapped = opening.restore_snapshot(&save).unwrap();
    assert_eq!(snapped.state_hash(), hash);

    // Mismatch rejection: wrong program, swapped order, missing program.
    assert!(
        Game::load_with_all_scripts(
            &save,
            fixture::rules(),
            fixture::catalogue(),
            None,
            &[],
            &[]
        )
        .is_err()
    );
    assert!(
        Game::load_with_all_scripts(
            &save,
            fixture::rules(),
            fixture::catalogue(),
            None,
            &[turtle.clone(), rusher.clone()],
            &[],
        )
        .is_err()
    );
    assert!(
        Game::load_with_all_scripts(
            &save,
            fixture::rules(),
            fixture::catalogue(),
            None,
            &[rusher.clone(), other.clone()],
            &[],
        )
        .is_err()
    );

    // Continue both original and loaded games and verify deterministic replay.
    for _ in 0..45 {
        g.step();
        loaded.step();
    }
    assert_eq!(loaded.state_hash(), g.state_hash());
    let replayed = Game::run_replay_with_all_scripts(
        g.replay(),
        fixture::rules(),
        &map,
        fixture::catalogue(),
        None,
        &named,
        &[],
        |_| {},
    )
    .unwrap();
    assert_eq!(replayed.state_hash(), g.state_hash());
    assert!(
        Game::run_replay_with_all_scripts(
            g.replay(),
            fixture::rules(),
            &map,
            fixture::catalogue(),
            None,
            &[turtle, rusher],
            &[],
            |_| {},
        )
        .is_err()
    );
}

#[test]
fn ai_role_overrides_scripted_role_and_lua_observation_labels() {
    use crate::scripted::{self, Role};
    use glasnost_rules::sim::AiRole;
    use glasnost_sim::econ::TypeRef;
    use glasnost_sim::rules::{FactoryKind, Kind};

    let mut rules = (*fixture::rules()).clone();
    // Verify baseline heuristic roles without ai_role using actual fixture types.
    let base_game = game();
    let mcv_idx = (0..rules.vehicles.len() as u32)
        .find(|&i| scripted::deploys_into_yard(&base_game.world, Kind::Vehicle, i))
        .expect("fixture has an MCV");
    let walker_idx = (0..rules.infantry.len() as u32)
        .find(|&i| {
            scripted::role_of(
                &base_game.world,
                TypeRef {
                    kind: Kind::Infantry,
                    index: i,
                },
            ) == Some(Role::Army)
        })
        .expect("fixture has armed infantry");
    let yard_idx = (0..rules.buildings.len() as u32)
        .find(|&i| {
            scripted::role_of(
                &base_game.world,
                TypeRef {
                    kind: Kind::Building,
                    index: i,
                },
            ) == Some(Role::Yard)
        })
        .expect("fixture has a yard");
    let mcv_ref = TypeRef {
        kind: Kind::Vehicle,
        index: mcv_idx,
    };
    let walker_ref = TypeRef {
        kind: Kind::Infantry,
        index: walker_idx,
    };
    let yard_ref = TypeRef {
        kind: Kind::Building,
        index: yard_idx,
    };
    assert_eq!(scripted::role_of(&base_game.world, mcv_ref), None);
    assert_eq!(
        scripted::role_of(&base_game.world, walker_ref),
        Some(Role::Army)
    );
    assert_eq!(
        scripted::role_of(&base_game.world, yard_ref),
        Some(Role::Yard)
    );
    let (base_snap, _) = observe(&View::new(&base_game.world, ME), AiDifficulty::Normal);
    assert!(base_snap.own.iter().any(|p| p.label.role == "mcv"));

    // Override MCV -> other, WALKER -> other, CONYARD -> power.
    rules.vehicles[mcv_idx as usize].raw.ai_role = Some(AiRole::Other);
    rules.infantry[walker_idx as usize].raw.ai_role = Some(AiRole::Other);
    rules.buildings[yard_idx as usize].raw.ai_role = Some(AiRole::Power);
    let g_other = Game::new(
        Arc::new(rules.clone()),
        &fixture::map(),
        "ai-role-test",
        fixture::catalogue(),
        fixture::setup(5),
    )
    .unwrap();
    assert_eq!(scripted::role_of(&g_other.world, mcv_ref), None);
    assert_eq!(scripted::role_of(&g_other.world, walker_ref), None);
    assert_eq!(
        scripted::role_of(&g_other.world, yard_ref),
        Some(Role::Power)
    );
    let (other_snap, _) = observe(&View::new(&g_other.world, ME), AiDifficulty::Normal);
    assert!(other_snap.own.iter().all(|p| p.label.role == "other"));

    // Valid same-kind building overrides apply to both role_of and Lua observation labels.
    let building_cases = [
        (AiRole::Yard, Some(Role::Yard), "yard"),
        (AiRole::Power, Some(Role::Power), "power"),
        (AiRole::Refinery, Some(Role::Refinery), "refinery"),
        (
            AiRole::Barracks,
            Some(Role::Factory(FactoryKind::Infantry)),
            "barracks",
        ),
        (
            AiRole::Factory,
            Some(Role::Factory(FactoryKind::Vehicle)),
            "factory",
        ),
        (AiRole::Other, None, "other"),
    ];
    for (hint, expected_role, expected_label) in building_cases {
        rules.buildings[yard_idx as usize].raw.ai_role = Some(hint);
        let mut g_case = Game::new(
            Arc::new(rules.clone()),
            &fixture::map(),
            "ai-role-bldg",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .unwrap();
        let home = g_case.world.objects.values().next().unwrap().pos.cell();
        let yard_name = g_case.world.rules().buildings[yard_idx as usize]
            .name
            .clone();
        glasnost_sim::testkit::spawn(&mut g_case.world, Kind::Building, &yard_name, 0, home, 0);
        assert_eq!(scripted::role_of(&g_case.world, yard_ref), expected_role);
        let (snap, _) = observe(&View::new(&g_case.world, ME), AiDifficulty::Normal);
        assert!(
            snap.own
                .iter()
                .any(|p| p.label.kind == "building" && p.label.role == expected_label),
            "expected building {expected_label} in {:?}",
            snap.own
        );
    }

    // Valid same-kind unit overrides apply to both role_of and Lua observation labels.
    let unit_cases = [
        (AiRole::Mcv, None, "mcv"),
        (AiRole::Harvester, Some(Role::Harvester), "harvester"),
        (AiRole::Army, Some(Role::Army), "army"),
        (AiRole::Other, None, "other"),
    ];
    for (hint, expected_role, expected_label) in unit_cases {
        rules.vehicles[mcv_idx as usize].raw.ai_role = Some(hint);
        let g_case = Game::new(
            Arc::new(rules.clone()),
            &fixture::map(),
            "ai-role-unit",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .unwrap();
        assert_eq!(scripted::role_of(&g_case.world, mcv_ref), expected_role);
        let (snap, _) = observe(&View::new(&g_case.world, ME), AiDifficulty::Normal);
        assert!(
            snap.own
                .iter()
                .any(|p| p.label.kind == "vehicle" && p.label.role == expected_label),
            "expected vehicle {expected_label} in {:?}",
            snap.own
        );
    }

    // Defensive gating: if cross-kind hints bypass rules validation, scripted role_of
    // returns None and Lua observation falls back to "other".
    for bad_building_hint in [AiRole::Mcv, AiRole::Harvester, AiRole::Army] {
        rules.buildings[yard_idx as usize].raw.ai_role = Some(bad_building_hint);
        let mut g_bad = Game::new(
            Arc::new(rules.clone()),
            &fixture::map(),
            "ai-role-bad-bldg",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .unwrap();
        let home = g_bad.world.objects.values().next().unwrap().pos.cell();
        let yard_name = g_bad.world.rules().buildings[yard_idx as usize]
            .name
            .clone();
        glasnost_sim::testkit::spawn(&mut g_bad.world, Kind::Building, &yard_name, 0, home, 0);
        assert_eq!(scripted::role_of(&g_bad.world, yard_ref), None);
        let (snap, _) = observe(&View::new(&g_bad.world, ME), AiDifficulty::Normal);
        assert!(
            snap.own
                .iter()
                .any(|p| p.label.kind == "building" && p.label.role == "other"),
            "cross-kind building hint {bad_building_hint:?} must label as other: {:?}",
            snap.own
        );
    }
    for bad_unit_hint in [
        AiRole::Yard,
        AiRole::Power,
        AiRole::Refinery,
        AiRole::Barracks,
        AiRole::Factory,
    ] {
        rules.vehicles[mcv_idx as usize].raw.ai_role = Some(bad_unit_hint);
        let g_bad = Game::new(
            Arc::new(rules.clone()),
            &fixture::map(),
            "ai-role-bad-unit",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .unwrap();
        assert_eq!(scripted::role_of(&g_bad.world, mcv_ref), None);
        let (snap, _) = observe(&View::new(&g_bad.world, ME), AiDifficulty::Normal);
        assert!(
            snap.own
                .iter()
                .any(|p| p.label.kind == "vehicle" && p.label.role == "other"),
            "cross-kind unit hint {bad_unit_hint:?} must label as other: {:?}",
            snap.own
        );
    }

    // Verify WALKER with AiRole::Mcv gets Lua role "mcv" when spawned on map.
    rules.infantry[walker_idx as usize].raw.ai_role = Some(AiRole::Mcv);
    let mut g_mcv = Game::new(
        Arc::new(rules),
        &fixture::map(),
        "ai-role-mcv",
        fixture::catalogue(),
        fixture::setup(5),
    )
    .unwrap();
    let home = g_mcv.world.objects.values().next().unwrap().pos.cell();
    let walker_name = g_mcv.world.rules().infantry[walker_idx as usize]
        .name
        .clone();
    glasnost_sim::testkit::spawn(&mut g_mcv.world, Kind::Infantry, &walker_name, 0, home, 0);
    assert_eq!(scripted::role_of(&g_mcv.world, walker_ref), None);
    let (snap, _) = observe(&View::new(&g_mcv.world, ME), AiDifficulty::Normal);
    assert!(
        snap.own
            .iter()
            .any(|p| p.label.kind == "infantry" && p.label.role == "mcv"),
        "{:?}",
        snap.own
    );
}

#[test]
fn unbound_named_mod_ai_seats_fail_closed_across_restore_and_replay() {
    use crate::scripts::MOD_ID_BASE;
    use glasnost_sim::world::AiSeat;

    let map = fixture::map();
    let mut setup = fixture::setup(5);
    setup.ai = vec![
        AiSeat {
            script: MOD_ID_BASE,
            difficulty: AiDifficulty::Normal,
        },
        AiSeat {
            script: crate::lua::ID,
            difficulty: AiDifficulty::Normal,
        },
    ];
    let named_prog = Program::compile("memory.bound = 1").unwrap();

    // Local game with a named mod AI seat starts unbound.
    let mut unbound = Game::new(
        fixture::rules(),
        &map,
        "unbound-local",
        fixture::catalogue(),
        setup.clone(),
    )
    .unwrap();
    assert!(unbound.has_unbound_named_ai());
    assert!(unbound.seats()[0].is_unbound_named());
    assert!(!unbound.seats()[1].is_unbound_named());

    // Even if a save or replay is taken from an unbound game, every restore
    // and replay path rejects it cleanly.
    let save = unbound.save();
    assert!(unbound.restore_snapshot(&save).is_err());
    assert!(Game::load(&save, fixture::rules(), fixture::catalogue()).is_err());
    assert!(
        Game::load_with_all_scripts(
            &save,
            fixture::rules(),
            fixture::catalogue(),
            None,
            &[],
            &[]
        )
        .is_err()
    );
    assert!(
        Game::run_replay(
            unbound.replay(),
            fixture::rules(),
            &map,
            fixture::catalogue(),
            |_| {},
        )
        .is_err()
    );

    // Binding the named program clears the unbound flag and allows snapshot restore.
    unbound
        .set_lua_programs(None, std::slice::from_ref(&named_prog))
        .unwrap();
    assert!(!unbound.has_unbound_named_ai());
    let bound_save = unbound.save();
    let restored = unbound.restore_snapshot(&bound_save).unwrap();
    assert!(!restored.has_unbound_named_ai());

    // An unbound opening game still refuses to restore even a bound save.
    let unbound_opening = Game::new(
        fixture::rules(),
        &map,
        "unbound-local",
        fixture::catalogue(),
        setup.clone(),
    )
    .unwrap();
    assert!(unbound_opening.has_unbound_named_ai());
    assert!(unbound_opening.restore_snapshot(&bound_save).is_err());

    // Network game: unbound named AI seat fails restore_room until explicitly bound.
    let mut net_setup = setup;
    net_setup.skirmish.network = true;
    let mut net_game = Game::new(
        fixture::rules(),
        &map,
        "unbound-net",
        fixture::catalogue(),
        net_setup,
    )
    .unwrap();
    assert!(net_game.has_unbound_named_ai());
    let net_unbound_save = net_game.save();
    assert!(
        net_game
            .restore_room(&net_unbound_save, fixture::catalogue())
            .is_err()
    );
    net_game
        .install_room_scripts_with_named(None, std::slice::from_ref(&named_prog), &[])
        .unwrap();
    assert!(!net_game.has_unbound_named_ai());
    let net_bound_save = net_game.save();
    let net_restored = net_game
        .restore_room(&net_bound_save, fixture::catalogue())
        .unwrap();
    assert!(!net_restored.has_unbound_named_ai());
}

#[test]
fn ai_game_log_is_bounded_sanitized_non_hashed_and_preserves_order_budget() {
    use glasnost_sim::world::AiSeat;

    // 1. Direct VM test: scalars, sanitization, length cap, entry cap, no order budget impact.
    let g = game();
    let (s, _) = observe(&View::new(&g.world, ME), AiDifficulty::Hard);
    let src = r#"
        game.log("hello\n\t\x1b[31mworld")
        game.log(42)
        game.log(true)
        game.log(false)
        game.log(nil)
        game.log(string_missing)
        local long = "abcdefghij"
        for i in range(1, 5) do long = long .. long end
        game.log(long)
        for i in range(1, 50) do
            game.log("extra-" .. i)
        end
        for i in range(1, 64) do
            order.stop(game.own[1])
        end
    "#;
    let (intents, _, logs) = super::vm::decide_with_logs(
        &Program::compile(src).unwrap(),
        &Summary::new(&fixture::map()),
        &s,
        &Memory::new(),
    )
    .unwrap();
    assert_eq!(intents.len(), 64, "logging must not consume order budget");
    assert_eq!(logs.len(), crate::lua_host::MAX_LOGS);
    assert_eq!(logs[0], "hello[31mworld");
    assert_eq!(logs[1], "42");
    assert_eq!(logs[2], "true");
    assert_eq!(logs[3], "false");
    assert_eq!(logs[4], "nil");
    assert_eq!(logs[5], "nil");
    assert_eq!(logs[6].len(), crate::lua_host::MAX_LOG_BYTES);
    assert!(
        logs.iter()
            .all(|l| l.bytes().all(|b| (0x20..=0x7E).contains(&b)))
    );

    // 2. Full Game run: logging never enters world state_hash, save, or Game::state_hash.
    let mut setup = fixture::setup(7);
    setup.ai = vec![
        AiSeat {
            script: ID,
            ..AiSeat::DEFAULT
        },
        AiSeat::DEFAULT,
    ];
    let with_log = Program::compile(
        "game.log('tick=' .. game.tick) if game.own[1] then order.stop(game.own[1]) end",
    )
    .unwrap();
    let without_log = Program::compile("if game.own[1] then order.stop(game.own[1]) end").unwrap();

    let mut a = Game::new(
        fixture::rules(),
        &fixture::map(),
        "log-a",
        fixture::catalogue(),
        setup.clone(),
    )
    .unwrap();
    a.set_lua_program(&with_log).unwrap();

    let mut b = Game::new(
        fixture::rules(),
        &fixture::map(),
        "log-b",
        fixture::catalogue(),
        setup.clone(),
    )
    .unwrap();
    b.set_lua_program(&without_log).unwrap();

    // Same script, drained vs undrained: identical Game::state_hash and save bytes.
    let mut c = Game::new(
        fixture::rules(),
        &fixture::map(),
        "log-a",
        fixture::catalogue(),
        setup,
    )
    .unwrap();
    c.set_lua_program(&with_log).unwrap();

    for _ in 0..30 {
        a.step();
        b.step();
        c.step();
    }
    let drained = a.take_ai_logs();
    assert!(!drained.is_empty(), "AI logs should be captured");
    assert!(
        drained
            .iter()
            .all(|(h, msg)| *h == ME && msg.starts_with("tick="))
    );
    assert!(a.take_ai_logs().is_empty(), "take_ai_logs drains buffer");

    // World hash matches the silent script bit-for-bit.
    assert_eq!(
        glasnost_sim::save::state_hash(&a.world),
        glasnost_sim::save::state_hash(&b.world)
    );
    // Drained vs undrained Game::state_hash and save bytes are bit-identical.
    assert_eq!(a.state_hash(), c.state_hash());
    assert_eq!(a.save(), c.save());
}

#[test]
fn linked_strategy_initializes_once_per_decision_and_rolls_back_one_seat() {
    let entry = "local a = require('lib')
        if a ~= require('lib') or a.count ~= 0 then missing() end
        a.count = 1";
    let module = "memory.n = (memory.n or 0) + 1
        game.log(memory.n)
        if game.difficulty == 'easy' and memory.n == 3 then
            order.deploy(game.own[1])
            missing()
        end
        return {count = 0}";
    let compile = |text| Program::compile_linked(&crate::lua_host::test_plan(entry, text)).unwrap();
    let program = compile(module);
    let changed = compile(&format!("{module}\n-- revision"));
    assert_ne!(program.digest(), changed.digest());
    assert_ne!(program.digest(), Program::compile(entry).unwrap().digest());

    let mut setup = fixture::setup(5);
    setup.ai = [AiDifficulty::Easy, AiDifficulty::Hard]
        .map(|difficulty| glasnost_sim::world::AiSeat {
            script: ID,
            difficulty,
        })
        .to_vec();
    let mut g = Game::new(
        fixture::rules(),
        &fixture::map(),
        "test",
        fixture::catalogue(),
        setup,
    )
    .unwrap();
    g.set_lua_program(&program).unwrap();
    for _ in 0..90 {
        g.step_observing(|w| assert!(w.houses[0].pending.is_empty()));
    }
    assert_eq!(
        g.lua_fault_location(ME).as_deref(),
        Some("base:helper line 5")
    );
    assert_eq!(g.lua_fault_location(HouseId(1)), None);
    assert_eq!(g.lua_faults().count(), 1);
    let logs = g.take_ai_logs();
    for (seat, count) in g.seats().iter().zip([2, 6]) {
        let crate::scripts::ScriptState::Lua(lua) = seat.script() else {
            panic!()
        };
        assert_eq!(lua.memory["n"], Scalar::Int(count));
        let lines: Vec<_> = logs
            .iter()
            .filter(|(h, _)| *h == seat.house())
            .map(|(_, line)| line.clone())
            .collect();
        assert_eq!(
            lines,
            (1..=count).map(|n| n.to_string()).collect::<Vec<_>>()
        );
    }
    let bytes = g.save();
    let load = |p| Game::load_with_lua(&bytes, fixture::rules(), fixture::catalogue(), Some(p));
    assert!(load(&changed).is_err());
    let restored = load(&program).unwrap();
    assert_eq!(restored.state_hash(), g.state_hash());
    assert_eq!(restored.lua_fault_location(ME), g.lua_fault_location(ME));
}

#[test]
fn linked_strategy_reports_loader_reentry_without_a_generated_line() {
    let plan = crate::lua_host::test_plan(
        "function again() return require('lib') end again()",
        "again()",
    );
    let mut g = match_with_lua(&fixture::map());
    g.set_lua_program(&Program::compile_linked(&plan).unwrap())
        .unwrap();
    for _ in 0..20 {
        g.step();
    }
    assert!(matches!(
        g.lua_faults().next(),
        Some((ME, Fault::Runtime(Some(_))))
    ));
    assert_eq!(g.lua_fault_location(ME).as_deref(), Some("module loader"));
}

#[test]
fn linked_strategy_has_one_fuel_heap_order_and_memory_budget() {
    let g = game();
    let (snapshot, _) = observe(&View::new(&g.world, ME), AiDifficulty::Hard);
    let map = Summary::new(&fixture::map());
    let run_linked = |before: &str, module: &str| {
        let entry = format!("{before}\nrequire('lib')");
        let plan = crate::lua_host::test_plan(&entry, module);
        decide(
            &Program::compile_linked(&plan).unwrap(),
            &map,
            &snapshot,
            &Memory::new(),
        )
    };
    let work = "local i = 0 while i < 30000 do i = i + 1 end";
    // Retain distinct strings below the individual string limit. Each
    // batch uses just under 5 MiB, together above the 8 MiB heap.
    let objects = format!(
        "local t = {{}} held = held or t
        local prefix = '{}' local i = 0 while i < 320 do
            i = i + 1 t[i] = prefix .. (i .. (held == t and 'a' or 'b'))
        end",
        "x".repeat(15 * 1024)
    );
    let orders = "for i in range(1, 33) do order.stop(game.own[1]) end";
    for (part, fault) in [
        (work, Fault::Fuel),
        (objects.as_str(), Fault::Memory),
        (orders, Fault::TooMany),
    ] {
        assert!(run_linked("", part).is_ok(), "{part}");
        assert_eq!(run_linked(part, part), Err(fault), "{part}");
    }
    assert_eq!(
        run_linked(
            "memory.first = true",
            "for i in range(1, 64) do memory['v' .. i] = true end"
        ),
        Err(Fault::State)
    );
}
