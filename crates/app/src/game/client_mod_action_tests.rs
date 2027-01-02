//! Synthetic skirmishes through the shared desktop, touch and lockstep
//! client. nocite: design #632. Orders use S-0213's normal input stream.

use super::access_tests::{
    click, click_at, client, key, own, session, session_mut, start_by_keyboard_with,
};
use super::mobile_tests::tap_ui;
use super::touch::Phase;
use super::*;
use crate::game::cursor::{Aim, Offer};
use crate::game::play::Tool;
use glasnost_ai::fixture;
use glasnost_map::CellXY;
use glasnost_render::projection::project_lifted;
use glasnost_sim::mod_actions::{self, ModTarget};
use glasnost_sim::orders::Order;
use glasnost_sim::rules::{Kind, SimRules};
use glasnost_sim::world::{Layer, ObjectId, Pos};
use glasnost_ui::hud::{HudHit, TouchAction};
use glasnost_ui::mod_actions::{Binding, Control, bounds};
use serde_json::json;

fn game(size: (i32, i32), mixed: bool) -> Client {
    let mut r = fixture::ruleset();
    let mut defs: glasnost_rules::mod_actions::ModActions = serde_json::from_value(json!({
        "resources": [{"id":"ore","label":"Ore","initial":8,"cap":100}],
        "actions":[
            {"id":"mint","label":"Refine","hotkey":"j","kind":"ability","target":"none",
             "tooltip":"Convert credits into ore","cost":{"credits":3},
             "icon":vec!["101000000001";10],"effect":{"grant":{"id":"ore","amount":2}}},
            {"id":"drop","label":"Reinforce","hotkey":"q","kind":"ability","target":"cell",
             "cost":{"resource":{"id":"ore","amount":3}},
             "effect":{"spawn":{"unit":{"kind":"vehicle","type":"GUNNER"}}}},
            {"id":"patch","label":"Patch","hotkey":"v","kind":"ability","target":"self",
             "actors":[{"kind":"vehicle","type":"MASON"},{"kind":"building","type":"PARADEGROUND"}],
             "charges":3,"cooldown_ticks":12,"effect":{"heal":{"amount":5}}},
            {"id":"aid","label":"Repair","hotkey":"k","kind":"ability","target":"unit",
             "relation":"own","cost":{"credits":3},"effect":{"heal":{"amount":4}}},
            {"id":"forge","label":"Forge","hotkey":"s","kind":"doctrine","target":"none",
             "effect":{"grant":{"id":"ore","amount":2}}},
            {"id":"tools","label":"Tools","kind":"doctrine","target":"none",
             "requires":["forge"],"effect":{"grant":{"id":"ore","amount":3}}},
            {"id":"spot","label":"Illuminate","kind":"ability","target":"cell","range":8,
             "actors":[{"kind":"vehicle","type":"MASON"},{"kind":"building","type":"POWERPLANT"}],
             "effect":{"reveal":{"radius":3}}}
        ]
    }))
    .unwrap();
    if mixed {
        use glasnost_sim::upgrades::{Effect, UpgradeOffer, Upgrades};
        r.sim.general.upgrades = Some(Upgrades {
            xp_per_kill: 3,
            tanks: vec!["GUNNER".to_owned()],
            offers: vec![UpgradeOffer {
                effect: Effect::TankSpeed,
                cost: 4,
                percent: 6,
            }],
        });
        for i in defs.actions.len()..64 {
            let mut action = defs.actions[3].clone();
            action.id = format!("aid{i}");
            action.label = format!("Repair {i}");
            action.hotkey = None;
            defs.actions.push(action);
        }
    }
    r.sim.general.mod_actions = Some(defs);
    let mut c = client((1280, 720), 100);
    let rules = Arc::new(SimRules::new(&r, "synthetic-action-ui"));
    rules.validate_mod_actions().unwrap();
    start_by_keyboard_with(&mut c, rules);
    c.resize(size);
    for _ in 0..5 {
        session_mut(&mut c).step();
    }
    let _ = c.frame();
    c
}

fn global(id: u8) -> Binding {
    Binding { id, source: None }
}

fn rect(c: &Client, control: Control) -> Rect {
    session(c)
        .hud_targets()
        .rect_of(&HudHit::ModAction(control))
        .unwrap_or_else(|| panic!("missing {control:?}"))
}

fn press(c: &mut Client, control: Control) {
    let r = rect(c, control);
    click(c, r);
    let _ = c.frame();
}

