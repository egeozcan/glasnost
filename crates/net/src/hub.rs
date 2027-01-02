//! The relay's core, with no I/O: connections, rooms, forwarding, drops and
//! the limits on hostile input.
//!
//! A native server or browser host hands the hub connection events
//! ([`Hub::connect`], [`Hub::receive`], [`Hub::heard`], [`Hub::closed`])
//! and its clock ([`Hub::tick`]), and carries out what the hub asks for
//! ([`Hub::take_out`]: send bytes, send a keepalive, close a connection).
//! Every call takes the caller's clock in milliseconds; host randomness
//! (room codes and seeds) comes from the [`Entropy`] the hub is given.
//!
//! **Messages.** A connection sends lobby messages (`GL`,
//! [`crate::lobby::wire`]) and, once its room's game has begun,
//! lockstep messages (`GN`, [`crate::wire`]). The hub answers lobby
//! messages itself and forwards lockstep messages, byte for byte, to every
//! other live person of the room, in the order they came.
//!
//! **What the hub never forwards.** A lockstep message whose sender byte is
//! not the connection's slot (a client speaking for another), a
//! [`Body::Dropped`] (only the relay reports drops) and a lockstep message
//! from a connection outside a game are discarded and counted
//! ([`Stats`]). Bytes that are not a message of ours close the connection,
//! with the reason.
//!
//! **Drops.** When a person's connection closes, goes unheard for
//! [`Limits::silent_ms`], breaks a limit or leaves during the game, the hub
//! sends `Dropped { slot, kept }` as [`RELAY`] to every remaining person of
//! the room, after everything it forwarded from that slot. `kept` is the
//! number of that slot's frames, counted from frame 0 without a gap, that
//! the hub forwarded to every other person: each of them holds those
//! frames, since each connection's messages leave in the order the hub
//! queued them, so every peer treats the same frames as the slot's last
//! (N1, `Session::drop_slot`). While a person has no other live person in
//! the game, nobody lacks any of its frames: each of its frames messages
//! then raises `kept` to its end even past a gap (its session sends no
//! frame nobody needs, and a peer rejoining meanwhile is sent the frames
//! below the serving peer's first in the game itself). Unless the slot
//! rejoins, every peer surrenders its house on tick `kept + grace_ticks`;
//! the hub works out `grace_ticks` at the start from [`Limits::grace_ms`]
//! and the room's game speed (N5).
//!
//! **Rejoins (N5).** Every person is sent a secret ticket for its slot in
//! its [`lobby::Begin`]. A connection that brings a slot's ticket back
//! ([`ToRelay::Rejoin`]) while the slot is away and its house has not
//! surrendered becomes that slot's *rejoining* connection (one at a time
//! per game; a ticket for a slot still live replaces its connection). The
//! hub picks the live person of the lowest slot to serve it
//! ([`Body::Serve`]) and from then on also sends the rejoining connection
//! every lockstep message it forwards and every drop; the serving peer's
//! snapshot parts ([`ToRelay::Snapshot`]) go to it, and its messages go to
//! the serving peer only. When it says it has caught up
//! ([`ToRelay::CaughtUp`]), the hub asks the serving peer to readmit it
//! ([`Body::Resume`]); that peer's next frame carries the marker. The hub
//! forwards a marker only from the peer it asked, in one frame, and closes
//! any other sender of one. Once it has forwarded the marker's frame, of
//! tick *n*, the slot is live again from frame `max(n + max_delay + 1,
//! kept)` on, which the hub counts as forwarded, unless *n* is past the
//! surrender's tick. A rejoining connection that goes before that is
//! dropped again at that frame.
//!
//! **Direct links (N7).** The hub passes WebRTC signals
//! ([`ToRelay::Signal`]) between the live persons of a game, from the
//! sender's slot, at most [`Limits::signal_burst`] at once and one per
//! [`Limits::signal_every_ms`] on average; it never reads them beyond a
//! sanity check ([`Signal::plausible`]), and drops the rest. It answers a
//! [`ToRelay::Ping`] at once. It remembers which pairs of slots signalled:
//! their peers may hold frames of each other that came on a data channel
//! and that the hub never saw. So when a slot that signalled drops, the hub
//! does not report the drop at once: it asks each live peer that slot
//! signalled with which of its frames that peer holds beyond `kept`
//! ([`Body::Closing`]), takes the answers ([`Body::Held`], each without a
//! gap from `kept`, the first copy of a frame winning) for at most
//! [`Limits::answer_ms`], closes a peer that has not answered by then, and
//! sends everyone the frames put together, then the `Dropped` whose `kept`
//! counts them. Every live peer then holds every frame of the slot that any
//! live peer ran. A direct link carries only extra copies of frames. A browser host uses
//! separate, reliable channels to carry the hub protocol itself.
//!
//! The limits and the protocol are our own design (docs/development.md,
//! *The relay and lobby (N2)*, *Reconnect and surrender (N5)*, *WebRTC
//! (N7)*).

mod content;

use std::collections::{BTreeMap, BTreeSet};

use crate::lobby::{
    self, CODE_LEN, ChatLine, FromRelay, MemberId, MissionAgreed, MissionBegin, MissionDecision,
    MissionRejoin, MissionReport, NoMarkerKind, Part, Refusal, Room, Signal, Started, Ticket,
    ToRelay, Value, normalise_code,
};
use crate::wire::{
    self, Body, Envelope, Frame, MAGIC as GAME_MAGIC, RELAY, RelayBody, RelayResumes, WireError,
};
use crate::{Field, Params};
use bytes::Bytes;
use glasnost_ui::setup::{MAX_SLOTS, net_period_ms};

/// A connection, by the hub's number (also its member id in a room).
pub type ConnId = MemberId;

/// Host randomness for room codes and game seeds. The server uses the
/// operating system's; tests use a seeded stand-in.
pub trait Entropy: Send {
    /// Fills `buf` with random bytes.
    fn fill(&mut self, buf: &mut [u8]);
}

/// The relay's limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The largest message, in bytes.
    pub max_message: usize,
    /// The most open connections.
    pub max_connections: usize,
    /// The most rooms.
    pub max_rooms: usize,
    /// Messages per second a connection may send on average.
    pub rate: u32,
    /// Messages a connection may send at once above the average.
    pub burst: u32,
    /// Refused requests (a wrong room code, say) before the connection is
    /// closed, against guessing room codes.
    pub max_refusals: u32,
    /// How long a connection may stay in no room, in milliseconds.
    pub idle_ms: u64,
    /// How long a connection may stay unheard (no message and no answer to
    /// a keepalive), in milliseconds.
    pub silent_ms: u64,
    /// A keepalive goes to a connection nothing was sent to for this long,
    /// in milliseconds.
    pub keepalive_ms: u64,
    /// A chat line costs this many milliseconds of a connection's chat
    /// bucket, which refills one millisecond a millisecond.
    pub chat_every_ms: u64,
    /// Chat lines a connection may send at once.
    pub chat_burst: u32,
    /// The lockstep parameters of every game (the grace period in ticks
    /// is worked out from `grace_ms` at each start).
    pub params: Params,
    /// How long a dropped person has to rejoin before their house
    /// surrenders, in milliseconds of game time at the room's speed.
    pub grace_ms: u64,
    /// The most bytes of game a serving peer may send one rejoin.
    pub max_snapshot: usize,
    /// A WebRTC signal costs this many milliseconds of a connection's
    /// signal bucket, which refills one millisecond a millisecond (N7).
    pub signal_every_ms: u64,
    /// Signals a connection may send at once (N7).
    pub signal_burst: u32,
    /// How long the peers of a dropping slot have to say which of its
    /// frames they hold, in milliseconds (N7); one that has not answered by
    /// then is closed.
    pub answer_ms: u64,
    /// How long a rejoining connection has to finish catching up before its
    /// rejoin is cancelled and the rejoin slot is freed for other dropped
    /// players, in milliseconds. It is cancelled only while another
    /// person's slot is away and has not surrendered.
    pub rejoin_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_message: 64 * 1024, // nocite: our own netcode
            max_connections: 1024,  // nocite: our own netcode
            max_rooms: 256,         // nocite: our own netcode
            rate: 200, // nocite: our own netcode (a lockstep peer sends some 30 to 60 a second)
            burst: 400, // nocite: our own netcode
            max_refusals: 32, // nocite: our own netcode
            idle_ms: 120_000, // nocite: our own netcode
            silent_ms: 15_000, // nocite: our own netcode
            keepalive_ms: 2_000, // nocite: our own netcode
            chat_every_ms: 1_000, // nocite: our own netcode (a line a second on average)
            chat_burst: 5, // nocite: our own netcode
            params: Params::default(),
            grace_ms: 60_000, // nocite: our own netcode
            max_snapshot: crate::rejoin::MAX_TRANSFER,
            signal_every_ms: 50, // nocite: our own netcode (twenty a second on average)
            signal_burst: 64, // nocite: our own netcode (an offer, an answer and their candidates, several times over)
            answer_ms: 10_000, // nocite: our own netcode (well past a stalled path's few seconds, below silent_ms)
            rejoin_ms: 45_000, // nocite: our own netcode (bounds a stalled rejoin without cutting off a full snapshot transfer)
        }
    }
}

/// What the hub asks the server to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    /// Send these bytes on this connection.
    Send {
        /// The connection.
        to: ConnId,
        /// One message. A forwarded message is shared by every recipient,
        /// not copied for each (#566).
        bytes: Bytes,
    },
    /// Send a keepalive (a WebSocket ping) on this connection.
    Keepalive {
        /// The connection.
        to: ConnId,
    },
    /// Close this connection, after the messages before, with this reason.
    /// The hub has forgotten it.
    Close {
        /// The connection.
        to: ConnId,
        /// Why.
        reason: String,
    },
}

/// What the hub counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Lockstep messages forwarded (once per message, not per receiver).
    pub forwarded: u64,
    /// `Dropped` messages from clients, discarded.
    pub forged_drops: u64,
    /// Lockstep messages whose sender byte was not the sender's slot,
    /// discarded.
    pub forged_senders: u64,
    /// Lockstep messages from a connection outside a game, discarded.
    pub outside_game: u64,
    /// Drops reported.
    pub drops: u64,
    /// Connections refused at the connection limit.
    pub refused_connections: u64,
    /// Connections closed for bytes that are not a message of ours.
    pub closed_unreadable: u64,
    /// Connections closed for a message above the size limit.
    pub closed_size: u64,
    /// Connections closed for too many messages.
    pub closed_rate: u64,
    /// Connections closed for too many refused requests.
    pub closed_refusals: u64,
    /// Connections closed for silence or for staying in no room.
    pub closed_silent: u64,
    /// Chat lines passed on (once per line, not per receiver).
    pub chats: u64,
    /// Chat lines refused as too fast.
    pub chats_too_fast: u64,
    /// Rejoins begun.
    pub rejoins: u64,
    /// Rejoining peers readmitted.
    pub readmitted: u64,
    /// Readmission markers or relay messages from clients nobody asked
    /// for: the sender is closed (markers) or the message discarded.
    pub forged_rejoins: u64,
    /// Bytes of game passed on to rejoining peers.
    pub snapshot_bytes: u64,
    /// WebRTC signals passed on (N7).
    pub signals: u64,
    /// WebRTC signals dropped: too fast, malformed, outside a game or to a
    /// slot that is not another live person's (N7).
    pub signals_dropped: u64,
    /// Drops that asked the peers for the slot's frames first (N7).
    pub rounds: u64,
    /// Answers' parts taken in those rounds.
    pub held_parts: u64,
    /// Answers' parts not taken: late, unasked, out of order, too long or
    /// with a readmission marker (that answer then ends).
    pub held_refused: u64,
    /// Peers closed for not answering a round in time.
    pub unanswered: u64,
    /// Messages received from connections (N8b).
    pub messages_in: u64,
    /// Bytes of those messages.
    pub bytes_in: u64,
    /// Messages queued for connections, once per receiver (N8b).
    pub messages_out: u64,
    /// Bytes of those messages.
    pub bytes_out: u64,
    /// Requests the relay answered with a refusal (N8b).
    pub refusals: u64,
}

impl Stats {
    /// What was counted since `earlier` (counters only grow; a smaller
    /// number counts as 0).
    pub fn since(&self, earlier: &Stats) -> Stats {
        let d = |a: u64, b: u64| a.saturating_sub(b);
        Stats {
            forwarded: d(self.forwarded, earlier.forwarded),
            forged_drops: d(self.forged_drops, earlier.forged_drops),
            forged_senders: d(self.forged_senders, earlier.forged_senders),
            outside_game: d(self.outside_game, earlier.outside_game),
            drops: d(self.drops, earlier.drops),
            refused_connections: d(self.refused_connections, earlier.refused_connections),
            closed_unreadable: d(self.closed_unreadable, earlier.closed_unreadable),
            closed_size: d(self.closed_size, earlier.closed_size),
            closed_rate: d(self.closed_rate, earlier.closed_rate),
            closed_refusals: d(self.closed_refusals, earlier.closed_refusals),
            closed_silent: d(self.closed_silent, earlier.closed_silent),
            chats: d(self.chats, earlier.chats),
            chats_too_fast: d(self.chats_too_fast, earlier.chats_too_fast),
            rejoins: d(self.rejoins, earlier.rejoins),
            readmitted: d(self.readmitted, earlier.readmitted),
            forged_rejoins: d(self.forged_rejoins, earlier.forged_rejoins),
            snapshot_bytes: d(self.snapshot_bytes, earlier.snapshot_bytes),
            signals: d(self.signals, earlier.signals),
            signals_dropped: d(self.signals_dropped, earlier.signals_dropped),
            rounds: d(self.rounds, earlier.rounds),
            held_parts: d(self.held_parts, earlier.held_parts),
            held_refused: d(self.held_refused, earlier.held_refused),
            unanswered: d(self.unanswered, earlier.unanswered),
            messages_in: d(self.messages_in, earlier.messages_in),
            bytes_in: d(self.bytes_in, earlier.bytes_in),
            messages_out: d(self.messages_out, earlier.messages_out),
            bytes_out: d(self.bytes_out, earlier.bytes_out),
            refusals: d(self.refusals, earlier.refusals),
        }
    }
}

/// The relay's periodic line (`--stats`): what it holds now and what
/// `delta` (the counts since the last line, [`Stats::since`]) says happened
/// in `seconds`. Counts only: no codes, names or addresses.
pub fn stats_line(hub: &Hub, delta: &Stats, seconds: u64) -> String {
    format!(
        "stats rooms={} connections={} games={} in={}msg/{}B out={}msg/{}B \
         refused={} drops={} rejoins={} over={}s",
        hub.rooms(),
        hub.connections(),
        hub.games(),
        delta.messages_in,
        delta.bytes_in,
        delta.messages_out,
        delta.bytes_out,
        delta.refusals + delta.refused_connections,
        delta.drops,
        delta.rejoins,
        seconds
    )
}

/// An inline copy of the canonical ASCII code. This keeps connection
/// lookups allocation-free and preserves the room-code ordering of
/// simultaneous drop rounds and rejoin timeouts in [`Hub::tick`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct RoomId([u8; CODE_LEN]);

