// The wasm game polls events on its frame loop. No JS callback enters wasm,
// and the JS side never decodes game messages or takes ownership of a seat.
import { Invite } from "./browser-invite.js";
import { Peer, invitation, nonce, pack, unpack } from "./browser-peer.js";
import { Signal, endpoint, roomCode } from "./browser-signal.js";

export class BrowserRoom {
  constructor(host, config) {
    this.host = host;
    this.config = config;
    this.peers = new Map();
    this.nextPeer = 1;
    this.events = [];
    this.read = 0;
    this.queued = 0;
    this.seats = null;
    this.ui = new Invite(this, config.iceServers, endpoint(location, document.body.dataset.glasnostSignal));
  }

  lobby(open) {
    const first = this.seats === null;
    this.seats = open;
    if (!open || !this.pending) this.reset();
    if (first) this.invite();
  }

  invite() {
    this.ui?.show();
  }

  playing() {
    this.reset();
    this.ui?.remove();
    this.ui = null;
  }

  reset() {
    this.signal?.close();
    this.signal = null;
    this.pending?.close();
    this.pending = null;
    this.ui?.ready();
  }

  cancel() {
    this.reset();
    this.events.push({ kind: "cancel" });
  }

  async start(short) {
    const ui = this.ui;
    if (this.pending) {
      // A typo need not invalidate an otherwise good offer.
      if (this.host && this.manual && !this.accepting) {
        try {
          const { description } = unpack(ui.input, "answer", this.id);
          await this.accept(this.pending, description);
        } catch (error) {
          ui.status(error.message, true);
        }
      }
      return;
    }
    const input = ui.input;
    const code = !this.host && ui.endpoint && roomCode(input);
    let offer;
    if (!this.host && !code) {
      try {
        offer = unpack(input, "offer");
      } catch (error) {
        ui.status(error.message, true);
        return;
      }
    }
    const config = ui.stun
      ? { iceServers: [{ urls: "stun:stun.l.google.com:19302" }] }
      : this.config;
    let peer;
    try {
      peer = this.pending = new Peer(this, this.nextPeer++, config);
    } catch {
      ui.status("Could not start WebRTC. Check browser support and ICE settings.", true);
      return;
    }
    this.accepting = false;
    this.manual = !short && !code;
    ui.pending(code ? "Looking for the room…" : "Gathering network addresses…");
    try {
      if (!this.manual) this.signal = new Signal(ui.endpoint);
      if (code) {
        offer = unpack(await this.signal.join(code), "offer");
        if (peer.closed) return;
        ui.status("Gathering network addresses…");
      }
      this.id = offer?.id ?? nonce();
      const local = await peer.describe(offer?.description);
      if (peer.closed) return;
      const token = pack(this.id, local);
      if (this.manual) {
        ui.outgoing(this.host ? invitation(location.href, token) : token);
      } else if (this.host) {
        const reply = await this.signal.host(token, value => ui.code(value));
        if (peer.closed) return;
        await this.accept(peer, unpack(reply, "answer", this.id).description);
      } else {
        this.signal.reply(token);
        ui.pending("Connecting to the host…");
        peer.deadline(30000, "Could not reach the host. Try STUN on both ends, TURN or a relay.");
      }
    } catch (error) {
      if (peer.closed || peer.open) return;
      this.reset();
      ui.status(error instanceof DOMException ? "Could not use that invite. Check WebRTC and try a fresh invite." : error.message, true);
    }
  }

  async accept(peer, answer) {
    this.accepting = true;
    this.ui.pending("Connecting to the guest…");
    try {
      await peer.accept(answer);
    } catch {
      if (peer.closed) return;
      this.reset();
      this.ui.status("The reply was not accepted. Make a fresh invite.", true);
    }
  }

  opened(peer) {
    this.pending = null;
    this.signal?.close();
    this.signal = null;
    this.peers.set(peer.key, peer);
    this.events.push({ kind: "open", peer: peer.key });
    this.ui.hide();
    if (this.host) this.ui.ready();
    else {
      this.ui.remove();
      this.ui = null;
    }
  }

  received(peer, bytes) {
    // Bound the queue while the tab is stalled. Never skip a packet on a
    // reliable connection. The hub handles rate limiting once it drains.
    if (this.events.length - this.read >= 16384 || this.queued + bytes.length > 32 * 1024 * 1024) {
      peer.fail("Too many unread messages.");
      return;
    }
    this.queued += bytes.length;
    this.events.push({ kind: "message", peer: peer.key, bytes });
  }

  lost(peer, reason) {
    if (peer === this.pending) {
      this.reset();
      this.ui.status(reason, true);
    } else if (this.peers.delete(peer.key)) {
      this.events.push({ kind: "closed", peer: peer.key, reason });
    }
  }

  poll() {
    if (this.read === this.events.length) return undefined;
    const event = this.events[this.read];
    this.events[this.read++] = null;
    this.queued -= event.bytes?.length ?? 0;
    if (this.read === this.events.length) this.read = this.events.length = 0;
    return event;
  }

  send(peer, bytes) {
    return this.peers.get(peer)?.send(bytes) ?? false;
  }

  disconnect(key) {
    this.peers.get(key)?.close();
    this.peers.delete(key);
  }

  shutdown() {
    this.playing();
    for (const peer of this.peers.values()) peer.close();
    this.peers.clear();
    this.read = this.queued = this.events.length = 0;
  }
}