fn orders(c: &Client) -> Vec<Order> {
    session(c)
        .play
        .game
        .replay()
        .orders
        .iter()
        .filter_map(|(_, _, o)| {
            if matches!(o, Order::ModAction { .. }) {
                Some(o.clone())
            } else {
                None
            }
        })
        .collect()
}

fn balance(c: &Client) -> u32 {
    let p = &session(c).play;
    mod_actions::resource(p.world(), p.me(), "ore").unwrap()
}

fn network(c: &mut Client) {
    c.net = super::idle_loop_tests::network_game().net;
    let s = session_mut(c);
    s.network = true;
    s.play.outbox = Some(Vec::new());
}

fn assert_no_orders(c: &Client, net: bool) {
    let p = &session(c).play;
    let journal = &p.game.replay().orders;
    assert!(journal.is_empty(), "unexpected orders {journal:?}");
    assert_eq!(p.outbox, net.then(Vec::new));
}

#[test]
fn focused_letters_are_edge_triggered_and_leave_typing_and_routes_alone() {
    // spec: S-0213 claims 16h and 22.
    let mut c = game((1280, 720), false);
    key(&mut c, Key::Char('j'));
    assert!(orders(&c).is_empty());
    press(&mut c, Control::Toggle);
    let frame = c.frame().0;
    assert!(frame.texts().contains(&"[J] Refine"));
    assert!(frame.texts().iter().any(|t| t.contains("3 Ore (have 8)")));
    assert!(
        !session(&c)
            .hud_targets()
            .list
            .iter()
            .any(|(_, h)| matches!(h, HudHit::Upgrade(_)))
    );
    assert!(
        session(&c)
            .hud_targets()
            .rect_of(&HudHit::ModAction(Control::Use(global(5))))
            .is_none()
    );
    let disabled = rect(&c, Control::Info(global(5)));
    let point = Point::new(disabled.x - 12, disabled.centre().y);
    assert_eq!(
        session(&c).hud_targets().hit(point),
        Some(HudHit::ModAction(Control::Panel))
    );
    click_at(&mut c, point);
    assert!(orders(&c).is_empty());
    press(&mut c, Control::Info(global(5)));
    assert!(c.frame().0.texts().contains(&"Requires Forge"));
    press(&mut c, Control::Back);
    c.modifiers(Modifiers {
        force_select: true,
        ..Default::default()
    });
    key(&mut c, Key::Char('j'));
    c.modifiers(Modifiers::default());
    session_mut(&mut c).route_key(true);
    key(&mut c, Key::Char('j'));
    assert!(session(&c).route_held());
    session_mut(&mut c).route_key(false);
    c.net = super::idle_loop_tests::network_game().net;
    c.net.as_mut().unwrap().typing = true;
    key(&mut c, Key::Char('j'));
    c.net = None;
    assert!(orders(&c).is_empty());
    c.key(Key::Char('j'), true);
    assert_eq!(balance(&c), 8);
    session_mut(&mut c).step();
    c.key(Key::Char('j'), true);
    c.key(Key::Char('j'), false);
    assert_eq!(orders(&c), [mod_actions::order(0, None, ModTarget::None)]);
    assert_eq!(balance(&c), 10);
    let _ = c.frame();
    press(&mut c, Control::Use(global(4)));
    session_mut(&mut c).step();
    let _ = c.frame();
    let _ = rect(&c, Control::Use(global(5)));
}

#[test]
fn focused_hotkey_before_redraw_neither_activates_nor_issues_stop() {
    // spec: S-0213 claim 22 and table T2 (S stops, X scatters).
    for net in [false, true] {
        let mut c = game((1280, 720), false);
        if net {
            network(&mut c);
        }
        let id = own(&c, Kind::Vehicle)[0];
        session_mut(&mut c).play.selection = vec![id];
        let _ = c.frame();
        press(&mut c, Control::Toggle);

        // The key helper draws a frame. Give both presses to the same HUD.
        for letter in ['j', 's'] {
            c.key(Key::Char(letter), true);
            c.key(Key::Char(letter), false);
        }
        let mint = mod_actions::order(0, None, ModTarget::None);
        let p = &session(&c).play;
        if net {
            assert_eq!(p.outbox.as_deref().unwrap(), [mint]);
            // An unrelated command still reaches the selected vehicle.
            key(&mut c, Key::Char('x'));
            assert_eq!(
                session(&c).play.outbox.as_ref().unwrap().last(),
                Some(&Order::Scatter { actor: id })
            );
        } else {
            assert_eq!(p.game.replay().orders, [(p.world().tick, p.me(), mint)]);
            // Even once the pending action resolves, activation needs a redraw.
            session_mut(&mut c).step();
            key(&mut c, Key::Char('s'));
            assert_eq!(session(&c).play.game.replay().orders.len(), 1);
            key(&mut c, Key::Char('s'));
            assert_eq!(
                orders(&c).last(),
                Some(&mod_actions::order(4, None, ModTarget::None))
            );
        }
    }
}

