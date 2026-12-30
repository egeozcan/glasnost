//! The watch game through the windowless client on synthetic data
//! (invented rules and map, `glasnost_ai::fixture`): a skirmish whose rows
//! are all computers', started from the setup screen and watched to its
//! end with no house played.
//!
//! design: watch mode (lead request 2026-11-02, an extra not in the
//! original); the specs cited are the ones the rules come from.

use super::access_tests::{click, client, key, run_start, session, session_mut};
use super::*;
use glasnost_ai::fixture;
use glasnost_ai::game::Game;
use glasnost_map::CellXY;
use glasnost_sim::orders::Order;
use glasnost_sim::world::{HouseId, HouseRole, ObjectId};
use glasnost_ui::hud::{HudHit, PauseHit};
use glasnost_ui::setup::{SetupHit, SlotKind};

use super::super::session::GroupCommand;

/// Opens the setup, turns the first row into a computer's and starts.
pub(super) fn start_watch(c: &mut Client) {
    let r = c.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
    click(c, r);
    let _ = c.frame();
    let r = c
        .setup_targets
        .rect_of(&SetupHit::Kind(0, 1))
        .expect("the first row's kind is offered");
    click(c, r);
    let _ = c.frame();
    assert_eq!(c.shell.setup.as_ref().unwrap().slots[0].kind, SlotKind::Ai);
    let r = c.setup_targets.rect_of(&SetupHit::Start_).unwrap();
    c.next_seed = 7;
    click(c, r);
    run_start(c);
}

/// The player houses, in house order.
fn players(s: &Session) -> Vec<HouseId> {
    let w = s.play.world();
    (0..w.houses.len())
        .filter(|&i| w.houses[i].role == HouseRole::Player)
        .map(|i| HouseId(i as u8))
        .collect()
}

/// An object of house `h` on the map.
fn object_of(s: &Session, h: HouseId) -> ObjectId {
    s.play
        .world()
        .objects
        .values()
        .find(|o| o.owner == Some(h) && o.on_map)
        .map(|o| o.id)
        .expect("the house has an object on the map")
}

// spec: S-0412 Terms (no human participant: every player house a computer's) and claim 12 (AI houses take the computer slots)
#[test]
fn the_setup_starts_a_game_with_no_played_house() {
    let mut c = client((1024, 768), 100);
    start_watch(&mut c);
    let s = session(&c);
    assert_eq!(s.play.local, None);
    assert!(s.play.watching());
    let w = s.play.world();
    let ps = players(s);
    assert_eq!(ps.len(), 2);
    for &h in &ps {
        let setup = &w.houses[usize::from(h.0)].econ.setup;
        assert!(setup.ai && !setup.person_played && !setup.observer, "{h:?}");
    }
    assert_eq!(s.play.game.ai_houses(), ps, "every player house thinks");
}

// design: watch mode (lead request 2026-11-02, an extra not in the original): no shroud and no fog anywhere, the whole radar map with every house's objects, and the watch panel in the sidebar's place
#[test]
fn the_watch_view_draws_no_shroud_and_the_whole_radar() {
    let mut c = client((1024, 768), 100);
    start_watch(&mut c);
    let s = session_mut(&mut c);
    for _ in 0..30 {
        s.step();
    }
    assert!(s.shroud_covers().is_empty(), "no shroud or fog cover");
    // Every house's objects on the radar, each in its own colour.
    let radar = s.radar_rgba().expect("a radar map");
    let ps = players(s);
    let w = s.play.world();
    let r = s.radar.as_ref().unwrap();
    let pixels = r.watch_pixels(w);
    let (_, _, iw, _) = r.image_rect();
    for &h in &ps {
        let o = w.obj(object_of(s, h)).unwrap();
        let colour = glasnost_sim::econ::minimap::radar_colour(
            s.house_colours[usize::from(h.0)],
            crate::mapview::radar::DISPLAY_BITS,
        );
        assert!(
            pixels.contains(&colour),
            "{h:?}'s colour {colour:?} on the radar ({:?} at {:?})",
            o.kind,
            o.pos
        );
    }
    assert_eq!(pixels.len() as i32 % iw, 0);
    assert!(radar.chunks(4).any(|p| p[..3] != [0, 0, 0]), "not black");
    // The watch panel: every house, and no order's target.
    let m = s.watch_model();
    let names: Vec<&str> = m.houses.iter().map(|r| r.name.as_str()).collect();
    let world_names: Vec<&str> = ps
        .iter()
        .map(|h| w.houses[usize::from(h.0)].name.as_str())
        .collect();
    assert_eq!(names, world_names);
    let _ = c.frame();
    for (_, hit) in &session(&c).hud_targets().list {
        assert!(
            matches!(
                hit,
                HudHit::Map | HudHit::Radar | HudHit::Options | HudHit::Watch(_)
            ),
            "{hit:?}"
        );
    }
    // A click on the radar moves the view and gives no order.
    let r = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Radar)
        .expect("the radar is offered");
    let before = session(&c).view().origin;
    click(&mut c, r);
    assert_ne!(session(&c).view().origin, before, "the view moved");
    assert!(session(&c).play.game.replay().orders.is_empty());
}

/// #137. design: render (#137): after every tick's frame the device holds
/// the radar's current picture: an object taken off the map changes the
/// whole-map radar, and the next frame sends it.
#[test]
fn the_device_holds_the_radars_current_picture() {
    let mut c = client((1024, 768), 100);
    start_watch(&mut c);
    let sent = |c: &mut Client| -> Option<Vec<u8>> {
        let (_, images) = c.frame();
        images
            .changed
            .into_iter()
            .find(|(id, ..)| *id == RADAR_IMAGE)
            .map(|(.., rgba)| rgba)
    };
    let current = |c: &Client| session(c).radar_rgba().expect("a radar map");
    // A new device: the next frame sends the radar, whatever was sent before.
    c.new_device();
    let mut held = sent(&mut c).expect("the frame sends the radar");
    assert!(held == current(&c));
    let step = |c: &mut Client, held: &mut Vec<u8>| {
        session_mut(c).step();
        if let Some(rgba) = sent(c) {
            *held = rgba;
        }
        assert!(*held == current(c), "the device holds the current picture");
    };
    for _ in 0..3 {
        step(&mut c, &mut held);
    }
    let before = held.clone();
    let s = session_mut(&mut c);
    let h = players(s)[0];
    let o = object_of(s, h);
    s.play.game.world.obj_mut(o).unwrap().on_map = false;
    step(&mut c, &mut held);
    assert!(held != before, "the picture changed");
    step(&mut c, &mut held);
}

