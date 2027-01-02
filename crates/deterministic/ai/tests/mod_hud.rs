//! Integration tests for declarative mod HUD widgets, world-space indicators,
//! choice card lifecycle, VM bounds, and save/replay/checkpoint/room parity (#634).

use std::collections::BTreeMap;
use std::sync::Arc;

use glasnost_ai::fixture;
use glasnost_ai::game::Game;
use glasnost_ai::gameplay::{API_VERSION, Fault, Program, ProgramOptions, VERSION};
use glasnost_lua::{LinkPlan, Module, Unit};
use glasnost_rules::mod_actions::{
    Action, ActionKind, Cost, Effect, ModActions, Resource, TargetKind,
};
use glasnost_rules::sim::{UpgradeEffect, UpgradeOffer, Upgrades};
use glasnost_sim::mod_actions::{ModTarget, choice_status, order, resource, status};
use glasnost_sim::mod_hud::{self, ColorToken, IconToken, Key, ObjectiveStatus, RecordKind, Scope};
use glasnost_sim::mod_options::{Entry, ModOptions, Value};
use glasnost_sim::orders;
use glasnost_sim::rules::SimRules;
use glasnost_sim::save::Replay;
use glasnost_sim::tick::ticks_run;
use glasnost_sim::world::HouseId;

const PLAYER0: HouseId = HouseId(0); // nocite: synthetic issuer
const PLAYER1: HouseId = HouseId(1); // nocite: synthetic opponent
const SEED: u32 = 634; // nocite: synthetic skirmish seed

fn hud_opts() -> ProgramOptions {
    ProgramOptions {
        hud: true,
        ..Default::default()
    }
}

fn make_action(id: &str, choice_only: bool, cost: Option<Cost>, effect: Effect) -> Action {
    Action {
        id: id.into(),
        label: id.into(),
        tooltip: None,
        icon: None,
        hotkey: None,
        choice_only,
        kind: ActionKind::Ability,
        actors: vec![],
        requires: vec![],
        exclusive_group: None,
        cost,
        cooldown_ticks: 0,
        charges: None,
        target: TargetKind::None,
        relation: None,
        range: None,
        effect,
    }
}

fn hud_rules(with_upgrades: bool) -> Arc<SimRules> {
    let mut r = fixture::ruleset();
    r.sim.general.mod_actions = Some(ModActions {
        xp_per_kill: None,
        actions: vec![
            // 0: ordinary non-choice global ability
            make_action("pulse", false, None, Effect::Custom),
            // 1: choice_only custom perk A
            make_action("perk_a", true, None, Effect::Custom),
            // 2: choice_only custom perk B
            make_action(
                "perk_b",
                true,
                Some(Cost::Resource {
                    id: "tokens".into(),
                    amount: 5,
                }),
                Effect::Custom,
            ),
            // 3: choice_only native grant perk C
            make_action(
                "perk_c",
                true,
                None,
                Effect::Grant {
                    id: "tokens".into(),
                    amount: 10,
                },
            ),
            // 4: choice_only perk D
            make_action("perk_d", true, None, Effect::Custom),
            // 5: choice_only perk E (for >4 options test)
            make_action("perk_e", true, None, Effect::Custom),
        ],
        resources: vec![Resource {
            id: "tokens".into(),
            label: "Tokens".into(),
            initial: 20,
            cap: 100,
            per_enemy_kill: 0,
        }],
    });
    if with_upgrades {
        r.sim.general.upgrades = Some(Upgrades {
            xp_per_kill: 10,
            tanks: vec!["CART".into()],
            offers: vec![UpgradeOffer {
                effect: UpgradeEffect::TankSpeed,
                cost: 10,
                percent: 15,
            }],
        });
    }
    Arc::new(SimRules::new(&r, "synthetic-mod-hud"))
}

/// Rules with only native-effect actions (no `Effect::Custom`) so scripts without
/// a `mod_action` subscription can still be installed and tested against choice gates.
fn native_choice_rules() -> Arc<SimRules> {
    let mut r = fixture::ruleset();
    let grant = || Effect::Grant {
        id: "tokens".into(),
        amount: 5,
    };
    r.sim.general.mod_actions = Some(ModActions {
        xp_per_kill: None,
        actions: vec![
            make_action("pulse", false, None, grant()),
            make_action("perk_a", true, None, grant()),
            make_action("perk_b", true, None, grant()),
            make_action("perk_c", true, None, grant()),
            make_action("perk_d", true, None, grant()),
            make_action("perk_e", true, None, grant()),
        ],
        resources: vec![Resource {
            id: "tokens".into(),
            label: "Tokens".into(),
            initial: 20,
            cap: 100,
            per_enemy_kill: 0,
        }],
    });
    Arc::new(SimRules::new(&r, "synthetic-mod-hud-native"))
}

fn new_game(rules: Arc<SimRules>, network: bool) -> Game {
    let mut setup = fixture::setup(SEED);
    for h in &mut setup.houses {
        h.ai = false;
    }
    setup.skirmish.network = network;
    Game::new(
        rules,
        &fixture::map(),
        "hud-arena",
        fixture::catalogue(),
        setup,
    )
    .unwrap()
}

fn start_with_scripts(rules: Arc<SimRules>, network: bool, scripts: &[Program]) -> Game {
    let mut g = new_game(rules, network);
    if network {
        g.install_room_scripts(None, scripts).unwrap();
    } else {
        g.set_gameplay_scripts(scripts).unwrap();
    }
    g
}

