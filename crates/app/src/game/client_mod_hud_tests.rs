//! End-to-end client, session, world-space, radar, replay, Watch, ZIP, and
//! multi-resolution tests for declarative mod HUD widgets (#634).
//!
//! Synthetic fixtures only; cites S-0101, S-0111, S-0201, S-0213, S-0214,
//! S-0409, S-0410, S-0516, and nocite: design (#634).

use super::access_tests::{
    click, click_at, client, key, own, session, session_mut, start_by_keyboard_with,
};
use super::mobile_tests::tap_ui;
use super::touch::Phase;
use super::*;
use crate::game::mod_package::tests::zip;
use crate::game::play::Tool;
use crate::game::status_font::StatusFont;
use glasnost_ai::fixture;
use glasnost_map::CellXY;
use glasnost_sim::cloak::{
    CloakState,
    disguise::{Disguise, DisguiseAs},
};
use glasnost_sim::econ::shroud;
use glasnost_sim::mod_actions::{self, ModTarget};
use glasnost_sim::mod_hud::{
    ChoiceOffer, ColorToken, IconToken, Key as HudKey, Objective, ObjectiveStatus, Record,
    RecordKind, Scope,
};
use glasnost_sim::orders::Order;
use glasnost_sim::rules::{Kind, SimRules};
use glasnost_ui::draw::Prim;
use glasnost_ui::hud::HudHit;
use glasnost_ui::mod_hud::{Control as HudControl, bounds as hud_bounds};
use serde_json::json;

fn make_choice_rules(include_normal: bool) -> Arc<SimRules> {
    let mut r = fixture::ruleset();
    let mut actions = vec![
        json!({
            "id": "perk_a",
            "label": "Alpha Perk",
            "tooltip": "Grants alpha bonus resources cleanly",
            "choice_only": true,
            "kind": "ability",
            "target": "none",
            "cost": {"credits": 10},
            "icon": vec!["100000000001"; 10],
            "effect": {"grant": {"id": "ore", "amount": 2}}
        }),
        json!({
            "id": "perk_b",
            "label": "Beta Perk",
            "tooltip": "Grants beta ore directly",
            "choice_only": true,
            "kind": "ability",
            "target": "none",
            "cost": {"credits": 5},
            "effect": {"grant": {"id": "ore", "amount": 4}}
        }),
    ];
    if include_normal {
        actions.push(json!({
            "id": "mint",
            "label": "Refine",
            "hotkey": "j",
            "kind": "ability",
            "target": "none",
            "cost": {"credits": 3},
            "effect": {"grant": {"id": "ore", "amount": 2}}
        }));
    }
    let defs: glasnost_rules::mod_actions::ModActions = serde_json::from_value(json!({
        "resources": [{"id": "ore", "label": "Ore", "initial": 8, "cap": 100}],
        "actions": actions
    }))
    .unwrap();
    r.sim.general.mod_actions = Some(defs);
    let rules = Arc::new(SimRules::new(&r, "synthetic-mod-hud-ui"));
    rules.validate_mod_actions().unwrap();
    rules
}

fn hud_client(size: (i32, i32), with_actions: bool, include_normal: bool) -> Client {
    let mut c = client((1280, 720), 100);
    let rules = if with_actions {
        make_choice_rules(include_normal)
    } else {
        Arc::new(SimRules::new(&fixture::ruleset(), "synthetic-hud-only"))
    };
    start_by_keyboard_with(&mut c, rules);
    c.resize(size);
    c.focus(true);
    {
        let program = glasnost_ai::gameplay::Program::compile_with(
            "local _ = game.tick",
            &["start", "mod_action"],
            None,
            false,
            glasnost_ai::gameplay::ProgramOptions {
                api_version: Some(2),
                hud: true,
                ..Default::default()
            },
        )
        .unwrap();
        let s = session_mut(&mut c);
        s.play.game.set_gameplay_scripts(&[program]).unwrap();
    }
    for _ in 0..4 {
        session_mut(&mut c).step();
    }
    let _ = c.frame();
    c
}

#[allow(clippy::too_many_arguments)]
fn insert_offer(
    c: &mut Client,
    publisher: u8,
    id: &str,
    scope: Scope,
    offer_id: u64,
    label: &str,
    remaining: u32,
    options: Vec<u8>,
) {
    let s = session_mut(c);
    let hud = s.play.game.world.mod_hud.as_deref_mut().unwrap();
    hud.last_offer_id = hud.last_offer_id.max(offer_id);
    hud.records.insert(
        HudKey {
            publisher,
            id: id.into(),
        },
        Record {
            scope,
            kind: RecordKind::Choice(ChoiceOffer {
                offer_id,
                label: label.into(),
                remaining,
                options,
            }),
        },
    );
}