// design: watch mode (lead request 2026-11-02, an extra not in the original): clicks, keys, the sidebar, groups and route mode give no order; a left click selects any house's object for looking
#[test]
fn the_watch_game_takes_no_orders() {
    let mut c = client((1024, 768), 100);
    start_watch(&mut c);
    let s = session_mut(&mut c);
    let ps = players(s);
    let id = object_of(s, ps[1]);
    let cell = s.play.world().obj(id).unwrap().pos.cell();
    s.play
        .click_map(Button::Left, Some(id), cell, Modifiers::default());
    assert_eq!(s.play.selection, vec![id], "selected for looking");
    let m = s.watch_model();
    assert_eq!(m.selected.len(), 3, "{:?}", m.selected);
    assert!(m.selected[1] == s.play.world().houses[usize::from(ps[1].0)].name);
    // A left click on the ground with an object selected gives no move.
    s.play.click_map(
        Button::Left,
        None,
        CellXY::new(cell.x + 2, cell.y + 2),
        Modifiers::default(),
    );
    assert!(s.play.selection.is_empty());
    s.play
        .click_map(Button::Left, Some(id), cell, Modifiers::default());
    for k in [
        KeyCommand::Stop,
        KeyCommand::Guard,
        KeyCommand::Scatter,
        KeyCommand::Deploy,
    ] {
        s.key(k);
    }
    s.play.cameo_click(0, Button::Left, false);
    s.group_key(1, GroupCommand::Make);
    s.route_key(true);
    assert!(!s.route_held(), "route mode is never entered");
    s.route_key(false);
    s.delete_key();
    for _ in 0..10 {
        s.step();
    }
    assert!(s.play.game.replay().orders.is_empty(), "no order given");
    assert_eq!(s.play.selection, vec![id], "the selection is kept");
    // The options menu: the leave only, and the speed control.
    assert!(s.menu_allowed());
    assert!(s.speed_offered());
    assert_eq!(s.leave_choices(), vec![PauseHit::Leave]);
}

/// The pathing reports this file's tests saved.
static WATCH_REPORTS: std::sync::Mutex<Vec<Vec<u8>>> = std::sync::Mutex::new(Vec::new());

fn keep_watch_report(name: &str, bytes: &[u8]) -> Result<String, String> {
    WATCH_REPORTS.lock().unwrap().push(bytes.to_vec());
    Ok(name.to_string())
}

/// The pathing report (M8 A4, our own diagnostics) of a watch game: its
/// snapshot loads and its view says no house is played.
// design: watch mode (lead request 2026-11-02, an extra not in the original): a watch game's report says no house is played
#[test]
fn a_watch_game_saves_a_pathing_report() {
    use super::super::capture::Bundle;
    let mut c = client((1024, 768), 100);
    c.save_path_report = Some(keep_watch_report);
    start_watch(&mut c);
    let ps = players(session(&c));
    let id = object_of(session(&c), ps[0]);
    let cell = session(&c).play.world().obj(id).unwrap().pos.cell();
    session_mut(&mut c)
        .play
        .click_map(Button::Left, Some(id), cell, Modifiers::default());
    // nocite: our own diagnostics (a test length)
    for _ in 0..20 {
        session_mut(&mut c).step();
    }
    key(&mut c, Key::Char('p'));
    let saved = WATCH_REPORTS.lock().unwrap().clone();
    let b = Bundle::from_bytes(saved.last().expect("a report was saved")).unwrap();
    assert_eq!(b.look.local, None, "no house is played");
    assert_eq!(b.look.selection, vec![id.0]);
    assert_eq!(b.capture_hash, session(&c).play.game.state_hash());
    let loaded = Game::load(&b.snapshot, fixture::rules(), fixture::catalogue());
    assert!(loaded.is_ok(), "the snapshot loads");
}

// spec: S-0414 claim 6 (the end test needs no person-played house) and claim 7 (every player house's result)
// design: watch mode (lead request 2026-11-02, an extra not in the original): the end screen names the winner and tells no one they won or lost; a watch game saves, loads and replays like any skirmish
#[test]
fn a_watch_game_ends_with_the_winner_named_and_replays() {
    let mut c = client((1024, 768), 100);
    start_watch(&mut c);
    let s = session_mut(&mut c);
    let ps = players(s);
    for _ in 0..60 {
        s.step();
    }
    // The menu's speed change is an order in the first player house's name.
    // spec: S-0201 claim 17 (the speed order of whoever sent it)
    assert!(s.play.change_speed(2));
    let orders = &s.play.game.replay().orders;
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].1, ps[0]);
    for _ in 0..20 {
        s.step();
    }
    // A save of the watch game loads to the same state.
    let rules = fixture::rules();
    let bytes = s.play.game.save();
    let loaded = Game::load(&bytes, rules.clone(), fixture::catalogue()).expect("it loads");
    assert_eq!(loaded.state_hash(), s.play.game.state_hash());
    // The second house gives up; the first is the winner.
    // spec: S-0414 claim 11 (a surrender defeats the house)
    assert!(s.play.game.issue(ps[1], Order::Surrender));
    // Each tick's state while the game runs (the interface reads the
    // statistics into the world once play stops, S-0414 claim 19, which a
    // replay does not).
    let mut hashes = Vec::new();
    let mut n = 0;
    loop {
        s.step();
        if !s.play.running() {
            break;
        }
        hashes.push((s.play.world().tick, s.play.game.state_hash()));
        n += 1;
        assert!(n < 2_000, "the game ends");
    }
    let replay = s.play.game.replay().clone();
    let winner = s.play.world().houses[usize::from(ps[0].0)].name.clone();
    let end = s.play.end().expect("the end screen's model");
    assert!(end.rows.iter().all(|r| !r.local), "no local row");
    assert_eq!(end.result_line(), format!("Winner: {winner}"));
    let (d, _) = end.view((1024, 768), None);
    let texts = d.texts();
    for told in ["VICTORY", "DEFEAT"] {
        assert!(
            !texts.contains(&told),
            "{told} on a watch game's end screen"
        );
    }
    // The client shows it, and the way back is the menu.
    c.update(100_000);
    assert!(c.end().is_some(), "the end screen");
    c.end_press();
    assert_eq!(c.shell.screen, Screen::Menu);
    // The replay plays the same game, tick for tick.
    let mut replayed = std::collections::BTreeMap::new();
    let again = Game::run_replay(&replay, rules, &fixture::map(), fixture::catalogue(), |g| {
        // spec: S-0201 claim 1 (the final tick leaves the tick number at itself: the first state at a tick number is the running game's)
        replayed
            .entry(g.world.tick)
            .or_insert_with(|| g.state_hash());
    })
    .expect("it replays");
    assert!(again.outcome().is_some(), "the replayed game ends too");
    assert!(!hashes.is_empty());
    for (tick, hash) in &hashes {
        assert_eq!(replayed.get(tick), Some(hash), "tick {tick}");
    }
}

