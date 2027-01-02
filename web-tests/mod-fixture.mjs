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
