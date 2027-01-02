// Run from the repository root after cargo xtask site and building the
// mod_tool example. Exercise the CLI contract in docs/game/mods-for-agents.md.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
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
const ability = "dist/site/mods/Second-Wind-Ability.zip";
const second = "dist/site/mods/Second-Wind.zip";
const signal = "dist/site/mods/Signal-Reach.zip";
const archive = run(["check", frost]);
assert.equal(archive.scope, "archive");
assert.equal(archive.name, "Frost and Ember");
assert.deepEqual(archive.matches, []);
assert.deepEqual(archive.mods, [archive.name]);
assert.deepEqual(archive.notices, []);
assert.match(run(["check", frost, "--ticks", "300"], 1).error, /game folder/);
assert.match(run(["check", frost, base, "--seed", "-1"], 1).error, /seed/);
assert.match(run(["check", frost, "--mod", frost], 1).error, /ZIP 2/);

const work = fs.mkdtempSync(path.join(os.tmpdir(), "glasnost mod "));

// Design #636. Each package can be packed separately. Only the complete
// selection can link the scripts and apply the imported rules template.
function checkLibraries() {
  const lib = path.join(work, "helpers");
  const libZip = lib + ".zip";
  const mod = path.join(work, "players");
  const modZip = mod + ".zip";
  fs.mkdirSync(lib);
  fs.mkdirSync(mod);
  fs.writeFileSync(path.join(lib, "mod.json"), JSON.stringify({
    schema: 1, id: "helpers", version: "1", name: "Helpers",
    modules: [{ name: "log.role", file: "log.lua" }, { name: "detail", file: "detail.lua" }],
    exports: { modules: ["log.role"], rules: [{ name: "funds", file: "setup.jsonc" }] },
  }));
  fs.copyFileSync("data/synthetic/user-rules/setup.jsonc", path.join(lib, "setup.jsonc"));
  fs.writeFileSync(path.join(lib, "log.lua"), "return require('detail')");
  const detail = path.join(lib, "detail.lua");
  fs.writeFileSync(detail, "-- malformed import\nreturn require(name)");
  assert.match(run(["pack", lib, libZip], 1).error, /detail.*line 2.*require/);
  assert.ok(!fs.existsSync(libZip));
  fs.writeFileSync(detail, "return function(role)\n  if map then map.log(role) else game.log(role) end\nend");
  assert.deepEqual(run(["pack", lib, libZip]).files, ["mod.json", "setup.jsonc", "log.lua", "detail.lua"]);
  const copy = path.join(work, "helpers-copy.zip");
  run(["pack", lib, copy]);
  assert.deepEqual(fs.readFileSync(copy), fs.readFileSync(libZip));

  const manifest = {
    schema: 1, name: "Players", dependencies: [{ id: "helpers", version: "1" }],
    imports: {
      modules: [{ from: "helpers", name: "log.role", as: "trace" }],
      rules: [{ from: "helpers", name: "funds" }],
    },
    rules: ["local.jsonc"],
    ai: "legacy.lua", ais: [{ name: "Scout", file: "scout.lua" }],
    scripts: [{ file: "start.lua", events: ["start"] }],
    generators: [{ name: "Inlet", file: "inlet.lua" }],
  };
  fs.writeFileSync(path.join(mod, "mod.json"), JSON.stringify(manifest));
  fs.writeFileSync(path.join(mod, "local.jsonc"), JSON.stringify({
    schema: 1, mode: "patch", sim: { general: { economy: { money: 14500 } } },
  }));
  for (const role of ["legacy", "scout", "start"]) {
    fs.writeFileSync(path.join(mod, role + ".lua"), "local log = require('trace') log('" + role + "')");
  }
  const layout = fs.readFileSync("crates/app/examples/signal_reach/content/crosscurrent.lua", "utf8");
  fs.writeFileSync(path.join(mod, "inlet.lua"), layout + "\nlocal log = require('trace') log('inlet')");
  assert.deepEqual(run(["pack", mod, modZip]).files,
    ["mod.json", "local.jsonc", "legacy.lua", "scout.lua", "inlet.lua", "start.lua"]);
  assert.match(run(["check", modZip], 1).error, /requires library 'helpers'/);
  const mixed = ["--mod-dir", lib, "--mod", modZip, base];
  const checked = run(["check", ...mixed]);
  assert.deepEqual(checked.mods, ["Helpers", "Players"]);
  assert.deepEqual(checked.matches.map(m => m.source), ["installed", "generators"]);
  const money = "sim.general.economy.money";
  const [unbound] = run(["explain", money, libZip, base]).matches;
  assert.deepEqual(unbound.history.map(w => w.action), ["base"]);
  const explained = run(["explain", money, libZip, "--mod-dir", mod, base]);
  assert.equal(explained.matches.length, checked.matches.length);
  for (const [i, sample] of checked.matches.entries()) {
    assert.equal(sample.lua, true);
    assert.deepEqual(sample.named_ais, ["Scout"]);
    assert.deepEqual(sample.script_activations, [1]);
    for (const role of ["legacy", "scout", "start"]) {
      assert.ok(sample.logs.some(line => line.endsWith(role)), JSON.stringify(sample.logs));
    }
    assert.equal(sample.logs.includes("mapgen: inlet"), sample.source === "generators");
    const value = explained.matches[i];
    assert.equal(value.map, sample.map);
    assert.equal(value.rules_hash, sample.rules_hash);
    assert.equal(value.value, 14500);
    assert.deepEqual(value.history.map(w => w.value), [13500, 14500]);
    assert.deepEqual(value.history.map(w => w.effective), [false, true]);
    assert.equal(sample.credits_setting, value.value);
  }

  manifest.dependencies[0].sha256 = createHash("sha256").update(fs.readFileSync(libZip)).digest("hex");
  fs.writeFileSync(path.join(mod, "mod.json"), JSON.stringify(manifest));
  assert.equal(run(["check", "--mod-dir", lib, "--mod-dir", mod]).scope, "archive");
  fs.writeFileSync(detail, "return function(role)\n  if role == 'scout' then\n    missing()\n  end\nend");
  assert.match(run(["check", "--mod-dir", lib, "--mod-dir", mod], 1).error, /SHA-256.*helpers/);
  // The packed consumer pins only the version. The failing private helper
  // must be identified even when invoked by the secondary named AI.
  assert.match(run(["check", ...mixed], 1).error, /Scout.*helpers:detail line 3/);
}