#[test]
fn forge_details_consume_s_without_activating_or_stopping() {
    // spec: S-0213 claim 22 and table T2 (S stops).
    for net in [false, true] {
        let mut c = game((1280, 720), false);
        if net {
            network(&mut c);
        }
        let id = own(&c, Kind::Vehicle)[0];
        session_mut(&mut c).play.selection = vec![id];
        let _ = c.frame();
        press(&mut c, Control::Toggle);
        press(&mut c, Control::Info(global(4)));
        assert!(c.frame().0.texts().contains(&"Hotkey S"));

        key(&mut c, Key::Char('s'));
        assert_no_orders(&c, net);
    }
}

#[test]
fn displayed_actor_hotkey_stays_consumed_until_group_recall_is_drawn() {
    // spec: S-0213 claim 22 and table T2, S-0214 claim 33.
    for (net, kind) in [
        (false, "GUNNER"),
        (true, "GUNNER"),
        (false, "MASON"),
        (true, "MASON"),
    ] {
        let mut c = game((1280, 720), false);
        if net {
            network(&mut c);
        }
        c.settings.bindings.rebind(Action::Stop, 'v').unwrap();
        let mason = own(&c, Kind::Vehicle)[0];
        let (cell, _) = ground(&mut c);
        let p = &mut session_mut(&mut c).play;
        p.game.world.obj_mut(mason).unwrap().health -= 30;
        let me = p.me();
        let recalled =
            glasnost_sim::testkit::spawn(&mut p.game.world, Kind::Vehicle, kind, me.0, cell, 0);
        p.game.world.obj_mut(recalled).unwrap().health -= 30;
        p.selection = vec![recalled];
        c.modifiers(Modifiers {
            force_fire: true,
            ..Default::default()
        });
        key(&mut c, Key::Char('1'));
        c.modifiers(Modifiers::default());

        session_mut(&mut c).play.selection = vec![mason];
        let _ = c.frame();
        press(&mut c, Control::Toggle);
        assert!(c.frame().0.texts().contains(&"[V] Patch"));

        // Recall without drawing a frame between the digit and V.
        c.key(Key::Char('1'), true);
        c.key(Key::Char('1'), false);
        assert_eq!(session(&c).play.selection, [recalled]);
        key(&mut c, Key::Char('v'));
        assert_no_orders(&c, net);

        // Once drawn, V repairs a second eligible actor or falls back to Stop.
        key(&mut c, Key::Char('v'));
        let p = &session(&c).play;
        let expected = if kind == "MASON" {
            mod_actions::order(2, Some(recalled), ModTarget::SelfActor)
        } else {
            Order::Stop { actor: recalled }
        };
        if net {
            assert_eq!(p.outbox.as_deref().unwrap(), [expected]);
        } else {
            assert_eq!(p.game.replay().orders, [(p.world().tick, p.me(), expected)]);
        }
    }
}