impl RoomId {
    fn from_code(code: &str) -> Option<Self> {
        code.as_bytes().try_into().ok().map(Self)
    }
}

/// Incoming message bytes for [`Hub::receive_inner`]: borrowed from
/// [`Hub::receive`] (copied only if actually forwarded) or owned zero-copy
/// [`Bytes`] from [`Hub::receive_bytes`].
enum Incoming<'a> {
    Slice(&'a [u8]),
    Owned(Bytes),
}

impl Incoming<'_> {
    fn as_slice(&self) -> &[u8] {
        match self {
            Incoming::Slice(b) => b,
            Incoming::Owned(b) => b.as_ref(),
        }
    }

    fn into_bytes(self) -> Bytes {
        match self {
            Incoming::Slice(b) => Bytes::copy_from_slice(b),
            Incoming::Owned(b) => b,
        }
    }
}

#[derive(Clone, Debug)]
struct Conn {
    fetch: Option<content::Fetch>,
    last_heard: u64,
    last_sent: u64,
    /// Since when it is in no room.
    idle_since: Option<u64>,
    /// The rate bucket, in thousandths of a message.
    tokens: u64,
    refilled: u64,
    room: Option<RoomId>,
    refusals: u32,
    /// The chat bucket, in milliseconds.
    chat_tokens: u64,
    chat_refilled: u64,
    /// The signal bucket, in milliseconds (N7).
    signal_tokens: u64,
    signal_refilled: u64,
}

impl Conn {
    /// Updates `last_heard` and takes one message's worth from the rate
    /// bucket in a single connection lookup; returns false when empty.
    fn mark_heard_and_spend(&mut self, now_ms: u64, rate: u64, cap: u64) -> bool {
        self.last_heard = self.last_heard.max(now_ms);
        let ms = now_ms.saturating_sub(self.refilled);
        self.refilled = self.refilled.max(now_ms);
        // `rate` a second is `rate` thousandths a millisecond.
        self.tokens = self.tokens.saturating_add(ms.saturating_mul(rate)).min(cap);
        if self.tokens < ONE {
            return false;
        }
        self.tokens -= ONE;
        true
    }
}

/// A drop that waits for the peers' answers (N7).
#[derive(Clone, Debug)]
struct Round {
    /// The dropping slot.
    slot: u8,
    /// Its frames forwarded to everyone.
    forwarded: u32,
    /// The peers whose answer is due, by slot, with the frames of theirs
    /// taken so far.
    waiting: BTreeMap<u8, u32>,
    /// The frames from `forwarded` on, first copy first.
    merged: Vec<Frame>,
    /// When the peers that have not answered are closed.
    deadline: u64,
}

/// A rejoin in progress.
#[derive(Clone, Debug)]
struct Rejoin {
    /// The slot.
    slot: u8,
    /// The rejoining connection, until it goes.
    conn: Option<ConnId>,
    /// The serving peer's slot and connection.
    donor: u8,
    donor_conn: ConnId,
    /// The serving peer was asked to readmit it.
    asked: bool,
    /// The frame of the serving peer that carries the marker.
    marker: Option<u32>,
    /// The ticks the serving peer says it ran: once that is past the
    /// house's surrender, a marker it was asked for can no longer come
    /// (its session lets the readmission go when it surrenders the house).
    donor_ran: u32,
    /// The number of the ask to serve: only parts that carry it are
    /// passed on (#490).
    serve: u32,
    /// Bytes of game passed on.
    sent: usize,
    /// When an unfinished rejoin is cancelled so it cannot starve other
    /// dropped slots.
    deadline: u64,
    /// Donor sent `MissionNoMarker(Terminal, frame)` before its terminal
    /// `MissionResult` arrived (`#631` R4 P1, allows either arrival order).
    pending_terminal_no_marker: Option<u32>,
    /// Catching conn sent `MissionResult` while an unresolved mission ask was
    /// pending; held until the ask resolves (`#631` R4 P1).
    held_terminal_report: Option<MissionReport>,
}

/// One fixed terminal vote recorded for an original human slot (`#631` R5).
#[derive(Clone, Debug)]
struct MissionVote {
    report: MissionReport,
    /// Suspended while this slot has an active reconnect in flight before
    /// decision settlement until the current attachment resubmits identically.
    suspended: bool,
}

/// Co-op campaign mission state attached to a begun [`Game`] (`#631`).
#[derive(Clone, Debug)]
struct MissionGame {
    instance: [u8; 16],
    content: crate::lobby::content::ContentId,
    seed: u32,
    saved_base: u32,
    /// Per-slot Hub-issued interruption generation (1-based for original humans).
    interruption_gen: Vec<u64>,
    /// Frozen surrender tick `S = kept + grace_ticks` for each active drop.
    frozen_surrender_at: Vec<Option<u32>>,
    /// Per-slot drop-wide latch: once no-marker is confirmed, never send a new
    /// readmission ask or accept a new marker for this drop.
    live_admission_closed: Vec<bool>,
    /// At most `MAX_SLOTS` terminal-only connections by original human slot
    /// retained for decision delivery (accepting no simulation input).
    terminal_conns: Vec<Option<ConnId>>,
    /// Whether each slot has sent a valid terminal report (including after
    /// abort, used to confirm `NoMarkerKind::Terminal`).
    terminal_reported: Vec<bool>,
    /// Highest `ran` reported via a valid live terminal `MissionResult` per
    /// slot, so direct-WebRTC relay lag cannot hide a `ran > S` grace expiry
    /// once all live peers report (`#631` CR1-A P1 #1).
    reported_ran: Vec<Option<u32>>,
    /// At most one fixed vote per original human slot.
    votes: Vec<Option<MissionVote>>,
    /// Common match digest pinned by the first valid report.
    match_digest: Option<[u8; 32]>,
    /// Bounded 120 s settlement deadline started on the first valid report.
    deadline: Option<u64>,
    /// Latched abort/failure reason.
    aborted: Option<String>,
    /// Immutable settled decision (no revocation after release).
    decision: Option<MissionDecision>,
}

impl MissionGame {
    fn failed_or_aborted(&self) -> bool {
        self.aborted.is_some() || self.decision.as_ref().is_some_and(|d| d.agreed.is_none())
    }

    fn terminal_slot_of(&self, conn: ConnId) -> Option<u8> {
        self.terminal_conns
            .iter()
            .position(|c| *c == Some(conn))
            .map(|s| s as u8)
    }
}

/// A marker the hub let through: it may come again in resent frames.
#[derive(Clone, Copy, Debug)]
struct Marker {
    from: u8,
    frame: u32,
    slot: u8,
}

/// A room's game: who plays each slot and what was forwarded.
#[derive(Clone, Debug)]
struct Game {
    /// Per slot: the connection of its person while it is live.
    conns: Vec<Option<ConnId>>,
    /// Per slot: its frames forwarded to every other live person, from
    /// frame 0 without a gap; while the slot's person is the only live one,
    /// to the furthest end of its frames messages.
    kept: Vec<u32>,
    /// The start values, for a rejoin.
    started: Started,
    /// Per slot: its ticket (zero for a computer's slot).
    tickets: Vec<Ticket>,
    /// Per slot: its house surrendered after a drop.
    surrendered: Vec<bool>,
    /// The most ticks any live person said it had run.
    max_ran: u32,
    /// The rejoin in progress.
    rejoin: Option<Rejoin>,
    /// Markers let through.
    markers: Vec<Marker>,
    /// Pairs of slots (lower first) whose peers signalled (N7).
    signalled: BTreeSet<(u8, u8)>,
    /// Drops waiting for answers (N7).
    rounds: Vec<Round>,
    /// Co-op campaign mission rendezvous and readmission state (`#631`).
    mission: Option<MissionGame>,
}

impl Game {
    fn is_mission(&self) -> bool {
        self.mission.is_some()
    }

    fn has_terminal_conn(&self, slot: u8) -> bool {
        self.mission
            .as_ref()
            .and_then(|mg| mg.terminal_conns.get(usize::from(slot)).copied().flatten())
            .is_some()
    }

    fn human(&self, slot: u8) -> bool {
        self.started.persons.iter().any(|&(_, s)| s == slot)
    }

    /// The tick a dropped slot's house surrenders on.
    fn surrender_at(&self, slot: u8) -> u32 {
        if let Some(s) = self.mission.as_ref().and_then(|mg| {
            mg.frozen_surrender_at
                .get(usize::from(slot))
                .copied()
                .flatten()
        }) {
            return s;
        }
        self.kept[usize::from(slot)].saturating_add(self.started.begin.params.grace_ticks)
    }

    fn freeze_drop(&mut self, slot: u8) {
        let s = usize::from(slot);
        let surrender_at = self.kept[s].saturating_add(self.started.begin.params.grace_ticks);
        if let Some(mg) = self.mission.as_mut()
            && s < mg.frozen_surrender_at.len()
        {
            mg.frozen_surrender_at[s] = Some(surrender_at);
            mg.live_admission_closed[s] = false;
        }
    }

    fn clear_drop(&mut self, slot: u8) {
        let s = usize::from(slot);
        if let Some(mg) = self.mission.as_mut()
            && s < mg.frozen_surrender_at.len()
        {
            mg.frozen_surrender_at[s] = None;
            mg.live_admission_closed[s] = false;
        }
    }

    fn ran_cap_for(&self, slot: u8) -> u32 {
        let slack = if self.signalled.iter().any(|&(a, b)| a == slot || b == slot) {
            crate::session::lead(&self.started.begin.params)
        } else {
            0
        };
        self.live()
            .filter(|&(s, _)| s != slot)
            .map(|(s, _)| self.kept[usize::from(s)].saturating_add(slack))
            .fold(self.kept[usize::from(slot)], u32::min)
    }

    fn mission_recipients(&self) -> Vec<ConnId> {
        let mut out: Vec<ConnId> = self.live().map(|(_, c)| c).chain(self.catching()).collect();
        if let Some(mg) = &self.mission {
            out.extend(mg.terminal_conns.iter().flatten().copied());
        }
        out
    }

    /// Whether a dropped slot's house has surrendered, as far as the hub
    /// can tell: some live person has run the surrender's tick. While the
    /// slot's drop round runs its `kept`, and so that tick, is not known
    /// yet (#491).
    fn surrendered(&self, slot: u8) -> bool {
        // design: net (#491)
        self.surrendered[usize::from(slot)]
            || (self.conns[usize::from(slot)].is_none()
                && !self.rounds.iter().any(|r| r.slot == slot)
                && self.max_ran > self.surrender_at(slot))
    }

    /// The rejoining connection, while there is one.
    fn catching(&self) -> Option<ConnId> {
        self.rejoin.as_ref().and_then(|r| r.conn)
    }
    fn slot_of(&self, conn: ConnId) -> Option<u8> {
        self.conns
            .iter()
            .position(|c| *c == Some(conn))
            .map(|s| s as u8)
    }

    fn live(&self) -> impl Iterator<Item = (u8, ConnId)> + '_ {
        self.conns
            .iter()
            .enumerate()
            .filter_map(|(s, c)| c.map(|c| (s as u8, c)))
    }
}

#[derive(Clone, Debug)]
struct Entry {
    room: Room,
    game: Option<Game>,
}

/// The relay's state.
pub struct Hub {
    limits: Limits,
    entropy: Box<dyn Entropy>,
    conns: BTreeMap<ConnId, Conn>,
    rooms: BTreeMap<RoomId, Entry>,
    next: ConnId,
    /// The number of the latest ask to serve a rejoin (#490).
    serves: u32,
    stats: Stats,
    out: Vec<Out>,
}

/// Tries at a fresh room code before the hub gives up (a collision of 40
/// random bits among a few hundred rooms is rare already).
// nocite: our own netcode
const CODE_TRIES: usize = 16;

/// One message in the rate bucket, which counts thousandths of a message.
// nocite: our own netcode
const ONE: u64 = 1000;

/// A WebSocket close reason holds at most 123 bytes; reasons are kept
/// shorter, cut at a character boundary.
// nocite: the WebSocket protocol (RFC 6455, 125-byte control frames)
pub const MAX_REASON: usize = 123;

/// Bounded Hub settlement timeout from the first valid co-op mission terminal
/// report (`#631` R5).
// nocite: design #631 120-second mission terminal rendezvous timeout
pub const MISSION_DECISION_TIMEOUT_MS: u64 = 120_000;

/// Maximum UTF-8 bytes of a sanitized mission abort/failure reason.
// nocite: design #631 bounded mission failure reason length
const MAX_MISSION_REASON_BYTES: usize = 128;

/// Maximum completed simulation tick accepted in a mission terminal report.
// nocite: design #631 bounded mission completed tick count
const MAX_MISSION_TICKS: i32 = 100_000_000;

/// A lockstep message of the relay's own.
fn relay_message(body: Body) -> Vec<u8> {
    wire::encode(&Envelope { from: RELAY, body })
}

fn clean_mission_reason(text: &str) -> String {
    let s: String = text
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_MISSION_REASON_BYTES * 2)
        .collect();
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return "mission aborted".into();
    }
    let mut end = trimmed.len().min(MAX_MISSION_REASON_BYTES);
    while !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    trimmed[..end].to_owned()
}

/// Whether every readmission marker in `slot`'s frames is one the hub
/// asked that peer for, in one frame (N5); a new one is recorded as the
/// rejoin's. Campaign mission rooms additionally enforce `!live_admission_closed`
/// and `frame < frozen_surrender_at`, while preserving exact retransmissions of
/// previously accepted markers (`#631` R4 P1).
fn markers_allowed(g: &mut Game, slot: u8, first: u32, resumes: &RelayResumes) -> bool {
    for (i, target) in resumes.iter() {
        let n = first.saturating_add(i);
        if g.markers
            .iter()
            .any(|m| m.from == slot && m.frame == n && m.slot == target)
        {
            continue;
        }
        if let Some(mg) = &g.mission {
            let target_idx = usize::from(target);
            if target_idx >= mg.live_admission_closed.len() || mg.live_admission_closed[target_idx]
            {
                return false;
            }
            let surrender_at = g.surrender_at(target);
            match g.rejoin.as_mut() {
                Some(r)
                    if r.asked
                        && r.donor == slot
                        && r.slot == target
                        && r.marker.is_none()
                        && n < surrender_at =>
                {
                    r.marker = Some(n);
                    g.markers.push(Marker {
                        from: slot,
                        frame: n,
                        slot: target,
                    });
                }
                _ => return false,
            }
        } else {
            match g.rejoin.as_mut() {
                Some(r) if r.asked && r.donor == slot && r.slot == target && r.marker.is_none() => {
                    r.marker = Some(n);
                    g.markers.push(Marker {
                        from: slot,
                        frame: n,
                        slot: target,
                    });
                }
                _ => return false,
            }
        }
    }
    true
}

fn short(reason: &str) -> String {
    let mut end = reason.len().min(MAX_REASON);
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    reason[..end].to_owned()
}