try {
  checkLibraries();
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
  assert.deepEqual(match.starting_buildings, [0, 0]);
  assert.deepEqual(match.starting_credits, [10000, 10000]);
  assert.equal(match.credits_setting, 10000);
  assert.match(match.rules_hash, /^[0-9a-f]{64}$/);
  assert.deepEqual(match.script_activations, []);
  assert.equal(match.lua, true);
  assert.equal(match.scripts, 0);
  assert.equal(match.seed, 193);
  assert.equal(match.ticks, 90);
  assert.match(match.start, /^[0-9a-f]{64}$/);
  assert.match(match.state, /^[0-9a-f]{64}$/);

  // Only damage changes. Before the first shot the world looks identical,
  // so compare resolved rule hashes as well as state checkpoints.
  const source = path.join(work, "source");
  fs.mkdirSync(source);
  fs.writeFileSync(path.join(source, "notes.txt"), "not part of the mod");
  fs.writeFileSync(path.join(source, ".backup"), "not part of the mod");
  function patch(damage) {
    const file = path.join(work, "Needle " + damage + ".zip");
    fs.writeFileSync(path.join(source, "mod.json"), JSON.stringify({
      schema: 1, name: "Needle " + damage, rules: ["patch.jsonc"],
    }));
    fs.writeFileSync(path.join(source, "patch.jsonc"), JSON.stringify({
      schema: 1, mode: "patch", sim: { weapons: { IceNeedle: { damage } } },
    }));
    const packed = run(["pack", source, file]);
    assert.equal(packed.scope, "pack");
    assert.deepEqual(packed.files, ["mod.json", "patch.jsonc"]);
    assert.equal(packed.bytes, fs.statSync(file).size);
    return file;
  }
  const low = patch(57);
  const high = patch(61);
  const copy = path.join(work, "again.zip");
  run(["pack", source, copy]);
  assert.deepEqual(fs.readFileSync(copy), fs.readFileSync(high));
  const saved = fs.readFileSync(low);
  assert.match(run(["pack", source, low], 1).error, /new filename/);
  assert.deepEqual(fs.readFileSync(low), saved);

  const field = "sim.weapons.IceNeedle.damage";
  for (const [first, last, expected] of [[low, high, 61], [high, low, 57]]) {
    const ordered = [frost, "--mod", first, "--mod", last, base];
    const [changed] = run(["check", ...ordered, "Frost", "Ember"]).matches;
    assert.equal(changed.start, match.start);
    assert.equal(changed.state, match.state);
    assert.notEqual(changed.rules_hash, match.rules_hash);
    const explanation = run(["explain", field, ...ordered]);
    assert.equal(explanation.scope, "explain");
    assert.equal(explanation.query, field);
    const [value] = explanation.matches;
    assert.equal(value.rules_hash, changed.rules_hash);
    assert.equal(value.value, expected);
    assert.deepEqual(value.path, field.split("."));
    assert.deepEqual(value.history.map(w => w.effective), [false, false, true]);
    assert.deepEqual(value.history.map(w => w.value), [55, expected === 61 ? 57 : 61, expected]);
  }
  const [sides] = run(["explain", "sides", frost, base]).matches;
  assert.deepEqual(sides.value, [
    { name: "North", members: ["Frost"] }, { name: "South", members: ["Ember"] },
  ]);
  assert.deepEqual(sides.history[0].value, sides.value);

  const options = [base, "Frost", "Ember", "--ticks", "91", "--seed", "0"];
  const wind = run(["check", second, ...options]);
  assert.equal(wind.name, "Second Wind");
  assert.equal(wind.matches.length, 1);
  const [scripted] = wind.matches;
  assert.equal(scripted.map, match.map);
  assert.equal(scripted.lua, true);
  assert.equal(scripted.scripts, 1);
  assert.equal(scripted.ticks, 91);
  assert.equal(scripted.seed, 0);
  assert.deepEqual(scripted.script_activations, [7]);
  const pair = run(["check", "--mod", frost, "--mod", ability, "--game-dir", ...options]);
  assert.deepEqual(pair.mods, ["Frost and Ember", "Second Wind Ability"]);
  assert.deepEqual(pair.notices, []);
  assert.deepEqual(pair.matches, wind.matches);
  const duplicate = run(["check", second, "--mod", ability, ...options]);
  assert.equal(duplicate.notices.length, 1);
  assert.match(duplicate.notices[0], /Duplicate gameplay scripts.*Both run/);
  assert.deepEqual(duplicate.matches[0].script_activations, [7, 7]);
  // Hold the map, rules, seed and tick count fixed when comparing script identity.
  const [control] = run(["check", frost, ...options]).matches;
  assert.equal(scripted.rules_hash, control.rules_hash);
  assert.equal(scripted.map, control.map);
  assert.equal(scripted.seed, control.seed);
  assert.equal(scripted.ticks, control.ticks);
  assert.notEqual(scripted.start, control.start);
  assert.notEqual(scripted.state, control.state);

  fs.writeFileSync(out, "author edits");
  assert.match(run(recipe, 1).error, /new filename/);
  assert.equal(fs.readFileSync(out, "utf8"), "author edits");
} finally {
  fs.rmSync(work, { recursive: true, force: true });
}