#[test]
fn single_source_self_and_visible_unit_use_the_same_order_stream() {
    // spec: S-0214 claim 35, S-0409 claim 17.
    let mut c = game((1280, 720), false);
    let id = own(&c, Kind::Vehicle)
        .into_iter()
        .find(|&id| {
            let w = session(&c).play.world();
            Some(w.obj(id).unwrap().type_index) == w.rules().index_of(Kind::Vehicle, "MASON")
        })
        .unwrap();
    let s = session_mut(&mut c);
    let me = s.play.me();
    let o = s.play.game.world.obj_mut(id).unwrap();
    o.health -= 30;
    let pos = o.pos;
    glasnost_sim::econ::shroud::area_reveal(&mut s.play.game.world, me, pos, 6);
    s.play.selection = vec![id];
    let _ = c.frame();
    press(&mut c, Control::Toggle);
    let b = Binding {
        id: 2,
        source: Some(id),
    };
    press(&mut c, Control::Use(b));
    assert_eq!(
        orders(&c),
        [mod_actions::order(2, Some(id), ModTarget::SelfActor)]
    );
    session_mut(&mut c).step();
    let frame = c.frame().0;
    assert!(
        frame
            .texts()
            .iter()
            .any(|t| t.contains("ticks") && t.contains("2 left"))
    );
    key(&mut c, Key::Char('k'));
    let p = pixel(session(&c), pos);
    assert_eq!(session_mut(&mut c).under(p).1, Some(id));
    click_at(&mut c, p);
    assert_eq!(
        orders(&c).last(),
        Some(&mod_actions::order(3, None, ModTarget::Unit(id)))
    );
    // The pending order takes priority over selection hints until its step.
    session_mut(&mut c).step();
    let other = ObjectId(id.0 + 1);
    session_mut(&mut c).play.selection = vec![id, other];
    let _ = c.frame();
    press(&mut c, Control::Toggle);
    assert!(c.frame().0.texts().contains(&"Select one actor"));
    assert!(
        session(&c)
            .hud_targets()
            .rect_of(&HudHit::ModAction(Control::Info(b)))
            .is_none()
    );
}

#[test]
fn narrow_and_desktop_pages_include_legacy_and_full_touch_details() {
    for size in [(1280, 720), (390, 844), (844, 390), (320, 280)] {
        let mut c = game(size, true);
        c.set_insets(
            SafeArea {
                left: 12,
                right: 12,
                bottom: 14,
                ..Default::default()
            },
            0,
        );
        let _ = c.frame();
        if bounds(session(&c).hud_targets()).is_none() {
            let r = session(&c)
                .hud_targets()
                .rect_of(&HudHit::Touch(TouchAction::ToggleDrawer))
                .unwrap();
            tap_ui(&mut c, r, 10);
        }
        let tap = |c: &mut Client, control, t| {
            let r = rect(c, control);
            tap_ui(c, r, t);
        };
        tap(&mut c, Control::Toggle, 110);
        let panel = bounds(session(&c).hud_targets()).unwrap();
        assert!(panel.x >= 12 && panel.right() <= size.0 - 12 && panel.bottom() <= size.1 - 14);
        for (r, hit) in &session(&c).hud_targets().list {
            if matches!(hit, HudHit::Touch(_) | HudHit::Radar) {
                assert!(panel.intersect(r).is_empty(), "{size:?} {r:?} {hit:?}");
            }
        }
        tap(&mut c, Control::Info(global(0)), 210);
        let frame = c.frame().0;
        assert!(frame.texts().iter().any(|s| s.contains("Convert")));
        tap(&mut c, Control::Back, 310);
        // Previous wraps to the last page, even on a one-row viewport.
        let previous = session(&c)
            .hud_targets()
            .list
            .iter()
            .find_map(|(_, hit)| match hit {
                HudHit::ModAction(control @ Control::Previous(_)) => Some(*control),
                _ => None,
            })
            .unwrap();
        tap(&mut c, previous, 410);
        assert!(c.frame().0.texts().contains(&"Tank speed +6%"));
        assert!(orders(&c).is_empty());
    }
}

#[test]
fn held_presses_cannot_follow_a_page_resize_selection_or_replacement() {
    for touch in [false, true] {
        for change in 0..4 {
            let mut c = game((960, 600), true);
            press(&mut c, Control::Toggle);
            let p = rect(&c, Control::Use(global(0))).centre();
            if touch {
                c.touch(Phase::Start, 1, p, 10, Modifiers::default());
            } else {
                c.pointer_down(Button::Left, p);
            }
            match change {
                0 => {
                    c.pointer_moved(p);
                    c.wheel(-1);
                }
                1 => c.resize((960, 601)),
                2 => {
                    let id = own(&c, Kind::Vehicle)[0];
                    session_mut(&mut c).play.selection = vec![id];
                }
                _ => {
                    let g = &session(&c).play.game;
                    let restored = g.restore_snapshot(&g.save()).unwrap();
                    session_mut(&mut c).replace_game(restored);
                }
            }
            let _ = c.frame();
            if touch {
                c.touch(Phase::End, 1, p, 30, Modifiers::default());
            } else {
                c.pointer_up(Button::Left, p, Modifiers::default());
            }
            assert!(orders(&c).is_empty(), "{touch} {change}");
        }
    }
}

