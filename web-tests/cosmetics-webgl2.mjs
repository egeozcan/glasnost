// WebGL2 browser smoke test for Issue #635 client-only cosmetic shaders
// (64-byte ViewUniform biome_fog, TerrainGrade, StatusTint + STYLED_FLAG,
// Paint::Additive, and SpotKind::AlphaBlend).
//
// Run after `cargo xtask web --release` (with `--free-pack DIR`) or `cargo xtask site` (with `--site`):
//   node web-tests/cosmetics-webgl2.mjs --free-pack free-pack [--browser chromium|firefox|webkit] [--out DIR] [--headed]
//   node web-tests/cosmetics-webgl2.mjs --site [--browser chromium|firefox|webkit] [--out DIR] [--headed]
//
// Checks that enabling a purely synthetic client_only cosmetic ZIP:
//   1. Compiles and runs all WebGL2 shaders cleanly without page or shader errors;
//   2. Produces bit-for-bit identical start and tick-16 simulation hashes compared to stock;
//   3. Visually changes rendered WebGL2 battlefield pixels (custom biome + biome_fog + StatusTint);
//   4. Removes cleanly without leaving errors.

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { chromium, firefox, webkit } from "playwright";
import { cosmeticSuite } from "./mod-fixture.mjs";

const { values } = parseArgs({
  options: {
    "free-pack": { type: "string" },
    site: { type: "boolean" },
    out: { type: "string" },
    browser: { type: "string", default: "chromium" },
    headed: { type: "boolean" },
  },
});

if (!values.site && !values["free-pack"]) {
  throw new Error("Pass --free-pack DIR or --site");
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
const shaderErrors = [];
page.on("pageerror", (e) => errors.push(e.message));
page.on("console", (m) => {
  const text = m.text();
  if (/shader|wgsl|glsl|validation error|uniform|panic/i.test(text) && m.type() === "error") {
    shaderErrors.push(text);
  }
});
page.setDefaultTimeout(45_000);

const frames = () =>
  page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
const click = async (x, y) => {
  await page.mouse.click(x, y);
  await frames();
};
async function shot(name) {
  if (!values.out) return;
  fs.mkdirSync(values.out, { recursive: true });
  await page.screenshot({ path: path.join(values.out, `${name}.png`) });
}
async function waitMod(state) {
  await page.waitForFunction((s) => document.body.dataset.glasnostMod === s, state);
  await frames();
}
async function waitList(state) {
  await page.waitForFunction((s) => document.body.dataset.glasnostMods === s, state);
  await frames();
}
async function leave() {
  await page.keyboard.press("Escape");
  await frames();
  await click(480, 345);
  await page.waitForFunction(() => !document.body.dataset.glasnostView);
  await frames();
}
async function playSkirmish(label) {
  await click(480, 272);
  await page.waitForFunction(() => document.body.dataset.glasnostMap === "setup");
  await click(723, 500);
  await page.waitForFunction(() => !!document.body.dataset.glasnostView && !!document.body.dataset.glasnostTick16);
  await frames();
  const { glasnostMap: map, glasnostStart: start, glasnostTick16: tick16, glasnostBackend: backend } =
    await page.evaluate(() => ({ ...document.body.dataset }));
  assert.equal(backend, "WebGL2", `expected WebGL2 backend, got ${backend}`);
  assert.match(map, /^map-[0-9a-f]{16}$/);
  assert.match(start, /^[0-9a-f]{64}$/);
  assert.match(tick16, /^[0-9a-f]{64}$/);
  const png = await page.locator("canvas").screenshot();
  await shot(label);
  await leave();
  return { map, start, tick16, png };
}

try {
  await page.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    const rel = url.pathname.endsWith("/") ? url.pathname + "index.html" : url.pathname;
    const file = path.resolve(root, "." + rel);
    if (url.hostname !== "127.0.0.1" || !file.startsWith(root) || route.request().method() !== "GET") {
      errors.push(`unexpected request: ${route.request().url()}`);
      return route.abort();
    }
    return fs.statSync(file, { throwIfNoEntry: false })?.isFile()
      ? route.fulfill({ path: file })
      : route.fulfill({ status: 404 });
  });

  // Fixed clock so both skirmishes receive the exact same host_seed (193).
  await page.clock.setFixedTime(new Date(400 * 2 ** 32 + 193));
  const pathName = values.site ? "/play/" : "/";
  await page.goto(`http://127.0.0.1${pathName}?mode=game&backend=webgl2&probe=1`);
  await page.waitForFunction(() => document.body.dataset.glasnostStatus === "presented");
  if (!values.site) {
    await page.locator("#glasnost-folder").setInputFiles(path.resolve(values["free-pack"]));
  }
  await waitMod("base");
  if (values.site) await page.locator("#loader").waitFor({ state: "hidden" });

  // 1. Baseline skirmish with stock presentation.
  const base = await playSkirmish("cosmetics-base");
  await waitMod("base");

  // 2. Load synthetic client-only cosmetic ZIP (vfx.json + tilesets.json).
  await click(480, 400);
  await waitList("draft/0/0/0");
  const [chooser] = await Promise.all([page.waitForEvent("filechooser"), click(175, 60)]);
  await chooser.setFiles(cosmeticSuite());
  await waitList("draft/0/1/1");
  await click(780, 570);
  await waitList("closed/1");
  await waitMod("active");

  // 3. Re-run the exact same skirmish with custom biome, biome_fog, StatusTint & VFX active.
  await page.clock.setFixedTime(new Date(400 * 2 ** 32 + 193));
  const cosmetic = await playSkirmish("cosmetics-active");
  await waitMod("active");

  // Assert strict determinism isolation (zero simulation impact) AND visual change on WebGL2 canvas.
  assert.equal(cosmetic.map, base.map, "client-only cosmetic pack changed map id");
  assert.equal(cosmetic.start, base.start, "client-only cosmetic pack changed start state hash");
  assert.equal(cosmetic.tick16, base.tick16, "client-only cosmetic pack changed tick-16 state hash");
  assert.notEqual(
    Buffer.compare(base.png, cosmetic.png),
    0,
    "client-only cosmetic biome/VFX produced identical canvas pixels to stock",
  );

  // 4. Clean removal.
  await click(480, 400);
  await waitList("draft/1/1/1");
  await click(831, 170);
  await waitList("draft/1/0/0");
  await click(780, 570);
  await waitList("closed/0");
  await waitMod("base");

  assert.deepEqual(errors, [], `unexpected page errors: ${errors.join("; ")}`);
  assert.deepEqual(shaderErrors, [], `unexpected WebGL2 shader errors: ${shaderErrors.join("; ")}`);
  console.log(
    `WebGL2 cosmetics smoke passed: map=${base.map}, start=${base.start.slice(0, 12)}, tick16=${base.tick16.slice(0, 12)} (hashes identical, pixels distinct).`,
  );
} catch (e) {
  await shot("cosmetics-failure").catch(() => {});
  console.error("Last state", await page.evaluate(() => ({ ...document.body.dataset })), errors, shaderErrors);
  throw e;
} finally {
  await browser.close();
}