const reach = run(["check", signal, base]);
assert.equal(reach.scope, "skirmish");
assert.equal(reach.name, "Signal Reach");
assert.deepEqual(reach.matches.map((m) => m.source), ["maps", "generators"]);
const parts = ["Opening-Funds", "Lookout", "Crosscurrent", "Breakwater", "Field-Command"]
  .map(name => "dist/site/mods/" + name + ".zip");
const [funds, lookout, design, layout, command] = parts.map(file => run(["check", file, base]));
assert.equal(funds.matches[0].credits_setting, 13500);
assert.equal(lookout.matches[0].lua, true);
const [reward] = run(["explain", "sim.general.upgrades.xp_per_kill", parts[4], base]).matches;
assert.equal(reward.rules_hash, command.matches[0].rules_hash);
assert.equal(reward.value, 10);
assert.deepEqual(design.matches.map(m => m.source), ["installed", "generators"]);
assert.equal(layout.matches[0].map, reach.matches[0].map);
assert.equal(design.matches[1].map, reach.matches[1].map);
const together = run(["check", ...parts.flatMap(file => ["--mod", file]), base]);
assert.deepEqual(together.mods, ["Opening Funds", "Lookout", "Crosscurrent", "Breakwater", "Field Command"]);
assert.deepEqual(together.matches.map(m => m.map), reach.matches.map(m => m.map));
assert.ok(together.matches.every(m => m.lua && m.credits_setting === 13500));
const money = "sim.general.economy.money";
const [original] = run(["explain", money, ability, base]).matches;
assert.equal(original.history[0].action, "base");
assert.equal(original.history[0].value, original.value);
const reachValues = run(["explain", money, signal, base]);
for (const [index, m] of reachValues.matches.entries()) {
  assert.equal(m.rules_hash, reach.matches[index].rules_hash);
  assert.deepEqual(m.history.map(w => w.value), [13500, 14500]);
  assert.equal(m.value, reach.matches[index].credits_setting);
}
console.log("Verified all nine downloads, ordered skirmishes, rule history, packaging and map generation.");
