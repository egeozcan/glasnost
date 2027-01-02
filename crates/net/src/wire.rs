//! The wire format: what one peer's message holds and how it is written.
//!
//! A message is a four-byte header, then the body in postcard (the
//! workspace's serializer, also used by saves and replays):
//!
//! | Bytes | Value |
//! |---|---|
//! | 0, 1 | the magic `G`, `N` |
//! | 2 | [`WIRE_VERSION`] |
//! | 3 | the sender's slot, or [`RELAY`] for the relay's own messages |
//! | 4 … | the [`Body`] in postcard |
//!
//! The header is read before the body, so a peer of another wire version is
//! refused by name ([`WireError::Version`]) even when its body cannot be
//! read. Every message is sent to every other peer of the session (the
//! relay of N2 forwards it, a mesh transport copies it to each link).
//!
//! Only the relay speaks as [`RELAY`], and only the relay sends
//! [`Body::Dropped`], [`Body::Serve`], [`Body::Resume`] and
//! [`Body::Closing`]: it checks the sender byte of every message it
//! forwards against the sender's slot and never forwards one of those from
//! a client, and a session takes them only from [`RELAY`] (N2, N5, N7). Version 2 added that rule and the lobby's
//! messages ([`crate::lobby::wire`]), which share this version; version 3
//! the lobby's chat (N3); version 4 the desync report's digest in
//! [`Frames::report`] (N4); version 5 the rejoin (N5): [`Body::Serve`],
//! [`Body::Resume`], [`Frame::resume`] and the grace period in the start
//! values; version 6 the direct links (N7): [`Body::Closing`],
//! [`Body::Held`] and the lobby's signalling and ping; version 7 the
//! relay-only end's answer to an offer, [`crate::lobby::Signal::Decline`]
//! (N8c); version 8 the speed order [`Order::GameSpeed`] in a frame's
//! orders (S-0201 claim 17, M8 A3 intake 8).
//!
//! **Direct links (N7).** A peer may also copy its [`Body::Frames`]
//! messages, and only those, onto a WebRTC data channel to another peer. The
//! relay still gets every message, so the data channel only shortens the
//! path, and a receiver keeps whichever copy of a frame comes first. A data
//! channel carries no relay in between: a receiver takes from it only
//! frames whose sender byte is the slot that channel was opened for, never
//! a frame that carries a readmission marker ([`Frame::resume`]), and never
//! one more than a lead ahead of the frames the relay has passed on
//! (`Session`). When a slot that had direct links drops, the relay first
//! asks its direct peers which of its frames they hold beyond those it
//! forwarded ([`Body::Closing`]), passes the answers on to everyone
//! ([`Body::Held`]) and only then sends the [`Body::Dropped`], whose `kept`
//! counts them.
//!
//! This is our own protocol (docs/development.md, *Multiplayer (M9)*); it is
//! not compatible with the original game's clients.

use std::fmt;
use std::marker::PhantomData;

use glasnost_sim::orders::Order;
use serde::de::{self, Deserializer, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};

use crate::start::{Params, Slot, StartInfo};

/// The first two bytes of every message.
// nocite: our own netcode
pub const MAGIC: [u8; 2] = *b"GN";

/// The wire format's version. Bump it whenever a message's layout changes.
/// Version 9 (M8 step C7): the room's setup and `Edit::Game` carry the
/// *Pathing and other fixes* choice. Version 10 (M8 A3 intake 50): the
/// route-mode order kinds. Version 11 (M8 A3 intake 56): the point join
/// names its point by place. Version 12 (M8 A3 intake 63): the point add
/// carries its order's place. Version 13 (#449): a setup row and the
/// choices edit carry a computer row's AI script and difficulty. Version
/// 14 (#490): a snapshot part carries the number of the relay's ask to
/// serve, which the relay sends in `FromRelay::Serving`. Version 15 adds
/// room content offers, explicit download requests and pinned rejoin content.
/// Version 16 binds each ZIP in an ordered offer to its length and digest.
/// Version 17 adds saved rooms, seat changes and idle human slots.
/// Version 18 adds the optional skirmish upgrade purchase order.
/// Version 19 adds typed lobby options and binds the generated map source.
/// Version 20 adds mod-defined actions with optional sources and typed targets.
/// Version 21 (#634) adds `ModTarget::Choice { offer_id }` for scripted HUD choice cards.
/// Version 22 (#631) adds campaign mission room offers, co-op terminal agreement,
/// and ordered mission readmission control.
// nocite: our own netcode
pub const WIRE_VERSION: u8 = 22;

/// The sender byte of the relay's own messages. No slot table has this many
/// slots (a game has at most eight players), so no peer has this slot.
// nocite: our own netcode
pub const RELAY: u8 = 255;

/// Length of the header before the body.
// nocite: our own netcode (magic, version, slot)
pub const HEADER_LEN: usize = 4;

/// A state hash: the 32 bytes of the SHA-256 digest of the game state.
pub type Hash = [u8; 32];

/// One message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Envelope {
    /// The sender's slot.
    pub from: u8,
    /// What it says.
    pub body: Body,
}

