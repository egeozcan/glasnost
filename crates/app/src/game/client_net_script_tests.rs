//! The client's network screens against a scripted relay (batch N2 of the
//! network audit): the test plays the relay. It reads what a client sends,
//! hands it the lobby's and the lockstep's messages it chooses, in the
//! batches it chooses, and drives the client's clock itself, so that no test
//! here waits on a socket or the wall clock. The rooms are the lobby's own
//! [`Room`], on the synthetic install of this file's parent. Our own netcode;
//! no spec applies.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use super::*;
use crate::game::link::{Link, LinkState};
use crate::mapview::live::net_period_ms;
use crate::settings::Rejoin;
use glasnost_net::lobby::wire as lobby_wire;
use glasnost_net::lobby::{
    Begin, Edit, FromRelay, MapChoice, MemberId, Offered, Part, Room, ToRelay,
};
use glasnost_net::wire::{self as game_wire, Body, Envelope, RELAY};
use glasnost_ui::netmenu::NetHit;
use glasnost_ui::setup::Setup;

#[path = "client_offer_tests.rs"]
mod offers;

/// The relay address the scripted clients name.
const SCRIPTED: &str = "ws://scripted/";

/// The room code of the scripted rooms.
const CODE: &str = "SCR1PTED";

/// One scripted link's two queues.
#[derive(Default)]
struct Wire {
    /// What the test hands the client, oldest first.
    inbox: VecDeque<Vec<u8>>,
    /// What the client sent, oldest first.
    sent: VecDeque<Vec<u8>>,
    /// Why the link closed, once it did.
    closed: Option<String>,
    cancelled: bool,
    /// The address the client opened it to.
    url: String,
}

type Shared = Rc<RefCell<Wire>>;

thread_local! {
    /// Every scripted link opened on this test's thread, in order.
    static OPENED: RefCell<Vec<Shared>> = const { RefCell::new(Vec::new()) };
}

/// The client's end of a scripted link.
struct Scripted(Shared);

impl Link for Scripted {
    fn send(&mut self, bytes: Vec<u8>) {
        let mut w = self.0.borrow_mut();
        if w.closed.is_none() {
            w.sent.push_back(bytes);
        }
    }

    fn recv(&mut self) -> Option<Vec<u8>> {
        self.0.borrow_mut().inbox.pop_front()
    }

    fn state(&self) -> LinkState {
        if self.0.borrow().cancelled {
            return LinkState::Cancelled;
        }
        match &self.0.borrow().closed {
            Some(why) => LinkState::Closed(why.clone()),
            None => LinkState::Open,
        }
    }

    fn close(&mut self) {
        let mut w = self.0.borrow_mut();
        if w.closed.is_none() {
            w.closed = Some("closed".into());
        }
    }
}

fn scripted(url: &str) -> Box<dyn Link> {
    let w = Rc::new(RefCell::new(Wire {
        url: url.to_owned(),
        ..Wire::default()
    }));
    OPENED.with(|o| o.borrow_mut().push(Rc::clone(&w)));
    Box::new(Scripted(w))
}

/// The link the client opened last.
fn last_wire() -> Shared {
    OPENED.with(|o| Rc::clone(o.borrow().last().expect("a link was opened")))
}

/// Hands the client a lobby message.
fn tell(w: &Shared, m: &FromRelay) {
    w.borrow_mut().inbox.push_back(lobby_wire::encode(m));
}

/// The lobby messages the client sent since the last look, and its lockstep
/// messages beside them.
fn take_sent(w: &Shared) -> (Vec<ToRelay>, Vec<Vec<u8>>) {
    let mut lobby = Vec::new();
    let mut game = Vec::new();
    for b in w.borrow_mut().sent.drain(..) {
        if lobby_wire::is_lobby(&b) {
            lobby.push(lobby_wire::decode::<ToRelay>(&b).expect("a lobby message"));
        } else {
            game.push(b);
        }
    }
    (lobby, game)
}

/// A client on the synthetic install whose links are scripted.
fn scripted_client(name: &str) -> Client {
    let mut c = Client::new();
    c.direct = None;
    c.cpu_map = false;
    c.done(Done::Prepared(Vfs::default(), Ok(Box::new(install()))));
    c.netform.relay = SCRIPTED.into();
    c.netform.name = name.into();
    c.connect = Some(scripted);
    c
}

#[test]
fn a_browser_host_opens_a_guest_seat_without_contacting_or_remembering_a_relay() {
    let mut c = scripted_client("Host");
    c.shell.screen = Screen::Multiplayer;
    c.connect = None;
    c.browser_connect = Some(|role, _| {
        assert_eq!(role, crate::game::link::BrowserRole::Host);
        Ok(scripted("local"))
    });
    c.net_menu(NetHit::HostBrowser);
    let w = last_wire();
    let (messages, _) = take_sent(&w);
    let [ToRelay::Create { setup, .. }] = messages.as_slice() else {
        panic!("one room request")
    };
    assert_eq!(setup.slots[1].kind, glasnost_ui::setup::SlotKind::Human);
    assert_eq!(c.settings.relay, "");
    tell(&w, &FromRelay::Room(room_view(&["Host"], 0)));
    c.update(0);
    assert_eq!(c.shell.screen, Screen::Room);
    c.frame();
    assert!(c.setup_targets.rect_of(&SetupHit::Invite).is_some());
}