impl Hub {
    /// A hub with these limits and this source of host randomness.
    pub fn new(limits: Limits, entropy: Box<dyn Entropy>) -> Self {
        Self {
            limits,
            entropy,
            conns: BTreeMap::new(),
            rooms: BTreeMap::new(),
            next: 1,
            serves: 0,
            stats: Stats::default(),
            out: Vec::new(),
        }
    }

    /// A room for a loosely typed lobby code, if it exists.
    fn typed_room(&self, typed: &str) -> Option<RoomId> {
        let id = RoomId::from_code(&normalise_code(typed)?)?;
        self.rooms.contains_key(&id).then_some(id)
    }

    /// The limits.
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// What the hub counted.
    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Open connections.
    pub fn connections(&self) -> usize {
        self.conns.len()
    }

    /// Rooms whose game has begun.
    pub fn games(&self) -> usize {
        self.rooms.values().filter(|e| e.room.playing()).count()
    }

    /// Rooms.
    pub fn rooms(&self) -> usize {
        self.rooms.len()
    }

    /// The codes of the rooms, in order.
    pub fn codes(&self) -> Vec<String> {
        self.rooms
            .values()
            .map(|e| e.room.code().to_owned())
            .collect()
    }

    /// The room `code`.
    pub fn room(&self, code: &str) -> Option<&Room> {
        self.rooms.get(&RoomId::from_code(code)?).map(|e| &e.room)
    }

    /// The number of `slot`'s frames forwarded to everyone in room `code`'s
    /// game (what a drop of that slot reports as `kept`).
    pub fn kept(&self, code: &str, slot: u8) -> Option<u32> {
        let g = self.rooms.get(&RoomId::from_code(code)?)?.game.as_ref()?;
        g.kept.get(usize::from(slot)).copied()
    }

    /// Takes what the server should do, oldest first.
    pub fn take_out(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }

    /// Swaps the next batch into an empty dispatch buffer. A kick while
    /// dispatching can queue more work. The final empty poll leaves the
    /// larger allocation here for the next event, even after an idle tick.
    pub fn drain_out(&mut self, into: &mut Vec<Out>) -> bool {
        debug_assert!(into.is_empty());
        if !self.out.is_empty() || into.capacity() > self.out.capacity() {
            std::mem::swap(&mut self.out, into);
        }
        !into.is_empty()
    }

    /// A new connection at `now_ms`; `None` at the connection limit (the
    /// server then closes the socket).
    pub fn connect(&mut self, now_ms: u64) -> Option<ConnId> {
        if self.conns.len() >= self.limits.max_connections {
            self.stats.refused_connections += 1;
            return None;
        }
        let id = self.next;
        self.next += 1;
        self.conns.insert(
            id,
            Conn {
                fetch: None,
                last_heard: now_ms,
                last_sent: now_ms,
                idle_since: Some(now_ms),
                tokens: u64::from(self.limits.burst) * ONE,
                refilled: now_ms,
                room: None,
                refusals: 0,
                chat_tokens: u64::from(self.limits.chat_burst) * self.limits.chat_every_ms,
                chat_refilled: now_ms,
                signal_tokens: u64::from(self.limits.signal_burst) * self.limits.signal_every_ms,
                signal_refilled: now_ms,
            },
        );
        Some(id)
    }

    /// Something came from `conn` that is not a message (a keepalive's
    /// answer, or a ping of its own). It costs what a message costs, so
    /// a flood of them is closed like one (#495). design: net (#495)
    pub fn heard(&mut self, now_ms: u64, conn: ConnId) {
        let rate = u64::from(self.limits.rate);
        let cap = u64::from(self.limits.burst) * ONE;
        let Some(c) = self.conns.get_mut(&conn) else {
            return;
        };
        if !c.mark_heard_and_spend(now_ms, rate, cap) {
            self.stats.closed_rate += 1;
            self.close(now_ms, conn, "too many messages");
        }
    }

    /// `conn`'s socket closed (or failed): it leaves its room, or is
    /// dropped from its game.
    pub fn closed(&mut self, now_ms: u64, conn: ConnId) {
        self.forget(now_ms, conn);
    }

    /// Closes `conn` with `reason`, as for a broken limit (the server's own
    /// reasons, such as a queue that does not drain).
    pub fn kick(&mut self, now_ms: u64, conn: ConnId, reason: &str) {
        self.close(now_ms, conn, reason);
    }

    /// `conn` sent a message above [`Limits::max_message`] that the
    /// server did not read whole: it is closed.
    pub fn too_large(&mut self, now_ms: u64, conn: ConnId) {
        if self.conns.contains_key(&conn) {
            self.stats.closed_size += 1;
            self.close(now_ms, conn, "message too large");
        }
    }

    /// `conn` sent a text message. Ours are binary, whatever the bytes
    /// would read as: it is closed (#497). design: net (#497)
    pub fn text(&mut self, now_ms: u64, conn: ConnId) {
        if self.conns.contains_key(&conn) {
            self.stats.closed_unreadable += 1;
            self.close(now_ms, conn, "not a Glasnost message");
        }
    }

    fn send(&mut self, now_ms: u64, to: ConnId, bytes: impl Into<Bytes>) {
        if let Some(c) = self.conns.get_mut(&to) {
            let bytes = bytes.into();
            c.last_sent = now_ms;
            self.stats.messages_out += 1;
            self.stats.bytes_out += bytes.len() as u64;
            self.out.push(Out::Send { to, bytes });
        }
    }

    fn send_lobby(&mut self, now_ms: u64, to: ConnId, msg: &FromRelay) {
        if matches!(msg, FromRelay::Refused(_)) {
            self.stats.refusals += 1;
        }
        self.send(now_ms, to, lobby::wire::encode(msg));
    }

    fn close(&mut self, now_ms: u64, conn: ConnId, reason: &str) {
        if !self.conns.contains_key(&conn) {
            return;
        }
        let reason = short(reason);
        self.send_lobby(now_ms, conn, &FromRelay::Closing(reason.clone()));
        self.forget(now_ms, conn);
        self.out.push(Out::Close { to: conn, reason });
    }

    /// Removes `conn` and takes it out of its room or game.
    fn forget(&mut self, now_ms: u64, conn: ConnId) {
        self.cancel_fetch(now_ms, conn);
        let Some(c) = self.conns.remove(&conn) else {
            return;
        };
        if let Some(room) = c.room {
            self.leave_room(now_ms, conn, room);
        }
    }

    /// `conn` leaves `room`: a drop when its game has begun.
    fn leave_room(&mut self, now_ms: u64, conn: ConnId, room: RoomId) {
        let Some(e) = self.rooms.get_mut(&room) else {
            return;
        };
        if let Some(g) = e.game.as_mut() {
            let mut sends = Vec::new();
            let mut closes = Vec::new();
            if let Some(r) = g.rejoin.as_mut().filter(|r| r.conn == Some(conn)) {
                // The rejoining connection goes. Once the serving peer was
                // asked to readmit it, its marker may be on the way: it is
                // let through, and the slot drops again at its frame.
                e.room.leave(conn);
                if r.asked {
                    r.conn = None;
                } else {
                    sends.push((
                        r.donor_conn,
                        relay_message(Body::Serve {
                            slot: r.slot,
                            on: false,
                        }),
                    ));
                    g.rejoin = None;
                }
            } else if let Some(slot) = g.slot_of(conn) {
                g.conns[usize::from(slot)] = None;
                let kept = g.kept[usize::from(slot)];
                e.room.leave(conn);
                // It answers no round now (N7).
                for r in &mut g.rounds {
                    r.waiting.remove(&slot);
                }
                let peers: BTreeMap<u8, u32> = g
                    .live()
                    .filter(|&(s, _)| g.signalled.contains(&(s.min(slot), s.max(slot))))
                    .map(|(s, _)| (s, 0))
                    .collect();
                g.signalled.retain(|&(a, b)| a != slot && b != slot);
                if peers.is_empty() {
                    g.freeze_drop(slot);
                    let bytes = relay_message(Body::Dropped { slot, kept });
                    self.stats.drops += 1;
                    for t in g.live().map(|(_, c)| c).chain(g.catching()) {
                        sends.push((t, bytes.clone()));
                    }
                } else {
                    // Its direct peers may hold frames the hub never saw:
                    // they are asked first (N7).
                    let ask = relay_message(Body::Closing {
                        slot,
                        forwarded: kept,
                    });
                    for &s in peers.keys() {
                        if let Some(c) = g.conns[usize::from(s)] {
                            sends.push((c, ask.clone()));
                        }
                    }
                    self.stats.rounds += 1;
                    g.rounds.push(Round {
                        slot,
                        forwarded: kept,
                        waiting: peers,
                        merged: Vec::new(),
                        deadline: now_ms.saturating_add(self.limits.answer_ms),
                    });
                }
                if g.rejoin.as_ref().is_some_and(|r| r.donor == slot) {
                    // The serving peer went before the readmission: that
                    // rejoin cannot finish.
                    let r = g.rejoin.take().expect("a rejoin");
                    closes.extend(r.conn.map(|c| {
                        (
                            c,
                            "the player sending you the game left; reconnect to try again",
                        )
                    }));
                }
            } else if let Some(slot) = g.mission.as_mut().and_then(|mg| mg.terminal_slot_of(conn)) {
                if let Some(mg) = g.mission.as_mut() {
                    mg.terminal_conns[usize::from(slot)] = None;
                }
                e.room.leave(conn);
            } else {
                // A connection whose rejoin already ended (its serving peer
                // left, its game was too large, its house surrendered): it
                // gives back its seat (#486). design: net (#486)
                e.room.leave(conn);
            }
            let empty = g.live().next().is_none();
            if empty {
                closes.extend(g.catching().map(|c| (c, "everyone else left the game")));
                if let Some(mg) = &g.mission {
                    closes.extend(
                        mg.terminal_conns
                            .iter()
                            .flatten()
                            .copied()
                            .map(|c| (c, "everyone else left the game")),
                    );
                }
                self.rooms.remove(&room);
            }
            for (t, b) in sends {
                self.send(now_ms, t, b);
            }
            for (c, why) in closes {
                self.close(now_ms, c, why);
            }
            if !empty {
                self.finish_rounds(now_ms, room, false);
            }
            return;
        }
        e.room.leave(conn);
        if e.room.is_empty() {
            self.rooms.remove(&room);
        } else {
            self.broadcast(now_ms, room);
        }
    }

    /// Sends every member of `room` its view.
    fn broadcast(&mut self, now_ms: u64, room: RoomId) {
        let Some(e) = self.rooms.get(&room) else {
            return;
        };
        let views: Vec<(ConnId, FromRelay)> = e
            .room
            .members()
            .map(|m| (m, FromRelay::Room(e.room.view(m))))
            .collect();
        for (m, v) in views {
            self.send_lobby(now_ms, m, &v);
        }
    }

    fn refuse(&mut self, now_ms: u64, conn: ConnId, why: Refusal) {
        self.send_lobby(now_ms, conn, &FromRelay::Refused(why));
        // A request can discover the surrender before expire_fetches
        // does. End the transfer here so we only report it once.
        if why == Refusal::Surrendered {
            self.cancel_fetch(now_ms, conn);
        }
        let Some(c) = self.conns.get_mut(&conn) else {
            return;
        };
        c.refusals += 1;
        if c.refusals > self.limits.max_refusals {
            self.stats.closed_refusals += 1;
            self.close(now_ms, conn, "too many refused requests");
        }
    }

    /// Takes one chat line's worth from `conn`'s chat bucket; false when it
    /// is too low.
    fn spend_chat(&mut self, now_ms: u64, conn: ConnId) -> bool {
        let cost = self.limits.chat_every_ms;
        let cap = u64::from(self.limits.chat_burst) * cost;
        let Some(c) = self.conns.get_mut(&conn) else {
            return false;
        };
        let ms = now_ms.saturating_sub(c.chat_refilled);
        c.chat_refilled = c.chat_refilled.max(now_ms);
        c.chat_tokens = c.chat_tokens.saturating_add(ms).min(cap);
        if c.chat_tokens < cost {
            return false;
        }
        c.chat_tokens -= cost;
        true
    }

    /// A chat line from `conn`: to every member of its room, the sender
    /// too, before or during the game. Lines too fast are refused without
    /// counting against the refusal limit.
    fn on_chat(&mut self, now_ms: u64, conn: ConnId, room: Option<RoomId>, text: &str) {
        let Some(room) = room else {
            return self.refuse(now_ms, conn, Refusal::NotInRoom);
        };
        let Some(text) = lobby::clean_chat(text) else {
            return self.refuse(now_ms, conn, Refusal::Bad(Value::Text));
        };
        if !self.spend_chat(now_ms, conn) {
            self.stats.chats_too_fast += 1;
            return self.send_lobby(now_ms, conn, &FromRelay::Refused(Refusal::ChatTooFast));
        }
        let Some(e) = self.rooms.get(&room) else {
            return;
        };
        let line = FromRelay::Chat(ChatLine {
            from: conn,
            row: e.room.row_of(conn).unwrap_or(0),
            name: e.room.name_of(conn).unwrap_or_default().to_owned(),
            text,
        });
        let to: Vec<ConnId> = e.room.members().collect();
        let bytes = Bytes::from(lobby::wire::encode(&line));
        self.stats.chats += 1;
        for t in to {
            self.send(now_ms, t, bytes.clone());
        }
    }

    /// Bytes from `conn` at `now_ms`: one WebSocket message.
    pub fn receive(&mut self, now_ms: u64, conn: ConnId, bytes: &[u8]) {
        self.receive_inner(now_ms, conn, Incoming::Slice(bytes));
    }

    /// Owned WebSocket message bytes from `conn` at `now_ms`, forwarded
    /// zero-copy to every recipient.
    pub fn receive_bytes(&mut self, now_ms: u64, conn: ConnId, bytes: Bytes) {
        self.receive_inner(now_ms, conn, Incoming::Owned(bytes));
    }

    fn receive_inner(&mut self, now_ms: u64, conn: ConnId, bytes: Incoming<'_>) {
        let rate = u64::from(self.limits.rate);
        let cap = u64::from(self.limits.burst) * ONE;
        let len = bytes.as_slice().len();
        let (spent, room) = {
            let Some(c) = self.conns.get_mut(&conn) else {
                return;
            };
            self.stats.messages_in += 1;
            self.stats.bytes_in += len as u64;
            if c.mark_heard_and_spend(now_ms, rate, cap) {
                (true, c.room)
            } else {
                (false, None)
            }
        };
        if !spent {
            self.stats.closed_rate += 1;
            self.close(now_ms, conn, "too many messages");
            return;
        }
        if len > self.limits.max_message {
            self.stats.closed_size += 1;
            self.close(now_ms, conn, "message too large");
            return;
        }
        let raw = bytes.as_slice();
        if lobby::wire::is_lobby(raw) {
            match lobby::wire::decode::<ToRelay>(raw) {
                Ok(msg) => self.on_lobby(now_ms, conn, room, msg),
                Err(lobby::wire::Error::Version(_)) => {
                    self.send_lobby(
                        now_ms,
                        conn,
                        &FromRelay::Refused(Refusal::Mismatch(Field::Protocol)),
                    );
                    self.stats.closed_unreadable += 1;
                    self.close(now_ms, conn, "another protocol version");
                }
                Err(e) => {
                    self.stats.closed_unreadable += 1;
                    self.close(now_ms, conn, &format!("unreadable lobby message: {e}"));
                }
            }
        } else if raw.get(..2) == Some(&GAME_MAGIC[..]) {
            self.on_game(now_ms, conn, room, bytes);
        } else {
            self.stats.closed_unreadable += 1;
            self.close(now_ms, conn, "not a Glasnost message");
        }
    }

