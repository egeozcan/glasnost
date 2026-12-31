//! Run the experience panel through the shared client, including touch
//! gesture recognition and keyboard focus. Combat uses invented units.

use super::access_tests::{click, client, key, own, session, session_mut, start_by_keyboard_with};
use super::mobile_tests::tap_ui;
use super::touch::Phase;
use super::*;
use crate::game::play::Tool;
use glasnost_ai::fixture;
use glasnost_sim::combat::damage::{self, Hit};
use glasnost_sim::orders::Order;
use glasnost_sim::rules::{Kind, SimRules};
use glasnost_sim::testkit;
use glasnost_sim::upgrades::{self, Effect, UpgradeOffer, Upgrades};
use glasnost_ui::hud::{HudHit, TouchAction};
use glasnost_ui::upgrades::Action;

fn game(size: (i32, i32)) -> Client {
    game_with_reward(size, 10)
}

fn game_with_reward(size: (i32, i32), xp_per_kill: u16) -> Client {
    let mut r = fixture::ruleset();
    // Two timer types per side for the crowded landscape case. Neither
    // appears until the test grants it.
    let sw = r.sim.superweapons.get_mut("MEGATON").unwrap();
    sw.show_timer = Some(true);
    sw.recharge_time = Some(glasnost_rules::sim::Decimal("11".into()));
    let mut second = sw.clone();
    second.recharge_time = Some(glasnost_rules::sim::Decimal("10.5".into()));
    r.sim.superweapons.insert("BEACON".into(), second);
    r.registries
        .get_mut("superweapons")
        .unwrap()
        .push("BEACON".into());
    r.sim.general.upgrades = Some(Upgrades {
        xp_per_kill,
        tanks: vec!["GUNNER".into()],
        offers: vec![
            UpgradeOffer {
                effect: Effect::TankSpeed,
                cost: 20,
                percent: 5,
            },
            UpgradeOffer {
                effect: Effect::InfantryDiscount,
                cost: 20,
                percent: 10,
            },
            UpgradeOffer {
                effect: Effect::TankDiscount,
                cost: 40,
                percent: 8,
            },
        ],
    });
    let mut c = client((1280, 720), 100);
    start_by_keyboard_with(&mut c, Arc::new(SimRules::new(&r, "upgrade-test")));
    c.resize(size);
    for _ in 0..5 {
        session_mut(&mut c).step();
    }
    let _ = c.frame();
    c
}

fn target(c: &Client, action: Action) -> Rect {
    session(c)
        .hud_targets()
        .rect_of(&HudHit::Upgrade(action))
        .unwrap_or_else(|| panic!("missing upgrade control {action:?}"))
}

fn earn(c: &mut Client) {
    earn_kills(c, 2);
}

fn earn_kills(c: &mut Client, kills: usize) {
    let s = session_mut(c);
    let me = s.play.me();
    let enemy = s.play.game.ai_houses()[0];
    let w = &mut s.play.game.world;
    for _ in 0..kills {
        let v = testkit::spawn(
            w,
            Kind::Vehicle,
            "GUNNER",
            enemy.0,
            testkit::mid(fixture::SIZE, 0, 6),
            0,
        );
        damage::apply(
            w,
            v,
            Hit {
                amount: 10000,
                warhead: None,
                distance: 0,
                attacker: None,
                house: Some(me),
                ignore_defences: true,
                no_escape: true,
            },
        );
    }
    let _ = c.frame();
}

fn purchases(c: &Client) -> usize {
    session(c)
        .play
        .game
        .replay()
        .orders
        .iter()
        .filter(|(_, _, o)| matches!(o, Order::BuyUpgrade(_)))
        .count()
}

