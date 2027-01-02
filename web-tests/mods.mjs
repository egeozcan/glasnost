// Run after cargo xtask web --release or cargo xtask site.
// node web-tests/mods.mjs --mod FILE.zip [--free-pack DIR | --site] [--native TEST_LOG] [--duel | --gameplay [--add-on FILE.zip]] [--out DIR]
// node web-tests/mods.mjs --site --standalone [--out DIR] (requires the native mod_tool)
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { invalidScript, needle } from "./mod-fixture.mjs";
import { chromium, firefox, webkit } from "playwright";

const { values } = parseArgs({
  options: {
    "free-pack": { type: "string" },
    site: { type: "boolean" },
    standalone: { type: "boolean" },
    mod: { type: "string" },
    duel: { type: "boolean" },
    gameplay: { type: "boolean" },
    "add-on": { type: "string" },
    out: { type: "string" },
    native: { type: "string" },
    browser: { type: "string", default: "chromium" },
    headed: { type: "boolean" },
  },
});
const native = values.native ? fs.readFileSync(values.native, "utf8") : null;
const duel = values.duel || values.gameplay;
const root = fileURLToPath(new URL(values.site ? "../dist/site/" : "../dist/web/", import.meta.url));
const packages = [];
let reference;
if (values.standalone) {
  assert(values.site && !values.mod && !values["add-on"] && !duel && !native, "Use --standalone with --site");
  for (const name of ["Opening-Funds", "Lookout", "Crosscurrent", "Breakwater", "Field-Command"]) {
    packages.push(path.join(root, "mods", name + ".zip"));
  }
  // Check precisely this selection on the same pack and match seed.
  const target = fileURLToPath(new URL("../target/", import.meta.url));
  const tool = path.join(target, "debug/examples/mod_tool" + (process.platform === "win32" ? ".exe" : ""));
  const args = ["check", ...packages.flatMap(file => ["--mod", file]), path.join(target, "free-pack"), "--ticks", "16"];
  reference = JSON.parse(execFileSync(tool, args, { encoding: "utf8" })).matches;
  assert.deepEqual(reference.map(m => m.source), ["maps", "generators"]);
} else {
  if (!values.mod || (!values.site && !values["free-pack"])) throw new Error("Pass --mod and --free-pack or --site");
  packages.push(path.resolve(values.mod));
  if (values["add-on"]) packages.push(path.resolve(values["add-on"]));
}
const engines = { chromium, firefox, webkit };
assert.ok(Object.hasOwn(engines, values.browser), "Choose chromium, firefox or webkit");
const options = {
  chromium: { args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"] },
  firefox: { firefoxUserPrefs: { "webgl.force-enabled": true } },
  webkit: {},
};
const browser = await engines[values.browser].launch({ headless: !values.headed, ...options[values.browser] });
const page = await browser.newPage({ viewport: { width: 960, height: 600 }, hasTouch: true });
const errors = [];
page.on("pageerror", (e) => errors.push(e.message));
// Keep interception enabled across the whole run, including the first
// keyboard gesture. Each deliberate action should open exactly one picker.
let choosers = 0;
page.on("filechooser", () => choosers++);
page.setDefaultTimeout(30_000);
const frames = () =>
  page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
async function shot(name, timeout) {
  if (!values.out) return;
  fs.mkdirSync(values.out, { recursive: true });
  await page.screenshot({ path: path.join(values.out, name + ".png"), timeout });
}
async function waitMod(state) {
  await page.waitForFunction((s) => document.body.dataset.glasnostMod === s, state);
  await frames();
}
async function waitList(state) {
  await page.waitForFunction((s) => document.body.dataset.glasnostMods === s, state);
  await frames();
}
async function pick(action = () => click(175, 60)) {
  const [dialog] = await Promise.all([page.waitForEvent("filechooser"), action()]);
  assert.equal(await dialog.element().getAttribute("id"), "glasnost-mod");
  assert.equal(dialog.isMultiple(), false);
  return dialog;
}
let touch = false;
const click = async (x, y) => {
  if (touch) await page.touchscreen.tap(x, y);
  else await page.mouse.click(x, y);
  await frames();
};
async function openEmpty() {
  await click(480, 400);
  await waitList("draft/0/0/0");
}
async function loadFiles() {
  for (const [i, file] of packages.entries()) {
    await (await pick()).setFiles(file);
    await waitList(`draft/0/${i + 1}/${i + 1}`);
  }
  await shot("pending");
  await click(780, 570);
  await waitList("closed/" + packages.length);
  await waitMod("active");
}
async function removeFiles(n = packages.length) {
  await click(480, 400);
  await waitList(`draft/${n}/${n}/${n}`);
  for (let i = n; i > 0; i--) {
    await click(831, values.gameplay && (n !== 4 || i > 2) ? 188 : 170);
    await waitList(`draft/${n}/${i-1}/${i-1}`);
  }
  await click(780, 570);
  await waitList("closed/0");
  await waitMod("base");
}
async function leave() {
  await page.keyboard.press("Escape");
  await frames();
  await click(480, 345);
  await page.waitForFunction(() => !document.body.dataset.glasnostView);
  await frames();
}
async function openSetup(pickFrostAndEmber = false) {
  await click(480, 272);
  await page.waitForFunction(() => document.body.dataset.glasnostMap === "setup");
  if (pickFrostAndEmber) {
    // Frost and Ember. Move right from Random, once for Frost, twice for Ember.
    await click(366, 150);
    await click(366, 168);
    await click(366, 168);
  }
}
async function baseGame() {
  await openSetup();
  await click(723, 500);
  await page.waitForFunction(() => !!document.body.dataset.glasnostView && !!document.body.dataset.glasnostTick16);
  const { glasnostStart, glasnostTick16 } = await page.evaluate(() => ({ ...document.body.dataset }));
  assert.match(glasnostStart, /^[0-9a-f]{64}$/);
  assert.match(glasnostTick16, /^[0-9a-f]{64}$/);
  return [glasnostStart, glasnostTick16];
}
async function play(name, preview, damage) {
  await click(723, 500);
  await page.waitForFunction(() => !!document.body.dataset.glasnostView && !!document.body.dataset.glasnostTick16);
  const { glasnostMap: map, glasnostStart: start, glasnostTick16: tick16 } =
    await page.evaluate(() => ({ ...document.body.dataset }));
  assert.match(map, /^map-[0-9a-f]{16}$/);
  if (preview) assert.equal(map, preview);
  if (reference) {
    const expected = reference[preview ? 1 : 0];
    assert.equal(expected.seed, 193);
    assert.equal(expected.ticks, 16);
    assert.equal(map, expected.map);
    assert.equal(await page.evaluate(() => document.body.dataset.glasnostRules), expected.rules_hash);
    assert.equal(start, expected.start);
    assert.equal(tick16, expected.state);
  }
  if (damage && native) {
    const rules = await page.evaluate(() => document.body.dataset.glasnostRules);
    assert.match(rules, /^[0-9a-f]{64}$/);
    assert(native.includes("damage " + damage + " rules " + rules));
  }
  for (const [phase, hash] of [["start", start], ["tick 16", tick16]]) {
    assert.match(hash, /^[0-9a-f]{64}$/);
    const seed = damage ? "damage " + damage + " seed 193" : values.gameplay ? "Second Wind seed 193" : duel ? "Frost vs Ember seed 193" : "seed 193";
    const result = [seed, map, phase, hash].join(" ");
    console.log(result);
    if (native !== null) assert.ok(native.includes(result), "Missing native result for " + result);
  }
  await shot(name);
  await leave();
  await waitMod("active");
  // Keep the separate capture budget for the return from either map.
  await shot(damage ? "after-" + damage : preview ? "returned-generated" : "returned", 120_000);
  return map;
}

try {
  // All HTTP responses are local build outputs. A ZIP never goes on the wire.
  let resumeDownload;
  const download = new Promise((resolve) => { resumeDownload = resolve; });
  await page.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    const rel = url.pathname.endsWith("/") ? url.pathname + "index.html" : url.pathname;
    const file = path.resolve(root, "." + rel);
    if (url.hostname !== "127.0.0.1" || !file.startsWith(root) || route.request().method() !== "GET") {
      errors.push("unexpected request");
      return route.abort();
    }
    if (values.site && rel.startsWith("/pack/")) await download;
    return fs.statSync(file, { throwIfNoEntry: false })?.isFile()
      ? route.fulfill({ path: file })
      : route.fulfill({ status: 404 });
  });
  // Skirmish host_seed reads the low 32 bits and sets bit 0.
  await page.clock.setFixedTime(new Date(400 * 2 ** 32 + 193));
  const pathName = values.site ? "/play/" : "/";
  await page.goto("http://127.0.0.1" + pathName + "?mode=game&backend=webgl2&probe=1");
  await page.waitForFunction(() => document.body.dataset.glasnostStatus === "presented");
  if (values.site) {
    // Let the client start before the Free Pack arrives. With the covered
    // canvas focused, these keys would open Settings and lose the mount.
    await page.locator("canvas").focus();
    for (const key of ["ArrowDown", "ArrowDown", "Enter"]) await page.keyboard.press(key);
    const covered = await page.evaluate(() => document.activeElement.tagName);
    resumeDownload();
    assert.notEqual(covered, "CANVAS");
  } else {
    await page.locator("#glasnost-folder").setInputFiles(path.resolve(values["free-pack"]));
  }
  await waitMod("base");
  if (values.site) await page.locator("#loader").waitFor({ state: "hidden" });
  await page.locator("canvas").focus();
  if (values.browser === "chromium" && values.out) {
    // While Playwright captures a match, hundreds of SwiftShader draws can
    // queue ahead of the menu. A one-pixel read waits for the GPU where
    // gl.finish() alone did not. Sync every four presented frames so the
    // browser can still process input and screenshot requests between reads.
    await page.locator("canvas").evaluate(canvas => {
      const gl = canvas.getContext("webgl2");
      if (!gl) throw new Error("Expected the game's WebGL2 canvas");
      const pixel = new Uint8Array(4);
      let frames = 0;
      const observer = new MutationObserver(() => {
        if (document.body.dataset.glasnostBattlefield && ++frames % 4 === 0) {
          gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel);
        }
      });
      observer.observe(document.body, { attributes: true, attributeFilter: ["data-glasnost-battlefield"] });
    });
  }
  await shot("base");
  const input = page.locator("#glasnost-mod");
  // Step back past Saves & replays to Mods entirely by keyboard.
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("ArrowUp");
  await frames();
  await page.keyboard.press("Enter");
  await waitList("draft/0/0/0");
  await shot("empty");
  await page.keyboard.press("ArrowDown");
  await frames();
  await pick(() => page.keyboard.press("Enter"));
  await input.dispatchEvent("cancel");
  assert.equal(await page.evaluate(() => document.activeElement.tagName), "CANVAS");
  const broken = { name: "sample.zip", mimeType: "application/zip",
    buffer: values.gameplay ? invalidScript() : Buffer.from("broken") };
  await (await pick()).setFiles(broken);
  await waitList((values.gameplay ? "rejected-lua" : "rejected") + "/0/0/0");
  assert.equal(await input.inputValue(), "");
  await shot("rejected");
  // Rejecting a script must leave a playable, unmodified game. Compare
  // that game with the one after removing the valid package below.
  let afterRejection;
  if (values.gameplay) {
    await page.keyboard.press("Escape");
    await waitList("closed/0");
    afterRejection = await baseGame();
    await leave();
    await openEmpty();
  }
  await loadFiles();
  if (values["add-on"]) {
    await click(480, 400);
    await waitList("draft/2/2/2");
    await (await pick()).setFiles(broken);
    await waitList("rejected-lua/2/2/2");
    await shot("third-rejected");
    await click(175, 570);
    await waitList("closed/2");
  }
  assert.equal(await input.inputValue(), "");
  await shot("mod");
  await openSetup(duel);
  await shot("setup");
  const map = await play("play");
  if (!duel) {
    await click(480, 272);
    await click(735, 111);
    await page.waitForFunction(() => document.body.dataset.glasnostMap === "picker");
    await click(609, 500);
    await page.waitForFunction(() => document.body.dataset.glasnostMap?.startsWith("map-"));
    const preview = await page.evaluate(() => document.body.dataset.glasnostMap);
    assert.notEqual(map, preview);
    await shot("design");
    touch = true;
    await click(831, 492);
    await page.waitForFunction(() => document.body.dataset.glasnostMap === "setup");
    await frames();
    await play("generated", preview);
  }
  if (values["add-on"]) {
    await click(480, 400);
    await waitList("draft/2/2/2");
    for (const [i, damage] of [59, 61].entries()) {
      await (await pick()).setFiles(needle(damage));
      await waitList("draft/2/" + (3+i) + "/" + (3+i));
    }
    // Replace row three. Reusing the name of row four must fail without
    // losing either row. The two-line notice shifts the next click down.
    await (await pick(() => click(744, 312))).setFiles(needle(61));
    await waitList("rejected/2/4/4");
    await (await pick(() => click(744, 348))).setFiles(needle(57));
    await waitList("draft/2/4/4");
    // The following two games check both the new bytes and the position.
    for (const damage of [61, 57]) {
      if (damage === 57) {
        await click(480, 400);
        await waitList("draft/4/4/4");
        // Move row three down, giving its patch the last word.
        await click(667, 312);
      }
      await shot("load-order-" + damage);
      await click(780, 570);
      await waitList("closed/4");
      await openSetup(true);
      await play("ordered-" + damage, map, damage);
    }
  }
  // Suppress synthetic mouse clicks after using the touchscreen.
  touch = true;
  await removeFiles(values["add-on"] ? 4 : packages.length);
  await shot("restored");
  await openEmpty();
  await loadFiles();
  await removeFiles();
  const restored = await baseGame();
  if (afterRejection) assert.deepEqual(restored, afterRejection);
  await shot("base-game");
  if (values.duel) {
    // Comic Boom is built in. Enable it from an empty list without
    // opening a picker, then play the same seed and switch it off again.
    await leave();
    await openEmpty();
    await click(806, 188);
    await waitList("draft/0/1/1");
    await shot("comic-boom");
    await click(780, 570);
    await waitList("closed/1");
    await waitMod("active");
    assert.deepEqual(await baseGame(), restored);
    await leave();
    await click(480, 400);
    await waitList("draft/1/1/1");
    await click(542, 170);
    await waitList("draft/1/1/0");
    await click(780, 570);
    await waitList("closed/0");
    await waitMod("base");
  }
  // Two full imports, the initial cancel and bad ZIP, plus five edits in the add-on case.
  assert.equal(choosers, 2 * packages.length + 2 + (values["add-on"] ? 5 : 0));
  assert.deepEqual(errors, []);
  console.log("Loaded, played, removed and played the base game.");
} catch (e) {
  await shot("failure").catch((error) => console.error("Could not capture failure", error));
  console.error("Last state", await page.evaluate(() => ({ ...document.body.dataset })), errors);
  throw e;
} finally {
  await browser.close();
}
