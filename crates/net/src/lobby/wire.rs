//! The lobby's messages between a client and the relay.
//!
//! A lobby message is a three-byte header, then the body in postcard:
//!
//! | Bytes | Value |
//! |---|---|
//! | 0, 1 | the magic `G`, `L` |
//! | 2 | [`WIRE_VERSION`], shared with the lockstep messages |
//! | 3 … | a [`ToRelay`] (client to relay) or a [`FromRelay`] (relay to client) |
//!
//! On the same connection the client also sends and receives the lockstep
//! messages of [`crate::wire`] (magic `GN`) once the game has begun; the
//! relay tells the two apart by the magic. A member who dropped from a game
//! comes back with [`ToRelay::Rejoin`] and its [`Begin::ticket`]; a live
//! peer sends it the game in [`ToRelay::Snapshot`] parts, which the relay
//! passes on as [`FromRelay::Snapshot`] (N5). During a game a peer may
//! open WebRTC data channels to the others: the relay passes the signals
//! that set one up between the game's live peers ([`ToRelay::Signal`],
//! [`FromRelay::Signal`]) and answers pings ([`ToRelay::Ping`]) so a
//! client can tell its path through the relay from a direct one (N7). This
//! is our own protocol.

use glasnost_ui::setup::{Problem, Setup, SetupRules, SlotKind};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::MemberId;
use super::content::{Chunk, ContentId, Offer};
use crate::start::{Field, Params, Slot, StartInfo};
use crate::wire::{Hash, WIRE_VERSION};
use glasnost_sim::mod_options::{self, Constraints};
use glasnost_sim::world::{AiSeat, GameSetup};

/// The first two bytes of every lobby message.
// nocite: our own netcode
pub const MAGIC: [u8; 2] = *b"GL";

/// Length of the header before the body.
// nocite: our own netcode (magic, version)
pub const HEADER_LEN: usize = 3;

/// The map of a room: the content hash every member must hold the same map
/// under (`game::session::content_hash` in the client), and what the room
/// shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapChoice {
    /// The map's content hash.
    pub hash: String,
    /// The map's name as the host's client shows it.
    pub label: String,
    /// Its start positions (S-0009 claim 23), as the host's client counts
    /// them.
    pub starts: u32,
}

/// What the room's rules offer, as the host's client reads them from its
/// rules (every member has the same rules hash, so the same values).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offered {
    /// How many countries the setup offers (S-0412 claim 15).
    pub countries: u8,
    /// The credits slider's smallest and largest value (S-0412 Import
    /// mapping).
    pub credits: (i32, i32),
    /// The unit-count slider's smallest and largest value.
    pub units: (i32, i32),
    /// Imported starting credits, which can fall outside the slider.
    pub default_credits: i32,
    /// Imported starting unit count, also independent of the slider.
    pub default_units: i32,
}

impl From<&SetupRules> for Offered {
    fn from(rules: &SetupRules) -> Self {
        Self {
            countries: rules.countries.len().min(255) as u8,
            credits: (rules.money_range.0, rules.money_range.1),
            units: rules.units_range,
            default_credits: rules.money,
            default_units: rules.units,
        }
    }
}