/// The kinds of message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Body {
    /// The session start values (the handshake). Sent until every other
    /// peer is seen running.
    Start(StartInfo),
    /// Frames, acknowledgements, round-trip echoes and state hashes.
    Frames(Frames),
    /// A slot has left the session: its frames from number `kept` on are
    /// empty and no longer awaited. Only the relay sends it, as [`RELAY`],
    /// after the last frame of that slot it forwarded to every other peer.
    /// Unless the slot rejoins, its house surrenders on tick `kept +
    /// grace_ticks` (N5).
    Dropped {
        /// The slot that left.
        slot: u8,
        /// How many of its frames (from frame 0) count.
        kept: u32,
    },
    /// The relay asks this peer to send the game to `slot`'s rejoining
    /// peer (`on`), or no longer (N5): the peer keeps its frames until that
    /// peer acknowledges them, sends them even when no other peer is live,
    /// and its caller sends the snapshot ([`crate::rejoin`]).
    Serve {
        /// The rejoining slot.
        slot: u8,
        /// Start or stop.
        on: bool,
    },
    /// The relay asks this peer to readmit `slot`, whose rejoining peer has
    /// caught up: the next frame it makes carries [`Frame::resume`] (N5).
    Resume {
        /// The rejoining slot.
        slot: u8,
    },
    /// A slot that had direct links is leaving (N7): the relay asks this
    /// peer for that slot's frames it holds from frame `forwarded` on (the
    /// relay forwarded the ones before to everyone). The peer takes no more
    /// of that slot's frames from a data channel and answers with
    /// [`Body::Held`]. Only the relay sends it, as [`RELAY`].
    Closing {
        /// The slot that leaves.
        slot: u8,
        /// How many of its frames (from frame 0) the relay forwarded.
        forwarded: u32,
    },
    /// Frames of a leaving slot (N7): from a peer to the relay, those it
    /// holds or has run from the relay's `forwarded` on, without a gap, as
    /// its answer to [`Body::Closing`]; from the relay ([`RELAY`]) to every
    /// peer, the answers put together, before the [`Body::Dropped`] that
    /// counts them. Long answers come in parts; `last` ends one.
    Held {
        /// The slot that leaves.
        slot: u8,
        /// The number of the first frame in `frames`.
        first: u32,
        /// Its frames `first`, `first + 1`, … in order.
        frames: Vec<Frame>,
        /// The last part of this answer.
        last: bool,
    },
}

/// The lockstep traffic of one peer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frames {
    /// The sender's clock when it sent this message, in milliseconds
    /// (wrapping). Only the sender reads it back, from an [`Echo`].
    pub stamp: u32,
    /// How many ticks the sender has run.
    pub ran: u32,
    /// For each other peer the sender has heard from: that peer's latest
    /// stamp and how long the sender held it.
    pub echoes: Vec<Echo>,
    /// Per slot of the slot table: how many of that slot's frames the
    /// sender holds, counted from frame 0 without a gap.
    pub acks: Vec<u32>,
    /// Per slot of the slot table: how many of that slot's state-hash
    /// checkpoints the sender holds, counted from checkpoint 0 without a
    /// gap.
    pub hash_acks: Vec<u32>,
    /// The number of the first frame in `frames`.
    pub first: u32,
    /// The sender's frames `first`, `first + 1`, … in order.
    pub frames: Vec<Frame>,
    /// The number of the first checkpoint in `hashes`.
    pub first_hash: u32,
    /// The sender's state hashes at checkpoints `first_hash`, … in order.
    pub hashes: Vec<Hash>,
    /// The sender's desync report, once it has written one (N4): sent in
    /// every later message, so it arrives over a lossy link too.
    pub report: Option<Report>,
}

/// A peer's desync report as the others hear of it: the tick of the
/// mismatch it reports and the SHA-256 of its bundle's bytes
/// ([`crate::desync::Bundle::digest`]). The bundle itself never crosses the
/// network: it is far larger than a message may be.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// The mismatch's tick (the last tick the differing hashes cover).
    pub tick: u32,
    /// The digest of the bundle's bytes.
    pub digest: Hash,
}

/// A round-trip echo: the stamp of another peer's message, given back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Echo {
    /// The peer whose stamp this is.
    pub slot: u8,
    /// Its stamp.
    pub stamp: u32,
    /// Milliseconds between the echoing peer receiving the stamp and
    /// sending this echo.
    pub hold: u32,
}

/// One peer's input for one tick.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    /// The sender's delay proposal (see `delay`); the session's delay from
    /// the next tick on is the largest proposal in the tick's frames.
    pub delay: u8,
    /// The person's orders for this tick, in the order given.
    pub orders: Vec<Order>,
    /// A slot this frame readmits (N5): when the frame is of tick *n*,
    /// every peer awaits that slot's frames again from frame
    /// `max(n + max_delay + 1, kept)` on, and its surrender is called off
    /// if it was not due by tick *n*. Only the peer the relay asked
    /// ([`Body::Resume`]) sets it; the relay refuses any other.
    pub resume: Option<u8>,
}

