import zlib from "node:zlib";

// Two stored ZIP members with valid headers and CRCs, so rejection must
// reach the manifest and the Lua compiler. No extra fixture download.
export function invalidScript() {
  const manifest = { schema: 1, name: "Wind", scripts: [{ file: "wind.lua", every: 1 }] };
  return zip([["mod.json", JSON.stringify(manifest)], ["wind.lua", "\nlocal x = 1/2"]]);
}

// Same weapon and member path, different rule values. Both need the
// Frost and Ember replacement to have introduced the IceNeedle weapon.
export function needle(damage) {
  const manifest = { schema: 1, name: "Needle " + damage, rules: ["patch.jsonc"] };
  // Vary starting health too so opposite orders have distinct world
  // hashes even before the first shot.
  const patch = { schema: 1, mode: "patch", sim: {
    weapons: { IceNeedle: { damage } }, vehicles: { Rime: { strength: damage * 5 } },
  } };
  return {
    name: "patch.zip", mimeType: "application/zip",
    buffer: zip([["mod.json", JSON.stringify(manifest)], ["patch.jsonc", JSON.stringify(patch)]]),
  };
}

// Only the host installs this ZIP. The guest saves the resolved inputs.
export function matchOptions() {
  const manifest = { schema: 1, name: "Weather", id: "weather", options: [
    { type: "bool", key: "waves", label: "Enable waves", default: true },
    { type: "int", key: "tickets", label: "Tickets", min: 0, max: 100, step: 5, default: 10 },
    { type: "enum", key: "sky", label: "Sky", default: "dry",
      choices: [{ id: "dry", label: "Sun" }, { id: "wet", label: "Rain" }] },
  ] };
  return {
    name: "weather.zip", mimeType: "application/zip",
    buffer: zip([["mod.json", JSON.stringify(manifest)]]),
  };
}

// Keep a substantial, unrelated library resident throughout a room join.
export function resident() {
  const manifest = { schema: 1, name: "Local", ai: "ai.lua" };
  const filler = Buffer.alloc(12 * 1024 * 1024, 42);
  return {
    name: "local.zip", mimeType: "application/zip",
    buffer: zip([["mod.json", JSON.stringify(manifest)], ["ai.lua", "memory.n = 1"],
      ["a.bin", filler], ["b.bin", filler], ["c.bin", filler]]),
  };
}

// glTF 2.0 binary container. Chunk lengths include padding, the buffer's
// byteLength excludes it. The JSON chunk precedes the URI-less BIN chunk.
function glb(document, bin) {
  const json = Buffer.from(JSON.stringify(document));
  const chunk = (tag, bytes, fill) => {
    const padding = Buffer.alloc((4 - bytes.length % 4) % 4, fill);
    const header = Buffer.alloc(8);
    header.writeUInt32LE(bytes.length + padding.length);
    header.write(tag, 4, "ascii");
    return Buffer.concat([header, bytes, padding]);
  };
  const chunks = [chunk("JSON", json, 0x20), chunk("BIN\0", bin, 0)];
  const header = Buffer.alloc(12);
  header.write("glTF");
  header.writeUInt32LE(2, 4);
  header.writeUInt32LE(header.length + chunks[0].length + chunks[1].length, 8);
  return Buffer.concat([header, ...chunks]);
}