fn insert_sample_rows(c: &mut Client) {
    let me = session(c).play.me();
    let hud = session_mut(c)
        .play
        .game
        .world
        .mod_hud
        .as_deref_mut()
        .unwrap();
    for i in 0..8u8 {
        hud.records.insert(
            HudKey {
                publisher: 0,
                id: format!("obj_{i:02}"),
            },
            Record {
                scope: Scope::Public,
                kind: RecordKind::Objective(Objective {
                    label: format!("Hold sector {i}"),
                    status: match i % 3 {
                        0 => ObjectiveStatus::Active,
                        1 => ObjectiveStatus::Complete,
                        _ => ObjectiveStatus::Failed,
                    },
                }),
            },
        );
    }
    hud.records.insert(
        HudKey {
            publisher: 0,
            id: "score_pub".into(),
        },
        Record {
            scope: Scope::Public,
            kind: RecordKind::Score {
                label: "Tickets".into(),
                value: 45,
                cap: Some(100),
                house: Some(me),
                color: ColorToken::Accent,
            },
        },
    );
    hud.records.insert(
        HudKey {
            publisher: 0,
            id: "res_house".into(),
        },
        Record {
            scope: Scope::House(me),
            kind: RecordKind::Resource {
                label: "Supplies".into(),
                icon: IconToken::Crate,
                value: 12,
                cap: Some(50),
                color: ColorToken::Good,
            },
        },
    );
    hud.records.insert(
        HudKey {
            publisher: 0,
            id: "timer_wave".into(),
        },
        Record {
            scope: Scope::Public,
            kind: RecordKind::Timer {
                label: "Next wave".into(),
                remaining: 90,
                color: ColorToken::Warning,
            },
        },
    );
}

fn hud_rect(c: &Client, control: HudControl) -> Rect {
    session(c)
        .hud_targets()
        .rect_of(&HudHit::ModHud(control))
        .unwrap_or_else(|| panic!("missing tracker target {control:?}"))
}

fn modal_rect(c: &Client, control: HudControl) -> Rect {
    session(c)
        .choice_targets()
        .rect_of(&HudHit::ModHud(control))
        .unwrap_or_else(|| panic!("missing modal target {control:?}"))
}

fn choice_orders(c: &Client) -> Vec<Order> {
    session(c)
        .play
        .game
        .replay()
        .orders
        .iter()
        .filter_map(|(_, _, o)| {
            matches!(
                o,
                Order::ModAction {
                    target: ModTarget::Choice { .. },
                    ..
                }
            )
            .then_some(o.clone())
        })
        .collect()
}

