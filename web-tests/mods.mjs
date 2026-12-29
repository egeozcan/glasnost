// Run after cargo xtask web --release or cargo xtask site.
// node web-tests/mods.mjs --mod FILE.zip [--free-pack DIR | --site] [--native TEST_LOG] [--duel | --gameplay] [--out DIR]
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import zlib from "node:zlib";
import { chromium, firefox, webkit } from "playwright";

const { values } = parseArgs({
  options: {
    "free-pack": { type: "string" },
    site: { type: "boolean" },
    mod: { type: "string" },
    duel: { type: "boolean" },
    gameplay: { type: "boolean" },
    out: { type: "string" },
    native: { type: "string" },
    browser: { type: "string", default: "chromium" },
    headed: { type: "boolean" },
  },
});
if (!values.mod || (!values.site && !values["free-pack"])) throw new Error("Pass --mod and --free-pack or --site");
const native = values.native ? fs.readFileSync(values.native, "utf8") : null;
const duel = values.duel || values.gameplay;

// Two stored ZIP members with valid headers and CRCs, so rejection must
// reach the manifest and the Lua compiler. No extra fixture download.
function invalidScript() {
  const manifest = { schema: 1, name: "Wind", scripts: [{ file: "wind.lua", every: 1 }] };
  const short = (n) => { const b = Buffer.alloc(2); b.writeUInt16LE(n); return b; };
  const long = (n) => { const b = Buffer.alloc(4); b.writeUInt32LE(n); return b; };
  const files = [], index = [];
  let offset = 0;
  for (const [file, text] of [["mod.json", JSON.stringify(manifest)], ["wind.lua", "\nlocal x = 1/2"]]) {
    const name = Buffer.from(file), data = Buffer.from(text);
    const header = [short(20), Buffer.alloc(8), long(zlib.crc32(data)), long(data.length), long(data.length),
      short(name.length), short(0)];
    const local = Buffer.concat([long(0x04034b50), ...header, name, data]);
    files.push(local);
    index.push(Buffer.concat([long(0x02014b50), short(20), ...header, Buffer.alloc(10), long(offset), name]));
    offset += local.length;
  }
  const directory = Buffer.concat(index);
  return Buffer.concat([...files, directory, long(0x06054b50), long(0), short(2), short(2),
    long(directory.length), long(offset), short(0)]);
}
const root = fileURLToPath(new URL(values.site ? "../dist/site/" : "../dist/web/", import.meta.url));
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
async function pick(action = () => page.mouse.click(480, 400)) {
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
async function leave() {
  await page.keyboard.press("Escape");
  await frames();
  await click(480, 345);
  await page.waitForFunction(() => !document.body.dataset.glasnostView);
  await frames();
}
async function baseGame() {
  await click(480, 272);
  await page.waitForFunction(() => document.body.dataset.glasnostMap === "setup");
  await click(723, 500);
  await page.waitForFunction(() => !!document.body.dataset.glasnostView && !!document.body.dataset.glasnostTick16);
  const { glasnostStart, glasnostTick16 } = await page.evaluate(() => ({ ...document.body.dataset }));
  assert.match(glasnostStart, /^[0-9a-f]{64}$/);
  assert.match(glasnostTick16, /^[0-9a-f]{64}$/);
  return [glasnostStart, glasnostTick16];
}
async function play(name, preview) {
  await click(723, 500);
  await page.waitForFunction(() => !!document.body.dataset.glasnostView && !!document.body.dataset.glasnostTick16);
  const { glasnostMap: map, glasnostStart: start, glasnostTick16: tick16 } =
    await page.evaluate(() => ({ ...document.body.dataset }));
  assert.match(map, /^map-[0-9a-f]{16}$/);
  if (preview) assert.equal(map, preview);
  for (const [phase, hash] of [["start", start], ["tick 16", tick16]]) {
    assert.match(hash, /^[0-9a-f]{64}$/);
    const seed = values.gameplay ? "Second Wind seed 193" : duel ? "Frost vs Ember seed 193" : "seed 193";
    const result = [seed, map, phase, hash].join(" ");
    console.log(result);
    if (native !== null) assert.ok(native.includes(result), "Missing native result for " + result);
  }
  await shot(name);
  await leave();
  await waitMod("active");
  // On SwiftShader the menu probe can be ready long before Chromium
  // finishes drawing the queued match frames. Allow the capture to catch
  // up after either map, keeping the 30-second limit on game interactions.
  await shot(preview ? "returned-generated" : "returned", 120_000);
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
  await shot("base");
  const input = page.locator("#glasnost-mod");
  // The last keyboard stop on the web is Load mod.
  await page.keyboard.press("ArrowUp");
  await frames();
  await pick(() => page.keyboard.press("Enter"));
  await input.dispatchEvent("cancel");
  assert.equal(await page.evaluate(() => document.activeElement.tagName), "CANVAS");
  const broken = { name: "sample.zip", mimeType: "application/zip",
    buffer: values.gameplay ? invalidScript() : Buffer.from("broken") };
  await (await pick()).setFiles(broken);
  await waitMod(values.gameplay ? "rejected-lua" : "rejected");
  assert.equal(await input.inputValue(), "");
  await shot("rejected");
  // Rejecting a script must leave a playable, unmodified game. Compare
  // that game with the one after removing the valid package below.
  let afterRejection;
  if (values.gameplay) {
    afterRejection = await baseGame();
    await leave();
  }
  await (await pick()).setFiles(path.resolve(values.mod));
  await waitMod("active");
  assert.equal(await input.inputValue(), "");
  await shot("mod");
  await click(480, 272);
  await page.waitForFunction(() => document.body.dataset.glasnostMap === "setup");
  if (duel) {
    // Frost and Ember. Move right from Random, once for Frost, twice for Ember.
    await click(366, 150);
    await click(366, 168);
    await click(366, 168);
  }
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
  // Suppress synthetic mouse clicks after using the touchscreen.
  touch = true;
  await click(480, 400);
  await waitMod("base");
  await shot("restored");
  await (await pick(() => page.touchscreen.tap(480, 400))).setFiles(path.resolve(values.mod));
  await waitMod("active");
  await click(480, 400);
  await waitMod("base");
  const restored = await baseGame();
  if (afterRejection) assert.deepEqual(restored, afterRejection);
  await shot("base-game");
  assert.equal(choosers, 4);
  assert.deepEqual(errors, []);
  console.log("Loaded, played, removed and played the base game.");
} catch (e) {
  await shot("failure").catch((error) => console.error("Could not capture failure", error));
  console.error("Last state", await page.evaluate(() => ({ ...document.body.dataset })), errors);
  throw e;
} finally {
  await browser.close();
}
