// After cargo xtask site, exercise the actual browser upload and download
// paths. For cargo xtask web --release, pass --free-pack target/free-pack.
// All input is made by this project and all requests stay local.
import assert from "node:assert/strict";
import fs from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { chromium } from "playwright";

const { values } = parseArgs({
  options: { "free-pack": { type: "string" }, out: { type: "string" }, long: { type: "string" } },
});
const site = !values["free-pack"];
const root = fileURLToPath(new URL(site ? "../dist/site/" : "../dist/web/", import.meta.url));
const mod = fileURLToPath(new URL("../site/mods/Signal-Reach.zip", import.meta.url));
const browser = await chromium.launch({ args: [
  "--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist",
  "--enable-precise-memory-info",
] });
const errors = [];
let page, inspector;
async function fresh() {
  await page?.close();
  page = await browser.newPage({ viewport: { width: 960, height: 600 }, hasTouch: true });
  inspector = await page.context().newCDPSession(page);
  page.on("pageerror", e => errors.push(e.message));
  page.setDefaultTimeout(30_000);
  await page.route("**/*", async route => {
    const url = new URL(route.request().url());
    const rel = url.pathname.endsWith("/") ? url.pathname + "index.html" : url.pathname;
    const file = path.resolve(root, "." + rel);
    if (url.hostname !== "127.0.0.1" || !file.startsWith(root) || route.request().method() !== "GET") {
      errors.push("unexpected request");
      return route.abort();
    }
    const stat = await fs.stat(file).catch(() => null);
    return stat?.isFile() ? route.fulfill({ path: file }) : route.fulfill({ status: 404 });
  });
  await page.clock.setFixedTime(new Date(400 * 2 ** 32 + 193));
  await page.goto("http://127.0.0.1" + (site ? "/play/" : "/") + "?mode=game&backend=webgl2&probe=1");
  await page.waitForFunction(() => document.body.dataset.glasnostStatus === "presented", null, {timeout: 180_000});
  if (site) await page.locator("#loader").waitFor({ state: "hidden" });
  else await page.locator("#glasnost-folder").setInputFiles(path.resolve(values["free-pack"]));
  await page.waitForFunction(() => document.body.dataset.glasnostMod === "base");
  await page.locator("canvas").focus();
  await page.evaluate(() => {
    window.samples = [];
    function measure(t) {
      window.samples.push(t);
      requestAnimationFrame(measure);
    }
    requestAnimationFrame(measure);
  });
  await frames();
}
const frames = () => page.evaluate(() => new Promise(resolve =>
  requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
const info = () => page.evaluate(() => JSON.parse(document.body.dataset.glasnostFiles));
const click = async (x,y) => { await page.mouse.click(x,y); await frames(); };
const key = async k => { await page.keyboard.press(k); await frames(); };
async function button(label, tap = false) {
  const snapshot = await info();
  const point = snapshot.buttons[label];
  assert.ok(point, label + " missing " + JSON.stringify(snapshot));
  if (tap) { await page.touchscreen.tap(...point); await frames(); }
  else await click(...point);
}
async function wait(state, fields = {}, options) {
  await page.waitForFunction(expected => {
    const data = JSON.parse(document.body.dataset.glasnostFiles);
    return Object.entries(expected).every(([k,v]) => data[k] === v);
  }, { state, ...fields }, options);
  await frames();
}
async function shot(name) {
  if (!values.out) return;
  await fs.mkdir(values.out, { recursive: true });
  await page.screenshot({ path: path.join(values.out, name + ".png") });
}
async function measured(action, run) {
  const start = await page.evaluate(() => {
    window.samples.length = 0;
    return performance.now();
  });
  const result = await run();
  await frames();
  const usage = await inspector.send("Runtime.getHeapUsage");
  console.log(action, Math.round((usage.usedSize + usage.backingStorageSize)/1048576), "MiB JS and backing stores,", Math.round((await info()).wasmBytes/1048576), "MiB wasm", await page.evaluate(start => {
    const gaps = window.samples.map((t,i) => t - (i ? window.samples[i-1] : start));
    return { ms: Math.round(performance.now()-start), frames: gaps.length,
      worstGap: Math.round(Math.max(0,...gaps)) };
  },start));
  return result;
}
async function picker(id,action) {
  const [dialog] = await Promise.all([page.waitForEvent("filechooser"),action()]);
  assert.equal(await dialog.element().getAttribute("id"), id);
  assert(!dialog.isMultiple());
  return dialog;
}
// Live matches can hide the pointer in the first few ticks. Replays
// stay on the opening until asked to play, so the pointer and camera
// must be usable without advancing the simulation.
async function openingControls() {
  await page.mouse.move(...(await info()).buttons.Play);
  await frames();
  assert.notEqual(await page.locator("canvas").evaluate(el => getComputedStyle(el).cursor), "none");
  const centre = await page.evaluate(() => document.body.dataset.glasnostView);
  await page.mouse.move(350,240);
  await page.mouse.wheel(-123,-70);
  await page.waitForFunction(old => document.body.dataset.glasnostView !== old, centre);
  await frames();
  const beforeDrag = await page.evaluate(() => document.body.dataset.glasnostView);
  await page.mouse.down({button:"right"});
  await page.mouse.move(391,264,{steps:4});
  await page.waitForFunction(old => document.body.dataset.glasnostView !== old, beforeDrag);
  await page.mouse.up({button:"right"});
  await frames();
  await shot("dragged");
  assert.equal((await info()).tick, 0);
}
async function read(file, expected = "review") {
  const chooser = await picker("glasnost-match",() => button("Open"));
  await chooser.setFiles(file);
  await wait(expected);
  assert.equal(await page.locator("#glasnost-match").inputValue(), "");
}
async function download(action, ext, state="files", tap=false) {
  const [result] = await Promise.all([page.waitForEvent("download"),button(action,tap)]);
  const name = result.suggestedFilename();
  assert.ok(name.endsWith("." + ext), name);
  const buffer = await fs.readFile(await result.path());
  assert.equal(buffer.subarray(0,8).toString(),"GLASMCH\0");
  const manifest = JSON.parse(buffer.subarray(44,44+buffer.readUInt32LE(8)));
  if (values.out) await result.saveAs(path.join(values.out, name));
  console.log(name, buffer.length, "bytes", manifest.parts.map(p=>p.kind).join(" "));
  // Playwright can miss its frame callback after a download while the game keeps rendering.
  await wait(state, {}, { polling: 50 });
  return { file: { name, buffer, mimeType:"application/octet-stream" }, ...manifest };
}

// Optional files written by the native release probe. This also checks
// interoperability of the native and WebAssembly engines. Time the input
// separately from opening the picker. No time-based pass/fail thresholds.
async function longMatch(dir) {
  async function pick(kind) {
    await fresh();
    await key("ArrowUp");
    await key("Enter");
    await wait("files");
    const dialog = await measured("file dialog", () => picker("glasnost-match",() => button("Open")));
    await measured("read " + kind, async () => {
      await dialog.setFiles(path.resolve(dir,"long." + kind));
      await wait("review");
    });
  }
  await pick("gsave");
  await measured("load saved match", async () => {
    await button("Load");
    await wait("options",{ mods:2 });
  });
  const saved = (await info()).tick;
  await click(480,371);
  await wait("files");
  await button("Include");
  await wait("files", { include:true });
  await measured("save long match",() => download("Save","gsave"));
  await pick("greplay");
  await measured("open long replay", async () => {
    await button("Watch");
    await wait("paused",{ tick:0 });
  });
  const end = (await info()).end;
  assert.ok(end > saved);
  const jump = async (k, tick) => {
    await page.keyboard.press(k);
    await wait("paused",{tick});
  };
  await measured("forward to end",() => jump("PageDown",end));
  assert.ok((await info()).verified);
  const { Timeline:[x,y] } = (await info()).buttons;
  const scrub = async () => {
    await page.mouse.click(Math.round(x*0.81),y);
    await page.waitForFunction(mid => {
      const current = JSON.parse(document.body.dataset.glasnostFiles);
      return current.state === "paused" && current.tick > 0 && current.tick < mid;
    },saved);
  };
  await measured("back across save",scrub);
  const early = (await info()).tick;
  await shot("long-replay");
  for (let i=0;i<3;i++) {
    await measured("later",() => jump("PageDown",end));
    await measured("earlier",scrub);
    assert.equal((await info()).tick,early);
    await measured("forward a tick",() => jump("d",early+1));
    await measured("back a tick",() => jump("a",early));
  }
}

try {
  await fresh();
  // Start listening for the first file dialog before entering Mods.
  // Choose Add ZIP with the keyboard, as in the mod manager test.
  const pickerMod = await picker("glasnost-mod", async () => {
    await click(480,400);
    await page.waitForFunction(() => document.body.dataset.glasnostMods === "draft/0/0/0");
    await frames();
    await key("ArrowDown");
    await key("Enter");
  });
  await pickerMod.setFiles(mod);
  await page.waitForFunction(() => document.body.dataset.glasnostMods === "draft/0/1/1");
  await frames();
  await click(780,570);
  await page.waitForFunction(() => document.body.dataset.glasnostMod === "active");
  await page.waitForFunction(() => document.body.dataset.glasnostMods === "closed/1");
  await frames();
  await click(480,272);
  await page.waitForFunction(() => document.body.dataset.glasnostMap === "setup");
  await measured("start new map", async () => {
    await click(723,500);
    await page.waitForFunction(() => JSON.parse(document.body.dataset.glasnostFiles).tick >= 1);
  });
  await page.waitForFunction(() => JSON.parse(document.body.dataset.glasnostFiles).tick >= 100);
  await key("Escape");
  await wait("options");
  await click(480,371);
  await wait("files", { mods:1, include:false });
  const tick = (await info()).tick;
  assert.ok(tick >= 100);
  const reference = await download("Save","gsave");
  assert(!reference.parts.some(p=>p.kind === "zip"));
  await button("Include");
  await wait("files", { include:true });
  await shot("save");
  await measured("idle (12 frames)", async () => {
    for(let i=0;i<6;i++) await frames();
  });
  const save = await measured("save with ZIP",() => download("Save","gsave"));
  const replay = await measured("replay with ZIP",() => download("Export","greplay"));
  for (const data of [save,replay]) {
    assert.equal(data.core.journal.ticks,tick);
    assert.equal(data.core.mods.length,1);
    assert.equal(data.parts.filter(p=>p.kind === "zip").length,1);
    assert.equal(data.core.hash, reference.core.hash);
  }

  await fresh();
  await key("ArrowUp");
  await key("Enter");
  await wait("files");
  await picker("glasnost-match",() => button("Open"));
  await page.locator("#glasnost-match").dispatchEvent("cancel");
  await wait("files");
  await read({ name:"bad.gsave",buffer:Buffer.from("bad data"),mimeType:"application/octet-stream" },"error");
  await read(reference.file);
  assert((await info()).buttons.Locate);
  await shot("missing");
  const locate = await picker("glasnost-mod",() => button("Locate"));
  await locate.setFiles(mod);
  await wait("review");
  assert(!(await info()).buttons.Locate);
  await button("Back");
  await read(save.file);
  await shot("review");
  await measured("prepare and load",async () => {
    await button("Load");
    await wait("options", { tick, mods:1 });
  });
  await click(480,371);
  await wait("files");
  const after = await download("Save","gsave");
  assert.equal(after.core.hash,save.core.hash);
  // A temporary package belongs to the current game. Its exact bytes
  // are available to another load without a second import.
  assert(!after.parts.some(p=>p.kind === "zip"));
  await read(after.file);
  assert(!(await info()).buttons.Locate);
  await shot("reuse");
  await button("Back");
  await read(replay.file);
  await button("Watch");
  await wait("replace");
  await download("SaveFirst","gsave","saved");
  await shot("check-download");
  await button("Continue");
  await wait("paused", { tick:0,end:tick });
  await openingControls();
  await key("f");
  await wait("paused", { rate:3 });
  await key("Space");
  await wait("playing");
  await key("Space");
  await wait("paused");
  await measured("jump to end",async () => { await key("PageDown"); await wait("paused",{ tick,verified:true }); });
  await measured("scrub back",async () => {
    await button("Timeline");
    await page.waitForFunction(t => {
      const current = JSON.parse(document.body.dataset.glasnostFiles);
      return current.state === "paused" && Math.abs(current.tick - t/2) < 2;
    },tick);
  });
  const mid = (await info()).tick;
  await key("1");
  await key("b");
  await wait("paused",{ marks:1 });
  await shot("replay");
  await page.mouse.move(400, 300);
  await frames();
  await shot("playing-field");
  await key("d");
  await wait("paused",{ tick:mid+1 });
  await key("a");
  await wait("paused",{ tick:mid });
  await page.keyboard.down("ArrowRight");
  await key("h");
  await wait("help");
  await page.keyboard.up("ArrowRight");
  await shot("help");
  await key("Escape");
  await wait("paused");
  const stopped = await page.evaluate(() => document.body.dataset.glasnostView);
  for (let i=0;i<4;i++) await frames();
  assert.equal(await page.evaluate(() => document.body.dataset.glasnostView), stopped);
  await key("PageUp");
  await wait("paused",{ tick:0 });
  await openingControls();
  await key("m");
  await wait("paused",{ tick:mid });
  await page.setViewportSize({width:390,height:780});
  // The old layout also has More. Wait for the game to present the phone
  // layout before reading its tap target, then for the expanded controls.
  await page.waitForFunction(() => document.body.dataset.glasnostDisplay?.startsWith("390x780 "));
  await button("More",true);
  await page.waitForFunction(() => JSON.parse(document.body.dataset.glasnostFiles).buttons["Edge(false)"]);
  await shot("phone");
  await button("Edge(false)",true);
  await wait("paused",{tick:0});
  await button("Bookmark(true)",true);
  await wait("paused",{tick:mid});
  await button("Export",true);
  await wait("files");
  const marked = await download("Export","greplay","files",true);
  assert.deepEqual(marked.core.bookmarks,[mid]);
  assert.equal(marked.core.journal.ticks,tick);
  await button("Back",true);
  await wait("paused");
  await button("Leave",true);
  await wait("closed");
  await page.waitForFunction(() => document.body.dataset.glasnostMods === "closed/0");
  if (values.long) await longMatch(values.long);
  assert.deepEqual(errors,[]);
  console.log("Portable save, export, repair, resume, replay verification, keyboard and touch passed");
} catch (error) {
  console.error("Last state", await info().catch(()=>null), errors);
  await shot("failure");
  throw error;
} finally {
  await browser.close();
}