// spec: S-0414 claims 7 and 11. The result remains on screen when the
// last gesture of a watch game happens to end over Main menu.
#[test]
fn watch_results_require_a_new_press() {
    use super::super::touch::Phase;
    for touch in [true, false] {
        let size = (800, 600);
        let mut c = client(size, 100);
        start_watch(&mut c);
        let s = session_mut(&mut c);
        while glasnost_sim::orders::blocked(s.play.world()) {
            s.step();
        }
        let loser = players(s)[1];
        assert!(s.play.game.issue(loser, Order::Surrender));
        while s.play.running() {
            s.step();
            assert!(s.play.world().tick < 2_000);
        }
        let (_, targets) = s.play.end().unwrap().view(size, None);
        let p = targets
            .rect_of(&glasnost_ui::end::EndHit::Menu)
            .unwrap()
            .centre();
        assert!(s.on_map(p));
        if touch {
            c.touch(Phase::Start, 1, p, 0, Modifiers::default());
        } else {
            c.pointer_down(Button::Left, p);
        }
        c.update(100_000);
        let _ = c.frame();
        assert!(c.end().is_some());
        if touch {
            c.touch(Phase::End, 1, p, 20, Modifiers::default());
            assert!(c.mouse_quiet(30));
        } else {
            c.pointer_up(Button::Left, p, Modifiers::default());
        }
        assert!(c.end().is_some(), "a held press dismissed the result");
        c.touch(Phase::Start, 1, p, 50, Modifiers::default());
        c.touch(Phase::End, 1, p, 70, Modifiers::default());
        assert_eq!(c.shell.screen, Screen::Menu);
    }
}

fn watch_click(c: &mut Client, action: glasnost_ui::watch::Action) {
    let _ = c.frame();
    let r = session(c)
        .hud_targets()
        .rect_of(&HudHit::Watch(action))
        .expect("watch control");
    click(c, r);
    let _ = c.frame();
}

// design: watch mode. The same ground stays under the cursor across a
// zoom step unless F5 limits it, even at a non-integer UI scale.
// spec: S-0101 F3, F5 and F8, S-0410 claim 11 (view and radar outline).
#[test]
fn watch_zoom_anchors_the_pointer_and_updates_the_radar_and_pan() {
    use glasnost_ui::watch::Action;
    let mut c = client((1043, 731), 125);
    start_watch(&mut c);
    let s = session_mut(&mut c);
    while glasnost_sim::orders::blocked(s.play.world()) {
        s.step();
    }
    let f = s.loaded.map.footprint;
    let (x, y, w, h) = glasnost_render::projection::local_area_rect(f.width, f.local);
    s.set_centre((x + w / 2, y + h / 2));
    let m = s.map_rect();
    let p = Point::new(m.w / 2 + 54, m.h / 2 - 25);
    let before = s.under(p);
    let radar = s.radar_view_box().unwrap();
    c.pointer_moved(p);
    c.wheel_event(WheelDelta::Lines(-1.0));
    let s = session_mut(&mut c);
    assert_eq!(s.watch_model().zoom.percent, 80);
    assert_eq!(s.map_rect(), m);
    assert_eq!(s.under(p), before);
    let after = s.radar_view_box().unwrap();
    assert!(after.edges.2 - after.edges.0 > radar.edges.2 - radar.edges.0);
    c.settings.touchpad_scroll = true;
    let start = session(&c).centre();
    c.wheel_event(WheelDelta::Pixels(8.0, -4.0));
    let s = session(&c);
    assert_eq!(s.watch_model().zoom.percent, 80);
    assert_eq!(s.centre(), (start.0 - 10, start.1 + 5));
    watch_click(&mut c, Action::ZoomOut);
    assert_eq!(session(&c).watch_model().zoom.percent, 67);
    key(&mut c, Key::Char('='));
    assert_eq!(session(&c).watch_model().zoom.percent, 80);
    watch_click(&mut c, Action::ResetZoom);
    assert_eq!(session(&c).view().size, (m.w as u32, m.h as u32));
    let _ = c.frame();
    let r = session(&c).hud_targets().rect_of(&HudHit::Radar).unwrap();
    let p = c.ui_scale().rect(r).centre();
    c.pointer_moved(p);
    c.wheel(-1);
    assert_eq!(
        session(&c).watch_model().zoom.percent,
        100,
        "wheel off field"
    );
    key(&mut c, Key::Char('-'));
    c.pointer_down(Button::Left, p);
    let start = session(&c).centre();
    let to = Point::new(p.x + 23, p.y);
    c.pointer_moved(to);
    c.pointer_up(Button::Left, to, Modifiers::default());
    assert_ne!(session(&c).centre(), start);
    assert!(session(&c).play.game.replay().orders.is_empty());
}

#[test]
fn watch_zoom_is_bounded_and_only_for_active_spectators() {
    let mut c = client((1024, 768), 100);
    start_watch(&mut c);
    c.pointer_moved(Point::new(300, 300));
    for _ in 0..10 {
        c.wheel(-1);
    }
    let s = session(&c);
    let base = s.centre();
    let wide = s.view();
    assert!(s.watch_model().zoom.stop.is_some());
    c.wheel(-1);
    assert_eq!(session(&c).centre(), base);
    assert_eq!(session(&c).view().size, wide.size);
    session_mut(&mut c).watch_texture_limit(1024);
    let s = session(&c);
    assert!(s.view().size.0 <= 1024);
    c.resize((1920, 1080));
    assert_eq!(session(&c).watch_model().zoom.percent, 100);
    session_mut(&mut c).watch_texture_limit(8192);
    key(&mut c, Key::Escape);
    key(&mut c, Key::Char('-'));
    c.wheel(-1);
    assert_eq!(session(&c).watch_model().zoom.percent, 100);
    let mut c = client((1024, 768), 100);
    super::access_tests::start_by_keyboard(&mut c);
    let v = session(&c).view();
    c.pointer_moved(Point::new(250, 300));
    c.wheel(-1);
    key(&mut c, Key::Char('-'));
    assert_eq!(session(&c).view().size, v.size);
    assert!(
        !session(&c)
            .hud_targets()
            .list
            .iter()
            .any(|(_, h)| matches!(h, HudHit::Watch(_)))
    );
}

// design: watch mode. The selection band limit of S-0214 claim 20
// does not cut short a spectator inspecting a crowded field.
#[test]
fn watch_picks_a_lifted_building_after_five_hundred_candidates() {
    use glasnost_render::projection::project_lifted;
    use glasnost_sim::{rules::Kind, testkit};
    let mut c = client((995, 733), 125);
    start_watch(&mut c);
    for _ in 0..5 {
        key(&mut c, Key::Char('-'));
    }
    let s = session_mut(&mut c);
    let h = players(s)[0];
    let w = &mut s.play.game.world;
    // The broad phase reads the objects, not their occupancy. Populate
    // it directly without updating shroud and power for 528 structures.
    let b = w.rules().index_of(Kind::Building, "POWERPLANT").unwrap();
    for x in -12..12 {
        for y in -11..11 {
            let id = glasnost_sim::objects::create(w, Kind::Building, b, Some(h));
            let o = w.obj_mut(id).unwrap();
            o.pos = glasnost_sim::world::Pos::centre(fixture::at(x, y), 0);
            o.on_map = true;
        }
    }
    let id = testkit::spawn(
        w,
        Kind::Building,
        "POWERPLANT",
        h.0,
        fixture::at(17, -13),
        0,
    );
    // spec: S-0214 claim 35 (the candidate's point uses its height,
    // the ground underneath has no such occupant).
    let o = w.obj_mut(id).unwrap();
    o.pos.z = 600;
    let (x, y) = project_lifted(o.pos.x, o.pos.y, o.pos.z);
    let (m, v) = (s.map_rect(), s.view());
    let p = Point::new(
        (x - v.origin.0) * m.w / v.size.0 as i32,
        (y - v.origin.1) * m.h / v.size.1 as i32,
    );
    assert!(s.on_map(p));
    assert_ne!(s.under(p).0, fixture::at(17, -13));
    assert_eq!(s.under(p).1, Some(id));
}