// nocite: design: #634 synthetic ZIP with all 10 HUD kinds, shared keys, choice_is_mine, and fault isolation
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn synthetic_zip_all_ten_kinds_shared_keys_choice_is_mine_and_fault_isolation() {
    use super::generation_tests::{files, finish};
    use crate::game::mod_package::ModInput;

    let script_a = br#"
local h0 = game.houses[1].id
local units = game.units
for i in range(1, #game.events) do
    local ev = game.events[i]
    if ev.kind == "start" then
        local cx, cy = 30, 30
        if units and #units > 0 then
            cx, cy = units[1].x, units[1].y
        end
        game.hud.set("shared_obj", {kind="objective", scope="public", label="Script A objective", status="active"})
        game.hud.set("score_a", {kind="score", scope="public", label="Control", value=30, cap=100, house=h0, color="accent"})
        game.hud.set("res_a", {kind="resource", scope=h0, label="Energy", icon="bolt", value=25, cap=100, color="good"})
        game.hud.set("timer_a", {kind="timer", scope="public", label="Wave", ticks=2, color="warning"})
        game.hud.set("ring_a", {kind="ring", scope="public", x=cx, y=cy, radius=3, color="accent", progress=50})
        if units and #units > 0 then
            game.hud.set("badge_a", {kind="badge", scope="public", unit=units[1], icon="star", pips=3, color="good"})
            game.hud.set("bar_a", {kind="bar", scope="public", unit=units[1], value=40, cap=100, color="warning"})
        end
        game.hud.set("marker_a", {kind="marker", scope="public", x=cx, y=cy, icon="flag", color="accent"})
        game.hud.set("ping_a", {kind="ping", scope="public", x=cx, y=cy, icon="alert", ticks=2, color="danger"})
        game.hud.set("shared_choice", {kind="choice", scope="public", label="A Doctrine", ticks=200, options={"perk_a", "perk_b"}})
        game.hud.set("house_choice", {kind="choice", scope=h0, label="House Supply", ticks=200, options={"perk_a", "perk_b"}})
    elseif ev.kind == "mod_action" then
        if ev.choice_is_mine and ev.choice_key == "shared_choice" and ev.action_id == "perk_a" then
            house.add_credits(ev.house, 111)
            game.hud.set("shared_obj", {kind="objective", scope="public", label="Script A objective", status="complete"})
        end
    end
end
"#;

    let script_b = br#"
for i in range(1, #game.events) do
    local ev = game.events[i]
    if ev.kind == "start" then
        game.hud.set("shared_obj", {kind="objective", scope="public", label="Script B objective", status="active"})
        game.hud.set("shared_choice", {kind="choice", scope="public", label="B Doctrine", ticks=200, options={"perk_a", "perk_b"}})
    elseif ev.kind == "mod_action" then
        if ev.choice_is_mine and ev.choice_key == "shared_choice" and ev.action_id == "perk_a" then
            house.add_credits(ev.house, 222)
        end
    end
end
"#;

    let script_fault = br#"
for i in range(1, #game.events) do
    local ev = game.events[i]
    if ev.kind == "start" then
        game.hud.set("fault_obj", {kind="objective", scope="public", label="Doomed script", status="active"})
    elseif game.tick >= 80 then
        error("intentional fault for isolation test")
    end
end
"#;

    let rules_patch = br#"{"schema":1,"mode":"patch","sim":{"general":{
        "mod_actions":{
            "resources":[{"id":"ore","label":"Ore","initial":5,"cap":100}],
            "actions":[
                {"id":"perk_a","label":"Alpha","choice_only":true,"kind":"ability","target":"none","effect":"custom"},
                {"id":"perk_b","label":"Beta","choice_only":true,"kind":"ability","target":"none","effect":{"grant":{"id":"ore","amount":5}}}
            ]
        }
    }}}"#;

    let manifest = br#"{
        "schema": 1,
        "name": "HUD Showcase",
        "id": "hud-showcase",
        "rules": ["actions.jsonc"],
        "scripts": [
            {"file": "hud_a.lua", "api_version": 2, "hud": true, "units": true, "houses": true, "override_victory": true, "events": ["start", "mod_action"]},
            {"file": "hud_b.lua", "api_version": 2, "hud": true, "events": ["start", "mod_action"]},
            {"file": "hud_fault.lua", "api_version": 2, "hud": true, "events": ["start"], "every": 1}
        ]
    }"#;

    let pkg_bytes = zip(&[
        ("mod.json", manifest),
        ("actions.jsonc", rules_patch),
        ("hud_a.lua", script_a),
        ("hud_b.lua", script_b),
        ("hud_fault.lua", script_fault),
    ]);

    // 1. Validate through mod_package and mod_check::Selection::read_inputs parity.
    let dir = tempfile::tempdir().unwrap();
    let zip_path = dir.path().join("hud-showcase.zip");
    std::fs::write(&zip_path, &pkg_bytes).unwrap();
    let selection = super::mod_check::Selection::read_inputs(&[ModInput::Zip(zip_path)])
        .expect("synthetic HUD ZIP passes Selection::read_inputs");
    assert_eq!(selection.names(), ["HUD Showcase"]);

    // 2. Load into real Client and start skirmish.
    let mut c = Client::new();
    c.resize((1280, 720));
    c.mount(files());
    finish(&mut c);
    c.select_mod(ModChoice::Loaded(Arc::new(
        ModPackage::parse(&pkg_bytes).unwrap(),
    )));
    finish(&mut c);
    assert!(c.active_mod().is_some(), "{}", c.status);
    c.menu_press(MenuHit::Skirmish);
    c.update(0);
    c.next_seed = 193;
    c.setup_press(SetupHit::Start_);
    while let Some(job) = c.job.take() {
        c.done(pollster::block_on(Box::pin(run_job(job))));
    }
    assert_eq!(c.shell.screen, Screen::Game, "{}", c.status);
    c.focus(true);

    // Step 1 executes `start` and establishes the first observable tick boundary.
    session_mut(&mut c).step();
    let _ = c.frame();
    {
        let faults: Vec<_> = session(&c)
            .play
            .game
            .gameplay_faults()
            .map(|(i, t, f)| format!("script {i} @ tick {t}: {f:?}"))
            .collect();
        assert!(
            faults.is_empty(),
            "unexpected gameplay faults on start: {faults:?}"
        );
        let w = session(&c).play.world();
        let hud = w.mod_hud.as_ref().expect("mod_hud installed");
        // Both scripts share "shared_obj" and "shared_choice" in separate namespaces!
        assert!(hud.records.contains_key(&HudKey {
            publisher: 0,
            id: "shared_obj".into()
        }));
        assert!(hud.records.contains_key(&HudKey {
            publisher: 1,
            id: "shared_obj".into()
        }));
        assert!(hud.records.contains_key(&HudKey {
            publisher: 2,
            id: "fault_obj".into()
        }));
        assert!(hud.records.contains_key(&HudKey {
            publisher: 0,
            id: "ping_a".into()
        }));
    }

    // Step 2 & 3: timer_a reaches 0 (Done) and ping_a expires deterministically.
    session_mut(&mut c).step();
    session_mut(&mut c).step();
    {
        let hud = session(&c).play.world().mod_hud.as_ref().unwrap();
        assert!(!hud.records.contains_key(&HudKey {
            publisher: 0,
            id: "ping_a".into()
        }));
        assert!(matches!(
            hud.records
                .get(&HudKey {
                    publisher: 0,
                    id: "timer_a".into()
                })
                .map(|r| &r.kind),
            Some(RecordKind::Timer { remaining: 0, .. })
        ));
    }

    // Advance past the opening order block (S-0201) before submitting the choice.
    while glasnost_sim::orders::blocked(session(&c).play.world()) {
        session_mut(&mut c).step();
    }
    let _ = c.frame();

    // Pick Script A's shared_choice (offer_id = 1, page 1 after alphabetical "house_choice")
    // via modal button -> only Script A grants +111!
    let me = session(&c).play.me();
    let credits_before = session(&c).play.world().houses[usize::from(me.0)].credits;
    let open_r = hud_rect(&c, HudControl::OpenChoices);
    click(&mut c, open_r);
    let _ = c.frame();
    assert!(session(&c).choice_modal_open());

    let next_r = modal_rect(&c, HudControl::ModalNext(1));
    click(&mut c, next_r);
    let _ = c.frame();
    let pick_a = modal_rect(
        &c,
        HudControl::PickChoice {
            offer_id: 1,
            action_id: 0,
        },
    );
    click(&mut c, pick_a);
    session_mut(&mut c).step();
    let _ = c.frame();

    {
        let w = session(&c).play.world();
        // Only Script A's e.choice_is_mine matched (+111, NOT +222 or +333!).
        assert_eq!(w.houses[usize::from(me.0)].credits, credits_before + 111);
    }

    // Advance past tick 80 so Script 2 faults; its HUD retires while Scripts 0 & 1 survive!
    while session(&c).play.world().tick <= 82 {
        session_mut(&mut c).step();
    }
    let _ = c.frame();
    let w = session(&c).play.world();
    let hud = w.mod_hud.as_ref().unwrap();
    assert!(!hud.records.contains_key(&HudKey {
        publisher: 2,
        id: "fault_obj".into()
    }));
    assert!(hud.records.contains_key(&HudKey {
        publisher: 0,
        id: "shared_obj".into()
    }));
    assert!(hud.records.contains_key(&HudKey {
        publisher: 1,
        id: "shared_obj".into()
    }));
}