/// A change to the room's setup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edit {
    /// Claim a free saved row, or as host assign/swap players.
    Seat {
        /// Seat assignment the sender is looking at.
        revision: u64,
        /// Occupied source row.
        from: u8,
        /// Another saved human row.
        to: u8,
    },
    /// The host explicitly leaves a vacant saved army idle, or waits again.
    Idle {
        /// Seat assignment the sender is looking at.
        revision: u64,
        /// Vacant human row.
        row: u8,
        /// Whether this army may start without a player.
        idle: bool,
    },
    /// The host chooses the map in a room without a layout binding.
    Map(MapChoice),
    /// Choose an installed or packaged row in a room with a layout binding.
    UnboundMap {
        /// Revision seen when the host chose this row.
        revision: u64,
        /// May have exactly the same hash and name as the generated row.
        map: MapChoice,
    },
    /// Restore the offered layout together with its original options.
    SelectBoundLayout {
        /// Revision seen when the host confirmed the switch.
        revision: u64,
    },
    /// The host replaces one typed value in the current setup.
    ModOption {
        /// Revision seen when the host chose the new value.
        revision: u64,
        /// Effective package ID.
        #[serde(deserialize_with = "option_owner")]
        mod_id: String,
        /// Unique key in the active set.
        #[serde(deserialize_with = "option_key")]
        key: String,
        /// Proposed value, checked against the room's frozen constraints.
        value: mod_options::Value,
    },
    /// The host opens a row for a person ([`SlotKind::Human`]), gives it to
    /// a computer player or closes it. A row a person has taken is not
    /// changed this way.
    Row {
        /// The row.
        row: u8,
        /// Its new kind.
        kind: SlotKind,
    },
    /// A person sets the choices of their own row, or the host those of a
    /// computer row. `None` is "random" (start, country, colour) or "no
    /// team".
    Choices {
        /// The row.
        row: u8,
        /// An index into the offered countries.
        country: Option<u8>,
        /// A colour slot 0 … 7.
        colour: Option<u8>,
        /// A team 1 … 4.
        team: Option<u8>,
        /// A start position, 0-based.
        start: Option<u32>,
        /// A computer row's script and difficulty (our own AI, #449); a
        /// person's row keeps the default.
        ai: AiSeat,
    },
    /// The host sets the game-wide values.
    Game {
        /// The credits setting.
        credits: i32,
        /// The unit-count setting.
        units: i32,
        /// Short game, superweapons, crates, build off ally, redeploy.
        flags: [bool; 5],
        /// The speed control's position 0 … 6.
        speed: u8,
        /// Our own *Pathing and other fixes* layer (M8 step C7).
        fixes: bool,
    },
}

// Check the borrowed postcard strings before copying either identifier.
fn option_owner<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let id = <&str>::deserialize(d)?;
    mod_options::valid_mod_id(id)
        .then(|| id.to_owned())
        .ok_or_else(|| serde::de::Error::custom("invalid mod ID"))
}

fn option_key<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let key = <&str>::deserialize(d)?;
    mod_options::valid_key(key)
        .then(|| key.to_owned())
        .ok_or_else(|| serde::de::Error::custom("invalid mod option key"))
}