#[test]
fn the_button_and_rows_share_keyboard_focus_and_never_steal_a_selection() {
    let mut c = game((1280, 720));
    let selected = own(&c, Kind::Vehicle);
    session_mut(&mut c).play.selection = selected.clone();
    let button = target(&c, Action::Toggle);
    click(&mut c, button);
    let d = c.frame().0;
    for text in [
        "0 XP",
        "+10 XP per enemy unit",
        "Tank speed +5%",
        "Infantry cost -10%",
        "Tank cost -8%",
        "20 XP",
        "40 XP",
        "Need 20 XP",
    ] {
        assert!(
            d.texts().contains(&text),
            "missing {text} in {:?}",
            d.texts()
        );
    }
    earn(&mut c);
    let buy = Action::Buy(Effect::InfantryDiscount);
    let row = target(&c, buy);
    c.pointer_down(Button::Right, row.centre());
    c.pointer_up(Button::Right, row.centre(), Modifiers::default());
    c.pointer_down(Button::Left, row.centre());
    c.pointer_up(Button::Left, button.centre(), Modifiers::default());
    assert_eq!(purchases(&c), 0);
    for _ in 0..session(&c).hud_targets().list.len() {
        key(&mut c, Key::Tab);
        if session(&c).sidebar_focus() == Some(HudHit::Upgrade(buy)) {
            break;
        }
    }
    assert_eq!(session(&c).sidebar_focus(), Some(HudHit::Upgrade(buy)));
    key(&mut c, Key::Space);
    session_mut(&mut c).step();
    let d = c.frame().0;
    assert!(d.texts().contains(&"Owned"));
    assert!(d.texts().contains(&"0 XP"));
    click(&mut c, row);
    assert_eq!(purchases(&c), 1);
    assert_eq!(session(&c).play.selection, selected);
    key(&mut c, Key::Escape);
    assert!(session(&c).paused);
    assert!(
        session(&c)
            .hud_targets()
            .rect_of(&HudHit::Upgrade(Action::Toggle))
            .is_none()
    );
    key(&mut c, Key::Escape);
    assert!(
        !c.frame().0.texts().contains(&"Owned"),
        "options closed the panel"
    );
}

#[test]
fn changing_affordability_or_crossing_a_row_while_held_cancels_the_purchase() {
    for finger in [false, true] {
        let mut c = game((390, 844));
        let button = target(&c, Action::Toggle);
        tap_ui(&mut c, button, 20);
        let panel = target(&c, Action::Panel);
        let at = Point::new(panel.centre().x, panel.y + 55);
        let contact = |c: &mut Client, down, p, ms| {
            if finger {
                c.touch(
                    if down { Phase::Start } else { Phase::End },
                    1,
                    p,
                    ms,
                    Modifiers::default(),
                );
            } else if down {
                c.pointer_down(Button::Left, p);
            } else {
                c.pointer_up(Button::Left, p, Modifiers::default());
            }
        };
        contact(&mut c, true, at, 120);
        earn(&mut c);
        let speed = target(&c, Action::Buy(Effect::TankSpeed));
        assert!(speed.contains(at));
        contact(&mut c, false, at, 160);
        assert_eq!(purchases(&c), 0);
        let edge = Point::new(speed.centre().x, speed.bottom() - 1);
        contact(&mut c, true, edge, 240);
        contact(&mut c, false, Point::new(edge.x, edge.y + 2), 280);
        assert_eq!(purchases(&c), 0);
        contact(&mut c, true, at, 330);
        contact(&mut c, false, at, 370);
        assert_eq!(purchases(&c), 1);
        session_mut(&mut c).step();
        let play = &session(&c).play;
        assert!(
            upgrades::account(play.world(), play.me())
                .unwrap()
                .owns(Effect::TankSpeed)
        );
    }
}

