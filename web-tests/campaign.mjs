// Issue #631. Browser smoke test for scripted campaign mods in WASM:
// imports/enables a synthetic 2-mission (solo + co-op) campaign ZIP, opens
// Campaigns, views the briefing with art and cue, launches and wins the solo
// mission, verifies campaign progress persists in localStorage across reload,
// and optionally runs a two-tab browser-hosted co-op campaign room (--coop).
//
// Usage:
//   node web-tests/campaign.mjs [--dist ../dist/web | --site] [--browser chromium|firefox|webkit] [--out DIR] [--headed] [--coop]
import assert from "node:assert/strict";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { chromium, firefox, webkit } from "playwright";
import { cosmeticInstall, syntheticCampaign } from "./mod-fixture.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const { values } = parseArgs({
  options: {
    dist: { type: "string" },
    site: { type: "boolean" },
    coop: { type: "boolean" },
    out: { type: "string" },
    browser: { type: "string", default: "chromium" },
    headed: { type: "boolean" },
  },
});

const root = path.resolve(
  here,
  values.dist ?? (values.site ? "../dist/site" : "../dist/web"),
);
const engines = { chromium, firefox, webkit };
assert.ok(Object.hasOwn(engines, values.browser), "Choose chromium, firefox or webkit");
const launchOptions = {
  chromium: {
    args: [
      "--use-angle=swiftshader",
      "--enable-unsafe-swiftshader",
      "--ignore-gpu-blocklist",
      "--disable-features=WebRtcHideLocalIpsWithMdns",
    ],
  },
  firefox: { firefoxUserPrefs: { "webgl.force-enabled": true } },
  webkit: {},
};

const mimeTypes = {
  ".html": "text/html",
  ".js": "text/javascript",
  ".wasm": "application/wasm",
  ".json": "application/json",
  ".png": "image/png",
  ".css": "text/css",
};
const server = http.createServer((req, res) => {
  const rawPath = decodeURIComponent(new URL(req.url, "http://127.0.0.1").pathname);
  const rel = rawPath.endsWith("/") ? rawPath + "index.html" : rawPath;
  const file = path.resolve(root, "." + rel);
  if (!file.startsWith(root) || !fs.statSync(file, { throwIfNoEntry: false })?.isFile()) {
    res.writeHead(404).end();
    return;
  }
  res.writeHead(200, { "Content-Type": mimeTypes[path.extname(file)] ?? "application/octet-stream" });
  fs.createReadStream(file).pipe(res);
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const origin = `http://127.0.0.1:${server.address().port}`;
const appUrl = origin + (values.site ? "/play/" : "/") + "?mode=game&backend=webgl2&probe=1";

const campaignZip = syntheticCampaign(
  values.site
    ? { countries: ["Averne", "Kirov"], unitType: "MESKIFF", soloWinTicks: 5, coopWinTicks: 70 }
    : { countries: ["East", "West"], unitType: "SCOUT", soloWinTicks: 5, coopWinTicks: 70 },
);

const browser = await engines[values.browser].launch({
  headless: !values.headed,
  ...launchOptions[values.browser],
});

const errors = [];
const frames = (page) =>
  page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));

async function shot(page, name) {
  if (!values.out) return;
  fs.mkdirSync(values.out, { recursive: true });
  await frames(page);
  await page.screenshot({ path: path.join(values.out, `campaign-${name}.png`) });
}

async function mountSyntheticInstall(page) {
  const files = Object.entries(cosmeticInstall()).map(([name, bytes]) => [name, bytes.toString("base64")]);
  await page.locator("#glasnost-folder").evaluate((input, entries) => {
    const data = new DataTransfer();
    for (const [name, encoded] of entries) {
      data.items.add(new File([Uint8Array.from(atob(encoded), (c) => c.charCodeAt(0))], name));
    }
    input.files = data.files;
    input.dispatchEvent(new Event("change"));
  }, files);
}

async function waitMod(page, state) {
  await page.waitForFunction((s) => document.body.dataset.glasnostMod === s, state);
  await frames(page);
}

async function waitList(page, state) {
  await page.waitForFunction((s) => document.body.dataset.glasnostMods === s, state);
  await frames(page);
}

