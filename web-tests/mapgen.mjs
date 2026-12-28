// Exercise a local Free Pack build. Run cargo xtask web --release, then
// node web-tests/mapgen.mjs --free-pack DIR [--browser chromium|firefox] [--out DIR] [--expect map-...]
// The optional id comes from the native preview_to_match check.
import assert from "node:assert/strict";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { chromium, firefox } from "playwright";

const { values } = parseArgs({
  options: {
    "free-pack": { type: "string" },
    browser: { type: "string", default: "chromium" },
    out: { type: "string" },
    expect: { type: "string" },
  },
});
if (!values["free-pack"]) throw new Error("Pass --free-pack DIR");
const dist = fileURLToPath(new URL("../dist/web/", import.meta.url));
const types = { ".html": "text/html", ".js": "text/javascript", ".wasm": "application/wasm" };
const server = http.createServer((req, res) => {
  const name = new URL(req.url, "http://localhost").pathname;
  const file = path.resolve(dist, "." + (name === "/" ? "/index.html" : name));
  if (!file.startsWith(dist) || !fs.statSync(file, { throwIfNoEntry: false })?.isFile()) {
    res.writeHead(404).end();
    return;
  }
  res.writeHead(200, { "Content-Type": types[path.extname(file)] ?? "application/octet-stream" });
  fs.createReadStream(file).pipe(res);
});
assert.ok(["chromium", "firefox"].includes(values.browser));
const browser =
  values.browser === "firefox"
    ? await firefox.launch({ firefoxUserPrefs: { "webgl.force-enabled": true } })
    : await chromium.launch({
        args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"],
      });
try {
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const page = await browser.newPage({ viewport: { width: 960, height: 600 }, hasTouch: true });
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.setDefaultTimeout(60_000);
  async function shot(name) {
    if (!values.out) return;
    fs.mkdirSync(values.out, { recursive: true });
    await page.screenshot({ path: path.join(values.out, "web-" + name + ".png") });
  }
  const state = () => page.evaluate(() => document.body.dataset.glasnostMap);
  const wait = (s) => page.waitForFunction((s) => document.body.dataset.glasnostMap === s, s);
  const frames = () =>
    page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
  const click = async (x, y) => {
    await page.mouse.click(x, y);
    await frames();
  };
  const draft = async (label, action) => {
    await page.evaluate(() => {
      const t = performance.now();
      const p = (window.measureMap = { t, last: t, frames: 0, longest: 0 });
      const observer = new MutationObserver(() => {
        if (document.body.dataset.glasnostMap === "generating") p.start = performance.now();
        else if (p.start) {
          p.done = performance.now();
          observer.disconnect();
        }
      });
      observer.observe(document.body, { attributes: true, attributeFilter: ["data-glasnost-map"] });
      function sample() {
        const now = performance.now();
        p.longest = Math.max(p.longest, now - p.last);
        p.last = now;
        if (document.body.dataset.glasnostMap === "generating") p.frames++;
        if (!p.done) requestAnimationFrame(sample);
      }
      requestAnimationFrame(sample);
    });
    await action();
    await page.waitForFunction(() => window.measureMap.done);
    await frames();
    const p = await page.evaluate(() => window.measureMap);
    console.log(
      label,
      Math.round(p.done - p.start),
      "ms, longest frame",
      Math.round(p.longest),
      "ms,",
      p.frames,
      "loading frames",
    );
    assert.ok(p.frames >= 1, "loading state was never presented");
    const id = await state();
    assert.match(id, /^map-[0-9a-f]{16}$/);
    return id;
  };

  try {
    await page.goto(`http://127.0.0.1:${server.address().port}/?mode=game&backend=webgl2&probe=1`);
    await page.waitForFunction(() => document.body.dataset.glasnostStatus === "presented");
    await page.locator("#glasnost-folder").setInputFiles(path.resolve(values["free-pack"]));
    await page.waitForFunction(() => document.body.dataset.glasnostMount);
    await page.locator("canvas").focus();
    await page.keyboard.press("Enter");
    await page.keyboard.press("Enter");
    await wait("setup");
    await click(735, 111);
    await wait("picker");
    await draft("First preview", () => page.mouse.click(609, 500));
    await shot("generator");
    // Tidal Loom, eight starts, 104 x 104.
    await click(338, 219);
    await wait("edited");
    await click(338, 262);
    await click(338, 305);
    await draft("Cold Snow, large", () => page.mouse.click(684, 495));
    await shot("snow");
    await click(338, 305);
    await wait("edited");
    const preview = await draft("Large preview", () => page.mouse.click(684, 495));
    if (values.expect) assert.equal(preview, values.expect);
    console.log("Tidal Loom, seed 42", preview);
    await shot("eight");
    // Cycle through all four real Lua programs with the other inputs fixed.
    const ids = new Set([preview]);
    for (const design of ["Wild Bloom", "Switchyard", "Shatter Sea"]) {
      await click(338, 172);
      await wait("edited");
      const next = await draft(design, () => page.mouse.click(684, 495));
      assert.ok(!ids.has(next), design + " repeated another design");
      ids.add(next);
      await shot(design.toLowerCase().replace(" ", "-"));
    }
    await click(338, 172);
    await wait("edited");
    const roll = () => page.mouse.click(205, 404);
    assert.notEqual(await draft("Reroll", roll), preview);

    // Touch opens the numeric keyboard. Enter previews the typed seed.
    await page.touchscreen.tap(188, 356);
    const input = page.locator("#glasnost-text");
    await page.waitForFunction(() => document.activeElement?.id === "glasnost-text");
    assert.equal(await input.getAttribute("inputmode"), "numeric");
    assert.equal(await input.getAttribute("maxlength"), "10");
    await input.fill("42");
    await wait("edited");
    assert.equal(await draft("Typed seed", () => input.press("Enter")), preview);
    await shot("repeated");
    await page.touchscreen.tap(831, 492);
    await wait("setup");
    await frames();
    await shot("setup");
    await page.touchscreen.tap(723, 500);
    await page.waitForFunction(() => !!document.body.dataset.glasnostView);
    assert.equal(await state(), preview);
    await shot("play");
    assert.deepEqual(errors, []);
    console.log("Playing exactly the previewed map");
  } catch (e) {
    await shot("failure");
    console.error("Last map state", await state(), errors);
    throw e;
  }
} finally {
  await browser.close();
  server.close();
}
