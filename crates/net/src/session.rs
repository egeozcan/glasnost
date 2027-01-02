//! The lockstep session of one peer.
//!
//! The session is a state machine with no I/O: the caller hands it the
//! bytes that arrived ([`Session::receive`]), asks it for the bytes to send
//! ([`Session::poll`]), gives it the local person's orders
//! ([`Session::submit`]) and asks it to run the next tick when the caller's
//! pacer says one is due ([`Session::step`]). Every call takes the caller's
//! clock in milliseconds; the session reads no clock of its own.
//!
//! **Frames.** Frame *n* of a slot is that slot's input for tick *n*
//! (ticks counted from 0, the session's first tick). A peer that has run
//! *k* ticks with delay *D* has made its frames 0 to *k* + *D* − 1: at the
//! start it makes frames 0 to *D* − 1, empty, and after each tick it makes
//! the frames up to the new horizon, the person's orders since the last
//! frame going into the first of them (the others are empty). A frame is
//! made once and never changes; it is sent again, byte for byte, until
//! every other peer has acknowledged it, and a receiver keeps the first copy
//! of each (slot, frame) and drops the rest. When the delay falls, a peer
//! makes no frame until its horizon is behind it again, and the orders wait
//! for that frame.
//!
//! **The tick rule.** Tick *n* runs only when frame *n* of every live
//! person's slot is in. Its orders are issued in slot order, and within a
//! slot in the order the person gave them; then the game steps (our AI
//! thinks inside the step, for the computer slots, on every peer). So a peer
//! that has run *k* ticks can be at most the delay ahead of the slowest
//! live peer: no peer runs tick *k* + *D* before the slowest has run tick
//! *k*.
//!
//! **The delay.** From tick *n* + 1 on, the delay is the largest proposal in
//! the frames of tick *n* (see [`crate::delay`]). Every peer holds exactly
//! those frames when it runs *n*, so all switch on the same tick.
//!
//! **State hashes.** After every `hash_every` ticks a peer takes the game's
//! state hash (checkpoint *c* after tick (*c* + 1) × `hash_every` − 1) and
//! sends it, again until acknowledged. Each peer compares every other
//! peer's hash with its own and reports a difference as
//! [`Event::Desync`]. [`Session::agreed`] counts the checkpoints every live
//! peer has matched, which bounds the evidence a desync report keeps
//! ([`crate::desync`], N4); a peer's report digest rides in its frames
//! ([`Session::set_report`], [`Event::Report`]).
//!
//! **Drops, the grace period and rejoins (N5).** Each person's slot has a
//! [`Life`]: the frames of it that count, from `from` to before `until`.
//! The relay's [`Body::Dropped`] ends a slot's frames at `kept`, the same
//! number on every peer; unless the slot rejoins, every peer issues
//! [`Order::Surrender`] in its house's name on tick `kept + grace_ticks`
//! (the start values' [`Params::grace_ticks`]), at the slot's place in the
//! slot order, so the surrender is part of that tick's orders everywhere
//! (S-0414 claim 11's surrender, the same order a person gives). No message
//! asks for it, so no peer can forge one. A rejoining peer is sent the game
//! by a live peer the relay picks ([`Body::Serve`], [`Session::catch_up`],
//! [`Session::rejoin`]), runs the ticks since unpaced, and is readmitted by a
//! marker in the next frame of the peer the relay asks ([`Body::Resume`],
//! [`Frame::resume`]): when that frame is of tick *n*, every peer awaits the
//! slot's frames again from `max(n + max_delay + 1, kept)` on, which no peer
//! has run when it runs *n*, and the surrender is off if it was not due by
//! tick *n*. The rejoin protocol and the grace period are our own design.
//!
//! **Direct links (N7).** A peer may also get another peer's frames on a
//! WebRTC data channel ([`Session::receive_via`] with [`Via::Direct`]), as
//! well as through the relay. The first copy of a frame wins, as always.
//! From a data channel the session takes only [`Body::Frames`] whose sender
//! byte is the channel's slot, while that slot is live and not leaving, and
//! of those frames only the ones without a readmission marker and less than
//! [`Session::lead`] ahead of the frames of that slot the relay has passed
//! on (its *relay frontier*). It keeps the frames it ran from a direct copy
//! the relay has not passed on yet, so that when the slot leaves and the
//! relay asks ([`Body::Closing`]) it can answer with every frame of the
//! slot it holds or ran beyond what the relay forwarded ([`Body::Held`]).
//! The relay passes the answers on to everyone before its
//! [`Body::Dropped`], so `kept` counts every frame any peer ran. A relay
//! copy that differs from the direct copy of the same frame is reported
//! ([`Event::Conflicting`]): the sender told two stories. Our own design.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use glasnost_sim::orders::Order;
use glasnost_sim::world::HouseId;
use serde::{Deserialize, Serialize};

use crate::delay::{Control, MAX_RTT_MS, Rtt};
use crate::sim::Simulation;
use crate::start::{Field, Params, SlotKind, StartInfo};
use crate::wire::{self, Body, Echo, Envelope, Frame, Frames, FramesRef, Hash, Report, WireError};

/// A wait counts as a late frame only while this peer is at most this many
/// ticks ahead of the slowest other peer (estimates are off by a tick).
// nocite: our own netcode
pub const AHEAD_SLACK: i64 = 1;

/// The peer's own settings, which need not agree between peers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// The caller's paced tick period, in milliseconds (from the game
    /// speed); the delay is worked out in ticks of this length.
    pub tick_ms: u32,
    /// How long to wait before sending unacknowledged frames, a start or a
    /// keep-alive again, in milliseconds.
    pub resend_ms: u32,
    /// How long a peer may stay unheard before [`Event::Silent`], in
    /// milliseconds.
    pub silent_ms: u32,
    /// Ticks with no wait and no delay change before a lower proposal.
    pub calm_ticks: u32,
}

impl Config {
    /// Settings for a tick period of `tick_ms`, the others at our defaults.
    pub fn new(tick_ms: u32) -> Self {
        Self {
            tick_ms: tick_ms.max(1),
            resend_ms: tick_ms.max(1),
            silent_ms: 5_000, // nocite: our own netcode
            calm_ticks: 90,   // nocite: our own netcode
        }
    }
}

/// Where the session is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Waiting for the start values of every other person's peer.
    Handshake,
    /// Running ticks.
    Running,
    /// A start was refused; the session never runs.
    Refused {
        /// The slot whose start differs (or claims a wrong slot).
        slot: u8,
        /// The first differing value.
        field: Field,
    },
}

/// A slot's state hash at a checkpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotHash {
    /// The slot.
    pub slot: u8,
    /// Its hash.
    pub hash: Hash,
}

/// What happened, for the caller (the client's notices, N4's desync
/// report, N5's drop handling).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Every other peer's start values match ours; ticks may run.
    Started,
    /// A start was refused: `slot`'s `field` differs from ours.
    Refused {
        /// The slot.
        slot: u8,
        /// The first differing value.
        field: Field,
    },
    /// The frames of `tick` changed the delay, from tick `tick` + 1 on.
    DelayChanged {
        /// The tick whose frames changed it.
        tick: u32,
        /// The delay before.
        from: u8,
        /// The delay after.
        to: u8,
    },
    /// Two peers' state hashes differ after `tick`.
    Desync {
        /// The last tick the hashes cover.
        tick: u32,
        /// Ours.
        mine: SlotHash,
        /// The other peer's.
        theirs: SlotHash,
    },
    /// Nothing heard from `slot` for `ms` milliseconds.
    Silent {
        /// The slot.
        slot: u8,
        /// Milliseconds since it was last heard.
        ms: u64,
    },
    /// `slot` is heard again after [`Event::Silent`].
    Heard {
        /// The slot.
        slot: u8,
    },
    /// `slot` left the session: its frames from `kept` on are empty. Its
    /// house surrenders on tick `kept + grace_ticks` unless it rejoins
    /// before ([`Session::surrender_at`]).
    Dropped {
        /// The slot.
        slot: u8,
        /// How many of its frames count.
        kept: u32,
    },
    /// The relay asks this peer to send the game to `slot`'s rejoining peer
    /// (N5): the caller sends [`Session::catch_up`] and the game's save
    /// ([`crate::rejoin`]).
    Serve {
        /// The rejoining slot.
        slot: u8,
    },
    /// `slot` is back: its frames count again from `from` on, and its
    /// surrender is off. Ours too, for a rejoining peer.
    Resumed {
        /// The slot.
        slot: u8,
        /// Its first frame that counts.
        from: u32,
    },
    /// `slot`'s grace period ran out: its house surrendered on `tick`.
    Surrendered {
        /// The slot.
        slot: u8,
        /// The tick whose orders hold the surrender.
        tick: u32,
    },
    /// `slot` has written a desync report of the mismatch after `tick`;
    /// its bundle's bytes have the SHA-256 `digest` (N4). Reported once per
    /// report a peer sends.
    Report {
        /// The slot.
        slot: u8,
        /// The tick of the mismatch it reports.
        tick: u32,
        /// The digest of its bundle.
        digest: Hash,
    },
    /// `slot` is leaving and had direct links (N7): the relay asked which
    /// of its frames this peer holds. Its direct link is no longer used.
    Closing {
        /// The slot.
        slot: u8,
    },
    /// Two copies of `slot`'s frame `frame` differ (N7): one came on a
    /// direct link, the other through the relay. The first one counts here,
    /// so the peers may have run different orders.
    Conflicting {
        /// The slot.
        slot: u8,
        /// The frame's number.
        frame: u32,
    },
    /// A message could not be used.
    BadMessage {
        /// Why.
        reason: String,
    },
}

/// One order a tick applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    /// The slot whose frame held it.
    pub slot: u8,
    /// The slot's house.
    pub house: HouseId,
    /// The order.
    pub order: Order,
    /// Whether the simulation took it.
    pub taken: bool,
}

/// One tick the session ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tick {
    /// The tick's number (0 for the first).
    pub tick: u32,
    /// The delay from the next tick on.
    pub delay: u8,
    /// The orders applied, in the order they were issued.
    pub orders: Vec<Applied>,
    /// The state hash, when this tick ends a checkpoint.
    pub hash: Option<Hash>,
    /// The saved game the hash was taken from, when this tick ends a
    /// checkpoint and the caller asked for a checkpoint save
    /// ([`crate::Simulation::checkpoint`]): the desync evidence's snapshot,
    /// so the state is not serialized twice (#565).
    pub saved: Option<std::sync::Arc<Vec<u8>>>,
}

/// Which frames of a person's slot count (N5): the same on every peer,
/// tick for tick.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Life {
    /// Its frames count from this number on: 0, or the first after a
    /// rejoin.
    pub from: u32,
    /// It dropped: its frames from this number on are empty and not
    /// awaited.
    pub until: Option<u32>,
    /// Drops the relay reported after readmissions this peer has not run
    /// to yet, in order: each takes effect with the next readmission. A
    /// queue, since the slot can be readmitted and drop again more than
    /// once before this peer runs the first marker (#488).
    pub next_until: Vec<u32>,
    /// Its house surrendered when the grace period ran out.
    pub surrendered: bool,
}

impl Life {
    /// Whether the slot is in the session (not dropped).
    pub fn live(&self) -> bool {
        self.until.is_none()
    }

    /// Whether its frame for `tick` is awaited.
    pub fn needs(&self, tick: u32) -> bool {
        tick >= self.from && self.until.is_none_or(|u| tick < u)
    }

    /// The tick its house surrenders on, with a grace period of `grace`
    /// ticks, while it is dropped and has not surrendered.
    pub fn surrender_at(&self, grace: u32) -> Option<u32> {
        if self.surrendered {
            return None;
        }
        self.until.map(|u| u.saturating_add(grace))
    }
}

/// One person's slot as a rejoining peer needs it (N5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotCatchup {
    /// The slot.
    pub slot: u8,
    /// Which of its frames count.
    pub life: Life,
    /// How many of its frames the sender holds or has run, from 0 without
    /// a gap.
    pub have: u32,
    /// Its frames the sender holds and has not run, by number.
    pub frames: Vec<(u32, Frame)>,
    /// How many of its frames, from 0 without a gap, the sender knows the
    /// relay has passed on (N7: its relay frontier; for the sender's own
    /// slot, the frames it has sent).
    pub relayed: u32,
}