    fn on_game(&mut self, now_ms: u64, conn: ConnId, room: Option<RoomId>, bytes: Incoming<'_>) {
        let msg = match wire::inspect_for_relay(bytes.as_slice()) {
            Ok(msg) => msg,
            Err(WireError::Version { .. }) => {
                self.stats.closed_unreadable += 1;
                self.close(now_ms, conn, "another protocol version");
                return;
            }
            Err(e) => {
                self.stats.closed_unreadable += 1;
                self.close(now_ms, conn, &format!("unreadable game message: {e}"));
                return;
            }
        };
        let Some(room) = room else {
            self.stats.outside_game += 1;
            return;
        };
        let Some(game) = self.rooms.get_mut(&room).and_then(|e| e.game.as_mut()) else {
            self.stats.outside_game += 1;
            return;
        };
        if let Some(r) = game.rejoin.as_ref().filter(|r| r.conn == Some(conn)) {
            // The rejoining peer's acknowledgements, for the serving peer
            // only; it makes no frame before it is readmitted.
            if msg.from != r.slot {
                self.stats.forged_senders += 1;
                return;
            }
            // Frames from it would be kept by the serving peer for after the
            // readmission, unseen by every other peer (#485): only its
            // acknowledgements go. design: net (#485)
            if !matches!(msg.body, RelayBody::Frames { frame_count: 0, .. }) {
                self.stats.forged_rejoins += 1;
                return;
            }
            let to = r.donor_conn;
            self.stats.forwarded += 1;
            self.send(now_ms, to, bytes.into_bytes());
            return;
        }
        let Some(slot) = game.slot_of(conn) else {
            self.stats.outside_game += 1;
            return;
        };
        if msg.from != slot {
            self.stats.forged_senders += 1;
            return;
        }
        match msg.body {
            RelayBody::Dropped | RelayBody::Closing => {
                self.stats.forged_drops += 1;
                return;
            }
            RelayBody::Serve | RelayBody::Resume => {
                self.stats.forged_rejoins += 1;
                return;
            }
            RelayBody::Held {
                slot: of,
                first,
                frames,
                last,
            } => {
                let cap = crate::session::lead(&game.started.begin.params);
                let taken = game.rounds.iter_mut().find(|r| r.slot == of).and_then(|r| {
                    let n = r.waiting.get_mut(&slot)?;
                    let at = r.forwarded.saturating_add(*n);
                    let len = frames.len() as u32;
                    let ok = first == at
                        && n.saturating_add(len) <= cap
                        && frames.iter().all(|f| f.resume.is_none());
                    if !ok {
                        // That answer ends here.
                        r.waiting.remove(&slot);
                        return Some(false);
                    }
                    for (i, f) in frames.into_iter().enumerate() {
                        let k = (*n as usize) + i;
                        if k == r.merged.len() {
                            r.merged.push(f);
                        }
                    }
                    *n = n.saturating_add(len);
                    if last {
                        r.waiting.remove(&slot);
                    }
                    Some(true)
                });
                match taken {
                    Some(true) => self.stats.held_parts += 1,
                    _ => self.stats.held_refused += 1,
                }
                self.finish_rounds(now_ms, room, false);
                return;
            }
            RelayBody::Frames {
                ran,
                first,
                frame_count,
                resumes,
            } => {
                if !markers_allowed(game, slot, first, &resumes) {
                    self.stats.forged_rejoins += 1;
                    self.close(now_ms, conn, "a readmission marker nobody asked for");
                    return;
                }
                if !game.is_mission() {
                    game.markers.retain(|m| m.from != slot || m.frame >= first);
                }
                // With no other live person, every frame of the slot is
                // held by everyone, so a gap counts too: a lone peer sends
                // none of the frames nobody needs (its first is its next
                // frame), and a rejoining peer has the frames below the
                // serving peer's first in the game it is sent. Our own
                // netcode (the M9 exit run).
                //
                // `kept` is not capped by the other peers' frontiers: a
                // peer that hears another on a direct link runs, and makes
                // frames, past that peer's relay frontier, and a capped
                // `kept` would stop counting frames everyone holds and ran
                // (#459).
                let alone = game.live().all(|(s, _)| s == slot);
                let k = &mut game.kept[usize::from(slot)];
                if first <= *k || alone {
                    *k = (*k).max(first.saturating_add(frame_count as u32));
                }
                // A forged `ran` must not mark dropped slots surrendered
                // early (#459). A peer has run no tick it lacks its own
                // frame of, nor one it lacks another live peer's frame of:
                // that frame came through the hub, or on a direct link at
                // most a lead past the relay frontier (N7).
                let ran_cap = game.ran_cap_for(slot);
                game.max_ran = game.max_ran.max(ran.min(ran_cap));
                // design: net (#487)
                if let Some(r) = game.rejoin.as_mut().filter(|r| r.donor == slot) {
                    r.donor_ran = r.donor_ran.max(ran);
                }
            }
            RelayBody::Start => {}
        }
        // A live sender occupies one of the lobby's MAX_SLOTS rows.
        // At most MAX_SLOTS - 1 other live peers and one rejoining
        // connection receive the packet, in that order.
        let mut recipients = [0; MAX_SLOTS];
        let mut count = 0;
        for to in game
            .live()
            .filter_map(|(s, c)| (s != slot).then_some(c))
            .chain(game.catching())
        {
            recipients[count] = to;
            count += 1;
        }
        // With no rejoin under way (and no mission terminal-only conns to
        // check against surrender) a forward changes nothing after it.
        // design: perf (#566)
        let check_after = game.rejoin.is_some()
            || game
                .mission
                .as_ref()
                .is_some_and(|mg| mg.terminal_conns.iter().any(Option::is_some));
        self.stats.forwarded += 1;
        if let Some((&last, rest)) = recipients[..count].split_last() {
            // Zero-copy on receive_bytes, one shared copy on receive.
            let shared = bytes.into_bytes();
            for &to in rest {
                self.send(now_ms, to, shared.clone());
            }
            self.send(now_ms, last, shared);
        }
        if check_after {
            self.after_forward(now_ms, room);
        }
    }