// nocite: design: #634 all 10 widget kinds, namespaces, updates, clear, fault retirement
#[test]
fn all_ten_hud_kinds_updates_removals_clear_namespaces_and_fault_retirement() {
    let cell = fixture::at(0, 0);
    let src_a = format!(
        r#"
        local t = game.tick
        if t == 0 then
            local u = game.units[1]
            game.hud.set("obj", {{ kind = "objective", scope = "public", label = "Hold Center", status = "active" }})
            game.hud.set("score", {{ kind = "score", scope = "public", label = "Allies", value = 25, cap = 100, house = 0, color = "good" }})
            game.hud.set("res", {{ kind = "resource", scope = 0, label = "Fuel", icon = "crate", value = 40, cap = 80, color = "accent" }})
            game.hud.set("tmr", {{ kind = "timer", scope = "public", label = "Next Wave", ticks = 10, color = "warning" }})
            game.hud.set("chc", {{ kind = "choice", scope = 0, label = "Pick Bonus", ticks = 20, options = {{ "perk_a", "perk_b" }} }})
            game.hud.set("rng", {{ kind = "ring", scope = "public", x = {x}, y = {y}, radius = 4, color = "danger", progress = 50 }})
            game.hud.set("bdg", {{ kind = "badge", scope = "public", unit = u, icon = "star", pips = 3, color = "accent" }})
            game.hud.set("bar", {{ kind = "bar", scope = 0, unit = u, value = 70, cap = 100, color = "good" }})
            game.hud.set("mrk", {{ kind = "marker", scope = "public", x = {x}, y = {y}, icon = "flag" }})
            game.hud.set("png", {{ kind = "ping", scope = "public", x = {x}, y = {y}, icon = "alert", ticks = 5, color = "danger" }})
            game.hud.set("shared", {{ kind = "objective", scope = "public", label = "Pub1 Shared", status = "active" }})
            game.hud.remove("missing_key")
        elseif t == 2 then
            -- Replace kind & scope in place, remove one record
            game.hud.set("obj", {{ kind = "objective", scope = "public", label = "Hold Center", status = "complete" }})
            game.hud.set("mrk", {{ kind = "timer", scope = 1, label = "Replaced Kind", ticks = 3 }})
            game.hud.remove("score")
        elseif t == 3 then
            -- Clear own namespace only
            game.hud.clear()
            game.hud.set("after_clear", {{ kind = "objective", scope = "public", label = "Fresh Start", status = "active" }})
        elseif t == 4 then
            -- Fault on tick 4: batch rolls back and publisher 0 records retire immediately
            memory.should_rollback = 99
            game.hud.set("bad", {{ kind = "objective", scope = "public", label = "   ", status = "active" }})
        end
        "#,
        x = cell.x,
        y = cell.y,
    );
    let src_b = r#"
        if game.tick == 0 then
            game.hud.set("shared", { kind = "objective", scope = "public", label = "Pub2 Shared", status = "failed" })
        end
    "#;
    let prog_a =
        Program::compile_with(&src_a, &["start", "mod_action"], Some(1), true, hud_opts()).unwrap();
    let prog_b = Program::compile_with(src_b, &["start"], None, false, hud_opts()).unwrap();
    let non_hud = Program::compile("memory.x = 1", &["start"], None, false).unwrap();

    // Verify pregame rebind from HUD to non-HUD clears world.mod_hud cleanly (HUD-only rules).
    let mut rebind_g = new_game(fixture::rules(), false);
    rebind_g
        .set_gameplay_scripts(std::slice::from_ref(&prog_b))
        .unwrap();
    assert!(rebind_g.world.mod_hud.is_some());
    rebind_g.set_gameplay_scripts(&[non_hud]).unwrap();
    assert!(rebind_g.world.mod_hud.is_none());

    // Now install both HUD scripts on action-enabled rules.
    let mut g = start_with_scripts(hud_rules(false), false, &[prog_a, prog_b]);
    let hud0 = g.world.mod_hud.as_deref().unwrap();
    assert_eq!(hud0.eligible_mask, 0b11);
    assert_eq!(hud0.active_mask, 0b11);
    assert_eq!(hud0.subscriber_mask, 0b01);
    assert_eq!(hud0.last_offer_id, 0);
    assert!(hud0.records.is_empty());

    // Step 1: start runs (opening step skips aging); after_tick(t == 1) is a no-op.
    g.step();
    assert_eq!(ticks_run(&g.world), 1);
    assert_eq!(g.gameplay_faults().next(), None);
    let hud = g.world.mod_hud.as_deref().unwrap();
    assert_eq!(hud.last_offer_id, 1);
    assert_eq!(hud.records.len(), 12); // 11 from pub 0 + 1 from pub 1
    // Check #631 read-only objectives iterator in canonical (publisher, id) order.
    let objs: Vec<_> = mod_hud::objectives(&g.world)
        .map(|(k, s, o)| (k.publisher, k.id.as_str(), s, o.label.as_str(), o.status))
        .collect();
    assert_eq!(
        objs,
        vec![
            (
                0,
                "obj",
                Scope::Public,
                "Hold Center",
                ObjectiveStatus::Active
            ),
            (
                0,
                "shared",
                Scope::Public,
                "Pub1 Shared",
                ObjectiveStatus::Active
            ),
            (
                1,
                "shared",
                Scope::Public,
                "Pub2 Shared",
                ObjectiveStatus::Failed
            ),
        ]
    );
    let mrk = &hud.records[&Key {
        publisher: 0,
        id: "mrk".into(),
    }];
    assert_eq!(
        mrk.kind,
        RecordKind::Marker {
            cell,
            icon: IconToken::Flag,
            color: ColorToken::Neutral,
        }
    );
    let rng = &hud.records[&Key {
        publisher: 0,
        id: "rng".into(),
    }];
    assert_eq!(
        rng.kind,
        RecordKind::Ring {
            cell,
            radius: 4,
            color: ColorToken::Danger,
            progress: Some(50),
        }
    );

    // Step 2: after_tick(t == 2) replaces obj & mrk (changing kind and scope) and removes score.
    g.step();
    assert_eq!(g.gameplay_faults().next(), None);
    let hud = g.world.mod_hud.as_deref().unwrap();
    assert_eq!(
        hud.records[&Key {
            publisher: 0,
            id: "obj".into()
        }]
            .kind,
        RecordKind::Objective(mod_hud::Objective {
            label: "Hold Center".into(),
            status: ObjectiveStatus::Complete,
        })
    );
    assert!(!hud.records.contains_key(&Key {
        publisher: 0,
        id: "score".into()
    }));
    let replaced = &hud.records[&Key {
        publisher: 0,
        id: "mrk".into(),
    }];
    assert_eq!(replaced.scope, Scope::House(PLAYER1));
    assert!(matches!(
        replaced.kind,
        RecordKind::Timer { remaining: 3, .. }
    ));

    // Step 3: after_tick(t == 3) clears pub 0 namespace and sets after_clear; pub 1 untouched.
    g.step();
    assert_eq!(g.gameplay_faults().next(), None);
    let hud = g.world.mod_hud.as_deref().unwrap();
    assert_eq!(hud.records.len(), 2);
    assert!(hud.records.contains_key(&Key {
        publisher: 0,
        id: "after_clear".into()
    }));
    assert!(hud.records.contains_key(&Key {
        publisher: 1,
        id: "shared".into()
    }));
    assert_eq!(hud.last_offer_id, 1); // retained after clear

    // Step 4: after_tick(t == 4) faults pub 0 -> batch rolls back and pub 0 records retire.
    g.step();
    assert_eq!(
        g.gameplay_faults().collect::<Vec<_>>(),
        vec![(1, 4, Fault::Value)]
    );
    let hud = g.world.mod_hud.as_deref().unwrap();
    assert_eq!(hud.eligible_mask, 0b11);
    assert_eq!(hud.active_mask, 0b10); // pub 0 dropped, pub 1 still active
    assert_eq!(hud.last_offer_id, 1); // retained after fault
    assert_eq!(hud.records.len(), 1);
    assert!(hud.records.contains_key(&Key {
        publisher: 1,
        id: "shared".into()
    }));
}