/// What a rejoining peer's session starts from (N5): the sender's session
/// after `ran` ticks, beside the game's save after the same ticks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catchup {
    /// Ticks run.
    pub ran: u32,
    /// The delay in effect.
    pub delay: u8,
    /// Every person's slot, the sender's too, in slot order.
    pub slots: Vec<SlotCatchup>,
}

/// Which way a message came (N7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    /// Through the relay's WebSocket: every message of the protocol.
    Relay,
    /// On the direct link opened for this slot: only that slot's frames.
    Direct(u8),
}

/// How another peer's frames came (N7, counts for the soak's numbers).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Paths {
    /// Frames whose first copy came on the direct link.
    pub direct_first: u64,
    /// Frames whose first copy came through the relay (or a drop's
    /// [`Body::Held`]).
    pub relay_first: u64,
    /// Direct copies not taken: too far ahead of the relay frontier, or
    /// carrying a readmission marker.
    pub gated: u64,
    /// Frames whose two copies differed.
    pub conflicts: u64,
    /// The slot's relay frontier: how many of its frames, from 0 without a
    /// gap, came through the relay (or are counted as passed on by it).
    pub relay_top: u32,
}

/// What we know of another person's peer.
#[derive(Clone, Debug, Default)]
struct Remote {
    /// Its start values matched ours.
    started: bool,
    /// It has sent frames (so it has accepted every start, ours too).
    running_seen: bool,
    /// Its frames not yet run, by number.
    frames: BTreeMap<u32, Frame>,
    /// How many of its frames we hold or have run, from 0 without a gap.
    have: u32,
    /// How many of our frames it holds, from 0 without a gap.
    acked: u32,
    /// Its checkpoint hashes not yet compared, by checkpoint.
    hashes: BTreeMap<u32, Hash>,
    /// How many of its checkpoint hashes we have, from 0 without a gap.
    hash_have: u32,
    /// How many of its checkpoint hashes we have compared with ours.
    compared: u32,
    /// How many of its checkpoint hashes, from 0 without a gap, equal ours.
    agreed: u32,
    /// The last desync report it told us of.
    report: Option<Report>,
    /// How many of our checkpoint hashes it holds.
    hash_acked: u32,
    /// The ticks it says it has run.
    ran: u32,
    /// When we last heard from it.
    last_heard: Option<u64>,
    /// Reported silent and not heard since.
    silent: bool,
    /// Its latest stamp and when we received it.
    echo: Option<(u32, u64)>,
    /// The latest of our stamps it echoed that we took a round trip from.
    sampled: Option<u32>,
    /// Round trip to it.
    rtt: Rtt,
    /// Which of its frames count.
    life: Life,
    /// We send the game to its rejoining peer (N5): our frames are kept
    /// until it acknowledges them.
    served: bool,
    /// Its frames that came while it was still away here: the relay
    /// readmitted it with a marker we have not run yet (N5). They count
    /// once we readmit it, from its first frame that counts on.
    early: BTreeMap<u32, Frame>,
    /// The relay frontier (N7): its frames, from 0 without a gap, that came
    /// through the relay or count as passed on by it.
    relay_top: u32,
    /// Its frames we ran from or at the relay frontier on: their relay copy
    /// has not come yet (N7). Kept for the relay's drop round and to compare
    /// with the relay copy.
    retained: BTreeMap<u32, Frame>,
    /// The relay is asking about its frames (it is leaving, N7): its direct
    /// link is not used.
    closing: bool,
    /// How its frames came.
    paths: Paths,
    /// The latest frame of it whose two copies differed, reported.
    conflicted: Option<u32>,
}

/// How far a direct copy of a slot's frame may be ahead of that slot's
/// relay frontier and still be taken, in frames, under `params` (N7): eight
/// largest delays, several seconds of frames at any game speed. The relay
/// takes no longer answer to a drop round.
pub fn lead(params: &Params) -> u32 {
    8 * u32::from(params.max_delay) // nocite: our own netcode (several seconds of frames at any game speed)
}

/// The most frames in one part of a [`Body::Held`] (N7): a part stays far
/// below the relay's message limit with a person's orders in every frame.
// nocite: our own netcode
pub const HELD_PART: usize = 32;

/// The most bytes of frames in one message (#492): with the rest of a
/// frames message ([`MESSAGE_HASHES`] hashes, and acknowledgements and
/// echoes for each slot) it stays under the relay's message limit
/// (64 KiB). A frame holds at most [`wire::MAX_FRAME_ORDERS`] orders of a
/// bounded size, far below this, so every frame fits in a message.
// design: net (#492)
pub const FRAME_BYTES: usize = 48 * 1024;

/// The most checkpoint hashes in one frames message (#492); a peer short
/// of more gets the rest in the next ones, as it acknowledges these.
// design: net (#492)
pub const MESSAGE_HASHES: usize = 256;

/// One of our own immutable frames together with its cached postcard encoded
/// byte length, so [`Session::frames_messages`] partitions without
/// re-serializing or cloning frames.
#[derive(Clone, Debug)]
struct OwnFrame {
    frame: Frame,
    encoded_len: usize,
}

impl OwnFrame {
    fn new(frame: Frame) -> Self {
        let encoded_len =
            postcard::serialize_with_flavor(&frame, postcard::ser_flavors::Size::default())
                .unwrap_or(0);
        Self { frame, encoded_len }
    }
}

/// `frames` in consecutive parts of at most `most` frames and
/// [`FRAME_BYTES`] encoded bytes, a frame larger than that alone; one empty
/// part when there are none (#492).
fn frame_parts(frames: Vec<Frame>, most: usize) -> Vec<Vec<Frame>> {
    let mut out = vec![Vec::new()];
    let mut bytes = 0;
    for fr in frames {
        let n = postcard::serialize_with_flavor(&fr, postcard::ser_flavors::Size::default())
            .unwrap_or(0);
        let part = out.last_mut().expect("at least one part");
        if !part.is_empty() && (part.len() >= most || bytes + n > FRAME_BYTES) {
            out.push(Vec::new());
            bytes = 0;
        }
        bytes += n;
        out.last_mut().expect("at least one part").push(fr);
    }
    out
}

/// The [`Body::Held`] messages from `from` (a slot, or [`wire::RELAY`]) of
/// `slot`'s frames from `first` on, in parts of at most [`HELD_PART`]
/// frames and [`FRAME_BYTES`] bytes of them (#492); one empty part when
/// there are none.
pub fn held_parts(from: u8, slot: u8, first: u32, frames: Vec<Frame>) -> Vec<Vec<u8>> {
    let parts = frame_parts(frames, HELD_PART);
    let count = parts.len();
    let mut at = first;
    let mut out = Vec::with_capacity(count);
    for (i, part) in parts.into_iter().enumerate() {
        let n = part.len() as u32;
        out.push(wire::encode(&Envelope {
            from,
            body: Body::Held {
                slot,
                first: at,
                frames: part,
                last: i + 1 == count,
            },
        }));
        at = at.saturating_add(n);
    }
    out
}