#[test]
fn cancelling_an_invite_returns_to_the_menu_without_an_error() {
    let mut c = scripted_client("B");
    c.shell.screen = Screen::Multiplayer;
    c.browser_connect = Some(|_, _| Ok(scripted("guest")));
    c.net_menu(NetHit::JoinBrowser);
    last_wire().borrow_mut().cancelled = true;
    c.update(0);
    assert_eq!(c.shell.screen, Screen::Multiplayer);
    assert!(c.net.is_none());
    assert_eq!(c.net_status(), ("Join cancelled.", false));
}

#[test]
fn a_browser_guest_joins_only_after_the_host_introduces_the_room() {
    let mut c = scripted_client("B");
    c.shell.screen = Screen::Multiplayer;
    c.browser_connect = Some(|role, _| {
        assert_eq!(role, crate::game::link::BrowserRole::Guest);
        Ok(scripted("guest"))
    });
    c.net_menu(NetHit::JoinBrowser);
    let w = last_wire();
    assert!(take_sent(&w).0.is_empty());
    tell(&w, &FromRelay::Info(ready_room(&["A"]).0.info()));
    c.update(0);
    assert!(matches!(take_sent(&w).0.as_slice(), [ToRelay::Join { code, .. }] if code == CODE));
    tell(&w, &FromRelay::Room(room_view(&["A", "B"], 1)));
    tell(&w, &FromRelay::Begin(begins(&["A", "B"], 0).remove(1)));
    c.update(10);
    assert!(c.settings.rejoin.is_none());
    w.borrow_mut().closed = Some("The host left.".into());
    c.update(20);
    assert_eq!(c.shell.screen, Screen::Multiplayer);
    assert!(c.net_status().0.contains("host left"));
    assert!(!c.net_status().0.contains("Reconnect"));
}

/// The member id of person `k` of a scripted room.
fn member(k: usize) -> MemberId {
    k as MemberId + 1
}

/// The start of a room of `persons` (the first the host) and one computer
/// player, on the synthetic map: each person's [`Begin`], in order.
fn begins(persons: &[&str], seed: u32) -> Vec<Begin> {
    let (mut room, host) = ready_room(persons);
    let started = room
        .start(host, seed, glasnost_net::Params::default())
        .expect("the room starts");
    (0..persons.len())
        .map(|k| started.begin_for(member(k)).expect("a person's start"))
        .collect()
}

/// The room of `persons` and one computer player, every person ready, as
/// person `k` sees it before the start.
fn room_view(persons: &[&str], k: usize) -> glasnost_net::lobby::RoomView {
    ready_room(persons).0.view(member(k))
}

/// A room of `persons` (the first the host) and one computer player on the
/// synthetic map, every person ready, and its host.
fn ready_room(persons: &[&str]) -> (Room, MemberId) {
    let rules = install().setup;
    let rules_hash = fixture::rules().hash.clone();
    let create = ToRelay::Create {
        offer: None,
        name: persons[0].into(),
        build: BUILD.into(),
        rules_hash: rules_hash.clone(),
        offered: Offered {
            countries: rules.countries.len() as u8,
            credits: (rules.money_range.0, rules.money_range.1),
            units: rules.units_range,
        },
        map: MapChoice {
            hash: MAP_HASH.into(),
            label: "synthetic-8".into(),
            starts: 8,
        },
        setup: Setup::new(&rules),
    };
    let host = member(0);
    let mut room = Room::create(CODE.into(), host, &create).expect("the room is made");
    let n = persons.len();
    for row in 1..n {
        let kind = SlotKind::Human;
        room.edit(
            host,
            &Edit::Row {
                row: row as u8,
                kind,
            },
        )
        .expect("a person's row");
    }
    if n > 1 {
        let kind = SlotKind::Ai;
        room.edit(host, &Edit::Row { row: n as u8, kind })
            .expect("a computer row");
    }
    for (k, name) in persons.iter().enumerate().skip(1) {
        let join = ToRelay::Join {
            content: None,
            code: CODE.into(),
            name: (*name).into(),
            build: BUILD.into(),
            rules_hash: rules_hash.clone(),
            map_hash: MAP_HASH.into(),
        };
        room.join(member(k), &join).expect("the person joins");
    }
    for k in 1..n {
        room.set_ready(member(k), true, MAP_HASH)
            .expect("the person is ready");
    }
    (room, host)
}

/// A copy of `g`, by its save.
fn copy_of(g: &glasnost_ai::game::Game) -> glasnost_ai::game::Game {
    let catalogue = g.world.catalogue.clone().expect("a tile catalogue");
    glasnost_ai::game::Game::load(&g.save(), g.world.rules_arc(), catalogue).expect("it loads")
}