// spec: S-0101 F1 and F2, S-0214 claim 35.
fn pixel(s: &Session, pos: Pos) -> Point {
    let (x, y) = project_lifted(pos.x, pos.y, pos.z);
    let v = s.view();
    let m = s.map_rect();
    Point::new(x - v.origin.0 + m.x, y - v.origin.1 + m.y)
}

fn ground(c: &mut Client) -> (CellXY, Point) {
    let id = own(c, Kind::Vehicle)[0];
    let s = session_mut(c);
    let me = s.play.me();
    let pos = s.play.world().obj(id).unwrap().pos;
    glasnost_sim::econ::shroud::area_reveal(&mut s.play.game.world, me, pos, 8);
    for dx in [-4, 4, -3, 3] {
        let cell = CellXY::new(pos.cell().x + dx, pos.cell().y);
        let p = pixel(s, Pos::centre(cell, 0));
        if s.on_map(p)
            && s.under(p) == (cell, None)
            && s.play.world().cells.usable(cell)
            && s.play.world().cells.occ[s.play.world().cells.idx(cell).unwrap()][0].empty()
        {
            return (cell, p);
        }
    }
    panic!("expected clear synthetic ground");
}

#[test]
fn hidden_occupancy_has_no_cursor_or_submission_side_channel() {
    // spec: S-0214 claim 35, S-0516 claim 26, S-0409 claim 17,
    // spec: S-0209 claim 1, S-0213 claims 1-3.
    for net in [false, true] {
        for hidden in ["empty", "cloaked", "claimed"] {
            let mut c = game((1280, 720), false);
            if net {
                network(&mut c);
            }
            let (cell, p) = ground(&mut c);
            let s = session_mut(&mut c);
            let enemy = s.play.game.ai_houses()[0];
            let me = s.play.me();
            let w = &mut s.play.game.world;
            if hidden == "cloaked" {
                let id = glasnost_sim::testkit::spawn(w, Kind::Vehicle, "GUNNER", enemy.0, cell, 0);
                w.obj_mut(id).unwrap().cloak.state = glasnost_sim::cloak::CloakState::Cloaked;
                assert!(!glasnost_sim::cloak::senses(w, Some(me), id));
            } else if hidden == "claimed" {
                w.cells.claim_vehicle(cell, Layer::Ground, true);
            }
            press(&mut c, Control::Toggle);
            press(&mut c, Control::Use(global(1)));
            assert_eq!(
                session_mut(&mut c).offer(p),
                Some((Offer::Aim(Aim::ForceShield), false))
            );
            click_at(&mut c, p);
            let expected = mod_actions::order(1, None, ModTarget::Cell(cell));
            assert_eq!(balance(&c), 8);
            if net {
                let s = session_mut(&mut c);
                assert_eq!(
                    s.play.outbox.as_deref().unwrap(),
                    std::slice::from_ref(&expected)
                );
                assert_eq!(s.pending_action(), Some(&expected));
                s.submit_or_arm_action("mint", None);
                assert_eq!(s.play.outbox.as_ref().unwrap().len(), 1);
                for n in 1..=32 {
                    c.net_tick(n * 200);
                    if session(&c).pending_action().is_none() {
                        break;
                    }
                    assert_eq!(balance(&c), 8);
                }
                assert!(session(&c).pending_action().is_none());
            } else {
                session_mut(&mut c).step();
            }
            let frame = c.frame().0;
            assert!(
                session(&c)
                    .hud_targets()
                    .rect_of(&HudHit::ModAction(Control::Cancel))
                    .is_none()
            );
            if hidden == "empty" {
                assert_eq!(orders(&c), [expected]);
                assert_eq!(balance(&c), 5);
            } else {
                assert!(orders(&c).is_empty());
                assert_eq!(balance(&c), 8);
                assert!(frame.texts().contains(&"Action refused"));
            }
        }
    }
}

