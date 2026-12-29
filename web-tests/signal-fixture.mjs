// Substitute just the socket handles and storage for the local test.
// The protocol runs the same code as the optional signaling worker.
import { admit, forward, finish, pathOf } from "../signaling/exchange.mjs";

export function connections() {
  const sockets = new Map();
  return {
    acceptWebSocket: (socket, [tag]) => sockets.set(tag, socket),
    getWebSockets: tag => tag ? [sockets.get(tag)].filter(Boolean) : [...sockets.values()],
  };
}

export function localCodes(endpoint) {
  const ctx = connections();
  const messages = [];
  let code;
  const route = ws => {
    if (!ws.url().startsWith(endpoint)) return ws.close();
    const [value, role] = pathOf("/" + ws.url().slice(endpoint.length));
    if (role === "host") code = value;
    const socket = {
      readyState: 1,
      serializeAttachment(data) { this.data = structuredClone(data); },
      deserializeAttachment() { return structuredClone(this.data); },
      send(data) { ws.send(data); },
      close() { this.readyState = 3; return ws.close({ code: 1000 }); },
    };
    ws.onMessage(data => {
      messages.push(role);
      forward(ctx, socket, data, Date.now());
    });
    ws.onClose(() => { socket.readyState = 3; finish(ctx); });
    if (code !== value || !admit(ctx, role, socket, Date.now())) return socket.close();
  };
  return { route, messages, closed: () => ctx.getWebSockets().every(s => s.readyState === 3) };
}