/// A client of a scripted room that has begun: `persons` its people, the
/// client the person `k`. Its map has loaded and its lockstep session
/// exists; the client's clock stands at 0.
fn begun(persons: &[&str], k: usize) -> (Client, Shared) {
    let mut c = scripted_client(persons[k]);
    c.shell.screen = Screen::Multiplayer;
    c.net_menu(NetHit::Host);
    let w = last_wire();
    let _ = take_sent(&w);
    let begin = begins(persons, 5).remove(k);
    tell(&w, &FromRelay::Begin(begin));
    c.update(0);
    run_start(&mut c);
    assert_eq!(c.shell.screen, Screen::Game);
    assert!(c.net.as_ref().is_some_and(|n| n.lockstep.is_some()));
    (c, w)
}

/// #509: while the lockstep cannot carry an order (here its handshake,
/// another person's game not yet started), the network options menu
/// offers the plain leave, which sends no surrender order and leaves at
/// once; the two surrenders would wait for a tick that may never come, the
/// menu locked meanwhile.
#[test]
fn the_options_menu_offers_the_plain_leave_while_the_lockstep_cannot_carry_orders() {
    let (mut c, _w) = begun(&["Ann", "Bob"], 0);
    c.update(16);
    let phase = c
        .net
        .as_ref()
        .and_then(|n| n.lockstep.as_ref())
        .map(|ls| ls.phase());
    assert_eq!(phase, Some(Phase::Handshake), "Bob's game has not started");
    let s = c.session.as_mut().unwrap();
    assert!(s.open_options());
    assert_eq!(s.leave_choices(), vec![PauseHit::Leave]);
    let _ = c.frame();
    let r = c
        .session
        .as_ref()
        .unwrap()
        .pause_targets()
        .rect_of(&PauseHit::Leave);
    click(&mut c, r.expect("the plain leave"));
    assert!(c.session.is_none(), "the client left the game");
    assert!(c.net.is_none(), "and the room");
    assert_ne!(c.shell.screen, Screen::Game);
}

/// #509: a game put in place (a rejoin's) starts with no surrender of the
/// one it replaced pending: an order given to the replaced game never
/// reaches the lockstep, so nothing is left to wait for.
#[test]
fn a_game_put_in_place_has_no_surrender_pending() {
    let (mut c, _w) = begun(&["Ann"], 0);
    let s = c.session.as_mut().unwrap();
    s.leave_after_surrender = true;
    let g = copy_of(&s.play.game);
    s.replace_game(g);
    assert!(!s.leave_after_surrender);
}

/// The game a client could rejoin: slot `slot` of the scripted room.
fn rejoin_entry(slot: u8) -> Rejoin {
    Rejoin {
        content: None,
        relay: SCRIPTED.into(),
        code: CODE.into(),
        slot,
        ticket: [7; 16],
    }
}

/// #506: a rejoin whose game came, whole but unusable, while the map still
/// loaded fails once the map has loaded; the client is then back on the
/// multiplayer screen with the reason, not left on the loading screen of a
/// game it no longer has.
#[test]
fn a_rejoin_whose_game_sent_does_not_load_goes_back_to_the_multiplayer_screen() {
    let mut c = scripted_client("Ann");
    c.settings.rejoin = Some(rejoin_entry(0));
    c.shell.screen = Screen::Multiplayer;
    c.net_menu(NetHit::Reconnect);
    let w = last_wire();
    assert_eq!(w.borrow().url, SCRIPTED);
    let (asked, _) = take_sent(&w);
    assert!(matches!(asked.as_slice(), [ToRelay::Rejoin { .. }]));
    let begin = begins(&["Ann"], 5).remove(0);
    tell(&w, &FromRelay::Rejoined(begin));
    tell(
        &w,
        &FromRelay::Snapshot(Part {
            serve: 0,
            part: 0,
            parts: 1,
            bytes: b"not a game".to_vec(),
        }),
    );
    c.update(0);
    assert_eq!(c.shell.screen, Screen::Game, "the map loads");
    assert!(c.job.is_some(), "the start job is out");
    run_start(&mut c);
    assert!(c.session.is_none(), "no game is left to play");
    assert_eq!(
        c.shell.screen,
        Screen::Multiplayer,
        "the client is back on the multiplayer screen"
    );
    assert!(
        c.net_status.0.contains("rejoin"),
        "the screen says why: {:?}",
        c.net_status
    );
    // The screen answers: Back goes to the main menu.
    c.update(10);
    c.net_menu(NetHit::Back);
    assert_eq!(c.shell.screen, Screen::Menu);
}

/// Hands the client a lockstep message of the relay's own.
fn tell_lockstep(w: &Shared, body: Body) {
    let bytes = game_wire::encode(&Envelope { from: RELAY, body });
    w.borrow_mut().inbox.push_back(bytes);
}

