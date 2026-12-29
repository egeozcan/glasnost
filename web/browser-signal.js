// Short codes are optional. Manual invites need no signaling endpoint.
export function endpoint(page, siteDefault) {
  // An explicit choice, including ?signal=off, always wins over the site.
  const value = new URLSearchParams(page.search).get("signal") ?? siteDefault;
  return signalBase(value, page.protocol);
}

export function signalBase(value, protocol = "https:") {
  if (!value) return null;
  try {
    const url = new URL(value);
    const loopback = ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname);
    if (url.protocol !== "wss:" && !(loopback && url.protocol === "ws:" && protocol === "http:")) return null;
    if (url.href.includes("?") || url.href.includes("#") || url.username || url.password) return null;
    if (!url.pathname.endsWith("/")) url.pathname += "/";
    return url;
  } catch {
    return null;
  }
}

const alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

export function roomCode(input) {
  const code = input.toUpperCase().replace(/[ -]/g, "").replaceAll("O", "0").replace(/[IL]/g, "1");
  return code.length === 8 && [...code].every(c => alphabet.includes(c)) ? code : null;
}

// A socket is for ONE invitation. The guest receives the offer, answers it
// and leaves signaling behind before joining the real lobby over WebRTC.
export class Signal {
  constructor(base) {
    this.base = base;
  }

  host(offer, ready) {
    const code = Array.from(crypto.getRandomValues(new Uint8Array(8)), n => alphabet[n & 31]).join("");
    return this.exchange(code, offer, ready);
  }

  join(code) {
    return this.exchange(code);
  }

  exchange(code, offer, ready) {
    return new Promise((resolve, reject) => {
      const url = new URL(`v1/${code}/${offer ? "host" : "guest"}`, this.base);
      const ws = this.ws = new WebSocket(url);
      const fail = () => reject(Error("Room code unavailable or expired. Try a new code or use an invite link."));
      this.cancel = fail;
      this.timer = setTimeout(fail, offer ? 180000 : 15000);
      let sent = false;
      ws.onclose = ws.onerror = fail;
      ws.onmessage = ({ data }) => {
        if (offer && data === "ready") {
          ready(code);
        } else if (offer && data === "guest" && !sent) {
          sent = true;
          ws.send(offer);
        } else if (typeof data === "string" && data.length <= 32768 && data.startsWith("GL1.")) {
          clearTimeout(this.timer);
          resolve(data);
        } else {
          fail();
        }
      };
    });
  }

  reply(token) {
    if (this.ws.readyState !== WebSocket.OPEN) throw Error("The room code has expired.");
    this.ws.send(token);
    this.close();
  }

  close() {
    clearTimeout(this.timer);
    this.cancel?.();
    this.ws?.close();
  }
}
