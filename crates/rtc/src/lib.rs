//! The native client's direct link to one other peer (M9 N7): a WebRTC
//! data channel through webrtc-rs, signalled through the relay's
//! WebSocket.
//!
//! One [`Pair`] is one attempt at a link between two peers of a game. The
//! client (`glasnost-app`, `game::direct`) carries its offer, answer and ICE
//! candidates ([`Signal`]) through the relay as lobby messages and moves
//! packets; this crate never opens a connection to a signalling server of
//! its own.
//!
//! The channel is unordered and unreliable (negotiated id 0, no
//! retransmits): a lost packet is not sent again, because every frame
//! also goes through the relay and the first copy wins
//! (`glasnost_net::session`, N7).
//!
//! ICE: only the servers of [`Ice`], none by default (host candidates: a
//! link forms on a LAN or loopback, or not at all), so nothing here
//! contacts a server the person did not name. webrtc-rs answers multicast
//! DNS queries for `.local` candidates on the local network only.
//! Candidates are the JSON of an `RTCIceCandidateInit`, as browsers give
//! them. Our candidates wait until the peer's description is set here, and
//! the peer's wait until it is set too.
//!
//! Each attempt is one task on a small tokio runtime the crate starts once
//! per process, under `catch_unwind`: a peer's hostile SDP that makes
//! webrtc-rs panic ends that attempt only. However the attempt ends, by
//! [`Pair::close`], by dropping the pair, by an error or by a panic, the
//! task closes its `RTCPeerConnection`, which closes the attempt's UDP
//! sockets and stops its ICE and DTLS tasks (#498: dropping the
//! connection alone left them running). Our own netcode; no spec applies.

#![cfg(not(target_arch = "wasm32"))]

use std::collections::VecDeque;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, OnceLock};

use bytes::Bytes;
use futures::FutureExt;
use glasnost_net::lobby::Signal;
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use webrtc::api::APIBuilder;
use webrtc::data_channel::RTCDataChannel;
use webrtc::data_channel::data_channel_init::RTCDataChannelInit;
use webrtc::ice_transport::ice_candidate::RTCIceCandidateInit;
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;

/// The largest packet a link sends or takes: a lockstep frames message is
/// far smaller; anything larger is dropped.
// nocite: our own netcode (16 KiB, the size every WebRTC stack passes unfragmented)
pub const MAX_PACKET: usize = 16 * 1024;

/// Packets that may wait in [`Pair`]'s inbox between calls to [`Pair::recv`];
/// any more are dropped so a flooding peer cannot grow memory without bound
/// (matching the browser link's cap).
// nocite: our own netcode
pub const MAX_INBOX: usize = 1024;

/// The peer's candidates that may wait for its description; any more are
/// dropped (the client passes at most 40 signals an attempt anyway).
// design: net (#498)
const MAX_EARLY: usize = 64;

/// The runtime's worker threads: the links of one game are a few data
/// channels at a few dozen packets a second.
// design: net (#498)
const WORKERS: usize = 2;

/// The ICE servers of a link: STUN or TURN URLs (`stun:host:port`,
/// `turn:host:port`), with the TURN server's user and password. None by
/// default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ice {
    /// The servers' URLs.
    pub urls: Vec<String>,
    /// The TURN user, if any.
    pub username: Option<String>,
    /// The TURN password, if any.
    pub credential: Option<String>,
}

/// Where an attempt is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// The offer, the answer and ICE are under way.
    Connecting,
    /// The data channel is open.
    Open,
    /// The attempt ended, and why.
    Closed(String),
}

/// A reference-counted packet payload that can be cloned cheaply and sent to
/// multiple peers without copying the bytes or allocating per recipient.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet(Bytes);

impl Packet {
    /// Copies `bytes` once into a shared packet buffer.
    pub fn from_slice(bytes: &[u8]) -> Self {
        Self(Bytes::copy_from_slice(bytes))
    }

    /// Takes the payload, reusing its allocation when uniquely owned.
    pub fn into_vec(self) -> Vec<u8> {
        self.0.into()
    }

    /// The packet's bytes.
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    /// The packet's length in bytes.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the packet has no bytes.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<Vec<u8>> for Packet {
    fn from(bytes: Vec<u8>) -> Self {
        Self(bytes.into())
    }
}