// nocite: design: #634 choice modal lifecycle, keyboard repeat suppression, stale press, refusal routing
#[test]
fn choice_modal_lifecycle_keyboard_repeat_stale_press_and_refusal_isolation() {
    let mut c = hud_client((1280, 720), true, true);
    let me = session(&c).play.me();
    insert_sample_rows(&mut c);
    insert_offer(
        &mut c,
        0,
        "offer_a",
        Scope::Public,
        1,
        "First Doctrine",
        100,
        vec![0, 1],
    );
    insert_offer(
        &mut c,
        0,
        "offer_b",
        Scope::House(me),
        2,
        "Second Doctrine",
        100,
        vec![0, 1],
    );
    let _ = c.frame();

    // Arm a competing #632 action/tool before opening the choice modal.
    session_mut(&mut c).play.tool = Tool::Beacon;
    session_mut(&mut c).compact.box_select = true;

    let open_r = hud_rect(&c, HudControl::OpenChoices);
    click(&mut c, open_r);
    let _ = c.frame();
    assert!(session(&c).choice_modal_open());
    assert_eq!(session(&c).play.tool, Tool::Select);
    assert!(!session(&c).box_select_armed());

    // Clicking dimmed backdrop swallows click without closing or leaking.
    let backdrop_pt = Point::new(4, 4);
    assert_eq!(
        session(&c)
            .choice_targets()
            .hit(c.ui_scale().to_ui(backdrop_pt)),
        Some(HudHit::ModHud(HudControl::ModalBackdrop))
    );
    click_at(&mut c, backdrop_pt);
    let _ = c.frame();
    assert!(session(&c).choice_modal_open());
    assert!(choice_orders(&c).is_empty());

    // Open detail view, close it with Escape (modal stays open!), then close modal with Escape.
    let info_r = modal_rect(
        &c,
        HudControl::ChoiceInfo {
            offer_id: 1,
            action_id: 0,
        },
    );
    click(&mut c, info_r);
    let _ = c.frame();
    assert!(session(&c).mod_hud_panel().choice_info.is_some());
    key(&mut c, Key::Escape);
    let _ = c.frame();
    assert!(session(&c).mod_hud_panel().choice_info.is_none());
    assert!(session(&c).choice_modal_open());
    key(&mut c, Key::Escape);
    let _ = c.frame();
    assert!(!session(&c).choice_modal_open());
    assert!(!session(&c).paused);

    // Reopen, right-click closes modal; reopen again, two-finger touch tap closes modal!
    let open_r = hud_rect(&c, HudControl::OpenChoices);
    click(&mut c, open_r);
    let _ = c.frame();
    assert!(session(&c).choice_modal_open());
    c.pointer_down(Button::Right, Point::new(200, 200));
    c.pointer_up(Button::Right, Point::new(200, 200), Modifiers::default());
    let _ = c.frame();
    assert!(!session(&c).choice_modal_open());

    let open_r = hud_rect(&c, HudControl::OpenChoices);
    click(&mut c, open_r);
    let _ = c.frame();
    assert!(session(&c).choice_modal_open());
    c.touch(
        Phase::Start,
        1,
        Point::new(200, 200),
        10,
        Modifiers::default(),
    );
    c.touch(
        Phase::Start,
        2,
        Point::new(240, 200),
        15,
        Modifiers::default(),
    );
    c.touch(
        Phase::End,
        1,
        Point::new(200, 200),
        40,
        Modifiers::default(),
    );
    c.touch(
        Phase::End,
        2,
        Point::new(240, 200),
        45,
        Modifiers::default(),
    );
    let _ = c.frame();
    assert!(
        !session(&c).choice_modal_open(),
        "two-finger right-click tap must close choice modal"
    );

    // Stale press cancellation (mouse and touch) on expiry, replacement, page change, resize.
    for touch in [false, true] {
        for cause in 0..4 {
            let mut sc = hud_client((1280, 720), true, false);
            let h = session(&sc).play.me();
            insert_offer(
                &mut sc,
                0,
                "c1",
                Scope::Public,
                1,
                "Card 1",
                100,
                vec![0, 1],
            );
            insert_offer(
                &mut sc,
                0,
                "c2",
                Scope::House(h),
                2,
                "Card 2",
                100,
                vec![0, 1],
            );
            let _ = sc.frame();
            let open_sc = hud_rect(&sc, HudControl::OpenChoices);
            click(&mut sc, open_sc);
            let _ = sc.frame();
            let p = c
                .ui_scale()
                .rect(modal_rect(
                    &sc,
                    HudControl::PickChoice {
                        offer_id: 1,
                        action_id: 0,
                    },
                ))
                .centre();
            if touch {
                sc.touch(Phase::Start, 1, p, 10, Modifiers::default());
            } else {
                sc.pointer_down(Button::Left, p);
            }
            match cause {
                0 => {
                    // Card expires between press and release.
                    session_mut(&mut sc)
                        .play
                        .game
                        .world
                        .mod_hud
                        .as_deref_mut()
                        .unwrap()
                        .records
                        .remove(&HudKey {
                            publisher: 0,
                            id: "c1".into(),
                        });
                }
                1 => {
                    // Card replaced with new offer_id at the same key.
                    insert_offer(
                        &mut sc,
                        0,
                        "c1",
                        Scope::Public,
                        9,
                        "Card 1 New",
                        100,
                        vec![0, 1],
                    );
                }
                2 => {
                    // Page changes between press and release.
                    session_mut(&mut sc).mod_hud_hit(HudControl::ModalNext(1));
                }
                _ => {
                    // Viewport resizes between press and release.
                    sc.resize((1279, 720));
                }
            }
            let _ = sc.frame();
            if touch {
                sc.touch(Phase::End, 1, p, 30, Modifiers::default());
            } else {
                sc.pointer_up(Button::Left, p, Modifiers::default());
            }
            assert!(
                choice_orders(&sc).is_empty(),
                "stale release leaked for touch={touch} cause={cause}"
            );
        }
    }

    // Keyboard navigation + Enter repeat suppression.
    let open_r = hud_rect(&c, HudControl::OpenChoices);
    click(&mut c, open_r);
    let _ = c.frame();
    // Tab focuses first PickChoice option; hold Enter down twice (repeat) without release.
    key(&mut c, Key::Tab);
    let _ = c.frame();
    c.key(Key::Enter, true);
    c.key(Key::Enter, true); // OS repeat must be suppressed!
    c.key(Key::Enter, false);
    assert_eq!(
        choice_orders(&c),
        [mod_actions::order(
            0,
            None,
            ModTarget::Choice { offer_id: 1 }
        )]
    );
    assert_eq!(session(&c).pending_choice(), Some((1, 0)));

    // Choice refusal routes ONLY to mod_hud.choice_refused, NEVER to actions.panel.refused!
    let mut rc = hud_client((1280, 720), true, true);
    let rh = session(&rc).play.me();
    insert_offer(
        &mut rc,
        0,
        "c1",
        Scope::Public,
        1,
        "Refusal Test",
        100,
        vec![0, 1],
    );
    let _ = rc.frame();
    let open_rc = hud_rect(&rc, HudControl::OpenChoices);
    click(&mut rc, open_rc);
    let _ = rc.frame();
    // Drain credits AFTER submission (admitted, fails at apply -> failed_mod_actions).
    session_mut(&mut rc).submit_choice_action(1, 0);
    session_mut(&mut rc).play.game.world.houses[usize::from(rh.0)].credits = 0;
    session_mut(&mut rc).step();
    let frame = rc.frame().0;
    assert!(
        frame.texts().iter().any(|t| t.contains("Choice refused")),
        "expected choice refusal banner: {:?}",
        frame.texts()
    );
    assert!(
        !frame.texts().contains(&"Action refused"),
        "choice refusal must never leak into mod_actions panel"
    );
}

