//! Reliable browser rooms. A host runs the same I/O-free hub as the native
//! relay. Its own seat is a loopback connection, each guest has one ordered
//! channel to the host. The JS side only handles invitations and WebRTC.
//! All time and entropy here belong to the transport, never to the simulation.

use std::collections::BTreeMap;

use glasnost_app::game::direct::Ice;
use glasnost_app::game::link::{BrowserRole, Link, LinkState};
use glasnost_net::hub::{ConnId, Entropy, Hub, Limits, Out};
use glasnost_net::lobby::{ToRelay, wire};
use wasm_bindgen::prelude::*;

use crate::queue::{self, Bounded};

// The module lives next to the wasm-bindgen script in both web builds.
#[wasm_bindgen(raw_module = "./browser-room.js")]
extern "C" {
    type BrowserRoom;

    #[wasm_bindgen(constructor, catch)]
    fn new(host: bool, config: &web_sys::RtcConfiguration) -> Result<BrowserRoom, JsValue>;
    #[wasm_bindgen(method)]
    fn poll(this: &BrowserRoom) -> Option<RoomEvent>;
    #[wasm_bindgen(method)]
    fn send(this: &BrowserRoom, peer: u32, bytes: &[u8]) -> bool;
    #[wasm_bindgen(method)]
    fn disconnect(this: &BrowserRoom, peer: u32);
    #[wasm_bindgen(method)]
    fn lobby(this: &BrowserRoom, open: u8);
    #[wasm_bindgen(method)]
    fn playing(this: &BrowserRoom);
    #[wasm_bindgen(method)]
    fn invite(this: &BrowserRoom);
    #[wasm_bindgen(method)]
    fn shutdown(this: &BrowserRoom);

    type RoomEvent;
    #[wasm_bindgen(method, getter)]
    fn kind(this: &RoomEvent) -> String;
    #[wasm_bindgen(method, getter)]
    fn peer(this: &RoomEvent) -> u32;
    #[wasm_bindgen(method, getter)]
    fn bytes(this: &RoomEvent) -> js_sys::Uint8Array;
    #[wasm_bindgen(method, getter)]
    fn reason(this: &RoomEvent) -> String;
}

struct BrowserEntropy;

impl Entropy for BrowserEntropy {
    fn fill(&mut self, buf: &mut [u8]) {
        web_sys::window()
            .expect("game window")
            .crypto()
            .expect("Web Crypto")
            .get_random_values_with_u8_array(buf)
            .expect("room entropy");
    }
}

struct Host {
    hub: Hub,
    local: ConnId,
    peers: BTreeMap<u32, ConnId>,
    batch: Vec<Out>,
    code: Option<String>,
    seats: Option<u8>,
    playing: bool,
    next_tick: u64,
}

impl Host {
    fn new(now: u64) -> Self {
        let limits = Limits {
            max_rooms: 1,
            max_connections: 8, // nocite: our own netcode (one per seat)
            // Closing a tab loses the connection. There is no rejoin service.
            grace_ms: 0,
            ..Limits::default()
        };
        let mut hub = Hub::new(limits, Box::new(BrowserEntropy));
        let local = hub.connect(now).expect("empty hub");
        Self {
            hub,
            local,
            peers: BTreeMap::new(),
            batch: Vec::new(),
            code: None,
            seats: None,
            playing: false,
            next_tick: now,
        }
    }