/// Why bytes are not a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WireError {
    /// Shorter than the header.
    Short,
    /// Not our protocol.
    Magic,
    /// Our protocol in another version.
    Version {
        /// The sender's slot, from the header.
        from: u8,
        /// The version it speaks.
        version: u8,
    },
    /// The body cannot be read.
    Body(String),
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WireError::Short => write!(f, "message shorter than its header"),
            WireError::Magic => write!(f, "not a Glasnost message"),
            WireError::Version { from, version } => write!(
                f,
                "slot {from} speaks wire version {version}, we speak {WIRE_VERSION}"
            ),
            WireError::Body(e) => write!(f, "unreadable message body: {e}"),
        }
    }
}

/// The postcard tag of [`Body::Frames`], the body's first byte.
// nocite: our own netcode (the variant's index in `Body`)
const FRAMES_TAG: u8 = 1;

/// Whether `bytes` are a [`Body::Frames`] message of this version from
/// slot `from`, by the header and the body's first byte (the only message a
/// peer copies onto a direct link, N7). The body is not read.
pub fn is_frames_from(bytes: &[u8], from: u8) -> bool {
    bytes.len() > HEADER_LEN
        && bytes[..2] == MAGIC
        && bytes[2] == WIRE_VERSION
        && bytes[3] == from
        && bytes[HEADER_LEN] == FRAMES_TAG
}

/// The most orders a single lockstep frame may carry: above the
/// simulation's pending-list limit ([`glasnost_sim::orders::PENDING_LIMIT`]),
/// bounding hostile frame expansion before it reaches `Session` or desync
/// evidence. A session puts any more orders into its next frames, so no
/// frame of an honest peer is refused.
// nocite: our own netcode (twice the pending-list limit, a round bound)
pub const MAX_FRAME_ORDERS: usize = 256;

/// Borrowed counterpart of [`Frames`] for zero-clone wire encoding.
/// Field order and types match [`Frames`], so postcard writes the exact
/// same bytes as [`encode`] with [`Body::Frames`].
#[derive(Debug, Serialize)]
pub struct FramesRef<'a> {
    /// See [`Frames::stamp`].
    pub stamp: u32,
    /// See [`Frames::ran`].
    pub ran: u32,
    /// See [`Frames::echoes`].
    pub echoes: &'a [Echo],
    /// See [`Frames::acks`].
    pub acks: &'a [u32],
    /// See [`Frames::hash_acks`].
    pub hash_acks: &'a [u32],
    /// See [`Frames::first`].
    pub first: u32,
    /// See [`Frames::frames`].
    pub frames: &'a [&'a Frame],
    /// See [`Frames::first_hash`].
    pub first_hash: u32,
    /// See [`Frames::hashes`].
    pub hashes: &'a [Hash],
    /// See [`Frames::report`].
    pub report: Option<Report>,
}

/// Writes a [`Body::Frames`] message from borrowed slices, producing
/// byte-for-byte identical output to [`encode`]. `frame_bytes_hint` is the
/// sum of the encoded byte lengths of `frames.frames`, used only to size
/// the output buffer up front.
pub fn encode_frames(from: u8, frames: &FramesRef<'_>, frame_bytes_hint: usize) -> Vec<u8> {
    // Postcard uses seven value bits per byte for unsigned integers,
    // including slice lengths. Count metadata only. The session already
    // knows the encoded lengths of the much larger immutable frames.
    fn varint(value: usize) -> usize {
        (usize::BITS - (value | 1).leading_zeros()).div_ceil(7) as usize
    }
    let echoes = frames
        .echoes
        .iter()
        .map(|e| 1 + varint(e.stamp as usize) + varint(e.hold as usize))
        .sum::<usize>();
    let acks = frames
        .acks
        .iter()
        .chain(frames.hash_acks)
        .map(|&n| varint(n as usize))
        .sum::<usize>();
    let cap = HEADER_LEN + 1 // body tag
        + varint(frames.stamp as usize) + varint(frames.ran as usize)
        + varint(frames.echoes.len()) + echoes
        + varint(frames.acks.len()) + varint(frames.hash_acks.len()) + acks
        + varint(frames.first as usize) + varint(frames.frames.len()) + frame_bytes_hint
        + varint(frames.first_hash as usize) + varint(frames.hashes.len())
        + size_of_val(frames.hashes)
        + 1 + frames.report.map_or(0, |r| varint(r.tick as usize) + r.digest.len());
    let mut out = Vec::with_capacity(cap);
    out.extend_from_slice(&MAGIC);
    out.push(WIRE_VERSION);
    out.push(from);
    out.push(FRAMES_TAG);
    postcard::to_extend(frames, out).expect("a frames message serializes")
}

/// Readmission markers carried in a [`Body::Frames`] message, as
/// `(offset_from_first, target_slot)`. Inline for the common 0- and
/// 1-marker cases so relay inspection never allocates on the hot path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RelayResumes {
    /// No frame in the message carried a readmission marker.
    #[default]
    None,
    /// Exactly one frame carried a readmission marker.
    One(u32, u8),
    /// Two or more frames carried readmission markers.
    Many(Vec<(u32, u8)>),
}

