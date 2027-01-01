// Run after cargo xtask web --release (with --free-pack DIR) or cargo xtask site (with --site).
// node web-tests/mod-catalog.mjs --free-pack DIR [--browser chromium] [--headed] [--out DIR]
// node web-tests/mod-catalog.mjs --site [--browser chromium] [--headed] [--out DIR]
import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import zlib from "node:zlib";
import { chromium, firefox, webkit } from "playwright";
import { nonce, pack } from "../web/browser-peer.js";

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
if (values.site && values["free-pack"]) {
  throw new Error("Pass either --free-pack DIR or --site, not both");
}

const engines = { chromium, firefox, webkit };
assert.ok(Object.hasOwn(engines, values.browser), "Choose chromium, firefox or webkit");
const launchOptions = {
  chromium: {
    args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"],
  },
  firefox: { firefoxUserPrefs: { "webgl.force-enabled": true } },
  webkit: {},
};

const root = fileURLToPath(new URL(values.site ? "../dist/site/" : "../dist/web/", import.meta.url));
const freePackDir = values["free-pack"] ? path.resolve(values["free-pack"]) : null;
const basePath = values.site ? "/play/" : "/";

function makeZip(members) {
  const short = (n) => {
    const b = Buffer.alloc(2);
    b.writeUInt16LE(n);
    return b;
  };
  const long = (n) => {
    const b = Buffer.alloc(4);
    b.writeUInt32LE(n);
    return b;
  };
  const files = [];
  const index = [];
  let offset = 0;
  for (const [file, text] of members) {
    const name = Buffer.from(file);
    const data = Buffer.isBuffer(text) ? text : Buffer.from(text);
    const header = [
      short(20),
      Buffer.alloc(8),
      long(zlib.crc32(data)),
      long(data.length),
      long(data.length),
      short(name.length),
      short(0),
    ];
    const local = Buffer.concat([long(0x04034b50), ...header, name, data]);
    files.push(local);
    index.push(
      Buffer.concat([
        long(0x02014b50),
        short(20),
        ...header,
        Buffer.alloc(10),
        long(offset),
        name,
      ]),
    );
    offset += local.length;
  }
  const directory = Buffer.concat(index);
  return Buffer.concat([
    ...files,
    directory,
    long(0x06054b50),
    long(0),
    short(members.length),
    short(members.length),
    long(directory.length),
    long(offset),
    short(0),
  ]);
}

function makeEconomyMod(name, credits) {
  const manifest = {
    schema: 1,
    name,
    rules: ["setup.jsonc"],
  };
  const rule = {
    schema: 1,
    mode: "patch",
    sim: {
      general: {
        economy: {
          min_money: 2000,
          max_money: 26000,
          money: credits,
          money_increment: 500,
          crates: false,
        },
      },
    },
  };
  const buffer = makeZip([
    ["mod.json", JSON.stringify(manifest)],
    ["setup.jsonc", JSON.stringify(rule)],
  ]);
  const sha256 = crypto.createHash("sha256").update(buffer).digest("hex");
  return { name, buffer, sha256 };
}

const modA = makeEconomyMod("Mod Alpha", 12500);
const modB = makeEconomyMod("Mod Beta", 15500);
const wrongSha256 = "0".repeat(64);
assert.notEqual(modA.sha256, wrongSha256);

const catalogPayload = Buffer.from(
  JSON.stringify({
    schema: 1,
    name: "Playwright Test Catalog",
    description: "Synthetic static catalog for browser integration testing.",
    mods: [
      {
        id: "mod-alpha",
        name: modA.name,
        author: "Glasnost Test",
        version: "1.0.0",
        summary: "Starts skirmishes with 12,500 credits.",
        tags: ["alpha", "economy"],
        target_game: "any",
        url: "mod-a.zip",
        bytes: modA.buffer.length,
        sha256: modA.sha256,
      },
      {
        id: "mod-beta",
        name: modB.name,
        author: "Glasnost Test",
        version: "1.0.0",
        summary: "Starts skirmishes with 15,500 credits.",
        tags: ["beta", "economy"],
        target_game: "any",
        url: "mod-b.zip",
        bytes: modB.buffer.length,
        sha256: modB.sha256,
      },
    ],
  }),
);

const mimeTypes = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".wasm": "application/wasm",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".zip": "application/zip",
  ".png": "image/png",
  ".svg": "image/svg+xml",
  ".ico": "image/x-icon",
};

const openStalls = new Set();
let stallAborted = false;