// The scout lifts its tip joint and translates a rigid vane. The separate
// beacon has only a transform channel, no skin or joint attributes at all.
function animatedModel(skinned) {
  const buffers = [], bufferViews = [], accessors = [];
  let byteLength = 0;
  function accessor(type, components, values, bounds = {}, bytes = false) {
    const data = Buffer.alloc(values.length * (bytes ? 1 : 4));
    values.forEach((v, i) => bytes ? data.writeUInt8(v, i) : data.writeFloatLE(v, 4 * i));
    buffers.push(data);
    bufferViews.push({ buffer: 0, byteOffset: byteLength, byteLength: data.length });
    byteLength += data.length;
    return accessors.push({
      bufferView: bufferViews.length - 1, componentType: bytes ? 5121 : 5126,
      count: values.length / components, type, ...bounds,
    }) - 1;
  }
  const square = (r, height) => [
    -r, height, -r, -r, height, r, r, height, r,
    -r, height, -r, r, height, r, r, height, -r,
  ];
  const body = skinned ? {
    POSITION: accessor("VEC3", 3, [...square(1, 0), ...square(0.55, 1)], {
      min: [-1, 0, -1], max: [1, 1, 1],
    }),
    JOINTS_0: accessor("VEC4", 4, Array.from({ length: 12 }, (_, i) => [i < 6 ? 0 : 1, 0, 0, 0]).flat(), {}, true),
    WEIGHTS_0: accessor("VEC4", 4, Array(12).fill([1, 0, 0, 0]).flat()),
  } : { POSITION: accessor("VEC3", 3, square(1, 0), {
    min: [-1, 0, -1], max: [1, 0, 1],
  }) };
  const vane = skinned && { POSITION: accessor("VEC3", 3, square(0.3, 0.6), {
    min: [-0.3, 0.6, -0.3], max: [0.3, 0.6, 0.3],
  }) };
  const input = accessor("SCALAR", 1, [0, 0.6, 1.8, 2.4], { min: [0], max: [2.4] });
  const channel = (node, sampler) => ({ sampler, target: { node, path: "translation" } });
  const motion = (a, b) => ({
    input, output: accessor("VEC3", 3, [...a, ...b, ...b, ...a]), interpolation: "LINEAR",
  });
  const animations = skinned ? [
    { name: "Lift", channels: [channel(2, 0), channel(3, 1)],
      samplers: [motion([0, 0, 0], [0, 1, 0]), motion([-1, 0, 0], [1, 0, 0])] },
    { name: "Travel", channels: [channel(3, 0)], samplers: [motion([0, 0, -1], [0, 0, 1])] },
  ] : [
    { name: "Rise", channels: [channel(0, 0)], samplers: [motion([0, 0, 0], [0, 1.6, 0])] },
  ];
  return glb({
    asset: { version: "2.0" }, scene: 0, scenes: [{ nodes: skinned ? [0, 1, 3] : [0] }],
    nodes: skinned ? [{ mesh: 0, skin: 0 }, { children: [2] }, {}, { mesh: 1 }] : [{ mesh: 0 }],
    skins: skinned ? [{ joints: [1, 2], skeleton: 1 }] : undefined,
    meshes: (skinned ? [body, vane] : [body]).map(attributes => ({ primitives: [{ attributes, material: 0 }] })),
    materials: [{ doubleSided: true, pbrMetallicRoughness: {
      baseColorFactor: skinned ? [0.8, 0.1, 0.1, 1] : [0.1, 0.8, 0.9, 1],
    } }],
    animations, accessors, bufferViews,
    buffers: [{ byteLength }],
  }, Buffer.concat(buffers));
}

export function cosmeticSuite(model = "SCOUT") {
  const manifest = {
    schema: 1, name: "Amber Basin Visuals", id: "amber-basin-visuals", client_only: true,
    art: "glasnost-art/pack.json", vfx: "vfx.json", tilesets: "tilesets.json",
  };
  const art = {
    version: 2, entries: [{
      model, kind: "vehicle", file: "scout.glb", size: 72, scale: 2,
      animations: { idle: "Lift", move: { clip: "Travel", scale_with_speed: false } },
    }],
  };
  if (model === "SCOUT") art.entries.push({
    model: "BEACON", kind: "vehicle", file: "beacon.glb", size: 56, scale: 2,
    animations: { idle: "Rise" },
  });
  const vfx = {
    schema: 1,
    particles: {
      spark: {
        count: 1, lifetime_ms: [3000, 3000], speed: [0, 0],
        color_start: [255, 255, 255, 255], color_end: [255, 255, 255, 255],
        blend: "additive",
        sprite: { file: "vfx/spark.png", columns: 1, rows: 1, offset: [48, 0] },
      },
    },
    beams: {
      soft_arc: { duration_ms: 3000, width: 3, color: [0, 224, 240, 160], blend: "alpha", fade: false },
    },
    decals: {
      scorch: {
        file: "vfx/scorch.png", columns: 1, rows: 1, offset: [-48, 0],
        lifetime_ms: 0, fade_ms: 0, blend: "additive",
      },
    },
    statuses: {
      amber: {
        priority: 10, tint: { mode: "mix", color: [248, 0, 200], intensity: 1 },
        overlay: { file: "vfx/status.png", columns: 1, rows: 1, offset: [0, -72] },
      },
    },
    tag_rules: [{ tag: "amber", when: { unit_types: [model] } }],
    hooks: [{ on: "weapon", target: "SkiffBolt", beams: ["soft_arc"], particles: ["spark"], decals: ["scorch"] }],
  };
  const tilesets = {
    schema: 1,
    biomes: [{
      id: "amber-basin", name: "Amber Basin",
      auto_apply_theaters: ["temperate", "snow", "urban", "desert", "newurban", "lunar"],
      terrain: { clear: { file: "tiles/clear.png", mode: "seamless", tile_cells: 1, scale: 2 } },
      ambiance: { ambient_tint: [1, 0.75, 0.5], ground_tint: [1, 1, 1], fog_color: [36, 52, 88], fog_strength: 0.45 },
    }],
  };
  return {
    name: "amber-basin-visuals.zip", mimeType: "application/zip",
    buffer: zip([
      ["mod.json", JSON.stringify(manifest)],
      ["glasnost-art/pack.json", JSON.stringify(art)],
      ["glasnost-art/scout.glb", animatedModel(true)],
      ...(model === "SCOUT" ? [["glasnost-art/beacon.glb", animatedModel(false)]] : []),
      ["vfx.json", JSON.stringify(vfx)],
      ["tilesets.json", JSON.stringify(tilesets)],
      ["vfx/status.png", solidPng(10, 6, () => [0, 252, 32, 255])],
      ["vfx/spark.png", solidPng(8, 8, () => [0, 0, 200, 255])],
      ["vfx/scorch.png", solidPng(12, 12, () => [0, 140, 0, 255])],
      ["tiles/clear.png", solidPng(120, 60, () => [160, 128, 96, 255])],
    ]),
  };
}

