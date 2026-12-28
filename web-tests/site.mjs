// The hosted site in a browser (docs/web.md, "Hosted site").
//
// Serves dist/site under a path, as a project site on GitHub Pages is, and
// checks in Chromium that:
//   - the page loads the free pack by itself and names no other game;
//   - Game folder shows its notice first: Cancel opens no folder dialog, and
//     Choose folder does and mounts the folder picked there (here the pack
//     without its music) in place of the pack;
//   - a second visit takes the whole pack from the browser's cache;
//   - the setup controls follow a resize and a skirmish starts,
//   - without WebGL the page says that the game cannot run.
//
// Usage: node site.mjs [--dist ../dist/site] [--out out] [--headed] [--executable PATH]
// Build first: cargo xtask site. Exit code 0 when every check passes. Writes
// <out>/site-*.png.

import http from "node:http";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { fileURLToPath } from "node:url";
import * as playwright from "playwright";

const here = path.dirname(fileURLToPath(import.meta.url));
const args = Object.fromEntries(
  process.argv.slice(2).reduce((acc, a, i, all) => {
    if (a.startsWith("--")) acc.push([a.slice(2), all[i + 1]?.startsWith("--") ? true : all[i + 1] ?? true]);
    return acc;
  }, []),
);
const dist = path.resolve(here, args.dist ?? "../dist/site");
const outDir = path.resolve(here, args.out ?? "out");
const base = "/project/";
const size = { width: 1280, height: 800 };