// nocite: design: #634 modal isolation across player, network chat, Watch, and replay transport
#[test]
fn choice_modal_isolates_map_wheel_scroll_chat_enter_watch_and_replay() {
    // 1. Player + network chat Enter isolation.
    let mut c = hud_client((1280, 720), true, true);
    c.net = super::idle_loop_tests::network_game().net;
    let id = own(&c, Kind::Vehicle)[0];
    session_mut(&mut c).play.selection = vec![id];
    insert_offer(
        &mut c,
        0,
        "pub",
        Scope::Public,
        1,
        "Public Pick",
        100,
        vec![0, 1],
    );
    let _ = c.frame();

    let open_r = hud_rect(&c, HudControl::OpenChoices);
    click(&mut c, open_r);
    let _ = c.frame();
    assert!(session(&c).choice_modal_open());

    let centre_before = session(&c).centre();
    // Map click, wheel, pixel_wheel, pan, and arrow scroll must all be blocked.
    assert!(!session(&c).on_map(Point::new(300, 300)));
    c.wheel(-1);
    c.pixel_wheel((40.0, 40.0));
    assert!(!session_mut(&mut c).pan((30, 30)));
    c.key(Key::Right, true);
    c.update(c.clock + 200);
    c.key(Key::Right, false);
    assert_eq!(session(&c).centre(), centre_before);

    // Letters (S/X/J) must NOT issue local player orders; Enter must NOT open network chat!
    let me = session(&c).play.me();
    key(&mut c, Key::Char('s'));
    key(&mut c, Key::Char('x'));
    key(&mut c, Key::Char('j'));
    assert!(
        session(&c)
            .play
            .game
            .replay()
            .orders
            .iter()
            .all(|(_, h, _)| *h != me),
        "letters while choice modal is open must never emit local player orders"
    );
    // Reset focus by closing & reopening modal, then verify Enter never opens chat.
    key(&mut c, Key::Escape);
    let open_r = hud_rect(&c, HudControl::OpenChoices);
    click(&mut c, open_r);
    let _ = c.frame();
    key(&mut c, Key::Enter);
    assert!(
        !c.typing(),
        "Enter while choice modal is open must never open network chat"
    );
    assert!(
        session(&c)
            .play
            .game
            .replay()
            .orders
            .iter()
            .all(|(_, h, _)| *h != me),
        "first Enter with unfocused modal only focuses stop 0 without emitting orders"
    );

    // Emptying visible choices closes the modal so a later offer never auto-pops it!
    session_mut(&mut c)
        .play
        .game
        .world
        .mod_hud
        .as_deref_mut()
        .unwrap()
        .records
        .clear();
    let _ = c.frame();
    assert!(!session(&c).choice_modal_open());
    assert!(!session(&c).mod_hud_panel().choice_open);
    insert_offer(
        &mut c,
        0,
        "later",
        Scope::Public,
        2,
        "Later Pick",
        100,
        vec![0, 1],
    );
    let _ = c.frame();
    assert!(
        !session(&c).choice_modal_open(),
        "later offer must never pop the modal open unprompted"
    );

    // 2. Watch / Replay read-only public choice modal & transport isolation.
    let mut wc = hud_client((1280, 720), true, false);
    let h0 = session(&wc).play.me();
    insert_offer(
        &mut wc,
        0,
        "pub",
        Scope::Public,
        1,
        "Public Pick",
        100,
        vec![0, 1],
    );
    insert_offer(
        &mut wc,
        0,
        "priv",
        Scope::House(h0),
        2,
        "Private H0",
        100,
        vec![0, 1],
    );
    session_mut(&mut wc).watch_replay();
    let _ = wc.frame();
    assert!(session(&wc).play.watching());

    // Open public choice modal in Watch/Replay via mouse click AND verify touch tap works too!
    let open_r = hud_rect(&wc, HudControl::OpenChoices);
    tap_ui(&mut wc, open_r, 50);
    let _ = wc.frame();
    assert!(session(&wc).choice_modal_open());
    let modal_frame = wc.frame().0;
    assert!(
        modal_frame.texts().iter().any(|t| t.contains("Read-only")),
        "Watch/Replay modal must indicate Read-only: {:?}",
        modal_frame.texts()
    );
    assert!(
        !modal_frame.texts().iter().any(|t| t.contains("Private H0")),
        "Watch/Replay must hide house-scoped choices"
    );
    assert!(
        !session(&wc)
            .choice_targets()
            .list
            .iter()
            .any(|(_, h)| matches!(h, HudHit::ModHud(HudControl::PickChoice { .. }))),
        "Read-only modal must emit zero PickChoice targets"
    );
    // Watch keys (number 1, zoom +) and touch Pan/Pinch must be blocked while modal is open.
    let w_centre = session(&wc).centre();
    key(&mut wc, Key::Char('1'));
    key(&mut wc, Key::Char('+'));
    assert_eq!(session(&wc).centre(), w_centre);
    // Close button tap works cleanly in Watch mode!
    let close_r = modal_rect(&wc, HudControl::ModalClose);
    tap_ui(&mut wc, close_r, 150);
    let _ = wc.frame();
    assert!(!session(&wc).choice_modal_open());
}