impl RelayResumes {
    fn push(&mut self, offset: u32, slot: u8) {
        match self {
            RelayResumes::None => *self = RelayResumes::One(offset, slot),
            RelayResumes::One(a, b) => *self = RelayResumes::Many(vec![(*a, *b), (offset, slot)]),
            RelayResumes::Many(v) => v.push((offset, slot)),
        }
    }

    /// Iterates over `(offset_from_first, target_slot)` in frame order.
    pub fn iter(&self) -> RelayResumesIter<'_> {
        match self {
            RelayResumes::None => RelayResumesIter::None,
            RelayResumes::One(a, b) => RelayResumesIter::One(Some((*a, *b))),
            RelayResumes::Many(v) => RelayResumesIter::Many(v.iter()),
        }
    }
}

/// Iterator over [`RelayResumes`].
pub enum RelayResumesIter<'a> {
    /// Empty.
    None,
    /// Single inline marker.
    One(Option<(u32, u8)>),
    /// Multiple markers.
    Many(std::slice::Iter<'a, (u32, u8)>),
}

impl Iterator for RelayResumesIter<'_> {
    type Item = (u32, u8);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            RelayResumesIter::None => None,
            RelayResumesIter::One(item) => item.take(),
            RelayResumesIter::Many(it) => it.next().copied(),
        }
    }
}

/// What the relay hub needs from a wire message. A frames summary keeps
/// up to one readmission marker inline (see [`RelayResumes`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayMessage {
    /// The sender's slot, from the header.
    pub from: u8,
    /// The validated body summary.
    pub body: RelayBody,
}

/// The relay-visible summary of a [`Body`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelayBody {
    /// [`Body::Start`] (fully validated; contents unused by the relay).
    Start,
    /// [`Body::Frames`] (fully validated; hot-path summary only).
    Frames {
        /// How many ticks the sender has run.
        ran: u32,
        /// The number of the first frame in the message.
        first: u32,
        /// How many frames the message carries.
        frame_count: usize,
        /// Readmission markers in those frames.
        resumes: RelayResumes,
    },
    /// [`Body::Dropped`].
    Dropped,
    /// [`Body::Serve`].
    Serve,
    /// [`Body::Resume`].
    Resume,
    /// [`Body::Closing`].
    Closing,
    /// [`Body::Held`] (rare direct-link drop-round answer).
    Held {
        /// The slot that leaves.
        slot: u8,
        /// The number of the first frame in `frames`.
        first: u32,
        /// Its frames `first`, `first + 1`, … in order.
        frames: Vec<Frame>,
        /// The last part of this answer.
        last: bool,
    },
}

/// Deserializes and discards a postcard sequence of `T` without allocating.
struct SkipSeq<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for SkipSeq<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct SeqVisitor<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for SeqVisitor<T> {
            type Value = SkipSeq<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a sequence")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<T>()?.is_some() {}
                Ok(SkipSeq(PhantomData))
            }
        }
        d.deserialize_seq(SeqVisitor(PhantomData))
    }
}

/// Deserializes and validates a UTF-8 string without allocating.
struct SkipStr;

impl<'de> Deserialize<'de> for SkipStr {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct StrVisitor;
        impl Visitor<'_> for StrVisitor {
            type Value = SkipStr;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string")
            }

            fn visit_str<E: de::Error>(self, _v: &str) -> Result<Self::Value, E> {
                Ok(SkipStr)
            }
        }
        d.deserialize_str(StrVisitor)
    }
}

/// Validates a frame's `Vec<Order>` streamingly without allocating,
/// rejecting more than [`MAX_FRAME_ORDERS`] orders.
struct OrdersCheck;

impl<'de> Deserialize<'de> for OrdersCheck {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct OrdersVisitor;
        impl<'de> Visitor<'de> for OrdersVisitor {
            type Value = OrdersCheck;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("frame orders")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                if let Some(len) = seq.size_hint()
                    && len > MAX_FRAME_ORDERS
                {
                    return Err(de::Error::custom(format!(
                        "frame carries {len} orders, above limit {MAX_FRAME_ORDERS}"
                    )));
                }
                let mut count = 0usize;
                while seq.next_element::<Order>()?.is_some() {
                    count += 1;
                    if count > MAX_FRAME_ORDERS {
                        return Err(de::Error::custom(format!(
                            "frame carries more than {MAX_FRAME_ORDERS} orders"
                        )));
                    }
                }
                Ok(OrdersCheck)
            }
        }
        d.deserialize_seq(OrdersVisitor)
    }
}

#[derive(Deserialize)]
struct RawFrame {
    _delay: u8,
    _orders: OrdersCheck,
    resume: Option<u8>,
}

struct FramesSummary {
    len: usize,
    resumes: RelayResumes,
}

impl<'de> Deserialize<'de> for FramesSummary {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct SummaryVisitor;
        impl<'de> Visitor<'de> for SummaryVisitor {
            type Value = FramesSummary;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a frame sequence")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut len = 0usize;
                let mut resumes = RelayResumes::None;
                while let Some(fr) = seq.next_element::<RawFrame>()? {
                    if let Some(target) = fr.resume {
                        resumes.push(len as u32, target);
                    }
                    len += 1;
                }
                Ok(FramesSummary { len, resumes })
            }
        }
        d.deserialize_seq(SummaryVisitor)
    }
}