impl AsRef<[u8]> for Packet {
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

/// What the pair asks of its task.
enum Cmd {
    Signal(Signal),
    Send(Bytes),
}

/// What the task and webrtc-rs's callbacks leave for the pair.
#[derive(Default)]
struct Shared {
    /// Signals for the peer, oldest first.
    out: VecDeque<Signal>,
    /// Our candidates, until the peer's description is set.
    held: Vec<Signal>,
    /// The peer's description is set: our candidates go out at once.
    sending: bool,
    /// The data channel opened.
    open: bool,
    /// Packets that arrived.
    inbox: VecDeque<Vec<u8>>,
    /// Why the attempt ended, once it has.
    ended: Option<String>,
}

impl Shared {
    fn end(&mut self, why: String) {
        if self.ended.is_none() {
            self.ended = Some(why);
        }
    }
}

fn lock(s: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    // A panic while the lock was held leaves plain queues behind: still
    // usable.
    s.lock().unwrap_or_else(|p| p.into_inner())
}

/// The runtime every attempt of the process runs on, started at the first
/// attempt.
fn runtime() -> Result<&'static Runtime, String> {
    static RT: OnceLock<Result<Runtime, String>> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(WORKERS)
            .thread_name("glasnost-rtc")
            .enable_all()
            .build()
            .map_err(|e| e.to_string())
    })
    .as_ref()
    .map_err(Clone::clone)
}

/// One attempt at a direct link to one peer.
pub struct Pair {
    /// The task's queue; dropping it ends the task, which closes the
    /// connection.
    to_task: Option<UnboundedSender<Cmd>>,
    shared: Arc<Mutex<Shared>>,
    state: State,
    inbox: VecDeque<Vec<u8>>,
}

impl Pair {
    /// Starts an attempt: the offering end (the lower slot) makes the offer
    /// at once, the other waits for it.
    pub fn open(ice: &Ice, offerer: bool) -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (to_task, from_pair) = unbounded_channel();
        let state = match runtime() {
            Ok(rt) => {
                rt.spawn(attempt(
                    ice.clone(),
                    offerer,
                    from_pair,
                    Arc::clone(&shared),
                ));
                State::Connecting
            }
            Err(e) => State::Closed(format!("no runtime for the link: {e}")),
        };
        Self {
            to_task: Some(to_task),
            shared,
            state,
            inbox: VecDeque::new(),
        }
    }

    /// Takes a signal the peer sent through the relay.
    pub fn signal(&mut self, s: Signal) {
        // The pair takes a decline itself (app::game::direct); a link
        // never sees one.
        if matches!(s, Signal::Decline) {
            return;
        }
        if let Some(t) = &self.to_task {
            let _ = t.send(Cmd::Signal(s));
        }
    }

    /// The next signal for the peer, to send through the relay.
    pub fn take_signal(&mut self) -> Option<Signal> {
        lock(&self.shared).out.pop_front()
    }

    /// Looks at the task and the channel: the state changes, and what
    /// arrived is kept for [`Pair::recv`].
    pub fn poll(&mut self) {
        if matches!(self.state, State::Closed(_)) {
            return;
        }
        let ended = {
            let mut s = lock(&self.shared);
            while let Some(p) = s.inbox.pop_front() {
                if self.inbox.len() < MAX_INBOX {
                    self.inbox.push_back(p);
                }
            }
            if s.open && self.state == State::Connecting {
                self.state = State::Open;
            }
            s.ended.clone()
        };
        if let Some(why) = ended {
            self.end(why);
        }
    }

    /// Where the attempt is (as of the last [`Pair::poll`]).
    pub fn state(&self) -> State {
        self.state.clone()
    }

    /// Sends one packet, if the channel is open; it may be lost.
    pub fn send(&mut self, bytes: Vec<u8>) {
        if self.state != State::Open || bytes.len() > MAX_PACKET {
            return;
        }
        self.send_bytes(Bytes::from(bytes));
    }

    /// Sends one packet from a borrowed slice, allocating only if the channel
    /// is open and within [`MAX_PACKET`].
    pub fn send_slice(&mut self, bytes: &[u8]) {
        if self.state != State::Open || bytes.len() > MAX_PACKET {
            return;
        }
        self.send_bytes(Bytes::copy_from_slice(bytes));
    }

    /// Sends a shared [`Packet`] without copying the payload or allocating per
    /// recipient, if the channel is open and within [`MAX_PACKET`].
    pub fn send_packet(&mut self, packet: Packet) {
        if self.state != State::Open || packet.len() > MAX_PACKET {
            return;
        }
        self.send_bytes(packet.0);
    }

    fn send_bytes(&mut self, bytes: Bytes) {
        let sent = self
            .to_task
            .as_ref()
            .is_some_and(|t| t.send(Cmd::Send(bytes)).is_ok());
        if !sent {
            self.end("the link's task ended".into());
        }
    }

    /// The next packet that arrived, oldest first.
    pub fn recv(&mut self) -> Option<Vec<u8>> {
        self.inbox.pop_front()
    }

    /// Ends the attempt: the task closes the connection and its sockets.
    pub fn close(&mut self) {
        self.end("closed".into());
    }

    fn end(&mut self, why: String) {
        // The task sees its queue close, closes the connection and ends.
        self.to_task = None;
        if !matches!(self.state, State::Closed(_)) {
            self.state = State::Closed(why);
        }
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        self.close();
    }
}