async function openPage(context) {
  const page = await context.newPage({ viewport: { width: 960, height: 600 } });
  page.on("pageerror", (e) => errors.push(e.message));
  page.setDefaultTimeout(45_000);
  await page.goto(appUrl);
  await page.waitForFunction(() => document.body.dataset.glasnostStatus === "presented");
  if (values.site) {
    await page.locator("#loader").waitFor({ state: "hidden", timeout: 120_000 });
  } else {
    await mountSyntheticInstall(page);
  }
  await waitMod(page, "base");
  await page.locator("canvas").focus();
  return page;
}

async function importAndApplyCampaign(page) {
  // Step back past Saves & replays to Mods via keyboard.
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("ArrowUp");
  await frames(page);
  await page.keyboard.press("Enter");
  await waitList(page, "draft/0/0/0");
  const [dialog] = await Promise.all([
    page.waitForEvent("filechooser"),
    page.mouse.click(175, 60),
  ]);
  assert.equal(await dialog.element().getAttribute("id"), "glasnost-mod");
  await dialog.setFiles(campaignZip);
  await waitList(page, "draft/0/1/1");
  await page.mouse.click(780, 570);
  await waitList(page, "closed/1");
  await waitMod(page, "active");
}

async function openCampaignsFromMenu(page) {
  await page.locator("canvas").focus();
  // Main menu order with active campaign: Skirmish (0), Campaigns (1).
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await frames(page);
  await page.keyboard.press("Enter");
  await frames(page);
}

try {
  const context = await browser.newContext();
  const page = await openPage(context);

  // 1. Import and enable the synthetic 2-mission campaign ZIP.
  await importAndApplyCampaign(page);
  await shot(page, "menu-active");

  // 2. Open Campaigns and inspect the solo mission briefing.
  await openCampaignsFromMenu(page);
  await shot(page, "briefing-solo");

  // 3. Launch solo mission ("Start mission" footer button at bottom-right).
  await page.mouse.click(846, 559);
  await page.waitForFunction(
    () => !!document.body.dataset.glasnostStart && /^[0-9a-f]{64}$/.test(document.body.dataset.glasnostStart),
  );
  await shot(page, "solo-running");

  // 4. Wait for the mission controller's tick-5 victory to persist campaign.progress=.
  await page.waitForFunction(() => {
    const raw = localStorage.getItem("glasnost.settings") || "";
    return raw.includes("campaign.progress=") && raw.includes('"harbor-smoke"') && raw.includes('"bay"');
  });
  await shot(page, "solo-victory");

  // 5. Reload the browser tab and confirm campaign progress persists across reload.
  await page.reload();
  await page.waitForFunction(() => document.body.dataset.glasnostStatus === "presented");
  if (values.site) {
    await page.locator("#loader").waitFor({ state: "hidden", timeout: 120_000 });
  } else {
    await mountSyntheticInstall(page);
  }
  await page.waitForFunction(
    () => ["base", "active"].includes(document.body.dataset.glasnostMod || ""),
  );
  const persisted = await page.evaluate(() => localStorage.getItem("glasnost.settings") || "");
  assert.ok(
    persisted.includes("campaign.progress=") && persisted.includes('"harbor-smoke"') && persisted.includes('"bay"'),
    `Expected persisted campaign progress after reload, got: ${persisted}`,
  );
  if ((await page.evaluate(() => document.body.dataset.glasnostMod)) !== "active") {
    await importAndApplyCampaign(page);
  }
  await openCampaignsFromMenu(page);
  await shot(page, "after-reload");

  // 6. Optional co-op browser-hosted room smoke (requires --site with WebRTC browser rooms).
  if (values.coop) {
    assert.ok(values.site, "--coop requires --site (browser-hosted WebRTC rooms)");
    // Select mission 2 ("Twin Crossing", co-op) from the left mission list, then click Host co-op.
    await page.mouse.click(160, 185);
    await frames(page);
    await shot(page, "briefing-coop");
    await page.mouse.click(846, 559);
    await page.waitForFunction(() => !!document.body.dataset.glasnostRoom);
    await shot(page, "coop-host-room");

    const guestContext = await browser.newContext();
    const guest = await openPage(guestContext);
    await guest.keyboard.press("ArrowDown");
    await guest.keyboard.press("ArrowDown");
    await guest.keyboard.press("Enter");
    await guest.waitForFunction(() => document.body.dataset.glasnostRoom === "multiplayer");
    await guestContext.close();
  }

  assert.deepEqual(errors, []);
  console.log("Verified synthetic campaign import, briefing, solo victory, and progress persistence across reload.");
  await context.close();
} finally {
  await browser.close();
  server.close();
}
