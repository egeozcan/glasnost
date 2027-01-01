// Issue #635. The WebGL2 smoke lane and standalone command both use the same
// two synthetic skirmishes. A generated Free Pack or site can also exercise
// the original import, comparison and removal flow on its own first map.
// node web-tests/cosmetics-webgl2.mjs [--free-pack DIR | --site] [--browser chromium|firefox|webkit] [--out DIR] [--headed]

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import { chromium, firefox, webkit } from "playwright";
import { cosmeticInstall, cosmeticSuite } from "./mod-fixture.mjs";

async function mountSynthetic(page) {
  // Avoid the Firefox directory-upload protocol race. The game reads top-level
  // File names when webkitRelativePath is empty (crates/app/src/files.rs).
  const files = Object.entries(cosmeticInstall()).map(([name, bytes]) => [name, bytes.toString("base64")]);
  await page.locator("#glasnost-folder").evaluate((input, files) => {
    const data = new DataTransfer();
    for (const [name, encoded] of files) {
      data.items.add(new File([Uint8Array.from(atob(encoded), c => c.charCodeAt(0))], name));
    }
    input.files = data.files;
    input.dispatchEvent(new Event("change"));
  }, files);
}

// Run inside the test page. The skirmish pacer takes at most one tick per
// update (S-0201 claim 17). Freeze its clock on the presented frame before
// the next update, leaving browser compositing and Playwright timers live.
function watchMatch({ synthetic, active }) {
  const ticks = synthetic ? [2, 16] : [16];
  const now = performance.now.bind(performance);
  let held, offset = 0;
  Object.defineProperty(performance, "now", { configurable: true, value: () => held ?? now() - offset });
  const result = window.cosmetics = { captured: null, cpu: false, styled: false, terrain: false };
  const observer = new MutationObserver(() => {
    if (!document.body.dataset.glasnostBattlefield) return;
    const frame = JSON.parse(document.body.dataset.glasnostBattlefield);
    if (!frame.gpu) result.cpu = true;
    if (result.captured === null && frame.tick >= ticks[0]) {
      ticks.shift();
      held = performance.now();
      result.captured = frame;
    }
  });
  observer.observe(document.body, { attributes: true, attributeFilter: ["data-glasnost-battlefield"] });

  const gl = WebGL2RenderingContext.prototype;
  const upload = gl.bufferSubData;
  if (synthetic && active) {
    document.body.dataset.glasnostProbeTier = "1";
    // Inspect the actual 80-byte map_gpu::Instance uploads. The shader's
    // styled bit only changes protected pixels under total shroud, so a
    // brightly lit tint alone could never catch a dropped bit. Check the
    // resident asset scale on the direct-colour terrain instances too.
    gl.bufferSubData = function (target, dst, src, start = 0, count = 0) {
      const unit = src.BYTES_PER_ELEMENT ?? 1;
      const length = count ? count * unit : src.byteLength - start * unit;
      if (length % 80 === 0 && ArrayBuffer.isView(src)) {
        const words = new DataView(src.buffer, src.byteOffset + start * unit, length);
        for (let at = 0; at < length; at += 80) {
          const flags = words.getUint32(at + 44, true); // depth.w
          const paint = words.getUint32(at + 52, true); // paint.y
          const mode = (paint >>> 7) & 7;
          if (mode === 1 && (flags >>> 8) === 0xc800f8 && (flags & 32)) result.styled = true;
          const tile = (flags & 3) === 0;
          const residentScale = 1 + ((flags >>> 3) & 3);
          if (tile && mode === 7 && (paint & 32) && residentScale === 1) result.terrain = true;
        }
      }
      return upload.apply(this, arguments);
    };
  }
  window.resumeMatch = () => {
    offset = now() - held;
    held = undefined;
    result.captured = null;
    if (!ticks.length) {
      observer.disconnect();
      Object.defineProperty(performance, "now", { configurable: true, value: now });
      delete document.body.dataset.glasnostProbeTier;
      gl.bufferSubData = upload;
    }
  };
}