#[derive(Deserialize)]
struct RawStartInfo {
    _build: SkipStr,
    _rules_hash: SkipStr,
    _map_hash: SkipStr,
    _setup_hash: SkipStr,
    _seed: u32,
    _slots: SkipSeq<Slot>,
    _params: Params,
}

#[derive(Deserialize)]
struct RawFrames {
    _stamp: u32,
    ran: u32,
    _echoes: SkipSeq<Echo>,
    _acks: SkipSeq<u32>,
    _hash_acks: SkipSeq<u32>,
    first: u32,
    frames: FramesSummary,
    _first_hash: u32,
    _hashes: SkipSeq<Hash>,
    _report: Option<Report>,
}

/// Mirror of [`Body`] in exact variant and field order for streaming
/// validation. Only held frames and extra readmission markers need vectors.
#[allow(dead_code)]
#[derive(Deserialize)]
enum RawRelayBody {
    Start(RawStartInfo),
    Frames(RawFrames),
    Dropped {
        _slot: u8,
        _kept: u32,
    },
    Serve {
        _slot: u8,
        _on: bool,
    },
    Resume {
        _slot: u8,
    },
    Closing {
        _slot: u8,
        _forwarded: u32,
    },
    Held {
        slot: u8,
        first: u32,
        frames: Vec<Frame>,
        last: bool,
    },
}

/// Validates and inspects a wire message for the relay hub. Valid
/// [`Body::Frames`] messages with zero or one readmission marker need no
/// heap allocation. More markers use [`RelayResumes::Many`], and [`Body::Held`]
/// collects the frames needed for the drop round. Errors may allocate
/// diagnostic strings. Accepts the same wire format as [`decode`].
pub fn inspect_for_relay(bytes: &[u8]) -> Result<RelayMessage, WireError> {
    if bytes.len() < HEADER_LEN {
        return Err(WireError::Short);
    }
    if bytes[..2] != MAGIC {
        return Err(WireError::Magic);
    }
    let from = bytes[3];
    if bytes[2] != WIRE_VERSION {
        return Err(WireError::Version {
            from,
            version: bytes[2],
        });
    }
    let (raw, rest): (RawRelayBody, &[u8]) = postcard::take_from_bytes(&bytes[HEADER_LEN..])
        .map_err(|e| WireError::Body(e.to_string()))?;
    if !rest.is_empty() {
        return Err(WireError::Body(format!("{} trailing bytes", rest.len())));
    }
    let body = match raw {
        RawRelayBody::Start(_) => RelayBody::Start,
        RawRelayBody::Frames(f) => RelayBody::Frames {
            ran: f.ran,
            first: f.first,
            frame_count: f.frames.len,
            resumes: f.frames.resumes,
        },
        RawRelayBody::Dropped { .. } => RelayBody::Dropped,
        RawRelayBody::Serve { .. } => RelayBody::Serve,
        RawRelayBody::Resume { .. } => RelayBody::Resume,
        RawRelayBody::Closing { .. } => RelayBody::Closing,
        RawRelayBody::Held {
            slot,
            first,
            frames,
            last,
        } => {
            if let Some(bad) = frames.iter().find(|f| f.orders.len() > MAX_FRAME_ORDERS) {
                return Err(WireError::Body(format!(
                    "frame carries {} orders, above limit {MAX_FRAME_ORDERS}",
                    bad.orders.len()
                )));
            }
            RelayBody::Held {
                slot,
                first,
                frames,
                last,
            }
        }
    };
    Ok(RelayMessage { from, body })
}

/// Writes a message.
pub fn encode(env: &Envelope) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + 64); // nocite: our own netcode (a first guess at a message's size)
    out.extend_from_slice(&MAGIC);
    out.push(WIRE_VERSION);
    out.push(env.from);
    postcard::to_extend(&env.body, out).expect("a message body serializes")
}