/// A client's message to the relay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::large_enum_variant)]
pub enum ToRelay {
    /// Create a room and become its host, on the first person's row of
    /// `setup`.
    Create {
        /// The room's shared content, if any.
        offer: Option<Offer>,
        /// The person's name, as the room shows it.
        name: String,
        /// The client's build.
        build: String,
        /// Its `sim_rules_hash`.
        rules_hash: String,
        /// What its rules offer.
        offered: Offered,
        /// The map.
        map: MapChoice,
        /// The first setup (the client's defaults).
        setup: Setup,
        /// Compact domains for validation. Peers derive their own from the ZIPs.
        constraints: Constraints,
    },
    /// Ask what a room is, before joining it.
    Peek {
        /// The room code.
        code: String,
    },
    /// Join a room on its first open person's row.
    Join {
        /// The room's shared content, if any.
        content: Option<ContentId>,
        /// The room code.
        code: String,
        /// The person's name.
        name: String,
        /// The client's build.
        build: String,
        /// Its `sim_rules_hash`.
        rules_hash: String,
        /// The content hash of its copy of the room's map.
        map_hash: String,
        /// Echo the map source from the last preview, even for equal hashes.
        option_layout_selected: bool,
    },
    /// Pull one window of content before joining or resuming a room.
    Fetch {
        /// Target room.
        code: String,
        /// Identity accepted by the guest.
        id: ContentId,
        /// Start of this window.
        offset: u32,
        /// Only a returning player can request content during play.
        resume: Option<(u8, Ticket)>,
    },
    /// A piece of content requested by a particular connection.
    Supply {
        /// The receiver specified in the request from the hub.
        to: MemberId,
        /// One piece of the requested window.
        chunk: Chunk,
    },
    /// Leave the room (before the start; after it, the slot is dropped).
    Leave,
    /// Change the setup.
    Edit(Edit),
    /// Say ready, or not, for the current setup, with the content hash of
    /// the client's copy of the room's map.
    Ready {
        /// Revision of the saved seats or mod options shown to the guest.
        seat_revision: u64,
        /// Ready or not.
        ready: bool,
        /// The client's map hash.
        map_hash: String,
    },
    /// The host starts the game.
    Start {
        /// Revision of the saved seats or mod options shown to the host.
        seat_revision: u64,
    },
    /// A chat line to everyone in the room, before or during its game. It
    /// never reaches a simulation.
    Chat {
        /// What was typed.
        text: String,
    },
    /// Come back to a game after a drop, on the slot of `ticket` (N5). The
    /// relay answers [`FromRelay::Rejoined`] and has a live peer send the
    /// game.
    Rejoin {
        /// The room's shared content, if any.
        content: Option<ContentId>,
        /// The room code.
        code: String,
        /// The slot.
        slot: u8,
        /// The slot's ticket, from the member's [`Begin`].
        ticket: Ticket,
        /// The client's build.
        build: String,
        /// Its `sim_rules_hash`.
        rules_hash: String,
        /// Mission interruption generation and retained veto, for campaign
        /// rooms (`#631`). Checked only after ticket auth and acceptance.
        mission: Option<MissionRejoin>,
    },
    /// One part of the game for a rejoining peer, from the peer the relay
    /// asked ([`crate::wire::Body::Serve`]); parts go in order, from 0,
    /// each with the number of the ask ([`FromRelay::Serving`]).
    Snapshot(Part),
    /// The rejoining peer has run every tick it has the frames for: it
    /// may be readmitted.
    CaughtUp,
    /// A WebRTC signal for the peer of slot `to` in the client's game (N7).
    /// The relay passes it on, from the sender's slot, only between the
    /// game's live peers and only at a limited rate; one it does not pass
    /// on is dropped without an answer.
    Signal {
        /// The receiving peer's slot.
        to: u8,
        /// The sender's attempt at a link to that peer: a signal of another
        /// attempt starts the link afresh.
        attempt: u32,
        /// The signal.
        signal: Signal,
    },
    /// The relay answers with [`FromRelay::Pong`] carrying the same stamp
    /// (N7: the round trip through the relay).
    Ping {
        /// The client's clock, in milliseconds (wrapping).
        stamp: u32,
    },
    /// Fixed-size terminal outcome report from an original human slot in a
    /// co-op campaign mission (`#631` R5).
    MissionResult(MissionReport),
    /// Latches a permanent disagreement/veto on the current co-op mission run
    /// (`#631` R5).
    MissionAbort {
        /// Hub-generated game instance ID.
        instance: [u8; 16],
        /// Agreed room content ID.
        content: ContentId,
        /// Authoritative game seed.
        seed: u32,
        /// Bounded reason for the abort/veto.
        reason: String,
    },
    /// Reliable answer from the serving donor that no live readmission marker
    /// can be emitted for `(slot, serve)` (`#631` R4 P1).
    MissionNoMarker {
        /// Hub-generated game instance ID.
        instance: [u8; 16],
        /// Dropped human slot whose readmission was asked.
        slot: u8,
        /// Serve attempt ID matching [`FromRelay::MissionReadmitAsk`].
        serve: u32,
        /// Whether the cutoff was horizon (`frame >= S`) or donor terminal.
        kind: NoMarkerKind,
        /// The donor's `next_frame` index `m` when the ask was resolved.
        frame: u32,
    },
}

/// Mission-specific immutable match identity and per-slot interruption
/// generation delivered on [`Begin`] and [`FromRelay::Rejoined`] (`#631`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionBegin {
    /// Fresh 16-byte Hub-generated game instance identifier.
    pub instance: [u8; 16],
    /// Hub-issued per-slot interruption generation for the current attachment.
    pub interruption_gen: u64,
    /// Whether the Hub has already latched failure/abort on this run
    /// (propagated on `Rejoined` so reconnecting peers enforce disputed-save veto).
    pub prior_abort: bool,
}

/// Mission interruption metadata carried on [`ToRelay::Rejoin`] (`#631`).
/// Validated by Hub only after ticket authentication and acceptance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionRejoin {
    /// The Hub-issued `interruption_gen` from the client's previous attachment,
    /// if an independent interruption record was preserved.
    pub prior_gen: Option<u64>,
    /// Whether the client latched a local veto/disagreement that must be
    /// delivered to Hub even if an earlier abort was lost.
    pub veto: bool,
}

/// Canonical terminal outcome classification for a co-op mission (`#631` R5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MissionResultKind {
    /// Every original human won, none surrendered or was defeated, no AI won,
    /// and the mission controller did not fault.
    Success,
    /// Match ended in a draw / all-loss outcome.
    Draw,
    /// Match ended without meeting the mission success predicate.
    Failure,
}