    fn event(&mut self, room: &BrowserRoom, now: u64, event: RoomEvent) {
        let peer = event.peer();
        match event.kind().as_str() {
            "open" => {
                let Some(code) = self.code.clone().filter(|_| !self.playing) else {
                    return room.disconnect(peer);
                };
                let Some(conn) = self.hub.connect(now) else {
                    return room.disconnect(peer);
                };
                self.peers.insert(peer, conn);
                // Send the usual room preview. The guest still checks the
                // build, rules and map before sending its own Join.
                self.hub
                    .receive(now, conn, &wire::encode(&ToRelay::Peek { code }));
            }
            "message" => {
                if let Some(&conn) = self.peers.get(&peer) {
                    let bytes = event.bytes();
                    if bytes.length() == 0 {
                        self.hub.heard(now, conn);
                    } else {
                        self.hub.receive_bytes(now, conn, bytes.to_vec().into());
                    }
                }
            }
            "closed" => {
                if let Some(conn) = self.peers.remove(&peer) {
                    self.hub.closed(now, conn);
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, now: u64) {
        if now >= self.next_tick {
            self.next_tick = now + 100; // nocite: our own netcode (well below keepalive_ms)
            self.hub.heard(now, self.local);
            self.hub.tick(now);
        }
    }

    fn flush(&mut self, room: &BrowserRoom, now: u64, inbox: &mut Bounded) -> Result<(), String> {
        // A kick can itself produce output, including a new lobby view.
        while self.hub.drain_out(&mut self.batch) {
            for out in self.batch.drain(..) {
                let to = match &out {
                    Out::Send { to, .. } | Out::Keepalive { to } | Out::Close { to, .. } => *to,
                };
                if to == self.local {
                    match out {
                        Out::Send { bytes, .. } if !inbox.push(bytes.to_vec()) => {
                            return Err(queue::INBOX_FULL.into());
                        }
                        Out::Close { reason, .. } => return Err(reason),
                        _ => {}
                    }
                    continue;
                }
                let Some((&peer, _)) = self.peers.iter().find(|&(_, &conn)| conn == to) else {
                    continue;
                };
                let sent = match out {
                    Out::Send { bytes, .. } => room.send(peer, &bytes),
                    // Empty messages are reserved for transport ping/pong.
                    Out::Keepalive { .. } => room.send(peer, &[]),
                    Out::Close { .. } => {
                        self.peers.remove(&peer);
                        room.disconnect(peer);
                        continue;
                    }
                };
                if !sent {
                    self.hub.kick(now, to, "browser channel blocked");
                }
            }
            if !self.playing {
                if self.code.is_none() {
                    self.code = self.hub.codes().pop();
                }
                if let Some(code) = self.code.as_ref()
                    && let Some(lobby) = self.hub.room(code)
                {
                    let info = lobby.info();
                    if info.playing {
                        self.playing = true;
                        room.playing();
                    } else if self.seats != Some(info.open) {
                        self.seats = Some(info.open);
                        room.lobby(info.open);
                    }
                }
            }
        }
        Ok(())
    }
}

struct BrowserLink {
    room: BrowserRoom,
    clock: web_sys::Performance,
    state: LinkState,
    inbox: Bounded,
    waiting: Bounded,
    host: Option<Host>,
    guest_channel: Option<u32>,
    last_heard: u64,
}

pub(crate) fn connect(role: BrowserRole, ice: &Ice) -> Result<Box<dyn Link>, String> {
    let clock = web_sys::window()
        .and_then(|w| w.performance())
        .ok_or("Browser clock unavailable.")?;
    let now = clock.now() as u64;
    let host = role == BrowserRole::Host;
    let room = BrowserRoom::new(host, &crate::rtc::configuration(ice))
        .map_err(|_| "Could not open WebRTC. Check browser support and ICE settings.")?;
    Ok(Box::new(BrowserLink {
        room,
        clock,
        state: if host {
            LinkState::Open
        } else {
            LinkState::Connecting
        },
        inbox: Bounded::new(queue::INBOX_MESSAGES, queue::INBOX_BYTES),
        waiting: Bounded::new(queue::WAITING_MESSAGES, queue::WAITING_BYTES),
        host: host.then(|| Host::new(now)),
        guest_channel: None,
        last_heard: now,
    }))
}

impl BrowserLink {
    fn stop(&mut self, why: String) {
        self.state = LinkState::Closed(why);
        self.room.shutdown();
    }

    fn guest_event(&mut self, now: u64, event: RoomEvent) {
        self.last_heard = now;
        match event.kind().as_str() {
            "open" => {
                self.guest_channel = Some(event.peer());
                self.state = LinkState::Open;
                for bytes in self.waiting.take_all() {
                    self.send(bytes);
                }
            }
            "message" => {
                let bytes = event.bytes();
                if bytes.length() == 0 {
                    self.send(Vec::new());
                } else if !self.inbox.push(bytes.to_vec()) {
                    self.stop(queue::INBOX_FULL.into());
                }
            }
            "cancel" => self.state = LinkState::Cancelled,
            "closed" => self.stop(event.reason()),
            _ => {}
        }
    }
}

impl Link for BrowserLink {
    fn send(&mut self, bytes: Vec<u8>) {
        if matches!(self.state, LinkState::Closed(_) | LinkState::Cancelled) {
            return;
        }
        if let Some(host) = &mut self.host {
            let now = self.clock.now() as u64;
            host.hub.receive_bytes(now, host.local, bytes.into());
            if let Err(why) = host.flush(&self.room, now, &mut self.inbox) {
                self.stop(why);
            }
        } else if let Some(peer) = self.guest_channel {
            if !self.room.send(peer, &bytes) {
                self.stop("Could not send to the browser host.".into());
            }
        } else if !self.waiting.push(bytes) {
            self.stop(queue::WAITING_FULL.into());
        }
    }

    fn recv(&mut self) -> Option<Vec<u8>> {
        if !self.inbox.is_empty()
            || matches!(self.state, LinkState::Closed(_) | LinkState::Cancelled)
        {
            return self.inbox.pop();
        }
        let now = self.clock.now() as u64;
        if let Some(host) = &mut self.host {
            while let Some(event) = self.room.poll() {
                host.event(&self.room, now, event);
                if let Err(why) = host.flush(&self.room, now, &mut self.inbox) {
                    self.stop(why);
                    return self.inbox.pop();
                }
            }
            host.tick(now);
            if let Err(why) = host.flush(&self.room, now, &mut self.inbox) {
                self.stop(why);
            }
        } else {
            while let Some(event) = self.room.poll() {
                self.guest_event(now, event);
            }
            if self.state == LinkState::Open && now - self.last_heard >= Limits::default().silent_ms
            {
                self.stop("The browser host stopped responding.".into());
            }
        }
        self.inbox.pop()
    }

    fn state(&self) -> LinkState {
        self.state.clone()
    }

    fn close(&mut self) {
        self.stop("Left the browser room.".into());
    }

    fn invite(&mut self) {
        self.room.invite();
    }
}

impl Drop for BrowserLink {
    fn drop(&mut self) {
        self.room.shutdown();
    }
}