#[test]
fn a_network_purchase_waits_for_its_lockstep_tick_before_allowing_another() {
    let mut c = game((960, 600));
    c.net = super::idle_loop_tests::network_game().net;
    let s = session_mut(&mut c);
    s.network = true;
    s.play.outbox = Some(Vec::new());
    earn_kills(&mut c, 4);
    let badge = target(&c, Action::Toggle);
    click(&mut c, badge);
    let _ = c.frame();
    let speed = target(&c, Action::Buy(Effect::TankSpeed));
    let infantry = target(&c, Action::Buy(Effect::InfantryDiscount));
    // A rejoining player may see an old frame while the room catches up.
    // Reject that click and remove the purchase targets until readmission.
    session_mut(&mut c).orders_live = false;
    click(&mut c, speed);
    assert!(session(&c).play.outbox.as_ref().unwrap().is_empty());
    assert!(!c.frame().0.texts().contains(&"Buy"));
    session_mut(&mut c).orders_live = true;
    let _ = c.frame();
    assert_eq!(target(&c, Action::Buy(Effect::TankSpeed)), speed);
    click(&mut c, speed);
    // Even stale targets in the same frame must not queue a second order.
    click(&mut c, speed);
    click(&mut c, infantry);
    assert_eq!(session(&c).play.outbox.as_ref().unwrap().len(), 1);
    let mut drained = false;
    for tick in 1..=32 {
        let frame = c.frame().0;
        if purchases(&c) != 0 {
            assert!(drained);
            assert_eq!(purchases(&c), 1);
            assert!(frame.texts().contains(&"Owned"));
            let _ = target(&c, Action::Buy(Effect::InfantryDiscount));
            return;
        }
        assert!(frame.texts().contains(&"Pending"));
        assert!(frame.texts().contains(&"Wait"));
        assert!(!frame.texts().contains(&"Buy"));
        let p = &session(&c).play;
        assert_eq!(upgrades::account(p.world(), p.me()).unwrap().xp, 40);
        drained |= p.outbox.as_ref().unwrap().is_empty();
        click(&mut c, infantry);
        c.net_tick(tick * 200);
    }
    panic!("the lockstep did not resolve the purchase");
}

#[test]
fn compact_taps_leave_box_selection_and_aiming_alone() {
    let mut c = game((390, 844));
    let select = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleBoxSelect))
        .unwrap();
    tap_ui(&mut c, select, 10);
    assert!(session(&c).box_select_armed());
    let button = target(&c, Action::Toggle);
    tap_ui(&mut c, button, 110);
    assert!(session(&c).box_select_armed());
    let panel = target(&c, Action::Panel);
    tap_ui(&mut c, panel, 210);
    assert!(session(&c).box_select_armed());
    session_mut(&mut c).disarm_box_select();
    let yard = glasnost_sim::econ::TypeRef {
        kind: Kind::Building,
        index: 0,
    };
    for tool in [
        Tool::Place(yard),
        Tool::Superweapon {
            sw: 0,
            from_source: false,
        },
    ] {
        session_mut(&mut c).play.tool = tool;
        let _ = c.frame();
        let s = session_mut(&mut c);
        assert!(s.touch_aim_tap(Point::new(195, 205)));
        let position = s.aim_cell().unwrap();
        let panel = target(&c, Action::Panel);
        tap_ui(&mut c, panel, 310);
        assert_eq!(session(&c).play.tool, tool);
        assert_eq!(session(&c).aim_cell(), Some(position));
    }
    assert_eq!(purchases(&c), 0);
}

#[test]
fn no_purchase_targets_for_watch_replays_defeat_or_ordinary_skirmishes() {
    let mut c = game((640, 480));
    let me = session(&c).play.me();
    let absent = |c: &mut Client| {
        let _ = c.frame();
        assert!(
            !session(c)
                .hud_targets()
                .list
                .iter()
                .any(|(_, hit)| matches!(hit, HudHit::Upgrade(_)))
        );
    };
    session_mut(&mut c).play.replaying = true;
    absent(&mut c);
    session_mut(&mut c).play.replaying = false;
    session_mut(&mut c).play.local = None;
    absent(&mut c);
    session_mut(&mut c).play.local = Some(me);
    session_mut(&mut c).play.game.world.houses[usize::from(me.0)]
        .econ
        .result
        .defeated = true;
    absent(&mut c);
    let mut plain = client((960, 600), 100);
    super::access_tests::start_by_keyboard(&mut plain);
    absent(&mut plain);
}