fn profile(c: &Client) -> glasnost_ui::watch::Profile {
    session(c).watch_model().profile.expect("a player is open")
}

// design: watch mode. Camera controls cannot take possession of a house.
#[test]
fn profiles_are_reversible_and_camera_motion_is_deliberate() {
    use glasnost_ui::watch::{Action, Vision};
    let mut c = client((1024, 768), 100);
    start_watch(&mut c);
    let houses = players(session(&c));
    c.pointer_moved(Point::new(0, 320));
    key(&mut c, Key::Char('1'));
    assert_eq!(profile(&c).house, houses[0]);
    assert!(profile(&c).following);
    assert_eq!(profile(&c).vision, Vision::Player);
    assert_eq!(session(&c).watch_model().houses[0].activity, None);
    for i in 1..10 {
        let s = session_mut(&mut c);
        s.step();
        s.scroll_cycle(i * 30, [false; 4], true);
    }
    assert!(
        profile(&c).following,
        "pointer was already parked on an edge"
    );
    let start = session(&c).centre();
    watch_click(&mut c, Action::Cycle(true));
    assert_ne!(start, session(&c).centre());
    assert_eq!(profile(&c).house, houses[1]);
    watch_click(&mut c, Action::Vision(Vision::Fog));
    watch_click(&mut c, Action::Cycle(false));
    assert_eq!(profile(&c).vision, Vision::Fog);
    session_mut(&mut c).scroll((50, 8));
    assert!(!profile(&c).following);
    watch_click(&mut c, Action::Follow);
    assert!(profile(&c).following);
    watch_click(&mut c, Action::Home);
    let home = session(&c).centre();
    session_mut(&mut c).step();
    assert_eq!(session(&c).centre(), home);
    assert!(!profile(&c).following);
    key(&mut c, Key::Char('0'));
    assert!(session(&c).watch_model().profile.is_none());
    watch_click(&mut c, Action::Profile(houses[1]));
    assert_eq!(profile(&c).house, houses[1]);
    assert!(profile(&c).following);
    let radar = session(&c).hud_targets().rect_of(&HudHit::Radar).unwrap();
    click(&mut c, radar);
    assert!(!profile(&c).following);
    assert_eq!(session(&c).play.local, None);
    assert!(session(&c).play.game.replay().orders.is_empty());
}

// spec: S-0213 claims 1, 2 and 6. The tap runs before pending lists
// drain. Observer actions between ticks leave the game and replay alone.
#[test]
fn following_real_ai_orders_does_not_change_the_match() {
    use glasnost_ui::watch::{Action, Vision};
    let mut c = client((800, 600), 100);
    start_watch(&mut c);
    let mut control = client((800, 600), 100);
    start_watch(&mut control);
    let mut cues = 0;
    for tick in 0..96 {
        if tick % 24 == 0 {
            key(
                &mut c,
                Key::Char(if (tick / 24) % 2 == 0 { '1' } else { '2' }),
            );
            watch_click(&mut c, Action::Vision(Vision::Fog));
            key(&mut c, Key::Char('-'));
        }
        let s = session_mut(&mut c);
        s.step();
        let other = session_mut(&mut control);
        other.play.step();
        if s.watch_model().profile.unwrap().marker.is_some() {
            cues += 1;
        }
        if tick % 24 == 23 {
            assert_eq!(s.play.game.state_hash(), other.play.game.state_hash());
            assert_eq!(s.play.game.replay(), other.play.game.replay());
        }
    }
    assert!(cues > 0, "AI activity reached the radar");
    assert!(session(&c).play.game.replay().orders.is_empty());
}

// spec: S-0409 claims 17 and 19, S-0110 claims 1 and 4, S-0410 claim 7.
// An explored enemy base disappears under the optional live fog. Check
// the same pixel in every view without advancing a single tick.
#[test]
fn fog_updates_picks_inspection_cover_and_radar_between_ticks() {
    use glasnost_render::projection::project_lifted;
    use glasnost_sim::{econ::shroud, rules::Kind, testkit};
    use glasnost_ui::watch::{Action, Vision};
    let mut c = client((981, 721), 125);
    start_watch(&mut c);
    let s = session_mut(&mut c);
    for _ in 0..5 {
        s.step();
    }
    let ps = players(s);
    let w = &mut s.play.game.world;
    let at = fixture::at(0, 0);
    let id = testkit::spawn(w, Kind::Building, "POWERPLANT", ps[1].0, at, 0);
    let p = w.obj(id).unwrap().pos;
    shroud::area_reveal(w, ps[0], p, 5);
    let tick = w.tick;
    let loc = project_lifted(p.x, p.y, p.z);
    key(&mut c, Key::Char('1'));
    key(&mut c, Key::Char('-'));
    watch_click(&mut c, Action::Home);
    let s = session_mut(&mut c);
    s.set_centre(loc);
    let q = s.map_rect().centre();
    assert_eq!(s.under(q).1, Some(id));
    let radar = s.radar_rgba().unwrap();
    let alpha = |s: &Session| {
        let v = s.view();
        let k = ((loc.1 - v.origin.1) * v.size.0 as i32 + loc.0 - v.origin.0) as usize;
        s.light_alpha()[k]
    };
    assert_eq!(alpha(s), 127);
    super::access_tests::click_at(&mut c, q);
    assert_eq!(session(&c).play.selection, [id]);
    assert!(!session(&c).watch_model().selected.is_empty());
    let before = session(&c).radar_changes();
    session_mut(&mut c).watch_action(Action::Vision(Vision::Fog), None);
    let (_, images) = c.frame();
    assert!(images.changed.iter().any(|img| img.0 == RADAR_IMAGE));
    let s = session_mut(&mut c);
    assert!(s.radar_changes() > before);
    assert_ne!(s.radar_rgba().unwrap(), radar);
    assert!(s.watch_model().selected.is_empty());
    assert!(s.play.selection.is_empty());
    assert!((1..127).contains(&alpha(s)));
    assert_eq!(s.under(q).1, None);
    assert!(s.name_tip_text(at, Some(id)).is_empty());
    c.pointer_moved(q);
    let _ = c.frame();
    assert_eq!(
        session(&c).loaded.live.as_ref().unwrap().hovered_mark(),
        None
    );
    super::access_tests::click_at(&mut c, q);
    assert!(session(&c).play.selection.is_empty());
    watch_click(&mut c, Action::Vision(Vision::All));
    let s = session_mut(&mut c);
    assert_eq!(s.under(q).1, Some(id));
    assert!(s.shroud_covers().is_empty());
    assert_eq!(s.play.world().tick, tick);
    watch_click(&mut c, Action::Vision(Vision::Player));
    assert_eq!(session(&c).radar_rgba().unwrap(), radar);
    key(&mut c, Key::Char('0'));
    assert!(session(&c).shroud_covers().is_empty());
}

