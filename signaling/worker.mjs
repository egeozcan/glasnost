// Optional Cloudflare Worker. One Durable Object handles one random code.
// No game messages, persistent room directory or TURN service.
import { DurableObject } from "cloudflare:workers";
import { admit, finish, forward, lifetime, pathOf } from "./exchange.mjs";

export default {
  fetch(request, env) {
    const route = pathOf(new URL(request.url).pathname);
    if (!route) return new Response("Not found", { status: 404 });
    if (request.method !== "GET" || request.headers.get("Upgrade")?.toLowerCase() !== "websocket") {
      return new Response("Expected WebSocket", { status: 426 });
    }
    const origins = env.ALLOWED_ORIGINS.split(/\s+/);
    if (!origins.includes(request.headers.get("Origin"))) return new Response("Forbidden", { status: 403 });
    return env.ROOMS.getByName(route[0]).fetch(request);
  },
};

export class Room extends DurableObject {
  async fetch(request) {
    const [, role] = pathOf(new URL(request.url).pathname);
    const [client, server] = Object.values(new WebSocketPair());
    const now = Date.now();
    if (!admit(this.ctx, role, server, now)) {
      return new Response("Code unavailable", { status: 409 });
    }
    if (role === "host") await this.ctx.storage.setAlarm(now + lifetime);
    return new Response(null, { status: 101, webSocket: client });
  }

  webSocketMessage(socket, message) {
    forward(this.ctx, socket, message, Date.now());
  }

  webSocketClose() { finish(this.ctx); }
  webSocketError() { finish(this.ctx); }
  alarm() { finish(this.ctx); }
}
