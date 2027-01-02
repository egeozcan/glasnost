//! The client's network side (M9 N3): the multiplayer screen, a relay or
//! browser room, the lockstep-paced game and chat. Our own netcode; no spec
//! applies beyond the setup rules the room shares with a skirmish.
//!
//! One [`Link`] carries both protocols: the lobby's messages (magic `GL`,
//! `glasnost_net::lobby::wire`) are this module's, the lockstep's (magic
//! `GN`) go to the game's [`Lockstep`] session, which has no I/O of its
//! own. Lockstep bytes that arrive while the map still loads are kept and
//! handed over once the session exists.
//!
//! In a network game the person's orders go into `Play::outbox`; the
//! client hands them to the session, and the world changes only when the
//! session runs a tick (`Session::step_by`). The pacer says when a tick is
//! due, the session whether it can run.
//!
//! Every network game keeps desync evidence (`glasnost_net::desync`, M9
//! N4): at a mismatch the client makes a report, stores it through its
//! [`SaveReport`](super::report::SaveReport) (a file natively, a download
//! in the browser), tells the other peers its digest and says where it
//! went.
//!
//! In a relay room, a person whose link goes mid-game can come back (M9 N5). The client
//! keeps the game's relay, room, slot and ticket in the settings store
//! while the game runs, so that the multiplayer screen offers
//! **Reconnect**, also after a restart. A rejoin loads the map as at the
//! start, takes the game a live peer sends ([`glasnost_net::rejoin`]),
//! puts it in place of the fresh one, runs the ticks it missed as fast as
//! it can and is readmitted. A peer the relay asks sends the game in
//! parts, one every 25 ms, while it plays on.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

#[path = "client_room_content.rs"]
mod content;
#[path = "client_options.rs"]
mod options;
pub(super) use content::{Rules, Shared};
pub(super) use options::OptionNote;

use glasnost_net::desync::{Bundle, Evidence, Perturb};
use glasnost_net::lobby::wire::{self as lobby_wire};
use glasnost_net::lobby::{
    Begin, CHAT_CHARS, Edit, FromRelay, MapChoice, Offered, Part, Refusal, RoomView, ToRelay,
    normalise_code,
};
use glasnost_net::rejoin::{self, Assembler, Transfer};
use glasnost_net::start::SlotKind as StartKind;
use glasnost_net::{
    Config, Event as NetEvent, Field, Paths, Phase, Session as Lockstep, StartInfo, Tick, Via,
};
use glasnost_sim::world::HouseId;
use glasnost_ui::chat::Line;
use glasnost_ui::draw::{DrawList, colour};
use glasnost_ui::geom::{Point, Rect};
use glasnost_ui::netmenu::{NetField, NetHit};
use glasnost_ui::setup::{MAX_SLOTS, MapEntry, RoomChat, RoomFrame, Setup, SetupHit, SlotKind};
use glasnost_ui::shell::Screen;

use super::{Client, Job};
use crate::game::direct::{Direct, Ice, Mesh, PairStats};
use crate::game::link::{BrowserRole, Link, LinkState};
use crate::mapview::live::net_period_ms;
use crate::settings::Rejoin;

/// Hosting a save and loading a room must resolve identical settings,
/// including which houses are controlled by people who are absent.
pub(super) fn room_lobby(
    setup: &Setup,
    rules: &glasnost_ui::setup::SetupRules,
    map: &MapChoice,
) -> Result<glasnost_ui::setup::Lobby, String> {
    let entries = [MapEntry {
        label: map.label.clone(),
        starts: map.starts,
    }];
    let mut lobby = setup
        .lobby(rules, &entries)
        .map_err(|why| format!("The room's setup cannot start here: {why}"))?;
    // spec: S-0213 claim 15 (check the actor's owner when applying)
    lobby.settings.network = true;
    // design: #439 (no network game has dummy mode)
    lobby.dummy = false;
    Ok(lobby)
}

/// Mission-aware room lobby builder used identically for live co-op campaign
/// launches and saved-room verification (`#631`).
pub(super) fn mission_room_lobby(
    setup: &Setup,
    rules: &glasnost_ui::setup::SetupRules,
    map: &MapChoice,
) -> Result<glasnost_ui::setup::Lobby, String> {
    let entries = [MapEntry {
        label: map.label.clone(),
        starts: map.starts,
    }];
    let mut lobby = setup
        .mission_lobby(rules, &entries)
        .map_err(|why| format!("The mission room setup cannot start here: {why}"))?;
    lobby.settings.network = true;
    lobby.dummy = false;
    Ok(lobby)
}

/// One other person's pair, as [`Client::direct_stats`] gives it (N7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairReport {
    /// The other person's slot.
    pub slot: u8,
    /// Whether this client makes direct links at all.
    pub enabled: bool,
    /// Whether the pair's link is open now.
    pub open: bool,
    /// The link's numbers.
    pub stats: PairStats,
    /// How the slot's frames came.
    pub paths: Option<Paths>,
    /// The session's round-trip estimate to the slot, in milliseconds.
    pub rtt_ms: Option<u32>,
}

/// The build a client names in a room and in the lockstep handshake.
pub const BUILD: &str = glasnost_net::BUILD;

/// The build a test client names ([`Client::set_test`]): not [`BUILD`], so
/// a room or a game of ordinary clients refuses it.
pub fn test_build() -> String {
    format!("{BUILD} (test)")
}

/// The hex digits of a report's digest a notice shows.
// nocite: our own netcode
const DIGEST_SHOWN: usize = 12;

/// How long the lockstep waits for a peer's frame before the game names
/// whom it waits for.
// nocite: our own netcode
const STALL_MS: u64 = 1_000;

/// The chat lines and notices kept.
// nocite: our own layout
const CHAT_KEPT: usize = 100;

/// How long a chat line stays over the battlefield.
// nocite: our own layout
const CHAT_SHOWN_MS: i64 = 10_000;

/// The lockstep bytes kept while the map loads (and, for a rejoin, until
/// the game sent has come): a rejoin that needs more fails.
// nocite: our own netcode (minutes of a full game's frames)
const EARLY_BYTES: usize = 16 * 1024 * 1024;

/// The most ticks a rejoining peer runs in one update while it catches up.
// nocite: our own netcode (far faster than any game speed at 60 updates a second)
const CATCH_UP_TICKS: u32 = 10;

/// How often a serving peer sends the next part of the game, in
/// milliseconds: some 40 parts a second, well inside the relay's rate.
// nocite: our own netcode
const PART_EVERY_MS: u64 = 25;

/// How many ticks ahead of the slowest peer this one may run before its
/// pacer stretches the tick period by half.
// nocite: our own netcode (Session::ahead's slack)
const AHEAD_STRETCH: i64 = 1;

/// The checkpoint hashes kept for [`Client::take_checkpoints`] until taken;
/// older ones go first.
// nocite: our own netcode (a few minutes of checkpoints at any game speed)
const CHECKPOINTS_KEPT: usize = 4096;

/// How often a client in a game pings the relay, in milliseconds (M9 N7:
/// the relay path's round trip, beside the direct links').
// nocite: our own netcode (once a second, well inside the relay's message rate)
const RELAY_PING_MS: u64 = 1_000;

/// The shortest wait between two updates of a network game by the pump
/// (fixed after the M9 exit run), in milliseconds: while the game waits
/// for frames, or catches up after a rejoin, the pump does not spin.
// nocite: our own netcode (a fraction of the fastest network period)
const WAKE_MIN_MS: u64 = 4;

/// The wait between two updates by the pump on the network screens and
/// while a game loads, in milliseconds.
// nocite: our own netcode (the room and the start answer within a few frames' time)
const WAKE_LINK_MS: u64 = 50;

/// What the person asked the relay for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Intent {
    /// Create a room.
    Host,
    /// Join the room of this code.
    Join(String),
    /// Host a hub in this browser or join one via its invitation.
    Browser(BrowserRole),
    /// Rejoin this game (N5).
    Rejoin(Rejoin),
}

/// A second click is meaningful only after drawing the warning for the first.
struct LayoutConfirmation {
    revision: u64,
    delta: i32,
    shown: bool,
}

/// One room connection, including the lobby and the game it starts.
pub(super) struct Net {
    pub(super) sharing: content::Sharing,
    /// Identifies this connection while the final map is loading.
    lifetime: Arc<()>,
    link: Box<dyn Link>,
    /// The relay address the link went to (design: net (#516): the game
    /// kept for a rejoin names it, whatever the relay field says later).
    /// Browser rooms have no relay address or rejoin route.
    pub(super) relay: Option<String>,
    pub(super) intent: Intent,
    /// The room, once in one.
    pub(super) room: Option<RoomView>,
    moving_seat: Option<usize>,
    pending_options: Option<(u64, glasnost_sim::mod_options::ModOptions)>,
    /// Local feedback awaiting a room frame, independent of relay notices.
    option_notice: Option<OptionNote>,
    confirm_layout: Option<LayoutConfirmation>,
    /// Chat lines and notices with their host time of arrival.
    pub(super) chat: Vec<(i64, Line)>,
    /// The chat line being typed.
    pub(super) input: String,
    /// Typing goes to the chat (the room's chat field has the focus; in
    /// the game, the chat line is open).
    pub(super) typing: bool,
    /// A line for the room screen (the last refusal).
    pub(super) note: Option<(String, bool)>,
    /// The room's start, once it began.
    pub(super) begin: Option<Begin>,
    /// The game's lockstep session.
    pub(super) lockstep: Option<Lockstep>,
    /// The game's desync evidence, kept from the session's start.
    pub(super) evidence: Option<Evidence>,
    /// The first desync's tick, once one is noticed.
    pub(super) desynced: Option<u32>,
    early: Vec<Vec<u8>>,
    /// The bytes in `early`.
    early_bytes: usize,
    /// Lockstep bytes were not kept for want of room.
    early_lost: bool,
    /// The game sent for a rejoin, while its parts come (N5).
    rejoin: Option<Assembler>,
    /// The game sent for a rejoin, once all of it came and until the
    /// session starts from it.
    transfer: Option<Vec<u8>>,
    /// The rejoining peer has told the relay it caught up.
    caught_up_sent: bool,
    /// The parts of the game this peer sends rejoining peers, encoded,
    /// with their slots.
    serving: VecDeque<(u8, Vec<u8>)>,
    /// When the last part went.
    last_part: Option<u64>,
    /// The rejoining peers' slots whose game is still to be made.
    to_serve: BTreeSet<u8>,
    /// The number of the relay's latest ask to serve each slot, put in
    /// every part sent for it (#490).
    serve_ids: BTreeMap<u8, u32>,
    /// Bytes of game this peer sent rejoining peers, and the bytes of the
    /// game it was sent (counts for the local lane).
    sent_bytes: u64,
    received_bytes: Option<usize>,
    stalled_since: Option<u64>,
    last_tick: Option<u64>,
    /// The game's checkpoints as this peer ran them (tick, its state hash),
    /// until taken (M9 N6, the soak's per-checkpoint log).
    checkpoints: VecDeque<(u32, glasnost_net::wire::Hash)>,
    /// Whom the game waits for, once it has waited [`STALL_MS`].
    pub(super) waiting: Option<String>,
    /// Why the game cannot start (a handshake refusal).
    pub(super) refused: Option<String>,
    /// Why the link closed, once it did.
    pub(super) closed: Option<String>,
    /// How this client makes direct links in its game (M9 N7).
    direct: Option<Direct>,
    /// The direct links, once the game's session runs.
    mesh: Option<Mesh>,
    /// The relay's round trip, smoothed, and its range, in milliseconds.
    relay_rtt: Option<u32>,
    relay_rtt_range: Option<(u32, u32)>,
    next_relay_ping: u64,
    /// Slots whose two copies of a frame differed (each told once).
    conflicted: BTreeSet<u8>,
}

impl Net {
    pub(super) fn new(link: Box<dyn Link>, relay: Option<String>, intent: Intent) -> Self {
        Self {
            sharing: content::Sharing::default(),
            lifetime: Arc::new(()),
            link,
            relay,
            intent,
            room: None,
            moving_seat: None,
            pending_options: None,
            option_notice: None,
            confirm_layout: None,
            chat: Vec::new(),
            input: String::new(),
            typing: false,
            note: None,
            begin: None,
            lockstep: None,
            evidence: None,
            desynced: None,
            early: Vec::new(),
            early_bytes: 0,
            early_lost: false,
            rejoin: None,
            transfer: None,
            caught_up_sent: false,
            serving: VecDeque::new(),
            last_part: None,
            to_serve: BTreeSet::new(),
            serve_ids: BTreeMap::new(),
            sent_bytes: 0,
            received_bytes: None,
            stalled_since: None,
            last_tick: None,
            checkpoints: VecDeque::new(),
            waiting: None,
            refused: None,
            closed: None,
            direct: None,
            mesh: None,
            relay_rtt: None,
            relay_rtt_range: None,
            next_relay_ping: 0,
            conflicted: BTreeSet::new(),
        }
    }

    /// Start and rejoin must compare precisely the same layout source and inputs.
    fn game_start(&self, build: &str, s: &crate::game::session::Session, b: &Begin) -> StartInfo {
        let mut info = StartInfo::for_game(build, &s.play.game, &s.map_id, b.params, b.content);
        if self.sharing.has_binding() {
            info.bind_layout_selection(b.setup.option_layout_selected);
        }
        // prepare_room_game verified every idle slot against a saved human.
        // Campaign mission rooms never permit Idle slots.
        if b.mission.is_none()
            && self
                .sharing
                .active
                .as_ref()
                .is_some_and(|a| a.saved.is_some())
        {
            info.slots.clone_from(&b.slots);
        }
        info
    }

    pub(super) fn send(&mut self, m: &ToRelay) {
        self.link.send(lobby_wire::encode(m));
    }