/// One attempt's task: builds the connection, runs the handshake and the
/// channel until the pair goes, then always closes the connection.
async fn attempt(
    ice: Ice,
    offerer: bool,
    mut from_pair: UnboundedReceiver<Cmd>,
    shared: Arc<Mutex<Shared>>,
) {
    let mut pc: Option<Arc<RTCPeerConnection>> = None;
    let run = AssertUnwindSafe(drive(&ice, offerer, &mut from_pair, &shared, &mut pc))
        .catch_unwind()
        .await;
    let why = match run {
        Ok(Ok(())) => "closed".to_owned(),
        Ok(Err(e)) => format!("the link failed: {e}"),
        Err(_) => "the link failed on what the peer sent".to_owned(),
    };
    lock(&shared).end(why);
    if let Some(pc) = pc {
        // Closing may itself meet the state a panic left; the attempt is
        // over either way.
        let _ = AssertUnwindSafe(pc.close()).catch_unwind().await;
    }
}

/// The connection's settings: our ICE servers only.
fn configuration(ice: &Ice) -> RTCConfiguration {
    let ice_servers = if ice.urls.is_empty() {
        Vec::new()
    } else {
        vec![RTCIceServer {
            urls: ice.urls.clone(),
            username: ice.username.clone().unwrap_or_default(),
            credential: ice.credential.clone().unwrap_or_default(),
        }]
    };
    RTCConfiguration {
        ice_servers,
        ..Default::default()
    }
}

async fn drive(
    ice: &Ice,
    offerer: bool,
    from_pair: &mut UnboundedReceiver<Cmd>,
    shared: &Arc<Mutex<Shared>>,
    slot: &mut Option<Arc<RTCPeerConnection>>,
) -> Result<(), webrtc::Error> {
    let api = APIBuilder::new().build();
    let pc = Arc::new(api.new_peer_connection(configuration(ice)).await?);
    *slot = Some(Arc::clone(&pc));
    let s = Arc::clone(shared);
    pc.on_ice_candidate(Box::new(move |c| {
        if let Some(json) = c
            .and_then(|c| c.to_json().ok())
            .and_then(|c| serde_json::to_string(&c).ok())
        {
            let mut s = lock(&s);
            if s.sending {
                s.out.push_back(Signal::Candidate(json));
            } else {
                s.held.push(Signal::Candidate(json));
            }
        }
        Box::pin(async {})
    }));
    let s = Arc::clone(shared);
    pc.on_peer_connection_state_change(Box::new(move |st| {
        if st == RTCPeerConnectionState::Failed {
            lock(&s).end("the connection failed".into());
        }
        Box::pin(async {})
    }));
    let dc = channel(&pc, shared).await?;
    if offerer {
        let offer = pc.create_offer(None).await?;
        let sdp = offer.sdp.clone();
        pc.set_local_description(offer).await?;
        lock(shared).out.push_back(Signal::Offer(sdp));
    }
    let mut described = false;
    let mut early: Vec<RTCIceCandidateInit> = Vec::new();
    while let Some(cmd) = from_pair.recv().await {
        match cmd {
            Cmd::Send(b) => {
                // An unreliable channel: a packet it cannot take is lost.
                let _ = dc.send(&b).await;
            }
            Cmd::Signal(Signal::Offer(sdp)) if !offerer && !described => {
                pc.set_remote_description(RTCSessionDescription::offer(sdp)?)
                    .await?;
                let answer = pc.create_answer(None).await?;
                // The answer goes before any of our candidates.
                lock(shared)
                    .out
                    .push_back(Signal::Answer(answer.sdp.clone()));
                pc.set_local_description(answer).await?;
                described = true;
                described_now(&pc, shared, &mut early).await;
            }
            Cmd::Signal(Signal::Answer(sdp)) if offerer && !described => {
                pc.set_remote_description(RTCSessionDescription::answer(sdp)?)
                    .await?;
                described = true;
                described_now(&pc, shared, &mut early).await;
            }
            Cmd::Signal(Signal::Candidate(json)) => {
                // A candidate that does not parse, or that ICE refuses, is
                // skipped: others may still link.
                if let Ok(c) = serde_json::from_str::<RTCIceCandidateInit>(&json) {
                    if described {
                        let _ = pc.add_ice_candidate(c).await;
                    } else if early.len() < MAX_EARLY {
                        early.push(c);
                    }
                }
            }
            // A second offer or answer, one for the other side, or a
            // decline: nothing to do.
            Cmd::Signal(_) => {}
        }
    }
    Ok(())
}

