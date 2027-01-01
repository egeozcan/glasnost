// Invitations contain exactly one complete, data-only session description.
// They can travel in a URL fragment, a private message, or through signaling.
// Never copy the page's query string (it can include ICE credentials).
const prefix = "GL1.";
const maxToken = 32768;

export function nonce() {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, b => b.toString(16).padStart(2, "0")).join("");
}

export function invitation(address, offer) {
  const url = new URL(address);
  url.username = url.password = "";
  const params = url.searchParams;
  const mode = params.get("mode");
  const standaloneGame =
    mode === "game" ||
    (!mode && (params.has("mod") || params.has("sha256") || params.has("catalog")));
  url.search = standaloneGame ? "?mode=game" : "";
  url.hash = "invite=" + offer;
  return url.href;
}

export function pack(id, { type, sdp }) {
  const bytes = new TextEncoder().encode(JSON.stringify({ id, type, sdp }));
  if (bytes.length > maxToken * 3 / 4 - 4) throw Error("Too many network addresses for one invite.");
  return prefix + btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
}

export function unpack(text, expected, inviteId) {
  const label = expected === "offer" ? "invite" : "reply";
  const invalid = Error(`Paste a complete Glasnost ${label}.`);
  if (typeof text !== "string" || text.length > maxToken + 2048) throw invalid;
  const token = text.trim().split("#invite=").pop();
  if (!token.startsWith(prefix) || token.length > maxToken) throw invalid;
  let data;
  try {
    const raw = atob(token.slice(prefix.length).replaceAll("-", "+").replaceAll("_", "/"));
    data = JSON.parse(new TextDecoder().decode(Uint8Array.from(raw, c => c.charCodeAt(0))));
  } catch {
    throw invalid;
  }
  const { id, type, sdp } = data ?? {};
  if (typeof id !== "string" || !/^[0-9a-f]{32}$/.test(id) || type !== expected ||
      typeof sdp !== "string" || !sdp.startsWith("v=0") ||
      sdp.match(/^m=/gm)?.length !== 1 || !/^m=application .*webrtc-datachannel/im.test(sdp)) throw invalid;
  if (inviteId && inviteId !== id) throw Error("That reply belongs to a different invite.");
  return { id, description: { type, sdp } };
}

const blocked = "No direct connection. Try STUN on both ends, a TURN server or a relay.";

// One negotiated, ordered, reliable channel. No audio, video, or extra
// channels. Collect ICE first so manual play only takes two messages.
export class Peer {
  constructor(owner, key, config) {
    this.owner = owner;
    this.key = key;
    this.open = false;
    this.closed = false;
    const pc = this.pc = new RTCPeerConnection(config);
    try {
      const channel = this.channel = pc.createDataChannel("glasnost", { negotiated: true, id: 0, ordered: true });
      channel.binaryType = "arraybuffer";
      channel.onopen = () => {
        this.open = true;
        clearTimeout(this.timeout);
        owner.opened(this);
      };
      channel.onmessage = ({ data }) => {
        if (!(data instanceof ArrayBuffer) || data.byteLength > 65536) {
          this.fail("Invalid browser room message.");
        } else {
          owner.received(this, new Uint8Array(data));
        }
      };
      channel.onclose = channel.onerror = () => this.fail("The other browser disconnected.");
      pc.onconnectionstatechange = () => {
        if (["failed", "closed"].includes(pc.connectionState)) this.fail(blocked);
      };
      pc.oniceconnectionstatechange = () => {
        if (pc.iceConnectionState === "failed") this.fail(blocked);
      };
      this.deadline(300000, "This invite expired. Make a new one.");
    } catch (error) {
      pc.close();
      throw error;
    }
  }

  deadline(ms, reason) {
    clearTimeout(this.timeout);
    if (!this.closed && !this.open) this.timeout = setTimeout(() => this.fail(reason), ms);
  }

  async describe(offer) {
    const pc = this.pc;
    if (offer) await pc.setRemoteDescription(offer);
    await pc.setLocalDescription(offer ? await pc.createAnswer() : await pc.createOffer());
    if (pc.iceGatheringState !== "complete") {
      await new Promise((resolve, reject) => {
        const timeout = setTimeout(() => finish(Error("Gathering addresses timed out. Check your ICE settings.")), 15000);
        const finish = error => {
          clearTimeout(timeout);
          this.cancelGather = pc.onicegatheringstatechange = null;
          if (error) reject(error);
          else resolve();
        };
        this.cancelGather = () => finish(Error("Invite cancelled."));
        pc.onicegatheringstatechange = () => {
          if (pc.iceGatheringState === "complete") finish();
        };
        if (this.closed) this.cancelGather();
      });
    }
    const local = pc.localDescription;
    if (!local?.sdp.includes("a=candidate:")) throw Error("No usable network address. Check your WebRTC and ICE settings.");
    return local;
  }

  async accept(answer) {
    await this.pc.setRemoteDescription(answer);
    this.deadline(30000, blocked);
  }

  send(bytes) {
    const dc = this.channel;
    if (dc.readyState !== "open" || dc.bufferedAmount + bytes.byteLength > 4 * 1024 * 1024) return false;
    try {
      dc.send(bytes);
      return true;
    } catch {
      return false;
    }
  }

  fail(why) {
    if (this.closed) return;
    this.close();
    this.owner.lost(this, why);
  }

  close() {
    if (this.closed) return;
    this.closed = true;
    clearTimeout(this.timeout);
    this.cancelGather?.();
    this.pc.onconnectionstatechange = this.pc.oniceconnectionstatechange = null;
    const dc = this.channel;
    dc.onopen = dc.onmessage = dc.onclose = dc.onerror = null;
    dc.close();
    this.pc.close();
  }
}