    /// Takes what arrived: the lobby's messages are returned, the
    /// lockstep's go to the session (or are kept until it exists).
    fn receive(&mut self, now: u64) -> Result<Vec<FromRelay>, u8> {
        let mut out = Vec::new();
        // design: net (#507): the lockstep's messages behind the game's start in the same batch are kept too, though the start is taken only after the batch
        let mut began = self.begin.is_some();
        while let Some(bytes) = self.link.recv() {
            if lobby_wire::is_lobby(&bytes) {
                match lobby_wire::decode::<FromRelay>(&bytes) {
                    Ok(m) => {
                        began |= matches!(m, FromRelay::Begin(_) | FromRelay::Rejoined(_));
                        out.push(m);
                    }
                    // A browser guest waits for the host's first preview.
                    // An incompatible version cannot lead to another one.
                    Err(lobby_wire::Error::Version(version)) if !began => return Err(version),
                    Err(e) => log::warn!("a lobby message the client cannot read: {e:?}"),
                }
            } else if let Some(ls) = self.lockstep.as_mut() {
                ls.receive(now, &bytes);
            } else if began {
                if self.early_bytes + bytes.len() <= EARLY_BYTES {
                    self.early_bytes += bytes.len();
                    self.early.push(bytes);
                } else {
                    self.early_lost = true;
                }
            }
        }
        Ok(out)
    }

    /// What a rejoin is doing, while this client is not yet readmitted to
    /// its game (N5).
    fn rejoin_banner(&self) -> Option<String> {
        if !matches!(self.intent, Intent::Rejoin(_)) || self.begin.is_none() {
            return None;
        }
        match (&self.lockstep, &self.rejoin) {
            (Some(ls), _) if ls.catching_up() => {
                Some(format!("Catching up with the game (tick {})...", ls.ran()))
            }
            (Some(_), _) => None,
            (None, Some(asm)) => Some(match asm.progress() {
                (k, Some(n)) => format!("Receiving the game ({k} of {n} parts)..."),
                (_, None) => "Waiting for the game...".into(),
            }),
            (None, None) => Some("Loading the game...".into()),
        }
    }

    /// Sends the next part of the game to a rejoining peer when one is due.
    fn send_parts(&mut self, now: u64) {
        let serving = self.lockstep.as_ref().map(Lockstep::serving);
        // A rejoin the relay called off: its parts go no more.
        self.serving
            .retain(|(s, _)| serving.as_ref().is_some_and(|v| v.contains(s)));
        if self.serving.is_empty()
            || self
                .last_part
                .is_some_and(|t| now.saturating_sub(t) < PART_EVERY_MS)
        {
            return;
        }
        if let Some((_, bytes)) = self.serving.pop_front() {
            self.link.send(bytes);
            self.last_part = Some(now);
        }
    }

    /// Sends what the lockstep session has to send: everything to the
    /// relay, and this peer's frames also on its open direct links (N7).
    fn flush(&mut self, now: u64) {
        if let Some(ls) = self.lockstep.as_mut() {
            for b in ls.poll(now) {
                if let Some(m) = self.mesh.as_mut() {
                    m.send_frames(ls, &b);
                }
                self.link.send(b);
            }
        }
    }

    /// The direct links (N7): set up once the session exists, then their
    /// frames go to the session (which takes only the link's own slot's
    /// frames) and their signals to the relay. A game pings the relay too.
    fn pump_direct(&mut self, now: u64) {
        // A slow map read must not leave the relay silent while the
        // lockstep session is still being built (#557).
        if self.begin.is_some() && now >= self.next_relay_ping {
            self.next_relay_ping = now + RELAY_PING_MS;
            self.send(&ToRelay::Ping { stamp: now as u32 });
        }
        // A browser room already uses reliable WebRTC channels. No
        // second, unreliable mesh or guest-to-guest signaling is needed.
        if self.relay.is_none() {
            return;
        }
        let Some(ls) = self.lockstep.as_mut() else {
            return;
        };
        let mesh = self.mesh.get_or_insert_with(|| {
            let persons: Vec<u8> = ls
                .info()
                .slots
                .iter()
                .enumerate()
                .filter(|(_, s)| s.kind == StartKind::Human)
                .map(|(i, _)| i as u8)
                .collect();
            let direct = self.direct.clone().unwrap_or_else(Direct::off);
            if direct.open.is_none() {
                log::info!("direct links: off; the relay carries every message");
            }
            Mesh::new(ls.me(), &persons, direct)
        });
        for (slot, bytes) in mesh.update(now, ls) {
            ls.receive_via(now, &bytes, Via::Direct(slot));
        }
        for m in mesh.take_signals() {
            self.link.send(lobby_wire::encode(&m));
        }
    }

    /// The relay's answer to a ping.
    fn pong(&mut self, now: u64, stamp: u32) {
        let rtt = (now as u32).wrapping_sub(stamp);
        // An answer older than a minute is not a round trip of this game.
        if rtt > 60_000 {
            return; // nocite: our own netcode (a minute)
        }
        self.relay_rtt = Some(self.relay_rtt.map_or(rtt, |old| (old * 7 + rtt) / 8)); // nocite: our own netcode (the usual one-eighth smoothing)
        self.relay_rtt_range = Some(
            self.relay_rtt_range
                .map_or((rtt, rtt), |(lo, hi)| (lo.min(rtt), hi.max(rtt))),
        );
    }

    /// Keeps a tick's checkpoint hash, if it has one.
    fn checkpoint(checkpoints: &mut VecDeque<(u32, glasnost_net::wire::Hash)>, t: &Tick) {
        if let Some(h) = t.hash {
            if checkpoints.len() >= CHECKPOINTS_KEPT {
                checkpoints.pop_front();
            }
            checkpoints.push_back((t.tick, h));
        }
    }

    fn line(&mut self, now: i64, who: &str, text: &str, notice: bool) {
        self.chat.push((
            now,
            Line {
                who: who.into(),
                text: text.into(),
                notice,
            },
        ));
        if self.chat.len() > CHAT_KEPT {
            let extra = self.chat.len() - CHAT_KEPT;
            self.chat.drain(..extra);
        }
    }

    /// The name of a game slot's player.
    fn slot_name(&self, slot: u8) -> String {
        self.begin
            .as_ref()
            .and_then(|b| b.names.get(usize::from(slot)))
            .cloned()
            .unwrap_or_else(|| format!("slot {}", slot + 1))
    }

    /// The room's code: the room's, or the rejoined game's.
    fn code(&self) -> Option<String> {
        match (&self.room, &self.intent) {
            (Some(v), _) => Some(v.code.clone()),
            (None, Intent::Rejoin(r)) => Some(r.code.clone()),
            _ => None,
        }
    }

    /// The member of this client in the room.
    fn me(&self) -> Option<&glasnost_net::lobby::MemberView> {
        let v = self.room.as_ref()?;
        v.members.iter().find(|m| m.id == v.you)
    }

    /// Closes the link; the relay sees the connection go.
    pub(super) fn close(&mut self) {
        self.link.close();
    }

    /// Whether the link is still opening.
    pub(super) fn connecting(&self) -> bool {
        self.link.state() == LinkState::Connecting
    }

    /// The lines of the chat log, oldest first.
    pub(super) fn lines(&self) -> Vec<Line> {
        self.chat.iter().map(|(_, l)| l.clone()).collect()
    }
}

/// The relay requires a player on every human row and every guest ready.
/// Reading an offer or downloading room files does not yet take a seat.
fn host_wait_reason(v: &RoomView) -> Option<&'static str> {
    let seats = v
        .setup
        .players()
        .filter(|(i, s)| s.kind == SlotKind::Human && !v.idle[*i])
        .count();
    if v.members.len() < seats {
        Some("Invite a player for each open seat.")
    } else if v.members.iter().any(|m| m.id != v.host && !m.ready) {
        Some("Waiting for everyone to be ready.")
    } else {
        None
    }
}

/// The room's map as the room screen lists it: the one map of the room.
fn room_maps(v: &RoomView, have: bool) -> Vec<MapEntry> {
    let label = if have {
        v.map.label.clone()
    } else {
        format!("{} (not in your install)", v.map.label)
    };
    vec![MapEntry {
        label,
        starts: v.map.starts,
    }]
}

// nocite: design #632. The network slot identifies the sender. Include
// the source and target in the comparison, and resolve refusals too.
pub(super) fn action_response(
    me: u8,
    house: HouseId,
    order: &glasnost_sim::orders::Order,
    applied: &[glasnost_net::Applied],
) -> Option<bool> {
    applied
        .iter()
        .find(|a| a.slot == me && a.house == house && a.order == *order)
        .map(|a| a.taken)
}

