// Run from the repository root after cargo xtask site and building the
// mod_tool example. Exercise the CLI contract in docs/game/mods-for-agents.md.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

function run(args, status = 0) {
  const tool = "target/debug/examples/mod_tool" + (process.platform === "win32" ? ".exe" : "");
  const result = spawnSync(tool, args, { encoding: "utf8" });
  if (result.error) throw result.error;
  assert.equal(result.status, status, result.stderr + result.stdout);
  const report = JSON.parse(result.stdout);
  assert.equal(report.ok, status === 0);
  return report;
}

const base = "target/free-pack";
const frost = "dist/site/mods/Frost-and-Ember.zip";
const archive = run(["check", frost]);
assert.equal(archive.scope, "archive");
assert.equal(archive.name, "Frost and Ember");
assert.deepEqual(archive.matches, []);

const work = fs.mkdtempSync(path.join(os.tmpdir(), "glasnost mod "));
try {
  const out = path.join(work, "narrows.map");
  const recipe = ["map", base, "crates/app/examples/frost_and_ember/narrows.lua", out, "2", "80", "temperate", "10"];
  const layout = run(recipe);
  assert.equal(layout.scope, "map");
  assert.match(layout.map, /^map-[0-9a-f]{16}$/);
  assert.ok(layout.bytes > 0);
  assert.equal(layout.bytes, fs.statSync(out).size);

  const duel = run(["check", frost, base, "Frost", "Ember"]);
  assert.equal(duel.scope, "skirmish");
  assert.equal(duel.name, archive.name);
  assert.equal(duel.matches.length, 1);
  const [match] = duel.matches;
  assert.equal(match.source, "maps");
  assert.equal(match.index, 1);
  assert.equal(match.map, layout.map);
  assert.deepEqual(match.starting_units, [4, 4]);
  assert.equal(match.lua, true);
  assert.equal(match.scripts, 0);
  assert.equal(match.seed, 193);
  assert.equal(match.ticks, 90);
  assert.match(match.start, /^[0-9a-f]{64}$/);
  assert.match(match.state, /^[0-9a-f]{64}$/);

  const wind = run(["check", "dist/site/mods/Second-Wind.zip", base, "Frost", "Ember"]);
  assert.equal(wind.name, "Second Wind");
  assert.equal(wind.matches.length, 1);
  const [scripted] = wind.matches;
  assert.equal(scripted.map, match.map);
  assert.equal(scripted.lua, true);
  assert.equal(scripted.scripts, 1);
  assert.equal(scripted.ticks, 90);
  assert.notEqual(scripted.start, match.start);
  assert.notEqual(scripted.state, match.state);

  fs.writeFileSync(out, "author edits");
  assert.match(run(recipe, 1).error, /new filename/);
  assert.equal(fs.readFileSync(out, "utf8"), "author edits");
} finally {
  fs.rmSync(work, { recursive: true, force: true });
}

const reach = run(["check", "dist/site/mods/Signal-Reach.zip", base]);
assert.equal(reach.scope, "skirmish");
assert.equal(reach.name, "Signal Reach");
assert.deepEqual(reach.matches.map((m) => m.source), ["maps", "generators"]);
console.log("Verified three mod reports, the Narrows layout and preservation of existing files.");