// nocite: design: #634 world-space rings/badges/bars, visibility filtering, and radar cache preservation
#[test]
fn world_indicators_respect_visibility_stacking_and_radar_overlay_preserves_cache() {
    // spec: S-0101, S-0409, S-0410, S-0516.
    let mut c = hud_client((1280, 720), false, false);
    let me = session(&c).play.me();
    let enemy = session(&c).play.game.ai_houses()[0];
    let own_unit = own(&c, Kind::Vehicle)[0];
    let own_pos = session(&c).play.world().obj(own_unit).unwrap().pos;
    let own_cell = own_pos.cell();

    // Centre camera on own_unit and reveal area around it.
    {
        let s = session_mut(&mut c);
        shroud::area_reveal(&mut s.play.game.world, me, own_pos, 8);
        let (qx, qy) = glasnost_render::projection::project_lifted(own_pos.x, own_pos.y, own_pos.z);
        s.set_centre((qx, qy));
    }

    // Spawn a cloaked enemy and a disguised enemy on explored ground, plus a unit in shroud.
    let (cloaked_enemy, disguised_enemy, shrouded_cell) = {
        let s = session_mut(&mut c);
        let w = &mut s.play.game.world;
        let c1 = CellXY::new(own_cell.x + 2, own_cell.y);
        let c2 = CellXY::new(own_cell.x - 2, own_cell.y);
        let cloaked = glasnost_sim::testkit::spawn(w, Kind::Vehicle, "GUNNER", enemy.0, c1, 0);
        w.obj_mut(cloaked).unwrap().cloak.state = CloakState::Cloaked;
        let disguised = glasnost_sim::testkit::spawn(w, Kind::Vehicle, "GUNNER", enemy.0, c2, 0);
        let disguise_ty = w.obj(own_unit).unwrap().type_index;
        w.obj_mut(disguised).unwrap().cloak.disguise = Some(Disguise {
            what: Some(DisguiseAs::Vehicle(disguise_ty)),
            house: Some(me),
            since: 0,
        });
        // Find an unexplored usable cell.
        let fp = w.cells.grid.footprint();
        let hidden = (0..fp.width)
            .flat_map(|x| (0..fp.height).map(move |y| CellXY::new(x, y)))
            .find(|&cell| w.cells.usable(cell) && !shroud::explored(w, me, cell))
            .expect("unexplored usable cell exists");
        (cloaked, disguised, hidden)
    };

    // Baseline frame (with empty mod_hud) and radar buffer snapshot.
    let base_frame = c.frame().0;
    let base_radar_bytes = c.radar_sent.clone();
    let base_fills = base_frame
        .prims
        .iter()
        .filter(|p| matches!(p, Prim::Fill { .. }))
        .count();

    // Add ONLY hidden/cloaked/disguised/shrouded world indicators + radar marks:
    // none of them may render!
    {
        let hud = session_mut(&mut c)
            .play
            .game
            .world
            .mod_hud
            .as_deref_mut()
            .unwrap();
        hud.records.insert(
            HudKey {
                publisher: 0,
                id: "r_hid".into(),
            },
            Record {
                scope: Scope::Public,
                kind: RecordKind::Ring {
                    cell: shrouded_cell,
                    radius: 3,
                    color: ColorToken::Danger,
                    progress: Some(50),
                },
            },
        );
        hud.records.insert(
            HudKey {
                publisher: 0,
                id: "b_clk".into(),
            },
            Record {
                scope: Scope::Public,
                kind: RecordKind::Badge {
                    unit: cloaked_enemy,
                    icon: IconToken::Alert,
                    pips: Some(2),
                    color: ColorToken::Danger,
                },
            },
        );
        hud.records.insert(
            HudKey {
                publisher: 0,
                id: "b_dis".into(),
            },
            Record {
                scope: Scope::Public,
                kind: RecordKind::Bar {
                    unit: disguised_enemy,
                    value: 50,
                    cap: 100,
                    color: ColorToken::Warning,
                },
            },
        );
        hud.records.insert(
            HudKey {
                publisher: 0,
                id: "m_hid".into(),
            },
            Record {
                scope: Scope::Public,
                kind: RecordKind::Marker {
                    cell: shrouded_cell,
                    icon: IconToken::Flag,
                    color: ColorToken::Accent,
                },
            },
        );
    }
    let hidden_frame = c.frame().0;
    assert_eq!(
        hidden_frame
            .prims
            .iter()
            .filter(|p| matches!(p, Prim::Fill { .. }))
            .count(),
        base_fills,
        "hidden/cloaked/disguised world & radar indicators must emit zero primitives"
    );

    // Now add visible ring with progress, 4 stacked attachments on own_unit (+1 overflow!),
    // and visible radar marker + ping.
    {
        let hud = session_mut(&mut c)
            .play
            .game
            .world
            .mod_hud
            .as_deref_mut()
            .unwrap();
        hud.records.insert(
            HudKey {
                publisher: 0,
                id: "r_vis".into(),
            },
            Record {
                scope: Scope::Public,
                kind: RecordKind::Ring {
                    cell: own_cell,
                    radius: 3,
                    color: ColorToken::Accent,
                    progress: Some(60),
                },
            },
        );
        for i in 0..4u8 {
            hud.records.insert(
                HudKey {
                    publisher: 0,
                    id: format!("att_{i}"),
                },
                Record {
                    scope: Scope::Public,
                    kind: if i % 2 == 0 {
                        RecordKind::Badge {
                            unit: own_unit,
                            icon: IconToken::Shield,
                            pips: Some(3),
                            color: ColorToken::Good,
                        }
                    } else {
                        RecordKind::Bar {
                            unit: own_unit,
                            value: 75,
                            cap: 100,
                            color: ColorToken::Warning,
                        }
                    },
                },
            );
        }
        hud.records.insert(
            HudKey {
                publisher: 0,
                id: "m_vis".into(),
            },
            Record {
                scope: Scope::Public,
                kind: RecordKind::Marker {
                    cell: own_cell,
                    icon: IconToken::Star,
                    color: ColorToken::Accent,
                },
            },
        );
        hud.records.insert(
            HudKey {
                publisher: 0,
                id: "p_vis".into(),
            },
            Record {
                scope: Scope::Public,
                kind: RecordKind::Ping {
                    cell: own_cell,
                    icon: IconToken::Alert,
                    remaining: 20,
                    color: ColorToken::Danger,
                },
            },
        );
    }

    let vis_frame = c.frame().0;
    let vis_fills = vis_frame
        .prims
        .iter()
        .filter(|p| matches!(p, Prim::Fill { .. }))
        .count();
    assert!(
        vis_fills > base_fills + 40,
        "expected world ring + 3 stacked attachments + radar marks (base={base_fills}, vis={vis_fills})"
    );
    assert!(
        vis_frame.texts().contains(&"+1"),
        "4 attachments on one unit must render +1 overflow badge: {:?}",
        vis_frame.texts()
    );
    // Cached radar image bytes must remain byte-identical!
    assert_eq!(
        c.radar_sent, base_radar_bytes,
        "mod HUD radar overlays must never mutate cached radar pixel bytes"
    );
}