// spec: S-0414 claim 11 (a surrendered house is defeated).
#[test]
fn a_defeated_subject_leaves_no_profile_even_during_a_gesture() {
    hold_map_over_defeat(Button::Left);
    hold_map_over_defeat(Button::Right);
}

// design: watch mode. The automatic return to the overview cannot
// complete a click on an object hidden when the press began.
fn hold_map_over_defeat(button: Button) {
    use glasnost_render::projection::project_lifted;
    use glasnost_sim::{rules::Kind, testkit};
    use glasnost_ui::watch::{Action, Vision};
    let mut c = client((800, 600), 100);
    start_watch(&mut c);
    let s = session_mut(&mut c);
    while glasnost_sim::orders::blocked(s.play.world()) {
        s.step();
    }
    let ps = players(s);
    let w = &mut s.play.game.world;
    let at = fixture::at(0, 0);
    let id = testkit::spawn(w, Kind::Building, "POWERPLANT", ps[0].0, at, 0);
    let p = w.obj(id).unwrap().pos;
    s.watch_number(2);
    s.watch_action(Action::Vision(Vision::Fog), None);
    s.watch_action(Action::Home, None);
    s.set_centre(project_lifted(p.x, p.y, p.z));
    let q = s.map_rect().centre();
    assert_eq!(s.under(q).1, None);
    c.pointer_down(button, q);
    let s = session_mut(&mut c);
    assert!(s.play.game.issue(ps[1], Order::Surrender));
    for _ in 0..100 {
        s.step();
        if glasnost_sim::econ::victory::defeated(s.play.world(), ps[1]) {
            break;
        }
    }
    assert!(s.watch_model().houses[1].defeated);
    assert!(s.watch_model().profile.is_none());
    assert!(s.shroud_covers().is_empty());
    assert_eq!(s.under(q).1, Some(id));
    c.pointer_up(button, q, Modifiers::default());
    assert!(session(&c).play.selection.is_empty());
    key(&mut c, Key::Char('2'));
    assert!(session(&c).watch_model().profile.is_none());
}

// spec: S-0414 claim 11 (a surrendered house is defeated).
// design: watch mode. A button can disappear with the player. Releasing
// over the same pixel must not press the row which took its place.
#[test]
fn watch_a_held_control_does_not_follow_the_replacement_row() {
    hold_control_over_defeat(false);
    hold_control_over_defeat(true);
}

fn hold_control_over_defeat(touch: bool) {
    use super::super::touch::Phase;
    use glasnost_ui::watch::Action;
    let mut c = client((640, 480), 100);
    start_watch(&mut c);
    let ps = players(session(&c));
    key(&mut c, Key::Char('2'));
    let _ = c.frame();
    let p = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Watch(Action::Follow))
        .unwrap()
        .centre();
    if touch {
        c.touch(Phase::Start, 1, p, 0, Modifiers::default());
    } else {
        c.pointer_down(Button::Left, p);
    }
    let s = session_mut(&mut c);
    while glasnost_sim::orders::blocked(s.play.world()) {
        s.step();
    }
    assert!(s.play.game.issue(ps[1], Order::Surrender));
    for _ in 0..100 {
        s.step();
        if s.watch_model().profile.is_none() {
            break;
        }
    }
    let _ = c.frame();
    assert_eq!(
        session(&c).hud_targets().hit(p),
        Some(HudHit::Watch(Action::Profile(ps[0])))
    );
    if touch {
        c.touch(Phase::End, 1, p, 500, Modifiers::default());
    } else {
        c.pointer_up(Button::Left, p, Modifiers::default());
    }
    assert!(session(&c).watch_model().profile.is_none());
}

#[test]
fn watch_a_modifier_does_not_activate_a_sidebar_control() {
    use super::super::touch::Phase;
    use glasnost_ui::watch::Action;
    let mut c = client((640, 480), 100);
    start_watch(&mut c);
    let first = HudHit::Watch(Action::Profile(players(session(&c))[0]));
    let ctrl = Modifiers {
        force_fire: true,
        ..Default::default()
    };
    let p = session(&c).hud_targets().rect_of(&first).unwrap().centre();
    for (down, up) in [
        (ctrl, ctrl),
        (ctrl, Modifiers::default()),
        (Modifiers::default(), ctrl),
    ] {
        c.modifiers(down);
        c.pointer_down(Button::Left, p);
        c.modifiers(up);
        c.pointer_up(Button::Left, p, up);
        assert!(session(&c).watch_model().profile.is_none());
    }
    c.modifiers(Modifiers::default());
    c.touch(Phase::Start, 1, p, 0, ctrl);
    c.touch(Phase::End, 1, p, 20, Modifiers::default());
    assert!(session(&c).watch_model().profile.is_none());
    for _ in 0..12 {
        key(&mut c, Key::Tab);
        if session(&c).sidebar_focus() == Some(first) {
            break;
        }
    }
    assert_eq!(session(&c).sidebar_focus(), Some(first));
    c.modifiers(ctrl);
    key(&mut c, Key::Space);
    assert!(session(&c).watch_model().profile.is_none());
    c.modifiers(Modifiers::default());
    key(&mut c, Key::Space);
    assert!(profile(&c).following);
}

// design: watch mode. Open a row, follow or release the camera, cycle
// perspectives and leave the profile without a pointer or a shortcut.
#[test]
fn watch_controls_work_from_the_keyboard_alone() {
    use glasnost_ui::watch::{Action, Vision};
    let mut c = client((640, 480), 100);
    start_watch(&mut c);
    let ps = players(session(&c));
    let activate = |c: &mut Client, action| {
        let _ = c.frame();
        for _ in 0..18 {
            if session(c).sidebar_focus() == Some(HudHit::Watch(action)) {
                key(c, Key::Space);
                let _ = c.frame();
                return;
            }
            key(c, Key::Tab);
        }
        panic!("no stop for {action:?}");
    };
    activate(&mut c, Action::ZoomOut);
    assert_eq!(session(&c).watch_model().zoom.percent, 80);
    activate(&mut c, Action::Profile(ps[0]));
    assert_eq!(profile(&c).house, ps[0]);
    assert_eq!(
        session(&c).sidebar_focus(),
        Some(HudHit::Watch(Action::Overview))
    );
    c.modifiers(Modifiers {
        force_select: true,
        ..Default::default()
    });
    key(&mut c, Key::Tab);
    c.modifiers(Modifiers::default());
    assert_eq!(
        session(&c).sidebar_focus(),
        Some(HudHit::Watch(Action::Cycle(false)))
    );
    key(&mut c, Key::Space);
    assert_eq!(profile(&c).house, ps[1]);
    activate(&mut c, Action::Home);
    assert!(!profile(&c).following);
    activate(&mut c, Action::Follow);
    assert!(profile(&c).following);
    for v in [Vision::Fog, Vision::All, Vision::Player] {
        activate(&mut c, Action::Vision(v));
        assert_eq!(profile(&c).vision, v);
    }
    activate(&mut c, Action::Overview);
    assert!(session(&c).watch_model().profile.is_none());
    assert_eq!(
        session(&c).sidebar_focus(),
        Some(HudHit::Watch(Action::Profile(ps[1])))
    );
    assert!(session(&c).play.game.replay().orders.is_empty());
}