/// Reads a message. Never panics on hostile bytes.
pub fn decode(bytes: &[u8]) -> Result<Envelope, WireError> {
    if bytes.len() < HEADER_LEN {
        return Err(WireError::Short);
    }
    if bytes[..2] != MAGIC {
        return Err(WireError::Magic);
    }
    let from = bytes[3];
    if bytes[2] != WIRE_VERSION {
        return Err(WireError::Version {
            from,
            version: bytes[2],
        });
    }
    let (body, rest): (Body, &[u8]) = postcard::take_from_bytes(&bytes[HEADER_LEN..])
        .map_err(|e| WireError::Body(e.to_string()))?;
    if !rest.is_empty() {
        return Err(WireError::Body(format!("{} trailing bytes", rest.len())));
    }
    let frames = match &body {
        Body::Frames(f) => f.frames.as_slice(),
        Body::Held { frames, .. } => frames.as_slice(),
        _ => &[],
    };
    if let Some(bad) = frames.iter().find(|f| f.orders.len() > MAX_FRAME_ORDERS) {
        return Err(WireError::Body(format!(
            "frame carries {} orders, above limit {MAX_FRAME_ORDERS}",
            bad.orders.len()
        )));
    }
    Ok(Envelope { from, body })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::start::{Params, Slot, SlotKind, StartInfo};
    use glasnost_map::CellXY;
    use glasnost_sim::econ::TypeRef;
    use glasnost_sim::mod_actions::ModTarget;
    use glasnost_sim::orders::{Order, RoutedOrder};
    use glasnost_sim::rules::{Behaviour, Kind};
    use glasnost_sim::world::{HouseId, ObjectId, Target};

    #[test]
    fn rejects_frame_exceeding_max_orders() {
        let too_many = Frame {
            orders: vec![Order::Surrender; MAX_FRAME_ORDERS + 1],
            ..Frame::default()
        };
        let bytes = encode(&Envelope {
            from: 0,
            body: Body::Frames(Frames {
                frames: vec![too_many],
                ..Frames::default()
            }),
        });
        assert!(matches!(decode(&bytes), Err(WireError::Body(_))));
        assert!(matches!(inspect_for_relay(&bytes), Err(WireError::Body(_))));

        let at_limit = Frame {
            orders: vec![Order::Surrender; MAX_FRAME_ORDERS],
            ..Frame::default()
        };
        let ok_bytes = encode(&Envelope {
            from: 0,
            body: Body::Frames(Frames {
                frames: vec![at_limit],
                ..Frames::default()
            }),
        });
        assert!(decode(&ok_bytes).is_ok());
        assert!(inspect_for_relay(&ok_bytes).is_ok());
    }

    fn summary_from_decoded(env: Envelope) -> RelayMessage {
        let body = match env.body {
            Body::Start(_) => RelayBody::Start,
            Body::Frames(f) => {
                let mut resumes = RelayResumes::None;
                for (i, fr) in f.frames.iter().enumerate() {
                    if let Some(target) = fr.resume {
                        resumes.push(i as u32, target);
                    }
                }
                RelayBody::Frames {
                    ran: f.ran,
                    first: f.first,
                    frame_count: f.frames.len(),
                    resumes,
                }
            }
            Body::Dropped { .. } => RelayBody::Dropped,
            Body::Serve { .. } => RelayBody::Serve,
            Body::Resume { .. } => RelayBody::Resume,
            Body::Closing { .. } => RelayBody::Closing,
            Body::Held {
                slot,
                first,
                frames,
                last,
            } => RelayBody::Held {
                slot,
                first,
                frames,
                last,
            },
        };
        RelayMessage {
            from: env.from,
            body,
        }
    }

    fn assert_inspect_matches_decode(bytes: &[u8]) {
        match (decode(bytes), inspect_for_relay(bytes)) {
            (Ok(env), Ok(inspected)) => assert_eq!(inspected, summary_from_decoded(env)),
            (Err(WireError::Short), Err(WireError::Short))
            | (Err(WireError::Magic), Err(WireError::Magic))
            | (Err(WireError::Body(_)), Err(WireError::Body(_))) => {}
            (
                Err(WireError::Version {
                    from: f1,
                    version: v1,
                }),
                Err(WireError::Version {
                    from: f2,
                    version: v2,
                }),
            ) => assert_eq!((f1, v1), (f2, v2)),
            (dec, ins) => panic!(
                "decode vs inspect_for_relay mismatch on {bytes:?}:\n  decode={dec:?}\n  inspect={ins:?}"
            ),
        }
    }

    #[test]
    fn mod_action_frames_fit_and_require_the_new_protocol() {
        let targets = [
            ModTarget::None,
            ModTarget::SelfActor,
            ModTarget::Unit(ObjectId(u32::MAX)),
            ModTarget::Cell(CellXY::new(i32::MIN, i32::MAX)),
            ModTarget::Choice { offer_id: u64::MAX },
        ];
        for target in targets {
            let order = Order::ModAction {
                action_id: u8::MAX,
                source: Some(ObjectId(u32::MAX)),
                target,
            };
            let frame = Frame {
                orders: vec![order; MAX_FRAME_ORDERS],
                ..Frame::default()
            };
            let envelope = Envelope {
                from: 1,
                body: Body::Frames(Frames {
                    frames: vec![frame],
                    ..Frames::default()
                }),
            };
            let mut bytes = encode(&envelope);
            assert!(bytes.len() < crate::session::FRAME_BYTES);
            assert_eq!(decode(&bytes).unwrap(), envelope);
            assert_inspect_matches_decode(&bytes);
            bytes[2] = WIRE_VERSION - 1;
            assert!(matches!(decode(&bytes), Err(WireError::Version { .. })));
            assert!(matches!(
                inspect_for_relay(&bytes),
                Err(WireError::Version { .. })
            ));
        }
    }

    fn sample_orders() -> Vec<Order> {
        vec![
            Order::Behaviour {
                actor: ObjectId(7),
                behaviour: Behaviour::AttackMove,
                attack_move: true,
                target: Some(Target::Object(ObjectId(9))),
                dest: Some(Target::Cell(CellXY::new(12, 34))),
            },
            Order::Stop { actor: ObjectId(1) },
            Order::Scatter { actor: ObjectId(2) },
            Order::Deploy { actor: ObjectId(3) },
            Order::GuardSpot {
                actor: ObjectId(4),
                spot: Target::Cell(CellXY::new(5, 6)),
            },
            Order::Cheer,
            Order::Build {
                what: TypeRef {
                    kind: Kind::Vehicle,
                    index: 2,
                },
            },
            Order::Place {
                what: TypeRef {
                    kind: Kind::Building,
                    index: 1,
                },
                cell: Some(CellXY::new(20, 21)),
            },
            Order::SellWall {
                cell: CellXY::new(8, 9),
            },
            Order::Surrender,
            Order::Alliance { house: HouseId(1) },
            Order::FireSuperweapon {
                sw: 0,
                cell: CellXY::new(30, 31),
            },
            Order::GameSpeed { speed: 4 },
            Order::RoutePoint {
                actor: ObjectId(5),
                behaviour: Behaviour::Move,
                attack_move: false,
                target: None,
                dest: Some(Target::Cell(CellXY::new(10, 11))),
                place: Some(Target::Cell(CellXY::new(10, 11))),
            },
            Order::RouteJoin {
                actor: ObjectId(5),
                point: 2,
                place: Target::Cell(CellXY::new(10, 11)),
            },
            Order::RouteCommit,
            Order::RouteDelete { point: 2 },
            Order::Routed(RoutedOrder {
                actor: ObjectId(5),
                behaviour: Behaviour::Move,
                attack_move: false,
                target: None,
                dest: None,
            }),
            Order::Overdrive(glasnost_sim::deathmatch::Boost::Vehicles),
            Order::BuyUpgrade(glasnost_sim::upgrades::Effect::TankSpeed),
            Order::ModAction {
                action_id: 2,
                source: None,
                target: ModTarget::Cell(CellXY::new(4, 5)),
            },
            Order::ModAction {
                action_id: 3,
                source: None,
                target: ModTarget::Choice { offer_id: 42 },
            },
        ]
    }

    #[test]
    fn encode_frames_matches_encode_byte_for_byte() {
        let frames_vec = vec![
            Frame {
                delay: 3,
                orders: sample_orders(),
                resume: None,
            },
            Frame {
                delay: 4,
                orders: Vec::new(),
                resume: Some(2),
            },
            Frame {
                delay: 5,
                orders: vec![Order::Surrender],
                resume: Some(3),
            },
        ];
        let full = Frames {
            stamp: 987_654,
            ran: 420,
            echoes: vec![
                Echo {
                    slot: 1,
                    stamp: 111,
                    hold: 12,
                },
                Echo {
                    slot: 2,
                    stamp: 222,
                    hold: 3,
                },
            ],
            acks: vec![10, 11, 12, 13],
            hash_acks: vec![4, 5, 6, 7],
            first: 400,
            frames: frames_vec.clone(),
            first_hash: 2,
            hashes: vec![[0xAA; 32], [0x55; 32]],
            report: Some(Report {
                tick: 389,
                digest: [0x11; 32],
            }),
        };
        let expected = encode(&Envelope {
            from: 3,
            body: Body::Frames(full.clone()),
        });
        let frame_refs: Vec<&Frame> = frames_vec.iter().collect();
        let hint: usize = frames_vec
            .iter()
            .map(|f| postcard::to_allocvec(f).unwrap().len())
            .sum();
        let borrowed = encode_frames(
            3,
            &FramesRef {
                stamp: full.stamp,
                ran: full.ran,
                echoes: &full.echoes,
                acks: &full.acks,
                hash_acks: &full.hash_acks,
                first: full.first,
                frames: &frame_refs,
                first_hash: full.first_hash,
                hashes: &full.hashes,
                report: full.report,
            },
            hint,
        );
        assert_eq!(borrowed, expected);
        assert_inspect_matches_decode(&borrowed);

        // Also check empty frames / no report.
        let empty = Frames {
            stamp: 1,
            ran: 0,
            ..Frames::default()
        };
        let expected_empty = encode(&Envelope {
            from: 0,
            body: Body::Frames(empty.clone()),
        });
        let borrowed_empty = encode_frames(
            0,
            &FramesRef {
                stamp: empty.stamp,
                ran: empty.ran,
                echoes: &[],
                acks: &[],
                hash_acks: &[],
                first: 0,
                frames: &[],
                first_hash: 0,
                hashes: &[],
                report: None,
            },
            0,
        );
        assert_eq!(borrowed_empty, expected_empty);
        assert_inspect_matches_decode(&borrowed_empty);
    }

    #[test]
    fn relay_keeps_the_first_marker_inline_and_preserves_every_offset() {
        for (markers, expected) in [
            ([None, None, None, None], RelayResumes::None),
            ([None, Some(5), None, None], RelayResumes::One(1, 5)),
            (
                [None, Some(5), None, Some(2)],
                RelayResumes::Many(vec![(1, 5), (3, 2)]),
            ),
        ] {
            let bytes = encode(&Envelope {
                from: 0,
                body: Body::Frames(Frames {
                    first: 300,
                    frames: markers
                        .into_iter()
                        .map(|resume| Frame {
                            resume,
                            orders: vec![Order::Stop {
                                actor: ObjectId(1234),
                            }],
                            ..Frame::default()
                        })
                        .collect(),
                    ..Frames::default()
                }),
            });
            let RelayBody::Frames { resumes, .. } = inspect_for_relay(&bytes).unwrap().body else {
                panic!("expected frames");
            };
            assert_eq!(resumes, expected);
        }
    }

    #[test]
    fn inspect_for_relay_matches_decode_across_all_variants_and_mutations() {
        let valid_envelopes = vec![
            Envelope {
                from: 0,
                body: Body::Start(StartInfo {
                    build: "glasnost-test".into(),
                    rules_hash: "rules".into(),
                    map_hash: "map-0".into(),
                    setup_hash: "setup".into(),
                    seed: 42,
                    slots: vec![
                        Slot {
                            house: 0,
                            kind: SlotKind::Human,
                        },
                        Slot {
                            house: 1,
                            kind: SlotKind::Computer,
                        },
                    ],
                    params: Params::default(),
                }),
            },
            Envelope {
                from: 1,
                body: Body::Frames(Frames {
                    stamp: 500,
                    ran: 99,
                    echoes: vec![Echo {
                        slot: 0,
                        stamp: 450,
                        hold: 5,
                    }],
                    acks: vec![100, 102],
                    hash_acks: vec![3, 3],
                    first: 95,
                    frames: vec![
                        Frame::default(),
                        Frame {
                            delay: 4,
                            orders: sample_orders(),
                            resume: Some(2),
                        },
                        Frame {
                            delay: 4,
                            orders: vec![Order::Cheer],
                            resume: Some(3),
                        },
                        Frame {
                            delay: 4,
                            orders: Vec::new(),
                            resume: Some(4),
                        },
                    ],
                    first_hash: 1,
                    hashes: vec![[7; 32]],
                    report: Some(Report {
                        tick: 29,
                        digest: [9; 32],
                    }),
                }),
            },
            Envelope {
                from: RELAY,
                body: Body::Dropped { slot: 2, kept: 50 },
            },
            Envelope {
                from: RELAY,
                body: Body::Serve { slot: 2, on: true },
            },
            Envelope {
                from: RELAY,
                body: Body::Resume { slot: 2 },
            },
            Envelope {
                from: RELAY,
                body: Body::Closing {
                    slot: 2,
                    forwarded: 12,
                },
            },
            Envelope {
                from: 1,
                body: Body::Held {
                    slot: 2,
                    first: 12,
                    frames: vec![Frame {
                        delay: 2,
                        orders: sample_orders(),
                        resume: None,
                    }],
                    last: true,
                },
            },
        ];

        for env in &valid_envelopes {
            let encoded = encode(env);
            assert_inspect_matches_decode(&encoded);
            // Every truncation prefix.
            for cut in 0..encoded.len() {
                assert_inspect_matches_decode(&encoded[..cut]);
            }
            // Trailing byte.
            let mut trailing = encoded.clone();
            trailing.push(0);
            assert_inspect_matches_decode(&trailing);
            // Single-byte mutations across the entire message.
            for i in 0..encoded.len() {
                for xor in [0x01u8, 0x7f, 0x80, 0xff] {
                    let mut mutated = encoded.clone();
                    mutated[i] ^= xor;
                    assert_inspect_matches_decode(&mutated);
                }
            }
        }

        // Oversized Held message rejected identically to decode.
        let oversized_held = encode(&Envelope {
            from: 0,
            body: Body::Held {
                slot: 1,
                first: 0,
                frames: vec![Frame {
                    delay: 1,
                    orders: vec![Order::Surrender; MAX_FRAME_ORDERS + 1],
                    resume: None,
                }],
                last: true,
            },
        });
        assert!(matches!(decode(&oversized_held), Err(WireError::Body(_))));
        assert_inspect_matches_decode(&oversized_held);

        // Non-canonical multi-byte varint tag for Held (6 encoded as [0x86, 0x00]).
        let mut non_canon = encode(&Envelope {
            from: 1,
            body: Body::Held {
                slot: 2,
                first: 0,
                frames: vec![Frame::default()],
                last: true,
            },
        });
        non_canon.splice(HEADER_LEN..=HEADER_LEN, [0x86u8, 0x00]);
        assert_inspect_matches_decode(&non_canon);

        // Differential fuzz over pseudo-random hostile payloads with valid GN header.
        let mut x: u64 = 0x517c_c1b7_2722_0a95;
        let mut next_byte = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        };
        for case in 0..10_000usize {
            let mut buf = Vec::with_capacity(64);
            if case % 20 == 0 {
                let len = case % 8;
                for _ in 0..len {
                    buf.push(next_byte());
                }
            } else {
                buf.extend_from_slice(&MAGIC);
                buf.push(if case % 50 == 0 {
                    next_byte()
                } else {
                    WIRE_VERSION
                });
                buf.push(next_byte() % 8);
                // Bias tag byte toward valid Body variants 0..=6 to exercise deep paths.
                if case % 3 != 0 {
                    buf.push((case % 7) as u8);
                }
                let body_len = case % 80;
                for _ in 0..body_len {
                    buf.push(next_byte());
                }
            }
            assert_inspect_matches_decode(&buf);
        }
    }
}
