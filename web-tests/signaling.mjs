// The rendezvous protocol with in-memory sockets. No account or network.
import assert from "node:assert/strict";
import { connections } from "./signal-fixture.mjs";
import { admit, forward, finish, pathOf } from "../signaling/exchange.mjs";

class Socket {
  sent = [];
  closed = false;
  get readyState() { return this.closed ? 3 : 1; }
  serializeAttachment(data) { this.data = structuredClone(data); }
  deserializeAttachment() { return structuredClone(this.data); }
  send(data) { assert(!this.closed); this.sent.push(data); }
  close() { this.closed = true; }
}

assert.deepEqual(pathOf("/v1/AB123XYZ/host"), ["AB123XYZ", "host"]);
for (const path of ["/", "/v1/ABCDEFG/guest", "/v1/QWERTYUI/host", "/v1/01234567/play"]) {
  assert.equal(pathOf(path), null);
}
const offer = "GL1.offer";
const answer = "GL1.answer";
for (const scenario of ["success", "duplicate", "wrong order", "oversize", "binary", "expired", "disconnect"]) {
  const ctx = connections();
  const host = new Socket(), guest = new Socket();
  assert.equal(admit(ctx, "guest", guest, 0), false);
  assert(admit(ctx, "host", host, 0));
  assert.deepEqual(host.sent, ["ready"]);
  assert.equal(admit(ctx, "host", new Socket(), 0), false);
  if (scenario === "expired") {
    assert.equal(admit(ctx, "guest", guest, 181000), false);
    finish(ctx);
    assert(host.closed);
    continue;
  }
  assert(admit(ctx, "guest", guest, 5));
  assert.equal(admit(ctx, "guest", new Socket(), 10), false);
  assert.deepEqual(host.sent, ["ready", "guest"]);
  if (scenario === "wrong order") forward(ctx, guest, answer, 10);
  else if (scenario === "oversize") forward(ctx, host, offer.repeat(5000), 10);
  else if (scenario === "binary") forward(ctx, host, new ArrayBuffer(16), 10);
  else if (scenario === "disconnect") finish(ctx);
  else {
    forward(ctx, host, offer, 10);
    assert.deepEqual(guest.sent, [offer]);
    forward(ctx, scenario === "duplicate" ? host : guest, answer, 15);
  }
  assert(host.closed && guest.closed, scenario);
  assert.equal(host.sent.includes(answer), scenario === "success", scenario);
}
console.log("One-time room codes, expiry, order and size checks passed");
