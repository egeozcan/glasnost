//! Exercise the actual command bar through the windowless client on
//! synthetic maps, including its relationship with keyboard play.

use super::access_tests::{click_at, client, key, own, session, session_mut, start_by_keyboard};
use super::play_notes_tests::three_gunrs;
use super::*;
use crate::game::{cursor::Offer, play::Tool};
use glasnost_sim::{orders::Order, rules::Kind, world::ObjectId};
use glasnost_ui::hud::{Command, HudHit};

fn game() -> (Client, [ObjectId; 3]) {
    let mut c = client((1280, 800), 150);
    start_by_keyboard(&mut c);
    let units = three_gunrs(&mut c);
    // spec: S-0201 claim 14 (past the opening block)
    while glasnost_sim::orders::blocked(session(&c).play.world()) {
        session_mut(&mut c).step();
    }
    session_mut(&mut c).play.selection = vec![units[0]];
    let _ = c.frame();
    (c, units)
}

fn button(c: &Client, command: Command) -> Point {
    let s = session(c);
    let r = s.hud_targets().rect_of(&HudHit::Command(command)).unwrap();
    assert_eq!(s.layout().command_bar.intersect(&r), r);
    let p = c.ui_scale().rect(r).centre();
    assert!(!s.on_map(p) && !s.on_drawer(p));
    p
}

fn press(c: &mut Client, cmd: Command, b: Button, mods: Modifiers) {
    let p = button(c, cmd);
    c.pointer_down(b, p);
    c.pointer_up(b, p, mods);
    let _ = c.frame();
}

fn activate(c: &mut Client, cmd: Command) {
    press(c, cmd, Button::Left, Modifiers::default());
}

fn orders(c: &Client) -> Vec<Order> {
    let p = &session(c).play;
    p.game
        .replay()
        .orders
        .iter()
        .filter(|(_, h, _)| *h == p.me())
        .map(|(_, _, o)| o.clone())
        .collect()
}

// spec: S-0213 table T2 (each button uses its keyboard order, including
// the deploy command on a base unit and the house's cheer).
#[test]
fn command_buttons_issue_the_same_orders_as_the_matching_keys() {
    for (cmd, action) in [
        (Command::Unit(KeyCommand::Stop), Action::Stop),
        (Command::Unit(KeyCommand::Scatter), Action::Scatter),
        (Command::Unit(KeyCommand::Guard), Action::Guard),
        (Command::Unit(KeyCommand::Deploy), Action::Deploy),
        (Command::Cheer, Action::Cheer),
    ] {
        let run = |button: bool| {
            let (mut c, _) = game();
            if action == Action::Deploy {
                let base = own(&c, Kind::Vehicle)[0];
                session_mut(&mut c).play.selection = vec![base];
            }
            let n = orders(&c).len();
            if button {
                activate(&mut c, cmd);
            } else {
                let binding = c.settings.bindings.key(action);
                key(&mut c, Key::Char(binding));
            }
            orders(&c)[n..].to_vec()
        };
        let clicked = run(true);
        assert_eq!(clicked, run(false), "{cmd:?}");
        assert!(!clicked.is_empty(), "{cmd:?}");
    }
}

// spec: S-0214 claims 32 and 33. Clicks use the current modifiers and
// respect a separately held type-select key.
#[test]
fn control_groups_and_type_select_share_keyboard_state() {
    let (mut c, [a, b, far]) = game();
    press(
        &mut c,
        Command::Group(1),
        Button::Right,
        Modifiers::default(),
    );
    assert_eq!(session(&c).play.group(1), [a]);
    session_mut(&mut c).play.selection = vec![b];
    let ctrl = Modifiers {
        force_fire: true,
        ..Default::default()
    };
    press(&mut c, Command::Group(2), Button::Left, ctrl);
    assert_eq!(session(&c).play.group(2), [b]);
    activate(&mut c, Command::Group(1));
    assert_eq!(session(&c).play.selection, [a]);
    assert_eq!(session(&c).play.quick_groups(), (3, Some(1)));
    let shift = Modifiers {
        force_select: true,
        ..Default::default()
    };
    press(&mut c, Command::Group(2), Button::Left, shift);
    // spec: S-0214 claim 12 (a gunner joins at the front).
    assert_eq!(session(&c).play.selection, [b, a]);
    key(&mut c, Key::Char('2'));
    assert_eq!(session(&c).play.selection, [b]);
    c.key(Key::Char('t'), true);
    activate(&mut c, Command::SelectType);
    assert!(session(&c).type_select_held());
    let mut selected = session(&c).play.selection.clone();
    selected.sort();
    assert_eq!(selected, [a, b, far]);
    c.key(Key::Char('t'), false);
}