// design: watch mode. A binding for a command that needs a played
// house does not take a profile number away. Diagnostics still work.
#[test]
fn watch_numbers_survive_custom_gameplay_bindings() {
    let mut c = client((800, 600), 100);
    c.settings.bindings.rebind(Action::Stop, '1').unwrap();
    c.settings.bindings.rebind(Action::RouteMode, '0').unwrap();
    c.settings.bindings.rebind(Action::Mark, '2').unwrap();
    start_watch(&mut c);
    let first = players(session(&c))[0];
    key(&mut c, Key::Char('1'));
    assert_eq!(profile(&c).house, first);
    key(&mut c, Key::Char('2'));
    assert_eq!(profile(&c).house, first);
    let s = session_mut(&mut c);
    let look = s.look();
    let report = s.play.capture.bundle(&s.play.game, false, look).unwrap();
    assert_eq!(report.marks, vec![s.play.world().tick]);
    key(&mut c, Key::Char('0'));
    assert!(session(&c).watch_model().profile.is_none());
    assert!(session(&c).play.game.replay().orders.is_empty());
    assert_eq!(c.settings.bindings.action('1'), Some(Action::Stop));
    assert_eq!(c.settings.bindings.action('0'), Some(Action::RouteMode));
}

#[test]
fn watch_shortcuts_ignore_unfocused_held_modified_and_network_input() {
    let mut c = client((800, 600), 100);
    start_watch(&mut c);
    let p = Point::new(95, 105);
    c.pointer_moved(p);
    let check = |c: &mut Client, case: &str| {
        key(c, Key::Char('1'));
        key(c, Key::Char('-'));
        c.wheel(-1);
        let model = session(c).watch_model();
        assert_eq!(model.zoom.percent, 100, "{case}");
        assert!(model.profile.is_none(), "{case}");
    };
    c.focus(false);
    check(&mut c, "unfocused");
    key(&mut c, Key::Escape);
    assert!(!session(&c).paused);
    c.focus(true);
    // spec: S-0214 claim 35(e). A press refused in the opening block
    // does not begin a gesture. Start the drag once it can be accepted.
    while glasnost_sim::orders::blocked(session(&c).play.world()) {
        session_mut(&mut c).step();
    }
    c.pointer_down(Button::Right, p);
    check(&mut c, "mouse held");
    c.pointer_up(Button::Right, p, Modifiers::default());
    c.modifiers(Modifiers {
        force_fire: true,
        ..Default::default()
    });
    check(&mut c, "Ctrl held");
    c.modifiers(Modifiers::default());
    session_mut(&mut c).network = true;
    check(&mut c, "network");
    session_mut(&mut c).network = false;
    key(&mut c, Key::Char('1'));
    assert!(profile(&c).following);
    assert!(session(&c).play.game.replay().orders.is_empty());
}

// spec: S-0409 claims 11 and 17, S-0214 claim 35(e). A viewer losing
// current coverage invalidates a held lookup and an earlier selection,
// including when the game would normally put off drawing the next frame.
#[test]
fn watch_losing_sight_clears_a_stationary_inspector() {
    use glasnost_render::projection::project_lifted;
    use glasnost_sim::{econ::shroud, rules::Kind, testkit};
    use glasnost_ui::watch::{Action, Vision};
    let mut c = client((800, 600), 100);
    start_watch(&mut c);
    let s = session_mut(&mut c);
    while glasnost_sim::orders::blocked(s.play.world()) {
        s.step();
    }
    let ps = players(s);
    let w = &mut s.play.game.world;
    let at = fixture::at(0, 0);
    let id = testkit::spawn(w, Kind::Building, "POWERPLANT", ps[1].0, at, 0);
    let p = w.obj(id).unwrap().pos;
    shroud::area_reveal(w, ps[0], p, 5);
    w.econ.shroud.houses[usize::from(ps[0].0)]
        .as_mut()
        .unwrap()
        .spy_sat = true;
    s.watch_number(1);
    s.watch_action(Action::Vision(Vision::Fog), None);
    s.watch_action(Action::Home, None);
    s.set_centre(project_lifted(p.x, p.y, p.z));
    let q = s.map_rect().centre();
    c.pointer_moved(q);
    let _ = c.frame();
    // spec: S-0111 Terms. Hovered only until selected.
    assert_eq!(
        session(&c).loaded.live.as_ref().unwrap().hovered_mark(),
        Some(id)
    );
    super::access_tests::click_at(&mut c, q);
    let _ = c.frame();
    let s = session(&c);
    assert_eq!(s.play.selection, [id]);
    c.pointer_down(Button::Right, q);
    let s = session_mut(&mut c);
    s.put_off_frames = true;
    assert!(s.step_by(|g| {
        g.step();
        g.world.econ.shroud.houses[usize::from(ps[0].0)]
            .as_mut()
            .unwrap()
            .spy_sat = false;
        true
    }));
    assert!(s.play.selection.is_empty());
    assert!(s.watch_model().selected.is_empty());
    let _ = c.frame();
    let s = session_mut(&mut c);
    assert_eq!(s.loaded.live.as_ref().unwrap().hovered_mark(), None);
    assert_eq!(s.under(q).1, None);
    c.pointer_up(Button::Right, q, Modifiers::default());
}

// design: watch mode. One-pixel steps must pan the same distance as
// a coalesced swipe, including the first movement beyond touch slop.
#[test]
fn watch_pan_distance_does_not_depend_on_the_input_rate() {
    use super::super::touch::Phase;
    let mut c = client((968, 600), 100);
    start_watch(&mut c);
    while glasnost_sim::orders::blocked(session(&c).play.world()) {
        session_mut(&mut c).step();
    }
    key(&mut c, Key::Char('-'));
    let s = session_mut(&mut c);
    let f = s.loaded.map.footprint;
    let (x, y, w, h) = glasnost_render::projection::local_area_rect(f.width, f.local);
    let start = (x + w / 2, y + h / 2);
    s.set_centre(start);
    c.pointer_moved(Point::new(340, 310));
    c.pixel_wheel((-100.0, 100.0));
    let expected = session(&c).centre();
    assert_eq!(expected, (start.0 + 125, start.1 - 125));
    session_mut(&mut c).set_centre(start);
    for _ in 0..100 {
        c.pixel_wheel((-1.0, 1.0));
    }
    assert_eq!(session(&c).centre(), expected);
    session_mut(&mut c).set_centre(start);
    let at = |i| Point::new(440 - i, 280 + i);
    c.touch(Phase::Start, 1, at(0), 0, Modifiers::default());
    for i in 1..=100 {
        c.touch(Phase::Move, 1, at(i), i64::from(i), Modifiers::default());
    }
    c.touch(Phase::End, 1, at(100), 110, Modifiers::default());
    assert_eq!(session(&c).centre(), expected);
}

