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
use crate::settings::Rejoin;
use glasnost_net::lobby::wire as lobby_wire;
use glasnost_net::lobby::{
    Begin, Edit, FromRelay, MapChoice, MemberId, Offered, Part, Room, ToRelay,
};
use glasnost_ui::netmenu::NetHit;
use glasnost_ui::setup::Setup;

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

/// The member id of person `k` of a scripted room.
fn member(k: usize) -> MemberId {
    k as MemberId + 1
}

/// The start of a room of `persons` (the first the host) and one computer
/// player, on the synthetic map: each person's [`Begin`], in order.
fn begins(persons: &[&str], seed: u32) -> Vec<Begin> {
    let rules = install().setup;
    let rules_hash = fixture::rules().hash.clone();
    let create = ToRelay::Create {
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
    let started = room
        .start(host, seed, glasnost_net::Params::default())
        .expect("the room starts");
    (0..n)
        .map(|k| started.begin_for(member(k)).expect("a person's start"))
        .collect()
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