const types = { ".html": "text/html", ".js": "text/javascript", ".wasm": "application/wasm", ".json": "application/json" };
const requests = [];
const server = http.createServer((req, res) => {
  const pathname = decodeURIComponent(new URL(req.url, "http://x").pathname);
  const file = path.join(dist, pathname.slice(base.length) || "index.html");
  requests.push(pathname);
  if (!pathname.startsWith(base) || !file.startsWith(dist) || !fs.existsSync(file)) {
    res.writeHead(404).end();
    return;
  }
  res.writeHead(200, { "Content-Type": types[path.extname(file)] ?? "application/octet-stream" });
  fs.createReadStream(file).pipe(res);
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const url = `http://127.0.0.1:${server.address().port}${base}?backend=webgl2&probe=1`;

// A folder to pick: the pack's archives under their own names, without the music.
const site = JSON.parse(fs.readFileSync(path.join(dist, "site.json"), "utf8"));
const folder = fs.mkdtempSync(path.join(os.tmpdir(), "glasnost-site-"));
for (const a of site.pack.filter((a) => a.name !== "thememd.mix")) {
  fs.writeFileSync(path.join(folder, a.name), zlib.gunzipSync(fs.readFileSync(path.join(dist, a.file))));
}

const launch = (flags) => playwright.chromium.launch({
  headless: !args.headed,
  executablePath: typeof args.executable === "string" ? args.executable : undefined,
  args: flags,
});
const browser = await launch(["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"]);
const failures = [];
const check = (ok, what) => {
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
  if (!ok) failures.push(what);
};
try {
  fs.mkdirSync(outDir, { recursive: true });
  const page = await browser.newPage({ viewport: size });
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") console.log(`[console.${m.type()}] ${m.text().split("\n")[0]}`);
  });
  page.on("pageerror", (e) => check(false, `page error: ${e.message}`));
  // Until the page draws steadily: with software rendering on a slow machine
  // the first frame after a mount takes seconds, and a screenshot asked for
  // during it never comes back.
  const steady = () => page.evaluate(async () => {
    const frame = () => new Promise((r) => requestAnimationFrame(r));
    let last = await frame();
    for (let quick = 0; quick < 5;) {
      const now = await frame();
      quick = now - last < 1_000 ? quick + 1 : 0;
      last = now;
    }
  });
  const shot = async (name) => {
    await steady();
    await page.screenshot({ path: path.join(outDir, `site-${name}.png`) });
  };
  const mounted = () => page.evaluate(() => document.body.dataset.glasnostMount);
  const packRequests = () => requests.filter((r) => r.startsWith(`${base}pack/`)).length;
  // The loader leaves when the pack is mounted; its message says what went wrong.
  const ready = async () => {
    await page.waitForFunction(
      () => document.getElementById("loader").hidden || !document.getElementById("retry").hidden,
      null,
      { timeout: 180_000 },
    );
    if (!(await page.locator("#loader").isHidden())) throw new Error(await page.locator("#message").innerText());
    await steady();
  };

  await page.goto(url);
  await ready();
  const pack = await mounted();
  check(/^mounted:\d+$/.test(pack), `the pack loads by itself (${pack})`);
  check(packRequests() === site.pack.length, `each archive is downloaded once (${packRequests()} of ${site.pack.length})`);
  const visible = `${await page.title()} ${await page.locator("body").innerText()}`;
  check(!/electronic arts|command & conquer|red alert|yuri/i.test(visible), "the page names no other game");
  check(page.url() === url, "the address stays as it was");
  check((await page.locator("#source").getAttribute("href")).endsWith(`/tree/${site.commit}`), "the source link names the commit");
  await shot("menu");

  // Game folder, the third entry of the main menu, by keyboard.
  let choosers = 0;
  page.on("filechooser", () => choosers++);
  const dialog = page.locator("#own-files");
  const gameFolder = async () => {
    await page.locator("canvas").focus();
    await page.keyboard.press("Enter");
    await dialog.waitFor({ state: "visible", timeout: 10_000 });
  };
  // The first key only shows the focus, on the first entry.
  await page.locator("canvas").focus();
  for (let i = 0; i < 3; i++) await page.keyboard.press("ArrowDown");
  await gameFolder();
  await shot("notice");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await dialog.waitFor({ state: "hidden" });
  check(choosers === 0 && (await mounted()) === pack, "Cancel opens no folder dialog and keeps the pack");

  await gameFolder();
  await page.evaluate(() => delete document.body.dataset.glasnostMount);
  const chooser = page.waitForEvent("filechooser", { timeout: 10_000 });
  await dialog.getByRole("button", { name: "Choose folder" }).click();
  await (await chooser).setFiles(folder);
  await page.waitForFunction(() => document.body.dataset.glasnostMount, null, { timeout: 60_000 });
  const own = await mounted();
  check(/^mounted:\d+$/.test(own) && own !== pack, `a picked folder takes the pack's place (${pack} -> ${own})`);
  await shot("folder");

  const before = packRequests();
  await page.reload();
  await ready();
  check(packRequests() === before && (await mounted()) === pack, "a second visit takes the pack from the cache");

  // Open Skirmish at laptop size, then resize while the setup is open.
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await steady();
  const large = { width: 2000, height: 950 };
  await page.setViewportSize(large);
  await page.waitForFunction(() => document.body.dataset.glasnostDisplay?.startsWith("2000x950 "));
  await shot("setup");
  // Auto uses 175% here. Start game is 245 logical pixels right of centre
  // and 200 below it, outside the previous panel at 150%.
  const scale = 1.75;
  await page.mouse.click(large.width / 2 + 245 * scale, large.height / 2 + 200 * scale);
  const started = await page
    .waitForFunction(() => (document.body.dataset.glasnostView ?? "") !== "", null, { timeout: 240_000 })
    .then(() => true, () => false);
  await shot("game");
  check(started, "a skirmish starts");
  check(await page.locator("#about").isHidden(), "the links leave with the first key in the game");

  const plain = await launch(["--disable-gpu", "--disable-3d-apis"]);
  try {
    const page = await plain.newPage();
    await page.goto(url);
    await page.locator("#retry").waitFor({ timeout: 60_000 });
    // Past the end of the download, which must not replace the message.
    await page.waitForTimeout(3_000);
    const message = await page.locator("#message").innerText();
    check(message.startsWith("The game could not run in this browser"), `without WebGL the page says so (${message.split("\n")[0]})`);
  } finally {
    await plain.close();
  }
} catch (e) {
  check(false, e.message);
} finally {
  await browser.close();
  server.close();
  fs.rmSync(folder, { recursive: true, force: true });
}
process.exit(failures.length === 0 ? 0 : 1);