function solidPng(width, height, pixelAt) {
  const raw = Buffer.alloc((width * 4 + 1) * height);
  for (let y = 0; y < height; y++) {
    const row = y * (width * 4 + 1);
    raw[row] = 0;
    for (let x = 0; x < width; x++) {
      const [r, g, b, a] = pixelAt(x, y);
      const i = row + 1 + x * 4;
      raw[i] = r; raw[i + 1] = g; raw[i + 2] = b; raw[i + 3] = a;
    }
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; ihdr[9] = 6;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", zlib.deflateSync(raw)),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

function pngChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const tag = Buffer.from(type, "ascii");
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(zlib.crc32(Buffer.concat([tag, data])) >>> 0, 0);
  return Buffer.concat([len, tag, data, crc]);
}

// Non-musical 16-bit mono PCM WAV test signal (8 kHz, short constant-step pulse).
function syntheticWav(sampleRate = 8000, frames = 400) {
  const dataBytes = frames * 2;
  const buf = Buffer.alloc(44 + dataBytes);
  buf.write("RIFF", 0, "ascii");
  buf.writeUInt32LE(36 + dataBytes, 4);
  buf.write("WAVEfmt ", 8, "ascii");
  buf.writeUInt32LE(16, 16);
  buf.writeUInt16LE(1, 20); // PCM
  buf.writeUInt16LE(1, 22); // mono
  buf.writeUInt32LE(sampleRate, 24);
  buf.writeUInt32LE(sampleRate * 2, 28);
  buf.writeUInt16LE(2, 32);
  buf.writeUInt16LE(16, 34);
  buf.write("data", 36, "ascii");
  buf.writeUInt32LE(dataBytes, 40);
  for (let i = 0; i < frames; i++) {
    buf.writeInt16LE((i & 4) ? 1200 : -1200, 44 + i * 2);
  }
  return buf;
}

// Literal-only LZO1X block encoding matching crates/fmt/src/{lzo,mappack}.rs.
function lzoPackSection(name, raw) {
  const chunks = [];
  const blockSize = 0x2000;
  for (let off = 0; off < raw.length; off += blockSize) {
    const slice = raw.subarray(off, Math.min(off + blockSize, raw.length));
    const n = slice.length;
    const prefix = [];
    if (n <= 18) {
      prefix.push(n - 3);
    } else {
      prefix.push(0);
      let extra = n - 18;
      while (extra > 255) {
        prefix.push(0);
        extra -= 255;
      }
      prefix.push(extra);
    }
    const stream = Buffer.concat([Buffer.from(prefix), slice, Buffer.from([0x11, 0x00, 0x00])]);
    const hdr = Buffer.alloc(4);
    hdr.writeUInt16LE(stream.length, 0);
    hdr.writeUInt16LE(n, 2);
    chunks.push(hdr, stream);
  }
  const b64 = Buffer.concat(chunks).toString("base64");
  const lines = [`[${name}]`];
  for (let i = 0, n = 1; i < b64.length; i += 70, n++) {
    lines.push(`${n}=${b64.slice(i, i + 70)}`);
  }
  return lines.join("\n") + "\n";
}

// Original synthetic 12x12 three-start packaged .map with complete IsoMapPack5
// records and no [Structures]/[Units]/[Infantry] sections.
function syntheticCampaignMap() {
  const w = 12, h = 12;
  const records = [];
  for (let s = w + 1; s <= w + 2 * h; s++) {
    for (let x = 0; x <= s; x++) {
      const y = s - x;
      const d = x - y;
      if (w < s && s <= w + 2 * h && -w < d && d < w) {
        const rec = Buffer.alloc(11);
        rec.writeUInt16LE(x, 0);
        rec.writeUInt16LE(y, 2);
        records.push(rec);
      }
    }
  }
  const ini = `[Basic]
NewINIFormat=4
[Map]
Size=0,0,12,12
LocalSize=0,0,12,12
Theater=TEMPERATE
[Waypoints]
0=9010
1=12012
2=14015
[Header]
NumberStartingPoints=3
StartX=0
StartY=0
Width=24
Height=24
Waypoint1=13,7
Waypoint2=13,12
Waypoint3=13,17
`;
  return ini + lzoPackSection("IsoMapPack5", Buffer.concat(records));
}

// Original synthetic 2-mission solo + co-op campaign ZIP for browser smoke tests (#631).
// Uses plain color PNG art, a short synthetic PCM WAV cue, and zero stock data.
export function syntheticCampaign({
  countries = ["East", "West"],
  unitType = "SCOUT",
  soloWinTicks = 5,
  coopWinTicks = 70,
} = {}) {
  const [countryA, countryB] = countries;
  const manifest = {
    schema: 1,
    id: "harbor-smoke",
    version: "1.0.0",
    name: "Harbor Smoke Campaign",
    maps: [{ name: "Harbor", file: "maps/harbor.map" }],
    scripts: [{
      file: "scripts/mission.lua",
      api_version: 2,
      hud: true,
      events: ["start"],
      every: 1,
      override_victory: true,
      mission: true,
    }],
    campaign: {
      title: "story",
      default_locale: "en",
      locales: [
        { id: "en", file: "loc/en.json" },
        { id: "es", file: "loc/es.json" },
      ],
      art: [{ id: "landing", file: "art/landing.png" }],
      cues: [{ id: "radio", file: "audio/radio.wav", bus: "voice" }],
      missions: [
        {
          id: "bay",
          mode: "solo",
          map: "Harbor",
          scenario: "scenarios/bay.json",
          title: "m1_title",
          intel: "m1_intel",
          art: "landing",
          cue: "radio",
          objectives: [{ id: "hold", text: "obj_hold" }],
          transmissions: [{ id: "found", text: "tx_found", cue: "radio" }],
          win_text: "m1_win",
          loss_text: "m1_loss",
        },
        {
          id: "crossing",
          mode: "coop",
          map: "Harbor",
          scenario: "scenarios/crossing.json",
          title: "m2_title",
          intel: "m2_intel",
          art: "landing",
          requires: ["bay"],
          objectives: [{ id: "clear", text: "obj_clear" }],
          win_text: "m2_win",
          loss_text: "m2_loss",
        },
      ],
    },
  };
  const en = {
    story: "Harbor Smoke",
    m1_title: "Harbor Dawn",
    m1_intel: "Hold the landing zone until the signal clears.",
    m1_win: "Harbor landing secured.",
    m1_loss: "Landing zone lost.",
    obj_hold: "Hold the harbor",
    tx_found: "Signal locked at the pier.",
    m2_title: "Twin Crossing",
    m2_intel: "Advance together to secure the crossing.",
    m2_win: "Crossing secured together.",
    m2_loss: "Crossing assault failed.",
    obj_clear: "Clear the crossing",
  };
  const es = {
    story: "Humo del Puerto",
    m1_title: "Alba del Puerto",
  };
  const soloScenario = {
    houses: [
      { id: "crew", role: "human", country: countryA, team: 1, start: 0, credits: 500 },
      { id: "guard", role: "ai", country: countryB, team: 2, start: 1, credits: 300 },
    ],
    forces: [
      { kind: "unit", type: unitType, owner: "crew", x: 10, y: 9, facing: 64 },
      { kind: "unit", type: unitType, owner: "guard", x: 15, y: 14, facing: 192 },
    ],
    waypoints: [{ id: "rally", x: 11, y: 10 }],
    zones: [{ id: "dock", x1: 10, y1: 10, x2: 11, y2: 11 }],
  };
  const coopScenario = {
    houses: [
      { id: "alpha", role: "human", country: countryA, team: 1, start: 0, credits: 750 },
      { id: "bravo", role: "human", country: countryB, team: 1, start: 1, credits: 750 },
      { id: "fort", role: "ai", country: countryB, team: 2, start: 2, credits: 1000 },
    ],
    forces: [
      { kind: "unit", type: unitType, owner: "alpha", x: 10, y: 9, facing: 64 },
      { kind: "unit", type: unitType, owner: "bravo", x: 12, y: 12, facing: 64 },
      { kind: "unit", type: unitType, owner: "fort", x: 15, y: 14, facing: 192 },
    ],
    waypoints: [{ id: "drop", x: 11, y: 11 }],
    zones: [{ id: "gate", x1: 10, y1: 10, x2: 11, y2: 11 }],
  };
  const script = `
local m = game.mission
if game.tick == 0 then
  if m.id == "bay" then
    m.objective("hold", "active")
    m.transmit("found", 60)
  else
    m.objective("clear", "active")
  end
  return
end
if m.id == "bay" and game.tick >= ${soloWinTicks} then
  m.objective("hold", "complete")
  game.declare_winner(m.houses.crew)
elseif m.id == "crossing" and game.tick >= ${coopWinTicks} then
  m.objective("clear", "complete")
  game.declare_winner({ m.houses.alpha, m.houses.bravo })
end
`;
  return {
    name: "harbor-smoke.zip",
    mimeType: "application/zip",
    buffer: zip([
      ["mod.json", JSON.stringify(manifest)],
      ["maps/harbor.map", syntheticCampaignMap()],
      ["scripts/mission.lua", script],
      ["loc/en.json", JSON.stringify(en)],
      ["loc/es.json", JSON.stringify(es)],
      ["art/landing.png", solidPng(16, 12, () => [48, 84, 132, 255])],
      ["audio/radio.wav", syntheticWav(8000, 400)],
      ["scenarios/bay.json", JSON.stringify(soloScenario)],
      ["scenarios/crossing.json", JSON.stringify(coopScenario)],
    ]),
  };
}

function zip(members) {
  const short = (n) => { const b = Buffer.alloc(2); b.writeUInt16LE(n); return b; };
  const long = (n) => { const b = Buffer.alloc(4); b.writeUInt32LE(n); return b; };
  const files = [], index = [];
  let offset = 0;
  for (const [file, text] of members) {
    const name = Buffer.from(file), data = Buffer.from(text);
    const header = [short(20), Buffer.alloc(8), long(zlib.crc32(data)), long(data.length), long(data.length),
      short(name.length), short(0)];
    const local = Buffer.concat([long(0x04034b50), ...header, name, data]);
    files.push(local);
    index.push(Buffer.concat([long(0x02014b50), short(20), ...header, Buffer.alloc(10), long(offset), name]));
    offset += local.length;
  }
  const directory = Buffer.concat(index);
  return Buffer.concat([...files, directory, long(0x06054b50), long(0), short(members.length), short(members.length),
    long(directory.length), long(offset), short(0)]);
}

// Tiny in-memory counterpart of crates/app/tests/modern_art.rs. The browser
// CI artifact has no Free Pack. Two stationary scouts start in weapon range.
// Each side buys one untargetable beacon, the only non-base type in its
// starting pool (S-0009 claim 45, S-0309 table C).
// See crates/fmt/src/{mix,tmp,csf,lzo}.rs for the plain archive, tile,
// string table and literal block formats. All values and art are invented.
export function cosmeticInstall() {
  const u32 = n => { const b = Buffer.alloc(4); b.writeUInt32LE(n); return b; };
  function mix(files) {
    const index = [], body = [];
    let offset = 0;
    for (const [name, data] of Object.entries(files)) {
      // crates/fmt::mix::id_hash (CRC padding adapted there from OpenRA).
      const key = Buffer.from(name.toUpperCase());
      const rem = key.length % 4;
      const pad = rem ? Buffer.alloc(4 - rem, key[key.length - rem]) : Buffer.alloc(0);
      if (rem) pad[0] = rem;
      const id = zlib.crc32(Buffer.concat([key, pad]));
      const bytes = Buffer.from(data);
      index.push(Buffer.concat([u32(id), u32(offset), u32(bytes.length)]));
      body.push(bytes);
      offset += bytes.length;
    }
    index.sort((a, b) => a.readInt32LE() - b.readInt32LE());
    return Buffer.concat([Buffer.alloc(4), Buffer.from([index.length, 0]), u32(offset), ...index, ...body]);
  }
  // S-0525 claims 1, 13 and 14. The first impacts light the ground
  // before tick 16, with no decay or second shot during the sample.
  const rules = `[General]
BaseUnit=SCOUT
NormalTargetingDelay=1
GuardAreaTargetingDelay=1
[MultiplayerDialogSettings]
MinUnitCount=1
UnitCount=1
Bases=yes
Crates=no
GameSpeed=3
[Countries]
0=East
1=West
[East]
Multiplay=yes
[West]
Multiplay=yes
[Clear]
Buildable=yes
Foot=1
Track=1
Wheel=1
[VehicleTypes]
0=SCOUT
1=BEACON
[BEACON]
Image=BEACON
Strength=500
Speed=0
Cost=100
TechLevel=1
LegalTarget=no
Owner=East,West
SpeedType=Track
[SCOUT]
Image=SCOUT
Strength=500
Owner=East,West
Cost=100
Speed=6
Points=10
Sight=10
SpeedType=Track
Primary=SkiffBolt
GuardRange=9
ROT=100
[SkiffBolt]
Damage=3
ROF=120
Range=9
Speed=210
Projectile=Bolt
Warhead=Flash
RadLevel=400
[Bolt]
ROT=90
Acceleration=210
Shadow=no
[Flash]
CellSpread=2
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[Radiation]
RadDurationMultiple=2
RadApplicationDelay=90
RadLevelMax=600
RadLevelDelay=90
RadLightDelay=90
RadLevelFactor=0
RadLightFactor=1
RadTintFactor=0
RadSiteWarhead=Flash
`;
  // One flat IsoMapPack5 record (S-0009 claim 7), the rest defaults to clear.
  const terrain = Buffer.from([15, 0, 11, 0, 28, 28, 0, 28, 0, 0, 0, 0, 0, 0, 0, 0, 17, 0, 0]);
  const map = `[Basic]
Name=North
NewINIFormat=4
[Map]
Theater=TEMPERATE
Size=0,0,40,40
LocalSize=2,4,36,32
[Waypoints]
0=40040
1=40046
[IsoMapPack5]
1=${terrain.toString("base64")}
`;
  const soil = Buffer.concat([u32(1), u32(1), u32(60), u32(30), u32(20), Buffer.alloc(52), Buffer.alloc(900, 1)]);
  // S-0110 claims 2 and 5, F1/F2. In an explored cell, cover piece zero
  // writes light-alpha 64 to a 6x6 patch seven pixels left and four below centre.
  const shroud = Buffer.concat([
    Buffer.from([0, 0, 60, 0, 30, 0, 1, 0, 20, 0, 16, 0, 6, 0, 6, 0]),
    Buffer.alloc(12), u32(32), Buffer.alloc(36, 64),
  ]);
  const table = Buffer.concat([
    Buffer.from(" FSC"), u32(3), u32(1), u32(1), u32(0), u32(0),
    Buffer.from(" LBL"), u32(1), u32(5), Buffer.from("North RTS"), u32(5),
    Buffer.from("North", "utf16le").map(v => 255 - v),
  ]);
  return {
    "langmd.mix": mix({ "ra2md.csf": table }),
    "ra2md.mix": mix({
      "rulesmd.ini": rules, "north.map": map, "soil01.tem": soil, "shroud.shp": shroud,
      "temperatmd.ini": "[General]\nClearTile=0\n[TileSet0000]\nFileName=soil\nTilesInSet=1\n",
      "isotem.pal": Buffer.alloc(768, 22),
    }),
  };
}