// spec: S-0213 claims 16a and 16h (turning off, key up, focus loss or
// opening Options ends planning and commits exactly once).
#[test]
fn planning_toggle_records_points_and_commits_on_each_exit() {
    let (mut c, [a, _, _]) = game();
    let at = session(&c).map_rect().centre();
    activate(&mut c, Command::Plan);
    assert!(session(&c).route_held());
    click_at(&mut c, at);
    assert!(matches!(orders(&c).last(), Some(Order::RoutePoint {actor,..}) if *actor == a));
    for exit in 0..4 {
        if exit != 0 {
            activate(&mut c, Command::Plan);
        }
        let n = orders(&c).len();
        match exit {
            0 => activate(&mut c, Command::Plan),
            1 => key(&mut c, Key::Char('z')),
            2 => {
                c.focus(false);
                c.focus(true);
            }
            _ => {
                assert!(session_mut(&mut c).open_options());
            }
        }
        assert!(!session(&c).route_held());
        assert_eq!(&orders(&c)[n..], &[Order::RouteCommit]);
    }
}

// spec: S-0213 claims 16a and 16h and S-0214 claim 5. A planned click
// goes through route handling, so that path also has to consume the mode.
#[test]
fn attack_move_applies_to_one_route_point() {
    let (mut c, _) = game();
    let at = session(&c).map_rect().centre();
    activate(&mut c, Command::Plan);
    activate(&mut c, Command::AttackMove);
    let n = orders(&c).len();
    click_at(&mut c, at);
    assert!(!session(&c).play.attack_move_armed);
    assert!(session(&c).route_held());
    click_at(&mut c, Point::new(at.x + 60, at.y));
    assert!(matches!(
        &orders(&c)[n..],
        [
            Order::RoutePoint {
                attack_move: true,
                ..
            },
            Order::RoutePoint {
                attack_move: false,
                ..
            }
        ]
    ));
}

// spec: S-0214 claims 5, 21, 27 (one click, cursor and scroll drags).
#[test]
fn attack_move_takes_one_field_click_and_does_not_change_held_modifiers() {
    let (mut c, [a, _, _]) = game();
    let at = session(&c).map_rect().centre();
    let n = orders(&c).len();
    activate(&mut c, Command::AttackMove);
    assert!(session(&c).play.attack_move_armed);
    assert_eq!(orders(&c).len(), n);
    assert!(matches!(
        session_mut(&mut c).offer(at),
        Some((Offer::AttackMove, _))
    ));
    c.pointer_down(Button::Right, at);
    let drag = Point::new(at.x + 32, at.y);
    c.pointer_moved(drag);
    c.pointer_up(Button::Right, drag, Modifiers::default());
    assert!(session(&c).play.attack_move_armed);
    click_at(&mut c, at);
    assert!(
        matches!(orders(&c).last(), Some(Order::Behaviour {actor, attack_move: true,..}) if *actor == a)
    );
    assert!(!session(&c).play.attack_move_armed);
    click_at(&mut c, at);
    assert!(matches!(
        orders(&c).last(),
        Some(Order::Behaviour {
            attack_move: false,
            ..
        })
    ));
    activate(&mut c, Command::AttackMove);
    let mods = Modifiers {
        force_fire: true,
        force_select: true,
        ..Default::default()
    };
    c.modifiers(mods);
    c.pointer_down(Button::Left, at);
    c.pointer_up(Button::Left, at, mods);
    assert!(!session(&c).play.attack_move_armed);
    assert!(matches!(
        session_mut(&mut c).offer(at),
        Some((Offer::AttackMove, _))
    ));
    c.modifiers(Modifiers::default());
    assert!(!matches!(
        session_mut(&mut c).offer(at),
        Some((Offer::AttackMove, _))
    ));
}

// spec: S-0214 claim 5 (an empty selection warns and still arms,
// ineligible selections warn without arming, clearing ends the mode).
#[test]
fn attack_move_checks_the_whole_selection_before_arming() {
    let (mut c, [a, _, _]) = game();
    let base = own(&c, Kind::Vehicle)[0];
    session_mut(&mut c).play.status_font = Some(
        crate::game::status_font::StatusFont::new(glasnost_fmt::fnt::synthetic_font()).unwrap(),
    );
    session_mut(&mut c).play.selection = vec![a, base];
    activate(&mut c, Command::AttackMove);
    assert!(!session(&c).play.attack_move_armed);
    assert!(!session(&c).play.messages.is_empty());
    session_mut(&mut c).play.messages.clear();
    session_mut(&mut c).play.clear_selection();
    activate(&mut c, Command::AttackMove);
    assert!(session(&c).play.attack_move_armed);
    assert!(!session(&c).play.messages.is_empty());
    session_mut(&mut c).play.clear_selection();
    assert!(!session(&c).play.attack_move_armed);
}