/// How many of their sender's frames, from frame 0, the lockstep messages
/// `msgs` carry at most.
fn frames_in(msgs: &[Vec<u8>]) -> u32 {
    msgs.iter()
        .filter_map(|b| game_wire::decode(b).ok())
        .filter_map(|e| match e.body {
            Body::Frames(f) => Some(f.first + f.frames.len() as u32),
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

/// The number of the frame in `msgs` that readmits `slot`, if one does.
fn resume_frame(msgs: &[Vec<u8>], slot: u8) -> Option<u32> {
    msgs.iter()
        .filter_map(|b| game_wire::decode(b).ok())
        .find_map(|e| match e.body {
            Body::Frames(f) => f
                .frames
                .iter()
                .position(|fr| fr.resume == Some(slot))
                .map(|i| f.first + i as u32),
            _ => None,
        })
}

/// The client's slot in its game.
fn slot_of(c: &Client) -> u8 {
    c.net
        .as_ref()
        .and_then(|n| n.begin.as_ref())
        .map(|b| b.you)
        .expect("a game began")
}

/// The tick the client's game is at (0 without a game).
fn world_tick(c: &Client) -> i32 {
    c.session.as_ref().map_or(0, |s| s.play.game.world.tick)
}

/// The client's lockstep session.
fn lockstep_of(c: &Client) -> Option<&glasnost_net::Session> {
    c.net.as_ref().and_then(|n| n.lockstep.as_ref())
}

/// Ann and Bob play to tick `to` on the scripted relay, every message
/// passed on at once; Ann sets the game speed to `speed` on the way (the
/// order carried out on both machines). Bob's link then goes, and the
/// relay tells Ann which of his frames count. Ann, her link, Bob's slot
/// and the clock.
fn played_until_bob_drops(to: i32, speed: u8) -> (Client, Shared, u8, i64) {
    let persons = ["Ann", "Bob"];
    let (mut a, wa) = begun(&persons, 0);
    let (mut b, wb) = begun(&persons, 1);
    let bob = slot_of(&b);
    let mut kept = 0;
    let mut asked = false;
    let mut t = 0;
    loop {
        t += 4;
        a.update(t);
        b.update(t);
        let (_, from_a) = take_sent(&wa);
        let (_, from_b) = take_sent(&wb);
        kept = kept.max(frames_in(&from_b));
        wb.borrow_mut().inbox.extend(from_a);
        wa.borrow_mut().inbox.extend(from_b);
        if !asked && world_tick(&a) >= 20 {
            a.session.as_mut().unwrap().play.change_speed(speed);
            asked = true;
        }
        let at = |c: &Client| {
            world_tick(c) >= to
                && c.session
                    .as_ref()
                    .is_some_and(|s| s.play.game.world.game_speed == speed)
        };
        if at(&a) && at(&b) {
            break;
        }
        assert!(t < 120_000, "the game runs to tick {to}");
    }
    tell_lockstep(&wa, Body::Dropped { slot: bob, kept });
    (a, wa, bob, t)
}

/// Bob reconnects on a new client: the relay answers with the game's start
/// and asks Ann to send him the game.
fn bob_reconnects(wa: &Shared, bob: u8) -> (Client, Shared) {
    let mut b = scripted_client("Bob");
    b.settings.rejoin = Some(rejoin_entry(bob));
    b.shell.screen = Screen::Multiplayer;
    b.net_menu(NetHit::Reconnect);
    let wb = last_wire();
    let (asked, _) = take_sent(&wb);
    assert!(matches!(asked.as_slice(), [ToRelay::Rejoin { .. }]));
    let begin = begins(&["Ann", "Bob"], 5).remove(1);
    tell(&wb, &FromRelay::Rejoined(begin));
    tell_lockstep(
        wa,
        Body::Serve {
            slot: bob,
            on: true,
        },
    );
    (b, wb)
}

/// One round of the scripted relay during Bob's rejoin: Ann's parts of the
/// game go to Bob, Ann's lockstep messages to Bob (or to `held`, while it
/// is given), Bob's to Ann; Bob's word that he caught up has the relay ask
/// Ann to readmit him. Returns whether Bob said so in the round.
fn rejoin_round(wa: &Shared, wb: &Shared, bob: u8, held: Option<&mut Vec<Vec<u8>>>) -> bool {
    let (lobby_a, game_a) = take_sent(wa);
    for m in lobby_a {
        if let ToRelay::Snapshot(p) = m {
            tell(wb, &FromRelay::Snapshot(p));
        }
    }
    match held {
        Some(h) => h.extend(game_a),
        None => wb.borrow_mut().inbox.extend(game_a),
    }
    let (lobby_b, game_b) = take_sent(wb);
    let mut caught_up = false;
    for m in lobby_b {
        if m == ToRelay::CaughtUp {
            tell_lockstep(wa, Body::Resume { slot: bob });
            caught_up = true;
        }
    }
    wa.borrow_mut().inbox.extend(game_b);
    caught_up
}

/// #510: a rejoining peer's lockstep session starts at the period of the
/// game speed in force in the game sent (here changed during play), not at
/// the room's, which the fresh game it loaded first still has.
#[test]
fn a_rejoin_paces_its_lockstep_at_the_speed_of_the_game_sent() {
    let (mut a, wa, bob, mut t) = played_until_bob_drops(60, 3);
    let (mut b, wb) = bob_reconnects(&wa, bob);
    while lockstep_of(&b).is_none() {
        t += 4;
        a.update(t);
        b.update(t);
        run_start(&mut b);
        rejoin_round(&wa, &wb, bob, None);
        assert!(t < 240_000, "the game sent comes");
    }
    let s = b.session.as_ref().unwrap();
    let speed = s.play.game.world.game_speed;
    assert_eq!(speed, 3, "the game sent has the speed set in play");
    assert_eq!(s.speed, speed);
    let ls = lockstep_of(&b).unwrap();
    assert_eq!(ls.tick_ms(), net_period_ms(speed) as u32);
}

/// #510: a game put in place that has already ended is over for the client
/// too: the end screen's outcome and its fixed scores come with it, rather
/// than waiting for a tick that no peer, its game over, will send.
#[test]
fn a_game_put_in_place_that_has_ended_is_over() {
    let (mut a, _wa) = begun(&["Ann"], 0);
    let mut t = 0;
    let mut asked = false;
    while a.session.as_ref().unwrap().play.end().is_none() {
        t += 4;
        a.update(t);
        if !asked && world_tick(&a) >= 5 {
            a.session.as_mut().unwrap().play.surrender();
            asked = true;
        }
        assert!(
            t < 600_000,
            "Ann's surrender ends the game (tick {}, {:?})",
            world_tick(&a),
            lockstep_of(&a).map(|l| l.phase())
        );
    }
    let ended = copy_of(&a.session.as_ref().unwrap().play.game);
    let (mut c, _wc) = begun(&["Ann"], 0);
    let s = c.session.as_mut().unwrap();
    assert!(s.play.end().is_none());
    s.replace_game(ended);
    assert!(s.play.end().is_some(), "the game put in place is over");
    let sent = &a.session.as_ref().unwrap().play.game;
    s.speed = if sent.world.game_speed == 6 { 5 } else { 6 };
    s.replace_game(copy_of(sent));
    assert_eq!(
        s.speed, s.play.game.world.game_speed,
        "the paced speed is the game's"
    );
}

/// #512: the relay's link goes while the network game's map loads. The
/// multiplayer screen it goes back to shows that the client is still at
/// work, and a load that then fails leaves it there, not on an empty setup
/// screen.
#[test]
fn a_link_lost_while_the_map_loads_leaves_a_working_multiplayer_screen() {
    let mut c = scripted_client("Ann");
    c.shell.screen = Screen::Multiplayer;
    c.net_menu(NetHit::Host);
    let w = last_wire();
    tell(&w, &FromRelay::Room(room_view(&["Ann"], 0)));
    let begin = begins(&["Ann"], 0).remove(0);
    tell(&w, &FromRelay::Begin(begin));
    c.update(0);
    assert!(c.busy(), "the map loads");
    assert!(c.settings.rejoin.is_some(), "the game can be rejoined");
    assert!(c.shell.setup.is_none(), "no skirmish was set up");
    w.borrow_mut().closed = Some("the relay went".into());
    c.update(4);
    assert_eq!(c.shell.screen, Screen::Multiplayer);
    assert!(c.busy(), "the map still loads");
    let (d, _) = c.frame();
    let loading = c.status.clone();
    assert!(
        d.texts().iter().any(|t| t.contains(&loading)),
        "the screen shows the work going on ({loading:?})"
    );
    let Some(Job::Start { vfs, .. }) = c.job.take() else {
        panic!("the start job");
    };
    c.done(Done::Started(
        vfs,
        Box::new(Err("the map would not load".into())),
        SoundBank::new(),
    ));
    assert!(!c.busy());
    assert_eq!(
        c.shell.screen,
        Screen::Multiplayer,
        "the failed load leaves the client on the multiplayer screen"
    );
    let _ = c.frame();
    c.net_menu(NetHit::Back);
    assert_eq!(c.shell.screen, Screen::Menu);
}

/// #511: a rejoining peer's unpaced catch-up stops at the tick that
/// readmits it; the ticks after it are live and paced, not run in the same
/// update with their sounds and the speed's pacing dropped.
#[test]
fn a_rejoin_s_catch_up_stops_at_the_tick_that_readmits_it() {
    let (mut a, wa, bob, mut t) = played_until_bob_drops(40, 3);
    let (mut b, wb) = bob_reconnects(&wa, bob);
    // Up to Bob's word that he caught up, every message passes at once.
    loop {
        t += 4;
        a.update(t);
        b.update(t);
        run_start(&mut b);
        if rejoin_round(&wa, &wb, bob, None) {
            break;
        }
        assert!(t < 240_000, "Bob catches up");
    }
    // Ann's messages to Bob are then held a while, readmitting frame and
    // live frames after it, and come to him in one batch.
    let mut held = Vec::new();
    let until = t + 1_000;
    while t < until {
        t += 4;
        a.update(t);
        rejoin_round(&wa, &wb, bob, Some(&mut held));
    }
    let f = resume_frame(&held, bob).expect("Ann's frames readmit Bob");
    assert!(
        frames_in(&held) > f + 1,
        "the batch carries live frames after the readmitting one ({} frames, readmitted at {f})",
        frames_in(&held)
    );
    let ran = lockstep_of(&b).unwrap().ran();
    assert!(
        f + 1 - ran < 10, // nocite: our own netcode (the client's catch-up runs at most 10 ticks an update)
        "the readmitting tick is within one update's catch-up ({ran} run, {f})"
    );
    wb.borrow_mut().inbox.extend(held);
    t += 4;
    b.update(t);
    let ls = lockstep_of(&b).unwrap();
    assert!(!ls.catching_up(), "the batch readmits Bob");
    assert_eq!(
        ls.ran(),
        f + 1,
        "the catch-up ends with the readmitting tick"
    );
}

/// #507: a lockstep message that comes in the same batch as the game's
/// start, behind it, counts: here the relay's word that Bob dropped before
/// his game began, without which Ann waits for him for ever.
#[test]
fn a_lockstep_message_behind_the_start_in_one_batch_counts() {
    let persons = ["Ann", "Bob"];
    let mut a = scripted_client("Ann");
    a.shell.screen = Screen::Multiplayer;
    a.net_menu(NetHit::Host);
    let w = last_wire();
    let _ = take_sent(&w);
    let begin = begins(&persons, 5).remove(0);
    let bob = 1 - begin.you;
    tell(&w, &FromRelay::Begin(begin));
    tell_lockstep(&w, Body::Dropped { slot: bob, kept: 0 });
    a.update(0);
    run_start(&mut a);
    let mut t = 0;
    while t < 2_000 {
        t += 4;
        a.update(t);
    }
    let ls = lockstep_of(&a).expect("Ann's lockstep");
    assert_eq!(ls.phase(), Phase::Running, "Ann does not wait for Bob");
    assert!(world_tick(&a) > 0, "Ann's game runs");
}

/// #514: a host whose install lacks the room's map (one made host when
/// the host before left) cannot start the room: the game would begin for
/// everyone and fail at once for the host.
#[test]
fn a_host_without_the_room_s_map_cannot_start_it() {
    let mut a = scripted_client("Ann");
    a.shell.screen = Screen::Multiplayer;
    a.net_menu(NetHit::Host);
    let w = last_wire();
    let mut v = room_view(&["Ann"], 0);
    v.map = MapChoice {
        hash: "map-not-installed".into(),
        label: "elsewhere".into(),
        starts: 8,
    };
    assert_eq!(v.you, v.host, "Ann is the host");
    tell(&w, &FromRelay::Room(v));
    a.update(0);
    assert_eq!(a.shell.screen, Screen::Room);
    let _ = take_sent(&w);
    let _ = a.frame();
    if let Some(r) = a.setup_targets.rect_of(&SetupHit::Start_) {
        click(&mut a, r);
    }
    a.update(4);
    let (sent, _) = take_sent(&w);
    assert!(
        !sent.contains(&ToRelay::Start),
        "no start is asked for: {sent:?}"
    );
}

/// Ann and Bob play on the scripted relay, every message passed on at
/// once, for `ms` of the clock from `t`.
fn play_on(a: &mut Client, wa: &Shared, b: &mut Client, wb: &Shared, t: &mut i64, ms: i64) {
    let until = *t + ms;
    while *t < until {
        *t += 4;
        a.update(*t);
        b.update(*t);
        let (_, from_a) = take_sent(wa);
        let (_, from_b) = take_sent(wb);
        wb.borrow_mut().inbox.extend(from_a);
        wa.borrow_mut().inbox.extend(from_b);
    }
}

/// #513: in a network game the ticks go on behind the open options menu,
/// but the battlefield does not scroll behind it: the arrows the menu takes
/// move nothing else.
#[test]
fn the_battlefield_does_not_scroll_behind_the_network_options_menu() {
    let persons = ["Ann", "Bob"];
    let (mut a, wa) = begun(&persons, 0);
    let (mut b, wb) = begun(&persons, 1);
    let mut t = 0;
    play_on(&mut a, &wa, &mut b, &wb, &mut t, 500);
    assert!(world_tick(&a) > 0, "the game runs");
    // Held arrows scroll the battlefield while the menu is closed.
    let centre = |c: &Client| c.session.as_ref().unwrap().centre();
    let before = centre(&a);
    a.held = [false, true, false, true];
    play_on(&mut a, &wa, &mut b, &wb, &mut t, 300);
    assert_ne!(centre(&a), before, "the arrows scroll");
    a.held = [true, false, true, false];
    play_on(&mut a, &wa, &mut b, &wb, &mut t, 100);
    // The menu opens; the ticks go on, the view stays.
    assert!(a.session.as_mut().unwrap().open_options());
    let ticks = world_tick(&a);
    let before = centre(&a);
    play_on(&mut a, &wa, &mut b, &wb, &mut t, 300);
    assert!(world_tick(&a) > ticks, "the ticks go on");
    assert_eq!(centre(&a), before, "the view stays behind the menu");
}

/// #513: Ann's options menu, left open while Bob changes the speed and
/// closed with its speed control untouched, sends no speed change: Bob's
/// change holds.
#[test]
fn an_untouched_speed_control_does_not_undo_another_player_s_change() {
    let persons = ["Ann", "Bob"];
    let (mut a, wa) = begun(&persons, 0);
    let (mut b, wb) = begun(&persons, 1);
    let mut t = 0;
    play_on(&mut a, &wa, &mut b, &wb, &mut t, 300);
    let speed = a.session.as_ref().unwrap().play.game.world.game_speed;
    let other = if speed == 3 { 4 } else { 3 };
    assert!(a.session.as_mut().unwrap().open_options());
    b.session.as_mut().unwrap().play.change_speed(other);
    play_on(&mut a, &wa, &mut b, &wb, &mut t, 1_000);
    let s = a.session.as_mut().unwrap();
    assert_eq!(s.play.game.world.game_speed, other, "Bob's change ran");
    s.close_options();
    let sent = s.play.outbox.clone().unwrap_or_default();
    assert!(
        !sent
            .iter()
            .any(|o| matches!(o, glasnost_sim::orders::Order::GameSpeed { .. })),
        "Ann sends no speed change: {sent:?}"
    );
    play_on(&mut a, &wa, &mut b, &wb, &mut t, 1_000);
    assert_eq!(
        b.session.as_ref().unwrap().play.game.world.game_speed,
        other,
        "Bob's change holds"
    );
}

/// #515: while the game's chat line is open it takes every key but the
/// arrows (which scroll on); Delete is no route command then.
#[test]
fn the_game_s_chat_line_takes_the_keys_but_the_arrows() {
    let (mut c, _w) = begun(&["Ann", "Bob"], 0);
    c.key(Key::Enter, true);
    c.key(Key::Enter, false);
    assert!(c.typing(), "Enter opens the chat line");
    for k in [Key::Delete, Key::Tab, Key::PageUp] {
        assert!(c.net_key(k), "the chat line takes {k:?}");
    }
    assert!(!c.net_key(Key::Left), "an arrow scrolls on");
    assert!(c.typing());
}

/// #515: the sidebar's options control, clicked while the chat line is
/// open, closes the line: the menu's keys are the menu's.
#[test]
fn the_options_menu_opened_by_click_closes_the_chat_line() {
    let (mut c, _w) = begun(&["Ann", "Bob"], 0);
    c.key(Key::Enter, true);
    c.key(Key::Enter, false);
    assert!(c.typing());
    let _ = c.frame();
    let r = c
        .session
        .as_ref()
        .unwrap()
        .hud_targets()
        .rect_of(&glasnost_ui::hud::HudHit::Options)
        .expect("the options control");
    click(&mut c, r);
    assert!(c.session.as_ref().unwrap().paused, "the menu is open");
    assert!(!c.typing(), "the chat line closed");
}

/// #515: Enter while the network game's map loads opens no chat line: none
/// is drawn, so what is typed would go nowhere to be seen.
#[test]
fn enter_while_the_map_loads_opens_no_chat_line() {
    let mut c = scripted_client("Ann");
    c.shell.screen = Screen::Multiplayer;
    c.net_menu(NetHit::Host);
    let w = last_wire();
    let begin = begins(&["Ann", "Bob"], 5).remove(0);
    tell(&w, &FromRelay::Begin(begin));
    c.update(0);
    assert_eq!(c.shell.screen, Screen::Game);
    assert!(c.session.is_none(), "the map loads");
    c.key(Key::Enter, true);
    c.key(Key::Enter, false);
    assert!(!c.typing(), "no chat line while the map loads");
}

/// #516: the game kept for a rejoin names the relay the client connected
/// to, not what the relay field says when the game begins (edited while
/// the client connected).
#[test]
fn the_game_kept_for_a_rejoin_names_the_relay_connected_to() {
    let mut c = scripted_client("Ann");
    c.shell.screen = Screen::Multiplayer;
    c.net_menu(NetHit::Host);
    let w = last_wire();
    assert_eq!(w.borrow().url, SCRIPTED);
    c.netform.relay = "ws://elsewhere.invalid/".into();
    tell(&w, &FromRelay::Room(room_view(&["Ann"], 0)));
    tell(&w, &FromRelay::Begin(begins(&["Ann"], 0).remove(0)));
    c.update(0);
    let kept = c.settings.rejoin.clone().expect("the game is kept");
    assert_eq!(kept.relay, SCRIPTED);
}

/// The colour and the start Ann's click on `hit` asks the relay for, in a
/// room whose rows 1 and 2 hold `others` (colour, start) and whose row 0
/// (Ann's) holds `mine`.
fn asked_for(
    mine: (Option<u8>, Option<u32>),
    others: [(Option<u8>, Option<u32>); 2],
    hit: SetupHit,
) -> (Option<u8>, Option<u32>) {
    let mut a = scripted_client("Ann");
    a.shell.screen = Screen::Multiplayer;
    a.net_menu(NetHit::Host);
    let w = last_wire();
    let mut v = room_view(&["Ann", "Bob"], 0);
    for (row, (colour, start)) in [(0, mine), (1, others[0]), (2, others[1])] {
        v.setup.slots[row].colour = colour;
        v.setup.slots[row].start = start;
    }
    tell(&w, &FromRelay::Room(v));
    a.update(0);
    let _ = take_sent(&w);
    press_room(&mut a, hit);
    let (sent, _) = take_sent(&w);
    match sent.as_slice() {
        [ToRelay::Edit(Edit::Choices { colour, start, .. })] => (*colour, *start),
        _ => panic!("one choice asked for: {sent:?}"),
    }
}

/// #508: the room's colour and start selectors step over the values the
/// other occupied rows hold, which the relay would refuse, so that every
/// free value and Random can be reached.
#[test]
fn the_room_s_colour_and_start_step_over_the_values_taken() {
    let others = [(Some(0), Some(0)), (Some(7), Some(7))];
    let from_random = (None, None);
    assert_eq!(
        asked_for(from_random, others, SetupHit::Colour(0, 1)).0,
        Some(1)
    );
    assert_eq!(
        asked_for(from_random, others, SetupHit::Colour(0, -1)).0,
        Some(6)
    );
    assert_eq!(
        asked_for(from_random, others, SetupHit::Start(0, 1)).1,
        Some(1)
    );
    assert_eq!(
        asked_for(from_random, others, SetupHit::Start(0, -1)).1,
        Some(6)
    );
    // Hemmed in on both sides: the next free value either way.
    let others = [(Some(1), Some(1)), (Some(3), Some(3))];
    let mine = (Some(2), Some(2));
    assert_eq!(asked_for(mine, others, SetupHit::Colour(0, 1)).0, Some(4));
    assert_eq!(asked_for(mine, others, SetupHit::Colour(0, -1)).0, Some(0));
    assert_eq!(asked_for(mine, others, SetupHit::Start(0, 1)).1, Some(4));
    assert_eq!(asked_for(mine, others, SetupHit::Start(0, -1)).1, Some(0));
}

/// #557: even without a redraw the link stays alive and drains early
/// messages during a real, blocked native start. Losing the link then
/// cancels that start, but the client gets its mounted install back.
#[test]
fn the_pump_runs_while_a_native_start_waits_for_io() {
    use crate::game::native_jobs::tests::{Gate, files, loader};

    let gate = Gate::default();
    let (mut loader, events) = loader();
    let mut c = scripted_client("Ann");
    c.mount(files(&gate, 1));
    for _ in 0..2 {
        loader.dispatch(&mut c);
        loader.finish(
            &mut c,
            events.recv_timeout(Duration::from_secs(30)).unwrap(),
        );
    }
    let mut begin = begins(&["Ann"], 5).remove(0);
    begin.map.starts = c.install.as_ref().unwrap().maps[0].1.starts;
    begin
        .map
        .hash
        .clone_from(&c.install.as_ref().unwrap().map_hashes[0]);
    c.shell.screen = Screen::Multiplayer;
    c.net_menu(NetHit::Host);
    let w = last_wire();
    tell(&w, &FromRelay::Room(room_view(&["Ann"], 0)));
    tell(&w, &FromRelay::Begin(begin));
    c.update(0);
    assert!(matches!(c.job, Some(Job::Start { .. })), "{}", c.status);
    assert!(c.settings.rejoin.is_some());
    let (entered, release) = gate.arm();
    loader.dispatch(&mut c);
    entered.recv_timeout(Duration::from_secs(30)).unwrap();
    let _ = take_sent(&w);
    tell(&w, &FromRelay::Pong { stamp: 1 });
    let mut pump = Pump::default();
    assert!(pump.between_frames(&mut c, 5_000));
    assert!(w.borrow().inbox.is_empty());
    assert!(
        take_sent(&w)
            .0
            .iter()
            .any(|m| matches!(m, ToRelay::Ping { .. }))
    );
    assert!(c.busy() && c.session.is_none());
    w.borrow_mut().closed = Some("relay went away".into());
    assert!(pump.between_frames(&mut c, 5_100));
    assert_eq!(c.shell.screen, Screen::Multiplayer);
    release.send(()).unwrap();
    loader.finish(
        &mut c,
        events.recv_timeout(Duration::from_secs(30)).unwrap(),
    );
    assert!(c.vfs.is_some() && !c.busy() && c.session.is_none());
    assert_eq!(c.shell.screen, Screen::Multiplayer);
    assert!(
        c.net_status.0.contains("relay went away"),
        "{:?}",
        c.net_status
    );
}