impl From<glasnost_ai::game::MissionOutcome> for MissionResultKind {
    fn from(outcome: glasnost_ai::game::MissionOutcome) -> Self {
        match outcome {
            glasnost_ai::game::MissionOutcome::Success => Self::Success,
            glasnost_ai::game::MissionOutcome::Draw => Self::Draw,
            glasnost_ai::game::MissionOutcome::Failure => Self::Failure,
        }
    }
}

/// Fixed-size terminal report submitted by each original human slot upon
/// reaching final live outcome in a co-op campaign mission (`#631` R5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionReport {
    /// Hub-generated game instance ID from [`MissionBegin::instance`].
    pub instance: [u8; 16],
    /// Agreed room content ID.
    pub content: ContentId,
    /// Authoritative game seed.
    pub seed: u32,
    /// Common match digest (`StartInfo::mission_match_digest`).
    pub match_digest: [u8; 32],
    /// Completed global simulation ticks (`saved_base + ran`).
    pub completed_ticks: i32,
    /// Completed session frames from frame zero of this session.
    pub ran: u32,
    /// Final rolling 32-byte periodic checkpoint chain digest.
    pub chain: [u8; 32],
    /// Exact finalized `Game::state_hash` at the terminal boundary.
    pub state_hash: Hash,
    /// Canonical mission outcome classification.
    pub result: MissionResultKind,
}

/// The unanimously agreed terminal tuple in [`MissionDecision`] (`#631` R5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionAgreed {
    /// Completed global simulation ticks.
    pub completed_ticks: i32,
    /// Completed session frames.
    pub ran: u32,
    /// Final rolling periodic checkpoint chain digest.
    pub chain: [u8; 32],
    /// Exact finalized `Game::state_hash`.
    pub state_hash: Hash,
    /// Unanimous mission outcome classification.
    pub result: MissionResultKind,
}

impl MissionAgreed {
    /// Extract the agreed terminal tuple from a [`MissionReport`].
    pub fn from_report(report: &MissionReport) -> Self {
        Self {
            completed_ticks: report.completed_ticks,
            ran: report.ran,
            chain: report.chain,
            state_hash: report.state_hash,
            result: report.result,
        }
    }
}

/// Final co-op mission terminal rendezvous decision sent by Hub (`#631` R5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionDecision {
    /// Hub-generated game instance ID.
    pub instance: [u8; 16],
    /// Agreed room content ID.
    pub content: ContentId,
    /// Authoritative game seed.
    pub seed: u32,
    /// Common match digest (zeros when failed prior to any report).
    pub match_digest: [u8; 32],
    /// Exact agreed tuple when all original human slots agreed unanimously;
    /// `None` on mismatch, abort, veto, or timeout.
    pub agreed: Option<MissionAgreed>,
    /// Optional human-readable failure reason when `agreed` is `None`.
    pub reason: Option<String>,
}

impl MissionDecision {
    /// Whether this decision is a unanimous agreement matching `report` exactly.
    pub fn matches_report(&self, report: &MissionReport) -> bool {
        self.instance == report.instance
            && self.content == report.content
            && self.seed == report.seed
            && self.match_digest == report.match_digest
            && self.agreed == Some(MissionAgreed::from_report(report))
    }
}

/// Why the serving donor cannot emit a live readmission marker for a dropped
/// mission slot (`#631` R2/R3/R4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoMarkerKind {
    /// The donor's next frame horizon `m` has reached or passed the drop's
    /// frozen surrender tick `S` (`m >= S`).
    Horizon,
    /// The donor reached terminal outcome without emitting a marker.
    Terminal,
}

/// A WebRTC signal (N7): the session description of an offer or an answer,
/// or an ICE candidate as the browsers write it in JSON
/// (`RTCIceCandidateInit`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Signal {
    /// An offer's SDP.
    Offer(String),
    /// An answer's SDP.
    Answer(String),
    /// An ICE candidate, in JSON.
    Candidate(String),
    /// This end makes no direct links (relay-only): its answer to an offer,
    /// so that the offering end stops offering to it until its slot plays
    /// again (a rejoined process may have the links on). It carries no
    /// text (M9 N8c).
    Decline,
}

/// The longest signal, in bytes: an SDP of one data channel and its ICE
/// lines is a few kilobytes.
// nocite: our own netcode
pub const MAX_SIGNAL: usize = 16 * 1024;