/// Whether stamp `a` is later than stamp `b` (stamps are milliseconds that
/// wrap).
fn newer(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

impl Remote {
    fn live(&self) -> bool {
        self.life.live()
    }

    /// Whether its frame for `tick` is needed.
    fn needs(&self, tick: u32) -> bool {
        self.life.needs(tick)
    }

    /// Whether our frames are kept for it until it acknowledges them.
    fn recipient(&self) -> bool {
        self.live() || self.served
    }
}

/// Outbound reliable lobby control message queued by [`Session`] when an
/// ordered mission readmission ask cannot emit a timely marker (`#631` R4 P1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MissionNoMarkerReply {
    /// Hub-generated game instance ID.
    pub instance: [u8; 16],
    /// Dropped human slot whose readmission was asked.
    pub slot: u8,
    /// Serve attempt ID matching [`crate::lobby::FromRelay::MissionReadmitAsk`].
    pub serve: u32,
    /// Whether the cutoff was horizon (`frame >= S`) or donor terminal.
    pub kind: crate::lobby::wire::NoMarkerKind,
    /// Donor `next_frame` index `m` when the ask was cancelled.
    pub frame: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MissionReadmitAsk {
    instance: [u8; 16],
    slot: u8,
    serve: u32,
    surrender_at: u32,
}

#[derive(Clone, Debug)]
struct MissionCheckpoints {
    match_digest: [u8; 32],
    count: u32,
    chain: [u8; 32],
    prefix: [u8; 32],
    tail: VecDeque<Hash>,
}

/// The lockstep session of one peer.
#[derive(Clone, Debug)]
pub struct Session {
    cfg: Config,
    info: StartInfo,
    params: Params,
    me: u8,
    phase: Phase,
    remotes: BTreeMap<u8, Remote>,
    /// Ticks run.
    ran: u32,
    /// The delay in effect.
    delay: u8,
    /// Our frames still needed (to run or to resend), by number.
    mine: BTreeMap<u32, OwnFrame>,
    /// How many frames we have made.
    next_frame: u32,
    /// The person's orders for the next frame we make.
    queued: Vec<Order>,
    /// Our checkpoint hashes still needed, by checkpoint.
    my_hashes: BTreeMap<u32, Hash>,
    /// How many checkpoint hashes we have taken.
    hashes_made: u32,
    /// A relayed frames message may start its hashes past checkpoints we
    /// lack up to this one: those its sender let go while it did not count
    /// us live, the checkpoints of the frame window when we were last
    /// readmitted (#494).
    skip_hashes: u32,
    /// Our desync report, once written (N4).
    report: Option<Report>,
    ctrl: Control,
    events: VecDeque<Event>,
    dirty: bool,
    last_frames_sent: Option<u64>,
    last_start_sent: Option<u64>,
    started_at: Option<u64>,
    /// Which of our own frames count (N5: a rejoining peer's are away
    /// until it is readmitted).
    my_life: Life,
    /// A slot the relay asked us to readmit: the next frame we make
    /// carries it.
    pending_resume: Option<u8>,
    /// Slots the relay asked us to serve before we started.
    pending_serve: Vec<u8>,
    /// Drop rounds to answer (N7): the leaving slot and the frames of it
    /// the relay forwarded.
    answers: Vec<(u8, u32)>,
    /// How many of our frames, from 0, went out in a frames message (all
    /// of which the caller sends through the relay, N7).
    sent_top: u32,
    /// The caller's clock at its latest call.
    clock: u64,
    /// Rolling periodic checkpoint chain & 4096-hash ring for co-op mission
    /// sessions (`#631` R5 / R2 P1).
    mission_checkpoints: Option<MissionCheckpoints>,
    /// Sticky veto latched directly inside `Session` on desync, conflicting
    /// frames, or remote desync report so evidence survives disconnect before
    /// `take_events` drains (`#631` R2 P1).
    mission_veto: Option<String>,
    /// Active ordered mission readmission ask (`#631` R4 P1).
    mission_readmit: Option<MissionReadmitAsk>,
    /// Whether this mission session has reached terminal outcome.
    mission_terminal: bool,
    /// Reliable `ToRelay::MissionNoMarker` replies queued for the caller.
    mission_no_markers: VecDeque<MissionNoMarkerReply>,
    /// Serve IDs already handled by `set_mission_readmit_ask` (prevents
    /// duplicate control messages from re-arming an ask).
    seen_mission_serves: BTreeSet<u32>,
}

impl Session {
    /// A session for the peer of slot `me` (a person's slot of the table),
    /// starting from `info`, with the caller's clock at `now_ms`. A table
    /// that reaches the relay's sender id ([`wire::RELAY`]) is refused on
    /// the field *slot table*.
    pub fn new(cfg: Config, info: StartInfo, me: u8, now_ms: u64) -> Result<Self, Field> {
        if info.slots.len() > usize::from(wire::RELAY) {
            return Err(Field::Slots);
        }
        if !info.is_human(me) {
            return Err(Field::Slot);
        }
        let params = info.params.sane();
        let remotes = info
            .slots
            .iter()
            .enumerate()
            .filter(|(i, s)| s.kind == SlotKind::Human && *i != usize::from(me))
            .map(|(i, _)| (i as u8, Remote::default()))
            .collect();
        let mut s = Self {
            cfg,
            info,
            params,
            me,
            phase: Phase::Handshake,
            remotes,
            ran: 0,
            delay: params.initial_delay,
            mine: BTreeMap::new(),
            next_frame: 0,
            queued: Vec::new(),
            my_hashes: BTreeMap::new(),
            hashes_made: 0,
            skip_hashes: 0,
            report: None,
            ctrl: Control::default(),
            events: VecDeque::new(),
            dirty: false,
            last_frames_sent: None,
            last_start_sent: None,
            started_at: None,
            my_life: Life::default(),
            pending_resume: None,
            pending_serve: Vec::new(),
            answers: Vec::new(),
            sent_top: 0,
            clock: now_ms,
            mission_checkpoints: None,
            mission_veto: None,
            mission_readmit: None,
            mission_terminal: false,
            mission_no_markers: VecDeque::new(),
            seen_mission_serves: BTreeSet::new(),
        };
        s.maybe_start(now_ms);
        Ok(s)
    }

    /// A co-op campaign mission session seeded with rolling periodic
    /// checkpoint tracking from `match_digest` (`#631` R5 / R2 P1).
    pub fn new_mission(
        cfg: Config,
        info: StartInfo,
        me: u8,
        now_ms: u64,
        match_digest: [u8; 32],
    ) -> Result<Self, Field> {
        let mut s = Self::new(cfg, info, me, now_ms)?;
        let seed = crate::rejoin::mission_chain_seed(match_digest);
        s.mission_checkpoints = Some(MissionCheckpoints {
            match_digest,
            count: 0,
            chain: seed,
            prefix: seed,
            tail: VecDeque::new(),
        });
        Ok(s)
    }

    /// Rejoin a co-op campaign mission session, validating and restoring the
    /// transferred [`crate::rejoin::MissionCheckpointHistory`] before any
    /// catch-up or live ticks execute (`#631` R5 / R2 P1).
    #[allow(clippy::too_many_arguments)]
    pub fn rejoin_with_mission_history(
        cfg: Config,
        info: StartInfo,
        me: u8,
        catch: &Catchup,
        history: &crate::rejoin::MissionCheckpointHistory,
        expected_match_digest: [u8; 32],
        save_hash: Hash,
        now_ms: u64,
    ) -> Result<Self, crate::rejoin::RejoinError> {
        let params = info.params.sane();
        history.validate(
            params.hash_every,
            expected_match_digest,
            save_hash,
            catch.ran,
        )?;
        let mut s = Self::rejoin(cfg, info, me, catch, now_ms)
            .map_err(|f| crate::rejoin::RejoinError::Format(format!("invalid catch-up {f}")))?;
        s.mission_checkpoints = Some(MissionCheckpoints {
            match_digest: history.match_digest,
            count: history.count,
            chain: history.chain,
            prefix: history.prefix,
            tail: history.tail.iter().copied().collect(),
        });
        Ok(s)
    }

    /// Whether rolling mission checkpoint history tracking is active.
    pub fn has_mission_history(&self) -> bool {
        self.mission_checkpoints.is_some()
    }

    /// Current `(checkpoint_count, chain_digest)` for a mission session.
    pub fn mission_chain(&self) -> Option<(u32, [u8; 32])> {
        self.mission_checkpoints
            .as_ref()
            .map(|mc| (mc.count, mc.chain))
    }

    /// Snapshot of the rolling mission checkpoint history (with zeroed
    /// `integrity`; bind `save_hash` via [`crate::rejoin::MissionCheckpointHistory::with_integrity`]
    /// or [`Self::mission_checkpoint_history_for`] before wire transfer).
    pub fn mission_checkpoint_history(&self) -> Option<crate::rejoin::MissionCheckpointHistory> {
        let mc = self.mission_checkpoints.as_ref()?;
        Some(crate::rejoin::MissionCheckpointHistory {
            match_digest: mc.match_digest,
            count: mc.count,
            chain: mc.chain,
            prefix: mc.prefix,
            tail: mc.tail.iter().copied().collect(),
            integrity: [0; 32],
        })
    }

    /// Snapshot of the rolling mission checkpoint history bound to
    /// `(save_hash, self.ran)` via its integrity digest.
    pub fn mission_checkpoint_history_for(
        &self,
        save_hash: Hash,
    ) -> Option<crate::rejoin::MissionCheckpointHistory> {
        self.mission_checkpoint_history()
            .map(|h| h.with_integrity(save_hash, self.ran))
    }

    /// Sticky mission veto latched directly inside `Session` on desync,
    /// conflicting frames, or remote desync evidence (`#631` R2 P1).
    pub fn mission_veto(&self) -> Option<&str> {
        self.mission_veto.as_deref()
    }

    /// Latch a sticky mission veto reason if none is recorded yet.
    pub fn latch_mission_veto(&mut self, reason: impl Into<String>) {
        if self.mission_veto.is_none() {
            self.mission_veto = Some(reason.into());
        }
    }

    /// Deliver an ordered [`crate::lobby::FromRelay::MissionReadmitAsk`] from
    /// Hub to this donor session (`#631` R4 P1).
    ///
    /// Checks `next_frame` immediately against `surrender_at` and terminal
    /// state: if `next_frame >= surrender_at` or already terminal, cancels
    /// irreversibly and queues a [`MissionNoMarkerReply`] without ever
    /// creating a late marker.
    pub fn set_mission_readmit_ask(
        &mut self,
        instance: [u8; 16],
        slot: u8,
        serve: u32,
        surrender_at: u32,
    ) {
        let Some(r) = self.remotes.get(&slot) else {
            self.bad(format!(
                "a mission readmission ask for slot {slot}, not another person's slot"
            ));
            return;
        };
        if r.live() || r.life.surrendered {
            return;
        }
        if !self.seen_mission_serves.insert(serve) {
            return;
        }
        if self.mission_readmit.is_some() {
            return;
        }
        if self.next_frame >= surrender_at {
            self.mission_no_markers.push_back(MissionNoMarkerReply {
                instance,
                slot,
                serve,
                kind: crate::lobby::wire::NoMarkerKind::Horizon,
                frame: self.next_frame,
            });
            return;
        }
        if self.mission_terminal {
            self.mission_no_markers.push_back(MissionNoMarkerReply {
                instance,
                slot,
                serve,
                kind: crate::lobby::wire::NoMarkerKind::Terminal,
                frame: self.next_frame,
            });
            return;
        }
        self.mission_readmit = Some(MissionReadmitAsk {
            instance,
            slot,
            serve,
            surrender_at,
        });
    }

    /// Mark this donor session as having reached its final terminal outcome
    /// (`#631` R4 P1).
    ///
    /// Any pending mission readmission ask that did not already emit a marker
    /// into a frame (including unflushed frames) is cancelled irreversibly and
    /// queued as a [`MissionNoMarkerReply`]. Already-emitted legitimate
    /// markers remain queued and continue flushing via [`Session::poll`].
    pub fn mark_mission_terminal(&mut self) {
        self.mission_terminal = true;
        if let Some(ask) = self.mission_readmit.take() {
            let kind = if self.next_frame >= ask.surrender_at {
                crate::lobby::wire::NoMarkerKind::Horizon
            } else {
                crate::lobby::wire::NoMarkerKind::Terminal
            };
            self.mission_no_markers.push_back(MissionNoMarkerReply {
                instance: ask.instance,
                slot: ask.slot,
                serve: ask.serve,
                kind,
                frame: self.next_frame,
            });
        }
    }

    /// Drain queued reliable `ToRelay::MissionNoMarker` replies, oldest first.
    pub fn take_mission_no_markers(&mut self) -> Vec<MissionNoMarkerReply> {
        self.mission_no_markers.drain(..).collect()
    }

    /// The session of a rejoining peer of slot `me` (N5), from what a live
    /// peer sent ([`Session::catch_up`]) after `catch.ran` ticks: running,
    /// its own slot still away. It runs the ticks since as their frames
    /// come (unpaced, as fast as the caller likes), makes no frame of its
    /// own and is readmitted by a peer's [`Frame::resume`], when
    /// [`Event::Resumed`] names its slot. A catch-up that does not fit the
    /// slot table is refused on [`Field::Slots`], one whose slot of ours is
    /// not away on [`Field::Slot`].
    pub fn rejoin(
        cfg: Config,
        info: StartInfo,
        me: u8,
        catch: &Catchup,
        now_ms: u64,
    ) -> Result<Self, Field> {
        let mut s = Self::new(cfg, info, me, now_ms)?;
        let ran = catch.ran;
        let every = s.params.hash_every;
        s.phase = Phase::Running;
        s.started_at = Some(now_ms);
        s.events.clear();
        s.mine.clear();
        s.ran = ran;
        s.delay = catch.delay.clamp(s.params.min_delay, s.params.max_delay);
        s.hashes_made = ran / every;
        if catch.slots.len() != s.remotes.len() + 1 {
            return Err(Field::Slots);
        }
        let mut seen = BTreeSet::new();
        for sc in &catch.slots {
            if !s.info.is_human(sc.slot) || !seen.insert(sc.slot) {
                return Err(Field::Slots);
            }
            let held = sc
                .frames
                .iter()
                .filter(|(t, _)| *t >= ran && sc.life.needs(*t))
                .map(|(t, f)| (*t, f.clone()));
            if sc.slot == me {
                let Some(until) = sc.life.until.filter(|_| !sc.life.surrendered) else {
                    return Err(Field::Slot);
                };
                s.my_life = sc.life.clone();
                s.mine = held.map(|(t, f)| (t, OwnFrame::new(f))).collect();
                s.next_frame = until;
            } else {
                let r = s.remotes.get_mut(&sc.slot).ok_or(Field::Slots)?;
                r.frames = held.collect();
                r.life = sc.life.clone();
                r.have = sc.have.max(ran);
                while r.frames.contains_key(&r.have) {
                    r.have += 1;
                }
                // The relay copies forwarded before this peer connected
                // never come: the sender's frontier stands for them (N7).
                r.relay_top = sc.relayed;
            }
        }
        let until = s.next_frame;
        let made = s.hashes_made;
        for r in s.remotes.values_mut() {
            r.started = true;
            r.running_seen = true;
            r.acked = until;
            r.ran = ran;
            r.last_heard = Some(now_ms);
            r.hash_have = made;
            r.compared = made;
            r.agreed = made;
            r.hash_acked = made;
        }
        Ok(s)
    }

    /// What a rejoining peer's session starts from ([`Session::rejoin`]):
    /// this session after the ticks it has run, which the caller sends
    /// with the game's save after the same ticks (N5). `None` before the
    /// session runs.
    pub fn catch_up(&self) -> Option<Catchup> {
        if self.phase != Phase::Running {
            return None;
        }
        let ran = self.ran;
        let mut slots = Vec::new();
        for (i, slot) in self.info.slots.iter().enumerate() {
            let s = i as u8;
            if slot.kind != SlotKind::Human {
                continue;
            }
            let (life, have, frames, relayed) = if s == self.me {
                (
                    self.my_life.clone(),
                    self.next_frame,
                    self.mine
                        .range(ran..)
                        .map(|(&t, f)| (t, f.frame.clone()))
                        .collect(),
                    self.sent_top,
                )
            } else {
                let Some(r) = self.remotes.get(&s) else {
                    continue;
                };
                (
                    r.life.clone(),
                    r.have,
                    r.frames
                        .range(ran..)
                        .map(|(&t, f)| (t, f.clone()))
                        .collect(),
                    r.relay_top,
                )
            };
            slots.push(SlotCatchup {
                slot: s,
                life,
                have,
                frames,
                relayed,
            });
        }
        Some(Catchup {
            ran,
            delay: self.delay,
            slots,
        })
    }

    /// The lockstep parameters (made usable).
    pub fn params(&self) -> &Params {
        &self.params
    }

    /// Which frames of person's slot `slot` count (ours too).
    pub fn life(&self, slot: u8) -> Option<Life> {
        if slot == self.me {
            return Some(self.my_life.clone());
        }
        self.remotes.get(&slot).map(|r| r.life.clone())
    }

    /// The tick `slot`'s house surrenders on, while it is dropped and has
    /// not surrendered (N5).
    pub fn surrender_at(&self, slot: u8) -> Option<u32> {
        self.life(slot)?.surrender_at(self.params.grace_ticks)
    }

    /// Whether this is a rejoining peer not yet readmitted (N5): it runs
    /// the ticks it missed and makes no frame.
    pub fn catching_up(&self) -> bool {
        !self.my_life.live() && !self.my_life.surrendered
    }

    /// The slots whose rejoining peer this peer sends the game to (N5).
    pub fn serving(&self) -> Vec<u8> {
        self.remotes
            .iter()
            .filter(|(_, r)| r.served)
            .map(|(&s, _)| s)
            .collect()
    }

    /// Our slot.
    pub fn me(&self) -> u8 {
        self.me
    }

    /// Our start values.
    pub fn info(&self) -> &StartInfo {
        &self.info
    }

    /// Where the session is.
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Ticks run.
    pub fn ran(&self) -> u32 {
        self.ran
    }

    /// The delay in effect.
    pub fn delay(&self) -> u8 {
        self.delay
    }

    /// How many frames this peer has made (its horizon).
    pub fn frames_made(&self) -> u32 {
        self.next_frame
    }

    /// The smoothed round trip to `slot`, in milliseconds.
    pub fn rtt(&self, slot: u8) -> Option<u32> {
        self.remotes.get(&slot).and_then(|r| r.rtt.smoothed())
    }

    /// How far a direct copy of a slot's frame may be ahead of that slot's
    /// relay frontier and still be taken, in frames (N7): eight largest
    /// delays. A relay path that falls further behind holds the game back,
    /// and a drop round never has more frames to gather.
    pub fn lead(&self) -> u32 {
        lead(&self.params)
    }

    /// How `slot`'s frames came (N7).
    pub fn paths(&self, slot: u8) -> Option<Paths> {
        self.remotes.get(&slot).map(|r| Paths {
            relay_top: r.relay_top,
            ..r.paths
        })
    }

    /// Whether a direct link to `slot` may be used (N7): it is another
    /// person's live slot, not leaving, and this peer is not catching up.
    pub fn direct_ok(&self, slot: u8) -> bool {
        self.phase == Phase::Running
            && self.my_life.live()
            && self
                .remotes
                .get(&slot)
                .is_some_and(|r| r.live() && !r.closing)
    }

    /// How many ticks this peer is ahead of the slowest live other peer, by
    /// estimate: the other's ticks run as it last reported them, plus the
    /// ticks it ran since by our clock and half a round trip. A pacer may
    /// stretch its tick period while this is above 1 (N3); the session
    /// itself uses it to tell a late frame from a wait of a peer that is
    /// ahead.
    pub fn ahead(&self, now_ms: u64) -> i64 {
        let tick = u64::from(self.cfg.tick_ms.max(1));
        self.remotes
            .values()
            .filter(|r| r.live() && r.running_seen)
            .map(|r| {
                let at = r.echo.map_or(now_ms, |e| e.1);
                let half = u64::from(r.rtt.smoothed().unwrap_or(0) / 2); // nocite: our own netcode (one way is half the round trip)
                let est = u64::from(r.ran) + (now_ms.saturating_sub(at) + half) / tick;
                i64::from(self.ran) - est.min(i64::MAX as u64) as i64
            })
            .max()
            .unwrap_or(0)
    }

    /// The live slots whose frame for the next tick has not arrived (the
    /// client's "waiting for player" notice).
    pub fn waiting_for(&self) -> Vec<u8> {
        if self.phase != Phase::Running {
            return self
                .remotes
                .iter()
                .filter(|(_, r)| !r.started && r.live())
                .map(|(&s, _)| s)
                .collect();
        }
        let tick = self.ran;
        self.remotes
            .iter()
            .filter(|(_, r)| r.needs(tick) && !r.frames.contains_key(&tick))
            .map(|(&s, _)| s)
            .collect()
    }

    /// How many checkpoints, from checkpoint 0 without a gap, every live
    /// other peer has matched with ours (all we have taken, with no other
    /// peer). The state after `agreed() × hash_every` ticks is the same on
    /// every live peer, by its hash. A desync's checkpoint and every later
    /// one never count.
    pub fn agreed(&self) -> u32 {
        self.remotes
            .values()
            .filter(|r| r.live())
            .map(|r| r.agreed)
            .min()
            .unwrap_or(self.hashes_made)
            .min(self.hashes_made)
    }

    /// Tells every other peer of our desync report: the tick of the mismatch
    /// and the digest of the bundle (N4). It rides in every later frames
    /// message.
    pub fn set_report(&mut self, tick: u32, digest: Hash) {
        self.report = Some(Report { tick, digest });
        self.dirty = true;
        self.latch_mission_veto(format!("local desync report at tick {tick}"));
    }

    /// Changes the caller's paced tick period, after a speed order was
    /// carried out (S-0201 claim 17): the delay is worked out in ticks of
    /// the new length from now on. The resend interval and the other
    /// settings stay as [`Config`] set them at the start.
    pub fn set_tick_ms(&mut self, tick_ms: u32) {
        self.cfg.tick_ms = tick_ms.max(1);
    }

    /// The caller's paced tick period now, in milliseconds.
    pub fn tick_ms(&self) -> u32 {
        self.cfg.tick_ms
    }

    /// Takes the events since the last call, oldest first.
    pub fn take_events(&mut self) -> Vec<Event> {
        self.events.drain(..).collect()
    }

    /// Queues a person's order; it goes into the next frame this peer
    /// makes, so it runs one delay or so after the current tick.
    pub fn submit(&mut self, order: Order) {
        self.queued.push(order);
    }

    /// Starts once every other live person's peer has sent matching start
    /// values (a slot that dropped before is not waited for).
    fn maybe_start(&mut self, now_ms: u64) {
        if self.phase == Phase::Handshake && self.remotes.values().all(|r| r.started || !r.live()) {
            self.phase = Phase::Running;
            self.started_at = Some(now_ms);
            self.events.push_back(Event::Started);
            self.extend();
        }
        if self.phase == Phase::Running {
            for slot in std::mem::take(&mut self.pending_serve) {
                if self.remotes.get(&slot).is_some_and(|r| r.served) {
                    self.events.push_back(Event::Serve { slot });
                }
            }
        }
    }

    fn refuse(&mut self, slot: u8, field: Field) {
        if matches!(self.phase, Phase::Refused { .. }) {
            return;
        }
        self.phase = Phase::Refused { slot, field };
        self.events.push_back(Event::Refused { slot, field });
    }

    fn bad(&mut self, reason: String) {
        self.events.push_back(Event::BadMessage { reason });
    }

    /// Hands the session a message that arrived at `now_ms`.
    pub fn receive(&mut self, now_ms: u64, bytes: &[u8]) {
        let env = match wire::decode(bytes) {
            Ok(e) => e,
            Err(WireError::Version { from, .. }) => {
                self.refuse(from, Field::Protocol);
                return;
            }
            Err(e) => {
                self.bad(e.to_string());
                return;
            }
        };
        self.clock = self.clock.max(now_ms);
        let from = env.from;
        // Only the relay reports a drop and asks for a rejoin's snapshot and
        // readmission, and the relay sends nothing else of this protocol
        // (N2, N5): any of those from a peer's slot is a forgery, and is
        // never applied.
        match (from, env.body) {
            (wire::RELAY, Body::Dropped { slot, kept }) => self.drop_slot(slot, kept),
            (wire::RELAY, Body::Serve { slot, on }) => self.serve(slot, on),
            (wire::RELAY, Body::Resume { slot }) => self.resume_asked(slot),
            (wire::RELAY, Body::Closing { slot, forwarded }) => self.closing(slot, forwarded),
            (
                wire::RELAY,
                Body::Held {
                    slot,
                    first,
                    frames,
                    ..
                },
            ) => self.held(slot, first, frames),
            (wire::RELAY, _) => self.bad("the relay sends only drops and rejoins".into()),
            (
                _,
                Body::Dropped { slot, .. }
                | Body::Serve { slot, .. }
                | Body::Resume { slot }
                | Body::Closing { slot, .. }
                | Body::Held { slot, .. },
            ) => self.bad(format!(
                "a drop or rejoin message for slot {slot} from slot {from}, not from the relay"
            )),
            (_, body) => self.on_message(now_ms, from, body),
        }
    }

    /// Hands the session a message that came `via` the relay or a direct
    /// link at `now_ms` (N7). A direct link carries only its slot's frames:
    /// anything else on it is refused ([`Event::BadMessage`]), and its
    /// frames count only while that slot is live and not leaving.
    pub fn receive_via(&mut self, now_ms: u64, bytes: &[u8], via: Via) {
        let Via::Direct(slot) = via else {
            return self.receive(now_ms, bytes);
        };
        let env = match wire::decode(bytes) {
            Ok(e) => e,
            Err(e) => return self.bad(format!("on slot {slot}'s direct link: {e}")),
        };
        if env.from != slot {
            return self.bad(format!(
                "a message from slot {} on slot {slot}'s direct link",
                env.from
            ));
        }
        let Body::Frames(f) = env.body else {
            return self.bad(format!(
                "a message other than frames on slot {slot}'s direct link"
            ));
        };
        self.clock = self.clock.max(now_ms);
        let Some(r) = self
            .remotes
            .get_mut(&slot)
            .filter(|r| r.live() && !r.closing)
        else {
            return;
        };
        r.last_heard = Some(now_ms);
        if r.silent {
            r.silent = false;
            self.events.push_back(Event::Heard { slot });
        }
        self.on_frames(now_ms, slot, f, via);
    }

    /// The relay asks for `slot`'s frames from `forwarded` on (N7): its
    /// direct link is no longer used, and the next poll answers.
    fn closing(&mut self, slot: u8, forwarded: u32) {
        let Some(r) = self.remotes.get_mut(&slot) else {
            return self.bad(format!(
                "a drop round of slot {slot}, not another person's slot"
            ));
        };
        // Always answered: the relay closes a peer that does not. A slot
        // not live here (its readmission not run yet) has no frames of
        // ours beyond the relay's, so the answer is empty.
        self.answers.retain(|&(s, _)| s != slot);
        self.answers.push((slot, forwarded));
        if r.live() {
            r.closing = true;
            // The relay forwarded the frames before `forwarded` to everyone.
            if forwarded > r.relay_top {
                r.relay_top = forwarded;
                r.retained = r.retained.split_off(&forwarded);
            }
            self.events.push_back(Event::Closing { slot });
        }
    }

    /// Frames of a leaving slot that the relay gathered from the peers
    /// (N7), before it reports the drop.
    fn held(&mut self, slot: u8, first: u32, frames: Vec<Frame>) {
        let ran = self.ran;
        let Some(r) = self.remotes.get_mut(&slot) else {
            return self.bad(format!(
                "held frames of slot {slot}, not another person's slot"
            ));
        };
        if !r.live() {
            // Its readmission is not run here yet: they count from then on,
            // with the frames that came while it was away (N5).
            if !r.life.surrendered {
                for (i, fr) in frames.into_iter().enumerate() {
                    let t = first.saturating_add(i as u32);
                    if t >= ran {
                        r.early.entry(t).or_insert(fr);
                    }
                }
            }
            return;
        }
        let n = frames.len() as u32;
        let mut conflicts = Vec::new();
        for (i, fr) in frames.into_iter().enumerate() {
            let t = first.saturating_add(i as u32);
            if !r.needs(t) {
                continue;
            }
            if let Some(t) = Self::take_frame(r, t, fr, false) {
                conflicts.push(t);
            }
        }
        while r.frames.contains_key(&r.have) {
            r.have += 1;
        }
        Self::advance_relay(r, first, n);
        self.conflicts(slot, conflicts);
    }

    /// Keeps frame `t` of a remote unless a copy is in already; returns the
    /// frame's number when the copy kept differs.
    fn take_frame(r: &mut Remote, t: u32, fr: Frame, direct: bool) -> Option<u32> {
        if t < r.have {
            let kept = r.frames.get(&t).or_else(|| r.retained.get(&t));
            return kept.is_some_and(|k| *k != fr).then_some(t);
        }
        match r.frames.entry(t) {
            std::collections::btree_map::Entry::Vacant(v) => {
                v.insert(fr);
                if direct {
                    r.paths.direct_first += 1;
                } else {
                    r.paths.relay_first += 1;
                }
                None
            }
            std::collections::btree_map::Entry::Occupied(o) => (*o.get() != fr).then_some(t),
        }
    }

    /// The relay passed on a remote's frames `first` to `first + n` (N7).
    fn advance_relay(r: &mut Remote, first: u32, n: u32) {
        if first <= r.relay_top {
            r.relay_top = r.relay_top.max(first.saturating_add(n));
            let top = r.relay_top;
            r.retained = r.retained.split_off(&top);
        }
    }

    /// Reports frames whose two copies differed, each once.
    fn conflicts(&mut self, slot: u8, frames: Vec<u32>) {
        if !frames.is_empty() {
            let first = frames[0];
            self.latch_mission_veto(format!(
                "conflicting frames from slot {slot} at frame {first}"
            ));
        }
        let Some(r) = self.remotes.get_mut(&slot) else {
            return;
        };
        for frame in frames {
            r.paths.conflicts += 1;
            if r.conflicted.is_none_or(|c| frame > c) {
                r.conflicted = Some(frame);
                self.events.push_back(Event::Conflicting { slot, frame });
            }
        }
    }

    /// The relay asks us to send the game to `slot`'s rejoining peer, or no
    /// longer.
    fn serve(&mut self, slot: u8, on: bool) {
        let sent_top = self.sent_top;
        let running = self.phase == Phase::Running;
        let Some(r) = self.remotes.get_mut(&slot) else {
            return self.bad(format!(
                "a rejoin of slot {slot}, not another person's slot"
            ));
        };
        if !on {
            r.served = false;
            if self.mission_readmit.is_some_and(|a| a.slot == slot) {
                self.mission_readmit = None;
            }
            return;
        }
        if r.live() || r.life.surrendered {
            return;
        }
        r.served = true;
        // Its snapshot holds our frames made so far, but it counts as
        // relayed only those we sent: the rest it gets from the relay with
        // our next frames message, which must therefore start at them, or
        // its relay frontier never passes them and our retained frames
        // are never let go (#493). The later ones are kept until it
        // acknowledges them. nocite: our own netcode (#493)
        r.acked = sent_top;
        if running {
            self.events.push_back(Event::Serve { slot });
        } else {
            self.pending_serve.push(slot);
        }
    }

    /// The relay asks us to readmit `slot` with our next frame.
    fn resume_asked(&mut self, slot: u8) {
        match self.remotes.get(&slot) {
            Some(r) if !r.live() && !r.life.surrendered => self.pending_resume = Some(slot),
            Some(_) => {}
            None => self.bad(format!(
                "a rejoin of slot {slot}, not another person's slot"
            )),
        }
    }

    fn on_message(&mut self, now_ms: u64, from: u8, body: Body) {
        let me = usize::from(self.me);
        let next_frame = self.next_frame;
        let (ran, limit) = (self.ran, self.frame_limit());
        let Some(r) = self.remotes.get_mut(&from) else {
            match body {
                Body::Start(_) => self.refuse(from, Field::Slot),
                _ => self.bad(format!(
                    "a message from slot {from}, not another person's slot"
                )),
            }
            return;
        };
        if !r.live() {
            // A dropped slot's peer counts for nothing until it is
            // readmitted; while we serve its rejoin, its acknowledgements
            // free our frames. The relay passes on its frames only once it
            // is readmitted there, by a marker we may not have run yet:
            // those are kept for then, since the relay counts them as ours
            // should the slot drop again (N5).
            if let Body::Frames(f) = &body {
                if r.served
                    && let Some(&a) = f.acks.get(me)
                {
                    r.acked = r.acked.max(a.min(next_frame));
                }
                if !r.life.surrendered {
                    for (i, fr) in f.frames.iter().enumerate() {
                        let t = f.first.saturating_add(i as u32);
                        if t >= ran && t < limit {
                            r.early.entry(t).or_insert_with(|| fr.clone());
                        }
                    }
                }
            }
            return;
        }
        r.last_heard = Some(now_ms);
        if r.silent {
            r.silent = false;
            self.events.push_back(Event::Heard { slot: from });
        }
        match body {
            Body::Start(info) => {
                if matches!(self.phase, Phase::Refused { .. }) || r.started {
                    return;
                }
                match self.info.mismatch(&info) {
                    Some(field) => self.refuse(from, field),
                    None => {
                        r.started = true;
                        self.maybe_start(now_ms);
                    }
                }
            }
            Body::Frames(f) => self.on_frames(now_ms, from, f, Via::Relay),
            Body::Dropped { .. }
            | Body::Serve { .. }
            | Body::Resume { .. }
            | Body::Closing { .. }
            | Body::Held { .. } => {}
        }
    }

    /// The highest frame number we accept from a peer: a peer can be at most
    /// one largest delay ahead of us and has made frames one largest delay
    /// beyond that. A rejoining peer catching up is further behind: the
    /// others run on without it, but not past the tick its house would
    /// surrender on before it is readmitted, nor more than two largest
    /// delays past the readmitting frame after (N5).
    fn frame_limit(&self) -> u32 {
        let window = 2 * u32::from(self.params.max_delay); // nocite: our own netcode (two largest delays ahead)
        let normal = self.ran.saturating_add(window).saturating_add(1);
        match self.my_life.surrender_at(self.params.grace_ticks) {
            // nocite: our own netcode (the readmitting frame's tick and the one after it)
            Some(x) => normal.max(x.saturating_add(window).saturating_add(2)),
            None => normal,
        }
    }

    fn on_frames(&mut self, now_ms: u64, from: u8, f: Frames, via: Via) {
        let limit = self.frame_limit();
        let lead = self.lead();
        let direct = via != Via::Relay;
        // `limit` is a tick number, so this counts every checkpoint up to
        // the frame window's end (#494).
        let hash_limit = limit / self.params.hash_every + 1; // nocite: our own netcode (checkpoints within the frame window)
        // A jump past checkpoints we lack is taken only from the relay
        // (direct copies come in any order), and only past checkpoints a
        // sender let go while we were away: any while we still are, else
        // those up to our readmission's window. A live peer cannot skip a
        // comparison, nor have one counted agreed (#494).
        // nocite: our own netcode (#494)
        let skip_to = if self.my_life.live() {
            self.skip_hashes
        } else {
            hash_limit
        };
        let me = usize::from(self.me);
        let next_frame = self.next_frame;
        let hashes_made = self.hashes_made;
        let Some(r) = self.remotes.get_mut(&from) else {
            return;
        };
        if !r.live() {
            return;
        }
        r.running_seen = true;
        r.ran = r.ran.max(f.ran.min(limit));
        // Only a newer stamp is echoed, and only a newer echo is a sample:
        // a late duplicate or a message overtaken on the way would echo, or
        // be, an old stamp, and its round trip would be a stale one.
        if r.echo.is_none_or(|(s, _)| newer(f.stamp, s)) {
            r.echo = Some((f.stamp, now_ms));
        }
        // An implausible round trip moves nothing: an echo of another
        // process's stamp (from before a restart and rejoin) taken as the
        // newest would make every later, true echo look old.
        for e in f.echoes.iter().filter(|e| usize::from(e.slot) == me) {
            if r.sampled.is_none_or(|s| newer(e.stamp, s)) {
                let rtt = (now_ms as u32).wrapping_sub(e.stamp).wrapping_sub(e.hold);
                if rtt <= MAX_RTT_MS {
                    r.sampled = Some(e.stamp);
                    r.rtt.sample(rtt);
                }
            }
        }
        if let Some(&a) = f.acks.get(me) {
            r.acked = r.acked.max(a.min(next_frame));
        }
        if let Some(&a) = f.hash_acks.get(me) {
            r.hash_acked = r.hash_acked.max(a.min(hashes_made));
        }
        let n = f.frames.len() as u32;
        let top = r.relay_top;
        let mut conflicts = Vec::new();
        for (i, fr) in f.frames.into_iter().enumerate() {
            let t = f.first.saturating_add(i as u32);
            if t >= limit || !r.needs(t) {
                continue;
            }
            // A direct copy is taken only near the relay frontier, and never
            // with a readmission marker: the relay must have passed that one
            // on (N7).
            if direct && (fr.resume.is_some() || t >= top.saturating_add(lead)) {
                r.paths.gated += 1;
                continue;
            }
            if let Some(t) = Self::take_frame(r, t, fr, direct) {
                conflicts.push(t);
            }
        }
        while r.frames.contains_key(&r.have) {
            r.have += 1;
        }
        if !direct {
            Self::advance_relay(r, f.first, n);
        }
        // A sender keeps its hashes only for the peers it counts live: one
        // that did not count us (we were away, N5) starts past checkpoints
        // we lack, and those are never compared.
        if !direct
            && f.first_hash > r.hash_have
            && f.first_hash <= skip_to
            && f.first_hash < hash_limit
        {
            r.hash_have = f.first_hash;
        }
        for (i, h) in f.hashes.into_iter().enumerate() {
            let c = f.first_hash.saturating_add(i as u32);
            if c < r.hash_have || c >= hash_limit {
                continue;
            }
            r.hashes.entry(c).or_insert(h);
        }
        while r.hashes.contains_key(&r.hash_have) {
            r.hash_have += 1;
        }
        if let Some(rep) = f.report
            && r.report != Some(rep)
        {
            r.report = Some(rep);
            self.events.push_back(Event::Report {
                slot: from,
                tick: rep.tick,
                digest: rep.digest,
            });
            self.latch_mission_veto(format!(
                "remote desync report from slot {from} at tick {}",
                rep.tick
            ));
        }
        self.conflicts(from, conflicts);
        self.compare(from);
    }

    /// Compares `slot`'s checkpoint hashes with ours as far as both are in.
    fn compare(&mut self, slot: u8) {
        let k = self.params.hash_every;
        let me = self.me;
        let Some(r) = self.remotes.get_mut(&slot) else {
            return;
        };
        while r.compared < r.hash_have && r.compared < self.hashes_made {
            let c = r.compared;
            r.compared += 1;
            let (Some(theirs), Some(&mine)) = (r.hashes.remove(&c), self.my_hashes.get(&c)) else {
                // A checkpoint skipped across a rejoin (N5): never compared,
                // it does not hold back the agreed count.
                if r.agreed == c {
                    r.agreed = c + 1;
                }
                continue;
            };
            if theirs == mine {
                if r.agreed == c {
                    r.agreed = c + 1;
                }
            } else {
                let tick = (c + 1) * k - 1;
                self.events.push_back(Event::Desync {
                    tick,
                    mine: SlotHash {
                        slot: me,
                        hash: mine,
                    },
                    theirs: SlotHash { slot, hash: theirs },
                });
                if self.mission_veto.is_none() {
                    self.mission_veto = Some(format!(
                        "state hash mismatch with slot {slot} at tick {tick}"
                    ));
                }
            }
        }
    }

    /// How many frames this peer holds and has not run that carry a
    /// readmission marker of `slot` (ours, other peers' and those that came
    /// while their sender was away here), each a readmission still to run
    /// (#488).
    fn markers_ahead(&self, slot: u8) -> usize {
        let ran = self.ran;
        let mine = self
            .mine
            .range(ran..)
            .filter(|(_, f)| f.frame.resume == Some(slot))
            .count();
        let marks = |m: &BTreeMap<u32, Frame>| {
            m.range(ran..)
                .filter(|(_, f)| f.resume == Some(slot))
                .count()
        };
        mine + self
            .remotes
            .values()
            .map(|r| marks(&r.frames) + marks(&r.early))
            .sum::<usize>()
    }

    /// Marks `slot` as gone: its frames from number `kept` on are empty and
    /// not awaited (the relay's report, N2; a test's), and its house
    /// surrenders on tick `kept + grace_ticks` unless it rejoins (N5).
    /// `kept` must be the same on every peer: the number of that slot's
    /// frames the relay forwarded to everyone. A drop of a slot already away
    /// is the drop after a readmission this peer has not run to yet, while
    /// it holds more readmission markers of the slot than drops queued for
    /// them; else a repeat.
    pub fn drop_slot(&mut self, slot: u8, kept: u32) {
        let ran = self.ran;
        let markers = self.markers_ahead(slot);
        let Some(r) = self.remotes.get_mut(&slot) else {
            return;
        };
        if r.life.surrendered {
            return;
        }
        if let Some(until) = r.life.until {
            // The relay reports one drop after each readmission, after the
            // marker's frame, so a drop is new while a marker this peer
            // holds and has not run lacks one. Its `kept` may equal the
            // slot's present end: a readmission from the old `kept` with no
            // frame since (#488). A drop of a rejoin's transfer that this
            // peer also hears from the relay is a repeat. design: net (#488)
            let last = r.life.next_until.last().copied().unwrap_or(until);
            if kept >= last && r.life.next_until.len() < markers {
                r.life.next_until.push(kept);
            }
            return;
        }
        let until = kept.max(r.life.from);
        r.life.until = Some(until);
        r.served = false;
        r.closing = false;
        r.retained.clear();
        r.frames.retain(|&t, _| t < until);
        self.answers.retain(|&(s, _)| s != slot);
        self.events.push_back(Event::Dropped { slot, kept: until });
        if ran > until {
            let reason = format!(
                "slot {slot} dropped after frame {until}, but tick {} already ran with its frames",
                ran - 1
            );
            self.latch_mission_veto(reason.clone());
            self.bad(reason);
        }
        if self.pending_resume == Some(slot) {
            self.pending_resume = None;
        }
        if self.mission_readmit.is_some_and(|a| a.slot == slot) {
            self.mission_readmit = None;
        }
        let now = self.clock;
        self.maybe_start(now);
    }

    /// Readmits `slot` by a marker in a frame of tick `tick` (N5), unless
    /// it is live or has surrendered.
    fn readmit(&mut self, slot: u8, tick: u32, now_ms: u64) {
        let gap = u32::from(self.params.max_delay) + 1; // nocite: our own netcode (one largest delay past the marker's tick)
        let made = self.hashes_made;
        let sent_top = self.sent_top;
        let life = if slot == self.me {
            &mut self.my_life
        } else {
            match self.remotes.get_mut(&slot) {
                Some(r) => &mut r.life,
                None => return,
            }
        };
        let Some(until) = life.until.filter(|_| !life.surrendered) else {
            return;
        };
        let from = tick.saturating_add(gap).max(until);
        life.from = from;
        // The first queued drop belongs to this readmission (#488).
        // design: net (#488)
        life.until = (!life.next_until.is_empty())
            .then(|| life.next_until.remove(0))
            .map(|u| u.max(from));
        let again = life.until;
        if slot == self.me {
            // Peers let go of checkpoints while we were away, up to what the
            // others compared, which is within this window (#494).
            // nocite: our own netcode (#494)
            self.skip_hashes = self.frame_limit() / self.params.hash_every + 1;
            self.next_frame = self.next_frame.max(from);
            for r in self.remotes.values_mut() {
                r.acked = r.acked.max(from);
            }
        } else if let Some(r) = self.remotes.get_mut(&slot) {
            r.frames = std::mem::take(&mut r.early).split_off(&from);
            if let Some(u) = again {
                r.frames.retain(|&t, _| t < u);
            }
            r.have = r.have.max(from);
            while r.frames.contains_key(&r.have) {
                r.have += 1;
            }
            // The relay counts the frames before `from` as passed on, and
            // the ones that came while the slot was away here came through
            // it (N7).
            r.relay_top = r.relay_top.max(from);
            while r.frames.contains_key(&r.relay_top) {
                r.relay_top += 1;
            }
            r.retained = r.retained.split_off(&r.relay_top);
            // It holds every frame we sent: the ones before its rejoin in
            // the game it was sent, the later ones from the relay, which
            // passes it all we send while it rejoins. Its acknowledgement
            // from before it dropped would take our frames messages back
            // to frames the others hold, and to a marker the relay no
            // longer expects (#489). nocite: our own netcode (#489)
            r.acked = r.acked.max(sent_top);
            r.closing = false;
            r.hashes.clear();
            r.hash_have = r.hash_have.max(made);
            r.compared = r.compared.max(made);
            r.agreed = r.agreed.max(made);
            r.ran = r.ran.max(tick);
            r.running_seen = true;
            r.started = true;
            r.echo = None;
            r.sampled = None;
            r.rtt = Rtt::default();
            r.last_heard = Some(now_ms);
            r.silent = false;
            r.served = false;
        }
        if self.mission_readmit.is_some_and(|a| a.slot == slot) {
            self.mission_readmit = None;
        }
        self.events.push_back(Event::Resumed { slot, from });
        if let Some(kept) = again {
            self.events.push_back(Event::Dropped { slot, kept });
        }
    }

    /// Frames are due from every live other peer for `tick`.
    fn missing(&self, tick: u32) -> bool {
        self.remotes
            .values()
            .any(|r| r.needs(tick) && !r.frames.contains_key(&tick))
    }

    /// Runs the next tick on `sim` if its frames are all in: issues the
    /// merged orders in slot order, steps, agrees the delay, takes the
    /// checkpoint hash (and save) when one is due and makes our next frames.
    /// Returns `None` when a frame is missing, and notes the wait as a late
    /// frame unless this peer is ahead of the others (see [`Session::ahead`]).
    pub fn step<S: Simulation + ?Sized>(&mut self, now_ms: u64, sim: &mut S) -> Option<Tick> {
        self.step_with_save(now_ms, sim, true)
    }

    /// Like [`Session::step`]. When `save_checkpoint` is `false`, a checkpoint
    /// calls [`Simulation::state_hash`] and leaves [`Tick::saved`] as `None`.
    /// This avoids allocating a full save when no desync [`crate::desync::Evidence`]
    /// is active. The hash implementation may still allocate temporary storage.
    pub fn step_with_save<S: Simulation + ?Sized>(
        &mut self,
        now_ms: u64,
        sim: &mut S,
        save_checkpoint: bool,
    ) -> Option<Tick> {
        if self.phase != Phase::Running {
            return None;
        }
        self.clock = self.clock.max(now_ms);
        let tick = self.ran;
        if self.missing(tick) {
            // The first tick waits for the others' start; that is no late
            // frame. Nor is a wait of a peer ahead of the others in time: it
            // waits whatever the delay, and counting it would raise the
            // delay without end; nor a rejoining peer's while it catches up.
            if tick > 0 && self.my_life.live() && self.ahead(now_ms) <= AHEAD_SLACK {
                self.ctrl.waited(tick);
            }
            return None;
        }
        let grace = self.params.grace_ticks;
        let mut proposals = Vec::new();
        let mut applied = Vec::new();
        let mut surrendered = Vec::new();
        let mut resumes = Vec::new();
        for (i, slot) in self.info.slots.iter().enumerate() {
            let s = i as u8;
            if slot.kind != SlotKind::Human {
                continue;
            }
            let house = HouseId(slot.house);
            let life = if s == self.me {
                &mut self.my_life
            } else {
                match self.remotes.get_mut(&s) {
                    Some(r) => &mut r.life,
                    None => continue,
                }
            };
            if life.surrender_at(grace).is_some_and(|x| tick >= x) {
                // The grace period ran out: the house surrenders, in this
                // tick's orders at its slot's place (N5, our own network
                // rule; the order is S-0414 claim 11's surrender).
                life.surrendered = true;
                let taken = sim.issue(house, Order::Surrender);
                applied.push(Applied {
                    slot: s,
                    house,
                    order: Order::Surrender,
                    taken,
                });
                surrendered.push(s);
                continue;
            }
            let frame = if s == self.me {
                if self.my_life.needs(tick) {
                    self.mine.get(&tick).map(|f| f.frame.clone())
                } else {
                    None
                }
            } else {
                self.remotes
                    .get_mut(&s)
                    .filter(|r| r.needs(tick))
                    .and_then(|r| {
                        let f = r.frames.remove(&tick)?;
                        // Not yet passed on by the relay: kept for a drop
                        // round (N7).
                        if tick >= r.relay_top {
                            r.retained.insert(tick, f.clone());
                        }
                        Some(f)
                    })
            };
            let Some(frame) = frame else {
                continue;
            };
            proposals.push(frame.delay);
            resumes.extend(frame.resume);
            for order in frame.orders {
                let taken = sim.issue(house, order.clone());
                applied.push(Applied {
                    slot: s,
                    house,
                    order,
                    taken,
                });
            }
        }
        sim.step();
        self.ran += 1;
        for s in surrendered {
            if let Some(r) = self.remotes.get_mut(&s) {
                r.served = false;
                r.early.clear();
            }
            if self.pending_resume == Some(s) {
                self.pending_resume = None;
            }
            if self.mission_readmit.is_some_and(|a| a.slot == s) {
                self.mission_readmit = None;
            }
            self.events.push_back(Event::Surrendered { slot: s, tick });
        }
        for s in resumes {
            self.readmit(s, tick, now_ms);
        }
        let agreed = proposals
            .iter()
            .copied()
            .max()
            .unwrap_or(self.delay)
            .clamp(self.params.min_delay, self.params.max_delay);
        if agreed != self.delay {
            self.events.push_back(Event::DelayChanged {
                tick,
                from: self.delay,
                to: agreed,
            });
            self.ctrl.changed(tick);
            self.delay = agreed;
        }
        let (hash, saved) = if self.ran.is_multiple_of(self.params.hash_every) {
            let (h, saved) = if save_checkpoint {
                // design: perf (#565) the hash and the evidence's save from one serialization of the state
                sim.checkpoint()
            } else {
                (sim.state_hash(), None)
            };
            self.my_hashes.insert(self.hashes_made, h);
            self.hashes_made += 1;
            if let Some(mc) = self.mission_checkpoints.as_mut() {
                let frame = self.ran;
                mc.chain = crate::rejoin::fold_checkpoint(mc.chain, frame, h);
                mc.count = mc
                    .count
                    .checked_add(1)
                    .expect("mission checkpoint count fits in u32");
                if mc.tail.len() == crate::rejoin::MAX_CHECKPOINT_TAIL {
                    let evicted = mc.tail.pop_front().expect("full checkpoint ring");
                    let evicted_idx = mc.count - (crate::rejoin::MAX_CHECKPOINT_TAIL as u32);
                    let evicted_frame = evicted_idx
                        .checked_mul(self.params.hash_every)
                        .expect("evicted checkpoint frame fits in u32");
                    mc.prefix = crate::rejoin::fold_checkpoint(mc.prefix, evicted_frame, evicted);
                }
                mc.tail.push_back(h);
            }
            let slots: Vec<u8> = self.remotes.keys().copied().collect();
            for s in slots {
                self.compare(s);
            }
            (Some(h), saved.map(std::sync::Arc::new))
        } else {
            (None, None)
        };
        self.extend();
        self.prune();
        Some(Tick {
            tick,
            delay: self.delay,
            orders: applied,
            hash,
            saved,
        })
    }

    /// The largest round-trip timeout to the live other peers.
    fn worst_rto(&self) -> Option<u32> {
        self.remotes
            .values()
            .filter(|r| r.live())
            .filter_map(|r| r.rtt.rto())
            .max()
    }

    /// Makes our frames up to the horizon: ticks run + delay. A rejoining
    /// peer makes none until it is readmitted; the first frame made after
    /// the relay asked carries its readmission marker.
    fn extend(&mut self) {
        if let Some(ask) = self.mission_readmit {
            if self.next_frame >= ask.surrender_at {
                self.mission_readmit = None;
                self.mission_no_markers.push_back(MissionNoMarkerReply {
                    instance: ask.instance,
                    slot: ask.slot,
                    serve: ask.serve,
                    kind: crate::lobby::wire::NoMarkerKind::Horizon,
                    frame: self.next_frame,
                });
            } else if self.mission_terminal {
                self.mission_readmit = None;
                self.mission_no_markers.push_back(MissionNoMarkerReply {
                    instance: ask.instance,
                    slot: ask.slot,
                    serve: ask.serve,
                    kind: crate::lobby::wire::NoMarkerKind::Terminal,
                    frame: self.next_frame,
                });
            }
        }
        if self.mission_terminal {
            return;
        }
        let target = self.ran + u32::from(self.delay);
        if self.next_frame >= target || !self.my_life.live() {
            return;
        }
        let proposal = self.ctrl.propose(
            self.ran,
            self.delay,
            self.worst_rto(),
            self.cfg.tick_ms,
            self.cfg.calm_ticks,
            &self.params,
        );
        while self.next_frame < target {
            // A frame carries at most `wire::MAX_FRAME_ORDERS` orders (a
            // longer one is unreadable to every peer and the relay); the
            // rest wait, in order, for the next frames (#459).
            let n = self.queued.len().min(wire::MAX_FRAME_ORDERS);
            let resume = if let Some(ask) = self.mission_readmit {
                self.mission_readmit = None;
                if self.next_frame < ask.surrender_at {
                    Some(ask.slot)
                } else {
                    self.mission_no_markers.push_back(MissionNoMarkerReply {
                        instance: ask.instance,
                        slot: ask.slot,
                        serve: ask.serve,
                        kind: crate::lobby::wire::NoMarkerKind::Horizon,
                        frame: self.next_frame,
                    });
                    None
                }
            } else {
                self.pending_resume.take()
            };
            self.mine.insert(
                self.next_frame,
                OwnFrame::new(Frame {
                    delay: proposal,
                    orders: self.queued.drain(..n).collect(),
                    resume,
                }),
            );
            self.next_frame += 1;
        }
        self.dirty = true;
    }

    /// The first of our frames some live peer (or the rejoining peer we
    /// serve) still lacks.
    fn first_unacked(&self) -> u32 {
        self.remotes
            .values()
            .filter(|r| r.recipient())
            .map(|r| r.acked)
            .min()
            .unwrap_or(self.next_frame)
    }

    /// The first of our frames our next frames message carries: the first
    /// some live peer still lacks, or for a rejoin we serve and that is not
    /// readmitted yet, the first it lacks after our previous message. The
    /// relay passes every message on to the rejoining peer in order (N5),
    /// so it needs each frame sent once; its frames are kept until it
    /// acknowledges them ([`Self::first_unacked`]), and once it is
    /// readmitted the frames it still lacks are sent again.
    /// nocite: our own netcode (#564: every message carried every frame
    /// since the serve, while the rejoining peer loaded the game)
    fn window_start(&self) -> u32 {
        self.remotes
            .values()
            .filter(|r| r.recipient())
            .map(|r| {
                if r.live() {
                    r.acked
                } else {
                    r.acked.max(self.sent_top)
                }
            })
            .min()
            .unwrap_or(self.next_frame)
    }

    /// The first of our checkpoints some live peer still lacks or has not
    /// had compared.
    fn first_hash_needed(&self) -> u32 {
        self.remotes
            .values()
            .filter(|r| r.live())
            .map(|r| r.hash_acked.min(r.compared))
            .min()
            .unwrap_or(self.hashes_made)
    }

    /// Forgets our frames that are run and held by every live peer, and our
    /// hashes every live peer holds and has had compared.
    fn prune(&mut self) {
        // A rejoin we serve that never acknowledges stops holding our frames
        // once they would outlast its grace period.
        // nocite: our own netcode (the grace period and the frame windows on both sides)
        let bound = (self.params.grace_ticks).saturating_add(4 * u32::from(self.params.max_delay));
        let next = self.next_frame;
        for r in self.remotes.values_mut() {
            if r.served && !r.live() && next.saturating_sub(r.acked) > bound {
                r.served = false;
            }
        }
        let keep_from = self.first_unacked().min(self.ran);
        self.mine.retain(|&t, _| t >= keep_from);
        let hash_from = self.first_hash_needed();
        self.my_hashes.retain(|&c, _| c >= hash_from);
    }

    fn envelope(&self, body: Body) -> Vec<u8> {
        wire::encode(&Envelope {
            from: self.me,
            body,
        })
    }

    /// Our frames message, split into consecutive messages within the
    /// relay's limit when our window is long (#492): each carries the same
    /// acknowledgements and the next frames; only the first carries hashes,
    /// at most [`MESSAGE_HASHES`] of them. The wire format is unchanged.
    fn frames_messages(&self, now_ms: u64) -> Vec<Vec<u8>> {
        // From the first frame some recipient lacks, but never from before
        // the oldest we hold: a peer back from a rejoin lacks frames we no
        // longer keep, and needs none of them (N5).
        let first = self
            .window_start()
            .max(self.mine.keys().next().copied().unwrap_or(self.next_frame));
        let first_hash = self
            .remotes
            .values()
            .filter(|r| r.live())
            .map(|r| r.hash_acked)
            .min()
            .unwrap_or(self.hashes_made)
            .max(
                self.my_hashes
                    .keys()
                    .next()
                    .copied()
                    .unwrap_or(self.hashes_made),
            );
        let slots = self.info.slots.len();
        // Stack storage for the common <= 8 slot game (zero heap allocation
        // for acks, hash_acks, and echoes); spills to Vec for larger tables.
        // nocite: our own netcode (normal game has at most 8 slots)
        const INLINE_SLOTS: usize = 8;
        let mut acks_inline = [0u32; INLINE_SLOTS];
        let mut hash_acks_inline = [0u32; INLINE_SLOTS];
        let mut acks_heap = Vec::new();
        let mut hash_acks_heap = Vec::new();
        let (acks, hash_acks): (&mut [u32], &mut [u32]) = if slots <= INLINE_SLOTS {
            (&mut acks_inline[..slots], &mut hash_acks_inline[..slots])
        } else {
            acks_heap.resize(slots, 0);
            hash_acks_heap.resize(slots, 0);
            (&mut acks_heap, &mut hash_acks_heap)
        };
        if let Some(a) = acks.get_mut(usize::from(self.me)) {
            *a = self.next_frame;
        }
        if let Some(a) = hash_acks.get_mut(usize::from(self.me)) {
            *a = self.hashes_made;
        }
        let mut echoes_inline = [Echo {
            slot: 0,
            stamp: 0,
            hold: 0,
        }; INLINE_SLOTS];
        let mut echoes_len = 0usize;
        let mut echoes_heap = Vec::new();
        for (&s, r) in &self.remotes {
            if let Some(a) = acks.get_mut(usize::from(s)) {
                *a = r.have;
            }
            if let Some(a) = hash_acks.get_mut(usize::from(s)) {
                *a = r.hash_have;
            }
            // Only a live peer's stamps are echoed: the stamps of a peer
            // that dropped belong to a process that may be gone, and its
            // rejoining successor would take them for its own.
            if let Some((stamp, at)) = r.echo.filter(|_| r.live()) {
                let echo = Echo {
                    slot: s,
                    stamp,
                    hold: now_ms.saturating_sub(at).min(u64::from(u32::MAX)) as u32,
                };
                if echoes_heap.is_empty() && echoes_len < INLINE_SLOTS {
                    echoes_inline[echoes_len] = echo;
                    echoes_len += 1;
                } else {
                    if echoes_heap.is_empty() {
                        echoes_heap.reserve_exact(self.remotes.len());
                        echoes_heap.extend_from_slice(&echoes_inline[..echoes_len]);
                    }
                    echoes_heap.push(echo);
                }
            }
        }
        let echoes: &[Echo] = if echoes_heap.is_empty() {
            &echoes_inline[..echoes_len]
        } else {
            &echoes_heap
        };
        let hashes: Vec<Hash> = if first_hash < self.hashes_made {
            (first_hash..self.hashes_made)
                .map_while(|c| self.my_hashes.get(&c).copied())
                .take(MESSAGE_HASHES)
                .collect()
        } else {
            Vec::new()
        };
        let mut out = Vec::with_capacity(1);
        let mut part: Vec<&Frame> = Vec::with_capacity(
            self.next_frame.saturating_sub(first).min(64) as usize, // nocite: our own netcode (initial part slice capacity)
        );
        let mut part_bytes = 0usize;
        let mut at = first;
        let mut hashes_slice = hashes.as_slice();
        let stamp = now_ms as u32;
        for own in (first..self.next_frame).map_while(|t| self.mine.get(&t)) {
            if !part.is_empty() && part_bytes + own.encoded_len > FRAME_BYTES {
                let n = part.len() as u32;
                out.push(wire::encode_frames(
                    self.me,
                    &FramesRef {
                        stamp,
                        ran: self.ran,
                        echoes,
                        acks,
                        hash_acks,
                        first: at,
                        frames: &part,
                        first_hash,
                        hashes: hashes_slice,
                        report: self.report,
                    },
                    part_bytes,
                ));
                hashes_slice = &[];
                at = at.saturating_add(n);
                part.clear();
                part_bytes = 0;
            }
            part_bytes += own.encoded_len;
            part.push(&own.frame);
        }
        out.push(wire::encode_frames(
            self.me,
            &FramesRef {
                stamp,
                ran: self.ran,
                echoes,
                acks,
                hash_acks,
                first: at,
                frames: &part,
                first_hash,
                hashes: hashes_slice,
                report: self.report,
            },
            part_bytes,
        ));
        out
    }

    /// The answer to a drop round of `slot` (N7): its frames this peer
    /// holds or ran from `forwarded` on, without a gap, in parts of at most
    /// [`HELD_PART`] frames.
    fn held_messages(&self, slot: u8, forwarded: u32) -> Vec<Vec<u8>> {
        let Some(r) = self.remotes.get(&slot) else {
            return Vec::new();
        };
        let frames: Vec<Frame> = (forwarded..)
            .map_while(|t| r.frames.get(&t).or_else(|| r.retained.get(&t)).cloned())
            .collect();
        held_parts(self.me, slot, forwarded, frames)
    }

    fn check_silence(&mut self, now_ms: u64) {
        if self.phase != Phase::Running {
            return;
        }
        let since_start = self.started_at.unwrap_or(now_ms);
        let silent_ms = u64::from(self.cfg.silent_ms);
        let mut out = Vec::new();
        for (&s, r) in self.remotes.iter_mut() {
            if !r.live() || r.silent {
                continue;
            }
            let last = r.last_heard.unwrap_or(since_start).max(since_start);
            let ms = now_ms.saturating_sub(last);
            if ms >= silent_ms {
                r.silent = true;
                out.push(Event::Silent { slot: s, ms });
            }
        }
        self.events.extend(out);
    }

    /// The messages to send now, each to every other peer: the start while
    /// some peer may not have it, and the frames when there are new ones or
    /// the resend time has passed. A peer whose others have all dropped
    /// still sends its (empty) frames now and then: the relay learns from
    /// them how far the game has run, and so whether a dropped house has
    /// surrendered before a rejoin of it (N5).
    pub fn poll(&mut self, now_ms: u64) -> Vec<Vec<u8>> {
        self.clock = self.clock.max(now_ms);
        self.check_silence(now_ms);
        let mut out = Vec::new();
        if self.remotes.is_empty() {
            return out;
        }
        let resend = u64::from(self.cfg.resend_ms);
        let start_due = self.last_start_sent.is_none_or(|t| now_ms >= t + resend);
        let start_needed = match self.phase {
            Phase::Handshake | Phase::Refused { .. } => true,
            Phase::Running => self.remotes.values().any(|r| r.live() && !r.running_seen),
        };
        if start_needed && start_due {
            out.push(self.envelope(Body::Start(self.info.clone())));
            self.last_start_sent = Some(now_ms);
        }
        for (slot, forwarded) in std::mem::take(&mut self.answers) {
            out.extend(self.held_messages(slot, forwarded));
        }
        if self.phase == Phase::Running {
            let recipients = self.remotes.values().any(Remote::recipient);
            let due = (self.dirty && recipients)
                || self.last_frames_sent.is_none_or(|t| now_ms >= t + resend);
            if due {
                out.extend(self.frames_messages(now_ms));
                self.sent_top = self.next_frame;
                self.dirty = false;
                self.last_frames_sent = Some(now_ms);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::start::Slot;
    use glasnost_sim::rules::Behaviour;
    use glasnost_sim::world::{ObjectId, Target};

    /// Measures `Session::frames_messages` throughput over a 15-frame unacked
    /// window with orders, echoes, acks, and checkpoint hashes.
    #[test]
    #[ignore = "a bench: run it by hand in release"]
    #[allow(clippy::disallowed_types, clippy::disallowed_methods)]
    fn bench_frames_messages() {
        let params = Params {
            initial_delay: 15,
            min_delay: 1,
            max_delay: 30,
            hash_every: 30,
            grace_ticks: 1800,
        };
        let info = StartInfo {
            build: "bench".into(),
            rules_hash: "rules".into(),
            map_hash: "map".into(),
            setup_hash: "setup".into(),
            seed: 1,
            slots: (0..4)
                .map(|i| Slot {
                    house: i,
                    kind: SlotKind::Human,
                })
                .collect(),
            params,
        };
        let mut s = Session::new(Config::new(33), info.clone(), 0, 0).expect("session");
        for from in 1..4u8 {
            let msg = wire::encode(&Envelope {
                from,
                body: Body::Start(info.clone()),
            });
            s.receive(0, &msg);
        }
        assert_eq!(s.phase(), Phase::Running);
        // Populate 15 frames with realistic orders and echoes.
        for t in 0..15u32 {
            let orders = vec![
                Order::Behaviour {
                    actor: ObjectId(t + 1),
                    behaviour: Behaviour::Move,
                    attack_move: false,
                    target: None,
                    dest: Some(Target::Object(ObjectId(100 + t))),
                };
                4
            ];
            s.mine.insert(
                t,
                OwnFrame::new(Frame {
                    delay: 15,
                    orders,
                    resume: None,
                }),
            );
        }
        s.next_frame = 15;
        for c in 0..4u32 {
            s.my_hashes.insert(c, [c as u8; 32]);
        }
        s.hashes_made = 4;
        for (&_, r) in s.remotes.iter_mut() {
            r.echo = Some((1234, 900));
        }

        const ITERS: u32 = 50_000;
        let start = std::time::Instant::now();
        let mut total_bytes = 0usize;
        for i in 0..ITERS {
            let msgs = s.frames_messages(1000 + u64::from(i));
            total_bytes += msgs.iter().map(Vec::len).sum::<usize>();
            std::hint::black_box(msgs);
        }
        let elapsed = start.elapsed();
        println!(
            "frames_messages: {ITERS} calls, {total_bytes} bytes, {:.1} ns/call",
            elapsed.as_nanos() as f64 / f64::from(ITERS)
        );
    }

    fn reference_frames_messages(s: &Session, now_ms: u64) -> Vec<Vec<u8>> {
        let first = s
            .window_start()
            .max(s.mine.keys().next().copied().unwrap_or(s.next_frame));
        let first_hash = s
            .remotes
            .values()
            .filter(|r| r.live())
            .map(|r| r.hash_acked)
            .min()
            .unwrap_or(s.hashes_made)
            .max(s.my_hashes.keys().next().copied().unwrap_or(s.hashes_made));
        let slots = s.info.slots.len();
        let mut acks = vec![0; slots];
        let mut hash_acks = vec![0; slots];
        if let Some(a) = acks.get_mut(usize::from(s.me)) {
            *a = s.next_frame;
        }
        if let Some(a) = hash_acks.get_mut(usize::from(s.me)) {
            *a = s.hashes_made;
        }
        let mut echoes = Vec::new();
        for (&slot, r) in &s.remotes {
            if let Some(a) = acks.get_mut(usize::from(slot)) {
                *a = r.have;
            }
            if let Some(a) = hash_acks.get_mut(usize::from(slot)) {
                *a = r.hash_have;
            }
            if let Some((stamp, at)) = r.echo.filter(|_| r.live()) {
                echoes.push(Echo {
                    slot,
                    stamp,
                    hold: now_ms.saturating_sub(at).min(u64::from(u32::MAX)) as u32,
                });
            }
        }
        let frames: Vec<Frame> = (first..s.next_frame)
            .map_while(|t| s.mine.get(&t).map(|o| o.frame.clone()))
            .collect();
        let mut hashes: Vec<Hash> = (first_hash..s.hashes_made)
            .map_while(|c| s.my_hashes.get(&c).copied())
            .take(MESSAGE_HASHES)
            .collect();
        let mut at = first;
        let mut out = Vec::new();
        for part in frame_parts(frames, usize::MAX) {
            let n = part.len() as u32;
            out.push(wire::encode(&Envelope {
                from: s.me,
                body: Body::Frames(Frames {
                    stamp: now_ms as u32,
                    ran: s.ran,
                    echoes: echoes.clone(),
                    acks: acks.clone(),
                    hash_acks: hash_acks.clone(),
                    first: at,
                    frames: part,
                    first_hash,
                    hashes: std::mem::take(&mut hashes),
                    report: s.report,
                }),
            }));
            at = at.saturating_add(n);
        }
        out
    }

    #[test]
    fn own_frame_cached_len_matches_postcard() {
        let cases = [
            Frame::default(),
            Frame {
                delay: 7,
                orders: vec![Order::Surrender; 12],
                resume: Some(3),
            },
            Frame {
                delay: 30,
                orders: vec![
                    Order::Behaviour {
                        actor: ObjectId(99_999),
                        behaviour: Behaviour::AttackMove,
                        attack_move: true,
                        target: Some(Target::Object(ObjectId(12_345))),
                        dest: Some(Target::Object(ObjectId(54_321))),
                    };
                    wire::MAX_FRAME_ORDERS
                ],
                resume: None,
            },
        ];
        for fr in cases {
            let expected = postcard::to_allocvec(&fr).unwrap().len();
            assert_eq!(OwnFrame::new(fr).encoded_len, expected);
        }
    }

    #[test]
    fn frames_reservation_covers_eight_slots_and_larger_tables() {
        // Eight slots use stack tables. More than eight echoes and both
        // acknowledgement tables spill to the heap in the larger games.
        for slots in [8, 12, 130] {
            let info = StartInfo {
                build: "test".into(),
                rules_hash: "rules".into(),
                map_hash: "map".into(),
                setup_hash: "setup".into(),
                seed: 1,
                slots: (0..slots)
                    .map(|house| Slot {
                        house,
                        kind: SlotKind::Human,
                    })
                    .collect(),
                params: Params {
                    initial_delay: 3,
                    ..Params::default()
                },
            };
            let mut s = Session::new(Config::new(33), info.clone(), 0, 0).unwrap();
            for from in 1..slots {
                s.receive(
                    0,
                    &wire::encode(&Envelope {
                        from,
                        body: Body::Start(info.clone()),
                    }),
                );
            }
            assert_eq!(s.phase(), Phase::Running);
            let now = 3_600_000;
            s.ran = 100_000;
            s.mine.clear();
            for t in s.ran..s.ran + 3 {
                s.mine.insert(t, OwnFrame::new(Frame::default()));
            }
            s.next_frame = s.ran + 3;
            s.hashes_made = s.ran / 30;
            for (&slot, r) in &mut s.remotes {
                r.have = s.ran + u32::from(slot);
                r.hash_have = s.hashes_made;
                r.echo = Some((now as u32 - u32::from(slot), now - 20));
            }
            for report in [
                None,
                Some(Report {
                    tick: s.ran,
                    digest: [0x55; 32],
                }),
            ] {
                s.report = report;
                let got = s.frames_messages(now);
                assert_eq!(got, reference_frames_messages(&s, now));
                assert_eq!(got.len(), 1);
                let bytes = &got[0];
                assert_eq!(
                    bytes.capacity(),
                    bytes.len(),
                    "{slots} slots, report {report:?}"
                );
            }
        }
    }

    #[test]
    fn frames_messages_matches_reference_encoding_and_split_boundaries() {
        let info = StartInfo {
            build: "test".into(),
            rules_hash: "rules".into(),
            map_hash: "map".into(),
            setup_hash: "setup".into(),
            seed: 9,
            slots: (0..2)
                .map(|i| Slot {
                    house: i,
                    kind: SlotKind::Human,
                })
                .collect(),
            params: Params::default(),
        };
        let mut s = Session::new(Config::new(33), info.clone(), 0, 0).expect("session");
        let start_msg = wire::encode(&Envelope {
            from: 1,
            body: Body::Start(info),
        });
        s.receive(0, &start_msg);
        assert_eq!(s.phase(), Phase::Running);
        s.my_hashes.insert(0, [0x11; 32]);
        s.my_hashes.insert(1, [0x22; 32]);
        s.hashes_made = 2;
        s.report = Some(Report {
            tick: 29,
            digest: [0x33; 32],
        });
        s.remotes.get_mut(&1).unwrap().echo = Some((77, 10));

        // 1. Empty unacked window.
        s.mine.clear();
        s.next_frame = 0;
        assert_eq!(s.frames_messages(100), reference_frames_messages(&s, 100));

        // 2. Large multi-part window crossing the 48 KiB FRAME_BYTES boundary multiple times.
        let big_order = Order::Behaviour {
            actor: ObjectId(1_000_000),
            behaviour: Behaviour::AttackMove,
            attack_move: true,
            target: Some(Target::Object(ObjectId(2_000_000))),
            dest: Some(Target::Object(ObjectId(3_000_000))),
        };
        let big_frame = Frame {
            delay: 5,
            orders: vec![big_order; wire::MAX_FRAME_ORDERS],
            resume: None,
        };
        let per_frame_len = OwnFrame::new(big_frame.clone()).encoded_len;
        let frames_needed = (FRAME_BYTES * 2) / per_frame_len + 4;
        for t in 0..frames_needed as u32 {
            let mut fr = big_frame.clone();
            if t == 2 {
                fr.resume = Some(1);
            }
            s.mine.insert(t, OwnFrame::new(fr));
        }
        s.next_frame = frames_needed as u32;
        let got = s.frames_messages(500);
        let expected = reference_frames_messages(&s, 500);
        assert!(got.len() >= 3, "expected >=3 splits, got {}", got.len());
        assert_eq!(got, expected);

        // 3. Verify exact FRAME_BYTES boundary (sum == FRAME_BYTES stays in one part, +1 splits).
        let exact_frame = Frame {
            delay: 1,
            orders: vec![Order::Surrender; 100],
            resume: None,
        };
        let unit = OwnFrame::new(exact_frame.clone()).encoded_len;
        let count_fit = FRAME_BYTES / unit;
        let remainder = FRAME_BYTES - count_fit * unit;
        s.mine.clear();
        for t in 0..count_fit as u32 {
            s.mine.insert(t, OwnFrame::new(exact_frame.clone()));
        }
        let mut pad = Frame {
            delay: 1,
            ..Frame::default()
        };
        let overhead = postcard::to_allocvec(&pad).unwrap().len();
        pad.orders.resize(remainder - overhead, Order::Surrender);
        let idx = count_fit as u32;
        s.next_frame = idx + 1;
        let check = |s: &Session, bytes: usize, parts: usize| {
            let total: usize = s
                .mine
                .values()
                .map(|own| postcard::to_allocvec(&own.frame).unwrap().len())
                .sum();
            assert_eq!(total, bytes);
            let got = s.frames_messages(900);
            assert_eq!(got.len(), parts);
            assert_eq!(got, reference_frames_messages(s, 900));
        };
        s.mine.insert(idx, OwnFrame::new(pad.clone()));
        check(&s, FRAME_BYTES, 1);
        pad.orders.push(Order::Surrender);
        s.mine.insert(idx, OwnFrame::new(pad));
        check(&s, FRAME_BYTES + 1, 2);
    }

    #[test]
    fn step_with_save_false_skips_checkpoint_save() {
        struct CellSim {
            hash_calls: std::cell::Cell<u32>,
            checkpoint_calls: std::cell::Cell<u32>,
        }
        impl Simulation for CellSim {
            fn issue(&mut self, _house: HouseId, _order: Order) -> bool {
                true
            }
            fn step(&mut self) {}
            fn state_hash(&self) -> Hash {
                self.hash_calls.set(self.hash_calls.get() + 1);
                [0x42; 32]
            }
            fn checkpoint(&self) -> (Hash, Option<Vec<u8>>) {
                self.checkpoint_calls.set(self.checkpoint_calls.get() + 1);
                ([0x42; 32], Some(vec![9, 8, 7]))
            }
        }
        let info = StartInfo {
            build: "test".into(),
            rules_hash: "rules".into(),
            map_hash: "map".into(),
            setup_hash: "setup".into(),
            seed: 1,
            slots: vec![Slot {
                house: 0,
                kind: SlotKind::Human,
            }],
            params: Params {
                hash_every: 2,
                ..Params::default()
            },
        };
        let mut s = Session::new(Config::new(33), info, 0, 0).expect("session");
        let mut sim = CellSim {
            hash_calls: std::cell::Cell::new(0),
            checkpoint_calls: std::cell::Cell::new(0),
        };
        let t0 = s.step_with_save(0, &mut sim, false).expect("tick 0");
        assert!(t0.hash.is_none() && t0.saved.is_none());
        let t1 = s.step_with_save(33, &mut sim, false).expect("tick 1");
        assert_eq!(t1.hash, Some([0x42; 32]));
        assert!(t1.saved.is_none());
        assert_eq!(sim.hash_calls.get(), 1);
        assert_eq!(sim.checkpoint_calls.get(), 0);

        let _ = s.step_with_save(66, &mut sim, true).expect("tick 2");
        let t3 = s.step_with_save(99, &mut sim, true).expect("tick 3");
        assert_eq!(t3.hash, Some([0x42; 32]));
        assert_eq!(t3.saved.as_deref(), Some(&vec![9, 8, 7]));
        assert_eq!(sim.hash_calls.get(), 1);
        assert_eq!(sim.checkpoint_calls.get(), 1);
    }
}