const server = http.createServer((req, res) => {
  const reqUrl = new URL(req.url ?? "/", "http://127.0.0.1");
  const pathname = reqUrl.pathname;

  if (req.method !== "GET") {
    res.writeHead(405);
    res.end();
    return;
  }

  if (pathname === "/test-catalog/catalog.json") {
    res.writeHead(200, {
      "Content-Type": "application/json; charset=utf-8",
      "Access-Control-Allow-Origin": "*",
      "Cache-Control": "no-store",
    });
    res.end(catalogPayload);
    return;
  }
  if (pathname === "/test-catalog/mod-a.zip") {
    res.writeHead(200, {
      "Content-Type": "application/zip",
      "Content-Length": String(modA.buffer.length),
      "Access-Control-Allow-Origin": "*",
      "Cache-Control": "no-store",
    });
    res.end(modA.buffer);
    return;
  }
  if (pathname === "/test-catalog/mod-b.zip") {
    res.writeHead(200, {
      "Content-Type": "application/zip",
      "Content-Length": String(modB.buffer.length),
      "Access-Control-Allow-Origin": "*",
      "Cache-Control": "no-store",
    });
    res.end(modB.buffer);
    return;
  }
  if (pathname === "/test-catalog/redirect.zip") {
    res.writeHead(302, {
      Location: "/test-catalog/mod-a.zip",
      "Access-Control-Allow-Origin": "*",
      "Cache-Control": "no-store",
    });
    res.end();
    return;
  }
  if (pathname === "/test-catalog/stall.zip") {
    // Hold the response open until the browser aborts or the server closes.
    openStalls.add(res);
    req.on("close", () => {
      if (!res.writableEnded) {
        stallAborted = true;
      }
      openStalls.delete(res);
    });
    return;
  }

  const rel = pathname.endsWith("/") ? pathname + "index.html" : pathname;
  const file = path.resolve(root, "." + rel);
  if (!file.startsWith(root)) {
    res.writeHead(403);
    res.end();
    return;
  }
  const stat = fs.statSync(file, { throwIfNoEntry: false });
  if (!stat?.isFile()) {
    res.writeHead(404);
    res.end();
    return;
  }
  const ext = path.extname(file).toLowerCase();
  res.writeHead(200, {
    "Content-Type": mimeTypes[ext] ?? "application/octet-stream",
    "Content-Length": String(stat.size),
  });
  fs.createReadStream(file).pipe(res);
});

await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const { port } = server.address();
const origin = `http://127.0.0.1:${port}`;
const modAUrl = `${origin}/test-catalog/mod-a.zip`;
const modBUrl = `${origin}/test-catalog/mod-b.zip`;
const redirectUrl = `${origin}/test-catalog/redirect.zip`;
const stallUrl = `${origin}/test-catalog/stall.zip`;
const catalogUrl = `${origin}/test-catalog/catalog.json`;

const browser = await engines[values.browser].launch({
  headless: !values.headed,
  ...launchOptions[values.browser],
});

const frames = (page) =>
  page.evaluate(
    () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))),
  );

async function shot(page, name) {
  if (!values.out) return;
  fs.mkdirSync(values.out, { recursive: true });
  await page.screenshot({ path: path.join(values.out, `${name}.png`) });
}

async function waitMod(page, state) {
  await page.waitForFunction((s) => document.body.dataset.glasnostMod === s, state);
  await frames(page);
}

async function waitMods(page, state) {
  await page.waitForFunction((s) => document.body.dataset.glasnostMods === s, state);
  await frames(page);
}

async function readIdbMods(page) {
  return page.evaluate(
    () =>
      new Promise((resolve, reject) => {
        const req = indexedDB.open("glasnost-mods", 1);
        req.onupgradeneeded = () => {
          const db = req.result;
          if (!db.objectStoreNames.contains("meta")) db.createObjectStore("meta");
          if (!db.objectStoreNames.contains("zips")) db.createObjectStore("zips");
        };
        req.onerror = () => reject(req.error);
        req.onsuccess = () => {
          const db = req.result;
          const tx = db.transaction(["meta", "zips"], "readonly");
          const metaReq = tx.objectStore("meta").get("state");
          const keysReq = tx.objectStore("zips").getAllKeys();
          tx.oncomplete = () => {
            db.close();
            resolve({
              state: typeof metaReq.result === "string" ? JSON.parse(metaReq.result) : null,
              zipKeys: Array.isArray(keysReq.result) ? keysReq.result : [],
            });
          };
          tx.onerror = () => {
            db.close();
            reject(tx.error);
          };
        };
      }),
  );
}