// Compare the interiors of the synthetic shapes, avoiding rasterisation
// edges. Offsets from the first scout's anchor in the fixed camera (S-0101
// F1). The second scout is 6 cells away, or (+180,+90) in map pixels.
// The seeded first beacon starts at (+120,-60). Its square rises clear of
// its footprint at tick 16. The shadow control lies outside that footprint.
const targets = {
  ground: [-180, -80], lit: [-30, 15], dim: [-37, 19], body: [0, -5], tipLow: [0, -22],
  tipHigh: [0, -42], vane: [21, -21], overlay: [0, -72],
  beaconLow: [120, -63], beaconHigh: [120, -88], shadow: [120, -58], control: [152, -58],
  spark: [48, 0], decal: [-48, 0], beam: [90, 45],
};

async function battlefield(page, frame, output) {
  const [x, y, width, height] = frame.rect;
  const png = await page.screenshot({ clip: { x, y, width, height }, path: output });
  return page.evaluate(async ({ image, targets }) => {
    const bitmap = new Image();
    bitmap.src = "data:image/png;base64," + image;
    await bitmap.decode();
    const canvas = document.createElement("canvas");
    canvas.width = bitmap.width;
    canvas.height = bitmap.height;
    const ctx = canvas.getContext("2d");
    ctx.drawImage(bitmap, 0, 0);
    const x = Math.floor(bitmap.width / 2), y = Math.floor(bitmap.height / 2);
    const samples = {};
    for (const [name, [dx, dy]] of Object.entries(targets)) {
      samples[name] = Array.from(ctx.getImageData(x + dx, y + dy, 1, 1).data.slice(0, 3));
    }
    return samples;
  }, { image: png.toString("base64"), targets });
}

// S-0104 claims 8, 11 and 15. The default ground bias leaves 950 per
// mille. The shroud fixture sets alpha independently of the field light.
// Non-emissive terrain mixes the fog colour in proportion to missing light,
// before RGB565 truncation and bit replication for the displayed channels.
function dimTerrain(brightness) {
  const alpha = 64, rho = Math.floor(brightness * 261 / 2048);
  const fog = [36, 52, 88], weight = Math.round(Math.round(0.45 * 255) * (127 - alpha) / 127);
  assert.ok(weight > 0);
  const graded = [160, 128 * 0.75, 96 * 0.5].map(v => Math.floor(v * alpha * rho / (127 * 127)));
  const rgb565 = (v, i) => i === 1 ? (v & 252) | (v >> 6) : (v & 248) | (v >> 5);
  const expected = graded.map((v, i) => Math.round((v * (255 - weight) + fog[i] * weight) / 255)).map(rgb565);
  assert.ok(expected.some((v, i) => Math.abs(v - rgb565(graded[i], i)) > 2), "fog must survive quantisation");
  return expected;
}

function checkPixels(stock, custom) {
  const early = custom[2], late = custom[16];
  // Fixed RGB565 references, independent of the app's compositor. The
  // 160/128/96 tile has a 1/.75/.5 grade. The adjacent cell gains 240
  // per mille after impact (S-0525 F1/F7, S-0104 claims 11 and 15).
  const amber = [156, 89, 41], pink = [255, 0, 206];
  function expect(actual, expected, what) {
    assert.ok(actual.every((v, i) => Math.abs(v - expected[i]) <= 2),
      `${what}: expected ${expected}, got ${actual}`);
  }
  expect(stock[2].lit, [82, 81, 82], "stock terrain before impact");
  expect(stock[16].lit, [99, 101, 99], "stock terrain after impact");
  expect(early.lit, amber, "graded terrain before impact");
  expect(late.lit, [189, 113, 57], "relit graded terrain");
  expect(stock[2].dim, [41, 40, 41], "dim cover before impact");
  expect(stock[16].dim, [49, 48, 49], "relit dim cover");
  expect(early.dim, dimTerrain(950), "biome fog on dim terrain");
  expect(late.dim, dimTerrain(950 + 240), "biome fog after relight");
  expect(late.ground, amber, "terrain outside the field");
  expect(early.body, pink, "status tint");
  expect(late.body, pink, "fixed root joint");
  expect(early.tipLow, pink, "tip joint at tick 2");
  expect(early.tipHigh, amber, "empty space above the tip at tick 2");
  expect(late.tipHigh, pink, "raised tip joint at tick 16");
  expect(late.tipLow, [181, 109, 49], "vacated tip position");
  expect(early.vane, amber, "vane destination before translation");
  expect(late.vane, pink, "translated unskinned node");
  const cyan = [82, 223, 239];
  expect(early.beaconLow, cyan, "transform-only GLB at tick 2");
  expect(early.beaconHigh, amber, "empty beacon destination at tick 2");
  expect(late.beaconHigh, cyan, "raised transform-only GLB at tick 16");
  expect(late.control, amber, "unshadowed ground beside beacon");
  // S-0102 claim 26, F7. The exposed shadow halves each destination channel.
  expect(late.shadow, amber.map(v => Math.floor(v / 2)), "shadow below raised beacon");
  expect(late.overlay, [0, 255, 33], "status overlay");
  expect(early.beam, [16, 207, 214], "two overlapping alpha beams");
  expect(early.spark, [156, 89, 247], "additive sprite particle");
  expect(early.decal, [156, 190, 41], "additive ground decal");
  expect(late.decal, [181, 251, 49], "relit ground decal");
}