// spec: S-0213 claim 23. An arrow released in Settings cannot scroll
// the camera on the first cycle after resuming.
#[test]
fn watch_settings_do_not_leave_an_arrow_panning() {
    let mut c = client((800, 600), 100);
    start_watch(&mut c);
    while glasnost_sim::orders::blocked(session(&c).play.world()) {
        session_mut(&mut c).step();
    }
    c.key(Key::Right, true);
    key(&mut c, Key::Escape);
    let settings = session(&c)
        .pause_targets()
        .rect_of(&PauseHit::Settings)
        .unwrap();
    click(&mut c, settings);
    assert_eq!(c.shell.screen, Screen::Settings);
    c.key(Key::Right, false);
    key(&mut c, Key::Escape);
    let resume = session(&c)
        .pause_targets()
        .rect_of(&PauseHit::Resume)
        .unwrap();
    click(&mut c, resume);
    assert!(!session(&c).paused);
    key(&mut c, Key::Char('1'));
    assert!(profile(&c).following);
    let tick = session(&c).play.world().tick;
    c.update(1_000);
    c.update(2_000);
    assert!(session(&c).play.world().tick > tick);
    assert!(profile(&c).following);
}

// design: watch mode. Entering Settings from Options ends a mouse press
// even if the pointer later returns to exactly the same control.
#[test]
fn watch_a_press_cannot_survive_a_visit_to_settings() {
    let mut c = client((800, 600), 100);
    start_watch(&mut c);
    key(&mut c, Key::Escape);
    for _ in 0..session(&c).pause_targets().list.len() {
        key(&mut c, Key::Tab);
        if session(&c).pause_focus() == Some(PauseHit::Settings) {
            break;
        }
    }
    assert_eq!(session(&c).pause_focus(), Some(PauseHit::Settings));
    let leave = session(&c)
        .pause_targets()
        .rect_of(&PauseHit::Leave)
        .unwrap();
    let p = c.ui_scale().rect(leave).centre();
    c.pointer_down(Button::Left, p);
    key(&mut c, Key::Enter);
    assert_eq!(c.shell.screen, Screen::Settings);
    key(&mut c, Key::Escape);
    assert_eq!(c.shell.screen, Screen::Game);
    c.pointer_up(Button::Left, p, Modifiers::default());
    assert_eq!(c.shell.screen, Screen::Game);
    assert!(session(&c).paused);
    click(&mut c, leave);
    assert_eq!(c.shell.screen, Screen::Menu);
}

// spec: S-0201 claim 9, S-0214 claim 34(f). Until focus returns,
// neither a map press nor a radar drag should take over the camera.
#[test]
fn watch_unfocused_presses_cannot_steer_the_camera() {
    let mut c = client((800, 600), 100);
    start_watch(&mut c);
    while glasnost_sim::orders::blocked(session(&c).play.world()) {
        session_mut(&mut c).step();
    }
    key(&mut c, Key::Char('1'));
    let at = session(&c).centre();
    let radar = session(&c).hud_targets().rect_of(&HudHit::Radar).unwrap();
    let p = c.ui_scale().rect(radar).centre();
    c.focus(false);
    c.pointer_down(Button::Left, p);
    c.pointer_moved(Point::new(p.x + 18, p.y + 10));
    c.pointer_up(Button::Left, p, Modifiers::default());
    assert_eq!(session(&c).centre(), at);
    assert!(profile(&c).following);
    let map = Point::new(280, 250);
    c.pointer_down(Button::Left, map);
    c.focus(true);
    c.pointer_up(Button::Left, map, Modifiers::default());
    assert!(profile(&c).following);
    assert!(session(&c).play.selection.is_empty());
    click(&mut c, radar);
    assert!(!profile(&c).following);
}

// design: watch mode. Pause can put Leave under a finger held over the
// map. Only a fresh press on that control may end the match.
#[test]
fn watch_a_touch_cannot_cross_into_the_pause_menu() {
    use super::super::touch::Phase;
    let mut c = client((640, 480), 100);
    start_watch(&mut c);
    let touch = |c: &mut Client, phase, p, t| c.touch(phase, 1, p, t, Modifiers::default());
    let button = |c: &Client, hit| {
        let r = session(c).pause_targets().rect_of(&hit).unwrap();
        c.ui_scale().rect(r).centre()
    };
    key(&mut c, Key::Escape);
    let p = button(&c, PauseHit::Leave);
    let resume = button(&c, PauseHit::Resume);
    touch(&mut c, Phase::Start, resume, 0);
    touch(&mut c, Phase::End, resume, 10);
    assert!(!session(&c).paused);
    let _ = c.frame();
    assert!(session(&c).on_map(p));
    touch(&mut c, Phase::Start, p, 15);
    key(&mut c, Key::Escape);
    assert_eq!(button(&c, PauseHit::Leave), p);
    touch(&mut c, Phase::End, p, 20);
    assert_eq!(c.shell.screen, Screen::Game);
    assert!(session(&c).paused);
    touch(&mut c, Phase::Start, p, 40);
    c.focus(false);
    c.focus(true);
    touch(&mut c, Phase::End, p, 60);
    assert_eq!(c.shell.screen, Screen::Game);
    // Neither dragging from Resume nor a two-finger (right) tap
    // should activate Leave.
    c.pointer_down(Button::Left, resume);
    c.pointer_up(Button::Left, p, Modifiers::default());
    assert_eq!(c.shell.screen, Screen::Game);
    touch(&mut c, Phase::Start, p, 80);
    c.touch(Phase::Start, 2, p, 85, Modifiers::default());
    c.touch(Phase::End, 2, p, 95, Modifiers::default());
    touch(&mut c, Phase::End, p, 100);
    assert_eq!(c.shell.screen, Screen::Game);
    touch(&mut c, Phase::Start, p, 120);
    touch(&mut c, Phase::End, p, 140);
    assert_eq!(c.shell.screen, Screen::Menu);
}

// design: watch mode. The watch sidebar has no icon strip. A swipe on
// it is independent of the last mouse position on a hybrid device.
#[test]
fn watch_a_sidebar_swipe_does_not_zoom_at_the_mouse() {
    use super::super::touch::Phase;
    let mut c = client((800, 600), 100);
    start_watch(&mut c);
    c.pointer_moved(Point::new(240, 280));
    key(&mut c, Key::Char('-'));
    let s = session(&c);
    let at = s.centre();
    let bar = Point::new(740, 410);
    let to = Point::new(bar.x, bar.y - s.strip_pitch() * 2);
    assert!(!s.on_map(bar));
    assert_eq!(s.watch_model().zoom.percent, 80);
    c.touch(Phase::Start, 1, bar, 0, Modifiers::default());
    c.touch(Phase::Move, 1, to, 20, Modifiers::default());
    c.touch(Phase::End, 1, to, 40, Modifiers::default());
    assert_eq!(session(&c).watch_model().zoom.percent, 80);
    assert_eq!(session(&c).centre(), at);
}