impl Client {
    /// Opening a link is only an invitation. Wait for the player to choose
    /// their name and confirm before exchanging any connection details.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(in crate::game) fn show_browser_invite(&mut self) {
        if self.idle_menu() && self.browser_connect.is_some() && !self.benchmark {
            self.shell.screen = Screen::Multiplayer;
            self.net_status = (
                "Invite received. Set your name and choose Join by invite.".into(),
                false,
            );
        }
    }

    /// Browser test observations. No names, chat text, codes or tickets.
    #[cfg(target_arch = "wasm32")]
    pub(in crate::game) fn room_probe(&self) -> String {
        if self.options_open {
            return "mod-options".into();
        }
        if let Some(stage) = self.sharing_stage() {
            use glasnost_ui::netmenu::share::Stage;
            return match stage {
                Stage::Host => "sharing".into(),
                Stage::Offer => "offer".into(),
                Stage::Receiving(percent) => format!("downloading {percent}"),
                Stage::Preparing => "preparing".into(),
            };
        }
        if let Some(session) = self.lockstep() {
            if self.net_desync().is_some() {
                return "desync".into();
            }
            return format!("game {}", session.agreed());
        }
        if let Some(n) = self.net.as_ref()
            && let Some(room) = n.room.as_ref()
        {
            let ready = room.members.iter().filter(|m| m.ready).count();
            return format!("lobby {} {ready} {}", room.members.len(), n.chat.len());
        }
        if self.shell.screen == Screen::Multiplayer && self.net.is_none() {
            return "multiplayer".into();
        }
        String::new()
    }

    /// The local install's index of a room map, including the selected layout source.
    fn map_index(&self, map: &MapChoice, selected: bool) -> Option<usize> {
        self.net
            .as_ref()?
            .sharing
            .index(self.install.as_ref()?, map, selected)
    }

    // On small screens an error appears above the form. Reveal it once,
    // discarding presses on the fields and buttons that just moved.
    pub(super) fn net_error(&mut self, message: String) {
        self.reset_net_controls();
        self.net_status = (message, true);
    }

    /// A click on a target of the multiplayer screen.
    pub(super) fn net_menu(&mut self, hit: NetHit) {
        if hit == NetHit::ModOptions {
            return self.open_options();
        }
        if self.sharing_stage().is_some() {
            return self.sharing_action(hit);
        }
        if self.files.host.is_some()
            && matches!(
                hit,
                NetHit::OpenSave
                    | NetHit::Join
                    | NetHit::JoinBrowser
                    | NetHit::Reconnect
                    | NetHit::Field(NetField::Code)
            )
        {
            return;
        }
        match hit {
            NetHit::OpenSave if self.net.is_none() => self.match_panel(),
            NetHit::OpenSave => {}
            NetHit::Field(f) => {
                self.netform.focus = Some(f);
                if self.touch_seen {
                    self.pending_typing_scroll = true;
                }
            }
            NetHit::Back => {
                self.net_leave();
                self.netform.focus = None;
                self.files.host = None;
                self.campaign.pending_coop_host = None;
                self.shell.screen = Screen::Menu;
                self.dispatch_pending_startup();
            }
            NetHit::ModOptions | NetHit::Share { .. } | NetHit::Accept | NetHit::Private => {}
            NetHit::Host => self.host_choice(Intent::Host),
            NetHit::HostBrowser => self.host_choice(Intent::Browser(BrowserRole::Host)),
            NetHit::JoinBrowser => self.net_open(Intent::Browser(BrowserRole::Guest)),
            NetHit::Join => match normalise_code(&self.netform.code) {
                Some(code) => self.net_open(Intent::Join(code)),
                None => {
                    self.net_error("That is not a room code (8 letters and digits).".into());
                }
            },
            NetHit::Reconnect => {
                if let Some(r) = self.settings.rejoin.clone() {
                    self.net_open(Intent::Rejoin(r));
                }
            }
        }
    }

    /// Keeps the game this client can rejoin (N5), or forgets it.
    pub(super) fn keep_rejoin(&mut self, r: Option<Rejoin>) {
        if r.is_none() || self.settings.rejoin != r {
            self.rejoin_content = None;
            self.rejoin_index = None;
        }
        let mut changed = false;
        if r.is_none() {
            self.campaign.in_memory_interruption = None;
            if self.settings.rejoin_mission.take().is_some() {
                changed = true;
            }
        }
        if self.settings.rejoin != r {
            self.settings.rejoin = r;
            changed = true;
        }
        if changed {
            self.settings_changed();
        }
    }

    /// The game this client plays began or was rejoined: it can rejoin it
    /// from now on, also after a restart.
    fn begun(&mut self) {
        let Some(n) = self.net.as_ref() else {
            return;
        };
        let (Some(b), Some(code)) = (n.begin.as_ref(), n.code()) else {
            return;
        };
        // Browser rooms last only as long as their WebRTC connections.
        // Never save their tickets or offer to reconnect via a different relay.
        let r = n.relay.as_ref().map(|relay| Rejoin {
            content: b.content,
            options_digest: options::ticket_digest(&b.setup),
            // design: net (#516): the relay connected to, not the field's text now
            relay: relay.clone(),
            code,
            slot: b.you,
            ticket: b.ticket,
        });
        self.keep_rejoin(r);
    }

    /// Connects to the relay and asks for a room (host) or about one (join).
    fn net_open(&mut self, intent: Intent) {
        self.open_room(intent, None);
    }

    fn open_room(&mut self, intent: Intent, shared: Option<Arc<Shared>>) {
        self.net_leave();
        let Some(install) = self.install.as_ref() else {
            return;
        };
        let host_rules = self
            .files
            .host
            .as_ref()
            .filter(|h| shared.as_ref().is_some_and(|s| Arc::ptr_eq(s, &h.shared)))
            .map(|h| h.rules.clone());
        let first = match &intent {
            Intent::Host | Intent::Browser(BrowserRole::Host) => {
                let Some(((_, entry), hash)) = install.maps.first().zip(install.map_hashes.first())
                else {
                    return;
                };
                let rules = host_rules.as_ref().map_or(&install.setup, |r| &r.setup);
                let mut setup = Setup::new(rules);
                if matches!(intent, Intent::Browser(_)) || shared.is_some() {
                    // A host can share the first invite immediately.
                    setup.slots[1].kind = SlotKind::Human;
                }
                let resume = shared.as_ref().and_then(|s| s.offer.resume.as_deref());
                let mission = shared.as_ref().and_then(|s| s.offer.mission.as_ref());
                let package = shared.as_ref().and_then(|s| s.package.as_deref());
                if let Some(m) = mission {
                    if let Some(p) = package
                        && let Err(why) =
                            super::campaign::verify_canonical_mission_offer(p, rules, m)
                    {
                        self.net_error(why);
                        return;
                    }
                    setup = m.setup.clone();
                } else if let Some(save) = resume {
                    setup = save.setup.clone();
                } else if let Some(p) = package {
                    setup.mod_options = self.settings.mod_options.resolve(p);
                    setup.option_layout_selected = shared
                        .as_ref()
                        .is_some_and(|s| s.offer.layout_binding.is_some());
                }
                let constraints = package
                    .filter(|_| !setup.mod_options.is_empty())
                    .map(|p| p.option_constraints().clone())
                    .unwrap_or_default();
                Some(ToRelay::Create {
                    constraints,
                    offer: shared.as_ref().map(|s| s.offer.clone()),
                    name: self.netform.name.trim().to_owned(),
                    build: self.build.clone(),
                    rules_hash: host_rules
                        .as_ref()
                        .map_or(&install.rules_hash, |r| &r.hash)
                        .clone(),
                    offered: Offered::from(rules),
                    map: mission
                        .map(|m| m.map.clone())
                        .or_else(|| resume.map(|s| s.map.clone()))
                        .or_else(|| shared.as_ref().and_then(|s| s.initial_map()))
                        .unwrap_or_else(|| MapChoice {
                            hash: hash.clone(),
                            label: entry.label.clone(),
                            starts: entry.starts,
                        }),
                    setup,
                })
            }
            // The browser host introduces its only room when the channel opens.
            Intent::Browser(BrowserRole::Guest) => None,
            Intent::Join(code) => Some(ToRelay::Peek { code: code.clone() }),
            Intent::Rejoin(r) if r.content.is_some() => Some(ToRelay::Peek {
                code: r.code.clone(),
            }),
            Intent::Rejoin(r) => Some(ToRelay::Rejoin {
                content: None,
                code: r.code.clone(),
                slot: r.slot,
                ticket: r.ticket,
                build: self.build.clone(),
                rules_hash: install.rules_hash.clone(),
                mission: None,
            }),
        };
        let mut net = if let Intent::Browser(role) = intent {
            let Some(connect) = self.browser_connect else {
                self.net_error("This browser cannot open WebRTC rooms.".into());
                return;
            };
            let link = match connect(role, &self.direct_setup().ice) {
                Ok(link) => link,
                Err(why) => {
                    self.net_error(why);
                    return;
                }
            };
            Net::new(link, None, intent)
        } else {
            let Some(connect) = self.connect else {
                self.net_error("This client cannot open a network connection.".into());
                return;
            };
            let relay = if let Intent::Rejoin(r) = &intent {
                r.relay.clone()
            } else {
                self.remember_relay();
                self.netform.relay.trim().to_owned()
            };
            let mut net = Net::new(connect(&relay), Some(relay), intent);
            net.direct = Some(self.direct_setup());
            net
        };
        net.sharing.active = shared;
        net.sharing.rules = host_rules;
        if let Some(first) = first {
            net.send(&first);
        }
        let status = if net.relay.is_some() {
            "Connecting to the relay..."
        } else {
            "Waiting for a browser connection..."
        };
        self.net = Some(Box::new(net));
        self.netform.focus = None;
        self.net_status = (status.into(), false);
    }

    /// How this client's next game makes direct links (N7): the settings'
    /// switch and servers, unless a command-line or URL option set them.
    fn direct_setup(&self) -> Direct {
        let open = if self.settings.direct {
            self.direct.clone()
        } else {
            None
        };
        let ice = if self.ice.urls.is_empty() {
            Ice::from_urls(&self.settings.ice)
        } else {
            self.ice.clone()
        };
        Direct {
            open,
            ice,
            shape: self.direct_shape,
            timeouts: self.direct_timeouts,
        }
    }

    /// Leaves the room or the game and closes the link.
    pub fn net_leave(&mut self) {
        self.close_options();
        self.share_host = None;
        if self.preparing_content() {
            self.mod_ticket = None;
            self.job = None;
        }
        if let Some(mut n) = self.net.take() {
            if (n.room.is_some() || n.begin.is_some()) && n.closed.is_none() {
                n.send(&ToRelay::Leave);
            }
            n.close();
        }
    }

    /// Moves the link's messages: the lobby's to the screens, the
    /// lockstep's to the game; the game's events become notices. Runs every
    /// frame on every screen.
    pub(super) fn net_pump(&mut self, now_ms: i64) {
        let now = now_ms.max(0) as u64;
        let Some(net) = self.net.as_mut() else {
            return;
        };
        let msgs = match net.receive(now) {
            Ok(msgs) => msgs,
            Err(version) => {
                let action = if net.relay.is_some() {
                    "Update the game and relay to matching builds."
                } else {
                    "Both players should refresh the game and try again."
                };
                return self.content_error(format!(
                    "Incompatible multiplayer version {version}. {action}"
                ));
            }
        };
        for m in msgs {
            self.net_message(m, now_ms);
        }
        let lost = self.lost_game();
        let Some(net) = self.net.as_mut() else {
            return;
        };
        let state = net.link.state();
        if state == LinkState::Cancelled {
            self.net_leave();
            self.net_status = ("Join cancelled.".into(), false);
            return;
        }
        if let LinkState::Closed(why) = state
            && net.closed.is_none()
        {
            net.closed = Some(why.clone());
            if matches!(self.shell.screen, Screen::Multiplayer | Screen::Room)
                || (self.shell.screen == Screen::Campaigns && self.campaign.guest_briefing)
            {
                self.campaign.guest_briefing = false;
                self.clear_briefing_image();
                self.net_error(format!("The connection closed: {why}"));
                self.net_leave();
                self.shell.screen = Screen::Multiplayer;
                return;
            }
            let message = if net.relay.is_some() {
                format!("The connection to the relay closed: {why}")
            } else {
                why
            };
            let end_pending =
                matches!(self.shell.screen, Screen::End(_)) && self.campaign_terminal_pending();
            if lost {
                return self.net_lost(&message);
            }
            // design: #631 R8 P2.1: browser-hosted co-op pending on Screen::End
            // has no reconnect path; immediately transition to Unconfirmed.
            if end_pending {
                self.net = None;
                self.fail_pending_campaign_end(format!(
                    "Connection closed before confirmation: {message}"
                ));
                return;
            }
            if let Some(net) = self.net.as_mut() {
                net.line(now_ms, "", &message, true);
            }
        }
        if let Some(net) = self.net.as_mut() {
            net.pump_direct(now);
            if let Err(why) = net.pump_content(now) {
                return self.content_error(why);
            }
        }
        self.net_events(now_ms);
        self.net_serve(now_ms);
        if let Some(net) = self.net.as_mut() {
            if let Some(ls) = net.lockstep.as_mut() {
                let no_markers = ls.take_mission_no_markers();
                for reply in no_markers {
                    net.send(&ToRelay::MissionNoMarker {
                        instance: reply.instance,
                        slot: reply.slot,
                        serve: reply.serve,
                        kind: reply.kind,
                        frame: reply.frame,
                    });
                }
            }
            net.send_parts(now);
            net.flush(now);
        }
    }

    /// Sends the game to the rejoining peers the relay asked this peer to
    /// serve (N5), once its session runs: the session's catch-up and the
    /// game's save after the same ticks, in parts that go one at a time.
    fn net_serve(&mut self, now_ms: i64) {
        let (Some(net), Some(s)) = (self.net.as_mut(), self.session.as_ref()) else {
            return;
        };
        let Some(ls) = net.lockstep.as_ref() else {
            return;
        };
        let asked = ls.serving();
        net.to_serve.retain(|slot| asked.contains(slot));
        let Some(slot) = net.to_serve.first().copied() else {
            return;
        };
        let Some(mut t) = Transfer::of(ls, &s.play.game) else {
            return;
        };
        t.clock_units = s.play.clock_units;
        net.to_serve.remove(&slot);
        let who = net.slot_name(slot);
        let bytes = t.to_bytes();
        if bytes.len() > rejoin::MAX_TRANSFER {
            log::warn!(
                "rejoin: cannot send {who} the game ({} bytes exceeds {} limit)",
                bytes.len(),
                rejoin::MAX_TRANSFER
            );
            net.line(
                now_ms,
                "",
                &format!("Cannot send {who} the game: snapshot exceeds the transfer size limit."),
                true,
            );
            return;
        }
        log::info!("rejoin: sending {who} the game ({} bytes)", bytes.len());
        net.sent_bytes += bytes.len() as u64;
        let ps = rejoin::parts(&bytes);
        let n = ps.len() as u32;
        let serve = net.serve_ids.get(&slot).copied().unwrap_or(0);
        for (i, b) in ps.into_iter().enumerate() {
            let m = ToRelay::Snapshot(Part {
                serve,
                part: i as u32,
                parts: n,
                bytes: b,
            });
            net.serving.push_back((slot, lobby_wire::encode(&m)));
        }
        net.line(
            now_ms,
            "",
            &format!("{who} is reconnecting; sending them the game."),
            true,
        );
    }

    /// Whether the link of a network game that still runs (or is being
    /// rejoined, or is pending relay co-op campaign confirmation on `Screen::End`)
    /// went: the person can rejoin it (N5 / `#631` R8 P2.1).
    pub(super) fn lost_game(&self) -> bool {
        let in_game = match self.shell.screen {
            Screen::Game => true,
            Screen::Settings => self.settings_from_game,
            Screen::End(_) => {
                return self.campaign_terminal_pending()
                    && self.net.as_ref().is_some_and(|n| {
                        n.begin.is_some() && n.relay.is_some() && self.settings.rejoin.is_some()
                    });
            }
            _ => false,
        };
        in_game
            && self.net.as_ref().is_some_and(|n| {
                n.begin.is_some() && (n.relay.is_none() || self.settings.rejoin.is_some())
            })
            && self.session.as_ref().is_none_or(|s| s.play.end().is_none())
    }

    /// The network game is lost to this client for now (its link went, or
    /// a rejoin failed): back to the multiplayer screen, which offers
    /// **Reconnect** within the grace period (N5).
    pub(super) fn net_lost(&mut self, why: &str) {
        self.freeze_mission_interruption();
        self.net_lost_inner(why);
    }

    /// Reject a stale nonterminal donor transfer and close the catch-up
    /// connection without altering or overwriting retained interruption evidence.
    fn net_lost_preserve_interruption(&mut self, why: &str) {
        self.net_lost_inner(why);
    }

    fn net_lost_inner(&mut self, why: &str) {
        // A failed rejoin has used some of the grace period already.
        let grace_s = self.net.as_ref().and_then(|n| {
            if matches!(n.intent, Intent::Rejoin(_)) {
                return None;
            }
            let b = n.begin.as_ref()?;
            let speed = self.session.as_ref().map(|s| s.speed)?;
            Some(
                u64::from(b.params.sane().grace_ticks) * net_period_ms(speed).max(1) as u64 / 1_000,
            )
        });
        let text = match grace_s {
            _ if self.net.as_ref().is_some_and(|n| n.relay.is_none()) => why.to_owned(),
            Some(s) => format!(
                "{why}. Reconnect within about {s} seconds to play on, or your house surrenders."
            ),
            None => format!("{why}. Reconnect to play on."),
        };
        log::warn!("{text}");
        if self.settings.rejoin.is_some() {
            self.rejoin_content = self.net.as_ref().and_then(|n| n.sharing.active.clone());
            // A retry can itself disconnect while a fresh map loads.
            // Replace the retained points only after actual lockstep play.
            if self
                .net
                .as_ref()
                .is_some_and(|n| n.lockstep.is_some() && n.desynced.is_none())
                && let Some(s) = &mut self.session
                && s.network
            {
                self.rejoin_index = crate::game::capture::Interrupted::take(
                    &mut s.play.capture.index,
                    &s.play.game,
                )
                .map(Box::new);
            }
        }
        self.net_leave();
        self.close_session();
        self.campaign.active = None;
        self.settings_from_game = false;
        self.rebinding = None;
        self.net_error(text);
        self.shell.screen = Screen::Multiplayer;
    }

    /// The lockstep session's events as notices.
    fn net_events(&mut self, now_ms: i64) {
        let Some(net) = self.net.as_mut() else {
            return;
        };
        let Some(events) = net.lockstep.as_mut().map(Lockstep::take_events) else {
            return;
        };
        let session = self.session.as_ref();
        let period = session.map_or(1, |s| net_period_ms(s.speed).max(1) as u64);
        let mut mission_veto: Option<String> = None;
        for e in events {
            let Some(ls) = net.lockstep.as_ref() else {
                return;
            };
            let me = ls.me();
            match e {
                NetEvent::Refused { slot, field } => {
                    let who = net.slot_name(slot);
                    let text =
                        format!("The game cannot start: {who}'s {field} differs from yours.");
                    net.refused = Some(text.clone());
                    net.line(now_ms, "", &text, true);
                }
                // The report is made a few ticks later (`net_report`).
                NetEvent::Desync { tick, mine, theirs } => {
                    if let Some(ev) = net.evidence.as_mut() {
                        ev.desync(tick, theirs.slot, mine.hash, theirs.hash);
                    }
                    mission_veto.get_or_insert_with(|| format!("Desync detected at tick {tick}."));
                    if net.desynced.is_none() {
                        net.desynced = Some(tick);
                        net.line(
                            now_ms,
                            "",
                            &format!("The games went apart at tick {tick} (a desync)."),
                            true,
                        );
                    }
                }
                NetEvent::Report { slot, tick, digest } => {
                    let who = net.slot_name(slot);
                    let hex = glasnost_net::sim::hex(&digest);
                    mission_veto
                        .get_or_insert_with(|| format!("{who} reported a desync at tick {tick}."));
                    net.line(
                        now_ms,
                        "",
                        &format!(
                            "{who} saved a desync report of tick {tick} (digest {}).",
                            &hex[..DIGEST_SHOWN]
                        ),
                        true,
                    );
                }
                // The game goes on without the slot; its house surrenders
                // once the grace period is over, unless it rejoins (N5).
                NetEvent::Dropped { slot, .. } => {
                    let who = net.slot_name(slot);
                    let left = ls.surrender_at(slot).map(|at| at.saturating_sub(ls.ran()));
                    let text = match left {
                        _ if net.relay.is_none() => format!("{who} left the game."),
                        Some(left) => {
                            let ms = u64::from(left) * period;
                            format!(
                                "{who} left the game; they have {} seconds to reconnect.",
                                ms.div_ceil(1_000)
                            )
                        }
                        None => format!("{who} left the game."),
                    };
                    net.line(now_ms, "", &text, true);
                }
                // The game goes once this peer's session runs
                // (`net_serve`); a new ask drops what an earlier one left.
                NetEvent::Serve { slot } => {
                    net.serving.retain(|(s, _)| *s != slot);
                    net.to_serve.insert(slot);
                }
                NetEvent::Resumed { slot, .. } if slot == me => {
                    net.line(now_ms, "", "You are back in the game.", true);
                }
                NetEvent::Resumed { slot, .. } => {
                    let who = net.slot_name(slot);
                    net.line(now_ms, "", &format!("{who} reconnected."), true);
                }
                NetEvent::Surrendered { slot, .. } => {
                    let who = net.slot_name(slot);
                    net.line(
                        now_ms,
                        "",
                        &format!("{who} did not come back in time: their house surrendered."),
                        true,
                    );
                }
                NetEvent::BadMessage { reason } => {
                    log::warn!("a lockstep message was refused: {reason}");
                }
                // A peer sent two different copies of a frame, one the
                // short way: the first ran; the hashes tell whether the
                // others ran the same (N7).
                NetEvent::Conflicting { slot, frame } => {
                    log::warn!("two copies of slot {slot}'s frame {frame} differ");
                    mission_veto.get_or_insert_with(|| {
                        format!("Conflicting frame {frame} received for slot {slot}.")
                    });
                    if net.conflicted.insert(slot) {
                        let who = net.slot_name(slot);
                        net.line(
                            now_ms,
                            "",
                            &format!("{who}'s orders came twice and differed (frame {frame})."),
                            true,
                        );
                    }
                }
                NetEvent::Started
                | NetEvent::Closing { .. }
                | NetEvent::DelayChanged { .. }
                | NetEvent::Silent { .. }
                | NetEvent::Heard { .. } => {}
            }
        }
        if let Some(why) = mission_veto {
            self.latch_mission_disputed(why);
        }
        self.net_report(now_ms);
    }

    /// Makes the desync report once the evidence has the ticks past the
    /// mismatch, stores it, tells the other peers its digest and says where
    /// it went. Making it replays the ticks since the base snapshot for
    /// their hashes (a moment's work, once).
    fn net_report(&mut self, now_ms: i64) {
        let save = self.save_report;
        let (Some(net), Some(s)) = (self.net.as_mut(), self.session.as_ref()) else {
            return;
        };
        // The rejoined game's code too (#519).
        let code = net.code().unwrap_or_else(|| "game".into());
        let (Some(ls), Some(ev)) = (net.lockstep.as_mut(), net.evidence.as_mut()) else {
            return;
        };
        let Some(b) = ev.take(ls.ran(), &s.play.game) else {
            return;
        };
        let tick = b.mismatch.map_or(0, |m| m.tick);
        let bytes = b.to_bytes();
        let digest = Bundle::digest(&bytes);
        let hex = glasnost_net::sim::hex(&digest);
        let name = b.file_name(&format!("desync-{code}-"));
        let text = match save.map(|f| f(&name, &bytes)) {
            Some(Ok(place)) => {
                ls.set_report(tick, digest);
                log::info!("desync report of tick {tick} saved to {place} (digest {hex})");
                format!(
                    "Desync at tick {tick}; report saved to {place} (digest {}).",
                    &hex[..DIGEST_SHOWN]
                )
            }
            Some(Err(why)) => {
                log::warn!("the desync report of tick {tick} was not saved: {why}");
                format!("Desync at tick {tick}; the report was not saved: {why}.")
            }
            None => format!("Desync at tick {tick}; this client cannot save a report."),
        };
        net.line(now_ms, "", &text, true);
    }

    fn net_message(&mut self, m: FromRelay, now_ms: i64) {
        let lost = self.lost_game();
        let Some(net) = self.net.as_mut() else {
            return;
        };
        match m {
            FromRelay::Room(v) => {
                if net.begin.is_some() {
                    return;
                }
                let saved = net
                    .sharing
                    .active
                    .as_ref()
                    .and_then(|s| s.offer.resume.as_deref());
                let is_mission = net.sharing.is_mission();
                if is_mission
                    && self
                        .install
                        .as_ref()
                        .is_none_or(|i| net.sharing.verify_mission_against_rules(i).is_err())
                {
                    return self.content_error(
                        "The room mission differs from the campaign archive.".into(),
                    );
                }
                if !net.sharing.accepts_options(&v.map, &v.setup)
                    || (is_mission && v.idle.iter().any(|&idle| idle))
                    || net.room.as_ref().is_some_and(|old| {
                        old.seat_revision > v.seat_revision
                            || old.seat_revision == v.seat_revision
                                && (old.setup.mod_options != v.setup.mod_options
                                    || old.setup.option_layout_selected
                                        != v.setup.option_layout_selected)
                    })
                    || v.idle.iter().enumerate().any(|(i, &idle)| {
                        idle && (saved.is_none()
                            || v.setup.slots[i].kind != SlotKind::Human
                            || v.members.iter().any(|m| usize::from(m.row) == i))
                    })
                    || !net.sharing.matches(&net.intent, v.content, Some(&v.code))
                    || (v.content.is_some()
                        && (v.build != self.build
                            || self.install.as_ref().is_none_or(|i| {
                                net.sharing.hash(i) != v.rules_hash
                                    || Offered::from(net.sharing.rules(i).as_ref()) != v.offered
                            })))
                {
                    return self
                        .content_error("The room content differs from the accepted offer.".into());
                }
                let first_room = net.room.is_none();
                let open_guest_briefing = first_room && is_mission && v.you != v.host;
                if first_room {
                    self.net_status = (String::new(), false);
                    if self.shell.screen == Screen::Multiplayer && !open_guest_briefing {
                        self.shell.screen = Screen::Room;
                    }
                }
                let changed = net.room.as_ref().map_or(saved.is_some(), |old| {
                    old.seat_revision != v.seat_revision || old.host != v.host || old.you != v.you
                });
                net.note = None;
                let confirmed = net.confirm_options(&v);
                net.room = Some(v);
                if changed {
                    // A held Ready/Start or stepper press cannot acknowledge an unseen revision.
                    net.moving_seat = None;
                    net.confirm_layout = None;
                    self.chat_field = None;
                    self.setup_targets = Default::default();
                    // A matching local edit keeps only its keyboard cursor.
                    // Targets stay empty until the new values are drawn.
                    if confirmed.is_none() || !self.options_open || !self.setup_focus.shown {
                        self.setup_focus = Default::default();
                    }
                    self.cancel_game_gesture();
                }
                if open_guest_briefing {
                    self.open_room_mission_briefing(true);
                }
                if let Some(entry) = confirmed {
                    self.remember_options(entry);
                }
            }
            FromRelay::Info(info) => {
                if let Err(why) = self.room_info(info, now_ms.max(0) as u64) {
                    self.content_error(why);
                }
            }
            FromRelay::Requested { to, id, offset } => {
                if net.begin.is_some() || net.room.as_ref().is_some_and(|r| r.you == r.host) {
                    net.sharing.requested(to, id, offset);
                }
            }
            FromRelay::CancelSupply { to } => net.sharing.cancel_supply(to),
            FromRelay::Content(chunk) => {
                if let Err(why) = self.content_part(chunk, now_ms.max(0) as u64) {
                    self.content_error(why);
                }
            }
            FromRelay::Refused(r) => {
                let text = r.to_string();
                // Only this refusal can reject a valid current-revision
                // option edit. Role, revision and lifetime changes clear
                // pending state separately. Chat and other requests may
                // still have replies in flight.
                if r == Refusal::Bad(lobby_wire::Value::ModOption)
                    && net.pending_options.take().is_some()
                    && self.options_open
                {
                    self.option_note = Some(OptionNote::Refused);
                }
                net.confirm_layout = None;
                if net.room.is_none() && net.begin.is_none() {
                    // A rejoin that can never work forgets its game; one
                    // that may work in a moment keeps it.
                    let gone = matches!(
                        r,
                        Refusal::Ticket
                            | Refusal::Surrendered
                            | Refusal::NoGame
                            | Refusal::NoRoom
                            | Refusal::Mismatch(_)
                    );
                    let why = if net.relay.is_some() {
                        format!("The relay refused: {text}.")
                    } else {
                        format!("Could not join: {text}.")
                    };
                    if matches!(net.intent, Intent::Rejoin(_)) && gone {
                        self.keep_rejoin(None);
                    }
                    self.net_error(why);
                    self.net_leave();
                } else if self.shell.screen == Screen::Room {
                    net.note = Some((format!("Refused: {text}"), true));
                } else if r == Refusal::ChatTooFast || self.shell.screen == Screen::Game {
                    net.line(now_ms, "", &format!("Refused: {text}."), true);
                }
            }
            FromRelay::Begin(_) if matches!(net.intent, Intent::Rejoin(_)) => {
                self.content_error("Expected a reconnect to your original game.".into());
            }
            FromRelay::Rejoined(_) if !matches!(net.intent, Intent::Rejoin(_)) => {
                self.content_error("Unexpected game reconnect.".into());
            }
            FromRelay::Begin(b) | FromRelay::Rejoined(b) => {
                if net.begin.is_some() {
                    return;
                }
                let saved = net
                    .sharing
                    .active
                    .as_ref()
                    .and_then(|s| s.offer.resume.as_deref());
                let is_mission = net.sharing.is_mission();
                if is_mission != b.mission.is_some()
                    || (is_mission
                        && self
                            .install
                            .as_ref()
                            .is_none_or(|i| net.sharing.verify_mission_against_rules(i).is_err()))
                    || !net.sharing.accepts_options(&b.map, &b.setup)
                    || matches!(&net.intent,Intent::Rejoin(r) if r.options_digest!=options::ticket_digest(&b.setup))
                    || saved.is_some_and(|s| {
                        s.map != b.map
                            || s.setup != b.setup
                            || s.seed != b.seed
                            || s.names.len() != b.names.len()
                            || s.setup.house_order().iter().copied().ne(b
                                .rows
                                .iter()
                                .copied()
                                .map(usize::from))
                    })
                    || (is_mission || saved.is_none())
                        && b.slots.iter().any(|s| s.kind == StartKind::Idle)
                    || !net.sharing.matches(&net.intent, b.content, None)
                    || matches!(&net.intent, Intent::Rejoin(r) if r.content.is_some() && (r.slot != b.you || r.ticket != b.ticket))
                    || (b.content.is_some()
                        && (b.build != self.build
                            || self
                                .install
                                .as_ref()
                                .is_none_or(|i| net.sharing.hash(i) != b.rules_hash)))
                {
                    return self
                        .content_error("The game differs from the accepted mod or rules.".into());
                }
                let is_rejoin = matches!(net.intent, Intent::Rejoin(_));
                let rejoin_code = net.code();
                if is_rejoin {
                    net.rejoin = Some(Assembler::default());
                } else if b.content.is_some() {
                    let Some(room) = &net.room else {
                        return self.content_error("Missing the shared room's setup.".into());
                    };
                    if let Err(field) = b.check_room(room) {
                        return self
                            .content_error(format!("The game's {field} differs from the room."));
                    }
                }
                if is_rejoin
                    && b.mission.is_some()
                    && let Some(code) = rejoin_code.as_deref()
                {
                    let b_clone = b.clone();
                    net.begin = Some(b);
                    net.typing = false;
                    self.note_mission_rejoined(&b_clone, code);
                } else {
                    net.begin = Some(b);
                    net.typing = false;
                }
                self.campaign.guest_briefing = false;
                self.clear_briefing_image();
                self.stop_campaign_cue();
                self.close_options();
                self.net_begin();
            }
            FromRelay::Snapshot(part) => self.net_part(&part),
            FromRelay::Closing(why) => {
                let message = if net.relay.is_some() {
                    format!("The relay closed the connection: {why}")
                } else {
                    format!("The browser host closed the connection: {why}")
                };
                net.closed = Some(why);
                if matches!(self.shell.screen, Screen::Multiplayer | Screen::Room)
                    || (self.shell.screen == Screen::Campaigns && self.campaign.guest_briefing)
                {
                    self.campaign.guest_briefing = false;
                    self.clear_briefing_image();
                    self.net_error(message);
                    self.net_leave();
                    self.shell.screen = Screen::Multiplayer;
                } else if lost {
                    self.net_lost(&message);
                } else {
                    let end_pending = matches!(self.shell.screen, Screen::End(_))
                        && self.campaign_terminal_pending();
                    if end_pending {
                        self.fail_pending_campaign_end(format!(
                            "Connection closed before confirmation: {message}"
                        ));
                    } else if let Some(net) = self.net.as_mut() {
                        net.line(now_ms, "", &message, true);
                    }
                }
            }
            FromRelay::Chat(c) => net.line(now_ms, &c.name, &c.text, false),
            // Direct links' signalling and the relay's ping (N7).
            FromRelay::Signal {
                from,
                attempt,
                signal,
            } => {
                let now = now_ms.max(0) as u64;
                if let (Some(m), Some(ls)) = (net.mesh.as_mut(), net.lockstep.as_ref()) {
                    m.signal_in(now, ls, from, attempt, signal);
                }
            }
            FromRelay::Pong { stamp } => net.pong(now_ms.max(0) as u64, stamp),
            // The ask that follows it is answered with this number (#490).
            FromRelay::Serving { slot, serve } => {
                net.serve_ids.insert(slot, serve);
            }
            FromRelay::MissionDecision(dec) => {
                self.handle_mission_decision(dec, now_ms);
            }
            FromRelay::MissionReadmitAsk {
                instance,
                slot,
                serve,
                surrender_at,
            } => {
                if net
                    .begin
                    .as_ref()
                    .and_then(|b| b.mission)
                    .is_some_and(|mb| mb.instance == instance)
                    && let Some(ls) = net.lockstep.as_mut()
                {
                    ls.set_mission_readmit_ask(instance, slot, serve, surrender_at);
                    let replies = ls.take_mission_no_markers();
                    for reply in replies {
                        net.send(&ToRelay::MissionNoMarker {
                            instance: reply.instance,
                            slot: reply.slot,
                            serve: reply.serve,
                            kind: reply.kind,
                            frame: reply.frame,
                        });
                    }
                }
            }
        }
    }

    /// The room began: load the map and start the game of the room's setup
    /// with the room's seed, played from this member's slot.
    fn net_begin(&mut self) {
        let Some(b) = self.net.as_ref().and_then(|n| n.begin.clone()) else {
            return;
        };
        let fail = |c: &mut Client, why: String| {
            c.net_error(why);
            c.net_leave();
            c.shell.screen = Screen::Multiplayer;
        };
        let Some(index) = self.map_index(&b.map, b.setup.option_layout_selected) else {
            return fail(self, "The room's map is not in your install.".into());
        };
        let (Some(install), Some(net)) = (self.install.as_ref(), self.net.as_ref()) else {
            return fail(self, "The install is busy.".into());
        };
        let sharing = &net.sharing;
        let rules = sharing.rules(install);
        let Some(map) = sharing
            .choice(install, index)
            .filter(|m| m.starts == b.map.starts)
        else {
            return fail(self, "The map's starting positions differ.".into());
        };
        let Some(file) = sharing.source(install, index) else {
            return fail(self, "The room's map is not available.".into());
        };
        let is_mission = b.mission.is_some();
        let lobby = match if is_mission {
            mission_room_lobby(&b.local_setup(0), rules.as_ref(), &map)
        } else {
            room_lobby(&b.local_setup(0), rules.as_ref(), &map)
        } {
            Ok(lobby) => lobby,
            Err(why) => return fail(self, why),
        };
        let Some(slot) = b
            .slots
            .get(usize::from(b.you))
            .filter(|s| s.kind == StartKind::Human)
        else {
            return fail(self, "The room gave this client no human slot.".into());
        };
        let rule_files = self.match_rules();
        let decline_ambiguous_biome = !b.setup.option_layout_selected
            && sharing.has_installed_and_packaged_collision(install, &b.map.hash, &b.map.label);
        let selected_label = crate::game::recording::map_label(b.map.label.clone());
        let selected_origin = sharing.map_origin(install, index);
        let selected_biome = sharing.generated_biome(install, index);
        // A layout-only offer keeps the guest's base, except when resuming a
        // save. The presentation builder adds committed local cosmetics once.
        let shared_owned = self
            .match_package()
            .and_then(|m| m.compose_shared().ok().flatten());
        let presentation = self.build_presentation_content(
            shared_owned.as_deref(),
            selected_biome,
            Some(selected_label.clone()),
            decline_ambiguous_biome,
        );
        if is_mission {
            let Some(mission_offer) = sharing.mission_offer().cloned() else {
                return fail(self, "Missing mission metadata for room.".into());
            };
            let Some(pkg) = sharing.active.as_ref().and_then(|a| a.package.clone()) else {
                return fail(self, "Missing shared campaign package for room.".into());
            };
            let is_guest = net.room.as_ref().is_some_and(|r| r.you != r.host);
            let locale = pkg
                .campaign_by_owner(&mission_offer.key.owner_id)
                .and_then(|ac| {
                    crate::settings::ProgressKey::new(
                        ac.campaign.owner_id(),
                        ac.campaign.owner_version(),
                        ac.campaign.owner_zip_sha256(),
                    )
                })
                .and_then(|k| self.settings.campaign_progress.locale(&k))
                .map(str::to_owned);
            let plan = match super::campaign::build_mission_start_plan(
                pkg,
                &mission_offer.key.owner_id,
                &mission_offer.key.mission_id,
                b.setup.mod_options.clone(),
                locale.as_deref(),
                true,
                is_guest,
            ) {
                Ok(p) => p,
                Err(why) => return fail(self, why),
            };
            let Some(vfs) = self.vfs.clone() else {
                return fail(self, "The install is busy.".into());
            };
            let net_lifetime = Arc::downgrade(&net.lifetime);
            let (ticket, _local_life) = self.campaign.alloc_ticket();
            self.room_start = Some(net_lifetime.clone());
            self.campaign.pending_mission_ticket = Some(ticket);
            self.campaign.pending_mission_net = true;
            let offered = rules.countries.clone();
            let speech = install
                .speech
                .as_ref()
                .map(glasnost_audio::speech::SpeechCatalog::from_ini)
                .unwrap_or_default();
            let cursor = install.cursor_palette.clone();
            let palettes = self.palettes.clone();
            let colour_blind = self.settings.colour_blind;
            let xbrz_upscale = self.loads_xbrz();
            let loading_audio = presentation.audio.clone();
            let job = super::records::MissionStartJob {
                ticket,
                net_start: true,
                plan,
                rule_files,
                presentation,
                file,
                lobby,
                offered,
                seed: b.seed,
                speech,
                local: Some(HouseId(slot.house)),
                cursor,
                palettes,
                colour_blind,
                xbrz_upscale,
            };
            self.loading_audio = loading_audio;
            self.begun();
            self.close_session();
            self.status = "Loading mission...".into();
            self.begin_job(Job::Match(
                Some(vfs),
                Box::new(super::records::MatchJob::start_mission(net_lifetime, job)),
            ));
            self.net_loading = true;
            self.shell.screen = Screen::Game;
            self.loading_music();
            return;
        }
        let vfs = if sharing.active.is_some() {
            // A room load must never take the player's mounted install with it.
            self.room_start = Some(Arc::downgrade(&net.lifetime));
            self.vfs.clone()
        } else {
            self.vfs.take()
        };
        let Some(vfs) = vfs else {
            return fail(self, "The install is busy.".into());
        };
        let loading_audio = presentation.audio.clone();
        self.campaign.pending_ordinary_programs = sharing
            .package()
            .map(crate::game::mod_package::ModSet::launch_programs_ordinary);
        let job = Job::Start {
            vfs,
            rule_files,
            package_art: presentation.art.clone(),
            presentation,
            file,
            lobby,
            offered: rules.countries.clone(),
            seed: b.seed,
            speech: install
                .speech
                .as_ref()
                .map(glasnost_audio::speech::SpeechCatalog::from_ini)
                .unwrap_or_default(),
            local: Some(HouseId(slot.house)),
            cursor: install.cursor_palette.clone(),
            palettes: self.palettes.clone(),
            colour_blind: self.settings.colour_blind,
            xbrz_upscale: self.loads_xbrz(),
            watch: false,
        };
        self.loading_audio = loading_audio;
        self.pending_map_origin = Some((selected_label, selected_origin));
        self.begun();
        self.close_session();
        self.status = "Loading the map...".into();
        self.busy = true;
        self.job = Some(job);
        self.net_loading = true;
        self.shell.screen = Screen::Game;
        self.loading_music();
    }

    /// A part of the game sent for a rejoin (N5): once all of it came, the
    /// session starts from it (now, or when the map has loaded).
    fn net_part(&mut self, part: &Part) {
        let Some(net) = self.net.as_mut() else {
            return;
        };
        let Some(asm) = net.rejoin.as_mut() else {
            log::warn!("a part of a game this client did not ask for");
            return;
        };
        match asm.add(part.part, part.parts, &part.bytes) {
            Ok(None) => {}
            Ok(Some(bytes)) => {
                log::info!("rejoin: the game came ({} bytes)", bytes.len());
                net.rejoin = None;
                net.received_bytes = Some(bytes.len());
                net.transfer = Some(bytes);
                self.net_resume();
            }
            Err(e) => self.net_lost(&format!("The game sent for the rejoin is not usable: {e}")),
        }
    }

    /// The network game's map has loaded: the lockstep session starts from
    /// this client's own values (its build, the game's rules hash and the
    /// map's content hash), which the handshake checks against the others'.
    pub(super) fn net_started(&mut self) {
        let now = self.clock.max(0) as u64;
        let (Some(net), Some(s)) = (self.net.as_mut(), self.session.as_mut()) else {
            return;
        };
        let Some(b) = net.begin.as_ref() else {
            return;
        };
        if matches!(net.intent, Intent::Rejoin(_)) {
            s.network = true;
            s.orders_live = false;
            return self.net_resume();
        }
        let info = net.game_start(&self.build, s, b);
        let cfg = Config::new(net_period_ms(s.speed) as u32);
        let evidence = Evidence::new(&self.build, &info, b.you, &s.play.game);
        let mission_begin = b.mission;
        let content_id = b.content;
        let room_code = net.code().unwrap_or_default();
        let seed = b.seed;
        let you = b.you;
        let lockstep_res = match (mission_begin, content_id) {
            (Some(mb), Some(cid)) => {
                let match_digest = info.mission_match_digest(mb.instance, cid, seed);
                let sdigest = super::campaign::start_info_digest(&info);
                let ls = Lockstep::new_mission(cfg, info, you, now, match_digest);
                if let Some(active) = self.campaign.active.as_mut() {
                    active.instance = Some(mb.instance);
                    active.match_digest = Some(match_digest);
                    active.start_info_digest = Some(sdigest);
                    active.slot = Some(you);
                    active.interruption_gen = mb.interruption_gen;
                    let init_inter = crate::settings::MissionInterruption {
                        room_code: room_code.clone(),
                        instance: mb.instance,
                        start_info_digest: sdigest,
                        slot: you,
                        interruption_gen: mb.interruption_gen,
                        h: 0,
                        checkpoint_count: 0,
                        checkpoint_chain: rejoin::mission_chain_seed(match_digest),
                        surrender_mask: s.play.game.mission_surrender_mask().unwrap_or(0),
                        surrender_digest: s.play.game.mission_surrender_digest().unwrap_or([0; 32]),
                        state_hash_at_h: glasnost_net::sim::hash_from_hex(
                            &s.play.game.state_hash(),
                        ),
                        final_report: None,
                        veto: mb.prior_abort,
                    };
                    active.interruption = Some(init_inter.clone());
                    self.campaign.in_memory_interruption = Some(init_inter);
                }
                ls
            }
            _ => Lockstep::new(cfg, info, you, now),
        };
        match lockstep_res {
            Ok(mut ls) => {
                if net.early_lost {
                    log::warn!("lockstep messages were lost while the map loaded");
                }
                net.early_bytes = 0;
                for bytes in net.early.drain(..) {
                    ls.receive(now, &bytes);
                }
                s.orders_live = ls.phase() == Phase::Running && !ls.catching_up();
                net.lockstep = Some(ls);
                net.evidence = Some(
                    evidence
                        .with_perturb(self.perturb)
                        .with_layers(s.play.capture.layers.describe()),
                );
                net.desynced = None;
                s.network = true;
                s.play.outbox = Some(Vec::new());
                if mission_begin.is_some_and(|mb| mb.prior_abort) {
                    self.latch_mission_disputed(
                        "Prior abort latched by the room; result cannot be confirmed.",
                    );
                }
            }
            Err(f) => {
                let text = format!("The game cannot start: its {f} is not the room's.");
                net.refused = Some(text.clone());
                net.line(self.clock, "", &text, true);
            }
        }
    }

    /// A rejoin's game came and its map has loaded (N5): the game sent goes
    /// in place of the fresh one and the session starts from the sender's,
    /// with every lockstep message kept since the relay asked for the game.
    /// It then catches up ([`Client::net_tick`]).
    fn net_resume(&mut self) {
        let now = self.clock.max(0) as u64;
        let (Some(net), Some(s)) = (self.net.as_mut(), self.session.as_mut()) else {
            return;
        };
        if net.lockstep.is_some() || self.net_loading {
            return;
        }
        let (Some(b), Some(bytes)) = (net.begin.as_ref(), net.transfer.take()) else {
            return;
        };
        if net.early_lost {
            return self.net_lost("Too much of the game went on while it was being sent");
        }
        let info = net.game_start(&self.build, s, b);
        let me = b.you;
        let base = net
            .sharing
            .active
            .as_ref()
            .and_then(|s| s.offer.resume.as_ref())
            .map_or(0, |s| s.tick);
        let base_orders_len = net
            .sharing
            .active
            .as_ref()
            .and_then(|a| a.saved.as_ref())
            .map_or(0, |saved| saved.file.core.journal.orders.len());
        let room_code = net.code().unwrap_or_default();
        let mission_begin = b.mission;
        let content_id = b.content;
        let seed = b.seed;
        let hash_every = info.params.sane().hash_every;

        if let (Some(mb), Some(cid)) = (mission_begin, content_id) {
            let match_digest = info.mission_match_digest(mb.instance, cid, seed);
            let loaded = Transfer::from_bytes(&bytes).and_then(|t| {
                let g = t.load_mission_at(&s.play.game, base, hash_every, match_digest)?;
                Ok((t, g))
            });
            let (t, game) = match loaded {
                Ok(x) => x,
                Err(e) => {
                    return self.net_lost_preserve_interruption(&format!(
                        "The game sent for the rejoin: {e}"
                    ));
                }
            };
            let reconcile = self.reconcile_mission_transfer(
                &t,
                &game,
                &info,
                base,
                base_orders_len,
                mb,
                &room_code,
                me,
            );
            let veto = match reconcile {
                super::campaign::MissionReconcile::Stale(why) => {
                    return self.net_lost_preserve_interruption(&why);
                }
                super::campaign::MissionReconcile::Adopt { veto } => veto,
            };
            let history = t
                .mission_history
                .as_ref()
                .expect("load_mission_at verified mission_history");
            let cfg = Config::new(net_period_ms(game.world.game_speed) as u32);
            let mut ls = match Lockstep::rejoin_with_mission_history(
                cfg,
                info.clone(),
                me,
                &t.catchup,
                history,
                match_digest,
                t.hash,
                now,
            ) {
                Ok(ls) => ls,
                Err(e) => {
                    return self
                        .net_lost(&format!("The game sent for the rejoin does not fit: {e}"));
                }
            };
            let terminal_transfer = game.outcome().is_some();
            if terminal_transfer {
                ls.mark_mission_terminal();
            }
            let (Some(net), Some(s)) = (self.net.as_mut(), self.session.as_mut()) else {
                return;
            };
            net.early_bytes = 0;
            for bytes in net.early.drain(..) {
                ls.receive(now, &bytes);
            }
            let ran = ls.ran();
            log::info!(
                "rejoin: mission game of tick {ran} loaded ({} bytes); catching up",
                bytes.len()
            );
            s.replace_game(game);
            if crate::game::recording::View::valid_clock(t.clock_units) {
                s.play.clock_units = s.play.clock_units.max(t.clock_units);
            }
            if let Some(history) = self.rejoin_index.take() {
                history.restore(&mut s.play.capture.index, &s.play.game);
            }
            net.evidence = Some(
                Evidence::resume(&self.build, &info, me, &s.play.game, ran)
                    .with_perturb(self.perturb)
                    .with_layers(s.play.capture.layers.describe()),
            );
            let (count, chain) = ls.mission_chain().unwrap_or((0, [0; 32]));
            let (surrender_mask, surrender_digest, outcome_summary) = (
                s.play.game.mission_surrender_mask().unwrap_or(0),
                s.play.game.mission_surrender_digest().unwrap_or([0; 32]),
                s.play.game.mission_outcome_summary(),
            );
            net.lockstep = Some(ls);
            net.desynced = None;
            net.caught_up_sent = terminal_transfer;
            s.network = true;
            s.play.outbox = Some(Vec::new());
            // Adopt verified snapshot evidence before any subsequent disconnect can intervene.
            self.adopt_mission_snapshot_evidence(
                terminal_transfer,
                surrender_mask,
                surrender_digest,
                t.hash,
                outcome_summary,
                ran,
                count,
                chain,
                base,
                mb,
                &info,
                match_digest,
                &room_code,
                me,
                veto,
            );
            return;
        }

        let loaded = Transfer::from_bytes(&bytes).and_then(|t| {
            let g = t.load_at(&s.play.game, base)?;
            Ok((t, g))
        });
        let (t, game) = match loaded {
            Ok(x) => x,
            Err(e) => return self.net_lost(&format!("The game sent for the rejoin: {e}")),
        };
        // spec: S-0201 claim 17, Our engine (the lockstep goes by the period of the speed in force, which is the game sent's, not the room's the fresh game still has)
        let cfg = Config::new(net_period_ms(game.world.game_speed) as u32);
        let mut ls = match Lockstep::rejoin(cfg, info.clone(), me, &t.catchup, now) {
            Ok(ls) => ls,
            Err(f) => {
                return self.net_lost(&format!(
                    "The game sent for the rejoin does not fit: its {f} is not the room's"
                ));
            }
        };
        net.early_bytes = 0;
        for bytes in net.early.drain(..) {
            ls.receive(now, &bytes);
        }
        let ran = ls.ran();
        log::info!(
            "rejoin: the game of tick {ran} loaded ({} bytes); catching up",
            bytes.len()
        );
        s.replace_game(game);
        // The donor's clock already includes the original save. Keep the
        // later reading, even if this client restarted during the drop.
        if crate::game::recording::View::valid_clock(t.clock_units) {
            s.play.clock_units = s.play.clock_units.max(t.clock_units);
        }
        if let Some(history) = self.rejoin_index.take() {
            history.restore(&mut s.play.capture.index, &s.play.game);
        }
        net.evidence = Some(
            Evidence::resume(&self.build, &info, me, &s.play.game, ran)
                .with_perturb(self.perturb)
                .with_layers(s.play.capture.layers.describe()),
        );
        net.lockstep = Some(ls);
        net.desynced = None;
        net.caught_up_sent = false;
        s.network = true;
        s.play.outbox = Some(Vec::new());
    }

    /// Runs a network game's tick when one is due and the lockstep session
    /// has every frame for it; returns whether it ran. The person's orders
    /// go to the session first.
    pub(super) fn net_tick(&mut self, now_ms: i64) -> bool {
        let now = now_ms.max(0) as u64;
        let (Some(net), Some(s)) = (self.net.as_mut(), self.session.as_mut()) else {
            return false;
        };
        let Some(ls) = net.lockstep.as_mut() else {
            return false;
        };
        if ls.catching_up() {
            // A rejoining peer runs the ticks it missed unpaced, a few an
            // update, and once it has run every one it has the frames for,
            // says so: the relay then has it readmitted (N5). Its person's
            // orders meanwhile go nowhere, and its ticks make no sound.
            if let Some(out) = s.play.outbox.as_mut() {
                out.clear();
            }
            s.upgrade_panel.in_flight = None;
            if s.play.world().mod_actions.is_some() || s.play.world().mod_hud.is_some() {
                s.reset_actions();
            }
            let mut blocked = false;
            let mut reached_terminal = false;
            // design: render (#138): the update's one frame shows the catch-up's ticks; theirs are put off to it
            let put_off = std::mem::replace(&mut s.put_off_frames, true);
            for _ in 0..CATCH_UP_TICKS {
                let ran = {
                    let (Some(net), Some(s)) = (self.net.as_mut(), self.session.as_mut()) else {
                        break;
                    };
                    let Some(ls) = net.lockstep.as_mut() else {
                        break;
                    };
                    let ev = &mut net.evidence;
                    let kept = &mut net.checkpoints;
                    s.step_by(|g| {
                        if let Some(ev) = ev.as_mut() {
                            ev.before_tick(ls.ran(), g);
                        }
                        let want_save = ev.as_ref().is_some_and(|e| !e.done());
                        let Some(mut t) = ls.step_with_save(now, g, want_save) else {
                            return false;
                        };
                        Net::checkpoint(kept, &t);
                        if let Some(ev) = ev.as_mut() {
                            ev.after_tick_mut(&mut t, g, ls.agreed());
                        }
                        true
                    })
                };
                if !ran {
                    blocked = true;
                    break;
                }
                // design: #631 R2 P1: sample H, checkpoint chain, surrender
                // history, and final report synchronously on every catch-up step.
                self.sample_mission_step(now_ms);
                if self
                    .session
                    .as_ref()
                    .is_some_and(|s| s.play.game.outcome().is_some())
                {
                    reached_terminal = true;
                    break;
                }
                // design: net (#511): the tick that readmits this peer ends its catch-up; the ticks after it are live, paced and heard
                if !self
                    .net
                    .as_ref()
                    .and_then(|n| n.lockstep.as_ref())
                    .is_some_and(Lockstep::catching_up)
                {
                    break;
                }
            }
            let (Some(net), Some(s)) = (self.net.as_mut(), self.session.as_mut()) else {
                return false;
            };
            let no_markers = {
                let Some(ls) = net.lockstep.as_mut() else {
                    return false;
                };
                // spec: S-0201 claim 17, Our engine (the lockstep goes by the period of the speed in force, which a speed order among the ticks caught up may have changed)
                let tick_ms = net_period_ms(s.speed).max(1) as u32;
                if ls.tick_ms() != tick_ms {
                    ls.set_tick_ms(tick_ms);
                }
                ls.take_mission_no_markers()
            };
            s.put_off_frames = put_off;
            s.play.cues.clear();
            s.play.acks.clear();
            if blocked && !reached_terminal && !net.caught_up_sent {
                net.caught_up_sent = true;
                log::info!(
                    "rejoin: caught up to tick {}",
                    net.lockstep.as_ref().map_or(0, |l| l.ran())
                );
                net.send(&ToRelay::CaughtUp);
            }
            for reply in no_markers {
                net.send(&ToRelay::MissionNoMarker {
                    instance: reply.instance,
                    slot: reply.slot,
                    serve: reply.serve,
                    kind: reply.kind,
                    frame: reply.frame,
                });
            }
            net.flush(now);
            self.pacer.reset();
            return false;
        }
        // The lockstep queue keeps overflow for later frames. A stopped
        // session, however, cannot acknowledge any local action.
        if (ls.phase() != Phase::Running || !s.orders_live) && s.pending_action().is_some() {
            s.reset_actions();
        }
        if let Some(out) = s.play.outbox.as_mut() {
            for o in out.drain(..) {
                ls.submit(o);
            }
        }
        let period = net_period_ms(s.speed).max(1) as u64;
        // A peer ahead of the slowest other stretches its period by half,
        // so the others catch up without a wait (our own netcode).
        let stretched = ls.ahead(now) > AHEAD_STRETCH
            && net
                .last_tick
                .is_some_and(|t| now.saturating_sub(t) < period + period / 2); // nocite: our own netcode (half a period more)
        if self.pacer.remaining_for(now_ms, period as i64) > 0 || stretched {
            self.pacer.waited(now_ms);
            return false;
        }
        let ev = &mut net.evidence;
        let kept = &mut net.checkpoints;
        let me = ls.me();
        let mut changed_by = Vec::new();
        let mut surrendered = false;
        let mut purchase = s.upgrade_panel.in_flight;
        let pending = s.play.local.zip(s.pending_action().cloned());
        let mut resolved = None;
        let ran = s.step_by(|g| {
            if let Some(ev) = ev.as_mut() {
                ev.before_tick(ls.ran(), g);
            }
            let want_save = ev.as_ref().is_some_and(|e| !e.done());
            let Some(mut t) = ls.step_with_save(now, g, want_save) else {
                return false;
            };
            Net::checkpoint(kept, &t);
            if let Some(ev) = ev.as_mut() {
                ev.after_tick_mut(&mut t, g, ls.agreed());
            }
            // spec: S-0201 claim 17 (every machine but the sender's shows a message naming the house whose player changed the speed, in the tick the order is carried out)
            changed_by.extend(
                t.orders
                    .iter()
                    .filter(|a| a.taken && a.slot != me)
                    .filter(|a| matches!(a.order, glasnost_sim::orders::Order::GameSpeed { .. }))
                    .map(|a| a.slot),
            );
            // design: S-0201 claim 15's choice that surrenders and leaves waits until the lockstep has carried our own surrender order out, every peer then holding it
            surrendered |= t
                .orders
                .iter()
                .any(|a| a.slot == me && matches!(a.order, glasnost_sim::orders::Order::Surrender));
            resolved = pending
                .as_ref()
                .and_then(|(house, order)| action_response(me, *house, order, &t.orders));
            // Accepted and rejected purchases both resolve the local
            // request. Another seat buying the same upgrade does not.
            if let Some(effect) = purchase && t.orders.iter().any(|a| {
                a.slot == me
                    && matches!(a.order, glasnost_sim::orders::Order::BuyUpgrade(e) if e == effect)
            }) {
                purchase = None;
            }
            true
        });
        s.upgrade_panel.in_flight = purchase;
        if let Some(admitted) = resolved {
            s.resolve_action(admitted);
        }
        let leave = surrendered && s.leave_after_surrender;
        // spec: S-0201 claim 17, Our engine (from the cycle after a speed order is carried out, the cycles and the lockstep's delay go by the new index's period)
        let tick_ms = net_period_ms(s.speed).max(1) as u32;
        if ls.tick_ms() != tick_ms {
            ls.set_tick_ms(tick_ms);
        }
        let no_markers = ls.take_mission_no_markers();
        let ls_phase = ls.phase();
        let waiting_slots = if !ran && ls_phase == Phase::Running && s.play.running() {
            ls.waiting_for()
        } else {
            Vec::new()
        };
        if !ran {
            self.pacer.waited(now_ms);
        }
        if ran {
            self.pacer.due_after(now_ms, period as i64);
            net.last_tick = Some(now);
            net.stalled_since = None;
            net.waiting = None;
        } else if ls_phase == Phase::Running && s.play.running() {
            let since = *net.stalled_since.get_or_insert(now);
            if now.saturating_sub(since) >= STALL_MS {
                let names: Vec<String> = waiting_slots
                    .into_iter()
                    .map(|slot| net.slot_name(slot))
                    .collect();
                net.waiting = (!names.is_empty()).then(|| names.join(", "));
            }
        }
        for slot in changed_by {
            let who = net.slot_name(slot);
            net.line(now_ms, "", &format!("{who} changed the game speed."), true);
        }
        for reply in no_markers {
            net.send(&ToRelay::MissionNoMarker {
                instance: reply.instance,
                slot: reply.slot,
                serve: reply.serve,
                kind: reply.kind,
                frame: reply.frame,
            });
        }
        net.flush(now);
        if ran {
            // design: #631 R2 P1: sample H, checkpoint chain, surrender
            // history, and final report synchronously on every live step.
            self.sample_mission_step(now_ms);
        }
        if leave {
            // spec: S-0201 claim 15 (the choice that surrenders then leaves the game)
            self.session_event(crate::game::session::SessionEvent::Leave);
        }
        ran
    }

    /// Whether the person's orders reach the game now (design: net
    /// (#509)): outside a network game always; in one only while its
    /// lockstep session runs and this peer is not catching up after a
    /// rejoin.
    pub(super) fn net_orders_live(&self) -> bool {
        let Some(net) = self.net.as_ref().filter(|n| n.begin.is_some()) else {
            return true;
        };
        net.lockstep
            .as_ref()
            .is_some_and(|ls| ls.phase() == Phase::Running && !ls.catching_up())
    }

    /// Whether the person types into a chat or a field now (key bindings
    /// then do not act).
    pub(super) fn typing(&self) -> bool {
        match self.shell.screen {
            Screen::Menu => self.mod_catalog_typing(),
            Screen::Multiplayer => self.netform.focus.is_some(),
            Screen::Room | Screen::Game => self.net.as_ref().is_some_and(|n| n.typing),
            Screen::Setup => !self.busy && self.shell.picker.open && self.shell.picker.typing,
            _ => false,
        }
    }

    /// Text typed on the keyboard (printable characters only).
    pub fn typed(&mut self, text: &str) {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        if text.is_empty() {
            return;
        }
        match self.shell.screen {
            Screen::Menu => self.mod_catalog_typed(&text),
            Screen::Multiplayer => self.netform.type_text(&text),
            Screen::Setup => self.search_typed(&text),
            Screen::Room | Screen::Game => {
                if let Some(n) = self.net.as_mut().filter(|n| n.typing) {
                    for c in text.chars() {
                        if n.input.chars().count() < CHAT_CHARS {
                            n.input.push(c);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Enter, Backspace and Escape on the network screens and in a network
    /// game; returns whether the key was taken.
    pub(super) fn net_key(&mut self, k: super::Key) -> bool {
        use super::Key;
        match (self.shell.screen.clone(), k) {
            (Screen::Multiplayer, Key::Backspace) => {
                self.netform.backspace();
                true
            }
            // Without a field typing, Enter and Escape are the keyboard's
            // press and back (the client's menu keys).
            (Screen::Multiplayer, Key::Enter | Key::Escape) if self.netform.focus.is_some() => {
                self.netform.focus = match (self.netform.focus, k) {
                    (Some(NetField::Name), Key::Enter) => Some(NetField::Relay),
                    (Some(NetField::Relay), Key::Enter) if self.files.host.is_none() => {
                        Some(NetField::Code)
                    }
                    _ => None,
                };
                // The keyboard focus follows the field typed into.
                if let Some(f) = self.netform.focus {
                    self.net_focus.at = Some(NetHit::Field(f));
                    if self.touch_seen {
                        self.pending_typing_scroll = true;
                    }
                }
                true
            }
            (Screen::Room | Screen::Game, _) => {
                let in_game = self.shell.screen == Screen::Game;
                // design: net (#515): the game's chat line opens only over a game there to draw it; while the map loads nothing would show what is typed
                let can_chat = in_game && self.session.is_some();
                let Some(n) = self.net.as_mut() else {
                    return false;
                };
                match k {
                    Key::Backspace if n.typing => {
                        n.input.pop();
                        true
                    }
                    Key::Enter if n.typing => {
                        let text = std::mem::take(&mut n.input);
                        if !text.trim().is_empty() {
                            n.send(&ToRelay::Chat { text });
                        }
                        // In the room the field keeps the focus; in the game
                        // the chat line closes.
                        n.typing = !in_game;
                        true
                    }
                    Key::Enter if can_chat => {
                        n.typing = true;
                        true
                    }
                    Key::Escape if n.typing => {
                        n.typing = false;
                        n.input.clear();
                        true
                    }
                    // design: net (#515): the game's open chat line takes every key but the arrows, which scroll on; none acts as a command meanwhile
                    _ if n.typing && in_game => {
                        !matches!(k, Key::Left | Key::Right | Key::Up | Key::Down)
                    }
                    _ => n.typing && matches!(k, Key::Char(_)),
                }
            }
            _ => false,
        }
    }

    /// A click on the room screen at `p`: the chat field, or a setup target
    /// turned into a request to the relay.
    pub(super) fn room_click(&mut self, p: Point) {
        let on_chat = self.chat_field.is_some_and(|r| r.contains(p));
        if let Some(n) = self.net.as_mut() {
            n.typing = on_chat;
        }
        if on_chat {
            self.pending_typing_scroll = true;
            return;
        }
        let Some(hit) = self.setup_targets.hit(p) else {
            return;
        };
        self.setup_focus.at = Some(hit);
        self.room_press(hit);
    }

    /// A room control pressed (a click or the keyboard), turned into a
    /// request to the relay.
    pub(super) fn room_press(&mut self, hit: SetupHit) {
        if self.options_open {
            return self.option_press(hit);
        }
        if hit == SetupHit::ModOptions {
            return self.open_options();
        }
        let confirm = self.net.as_mut().and_then(|n| n.confirm_layout.take());
        if let SetupHit::Assign(i) = hit {
            if self.resumed_game().is_some()
                && let Some(n) = self.net.as_mut()
                && let Some(room) = n.room.as_ref()
                && room.you == room.host
                && room.members.iter().any(|m| usize::from(m.row) == i)
            {
                n.moving_seat = (n.moving_seat != Some(i)).then_some(i);
                self.setup_targets = Default::default();
                self.setup_focus = Default::default();
            }
            return;
        }
        if hit == SetupHit::Invite {
            if let Some(n) = self.net.as_mut()
                && n.intent == Intent::Browser(BrowserRole::Host)
            {
                n.link.invite();
            }
            return;
        }
        if hit == SetupHit::Back {
            self.net_leave();
            self.net_status = ("You left the room.".into(), false);
            self.shell.screen = Screen::Multiplayer;
            return;
        }
        if let Some(m) = self.room_request(hit)
            && let Some(n) = self.net.as_mut()
        {
            if let (SetupHit::Map(delta), ToRelay::Edit(Edit::SelectBoundLayout { revision })) =
                (hit, &m)
                && !confirm.is_some_and(|c| c.shown && c.revision == *revision && c.delta == delta)
                && let (Some(binding), Some(room)) = (
                    n.sharing
                        .active
                        .as_ref()
                        .and_then(|s| s.offer.layout_binding.as_ref()),
                    n.room.as_ref(),
                )
                && binding.options != room.setup.mod_options
            {
                n.note = None;
                n.confirm_layout = Some(LayoutConfirmation {
                    revision: *revision,
                    delta,
                    shown: false,
                });
                return;
            }
            n.send(&m);
        }
    }

    /// The request a room target makes.
    fn room_request(&self, hit: SetupHit) -> Option<ToRelay> {
        let install = self.install.as_ref()?;
        let net = self.net.as_ref()?;
        let v = net.room.as_ref()?;
        let local = self.map_index(&v.map, v.setup.option_layout_selected);
        let map_hash = || {
            local
                .map(|_| v.map.hash.clone())
                .unwrap_or_else(|| "-".into())
        };
        let host = v.you == v.host;
        if net.sharing.is_mission() {
            match hit {
                SetupHit::Start_ if host && (local.is_none() || host_wait_reason(v).is_some()) => {
                    return None;
                }
                SetupHit::Start_ if host => {
                    return Some(ToRelay::Start {
                        seat_revision: v.seat_revision,
                    });
                }
                SetupHit::Start_ => {
                    return Some(ToRelay::Ready {
                        seat_revision: v.seat_revision,
                        ready: !net.me().is_some_and(|m| m.ready),
                        map_hash: map_hash(),
                    });
                }
                _ => return None,
            }
        }
        if self.resumed_game().is_some() {
            match hit {
                SetupHit::Seat(from, to) => {
                    return Some(ToRelay::Edit(Edit::Seat {
                        revision: v.seat_revision,
                        from: from.try_into().ok()?,
                        to: to.try_into().ok()?,
                    }));
                }
                SetupHit::Idle(row, idle) if host => {
                    return Some(ToRelay::Edit(Edit::Idle {
                        revision: v.seat_revision,
                        row: row.try_into().ok()?,
                        idle,
                    }));
                }
                SetupHit::Start_ if net.moving_seat.is_none() => {}
                _ => return None,
            }
        }
        let mut setup = v.setup.clone();
        setup.map = 0;
        let maps = room_maps(v, local.is_some());
        Some(match hit {
            // design: net (#514): no start from a host without the room's map
            SetupHit::Start_ if host && (local.is_none() || host_wait_reason(v).is_some()) => {
                return None;
            }
            SetupHit::Start_ if host => ToRelay::Start {
                seat_revision: v.seat_revision,
            },
            SetupHit::Start_ => ToRelay::Ready {
                seat_revision: v.seat_revision,
                ready: !net.me().is_some_and(|m| m.ready),
                map_hash: map_hash(),
            },
            SetupHit::Map(d) => {
                let last_seat = v.members.iter().map(|m| m.row).max()?;
                let (map, bound) = net.sharing.next_map(install, local, d, last_seat)?;
                ToRelay::Edit(net.map_edit(map, bound, v.seat_revision))
            }
            SetupHit::Kind(i, d) => {
                let order = [SlotKind::Human, SlotKind::Ai, SlotKind::Closed];
                let k = order
                    .iter()
                    .position(|k| *k == setup.slots[i].kind)
                    .unwrap_or(0) as i32;
                ToRelay::Edit(Edit::Row {
                    row: i as u8,
                    kind: order[(k + d).rem_euclid(3) as usize],
                })
            }
            SetupHit::Country(i, _)
            | SetupHit::Colour(i, _)
            | SetupHit::Team(i, _)
            | SetupHit::Start(i, _)
            | SetupHit::Script(i, _)
            | SetupHit::Difficulty(i, _) => {
                // design: net (#508): the colour and start the other rows hold, which the relay refuses, are stepped over
                setup.apply_free(&hit, net.sharing.rules(install).as_ref(), &maps);
                let s = setup.slots[i];
                ToRelay::Edit(Edit::Choices {
                    row: i as u8,
                    country: s.country.map(|c| c.min(255) as u8),
                    colour: s.colour,
                    team: s.team,
                    start: s.start,
                    ai: s.ai,
                })
            }
            SetupHit::Credits(_)
            | SetupHit::Units(_)
            | SetupHit::Toggle(_)
            | SetupHit::Fixes
            | SetupHit::Speed(_) => {
                setup.apply(&hit, net.sharing.rules(install).as_ref(), &maps);
                ToRelay::Edit(Edit::Game {
                    credits: setup.credits,
                    units: setup.units,
                    flags: setup.flags,
                    speed: setup.speed,
                    fixes: setup.fixes,
                })
            }
            SetupHit::ModOptions
            | SetupHit::OptionEdit(..)
            | SetupHit::OptionsDone
            | SetupHit::Back
            | SetupHit::Invite
            | SetupHit::Assign(_)
            | SetupHit::Seat(..)
            | SetupHit::Idle(..) => return None,
            // The map picker is the skirmish screen's (design: map picker
            // (lead's request 2026-11-13)); the room never offers it, nor
            // dummy mode (design: #439).
            SetupHit::Dummy
            | SetupHit::Deathmatch
            | SetupHit::OpenMaps
            | SetupHit::PickMap(_)
            | SetupHit::SearchField
            | SetupHit::ClearSearch
            | SetupHit::Filter(..)
            | SetupHit::ScrollMaps(_)
            | SetupHit::Generate(_)
            | SetupHit::MapsDone => return None,
        })
    }

    /// The room screen: the room's setup with its members, and the chat
    /// below it.
    pub(super) fn room_frame(&mut self, hover: Option<Point>) -> DrawList {
        let size = self.ui_size();
        // Compact chat replaces the entire room footer. Neither a warning
        // nor a confirmation prompt has been presented while it is hidden.
        let chat_hides_footer =
            glasnost_ui::geom::is_compact(size) && self.net.as_ref().is_some_and(|net| net.typing);
        let footer_visible = !self.busy && !chat_hides_footer;
        if footer_visible
            && let Some(net) = &mut self.net
            && net.confirm_layout.is_none()
            && net.note.is_none()
            && let Some(notice) = net.option_notice.take()
        {
            net.note = Some((notice.message().into(), true));
        }
        let (Some(install), Some(net)) = (self.install.as_ref(), self.net.as_ref()) else {
            return DrawList::new();
        };
        let Some(v) = net.room.as_ref() else {
            return DrawList::new();
        };
        let local = self.map_index(&v.map, v.setup.option_layout_selected);
        let host = v.you == v.host;
        let mut setup = v.setup.clone();
        setup.map = 0;
        let maps = room_maps(v, local.is_some());
        let mut frame = RoomFrame {
            title: if net.relay.is_none() {
                "BROWSER ROOM".into()
            } else {
                format!("ROOM {}", v.code)
            },
            invite: net.intent == Intent::Browser(BrowserRole::Host),
            host,
            // A refusal or layout confirmation can occupy the normal note
            // until the next broadcast. Show pending local feedback alongside it.
            option_warning: net.option_notice.map(OptionNote::message),
            ..RoomFrame::default()
        };
        let resumed = self.resumed_game();
        if let Some(shared) = &net.sharing.active
            && resumed.is_none()
        {
            frame.title.push_str(" / ");
            frame.title.push_str(
                shared
                    .package
                    .as_ref()
                    .map_or("Generated map", |p| p.name()),
            );
            frame.mod_ai = shared.package.as_ref().is_some_and(|p| p.ai.is_some());
        }
        for m in &v.members {
            let row = usize::from(m.row);
            if row < MAX_SLOTS {
                frame.names[row] = Some(m.name.clone());
                frame.ready[row] = m.ready;
                if m.id == v.host {
                    frame.host_row = Some(row);
                }
                if m.id == v.you {
                    frame.mine = Some(row);
                }
            }
        }
        let waiting = if host { host_wait_reason(v) } else { None };
        let me_ready = net.me().is_some_and(|m| m.ready);
        (frame.go, frame.go_enabled) = if host {
            // design: net (#514): a host whose install lacks the room's map (made host when the one before left) cannot start a game it could not load, as a guest cannot say it is ready
            (
                if resumed.is_some() {
                    "Resume"
                } else {
                    "Start game"
                }
                .into(),
                local.is_some() && waiting.is_none(),
            )
        } else if me_ready {
            ("Not ready".into(), true)
        } else {
            ("Ready".into(), local.is_some())
        };
        frame.note = net.note.clone().or_else(|| {
            if net.confirm_layout.is_some() {
                Some(("Press again to restore map options.".into(), false))
            } else if local.is_none() {
                Some(("You do not have this room's map.".into(), true))
            } else if host
                && resumed.is_some()
                && v.setup.players().any(|(i, s)| {
                    s.kind == SlotKind::Human && frame.names[i].is_none() && !v.idle[i]
                })
            {
                Some((
                    "Invite more players or set each open seat idle.".into(),
                    false,
                ))
            } else if let Some(reason) = waiting {
                Some((reason.into(), false))
            } else if resumed.is_some() && v.idle.contains(&true) {
                Some((
                    "Idle armies will have no player until a future resume.".into(),
                    false,
                ))
            } else if !host && !me_ready {
                Some(("Say ready when the setup suits you.".into(), false))
            } else {
                None
            }
        });
        if resumed.is_some() || glasnost_ui::geom::is_compact(size) {
            frame.chat = Some(RoomChat {
                lines: net.lines(),
                input: net.input.clone(),
                typing: net.typing,
            });
        }
        let rules = net.sharing.shown(
            self.shown_setup_rules(&install.setup),
            self.settings.colour_blind,
        );
        let safe = self.effective_safe();
        if let Some(save) = resumed {
            let mine = net.moving_seat;
            let locked_mission_seats = net.sharing.is_mission();
            let make = |rules, scroll| {
                glasnost_ui::setup::resume::SavedSeats {
                    room: &frame,
                    setup: &setup,
                    rules,
                    map: &save.map.label,
                    tick: save.tick,
                    idle: v.idle,
                    selected: mine,
                    original: std::array::from_fn(|i| save.name(i)),
                    locked_mission_seats,
                }
                .view(size, safe, hover, scroll)
            };
            let (mut d, t, metrics, chat) = make(rules.as_ref(), self.screen_scroll);
            self.setup_targets = t;
            self.chat_field = chat;
            self.update_scroll_metrics(metrics);
            if std::mem::take(&mut self.pending_typing_scroll) && self.reveal_active_typing_rect() {
                d = self.room_frame(hover);
            }
            return d;
        }
        let (mut d, t, metrics, inline_chat) = setup.view_framed_safe(
            size,
            safe,
            rules.as_ref(),
            &maps,
            hover,
            Some(&frame),
            self.screen_scroll,
        );
        self.setup_targets = t;
        if glasnost_ui::geom::is_compact(size) {
            self.chat_field = inline_chat;
        } else {
            let panel = Setup::panel_rect(size);
            let y = panel.bottom() + 6;
            let h = (size.1 - y - 6).min(160);
            self.chat_field = if h >= 44 {
                let lines = net.lines();
                Some(glasnost_ui::chat::view(
                    &mut d,
                    Rect::new(panel.x, y, panel.w, h),
                    &lines,
                    &net.input,
                    net.typing,
                ))
            } else {
                None
            };
        }
        if let Some(confirm) = self.net.as_mut().and_then(|n| n.confirm_layout.as_mut()) {
            confirm.shown = footer_visible;
        }
        self.update_scroll_metrics(metrics);
        if std::mem::take(&mut self.pending_typing_scroll) && self.reveal_active_typing_rect() {
            let (Some(install), Some(net)) = (self.install.as_ref(), self.net.as_ref()) else {
                return d;
            };
            let rules = net.sharing.shown(
                self.shown_setup_rules(&install.setup),
                self.settings.colour_blind,
            );
            let (d2, t2, m2, c2) = setup.view_framed_safe(
                size,
                safe,
                rules.as_ref(),
                &maps,
                hover,
                Some(&frame),
                self.screen_scroll,
            );
            self.setup_targets = t2;
            if glasnost_ui::geom::is_compact(size) {
                self.chat_field = c2;
            }
            self.update_scroll_metrics(m2);
            return d2;
        }
        d
    }
}

impl Net {
    /// Chat, whom the game waits for and why it cannot start.
    pub(super) fn overlay(
        &self,
        d: &mut DrawList,
        map: Rect,
        (w, h): (i32, i32),
        clock: i64,
        constrained: bool,
    ) {
        let compact = constrained || glasnost_ui::geom::is_compact((w, h));
        let recent: Vec<Line> = self
            .chat
            .iter()
            .filter(|(at, _)| clock - at < CHAT_SHOWN_MS)
            .map(|(_, l)| l.clone())
            .collect();
        let r = if compact {
            let ch = 120.min(map.h.max(0));
            Rect::new(
                map.x + 8,
                (map.bottom() - ch - 4).max(map.y),
                (map.w - 16).clamp(if constrained { 0 } else { 100 }, 520),
                ch,
            )
        } else {
            Rect::new(8, (h - 200).max(0), (w - 220).clamp(100, 520), 150)
        };
        glasnost_ui::chat::overlay(d, r, &recent, self.typing.then_some(self.input.as_str()));
        let banner = self
            .refused
            .clone()
            .or_else(|| {
                self.waiting
                    .as_ref()
                    .map(|names| format!("Waiting for {names}..."))
            })
            .or_else(|| self.rejoin_banner())
            .or_else(|| {
                self.lockstep
                    .as_ref()
                    .filter(|ls| ls.phase() == Phase::Handshake)
                    .map(|_| "Waiting for the other players to load...".into())
            });
        if let Some(text) = banner {
            let bw = 420.min(if compact { map.w } else { w });
            let r = if compact {
                Rect::new(map.x + (map.w - bw).max(0) / 2, map.y + 8, bw, 20)
            } else {
                Rect::new((w - bw).max(0) / 2, 60, bw, 20)
            };
            d.fill(r, colour::VEIL);
            // design: readable text and display scale (lead's request 2026-11-10)
            d.text_centred_outlined(r, &text, colour::ACCENT);
        }
    }
}

impl Client {
    /// The multiplayer screen.
    pub(super) fn net_menu_frame(&mut self, hover: Option<Point>) -> DrawList {
        if let Some(dialog) = self.content_dialog() {
            let (d, t, metrics) = dialog.view(
                self.ui_size(),
                self.effective_safe(),
                hover,
                self.screen_scroll,
            );
            self.net_targets = t;
            self.update_scroll_metrics(metrics);
            return d;
        }
        self.netform.browser_rooms = self.browser_connect.is_some();
        self.netform.host_saved = self.files.host.is_some();
        self.netform.rejoin = self
            .settings
            .rejoin
            .as_ref()
            .filter(|_| !self.netform.host_saved)
            .map(|r| r.code.clone());
        let busy = self.net.as_ref().is_some_and(|n| n.room.is_none());
        let (status, bad) = if busy && self.net.as_ref().is_some_and(|n| n.relay.is_none()) {
            ("Waiting for a browser connection...".to_owned(), false)
        } else if busy && self.net.as_deref().is_some_and(Net::connecting) {
            ("Connecting to the relay...".to_owned(), false)
        } else if busy {
            ("Waiting for the relay...".to_owned(), false)
        } else if let Some(save) = self
            .files
            .host
            .as_ref()
            .and_then(|h| h.shared.offer.resume.as_deref())
            && !self.net_status.1
        {
            (
                format!(
                    "Host {} from tick {}. Players can reclaim their armies in the new room.",
                    save.map.label, save.tick
                ),
                false,
            )
        } else {
            self.net_status.clone()
        };
        let hide_footer = self.touch_seen && self.typing_text();
        let (d, t, metrics) = self.netform.view_mobile(
            self.ui_size(),
            self.effective_safe(),
            &status,
            bad,
            busy,
            hover,
            self.screen_scroll,
            hide_footer,
        );
        self.net_targets = t;
        self.update_scroll_metrics(metrics);
        if std::mem::take(&mut self.pending_typing_scroll) && self.reveal_active_typing_rect() {
            let (d2, t2, m2) = self.netform.view_mobile(
                self.ui_size(),
                self.effective_safe(),
                &status,
                bad,
                busy,
                hover,
                self.screen_scroll,
                hide_footer,
            );
            self.net_targets = t2;
            self.update_scroll_metrics(m2);
            return d2;
        }
        d
    }

    /// Makes this a test client (M9 N4; the native client in a debug build
    /// with `GLASNOST_PERTURB` set, and tests): it names [`test_build`], so
    /// that only other test clients play with it, and makes `perturb` in
    /// its network games to force a desync.
    pub fn set_test(&mut self, perturb: Option<Perturb>) {
        self.build = test_build();
        self.perturb = perturb;
    }

    /// The direct links' numbers (N7): per other person, whether its link
    /// is open now, the link's numbers, how its frames came and the
    /// session's round-trip estimate. Empty before the game runs.
    pub fn direct_stats(&self) -> Vec<PairReport> {
        let Some(net) = self.net.as_ref() else {
            return Vec::new();
        };
        let (Some(mesh), Some(ls)) = (net.mesh.as_ref(), net.lockstep.as_ref()) else {
            return Vec::new();
        };
        let now = self.clock.max(0) as u64;
        mesh.stats(now)
            .into_iter()
            .map(|(slot, open, stats)| PairReport {
                slot,
                enabled: mesh.enabled(),
                open,
                stats,
                paths: ls.paths(slot),
                rtt_ms: ls.rtt(slot),
            })
            .collect()
    }

    /// The relay's round trip, smoothed, and its range, in milliseconds
    /// (N7).
    pub fn relay_rtt(&self) -> (Option<u32>, Option<(u32, u32)>) {
        self.net
            .as_ref()
            .map_or((None, None), |n| (n.relay_rtt, n.relay_rtt_range))
    }

    /// The network game's desync evidence, once the game runs.
    pub fn evidence(&self) -> Option<&Evidence> {
        self.net.as_ref()?.evidence.as_ref()
    }

    /// Bytes of game this client sent rejoining peers, and the bytes of the
    /// game it was sent for its own rejoin, if any (M9 N5).
    pub fn transfer_bytes(&self) -> (u64, Option<usize>) {
        self.net
            .as_ref()
            .map_or((0, None), |n| (n.sent_bytes, n.received_bytes))
    }

    /// The checkpoints this client's game ran since the last call (tick,
    /// state hash), oldest first: the hashes its lockstep session compares
    /// with the other peers' (M9 N6). At most the last 4096 are kept.
    pub fn take_checkpoints(&mut self) -> Vec<(u32, glasnost_net::wire::Hash)> {
        self.net
            .as_mut()
            .map(|n| n.checkpoints.drain(..).collect())
            .unwrap_or_default()
    }

    /// The multiplayer screen's status line and whether it reports a
    /// failure (a refusal, a lost connection).
    pub fn net_status(&self) -> (&str, bool) {
        (self.net_status.0.as_str(), self.net_status.1)
    }

    /// The tick of the first desync this client's network game noticed, if
    /// any (M9 N6).
    pub fn net_desync(&self) -> Option<u32> {
        self.net.as_ref()?.desynced
    }

    /// The room code, while in a room.
    pub fn room_code(&self) -> Option<&str> {
        self.net.as_ref()?.room.as_ref().map(|v| v.code.as_str())
    }

    /// The room as the relay last showed it.
    pub fn room(&self) -> Option<&RoomView> {
        self.net.as_ref()?.room.as_ref()
    }

    /// The network game's lockstep session, once it exists.
    pub fn lockstep(&self) -> Option<&Lockstep> {
        self.net.as_ref()?.lockstep.as_ref()
    }

    /// The chat log and notices, oldest first.
    pub fn chat_lines(&self) -> Vec<Line> {
        self.net.as_deref().map(Net::lines).unwrap_or_default()
    }

    /// The network game's banner: why it cannot start, or whom it waits for.
    pub fn net_banner(&self) -> Option<String> {
        let n = self.net.as_ref()?;
        n.refused
            .clone()
            .or_else(|| n.waiting.as_ref().map(|w| format!("Waiting for {w}...")))
            .or_else(|| n.rejoin_banner())
    }

    /// Says a chat line in the room or the game.
    pub fn say(&mut self, text: &str) {
        if let Some(n) = self.net.as_mut() {
            n.send(&ToRelay::Chat { text: text.into() });
        }
    }

    /// Whether a network link is open or opening.
    pub fn networked(&self) -> bool {
        self.net.is_some()
    }

    /// How long the client may go without an update at host time `now_ms`
    /// while a network link is open, for [`super::pump::Pump`]: in a
    /// network game until its next tick is due, at least [`WAKE_MIN_MS`]
    /// (also while it waits for frames or catches up); on the network
    /// screens and while a game loads, [`WAKE_LINK_MS`]. `None` without a
    /// link.
    pub fn net_wait_ms(&self, now_ms: i64) -> Option<u64> {
        let net = self.net.as_ref()?;
        let session = self
            .session
            .as_ref()
            .filter(|_| self.shell.screen == Screen::Game && net.begin.is_some());
        let Some(s) = session else {
            return Some(WAKE_LINK_MS);
        };
        let period = net_period_ms(s.speed).max(1);
        let left = self.pacer.remaining_for(now_ms, period).max(0) as u64;
        Some(left.clamp(WAKE_MIN_MS, period as u64))
    }

    /// The field the multiplayer screen types into (tests and the window).
    pub fn net_field(&self) -> Option<NetField> {
        self.netform.focus
    }

    /// Why the game cannot start, as a lockstep field.
    pub fn net_refused_field(&self) -> Option<Field> {
        match self.lockstep()?.phase() {
            Phase::Refused { field, .. } => Some(field),
            _ => None,
        }
    }
}