impl Signal {
    /// The signal's text.
    pub fn text(&self) -> &str {
        match self {
            Signal::Offer(t) | Signal::Answer(t) | Signal::Candidate(t) => t,
            Signal::Decline => "",
        }
    }

    /// Whether the signal looks like one: at most [`MAX_SIGNAL`] bytes of
    /// printable ASCII and line ends, a description starting with the SDP
    /// version line, a candidate a JSON object; a decline has nothing to
    /// check. Both the relay and the receiving client check it; the WebRTC
    /// stack reads the rest.
    pub fn plausible(&self) -> bool {
        if *self == Signal::Decline {
            return true;
        }
        let t = self.text();
        let ascii = t
            .bytes()
            .all(|b| (0x20..0x7f).contains(&b) || b == b'\r' || b == b'\n');
        let shape = match self {
            Signal::Offer(t) | Signal::Answer(t) => t.starts_with("v=0"), // nocite: SDP's version line (RFC 8866)
            Signal::Candidate(t) => t.starts_with('{') && t.ends_with('}'),
            Signal::Decline => true,
        };
        !t.is_empty() && t.len() <= MAX_SIGNAL && ascii && shape
    }
}

/// A slot's secret, given only to its member in [`Begin`]: the proof that
/// a rejoin is that member's (N5).
pub type Ticket = [u8; 16];

/// One part of a rejoining peer's game ([`crate::rejoin`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    /// The number of the relay's ask to serve that this part answers
    /// ([`FromRelay::Serving`]): the relay passes on only the parts of its
    /// latest ask, so parts still on the way from an earlier one go no
    /// further (#490). The rejoining peer need not read it.
    pub serve: u32,
    /// Its number, from 0.
    pub part: u32,
    /// How many parts there are.
    pub parts: u32,
    /// Its bytes.
    pub bytes: Vec<u8>,
}

/// A value that is out of range or malformed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Value {
    /// A person's name.
    Name,
    /// A build, hash or label.
    Text,
    /// A row number.
    Row,
    /// A country index.
    Country,
    /// A colour slot.
    Colour,
    /// A team.
    Team,
    /// A start position.
    Start,
    /// The credits setting.
    Credits,
    /// The unit-count setting.
    Units,
    /// The speed control.
    Speed,
    /// The map's start count.
    Starts,
    /// The offered values.
    Offered,
    /// Unknown, missing or invalid mod option.
    ModOption,
}

impl Value {
    /// The value's name, for messages.
    pub fn name(self) -> &'static str {
        match self {
            Value::Name => "name",
            Value::Text => "text",
            Value::Row => "row",
            Value::Country => "country",
            Value::Colour => "colour",
            Value::Team => "team",
            Value::Start => "start position",
            Value::Credits => "credits",
            Value::Units => "unit count",
            Value::Speed => "game speed",
            Value::Starts => "start count",
            Value::Offered => "offered values",
            Value::ModOption => "mod option",
        }
    }
}