async function waitIdbContains(page, sha256) {
  await page.waitForFunction(
    (expected) =>
      new Promise((resolve) => {
        const req = indexedDB.open("glasnost-mods", 1);
        req.onupgradeneeded = () => {
          const db = req.result;
          if (!db.objectStoreNames.contains("meta")) db.createObjectStore("meta");
          if (!db.objectStoreNames.contains("zips")) db.createObjectStore("zips");
        };
        req.onerror = () => resolve(false);
        req.onsuccess = () => {
          const db = req.result;
          const tx = db.transaction(["meta", "zips"], "readonly");
          const metaReq = tx.objectStore("meta").get("state");
          const keysReq = tx.objectStore("zips").getAllKeys();
          tx.oncomplete = () => {
            db.close();
            try {
              const parsed = typeof metaReq.result === "string" ? JSON.parse(metaReq.result) : null;
              const hasEntry = !!parsed?.entries?.some((e) => e.sha256 === expected);
              const hasZip = Array.isArray(keysReq.result) && keysReq.result.includes(expected);
              resolve(hasEntry && hasZip);
            } catch {
              resolve(false);
            }
          };
          tx.onerror = () => {
            db.close();
            resolve(false);
          };
        };
      }),
    sha256,
  );
}

async function newPage(context) {
  const page = await context.newPage();
  const pageErrors = [];
  const warnings = [];
  page.on("pageerror", (e) => pageErrors.push(e.message));
  page.on("console", (msg) => {
    if (msg.type() === "warning" || msg.type() === "error") {
      warnings.push(msg.text());
    }
  });
  page.setDefaultTimeout(30_000);
  return { page, pageErrors, warnings };
}

async function openAndMount(page, url, { checkInferredGame = false } = {}) {
  await page.goto(url);
  await page.waitForFunction(() => document.body.dataset.glasnostStatus === "presented");
  if (checkInferredGame && !values.site) {
    const inferred = await page.evaluate(() => ({
      title: document.title,
      statusHidden: document.getElementById("status")?.hidden === true,
      footerHidden: document.querySelector("footer")?.hidden === true,
    }));
    assert.equal(inferred.title, "Glasnost");
    assert.equal(inferred.statusHidden, true);
    assert.equal(inferred.footerHidden, true);
  }
  if (values.site) {
    await page.locator("#loader").waitFor({ state: "hidden" });
  } else {
    await page.locator("#glasnost-folder").setInputFiles(freePackDir);
  }
}

async function runInContext(fn) {
  const context = await browser.newContext({ viewport: { width: 960, height: 600 }, hasTouch: true });
  try {
    await fn(context);
  } finally {
    await context.close();
  }
}