#[test]
fn cancel_or_lost_play_authority_retires_the_gesture() {
    // spec: S-0214 claim 28. No cancellation orders and no deselection.
    for event in 0..8 {
        let mut c = game((960, 600), false);
        let (_, p) = ground(&mut c);
        let id = own(&c, Kind::Vehicle)[0];
        session_mut(&mut c).play.selection = vec![id];
        let _ = c.frame();
        press(&mut c, Control::Toggle);
        key(&mut c, Key::Char('q'));
        let _ = rect(&c, Control::Cancel);
        match event {
            0 => {
                key(&mut c, Key::Escape);
                assert!(!session(&c).paused);
            }
            1 => {
                c.pointer_down(Button::Right, p);
                c.pointer_up(Button::Right, p, Modifiers::default());
                assert_eq!(session(&c).play.selection, [id]);
            }
            2 => {
                c.touch(Phase::Start, 1, p, 10, Modifiers::default());
                c.touch(Phase::Cancel, 1, p, 20, Modifiers::default());
            }
            3 => session_mut(&mut c).play.tool = Tool::Beacon,
            4 => session_mut(&mut c).play.selection.clear(),
            5 => {
                assert!(session_mut(&mut c).open_options());
            }
            6 => session_mut(&mut c).orders_live = false,
            _ => session_mut(&mut c).play.replaying = true,
        }
        let _ = c.frame();
        assert!(
            session(&c)
                .hud_targets()
                .rect_of(&HudHit::ModAction(Control::Cancel))
                .is_none()
        );
        session_mut(&mut c).submit_or_arm_action("unknown", None);
        if event >= 5 {
            session_mut(&mut c).submit_or_arm_action("mint", None);
        }
        assert!(orders(&c).is_empty());
    }
}

#[test]
fn response_requires_the_local_slot_and_exact_order_even_on_refusal() {
    // nocite: design #632. A remote identical activation cannot free our slot.
    use super::net::action_response;
    let request = mod_actions::order(3, None, ModTarget::Unit(ObjectId(23)));
    let applied = |slot, order, taken| glasnost_net::Applied {
        slot,
        house: HouseId(slot),
        order,
        taken,
    };
    let mut replies = vec![
        applied(2, request.clone(), true),
        glasnost_net::Applied {
            house: HouseId(2),
            ..applied(1, request.clone(), false)
        },
        applied(
            1,
            mod_actions::order(3, None, ModTarget::Unit(ObjectId(17))),
            true,
        ),
        applied(
            1,
            mod_actions::order(3, Some(ObjectId(9)), ModTarget::Unit(ObjectId(23))),
            false,
        ),
    ];
    assert_eq!(action_response(1, HouseId(1), &request, &replies), None);
    replies.push(applied(1, request.clone(), false));
    assert_eq!(
        action_response(1, HouseId(1), &request, &replies),
        Some(false)
    );
}

#[test]
fn admitted_repair_refused_at_application_reports_only_to_its_submitter() {
    // spec: S-0213 claims 1, 3 and 13, S-0405 claims 8 and 10. The
    // preceding switch is still pending when the repair is admitted.
    for net in [false, true] {
        let mut c = game((1280, 720), false);
        if net {
            network(&mut c);
        }
        let s = session_mut(&mut c);
        let h = s.play.me();
        let w = &mut s.play.game.world;
        let id = glasnost_sim::testkit::spawn(
            w,
            Kind::Building,
            "PARADEGROUND",
            h.0,
            fixture::at(0, 0),
            0,
        );
        w.obj_mut(id).unwrap().health -= 30;
        let health = w.obj(id).unwrap().health;
        s.play.selection = vec![id];
        assert_eq!(s.play.issue(vec![Order::PowerOff { actor: id }]), 1);
        s.submit_or_arm_action("patch", Some(id));
        let order = mod_actions::order(2, Some(id), ModTarget::SelfActor);
        assert_eq!(s.pending_action(), Some(&order));
        if net {
            let _ = c.frame();
            press(&mut c, Control::Toggle);
            press(&mut c, Control::Info(global(0)));
            for n in 1..=32 {
                c.net_tick(n * 200);
                if session(&c).pending_action().is_none() {
                    break;
                }
            }
        } else {
            s.step();
        }
        assert_eq!(orders(&c), [order], "admitted before the switch");
        assert!(session(&c).pending_action().is_none());
        let g = &session(&c).play.game;
        assert_eq!(g.world.failed_mod_actions, [h]);
        assert_eq!(g.world.obj(id).unwrap().health, health);
        let restored = g.restore_snapshot(&g.save()).unwrap();
        assert!(restored.world.failed_mod_actions.is_empty());
        assert_eq!(restored.state_hash(), g.state_hash());
        let frame = c.frame().0;
        assert!(
            frame.texts().contains(&"Action refused"),
            "network={net}: {:?}",
            frame.texts()
        );
        if net {
            assert!(c.net_tick(10_000));
        } else {
            session_mut(&mut c).step();
        }
        assert!(session(&c).play.world().failed_mod_actions.is_empty());
    }
}