#[test]
fn the_infantry_sidebar_displays_the_new_purchase_price() {
    use glasnost_sim::econ::TypeRef;
    let mut c = game((960, 600));
    let s = session_mut(&mut c);
    let me = s.play.me();
    testkit::spawn(
        &mut s.play.game.world,
        Kind::Building,
        "PARADEGROUND",
        me.0,
        fixture::at(0, 0),
        0,
    );
    for _ in 0..50 {
        s.step();
    }
    let price = |c: &Client| {
        let w = session(c).play.world();
        let troop = TypeRef {
            kind: Kind::Infantry,
            index: w.rules().index_of(Kind::Infantry, "WALKER").unwrap(),
        };
        let sidebar = glasnost_ui::hud::model(w, me, 2, 0, &|_| String::new(), &|_| None);
        sidebar
            .cameos
            .iter()
            .find(|tile| tile.entry == glasnost_ui::hud::Entry::Type(troop))
            .unwrap()
            .price
    };
    let before = price(&c);
    assert!(before > 0);
    earn(&mut c);
    for action in [Action::Toggle, Action::Buy(Effect::InfantryDiscount)] {
        let _ = c.frame();
        let rect = target(&c, action);
        click(&mut c, rect);
    }
    session_mut(&mut c).step();
    assert_eq!(price(&c), before * 90 / 100);
}

#[test]
fn a_large_balance_and_a_custom_reward_fit_in_the_narrow_panel() {
    let mut c = game_with_reward((320, 480), 999);
    c.set_insets(
        SafeArea {
            left: 40,
            right: 40,
            ..SafeArea::ZERO
        },
        0,
    );
    earn_kills(&mut c, 101);
    let button = target(&c, Action::Toggle);
    tap_ui(&mut c, button, 20);
    let frame = c.frame().0;
    for text in [
        "100899 XP",
        "+999 XP / kill",
        "Infantry cost -10%",
        "40 XP",
        "Buy",
    ] {
        assert!(
            frame.texts().contains(&text),
            "missing {text} in {:?}",
            frame.texts()
        );
    }
}

#[test]
fn the_latest_status_message_stays_visible_when_the_panel_opens() {
    use crate::game::{play::Message, status_font};
    use glasnost_ui::draw::Prim;
    let mut c = game((320, 280));
    let drawer = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleDrawer))
        .unwrap();
    tap_ui(&mut c, drawer, 10);
    let button = target(&c, Action::Toggle);
    let p = &mut session_mut(&mut c).play;
    p.status_font =
        Some(status_font::StatusFont::new(glasnost_fmt::fnt::synthetic_font()).unwrap());
    // Each line has one glyph. Only the newest uses the fallback frame.
    p.messages = [65, 65, 66]
        .into_iter()
        .map(|unit| Message {
            units: vec![unit],
            until: i64::MAX,
        })
        .collect();
    for open in [true, false] {
        click(&mut c, button);
        let frame = c.frame().0;
        let edge = if open {
            target(&c, Action::Panel)
        } else {
            button
        };
        let mut glyphs = Vec::new();
        for prim in &frame.prims {
            if let Prim::Sprite {
                id: status_font::SPRITE,
                frame,
                clip,
                ..
            } = prim
            {
                assert!(
                    !clip.is_empty() && clip.bottom() <= edge.y,
                    "{clip:?} vs {edge:?}"
                );
                glyphs.push(*frame);
            }
        }
        assert_eq!(glyphs.last(), Some(&status_font::FALLBACK_FRAME));
        if !open {
            assert_eq!(glyphs.len(), 3);
        }
        assert_eq!(session(&c).play.messages.len(), 3);
    }
}