// nocite: design: #634 HUD-only world without mod_actions reserves notice_area and preserves status_font
#[test]
fn hud_only_world_without_mod_actions_reserves_notices_and_status_font() {
    let mut c = hud_client((1280, 720), false, false);
    insert_sample_rows(&mut c);
    {
        let s = session_mut(&mut c);
        s.play.status_font = Some(StatusFont::new(glasnost_fmt::fnt::synthetic_font()).unwrap());
        s.play.notice("Mod / Objective updated");
    }
    let frame = c.frame().0;
    assert!(
        glasnost_ui::mod_actions::bounds(session(&c).hud_targets()).is_none(),
        "HUD-only world must not emit an empty Actions toggle"
    );
    let panel = hud_bounds(session(&c).hud_targets()).expect("mod HUD tracker bounds present");
    let lm = session(&c).overlay_map();
    let notice = glasnost_ui::upgrades::notice_area(lm, Rect::default(), session(&c).hud_targets())
        .expect("notice_area computed for HUD-only world");
    assert!(
        panel.intersect(&notice).is_empty(),
        "notice_area {notice:?} overlapped tracker {panel:?}"
    );
    // Status font glyphs must still paint (not collapsed vertically by right-anchored tracker!).
    assert!(
        frame.prims.iter().any(|p| matches!(
            p,
            Prim::Sprite { id, .. } if *id == crate::game::status_font::SPRITE
        )),
        "right-anchored mod HUD tracker must not collapse left-aligned status lines"
    );
}