#[test]
fn untracked_failures_do_not_report_a_local_refusal() {
    // spec: S-0213 claims 1 and 3. Replay or snapshot admission alone
    // does not mean this client requested the order.
    for local in [false, true] {
        let mut c = game((1280, 720), false);
        let s = session_mut(&mut c);
        let h = if local {
            s.play.me()
        } else {
            s.play.game.ai_houses()[0]
        };
        assert!(
            s.play
                .game
                .issue(h, mod_actions::order(0, None, ModTarget::None))
        );
        s.play.game.world.houses[usize::from(h.0)].credits = 0;
        if !local {
            s.submit_or_arm_action("mint", None);
        }
        s.step();
        assert_eq!(s.play.world().failed_mod_actions, [h]);
        assert_eq!(balance(&c), if local { 8 } else { 10 });
        assert!(!c.frame().0.texts().contains(&"Action refused"));
    }
}

#[test]
fn no_private_orders_from_read_only_views_or_a_missing_network_sink() {
    // spec: S-0414 claims 5, 6, 11. The client also blocks stale HUD targets.
    let mut c = game((960, 600), false);
    let s = session_mut(&mut c);
    let h = s.play.me();
    s.play.local = None;
    s.submit_or_arm_action("mint", None);
    s.play.local = Some(h);
    s.network = true;
    s.submit_or_arm_action("mint", None);
    assert!(s.pending_action().is_none());
    assert!(orders(&c).is_empty());
    network(&mut c);
    let s = session_mut(&mut c);
    s.submit_or_arm_action("mint", None);
    assert!(s.pending_action().is_some());
    let restored = s.play.game.restore_snapshot(&s.play.game.save()).unwrap();
    s.replace_game(restored);
    assert!(s.pending_action().is_none());
    assert!(s.play.outbox.as_ref().unwrap().is_empty());
    s.play.game.world.houses[usize::from(h.0)]
        .econ
        .result
        .defeated = true;
    s.submit_or_arm_action("mint", None);
    assert!(s.play.outbox.as_ref().unwrap().is_empty());
    let _ = c.frame();
    assert!(bounds(session(&c).hud_targets()).is_none());
}

#[test]
fn touch_map_tap_submits_once_and_a_cancelled_contact_cannot_rearm() {
    // spec: S-0214 claims 28 and 35. A cancelled gesture also suppresses
    // the recognizer's later synthetic release.
    let mut c = game((390, 844), false);
    let (cell, p) = ground(&mut c);
    let toggle = rect(&c, Control::Toggle);
    tap_ui(&mut c, toggle, 20);
    let row = rect(&c, Control::Use(global(1)));
    tap_ui(&mut c, row, 120);
    c.touch(Phase::Start, 1, p, 220, Modifiers::default());
    c.touch(Phase::Cancel, 1, p, 250, Modifiers::default());
    c.touch(Phase::End, 1, p, 260, Modifiers::default());
    assert!(orders(&c).is_empty());
    let _ = c.frame();
    tap_ui(&mut c, toggle, 320);
    tap_ui(&mut c, row, 420);
    c.touch(Phase::Start, 1, p, 520, Modifiers::default());
    c.touch(Phase::End, 1, p, 550, Modifiers::default());
    assert_eq!(
        orders(&c),
        [mod_actions::order(1, None, ModTarget::Cell(cell))]
    );
}

#[test]
fn portrait_cancel_tap_cannot_turn_into_deploy_when_funds_run_out() {
    // spec: S-0214 claim 28, S-0213 claim 10. The two pills share pixels
    // while no control groups are assigned, and the tap fires on lift.
    for stale in [false, true] {
        let mut c = game((390, 844), false);
        let id = own(&c, Kind::Vehicle)[0];
        let s = session_mut(&mut c);
        s.set_touch_ui(true);
        s.play.selection = vec![id];
        let _ = c.frame();
        let pill = |c: &Client, action| {
            session(c)
                .hud_targets()
                .rect_of(&HudHit::Touch(action))
                .unwrap()
        };
        let deploy = pill(&c, TouchAction::Deploy);
        session_mut(&mut c).submit_or_arm_action("aid", None);
        let _ = c.frame();
        let cancel = pill(&c, TouchAction::Cancel);
        let shared = deploy.intersect(&cancel);
        assert!(!shared.is_empty());
        assert_eq!(
            session(&c).hud_targets().hit(shared.centre()),
            Some(HudHit::ModAction(Control::Cancel))
        );
        let p = c.ui_scale().rect(shared).centre();
        c.touch(Phase::Start, 1, p, 10, Modifiers::default());
        if stale {
            let s = session_mut(&mut c);
            let h = s.play.me();
            s.play.game.world.houses[usize::from(h.0)].credits = 0;
            let _ = c.frame();
            assert_eq!(pill(&c, TouchAction::Deploy), deploy);
        }
        c.touch(Phase::End, 1, p, 50, Modifiers::default());
        let _ = c.frame();
        assert_eq!(session(&c).play.selection, [id]);
        assert_eq!(pill(&c, TouchAction::Deploy), deploy);
        assert!(session(&c).play.game.replay().orders.is_empty());
        tap_ui(&mut c, deploy, 120);
        assert!(matches!(session(&c).play.game.replay().orders.last(),
            Some((_, _, Order::Deploy { actor })) if *actor == id));
    }
}