#[test]
fn the_current_frame_keeps_chat_input_history_and_captions_clear_of_upgrades() {
    use glasnost_ui::chat::Line;
    use glasnost_ui::draw::Prim;
    for size in [(640, 480), (390, 844), (844, 390), (320, 280)] {
        let mut c = game(size);
        if let Some(drawer) = session(&c)
            .hud_targets()
            .rect_of(&HudHit::Touch(TouchAction::ToggleDrawer))
            && session(&c)
                .hud_targets()
                .rect_of(&HudHit::Upgrade(Action::Toggle))
                .is_none()
        {
            tap_ui(&mut c, drawer, 10);
        }
        c.net = super::idle_loop_tests::network_game().net;
        let net = c.net.as_mut().unwrap();
        net.typing = size != (320, 280);
        net.input = "Go".to_owned();
        net.chat = (0..15)
            .map(|i| {
                (
                    c.clock,
                    Line {
                        who: "A".to_owned(),
                        text: format!("Message {i}"),
                        notice: false,
                    },
                )
            })
            .collect();
        c.captions.push("READY", c.clock);
        let _ = c.frame();
        for open in [false, true] {
            if open {
                let badge = target(&c, Action::Toggle);
                click(&mut c, badge);
            }
            let frame = c.frame().0;
            let controls = &session(&c).hud_targets().list;
            assert_eq!(
                controls
                    .iter()
                    .any(|(_, h)| *h == HudHit::Upgrade(Action::Panel)),
                open
            );
            let mut shown = vec![];
            let mut notices: Vec<Rect> = vec![];
            for prim in &frame.prims {
                if let Prim::Text { text, clip, .. } = prim
                    && (text.starts_with("A: ") || text.starts_with("Say: ") || text == "READY")
                {
                    shown.push(text.as_str());
                    assert!(
                        notices.iter().all(|other| other.intersect(clip).is_empty()),
                        "{size:?} {text} overlaps earlier notices"
                    );
                    notices.push(*clip);
                    for (rect, hit) in controls {
                        if matches!(hit, HudHit::Upgrade(_)) {
                            assert!(
                                rect.intersect(clip).is_empty(),
                                "{size:?} {text} {clip:?} overlaps {hit:?} {rect:?}"
                            );
                        }
                    }
                }
            }
            if size != (320, 280) {
                assert!(shown.contains(&"Say: Go_"));
            }
            for label in ["A: Message 14", "READY"] {
                assert!(
                    shown.contains(&label),
                    "{size:?} missing {label} in {shown:?}"
                );
            }
        }
    }
}