    /// After a forward in `room`'s game: a readmission marker now held by
    /// everyone takes effect, and a rejoin whose house has surrendered
    /// meanwhile ends.
    fn after_forward(&mut self, now_ms: u64, room: RoomId) {
        let Some(g) = self.rooms.get_mut(&room).and_then(|e| e.game.as_mut()) else {
            return;
        };
        let mut sends = Vec::new();
        let mut closes: Vec<(ConnId, &'static str)> = Vec::new();
        let mut held_after_promote: Option<(Option<ConnId>, u8, MissionReport, bool)> = None;
        let mut failure_broadcast: Option<(MissionDecision, Vec<ConnId>)> = None;
        let mut rejoin_surrendered = false;
        let mut extra_failure_recipient: Option<ConnId> = None;
        let mut fallback_failure_digest: Option<[u8; 32]> = None;

        if let Some(r) = g.rejoin.clone() {
            let s = usize::from(r.slot);
            if let Some(n) = r.marker {
                g.rejoin = None;
                if n >= g.surrender_at(r.slot) {
                    // Too late: every peer surrenders the house before its tick
                    // and lets the marker go.
                    g.surrendered[s] = true;
                    rejoin_surrendered = true;
                    extra_failure_recipient = r.conn;
                    if let Some(c) = r.conn {
                        closes.push((
                            c,
                            "too late: the grace period ran out and your house surrendered",
                        ));
                    }
                } else {
                    let gap = u32::from(g.started.begin.params.max_delay) + 1; // nocite: our own netcode (as `Session`'s readmission)
                    let from = n.saturating_add(gap).max(g.kept[s]);
                    g.kept[s] = from;
                    match r.conn {
                        Some(c) => {
                            g.conns[s] = Some(c);
                            g.clear_drop(r.slot);
                            self.stats.readmitted += 1;
                            if let Some(report) = r.held_terminal_report {
                                held_after_promote = Some((Some(c), r.slot, report, true));
                            }
                        }
                        None => {
                            g.freeze_drop(r.slot);
                            let bytes = relay_message(Body::Dropped {
                                slot: r.slot,
                                kept: from,
                            });
                            self.stats.drops += 1;
                            sends.extend(g.live().map(|(_, c)| (c, bytes.clone())));
                            let expired = g.surrendered(r.slot)
                                || r.held_terminal_report
                                    .is_some_and(|rep| rep.ran > g.surrender_at(r.slot));
                            if expired {
                                g.surrendered[s] = true;
                                rejoin_surrendered = true;
                                fallback_failure_digest =
                                    r.held_terminal_report.map(|rep| rep.match_digest);
                            } else if let Some(report) = r.held_terminal_report {
                                held_after_promote = Some((None, r.slot, report, false));
                            }
                        }
                    }
                }
            } else if g.surrendered(r.slot)
                // An asked serving peer's marker may be on the way: it decides,
                // unless that peer ran past the surrender without making it
                // (#487). design: net (#487)
                && (!r.asked || r.donor_ran > g.surrender_at(r.slot))
            {
                g.rejoin = None;
                g.surrendered[s] = true;
                rejoin_surrendered = true;
                extra_failure_recipient = r.conn;
                sends.push((
                    r.donor_conn,
                    relay_message(Body::Serve {
                        slot: r.slot,
                        on: false,
                    }),
                ));
                if let Some(c) = r.conn {
                    closes.push((
                        c,
                        "too late: the grace period ran out and your house surrendered",
                    ));
                }
            }
        }

        // Check dropped mission slots retained as terminal-only connections if
        // verified `ran > S` has now elapsed while still dropped (`#631` R4 P1).
        let surrendered_slots: Vec<u8> = if let Some(mg) = &g.mission {
            mg.terminal_conns
                .iter()
                .enumerate()
                .filter_map(|(i, c)| {
                    let s = i as u8;
                    (c.is_some() && g.conns[i].is_none() && g.surrendered(s)).then_some(s)
                })
                .collect()
        } else {
            Vec::new()
        };
        if rejoin_surrendered || !surrendered_slots.is_empty() {
            for &s in &surrendered_slots {
                g.surrendered[usize::from(s)] = true;
            }
            let mut latched_decision = None;
            if let Some(mg) = g.mission.as_mut()
                && mg.decision.is_none()
            {
                mg.aborted.get_or_insert_with(|| {
                    "a dropped player's grace period expired before completion".into()
                });
                let decision = MissionDecision {
                    instance: mg.instance,
                    content: mg.content,
                    seed: mg.seed,
                    match_digest: mg
                        .match_digest
                        .or(fallback_failure_digest)
                        .unwrap_or([0; 32]),
                    agreed: None,
                    reason: mg.aborted.clone(),
                };
                mg.decision = Some(decision.clone());
                mg.deadline = None;
                latched_decision = Some(decision);
            }
            if let Some(decision) = latched_decision {
                let mut recipients = g.mission_recipients();
                if let Some(c) = extra_failure_recipient
                    && !recipients.contains(&c)
                {
                    recipients.push(c);
                }
                failure_broadcast = Some((decision, recipients));
            }
            if let Some(mg) = g.mission.as_mut() {
                for s in surrendered_slots {
                    if let Some(c) = mg.terminal_conns[usize::from(s)].take() {
                        closes.push((
                            c,
                            "too late: the grace period ran out and your house surrendered",
                        ));
                    }
                }
            }
        }

        for (t, b) in sends {
            self.send(now_ms, t, b);
        }
        if let Some((decision, recipients)) = failure_broadcast {
            self.broadcast_mission_decision(now_ms, &recipients, &decision);
        }
        for (c, why) in closes {
            self.close(now_ms, c, why);
        }
        if let Some((c, slot, report, is_live)) = held_after_promote {
            self.record_mission_vote(now_ms, room, c, slot, report, is_live);
        }
    }

    fn on_lobby(&mut self, now_ms: u64, conn: ConnId, in_room: Option<RoomId>, msg: ToRelay) {
        match msg {
            ToRelay::Fetch {
                code,
                id,
                offset,
                resume,
            } => {
                if let Err(why) = self.fetch(now_ms, conn, &code, id, offset, resume) {
                    self.refuse(now_ms, conn, why);
                }
            }
            ToRelay::Supply { to, chunk } => self.supply(now_ms, conn, to, chunk),
            ToRelay::Create { .. } => {
                if in_room.is_some() {
                    return self.refuse(now_ms, conn, Refusal::InRoom);
                }
                if self.rooms.len() >= self.limits.max_rooms {
                    return self.refuse(now_ms, conn, Refusal::TooManyRooms);
                }
                let Some((id, code)) = self.fresh_code() else {
                    return self.refuse(now_ms, conn, Refusal::TooManyRooms);
                };
                match Room::create(code, conn, &msg) {
                    Ok(room) => {
                        self.rooms.insert(id, Entry { room, game: None });
                        self.enter(now_ms, conn, id);
                        self.broadcast(now_ms, id);
                    }
                    Err(r) => self.refuse(now_ms, conn, r),
                }
            }
            ToRelay::Peek { ref code } => match normalise_code(code).and_then(|c| self.room(&c)) {
                Some(room) => {
                    let info = FromRelay::Info(room.info());
                    self.send_lobby(now_ms, conn, &info);
                }
                None => self.refuse(now_ms, conn, Refusal::NoRoom),
            },
            ToRelay::Join { ref code, .. } => {
                if in_room.is_some() {
                    return self.refuse(now_ms, conn, Refusal::InRoom);
                }
                let Some(id) = self.typed_room(code) else {
                    return self.refuse(now_ms, conn, Refusal::NoRoom);
                };
                let e = self.rooms.get_mut(&id).expect("the room exists");
                match e.room.join(conn, &msg) {
                    Ok(_) => {
                        self.enter(now_ms, conn, id);
                        self.broadcast(now_ms, id);
                    }
                    Err(r) => self.refuse(now_ms, conn, r),
                }
            }
            ToRelay::Leave => {
                let Some(id) = in_room else {
                    return self.refuse(now_ms, conn, Refusal::NotInRoom);
                };
                if let Some(c) = self.conns.get_mut(&conn) {
                    c.room = None;
                    c.idle_since = Some(now_ms);
                }
                self.leave_room(now_ms, conn, id);
            }
            ToRelay::Edit(ref edit) => {
                let Some(id) = in_room else {
                    return self.refuse(now_ms, conn, Refusal::NotInRoom);
                };
                let e = self.rooms.get_mut(&id).expect("the room exists");
                match e.room.edit(conn, edit) {
                    Ok(()) => self.broadcast(now_ms, id),
                    Err(r) => self.refuse(now_ms, conn, r),
                }
            }
            ToRelay::Ready {
                ready,
                map_hash,
                seat_revision,
            } => {
                let Some(id) = in_room else {
                    return self.refuse(now_ms, conn, Refusal::NotInRoom);
                };
                let e = self.rooms.get_mut(&id).expect("the room exists");
                match e.room.set_ready(conn, ready, &map_hash, seat_revision) {
                    Ok(()) => self.broadcast(now_ms, id),
                    Err(r) => self.refuse(now_ms, conn, r),
                }
            }
            ToRelay::Chat { text } => self.on_chat(now_ms, conn, in_room, &text),
            ToRelay::Start { seat_revision } => {
                let Some(id) = in_room else {
                    return self.refuse(now_ms, conn, Refusal::NotInRoom);
                };
                let mut seed = [0u8; 4];
                self.entropy.fill(&mut seed);
                let mut params = self.limits.params;
                let e = self.rooms.get_mut(&id).expect("the room exists");
                let period = net_period_ms(e.room.starting_speed()).max(1) as u64;
                params.grace_ticks =
                    (self.limits.grace_ms / period).min(u64::from(u32::MAX)) as u32;
                match e
                    .room
                    .start(conn, u32::from_le_bytes(seed), params, seat_revision)
                {
                    Ok(started) => self.begin(now_ms, id, started),
                    Err(r) => self.refuse(now_ms, conn, r),
                }
            }
            ToRelay::Rejoin {
                content,
                code,
                slot,
                ticket,
                build,
                rules_hash,
                mission,
            } => {
                if in_room.is_some() {
                    return self.refuse(now_ms, conn, Refusal::InRoom);
                }
                let Some(id) = self.typed_room(&code) else {
                    return self.refuse(now_ms, conn, Refusal::NoRoom);
                };
                if content != self.rooms[&id].room.offer().map(|o| o.id) {
                    return self.refuse(now_ms, conn, Refusal::Mismatch(Field::Content));
                }
                self.rejoin(
                    now_ms,
                    conn,
                    id,
                    slot,
                    &ticket,
                    &build,
                    &rules_hash,
                    mission,
                );
            }
            ToRelay::Snapshot(part) => self.on_snapshot(now_ms, conn, in_room, &part),
            ToRelay::CaughtUp => {
                let Some(g) = in_room
                    .and_then(|id| self.rooms.get_mut(&id))
                    .and_then(|e| e.game.as_mut())
                else {
                    return;
                };
                let Some(r) = g
                    .rejoin
                    .as_ref()
                    .filter(|r| r.conn == Some(conn) && !r.asked)
                else {
                    return;
                };
                let (donor_conn, slot, serve) = (r.donor_conn, r.slot, r.serve);
                if g.is_mission() {
                    if g.surrendered(slot) {
                        return;
                    }
                    let closed = g
                        .mission
                        .as_ref()
                        .is_some_and(|mg| mg.live_admission_closed[usize::from(slot)]);
                    if closed {
                        // Live readmission is closed for this drop; preserve
                        // snapshot, frame, and vote service without asking.
                        return;
                    }
                    let surrender_at = g.surrender_at(slot);
                    let instance = g.mission.as_ref().expect("mission").instance;
                    g.rejoin.as_mut().expect("rejoin").asked = true;
                    self.send_lobby(
                        now_ms,
                        donor_conn,
                        &FromRelay::MissionReadmitAsk {
                            instance,
                            slot,
                            serve,
                            surrender_at,
                        },
                    );
                } else {
                    g.rejoin.as_mut().expect("rejoin").asked = true;
                    self.send(now_ms, donor_conn, relay_message(Body::Resume { slot }));
                }
            }
            ToRelay::Signal {
                to,
                attempt,
                signal,
            } => self.on_signal(now_ms, conn, in_room, to, attempt, &signal),
            ToRelay::Ping { stamp } => self.send_lobby(now_ms, conn, &FromRelay::Pong { stamp }),
            ToRelay::MissionResult(report) => {
                self.on_mission_result(now_ms, conn, in_room, report);
            }
            ToRelay::MissionAbort {
                instance,
                content,
                seed,
                reason,
            } => {
                self.on_mission_abort(now_ms, conn, in_room, instance, content, seed, &reason);
            }
            ToRelay::MissionNoMarker {
                instance,
                slot,
                serve,
                kind,
                frame,
            } => {
                self.on_mission_no_marker(
                    now_ms, conn, in_room, instance, slot, serve, kind, frame,
                );
            }
        }
    }

    fn broadcast_mission_decision(
        &mut self,
        now_ms: u64,
        recipients: &[ConnId],
        decision: &MissionDecision,
    ) {
        let bytes = Bytes::from(lobby::wire::encode(&FromRelay::MissionDecision(
            decision.clone(),
        )));
        for &to in recipients {
            self.send(now_ms, to, bytes.clone());
        }
    }

    fn expire_mission_deadline(&mut self, now_ms: u64, room: RoomId) {
        let expired = {
            let Some(g) = self.rooms.get_mut(&room).and_then(|e| e.game.as_mut()) else {
                return;
            };
            let Some(mg) = g.mission.as_mut() else {
                return;
            };
            if mg.decision.is_some() || mg.deadline.is_none_or(|d| now_ms < d) {
                return;
            }
            mg.aborted.get_or_insert_with(|| {
                "timed out waiting for all players to report mission result".into()
            });
            let decision = MissionDecision {
                instance: mg.instance,
                content: mg.content,
                seed: mg.seed,
                match_digest: mg.match_digest.unwrap_or([0; 32]),
                agreed: None,
                reason: mg.aborted.clone(),
            };
            mg.decision = Some(decision.clone());
            mg.deadline = None;
            (decision, g.mission_recipients())
        };
        self.broadcast_mission_decision(now_ms, &expired.1, &expired.0);
    }

    #[allow(clippy::too_many_arguments)]
    fn on_mission_no_marker(
        &mut self,
        now_ms: u64,
        conn: ConnId,
        in_room: Option<RoomId>,
        instance: [u8; 16],
        slot: u8,
        serve: u32,
        kind: NoMarkerKind,
        frame: u32,
    ) {
        let Some(room) = in_room else {
            return;
        };
        self.expire_mission_deadline(now_ms, room);
        let Some(g) = self.rooms.get_mut(&room).and_then(|e| e.game.as_mut()) else {
            return;
        };
        let Some(mg_instance) = g.mission.as_ref().map(|m| m.instance) else {
            return;
        };
        if instance != mg_instance {
            return;
        }
        let valid_ask = g.rejoin.as_ref().is_some_and(|r| {
            r.donor_conn == conn
                && g.slot_of(conn) == Some(r.donor)
                && r.slot == slot
                && r.serve == serve
                && r.asked
                && r.marker.is_none()
        });
        if !valid_ask {
            self.stats.forged_rejoins += 1;
            return;
        }
        let surrender_at = g.surrender_at(slot);
        match kind {
            NoMarkerKind::Horizon => {
                if frame < surrender_at {
                    self.stats.forged_rejoins += 1;
                    return;
                }
                self.confirm_mission_no_marker(now_ms, room);
            }
            NoMarkerKind::Terminal => {
                let donor = g.rejoin.as_ref().expect("rejoin").donor;
                let donor_reported = g
                    .mission
                    .as_ref()
                    .is_some_and(|mg| mg.terminal_reported[usize::from(donor)]);
                if donor_reported {
                    self.confirm_mission_no_marker(now_ms, room);
                } else if let Some(r) = g.rejoin.as_mut() {
                    r.pending_terminal_no_marker = Some(frame);
                }
            }
        }
    }

    fn confirm_mission_no_marker(&mut self, now_ms: u64, room: RoomId) {
        let mut serve_off: Option<(ConnId, u8)> = None;
        let mut failure_broadcast: Option<(MissionDecision, Vec<ConnId>)> = None;
        let mut close_surrendered: Option<ConnId> = None;
        let mut process_held: Option<(Option<ConnId>, u8, MissionReport)> = None;
        if let Some(g) = self.rooms.get_mut(&room).and_then(|e| e.game.as_mut())
            && let Some((slot, donor_conn, catching_conn)) = g
                .rejoin
                .as_ref()
                .filter(|r| r.asked && r.marker.is_none())
                .map(|r| (r.slot, r.donor_conn, r.conn))
        {
            let surrendered = g.surrendered(slot);
            let surrender_at = g.surrender_at(slot);
            let held = {
                let r = g.rejoin.as_mut().expect("rejoin");
                r.asked = false;
                r.pending_terminal_no_marker = None;
                r.held_terminal_report.take()
            };
            if let Some(mg) = g.mission.as_mut() {
                mg.live_admission_closed[usize::from(slot)] = true;
            }
            if let Some(catching_conn) = catching_conn {
                let expired = match held {
                    Some(report) => surrendered || report.ran > surrender_at,
                    None => surrendered,
                };
                if expired {
                    g.rejoin = None;
                    g.surrendered[usize::from(slot)] = true;
                    serve_off = Some((donor_conn, slot));
                    close_surrendered = Some(catching_conn);
                    let mut latched_decision = None;
                    if let Some(mg) = g.mission.as_mut()
                        && mg.decision.is_none()
                    {
                        mg.aborted.get_or_insert_with(|| {
                            "a dropped player's grace period expired before completion".into()
                        });
                        let decision = MissionDecision {
                            instance: mg.instance,
                            content: mg.content,
                            seed: mg.seed,
                            match_digest: mg
                                .match_digest
                                .or_else(|| held.map(|r| r.match_digest))
                                .unwrap_or([0; 32]),
                            agreed: None,
                            reason: mg.aborted.clone(),
                        };
                        mg.decision = Some(decision.clone());
                        mg.deadline = None;
                        latched_decision = Some(decision);
                    }
                    if let Some(decision) = latched_decision {
                        let mut recipients = g.mission_recipients();
                        if !recipients.contains(&catching_conn) {
                            recipients.push(catching_conn);
                        }
                        failure_broadcast = Some((decision, recipients));
                    }
                } else if let Some(report) = held {
                    g.rejoin = None;
                    serve_off = Some((donor_conn, slot));
                    if let Some(mg) = g.mission.as_mut() {
                        mg.terminal_conns[usize::from(slot)] = Some(catching_conn);
                    }
                    process_held = Some((Some(catching_conn), slot, report));
                }
            } else {
                g.rejoin = None;
                let expired = surrendered || held.is_some_and(|r| r.ran > surrender_at);
                if expired {
                    g.surrendered[usize::from(slot)] = true;
                    let mut latched_decision = None;
                    if let Some(mg) = g.mission.as_mut()
                        && mg.decision.is_none()
                    {
                        mg.aborted.get_or_insert_with(|| {
                            "a dropped player's grace period expired before completion".into()
                        });
                        let decision = MissionDecision {
                            instance: mg.instance,
                            content: mg.content,
                            seed: mg.seed,
                            match_digest: mg
                                .match_digest
                                .or_else(|| held.map(|r| r.match_digest))
                                .unwrap_or([0; 32]),
                            agreed: None,
                            reason: mg.aborted.clone(),
                        };
                        mg.decision = Some(decision.clone());
                        mg.deadline = None;
                        latched_decision = Some(decision);
                    }
                    if let Some(decision) = latched_decision {
                        failure_broadcast = Some((decision, g.mission_recipients()));
                    }
                } else if let Some(report) = held {
                    process_held = Some((None, slot, report));
                }
                serve_off = Some((donor_conn, slot));
            }
        }
        if let Some((donor_conn, slot)) = serve_off {
            self.send(
                now_ms,
                donor_conn,
                relay_message(Body::Serve { slot, on: false }),
            );
        }
        if let Some((decision, recipients)) = failure_broadcast {
            self.broadcast_mission_decision(now_ms, &recipients, &decision);
        }
        if let Some(c) = close_surrendered {
            self.close(
                now_ms,
                c,
                "too late: the grace period ran out and your house surrendered",
            );
        }
        if let Some((catching_conn, slot, report)) = process_held {
            self.record_mission_vote(now_ms, room, catching_conn, slot, report, false);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_mission_abort(
        &mut self,
        now_ms: u64,
        conn: ConnId,
        in_room: Option<RoomId>,
        instance: [u8; 16],
        content: crate::lobby::content::ContentId,
        seed: u32,
        reason: &str,
    ) {
        let Some(room) = in_room else {
            return;
        };
        self.expire_mission_deadline(now_ms, room);
        let broadcast = {
            let Some(g) = self.rooms.get_mut(&room).and_then(|e| e.game.as_mut()) else {
                return;
            };
            let Some(mg) = g.mission.as_ref() else {
                return;
            };
            let slot = g
                .slot_of(conn)
                .or_else(|| {
                    g.rejoin
                        .as_ref()
                        .filter(|r| r.conn == Some(conn))
                        .map(|r| r.slot)
                })
                .or_else(|| mg.terminal_slot_of(conn));
            let Some(slot) = slot.filter(|&s| g.human(s)) else {
                return;
            };
            let _ = slot;
            if instance != mg.instance || content != mg.content || seed != mg.seed {
                return;
            }
            if mg.decision.is_some() {
                return;
            }
            let clean = clean_mission_reason(reason);
            let mg = g.mission.as_mut().expect("mission");
            mg.aborted.get_or_insert(clean);
            let decision = MissionDecision {
                instance: mg.instance,
                content: mg.content,
                seed: mg.seed,
                match_digest: mg.match_digest.unwrap_or([0; 32]),
                agreed: None,
                reason: mg.aborted.clone(),
            };
            mg.decision = Some(decision.clone());
            mg.deadline = None;
            (decision, g.mission_recipients())
        };
        self.broadcast_mission_decision(now_ms, &broadcast.1, &broadcast.0);
    }

    fn on_mission_result(
        &mut self,
        now_ms: u64,
        conn: ConnId,
        in_room: Option<RoomId>,
        report: MissionReport,
    ) {
        let Some(room) = in_room else {
            return;
        };
        self.expire_mission_deadline(now_ms, room);
        #[derive(Clone, Copy)]
        enum Role {
            Live,
            Catching { asked: bool },
            Terminal,
        }
        let mut serve_off: Option<(ConnId, u8)> = None;
        let mut close_surrendered: Option<ConnId> = None;
        let mut failure_broadcast: Option<(MissionDecision, Vec<ConnId>)> = None;
        let mut proceed: Option<(u8, bool)> = None;

        if let Some(g) = self.rooms.get_mut(&room).and_then(|e| e.game.as_mut()) {
            let validated = g.mission.as_ref().and_then(|mg| {
                let sender = if let Some(s) = g.slot_of(conn) {
                    Some((s, Role::Live))
                } else if let Some(r) = g.rejoin.as_ref().filter(|r| r.conn == Some(conn)) {
                    Some((r.slot, Role::Catching { asked: r.asked }))
                } else {
                    mg.terminal_slot_of(conn).map(|s| (s, Role::Terminal))
                };
                let (slot, role) = sender.filter(|&(s, _)| g.human(s))?;
                let valid_ticks = report.ran > 0
                    && report.completed_ticks > 0
                    && report.completed_ticks <= MAX_MISSION_TICKS
                    && mg
                        .saved_base
                        .checked_add(report.ran)
                        .and_then(|v| i32::try_from(v).ok())
                        == Some(report.completed_ticks);
                (report.instance == mg.instance
                    && report.content == mg.content
                    && report.seed == mg.seed
                    && valid_ticks)
                    .then_some((slot, role))
            });
            let Some((slot, role)) = validated else {
                return;
            };
            // design: #631 R4 P1 / CR2-A P1: only immediately expire non-asked
            // Catching or Terminal slots; an active `asked: true` readmission ask
            // must NEVER be cancelled by a vote while the donor's timely marker
            // may be in flight — hold it in `held_terminal_report` until resolved.
            if matches!(role, Role::Catching { asked: false } | Role::Terminal)
                && g.conns[usize::from(slot)].is_none()
                && (g.surrendered(slot) || report.ran > g.surrender_at(slot))
            {
                g.surrendered[usize::from(slot)] = true;
                if g.rejoin.as_ref().is_some_and(|r| r.slot == slot) {
                    let r = g.rejoin.take().expect("rejoin");
                    serve_off = Some((r.donor_conn, slot));
                }
                let mut latched_decision = None;
                if let Some(mg) = g.mission.as_mut() {
                    if mg.terminal_conns[usize::from(slot)] == Some(conn) {
                        mg.terminal_conns[usize::from(slot)] = None;
                    }
                    if mg.decision.is_none() {
                        mg.aborted.get_or_insert_with(|| {
                            "a dropped player's grace period expired before completion".into()
                        });
                        let decision = MissionDecision {
                            instance: mg.instance,
                            content: mg.content,
                            seed: mg.seed,
                            match_digest: mg.match_digest.unwrap_or(report.match_digest),
                            agreed: None,
                            reason: mg.aborted.clone(),
                        };
                        mg.decision = Some(decision.clone());
                        mg.deadline = None;
                        latched_decision = Some(decision);
                    }
                }
                if let Some(decision) = latched_decision {
                    let mut recipients = g.mission_recipients();
                    if !recipients.contains(&conn) {
                        recipients.push(conn);
                    }
                    failure_broadcast = Some((decision, recipients));
                }
                close_surrendered = Some(conn);
            } else {
                match role {
                    Role::Live => proceed = Some((slot, true)),
                    Role::Terminal => proceed = Some((slot, false)),
                    Role::Catching { asked: true } => {
                        // An unresolved readmission ask cannot be cancelled by a
                        // vote; hold the vote until the ask resolves (`#631` R4 P1).
                        let conflict = {
                            let r = g.rejoin.as_mut().expect("rejoin");
                            match r.held_terminal_report {
                                None => {
                                    r.held_terminal_report = Some(report);
                                    false
                                }
                                Some(prev) if prev == report => false,
                                Some(_) => true,
                            }
                        };
                        if conflict {
                            let mut latched_decision = None;
                            if let Some(mg) = g.mission.as_mut()
                                && mg.decision.is_none()
                            {
                                mg.aborted.get_or_insert_with(|| {
                                    "conflicting terminal report from rejoining player".into()
                                });
                                let decision = MissionDecision {
                                    instance: mg.instance,
                                    content: mg.content,
                                    seed: mg.seed,
                                    match_digest: mg.match_digest.unwrap_or(report.match_digest),
                                    agreed: None,
                                    reason: mg.aborted.clone(),
                                };
                                mg.decision = Some(decision.clone());
                                mg.deadline = None;
                                latched_decision = Some(decision);
                            }
                            if let Some(decision) = latched_decision {
                                failure_broadcast = Some((decision, g.mission_recipients()));
                            }
                        }
                    }
                    Role::Catching { asked: false } => {
                        let r = g.rejoin.take().expect("rejoin");
                        serve_off = Some((r.donor_conn, slot));
                        if let Some(mg) = g.mission.as_mut() {
                            mg.terminal_conns[usize::from(slot)] = Some(conn);
                        }
                        proceed = Some((slot, false));
                    }
                }
            }
        }

        if let Some((donor_conn, slot)) = serve_off {
            self.send(
                now_ms,
                donor_conn,
                relay_message(Body::Serve { slot, on: false }),
            );
        }
        if let Some((decision, recipients)) = failure_broadcast {
            self.broadcast_mission_decision(now_ms, &recipients, &decision);
        }
        if let Some(c) = close_surrendered {
            self.close(
                now_ms,
                c,
                "too late: the grace period ran out and your house surrendered",
            );
            return;
        }
        if let Some((slot, is_live)) = proceed {
            self.record_mission_vote(now_ms, room, Some(conn), slot, report, is_live);
        }
    }

    fn record_mission_vote(
        &mut self,
        now_ms: u64,
        room: RoomId,
        conn: Option<ConnId>,
        slot: u8,
        report: MissionReport,
        is_live: bool,
    ) {
        self.expire_mission_deadline(now_ms, room);
        let mut broadcast: Option<(MissionDecision, Vec<ConnId>)> = None;
        let mut replay_single: Option<MissionDecision> = None;
        let mut should_confirm_no_marker = false;

        if let Some(g) = self.rooms.get_mut(&room).and_then(|e| e.game.as_mut()) {
            let s = usize::from(slot);
            if is_live {
                if g.live().all(|(ls, _)| ls == slot) {
                    g.kept[s] = g.kept[s].max(report.ran);
                    g.max_ran = g.max_ran.max(report.ran);
                } else {
                    let cap = g.ran_cap_for(slot);
                    g.max_ran = g.max_ran.max(report.ran.min(cap));
                }
                if let Some(r) = g.rejoin.as_mut().filter(|r| r.donor == slot) {
                    r.donor_ran = r.donor_ran.max(report.ran);
                }
            }
            if let Some(mg) = g.mission.as_mut() {
                mg.terminal_reported[s] = true;
                if is_live {
                    mg.reported_ran[s] =
                        Some(mg.reported_ran[s].map_or(report.ran, |prev| prev.max(report.ran)));
                }
            }
            if is_live && let Some(mg) = g.mission.as_ref() {
                let mut min_live: Option<u32> = None;
                let mut all_live_reported = true;
                for (ls, _) in g.live() {
                    match mg.reported_ran[usize::from(ls)] {
                        Some(r) => min_live = Some(min_live.map_or(r, |m| m.min(r))),
                        None => {
                            all_live_reported = false;
                            break;
                        }
                    }
                }
                if all_live_reported && let Some(min_ran) = min_live {
                    g.max_ran = g.max_ran.max(min_ran);
                }
            }
            should_confirm_no_marker = g.rejoin.as_ref().is_some_and(|r| {
                r.donor == slot && r.asked && r.pending_terminal_no_marker.is_some()
            });

            let mut settled_decision: Option<MissionDecision> = None;
            if let Some(mg) = g.mission.as_mut() {
                if let Some(existing_decision) = mg.decision.clone() {
                    if existing_decision.agreed.is_none()
                        || existing_decision.matches_report(&report)
                    {
                        replay_single = Some(existing_decision);
                    }
                } else {
                    if mg.deadline.is_none() {
                        mg.deadline = Some(now_ms.saturating_add(MISSION_DECISION_TIMEOUT_MS));
                    }
                    mg.match_digest.get_or_insert(report.match_digest);

                    let mut fail_reason: Option<String> = mg.aborted.clone();
                    if fail_reason.is_none() {
                        match mg.votes[s].as_mut() {
                            None => {
                                mg.votes[s] = Some(MissionVote {
                                    report,
                                    suspended: false,
                                });
                            }
                            Some(v) if v.report == report => {
                                v.suspended = false;
                            }
                            Some(_) => {
                                fail_reason =
                                    Some("conflicting terminal report from same player".into());
                            }
                        }
                    }
                    if fail_reason.is_none()
                        && mg
                            .votes
                            .iter()
                            .flatten()
                            .any(|other| other.report != report)
                    {
                        fail_reason = Some("players reported differing mission outcomes".into());
                    }

                    if let Some(reason) = fail_reason {
                        mg.aborted.get_or_insert(reason);
                        let decision = MissionDecision {
                            instance: mg.instance,
                            content: mg.content,
                            seed: mg.seed,
                            match_digest: mg.match_digest.unwrap_or(report.match_digest),
                            agreed: None,
                            reason: mg.aborted.clone(),
                        };
                        mg.decision = Some(decision.clone());
                        mg.deadline = None;
                        settled_decision = Some(decision);
                    }
                }
            }
            if let Some(decision) = settled_decision {
                broadcast = Some((decision, g.mission_recipients()));
            }
        }

        if let Some((decision, recipients)) = broadcast {
            self.broadcast_mission_decision(now_ms, &recipients, &decision);
        } else if let (Some(decision), Some(c)) = (replay_single, conn) {
            self.send_lobby(now_ms, c, &FromRelay::MissionDecision(decision));
        }
        self.try_settle_mission(now_ms, room);
        if is_live {
            self.after_forward(now_ms, room);
        }
        if should_confirm_no_marker {
            self.confirm_mission_no_marker(now_ms, room);
        }
    }

    /// Attempt to settle an undecided co-op mission once votes and drop rounds
    /// permit a decision (`#631` R5 / CR4-A / CR5-A).
    ///
    /// - If every original human slot has an active (non-suspended) agreeing
    ///   vote:
    ///   - Fail immediately if any dropped human slot (without an open drop
    ///     round) has surrendered or has `report.ran > surrender_at(slot)`.
    ///   - Otherwise, if any original human slot still has an open WebRTC drop
    ///     round (`g.rounds`), defer settlement until `finish_rounds` reveals
    ///     its final `kept` and `surrender_at`.
    ///   - Otherwise, settle `MissionDecision { agreed: Some(...) }`.
    /// - If not all slots have agreed yet, but at least one vote has arrived
    ///   and any original human slot has permanently surrendered (with no
    ///   active rejoin that can still produce a timely marker), fail
    ///   immediately instead of waiting the 120 s timeout.
    fn try_settle_mission(&mut self, now_ms: u64, room: RoomId) {
        self.expire_mission_deadline(now_ms, room);
        let mut broadcast: Option<(MissionDecision, Vec<ConnId>)> = None;
        let mut terminal_closes: Vec<ConnId> = Vec::new();
        if let Some(g) = self.rooms.get_mut(&room).and_then(|e| e.game.as_mut()) {
            let Some(mg_ref) = g.mission.as_ref() else {
                return;
            };
            if mg_ref.decision.is_some() || !mg_ref.votes.iter().any(Option::is_some) {
                return;
            }
            let mut common_report: Option<MissionReport> = None;
            let mut all_agreed = !g.started.persons.is_empty();
            for &(_, pslot) in &g.started.persons {
                match mg_ref.votes[usize::from(pslot)].as_ref() {
                    Some(v) if !v.suspended => match common_report {
                        None => common_report = Some(v.report),
                        Some(prev) if prev == v.report => {}
                        Some(_) => {
                            all_agreed = false;
                            break;
                        }
                    },
                    _ => {
                        all_agreed = false;
                        break;
                    }
                }
            }

            let expired_slots: Vec<u8> = if let Some(report) = common_report.filter(|_| all_agreed)
            {
                g.started
                    .persons
                    .iter()
                    .map(|&(_, pslot)| pslot)
                    .filter(|&pslot| {
                        g.surrendered(pslot)
                            || (g.conns[usize::from(pslot)].is_none()
                                && !g.rounds.iter().any(|r| r.slot == pslot)
                                && report.ran > g.surrender_at(pslot))
                    })
                    .collect()
            } else {
                g.started
                    .persons
                    .iter()
                    .map(|&(_, pslot)| pslot)
                    .filter(|&pslot| {
                        g.surrendered(pslot)
                            && !g.rejoin.as_ref().is_some_and(|r| {
                                r.slot == pslot
                                    && (r.marker.is_some()
                                        || (r.asked && r.donor_ran <= g.surrender_at(pslot)))
                            })
                    })
                    .collect()
            };
            let any_human_round_open = g
                .started
                .persons
                .iter()
                .any(|&(_, pslot)| g.rounds.iter().any(|r| r.slot == pslot));

            let mut settled_decision: Option<MissionDecision> = None;
            let mut mark_surrendered: Vec<u8> = Vec::new();
            if !expired_slots.is_empty() {
                mark_surrendered = expired_slots;
                if let Some(mg) = g.mission.as_mut() {
                    mg.aborted.get_or_insert_with(|| {
                        "a dropped player's grace period expired before completion".into()
                    });
                    let digest = mg
                        .match_digest
                        .or_else(|| common_report.map(|r| r.match_digest))
                        .unwrap_or([0; 32]);
                    let decision = MissionDecision {
                        instance: mg.instance,
                        content: mg.content,
                        seed: mg.seed,
                        match_digest: digest,
                        agreed: None,
                        reason: mg.aborted.clone(),
                    };
                    mg.decision = Some(decision.clone());
                    mg.deadline = None;
                    settled_decision = Some(decision);
                }
            } else if all_agreed
                && !any_human_round_open
                && let Some(report) = common_report
                && let Some(mg) = g.mission.as_mut()
            {
                let decision = MissionDecision {
                    instance: mg.instance,
                    content: mg.content,
                    seed: mg.seed,
                    match_digest: report.match_digest,
                    agreed: Some(MissionAgreed::from_report(&report)),
                    reason: None,
                };
                mg.decision = Some(decision.clone());
                mg.deadline = None;
                settled_decision = Some(decision);
            }

            if let Some(decision) = settled_decision {
                let recipients = g.mission_recipients();
                for &pslot in &mark_surrendered {
                    g.surrendered[usize::from(pslot)] = true;
                }
                if let Some(mg) = g.mission.as_mut() {
                    for &pslot in &mark_surrendered {
                        if let Some(c) = mg.terminal_conns[usize::from(pslot)].take() {
                            terminal_closes.push(c);
                        }
                    }
                }
                broadcast = Some((decision, recipients));
            }
        }
        if let Some((decision, recipients)) = broadcast {
            self.broadcast_mission_decision(now_ms, &recipients, &decision);
        }
        for c in terminal_closes {
            self.close(
                now_ms,
                c,
                "too late: the grace period ran out and your house surrendered",
            );
        }
    }

    /// A rejoin of `slot` in `room` by `conn` with `ticket`.
    #[allow(clippy::too_many_arguments)]
    fn rejoin(
        &mut self,
        now_ms: u64,
        conn: ConnId,
        room: RoomId,
        slot: u8,
        ticket: &Ticket,
        build: &str,
        rules_hash: &str,
        mission_rejoin: Option<MissionRejoin>,
    ) {
        self.expire_mission_deadline(now_ms, room);
        let Some(g) = self.rooms.get(&room).and_then(|e| e.game.as_ref()) else {
            return self.refuse(now_ms, conn, Refusal::NoGame);
        };
        if !g.is_mission() && mission_rejoin.is_some() {
            return self.refuse(now_ms, conn, Refusal::Mismatch(Field::Content));
        }
        if !g.human(slot) || g.tickets[usize::from(slot)] != *ticket {
            return self.refuse(now_ms, conn, Refusal::Ticket);
        }
        if build != g.started.begin.build {
            return self.refuse(now_ms, conn, Refusal::Mismatch(Field::Build));
        }
        if rules_hash != g.started.begin.rules_hash {
            return self.refuse(now_ms, conn, Refusal::Mismatch(Field::RulesHash));
        }
        if g.rounds.iter().any(|r| r.slot == slot) {
            // Its drop is still being put together (N7), and with it the
            // tick its house surrenders on (#491).
            return self.send_lobby(now_ms, conn, &FromRelay::Refused(Refusal::Rejoining));
        }
        if g.surrendered(slot) {
            return self.refuse(now_ms, conn, Refusal::Surrendered);
        }
        let mut replaced = Vec::new();
        match &g.rejoin {
            Some(r) if r.slot != slot => {
                return self.send_lobby(now_ms, conn, &FromRelay::Refused(Refusal::Rejoining));
            }
            Some(r) => replaced.extend(r.conn),
            None => {}
        }
        replaced.extend(g.conns[usize::from(slot)]);
        if let Some(mg) = &g.mission {
            replaced.extend(mg.terminal_conns[usize::from(slot)]);
        }
        for old in replaced {
            self.close(now_ms, old, "replaced by a rejoin of the same slot");
        }
        // The room may be gone (nobody else was left) or a readmission may
        // still be on its way for the connection just replaced.
        let Some(e) = self.rooms.get_mut(&room) else {
            return self.refuse(now_ms, conn, Refusal::NoGame);
        };
        let Some(g) = e.game.as_mut() else {
            return self.refuse(now_ms, conn, Refusal::NoGame);
        };
        // Closing a live slot's connection just now may have started its
        // drop round (N7): the rejoin waits for it, as above (#484).
        // design: net (#484)
        if g.rejoin.is_some() || g.rounds.iter().any(|r| r.slot == slot) {
            return self.send_lobby(now_ms, conn, &FromRelay::Refused(Refusal::Rejoining));
        }
        let Some((donor, donor_conn)) = g.live().next() else {
            return self.refuse(now_ms, conn, Refusal::NoGame);
        };
        let s = usize::from(slot);
        let mut begin = g.started.begin.clone();
        begin.you = slot;
        begin.ticket = g.tickets[s];
        let mut failure_broadcast: Option<(MissionDecision, Vec<ConnId>)> = None;
        let mut replay_failure: Option<MissionDecision> = None;
        let mut latched_rejoin_failure: Option<MissionDecision> = None;
        if let Some(mg) = g.mission.as_mut() {
            let expected_gen = mg.interruption_gen[s];
            let (prior_gen, veto) = match mission_rejoin {
                Some(mr) => (mr.prior_gen, mr.veto),
                None => (None, false),
            };
            let mut latch_reason: Option<String> = None;
            if veto {
                latch_reason = Some("rejoining player reported a local mission veto".into());
            } else if prior_gen != Some(expected_gen) {
                latch_reason =
                    Some("rejoining player is missing matching interruption evidence".into());
            }
            mg.interruption_gen[s] = expected_gen.saturating_add(1);
            if mg.decision.is_none()
                && let Some(vote) = mg.votes[s].as_mut()
            {
                vote.suspended = true;
            }
            if let Some(reason) = latch_reason
                && mg.decision.is_none()
            {
                mg.aborted.get_or_insert(reason);
                let decision = MissionDecision {
                    instance: mg.instance,
                    content: mg.content,
                    seed: mg.seed,
                    match_digest: mg.match_digest.unwrap_or([0; 32]),
                    agreed: None,
                    reason: mg.aborted.clone(),
                };
                mg.decision = Some(decision.clone());
                mg.deadline = None;
                latched_rejoin_failure = Some(decision);
            } else if let Some(decision) = &mg.decision
                && decision.agreed.is_none()
            {
                replay_failure = Some(decision.clone());
            }
            begin.mission = Some(MissionBegin {
                instance: mg.instance,
                interruption_gen: mg.interruption_gen[s],
                prior_abort: mg.failed_or_aborted(),
            });
        }
        if let Some(decision) = latched_rejoin_failure {
            let mut recipients = g.mission_recipients();
            recipients.push(conn);
            failure_broadcast = Some((decision, recipients));
        }
        let row = begin.rows.get(s).copied().unwrap_or(0);
        let name = begin.names.get(s).cloned().unwrap_or_default();
        // design: net (#490)
        self.serves = self.serves.wrapping_add(1);
        let serve = self.serves;
        g.rejoin = Some(Rejoin {
            slot,
            conn: Some(conn),
            donor,
            donor_conn,
            asked: false,
            marker: None,
            donor_ran: 0,
            serve,
            sent: 0,
            deadline: now_ms.saturating_add(self.limits.rejoin_ms),
            pending_terminal_no_marker: None,
            held_terminal_report: None,
        });
        let _ = e.room.rejoin(conn, row, &name);
        self.stats.rejoins += 1;
        self.enter(now_ms, conn, room);
        self.send_lobby(now_ms, conn, &FromRelay::Rejoined(begin));
        // The ask's number goes just before the ask, on the same queue.
        self.send_lobby(now_ms, donor_conn, &FromRelay::Serving { slot, serve });
        self.send(
            now_ms,
            donor_conn,
            relay_message(Body::Serve { slot, on: true }),
        );
        if let Some((decision, recipients)) = failure_broadcast {
            self.broadcast_mission_decision(now_ms, &recipients, &decision);
        } else if let Some(decision) = replay_failure {
            self.send_lobby(now_ms, conn, &FromRelay::MissionDecision(decision));
        }
    }

    /// A part of the game from the serving peer of its room's rejoin: on to
    /// the rejoining connection. A part from anyone else, or after the
    /// rejoin ended, is dropped.
    fn on_snapshot(&mut self, now_ms: u64, conn: ConnId, room: Option<RoomId>, part: &Part) {
        let max = self.limits.max_snapshot;
        let Some(g) = room
            .and_then(|id| self.rooms.get_mut(&id))
            .and_then(|e| e.game.as_mut())
        else {
            return;
        };
        // Once the rejoining peer said it caught up it needs no more of the
        // game, and a part cannot end the rejoin while the readmission's
        // marker may be on the way (#487). design: net (#487)
        let Some(r) = g
            .rejoin
            .as_mut()
            .filter(|r| r.donor_conn == conn && !r.asked)
        else {
            return;
        };
        // A part of an earlier ask, still on the way when that rejoin ended
        // (#490). design: net (#490)
        if part.serve != r.serve {
            return;
        }
        let Some(to) = r.conn else {
            return;
        };
        r.sent = r.sent.saturating_add(part.bytes.len());
        if r.sent > max {
            let (slot, donor) = (r.slot, r.donor_conn);
            g.rejoin = None;
            self.send(
                now_ms,
                donor,
                relay_message(Body::Serve { slot, on: false }),
            );
            return self.close(now_ms, to, "the game is too large to send");
        }
        self.stats.snapshot_bytes += part.bytes.len() as u64;
        self.send_lobby(now_ms, to, &FromRelay::Snapshot(part.clone()));
    }

    /// A WebRTC signal from `conn` for slot `to` of its game (N7): passed
    /// on between live persons only, at the signal rate.
    fn on_signal(
        &mut self,
        now_ms: u64,
        conn: ConnId,
        room: Option<RoomId>,
        to: u8,
        attempt: u32,
        signal: &Signal,
    ) {
        let target = room
            .and_then(|id| self.rooms.get(&id))
            .and_then(|e| e.game.as_ref())
            .and_then(|g| {
                let from = g.slot_of(conn)?;
                let c = g.conns.get(usize::from(to)).copied().flatten()?;
                (from != to).then_some((from, c))
            });
        let Some((from, target)) = target.filter(|_| signal.plausible()) else {
            self.stats.signals_dropped += 1;
            return;
        };
        if !self.spend_signal(now_ms, conn) {
            self.stats.signals_dropped += 1;
            return;
        }
        if let Some(g) = room
            .and_then(|id| self.rooms.get_mut(&id))
            .and_then(|e| e.game.as_mut())
        {
            g.signalled.insert((from.min(to), from.max(to)));
        }
        self.stats.signals += 1;
        self.send_lobby(
            now_ms,
            target,
            &FromRelay::Signal {
                from,
                attempt,
                signal: signal.clone(),
            },
        );
    }

    /// Takes one signal's worth from `conn`'s signal bucket; false when it
    /// is too low.
    fn spend_signal(&mut self, now_ms: u64, conn: ConnId) -> bool {
        let cost = self.limits.signal_every_ms;
        let cap = u64::from(self.limits.signal_burst) * cost;
        let Some(c) = self.conns.get_mut(&conn) else {
            return false;
        };
        let ms = now_ms.saturating_sub(c.signal_refilled);
        c.signal_refilled = c.signal_refilled.max(now_ms);
        c.signal_tokens = c.signal_tokens.saturating_add(ms).min(cap);
        if c.signal_tokens < cost {
            return false;
        }
        c.signal_tokens -= cost;
        true
    }

    /// Ends the rounds of `room`'s game that every asked peer has
    /// answered, and with `late` those past their deadline (N7): the frames
    /// put together go to every live peer and the rejoining one, then the
    /// drop counting them; a peer that did not answer in time is closed.
    fn finish_rounds(&mut self, now_ms: u64, room: RoomId, late: bool) {
        let Some(g) = self.rooms.get_mut(&room).and_then(|e| e.game.as_mut()) else {
            return;
        };
        let mut sends = Vec::new();
        let mut closes = Vec::new();
        let mut finished_any = false;
        let mut i = 0;
        while i < g.rounds.len() {
            let r = &g.rounds[i];
            let due = r.waiting.is_empty() || (late && now_ms >= r.deadline);
            if !due {
                i += 1;
                continue;
            }
            finished_any = true;
            let r = g.rounds.remove(i);
            for &s in r.waiting.keys() {
                closes.extend(g.conns[usize::from(s)]);
            }
            let kept = r.forwarded.saturating_add(r.merged.len() as u32);
            g.kept[usize::from(r.slot)] = kept;
            g.freeze_drop(r.slot);
            let mut out = crate::session::held_parts(RELAY, r.slot, r.forwarded, r.merged);
            out.push(relay_message(Body::Dropped { slot: r.slot, kept }));
            self.stats.drops += 1;
            let to: Vec<ConnId> = g
                .live()
                .map(|(_, c)| c)
                .filter(|c| !closes.contains(c))
                .chain(g.catching())
                .collect();
            for t in to {
                for b in &out {
                    sends.push((t, b.clone()));
                }
            }
        }
        for (t, b) in sends {
            self.send(now_ms, t, b);
        }
        for c in closes {
            self.stats.unanswered += 1;
            self.close(now_ms, c, "did not answer a drop in time");
        }
        if finished_any {
            self.try_settle_mission(now_ms, room);
            self.after_forward(now_ms, room);
        }
    }

    fn enter(&mut self, now_ms: u64, conn: ConnId, room: RoomId) {
        self.cancel_fetch(now_ms, conn);
        if let Some(c) = self.conns.get_mut(&conn) {
            c.room = Some(room);
            c.idle_since = None;
        }
    }

    fn begin(&mut self, now_ms: u64, room: RoomId, mut started: Started) {
        let slots = started.begin.slots.len();
        let mut tickets = vec![[0u8; 16]; slots];
        for &(_, slot) in &started.persons {
            self.entropy.fill(&mut tickets[usize::from(slot)]);
        }
        let mission_meta = self.rooms.get(&room).and_then(|e| {
            let offer = e.room.offer()?;
            offer.mission.as_ref()?;
            let saved_base = offer.resume.as_deref().map_or(0, |r| r.tick);
            Some((offer.id, saved_base))
        });
        let mission = mission_meta.map(|(content, saved_base)| {
            let mut instance = [0u8; 16];
            self.entropy.fill(&mut instance);
            let mut interruption_gen = vec![0u64; slots];
            for &(_, slot) in &started.persons {
                interruption_gen[usize::from(slot)] = 1;
            }
            started.begin.mission = Some(MissionBegin {
                instance,
                interruption_gen: 0,
                prior_abort: false,
            });
            MissionGame {
                instance,
                content,
                seed: started.begin.seed,
                saved_base,
                interruption_gen,
                frozen_surrender_at: vec![None; slots],
                live_admission_closed: vec![false; slots],
                terminal_conns: vec![None; slots],
                terminal_reported: vec![false; slots],
                reported_ran: vec![None; slots],
                votes: vec![None; slots],
                match_digest: None,
                deadline: None,
                aborted: None,
                decision: None,
            }
        });
        let mut game = Game {
            conns: vec![None; slots],
            kept: vec![0; slots],
            started: started.clone(),
            tickets,
            surrendered: vec![false; slots],
            max_ran: 0,
            rejoin: None,
            markers: Vec::new(),
            signalled: BTreeSet::new(),
            rounds: Vec::new(),
            mission,
        };
        for &(m, slot) in &started.persons {
            game.conns[usize::from(slot)] = Some(m);
        }
        let begins: Vec<(ConnId, lobby::Begin)> = started
            .persons
            .iter()
            .filter_map(|&(m, slot)| {
                let mut b = started.begin_for(m)?;
                b.ticket = game.tickets[usize::from(slot)];
                if let Some(mg) = &game.mission {
                    b.mission = Some(MissionBegin {
                        instance: mg.instance,
                        interruption_gen: mg.interruption_gen[usize::from(slot)],
                        prior_abort: false,
                    });
                }
                Some((m, b))
            })
            .collect();
        if let Some(e) = self.rooms.get_mut(&room) {
            e.game = Some(game);
        }
        for (m, b) in begins {
            self.send_lobby(now_ms, m, &FromRelay::Begin(b));
        }
    }

    /// The slot whose rejoin room `code`'s game is serving, if any.
    pub fn rejoining(&self, code: &str) -> Option<u8> {
        let g = self.rooms.get(&RoomId::from_code(code)?)?.game.as_ref()?;
        g.rejoin.as_ref().map(|r| r.slot)
    }

    fn fresh_code(&mut self) -> Option<(RoomId, String)> {
        for _ in 0..CODE_TRIES {
            let mut b = [0u8; CODE_LEN];
            self.entropy.fill(&mut b);
            let code = lobby::code_from_bytes(&b);
            let id = RoomId::from_code(&code).expect("a fixed-length ASCII room code");
            if !self.rooms.contains_key(&id) {
                return Some((id, code));
            }
        }
        None
    }

    /// The clock at `now_ms`: closes the silent and idle connections and
    /// sends keepalives. Call it a few times a second.
    pub fn tick(&mut self, now_ms: u64) {
        self.expire_fetches(now_ms);
        let mut silent = Vec::new();
        let mut idle = Vec::new();
        let mut keep = Vec::new();
        for (&id, c) in &self.conns {
            if now_ms.saturating_sub(c.last_heard) >= self.limits.silent_ms {
                silent.push(id);
            } else if c
                .idle_since
                .is_some_and(|t| now_ms.saturating_sub(t) >= self.limits.idle_ms)
            {
                idle.push(id);
            } else if now_ms.saturating_sub(c.last_sent) >= self.limits.keepalive_ms {
                keep.push(id);
            }
        }
        for id in silent {
            self.stats.closed_silent += 1;
            self.close(now_ms, id, "silent for too long");
        }
        for id in idle {
            self.stats.closed_silent += 1;
            self.close(now_ms, id, "in no room for too long");
        }
        for id in keep {
            if let Some(c) = self.conns.get_mut(&id) {
                c.last_sent = now_ms;
                self.out.push(Out::Keepalive { to: id });
            }
        }
        let late: Vec<RoomId> = self
            .rooms
            .iter()
            .filter(|(_, e)| {
                e.game
                    .as_ref()
                    .is_some_and(|g| g.rounds.iter().any(|r| now_ms >= r.deadline))
            })
            .map(|(&id, _)| id)
            .collect();
        for room in late {
            self.finish_rounds(now_ms, room, true);
        }
        let mission_expired: Vec<RoomId> = self
            .rooms
            .iter()
            .filter(|(_, e)| {
                e.game
                    .as_ref()
                    .and_then(|g| g.mission.as_ref())
                    .is_some_and(|mg| {
                        mg.decision.is_none() && mg.deadline.is_some_and(|d| now_ms >= d)
                    })
            })
            .map(|(&id, _)| id)
            .collect();
        for room in mission_expired {
            self.expire_mission_deadline(now_ms, room);
        }
        // A rejoin not caught up by its deadline is cancelled, but only
        // while another person's slot is away and could rejoin in its
        // place: alone, a slow rejoin still has until its house surrenders
        // (#459). An unasked rejoin always has its connection (`leave_room`
        // ends it when the connection goes), and closing that connection
        // there tells the serving peer to stop and frees the rejoin.
        let stalled: Vec<ConnId> = self
            .rooms
            .values()
            .filter_map(|e| {
                let g = e.game.as_ref()?;
                let r = g.rejoin.as_ref()?;
                let other_away = g.started.persons.iter().any(|&(_, s)| {
                    s != r.slot
                        && g.conns[usize::from(s)].is_none()
                        && !g.surrendered(s)
                        && !g.has_terminal_conn(s)
                });
                (!r.asked && now_ms >= r.deadline && other_away)
                    .then_some(r.conn)
                    .flatten()
            })
            .collect();
        for c in stalled {
            self.close(now_ms, c, "rejoin timed out");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lobby::{MapChoice, Offered};
    use crate::wire::Frames;
    use glasnost_ui::setup::{Setup, Slot, SlotKind};

    struct Seed(u64);
    impl Entropy for Seed {
        fn fill(&mut self, buf: &mut [u8]) {
            for b in buf {
                self.0 ^= self.0 << 13;
                self.0 ^= self.0 >> 7;
                self.0 ^= self.0 << 17;
                *b = (self.0 >> 24) as u8;
            }
        }
    }

    fn start_game(h: &mut Hub, persons: usize) -> Vec<ConnId> {
        let mut slots = [Slot::closed(); MAX_SLOTS];
        for (i, s) in slots.iter_mut().take(persons).enumerate() {
            s.kind = SlotKind::Human;
            s.colour = Some(i as u8);
        }
        let create = lobby::wire::encode(&ToRelay::Create {
            offer: None,
            constraints: Default::default(),
            name: "Host".into(),
            build: "b1".into(),
            rules_hash: "r1".into(),
            offered: Offered {
                countries: 2,
                credits: (1000, 5000),
                units: (1, 9),
                default_credits: 2000,
                default_units: 3,
            },
            map: MapChoice {
                hash: "m4".into(),
                label: "m4".into(),
                starts: persons as u32,
            },
            setup: Setup {
                map: 0,
                mod_options: Default::default(),
                option_layout_selected: false,
                slots,
                credits: 2000,
                units: 3,
                flags: [false, true, true, true, true],
                speed: 2,
                fixes: false,
            },
        });
        let host = h.connect(0).unwrap();
        let before = h.codes();
        h.receive(0, host, &create);
        let code = h
            .codes()
            .into_iter()
            .find(|c| !before.contains(c))
            .expect("room");
        let mut conns = vec![host];
        for i in 1..persons {
            let c = h.connect(0).unwrap();
            let j = lobby::wire::encode(&ToRelay::Join {
                content: None,
                option_layout_selected: false,
                code: code.clone(),
                name: format!("P{i}"),
                build: "b1".into(),
                rules_hash: "r1".into(),
                map_hash: "m4".into(),
            });
            h.receive(0, c, &j);
            conns.push(c);
        }
        let rdy = lobby::wire::encode(&ToRelay::Ready {
            seat_revision: 0,
            ready: true,
            map_hash: "m4".into(),
        });
        for &c in &conns[1..] {
            h.receive(0, c, &rdy);
        }
        h.receive(
            0,
            host,
            &lobby::wire::encode(&ToRelay::Start { seat_revision: 0 }),
        );
        let outs = h.take_out();
        let mut by_slot = vec![0; persons];
        for o in outs {
            if let Out::Send { to, bytes } = o
                && lobby::wire::is_lobby(&bytes)
                && let Ok(FromRelay::Begin(b)) = lobby::wire::decode(&bytes)
            {
                by_slot[usize::from(b.you)] = to;
            }
        }
        assert!(by_slot.iter().all(|&id| id != 0), "every slot has begun");
        by_slot
    }

    #[test]
    fn simultaneous_drop_rounds_finish_in_code_order() {
        // Create room 22222222 first, then 11111111. The original code
        // index processed simultaneous deadlines in ascending code order.
        struct Descending(u8);
        impl Entropy for Descending {
            fn fill(&mut self, buf: &mut [u8]) {
                buf.fill(self.0);
                if buf.len() == CODE_LEN {
                    self.0 -= 1;
                }
            }
        }
        let limits = Limits {
            answer_ms: 10,
            ..Limits::default()
        };
        let mut h = Hub::new(limits, Box::new(Descending(2)));
        let first = start_game(&mut h, 3);
        let second = start_game(&mut h, 3);
        assert_eq!(h.codes(), ["11111111", "22222222"]);
        for room in [&first, &second] {
            h.receive(
                1,
                room[0],
                &lobby::wire::encode(&ToRelay::Signal {
                    to: 1,
                    attempt: 1,
                    signal: Signal::Offer("v=0".into()),
                }),
            );
            h.closed(2, room[0]);
        }
        assert_eq!(h.stats().rounds, 2);
        h.take_out();
        h.tick(2 + limits.answer_ms);
        let closed: Vec<_> = h
            .take_out()
            .into_iter()
            .filter_map(|out| match out {
                Out::Close { to, .. } => Some(to),
                _ => None,
            })
            .collect();
        assert_eq!(closed, [second[1], first[1]]);
    }

    #[test]
    fn dispatch_reuses_storage_and_drains_drops_after_the_forward() {
        let mut h = Hub::new(Limits::default(), Box::new(Seed(1)));
        let conns = start_game(&mut h, MAX_SLOTS);
        let payload = Bytes::from(wire::encode(&Envelope {
            from: 0,
            body: Body::Frames(populated_frames(0, 1000, MAX_SLOTS as u8)),
        }));
        let mut outs = Vec::new();
        h.receive_bytes(1, conns[0], payload.clone());
        let storage = h.out.as_ptr();
        assert!(h.drain_out(&mut outs));
        assert_eq!(outs.len(), MAX_SLOTS - 1);
        for (out, &peer) in outs.drain(..).zip(&conns[1..]) {
            assert_eq!(
                out,
                Out::Send {
                    to: peer,
                    bytes: payload.clone()
                }
            );
        }
        assert!(!h.drain_out(&mut outs));
        assert_eq!(h.out.as_ptr(), storage);
        assert!(!h.drain_out(&mut outs), "an idle event");
        h.receive_bytes(2, conns[0], payload.clone());
        assert_eq!(h.out.as_ptr(), storage);
        assert!(h.drain_out(&mut outs));
        assert_eq!(outs.len(), MAX_SLOTS - 1);
        for (out, &peer) in outs.drain(..).zip(&conns[1..]) {
            if peer == conns[1] {
                h.kick(2, peer, "too slow");
            }
            assert_eq!(
                out,
                Out::Send {
                    to: peer,
                    bytes: payload.clone()
                }
            );
        }
        assert!(h.drain_out(&mut outs));
        // Closing notice to the kicked peer, then one drop per survivor
        // in slot order, then its socket close.
        let mut follow_up = outs.drain(..);
        assert!(matches!(follow_up.next(), Some(Out::Send {to, ..}) if to == conns[1]));
        let dropped = Bytes::from(relay_message(Body::Dropped { slot: 1, kept: 0 }));
        for &peer in conns.iter().filter(|&&c| c != conns[1]) {
            assert_eq!(
                follow_up.next(),
                Some(Out::Send {
                    to: peer,
                    bytes: dropped.clone()
                })
            );
        }
        assert!(matches!(follow_up.next(), Some(Out::Close {to, ..}) if to == conns[1]));
        assert_eq!(follow_up.next(), None);
        drop(follow_up);
        assert!(!h.drain_out(&mut outs));
        assert!(h.out.capacity() > MAX_SLOTS);
    }

    /// Verifies that `receive_bytes` forwards the exact same underlying buffer
    /// pointer (zero-copy) to every recipient.
    #[test]
    fn receive_bytes_forwards_zero_copy() {
        let mut h = Hub::new(Limits::default(), Box::new(Seed(1)));
        let conns = start_game(&mut h, 4);
        let payload = Bytes::from(wire::encode(&Envelope {
            from: 0,
            body: Body::Frames(Frames {
                ran: 0,
                first: 0,
                frames: vec![Frame::default()],
                ..Frames::default()
            }),
        }));
        let ptr = payload.as_ptr();
        let len = payload.len();
        h.receive_bytes(100, conns[0], payload);
        let outs = h.take_out();
        assert_eq!(outs.len(), 3);
        for o in outs {
            match o {
                Out::Send { bytes, .. } => {
                    assert_eq!(bytes.as_ptr(), ptr);
                    assert_eq!(bytes.len(), len);
                }
                other => panic!("expected Send, got {other:?}"),
            }
        }
    }

    fn populated_frames(from: u8, tick: u32, persons: u8) -> Frames {
        use crate::wire::Echo;
        use glasnost_sim::orders::Order;
        use glasnost_sim::rules::Behaviour;
        use glasnost_sim::world::{ObjectId, Target};

        let stamp = 1000 + tick * 33;
        let checkpoints = tick / 30;
        let mut frames = vec![
            Frame {
                delay: 3,
                ..Frame::default()
            };
            3
        ];
        frames[0].orders = (0..4)
            .map(|i| Order::Behaviour {
                actor: ObjectId(1000 + u32::from(from) * 4 + i),
                behaviour: Behaviour::Move,
                attack_move: false,
                target: None,
                dest: Some(Target::Object(ObjectId(2000 + tick))),
            })
            .collect();
        Frames {
            stamp,
            ran: tick,
            echoes: (0..persons)
                .filter(|&s| s != from)
                .map(|slot| Echo {
                    slot,
                    stamp: stamp - 33,
                    hold: 10 + u32::from(slot),
                })
                .collect(),
            acks: vec![tick + 3; usize::from(persons)],
            hash_acks: vec![checkpoints; usize::from(persons)],
            first: tick,
            frames,
            first_hash: checkpoints.saturating_sub(1),
            hashes: if checkpoints == 0 {
                Vec::new()
            } else {
                vec![[checkpoints as u8; 32]]
            },
            report: None,
        }
    }

    /// The empty-frame case mirrors tests/hub.rs::bench_relay_forward.
    /// The populated case also exercises order, echo, ack and hash validation.
    #[test]
    #[ignore = "a bench: run it by hand in release"]
    #[allow(clippy::disallowed_types, clippy::disallowed_methods)]
    fn bench_relay_forward_bytes() {
        const ROOMS: usize = 2;
        const PERSONS: usize = 4;
        const TICKS: u32 = 60_000;
        for populated in [false, true] {
            let mut h = Hub::new(Limits::default(), Box::new(Seed(0x9e37_79b9_7f4a_7c15)));
            let rooms: Vec<_> = (0..ROOMS).map(|_| start_game(&mut h, PERSONS)).collect();
            let mut sent = 0u64;
            let mut spent = std::time::Duration::ZERO;
            let mut digest = 0xcbf2_9ce4_8422_2325u64;
            let mut out_bytes = 0u64;
            let mut outs = Vec::new();
            for t in 0..TICKS {
                let now = 1000 + u64::from(t) * 33;
                // Construct each input outside the timed interval and retain
                // one independent reference for the output and order checks.
                let inputs: [Bytes; PERSONS] = std::array::from_fn(|slot| {
                    let from = slot as u8;
                    let frames = if populated {
                        populated_frames(from, t, PERSONS as u8)
                    } else {
                        Frames {
                            ran: t,
                            first: t,
                            frames: vec![Frame::default()],
                            ..Frames::default()
                        }
                    };
                    Bytes::from(wire::encode(&Envelope {
                        from,
                        body: Body::Frames(frames),
                    }))
                });
                let messages: [_; ROOMS] = std::array::from_fn(|_| inputs.clone());
                let start = std::time::Instant::now();
                for (conns, room_msgs) in rooms.iter().zip(messages) {
                    for (&c, msg) in conns.iter().zip(room_msgs) {
                        h.receive_bytes(now, c, msg);
                        sent += 1;
                    }
                }
                let pending = h.drain_out(&mut outs);
                spent += start.elapsed();
                assert!(pending);
                let mut forwarded = outs.drain(..);
                for conns in &rooms {
                    for (&from, input) in conns.iter().zip(&inputs) {
                        for &recipient in conns.iter().filter(|&&id| id != from) {
                            let Some(Out::Send { to, bytes }) = forwarded.next() else {
                                panic!("missing forward at tick {t}");
                            };
                            assert_eq!(to, recipient);
                            assert_eq!(&bytes, input);
                            out_bytes += bytes.len() as u64;
                            // Same FNV-1a digest as the borrowed-input benchmark.
                            for b in to.to_le_bytes().into_iter().chain(bytes.iter().copied()) {
                                digest ^= u64::from(b);
                                digest = digest.wrapping_mul(0x0000_0100_0000_01b3);
                            }
                        }
                    }
                }
                assert_eq!(forwarded.next(), None);
                drop(forwarded);
                assert!(!h.drain_out(&mut outs));
            }
            println!(
                "relay forward (receive_bytes, populated={populated}): {ROOMS} rooms of {PERSONS}, {TICKS} ticks, {sent} messages in, {out_bytes} bytes out, {:.1} ns a message, digest {digest:016x}",
                spent.as_nanos() as f64 / sent as f64
            );
            assert_eq!(h.stats().forwarded, sent);
            assert_eq!(sent, u64::from(TICKS) * (ROOMS * PERSONS) as u64);
            let expected = if populated {
                0xf0aa_c37d_cf7d_09b5
            } else {
                0xf778_b5ba_13a8_0625
            };
            assert_eq!(digest, expected);
        }
    }
}