// design: watch mode. Switching perspective while dragging the battlefield
// retires the old drag. Adding a second contact cannot revive it.
#[test]
fn watch_a_drag_cannot_cancel_the_new_players_follow() {
    use super::super::touch::Phase;
    let mut c = client((800, 600), 100);
    start_watch(&mut c);
    while glasnost_sim::orders::blocked(session(&c).play.world()) {
        session_mut(&mut c).step();
    }
    key(&mut c, Key::Char('1'));
    let touch = |c: &mut Client, phase, id, x, t| {
        c.touch(phase, id, Point::new(x, 245), t, Modifiers::default())
    };
    touch(&mut c, Phase::Start, 1, 200, 0);
    touch(&mut c, Phase::Move, 1, 250, 20);
    assert!(!profile(&c).following);
    key(&mut c, Key::Char('2'));
    let at = session(&c).centre();
    touch(&mut c, Phase::Move, 1, 300, 40);
    assert!(profile(&c).following);
    touch(&mut c, Phase::Start, 2, 350, 60);
    touch(&mut c, Phase::Move, 1, 320, 80);
    touch(&mut c, Phase::End, 2, 350, 100);
    touch(&mut c, Phase::End, 1, 320, 120);
    assert!(profile(&c).following);
    assert_eq!(session(&c).centre(), at);
    touch(&mut c, Phase::Start, 1, 320, 160);
    touch(&mut c, Phase::Move, 1, 240, 180);
    touch(&mut c, Phase::End, 1, 240, 200);
    assert!(!profile(&c).following);
}

// design: watch mode. A tap and a one-finger pan pass through the same
// client paths as ordinary touch play. The pan retains the profile.
#[test]
fn watch_taps_switch_players_and_touch_pans_release_follow() {
    use super::super::touch::Phase;
    use glasnost_ui::watch::{Action, Vision};
    let mut c = client((1080, 745), 125);
    start_watch(&mut c);
    while glasnost_sim::orders::blocked(session(&c).play.world()) {
        session_mut(&mut c).step();
    }
    let _ = c.frame();
    let tap = |c: &mut Client, a: Action, t: i64| {
        let r = session(c).hud_targets().rect_of(&HudHit::Watch(a)).unwrap();
        let p = c.ui_scale().rect(r).centre();
        c.touch(Phase::Start, 1, p, t, Modifiers::default());
        c.touch(Phase::End, 1, p, t + 20, Modifiers::default());
        let _ = c.frame();
    };
    let other = players(session(&c))[1];
    tap(&mut c, Action::Profile(other), 0);
    tap(&mut c, Action::ZoomOut, 200);
    tap(&mut c, Action::Vision(Vision::Fog), 400);
    assert_eq!(session(&c).watch_model().zoom.percent, 80);
    assert_eq!(profile(&c).house, other);
    assert!(profile(&c).following);
    let touch = |c: &mut Client, phase, x, t| {
        c.touch(phase, 1, Point::new(x, 340), t, Modifiers::default())
    };
    touch(&mut c, Phase::Start, 260, 650);
    touch(&mut c, Phase::Move, 340, 700);
    touch(&mut c, Phase::End, 340, 750);
    assert!(!profile(&c).following);
    assert_eq!(profile(&c).vision, Vision::Fog);
    tap(&mut c, Action::Follow, 1000);
    assert!(profile(&c).following);
    // A held tap belongs to the original player, even if the new
    // profile also has Follow at that position.
    let follow = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Watch(Action::Follow))
        .unwrap();
    let p = c.ui_scale().rect(follow).centre();
    c.touch(Phase::Start, 1, p, 1100, Modifiers::default());
    key(&mut c, Key::Char('1'));
    c.touch(Phase::End, 1, p, 1200, Modifiers::default());
    assert_ne!(profile(&c).house, other);
    assert!(profile(&c).following);
    c.touch(Phase::Start, 1, p, 1300, Modifiers::default());
    c.focus(false);
    c.focus(true);
    c.touch(Phase::End, 1, p, 1400, Modifiers::default());
    assert!(profile(&c).following);
    assert!(session(&c).play.game.replay().orders.is_empty());
}

// spec: S-0213 claims 1, 2 and 6, S-0409 claim 17. Inject one order
// through the game's ordinary API. A player profile opened after the
// tick can already show it. Fog hides the object-based destination.
#[test]
fn watch_follows_an_attack_then_the_actor_under_cover() {
    use glasnost_render::projection::project_lifted;
    use glasnost_sim::{
        econ::shroud,
        rules::{Behaviour, Kind},
        testkit,
        world::Target,
    };
    use glasnost_ui::watch::{Action, Vision};
    let mut c = client((640, 480), 100);
    start_watch(&mut c);
    let s = session_mut(&mut c);
    while glasnost_sim::orders::blocked(s.play.world()) {
        s.step_by(|g| {
            g.step();
            true
        });
    }
    let ps = players(s);
    let w = &mut s.play.game.world;
    let actor = testkit::spawn(w, Kind::Vehicle, "GUNNER", ps[0].0, fixture::at(-7, 7), 0);
    let target = testkit::spawn(
        w,
        Kind::Building,
        "POWERPLANT",
        ps[1].0,
        fixture::at(5, -5),
        0,
    );
    let p = w.reference_point(target);
    shroud::area_reveal(w, ps[0], p, 4);
    assert!(s.play.game.issue(
        ps[0],
        Order::Behaviour {
            actor,
            behaviour: Behaviour::Attack,
            attack_move: false,
            target: Some(Target::Object(target)),
            dest: None
        }
    ));
    s.step();
    assert_eq!(s.watch_model().houses[0].activity, Some("Attack"));
    s.watch_number(1);
    let profile = s.watch_model().profile.unwrap();
    assert!(!profile.units.is_empty());
    assert!(profile.marker.is_some());
    let aim = project_lifted(p.x, p.y, p.z);
    assert_eq!(s.centre(), aim);
    s.watch_action(Action::Vision(Vision::Fog), None);
    assert!(s.watch_model().profile.unwrap().marker.is_none());
    let p = s.play.world().reference_point(actor);
    assert_eq!(s.centre(), project_lifted(p.x, p.y, p.z));
    s.scroll((31, 0));
    let free = s.centre();
    s.watch_action(Action::Vision(Vision::All), None);
    assert_eq!(s.centre(), free);
    s.watch_action(Action::Follow, None);
    assert_eq!(s.centre(), aim);
    assert_eq!(s.play.game.replay().orders.len(), 1);
}