#[test]
fn the_smallest_landscape_panel_survives_insets_and_multiple_countdowns() {
    use glasnost_ui::draw::Prim;
    for (sides, top, bottom, timers, reward) in [
        (0, 0, 16, 0, 10),
        (0, 0, 34, 0, 10),
        (0, 0, 0, 4, 10),
        (0, 0, 16, 4, 10),
        (0, 0, 34, 4, 10),
        (0, 0, 34, 4, 999),
        (24, 0, 34, 2, 10),
        (24, 0, 34, 4, 10),
        (34, 24, 34, 4, 999),
        (40, 24, 34, 4, 10),
        (34, 24, 34, 0, 10),
    ] {
        let mut c = game_with_reward((320, 280), reward);
        c.set_insets(
            SafeArea {
                left: sides,
                right: sides,
                top,
                bottom,
            },
            0,
        );
        if timers > 0 {
            let s = session_mut(&mut c);
            // Real Free Pack label widths matter when deciding whether
            // the panel can fit beside four simultaneous timers.
            s.loaded.import = crate::game::session::cache_and_deadline_tests::make_import(
                "[SuperWeaponTypes]\n0=MEGATON\n1=BEACON\n\
                 [MEGATON]\nUIName=Name:First\n[BEACON]\nUIName=Name:Second\n",
            );
            s.set_strings(Some(crate::game::strings::StringTable::new(vec![
                (
                    b"Name:First".to_vec(),
                    "Furnace Rocket".encode_utf16().collect(),
                ),
                (
                    b"Name:Second".to_vec(),
                    "Grand Chorus".encode_utf16().collect(),
                ),
            ])));
            let houses = [s.play.me(), s.play.game.ai_houses()[0]];
            for &h in &houses[..timers / 2] {
                for sw in 0..2 {
                    glasnost_sim::superweapons::charge::permanent_grant(
                        &mut s.play.game.world,
                        h,
                        sw,
                    );
                }
            }
            s.step();
        }
        earn_kills(&mut c, if reward == 10 { 2 } else { 101 });
        let drawer = session(&c)
            .hud_targets()
            .rect_of(&HudHit::Touch(TouchAction::ToggleDrawer))
            .unwrap();
        tap_ui(&mut c, drawer, 10);
        let button = target(&c, Action::Toggle);
        tap_ui(&mut c, button, 120);
        let frame = c.frame().0;
        let panel = target(&c, Action::Panel);
        let select = session(&c)
            .hud_targets()
            .rect_of(&HudHit::Touch(TouchAction::ToggleBoxSelect))
            .unwrap();
        for r in [panel, button] {
            assert!(r.bottom() <= 280 - bottom && r.intersect(&select).is_empty());
            assert!(r.x >= sides && r.right() <= 320 - sides && r.y >= top);
        }
        if timers > 0 {
            for name in ["Furnace Rocket ", "Grand Chorus "] {
                assert!(frame.texts().contains(&name), "missing {name}");
            }
            let times: Vec<_> =
                glasnost_sim::superweapons::charge::countdown_rows(session(&c).play.world())
                    .iter()
                    .map(|r| glasnost_ui::hud::countdown_time(r.seconds))
                    .collect();
            assert!(times.iter().all(|time| time.len() == 5));
            let mut count = 0;
            for prim in &frame.prims {
                if let Prim::Text { text, clip, .. } = prim
                    && times.contains(text)
                {
                    for r in [panel, button] {
                        assert!(
                            r.intersect(clip).is_empty(),
                            "{bottom} {text} {clip:?} vs {r:?}"
                        );
                    }
                    count += 1;
                }
            }
            assert_eq!(count, timers);
        }
        for label in [
            "20 XP",
            "40 XP",
            "Tank speed +5%",
            "Infantry cost -10%",
            if reward == 10 {
                "Need 20 XP"
            } else {
                "100899 XP"
            },
        ] {
            assert!(frame.texts().contains(&label), "{bottom} missing {label}");
        }
        let row = target(&c, Action::Buy(Effect::TankSpeed));
        tap_ui(&mut c, row, 220);
        session_mut(&mut c).step();
        assert_eq!(purchases(&c), 1);
        assert!(c.frame().0.texts().contains(&"Owned"));
    }
}

