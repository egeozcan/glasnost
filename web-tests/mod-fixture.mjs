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

// Synthetic client-only cosmetic package exercising vfx.json (Paint::Additive,
// SpotKind::AlphaBlend, StatusTint + STYLED_FLAG) and tilesets.json (64-byte
// ViewUniform biome_fog + TerrainGrade + seamless custom terrain). Purely
// procedural RGBA PNGs; zero game data or external assets.
export function cosmeticSuite() {
  const manifest = {
    schema: 1,
    name: "Amber Basin Visuals",
    id: "amber-basin-visuals",
    client_only: true,
    vfx: "vfx.json",
    tilesets: "tilesets.json",
  };
  const vfx = {
    schema: 1,
    particles: {
      spark: {
        count: 6,
        lifetime_ms: [200, 450],
        speed: [25, 65],
        spread_deg: 360,
        gravity: 120,
        drag: 1.0,
        size: 2,
        color_start: [255, 220, 120, 255],
        color_end: [255, 100, 40, 0],
        blend: "additive",
        trail_interval_ms: 80,
        sprite: {
          file: "vfx/spark.png",
          columns: 2,
          rows: 1,
          scale: 1,
          fps: 12,
          loop_frames: false,
          offset: [0, 0],
        },
      },
      dust: {
        count: 4,
        lifetime_ms: [250, 500],
        speed: [10, 30],
        spread_deg: 180,
        size: 2,
        color_start: [200, 180, 150, 200],
        color_end: [200, 180, 150, 0],
        blend: "alpha",
        trail_interval_ms: 120,
      },
    },
    beams: {
      soft_arc: {
        duration_ms: 300,
        width: 2,
        color: [120, 220, 255, 192],
        core_color: [255, 255, 255, 220],
        blend: "alpha",
        arc_segments: 3,
        arc_jitter: 4,
        fade: true,
      },
    },
    decals: {
      scorch: {
        file: "vfx/scorch.png",
        columns: 1,
        rows: 1,
        scale: 1,
        offset: [0, 0],
        frame_select: "random",
        lifetime_ms: 0,
        fade_ms: 0,
        blend: "additive",
      },
    },
    statuses: {
      amber_rim: {
        priority: 10,
        tint: {
          mode: "rim",
          color: [255, 185, 80],
          intensity: 0.65,
          pulse_min: 0.35,
          pulse_hz: 1.5,
        },
      },
    },
    tag_rules: [
      { tag: "amber_rim", when: { speed_below_pct: 199 } },
    ],
    hooks: [
      { on: "move_trail", particles: ["spark", "dust"] },
      { on: "destroyed", particles: ["spark"], decals: ["scorch"] },
      { on: "detonation", particles: ["dust"], decals: ["scorch"] },
      { on: "weapon", target: "SkiffBolt", beams: ["soft_arc"], particles: ["spark"], anchor: "muzzle" },
    ],
  };
  const tilesets = {
    schema: 1,
    biomes: [
      {
        id: "amber-basin",
        name: "Amber Basin",
        auto_apply_theaters: ["temperate", "snow"],
        terrain: {
          clear: {
            file: "tiles/clear.png",
            mode: "seamless",
            tile_cells: 1,
            scale: 1,
            emissive: 0.12,
            shore_blend: 0.4,
          },
          water: {
            file: "tiles/water.png",
            mode: "seamless",
            tile_cells: 1,
            scale: 1,
          },
        },
        ambiance: {
          ambient_tint: [1.12, 0.94, 0.82],
          ambient_level: 1.0,
          ground_tint: [1.15, 0.95, 0.82],
          fog_color: [36, 52, 88],
          fog_strength: 0.45,
          palette_saturation: 1.1,
          minimap_colors: {
            clear: [168, 132, 82],
            water: [42, 88, 128],
          },
        },
      },
    ],
  };

  const sparkPng = solidPng(16, 8, (x, y) => [255, 200 + ((x * 5) & 55), 80, (x % 8 > 1 && x % 8 < 6 && y > 1 && y < 6) ? 255 : 0]);
  const scorchPng = solidPng(16, 16, (x, y) => {
    const dx = x - 7.5, dy = y - 7.5;
    return dx * dx + dy * dy <= 36 ? [220, 120, 40, 200] : [0, 0, 0, 0];
  });
  const clearPng = solidPng(60, 30, (x, y) => [176 + ((x + y) % 16), 132 + ((x * 3) % 12), 76, 255]);
  const waterPng = solidPng(60, 30, (x, y) => [34, 86 + ((x + y) % 14), 132, 255]);

  return {
    name: "amber-basin-visuals.zip",
    mimeType: "application/zip",
    buffer: zip([
      ["mod.json", JSON.stringify(manifest)],
      ["vfx.json", JSON.stringify(vfx)],
      ["tilesets.json", JSON.stringify(tilesets)],
      ["vfx/spark.png", sparkPng],
      ["vfx/scorch.png", scorchPng],
      ["tiles/clear.png", clearPng],
      ["tiles/water.png", waterPng],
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