/// Why the relay did not do what a client asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    /// A value differs from the room's: the protocol version, the build,
    /// the rules hash or the map hash.
    Mismatch(Field),
    /// No room has that code.
    NoRoom,
    /// The room has no open person's row.
    RoomFull,
    /// The relay holds as many rooms as it may.
    TooManyRooms,
    /// The room's game has begun.
    Playing,
    /// The client is in no room.
    NotInRoom,
    /// The client is in a room already.
    InRoom,
    /// Only the host may do that.
    NotHost,
    /// That row is not the client's to change.
    NotYours(u8),
    /// A person has taken that row.
    Seated(u8),
    /// That row is not offered on this map (S-0412 claim 15).
    NoRow(u8),
    /// A value is out of range or malformed.
    Bad(Value),
    /// The setup has a problem (two players share a colour or a start, too
    /// many or too few players, an unknown country, no map).
    Setup(Problem),
    /// An action refers to earlier seats, mod options or layout selection.
    SeatsChanged,
    /// A person's row has nobody on it.
    Open(u8),
    /// The person on that row is not ready.
    NotReady(u8),
    /// Chat lines came faster than the relay passes them on; this one was
    /// not sent.
    ChatTooFast,
    /// A rejoin's ticket is not that slot's (N5).
    Ticket,
    /// A rejoin came after the slot's grace period: its house surrendered.
    Surrendered,
    /// Another person is rejoining the game; try again in a moment.
    Rejoining,
    /// A rejoin's room has no game, or nobody left in it to send the game.
    NoGame,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Mismatch(field) => write!(f, "the {field} differs from the room's"),
            Refusal::NoRoom => f.write_str("no room has that code"),
            Refusal::RoomFull => f.write_str("the room is full"),
            Refusal::TooManyRooms => f.write_str("the relay has no room for another room"),
            Refusal::Playing => f.write_str("the room's game has begun"),
            Refusal::NotInRoom => f.write_str("not in a room"),
            Refusal::InRoom => f.write_str("already in a room"),
            Refusal::NotHost => f.write_str("only the host may do that"),
            Refusal::NotYours(r) => write!(f, "row {} is not yours", r + 1),
            Refusal::Seated(r) => write!(f, "a person is on row {}", r + 1),
            Refusal::NoRow(r) => write!(f, "this map has no row {}", r + 1),
            Refusal::Bad(v) => write!(f, "bad {}", v.name()),
            Refusal::Setup(p) => write!(f, "{p}"),
            Refusal::SeatsChanged => {
                f.write_str("the setup or seats changed. Check the room and try again.")
            }
            Refusal::Open(r) => write!(f, "nobody is on row {}", r + 1),
            Refusal::NotReady(r) => write!(f, "the person on row {} is not ready", r + 1),
            Refusal::ChatTooFast => f.write_str("chat lines too fast; that one was not sent"),
            Refusal::Ticket => f.write_str("that slot is not yours to rejoin"),
            Refusal::Surrendered => f.write_str(
                "too late to rejoin: the grace period ran out and the house surrendered",
            ),
            Refusal::Rejoining => {
                f.write_str("another player is rejoining the game; try again in a moment")
            }
            Refusal::NoGame => f.write_str("that room has no game to rejoin"),
        }
    }
}

/// A member as the room shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberView {
    /// The member.
    pub id: MemberId,
    /// The row it has taken.
    pub row: u8,
    /// Its name.
    pub name: String,
    /// Whether it is ready for the current setup.
    pub ready: bool,
}

/// The room as a member sees it, sent after every change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomView {
    /// Changes on saved seat updates and on fresh mod option or bound map edits.
    pub seat_revision: u64,
    /// Vacant saved rows the host explicitly allowed to stay idle.
    pub idle: [bool; glasnost_ui::setup::MAX_SLOTS],
    /// The room's shared content, if any.
    pub content: Option<ContentId>,
    /// The room code.
    pub code: String,
    /// The member this view is for.
    pub you: MemberId,
    /// The host.
    pub host: MemberId,
    /// The room's build.
    pub build: String,
    /// The room's rules hash.
    pub rules_hash: String,
    /// What the room's rules offer.
    pub offered: Offered,
    /// The map.
    pub map: MapChoice,
    /// The setup; its `map` index is 0 (the client puts in its own index of
    /// `map`).
    pub setup: Setup,
    /// The members, by row.
    pub members: Vec<MemberView>,
}

/// What a room is, for a client deciding to join it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomInfo {
    /// The room's shared content, if any.
    pub offer: Option<Offer>,
    /// The room code.
    pub code: String,
    /// The room's build.
    pub build: String,
    /// The room's rules hash.
    pub rules_hash: String,
    /// The map.
    pub map: MapChoice,
    /// Whether this is the generated row bound to the setup's options.
    pub option_layout_selected: bool,
    /// The persons in the room.
    pub persons: u8,
    /// Open persons' rows.
    pub open: u8,
    /// Whether its game has begun.
    pub playing: bool,
}

/// The start of a room's game: the same values for every member but `you`.
/// Each member builds its game setup from `setup` with its own rules and
/// map, then its [`StartInfo`] with [`StartInfo::for_game`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Begin {
    /// The room's shared content, if any.
    pub content: Option<ContentId>,
    /// The build.
    pub build: String,
    /// The rules hash.
    pub rules_hash: String,
    /// The map.
    pub map: MapChoice,
    /// The game seed (the relay's host randomness).
    pub seed: u32,
    /// The setup as it was started, its colours on "random" given their
    /// slots ([`Setup::resolve_colours`]); its `map` index is 0.
    pub setup: Setup,
    /// The slot table, in house order ([`Setup::house_order`]).
    pub slots: Vec<Slot>,
    /// The setup row of each slot.
    pub rows: Vec<u8>,
    /// The name of each slot's player, for the client to show (the houses
    /// themselves are named by [`Setup::lobby`]).
    pub names: Vec<String>,
    /// The lockstep parameters.
    pub params: Params,
    /// The receiving member's slot.
    pub you: u8,
    /// The receiving member's ticket for a rejoin of its slot (N5); only
    /// that member is sent it.
    pub ticket: Ticket,
    /// Mission-specific game instance, interruption generation, and prior-abort
    /// latch; present iff this room is a pinned co-op campaign mission (`#631`).
    pub mission: Option<MissionBegin>,
}