// nocite: design: #634 choice_is_mine, choice_publisher, choice_key with identical scripts in both orders
#[test]
fn choice_is_mine_publisher_and_key_with_identical_scripts_in_both_orders() {
    let identical_src = r#"
        for _, e in ipairs(game.events) do
            if e.kind == "start" then
                game.hud.set("perk", {
                    kind = "choice",
                    scope = "public",
                    label = "Identical Perk",
                    ticks = 10,
                    options = { "perk_a", "perk_d" },
                })
            elseif e.kind == "mod_action" then
                memory.seen = (memory.seen or 0) + 1
                if e.choice_key ~= "perk" then missing() end
                if e.target_kind ~= "none" or e.source_id or e.target_id or e.x or e.y then
                    missing()
                end
                if e.choice_is_mine then
                    memory.mine = (memory.mine or 0) + 1
                    memory.my_pub = e.choice_publisher
                    house.add_credits(e.house, 100 * e.choice_publisher)
                end
            end
        end
    "#;
    let p_a = Program::compile_with(
        identical_src,
        &["start", "mod_action"],
        None,
        false,
        hud_opts(),
    )
    .unwrap();
    let p_b = Program::compile_with(
        &format!("-- sibling\n{identical_src}"),
        &["start", "mod_action"],
        None,
        false,
        hud_opts(),
    )
    .unwrap();

    for (network, scripts) in [
        (false, [p_a.clone(), p_a.clone()]),
        (true, [p_a.clone(), p_b.clone()]),
        (true, [p_b, p_a]),
    ] {
        let rules = hud_rules(false);
        let mut host = start_with_scripts(rules.clone(), network, &scripts);
        let mut peer = start_with_scripts(rules.clone(), network, &scripts);
        host.world.orders_blocked_through = 0;
        peer.world.orders_blocked_through = 0;

        // Step 1: both scripts publish key "perk" -> offer_id 1 (pub 0) and offer_id 2 (pub 1).
        host.step();
        peer.step();
        assert_eq!(host.gameplay_faults().next(), None);
        assert_eq!(host.state_hash(), peer.state_hash());

        let offer1 = match &host.world.mod_hud.as_deref().unwrap().records[&Key {
            publisher: 0,
            id: "perk".into(),
        }]
            .kind
        {
            RecordKind::Choice(c) => c.offer_id,
            other => panic!("expected choice, got {other:?}"),
        };
        let offer2 = match &host.world.mod_hud.as_deref().unwrap().records[&Key {
            publisher: 1,
            id: "perk".into(),
        }]
            .kind
        {
            RecordKind::Choice(c) => c.offer_id,
            other => panic!("expected choice, got {other:?}"),
        };
        assert_eq!((offer1, offer2), (1, 2));

        // Choice-only actions are unavailable on the ordinary panel and reject ModTarget::None.
        assert_eq!(
            status(&host.world, PLAYER0, 1, None).reason,
            Some("Unavailable")
        );
        assert_eq!(choice_status(&host.world, PLAYER0, 1, offer1).reason, None);
        assert!(!host.issue(PLAYER0, order(1, None, ModTarget::None)));
        // Ordinary non-choice action rejects ModTarget::Choice.
        assert!(!host.issue(
            PLAYER0,
            order(0, None, ModTarget::Choice { offer_id: offer1 })
        ));

        // Claim offer 1 (owned by publisher 0 -> 1-based choice_publisher = 1 -> +100 credits).
        let credits_before = host.world.houses[0].credits;
        let pick1 = order(1, None, ModTarget::Choice { offer_id: offer1 });
        assert!(host.issue(PLAYER0, pick1.clone()));
        assert!(peer.issue(PLAYER0, pick1));
        host.step();
        peer.step();
        assert_eq!(host.gameplay_faults().next(), None);
        assert_eq!(host.world.houses[0].credits, credits_before + 100);
        assert_eq!(host.state_hash(), peer.state_hash());

        // Save/load or room rejoin between the two choice claims.
        let snap = host.save();
        peer = if network {
            peer.restore_room(&snap, fixture::catalogue()).unwrap()
        } else {
            Game::load_with_scripts(&snap, rules.clone(), fixture::catalogue(), None, &scripts)
                .unwrap()
        };
        assert_eq!(peer.state_hash(), host.state_hash());

        // Claim offer 2 (owned by publisher 1 -> 1-based choice_publisher = 2 -> +200 credits).
        let pick2 = order(4, None, ModTarget::Choice { offer_id: offer2 });
        assert!(host.issue(PLAYER0, pick2.clone()));
        assert!(peer.issue(PLAYER0, pick2));
        host.step();
        peer.step();
        assert_eq!(host.gameplay_faults().next(), None);
        assert_eq!(host.world.houses[0].credits, credits_before + 300);
        assert_eq!(host.state_hash(), peer.state_hash());

        let restored = host.restore_snapshot(&host.save()).unwrap();
        assert_eq!(restored.state_hash(), host.state_hash());
    }
}