/// The peer's description is set: our held candidates go out, and the
/// peer's early ones go in.
async fn described_now(
    pc: &RTCPeerConnection,
    shared: &Mutex<Shared>,
    early: &mut Vec<RTCIceCandidateInit>,
) {
    {
        let mut s = lock(shared);
        s.sending = true;
        let held = std::mem::take(&mut s.held);
        s.out.extend(held);
    }
    for c in early.drain(..) {
        let _ = pc.add_ice_candidate(c).await;
    }
}

/// The negotiated data channel, id 0, unordered with no retransmits (the
/// browser link's settings).
async fn channel(
    pc: &RTCPeerConnection,
    shared: &Arc<Mutex<Shared>>,
) -> Result<Arc<RTCDataChannel>, webrtc::Error> {
    let init = RTCDataChannelInit {
        ordered: Some(false),
        max_retransmits: Some(0),
        negotiated: Some(0),
        ..Default::default()
    };
    let dc = pc.create_data_channel("glasnost", Some(init)).await?;
    let s = Arc::clone(shared);
    dc.on_open(Box::new(move || {
        lock(&s).open = true;
        Box::pin(async {})
    }));
    let s = Arc::clone(shared);
    dc.on_close(Box::new(move || {
        lock(&s).end("the peer's link closed".into());
        Box::pin(async {})
    }));
    let s = Arc::clone(shared);
    dc.on_message(Box::new(move |m| {
        if m.data.len() <= MAX_PACKET {
            let mut s = lock(&s);
            if s.inbox.len() < MAX_INBOX {
                s.inbox.push_back(m.data.to_vec());
            }
        }
        Box::pin(async {})
    }));
    Ok(dc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_task_queues_share_one_packet_owner_and_obey_the_limit() {
        let packet = Packet::from_slice(&vec![42; MAX_PACKET]);
        let oversized = Packet::from(vec![0; MAX_PACKET + 1]);
        let mut queued = Vec::new();
        for _ in 0..7 {
            let (to_task, mut commands) = unbounded_channel();
            let mut pair = Pair {
                to_task: Some(to_task),
                shared: Arc::default(),
                state: State::Connecting,
                inbox: VecDeque::new(),
            };
            pair.send_packet(packet.clone());
            assert!(commands.try_recv().is_err());
            pair.state = State::Open;
            pair.send_packet(oversized.clone());
            pair.send_packet(packet.clone());
            let Cmd::Send(bytes) = commands.try_recv().unwrap() else {
                panic!("expected a packet");
            };
            assert!(commands.try_recv().is_err());
            assert_eq!(bytes.as_ptr(), packet.as_slice().as_ptr());
            assert_eq!(bytes.len(), MAX_PACKET);
            queued.push(bytes);
        }
        // Every queue holds a clone of the same Bytes. After all other
        // handles go away the last one can reclaim the buffer in place.
        drop(packet);
        let last = queued.pop().unwrap();
        assert!(!last.is_unique());
        drop(queued);
        assert!(last.is_unique());
    }

    #[test]
    fn packet_clone_shares_payload_storage() {
        let p = Packet::from_slice(b"glasnost-frame-payload");
        assert_eq!(p.as_slice(), b"glasnost-frame-payload");
        assert_eq!(p.as_ref(), b"glasnost-frame-payload");
        assert_eq!(p.len(), 22);
        assert!(!p.is_empty());

        let q = p.clone();
        let r = p.clone();
        assert_eq!(q, p);
        assert_eq!(r, p);
        assert_eq!(q.as_slice().as_ptr(), p.as_slice().as_ptr());
        assert_eq!(r.as_slice().as_ptr(), p.as_slice().as_ptr());

        let empty = Packet::from_slice(&[]);
        assert!(empty.is_empty());
        assert_eq!(empty.len(), 0);
        assert_eq!(empty.as_slice(), b"");
    }
}