impl Begin {
    /// The setup with the client's own index of the room's map.
    pub fn local_setup(&self, map_index: usize) -> Setup {
        let mut s = self.setup.clone();
        s.map = map_index;
        s
    }

    /// Check a start against the last setup this player saw in the room.
    /// The lobby identifies a person by row, the game by slot. Random
    /// colours must be resolved before comparing the two (S-0009 claim 19).
    pub fn check_room(&self, room: &RoomView) -> Result<(), Field> {
        if self.content != room.content {
            return Err(Field::Content);
        }
        if self.map != room.map {
            return Err(Field::MapHash);
        }
        if self.mission.is_some()
            && (room.idle.iter().any(|&idle| idle)
                || self
                    .slots
                    .iter()
                    .any(|s| s.kind == crate::start::SlotKind::Idle))
        {
            return Err(Field::Slots);
        }
        let mut setup = room.setup.clone();
        setup.resolve_colours(self.seed);
        if self.setup != setup {
            return Err(Field::Setup);
        }
        let order = setup.house_order();
        if order
            .iter()
            .copied()
            .ne(self.rows.iter().copied().map(usize::from))
        {
            return Err(Field::Slots);
        }
        for (i, &row) in order.iter().enumerate() {
            if room.idle[row]
                != self
                    .slots
                    .get(i)
                    .is_some_and(|s| s.kind == crate::start::SlotKind::Idle)
                || room.idle[row]
                    && (room.setup.slots[row].kind != SlotKind::Human
                        || room.members.iter().any(|m| usize::from(m.row) == row))
            {
                return Err(Field::Slots);
            }
        }
        let me = room
            .members
            .iter()
            .find(|m| m.id == room.you)
            .ok_or(Field::Slot)?;
        if self.rows.get(usize::from(self.you)) != Some(&me.row) {
            return Err(Field::Slot);
        }
        Ok(())
    }

    /// Check the seed and player assignments used to load a game against
    /// the room's, including for a shared start or a reconnect.
    pub fn check_setup(&self, game: &GameSetup) -> Result<(), Field> {
        self.check_saved_setup(game, false)
    }

    /// Idle is a network-only role. It can replace an original human slot
    /// only when both sides agreed on a saved game (never in a campaign
    /// mission room).
    pub fn check_saved_setup(&self, game: &GameSetup, saved: bool) -> Result<(), Field> {
        let mut slots = crate::start::slots_of(game);
        if self.mission.is_some() {
            if self
                .slots
                .iter()
                .any(|s| s.kind == crate::start::SlotKind::Idle)
            {
                return Err(Field::Slots);
            }
        } else if saved {
            for (slot, wire) in slots.iter_mut().zip(&self.slots) {
                if slot.kind == crate::start::SlotKind::Human
                    && wire.kind == crate::start::SlotKind::Idle
                {
                    slot.kind = wire.kind;
                }
            }
        }
        if slots != self.slots {
            return Err(Field::Slots);
        }
        if game.seed != self.seed {
            return Err(Field::Seed);
        }
        Ok(())
    }

    /// The start values of the lockstep session for `game`, the game setup
    /// the member built from [`Begin::setup`]. A setup whose slot table or
    /// seed is not the room's is refused on that field. Shared content
    /// requires the loaded programs and rules in [`StartInfo::for_game`].
    pub fn start_info(&self, game: &GameSetup) -> Result<StartInfo, Field> {
        if self.content.is_some()
            || self.mission.is_some()
            || !self.setup.mod_options.is_empty()
            || self.setup.option_layout_selected
        {
            return Err(Field::Content);
        }
        self.check_setup(game)?;
        Ok(StartInfo::new(
            &self.build,
            &self.rules_hash,
            &self.map.hash,
            game,
            self.params,
        ))
    }
}