#[test]
fn footer_ignores_drag_off_outside_release_and_map_clicks_through_gaps() {
    let (mut c, [a, _, _]) = game();
    let n = orders(&c).len();
    let r = c.ui_scale().rect(session(&c).layout().command_bar);
    let plan = button(&c, Command::Plan);
    let attack = button(&c, Command::AttackMove);
    let gap = Point::new(r.right() - 24, r.centre().y);
    let near = Point::new(gap.x, r.y - 1);
    assert!(session(&c).on_map(near));
    assert!(!session(&c).on_map(gap));
    for (down, up) in [
        (gap, gap),
        (plan, attack),
        (plan, near),
        (plan, Point::new(plan.x, c.size.1 + 10)),
        (near, Point::new(near.x, r.y)),
    ] {
        c.pointer_down(Button::Left, down);
        c.pointer_up(Button::Left, up, Modifiers::default());
    }
    c.pointer_down(Button::Left, plan);
    c.focus(false);
    c.focus(true);
    c.pointer_up(Button::Left, plan, Modifiers::default());
    c.pointer_down(Button::Left, plan);
    c.set_window((1280, 960), 1.0);
    let _ = c.frame();
    assert!(session(&c).on_map(plan));
    c.pointer_up(Button::Left, plan, Modifiers::default());
    assert!(!session(&c).route_held());
    assert!(!session(&c).play.attack_move_armed);
    assert_eq!(session(&c).play.selection, [a]);
    assert_eq!(orders(&c).len(), n);
}

// spec: S-0214 claims 28 and 33 (cancel beacon placement without
// deselecting, recall a group to leave it). Q-3491 for marker visibility.
#[test]
fn local_beacon_cancels_places_and_clears_without_simulation_orders() {
    let (mut c, [a, _, _]) = game();
    session_mut(&mut c).network = true;
    let _ = c.frame();
    let n = orders(&c).len();
    let at = session(&c).map_rect().centre();
    activate(&mut c, Command::Beacon);
    assert_eq!(session(&c).play.tool, Tool::Beacon);
    c.pointer_down(Button::Right, at);
    c.pointer_up(Button::Right, at, Modifiers::default());
    assert_eq!(session(&c).play.tool, Tool::Select);
    assert_eq!(session(&c).play.selection, [a]);
    assert!(session(&c).play.beacon.is_none());
    activate(&mut c, Command::Beacon);
    click_at(&mut c, at);
    assert_eq!(session(&c).play.tool, Tool::Select);
    assert!(session(&c).play.beacon.is_some());
    let _ = c.frame();
    press(&mut c, Command::Beacon, Button::Right, Modifiers::default());
    assert!(session(&c).play.beacon.is_none());
    activate(&mut c, Command::Beacon);
    session_mut(&mut c).group_key(1, GroupCommand::Make);
    assert_eq!(session(&c).play.tool, Tool::Beacon);
    activate(&mut c, Command::Group(1));
    assert_eq!(session(&c).play.tool, Tool::Select);
    assert_eq!(orders(&c).len(), n);
}

// design: the command bar participates in ordinary sidebar focus and
// disappears for spectators and for the compact touch HUD.
#[test]
fn keyboard_can_activate_the_strip_and_watch_has_no_strip() {
    let (mut c, _) = game();
    for _ in 0..session(&c).hud_targets().list.len() {
        key(&mut c, Key::Tab);
        if session(&c).sidebar_focus() == Some(HudHit::Command(Command::Plan)) {
            break;
        }
    }
    assert_eq!(
        session(&c).sidebar_focus(),
        Some(HudHit::Command(Command::Plan))
    );
    key(&mut c, Key::Space);
    assert!(session(&c).route_held());
    let mut c = client((800, 600), 100);
    super::watch_tests::start_watch(&mut c);
    assert!(session(&c).layout().command_bar.is_empty());
    assert!(session(&c).on_map(Point::new(10, 599)));
    assert!(
        !session(&c)
            .hud_targets()
            .list
            .iter()
            .any(|(_, h)| matches!(h, HudHit::Command(_)))
    );
}