// nocite: design: #634 opt-out digests preserved and hud infers v2
#[test]
fn opt_out_digests_preserved_and_hud_v2_gating() {
    let v1_default = Program::compile("memory.a = 1", &["start"], None, false).unwrap();
    let v1_explicit = Program::compile_with(
        "memory.a = 1",
        &["start"],
        None,
        false,
        ProgramOptions {
            api_version: Some(VERSION),
            hud: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(v1_default.digest(), v1_explicit.digest());
    assert!(!v1_default.hud());
    assert_eq!(v1_default.api_version(), VERSION);

    let v2_plain = Program::compile_with(
        "memory.a = 1",
        &["start"],
        None,
        false,
        ProgramOptions::v2(),
    )
    .unwrap();
    let v2_no_hud = Program::compile_with(
        "memory.a = 1",
        &["start"],
        None,
        false,
        ProgramOptions {
            api_version: Some(API_VERSION),
            hud: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(v2_plain.digest(), v2_no_hud.digest());

    let hud_inferred =
        Program::compile_with("memory.a = 1", &["start"], None, false, hud_opts()).unwrap();
    assert!(hud_inferred.hud());
    assert_eq!(hud_inferred.api_version(), API_VERSION);
    assert_ne!(hud_inferred.digest(), v2_plain.digest());

    // Explicit api_version 1 rejects hud: true.
    let err = Program::compile_with(
        "memory.a = 1",
        &["start"],
        None,
        false,
        ProgramOptions {
            api_version: Some(VERSION),
            hud: true,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(err.contains("api_version 1"), "{err}");

    // Non-HUD v2 script has no game.hud table.
    let check_absent = Program::compile_with(
        "if game.hud ~= nil then missing() end",
        &["start"],
        None,
        false,
        ProgramOptions::v2(),
    )
    .unwrap();
    let mut g = start_with_scripts(fixture::rules(), false, &[check_absent]);
    assert!(g.world.mod_hud.is_none());
    g.step();
    assert_eq!(g.gameplay_faults().next(), None);
}

// nocite: design: #634 + #636 linked Lua module inherits caller HUD capability, publisher, and budget
#[test]
fn linked_lua_module_inherits_hud_capability_publisher_and_budget() {
    let lib_unit = Unit::parse(
        r#"
        local M = {}
        function M.publish(key, text)
            game.hud.set(key, {
                kind = "objective",
                scope = "public",
                label = text,
                status = "active",
            })
        end
        function M.spam()
            for i in range(1, 65) do
                game.hud.set("k", {
                    kind = "objective",
                    scope = "public",
                    label = "Spam",
                    status = "active",
                })
            end
        end
        return M
        "#,
    )
    .unwrap();
    let entry_ok = Unit::parse(
        r#"
        local ui = require("hudlib")
        ui.publish("linked_obj", "From Linked Module")
        "#,
    )
    .unwrap();
    let entry_spam = Unit::parse(
        r#"
        local ui = require("hudlib")
        ui.spam()
        "#,
    )
    .unwrap();
    let empty = BTreeMap::new();
    let modules = [Module {
        name: "pkg:hudlib",
        unit: &lib_unit,
        bindings: &empty,
    }];
    let bindings = BTreeMap::from([("hudlib".to_owned(), 0usize)]);

    let plan_ok = LinkPlan::new(&entry_ok, &modules, &bindings).unwrap();
    let plan_spam = LinkPlan::new(&entry_spam, &modules, &bindings).unwrap();

    // Linked HUD script succeeds and publishes under its publisher index (0) on HUD-only world.
    let prog_ok = Program::compile_linked(&plan_ok, &["start"], None, false, hud_opts()).unwrap();
    assert!(prog_ok.hud());
    assert_eq!(prog_ok.api_version(), API_VERSION);
    let mut g = start_with_scripts(fixture::rules(), false, &[prog_ok]);
    g.step();
    assert_eq!(g.gameplay_faults().next(), None);
    let rec = &g.world.mod_hud.as_deref().unwrap().records[&Key {
        publisher: 0,
        id: "linked_obj".into(),
    }];
    assert_eq!(
        rec.kind,
        RecordKind::Objective(mod_hud::Objective {
            label: "From Linked Module".into(),
            status: ObjectiveStatus::Active,
        })
    );

    // Linked script WITHOUT hud: true fails at runtime because game.hud is nil.
    let prog_no_hud =
        Program::compile_linked(&plan_ok, &["start"], None, false, ProgramOptions::v2()).unwrap();
    let mut g_no = start_with_scripts(fixture::rules(), false, &[prog_no_hud]);
    g_no.step();
    assert!(matches!(
        g_no.gameplay_faults().next(),
        Some((1, 0, Fault::Vm(_)))
    ));

    // Linked module inherits the caller's 64 HUD command budget.
    let prog_spam =
        Program::compile_linked(&plan_spam, &["start"], None, false, hud_opts()).unwrap();
    let mut g_spam = start_with_scripts(fixture::rules(), false, &[prog_spam]);
    g_spam.step();
    assert_eq!(g_spam.gameplay_faults().next(), Some((1, 0, Fault::Budget)));
}

// spec: S-0201, S-0203, S-0213. Timing boundary contract is design #634.
#[test]
fn single_tick_start_and_post_tick_boundaries_for_choice_ping_and_timer() {
    let cell = fixture::at(0, 0);
    // Case A: published on `start` with ticks = 1.
    let start_src = format!(
        r#"
        for _, e in ipairs(game.events) do
            if e.kind == "start" then
                game.hud.set("t1", {{ kind = "timer", scope = "public", label = "One Tick", ticks = 1 }})
                game.hud.set("p1", {{ kind = "ping", scope = "public", x = {x}, y = {y}, icon = "alert", ticks = 1 }})
                game.hud.set("c1", {{ kind = "choice", scope = 0, label = "Act Now", ticks = 1, options = {{ "perk_a", "perk_c" }} }})
            elseif e.kind == "mod_action" and e.choice_is_mine then
                house.add_credits(e.house, 77)
            end
        end
        "#,
        x = cell.x,
        y = cell.y,
    );
    let start_prog = Program::compile_with(
        &start_src,
        &["start", "mod_action"],
        None,
        false,
        hud_opts(),
    )
    .unwrap();

    // Branch 1: select at boundary 1 -> succeeds at step 2.
    let mut g_pick = start_with_scripts(hud_rules(false), false, std::slice::from_ref(&start_prog));
    g_pick.world.orders_blocked_through = 0;
    assert!(g_pick.world.mod_hud.as_deref().unwrap().records.is_empty());
    assert!(!g_pick.issue(PLAYER0, order(1, None, ModTarget::Choice { offer_id: 1 })));

    g_pick.step();
    assert_eq!(ticks_run(&g_pick.world), 1);
    let hud = g_pick.world.mod_hud.as_deref().unwrap();
    assert!(matches!(
        hud.records[&Key {
            publisher: 0,
            id: "t1".into()
        }]
            .kind,
        RecordKind::Timer { remaining: 1, .. }
    ));
    assert!(matches!(
        hud.records[&Key {
            publisher: 0,
            id: "p1".into()
        }]
            .kind,
        RecordKind::Ping { remaining: 1, .. }
    ));
    assert!(matches!(
        hud.records[&Key {
            publisher: 0,
            id: "c1".into()
        }]
        .kind,
        RecordKind::Choice(ref c) if c.offer_id == 1 && c.remaining == 1
    ));
    let credits_before = g_pick.world.houses[0].credits;
    assert!(g_pick.issue(PLAYER0, order(1, None, ModTarget::Choice { offer_id: 1 })));
    g_pick.step();
    assert_eq!(ticks_run(&g_pick.world), 2);
    assert_eq!(g_pick.world.houses[0].credits, credits_before + 77);
    let hud = g_pick.world.mod_hud.as_deref().unwrap();
    assert!(!hud.records.contains_key(&Key {
        publisher: 0,
        id: "c1".into()
    }));
    assert!(!hud.records.contains_key(&Key {
        publisher: 0,
        id: "p1".into()
    }));
    assert!(matches!(
        hud.records[&Key {
            publisher: 0,
            id: "t1".into()
        }]
            .kind,
        RecordKind::Timer { remaining: 0, .. }
    ));

    // Branch 2: unselected at boundary 1 -> expires at boundary 2, timer stays at 0.
    let mut g_expire = start_with_scripts(hud_rules(false), false, &[start_prog]);
    g_expire.world.orders_blocked_through = 0;
    g_expire.step();
    g_expire.step();
    let hud = g_expire.world.mod_hud.as_deref().unwrap();
    assert!(!hud.records.contains_key(&Key {
        publisher: 0,
        id: "c1".into()
    }));
    assert!(!hud.records.contains_key(&Key {
        publisher: 0,
        id: "p1".into()
    }));
    assert!(matches!(
        hud.records[&Key {
            publisher: 0,
            id: "t1".into()
        }]
            .kind,
        RecordKind::Timer { remaining: 0, .. }
    ));
    assert!(!g_expire.issue(PLAYER0, order(1, None, ModTarget::Choice { offer_id: 1 })));

    // Case B: published post-tick (after_tick at tick 1) with ticks = 1.
    let post_src = format!(
        r#"
        for _, e in ipairs(game.events) do
            if e.kind == "timer" and game.tick == 1 then
                game.hud.set("pt", {{ kind = "timer", scope = "public", label = "Post Timer", ticks = 1 }})
                game.hud.set("pp", {{ kind = "ping", scope = "public", x = {x}, y = {y}, icon = "dot", ticks = 1 }})
                game.hud.set("pc", {{ kind = "choice", scope = 0, label = "Post Card", ticks = 1, options = {{ "perk_a", "perk_c" }} }})
            end
        end
        "#,
        x = cell.x,
        y = cell.y,
    );
    let post_prog =
        Program::compile_with(&post_src, &["mod_action"], Some(1), false, hud_opts()).unwrap();
    let mut g_post = start_with_scripts(hud_rules(false), false, &[post_prog]);
    g_post.world.orders_blocked_through = 0;
    g_post.step();
    assert_eq!(ticks_run(&g_post.world), 1);
    assert!(matches!(
        g_post.world.mod_hud.as_deref().unwrap().records[&Key {
            publisher: 0,
            id: "pc".into()
        }]
        .kind,
        RecordKind::Choice(ref c) if c.offer_id == 1 && c.remaining == 1
    ));
    // Native grant choice perk_c (action_id 3) grants +10 tokens when selected at boundary 1.
    assert!(g_post.issue(PLAYER0, order(3, None, ModTarget::Choice { offer_id: 1 })));
    g_post.step();
    assert_eq!(resource(&g_post.world, PLAYER0, "tokens"), Some(30));
    let hud = g_post.world.mod_hud.as_deref().unwrap();
    assert!(!hud.records.contains_key(&Key {
        publisher: 0,
        id: "pc".into()
    }));
    assert!(!hud.records.contains_key(&Key {
        publisher: 0,
        id: "pp".into()
    }));
    assert!(matches!(
        hud.records[&Key {
            publisher: 0,
            id: "pt".into()
        }]
            .kind,
        RecordKind::Timer { remaining: 0, .. }
    ));
}

// nocite: design: #634 outcome/defeat with concurrent choice and non-HUD unit despawn pruning
#[test]
fn same_batch_and_cross_publisher_outcome_and_defeat_prune_choices_without_faulting() {
    // 1. Same-batch declare_winner + choice + final objective + credits reward.
    let same_batch = Program::compile_with(
        r#"
        house.add_credits(0, 50)
        game.hud.set("final_obj", { kind = "objective", scope = "public", label = "Victory Achieved", status = "complete" })
        game.hud.set("late_choice", { kind = "choice", scope = "public", label = "Late Offer", ticks = 5, options = { "perk_a", "perk_d" } })
        game.declare_winner(0)
        "#,
        &["start", "mod_action"],
        None,
        false,
        ProgramOptions {
            override_victory: true,
            hud: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut g = start_with_scripts(hud_rules(false), false, &[same_batch]);
    let credits0 = g.world.houses[0].credits;
    g.step();
    assert_eq!(g.gameplay_faults().next(), None);
    assert!(g.outcome().is_some());
    assert_eq!(g.world.houses[0].credits, credits0 + 50);
    let hud = g.world.mod_hud.as_deref().unwrap();
    assert!(hud.records.contains_key(&Key {
        publisher: 0,
        id: "final_obj".into()
    }));
    assert!(!hud.records.contains_key(&Key {
        publisher: 0,
        id: "late_choice".into()
    }));
    assert_eq!(hud.last_offer_id, 1);
    assert!(g.restore_snapshot(&g.save()).is_ok());

    // 2. Two publishers in BOTH dispatch orders: one defeats house 1 while the other
    // publishes a house-1 choice, a public objective, and a house-0 credit reward.
    let defeat_pub = Program::compile_with(
        "game.defeat_house(1, false)",
        &["start"],
        None,
        false,
        ProgramOptions {
            override_victory: true,
            ..Default::default()
        },
    )
    .unwrap();
    let choice_pub = Program::compile_with(
        r#"
        house.add_credits(0, 25)
        game.hud.set("status", { kind = "objective", scope = "public", label = "P1 Eliminated", status = "complete" })
        game.hud.set("p1_card", { kind = "choice", scope = 1, label = "For P1", ticks = 5, options = { "perk_a", "perk_d" } })
        "#,
        &["start", "mod_action"],
        None,
        false,
        hud_opts(),
    )
    .unwrap();

    for (first, second, choice_pub_idx, expected_offer_hi) in [
        // defeat runs first -> choice sees ineligible at stage -> no ID allocated (0)
        (defeat_pub.clone(), choice_pub.clone(), 1u8, 0u64),
        // choice runs first -> stages offer 1 -> defeat_pub runs next and prunes it (retaining ID 1)
        (choice_pub, defeat_pub, 0u8, 1u64),
    ] {
        let mut g2 = start_with_scripts(hud_rules(false), false, &[first, second]);
        let before = g2.world.houses[0].credits;
        g2.step();
        assert_eq!(g2.gameplay_faults().next(), None);
        assert_eq!(g2.world.houses[0].credits, before + 25);
        let hud2 = g2.world.mod_hud.as_deref().unwrap();
        assert!(hud2.records.contains_key(&Key {
            publisher: choice_pub_idx,
            id: "status".into()
        }));
        assert!(!hud2.records.contains_key(&Key {
            publisher: choice_pub_idx,
            id: "p1_card".into()
        }));
        assert_eq!(hud2.last_offer_id, expected_offer_hi);
        let saved = g2.save();
        assert!(g2.restore_snapshot(&saved).is_ok());
    }

    // 3. Non-HUD script despawning a unit immediately prunes another publisher's badge & bar.
    let badge_pub = Program::compile_with(
        r#"
        local u = game.units[1]
        game.hud.set("b1", { kind = "badge", scope = "public", unit = u, icon = "shield" })
        game.hud.set("b2", { kind = "bar", scope = "public", unit = u, value = 1, cap = 2 })
        "#,
        &["start"],
        None,
        true,
        hud_opts(),
    )
    .unwrap();
    let despawn_non_hud = Program::compile_with(
        "unit.despawn(game.units[1])",
        &["start"],
        None,
        true,
        ProgramOptions::v2(),
    )
    .unwrap();
    let mut g3 = start_with_scripts(fixture::rules(), false, &[badge_pub, despawn_non_hud]);
    g3.step();
    assert_eq!(g3.gameplay_faults().next(), None);
    assert!(g3.world.mod_hud.as_deref().unwrap().records.is_empty());
    assert!(g3.restore_snapshot(&g3.save()).is_ok());
}

// nocite: design: #629 + #630 + #632 + #634 combined save/load, replay, checkpoint, room snapshot
#[test]
fn combined_mod_options_upgrades_actions_hud_ext_across_save_replay_checkpoint_and_room() {
    let cell = fixture::at(1, 0);
    let script_src = format!(
        r#"
        for _, e in ipairs(game.events) do
            if e.kind == "start" then
                memory.roll = game.rand_int(1, 100)
                local u = game.units[1]
                unit.set_tag(u, "vip", true)
                house.set_power_offset(0, 10, 0)
                game.hud.set("goal", {{ kind = "objective", scope = "public", label = "Combined Mode", status = "active" }})
                game.hud.set("score", {{ kind = "score", scope = "public", label = "Bonus", value = game.options.bonus, cap = 100, house = 0 }})
                game.hud.set("zone", {{ kind = "ring", scope = "public", x = {x}, y = {y}, radius = 3, color = "accent", progress = 25 }})
                game.hud.set("perk", {{ kind = "choice", scope = 0, label = "Doctrine Pick", ticks = 20, options = {{ "perk_b", "perk_c" }} }})
            elseif e.kind == "mod_action" then
                if e.choice_is_mine and e.action_id == "perk_b" then
                    house.add_credits(e.house, game.options.bonus)
                    game.hud.set("goal", {{ kind = "objective", scope = "public", label = "Combined Mode", status = "complete" }})
                elseif e.action_id == "pulse" then
                    memory.pulses = (memory.pulses or 0) + 1
                end
            end
        end
        "#,
        x = cell.x,
        y = cell.y,
    );
    let scripts = [Program::compile_with(
        &script_src,
        &["start", "mod_action"],
        None,
        true,
        hud_opts(),
    )
    .unwrap()];
    let opts = ModOptions::new(vec![Entry {
        mod_id: "combo".into(),
        key: "bonus".into(),
        value: Value::Int(45),
    }])
    .unwrap();

    for network in [false, true] {
        let rules = hud_rules(true);
        let mut g = new_game(rules.clone(), network);
        let mut peer = new_game(rules.clone(), network);
        g.set_mod_options(opts.clone()).unwrap();
        peer.set_mod_options(opts.clone()).unwrap();
        if network {
            g.install_room_scripts(None, &scripts).unwrap();
            peer.install_room_scripts(None, &scripts).unwrap();
        } else {
            g.set_gameplay_scripts(&scripts).unwrap();
            peer.set_gameplay_scripts(&scripts).unwrap();
        }

        while orders::blocked(&g.world) {
            g.step();
            peer.step();
        }
        assert_eq!(g.gameplay_faults().next(), None);
        assert!(g.world.upgrades.is_some());
        assert!(g.world.mod_actions.is_some());
        assert!(g.world.mod_hud.is_some());
        assert!(g.world.gameplay_ext.is_some());

        // Issue choice perk_b (action_id 2, costs 5 tokens, grants +45 credits) before saving.
        let credits_before = g.world.houses[0].credits;
        assert!(g.issue(PLAYER0, order(2, None, ModTarget::Choice { offer_id: 1 })));
        let cp = g.checkpoint();
        let (save, hash) = g.save_and_state_hash();
        let count = g.replay().orders.len();

        let mut loaded = if network {
            peer.restore_room(&save, fixture::catalogue()).unwrap()
        } else {
            Game::load_with_scripts(&save, rules.clone(), fixture::catalogue(), None, &scripts)
                .unwrap()
        };
        let mut sought = g.restore_checkpoint(&cp, g.replay(), count).unwrap();
        let mut snap = g.restore_snapshot(&save).unwrap();

        for x in [&mut g, &mut loaded, &mut sought, &mut snap] {
            assert_eq!(x.state_hash(), hash);
            x.step();
            assert_eq!(x.gameplay_faults().next(), None);
            assert_eq!(x.world.houses[0].credits, credits_before + 45);
            assert_eq!(resource(&x.world, PLAYER0, "tokens"), Some(15));
        }
        for x in [&mut g, &mut loaded, &mut sought, &mut snap] {
            assert!(x.issue(PLAYER0, order(0, None, ModTarget::None)));
            x.step();
        }
        assert_eq!(g.state_hash(), loaded.state_hash());
        assert_eq!(g.state_hash(), sought.state_hash());
        assert_eq!(g.state_hash(), snap.state_hash());

        let replay = Replay::from_bytes(&g.replay().to_bytes()).unwrap();
        let replayed = Game::run_replay_with_scripts(
            &replay,
            rules,
            &fixture::map(),
            fixture::catalogue(),
            None,
            &scripts,
            |_| {},
        )
        .unwrap();
        assert_eq!(replayed.state_hash(), g.state_hash());
    }
}

// spec: S-0213 claims 1–3. Restore & pending choice anti-tampering (design #634).
#[test]
fn tampered_saves_forged_choices_swapped_options_and_partial_prefix() {
    let rules = hud_rules(false);
    let scripts = [Program::compile_with(
        r#"
        if game.tick == 0 then
            game.hud.set("p0", { kind = "choice", scope = 0, label = "P0 Pick", ticks = 20, options = { "perk_a", "perk_d" } })
            game.hud.set("p1", { kind = "choice", scope = 1, label = "P1 Pick", ticks = 20, options = { "perk_a", "perk_d" } })
        end
        "#,
        &["start", "mod_action"],
        None,
        false,
        hud_opts(),
    )
    .unwrap()];

    // 1. Forged tick-0 pending choice rejected even though start would create offer 1.
    let mut forged_t0 = start_with_scripts(rules.clone(), false, &scripts);
    forged_t0.world.houses[0]
        .pending
        .push(order(1, None, ModTarget::Choice { offer_id: 1 }));
    let bad_t0 = forged_t0.save();
    assert!(
        Game::load_with_scripts(&bad_t0, rules.clone(), fixture::catalogue(), None, &scripts)
            .is_err()
    );

    // 2. Tampered mod_hud presence / masks rejected.
    let mut no_hud_game = new_game(fixture::rules(), false);
    no_hud_game.world.mod_hud = Some(Box::new(mod_hud::State::new(0b1, 0b1)));
    assert!(Game::load(&no_hud_game.save(), fixture::rules(), fixture::catalogue()).is_err());

    let mut missing_hud = start_with_scripts(rules.clone(), false, &scripts);
    missing_hud.world.mod_hud = None;
    assert!(
        Game::load_with_scripts(
            &missing_hud.save(),
            rules.clone(),
            fixture::catalogue(),
            None,
            &scripts
        )
        .is_err()
    );

    let mut wrong_mask = start_with_scripts(rules.clone(), false, &scripts);
    wrong_mask
        .world
        .mod_hud
        .as_deref_mut()
        .unwrap()
        .eligible_mask = 0b11;
    wrong_mask.world.mod_hud.as_deref_mut().unwrap().active_mask = 0b11;
    assert!(
        Game::load_with_scripts(
            &wrong_mask.save(),
            rules.clone(),
            fixture::catalogue(),
            None,
            &scripts
        )
        .is_err()
    );

    // 3. Forged future offer_id rejected.
    let mut g = start_with_scripts(rules.clone(), false, &scripts);
    while orders::blocked(&g.world) {
        g.step();
    }
    let mut future_offer = g.restore_snapshot(&g.save()).unwrap();
    future_offer.world.houses[0]
        .pending
        .push(order(1, None, ModTarget::Choice { offer_id: 99 }));
    assert!(
        Game::load_with_scripts(
            &future_offer.save(),
            rules.clone(),
            fixture::catalogue(),
            None,
            &scripts
        )
        .is_err()
    );

    // 4. Mid-tick partial prefix + swapped legal choice option in journal.
    assert!(g.issue(PLAYER0, order(1, None, ModTarget::Choice { offer_id: 1 })));
    let cp_partial = g.checkpoint();
    let count_partial = g.replay().orders.len();
    assert_eq!(count_partial, 1);
    assert!(g.issue(PLAYER1, order(4, None, ModTarget::Choice { offer_id: 2 })));
    let full_journal = g.replay().clone();
    assert_eq!(full_journal.orders.len(), 2);

    assert!(g.restore_checkpoint(&cp_partial, &full_journal, 0).is_err());
    assert!(g.restore_checkpoint(&cp_partial, &full_journal, 2).is_err());
    let mut restored_partial = g
        .restore_checkpoint(&cp_partial, &full_journal, count_partial)
        .unwrap();
    let mut swapped_journal = full_journal.clone();
    swapped_journal.orders[0].2 = order(4, None, ModTarget::Choice { offer_id: 1 });
    assert!(
        g.restore_checkpoint(&cp_partial, &swapped_journal, count_partial)
            .is_err()
    );

    assert!(restored_partial.issue(PLAYER1, order(4, None, ModTarget::Choice { offer_id: 2 })));
    g.step();
    restored_partial.step();
    assert_eq!(g.state_hash(), restored_partial.state_hash());

    // 5. Publisher that could not yet have committed (every = 10 at tick 2) cannot hold records.
    let late_script = [Program::compile_with(
        r#"game.hud.set("late", { kind = "objective", scope = "public", label = "Late", status = "active" })"#,
        &[],
        Some(10),
        false,
        hud_opts(),
    )
    .unwrap()];
    let mut g_late = start_with_scripts(fixture::rules(), false, &late_script);
    g_late.step();
    g_late.step();
    g_late.world.mod_hud.as_deref_mut().unwrap().records.insert(
        Key {
            publisher: 0,
            id: "late".into(),
        },
        mod_hud::Record {
            scope: Scope::Public,
            kind: RecordKind::Objective(mod_hud::Objective {
                label: "Forged".into(),
                status: ObjectiveStatus::Active,
            }),
        },
    );
    assert!(
        Game::load_with_scripts(
            &g_late.save(),
            fixture::rules(),
            fixture::catalogue(),
            None,
            &late_script
        )
        .is_err()
    );
}

// nocite: design: #634 strict bounded validation, budgets, handles, and positional arg rules
#[test]
fn negative_hud_validation_and_argument_boundaries() {
    let cell = fixture::at(0, 0);
    let rules = native_choice_rules();
    let run_expect = |src: &str, events: &[&str], expected: Option<Fault>| {
        let prog = Program::compile_with(
            src,
            events,
            None,
            true,
            ProgramOptions {
                buildings: true,
                hud: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut g = start_with_scripts(rules.clone(), false, &[prog]);
        g.step();
        let actual = g.gameplay_faults().next().map(|(_, _, f)| f);
        assert_eq!(actual, expected, "source:\n{src}");
    };

    // Surplus positional args including trailing nil are ignored and succeed.
    run_expect(
        r#"
        game.hud.set("ok", { kind = "objective", scope = "public", label = "OK", status = "active" }, "extra", nil)
        game.hud.remove("ok", "extra", nil)
        game.hud.clear("extra", nil)
        "#,
        &["start"],
        None,
    );

    let ring_no_color = format!(
        r#"game.hud.set("r", {{ kind = "ring", scope = "public", x = {}, y = {}, radius = 3 }})"#,
        cell.x, cell.y
    );
    let ring_rad_0 = format!(
        r#"game.hud.set("r", {{ kind = "ring", scope = "public", x = {}, y = {}, radius = 0, color = "good" }})"#,
        cell.x, cell.y
    );
    let ring_rad_26 = format!(
        r#"game.hud.set("r", {{ kind = "ring", scope = "public", x = {}, y = {}, radius = 26, color = "good" }})"#,
        cell.x, cell.y
    );
    let value_cases: [&str; 26] = [
        // Missing/nil required args
        r#"game.hud.set("ok")"#,
        r#"game.hud.set(nil, { kind = "objective", scope = "public", label = "OK", status = "active" })"#,
        r#"game.hud.remove()"#,
        // Invalid key / label
        r#"game.hud.set("BadKey", { kind = "objective", scope = "public", label = "OK", status = "active" })"#,
        r#"game.hud.set("1key", { kind = "objective", scope = "public", label = "OK", status = "active" })"#,
        r#"game.hud.set("ok", { kind = "objective", scope = "public", label = "   ", status = "active" })"#,
        // Unknown extra field on valid record
        r#"game.hud.set("ok", { kind = "objective", scope = "public", label = "OK", status = "active", extra = 1 })"#,
        // Color disallowed on objective
        r#"game.hud.set("ok", { kind = "objective", scope = "public", label = "OK", status = "active", color = "good" })"#,
        // Non-string key in record
        r#"game.hud.set("ok", { kind = "objective", scope = "public", label = "OK", status = "active", [1] = "bad" })"#,
        // String coercion disallowed for integer field
        r#"game.hud.set("s", { kind = "score", scope = "public", label = "S", value = "5" })"#,
        // value > cap
        r#"game.hud.set("s", { kind = "score", scope = "public", label = "S", value = 11, cap = 10 })"#,
        // ticks == 0
        r#"game.hud.set("t", { kind = "timer", scope = "public", label = "T", ticks = 0 })"#,
        // Invalid scope
        r#"game.hud.set("s", { kind = "score", scope = "team", label = "S", value = 1 })"#,
        r#"game.hud.set("s", { kind = "score", scope = -1, label = "S", value = 1 })"#,
        r#"game.hud.set("s", { kind = "score", scope = 99, label = "S", value = 1 })"#,
        // Ring missing required color / invalid radius / unusable cell
        &ring_no_color,
        &ring_rad_0,
        &ring_rad_26,
        r#"game.hud.set("r", { kind = "ring", scope = "public", x = 0, y = 0, radius = 3, color = "good" })"#,
        // Badge pips out of range (0 / 9)
        r#"game.hud.set("b", { kind = "badge", scope = "public", unit = game.units[1], icon = "star", pips = 0 })"#,
        r#"game.hud.set("b", { kind = "badge", scope = "public", unit = game.units[1], icon = "star", pips = 9 })"#,
        // Choice options: 1 option, 5 options, duplicate, hole, non-choice_only ("pulse")
        r#"game.hud.set("c", { kind = "choice", scope = "public", label = "C", ticks = 5, options = { "perk_a" } })"#,
        r#"game.hud.set("c", { kind = "choice", scope = "public", label = "C", ticks = 5, options = { "perk_a", "perk_b", "perk_c", "perk_d", "perk_e" } })"#,
        r#"game.hud.set("c", { kind = "choice", scope = "public", label = "C", ticks = 5, options = { "perk_a", "perk_a" } })"#,
        r#"game.hud.set("c", { kind = "choice", scope = "public", label = "C", ticks = 5, options = { [1] = "perk_a", [3] = "perk_b" } })"#,
        r#"game.hud.set("c", { kind = "choice", scope = "public", label = "C", ticks = 5, options = { "pulse", "perk_a" } })"#,
    ];
    for src in value_cases {
        run_expect(src, &["start", "mod_action"], Some(Fault::Value));
    }
    // Cyclic table rejected cleanly.
    run_expect(
        r#"local t = { kind = "objective", scope = "public", label = "Cyc", status = "active" } t.self = t game.hud.set("c", t)"#,
        &["start", "mod_action"],
        Some(Fault::Value),
    );

    // Choice without mod_action subscription -> Fault::Value (even for native-effect actions).
    run_expect(
        r#"game.hud.set("c", { kind = "choice", scope = "public", label = "NoSub", ticks = 5, options = { "perk_a", "perk_b" } })"#,
        &["start"],
        Some(Fault::Value),
    );

    // Fault::Target cases (pending spawn token, raw ID, fake table, building handle).
    let tok_badge = format!(
        r#"local tok = game.spawn_unit("CART", 0, {}, {}) game.hud.set("b", {{ kind = "badge", scope = "public", unit = tok, icon = "star" }})"#,
        cell.x, cell.y
    );
    let tok_bar = format!(
        r#"local tok = game.spawn_unit("CART", 0, {}, {}) game.hud.set("b", {{ kind = "bar", scope = "public", unit = tok, value = 1, cap = 2 }})"#,
        cell.x, cell.y
    );
    let target_cases: [&str; 5] = [
        &tok_badge,
        &tok_bar,
        r#"game.hud.set("b", { kind = "badge", scope = "public", unit = game.units[1].id, icon = "star" })"#,
        r#"game.hud.set("b", { kind = "badge", scope = "public", unit = { id = game.units[1].id }, icon = "star" })"#,
        r#"local b = game.buildings[1] if b then game.hud.set("b", { kind = "badge", scope = "public", unit = b, icon = "star" }) else game.hud.set("b", { kind = "badge", scope = "public", unit = {}, icon = "star" }) end"#,
    ];
    for src in target_cases {
        run_expect(src, &["start"], Some(Fault::Target));
    }

    // Fault::Budget cases: >64 HUD ops in one batch, and >16 screen rows.
    run_expect(
        r#"
        for i in range(1, 65) do
            game.hud.set("k", { kind = "objective", scope = "public", label = "Spam", status = "active" })
        end
        "#,
        &["start"],
        Some(Fault::Budget),
    );
    run_expect(
        r#"
        local keys = { "a","b","c","d","e","f","g","h","i","j","k","l","m","n","o","p","q" }
        for _, k in ipairs(keys) do
            game.hud.set(k, { kind = "objective", scope = "public", label = "Row", status = "active" })
        end
        "#,
        &["start"],
        Some(Fault::Budget),
    );

    // Fault::TooMany: >128 aggregate commands (70 ordinary + 59 HUD = 129).
    run_expect(
        r#"
        for i in range(1, 70) do
            house.add_credits(0, 1)
        end
        for i in range(1, 59) do
            game.hud.set("k", { kind = "objective", scope = "public", label = "Mixed", status = "active" })
        end
        "#,
        &["start"],
        Some(Fault::TooMany),
    );
}