#[test]
fn the_smallest_map_still_allows_buying_with_pinned_groups() {
    for groups in [1, 3] {
        let mut c = game((320, 280));
        c.set_insets(
            SafeArea {
                left: 40,
                right: 40,
                top: 24,
                bottom: 34,
            },
            0,
        );
        let s = session_mut(&mut c);
        for group in 1..=groups {
            let me = s.play.me();
            let id = testkit::spawn(
                &mut s.play.game.world,
                Kind::Vehicle,
                "GUNNER",
                me.0,
                testkit::mid(fixture::SIZE, group as i32, 6),
                0,
            );
            s.play.selection = vec![id];
            s.play.make_group(group);
        }
        s.play.clear_selection();
        earn(&mut c);
        let touch = |c: &Client, act| {
            session(c)
                .hud_targets()
                .rect_of(&HudHit::Touch(act))
                .unwrap()
        };
        let drawer = touch(&c, TouchAction::ToggleDrawer);
        tap_ui(&mut c, drawer, 10);
        let group = touch(&c, TouchAction::Group(1));
        let button = target(&c, Action::Toggle);
        tap_ui(&mut c, button, 120);
        let panel = target(&c, Action::Panel);
        assert!(button.intersect(&panel).is_empty());
        assert!(c.frame().0.texts().contains(&"20 XP  +10/kill"));
        for rect in [button, panel] {
            for (other, item) in &session(&c).hud_targets().list {
                if matches!(item, HudHit::Touch(_)) {
                    assert!(rect.intersect(other).is_empty());
                }
            }
        }
        let row = target(&c, Action::Buy(Effect::InfantryDiscount));
        tap_ui(&mut c, row, 220);
        session_mut(&mut c).step();
        assert_eq!(purchases(&c), 1);
        assert!(c.frame().0.texts().contains(&"Owned"));
        assert_eq!(touch(&c, TouchAction::Group(1)), group);
    }
}

#[test]
fn upgrades_fit_around_touch_controls_insets_and_the_radar() {
    use glasnost_ui::geom::SafeArea;
    let mut c = game((1280, 720));
    earn(&mut c);
    earn(&mut c);
    for (size, safe) in [
        ((1280, 720), SafeArea::ZERO),
        ((640, 480), SafeArea::ZERO),
        (
            (390, 844),
            SafeArea {
                top: 44,
                bottom: 24,
                ..SafeArea::ZERO
            },
        ),
        (
            (844, 390),
            SafeArea {
                left: 48,
                right: 48,
                bottom: 16,
                ..SafeArea::ZERO
            },
        ),
        ((320, 280), SafeArea::ZERO),
    ] {
        c.resize(size);
        c.set_insets(safe, 0);
        let _ = c.frame();
        let control = |c: &Client, act| session(c).hud_targets().rect_of(&HudHit::Touch(act));
        if session(&c)
            .hud_targets()
            .rect_of(&HudHit::Upgrade(Action::Toggle))
            .is_none()
        {
            let drawer = control(&c, TouchAction::ToggleDrawer).unwrap();
            tap_ui(&mut c, drawer, 10);
        }
        let button = target(&c, Action::Toggle);
        tap_ui(&mut c, button, 20);
        for effect in [
            Effect::TankSpeed,
            Effect::InfantryDiscount,
            Effect::TankDiscount,
        ] {
            let row = target(&c, Action::Buy(effect));
            if size != (320, 280) {
                assert!(row.h >= 40, "{size:?} {row:?}");
            }
        }
        let fit = |c: &Client| {
            let list = &session(c).hud_targets().list;
            for (r, hit) in list {
                if !matches!(hit, HudHit::Upgrade(_)) {
                    continue;
                }
                assert!(
                    r.x >= safe.left
                        && r.y >= safe.top
                        && r.right() <= size.0 - safe.right
                        && r.bottom() <= size.1 - safe.bottom
                );
                for (other, item) in list {
                    if matches!(item, HudHit::Touch(_) | HudHit::Radar) {
                        assert!(
                            r.intersect(other).is_empty(),
                            "{size:?} {hit:?} {r:?} overlaps {item:?} {other:?}"
                        );
                    }
                }
            }
        };
        fit(&c);
        if let Some(radar) = control(&c, TouchAction::ToggleRadar) {
            tap_ui(&mut c, radar, 110);
            fit(&c);
            let close = control(&c, TouchAction::ToggleRadar).unwrap();
            tap_ui(&mut c, close, 210);
        }
        let button = target(&c, Action::Toggle);
        tap_ui(&mut c, button, 310);
        assert!(
            session(&c)
                .hud_targets()
                .rect_of(&HudHit::Upgrade(Action::Panel))
                .is_none()
        );
    }
    assert_eq!(purchases(&c), 0);
}