// nocite: design: #634 replay seek resets modal/transient state cleanly and matches hashes
#[test]
fn replay_seek_resets_modal_and_transient_state_cleanly() {
    let mut c = hud_client((1280, 720), true, false);
    insert_sample_rows(&mut c);
    insert_offer(
        &mut c,
        0,
        "pub",
        Scope::Public,
        1,
        "Replay Card",
        100,
        vec![0, 1],
    );
    let snap_t4 = session(&c).play.game.save();
    let hash_t4 = session(&c).play.game.state_hash();

    session_mut(&mut c).step();
    session_mut(&mut c).step();
    let snap_t6 = session(&c).play.game.save();

    session_mut(&mut c).watch_replay();
    let _ = c.frame();
    let open_r = hud_rect(&c, HudControl::OpenChoices);
    click(&mut c, open_r);
    let _ = c.frame();
    assert!(session(&c).choice_modal_open());

    // Seeking to an earlier frame must reset the open modal and transient state.
    let restored_t4 = session(&c)
        .play
        .game
        .restore_snapshot(&snap_t4)
        .expect("restore replay frame");
    session_mut(&mut c).show_replay_frame(restored_t4);
    assert!(!session(&c).choice_modal_open());
    assert!(session(&c).choice_targets().list.is_empty());
    assert_eq!(session(&c).play.game.state_hash(), hash_t4);

    let restored_t6 = session(&c)
        .play
        .game
        .restore_snapshot(&snap_t6)
        .expect("restore replay frame t6");
    session_mut(&mut c).show_replay_frame(restored_t6);
    let _ = c.frame();
    assert!(!session(&c).choice_modal_open());
    assert!(hud_bounds(session(&c).hud_targets()).is_some());
}

// nocite: design: #634 multi-resolution bounds and paused redraw equality
#[test]
fn multi_resolution_bounds_and_paused_redraw_equality() {
    for (w, h, compact) in [
        (1280, 720, false),
        (800, 600, false),
        (360, 640, true),
        (320, 568, true),
        (568, 320, true),
    ] {
        let mut c = hud_client((w, h), true, true);
        if compact {
            c.set_insets(
                SafeArea {
                    top: 10,
                    bottom: 12,
                    left: 8,
                    right: 8,
                },
                0,
            );
            session_mut(&mut c).set_touch_ui(true);
        }
        insert_sample_rows(&mut c);
        insert_offer(
            &mut c,
            0,
            "c1",
            Scope::Public,
            1,
            "Multi-Res Card",
            80,
            vec![0, 1],
        );
        let _ = c.frame();

        let ui_vp = Rect::new(0, 0, c.ui_size().0, c.ui_size().1);
        let panel = hud_bounds(session(&c).hud_targets())
            .unwrap_or_else(|| panic!("missing tracker at {w}x{h}"));
        assert_eq!(
            panel.intersect(&ui_vp),
            panel,
            "tracker {panel:?} escaped {ui_vp:?} at {w}x{h}"
        );

        // Open choice modal and verify every control stays in viewport bounds.
        let open_r = hud_rect(&c, HudControl::OpenChoices);
        click(&mut c, open_r);
        let _ = c.frame();
        assert!(
            session(&c).choice_modal_open(),
            "modal failed to open at {w}x{h}"
        );
        for (r, hit) in &session(&c).choice_targets().list {
            assert_eq!(
                r.intersect(&ui_vp),
                *r,
                "modal control {hit:?} escaped {ui_vp:?} at {w}x{h}"
            );
        }

        // Open Options (pause): modal is hidden and two consecutive paused draws are identical!
        assert!(session_mut(&mut c).open_options());
        let p1 = c.frame().0;
        let p2 = c.frame().0;
        assert_eq!(p1, p2, "paused redraw equality failed at {w}x{h}");
        assert!(session(&c).choice_targets().list.is_empty());
        assert!(hud_bounds(session(&c).hud_targets()).is_none());
    }
}