#[test]
fn a_source_lost_between_press_and_release_never_retargets_or_clicks_through() {
    // spec: S-0214 claim 35, S-0409 claim 17. Only the original living
    // actor may give the order, even while the old selection is on screen.
    for captured in [false, true] {
        let mut c = game((1280, 720), false);
        let (_, point) = ground(&mut c);
        let s = session_mut(&mut c);
        let enemy = s.play.game.ai_houses()[0];
        let h = s.play.me();
        let id = glasnost_sim::testkit::spawn(
            &mut s.play.game.world,
            Kind::Vehicle,
            "MASON",
            h.0,
            fixture::at(0, 0),
            0,
        );
        s.play.selection = vec![id];
        let _ = c.frame();
        press(&mut c, Control::Toggle);
        let binding = Binding {
            id: 6,
            source: Some(id),
        };
        // The extra actor action may be on the next page.
        if session(&c)
            .hud_targets()
            .rect_of(&HudHit::ModAction(Control::Use(binding)))
            .is_none()
        {
            press(&mut c, Control::Next(1));
        }
        press(&mut c, Control::Use(binding));
        c.pointer_down(Button::Left, point);
        let obj = session_mut(&mut c).play.game.world.obj_mut(id).unwrap();
        if captured {
            obj.owner = Some(enemy);
        } else {
            obj.health = 0;
        }
        c.pointer_up(Button::Left, point, Modifiers::default());
        let _ = c.frame();
        assert_eq!(session(&c).play.selection, [id]);
        assert!(
            session(&c)
                .hud_targets()
                .rect_of(&HudHit::ModAction(Control::Cancel))
                .is_none()
        );
        assert!(orders(&c).is_empty());
    }
}

#[test]
fn compact_actions_leave_timers_radar_and_notice_lines_clear() {
    // nocite: design #632. Occupied HUD rectangles share logical pixels,
    // including the custom bitmap and the disabled part of each row.
    use glasnost_ui::draw::Prim;
    use glasnost_ui::mod_actions::{Panel, View, view};
    use glasnost_ui::widget::Targets;
    let c = game((960, 600), false);
    let play = &session(&c).play;
    let map = Rect::new(12, 16, 294, 246);
    let timers = Rect::new(163, 16, 143, 86);
    let radar = Rect::new(184, 104, 116, 38);
    let pills = Rect::new(16, 212, 180, 44);
    let mut targets = Targets::new();
    targets.push_hit(radar, HudHit::Radar);
    targets.push_hit(pills, HudHit::Touch(TouchAction::Panel));
    let (draw, bindings) = view(
        play.world(),
        play.me(),
        map,
        timers,
        Panel {
            open: true,
            ..Default::default()
        },
        View {
            selection: &[],
            pending: None,
            purchase: None,
            hover: None,
        },
        &mut targets,
    );
    assert!(bindings.contains(&global(0)));
    let panel = bounds(&targets).unwrap();
    let notices = glasnost_ui::upgrades::notice_area(map, timers, &targets).unwrap();
    assert!(!notices.is_empty());
    for r in [timers, radar, pills, notices] {
        assert!(panel.intersect(&r).is_empty(), "{panel:?} overlaps {r:?}");
    }
    let row = targets
        .rect_of(&HudHit::ModAction(Control::Use(global(0))))
        .unwrap();
    let ink = draw
        .prims
        .iter()
        .filter(|prim| {
            matches!(prim,
                Prim::Fill { rect, rgba } if *rgba == colour::ACCENT && row.contains(rect.centre())
            )
        })
        .count();
    assert_eq!(ink, 30, "three lit pixels in each of ten synthetic rows");
}