export async function checkCosmetics(browser, {
  url, outDir, timeoutMs = 60_000, freePack, site = false, root,
}) {
  const synthetic = !freePack && !site;
  const page = await browser.newPage({ viewport: { width: 960, height: 600 }, deviceScaleFactor: 1 });
  page.setDefaultTimeout(timeoutMs);
  const errors = [];
  page.on("pageerror", e => errors.push(e.message));
  page.on("console", m => {
    if (/battlefield is drawn on the CPU/i.test(m.text()) ||
        (m.type() === "error" && /shader|wgsl|glsl|validation error|uniform|panic/i.test(m.text()))) {
      errors.push(m.text());
    }
  });
  if (outDir) fs.mkdirSync(outDir, { recursive: true });
  const file = name => outDir && path.join(outDir, `cosmetics-${name}.png`);
  const frames = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const click = async (x, y) => {
    await page.mouse.click(x, y);
    await frames();
  };
  const wait = async (key, value) => {
    await page.waitForFunction(([k, v]) => document.body.dataset[k] === v, [key, value]);
    await frames();
  };
  async function match(active) {
    const name = active ? "active" : "base";
    await click(480, 272);
    await wait("glasnostMap", "setup");
    await page.evaluate(watchMatch, { synthetic, active });
    await click(723, 500);
    const pixels = {};
    let last;
    for (const tick of synthetic ? [2, 16] : [16]) {
      await page.waitForFunction(() => window.cosmetics.captured !== null);
      const { captured, cpu, styled, terrain } = await page.evaluate(() => window.cosmetics);
      assert.equal(captured.tick, tick, "missed requested presentation tick");
      assert.ok(captured.gpu && !cpu, "battlefield fell back to the CPU");
      assert.equal(captured.quality, "low");
      if (synthetic && active) {
        assert.equal(captured.tier, 1, "expected reduced residency");
        assert.ok(terrain, "missing 1x direct-colour terrain upload");
        assert.ok(styled, "missing styled model upload");
      }
      pixels[tick] = await battlefield(page, captured, file(`${name}-${tick}`));
      last = captured;
      if (tick !== 16) await page.evaluate(() => window.resumeMatch());
    }
    const data = await page.evaluate(() => ({ ...document.body.dataset }));
    await page.evaluate(() => window.resumeMatch());
    assert.equal(data.glasnostBackend, "WebGL2");
    assert.equal(data.glasnostRenderScale, "1");
    assert.match(last.map, /^map-[0-9a-f]{16}$/);
    const identity = { map: last.map, rect: last.rect, view: data.glasnostView };
    for (const key of ["glasnostRules", "glasnostStart", "glasnostTick16", "glasnostReplay16"]) {
      assert.match(data[key], /^[0-9a-f]{64}$/, key);
      identity[key] = data[key];
    }
    await page.keyboard.press("Escape");
    await page.waitForFunction(() => JSON.parse(document.body.dataset.glasnostFiles).state === "options");
    await click(480, 345);
    await wait("glasnostView", "");
    return { identity, pixels };
  }

  try {
    if (root) {
      await page.route("**/*", route => {
        const request = new URL(route.request().url());
        const rel = request.pathname.endsWith("/") ? request.pathname + "index.html" : request.pathname;
        const local = path.resolve(root, "." + rel);
        if (request.hostname !== "127.0.0.1" || !local.startsWith(root) || route.request().method() !== "GET") {
          errors.push(`unexpected request: ${request}`);
          return route.abort();
        }
        return fs.statSync(local, { throwIfNoEntry: false })?.isFile()
          ? route.fulfill({ path: local }) : route.fulfill({ status: 404 });
      });
    }
    // Date.now supplies host_seed. The paced tick clock is performance.now.
    await page.clock.setFixedTime(new Date(400 * 2 ** 32 + 193));
    await page.addInitScript(() => {
      localStorage.setItem("glasnost.settings", "version=2\nscale=100\ndisplay=1\nvfx_quality=low\n");
    });
    await page.goto(url);
    await wait("glasnostStatus", "presented");
    if (synthetic) await mountSynthetic(page);
    else if (freePack) await page.locator("#glasnost-folder").setInputFiles(path.resolve(freePack));
    if (site) await page.locator("#loader").waitFor({ state: "hidden" });
    await wait("glasnostMod", "base");
    assert.match(await page.getAttribute("body", "data-glasnost-mount"), /^mounted:/);
    const base = await match(false);
    // Enable interception before entering Mods. Starting it on the Add ZIP
    // click can race Chromium on busy runners, as in browser-rooms.mjs.
    let choosers = 0;
    page.on("filechooser", () => choosers++);
    await click(480, 400);
    await wait("glasnostMods", "draft/0/0/0");
    const [chooser] = await Promise.all([page.waitForEvent("filechooser"), click(175, 60)]);
    assert.equal(await chooser.element().getAttribute("id"), "glasnost-mod");
    await chooser.setFiles(cosmeticSuite(synthetic ? "SCOUT" : "MESKIFF"));
    await wait("glasnostMods", "draft/0/1/1");
    await click(780, 570);
    await wait("glasnostMods", "closed/1");
    await wait("glasnostMod", "active");
    const custom = await match(true);
    assert.deepEqual(custom.identity, base.identity, "cosmetics changed simulation, replay or viewport");
    if (synthetic) checkPixels(base.pixels, custom.pixels);
    else assert.notDeepEqual(custom.pixels[16], base.pixels[16], "unchanged battlefield");
    await click(480, 400);
    await wait("glasnostMods", "draft/1/1/1");
    await click(831, 170);
    await wait("glasnostMods", "draft/1/0/0");
    await click(780, 570);
    await wait("glasnostMods", "closed/0");
    await wait("glasnostMod", "base");
    assert.equal(choosers, 1, "one picker for Add ZIP");
    assert.deepEqual(errors, []);
    console.log(`WebGL2 cosmetics passed on ${base.identity.map}, matching state and replay hashes`);
  } catch (error) {
    if (outDir) await page.screenshot({ path: file("failure") }).catch(() => {});
    console.error("Cosmetics state", await page.evaluate(() => ({ ...document.body.dataset })).catch(() => null), errors);
    throw error;
  } finally {
    await page.close();
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { values } = parseArgs({ options: {
    "free-pack": { type: "string" }, site: { type: "boolean" }, out: { type: "string" },
    browser: { type: "string", default: "chromium" }, headed: { type: "boolean" },
  } });
  const engines = { chromium, firefox, webkit };
  assert.ok(Object.hasOwn(engines, values.browser), "Choose chromium, firefox or webkit");
  const options = {
    chromium: { args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"] },
    firefox: { firefoxUserPrefs: { "webgl.force-enabled": true } },
    webkit: {},
  };
  const browser = await engines[values.browser].launch({ headless: !values.headed, ...options[values.browser] });
  try {
    await checkCosmetics(browser, {
      url: `http://127.0.0.1${values.site ? "/play/" : "/"}?mode=game&backend=webgl2&probe=1`,
      root: fileURLToPath(new URL(values.site ? "../dist/site/" : "../dist/web/", import.meta.url)),
      site: values.site, freePack: values["free-pack"], outDir: values.out,
    });
  } finally {
    await browser.close();
  }
}