try {
  // 1. Standalone ?mod=<url>&sha256=<digest> WITHOUT ?mode=game infers game mode,
  //    hides demo overlays, downloads, verifies, opens Consent Screen without
  //    auto-enabling, accepts, activates, and persists across reload via IndexedDB.
  await runInContext(async (context) => {
    const { page, pageErrors } = await newPage(context);
    const linkUrl = `${origin}${basePath}?mod=${encodeURIComponent(modAUrl)}&sha256=${modA.sha256}&backend=webgl2&probe=1`;
    await openAndMount(page, linkUrl, { checkInferredGame: true });
    await waitMods(page, "review:ready");
    assert.equal(await page.evaluate(() => document.body.dataset.glasnostMod), "base");
    await shot(page, "catalog-review-ready");

    // Accept via keyboard: Tab focuses primary button ("Install and apply"), Enter confirms.
    await page.locator("canvas").focus();
    await page.keyboard.press("Tab");
    await frames(page);
    await page.keyboard.press("Enter");
    await waitMods(page, "closed/1");
    await waitMod(page, "active");
    await waitIdbContains(page, modA.sha256);

    // Reload cleanly without ?mod= and confirm IndexedDB restores Mod Alpha automatically.
    const reloadUrl = `${origin}${basePath}?mode=game&backend=webgl2&probe=1`;
    await openAndMount(page, reloadUrl);
    await waitMods(page, "closed/1");
    await waitMod(page, "active");
    assert.deepEqual(pageErrors, []);
    console.log("1. Standalone ?mod=&sha256= mode inference, consent, apply & IDB reload passed.");
  });

  // 2. SHA-256 mismatch rejected without unpacking or enabling.
  await runInContext(async (context) => {
    const { page, pageErrors } = await newPage(context);
    const badUrl = `${origin}${basePath}?mod=${encodeURIComponent(modAUrl)}&sha256=${wrongSha256}&backend=webgl2&probe=1`;
    await openAndMount(page, badUrl, { checkInferredGame: true });
    await waitMods(page, "review:error");
    assert.equal(await page.evaluate(() => document.body.dataset.glasnostMod), "base");
    await shot(page, "catalog-sha256-error");
    await page.locator("canvas").focus();
    await page.keyboard.press("Escape");
    await waitMods(page, "closed/0");
    assert.deepEqual(pageErrors, []);
    console.log("2. SHA-256 mismatch rejection passed.");
  });

  // 3. HTTP 302 redirect rejected by fetch(..., { redirect: "error" }).
  await runInContext(async (context) => {
    const { page, pageErrors } = await newPage(context);
    const redirLink = `${origin}${basePath}?mod=${encodeURIComponent(redirectUrl)}&sha256=${modA.sha256}&backend=webgl2&probe=1`;
    await openAndMount(page, redirLink, { checkInferredGame: true });
    await waitMods(page, "review:error");
    assert.equal(await page.evaluate(() => document.body.dataset.glasnostMod), "base");
    await page.locator("canvas").focus();
    await page.keyboard.press("Escape");
    await waitMods(page, "closed/0");
    assert.deepEqual(pageErrors, []);
    console.log("3. HTTP 302 redirect rejection passed.");
  });

  // 4. Stalled download cancelled cleanly via Escape / abortFetch.
  await runInContext(async (context) => {
    stallAborted = false;
    const { page, pageErrors } = await newPage(context);
    const stallLink = `${origin}${basePath}?mod=${encodeURIComponent(stallUrl)}&sha256=${modA.sha256}&backend=webgl2&probe=1`;
    await openAndMount(page, stallLink, { checkInferredGame: true });
    await waitMods(page, "review:downloading");
    await page.locator("canvas").focus();
    await page.keyboard.press("Escape");
    await waitMods(page, "closed/0");
    assert.equal(await page.evaluate(() => document.body.dataset.glasnostMod), "base");
    // Give the aborted TCP socket a brief tick to close on the Node server.
    for (let i = 0; i < 20 && !stallAborted; i++) {
      await new Promise((r) => setTimeout(r, 50));
    }
    assert.equal(stallAborted, true, "expected abortFetch to cancel stalled request");
    assert.deepEqual(pageErrors, []);
    console.log("4. Stalled download cancellation via abortFetch passed.");
  });

  // 5. Mods -> Catalog tab loads feed, filters by search ("beta"), downloads & installs via Consent Screen.
  await runInContext(async (context) => {
    const { page, pageErrors } = await newPage(context);
    const catLink = `${origin}${basePath}?catalog=${encodeURIComponent(catalogUrl)}&backend=webgl2&probe=1`;
    await openAndMount(page, catLink, { checkInferredGame: true });
    await waitMods(page, "catalog:ready");
    await shot(page, "catalog-ready");

    // Focus canvas and Tab to CatalogSearchField:
    // Stops: Installed (1), Refresh (2), Switch (3), Add feed (4), Remove (5), SearchField (6).
    await page.locator("canvas").focus();
    for (let i = 0; i < 6; i++) {
      await page.keyboard.press("Tab");
      await frames(page);
    }
    await page.keyboard.type("beta");
    await frames(page);
    // Blur search field with Enter, then Tab across Clear (1), All packs (2), Download[0] (3) = Mod Beta.
    await page.keyboard.press("Enter");
    await frames(page);
    for (let i = 0; i < 3; i++) {
      await page.keyboard.press("Tab");
      await frames(page);
    }
    await page.keyboard.press("Enter");
    await waitMods(page, "review:ready");
    await page.keyboard.press("Tab");
    await frames(page);
    await page.keyboard.press("Enter");
    await waitMods(page, "closed/1");
    await waitMod(page, "active");
    await waitIdbContains(page, modB.sha256);

    const idb = await readIdbMods(page);
    assert.equal(idb.state.entries.length, 1);
    assert.equal(idb.state.entries[0].sha256, modB.sha256);
    assert.equal(idb.state.entries[0].name, modB.name);
    assert.deepEqual(pageErrors, []);
    console.log("5. Catalog tab browse, search filter & Consent Screen install passed.");
  });

  // 6. Combined ?mod=&sha256=#invite=... opens Consent Screen first and shows browser invite only after closing.
  await runInContext(async (context) => {
    const { page, pageErrors } = await newPage(context);
    const sdp =
      "v=0\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\n" +
      "a=candidate:1 1 UDP 1 example.local 1 typ host\r\n";
    const inviteToken = pack(nonce(), { type: "offer", sdp });
    const combinedUrl = `${origin}${basePath}?mod=${encodeURIComponent(modAUrl)}&sha256=${modA.sha256}&backend=webgl2&probe=1#invite=${inviteToken}`;
    await openAndMount(page, combinedUrl, { checkInferredGame: true });
    await waitMods(page, "review:ready");
    assert.notEqual(
      await page.evaluate(() => document.body.dataset.glasnostRoom),
      "multiplayer",
      "browser invite must wait until Consent Screen closes",
    );

    await page.locator("canvas").focus();
    await page.keyboard.press("Escape");
    await waitMods(page, "closed/0");
    await page.waitForFunction(() => document.body.dataset.glasnostRoom === "multiplayer");
    assert.deepEqual(pageErrors, []);
    console.log("6. Combined ?mod=&sha256=#invite= sequencing passed.");
  });

  // 7. Two-tab IndexedDB optimistic concurrency: Tab A and Tab B both open and hydrate;
  //    Tab A installs Mod A; Tab B installs Mod B -> Tab B hits conflict notice while
  //    fresh Tab C reload still has Mod A intact in IndexedDB!
  await runInContext(async (context) => {
    const { page: pageA, pageErrors: errA } = await newPage(context);
    const { page: pageB, pageErrors: errB, warnings: warnB } = await newPage(context);

    const urlA = `${origin}${basePath}?mod=${encodeURIComponent(modAUrl)}&sha256=${modA.sha256}&backend=webgl2&probe=1`;
    const urlB = `${origin}${basePath}?mod=${encodeURIComponent(modBUrl)}&sha256=${modB.sha256}&backend=webgl2&probe=1`;

    // Both Tab A and Tab B open and hydrate from the same empty IndexedDB state.
    await openAndMount(pageA, urlA, { checkInferredGame: true });
    await waitMods(pageA, "review:ready");

    await openAndMount(pageB, urlB, { checkInferredGame: true });
    await waitMods(pageB, "review:ready");

    // Tab A accepts Mod A and persists it to IndexedDB.
    await pageA.bringToFront();
    await pageA.locator("canvas").focus();
    await pageA.keyboard.press("Tab");
    await frames(pageA);
    await pageA.keyboard.press("Enter");
    await waitMods(pageA, "closed/1");
    await waitMod(pageA, "active");
    await waitIdbContains(pageA, modA.sha256);
    assert.equal(
      await pageA.evaluate(() => document.body.dataset.glasnostModPersist),
      "none",
    );

    // Tab B (holding stale empty tabBaseState) accepts Mod B -> session applies Mod B,
    // but IndexedDB optimistic concurrency aborts write with visible conflict notice!
    await pageB.bringToFront();
    await pageB.locator("canvas").focus();
    await pageB.keyboard.press("Tab");
    await frames(pageB);
    await pageB.keyboard.press("Enter");
    await waitMods(pageB, "closed/1");
    await waitMod(pageB, "active");

    // Wait for Tab B's visible persistence write-failure notice probe and console warning.
    await pageB.waitForFunction(
      () => document.body.dataset.glasnostModPersist === "write_failed",
    );
    assert.equal(
      await pageB.evaluate(() => document.body.dataset.glasnostModPersist),
      "write_failed",
    );
    assert.ok(
      warnB.some((w) => w.includes("Saved mod list changed in another tab")),
      `expected Tab B conflict warning, got: ${JSON.stringify(warnB)}`,
    );

    // Fresh Tab C reload restores Mod A intact from IndexedDB (never clobbered by Tab B!).
    const { page: pageC, pageErrors: errC } = await newPage(context);
    await openAndMount(pageC, `${origin}${basePath}?mode=game&backend=webgl2&probe=1`);
    await waitMods(pageC, "closed/1");
    await waitMod(pageC, "active");
    assert.equal(
      await pageC.evaluate(() => document.body.dataset.glasnostModPersist),
      "none",
    );

    const idb = await readIdbMods(pageC);
    assert.equal(idb.state.entries.length, 1);
    assert.equal(idb.state.entries[0].sha256, modA.sha256);
    assert.equal(idb.state.entries[0].name, modA.name);
    assert.ok(idb.zipKeys.includes(modA.sha256));
    assert.ok(!idb.zipKeys.includes(modB.sha256));

    assert.deepEqual(errA, []);
    assert.deepEqual(errB, []);
    assert.deepEqual(errC, []);
    console.log("7. Two-tab IndexedDB optimistic concurrency protection passed.");
  });

  console.log("All remote mod catalog & shareable URL browser checks passed.");
} finally {
  for (const res of openStalls) {
    try {
      res.destroy();
    } catch {
      // ignore
    }
  }
  await browser.close();
  server.close();
}