/// The relay's message to a client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::large_enum_variant)]
pub enum FromRelay {
    /// The room after a change (to every member).
    Room(RoomView),
    /// The answer to [`ToRelay::Peek`].
    Info(RoomInfo),
    /// Serve one bounded window of the agreed content.
    Requested {
        /// Target connection, opaque to the serving client.
        to: MemberId,
        /// The agreed identity.
        id: ContentId,
        /// Start of the requested window.
        offset: u32,
    },
    /// Release a queued window when its receiver goes away.
    CancelSupply {
        /// The connection named in the earlier request.
        to: MemberId,
    },
    /// An ordered piece of a requested window.
    Content(Chunk),
    /// A request was refused.
    Refused(Refusal),
    /// The game begins (to every member).
    Begin(Begin),
    /// The relay closes the connection, and why.
    Closing(String),
    /// A member's chat line (to every member, the sender too).
    Chat(ChatLine),
    /// The answer to [`ToRelay::Rejoin`]: the game's start values, as at
    /// its start (N5). The game itself follows in [`FromRelay::Snapshot`].
    Rejoined(Begin),
    /// One part of the game, for a rejoining peer.
    Snapshot(Part),
    /// A WebRTC signal from the peer of slot `from` of the game (N7).
    Signal {
        /// The sending peer's slot.
        from: u8,
        /// Its attempt at the link ([`ToRelay::Signal`]).
        attempt: u32,
        /// The signal.
        signal: Signal,
    },
    /// The answer to [`ToRelay::Ping`].
    Pong {
        /// The stamp the client sent.
        stamp: u32,
    },
    /// The number of the relay's ask to serve the rejoin of `slot`, sent
    /// just before that ask ([`crate::wire::Body::Serve`]): the peer puts
    /// it in every [`Part`] it sends for that ask (#490).
    Serving {
        /// The rejoining slot.
        slot: u8,
        /// The ask's number.
        serve: u32,
    },
    /// Final co-op mission terminal rendezvous decision (`#631` R5).
    MissionDecision(MissionDecision),
    /// Ordered mission-room live readmission ask sent to the serving donor in
    /// place of bare [`crate::wire::Body::Resume`] (`#631` R4 P1).
    MissionReadmitAsk {
        /// Hub-generated game instance ID.
        instance: [u8; 16],
        /// Dropped human slot requesting live readmission.
        slot: u8,
        /// Serve attempt ID for this rejoin.
        serve: u32,
        /// Frozen surrender tick `S = kept + grace_ticks` for this drop.
        surrender_at: u32,
    },
}

/// A chat line as the relay passes it on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatLine {
    /// Who said it.
    pub from: MemberId,
    /// Their row when they said it.
    pub row: u8,
    /// Their name.
    pub name: String,
    /// The line, cleaned ([`super::room::clean_chat`]).
    pub text: String,
}

/// Why bytes are not a lobby message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Shorter than the header.
    Short,
    /// Not a lobby message.
    Magic,
    /// Another version of the protocol.
    Version(u8),
    /// The body cannot be read.
    Body(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Short => f.write_str("message shorter than its header"),
            Error::Magic => f.write_str("not a Glasnost lobby message"),
            Error::Version(v) => write!(f, "wire version {v}, the relay speaks {WIRE_VERSION}"),
            Error::Body(e) => write!(f, "unreadable message body: {e}"),
        }
    }
}

/// Whether `bytes` start as a lobby message.
pub fn is_lobby(bytes: &[u8]) -> bool {
    bytes.get(..2) == Some(&MAGIC[..])
}

/// Writes a lobby message.
pub fn encode<T: Serialize>(msg: &T) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + 64); // nocite: our own netcode (a first guess at a message's size)
    out.extend_from_slice(&MAGIC);
    out.push(WIRE_VERSION);
    postcard::to_extend(msg, out).expect("a lobby message serializes")
}

/// Reads a lobby message. Never panics on hostile bytes.
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    if bytes.len() < HEADER_LEN {
        return Err(Error::Short);
    }
    if !is_lobby(bytes) {
        return Err(Error::Magic);
    }
    if bytes[2] != WIRE_VERSION {
        return Err(Error::Version(bytes[2]));
    }
    let (msg, rest) =
        postcard::take_from_bytes(&bytes[HEADER_LEN..]).map_err(|e| Error::Body(e.to_string()))?;
    if !rest.is_empty() {
        return Err(Error::Body(format!("{} trailing bytes", rest.len())));
    }
    Ok(msg)
}
