// The same invitation format is used with the clipboard and the optional
// rendezvous service. It must not forward any host configuration.
import assert from "node:assert/strict";
import { invitation, pack, unpack, nonce } from "../web/browser-peer.js";

const sdp = "v=0\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\na=candidate:1 1 UDP 1 example.local 1 typ host\r\n";
const id = nonce();
const offer = pack(id, { type: "offer", sdp });
const reply = pack(id, { type: "answer", sdp });
const url = invitation("https://name:private@example.org/project/play/?ice=secret&relay=private&signal=elsewhere#old", offer);
assert.equal(url, "https://example.org/project/play/#invite=" + offer);
assert.equal(invitation("http://localhost:8000/?mode=game&ice=secret", offer), "http://localhost:8000/?mode=game#invite=" + offer);
assert.equal(
  invitation(
    "http://localhost:8000/?mod=https%3A%2F%2Fexample.org%2Fmod.zip&sha256=" + "a".repeat(64) + "&ice=secret",
    offer,
  ),
  "http://localhost:8000/?mode=game#invite=" + offer,
);
assert.equal(
  invitation("http://localhost:8000/?catalog=https%3A%2F%2Fexample.org%2Fcatalog.json&signal=elsewhere", offer),
  "http://localhost:8000/?mode=game#invite=" + offer,
);
assert.equal(
  invitation("http://localhost:8000/?sha256=" + "b".repeat(64), offer),
  "http://localhost:8000/?mode=game#invite=" + offer,
);
assert.equal(
  invitation("http://localhost:8000/?mode=viewer&mod=https%3A%2F%2Fexample.org%2Fmod.zip", offer),
  "http://localhost:8000/#invite=" + offer,
);
assert.deepEqual(unpack(url, "offer"), { id, description: { type: "offer", sdp } });
assert.equal(unpack(" " + reply + "\n", "answer", id).id, id);
assert.throws(() => unpack(offer, "answer", id));
assert.throws(() => unpack(reply, "answer", nonce()));
assert.throws(() => unpack("not an invite", "offer"));
assert.throws(() => unpack(offer.slice(0, -20), "offer"));
assert.throws(() => unpack("A".repeat(100000), "offer"));
assert.throws(() => unpack(pack(id, { type: "offer", sdp: sdp + "m=audio 9 UDP 0\r\n" }), "offer"));
console.log("Browser invite format, privacy and input checks passed");
